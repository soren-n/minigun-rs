//! Lazy, re-traversable streams.
//!
//! A [`Stream<T>`] holds the means of making an iterator over values of
//! type `T`, never a live iterator. Two properties follow, and shrinking
//! relies on both:
//!
//! - Laziness: nothing is computed until an iterator is made and
//!   advanced, so a stream can describe an unbounded space of values.
//!   Making an iterator runs only the function given to
//!   [`Stream::new`]; the streams in this crate defer all other work to
//!   the first `next`.
//! - Re-traversability: [`iter`](Stream::iter) makes a fresh iterator
//!   over the same values each time, so one stream can be walked from
//!   several places.
//!
//! ```
//! use minigun::stream::Stream;
//!
//! let nats = Stream::unfold(0u32, |n| Some((n, n + 1)));
//! let evens = nats.map(|x| x * 2);
//! assert_eq!(evens.to_vec(5), [0, 2, 4, 6, 8]);
//! assert_eq!(evens.to_vec(3), [0, 2, 4]);
//! ```

use std::fmt;
use std::rc::Rc;

/// Internal iterator factory stored inside a shared [`Stream`].
///
/// Using a trait object with a `self: Rc<Self>` receiver lets combinators hold
/// their state directly in one `Rc` allocation instead of wrapping an inner
/// `Rc` inside a closure `Rc`.
pub(crate) trait Source<T> {
    fn iter(self: Rc<Self>) -> Box<dyn Iterator<Item = T>>;
}

struct FnSource<F>(F);

impl<T: 'static, I: Iterator<Item = T> + 'static, F: Fn() -> I + 'static>
    Source<T> for FnSource<F>
{
    fn iter(self: Rc<Self>) -> Box<dyn Iterator<Item = T>> {
        Box::new((self.0)())
    }
}

struct SingletonSource<T>(T);

impl<T: Clone + 'static> Source<T> for SingletonSource<T> {
    fn iter(self: Rc<Self>) -> Box<dyn Iterator<Item = T>> {
        Box::new(std::iter::once(self.0.clone()))
    }
}

struct ConstantSource<T>(T);

impl<T: Clone + 'static> Source<T> for ConstantSource<T> {
    fn iter(self: Rc<Self>) -> Box<dyn Iterator<Item = T>> {
        Box::new(std::iter::repeat(self.0.clone()))
    }
}

struct VecSource<T>(Vec<T>);

impl<T: Clone + 'static> Source<T> for VecSource<T> {
    fn iter(self: Rc<Self>) -> Box<dyn Iterator<Item = T>> {
        let len = self.0.len();
        Box::new((0..len).map(move |index| self.0[index].clone()))
    }
}

struct UnfoldSource<S, F> {
    init: S,
    step: F,
}

impl<T: 'static, S: Clone + 'static, F: Fn(S) -> Option<(T, S)> + 'static>
    Source<T> for UnfoldSource<S, F>
{
    fn iter(self: Rc<Self>) -> Box<dyn Iterator<Item = T>> {
        let mut state = Some(self.init.clone());
        Box::new(std::iter::from_fn(move || {
            let (value, next) = (self.step)(state.take()?)?;
            state = Some(next);
            Some(value)
        }))
    }
}

struct MapSource<T, F> {
    source: Stream<T>,
    func: F,
}

impl<T: 'static, R: 'static, F: Fn(T) -> R + 'static> Source<R>
    for MapSource<T, F>
{
    fn iter(self: Rc<Self>) -> Box<dyn Iterator<Item = R>> {
        Box::new(self.source.iter().map(move |value| (self.func)(value)))
    }
}

struct FilterSource<T, F> {
    source: Stream<T>,
    predicate: F,
}

impl<T: 'static, F: Fn(&T) -> bool + 'static> Source<T> for FilterSource<T, F> {
    fn iter(self: Rc<Self>) -> Box<dyn Iterator<Item = T>> {
        Box::new(
            self.source
                .iter()
                .filter(move |value| (self.predicate)(value)),
        )
    }
}

struct PrependSource<T> {
    value: T,
    source: Stream<T>,
}

impl<T: Clone + 'static> Source<T> for PrependSource<T> {
    fn iter(self: Rc<Self>) -> Box<dyn Iterator<Item = T>> {
        Box::new(std::iter::once(self.value.clone()).chain(self.source.iter()))
    }
}

