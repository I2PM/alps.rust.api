//! Writing the four RDF formats. The writers are the library's own, so that IRIs and literals are written exactly as
//! the document holds them, and the output is the same on every run (subjects sorted by IRI).

use std::collections::HashMap;
use std::fmt::Write;

use crate::graph::PassGraph;
use crate::internal::inference::RDF_TYPE;
use crate::internal::text::{cmp_ordinal, json_quote};
use crate::issues::RdfFormat;
use crate::term::{RdfTerm, RdfTriple, TermKind, XSD_STRING};

const RDF_NS: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";

/// Writes a graph in a format.
pub(crate) fn write(graph: &PassGraph, format: RdfFormat, prefixes: &[(String, String)]) -> String {
    let triples = sorted(graph.triples());
    let mut blanks = BlankLabels::default();
    match format {
        RdfFormat::NTriples => n_triples(&triples, &mut blanks),
        RdfFormat::Turtle => turtle(&triples, prefixes, &mut blanks),
        RdfFormat::JsonLd => json_ld(&triples, &mut blanks),
        RdfFormat::RdfXml => rdf_xml(&triples, prefixes, &mut blanks),
    }
}

/// A term in N-Triples syntax.
pub(crate) fn term(t: &RdfTerm) -> String {
    term_with(t, None)
}

fn term_with(t: &RdfTerm, blanks: Option<&mut BlankLabels>) -> String {
    match t.kind() {
        TermKind::Iri => format!("<{}>", t.value()),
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

fn escape_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || c == '\u{7f}' => {
                let _ = write!(out, "\\u{:04X}", c as u32);
            }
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
        format!("<{iri}>")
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

/// `^[A-Za-z_][A-Za-z0-9_.-]*$`
fn is_xml_local(s: &str) -> bool {
    let mut chars = s.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

/// The leftmost match of `[A-Za-z_][A-Za-z0-9_.-]*$`, or "".
fn xml_local_tail(s: &str) -> &str {
    let valid = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-');
    let start = s.char_indices().rev().take_while(|&(_, c)| valid(c)).last().map_or(s.len(), |(i, _)| i);
    let suffix = &s[start..];
    match suffix.find(|c: char| c.is_ascii_alphabetic() || c == '_') {
        Some(i) => &suffix[i..],
        None => "",
    }
}

/// A plain RDF/XML serialization: one rdf:Description per subject, properties as elements.
fn rdf_xml(triples: &[RdfTriple], prefixes: &[(String, String)], blanks: &mut BlankLabels) -> String {
    let mut namespaces: HashMap<String, String> = HashMap::new();
    namespaces.insert(RDF_NS.to_string(), "rdf".to_string());
    let mut order = vec![RDF_NS.to_string()];
    for (p, ns) in prefixes {
        if !p.is_empty() && !namespaces.contains_key(ns) {
            namespaces.insert(ns.clone(), p.clone());
            order.push(ns.clone());
        }
    }
    let mut qname = |iri: &str| -> (String, String) {
        let cut = iri.rfind(['#', '/']).map_or(0, |i| i + 1);
        let (mut ns, mut local) = (&iri[..cut], &iri[cut..]);
        if !is_xml_local(local) {
            // the local part must be an XML name: move characters that are not into the namespace
            let tail = xml_local_tail(local);
            ns = &iri[..iri.len() - tail.len()];
            local = tail;
        }
        let prefix = match namespaces.get(ns) {
            Some(p) => p.clone(),
            None => {
                let p = format!("ns{}", namespaces.len());
                namespaces.insert(ns.to_string(), p.clone());
                order.push(ns.to_string());
                p
            }
        };
        (prefix, local.to_string())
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
            let (prefix, local) = qname(q.predicate.value());
            let name = format!("{prefix}:{local}");
            let o = &q.object;
            match o.kind() {
                TermKind::Iri => {
                    let _ = writeln!(body, "    <{name} rdf:resource=\"{}\"/>", esc(o.value()));
                }
                TermKind::BlankNode => {
                    let _ = writeln!(body, "    <{name} rdf:nodeID=\"{}\"/>", esc(&blanks.label(o)));
                }
                TermKind::Literal => {
                    let attrs = if !o.language().is_empty() {
                        format!(" xml:lang=\"{}\"", esc(o.language()))
                    } else if o.datatype() != XSD_STRING {
                        format!(" rdf:datatype=\"{}\"", esc(o.datatype()))
                    } else {
                        String::new()
                    };
                    let _ = writeln!(body, "    <{name}{attrs}>{}</{name}>", esc(o.value()));
                }
            }
        }
        body.push_str("  </rdf:Description>\n");
    }
    let decls: Vec<String> = order.iter().map(|ns| format!("    xmlns:{}=\"{}\"", namespaces[ns], esc(ns))).collect();
    format!("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<rdf:RDF\n{}>\n{body}</rdf:RDF>\n", decls.join("\n"))
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\r', "&#13;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_names_for_xml() {
        assert_eq!(xml_local_tail("123abc"), "abc");
        assert_eq!(xml_local_tail("a b"), "b");
        assert_eq!(xml_local_tail("a%20"), "");
        assert_eq!(xml_local_tail("x.1-y"), "x.1-y");
    }
}
