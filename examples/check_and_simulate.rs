//! The program of docs/CHECK_AND_SIMULATE.md, complete. Run it with the path of holiday-request.owl:
//! `cargo run --example check_and_simulate -- docs/holiday-request.owl`. The parts between the "// [name]" and
//! "// [/name]" lines are shown in the tutorial; tests/tutorials.rs checks that they match, and that the output is the
//! tutorial's.

use alps_api::sisi::{self, ModelCheckOptions};
use alps_api::{MessageSpecification, PassDocument, State, StateKind, Subject, SubjectBehavior, Transition, alps};

fn main() -> alps_api::Result<()> {
    let file = std::env::args().nth(1).unwrap_or_else(|| "holiday-request.owl".to_string());

    // [load]
    let doc = PassDocument::load(file)?;
    for issue in doc.load_issues() {
        println!("{} in line {}", issue.kind().constant_name(), issue.line());
    }
    // [/load]

    // [validate]
    for issue in doc.validate().issues() {
        println!("{} {}: {}", issue.severity(), issue.rule(), issue.message());
    }
    // [/validate]

    // [repair]
    let duration_type = "http://www.w3.org/2001/XMLSchema#dayTimeDuration";
    let decide = doc.element_by_id_of::<State>("Decide").expect("no state Decide");
    let invalid = decide.value(alps::hasSimpleSimDurationMeanValue).unwrap_or_default();
    println!("invalid duration: {invalid}");
    decide.set_value(alps::hasSimpleSimDurationMeanValue, Some("PT2H30M"), Some(duration_type));

    let employee = doc.element_by_id_of::<SubjectBehavior>("SBD_Employee").expect("no behavior SBD_Employee");
    let await_answer = doc.element_by_id_of::<State>("AwaitAnswer").expect("no state AwaitAnswer");
    let manager = doc.element_by_id_of::<Subject>("Manager").expect("no subject Manager");
    let rejection = doc.element_by_id_of::<MessageSpecification>("Rejection").expect("no message Rejection");
    let stay_at_work = employee.create_state("StayAtWork", StateKind::Do)?;
    stay_at_work.set_end_state(true)?;
    employee
        .create_transition("RejectionReceived", &await_answer, &stay_at_work, None)?
        .set_message(Some(&manager), Some(&rejection))?;
    println!("findings now: {}", doc.validate().issues().len());
    // [/repair]

    // [simulate]
    let model = &doc.process_models()[0];
    let result = sisi::run(model);
    for subject in result.subjects() {
        println!("{}: {}", subject.name(), subject.active_duration());
        println!("  waiting: {}", subject.waiting_duration());
        let mut ends = subject.end_state_chances().to_vec();
        ends.sort_by(|a, b| a.0.cmp(&b.0)); // by name
        for (state, chance) in ends {
            println!("  ends in {state}: {:.0} %", chance * 100.0);
        }
    }
    // [/simulate]

    // [whatif]
    for duration in ["PT4H", "PT1H", "PT15M"] {
        decide.set_value(alps::hasSimpleSimDurationMeanValue, Some(duration), Some(duration_type));
        let result = sisi::run(model);
        let hours = result.subject("Employee").expect("no result for Employee").active_duration().mean_hours();
        println!("Manager decides in {duration}: {hours:.2} hours");
    }
    // [/whatif]

    // [check]
    doc.element_by_id_of::<Transition>("ApprovalSent").expect("no transition ApprovalSent").delete();
    let check = sisi::model_check(model, &ModelCheckOptions::defaults());
    for finding in check.findings() {
        println!("{} {finding}", finding.section());
    }
    println!("{}", check.advice());
    // [/check]
    Ok(())
}
