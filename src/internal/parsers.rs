//! Reading the four RDF formats with the oxigraph parsers (oxttl, oxrdfxml, oxjsonld). The parsed statements are
//! copied into the library's own terms, so nothing depends on the parsers' types afterwards.

use oxjsonld::JsonLdParser;
use oxrdf::{NamedOrBlankNode, Term};
use oxrdfxml::RdfXmlParser;
use oxttl::{NTriplesParser, TurtleParser};

use std::collections::{HashMap, HashSet};

use crate::internal::iri_repair;
use crate::internal::literal_check::is_valid;
use crate::internal::text::{is_js_whitespace, line_of_offset, without_bom};
use crate::internal::{turtle_scan, xml_literal};
use crate::issues::RdfFormat;
use crate::term::{RdfTerm, RdfTriple};

/// The statements of a document, and the lines of its invalid literals as the reference's parser reports them.
pub(crate) struct Parsed {
    pub triples: Vec<RdfTriple>,
    /// For each lexical form of an invalid literal, the line the reference's parser names in its warning.
    pub literal_lines: HashMap<String, usize>,
}

/// Parses text in a format into statements. Errors are the parser's messages.
///
/// The parsers run in their lenient modes, which read IRIs as written, as the reference does (it warns about invalid
/// IRIs but keeps them). Turtle and N-Triples are scanned first for what the reference refuses and the lenient modes
/// accept (white space in IRIs, line breaks in short strings).
pub(crate) fn parse(text: &str, format: RdfFormat, base_iri: &str) -> Result<Parsed, String> {
    let mut triples = Vec::new();
    let mut literal_lines = HashMap::new();
    let mut convert = Converter::default();
    match format {
        RdfFormat::Turtle | RdfFormat::NTriples => {
            let tokens = turtle_scan::scan(text)?;
            if format == RdfFormat::Turtle {
                let parser = TurtleParser::new().lenient().with_base_iri(base_iri).map_err(|e| e.to_string())?;
                for t in parser.for_slice(text.as_bytes()) {
                    let t = t.map_err(|e| e.to_string())?;
                    triples.push(convert.triple(t.subject, t.predicate.as_str(), t.object));
                }
            } else {
                for t in NTriplesParser::new().lenient().for_slice(text.as_bytes()) {
                    let t = t.map_err(|e| e.to_string())?;
                    triples.push(convert.triple(t.subject, t.predicate.as_str(), t.object));
                }
            }
            // Turtle: the reference names the line where the (first) invalid literal starts; its N-Triples parser
            // names no line, so the line is searched in the text (literal_check)
            let invalid: HashSet<&str> = if format == RdfFormat::NTriples {
                HashSet::new()
            } else {
                triples
                    .iter()
                    .filter(|q| q.object.is_literal() && !is_valid(&q.object))
                    .map(|q| q.object.value())
                    .collect()
            };
            for token in tokens.iter().filter(|t| t.typed) {
                if invalid.contains(token.value.as_str()) {
                    literal_lines.entry(token.value.clone()).or_insert(token.line);
                }
            }
        }
        RdfFormat::RdfXml => {
            // XML literals are taken from the source (the parser drops their comments), see xml_literal
            let prepared = xml_literal::prepare(&utf8_declaration(&iri_repair::rewrite_invalid_ids(text)));
            let text = &prepared.text;
            let parser = RdfXmlParser::new().lenient().with_base_iri(base_iri).map_err(|e| e.to_string())?;
            let mut it = parser.for_slice(text.as_bytes());
            while let Some(t) = it.next() {
                let t = t.map_err(|e| e.to_string())?;
                let mut q = convert.triple(t.subject, t.predicate.as_str(), t.object);
                if q.object.is_literal() {
                    if q.object.datatype() == RDF_XML_LITERAL {
                        let value = q.object.value();
                        if let Some(c) = xml_literal::resolve(value, &prepared) {
                            q.object = RdfTerm::literal(c, Some(RDF_XML_LITERAL));
                        } else if let Some(c) = xml_literal::canonical(value) {
                            q.object = RdfTerm::literal(&c, Some(RDF_XML_LITERAL));
                        }
                    }
                    // the reference names the line where the element of the (first) invalid literal ends
                    if !is_valid(&q.object) && !literal_lines.contains_key(q.object.value()) {
                        let line = line_of_offset(text, it.buffer_position() as usize);
                        literal_lines.insert(q.object.value().to_string(), line);
                    }
                }
                triples.push(q);
            }
        }
        RdfFormat::JsonLd => {
            let parser = JsonLdParser::new().lenient().with_base_iri(base_iri).map_err(|e| e.to_string())?;
            for q in parser.for_slice(text.as_bytes()) {
                let q = q.map_err(|e| e.to_string())?;
                // the reference reads the default graph only
                if q.graph_name.is_default_graph() {
                    triples.push(convert.triple(q.subject, q.predicate.as_str(), q.object));
                }
            }
        }
    }
    Ok(Parsed { triples, literal_lines })
}

