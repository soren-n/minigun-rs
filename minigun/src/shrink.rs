//! Shrinking.
//!
//! A [`Dissection<T>`] is a value together with a lazy stream of
//! dissections of shrunk alternatives: a rose tree whose children are
//! built only when the search walks into them. Alternatives are ordered
//! from the most aggressive shrink to the least, so a search that takes
//! the first failing child behaves as a binary search toward the smallest
//! failing value.
//!
//! The orders here are minigun-py's, and stay identical to them:
//! [`integer`] and [`floating`] bisect toward a target, [`chunk_removals`] is
//! QuickCheck's sequence order, and [`product`] shrinks one component at
//! a time, round-robin.
//!
//! ```
//! use minigun::shrink;
//!
//! let tree = shrink::integer(0, 100);
//! assert_eq!(tree.head, 100);
//! let alternatives: Vec<i32> =
//!     tree.shrinks.iter().map(|child| child.head).collect();
//! assert_eq!(alternatives, [0, 50, 75, 87, 93, 96, 98, 99]);
//! ```

use std::rc::Rc;

use crate::float::Float;
use crate::integer::Integer;
use crate::stream::{Source, Stream};

/// A value together with a lazy stream of dissections of shrunk
/// alternatives, ordered from most to least aggressive.
#[derive(Debug)]
pub struct Dissection<T> {
    /// The value itself.
    pub head: T,
    /// Dissections of the shrunk alternatives of `head`, most aggressive
    /// first.
    pub shrinks: Stream<Dissection<T>>,
}

impl<T: Clone> Clone for Dissection<T> {
    fn clone(&self) -> Self {
        Dissection {
            head: self.head.clone(),
            shrinks: self.shrinks.clone(),
        }
    }
}

impl<T: 'static> Dissection<T> {
    /// The dissection of `head` with the given alternatives.
    pub fn new(head: T, shrinks: Stream<Dissection<T>>) -> Dissection<T> {
        Dissection { head, shrinks }
    }

    /// The dissection of `func` applied to every node: the head is
    /// `func(head)`, and the alternatives are the mapped alternatives in
    /// the same order.
    pub fn map<R: 'static>(
        self,
        func: impl Fn(T) -> R + 'static,
    ) -> Dissection<R> {
        let func: Rc<dyn Fn(T) -> R> = Rc::new(func);
        map_rc(self, &func)
    }
}

struct MapDissectionSource<T, R> {
    inner: Stream<Dissection<T>>,
    func: Rc<dyn Fn(T) -> R>,
}

impl<T: 'static, R: 'static> Source<Dissection<R>>
    for MapDissectionSource<T, R>
{
    fn iter(self: Rc<Self>) -> Box<dyn Iterator<Item = Dissection<R>>> {
        let func = Rc::clone(&self.func);
        Box::new(self.inner.iter().map(move |child| map_rc(child, &func)))
    }
}

pub(crate) fn map_rc<T: 'static, R: 'static>(
    dissection: Dissection<T>,
    func: &Rc<dyn Fn(T) -> R>,
) -> Dissection<R> {
    let head = func(dissection.head);
    if dissection.shrinks.is_known_empty() {
        return Dissection::new(head, Stream::empty());
    }
    Dissection {
        head,
        shrinks: Stream::from_source(Rc::new(MapDissectionSource {
            inner: dissection.shrinks,
            func: Rc::clone(func),
        })),
    }
}

/// The dissection of `Some(dissection)` with `None` offered as the last
/// alternative of every node.
pub(crate) fn option_some<T: 'static>(
    dissection: Dissection<T>,
) -> Dissection<Option<T>> {
    if dissection.shrinks.is_known_empty() {
        return Dissection::new(
            Some(dissection.head),
            Stream::inline([0; 3], option_none_only_iter::<T>),
        );
    }
    Dissection::new(
        Some(dissection.head),
        Stream::from_source(Rc::new(OptionSomeSource {
            inner: dissection.shrinks,
        })),
    )
}

fn option_none_only_iter<T: 'static>(
    _data: [u64; 3],
) -> Box<dyn Iterator<Item = Dissection<Option<T>>>> {
    Box::new(std::iter::once(singleton(None)))
}

struct OptionSomeSource<T> {
    inner: Stream<Dissection<T>>,
}

impl<T: 'static> Source<Dissection<Option<T>>> for OptionSomeSource<T> {
    fn iter(self: Rc<Self>) -> Box<dyn Iterator<Item = Dissection<Option<T>>>> {
        Box::new(
            self.inner
                .iter()
                .map(option_some)
                .chain(std::iter::once(singleton(None))),
        )
    }
}

/// The dissection of a value that does not shrink.
pub fn singleton<T: 'static>(value: T) -> Dissection<T> {
    Dissection::new(value, Stream::empty())
}

/// The dissection of `value` whose only alternative is `dissection`.
pub fn prepend<T: Clone + 'static>(
    value: T,
    dissection: Dissection<T>,
) -> Dissection<T> {
    Dissection::new(value, Stream::singleton(dissection))
}

/// `dissection`, with an unshrinkable `value` as its last alternative.
pub fn append<T: Clone + 'static>(
    dissection: Dissection<T>,
    value: T,
) -> Dissection<T> {
    Dissection::new(
        dissection.head,
        dissection.shrinks.append(singleton(value)),
    )
}

/// `dissection` restricted to values that satisfy `predicate`: every
/// node whose value fails it is dropped, with its subtree. `None` when
/// the head itself fails.
pub fn filter<T: 'static>(
    dissection: Dissection<T>,
    predicate: impl Fn(&T) -> bool + 'static,
) -> Option<Dissection<T>> {
    if !predicate(&dissection.head) {
        return None;
    }
    if dissection.shrinks.is_known_empty() {
        return Some(dissection);
    }
    Some(restrict(dissection, Rc::new(predicate)))
}

pub(crate) fn filter_rc<T: 'static>(
    dissection: Dissection<T>,
    predicate: &Rc<dyn Fn(&T) -> bool>,
) -> Option<Dissection<T>> {
    if !predicate(&dissection.head) {
        return None;
    }
    if dissection.shrinks.is_known_empty() {
        return Some(dissection);
    }
    Some(restrict(dissection, Rc::clone(predicate)))
}

struct RestrictSource<T> {
    inner: Stream<Dissection<T>>,
    predicate: Rc<dyn Fn(&T) -> bool>,
}

impl<T: 'static> Source<Dissection<T>> for RestrictSource<T> {
    fn iter(self: Rc<Self>) -> Box<dyn Iterator<Item = Dissection<T>>> {
        Box::new(self.inner.iter().filter_map(move |child| {
            if (self.predicate)(&child.head) {
                Some(restrict(child, Rc::clone(&self.predicate)))
            } else {
                None
            }
        }))
    }
}

fn restrict<T: 'static>(
    node: Dissection<T>,
    predicate: Rc<dyn Fn(&T) -> bool>,
) -> Dissection<T> {
    if node.shrinks.is_known_empty() {
        return node;
    }
    Dissection {
        head: node.head,
        shrinks: Stream::from_source(Rc::new(RestrictSource {
            inner: node.shrinks,
            predicate,
        })),
    }
}

/// A trimmer: the immediate shrunk alternatives of a value.
pub type Trimmer<T> = Rc<dyn Fn(&T) -> Stream<T>>;

/// The dissection of `value` under `trimmers`.
///
/// The alternatives of a node are those of each trimmer in turn, each
/// unfolded again under all the trimmers. Nothing is computed until the
/// alternatives are iterated.
pub fn unfold<T: Clone + 'static>(
    value: T,
    trimmers: &[Trimmer<T>],
) -> Dissection<T> {
    if trimmers.is_empty() {
        return singleton(value);
    }
    unfold_rc(value, trimmers.into())
}

struct UnfoldSource<T> {
    value: T,
    trimmers: Rc<[Trimmer<T>]>,
}

impl<T: Clone + 'static> Source<Dissection<T>> for UnfoldSource<T> {
    fn iter(self: Rc<Self>) -> Box<dyn Iterator<Item = Dissection<T>>> {
        let len = self.trimmers.len();
        let children = Rc::clone(&self.trimmers);
        Box::new(
            (0..len)
                .flat_map(move |index| self.trimmers[index](&self.value).iter())
                .map(move |shrunk| unfold_rc(shrunk, Rc::clone(&children))),
        )
    }
}

fn unfold_rc<T: Clone + 'static>(
    value: T,
    trimmers: Rc<[Trimmer<T>]>,
) -> Dissection<T> {
    let parent = value.clone();
    let shrinks = Stream::from_source(Rc::new(UnfoldSource {
        value: parent,
        trimmers,
    }));
    Dissection::new(value, shrinks)
}

/// The index ranges to delete from a sequence of `length` items, largest
/// chunks first, removing at most `max_removed` items at once.
///
/// Yields half-open `(start, end)` ranges for chunk sizes halving from
/// `min(length, max_removed)` down to one, at positions aligned to the
/// chunk size: QuickCheck's sequence shrinking order.
///
/// ```
/// use minigun::shrink::chunk_removals;
///
/// let ranges: Vec<_> = chunk_removals(5, 5).collect();
/// assert_eq!(
///     ranges,
///     [(0, 5), (0, 2), (2, 4), (0, 1), (1, 2), (2, 3), (3, 4), (4, 5)]
/// );
/// ```
pub fn chunk_removals(
    length: usize,
    max_removed: usize,
) -> impl Iterator<Item = (usize, usize)> {
    let mut size = length.min(max_removed);
    let mut start = 0;
    std::iter::from_fn(move || {
        while size >= 1 {
            if start + size <= length {
                let range = (start, start + size);
                start += size;
                return Some(range);
            }
            size /= 2;
            start = 0;
        }
        None
    })
}

fn boolean_true_iter(
    _data: [u64; 3],
) -> Box<dyn Iterator<Item = Dissection<bool>>> {
    Box::new(std::iter::once(singleton(false)))
}

/// The dissection of a boolean: `true` shrinks to `false`, and `false`
/// does not shrink.
#[must_use]
pub fn boolean(value: bool) -> Dissection<bool> {
    if value {
        Dissection::new(true, Stream::inline([0; 3], boolean_true_iter))
    } else {
        singleton(false)
    }
}

/// The dissection of an integer `value` shrinking toward `target`.
///
/// The alternatives of a value are the target, then the midpoints between
/// the target and the value, each closer to the value than the last. An
/// alternative is offered knowing that the one before it did not fail,
/// so its own alternatives lie between that one and itself. A search that
/// takes the first failing child is therefore a bisection: it finds the
/// exact boundary of a monotone failing region in a logarithmic number of
/// evaluations.
///
/// The arithmetic works in [offset space](crate::integer), so any
/// target and value of any width, `MIN` and `MAX` included, shrink
/// without overflow.
pub fn integer<T: Integer>(target: T, value: T) -> Dissection<T> {
    if const { std::mem::size_of::<T>() <= 8 } {
        return integer_node_u64(
            target.to_u64_offset(),
            value.to_u64_offset(),
            true,
        );
    }
    let target = target.to_offset();
    integer_node(target, target, value.to_offset(), true)
}

