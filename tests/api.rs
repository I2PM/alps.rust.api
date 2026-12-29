//! The API as an application uses it (a port of the reading, editing and saving part of alps.net.api's ApiTests). That
//! the results equal the other libraries' is checked by the conformance tests.

mod common;

use std::sync::{Arc, Mutex};

use alps_api::*;

const TTL: &str = r#"
@prefix pass: <http://www.i2pm.net/standard-pass-ont#> .
<http://example.org/m#M> a pass:PASSProcessModel ; pass:contains <http://example.org/m#S> .
<http://example.org/m#S> a pass:FullySpecifiedSubject ; pass:hasModelComponentID "S" ;
    pass:containsBaseBehavior <http://example.org/m#B> .
<http://example.org/m#B> a pass:SubjectBaseBehavior ; pass:contains <http://example.org/m#A>, <http://example.org/m#E> .
<http://example.org/m#A> a pass:DoState ; pass:hasModelComponentID "A" .
<http://example.org/m#E> a pass:DoState, pass:EndState ; pass:hasModelComponentID "E" .
<http://example.org/m#T> a pass:DoTransition ; pass:hasSourceState <http://example.org/m#A> ;
    pass:hasTargetState <http://example.org/m#E> ; pass:belongsTo <http://example.org/m#B> .
"#;

fn parse_ttl() -> PassDocument {
    PassDocument::parse(TTL, &ParseOptions::new().format(RdfFormat::Turtle)).expect("Turtle")
}

fn by_id<T: ElementView>(doc: &PassDocument, id: &str) -> T {
    doc.element_by_id_of::<T>(id).unwrap_or_else(|| panic!("no element {id} of that kind"))
}

#[test]
fn parses_text_and_reads_links_from_both_ends() {
    let doc = parse_ttl();
    assert!(doc.element_by_id("S").unwrap().cast::<Subject>().is_some());
    assert!(doc.element_by_id_of::<Subject>("S").is_some());
    let a: State = by_id(&doc, "A");
    let out: Vec<String> = a.outgoing_transitions().iter().map(|t| t.iri().to_string()).collect();
    assert_eq!(out, ["http://example.org/m#T"]);
    assert_eq!(a.kind(), StateKind::Do);
    assert_eq!(a.kind().constant_name(), "DO");
    assert!(by_id::<State>(&doc, "E").is_end_state());
    assert!(a.has_type(standard_pass::State));
    let t = doc.element("http://example.org/m#T").unwrap().cast::<Transition>().unwrap();
    assert_eq!(t.source(), Some(a.clone()));
    assert_eq!(t.behavior().map(|b| b.iri().to_string()).as_deref(), Some("http://example.org/m#B"));
    assert_eq!(
        t.behavior().and_then(|b| b.subject()).map(|s| s.iri().to_string()).as_deref(),
        Some("http://example.org/m#S")
    );
    assert_eq!(doc.process_models().len(), 1);
    assert_eq!(doc.process_models()[0].subjects()[0].base_behavior().map(|b| b.kind()), Some(BehaviorKind::Base));
    assert_eq!(doc.elements_of::<State>().len(), 2);
    assert_eq!(a.view_type(), ViewType::State);
    assert_eq!(a.to_string(), "State(http://example.org/m#A)");
    assert_eq!(a.as_element().to_string(), "State(http://example.org/m#A)");
}