const RDF_XML_LITERAL: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#XMLLiteral";

/// The text with the encoding of its XML declaration replaced by UTF-8: the text is decoded already, and the parser
/// reads UTF-8 only.
fn utf8_declaration(text: &str) -> String {
    let Some(rest) = text.strip_prefix("<?xml") else { return text.to_string() };
    let Some(end) = rest.find("?>") else { return text.to_string() };
    let decl = &rest[..end];
    let Some(at) = decl.find("encoding") else { return text.to_string() };
    let after = &decl[at + 8..];
    let Some(q) = after.find(['"', '\'']) else { return text.to_string() };
    let quote = after.as_bytes()[q] as char;
    let Some(close) = after[q + 1..].find(quote) else { return text.to_string() };
    let value_start = 5 + at + 8 + q + 1;
    let value_end = value_start + close;
    if text[value_start..value_end].eq_ignore_ascii_case("utf-8") {
        return text.to_string();
    }
    format!("{}UTF-8{}", &text[..value_start], &text[value_end..])
}

/// Shares the terms of repeated IRIs and blank nodes.
#[derive(Default)]
struct Converter {
    cache: std::collections::HashMap<String, RdfTerm>,
}

impl Converter {
    fn iri(&mut self, iri: &str) -> RdfTerm {
        if let Some(t) = self.cache.get(iri) {
            return t.clone();
        }
        let t = RdfTerm::iri(iri);
        self.cache.insert(iri.to_string(), t.clone());
        t
    }

    fn triple(&mut self, subject: NamedOrBlankNode, predicate: &str, object: Term) -> RdfTriple {
        let s = match subject {
            NamedOrBlankNode::NamedNode(n) => self.iri(n.as_str()),
            NamedOrBlankNode::BlankNode(b) => RdfTerm::blank_node(b.as_str()),
        };
        let p = self.iri(predicate);
        let o = match object {
            Term::NamedNode(n) => self.iri(n.as_str()),
            Term::BlankNode(b) => RdfTerm::blank_node(b.as_str()),
            Term::Literal(l) => match l.language() {
                Some(language) => RdfTerm::lang_literal(l.value(), &canonical_language(language)),
                None => RdfTerm::literal(l.value(), Some(l.datatype().as_str())),
            },
            #[allow(unreachable_patterns)]
            _ => RdfTerm::blank_node("unsupported"),
        };
        RdfTriple::new(s, p, o)
    }
}

/// A language tag in the case of BCP 47 (RFC 5646, 2.1.1), as the reference (Apache Jena) writes it: the language
/// in lower case, a script in title case (`Hant`), a region in upper case (`DE`), everything after a singleton in lower
/// case. The parsers give tags in lower case.
pub(crate) fn canonical_language(tag: &str) -> String {
    let mut out = String::with_capacity(tag.len());
    let mut after_singleton = false;
    for (i, sub) in tag.split('-').enumerate() {
        if i > 0 {
            out.push('-');
        }
        let lower = sub.to_ascii_lowercase();
        if i == 0 || after_singleton {
            out.push_str(&lower);
        } else if sub.len() == 2 {
            out.push_str(&sub.to_ascii_uppercase());
        } else if sub.len() == 4 {
            let mut chars = lower.chars();
            if let Some(c) = chars.next() {
                out.push(c.to_ascii_uppercase());
                out.push_str(chars.as_str());
            }
        } else {
            out.push_str(&lower);
        }
        if sub.len() == 1 {
            after_singleton = true;
        }
    }
    out
}

/// Turtle and N-Triples by extension; otherwise the content decides ('<' RDF/XML, '\[' or '{' JSON-LD).
pub(crate) fn detect_format(text: &str, by_name: Option<RdfFormat>) -> Option<RdfFormat> {
    if matches!(by_name, Some(RdfFormat::Turtle | RdfFormat::NTriples)) {
        return by_name;
    }
    for c in without_bom(text).chars().take(4096) {
        if c == '\0' || c == '\u{FFFE}' || is_js_whitespace(c) {
            continue;
        }
        if c == '<' {
            return Some(RdfFormat::RdfXml);
        }
        if c == '[' || c == '{' {
            return Some(RdfFormat::JsonLd);
        }
        break;
    }
    by_name
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_language_tags_as_jena() {
        assert_eq!(canonical_language("de-de"), "de-DE");
        assert_eq!(canonical_language("zh-hant-tw"), "zh-Hant-TW");
        assert_eq!(canonical_language("en"), "en");
        assert_eq!(canonical_language("en-x-us"), "en-x-us");
        assert_eq!(canonical_language("sl-rozaj-biske"), "sl-rozaj-biske");
    }
}
