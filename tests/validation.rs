//! Validation as an application uses it (a port of alps.net.api's ValidationTests, itself a port of the validation
//! part of alps.typescript.api's test/api.test.ts and of alps.java.api's
//! ValidationTest.anUnchangedDocumentReusesItsValidation). That the findings equal the other libraries' is checked by
//! the conformance tests (validation.txt).

use std::sync::{Arc, Mutex, OnceLock};
use std::thread::ThreadId;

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

fn element<T: ElementView>(doc: &PassDocument, iri: &str) -> T {
    doc.element(iri).and_then(|e| e.cast::<T>()).unwrap_or_else(|| panic!("no element {iri} of that kind"))
}

#[test]
fn reports_and_filters() {
    let doc = parse_ttl();
    let report = doc.validate();
    assert!(!report.issues().is_empty());
    assert!(report.issues().iter().all(|i| i.to_string().contains(i.rule())));
    assert!(doc.validate_with(&ValidationOptions::off()).issues().is_empty());
    let only_behavior = doc.validate_with(&ValidationOptions::defaults().only(&[Check::Behavior]));
    assert!(only_behavior.issues().iter().all(|i| i.check() == Check::Behavior));
    let errors_only = doc.validate_with(&ValidationOptions::defaults().with_minimum_severity(Severity::Error));
    assert!(errors_only.issues().iter().all(|i| i.severity() == Severity::Error));
    let rule = report.issues()[0].rule().to_string();
    assert!(doc.validate_with(&ValidationOptions::defaults().disable(&[&rule])).of_rule(&rule).is_empty());

    // the report's views
    let counts = report.count_by_rule();
    assert_eq!(report.issues().len(), counts.iter().map(|(_, n)| n).sum::<usize>());
    let mut sorted: Vec<String> = counts.iter().map(|(r, _)| r.clone()).collect();
    sorted.sort();
    assert_eq!(sorted, counts.iter().map(|(r, _)| r.clone()).collect::<Vec<_>>());
    assert_eq!(report.errors().is_empty(), report.conforms());
    let first = &report.issues()[0];
    let first_element = first.element(&doc).expect("the element of the first finding");
    assert_eq!(first.element_iri(), first_element.iri());
    assert!(report.about(&first_element).contains(first));
    assert_eq!("INFO", Severity::Info.constant_name());
    assert_eq!("LINK_TYPES", Check::LinkTypes.constant_name());
    assert_eq!(Check::LinkTypes, "LINK_TYPES".parse().unwrap());
    assert_eq!(Severity::Warning, "Warning".parse().unwrap());
    assert!("NOPE".parse::<Check>().is_err());
    assert!(Severity::Info < Severity::Warning && Severity::Warning < Severity::Error);
}

#[test]
fn finds_errors_in_a_broken_model() {
    let doc = parse_ttl();
    // a send state that is also an end state: types the ontology declares disjoint
    let behavior: SubjectBehavior = element(&doc, "http://example.org/m#B");
    behavior.create_state("SendAndEnd", StateKind::Send).unwrap().set_end_state(true).unwrap();
    let report = doc.validate();
    assert!(!report.conforms(), "{report}");
    let disjoint = report.of_rule("disjoint-types");
    assert_eq!(disjoint.len(), 1);
    let disjoint = &disjoint[0];
    assert_eq!(Severity::Error, disjoint.severity());
    assert_eq!(Check::Contradictions, disjoint.check());
    assert_eq!(
        "State 'SendAndEnd': is both EndState and SendState, which the ontology declares disjoint",
        disjoint.message()
    );
    assert_eq!(Severity::Error, report.issues()[0].severity(), "errors come first");
    assert!(report.to_string().starts_with(&format!(
        "{} finding(s): {} error(s)",
        report.issues().len(),
        report.errors().len()
    )));
}

#[test]
fn reuses_the_validation_of_an_unchanged_document() {
    let doc = parse_ttl();
    assert!(doc.current_validation().is_none(), "never validated");
    let first = doc.validate();
    assert!(first.same_report(&doc.current_validation().unwrap()));
    assert!(first.same_report(&doc.validate()), "validating the unchanged document again gives the same report");
    assert!(
        first.same_report(&doc.validate_with(&ValidationOptions::defaults().with_validate_on_load(true))),
        "options with the same checks"
    );
    assert!(
        !first.same_report(&doc.validate_with(&ValidationOptions::defaults().without(&[Check::Interaction]))),
        "other checks: validated anew"
    );

    let revision = doc.revision();
    element::<Subject>(&doc, "http://example.org/m#S").set_label(Some("Kunde"), "de");
    assert!(doc.revision() > revision, "a change through the API counts");
    assert!(doc.current_validation().is_none(), "after a change the validation is no longer current");
    assert!(!first.same_report(&doc.validate()));

    doc.validate();
    doc.add_statement(
        &RdfTerm::iri("http://example.org/x"),
        &RdfTerm::iri("http://example.org/p"),
        &RdfTerm::string("direct"),
    );
    assert!(doc.current_validation().is_none(), "a change made directly in the raw graph counts too");
}

/// Keeps the log records of each thread (tests run in parallel, each on its own thread).
struct ListLogger {
    records: Mutex<Vec<(ThreadId, String)>>,
}

