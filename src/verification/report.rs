//! The report of a verification, as text and as JSON.

use std::fmt;

use super::finding::{Finding, FindingElement, Mode, Severity};

/// The overall result of a verification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VerificationResult {
    /// The model keeps every rule of the specification.
    Valid,
    /// The model breaks a rule of the specification.
    NotValid,
    /// No rule is broken as far as could be checked, but something was skipped or the specification contradicts
    /// itself.
    NotFullyChecked,
}

impl VerificationResult {
    /// The name used in reports.
    pub fn text(self) -> &'static str {
        match self {
            VerificationResult::Valid => "valid",
            VerificationResult::NotValid => "not valid",
            VerificationResult::NotFullyChecked => "not fully checked",
        }
    }
}

/// The result of a verification: of one implementing model against one specification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerificationReport {
    specification: FindingElement,
    implementation: FindingElement,
    mode: Mode,
    findings: Vec<Finding>,
}

impl VerificationReport {
    pub(super) fn new(
        specification: FindingElement,
        implementation: FindingElement,
        mode: Mode,
        mut findings: Vec<Finding>,
    ) -> Self {
        findings.sort_by_key(|f| f.severity);
        VerificationReport { specification, implementation, mode, findings }
    }

    /// The specification.
    pub fn specification(&self) -> &FindingElement {
        &self.specification
    }

    /// The implementing model.
    pub fn implementation(&self) -> &FindingElement {
        &self.implementation
    }

    /// How unknown things were treated.
    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// All findings, most serious first.
    pub fn findings(&self) -> &[Finding] {
        &self.findings
    }

    /// The findings of one severity.
    pub fn findings_of(&self, severity: Severity) -> Vec<&Finding> {
        self.findings.iter().filter(|f| f.severity == severity).collect()
    }

    /// The overall result; never `Valid` if something was skipped or the specification contradicts itself.
    pub fn result(&self) -> VerificationResult {
        let has = |severity| self.findings.iter().any(|f| f.severity == severity);
        if has(Severity::Error) {
            VerificationResult::NotValid
        } else if has(Severity::SpecificationError) || has(Severity::NotChecked) {
            VerificationResult::NotFullyChecked
        } else {
            VerificationResult::Valid
        }
    }

    /// The report as JSON.
    pub fn to_json(&self) -> String {
        let mut out = format!(
            "{{\n  \"specification\": {},\n  \"implementation\": {},\n  \"mode\": {},\n  \"result\": {},\n  \"findings\": [",
            json_element(&self.specification),
            json_element(&self.implementation),
            json(self.mode.text()),
            json(self.result().text())
        );
        for (i, f) in self.findings.iter().enumerate() {
            let element = |e: &Option<FindingElement>| e.as_ref().map_or("null".to_string(), json_element);
            out.push_str(if i == 0 { "\n" } else { ",\n" });
            out.push_str(&format!(
                "    {{\"rule\": {}, \"severity\": {}, \"inSpecification\": {}, \"inImplementation\": {}, \
                 \"message\": {}, \"path\": [{}]}}",
                json(f.rule),
                json(f.severity.text()),
                element(&f.in_specification),
                element(&f.in_implementation),
                json(&f.message),
                f.path.iter().map(|s| json(s)).collect::<Vec<_>>().join(", ")
            ));
        }
        out.push_str(if self.findings.is_empty() { "]\n}\n" } else { "\n  ]\n}\n" });
        out
    }
}

/// The report as text: the result, then one line for each finding.
impl fmt::Display for VerificationReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "\"{}\" implements \"{}\": {} ({})",
            self.implementation.name(),
            self.specification.name(),
            self.result().text(),
            self.mode.text()
        )?;
        for finding in &self.findings {
            writeln!(f, "  {finding}")?;
        }
        Ok(())
    }
}

fn json_element(e: &FindingElement) -> String {
    format!("{{\"name\": {}, \"iri\": {}}}", json(e.name()), json(e.iri()))
}

fn json(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            c if c < ' ' => out.push_str(&format!("\\u{:04x}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
