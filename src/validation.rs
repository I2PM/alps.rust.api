//! Validation: the groups of checks, the findings, the report and the options.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt;
use std::str::FromStr;
use std::sync::Arc;

use crate::document::PassDocument;
use crate::element::PassElement;
use crate::error::Error;
use crate::internal::text::cmp_ordinal;

macro_rules! named_enum {
    (
        $(#[$meta:meta])*
        $name:ident {
            $( $(#[$vmeta:meta])* $variant:ident = $constant:literal, )*
        }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum $name {
            $( $(#[$vmeta])* $variant, )*
        }

        impl $name {
            /// All values, in their order.
            pub const ALL: &'static [$name] = &[$($name::$variant),*];

            /// The name the other PASS libraries and the conformance suite use (e.g. `LINK_TYPES`).
            pub fn constant_name(self) -> &'static str {
                match self { $($name::$variant => $constant,)* }
            }
        }

        /// The constant name (e.g. `LINK_TYPES`).
        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.constant_name())
            }
        }

        /// Parses a constant name (e.g. `LINK_TYPES`) or a Rust name (e.g. `LinkTypes`).
        impl FromStr for $name {
            type Err = Error;

            fn from_str(s: &str) -> Result<Self, Error> {
                $(
                    if s == $constant || s == stringify!($variant) {
                        return Ok($name::$variant);
                    }
                )*
                Err(Error::InvalidArgument(format!("No {} named {}", stringify!($name), s)))
            }
        }
    };
}

named_enum! {
    /// Groups of checks. Later versions may add groups.
    Check {
        /// What an element must have, and how many: a transition has one source and one target state, a send
        /// transition a send condition naming the message, a behavior one initial state, and so on (SHACL shapes
        /// derived from the ontologies' restrictions, read strictly). Also: types in the PASS namespaces that the
        /// ontologies do not define.
        Structure = "STRUCTURE",
        /// Types the ontologies declare disjoint on one element, such as a state that is a send and an end state.
        Contradictions = "CONTRADICTIONS",
        /// Links to the wrong kind of element (by the ranges in the ontologies), and links to undescribed elements.
        LinkTypes = "LINK_TYPES",
        /// Inside each behavior: unreachable states, dead ends, transitions that do not fit their source state.
        Behavior = "BEHAVIOR",
        /// Between subjects: sends and receives match, message exchanges are used, the model has a start subject.
        Interaction = "INTERACTION",
    }
}

named_enum! {
    /// How serious a finding is; ordered from [`Severity::Info`] to [`Severity::Error`].
    Severity {
        /// The model is unusual, but may well be intended.
        Info = "INFO",
        /// Probably a modelling mistake, or the model is incomplete.
        Warning = "WARNING",
        /// The model breaks a rule of PASS or ALPS.
        Error = "ERROR",
    }
}

/// One finding of validation. Created by the library.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ValidationIssue {
    severity: Severity,
    rule: String,
    check: Check,
    element_iri: String,
    message: String,
}

impl ValidationIssue {
    pub(crate) fn new(severity: Severity, rule: &str, check: Check, element_iri: &str, message: String) -> Self {
        ValidationIssue { severity, rule: rule.to_string(), check, element_iri: element_iri.to_string(), message }
    }

    /// How serious the finding is.
    pub fn severity(&self) -> Severity {
        self.severity
    }

    /// The rule that found it, such as `transition-source`; stable, so it can be used to disable a rule.
    pub fn rule(&self) -> &str {
        &self.rule
    }

    /// The group of checks the rule belongs to.
    pub fn check(&self) -> Check {
        self.check
    }

    /// The IRI of the element the finding is about.
    pub fn element_iri(&self) -> &str {
        &self.element_iri
    }

    /// What was found, starting with the element (e.g. `State 'A': ...`).
    pub fn message(&self) -> &str {
        &self.message
    }

