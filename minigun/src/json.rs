//! JSON, as minigun's reports and regressions files write and read it:
//! values whose objects keep their keys in order, written as Python's
//! `json.dumps(value, indent=2)` writes them, and read back strictly.

use std::collections::BTreeSet;
use std::fmt::Write as _;

/// A JSON value, its objects' keys in the order given.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Json {
    Null,
    Bool(bool),
    Int(u64),
    /// An integer outside `u64`'s range, as written: negative or large.
    /// Read from JSON, or built by [`Json::signed`] for negative values.
    BigInt(String),
    Float(f64),
    Str(String),
    Array(Vec<Json>),
    Object(Vec<(String, Json)>),
}

impl Json {
    pub(crate) fn count(count: usize) -> Json {
        Json::Int(u64::try_from(count).expect("a count fits in a u64"))
    }

    /// A signed integer: non-negative values as [`Json::Int`], negative ones
    /// as [`Json::BigInt`] (matching how [`parse`] reads them back).
    pub(crate) fn signed(value: i64) -> Json {
        u64::try_from(value)
            .map_or_else(|_| Json::BigInt(value.to_string()), Json::Int)
    }

    /// The value as a single-line JSON string with no extra whitespace or
    /// embedded newlines, suitable for line-delimited IPC frames. Floats must
    /// be finite to produce RFC 8259 JSON readable by [`parse`].
    pub(crate) fn compact(&self) -> String {
        let mut text = String::new();
        self.write_formatted(&mut text, None);
        text
    }

    /// The value written as a document: as Python's
    /// `json.dumps(value, indent=2)`, with a final newline.
    pub(crate) fn document(&self) -> String {
        let mut text = String::new();
        self.write(&mut text, 0);
        text.push('\n');
        text
    }

    /// Write the value as Python's `json.dumps(value, indent=2)` does,
    /// at nesting `depth`.
    pub(crate) fn write(&self, out: &mut String, depth: usize) {
        self.write_formatted(out, Some(depth));
    }

    /// Write the value either compactly (`depth = None`) or indented at
    /// `depth = Some(d)`, keeping scalar encoding identical between both.
    fn write_formatted(&self, out: &mut String, depth: Option<usize>) {
        match self {
            Json::Null => out.push_str("null"),
            Json::Bool(value) => {
                out.push_str(if *value { "true" } else { "false" });
            }
            Json::BigInt(text) => out.push_str(text),
            Json::Int(value) => {
                let _ = write!(out, "{value}");
            }
            Json::Float(value) => out.push_str(&float_text(*value)),
            Json::Str(text) => write_string(out, text),
            Json::Array(items) if items.is_empty() => out.push_str("[]"),
            Json::Object(entries) if entries.is_empty() => out.push_str("{}"),
            Json::Array(items) => {
                out.push('[');
                let child_depth = depth.map(|d| d + 1);
                for (index, item) in items.iter().enumerate() {
                    if index > 0 {
                        out.push(',');
                    }
                    if let Some(d) = child_depth {
                        newline(out, d);
                    }
                    item.write_formatted(out, child_depth);
                }
                if let Some(d) = depth {
                    newline(out, d);
                }
                out.push(']');
            }
            Json::Object(entries) => {
                out.push('{');
                let child_depth = depth.map(|d| d + 1);
                for (index, (key, value)) in entries.iter().enumerate() {
                    if index > 0 {
                        out.push(',');
                    }
                    if let Some(d) = child_depth {
                        newline(out, d);
                    }
                    write_string(out, key);
                    out.push_str(if depth.is_some() { ": " } else { ":" });
                    value.write_formatted(out, child_depth);
                }
                if let Some(d) = depth {
                    newline(out, d);
                }
                out.push('}');
            }
        }
    }
}

/// The distinct keys of a JSON object's entries.
pub(crate) fn keys(entries: &[(String, Json)]) -> BTreeSet<&str> {
    entries.iter().map(|(key, _)| key.as_str()).collect()
}

