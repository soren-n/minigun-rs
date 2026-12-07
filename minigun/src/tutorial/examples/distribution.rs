//! Looking at what the generators produce: labels and coverage.

use std::collections::BTreeMap;

use minigun::generate::{bounded_btree_maps, int_range, ints};
use minigun::{Spec, conj, cover, label, prop};

#[prop("A deleted key is no longer in the table")]
fn delete(key: i64, mut table: BTreeMap<i64, i64>) -> bool {
    label(if table.contains_key(&key) {
        "present"
    } else {
        "absent"
    });
    table.remove(&key);
    !table.contains_key(&key)
}

#[prop(
    "A deleted key is no longer in the table, present or not",
    key = int_range(0, 9),
    table = bounded_btree_maps(0, 10, int_range(0, 9), ints())
)]
fn delete_covered(key: i64, mut table: BTreeMap<i64, i64>) -> bool {
    cover(0.2, table.contains_key(&key), "present");
    table.remove(&key);
    !table.contains_key(&key)
}

pub fn spec() -> Spec {
    conj![delete(), delete_covered()]
}

/// The first property alone, whose labels the tutorial shows.
pub fn spec_of_delete() -> Spec {
    delete()
}

fn main() {
    minigun::check(spec());
}
