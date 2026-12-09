//! Changed files for footprint-based property selection.
//!
//! Finds which project files changed either from an explicit list ([`listed`])
//! or from git ([`since`], comparing the merge base of a reference and `HEAD`
//! against the working tree, untracked files included).
//!
//! For `.rs` files changed in git, [`skeleton_digest`] strips comments and
//! runtime `fn` bodies at item, `mod`, `impl`, `trait`, and `extern` level
//! (preserving signatures, attributes, `const`, `static`, `const fn`,
//! `struct`, `enum`, `type`, `use`, `mod`, `macro_rules!`, and macro
//! invocations verbatim). When the skeleton is unchanged — and the file is
//! neither a build script nor inside a `proc-macro = true` crate — only
//! runtime function bodies changed, so selecting properties whose recorded
//! footprints include the file is sound. Otherwise the file is marked in
//! [`Changes::module_level`], triggering a conservative run of every property.

use std::collections::BTreeSet;
use std::error::Error;
use std::fmt;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

pub use crate::footprint::Changes;
use crate::footprint::{SKIPPED_DIRS, posix_path, sha256_hex};

/// Error determining which files changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangesError {
    message: String,
}

impl ChangesError {
    fn new(message: impl Into<String>) -> ChangesError {
        ChangesError {
            message: message.into(),
        }
    }

    /// The reason changed files could not be determined.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for ChangesError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl Error for ChangesError {}

/// Build [`Changes`] from an explicit list of paths (relative to `root` or
/// absolute). Every listed file counts as `module_level` because no prior
/// version is available to check whether edits stayed inside function bodies.
///
/// # Errors
///
/// Returns [`ChangesError`] if `root` cannot be resolved.
pub fn listed<I, P>(root: &Path, paths: I) -> Result<Changes, ChangesError>
where
    I: IntoIterator<Item = P>,
    P: AsRef<Path>,
{
    let canonical_root = fs::canonicalize(root).map_err(|error| {
        ChangesError::new(format!(
            "Could not resolve project root {}: {error}",
            root.display()
        ))
    })?;
    let mut files = BTreeSet::new();
    for raw in paths {
        let p = raw.as_ref();
        if p.as_os_str().is_empty() {
            continue;
        }
        let joined = if p.is_absolute() {
            p.to_path_buf()
        } else {
            canonical_root.join(p)
        };
        let resolved = fs::canonicalize(&joined).unwrap_or(joined);
        let name = if let Ok(rel) = resolved.strip_prefix(&canonical_root) {
            posix_path(rel)
        } else {
            p.to_string_lossy().replace('\\', "/")
        };
        files.insert(name);
    }
    let count = files.len();
    let plural = if count == 1 { "" } else { "s" };
    Ok(Changes::new(
        files.clone(),
        files,
        format!("in {count} listed file{plural}"),
    ))
}

fn run_git(directory: &Path, args: &[&str]) -> Result<Vec<u8>, ChangesError> {
    let output = Command::new("git")
        .arg("-C")
        .arg(directory)
        .args(args)
        .output()
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                ChangesError::new(
                    "git is not installed, so changes cannot be found with \
                     --since",
                )
            } else {
                ChangesError::new(format!("Could not run git: {error}"))
            }
        })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let sub = args.first().copied().unwrap_or("");
        return Err(ChangesError::new(format!(
            "git {sub} failed: {}",
            stderr.trim()
        )));
    }
    Ok(output.stdout)
}

fn split_nul_paths(bytes: &[u8]) -> Vec<String> {
    bytes
        .split(|&b| b == 0)
        .filter(|slice| !slice.is_empty())
        .map(|slice| String::from_utf8_lossy(slice).into_owned())
        .collect()
}

fn git_show(top: &Path, base: &str, git_path: &str) -> Option<String> {
    let spec = format!("{base}:{git_path}");
    let out = Command::new("git")
        .arg("-C")
        .arg(top)
        .args(["show", &spec])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8(out.stdout).ok()
}

