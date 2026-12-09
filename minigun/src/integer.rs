//! Integer types and their offset space.
//!
//! Every primitive integer type maps into `u128` by an order-preserving
//! bijection onto a contiguous range, its *offset space*. Draws and
//! shrinks work on offsets: the distance between any two values of any
//! width, `MIN` to `MAX` of `i128` included, is then an ordinary `u128`
//! and cannot overflow.

use std::fmt::Debug;

pub(crate) mod sealed {
    pub trait Sealed: Copy {
        /// Order-preserving offset into `u64` for types at most 64 bits wide.
        fn to_u64_offset(self) -> u64;

        /// Inverse of [`to_u64_offset`](Self::to_u64_offset).
        fn from_u64_offset(offset: u64) -> Self;
    }
}

/// A primitive integer type: `u8` to `u128`, `i8` to `i128`, `usize` and
/// `isize`.
///
/// The trait is sealed; it cannot be implemented outside this crate.
pub trait Integer: Copy + Ord + Debug + 'static + sealed::Sealed {
    /// The smallest value of the type.
    const MIN: Self;

    /// The largest value of the type.
    const MAX: Self;

    /// Zero, which every integer type holds.
    const ZERO: Self;

    /// The value's offset: an order-preserving map into `u128`, so that
    /// `a < b` exactly when `a.to_offset() < b.to_offset()`, and the
    /// offsets of consecutive values are consecutive.
    fn to_offset(self) -> u128;

    /// The value whose offset is `offset`.
    ///
    /// `offset` must lie between `MIN.to_offset()` and
    /// `MAX.to_offset()`; outside that range the result is unspecified,
    /// and debug builds panic.
    fn from_offset(offset: u128) -> Self;
}

macro_rules! unsigned {
    ($($t:ty),*) => {$(
        impl sealed::Sealed for $t {
            #[inline]
            #[allow(clippy::cast_lossless, clippy::cast_possible_truncation)]
            fn to_u64_offset(self) -> u64 {
                debug_assert!(std::mem::size_of::<Self>() <= 8);
                self as u64
            }

            #[inline]
            #[allow(clippy::cast_lossless, clippy::cast_possible_truncation)]
            fn from_u64_offset(offset: u64) -> Self {
                debug_assert!(std::mem::size_of::<Self>() <= 8);
                offset as $t
            }
        }

        impl Integer for $t {
            const MIN: Self = <$t>::MIN;
            const MAX: Self = <$t>::MAX;
            const ZERO: Self = 0;

            #[inline]
            #[allow(clippy::cast_lossless)]
            fn to_offset(self) -> u128 {
                // Widening: lossless for every unsigned type.
                self as u128
            }

            #[inline]
            #[allow(clippy::cast_possible_truncation)]
            fn from_offset(offset: u128) -> Self {
                debug_assert!(
                    offset <= Self::MAX.to_offset(),
                    "offset {offset} out of range"
                );
                // Exact for offsets in the documented range.
                offset as $t
            }
        }
    )*};
}

/// The sign bit of `i128`: flipping it maps `i128::MIN..=i128::MAX` onto
/// `0..=u128::MAX` in order.
const SIGN: u128 = 1 << 127;

/// The sign bit of `i64`: flipping it maps `i64::MIN..=i64::MAX` (and any
/// sign-extended narrower signed type) onto `0..=u64::MAX` in order.
const SIGN64: u64 = 1 << 63;

macro_rules! signed {
    ($($t:ty),*) => {$(
        impl sealed::Sealed for $t {
            #[inline]
            #[allow(
                clippy::cast_lossless,
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss
            )]
            fn to_u64_offset(self) -> u64 {
                debug_assert!(std::mem::size_of::<Self>() <= 8);
                (self as i64 as u64) ^ SIGN64
            }

            #[inline]
            #[allow(
                clippy::cast_lossless,
                clippy::cast_possible_truncation,
                clippy::cast_possible_wrap
            )]
            fn from_u64_offset(offset: u64) -> Self {
                debug_assert!(std::mem::size_of::<Self>() <= 8);
                ((offset ^ SIGN64) as i64) as $t
            }
        }

        impl Integer for $t {
            const MIN: Self = <$t>::MIN;
            const MAX: Self = <$t>::MAX;
            const ZERO: Self = 0;

            #[inline]
            #[allow(clippy::cast_lossless, clippy::cast_sign_loss)]
            fn to_offset(self) -> u128 {
                // Sign-extend to i128, then reinterpret with the sign
                // bit flipped, which preserves order.
                (self as i128 as u128) ^ SIGN
            }

            #[inline]
            #[allow(
                clippy::cast_possible_truncation,
                clippy::cast_possible_wrap
            )]
            fn from_offset(offset: u128) -> Self {
                debug_assert!(
                    (Self::MIN.to_offset()..=Self::MAX.to_offset())
                        .contains(&offset),
                    "offset {offset} out of range"
                );
                // Exact for offsets in the documented range.
                ((offset ^ SIGN) as i128) as $t
            }
        }
    )*};
}

unsigned!(u8, u16, u32, u64, u128, usize);
signed!(i8, i16, i32, i64, i128, isize);

#[cfg(test)]
mod tests {
    use super::Integer;

    fn round_trips<T: Integer>(values: &[T]) {
        for &value in values {
            assert_eq!(T::from_offset(value.to_offset()), value);
        }
        for pair in values.windows(2) {
            assert!(pair[0].to_offset() < pair[1].to_offset());
        }
    }

    #[test]
    fn offsets_preserve_order_and_round_trip() {
        round_trips(&[i8::MIN, -1, 0, 1, i8::MAX]);
        round_trips(&[i64::MIN, -1, 0, 1, i64::MAX]);
        round_trips(&[i128::MIN, -1, 0, 1, i128::MAX]);
        round_trips(&[0u8, 1, u8::MAX]);
        round_trips(&[0u128, 1, u128::MAX]);
        round_trips(&[isize::MIN, 0, isize::MAX]);
        round_trips(&[0usize, usize::MAX]);
    }

    #[test]
    fn consecutive_values_have_consecutive_offsets() {
        assert_eq!((-1i8).to_offset() + 1, 0i8.to_offset());
        assert_eq!(i8::MAX.to_offset() - i8::MIN.to_offset(), 255);
        assert_eq!(i128::MAX.to_offset() - i128::MIN.to_offset(), u128::MAX);
        assert_eq!(<i32 as Integer>::ZERO.to_offset(), 1 << 127);
        assert_eq!(<u16 as Integer>::ZERO.to_offset(), 0);
    }
}
