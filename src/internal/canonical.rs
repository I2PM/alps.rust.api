//! The canonical Turtle form of alps.conformance's FORMAT.md (`canonical.ttl`): one statement per line, sorted, with
//! fixed prefixes and blank node names computed from their content, so that every PASS library writes the same text
//! for the same statements. Made for git: a change to a model changes single lines.

use std::collections::{HashMap, HashSet};
use std::fmt::Write;

use crate::graph::PassGraph;
use crate::internal::inference::RDF_TYPE;
use crate::internal::sha256;
use crate::internal::text::cmp_ordinal;
use crate::term::{RdfTerm, RdfTriple, TermKind, XSD_STRING};

const PREFIXES: [(&str, &str); 6] = [
    ("alps", "http://www.imi.kit.edu/abstract-pass-ont#"),
    ("owl", "http://www.w3.org/2002/07/owl#"),
    ("pass", "http://www.i2pm.net/standard-pass-ont#"),
    ("rdf", "http://www.w3.org/1999/02/22-rdf-syntax-ns#"),
    ("rdfs", "http://www.w3.org/2000/01/rdf-schema#"),
    ("xsd", "http://www.w3.org/2001/XMLSchema#"),
];

const SEVERAL: &str = "Cannot write canonical Turtle: a blank node is the object of several statements";
const CYCLE: &str = "Cannot write canonical Turtle: blank nodes that can reach themselves";

/// The canonical Turtle text of `graph`. `process_model_iris` decide the default prefix `:`. Fails (with the reason)
/// if the blank nodes do not form trees (one is the object of several statements, or can reach itself), or a language
/// tag cannot be written in Turtle.
pub(crate) fn write(graph: &PassGraph, process_model_iris: &[String]) -> Result<String, String> {
    let triples = graph.triples();
    let names = names_checked(&triples)?;

    // prefix name -> namespace, in the order written
    let mut prefixes: Vec<(&str, &str)> = Vec::with_capacity(7);
    if let Some(ns) = shared_namespace(process_model_iris) {
        prefixes.push(("", ns));
    }
    prefixes.extend(PREFIXES);

    struct Line {
        key: String,
        subject: String,
        text: String,
    }
    let mut lines: Vec<Line> = triples
        .iter()
        .map(|t| {
            let subject = term(&t.subject, &names);
            let key = format!("{subject} {} {} .", iri(t.predicate.value()), term(&t.object, &names));
            let predicate = if t.predicate.value() == RDF_TYPE {
                "a".to_string()
            } else {
                short_iri(t.predicate.value(), &prefixes)
            };
            let text = format!(
                "{} {predicate} {} .",
                short_term(&t.subject, &names, &prefixes),
                short_term(&t.object, &names, &prefixes)
            );
            Line { key, subject, text }
        })
        .collect();
    lines.sort_by(|a, b| cmp_ordinal(&a.key, &b.key));

    let mut out = String::new();
    for (name, ns) in &prefixes {
        let _ = writeln!(out, "@prefix {name}: {} .", iri(ns));
    }
    let mut previous: Option<&str> = None;
    for l in &lines {
        if previous != Some(l.subject.as_str()) {
            out.push('\n');
        }
        out.push_str(&l.text);
        out.push('\n');
        previous = Some(&l.subject);
    }
    Ok(out)
}

/// A statement as its three canonical terms (full IRIs, canonical blank node names), as in the sort key.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Terms {
    pub subject: String,
    pub predicate: String,
    pub object: String,
}

impl Terms {
    /// The sort key: the N-Triples line.
    pub(crate) fn line(&self) -> String {
        format!("{} {} {} .", self.subject, self.predicate, self.object)
    }
}

/// The statements of `graph` as canonical terms, with the same refusals as [`write`].
pub(crate) fn terms(graph: &PassGraph) -> Result<Vec<Terms>, String> {
    let triples = graph.triples();
    let names = names_checked(&triples)?;
    Ok(triples
        .iter()
        .map(|t| Terms {
            subject: term(&t.subject, &names),
            predicate: iri(t.predicate.value()),
            object: term(&t.object, &names),
        })
        .collect())
}

/// The full term of an IRI, as in the sort key.
pub(crate) fn iri_term(value: &str) -> String {
    iri(value)
}

/// The blank node names, after the checks of the canonical form: blank nodes that form trees, language tags that
/// Turtle can write.
fn names_checked(triples: &[RdfTriple]) -> Result<HashMap<RdfTerm, String>, String> {
    let names = blank_node_names(triples)?;
    if let Some(tag) = triples.iter().map(|t| t.object.language()).find(|l| !l.is_empty() && !is_turtle_language(l)) {
        return Err(format!("Cannot write canonical Turtle: the language tag \"{tag}\" cannot be written in Turtle"));
    }
    Ok(names)
}

