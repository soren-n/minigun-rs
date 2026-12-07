//! Properties of streams, against the model of vectors.

use minigun::generate::{int_range, vecs};
use minigun::stream::Stream;
use minigun::{Spec, conj, prop};

fn lists() -> minigun::Generator<Vec<i32>> {
    vecs(int_range(-99, 99))
}

#[prop("from_vec round-trips through to_vec", xs = lists())]
fn round_trip(xs: Vec<i32>) -> bool {
    Stream::from_vec(xs.clone()).to_vec(usize::MAX) == xs
}

#[prop(
    "to_vec takes at most the given number of values",
    xs = lists(),
    limit = int_range(0usize, 120)
)]
fn to_vec_limit(xs: Vec<i32>, limit: usize) -> bool {
    Stream::from_vec(xs.clone()).to_vec(limit) == xs[..limit.min(xs.len())]
}

#[prop("map agrees with the vector model", xs = lists())]
fn map_model(xs: Vec<i32>) -> bool {
    let mapped: Vec<i32> = xs.iter().map(|x| x * 3 - 1).collect();
    Stream::from_vec(xs).map(|x| x * 3 - 1).to_vec(usize::MAX) == mapped
}

#[prop("filter agrees with the vector model", xs = lists())]
fn filter_model(xs: Vec<i32>) -> bool {
    let kept: Vec<i32> = xs.iter().copied().filter(|x| x % 3 == 0).collect();
    Stream::from_vec(xs)
        .filter(|x| x % 3 == 0)
        .to_vec(usize::MAX)
        == kept
}

#[prop(
    "concat agrees with concatenation",
    xs = lists(),
    ys = lists(),
    zs = lists()
)]
fn concat_model(xs: Vec<i32>, ys: Vec<i32>, zs: Vec<i32>) -> bool {
    let streams = vec![
        Stream::from_vec(xs.clone()),
        Stream::from_vec(ys.clone()),
        Stream::from_vec(zs.clone()),
    ];
    Stream::concat(streams).to_vec(usize::MAX) == [xs, ys, zs].concat()
}

#[prop(
    "braid interleaves round-robin",
    xs = lists(),
    ys = lists(),
    zs = lists()
)]
fn braid_model(xs: Vec<i32>, ys: Vec<i32>, zs: Vec<i32>) -> bool {
    let lists = [xs, ys, zs];
    let longest = lists.iter().map(Vec::len).max().unwrap_or(0);
    let model: Vec<i32> = (0..longest)
        .flat_map(|index| {
            lists
                .iter()
                .filter_map(move |list| list.get(index).copied())
        })
        .collect();
    let streams = lists.iter().cloned().map(Stream::from_vec).collect();
    Stream::braid(streams).to_vec(usize::MAX) == model
}

#[prop(
    "prepend and append place values at the ends",
    xs = lists(),
    first = int_range(-9, 9),
    last = int_range(-9, 9)
)]
fn prepend_append(xs: Vec<i32>, first: i32, last: i32) -> bool {
    let mut model = vec![first];
    model.extend(&xs);
    model.push(last);
    Stream::from_vec(xs)
        .prepend(first)
        .append(last)
        .to_vec(usize::MAX)
        == model
}

#[prop("unfold agrees with a countdown model", n = int_range(0u32, 200))]
fn unfold_countdown(n: u32) -> bool {
    let countdown = Stream::unfold(n, |k| (k > 0).then(|| (k, k - 1)));
    countdown.to_vec(usize::MAX) == (1..=n).rev().collect::<Vec<_>>()
}

#[prop(
    "constant repeats its value indefinitely",
    value = int_range(-9, 9),
    count = int_range(0usize, 500)
)]
fn constant_repeats(value: i32, count: usize) -> bool {
    Stream::constant(value).to_vec(count) == vec![value; count]
}

#[prop("streams are re-traversable", xs = lists())]
fn re_traversable(xs: Vec<i32>) -> bool {
    let stream = Stream::from_vec(xs).map(|x| x + 1).filter(|x| x % 2 == 0);
    stream.to_vec(usize::MAX) == stream.to_vec(usize::MAX)
}

pub fn spec() -> Spec {
    conj![
        round_trip(),
        to_vec_limit(),
        map_model(),
        filter_model(),
        concat_model(),
        braid_model(),
        prepend_append(),
        unfold_countdown(),
        constant_repeats(),
        re_traversable(),
    ]
}
