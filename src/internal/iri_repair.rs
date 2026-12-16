//! Repairs invalid IRIs in RDF/XML and JSON-LD text before it is parsed (port of alps.java.api's IriRepair and
//! JsonLdIriRepair, through alps.typescript.api and alps.net.api). The same invalid IRI is always repaired the same
//! way, so repaired IRIs are stable across loads. Works on the text, so line numbers are those of the source.

use std::collections::{BTreeSet, HashMap};

use crate::generated::charsets;
use crate::internal::json::{self, Json};
use crate::internal::text::{is_js_whitespace, json_quote, line_of_offset};
use crate::issues::{LoadIssue, LoadIssueKind};

const RDF_NS: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";

/// Characters that are never allowed in an IRI (except brackets in an IPv6 host).
const FORBIDDEN: &str = " \t\r\n[]{}|\\^`\"<>";

/// The text after an IRI scan, and what it found.
pub(crate) struct ScanResult {
    pub text: String,
    pub issues: Vec<LoadIssue>,
}

fn is_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// `[\w.-]`
fn is_name(b: u8) -> bool {
    is_word(b) || b == b'.' || b == b'-'
}

/// `[\w.:-]`
fn is_qname(b: u8) -> bool {
    is_name(b) || b == b':'
}

/// The length of the run of bytes from `i` that satisfy `f`.
fn run(s: &[u8], i: usize, f: impl Fn(u8) -> bool) -> usize {
    s[i.min(s.len())..].iter().take_while(|&&b| f(b)).count()
}

/// The length of the white space (as `\s`) at a byte offset.
fn ws_len(text: &str, i: usize) -> usize {
    text[i..].chars().take_while(|&c| is_js_whitespace(c)).map(char::len_utf8).sum()
}

fn ends_with_ws(text: &str, i: usize) -> bool {
    text[..i].chars().next_back().is_some_and(is_js_whitespace)
}

// ---------------------------------------------------------------- decoding

/// Decodes bytes as the reference does (Java's `new String(bytes, charset)`): a byte order mark decides, else the
/// encoding an XML declaration names, else UTF-8. Bytes that do not fit become U+FFFD. Read: UTF-8, UTF-16 and the
/// single-byte charsets of `generated/charsets.rs` (all of Java's: ISO-8859-x, windows-125x, KOI8, IBM, Mac, ...);
/// multi-byte charsets (Shift_JIS, EUC-*, GB*, Big5) are read as UTF-8.
pub(crate) fn decode(data: &[u8]) -> String {
    if data.starts_with(&[0xef, 0xbb, 0xbf]) {
        return String::from_utf8_lossy(&data[3..]).into_owned();
    }
    if data.starts_with(&[0xfe, 0xff]) {
        return utf16(&data[2..], true);
    }
    if data.starts_with(&[0xff, 0xfe]) {
        return utf16(&data[2..], false);
    }
    let head: String = data.iter().take(200).map(|&b| char::from(b)).collect();
    if let Some(label) = xml_encoding(&head) {
        match label.to_ascii_lowercase().as_str() {
            "utf-16" | "utf_16" | "utf16" | "unicode" | "unicodebig" | "utf-16be" | "utf_16be" | "x-utf-16be"
            | "iso-10646-ucs-2" | "unicodebigunmarked" => return utf16(data, true),
            "utf-16le" | "utf_16le" | "x-utf-16le" | "unicodelittleunmarked" => return utf16(data, false),
            other => {
                if let Some(table) = charsets::single_byte(other) {
                    return single_byte(data, table);
                }
            } // UTF-8, multi-byte charsets and labels Java does not know
        }
    }
    String::from_utf8_lossy(data).into_owned()
}

/// `^<\?xml[^>]*encoding\s*=\s*["']([\w.:-]+)["']`
fn xml_encoding(head: &str) -> Option<&str> {
    let rest = head.strip_prefix("<?xml")?;
    let end = rest.find('>').unwrap_or(rest.len());
    let decl = &rest[..end];
    // [^>]* is greedy: the last "encoding" whose value matches wins
    let mut found = None;
    let mut from = 0;
    while let Some(k) = decl[from..].find("encoding") {
        let at = from + k + "encoding".len();
        from = from + k + 1;
        let mut i = at + ws_len(decl, at);
        if decl.as_bytes().get(i) != Some(&b'=') {
            continue;
        }
        i += 1;
        i += ws_len(decl, i);
        if !matches!(decl.as_bytes().get(i), Some(b'"' | b'\'')) {
            continue;
        }
        i += 1;
        let n = run(decl.as_bytes(), i, is_qname);
        if n > 0 && matches!(decl.as_bytes().get(i + n), Some(b'"' | b'\'')) {
            found = Some(&decl[i..i + n]);
        }
    }
    found
}

