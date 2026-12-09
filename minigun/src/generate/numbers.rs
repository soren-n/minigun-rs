//! Generators of integers and floats.

use super::{Generator, constant, count};
use crate::cardinality::Cardinality;
use crate::float::{self, Float};
use crate::integer::Integer;
use crate::rng::Rng;
use crate::shrink;

/// The value of an integer type at `n`; `n` must lie in its range.
fn integer_at<T: Integer>(n: i128) -> T {
    let zero = T::ZERO.to_offset();
    if n >= 0 {
        T::from_offset(zero + n.unsigned_abs())
    } else {
        T::from_offset(zero - n.unsigned_abs())
    }
}

/// Whether the type has values below zero.
fn is_signed<T: Integer>() -> bool {
    T::MIN < T::ZERO
}

/// Probability tiers of [`ints`]: a cumulative chance threshold and the
/// magnitude bound drawn below it, minigun-py's `ints` tiers.
const INT_TIERS: [(f64, i128); 4] =
    [(0.5, 10), (0.75, 100), (0.95, 1000), (1.0, 10_000)];

/// The largest magnitude [`ints`] draws from its tiers.
const INT_TIER_BOUND: i128 = INT_TIERS[INT_TIERS.len() - 1].1;

/// Chance that a draw of [`ints`] is a boundary value.
const BOUNDARY_CHANCE: f64 = 0.1;

/// Types with at most this many values draw uniformly in [`ints`].
const NARROW_SIZE: u128 = 256;

/// A generator of integers of type `T`, biased toward the values that
/// find bugs.
///
/// A type with at most 256 values (`u8`, `i8`) draws every value equally
/// likely, so that a property over it can cover its whole domain. Wider
/// types draw a boundary value with probability 10%: `0`, `1`, `MIN`,
/// `MAX`, and `-1` when signed, each equally likely. They find overflow
/// bugs, since overflow checks are on in test builds. Every other draw
/// takes a magnitude from minigun-py's `ints` tiers: up to 10 with
/// probability 50%, 100 with 25%, 1000 with 20% and 10000 with 5%, and
/// a value of up to that magnitude, of either sign when the type is
/// signed.
///
/// The tiers are those of minigun-py's `ints` (and `nats` for unsigned
/// types); its `small_*` and `big_*` variants have no counterpart, since
/// [`int_range`](super::int_range) covers other magnitudes. The boundary
/// values are new to the Rust version, where overflow panics in tests.
/// `usize` and `isize` take their boundaries from the target, so a value
/// such as `usize::MAX` differs between 32- and 64-bit targets.
///
/// Values shrink toward zero.
///
/// ```
/// use minigun::generate::ints;
/// use minigun::Rng;
///
/// let mut rng = Rng::seed(3);
/// let drawn: Vec<i64> =
///     (0..200).map(|_| ints().sample(&mut rng).unwrap().head).collect();
/// assert!(drawn.contains(&i64::MAX) || drawn.contains(&i64::MIN));
/// ```
#[must_use]
pub fn ints<T: Integer>() -> Generator<T> {
    let span = T::MAX.to_offset() - T::MIN.to_offset();
    if span < NARROW_SIZE {
        return super::int_range(T::MIN, T::MAX);
    }
    let signed = is_signed::<T>();
    let mut boundaries = vec![T::ZERO, integer_at(1), T::MIN, T::MAX];
    if signed {
        boundaries.push(integer_at(-1));
    } else {
        // MIN is zero.
        boundaries.remove(2);
    }
    // The tiered values, and the boundaries outside them: MIN and MAX,
    // and only MAX when unsigned.
    let tiered = if signed {
        2 * INT_TIER_BOUND + 1
    } else {
        INT_TIER_BOUND + 1
    };
    let outside: u128 = if signed { 2 } else { 1 };
    let size = tiered.unsigned_abs() + outside;
    Generator::with_pure_state(
        count(Some(size)),
        true,
        (boundaries, signed),
        |(boundaries, signed), rng| {
            let value = if rng.probability() < BOUNDARY_CHANCE {
                *rng.choice(boundaries)
            } else {
                draw_tiered(rng, *signed)
            };
            Some(shrink::integer(T::ZERO, value))
        },
        |(boundaries, signed), rng| {
            let value = if rng.probability() < BOUNDARY_CHANCE {
                *rng.choice(boundaries)
            } else {
                draw_tiered(rng, *signed)
            };
            Some(value)
        },
    )
}

