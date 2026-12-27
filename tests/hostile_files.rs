//! Files made to do harm are refused quickly and clearly (a port of alps.java.api's HostileFilesTest); the conformance
//! suite's models/hostile has more of them.

use std::io::ErrorKind;
use std::net::TcpListener;
use std::time::{Duration, Instant};

use alps_api::*;

const ROOT: &str = "<rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\" \
                    xmlns:rdfs=\"http://www.w3.org/2000/01/rdf-schema#\" xml:base=\"http://x/m\">";

fn load(text: &str, format: RdfFormat) -> Result<PassDocument> {
    let started = Instant::now();
    let result = PassDocument::parse(text, &ParseOptions::new().format(format).base_iri("http://x/m"));
    assert!(started.elapsed() < Duration::from_secs(30), "took {:?}", started.elapsed());
    result
}

#[track_caller]
fn refused(reason: &str, text: &str, format: RdfFormat) {
    let error = load(text, format).expect_err("should be refused");
    assert!(error.is_unreadable(), "{error}");
    let message = error.to_string();
    assert!(message.starts_with(&format!("Not a readable {} document: ", format.constant_name())), "{message}");
    assert!(message.contains(reason), "{message}");
}

fn label(dtd: &str, label: &str) -> String {
    format!("{dtd}{ROOT}<rdf:Description rdf:about=\"#A\"><rdfs:label>{label}</rdfs:label></rdf:Description></rdf:RDF>")
}

/// A DTD with the entities a0 (with this value) to a15, each of which refers `times` times to the one before.
fn nested_entities(first: &str, times: usize) -> String {
    let mut dtd = format!("<!DOCTYPE rdf:RDF [<!ENTITY a0 \"{first}\">");
    for i in 1..=15 {
        dtd.push_str(&format!("<!ENTITY a{i} \"{}\">", format!("&a{};", i - 1).repeat(times)));
    }
    dtd + "]>"
}

#[test]
fn entities_cannot_make_a_document_huge() {
    refused("too large", &label(&nested_entities("lol", 10), "&a15;"), RdfFormat::RdfXml);
    refused("contains itself", &label("<!DOCTYPE rdf:RDF [<!ENTITY a \"&a;\">]>", "&a;"), RdfFormat::RdfXml);
}

#[test]
fn entities_that_double_without_text_are_harmless() -> Result<()> {
    load(&label(&nested_entities("", 100), "x&a15;"), RdfFormat::RdfXml)?;
    Ok(())
}

#[test]
fn external_entities_are_never_read() {
    let dtd = "<!DOCTYPE rdf:RDF [<!ENTITY e SYSTEM \"file:///ä\">]>";
    refused("the entity &e; is not defined", &label(dtd, "&e;"), RdfFormat::RdfXml);
}

#[test]
fn a_second_dtd_cannot_bring_entities_past_the_limits() {
    let dtd = nested_entities("lol", 10);
    for xml in [
        label(&format!("<!DOCTYPE rdf:RDF>{dtd}"), ""),
        label(&dtd.replace("DOCTYPE", "doctype"), "&a15;"),
        label("", &format!("{dtd}&a15;")),
    ] {
        refused("", &xml, RdfFormat::RdfXml);
    }
}

#[test]
fn broken_entity_definitions_do_not_slow_down_loading() {
    let end = "</rdf:RDF>";
    let broken = "<!ENTITY a \"x\" ".repeat(100_000);
    refused("", &format!("<!DOCTYPE rdf:RDF [{broken}]>{ROOT}{end}"), RdfFormat::RdfXml);
    let open = "<!ENTITY a \"x\">".repeat(1000);
    refused("does not end", &format!("<!DOCTYPE rdf:RDF [{open}{ROOT}{end}"), RdfFormat::RdfXml);
    let ampersands = "&".repeat(1_000_000);
    refused("", &format!("{ROOT}<rdf:Description rdf:about=\"{ampersands}\"/>{end}"), RdfFormat::RdfXml);
}

#[test]
fn many_wrong_values_do_not_slow_down_loading() -> Result<()> {
    let n = 5_000;
    // the escapes keep the search for the line of each IRI from finding it
    let nodes: Vec<String> =
        (0..n).map(|i| format!("{{\"@id\":\"http://x/\\u00e4 {i}\",\"http://x/p\":\"v\"}}")).collect();
    let doc = load(&format!("[{}]", nodes.join(",\n")), RdfFormat::JsonLd)?;
    assert_eq!(doc.load_issues().len(), n);
    let integer = "<http://www.w3.org/2001/XMLSchema#integer>";
    let lines: String = (0..n).map(|i| format!("<http://x/{i}> <http://x/p> \"ä{i}\"^^{integer} .\n")).collect();
    let doc = load(&lines, RdfFormat::NTriples)?;
    assert_eq!(doc.load_issues().last().map(LoadIssue::line), Some(n));
    Ok(())
}

