//! Properties of `minigun::changes`: `listed`, `skeleton_digest` fuzzing
//! over generated Rust items, and `since` error and git classification laws.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use minigun::changes::{self, ChangesError};
use minigun::generate::{
    Generator, bools, bounded_strings, bounded_vecs, choice, constant,
    int_range, one_of,
};
use minigun::{Spec, conj};

const LOWERCASE: &str = "abcdefghijklmnopqrstuvwxyz";

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Scratch {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir()
            .join("minigun-self")
            .join(format!("changes-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create scratch dir");
        Scratch(path)
    }

    fn write(&self, rel: &str, text: &str) {
        let full = self.0.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(&full, text.as_bytes()).expect("write file");
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn rel_paths() -> Generator<String> {
    one_of(&[
        "src/lib.rs",
        "src/a.rs",
        "src/nested/b.rs",
        "Cargo.toml",
        "README.md",
    ])
    .map(str::to_string)
}

/// Arbitrary syntactically balanced runtime statements for `fn` bodies,
/// exercising nested braces, strings, raw strings, char/byte literals,
/// lifetimes, closures, and comments.
fn fn_body_stmts() -> Generator<String> {
    bounded_vecs(
        0,
        5,
        one_of(&[
            "let x = 1 + 2;",
            "let s = \"hello { } ( ) /* not comment */\";",
            "let raw = r#\"raw { } \"quote\" }\"#;",
            "let ch = '{'; let b = b'}';",
            "let f = |a: i32| { a + 1 };",
            "{ let inner = [1, 2, 3]; let _ = inner; }",
            "// line comment with unmatched { and \"\n",
            "/* nested /* block { comment } */ still comment */",
            "fn local<'a>(s: &'a str) -> &'a str { s }",
        ])
        .map(str::to_string),
    )
    .map(|stmts| stmts.join("\n    "))
}

fn comments_and_ws() -> Generator<String> {
    bounded_vecs(
        0,
        4,
        one_of(&[
            " ",
            "\n",
            "\t",
            "// comment { }\n",
            "/* block /* nested */ */",
        ])
        .map(str::to_string),
    )
    .map(|parts| parts.join(""))
}

#[minigun::prop(
    "listed normalizes paths, skips empties, and marks all module_level",
    paths = bounded_vecs(0, 6, rel_paths()),
    use_abs = bools(),
    include_empty = bools(),
    attempts = 80
)]
fn listed_laws(paths: Vec<String>, use_abs: bool, include_empty: bool) -> bool {
    let scratch = Scratch::new();
    for p in &paths {
        scratch.write(p, "pub fn x() {}\n");
    }
    let mut input: Vec<PathBuf> = paths
        .iter()
        .map(|p| {
            if use_abs {
                scratch.0.join(p)
            } else {
                PathBuf::from(p)
            }
        })
        .collect();
    if include_empty {
        input.push(PathBuf::new());
    }

    let Ok(got) = changes::listed(&scratch.0, &input) else {
        return false;
    };
    let expected: BTreeSet<String> = paths.into_iter().collect();
    let count = expected.len();
    let plural = if count == 1 { "" } else { "s" };
    let missing = changes::listed(&scratch.0.join("no_such_root"), &input);
    let err_ok = match missing {
        Err(err) => {
            let _: &dyn std::error::Error = &err;
            let e: ChangesError = err;
            !e.message().is_empty() && e.to_string() == e.message()
        }
        Ok(_) => false,
    };
    got.files == expected
        && got.module_level == expected
        && got.source == format!("in {count} listed file{plural}")
        && err_ok
}