struct AppendSource<T> {
    source: Stream<T>,
    value: T,
}

impl<T: Clone + 'static> Source<T> for AppendSource<T> {
    fn iter(self: Rc<Self>) -> Box<dyn Iterator<Item = T>> {
        Box::new(
            self.source
                .iter()
                .chain(std::iter::once(self.value.clone())),
        )
    }
}

struct ConcatSource<T>(Vec<Stream<T>>);

impl<T: 'static> Source<T> for ConcatSource<T> {
    fn iter(self: Rc<Self>) -> Box<dyn Iterator<Item = T>> {
        let len = self.0.len();
        Box::new((0..len).flat_map(move |index| self.0[index].iter()))
    }
}

struct BraidSource<T>(Vec<Stream<T>>);

impl<T: 'static> Source<T> for BraidSource<T> {
    fn iter(self: Rc<Self>) -> Box<dyn Iterator<Item = T>> {
        Box::new(Braid {
            streams: Some(self),
            iterators: Vec::new(),
            index: 0,
        })
    }
}

/// Internal representation of a [`Stream`].
///
/// Primitive shrinkers (integers, floats, booleans, short strings) pack their
/// small state inline with a function pointer to avoid allocating an `Rc`
/// closure on every drawn value.
enum Repr<T> {
    Empty,
    Inline {
        data: [u64; 3],
        make: fn([u64; 3]) -> Box<dyn Iterator<Item = T>>,
    },
    Shared(Rc<dyn Source<T>>),
}

/// A lazy, re-traversable sequence of values of type `T`.
///
/// Cloning a stream is cheap: clones share the function that makes
/// iterators.
pub struct Stream<T> {
    repr: Repr<T>,
}

impl<T> Clone for Stream<T> {
    fn clone(&self) -> Self {
        Stream {
            repr: match &self.repr {
                Repr::Empty => Repr::Empty,
                Repr::Inline { data, make } => Repr::Inline {
                    data: *data,
                    make: *make,
                },
                Repr::Shared(source) => Repr::Shared(Rc::clone(source)),
            },
        }
    }
}

impl<T> fmt::Debug for Stream<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Stream(..)")
    }
}

