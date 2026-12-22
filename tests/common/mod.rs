//! The conformance suite's files (FORMAT.md in alps.conformance) for a loaded document, its editing scenarios, and
//! comparing with the reference; a port of alps.net.api's Conformance.cs and SuiteFiles.cs.
//!
//! The comparison checks every file the library produces, and that it produces every file the reference has.

#![allow(dead_code)]

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use alps_api::sisi::{self, ModelCheckOptions};
use alps_api::*;

/// The conformance suite: ALPS_CONFORMANCE, else alps.conformance next to this repository.
pub fn suite() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(p) = std::env::var("ALPS_CONFORMANCE") {
        candidates.push(PathBuf::from(p));
    }
    candidates.push(Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("alps.conformance"));
    candidates.into_iter().find(|c| c.join("FORMAT.md").is_file())
}

/// The suite's files for one model file, by relative path.
pub fn model_files(path: &Path) -> Vec<(String, String)> {
    match PassDocument::load(path) {
        Ok(doc) => document_files(&doc),
        Err(e) if e.is_unreadable() => vec![("reading.txt".to_string(), "unreadable\n".to_string())],
        Err(e) => panic!("{}: {e}", path.display()),
    }
}

/// The suite's files for a loaded document, in the order of the other libraries.
pub fn document_files(doc: &PassDocument) -> Vec<(String, String)> {
    let issues = doc
        .load_issues()
        .iter()
        .map(|i| format!("{} {} {} | {}", i.kind().constant_name(), i.line(), i.occurrences(), one_line(&i.message())));
    let report = doc.validate();
    let validation = report.issues().iter().map(|i| {
        format!("{} {} {} | {}", i.severity().constant_name(), i.rule(), i.element_iri(), one_line(i.message()))
    });
    let models = doc.process_models();
    let mut files = vec![
        ("load-issues.txt".to_string(), text(issues)),
        ("reading.txt".to_string(), text(reading(doc))),
        ("snapshot.txt".to_string(), text(models.iter().flat_map(snapshot))),
        ("validation.txt".to_string(), text(validation)),
    ];
    // the canonical form and its content hash; a document whose blank nodes are not trees is refused
    match doc.content_hash() {
        Ok(hash) => {
            files.push((
                "canonical.ttl".to_string(),
                doc.serialize(RdfFormat::CanonicalTurtle, Links::default()).unwrap(),
            ));
            files.push(("content-hash.txt".to_string(), format!("{hash}\n")));
        }
        Err(Error::Unwritable { .. }) => files.push(("content-hash.txt".to_string(), "refused\n".to_string())),
        Err(e) => panic!("content hash: {e}"),
    }
    // the files of SiSi and the model check per model, in the library's order (sisi/ for one model, else sisi-<id>/)
    for m in &models {
        let folder = if models.len() == 1 {
            "sisi".to_string()
        } else {
            let id = m.id().filter(|i| !i.is_empty()).unwrap_or_else(|| m.iri().to_string());
            let local = &id[id.rfind(['#', '/']).map_or(0, |i| i + 1)..];
            let safe: String = local
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
                .collect();
            format!("sisi-{safe}")
        };
        let result = sisi::run(m);
        files.push((format!("{folder}/subjects.csv"), result.subjects_csv()));
        files.push((format!("{folder}/end-states.csv"), result.end_states_csv()));
        files.push((format!("{folder}/findings.csv"), result.findings_csv()));
        files.push((
            format!("{folder}/model-check.json"),
            sisi::model_check(m, &ModelCheckOptions::defaults()).to_json(),
        ));
        // validation.txt above validated the unchanged document already: the model check reuses that result
        let validated = sisi::model_check(m, &ModelCheckOptions::defaults().with_validation());
        files.push((format!("{folder}/model-check-validated.json"), validated.to_json()));
    }
    files
}

