//! XML literals (`rdf:parseType="Literal"`) in the form the reference (Apache Jena) gives them: exclusive XML
//! canonicalization. The RDF/XML parser writes every namespace in scope on the literal's top elements; here each
//! element declares only the namespaces it visibly uses, attributes are sorted, and text and attribute values are
//! escaped as the canonical form escapes them. Comments are lost (the parser drops them).

use std::collections::HashMap;

struct Element {
    name: String,
    /// The namespaces in scope after this element's declarations ("" for the default namespace).
    in_scope: HashMap<String, String>,
    /// The namespaces the output has declared on this element or its ancestors.
    rendered: HashMap<String, String>,
}

/// The canonical form of an XML literal written by the parser; `None` if it cannot be read (then it stays as is).
pub(crate) fn canonical(xml: &str) -> Option<String> {
    let mut out = String::with_capacity(xml.len());
    let mut stack: Vec<Element> = Vec::new();
    let mut i = 0;
    while i < xml.len() {
        let rest = &xml[i..];
        if let Some(after) = rest.strip_prefix("</") {
            let end = after.find('>')?;
            let name = after[..end].trim();
            let open = stack.pop()?;
            if open.name != name {
                return None;
            }
            out.push_str("</");
            out.push_str(name);
            out.push('>');
            i += 2 + end + 1;
        } else if rest.starts_with("<!--") {
            let end = rest.find("-->")?;
            out.push_str(&rest[..end + 3]);
            i += end + 3;
        } else if rest.starts_with("<?") {
            let end = rest.find("?>")?;
            out.push_str(&rest[..end + 2]);
            i += end + 2;
        } else if let Some(cdata) = rest.strip_prefix("<![CDATA[") {
            let end = cdata.find("]]>")?;
            escape_text(&cdata[..end], &mut out);
            i += 9 + end + 3;
        } else if rest.starts_with('<') {
            let (len, name, attributes, empty) = start_tag(rest)?;
            i += len;
            let (in_scope, rendered) = match stack.last() {
                Some(p) => (p.in_scope.clone(), p.rendered.clone()),
                None => (HashMap::new(), HashMap::new()),
            };
            let mut element = Element { name: name.clone(), in_scope, rendered };
            let mut plain: Vec<(String, String, String)> = Vec::new(); // namespace, qualified name, value
            let mut qualified: Vec<(String, String)> = Vec::new();
            for (key, value) in attributes {
                if key == "xmlns" {
                    element.in_scope.insert(String::new(), value);
                } else if let Some(p) = key.strip_prefix("xmlns:") {
                    element.in_scope.insert(p.to_string(), value);
                } else {
                    qualified.push((key, value));
                }
            }
            // the namespaces the element visibly uses: its own, and those of its prefixed attributes
            let mut used: Vec<String> = vec![prefix_of(&name).to_string()];
            for (key, value) in qualified {
                let prefix = prefix_of(&key);
                let ns = if prefix.is_empty() {
                    String::new()
                } else if prefix == "xml" {
                    "http://www.w3.org/XML/1998/namespace".to_string()
                } else {
                    element.in_scope.get(prefix).cloned().unwrap_or_default()
                };
                if !prefix.is_empty() && prefix != "xml" && !used.iter().any(|u| u == prefix) {
                    used.push(prefix.to_string());
                }
                plain.push((ns, key, value));
            }
            let mut declarations: Vec<(String, String)> = Vec::new();
            for prefix in used {
                if prefix == "xml" {
                    continue;
                }
                let ns = element.in_scope.get(&prefix).cloned().unwrap_or_default();
                let shown = element.rendered.get(&prefix).cloned().unwrap_or_default();
                if ns != shown {
                    element.rendered.insert(prefix.clone(), ns.clone());
                    declarations.push((prefix, ns));
                }
            }
            declarations.sort();
            plain.sort_by(|a, b| (&a.0, local_of(&a.1)).cmp(&(&b.0, local_of(&b.1))));
            out.push('<');
            out.push_str(&name);
            for (prefix, ns) in &declarations {
                out.push_str(if prefix.is_empty() { " xmlns" } else { " xmlns:" });
                out.push_str(prefix);
                out.push_str("=\"");
                escape_attribute(ns, &mut out);
                out.push('"');
            }
            for (_, key, value) in &plain {
                out.push(' ');
                out.push_str(key);
                out.push_str("=\"");
                escape_attribute(value, &mut out);
                out.push('"');
            }
            out.push('>');
            if empty {
                out.push_str("</");
                out.push_str(&name);
                out.push('>');
            } else {
                stack.push(element);
            }
        } else {
            let end = rest.find('<').unwrap_or(rest.len());
            escape_text(&unescape(&rest[..end])?, &mut out);
            i += end;
        }
    }
    stack.is_empty().then_some(out)
}

