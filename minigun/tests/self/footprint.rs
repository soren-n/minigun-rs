//! Properties of `minigun::footprint`: construction, `project_files`,
//! `digest`, `save`/`load` round-trips and validation, `update`, and
//! `affected`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use minigun::footprint::{
    self, Changes, FORMAT, Footprint, FootprintError, VERSION,
};
use minigun::generate::{
    Generator, bools, bounded_btree_sets, bounded_strings, bounded_vecs,
    choice, constant, one_of, tuples,
};
use minigun::{Spec, conj};

use crate::support::panic_message;

const LOWERCASE: &str = "abcdefghijklmnopqrstuvwxyz";

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Scratch {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir()
            .join("minigun-self")
            .join(format!("footprint-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create scratch dir");
        Scratch(path)
    }

    fn write(&self, rel: &str, bytes: &[u8]) {
        let full = self.0.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(&full, bytes).expect("write scratch file");
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn rel_paths() -> Generator<String> {
    one_of(&[
        "src/a.rs",
        "src/b.rs",
        "src/c.rs",
        "src/nested/d.rs",
        "src/nested/e.rs",
        "Cargo.toml",
        "tests/t.rs",
    ])
    .map(str::to_string)
}

fn prop_names() -> Generator<String> {
    one_of(&["p0", "p1", "p2", "p3", "p4", "p5"]).map(str::to_string)
}

fn module_names() -> Generator<String> {
    one_of(&["m0", "m1", "m2"]).map(str::to_string)
}

fn footprint_maps() -> Generator<BTreeMap<String, Footprint>> {
    bounded_vecs(
        0,
        5,
        tuples((
            bounded_strings(1, 8, LOWERCASE),
            bounded_strings(1, 6, LOWERCASE),
            bounded_vecs(0, 4, rel_paths()),
            bounded_strings(0, 16, "0123456789abcdef"),
        )),
    )
    .map(|entries| {
        entries
            .into_iter()
            .map(|(desc, module, files, digest)| {
                (desc, Footprint::new(module, files, digest))
            })
            .collect()
    })
}

fn is_hex64(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[minigun::prop(
    "Footprint::new sorts and deduplicates files",
    module = bounded_strings(1, 8, LOWERCASE),
    files = bounded_vecs(0, 10, rel_paths()),
    dig = bounded_strings(0, 16, "0123456789abcdef")
)]
fn footprint_new_sorts_dedups(
    module: String,
    files: Vec<String>,
    dig: String,
) -> bool {
    let expected: Vec<String> = files
        .iter()
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let fp = Footprint::new(module.clone(), files, dig.clone());
    fp.module == module && fp.digest == dig && fp.files == expected
}

#[minigun::prop(
    "Changes::new keeps subset and panics when module_level is not a subset",
    files = bounded_btree_sets(0, 5, rel_paths()),
    extra = rel_paths(),
    subset_flags = bounded_vecs(5, 5, bools()),
    source = bounded_strings(0, 10, LOWERCASE)
)]
fn changes_new_subset(
    files: BTreeSet<String>,
    extra: String,
    subset_flags: Vec<bool>,
    source: String,
) -> bool {
    let module_level: BTreeSet<String> = files
        .iter()
        .zip(subset_flags)
        .filter(|&(_, keep)| keep)
        .map(|(f, _)| f.clone())
        .collect();
    let valid =
        Changes::new(files.clone(), module_level.clone(), source.clone());
    let ok = valid.files == files
        && valid.module_level == module_level
        && valid.source == source;
    if !ok {
        return false;
    }
    if !files.contains(&extra) {
        let mut bad = module_level;
        bad.insert(extra);
        let msg = panic_message(|| {
            let _ = Changes::new(files.clone(), bad.clone(), "bad");
        });
        return msg.is_some_and(|m| m.contains("subset"));
    }
    true
}

#[minigun::prop(
    "project_files keeps only existing regular files outside skipped dirs",
    existing = bounded_btree_sets(0, 5, rel_paths()),
    skipped = one_of(&[".git", ".minigun", ".venv", "target", "venv"]).map(str::to_string),
    use_abs = bools(),
    attempts = 80
)]
fn project_files_filters(
    existing: BTreeSet<String>,
    skipped: &str,
    use_abs: bool,
) -> bool {
    let scratch = Scratch::new();
    for rel in &existing {
        scratch.write(rel, b"fn f() {}");
    }
    // Create a skipped-dir file, a directory, and an outside file.
    let skipped_rel = format!("{skipped}/inside.rs");
    scratch.write(&skipped_rel, b"fn ignored() {}");
    fs::create_dir_all(scratch.0.join("src/dir_only")).expect("mkdir");
    let outside = Scratch::new();
    outside.write("outside.rs", b"fn out() {}");

    let mut inputs: Vec<String> = existing
        .iter()
        .map(|rel| {
            if use_abs {
                scratch.0.join(rel).to_string_lossy().into_owned()
            } else {
                format!("./{rel}")
            }
        })
        .collect();
    // Duplicate an existing entry if present.
    if let Some(first) = existing.iter().next() {
        inputs.push(first.clone());
    }
    inputs.push(String::new());
    inputs.push(skipped_rel);
    inputs.push("src/dir_only".to_string());
    inputs.push("src/does_not_exist.rs".to_string());
    inputs.push(outside.0.join("outside.rs").to_string_lossy().into_owned());

    let got = footprint::project_files(&scratch.0, &inputs);
    let expected: Vec<String> = existing.into_iter().collect();
    got == expected
}

