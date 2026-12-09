//! Properties of the random source.

use minigun::generate::{bounded_vecs, choice, constant, int_range, vecs};
use minigun::{Rng, Spec, conj, prop};

use crate::support::{panic_message, seeds};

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

#[prop(
    "draw_bool covers both outcomes and mid-stream clone reproduces equal draws",
    seed = seeds(),
    steps = int_range(0usize, 10)
)]
fn bool_and_clone(seed: u64, steps: usize) -> bool {
    let mut a = Rng::seed(seed);
    for _ in 0..steps {
        let _ = a.next_u64();
    }
    let mut b = a.clone();
    let eq_mid = a == b;
    let bools_a: Vec<bool> = (0..64).map(|_| a.draw_bool()).collect();
    let bools_b: Vec<bool> = (0..64).map(|_| b.draw_bool()).collect();
    let reaches_both =
        bools_a.iter().any(|&v| v) && bools_a.iter().any(|&v| !v);
    eq_mid
        && bools_a == bools_b
        && a.next_u64() == b.next_u64()
        && a == b
        && reaches_both
}

#[prop(
    "distinct seeds give distinct property sources for the same description",
    a = seeds(),
    b = seeds(),
    desc = descs()
)]
fn property_source_seeds(a: u64, b: u64, desc: String) -> bool {
    a == b
        || Rng::for_property(a, &desc).next_u64()
            != Rng::for_property(b, &desc).next_u64()
}

#[prop(
    "draw_float handles equal bounds, signed zeros, and overflowing spans",
    seed = seeds(),
    bound = choice(vec![
        constant(0.0f64),
        constant(-0.0f64),
        constant(1.5f64),
        constant(-f64::MAX),
        constant(f64::MAX),
    ])
)]
fn float_edge_spans(seed: u64, bound: f64) -> bool {
    let mut rng = Rng::seed(seed);
    #[allow(clippy::float_cmp)]
    let exact = rng.draw_float(bound, bound) == bound;
    let zero_pair = rng.draw_float(-0.0, 0.0) == 0.0;
    let wide = (0..20).all(|_| {
        let v = rng.draw_float(-f64::MAX, f64::MAX);
        v.is_finite()
    });
    exact && zero_pair && wide
}

#[prop(
    "invalid rng bounds and empty choices panic",
    lo = int_range(-100i32, 100),
    delta = int_range(1i32, 50),
    non_finite = choice(vec![
        constant(f64::NAN),
        constant(f64::INFINITY),
        constant(f64::NEG_INFINITY),
    ]),
    n = int_range(0usize, 5),
    attempts = 200
)]
fn invalid_rng_panics(lo: i32, delta: i32, non_finite: f64, n: usize) -> bool {
    let bad_int = panic_message(|| {
        let _ = Rng::seed(1).draw_int(lo + delta, lo);
    })
    .is_some();
    let bad_float_order = panic_message(|| {
        let _ = Rng::seed(1).draw_float(f64::from(lo + delta), f64::from(lo));
    })
    .is_some();
    let bad_float_nf = panic_message(|| {
        let _ = Rng::seed(1).draw_float(non_finite, 1.0);
    })
    .is_some();
    let empty_choice = panic_message(|| {
        let empty: [u8; 0] = [];
        let _ = Rng::seed(1).choice(&empty);
    })
    .is_some();
    let zero_weights = panic_message(|| {
        let weights = vec![0u64; n];
        let items: Vec<usize> = (0..n).collect();
        let _ = Rng::seed(1).weighted_choice(&weights, &items);
    })
    .is_some();
    let mismatched = panic_message(|| {
        let _ = Rng::seed(1).weighted_choice(&[1, 2], &[0]);
    })
    .is_some();
    bad_int
        && bad_float_order
        && bad_float_nf
        && empty_choice
        && zero_weights
        && mismatched
}

#[cfg(feature = "rand_core")]
#[prop(
    "rand_core fill_bytes matches next_u64 little-endian chunks and next_u32 high bits",
    seed = seeds(),
    len = int_range(0usize, 65)
)]
fn rand_core_draws(seed: u64, len: usize) -> bool {
    use rand_core::Rng as _;
    let mut a = Rng::seed(seed);
    let mut b = Rng::seed(seed);
    let mut buf = vec![0u8; len];
    a.fill_bytes(&mut buf);
    let mut expected = Vec::with_capacity(len);
    while expected.len() < len {
        let word = b.next_u64().to_le_bytes();
        let take = (len - expected.len()).min(8);
        expected.extend_from_slice(&word[..take]);
    }
    let u32_a = a.next_u32();
    let u32_expected = (b.next_u64() >> 32) as u32;
    buf == expected && u32_a == u32_expected
}

#[cfg(feature = "rand_core")]
#[prop(
    "rand_core SeedableRng matches Rng::seed and is deterministic for 32-byte seeds",
    seed = seeds(),
    bytes = bounded_vecs(32, 32, int_range(0u8, u8::MAX))
)]
fn rand_core_seedable(seed: u64, bytes: Vec<u8>) -> bool {
    use rand_core::SeedableRng as _;
    let arr: [u8; 32] = bytes.try_into().expect("32 bytes");
    let from_u64 = Rng::seed_from_u64(seed) == Rng::seed(seed);
    let zero = Rng::from_seed([0u8; 32]) == Rng::seed(0);
    let mut r1 = Rng::from_seed(arr);
    let mut r2 = Rng::from_seed(arr);
    let draws1: Vec<u64> = (0..8).map(|_| r1.next_u64()).collect();
    let draws2: Vec<u64> = (0..8).map(|_| r2.next_u64()).collect();
    from_u64 && zero && draws1 == draws2 && draws1.iter().any(|&w| w != 0)
}

pub fn spec() -> Spec {
    conj![
        equal_seeds(),
        property_source(),
        property_source_seeds(),
        integer_bounds(),
        wide_integer_bounds(),
        single_value(),
        float_bounds(),
        float_edge_spans(),
        probabilities(),
        choices(),
        forks(),
        bool_and_clone(),
        invalid_rng_panics(),
        #[cfg(feature = "rand_core")]
        rand_core_draws(),
        #[cfg(feature = "rand_core")]
        rand_core_seedable(),
    ]
}