#[test]
fn refuses_invalid_iris_in_strict_mode_and_repairs_them_otherwise() {
    let xml = r#"<?xml version="1.0"?><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"
      xmlns:pass="http://www.i2pm.net/standard-pass-ont#"><pass:PASSProcessModel rdf:about="http://example.org/SID 1#M"/></rdf:RDF>"#;
    match PassDocument::parse(xml, &ParseOptions::new().iri_handling(IriHandling::Strict)) {
        Err(Error::InvalidIris { issues }) => {
            assert_eq!(issues.len(), 1);
            assert_eq!(issues[0].kind(), LoadIssueKind::IriInvalid);
        }
        other => panic!("expected InvalidIris, got {other:?}"),
    }
    let reported = Arc::new(Mutex::new(Vec::new()));
    let sink = reported.clone();
    let doc =
        PassDocument::parse(xml, &ParseOptions::new().on_issue(move |i| sink.lock().unwrap().push(i.clone()))).unwrap();
    let models: Vec<String> = doc.process_models().iter().map(|m| m.iri().to_string()).collect();
    assert_eq!(models, ["http://example.org/SID%201#M"]);
    assert_eq!(doc.load_issues().len(), 1);
    assert_eq!(reported.lock().unwrap().len(), 1);
    assert_eq!(
        doc.load_issues()[0].to_string(),
        "IRI_REPAIRED: line 2: invalid IRI <http://example.org/SID 1#M> repaired to <http://example.org/SID%201#M>"
    );
}

#[test]
fn rejects_files_that_are_no_rdf() {
    for (text, name) in [
        ("<html><body/></html>", "page.xml"),
        ("{ not json", "x.jsonld"),
        ("this is no turtle", "x.ttl"),
        ("plain text", "x.txt"),
    ] {
        let result = PassDocument::parse(text, &ParseOptions::new().name(name));
        assert!(matches!(result, Err(Error::Unreadable { .. })), "{name}: {result:?}");
    }
    assert!(matches!(PassDocument::load("does/not/exist.owl"), Err(Error::Io(_))));
}

#[test]
fn creates_edits_and_saves_in_every_format() -> Result<()> {
    let doc = PassDocument::create("http://example.org/new");
    let layer = doc.create_process_model("Model")?.create_layer("Base", LayerKind::Base)?;
    let shop = layer.create_subject("Shop", SubjectKind::FullySpecified)?;
    let sbd = shop.create_base_behavior("SBD")?;
    let a = sbd.create_state("A", StateKind::Do)?;
    let b = sbd.create_state("B", StateKind::Do)?;
    b.set_end_state(true)?;
    sbd.create_transition("AB", &a, &b, None)?;
    assert_eq!(sbd.initial_state(), Some(a.clone()));
    a.set_label(Some("Anfang \"A\"\nzwei Zeilen"), "de");
    a.set_value(
        alps::hasSimpleSimDurationMeanValue,
        Some("PT10M"),
        Some("http://www.w3.org/2001/XMLSchema#dayTimeDuration"),
    );
    let raw = doc.raw_graph();
    for format in [RdfFormat::Turtle, RdfFormat::NTriples, RdfFormat::RdfXml, RdfFormat::JsonLd] {
        let text = doc.serialize(format, Links::AsStated)?;
        let again = PassDocument::parse(&text, &ParseOptions::new().format(format).base_iri("http://example.org/new"))?;
        let what = format!("{format:?}");
        assert_eq!(again.len(), doc.len(), "{what}");
        let a2: State = by_id(&again, "A");
        assert_eq!(a2.outgoing_transitions().len(), 1, "{what}");
        assert_eq!(a2.labels(), [("de".to_string(), "Anfang \"A\"\nzwei Zeilen".to_string())], "{what}");
        assert_eq!(a2.value(alps::hasSimpleSimDurationMeanValue).as_deref(), Some("PT10M"), "{what}");
        for t in raw.triples() {
            assert!(again.contains_statement(&t.subject, &t.predicate, &t.object), "{what}: {t}");
        }
        // the same reading after the round trip
        assert_eq!(common::reading(&again), common::reading(&doc), "{what}");
    }
    let both = PassDocument::parse(
        &doc.serialize(RdfFormat::Turtle, Links::BothDirections)?,
        &ParseOptions::new().format(RdfFormat::Turtle),
    )?;
    assert!(both.len() > doc.len(), "both directions add the reverse links");
    assert_eq!(common::reading(&both), common::reading(&doc));
    Ok(())
}

