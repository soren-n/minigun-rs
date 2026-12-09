//! Generators.
//!
//! A [`Generator<T>`] draws values of type `T` from an [`Rng`], each as a
//! [`Dissection`]: the value together with its shrink tree. It also
//! knows the [`Cardinality`] of its domain, which the budget uses to size
//! a property's attempts. A draw may be discarded (a [`filter`] that
//! rejects it); the sampler then returns `None`, and a composite with a
//! discarded part is discarded whole.
//!
//! [`filter`]: Generator::filter
//!
//! # Maps and sets
//!
//! Maps and sets are drawn as sequences, of entries or of elements, and
//! shrink those sequences, as minigun-py's dicts and sets do: chunks of
//! the sequence are removed first, then its items shrink one at a time
//! (an entry shrinks its key and value round-robin), and each
//! alternative is rebuilt into the collection. Of entries with equal
//! keys the last value wins, and equal elements collapse, so a map or
//! set may hold fewer items than were drawn. Iteration order never
//! decides a draw or a shrink.
//!
//! A `HashMap` or `HashSet` iterates, and prints, in an order that
//! changes from process to process. A law that iterates one can then
//! pass and fail on the same value, and a seed no longer replays it: use
//! the `btree_` forms when the order matters.
//!
//! # Optional feature generators
//!
//! - `feature = "arbitrary"`: `from_arbitrary`, `from_arbitrary_bytes`,
//!   and `ARBITRARY_MAX_BYTES` wrap `arbitrary::Arbitrary` types.
//! - `feature = "jiff"`: `jiff` (`dates`, `datetimes`, `timestamps`) and
//!   [`Generate`] impls for `jiff::civil::Date`, `DateTime`, and `Timestamp`.
//! - `feature = "chrono"`: `chrono` (`dates`, `datetimes`,
//!   `utc_datetimes`) and [`Generate`] impls for `chrono::NaiveDate`,
//!   `NaiveDateTime`, and `DateTime<Utc>`.
//!
//! ```
//! use minigun::generate::{int_range, vecs};
//! use minigun::Rng;
//!
//! let digits = vecs(int_range(0u8, 9));
//! let drawn = digits.sample(&mut Rng::seed(1)).unwrap();
//! assert!(drawn.head.len() <= 100);
//! assert!(drawn.head.iter().all(|&digit| digit <= 9));
//! ```

use std::fmt;
use std::rc::Rc;

use crate::cardinality::Cardinality;
use crate::integer::Integer;
use crate::rng::Rng;
use crate::shrink::{self, Dissection, Product};

#[cfg(feature = "arbitrary")]
mod arbitrary_gen;
#[cfg(feature = "chrono")]
#[cfg_attr(docsrs, doc(cfg(feature = "chrono")))]
#[path = "chrono_gen.rs"]
pub mod chrono;
mod collections;
mod combinators;
mod inferred;
#[cfg(feature = "jiff")]
#[cfg_attr(docsrs, doc(cfg(feature = "jiff")))]
#[path = "jiff_gen.rs"]
pub mod jiff;
mod numbers;
mod strings;

#[cfg(feature = "arbitrary")]
#[cfg_attr(docsrs, doc(cfg(feature = "arbitrary")))]
pub use arbitrary_gen::{
    ARBITRARY_MAX_BYTES, from_arbitrary, from_arbitrary_bytes,
};

pub use collections::{
    arrays, bounded_btree_maps, bounded_btree_sets, bounded_hash_maps,
    bounded_hash_sets, bounded_vec_deques, boxes, btree_maps, btree_sets,
    hash_maps, hash_sets, options, results, vec_deques,
};
pub use combinators::{
    EXAMPLE_DRAWS_PER_VALUE, btree_map_insert, btree_set_insert, choice,
    examples, hash_map_insert, hash_set_insert, interleave, lazy,
    map_btree_map, map_btree_set, map_hash_map, map_hash_set, map_vec, one_of,
    rngs, subset_of, vec_push, weighted_choice,
};
pub use inferred::Generate;
#[doc(hidden)]
pub use inferred::derived;
pub use numbers::{
    float_range, floats, ints, nonzero_int_range, uniform_float_range,
};
pub use strings::{
    DEFAULT_ALPHABET, PRINTABLE, bounded_strings, char_range, chars, strings,
};

/// Internal generator implementation supporting an optional pure head-only
/// fast path (used by `search_with_progress` and `Generator::bind` to skip
/// constructing shrink trees and cloning heads on passing attempts).
pub(crate) trait GenImpl<T> {
    fn sample(&self, rng: &mut Rng) -> Option<Dissection<T>>;

    fn is_pure(&self) -> bool {
        false
    }

    fn sample_head_pure(&self, rng: &mut Rng) -> Option<T> {
        self.sample(rng).map(|dissection| dissection.head)
    }
}

struct FnGen<F>(F);

impl<T, F: Fn(&mut Rng) -> Option<Dissection<T>>> GenImpl<T> for FnGen<F> {
    fn sample(&self, rng: &mut Rng) -> Option<Dissection<T>> {
        (self.0)(rng)
    }
}

struct PureStateGen<State, S, H> {
    state: State,
    pure: bool,
    sample_fn: S,
    head_fn: H,
}

