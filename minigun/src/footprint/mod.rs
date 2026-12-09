//! Footprints: the project files each property runs.
//!
//! A run with `--footprints FILE` records, for every property evaluated in an
//! instrumented build (`RUSTFLAGS="-C instrument-coverage"`), the project
//! files whose code executed while that property ran. A later run given
//! changed files (`--since REF` or `--changed PATH`) then evaluates only the
//! properties those changes reach ([`affected`]).
//!
//! Each footprint carries a SHA-256 [`digest`] of its recorded files' contents;
//! a property whose recorded files changed since recording is re-evaluated
//! regardless of the changes passed, so a footprint from another branch never
//! hides a failure. Non-body Rust edits (`const`, `static`, `struct`, `enum`,
//! `macro_rules!`, `const fn`, `use`, `mod`, proc-macro crates) or non-`.rs`
//! edits (`Cargo.toml`, `build.rs`, data files) conservatively select every
//! property.
//!
//! A footprints file is JSON, written atomically through a temporary file. It
//! belongs to one machine and checkout: keep it out of version control.

mod llvm;
mod sha256;

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt;
use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::json::{self, Json, get, keys};

pub(crate) use llvm::{LlvmTools, extract_covered_files, find_llvm_tools};
pub(crate) use sha256::sha256_hex;

/// The format tag of a footprints file.
pub const FORMAT: &str = "minigun-footprints";

/// The version of the footprints file format this module writes and reads.
pub const VERSION: u64 = 1;

const NOTE: &str = "The project files each property ran, recorded by minigun \
    to select the properties that changes reach. Local to this checkout; keep \
    it out of version control.";

const TOP_KEYS: [&str; 4] = ["format", "version", "note", "footprints"];
const ENTRY_KEYS: [&str; 4] = ["property", "module", "digest", "files"];

/// Directories under the project root whose files are never kept in footprints.
const SKIPPED_DIRS: [&str; 5] = [".git", ".minigun", ".venv", "target", "venv"];

/// Whether `path` passes through any directory omitted from footprints and
/// untracked-change scans (such as `.git`, `.minigun`, or `target`).
pub(crate) fn has_skipped_dir(path: &Path) -> bool {
    path.components().any(|comp| {
        matches!(
            comp,
            Component::Normal(name)
                if name.to_str().is_some_and(|s| SKIPPED_DIRS.contains(&s))
        )
    })
}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Error reading, writing, or extracting a footprints file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FootprintError {
    message: String,
}

impl FootprintError {
    pub(crate) fn new(message: impl Into<String>) -> FootprintError {
        FootprintError {
            message: message.into(),
        }
    }

    /// The reason the footprints operation failed.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for FootprintError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl Error for FootprintError {}

/// The project files a property ran when recorded.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Footprint {
    /// The test module defining the property.
    pub module: String,
    /// Sorted POSIX paths relative to the project root.
    pub files: Vec<String>,
    /// The [`digest`] of `files` when recorded.
    pub digest: String,
}

impl Footprint {
    /// Construct a [`Footprint`] with sorted, deduplicated `files`.
    #[must_use]
    pub fn new(
        module: impl Into<String>,
        files: impl IntoIterator<Item = impl Into<String>>,
        digest: impl Into<String>,
    ) -> Footprint {
        let mut sorted: Vec<String> =
            files.into_iter().map(Into::into).collect();
        sorted.sort();
        sorted.dedup();
        Footprint {
            module: module.into(),
            files: sorted,
            digest: digest.into(),
        }
    }
}

/// Files that changed, as POSIX paths relative to the project root.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Changes {
    /// Every changed file, added and removed ones included.
    pub files: BTreeSet<String>,
    /// Changed files with non-body or non-`.rs` edits (which conservatively
    /// reach every property).
    pub module_level: BTreeSet<String>,
    /// Where the changes came from, for reports (for example `"since main"`).
    pub source: String,
}