#[test]
fn new_layers_and_behaviors_get_priorities() -> Result<()> {
    let doc = PassDocument::create("http://example.org/new");
    let model = doc.create_process_model("Model")?;
    let layer = model.create_layer("Base", LayerKind::Base)?;
    let shop = layer.create_subject("Shop", SubjectKind::FullySpecified)?;
    let sbd = shop.create_base_behavior("SBD")?;
    let a = sbd.create_state("A", StateKind::Do)?;
    let b = sbd.create_state("B", StateKind::Do)?;
    let ab = sbd.create_transition("AB", &a, &b, None)?;
    // As the PASS tools write it: layers numbered in creation order, behaviors 1
    assert_eq!(layer.priority(), Some(1));
    assert_eq!(model.create_layer("Extension", LayerKind::Extension)?.priority(), Some(2));
    layer.set_priority(Some(7));
    assert_eq!(model.create_layer("Third", LayerKind::Standard)?.priority(), Some(8));
    assert_eq!(sbd.priority(), Some(1));
    sbd.set_priority(Some(3));
    assert_eq!(sbd.priority(), Some(3));
    assert_eq!(ab.priority(), None);
    ab.set_priority(Some(2));
    assert_eq!(ab.priority(), Some(2));
    assert!(doc.validate().of_rule("behavior-priority").is_empty());
    assert!(doc.validate().of_rule("layer-priority").is_empty());
    sbd.set_priority(None);
    assert_eq!(sbd.priority(), None);
    Ok(())
}

#[test]
fn finds_elements_by_id_and_kind() -> Result<()> {
    let doc = PassDocument::create("http://example.org/new");
    let layer = doc.create_process_model("Model")?.create_layer("Base", LayerKind::Base)?;
    let customer = layer.create_subject("Customer", SubjectKind::FullySpecified)?;
    let sbd = customer.create_base_behavior("SBD_Customer")?;
    assert_eq!(doc.element_by_id_of::<Subject>("Customer"), Some(customer.clone()));
    assert_eq!(doc.element_by_id_of::<SubjectBehavior>("SBD_Customer"), Some(sbd.clone()));
    assert_eq!(doc.element_by_id_of::<State>("Customer"), None, "not of that kind");
    assert_eq!(doc.element_by_id_of::<Subject>("Nobody"), None);
    // Several elements with one ID: of those of the kind, the one with the smallest IRI
    let dup = sbd.create_state("Dup", StateKind::Do)?;
    dup.set_id(Some("Customer"));
    assert_eq!(doc.element_by_id_of::<Subject>("Customer"), Some(customer.clone()));
    assert_eq!(doc.element_by_id_of::<State>("Customer"), Some(dup.clone()));
    assert_eq!(doc.element_by_id("Customer"), Some(customer.as_element().clone()), "smallest IRI of all");
    Ok(())
}

