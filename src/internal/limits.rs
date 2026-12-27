//! Protects loading against files made to do harm: small files that become huge in memory (XML entities that contain
//! entities), and nesting so deep that a parser runs out of stack (port of alps.java.api's DocumentLimits). The limits
//! are far above what models need, and the same in every PASS library (alps.conformance's FORMAT.md), so a file is
//! refused everywhere or nowhere.
//!
//! XML entities are replaced here, before the XML parser sees the document. The parser then gets no DTD at all, so
//! external entities are never read, and no expansion of its own can grow.
//!
//! All scanning looks for ASCII characters in the bytes of the text, so every offset is a character boundary.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

/// Entities may add this many UTF-16 code units to a document, or ten times its length if that is more.
const MAX_ENTITY_GROWTH: usize = 10_000_000;
/// How deep entities may contain entities.
const MAX_ENTITY_DEPTH: usize = 20;
/// Open XML elements, or open brackets in Turtle and N-Triples.
pub(crate) const MAX_NESTING: usize = 100;
/// Open objects and arrays in JSON-LD.
const MAX_JSON_NESTING: usize = 60;

const DOCTYPE: &str = "<!DOCTYPE";
const ENTITY: &str = "<!ENTITY";
const PREDEFINED: [&str; 5] = ["amp", "lt", "gt", "quot", "apos"];

/// Whether `what` is at a byte offset of the text.
fn at(text: &str, what: &str, i: usize) -> bool {
    text.as_bytes()[i..].starts_with(what.as_bytes())
}

/// The offset after the next `end`, or the text's length.
fn after(text: &str, end: &str, from: usize) -> usize {
    text.get(from..).and_then(|rest| rest.find(end)).map_or(text.len(), |k| from + k + end.len())
}

/// The offset after the quoted text that starts at `i`, or the text's length.
fn after_quoted(text: &str, i: usize) -> usize {
    let b = text.as_bytes();
    b[i + 1..].iter().position(|&c| c == b[i]).map_or(b.len(), |k| i + 1 + k + 1)
}

/// The offset after the `>` that ends a tag or declaration; a `>` inside a quoted text does not end it.
fn after_tag(text: &str, from: usize) -> usize {
    let b = text.as_bytes();
    let mut i = from;
    while i < b.len() {
        match b[i] {
            b'>' => return i + 1,
            b'"' | b'\'' => i = after_quoted(text, i),
            _ => i += 1,
        }
    }
    b.len()
}

/// The offset after the comment, processing instruction or (in content) CDATA section at `i`, if there is one.
fn after_skipped(text: &str, i: usize, cdata: bool) -> Option<usize> {
    if at(text, "<!--", i) {
        Some(after(text, "-->", i + 4))
    } else if at(text, "<?", i) {
        Some(after(text, "?>", i + 2))
    } else if cdata && at(text, "<![CDATA[", i) {
        Some(after(text, "]]>", i + 9))
    } else {
        None
    }
}

fn utf16_len(s: &str) -> usize {
    s.chars().map(char::len_utf16).sum()
}

// ---------------------------------------------------------------- the DTD

/// White space as Java's `Character.isWhitespace` (no no-break spaces, but the separators U+001C to U+001F).
fn is_java_whitespace(c: char) -> bool {
    matches!(c, '\u{1C}'..='\u{1F}')
        || (c.is_whitespace() && !matches!(c, '\u{85}' | '\u{A0}' | '\u{2007}' | '\u{202F}'))
}

