//! The model check: SiSi run with the settings of the Visio add-in's Model Check button, reporting only its findings,
//! sorted into the add-in's sections; optionally the library's ontology validation runs first.

use std::fmt;

use crate::element::ProcessModel;
use crate::error::{Error, Result};
use crate::sisi::java::json_quote;
use crate::sisi::results::{Finding, Section, SiSiSettings};
use crate::snapshot::ProcessSnapshot;
use crate::validation::ValidationReport;

/// What [`model_check`] does: the recursion depth of its SiSi run, and whether the library's ontology validation
/// runs first. The `with_...` methods return changed copies.
///
/// ```
/// use alps_api::sisi::ModelCheckOptions;
/// # fn main() -> alps_api::Result<()> {
/// ModelCheckOptions::defaults(); // SiSi only, depth 2 (the Model Check button)
/// ModelCheckOptions::defaults().with_depth(1)?; // faster: enough for construction problems
/// ModelCheckOptions::defaults().with_validation(); // validation first (or its still current result), then SiSi
/// ModelCheckOptions::defaults().with_validation().simulating_despite_validation_errors();
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelCheckOptions {
    depth: i32,
    validates: bool,
    simulates_despite_validation_errors: bool,
}

impl ModelCheckOptions {
    /// The Visio add-in's Model Check button: SiSi with recursion depth 2, without the ontology validation.
    pub fn defaults() -> Self {
        ModelCheckOptions { depth: 2, validates: false, simulates_despite_validation_errors: false }
    }

    /// The recursion depth of the SiSi run, 1 to 5.
    pub fn depth(&self) -> i32 {
        self.depth
    }

    /// Whether the ontology validation runs before SiSi.
    pub fn validates(&self) -> bool {
        self.validates
    }

    /// Whether SiSi runs even if the validation found errors.
    pub fn simulates_despite_validation_errors(&self) -> bool {
        self.simulates_despite_validation_errors
    }

    /// These options with another recursion depth, 1 to 5: 1 already reaches every element (enough for construction
    /// problems), 2 or 3 give reliable runtime chances; time and memory grow exponentially with it. Fails with
    /// [`Error::InvalidArgument`] for another depth.
    pub fn with_depth(self, depth: i32) -> Result<Self> {
        if !(1..=5).contains(&depth) {
            return Err(Error::InvalidArgument(format!("The model check's depth must be 1 to 5, not {depth}")));
        }
        Ok(ModelCheckOptions { depth, ..self })
    }

    /// These options, running the library's ontology validation before SiSi, with the document's validation options.
    /// If the document was validated after its last change, that result is used instead of validating again. With
    /// validation errors SiSi does not run, as its results would not be meaningful (see
    /// [`simulating_despite_validation_errors`](Self::simulating_despite_validation_errors)).
    pub fn with_validation(self) -> Self {
        ModelCheckOptions { validates: true, ..self }
    }

    /// These options, running SiSi even if the validation found errors.
    pub fn simulating_despite_validation_errors(self) -> Self {
        ModelCheckOptions { simulates_despite_validation_errors: true, ..self }
    }
}

impl Default for ModelCheckOptions {
    fn default() -> Self {
        Self::defaults()
    }
}

/// `ModelCheckOptions[depth=2, validation=true, simulateDespiteValidationErrors=false]`.
impl fmt::Display for ModelCheckOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "ModelCheckOptions[depth={}, validation={}, simulateDespiteValidationErrors={}]",
            self.depth, self.validates, self.simulates_despite_validation_errors
        )
    }
}

/// Runs the model check on a process model of a document: SiSi with the settings of the Visio add-in's Model Check
/// button, its findings sorted into the add-in's sections; with
/// [`ModelCheckOptions::with_validation`] the ontology validation first. A validation made after the document's last
/// change is reused (see [`PassDocument::current_validation`](crate::PassDocument::current_validation)).
///
/// ```no_run
/// use alps_api::sisi::{self, ModelCheckOptions, Section};
/// # fn main() -> alps_api::Result<()> {
/// let doc = alps_api::PassDocument::load("order-process.owl")?;
/// let model = &doc.process_models()[0];
/// let check = sisi::model_check(model, &ModelCheckOptions::defaults()); // SiSi's findings, depth 2
/// for f in check.construction_problems() {
///     println!("fix first: {f}");
/// }
/// println!("{}", check.findings_in(Section::RuntimeChance).len());
/// let check = sisi::model_check(model, &ModelCheckOptions::defaults().with_validation());
/// println!("{check}"); // text for people; check.to_json() for agents
/// # Ok(())
/// # }
/// ```
pub fn model_check(model: &ProcessModel, options: &ModelCheckOptions) -> ModelCheckReport {
    let settings = SiSiSettings::model_check().with_max_recursion_depth(options.depth);
    let mut validation = None;
    let mut reused = false;
    if options.validates {
        let doc = model.document();
        let report = match doc.current_validation() {
            Some(current) => {
                reused = true;
                current
            }
            None => doc.validate(),
        };
        log::info!(target: super::LOG_TARGET,
            "Model check of {}: validation {}: {} error(s), {} warning(s)",
            model.iri(),
            if reused { "reused (the document has not changed since)" } else { "run" },
            report.errors().len(),
            report.warnings().len()
        );
        let conforms = report.conforms();
        validation = Some(report);
        if !conforms && !options.simulates_despite_validation_errors {
            log::info!(target: super::LOG_TARGET,
                "Model check of {}: SiSi not run because of the validation errors", model.iri());
            return ModelCheckReport::new(model.iri(), options.depth, validation, reused, false, Vec::new());
        }
    }
    let findings = super::run_with(model, &settings).findings;
    ModelCheckReport::new(model.iri(), options.depth, validation, reused, true, findings)
}