// ---------------------------------------------------------------- blank nodes

fn blank_node_names(triples: &[RdfTriple]) -> Result<HashMap<RdfTerm, String>, String> {
    let mut outgoing: HashMap<&RdfTerm, Vec<&RdfTriple>> = HashMap::new();
    let mut incoming: HashMap<&RdfTerm, &RdfTriple> = HashMap::new();
    let mut blank: Vec<&RdfTerm> = Vec::new();
    let mut seen: HashSet<&RdfTerm> = HashSet::new();
    for t in triples {
        if t.subject.is_blank_node() {
            if seen.insert(&t.subject) {
                blank.push(&t.subject);
            }
            outgoing.entry(&t.subject).or_default().push(t);
        }
        if t.object.is_blank_node() {
            if seen.insert(&t.object) {
                blank.push(&t.object);
            }
            if incoming.insert(&t.object, t).is_some() {
                return Err(SEVERAL.to_string());
            }
        }
    }
    if blank.is_empty() {
        return Ok(HashMap::new());
    }

    let content = contents(&blank, &outgoing)?;

    let mut names: HashMap<RdfTerm, String> = HashMap::new();
    // First the blank nodes that hang on nothing or on an IRI, then, level by level, those below named ones.
    let mut level: Vec<&RdfTerm> =
        blank.iter().copied().filter(|b| incoming.get(b).is_none_or(|s| !s.subject.is_blank_node())).collect();
    if level.is_empty() {
        return Err(CYCLE.to_string());
    }
    while !level.is_empty() {
        let mut by_key: Vec<(String, Vec<&RdfTerm>)> = Vec::new();
        let mut index: HashMap<String, usize> = HashMap::new();
        for b in &level {
            let key = match incoming.get(b) {
                None => content[b].clone(),
                Some(s) => {
                    sha256::hex(&format!("{} {} {}", term(&s.subject, &names), iri(s.predicate.value()), content[b]))
                }
            };
            match index.get(&key) {
                Some(&i) => by_key[i].1.push(b),
                None => {
                    index.insert(key.clone(), by_key.len());
                    by_key.push((key, vec![b]));
                }
            }
        }
        for (key, group) in by_key {
            for (i, b) in group.into_iter().enumerate() {
                let suffix = if i == 0 { String::new() } else { format!("_{}", i + 1) };
                names.insert(b.clone(), format!("b{}{suffix}", &key[..16]));
            }
        }
        level = level
            .iter()
            .flat_map(|b| outgoing.get(b).into_iter().flatten())
            .filter(|s| s.object.is_blank_node())
            .map(|s| &s.object)
            .collect();
    }
    if names.len() != blank.len() {
        return Err(CYCLE.to_string());
    }
    Ok(names)
}

/// The content `C(b)` of every blank node, computed from the leaves up (without recursion: lists can be long).
fn contents<'a>(
    blank: &[&'a RdfTerm],
    outgoing: &HashMap<&'a RdfTerm, Vec<&'a RdfTriple>>,
) -> Result<HashMap<&'a RdfTerm, String>, String> {
    let mut content: HashMap<&RdfTerm, String> = HashMap::new();
    let mut on_path: HashSet<&RdfTerm> = HashSet::new();
    for &start in blank {
        let mut stack: Vec<(&RdfTerm, bool)> = vec![(start, false)];
        while let Some((b, children_done)) = stack.pop() {
            if children_done {
                let mut lines: Vec<String> = outgoing
                    .get(b)
                    .into_iter()
                    .flatten()
                    .map(|s| {
                        let object = if s.object.is_blank_node() {
                            format!("_:{}", content[&s.object])
                        } else {
                            term(&s.object, &HashMap::new())
                        };
                        format!("{} {object}\n", iri(s.predicate.value()))
                    })
                    .collect();
                lines.sort_by(|x, y| cmp_ordinal(x, y));
                content.insert(b, sha256::hex(&lines.concat()));
                on_path.remove(b);
                continue;
            }
            if content.contains_key(b) {
                continue;
            }
            if !on_path.insert(b) {
                return Err(CYCLE.to_string());
            }
            stack.push((b, true));
            for s in outgoing.get(b).into_iter().flatten() {
                if s.object.is_blank_node() && !content.contains_key(&s.object) {
                    stack.push((&s.object, false));
                }
            }
        }
    }
    Ok(content)
}

// ---------------------------------------------------------------- terms

/// The full form of a term, as in the sort key.
fn term(t: &RdfTerm, names: &HashMap<RdfTerm, String>) -> String {
    match t.kind() {
        TermKind::BlankNode => format!("_:{}", names.get(t).map_or("", String::as_str)),
        TermKind::Iri => iri(t.value()),
        TermKind::Literal => literal(t, None),
    }
}