impl<T, State, S, H> GenImpl<T> for PureStateGen<State, S, H>
where
    S: Fn(&State, &mut Rng) -> Option<Dissection<T>>,
    H: Fn(&State, &mut Rng) -> Option<T>,
{
    fn sample(&self, rng: &mut Rng) -> Option<Dissection<T>> {
        (self.sample_fn)(&self.state, rng)
    }

    fn is_pure(&self) -> bool {
        self.pure
    }

    fn sample_head_pure(&self, rng: &mut Rng) -> Option<T> {
        (self.head_fn)(&self.state, rng)
    }
}

/// A generator of values of type `T`, with their shrink trees.
///
/// Generators are cheap to clone (clones share the sampler) and are not
/// `Send`: each thread builds its own.
pub struct Generator<T> {
    imp: Rc<dyn GenImpl<T>>,
    cardinality: Cardinality,
}

impl<T> Clone for Generator<T> {
    fn clone(&self) -> Self {
        Generator {
            imp: Rc::clone(&self.imp),
            cardinality: self.cardinality,
        }
    }
}

impl<T> fmt::Debug for Generator<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Generator")
            .field("cardinality", &self.cardinality)
            .finish_non_exhaustive()
    }
}

impl<T: Clone + 'static> Generator<T> {
    /// A generator from a sampler and the cardinality of its domain (an
    /// upper bound when the exact size is unknown).
    #[must_use]
    pub fn new(
        cardinality: Cardinality,
        sample: impl Fn(&mut Rng) -> Option<Dissection<T>> + 'static,
    ) -> Generator<T> {
        Generator {
            imp: Rc::new(FnGen(sample)),
            cardinality,
        }
    }

    /// A generator with shared state and an optional pure head-only fast path.
    pub(crate) fn with_pure_state<State, S, H>(
        cardinality: Cardinality,
        pure: bool,
        state: State,
        sample_fn: S,
        head_fn: H,
    ) -> Generator<T>
    where
        State: 'static,
        S: Fn(&State, &mut Rng) -> Option<Dissection<T>> + 'static,
        H: Fn(&State, &mut Rng) -> Option<T> + 'static,
    {
        Generator {
            imp: Rc::new(PureStateGen {
                state,
                pure,
                sample_fn,
                head_fn,
            }),
            cardinality,
        }
    }

    /// Whether this generator is a deterministic built-in whose head can be
    /// drawn directly without building a shrink tree, and redrawn identically
    /// from the saved `Rng` state on failure.
    #[inline]
    pub(crate) fn is_pure(&self) -> bool {
        self.imp.is_pure()
    }

    /// Draw only the head value (valid when [`is_pure`](Self::is_pure) is true),
    /// advancing `rng` identically to [`sample`](Self::sample).
    #[inline]
    pub(crate) fn sample_head_pure(&self, rng: &mut Rng) -> Option<T> {
        self.imp.sample_head_pure(rng)
    }

    /// Draw a value with its shrink tree, or `None` when the draw is
    /// discarded.
    #[inline]
    pub fn sample(&self, rng: &mut Rng) -> Option<Dissection<T>> {
        self.imp.sample(rng)
    }

    /// The cardinality of the generator's domain.
    #[must_use]
    pub fn cardinality(&self) -> Cardinality {
        self.cardinality
    }

    /// The generator of `func` applied to drawn values. Shrinks are those
    /// of the drawn value, mapped. The cardinality is this generator's,
    /// an upper bound when `func` is not injective.
    #[must_use]
    pub fn map<R: Clone + 'static>(
        &self,
        func: impl Fn(T) -> R + 'static,
    ) -> Generator<R> {
        let source = self.clone();
        let func: Rc<dyn Fn(T) -> R> = Rc::new(func);
        Generator::new(self.cardinality, move |rng| {
            Some(shrink::map_rc(source.sample(rng)?, &func))
        })
    }

    /// This generator restricted to values that satisfy `predicate`.
    ///
    /// Draws failing the predicate are discarded; shrunk alternatives
    /// failing it are pruned. The cardinality is this generator's, an
    /// upper bound.
    ///
    /// A discard propagates: a vector, tuple or mapped value with a
    /// discarded part is discarded whole, so a predicate that rejects one
    /// element in fifty discards a vector of twenty elements a third of
    /// the time. Prefer a generator of exactly the wanted values for
    /// elements.
    #[must_use]
    pub fn filter(
        &self,
        predicate: impl Fn(&T) -> bool + 'static,
    ) -> Generator<T> {
        let source = self.clone();
        let predicate: Rc<dyn Fn(&T) -> bool> = Rc::new(predicate);
        Generator::new(self.cardinality, move |rng| {
            shrink::filter_rc(source.sample(rng)?, &predicate)
        })
    }

    /// Choose a generator from a drawn value, then draw from it.
    ///
    /// The drawn value does not shrink; the result shrinks as the chosen
    /// generator's draws do. The domain depends on the chosen generators,
    /// so the cardinality is [`INFINITE`](Cardinality::INFINITE); use
    /// [`with_cardinality`](Generator::with_cardinality) when it is known.
    #[must_use]
    pub fn bind<R: Clone + 'static>(
        &self,
        func: impl Fn(T) -> Generator<R> + 'static,
    ) -> Generator<R> {
        let source = self.clone();
        Generator::new(Cardinality::INFINITE, move |rng| {
            let head = if source.is_pure() {
                source.sample_head_pure(rng)?
            } else {
                source.sample(rng)?.head
            };
            let chosen = func(head);
            chosen.sample(rng)
        })
    }

    /// The same generator with a known cardinality, for one built with
    /// [`bind`](Generator::bind) whose domain the author can size.
    #[must_use]
    pub fn with_cardinality(&self, cardinality: Cardinality) -> Generator<T> {
        Generator {
            imp: Rc::clone(&self.imp),
            cardinality,
        }
    }
}