/// Fast path for [`integer`] when `target` and `value` are already in 64-bit
/// offset space (`size_of::<T>() <= 8`).
#[inline]
pub(crate) fn integer_from_u64_offset<T: Integer>(
    target: u64,
    value: u64,
) -> Dissection<T> {
    integer_node_u64(target, value, true)
}

/// Fast path for [`integer`] when `target` and `value` are already in 128-bit
/// offset space.
#[inline]
pub(crate) fn integer_from_u128_offset<T: Integer>(
    target: u128,
    value: u128,
) -> Dissection<T> {
    integer_node(target, target, value, true)
}

/// Zero-allocation inline dissection of a `char` index (surrogates skipped)
/// shrinking toward `low`.
#[inline]
pub(crate) fn char_from_index(low: u32, index: u32) -> Dissection<char> {
    char_node(u64::from(low), u64::from(index), true)
}

#[inline]
#[allow(clippy::cast_possible_truncation)]
pub(crate) fn char_at_u64(index: u64) -> char {
    const SURROGATES_START: u32 = 0xd800;
    const SURROGATES: u32 = 0x800;
    let idx = index as u32;
    let code = if idx >= SURROGATES_START {
        idx + SURROGATES
    } else {
        idx
    };
    char::from_u32(code).expect("an index below the character count")
}

struct CharIndexIter {
    previous: u64,
    value: u64,
    target_pending: bool,
}

impl Iterator for CharIndexIter {
    type Item = Dissection<char>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.target_pending {
            self.target_pending = false;
            return Some(singleton(char_at_u64(self.previous)));
        }
        let candidate = halfway_u64(self.previous, self.value);
        if candidate == self.previous {
            return None;
        }
        let child = char_node(self.previous, candidate, false);
        self.previous = candidate;
        Some(child)
    }
}

fn char_root_iter(
    data: [u64; 3],
) -> Box<dyn Iterator<Item = Dissection<char>>> {
    Box::new(CharIndexIter {
        previous: data[0],
        value: data[1],
        target_pending: true,
    })
}

fn char_child_iter(
    data: [u64; 3],
) -> Box<dyn Iterator<Item = Dissection<char>>> {
    Box::new(CharIndexIter {
        previous: data[0],
        value: data[1],
        target_pending: false,
    })
}

#[inline]
fn char_node(bound: u64, value: u64, from_target: bool) -> Dissection<char> {
    let target_pending = from_target && value != bound;
    if !target_pending && halfway_u64(bound, value) == bound {
        return singleton(char_at_u64(value));
    }
    let make = if target_pending {
        char_root_iter
    } else {
        char_child_iter
    };
    Dissection::new(char_at_u64(value), Stream::inline([bound, value, 0], make))
}

/// The midpoint from `previous` toward `value`, truncated toward
/// `previous`.
#[inline]
fn halfway(previous: u128, value: u128) -> u128 {
    if value >= previous {
        previous + (value - previous) / 2
    } else {
        previous - (previous - value) / 2
    }
}

/// 64-bit midpoint from `previous` toward `value`, truncated toward
/// `previous`.
#[inline]
fn halfway_u64(previous: u64, value: u64) -> u64 {
    if value >= previous {
        previous + (value - previous) / 2
    } else {
        previous - (previous - value) / 2
    }
}

struct IntIter64<T: Integer> {
    previous: u64,
    value: u64,
    target_pending: bool,
    _marker: std::marker::PhantomData<T>,
}

impl<T: Integer> Iterator for IntIter64<T> {
    type Item = Dissection<T>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.target_pending {
            self.target_pending = false;
            return Some(singleton(T::from_u64_offset(self.previous)));
        }
        let candidate = halfway_u64(self.previous, self.value);
        if candidate == self.previous {
            return None;
        }
        let child = integer_node_u64(self.previous, candidate, false);
        self.previous = candidate;
        Some(child)
    }
}

fn integer_root_iter<T: Integer>(
    data: [u64; 3],
) -> Box<dyn Iterator<Item = Dissection<T>>> {
    Box::new(IntIter64 {
        previous: data[0],
        value: data[1],
        target_pending: true,
        _marker: std::marker::PhantomData,
    })
}

fn integer_child_iter<T: Integer>(
    data: [u64; 3],
) -> Box<dyn Iterator<Item = Dissection<T>>> {
    Box::new(IntIter64 {
        previous: data[0],
        value: data[1],
        target_pending: false,
        _marker: std::marker::PhantomData,
    })
}

/// Zero-allocation inline integer shrink node for types at most 64 bits wide.
///
/// When `from_target` is `true`, `bound == target`; when `false`, `target` is
/// never read, so `[bound, value]` suffices for every node in the tree.
#[inline]
fn integer_node_u64<T: Integer>(
    bound: u64,
    value: u64,
    from_target: bool,
) -> Dissection<T> {
    let target_pending = from_target && value != bound;
    if !target_pending && halfway_u64(bound, value) == bound {
        return singleton(T::from_u64_offset(value));
    }
    let make = if target_pending {
        integer_root_iter::<T>
    } else {
        integer_child_iter::<T>
    };
    Dissection::new(
        T::from_u64_offset(value),
        Stream::inline([bound, value, 0], make),
    )
}

/// A node of a 128-bit integer shrink tree, in offsets. `bound` is the
/// alternative offered before `value`, or the target at the root; the
/// alternatives of `value` lie strictly between the two.
fn integer_node<T: Integer>(
    target: u128,
    bound: u128,
    value: u128,
    from_target: bool,
) -> Dissection<T> {
    let target_pending = from_target && value != target;
    if !target_pending && halfway(bound, value) == bound {
        return singleton(T::from_offset(value));
    }
    let shrinks = Stream::new(move || {
        let mut target_pending = target_pending;
        let mut previous = bound;
        std::iter::from_fn(move || {
            if target_pending {
                target_pending = false;
                return Some(singleton(T::from_offset(target)));
            }
            let candidate = halfway(previous, value);
            if candidate == previous {
                return None;
            }
            let child = integer_node(target, previous, candidate, false);
            previous = candidate;
            Some(child)
        })
    });
    Dissection::new(T::from_offset(value), shrinks)
}

/// Relative difference below which float alternatives stop being
/// offered, as in minigun-py.
const FLOAT_RESOLUTION: f64 = 1e-9;

/// The dissection of a float `value` shrinking toward `target`.
///
/// The alternatives of a finite value are the target, the value truncated
/// to an integer when that lies strictly between the target and the
/// value, then the midpoints between the target and the value as for
/// [`integer`], each offered knowing the one before it did not fail.
/// Every alternative lies between the target and the value, so a value
/// shrinks within any range that holds both. Halving stops once an
/// alternative differs from the value by less than one part in a billion,
/// so a search ends after a bounded number of evaluations instead of
/// walking the full precision of floats. Non-finite values shrink
/// directly to the target. This is minigun-py's float order.
///
/// ```
/// use minigun::shrink;
///
/// let tree = shrink::floating(0.0, 10.5);
/// let alternatives: Vec<f64> =
///     tree.shrinks.iter().take(4).map(|child| child.head).collect();
/// assert_eq!(alternatives, [0.0, 10.0, 10.25, 10.375]);
/// ```
pub fn floating<F: Float>(target: F, value: F) -> Dissection<F> {
    float_node(target, target, value, true)
}

/// Whether `candidate` is strictly closer to `target` than `value` is.
#[inline]
fn closer<F: Float>(target: F, candidate: F, value: F) -> bool {
    (candidate.to_f64() - target.to_f64()).abs()
        < (value.to_f64() - target.to_f64()).abs()
}

/// Whether `candidate` differs from `target` and lies on `value`'s side
/// of it.
#[inline]
fn same_side<F: Float>(target: F, candidate: F, value: F) -> bool {
    candidate != target && (candidate > target) == (value > target)
}

/// Whether `a` and `b` differ by at most the float resolution, relative
/// to the larger magnitude: Python's `math.isclose` with `rel_tol` only.
#[inline]
#[allow(clippy::float_cmp)]
fn is_close<F: Float>(a: F, b: F) -> bool {
    let (a, b) = (a.to_f64(), b.to_f64());
    a == b || (a - b).abs() <= FLOAT_RESOLUTION * a.abs().max(b.abs())
}

struct FloatIter<F: Float> {
    target: F,
    bound: F,
    previous: F,
    value: F,
    // 0: yield target, 1: check truncation, 2: halve, 3: done.
    stage: u8,
}

impl<F: Float> Iterator for FloatIter<F> {
    type Item = Dissection<F>;

    #[allow(clippy::float_cmp)]
    fn next(&mut self) -> Option<Self::Item> {
        if self.stage == 0 {
            self.stage = 1;
            return Some(singleton(self.target));
        }
        if self.stage == 1 {
            self.stage = 2;
            // Python's float(math.trunc(x)) is +0.0 for -1 < x < 0.
            let truncated = self.value.trunc() + F::ZERO;
            if truncated != self.value
                && same_side(self.target, truncated, self.value)
                && closer(self.target, truncated, self.value)
                && closer(self.target, self.bound, truncated)
            {
                let child =
                    float_node(self.target, self.bound, truncated, false);
                self.previous = truncated;
                return Some(child);
            }
        }
        if self.stage == 2 {
            let candidate =
                self.previous + (self.value - self.previous) / F::TWO;
            if candidate == self.previous
                || !closer(self.target, candidate, self.value)
                || is_close(candidate, self.value)
            {
                self.stage = 3;
                return None;
            }
            let child =
                float_node(self.target, self.previous, candidate, false);
            self.previous = candidate;
            return Some(child);
        }
        None
    }
}

fn float_nonfinite_iter<F: Float>(
    data: [u64; 3],
) -> Box<dyn Iterator<Item = Dissection<F>>> {
    Box::new(std::iter::once(singleton(F::from_bits_u64(data[0]))))
}

fn float_root_iter<F: Float>(
    data: [u64; 3],
) -> Box<dyn Iterator<Item = Dissection<F>>> {
    let target = F::from_bits_u64(data[0]);
    let value = F::from_bits_u64(data[1]);
    Box::new(FloatIter {
        target,
        bound: target,
        previous: target,
        value,
        stage: 0,
    })
}

fn float_child_iter<F: Float>(
    data: [u64; 3],
) -> Box<dyn Iterator<Item = Dissection<F>>> {
    let target = F::from_bits_u64(data[0]);
    let bound = F::from_bits_u64(data[1]);
    let value = F::from_bits_u64(data[2]);
    Box::new(FloatIter {
        target,
        bound,
        previous: bound,
        value,
        stage: 1,
    })
}

