//! The layout of a long value's `Debug` text over several lines, as
//! Python's `pprint` lays out a value's `repr` at width 72, so a long
//! counterexample reads as minigun-py shows it.
//!
//! The text is read as brackets (`[]`, `()`, `{}`, and `{ }` around a
//! struct's fields) holding items separated by `, `, skipping string and
//! character literals. A bracket breaks only when its text does not fit
//! in what is left of the line: its items then go one per line, aligned
//! after the opening bracket, the closing bracket after the last item.
//! What is not a bracket never breaks, so a line can be longer than 72
//! characters only where a piece that cannot break is; unlike `pprint`,
//! a long string is not split. Text that does not read as balanced
//! brackets, or nests them deeper than [`DEPTH`], stays on one line.

/// The width a laid out value fits in, as minigun-py's `pprint` call.
pub(crate) const WIDTH: usize = 72;

/// The deepest nesting of brackets laid out: reading and laying out
/// recurse once a bracket, and a deeper value (a long linked list) would
/// overflow a worker thread's stack, where `Debug` itself does not.
const DEPTH: usize = 200;

/// A piece of an item: text that never breaks, or a bracket.
enum Piece<'a> {
    Text(&'a str),
    Group(Group<'a>),
}

/// A bracket and the items in it.
struct Group<'a> {
    /// The opening bracket, with the space after it in `{ ... }`.
    open: &'a str,
    items: Vec<Item<'a>>,
    /// The closing bracket, with the space before it in `{ ... }`.
    close: &'a str,
}

/// An item of a bracket, or the whole text: pieces, and their text on
/// one line.
struct Item<'a> {
    pieces: Vec<Piece<'a>>,
    flat: &'a str,
}

/// The width of `text` in characters, as `pprint` counts it.
fn width(text: &str) -> usize {
    text.chars().count()
}

/// `text` laid out over several lines in [`WIDTH`] columns, or `None`
/// when it stays on one line: it fits, cannot break, or does not read as
/// balanced brackets.
pub(crate) fn layout(text: &str) -> Option<String> {
    if width(text) <= WIDTH {
        return None;
    }
    let (item, _) = item(text, 0, None, 0)?;
    let mut out = String::with_capacity(text.len() * 2);
    lay_item(&item, 0, 0, &mut out);
    out.contains('\n').then_some(out)
}

/// `text` with the items of every brace sorted, for comparing the
/// `Debug` text of values whose maps and sets iterate in an order that
/// varies between processes (`HashMap`, `HashSet`): two such values with
/// the same entries give the same text. A struct's fields are sorted too.
/// Text that does not read as balanced brackets is returned as it is.
pub(crate) fn canonical(text: &str) -> String {
    match item(text, 0, None, 0) {
        Some((item, _)) => {
            let mut out = String::with_capacity(text.len());
            canonical_item(&item, &mut out);
            out
        }
        None => text.to_string(),
    }
}

/// Write the canonical text of `item` to `out`.
fn canonical_item(item: &Item<'_>, out: &mut String) {
    for piece in &item.pieces {
        match piece {
            Piece::Text(text) => out.push_str(text),
            Piece::Group(group) => {
                let mut items: Vec<String> = group
                    .items
                    .iter()
                    .map(|item| {
                        let mut text = String::new();
                        canonical_item(item, &mut text);
                        text
                    })
                    .collect();
                if group.open.starts_with('{') {
                    items.sort();
                }
                out.push_str(group.open);
                out.push_str(&items.join(", "));
                out.push_str(group.close);
            }
        }
    }
}