/// The document type declaration before the root element, from `<!DOCTYPE` to after its `>`; an error for one that
/// does not end.
pub(crate) fn doctype(text: &str) -> Result<Option<Range<usize>>, String> {
    let mut i = 0;
    while let Some(c) = text[i..].chars().next() {
        if is_java_whitespace(c) || c == '\u{FEFF}' {
            i += c.len_utf8();
        } else if let Some(end) = after_skipped(text, i, false) {
            i = end;
        } else {
            break;
        }
    }
    if !at(text, DOCTYPE, i) {
        return Ok(None);
    }
    let start = i;
    let b = text.as_bytes();
    let mut in_subset = false;
    i += DOCTYPE.len();
    while i < b.len() {
        if let Some(end) = after_skipped(text, i, false) {
            i = end;
            continue;
        }
        match b[i] {
            b'"' | b'\'' => i = after_quoted(text, i),
            b'<' if in_subset && at(text, "<!", i) => i = after_tag(text, i + 2),
            b'>' if !in_subset => return Ok(Some(start..i + 1)),
            c => {
                if c == b'[' {
                    in_subset = true;
                } else if c == b']' {
                    in_subset = false;
                }
                i += 1;
            }
        }
    }
    Err("the document type declaration does not end".to_string())
}

/// An entity a document defines with its value: `<!ENTITY name "value">`.
pub(crate) struct EntityDefinition {
    pub name: Range<usize>,
    pub value: Range<usize>,
    /// The offset after its `>`.
    pub end: usize,
}

/// The entity definition at `i` (`<!ENTITY\s+[^\s"'<>&;%]+\s+("[^"]*"|'[^']*')\s*>`), if there is one that ends
/// before `limit`.
fn entity_definition(text: &str, i: usize, limit: usize) -> Option<EntityDefinition> {
    let b = &text.as_bytes()[..limit];
    let space = |c: &u8| matches!(c, b' ' | b'\t' | b'\n' | 0x0B | 0x0C | b'\r');
    let spaces = |from: usize| b[from..].iter().take_while(|&c| space(c)).count();
    if !b[i..].starts_with(ENTITY.as_bytes()) {
        return None;
    }
    let mut j = i + ENTITY.len();
    let n = spaces(j);
    if n == 0 {
        return None;
    }
    j += n;
    let n = b[j..].iter().take_while(|&c| !space(c) && !b"\"'<>&;%".contains(c)).count();
    if n == 0 {
        return None;
    }
    let name = j..j + n;
    j += n;
    let n = spaces(j);
    if n == 0 {
        return None;
    }
    j += n;
    let quote = *b.get(j).filter(|&&c| c == b'"' || c == b'\'')?;
    let close = j + 1 + b[j + 1..].iter().position(|&c| c == quote)?;
    let end = close + 1 + spaces(close + 1);
    (b.get(end) == Some(&b'>')).then_some(EntityDefinition { name, value: j + 1..close, end: end + 1 })
}

/// All entity definitions in a part of a text (the DTD), also those in its comments.
pub(crate) fn entity_definitions(text: &str, part: Range<usize>) -> Vec<EntityDefinition> {
    let mut found = Vec::new();
    let mut i = part.start;
    while let Some(k) = text[i..part.end].find(ENTITY) {
        i += k;
        match entity_definition(text, i, part.end) {
            Some(d) => {
                i = d.end;
                found.push(d);
            }
            None => i += ENTITY.len(),
        }
    }
    found
}

// ---------------------------------------------------------------- entities

/// The document without its DTD and with its own entities (`&sid;` after `<!ENTITY sid "...">`) replaced by their
/// values. The DTD becomes as many line breaks as it had, so line numbers stay the same. Predefined entities and
/// character references are left to the parser. Without a DTD, the text itself.
///
/// An error if entities make the document too large, contain themselves, or are not defined in the document (external
/// entities are never read).
pub(crate) fn expand_entities(text: String) -> Result<String, String> {
    let Some(dtd) = doctype(&text)? else { return Ok(text) };
    let text = text.as_str();
    let mut entities = Entities {
        stated: HashMap::new(),
        expanded: HashMap::new(),
        open: HashSet::new(),
        left: MAX_ENTITY_GROWTH.max(utf16_len(text).saturating_mul(10)),
    };
    let mut i = dtd.start + DOCTYPE.len();
    while i < dtd.end {
        if let Some(end) = after_skipped(text, i, false) {
            i = end;
        } else if at(text, "<!", i) {
            let end = after_tag(text, i + 2);
            if let Some(d) = entity_definition(text, i, end)
                && d.end == end
                && !PREDEFINED.contains(&&text[d.name.clone()])
            {
                entities.stated.entry(&text[d.name]).or_insert_with(|| characters(&text[d.value]));
            }
            i = end;
        } else {
            i += 1;
        }
    }

    let mut out = String::with_capacity(text.len() + 64);
    out.push_str(&text[..dtd.start]);
    out.extend(text[dtd.clone()].matches('\n'));
    let mut i = dtd.end;
    while i < text.len() {
        let end;
        if let Some(skipped) = after_skipped(text, i, true) {
            end = skipped;
            out.push_str(&text[i..end]);
        } else if at(text, "<", i) {
            end = after_tag(text, i + 1);
            entities.replace(&text[i..end], true, &mut out, 0)?;
        } else {
            end = text[i..].find('<').map_or(text.len(), |k| i + k);
            entities.replace(&text[i..end], false, &mut out, 0)?;
        }
        i = end;
    }
    Ok(out)
}