pub fn snapshot(model: &ProcessModel) -> Vec<String> {
    let snap = model.snapshot();
    let mut out =
        vec![format!("snapshot {} size={} start={}", model.iri(), snap.size(), snaps(&snap.start_subjects()))];
    for s in snap.subjects() {
        out.push(format!(
            "  subject {} kind={} base={} behaviors={} in={} out={} refs={}",
            s.iri(),
            s.kind().constant_name(),
            snap_iri(s.base_behavior()),
            snaps(&s.behaviors()),
            snaps(&s.incoming_message_exchanges()),
            snaps(&s.outgoing_message_exchanges()),
            snap_iri(s.referenced_subject())
        ));
        for b in s.behaviors() {
            out.push(format!(
                "    behavior {} initial={} ends={} states={} transitions={}",
                b.iri(),
                snap_iri(b.initial_state()),
                snaps(&b.end_states()),
                b.states().len(),
                b.transitions().len()
            ));
            for st in b.states() {
                out.push(format!(
                    "      state {} containing={} inner={} initialInner={} out={} in={}",
                    st.iri(),
                    snap_iri(st.containing_state()),
                    snaps(&st.inner_states()),
                    snap_iri(st.initial_inner_state()),
                    snaps(&st.outgoing_transitions()),
                    snaps(&st.incoming_transitions())
                ));
            }
            for t in b.transitions() {
                out.push(format!(
                    "      transition {} source={} target={} message={} partner={} exchange={} duration={}",
                    t.iri(),
                    snap_iri(t.source()),
                    snap_iri(t.target()),
                    snap_iri(t.message_type()),
                    snap_iri(t.partner()),
                    snap_iri(t.message_exchange()),
                    t.timeout_duration().map_or("-".to_string(), |d| d.to_string())
                ));
                if t.is_send() {
                    out.push(format!("        receives={}", snaps(&snap.matching_receives(&t))));
                }
                if t.is_receive() {
                    out.push(format!("        sends={}", snaps(&snap.matching_sends(&t))));
                }
            }
        }
    }
    out
}

fn snap_iri<'a, T: std::ops::Deref<Target = ElementSnapshot<'a>>>(e: Option<T>) -> String {
    e.map_or("-".to_string(), |e| e.iri().to_string())
}

/// `[iri1,iri2]`, in the order the library returns them (the suite checks that order).
fn snaps<'a, T: std::ops::Deref<Target = ElementSnapshot<'a>>>(list: &[T]) -> String {
    let v: Vec<&str> = list.iter().map(|e| e.iri()).collect();
    format!("[{}]", v.join(","))
}

pub fn reading(doc: &PassDocument) -> Vec<String> {
    let mut out = Vec::new();
    for m in doc.process_models() {
        out.push(format!("model {}{}", m.iri(), label(&m)));
        for l in m.layers() {
            out.push(format!(
                "  layer {} kind={} priority={} extends={}",
                l.iri(),
                l.kind().constant_name(),
                num(l.priority()),
                iris(&l.extended_layers())
            ));
        }
        for s in m.subjects() {
            out.push(format!(
                "  subject {}{} kind={} start={} extends={} max={}",
                s.iri(),
                label(&s),
                s.kind().constant_name(),
                s.is_start_subject(),
                iri(s.extended_subject().as_ref()),
                num(s.maximum_instances())
            ));
            for b in s.behaviors() {
                out.push(format!(
                    "    behavior {} kind={} initial={} ends={}",
                    b.iri(),
                    b.kind().constant_name(),
                    iri(b.initial_state().as_ref()),
                    iris(&b.end_states())
                ));
                for st in b.states() {
                    out.push(format!(
                        "      state {}{} kind={} initial={} end={} out={}",
                        st.iri(),
                        label(&st),
                        st.kind().constant_name(),
                        st.is_initial_state(),
                        st.is_end_state(),
                        iris(&st.outgoing_transitions())
                    ));
                }
                for t in b.transitions() {
                    out.push(format!(
                        "      transition {} kind={} alps={} source={} target={} condition={} message={} partner={} timeout={}",
                        t.iri(),
                        t.kind().constant_name(),
                        t.alps_type().constant_name(),
                        iri(t.source().as_ref()),
                        iri(t.target().as_ref()),
                        t.condition().map_or("-", |c| c.kind().constant_name()),
                        iri(t.message_type().as_ref()),
                        iri(t.partner().as_ref()),
                        t.timeout().unwrap_or_else(|| "-".to_string())
                    ));
                }
            }
        }
        for ms in m.message_specifications() {
            out.push(format!("  message {}{}", ms.iri(), label(&ms)));
        }
        for x in m.message_exchanges() {
            out.push(format!(
                "  exchange {} sender={} receiver={} message={}",
                x.iri(),
                iri(x.sender().as_ref()),
                iri(x.receiver().as_ref()),
                iri(x.message_type().as_ref())
            ));
        }
    }
    out
}

