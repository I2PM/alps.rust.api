//! The verification against the shared cases of the conformance suite (`verification/cases` in alps.conformance): for
//! each of them the findings (`expected.txt`) and the whole report (`report.txt`) are the same as the reference's. And
//! what the cases do not cover: choosing models, wrong use and JSON.

mod common;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use alps_api::verification::{self, Mode, Severity, VerificationReport, VerificationResult};
use alps_api::{Error, ParseOptions, PassDocument, ProcessModel, RdfFormat};

// ---------------------------------------------------------------- the shared cases

/// What `case.txt` says.
struct Case {
    specifications: Vec<ProcessModel>,
    implementation: ProcessModel,
    mode: Mode,
    without: Vec<String>,
}

fn read(folder: &Path, file: &str) -> String {
    let path = folder.join(file);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display())).replace("\r\n", "\n")
}

fn read_case(folder: &Path) -> Case {
    let mut documents: Vec<(String, PassDocument)> = Vec::new();
    let mut model = |place: &str| {
        let (file, iri) = place.split_once(' ').expect("a file and the IRI of a model");
        if !documents.iter().any(|(name, _)| name == file) {
            documents.push((file.to_string(), parse(&read(folder, file))));
        }
        let (_, document) = documents.iter().find(|(name, _)| name == file).expect("a document");
        verification::choose(document, Some(iri)).expect("the model of the case")
    };
    let (mut specifications, mut implementation) = (Vec::new(), None);
    let (mut mode, mut without) = (Mode::OpenWorld, Vec::new());
    for line in read(folder, "case.txt").lines() {
        match line.split_once(' ').unwrap_or((line, "")) {
            ("specification", place) => specifications.push(model(place)),
            ("implementation", place) => implementation = Some(model(place)),
            ("mode", "strict") => mode = Mode::Strict,
            ("mode", "open-world") => mode = Mode::OpenWorld,
            ("without-layer", iri) => without.push(iri.to_string()),
            ("test" | "", _) => {}
            _ => panic!("{}: unknown line: {line}", folder.display()),
        }
    }
    Case { specifications, implementation: implementation.expect("an implementing model"), mode, without }
}

/// The findings in the form of `expected.txt`: without their texts, sorted, each only once.
fn findings(reports: &[VerificationReport]) -> String {
    let iri = |e: Option<&verification::FindingElement>| e.map_or("-".to_string(), |e| e.iri().to_string());
    let mut text = String::new();
    for r in reports {
        let result = r.result().text().replace(' ', "-");
        text += &format!("report {} {}\nresult {result}\n", r.specification().iri(), r.implementation().iri());
        let lines: BTreeSet<Vec<u16>> = r
            .findings()
            .iter()
            .map(|f| {
                let (x, y) = (iri(f.in_specification()), iri(f.in_implementation()));
                format!("finding {} {} {x} {y}\n", f.severity().text().replace(' ', "-"), f.rule())
            })
            .map(|line| line.encode_utf16().collect())
            .collect();
        text.extend(lines.iter().map(|line| String::from_utf16_lossy(line)));
    }
    text
}

fn folders(root: &Path) -> Vec<PathBuf> {
    let list = |folder: &Path| -> Vec<PathBuf> {
        let entries = std::fs::read_dir(folder).expect("a folder of the suite");
        let mut all: Vec<PathBuf> = entries.map(|e| e.expect("an entry").path()).filter(|p| p.is_dir()).collect();
        all.sort();
        all
    };
    list(root).iter().flat_map(|group| list(group)).filter(|case| case.join("case.txt").is_file()).collect()
}

