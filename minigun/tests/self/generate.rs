//! Properties of the generators.
//!
//! Each law draws a generator's parameters from other generators and then
//! samples the generator under test from a source of its own, so a
//! mutated generator does not also draw the law's arguments. Phase 2
//! adds the generator-program model, which covers every generator with
//! universal laws.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::marker::PhantomData;

use minigun::generate::{
    DEFAULT_ALPHABET, Generator, bools, bounded_vecs, btree_maps, chars,
    choice, constant, examples, float_range, floats, int_range, ints,
    nonzero_int_range, options, strings, tuples, uniform_float_range, vecs,
};
use minigun::{
    Cardinality, Dissection, Float, Generate, Integer, Rng, Spec, conj, prop,
};

use crate::support::{first_failing, panic_message, samples, seeds};

#[prop(
    "integers stay in range and shrink toward zero or the nearest bound",
    seed = seeds(),
    a = int_range(-1000i64, 1000),
    b = int_range(-1000i64, 1000)
)]
fn int_ranges(seed: u64, a: i64, b: i64) -> bool {
    let (low, high) = (a.min(b), a.max(b));
    let target = low.max(0.min(high));
    samples(&int_range(low, high), seed, 20)
        .into_iter()
        .all(|drawn| {
            (low..=high).contains(&drawn.head)
                && first_failing(drawn, |_| true).0 == target
        })
}

#[prop(
    "an integer range's cardinality counts its values",
    low = int_range(i64::MIN, i64::MAX),
    width = int_range(0u32, 1_000_000)
)]
fn int_range_cardinality(low: i64, width: u32) -> bool {
    let high = low.saturating_add(i64::from(width));
    let count =
        u64::try_from(i128::from(high) - i128::from(low) + 1).expect("small");
    int_range(low, high).cardinality() == Cardinality::finite(count)
}

// Statistical: length 10 has chance 0.0118 per draw, so a miss
// in 2000 draws has chance 5e-11 per attempt.
#[prop(
    "vectors are biased short, reach every short length and at most 100",
    seed = seeds(),
    attempts = 20
)]
fn vector_lengths(seed: u64) -> bool {
    let lengths: Vec<usize> = samples(&vecs(bools()), seed, 2000)
        .iter()
        .map(|drawn| drawn.head.len())
        .collect();
    let short = lengths.iter().filter(|&&length| length <= 10).count();
    let empty = lengths.iter().filter(|&&length| length == 0).count();
    // Lengths up to 10 come with probability above 0.75, the
    // empty vector with about 0.22 (438 of 2000 expected).
    (0..=10).all(|length| lengths.contains(&length))
        && lengths.iter().all(|&length| length <= 100)
        && short > lengths.len() / 2
        && empty > lengths.len() / 7
}

#[prop(
    "bounded vectors keep their bounds while shrinking",
    seed = seeds(),
    a = int_range(0usize, 8),
    b = int_range(0usize, 8)
)]
fn bounded_vectors(seed: u64, a: usize, b: usize) -> bool {
    let (low, high) = (a.min(b), a.max(b));
    samples(&bounded_vecs(low, high, int_range(0, 9)), seed, 20)
        .into_iter()
        .all(|drawn| {
            (low..=high).contains(&drawn.head.len())
                && first_failing(drawn, |_| true).0 == vec![0; low]
        })
}

#[prop(
    "tuples draw each element and multiply the cardinalities",
    seed = seeds(),
    a = int_range(0i32, 50),
    b = int_range(0i32, 50)
)]
fn tuple_elements(seed: u64, a: i32, b: i32) -> bool {
    let pairs = tuples((int_range(0, a), int_range(0, b), constant('c')));
    let expected =
        Cardinality::finite(u64::try_from((a + 1) * (b + 1)).expect("small"));
    pairs.cardinality() == expected
        && samples(&pairs, seed, 20).iter().all(|drawn| {
            let (first, second, c) = drawn.head;
            (0..=a).contains(&first) && (0..=b).contains(&second) && c == 'c'
        })
}

#[prop(
    "filters discard draws and prune shrinks",
    seed = seeds(),
    modulus = int_range(2i32, 6)
)]
fn filters(seed: u64, modulus: i32) -> bool {
    let multiples = int_range(-500, 500).filter(move |x| x % modulus == 0);
    samples(&multiples, seed, 50).into_iter().all(|drawn| {
        drawn.head % modulus == 0
            && drawn.shrinks.iter().all(|child| child.head % modulus == 0)
    })
}