/// A node of a float shrink tree; as [`integer_node`], `bound` is the
/// alternative offered before `value`, or the target at the root.
#[allow(clippy::float_cmp)]
fn float_node<F: Float>(
    target: F,
    bound: F,
    value: F,
    from_target: bool,
) -> Dissection<F> {
    if value == target {
        return singleton(value);
    }
    if !value.is_finite() {
        return Dissection::new(
            value,
            Stream::inline(
                [target.to_bits_u64(), 0, 0],
                float_nonfinite_iter::<F>,
            ),
        );
    }
    let shrinks = if from_target {
        Stream::inline(
            [target.to_bits_u64(), value.to_bits_u64(), 0],
            float_root_iter::<F>,
        )
    } else {
        Stream::inline(
            [
                target.to_bits_u64(),
                bound.to_bits_u64(),
                value.to_bits_u64(),
            ],
            float_child_iter::<F>,
        )
    };
    Dissection::new(value, shrinks)
}

/// Maximum UTF-8 byte length packed inline into [`Stream::inline`] (24 bytes
/// minus 1 byte for length and 1 byte for `min_length`).
const INLINE_STRING_MAX_BYTES: usize = 22;

struct InlineStringIter {
    bytes: [u8; INLINE_STRING_MAX_BYTES],
    char_offsets: [u8; INLINE_STRING_MAX_BYTES + 1],
    char_count: usize,
    min_length: usize,
    size: usize,
    start: usize,
}

impl Iterator for InlineStringIter {
    type Item = Dissection<String>;

    fn next(&mut self) -> Option<Self::Item> {
        while self.size >= 1 {
            if self.start + self.size <= self.char_count {
                let start = self.start;
                let end = start + self.size;
                self.start += self.size;
                let start_byte = usize::from(self.char_offsets[start]);
                let end_byte = usize::from(self.char_offsets[end]);
                let total_bytes =
                    usize::from(self.char_offsets[self.char_count]);
                let text = std::str::from_utf8(&self.bytes[..total_bytes])
                    .expect("packed string is valid UTF-8");
                let mut shrunk = String::with_capacity(
                    total_bytes - (end_byte - start_byte),
                );
                shrunk.push_str(&text[..start_byte]);
                shrunk.push_str(&text[end_byte..]);
                return Some(string(shrunk, self.min_length));
            }
            self.size /= 2;
            self.start = 0;
        }
        None
    }
}

#[allow(clippy::cast_possible_truncation)]
fn pack_inline_string(value: &str, min_length: usize) -> [u64; 3] {
    let mut buf = [0u8; 24];
    buf[0] = value.len() as u8;
    buf[1] = min_length as u8;
    buf[2..2 + value.len()].copy_from_slice(value.as_bytes());
    [
        u64::from_ne_bytes(buf[0..8].try_into().expect("8 bytes")),
        u64::from_ne_bytes(buf[8..16].try_into().expect("8 bytes")),
        u64::from_ne_bytes(buf[16..24].try_into().expect("8 bytes")),
    ]
}

#[allow(clippy::cast_possible_truncation)]
fn string_inline_iter(
    data: [u64; 3],
) -> Box<dyn Iterator<Item = Dissection<String>>> {
    let mut buf = [0u8; 24];
    buf[0..8].copy_from_slice(&data[0].to_ne_bytes());
    buf[8..16].copy_from_slice(&data[1].to_ne_bytes());
    buf[16..24].copy_from_slice(&data[2].to_ne_bytes());
    let byte_len = usize::from(buf[0]);
    let min_length = usize::from(buf[1]);
    let mut bytes = [0u8; INLINE_STRING_MAX_BYTES];
    bytes[..byte_len].copy_from_slice(&buf[2..2 + byte_len]);
    let text = std::str::from_utf8(&bytes[..byte_len])
        .expect("packed string is valid UTF-8");
    let mut char_offsets = [0u8; INLINE_STRING_MAX_BYTES + 1];
    let mut char_count = 0usize;
    for (idx, _) in text.char_indices() {
        char_offsets[char_count] = idx as u8;
        char_count += 1;
    }
    char_offsets[char_count] = byte_len as u8;
    let removable = char_count.saturating_sub(min_length);
    Box::new(InlineStringIter {
        bytes,
        char_offsets,
        char_count,
        min_length,
        size: char_count.min(removable),
        start: 0,
    })
}

struct StringSource {
    text: String,
    min_length: usize,
}

impl Source<Dissection<String>> for StringSource {
    fn iter(self: Rc<Self>) -> Box<dyn Iterator<Item = Dissection<String>>> {
        let min_length = self.min_length;
        if self.text.is_ascii() {
            let len = self.text.len();
            let removable = len.saturating_sub(min_length);
            return Box::new(chunk_removals(len, removable).map(
                move |(start, end)| {
                    let mut shrunk = String::with_capacity(len - (end - start));
                    shrunk.push_str(&self.text[..start]);
                    shrunk.push_str(&self.text[end..]);
                    string(shrunk, min_length)
                },
            ));
        }
        let mut offsets: Vec<usize> =
            self.text.char_indices().map(|(i, _)| i).collect();
        let char_count = offsets.len();
        offsets.push(self.text.len());
        let removable = char_count.saturating_sub(min_length);
        let total_bytes = self.text.len();
        Box::new(chunk_removals(char_count, removable).map(
            move |(start, end)| {
                let start_byte = offsets[start];
                let end_byte = offsets[end];
                let mut shrunk = String::with_capacity(
                    total_bytes - (end_byte - start_byte),
                );
                shrunk.push_str(&self.text[..start_byte]);
                shrunk.push_str(&self.text[end_byte..]);
                string(shrunk, min_length)
            },
        ))
    }
}

/// The dissection of a string that shrinks by removing chunks of
/// characters, largest first, while at least `min_length` characters
/// remain; characters themselves do not shrink. Positions count
/// characters, not bytes, so a removal never splits a character. This is
/// minigun-py's string order.
///
/// ```
/// use minigun::shrink;
///
/// let tree = shrink::string("abc".to_string(), 1);
/// let alternatives: Vec<String> =
///     tree.shrinks.iter().map(|child| child.head).collect();
/// assert_eq!(alternatives, ["c", "bc", "ac", "ab"]);
/// ```
#[must_use]
pub fn string(value: String, min_length: usize) -> Dissection<String> {
    if value.len() <= min_length || value.chars().count() <= min_length {
        return singleton(value);
    }
    if value.len() <= INLINE_STRING_MAX_BYTES
        && u8::try_from(min_length).is_ok()
    {
        let data = pack_inline_string(&value, min_length);
        return Dissection::new(
            value,
            Stream::inline(data, string_inline_iter),
        );
    }
    let text = value.clone();
    let shrinks =
        Stream::from_source(Rc::new(StringSource { text, min_length }));
    Dissection::new(value, shrinks)
}

struct SequenceSource<T> {
    elements: Vec<Dissection<T>>,
    min_length: usize,
}

/// Lazy removal child: defers cloning the shortened `Vec<Dissection<T>>` until
/// the candidate actually fails and its shrinks are entered.
struct RemovedSequenceSource<T> {
    parent: Rc<SequenceSource<T>>,
    start: usize,
    end: usize,
}

impl<T: Clone + 'static> Source<Dissection<Vec<T>>>
    for RemovedSequenceSource<T>
{
    fn iter(self: Rc<Self>) -> Box<dyn Iterator<Item = Dissection<Vec<T>>>> {
        let len = self.parent.elements.len() - (self.end - self.start);
        let mut shorter = Vec::with_capacity(len);
        shorter.extend_from_slice(&self.parent.elements[..self.start]);
        shorter.extend_from_slice(&self.parent.elements[self.end..]);
        Rc::new(SequenceSource {
            elements: shorter,
            min_length: self.parent.min_length,
        })
        .iter()
    }
}

/// Lazy element-replacement child: defers cloning `Vec<Dissection<T>>` until
/// the candidate fails and its shrinks are entered.
struct ReplacedSequenceSource<T> {
    parent: Rc<SequenceSource<T>>,
    index: usize,
    child: Dissection<T>,
}

impl<T: Clone + 'static> Source<Dissection<Vec<T>>>
    for ReplacedSequenceSource<T>
{
    fn iter(self: Rc<Self>) -> Box<dyn Iterator<Item = Dissection<Vec<T>>>> {
        let mut replaced = self.parent.elements.clone();
        replaced[self.index] = self.child.clone();
        Rc::new(SequenceSource {
            elements: replaced,
            min_length: self.parent.min_length,
        })
        .iter()
    }
}

impl<T: Clone + 'static> Source<Dissection<Vec<T>>> for SequenceSource<T> {
    fn iter(self: Rc<Self>) -> Box<dyn Iterator<Item = Dissection<Vec<T>>>> {
        let length = self.elements.len();
        let min_length = self.min_length;
        let removable = length.saturating_sub(min_length);
        let removing = Rc::clone(&self);
        let removals =
            chunk_removals(length, removable).map(move |(start, end)| {
                let new_len = length - (end - start);
                let mut head = Vec::with_capacity(new_len);
                let mut all_empty = new_len <= min_length;
                for elem in &removing.elements[..start] {
                    head.push(elem.head.clone());
                    all_empty &= elem.shrinks.is_known_empty();
                }
                for elem in &removing.elements[end..] {
                    head.push(elem.head.clone());
                    all_empty &= elem.shrinks.is_known_empty();
                }
                let shrinks = if all_empty {
                    Stream::empty()
                } else {
                    Stream::from_source(Rc::new(RemovedSequenceSource {
                        parent: Rc::clone(&removing),
                        start,
                        end,
                    }))
                };
                Dissection::new(head, shrinks)
            });
        let replacing = self;
        let replacements = (0..length).flat_map(move |index| {
            let children = replacing.elements[index].shrinks.iter();
            let current = Rc::clone(&replacing);
            children.map(move |child| {
                let mut head = Vec::with_capacity(length);
                let mut all_empty = length <= min_length;
                for (i, elem) in current.elements.iter().enumerate() {
                    if i == index {
                        head.push(child.head.clone());
                        all_empty &= child.shrinks.is_known_empty();
                    } else {
                        head.push(elem.head.clone());
                        all_empty &= elem.shrinks.is_known_empty();
                    }
                }
                let shrinks = if all_empty {
                    Stream::empty()
                } else {
                    Stream::from_source(Rc::new(ReplacedSequenceSource {
                        parent: Rc::clone(&current),
                        index,
                        child,
                    }))
                };
                Dissection::new(head, shrinks)
            })
        });
        Box::new(removals.chain(replacements))
    }
}

