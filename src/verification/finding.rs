//! What a verification finds: the findings, how serious they are, and how unknown things are treated.

use std::fmt;

use super::names;
use crate::element::PassElement;

/// How to treat what neither model describes (rule M5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Mode {
    /// Unknown things stay unknown: they give a warning, or "not checked" where a rule depends on them.
    #[default]
    OpenWorld,
    /// Everything must be available: unknown things are errors.
    Strict,
}

impl Mode {
    /// The name used in reports.
    pub fn text(self) -> &'static str {
        match self {
            Mode::OpenWorld => "open world",
            Mode::Strict => "strict",
        }
    }
}

/// How serious a [`Finding`] is, most serious first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Severity {
    /// The implementing model breaks a rule of the specification.
    Error,
    /// The specification contradicts itself.
    SpecificationError,
    /// A model uses something the verifier does not support yet, or a rule depends on something unknown.
    NotChecked,
    /// Something unknown, or something probably unintended.
    Warning,
    /// Allowed, but good to know.
    Note,
}

impl Severity {
    /// The name used in reports.
    pub fn text(self) -> &'static str {
        match self {
            Severity::Error => "error",
            Severity::SpecificationError => "specification error",
            Severity::NotChecked => "not checked",
            Severity::Warning => "warning",
            Severity::Note => "note",
        }
    }

    /// The severity of a mistake in one of the models itself.
    pub(super) fn of_model(specification: bool) -> Self {
        if specification { Severity::SpecificationError } else { Severity::Error }
    }
}

/// An element of one of the models that a finding is about.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FindingElement {
    name: String,
    iri: String,
}

impl FindingElement {
    pub(super) fn of(e: &PassElement) -> Self {
        FindingElement { name: names::of(e), iri: names::iri_of(e) }
    }

    /// The name for people: the label, else the ID, else the local name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The element's IRI.
    pub fn iri(&self) -> &str {
        &self.iri
    }
}

/// One result of a verification.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Finding {
    pub(super) rule: &'static str,
    pub(super) severity: Severity,
    pub(super) in_specification: Option<FindingElement>,
    pub(super) in_implementation: Option<FindingElement>,
    pub(super) message: String,
    pub(super) path: Vec<String>,
}

impl Finding {
    /// The rule in the design document, e.g. `B5`; `-` if something is not supported.
    pub fn rule(&self) -> &str {
        self.rule
    }

    /// How serious it is.
    pub fn severity(&self) -> Severity {
        self.severity
    }

    /// The element of the specification it is about, if any.
    pub fn in_specification(&self) -> Option<&FindingElement> {
        self.in_specification.as_ref()
    }

    /// The element of the implementing model it is about, if any.
    pub fn in_implementation(&self) -> Option<&FindingElement> {
        self.in_implementation.as_ref()
    }

    /// What is wrong, in words.
    pub fn message(&self) -> &str {
        &self.message
    }

    /// An example run through the implementing behavior that shows it (state names), or empty.
    pub fn path(&self) -> &[String] {
        &self.path
    }
}

/// `error [B5] After ... Example: Start -> A -> End`.
impl fmt::Display for Finding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} [{}] {}", self.severity.text(), self.rule, self.message)?;
        if !self.path.is_empty() {
            write!(f, " Example: {}", self.path.join(" -> "))?;
        }
        Ok(())
    }
}
