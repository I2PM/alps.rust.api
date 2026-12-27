//! A minimal XML reader for the SimpleSim response definitions of interface subjects (port of alps.net.api's MiniXml,
//! itself a port of alps.typescript.api's src/sisi/xml.ts, so the libraries accept the same texts and word their
//! messages alike): elements, attributes, text, character and the predefined entity references, CDATA sections,
//! comments and processing instructions. Document type declarations are not read (the caller refuses them).
//! Positions in messages count UTF-16 code units, as in the other libraries.

use crate::internal::limits::MAX_NESTING;

/// An element: its tag name and its children (elements and text).
#[derive(Debug, Clone)]
pub(crate) struct XmlNode {
    pub(crate) name: String,
    pub(crate) children: Vec<XmlChild>,
}

#[derive(Debug, Clone)]
pub(crate) enum XmlChild {
    Element(XmlNode),
    Text(String),
}

impl XmlNode {
    /// All text inside the element, in document order.
    pub(crate) fn text(&self) -> String {
        let mut out = String::new();
        for c in &self.children {
            match c {
                XmlChild::Element(n) => out.push_str(&n.text()),
                XmlChild::Text(t) => out.push_str(t),
            }
        }
        out
    }

    /// The element children.
    pub(crate) fn elements(&self) -> Vec<&XmlNode> {
        self.children
            .iter()
            .filter_map(|c| match c {
                XmlChild::Element(n) => Some(n),
                XmlChild::Text(_) => None,
            })
            .collect()
    }

    /// The tag name without its prefix.
    pub(crate) fn local_name(&self) -> &str {
        match self.name.find(':') {
            Some(i) => &self.name[i + 1..],
            None => &self.name,
        }
    }
}

struct Reader {
    text: Vec<u16>,
    i: usize,
    depth: usize,
}

type Parsed<T> = Result<T, String>;

/// Parses a document and returns its root element, or the message of what is not well-formed.
pub(crate) fn parse(text: &str) -> Parsed<XmlNode> {
    let mut r = Reader { text: text.encode_utf16().collect(), i: 0, depth: 0 };
    r.misc()?;
    if r.i >= r.text.len() {
        return Err(r.fail("no element found"));
    }
    let root = r.element()?;
    r.misc()?;
    if r.i < r.text.len() {
        return Err(r.fail("junk after document element"));
    }
    Ok(root)
}

fn is_name_start(c: u16) -> bool {
    (b'A' as u16..=b'Z' as u16).contains(&c)
        || (b'a' as u16..=b'z' as u16).contains(&c)
        || c == b'_' as u16
        || c == b':' as u16
        || c >= 0xC0
}

fn is_name_char(c: u16) -> bool {
    is_name_start(c) || c == b'-' as u16 || (b'0' as u16..=b'9' as u16).contains(&c) || c == b'.' as u16 || c == 0xB7
}

impl Reader {
    fn fail(&self, what: &str) -> String {
        let before = &self.text[..self.i.min(self.text.len())];
        let line = 1 + before.iter().filter(|&&c| c == b'\n' as u16).count();
        let last_newline = before.iter().rposition(|&c| c == b'\n' as u16).map_or(0, |p| p + 1);
        let column = self.i - last_newline;
        format!("{what}: line {line}, column {column}")
    }

    fn at(&self, s: &str) -> bool {
        let s: Vec<u16> = s.encode_utf16().collect();
        self.text.len() >= self.i + s.len() && self.text[self.i..self.i + s.len()] == s[..]
    }

    fn current(&self) -> u16 {
        self.text.get(self.i).copied().unwrap_or(0)
    }

    fn index_of(&self, s: &str, from: usize) -> Option<usize> {
        let s: Vec<u16> = s.encode_utf16().collect();
        if from > self.text.len() {
            return None;
        }
        self.text[from..].windows(s.len()).position(|w| w == &s[..]).map(|p| p + from)
    }

    fn string(&self, from: usize, to: usize) -> String {
        String::from_utf16_lossy(&self.text[from..to])
    }

