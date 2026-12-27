//! Finds literals that do not match their datatype (port of alps.java.api's LiteralCheck, through alps.typescript.api
//! and alps.net.api). Such values are kept unchanged and only reported, because applications that compute with them
//! would fail.

use std::collections::HashMap;

use crate::internal::text::{cmp_ordinal, lines_of_first};
use crate::issues::{LoadIssue, LoadIssueKind};
use crate::term::{RDF_LANG_STRING, RdfTerm, RdfTriple, XSD_STRING};

const XSD: &str = "http://www.w3.org/2001/XMLSchema#";

/// A cursor over ASCII text, for the patterns of the datatypes.
struct Cur<'a> {
    s: &'a [u8],
    i: usize,
}

impl Cur<'_> {
    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }

    fn at(&self, k: usize) -> Option<u8> {
        self.s.get(self.i + k).copied()
    }

    fn eat(&mut self, b: u8) -> bool {
        if self.peek() == Some(b) {
            self.i += 1;
            true
        } else {
            false
        }
    }

    fn eat_any(&mut self, set: &[u8]) -> bool {
        match self.peek() {
            Some(b) if set.contains(&b) => {
                self.i += 1;
                true
            }
            _ => false,
        }
    }

    fn digits(&mut self) -> usize {
        let n = self.s[self.i..].iter().take_while(|b| b.is_ascii_digit()).count();
        self.i += n;
        n
    }

    fn digit_in(&mut self, lo: u8, hi: u8) -> bool {
        match self.peek() {
            Some(b) if (lo..=hi).contains(&b) => {
                self.i += 1;
                true
            }
            _ => false,
        }
    }

    fn end(&self) -> bool {
        self.i == self.s.len()
    }
}

fn is_digit(b: Option<u8>) -> bool {
    b.is_some_and(|b| b.is_ascii_digit())
}

/// Whether ASCII digits are at most 2,147,483,647 by value: Jena's limit for the years, months, days, hours and
/// minutes of a duration (FORMAT.md in alps.conformance).
fn within_int(digits: &[u8]) -> bool {
    let start = digits.iter().position(|&b| b != b'0').unwrap_or(digits.len());
    let significant = &digits[start..];
    significant.len() < 10 || (significant.len() == 10 && significant <= b"2147483647".as_slice())
}

/// `^-?P(?=[0-9]|T[0-9])` + date part with the given designators + optional `T(?=[0-9])(H)?(M)?(S)?` + end.
fn duration(value: &str, date_designators: &[u8], time: bool) -> bool {
    let mut c = Cur { s: value.as_bytes(), i: 0 };
    c.eat(b'-');
    if !c.eat(b'P') {
        return false;
    }
    let lookahead_ok = is_digit(c.peek()) || (time && c.peek() == Some(b'T') && is_digit(c.at(1)));
    if !lookahead_ok {
        return false;
    }
    // [0-9]+Y, [0-9]+M, [0-9]+D, each optional, in this order
    let mut next = 0;
    while is_digit(c.peek()) {
        let save = c.i;
        c.digits();
        let Some(d) = c.peek() else {
            c.i = save;
            break;
        };
        match date_designators[next..].iter().position(|&x| x == d) {
            Some(k) => {
                if !within_int(&c.s[save..c.i]) {
                    return false;
                }
                next += k + 1;
                c.i += 1;
            }
            None => {
                c.i = save;
                break;
            }
        }
    }
    if time && c.peek() == Some(b'T') && is_digit(c.at(1)) {
        c.i += 1;
        let designators = *b"HMS";
        let mut next = 0;
        while is_digit(c.peek()) {
            let save = c.i;
            c.digits();
            if c.peek() == Some(b'.') && is_digit(c.at(1)) && designators[next..].contains(&b'S') {
                // a fraction only before S
                c.i += 1;
                c.digits();
                if c.eat(b'S') {
                    next = 3;
                    continue;
                }
                c.i = save;
                break;
            }
            let Some(d) = c.peek() else {
                c.i = save;
                break;
            };
            match designators[next..].iter().position(|&x| x == d) {
                Some(k) => {
                    if d != b'S' && !within_int(&c.s[save..c.i]) {
                        return false; // hours and minutes have the limit, seconds not
                    }
                    next += k + 1;
                    c.i += 1;
                }
                None => {
                    c.i = save;
                    break;
                }
            }
        }
    }
    c.end()
}