fn text(lines: impl IntoIterator<Item = String>) -> String {
    let list: Vec<String> = lines.into_iter().collect();
    if list.is_empty() { String::new() } else { list.join("\n") + "\n" }
}

fn one_line(s: &str) -> String {
    s.replace(['\r', '\n'], " ")
}

fn label(e: &PassElement) -> String {
    if e.labels().is_empty() { String::new() } else { format!(" \"{}\"", one_line(&e.label())) }
}

fn iri<T: ElementView>(e: Option<&T>) -> String {
    e.map_or("-".to_string(), |e| e.as_element().iri().to_string())
}

/// `[iri1,iri2]`, in the order the library returns them (the suite checks that order).
fn iris<T: ElementView>(list: &[T]) -> String {
    let v: Vec<&str> = list.iter().map(|e| e.as_element().iri()).collect();
    format!("[{}]", v.join(","))
}

fn num(n: Option<i32>) -> String {
    n.map_or("-".to_string(), |n| n.to_string())
}

// ---------------------------------------------------------------- comparing

/// The files of the reference for one model (all of them: the library implements every file of the suite).
pub fn expected_files(expected_dir: &Path) -> Vec<String> {
    files_below(expected_dir)
}

/// Compares the produced files with the reference; the differences, as messages.
pub fn compare(what: &str, expected_dir: &Path, produced: &[(String, String)]) -> Vec<String> {
    let mut problems = Vec::new();
    let expected = expected_files(expected_dir);
    let mut names: Vec<String> = produced.iter().map(|(n, _)| n.clone()).collect();
    names.sort();
    if expected != names {
        problems.push(format!("{what}: files expected {expected:?}, produced {names:?}"));
    }
    for (name, content) in produced {
        let path = expected_dir.join(name);
        match std::fs::read_to_string(&path) {
            Ok(e) => {
                if let Some(diff) = first_difference(&e, content) {
                    problems.push(format!("{what}: {name} {diff}"));
                }
            }
            Err(_) => problems.push(format!("{what}: {name} is missing in the reference")),
        }
    }
    problems
}

/// Byte-for-byte equality of two texts; the first differing line.
pub fn first_difference(expected: &str, actual: &str) -> Option<String> {
    if expected == actual {
        return None;
    }
    let e: Vec<&str> = expected.split('\n').collect();
    let a: Vec<&str> = actual.split('\n').collect();
    let mut i = 0;
    while i < e.len() && i < a.len() && e[i] == a[i] {
        i += 1;
    }
    Some(format!(
        "differs at line {}:\n  expected: {}\n  actual:   {}",
        i + 1,
        e.get(i).unwrap_or(&"<end>"),
        a.get(i).unwrap_or(&"<end>")
    ))
}

