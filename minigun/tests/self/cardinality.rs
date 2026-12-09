//! Properties of `minigun::cardinality`: semiring laws, total order,
//! zero annihilation, saturation, and `Display` formatting.

use std::cmp::Ordering;

use minigun::Cardinality;
use minigun::generate::{
    Generator, choice, constant, float_range, int_range, one_of, tuples,
};
use minigun::{Spec, conj, prop};

use crate::support::panic_message;

/// Representative cardinalities across every regime: zero, small integers,
/// fractional sizes, thousands, millions, near-overflow, and infinity.
fn cardinalities() -> Generator<Cardinality> {
    choice(vec![
        constant(Cardinality::ZERO),
        constant(Cardinality::ONE),
        constant(Cardinality::INFINITE),
        int_range(0u64, 2_000_000).map(Cardinality::finite),
        float_range(0.0, 1e12).map(Cardinality::new),
        one_of(&[1e100, 1e200, 1e308, f64::MAX]).map(Cardinality::new),
    ])
}

#[minigun::prop(
    "constants, finite(), size(), is_finite(), and -0.0 normalization",
    n = int_range(0u64, 1_000_000_000)
)]
fn constants_and_finite(n: u64) -> bool {
    let finite = Cardinality::finite(n);
    let neg_zero = Cardinality::new(-0.0);
    Cardinality::ZERO.size().to_bits() == 0.0f64.to_bits()
        && Cardinality::ZERO.is_finite()
        && Cardinality::ONE.size().to_bits() == 1.0f64.to_bits()
        && Cardinality::ONE.is_finite()
        && !Cardinality::INFINITE.is_finite()
        && Cardinality::INFINITE.size().is_infinite()
        && finite.is_finite()
        && finite.size().to_bits() == (n as f64).to_bits()
        && neg_zero == Cardinality::ZERO
        && neg_zero.cmp(&Cardinality::ZERO) == Ordering::Equal
        && neg_zero.size().is_sign_positive()
}

#[minigun::prop(
    "Cardinality::new rejects negative values and NaN",
    bad = choice(vec![
        float_range(-1e12, -1e-12),
        constant(-f64::MIN_POSITIVE),
        constant(f64::NEG_INFINITY),
        constant(f64::NAN),
    ])
)]
fn rejects_negative_and_nan(bad: f64) -> bool {
    panic_message(|| {
        let _ = Cardinality::new(bad);
    })
    .is_some_and(|msg| msg.contains("non-negative"))
}

#[minigun::prop(
    "addition is commutative, has ZERO identity, and saturates at INFINITE",
    a = cardinalities(),
    b = cardinalities()
)]
fn add_laws(a: Cardinality, b: Cardinality) -> bool {
    let sum = a + b;
    let expected = Cardinality::new(a.size() + b.size());
    sum == b + a
        && a + Cardinality::ZERO == a
        && Cardinality::ZERO + a == a
        && a + Cardinality::INFINITE == Cardinality::INFINITE
        && Cardinality::INFINITE + a == Cardinality::INFINITE
        && sum == expected
        && sum >= a
        && sum >= b
}

#[minigun::prop(
    "multiplication is commutative, has ONE identity, ZERO annihilates INFINITE",
    a = cardinalities(),
    b = cardinalities()
)]
fn mul_laws(a: Cardinality, b: Cardinality) -> bool {
    let prod = a * b;
    let zero_annihilates = a * Cardinality::ZERO == Cardinality::ZERO
        && Cardinality::ZERO * a == Cardinality::ZERO
        && Cardinality::INFINITE * Cardinality::ZERO == Cardinality::ZERO
        && Cardinality::ZERO * Cardinality::INFINITE == Cardinality::ZERO;
    let expected = if a == Cardinality::ZERO || b == Cardinality::ZERO {
        Cardinality::ZERO
    } else {
        Cardinality::new(a.size() * b.size())
    };
    prod == b * a
        && a * Cardinality::ONE == a
        && Cardinality::ONE * a == a
        && zero_annihilates
        && prod == expected
}

#[minigun::prop(
    "exponentiation identities and saturation",
    a = cardinalities(),
    b = cardinalities()
)]
fn pow_laws(a: Cardinality, b: Cardinality) -> bool {
    let power = a.pow(b);
    let zero_base = if b > Cardinality::ZERO {
        Cardinality::ZERO.pow(b) == Cardinality::ZERO
    } else {
        Cardinality::ZERO.pow(b) == Cardinality::ONE
    };
    a.pow(Cardinality::ZERO) == Cardinality::ONE
        && a.pow(Cardinality::ONE) == a
        && Cardinality::ONE.pow(b) == Cardinality::ONE
        && zero_base
        && power == Cardinality::new(a.size().powf(b.size()))
}

#[minigun::prop(
    "Ord and Eq form a total order agreeing with size()",
    a = cardinalities(),
    b = cardinalities(),
    c = cardinalities()
)]
fn total_order(a: Cardinality, b: Cardinality, c: Cardinality) -> bool {
    let reflexive = a.eq(&a) && a.cmp(&a) == Ordering::Equal;
    let antisymmetric = a.cmp(&b) == b.cmp(&a).reverse();
    let eq_agrees = (a == b) == (a.cmp(&b) == Ordering::Equal);
    let partial_agrees = a.partial_cmp(&b) == Some(a.cmp(&b));
    let size_agrees = a.cmp(&b) == a.size().total_cmp(&b.size());
    let transitive = !(a <= b && b <= c) || a <= c;
    let bounds = Cardinality::ZERO <= a && a <= Cardinality::INFINITE;
    reflexive
        && antisymmetric
        && eq_agrees
        && partial_agrees
        && size_agrees
        && transitive
        && bounds
}

#[minigun::prop(
    "Display renders inf, plain integers, comma-grouped thousands, and sci",
    c = cardinalities()
)]
fn display_format(c: Cardinality) -> bool {
    let text = c.to_string();
    let size = c.size();
    if !size.is_finite() {
        return text == "inf";
    }
    if size < 1000.0 {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let expected = (size as u64).to_string();
        return text == expected && !text.contains(',') && !text.contains('e');
    }
    if size < 1e6 {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let whole = (size as u64).to_string();
        let (thousands, units) = whole.split_at(whole.len() - 3);
        return text == format!("{thousands},{units}");
    }
    let Some((mantissa, exp)) = text.split_once("e+") else {
        return false;
    };
    let Some((whole, frac)) = mantissa.split_once('.') else {
        return false;
    };
    whole.len() == 1
        && whole.bytes().all(|b| b.is_ascii_digit())
        && frac.len() == 1
        && frac.bytes().all(|b| b.is_ascii_digit())
        && exp.len() >= 2
        && exp.bytes().all(|b| b.is_ascii_digit())
}

pub fn spec() -> Spec {
    let small_triples = tuples((
        int_range(0u64, 500).map(Cardinality::finite),
        int_range(0u64, 500).map(Cardinality::finite),
        int_range(0u64, 500).map(Cardinality::finite),
    ));
    conj![
        constants_and_finite(),
        rejects_negative_and_nan(),
        add_laws(),
        mul_laws(),
        pow_laws(),
        total_order(),
        display_format(),
        prop(
            "small finite cardinalities satisfy exact distributivity",
            small_triples,
            |(a, b, c): (Cardinality, Cardinality, Cardinality)| {
                a * (b + c) == a * b + a * c
            },
        ),
    ]
}