fn utf16(data: &[u8], big_endian: bool) -> String {
    let units = data.chunks(2).map(|c| {
        if c.len() < 2 {
            0xFFFD
        } else if big_endian {
            u16::from_be_bytes([c[0], c[1]])
        } else {
            u16::from_le_bytes([c[0], c[1]])
        }
    });
    char::decode_utf16(units).map(|r| r.unwrap_or('\u{FFFD}')).collect()
}

/// Decodes a single-byte charset as Java does (bytes Java has no character for become U+FFFD). The table holds the
/// characters of bytes 0x80 to 0xFF (the others are ASCII), or of all 256 bytes.
fn single_byte(data: &[u8], table: &[u16]) -> String {
    let offset = 256 - table.len();
    data.iter()
        .map(|&b| match usize::from(b).checked_sub(offset) {
            Some(at) => char::from_u32(u32::from(table[at])).unwrap_or('\u{FFFD}'),
            None => char::from(b),
        })
        .collect()
}

// ---------------------------------------------------------------- encoding

/// Percent-encodes the characters that make an IRI invalid; leaves entity and character references alone.
pub(crate) fn encode(iri: &str) -> String {
    let (host_start, host_end) = ipv6_host_range(iri);
    let bytes = iri.as_bytes();
    let mut out = String::with_capacity(iri.len() + 16);
    let mut iter = iri.char_indices().peekable();
    while let Some((i, c)) = iter.next() {
        if c == '&'
            && let Some(semi) = iri[i..].find(';').map(|k| k + i)
            && semi > i
            && is_reference(&iri[i + 1..semi])
        {
            out.push_str(&iri[i..=semi]); // &entity; or &#123;
            while iter.peek().is_some_and(|&(j, _)| j <= semi) {
                iter.next();
            }
            continue;
        }
        let in_ipv6_host = i >= host_start && i < host_end;
        let hex = |k: usize| bytes.get(k).is_some_and(|b| b.is_ascii_hexdigit());
        if c == '%' && !(hex(i + 1) && hex(i + 2)) {
            out.push_str("%25");
        } else if (FORBIDDEN.contains(c) && !((c == '[' || c == ']') && in_ipv6_host))
            || (c as u32) < 0x20
            || c == '\u{7f}'
        {
            out.push_str(&format!("%{:02X}", c as u32));
        } else {
            out.push(c);
        }
    }
    out
}

/// `^#?[\w.:-]+$`
fn is_reference(s: &str) -> bool {
    let s = s.strip_prefix('#').unwrap_or(s);
    !s.is_empty() && s.bytes().all(is_qname)
}

fn ipv6_host_range(iri: &str) -> (usize, usize) {
    if let Some(scheme) = iri.find("://")
        && scheme > 0
        && iri.as_bytes().get(scheme + 3) == Some(&b'[')
        && let Some(close) = iri[scheme + 3..].find(']')
    {
        let close = close + scheme + 3;
        if close > 0 {
            return (scheme + 3, close + 1);
        }
    }
    (0, 0)
}

// ---------------------------------------------------------------- RDF/XML

/// Finds `xmlns:<name> = "<RDF namespace or &rdf;>"` declarations: the prefixes bound to the RDF namespace.
fn rdf_prefixes(text: &str) -> BTreeSet<String> {
    let b = text.as_bytes();
    let mut prefixes = BTreeSet::new();
    prefixes.insert("rdf".to_string());
    let mut from = 0;
    while let Some(k) = text[from..].find("xmlns:") {
        let start = from + k;
        from = start + 1;
        let mut i = start + 6;
        let n = run(b, i, is_name);
        if n == 0 {
            continue;
        }
        let name = &text[i..i + n];
        i += n;
        i += ws_len(text, i);
        if b.get(i) != Some(&b'=') {
            continue;
        }
        i += 1;
        i += ws_len(text, i);
        let Some(&q) = b.get(i).filter(|&&q| q == b'"' || q == b'\'') else { continue };
        i += 1;
        let rest = &text[i..];
        let len = if rest.starts_with(RDF_NS) {
            RDF_NS.len()
        } else if rest.starts_with("&rdf;") {
            5
        } else {
            continue;
        };
        if b.get(i + len) == Some(&q) {
            prefixes.insert(name.to_string());
            from = i + len + 1;
        }
    }
    prefixes
}

