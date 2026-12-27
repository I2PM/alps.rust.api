//! SiSi and the model check as an application uses them (a port of alps.net.api's SisiTests; the Java-emulating
//! number helpers are tested in src/sisi/java.rs). That the results equal the other libraries' is checked by the
//! conformance tests (the sisi folders).

mod common;

use alps_api::sisi::{self, ModelCheckOptions, Section, Severity as SisiSeverity, SiSiSettings};
use alps_api::*;

const ALPS: &str = "http://www.imi.kit.edu/abstract-pass-ont#";

const SISI_TTL: &str = r#"
@prefix pass: <http://www.i2pm.net/standard-pass-ont#> .
@prefix alps: <http://www.imi.kit.edu/abstract-pass-ont#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
<http://example.org/m#M> a pass:PASSProcessModel ; pass:contains <http://example.org/m#S> .
<http://example.org/m#S> a pass:FullySpecifiedSubject ; pass:hasModelComponentID "S" ;
    pass:containsBaseBehavior <http://example.org/m#B> .
<http://example.org/m#B> a pass:SubjectBaseBehavior ; pass:contains <http://example.org/m#A>, <http://example.org/m#E> .
<http://example.org/m#A> a pass:DoState, pass:InitialStateOfBehavior ; pass:hasModelComponentID "A" ;
    alps:hasSimpleSimDurationMeanValue "PT2H"^^xsd:dayTimeDuration .
<http://example.org/m#E> a pass:DoState, pass:EndState ; pass:hasModelComponentID "E" ;
    alps:hasSimpleSimDurationMeanValue "PT30M"^^xsd:dayTimeDuration .
<http://example.org/m#T> a pass:DoTransition ; pass:hasSourceState <http://example.org/m#A> ;
    pass:hasTargetState <http://example.org/m#E> ; pass:belongsTo <http://example.org/m#B> .
"#;

fn turtle(text: &str) -> PassDocument {
    PassDocument::parse(text, &ParseOptions::new().format(RdfFormat::Turtle)).expect("Turtle")
}

/// Example5.owl of the conformance suite; `None` (the test is skipped) without the suite.
fn example5() -> Option<PassDocument> {
    let path = common::suite()?.join("models").join("basic").join("Example5.owl");
    if !path.is_file() {
        eprintln!("alps.conformance (Example5.owl) not found: skipped");
        return None;
    }
    Some(PassDocument::load(path).expect("Example5"))
}

// ---------------------------------------------------------------- SiSi

#[test]
fn adds_up_a_sequence_of_states_and_reports_it() {
    let doc = turtle(SISI_TTL);
    let result = sisi::run(&doc.process_models()[0]);
    let s = result.subject("S").expect("S");
    assert!(s.simulated());
    assert_eq!(s.active_duration().mean_hours(), 2.5);
    assert!(s.active_duration().known());
    assert_eq!(s.end_state_chances(), &[("E".to_string(), 1.0)]);
    assert!(
        result
            .subjects_csv()
            .split('\n')
            .nth(1)
            .expect("a row")
            .starts_with("S;true;true;true;true;2.50;0.00;2.50;2.50;")
    );
    assert_eq!(result.end_states_csv(), "subject;endState;chance\nS;E;1.0000\n");
    assert_eq!(result.findings_csv(), "section;severity;subject;element;message\n");
    assert_eq!(s.active_duration().to_string(), "mean 2:30 h, sd 0:00 h, min 2:30 h, max 2:30 h");
    assert!(result.report().contains("#### S\n  active duration:  mean 2:30 h"));
    assert!(result.html("Test <1>").contains("<title>Test &lt;1&gt;</title>"));
    assert!(result.findings_of(SisiSeverity::Error).is_empty());
    assert_eq!(result.settings().max_recursion_depth, 3);

    // a snapshot gives the same times; settings can be changed
    let again =
        sisi::run_snapshot(&doc.process_models()[0].snapshot(), &SiSiSettings::defaults().with_max_recursion_depth(1));
    assert_eq!(again.subject("S").expect("S").active_duration(), s.active_duration());
    assert_eq!(again.settings().max_recursion_depth, 1);
    assert!(!SiSiSettings::defaults().with_absolute_min_max(false).use_absolute_min_max);
    assert_eq!(SiSiSettings::model_check().max_recursion_depth, 2);
    assert_eq!(
        SiSiSettings::defaults().to_string(),
        "SiSiSettings[maxRecursionDepth=3, sigmasForMinMax=6.0, useAbsoluteMinMax=true, \
         warningLevelForPathChances=0.9, maxPathSteps=200000]"
    );
}