/// `[+-]?([0-9]+(\.[0-9]*)?|\.[0-9]+)` from the cursor; false if there is none.
fn decimal_part(c: &mut Cur<'_>) -> bool {
    c.eat_any(b"+-");
    if c.digits() > 0 {
        if c.eat(b'.') {
            c.digits();
        }
        true
    } else {
        c.eat(b'.') && c.digits() > 0
    }
}

fn decimal(value: &str) -> bool {
    let mut c = Cur { s: value.as_bytes(), i: 0 };
    decimal_part(&mut c) && c.end()
}

/// `^([+-]?([0-9]+(\.[0-9]*)?|\.[0-9]+)([eE][+-]?[0-9]+)?|[+-]?INF|NaN)$`
fn float(value: &str) -> bool {
    if matches!(value, "INF" | "+INF" | "-INF" | "NaN") {
        return true;
    }
    let mut c = Cur { s: value.as_bytes(), i: 0 };
    if !decimal_part(&mut c) {
        return false;
    }
    if c.eat_any(b"eE") {
        c.eat_any(b"+-");
        if c.digits() == 0 {
            return false;
        }
    }
    c.end()
}

/// `-?([1-9][0-9]{3,}|0[0-9]{3})`
fn year(c: &mut Cur<'_>) -> bool {
    c.eat(b'-');
    match c.peek() {
        Some(b'0') => {
            let start = c.i;
            c.i += 1;
            for _ in 0..3 {
                if !c.digit_in(b'0', b'9') {
                    c.i = start;
                    return false;
                }
            }
            true
        }
        Some(b'1'..=b'9') => c.digits() >= 4,
        _ => false,
    }
}

/// `year-(0[1-9]|1[0-2])-(0[1-9]|[12][0-9]|3[01])`
fn date(c: &mut Cur<'_>) -> bool {
    if !year(c) || !c.eat(b'-') {
        return false;
    }
    let month = matches!((c.peek(), c.at(1)), (Some(b'0'), Some(b'1'..=b'9')) | (Some(b'1'), Some(b'0'..=b'2')));
    if !month {
        return false;
    }
    c.i += 2;
    if !c.eat(b'-') {
        return false;
    }
    let day = matches!(
        (c.peek(), c.at(1)),
        (Some(b'0'), Some(b'1'..=b'9')) | (Some(b'1' | b'2'), Some(b'0'..=b'9')) | (Some(b'3'), Some(b'0' | b'1'))
    );
    if day {
        c.i += 2;
    }
    day
}

/// `(([01][0-9]|2[0-3]):[0-5][0-9]:[0-5][0-9](\.[0-9]+)?|24:00:00(\.0+)?)`
fn time(c: &mut Cur<'_>) -> bool {
    let rest = &c.s[c.i..];
    if rest.starts_with(b"24:00:00") {
        c.i += 8;
        if c.peek() == Some(b'.') && c.at(1) == Some(b'0') {
            c.i += 1;
            while c.peek() == Some(b'0') {
                c.i += 1;
            }
        }
        return true;
    }
    let hour = matches!((c.peek(), c.at(1)), (Some(b'0' | b'1'), Some(b'0'..=b'9')) | (Some(b'2'), Some(b'0'..=b'3')));
    if !hour {
        return false;
    }
    c.i += 2;
    for _ in 0..2 {
        if !c.eat(b':') || !c.digit_in(b'0', b'5') || !c.digit_in(b'0', b'9') {
            return false;
        }
    }
    if c.peek() == Some(b'.') && is_digit(c.at(1)) {
        c.i += 1;
        c.digits();
    }
    true
}

/// `(Z|[+-](0[0-9]|1[0-3]):[0-5][0-9]|[+-]14:00)?` and the end.
fn timezone_and_end(c: &mut Cur<'_>) -> bool {
    if c.end() {
        return true;
    }
    if c.eat(b'Z') {
        return c.end();
    }
    if !c.eat_any(b"+-") {
        return false;
    }
    let rest = &c.s[c.i..];
    if rest == b"14:00" {
        return true;
    }
    let hour = matches!((c.peek(), c.at(1)), (Some(b'0'), Some(b'0'..=b'9')) | (Some(b'1'), Some(b'0'..=b'3')));
    if !hour {
        return false;
    }
    c.i += 2;
    c.eat(b':') && c.digit_in(b'0', b'5') && c.digit_in(b'0', b'9') && c.end()
}