fn prefix_of(name: &str) -> &str {
    name.split_once(':').map_or("", |(p, _)| p)
}

fn local_of(name: &str) -> &str {
    name.split_once(':').map_or(name, |(_, l)| l)
}

/// A start tag at the start of `s`: its length, name, attributes (values unescaped) and whether it is empty.
#[allow(clippy::type_complexity)]
fn start_tag(s: &str) -> Option<(usize, String, Vec<(String, String)>, bool)> {
    let b = s.as_bytes();
    let mut i = 1;
    let name_end = s[i..].find(|c: char| c.is_whitespace() || c == '>' || c == '/')? + i;
    let name = s[i..name_end].to_string();
    i = name_end;
    let mut attributes = Vec::new();
    loop {
        while i < b.len() && (b[i] as char).is_ascii_whitespace() {
            i += 1;
        }
        match b.get(i)? {
            b'>' => return Some((i + 1, name, attributes, false)),
            b'/' if b.get(i + 1) == Some(&b'>') => return Some((i + 2, name, attributes, true)),
            _ => {
                let eq = s[i..].find('=')? + i;
                let key = s[i..eq].trim().to_string();
                let mut j = eq + 1;
                while j < b.len() && (b[j] as char).is_ascii_whitespace() {
                    j += 1;
                }
                let q = *b.get(j)?;
                if q != b'"' && q != b'\'' {
                    return None;
                }
                // the parser writes a value that held the other quote unescaped (a='q"uote' becomes a="q"uote"):
                // a quote that is not followed by white space, '>' or '/' belongs to the value
                let mut close = s[j + 1..].find(q as char)? + j + 1;
                while !matches!(b.get(close + 1), None | Some(b' ' | b'\t' | b'\r' | b'\n' | b'>' | b'/')) {
                    close = s[close + 1..].find(q as char)? + close + 1;
                }
                attributes.push((key, unescape(&s[j + 1..close])?));
                i = close + 1;
            }
        }
    }
}

fn unescape(s: &str) -> Option<String> {
    if !s.contains('&') {
        return Some(s.to_string());
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let semi = rest[at..].find(';')? + at;
        let entity = &rest[at + 1..semi];
        let c = match entity {
            "lt" => '<',
            "gt" => '>',
            "amp" => '&',
            "quot" => '"',
            "apos" => '\'',
            _ => {
                let code = if let Some(h) = entity.strip_prefix("#x").or_else(|| entity.strip_prefix("#X")) {
                    u32::from_str_radix(h, 16).ok()?
                } else {
                    entity.strip_prefix('#')?.parse().ok()?
                };
                char::from_u32(code)?
            }
        };
        out.push(c);
        rest = &rest[semi + 1..];
    }
    out.push_str(rest);
    Some(out)
}

fn escape_text(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\r' => out.push_str("&#xD;"),
            c => out.push(c),
        }
    }
}

fn escape_attribute(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '"' => out.push_str("&quot;"),
            '\t' => out.push_str("&#x9;"),
            '\n' => out.push_str("&#xA;"),
            '\r' => out.push_str("&#xD;"),
            c => out.push(c),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::canonical;

    #[test]
    fn keeps_only_the_namespaces_in_use() {
        let parsed = "<r b=\"2\" a=\"q&quot;uote\" x:c=\"3\" xmlns:rdf=\"http://r#\" xmlns:x=\"http://x.org/ns#\" \
                      xmlns=\"http://default.org/\">t &amp; &quot;q&quot; &apos;a&apos; &lt; &gt; <x:y></x:y><z></z></r> tail";
        assert_eq!(
            canonical(parsed).unwrap(),
            "<r xmlns=\"http://default.org/\" xmlns:x=\"http://x.org/ns#\" a=\"q&quot;uote\" b=\"2\" x:c=\"3\">t &amp; \
             \"q\" 'a' &lt; &gt; <x:y></x:y><z></z></r> tail"
        );
        assert_eq!(canonical("<p xmlns=\"\" xmlns:x=\"http://x\">plain</p>").unwrap(), "<p>plain</p>");
        assert_eq!(canonical("just text &amp; more").unwrap(), "just text &amp; more");
        assert!(canonical("<a>").is_none());
    }
}