#[test]
fn writes_sections_and_severities_as_constants() {
    assert_eq!(Section::RuntimeChance.constant_name(), "RUNTIME_CHANCE");
    assert_eq!(Section::Construction.constant_name(), "CONSTRUCTION");
    assert_eq!(SisiSeverity::Note.constant_name(), "NOTE");
    assert_eq!("ADDITIONAL".parse::<Section>().expect("a section"), Section::Additional);
}

/// A model with a behavior of `n` states in a row, of a minute each.
fn chain_of_states(n: usize) -> PassDocument {
    let mut ttl = SISI_TTL[..SISI_TTL.find("<http://example.org/m#B> a ").expect("B")].to_string();
    ttl.push_str("<http://example.org/m#B> a pass:SubjectBaseBehavior .\n");
    for i in 0..n {
        ttl.push_str(&format!(
            "<http://example.org/m#S{i}> a pass:DoState{}{} ; pass:hasModelComponentID \"S{i}\" ; pass:belongsTo \
             <http://example.org/m#B> ; alps:hasSimpleSimDurationMeanValue \"PT1M\"^^xsd:dayTimeDuration .\n",
            if i == 0 { ", pass:InitialStateOfBehavior" } else { "" },
            if i == n - 1 { ", pass:EndState" } else { "" }
        ));
        if i > 0 {
            ttl.push_str(&format!(
                "<http://example.org/m#T{i}> a pass:DoTransition ; pass:belongsTo <http://example.org/m#B> ; \
                 pass:hasSourceState <http://example.org/m#S{}> ; pass:hasTargetState <http://example.org/m#S{i}> .\n",
                i - 1
            ));
        }
    }
    turtle(&ttl)
}

#[test]
fn simulates_a_long_behavior_without_running_out_of_stack() {
    // the longest path SiSi follows: the path tree is 500 nodes deep, more than a default stack holds
    let n = 500;
    let result = sisi::run(&chain_of_states(n).process_models()[0]);
    let s = result.subject("S").expect("S");
    assert!(s.simulated());
    assert_eq!(s.path_tree_size(), n + 1); // with the terminal node
    assert_eq!(s.path_tree_depth(), n);
    assert!((s.active_duration().mean_nanos() as f64 - n as f64 * 60e9).abs() <= 1000.0); // up to rounding of the sum
    assert_eq!(s.sum_of_end_state_chances(), 1.0);

    let result = sisi::run(&chain_of_states(n + 1).process_models()[0]);
    assert!(!result.subject("S").expect("S").simulated());
    let error = result.findings().iter().find(|f| f.severity() == SisiSeverity::Error).expect("an error");
    assert!(error.message().starts_with("The behavior of S is not simulated: a path has more than 500 steps."));
}

#[test]
fn too_many_paths_are_reported_instead_of_using_up_the_memory() -> Result<()> {
    let doc = PassDocument::create("http://example.org/i");
    let sbd = doc
        .create_process_model("M")?
        .create_subject("Clerk", SubjectKind::FullySpecified)?
        .create_base_behavior("SBD")?;
    let mut previous = sbd.create_state("S0", StateKind::Do)?;
    for i in 1..=40 {
        let next = sbd.create_state(&format!("S{i}"), StateKind::Do)?;
        sbd.create_transition(&format!("T{i}a"), &previous, &next, None)?;
        sbd.create_transition(&format!("T{i}b"), &previous, &next, None)?;
        previous = next;
    }
    previous.set_end_state(true)?;

    let result = sisi::run(&doc.process_models()[0]);
    assert!(!result.subject("Clerk").expect("Clerk").simulated());
    let expected = "The behavior of Clerk is not simulated: the paths of the model have more than 200000 steps";
    assert!(
        result.findings().iter().any(|f| f.severity() == SisiSeverity::Error && f.message().starts_with(expected)),
        "{}",
        result.report()
    );
    assert!(!result.findings().iter().any(|f| f.message().contains("not in a valid path")), "{}", result.report());
    Ok(())
}