impl Changes {
    /// Construct a [`Changes`] set.
    ///
    /// # Panics
    ///
    /// Panics if `module_level` is not a subset of `files`.
    #[must_use]
    pub fn new(
        files: BTreeSet<String>,
        module_level: BTreeSet<String>,
        source: impl Into<String>,
    ) -> Changes {
        assert!(
            module_level.is_subset(&files),
            "module_level changes must be a subset of files"
        );
        Changes {
            files,
            module_level,
            source: source.into(),
        }
    }
}

/// The properties selected by [`affected`] for a set of [`Changes`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Selection {
    /// Descriptions of every property selected to run.
    pub selected: BTreeSet<String>,
    /// Selected properties that had no recorded footprint.
    pub unrecorded: BTreeSet<String>,
    /// Selected properties whose recorded files changed since recording.
    pub stale: BTreeSet<String>,
    /// Changed files that no recorded footprint depended on.
    pub unattributed: Vec<String>,
    /// Whether every property was selected conservatively because of
    /// non-body or non-`.rs` changes (`Changes::module_level` non-empty).
    pub fallback_all: bool,
}

/// Convert a relative `Path` to a POSIX `/`-separated string.
pub(crate) fn posix_path(path: &Path) -> String {
    let mut parts = Vec::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => parts.push(part.to_string_lossy()),
            Component::ParentDir => parts.push("..".into()),
            Component::CurDir | Component::RootDir | Component::Prefix(_) => {}
        }
    }
    parts.join("/")
}

/// Existing regular files under `root` among `filenames`, returned as sorted,
/// deduplicated POSIX paths relative to `root`.
///
/// Files outside `root`, non-existent paths, and entries under `.git`,
/// `.minigun`, `target`, `.venv`, or `venv` are omitted.
#[must_use]
pub fn project_files<I, S>(root: &Path, filenames: I) -> Vec<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let canonical_root =
        fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let mut kept = BTreeSet::new();
    for name in filenames {
        let raw = name.as_ref();
        if raw.is_empty() {
            continue;
        }
        let candidate = Path::new(raw);
        let resolved = if candidate.is_absolute() {
            fs::canonicalize(candidate).ok()
        } else {
            fs::canonicalize(canonical_root.join(candidate)).ok()
        };
        let Some(path) = resolved else {
            continue;
        };
        if !path.is_file() {
            continue;
        }
        let Ok(rel) = path.strip_prefix(&canonical_root) else {
            continue;
        };
        if has_skipped_dir(rel) {
            continue;
        }
        let posix = posix_path(rel);
        if !posix.is_empty() {
            kept.insert(posix);
        }
    }
    kept.into_iter().collect()
}

fn content_digest(root: &Path, file: &str) -> String {
    match fs::read(root.join(file)) {
        Ok(bytes) => sha256_hex(&bytes),
        Err(_) => "missing".to_string(),
    }
}

/// A digest of the contents of `files` relative to `root` that changes when
/// any file changes, appears, or disappears.
///
/// `cache` caches individual file hashes across repeated calls.
#[must_use]
pub fn digest<I, S>(
    root: &Path,
    files: I,
    cache: &mut BTreeMap<String, String>,
) -> String
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let sorted: BTreeSet<String> =
        files.into_iter().map(|s| s.as_ref().to_string()).collect();
    let mut buf = Vec::new();
    for file in sorted {
        let hash = cache
            .entry(file.clone())
            .or_insert_with(|| content_digest(root, &file));
        buf.extend_from_slice(file.as_bytes());
        buf.push(0x1f);
        buf.extend_from_slice(hash.as_bytes());
        buf.push(0x1e);
    }
    sha256_hex(&buf)
}

