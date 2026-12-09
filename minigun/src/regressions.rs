//! Recorded counterexamples.
//!
//! A regressions file records the failing draws of earlier runs, so later
//! runs replay them before their own attempts and a bug stays covered
//! after it is fixed. An entry is a property's description, the seed of
//! the run that found the failure and the index of the attempt that drew
//! it. A property's draws depend only on the seed and its description, so
//! an entry draws the same arguments again for as long as the property's
//! generators are unchanged, and shrinking then reaches the same
//! counterexample.
//!
//! An entry also keeps the text (`Debug`, on one line) of the arguments
//! the attempt drew, by parameter name. When a generator changes, the
//! attempt draws something else; the replay compares the text of what it
//! draws with the recorded text, and an entry that no longer matches is
//! stale: its property fails, saying which entries to remove, instead of
//! silently replaying a draw that no longer covers the bug. The `Debug`
//! text of a `HashMap` or `HashSet` follows a per-process order, so an
//! entry whose arguments hold one may be found stale when it is not.
//!
//! The shrunk arguments and the failure are also recorded as text, for
//! reading only: nothing is replayed from the text, so no value is
//! serialized.
//!
//! A file is JSON with minigun-py's layout (format tag, version 2), but
//! its entries belong to one language: minigun-py's draws and texts
//! differ, so its entries would be stale here. It is written whole
//! through a temporary file, so a run that stops midway never leaves it
//! half written. Entries are kept in the order they were recorded and
//! are only removed by hand.

use std::collections::BTreeSet;
use std::fmt::{self, Write as _};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::json::{self, Json, float_text};

/// The format tag of a regressions file.
pub const FORMAT: &str = "minigun-regressions";

/// The version of the format this module reads and writes.
pub const VERSION: u64 = 2;

const NOTE: &str = "Failing draws recorded by minigun, each replayed \
                    before its property's own attempts. Keep this file in \
                    version control; remove an entry to stop replaying it.";

const KEYS: [&str; 6] = [
    "arguments",
    "attempt",
    "drawn",
    "exception",
    "property",
    "seed",
];

const TOP_KEYS: [&str; 4] = ["format", "note", "regressions", "version"];

/// A regressions file that cannot be read or written, or that records
/// properties the specification does not define, or a regressions
/// directory holding the file of a module the runner does not define.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegressionsError {
    message: String,
}

impl RegressionsError {
    fn new(message: String) -> RegressionsError {
        RegressionsError { message }
    }

    /// What is wrong, naming the file or directory.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for RegressionsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for RegressionsError {}

/// A recorded failing draw.
///
/// Fields may be added in future minor releases: outside minigun, build one
/// with [`Regression::new`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Regression {
    /// The description of the property it falsified.
    pub desc: String,
    /// The seed of the run that drew it.
    pub seed: u64,
    /// The zero-based index of the attempt that drew it.
    pub attempt: usize,
    /// The text of the arguments the attempt drew, by parameter name in
    /// order, which a replay checks it draws again.
    pub drawn: Vec<(String, String)>,
    /// The text of the shrunk counterexample's arguments, by parameter
    /// name in order, for reading.
    pub arguments: Vec<(String, String)>,
    /// The failure's text (`panicked at ...: message`, `returned
    /// Err(...)`), or `None` when the law returned false.
    pub exception: Option<String>,
}

impl Regression {
    /// A regression of the property `desc`, drawn by attempt `attempt` of
    /// a run seeded with `seed`.
    ///
    /// # Panics
    ///
    /// When `drawn` or `arguments` names a parameter twice: a file holds
    /// them as JSON objects, whose keys are distinct.
    #[must_use]
    pub fn new(
        desc: impl Into<String>,
        seed: u64,
        attempt: usize,
        drawn: Vec<(String, String)>,
        arguments: Vec<(String, String)>,
        exception: Option<String>,
    ) -> Regression {
        for (field, texts) in [("drawn", &drawn), ("arguments", &arguments)] {
            let names: BTreeSet<&str> =
                texts.iter().map(|(name, _)| name.as_str()).collect();
            assert!(
                names.len() == texts.len(),
                "Regression::new requires distinct names in {field}"
            );
        }
        Regression {
            desc: desc.into(),
            seed,
            attempt,
            drawn,
            arguments,
            exception,
        }
    }