fn has_skipped_dir(path: &Path) -> bool {
    path.components().any(|comp| {
        matches!(
            comp,
            Component::Normal(name)
                if name.to_str().is_some_and(|s| SKIPPED_DIRS.contains(&s))
        )
    })
}

/// Find files changed since the merge base of `reference` and `HEAD` against
/// the working tree (committed, staged, unstaged, and untracked files,
/// excluding directories skipped by footprints such as `.minigun` and
/// `target`).
///
/// # Errors
///
/// Returns [`ChangesError`] when `reference` starts with `-`, `git` is
/// missing, `root` is not inside a git repository, or `reference` is unknown.
pub fn since(root: &Path, reference: &str) -> Result<Changes, ChangesError> {
    if reference.starts_with('-') {
        return Err(ChangesError::new(format!(
            "Invalid git reference '{reference}': must not start with '-'"
        )));
    }
    let top_bytes = run_git(root, &["rev-parse", "--show-toplevel"])?;
    let top_str = String::from_utf8_lossy(&top_bytes).trim().to_string();
    let top =
        fs::canonicalize(&top_str).unwrap_or_else(|_| PathBuf::from(&top_str));
    let canonical_root =
        fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());

    let base_bytes = run_git(&top, &["merge-base", reference, "HEAD"])?;
    let base = String::from_utf8_lossy(&base_bytes).trim().to_string();

    let tracked =
        run_git(&top, &["diff", "--name-only", "-z", "--no-renames", &base])?;
    let untracked =
        run_git(&top, &["ls-files", "--others", "--exclude-standard", "-z"])?;

    let mut git_paths = BTreeSet::new();
    for p in split_nul_paths(&tracked) {
        git_paths.insert(p);
    }
    for p in split_nul_paths(&untracked) {
        if !has_skipped_dir(Path::new(&p)) {
            git_paths.insert(p);
        }
    }

    let mut files = BTreeSet::new();
    let mut module_level = BTreeSet::new();
    for git_path in git_paths {
        let abs = top.join(&git_path);
        let Ok(rel) = abs.strip_prefix(&canonical_root) else {
            files.insert(git_path.clone());
            module_level.insert(git_path);
            continue;
        };
        let rel_str = posix_path(rel);
        files.insert(rel_str.clone());
        if is_module_level_change(&top, &base, &git_path, &abs) {
            module_level.insert(rel_str);
        }
    }

    Ok(Changes::new(
        files,
        module_level,
        format!("since {reference}"),
    ))
}

fn is_module_level_change(
    top: &Path,
    base: &str,
    git_path: &str,
    abs: &Path,
) -> bool {
    if !Path::new(git_path)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("rs"))
    {
        return true;
    }
    if abs.file_name().is_some_and(|name| name == "build.rs") {
        return true;
    }
    if in_proc_macro_or_custom_build(abs, top) {
        return true;
    }
    let Some(old) = git_show(top, base, git_path) else {
        return true;
    };
    let Ok(new) = fs::read_to_string(abs) else {
        return true;
    };
    let (Some(old_skel), Some(new_skel)) = (skeleton(&old), skeleton(&new))
    else {
        return true;
    };
    if old_skel.contains("proc_macro") || new_skel.contains("proc_macro") {
        return true;
    }
    old_skel != new_skel
}

/// Check the nearest enclosing `Cargo.toml` (walking up to `top`) to see if
/// `abs` belongs to a `proc-macro = true` crate or matches a custom `build =`
/// script path.
fn in_proc_macro_or_custom_build(abs: &Path, top: &Path) -> bool {
    let mut dir = abs.parent();
    while let Some(cur) = dir {
        let manifest = cur.join("Cargo.toml");
        if manifest.is_file() {
            let Ok(text) = fs::read_to_string(&manifest) else {
                return true;
            };
            let rel_to_crate = abs.strip_prefix(cur).ok().map(posix_path);
            for raw_line in text.lines() {
                let line = raw_line.split('#').next().unwrap_or("").trim();
                let compact: String =
                    line.chars().filter(|c| !c.is_whitespace()).collect();
                if compact == "proc-macro=true" || compact == "proc_macro=true"
                {
                    return true;
                }
                if let Some(rest) = compact.strip_prefix("build=")
                    && let Some(val) =
                        rest.strip_prefix('"').and_then(|s| s.strip_suffix('"'))
                    && rel_to_crate.as_deref() == Some(val)
                {
                    return true;
                }
            }
            return false;
        }
        if cur == top {
            break;
        }
        dir = cur.parent();
    }
    false
}