/// The dissection of a vector from the dissections of its elements.
///
/// The alternatives remove chunks of elements first, largest chunks
/// first, while the length stays at or above `min_length` (see
/// [`chunk_removals`]); then they shrink the elements one at a time, in
/// order, each through all of its alternatives before the next. This is
/// minigun-py's sequence order.
///
/// ```
/// use minigun::shrink;
///
/// let xs = shrink::sequence(vec![shrink::integer(0, 2), shrink::integer(0, 1)], 1);
/// let alternatives: Vec<Vec<i32>> =
///     xs.shrinks.iter().map(|child| child.head).collect();
/// assert_eq!(alternatives, [vec![1], vec![2], vec![0, 1], vec![1, 1], vec![2, 0]]);
/// ```
#[must_use]
pub fn sequence<T: Clone + 'static>(
    elements: Vec<Dissection<T>>,
    min_length: usize,
) -> Dissection<Vec<T>> {
    if elements.len() <= min_length
        && elements.iter().all(|e| e.shrinks.is_known_empty())
    {
        let head = elements.into_iter().map(|e| e.head).collect();
        return Dissection::new(head, Stream::empty());
    }
    let head = elements
        .iter()
        .map(|element| element.head.clone())
        .collect();
    Dissection::new(
        head,
        Stream::from_source(Rc::new(SequenceSource {
            elements,
            min_length,
        })),
    )
}

struct BraidVecSource<T> {
    elements: Vec<Dissection<T>>,
}

struct ReplacedBraidVecSource<T> {
    parent: Rc<BraidVecSource<T>>,
    index: usize,
    child: Dissection<T>,
}

impl<T: Clone + 'static> Source<Dissection<Vec<T>>>
    for ReplacedBraidVecSource<T>
{
    fn iter(self: Rc<Self>) -> Box<dyn Iterator<Item = Dissection<Vec<T>>>> {
        let mut replaced = self.parent.elements.clone();
        replaced[self.index] = self.child.clone();
        Rc::new(BraidVecSource { elements: replaced }).iter()
    }
}

type DissectionIter<T> = Box<dyn Iterator<Item = Dissection<T>>>;

struct BraidVecIter<T> {
    source: Rc<BraidVecSource<T>>,
    initialized: bool,
    active: Vec<(usize, DissectionIter<T>)>,
    turn: usize,
}

impl<T: Clone + 'static> Iterator for BraidVecIter<T> {
    type Item = Dissection<Vec<T>>;

    fn next(&mut self) -> Option<Self::Item> {
        if !self.initialized {
            self.initialized = true;
            self.active.reserve(self.source.elements.len());
            for (index, elem) in self.source.elements.iter().enumerate() {
                if !elem.shrinks.is_known_empty() {
                    self.active.push((index, elem.shrinks.iter()));
                }
            }
        }
        while !self.active.is_empty() {
            if self.turn >= self.active.len() {
                self.turn = 0;
            }
            let (dim, ref mut iter) = self.active[self.turn];
            if let Some(child) = iter.next() {
                self.turn += 1;
                let mut head = Vec::with_capacity(self.source.elements.len());
                let mut all_empty = true;
                for (i, elem) in self.source.elements.iter().enumerate() {
                    if i == dim {
                        head.push(child.head.clone());
                        all_empty &= child.shrinks.is_known_empty();
                    } else {
                        head.push(elem.head.clone());
                        all_empty &= elem.shrinks.is_known_empty();
                    }
                }
                let shrinks = if all_empty {
                    Stream::empty()
                } else {
                    Stream::from_source(Rc::new(ReplacedBraidVecSource {
                        parent: Rc::clone(&self.source),
                        index: dim,
                        child,
                    }))
                };
                return Some(Dissection::new(head, shrinks));
            }
            drop(self.active.remove(self.turn));
        }
        None
    }
}

impl<T: Clone + 'static> Source<Dissection<Vec<T>>> for BraidVecSource<T> {
    fn iter(self: Rc<Self>) -> Box<dyn Iterator<Item = Dissection<Vec<T>>>> {
        Box::new(BraidVecIter {
            source: self,
            initialized: false,
            active: Vec::new(),
            turn: 0,
        })
    }
}

/// The dissection of a vector from the dissections of its elements,
/// shrinking one element at a time, interleaved round-robin as
/// [`product`] does; no element is removed. This is minigun-py's order
/// for a value mapped from a list of generators (`map_list`).
///
/// ```
/// use minigun::shrink;
///
/// let xs = shrink::braid(vec![shrink::integer(0, 4), shrink::integer(0, 2)]);
/// let alternatives: Vec<Vec<i8>> =
///     xs.shrinks.iter().map(|child| child.head).collect();
/// assert_eq!(
///     alternatives,
///     [vec![0, 2], vec![4, 0], vec![2, 2], vec![4, 1], vec![3, 2]]
/// );
/// ```
#[must_use]
pub fn braid<T: Clone + 'static>(
    elements: Vec<Dissection<T>>,
) -> Dissection<Vec<T>> {
    if elements.iter().all(|e| e.shrinks.is_known_empty()) {
        let head = elements.into_iter().map(|e| e.head).collect();
        return Dissection::new(head, Stream::empty());
    }
    let head = elements
        .iter()
        .map(|element| element.head.clone())
        .collect();
    Dissection::new(
        head,
        Stream::from_source(Rc::new(BraidVecSource { elements })),
    )
}

mod sealed {
    pub trait Sealed {}
}

/// Tuples of dissections, which [`tuple()`] and [`product`] combine.
///
/// Sealed and implemented for tuples of one to twelve dissections.
pub trait Product: sealed::Sealed {
    /// The tuple of the components' values.
    type Output;

    /// The product in sequence order; see [`tuple()`].
    fn tuple(self) -> Dissection<Self::Output>;

    /// The round-robin product; see [`product`].
    fn product(self) -> Dissection<Self::Output>;
}

/// The dissection of a tuple from a tuple of dissections, shrinking the
/// components one at a time in order, each through all of its
/// alternatives before the next: minigun-py's order for tuples and for a
/// law's arguments.
///
/// ```
/// use minigun::shrink;
///
/// let pair = shrink::tuple((shrink::boolean(true), shrink::integer(0, 2)));
/// let alternatives: Vec<(bool, i8)> =
///     pair.shrinks.iter().map(|child| child.head).collect();
/// assert_eq!(alternatives, [(false, 2), (true, 0), (true, 1)]);
/// ```
#[must_use]
pub fn tuple<P: Product>(dissections: P) -> Dissection<P::Output> {
    dissections.tuple()
}

/// The dissection of a tuple from a tuple of dissections, shrinking the
/// components one at a time, interleaved round-robin (the first
/// alternative of each component in order, then the second of each, and
/// so on), so no component starves the others: minigun-py's order for a
/// value mapped from several generators.
///
/// ```
/// use minigun::shrink;
///
/// let pair = shrink::product((shrink::integer(0, 4), shrink::integer(0, 2)));
/// let alternatives: Vec<(i8, i8)> =
///     pair.shrinks.iter().map(|child| child.head).collect();
/// assert_eq!(alternatives, [(0, 2), (4, 0), (2, 2), (4, 1), (3, 2)]);
/// ```
#[must_use]
pub fn product<P: Product>(dissections: P) -> Dissection<P::Output> {
    dissections.product()
}

/// How the alternatives of a tuple's components are combined.
#[derive(Clone, Copy)]
enum Weave {
    /// In order, one component after another.
    Concat,
    /// Round-robin.
    Braid,
}

/// Single-`Rc` shrink source for tuples of dissections.
struct TupleSource<P> {
    tuple: P,
    weave: Weave,
}