fn matches_pattern(datatype: &str, value: &str) -> Option<bool> {
    let local = datatype.strip_prefix(XSD)?;
    let mut c = Cur { s: value.as_bytes(), i: 0 };
    Some(match local {
        "duration" => duration(value, b"YMD", true),
        "dayTimeDuration" => duration(value, b"D", true),
        "yearMonthDuration" => duration(value, b"YM", false),
        "decimal" => decimal(value),
        "double" | "float" => float(value),
        "boolean" => matches!(value, "true" | "false" | "1" | "0"),
        "dateTime" => date(&mut c) && c.eat(b'T') && time(&mut c) && timezone_and_end(&mut c),
        "date" => date(&mut c) && timezone_and_end(&mut c),
        "time" => time(&mut c) && timezone_and_end(&mut c),
        "gYear" => year(&mut c) && timezone_and_end(&mut c),
        _ => return None,
    })
}

/// Integer types with their inclusive bounds (`None`: unbounded).
fn integer_bounds(datatype: &str) -> Option<(Option<i128>, Option<i128>)> {
    let local = datatype.strip_prefix(XSD)?;
    Some(match local {
        "integer" => (None, None),
        "nonNegativeInteger" => (Some(0), None),
        "positiveInteger" => (Some(1), None),
        "nonPositiveInteger" => (None, Some(0)),
        "negativeInteger" => (None, Some(-1)),
        "long" => (Some(i128::from(i64::MIN)), Some(i128::from(i64::MAX))),
        "int" => (Some(i128::from(i32::MIN)), Some(i128::from(i32::MAX))),
        "short" => (Some(i128::from(i16::MIN)), Some(i128::from(i16::MAX))),
        "byte" => (Some(i128::from(i8::MIN)), Some(i128::from(i8::MAX))),
        "unsignedLong" => (Some(0), Some(i128::from(u64::MAX))),
        "unsignedInt" => (Some(0), Some(i128::from(u32::MAX))),
        "unsignedShort" => (Some(0), Some(i128::from(u16::MAX))),
        "unsignedByte" => (Some(0), Some(i128::from(u8::MAX))),
        _ => return None,
    })
}

/// Whether an integer text (`[+-]?[0-9]+`) is within the bounds, for numbers of any size.
fn integer_within(value: &str, bounds: (Option<i128>, Option<i128>)) -> bool {
    let (negative, digits) = match value.as_bytes()[0] {
        b'-' => (true, &value[1..]),
        b'+' => (false, &value[1..]),
        _ => (false, value),
    };
    let digits = digits.trim_start_matches('0');
    if digits.len() > 30 {
        // beyond every bound: only the sign matters, for the unbounded side
        let ok_min = bounds.0.is_none() || !negative;
        let ok_max = bounds.1.is_none() || negative;
        return ok_min && ok_max;
    }
    let magnitude: i128 = if digits.is_empty() { 0 } else { digits.parse().unwrap_or(0) };
    let n = if negative { -magnitude } else { magnitude };
    bounds.0.is_none_or(|min| n >= min) && bounds.1.is_none_or(|max| n <= max)
}

/// Whether a literal's lexical form is valid for its datatype (datatypes the check does not know are valid).
pub(crate) fn is_valid(literal: &RdfTerm) -> bool {
    let datatype = literal.datatype();
    if datatype.is_empty() || datatype == XSD_STRING || datatype == RDF_LANG_STRING {
        return true;
    }
    let value = literal.value();
    if let Some(bounds) = integer_bounds(datatype) {
        let body = value.strip_prefix(['+', '-']).unwrap_or(value);
        if body.is_empty() || !body.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        return integer_within(value, bounds);
    }
    // durations: spaces, tabs, line feeds and carriage returns at either end, as Jena
    let checked = if datatype.ends_with("uration") { value.trim_matches([' ', '\t', '\n', '\r']) } else { value };
    matches_pattern(datatype, checked).unwrap_or(true)
}

struct Found {
    value: String,
    datatype: String,
    property: String,
    element: String,
    count: usize,
}

