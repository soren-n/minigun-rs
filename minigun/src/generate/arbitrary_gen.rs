//! Interop with the [`arbitrary`] crate (`feature = "arbitrary"`).
//!
//! Turns any owned type implementing [`arbitrary::Arbitrary`] into a minigun
//! [`Generator`] backed by a shrinking byte buffer, so counterexamples shrink
//! by removing chunks and reducing bytes toward zero while staying
//! reproducible from minigun's [`Rng`](crate::Rng).

use arbitrary::{Arbitrary, Unstructured};

use crate::generate::{Generator, bounded_vecs, ints};

/// Default upper bound on the byte buffer drawn for [`from_arbitrary`]
/// (requires `feature = "arbitrary"`).
pub const ARBITRARY_MAX_BYTES: usize = 1024;

/// A generator for any type implementing [`arbitrary::Arbitrary`], drawing up
/// to [`ARBITRARY_MAX_BYTES`] bytes of entropy per attempt (requires
/// `feature = "arbitrary"`).
///
/// Counterexamples shrink by trimming the underlying byte buffer (chunk
/// removal, then byte values toward `0`) and re-running
/// [`Arbitrary::arbitrary`]; candidates that fail to deserialize are
/// discarded.
#[must_use]
pub fn from_arbitrary<T>() -> Generator<T>
where
    T: for<'a> Arbitrary<'a> + Clone + 'static,
{
    from_arbitrary_bytes(0, ARBITRARY_MAX_BYTES)
}

/// [`from_arbitrary`] with an explicit byte-buffer length range
/// `min_bytes..=max_bytes` (requires `feature = "arbitrary"`).
///
/// # Panics
///
/// Panics if `min_bytes > max_bytes`.
#[must_use]
pub fn from_arbitrary_bytes<T>(
    min_bytes: usize,
    max_bytes: usize,
) -> Generator<T>
where
    T: for<'a> Arbitrary<'a> + Clone + 'static,
{
    assert!(
        min_bytes <= max_bytes,
        "from_arbitrary_bytes requires min_bytes ({min_bytes}) <= max_bytes ({max_bytes})"
    );
    bounded_vecs(min_bytes, max_bytes, ints::<u8>())
        .map(|bytes: Vec<u8>| {
            let mut u = Unstructured::new(&bytes);
            T::arbitrary(&mut u).ok()
        })
        .filter(Option::is_some)
        .map(Option::unwrap)
}

#[cfg(test)]
mod tests {
    use super::{from_arbitrary, from_arbitrary_bytes};
    use crate::Rng;
    use crate::specify::{Allowance, evaluate_property, prop};

    #[test]
    fn from_arbitrary_draws_and_shrinks_reproducibly() {
        let generator = from_arbitrary::<(u16, Vec<u8>)>();
        let d1 = generator.sample(&mut Rng::seed(7)).unwrap();
        let d2 = generator.sample(&mut Rng::seed(7)).unwrap();
        assert_eq!(d1.head, d2.head);

        // Failing property over Arbitrary-generated Vec<u8> shrinks to a small
        // counterexample.
        let p = prop(
            "no 42",
            from_arbitrary_bytes::<Vec<u8>>(0, 256),
            |xs: Vec<u8>| !xs.contains(&42),
        );
        let outcome =
            evaluate_property(11, &p, false, &Allowance::new(500), None);
        assert!(!outcome.holds);
        let found = outcome.counter_example.expect("counterexample");
        assert_eq!(found.args, "[42]");
    }

    #[test]
    fn from_arbitrary_discards_when_arbitrary_fails() {
        #[derive(Clone, Debug)]
        struct AlwaysErr;

        impl<'a> arbitrary::Arbitrary<'a> for AlwaysErr {
            fn arbitrary(
                _u: &mut arbitrary::Unstructured<'a>,
            ) -> arbitrary::Result<Self> {
                Err(arbitrary::Error::IncorrectFormat)
            }
        }

        let generator = from_arbitrary_bytes::<AlwaysErr>(0, 8);
        assert!(generator.sample(&mut Rng::seed(1)).is_none());
    }

    #[test]
    fn from_arbitrary_allows_zero_bytes_and_non_debug_types() {
        #[derive(Clone)]
        struct NoDebug(u8);

        impl<'a> arbitrary::Arbitrary<'a> for NoDebug {
            fn arbitrary(
                u: &mut arbitrary::Unstructured<'a>,
            ) -> arbitrary::Result<Self> {
                Ok(NoDebug(u8::arbitrary(u)?))
            }
        }

        assert_eq!(
            from_arbitrary_bytes::<()>(0, 0)
                .sample(&mut Rng::seed(1))
                .unwrap()
                .head,
            ()
        );
        let mapped = from_arbitrary_bytes::<NoDebug>(1, 4).map(|x| x.0);
        let _ = mapped.sample(&mut Rng::seed(2)).unwrap().head;
    }

    #[test]
    #[should_panic(expected = "min_bytes")]
    fn from_arbitrary_bytes_rejects_reversed_bounds() {
        let _ = from_arbitrary_bytes::<u8>(10, 5);
    }
}