impl<T: 'static> Stream<T> {
    /// A stream whose iterators `iterate` makes, one per traversal.
    pub fn new<I>(iterate: impl Fn() -> I + 'static) -> Stream<T>
    where
        I: Iterator<Item = T> + 'static,
    {
        Stream {
            repr: Repr::Shared(Rc::new(FnSource(iterate))),
        }
    }

    /// A zero-allocation stream backed by up to 24 bytes of inline state and
    /// a static iterator factory function.
    pub(crate) fn inline(
        data: [u64; 3],
        make: fn([u64; 3]) -> Box<dyn Iterator<Item = T>>,
    ) -> Stream<T> {
        Stream {
            repr: Repr::Inline { data, make },
        }
    }

    /// A stream backed by a single shared [`Source`] allocation.
    pub(crate) fn from_source(source: Rc<dyn Source<T>>) -> Stream<T> {
        Stream {
            repr: Repr::Shared(source),
        }
    }

    /// A stream with no values.
    #[must_use]
    pub fn empty() -> Stream<T> {
        Stream { repr: Repr::Empty }
    }

    /// Whether this stream is known to be empty (constructed via [`Stream::empty`]).
    pub(crate) fn is_known_empty(&self) -> bool {
        matches!(self.repr, Repr::Empty)
    }

    /// A stream of exactly one value.
    pub fn singleton(value: T) -> Stream<T>
    where
        T: Clone,
    {
        Stream::from_source(Rc::new(SingletonSource(value)))
    }

    /// An infinite stream repeating one value.
    pub fn constant(value: T) -> Stream<T>
    where
        T: Clone,
    {
        Stream::from_source(Rc::new(ConstantSource(value)))
    }

    /// A stream over the items of a vector, in order.
    #[must_use]
    pub fn from_vec(items: Vec<T>) -> Stream<T>
    where
        T: Clone,
    {
        if items.is_empty() {
            return Stream::empty();
        }
        Stream::from_source(Rc::new(VecSource(items)))
    }

    /// A stream unfolded from a step function over a state: `step`
    /// returns the next value and state, or `None` to end the stream.
    pub fn unfold<S: Clone + 'static>(
        init: S,
        step: impl Fn(S) -> Option<(T, S)> + 'static,
    ) -> Stream<T> {
        Stream::from_source(Rc::new(UnfoldSource { init, step }))
    }

    /// A fresh iterator over the stream's values.
    pub fn iter(&self) -> Box<dyn Iterator<Item = T>> {
        match &self.repr {
            Repr::Empty => Box::new(std::iter::empty()),
            Repr::Inline { data, make } => make(*data),
            Repr::Shared(source) => Rc::clone(source).iter(),
        }
    }

    /// At most `max_items` values from the front of the stream.
    #[must_use]
    pub fn to_vec(&self, max_items: usize) -> Vec<T> {
        self.iter().take(max_items).collect()
    }

    /// The stream of `func` applied to every value.
    #[must_use]
    pub fn map<R: 'static>(
        &self,
        func: impl Fn(T) -> R + 'static,
    ) -> Stream<R> {
        if self.is_known_empty() {
            return Stream::empty();
        }
        Stream::from_source(Rc::new(MapSource {
            source: self.clone(),
            func,
        }))
    }

    /// The values that satisfy `predicate`.
    #[must_use]
    pub fn filter(
        &self,
        predicate: impl Fn(&T) -> bool + 'static,
    ) -> Stream<T> {
        if self.is_known_empty() {
            return Stream::empty();
        }
        Stream::from_source(Rc::new(FilterSource {
            source: self.clone(),
            predicate,
        }))
    }

    /// `value`, followed by the values of this stream.
    #[must_use]
    pub fn prepend(&self, value: T) -> Stream<T>
    where
        T: Clone,
    {
        if self.is_known_empty() {
            return Stream::singleton(value);
        }
        Stream::from_source(Rc::new(PrependSource {
            value,
            source: self.clone(),
        }))
    }

    /// The values of this stream, followed by `value`.
    #[must_use]
    pub fn append(&self, value: T) -> Stream<T>
    where
        T: Clone,
    {
        if self.is_known_empty() {
            return Stream::singleton(value);
        }
        Stream::from_source(Rc::new(AppendSource {
            source: self.clone(),
            value,
        }))
    }

    /// The values of each stream in turn.
    #[must_use]
    pub fn concat(mut streams: Vec<Stream<T>>) -> Stream<T> {
        streams.retain(|s| !s.is_known_empty());
        if streams.is_empty() {
            return Stream::empty();
        }
        if streams.len() == 1
            && let Some(only) = streams.pop()
        {
            return only;
        }
        Stream::from_source(Rc::new(ConcatSource(streams)))
    }

    /// The values of several streams interleaved round-robin: the first
    /// value of each stream in order, then the second of each, and so on.
    /// Exhausted streams drop out; the result ends when all have ended.
    #[must_use]
    pub fn braid(mut streams: Vec<Stream<T>>) -> Stream<T> {
        streams.retain(|s| !s.is_known_empty());
        if streams.is_empty() {
            return Stream::empty();
        }
        if streams.len() == 1
            && let Some(only) = streams.pop()
        {
            return only;
        }
        Stream::from_source(Rc::new(BraidSource(streams)))
    }
}

impl<T: 'static> Default for Stream<T> {
    fn default() -> Stream<T> {
        Stream::empty()
    }
}

impl<T: 'static> IntoIterator for Stream<T> {
    type Item = T;
    type IntoIter = Box<dyn Iterator<Item = T>>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<T: 'static> IntoIterator for &Stream<T> {
    type Item = T;
    type IntoIter = Box<dyn Iterator<Item = T>>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// The iterator of [`Stream::braid`].
struct Braid<T> {
    /// The streams, until the first `next` makes their iterators.
    streams: Option<Rc<BraidSource<T>>>,
    iterators: Vec<Box<dyn Iterator<Item = T>>>,
    /// The iterator whose turn it is.
    index: usize,
}