#[minigun::prop(
    "skeleton_digest ignores runtime fn bodies, comments, and whitespace",
    body_a = fn_body_stmts(),
    body_b = fn_body_stmts(),
    ws_a = comments_and_ws(),
    ws_b = comments_and_ws(),
    item_kind = int_range(0u8, 4)
)]
fn skeleton_ignores_bodies_and_comments(
    body_a: String,
    body_b: String,
    ws_a: String,
    ws_b: String,
    item_kind: u8,
) -> bool {
    let wrap = |body: &str, ws: &str| match item_kind {
        0 => {
            format!("{ws}pub fn f<'a>(x: &'a str) -> usize {{{ws}{body}{ws}}}")
        }
        1 => format!("{ws}pub async fn f(x: u32) -> u32 {{{ws}{body}{ws}}}"),
        2 => format!("{ws}mod inner {{ pub fn g() {{{ws}{body}{ws}}} }}"),
        3 => format!(
            "{ws}struct S; impl S {{ pub unsafe fn h(&self) {{{ws}{body}{ws}}} }}"
        ),
        _ => {
            format!("{ws}trait T {{ fn default_fn(&self) {{{ws}{body}{ws}}} }}")
        }
    };
    let src_a = wrap(&body_a, &ws_a);
    let src_b = wrap(&body_b, &ws_b);
    let da = changes::skeleton_digest(&src_a);
    let db = changes::skeleton_digest(&src_b);
    da.is_some() && da == db
}

#[minigun::prop(
    "skeleton_digest catches non-body edits across signatures, consts, types, macros",
    kind = int_range(0u8, 9),
    n = int_range(1u32, 999)
)]
fn skeleton_catches_non_body(kind: u8, n: u32) -> bool {
    let m = n + 1;
    let (a, b) = match kind {
        0 => (
            format!("pub fn f(x: i32) -> i32 {{ {n} }}"),
            format!("pub fn f(x: i64) -> i32 {{ {n} }}"),
        ),
        1 => (format!("fn f() {{ {n} }}"), format!("pub fn f() {{ {n} }}")),
        2 => (
            format!("#[cfg(all())] fn f() {{ {n} }}"),
            format!("#[inline] fn f() {{ {n} }}"),
        ),
        3 => (
            format!("const K: u32 = {n};"),
            format!("const K: u32 = {m};"),
        ),
        4 => (
            format!("static S: u32 = {n};"),
            format!("static S: u32 = {m};"),
        ),
        5 => (
            format!("const fn cf() -> u32 {{ {n} }}"),
            format!("const fn cf() -> u32 {{ {m} }}"),
        ),
        6 => (
            format!("struct A([u8; {n}]);"),
            format!("struct A([u8; {m}]);"),
        ),
        7 => (format!("enum E {{ V{n} }}"), format!("enum E {{ V{m} }}")),
        8 => (
            format!("macro_rules! m {{ () => {{ {n} }}; }}"),
            format!("macro_rules! m {{ () => {{ {m} }}; }}"),
        ),
        _ => (
            format!("my_macro! {{ {n} }}"),
            format!("my_macro! {{ {m} }}"),
        ),
    };
    let da = changes::skeleton_digest(&a);
    let db = changes::skeleton_digest(&b);
    da.is_some() && db.is_some() && da != db
}

#[minigun::prop(
    "skeleton_digest returns None on unbalanced delimiters or unclosed tokens",
    bad = choice(vec![
        constant("fn f() {".to_string()),
        constant("fn f() { } }".to_string()),
        constant("fn f(x: i32 {".to_string()),
        constant("fn f() { let s = \"unclosed; }".to_string()),
        constant("fn f() { let s = r#\"unclosed; }".to_string()),
        constant("/* unclosed /* nested */".to_string()),
    ])
)]
fn skeleton_none_on_malformed(bad: String) -> bool {
    changes::skeleton_digest(&bad).is_none()
}

#[minigun::prop(
    "since rejects references starting with '-' and non-git directories",
    suffix = bounded_strings(0, 12, LOWERCASE),
    attempts = 10
)]
fn since_rejects_bad_ref_and_non_git(suffix: String) -> bool {
    let scratch = Scratch::new();
    let dash_ref = format!("-{suffix}");
    let bad_ref = changes::since(&scratch.0, &dash_ref);
    let ref_ok = bad_ref
        .as_ref()
        .err()
        .is_some_and(|e| e.message().contains("Invalid git reference"));
    let non_git = changes::since(&scratch.0, "HEAD").is_err();
    ref_ok && non_git
}

fn git_ok(dir: &Path, args: &[&str]) -> bool {
    Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .is_ok_and(|o| o.status.success())
}