#[prop(
    "maps apply to the value and to every shrink",
    seed = seeds(),
    factor = int_range(1i32, 9)
)]
fn maps(seed: u64, factor: i32) -> bool {
    let scaled = int_range(0, 1000).map(move |x| x * factor);
    samples(&scaled, seed, 20).into_iter().all(|drawn| {
        drawn.head % factor == 0
            && drawn.shrinks.iter().all(|child| child.head % factor == 0)
    })
}

// Statistical laws declare their attempts, so the chance of a
// false failure is bounded per run, not per attempt.
#[prop(
    "wide integers draw their boundary values and shrink to zero",
    seed = seeds(),
    attempts = 20
)]
fn wide_integers(seed: u64) -> bool {
    let drawn = samples(&ints::<i32>(), seed, 1500);
    let heads: Vec<i32> = drawn.iter().map(|drawn| drawn.head).collect();
    // Each boundary has chance 1/50 per draw: missing any of
    // the five from 1500 draws has chance below 5 * 0.98^1500
    // < 1e-12 per attempt. Tiered values stay within 10000.
    [0, 1, -1, i32::MIN, i32::MAX]
        .iter()
        .all(|boundary| heads.contains(boundary))
        && heads.iter().all(|&x| {
            x.unsigned_abs() <= 10_000 || x == i32::MIN || x == i32::MAX
        })
        && drawn
            .into_iter()
            .all(|drawn| first_failing(drawn, |_| true).0 == 0)
}

#[prop("narrow integers draw every value", seed = seeds(), attempts = 20)]
fn narrow_integers(seed: u64) -> bool {
    let drawn: Vec<u8> = samples(&ints::<u8>(), seed, 8000)
        .into_iter()
        .map(|drawn| drawn.head)
        .collect();
    // A value missing from 8000 uniform draws: chance below 256 *
    // (255/256)^8000 < 1e-11 per attempt, 1e-10 per run.
    (0..=255).all(|value| drawn.contains(&value))
}

#[prop(
    "nonzero integers stay in range, never zero, shrinking on their side",
    seed = seeds(),
    a = int_range(-50i64, 50),
    b = int_range(-50i64, 50)
)]
fn nonzero_ranges(seed: u64, a: i64, b: i64) -> bool {
    let (low, high) = (a.min(b), a.max(b));
    minigun::assume(!(low == 0 && high == 0));
    samples(&nonzero_int_range(low, high), seed, 20)
        .into_iter()
        .all(|drawn| {
            let side = drawn.head.signum();
            let nearest = if side > 0 { low.max(1) } else { high.min(-1) };
            (low..=high).contains(&drawn.head)
                && drawn.head != 0
                && drawn.shrinks.iter().all(|child| {
                    child.head.signum() == side
                        && (low..=high).contains(&child.head)
                })
                && first_failing(drawn, |_| true).0 == nearest
        })
}

#[prop(
    "a nonzero range counts its values without zero",
    a = int_range(-50i64, 50),
    b = int_range(-50i64, 50)
)]
fn nonzero_cardinality(a: i64, b: i64) -> bool {
    let (low, high) = (a.min(b), a.max(b));
    minigun::assume(!(low == 0 && high == 0));
    let size = high - low + 1 - i64::from(low <= 0 && 0 <= high);
    nonzero_int_range(low, high).cardinality()
        == Cardinality::finite(u64::try_from(size).expect("positive"))
}

#[prop(
    "float ranges stay in range while shrinking, toward the nearest of zero and the bounds",
    seed = seeds(),
    a = int_range(-1000i32, 1000),
    b = int_range(-1000i32, 1000),
    edges = bools()
)]
fn float_ranges(seed: u64, a: i32, b: i32, edges: bool) -> bool {
    let (low, high) = (f64::from(a.min(b)) / 7.0, f64::from(a.max(b)) / 7.0);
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
            && (first_failing(drawn, |_| true).0 - target).abs() < f64::EPSILON
    })
}

#[prop(
    "narrow float ranges stay in range while shrinking",
    seed = seeds(),
    low = int_range(-1000i32, 1000),
    width = int_range(1i32, 1000)
)]
fn narrow_float_ranges(seed: u64, low: i32, width: i32) -> bool {
    #[allow(clippy::cast_precision_loss)]
    let (low, high) = (low as f32 / 3.0, (low + width) as f32 / 3.0);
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

#[prop(
    "floats are finite and reach both signs and large magnitudes",
    seed = seeds()
)]
fn float_reach(seed: u64) -> bool {
    let drawn: Vec<f64> = samples(&floats(), seed, 500)
        .into_iter()
        .map(|drawn| drawn.head)
        .collect();
    drawn.iter().all(|x| x.is_finite())
        && drawn.iter().any(|&x| x < -1.0)
        && drawn.iter().any(|&x| x > 1.0)
        && drawn.iter().any(|x| x.abs() > 1e4)
}