/// The value of an entity with the character references that count when it is defined replaced: `%` and `&`.
fn characters(value: &str) -> String {
    let mut out = value.to_string();
    for (references, character) in [(["&#37;", "&#x25;", "&#X25;"], "%"), (["&#38;", "&#x26;", "&#X26;"], "&")] {
        // one pass per character: a replaced '&' must not become part of another reference
        let mut replaced = String::with_capacity(out.len());
        let mut rest = out.as_str();
        while let Some(k) = rest.find("&#") {
            replaced.push_str(&rest[..k]);
            match references.iter().find(|r| rest[k..].starts_with(**r)) {
                Some(r) => {
                    replaced.push_str(character);
                    rest = &rest[k + r.len()..];
                }
                None => {
                    replaced.push_str("&#");
                    rest = &rest[k + 2..];
                }
            }
        }
        replaced.push_str(rest);
        out = replaced;
    }
    out
}

struct Entities<'a> {
    stated: HashMap<&'a str, String>,
    /// The values with the entities in them replaced, each worked out once.
    expanded: HashMap<String, String>,
    open: HashSet<String>,
    /// How many UTF-16 code units may still be added.
    left: usize,
}

impl Entities<'_> {
    /// Appends a part of a text with its entity references replaced; in a tag, quotes in values are escaped.
    fn replace(&mut self, part: &str, in_tag: bool, out: &mut String, depth: usize) -> Result<(), String> {
        let b = part.as_bytes();
        let mut copied = 0;
        let mut from = 0;
        while let Some(k) = part[from..].find('&') {
            let amp = from + k;
            from = amp + 1;
            let end = from + b[from..].iter().take_while(|&&c| c > b' ' && !b"\"'<>&;%#".contains(&c)).count();
            if end == from || b.get(end) != Some(&b';') {
                continue; // &#38; or not a reference
            }
            let name = &part[from..end];
            if PREDEFINED.contains(&name) {
                continue;
            }
            self.expand(name, depth)?;
            let quoted;
            let mut value = self.expanded[name].as_str();
            if in_tag && value.contains(['"', '\'']) {
                quoted = value.replace('"', "&#34;").replace('\'', "&#39;");
                value = &quoted;
            }
            self.left = self.left.checked_sub(utf16_len(value)).ok_or("its entities make the document too large")?;
            out.push_str(&part[copied..amp]);
            out.push_str(value);
            copied = end + 1;
            from = copied;
        }
        out.push_str(&part[copied..]);
        Ok(())
    }

    /// Works out the value of an entity, once.
    fn expand(&mut self, name: &str, depth: usize) -> Result<(), String> {
        if self.expanded.contains_key(name) {
            return Ok(());
        }
        let Some(value) = self.stated.get(name).cloned() else {
            return Err(format!("the entity &{name}; is not defined in the document (external entities are not read)"));
        };
        if !self.open.insert(name.to_string()) {
            return Err(format!("the entity &{name}; contains itself"));
        }
        if depth >= MAX_ENTITY_DEPTH {
            return Err(format!("entities contain entities more than {MAX_ENTITY_DEPTH} levels deep"));
        }
        let mut out = String::new();
        self.replace(&value, false, &mut out, depth + 1)?;
        self.open.remove(name);
        self.expanded.insert(name.to_string(), out);
        Ok(())
    }
}

