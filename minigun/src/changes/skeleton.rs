//! Rust lexer and body-stripping skeletonizer for classifying `.rs` edits.

#[derive(Clone, Debug, PartialEq, Eq)]
enum Tok {
    Ident(String),
    Punct(char),
    Other(String),
}

enum Scan<T> {
    NoMatch,
    Matched(T),
    Unclosed,
}

/// Produce a canonical token string of `source` with comments stripped and
/// runtime `fn` bodies replaced by `{}`.
pub(super) fn skeleton(source: &str) -> Option<String> {
    let tokens = tokenize(source)?;
    if !delimiters_balanced(&tokens) {
        return None;
    }
    let mut out = String::new();
    emit_items(&tokens, 0, tokens.len(), &mut out)?;
    Some(out)
}

/// Tokenize Rust source enough to strip comments and skip balanced delimiters
/// accurately.
fn tokenize(source: &str) -> Option<Vec<Tok>> {
    let bytes = source.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut tokens = Vec::new();

    while i < len {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        match skip_comment(bytes, i) {
            Scan::Matched(next) => {
                i = next;
                continue;
            }
            Scan::Unclosed => return None,
            Scan::NoMatch => {}
        }
        match try_raw_string(bytes, i) {
            Scan::Matched(end) => {
                tokens.push(Tok::Other(source[i..end].to_string()));
                i = end;
                continue;
            }
            Scan::Unclosed => return None,
            Scan::NoMatch => {}
        }
        match scan_literal_or_ident(source, bytes, i) {
            Scan::Matched((tok, next)) => {
                tokens.push(tok);
                i = next;
                continue;
            }
            Scan::Unclosed => return None,
            Scan::NoMatch => {}
        }
        let ch = source[i..].chars().next()?;
        i += ch.len_utf8();
        tokens.push(Tok::Punct(ch));
    }
    Some(tokens)
}

/// Skip a `//` line comment or nested `/* ... */` block comment starting at
/// `start`.
fn skip_comment(bytes: &[u8], start: usize) -> Scan<usize> {
    let len = bytes.len();
    if bytes[start] != b'/' || start + 1 >= len {
        return Scan::NoMatch;
    }
    if bytes[start + 1] == b'/' {
        let mut i = start + 2;
        while i < len && bytes[i] != b'\n' {
            i += 1;
        }
        return Scan::Matched(i);
    }
    if bytes[start + 1] == b'*' {
        let mut i = start + 2;
        let mut depth = 1usize;
        while i < len && depth > 0 {
            if bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
                depth += 1;
                i += 2;
            } else if bytes[i] == b'*' && i + 1 < len && bytes[i + 1] == b'/' {
                depth -= 1;
                i += 2;
            } else {
                i += 1;
            }
        }
        return if depth == 0 {
            Scan::Matched(i)
        } else {
            Scan::Unclosed
        };
    }
    Scan::NoMatch
}

/// Scan a string literal (`"`, `b"`, `c"`), byte char (`b'...'`), char literal
/// or lifetime (`'...'`), raw identifier (`r#ident`), or regular identifier.
fn scan_literal_or_ident(
    source: &str,
    bytes: &[u8],
    start: usize,
) -> Scan<(Tok, usize)> {
    let len = bytes.len();
    let b = bytes[start];
    // Normal string literal (and b"...", c"...")
    if b == b'"'
        || ((b == b'b' || b == b'c')
            && start + 1 < len
            && bytes[start + 1] == b'"')
    {
        return match scan_string(bytes, start) {
            Some(end) => {
                Scan::Matched((Tok::Other(source[start..end].to_string()), end))
            }
            None => Scan::Unclosed,
        };
    }
    // Byte char literal b'x' or b'\x..'
    if b == b'b' && start + 1 < len && bytes[start + 1] == b'\'' {
        return match scan_byte_char(bytes, start) {
            Some(end) => {
                Scan::Matched((Tok::Other(source[start..end].to_string()), end))
            }
            None => Scan::Unclosed,
        };
    }
    // Char literal vs lifetime
    if b == b'\'' {
        let end = try_char_literal(source, start).unwrap_or_else(|| {
            let mut i = start + 1;
            while i < len && is_ident_continue(bytes[i]) {
                i += 1;
            }
            i
        });
        return Scan::Matched((
            Tok::Other(source[start..end].to_string()),
            end,
        ));
    }
    // Raw identifier r#ident
    if b == b'r'
        && start + 2 < len
        && bytes[start + 1] == b'#'
        && is_ident_start(bytes[start + 2])
    {
        let mut i = start + 2;
        while i < len && is_ident_continue(bytes[i]) {
            i += 1;
        }
        return Scan::Matched((Tok::Ident(source[start..i].to_string()), i));
    }
    if is_ident_start(b) {
        let mut i = start + 1;
        while i < len && is_ident_continue(bytes[i]) {
            i += 1;
        }
        return Scan::Matched((Tok::Ident(source[start..i].to_string()), i));
    }
    Scan::NoMatch
}