/// Runs the model check on a snapshot: SiSi only, as a snapshot cannot be validated. Fails with
/// [`Error::InvalidArgument`] if the options ask for the validation.
pub fn model_check_snapshot(model: &ProcessSnapshot, options: &ModelCheckOptions) -> Result<ModelCheckReport> {
    if options.validates {
        return Err(Error::InvalidArgument(
            "A snapshot cannot be validated: check the process model instead".to_string(),
        ));
    }
    let settings = SiSiSettings::model_check().with_max_recursion_depth(options.depth);
    let findings = super::run_snapshot(model, &settings).findings;
    Ok(ModelCheckReport::new(model.iri(), options.depth, None, false, true, findings))
}

/// What [`model_check`] found: SiSi's findings in the Visio add-in's sections, the ontology validation if it ran,
/// and advice what to do next. `Display` is a text report for people, [`to_json`](Self::to_json) the same for
/// programs and agents (its format is fixed: see FORMAT.md of alps.conformance).
#[derive(Debug, Clone)]
pub struct ModelCheckReport {
    model_iri: String,
    depth: i32,
    validation: Option<ValidationReport>,
    validation_reused: bool,
    simulated: bool,
    findings: Vec<Finding>,
}

impl ModelCheckReport {
    fn new(
        model_iri: &str,
        depth: i32,
        validation: Option<ValidationReport>,
        validation_reused: bool,
        simulated: bool,
        findings: Vec<Finding>,
    ) -> Self {
        ModelCheckReport { model_iri: model_iri.to_string(), depth, validation, validation_reused, simulated, findings }
    }

    /// The IRI of the checked process model.
    pub fn model_iri(&self) -> &str {
        &self.model_iri
    }

    /// The recursion depth of the SiSi run.
    pub fn depth(&self) -> i32 {
        self.depth
    }

    /// The ontology validation, if the check included it.
    pub fn validation(&self) -> Option<&ValidationReport> {
        self.validation.as_ref()
    }

    /// Whether the validation was taken from an earlier validation of the unchanged document.
    pub fn validation_reused(&self) -> bool {
        self.validation_reused
    }

    /// Whether SiSi ran; it does not if the validation found errors (unless the options say otherwise).
    pub fn simulated(&self) -> bool {
        self.simulated
    }

    /// All of SiSi's findings, section by section in the order SiSi found them.
    pub fn findings(&self) -> &[Finding] {
        &self.findings
    }

    /// The findings of one section.
    pub fn findings_in(&self, section: Section) -> Vec<&Finding> {
        self.findings.iter().filter(|f| f.section == section).collect()
    }

    /// The findings to fix first: the structure of the model is broken.
    pub fn construction_problems(&self) -> Vec<&Finding> {
        self.findings_in(Section::Construction)
    }

    /// The findings about the communication between the subjects.
    pub fn additional_problems(&self) -> Vec<&Finding> {
        self.findings_in(Section::Additional)
    }

    /// The findings about the chances of paths and end states.
    pub fn runtime_chance_problems(&self) -> Vec<&Finding> {
        self.findings_in(Section::RuntimeChance)
    }

    /// Whether nothing was found: no validation errors and no SiSi findings. Validation warnings do not count.
    pub fn is_clean(&self) -> bool {
        self.validation.as_ref().is_none_or(ValidationReport::conforms) && self.simulated && self.findings.is_empty()
    }

