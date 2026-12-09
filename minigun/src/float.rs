//! Float types, and the exponential the float generators draw with.
//!
//! The generators compute in `f64` and round each value to its type
//! once. Draws stay pinned across platforms: the exponential uses only
//! additions, multiplications and divisions, which IEEE 754 rounds
//! exactly the same everywhere, where the platform's `exp` and `powf`
//! may differ in the last place.

use std::fmt::Debug;
use std::ops::{Add, Div, Mul, Neg, Sub};

pub(crate) mod sealed {
    pub trait Sealed: Copy {
        fn to_bits_u64(self) -> u64;
        fn from_bits_u64(bits: u64) -> Self;
    }
}

/// A primitive float type: `f32` or `f64`.
///
/// The trait is sealed; it cannot be implemented outside this crate.
pub trait Float:
    Copy
    + PartialOrd
    + Debug
    + 'static
    + Add<Output = Self>
    + Sub<Output = Self>
    + Mul<Output = Self>
    + Div<Output = Self>
    + Neg<Output = Self>
    + sealed::Sealed
{
    /// Positive zero.
    const ZERO: Self;

    /// Two, the divisor of a midpoint.
    const TWO: Self;

    /// The smallest positive value, a subnormal.
    const SMALLEST_SUBNORMAL: Self;

    /// The binary exponent of [`SMALLEST_SUBNORMAL`](Float::SMALLEST_SUBNORMAL):
    /// -1074 for `f64`, -149 for `f32`.
    const SMALLEST_EXPONENT: f64;

    /// The value as an `f64`, exactly.
    fn to_f64(self) -> f64;

    /// The value of this type nearest to `value`, ties to even.
    fn from_f64(value: f64) -> Self;

    /// Whether the value is neither infinite nor NaN.
    fn is_finite(self) -> bool;

    /// The integer part of the value, rounded toward zero.
    #[must_use]
    fn trunc(self) -> Self;
}

impl sealed::Sealed for f64 {
    #[inline]
    fn to_bits_u64(self) -> u64 {
        self.to_bits()
    }

    #[inline]
    fn from_bits_u64(bits: u64) -> Self {
        f64::from_bits(bits)
    }
}

impl Float for f64 {
    const ZERO: Self = 0.0;
    const TWO: Self = 2.0;
    const SMALLEST_SUBNORMAL: Self = f64::from_bits(1);
    const SMALLEST_EXPONENT: f64 = -1074.0;

    fn to_f64(self) -> f64 {
        self
    }

    fn from_f64(value: f64) -> Self {
        value
    }

    fn is_finite(self) -> bool {
        f64::is_finite(self)
    }

    fn trunc(self) -> Self {
        f64::trunc(self)
    }
}

impl sealed::Sealed for f32 {
    #[inline]
    fn to_bits_u64(self) -> u64 {
        u64::from(self.to_bits())
    }

    #[inline]
    #[allow(clippy::cast_possible_truncation)]
    fn from_bits_u64(bits: u64) -> Self {
        f32::from_bits(bits as u32)
    }
}

impl Float for f32 {
    const ZERO: Self = 0.0;
    const TWO: Self = 2.0;
    const SMALLEST_SUBNORMAL: Self = f32::from_bits(1);
    const SMALLEST_EXPONENT: f64 = -149.0;

    fn to_f64(self) -> f64 {
        f64::from(self)
    }

    #[allow(clippy::cast_possible_truncation)]
    fn from_f64(value: f64) -> Self {
        // Rounds to nearest, ties to even; out of range gives infinity.
        value as f32
    }

    fn is_finite(self) -> bool {
        f32::is_finite(self)
    }

    fn trunc(self) -> Self {
        f32::trunc(self)
    }
}

/// `2^n` for an integer `n` from -1022 to 1023, exactly.
#[allow(clippy::cast_sign_loss)]
fn power_of_two(n: i32) -> f64 {
    debug_assert!((-1022..=1023).contains(&n), "exponent {n} out of range");
    // A normal float with a zero mantissa and the biased exponent n.
    f64::from_bits(((n + 1023) as u64) << 52)
}