/// The value spans of `<!ENTITY name "value">` definitions (`<!ENTITY\s+([\w.-]+)\s+(["'])(.*?)\2\s*>`): name,
/// value start, value end, match start, match end.
fn entity_definitions(text: &str) -> Vec<(String, usize, usize, usize, usize)> {
    let b = text.as_bytes();
    let mut result = Vec::new();
    let mut from = 0;
    while let Some(k) = text[from..].find("<!ENTITY") {
        let start = from + k;
        from = start + 1;
        let mut i = start + 8;
        let w = ws_len(text, i);
        if w == 0 {
            continue;
        }
        i += w;
        let n = run(b, i, is_name);
        if n == 0 {
            continue;
        }
        let name = text[i..i + n].to_string();
        i += n;
        let w = ws_len(text, i);
        if w == 0 {
            continue;
        }
        i += w;
        let Some(&q) = b.get(i).filter(|&&q| q == b'"' || q == b'\'') else { continue };
        let value_start = i + 1;
        // the lazy value ends at the first quote that is followed by optional white space and '>'
        let mut j = value_start;
        let mut end = None;
        while let Some(k) = b[j..].iter().position(|&x| x == q) {
            let close = j + k;
            let after = close + 1 + ws_len(text, close + 1);
            if b.get(after) == Some(&b'>') {
                end = Some((close, after + 1));
                break;
            }
            j = close + 1;
        }
        if let Some((close, match_end)) = end {
            result.push((name, value_start, close, start, match_end));
            from = match_end;
        }
    }
    result
}

/// The value spans of the IRI attributes: `(?<=\s)(names)\s*=\s*(["'])(.*?)\2`.
fn attribute_values(text: &str, prefixes: &BTreeSet<String>) -> Vec<(usize, usize)> {
    let b = text.as_bytes();
    let mut result = Vec::new();
    let mut i = 0;
    while i < b.len() {
        // a name starts after white space, at a name character
        if !is_qname(b[i]) || !text.is_char_boundary(i) || !ends_with_ws(text, i) {
            i += 1;
            continue;
        }
        let n = run(b, i, is_qname);
        let name = &text[i..i + n];
        if !is_iri_attribute(name, prefixes) {
            i += 1;
            continue;
        }
        let mut j = i + n;
        j += ws_len(text, j);
        if b.get(j) != Some(&b'=') {
            i += 1;
            continue;
        }
        j += 1;
        j += ws_len(text, j);
        let Some(&q) = b.get(j).filter(|&&q| q == b'"' || q == b'\'') else {
            i += 1;
            continue;
        };
        let value_start = j + 1;
        match b[value_start..].iter().position(|&x| x == q) {
            Some(k) => {
                result.push((value_start, value_start + k));
                i = value_start + k + 1;
            }
            None => i += 1,
        }
    }
    result
}

fn is_iri_attribute(name: &str, prefixes: &BTreeSet<String>) -> bool {
    if name == "xml:base" || name == "xmlns" {
        return true;
    }
    if let Some(p) = name.strip_prefix("xmlns:") {
        return !p.is_empty() && p.bytes().all(is_name);
    }
    if let Some((prefix, local)) = name.split_once(':') {
        return prefixes.contains(prefix) && matches!(local, "about" | "resource" | "ID" | "datatype");
    }
    false
}