impl<T: 'static> Iterator for Braid<T> {
    type Item = T;

    fn next(&mut self) -> Option<T> {
        if let Some(streams) = self.streams.take() {
            self.iterators = streams.0.iter().map(Stream::iter).collect();
        }
        while !self.iterators.is_empty() {
            if self.index >= self.iterators.len() {
                self.index = 0;
            }
            if let Some(value) = self.iterators[self.index].next() {
                self.index += 1;
                return Some(value);
            }
            // Exhausted: drop it, and the next iterator takes its turn.
            drop(self.iterators.remove(self.index));
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::Stream;
    use std::cell::Cell;
    use std::rc::Rc;

    #[test]
    fn construction_agrees_with_the_list_model() {
        assert_eq!(Stream::<u8>::empty().to_vec(9), [0u8; 0]);
        assert_eq!(Stream::singleton(3).to_vec(9), [3]);
        assert_eq!(Stream::constant('x').to_vec(4), ['x'; 4]);
        assert_eq!(Stream::from_vec(vec![1, 2, 3]).to_vec(9), [1, 2, 3]);
        let countdown = Stream::unfold(3, |n| (n > 0).then_some((n, n - 1)));
        assert_eq!(countdown.to_vec(9), [3, 2, 1]);
    }

    #[test]
    fn transformation_and_composition_agree_with_the_list_model() {
        let xs = Stream::from_vec(vec![1, 2, 3, 4]);
        assert_eq!(xs.map(|x| x * 10).to_vec(9), [10, 20, 30, 40]);
        assert_eq!(xs.filter(|x| x % 2 == 0).to_vec(9), [2, 4]);
        assert_eq!(xs.prepend(0).append(5).to_vec(9), [0, 1, 2, 3, 4, 5]);
        let ys = Stream::from_vec(vec![7, 8]);
        assert_eq!(
            Stream::concat(vec![ys.clone(), xs.clone()]).to_vec(9),
            [7, 8, 1, 2, 3, 4]
        );
        assert_eq!(
            Stream::braid(vec![xs, Stream::empty(), ys]).to_vec(9),
            [1, 7, 2, 8, 3, 4]
        );
    }

    #[test]
    fn streams_compute_exactly_the_values_consumed() {
        let calls = Rc::new(Cell::new(0));
        let counter = Rc::clone(&calls);
        let nats = Stream::unfold(0u32, move |n| {
            counter.set(counter.get() + 1);
            Some((n, n + 1))
        });
        assert_eq!(calls.get(), 0);
        assert_eq!(nats.to_vec(3), [0, 1, 2]);
        assert_eq!(calls.get(), 3);
        // A second traversal starts over.
        assert_eq!(nats.to_vec(2), [0, 1]);
        assert_eq!(calls.get(), 5);
    }

    #[test]
    fn braid_makes_no_iterator_before_the_first_value() {
        let made = Rc::new(Cell::new(0));
        let counter = Rc::clone(&made);
        let component = Stream::new(move || {
            counter.set(counter.get() + 1);
            std::iter::once(1)
        });
        let braided = Stream::braid(vec![component.clone(), component]);
        let mut values = braided.iter();
        assert_eq!(made.get(), 0);
        assert_eq!(values.next(), Some(1));
        assert_eq!(made.get(), 2);
    }

    #[test]
    fn concat_does_not_open_next_stream_before_previous_finishes() {
        let opened = Rc::new(Cell::new(0));
        let make = |val: i32| {
            let counter = Rc::clone(&opened);
            Stream::new(move || {
                counter.set(counter.get() + 1);
                std::iter::once(val)
            })
        };
        let combined = Stream::concat(vec![make(10), make(20), make(30)]);
        let mut iter = combined.iter();
        assert_eq!(opened.get(), 0);
        assert_eq!(iter.next(), Some(10));
        assert_eq!(opened.get(), 1);
        assert_eq!(iter.next(), Some(20));
        assert_eq!(opened.get(), 2);
        assert_eq!(iter.next(), Some(30));
        assert_eq!(opened.get(), 3);
        assert_eq!(iter.next(), None);
    }

    #[test]
    fn default_and_owned_into_iterator() {
        let empty = Stream::<u8>::default();
        assert_eq!(format!("{empty:?}"), "Stream(..)");
        assert!(empty.into_iter().next().is_none());
        let collected: Vec<u8> =
            Stream::from_vec(vec![4, 5, 6]).into_iter().collect();
        assert_eq!(collected, [4, 5, 6]);
    }
}