/// `2^x`, from basic arithmetic only, so every platform computes the same
/// bits. Accurate to about 2 ulp, which the generators need, not correct
/// rounding.
///
/// `x` must lie between -1074 and 1023; results below 2^-1022 are
/// subnormal, rounded once.
#[allow(clippy::cast_possible_truncation)]
pub(crate) fn exp2(x: f64) -> f64 {
    debug_assert!((-1074.0..1024.0).contains(&x), "exponent {x} out of range");
    let whole = x.floor();
    // Exact except for x in (-1, 0), where it may round by under an ulp.
    let fraction = x - whole;
    // e^t for t = fraction * ln 2 in [0, ln 2), by its Taylor series in
    // Horner form; the terms past the 20th are below 2^-60.
    let t = fraction * std::f64::consts::LN_2;
    let mut mantissa = 1.0;
    for k in (1..=20).rev() {
        mantissa = 1.0 + t * mantissa / f64::from(k);
    }
    // Exact for |x| < 2^31, which the range ensures.
    let n = whole as i32;
    if n >= -1022 {
        mantissa * power_of_two(n)
    } else {
        // Scaled into the normal range first, so the result is rounded
        // into the subnormals once.
        mantissa * power_of_two(n + 128) * power_of_two(-128)
    }
}

/// `e^x`, as [`exp2`] of `x * log2(e)`, which must lie within its range.
/// The rounding of that product makes it less accurate than `exp2`:
/// within about 16 ulp for `|x| <= 15`.
pub(crate) fn exp(x: f64) -> f64 {
    exp2(x * std::f64::consts::LOG2_E)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn powers_of_two_are_exact() {
        for n in -1074..=1023 {
            let expected = if n >= -1022 {
                2f64.powi(n)
            } else {
                // powi underflows in steps; build the subnormal directly.
                f64::from_bits(1u64 << (n + 1074))
            };
            assert_eq!(exp2(f64::from(n)), expected, "2^{n}");
        }
    }

    #[test]
    fn exp2_and_exp_are_accurate() {
        let mut x = -1074.0;
        while x < 1023.0 {
            let (ours, std) = (exp2(x), x.exp2());
            assert!(
                (ours - std).abs() <= 4.0 * std * f64::EPSILON
                    || (ours - std).abs() <= f64::from_bits(1),
                "2^{x}: {ours} against {std}"
            );
            x += 0.37;
        }
        let mut x = -15.0;
        while x <= 15.0 {
            let (ours, std) = (exp(x), x.exp());
            assert!(
                (ours - std).abs() <= 8.0 * std * f64::EPSILON,
                "e^{x}: {ours} against {std}"
            );
            x += 0.013;
        }
    }

    #[test]
    fn exp2_is_monotone() {
        let mut previous = 0.0;
        let mut x = -1074.0;
        while x < 1023.0 {
            let value = exp2(x);
            assert!(value >= previous, "2^{x} = {value} < {previous}");
            previous = value;
            x += 0.001_7;
        }
    }

    #[test]
    fn conversions_round_to_nearest() {
        assert_eq!(f32::from_f64(0.1), 0.1f32);
        assert_eq!(f32::from_f64(f64::from(f32::MAX)), f32::MAX);
        assert_eq!(f32::from_f64(2f64.powi(-149)), f32::SMALLEST_SUBNORMAL);
        assert_eq!(f64::SMALLEST_SUBNORMAL, 5e-324);
        assert_eq!(f32::SMALLEST_SUBNORMAL.to_f64(), 2f64.powi(-149));
        assert_eq!(Float::trunc(3.75f32), 3.0f32);
        assert_eq!(Float::trunc(-3.75f32), -3.0f32);
        assert_eq!(Float::trunc(3.75f64), 3.0f64);
    }
}