/// All files below a folder, as relative paths with '/', sorted.
pub fn files_below(root: &Path) -> Vec<String> {
    fn walk(dir: &Path, root: &Path, out: &mut Vec<String>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for e in entries.filter_map(|e| e.ok()) {
            let p = e.path();
            if p.is_dir() {
                walk(&p, root, out);
            } else if let Ok(rel) = p.strip_prefix(root) {
                out.push(rel.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    let mut out = Vec::new();
    walk(root, root, &mut out);
    out.sort();
    out
}

// ---------------------------------------------------------------- merges

/// The suite's files for a merge case: `merged.ttl` and `conflicts.txt`, or `conflicts.txt` with `refused`.
pub fn merge_files(case: &Path) -> Vec<(String, String)> {
    let input = |name: &str| {
        let file = std::fs::read_dir(case)
            .expect("merge case")
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .find(|p| p.file_name().unwrap().to_string_lossy().starts_with(&format!("{name}.")))
            .unwrap_or_else(|| panic!("no {name}.* in {}", case.display()));
        if std::fs::metadata(&file).expect("file").len() == 0 {
            // an empty file is an empty document without any statement: empty N-Triples, with the file's URI as base
            let base = format!("file:///{}", file.to_string_lossy().replace('\\', "/").trim_start_matches('/'));
            PassDocument::parse("", &ParseOptions::new().format(RdfFormat::NTriples).base_iri(base)).expect("empty")
        } else {
            PassDocument::load(&file).unwrap_or_else(|e| panic!("{}: {e}", file.display()))
        }
    };
    match merge::three_way(&input("base"), &input("ours"), &input("theirs")) {
        Ok(result) => vec![
            (
                "merged.ttl".to_string(),
                result.merged().serialize(RdfFormat::CanonicalTurtle, Links::default()).expect("canonical Turtle"),
            ),
            ("conflicts.txt".to_string(), text(result.conflicts().iter().map(|c| c.text().to_string()))),
        ],
        Err(Error::Unwritable { .. }) => vec![("conflicts.txt".to_string(), "refused\n".to_string())],
        Err(e) => panic!("{}: {e}", case.display()),
    }
}

// ---------------------------------------------------------------- editing scenarios

const PREFIXES: [(&str, &str); 6] = [
    ("pass:", "http://www.i2pm.net/standard-pass-ont#"),
    ("alps:", "http://www.imi.kit.edu/abstract-pass-ont#"),
    ("xsd:", "http://www.w3.org/2001/XMLSchema#"),
    ("rdf:", "http://www.w3.org/1999/02/22-rdf-syntax-ns#"),
    ("rdfs:", "http://www.w3.org/2000/01/rdf-schema#"),
    ("owl:", "http://www.w3.org/2002/07/owl#"),
];

fn expand(text: &str) -> String {
    for (p, ns) in PREFIXES {
        if let Some(rest) = text.strip_prefix(p) {
            return format!("{ns}{rest}");
        }
    }
    text.to_string()
}

/// Runs a scenario's steps; the document they built.
pub fn run_scenario(suite: &Path, scenario_file: &Path) -> Result<PassDocument> {
    let json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(scenario_file)?).expect("scenario JSON");
    let mut doc: Option<PassDocument> = None;
    for step in json["steps"].as_array().expect("steps") {
        let op = step["op"].as_str().expect("op");
        let s = |key: &str| step[key].as_str().unwrap_or_else(|| panic!("{op}: no {key}")).to_string();
        let opt = |key: &str| step[key].as_str().map(str::to_string);
        let bool_value = || step["value"].as_bool().expect("value");
        let int_value = || step["value"].as_i64().expect("value") as i32;
        match op {
            "create_document" => {
                doc = Some(PassDocument::create(&s("base")));
                continue;
            }
            "load" => {
                doc = Some(PassDocument::load(suite.join(s("file")))?);
                continue;
            }
            _ => {}
        }
        let d = doc.as_ref().unwrap_or_else(|| panic!("{op}: no document yet"));
        let any = |key: &str| d.element_by_id(&s(key)).unwrap_or_else(|| panic!("{op}: no element with ID {}", s(key)));
        fn el<T: ElementView>(e: PassElement) -> T {
            e.cast::<T>().unwrap_or_else(|| panic!("{e} is not the expected kind of element"))
        }
        match op {
            "create_process_model" => {
                d.create_process_model(&s("id"))?;
            }
            "create_layer" => {
                let kind = opt("kind").map_or(Ok(LayerKind::Standard), |k| k.parse())?;
                el::<ProcessModel>(any("in")).create_layer(&s("id"), kind)?;
            }
            "create_subject" => {
                let kind = opt("kind").map_or(Ok(SubjectKind::FullySpecified), |k| k.parse())?;
                el::<InteractionContainer>(any("in")).create_subject(&s("id"), kind)?;
            }
            "create_message_specification" => {
                el::<InteractionContainer>(any("in")).create_message_specification(&s("id"))?;
            }
            "create_message_exchange" => {
                el::<InteractionContainer>(any("in")).create_message_exchange(
                    &s("id"),
                    &el(any("sender")),
                    &el(any("receiver")),
                    &el(any("message")),
                )?;
            }
            "create_base_behavior" => {
                el::<Subject>(any("subject")).create_base_behavior(&s("id"))?;
            }
            "create_behavior" => {
                el::<Subject>(any("subject")).create_behavior(&s("id"), s("kind").parse()?)?;
            }
            "create_state" => {
                el::<SubjectBehavior>(any("behavior")).create_state(&s("id"), s("kind").parse()?)?;
            }
            "create_transition" => {
                let kind = opt("kind").map(|k| k.parse()).transpose()?;
                el::<SubjectBehavior>(any("behavior")).create_transition(
                    &s("id"),
                    &el(any("source")),
                    &el(any("target")),
                    kind,
                )?;
            }
            "set_priority" => {
                let e = any("element");
                let value = Some(int_value());
                if let Some(l) = e.cast::<ModelLayer>() {
                    l.set_priority(value);
                } else if let Some(b) = e.cast::<SubjectBehavior>() {
                    b.set_priority(value);
                } else {
                    el::<Transition>(e).set_priority(value);
                }
            }
            "set_start_subject" => el::<Subject>(any("element")).set_start_subject(bool_value()),
            "set_maximum_instances" => el::<Subject>(any("element")).set_maximum_instances(Some(int_value())),
            "set_extended_subject" => el::<Subject>(any("element")).set_extended_subject(Some(&el(any("target"))))?,
            "set_referenced_subject" => {
                el::<Subject>(any("element")).set_referenced_subject(Some(&el(any("target"))))?
            }
            "set_initial_state" => el::<State>(any("element")).set_initial_state(bool_value())?,
            "set_end_state" => el::<State>(any("element")).set_end_state(bool_value())?,
            "set_source" => el::<Transition>(any("element")).set_source(Some(&el(any("target"))))?,
            "set_target" => el::<Transition>(any("element")).set_target(Some(&el(any("target"))))?,
            "set_message" => {
                el::<Transition>(any("transition")).set_message(Some(&el(any("partner"))), Some(&el(any("message"))))?
            }
            "set_timeout" => el::<Transition>(any("transition")).set_timeout(&s("duration"))?,
            "set_sender" => el::<MessageExchange>(any("element")).set_sender(Some(&el(any("target"))))?,
            "set_receiver" => el::<MessageExchange>(any("element")).set_receiver(Some(&el(any("target"))))?,
            "set_message_type" => el::<MessageExchange>(any("element")).set_message_type(Some(&el(any("target"))))?,
            "set_id" => any("element").set_id(Some(&s("value"))),
            "set_label" => any("element").set_label(Some(&s("text")), &opt("language").unwrap_or_default()),
            "set_comment" => any("element").set_comment(Some(&s("text"))),
            "set_value" => any("element").set_value(
                &expand(&s("property")),
                Some(&s("value")),
                opt("datatype").map(|d| expand(&d)).as_deref(),
            ),
            "add_related" => any("element").add_related(&expand(&s("property")), &any("target"))?,
            "remove_related" => any("element").remove_related(&expand(&s("property")), &any("target"))?,
            "add_type" => any("element").add_type(&expand(&s("type"))),
            "remove_type" => any("element").remove_type(&expand(&s("type"))),
            "delete" => any("element").delete(),
            other => panic!("unknown operation {other}"),
        }
    }
    Ok(doc.expect("The scenario has no steps"))
}

/// The statements of an N-Triples text, as canonical strings (scenarios create no blank nodes).
pub fn statements(text: &str) -> HashSet<String> {
    let doc = PassDocument::parse(text, &ParseOptions::new().format(RdfFormat::NTriples)).expect("N-Triples");
    let term = |t: &RdfTerm| {
        if t.is_literal() {
            serde_json::json!([t.value(), t.language(), t.datatype()]).to_string()
        } else {
            t.value().to_string()
        }
    };
    doc.raw_graph()
        .triples()
        .iter()
        .map(|q| format!("{} {} {}", term(&q.subject), term(&q.predicate), term(&q.object)))
        .collect()
}