#[test]
fn the_limit_of_path_steps_can_be_changed() {
    let doc = chain_of_states(3);
    let simulated = |steps| {
        let settings = SiSiSettings::defaults().with_max_path_steps(steps);
        sisi::run_with(&doc.process_models()[0], &settings).subject("S").expect("S").simulated()
    };
    assert!(!simulated(2));
    assert!(simulated(3));
}

/// A behavior of a subject that sends and receives messages in this order: (kind, partner, message).
fn exchange(subject: &Subject, steps: &[(StateKind, &Subject, &MessageSpecification)]) -> Result<()> {
    let name = subject.id().expect("an ID");
    let sbd = subject.create_base_behavior(&format!("SBD_{name}"))?;
    let end = sbd.create_state(&format!("{name}_end"), StateKind::Do)?;
    end.set_end_state(true)?;
    let mut next = end;
    for (i, (kind, partner, message)) in steps.iter().enumerate().rev() {
        let state = sbd.create_state(&format!("{name}_{i}"), *kind)?;
        sbd.create_transition(&format!("{name}_t{i}"), &state, &next, None)?
            .set_message(Some(partner), Some(message))?;
        next = state;
    }
    next.set_initial_state(true)
}

#[test]
fn subjects_extending_each_other_do_not_run_out_of_stack() -> Result<()> {
    let doc = PassDocument::create("http://example.org/i");
    let model = doc.create_process_model("M")?;
    let asking = model.create_subject("Asking", SubjectKind::FullySpecified)?;
    let (question, answer) = (model.create_message_specification("Q")?, model.create_message_specification("A")?);
    let n = 300;
    let mut subjects = vec![model.create_subject("S0", SubjectKind::Extension)?];
    for i in 1..n {
        let s = model.create_subject(&format!("S{i}"), SubjectKind::Extension)?;
        s.set_extended_subject(Some(&subjects[i - 1]))?;
        subjects.push(s);
    }
    exchange(&asking, &[(StateKind::Send, &subjects[0], &question), (StateKind::Receive, &subjects[0], &answer)])?;
    let unanswered = |result: &sisi::SimulationResult| {
        result.findings().iter().any(|f| f.message().contains("could not get a response from: S0"))
    };
    assert!(unanswered(&sisi::run(&model)));
    subjects[0].set_extended_subject(Some(&subjects[n - 1]))?; // and now in a circle
    assert!(unanswered(&sisi::run(&model)));

    // the last one answers
    exchange(&subjects[n - 1], &[(StateKind::Receive, &asking, &question), (StateKind::Send, &asking, &answer)])?;
    assert!(!unanswered(&sisi::run(&model)));
    Ok(())
}

#[test]
fn a_long_chain_of_first_messages_does_not_run_out_of_stack() -> Result<()> {
    let doc = PassDocument::create("http://example.org/i");
    let model = doc.create_process_model("M")?;
    let n = 150;
    let mut subjects = Vec::new();
    let mut messages = Vec::new();
    for i in 0..n {
        subjects.push(model.create_subject(&format!("S{i}"), SubjectKind::FullySpecified)?);
        messages.push(model.create_message_specification(&format!("M{i}"))?);
    }
    for i in 0..n {
        let mut steps = Vec::new();
        if i > 0 {
            steps.push((StateKind::Receive, &subjects[i - 1], &messages[i]));
        }
        if i + 1 < n {
            steps.push((StateKind::Send, &subjects[i + 1], &messages[i + 1]));
        }
        exchange(&subjects[i], &steps)?;
    }
    let result = sisi::run(&model);
    assert!(result.subjects().iter().all(|s| s.simulated() && s.active_duration().known()), "{}", result.report());
    Ok(())
}

