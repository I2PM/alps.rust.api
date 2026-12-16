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
            convert.written_tags = written_language_tags(text);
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
                // the reference reads the default graph only, and leaves out values with tags that are not
                // well-formed
                let ill_formed =
                    matches!(&q.object, Term::Literal(l) if l.language().is_some_and(|t| !is_well_formed_language(t)));
                if q.graph_name.is_default_graph() && !ill_formed {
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
    /// Language tags as written, by their lower case, for those the reference keeps as written.
    written_tags: HashMap<String, String>,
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
                Some(language) => match self.written_tags.get(language) {
                    Some(written) => RdfTerm::lang_literal(l.value(), written),
                    None => RdfTerm::lang_literal(l.value(), &canonical_language(language)),
                },
                None => RdfTerm::literal(l.value(), Some(l.datatype().as_str())),
            },
            #[allow(unreachable_patterns)]
            _ => RdfTerm::blank_node("unsupported"),
        };
        RdfTriple::new(s, p, o)
    }
}

/// A language tag in the case the reference (Apache Jena, `LangTagX.formatLanguageTag`) gives it: the first subtag
/// in lower case; then a script (4 letters) in title case (`Hant`), a region (2 letters) in upper case (`DE`), and
/// everything after a singleton (a later subtag of one character) in lower case. A tag with characters other than
/// letters, digits and dashes, or an empty subtag, stays as written. The parsers give tags in lower case.
pub(crate) fn canonical_language(tag: &str) -> String {
    if tag.is_empty()
        || !tag.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        || tag.split('-').any(str::is_empty)
    {
        return tag.to_string();
    }
    let mut out = String::with_capacity(tag.len());
    let mut after_singleton = false;
    for (i, sub) in tag.split('-').enumerate() {
        if i > 0 {
            out.push('-');
        }
        let lower = sub.to_ascii_lowercase();
        if i == 0 || after_singleton {
            out.push_str(&lower);
            continue;
        }
        match sub.len() {
            2 => out.push_str(&sub.to_ascii_uppercase()),
            4 => {
                let mut chars = lower.chars();
                if let Some(c) = chars.next() {
                    out.push(c.to_ascii_uppercase());
                    out.push_str(chars.as_str());
                }
            }
            1 => {
                out.push_str(&lower);
                after_singleton = true;
            }
            _ => out.push_str(&lower),
        }
    }
    out
}

/// Whether a language tag is well-formed as the reference's JSON-LD processor (Titanium) requires: an RFC 5646
/// `langtag` or a `privateuse` tag (no grandfathered tags; repeated singletons pass). JSON-LD values with other tags
/// are left out, as the reference does.
pub(crate) fn is_well_formed_language(tag: &str) -> bool {
    let subs: Vec<&str> = tag.split('-').collect();
    let alpha =
        |s: &str, min: usize, max: usize| (min..=max).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphabetic());
    let alnum = |s: &str, min: usize, max: usize| {
        (min..=max).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric())
    };
    let private_use = |rest: &[&str]| !rest.is_empty() && rest.iter().all(|s| alnum(s, 1, 8));
    if subs[0].eq_ignore_ascii_case("x") {
        return private_use(&subs[1..]);
    }
    let mut i = 1;
    // language: 2-3 letters with up to three extlangs, or 4-8 letters
    if alpha(subs[0], 2, 3) {
        let mut extlangs = 0;
        while extlangs < 3 && i < subs.len() && alpha(subs[i], 3, 3) {
            i += 1;
            extlangs += 1;
        }
    } else if !alpha(subs[0], 4, 8) {
        return false;
    }
    if i < subs.len() && alpha(subs[i], 4, 4) {
        i += 1; // script
    }
    if i < subs.len() && (alpha(subs[i], 2, 2) || (subs[i].len() == 3 && subs[i].bytes().all(|b| b.is_ascii_digit()))) {
        i += 1; // region
    }
    while i < subs.len() && (alnum(subs[i], 5, 8) || (alnum(subs[i], 4, 4) && subs[i].as_bytes()[0].is_ascii_digit())) {
        i += 1; // variants
    }
    while i < subs.len() && alnum(subs[i], 1, 1) && !subs[i].eq_ignore_ascii_case("x") {
        let start = i + 1;
        i = start;
        while i < subs.len() && alnum(subs[i], 2, 8) {
            i += 1;
        }
        if i == start {
            return false; // an extension needs a subtag
        }
    }
    if i < subs.len() && subs[i].eq_ignore_ascii_case("x") {
        return private_use(&subs[i + 1..]);
    }
    i == subs.len()
}

/// The language tags of `xml:lang` attributes in RDF/XML text that the reference keeps as written (see
/// [`canonical_language`]), by their lower case (the parser gives tags in lower case).
fn written_language_tags(text: &str) -> HashMap<String, String> {
    let mut tags = HashMap::new();
    let mut from = 0;
    while let Some(k) = text[from..].find("xml:lang") {
        let at = from + k + "xml:lang".len();
        from = at;
        let rest = text[at..].trim_start();
        let Some(rest) = rest.strip_prefix('=') else { continue };
        let rest = rest.trim_start();
        let Some(quote) = rest.chars().next().filter(|&c| c == '"' || c == '\'') else { continue };
        let Some(close) = rest[1..].find(quote) else { continue };
        let tag = &rest[1..=close];
        if canonical_language(tag) == tag && tag.bytes().any(|b| b.is_ascii_uppercase()) {
            tags.entry(tag.to_ascii_lowercase()).or_insert_with(|| tag.to_string());
        }
    }
    tags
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
        // as Jena: a singleton first is not one, odd tags as written
        assert_eq!(canonical_language("a-de"), "a-DE");
        assert_eq!(canonical_language("i-klingon"), "i-klingon");
        assert_eq!(canonical_language("de-a-xyz"), "de-a-xyz");
        assert_eq!(canonical_language("EN_us"), "EN_us");
        assert_eq!(canonical_language("en--x"), "en--x");
    }

    #[test]
    fn checks_language_tags_as_titanium() {
        for tag in [
            "de",
            "zz",
            "de-AT",
            "en-Latn-US-valencia",
            "x-private-abc",
            "az-Arab-x-aze-derbend",
            "de-CH-1901",
            "qaa-Qaaa-QM-x-southern",
            "en-US-u-islamcal",
            "ar-a-aaa-b-bbb-a-ccc",
            "zh-yue-HK",
            "de-DE-1996",
        ] {
            assert!(is_well_formed_language(tag), "{tag}");
        }
        for tag in [
            "x",
            "en_US",
            "123",
            "i-klingon",
            "toolongprimarysubtag",
            "sgn-BE-FR",
            "en-GB-oed",
            "de-419-DE",
            "a-DE",
            "1a2",
            "en-a",
            "en-x",
            "",
        ] {
            assert!(!is_well_formed_language(tag), "{tag}");
        }
    }
}
