//! What the library logs through the `log` facade (a port of the logging tests of alps.net.api's ApiTests and
//! SisiTests). One logger per test binary: the tests take turns.

mod common;

use std::sync::{Mutex, MutexGuard, OnceLock};

use alps_api::sisi::{self, ModelCheckOptions};
use alps_api::*;

struct ListLogger {
    records: Mutex<Vec<String>>,
}

impl log::Log for ListLogger {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }

    fn log(&self, record: &log::Record<'_>) {
        if record.target().starts_with("alps_api") {
            let line = format!("{} {} {}", record.level(), record.target(), record.args());
            self.records.lock().unwrap_or_else(|e| e.into_inner()).push(line);
        }
    }

    fn flush(&self) {}
}

fn logger() -> &'static ListLogger {
    static LOGGER: OnceLock<&'static ListLogger> = OnceLock::new();
    LOGGER.get_or_init(|| {
        let logger: &'static ListLogger = Box::leak(Box::new(ListLogger { records: Mutex::new(Vec::new()) }));
        log::set_logger(logger).expect("the only logger of this test binary");
        log::set_max_level(log::LevelFilter::Trace);
        logger
    })
}

/// Lets one test at a time log, with an empty list of records.
fn capture() -> MutexGuard<'static, ()> {
    static TURN: Mutex<()> = Mutex::new(());
    let guard = TURN.lock().unwrap_or_else(|e| e.into_inner());
    logger().records.lock().unwrap_or_else(|e| e.into_inner()).clear();
    guard
}

fn records() -> Vec<String> {
    logger().records.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

#[test]
fn logs_load_issues_as_warnings() {
    let _turn = capture();
    let text = r#"<?xml version="1.0"?><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="http://x/a b"/></rdf:RDF>"#;
    PassDocument::parse(text, &ParseOptions::new().name("a.owl")).expect("RDF/XML");
    let records = records();
    assert_eq!(records.len(), 1, "{records:?}");
    assert!(
        records[0].starts_with(
            "WARN alps_api::document Loaded a.owl with 1 issue(s); first: line 1: invalid IRI <http://x/a b>"
        ),
        "{records:?}"
    );
}

/// A model in memory whose text the test can change; its revision is the text.
struct Memory(Mutex<String>);

impl ModelLocation for Memory {
    fn name(&self) -> String {
        "memory".to_string()
    }

    fn format(&self) -> Result<RdfFormat> {
        Ok(RdfFormat::NTriples)
    }

    fn read(&self) -> Result<StoredModel> {
        let text = self.0.lock().unwrap().clone();
        let (content, base_iri) = (text.clone().into_bytes(), "http://x/m".to_string());
        Ok(StoredModel { content, format: RdfFormat::NTriples, base_iri, revision: text })
    }

    fn write(&self, content: &[u8], _: Option<&str>) -> Result<String> {
        *self.0.lock().unwrap() = String::from_utf8_lossy(content).into_owned();
        Ok(self.0.lock().unwrap().clone())
    }
}

const INVALID_LITERAL: &str = "<http://x/a> <http://x/p> \"x\"^^<http://www.w3.org/2001/XMLSchema#integer> .\n";

#[test]
fn a_merge_does_not_log_load_issues_again() -> Result<()> {
    let _turn = capture();
    let memory = std::sync::Arc::new(Memory(Mutex::new(INVALID_LITERAL.to_string())));
    let doc = PassDocument::open_at(memory.clone(), &LoadOptions::default())?;
    assert_eq!(records().len(), 1, "{:?}", records());
    memory.0.lock().unwrap().push_str("<http://x/b> <http://x/p> \"y\" .\n");
    doc.merge_with_stored()?;
    let warnings: Vec<_> = records().into_iter().filter(|r| r.starts_with("WARN")).collect();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    Ok(())
}

/// A server that answers every GET with one model and accepts every PUT.
#[cfg(feature = "http")]
#[test]
fn models_on_a_server_log_their_load_issues_once() -> Result<()> {
    use std::io::{BufRead, BufReader, Read, Write};

    let _turn = capture();
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let address = format!("http://{}/m.nt", listener.local_addr()?);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.expect("a connection");
            let mut input = BufReader::new(stream.try_clone().unwrap());
            let (mut head, mut length) = (String::new(), 0);
            while input.read_line(&mut head).unwrap() > 2 {
                let last = head.lines().last().unwrap().to_ascii_lowercase();
                if let Some(n) = last.strip_prefix("content-length:") {
                    length = n.trim().parse().unwrap();
                }
            }
            input.read_exact(&mut vec![0; length]).unwrap();
            let body = if head.starts_with("GET") { INVALID_LITERAL } else { "" };
            let headers = format!("Content-Type: application/n-triples\r\nContent-Length: {}", body.len());
            write!(stream, "HTTP/1.1 200 OK\r\nConnection: close\r\n{headers}\r\n\r\n{body}").unwrap();
        }
    });
    let doc = PassDocument::open(&address)?;
    doc.add_statement(&RdfTerm::iri("http://x/c"), &RdfTerm::iri("http://x/p"), &RdfTerm::string("z"));
    doc.save_back()?;
    let warnings: Vec<_> = records().into_iter().filter(|r| r.starts_with("WARN")).collect();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    Ok(())
}

#[test]
fn logs_sisi_and_the_model_check() {
    let Some(suite) = common::suite() else { return };
    let _turn = capture();
    let doc = PassDocument::load(suite.join("models").join("basic").join("Example5.owl")).expect("Example5");
    doc.validate();
    sisi::model_check(&doc.process_models()[0], &ModelCheckOptions::defaults().with_validation());
    let records = records();
    let all = records.join("\n");
    let has = |prefix: &str, part: &str| records.iter().any(|r| r.starts_with(prefix) && r.contains(part));
    assert!(has("INFO alps_api::sisi Model check of ", "validation reused"), "{all}");
    assert!(
        has(
            "INFO alps_api::sisi SiSi on ",
            "(depth 2): 2 subject(s), 5 finding(s): 3 construction, 1 additional, 1 runtime chance;"
        ),
        "{all}"
    );
    assert!(has("DEBUG alps_api::sisi SiSi finding CONSTRUCTION ", ""), "{all}");
    assert!(has("DEBUG alps_api::sisi SiSi subject ", "path tree of"), "{all}");
    assert!(has("DEBUG alps_api::sisi SiSi worked through the subjects ", ""), "{all}");
}