/// A generator of one value, which does not shrink.
#[must_use]
pub fn constant<T: Clone + 'static>(value: T) -> Generator<T> {
    Generator::new(Cardinality::ONE, move |_| {
        Some(shrink::singleton(value.clone()))
    })
}

/// A generator of booleans, each equally likely; `true` shrinks to
/// `false`.
#[must_use]
pub fn bools() -> Generator<bool> {
    Generator::with_pure_state(
        Cardinality::finite(2),
        true,
        (),
        |(), rng| Some(shrink::boolean(rng.draw_bool())),
        |(), rng| Some(rng.draw_bool()),
    )
}

/// A generator of integers `n` with `lower_bound <= n <= upper_bound`,
/// every value equally likely, for any integer type.
///
/// Values shrink toward zero, or toward the bound nearest zero when zero
/// is outside the range.
///
/// # Panics
///
/// When `lower_bound > upper_bound`.
#[must_use]
pub fn int_range<T: Integer>(lower_bound: T, upper_bound: T) -> Generator<T> {
    assert!(
        lower_bound <= upper_bound,
        "int_range requires lower_bound <= upper_bound, got \
         {lower_bound:?} > {upper_bound:?}"
    );
    let target = lower_bound.max(T::ZERO.min(upper_bound));
    let lower_off = lower_bound.to_offset();
    let span = upper_bound.to_offset() - lower_off;
    let cardinality = count(span.checked_add(1));
    if const { std::mem::size_of::<T>() <= 8 } {
        let lower_u64 = lower_bound.to_u64_offset();
        let span_u64 = upper_bound.to_u64_offset() - lower_u64;
        let target_u64 = target.to_u64_offset();
        return Generator::with_pure_state(
            cardinality,
            true,
            (lower_u64, span_u64, target_u64),
            |&(lower, span, target), rng| {
                let value = lower + rng.lemire(span);
                Some(shrink::integer_from_u64_offset(target, value))
            },
            |&(lower, span, _), rng| {
                Some(T::from_u64_offset(lower + rng.lemire(span)))
            },
        );
    }
    let target_off = target.to_offset();
    Generator::with_pure_state(
        cardinality,
        true,
        (lower_off, span, target_off),
        |&(lower, span, target), rng| {
            let value = lower + rng.draw_offset(span);
            Some(shrink::integer_from_u128_offset(target, value))
        },
        |&(lower, span, _), rng| {
            Some(T::from_offset(lower + rng.draw_offset(span)))
        },
    )
}

/// The cardinality of a count, `None` standing for 2^128.
#[allow(clippy::cast_precision_loss)]
fn count(count: Option<u128>) -> Cardinality {
    // Rounded to the nearest f64, ties to even, as Python's float(int).
    Cardinality::new(count.map_or(2f64.powi(128), |count| count as f64))
}

/// The upper length bound of [`vecs`].
const COLLECTION_BOUND: usize = 100;

/// Probability tiers of small naturals: a cumulative chance threshold
/// and the magnitude bound drawn below it.
const SMALL_TIERS: [(f64, usize); 2] = [(0.75, 10), (1.0, 100)];

/// A natural number up to 100, biased small: up to 10 with probability
/// 0.75, up to 100 otherwise. minigun-py's `small_nats` draw.
fn draw_small_nat(rng: &mut Rng) -> usize {
    let roll = rng.probability();
    let magnitude = SMALL_TIERS
        .iter()
        .find(|&&(threshold, _)| roll < threshold)
        .map_or(SMALL_TIERS[SMALL_TIERS.len() - 1].1, |&(_, bound)| bound);
    rng.draw_int(0, magnitude)
}

/// A vector of `lower_bound..=upper_bound` elements drawn from
/// `generator`, shrinking by removals down to `lower_bound` elements and
/// then element by element; `None` when an element is discarded.
fn draw_vec<T: Clone + 'static>(
    rng: &mut Rng,
    lower_bound: usize,
    upper_bound: usize,
    generator: &Generator<T>,
) -> Option<Dissection<Vec<T>>> {
    let length = rng.draw_int(lower_bound, upper_bound);
    let mut elements = Vec::with_capacity(length);
    for _ in 0..length {
        elements.push(generator.sample(rng)?);
    }
    Some(shrink::sequence(elements, lower_bound))
}

/// A vector of `lower_bound..=upper_bound` heads drawn directly from a pure
/// `generator` without building dissections.
fn draw_vec_head<T: Clone + 'static>(
    rng: &mut Rng,
    lower_bound: usize,
    upper_bound: usize,
    generator: &Generator<T>,
) -> Option<Vec<T>> {
    let length = rng.draw_int(lower_bound, upper_bound);
    let mut elements = Vec::with_capacity(length);
    for _ in 0..length {
        elements.push(generator.sample_head_pure(rng)?);
    }
    Some(elements)
}

