//! String helpers that behave like their counterparts in the other PASS libraries: JavaScript's white space and
//! trimming, and the ordinal (UTF-16) string order of Java, C# and JavaScript.

use std::cmp::Ordering;
use std::collections::HashMap;

/// Whether a character is white space for JavaScript (`\s`, `String.prototype.trim`).
pub(crate) fn is_js_whitespace(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{000B}' | '\u{000C}' | '\r' | ' ' | '\u{00A0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200A}' | '\u{2028}' | '\u{2029}' | '\u{202F}' | '\u{205F}' | '\u{3000}' | '\u{FEFF}'
    )
}

/// `String.prototype.trim`.
pub(crate) fn js_trim(s: &str) -> &str {
    s.trim_matches(is_js_whitespace)
}

/// `String.prototype.trimStart`.
pub(crate) fn js_trim_start(s: &str) -> &str {
    s.trim_start_matches(is_js_whitespace)
}

/// The text without a leading byte order mark.
pub(crate) fn without_bom(s: &str) -> &str {
    s.strip_prefix('\u{FEFF}').unwrap_or(s)
}

/// The part after the last '#' or '/'.
pub(crate) fn local_name(text: &str) -> &str {
    match text.rfind(['#', '/']) {
        Some(i) => &text[i + 1..],
        None => text,
    }
}

/// Where Jena splits an IRI into namespace and local name (`SplitIRI.splitXML`, used by `Resource.getLocalName` and
/// `getNameSpace`): the local name is the longest tail of XML 1.1 NCName characters that starts with an NCName start
/// character, and never cuts a `%` escape. Returns a byte offset into `iri`. Java counts UTF-16 code units; characters
/// above U+FFFF are never name characters, so they behave the same here.
pub(crate) fn jena_split(iri: &str) -> usize {
    let units: Vec<u16> = iri.encode_utf16().collect();
    let len = units.len();
    if len == 0 {
        return 0;
    }
    let mut i = len - 1;
    while i >= 1 && is_ncname_char(units[i]) {
        i -= 1;
    }
    let mut j = i + 1;
    if j >= len {
        return iri.len();
    }
    // never split a %-escape
    if j >= 2 && units[j - 2] == u16::from(b'%') {
        j += 1;
    }
    if j >= 1 && units[j - 1] == u16::from(b'%') {
        j += 2;
        if j > len {
            return iri.len();
        }
    }
    // the local name starts with an NCName start character ("mailto:me" splits as "mailto:m" and "e")
    while j < len && !(is_ncname_start(units[j]) && !(j == 7 && iri.starts_with("mailto:"))) {
        j += 1;
    }
    // back from UTF-16 code units to bytes (the split never falls inside a surrogate pair)
    let mut units_seen = 0;
    for (at, c) in iri.char_indices() {
        if units_seen >= j {
            return at;
        }
        units_seen += c.len_utf16();
    }
    iri.len()
}

/// Jena's local name of an IRI (`Resource.getLocalName`), see [`jena_split`].
pub(crate) fn jena_local_name(iri: &str) -> &str {
    &iri[jena_split(iri)..]
}

/// Jena's namespace of an IRI (`Resource.getNameSpace`), see [`jena_split`].
pub(crate) fn jena_namespace(iri: &str) -> &str {
    &iri[..jena_split(iri)]
}

/// An XML 1.1 NCName start character (as Jena's `XML11Char.isXML11NCNameStart`, for one UTF-16 code unit).
fn is_ncname_start(u: u16) -> bool {
    matches!(u,
        0x41..=0x5A | 0x5F | 0x61..=0x7A | 0xC0..=0xD6 | 0xD8..=0xF6 | 0xF8..=0x2FF | 0x370..=0x37D | 0x37F..=0x1FFF
        | 0x200C..=0x200D | 0x2070..=0x218F | 0x2C00..=0x2FEF | 0x3001..=0xD7FF | 0xF900..=0xFDCF | 0xFDF0..=0xFFFD)
}