#[minigun::prop(
    "digest is order-independent, cache-equivalent, and sensitive to edits",
    files = bounded_vecs(1, 5, rel_paths()),
    contents = bounded_vecs(5, 5, bounded_strings(0, 20, LOWERCASE)),
    attempts = 80
)]
fn digest_laws(files: Vec<String>, contents: Vec<String>) -> bool {
    let scratch = Scratch::new();
    let unique: Vec<String> = files
        .iter()
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    for (i, rel) in unique.iter().enumerate() {
        scratch.write(rel, contents[i % contents.len()].as_bytes());
    }

    let mut reversed = files.clone();
    reversed.reverse();
    let mut duplicated = files.clone();
    duplicated.extend(files.iter().cloned());

    let mut fresh_a = BTreeMap::new();
    let mut fresh_b = BTreeMap::new();
    let mut shared = BTreeMap::new();
    let d1 = footprint::digest(&scratch.0, &files, &mut fresh_a);
    let d2 = footprint::digest(&scratch.0, &reversed, &mut fresh_b);
    let d3 = footprint::digest(&scratch.0, &duplicated, &mut shared);
    let d4 = footprint::digest(&scratch.0, &files, &mut shared);
    if !(is_hex64(&d1) && d1 == d2 && d1 == d3 && d1 == d4) {
        return false;
    }

    // Mutate the first file and check the digest changes.
    let target = &unique[0];
    let mut mutated = fs::read(scratch.0.join(target)).expect("read");
    mutated.push(b'!');
    scratch.write(target, &mutated);
    let mut after_edit = BTreeMap::new();
    let d_edit = footprint::digest(&scratch.0, &files, &mut after_edit);
    if d_edit == d1 {
        return false;
    }

    // Remove the first file and check the digest changes from both.
    fs::remove_file(scratch.0.join(target)).expect("remove");
    let mut after_rm = BTreeMap::new();
    let d_rm = footprint::digest(&scratch.0, &files, &mut after_rm);
    d_rm != d1 && d_rm != d_edit
}

#[minigun::prop(
    "save and load round-trip footprints and missing file loads empty",
    fps = footprint_maps(),
    attempts = 80
)]
fn save_load_round_trip(fps: BTreeMap<String, Footprint>) -> bool {
    let scratch = Scratch::new();
    let path = scratch.0.join("nested").join("footprints.json");
    if footprint::load(&path) != Ok(BTreeMap::new()) {
        return false;
    }
    if footprint::save(&path, &fps).is_err() {
        return false;
    }
    let loaded = footprint::load(&path);
    // Atomic save leaves no temporary siblings behind.
    let dir_entries: Vec<_> = fs::read_dir(path.parent().expect("parent"))
        .expect("read_dir")
        .filter_map(Result::ok)
        .collect();
    loaded == Ok(fps) && dir_entries.len() == 1
}