/// Load a footprints file; a missing file returns an empty map.
///
/// # Errors
///
/// Returns [`FootprintError`] if the file cannot be read or fails strict
/// schema validation.
pub fn load(
    path: &Path,
) -> Result<BTreeMap<String, Footprint>, FootprintError> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            return Ok(BTreeMap::new());
        }
        Err(error) => {
            return Err(FootprintError::new(format!(
                "Could not read footprints file {}: {error}",
                path.display()
            )));
        }
    };
    let value = json::parse(&text).map_err(|error| {
        FootprintError::new(format!(
            "Footprints file {} is not valid JSON: {error}",
            path.display()
        ))
    })?;
    let bad = |why: &str| {
        FootprintError::new(format!("Footprints file {} {why}", path.display()))
    };
    let Json::Object(top) = &value else {
        return Err(bad("must be a JSON object"));
    };
    let expected_top: BTreeSet<&str> = TOP_KEYS.into_iter().collect();
    if keys(top) != expected_top {
        return Err(bad(&format!(
            "must have the keys {}",
            TOP_KEYS.join(", ")
        )));
    }
    match get(top, "format") {
        Some(Json::Str(tag)) if tag == FORMAT => {}
        _ => {
            return Err(bad(&format!("must have format \"{FORMAT}\"")));
        }
    }
    match get(top, "version") {
        Some(Json::Int(v)) if *v == VERSION => {}
        _ => {
            return Err(bad(&format!("must have version {VERSION}")));
        }
    }
    if !matches!(get(top, "note"), Some(Json::Str(_))) {
        return Err(bad("must have a string note"));
    }
    let Some(Json::Array(items)) = get(top, "footprints") else {
        return Err(bad("must have an array of footprints"));
    };
    let expected_entry: BTreeSet<&str> = ENTRY_KEYS.into_iter().collect();
    let mut out = BTreeMap::new();
    for (index, item) in items.iter().enumerate() {
        let entry_err = |why: &str| {
            FootprintError::new(format!(
                "Entry {index} of footprints file {} {why}",
                path.display()
            ))
        };
        let Json::Object(fields) = item else {
            return Err(entry_err("must be a JSON object"));
        };
        if keys(fields) != expected_entry {
            return Err(entry_err(&format!(
                "must have the keys {}",
                ENTRY_KEYS.join(", ")
            )));
        }
        let Some(Json::Str(desc)) = get(fields, "property") else {
            return Err(entry_err("must have a string property"));
        };
        let Some(Json::Str(module)) = get(fields, "module") else {
            return Err(entry_err("must have a string module"));
        };
        let Some(Json::Str(dig)) = get(fields, "digest") else {
            return Err(entry_err("must have a string digest"));
        };
        let Some(Json::Array(raw_files)) = get(fields, "files") else {
            return Err(entry_err("must have an array of files"));
        };
        let mut files = Vec::with_capacity(raw_files.len());
        for raw in raw_files {
            let Json::Str(file) = raw else {
                return Err(entry_err("must list only string file paths"));
            };
            if !is_valid_relative_file(file) {
                return Err(entry_err(&format!(
                    "has invalid relative file path \"{file}\""
                )));
            }
            files.push(file.clone());
        }
        if out.contains_key(desc) {
            return Err(entry_err(&format!("duplicates property \"{desc}\"")));
        }
        out.insert(desc.clone(), Footprint::new(module, files, dig));
    }
    Ok(out)
}

