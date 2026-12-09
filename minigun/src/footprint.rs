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

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt::{self, Write as _};
use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::json::{self, Json};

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
pub(crate) const SKIPPED_DIRS: [&str; 5] =
    [".git", ".minigun", ".venv", "target", "venv"];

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

const SHA256_K: [u32; 64] = [
    0x428a_2f98,
    0x7137_4491,
    0xb5c0_fbcf,
    0xe9b5_dba5,
    0x3956_c25b,
    0x59f1_11f1,
    0x923f_82a4,
    0xab1c_5ed5,
    0xd807_aa98,
    0x1283_5b01,
    0x2431_85be,
    0x550c_7dc3,
    0x72be_5d74,
    0x80de_b1fe,
    0x9bdc_06a7,
    0xc19b_f174,
    0xe49b_69c1,
    0xefbe_4786,
    0x0fc1_9dc6,
    0x240c_a1cc,
    0x2de9_2c6f,
    0x4a74_84aa,
    0x5cb0_a9dc,
    0x76f9_88da,
    0x983e_5152,
    0xa831_c66d,
    0xb003_27c8,
    0xbf59_7fc7,
    0xc6e0_0bf3,
    0xd5a7_9147,
    0x06ca_6351,
    0x1429_2967,
    0x27b7_0a85,
    0x2e1b_2138,
    0x4d2c_6dfc,
    0x5338_0d13,
    0x650a_7354,
    0x766a_0abb,
    0x81c2_c92e,
    0x9272_2c85,
    0xa2bf_e8a1,
    0xa81a_664b,
    0xc24b_8b70,
    0xc76c_51a3,
    0xd192_e819,
    0xd699_0624,
    0xf40e_3585,
    0x106a_a070,
    0x19a4_c116,
    0x1e37_6c08,
    0x2748_774c,
    0x34b0_bcb5,
    0x391c_0cb3,
    0x4ed8_aa4a,
    0x5b9c_ca4f,
    0x682e_6ff3,
    0x748f_82ee,
    0x78a5_636f,
    0x84c8_7814,
    0x8cc7_0208,
    0x90be_fffa,
    0xa450_6ceb,
    0xbef9_a3f7,
    0xc671_78f2,
];

/// Pure-Rust SHA-256 (FIPS 180-4), returned as 64 lowercase hex digits.
#[must_use]
pub(crate) fn sha256_hex(data: &[u8]) -> String {
    let mut state: [u32; 8] = [
        0x6a09_e667,
        0xbb67_ae85,
        0x3c6e_f372,
        0xa54f_f53a,
        0x510e_527f,
        0x9b05_688c,
        0x1f83_d9ab,
        0x5be0_cd19,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity((data.len() + 9).div_ceil(64) * 64);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    let (blocks, _) = padded.as_chunks::<64>();
    for block in blocks {
        sha256_compress(&mut state, block);
    }

    let mut hex = String::with_capacity(64);
    for word in state {
        let _ = write!(hex, "{word:08x}");
    }
    hex
}

#[allow(clippy::many_single_char_names)]
fn sha256_compress(state: &mut [u32; 8], block: &[u8; 64]) {
    let mut w = [0u32; 64];
    let (words, _) = block.as_chunks::<4>();
    for (index, word) in words.iter().enumerate() {
        w[index] = u32::from_be_bytes(*word);
    }
    for i in 16..64 {
        let s0 = w[i - 15].rotate_right(7)
            ^ w[i - 15].rotate_right(18)
            ^ (w[i - 15] >> 3);
        let s1 = w[i - 2].rotate_right(17)
            ^ w[i - 2].rotate_right(19)
            ^ (w[i - 2] >> 10);
        w[i] = w[i - 16]
            .wrapping_add(s0)
            .wrapping_add(w[i - 7])
            .wrapping_add(s1);
    }
    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
    for i in 0..64 {
        let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let ch = (e & f) ^ ((!e) & g);
        let temp1 = h
            .wrapping_add(s1)
            .wrapping_add(ch)
            .wrapping_add(SHA256_K[i])
            .wrapping_add(w[i]);
        let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
        let maj = (a & b) ^ (a & c) ^ (b & c);
        let temp2 = s0.wrapping_add(maj);

        h = g;
        g = f;
        f = e;
        e = d.wrapping_add(temp1);
        d = c;
        c = b;
        b = a;
        a = temp1.wrapping_add(temp2);
    }
    for (slot, delta) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
        *slot = slot.wrapping_add(delta);
    }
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
        if rel.components().any(|comp| {
            matches!(
                comp,
                Component::Normal(name)
                    if name
                        .to_str()
                        .is_some_and(|s| SKIPPED_DIRS.contains(&s))
            )
        }) {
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

fn keys(entries: &[(String, Json)]) -> BTreeSet<&str> {
    entries.iter().map(|(k, _)| k.as_str()).collect()
}

fn get<'a>(entries: &'a [(String, Json)], key: &str) -> Option<&'a Json> {
    entries.iter().find(|(k, _)| k == key).map(|(_, v)| v)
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
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|error| {
            FootprintError::new(format!(
                "Could not create directory {}: {error}",
                parent.display()
            ))
        })?;
    }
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
    if let Err(error) = fs::write(&tmp, doc.as_bytes()) {
        let _ = fs::remove_file(&tmp);
        return Err(FootprintError::new(format!(
            "Could not write footprints file {}: {error}",
            path.display()
        )));
    }
    if let Err(error) = fs::rename(&tmp, path) {
        #[cfg(windows)]
        {
            let _ = fs::remove_file(path);
            if fs::rename(&tmp, path).is_ok() {
                return Ok(());
            }
        }
        let _ = fs::remove_file(&tmp);
        return Err(FootprintError::new(format!(
            "Could not replace footprints file {}: {error}",
            path.display()
        )));
    }
    Ok(())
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

