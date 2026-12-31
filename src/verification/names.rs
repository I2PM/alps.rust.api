//! Names of elements for people, and Java's string operations they need.

use crate::element::PassElement;
use crate::sisi::java::collapse_whitespace;

/// White space as Java's `Character.isWhitespace` (no no-break spaces, but the separators U+001C to U+001F).
fn is_java_whitespace(c: char) -> bool {
    matches!(c, '\u{1C}'..='\u{1F}')
        || (c.is_whitespace() && !matches!(c, '\u{85}' | '\u{A0}' | '\u{2007}' | '\u{202F}'))
}

/// `String.strip()`.
pub(super) fn strip(s: &str) -> &str {
    s.trim_matches(is_java_whitespace)
}

/// The label, else the ID, else the local name; on one line.
pub(super) fn of(e: &PassElement) -> String {
    let mut name = e.label();
    if strip(&name).is_empty() {
        name = e.id().unwrap_or_default();
    }
    if strip(&name).is_empty() {
        name = local(e.iri()).to_string();
    }
    collapse_whitespace(strip(&name))
}

pub(super) fn quoted(e: &PassElement) -> String {
    format!("\"{}\"", of(e))
}

/// The quoted names of several elements.
pub(super) fn all_quoted<'e, T: AsRef<PassElement> + 'e>(
    elements: impl IntoIterator<Item = &'e T>,
    separator: &str,
) -> String {
    elements.into_iter().map(|e| quoted(e.as_ref())).collect::<Vec<_>>().join(separator)
}

pub(super) fn local(iri: &str) -> &str {
    &iri[namespace(iri).len()..]
}

/// The IRI up to and including the last `#`, or else the last `/`.
pub(super) fn namespace(iri: &str) -> &str {
    let cut = iri.rfind('#').or_else(|| iri.rfind('/'));
    &iri[..cut.map_or(0, |c| c + 1)]
}

/// The IRI of an element, or the label of a blank node as Java writes it.
pub(super) fn iri_of(e: &PassElement) -> String {
    if e.node().is_blank_node() { format!("_:{}", e.iri()) } else { e.iri().to_string() }
}