/// A value of up to a magnitude drawn from [`INT_TIERS`], as minigun-py's
/// `_draw_tiered`.
fn draw_tiered<T: Integer>(rng: &mut Rng, signed: bool) -> T {
    let roll = rng.probability();
    let magnitude = INT_TIERS
        .iter()
        .find(|&&(threshold, _)| roll < threshold)
        .map_or(INT_TIER_BOUND, |&(_, bound)| bound);
    let lower = if signed { -magnitude } else { 0 };
    rng.draw_int(integer_at::<T>(lower), integer_at::<T>(magnitude))
}

/// A generator of integers `n` with `lower_bound <= n <= upper_bound`
/// and `n != 0`, each equally likely, for any integer type.
///
/// For divisors, step counts and other parameters where zero is outside
/// the domain. Unlike filtering zero out of
/// [`int_range`](super::int_range), nothing is discarded, so a collection
/// of such values is never discarded either. A value shrinks toward the
/// non-zero value nearest zero on its own side of zero, and so never
/// shrinks to zero or across it.
///
/// # Panics
///
/// When `lower_bound > upper_bound`, or the range holds no value other
/// than zero.
#[must_use]
pub fn nonzero_int_range<T: Integer>(
    lower_bound: T,
    upper_bound: T,
) -> Generator<T> {
    assert!(
        lower_bound <= upper_bound,
        "nonzero_int_range requires lower_bound <= upper_bound, got \
         {lower_bound:?} > {upper_bound:?}"
    );
    assert!(
        !(lower_bound == T::ZERO && upper_bound == T::ZERO),
        "nonzero_int_range requires a non-zero value in range"
    );
    let holds_zero = lower_bound <= T::ZERO && T::ZERO <= upper_bound;
    let skipped = u128::from(holds_zero);
    let positive_target = lower_bound.max(integer_at(1));
    // Only a range below zero has negative values, and -1 exists there.
    let negative_target =
        (lower_bound < T::ZERO).then(|| upper_bound.min(integer_at(-1)));
    let lower_off = lower_bound.to_offset();
    let span = upper_bound.to_offset() - lower_off;
    let drawn_span = span - skipped;
    let cardinality = count(drawn_span.checked_add(1));
    if const { std::mem::size_of::<T>() <= 8 } {
        let lower_u64 = lower_bound.to_u64_offset();
        let drawn_span_u64 =
            (upper_bound.to_u64_offset() - lower_u64) - u64::from(holds_zero);
        let zero_u64 = T::ZERO.to_u64_offset();
        let pos_target_u64 = positive_target.to_u64_offset();
        let neg_target_u64 =
            negative_target.map(crate::integer::sealed::Sealed::to_u64_offset);
        return Generator::with_pure_state(
            cardinality,
            true,
            (
                lower_u64,
                drawn_span_u64,
                zero_u64,
                holds_zero,
                pos_target_u64,
                neg_target_u64,
            ),
            |&(lower, drawn_span, zero, holds_zero, pos_t, neg_t), rng| {
                let mut value = lower + rng.lemire(drawn_span);
                if holds_zero && value >= zero {
                    value += 1;
                }
                let target = match neg_t {
                    Some(t) if value < zero => t,
                    _ => pos_t,
                };
                Some(shrink::integer_from_u64_offset(target, value))
            },
            |&(lower, drawn_span, zero, holds_zero, _, _), rng| {
                let mut value = lower + rng.lemire(drawn_span);
                if holds_zero && value >= zero {
                    value += 1;
                }
                Some(T::from_u64_offset(value))
            },
        );
    }
    let zero_off = T::ZERO.to_offset();
    let pos_target_off = positive_target.to_offset();
    let neg_target_off = negative_target.map(Integer::to_offset);
    Generator::with_pure_state(
        cardinality,
        true,
        (
            lower_off,
            drawn_span,
            zero_off,
            holds_zero,
            pos_target_off,
            neg_target_off,
        ),
        |&(lower, drawn_span, zero, holds_zero, pos_t, neg_t), rng| {
            let mut value = lower + rng.draw_offset(drawn_span);
            if holds_zero && value >= zero {
                value += 1;
            }
            let target = match neg_t {
                Some(t) if value < zero => t,
                _ => pos_t,
            };
            Some(shrink::integer_from_u128_offset(target, value))
        },
        |&(lower, drawn_span, zero, holds_zero, _, _), rng| {
            let mut value = lower + rng.draw_offset(drawn_span);
            if holds_zero && value >= zero {
                value += 1;
            }
            Some(T::from_offset(value))
        },
    )
}

