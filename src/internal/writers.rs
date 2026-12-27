//! Writing the four RDF formats. The writers are the library's own, so that IRIs and literals are written exactly as
//! the document holds them, and the output is the same on every run (subjects sorted by IRI).

use std::collections::{HashMap, HashSet};
use std::fmt::Write;

use crate::graph::PassGraph;
use crate::internal::inference::RDF_TYPE;
use crate::internal::text::{cmp_ordinal, jena_split, json_quote};
use crate::issues::RdfFormat;
use crate::term::{RdfTerm, RdfTriple, TermKind, XSD_STRING};

const RDF_NS: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";

/// Writes a graph in a format. Fails (with the reason) where the reference fails: RDF/XML with a property whose IRI
/// cannot be written as a namespace and an XML name.
pub(crate) fn write(graph: &PassGraph, format: RdfFormat, prefixes: &[(String, String)]) -> Result<String, String> {
    let triples = sorted(graph.triples());
    let mut blanks = BlankLabels::default();
    Ok(match format {
        RdfFormat::NTriples => n_triples(&triples, &mut blanks),
        RdfFormat::Turtle => turtle(&triples, prefixes, &mut blanks),
        RdfFormat::JsonLd => json_ld(&triples, &mut blanks),
        RdfFormat::RdfXml => rdf_xml(&triples, prefixes, &mut blanks)?,
        RdfFormat::CanonicalTurtle => unreachable!("canonical Turtle is written by internal::canonical"),
    })
}

/// A term in N-Triples syntax.
pub(crate) fn term(t: &RdfTerm) -> String {
    term_with(t, None)
}

fn term_with(t: &RdfTerm, blanks: Option<&mut BlankLabels>) -> String {
    match t.kind() {
        TermKind::Iri => format!("<{}>", escape_iri(t.value())),
        TermKind::BlankNode => match blanks {
            Some(b) => format!("_:{}", b.label(t)),
            None => format!("_:{}", t.value()),
        },
        TermKind::Literal => literal(t, |d| format!("<{d}>")),
    }
}

fn literal(t: &RdfTerm, datatype: impl Fn(&str) -> String) -> String {
    let s = format!("\"{}\"", escape_string(t.value()));
    if !t.language().is_empty() {
        format!("{s}@{}", t.language())
    } else if t.datatype() == XSD_STRING {
        s
    } else {
        format!("{s}^^{}", datatype(t.datatype()))
    }
}

/// An IRI between `<` and `>` in N-Triples and Turtle, escaped as the reference (Jena) escapes it: `\\uXXXX` for the
/// characters below 20 (decimal, as Jena does), space, `"<>\\^`{|}` and DEL; everything else as it is.
fn escape_iri(iri: &str) -> String {
    let mut out = String::with_capacity(iri.len());
    for c in iri.chars() {
        if (c as u32) < 20 || matches!(c, ' ' | '"' | '<' | '>' | '\\' | '^' | '`' | '{' | '|' | '}' | '\u{7F}') {
            let _ = write!(out, "\\u{:04X}", c as u32);
        } else {
            out.push(c);
        }
    }
    out
}

/// A string in N-Triples and Turtle, escaped as the reference (Jena) escapes it: `\"`, `\\`, `\n`, `\r`, `\t`, `\f`
/// and `\uFFFD`; every other character (also other control characters) as it is.
fn escape_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{C}' => out.push_str("\\f"),
            '\u{FFFD}' => out.push_str("\\uFFFD"),
            c => out.push(c),
        }
    }
    out
}

#[derive(Default)]
struct BlankLabels {
    labels: HashMap<String, String>,
}

impl BlankLabels {
    fn label(&mut self, blank: &RdfTerm) -> String {
        let n = self.labels.len();
        self.labels.entry(blank.value().to_string()).or_insert_with(|| format!("b{n}")).clone()
    }
}

fn key(t: &RdfTerm) -> String {
    if t.is_blank_node() { format!("_:{}", t.value()) } else { t.value().to_string() }
}

