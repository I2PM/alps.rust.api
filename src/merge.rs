//! Three-way merge of PASS documents: two edits (`ours`, `theirs`) of a common earlier version (`base`) are combined
//! into one document, and the places where both edits collide are reported as conflicts. The rules are those of
//! alps.conformance's FORMAT.md, the same in every PASS library (`PassMerge.threeWay` in alps.java.api):
//!
//! - What either side removed is removed, what either side added is added. The documents are compared by the
//!   statements of their canonical form, so the direction in which a tool wrote a link does not matter.
//! - [`ConflictKind::Value`]: both sides changed a value that can only have one (a label in one language, a
//!   transition's target, a behavior's initial state, a duration, ...) differently. The merged document then has both
//!   values.
//! - [`ConflictKind::Deleted`]: one side deleted an element that the other side changed.
//! - [`ConflictKind::Invalid`]: the merged document has a validation error that neither side had.
//!
//! ```no_run
//! use alps_api::{merge, PassDocument, RdfFormat};
//! # fn main() -> alps_api::Result<()> {
//! let (base, ours, theirs) =
//!     (PassDocument::load("base.ttl")?, PassDocument::load("ours.ttl")?, PassDocument::load("theirs.ttl")?);
//! let result = merge::three_way(&base, &ours, &theirs)?;
//! for conflict in result.conflicts() {
//!     println!("{conflict}");
//! }
//! result.merged().save_in("model.ttl", RdfFormat::CanonicalTurtle)?;
//! # Ok(())
//! # }
//! ```

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt;
use std::sync::LazyLock;

use crate::document::PassDocument;
use crate::error::{Error, Result};
use crate::internal::canonical::{Terms, iri_term};
use crate::internal::text::{cmp_ordinal, sort_ordinal};
use crate::issues::{ParseOptions, RdfFormat};
use crate::validation::{ValidationIssue, ValidationOptions};

const PASS: &str = "http://www.i2pm.net/standard-pass-ont#";

/// The properties the validation shapes allow at most once per element, and alps:extends, as canonical terms.
static SINGLE_VALUED: LazyLock<HashSet<String>> = LazyLock::new(|| {
    [
        "hasModelComponentID",
        "hasPriorityNumber",
        "hasInitialState",
        "hasSourceState",
        "hasTargetState",
        "hasTransitionCondition",
        "hasMessageType",
        "hasSender",
        "hasReceiver",
        "containsPayloadDescription",
        "hasFunctionSpecification",
        "hasMaximumSubjectInstanceRestriction",
        "references",
        "referencesMacroBehavior",
        "requiresMessageSentFrom",
        "requiresMessageSentTo",
        "requiresPerformedMessageExchange",
        "requiresReceptionOfMessage",
        "requiresSendingOfMessage",
    ]
    .iter()
    .map(|n| iri_term(&format!("{PASS}{n}")))
    .chain([iri_term("http://www.imi.kit.edu/abstract-pass-ont#extends")])
    .collect()
});

named_enum! {
    /// The kind of a merge [`Conflict`]. Later versions may add kinds.
    #[non_exhaustive]
    ConflictKind {
        /// Both sides changed a single-valued property differently.
        Value = "VALUE",
        /// One side deleted an element the other side changed.
        Deleted = "DELETED",
        /// The merge produced a validation error neither side had.
        Invalid = "INVALID",
    }
}

/// A conflict of a merge; [`text`](Self::text) (also its `Display`) is its line in the conformance suite's
/// `conflicts.txt`, e.g. `VALUE <...#Customer> <...#hasModelComponentLabel> @en | base: "Customer"@en | ours: ...`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Conflict {
    kind: ConflictKind,
    text: String,
}

impl Conflict {
    /// The kind of conflict.
    pub fn kind(&self) -> ConflictKind {
        self.kind
    }

    /// The conflict as one line of text, the same in every PASS library.
    pub fn text(&self) -> &str {
        &self.text
    }
}

impl fmt::Display for Conflict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

/// The merged document and the conflicts, sorted by their text.
#[derive(Debug, Clone)]
pub struct MergeResult {
    merged: PassDocument,
    conflicts: Vec<Conflict>,
}

impl MergeResult {
    /// The merged document; it always exists, also with conflicts (it then holds both values).
    pub fn merged(&self) -> &PassDocument {
        &self.merged
    }

    /// The conflicts, sorted by their text (UTF-16 code units).
    pub fn conflicts(&self) -> &[Conflict] {
        &self.conflicts
    }

    /// Whether the merge needs no decision: no conflicts.
    pub fn is_clean(&self) -> bool {
        self.conflicts.is_empty()
    }
}

/// Merges `ours` and `theirs`, two edits of `base`. The documents are not changed.
///
/// Fails with [`Error::Unwritable`] if the canonical form refuses one of the documents (see
/// [`RdfFormat::CanonicalTurtle`]).
pub fn three_way(base: &PassDocument, ours: &PassDocument, theirs: &PassDocument) -> Result<MergeResult> {
    let b = base.canonical_terms()?;
    let o = ours.canonical_terms()?;
    let t = theirs.canonical_terms()?;
    let (b_lines, o_lines, t_lines) = (lines(&b), lines(&o), lines(&t));

    // (B - ((B - O) u (B - T))) u (O - B) u (T - B)
    let mut merged: BTreeSet<&str> = BTreeSet::new();
    merged.extend(b_lines.iter().filter(|l| o_lines.contains(*l) && t_lines.contains(*l)).map(String::as_str));
    merged.extend(o_lines.iter().filter(|l| !b_lines.contains(*l)).map(String::as_str));
    merged.extend(t_lines.iter().filter(|l| !b_lines.contains(*l)).map(String::as_str));
    let mut text: Vec<&str> = merged.into_iter().collect();
    sort_ordinal(&mut text);
    let text = text.join("\n") + "\n";
    // quietly: any issues are those of the merged documents, logged when these were loaded
    let options = ParseOptions::new().format(RdfFormat::NTriples).base_iri(ours.base_iri());
    let result = PassDocument::parse_quietly(text.as_bytes(), &options)
        .map_err(|e| Error::InvalidOperation(format!("The merged statements could not be read: {e}")))?;

    let mut conflicts = Vec::new();
    value_conflicts(&b, &o, &t, &mut conflicts);
    delete_conflicts(&b, &o, &t, &b_lines, &mut conflicts);
    invalid_conflicts(&result, ours, theirs, &mut conflicts);
    conflicts.sort_by(|x, y| cmp_ordinal(&x.text, &y.text));
    Ok(MergeResult { merged: result, conflicts })
}