    /// The element the finding is about, as a view of `document`; `None` if it has none there.
    pub fn element(&self, document: &PassDocument) -> Option<PassElement> {
        document.element(&self.element_iri)
    }
}

/// `SEVERITY [rule] message (element IRI)`.
impl fmt::Display for ValidationIssue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} [{}] {} ({})", self.severity, self.rule, self.message, self.element_iri)
    }
}

#[derive(Debug)]
struct ReportData {
    issues: Vec<ValidationIssue>,
    errors: Vec<ValidationIssue>,
    warnings: Vec<ValidationIssue>,
}

/// All findings of a validation, ordered by severity (errors first), rule and element. Immutable, and a cheap handle:
/// clones share the findings.
#[derive(Debug, Clone)]
pub struct ValidationReport {
    data: Arc<ReportData>,
}

impl ValidationReport {
    pub(crate) fn new(issues: Vec<ValidationIssue>) -> Self {
        let of = |s: Severity| issues.iter().filter(|i| i.severity == s).cloned().collect::<Vec<_>>();
        let (errors, warnings) = (of(Severity::Error), of(Severity::Warning));
        ValidationReport { data: Arc::new(ReportData { issues, errors, warnings }) }
    }

    /// All findings.
    pub fn issues(&self) -> &[ValidationIssue] {
        &self.data.issues
    }

    /// Whether no rule reported an error. Warnings and information do not count.
    pub fn conforms(&self) -> bool {
        self.data.errors.is_empty()
    }

    /// The findings of severity [`Severity::Error`].
    pub fn errors(&self) -> &[ValidationIssue] {
        &self.data.errors
    }

    /// The findings of severity [`Severity::Warning`].
    pub fn warnings(&self) -> &[ValidationIssue] {
        &self.data.warnings
    }

    /// The findings about one element.
    pub fn about(&self, element: &PassElement) -> Vec<ValidationIssue> {
        self.data.issues.iter().filter(|i| i.element_iri == element.iri()).cloned().collect()
    }

    /// The findings of one rule.
    pub fn of_rule(&self, rule: &str) -> Vec<ValidationIssue> {
        self.data.issues.iter().filter(|i| i.rule == rule).cloned().collect()
    }

    /// How many findings each rule reported, sorted by rule.
    pub fn count_by_rule(&self) -> Vec<(String, usize)> {
        let mut counts: HashMap<&str, usize> = HashMap::new();
        for i in &self.data.issues {
            *counts.entry(&i.rule).or_default() += 1;
        }
        let mut result: Vec<(String, usize)> = counts.into_iter().map(|(r, n)| (r.to_string(), n)).collect();
        result.sort_by(|a, b| cmp_ordinal(&a.0, &b.0));
        result
    }

    /// Whether two handles are of the same report (not only equal findings): a report reused for an unchanged
    /// document is the same report.
    pub fn same_report(&self, other: &ValidationReport) -> bool {
        Arc::ptr_eq(&self.data, &other.data)
    }
}

/// Reports are equal when their findings are.
impl PartialEq for ValidationReport {
    fn eq(&self, other: &Self) -> bool {
        self.data.issues == other.data.issues
    }
}

impl Eq for ValidationReport {}

/// A summary line and one line per finding, or `No findings`.
impl fmt::Display for ValidationReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.data.issues.is_empty() {
            return f.write_str("No findings");
        }
        write!(
            f,
            "{} finding(s): {} error(s), {} warning(s)",
            self.data.issues.len(),
            self.data.errors.len(),
            self.data.warnings.len()
        )?;
        for i in &self.data.issues {
            write!(f, "\n  {i}")?;
        }
        Ok(())
    }
}

/// A function told about every report made on load or save.
pub type ReportListener = Arc<dyn Fn(&ValidationReport) + Send + Sync>;