fn sorted(mut triples: Vec<RdfTriple>) -> Vec<RdfTriple> {
    triples.sort_by(|a, b| {
        cmp_ordinal(&key(&a.subject), &key(&b.subject))
            .then_with(|| cmp_ordinal(a.predicate.value(), b.predicate.value()))
            .then_with(|| cmp_ordinal(&key(&a.object), &key(&b.object)))
            .then_with(|| cmp_ordinal(a.object.datatype(), b.object.datatype()))
            .then_with(|| cmp_ordinal(a.object.language(), b.object.language()))
    });
    triples
}

/// Consecutive statements with the same subject (the statements are sorted, so each subject's are together).
fn by_subject(triples: &[RdfTriple]) -> Vec<&[RdfTriple]> {
    triples.chunk_by(|a, b| a.subject == b.subject).collect()
}

// ---------------------------------------------------------------- N-Triples

fn n_triples(triples: &[RdfTriple], blanks: &mut BlankLabels) -> String {
    let mut out = String::new();
    for t in triples {
        let s = term_with(&t.subject, Some(blanks));
        let p = term_with(&t.predicate, Some(blanks));
        let o = term_with(&t.object, Some(blanks));
        let _ = writeln!(out, "{s} {p} {o} .");
    }
    out
}

// ---------------------------------------------------------------- Turtle

