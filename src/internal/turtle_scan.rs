//! A light scan of Turtle and N-Triples text before parsing, for what the reference (Apache Jena) does differently
//! from the parser's modes: Jena accepts IRIs with characters such as `{`, `|` or `[` (the parser's lenient mode does
//! too), but refuses raw white space in IRIs and line breaks in short strings (the lenient mode accepts them). And
//! Jena names the line of an invalid literal from its parser's warning: the line where the literal starts.

/// A string literal of the text: the line it starts on, its value (escapes resolved) and whether a datatype follows.
pub(crate) struct StringToken {
    pub line: usize,
    pub value: String,
    pub typed: bool,
}

/// Scans the text; an error for what Jena refuses to read.
pub(crate) fn scan(text: &str) -> Result<Vec<StringToken>, String> {
    let b = text.as_bytes();
    let mut tokens = Vec::new();
    let mut line = 1;
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'\n' => {
                line += 1;
                i += 1;
            }
            b'#' => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            b'<' => {
                if b.get(i + 1) == Some(&b'<') {
                    i += 2; // a triple term or quoted triple, not an IRI
                    continue;
                }
                let start = i;
                i += 1;
                while i < b.len() && b[i] != b'>' {
                    if b[i] <= 0x20 {
                        return Err(format!("Bad character in IRI (line {line}): {}", describe(b[i])));
                    }
                    i += 1;
                }
                if i >= b.len() {
                    return Err(format!("Unterminated IRI (line {})", line_at(text, start)));
                }
                i += 1;
            }
            q @ (b'"' | b'\'') => {
                let start_line = line;
                let long = b.get(i + 1) == Some(&q) && b.get(i + 2) == Some(&q);
                i += if long { 3 } else { 1 };
                let mut value = String::new();
                let mut seg = i;
                loop {
                    if i >= b.len() {
                        return Err(format!("Unterminated string (line {start_line})"));
                    }
                    let c = b[i];
                    if c == b'\\' {
                        value.push_str(&text[seg..i]);
                        let (len, ch) = escape(&text[i..]);
                        match ch {
                            Some(ch) => value.push(ch),
                            None => value.push_str(&text[i..i + len]),
                        }
                        i += len;
                        seg = i;
                        continue;
                    }
                    if c == q && (!long || (b.get(i + 1) == Some(&q) && b.get(i + 2) == Some(&q))) {
                        value.push_str(&text[seg..i]);
                        i += if long { 3 } else { 1 };
                        break;
                    }
                    if c == b'\n' || c == b'\r' {
                        if !long {
                            return Err(format!("Line break in a string (line {line})"));
                        }
                        if c == b'\n' {
                            line += 1;
                        }
                    }
                    i += 1;
                }
                // a long string may end in further quotes that belong to it ("""a"""" is a"): rare, ignored
                let mut k = i;
                while k < b.len() && matches!(b[k], b' ' | b'\t' | b'\r' | b'\n') {
                    k += 1;
                }
                let typed = b.get(k) == Some(&b'^') && b.get(k + 1) == Some(&b'^');
                tokens.push(StringToken { line: start_line, value, typed });
            }
            _ => i += 1,
        }
    }
    Ok(tokens)
}

fn describe(c: u8) -> String {
    match c {
        b' ' => "space".to_string(),
        b'\n' => "line break".to_string(),
        b'\t' => "tab".to_string(),
        c => format!("U+{c:04X}"),
    }
}

fn line_at(text: &str, offset: usize) -> usize {
    crate::internal::text::line_of_offset(text, offset)
}

/// An escape sequence at the start of `s` (which starts with a backslash): its length and its character (`None`
/// for one the parser will refuse).
fn escape(s: &str) -> (usize, Option<char>) {
    let b = s.as_bytes();
    let hex = |n: usize| -> (usize, Option<char>) {
        match s.get(2..2 + n).and_then(|h| u32::from_str_radix(h, 16).ok()) {
            Some(code) => (2 + n, char::from_u32(code)),
            None => (2.min(s.len()), None),
        }
    };
    match b.get(1) {
        Some(b't') => (2, Some('\t')),
        Some(b'b') => (2, Some('\u{8}')),
        Some(b'n') => (2, Some('\n')),
        Some(b'r') => (2, Some('\r')),
        Some(b'f') => (2, Some('\u{C}')),
        Some(b'"') => (2, Some('"')),
        Some(b'\'') => (2, Some('\'')),
        Some(b'\\') => (2, Some('\\')),
        Some(b'u') => hex(4),
        Some(b'U') => hex(8),
        Some(_) => (1 + s[1..].chars().next().map_or(0, char::len_utf8), None),
        None => (1, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_strings_and_refuses_what_jena_refuses() {
        let t =
            scan("# \"no\"\n<http://x/a{b}> <p> \"x\"^^<d> ;\n <q> \"\"\"multi\nline\"\"\" , 'a\\u00e4' .").unwrap();
        assert_eq!(t.len(), 3);
        assert_eq!((t[0].line, t[0].value.as_str(), t[0].typed), (2, "x", true));
        assert_eq!((t[1].line, t[1].value.as_str(), t[1].typed), (3, "multi\nline", false));
        assert_eq!(t[2].value, "aä");
        assert!(scan("<http://x/a b> <p> <o> .").is_err());
        assert!(scan("<a> <p> \"line\nbreak\" .").is_err());
        assert!(scan("<a> <p> <<( <a> <b> <c> )>> .").is_ok());
    }
}