    /// What identifies the draw: the property, seed and attempt.
    #[must_use]
    pub fn key(&self) -> (&str, u64, usize) {
        (&self.desc, self.seed, self.attempt)
    }
}

/// The regressions file of the test module `module` in `directory`.
#[must_use]
pub fn module_file(directory: &Path, module: &str) -> PathBuf {
    directory.join(format!("{module}.json"))
}

/// The texts of a `drawn` or `arguments` object, or `None` when it is
/// not an object of strings.
fn texts(value: &Json) -> Option<Vec<(String, String)>> {
    let Json::Object(entries) = value else {
        return None;
    };
    entries
        .iter()
        .map(|(name, text)| match text {
            Json::Str(text) => Some((name.clone(), text.clone())),
            _ => None,
        })
        .collect()
}

fn keys(entries: &[(String, Json)]) -> BTreeSet<&str> {
    entries.iter().map(|(key, _)| key.as_str()).collect()
}

fn get<'a>(entries: &'a [(String, Json)], key: &str) -> Option<&'a Json> {
    entries.iter().find(|(name, _)| name == key).map(|(_, v)| v)
}

/// A JSON value as Python's `repr` writes the value `json.loads` reads
/// from it, for the errors. Strings escape control characters only,
/// where Python also escapes other unprintable characters.
fn repr(value: &Json) -> String {
    match value {
        Json::Null => "None".to_string(),
        Json::Bool(true) => "True".to_string(),
        Json::Bool(false) => "False".to_string(),
        Json::Int(value) => value.to_string(),
        Json::BigInt(text) => text.clone(),
        Json::Float(value) => float_text(*value),
        Json::Str(text) => repr_str(text),
        Json::Array(items) => {
            let items: Vec<String> = items.iter().map(repr).collect();
            format!("[{}]", items.join(", "))
        }
        Json::Object(entries) => {
            let entries: Vec<String> = entries
                .iter()
                .map(|(key, value)| {
                    format!("{}: {}", repr_str(key), repr(value))
                })
                .collect();
            format!("{{{}}}", entries.join(", "))
        }
    }
}

/// A string as Python's `repr` writes it: in single quotes, or double
/// quotes when it holds a single quote and no double one.
fn repr_str(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::from(quote);
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ if c == quote => {
                out.push('\\');
                out.push(c);
            }
            _ if c.is_control() => {
                let code = u32::from(c);
                if code < 0x100 {
                    let _ = write!(out, "\\x{code:02x}");
                } else {
                    let _ = write!(out, "\\u{code:04x}");
                }
            }
            _ => out.push(c),
        }
    }
    out.push(quote);
    out
}

fn entry(
    path: &Path,
    index: usize,
    value: &Json,
) -> Result<Regression, RegressionsError> {
    let bad = |why: &str| {
        RegressionsError::new(format!(
            "Entry {index} of the regressions file {} {why}",
            path.display()
        ))
    };
    let Json::Object(entries) = value else {
        return Err(bad(&format!(
            "must be an object with the keys {}",
            KEYS.join(", ")
        )));
    };
    if keys(entries) != KEYS.into_iter().collect() {
        return Err(bad(&format!(
            "must be an object with the keys {}",
            KEYS.join(", ")
        )));
    }
    let field = |key| get(entries, key).expect("the keys were checked");
    let Json::Str(desc) = field("property") else {
        return Err(bad(
            "names its property with something other than a string",
        ));
    };
    let Json::Int(seed) = field("seed") else {
        return Err(bad(&format!(
            "has a seed that is not a natural number: {}",
            repr(field("seed"))
        )));
    };
    let attempt = match field("attempt") {
        Json::Int(attempt) => usize::try_from(*attempt).ok(),
        _ => None,
    };
    let Some(attempt) = attempt else {
        return Err(bad(&format!(
            "has an attempt that is not a natural number: {}",
            repr(field("attempt"))
        )));
    };
    let Some(drawn) = texts(field("drawn")) else {
        return Err(bad("has drawn arguments that are not strings by name"));
    };
    let Some(arguments) = texts(field("arguments")) else {
        return Err(bad("has arguments that are not strings by name"));
    };
    let exception = match field("exception") {
        Json::Null => None,
        Json::Str(text) => Some(text.clone()),
        _ => {
            return Err(bad(
                "has an exception that is neither a string nor null",
            ));
        }
    };
    Ok(Regression {
        desc: desc.clone(),
        seed: *seed,
        attempt,
        drawn,
        arguments,
        exception,
    })
}

