//! Helpers that behave like the Java operations the Java port of SiSi uses, so all ports give identical results and
//! messages: number formatting and parsing, whitespace handling, Math.max/min/round and DoubleStream.sum (port of
//! alps.net.api's JavaMath). Rust parses decimals correctly rounded and finds the shortest round-trip digits of a
//! double itself, so the exact arithmetic of the C# port is not needed here.

use std::borrow::Borrow;
use std::collections::HashMap;
use std::hash::Hash;

/// String.trim(): removes characters up to U+0020 at both ends.
pub(crate) fn trim(s: &str) -> &str {
    s.trim_matches(|c: char| c <= ' ')
}

/// s.replaceAll("\\s+", " ") with Java's \s: space, \t, \n, \x0B, \f, \r.
pub(crate) fn collapse_whitespace(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_space = false;
    for c in s.chars() {
        if matches!(c, ' ' | '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r') {
            if !in_space {
                out.push(' ');
                in_space = true;
            }
        } else {
            out.push(c);
            in_space = false;
        }
    }
    out
}

/// Java's toLowerCase(Locale.ROOT).
pub(crate) fn lower(s: &str) -> String {
    s.to_lowercase()
}

/// Double.parseDouble (decimal forms); `None` where Java throws a NumberFormatException.
pub(crate) fn parse_double(text: &str) -> Option<f64> {
    let t = trim(text);
    // ^[+-]?(NaN|Infinity|(([0-9]+\.?[0-9]*|\.[0-9]+)([eE][+-]?[0-9]+)?))[fFdD]?$
    let body = t.strip_suffix(['f', 'F', 'd', 'D']).unwrap_or(t);
    let negative = body.starts_with('-');
    let unsigned = body.strip_prefix(['+', '-']).unwrap_or(body);
    match unsigned {
        "Infinity" => return Some(if negative { f64::NEG_INFINITY } else { f64::INFINITY }),
        "NaN" => return Some(f64::NAN),
        _ => {}
    }
    let b = unsigned.as_bytes();
    let mut i = 0;
    let int_digits = count_digits(b, i);
    i += int_digits;
    let mut frac_digits = 0;
    if b.get(i) == Some(&b'.') {
        i += 1;
        frac_digits = count_digits(b, i);
        i += frac_digits;
    }
    if int_digits == 0 && frac_digits == 0 {
        return None;
    }
    if matches!(b.get(i), Some(b'e' | b'E')) {
        i += 1;
        if matches!(b.get(i), Some(b'+' | b'-')) {
            i += 1;
        }
        let exp_digits = count_digits(b, i);
        if exp_digits == 0 {
            return None;
        }
        i += exp_digits;
    }
    if i != b.len() {
        return None;
    }
    Some(parse_decimal(body))
}

fn count_digits(b: &[u8], from: usize) -> usize {
    b[from.min(b.len())..].iter().take_while(|c| c.is_ascii_digit()).count()
}

/// A decimal number (as the grammar of [`parse_double`] allows, without the suffix) as the nearest double; beyond
/// the range infinity or zero, as in Java.
pub(crate) fn parse_decimal(text: &str) -> f64 {
    // Rust's parser rounds correctly, as Java's; it does not accept "1." followed by an exponent in every version,
    // so a lone point is completed
    let normalized;
    let text = if text.contains(".e") || text.contains(".E") || text.ends_with('.') {
        normalized = text.replace(".e", ".0e").replace(".E", ".0E");
        if normalized.ends_with('.') { &normalized[..normalized.len() - 1] } else { &normalized }
    } else {
        text
    };
    text.parse::<f64>().unwrap_or(f64::NAN)
}

/// The shortest decimal digits of a positive finite double (no trailing zeros) that read back as the same double, the
/// closest to it if several are equally short, and the exponent of the first digit: what JavaScript and Java 19+
/// write.
pub(crate) fn shortest_digits(a: f64) -> (String, i32) {
    let text = format!("{a:e}"); // d.ddde-x, the shortest round-trip digits
    let (mantissa, exponent) = text.split_once('e').unwrap_or((&text, "0"));
    let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
    let digits = digits.trim_end_matches('0');
    let digits = if digits.is_empty() { "0" } else { digits };
    (digits.to_string(), exponent.parse().unwrap_or(0))
}

