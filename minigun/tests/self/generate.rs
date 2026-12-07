//! Properties of the generators.
//!
//! Each law draws a generator's parameters from other generators and then
//! samples the generator under test from a source of its own, so a
//! mutated generator does not also draw the law's arguments. Phase 2
//! adds the generator-program model, which covers every generator with
//! universal laws.

use minigun::generate::{
    bools, bounded_vecs, constant, float_range, floats, int_range, ints,
    nonzero_int_range, tuples, uniform_float_range, vecs,
};
use std::collections::BTreeMap;

use minigun::generate::{
    DEFAULT_ALPHABET, btree_maps, chars, examples, options, strings,
};
use minigun::{Cardinality, Generate, Spec, conj, prop};

use crate::support::{first_failing, samples, seeds};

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
        )
        // Statistical: length 10 has chance 0.0118 per draw, so a miss
        // in 2000 draws has chance 5e-11 per attempt.
        .attempts(20),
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
        // Statistical laws declare their attempts, so the chance of a
        // false failure is bounded per run, not per attempt.
        prop(
            "wide integers draw their boundary values and shrink to zero",
            seeds(),
            |seed| {
                let drawn = samples(&ints::<i32>(), seed, 1500);
                let heads: Vec<i32> =
                    drawn.iter().map(|drawn| drawn.head).collect();
                // Each boundary has chance 1/50 per draw: missing any of
                // the five from 1500 draws has chance below 5 * 0.98^1500
                // < 1e-12 per attempt. Tiered values stay within 10000.
                [0, 1, -1, i32::MIN, i32::MAX]
                    .iter()
                    .all(|boundary| heads.contains(boundary))
                    && heads.iter().all(|&x| {
                        x.unsigned_abs() <= 10_000
                            || x == i32::MIN
                            || x == i32::MAX
                    })
                    && drawn
                        .into_iter()
                        .all(|drawn| first_failing(drawn, |_| true).0 == 0)
            }
        )
        .attempts(20),
        prop("narrow integers draw every value", seeds(), |seed| {
            let drawn: Vec<u8> = samples(&ints::<u8>(), seed, 8000)
                .into_iter()
                .map(|drawn| drawn.head)
                .collect();
            // A value missing from 8000 uniform draws: chance below 256 *
            // (255/256)^8000 < 1e-11 per attempt, 1e-10 per run.
            (0..=255).all(|value| drawn.contains(&value))
        })
        .attempts(20),
        prop(
            "nonzero integers stay in range, never zero, shrinking on their side",
            tuples((seeds(), int_range(-50i64, 50), int_range(-50i64, 50))),
            |(seed, a, b)| {
                let (low, high) = (a.min(b), a.max(b));
                minigun::assume(!(low == 0 && high == 0));
                samples(&nonzero_int_range(low, high), seed, 20)
                    .into_iter()
                    .all(|drawn| {
                        let side = drawn.head.signum();
                        let nearest =
                            if side > 0 { low.max(1) } else { high.min(-1) };
                        (low..=high).contains(&drawn.head)
                            && drawn.head != 0
                            && drawn.shrinks.iter().all(|child| {
                                child.head.signum() == side
                                    && (low..=high).contains(&child.head)
                            })
                            && first_failing(drawn, |_| true).0 == nearest
                    })
            }
        ),
        prop(
            "a nonzero range counts its values without zero",
            tuples((int_range(-50i64, 50), int_range(-50i64, 50))),
            |(a, b)| {
                let (low, high) = (a.min(b), a.max(b));
                minigun::assume(!(low == 0 && high == 0));
                let size = high - low + 1 - i64::from(low <= 0 && 0 <= high);
                nonzero_int_range(low, high).cardinality()
                    == Cardinality::finite(
                        u64::try_from(size).expect("positive"),
                    )
            }
        ),
        prop(
            "float ranges stay in range while shrinking, toward the nearest of zero and the bounds",
            tuples((
                seeds(),
                int_range(-1000i32, 1000),
                int_range(-1000i32, 1000),
                bools()
            )),
            |(seed, a, b, edges)| {
                let (low, high) =
                    (f64::from(a.min(b)) / 7.0, f64::from(a.max(b)) / 7.0);
                let target = if high < 0.0 {
                    high
                } else if low > 0.0 {
                    low
                } else {
                    0.0
                };
                let generator = if edges {
                    float_range(low, high)
                } else {
                    uniform_float_range(low, high)
                };
                samples(&generator, seed, 20).into_iter().all(|drawn| {
                    (low..=high).contains(&drawn.head)
                        && drawn
                            .shrinks
                            .iter()
                            .all(|child| (low..=high).contains(&child.head))
                        && (first_failing(drawn, |_| true).0 - target).abs()
                            < f64::EPSILON
                })
            }
        ),
        prop(
            "narrow float ranges stay in range while shrinking",
            tuples((seeds(), int_range(-1000i32, 1000), int_range(1i32, 1000))),
            |(seed, low, width)| {
                #[allow(clippy::cast_precision_loss)]
                let (low, high) =
                    (low as f32 / 3.0, (low + width) as f32 / 3.0);
                samples(&float_range(low, high), seed, 50)
                    .iter()
                    .all(|drawn| {
                        (low..=high).contains(&drawn.head)
                            && drawn
                                .shrinks
                                .iter()
                                .all(|child| (low..=high).contains(&child.head))
                    })
            }
        ),
        prop(
            "floats are finite and reach both signs and large magnitudes",
            seeds(),
            |seed| {
                let drawn: Vec<f64> = samples(&floats(), seed, 500)
                    .into_iter()
                    .map(|drawn| drawn.head)
                    .collect();
                drawn.iter().all(|x| x.is_finite())
                    && drawn.iter().any(|&x| x < -1.0)
                    && drawn.iter().any(|&x| x > 1.0)
                    && drawn.iter().any(|x| x.abs() > 1e4)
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
        prop(
            "default generators draw as the generators they name",
            seeds(),
            |seed| {
                type Nested = (Vec<i64>, Option<String>, BTreeMap<u8, char>);
                let named = tuples((
                    vecs(ints::<i64>()),
                    options(strings(DEFAULT_ALPHABET)),
                    btree_maps(ints::<u8>(), chars(DEFAULT_ALPHABET)),
                ));
                examples(&Nested::generator(), 10, seed)
                    == examples(&named, 10, seed)
            }
        ),
    ]
}