/// An XML 1.1 NCName character (as Jena's `XML11Char.isXML11NCName`, for one UTF-16 code unit).
fn is_ncname_char(u: u16) -> bool {
    is_ncname_start(u) || matches!(u, 0x2D..=0x2E | 0x30..=0x39 | 0xB7 | 0x300..=0x36F | 0x203F..=0x2040)
}

/// The ordinal order of strings in Java, C# and JavaScript: by UTF-16 code units. It differs from Rust's order (by
/// code points) only between characters above U+FFFF and those from U+E000 to U+FFFF.
pub(crate) fn cmp_ordinal(a: &str, b: &str) -> Ordering {
    let (x, y) = (a.as_bytes(), b.as_bytes());
    let common = x.iter().zip(y).take_while(|(p, q)| p == q).count();
    if common == x.len() || common == y.len() {
        return x.len().cmp(&y.len());
    }
    // the first differing characters decide; back up to the start of the character
    let mut start = common;
    while start > 0 && !a.is_char_boundary(start) {
        start -= 1;
    }
    let c = a[start..].chars().next().unwrap_or('\0');
    let d = b[start..].chars().next().unwrap_or('\0');
    utf16_key(c).cmp(&utf16_key(d))
}

/// A character's first UTF-16 code unit, then the character (which orders the second code unit).
fn utf16_key(c: char) -> (u32, u32) {
    let n = c as u32;
    if n > 0xFFFF { (0xD800 + ((n - 0x10000) >> 10), n) } else { (n, n) }
}

/// Sorts strings in the ordinal order (see [`cmp_ordinal`]).
pub(crate) fn sort_ordinal<T: AsRef<str>>(list: &mut [T]) {
    list.sort_by(|a, b| cmp_ordinal(a.as_ref(), b.as_ref()));
}

/// The string as a quoted JSON string, written exactly as JavaScript's `JSON.stringify` writes it.
pub(crate) fn json_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{8}' => out.push_str("\\b"),
            '\u{C}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The 1-based line of a byte offset (the number of line breaks before it, plus one).
pub(crate) fn line_of_offset(text: &str, offset: usize) -> usize {
    text.as_bytes()[..offset.min(text.len())].iter().filter(|&&b| b == b'\n').count() + 1
}

/// The lines of offsets asked for in ascending order, in one pass over the text (counting from the start for each
/// would be slow for a file with many of them).
pub(crate) struct LineCounter<'a> {
    text: &'a str,
    offset: usize,
    line: usize,
}

impl<'a> LineCounter<'a> {
    pub(crate) fn new(text: &'a str) -> Self {
        LineCounter { text, offset: 0, line: 1 }
    }

    /// The 1-based line of a byte offset, as [`line_of_offset`].
    pub(crate) fn line_of(&mut self, offset: usize) -> usize {
        let offset = offset.min(self.text.len());
        if offset < self.offset {
            (self.offset, self.line) = (0, 1);
        }
        self.line += self.text.as_bytes()[self.offset..offset].iter().filter(|&&b| b == b'\n').count();
        self.offset = offset;
        self.line
    }
}