/// Double.toString(x): the shortest digits that identify x, as 0.875, 1.0, 1.0E-7 or 1.234E7.
pub(crate) fn double_to_string(x: f64) -> String {
    if x.is_nan() {
        return "NaN".to_string();
    }
    if x.is_infinite() {
        return if x > 0.0 { "Infinity" } else { "-Infinity" }.to_string();
    }
    if x == 0.0 {
        return if x.is_sign_negative() { "-0.0" } else { "0.0" }.to_string();
    }
    let a = x.abs();
    let sign = if x < 0.0 { "-" } else { "" };
    if a == f64::from_bits(1) {
        return format!("{sign}4.9E-324"); // Java's special case for the smallest double
    }
    let (digits, exponent) = shortest_digits(a);
    if (1e-3..1e7).contains(&a) {
        let point = exponent + 1; // digits before the decimal point
        let text = if point <= 0 {
            format!("0.{}{digits}", "0".repeat((-point) as usize))
        } else if point as usize >= digits.len() {
            format!("{digits}{}.0", "0".repeat(point as usize - digits.len()))
        } else {
            format!("{}.{}", &digits[..point as usize], &digits[point as usize..])
        };
        return format!("{sign}{text}");
    }
    let rest = if digits.len() > 1 { &digits[1..] } else { "0" };
    format!("{sign}{}.{rest}E{exponent}", &digits[..1])
}

/// String.format(Locale.ROOT, "%.Nf", x): rounds the shortest decimal form half-up.
pub(crate) fn fixed(x: f64, decimals: usize) -> String {
    if x.is_nan() {
        return "NaN".to_string();
    }
    if x.is_infinite() {
        return if x > 0.0 { "Infinity" } else { "-Infinity" }.to_string();
    }
    let sign = if x.is_sign_negative() { "-" } else { "" };
    let a = x.abs();
    let (mut digits, mut int_length) = if a == 0.0 {
        ("0".to_string(), 1usize)
    } else {
        let (d, exponent) = shortest_digits(a);
        let int_length = exponent + 1;
        if int_length < 1 { ("0".repeat((1 - int_length) as usize) + &d, 1) } else { (d, int_length as usize) }
    };
    let keep_length = int_length + decimals;
    if digits.len() <= keep_length {
        digits.push_str(&"0".repeat(keep_length + 1 - digits.len()));
    }
    let mut kept: Vec<u8> = digits.as_bytes()[..keep_length].to_vec();
    if digits.as_bytes()[keep_length] >= b'5' {
        // the first dropped digit is 5 or more: half-up
        let mut k = kept.len();
        loop {
            if k == 0 {
                kept.insert(0, b'1');
                int_length += 1;
                break;
            }
            k -= 1;
            if kept[k] == b'9' {
                kept[k] = b'0';
            } else {
                kept[k] += 1;
                break;
            }
        }
    }
    let kept = String::from_utf8(kept).unwrap_or_default();
    let integer = kept[..int_length].trim_start_matches('0');
    let integer = if integer.is_empty() { "0" } else { integer };
    let fraction = &kept[int_length..];
    if decimals > 0 { format!("{sign}{integer}.{fraction}") } else { format!("{sign}{integer}") }
}

/// `Double.compare(a, b) == 0`: NaN equals NaN.
pub(crate) fn same_double(a: f64, b: f64) -> bool {
    a.to_bits() == b.to_bits() || (a.is_nan() && b.is_nan())
}

/// Math.max: NaN wins.
pub(crate) fn max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        return f64::NAN;
    }
    if a >= b { a } else { b }
}

/// Math.min: NaN wins.
pub(crate) fn min(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        return f64::NAN;
    }
    if a <= b { a } else { b }
}

const LONG_MAX: f64 = 9_223_372_036_854_775_808.0; // 2^63

/// Math.round(double): the closest long, ties toward positive infinity; NaN gives 0, values beyond the long range are
/// clamped.
pub(crate) fn round(x: f64) -> i64 {
    if x.is_nan() {
        return 0;
    }
    if x >= LONG_MAX {
        return i64::MAX;
    }
    if x <= -LONG_MAX {
        return i64::MIN;
    }
    let floor = x.floor();
    let result = if x - floor >= 0.5 { floor + 1.0 } else { floor }; // x - floor is exact
    if result >= LONG_MAX { i64::MAX } else { result as i64 }
}

/// DoubleStream.sum(): Java's compensated summation, which can differ in the last digit from a plain sum.
pub(crate) fn stream_sum(values: impl IntoIterator<Item = f64>) -> f64 {
    let mut total = 0.0;
    let mut compensation = 0.0;
    let mut simple = 0.0;
    for v in values {
        let tmp = v - compensation;
        let velvel = total + tmp;
        compensation = (velvel - total) - tmp;
        total = velvel;
        simple += v;
    }
    let result = total - compensation;
    if result.is_nan() && simple.is_infinite() { simple } else { result }
}

/// A JSON string escaped as alps-sisi's Json.string (Java) and JSON.stringify escape it.
pub(crate) fn json_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0C}' => out.push_str("\\f"),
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

/// A map that keeps the order in which keys were first added, as JavaScript's Map and Java's LinkedHashMap do (the
/// order decides the order of findings and the order of floating-point sums).
#[derive(Debug, Clone)]
pub(crate) struct OrderedMap<K, V> {
    index: HashMap<K, usize>,
    keys: Vec<K>,
    values: Vec<V>,
}