#[test]
fn shared_cases() {
    let Some(root) = common::suite().map(|s| s.join("verification").join("cases")).filter(|c| c.is_dir()) else {
        eprintln!("skipped: the conformance suite with its verification cases is not there");
        return;
    };
    let cases = folders(&root);
    assert!(!cases.is_empty(), "no cases in {}", root.display());
    let (mut wrong_findings, mut wrong_reports) = (Vec::new(), Vec::new());
    for folder in &cases {
        let name = folder.strip_prefix(&root).expect("a case").display().to_string();
        let case = read_case(folder);
        let without: Vec<&str> = case.without.iter().map(String::as_str).collect();
        let reports = verification::verify_all(&case.specifications, &case.implementation, case.mode, &without)
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        if findings(&reports) != read(folder, "expected.txt") {
            wrong_findings.push(name.clone());
        }
        let report: String = reports.iter().map(ToString::to_string).collect();
        let expected = read(folder, "report.txt");
        if report != expected {
            wrong_reports.push(format!("{name}\n--- expected\n{expected}--- found\n{report}"));
        }
    }
    let count = cases.len();
    println!(
        "{count} cases; as in expected.txt: {}, as in report.txt: {}",
        count - wrong_findings.len(),
        count - wrong_reports.len()
    );
    let first: String = wrong_reports.iter().take(5).map(|r| format!("\n{r}")).collect();
    assert!(
        wrong_findings.is_empty() && wrong_reports.is_empty(),
        "{} of {count} cases have other findings: {wrong_findings:?}\n{} have another report, the first ones:{first}",
        wrong_findings.len(),
        wrong_reports.len()
    );
}

fn parse(turtle: &str) -> PassDocument {
    let options = ParseOptions::new().format(RdfFormat::Turtle).base_iri("http://example.org/base");
    PassDocument::parse(turtle, &options).expect("a readable model")
}

// ---------------------------------------------------------------- what the cases do not cover

const SPECIFICATION: &str = r#"
@prefix s: <http://www.i2pm.net/standard-pass-ont#> . @prefix a: <http://www.imi.kit.edu/abstract-pass-ont#> .
@prefix x: <http://example.org/x#> .
x:X a s:PASSProcessModel ; s:hasModelComponentID "X" ; s:hasModelComponentLabel "The rules" ; s:contains x:L .
x:L a a:ModelLayer ; s:contains x:Customer .
x:Customer a s:FullySpecifiedSubject ; s:hasModelComponentLabel "Customer" .
"#;

const IMPLEMENTATION: &str = r#"
@prefix s: <http://www.i2pm.net/standard-pass-ont#> . @prefix a: <http://www.imi.kit.edu/abstract-pass-ont#> .
@prefix x: <http://example.org/x#> . @prefix y: <http://example.org/y#> .
y:Y a s:PASSProcessModel ; s:hasModelComponentID "Y" ; s:hasModelComponentLabel "The \"detailed\" one" ; s:contains y:L .
y:L a a:ModelLayer ; s:hasModelComponentID "L" ; s:contains y:King .
y:King a s:FullySpecifiedSubject ; s:hasModelComponentLabel "King" ; a:implements x:Customer , x:Missing .
"#;

/// As the Java module writes it.
const JSON: &str = r##"
{
  "specification": {"name": "The rules", "iri": "http://example.org/x#X"},
  "implementation": {"name": "The \"detailed\" one", "iri": "http://example.org/y#Y"},
  "mode": "open world",
  "result": "valid",
  "findings": [
    {"rule": "M5", "severity": "warning", "inSpecification": null, "inImplementation": {"name": "King", "iri": "http://example.org/y#King"}, "message": "\"King\" implements <http://example.org/x#Missing>, which does not exist in the specification.", "path": []}
  ]
}
"##;

fn model(turtle: &str) -> ProcessModel {
    verification::choose(&parse(turtle), None).expect("one model")
}

fn message<T: std::fmt::Debug>(result: alps_api::Result<T>) -> String {
    match result {
        Err(Error::InvalidArgument(message)) => message,
        other => panic!("not refused as an invalid argument: {other:?}"),
    }
}