#[test]
fn a_file_cut_off_in_the_middle_is_refused() {
    refused("ends inside an element", &label("", "x").replace("</rdf:RDF>", ""), RdfFormat::RdfXml);
    refused("more than one root element", &label("", "x").repeat(2), RdfFormat::RdfXml);
}

#[test]
fn deep_nesting_is_refused() {
    let n = 100_000;
    let xml = format!("{ROOT}{}", "<rdf:Description><rdfs:seeAlso>".repeat(n));
    refused("levels deep", &xml, RdfFormat::RdfXml);
    refused("levels deep", &format!("<http://x/a> <http://x/p> {}", "(".repeat(n)), RdfFormat::Turtle);
    refused("levels deep", &"[".repeat(n), RdfFormat::JsonLd);
}

#[test]
fn deeply_nested_blank_nodes_can_be_hashed_and_saved() -> Result<()> {
    let mut chain = "<http://x/a> <http://x/p> _:b0 .\n".to_string();
    for i in 0..30_000 {
        chain.push_str(&format!("_:b{i} <http://x/p> _:b{} .\n", i + 1));
    }
    let doc = load(&chain, RdfFormat::NTriples)?;
    assert_eq!(doc.content_hash()?.len(), 64);
    // the writers here do not nest blank nodes, so unlike the reference's they have no limit
    let turtle = doc.serialize(RdfFormat::Turtle, Links::BothDirections)?;
    assert_eq!(load(&turtle, RdfFormat::Turtle)?.content_hash()?, doc.content_hash()?);
    Ok(())
}

#[test]
fn what_is_saved_can_be_read_again() -> Result<()> {
    let rdf = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
    let mut nodes = "<http://x/a> <http://x/p> _:b0 .\n".to_string();
    let mut lists = "<http://x/a> <http://x/p> _:l0 .\n".to_string();
    let mut namespaces = String::new();
    for i in 0..150 {
        nodes.push_str(&format!("_:b{i} <http://x/p> _:b{} .\n", i + 1));
        let rest = if i < 149 { format!("_:l{}", i + 1) } else { format!("<{rdf}nil>") };
        lists.push_str(&format!("_:l{i} <{rdf}first> _:e{i} .\n_:l{i} <{rdf}rest> {rest} .\n"));
        lists.push_str(&format!("_:e{i} <{rdf}first> \"v\" .\n_:e{i} <{rdf}rest> <{rdf}nil> .\n"));
        // the RDF/XML parser reads at most 128 namespaces declared at a time
        namespaces
            .push_str(&format!("<http://x/a> <http://x/{i}/p> \"v\" .\n<http://x/a> <http://x/{i}/p> _:n{i} .\n"));
    }
    for text in [nodes, lists, namespaces] {
        let doc = load(&text, RdfFormat::NTriples)?;
        for format in
            [RdfFormat::RdfXml, RdfFormat::JsonLd, RdfFormat::Turtle, RdfFormat::NTriples, RdfFormat::CanonicalTurtle]
        {
            let saved = doc.serialize(format, Links::BothDirections)?;
            assert_eq!(load(&saved, format)?.content_hash()?, doc.content_hash()?, "{format:?}");
        }
    }
    Ok(())
}

#[test]
fn a_long_chain_of_classes_does_not_use_up_the_memory() -> Result<()> {
    let sub = "<http://www.w3.org/2000/01/rdf-schema#subClassOf>";
    let mut chain: String = (0..20_000).map(|i| format!("<http://x/c{i}> {sub} <http://x/c{}> .\n", i + 1)).collect();
    chain.push_str("<http://x/a> <http://www.w3.org/1999/02/22-rdf-syntax-ns#type> <http://x/c0> .\n");
    let doc = load(&chain, RdfFormat::NTriples)?;
    let rdf_type = RdfTerm::iri("http://www.w3.org/1999/02/22-rdf-syntax-ns#type");
    assert!(doc.graph().contains(&RdfTerm::iri("http://x/a"), &rdf_type, &RdfTerm::iri("http://x/c20000")));
    Ok(())
}

#[test]
fn external_contexts_are_never_loaded() -> Result<()> {
    let server = TcpListener::bind("127.0.0.1:0")?;
    let address = format!("http://127.0.0.1:{}/c", server.local_addr()?.port());
    for context in [format!("\"{address}\""), format!("[\"{address}\"]"), format!("{{\"@import\":\"{address}\"}}")] {
        let json = format!("{{\"@context\":{context},\"@id\":\"http://x/a\",\"p\":\"v\"}}");
        refused(&format!("external context <{address}>"), &json, RdfFormat::JsonLd);
    }
    server.set_nonblocking(true)?;
    assert_eq!(server.accept().expect_err("no request").kind(), ErrorKind::WouldBlock);
    Ok(())
}