/// The item of `text` from `start`, up to a `, ` separating it from the
/// next or the closing bracket `close` (`" }"` for a padded brace), or
/// the end when `close` is `None`; and where it ends. `None` when the
/// text does not read as balanced brackets, or nests them `depth` (the
/// brackets around the item) past [`DEPTH`].
fn item<'a>(
    text: &'a str,
    start: usize,
    close: Option<&str>,
    depth: usize,
) -> Option<(Item<'a>, usize)> {
    let bytes = text.as_bytes();
    let mut pieces = Vec::new();
    let mut run = start;
    let mut at = start;
    loop {
        let rest = &text[at..];
        let ends = match close {
            Some(close) => rest.starts_with(close) || rest.starts_with(", "),
            None => rest.is_empty(),
        };
        if ends {
            break;
        }
        match bytes.get(at)? {
            b'"' => at = string_end(bytes, at)?,
            b'\'' => at = char_end(text, at).unwrap_or(at + 1),
            &open @ (b'[' | b'(' | b'{') => {
                if run < at {
                    pieces.push(Piece::Text(&text[run..at]));
                }
                let (group, end) = group(text, at, open, depth + 1)?;
                pieces.push(Piece::Group(group));
                at = end;
                run = at;
            }
            b']' | b')' | b'}' => return None,
            _ => at += text[at..].chars().next()?.len_utf8(),
        }
    }
    if run < at {
        pieces.push(Piece::Text(&text[run..at]));
    }
    Some((
        Item {
            pieces,
            flat: &text[start..at],
        },
        at,
    ))
}

/// The bracket opened by `open` at `start`, the `depth`th around it,
/// and where it ends.
fn group(
    text: &str,
    start: usize,
    open: u8,
    depth: usize,
) -> Option<(Group<'_>, usize)> {
    if depth > DEPTH {
        return None;
    }
    let padded = open == b'{' && text[start + 1..].starts_with(' ');
    // `{ }` holds no item: its space belongs to the closing brace.
    let empty = padded && text[start + 1..].starts_with(" }");
    let (open_len, close) = match open {
        b'[' => (1, "]"),
        b'(' => (1, ")"),
        _ if padded => (if empty { 1 } else { 2 }, " }"),
        _ => (1, "}"),
    };
    let mut items = Vec::new();
    let mut at = start + open_len;
    if !empty && !text[at..].starts_with(close) {
        loop {
            let (next, end) = item(text, at, Some(close), depth)?;
            items.push(next);
            at = end;
            if text[at..].starts_with(", ") {
                at += 2;
            } else {
                break;
            }
        }
    }
    if !text[at..].starts_with(close) {
        return None;
    }
    let end = at + close.len();
    Some((
        Group {
            open: &text[start..start + open_len],
            items,
            close: &text[at..end],
        },
        end,
    ))
}

/// Where the string literal at `start` ends, past its closing quote.
fn string_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut at = start + 1;
    loop {
        match bytes.get(at)? {
            b'"' => return Some(at + 1),
            b'\\' => at += 2,
            _ => at += 1,
        }
    }
}

/// Where the character literal at `start` ends, past its closing quote;
/// `None` when the quote does not open one (`'a'`, `'\n'`, `'\u{e9}'`),
/// and is text.
fn char_end(text: &str, start: usize) -> Option<usize> {
    let rest = &text[start + 1..];
    // One character, escaped or not, or a `\u{...}` escape.
    let inner = match rest.strip_prefix('\\') {
        Some(escaped) if escaped.starts_with("u{") => 2 + escaped.find('}')?,
        Some(escaped) => 1 + escaped.chars().next()?.len_utf8(),
        None => rest.chars().next()?.len_utf8(),
    };
    rest.get(inner..)?
        .starts_with('\'')
        .then_some(start + 1 + inner + 1)
}

/// Lay `item` out from column `column`, with `allowance` columns after
/// it on its last line; the column it ends at. On one line when it
/// fits, else with its last bracket broken (the one before a 1-tuple's
/// trailing comma), as `pprint` breaks a container but never a key.
fn lay_item(
    item: &Item<'_>,
    column: usize,
    allowance: usize,
    out: &mut String,
) -> usize {
    let flat = width(item.flat);
    let breaking = match item.pieces.as_slice() {
        _ if column + flat + allowance <= WIDTH => None,
        [.., Piece::Group(_)] => Some(item.pieces.len() - 1),
        [.., Piece::Group(_), Piece::Text(",")] => Some(item.pieces.len() - 2),
        _ => None,
    };
    let Some(broken) = breaking else {
        out.push_str(item.flat);
        return column + flat;
    };
    let mut column = column;
    for piece in &item.pieces[..broken] {
        column += lay_flat(piece, out);
    }
    let after: usize = item.pieces[broken + 1..]
        .iter()
        .map(|piece| piece_width(piece))
        .sum();
    if let Piece::Group(group) = &item.pieces[broken] {
        column = lay_group(group, column, allowance + after, out);
    }
    for piece in &item.pieces[broken + 1..] {
        column += lay_flat(piece, out);
    }
    column
}