fn draw_float_value<F: Float>(rng: &mut Rng) -> F {
    let roll = rng.probability();
    let value = if roll < 0.05 {
        if rng.draw_bool() { 0.0 } else { -0.0 }
    } else if roll < 0.20 {
        f64::from(rng.draw_int(-100i32, 100))
    } else {
        let magnitude = float::exp(rng.draw_float(-15.0, 15.0));
        if rng.draw_bool() {
            magnitude
        } else {
            -magnitude
        }
    };
    F::from_f64(value)
}

/// A generator of finite floats of type `F`.
///
/// Draws mix zero and negative zero (5%), integral values from -100 to
/// 100 (15%), and values spread log-uniformly in magnitude between
/// `e^-15` and `e^15` of either sign, as minigun-py's `floats`.
/// Infinities and NaN are never drawn.
///
/// Values shrink toward zero.
#[must_use]
pub fn floats<F: Float>() -> Generator<F> {
    Generator::with_pure_state(
        Cardinality::INFINITE,
        true,
        (),
        |(), rng| Some(shrink::floating(F::ZERO, draw_float_value(rng))),
        |(), rng| Some(draw_float_value(rng)),
    )
}

/// Chance of drawing each bound of a float range.
const BOUND_CHANCE: f64 = 0.05;

/// Chance of drawing zero or a tiny magnitude from a range holding zero.
const TINY_CHANCE: f64 = 0.10;

/// The binary exponent below which tiny magnitudes are spread.
const TINY_EXPONENT: f64 = -20.0;

/// Zero, the smallest subnormal, or a tiny magnitude spread
/// log-uniformly above it, with a sign the range allows, as minigun-py's
/// `_draw_tiny`.
///
/// The range holds zero and is more than one point, so it extends to at
/// least one side of zero.
fn draw_tiny<F: Float>(rng: &mut Rng, lower_bound: F, upper_bound: F) -> F {
    let mut signs = [0.0f64; 2];
    let mut len = 0usize;
    if lower_bound < F::ZERO {
        signs[len] = -1.0;
        len += 1;
    }
    if upper_bound > F::ZERO {
        signs[len] = 1.0;
        len += 1;
    }
    let sign: f64 = *rng.choice(&signs[..len]);
    let magnitude = match rng.draw_int(0u8, 2) {
        0 => return F::from_f64(sign * 0.0),
        1 => F::SMALLEST_SUBNORMAL.to_f64(),
        _ => float::exp2(rng.draw_float(F::SMALLEST_EXPONENT, TINY_EXPONENT)),
    };
    let limit = if sign > 0.0 {
        upper_bound.to_f64()
    } else {
        -lower_bound.to_f64()
    };
    F::from_f64(sign * magnitude.min(limit))
}

/// A generator of floats `x` with `lower_bound <= x <= upper_bound`, of
/// type `F`, biased toward the bounds, zero and tiny magnitudes.
///
/// Numerical code tends to fail at the limits of its parameters and near
/// zero, where products underflow and special functions lose precision.
/// A draw is therefore each bound with probability 5%, and, when the
/// range holds zero, zero or a tiny magnitude with probability 10%: zero,
/// the smallest subnormal float, or a magnitude spread log-uniformly
/// between it and `2^-20`. Every other draw is uniform over the range.
/// minigun-py's `float_range` with `edges`, its default;
/// [`uniform_float_range`] draws every value uniformly.
///
/// Values shrink toward zero, or toward the bound nearest zero when zero
/// is outside the range, and never leave the range.
///
/// ```
/// use minigun::generate::float_range;
/// use minigun::Rng;
///
/// let unit = float_range(0.0f32, 1.0);
/// let drawn = unit.sample(&mut Rng::seed(5)).unwrap().head;
/// assert!((0.0..=1.0).contains(&drawn));
/// ```
///
/// # Panics
///
/// When a bound is NaN or infinite, or `lower_bound > upper_bound`.
#[must_use]
pub fn float_range<F: Float>(lower_bound: F, upper_bound: F) -> Generator<F> {
    floats_between("float_range", lower_bound, upper_bound, true)
}