#[test]
fn a_deeply_nested_response_definition_is_reported() -> Result<()> {
    let doc = PassDocument::create("http://example.org/i");
    let model = doc.create_process_model("M")?;
    let subject = model.create_subject("I", SubjectKind::Interface)?;
    let definition = "<a>".repeat(200_000) + &"</a>".repeat(200_000);
    subject.set_value(&format!("{ALPS}hasSimpleSimInterfaceSubjectResponseDefinition"), Some(&definition), None);
    let result = sisi::run(&model);
    assert!(result.findings().iter().any(|f| f.message().contains("nested more than 100 levels deep")));
    Ok(())
}

#[test]
fn reads_the_response_definitions_of_interface_subjects() -> Result<()> {
    let doc = PassDocument::create("http://example.org/i");
    let model = doc.create_process_model("M")?;
    let subject = model.create_subject("I", SubjectKind::Interface)?;
    let definition = format!("{ALPS}hasSimpleSimInterfaceSubjectResponseDefinition");
    subject.set_value(&definition, Some("<responseObjects><r><a>x</a></r></responseObjects>"), None);
    let findings = sisi::run(&model).findings().to_vec();
    assert_eq!(findings.len(), 1);
    assert!(findings[0].message().contains("skipped incomplete or non-numeric response definition: x"));
    subject.set_value(&definition, Some("<responseObjects><r></responseObjects>"), None);
    let findings = sisi::run(&model).findings().to_vec();
    assert_eq!(findings.len(), 1);
    assert!(findings[0].message().starts_with(
        "Warning! Interface subject: I - its response definition cannot be read: mismatched tag: line 1, column "
    ));
    subject.set_value(&definition, Some("<!DOCTYPE x><responseObjects/>"), None);
    let findings = sisi::run(&model).findings().to_vec();
    assert_eq!(findings.len(), 1);
    assert!(findings[0].message().ends_with("cannot be read: DOCTYPE is disallowed"));

    // a complete definition answers the subjects asking the interface
    let text =
        "<responseObjects><r><s>A</s><i>Q</i><o>R</o><m>0.5</m><d>0</d><min/><max/><c>1</c></r></responseObjects>";
    subject.set_value(&definition, Some(text), None);
    assert!(sisi::run(&model).findings().is_empty());
    Ok(())
}

// ---------------------------------------------------------------- the model check

#[test]
fn sorts_the_findings_into_the_sections_of_the_add_in() {
    let Some(doc) = example5() else { return };
    let check = sisi::model_check(&doc.process_models()[0], &ModelCheckOptions::defaults());
    assert_eq!(check.depth(), 2);
    assert!(check.simulated());
    assert!(check.validation().is_none());
    // Example5: two SID messages the behavior never uses and more (construction), a response that never comes
    // (additional), the end-state chances adding up to less than 90% (runtime chance)
    assert_eq!(check.construction_problems().len(), 3, "{check}");
    assert_eq!(check.additional_problems().len(), 1, "{check}");
    assert_eq!(check.runtime_chance_problems().len(), 1, "{check}");
    assert_eq!(
        check.findings().len(),
        check.construction_problems().len() + check.additional_problems().len() + check.runtime_chance_problems().len()
    );
    assert!(check.advice().starts_with("Fix the construction problems first"));
    assert!(!check.is_clean());
    let text = check.to_string();
    assert!(text.contains("#### Construction Problems (3)"));
    assert!(text.contains("Advice: "));
}