/// The regressions recorded in the file at `path`, in the order
/// recorded; none when the file does not exist.
///
/// # Errors
///
/// When the file cannot be read or is not a regressions file of this
/// version, naming the file and what is wrong with it.
pub fn load(path: &Path) -> Result<Vec<Regression>, RegressionsError> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            return Ok(Vec::new());
        }
        Err(error) => {
            return Err(RegressionsError::new(format!(
                "Cannot read the regressions file {}: {error}",
                path.display()
            )));
        }
    };
    let data = json::parse(&text).map_err(|error| {
        RegressionsError::new(format!(
            "Cannot read the regressions file {}: {error}",
            path.display()
        ))
    })?;
    let entries = match &data {
        Json::Object(entries)
            if get(entries, "format") == Some(&Json::Str(FORMAT.into())) =>
        {
            entries
        }
        _ => {
            return Err(RegressionsError::new(format!(
                "{} is not a regressions file: its \"format\" is not \
                 \"{FORMAT}\"",
                path.display()
            )));
        }
    };
    let allowed: BTreeSet<&str> = TOP_KEYS.into_iter().collect();
    let unknown: Vec<&str> =
        keys(entries).difference(&allowed).copied().collect();
    if !unknown.is_empty() {
        return Err(RegressionsError::new(format!(
            "The regressions file {} has unknown keys: {}",
            path.display(),
            unknown.join(", ")
        )));
    }
    let version = get(entries, "version");
    // As in Python, where 2.0 == 2.
    #[allow(clippy::float_cmp, clippy::cast_precision_loss)]
    let current = match version {
        Some(Json::Int(version)) => *version == VERSION,
        Some(Json::Float(version)) => *version == VERSION as f64,
        _ => false,
    };
    if !current {
        #[allow(clippy::float_cmp)]
        let first = matches!(version, Some(Json::Int(1)))
            || matches!(version, Some(Json::Float(v)) if *v == 1.0);
        let old = if first {
            ". Version 1 entries do not record what their attempts drew, \
             so a replay cannot tell whether they are stale; remove the \
             file and record the failures again"
        } else {
            ""
        };
        return Err(RegressionsError::new(format!(
            "The regressions file {} has version {}; this version of \
             minigun reads version {VERSION}{old}",
            path.display(),
            version.map_or("None".to_string(), repr)
        )));
    }
    let Some(Json::Array(items)) = get(entries, "regressions") else {
        return Err(RegressionsError::new(format!(
            "The regressions file {} has no list of \"regressions\"",
            path.display()
        )));
    };
    items
        .iter()
        .enumerate()
        .map(|(index, item)| entry(path, index, item))
        .collect()
}

fn texts_json(texts: &[(String, String)]) -> Json {
    Json::Object(
        texts
            .iter()
            .map(|(name, text)| (name.clone(), Json::Str(text.clone())))
            .collect(),
    )
}

/// Write `regressions` to the file at `path` through a temporary file
/// beside it, creating its directory when missing.
fn save(
    path: &Path,
    regressions: &[Regression],
) -> Result<(), RegressionsError> {
    let document = Json::Object(vec![
        ("format".into(), Json::Str(FORMAT.into())),
        ("version".into(), Json::Int(VERSION)),
        ("note".into(), Json::Str(NOTE.into())),
        (
            "regressions".into(),
            Json::Array(
                regressions
                    .iter()
                    .map(|regression| {
                        Json::Object(vec![
                            (
                                "property".into(),
                                Json::Str(regression.desc.clone()),
                            ),
                            ("seed".into(), Json::Int(regression.seed)),
                            ("attempt".into(), Json::count(regression.attempt)),
                            ("drawn".into(), texts_json(&regression.drawn)),
                            (
                                "arguments".into(),
                                texts_json(&regression.arguments),
                            ),
                            (
                                "exception".into(),
                                regression
                                    .exception
                                    .clone()
                                    .map_or(Json::Null, Json::Str),
                            ),
                        ])
                    })
                    .collect(),
            ),
        ),
    ]);
    for regression in regressions {
        for (field, texts) in [
            ("drawn", &regression.drawn),
            ("arguments", &regression.arguments),
        ] {
            let names: BTreeSet<&str> =
                texts.iter().map(|(name, _)| name.as_str()).collect();
            if names.len() < texts.len() {
                return Err(RegressionsError::new(format!(
                    "Cannot write the regressions file {}: the {field} of \
                     an entry of \"{}\" names a parameter twice",
                    path.display(),
                    regression.desc
                )));
            }
        }
    }
    let failed = |error: std::io::Error| {
        RegressionsError::new(format!(
            "Cannot write the regressions file {}: {error}",
            path.display()
        ))
    };
    // Named for the process, so that runs in two processes do not write
    // one temporary file; within a process, `record` holds a lock.
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}.tmp", std::process::id()));
    let temporary = path.with_file_name(name);
    crate::atomic::write(path, &temporary, document.document().as_bytes())
        .map_err(|error| match error {
            crate::atomic::WriteError::CreateDir { source, .. }
            | crate::atomic::WriteError::Write(source)
            | crate::atomic::WriteError::Rename(source) => failed(source),
        })
}

