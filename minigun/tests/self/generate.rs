//! Properties of the generators.
//!
//! Each law draws a generator's parameters from other generators and then
//! samples the generator under test from a source of its own, so a
//! mutated generator does not also draw the law's arguments. Phase 2
//! adds the generator-program model, which covers every generator with
//! universal laws.

use minigun::generate::{
    Generator, bools, bounded_vecs, constant, int_range, tuples, vecs,
};
use minigun::{Cardinality, Dissection, Rng, Spec, conj, prop};

use crate::support::{first_failing, seeds};

/// Samples from `generator`, discards skipped, up to `count` of them.
fn samples<T: Clone + 'static>(
    generator: &Generator<T>,
    seed: u64,
    count: usize,
) -> Vec<Dissection<T>> {
    let mut rng = Rng::seed(seed);
    (0..count)
        .filter_map(|_| generator.sample(&mut rng))
        .collect()
}

pub fn spec() -> Spec {
    conj![
        prop(
            "integers stay in range and shrink toward zero or the nearest bound",
            tuples((
                seeds(),
                int_range(-1000i64, 1000),
                int_range(-1000i64, 1000)
            )),
            |(seed, a, b)| {
                let (low, high) = (a.min(b), a.max(b));
                let target = low.max(0.min(high));
                samples(&int_range(low, high), seed, 20).into_iter().all(
                    |drawn| {
                        (low..=high).contains(&drawn.head)
                            && first_failing(drawn, |_| true).0 == target
                    },
                )
            }
        ),
        prop(
            "an integer range's cardinality counts its values",
            tuples((int_range(i64::MIN, i64::MAX), int_range(0u32, 1_000_000))),
            |(low, width)| {
                let high = low.saturating_add(i64::from(width));
                let count =
                    u64::try_from(i128::from(high) - i128::from(low) + 1)
                        .expect("small");
                int_range(low, high).cardinality() == Cardinality::finite(count)
            }
        ),
        prop(
            "vectors are biased short, reach every short length and at most 100",
            seeds(),
            |seed| {
                let lengths: Vec<usize> = samples(&vecs(bools()), seed, 2000)
                    .iter()
                    .map(|drawn| drawn.head.len())
                    .collect();
                let short =
                    lengths.iter().filter(|&&length| length <= 10).count();
                let empty =
                    lengths.iter().filter(|&&length| length == 0).count();
                // Lengths up to 10 come with probability above 0.75, the
                // empty vector with about 0.22 (438 of 2000 expected).
                (0..=10).all(|length| lengths.contains(&length))
                    && lengths.iter().all(|&length| length <= 100)
                    && short > lengths.len() / 2
                    && empty > lengths.len() / 7
            }
        ),
        prop(
            "bounded vectors keep their bounds while shrinking",
            tuples((seeds(), int_range(0usize, 8), int_range(0usize, 8))),
            |(seed, a, b)| {
                let (low, high) = (a.min(b), a.max(b));
                samples(&bounded_vecs(low, high, int_range(0, 9)), seed, 20)
                    .into_iter()
                    .all(|drawn| {
                        (low..=high).contains(&drawn.head.len())
                            && first_failing(drawn, |_| true).0 == vec![0; low]
                    })
            }
        ),
        prop(
            "tuples draw each element and multiply the cardinalities",
            tuples((seeds(), int_range(0i32, 50), int_range(0i32, 50))),
            |(seed, a, b)| {
                let pairs =
                    tuples((int_range(0, a), int_range(0, b), constant('c')));
                let expected = Cardinality::finite(
                    u64::try_from((a + 1) * (b + 1)).expect("small"),
                );
                pairs.cardinality() == expected
                    && samples(&pairs, seed, 20).iter().all(|drawn| {
                        let (x, y, c) = drawn.head;
                        (0..=a).contains(&x) && (0..=b).contains(&y) && c == 'c'
                    })
            }
        ),
        prop(
            "filters discard draws and prune shrinks",
            tuples((seeds(), int_range(2i32, 6))),
            |(seed, modulus)| {
                let multiples =
                    int_range(-500, 500).filter(move |x| x % modulus == 0);
                samples(&multiples, seed, 50).into_iter().all(|drawn| {
                    drawn.head % modulus == 0
                        && drawn
                            .shrinks
                            .iter()
                            .all(|child| child.head % modulus == 0)
                })
            }
        ),
        prop(
            "maps apply to the value and to every shrink",
            tuples((seeds(), int_range(1i32, 9))),
            |(seed, factor)| {
                let scaled = int_range(0, 1000).map(move |x| x * factor);
                samples(&scaled, seed, 20).into_iter().all(|drawn| {
                    drawn.head % factor == 0
                        && drawn
                            .shrinks
                            .iter()
                            .all(|child| child.head % factor == 0)
                })
            }
        ),
        prop("equal seeds give equal values", seeds(), |seed| {
            let generator = tuples((
                bools(),
                vecs(int_range(-9, 9)),
                int_range(0u128, u128::MAX),
            ));
            let heads = |seed| -> Vec<_> {
                samples(&generator, seed, 10)
                    .into_iter()
                    .map(|drawn| drawn.head)
                    .collect()
            };
            heads(seed) == heads(seed)
        }),
    ]
}