/// One issue per distinct (value, datatype), ordered by line. The line of a value is the one the parser named
/// (`literal_lines`), else that of its first occurrence in the source text.
pub(crate) fn check(
    triples: &[RdfTriple],
    literal_lines: &HashMap<String, usize>,
    source_text: Option<&str>,
) -> Vec<LoadIssue> {
    let mut found: HashMap<(String, String), usize> = HashMap::new();
    let mut entries: Vec<Found> = Vec::new();
    for q in triples {
        if !q.object.is_literal() || is_valid(&q.object) {
            continue;
        }
        let element = if q.subject.is_iri() { format!("<{}>", q.subject.value()) } else { "a blank node".to_string() };
        let key = (q.object.value().to_string(), q.object.datatype().to_string());
        match found.get(&key) {
            None => {
                found.insert(key, entries.len());
                entries.push(Found {
                    value: q.object.value().to_string(),
                    datatype: q.object.datatype().to_string(),
                    property: local_name(q.predicate.value()).to_string(),
                    element,
                    count: 1,
                });
            }
            Some(&i) => {
                let entry = &mut entries[i];
                if cmp_ordinal(&element, &entry.element).is_lt() {
                    // name the same element whatever order the graph lists statements in
                    entry.property = local_name(q.predicate.value()).to_string();
                    entry.element = element;
                }
                entry.count += 1;
            }
        }
    }
    // a search only for the values without a line from the parser
    let searched: Vec<&str> =
        entries.iter().map(|f| f.value.as_str()).filter(|v| !literal_lines.contains_key(*v)).collect();
    let searched: HashMap<String, usize> =
        searched.iter().map(ToString::to_string).zip(lines_of_first(source_text.unwrap_or(""), &searched)).collect();
    let mut issues: Vec<(usize, LoadIssue)> = entries
        .into_iter()
        .enumerate()
        .map(|(i, f)| {
            let detail = format!("for {} in {} of {}", short_name(&f.datatype), f.property, f.element);
            let line = literal_lines.get(&f.value).or_else(|| searched.get(&f.value)).copied().unwrap_or(0);
            (i, LoadIssue::new(LoadIssueKind::LiteralInvalid, line, f.value, String::new(), f.count, detail))
        })
        .collect();
    let line_key = |l: usize| if l == 0 { 1_000_000_000 } else { l };
    issues.sort_by(|(i, a), (j, b)| {
        line_key(a.line())
            .cmp(&line_key(b.line()))
            .then_with(|| cmp_ordinal(a.original(), b.original()))
            .then_with(|| i.cmp(j))
    });
    issues.into_iter().map(|(_, issue)| issue).collect()
}

fn short_name(datatype: &str) -> String {
    match datatype.strip_prefix(XSD) {
        Some(local) => format!("xsd:{local}"),
        None => format!("<{datatype}>"),
    }
}

/// The property's local name as Jena gives it (`Property.getLocalName`).
fn local_name(iri: &str) -> &str {
    crate::internal::text::jena_local_name(iri)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(value: &str, local: &str) -> bool {
        is_valid(&RdfTerm::literal(value, Some(&format!("{XSD}{local}"))))
    }

    #[test]
    fn checks_durations() {
        for v in ["PT10M", "P1D", "P1DT2H", "-PT1.5S", "PT0S", " PT2H30M "] {
            assert!(ok(v, "dayTimeDuration"), "{v}");
        }
        for v in ["P1DT", "PT", "P", "PT1.5H", "P1Y", "PT5", "PT1S2M", "P1H"] {
            assert!(!ok(v, "dayTimeDuration"), "{v}");
        }
        assert!(ok("P1Y2M3DT4H5M6.5S", "duration"));
        assert!(ok("P2M", "duration"));
        assert!(!ok("P1M1Y", "duration"));
        assert!(ok("P1Y2M", "yearMonthDuration"));
        assert!(!ok("PT1H", "yearMonthDuration"));
    }

    #[test]
    fn checks_numbers_dates_and_integers() {
        assert!(ok("1.5", "decimal") && ok(".5", "decimal") && ok("5.", "decimal") && !ok("1e5", "decimal"));
        assert!(ok("1e5", "double") && ok("-INF", "float") && ok("NaN", "double") && !ok("nan", "double"));
        assert!(ok("2024-02-30T24:00:00.000Z", "dateTime") && !ok("2024-13-01T00:00:00", "dateTime"));
        assert!(ok("2024-01-01+14:00", "date") && !ok("2024-01-01+14:01", "date"));
        assert!(ok("12:30:00.5-05:30", "time") && ok("0001", "gYear") && !ok("001", "gYear"));
        assert!(ok("+0", "nonNegativeInteger") && ok("-0", "nonNegativeInteger") && !ok("-1", "nonNegativeInteger"));
        assert!(ok("255", "unsignedByte") && !ok("256", "unsignedByte") && !ok("1.0", "int"));
        assert!(ok("123456789012345678901234567890123456789", "integer"));
        assert!(!ok("123456789012345678901234567890123456789", "long"));
        assert!(ok("true", "boolean") && !ok("yes", "boolean"));
        assert!(ok("anything", "anyURI"));
    }
}