/// A generator of floats `x` with `lower_bound <= x <= upper_bound`, of
/// type `F`, every draw uniform over the range: minigun-py's
/// `float_range` without `edges`.
///
/// Values shrink as [`float_range`]'s do.
///
/// # Panics
///
/// When a bound is NaN or infinite, or `lower_bound > upper_bound`.
#[must_use]
pub fn uniform_float_range<F: Float>(
    lower_bound: F,
    upper_bound: F,
) -> Generator<F> {
    floats_between("uniform_float_range", lower_bound, upper_bound, false)
}

/// The generator of [`float_range`] (with `edges`) and
/// [`uniform_float_range`]; `name` names the caller in panics.
fn floats_between<F: Float>(
    name: &str,
    lower_bound: F,
    upper_bound: F,
    edges: bool,
) -> Generator<F> {
    assert!(
        lower_bound.is_finite() && upper_bound.is_finite(),
        "{name} requires finite bounds, got {lower_bound:?} and \
         {upper_bound:?}"
    );
    assert!(
        lower_bound <= upper_bound,
        "{name} requires lower_bound <= upper_bound, got \
         {lower_bound:?} > {upper_bound:?}"
    );
    if lower_bound >= upper_bound {
        // Drawn as is, so a range of one signed zero keeps its sign.
        return constant(lower_bound);
    }
    // minigun-py's max(lower_bound, min(0.0, upper_bound)), whose ties
    // keep the first argument: a range from -0.0 shrinks toward -0.0.
    let nearest_zero = if upper_bound < F::ZERO {
        upper_bound
    } else {
        F::ZERO
    };
    let target = if nearest_zero > lower_bound {
        nearest_zero
    } else {
        lower_bound
    };
    let holds_zero = lower_bound <= F::ZERO && F::ZERO <= upper_bound;
    let draw_val = |rng: &mut Rng,
                    lower_bound: F,
                    upper_bound: F,
                    edges: bool,
                    holds_zero: bool|
     -> F {
        if edges {
            let roll = rng.probability();
            if roll < BOUND_CHANCE {
                return lower_bound;
            }
            if roll < 2.0 * BOUND_CHANCE {
                return upper_bound;
            }
            if holds_zero && roll < 2.0 * BOUND_CHANCE + TINY_CHANCE {
                return draw_tiny(rng, lower_bound, upper_bound);
            }
        }
        F::from_f64(rng.draw_float(lower_bound.to_f64(), upper_bound.to_f64()))
    };
    Generator::with_pure_state(
        Cardinality::INFINITE,
        true,
        (lower_bound, upper_bound, target, edges, holds_zero),
        move |&(lo, hi, target, edges, holds_zero), rng| {
            Some(shrink::floating(
                target,
                draw_val(rng, lo, hi, edges, holds_zero),
            ))
        },
        move |&(lo, hi, _, edges, holds_zero), rng| {
            Some(draw_val(rng, lo, hi, edges, holds_zero))
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::heads;

    /// The heads of `count` draws from `generator`.
    fn draws<T: Clone + 'static>(
        generator: &Generator<T>,
        seed: u64,
        count: usize,
    ) -> Vec<T> {
        let mut rng = Rng::seed(seed);
        (0..count)
            .map(|_| generator.sample(&mut rng).expect("no discards").head)
            .collect()
    }

    #[test]
    fn narrow_ints_draw_uniformly() {
        let drawn = draws(&ints::<i8>(), 1, 20_000);
        for value in i8::MIN..=i8::MAX {
            assert!(drawn.contains(&value), "{value} never drawn");
        }
        assert_eq!(ints::<u8>().cardinality(), Cardinality::finite(256));
    }

    #[test]
    fn wide_ints_draw_boundaries_and_small_values() {
        let drawn = draws(&ints::<i64>(), 2, 5000);
        for boundary in [0, 1, -1, i64::MIN, i64::MAX] {
            assert!(drawn.contains(&boundary), "{boundary} never drawn");
        }
        let small = drawn.iter().filter(|x| x.unsigned_abs() <= 10).count();
        assert!(small > 2000, "{small} of 5000 within 10");
        let unsigned = draws(&ints::<u128>(), 3, 5000);
        assert!(unsigned.contains(&u128::MAX));
        assert!(unsigned.iter().all(|&x| x <= 10_000 || x == u128::MAX));
    }

    #[test]
    fn int_cardinalities_count_the_drawable_values() {
        assert_eq!(ints::<i32>().cardinality(), Cardinality::finite(20_003));
        assert_eq!(ints::<u16>().cardinality(), Cardinality::finite(10_002));
    }

    #[test]
    fn nonzero_ints_skip_zero_and_shrink_on_their_side() {
        let generator = nonzero_int_range(-3i32, 3);
        let mut rng = Rng::seed(4);
        let mut seen = std::collections::BTreeSet::new();
        for _ in 0..500 {
            let drawn = generator.sample(&mut rng).unwrap();
            assert_ne!(drawn.head, 0);
            let side = drawn.head.signum();
            assert!(heads(&drawn).iter().all(|x| x.signum() == side));
            seen.insert(drawn.head);
        }
        assert_eq!(seen.into_iter().collect::<Vec<_>>(), [-3, -2, -1, 1, 2, 3]);
        assert_eq!(generator.cardinality(), Cardinality::finite(6));
        assert_eq!(
            nonzero_int_range(0u8, 255).cardinality(),
            Cardinality::finite(255)
        );
        let full = draws(&nonzero_int_range(i128::MIN, i128::MAX), 5, 50);
        assert!(full.iter().all(|&x| x != 0));
    }

    #[test]
    #[should_panic(expected = "requires a non-zero value in range")]
    fn nonzero_int_range_refuses_only_zero() {
        let _ = nonzero_int_range(0i8, 0);
    }

    #[test]
    #[should_panic(expected = "lower_bound <= upper_bound, got 2 > 1")]
    fn nonzero_int_range_refuses_reversed_bounds() {
        let _ = nonzero_int_range(2u8, 1);
    }

    #[test]
    fn floats_are_finite() {
        let wide: Vec<f64> = draws(&floats(), 6, 2000);
        assert!(wide.iter().all(|x| x.is_finite()));
        assert!(wide.iter().any(|&x| x == 0.0 && x.is_sign_negative()));
        assert!(wide.iter().any(|x| x.abs() > 1e5));
        let narrow: Vec<f32> = draws(&floats(), 6, 2000);
        assert!(narrow.iter().all(|x| x.is_finite()));
    }

    #[test]
    fn float_ranges_draw_bounds_zero_and_tiny_values() {
        let drawn = draws(&float_range(-2.0f64, 3.0), 7, 2000);
        assert!(drawn.iter().all(|x| (-2.0..=3.0).contains(x)));
        assert!(drawn.contains(&-2.0) && drawn.contains(&3.0));
        assert!(drawn.contains(&f64::SMALLEST_SUBNORMAL));
        assert!(drawn.iter().any(|&x| x != 0.0 && x.abs() < 1e-6));
        let plain = draws(&uniform_float_range(-2.0f64, 3.0), 7, 2000);
        assert!(!plain.contains(&-2.0) && !plain.contains(&3.0));
        let narrow = draws(&float_range(-1.0f32, 0.0), 8, 2000);
        assert!(narrow.iter().all(|x| (-1.0..=0.0).contains(x)));
        assert!(narrow.contains(&-f32::SMALLEST_SUBNORMAL));
    }

    #[test]
    fn float_ranges_shrink_inside_the_range() {
        let generator = float_range(2.5f64, 1e6);
        let mut rng = Rng::seed(9);
        for _ in 0..200 {
            let drawn = generator.sample(&mut rng).unwrap();
            assert!(
                heads(&drawn).iter().all(|x| (2.5..=1e6).contains(x)),
                "{:?}",
                heads(&drawn)
            );
        }
    }

    #[test]
    fn a_float_range_of_one_signed_zero_keeps_its_sign() {
        let drawn = draws(&float_range(-0.0f64, 0.0), 10, 3);
        assert!(drawn.iter().all(|x| *x == 0.0 && x.is_sign_negative()));
    }

    #[test]
    #[should_panic(expected = "float_range requires finite bounds")]
    fn float_range_refuses_infinite_bounds() {
        let _ = float_range(0.0, f64::INFINITY);
    }

    #[test]
    #[should_panic(expected = "uniform_float_range requires finite bounds")]
    fn float_range_refuses_nan_bounds() {
        let _ = uniform_float_range(f32::NAN, 1.0);
    }

    #[test]
    #[should_panic(expected = "lower_bound <= upper_bound, got 1.0 > 0.0")]
    fn float_range_refuses_reversed_bounds() {
        let _ = float_range(1.0, 0.0);
    }

    /// The draws of the number generators, cross-checked against an
    /// independent Python reimplementation over the same random source;
    /// floats as their bits, so the pin covers every bit, and draws stay
    /// pinned across platforms (see [`crate::float`]).
    #[test]
    #[allow(clippy::unreadable_literal, clippy::too_many_lines)]
    fn number_draws_are_pinned() {
        assert_eq!(
            draws(&ints::<i64>(), 11, 12),
            [-5, -4, 2640, -3, -3, -9, -6340, 10, -9, 473, 723, -10]
        );
        assert_eq!(
            draws(&ints::<u8>(), 12, 8),
            [78, 207, 229, 239, 73, 67, 189, 210]
        );
        assert_eq!(
            draws(&ints::<u32>(), 13, 12),
            [963, 44, 59, 49, 3, 829, 6, 96, 10, 0, 367, 799]
        );
        assert_eq!(
            draws(&nonzero_int_range(-5, 5), 14, 12),
            [3, 2, 5, 5, -3, 3, -3, 3, 1, 3, 4, 4]
        );
        let bits = |values: Vec<f64>| -> Vec<u64> {
            values.into_iter().map(f64::to_bits).collect()
        };
        assert_eq!(
            bits(draws(&floats(), 15, 12)),
            [
                13811970516699208388,
                4625759767262920704,
                4693244771298107323,
                4681245033507294571,
                13841916981820313436,
                13803909263551435120,
                13857857528395726848,
                13822840810193682012,
                0,
                4634907704006017024,
                4546823311449467494,
                13790595152960638949,
            ]
        );
        assert_eq!(
            bits(draws(&float_range(-2.0, 3.0), 16, 16)),
            [
                13834675485223442680,
                13833893039483452474,
                4609454213618927256,
                4585826197488382080,
                13835058055282163712,
                4605992891373162480,
                3679893148982809997,
                4610883541773531704,
                4611848616977317448,
                4613937818241073152,
                13829562924711666928,
                4611777779944790020,
                4613937818241073152,
                4601037869129859800,
                4611970071256481196,
                13813190316517970048,
            ]
        );
        let narrow_floats: Vec<f64> = draws(&floats::<f32>(), 18, 12)
            .into_iter()
            .map(f64::from)
            .collect();
        assert_eq!(
            bits(narrow_floats),
            [
                13874097027912040448,
                4597443613205463040,
                4653192588281511936,
                13842143837566271488,
                13904439308632195072,
                9223372036854775808,
                4613937818241073152,
                13738074432247693312,
                13856309416023818240,
                13786921941413658624,
                13822568586738139136,
                13773454303731646464,
            ]
        );
        let narrow: Vec<f64> = draws(&float_range(-1.0f32, 0.5), 17, 16)
            .into_iter()
            .map(f64::from)
            .collect();
        assert_eq!(
            bits(narrow),
            [
                4585316060617506816,
                4601799615207964672,
                4601094807853465600,
                4599514682405945344,
                13798269644441649152,
                13830554455654793216,
                13823744243841105920,
                13826043488011026432,
                9223372036854775808,
                13820651019668815872,
                13830047141633982464,
                13818265196474400768,
                9223372036854775808,
                13815695537942298624,
                13828790792296071168,
                13829928170503012352,
            ]
        );
    }
}
