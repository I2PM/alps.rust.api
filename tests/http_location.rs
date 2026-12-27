//! Models on a server, against a small imitation of a triple store (Graph Store Protocol) that can misbehave; a port of
//! alps.java.api's HttpLocationTest.
#![cfg(feature = "http")]

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;

use alps_api::*;

const GRAPH: &str = "http://example.org/m?a=b&c#x y";
const COMMENT: &str = "<http://example.org/m#Customer> <http://www.w3.org/2000/01/rdf-schema#comment>";
const DURATION: &str = "http://www.w3.org/2001/XMLSchema#dayTimeDuration";

/// Changes a stored model (its lines) while the server handles a PUT.
type Hook = Box<dyn FnMut(&mut Vec<String>) + Send>;

#[derive(Default)]
struct State {
    /// Stored models as N-Triples lines, by request target.
    models: HashMap<String, Vec<String>>,
    requests: Vec<String>,
    etags: bool,
    /// The Authorization header it wants.
    login: Option<String>,
    /// The status of every PUT, instead of storing the model.
    put_status: Option<u16>,
    before_put: Option<Hook>,
    after_put: Option<Hook>,
    rewrites_values: bool,
    plain_files: HashMap<String, String>,
}

struct Server {
    base: String,
    state: Arc<Mutex<State>>,
    stopped: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Server {
    fn start() -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a free port");
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let (state, stopped) = (Arc::new(Mutex::new(State::default())), Arc::new(AtomicBool::new(false)));
        let (shared, stop, own_base) = (state.clone(), stopped.clone(), base.clone());
        let thread = std::thread::spawn(move || {
            for stream in listener.incoming() {
                if stop.load(Ordering::SeqCst) {
                    return; // closes the port
                }
                let (state, base) = (shared.clone(), own_base.clone());
                std::thread::spawn(move || serve(stream.expect("a connection"), &base, &state));
            }
        });
        Server { base, state, stopped, thread: Some(thread) }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    fn stop(&mut self) {
        if let Some(thread) = self.thread.take() {
            self.stopped.store(true, Ordering::SeqCst);
            let _ = TcpStream::connect(self.base.trim_start_matches("http://")); // wakes it up
            let _ = thread.join();
        }
    }

    fn graph(&self) -> HttpLocation {
        HttpLocation::graph(&format!("{}/ds/data", self.base), GRAPH).expect("an address")
    }

    fn open(&self) -> Result<PassDocument> {
        open(self.graph())
    }

    /// The lines of the only stored model.
    fn stored_text(&self) -> String {
        self.state().models.values().next().expect("a model").join("\n")
    }

    /// Stores a small model and forgets the requests so far.
    fn with_model(&self) -> PassDocument {
        let doc = PassDocument::create("http://example.org/m");
        let layer = doc.create_process_model("M").unwrap().create_layer("L", LayerKind::Standard).unwrap();
        layer.create_subject("Customer", SubjectKind::FullySpecified).unwrap().set_label(Some("Customer"), "en");
        doc.save_as(self.graph()).expect("saved");
        self.state().requests.clear();
        doc
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Answers the requests of one connection.
fn serve(stream: TcpStream, base: &str, state: &Mutex<State>) {
    let mut input = BufReader::new(stream.try_clone().unwrap());
    let mut line = String::new();
    while input.read_line(&mut line).is_ok_and(|n| n > 0) {
        let mut words = line.split_whitespace();
        let (method, target) = (words.next().unwrap().to_string(), words.next().unwrap().to_string());
        let mut headers = HashMap::new();
        loop {
            line.clear();
            input.read_line(&mut line).unwrap();
            match line.trim_end().split_once(':') {
                Some((name, value)) => headers.insert(name.to_ascii_lowercase(), value.trim().to_string()),
                None => break,
            };
        }
        let mut body = vec![0; headers.get("content-length").map_or(0, |n| n.parse().unwrap())];
        input.read_exact(&mut body).unwrap();
        let answer = answer(&mut state.lock().unwrap(), base, &method, &target, &headers, &body);
        if (&stream).write_all(&answer).is_err() {
            return;
        }
        line.clear();
    }
}

fn answer(
    state: &mut State,
    base: &str,
    method: &str,
    target: &str,
    headers: &HashMap<String, String>,
    body: &[u8],
) -> Vec<u8> {
    let login = headers.get("authorization");
    state.requests.push(format!("{method} {target}{}", if login.is_some() { " [login]" } else { "" }));
    assert!(!headers.contains_key("cookie"), "no cookies");
    assert!(method == "PUT" || headers["accept-encoding"] == "identity", "{headers:?}");
    if let Some(rest) = target.strip_prefix("/moved") {
        let location = format!("Location: {base}{rest}");
        return response(307, &[&location], "");
    }
    if state.login.is_some() && state.login.as_ref() != login {
        return response(401, &["Content-Type: text/html"], "<html>login</html>");
    }
    if method == "PUT" {
        if let (Some(hook), Some(model)) = (&mut state.before_put, state.models.get_mut(target)) {
            hook(model);
        }
        if headers.get("if-match").is_some_and(|expected| *expected != etag(state.models.get(target))) {
            return response(412, &["Content-Type: text/plain"], "changed");
        }
        if let Some(status) = state.put_status {
            return response(status, &["Content-Type: text/plain"], "disk\nfull");
        }
        assert_eq!(headers["content-type"], "text/turtle; charset=utf-8");
        let mut lines = lines_of(body, state.rewrites_values);
        if let Some(hook) = &mut state.after_put {
            hook(&mut lines);
        }
        state.models.insert(target.to_string(), lines);
        return response(204, &[], "");
    }
    if let Some(text) = state.plain_files.get(target) {
        return response(200, &["Content-Type: text/plain; charset=utf-8"], text);
    }
    let Some(lines) = state.models.get(target) else {
        return response(404, &["Content-Type: text/plain"], "no such graph");
    };
    let etag = if state.etags { format!("ETag: {}", etag(Some(lines))) } else { "X-No-ETag: 1".to_string() };
    let mut lines = lines.clone();
    let middle = state.requests.len() % lines.len();
    lines.rotate_left(middle); // a triple store keeps no order
    response(200, &["Content-Type: application/n-triples", &etag], &(lines.join("\n") + "\n"))
}

fn response(status: u16, headers: &[&str], body: &str) -> Vec<u8> {
    let headers: String = headers.iter().map(|h| format!("{h}\r\n")).collect();
    let length = if status == 204 { String::new() } else { format!("Content-Length: {}\r\n", body.len()) };
    format!("HTTP/1.1 {status} Status\r\nSet-Cookie: a=b\r\n{headers}{length}\r\n{body}").into_bytes()
}

fn etag(model: Option<&Vec<String>>) -> String {
    let mut hasher = DefaultHasher::new();
    model.hash(&mut hasher);
    format!("\"{:x}\"", hasher.finish())
}

fn lines_of(turtle: &[u8], rewrites_values: bool) -> Vec<String> {
    let options = ParseOptions::new().format(RdfFormat::Turtle).base_iri("http://example.org/m");
    let doc = PassDocument::parse_bytes(turtle, &options).unwrap();
    let mut text = doc.serialize(RdfFormat::NTriples, Links::AsStated).unwrap();
    if rewrites_values {
        // as Oxigraph does
        text = text.replace("\"PT0H30M\"", "\"PT30M\"").replace("XMLSchema#positiveInteger", "XMLSchema#integer");
    }
    text.lines().filter(|l| !l.is_empty()).map(str::to_string).collect()
}

fn open(location: HttpLocation) -> Result<PassDocument> {
    PassDocument::open_at(location, &LoadOptions::default())
}

fn customer(doc: &PassDocument) -> Subject {
    doc.element_by_id_of("Customer").expect("Customer")
}

fn set_label(doc: &PassDocument, label: &str, language: &str) {
    customer(doc).set_label(Some(label), language);
}

fn label(doc: &PassDocument, language: &str) -> Option<String> {
    customer(doc).labels().into_iter().find(|(l, _)| l == language).map(|(_, text)| text)
}

fn assert_concurrent_change(result: Result<()>) {
    assert!(matches!(result, Err(Error::ConcurrentChange { .. })), "{result:?}");
}

#[track_caller]
fn io_error<T>(result: Result<T>) -> std::io::Error {
    match result {
        Err(Error::Io(e)) => e,
        Err(other) => panic!("{other:?}"),
        Ok(_) => panic!("no error"),
    }
}

fn is_not_found<T>(result: Result<T>) -> bool {
    io_error(result).kind() == ErrorKind::NotFound
}

/// Adds a comment to the customer, a new one each time.
fn comments() -> Hook {
    let mut n = 0;
    Box::new(move |lines| {
        n += 1;
        lines.push(format!("{COMMENT} \"{n}\" ."));
    })
}

#[test]
fn opens_edits_and_saves_back() -> Result<()> {
    let server = Server::start();
    let first = server.with_model();
    let address = server.graph().name();
    assert_eq!(address, format!("{}/ds/data?graph=http%3A%2F%2Fexample.org%2Fm%3Fa%3Db%26c%23x%20y", server.base));
    let doc = PassDocument::open(&address)?; // the address alone, as in a configuration file
    assert_eq!(doc.content_hash()?, first.content_hash()?);
    doc.save_back()?;
    assert_eq!(server.state().requests.len(), 1, "nothing to save: no request but the one of open");
    set_label(&doc, "Client", "en");
    doc.save_back()?;
    set_label(&doc, "Kunde", "de");
    doc.save_back()?;
    assert_eq!(label(&PassDocument::open(&address)?, "en").as_deref(), Some("Client"));
    assert_eq!(label(&PassDocument::open(&address)?, "de").as_deref(), Some("Kunde"));
    Ok(())
}

#[test]
fn never_overwrites_the_changes_of_others() -> Result<()> {
    for etags in [false, true] {
        let server = Server::start();
        server.state().etags = etags;
        server.with_model();
        let (mine, other) = (server.open()?, server.open()?);
        set_label(&other, "Kunde", "de");
        other.save_back()?;
        set_label(&mine, "Client", "en");
        server.state().requests.clear();
        assert_concurrent_change(mine.save_back());
        let requests = server.state().requests.clone();
        assert!(!requests.iter().any(|r| r.starts_with("PUT")), "{requests:?}");
        let r = mine.merge_with_stored()?;
        assert!(r.is_clean(), "{:?}", r.conflicts());
        r.merged().save_back()?;
        let end = server.open()?;
        assert_eq!(customer(&end).labels().len(), 2);
        assert_eq!(label(&end, "en").as_deref(), Some("Client"));
        assert_eq!(label(&end, "de").as_deref(), Some("Kunde"));
    }
    Ok(())
}

#[test]
fn an_etag_closes_the_gap_between_check_and_write() -> Result<()> {
    let server = Server::start();
    server.state().etags = true;
    server.with_model();
    let mine = server.open()?;
    set_label(&mine, "Client", "en");
    server.state().before_put = Some(comments()); // someone else saves after the check, right before the write
    assert_concurrent_change(mine.save_back());
    assert!(server.stored_text().contains(COMMENT), "the other change is still there");
    server.state().before_put = None;
    mine.merge_with_stored()?.merged().save_back()?;
    assert_eq!(customer(&server.open()?).label(), "Client");
    assert!(server.stored_text().contains(COMMENT));
    Ok(())
}

#[test]
fn values_rewritten_by_the_server_are_not_a_change() -> Result<()> {
    let server = Server::start();
    server.state().rewrites_values = true;
    server.with_model();
    let doc = server.open()?;
    let duration = alps::hasSimpleSimDurationMeanValue;
    customer(&doc).set_value(duration, Some("PT0H30M"), Some(DURATION));
    doc.save_back()?;
    assert_eq!(customer(&doc).value(duration).as_deref(), Some("PT0H30M"), "the document itself stays as it is");
    set_label(&doc, "Client", "en");
    doc.save_back()?;
    assert_eq!(customer(&server.open()?).value(duration).as_deref(), Some("PT30M"));

    // But a change by someone else right after the write is one, and the next save notices it
    server.state().after_put = Some(comments());
    set_label(&doc, "Buyer", "en");
    doc.save_back()?;
    server.state().after_put = None;
    set_label(&doc, "Kunde", "de");
    assert_concurrent_change(doc.save_back());
    doc.merge_with_stored()?.merged().save_back()?;
    assert!(server.stored_text().contains(COMMENT));
    Ok(())
}

#[test]
fn missing_and_deleted_models() -> Result<()> {
    let server = Server::start();
    assert!(is_not_found(server.open()));
    server.with_model();
    let doc = server.open()?;
    set_label(&doc, "Client", "en");
    server.state().models.clear();
    assert_concurrent_change(doc.save_back());
    assert!(is_not_found(doc.merge_with_stored()));
    doc.save_as(doc.location().expect("a location"))?;
    assert_eq!(customer(&server.open()?).label(), "Client");
    Ok(())
}

#[test]
fn logins_are_sent_and_protected() -> Result<()> {
    let server = Server::start();
    server.with_model();
    let header = "Basic bcO8bGxlcjpnZWhlaW0="; // müller:geheim
    server.state().login = Some(header.to_string());
    let refused = io_error(server.open()).to_string();
    assert!(refused.contains("login") && refused.ends_with("(HTTP 401)"), "without the page: {refused}");
    let known = server.graph().with_credentials(Login::basic("müller", "geheim")?);
    let doc = open(known.clone())?;
    set_label(&doc, "Client", "en");
    doc.save_back()?;
    let wrong = open(server.graph().with_credentials(Login::bearer("secret-token"))).unwrap_err();
    assert!(!format!("{wrong} {wrong:?}").contains("secret-token"), "{wrong:?}");
    let shown = format!("{known} {known:?} {:?} {:?}", Login::basic("müller", "geheim")?, Login::bearer("geheim"));
    assert!(!shown.contains("geheim") && !shown.contains("bcO8"), "{shown}");

    // Asked for with every operation, so a token can be renewed
    let asked = Arc::new(AtomicUsize::new(0));
    let count = asked.clone();
    let renewed = open(server.graph().with_credentials(move || {
        count.fetch_add(1, Ordering::SeqCst);
        Ok(Some(header.to_string()))
    }))?;
    set_label(&renewed, "Kunde", "de");
    renewed.save_back()?;
    assert_eq!(asked.load(Ordering::SeqCst), 2);

    // Never over plain HTTP to another computer, and not in an address
    let elsewhere = HttpLocation::at("http://models.example.org/m.ttl")?.with_credentials(Login::bearer("t"));
    let plain = io_error(open(elsewhere)).to_string();
    assert!(plain.contains("plain HTTP"), "{plain}");
    for address in [
        "https://user:geheim@example.org/m.ttl",
        "https://user:gehe im@example.org/m.ttl",
        "https://user:pa/geheim@example.org/m.ttl",
        "https://user:pa#geheim@example.org/m.ttl",
        "https:/user:geheim@example.org/m.ttl",
    ] {
        let in_address = location_of(address).map(|l| l.name()).unwrap_err();
        assert!(matches!(in_address, Error::InvalidArgument(_)));
        assert!(!in_address.to_string().contains("gehe"), "{in_address}");
    }
    assert!(matches!(Login::basic("a:b", "c"), Err(Error::InvalidArgument(_))));

    // A token read from a file with its line break
    server.state().requests.clear();
    let line_break = open(server.graph().with_credentials(Login::bearer("secret-token\n"))).unwrap_err();
    assert!(matches!(line_break, Error::InvalidArgument(_)), "{line_break:?}");
    assert!(line_break.to_string().contains("line break"), "{line_break}");
    let mut cause: Option<&dyn std::error::Error> = Some(&line_break);
    while let Some(e) = cause {
        assert!(!format!("{e} {e:?}").contains("secret-token"), "{e:?}");
        cause = e.source();
    }
    assert!(server.state().requests.is_empty());
    Ok(())
}

#[test]
fn redirects_are_followed_only_without_login() -> Result<()> {
    let server = Server::start();
    server.with_model();
    let moved = format!("{}/moved{}", server.base, &server.graph().name()[server.base.len()..]);
    assert_eq!(customer(&PassDocument::open(&moved)?).label(), "Customer");
    server.state().requests.clear();
    let e = io_error(open(HttpLocation::at(&moved)?.with_credentials(Login::bearer("t")))).to_string();
    assert!(e.contains("another address"), "{e}");
    assert_eq!(server.state().requests.len(), 1);
    // Writing is never redirected
    let doc = PassDocument::open(&moved)?;
    set_label(&doc, "Client", "en");
    let e = io_error(doc.save_back()).to_string();
    assert!(e.starts_with("Could not save") && e.contains("another address"), "{e}");
    assert!(doc.has_unsaved_changes());
    // Not forever
    server.state().requests.clear();
    let e = io_error(PassDocument::open(format!("{}{}/m", server.base, "/moved".repeat(9)))).to_string();
    assert!(e.contains("another address"), "{e}");
    assert_eq!(server.state().requests.len(), 6);
    Ok(())
}

#[test]
fn server_errors_are_explained() -> Result<()> {
    let mut server = Server::start();
    server.with_model();
    let doc = server.open()?;
    set_label(&doc, "Client", "en");
    server.state().put_status = Some(500);
    let e = io_error(doc.save_back()).to_string();
    assert!(e.contains("HTTP 500") && e.ends_with("disk full"), "{e}");
    assert!(doc.has_unsaved_changes());
    server.state().put_status = None;
    doc.save_back()?;
    assert!(!doc.has_unsaved_changes());
    server.state().plain_files.insert("/page".into(), "<html><body>Welcome</body></html>".into());
    assert!(PassDocument::open(format!("{}/page", server.base)).is_err());
    server.stop();
    let off = io_error(server.open()).to_string();
    assert!(off.starts_with("No answer from "), "{off}");
    Ok(())
}

#[test]
fn reads_model_files_from_any_server() -> Result<()> {
    // Servers of plain files send "text/plain": the name tells the format, as for a file
    let server = Server::start();
    let doc = server.with_model();
    for name in ["/a/model.ttl", "/a/model.owl", "/a/model.nt", "/a/model.jsonld"] {
        let text = doc.serialize(RdfFormat::from_file_name(name).unwrap(), Links::BothDirections)?;
        server.state().plain_files.insert(format!("{name}?raw=1"), text);
        let read = PassDocument::open(format!("{}{name}?raw=1", server.base))?;
        assert_eq!(read.content_hash()?, doc.content_hash()?, "{name}");
    }
    assert_eq!(HttpLocation::at("https://example.org/model.owl")?.format()?, RdfFormat::RdfXml);
    assert_eq!(HttpLocation::at("https://example.org/model.ttl")?.format()?, RdfFormat::CanonicalTurtle);
    let graph = HttpLocation::graph("https://example.org/data.owl", "http://x/y")?;
    assert_eq!(graph.format()?, RdfFormat::CanonicalTurtle);
    assert_eq!(server.graph().with_format(RdfFormat::NTriples).format()?, RdfFormat::NTriples);
    let graph = HttpLocation::graph("https://example.org/sparql?ds=1", "http://x/y")?;
    assert!(graph.name().ends_with("/sparql?ds=1&graph=http%3A%2F%2Fx%2Fy"));
    for bad in
        ["https://", "https:///m.ttl", "https://example.org/a b", "https://example.org/m#part", "ftp://example.org/m"]
    {
        assert!(matches!(HttpLocation::at(bad), Err(Error::InvalidArgument(_))), "{bad}");
    }
    Ok(())
}

#[test]
fn finds_local_servers_by_name() -> Result<()> {
    for ip in ["127.0.0.1", "[::1]"] {
        let Ok(listener) = TcpListener::bind(format!("{ip}:0")) else { continue }; // a computer without IPv6
        let port = listener.local_addr()?.port();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut start = [0; 4];
            stream.read_exact(&mut start).unwrap();
            assert_eq!(&start, b"GET ");
            stream.write_all(&response(404, &["Connection: close"], "")).unwrap();
            let _ = stream.read_to_end(&mut Vec::new());
        });
        assert!(is_not_found(PassDocument::open(format!("http://localhost:{port}/m.ttl"))), "{ip}");
    }
    Ok(())
}

#[test]
fn a_model_without_canonical_form_has_a_revision() -> Result<()> {
    let server = Server::start();
    let shared = "<urn:a> <urn:p> _:b .\n<urn:c> <urn:p> _:b .\n";
    server.state().plain_files.insert("/m.nt".into(), shared.into());
    let location = HttpLocation::at(&format!("{}/m.nt", server.base))?;
    assert!(location.read()?.revision.starts_with("bytes:"));
    // nor does one that cannot be read: opening it gives the parser's reason
    server.state().plain_files.insert("/broken.nt".into(), "<urn:a> <urn:p> .\n".into());
    let broken = HttpLocation::at(&format!("{}/broken.nt", server.base))?;
    assert!(broken.read()?.revision.starts_with("bytes:"));
    assert!(open(broken).is_err_and(|e| e.is_unreadable()));
    Ok(())
}