/// A SHA-256 digest of `source` with comments removed and runtime `fn` bodies
/// (at module, `impl`, `trait`, and `extern` level) replaced by `{}`.
///
/// Returns `None` if `source` has unbalanced delimiters or an unclosed comment
/// or string literal, so callers conservatively treat malformed files as
/// module-level changes.
#[must_use]
pub fn skeleton_digest(source: &str) -> Option<String> {
    skeleton(source).map(|text| sha256_hex(text.as_bytes()))
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Tok {
    Ident(String),
    Punct(char),
    Other(String),
}

enum RawString {
    NotRaw,
    Closed(usize),
    Unclosed,
}

/// Tokenize Rust source enough to strip comments and skip balanced delimiters
/// accurately.
#[allow(clippy::too_many_lines)]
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
        // Line comment
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Nested block comment
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            i += 2;
            let mut depth = 1usize;
            while i < len && depth > 0 {
                if bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
                    depth += 1;
                    i += 2;
                } else if bytes[i] == b'*'
                    && i + 1 < len
                    && bytes[i + 1] == b'/'
                {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            if depth != 0 {
                return None;
            }
            continue;
        }
        // Raw string / raw byte string / raw c-string
        match try_raw_string(bytes, i) {
            RawString::Closed(end) => {
                tokens.push(Tok::Other(source[i..end].to_string()));
                i = end;
                continue;
            }
            RawString::Unclosed => return None,
            RawString::NotRaw => {}
        }
        // Normal string literal (and b"...", c"...")
        if b == b'"'
            || ((b == b'b' || b == b'c') && i + 1 < len && bytes[i + 1] == b'"')
        {
            let start = i;
            if b != b'"' {
                i += 1;
            }
            i += 1;
            while i < len && bytes[i] != b'"' {
                if bytes[i] == b'\\' {
                    i += 2;
                } else {
                    i += 1;
                }
            }
            if i >= len {
                return None;
            }
            i += 1;
            tokens.push(Tok::Other(source[start..i].to_string()));
            continue;
        }
        // Byte char literal b'x' or b'\x..'
        if b == b'b' && i + 1 < len && bytes[i + 1] == b'\'' {
            let start = i;
            i += 2;
            if i < len && bytes[i] == b'\\' {
                i += 2;
                while i < len && bytes[i] != b'\'' {
                    i += 1;
                }
            } else {
                i += 1;
            }
            if i >= len || bytes[i] != b'\'' {
                return None;
            }
            i += 1;
            tokens.push(Tok::Other(source[start..i].to_string()));
            continue;
        }
        // Char literal vs lifetime
        if b == b'\'' {
            let start = i;
            if let Some(end) = try_char_literal(source, i) {
                tokens.push(Tok::Other(source[start..end].to_string()));
                i = end;
                continue;
            }
            i += 1;
            while i < len && is_ident_continue(bytes[i]) {
                i += 1;
            }
            tokens.push(Tok::Other(source[start..i].to_string()));
            continue;
        }
        // Raw identifier r#ident
        if b == b'r'
            && i + 2 < len
            && bytes[i + 1] == b'#'
            && is_ident_start(bytes[i + 2])
        {
            let start = i;
            i += 2;
            while i < len && is_ident_continue(bytes[i]) {
                i += 1;
            }
            tokens.push(Tok::Ident(source[start..i].to_string()));
            continue;
        }
        if is_ident_start(b) {
            let start = i;
            i += 1;
            while i < len && is_ident_continue(bytes[i]) {
                i += 1;
            }
            tokens.push(Tok::Ident(source[start..i].to_string()));
            continue;
        }
        let ch = source[i..].chars().next()?;
        i += ch.len_utf8();
        tokens.push(Tok::Punct(ch));
    }
    Some(tokens)
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