/// Toolchain-matched `llvm-profdata` and `llvm-cov` binaries.
#[derive(Clone, Debug)]
pub(crate) struct LlvmTools {
    profdata: PathBuf,
    cov: PathBuf,
}

/// Locate the rustup `llvm-tools` binaries matching the active `rustc`.
pub(crate) fn find_llvm_tools() -> Result<LlvmTools, FootprintError> {
    let rustc = std::env::var_os("RUSTC")
        .unwrap_or_else(|| std::ffi::OsString::from("rustc"));
    let sysroot_out = Command::new(&rustc)
        .args(["--print", "sysroot"])
        .output()
        .map_err(|error| {
            FootprintError::new(format!(
                "Could not run `rustc --print sysroot` to locate llvm-tools: \
                 {error}"
            ))
        })?;
    if !sysroot_out.status.success() {
        return Err(FootprintError::new(
            "`rustc --print sysroot` failed; cannot locate llvm-tools",
        ));
    }
    let sysroot =
        PathBuf::from(String::from_utf8_lossy(&sysroot_out.stdout).trim());
    let version_out = Command::new(&rustc).arg("-vV").output().ok();
    let host = version_out.as_ref().and_then(|out| {
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .find_map(|line| line.strip_prefix("host: "))
            .map(str::trim)
            .map(ToString::to_string)
    });

    let profdata_name = if cfg!(windows) {
        "llvm-profdata.exe"
    } else {
        "llvm-profdata"
    };
    let cov_name = if cfg!(windows) {
        "llvm-cov.exe"
    } else {
        "llvm-cov"
    };

    let mut candidate_bins = Vec::new();
    if let Some(triple) = host {
        candidate_bins
            .push(sysroot.join("lib").join("rustlib").join(triple).join("bin"));
    }
    if let Ok(entries) = fs::read_dir(sysroot.join("lib").join("rustlib")) {
        for entry in entries.flatten() {
            let bin = entry.path().join("bin");
            if !candidate_bins.contains(&bin) {
                candidate_bins.push(bin);
            }
        }
    }
    for bin in candidate_bins {
        let profdata = bin.join(profdata_name);
        let cov = bin.join(cov_name);
        if profdata.is_file() && cov.is_file() {
            return Ok(LlvmTools { profdata, cov });
        }
    }
    Err(FootprintError::new(
        "Recording footprints requires rustup's llvm-tools component \
         (`llvm-profdata` and `llvm-cov`). Install it with:\n  \
         rustup component add llvm-tools",
    ))
}