#[prop("equal seeds give equal values", seed = seeds())]
fn equal_seeds(seed: u64) -> bool {
    let generator =
        tuples((bools(), vecs(int_range(-9, 9)), int_range(0u128, u128::MAX)));
    let heads = |seed| -> Vec<_> {
        samples(&generator, seed, 10)
            .into_iter()
            .map(|drawn| drawn.head)
            .collect()
    };
    heads(seed) == heads(seed)
}

#[prop(
    "default generators draw as the generators they name",
    seed = seeds()
)]
fn default_generators(seed: u64) -> bool {
    type Nested = (Vec<i64>, Option<String>, BTreeMap<u8, char>);
    let named = tuples((
        vecs(ints::<i64>()),
        options(strings(DEFAULT_ALPHABET)),
        btree_maps(ints::<u8>(), chars(DEFAULT_ALPHABET)),
    ));
    examples(&Nested::generator(), 10, seed) == examples(&named, 10, seed)
}

fn check_integer_laws<T: Integer>(a: T, b: T) -> bool {
    let round_trip = T::from_offset(a.to_offset()) == a
        && T::from_offset(b.to_offset()) == b
        && T::from_offset(T::MIN.to_offset()) == T::MIN
        && T::from_offset(T::MAX.to_offset()) == T::MAX
        && T::from_offset(T::ZERO.to_offset()) == T::ZERO;
    let order = a.cmp(&b) == a.to_offset().cmp(&b.to_offset());
    let bounds = T::MIN.to_offset() <= T::ZERO.to_offset()
        && T::ZERO.to_offset() <= T::MAX.to_offset();
    let consecutive = a == T::MAX || {
        let next = T::from_offset(a.to_offset() + 1);
        next > a && next.to_offset() == a.to_offset() + 1
    };
    round_trip && order && bounds && consecutive
}

#[prop(
    "Integer trait offset bijection and ordering hold across all 12 types",
    a = int_range(i128::MIN, i128::MAX),
    b = int_range(i128::MIN, i128::MAX)
)]
fn integer_trait_laws(a: i128, b: i128) -> bool {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    {
        check_integer_laws(a as i8, b as i8)
            && check_integer_laws(a as i16, b as i16)
            && check_integer_laws(a as i32, b as i32)
            && check_integer_laws(a as i64, b as i64)
            && check_integer_laws(a, b)
            && check_integer_laws(a as isize, b as isize)
            && check_integer_laws(a as u8, b as u8)
            && check_integer_laws(a as u16, b as u16)
            && check_integer_laws(a as u32, b as u32)
            && check_integer_laws(a as u64, b as u64)
            && check_integer_laws(a as u128, b as u128)
            && check_integer_laws(a as usize, b as usize)
    }
}

#[prop(
    "Float trait conversions, trunc, and constants hold for f32 and f64",
    x32 = floats::<f32>(),
    x64 = floats::<f64>()
)]
fn float_trait_laws(x32: f32, x64: f64) -> bool {
    let f32_ok = f32::from_f64(x32.to_f64()).to_bits() == x32.to_bits()
        && x32.is_finite() == f32::is_finite(x32)
        && x32.trunc().to_bits() == f32::trunc(x32).to_bits()
        && f32::SMALLEST_SUBNORMAL > 0.0
        && f32::SMALLEST_SUBNORMAL.to_bits() == 1
        && (f32::SMALLEST_EXPONENT - (-149.0)).abs() == 0.0;
    let f64_ok = f64::from_f64(x64.to_f64()).to_bits() == x64.to_bits()
        && x64.is_finite() == f64::is_finite(x64)
        && x64.trunc().to_bits() == f64::trunc(x64).to_bits()
        && f64::SMALLEST_SUBNORMAL > 0.0
        && f64::SMALLEST_SUBNORMAL.to_bits() == 1
        && (f64::SMALLEST_EXPONENT - (-1074.0)).abs() == 0.0;
    f32_ok && f64_ok
}