/// Look up the first value for `key` in a JSON object's entries.
pub(crate) fn get<'a>(
    entries: &'a [(String, Json)],
    key: &str,
) -> Option<&'a Json> {
    entries
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value)
}

fn newline(out: &mut String, depth: usize) {
    out.push('\n');
    for _ in 0..depth {
        out.push_str("  ");
    }
}

/// A JSON string, ASCII only, as Python's `json.dumps` writes it: every
/// character outside `' '..='~'` escaped, by its UTF-16 code units.
pub(crate) fn write_string(out: &mut String, text: &str) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            ' '..='~' => out.push(c),
            _ => {
                let mut units = [0; 2];
                for unit in c.encode_utf16(&mut units) {
                    let _ = write!(out, "\\u{unit:04x}");
                }
            }
        }
    }
    out.push('"');
}

/// A float as Python's `repr` writes it: the shortest text that reads
/// back as the same value, with a signed exponent of at least two digits.
/// Where two shortest texts are equally close, above about 1e12, Rust
/// rounds the last digit up and Python to even; the report's durations
/// and fractions never come near.
pub(crate) fn float_text(value: f64) -> String {
    if value.is_nan() {
        return "NaN".to_string();
    }
    if value.is_infinite() {
        return if value > 0.0 { "Infinity" } else { "-Infinity" }.to_string();
    }
    // Rust's Debug and Python's repr switch to an exponent at the same
    // magnitudes, below 1e-4 and from 1e16.
    let text = format!("{value:?}");
    match text.split_once('e') {
        Some((mantissa, exponent)) => {
            let (sign, digits) = exponent
                .strip_prefix('-')
                .map_or(("+", exponent), |digits| ("-", digits));
            format!("{mantissa}e{sign}{digits:0>2}")
        }
        None => text,
    }
}

/// The deepest nesting [`parse`] reads, so a hostile file cannot
/// overflow the stack.
const DEPTH: usize = 200;

/// `text` read as one JSON value (RFC 8259), its objects' keys in the
/// order written. Integers that fit a `u64` read as [`Json::Int`], other
/// integers as [`Json::BigInt`], other numbers as [`Json::Float`].
///
/// # Errors
///
/// What is not JSON, at which line and column: a syntax error, a
/// duplicate key, a lone surrogate, a number too large for an `f64`,
/// nesting deeper than 200, or text after the value.
pub(crate) fn parse(text: &str) -> Result<Json, String> {
    let mut reader = Reader { text, at: 0 };
    let value = reader.value(0)?;
    reader.skip_space();
    if reader.at < text.len() {
        return Err(reader.error("text after the value"));
    }
    Ok(value)
}

/// A position in the text being read.
struct Reader<'a> {
    text: &'a str,
    at: usize,
}

