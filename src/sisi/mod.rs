//! SiSi (SimpleSim): the model check and time/chance simulation of the ALPS Visio add-in, working on process models
//! of this library instead of Visio drawings. Experimental, like the Java, Python, TypeScript and .NET ports it
//! follows; its results are identical to theirs.
//!
//! SiSi computes, for each subject, the time of one run of its behavior (including waiting for messages from
//! others), its waiting and billed times, costs, the chances to end in each end state, value stream (VSM) times and
//! the times per element category; and it reports the modelling problems it finds while building the paths, in the
//! sections of the add-in's model check report.
//!
//! Logging (target `alps_api::sisi`, through the `log` facade): a summary of every run and the model check's
//! validation step at Info; the subjects, the findings and the number of iterations at Debug.
//!
//! ```no_run
//! use alps_api::sisi::{self, ModelCheckOptions};
//! # fn main() -> alps_api::Result<()> {
//! let doc = alps_api::PassDocument::load("order-process.owl")?;
//! let model = &doc.process_models()[0];
//! let result = sisi::run(model);
//! println!("{}", result.report());
//! println!("{}", result.subjects_csv());
//! let check = sisi::model_check(model, &ModelCheckOptions::defaults()); // the Model Check button
//! println!("{check}"); // or check.to_json()
//! # Ok(())
//! # }
//! ```

use std::collections::HashMap;
use std::time::Instant;

use crate::element::ProcessModel;
use crate::snapshot::ProcessSnapshot;

mod data;
mod engine;
pub(crate) mod java;
mod mini_xml;
mod model_check;
mod reports;
mod results;

pub use model_check::{ModelCheckOptions, ModelCheckReport, model_check, model_check_snapshot};
pub use results::{
    CategoryTime, CostStats, Finding, MessageCategoryTime, Section, Severity, SiSiSettings, SimulationResult,
    SubjectResult, TimeStats, ValueStreamSummary,
};

/// The target of SiSi's log messages.
pub const LOG_TARGET: &str = "alps_api::sisi";

/// The stack of the thread a simulation runs on: path trees are built recursively and can be deep. With
/// [`STACK_PER_SUBJECT`] in addition; only what is used needs memory.
const STACK_SIZE: usize = if cfg!(target_pointer_width = "64") { 256 * 1024 * 1024 } else { 64 * 1024 * 1024 };

/// More stack for each subject: subjects can depend on each other in a row (one extends the next, or sends to it), which
/// is followed recursively.
const STACK_PER_SUBJECT: usize = 16 * 1024;

/// Runs SiSi on a process model of a document with the add-in's default settings ([`SiSiSettings::defaults`]).
pub fn run(model: &ProcessModel) -> SimulationResult {
    run_with(model, &SiSiSettings::defaults())
}

/// Runs SiSi on a process model of a document with the given settings. The document also gives the names of
/// element categories.
pub fn run_with(model: &ProcessModel, settings: &SiSiSettings) -> SimulationResult {
    let snapshot = model.snapshot();
    let doc = model.document();
    let mut labels = HashMap::new();
    for t in engine::Simulation::category_types(&snapshot) {
        if let Some(label) = doc.label_of(&t) {
            labels.insert(t, label);
        }
    }
    logged(&snapshot, settings, labels)
}

/// Runs SiSi on a snapshot; element categories are then named by their IDs, because a snapshot does not hold the
/// labels of the category classes.
pub fn run_snapshot(model: &ProcessSnapshot, settings: &SiSiSettings) -> SimulationResult {
    logged(model, settings, HashMap::new())
}

fn logged(model: &ProcessSnapshot, settings: &SiSiSettings, labels: HashMap<String, String>) -> SimulationResult {
    let started = Instant::now();
    let settings = *settings;
    let result = std::thread::scope(|scope| {
        let worker = std::thread::Builder::new()
            .name("SiSi".to_string())
            .stack_size(STACK_SIZE.saturating_add(model.subjects().len().saturating_mul(STACK_PER_SUBJECT)))
            .spawn_scoped(scope, move || engine::Simulation::new(model, settings, labels).run())
            .expect("a thread for SiSi");
        match worker.join() {
            Ok(result) => result,
            Err(panic) => std::panic::resume_unwind(panic),
        }
    });
    log::info!(target: LOG_TARGET,
        "SiSi on {} (depth {}): {} subject(s), {} finding(s): {} construction, {} additional, {} runtime chance; {} ms",
        model.iri(),
        settings.max_recursion_depth,
        result.subjects.len(),
        result.findings.len(),
        result.findings_in(Section::Construction).len(),
        result.findings_in(Section::Additional).len(),
        result.findings_in(Section::RuntimeChance).len(),
        started.elapsed().as_millis()
    );
    result
}
