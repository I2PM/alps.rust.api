//! Real triple stores; a port of alps.java.api's RealServersTest. Set `ALPS_SERVERS` to their Graph Store Protocol
//! addresses, separated by `;`, each optionally followed by `|user|password`:
//! `http://localhost:7878/store;http://localhost:3032/ds/data|user|password`. Every test writes a new graph
//! `urn:uuid:...`; use test servers. Without the variable the tests do nothing.
#![cfg(feature = "http")]

use std::hash::{BuildHasher, RandomState};
use std::io::ErrorKind;

use alps_api::*;

fn servers() -> Vec<String> {
    let servers = std::env::var("ALPS_SERVERS").unwrap_or_default();
    let servers: Vec<String> = servers.split(';').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
    if servers.is_empty() {
        eprintln!("skipped: ALPS_SERVERS is not set");
    }
    servers
}

fn new_graph(server: &str) -> Result<HttpLocation> {
    let random = || RandomState::new().hash_one(0);
    let (a, b) = (random(), random());
    let (a1, a2, a3) = (a >> 32, a >> 16 & 0xFFFF, a & 0xFFF);
    let uuid = format!("{a1:08x}-{a2:04x}-4{a3:03x}-{:04x}-{:012x}", b >> 48 & 0x3FFF | 0x8000, b & 0xFFFF_FFFF_FFFF);
    let parts: Vec<&str> = server.split('|').collect();
    let graph = HttpLocation::graph(parts[0], &format!("urn:uuid:{uuid}"))?;
    Ok(if let [_, user, password] = parts[..] { graph.with_credentials(Login::basic(user, password)?) } else { graph })
}

fn open(location: &HttpLocation) -> Result<PassDocument> {
    PassDocument::open_at(location.clone(), &LoadOptions::default())
}

fn label(doc: &PassDocument, language: &str) -> Option<String> {
    doc.process_models()[0].labels().into_iter().find(|(l, _)| l == language).map(|(_, text)| text)
}

fn issues(doc: &PassDocument) -> Vec<String> {
    doc.validate().issues().iter().map(|i| i.to_string()).collect()
}

fn order_process() -> Result<PassDocument> {
    let base = "http://example.org/order-process";
    let doc = PassDocument::create(base);
    let model = doc.create_process_model("OrderProcess")?;
    model.set_label(Some("Order process"), "en");
    let layer = model.create_layer("Base", LayerKind::Base)?;
    let customer = layer.create_subject("Customer", SubjectKind::FullySpecified)?;
    let shop = layer.create_subject("Shop", SubjectKind::FullySpecified)?;
    let order = layer.create_message_specification("Order")?;
    layer.create_message_exchange("Orders", &customer, &shop, &order)?;
    let sbd = customer.create_base_behavior("SBD_Customer")?;
    let send = sbd.create_state("SendOrder", StateKind::Send)?;
    let done = sbd.create_state("Done", StateKind::Do)?;
    done.set_end_state(true)?;
    sbd.create_transition("T1", &send, &done, None)?;
    Ok(doc)
}

#[test]
fn saves_merges_and_notices_changes() -> Result<()> {
    std::thread::scope(|scope| {
        let runs: Vec<_> = servers().into_iter().map(|s| (s.clone(), scope.spawn(move || check(&s)))).collect();
        for (server, run) in runs {
            let address = server.split('|').next().unwrap_or_default();
            run.join().unwrap_or_else(|_| panic!("failed: {address}")).unwrap_or_else(|e| panic!("{address}: {e}"));
        }
    });
    Ok(())
}

fn check(server: &str) -> Result<()> {
    let graph = new_graph(server)?;
    assert!(matches!(open(&graph), Err(Error::Io(e)) if e.kind() == ErrorKind::NotFound));
    let model = order_process()?;
    model.save_as(graph.clone())?;
    let mine = open(&graph)?;
    assert_eq!(mine.elements().len(), model.elements().len());
    assert_eq!(issues(&mine), issues(&model));

    // Saving again and again, with values a store may rewrite
    let m = &mine.process_models()[0];
    for value in ["PT0H30M", "PT90M", "P1DT"] {
        let day_time = "http://www.w3.org/2001/XMLSchema#dayTimeDuration";
        m.set_value(alps::hasSimpleSimDurationMeanValue, Some(value), Some(day_time));
        m.set_label(Some(&format!("läbel €😀 \"{value}\"\n")), "de-at");
        mine.save_back()?;
    }
    let other = open(&graph)?;
    assert_eq!(label(&other, "de-AT").as_deref(), Some("läbel €😀 \"P1DT\"\n"));
    other.process_models()[0].set_label(Some("Other"), "fr");
    other.save_back()?;
    m.set_label(Some("Mine"), "nl");
    assert!(matches!(mine.save_back(), Err(Error::ConcurrentChange { .. })));
    let r = mine.merge_with_stored()?;
    assert!(r.is_clean(), "{:?}", r.conflicts());
    r.merged().save_back()?;
    let end = open(&graph)?;
    assert_eq!(label(&end, "nl").as_deref(), Some("Mine"));
    assert_eq!(label(&end, "fr").as_deref(), Some("Other"));
    Ok(())
}

#[test]
fn wrong_logins_are_refused() -> Result<()> {
    for server in servers().iter().filter(|s| s.contains('|')) {
        let graph = HttpLocation::graph(server.split('|').next().unwrap_or_default(), "urn:x-none")?;
        for location in [graph.clone(), graph.with_credentials(Login::basic("nobody", "wrong")?)] {
            let e = open(&location).unwrap_err().to_string();
            assert!(e.contains("login"), "{e}");
        }
    }
    Ok(())
}
