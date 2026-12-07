//! Composing specifications with `conj!`.

use minigun::{Spec, conj, prop};

#[prop("Length distributes over concatenation via addition")]
fn list_len_concat_add_dist(xs: Vec<i64>, ys: Vec<i64>) -> bool {
    [&xs[..], &ys[..]].concat().len() == xs.len() + ys.len()
}

#[prop("Reverse distributes over concatenation")]
fn list_rev_concat_dist(xs: Vec<i64>, ys: Vec<i64>) -> bool {
    let reversed = |xs: &[i64]| xs.iter().rev().copied().collect::<Vec<_>>();
    reversed(&[&xs[..], &ys[..]].concat())
        == [reversed(&ys), reversed(&xs)].concat()
}

pub fn spec() -> Spec {
    conj![list_len_concat_add_dist(), list_rev_concat_dist()]
}

fn main() {
    minigun::check(spec());
}
