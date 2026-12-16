//! Snapshots (a port of alps.net.api's SnapshotTests). That snapshots equal the other libraries' is checked by the
//! conformance tests (snapshot.txt).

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

#[test]
fn copies_the_model_into_linked_immutable_objects() {
    let doc = PassDocument::parse(TTL, &ParseOptions::new().format(RdfFormat::Turtle)).expect("Turtle");
    let snap = doc.process_models()[0].snapshot();
    let subject = snap.subject("S").expect("S");
    let a = subject.base_behavior().and_then(|b| b.state("A")).expect("A");
    assert_eq!(a.outgoing_transitions()[0].target().and_then(|t| t.id()), Some("E"));
    assert_eq!(snap.size(), 5);
    assert_eq!(a.behavior().and_then(|b| b.subject()), Some(subject));
    assert_eq!(snap.element("http://example.org/m#A").and_then(|e| e.as_state()), Some(a));
    assert!(snap.element("http://example.org/m#A").and_then(|e| e.as_transition()).is_none());
    assert_eq!(a.to_string(), "State A");
    assert_eq!(snap.to_string(), "ProcessSnapshot http://example.org/m#M (1 subjects, 5 elements)");

    // the snapshot does not follow later changes (and nothing in it can be changed: it has no setters)
    doc.element("http://example.org/m#A").expect("A").set_id(Some("A2"));
    assert_eq!(a.id(), Some("A"));
    let again = doc.process_models()[0].snapshot();
    assert_eq!(again.subject("S").and_then(|s| s.base_behavior()).map(|b| b.states()[0].id()), Some(Some("A2")));

    // snapshots can be shared between threads
    fn shareable<T: Send + Sync>() {}
    shareable::<ProcessSnapshot>();
    shareable::<StateSnapshot<'static>>();
}

#[test]
fn reads_and_writes_durations_like_java() {
    let p = |s: &str| DayTimeDuration::parse(s).map(|d| d.to_string());
    assert_eq!(p("P1DT2H30M").as_deref(), Some("PT26H30M"));
    assert_eq!(DayTimeDuration::parse("PT1.5S").map(|d| d.milliseconds()), Some(1500.0));
    assert_eq!(p("P1M"), None);
    assert_eq!(p("PT"), None);
    assert_eq!(p("P1DT"), None);
    assert_eq!(p("PT1.0123456789S"), None);
    assert_eq!(p("P0D").as_deref(), Some("PT0S"));
    assert_eq!(p("p2d").as_deref(), Some("PT48H"));
    assert_eq!(p("PT-0.5S").as_deref(), Some("PT-0.5S"));
    assert_eq!(p("-PT1H30M").as_deref(), Some("PT-1H-30M"));
    assert_eq!(p("PT+1M-1S").as_deref(), Some("PT59S"));
    assert_eq!(p("PT0,000000001S").as_deref(), Some("PT0.000000001S"));
    assert_eq!(DayTimeDuration::parse("PT0.000000001S").map(|d| d.nanoseconds()), Some(1));
    assert_eq!(
        DayTimeDuration::parse("PT1H30M").and_then(|d| d.to_std()),
        Some(std::time::Duration::from_secs(90 * 60))
    );
    assert_eq!(DayTimeDuration::parse("-PT1S").and_then(|d| d.to_std()), None);
    // as Java: up to a long of seconds, beyond any 64-bit number of nanoseconds; no duration beyond that
    let huge = DayTimeDuration::parse("PT9223372036854775807.999999999S").expect("huge");
    assert_eq!(huge.to_string(), "PT2562047788015215H30M7.999999999S");
    assert_eq!(p("PT9223372036854775808S"), None);
    assert_eq!(p("PT99999999999999999999H"), None);
    assert_eq!(p("PT2562047788015216H"), None);
    assert_eq!(p("PT-9223372036854775808.5S"), None);
    assert_eq!(p("PT-9223372036854775808S").as_deref(), Some("PT-2562047788015215H-30M-8S"));
    assert_eq!(p("-PT-9223372036854775808S"), None);
    assert_eq!(p("-PT-9223372036854775807.5S").as_deref(), Some("PT2562047788015215H30M7.5S"));
    assert_eq!(DayTimeDuration::parse("PT60M"), DayTimeDuration::parse("PT1H"));
    assert!(DayTimeDuration::parse("PT1M") < DayTimeDuration::parse("PT61S"));
    assert_eq!(p("PT9999999999999999999999999999999999H"), None);
    assert_eq!(p("PT-S"), None);
    assert_eq!(p("PT1H2X"), None);
}
