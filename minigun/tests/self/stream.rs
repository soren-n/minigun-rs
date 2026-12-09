//! Properties of streams, against the model of vectors.

use std::cell::Cell;
use std::rc::Rc;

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

#[prop(
    "empty, default, singleton, new, and IntoIterator agree with vectors",
    value = int_range(-99i32, 99),
    xs = lists()
)]
fn constructors_and_into_iter(value: i32, xs: Vec<i32>) -> bool {
    let empty_ok = Stream::<i32>::empty().to_vec(usize::MAX).is_empty()
        && Stream::<i32>::default().to_vec(usize::MAX).is_empty();
    let single_ok = Stream::singleton(value).to_vec(usize::MAX) == vec![value];
    let xs_for_new = xs.clone();
    let new_stream = Stream::new(move || xs_for_new.clone().into_iter());
    let borrowed: Vec<i32> = (&new_stream).into_iter().collect();
    let owned: Vec<i32> = new_stream.into_iter().collect();
    empty_ok && single_ok && borrowed == xs && owned == xs
}

#[prop(
    "concat and braid handle zero, single, empty, and infinite streams",
    xs = lists(),
    a = int_range(-9i32, 9),
    b = int_range(-9i32, 9),
    take = int_range(0usize, 30)
)]
fn concat_braid_edges(xs: Vec<i32>, a: i32, b: i32, take: usize) -> bool {
    let empty_concat = Stream::<i32>::concat(Vec::new())
        .to_vec(usize::MAX)
        .is_empty();
    let empty_braid = Stream::<i32>::braid(Vec::new())
        .to_vec(usize::MAX)
        .is_empty();
    let one_concat = Stream::concat(vec![Stream::from_vec(xs.clone())])
        .to_vec(usize::MAX)
        == xs;
    let one_braid = Stream::braid(vec![Stream::from_vec(xs.clone())])
        .to_vec(usize::MAX)
        == xs;
    let mixed = Stream::concat(vec![
        Stream::empty(),
        Stream::from_vec(xs.clone()),
        Stream::empty(),
    ])
    .to_vec(usize::MAX)
        == xs;
    let braided_inf =
        Stream::braid(vec![Stream::constant(a), Stream::constant(b)])
            .to_vec(take);
    let expected_inf: Vec<i32> =
        (0..take).map(|i| if i % 2 == 0 { a } else { b }).collect();
    empty_concat
        && empty_braid
        && one_concat
        && one_braid
        && mixed
        && braided_inf == expected_inf
}

#[prop("map functor and filter idempotence laws", xs = lists())]
fn functor_and_filter_laws(xs: Vec<i32>) -> bool {
    let s = Stream::from_vec(xs.clone());
    let map_id = s.clone().map(|x| x).to_vec(usize::MAX) == xs;
    let map_comp = s.clone().map(|x| x + 2).map(|x| x * 3).to_vec(usize::MAX)
        == s.clone().map(|x| (x + 2) * 3).to_vec(usize::MAX);
    let filt_true = s.clone().filter(|_| true).to_vec(usize::MAX) == xs;
    let filt_false = s.clone().filter(|_| false).to_vec(usize::MAX).is_empty();
    let filt_idem = s
        .clone()
        .filter(|x| x % 2 == 0)
        .filter(|x| x % 2 == 0)
        .to_vec(usize::MAX)
        == s.filter(|x| x % 2 == 0).to_vec(usize::MAX);
    map_id && map_comp && filt_true && filt_false && filt_idem
}

#[prop(
    "streams compute only as many mapped values as are consumed",
    xs = lists(),
    take = int_range(0usize, 120)
)]
fn strict_laziness(xs: Vec<i32>, take: usize) -> bool {
    let calls = Rc::new(Cell::new(0usize));
    let counter = Rc::clone(&calls);
    let stream = Stream::from_vec(xs.clone()).map(move |x| {
        counter.set(counter.get() + 1);
        x + 1
    });
    let drawn = stream.to_vec(take);
    let expected = take.min(xs.len());
    drawn.len() == expected && calls.get() == expected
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
        constructors_and_into_iter(),
        concat_braid_edges(),
        functor_and_filter_laws(),
        strict_laziness(),
    ]
}