/// Which checks [`PassDocument::validate`] runs, and whether validation also runs when a document is loaded or
/// saved. Immutable: the `with_...` methods return changed copies.
///
/// ```no_run
/// use alps_api::{Check, LoadOptions, PassDocument, ValidationOptions};
/// # fn main() -> alps_api::Result<()> {
/// // validate every loaded document and print the findings
/// let validation = ValidationOptions::defaults().with_validate_on_load(true).with_on_report(|r| println!("{r}"));
/// let doc = PassDocument::load_with("model.owl", &LoadOptions::new().validation(validation))?;
/// // refuse to save a document with errors; skip the interaction checks and one rule
/// doc.set_validation_options(
///     ValidationOptions::defaults()
///         .with_reject_save_with_errors(true)
///         .without(&[Check::Interaction])
///         .disable(&["behavior-priority"]),
/// );
/// // switch validation off entirely
/// doc.set_validation_options(ValidationOptions::off());
/// # Ok(())
/// # }
/// ```
#[derive(Clone)]
pub struct ValidationOptions {
    checks: BTreeSet<Check>,
    disabled_rules: HashSet<String>,
    minimum_severity: Severity,
    validate_on_load: bool,
    validate_on_save: bool,
    reject_save_with_errors: bool,
    on_report: Option<ReportListener>,
}

impl ValidationOptions {
    /// All checks, all severities, run only when [`PassDocument::validate`] is called.
    pub fn defaults() -> Self {
        ValidationOptions {
            checks: Check::ALL.iter().copied().collect(),
            disabled_rules: HashSet::new(),
            minimum_severity: Severity::Info,
            validate_on_load: false,
            validate_on_save: false,
            reject_save_with_errors: false,
            on_report: None,
        }
    }

    /// No checks: [`PassDocument::validate`] reports nothing, and nothing runs on load or save.
    pub fn off() -> Self {
        Self::defaults().with_checks(&[])
    }

    /// The groups of checks that run (in the order of [`Check`]); empty switches validation off.
    pub fn checks(&self) -> Vec<Check> {
        self.checks.iter().copied().collect()
    }

    /// The rules not run (by [`ValidationIssue::rule`]), sorted.
    pub fn disabled_rules(&self) -> Vec<String> {
        let mut v: Vec<String> = self.disabled_rules.iter().cloned().collect();
        v.sort_by(|a, b| cmp_ordinal(a, b));
        v
    }

    /// Findings below this severity are left out. Default [`Severity::Info`].
    pub fn minimum_severity(&self) -> Severity {
        self.minimum_severity
    }

    /// Whether a document is validated right after loading (the report goes to [`on_report`](Self::on_report)).
    pub fn validate_on_load(&self) -> bool {
        self.validate_on_load
    }

    /// Whether a document is validated before saving (the report goes to [`on_report`](Self::on_report)).
    pub fn validate_on_save(&self) -> bool {
        self.validate_on_save || self.reject_save_with_errors
    }

    /// Whether saving is refused (with [`Error::ValidationFailed`]) if validation before saving finds errors;
    /// implies [`validate_on_save`](Self::validate_on_save).
    pub fn reject_save_with_errors(&self) -> bool {
        self.reject_save_with_errors
    }

    /// Told about every report produced on load or save; `None` if no one is.
    pub fn on_report(&self) -> Option<&ReportListener> {
        self.on_report.as_ref()
    }

    /// Whether any check runs.
    pub fn enabled(&self) -> bool {
        !self.checks.is_empty()
    }

    /// Whether a group of checks runs.
    pub fn runs(&self, check: Check) -> bool {
        self.checks.contains(&check)
    }

    /// Whether a rule is disabled.
    pub fn is_disabled(&self, rule: &str) -> bool {
        self.disabled_rules.contains(rule)
    }

    /// These options, running only the given groups of checks.
    pub fn only(&self, groups: &[Check]) -> Self {
        self.with_checks(groups)
    }