/// A generator of vectors of up to 100 elements, biased short: the
/// length is drawn up to a bound that is itself drawn, at most 10 with
/// probability 0.75 and at most 100 otherwise.
///
/// Vectors shrink by removing chunks of elements, largest first, then by
/// shrinking the elements one at a time.
#[must_use]
pub fn vecs<T: Clone + 'static>(generator: Generator<T>) -> Generator<Vec<T>> {
    let cardinality =
        sized_cardinality(0, COLLECTION_BOUND, generator.cardinality);
    let pure = generator.is_pure();
    Generator::with_pure_state(
        cardinality,
        pure,
        generator,
        |generator, rng| {
            let bound = draw_small_nat(rng);
            draw_vec(rng, 0, bound, generator)
        },
        |generator, rng| {
            let bound = draw_small_nat(rng);
            draw_vec_head(rng, 0, bound, generator)
        },
    )
}

/// A generator of vectors with a length `l` where
/// `lower_bound <= l <= upper_bound`, every length equally likely.
///
/// Vectors shrink by removing chunks of elements, largest first, while
/// the length stays at or above `lower_bound`, then by shrinking the
/// elements one at a time.
///
/// # Panics
///
/// When `lower_bound > upper_bound`.
#[must_use]
pub fn bounded_vecs<T: Clone + 'static>(
    lower_bound: usize,
    upper_bound: usize,
    generator: Generator<T>,
) -> Generator<Vec<T>> {
    assert!(
        lower_bound <= upper_bound,
        "bounded_vecs requires lower_bound <= upper_bound, got \
         {lower_bound} > {upper_bound}"
    );
    let cardinality =
        sized_cardinality(lower_bound, upper_bound, generator.cardinality);
    let pure = generator.is_pure();
    Generator::with_pure_state(
        cardinality,
        pure,
        (lower_bound, upper_bound, generator),
        |(lo, hi, generator), rng| draw_vec(rng, *lo, *hi, generator),
        |(lo, hi, generator), rng| draw_vec_head(rng, *lo, *hi, generator),
    )
}

/// Bits beyond which a term of a sized cardinality cannot be an `f64`.
const FLOAT_BITS_MARGIN: f64 = 1100.0;

/// The cardinality of a sized collection: the sum of `|item|^size` over
/// `lower_bound <= size <= upper_bound`, with minigun-py's branches.
///
/// The item size is truncated to a whole number. The sum is a geometric
/// series. When it fits in `u128` it is computed exactly and rounded once,
/// giving minigun-py's value bit for bit. Otherwise (sums of 2^64 and
/// more, far above any size the budget distinguishes) it is computed in
/// `f64` from the largest term, `r^upper * (1 - r^-n) / (1 - 1/r)`, which
/// agrees with minigun-py's exact result to within a few ulp and is
/// unbounded when the sum exceeds the `f64` range.
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    // The ratio is a whole number, compared exactly.
    clippy::float_cmp
)]
fn sized_cardinality(
    lower_bound: usize,
    upper_bound: usize,
    item: Cardinality,
) -> Cardinality {
    if !item.is_finite() {
        return if upper_bound == 0 {
            Cardinality::ONE
        } else {
            Cardinality::INFINITE
        };
    }
    let ratio = item.size().trunc();
    if ratio == 0.0 {
        return if lower_bound == 0 {
            Cardinality::ONE
        } else {
            Cardinality::ZERO
        };
    }
    let lengths = upper_bound - lower_bound;
    if ratio == 1.0 {
        return count((lengths as u128).checked_add(1));
    }
    if upper_bound as f64 * ratio.log2() > FLOAT_BITS_MARGIN {
        return Cardinality::INFINITE;
    }
    // Below the margin, upper_bound < 1101, so the exponents fit in u32
    // and i32.
    if ratio < 2f64.powi(64) {
        let r = ratio as u128;
        let exact = (|| {
            let high = r.checked_pow(u32::try_from(upper_bound + 1).ok()?)?;
            let low = r.checked_pow(u32::try_from(lower_bound).ok()?)?;
            Some((high - low) / (r - 1))
        })();
        if let Some(total) = exact {
            return count(Some(total));
        }
    }
    let exponent = |n: usize| i32::try_from(n).expect("below the margin");
    let total = ratio.powi(exponent(upper_bound))
        * (1.0 - ratio.powi(-exponent(lengths + 1)))
        / (1.0 - 1.0 / ratio);
    if total.is_finite() {
        Cardinality::new(total)
    } else {
        Cardinality::INFINITE
    }
}

mod sealed {
    pub trait Sealed {}
}

/// Tuples of generators, which [`tuples`] combines.
///
/// Sealed and implemented for tuples of one to twelve generators.
pub trait Tuple: sealed::Sealed {
    /// The tuple of the generators' values.
    type Output;

    /// The generator of tuples; see [`tuples`].
    fn tuples(self) -> Generator<Self::Output>;
}

/// A generator of tuples, one element from each generator of a tuple of
/// generators.
///
/// Elements are drawn in order, and the tuple is discarded when any
/// element is. Tuples shrink one element at a time in order, each
/// through all of its alternatives before the next (see
/// [`shrink::tuple()`]). The cardinality is the product of the elements'.
///
/// ```
/// use minigun::generate::{bools, int_range, tuples};
///
/// let pairs = tuples((bools(), int_range(0u8, 9)));
/// assert_eq!(pairs.cardinality().size(), 20.0);
/// ```
#[must_use]
pub fn tuples<P: Tuple>(generators: P) -> Generator<P::Output> {
    generators.tuples()
}

