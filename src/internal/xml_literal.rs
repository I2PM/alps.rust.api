//! XML literals (`rdf:parseType="Literal"`) in the form the reference (Apache Jena) gives them: a canonical form in
//! which each element declares only the namespaces it visibly uses, attributes are sorted, text and attribute values
//! are escaped as Jena escapes them, and comments and processing instructions are kept.
//!
//! The RDF/XML parser drops comments and processing instructions from XML literals, so the literals are taken from
//! the source text: [`prepare`] replaces the content of each one with a placeholder before the text is parsed, and
//! [`resolve`] gives the canonical form for a placeholder the parser returns. A literal the scan cannot read (an
//! entity it does not know, for example) is left to the parser, and its value is then canonicalized by
//! [`canonical`].

use std::collections::HashMap;

const RDF_NS: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";

/// Starts and ends a placeholder: characters of the private use area, followed by the literal's number.
const MARK: char = '\u{E000}';
const MARK_END: char = '\u{E001}';

/// RDF/XML text with the content of its XML literals replaced by placeholders, and their canonical forms.
pub(crate) struct Prepared {
    pub text: String,
    literals: Vec<String>,
}

/// Replaces the content of each XML literal in RDF/XML text with a placeholder that keeps its line breaks (so lines
/// stay where they are), and canonicalizes the content from the source.
pub(crate) fn prepare(text: &str) -> Prepared {
    let mut out = String::with_capacity(text.len());
    let mut literals = Vec::new();
    let mut entities: HashMap<String, String> = HashMap::new();
    let mut scopes: Vec<HashMap<String, String>> = vec![default_scope()];
    let mut copied = 0; // text before this offset is in `out`
    let mut i = 0;
    while let Some(k) = text[i..].find('<') {
        i += k;
        let rest = &text[i..];
        if rest.starts_with("<!--") {
            let Some(e) = rest.find("-->") else { break };
            i += e + 3;
        } else if rest.starts_with("<?") {
            let Some(e) = rest.find("?>") else { break };
            i += e + 2;
        } else if rest.starts_with("<![CDATA[") {
            let Some(e) = rest.find("]]>") else { break };
            i += e + 3;
        } else if rest.starts_with("<!") {
            let Some(len) = doctype(rest, &mut entities) else { break };
            i += len;
        } else if rest.starts_with("</") {
            scopes.pop();
            if scopes.is_empty() {
                break;
            }
            i += 2;
        } else {
            let Some((len, name, attributes, empty)) = start_tag(rest, Values::Raw) else { break };
            // values with references the scan does not know stay as written
            let attributes: Vec<(String, String)> = attributes
                .into_iter()
                .map(|(key, value)| {
                    let value = unescape(&value, &entities).unwrap_or(value);
                    (key, value)
                })
                .collect();
            let mut scope = scopes.last().cloned().unwrap_or_default();
            declare(&attributes, &mut scope);
            let literal = attributes.iter().any(|(key, value)| {
                local_of(key) == "parseType"
                    && value == "Literal"
                    && scope.get(prefix_of(key)).is_some_and(|ns| ns == RDF_NS && !prefix_of(key).is_empty())
            });
            let content_start = i + len;
            if !literal {
                if !empty {
                    scopes.push(scope);
                }
                i = content_start;
                continue;
            }
            // the content up to the matching end tag
            let (content_end, after) = if empty {
                (content_start, content_start)
            } else {
                match element_end(text, content_start) {
                    Some(found) => found,
                    None => break,
                }
            };
            let content = &text[content_start..content_end];
            if let Some(canonical) = canonicalize(content, Some(&scope), &entities) {
                let placeholder =
                    format!("{MARK}{}{MARK_END}{}", literals.len(), "\n".repeat(content.matches('\n').count()));
                literals.push(canonical);
                if empty {
                    // <p rdf:parseType="Literal"/> becomes <p rdf:parseType="Literal">placeholder</p>
                    let tag_end = content_start - 2;
                    out.push_str(&text[copied..tag_end]);
                    out.push('>');
                    out.push_str(&placeholder);
                    out.push_str("</");
                    out.push_str(&name);
                    out.push('>');
                } else {
                    out.push_str(&text[copied..content_start]);
                    out.push_str(&placeholder);
                    out.push_str(&text[content_end..after]);
                }
                copied = after;
            }
            i = after;
        }
    }
    out.push_str(&text[copied..]);
    Prepared { text: out, literals }
}

/// The canonical form of an XML literal the parser read from a placeholder of [`prepare`].
pub(crate) fn resolve<'p>(value: &str, prepared: &'p Prepared) -> Option<&'p str> {
    let rest = value.strip_prefix(MARK)?;
    let (number, breaks) = rest.split_once(MARK_END)?;
    if !breaks.chars().all(|c| c == '\n') {
        return None;
    }
    prepared.literals.get(number.parse::<usize>().ok()?).map(String::as_str)
}