#[prop(
    "Generator::new, bind, with_cardinality, map functor laws, and f32 floats",
    seed = seeds(),
    n = int_range(1u32, 50)
)]
fn generator_primitives_and_f32(seed: u64, n: u32) -> bool {
    let custom =
        Generator::new(Cardinality::finite(u64::from(n)), move |rng| {
            Some(Dissection::new(
                rng.draw_int(0, n - 1),
                minigun::stream::Stream::empty(),
            ))
        });
    let retagged = custom.clone().with_cardinality(Cardinality::finite(7));
    let bound =
        int_range(1u32, 10).bind(|k| int_range(0u32, k).map(move |v| (k, v)));
    let bound_ok = samples(&bound, seed, 20)
        .iter()
        .all(|d| d.head.1 <= d.head.0 && d.head.0 >= 1);
    let base = int_range(-50i32, 50);
    let map_id = examples(&base.clone().map(|x| x), 15, seed)
        == examples(&base, 15, seed);
    let map_comp =
        examples(&base.clone().map(|x| x + 1).map(|x| x * 2), 15, seed)
            == examples(&base.map(|x| (x + 1) * 2), 15, seed);
    let f32_ok = samples(&floats::<f32>(), seed, 30)
        .iter()
        .all(|d| d.head.is_finite())
        && samples(&uniform_float_range(-5.0f32, 5.0f32), seed, 20)
            .iter()
            .all(|d| (-5.0..=5.0).contains(&d.head));
    let const_ok = constant(n).cardinality() == Cardinality::ONE
        && bools().cardinality() == Cardinality::finite(2);
    custom.cardinality() == Cardinality::finite(u64::from(n))
        && retagged.cardinality() == Cardinality::finite(7)
        && bound_ok
        && map_id
        && map_comp
        && f32_ok
        && const_ok
}

#[prop(
    "Generate defaults draw valid values for all standard Rust types",
    seed = seeds(),
    attempts = 100
)]
fn extended_default_generators(seed: u64) -> bool {
    let mut rng = Rng::seed(seed);
    let ok_prim = bool::generator().sample(&mut rng).is_some()
        && u16::generator().sample(&mut rng).is_some()
        && u32::generator().sample(&mut rng).is_some()
        && u64::generator().sample(&mut rng).is_some()
        && u128::generator().sample(&mut rng).is_some()
        && usize::generator().sample(&mut rng).is_some()
        && i8::generator().sample(&mut rng).is_some()
        && i16::generator().sample(&mut rng).is_some()
        && i32::generator().sample(&mut rng).is_some()
        && i128::generator().sample(&mut rng).is_some()
        && isize::generator().sample(&mut rng).is_some()
        && f32::generator()
            .sample(&mut rng)
            .is_some_and(|d| d.head.is_finite())
        && <()>::generator().sample(&mut rng).map(|d| d.head) == Some(())
        && Rng::generator().sample(&mut rng).is_some()
        && PhantomData::<u8>::generator().sample(&mut rng).is_some();
    let ok_containers =
        Result::<u8, bool>::generator().sample(&mut rng).is_some()
            && Box::<u8>::generator().sample(&mut rng).is_some()
            && <[u8; 3]>::generator().sample(&mut rng).is_some()
            && VecDeque::<u8>::generator().sample(&mut rng).is_some()
            && HashMap::<u8, bool>::generator().sample(&mut rng).is_some()
            && BTreeSet::<u8>::generator().sample(&mut rng).is_some()
            && HashSet::<u8>::generator().sample(&mut rng).is_some()
            && <(u8, u8, u8, u8)>::generator().sample(&mut rng).is_some();
    ok_prim && ok_containers
}

#[prop(
    "reversed or non-finite numeric generator bounds panic",
    lo = int_range(-100i32, 100),
    delta = int_range(1i32, 50),
    nf = choice(vec![
        constant(f64::NAN),
        constant(f64::INFINITY),
        constant(f64::NEG_INFINITY),
    ]),
    attempts = 150
)]
fn invalid_numeric_bounds_panic(lo: i32, delta: i32, nf: f64) -> bool {
    panic_message(|| {
        let _ = int_range(lo + delta, lo);
    })
    .is_some()
        && panic_message(|| {
            let _ = nonzero_int_range(0i32, 0);
        })
        .is_some()
        && panic_message(|| {
            let _ = float_range(f64::from(lo + delta), f64::from(lo));
        })
        .is_some()
        && panic_message(|| {
            let _ = uniform_float_range(nf, 1.0);
        })
        .is_some()
}

pub fn spec() -> Spec {
    conj![
        int_ranges(),
        int_range_cardinality(),
        vector_lengths(),
        bounded_vectors(),
        tuple_elements(),
        filters(),
        maps(),
        wide_integers(),
        narrow_integers(),
        nonzero_ranges(),
        nonzero_cardinality(),
        float_ranges(),
        narrow_float_ranges(),
        float_reach(),
        equal_seeds(),
        default_generators(),
        integer_trait_laws(),
        float_trait_laws(),
        generator_primitives_and_f32(),
        extended_default_generators(),
        invalid_numeric_bounds_panic(),
    ]
}