impl<K, V> Default for OrderedMap<K, V> {
    fn default() -> Self {
        OrderedMap { index: HashMap::new(), keys: Vec::new(), values: Vec::new() }
    }
}

impl<K: Hash + Eq + Clone, V> OrderedMap<K, V> {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn len(&self) -> usize {
        self.keys.len()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    pub(crate) fn contains_key(&self, key: &K) -> bool {
        self.index.contains_key(key)
    }

    pub(crate) fn get<Q: Hash + Eq + ?Sized>(&self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
    {
        self.index.get(key).map(|&i| &self.values[i])
    }

    pub(crate) fn get_mut(&mut self, key: &K) -> Option<&mut V> {
        self.index.get(key).map(|&i| &mut self.values[i])
    }

    /// Sets a value; a key already present keeps its place.
    pub(crate) fn set(&mut self, key: K, value: V) {
        if let Some(&i) = self.index.get(&key) {
            self.values[i] = value;
            return;
        }
        self.index.insert(key.clone(), self.keys.len());
        self.keys.push(key);
        self.values.push(value);
    }

    /// The value of a key, added first with `create` if there is none.
    pub(crate) fn get_or_add(&mut self, key: K, create: impl FnOnce() -> V) -> &mut V {
        let i = match self.index.get(&key) {
            Some(&i) => i,
            None => {
                self.set(key, create());
                self.keys.len() - 1
            }
        };
        &mut self.values[i]
    }

    pub(crate) fn keys(&self) -> &[K] {
        &self.keys
    }

    pub(crate) fn values(&self) -> &[V] {
        &self.values
    }

    pub(crate) fn values_mut(&mut self) -> &mut [V] {
        &mut self.values
    }

    pub(crate) fn entries(&self) -> impl Iterator<Item = (&K, &V)> {
        self.keys.iter().zip(self.values.iter())
    }
}

/// A set that keeps the order in which elements were first added.
#[derive(Debug, Clone, Default)]
pub(crate) struct OrderedSet {
    map: OrderedMap<String, ()>,
}

impl OrderedSet {
    pub(crate) fn add(&mut self, item: &str) -> bool {
        if self.map.contains_key(&item.to_string()) {
            return false;
        }
        self.map.set(item.to_string(), ());
        true
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = &String> {
        self.map.keys.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nan_is_the_same_as_nan() {
        assert!(same_double(f64::NAN, -f64::NAN) && same_double(1.5, 1.5));
        assert!(!same_double(0.0, -0.0) && !same_double(1.0, f64::NAN));
    }

    #[test]
    fn formats_numbers_like_java() {
        assert_eq!(double_to_string(0.875), "0.875");
        assert_eq!(double_to_string(1.0), "1.0");
        assert_eq!(double_to_string(1e-7), "1.0E-7");
        assert_eq!(double_to_string(1.234e7), "1.234E7");
        assert_eq!(double_to_string(0.001), "0.001");
        assert_eq!(double_to_string(9999999.0), "9999999.0");
        assert_eq!(double_to_string(0.1 + 0.2), "0.30000000000000004");
        assert_eq!(double_to_string(-0.0), "-0.0");
        assert_eq!(double_to_string(f64::from_bits(1)), "4.9E-324");
        assert_eq!(double_to_string(f64::MAX), "1.7976931348623157E308");
        assert_eq!(double_to_string(2.0 * f64::from_bits(1)), "1.0E-323"); // shortest of a subnormal
        assert_eq!(double_to_string(f64::NAN), "NaN");

        // half-up on the shortest decimal form, as Java's String.format
        assert_eq!(fixed(0.125, 2), "0.13");
        assert_eq!(fixed(1.005, 2), "1.01"); // 1.005 is below 1.005 as a double, but its shortest form is 1.005
        assert_eq!(fixed(9.96, 1), "10.0");
        assert_eq!(fixed(-0.001, 2), "-0.00");
        assert_eq!(fixed(0.0, 4), "0.0000");
        assert_eq!(fixed(99.5, 0), "100");
        assert_eq!(fixed(1e-4, 4), "0.0001");

        assert_eq!(round(2.5), 3);
        assert_eq!(round(-2.5), -2);
        assert_eq!(round(0.49999999999999994), 0);
        assert_eq!(round(1e19), i64::MAX);
        assert_eq!(round(f64::NAN), 0);

        assert_eq!(parse_double(" 1.5d "), Some(1.5));
        assert_eq!(parse_double(".5"), Some(0.5));
        assert_eq!(parse_double("1."), Some(1.0));
        assert_eq!(parse_double("1.e2"), Some(100.0));
        assert_eq!(parse_double("1e400"), Some(f64::INFINITY));
        assert_eq!(parse_double("-Infinity"), Some(f64::NEG_INFINITY));
        assert_eq!(parse_double("1,5"), None);
        assert_eq!(parse_double("0x10"), None);
        assert_eq!(parse_double("."), None);
        assert_eq!(parse_double("1e"), None);
        assert_eq!(parse_double("inf"), None);
        assert_eq!(stream_sum([0.1, 0.2, 0.3, 0.4]), 1.0);
    }

    /// A small random generator (xorshift), so the test needs no crate.
    fn random(seed: &mut u64) -> u64 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        *seed
    }

    #[test]
    fn finds_the_shortest_digits_of_any_double() {
        let mut seed = 42u64;
        let check = |x: f64| {
            let (digits, exponent) = shortest_digits(x);
            assert!(!digits.ends_with('0') || digits == "0", "{x}");
            let rest = if digits.len() > 1 { &digits[1..] } else { "0" };
            let back = format!("{}.{rest}E{exponent}", &digits[..1]);
            assert_eq!(parse_decimal(&back), x, "{x}");
            if digits.len() > 1 {
                // one digit fewer never reads back
                let shorter = format!("{}.{}E{exponent}", &digits[..1], &digits[1..digits.len() - 1]);
                assert_ne!(parse_decimal(&shorter), x, "{x}");
            }
        };
        for _ in 0..100_000 {
            let x = f64::from_bits(random(&mut seed) >> 1);
            if x.is_nan() || x.is_infinite() || x == 0.0 {
                continue;
            }
            check(x);
        }
        for e in -1074..1024 {
            // the powers of two, where the interval is not symmetric
            check(2f64.powi(e));
        }
        // values Java prints in a known way
        assert_eq!(double_to_string(0.002), "0.002");
        assert_eq!(double_to_string(1e23), "1.0E23");
        assert_eq!(double_to_string("9.1886311911106179E+103".parse().unwrap()), "9.188631191110618E103");
        assert_eq!(double_to_string(2e-3), "0.002");
        assert_eq!(double_to_string(1e7), "1.0E7");
        assert_eq!(double_to_string(123456.789), "123456.789");
        assert_eq!(double_to_string(-1.5e-5), "-1.5E-5");
    }

    #[test]
    fn parses_decimals_exactly() {
        // hard cases for parsers, with the doubles Java's Double.parseDouble gives
        assert_eq!(parse_decimal("9007199254740993"), 9007199254740992.0); // a tie: to even
        assert_eq!(parse_decimal("9007199254740995"), 9007199254740996.0);
        assert_eq!(parse_decimal("0.1"), 0.1);
        assert_eq!(parse_decimal("2.2250738585072014e-308"), f64::from_bits(0x0010000000000000));
        assert_eq!(parse_decimal("2.2250738585072011e-308"), f64::from_bits(0x000FFFFFFFFFFFFF));
        assert_eq!(parse_decimal("4.9e-324"), f64::from_bits(1));
        assert_eq!(parse_decimal("2.4703282292062327e-324"), 0.0); // just below half the smallest: zero
        assert_eq!(parse_decimal("2.4703282292062328e-324"), f64::from_bits(1));
        assert_eq!(parse_decimal("1e400"), f64::INFINITY);
        assert_eq!(parse_decimal("1.7976931348623157e308"), f64::MAX);
        assert_eq!(parse_decimal("1.7976931348623159e308"), f64::INFINITY); // rounds beyond the range
        assert_eq!(parse_decimal("1e-400"), 0.0);
        assert_eq!(parse_decimal(&format!("1.{}1", "0".repeat(1000))), 1.0);
        assert_eq!(parse_decimal("-2.5"), -2.5);
        assert_eq!(parse_decimal("+12.3e1"), 123.0);
        assert_eq!(parse_decimal(".5"), 0.5);
        assert_eq!(parse_decimal("1e99999999999999999999"), f64::INFINITY);
        assert_eq!(parse_decimal("1e-99999999999999999999"), 0.0);
    }

    #[test]
    fn quotes_json_like_java() {
        assert_eq!(json_quote("a\"b\\c\n\u{1}"), "\"a\\\"b\\\\c\\n\\u0001\"");
        assert_eq!(json_quote("\u{8}\u{c}\r\t\u{1f}é€😀"), "\"\\b\\f\\r\\t\\u001fé€😀\"");
    }

    #[test]
    fn trims_and_collapses_like_java() {
        assert_eq!(trim("\u{1} a b\t\n"), "a b");
        assert_eq!(trim("\u{a0}a\u{a0}"), "\u{a0}a\u{a0}");
        assert_eq!(collapse_whitespace("a \t\n b\u{a0}c"), "a b\u{a0}c");
        assert_eq!(lower("ÄBC"), "äbc");
    }
}