impl log::Log for ListLogger {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }

    fn log(&self, record: &log::Record<'_>) {
        if record.target().starts_with("alps_api") {
            let line = format!("{} {}", record.level(), record.args());
            self.records.lock().unwrap().push((std::thread::current().id(), line));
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

fn messages_of_this_thread() -> Vec<String> {
    let me = std::thread::current().id();
    logger().records.lock().unwrap().iter().filter(|(t, _)| *t == me).map(|(_, m)| m.clone()).collect()
}

#[test]
fn logs_validation_and_its_reuse() {
    logger();
    let doc = parse_ttl();
    doc.validate();
    doc.validate();
    let messages = messages_of_this_thread();
    assert_eq!(2, messages.len(), "{}", messages.join("\n"));
    assert!(messages[0].starts_with("DEBUG Validated in "), "{}", messages[0]);
    assert!(messages[0].contains(" finding(s) in all"));
    assert_eq!(
        "DEBUG Validation reused: the document has not changed since it was validated with these checks",
        messages[1]
    );
}

#[test]
fn validates_on_load() {
    let reports: Arc<Mutex<Vec<ValidationReport>>> = Arc::default();
    let sink = reports.clone();
    let options = ValidationOptions::defaults()
        .with_validate_on_load(true)
        .with_on_report(move |r| sink.lock().unwrap().push(r.clone()));
    let parse = |validation: ValidationOptions| {
        PassDocument::parse(TTL, &ParseOptions::new().format(RdfFormat::Turtle).validation(validation)).unwrap()
    };
    let doc = parse(options.clone());
    assert_eq!(options, doc.validation_options());
    assert_eq!(1, reports.lock().unwrap().len());
    assert!(reports.lock().unwrap()[0].same_report(&doc.current_validation().unwrap()));

    reports.lock().unwrap().clear();
    parse(options.with_checks(&[]));
    let sink = reports.clone();
    parse(ValidationOptions::defaults().with_on_report(move |r| sink.lock().unwrap().push(r.clone())));
    assert!(reports.lock().unwrap().is_empty(), "not with validation off, nor without validate_on_load");
}

#[test]
fn refuses_to_save_with_errors() {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::temp_dir().join(format!("alps-rust-api-tests-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let doc = parse_ttl();
        element::<State>(&doc, "http://example.org/m#A").set_initial_state(true).unwrap(); // the one error of the example
        let reports: Arc<Mutex<Vec<ValidationReport>>> = Arc::default();
        let sink = reports.clone();
        doc.set_validation_options(
            ValidationOptions::defaults()
                .with_reject_save_with_errors(true)
                .with_on_report(move |r| sink.lock().unwrap().push(r.clone())),
        );
        assert!(doc.validation_options().validate_on_save(), "rejecting implies validating");
        let path = dir.join("model.ttl");
        doc.save(&path).unwrap();
        assert_eq!(1, reports.lock().unwrap().len());
        assert!(reports.lock().unwrap()[0].conforms(), "{}", reports.lock().unwrap()[0]);
        assert!(path.exists());

        element::<SubjectBehavior>(&doc, "http://example.org/m#B")
            .create_state("SendAndEnd", StateKind::Send)
            .unwrap()
            .set_end_state(true)
            .unwrap();
        let broken = dir.join("broken.ttl");
        let e = doc.save(&broken).expect_err("not saved");
        let second = reports.lock().unwrap()[1].clone();
        assert!(matches!(&e, Error::ValidationFailed { report } if report.same_report(&second)));
        let message = e.to_string();
        assert!(
            message.starts_with(&format!("Not saved: validation found {} error(s)\n{second}", second.errors().len()))
        );
        assert!(message.contains("disjoint-types"));
        assert!(!broken.exists());
        assert_eq!(2, reports.lock().unwrap().len());

        doc.set_validation_options(ValidationOptions::defaults().with_validate_on_save(true));
        doc.save(&broken).unwrap();
        assert!(broken.exists(), "only validated, not refused");
    }));
    let _ = std::fs::remove_dir_all(&dir);
    if let Err(panic) = result {
        std::panic::resume_unwind(panic);
    }
}

#[test]
fn options_are_immutable() {
    let defaults = ValidationOptions::defaults();
    let changed = defaults
        .without(&[Check::Interaction, Check::Behavior])
        .disable(&["a", "b"])
        .with_minimum_severity(Severity::Warning);
    assert_eq!(5, defaults.checks().len());
    assert!(defaults.disabled_rules().is_empty());
    assert_eq!(Severity::Info, defaults.minimum_severity());
    assert_eq!(vec![Check::Structure, Check::Contradictions, Check::LinkTypes], changed.checks());
    assert_eq!(vec!["a", "b"], changed.disabled_rules());
    assert_eq!(Severity::Warning, changed.minimum_severity());
    assert!(!ValidationOptions::off().enabled());
    assert!(changed.only(&[Check::Behavior]).runs(Check::Behavior));
    assert!(changed.is_disabled("a") && !changed.is_disabled("c"));
    assert_eq!(
        "ValidationOptions(checks=[STRUCTURE,CONTRADICTIONS,LINK_TYPES], disabled=[a,b], minimum=WARNING, onLoad=false, \
         onSave=false, rejectSaveWithErrors=false)",
        changed.to_string()
    );
    assert_eq!(ValidationOptions::default(), defaults);
}
