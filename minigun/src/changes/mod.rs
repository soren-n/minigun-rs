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

mod skeleton;

use std::collections::BTreeSet;
use std::error::Error;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub use crate::footprint::Changes;
use crate::footprint::{has_skipped_dir, posix_path, sha256_hex};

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
    let (Some(old_skel), Some(new_skel)) =
        (skeleton::skeleton(&old), skeleton::skeleton(&new))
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
    skeleton::skeleton(source).map(|text| sha256_hex(text.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::{listed, since};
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
