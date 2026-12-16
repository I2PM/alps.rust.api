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

#[test]
fn logs_sisi_and_the_model_check() {
    let Some(suite) = common::suite() else { return };
    let doc = PassDocument::load(suite.join("models").join("basic").join("Example5.owl")).expect("Example5");
    let _turn = capture();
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