impl Reader<'_> {
    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.at).copied()
    }

    fn error(&self, what: &str) -> String {
        let before = &self.text[..self.at];
        let line = before.matches('\n').count() + 1;
        let start = before.rfind('\n').map_or(0, |at| at + 1);
        let column = before[start..].chars().count() + 1;
        format!("{what} at line {line}, column {column}")
    }

    fn skip_space(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.at += 1;
        }
    }

    fn expect(&mut self, byte: u8) -> Result<(), String> {
        if self.peek() == Some(byte) {
            self.at += 1;
            Ok(())
        } else {
            Err(self.error(&format!("expected '{}'", char::from(byte))))
        }
    }

    fn value(&mut self, depth: usize) -> Result<Json, String> {
        self.skip_space();
        match self.peek() {
            None => Err(self.error("unexpected end of the text")),
            Some(b'{' | b'[') if depth >= DEPTH => {
                Err(self.error(&format!("nesting deeper than {DEPTH}")))
            }
            Some(b'{') => self.object(depth),
            Some(b'[') => self.array(depth),
            Some(b'"') => self.string().map(Json::Str),
            Some(b't') => self.literal("true", Json::Bool(true)),
            Some(b'f') => self.literal("false", Json::Bool(false)),
            Some(b'n') => self.literal("null", Json::Null),
            Some(b'-' | b'0'..=b'9') => self.number(),
            Some(_) => Err(self.error("unexpected character")),
        }
    }

    fn literal(&mut self, word: &str, value: Json) -> Result<Json, String> {
        if self.text[self.at..].starts_with(word) {
            self.at += word.len();
            Ok(value)
        } else {
            Err(self.error("unexpected character"))
        }
    }

    fn object(&mut self, depth: usize) -> Result<Json, String> {
        self.at += 1;
        let mut entries: Vec<(String, Json)> = Vec::new();
        self.skip_space();
        if self.peek() == Some(b'}') {
            self.at += 1;
            return Ok(Json::Object(entries));
        }
        loop {
            self.skip_space();
            let at = self.at;
            if self.peek() != Some(b'"') {
                return Err(self.error("expected a key"));
            }
            let key = self.string()?;
            if entries.iter().any(|(seen, _)| *seen == key) {
                self.at = at;
                return Err(self.error(&format!("duplicate key {key:?}")));
            }
            self.skip_space();
            self.expect(b':')?;
            let value = self.value(depth + 1)?;
            entries.push((key, value));
            self.skip_space();
            match self.peek() {
                Some(b',') => self.at += 1,
                Some(b'}') => {
                    self.at += 1;
                    return Ok(Json::Object(entries));
                }
                _ => return Err(self.error("expected ',' or '}'")),
            }
        }
    }

    fn array(&mut self, depth: usize) -> Result<Json, String> {
        self.at += 1;
        let mut items = Vec::new();
        self.skip_space();
        if self.peek() == Some(b']') {
            self.at += 1;
            return Ok(Json::Array(items));
        }
        loop {
            items.push(self.value(depth + 1)?);
            self.skip_space();
            match self.peek() {
                Some(b',') => self.at += 1,
                Some(b']') => {
                    self.at += 1;
                    return Ok(Json::Array(items));
                }
                _ => return Err(self.error("expected ',' or ']'")),
            }
        }
    }

    fn digits(&mut self) -> usize {
        let start = self.at;
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.at += 1;
        }
        self.at - start
    }

    fn number(&mut self) -> Result<Json, String> {
        let start = self.at;
        let negative = self.peek() == Some(b'-');
        if negative {
            self.at += 1;
        }
        match self.peek() {
            Some(b'0') => self.at += 1,
            Some(b'1'..=b'9') => {
                self.digits();
            }
            _ => return Err(self.error("expected a digit")),
        }
        let mut integer = true;
        if self.peek() == Some(b'.') {
            integer = false;
            self.at += 1;
            if self.digits() == 0 {
                return Err(self.error("expected a digit"));
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            integer = false;
            self.at += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.at += 1;
            }
            if self.digits() == 0 {
                return Err(self.error("expected a digit"));
            }
        }
        let text = &self.text[start..self.at];
        if integer {
            return Ok(text
                .parse::<u64>()
                .map_or_else(|_| Json::BigInt(text.to_string()), Json::Int));
        }
        let value: f64 = text.parse().expect("JSON number syntax reads");
        if value.is_infinite() {
            self.at = start;
            return Err(self.error("number out of range"));
        }
        Ok(Json::Float(value))
    }

    /// A string, from its opening quote.
    fn string(&mut self) -> Result<String, String> {
        self.at += 1;
        let mut out = String::new();
        loop {
            let Some(c) = self.text[self.at..].chars().next() else {
                return Err(self.error("unterminated string"));
            };
            match c {
                '"' => {
                    self.at += 1;
                    return Ok(out);
                }
                '\\' => {
                    self.at += 1;
                    out.push(self.escape()?);
                }
                '\u{0}'..='\u{1f}' => {
                    return Err(self.error("control character in a string"));
                }
                _ => {
                    self.at += c.len_utf8();
                    out.push(c);
                }
            }
        }
    }

    /// The character an escape stands for, after its backslash.
    fn escape(&mut self) -> Result<char, String> {
        let c = match self.peek() {
            Some(b'"') => '"',
            Some(b'\\') => '\\',
            Some(b'/') => '/',
            Some(b'b') => '\u{8}',
            Some(b'f') => '\u{c}',
            Some(b'n') => '\n',
            Some(b'r') => '\r',
            Some(b't') => '\t',
            Some(b'u') => {
                self.at += 1;
                return self.unicode();
            }
            None => return Err(self.error("unterminated string")),
            _ => return Err(self.error("unknown escape")),
        };
        self.at += 1;
        Ok(c)
    }

    /// The character of a `\\u` escape, after its `u`, and of the low
    /// surrogate's escape that must follow a high surrogate.
    fn unicode(&mut self) -> Result<char, String> {
        let start = self.at - 2;
        let high = self.hex()?;
        let code = if (0xd800..0xdc00).contains(&high) {
            if !self.text[self.at..].starts_with("\\u") {
                self.at = start;
                return Err(self.error("lone surrogate"));
            }
            self.at += 2;
            let low = self.hex()?;
            if !(0xdc00..0xe000).contains(&low) {
                self.at = start;
                return Err(self.error("lone surrogate"));
            }
            0x10000 + ((high - 0xd800) << 10) + (low - 0xdc00)
        } else {
            high
        };
        char::from_u32(code).ok_or_else(|| {
            self.at = start;
            self.error("lone surrogate")
        })
    }

    fn hex(&mut self) -> Result<u32, String> {
        let digits = self.text.get(self.at..self.at + 4).unwrap_or("");
        if digits.len() == 4 && digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            self.at += 4;
            Ok(u32::from_str_radix(digits, 16).expect("four hex digits"))
        } else {
            Err(self.error("expected four hex digits"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Json, parse};
    use crate::generate::{
        Generator, bools, bounded_vecs, char_range, choice, constant, floats,
        ints, tuples, vecs,
    };
    use crate::{check, prop};

    /// Any text, from all of Unicode.
    fn texts() -> Generator<String> {
        vecs(char_range('\0', char::MAX))
            .map(|cs: Vec<char>| cs.into_iter().collect())
    }

    /// JSON values nested at most `depth` deep, objects with distinct
    /// keys, floats finite.
    fn values(depth: usize) -> Generator<Json> {
        let scalars = choice(vec![
            bools().map(Json::Bool),
            ints::<u64>().map(Json::Int),
            ints::<i64>().map(Json::signed),
            floats::<f64>().map(Json::Float),
            texts().map(Json::Str),
            constant(Json::Null),
        ]);
        if depth == 0 {
            return scalars;
        }
        let arrays = bounded_vecs(0, 4, values(depth - 1)).map(Json::Array);
        let objects = bounded_vecs(0, 4, tuples((texts(), values(depth - 1))))
            .map(|entries: Vec<(String, Json)>| {
                let mut kept: Vec<(String, Json)> = Vec::new();
                for (key, value) in entries {
                    if !kept.iter().any(|(seen, _)| *seen == key) {
                        kept.push((key, value));
                    }
                }
                Json::Object(kept)
            });
        choice(vec![scalars, arrays, objects])
    }

    #[test]
    fn written_values_read_back() {
        check(prop(
            "a written value reads back",
            values(3),
            |value: Json| {
                let compact = value.compact();
                !compact.contains('\n')
                    && !compact.contains('\r')
                    && parse(&value.document()) == Ok(value.clone())
                    && parse(&compact) == Ok(value)
            },
        ));
    }

    #[test]
    fn signed_integers_round_trip() {
        for value in [i64::MIN, -1_073_741_819, -1, 0, 1, 42, i64::MAX] {
            let encoded = Json::signed(value);
            let compact = encoded.compact();
            assert_eq!(parse(&compact), Ok(encoded), "{value}");
        }
    }

    #[test]
    fn pretty_document_indents_nested_containers_and_keeps_empty_compact() {
        let nested = Json::Object(vec![(
            "outer".into(),
            Json::Array(vec![
                Json::Object(vec![(
                    "k".into(),
                    Json::Array(vec![Json::Int(1)]),
                )]),
                Json::Array(Vec::new()),
                Json::Object(Vec::new()),
            ]),
        )]);
        assert_eq!(
            nested.document(),
            "{\n  \"outer\": [\n    {\n      \"k\": [\n        1\n      ]\n    },\n    [],\n    {}\n  ]\n}\n"
        );
    }

    #[test]
    fn compact_and_pretty_agree_on_scalars() {
        let scalars = choice(vec![
            constant(Json::Null),
            bools().map(Json::Bool),
            ints::<u64>().map(Json::Int),
            ints::<i64>().map(Json::signed),
            floats::<f64>().map(Json::Float),
            texts().map(Json::Str),
        ]);
        check(prop(
            "compact and pretty writers format scalars identically",
            scalars,
            |value: Json| {
                let compact = value.compact();
                let mut pretty = String::new();
                value.write(&mut pretty, 2);
                compact == pretty && value.document() == format!("{compact}\n")
            },
        ));
    }

    #[test]
    fn errors_name_the_place() {
        let cases = [
            ("", "unexpected end of the text at line 1, column 1"),
            ("[1,]", "unexpected character at line 1, column 4"),
            (
                "{\"a\": 1,\n \"a\": 2}",
                "duplicate key \"a\" at line 2, column 2",
            ),
            ("[1] x", "text after the value at line 1, column 5"),
            ("\"\\ud800\"", "lone surrogate at line 1, column 2"),
            ("\"\\udc00\"", "lone surrogate at line 1, column 2"),
            (
                "\"a\nb\"",
                "control character in a string at line 1, column 3",
            ),
            ("01", "text after the value at line 1, column 2"),
            ("1.", "expected a digit at line 1, column 3"),
            ("-", "expected a digit at line 1, column 2"),
            ("NaN", "unexpected character at line 1, column 1"),
            ("{1: 2}", "expected a key at line 1, column 2"),
            ("\"\\x\"", "unknown escape at line 1, column 3"),
            ("\"abc", "unterminated string at line 1, column 5"),
            ("\"\\", "unterminated string at line 1, column 3"),
            ("[1e400]", "number out of range at line 1, column 2"),
        ];
        for (text, error) in cases {
            assert_eq!(parse(text), Err(error.to_string()), "{text:?}");
        }
        let deep = "[".repeat(201) + &"]".repeat(201);
        assert_eq!(
            parse(&deep),
            Err("nesting deeper than 200 at line 1, column 201".to_string())
        );
        assert!(parse(&("[".repeat(200) + &"]".repeat(200))).is_ok());
    }

    #[test]
    fn numbers_read_as_integers_or_floats() {
        let cases = [
            ("0", Json::Int(0)),
            ("18446744073709551615", Json::Int(u64::MAX)),
            (
                "18446744073709551616",
                Json::BigInt("18446744073709551616".to_string()),
            ),
            ("-1", Json::BigInt("-1".to_string())),
            ("-0", Json::BigInt("-0".to_string())),
            ("1.5e2", Json::Float(150.0)),
            ("2E-1", Json::Float(0.2)),
        ];
        for (text, value) in cases {
            assert_eq!(parse(text), Ok(value), "{text}");
        }
        assert_eq!(
            parse(" \"\\ud83d\\ude00\\/\\b\" "),
            Ok(Json::Str("\u{1f600}/\u{8}".to_string()))
        );
    }

    #[test]
    fn object_helpers_lookup_and_list_keys() {
        let empty: Vec<(String, Json)> = Vec::new();
        assert!(super::keys(&empty).is_empty());
        assert_eq!(super::get(&empty, "a"), None);

        let entries = vec![
            ("a".into(), Json::Int(1)),
            ("b".into(), Json::Bool(true)),
            ("a".into(), Json::Int(2)),
        ];
        assert_eq!(
            super::keys(&entries),
            std::collections::BTreeSet::from(["a", "b"])
        );
        assert_eq!(super::get(&entries, "a"), Some(&Json::Int(1)));
        assert_eq!(super::get(&entries, "b"), Some(&Json::Bool(true)));
        assert_eq!(super::get(&entries, "c"), None);
    }
}