#[minigun::prop(
    "since distinguishes body-only edits from module-level edits in git",
    body_val = int_range(2u32, 1000),
    const_val = int_range(2u32, 1000),
    attempts = 4
)]
fn since_git_classification(body_val: u32, const_val: u32) -> bool {
    let scratch = Scratch::new();
    scratch.write("src/body.rs", "pub fn f() -> u32 { 0 }\n");
    scratch.write("src/sig.rs", "pub const C: u32 = 1;\n");
    if !(git_ok(&scratch.0, &["init", "-q"])
        && git_ok(&scratch.0, &["config", "user.email", "t@example.com"])
        && git_ok(&scratch.0, &["config", "user.name", "T"])
        && git_ok(&scratch.0, &["add", "."])
        && git_ok(
            &scratch.0,
            &["-c", "commit.gpgsign=false", "commit", "-q", "-m", "init"],
        ))
    {
        return false;
    }

    // Skipped-dir untracked file must never appear.
    scratch.write(".minigun/tmp.txt", "ignored");
    scratch.write(
        "src/body.rs",
        &format!("pub fn f() -> u32 {{ {body_val} }}\n"),
    );
    scratch.write("src/sig.rs", &format!("pub const C: u32 = {const_val};\n"));

    let Ok(ch) = changes::since(&scratch.0, "HEAD") else {
        return false;
    };
    ch.files.contains("src/body.rs")
        && ch.files.contains("src/sig.rs")
        && !ch.files.iter().any(|f| f.contains(".minigun"))
        && !ch.module_level.contains("src/body.rs")
        && ch.module_level.contains("src/sig.rs")
        && ch.source == "since HEAD"
}

#[minigun::prop(
    "skeleton_digest handles const-generic and Fn-trait headers on fn, impl, trait",
    body_a = fn_body_stmts(),
    body_b = fn_body_stmts(),
    k = int_range(1u32, 500),
    kind = int_range(0u8, 3)
)]
fn skeleton_const_generics_and_fn_trait_headers(
    body_a: String,
    body_b: String,
    k: u32,
    kind: u8,
) -> bool {
    let m = k + 1;
    let render = |val: u32, body: &str| match kind {
        0 => format!(
            "pub fn f<F: Fn(i32) -> i32, const N: usize>(x: [u8; {{ {val} }}]) \
             -> Arr<{{ N + {val} }}> {{ {body} }}"
        ),
        1 => format!(
            "impl<F: Fn() -> i32, const N: usize> Foo<F, {{ N + {val} }}> {{ \
             pub fn m(&self) -> i32 {{ {body} }} }}"
        ),
        2 => format!(
            "trait T<F: Fn(i32) -> i32> {{ fn req(x: [u8; {{ {val} }}]); \
             fn def(&self) -> i32 {{ {body} }} }}"
        ),
        _ => format!(
            "extern \"C\" {{ fn ext(x: [u8; {{ {val} }}]); }} \
             pub fn wrap() {{ {body} }}"
        ),
    };
    let same_a = changes::skeleton_digest(&render(k, &body_a));
    let same_b = changes::skeleton_digest(&render(k, &body_b));
    let diff_hdr = changes::skeleton_digest(&render(m, &body_a));
    same_a.is_some()
        && same_a == same_b
        && diff_hdr.is_some()
        && same_a != diff_hdr
}

#[minigun::prop(
    "skeleton_digest never panics on arbitrary token-like strings and is deterministic",
    src = bounded_strings(0, 80, "fnimpltraitmodconstpubr#\"'\\/*{}[]()<>:;=- \n\t\u{e9}01a_")
)]
fn skeleton_fuzz_never_panics_and_is_deterministic(src: String) -> bool {
    let first = changes::skeleton_digest(&src);
    let second = changes::skeleton_digest(&src);
    first == second
        && first.as_ref().is_none_or(|hex| {
            hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit())
        })
}

pub fn spec() -> Spec {
    conj![
        listed_laws(),
        skeleton_ignores_bodies_and_comments(),
        skeleton_catches_non_body(),
        skeleton_const_generics_and_fn_trait_headers(),
        skeleton_fuzz_never_panics_and_is_deterministic(),
        skeleton_none_on_malformed(),
        since_rejects_bad_ref_and_non_git(),
        since_git_classification(),
    ]
}