/// Lay `group` out broken from `column`: its items one per line after
/// the opening bracket, the closing bracket after the last; the column it
/// ends at.
fn lay_group(
    group: &Group<'_>,
    column: usize,
    allowance: usize,
    out: &mut String,
) -> usize {
    out.push_str(group.open);
    let inner = column + width(group.open);
    let mut column = inner;
    let last = group.items.len().saturating_sub(1);
    for (index, item) in group.items.iter().enumerate() {
        if index > 0 {
            out.push_str(",\n");
            out.extend(std::iter::repeat_n(' ', inner));
        }
        let after = if index == last {
            allowance + width(group.close)
        } else {
            1
        };
        column = lay_item(item, inner, after, out);
    }
    out.push_str(group.close);
    column + width(group.close)
}

/// Write `piece` on one line; its width.
fn lay_flat(piece: &Piece<'_>, out: &mut String) -> usize {
    match piece {
        Piece::Text(text) => {
            out.push_str(text);
            width(text)
        }
        Piece::Group(group) => {
            out.push_str(group.open);
            let mut total = width(group.open);
            for (index, item) in group.items.iter().enumerate() {
                if index > 0 {
                    out.push_str(", ");
                    total += 2;
                }
                out.push_str(item.flat);
                total += width(item.flat);
            }
            out.push_str(group.close);
            total + width(group.close)
        }
    }
}