#[test]
fn chooses_a_model_by_iri_id_or_label() {
    let both = parse(&format!("{SPECIFICATION}{IMPLEMENTATION}"));
    for name in ["http://example.org/x#X", "X", "The rules"] {
        assert_eq!(verification::choose(&both, Some(name)).expect("the model").iri(), "http://example.org/x#X");
    }
    let held = "\"The rules\" <http://example.org/x#X>, \"The \"detailed\" one\" <http://example.org/y#Y>";
    assert_eq!(
        message(verification::choose(&both, None)),
        format!("Several process models, name one; the file holds: [{held}]")
    );
    assert_eq!(
        message(verification::choose(&both, Some("Z"))),
        format!("No such process model; the file holds: [{held}]")
    );
    assert_eq!(
        message(verification::choose(&PassDocument::create("http://example.org/empty"), None)),
        "No such process model; the file holds: []"
    );
    // Both models can be in one document, which is not changed.
    let (x, y) =
        (verification::choose(&both, Some("X")).expect("X"), verification::choose(&both, Some("Y")).expect("Y"));
    let revision = both.revision();
    let report = verification::verify(&x, &y, Mode::OpenWorld).expect("a report");
    assert_eq!(report.result(), VerificationResult::Valid);
    let turned = verification::verify(&y, &x, Mode::OpenWorld).expect("a report");
    assert_eq!(turned.findings_of(Severity::Error).iter().map(|f| f.rule()).collect::<Vec<_>>(), ["M1"]);
    assert_eq!(both.revision(), revision);
}

#[test]
fn refuses_wrong_use() {
    let (x, y) = (model(SPECIFICATION), model(IMPLEMENTATION));
    let all = |specs: &[ProcessModel], y: &ProcessModel, without: &[&str]| {
        message(verification::verify_all(specs, y, Mode::OpenWorld, without))
    };
    assert_eq!(
        message(verification::verify(&x, &x, Mode::OpenWorld)),
        "The same model is given twice: http://example.org/x#X"
    );
    assert_eq!(all(&[x.clone(), x.clone()], &y, &[]), "The same model is given twice: http://example.org/x#X");
    assert_eq!(all(&[], &y, &[]), "No specification is given");
    assert_eq!(all(std::slice::from_ref(&x), &y, &["L", "nothing"]), "No such layer: nothing");
    // The same file read twice is two models.
    assert!(verification::verify(&x, &model(SPECIFICATION), Mode::OpenWorld).is_ok());
    let ty = alps_api::RdfTerm::iri("http://www.w3.org/1999/02/22-rdf-syntax-ns#type");
    let class = alps_api::RdfTerm::iri(alps_api::standard_pass::PASSProcessModel);
    x.document().remove_statement(x.node(), &ty, &class);
    assert_eq!(all(&[x], &y, &[]), "The model is no longer in its document: http://example.org/x#X");
}

#[test]
fn leaves_out_a_layer() {
    let (x, y) = (model(SPECIFICATION), model(IMPLEMENTATION));
    for name in ["http://example.org/y#L", "L"] {
        let reports =
            verification::verify_all(std::slice::from_ref(&x), &y, Mode::OpenWorld, &[name]).expect("a report");
        assert_eq!(reports[0].findings()[0].rule(), "M1", "{}", reports[0]);
    }
}

#[test]
fn writes_text_and_json() {
    let (x, y) = (model(SPECIFICATION), model(IMPLEMENTATION));
    let report = verification::verify(&x, &y, Mode::OpenWorld).expect("a report");
    let text = r#""The "detailed" one" implements "The rules": valid (open world)
  warning [M5] "King" implements <http://example.org/x#Missing>, which does not exist in the specification.
"#;
    assert_eq!(report.to_string(), text);
    assert_eq!(report.to_json().trim_end(), JSON.trim());
    let strict = verification::verify(&x, &y, Mode::Strict).expect("a report");
    assert_eq!(strict.result(), VerificationResult::NotValid);
}
