# Checking and simulating a model

You got a PASS model from someone else, or exported it from a modelling tool. This tutorial finds out what is wrong
with it, repairs it, and calculates how long the process takes. It takes about 10 minutes and builds on
[Getting started](GETTING_STARTED.md). The complete program is
[check_and_simulate.rs](../examples/check_and_simulate.rs); a test runs it with every `cargo test`.

The same tutorial exists for the other PASS libraries, with the same model and the same output:
[Java](https://github.com/I2PM/alps.java.api/blob/master/docs/CHECK_AND_SIMULATE.md),
[Python](https://github.com/I2PM/alps.python.api/blob/main/docs/CHECK_AND_SIMULATE.md),
[TypeScript](https://github.com/I2PM/alps.typescript.api/blob/main/docs/CHECK_AND_SIMULATE.md) and
[C#](https://github.com/I2PM/alps.net.api/blob/main/v2/docs/CHECK_AND_SIMULATE.md).

## 1. The model

Download [holiday-request.owl](holiday-request.owl) (on GitHub, with the button *Download raw file*). An employee asks
for a holiday; the manager decides and approves or rejects it. The states have durations, and the manager's two
decisions have chances: 80 % yes, 20 % no. These are the *SimpleSim* values that the Visio add-in writes.

The simulation, SiSi, is part of the library: the module `alps_api::sisi`. Take the project of
[Getting started](GETTING_STARTED.md#1-get-the-library), or make a new one the same way. Put the program into
`src/main.rs` and the model into the project's folder, next to `Cargo.toml`, and run it:

```sh
cargo run -- holiday-request.owl
```

It uses these parts of the library:

```rust,ignore
use alps_api::sisi::{self, ModelCheckOptions};
use alps_api::{MessageSpecification, PassDocument, State, StateKind, Subject, SubjectBehavior, Transition, alps};
```

## 2. What the file itself got wrong

Files from other tools often contain small mistakes that a strict reader would refuse. The library reads them, keeps
everything, and tells you what it had to work around:

<!-- snippet: load -->
```rust,ignore
let doc = PassDocument::load(file)?;
for issue in doc.load_issues() {
    println!("{} in line {}", issue.kind().constant_name(), issue.line());
}
```

```text
IRI_REPAIRED in line 57
LITERAL_INVALID in line 11
```

An address contained a space (`...#Holiday Request`), which the library repaired. And one value is not valid; more
about it in step 4. `issue.message()` explains each one in detail.

## 3. What the model got wrong

Validation checks the model against the rules of PASS:

<!-- snippet: validate -->
```rust,ignore
for issue in doc.validate().issues() {
    println!("{} {}: {}", issue.severity(), issue.rule(), issue.message());
}
```

```text
WARNING send-without-receive: Transition 'RejectionSent': sends MessageSpecification 'Rejection' to Subject 'Employee', whose behaviors never receive it from Subject 'Manager'
```

The manager can send a rejection, but the employee only waits for an approval. Whoever drew this model forgot the
unhappy path: the employee would wait forever.

## 4. Repair both

The invalid value is the time the manager needs: `PT2,5H`, with a decimal comma. The standard wants `PT2H30M`. And the
employee gets the missing path: receive the rejection, and stay at work.

<!-- snippet: repair -->
```rust,ignore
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
```

```text
invalid duration: PT2,5H
findings now: 0
```

`alps` holds the names of all properties of the ALPS ontology; `value` and `set_value` work with any of them.

## 5. How long does it take?

SiSi goes through all paths of all subjects, waits where a subject waits for a message, and calculates times and
chances:

<!-- snippet: simulate -->
```rust,ignore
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
```

```text
Employee: mean 3:38 h, sd 0:24 h, min 2:50 h, max 3:50 h
  waiting: mean 2:30 h, sd 0:00 h, min 2:30 h, max 2:30 h
  ends in PlanHoliday: 80 %
  ends in StayAtWork: 20 %
Manager: mean 2:30 h, sd 0:00 h, min 2:30 h, max 2:30 h
  waiting: mean 0:00 h, sd 0:00 h, min 0:00 h, max 0:00 h
  ends in Finished: 100 %
```

A holiday request takes the employee 3 hours and 38 minutes on average, of which 2 and a half are waiting for the
manager. *sd* is the standard deviation, *min* and *max* are the shortest and the longest way through the process. In
one of five cases it ends with staying at work. The chances are weights: SiSi makes them add up to 100 %, so 80 and 20
mean the same as 0.8 and 0.2.

## 6. What if?

What would change if the manager decided faster? Change the value and simulate again:

<!-- snippet: whatif -->
```rust,ignore
for duration in ["PT4H", "PT1H", "PT15M"] {
    decide.set_value(alps::hasSimpleSimDurationMeanValue, Some(duration), Some(duration_type));
    let result = sisi::run(model);
    let hours = result.subject("Employee").expect("no result for Employee").active_duration().mean_hours();
    println!("Manager decides in {duration}: {hours:.2} hours");
}
```

```text
Manager decides in PT4H: 5.13 hours
Manager decides in PT1H: 2.13 hours
Manager decides in PT15M: 1.38 hours
```

The whole process follows the manager's time: every hour saved there is an hour saved for the employee.

## 7. The model check

Behind the button *Model Check* in the Visio add-in is the same simulation, but it only reports what looks wrong.
Suppose someone deletes the transition with which the manager sends the approval:

<!-- snippet: check -->
```rust,ignore
doc.element_by_id_of::<Transition>("ApprovalSent").expect("no transition ApprovalSent").delete();
let check = sisi::model_check(model, &ModelCheckOptions::defaults());
for finding in check.findings() {
    println!("{} {finding}", finding.section());
}
println!("{}", check.advice());
```

```text
CONSTRUCTION ERROR [Manager] state: SendApproval - send states must have at least one out-going send transition.
CONSTRUCTION WARNING [Manager] The message > Approval < is defined to be send in the SID but never send in SBD
ADDITIONAL WARNING [Employee] receive transition: ApprovalReceived - could not get a response from: Manager asking for message: Approval - in response to message: Request
ADDITIONAL WARNING [Manager] shape: SendApproval not in a valid path 
RUNTIME_CHANCE NOTE [Manager] Note: Sum of chances to reach an end states in subject Manager is: 0.2 . -> This could be an indicator for errors if the behavior is linear (should be close to 1,0) . However, if your behavior is cyclic, this is relatively normal.
Fix the construction problems first (structure: messages of the SID that a behavior never sends or receives, missing start states, transitions without partner or message), then check again. The other findings are often consequences of them: ignore them until there are no construction problems.
```

One missing arrow causes five findings. They come in sections: *construction* problems are mistakes in the model
itself, the others are often only their consequences. So fix the first ones first and check again, as the advice says.
`check.to_json()` gives the same result to other programs.

## The complete output

<!-- output -->
```text
IRI_REPAIRED in line 57
LITERAL_INVALID in line 11
WARNING send-without-receive: Transition 'RejectionSent': sends MessageSpecification 'Rejection' to Subject 'Employee', whose behaviors never receive it from Subject 'Manager'
invalid duration: PT2,5H
findings now: 0
Employee: mean 3:38 h, sd 0:24 h, min 2:50 h, max 3:50 h
  waiting: mean 2:30 h, sd 0:00 h, min 2:30 h, max 2:30 h
  ends in PlanHoliday: 80 %
  ends in StayAtWork: 20 %
Manager: mean 2:30 h, sd 0:00 h, min 2:30 h, max 2:30 h
  waiting: mean 0:00 h, sd 0:00 h, min 0:00 h, max 0:00 h
  ends in Finished: 100 %
Manager decides in PT4H: 5.13 hours
Manager decides in PT1H: 2.13 hours
Manager decides in PT15M: 1.38 hours
CONSTRUCTION ERROR [Manager] state: SendApproval - send states must have at least one out-going send transition.
CONSTRUCTION WARNING [Manager] The message > Approval < is defined to be send in the SID but never send in SBD
ADDITIONAL WARNING [Employee] receive transition: ApprovalReceived - could not get a response from: Manager asking for message: Approval - in response to message: Request
ADDITIONAL WARNING [Manager] shape: SendApproval not in a valid path 
RUNTIME_CHANCE NOTE [Manager] Note: Sum of chances to reach an end states in subject Manager is: 0.2 . -> This could be an indicator for errors if the behavior is linear (should be close to 1,0) . However, if your behavior is cyclic, this is relatively normal.
Fix the construction problems first (structure: messages of the SID that a behavior never sends or receives, missing start states, transitions without partner or message), then check again. The other findings are often consequences of them: ignore them until there are no construction problems.
```

## Where to go next

- `result.html("Holiday request")` gives the results as a web page, `result.subjects_csv()` as a table; write them to a
  file with `std::fs::write`. More in the README on [SiSi and the model check](../README.md#sisi-and-the-model-check).
- [Working together on a model](WORKING_TOGETHER.md): several people, git, and servers.
