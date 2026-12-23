//! The canonical Turtle form and the content hash (alps.conformance FORMAT.md, canonical.ttl); a port of alps.java.api's
//! CanonicalTurtleTest. That every model of the suite gives the reference's text is checked by the conformance tests.

use alps_api::*;

const PREFIXES: &str = "\
@prefix alps: <http://www.imi.kit.edu/abstract-pass-ont#> .
@prefix owl: <http://www.w3.org/2002/07/owl#> .
@prefix pass: <http://www.i2pm.net/standard-pass-ont#> .
@prefix rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
";

fn turtle(text: &str) -> PassDocument {
    PassDocument::parse(text, &ParseOptions::new().format(RdfFormat::Turtle).base_iri("http://example.org/"))
        .expect("Turtle")
}

fn canonical(doc: &PassDocument) -> String {
    doc.serialize(RdfFormat::CanonicalTurtle, Links::default()).expect("canonical Turtle")
}

/// A fresh folder for this test's files.
fn temp_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("alps-canonical-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp folder");
    dir
}

/// Whether a text looks like a content hash: 64 lowercase hexadecimal digits.
fn is_hex_sha256(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[test]
fn layout_prefixes_and_escaping() {
    let doc = turtle(&format!(
        "{PREFIXES}{}",
        r#"@prefix : <http://example.org/m#> .
:Model a pass:PASSProcessModel ; pass:hasModelComponentLabel "Order", "Bestellung"@de .
:S pass:hasModelComponentComment "tab\there \"quoted\" back\\slash\nline\u0001end" .
:S <http://example.org/other#p> "1.0"^^xsd:decimal , "x"^^<http://example.org/dt> .
:S pass:hasModelComponentID "a.b" ; rdfs:seeAlso <http://example.org/m#a.b> .
"#
    ));
    let expected = format!(
        "@prefix : <http://example.org/m#> .\n{PREFIXES}{}",
        r#"
:Model pass:hasModelComponentLabel "Bestellung"@de .
:Model pass:hasModelComponentLabel "Order" .
:Model a pass:PASSProcessModel .

:S <http://example.org/other#p> "1.0"^^xsd:decimal .
:S <http://example.org/other#p> "x"^^<http://example.org/dt> .
:S pass:hasModelComponentComment "tab\there \"quoted\" back\\slash\nline\u0001end" .
:S pass:hasModelComponentID "a.b" .
:S rdfs:seeAlso <http://example.org/m#a.b> .
"#
    );
    assert_eq!(canonical(&doc), expected);
}

#[test]
fn no_default_prefix_when_models_differ() {
    let doc = turtle(&format!(
        "{PREFIXES}<http://example.org/a#M> a pass:PASSProcessModel .\n<http://example.org/b/M> a pass:PASSProcessModel .\n"
    ));
    let text = canonical(&doc);
    assert!(text.starts_with(&format!("{PREFIXES}\n<http://example.org/a#M> a pass:PASSProcessModel .\n")), "{text}");
}

#[test]
fn stable_across_formats_and_reloads() -> Result<()> {
    let doc = turtle(&format!(
        "{PREFIXES}{}",
        r#"<http://example.org/m#M> a pass:PASSProcessModel ; pass:contains <http://example.org/m#S> .
<http://example.org/m#S> a pass:FullySpecifiedSubject ; pass:hasModelComponentLabel "Kunde"@de, "Customer"@en .
<http://example.org/m#C> rdfs:subClassOf [ a owl:Restriction ; owl:onProperty <http://example.org/m#p> ;
        owl:someValuesFrom [ a owl:Class ; owl:oneOf ( "a" "b" ) ] ] .
"#
    ));
    let text = canonical(&doc);
    let hash = doc.content_hash()?;
    assert!(is_hex_sha256(&hash), "{hash}");
    let dir = temp_dir("formats");
    for name in ["m.ttl", "m.nt", "m.jsonld", "m.owl"] {
        doc.save(dir.join(name))?;
        let again = PassDocument::load(dir.join(name))?;
        assert_eq!(canonical(&again), text, "{name}");
        assert_eq!(again.content_hash()?, hash, "{name}");
    }
    doc.save_in(dir.join("c.ttl"), RdfFormat::CanonicalTurtle)?;
    assert_eq!(std::fs::read_to_string(dir.join("c.ttl"))?, text);
    assert_eq!(canonical(&PassDocument::load(dir.join("c.ttl"))?), text, "loading the canonical form changes nothing");
    // read as what it is: Turtle
    let parsed = PassDocument::parse(&text, &ParseOptions::new().format(RdfFormat::CanonicalTurtle))?;
    assert_eq!(parsed.content_hash()?, hash);
    let _ = std::fs::remove_dir_all(dir);
    Ok(())
}