#[test]
fn saves_and_loads_files() -> Result<()> {
    let dir = std::env::temp_dir().join(format!("alps-api-tests-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let doc = PassDocument::create("http://example.org/file");
    doc.create_process_model("Model")?
        .create_subject("Clerk", SubjectKind::FullySpecified)?
        .set_label(Some("Clerk"), "en");
    for name in ["m.owl", "m.ttl", "m.nt", "m.jsonld"] {
        let path = dir.join(name);
        doc.save(&path)?;
        let loaded = PassDocument::load(&path)?;
        assert_eq!(loaded.base_iri(), "http://example.org/file", "{name}");
        let models = loaded.process_models();
        assert_eq!(models.len(), 1, "{name}");
        assert_eq!(models[0].subjects()[0].label(), "Clerk", "{name}");
    }
    assert!(matches!(doc.save(dir.join("m.unknown")), Err(Error::InvalidArgument(_))));
    doc.save_with(dir.join("m.unknown"), &SaveOptions::new().format(RdfFormat::Turtle).links(Links::AsStated))?;
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

/// Every model of the conformance suite, saved in each format and loaded again, reads the same.
#[test]
fn suite_models_read_the_same_after_saving() -> Result<()> {
    let Some(suite) = common::suite() else { return Ok(()) };
    let models = suite.join("models");
    let mut count = 0;
    for model in common::files_below(&models) {
        let Ok(doc) = PassDocument::load(models.join(&model)) else { continue };
        let reading = common::reading(&doc);
        for format in [RdfFormat::Turtle, RdfFormat::NTriples, RdfFormat::RdfXml, RdfFormat::JsonLd] {
            for links in [Links::AsStated, Links::BothDirections] {
                // where the reference cannot save, or cannot read what it saved, neither can this library
                let text = match doc.serialize(format, links) {
                    Ok(text) => text,
                    // property IRIs without an XML name; a literal with a character XML 1.0 does not allow
                    Err(e)
                        if (model.ends_with("literal-property-names.ttl")
                            || model.ends_with("canonical-edge-cases.ttl"))
                            && format == RdfFormat::RdfXml =>
                    {
                        assert!(matches!(e, Error::Unwritable { .. }), "{model}: {e}");
                        continue;
                    }
                    Err(e) => panic!("{model} {format:?}: {e}"),
                };
                if model.ends_with("language-tags.owl") {
                    // a tag such as en_US is written as it is: Turtle and N-Triples cannot read it, and JSON-LD leaves
                    // out values with tags that are not well-formed (as the reference does)
                    if matches!(format, RdfFormat::Turtle | RdfFormat::NTriples) {
                        assert!(PassDocument::parse(&text, &ParseOptions::new().format(format)).is_err());
                    }
                    if format != RdfFormat::RdfXml {
                        continue;
                    }
                }
                let again = PassDocument::parse(&text, &ParseOptions::new().format(format).base_iri(doc.base_iri()))
                    .unwrap_or_else(|e| panic!("{model} {format:?}: {e}"));
                assert_eq!(common::reading(&again), reading, "{model} {format:?} {links:?}");
                if links == Links::AsStated && format != RdfFormat::JsonLd {
                    // exactly the statements (blank nodes aside)
                    let named = |d: &PassDocument| {
                        let mut v: Vec<String> = d
                            .raw_graph()
                            .triples()
                            .iter()
                            .filter(|t| !t.subject.is_blank_node() && !t.object.is_blank_node())
                            .map(|t| t.to_string())
                            .collect();
                        v.sort();
                        v
                    };
                    assert_eq!(named(&again), named(&doc), "{model} {format:?}");
                }
                // saving again gives the same text (blank nodes get new labels, so their order may change)
                if !text.contains("_:") && !text.contains("nodeID") {
                    assert_eq!(again.serialize(format, links)?, text, "{model} {format:?} {links:?}");
                }
            }
        }
        count += 1;
    }
    assert!(count > 20);
    Ok(())
}

#[test]
fn deletes_with_everything_that_goes_with_it() {
    let doc = parse_ttl();
    let revision = doc.revision();
    doc.element_by_id("S").unwrap().delete();
    assert!(doc.revision() > revision);
    assert!(doc.element_by_id("A").is_none());
    assert!(doc.element("http://example.org/m#T").is_none());
    assert!(doc.process_models()[0].subjects().is_empty());
}

#[test]
fn notices_direct_edits_of_the_raw_graph() {
    let doc = parse_ttl();
    let a: State = by_id(&doc, "A");
    assert_eq!(a.kind(), StateKind::Do);
    let revision = doc.revision();
    let ty = RdfTerm::iri("http://www.w3.org/1999/02/22-rdf-syntax-ns#type");
    assert!(doc.remove_statement(a.node(), &ty, &RdfTerm::iri(standard_pass::DoState)));
    assert!(doc.add_statement(a.node(), &ty, &RdfTerm::iri(standard_pass::SendState)));
    assert!(doc.revision() > revision);
    assert_eq!(by_id::<State>(&doc, "A").kind(), StateKind::Send);
    assert_eq!(a.kind(), StateKind::Send);
    let mut graph = doc.graph();
    assert!(graph.is_read_only());
    assert!(matches!(graph.add(a.node(), a.node(), a.node()), Err(Error::ReadOnly)));
}

#[test]
fn edits_are_checked_before_anything_changes() -> Result<()> {
    let doc = parse_ttl();
    let other = PassDocument::create("http://example.org/other");
    let stranger = other.create_process_model("M")?.create_subject("X", SubjectKind::FullySpecified)?;
    let t: Transition = by_id::<State>(&doc, "A").outgoing_transitions().remove(0);
    let len = doc.len();
    assert!(matches!(t.set_message(Some(&stranger), None), Err(Error::InvalidOperation(_))));
    let s: Subject = by_id(&doc, "S");
    assert!(matches!(s.set_extended_subject(Some(&stranger)), Err(Error::InvalidArgument(_))));
    assert!(matches!(s.create_base_behavior("B2"), Err(Error::InvalidOperation(_))));
    let b = s.base_behavior().unwrap();
    assert!(matches!(b.create_state("Z", StateKind::Other), Err(Error::InvalidArgument(_))));
    assert_eq!(doc.len(), len);
    // new elements get <base>#<id>: an ID that is taken is refused
    b.create_state("New", StateKind::Do)?;
    assert!(matches!(b.create_state("New", StateKind::Do), Err(Error::InvalidOperation(_))));
    Ok(())
}

#[test]
fn documents_can_be_shared_between_threads() -> Result<()> {
    fn shareable<T: Send + Sync>() {}
    shareable::<PassDocument>();
    shareable::<PassElement>();
    shareable::<Subject>();
    let doc = PassDocument::create("http://example.org/threads");
    let model = doc.create_process_model("M")?;
    let workers: Vec<_> = (0..4)
        .map(|w| {
            let model = model.clone();
            std::thread::spawn(move || -> Result<()> {
                for i in 0..25 {
                    let s = model.create_subject(&format!("S{w}_{i}"), SubjectKind::FullySpecified)?;
                    s.create_base_behavior(&format!("B{w}_{i}"))?.create_state(&format!("A{w}_{i}"), StateKind::Do)?;
                }
                Ok(())
            })
        })
        .collect();
    for w in workers {
        w.join().expect("worker")?;
    }
    assert_eq!(model.subjects().len(), 100);
    assert_eq!(doc.elements_of::<State>().len(), 100);
    Ok(())
}

#[test]
fn reads_language_tags_and_values_as_the_reference() {
    let ttl = r#"@prefix pass: <http://www.i2pm.net/standard-pass-ont#> .
        <http://x/m#S> a pass:FullySpecifiedSubject ; pass:hasModelComponentLabel "Kunde"@DE-de, "Customer"@en-us, "plain" ."#;
    let doc = PassDocument::parse(ttl, &ParseOptions::new().format(RdfFormat::Turtle)).unwrap();
    let s = doc.element("http://x/m#S").unwrap();
    assert_eq!(
        s.labels(),
        [
            ("".to_string(), "plain".to_string()),
            ("de-DE".to_string(), "Kunde".to_string()),
            ("en-US".to_string(), "Customer".to_string())
        ]
    );
    assert_eq!(s.label(), "Customer");
    assert_eq!(doc.element("http://x/m#S").map(|e| e.label()), Some("Customer".to_string()));
}

/// Damaged files give load issues or errors, never a panic.
#[test]
fn damaged_input_never_panics() {
    let pieces = [
        "<",
        ">",
        "\"",
        "'",
        "\\",
        "&",
        ";",
        "#",
        "@",
        "^^",
        "[",
        "]",
        "{",
        "}",
        ":",
        " ",
        "\n",
        "ä",
        "😀",
        "\u{FEFF}",
        "<?xml version=\"1.0\" encoding=\"latin1\"?>",
        "<!DOCTYPE r [<!ENTITY e \"a b\">]>",
        "&e;",
        "<!ENTITY x '%'>",
        "<rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">",
        "</rdf:RDF>",
        "rdf:about=\"x y\"",
        "rdf:ID=\"a b\"",
        " rdf:resource='",
        "rdf:parseType=\"Literal\"",
        "<p:a xmlns:p=\"http://p#\">",
        "</p:a>",
        "{\"@id\": \"a b\", ",
        "\"@context\": {\"x\": \"http://x y/\"}",
        "}",
        "[",
        "]",
        ",",
        "\"x\"^^<http://www.w3.org/2001/XMLSchema#int>",
        "<http://x/a b>",
        "<http://x/a>",
        "\"\"\"",
        "@prefix p: <http://p#> .",
        "p:a",
        ".",
        "_:b",
        "\\u00",
        "\\U0001F600",
        "%",
        "%2",
        "xml:lang=\"EN-us\"",
        "\r",
    ];
    let mut seed: u64 = 0x2545_F491_4F6C_DD1D;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for round in 0..20000 {
        let n = (next() % 25) as usize;
        let text: String = (0..n).map(|_| pieces[(next() % pieces.len() as u64) as usize]).collect();
        let format = [RdfFormat::RdfXml, RdfFormat::Turtle, RdfFormat::NTriples, RdfFormat::JsonLd][round % 4];
        for options in [ParseOptions::new().format(format), ParseOptions::new().name("x.owl")] {
            if let Ok(doc) = PassDocument::parse(&text, &options) {
                let _ = common::reading(&doc);
                let _ = doc.serialize(RdfFormat::RdfXml, Links::BothDirections);
            }
        }
        let bytes: Vec<u8> = text.bytes().map(|b| if next() % 7 == 0 { (next() % 256) as u8 } else { b }).collect();
        let _ = PassDocument::parse_bytes(&bytes, &ParseOptions::new().name("x.owl"));
    }
}

/// XML literals as the reference reads them (Java's output for this document): comments and processing
/// instructions kept, only the namespaces in use declared, Jena's escaping, line breaks and attribute white space
/// normalized, entities of the document's DTD expanded, empty literals read.
#[test]
fn reads_xml_literals_as_the_reference() {
    let xml = [
        "<?xml version=\"1.0\"?>",
        "<!DOCTYPE rdf:RDF [ <!ENTITY e \"ent-val\"> ]>",
        "<rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\" xmlns:p=\"http://p/\" xmlns:x=\"http://x/\" \
         xmlns=\"http://d/\">",
        "<rdf:Description rdf:about=\"http://ex.org/b\">",
        "  <p:c1 rdf:parseType=\"Literal\"><!-- top --><a xmlns=\"\">x<!--in & <side> --></a><!----></p:c1>",
        "  <p:c2 rdf:parseType=\"Literal\">line1",
        "line2<b xmlns=\"\" k=\"v1",
        "v2\tt\" j=\"&#10;&#9;\">z</b><?pi  some data ?><![CDATA[<cd>&]]></p:c2>",
        "  <p:c3 rdf:parseType=\"Literal\"><x:q xmlns:y=\"http://y/\" y:a=\"1\"><!-- multi",
        "line --></x:q></p:c3>",
        "  <p:c4 rdf:parseType=\"Literal\">&e; <c>&e;</c><!-- e --></p:c4>",
        "  <p:c5 rdf:ID=\"st\" rdf:parseType=\"Literal\"><d/><!-- reified --></p:c5>",
        "  <p:c6 rdf:parseType=\"Literal\"></p:c6>",
        "  <p:c7 rdf:parseType=\"Literal\"/>",
        "  <p:e1 rdf:parseType=\"Literal\"><a k=\"&#13;&#10;&#9;&lt;&gt;&amp;&quot;'\">&#13;\"&gt;</a></p:e1>",
        "  <p:e2 rdf:parseType=\"Literal\"><a xml:lang=\"de\" xmlns:z=\"http://z/\"><z:b/><?empty?><?t\tx?></a></p:e2>",
        "  <p:e3 xmlns:w=\"http://w/\" rdf:parseType=\"Literal\"><w:i>1</w:i><!-- c --></p:e3>",
        "  <p:e4 rdf:parseType=\"Literal\">  <!-- lead -->  </p:e4>",
        "</rdf:Description>",
        "</rdf:RDF>",
    ]
    .join("\r\n");
    let doc = PassDocument::parse(&xml, &ParseOptions::new().format(RdfFormat::RdfXml)).expect("RDF/XML");
    let nt = doc.serialize(RdfFormat::NTriples, Links::AsStated).expect("N-Triples");
    let literal = |p: &str| {
        let prefix = format!("<http://ex.org/b> <http://p/{p}> \"");
        let line = nt.lines().find(|l| l.starts_with(&prefix)).unwrap_or_else(|| panic!("no {p} in\n{nt}"));
        line[prefix.len()..line.rfind("\"^^").expect("a typed literal")].to_string()
    };
    assert_eq!(literal("c1"), r#"<!-- top --><a>x<!--in & <side> --></a><!---->"#);
    assert_eq!(literal("c2"), r#"line1\nline2<b j=\"\n\t\" k=\"v1 v2 t\">z</b><?pi some data ?>&lt;cd&gt;&amp;"#);
    assert_eq!(
        literal("c3"),
        r#"<x:q xmlns:x=\"http://x/\" xmlns:y=\"http://y/\" y:a=\"1\"><!-- multi\nline --></x:q>"#
    );
    assert_eq!(literal("c4"), r#"ent-val <c xmlns=\"http://d/\">ent-val</c><!-- e -->"#);
    assert_eq!(literal("c5"), r#"<d xmlns=\"http://d/\"></d><!-- reified -->"#);
    assert_eq!(literal("c6"), "");
    assert_eq!(literal("c7"), "");
    assert_eq!(literal("e1"), r#"<a xmlns=\"http://d/\" k=\"\r\n\t&lt;>&amp;&quot;'\">\r\"&gt;</a>"#);
    assert_eq!(
        literal("e2"),
        r#"<a xmlns=\"http://d/\" xmlns:xml=\"http://www.w3.org/XML/1998/namespace\" xml:lang=\"de\"><z:b xmlns:z=\"http://z/\"></z:b><?empty ?><?t x?></a>"#
    );
    assert_eq!(literal("e3"), r#"<w:i xmlns:w=\"http://w/\">1</w:i><!-- c -->"#);
    assert_eq!(literal("e4"), "  <!-- lead -->  ");
    assert!(nt.contains(
        r#"<http://www.w3.org/1999/02/22-rdf-syntax-ns#object> "<d xmlns=\"http://d/\"></d><!-- reified -->""#
    ));
}

/// RDF/XML that could not be read back is refused, as the reference refuses it (Java: "Could not write the
/// document as RDF_XML: Not an RDF IRI: <urn:x-props:>"); the other formats write such properties.
#[test]
fn refuses_rdf_xml_for_properties_without_an_xml_name() -> Result<()> {
    let ttl = "<http://ex.org/s> <http://example.org/props/9> \"four\" ; <urn:x-props:limit-5> \"five\" .";
    let doc = PassDocument::parse(ttl, &ParseOptions::new().format(RdfFormat::Turtle))?;
    match doc.serialize(RdfFormat::RdfXml, Links::AsStated) {
        Err(e @ Error::Unwritable { .. }) => {
            assert_eq!(e.to_string(), "Could not write the document as RDF_XML: Not an RDF IRI: <urn:x-props:>")
        }
        other => panic!("not refused: {other:?}"),
    }
    let path = std::env::temp_dir().join(format!("alps-unwritable-{}.owl", std::process::id()));
    assert!(matches!(doc.save(&path), Err(Error::Unwritable { .. })));
    assert!(!path.exists(), "nothing written");
    let doc = PassDocument::parse(
        "<http://ex.org/s> <http://example.org/props/9> \"four\" .",
        &ParseOptions::new().format(RdfFormat::Turtle),
    )?;
    let e = doc.serialize(RdfFormat::RdfXml, Links::AsStated).expect_err("refused");
    assert_eq!(e.to_string(), "Could not write the document as RDF_XML: http://example.org/props/9");
    for format in [RdfFormat::Turtle, RdfFormat::NTriples, RdfFormat::JsonLd] {
        let text = doc.serialize(format, Links::AsStated)?;
        let again = PassDocument::parse(&text, &ParseOptions::new().format(format))?;
        assert_eq!(again.len(), doc.len(), "{format:?}");
    }
    Ok(())
}

#[test]
fn refuses_rdf_xml_for_characters_xml_does_not_allow() -> Result<()> {
    let ttl = r#"<http://ex.org/s> <http://ex.org/p> "control \u0001 char", "tab\tline\nreturn\r" ."#;
    let doc = PassDocument::parse(ttl, &ParseOptions::new().format(RdfFormat::Turtle))?;
    let e = doc.serialize(RdfFormat::RdfXml, Links::AsStated).expect_err("refused");
    assert!(matches!(e, Error::Unwritable { .. }), "{e}");
    assert_eq!(e.to_string(), "Could not write the document as RDF_XML: cannot encode (char) U+0001 in context XML");
    let path = std::env::temp_dir().join(format!("alps-not-xml-{}.owl", std::process::id()));
    assert!(doc.save(&path).is_err());
    assert!(!path.exists(), "nothing written");
    for format in [RdfFormat::Turtle, RdfFormat::NTriples, RdfFormat::JsonLd, RdfFormat::CanonicalTurtle] {
        doc.serialize(format, Links::AsStated)?;
    }
    // tab, line feed and carriage return alone are fine
    let ok = PassDocument::parse(
        r#"<http://ex.org/s> <http://ex.org/p> "tab\tline\nreturn\r" ."#,
        &ParseOptions::new().format(RdfFormat::Turtle),
    )?;
    ok.serialize(RdfFormat::RdfXml, Links::AsStated)?;
    Ok(())
}

/// Tools list the behavior of an extension in the extended subject too, for tools that only know standard PASS.
#[test]
fn behaviors_listed_twice_belong_to_the_extension() -> Result<()> {
    for name in ["A_Guard", "Z_Guard"] {
        // sorted before and after the shop
        let model = PassDocument::create("http://example.org/twice").create_process_model("M")?;
        let customer = model.create_subject("Customer", SubjectKind::FullySpecified)?;
        let shop = model.create_subject("Shop", SubjectKind::FullySpecified)?;
        let order = model.create_message_specification("Order")?;
        let c = customer.create_base_behavior("SBD_Customer")?;
        let (c1, c2) = (c.create_state("C1", StateKind::Send)?, c.create_state("C2", StateKind::Do)?);
        c.create_transition("Send", &c1, &c2, None)?.set_message(Some(&shop), Some(&order))?;
        let guard = model.create_subject(name, SubjectKind::GuardExtension)?;
        guard.set_extended_subject(Some(&shop))?;
        let behavior = guard.create_behavior("SBD_Guard", BehaviorKind::Guard)?;
        shop.add_related("http://www.i2pm.net/standard-pass-ont#containsBehavior", &behavior)?;
        assert_eq!(behavior.subject(), Some(guard));
        assert_eq!(shop.behaviors(), vec![behavior.clone()]);

        let (g1, g2) = (behavior.create_state("G1", StateKind::Receive)?, behavior.create_state("G2", StateKind::Do)?);
        behavior.create_transition("Receive", &g1, &g2, None)?.set_message(Some(&customer), Some(&order))?;
        assert_eq!(model.message_exchanges().len(), 1, "the exchange with the shop serves the guard too");
        let snap = model.snapshot();
        let receive = snap.subject("Shop").unwrap().behaviors()[0].transitions()[0];
        let sends = snap.matching_sends(&receive);
        assert_eq!(sends.iter().map(|t| t.id()).collect::<Vec<_>>(), [Some("Send")]);
        assert_eq!(snap.matching_receives(&sends[0]).len(), 1);
    }
    Ok(())
}
