//! Basic usage: one law, one property, one check.

use minigun::generate::{ints, vecs};
use minigun::{Spec, prop};

#[prop(
    "Length distributes over concatenation via addition",
    xs = vecs(ints()),
    ys = vecs(ints())
)]
fn list_len_concat_add_dist(xs: Vec<i64>, ys: Vec<i64>) -> bool {
    [&xs[..], &ys[..]].concat().len() == xs.len() + ys.len()
}

pub fn spec() -> Spec {
    list_len_concat_add_dist()
}

fn main() {
    minigun::check(spec());
}
