//! A test module: a module with a `spec()` function, listed in `main!`.

use minigun::{Spec, conj, prop};

#[prop("Length distributes over concatenation via addition")]
fn list_len_concat_add_dist(xs: Vec<i64>, ys: Vec<i64>) -> bool {
    [&xs[..], &ys[..]].concat().len() == xs.len() + ys.len()
}

pub fn spec() -> Spec {
    conj![list_len_concat_add_dist()]
}