macro_rules! tuple_impls {
    ($( ($($T:ident $index:tt),+) )+) => {$(
        impl<$($T: Clone + 'static),+> sealed::Sealed for ($(Generator<$T>,)+) {}

        impl<$($T: Clone + 'static),+> Tuple for ($(Generator<$T>,)+) {
            type Output = ($($T,)+);

            fn tuples(self) -> Generator<Self::Output> {
                let cardinality =
                    Cardinality::ONE $(* self.$index.cardinality)+;
                let pure = $(self.$index.is_pure())&&+;
                Generator::with_pure_state(
                    cardinality,
                    pure,
                    self,
                    |gens, rng| {
                        let dissections = ($(gens.$index.sample(rng)?,)+);
                        Some(dissections.tuple())
                    },
                    |gens, rng| Some(($(gens.$index.sample_head_pure(rng)?,)+)),
                )
            }
        }
    )+};
}

tuple_impls! {
    (A 0)
    (A 0, B 1)
    (A 0, B 1, C 2)
    (A 0, B 1, C 2, D 3)
    (A 0, B 1, C 2, D 3, E 4)
    (A 0, B 1, C 2, D 3, E 4, F 5)
    (A 0, B 1, C 2, D 3, E 4, F 5, G 6)
    (A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7)
    (A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8)
    (A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9)
    (A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9, K 10)
    (A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9, K 10, L 11)
}

#[cfg(test)]
mod tests {
    use super::{
        Generator, bools, bounded_vecs, constant, int_range, sized_cardinality,
        tuples, vecs,
    };
    use crate::cardinality::Cardinality;
    use crate::rng::Rng;
    use crate::testing::{first_failing, heads};
    use std::cell::Cell;
    use std::rc::Rc;

    /// Draw until a value is not discarded.
    fn draw<T: Clone + 'static>(
        generator: &Generator<T>,
        rng: &mut Rng,
    ) -> crate::Dissection<T> {
        loop {
            if let Some(drawn) = generator.sample(rng) {
                return drawn;
            }
        }
    }

    #[test]
    fn int_range_stays_in_range_and_shrinks_toward_zero_or_the_nearest_bound() {
        let mut rng = Rng::seed(1);
        for (low, high, target) in [(5, 9, 5), (-9, -5, -5), (-3, 4, 0)] {
            let generator = int_range(low, high);
            for _ in 0..100 {
                let drawn = draw(&generator, &mut rng);
                assert!((low..=high).contains(&drawn.head));
                let (minimum, _) = first_failing(drawn, |_| true);
                assert_eq!(minimum, target);
            }
        }
    }

    #[test]
    fn cardinalities_count_the_domain() {
        assert_eq!(int_range(-3, 4).cardinality(), Cardinality::finite(8));
        assert_eq!(
            int_range(i128::MIN, i128::MAX).cardinality().size(),
            2f64.powi(128)
        );
        assert_eq!(bools().cardinality(), Cardinality::finite(2));
        assert_eq!(constant(7).cardinality(), Cardinality::ONE);
        assert_eq!(
            tuples((bools(), int_range(0u8, 9), constant(()))).cardinality(),
            Cardinality::finite(20)
        );
        assert_eq!(
            bounded_vecs(0, 3, bools()).cardinality(),
            Cardinality::finite(15)
        );
        assert_eq!(vecs(bools()).cardinality().to_string(), "2.5e+30");
        assert_eq!(
            bools().filter(|&b| b).cardinality(),
            Cardinality::finite(2)
        );
        assert_eq!(
            bools().bind(|_| bools()).cardinality(),
            Cardinality::INFINITE
        );
    }

    /// Values computed by minigun-py's `_sized_cardinality`.
    #[test]
    fn sized_cardinality_agrees_with_minigun_py() {
        let cases = [
            (0, 100, 2.0, "2.5e+30"),
            (0, 100, 10.0, "1.1e+100"),
            (0, 100, 20_001.0, "inf"),
            (0, 100, 1e300, "inf"),
            (3, 5, 2.5, "56"),
            (0, 0, f64::INFINITY, "1"),
            (0, 4, f64::INFINITY, "inf"),
            (0, 7, 0.0, "1"),
            (1, 7, 0.0, "0"),
            (2, 9, 1.0, "8"),
            (0, 100, 1000.0, "1.0e+300"),
            (0, 102, 1000.0, "1.0e+306"),
            (0, 103, 1000.0, "inf"),
            (0, 100, 3.0, "7.7e+47"),
            (10, 90, 7.0, "1.3e+76"),
            (5, 60, 123_456.0, "3.1e+305"),
            (0, 40, 9.0, "1.7e+38"),
            (0, 1100, 2.0, "inf"),
            (0, 3, 2.0, "15"),
            (0, 50, 1e6, "1.0e+300"),
        ];
        for (low, high, item, expected) in cases {
            let size = sized_cardinality(low, high, Cardinality::new(item));
            assert_eq!(size.to_string(), expected, "{low} {high} {item}");
        }
    }

    #[test]
    fn vecs_are_short_and_shrink_to_the_shortest_list_of_zeros() {
        let mut rng = Rng::seed(2);
        let generator = vecs(int_range(-50, 50));
        let mut longest = 0;
        for length in 1..=4 {
            for _ in 0..50 {
                let drawn = draw(&generator, &mut rng);
                longest = longest.max(drawn.head.len());
                if drawn.head.len() < length {
                    continue;
                }
                let (minimum, _) =
                    first_failing(drawn, move |xs| xs.len() >= length);
                assert_eq!(minimum, vec![0; length]);
            }
        }
        assert!(longest <= 100);
    }

    #[test]
    fn bounded_vecs_keep_their_minimum_length() {
        let mut rng = Rng::seed(3);
        let generator = bounded_vecs(2, 5, bools());
        for _ in 0..100 {
            let drawn = draw(&generator, &mut rng);
            assert!((2..=5).contains(&drawn.head.len()));
            let (minimum, _) = first_failing(drawn, |_| true);
            assert_eq!(minimum, [false, false]);
        }
    }

    #[test]
    fn tuples_shrink_one_element_at_a_time_in_order() {
        let mut rng = Rng::seed(4);
        let generator = tuples((int_range(0, 4), int_range(0, 2)));
        let drawn = loop {
            let drawn = draw(&generator, &mut rng);
            if drawn.head == (4, 2) {
                break drawn;
            }
        };
        // minigun-py's order for (4, 2).
        assert_eq!(heads(&drawn), [(0, 2), (2, 2), (3, 2), (4, 0), (4, 1)]);
    }

    #[test]
    fn filter_discards_draws_and_prunes_shrinks() {
        let mut rng = Rng::seed(5);
        let evens = int_range(0, 100).filter(|x| x % 2 == 0);
        let mut discards = 0;
        for _ in 0..200 {
            match evens.sample(&mut rng) {
                None => discards += 1,
                Some(drawn) => {
                    assert_eq!(drawn.head % 2, 0);
                    assert!(heads(&drawn).iter().all(|x| x % 2 == 0));
                }
            }
        }
        assert!(discards > 0 && discards < 200);
        let never = vecs(int_range(0, 9).filter(|_| false));
        let drawn = (0..20).filter_map(|_| never.sample(&mut rng));
        assert!(drawn.into_iter().all(|xs| xs.head.is_empty()));
    }

    /// A generator of zeros that counts its draws and discards the one
    /// numbered `discarding` (from one).
    fn counting(draws: &Rc<Cell<usize>>, discarding: usize) -> Generator<u8> {
        let draws = Rc::clone(draws);
        Generator::new(Cardinality::ONE, move |_| {
            draws.set(draws.get() + 1);
            (draws.get() != discarding).then(|| crate::shrink::singleton(0))
        })
    }

    /// Drawing stops at the first discarded part, as in minigun-py; the
    /// source's state after a discard, and so every later draw, depends
    /// on it.
    #[test]
    fn a_discard_stops_drawing() {
        let mut rng = Rng::seed(7);
        let draws = Rc::new(Cell::new(0));
        let five = bounded_vecs(5, 5, counting(&draws, 2));
        assert!(five.sample(&mut rng).is_none());
        assert_eq!(draws.get(), 2);
        let first = Rc::new(Cell::new(0));
        let second = Rc::new(Cell::new(0));
        let pair = tuples((counting(&first, 1), counting(&second, 0)));
        assert!(pair.sample(&mut rng).is_none());
        assert_eq!((first.get(), second.get()), (1, 0));
    }

    #[test]
    fn map_and_bind_compose() {
        let mut rng = Rng::seed(6);
        let doubled = int_range(0, 10).map(|x| x * 2);
        let drawn = draw(&doubled, &mut rng);
        assert_eq!(drawn.head % 2, 0);
        assert!(heads(&drawn).iter().all(|x| x % 2 == 0));
        let sized = int_range(1usize, 5)
            .bind(|length| bounded_vecs(length, length, constant('x')));
        for _ in 0..20 {
            let drawn = draw(&sized, &mut rng);
            assert!((1..=5).contains(&drawn.head.len()));
        }
        assert_eq!(
            sized.with_cardinality(Cardinality::finite(5)).cardinality(),
            Cardinality::finite(5)
        );
    }

    #[test]
    #[should_panic(expected = "int_range requires lower_bound <= upper_bound")]
    fn int_range_rejects_an_empty_range() {
        let _ = int_range(1, 0);
    }

    #[test]
    #[should_panic(
        expected = "bounded_vecs requires lower_bound <= upper_bound"
    )]
    fn bounded_vecs_rejects_an_empty_range() {
        let _ = bounded_vecs(3, 2, bools());
    }

    /// Generated values follow pinned draws: a change here changes every
    /// property's arguments, and makes regressions files stale.
    #[test]
    fn generated_values_are_pinned() {
        let mut rng = Rng::seed(42);
        let generator =
            tuples((bools(), int_range(-5i32, 5), vecs(int_range(0u8, 9))));
        let drawn: Vec<String> = (0..3)
            .map(|_| format!("{:?}", draw(&generator, &mut rng).head))
            .collect();
        // Cross-checked against an independent implementation of the
        // draws when pinned.
        assert_eq!(
            drawn,
            [
                "(false, -1, [7, 7, 8, 7, 5, 6, 2, 8, 3, 7])",
                "(true, 1, [0, 1, 4, 6, 3, 4, 3, 7, 6, 2, 4, 6, 8, 9, 8, 7, 7, \
                 0, 4, 9, 5, 7, 8, 8, 8, 1, 5, 5, 8, 8, 5, 3, 1, 6, 0, 3, 5, \
                 7, 5, 6, 9, 9, 2, 7, 0, 1, 1, 5, 4, 1])",
                "(true, 0, [3, 2, 0, 0])",
            ]
        );
    }

    mod precompute_equivalence {
        use super::super::*;
        use crate::check_with_seed;
        use crate::specify::{conj, prop};

        fn same_dissection<T: 'static>(
            a: &Dissection<T>,
            b: &Dissection<T>,
            depth: usize,
            eq: &impl Fn(&T, &T) -> bool,
        ) -> bool {
            if !eq(&a.head, &b.head) {
                return false;
            }
            if depth == 0 {
                return true;
            }
            let ac: Vec<_> = a.shrinks.iter().take(16).collect();
            let bc: Vec<_> = b.shrinks.iter().take(16).collect();
            ac.len() == bc.len()
                && ac
                    .iter()
                    .zip(&bc)
                    .all(|(x, y)| same_dissection(x, y, depth - 1, eq))
        }

        fn ref_int_range<T: Integer>(lo: T, hi: T) -> Generator<T> {
            let target = lo.max(T::ZERO.min(hi));
            Generator::new(Cardinality::INFINITE, move |rng| {
                Some(shrink::integer(target, rng.draw_int(lo, hi)))
            })
        }

        fn ref_nonzero_int_range<T: Integer>(lo: T, hi: T) -> Generator<T> {
            let holds_zero = lo <= T::ZERO && T::ZERO <= hi;
            let skipped = u128::from(holds_zero);
            let one = T::from_offset(T::ZERO.to_offset() + 1);
            let pos_target = lo.max(one);
            let neg_target = (lo < T::ZERO)
                .then(|| hi.min(T::from_offset(T::ZERO.to_offset() - 1)));
            let drawn_upper = T::from_offset(hi.to_offset() - skipped);
            Generator::new(Cardinality::INFINITE, move |rng| {
                let mut value = rng.draw_int(lo, drawn_upper);
                if holds_zero && value >= T::ZERO {
                    value = T::from_offset(value.to_offset() + 1);
                }
                let target = match neg_target {
                    Some(t) if value < T::ZERO => t,
                    _ => pos_target,
                };
                Some(shrink::integer(target, value))
            })
        }

        fn compare_gen<T: Clone + 'static>(
            got: &Generator<T>,
            expected: &Generator<T>,
            seed: u64,
            draws: usize,
            depth: usize,
            eq: &impl Fn(&T, &T) -> bool,
        ) -> bool {
            let mut r1 = Rng::seed(seed);
            let mut r2 = Rng::seed(seed);
            for _ in 0..draws {
                let d1 = got.sample(&mut r1);
                let d2 = expected.sample(&mut r2);
                match (d1, d2) {
                    (Some(a), Some(b)) => {
                        if !same_dissection(&a, &b, depth, eq) {
                            return false;
                        }
                    }
                    (None, None) => {}
                    _ => return false,
                }
            }
            r1.state() == r2.state()
        }

        #[test]
        fn int_range_and_nonzero_match_reference_including_high_u128() {
            // High u128 offset with small span (must NOT truncate to 64-bit)
            // and full u128::MIN..=u128::MAX.
            let high_lo = 1u128 << 100;
            let high_hi = high_lo + 10;
            assert!(compare_gen(
                &int_range(high_lo, high_hi),
                &ref_int_range(high_lo, high_hi),
                1,
                32,
                3,
                &|a, b| a == b,
            ));
            assert!(compare_gen(
                &int_range(u128::MIN, u128::MAX),
                &ref_int_range(u128::MIN, u128::MAX),
                2,
                32,
                2,
                &|a, b| a == b,
            ));
            assert!(compare_gen(
                &nonzero_int_range(high_lo, high_hi),
                &ref_nonzero_int_range(high_lo, high_hi),
                3,
                32,
                3,
                &|a, b| a == b,
            ));
            assert!(compare_gen(
                &nonzero_int_range(i128::MIN, i128::MAX),
                &ref_nonzero_int_range(i128::MIN, i128::MAX),
                4,
                32,
                2,
                &|a, b| a == b,
            ));

            let spec = conj([
                prop(
                    "i64 int_range matches reference",
                    tuples((ints::<u64>(), ints::<i64>(), ints::<i64>())),
                    |(s, a, b)| {
                        let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
                        compare_gen(
                            &int_range(lo, hi),
                            &ref_int_range(lo, hi),
                            s,
                            12,
                            2,
                            &|x, y| x == y,
                        )
                    },
                )
                .attempts(60)
                .into(),
                prop(
                    "i64 nonzero_int_range matches reference",
                    tuples((ints::<u64>(), ints::<i64>(), ints::<i64>())),
                    |(s, a, b)| {
                        let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
                        if lo == 0 && hi == 0 {
                            return true;
                        }
                        compare_gen(
                            &nonzero_int_range(lo, hi),
                            &ref_nonzero_int_range(lo, hi),
                            s,
                            12,
                            2,
                            &|x, y| x == y,
                        )
                    },
                )
                .attempts(60)
                .into(),
            ]);
            check_with_seed(spec, 0x4444_0001);
        }

        #[test]
        fn weighted_choice_float_range_strings_and_chars_match_reference() {
            // weighted_choice vs Rng::weighted_choice
            let weights = [1u64, 0, 5, 3, 2];
            let items: Vec<Generator<i32>> = (0..5).map(constant).collect();
            let got_wc = weighted_choice(
                weights.iter().copied().zip(items.clone()).collect(),
            );
            let ref_wc = Generator::new(Cardinality::INFINITE, move |rng| {
                rng.weighted_choice(&weights, &items).sample(rng)
            });
            assert!(compare_gen(&got_wc, &ref_wc, 7, 100, 2, &|a, b| a == b));

            // float_range with 1-sign (0.0..=1.0, -1.0..=0.0) and 2-sign (-10.0..=10.0)
            // compared bit-for-bit against the reference Vec-based draw_tiny.
            let ref_fr = |lo: f64, hi: f64| {
                let nearest = if hi < 0.0 { hi } else { 0.0 };
                let target = if nearest > lo { nearest } else { lo };
                let holds_zero = lo <= 0.0 && 0.0 <= hi;
                Generator::new(Cardinality::INFINITE, move |rng| {
                    let roll = rng.probability();
                    if roll < 0.05 {
                        return Some(shrink::floating(target, lo));
                    }
                    if roll < 0.10 {
                        return Some(shrink::floating(target, hi));
                    }
                    if holds_zero && roll < 0.20 {
                        let mut signs = Vec::with_capacity(2);
                        if lo < 0.0 {
                            signs.push(-1.0);
                        }
                        if hi > 0.0 {
                            signs.push(1.0);
                        }
                        let sign = *rng.choice(&signs);
                        let tiny =
                            match rng.draw_int(0u8, 2) {
                                0 => sign * 0.0,
                                1 => {
                                    sign * f64::from_bits(1)
                                        .min(if sign > 0.0 { hi } else { -lo })
                                }
                                _ => {
                                    let mag = crate::float::exp2(
                                        rng.draw_float(-1074.0, -20.0),
                                    );
                                    sign * mag.min(if sign > 0.0 {
                                        hi
                                    } else {
                                        -lo
                                    })
                                }
                            };
                        return Some(shrink::floating(target, tiny));
                    }
                    Some(shrink::floating(target, rng.draw_float(lo, hi)))
                })
            };
            for (lo, hi) in [(0.0, 1.0), (-1.0, 0.0), (-100.0, 100.0)] {
                assert!(compare_gen(
                    &float_range(lo, hi),
                    &ref_fr(lo, hi),
                    19,
                    80,
                    2,
                    &|a, b| a.to_bits() == b.to_bits(),
                ));
            }
        }

        #[test]
        fn strings_and_chars_match_reference() {
            // strings / bounded_strings including >128 length and multi-byte alphabet.
            let ref_bstr = |lo: usize, hi: usize, alpha: &str| {
                let chars: Rc<[char]> = alpha.chars().collect();
                Generator::new(Cardinality::INFINITE, move |rng| {
                    let len = rng.draw_int(lo, hi);
                    let mut s = String::with_capacity(len);
                    for _ in 0..len {
                        s.push(*rng.choice(&chars));
                    }
                    Some(shrink::string(s, lo))
                })
            };
            for (lo, hi, alpha) in [
                (0, 25, PRINTABLE),
                (0, 40, DEFAULT_ALPHABET),
                (130, 150, DEFAULT_ALPHABET),
                (130, 150, PRINTABLE),
            ] {
                assert!(compare_gen(
                    &bounded_strings(lo, hi, alpha),
                    &ref_bstr(lo, hi, alpha),
                    11,
                    20,
                    2,
                    &|a, b| a == b,
                ));
            }

            // chars with duplicate characters and char_range across surrogates.
            let ref_chars = |alpha: &str| {
                let chars: Rc<[char]> = alpha.chars().collect();
                let first: Rc<[usize]> = chars
                    .iter()
                    .map(|c| chars.iter().position(|d| d == c).unwrap())
                    .collect();
                Generator::new(Cardinality::INFINITE, move |rng| {
                    let index = first[rng.draw_int(0, chars.len() - 1)];
                    let chars = Rc::clone(&chars);
                    Some(shrink::integer(0, index).map(move |i| chars[i]))
                })
            };
            assert!(compare_gen(
                &chars("abacada\u{e9}a"),
                &ref_chars("abacada\u{e9}a"),
                13,
                40,
                3,
                &|a, b| a == b,
            ));

            let ref_char_range = |lo: char, hi: char| {
                let to_idx = |c: char| {
                    let cp = u32::from(c);
                    if cp >= 0xd800 { cp - 0x800 } else { cp }
                };
                let from_idx = |i: u32| {
                    let cp = if i >= 0xd800 { i + 0x800 } else { i };
                    char::from_u32(cp).unwrap()
                };
                let (l, h) = (to_idx(lo), to_idx(hi));
                Generator::new(Cardinality::INFINITE, move |rng| {
                    let idx = rng.draw_int(l, h);
                    Some(shrink::integer(l, idx).map(from_idx))
                })
            };
            for (lo, hi) in
                [('a', 'z'), ('\u{d7f0}', '\u{e010}'), ('\0', char::MAX)]
            {
                assert!(compare_gen(
                    &char_range(lo, hi),
                    &ref_char_range(lo, hi),
                    17,
                    40,
                    3,
                    &|a, b| a == b,
                ));
            }
        }
    }
}