/// The 1-based line of the first occurrence of each value in the text; 0 for one that does not occur (or is empty).
/// Searching for each by itself would be slow for a file with many of them, so values of the same length are looked
/// for together, by a hash that rolls over the text.
pub(crate) fn lines_of_first(text: &str, values: &[&str]) -> Vec<usize> {
    const BASE: u64 = 0x9E37_79B9_7F4A_7C15;
    let b = text.as_bytes();
    let hash = |part: &[u8]| part.iter().fold(0u64, |h, &c| h.wrapping_mul(BASE).wrapping_add(u64::from(c) + 1));
    let mut by_length: HashMap<usize, Vec<usize>> = HashMap::new();
    for (i, value) in values.iter().enumerate() {
        if !value.is_empty() && value.len() <= b.len() {
            by_length.entry(value.len()).or_default().push(i);
        }
    }
    let mut found: Vec<(usize, usize)> = Vec::new(); // offset, index of the value
    for (length, group) in by_length {
        if group.len() <= 8 {
            found.extend(group.into_iter().filter_map(|i| Some((text.find(values[i])?, i))));
            continue;
        }
        let mut wanted: HashMap<u64, Vec<usize>> = HashMap::new();
        for i in group {
            wanted.entry(hash(values[i].as_bytes())).or_default().push(i);
        }
        let first = (1..length).fold(1u64, |p, _| p.wrapping_mul(BASE)); // the weight of the character that leaves
        let mut rolling = hash(&b[..length]);
        let mut at = 0;
        while !wanted.is_empty() {
            if let Some(candidates) = wanted.get_mut(&rolling) {
                candidates.retain(|&i| {
                    let here = values[i].as_bytes() == &b[at..at + length];
                    if here {
                        found.push((at, i));
                    }
                    !here
                });
                if candidates.is_empty() {
                    wanted.remove(&rolling);
                }
            }
            if at + length == b.len() {
                break;
            }
            rolling = rolling
                .wrapping_sub((u64::from(b[at]) + 1).wrapping_mul(first))
                .wrapping_mul(BASE)
                .wrapping_add(u64::from(b[at + length]) + 1);
            at += 1;
        }
    }
    found.sort_unstable();
    let mut counter = LineCounter::new(text);
    let mut lines = vec![0; values.len()];
    for (offset, i) in found {
        lines[i] = counter.line_of(offset);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordinal_order_is_that_of_utf16() {
        assert_eq!(cmp_ordinal("a", "b"), Ordering::Less);
        assert_eq!(cmp_ordinal("ab", "a"), Ordering::Greater);
        assert_eq!(cmp_ordinal("x\u{FF21}", "x\u{1F600}"), Ordering::Greater);
        assert_eq!(cmp_ordinal("\u{E000}", "\u{10000}"), Ordering::Greater);
        assert_eq!(cmp_ordinal("é", "z"), Ordering::Greater);
        assert_eq!(cmp_ordinal("same", "same"), Ordering::Equal);
    }

    #[test]
    fn finds_the_first_line_of_many_values_at_once() {
        let text: String = (0..200).map(|i| format!("ä{}\n{i} ü", i % 70)).collect();
        let owned: Vec<String> = (0..250).flat_map(|i| [format!("ä{i}"), format!("{i} ü"), format!("\n{i}")]).collect();
        let mut values: Vec<&str> = owned.iter().map(String::as_str).collect();
        values.extend(["", "ä1", "ü"]);
        let expected: Vec<usize> = values
            .iter()
            .map(|v| if v.is_empty() { 0 } else { text.find(v).map_or(0, |at| line_of_offset(&text, at)) })
            .collect();
        assert_eq!(lines_of_first(&text, &values), expected);
        assert_eq!(lines_of_first("", &["a"]), [0]);
    }

    #[test]
    fn trims_like_javascript() {
        assert_eq!(js_trim("\u{FEFF} a \u{3000}"), "a");
        assert_eq!(local_name("http://x/y#z"), "z");
        assert_eq!(local_name("plain"), "plain");
    }

    #[test]
    fn splits_iris_as_jena() {
        fn split(iri: &str) -> (&str, &str) {
            (jena_namespace(iri), jena_local_name(iri))
        }
        assert_eq!(split("http://x/y#z"), ("http://x/y#", "z"));
        assert_eq!(split("http://x/ns#1Subject"), ("http://x/ns#1", "Subject"));
        assert_eq!(split("http://x/ns#Fully%20Specified"), ("http://x/ns#Fully%20", "Specified"));
        assert_eq!(split("http://x/ns#%41bc"), ("http://x/ns#%41", "bc"));
        assert_eq!(split("http://x/ns#\u{dc}ber"), ("http://x/ns#", "\u{dc}ber"));
        assert_eq!(split("http://x/ns#Sub-ject.v2"), ("http://x/ns#", "Sub-ject.v2"));
        assert_eq!(split("http://x/ns#_9"), ("http://x/ns#", "_9"));
        assert_eq!(split("http://x/ns#123"), ("http://x/ns#123", ""));
        assert_eq!(split("http://x/ns/"), ("http://x/ns/", ""));
        assert_eq!(split("http://x/\u{1F600}a"), ("http://x/\u{1F600}", "a"));
        assert_eq!(split("mailto:me"), ("mailto:m", "e"));
        assert_eq!(split(""), ("", ""));
    }
}