fn lines(terms: &[Terms]) -> HashSet<String> {
    terms.iter().map(Terms::line).collect()
}

// ---------------------------------------------------------------- VALUE

fn value_conflicts(b: &[Terms], o: &[Terms], t: &[Terms], conflicts: &mut Vec<Conflict>) {
    let (vb, vo, vt) = (by_key(b), by_key(o), by_key(t));
    let keys: HashSet<&(String, String)> = vb.keys().chain(vo.keys()).chain(vt.keys()).collect();
    let empty = HashSet::new();
    for key in keys {
        let sb = vb.get(key).unwrap_or(&empty);
        let so = vo.get(key).unwrap_or(&empty);
        let st = vt.get(key).unwrap_or(&empty);
        if so == sb || st == sb || so == st {
            continue;
        }
        let (key_text, predicate) = key;
        let single = SINGLE_VALUED.contains(predicate)
            || [sb, so, st].iter().all(|values| values.iter().all(|v| v.starts_with('"')));
        if single {
            conflicts.push(Conflict {
                kind: ConflictKind::Value,
                text: format!(
                    "VALUE {key_text} | base: {} | ours: {} | theirs: {}",
                    values(sb),
                    values(so),
                    values(st)
                ),
            });
        }
    }
}

/// Objects by key: (subject, predicate and, for a literal with a language tag, " @tag"; the predicate).
fn by_key(statements: &[Terms]) -> HashMap<(String, String), HashSet<String>> {
    let mut result: HashMap<(String, String), HashSet<String>> = HashMap::new();
    for s in statements {
        let mut key = format!("{} {}", s.subject, s.predicate);
        if let Some(language) = language(&s.object) {
            key.push_str(" @");
            key.push_str(language);
        }
        result.entry((key, s.predicate.clone())).or_default().insert(s.object.clone());
    }
    result
}

/// The language tag of a literal term.
fn language(term: &str) -> Option<&str> {
    if !term.starts_with('"') {
        return None;
    }
    let close = term.rfind('"')?;
    term[close + 1..].strip_prefix('@')
}

fn values(values: &HashSet<String>) -> String {
    if values.is_empty() {
        return "-".to_string();
    }
    let mut sorted: Vec<&str> = values.iter().map(String::as_str).collect();
    sort_ordinal(&mut sorted);
    sorted.join(" ")
}

// ---------------------------------------------------------------- DELETED

fn delete_conflicts(b: &[Terms], o: &[Terms], t: &[Terms], b_lines: &HashSet<String>, conflicts: &mut Vec<Conflict>) {
    let (b_subjects, o_subjects, t_subjects) = (subjects(b), subjects(o), subjects(t));
    let (o_changed, t_changed) = (mentioned_in_added(o, b_lines), mentioned_in_added(t, b_lines));
    for s in b_subjects {
        if !s.starts_with('<') {
            continue; // blank nodes get new names when they change
        }
        if !o_subjects.contains(s) && t_changed.contains(s) {
            conflicts.push(Conflict {
                kind: ConflictKind::Deleted,
                text: format!("DELETED {s} | deleted in ours, changed in theirs"),
            });
        }
        if !t_subjects.contains(s) && o_changed.contains(s) {
            conflicts.push(Conflict {
                kind: ConflictKind::Deleted,
                text: format!("DELETED {s} | deleted in theirs, changed in ours"),
            });
        }
    }
}

fn subjects(statements: &[Terms]) -> HashSet<&str> {
    statements.iter().map(|s| s.subject.as_str()).collect()
}

fn mentioned_in_added<'a>(side: &'a [Terms], b_lines: &HashSet<String>) -> HashSet<&'a str> {
    let mut result = HashSet::new();
    for s in side.iter().filter(|s| !b_lines.contains(&s.line())) {
        result.insert(s.subject.as_str());
        result.insert(s.object.as_str());
    }
    result
}

// ---------------------------------------------------------------- INVALID

fn invalid_conflicts(merged: &PassDocument, ours: &PassDocument, theirs: &PassDocument, conflicts: &mut Vec<Conflict>) {
    let defaults = ValidationOptions::defaults();
    let known: HashSet<(String, String, String)> = [ours, theirs]
        .iter()
        .flat_map(|side| side.validate_with(&defaults).issues().iter().map(key).collect::<Vec<_>>())
        .collect();
    for i in merged.validate_with(&defaults).errors() {
        if !known.contains(&key(i)) {
            conflicts.push(Conflict {
                kind: ConflictKind::Invalid,
                text: format!(
                    "INVALID {} {} | {}",
                    i.rule(),
                    i.element_iri(),
                    i.message().replace("\r\n", " ").replace(['\n', '\r'], " ")
                ),
            });
        }
    }
}

fn key(i: &ValidationIssue) -> (String, String, String) {
    (i.rule().to_string(), i.element_iri().to_string(), i.message().to_string())
}