/// Write `footprints` atomically to `path` (creating parent directories as
/// needed).
///
/// # Errors
///
/// Returns [`FootprintError`] if the directory or file cannot be written.
pub fn save(
    path: &Path,
    footprints: &BTreeMap<String, Footprint>,
) -> Result<(), FootprintError> {
    let items: Vec<Json> = footprints
        .iter()
        .map(|(desc, fp)| {
            Json::Object(vec![
                ("property".into(), Json::Str(desc.clone())),
                ("module".into(), Json::Str(fp.module.clone())),
                ("digest".into(), Json::Str(fp.digest.clone())),
                (
                    "files".into(),
                    Json::Array(
                        fp.files.iter().cloned().map(Json::Str).collect(),
                    ),
                ),
            ])
        })
        .collect();
    let doc = Json::Object(vec![
        ("format".into(), Json::Str(FORMAT.into())),
        ("version".into(), Json::Int(VERSION)),
        ("note".into(), Json::Str(NOTE.into())),
        ("footprints".into(), Json::Array(items)),
    ])
    .document();

    let n = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let file_name = path.file_name().map_or_else(
        || "footprints.json".to_string(),
        |n| n.to_string_lossy().into_owned(),
    );
    let tmp = path
        .with_file_name(format!(".{file_name}.{}.{n}.tmp", std::process::id()));
    crate::atomic::write(path, &tmp, doc.as_bytes()).map_err(
        |error| match error {
            crate::atomic::WriteError::CreateDir { dir, source } => {
                FootprintError::new(format!(
                    "Could not create directory {}: {source}",
                    dir.display()
                ))
            }
            crate::atomic::WriteError::Write(source) => {
                FootprintError::new(format!(
                    "Could not write footprints file {}: {source}",
                    path.display()
                ))
            }
            crate::atomic::WriteError::Rename(source) => {
                FootprintError::new(format!(
                    "Could not replace footprints file {}: {source}",
                    path.display()
                ))
            }
        },
    )
}

/// Merge newly recorded footprints into `footprints`.
///
/// When an evaluated property's previous footprint is still current (same
/// module and unchanged file digest), the two file sets are unioned so
/// different random paths accumulate. Footprints of properties no longer
/// defined by a module present in `properties` are dropped; modules absent
/// from `properties` are kept untouched.
#[must_use]
pub fn update(
    footprints: &BTreeMap<String, Footprint>,
    root: &Path,
    recorded: &BTreeMap<String, (String, Vec<String>)>,
    properties: &BTreeMap<String, BTreeSet<String>>,
) -> BTreeMap<String, Footprint> {
    let mut kept: BTreeMap<String, Footprint> = footprints
        .iter()
        .filter(|(desc, fp)| {
            properties
                .get(&fp.module)
                .is_none_or(|defined| defined.contains(*desc))
        })
        .map(|(desc, fp)| (desc.clone(), fp.clone()))
        .collect();
    let mut cache = BTreeMap::new();
    for (desc, (module, filenames)) in recorded {
        let mut files: BTreeSet<String> =
            project_files(root, filenames).into_iter().collect();
        if let Some(earlier) = kept.get(desc)
            && earlier.module == *module
            && digest(root, &earlier.files, &mut cache) == earlier.digest
        {
            for file in &earlier.files {
                if root.join(file).is_file() {
                    files.insert(file.clone());
                }
            }
        }
        let sorted: Vec<String> = files.into_iter().collect();
        let dig = digest(root, &sorted, &mut cache);
        kept.insert(desc.clone(), Footprint::new(module, sorted, dig));
    }
    kept
}

/// Select the properties among `descs` reached by `changes`.
///
/// A property is selected when:
/// - it has no footprint in `footprints` (`unrecorded`),
/// - any file of its footprint changed since recording (`stale`),
/// - `changes.module_level` is non-empty (conservative fallback: non-body
///   `.rs` or non-`.rs` edits select every property), or
/// - its recorded `files` intersect `changes.files`.
#[must_use]
pub fn affected<'a, I>(
    footprints: &BTreeMap<String, Footprint>,
    root: &Path,
    changes: &Changes,
    descs: I,
) -> Selection
where
    I: IntoIterator<Item = &'a str>,
{
    let fallback_all = !changes.module_level.is_empty();
    let mut selected = BTreeSet::new();
    let mut unrecorded = BTreeSet::new();
    let mut stale = BTreeSet::new();
    let mut cache = BTreeMap::new();

    let mut considered_fps = Vec::new();
    for desc in descs {
        let Some(fp) = footprints.get(desc) else {
            unrecorded.insert(desc.to_string());
            selected.insert(desc.to_string());
            continue;
        };
        considered_fps.push(fp);
        if digest(root, &fp.files, &mut cache) != fp.digest {
            stale.insert(desc.to_string());
            selected.insert(desc.to_string());
            continue;
        }
        if fallback_all || fp.files.iter().any(|f| changes.files.contains(f)) {
            selected.insert(desc.to_string());
        }
    }

    let unattributed = if fallback_all || considered_fps.is_empty() {
        Vec::new()
    } else {
        changes
            .files
            .iter()
            .filter(|file| {
                !considered_fps
                    .iter()
                    .any(|fp| fp.files.iter().any(|f| f == *file))
            })
            .cloned()
            .collect()
    };

    Selection {
        selected,
        unrecorded,
        stale,
        unattributed,
        fallback_all,
    }
}