fn scan_string(bytes: &[u8], start: usize) -> Option<usize> {
    let len = bytes.len();
    let mut i = if bytes[start] == b'"' {
        start + 1
    } else {
        start + 2
    };
    while i < len && bytes[i] != b'"' {
        if bytes[i] == b'\\' {
            i += 2;
        } else {
            i += 1;
        }
    }
    (i < len).then_some(i + 1)
}

fn scan_byte_char(bytes: &[u8], start: usize) -> Option<usize> {
    let len = bytes.len();
    let mut i = start + 2;
    if i < len && bytes[i] == b'\\' {
        i += 2;
        while i < len && bytes[i] != b'\'' {
            i += 1;
        }
    } else {
        i += 1;
    }
    (i < len && bytes[i] == b'\'').then_some(i + 1)
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

fn is_ident_continue(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn try_raw_string(bytes: &[u8], start: usize) -> Scan<usize> {
    let len = bytes.len();
    let mut i = start;
    if i < len && (bytes[i] == b'b' || bytes[i] == b'c') {
        i += 1;
    }
    if i >= len || bytes[i] != b'r' {
        return Scan::NoMatch;
    }
    i += 1;
    let mut hashes = 0usize;
    while i < len && bytes[i] == b'#' {
        hashes += 1;
        i += 1;
    }
    if i >= len || bytes[i] != b'"' {
        return Scan::NoMatch;
    }
    i += 1;
    while i < len {
        if bytes[i] == b'"' {
            let mut h = 0;
            while h < hashes && i + 1 + h < len && bytes[i + 1 + h] == b'#' {
                h += 1;
            }
            if h == hashes {
                return Scan::Matched(i + 1 + hashes);
            }
        }
        i += 1;
    }
    Scan::Unclosed
}

fn try_char_literal(source: &str, start: usize) -> Option<usize> {
    let rest = &source[start + 1..];
    let mut chars = rest.char_indices();
    let (_, first) = chars.next()?;
    if first == '\\' {
        let _ = chars.next()?;
        for (idx, c) in chars {
            if c == '\'' {
                return Some(start + 1 + idx + 1);
            }
            if c == '\n' {
                return None;
            }
        }
        return None;
    }
    if first == '\n' || first == '\'' {
        return None;
    }
    let (idx, second) = chars.next()?;
    if second == '\'' {
        Some(start + 1 + idx + 1)
    } else {
        None
    }
}

/// Verify that `()`, `[]`, and `{}` delimiters are balanced across `tokens`.
fn delimiters_balanced(tokens: &[Tok]) -> bool {
    let mut stack = Vec::new();
    for tok in tokens {
        match tok {
            Tok::Punct('(') => stack.push(')'),
            Tok::Punct('[') => stack.push(']'),
            Tok::Punct('{') => stack.push('}'),
            Tok::Punct(c @ (')' | ']' | '}')) if stack.pop() != Some(*c) => {
                return false;
            }
            _ => {}
        }
    }
    stack.is_empty()
}

/// Walk items in `tokens[start..end]` (a module, `impl`, `trait`, or `extern`
/// block). Only runtime (non-`const`) `fn <ident>` bodies at this item level
/// are stripped; attributes, macros, `const`/`static`/`const fn`, types, and
/// `use` items are emitted verbatim.
fn emit_items(
    tokens: &[Tok],
    start: usize,
    end: usize,
    out: &mut String,
) -> Option<()> {
    let mut i = start;
    while i < end {
        // Attributes: `#[...]` or `#![...]` — emit verbatim.
        if matches!(tokens[i], Tok::Punct('#')) {
            let mut j = i + 1;
            if j < end && matches!(tokens[j], Tok::Punct('!')) {
                j += 1;
            }
            if j < end && matches!(tokens[j], Tok::Punct('[')) {
                let close = matching_delim(tokens, j, end)?;
                emit_slice(tokens, i, close + 1, out);
                i = close + 1;
                continue;
            }
        }

        // Parse one item starting at `i`: skip leading qualifiers (`pub`,
        // `pub(...)`, `unsafe`, `async`, `default`, `extern "..."`, `const`).
        let (item_kw_idx, saw_const) = scan_item_qualifiers(tokens, i, end)?;
        if item_kw_idx >= end {
            emit_slice(tokens, i, end, out);
            break;
        }
        match &tokens[item_kw_idx] {
            // Runtime `fn <ident> ... { ... }` (not `const fn`)
            Tok::Ident(kw)
                if kw == "fn"
                    && !saw_const
                    && item_kw_idx + 1 < end
                    && matches!(tokens[item_kw_idx + 1], Tok::Ident(_)) =>
            {
                match find_item_delimiter(tokens, item_kw_idx + 1, end)? {
                    ItemDelim::Semi(semi) => {
                        emit_slice(tokens, i, semi + 1, out);
                        i = semi + 1;
                    }
                    ItemDelim::Brace(open) => {
                        emit_slice(tokens, i, open, out);
                        out.push_str("{} ");
                        let close = matching_delim(tokens, open, end)?;
                        i = close + 1;
                    }
                }
            }
            // Item containers whose `{ ... }` body holds nested items:
            // `mod`, `impl`, `trait`, `extern` (without `fn`).
            Tok::Ident(kw)
                if matches!(
                    kw.as_str(),
                    "mod" | "impl" | "trait" | "extern"
                ) =>
            {
                match find_item_delimiter(tokens, item_kw_idx + 1, end)? {
                    ItemDelim::Semi(semi) => {
                        emit_slice(tokens, i, semi + 1, out);
                        i = semi + 1;
                    }
                    ItemDelim::Brace(open) => {
                        let close = matching_delim(tokens, open, end)?;
                        emit_slice(tokens, i, open + 1, out);
                        emit_items(tokens, open + 1, close, out)?;
                        push_tok(out, &tokens[close]);
                        i = close + 1;
                    }
                }
            }
            // Everything else (`const`, `static`, `const fn`, `struct`, `enum`,
            // `union`, `type`, `use`, `macro_rules!`, `foo!(...)`, etc.):
            // emit verbatim through its terminating `;` or closing delimiter.
            _ => {
                let end_idx = emit_verbatim_item(tokens, i, end, out)?;
                i = end_idx;
            }
        }
    }
    Some(())
}

/// Skip item qualifiers starting at `start`, returning `(keyword_idx, saw_const)`.
fn scan_item_qualifiers(
    tokens: &[Tok],
    start: usize,
    end: usize,
) -> Option<(usize, bool)> {
    let mut i = start;
    let mut saw_const = false;
    while i < end {
        match &tokens[i] {
            Tok::Ident(s) if s == "pub" => {
                i += 1;
                if i < end && matches!(tokens[i], Tok::Punct('(')) {
                    let close = matching_delim(tokens, i, end)?;
                    i = close + 1;
                }
            }
            Tok::Ident(s) if s == "const" => {
                // Distinguish `const fn` / `const unsafe fn` from `const X: ...`.
                let mut look = i + 1;
                while look < end {
                    match &tokens[look] {
                        Tok::Ident(q)
                            if matches!(
                                q.as_str(),
                                "unsafe" | "async" | "extern"
                            ) =>
                        {
                            look += 1;
                        }
                        Tok::Other(lit) if is_string_lit(lit) => look += 1,
                        _ => break,
                    }
                }
                if look < end
                    && matches!(&tokens[look], Tok::Ident(k) if k == "fn")
                {
                    saw_const = true;
                    i += 1;
                } else {
                    break;
                }
            }
            Tok::Ident(s)
                if matches!(s.as_str(), "async" | "unsafe" | "default") =>
            {
                i += 1;
            }
            Tok::Ident(s) if s == "extern" => {
                // `extern "C" fn ...` is a qualifier; `extern "C" { ... }` or
                // `extern crate ...` is the item itself.
                let mut look = i + 1;
                if look < end
                    && matches!(&tokens[look], Tok::Other(lit) if is_string_lit(lit))
                {
                    look += 1;
                }
                if look < end
                    && matches!(&tokens[look], Tok::Ident(k) if k == "fn")
                {
                    i = look;
                } else {
                    break;
                }
            }
            _ => break,
        }
    }
    Some((i, saw_const))
}

fn is_string_lit(s: &str) -> bool {
    s.starts_with('"') || s.starts_with("r\"") || s.starts_with("r#")
}

enum ItemDelim {
    Semi(usize),
    Brace(usize),
}

/// Find the `{` starting an item's body or `;` terminating a bodyless item
/// starting at `start`, skipping balanced `()`, `[]`, and `{}` inside
/// generics/where bounds (so const-generic expressions with `<`, `>`, `=>`, or
/// `{ ... }` never confuse the scanner).
fn find_item_delimiter(
    tokens: &[Tok],
    start: usize,
    end: usize,
) -> Option<ItemDelim> {
    let mut i = start;
    let mut angle = 0usize;
    while i < end {
        match &tokens[i] {
            Tok::Punct('(' | '[') => {
                let close = matching_delim(tokens, i, end)?;
                i = close + 1;
                continue;
            }
            Tok::Punct('{') if angle > 0 => {
                // Const-generic `{ ... }` block inside `<...>`: skip whole.
                let close = matching_delim(tokens, i, end)?;
                i = close + 1;
                continue;
            }
            Tok::Punct('<') => angle += 1,
            Tok::Punct('>') if angle > 0 => {
                let prev = tokens.get(i.saturating_sub(1));
                if !matches!(prev, Some(Tok::Punct('-' | '='))) {
                    angle -= 1;
                }
            }
            Tok::Punct(';') if angle == 0 => return Some(ItemDelim::Semi(i)),
            Tok::Punct('{') if angle == 0 => return Some(ItemDelim::Brace(i)),
            _ => {}
        }
        i += 1;
    }
    None
}

/// Emit one non-container, non-stripped item verbatim and return the next
/// token index.
fn emit_verbatim_item(
    tokens: &[Tok],
    start: usize,
    end: usize,
    out: &mut String,
) -> Option<usize> {
    let mut i = start;
    while i < end {
        match &tokens[i] {
            Tok::Punct('(' | '[') => {
                let close = matching_delim(tokens, i, end)?;
                emit_slice(tokens, i, close + 1, out);
                i = close + 1;
            }
            Tok::Punct('{') => {
                let close = matching_delim(tokens, i, end)?;
                emit_slice(tokens, i, close + 1, out);
                i = close + 1;
                // `{ ... }` ends a braced item (`struct S {}`, `const fn`,
                // `macro_rules! m {}`, `foo! {}`) UNLESS followed by `;` or
                // continuing an expression (`const X: i32 = { 1 } + 2;`).
                if i < end && matches!(tokens[i], Tok::Punct(';')) {
                    push_tok(out, &tokens[i]);
                    return Some(i + 1);
                }
                // Check if this item had `=` before `{` (e.g. `const X = { 1 } + 2;`):
                // if so, keep scanning until `;`.
                if !has_top_level_eq(&tokens[start..i]) {
                    return Some(i);
                }
            }
            Tok::Punct(';') => {
                push_tok(out, &tokens[i]);
                return Some(i + 1);
            }
            _ => {
                push_tok(out, &tokens[i]);
                i += 1;
            }
        }
    }
    Some(end)
}

fn has_top_level_eq(slice: &[Tok]) -> bool {
    let mut depth = 0usize;
    for (idx, tok) in slice.iter().enumerate() {
        match tok {
            Tok::Punct('(' | '[' | '{') => depth += 1,
            Tok::Punct(')' | ']' | '}') => depth = depth.saturating_sub(1),
            Tok::Punct('=') if depth == 0 => {
                // Ignore `==`, `=>`, `!=`, `<=`, `>=`.
                let prev = idx.checked_sub(1).and_then(|p| slice.get(p));
                let next = slice.get(idx + 1);
                if !matches!(prev, Some(Tok::Punct('!' | '<' | '>' | '=')))
                    && !matches!(next, Some(Tok::Punct('=' | '>')))
                {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

/// Find the closing delimiter matching `tokens[open]` (`(`, `[`, or `{`).
fn matching_delim(tokens: &[Tok], open: usize, end: usize) -> Option<usize> {
    let (open_ch, close_ch) = match tokens.get(open) {
        Some(Tok::Punct('(')) => ('(', ')'),
        Some(Tok::Punct('[')) => ('[', ']'),
        Some(Tok::Punct('{')) => ('{', '}'),
        _ => return None,
    };
    let mut depth = 0usize;
    for (idx, tok) in tokens.iter().enumerate().take(end).skip(open) {
        match tok {
            Tok::Punct(c) if *c == open_ch => depth += 1,
            Tok::Punct(c) if *c == close_ch => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(idx);
                }
            }
            _ => {}
        }
    }
    None
}

fn emit_slice(tokens: &[Tok], start: usize, end: usize, out: &mut String) {
    for tok in &tokens[start..end] {
        push_tok(out, tok);
    }
}

fn push_tok(out: &mut String, tok: &Tok) {
    match tok {
        Tok::Ident(s) | Tok::Other(s) => {
            out.push_str(s);
            out.push(' ');
        }
        Tok::Punct(c) => {
            out.push(*c);
            out.push(' ');
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::skeleton_digest;

    #[test]
    fn skeleton_ignores_fn_body_and_comments_but_catches_const_and_macros() {
        let a = r##"
            // comment
            pub const LIMIT: usize = 10;
            pub fn add(x: i32, y: i32) -> i32 {
                /* nested /* comment */ */
                let s = r#"fn fake() { }"#;
                let c = '{';
                x + y
            }
            impl Foo {
                pub fn method(&self) -> i32 { 1 }
            }
            mod inner {
                pub fn nested() -> i32 { 1 }
            }
        "##;
        let b_body_only = r"
            pub const LIMIT: usize = 10;
            pub fn add(x: i32, y: i32) -> i32 {
                x.wrapping_add(y) + 1
            }
            impl Foo {
                pub fn method(&self) -> i32 { 99 }
            }
            mod inner {
                pub fn nested() -> i32 { 42 }
            }
        ";
        assert_eq!(skeleton_digest(a), skeleton_digest(b_body_only));

        // Signature change alters skeleton.
        let c_sig = r"
            pub const LIMIT: usize = 10;
            pub fn add(x: i64, y: i64) -> i64 { x + y }
            impl Foo {
                pub fn method(&self) -> i32 { 1 }
            }
            mod inner {
                pub fn nested() -> i32 { 1 }
            }
        ";
        assert_ne!(skeleton_digest(a), skeleton_digest(c_sig));

        // Const value change alters skeleton.
        let d_const = r"
            pub const LIMIT: usize = 20;
            pub fn add(x: i32, y: i32) -> i32 { x + y }
            impl Foo {
                pub fn method(&self) -> i32 { 1 }
            }
            mod inner {
                pub fn nested() -> i32 { 1 }
            }
        ";
        assert_ne!(skeleton_digest(a), skeleton_digest(d_const));

        // const fn body change alters skeleton (compile-time evaluable).
        assert_ne!(
            skeleton_digest("pub const fn f(x: u32) -> u32 { x + 1 }"),
            skeleton_digest("pub const fn f(x: u32) -> u32 { x + 2 }")
        );
    }

    #[test]
    fn skeleton_handles_macros_const_blocks_and_const_generics() {
        // macro_rules! with {}, (), and [] delimiters all preserve bodies.
        assert_ne!(
            skeleton_digest("macro_rules! m { () => { fn f() { 1 } }; }"),
            skeleton_digest("macro_rules! m { () => { fn f() { 2 } }; }")
        );
        assert_ne!(
            skeleton_digest(
                "macro_rules! m ( () => { 1 }; (a) => { fn gen() { 1 } }; );"
            ),
            skeleton_digest(
                "macro_rules! m ( () => { 1 }; (a) => { fn gen() { 2 } }; );"
            )
        );
        assert_ne!(
            skeleton_digest(
                "macro_rules! m [ () => { 1 }; (a) => { fn gen() { 1 } }; ];"
            ),
            skeleton_digest(
                "macro_rules! m [ () => { 1 }; (a) => { fn gen() { 2 } }; ];"
            )
        );

        // fn inside const, stringify!, attributes, and macro invocations.
        assert_ne!(
            skeleton_digest(
                "pub const CODE: &str = stringify!(fn helper() -> i32 { 1 });"
            ),
            skeleton_digest(
                "pub const CODE: &str = stringify!(fn helper() -> i32 { 2 });"
            )
        );
        assert_ne!(
            skeleton_digest(
                "pub const F: fn() -> i32 = { fn helper() -> i32 { 1 } helper };"
            ),
            skeleton_digest(
                "pub const F: fn() -> i32 = { fn helper() -> i32 { 2 } helper };"
            )
        );
        assert_ne!(
            skeleton_digest("my_macro! { fn foo() -> i32 { 1 } }"),
            skeleton_digest("my_macro! { fn foo() -> i32 { 2 } }")
        );
        assert_ne!(
            skeleton_digest("#[my_attr(fn foo() { 1 })] pub struct S;"),
            skeleton_digest("#[my_attr(fn foo() { 2 })] pub struct S;")
        );

        // Const-generic expressions with `<`, `>`, `{ ... }` in signatures.
        assert_ne!(
            skeleton_digest(
                "pub fn f<const N: usize>() -> Arr<{ if N > 1 { 1 } else { 2 } }> { body() }"
            ),
            skeleton_digest(
                "pub fn f<const N: usize>() -> Arr<{ if N > 1 { 99 } else { 2 } }> { body() }"
            )
        );
        assert_ne!(
            skeleton_digest(
                "pub fn f<const N: usize>() -> Arr<{ N < 1 }> { N > 0 }\npub const SECRET: i32 = { 42 };"
            ),
            skeleton_digest(
                "pub fn f<const N: usize>() -> Arr<{ N < 1 }> { N > 0 }\npub const SECRET: i32 = { 999 };"
            )
        );

        // Unclosed raw string and stray closing delimiters return None
        // (conservatively module-level).
        assert_eq!(skeleton_digest(r#"let s = r#"hello " world"#), None);
        assert_eq!(skeleton_digest("fn f() { } }"), None);
        assert_eq!(skeleton_digest("fn f(x: i32] {}"), None);
    }

    #[test]
    fn skeleton_handles_item_delimiters_and_lexer_literals() {
        // Const-generic `{ ... }` and `->` inside `<...>` on both `fn` and
        // `impl`/`trait` must keep angle depth accurate.
        assert_eq!(
            skeleton_digest(
                "impl<F: Fn(i32) -> i32, const N: usize> Foo<F, { N + 1 }> { \
                 pub fn m<G: Fn() -> ()>() -> i32 { 1 } }"
            ),
            skeleton_digest(
                "impl<F: Fn(i32) -> i32, const N: usize> Foo<F, { N + 1 }> { \
                 pub fn m<G: Fn() -> ()>() -> i32 { 999 } }"
            ),
        );
        // Changing the const-generic inside `impl<...>` alters the skeleton.
        assert_ne!(
            skeleton_digest(
                "impl<const N: usize> Foo<{ N + 1 }> { pub fn m() { 1 } }"
            ),
            skeleton_digest(
                "impl<const N: usize> Foo<{ N + 2 }> { pub fn m() { 1 } }"
            ),
        );
        // Bodyless trait/extern declarations (`;`) vs default bodies (`{}`),
        // followed by a subsequent item whose change must still be detected.
        assert_eq!(
            skeleton_digest(
                "mod external; extern \"C\" { fn c_fn(x: i32); } \
                 trait T<F: Fn() -> i32> { fn req(); fn def() -> i32 { 1 } }"
            ),
            skeleton_digest(
                "mod external; extern \"C\" { fn c_fn(x: i32); } \
                 trait T<F: Fn() -> i32> { fn req(); fn def() -> i32 { 2 } }"
            ),
        );
        assert_ne!(
            skeleton_digest(
                "mod external; pub const K: i32 = 1; \
                 trait T { fn req(); const C: i32 = 1; }"
            ),
            skeleton_digest(
                "mod external; pub const K: i32 = 2; \
                 trait T { fn req(); const C: i32 = 1; }"
            ),
        );
        assert_ne!(
            skeleton_digest("trait T { fn req(); const C: i32 = 1; }"),
            skeleton_digest("trait T { fn req(); const C: i32 = 2; }"),
        );
        // Braced const expression inside `[...]` in a `fn` signature and `impl`
        // header must be skipped intact rather than treated as the body `{`.
        assert_eq!(
            skeleton_digest(
                "pub fn arr(x: [u8; { 1 + 2 }]) -> i32 { 1 } \
                 impl Foo<[u8; { 1 + 2 }]> { pub fn m() -> i32 { 1 } }"
            ),
            skeleton_digest(
                "pub fn arr(x: [u8; { 1 + 2 }]) -> i32 { 2 } \
                 impl Foo<[u8; { 1 + 2 }]> { pub fn m() -> i32 { 2 } }"
            ),
        );
        assert_ne!(
            skeleton_digest("pub fn arr(x: [u8; { 1 + 2 }]) -> i32 { 1 }"),
            skeleton_digest("pub fn arr(x: [u8; { 1 + 3 }]) -> i32 { 1 }"),
        );
        assert_ne!(
            skeleton_digest(
                "impl Foo<[u8; { 1 + 2 }]> { pub fn m() -> i32 { 1 } }"
            ),
            skeleton_digest(
                "impl Foo<[u8; { 1 + 3 }]> { pub fn m() -> i32 { 1 } }"
            ),
        );
        // Lexer coverage: byte/c/raw strings, escapes, byte chars, chars,
        // lifetimes, raw idents, and unclosed literals/comments.
        let lits_a = r##"
            pub fn lex<'a>(x: &'a str) -> i32 {
                let _s = "a\"b\\c";
                let _bs = b"hi\"";
                let _cs = c"hi";
                let _br = br#"raw""#;
                let _cr = cr#"c"#;
                let _bc = b'x';
                let _bce = b'\x41';
                let _c = '\'';
                let r#fn = 1;
                r#fn + x.len() as i32
            }
        "##;
        let lits_b = "pub fn lex<'a>(x: &'a str) -> i32 { 0 }";
        assert_eq!(skeleton_digest(lits_a), skeleton_digest(lits_b));
        assert_eq!(skeleton_digest("/* unclosed /* nested */"), None);
        assert_eq!(skeleton_digest("pub const S: &str = \"unclosed;"), None);
        assert_eq!(skeleton_digest("pub const B: u8 = b'x;"), None);
        assert_eq!(skeleton_digest("pub const B: u8 = b'\\x41;"), None);
    }
}