// ---------------------------------------------------------------- nesting

fn too_deep(limit: usize) -> String {
    format!("nested more than {limit} levels deep")
}

/// Refuses RDF/XML (after [`expand_entities`]) with more than [`MAX_NESTING`] open elements, and what the parser would
/// accept although it is not XML: a declaration that is left (it would read the entities of a second DTD, without any
/// limit), a document that ends inside an element (a file cut off in the middle), and anything but comments and
/// processing instructions outside the root element.
pub(crate) fn check_xml_structure(text: &str) -> Result<(), String> {
    let mut depth = 0usize;
    let mut root = false;
    let mut i = 0;
    loop {
        let next = text[i..].find('<').map_or(text.len(), |k| i + k);
        let outside = &text[i..next];
        if depth == 0 && !outside.trim_matches([' ', '\t', '\r', '\n', '\u{FEFF}']).is_empty() {
            return Err("text outside the root element".to_string());
        }
        i = next;
        if i == text.len() {
            break;
        }
        if let Some(end) = after_skipped(text, i, true) {
            i = end;
            continue;
        }
        if at(text, "<!", i) {
            return Err("a declaration (<!...>) where XML allows none".to_string());
        }
        let end = after_tag(text, i + 1);
        let closing = at(text, "</", i);
        if depth == 0 && !closing && std::mem::replace(&mut root, true) {
            return Err("more than one root element".to_string());
        }
        if closing {
            depth = depth.saturating_sub(1);
        } else if !(end - i > 2 && text.as_bytes()[end - 2] == b'/') {
            depth += 1;
            if depth > MAX_NESTING {
                return Err(too_deep(MAX_NESTING));
            }
        }
        i = end;
    }
    if depth > 0 {
        return Err("the document ends inside an element".to_string());
    }
    Ok(())
}

/// Refuses Turtle or N-Triples with more than [`MAX_NESTING`] open brackets.
pub(crate) fn check_turtle_nesting(text: &str) -> Result<(), String> {
    let b = text.as_bytes();
    let mut depth = 0i64;
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 2,                  // an escaped character of a name
            b'#' => i = after(text, "\n", i), // a comment
            q @ (b'"' | b'\'') => i = turtle_string_end(b, i, q),
            b'<' if b.get(i + 1) == Some(&b'<') => {
                depth += 1;
                i += 2;
            }
            b'<' => i = after(text, ">", i), // an IRI
            b'>' => {
                depth -= 1;
                i += if b.get(i + 1) == Some(&b'>') { 2 } else { 1 };
            }
            b'[' | b'(' | b'{' => {
                depth += 1;
                i += 1;
            }
            b']' | b')' | b'}' => {
                depth -= 1;
                i += 1;
            }
            _ => i += 1,
        }
        if depth > MAX_NESTING as i64 {
            return Err(too_deep(MAX_NESTING));
        }
    }
    Ok(())
}

fn turtle_string_end(b: &[u8], start: usize, quote: u8) -> usize {
    let three = [quote; 3];
    let long = b[start..].starts_with(&three);
    let mut i = start + if long { 3 } else { 1 };
    while i < b.len() {
        if b[i] == b'\\' {
            i += 2;
        } else if long && b[i..].starts_with(&three) {
            return i + 3;
        } else if !long && (b[i] == quote || b[i] == b'\n') {
            return i + 1;
        } else {
            i += 1;
        }
    }
    b.len()
}