fn short_term(t: &RdfTerm, names: &HashMap<RdfTerm, String>, prefixes: &[(&str, &str)]) -> String {
    match t.kind() {
        TermKind::BlankNode => term(t, names),
        TermKind::Iri => short_iri(t.value(), prefixes),
        TermKind::Literal => literal(t, Some(prefixes)),
    }
}

/// `prefix:local` with the longest matching namespace (of equally long ones the first), else the full IRI.
fn short_iri(value: &str, prefixes: &[(&str, &str)]) -> String {
    let mut best: Option<(&str, &str)> = None;
    for &(name, ns) in prefixes {
        if let Some(local) = value.strip_prefix(ns)
            && best.is_none_or(|(_, b)| ns.len() > b.len())
            && is_local_name(local)
        {
            best = Some((name, ns));
        }
    }
    match best {
        Some((name, ns)) => format!("{name}:{}", &value[ns.len()..]),
        None => iri(value),
    }
}

/// A language tag Turtle can write (its LANGTAG production): `[a-zA-Z]+(-[a-zA-Z0-9]+)*`.
fn is_turtle_language(tag: &str) -> bool {
    let mut parts = tag.split('-');
    parts.next().is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_alphabetic()))
        && parts.all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_alphanumeric()))
}

/// `[A-Za-z_][A-Za-z0-9_-]*`
fn is_local_name(s: &str) -> bool {
    let mut chars = s.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn iri(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('<');
    for c in value.chars() {
        if c <= ' ' || matches!(c, '<' | '>' | '"' | '{' | '}' | '|' | '^' | '`' | '\\') {
            let _ = write!(out, "\\u{:04X}", c as u32);
        } else {
            out.push(c);
        }
    }
    out.push('>');
    out
}

fn literal(t: &RdfTerm, prefixes: Option<&[(&str, &str)]>) -> String {
    let mut out = String::with_capacity(t.value().len() + 2);
    out.push('"');
    for c in t.value().chars() {
        match c {
            '\u{8}' => out.push_str("\\b"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\u{C}' => out.push_str("\\f"),
            '\r' => out.push_str("\\r"),
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if c < ' ' || c == '\u{7F}' => {
                let _ = write!(out, "\\u{:04X}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    if !t.language().is_empty() {
        out.push('@');
        out.push_str(t.language());
    } else if !t.datatype().is_empty() && t.datatype() != XSD_STRING {
        out.push_str("^^");
        out.push_str(&match prefixes {
            Some(p) => short_iri(t.datatype(), p),
            None => iri(t.datatype()),
        });
    }
    out
}

/// The namespace all process models share: an IRI up to and including its last `#`, else its last `/`.
fn shared_namespace(process_model_iris: &[String]) -> Option<&str> {
    let mut shared: Option<&str> = None;
    for model in process_model_iris {
        let cut = model.rfind('#').or_else(|| model.rfind('/'))?;
        let ns = &model[..=cut];
        if shared.is_some_and(|s| s != ns) {
            return None;
        }
        shared = Some(ns);
    }
    shared
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_terms_as_the_format_says() {
        assert_eq!(iri("http://x/a b<\u{1}>\u{7F}"), "<http://x/a\\u0020b\\u003C\\u0001\\u003E\u{7F}>");
        let text = RdfTerm::string("\u{8}\t\n\u{C}\r\"\\\u{1}\u{1F}\u{7F}\u{A0}\u{1F600}");
        assert_eq!(literal(&text, None), "\"\\b\\t\\n\\f\\r\\\"\\\\\\u0001\\u001F\\u007F\u{A0}\u{1F600}\"");
    }

    #[test]
    fn language_tags_turtle_can_write() {
        for tag in ["en", "en-US", "de-DE-1996", "x-a1"] {
            assert!(is_turtle_language(tag), "{tag}");
        }
        for tag in ["en_US", "en-", "-en", "1en", "en--US", "en US"] {
            assert!(!is_turtle_language(tag), "{tag}");
        }
    }

    #[test]
    fn prefixes_need_a_local_name_and_the_longest_namespace_wins() {
        let p = [("", "http://x/m#"), ("a", "http://x/"), ("b", "http://x/m#")];
        assert_eq!(short_iri("http://x/m#Name", &p), ":Name");
        assert_eq!(short_iri("http://x/m#has.dot", &p), "<http://x/m#has.dot>");
        assert_eq!(short_iri("http://x/m#", &p), "<http://x/m#>");
        assert_eq!(short_iri("http://x/Other", &p), "a:Other");
        assert_eq!(shared_namespace(&["http://x/m#A".into(), "http://x/m#B".into()]), Some("http://x/m#"));
        assert_eq!(shared_namespace(&["http://x/m#A".into(), "http://x/n/B".into()]), None);
        assert_eq!(shared_namespace(&["urn:x".into()]), None);
        assert_eq!(shared_namespace(&[]), None);
    }
}
