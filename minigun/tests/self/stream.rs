//! Properties of streams, against the model of vectors.

use minigun::generate::{int_range, tuples, vecs};
use minigun::stream::Stream;
use minigun::{Spec, conj, prop};

fn lists() -> minigun::Generator<Vec<i32>> {
    vecs(int_range(-99, 99))
}

pub fn spec() -> Spec {
    conj![
        prop(
            "from_vec round-trips through to_vec",
            lists(),
            |xs: Vec<i32>| {
                Stream::from_vec(xs.clone()).to_vec(usize::MAX) == xs
            }
        ),
        prop(
            "to_vec takes at most the given number of values",
            tuples((lists(), int_range(0usize, 120))),
            |(xs, limit)| {
                Stream::from_vec(xs.clone()).to_vec(limit)
                    == xs[..limit.min(xs.len())]
            }
        ),
        prop(
            "map agrees with the vector model",
            lists(),
            |xs: Vec<i32>| {
                let mapped: Vec<i32> = xs.iter().map(|x| x * 3 - 1).collect();
                Stream::from_vec(xs).map(|x| x * 3 - 1).to_vec(usize::MAX)
                    == mapped
            }
        ),
        prop(
            "filter agrees with the vector model",
            lists(),
            |xs: Vec<i32>| {
                let kept: Vec<i32> =
                    xs.iter().copied().filter(|x| x % 3 == 0).collect();
                Stream::from_vec(xs)
                    .filter(|x| x % 3 == 0)
                    .to_vec(usize::MAX)
                    == kept
            }
        ),
        prop(
            "concat agrees with concatenation",
            tuples((lists(), lists(), lists())),
            |(xs, ys, zs)| {
                let streams = vec![
                    Stream::from_vec(xs.clone()),
                    Stream::from_vec(ys.clone()),
                    Stream::from_vec(zs.clone()),
                ];
                Stream::concat(streams).to_vec(usize::MAX)
                    == [xs, ys, zs].concat()
            }
        ),
        prop(
            "braid interleaves round-robin",
            tuples((lists(), lists(), lists())),
            |(xs, ys, zs)| {
                let lists = [xs, ys, zs];
                let longest = lists.iter().map(Vec::len).max().unwrap_or(0);
                let model: Vec<i32> = (0..longest)
                    .flat_map(|index| {
                        lists
                            .iter()
                            .filter_map(move |list| list.get(index).copied())
                    })
                    .collect();
                let streams =
                    lists.iter().cloned().map(Stream::from_vec).collect();
                Stream::braid(streams).to_vec(usize::MAX) == model
            }
        ),
        prop(
            "prepend and append place values at the ends",
            tuples((lists(), int_range(-9, 9), int_range(-9, 9))),
            |(xs, first, last)| {
                let mut model = vec![first];
                model.extend(&xs);
                model.push(last);
                Stream::from_vec(xs)
                    .prepend(first)
                    .append(last)
                    .to_vec(usize::MAX)
                    == model
            }
        ),
        prop(
            "unfold agrees with a countdown model",
            int_range(0u32, 200),
            |n| {
                let countdown =
                    Stream::unfold(n, |k| (k > 0).then(|| (k, k - 1)));
                countdown.to_vec(usize::MAX)
                    == (1..=n).rev().collect::<Vec<_>>()
            }
        ),
        prop(
            "constant repeats its value indefinitely",
            tuples((int_range(-9, 9), int_range(0usize, 500))),
            |(value, count)| Stream::constant(value).to_vec(count)
                == vec![value; count]
        ),
        prop("streams are re-traversable", lists(), |xs: Vec<i32>| {
            let stream =
                Stream::from_vec(xs).map(|x| x + 1).filter(|x| x % 2 == 0);
            stream.to_vec(usize::MAX) == stream.to_vec(usize::MAX)
        }),
    ]
}