    fn name(&mut self) -> Parsed<String> {
        if self.i >= self.text.len() || !is_name_start(self.text[self.i]) {
            return Err(self.fail("not well-formed (invalid token)"));
        }
        let start = self.i;
        self.i += 1;
        while self.i < self.text.len() && is_name_char(self.text[self.i]) {
            self.i += 1;
        }
        Ok(self.string(start, self.i))
    }

    fn spaces(&mut self) {
        while self.i < self.text.len() && matches!(self.text[self.i], 0x20 | 0x09 | 0x0D | 0x0A) {
            self.i += 1;
        }
    }

    fn decode(&self, raw: &[u16]) -> Parsed<String> {
        let mut out: Vec<u16> = Vec::with_capacity(raw.len());
        let mut p = 0;
        while p < raw.len() {
            let Some(amp) = raw[p..].iter().position(|&c| c == b'&' as u16).map(|x| x + p) else {
                out.extend_from_slice(&raw[p..]);
                break;
            };
            out.extend_from_slice(&raw[p..amp]);
            let mut end = amp + 1;
            while end < raw.len() && ![b';' as u16, b'&' as u16, b'<' as u16].contains(&raw[end]) {
                end += 1;
            }
            if end >= raw.len() || raw[end] != b';' as u16 {
                return Err(self.fail("not well-formed (invalid token)"));
            }
            let reference = String::from_utf16_lossy(&raw[amp + 1..end]);
            if let Some(hex) = reference.strip_prefix("#x") {
                out.extend(code_point(hex, 16)?);
            } else if let Some(dec) = reference.strip_prefix('#') {
                out.extend(code_point(dec, 10)?);
            } else {
                let c = match reference.as_str() {
                    "lt" => '<',
                    "gt" => '>',
                    "amp" => '&',
                    "quot" => '"',
                    "apos" => '\'',
                    _ => return Err(self.fail(&format!("undefined entity &{reference};"))),
                };
                out.push(c as u16);
            }
            p = end + 1;
        }
        Ok(String::from_utf16_lossy(&out))
    }

    /// Skips comments, processing instructions and white space outside the root element.
    fn misc(&mut self) -> Parsed<()> {
        loop {
            self.spaces();
            if self.at("<?") {
                let Some(end) = self.index_of("?>", self.i + 2) else { return Err(self.fail("unclosed token")) };
                self.i = end + 2;
            } else if self.at("<!--") {
                let Some(end) = self.index_of("-->", self.i + 4) else { return Err(self.fail("unclosed token")) };
                self.i = end + 3;
            } else {
                return Ok(());
            }
        }
    }

    fn element(&mut self) -> Parsed<XmlNode> {
        if self.current() != b'<' as u16 || self.i >= self.text.len() {
            return Err(self.fail("syntax error"));
        }
        // elements are read (and later their text collected) recursively; response definitions have three levels
        if self.depth == MAX_NESTING {
            return Err(self.fail(&format!("nested more than {MAX_NESTING} levels deep")));
        }
        self.depth += 1;
        let element = self.open_element();
        self.depth -= 1;
        element
    }

