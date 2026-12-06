//! Properties of the random source.

use minigun::generate::{bounded_vecs, int_range, tuples, vecs};
use minigun::{Rng, Spec, conj, prop};

use crate::support::seeds;

/// Descriptions: short ASCII words.
fn descs() -> minigun::Generator<String> {
    bounded_vecs(0, 12, int_range(b'a', b'z'))
        .map(|bytes| String::from_utf8(bytes).expect("ASCII letters"))
}

pub fn spec() -> Spec {
    conj![
        prop("equal seeds give equal draws", seeds(), |seed| {
            let mut a = Rng::seed(seed);
            let mut b = Rng::seed(seed);
            (0..16).all(|_| a.next_u64() == b.next_u64())
                && a.draw_int(i128::MIN, i128::MAX)
                    == b.draw_int(i128::MIN, i128::MAX)
                && a.draw_float(-1.0, 1.0).to_bits()
                    == b.draw_float(-1.0, 1.0).to_bits()
        }),
        prop(
            "a property's source depends only on the seed and its description",
            tuples((seeds(), descs(), descs())),
            |(seed, a, b)| {
                let same = Rng::for_property(seed, &a).next_u64()
                    == Rng::for_property(seed, &a).next_u64();
                // Distinct descriptions collide with chance 2^-64.
                let distinct = a == b
                    || Rng::for_property(seed, &a).next_u64()
                        != Rng::for_property(seed, &b).next_u64();
                same && distinct
            }
        ),
        prop(
            "integer draws stay within their bounds",
            tuples((
                seeds(),
                int_range(i64::MIN, i64::MAX),
                int_range(i64::MIN, i64::MAX)
            )),
            |(seed, a, b)| {
                let (low, high) = (a.min(b), a.max(b));
                let mut rng = Rng::seed(seed);
                (0..20).all(|_| (low..=high).contains(&rng.draw_int(low, high)))
            }
        ),
        prop(
            "wide integer draws stay within their bounds",
            tuples((
                seeds(),
                int_range(0u128, u128::MAX),
                int_range(0u128, u128::MAX)
            )),
            |(seed, a, b)| {
                let (low, high) = (a.min(b), a.max(b));
                let mut rng = Rng::seed(seed);
                (0..20).all(|_| (low..=high).contains(&rng.draw_int(low, high)))
            }
        ),
        prop(
            "a draw from a single value returns it",
            tuples((seeds(), int_range(i8::MIN, i8::MAX))),
            |(seed, value)| Rng::seed(seed).draw_int(value, value) == value
        ),
        prop(
            "float draws stay within their bounds",
            tuples((
                seeds(),
                int_range(-1_000_000i32, 1_000_000),
                int_range(0i32, 1_000_000)
            )),
            |(seed, low, width)| {
                let low = f64::from(low) / 1000.0;
                let high = low + f64::from(width) / 1000.0;
                let mut rng = Rng::seed(seed);
                (0..20)
                    .all(|_| (low..=high).contains(&rng.draw_float(low, high)))
                    && rng.draw_float(f64::MIN, f64::MAX).is_finite()
            }
        ),
        prop("probabilities lie in the unit interval", seeds(), |seed| {
            let mut rng = Rng::seed(seed);
            (0..50).all(|_| (0.0..1.0).contains(&rng.probability()))
        }),
        prop(
            "choices draw an item, never one of weight zero",
            tuples((seeds(), vecs(int_range(0u64, 3)))),
            |(seed, weights)| {
                minigun::assume(weights.iter().any(|&weight| weight > 0));
                let items: Vec<usize> = (0..weights.len()).collect();
                let mut rng = Rng::seed(seed);
                (0..20).all(|_| {
                    let index = *rng.weighted_choice(&weights, &items);
                    weights[index] > 0 && items.contains(rng.choice(&items))
                })
            }
        ),
        prop(
            "forks are deterministic and differ from their parent",
            seeds(),
            |seed| {
                let mut a = Rng::seed(seed);
                let mut b = Rng::seed(seed);
                let mut child_a = a.fork();
                let mut child_b = b.fork();
                child_a.next_u64() == child_b.next_u64()
                    && a.next_u64() == b.next_u64()
                    && child_a.next_u64() != a.next_u64()
            }
        ),
    ]
}
