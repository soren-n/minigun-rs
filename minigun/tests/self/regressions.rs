//! Regressions files: what is recorded loads back, each draw once and
//! in the order given, and a malformed file, an entry of an undefined
//! property or the file of an undefined module is refused. The file's layout is compared with minigun-py's
//! by the golden test in the module's unit tests.

use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use minigun::generate::{
    Generator, PRINTABLE, bounded_btree_sets, bounded_strings, bounded_vecs,
    int_range, one_of, options, strings, tuples,
};
use minigun::generate::{constant, hash_sets};
use minigun::regressions::{
    self, Regression, check_modules, check_properties, load, module_file,
    record,
};
use minigun::specify::{
    Allowance, Recorded, evaluate_property, evaluate_recorded, first_arguments,
};
use minigun::stateful::{Machine, Program, command, machine, programs};
use minigun::{CheckOptions, Spec, check_with, conj, prop};

use crate::support::panic_message;

/// A fresh directory for one attempt, removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Scratch {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir()
            .join("minigun-self")
            .join(format!("regressions-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        Scratch(path)
    }

    /// The file `m.json` in the directory, holding `text`.
    fn file(&self, text: &[u8]) -> PathBuf {
        fs::create_dir_all(&self.0).expect("a scratch directory");
        let path = module_file(&self.0, "m");
        fs::write(&path, text).expect("written");
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Text with quotes, backslashes, control and non-ASCII characters.
fn texts() -> Generator<String> {
    strings(&format!("{PRINTABLE}\"\\\n\t\u{e9}\u{1f600}"))
}

/// Texts by distinct names, in the order drawn (not sorted).
fn named_texts() -> Generator<Vec<(String, String)>> {
    bounded_vecs(0, 4, tuples((strings("xyz_0"), texts()))).map(
        |pairs: Vec<(String, String)>| {
            let mut kept: Vec<(String, String)> = Vec::new();
            for (name, text) in pairs {
                if !kept.iter().any(|(seen, _)| *seen == name) {
                    kept.push((name, text));
                }
            }
            kept
        },
    )
}

/// A property's description: "a", "b" or "c".
fn descs() -> Generator<String> {
    strings("abc").map(|desc: String| desc.chars().take(1).collect())
}

/// The fields of a regression, as drawn.
type Fields = (
    String,
    u64,
    usize,
    Vec<(String, String)>,
    Vec<(String, String)>,
    Option<String>,
);

/// Regressions of the properties "a", "b" and "c", seeds and attempts
/// from small ranges so that keys repeat.
fn regressions_of() -> Generator<Regression> {
    tuples((
        descs(),
        int_range(0u64, 2),
        int_range(0usize, 2),
        named_texts(),
        named_texts(),
        options(texts()),
    ))
    .map(
        |(desc, seed, attempt, drawn, arguments, exception): Fields| {
            Regression::new(desc, seed, attempt, drawn, arguments, exception)
        },
    )
}

#[minigun::prop(
    "recorded regressions load back in order, each draw once",
    entries = bounded_vecs(0, 8, regressions_of())
)]
fn recorded_load_back(entries: Vec<Regression>) -> bool {
    let scratch = Scratch::new();
    // A directory that does not exist yet is created.
    let directory = scratch.0.join("nested");
    let path = module_file(&directory, "module");
    let mut expected: Vec<Regression> = Vec::new();
    for entry in &entries {
        let new = !expected.iter().any(|seen| seen.key() == entry.key());
        if record(&path, entry) != Ok(new) {
            return false;
        }
        if new {
            expected.push(entry.clone());
        }
    }
    // Nothing is left beside the file.
    let names: Vec<String> = fs::read_dir(&directory)
        .map(|dir| {
            dir.map(|entry| {
                let entry = entry.expect("an entry");
                entry.file_name().to_string_lossy().into_owned()
            })
            .collect()
        })
        .unwrap_or_default();
    let beside = if entries.is_empty() {
        names.is_empty()
    } else {
        names == ["module.json"]
    };
    load(&path) == Ok(expected) && beside
}

#[minigun::prop("a missing regressions file holds no regressions")]
fn missing_is_empty() -> bool {
    let scratch = Scratch::new();
    load(&module_file(&scratch.0, "absent")) == Ok(Vec::new())
}

/// What loading `text` as a file says, the file's path written `F`.
fn refusal(text: &[u8]) -> Option<String> {
    let scratch = Scratch::new();
    let path = scratch.file(text);
    let shown = path.display().to_string();
    load(&path)
        .err()
        .map(|error| error.message().replace(&shown, "F"))
}