#[test]
fn blank_nodes_get_names_from_their_content() {
    // Two identical restrictions on one class, each with a nested list: names must be distinct and consistent
    let text = format!(
        "{PREFIXES}{}",
        r#"<http://example.org/m#M> a pass:PASSProcessModel .
<http://example.org/m#C> rdfs:subClassOf [ a owl:Restriction ; owl:onProperty <http://example.org/m#p> ;
        owl:someValuesFrom [ a owl:Class ; owl:oneOf ( "a" "b" ) ] ] ,
    [ a owl:Restriction ; owl:onProperty <http://example.org/m#p> ;
        owl:someValuesFrom [ a owl:Class ; owl:oneOf ( "a" "b" ) ] ] ,
    [ a owl:Restriction ; owl:onProperty <http://example.org/m#q> ] .
"#
    );
    let first = canonical(&turtle(&text));
    assert_eq!(canonical(&turtle(&first)), first, "the canonical form of the canonical form is itself");
    let named_twice = first.lines().any(|l| {
        l.strip_prefix(":C rdfs:subClassOf _:b").and_then(|r| r.strip_suffix("_2 .")).is_some_and(|name| {
            name.len() == 16 && name.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
    });
    assert!(named_twice, "{first}");
    // Each blank node has exactly one name and appears as subject in one group
    let mut subjects: Vec<&str> =
        first.lines().filter(|l| l.starts_with("_:")).map(|l| &l[..l.find(' ').unwrap()]).collect();
    subjects.dedup();
    assert_eq!(subjects.len(), 3 + 2 + 2 * 2, "{first}"); // 3 restrictions, 2 classes, 2 lists of 2 cells
    // Statement order in the input does not matter
    let reordered = format!(
        "{PREFIXES}{}",
        r#"<http://example.org/m#C> rdfs:subClassOf [ a owl:Restriction ; owl:onProperty <http://example.org/m#q> ] ,
    [ owl:someValuesFrom [ owl:oneOf ( "a" "b" ) ; a owl:Class ] ; owl:onProperty <http://example.org/m#p> ; a owl:Restriction ] ,
    [ a owl:Restriction ; owl:onProperty <http://example.org/m#p> ;
        owl:someValuesFrom [ a owl:Class ; owl:oneOf ( "a" "b" ) ] ] .
<http://example.org/m#M> a pass:PASSProcessModel .
"#
    );
    assert_eq!(canonical(&turtle(&reordered)), first);
}

#[test]
fn shared_blank_nodes_are_refused() -> Result<()> {
    let doc = turtle(&format!(
        "{PREFIXES}{}",
        r#"_:x a owl:Restriction .
<http://example.org/A> rdfs:subClassOf _:x .
<http://example.org/B> rdfs:subClassOf _:x .
"#
    ));
    assert!(matches!(doc.content_hash(), Err(Error::Unwritable { .. })));
    let e = doc.serialize(RdfFormat::CanonicalTurtle, Links::default()).unwrap_err();
    assert!(matches!(e, Error::Unwritable { .. }), "{e}");
    assert!(e.to_string().contains("several statements"), "{e}");
    let dir = temp_dir("refused");
    assert!(doc.save_in(dir.join("refused.ttl"), RdfFormat::CanonicalTurtle).is_err());
    assert!(!dir.join("refused.ttl").exists(), "nothing written");
    // Other formats still work
    doc.save(dir.join("ok.ttl"))?;
    let _ = std::fs::remove_dir_all(dir);
    Ok(())
}

#[test]
fn blank_nodes_that_reach_themselves_are_refused() {
    let doc = turtle(&format!("{PREFIXES}_:x rdfs:subClassOf _:y .\n_:y rdfs:subClassOf _:x .\n"));
    let e = doc.content_hash().unwrap_err();
    assert!(e.to_string().contains("reach themselves"), "{e}");
}

#[test]
fn any_change_changes_the_hash() -> Result<()> {
    let doc = turtle(&format!("{PREFIXES}<http://example.org/m#M> a pass:PASSProcessModel .\n"));
    let before = doc.content_hash()?;
    doc.process_models()[0].set_label(Some("x"), "en");
    assert_ne!(doc.content_hash()?, before);
    doc.process_models()[0].set_label(None, "en");
    assert_eq!(doc.content_hash()?, before);
    Ok(())
}

#[test]
fn long_lists_need_no_deep_recursion() -> Result<()> {
    let items: Vec<String> = (0..20_000).map(|i| format!("\"{i}\"")).collect();
    let doc = turtle(&format!("{PREFIXES}<http://example.org/m#C> owl:oneOf ( {} ) .\n", items.join(" ")));
    assert!(is_hex_sha256(&doc.content_hash()?));
    Ok(())
}

#[test]
fn language_tags_turtle_cannot_write_are_refused() -> Result<()> {
    let xml = r#"<?xml version="1.0"?>
<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#" xmlns:rdfs="http://www.w3.org/2000/01/rdf-schema#">
  <rdf:Description rdf:about="http://example.org/m#S"><rdfs:label xml:lang="en_US">Customer</rdfs:label></rdf:Description>
</rdf:RDF>"#;
    let doc = PassDocument::parse(xml, &ParseOptions::new().format(RdfFormat::RdfXml))?;
    let e = doc.content_hash().unwrap_err();
    assert!(matches!(e, Error::Unwritable { .. }), "{e}");
    assert_eq!(e.to_string(), "Cannot write canonical Turtle: the language tag \"en_US\" cannot be written in Turtle");
    assert!(doc.serialize(RdfFormat::CanonicalTurtle, Links::default()).is_err());
    doc.serialize(RdfFormat::NTriples, Links::default())?; // other formats still write it
    Ok(())
}