macro_rules! product_impls {
    ($( ($($T:ident $index:tt),+) )+) => {$(
        impl<$($T: Clone + 'static),+> sealed::Sealed for ($(Dissection<$T>,)+) {}

        impl<$($T: Clone + 'static),+> Product for ($(Dissection<$T>,)+) {
            type Output = ($($T,)+);

            fn tuple(self) -> Dissection<Self::Output> {
                combine_tuple(self, Weave::Concat)
            }

            fn product(self) -> Dissection<Self::Output> {
                combine_tuple(self, Weave::Braid)
            }
        }

        impl<$($T: Clone + 'static),+> Source<Dissection<($($T,)+)>>
            for TupleSource<($(Dissection<$T>,)+)>
        {
            fn iter(
                self: Rc<Self>,
            ) -> Box<dyn Iterator<Item = Dissection<($($T,)+)>>> {
                const N: usize = 0 $(+ { let _ = $index; 1 })+;

                enum DimIter<$($T),+> {
                    $($T(Box<dyn Iterator<Item = Dissection<$T>>>),)+
                }

                struct ConcatIter<$($T: Clone + 'static),+> {
                    source: Rc<TupleSource<($(Dissection<$T>,)+)>>,
                    next_dim: usize,
                    current: Option<DimIter<$($T),+>>,
                }

                impl<$($T: Clone + 'static),+> Iterator for ConcatIter<$($T),+> {
                    type Item = Dissection<($($T,)+)>;

                    fn next(&mut self) -> Option<Self::Item> {
                        loop {
                            if let Some(current) = self.current.as_mut() {
                                let next_item = match current {
                                    $(DimIter::$T(iter) => iter.next().map(|child| {
                                        let mut replaced = self.source.tuple.clone();
                                        replaced.$index = child;
                                        combine_tuple(replaced, Weave::Concat)
                                    }),)+
                                };
                                if let Some(item) = next_item {
                                    return Some(item);
                                }
                                self.current = None;
                            }
                            match self.next_dim {
                                $($index => {
                                    self.next_dim += 1;
                                    if !self.source.tuple.$index.shrinks.is_known_empty() {
                                        self.current = Some(DimIter::$T(
                                            self.source.tuple.$index.shrinks.iter(),
                                        ));
                                    }
                                })+
                                _ => return None,
                            }
                        }
                    }
                }

                struct BraidIter<$($T: Clone + 'static),+> {
                    source: Rc<TupleSource<($(Dissection<$T>,)+)>>,
                    initialized: bool,
                    active: [Option<DimIter<$($T),+>>; N],
                    len: usize,
                    turn: usize,
                }

                impl<$($T: Clone + 'static),+> Iterator for BraidIter<$($T),+> {
                    type Item = Dissection<($($T,)+)>;

                    fn next(&mut self) -> Option<Self::Item> {
                        if !self.initialized {
                            self.initialized = true;
                            $(
                                if !self.source.tuple.$index.shrinks.is_known_empty() {
                                    self.active[self.len] = Some(DimIter::$T(
                                        self.source.tuple.$index.shrinks.iter(),
                                    ));
                                    self.len += 1;
                                }
                            )+
                        }
                        while self.len > 0 {
                            if self.turn >= self.len {
                                self.turn = 0;
                            }
                            let next_item = match self.active[self.turn].as_mut() {
                                $(Some(DimIter::$T(iter)) => iter.next().map(|child| {
                                    let mut replaced = self.source.tuple.clone();
                                    replaced.$index = child;
                                    combine_tuple(replaced, Weave::Braid)
                                }),)+
                                None => unreachable!(),
                            };
                            if let Some(item) = next_item {
                                self.turn += 1;
                                return Some(item);
                            }
                            for i in self.turn..self.len - 1 {
                                self.active[i] = self.active[i + 1].take();
                            }
                            self.active[self.len - 1] = None;
                            self.len -= 1;
                        }
                        None
                    }
                }

                match self.weave {
                    Weave::Concat => Box::new(ConcatIter {
                        source: self,
                        next_dim: 0,
                        current: None,
                    }),
                    Weave::Braid => Box::new(BraidIter {
                        source: self,
                        initialized: false,
                        active: [const { None }; N],
                        len: 0,
                        turn: 0,
                    }),
                }
            }
        }

        impl<$($T: Clone + 'static),+> CombineTuple for ($(Dissection<$T>,)+) {
            type Output = ($($T,)+);

            fn combine(
                tuple: Self,
                weave: Weave,
            ) -> Dissection<Self::Output> {
                if $(tuple.$index.shrinks.is_known_empty())&&+ {
                    return Dissection::new(($(tuple.$index.head,)+), Stream::empty());
                }
                let head = ($(tuple.$index.head.clone(),)+);
                Dissection::new(
                    head,
                    Stream::from_source(Rc::new(TupleSource { tuple, weave })),
                )
            }
        }
    )+};
}

/// The recursive step of [`tuple()`] and [`product`], per tuple type.
trait CombineTuple: Clone + Sized + 'static {
    type Output: 'static;

    fn combine(tuple: Self, weave: Weave) -> Dissection<Self::Output>;
}

fn combine_tuple<P: CombineTuple>(
    tuple: P,
    weave: Weave,
) -> Dissection<P::Output> {
    P::combine(tuple, weave)
}

product_impls! {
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
        Dissection, Trimmer, append, boolean, chunk_removals, filter, floating,
        integer, prepend, product, sequence, singleton, tuple, unfold,
    };
    use crate::stream::Stream;
    use crate::testing::{first_failing, heads};
    use std::cell::Cell;
    use std::rc::Rc;

    #[test]
    fn integer_alternatives_start_at_the_target_and_approach_the_value() {
        assert_eq!(heads(&integer(0, 100)), [0, 50, 75, 87, 93, 96, 98, 99]);
        assert_eq!(
            heads(&integer(0, -100)),
            [0, -50, -75, -87, -93, -96, -98, -99]
        );
        assert_eq!(heads(&integer(10u8, 13)), [10, 11, 12]);
        assert_eq!(heads(&integer(5, 5)), Vec::<i32>::new());
        assert_eq!(heads(&integer(0, 1)), [0]);
    }

    /// The tree to `depth` levels: a node as `(head, [children])`, a
    /// leaf at the depth limit as its head alone.
    fn tree<T: std::fmt::Debug + 'static>(
        node: &Dissection<T>,
        depth: u32,
    ) -> String {
        if depth == 0 {
            return format!("{:?}", node.head);
        }
        let children: Vec<String> = node
            .shrinks
            .iter()
            .map(|child| tree(&child, depth - 1))
            .collect();
        format!("({:?}, [{}])", node.head, children.join(", "))
    }

    /// Two levels of trees, taken from minigun-py: an alternative's own
    /// alternatives lie between the one before it and itself.
    #[test]
    fn integer_trees_match_minigun_py_to_depth_two() {
        assert_eq!(
            tree(&integer(0, 10), 2),
            "(10, [(0, []), (5, [2, 3, 4]), (7, [6]), (8, []), (9, [])])"
        );
        assert_eq!(
            tree(&integer(3, -4), 2),
            "(-4, [(3, []), (0, [2, 1]), (-2, [-1]), (-3, [])])"
        );
        assert_eq!(heads(&integer(10, 3)), [10, 7, 5, 4]);
        assert_eq!(heads(&integer(i64::MIN, i64::MIN)), Vec::<i64>::new());
    }

    #[test]
    fn integer_shrinks_bisect_to_the_exact_boundary() {
        for (threshold, upper) in
            [(1i64, 1000), (37, 1000), (500, 10_000), (999, 1000), (1, 1)]
        {
            let (minimum, evaluations) =
                first_failing(integer(0, upper), |&x| x >= threshold);
            assert_eq!(minimum, threshold);
            // Each evaluation halves the interval, and the final node's
            // alternatives are walked once more to confirm the minimum.
            // In whole numbers: ilog2(upper) + 3 >= log2(upper) + 2.
            let bound = 2 * (upper.ilog2() + 3);
            assert!(
                u32::try_from(evaluations).unwrap() <= bound,
                "{evaluations}"
            );
        }
    }

    #[test]
    fn integer_shrinks_cross_the_whole_range_without_overflow() {
        let (minimum, _) =
            first_failing(integer(i128::MIN, i128::MAX), |&x| x > 7);
        assert_eq!(minimum, 8);
        let (minimum, _) = first_failing(integer(u128::MAX, 0), |&x| x < 3);
        assert_eq!(minimum, 2);
        let (minimum, _) = first_failing(integer(0i8, i8::MIN), |&x| x <= -100);
        assert_eq!(minimum, -100);
        let (minimum, evaluations) =
            first_failing(integer(0i64, i64::MAX), |&x| x >= i64::MAX / 3);
        assert_eq!(minimum, i64::MAX / 3);
        assert!(evaluations <= 2 * 65, "{evaluations}");
    }

    #[test]
    fn every_node_of_an_integer_tree_lies_between_target_and_root() {
        fn walk(node: &Dissection<i32>, low: i32, high: i32, depth: u32) {
            assert!((low..=high).contains(&node.head));
            if depth > 0 {
                for child in &node.shrinks {
                    walk(&child, low, high, depth - 1);
                }
            }
        }
        walk(&integer(-3, 40), -3, 40, 4);
    }

    #[test]
    fn booleans_shrink_only_from_true_to_false() {
        assert_eq!(heads(&boolean(true)), [false]);
        assert_eq!(heads(&boolean(false)), Vec::<bool>::new());
        assert!(!boolean(false).head);
    }

    #[test]
    fn chunk_removals_halve_from_the_largest_chunk() {
        let ranges: Vec<_> = chunk_removals(4, 2).collect();
        assert_eq!(ranges, [(0, 2), (2, 4), (0, 1), (1, 2), (2, 3), (3, 4)]);
        assert_eq!(chunk_removals(0, 5).count(), 0);
        assert_eq!(chunk_removals(5, 0).count(), 0);
    }

    fn removals() -> Trimmer<Vec<i32>> {
        Rc::new(|xs: &Vec<i32>| {
            let xs = xs.clone();
            Stream::new(move || {
                let xs = xs.clone();
                chunk_removals(xs.len(), xs.len()).map(move |(start, end)| {
                    let mut shorter = xs.clone();
                    shorter.drain(start..end);
                    shorter
                })
            })
        })
    }

    #[test]
    fn unfold_applies_every_trimmer_recursively() {
        let tree = unfold(vec![1, 2, 3], &[removals()]);
        assert_eq!(heads(&tree), [vec![], vec![2, 3], vec![1, 3], vec![1, 2]]);
        let (minimum, _) = first_failing(tree, |xs| xs.contains(&3));
        assert_eq!(minimum, [3]);
    }

    #[test]
    fn unfold_computes_nothing_until_its_children_are_iterated() {
        let calls = Rc::new(Cell::new(0));
        let counter = Rc::clone(&calls);
        let counting: Trimmer<u8> = Rc::new(move |&x| {
            counter.set(counter.get() + 1);
            Stream::from_vec((0..x).collect())
        });
        let tree = unfold(3, &[counting]);
        assert_eq!(calls.get(), 0);
        assert_eq!(heads(&tree), [0, 1, 2]);
        assert_eq!(calls.get(), 1);
    }

    #[test]
    fn product_shrinks_one_component_at_a_time_round_robin() {
        let triple = product((integer(0, 2), boolean(true), integer(10u8, 12)));
        assert_eq!(triple.head, (2, true, 12));
        assert_eq!(
            heads(&triple),
            [
                (0, true, 12),
                (2, false, 12),
                (2, true, 10),
                (1, true, 12),
                (2, true, 11)
            ]
        );
        let (minimum, _) =
            first_failing(triple, |&(x, b, y)| x + i32::from(y) > 10 && b);
        assert_eq!(minimum, (0, true, 11));
    }

    #[test]
    fn product_trees_match_minigun_py_to_depth_two() {
        assert_eq!(
            tree(&product((integer(0, 2), boolean(true))), 2),
            "((2, true), [((0, true), [(0, false)]), \
             ((2, false), [(0, false), (1, false)]), \
             ((1, true), [(1, false)])])"
        );
    }

    /// Two levels of trees, taken from minigun-py: removals first, then
    /// the elements in order.
    #[test]
    fn sequence_trees_match_minigun_py_to_depth_two() {
        let three =
            sequence(vec![integer(0, 2), integer(0, 1), integer(0, 1)], 1);
        assert_eq!(
            tree(&three, 2),
            "([2, 1, 1], [([1], [[0]]), \
             ([1, 1], [[1], [1], [0, 1], [1, 0]]), \
             ([2, 1], [[1], [2], [0, 1], [1, 1], [2, 0]]), \
             ([2, 1], [[1], [2], [0, 1], [1, 1], [2, 0]]), \
             ([0, 1, 1], [[1], [1, 1], [0, 1], [0, 1], [0, 0, 1], [0, 1, 0]]), \
             ([1, 1, 1], [[1], [1, 1], [1, 1], [1, 1], [1, 0, 1], [1, 1, 0]]), \
             ([2, 0, 1], [[1], [0, 1], [2, 1], [2, 0], [0, 0, 1], [1, 0, 1], \
             [2, 0, 0]]), \
             ([2, 1, 0], [[0], [1, 0], [2, 0], [2, 1], [0, 1, 0], [1, 1, 0], \
             [2, 0, 0]])])"
        );
        // At the minimum length nothing is removed, nor below it.
        let full = sequence(vec![integer(0, 1), integer(0, 2)], 2);
        assert_eq!(
            tree(&full, 2),
            "([1, 2], [([0, 2], [[0, 0], [0, 1]]), ([1, 0], [[0, 0]]), \
             ([1, 1], [[0, 1]])])"
        );
        assert_eq!(
            tree(&sequence(vec![integer(0, 1)], 5), 2),
            "([1], [([0], [])])"
        );
    }

    #[test]
    fn tuple_trees_match_minigun_py_to_depth_two() {
        assert_eq!(
            tree(&tuple((integer(0, 2), boolean(true))), 2),
            "((2, true), [((0, true), [(0, false)]), ((1, true), [(1, false)]), \
             ((2, false), [(0, false), (1, false)])])"
        );
    }

    #[test]
    fn filter_keeps_only_nodes_satisfying_the_predicate() {
        assert!(filter(integer(0, 7), |x| x % 2 == 0).is_none());
        let evens = filter(integer(0, 8), |x| x % 2 == 0).unwrap();
        assert_eq!(heads(&evens), [0, 4, 6]);
        let (minimum, _) = first_failing(evens, |&x| x >= 3);
        assert_eq!(minimum, 4);
    }

    #[test]
    fn map_prepend_append_and_singleton_shape_dissections() {
        let doubled = integer(0, 4).map(|x| x * 2);
        assert_eq!(doubled.head, 8);
        assert_eq!(heads(&doubled), [0, 4, 6]);
        assert_eq!(heads(&singleton(1)), Vec::<i32>::new());
        assert_eq!(heads(&prepend(5, singleton(3))), [3]);
        let appended = append(integer(0, 2), 9);
        assert_eq!(appended.head, 2);
        assert_eq!(heads(&appended), [0, 1, 9]);
    }

    /// Alternatives of float shrink trees, from minigun-py's
    /// `shrink.floating`; the port matched it bit for bit on depth-2
    /// trees of eleven cases, these among them.
    #[test]
    #[allow(clippy::unreadable_literal)]
    fn float_alternatives_follow_minigun_py() {
        let cases: [(f64, f64, &[f64]); 5] = [
            (
                -5.0,
                3.25,
                &[
                    -5.0,
                    3.0,
                    3.125,
                    3.1875,
                    3.21875,
                    3.234375,
                    3.242_187_5,
                    3.246_093_75,
                ],
            ),
            (0.0, f64::INFINITY, &[0.0]),
            (1.0, -0.5, &[1.0, 0.0, -0.25]),
            (0.0, -0.0, &[]),
            (
                2.5,
                1000.0,
                &[2.5, 501.25, 750.625, 875.3125, 937.656_25, 968.828_125],
            ),
        ];
        for (target, value, expected) in cases {
            let alternatives = heads(&floating(target, value));
            assert_eq!(
                &alternatives[..expected.len()],
                expected,
                "{target} toward {value}"
            );
        }
        // The truncation of -0.5 is +0.0, as in Python.
        assert!(heads(&floating(1.0f64, -0.5))[1].is_sign_positive());
        // The halving stops one part in a billion from the value.
        let last = *heads(&floating(2.5, 1000.0)).last().unwrap();
        assert_eq!(last, 999.999_998_142_011_5);
        assert_eq!(heads(&floating(2.5, 1000.0)).len(), 30);
    }

    #[test]
    fn float_alternatives_enforce_truncation_and_side_guards() {
        // target=5.0, value=2.5: trunc(2.5)=2.0 is farther from 5.0 than 2.5,
        // so 2.0 must NOT be offered; halving goes 5.0, then midpoint 3.75.
        let lt = heads(&floating(5.0f64, 2.5));
        assert_eq!(&lt[..2], &[5.0, 3.75]);
        assert!(!lt.contains(&2.0));

        // target=1.0, value=1.5: trunc(1.5)=1.0 == target, so 1.0 appears once.
        let eq_target = heads(&floating(1.0f64, 1.5));
        assert_eq!(
            eq_target
                .iter()
                .filter(|&&x| x.to_bits() == 1.0f64.to_bits())
                .count(),
            1
        );
        assert_eq!(&eq_target[..2], &[1.0, 1.25]);

        // target=-2.0, value=0.5: trunc(0.5)=0.0 is strictly between -2.0 and
        // 0.5, so 0.0 IS offered after -2.0.
        let cross_zero = heads(&floating(-2.0f64, 0.5));
        assert_eq!(&cross_zero[..3], &[-2.0, 0.0, 0.25]);

        // target=0.5, value=-0.5: trunc(-0.5)=+0.0 is strictly between 0.5 and
        // -0.5, so 0.0 IS offered after 0.5.
        let cross_neg = heads(&floating(0.5f64, -0.5));
        assert_eq!(&cross_neg[..3], &[0.5, 0.0, -0.25]);

        // target=0.5, value=0.25: trunc(0.25)=0.0 is on the same side of 0.5
        // but farther from 0.5 than 0.25 (0.5 > 0.25), so 0.0 is NOT offered.
        let farther = heads(&floating(0.5f64, 0.25));
        assert_eq!(&farther[..2], &[0.5, 0.375]);
        assert!(!farther.contains(&0.0));

        // Tiny sub-resolution delta stops immediately after target.
        let tiny = heads(&floating(1.0f64, 1.0 + 1e-12));
        assert_eq!(tiny, [1.0]);

        // Subnormal value where (value - previous)/2 rounds to 0 stops cleanly.
        let subnormal = heads(&floating(0.0f64, f64::from_bits(1)));
        assert_eq!(subnormal, [0.0]);
    }

    /// String trees from minigun-py's `shrink.string`.
    #[test]
    fn string_alternatives_follow_minigun_py() {
        let heads_of = |value: &str, min_length| -> Vec<String> {
            heads(&super::string(value.to_string(), min_length))
        };
        assert_eq!(heads_of("abc", 1), ["c", "bc", "ac", "ab"]);
        assert_eq!(
            heads_of("h\u{e9}llo", 0),
            [
                "",
                "llo",
                "h\u{e9}o",
                "\u{e9}llo",
                "hllo",
                "h\u{e9}lo",
                "h\u{e9}lo",
                "h\u{e9}ll"
            ]
        );
        let grand: Vec<Vec<String>> = super::string("abcd".to_string(), 2)
            .shrinks
            .iter()
            .map(|child| heads(&child))
            .collect();
        assert_eq!(
            grand,
            [
                vec![],
                vec![],
                vec!["cd", "bd", "bc"],
                vec!["cd", "ad", "ac"],
                vec!["bd", "ad", "ab"],
                vec!["bc", "ac", "ab"],
            ]
        );
    }

    mod inline_equivalence {
        use super::super::*;
        use crate::check_with_seed;
        use crate::generate::{self, DEFAULT_ALPHABET};
        use crate::specify::{conj, prop};
        use crate::testing::first_failing;

        fn ref_integer<T: Integer>(target: T, value: T) -> Dissection<T> {
            fn node<T: Integer>(
                target: u128,
                bound: u128,
                value: u128,
                from_target: bool,
            ) -> Dissection<T> {
                let target_pending = from_target && value != target;
                if !target_pending && halfway(bound, value) == bound {
                    return singleton(T::from_offset(value));
                }
                let shrinks = Stream::new(move || {
                    let mut target_pending = target_pending;
                    let mut previous = bound;
                    std::iter::from_fn(move || {
                        if target_pending {
                            target_pending = false;
                            return Some(singleton(T::from_offset(target)));
                        }
                        let candidate = halfway(previous, value);
                        if candidate == previous {
                            return None;
                        }
                        let child = node(target, previous, candidate, false);
                        previous = candidate;
                        Some(child)
                    })
                });
                Dissection::new(T::from_offset(value), shrinks)
            }
            let target = target.to_offset();
            node(target, target, value.to_offset(), true)
        }

        #[allow(clippy::float_cmp)]
        fn ref_floating<F: Float>(target: F, value: F) -> Dissection<F> {
            fn node<F: Float>(
                target: F,
                bound: F,
                value: F,
                from_target: bool,
            ) -> Dissection<F> {
                let shrinks = Stream::new(move || {
                    let mut children: Box<dyn Iterator<Item = Dissection<F>>> =
                        Box::new(std::iter::empty());
                    if value == target {
                        return children;
                    }
                    if !value.is_finite() {
                        return Box::new(std::iter::once(singleton(target)));
                    }
                    if from_target {
                        children = Box::new(std::iter::once(singleton(target)));
                    }
                    let mut previous = bound;
                    let truncated = value.trunc() + F::ZERO;
                    if truncated != value
                        && same_side(target, truncated, value)
                        && closer(target, truncated, value)
                        && closer(target, bound, truncated)
                    {
                        let child = node(target, bound, truncated, false);
                        children =
                            Box::new(children.chain(std::iter::once(child)));
                        previous = truncated;
                    }
                    let halving = std::iter::from_fn(move || {
                        let candidate = previous + (value - previous) / F::TWO;
                        if candidate == previous
                            || !closer(target, candidate, value)
                            || is_close(candidate, value)
                        {
                            return None;
                        }
                        let child = node(target, previous, candidate, false);
                        previous = candidate;
                        Some(child)
                    });
                    Box::new(children.chain(halving))
                });
                Dissection::new(value, shrinks)
            }
            node(target, target, value, true)
        }

        fn ref_boolean(value: bool) -> Dissection<bool> {
            if value {
                prepend(true, singleton(false))
            } else {
                singleton(false)
            }
        }

        fn ref_string(value: String, min_length: usize) -> Dissection<String> {
            if value.len() <= min_length {
                return singleton(value);
            }
            let parent: Rc<str> = Rc::from(value.as_str());
            let shrinks = Stream::new(move || {
                let chars: Rc<[char]> = parent.chars().collect();
                let removable = chars.len().saturating_sub(min_length);
                chunk_removals(chars.len(), removable).map(
                    move |(start, end)| {
                        let shrunk: String = chars[..start]
                            .iter()
                            .chain(&chars[end..])
                            .collect();
                        ref_string(shrunk, min_length)
                    },
                )
            });
            Dissection::new(value, shrinks)
        }

        fn same_tree<T: 'static>(
            a: &Dissection<T>,
            b: &Dissection<T>,
            depth: usize,
            max_children: usize,
            eq: &impl Fn(&T, &T) -> bool,
        ) -> bool {
            if !eq(&a.head, &b.head) {
                return false;
            }
            if depth == 0 {
                return true;
            }
            let ac: Vec<_> = a.shrinks.iter().take(max_children).collect();
            let bc: Vec<_> = b.shrinks.iter().take(max_children).collect();
            if ac.len() != bc.len() {
                return false;
            }
            // Re-traverse once to verify Stream re-traversability.
            let ac2: Vec<_> = a.shrinks.iter().take(max_children).collect();
            if ac.len() != ac2.len()
                || !ac.iter().zip(&ac2).all(|(x, y)| eq(&x.head, &y.head))
            {
                return false;
            }
            ac.iter()
                .zip(&bc)
                .all(|(x, y)| same_tree(x, y, depth - 1, max_children, eq))
        }

        fn assert_int_cases<T: Integer>(cases: &[(T, T)], full_depth: usize) {
            for &(target, value) in cases {
                let got = integer(target, value);
                let expected = ref_integer(target, value);
                assert!(
                    same_tree(&got, &expected, full_depth, 32, &|a, b| a == b),
                    "integer mismatch for target={target:?} value={value:?}"
                );
            }
        }

        #[test]
        fn integer_shrink_matches_reference_across_widths_and_bounds() {
            assert_int_cases::<u8>(
                &[(0, 0), (0, 1), (0, 255), (255, 0), (127, 128), (200, 13)],
                12,
            );
            assert_int_cases::<i8>(
                &[
                    (0, 0),
                    (0, i8::MIN),
                    (0, i8::MAX),
                    (i8::MIN, i8::MAX),
                    (i8::MAX, i8::MIN),
                    (-1, 1),
                ],
                12,
            );
            assert_int_cases::<u64>(
                &[
                    (0, 0),
                    (0, 1),
                    (0, u64::MAX),
                    (u64::MAX, 0),
                    (u64::MAX - 1, u64::MAX),
                    (1 << 63, (1 << 63) - 1),
                ],
                3,
            );
            assert_int_cases::<i64>(
                &[
                    (0, 0),
                    (0, i64::MIN),
                    (0, i64::MAX),
                    (i64::MIN, i64::MAX),
                    (i64::MAX, i64::MIN),
                    (-1, 0),
                ],
                3,
            );
            assert_int_cases::<usize>(
                &[(0, 0), (0, usize::MAX), (usize::MAX, 0)],
                3,
            );
            assert_int_cases::<isize>(
                &[(0, isize::MIN), (isize::MIN, isize::MAX)],
                3,
            );
            assert_int_cases::<u128>(
                &[(0, 0), (0, u128::MAX), (u128::MAX, 0)],
                2,
            );
            assert_int_cases::<i128>(
                &[
                    (0, i128::MIN),
                    (0, i128::MAX),
                    (i128::MIN, i128::MAX),
                    (i128::MAX, i128::MIN),
                ],
                2,
            );
        }

        #[test]
        fn integer_shrink_random_matches_reference() {
            let spec = conj([
                prop(
                    "i64 shrink tree and bisection equal reference",
                    generate::tuples((
                        generate::ints::<i64>(),
                        generate::ints::<i64>(),
                    )),
                    |(t, v)| {
                        same_tree(
                            &integer(t, v),
                            &ref_integer(t, v),
                            3,
                            12,
                            &|a, b| a == b,
                        ) && first_failing(integer(t, v), |&x| x == v)
                            == first_failing(ref_integer(t, v), |&x| x == v)
                    },
                )
                .attempts(80)
                .into(),
                prop(
                    "u64 shrink tree and bisection equal reference",
                    generate::tuples((
                        generate::ints::<u64>(),
                        generate::ints::<u64>(),
                    )),
                    |(t, v)| {
                        same_tree(
                            &integer(t, v),
                            &ref_integer(t, v),
                            3,
                            12,
                            &|a, b| a == b,
                        ) && first_failing(integer(t, v), |&x| x == v)
                            == first_failing(ref_integer(t, v), |&x| x == v)
                    },
                )
                .attempts(80)
                .into(),
                prop(
                    "i16 shrink tree equals reference",
                    generate::tuples((
                        generate::ints::<i16>(),
                        generate::ints::<i16>(),
                    )),
                    |(t, v)| {
                        same_tree(
                            &integer(t, v),
                            &ref_integer(t, v),
                            3,
                            12,
                            &|a, b| a == b,
                        )
                    },
                )
                .attempts(60)
                .into(),
                prop(
                    "i128 shrink tree equals reference",
                    generate::tuples((
                        generate::ints::<i128>(),
                        generate::ints::<i128>(),
                    )),
                    |(t, v)| {
                        same_tree(
                            &integer(t, v),
                            &ref_integer(t, v),
                            2,
                            10,
                            &|a, b| a == b,
                        )
                    },
                )
                .attempts(40)
                .into(),
            ]);
            check_with_seed(spec, 0x1111_0001);
        }

        #[test]
        fn float_shrink_matches_reference_bit_for_bit() {
            let f64_eq = |a: &f64, b: &f64| a.to_bits() == b.to_bits();
            let f32_eq = |a: &f32, b: &f32| a.to_bits() == b.to_bits();

            let f64_cases = [
                (0.0, 0.0),
                (0.0, -0.0),
                (-0.0, 0.0),
                (0.0, f64::INFINITY),
                (0.0, f64::NEG_INFINITY),
                (1.5, f64::NAN),
                (1.5, f64::from_bits(0x7ff8_0000_1234_5678)),
                (f64::NAN, 1.0),
                (0.0, f64::from_bits(1)),
                (0.0, f64::MIN_POSITIVE),
                (-5.0, 3.25),
                (1.0, -0.5),
                (5.0, 2.5),
                (2.5, 1000.0),
                (1.0, 1.0 + 1e-12),
                (-1e300, 1e300),
            ];
            for (t, v) in f64_cases {
                assert!(
                    same_tree(
                        &floating(t, v),
                        &ref_floating(t, v),
                        3,
                        16,
                        &f64_eq
                    ),
                    "f64 mismatch for target={t:?} ({:#x}) value={v:?} ({:#x})",
                    t.to_bits(),
                    v.to_bits()
                );
            }

            let f32_cases = [
                (0.0f32, 0.0),
                (0.0, -0.0),
                (-0.0, 0.0),
                (0.0, f32::INFINITY),
                (0.0, f32::NEG_INFINITY),
                (1.5, f32::NAN),
                (1.5, f32::from_bits(0x7fc0_1234)),
                (0.0, f32::from_bits(1)),
                (0.0, f32::MIN_POSITIVE),
                (-5.0, 3.25),
                (1.0, -0.5),
                (2.5, 1000.0),
                (-1e35, 1e35),
            ];
            for (t, v) in f32_cases {
                assert!(
                    same_tree(
                        &floating(t, v),
                        &ref_floating(t, v),
                        3,
                        16,
                        &f32_eq
                    ),
                    "f32 mismatch for target={t:?} ({:#x}) value={v:?} ({:#x})",
                    t.to_bits(),
                    v.to_bits()
                );
            }
        }

        #[test]
        fn float_shrink_random_matches_reference() {
            let f64_eq = |a: &f64, b: &f64| a.to_bits() == b.to_bits();
            let f32_eq = |a: &f32, b: &f32| a.to_bits() == b.to_bits();
            let spec = conj([
                prop(
                    "f64 shrink tree equals reference bit-for-bit",
                    generate::tuples((
                        generate::floats::<f64>(),
                        generate::floats::<f64>(),
                    )),
                    move |(t, v)| {
                        same_tree(
                            &floating(t, v),
                            &ref_floating(t, v),
                            2,
                            12,
                            &f64_eq,
                        )
                    },
                )
                .attempts(80)
                .into(),
                prop(
                    "f32 shrink tree equals reference bit-for-bit",
                    generate::tuples((
                        generate::floats::<f32>(),
                        generate::floats::<f32>(),
                    )),
                    move |(t, v)| {
                        same_tree(
                            &floating(t, v),
                            &ref_floating(t, v),
                            2,
                            12,
                            &f32_eq,
                        )
                    },
                )
                .attempts(80)
                .into(),
            ]);
            check_with_seed(spec, 0x1111_0002);
        }

        #[test]
        fn boolean_and_string_shrink_match_reference() {
            for b in [false, true] {
                assert!(same_tree(
                    &boolean(b),
                    &ref_boolean(b),
                    4,
                    16,
                    &|x, y| x == y
                ));
            }

            // Explicit edge cases: byte lengths 22/23 (inline boundary),
            // min_length 255/256, and multi-byte len > min_length >= chars.count().
            let long_260 = "a".repeat(260);
            let cases: Vec<(&str, usize)> = vec![
                ("", 0),
                ("a", 0),
                ("a", 1),
                ("\u{e9}", 1), // 2 bytes, 1 char, min_length=1
                ("h\u{e9}llo", 0),
                ("h\u{e9}llo", 4),
                ("h\u{e9}llo", 5),
                ("abcdefghijklmnopqrstuv", 0), // 22 bytes
                ("abcdefghijklmnopqrstuvw", 0), // 23 bytes
                ("abcdefghijklmnopqrstuv", 22), // 22 bytes, min=22
                ("abcdefghijklmnopqrstuv", 21), // 22 bytes, min=21
                ("\u{1f600}\u{1f601}\u{1f602}\u{1f603}\u{1f604}ab", 1), // 22 bytes
                ("\u{1f600}\u{1f601}\u{1f602}\u{1f603}\u{1f604}abc", 1), // 23 bytes
                (&long_260, 255),
                (&long_260, 256),
            ];
            for (s, min_len) in cases {
                assert!(
                    same_tree(
                        &string(s.to_string(), min_len),
                        &ref_string(s.to_string(), min_len),
                        2,
                        16,
                        &|a, b| a == b,
                    ),
                    "string mismatch for {s:?} min_length={min_len}"
                );
            }

            let spec = prop(
                "string shrink tree equals reference",
                generate::tuples((
                    generate::bounded_strings(0, 36, DEFAULT_ALPHABET),
                    generate::int_range(0usize, 10),
                )),
                |(s, min_len)| {
                    same_tree(
                        &string(s.clone(), min_len),
                        &ref_string(s, min_len),
                        2,
                        12,
                        &|a, b| a == b,
                    )
                },
            )
            .attempts(60);
            check_with_seed(spec, 0x1111_0003);
        }
    }

    mod combinator_equivalence {
        use super::super::*;
        use crate::check_with_seed;
        use crate::generate::{self, DEFAULT_ALPHABET};
        use crate::specify::{conj, prop};
        use crate::testing::first_failing;
        use std::cell::Cell;

        fn ref_sequence<T: Clone + 'static>(
            elements: Vec<Dissection<T>>,
            min_length: usize,
        ) -> Dissection<Vec<T>> {
            fn node<T: Clone + 'static>(
                elements: Rc<Vec<Dissection<T>>>,
                min_length: usize,
            ) -> Dissection<Vec<T>> {
                let head = elements.iter().map(|e| e.head.clone()).collect();
                if elements.len() <= min_length
                    && elements.iter().all(|e| e.shrinks.is_known_empty())
                {
                    return Dissection::new(head, Stream::empty());
                }
                let shrinks = Stream::new(move || {
                    let length = elements.len();
                    let removable = length.saturating_sub(min_length);
                    let removing = Rc::clone(&elements);
                    let removals = chunk_removals(length, removable).map(
                        move |(start, end)| {
                            let mut shorter =
                                Vec::with_capacity(length - (end - start));
                            shorter.extend_from_slice(&removing[..start]);
                            shorter.extend_from_slice(&removing[end..]);
                            node(Rc::new(shorter), min_length)
                        },
                    );
                    let replacing = Rc::clone(&elements);
                    let replacements = (0..length).flat_map(move |index| {
                        let children = replacing[index].shrinks.iter();
                        let current = Rc::clone(&replacing);
                        children.map(move |child| {
                            let mut replaced = (*current).clone();
                            replaced[index] = child;
                            node(Rc::new(replaced), min_length)
                        })
                    });
                    removals.chain(replacements)
                });
                Dissection::new(head, shrinks)
            }
            node(Rc::new(elements), min_length)
        }

        fn ref_braid<T: Clone + 'static>(
            elements: Vec<Dissection<T>>,
        ) -> Dissection<Vec<T>> {
            fn node<T: Clone + 'static>(
                elements: &Rc<Vec<Dissection<T>>>,
            ) -> Dissection<Vec<T>> {
                let head = elements.iter().map(|e| e.head.clone()).collect();
                let dimensions = (0..elements.len())
                    .map(|index| {
                        let current = Rc::clone(elements);
                        Stream::new(move || {
                            let children = current[index].shrinks.iter();
                            let current = Rc::clone(&current);
                            children.map(move |child| {
                                let mut replaced = (*current).clone();
                                replaced[index] = child;
                                node(&Rc::new(replaced))
                            })
                        })
                    })
                    .collect();
                Dissection::new(head, Stream::braid(dimensions))
            }
            node(&Rc::new(elements))
        }

        fn ref_pair<A: Clone + 'static, B: Clone + 'static>(
            a: Dissection<A>,
            b: Dissection<B>,
            braid: bool,
        ) -> Dissection<(A, B)> {
            fn node<A: Clone + 'static, B: Clone + 'static>(
                pair: &Rc<(Dissection<A>, Dissection<B>)>,
                braid: bool,
            ) -> Dissection<(A, B)> {
                let head = (pair.0.head.clone(), pair.1.head.clone());
                let d0 = {
                    let pair = Rc::clone(pair);
                    Stream::new(move || {
                        let children = pair.0.shrinks.iter();
                        let pair = Rc::clone(&pair);
                        children.map(move |c| {
                            node(&Rc::new((c, pair.1.clone())), braid)
                        })
                    })
                };
                let d1 = {
                    let pair = Rc::clone(pair);
                    Stream::new(move || {
                        let children = pair.1.shrinks.iter();
                        let pair = Rc::clone(&pair);
                        children.map(move |c| {
                            node(&Rc::new((pair.0.clone(), c)), braid)
                        })
                    })
                };
                let shrinks = if braid {
                    Stream::braid(vec![d0, d1])
                } else {
                    Stream::concat(vec![d0, d1])
                };
                Dissection::new(head, shrinks)
            }
            node(&Rc::new((a, b)), braid)
        }

        fn ref_long_string(
            value: String,
            min_length: usize,
        ) -> Dissection<String> {
            if value.len() <= min_length {
                return singleton(value);
            }
            let parent: Rc<str> = Rc::from(value.as_str());
            let shrinks = Stream::new(move || {
                let chars: Rc<[char]> = parent.chars().collect();
                let removable = chars.len().saturating_sub(min_length);
                chunk_removals(chars.len(), removable).map(
                    move |(start, end)| {
                        let shrunk: String = chars[..start]
                            .iter()
                            .chain(&chars[end..])
                            .collect();
                        ref_long_string(shrunk, min_length)
                    },
                )
            });
            Dissection::new(value, shrinks)
        }

        fn same_tree<T: PartialEq + 'static>(
            a: &Dissection<T>,
            b: &Dissection<T>,
            depth: usize,
            max_children: usize,
        ) -> bool {
            if a.head != b.head {
                return false;
            }
            if depth == 0 {
                return true;
            }
            let ac: Vec<_> = a.shrinks.iter().take(max_children).collect();
            let bc: Vec<_> = b.shrinks.iter().take(max_children).collect();
            if ac.len() != bc.len() {
                return false;
            }
            ac.iter()
                .zip(&bc)
                .all(|(x, y)| same_tree(x, y, depth - 1, max_children))
        }

        #[test]
        fn sequence_and_braid_match_reference() {
            let spec = conj([
                prop(
                    "sequence shrink tree and convergence equal reference",
                    generate::tuples((
                        generate::bounded_vecs(
                            0,
                            12,
                            generate::int_range(0u8, 20),
                        ),
                        generate::int_range(0usize, 5),
                    )),
                    |(xs, min_len)| {
                        let ds1: Vec<_> =
                            xs.iter().map(|&v| integer(0u8, v)).collect();
                        let ds2 = ds1.clone();
                        let got = sequence(ds1, min_len);
                        let expected = ref_sequence(ds2, min_len);
                        let needle = xs.get(xs.len() / 2).copied().unwrap_or(0);
                        same_tree(&got, &expected, 2, 16)
                            && first_failing(got, |v| v.contains(&needle))
                                == first_failing(expected, |v| {
                                    v.contains(&needle)
                                })
                    },
                )
                .attempts(60)
                .into(),
                prop(
                    "braid shrink tree equals reference",
                    generate::bounded_vecs(0, 6, generate::int_range(0u8, 12)),
                    |xs| {
                        let ds1: Vec<_> =
                            xs.iter().map(|&v| integer(0u8, v)).collect();
                        let ds2 = ds1.clone();
                        same_tree(&braid(ds1), &ref_braid(ds2), 2, 16)
                    },
                )
                .attempts(60)
                .into(),
            ]);
            check_with_seed(spec, 0x2222_0001);
        }

        #[test]
        fn tuple_product_laziness_mixed_empty_and_arity_twelve() {
            // Mixed known-empty components & random pairs.
            let spec = prop(
                "tuple and product match reference on pairs",
                generate::tuples((
                    generate::int_range(0u8, 16),
                    generate::int_range(0u8, 16),
                )),
                |(x, y)| {
                    let t_got = tuple((integer(0u8, x), integer(0u8, y)));
                    let t_ref =
                        ref_pair(integer(0u8, x), integer(0u8, y), false);
                    let p_got = product((integer(0u8, x), integer(0u8, y)));
                    let p_ref =
                        ref_pair(integer(0u8, x), integer(0u8, y), true);
                    same_tree(&t_got, &t_ref, 3, 16)
                        && same_tree(&p_got, &p_ref, 3, 16)
                },
            )
            .attempts(60);
            check_with_seed(spec, 0x2222_0002);

            // Laziness: tuple must not open component 1 before component 0 finishes,
            // and product (braid) must not open any component before first next().
            let opened0 = Rc::new(Cell::new(0));
            let opened1 = Rc::new(Cell::new(0));
            let make_d = |h: i32, c: &Rc<Cell<usize>>| {
                let c = Rc::clone(c);
                Dissection::new(
                    h,
                    Stream::new(move || {
                        c.set(c.get() + 1);
                        std::iter::once(singleton(0))
                    }),
                )
            };
            let t = tuple((make_d(1, &opened0), make_d(2, &opened1)));
            let mut it = t.shrinks.iter();
            assert_eq!(opened0.get(), 0);
            assert_eq!(opened1.get(), 0);
            assert_eq!(it.next().unwrap().head, (0, 2));
            assert_eq!(opened0.get(), 1);
            assert_eq!(opened1.get(), 0);
            assert_eq!(it.next().unwrap().head, (1, 0));
            assert_eq!(opened1.get(), 1);

            opened0.set(0);
            opened1.set(0);
            let p = product((make_d(1, &opened0), make_d(2, &opened1)));
            let mut pit = p.shrinks.iter();
            assert_eq!(opened0.get(), 0);
            assert_eq!(opened1.get(), 0);
            assert_eq!(pit.next().unwrap().head, (0, 2));
            assert_eq!(opened0.get(), 1);
            assert_eq!(opened1.get(), 1);

            // All-empty tuple has empty shrinks.
            let empty_t = tuple((singleton(1u8), singleton(2u8)));
            assert!(empty_t.shrinks.iter().next().is_none());

            // Arity 12 tuple and product produce exact first-level alternatives.
            let t12 = tuple((
                integer(0u8, 1),
                singleton(0u8),
                integer(0u8, 1),
                singleton(0u8),
                singleton(0u8),
                singleton(0u8),
                singleton(0u8),
                singleton(0u8),
                singleton(0u8),
                singleton(0u8),
                singleton(0u8),
                integer(0u8, 2),
            ));
            let t12_heads: Vec<_> =
                t12.shrinks.iter().map(|d| d.head).collect();
            assert_eq!(t12_heads.len(), 4);
            assert_eq!(t12_heads[0].0, 0);
            assert_eq!(t12_heads[1].2, 0);
            assert_eq!(t12_heads[2].11, 0);
            assert_eq!(t12_heads[3].11, 1);

            let p12 = product((
                integer(0u8, 2),
                singleton(0u8),
                integer(0u8, 1),
                singleton(0u8),
                singleton(0u8),
                singleton(0u8),
                singleton(0u8),
                singleton(0u8),
                singleton(0u8),
                singleton(0u8),
                singleton(0u8),
                integer(0u8, 2),
            ));
            let p12_heads: Vec<_> =
                p12.shrinks.iter().map(|d| d.head).collect();
            assert_eq!(p12_heads.len(), 5);
            // Round-robin: first from dim 0 (0), dim 2 (0), dim 11 (0), then second from dim 0 (1), dim 11 (1).
            assert_eq!(p12_heads[0].0, 0);
            assert_eq!(p12_heads[1].2, 0);
            assert_eq!(p12_heads[2].11, 0);
            assert_eq!(p12_heads[3].0, 1);
            assert_eq!(p12_heads[4].11, 1);
        }

        #[test]
        fn long_ascii_and_unicode_strings_match_reference() {
            let unicode = "αβγδεζηθικλμνξοπρστυφχψωé😀🎉🔥🚀🦀".to_string();
            for min_len in [0, 1, 5, 29, 30, 31] {
                let got = string(unicode.clone(), min_len);
                let expected = ref_long_string(unicode.clone(), min_len);
                assert!(same_tree(&got, &expected, 2, 24));
                assert_eq!(
                    first_failing(got, |s| s.contains('é')),
                    first_failing(expected, |s| s.contains('é'))
                );
            }

            let spec = prop(
                "long string shrink matches reference",
                generate::tuples((
                    generate::bounded_strings(20, 64, DEFAULT_ALPHABET),
                    generate::int_range(0usize, 8),
                )),
                |(s, min_len)| {
                    same_tree(
                        &string(s.clone(), min_len),
                        &ref_long_string(s, min_len),
                        2,
                        16,
                    )
                },
            )
            .attempts(40);
            check_with_seed(spec, 0x2222_0003);
        }

        #[test]
        fn map_filter_unfold_and_options_match_reference() {
            let calls = Rc::new(Cell::new(0));
            let c = Rc::clone(&calls);
            let trim: Trimmer<i32> = Rc::new(move |&n| {
                c.set(c.get() + 1);
                if n > 0 {
                    Stream::singleton(n - 1)
                } else {
                    Stream::empty()
                }
            });
            let u = unfold(3, &[trim]);
            let mut it = u.shrinks.iter();
            assert_eq!(calls.get(), 0);
            assert_eq!(it.next().unwrap().head, 2);
            assert_eq!(calls.get(), 1);

            let spec = prop(
                "map and filter preserve shrink trees",
                generate::int_range(0i32, 100),
                |n| {
                    let mapped = integer(0, n).map(|x| x.wrapping_mul(3));
                    let expected_heads: Vec<_> = integer(0, n)
                        .shrinks
                        .iter()
                        .map(|c| c.head.wrapping_mul(3))
                        .collect();
                    let got_heads: Vec<_> =
                        mapped.shrinks.iter().map(|c| c.head).collect();
                    let filtered_ok = filter(integer(0, n * 2), |x| x % 2 == 0)
                        .is_some_and(|d| {
                            d.shrinks.iter().all(|c| c.head % 2 == 0)
                        });
                    got_heads == expected_heads && filtered_ok
                },
            )
            .attempts(60);
            check_with_seed(spec, 0x2222_0004);
        }
    }
}