/// The namespaces in scope everywhere: only `xml`.
fn default_scope() -> HashMap<String, String> {
    HashMap::from([("xml".to_string(), XML_NS.to_string())])
}

/// Adds the namespace declarations among attributes to a scope.
fn declare(attributes: &[(String, String)], scope: &mut HashMap<String, String>) {
    for (key, value) in attributes {
        if key == "xmlns" {
            scope.insert(String::new(), value.clone());
        } else if let Some(p) = key.strip_prefix("xmlns:") {
            scope.insert(p.to_string(), value.clone());
        }
    }
}

/// A `<!DOCTYPE ...>` (or another declaration) at the start of `s`: its length; the internal entities it declares
/// are added to `entities` (those whose value is plain text).
fn doctype(s: &str, entities: &mut HashMap<String, String>) -> Option<usize> {
    let b = s.as_bytes();
    let mut i = 2;
    let mut quote = None;
    let mut subset = false;
    while i < b.len() {
        match (quote, b[i]) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, b'"' | b'\'') if !subset => quote = Some(b[i]),
            (None, b'[') => subset = true,
            (None, b']') => subset = false,
            (None, b'>') if !subset => break,
            _ => {}
        }
        i += 1;
    }
    if i >= b.len() {
        return None;
    }
    let declaration = &s[..i];
    let mut from = 0;
    while let Some(k) = declaration[from..].find("<!ENTITY") {
        let at = from + k + "<!ENTITY".len();
        from = at;
        let rest = declaration[at..].trim_start();
        if rest.starts_with('%') {
            continue; // a parameter entity
        }
        let name_end = rest.find(|c: char| c.is_whitespace())?;
        let name = &rest[..name_end];
        let value = rest[name_end..].trim_start();
        let Some(q) = value.chars().next().filter(|&c| c == '"' || c == '\'') else { continue };
        let Some(close) = value[1..].find(q) else { continue };
        // character references are replaced where the entity is declared; values with markup or other
        // references are not read (the parser then gives the literal)
        if let Some(text) = unescape(&value[1..=close], &HashMap::new())
            && !text.contains(['<', '&'])
        {
            entities.entry(name.to_string()).or_insert(text);
        }
    }
    Some(i + 1)
}

/// From the start of an element's content: where the content ends and where its end tag ends.
fn element_end(text: &str, from: usize) -> Option<(usize, usize)> {
    let mut depth = 0usize;
    let mut i = from;
    loop {
        i += text[i..].find('<')?;
        let rest = &text[i..];
        if rest.starts_with("<!--") {
            i += rest.find("-->")? + 3;
        } else if rest.starts_with("<?") {
            i += rest.find("?>")? + 2;
        } else if rest.starts_with("<![CDATA[") {
            i += rest.find("]]>")? + 3;
        } else if rest.starts_with("</") {
            let end = i + rest.find('>')? + 1;
            if depth == 0 {
                return Some((i, end));
            }
            depth -= 1;
            i = end;
        } else {
            let (len, _, _, empty) = start_tag(rest, Values::Raw)?;
            if !empty {
                depth += 1;
            }
            i += len;
        }
    }
}

struct Element {
    name: String,
    /// The namespaces in scope after this element's declarations ("" for the default namespace).
    in_scope: HashMap<String, String>,
    /// The namespaces the output has declared on this element or its ancestors.
    rendered: HashMap<String, String>,
}

/// The canonical form of an XML literal written by the parser; `None` if it cannot be read (then it stays as is).
pub(crate) fn canonical(xml: &str) -> Option<String> {
    canonicalize(xml, None, &HashMap::new())
}