fn is_turtle_local(s: &str) -> bool {
    let mut chars = s.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn turtle(triples: &[RdfTriple], prefixes: &[(String, String)], blanks: &mut BlankLabels) -> String {
    let mut out = String::new();
    for (p, ns) in prefixes {
        let _ = writeln!(out, "@prefix {p}: <{ns}> .");
    }
    let iri_name = |iri: &str| {
        for (p, ns) in prefixes {
            if iri.len() > ns.len() && iri.starts_with(ns.as_str()) && is_turtle_local(&iri[ns.len()..]) {
                return format!("{p}:{}", &iri[ns.len()..]);
            }
        }
        format!("<{}>", escape_iri(iri))
    };
    let name = |t: &RdfTerm, blanks: &mut BlankLabels| match t.kind() {
        TermKind::BlankNode => format!("_:{}", blanks.label(t)),
        TermKind::Iri => iri_name(t.value()),
        TermKind::Literal => literal(t, |d| iri_name(d)),
    };
    let mut subject: Option<&RdfTerm> = None;
    for t in triples {
        if subject != Some(&t.subject) {
            if subject.is_some() {
                out.push_str(" .\n");
            }
            let s = name(&t.subject, blanks);
            let _ = writeln!(out, "\n{s}");
            subject = Some(&t.subject);
        } else {
            out.push_str(" ;\n");
        }
        let predicate = if t.predicate.value() == RDF_TYPE { "a".to_string() } else { name(&t.predicate, blanks) };
        let o = name(&t.object, blanks);
        let _ = write!(out, "    {predicate} {o}");
    }
    if subject.is_some() {
        out.push_str(" .\n");
    }
    out
}

// ---------------------------------------------------------------- JSON-LD

/// Expanded JSON-LD, one node object per subject, as jsonld's fromRDF writes it.
fn json_ld(triples: &[RdfTriple], blanks: &mut BlankLabels) -> String {
    let mut id = |t: &RdfTerm| if t.is_blank_node() { format!("_:{}", blanks.label(t)) } else { t.value().to_string() };
    let mut out = String::from("[");
    let mut first = true;
    for group in by_subject(triples) {
        out.push_str(if first { "\n" } else { ",\n" });
        first = false;
        let _ = write!(out, "  {{\n    \"@id\": {}", json_quote(&id(&group[0].subject)));
        let is_type = |t: &RdfTriple| t.predicate.value() == RDF_TYPE && !t.object.is_literal();
        let types: Vec<&RdfTriple> = group.iter().filter(|t| is_type(t)).collect();
        if !types.is_empty() {
            out.push_str(",\n    \"@type\": [");
            let items: Vec<String> = types.iter().map(|t| format!("\n      {}", json_quote(&id(&t.object)))).collect();
            out.push_str(&items.join(","));
            out.push_str("\n    ]");
        }
        let rest: Vec<&RdfTriple> = group.iter().filter(|t| !is_type(t)).collect();
        for by_predicate in rest.chunk_by(|a, b| a.predicate == b.predicate) {
            let _ = write!(out, ",\n    {}: [", json_quote(by_predicate[0].predicate.value()));
            let mut first_value = true;
            for t in by_predicate {
                out.push_str(if first_value { "\n      {\n" } else { ",\n      {\n" });
                first_value = false;
                let o = &t.object;
                if !o.is_literal() {
                    let _ = write!(out, "        \"@id\": {}", json_quote(&id(o)));
                } else {
                    let _ = write!(out, "        \"@value\": {}", json_quote(o.value()));
                    if !o.language().is_empty() {
                        let _ = write!(out, ",\n        \"@language\": {}", json_quote(o.language()));
                    } else if o.datatype() != XSD_STRING {
                        let _ = write!(out, ",\n        \"@type\": {}", json_quote(o.datatype()));
                    }
                }
                out.push_str("\n      }");
            }
            out.push_str("\n    ]");
        }
        out.push_str("\n  }");
    }
    out.push_str(if first { "]\n" } else { "\n]\n" });
    out
}

// ---------------------------------------------------------------- RDF/XML

/// Why a property IRI cannot be an RDF/XML element name, as the reference (Jena's RDF/XML writer) finds it: the
/// namespace (split as Jena splits IRIs) must be an IRI Jena accepts, and the local name must not be empty.
fn unwritable_property(iri: &str) -> Option<String> {
    let cut = jena_split(iri);
    let namespace = &iri[..cut];
    if !is_rdf_iri(namespace) {
        return Some(format!("Not an RDF IRI: <{namespace}>"));
    }
    (cut == iri.len()).then(|| iri.to_string())
}

/// Why the reference refuses an IRI in RDF/XML (see [`is_rdf_iri`]).
fn unwritable_iri(iri: &str) -> String {
    match iri.chars().find(|&c| is_never_in_iri(c)) {
        Some(c) => format!("<{iri}> : Bad character in IRI: '{c}' (U+{:04X})", c as u32),
        None => format!("Not an RDF IRI: <{iri}>"),
    }
}

/// Characters an IRI can never hold.
fn is_never_in_iri(c: char) -> bool {
    c <= ' ' || c == '\u{7F}' || "<>\"{}|\\^`".contains(c)
}

/// Whether Jena accepts an IRI in RDF/XML (of a subject or object, or the namespace of a property), for the checks
/// that matter there (Jena checks more): a scheme, no characters that are never allowed and no incomplete %-escapes; `http(s):` with an authority; `urn:`
/// (in lower case) with a namespace identifier of RFC 8141 (2 to 32 letters, digits or '-', not at the ends, not
/// starting with `x-`) and a ':' after it.
fn is_rdf_iri(iri: &str) -> bool {
    let Some(colon) = iri.find(':') else { return false };
    let scheme = &iri[..colon];
    let rest = &iri[colon + 1..];
    let scheme_ok = scheme.bytes().next().is_some_and(|b| b.is_ascii_alphabetic())
        && scheme.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'));
    if !scheme_ok || iri.chars().any(is_never_in_iri) {
        return false;
    }
    let b = iri.as_bytes();
    for (i, &c) in b.iter().enumerate() {
        if c == b'%' && !(i + 2 < b.len() && b[i + 1].is_ascii_hexdigit() && b[i + 2].is_ascii_hexdigit()) {
            return false;
        }
    }
    if scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https") {
        return rest.starts_with("//");
    }
    if scheme.eq_ignore_ascii_case("urn") {
        let Some((nid, _)) = rest.split_once(':') else { return false };
        return scheme == "urn"
            && (2..=32).contains(&nid.len())
            && nid.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && !nid.starts_with('-')
            && !nid.ends_with('-')
            && !nid.get(..2).is_some_and(|p| p.eq_ignore_ascii_case("x-"));
    }
    true
}