fn is_valid_relative_file(file: &str) -> bool {
    if file.is_empty()
        || file.starts_with('/')
        || file.contains('\\')
        || matches!(file.as_bytes(), [b'A'..=b'Z' | b'a'..=b'z', b':', ..])
        || file
            .split('/')
            .any(|seg| seg.is_empty() || seg == "." || seg == "..")
    {
        return false;
    }
    let path = Path::new(file);
    if path.is_absolute() {
        return false;
    }
    path.components()
        .all(|comp| matches!(comp, Component::Normal(_)))
}

#[cfg(test)]
mod tests {
    use super::{
        Changes, FORMAT, Footprint, SKIPPED_DIRS, VERSION, affected, digest,
        has_skipped_dir, load, project_files, save, update,
    };
    use std::collections::{BTreeMap, BTreeSet};
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    static DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_root(label: &str) -> PathBuf {
        let n = DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "minigun-fp-test-{label}-{}-{n}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp root");
        dir
    }

    #[test]
    fn skipped_dirs_match_expected_components() {
        for dir in SKIPPED_DIRS {
            assert!(
                has_skipped_dir(Path::new(&format!("{dir}/file.rs"))),
                "expected {dir} to be skipped"
            );
            assert!(
                has_skipped_dir(Path::new(&format!("nested/{dir}/file.rs"))),
                "expected nested/{dir} to be skipped"
            );
        }
        assert!(!has_skipped_dir(Path::new("src/target_file.rs")));
        assert!(!has_skipped_dir(Path::new("src/lib.rs")));
    }

    #[test]
    fn project_files_filters_root_and_skipped_dirs() {
        let root = temp_root("project-files");
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join("target")).unwrap();
        fs::create_dir_all(root.join(".minigun")).unwrap();
        fs::write(root.join("src/a.rs"), "fn a() {}").unwrap();
        fs::write(root.join("target/gen.rs"), "fn g() {}").unwrap();
        fs::write(root.join(".minigun/tmp.rs"), "fn t() {}").unwrap();
        let outside = temp_root("outside");
        fs::write(outside.join("ext.rs"), "fn e() {}").unwrap();

        let kept = project_files(
            &root,
            [
                root.join("src/a.rs").to_string_lossy().into_owned(),
                "src/a.rs".to_string(),
                root.join("target/gen.rs").to_string_lossy().into_owned(),
                root.join(".minigun/tmp.rs").to_string_lossy().into_owned(),
                outside.join("ext.rs").to_string_lossy().into_owned(),
                "src/missing.rs".to_string(),
            ],
        );
        assert_eq!(kept, vec!["src/a.rs"]);
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&outside);
    }

    #[test]
    fn load_save_round_trip_and_strict_validation() {
        let root = temp_root("load-save");
        let path = root.join("sub/footprints.json");
        assert!(load(&path).unwrap().is_empty());

        let mut map = BTreeMap::new();
        map.insert(
            "prop a".to_string(),
            Footprint::new("m1", ["src/b.rs", "src/a.rs", "src/a.rs"], "abc"),
        );
        save(&path, &map).unwrap();
        let loaded = load(&path).unwrap();
        assert_eq!(loaded, map);
        assert_eq!(loaded["prop a"].files, vec!["src/a.rs", "src/b.rs"]);

        // Reject wrong format/version/keys/duplicates.
        fs::write(&path, "not json").unwrap();
        assert!(load(&path).is_err());

        fs::write(
            &path,
            format!(
                r#"{{"format":"wrong","version":{VERSION},"note":"","footprints":[]}}"#
            ),
        )
        .unwrap();
        assert!(load(&path).is_err());

        fs::write(
            &path,
            format!(
                r#"{{"format":"{FORMAT}","version":99,"note":"","footprints":[]}}"#
            ),
        )
        .unwrap();
        assert!(load(&path).is_err());

        fs::write(
            &path,
            format!(
                r#"{{"format":"{FORMAT}","version":{VERSION},"note":"","footprints":[
                    {{"property":"p","module":"m","digest":"d","files":[]}},
                    {{"property":"p","module":"m","digest":"d","files":[]}}
                ]}}"#
            ),
        )
        .unwrap();
        assert!(load(&path).is_err());
        // Reject invalid relative paths (empty, absolute, drive prefix, traversal, backslashes, empty segments).
        for bad in [
            "",
            "/etc/passwd",
            "C:foo.rs",
            "C:/foo.rs",
            "../outside.rs",
            "./dot.rs",
            "a//b.rs",
            r"a\\b.rs",
        ] {
            fs::write(
                &path,
                format!(
                    r#"{{"format":"{FORMAT}","version":{VERSION},"note":"","footprints":[
                        {{"property":"p","module":"m","digest":"d","files":["{bad}"]}}
                    ]}}"#
                ),
            )
            .unwrap();
            assert!(load(&path).is_err(), "expected error for {bad:?}");
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn update_merges_current_and_prunes_removed_properties() {
        let root = temp_root("update");
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("src/a.rs"), "v1").unwrap();
        fs::write(root.join("src/b.rs"), "v1").unwrap();

        let mut cache = BTreeMap::new();
        let d_a = digest(&root, ["src/a.rs"], &mut cache);
        let mut earlier = BTreeMap::new();
        earlier.insert(
            "keep".to_string(),
            Footprint::new("m1", ["src/a.rs"], &d_a),
        );
        earlier.insert(
            "removed".to_string(),
            Footprint::new("m1", ["src/a.rs"], &d_a),
        );
        earlier.insert(
            "other_mod".to_string(),
            Footprint::new("m2", ["src/a.rs"], &d_a),
        );

        let mut recorded = BTreeMap::new();
        recorded.insert(
            "keep".to_string(),
            ("m1".to_string(), vec!["src/b.rs".to_string()]),
        );
        let mut props = BTreeMap::new();
        props.insert("m1".to_string(), BTreeSet::from(["keep".to_string()]));

        let updated = update(&earlier, &root, &recorded, &props);
        assert_eq!(updated["keep"].files, vec!["src/a.rs", "src/b.rs"]);
        assert!(!updated.contains_key("removed"));
        assert!(updated.contains_key("other_mod"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn affected_selects_touched_unrecorded_stale_and_module_level() {
        let root = temp_root("affected");
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("src/a.rs"), "a1").unwrap();
        fs::write(root.join("src/b.rs"), "b1").unwrap();
        fs::write(root.join("src/c.rs"), "c1").unwrap();

        let mut cache = BTreeMap::new();
        let mut fps = BTreeMap::new();
        fps.insert(
            "p_a".to_string(),
            Footprint::new(
                "m",
                ["src/a.rs"],
                digest(&root, ["src/a.rs"], &mut cache),
            ),
        );
        fps.insert(
            "p_b".to_string(),
            Footprint::new(
                "m",
                ["src/b.rs"],
                digest(&root, ["src/b.rs"], &mut cache),
            ),
        );
        fps.insert(
            "p_stale".to_string(),
            Footprint::new("m", ["src/c.rs"], "wrong-digest"),
        );

        // Function-body change in src/a.rs + unrelated src/unused.rs.
        let body_changes = Changes::new(
            BTreeSet::from(["src/a.rs".into(), "src/unused.rs".into()]),
            BTreeSet::new(),
            "since main",
        );
        let sel = affected(
            &fps,
            &root,
            &body_changes,
            ["p_a", "p_b", "p_stale", "p_new"],
        );
        assert!(!sel.fallback_all);
        assert_eq!(
            sel.selected,
            BTreeSet::from(["p_a".into(), "p_stale".into(), "p_new".into()])
        );
        assert_eq!(sel.unrecorded, BTreeSet::from(["p_new".into()]));
        assert_eq!(sel.stale, BTreeSet::from(["p_stale".into()]));
        assert_eq!(sel.unattributed, vec!["src/unused.rs"]);

        // Module-level change conservatively selects every property.
        let mod_changes = Changes::new(
            BTreeSet::from(["Cargo.toml".into()]),
            BTreeSet::from(["Cargo.toml".into()]),
            "since main",
        );
        let sel_all = affected(
            &fps,
            &root,
            &mod_changes,
            ["p_a", "p_b", "p_stale", "p_new"],
        );
        assert!(sel_all.fallback_all);
        assert_eq!(sel_all.selected.len(), 4);
        assert_eq!(sel_all.unattributed, Vec::<String>::new());

        // When no considered property has a footprint, unattributed is empty.
        let sel_empty =
            affected(&BTreeMap::new(), &root, &body_changes, ["p_new"]);
        assert_eq!(sel_empty.unattributed, Vec::<String>::new());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn save_handles_bare_filename_overwrite_and_staged_errors() {
        if std::env::var_os("MINIGUN_TEST_FOOTPRINT_BARE_SAVE").is_some() {
            let mut fps = BTreeMap::new();
            fps.insert("p".into(), Footprint::new("m", ["src/a.rs"], "d1"));
            save(std::path::Path::new("footprints.json"), &fps)
                .expect("initial save");
            fps.insert("p2".into(), Footprint::new("m", ["src/b.rs"], "d2"));
            save(std::path::Path::new("footprints.json"), &fps)
                .expect("overwrite save");
            assert_eq!(
                load(std::path::Path::new("footprints.json")).unwrap(),
                fps
            );
            return;
        }

        let root = temp_root("save-lockin");
        fs::create_dir_all(&root).unwrap();

        // Bare relative filename in an isolated working directory.
        let bare_dir = root.join("bare");
        fs::create_dir_all(&bare_dir).unwrap();
        let status = std::process::Command::new(
            std::env::current_exe().expect("test binary"),
        )
        .current_dir(&bare_dir)
        .env("MINIGUN_TEST_FOOTPRINT_BARE_SAVE", "1")
        .args([
            "--exact",
            "footprint::tests::save_handles_bare_filename_overwrite_and_staged_errors",
            "--nocapture",
        ])
        .status()
        .expect("spawn child");
        assert!(status.success(), "bare filename child test failed");
        let entries: Vec<_> = fs::read_dir(&bare_dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries, vec!["footprints.json"]);

        // CreateDir failure: parent path is an existing regular file.
        let file_as_dir = root.join("not-a-dir");
        fs::write(&file_as_dir, "x").unwrap();
        let err = save(&file_as_dir.join("fp.json"), &BTreeMap::new())
            .expect_err("parent is a file");
        assert!(
            err.message().starts_with("Could not create directory "),
            "{err}"
        );

        // Rename failure: destination path is a non-empty directory; temp file
        // must be cleaned up.
        let rename_dir = root.join("rename-fail");
        let dest_dir = rename_dir.join("fp.json");
        fs::create_dir_all(&dest_dir).unwrap();
        fs::write(dest_dir.join("keep"), "x").unwrap();
        let err = save(&dest_dir, &BTreeMap::new()).expect_err("dest is a dir");
        assert!(
            err.message()
                .starts_with("Could not replace footprints file "),
            "{err}"
        );
        let remaining: Vec<_> = fs::read_dir(&rename_dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(remaining, vec!["fp.json"]);

        let _ = fs::remove_dir_all(&root);
    }
}