#[test]
fn writes_valid_json_with_counts_and_findings() {
    let Some(doc) = example5() else { return };
    let check = sisi::model_check(&doc.process_models()[0], &ModelCheckOptions::defaults());
    let json: serde_json::Value = serde_json::from_str(&check.to_json()).expect("JSON");
    assert_eq!(json["depth"], 2);
    assert!(json["validation"].is_null());
    assert_eq!(json["counts"]["construction"], 3);
    assert_eq!(json["findings"].as_array().expect("findings").len(), check.findings().len());
    assert_eq!(json["findings"][0]["section"], "CONSTRUCTION");
    assert_eq!(json["advice"], check.advice());
    assert_eq!(json["findings"][0]["message"], check.findings()[0].message());
}

#[test]
fn does_not_validate_an_unchanged_document_twice() {
    let Some(doc) = example5() else { return };
    let model = &doc.process_models()[0];
    let options = ModelCheckOptions::defaults().with_validation();
    let first = sisi::model_check(model, &options);
    assert!(first.validation().is_some());
    assert!(!first.validation_reused());
    let second = sisi::model_check(model, &options);
    assert!(second.validation_reused(), "the document has not changed");
    assert!(first.validation().expect("v").same_report(second.validation().expect("v")));
    model.set_label(Some("changed"), "");
    assert!(!sisi::model_check(model, &options).validation_reused(), "changed documents are validated again");
    let json: serde_json::Value = serde_json::from_str(&second.to_json()).expect("JSON");
    assert_eq!(json["validation"]["reused"], true);
}

#[test]
fn does_not_run_sisi_after_validation_errors_unless_asked() -> Result<()> {
    let Some(doc) = example5() else { return Ok(()) };
    let model = &doc.process_models()[0];
    // a send state that is also an end state: types the ontology declares disjoint, a validation error
    let behavior = model.layers()[0].subjects()[0].base_behavior().expect("a base behavior");
    behavior.create_state("SendAndEnd", StateKind::Send)?.set_end_state(true)?;
    let stopped = sisi::model_check(model, &ModelCheckOptions::defaults().with_validation());
    assert!(!stopped.validation().expect("v").conforms(), "{stopped}");
    assert!(!stopped.simulated());
    assert!(!stopped.validation_reused(), "the changed document was validated anew");
    assert!(stopped.findings().is_empty());
    assert!(stopped.advice().contains("SiSi did not run"));
    assert!(stopped.to_string().contains("#### SiSi did not run"));
    let json: serde_json::Value = serde_json::from_str(&stopped.to_json()).expect("JSON");
    assert_eq!(json["validation"]["reused"], false);
    let forced = sisi::model_check(
        model,
        &ModelCheckOptions::defaults().with_validation().simulating_despite_validation_errors(),
    );
    assert!(forced.simulated());
    assert!(forced.validation_reused());
    assert!(forced.advice().starts_with("The ontology validation found"));
    Ok(())
}

#[test]
fn cannot_validate_a_snapshot() {
    let Some(doc) = example5() else { return };
    let model = &doc.process_models()[0];
    let error = sisi::model_check_snapshot(&model.snapshot(), &ModelCheckOptions::defaults().with_validation());
    assert!(matches!(error, Err(Error::InvalidArgument(_))));
    let from_snapshot = sisi::model_check_snapshot(&model.snapshot(), &ModelCheckOptions::defaults()).expect("check");
    assert_eq!(sisi::model_check(model, &ModelCheckOptions::defaults()).to_json(), from_snapshot.to_json());
}

#[test]
fn has_a_depth_of_one_to_five() {
    assert!(matches!(ModelCheckOptions::defaults().with_depth(0), Err(Error::InvalidArgument(_))));
    assert!(matches!(ModelCheckOptions::defaults().with_depth(6), Err(Error::InvalidArgument(_))));
    assert_eq!(ModelCheckOptions::defaults().with_depth(5).expect("depth 5").depth(), 5);
    assert_eq!(
        ModelCheckOptions::defaults().with_validation().to_string(),
        "ModelCheckOptions[depth=2, validation=true, simulateDespiteValidationErrors=false]"
    );
}

#[test]
fn results_can_be_shared_between_threads() {
    fn shareable<T: Send + Sync>() {}
    shareable::<sisi::SimulationResult>();
    shareable::<sisi::ModelCheckReport>();
}
