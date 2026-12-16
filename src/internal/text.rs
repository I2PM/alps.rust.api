//! String helpers that behave like their counterparts in the other PASS libraries: JavaScript's white space and
//! trimming, and the ordinal (UTF-16) string order of Java, C# and JavaScript.

use std::cmp::Ordering;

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
    fn trims_like_javascript() {
        assert_eq!(js_trim("\u{FEFF} a \u{3000}"), "a");
        assert_eq!(local_name("http://x/y#z"), "z");
        assert_eq!(local_name("plain"), "plain");
    }
}