/// How many namespaces the root element declares; further ones are declared where they are used, because the parser
/// refuses more than 128 in scope of one element.
const MAX_ROOT_NAMESPACES: usize = 100;

/// A plain RDF/XML serialization: one rdf:Description per subject, properties as elements.
fn rdf_xml(triples: &[RdfTriple], prefixes: &[(String, String)], blanks: &mut BlankLabels) -> Result<String, String> {
    // as the reference: the IRIs of subjects and objects and the namespaces of properties are checked first, then
    // the local names of properties
    let bad_iri = |t: &RdfTerm| (t.is_iri() && !is_rdf_iri(t.value())).then(|| unwritable_iri(t.value()));
    if let Some(problem) = triples.iter().find_map(|q| bad_iri(&q.subject).or_else(|| bad_iri(&q.object))) {
        return Err(problem);
    }
    let problems: Vec<String> = triples.iter().filter_map(|q| unwritable_property(q.predicate.value())).collect();
    if let Some(p) = problems.iter().find(|p| p.starts_with("Not an RDF IRI")).or(problems.first()) {
        return Err(p.clone());
    }
    // as the reference: a character XML 1.0 does not allow, in an IRI or a literal, cannot be written
    let not_xml = |t: &RdfTerm| {
        [t.value(), t.datatype()]
            .into_iter()
            .flat_map(str::chars)
            .find(|&c| !is_xml_char(c))
            .filter(|_| !t.is_blank_node())
    };
    if let Some(c) = triples
        .iter()
        .find_map(|q| not_xml(&q.subject).or_else(|| not_xml(&q.predicate)).or_else(|| not_xml(&q.object)))
    {
        return Err(format!("cannot encode (char) U+{:04X} in context XML", c as u32));
    }
    let mut namespaces: HashMap<String, String> = HashMap::new();
    namespaces.insert(RDF_NS.to_string(), "rdf".to_string());
    let mut order = vec![RDF_NS.to_string()];
    let mut on_elements: HashSet<String> = HashSet::new();
    for (p, ns) in prefixes {
        if !p.is_empty() && !namespaces.contains_key(ns) {
            namespaces.insert(ns.clone(), p.clone());
            order.push(ns.clone());
        }
    }
    // the qualified name of a property, and the declaration of its namespace if the root element does not have it
    let mut qname = |iri: &str| -> (String, String) {
        // split as the reference splits: the local name is an XML name
        let cut = jena_split(iri);
        let (ns, local) = (&iri[..cut], &iri[cut..]);
        let prefix = match namespaces.get(ns) {
            Some(p) => p.clone(),
            None => {
                let p = format!("ns{}", namespaces.len());
                namespaces.insert(ns.to_string(), p.clone());
                if order.len() < MAX_ROOT_NAMESPACES {
                    order.push(ns.to_string());
                } else {
                    on_elements.insert(ns.to_string());
                }
                p
            }
        };
        let declaration =
            if on_elements.contains(ns) { format!(" xmlns:{prefix}=\"{}\"", esc(ns)) } else { String::new() };
        (format!("{prefix}:{local}"), declaration)
    };
    let mut body = String::new();
    for group in by_subject(triples) {
        let s = &group[0].subject;
        let about = if s.is_blank_node() {
            format!("rdf:nodeID=\"{}\"", esc(&blanks.label(s)))
        } else {
            format!("rdf:about=\"{}\"", esc(s.value()))
        };
        let _ = writeln!(body, "  <rdf:Description {about}>");
        for q in group {
            let (name, declaration) = qname(q.predicate.value());
            let o = &q.object;
            match o.kind() {
                TermKind::Iri => {
                    let _ = writeln!(body, "    <{name}{declaration} rdf:resource=\"{}\"/>", esc(o.value()));
                }
                TermKind::BlankNode => {
                    let _ = writeln!(body, "    <{name}{declaration} rdf:nodeID=\"{}\"/>", esc(&blanks.label(o)));
                }
                TermKind::Literal => {
                    let attrs = if !o.language().is_empty() {
                        format!(" xml:lang=\"{}\"", esc(o.language()))
                    } else if o.datatype() != XSD_STRING {
                        format!(" rdf:datatype=\"{}\"", esc(o.datatype()))
                    } else {
                        String::new()
                    };
                    let _ = writeln!(body, "    <{name}{declaration}{attrs}>{}</{name}>", esc(o.value()));
                }
            }
        }
        body.push_str("  </rdf:Description>\n");
    }
    let decls: Vec<String> = order.iter().map(|ns| format!("    xmlns:{}=\"{}\"", namespaces[ns], esc(ns))).collect();
    Ok(format!("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<rdf:RDF\n{}>\n{body}</rdf:RDF>\n", decls.join("\n")))
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\r', "&#13;")
}