/// Scans RDF/XML text for invalid IRIs in rdf:about, rdf:resource, rdf:ID, rdf:datatype (for every prefix bound to
/// the RDF namespace), xml:base, namespace declarations and `<!ENTITY>` definitions. With repair the result holds the
/// repaired text and IriRepaired issues; without, the text is unchanged and the issues are IriInvalid.
pub(crate) fn scan_rdf_xml(text: &str, repair: bool) -> ScanResult {
    let prefixes = rdf_prefixes(text);
    let mut spans: Vec<(usize, usize, bool)> =
        attribute_values(text, &prefixes).into_iter().map(|(s, e)| (s, e, false)).collect();
    spans.extend(entity_definitions(text).into_iter().map(|(_, s, e, _, _)| (s, e, true)));
    spans.sort_by_key(|s| s.0); // stable, as JavaScript's Array.sort

    let mut found: HashMap<String, (usize, String, usize)> = HashMap::new();
    let mut order: Vec<String> = Vec::new();
    let mut out = String::with_capacity(text.len() + 64);
    let mut pos = 0;
    for (start, end, in_entity) in spans {
        if start < pos {
            continue; // overlapping match (cannot normally happen)
        }
        let value = &text[start..end];
        let fixed = encode(value);
        out.push_str(&text[pos..start]);
        if fixed != value {
            let entry = found.entry(value.to_string()).or_insert_with(|| {
                order.push(value.to_string());
                (line_of_offset(text, start), fixed.clone(), 0)
            });
            entry.2 += 1;
            // In a DTD entity value '%' starts a parameter entity reference; write it as a character reference.
            let written = if in_entity { fixed.replace('%', "&#37;") } else { fixed };
            out.push_str(if repair { &written } else { value });
        } else {
            out.push_str(value);
        }
        pos = end;
    }
    out.push_str(&text[pos..]);
    let kind = if repair { LoadIssueKind::IriRepaired } else { LoadIssueKind::IriInvalid };
    let issues = order
        .into_iter()
        .map(|o| {
            let (line, repaired, count) = found[&o].clone();
            LoadIssue::new(kind, line, o, repaired, count, String::new())
        })
        .collect();
    ScanResult { text: if repair { out } else { text.to_string() }, issues }
}

/// Writes `rdf:ID="x"` as `rdf:about="#x"` where x is not an XML name (after a repair, e.g. `local%20id`): the RDF/XML
/// parser refuses such IDs, the reference reads them. Both name the IRI `<base>#x`.
pub(crate) fn rewrite_invalid_ids(text: &str) -> String {
    let prefixes = rdf_prefixes(text);
    let mut out = String::with_capacity(text.len());
    let mut pos = 0;
    for (start, end) in attribute_values(text, &prefixes) {
        // the attribute's name ends before the white space, '=' and quote in front of the value
        let head = text[..start - 1].trim_end_matches(|c: char| is_js_whitespace(c) || c == '=');
        let name_start = head
            .char_indices()
            .rev()
            .take_while(|&(_, c)| c.is_ascii() && is_qname(c as u8))
            .last()
            .map_or(head.len(), |(i, _)| i);
        let Some((prefix, "ID")) = head[name_start..].split_once(':') else { continue };
        let value = &text[start..end];
        if is_nc_name(value) || name_start < pos {
            continue;
        }
        out.push_str(&text[pos..name_start]);
        out.push_str(prefix);
        out.push_str(":about");
        out.push_str(&text[head.len()..start]);
        out.push('#');
        out.push_str(value);
        pos = end;
    }
    out.push_str(&text[pos..]);
    out
}

/// Whether a text is an XML name without colons (as rdf:ID needs).
fn is_nc_name(s: &str) -> bool {
    let mut chars = s.chars();
    matches!(chars.next(), Some(c) if c.is_alphabetic() || c == '_')
        && chars.all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '\u{B7}'))
}

/// `&([\w.-]+);` references replaced by `f(name)` (or kept when it gives `None`).
fn replace_references(s: &str, f: &dyn Fn(&str) -> Option<String>) -> String {
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut pos = 0;
    let mut i = 0;
    while let Some(k) = s[i..].find('&') {
        let amp = i + k;
        let n = run(b, amp + 1, is_name);
        if n > 0 && b.get(amp + 1 + n) == Some(&b';') {
            let name = &s[amp + 1..amp + 1 + n];
            if let Some(v) = f(name) {
                out.push_str(&s[pos..amp]);
                out.push_str(&v);
                pos = amp + n + 2;
            }
            i = amp + n + 2;
        } else {
            i = amp + 1;
        }
    }
    out.push_str(&s[pos..]);
    out
}

