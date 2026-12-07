//! Properties of the random source.

use minigun::generate::{bounded_vecs, int_range, vecs};
use minigun::{Rng, Spec, conj, prop};

use crate::support::seeds;

/// Descriptions: short ASCII words.
fn descs() -> minigun::Generator<String> {
    bounded_vecs(0, 12, int_range(b'a', b'z'))
        .map(|bytes| String::from_utf8(bytes).expect("ASCII letters"))
}

#[prop("equal seeds give equal draws", seed = seeds())]
fn equal_seeds(seed: u64) -> bool {
    let mut a = Rng::seed(seed);
    let mut b = Rng::seed(seed);
    (0..16).all(|_| a.next_u64() == b.next_u64())
        && a.draw_int(i128::MIN, i128::MAX) == b.draw_int(i128::MIN, i128::MAX)
        && a.draw_float(-1.0, 1.0).to_bits()
            == b.draw_float(-1.0, 1.0).to_bits()
}

#[prop(
    "a property's source depends only on the seed and its description",
    seed = seeds(),
    a = descs(),
    b = descs()
)]
fn property_source(seed: u64, a: String, b: String) -> bool {
    let same = Rng::for_property(seed, &a).next_u64()
        == Rng::for_property(seed, &a).next_u64();
    // Distinct descriptions collide with chance 2^-64.
    let distinct = a == b
        || Rng::for_property(seed, &a).next_u64()
            != Rng::for_property(seed, &b).next_u64();
    same && distinct
}

#[prop(
    "integer draws stay within their bounds",
    seed = seeds(),
    a = int_range(i64::MIN, i64::MAX),
    b = int_range(i64::MIN, i64::MAX)
)]
fn integer_bounds(seed: u64, a: i64, b: i64) -> bool {
    let (low, high) = (a.min(b), a.max(b));
    let mut rng = Rng::seed(seed);
    (0..20).all(|_| (low..=high).contains(&rng.draw_int(low, high)))
}

#[prop(
    "wide integer draws stay within their bounds",
    seed = seeds(),
    a = int_range(0u128, u128::MAX),
    b = int_range(0u128, u128::MAX)
)]
fn wide_integer_bounds(seed: u64, a: u128, b: u128) -> bool {
    let (low, high) = (a.min(b), a.max(b));
    let mut rng = Rng::seed(seed);
    (0..20).all(|_| (low..=high).contains(&rng.draw_int(low, high)))
}

#[prop(
    "a draw from a single value returns it",
    seed = seeds(),
    value = int_range(i8::MIN, i8::MAX)
)]
fn single_value(seed: u64, value: i8) -> bool {
    Rng::seed(seed).draw_int(value, value) == value
}

#[prop(
    "float draws stay within their bounds",
    seed = seeds(),
    low = int_range(-1_000_000i32, 1_000_000),
    width = int_range(0i32, 1_000_000)
)]
fn float_bounds(seed: u64, low: i32, width: i32) -> bool {
    let low = f64::from(low) / 1000.0;
    let high = low + f64::from(width) / 1000.0;
    let mut rng = Rng::seed(seed);
    (0..20).all(|_| (low..=high).contains(&rng.draw_float(low, high)))
        && rng.draw_float(f64::MIN, f64::MAX).is_finite()
}

#[prop("probabilities lie in the unit interval", seed = seeds())]
fn probabilities(seed: u64) -> bool {
    let mut rng = Rng::seed(seed);
    (0..50).all(|_| (0.0..1.0).contains(&rng.probability()))
}

#[prop(
    "choices draw an item, never one of weight zero",
    seed = seeds(),
    weights = vecs(int_range(0u64, 3))
)]
fn choices(seed: u64, weights: Vec<u64>) -> bool {
    minigun::assume(weights.iter().any(|&weight| weight > 0));
    let items: Vec<usize> = (0..weights.len()).collect();
    let mut rng = Rng::seed(seed);
    (0..20).all(|_| {
        let index = *rng.weighted_choice(&weights, &items);
        weights[index] > 0 && items.contains(rng.choice(&items))
    })
}

#[prop(
    "forks are deterministic and differ from their parent",
    seed = seeds()
)]
fn forks(seed: u64) -> bool {
    let mut a = Rng::seed(seed);
    let mut b = Rng::seed(seed);
    let mut child_a = a.fork();
    let mut child_b = b.fork();
    child_a.next_u64() == child_b.next_u64()
        && a.next_u64() == b.next_u64()
        && child_a.next_u64() != a.next_u64()
}

pub fn spec() -> Spec {
    conj![
        equal_seeds(),
        property_source(),
        integer_bounds(),
        wide_integer_bounds(),
        single_value(),
        float_bounds(),
        probabilities(),
        choices(),
        forks(),
    ]
}