/// The canonical form of XML: from the source text if a scope (the namespaces in scope where the literal starts) is
/// given, else as the parser writes it (each top element declares the namespaces in scope).
fn canonicalize(
    xml: &str,
    scope: Option<&HashMap<String, String>>,
    entities: &HashMap<String, String>,
) -> Option<String> {
    let source = scope.is_some();
    // the line breaks of the source as an XML parser reads them
    let normalized;
    let xml = if source && xml.contains('\r') {
        normalized = xml.replace("\r\n", "\n").replace('\r', "\n");
        normalized.as_str()
    } else {
        xml
    };
    let top_scope = scope.cloned().unwrap_or_else(default_scope);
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
        } else if let Some(pi) = rest.strip_prefix("<?") {
            // as Jena writes them: the target, one space and the data
            let end = pi.find("?>")?;
            let body = &pi[..end];
            let target_end = body.find([' ', '\t', '\n', '\r']).unwrap_or(body.len());
            out.push_str("<?");
            out.push_str(&body[..target_end]);
            out.push(' ');
            out.push_str(body[target_end..].trim_start_matches([' ', '\t', '\n', '\r']));
            out.push_str("?>");
            i += 2 + end + 2;
        } else if let Some(cdata) = rest.strip_prefix("<![CDATA[") {
            let end = cdata.find("]]>")?;
            escape_text(&cdata[..end], &mut out);
            i += 9 + end + 3;
        } else if rest.starts_with("<!") {
            return None;
        } else if rest.starts_with('<') {
            let values = if source { Values::Source(entities) } else { Values::Parsed };
            let (len, name, attributes, empty) = start_tag(rest, values)?;
            i += len;
            let (in_scope, rendered) = match stack.last() {
                Some(p) => (p.in_scope.clone(), p.rendered.clone()),
                None => (top_scope.clone(), HashMap::new()),
            };
            let mut element = Element { name: name.clone(), in_scope, rendered };
            declare(&attributes, &mut element.in_scope);
            let qualified = attributes.into_iter().filter(|(key, _)| key != "xmlns" && !key.starts_with("xmlns:"));
            // the namespaces the element visibly uses: its own, and those of its prefixed attributes
            let mut used: Vec<String> = vec![prefix_of(&name).to_string()];
            let mut plain: Vec<(String, String, String)> = Vec::new(); // namespace, qualified name, value
            for (key, value) in qualified {
                let prefix = prefix_of(&key);
                let ns = if prefix.is_empty() {
                    String::new()
                } else {
                    element.in_scope.get(prefix).cloned().unwrap_or_default()
                };
                if !prefix.is_empty() && !used.iter().any(|u| u == prefix) {
                    used.push(prefix.to_string());
                }
                plain.push((ns, key, value));
            }
            let mut declarations: Vec<(String, String)> = Vec::new();
            for prefix in used {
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
            escape_text(&unescape(&rest[..end], entities)?, &mut out);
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

/// How [`start_tag`] reads attribute values.
#[derive(Clone, Copy)]
enum Values<'e> {
    /// As the parser writes them, unescaped.
    Parsed,
    /// From the source, normalized as an XML parser does (white space characters become spaces) and unescaped
    /// with the document's entities.
    Source(&'e HashMap<String, String>),
    /// From the source, normalized but not unescaped.
    Raw,
}

/// A start tag at the start of `s`: its length, name, attributes and whether it is empty.
#[allow(clippy::type_complexity)]
fn start_tag(s: &str, values: Values) -> Option<(usize, String, Vec<(String, String)>, bool)> {
    let source = !matches!(values, Values::Parsed);
    let b = s.as_bytes();
    let mut i = 1;
    let name_end = s[i..].find(|c: char| c.is_whitespace() || c == '>' || c == '/')? + i;
    let name = s[i..name_end].to_string();
    if name.is_empty() {
        return None;
    }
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
                let mut close = s[j + 1..].find(q as char)? + j + 1;
                if !source {
                    // the parser writes a value that held the other quote unescaped (a='q"uote' becomes
                    // a="q"uote"): a quote that is not followed by white space, '>' or '/' belongs to the value
                    while !matches!(b.get(close + 1), None | Some(b' ' | b'\t' | b'\r' | b'\n' | b'>' | b'/')) {
                        close = s[close + 1..].find(q as char)? + close + 1;
                    }
                }
                let raw = &s[j + 1..close];
                let value = match values {
                    Values::Parsed => unescape(raw, &HashMap::new())?,
                    Values::Source(entities) => unescape(&raw.replace(['\t', '\n', '\r'], " "), entities)?,
                    Values::Raw => raw.replace(['\t', '\n', '\r'], " "),
                };
                attributes.push((key, value));
                i = close + 1;
            }
        }
    }
}

fn unescape(s: &str, entities: &HashMap<String, String>) -> Option<String> {
    if !s.contains('&') {
        return Some(s.to_string());
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let semi = rest[at..].find(';')? + at;
        let entity = &rest[at + 1..semi];
        match entity {
            "lt" => out.push('<'),
            "gt" => out.push('>'),
            "amp" => out.push('&'),
            "quot" => out.push('"'),
            "apos" => out.push('\''),
            _ if entity.starts_with('#') => {
                let code = if let Some(h) = entity.strip_prefix("#x") {
                    u32::from_str_radix(h, 16).ok()?
                } else {
                    entity[1..].parse().ok()?
                };
                out.push(char::from_u32(code)?);
            }
            _ => out.push_str(entities.get(entity)?),
        }
        rest = &rest[semi + 1..];
    }
    out.push_str(rest);
    Some(out)
}

/// Text as Jena escapes it in an XML literal.
fn escape_text(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            c => out.push(c),
        }
    }
}

/// An attribute value as Jena escapes it in an XML literal.
fn escape_attribute(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '"' => out.push_str("&quot;"),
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