#[minigun::prop(
    "load rejects malformed JSON, bad schema, duplicate properties, bad paths",
    bad = choice(vec![
        constant("{not json".to_string()),
        constant("[]".to_string()),
        constant(format!(r#"{{"format":"wrong","version":{VERSION},"note":"","footprints":[]}}"#)),
        constant(format!(r#"{{"format":"{FORMAT}","version":999,"note":"","footprints":[]}}"#)),
        constant(format!(r#"{{"format":"{FORMAT}","version":{VERSION},"footprints":[]}}"#)),
        constant(format!(r#"{{"format":"{FORMAT}","version":{VERSION},"note":1,"footprints":[]}}"#)),
        constant(format!(r#"{{"format":"{FORMAT}","version":{VERSION},"note":"","footprints":{{}}}}"#)),
        constant(format!(
            r#"{{"format":"{FORMAT}","version":{VERSION},"note":"","footprints":[{{"property":"p","module":"m","digest":"d","files":[]}},{{"property":"p","module":"m","digest":"d","files":[]}}]}}"#
        )),
        one_of(&[
            "",
            "/abs.rs",
            "C:foo.rs",
            "C:/foo.rs",
            "a\\b.rs",
            "../up.rs",
            "./dot.rs",
            "a//b.rs",
        ])
            .map(|p| format!(
                r#"{{"format":"{FORMAT}","version":{VERSION},"note":"","footprints":[{{"property":"p","module":"m","digest":"d","files":["{}"]}}]}}"#,
                p.replace('\\', "\\\\")
            )),
    ]),
    attempts = 60
)]
fn load_rejects_invalid(bad: String) -> bool {
    let scratch = Scratch::new();
    let path = scratch.0.join("bad.json");
    fs::write(&path, bad.as_bytes()).expect("write");
    match footprint::load(&path) {
        Err(err) => {
            let _: &dyn std::error::Error = &err;
            let e: FootprintError = err;
            !e.message().is_empty() && e.to_string() == e.message()
        }
        Ok(_) => false,
    }
}

#[minigun::prop(
    "update unions unchanged footprints, replaces stale/moved, prunes removed",
    prior_files = bounded_btree_sets(1, 3, rel_paths()),
    new_files = bounded_btree_sets(1, 3, rel_paths()),
    mutate_prior = bools(),
    change_module = bools(),
    keep_other_in_m0 = bools(),
    attempts = 80
)]
fn update_semantics(
    prior_files: BTreeSet<String>,
    new_files: BTreeSet<String>,
    mutate_prior: bool,
    change_module: bool,
    keep_other_in_m0: bool,
) -> bool {
    let scratch = Scratch::new();
    for f in prior_files.union(&new_files) {
        scratch.write(f, b"v1");
    }
    let mut cache = BTreeMap::new();
    let prior_vec: Vec<String> = prior_files.iter().cloned().collect();
    let prior_dig = footprint::digest(&scratch.0, &prior_vec, &mut cache);

    let mut existing = BTreeMap::new();
    existing.insert(
        "p_rec".to_string(),
        Footprint::new("m0", prior_vec.clone(), prior_dig),
    );
    existing.insert(
        "p_other".to_string(),
        Footprint::new("m0", ["src/a.rs"], "d"),
    );
    existing.insert(
        "p_absent_mod".to_string(),
        Footprint::new("m_absent", ["src/b.rs"], "d"),
    );

    if mutate_prior {
        let first = prior_files.iter().next().expect("non-empty");
        scratch.write(first, b"v2");
    }

    let rec_mod = if change_module { "m1" } else { "m0" };
    let mut recorded = BTreeMap::new();
    recorded.insert(
        "p_rec".to_string(),
        (rec_mod.to_string(), new_files.iter().cloned().collect()),
    );

    let mut properties = BTreeMap::new();
    let mut m0_props = BTreeSet::new();
    m0_props.insert("p_rec".to_string());
    if keep_other_in_m0 {
        m0_props.insert("p_other".to_string());
    }
    properties.insert("m0".to_string(), m0_props);

    let updated =
        footprint::update(&existing, &scratch.0, &recorded, &properties);

    let absent_kept =
        updated.get("p_absent_mod") == existing.get("p_absent_mod");
    let other_ok = updated.contains_key("p_other") == keep_other_in_m0;
    let Some(rec_fp) = updated.get("p_rec") else {
        return false;
    };
    let expected_files: Vec<String> = if !mutate_prior && !change_module {
        prior_files.union(&new_files).cloned().collect()
    } else {
        new_files.iter().cloned().collect()
    };
    let mut check_cache = BTreeMap::new();
    let expected_dig =
        footprint::digest(&scratch.0, &expected_files, &mut check_cache);

    absent_kept
        && other_ok
        && rec_fp.module == rec_mod
        && rec_fp.files == expected_files
        && rec_fp.digest == expected_dig
}

type RecordedEntry = (String, String, Vec<String>, bool);

#[minigun::prop(
    "affected matches the formal selection model over arbitrary inputs",
    recorded_entries = bounded_vecs(
        0,
        5,
        tuples((prop_names(), module_names(), bounded_vecs(0, 3, rel_paths()), bools())),
    ),
    descs = bounded_btree_sets(0, 6, prop_names()),
    changed_files = bounded_btree_sets(0, 4, rel_paths()),
    mod_level_flags = bounded_vecs(4, 4, bools()),
    attempts = 100
)]
fn affected_model(
    recorded_entries: Vec<RecordedEntry>,
    descs: BTreeSet<String>,
    changed_files: BTreeSet<String>,
    mod_level_flags: Vec<bool>,
) -> bool {
    let scratch = Scratch::new();
    for f in [
        "src/a.rs",
        "src/b.rs",
        "src/c.rs",
        "src/nested/d.rs",
        "src/nested/e.rs",
        "Cargo.toml",
        "tests/t.rs",
    ] {
        scratch.write(f, f.as_bytes());
    }

    let mut cache = BTreeMap::new();
    let mut footprints = BTreeMap::new();
    let mut stale_expected_all = BTreeSet::new();
    for (desc, module, files, make_stale) in recorded_entries {
        let dig = if make_stale {
            "0000000000000000000000000000000000000000000000000000000000000000"
                .to_string()
        } else {
            footprint::digest(&scratch.0, &files, &mut cache)
        };
        if make_stale {
            stale_expected_all.insert(desc.clone());
        } else {
            stale_expected_all.remove(&desc);
        }
        footprints.insert(desc, Footprint::new(module, files, dig));
    }

    let module_level: BTreeSet<String> = changed_files
        .iter()
        .zip(mod_level_flags)
        .filter(|&(_, m)| m)
        .map(|(f, _)| f.clone())
        .collect();
    let changes =
        Changes::new(changed_files.clone(), module_level.clone(), "test");

    let desc_refs: Vec<&str> = descs.iter().map(String::as_str).collect();
    let sel = footprint::affected(
        &footprints,
        &scratch.0,
        &changes,
        desc_refs.iter().copied(),
    );

    let fallback_all = !module_level.is_empty();
    let expected_unrecorded: BTreeSet<String> = descs
        .iter()
        .filter(|d| !footprints.contains_key(*d))
        .cloned()
        .collect();
    let expected_stale: BTreeSet<String> = descs
        .iter()
        .filter(|d| stale_expected_all.contains(*d))
        .cloned()
        .collect();
    let expected_selected: BTreeSet<String> = descs
        .iter()
        .filter(|d| {
            let Some(fp) = footprints.get(*d) else {
                return true;
            };
            if stale_expected_all.contains(*d) || fallback_all {
                return true;
            }
            fp.files.iter().any(|f| changed_files.contains(f))
        })
        .cloned()
        .collect();

    let considered: Vec<&Footprint> =
        descs.iter().filter_map(|d| footprints.get(d)).collect();
    let expected_unattributed: Vec<String> =
        if fallback_all || considered.is_empty() {
            Vec::new()
        } else {
            changed_files
                .iter()
                .filter(|f| {
                    !considered
                        .iter()
                        .any(|fp| fp.files.iter().any(|pf| pf == *f))
                })
                .cloned()
                .collect()
        };

    sel.fallback_all == fallback_all
        && sel.unrecorded == expected_unrecorded
        && sel.stale == expected_stale
        && sel.selected == expected_selected
        && sel.unattributed == expected_unattributed
}

fn special_footprint_maps() -> Generator<BTreeMap<String, Footprint>> {
    bounded_vecs(
        0,
        4,
        tuples((
            bounded_strings(1, 16, "ab\"'\\\n\t\u{e9} "),
            bounded_strings(1, 10, "mn\"\\\u{e9}_"),
            bounded_vecs(0, 3, rel_paths()),
            bounded_strings(0, 16, "0123456789abcdef"),
        )),
    )
    .map(|entries| {
        entries
            .into_iter()
            .map(|(desc, module, files, dig)| {
                (desc, Footprint::new(module, files, dig))
            })
            .collect()
    })
}

#[minigun::prop(
    "repeated atomic saves with special characters overwrite cleanly without temp leftovers",
    rounds = bounded_vecs(2, 5, special_footprint_maps()),
    attempts = 50
)]
fn save_repeated_overwrites_and_special_chars(
    rounds: Vec<BTreeMap<String, Footprint>>,
) -> bool {
    let scratch = Scratch::new();
    let path = scratch.0.join("footprints.json");
    for fps in rounds {
        if footprint::save(&path, &fps).is_err() {
            return false;
        }
        if footprint::load(&path) != Ok(fps) {
            return false;
        }
        let entries_in_dir: Vec<_> = fs::read_dir(&scratch.0)
            .expect("read_dir")
            .filter_map(Result::ok)
            .collect();
        if entries_in_dir.len() != 1 {
            return false;
        }
    }
    true
}

pub fn spec() -> Spec {
    conj![
        footprint_new_sorts_dedups(),
        changes_new_subset(),
        project_files_filters(),
        digest_laws(),
        save_load_round_trip(),
        save_repeated_overwrites_and_special_chars(),
        load_rejects_invalid(),
        update_semantics(),
        affected_model(),
    ]
}