/// Replaces references to the document's own internal entities (`&sid;` after `<!ENTITY sid "...">`) by their
/// values, so that parsing does not depend on how an XML parser handles a DTD (the character reference `&#37;` the
/// IRI repair writes into entity values, for example). Predefined entities and character references outside entity
/// values are left to the parser. The DTD becomes as many line breaks as it had, so line numbers stay the same.
pub(crate) fn expand_internal_entities(text: &str) -> String {
    let Some((doc_start, doc_end, inner_start, inner_end)) = doctype(text) else { return text.to_string() };
    let inner = &text[inner_start..inner_end];
    let mut entities: HashMap<String, String> = HashMap::new();
    for (name, s, e, _, _) in entity_definitions(inner) {
        entities.entry(name).or_insert_with(|| percent_references(&inner[s..e]));
    }
    if entities.is_empty() {
        return text.to_string();
    }
    fn expand(s: &str, depth: usize, entities: &HashMap<String, String>) -> String {
        if depth > 8 {
            return s.to_string();
        }
        replace_references(s, &|name| entities.get(name).map(|v| expand(v, depth + 1, entities)))
    }
    let line_breaks = "\n".repeat(text[doc_start..doc_end].matches('\n').count());
    let rest = replace_references(&text[doc_end..], &|name| entities.get(name).map(|v| expand(v, 0, &entities)));
    format!("{}{}{}", &text[..doc_start], line_breaks, rest)
}

/// `&#37;` and `&#x25;` (any case) as '%'.
fn percent_references(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        let rest = &s[i..];
        if rest.len() >= 5 && rest.as_bytes()[..5].eq_ignore_ascii_case(b"&#37;") {
            out.push('%');
            i += 5;
        } else if rest.len() >= 6 && rest.as_bytes()[..6].eq_ignore_ascii_case(b"&#x25;") {
            out.push('%');
            i += 6;
        } else {
            let c = rest.chars().next().unwrap_or(' ');
            out.push(c);
            i += c.len_utf8();
        }
    }
    out
}

/// The first `<!DOCTYPE[^\[>]*\[(.*?)\]\s*>`: match start and end, inner start and end.
fn doctype(text: &str) -> Option<(usize, usize, usize, usize)> {
    let b = text.as_bytes();
    let mut from = 0;
    while let Some(k) = text[from..].find("<!DOCTYPE") {
        let start = from + k;
        from = start + 1;
        let i = start + 9;
        let n = b[i..].iter().take_while(|&&x| x != b'[' && x != b'>').count();
        if b.get(i + n) != Some(&b'[') {
            continue;
        }
        let inner_start = i + n + 1;
        let mut j = inner_start;
        while let Some(k) = b[j..].iter().position(|&x| x == b']') {
            let close = j + k;
            let after = close + 1 + ws_len(text, close + 1);
            if b.get(after) == Some(&b'>') {
                return Some((start, after + 1, inner_start, close));
            }
            j = close + 1;
        }
    }
    None
}

// ---------------------------------------------------------------- JSON-LD

const IRI_KEYWORDS: [&str; 4] = ["@id", "@type", "@base", "@vocab"];
const WALKED_KEYWORDS: [&str; 6] = ["@list", "@set", "@graph", "@reverse", "@included", "@nest"];

struct Found {
    counts: HashMap<String, usize>,
    order: Vec<String>,
}

/// Scans JSON-LD text (without a byte order mark) for invalid IRIs: the values of @id, @type, @base and @vocab, term
/// definitions inside @context, and compact IRIs used as keys. Never touched: @value and other literal values.
pub(crate) fn scan_json_ld(text: &str, repair: bool) -> Result<ScanResult, String> {
    let root = json::parse(text)?;
    let mut found = Found { counts: HashMap::new(), order: Vec::new() };
    let repaired = walk(&root, false, &mut found);
    let kind = if repair { LoadIssueKind::IriRepaired } else { LoadIssueKind::IriInvalid };
    let issues: Vec<LoadIssue> = found
        .order
        .iter()
        .map(|original| {
            let line = text.find(&json_quote(original)).map_or(0, |at| line_of_offset(text, at));
            LoadIssue::new(kind, line, original.clone(), encode(original), found.counts[original], String::new())
        })
        .collect();
    let text = if repair && !issues.is_empty() { json::write(&repaired) } else { text.to_string() };
    Ok(ScanResult { text, issues })
}

