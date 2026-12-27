//! The conformance suite (alps.conformance): every model reads as the reference says, and every editing scenario
//! writes exactly the expected statements and canonical form. The suite is found through ALPS_CONFORMANCE, else next to
//! this repository.

mod common;

use alps_api::{Links, RdfFormat};

#[test]
fn every_model_reads_as_the_reference() {
    let Some(suite) = common::suite() else {
        eprintln!("alps.conformance not found (set ALPS_CONFORMANCE): skipped");
        return;
    };
    let models = suite.join("models");
    let mut problems = Vec::new();
    let mut count = 0;
    for model in common::files_below(&models) {
        let files = common::model_files(&models.join(&model));
        problems.extend(common::compare(&model, &suite.join("expected").join(&model), &files));
        count += 1;
    }
    eprintln!("conformance: {count} models, {} problem(s)", problems.len());
    assert!(count > 0, "no models found");
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn every_scenario_saves_the_expected_statements() {
    let Some(suite) = common::suite() else {
        eprintln!("alps.conformance not found (set ALPS_CONFORMANCE): skipped");
        return;
    };
    let mut problems = Vec::new();
    let mut count = 0;
    for name in common::files_below(&suite.join("scenarios")) {
        let Some(scenario) = name.strip_suffix(".json") else { continue };
        count += 1;
        let doc = match common::run_scenario(&suite, &suite.join("scenarios").join(&name)) {
            Ok(doc) => doc,
            Err(e) => {
                problems.push(format!("{scenario}: {e}"));
                continue;
            }
        };
        for (links, suffix) in [(Links::AsStated, "as-stated"), (Links::BothDirections, "both-directions")] {
            let path = suite.join("expected").join("scenarios").join(format!("{scenario}.{suffix}.nt"));
            let expected = common::statements(&std::fs::read_to_string(path).expect("expected statements"));
            let actual = common::statements(&doc.serialize(RdfFormat::NTriples, links).expect("N-Triples"));
            let mut not_expected: Vec<&String> = actual.difference(&expected).collect();
            let mut missing: Vec<&String> = expected.difference(&actual).collect();
            not_expected.sort();
            missing.sort();
            for s in not_expected {
                problems.push(format!("{scenario}.{suffix}: not expected: {s}"));
            }
            for s in missing {
                problems.push(format!("{scenario}.{suffix}: missing: {s}"));
            }
        }
        // the canonical form, byte for byte
        let path = suite.join("expected").join("scenarios").join(format!("{scenario}.canonical.ttl"));
        let expected = std::fs::read_to_string(path).expect("expected canonical form");
        match doc.serialize(RdfFormat::CanonicalTurtle, Links::BothDirections) {
            Ok(actual) => {
                if let Some(diff) = common::first_difference(&expected, &actual) {
                    problems.push(format!("{scenario}.canonical.ttl {diff}"));
                }
            }
            Err(e) => problems.push(format!("{scenario}.canonical.ttl: {e}")),
        }
    }
    eprintln!("conformance: {count} scenarios, {} problem(s)", problems.len());
    assert!(count > 0, "no scenarios found");
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn every_merge_gives_the_expected_result() {
    let Some(suite) = common::suite() else {
        eprintln!("alps.conformance not found (set ALPS_CONFORMANCE): skipped");
        return;
    };
    let mut problems = Vec::new();
    let mut count = 0;
    let Ok(entries) = std::fs::read_dir(suite.join("merges")) else {
        panic!("no merges folder in the suite");
    };
    let mut cases: Vec<_> = entries.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.is_dir()).collect();
    cases.sort();
    for case in cases {
        let name = case.file_name().unwrap().to_string_lossy().to_string();
        let produced = common::merge_files(&case);
        problems.extend(common::compare(&name, &suite.join("expected").join("merges").join(&name), &produced));
        count += 1;
    }
    eprintln!("conformance: {count} merges, {} problem(s)", problems.len());
    assert!(count > 0, "no merges found");
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}