    /// These options, without the given groups of checks.
    pub fn without(&self, groups: &[Check]) -> Self {
        let rest: Vec<Check> = self.checks.iter().copied().filter(|c| !groups.contains(c)).collect();
        self.with_checks(&rest)
    }

    /// These options, not running the given rules (in addition to those disabled already).
    pub fn disable(&self, rules: &[&str]) -> Self {
        let mut o = self.clone();
        o.disabled_rules.extend(rules.iter().map(|r| r.to_string()));
        o
    }

    /// These options with other groups of checks.
    pub fn with_checks(&self, groups: &[Check]) -> Self {
        let mut o = self.clone();
        o.checks = groups.iter().copied().collect();
        o
    }

    /// These options with another minimum severity.
    pub fn with_minimum_severity(&self, severity: Severity) -> Self {
        let mut o = self.clone();
        o.minimum_severity = severity;
        o
    }

    /// These options, validating (or not) when a document is loaded.
    pub fn with_validate_on_load(&self, value: bool) -> Self {
        let mut o = self.clone();
        o.validate_on_load = value;
        o
    }

    /// These options, validating (or not) before a document is saved.
    pub fn with_validate_on_save(&self, value: bool) -> Self {
        let mut o = self.clone();
        o.validate_on_save = value;
        o
    }

    /// These options, refusing (or not) to save a document with errors; `true` implies validating on save.
    pub fn with_reject_save_with_errors(&self, value: bool) -> Self {
        let mut o = self.clone();
        // as the reference: rejecting sets validating on save, which stays when rejecting is switched off again
        o.validate_on_save = o.validate_on_save || o.reject_save_with_errors;
        o.reject_save_with_errors = value;
        o
    }

    /// These options with another receiver of the reports made on load and save.
    pub fn with_on_report(&self, on_report: impl Fn(&ValidationReport) + Send + Sync + 'static) -> Self {
        let mut o = self.clone();
        o.on_report = Some(Arc::new(on_report));
        o
    }

    /// These options without a receiver of the reports made on load and save.
    pub fn without_on_report(&self) -> Self {
        let mut o = self.clone();
        o.on_report = None;
        o
    }

    /// Whether two options make validation report the same: the same checks, disabled rules and minimum severity.
    pub(crate) fn same_checks(&self, other: &ValidationOptions) -> bool {
        self.checks == other.checks
            && self.disabled_rules == other.disabled_rules
            && self.minimum_severity == other.minimum_severity
    }
}

impl Default for ValidationOptions {
    /// [`ValidationOptions::defaults`].
    fn default() -> Self {
        Self::defaults()
    }
}

/// Options are equal when all their settings are and they tell the same receiver (the same `Arc`) about reports.
impl PartialEq for ValidationOptions {
    fn eq(&self, other: &Self) -> bool {
        self.same_checks(other)
            && self.validate_on_load == other.validate_on_load
            && self.validate_on_save() == other.validate_on_save()
            && self.reject_save_with_errors == other.reject_save_with_errors
            && match (&self.on_report, &other.on_report) {
                (None, None) => true,
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                _ => false,
            }
    }
}

/// A description of the settings, e.g. `ValidationOptions(checks=[STRUCTURE,BEHAVIOR], disabled=[], minimum=INFO,
/// onLoad=false, onSave=false, rejectSaveWithErrors=false)`.
impl fmt::Display for ValidationOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let checks: Vec<&str> = self.checks.iter().map(|c| c.constant_name()).collect();
        write!(
            f,
            "ValidationOptions(checks=[{}], disabled=[{}], minimum={}, onLoad={}, onSave={}, rejectSaveWithErrors={})",
            checks.join(","),
            self.disabled_rules().join(","),
            self.minimum_severity,
            self.validate_on_load,
            self.validate_on_save(),
            self.reject_save_with_errors
        )
    }
}

/// The same as [`Display`](fmt::Display).
impl fmt::Debug for ValidationOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}
