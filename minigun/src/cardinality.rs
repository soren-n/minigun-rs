//! The cardinality of generator domains.
//!
//! A [`Cardinality`] is the effective size of the set of values a
//! generator can produce. The budget uses it to decide how many attempts
//! a property deserves: small domains are exhausted quickly, while
//! unbounded domains get as many attempts as the time budget allows.
//!
//! Sizes are non-negative `f64`, so that an unbounded domain is
//! [`INFINITE`](Cardinality::INFINITE); arithmetic saturates to infinity
//! instead of overflowing.
//!
//! ```
//! use minigun::Cardinality;
//!
//! let bools = Cardinality::finite(2);
//! let bytes = Cardinality::finite(256);
//! assert_eq!(bools * bytes, Cardinality::finite(512));
//! assert_eq!((bools * bytes).to_string(), "512");
//! assert_eq!(bytes.pow(Cardinality::finite(4)).to_string(), "4.3e+09");
//! ```

use std::fmt;
use std::ops::{Add, Mul};

/// The effective size of a generator's domain: a non-negative count of
/// distinct values, or infinity for an unbounded domain.
#[derive(Clone, Copy, Debug)]
pub struct Cardinality(f64);

impl PartialEq for Cardinality {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for Cardinality {}

impl PartialOrd for Cardinality {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Cardinality {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0.total_cmp(&other.0)
    }
}

impl Cardinality {
    /// The empty domain.
    pub const ZERO: Cardinality = Cardinality(0.0);

    /// A domain of one value.
    pub const ONE: Cardinality = Cardinality(1.0);

    /// An unbounded domain.
    pub const INFINITE: Cardinality = Cardinality(f64::INFINITY);

    /// A cardinality of `size` values; `f64::INFINITY` for an unbounded
    /// domain.
    ///
    /// # Panics
    ///
    /// When `size` is negative or NaN.
    #[must_use]
    pub fn new(size: f64) -> Cardinality {
        assert!(
            size >= 0.0,
            "a cardinality must be non-negative, got size = {size}"
        );
        // Normalize -0.0 to +0.0 so total_cmp agrees with IEEE equality.
        Cardinality(if size == 0.0 { 0.0 } else { size })
    }

    /// A finite cardinality of `count` values. Counts above 2^53 are
    /// rounded to the nearest `f64`.
    #[must_use]
    #[allow(clippy::cast_precision_loss)]
    pub fn finite(count: u64) -> Cardinality {
        Cardinality(count as f64)
    }

    /// The number of distinct values; `f64::INFINITY` when unbounded.
    #[must_use]
    pub fn size(self) -> f64 {
        self.0
    }

    /// Whether the domain has finitely many values.
    #[must_use]
    pub fn is_finite(self) -> bool {
        self.0.is_finite()
    }

    /// Exponentiation, `|A| ^ |B|`: the number of functions from a
    /// domain of size `exponent` to this one. Saturates at infinity.
    #[must_use]
    pub fn pow(self, exponent: Cardinality) -> Cardinality {
        Cardinality(self.0.powf(exponent.0))
    }
}

/// Disjoint union: `|A| + |B|`.
impl Add for Cardinality {
    type Output = Cardinality;

    fn add(self, other: Cardinality) -> Cardinality {
        Cardinality(self.0 + other.0)
    }
}

/// Cartesian product: `|A| * |B|`. A product with the empty domain is
/// empty, unbounded factors included.
impl Mul for Cardinality {
    type Output = Cardinality;

    fn mul(self, other: Cardinality) -> Cardinality {
        if self.0 == 0.0 || other.0 == 0.0 {
            return Cardinality::ZERO;
        }
        Cardinality(self.0 * other.0)
    }
}

/// Rendered as minigun-py renders it, since reports carry it as text
/// (the JSON report's `domain_size`): `inf` when unbounded; below a
/// thousand the whole number (`999`); below a million grouped by commas
/// (`12,345`); from a million up in scientific notation with one decimal
/// and a signed exponent of at least two digits (`1.2e+06`).
impl fmt::Display for Cardinality {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let size = self.0;
        if !size.is_finite() {
            return f.write_str("inf");
        }
        if size >= 1e6 {
            let plain = format!("{size:.1e}");
            let (mantissa, exponent) = plain
                .split_once('e')
                .expect("scientific notation has an exponent");
            let exponent: u32 =
                exponent.parse().expect("exponent of >= 1e6 is positive");
            return write!(f, "{mantissa}e+{exponent:02}");
        }
        // Truncated toward zero as Python's int() does; below a million,
        // so the cast is exact.
        let whole = (size as u64).to_string();
        if size < 1000.0 {
            return f.write_str(&whole);
        }
        let (thousands, units) = whole.split_at(whole.len() - 3);
        write!(f, "{thousands},{units}")
    }
}

#[cfg(test)]
mod tests {
    use super::Cardinality;

    #[test]
    fn rendering_matches_minigun_py() {
        let cases = [
            (0.0, "0"),
            (7.5, "7"),
            (999.0, "999"),
            (1000.0, "1,000"),
            (12_345.0, "12,345"),
            (999_999.0, "999,999"),
            (1e6, "1.0e+06"),
            (1_250_000.0, "1.2e+06"),
            (1_350_000.0, "1.4e+06"),
            (4_294_967_296.0, "4.3e+09"),
            (1e300, "1.0e+300"),
            (f64::MAX, "1.8e+308"),
            (f64::INFINITY, "inf"),
        ];
        for (size, expected) in cases {
            assert_eq!(Cardinality::new(size).to_string(), expected);
        }
    }

    #[test]
    fn arithmetic_saturates_and_zero_annihilates() {
        let inf = Cardinality::INFINITE;
        let two = Cardinality::finite(2);
        assert_eq!(Cardinality::ZERO * inf, Cardinality::ZERO);
        assert_eq!(inf * Cardinality::ZERO, Cardinality::ZERO);
        assert_eq!(two + inf, inf);
        assert_eq!(two * Cardinality::ONE, two);
        assert_eq!(two + Cardinality::ZERO, two);
        assert_eq!(two.pow(Cardinality::finite(2000)), inf);
        assert_eq!(two.pow(Cardinality::ZERO), Cardinality::ONE);
        assert_eq!(Cardinality::ZERO.pow(inf), Cardinality::ZERO);
        assert!(!inf.is_finite() && two.is_finite());
        assert_eq!(Cardinality::new(f64::MAX) * two, inf);
    }

    #[test]
    fn total_order_and_zero_normalization() {
        let neg_zero = Cardinality::new(-0.0);
        assert_eq!(neg_zero, Cardinality::ZERO);
        assert_ne!(Cardinality::ZERO, Cardinality::ONE);
        assert_ne!(Cardinality::ONE, Cardinality::INFINITE);
        assert_eq!(neg_zero.cmp(&Cardinality::ZERO), std::cmp::Ordering::Equal);
        let mut items = [
            Cardinality::INFINITE,
            Cardinality::finite(10),
            Cardinality::ZERO,
            Cardinality::ONE,
        ];
        items.sort();
        assert_eq!(
            items,
            [
                Cardinality::ZERO,
                Cardinality::ONE,
                Cardinality::finite(10),
                Cardinality::INFINITE,
            ]
        );
    }

    #[test]
    #[should_panic(expected = "a cardinality must be non-negative")]
    fn a_negative_size_is_rejected() {
        let _ = Cardinality::new(-1.0);
    }

    #[test]
    #[should_panic(expected = "a cardinality must be non-negative")]
    fn nan_is_rejected() {
        let _ = Cardinality::new(f64::NAN);
    }
}