/// Add `regression` to the file at `path`, creating the file and its
/// directory when missing.
///
/// Returns whether it was added: `false` when the file already records
/// the same draw (the same [`Regression::key`]). The file is read and
/// written whole under a lock held by every `record` of the process, so
/// threads recording into one file, such as `#[test]`s calling
/// [`check_with`](crate::check_with), keep each other's entries;
/// processes recording into one file at once are not coordinated.
///
/// # Errors
///
/// When the existing file cannot be read, or the file cannot be written.
pub fn record(
    path: &Path,
    regression: &Regression,
) -> Result<bool, RegressionsError> {
    static RECORDING: Mutex<()> = Mutex::new(());
    // A panic while holding the lock leaves no file half written: the
    // file is replaced by a rename.
    let _held = RECORDING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut regressions = load(path)?;
    if regressions
        .iter()
        .any(|entry| entry.key() == regression.key())
    {
        return Ok(false);
    }
    regressions.push(regression.clone());
    save(path, &regressions)?;
    Ok(true)
}

/// Check that every regression names a property of a specification,
/// given the descriptions of all its properties.
///
/// An entry of a property that was renamed or removed would otherwise
/// never be replayed again, and the bug it records would silently lose
/// its coverage.
///
/// # Errors
///
/// When a regression names another property, naming the file (`path`,
/// where the regressions were loaded from) and those properties.
pub fn check_properties<'a>(
    path: &Path,
    regressions: &[Regression],
    descs: impl IntoIterator<Item = &'a str>,
) -> Result<(), RegressionsError> {
    let defined: BTreeSet<&str> = descs.into_iter().collect();
    let unknown: BTreeSet<&str> = regressions
        .iter()
        .map(|entry| entry.desc.as_str())
        .filter(|desc| !defined.contains(desc))
        .collect();
    if unknown.is_empty() {
        return Ok(());
    }
    let names: Vec<String> =
        unknown.iter().map(|desc| format!("\"{desc}\"")).collect();
    Err(RegressionsError::new(format!(
        "The regressions file {} records counterexamples of properties \
         the specification does not define: {}; rename or remove their \
         entries",
        path.display(),
        names.join(", ")
    )))
}

/// Check that every regressions file in `directory` is the file of one
/// of the test `modules` a runner defines, given all their names.
///
/// The file of a module that was renamed or removed would otherwise
/// never be read again, and the bugs it records would silently lose
/// their coverage. Every module counts, run or not; a directory shared
/// by runners with other modules fails, so give each its own. Only the
/// directory's `.json` files count, links followed, and a missing
/// directory has none.
///
/// # Errors
///
/// When the directory holds the file of another module, naming the files,
/// or cannot be read.
pub fn check_modules<'a>(
    directory: &Path,
    modules: impl IntoIterator<Item = &'a str>,
) -> Result<(), RegressionsError> {
    let cannot = |error: std::io::Error| {
        RegressionsError::new(format!(
            "The regressions directory {} cannot be read: {error}",
            directory.display()
        ))
    };
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(cannot(error)),
    };
    let defined: BTreeSet<&str> = modules.into_iter().collect();
    let mut unknown = BTreeSet::new();
    for entry in entries {
        let path = entry.map_err(cannot)?.path();
        if path.extension().is_none_or(|extension| extension != "json") {
            continue;
        }
        // Through a link, as the file would be read; an error is
        // reported, not taken for something else.
        if !fs::metadata(&path).map_err(cannot)?.is_file() {
            continue;
        }
        let known = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .is_some_and(|stem| defined.contains(stem));
        if !known {
            let name = path.file_name().unwrap_or_default();
            unknown.insert(name.to_string_lossy().into_owned());
        }
    }
    if unknown.is_empty() {
        return Ok(());
    }
    let names: Vec<String> =
        unknown.iter().map(|name| format!("\"{name}\"")).collect();
    Err(RegressionsError::new(format!(
        "The regressions directory {} holds the files of test modules the \
         run does not define: {}; rename or remove them",
        directory.display(),
        names.join(", ")
    )))
}