const HEAD: &str = r#""format": "minigun-regressions", "version": 2"#;

/// An entry's fields, `name` holding `value` and the others valid, in a
/// file of that one entry.
fn with(name: &str, value: &str) -> String {
    let mut fields = vec![
        ("property", r#""p""#),
        ("seed", "1"),
        ("attempt", "0"),
        ("drawn", "{}"),
        ("arguments", "{}"),
        ("exception", "null"),
    ];
    for field in &mut fields {
        if field.0 == name {
            field.1 = value;
        }
    }
    let fields: Vec<String> = fields
        .iter()
        .map(|(key, value)| format!(r#""{key}": {value}"#))
        .collect();
    format!(r#"{{{HEAD}, "regressions": [{{{}}}]}}"#, fields.join(", "))
}

/// A file without entries, with the version `version`.
fn versioned(version: &str) -> String {
    format!(
        r#"{{"format": "minigun-regressions", "version": {version}, "regressions": []}}"#
    )
}

#[minigun::prop("a malformed regressions file is refused, saying why")]
fn malformed_refused() -> bool {
    // Every case on every attempt.
    let entry = "Entry 0 of the regressions file F";
    let keys = format!(
        "{entry} must be an object with the keys arguments, attempt, \
         drawn, exception, property, seed"
    );
    let not_file = "F is not a regressions file: its \"format\" is not \
                    \"minigun-regressions\"";
    let version = |shown: &str| {
        format!(
            "The regressions file F has version {shown}; this version of \
             minigun reads version 2"
        )
    };
    let seed = |shown: &str| {
        format!("{entry} has a seed that is not a natural number: {shown}")
    };
    let attempt = |shown: &str| {
        format!("{entry} has an attempt that is not a natural number: {shown}")
    };
    let good = with("exception", "null");
    let cases: Vec<(String, String)> = vec![
        (
            "[1,".into(),
            "Cannot read the regressions file F: unexpected end of the text \
             at line 1, column 4"
                .into(),
        ),
        ("[]".into(), not_file.into()),
        (r#"{"format": "other"}"#.into(), not_file.into()),
        (
            format!(r#"{{{HEAD}, "regressions": [], "x": 1, "more": 2}}"#),
            "The regressions file F has unknown keys: more, x".into(),
        ),
        (
            r#"{"format": "minigun-regressions", "regressions": []}"#.into(),
            version("None"),
        ),
        (
            versioned("1.0"),
            version("1.0")
                + ". Version 1 entries do not record what their attempts \
                   drew, so a replay cannot tell whether they are stale; \
                   remove the file and record the failures again",
        ),
        (versioned(r#""2""#), version("'2'")),
        (versioned("[1, 2]"), version("[1, 2]")),
        (
            format!("{{{HEAD}}}"),
            r#"The regressions file F has no list of "regressions""#.into(),
        ),
        (format!(r#"{{{HEAD}, "regressions": [1]}}"#), keys.clone()),
        (good.replace(r#", "exception": null"#, ""), keys.clone()),
        (good.replace("null", r#"null, "x": 1"#), keys),
        (
            with("property", "1"),
            format!(
                "{entry} names its property with something other than a \
                 string"
            ),
        ),
        (with("seed", "-1"), seed("-1")),
        (with("seed", "true"), seed("True")),
        (with("seed", "1.0"), seed("1.0")),
        (with("seed", r#""5""#), seed("'5'")),
        (with("seed", r#"{"a": 1}"#), seed("{'a': 1}")),
        (with("attempt", "1.5"), attempt("1.5")),
        (with("attempt", "-1"), attempt("-1")),
        (
            with("attempt", "18446744073709551616"),
            attempt("18446744073709551616"),
        ),
        (
            with("drawn", r#"{"x": 1}"#),
            format!("{entry} has drawn arguments that are not strings by name"),
        ),
        (
            with("arguments", "[]"),
            format!("{entry} has arguments that are not strings by name"),
        ),
        (
            with("exception", "3"),
            format!(
                "{entry} has an exception that is neither a string nor null"
            ),
        ),
    ];
    let refused = cases.iter().all(|(text, message)| {
        refusal(text.as_bytes()).as_deref() == Some(message.as_str())
    });
    // A file that is not UTF-8 cannot be read, and version 2.0 is 2, as
    // in Python.
    let binary = refusal(b"\xff\xfe").is_some_and(|message| {
        message.starts_with("Cannot read the regressions file F: ")
    });
    let float_version = refusal(versioned("2.0").as_bytes()).is_none();
    refused && binary && float_version
}

#[minigun::prop(
    "recording into a malformed file fails and leaves it as it was",
    entry = regressions_of()
)]
fn record_keeps_malformed(entry: Regression) -> bool {
    let scratch = Scratch::new();
    let text = br#"{"format": "minigun-regressions", "version": 1}"#;
    let path = scratch.file(text);
    record(&path, &entry).is_err()
        && fs::read(&path).is_ok_and(|kept| kept == text)
}

#[minigun::prop(
    "an entry naming a parameter twice is refused before writing",
    entry = regressions_of()
)]
fn record_refuses_duplicates(entry: Regression) -> bool {
    // The fields are public, so new()'s check can be bypassed.
    let scratch = Scratch::new();
    let path = module_file(&scratch.0, "m");
    let mut entry = entry;
    entry.drawn = vec![("x".into(), "1".into()), ("x".into(), "2".into())];
    let message = format!(
        "Cannot write the regressions file {}: the drawn of an entry of \
         \"{}\" names a parameter twice",
        path.display(),
        entry.desc
    );
    record(&path, &entry).map_err(|error| error.message().to_string())
        == Err(message)
        && !scratch.0.join("m.json").exists()
        && !scratch
            .0
            .join(format!("m.json.{}.tmp", std::process::id()))
            .exists()
}

#[minigun::prop(
    "entries of properties a specification lacks are refused, by name",
    entries = bounded_vecs(0, 6, regressions_of()),
    defined = bounded_btree_sets(0, 3, descs())
)]
fn undefined_refused(
    entries: Vec<Regression>,
    defined: BTreeSet<String>,
) -> bool {
    let path = Path::new("dir/m.json");
    let unknown: BTreeSet<&str> = entries
        .iter()
        .map(|entry| entry.desc.as_str())
        .filter(|desc| !defined.contains(*desc))
        .collect();
    let checked =
        check_properties(path, &entries, defined.iter().map(String::as_str));
    if unknown.is_empty() {
        return checked.is_ok();
    }
    let names: Vec<String> =
        unknown.iter().map(|desc| format!("\"{desc}\"")).collect();
    let message = format!(
        "The regressions file {} records counterexamples of properties \
         the specification does not define: {}; rename or remove their \
         entries",
        path.display(),
        names.join(", ")
    );
    checked.map_err(|error| error.message().to_string()) == Err(message)
}

/// Module names, short so that drawn sets overlap.
fn module_names() -> Generator<String> {
    one_of(&["a", "b", "c", "d"].map(String::from))
}

#[minigun::prop(
    "files of modules a runner lacks are refused, by name",
    defined = bounded_btree_sets(0, 3, module_names()),
    json = bounded_btree_sets(0, 3, module_names()),
    other = bounded_btree_sets(0, 3, module_names())
)]
fn undefined_modules_refused(
    defined: BTreeSet<String>,
    json: BTreeSet<String>,
    other: BTreeSet<String>,
) -> bool {
    let scratch = Scratch::new();
    fs::create_dir_all(&scratch.0).expect("created");
    for name in &json {
        fs::write(module_file(&scratch.0, name), "").expect("written");
    }
    // Files that are not .json files of modules never count.
    for name in &other {
        fs::write(scratch.0.join(format!("{name}.txt")), "").expect("written");
        fs::create_dir_all(scratch.0.join(format!("{name}{name}.json")))
            .expect("created");
    }
    let checked = check_modules(&scratch.0, defined.iter().map(String::as_str));
    let unknown: Vec<String> = json
        .difference(&defined)
        .map(|name| format!("\"{name}.json\""))
        .collect();
    if unknown.is_empty() {
        return checked.is_ok();
    }
    let message = format!(
        "The regressions directory {} holds the files of test modules the \
         run does not define: {}; rename or remove them",
        scratch.0.display(),
        unknown.join(", ")
    );
    checked.map_err(|error| error.message().to_string()) == Err(message)
}

#[minigun::prop("a missing regressions directory holds no module's file")]
fn missing_directory_holds_none() -> bool {
    let scratch = Scratch::new();
    check_modules(&scratch.0, []).is_ok()
}

#[minigun::prop("a regression's names must be distinct")]
fn names_distinct() -> bool {
    let twice = || vec![("x".to_string(), "1".to_string()); 2];
    let drawn = panic_message(|| {
        let _ = Regression::new("p", 0, 0, twice(), Vec::new(), None);
    });
    let arguments = panic_message(|| {
        let _ = Regression::new("p", 0, 0, Vec::new(), twice(), None);
    });
    drawn.as_deref() == Some("Regression::new requires distinct names in drawn")
        && arguments.as_deref()
            == Some("Regression::new requires distinct names in arguments")
}

#[minigun::prop(
    "check replays a recorded draw that now holds, recording nothing",
    seed = int_range(0u64, u64::MAX),
    attempt = int_range(0usize, 30)
)]
fn check_replays(seed: u64, attempt: usize) -> bool {
    let scratch = Scratch::new();
    let path = module_file(&scratch.0, "check");
    let holds = prop("holds", int_range(0u32, 1000), |_: u32| true);
    let examples = first_arguments(&holds, attempt + 1, seed).expect("drawn");
    let drawn = vec![("_0".to_string(), examples[attempt].args.clone())];
    let entry =
        Regression::new("holds", seed, attempt, drawn, Vec::new(), None);
    if record(&path, &entry) != Ok(true) {
        return false;
    }
    let before = fs::read(&path).expect("recorded");
    // Quiet when it holds, so the check prints nothing here.
    check_with(holds, &CheckOptions::new().seed(seed).regressions(&path));
    fs::read(&path).is_ok_and(|after| after == before)
}

#[minigun::prop("check refuses a regressions file of undefined properties")]
fn check_refuses_undefined() -> bool {
    let scratch = Scratch::new();
    let path = module_file(&scratch.0, "check");
    let gone = Regression::new("gone", 1, 0, Vec::new(), Vec::new(), None);
    if record(&path, &gone) != Ok(true) {
        return false;
    }
    let holds = prop("holds", int_range(0u32, 9), |_: u32| true);
    let options = CheckOptions::new().regressions(&path);
    let message = panic_message(|| check_with(holds.clone(), &options));
    message
        == Some(format!(
            "The regressions file {} records counterexamples of properties \
             the specification does not define: \"gone\"; rename or remove \
             their entries",
            path.display()
        ))
}

/// minigun-py's bag of word sets: a program property whose steps' arguments
/// are hash sets, whose `Debug` order differs between instances.
fn bags() -> minigun::Prop {
    let bag: Machine<usize, Vec<HashSet<String>>> = machine(0)
        .command(
            command(
                "add",
                hash_sets(strings("abc")),
                |system: &mut Vec<HashSet<String>>, words| {
                    system.push(words.clone());
                },
            )
            .next_state(|count: &usize, _| count + 1),
        )
        .command(
            command(
                "count",
                constant(()),
                |system: &mut Vec<HashSet<String>>, ()| system.len(),
            )
            .postcondition(|count: &usize, (), result| {
                result == count && *count < 3
            }),
        );
    prop(
        "bags of word sets stay small",
        programs(&bag, 30),
        |program: Program<usize, Vec<HashSet<String>>>| {
            program.run(&mut Vec::new())
        },
    )
}

#[minigun::prop(
    "a recorded program replays under another seed, its sets in any order",
    seed = int_range(0u64, u64::MAX - 1)
)]
fn programs_replay(seed: u64) -> bool {
    let bags = bags();
    let found =
        evaluate_property(seed, &bags, false, &Allowance::new(2000), None);
    let Some(example) = found.counter_example else {
        return false;
    };
    // The draw as recorded: the attempt's arguments before shrinking.
    let drawn = first_arguments(&bags, example.attempt + 1, seed)
        .expect("programs never discard");
    let recorded = Recorded::new(
        seed,
        example.attempt,
        vec![("_0".to_string(), drawn[example.attempt].args.clone())],
    );
    let replay = evaluate_recorded(
        seed + 1,
        &bags,
        false,
        &Allowance::new(0),
        None,
        std::slice::from_ref(&recorded),
    );
    // A text the attempt does not draw is stale.
    let changed = Recorded::new(
        seed,
        example.attempt,
        vec![("_0".to_string(), "[count()]".to_string())],
    );
    let stale = evaluate_recorded(
        seed + 1,
        &bags,
        false,
        &Allowance::new(0),
        None,
        std::slice::from_ref(&changed),
    );
    replay.replayed == 1
        && replay.stale.is_empty()
        && replay
            .counter_example
            .is_some_and(|replayed| replayed.seed == Some(seed))
        && stale.stale == [changed]
}

#[minigun::prop("the format tag and version are minigun-py's")]
fn format_and_version() -> bool {
    regressions::FORMAT == "minigun-regressions" && regressions::VERSION == 2
}

#[minigun::prop(
    "u64::MAX seeds round-trip, duplicate arguments keys and bad versions fail with Display/Error",
    attempt = int_range(0usize, 10),
    attempts = 40
)]
fn edge_cases_and_error_display(attempt: usize) -> bool {
    let scratch = Scratch::new();
    let max_path = module_file(&scratch.0, "max_seed");
    let max_entry = Regression::new(
        "p",
        u64::MAX,
        attempt,
        vec![("x".to_string(), "1".to_string())],
        vec![("x".to_string(), "0".to_string())],
        None,
    );
    let max_ok = record(&max_path, &max_entry) == Ok(true)
        && load(&max_path) == Ok(vec![max_entry]);

    let dup_new_panics = panic_message(|| {
        let _ = Regression::new(
            "p",
            1,
            0,
            vec![("x".to_string(), "1".to_string())],
            vec![
                ("a".to_string(), "1".to_string()),
                ("a".to_string(), "2".to_string()),
            ],
            None,
        );
    })
    .is_some();

    let dup_args_path = module_file(&scratch.0, "dup_args");
    let mut dup_args = Regression::new(
        "p",
        1,
        0,
        vec![("x".to_string(), "1".to_string())],
        vec![("a".to_string(), "1".to_string())],
        None,
    );
    dup_args.arguments.push(("a".to_string(), "2".to_string()));
    let dup_ok = dup_new_panics
        && match record(&dup_args_path, &dup_args) {
            Err(err) => {
                let _: &dyn std::error::Error = &err;
                !err.message().is_empty() && err.to_string() == err.message()
            }
            Ok(_) => false,
        };

    let bad_ver_ok = [1u64, 3].into_iter().all(|v| {
        let p = scratch.0.join(format!("v{v}.json"));
        let _ = fs::create_dir_all(&scratch.0);
        fs::write(
            &p,
            format!(
                r#"{{"format":"minigun-regressions","version":{v},"note":"","counter_examples":[]}}"#
            ),
        )
        .expect("write");
        load(&p).is_err()
    });

    max_ok && dup_ok && bad_ver_ok
}

fn special_regressions() -> Generator<Regression> {
    tuples((
        bounded_strings(1, 14, "pq\"'\\\n\t\u{e9} "),
        int_range(0u64, u64::MAX),
        int_range(0usize, 100),
        bounded_strings(0, 14, "val\"\\\n\u{e9}"),
        options(bounded_strings(0, 14, "err\"\\\n\u{e9}")),
    ))
    .map(|(desc, seed, attempt, val, exc)| {
        Regression::new(
            desc,
            seed,
            attempt,
            vec![("x".to_string(), val.clone())],
            vec![("x".to_string(), val)],
            exc,
        )
    })
}

#[minigun::prop(
    "repeated regression saves with special characters round-trip without temp leftovers",
    entries = bounded_vecs(1, 5, special_regressions()),
    attempts = 50
)]
fn repeated_records_with_special_chars(entries: Vec<Regression>) -> bool {
    let scratch = Scratch::new();
    let path = module_file(&scratch.0, "special");
    let mut expected = Vec::new();
    for entry in entries {
        let duplicate = expected.iter().any(|seen: &Regression| {
            seen.desc == entry.desc
                && seen.seed == entry.seed
                && seen.attempt == entry.attempt
                && seen.drawn == entry.drawn
        });
        let Ok(added) = record(&path, &entry) else {
            return false;
        };
        if added == duplicate {
            return false;
        }
        if added {
            expected.push(entry);
        }
        if load(&path) != Ok(expected.clone()) {
            return false;
        }
        let siblings: Vec<_> = fs::read_dir(&scratch.0)
            .expect("read_dir")
            .filter_map(Result::ok)
            .collect();
        if siblings.len() != 1 {
            return false;
        }
    }
    true
}

pub fn spec() -> Spec {
    conj![
        recorded_load_back(),
        repeated_records_with_special_chars(),
        missing_is_empty(),
        malformed_refused(),
        record_keeps_malformed(),
        record_refuses_duplicates(),
        undefined_refused(),
        undefined_modules_refused(),
        missing_directory_holds_none(),
        names_distinct(),
        format_and_version(),
        check_replays(),
        check_refuses_undefined(),
        programs_replay(),
        edge_cases_and_error_display(),
    ]
}