/// The width of `piece` on one line.
fn piece_width(piece: &Piece<'_>) -> usize {
    match piece {
        Piece::Text(text) => width(text),
        Piece::Group(group) => {
            width(group.open)
                + group
                    .items
                    .iter()
                    .map(|item| width(item.flat))
                    .sum::<usize>()
                + 2 * group.items.len().saturating_sub(1)
                + width(group.close)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{canonical, layout};
    use std::collections::{HashMap, HashSet};

    #[test]
    fn canonical_text_sorts_braces() {
        assert_eq!(canonical("{3, 1, 2}"), "{1, 2, 3}");
        assert_eq!(
            canonical(r#"{"b": [2, 1], "a": {9, 8}}"#),
            r#"{"a": {8, 9}, "b": [2, 1]}"#
        );
        assert_eq!(canonical("S { b: 1, a: (2, 1) }"), "S { a: (2, 1), b: 1 }");
        assert_eq!(canonical(r#"{"}, ", "a"}"#), r#"{"a", "}, "}"#);
        assert_eq!(canonical("[3, 1]"), "[3, 1]");
        assert_eq!(canonical("{1, ]"), "{1, ]");
        // Equal sets and maps give the same text whatever their order.
        for n in 0..20 {
            let a: HashSet<u32> = (0..n).collect();
            let b: HashSet<u32> = (0..n).rev().collect();
            assert_eq!(
                canonical(&format!("{a:?}")),
                canonical(&format!("{b:?}"))
            );
            let a: HashMap<u32, u32> = (0..n).map(|k| (k, k * 3)).collect();
            let b: HashMap<u32, u32> =
                (0..n).rev().map(|k| (k, k * 3)).collect();
            assert_eq!(
                canonical(&format!("{a:?}")),
                canonical(&format!("{b:?}"))
            );
        }
    }

    /// `text` laid out, or itself when it stays on one line.
    fn laid(text: &str) -> String {
        layout(text).unwrap_or_else(|| text.to_string())
    }

    #[test]
    fn values_are_laid_out_as_pprint_lays_them_out() {
        // pprint's layout of random values, by tools/golden/layout.py.
        let golden = include_str!("golden/layout.txt").replace("\r\n", "\n");
        let mut cases = 0;
        for case in golden.split("---\n").filter(|case| !case.is_empty()) {
            let (flat, expected) =
                case.split_once('\n').expect("a case has two parts");
            assert_eq!(laid(flat), expected.trim_end_matches('\n'), "{flat}");
            cases += 1;
        }
        assert_eq!(cases, 150);
    }

    #[test]
    fn structs_strings_and_chars_are_read_as_rust_writes_them() {
        let fields = format!(
            "Point {{ name: \"a\\\", [b\", tag: '[', xs: [{}] }}",
            ["1000"; 14].join(", ")
        );
        assert_eq!(
            laid(&fields),
            format!(
                "Point {{ name: \"a\\\", [b\",\n        tag: '[',\n        xs: [{}] }}",
                ["1000"; 14].join(",\n             ")
            )
        );
        // A 1-tuple keeps its comma after the broken bracket.
        let single = format!("([{}],)", ["100000"; 12].join(", "));
        assert!(laid(&single).ends_with("100000],)"), "{}", laid(&single));
        assert!(laid(&single).starts_with("([100000,\n  100000,"));
        // A wrapper breaks around its one item.
        let some = format!("Some([{}])", ["100000"; 12].join(", "));
        assert!(laid(&some).starts_with("Some([100000,\n      100000,"));
        // The comma after a 1-tuple's bracket counts in what fits: pprint
        // breaks the inner list, which fits without the comma.
        let inner = "100000, ".repeat(7) + "100, 10, 1";
        assert_eq!(
            laid(&format!("([[{inner}]],)")),
            format!("([[{}]],)", inner.replace(", ", ",\n   "))
        );
        // `{ }` keeps its one space.
        let empty = format!("[{}{{ }}, 1]", "a".repeat(70));
        assert_eq!(laid(&empty), format!("[{}{{ }},\n 1]", "a".repeat(70)));
    }

    #[test]
    fn what_cannot_break_stays_on_one_line() {
        let long = "a".repeat(80);
        assert_eq!(layout(&format!("\"{long}\"")), None);
        assert_eq!(layout(&long), None);
        // Unbalanced brackets, a stray closing one, an open string.
        for text in [
            format!("[{long}"),
            format!("{long}]"),
            format!("[\"{long}]"),
        ] {
            assert_eq!(layout(&text), None, "{text}");
        }
        // Escaped quotes in character literals.
        let quotes =
            format!("['\\'', '\\u{{e9}}', {}]", ["1000000000"; 7].join(", "));
        assert!(
            laid(&quotes).starts_with("['\\'',\n '\\u{e9}',\n"),
            "{}",
            laid(&quotes)
        );
        // A quote and a backslash that open no character literal.
        let stray = format!("[it'\\s, {}, 'x']", ["1000000000"; 7].join(", "));
        assert!(laid(&stray).starts_with("[it'\\s,\n 1000000000,"));
        // A quote that opens no character literal is text.
        let apostrophes =
            format!("[O'Brien, {}]", ["1000000000"; 7].join(", "));
        assert!(laid(&apostrophes).starts_with("[O'Brien,\n 1000000000,"));
        // Up to 72 characters, nothing breaks.
        let fits = format!("[{}]", ["10"; 18].join(", "));
        assert_eq!(fits.len(), 72);
        assert_eq!(layout(&fits), None);
    }

    #[test]
    fn deep_nesting_stays_on_one_line() {
        // On a thread of the default stack, as a worker's: a linked list
        // deeper than the layout reads is shown on one line.
        std::thread::spawn(|| {
            let deep = format!("{}1{}", "[".repeat(10_000), "]".repeat(10_000));
            assert_eq!(layout(&deep), None);
            let shallow = format!(
                "{}{}{}",
                "[".repeat(150),
                ["1000"; 20].join(", "),
                "]".repeat(150)
            );
            assert!(layout(&shallow).is_some());
        })
        .join()
        .expect("no overflow");
    }
}