    /// What to do next, as the Visio add-in tells its agents.
    pub fn advice(&self) -> String {
        if let Some(v) = &self.validation
            && !v.conforms()
            && !self.simulated
        {
            return format!(
                "The ontology validation found {} error(s), so SiSi did not run: its results would not be meaningful. \
                 Fix the validation errors first, then check again.",
                v.errors().len()
            );
        }
        let prefix = match &self.validation {
            Some(v) if !v.conforms() => {
                format!("The ontology validation found {} error(s): fix them first. ", v.errors().len())
            }
            _ => String::new(),
        };
        if !self.construction_problems().is_empty() {
            return prefix
                + "Fix the construction problems first (structure: messages of the SID that a behavior never sends or \
                   receives, missing start states, transitions without partner or message), then check again. The \
                   other findings are often consequences of them: ignore them until there are no construction \
                   problems.";
        }
        let depth = self.depth;
        if !self.findings.is_empty() {
            let deeper = if depth < 3 {
                format!(
                    "; for more reliable runtime chances check again with depth {} (slower)",
                    if depth < 2 { "2 or 3" } else { "3" }
                )
            } else {
                String::new()
            };
            return format!(
                "{prefix}No construction problems. The other findings are hints of the simulation (responses that never \
                 come, chances of paths and end states){deeper}. Fix those that point to a real modelling error (e.g. \
                 subjects waiting for each other). A sum of chances to reach an end state of 0 is normal for a behavior \
                 that runs in a cycle."
            );
        }
        if depth < 2 {
            return prefix
                + "The simulation found no problems at depth 1. For the runtime chances check again with depth 2 or 3 \
                   (slower).";
        }
        prefix + "The simulation found no problems."
    }

    /// The report as JSON, in the format all PASS libraries write (FORMAT.md of alps.conformance).
    pub fn to_json(&self) -> String {
        let mut out = String::from("{\n");
        out.push_str(&format!("  \"model\": {},\n", json_quote(&self.model_iri)));
        out.push_str(&format!("  \"depth\": {},\n", self.depth));
        match &self.validation {
            None => out.push_str("  \"validation\": null,\n"),
            Some(v) => {
                out.push_str(&format!(
                    "  \"validation\": {{\"reused\": {}, \"errors\": {}, \"warnings\": {}, \"issues\": [",
                    self.validation_reused,
                    v.errors().len(),
                    v.warnings().len()
                ));
                let issues = v.issues();
                for (i, issue) in issues.iter().enumerate() {
                    out.push_str(&format!(
                        "\n    {{\"severity\": {}, \"rule\": {}, \"check\": {}, \"element\": {}, \"message\": {}}}",
                        json_quote(issue.severity().constant_name()),
                        json_quote(issue.rule()),
                        json_quote(issue.check().constant_name()),
                        json_quote(issue.element_iri()),
                        json_quote(issue.message())
                    ));
                    out.push_str(if i < issues.len() - 1 { "," } else { "\n  " });
                }
                out.push_str("]},\n");
            }
        }
        out.push_str(&format!("  \"simulated\": {},\n", self.simulated));
        out.push_str(&format!(
            "  \"counts\": {{\"construction\": {}, \"additional\": {}, \"runtimeChance\": {}}},\n",
            self.construction_problems().len(),
            self.additional_problems().len(),
            self.runtime_chance_problems().len()
        ));
        out.push_str(&format!("  \"advice\": {},\n", json_quote(&self.advice())));
        out.push_str("  \"findings\": [");
        for (i, f) in self.findings.iter().enumerate() {
            out.push_str(&format!(
                "\n    {{\"section\": {}, \"severity\": {}, \"subject\": {}, \"element\": {}, \"message\": {}}}",
                json_quote(f.section.constant_name()),
                json_quote(f.severity.constant_name()),
                json_quote(&f.subject),
                json_quote(&f.element_iri),
                json_quote(&f.message)
            ));
            out.push_str(if i < self.findings.len() - 1 { "," } else { "\n  " });
        }
        out.push_str("]\n}\n");
        out
    }
}

/// A text report: the validation if it ran, then SiSi's findings section by section, then the advice.
impl fmt::Display for ModelCheckReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "Model check of {} (depth {})", self.model_iri, self.depth)?;
        if let Some(v) = &self.validation {
            writeln!(
                f,
                "#### Ontology validation{}: {} error(s), {} warning(s)",
                if self.validation_reused { " (reused)" } else { "" },
                v.errors().len(),
                v.warnings().len()
            )?;
            for i in v.issues() {
                writeln!(f, "  {i}")?;
            }
        }
        if !self.simulated {
            writeln!(f, "#### SiSi did not run")?;
        } else {
            for (title, section) in [
                ("Construction Problems", Section::Construction),
                ("Additional Problems", Section::Additional),
                ("Runtime Chance Problems", Section::RuntimeChance),
            ] {
                let list = self.findings_in(section);
                writeln!(f, "#### {title} ({})", list.len())?;
                for finding in list {
                    writeln!(f, "  {finding}")?;
                }
            }
        }
        writeln!(f, "Advice: {}", self.advice())
    }
}