    fn open_element(&mut self) -> Parsed<XmlNode> {
        self.i += 1;
        let tag = self.name()?;
        loop {
            self.spaces();
            if self.at("/>") {
                self.i += 2;
                return Ok(XmlNode { name: tag, children: Vec::new() });
            }
            if self.i < self.text.len() && self.text[self.i] == b'>' as u16 {
                self.i += 1;
                break;
            }
            self.name()?;
            self.spaces();
            if self.i >= self.text.len() || self.text[self.i] != b'=' as u16 {
                return Err(self.fail("not well-formed (invalid token)"));
            }
            self.i += 1;
            self.spaces();
            let quote = self.current();
            if self.i >= self.text.len() || (quote != b'"' as u16 && quote != b'\'' as u16) {
                return Err(self.fail("not well-formed (invalid token)"));
            }
            let Some(end) = self.text[self.i + 1..].iter().position(|&c| c == quote).map(|p| p + self.i + 1) else {
                return Err(self.fail("unclosed token"));
            };
            let raw = self.text[self.i + 1..end].to_vec();
            self.decode(&raw)?;
            self.i = end + 1;
        }
        let mut children = Vec::new();
        loop {
            if self.i >= self.text.len() {
                return Err(self.fail("no element found"));
            }
            if self.at("</") {
                self.i += 2;
                let closing = self.name()?;
                if closing != tag {
                    return Err(self.fail("mismatched tag"));
                }
                self.spaces();
                if self.i >= self.text.len() || self.text[self.i] != b'>' as u16 {
                    return Err(self.fail("not well-formed (invalid token)"));
                }
                self.i += 1;
                return Ok(XmlNode { name: tag, children });
            }
            if self.at("<!--") {
                let Some(end) = self.index_of("-->", self.i + 4) else { return Err(self.fail("unclosed token")) };
                self.i = end + 3;
            } else if self.at("<![CDATA[") {
                let Some(end) = self.index_of("]]>", self.i + 9) else {
                    return Err(self.fail("unclosed CDATA section"));
                };
                children.push(XmlChild::Text(self.string(self.i + 9, end)));
                self.i = end + 3;
            } else if self.at("<?") {
                let Some(end) = self.index_of("?>", self.i + 2) else { return Err(self.fail("unclosed token")) };
                self.i = end + 2;
            } else if self.text[self.i] == b'<' as u16 {
                children.push(XmlChild::Element(self.element()?));
            } else {
                let end =
                    self.text[self.i..].iter().position(|&c| c == b'<' as u16).map_or(self.text.len(), |p| p + self.i);
                let raw = self.text[self.i..end].to_vec();
                children.push(XmlChild::Text(self.decode(&raw)?));
                self.i = end;
            }
        }
    }
}

/// String.fromCodePoint(parseInt(digits, radix)) of JavaScript: leading valid digits count.
fn code_point(digits: &str, radix: u32) -> Parsed<Vec<u16>> {
    let mut value: u64 = 0;
    let mut any = false;
    for c in digits.encode_utf16() {
        let d = match c {
            0x30..=0x39 => u32::from(c - 0x30),
            0x61..=0x7A => u32::from(c - 0x61 + 10),
            0x41..=0x5A => u32::from(c - 0x41 + 10),
            _ => 99,
        };
        if d >= radix {
            break;
        }
        any = true;
        value = value * u64::from(radix) + u64::from(d);
        if value > 0x10FFFF {
            break;
        }
    }
    if !any {
        return Err("Invalid code point NaN".to_string());
    }
    if value > 0x10FFFF {
        return Err(format!("Invalid code point {value}"));
    }
    Ok(match char::from_u32(value as u32) {
        Some(c) => c.encode_utf16(&mut [0; 2]).to_vec(),
        None => vec![value as u16], // JavaScript allows lone surrogates
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_elements_text_and_references() {
        let root =
            parse("<?xml version=\"1.0\"?><!-- c --><a:r x='1'><b>x &amp; &#x41;&#66;</b><![CDATA[<y>]]><c/></a:r>")
                .unwrap();
        assert_eq!(root.local_name(), "r");
        assert_eq!(root.elements().len(), 2);
        assert_eq!(root.text(), "x & AB<y>");
        assert_eq!(parse("<r><a></r>").unwrap_err(), "mismatched tag: line 1, column 9");
        assert_eq!(parse("<r>\n<a>&foo;</a></r>").unwrap_err(), "undefined entity &foo;: line 2, column 3");
        assert_eq!(parse("").unwrap_err(), "no element found: line 1, column 0");
        assert_eq!(parse("<r/>x").unwrap_err(), "junk after document element: line 1, column 4");
        assert_eq!(parse("<r>&#xZZ;</r>").unwrap_err(), "Invalid code point NaN");
    }
}