/// Refuses JSON with more than [`MAX_JSON_NESTING`] open objects and arrays.
pub(crate) fn check_json_nesting(text: &str) -> Result<(), String> {
    let b = text.as_bytes();
    let mut depth = 0i64;
    let mut in_string = false;
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'\\' if in_string => i += 1,
            b'"' => in_string = !in_string,
            b'{' | b'[' if !in_string => {
                depth += 1;
                if depth > MAX_JSON_NESTING as i64 {
                    return Err(too_deep(MAX_JSON_NESTING));
                }
            }
            b'}' | b']' if !in_string => depth -= 1,
            _ => {}
        }
        i += 1;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn expand(text: &str) -> Result<String, String> {
        expand_entities(text.to_string())
    }

    #[test]
    fn replaces_entities_next_to_non_ascii_text() {
        let xml = "\u{FEFF}<!-- ä --><!DOCTYPE r [\n<!ENTITY ü \"“é\"><!ENTITY b '&ü;\"€'><!ENTITY b 'second'>\n]>é<r a=\"ä&b;ö\">😀&ü;ß&b;😀&amp;&#228;& ä;<!--&ü;--><![CDATA[&ü;]]></r>ä";
        assert_eq!(
            expand(xml).unwrap(),
            "\u{FEFF}<!-- ä -->\n\né<r a=\"ä“é&#34;€ö\">😀“éß“é\"€😀&amp;&#228;& ä;<!--&ü;--><![CDATA[&ü;]]></r>ä"
        );
        assert_eq!(expand("<r>&ü;</r>").unwrap(), "<r>&ü;</r>");
    }

    #[test]
    fn never_cuts_inside_a_character() {
        let xml = "\u{2003}<?ä ö?><!--ü--><!DOCTYPE ä \"ö\" [ü<!ENTITY é 'ß&#x26;é;&#37;'><!ENTITY % é 'x'>ä]>ö<é ü='&é;'>\\ä\"é\"[ü]</é>&ä";
        for (from, _) in xml.char_indices() {
            for (to, _) in xml.char_indices().filter(|&(to, _)| to >= from) {
                let part = &xml[from..to];
                let _ = expand(part).map(|x| check_xml_structure(&x));
                let _ = doctype(part).map(|_| entity_definitions(part, 0..part.len()).len());
                let _ = check_xml_structure(part);
                let _ = check_turtle_nesting(part);
                let _ = check_json_nesting(part);
            }
        }
    }

    #[test]
    fn replaces_character_references_in_definitions_once() {
        assert_eq!(characters("ä&#37;&#x25;&#38;#37;&#X26;ü&#60;&#"), "ä%%&#37;&ü&#60;&#");
    }

    #[test]
    fn refuses_a_second_doctype() {
        for xml in ["<!DOCTYPE r><!DOCTYPE r [<!ENTITY a 'x'>]><r/>", "<!doctype r><r/>", "<r><!DOCTYPE r></r>"] {
            assert!(check_xml_structure(&expand(xml).unwrap()).is_err(), "{xml}");
        }
    }

    #[test]
    fn refuses_what_is_not_one_complete_root_element() {
        for xml in ["\u{FEFF}<?xml version='1.0'?>\n<!--ä--><r a='>'><b/>ä<c>ö</c></r >\n<!-- ü --> ", "<r/>"] {
            assert_eq!(check_xml_structure(xml), Ok(()), "{xml}");
        }
        for xml in ["<r>", "<r><b></b>", "<r></r><r></r>", "<r/><r/>", "ä<r/>", "<r/>ü"] {
            assert!(check_xml_structure(xml).is_err(), "{xml}");
        }
    }

    #[test]
    fn counts_open_brackets_outside_strings_comments_and_iris() {
        let n = MAX_NESTING;
        assert!(check_turtle_nesting(&"[".repeat(n)).is_ok());
        assert!(check_turtle_nesting(&"(".repeat(n + 1)).is_err());
        let text = format!("<{0}> \"{0}\\\"{0}\" '''{0}'{0}''' ex:\\( # {0}\n", "[".repeat(n));
        assert!(check_turtle_nesting(&text).is_ok());
        assert!(check_json_nesting(&format!("\"{}\\\"[\" {}", "[".repeat(n), "[".repeat(60))).is_ok());
        assert!(check_json_nesting(&"[{".repeat(31)).is_err());
    }
}