/// A character XML 1.0 allows: tab, line feed, carriage return and everything from U+0020 except U+FFFE and U+FFFF
/// (surrogates cannot occur in a Rust string).
fn is_xml_char(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\r') || (c >= ' ' && c != '\u{FFFE}' && c != '\u{FFFF}')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_property_iris_as_the_reference() {
        // Jena's IRIs.checkEx and its RDF/XML writer, checked with Java
        for ok in [
            "http://e/p#a",
            "http://example.org/props#1value",
            "http://example.org/props#max%20count",
            "urn:isbn:limit",
            "urn:ab:c",
            "urn:a-b:x",
            "foo:bar",
            "mailto:me",
            "http://e.org/%41x",
        ] {
            assert_eq!(unwritable_property(ok), None, "{ok}");
        }
        for (bad, why) in [
            ("http://example.org/props/9", "http://example.org/props/9"),
            ("tag:x:", "tag:x:"),
            ("urn:x-props:limit-5", "Not an RDF IRI: <urn:x-props:>"),
            ("urn:x:a:limit", "Not an RDF IRI: <urn:x:a:>"),
            ("urn:a", "Not an RDF IRI: <urn:>"),
            ("URN:ab:c", "Not an RDF IRI: <URN:ab:>"),
            ("http:x", "Not an RDF IRI: <http:>"),
            ("http://e.org/a#b%2", "Not an RDF IRI: <http://e.org/a#b%2>"),
        ] {
            assert_eq!(unwritable_property(bad).as_deref(), Some(why), "{bad}");
        }
        assert_eq!(unwritable_iri("http://ex.org/a|b"), "<http://ex.org/a|b> : Bad character in IRI: '|' (U+007C)");
        assert_eq!(unwritable_iri("urn:x:a"), "Not an RDF IRI: <urn:x:a>");
        assert!(!is_rdf_iri("urn:x-props:a") && !is_rdf_iri("http:x") && is_rdf_iri("file:///C:/a%20b/x.owl"));
    }

    #[test]
    fn escapes_strings_as_the_reference() {
        assert_eq!(
            escape_string("a\"\\\n\r\t\u{C}\u{8}\u{1}\u{7F}\u{FFFD}\u{FFFE}é"),
            "a\\\"\\\\\\n\\r\\t\\f\u{8}\u{1}\u{7F}\\uFFFD\u{FFFE}é"
        );
    }

    #[test]
    fn escapes_iris_as_the_reference() {
        // Jena's N-Triples and Turtle writers, checked with Java
        assert_eq!(escape_iri("http://e/a|b{c}d e"), "http://e/a\\u007Cb\\u007Bc\\u007Dd\\u0020e");
        assert_eq!(escape_iri("a\u{13}\u{14}\u{7F}\u{80}é😀%"), "a\\u0013\u{14}\\u007F\u{80}é😀%");
        assert_eq!(escape_iri("\"<>\\^`"), "\\u0022\\u003C\\u003E\\u005C\\u005E\\u0060");
    }
}
