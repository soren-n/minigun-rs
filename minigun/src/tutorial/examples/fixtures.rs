//! Filesystem fixtures: temporary and permanent directories for a test.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::io;
use std::path::PathBuf;

use minigun::fixture;
use minigun::generate::{
    Generator, bounded_strings, btree_maps, int_range, ints, tuples, vecs,
};
use minigun::{Spec, conj, prop};

fn words() -> Generator<String> {
    bounded_strings(1, 12, "abcdefghijklmnopqrstuvwxyz")
}

#[prop("Lines written to a file are read back unchanged", lines = vecs(words()))]
fn round_trip(lines: Vec<String>) -> io::Result<()> {
    let path = fixture::temporary_path()?.join("lines.txt");
    fs::write(&path, lines.join("\n"))?;
    let read: Vec<String> = fs::read_to_string(&path)?
        .lines()
        .map(String::from)
        .collect();
    assert_eq!(read, lines);
    Ok(())
}

/// One artifact directory per specification, outliving the run.
fn render(artifacts: PathBuf) -> Spec {
    prop(
        "Rendered artifacts outlive the run",
        tuples((btree_maps(words(), ints::<i64>()), int_range(0u8, 9))),
        move |(table, index): (BTreeMap<String, i64>, u8)| -> io::Result<()> {
            let artifact = artifacts.join(format!("table-{index}.txt"));
            let mut body = String::new();
            for (key, value) in &table {
                let _ = writeln!(body, "{key}={value}");
            }
            fs::write(&artifact, &body)?;
            let mut loaded = BTreeMap::new();
            for line in fs::read_to_string(&artifact)?.lines() {
                let (key, value) =
                    line.split_once('=').expect("key=value line");
                loaded.insert(
                    key.to_string(),
                    value.parse::<i64>().expect("integer value"),
                );
            }
            assert_eq!(loaded, table);
            Ok(())
        },
    )
    .into()
}

pub fn spec() -> Spec {
    let artifacts =
        fixture::permanent_path().expect("artifact directory is writable");
    conj![round_trip(), render(artifacts)]
}

fn main() {
    minigun::check(spec());
}