fn is_ident_continue(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn try_raw_string(bytes: &[u8], start: usize) -> RawString {
    let len = bytes.len();
    let mut i = start;
    if i < len && (bytes[i] == b'b' || bytes[i] == b'c') {
        i += 1;
    }
    if i >= len || bytes[i] != b'r' {
        return RawString::NotRaw;
    }
    i += 1;
    let mut hashes = 0usize;
    while i < len && bytes[i] == b'#' {
        hashes += 1;
        i += 1;
    }
    if i >= len || bytes[i] != b'"' {
        return RawString::NotRaw;
    }
    i += 1;
    while i < len {
        if bytes[i] == b'"' {
            let mut h = 0;
            while h < hashes && i + 1 + h < len && bytes[i + 1 + h] == b'#' {
                h += 1;
            }
            if h == hashes {
                return RawString::Closed(i + 1 + hashes);
            }
        }
        i += 1;
    }
    RawString::Unclosed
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

/// Produce a canonical token string of `source` with comments stripped and
/// runtime `fn` bodies replaced by `{}`.
fn skeleton(source: &str) -> Option<String> {
    let tokens = tokenize(source)?;
    if !delimiters_balanced(&tokens) {
        return None;
    }
    let mut out = String::new();
    emit_items(&tokens, 0, tokens.len(), &mut out)?;
    Some(out)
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
                match find_fn_body(tokens, item_kw_idx, end)? {
                    FnBody::Decl(semi) => {
                        emit_slice(tokens, i, semi + 1, out);
                        i = semi + 1;
                    }
                    FnBody::Brace(open) => {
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
                let next = find_item_end_or_brace(tokens, item_kw_idx, end)?;
                match next {
                    ItemEnd::Semi(semi) => {
                        emit_slice(tokens, i, semi + 1, out);
                        i = semi + 1;
                    }
                    ItemEnd::Brace(open) => {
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

enum FnBody {
    Decl(usize),
    Brace(usize),
}

/// Find the `{` starting the body of the `fn` at `fn_idx`, or `;` for a
/// bodyless declaration, skipping balanced `()`, `[]`, and `{}` inside
/// generics/where bounds (so const-generic expressions with `<`, `>`, `=>`, or
/// `{ ... }` never confuse the scanner).
fn find_fn_body(tokens: &[Tok], fn_idx: usize, end: usize) -> Option<FnBody> {
    let mut i = fn_idx + 1;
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
            Tok::Punct(';') if angle == 0 => return Some(FnBody::Decl(i)),
            Tok::Punct('{') if angle == 0 => return Some(FnBody::Brace(i)),
            _ => {}
        }
        i += 1;
    }
    None
}

enum ItemEnd {
    Semi(usize),
    Brace(usize),
}

fn find_item_end_or_brace(
    tokens: &[Tok],
    start: usize,
    end: usize,
) -> Option<ItemEnd> {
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
            Tok::Punct(';') if angle == 0 => return Some(ItemEnd::Semi(i)),
            Tok::Punct('{') if angle == 0 => return Some(ItemEnd::Brace(i)),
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
    use super::{listed, since, skeleton_digest};
    use std::collections::BTreeSet;
    use std::fs;
    use std::path::PathBuf;
    use std::process::Command;
    use std::sync::atomic::{AtomicU64, Ordering};

    static DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_repo(label: &str) -> PathBuf {
        let n = DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "minigun-changes-test-{label}-{}-{n}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp repo");
        dir
    }

    fn git(dir: &PathBuf, args: &[&str]) {
        let status = Command::new("git")
            .arg("-C")
            .arg(dir)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .args(args)
            .status()
            .expect("run git");
        assert!(status.success(), "git {args:?} failed");
    }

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

    #[test]
    fn skipped_dirs_match_between_changes_and_footprint() {
        use std::path::Path;
        for dir in crate::footprint::SKIPPED_DIRS {
            assert!(
                super::has_skipped_dir(Path::new(&format!("{dir}/file.rs"))),
                "expected {dir} to be skipped"
            );
            assert!(
                super::has_skipped_dir(Path::new(&format!(
                    "nested/{dir}/file.rs"
                ))),
                "expected nested/{dir} to be skipped"
            );
        }
        assert!(!super::has_skipped_dir(Path::new("src/target_file.rs")));
        assert!(!super::has_skipped_dir(Path::new("src/lib.rs")));
    }

    #[test]
    fn listed_marks_every_file_module_level() {
        let root = temp_repo("listed");
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("src/a.rs"), "").unwrap();
        let ch = listed(&root, ["src/a.rs"]).unwrap();
        assert_eq!(ch.files, BTreeSet::from(["src/a.rs".to_string()]));
        assert_eq!(ch.module_level, ch.files);
        assert_eq!(ch.source, "in 1 listed file");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn since_distinguishes_body_only_from_module_level_proc_macro_and_skipped()
    {
        let repo = temp_repo("since");
        git(&repo, &["init", "-b", "main"]);
        git(&repo, &["config", "user.name", "Test"]);
        git(&repo, &["config", "user.email", "test@example.com"]);
        fs::create_dir_all(repo.join("src")).unwrap();
        fs::create_dir_all(repo.join("macros/src")).unwrap();
        fs::write(repo.join("src/body.rs"), "pub fn f() -> i32 { 1 }\n")
            .unwrap();
        fs::write(repo.join("src/sig.rs"), "pub const N: usize = 1;\n")
            .unwrap();
        fs::write(
            repo.join("macros/Cargo.toml"),
            "[package]\nname = \"m\"\n[lib]\nproc-macro = true\n",
        )
        .unwrap();
        fs::write(
            repo.join("macros/src/helper.rs"),
            "pub fn expand() -> usize { 1 }\n",
        )
        .unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-m", "init"]);

        // Untracked files under `.minigun/` are ignored, not treated as changes.
        fs::create_dir_all(repo.join(".minigun")).unwrap();
        fs::write(repo.join(".minigun/footprints.json"), "{}").unwrap();

        // Body-only edit in src/body.rs stays non-module-level.
        fs::write(repo.join("src/body.rs"), "pub fn f() -> i32 { 2 }\n")
            .unwrap();
        let ch1 = since(&repo, "main").unwrap();
        assert_eq!(ch1.files, BTreeSet::from(["src/body.rs".to_string()]));
        assert!(ch1.module_level.is_empty());
        assert_eq!(ch1.source, "since main");

        // Body-only edit in a proc-macro helper module IS module-level.
        fs::write(
            repo.join("macros/src/helper.rs"),
            "pub fn expand() -> usize { 2 }\n",
        )
        .unwrap();
        let ch_pm = since(&repo, "main").unwrap();
        assert!(ch_pm.module_level.contains("macros/src/helper.rs"));

        // Edit const in src/sig.rs + add untracked file
        fs::write(repo.join("src/sig.rs"), "pub const N: usize = 2;\n")
            .unwrap();
        fs::write(repo.join("src/new.rs"), "pub fn g() {}\n").unwrap();
        let ch2 = since(&repo, "main").unwrap();
        assert_eq!(
            ch2.module_level,
            BTreeSet::from([
                "macros/src/helper.rs".to_string(),
                "src/new.rs".to_string(),
                "src/sig.rs".to_string(),
            ])
        );

        // Unknown ref and flag-like ref error cleanly.
        assert!(since(&repo, "no-such-ref").is_err());
        assert!(since(&repo, "--all").is_err());
        let _ = fs::remove_dir_all(&repo);
    }
}