fn walk(element: &Json, in_context: bool, found: &mut Found) -> Json {
    match element {
        Json::Array(items) => Json::Array(items.iter().map(|e| walk(e, in_context, found)).collect()),
        Json::Object(members) => {
            let mut copy: Vec<(String, Json)> = Vec::new();
            for (key, value) in members {
                let new_value = if IRI_KEYWORDS.contains(&key.as_str()) {
                    repair_strings(value, found)
                } else if key == "@context" {
                    walk(value, true, found)
                } else if key.starts_with('@') {
                    if WALKED_KEYWORDS.contains(&key.as_str()) { walk(value, in_context, found) } else { value.clone() }
                } else if let (true, Json::String(s)) = (in_context, value) {
                    Json::String(repair_string(s, found))
                } else {
                    walk(value, in_context, found)
                };
                let new_key =
                    if key.starts_with('@') || !key.contains(':') { key.clone() } else { repair_string(key, found) };
                match copy.iter_mut().find(|(k, _)| *k == new_key) {
                    Some(existing) => {
                        // a repaired key now equals an existing one: merge the values
                        let mut merged = Vec::new();
                        for v in [std::mem::replace(&mut existing.1, Json::Null), new_value] {
                            match v {
                                Json::Array(items) => merged.extend(items),
                                other => merged.push(other),
                            }
                        }
                        existing.1 = Json::Array(merged);
                    }
                    None => copy.push((new_key, new_value)),
                }
            }
            Json::Object(copy)
        }
        other => other.clone(),
    }
}

fn repair_strings(value: &Json, found: &mut Found) -> Json {
    match value {
        Json::String(s) => Json::String(repair_string(s, found)),
        Json::Array(items) => Json::Array(items.iter().map(|v| repair_strings(v, found)).collect()),
        other => other.clone(),
    }
}

fn repair_string(iri: &str, found: &mut Found) -> String {
    let fixed = encode(iri);
    if fixed != iri {
        match found.counts.get_mut(iri) {
            Some(n) => *n += 1,
            None => {
                found.counts.insert(iri.to_string(), 1);
                found.order.push(iri.to_string());
            }
        }
    }
    fixed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_only_what_is_invalid() {
        assert_eq!(encode("http://x/SID 1#[a]"), "http://x/SID%201#%5Ba%5D");
        assert_eq!(encode("http://x/a%zz%41&amp;&x"), "http://x/a%25zz%41&amp;&x");
        assert_eq!(encode("http://[::1]/a b"), "http://[::1]/a%20b");
        assert_eq!(encode("http://x/ä"), "http://x/ä");
    }

    #[test]
    fn repairs_attributes_and_entities() {
        let xml = "<!DOCTYPE rdf:RDF [\n<!ENTITY sid \"http://x/S 1#\" >\n]>\n<rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n<rdf:Description rdf:about=\"&sid;a b\"/></rdf:RDF>";
        let scan = scan_rdf_xml(xml, true);
        assert_eq!(scan.issues.len(), 2);
        assert_eq!(scan.issues[0].message(), "line 2: invalid IRI <http://x/S 1#> repaired to <http://x/S%201#>");
        assert_eq!(scan.issues[1].line(), 5);
        let expanded = expand_internal_entities(&scan.text);
        assert!(expanded.contains("rdf:about=\"http://x/S%201#a%20b\""), "{expanded}");
        assert_eq!(expanded.matches('\n').count(), xml.matches('\n').count());
    }

    #[test]
    fn decodes_declared_encodings() {
        assert_eq!(
            decode(b"<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?>\xe4\x80"),
            "<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?>ä\u{80}"
        );
        assert_eq!(decode(b"<?xml encoding='cp1252'?>\x80\x81"), "<?xml encoding='cp1252'?>€\u{FFFD}");
        assert_eq!(decode("\u{FEFF}<a/>".as_bytes()), "<a/>");
        // Java's tables and aliases, case ignored; bytes Java has no character for become U+FFFD
        assert_eq!(decode(b"<?xml encoding='Latin-9'?>\xa4\xbc"), "<?xml encoding='Latin-9'?>\u{20AC}\u{152}");
        assert_eq!(decode(b"<?xml encoding='CP1250'?>\x8a\x98"), "<?xml encoding='CP1250'?>\u{160}\u{FFFD}");
        assert_eq!(decode(b"<?xml encoding='koi8-r'?>\xc1"), "<?xml encoding='koi8-r'?>\u{430}");
        assert_eq!(decode(b"<?xml encoding='ascii'?>\xe4"), "<?xml encoding='ascii'?>\u{FFFD}");
        // multi-byte charsets are read as UTF-8
        assert_eq!(decode("<?xml encoding='Shift_JIS'?>\u{e4}".as_bytes()), "<?xml encoding='Shift_JIS'?>\u{e4}");
    }
}