/// Extract the covered project files from one worker's `.profraw` profile.
pub(crate) fn extract_covered_files(
    tools: &LlvmTools,
    exe: &Path,
    profraw: &Path,
    root: &Path,
) -> Result<Vec<String>, FootprintError> {
    let profdata = profraw.with_extension("profdata");
    let merge = Command::new(&tools.profdata)
        .args(["merge", "-sparse"])
        .arg(profraw)
        .arg("-o")
        .arg(&profdata)
        .output()
        .map_err(|error| {
            FootprintError::new(format!(
                "Could not run {}: {error}",
                tools.profdata.display()
            ))
        })?;
    if !merge.status.success() {
        let _ = fs::remove_file(&profdata);
        return Err(FootprintError::new(format!(
            "llvm-profdata merge failed: {}",
            String::from_utf8_lossy(&merge.stderr).trim()
        )));
    }
    let export = Command::new(&tools.cov)
        .args(["export", "--summary-only"])
        .arg(exe)
        .arg("--instr-profile")
        .arg(&profdata)
        .output();
    let _ = fs::remove_file(&profdata);
    let export = export.map_err(|error| {
        FootprintError::new(format!(
            "Could not run {}: {error}",
            tools.cov.display()
        ))
    })?;
    if !export.status.success() {
        return Err(FootprintError::new(format!(
            "llvm-cov export failed: {}",
            String::from_utf8_lossy(&export.stderr).trim()
        )));
    }
    let stdout = String::from_utf8_lossy(&export.stdout);
    let filenames = parse_cov_export_files(&stdout)?;
    let kept = project_files(root, &filenames);
    if !filenames.is_empty() && kept.is_empty() {
        return Err(FootprintError::new(format!(
            "No covered source files resolved under {} (check current \
             working directory or --remap-path-prefix)",
            root.display()
        )));
    }
    Ok(kept)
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

/// Parse the filenames with `summary.regions.covered > 0` from `llvm-cov
/// export --summary-only` JSON output.
fn parse_cov_export_files(text: &str) -> Result<Vec<String>, FootprintError> {
    let parsed = json::parse(text).map_err(|error| {
        FootprintError::new(format!(
            "Could not parse llvm-cov export JSON: {error}"
        ))
    })?;
    let Json::Object(top) = &parsed else {
        return Err(FootprintError::new(
            "llvm-cov export JSON was not an object",
        ));
    };
    let Some(Json::Array(data)) = get(top, "data") else {
        return Err(FootprintError::new(
            "llvm-cov export JSON missing `data` array",
        ));
    };
    let mut covered = Vec::new();
    for entry in data {
        let Json::Object(obj) = entry else {
            continue;
        };
        let Some(Json::Array(files)) = get(obj, "files") else {
            continue;
        };
        for file in files {
            let Json::Object(fobj) = file else {
                continue;
            };
            let Some(Json::Str(name)) = get(fobj, "filename") else {
                continue;
            };
            let Some(Json::Object(summary)) = get(fobj, "summary") else {
                continue;
            };
            let Some(Json::Object(regions)) = get(summary, "regions") else {
                continue;
            };
            if matches!(get(regions, "covered"), Some(Json::Int(n)) if *n > 0) {
                covered.push(name.clone());
            }
        }
    }
    Ok(covered)
}

#[cfg(test)]
mod tests {
    use super::{
        Changes, FORMAT, Footprint, VERSION, affected, digest, load,
        parse_cov_export_files, project_files, save, sha256_hex, update,
    };
    use std::collections::{BTreeMap, BTreeSet};
    use std::fs;
    use std::path::PathBuf;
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
    fn sha256_matches_nist_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(
                b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"
            ),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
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
    fn parse_cov_export_keeps_only_covered_files() {
        let sample = r#"{
            "data": [{
                "files": [
                    {"filename": "/proj/src/hit.rs", "summary": {"regions": {"count": 10, "covered": 3}}},
                    {"filename": "/proj/src/miss.rs", "summary": {"regions": {"count": 5, "covered": 0}}}
                ]
            }]
        }"#;
        assert_eq!(
            parse_cov_export_files(sample).unwrap(),
            vec!["/proj/src/hit.rs"]
        );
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