#[cfg(test)]
mod tests {
    use super::{Regression, repr, save};
    use crate::json::parse;

    fn texts(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(name, text)| ((*name).to_string(), (*text).to_string()))
            .collect()
    }

    #[test]
    fn threads_recording_into_one_file_keep_every_entry() {
        let dir = std::env::temp_dir()
            .join("minigun-unit")
            .join(format!("threads-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("m.json");
        let threads: Vec<_> = (0..8u64)
            .map(|thread| {
                let path = path.clone();
                std::thread::spawn(move || {
                    for attempt in 0..10 {
                        let entry = super::Regression::new(
                            "p",
                            thread,
                            attempt,
                            Vec::new(),
                            Vec::new(),
                            None,
                        );
                        assert_eq!(super::record(&path, &entry), Ok(true));
                    }
                })
            })
            .collect();
        for thread in threads {
            thread.join().expect("no thread panicked");
        }
        assert_eq!(super::load(&path).map(|entries| entries.len()), Ok(80));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn files_are_written_as_minigun_py_writes_them() {
        // The entries of tools/golden/regressions.py.
        let entries = [
            Regression::new(
                "reversing twice is the identity",
                42,
                7,
                texts(&[("xs", "[1, 0]"), ("flag", "true")]),
                texts(&[("xs", "[1, 0]"), ("flag", "true")]),
                None,
            ),
            Regression::new(
                "a \"quoted\" law \\ with\ttabs",
                u64::MAX,
                0,
                texts(&[("_0", "\"line\nbreak \u{e9} \u{1f600} \u{c}\u{8}\"")]),
                Vec::new(),
                Some("panicked at src/lib.rs:3:5: boom\nsecond line".into()),
            ),
        ];
        let directory = std::env::temp_dir()
            .join(format!("minigun-unit-regressions-{}", std::process::id()));
        let path = directory.join("golden.json");
        save(&path, &entries).expect("written");
        let written = std::fs::read_to_string(&path).expect("read");
        let _ = std::fs::remove_dir_all(&directory);
        assert_eq!(written, include_str!("golden/regressions.json"));
    }

    #[test]
    fn values_are_rendered_as_python_renders_them() {
        let cases = [
            ("null", "None"),
            ("true", "True"),
            ("7", "7"),
            ("-1", "-1"),
            ("18446744073709551616", "18446744073709551616"),
            ("1.0", "1.0"),
            ("1e2", "100.0"),
            ("1e20", "1e+20"),
            (r#""5""#, "'5'"),
            (r#""it's""#, "\"it's\""),
            (r#""a'b\"c\\\n\u0001\u0085""#, "'a\\'b\"c\\\\\\n\\x01\\x85'"),
            (r#"[1, [], {"a": [true]}]"#, "[1, [], {'a': [True]}]"),
        ];
        for (text, expected) in cases {
            let value = parse(text).expect("JSON");
            assert_eq!(repr(&value), expected, "{text}");
        }
    }

    #[test]
    fn check_modules_handles_file_as_directory_and_symlinks() {
        let base = std::env::temp_dir()
            .join("minigun-unit")
            .join(format!("check-modules-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).expect("base");

        // A regular file passed as the regressions directory is unreadable.
        let file = base.join("not-a-dir");
        std::fs::write(&file, "").expect("file");
        let err = super::check_modules(&file, []).expect_err("not a dir");
        assert!(err.message().contains("cannot be read"), "{err}");

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let dir = base.join("regs");
            std::fs::create_dir_all(&dir).expect("regs");
            let target = base.join("target.json");
            std::fs::write(&target, "").expect("target");
            symlink(&target, dir.join("linked.json")).expect("symlink");

            // Symlink to a regular .json file counts as that module's file.
            assert!(super::check_modules(&dir, ["linked"]).is_ok());
            let err =
                super::check_modules(&dir, []).expect_err("unknown symlink");
            assert!(err.message().contains("\"linked.json\""), "{err}");

            // A broken .json symlink is reported as unreadable, not skipped.
            symlink(base.join("missing.json"), dir.join("broken.json"))
                .expect("broken symlink");
            let err = super::check_modules(&dir, ["linked", "broken"])
                .expect_err("broken symlink");
            assert!(err.message().contains("cannot be read"), "{err}");
        }

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn save_overwrites_cleanly_and_cleans_temp_on_failure() {
        let base = std::env::temp_dir()
            .join("minigun-unit")
            .join(format!("save-lockin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).expect("base");

        // Nested creation and overwrite.
        let nested = base.join("a/b/spec.json");
        let first = [Regression::new(
            "p",
            1,
            0,
            texts(&[("x", "1")]),
            texts(&[("x", "1")]),
            None,
        )];
        let second = [Regression::new(
            "p",
            2,
            1,
            texts(&[("x", "2")]),
            texts(&[("x", "2")]),
            None,
        )];
        save(&nested, &first).expect("initial nested save");
        assert_eq!(super::load(&nested).unwrap(), first);
        save(&nested, &second).expect("overwrite nested save");
        assert_eq!(super::load(&nested).unwrap(), second);

        // CreateDir failure: parent is a regular file.
        let file_as_dir = base.join("file-parent");
        std::fs::write(&file_as_dir, "x").unwrap();
        let err = save(&file_as_dir.join("spec.json"), &first)
            .expect_err("parent is a file");
        assert!(
            err.message()
                .starts_with("Cannot write the regressions file "),
            "{err}"
        );

        // Rename failure: target is a non-empty directory; temp file removed.
        let rename_dir = base.join("rename-fail");
        let target_dir = rename_dir.join("spec.json");
        std::fs::create_dir_all(&target_dir).unwrap();
        std::fs::write(target_dir.join("keep"), "x").unwrap();
        let err = save(&target_dir, &first).expect_err("target is a dir");
        assert!(
            err.message()
                .starts_with("Cannot write the regressions file "),
            "{err}"
        );
        let remaining: Vec<_> = std::fs::read_dir(&rename_dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(remaining, vec!["spec.json"]);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn save_and_record_accept_bare_filename_in_working_directory() {
        if std::env::var_os("MINIGUN_TEST_REGRESSIONS_BARE_SAVE").is_some() {
            let bare = std::path::Path::new("spec.json");
            let entry = Regression::new(
                "p",
                7,
                0,
                texts(&[("x", "1")]),
                texts(&[("x", "1")]),
                None,
            );
            save(bare, std::slice::from_ref(&entry)).expect("bare save");
            assert_eq!(super::load(bare).unwrap(), vec![entry.clone()]);
            let second = Regression::new(
                "p",
                8,
                1,
                texts(&[("x", "2")]),
                texts(&[("x", "2")]),
                None,
            );
            assert_eq!(super::record(bare, &second), Ok(true));
            assert_eq!(super::load(bare).unwrap(), vec![entry, second]);
            return;
        }

        let base = std::env::temp_dir()
            .join("minigun-unit")
            .join(format!("regressions-bare-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).expect("base");
        let status = std::process::Command::new(
            std::env::current_exe().expect("test binary"),
        )
        .current_dir(&base)
        .env("MINIGUN_TEST_REGRESSIONS_BARE_SAVE", "1")
        .args([
            "--exact",
            "regressions::tests::save_and_record_accept_bare_filename_in_working_directory",
            "--nocapture",
        ])
        .status()
        .expect("spawn child");
        assert!(status.success(), "bare regressions child test failed");
        let entries: Vec<_> = std::fs::read_dir(&base)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries, vec!["spec.json"]);
        let _ = std::fs::remove_dir_all(&base);
    }
}
