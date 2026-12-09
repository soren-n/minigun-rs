//! Property specification and evaluation.
//!
//! A specification is a tree: properties at the leaves, composed with
//! conjunction and negation. [`prop`] turns a law and a generator of its
//! arguments into a property; [`conj!`](crate::conj!) and [`neg`] compose
//! them. [`evaluate`] runs every property in the tree, reports each
//! [`Outcome`], and computes the truth of the tree from them.
//!
//! Each property draws from its own random source, derived from the run
//! seed and the property's description, so a property's outcome depends
//! only on the seed and itself, never on what ran before it.
//!
//! A property whose law requires coverage with [`cover`](crate::cover)
//! and found no counterexample fails when its tested attempts show the
//! requirement unmet: when it lies above the upper bound of the Wilson
//! score interval at [`COVERAGE_Z`] of the label's share.
//!
//! A property can be given recorded draws to replay ([`Recorded`]): the
//! run seed and attempt index of failing draws from earlier runs, with
//! the text of what they drew. A property's draws depend only on the seed
//! and its description, so each is drawn again and evaluated before the
//! property's own attempts. One whose attempt now draws arguments with
//! other `Debug` text (maps and sets compared whatever their order) is
//! stale, and the property fails: usually a generator changed, but a
//! generator that is not deterministic, or a value whose `Debug` text
//! differs between runs (an address), is stale too.
//!
//! ```
//! use minigun::generate::{int_range, tuples, vecs};
//! use minigun::specify::{Spec, prop};
//!
//! fn spec() -> Spec {
//!     minigun::conj![
//!         prop(
//!             "length distributes over concatenation",
//!             tuples((vecs(int_range(0, 9)), vecs(int_range(0, 9)))),
//!             |(xs, ys): (Vec<u8>, Vec<u8>)| {
//!                 [&xs[..], &ys[..]].concat().len() == xs.len() + ys.len()
//!             },
//!         ),
//!         prop("reverse is involutive", vecs(int_range(0, 9)), |xs: Vec<u8>| {
//!             let mut ys = xs.clone();
//!             ys.reverse();
//!             ys.reverse();
//!             assert_eq!(ys, xs);
//!         }),
//!     ]
//! }
//! # assert_eq!(minigun::specify::collect(&spec()).len(), 2);
//! ```

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Debug};
use std::future::Future;
use std::pin::pin;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll, Wake, Waker};
use std::thread;
use std::time::{Duration, Instant};

use crate::cardinality::Cardinality;
use crate::generate::{EXAMPLE_DRAWS_PER_VALUE, Generator};
use crate::rng::Rng;
use crate::search::{
    self, Argument, CounterExample, Coverage, Failure, Replay, Search,
    SearchEvent, ShrinkOutcome, Verdict,
};

/// A specification: a tree of properties under negation and conjunction.
///
/// The three-variant algebra (`Prop`, `Neg`, `Conj`) is closed by design.
#[derive(Clone, Debug)]
pub enum Spec {
    /// A property.
    Prop(Prop),
    /// The negation of a specification: holds when its term fails.
    Neg(Box<Spec>),
    /// The conjunction of specifications: holds when every term holds.
    Conj(Vec<Spec>),
}

impl From<Prop> for Spec {
    fn from(prop: Prop) -> Spec {
        Spec::Prop(prop)
    }
}

/// Callback notified once recorded draws have been validated, receiving the
/// stale entries and the `(seed, attempt)` metadata of valid replays.
pub(crate) type ReplaysChecked<'a> =
    &'a mut dyn FnMut(&[Recorded], &[(u64, usize)]);

/// Explicit progress callback forwarded into [`search::search_with_progress`]
/// and [`search::shrink_from`].
pub(crate) type Progress<'a> = &'a mut dyn FnMut(SearchEvent<'_>);

/// The search a property runs, its law and generator erased.
trait Law {
    /// The search, after the replays of the `recorded` draws that still
    /// draw what they recorded, and the stale ones.
    #[allow(clippy::too_many_arguments)]
    fn search(
        &self,
        rng: &mut Rng,
        allowance: &Allowance,
        on_found: Option<&mut dyn FnMut(&CounterExample)>,
        replaying: (&str, &[Recorded]),
        on_replays_checked: Option<ReplaysChecked<'_>>,
        progress: Option<Progress<'_>>,
    ) -> (Search, Vec<Recorded>);

    /// Resume shrinking from `accepted_path` in the dissection drawn by
    /// `rng_state`, skipping the first `start_index` immediate children.
    #[allow(clippy::too_many_arguments)]
    fn shrink_from(
        &self,
        rng_state: [u64; 4],
        accepted_path: &[usize],
        start_index: usize,
        expected_failure: &Failure,
        deadline: Option<Instant>,
        on_node: &mut dyn FnMut(&str, &[Argument]),
        progress: Option<Progress<'_>>,
    ) -> ShrinkOutcome;

    /// The arguments of one draw from `rng`, or `None` when the
    /// generator discards it.
    fn draw(&self, rng: &mut Rng) -> Option<Example>;

    /// The text of what attempt `attempt` of a run seeded with `seed`
    /// drew, by parameter name, or `None` when it was discarded.
    fn drawn_at(
        &self,
        desc: &str,
        seed: u64,
        attempt: usize,
    ) -> Option<Vec<(String, String)>>;
}

struct TypedLaw<A, F> {
    generator: Generator<A>,
    law: F,
    /// Renders a counterexample's arguments by parameter name.
    render: Option<Rc<search::Render<A>>>,
}

impl<A, V, F> Law for TypedLaw<A, F>
where
    A: Clone + Debug + 'static,
    V: Verdict,
    F: Fn(A) -> V,
{
    fn search(
        &self,
        rng: &mut Rng,
        allowance: &Allowance,
        on_found: Option<&mut dyn FnMut(&CounterExample)>,
        (desc, recorded): (&str, &[Recorded]),
        on_replays_checked: Option<ReplaysChecked<'_>>,
        progress: Option<Progress<'_>>,
    ) -> (Search, Vec<Recorded>) {
        let mut replays = Vec::new();
        let mut replay_meta = Vec::new();
        let mut stale = Vec::new();
        for entry in recorded {
            match self.redraw_with_state(desc, entry.seed, entry.attempt) {
                Some((dissection, rng_state))
                    if same_drawn(
                        &self.drawn_text(&dissection.head),
                        &entry.drawn,
                    ) =>
                {
                    if on_replays_checked.is_some() {
                        replay_meta.push((entry.seed, entry.attempt));
                    }
                    replays.push(Replay {
                        seed: entry.seed,
                        attempt: entry.attempt,
                        dissection,
                        rng_state,
                    });
                }
                _ => stale.push(entry.clone()),
            }
        }
        if let Some(notify) = on_replays_checked {
            notify(&stale, &replay_meta);
        }
        let search = search::search_with_progress(
            rng,
            &self.law,
            &self.generator,
            allowance.max_attempts,
            (allowance.deadline, allowance.shrink_deadline),
            on_found,
            (self.render.as_deref(), replays),
            progress,
        );
        (search, stale)
    }

    fn shrink_from(
        &self,
        rng_state: [u64; 4],
        accepted_path: &[usize],
        start_index: usize,
        expected_failure: &Failure,
        deadline: Option<Instant>,
        on_node: &mut dyn FnMut(&str, &[Argument]),
        progress: Option<Progress<'_>>,
    ) -> ShrinkOutcome {
        search::shrink_from(
            &self.law,
            &self.generator,
            self.render.as_deref(),
            rng_state,
            accepted_path,
            start_index,
            expected_failure,
            deadline,
            on_node,
            progress,
        )
    }

    fn drawn_at(
        &self,
        desc: &str,
        seed: u64,
        attempt: usize,
    ) -> Option<Vec<(String, String)>> {
        self.redraw_with_state(desc, seed, attempt)
            .map(|(dissection, _)| self.drawn_text(&dissection.head))
    }

    fn draw(&self, rng: &mut Rng) -> Option<Example> {
        let value = self.generator.sample(rng)?.head;
        Some(Example {
            args: format!("{value:?}"),
            arguments: self
                .render
                .as_ref()
                .map_or_else(Vec::new, |render| render(&value)),
        })
    }
}

/// Whether two drawn texts name the same parameters in the same order
/// with the same values, maps and sets compared whatever their order
/// (see [`layout::canonical`](crate::layout::canonical)).
fn same_drawn(a: &[(String, String)], b: &[(String, String)]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|((name_a, text_a), (name_b, text_b))| {
            name_a == name_b
                && (text_a == text_b
                    || crate::layout::canonical(text_a)
                        == crate::layout::canonical(text_b))
        })
}

impl<A: Clone + Debug + 'static, F> TypedLaw<A, F> {
    /// What attempt `attempt` of a run seeded with `seed` drew, together with
    /// the `Rng` state captured immediately before drawing that attempt, or
    /// `None` when it was discarded. The attempts of a run draw in sequence
    /// from the property's source, and the law never draws from it: the
    /// attempts before it are drawn and dropped.
    fn redraw_with_state(
        &self,
        desc: &str,
        seed: u64,
        attempt: usize,
    ) -> Option<(crate::shrink::Dissection<A>, [u64; 4])> {
        let mut source = property_rng(seed, desc);
        let mut drawn = None;
        let mut state = source.state();
        for _ in 0..=attempt {
            state = source.state();
            drawn = self.generator.sample(&mut source);
        }
        drawn.map(|dissection| (dissection, state))
    }
}

impl<A: Debug, F> TypedLaw<A, F> {
    /// The text of drawn arguments by parameter name, as a regressions
    /// file records them: `_0` for the one value of a property that does
    /// not name its arguments, none for the unit value.
    fn drawn_text(&self, value: &A) -> Vec<(String, String)> {
        match &self.render {
            Some(render) => render(value)
                .into_iter()
                .map(|argument| (argument.name, argument.value))
                .collect(),
            // No arguments, as the reports and the recorded arguments
            // show the unit value.
            None => match format!("{value:?}") {
                text if text == "()" => Vec::new(),
                text => vec![("_0".to_string(), text)],
            },
        }
    }
}

/// A property: a described law with a generator of its arguments.
#[derive(Clone)]
pub struct Prop {
    desc: String,
    attempts: Option<usize>,
    cardinality: Cardinality,
    law: Rc<dyn Law>,
}

impl Debug for Prop {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Prop")
            .field("desc", &self.desc)
            .field("attempts", &self.attempts)
            .field("cardinality", &self.cardinality)
            .finish_non_exhaustive()
    }
}

impl Prop {
    /// The text of what attempt `attempt` of a run seeded with `seed`
    /// drew, by parameter name, as a regressions file records it; `None`
    /// when the attempt was discarded.
    pub(crate) fn drawn_at(
        &self,
        seed: u64,
        attempt: usize,
    ) -> Option<Vec<(String, String)>> {
        self.law.drawn_at(&self.desc, seed, attempt)
    }

    /// The description; unique within a specification, and within a run.
    #[must_use]
    pub fn desc(&self) -> &str {
        &self.desc
    }

    /// The attempts the property declares, if any.
    #[must_use]
    pub fn declared_attempts(&self) -> Option<usize> {
        self.attempts
    }

    /// The cardinality of the property's argument domain.
    #[must_use]
    pub fn cardinality(&self) -> Cardinality {
        self.cardinality
    }

    /// The property, declaring the number of attempts it is worth.
    ///
    /// By default the attempts are derived from the size of the argument
    /// domain, which gives every property over an unbounded domain the
    /// same number; declare them for properties whose attempts are
    /// expensive or statistical. They are the attempt count of a run
    /// without a budget and of a budgeted run, where the property
    /// makes every attempt even past its share of the time; the other
    /// properties leave it one share of room.
    ///
    /// # Panics
    ///
    /// When `attempts` is zero.
    #[must_use]
    pub fn attempts(mut self, attempts: usize) -> Prop {
        assert!(attempts >= 1, "attempts requires attempts >= 1, got 0");
        self.attempts = Some(attempts);
        self
    }

    /// Resume shrinking from `accepted_path` in the dissection drawn by
    /// `rng_state`, skipping the first `start_index` immediate children.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn shrink_from(
        &self,
        rng_state: [u64; 4],
        accepted_path: &[usize],
        start_index: usize,
        expected_failure: &Failure,
        deadline: Option<Instant>,
        on_node: &mut dyn FnMut(&str, &[Argument]),
        progress: Option<Progress<'_>>,
    ) -> ShrinkOutcome {
        self.law.shrink_from(
            rng_state,
            accepted_path,
            start_index,
            expected_failure,
            deadline,
            on_node,
            progress,
        )
    }
}

/// A property described by `desc`: `law` holds on every argument drawn
/// from `generator`.
///
/// The law receives an owned argument, a clone of the drawn value; for
/// several arguments, draw a tuple with
/// [`tuples`](crate::generate::tuples) and destructure it. It returns a
/// [`Verdict`]: `bool`, `()` or `Result<(), E>`, and a panic is a
/// failure. A law should not rely on shared state that a panic could
/// leave half-updated (see [`crate::search`]).
#[must_use]
pub fn prop<A, V>(
    desc: impl Into<String>,
    generator: Generator<A>,
    law: impl Fn(A) -> V + 'static,
) -> Prop
where
    A: Clone + Debug + 'static,
    V: Verdict + 'static,
{
    Prop {
        desc: desc.into(),
        attempts: None,
        cardinality: generator.cardinality(),
        law: Rc::new(TypedLaw {
            generator,
            law,
            render: None,
        }),
    }
}

/// Waker that sets a per-call flag and unparks the thread running [`block_on`].
///
/// The `notified` flag isolates each [`block_on`] call from stale wakers of
/// previous calls and from nested [`block_on`] calls sharing the same thread's
/// park token.
struct ThreadWaker {
    thread: thread::Thread,
    notified: AtomicBool,
}

impl Wake for ThreadWaker {
    fn wake(self: Arc<Self>) {
        self.notified.store(true, Ordering::Release);
        self.thread.unpark();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.notified.store(true, Ordering::Release);
        self.thread.unpark();
    }
}

/// Drive `future` to completion on the current thread by parking it
/// between polls.
///
/// This is a minimal, runtime-agnostic executor backed only by
/// [`std::thread::park`]: it polls any future whose waker is signalled
/// from another thread or immediately ready, without requiring Tokio or
/// another async runtime. Futures that rely on a runtime's I/O reactor
/// or timer driver should instead be driven with [`async_prop_with`]
/// using that runtime's `block_on`.
///
/// ```
/// use minigun::block_on;
///
/// assert_eq!(block_on(async { 2 + 2 }), 4);
/// ```
pub fn block_on<F: Future>(future: F) -> F::Output {
    let signal = Arc::new(ThreadWaker {
        thread: thread::current(),
        notified: AtomicBool::new(false),
    });
    let waker = Waker::from(Arc::clone(&signal));
    let mut cx = Context::from_waker(&waker);
    let mut future = pin!(future);
    loop {
        match future.as_mut().poll(&mut cx) {
            Poll::Ready(output) => return output,
            Poll::Pending => {
                while !signal.notified.swap(false, Ordering::Acquire) {
                    thread::park();
                }
            }
        }
    }
}

/// A property described by `desc` whose `law` is async, driven by
/// [`block_on`].
///
/// Each attempt invokes `law` on the drawn argument and polls the
/// resulting future to completion on the current thread. Shrinking,
/// panics, [`assume`](crate::assume), [`cover`](crate::cover), and
/// replays behave identically to [`prop()`].
///
/// For laws that need an async runtime's reactor or timers (such as
/// Tokio or `smol`), use [`async_prop_with`] and pass the runtime's
/// `block_on`.
///
/// ```
/// use minigun::generate::int_range;
/// use minigun::{async_prop, check};
///
/// check(async_prop("non-negative square", int_range(-10, 10), |x: i32| async move {
///     x * x >= 0
/// }));
/// ```
#[must_use]
pub fn async_prop<A, Fut, V>(
    desc: impl Into<String>,
    generator: Generator<A>,
    law: impl Fn(A) -> Fut + 'static,
) -> Prop
where
    A: Clone + Debug + 'static,
    Fut: Future<Output = V>,
    V: Verdict + 'static,
{
    prop(desc, generator, move |arg| block_on(law(arg)))
}

/// A property described by `desc` whose `law` is async, driven by a
/// caller-supplied `runner` (for example `move |fut| handle.block_on(fut)`).
///
/// Separating the executor keeps minigun independent of any async
/// runtime while letting laws use Tokio, `smol`, `async-std`, or a
/// custom executor. Note that [`assume`](crate::assume),
/// [`discard`](crate::discard), [`label`](crate::label), and
/// [`cover`](crate::cover) record on the thread running the law (the
/// root future polled by `runner`, not tasks spawned onto other
/// threads).
///
/// ```
/// use minigun::generate::int_range;
/// use minigun::{async_prop_with, block_on, check};
///
/// check(async_prop_with(
///     "double is even",
///     int_range(-100, 100),
///     block_on,
///     |x: i32| async move { (x * 2) % 2 == 0 },
/// ));
/// ```
#[must_use]
pub fn async_prop_with<A, Fut, V>(
    desc: impl Into<String>,
    generator: Generator<A>,
    runner: impl Fn(Fut) -> V + 'static,
    law: impl Fn(A) -> Fut + 'static,
) -> Prop
where
    A: Clone + Debug + 'static,
    Fut: Future<Output = V>,
    V: Verdict + 'static,
{
    prop(desc, generator, move |arg| runner(law(arg)))
}

/// [`prop()`] with a renderer of the arguments by parameter name, for
/// [`#[prop]`](macro@crate::prop)'s expansion.
#[doc(hidden)]
pub fn named_prop<A, V>(
    desc: impl Into<String>,
    generator: Generator<A>,
    render: impl Fn(&A) -> Vec<search::Argument> + 'static,
    law: impl Fn(A) -> V + 'static,
) -> Prop
where
    A: Clone + Debug + 'static,
    V: Verdict + 'static,
{
    Prop {
        desc: desc.into(),
        attempts: None,
        cardinality: generator.cardinality(),
        law: Rc::new(TypedLaw {
            generator,
            law,
            render: Some(Rc::new(render)),
        }),
    }
}

/// The negation of a specification: holds when its term fails. A negated
/// property holds when a counterexample is found; a negated conjunction
/// holds when any of its terms, negated, holds.
#[must_use]
pub fn neg(spec: impl Into<Spec>) -> Spec {
    Spec::Neg(Box::new(spec.into()))
}

/// The conjunction of specifications: holds when every term holds. See
/// also [`conj!`](crate::conj!).
#[must_use]
pub fn conj(specs: impl IntoIterator<Item = Spec>) -> Spec {
    Spec::Conj(specs.into_iter().collect())
}

/// The conjunction of specifications or properties: holds when every
/// term holds. Individual items may carry attributes such as
/// `#[cfg(feature = "...")]`.
///
/// ```
/// use minigun::generate::bools;
/// use minigun::specify::{neg, prop};
///
/// let spec = minigun::conj![
///     prop("or is commutative", minigun::generate::tuples((bools(), bools())),
///         |(a, b): (bool, bool)| (a || b) == (b || a)),
///     neg(prop("not every bool is true", bools(), |b: bool| b)),
/// ];
/// # let _ = spec;
/// ```
#[macro_export]
macro_rules! conj {
    (@push $vec:ident; []) => {};
    (@push $vec:ident; [$($attrs:tt)*] #[$meta:meta] $($rest:tt)*) => {
        $crate::conj!(@push $vec; [$($attrs)* #[$meta]] $($rest)*);
    };
    (@push $vec:ident; [$($attrs:tt)*] $spec:expr $(, $($rest:tt)*)?) => {
        $($attrs)*
        $vec.push($crate::specify::Spec::from($spec));
        $crate::conj!(@push $vec; [] $($($rest)*)?);
    };
    () => {
        $crate::specify::conj(::core::iter::empty::<$crate::specify::Spec>())
    };
    ($($tokens:tt)+) => {{
        #[allow(unused_mut)]
        let mut __minigun_specs =
            ::std::vec::Vec::<$crate::specify::Spec>::new();
        $crate::conj!(@push __minigun_specs; [] $($tokens)+);
        $crate::specify::conj(__minigun_specs)
    }};
}

/// The properties of a specification in evaluation order.
#[must_use]
pub fn collect(spec: &Spec) -> Vec<&Prop> {
    leaves(spec).into_iter().map(|(prop, _)| prop).collect()
}

/// The properties of a specification in evaluation order, each with
/// whether it is evaluated under negation.
///
/// One of the runner's internals, public for tools built on minigun:
/// it may change in any 0.x release.
#[must_use]
pub fn leaves(spec: &Spec) -> Vec<(&Prop, bool)> {
    fn visit<'a>(
        spec: &'a Spec,
        negated: bool,
        out: &mut Vec<(&'a Prop, bool)>,
    ) {
        match spec {
            Spec::Prop(prop) => out.push((prop, negated)),
            Spec::Neg(term) => visit(term, !negated, out),
            Spec::Conj(terms) => {
                for term in terms {
                    visit(term, negated, out);
                }
            }
        }
    }
    let mut out = Vec::new();
    visit(spec, false, &mut out);
    out
}

/// The truth of a specification from whether each property held,
/// negation applied, as its outcome reports it.
///
/// Under negation a conjunction holds when any of its terms holds (De
/// Morgan), every term's outcome having already applied the negation.
///
/// One of the runner's internals, public for tools built on minigun:
/// it may change in any 0.x release.
#[must_use]
pub fn combine(spec: &Spec, holds: &impl Fn(&str) -> bool) -> bool {
    fn visit(
        spec: &Spec,
        negated: bool,
        holds: &impl Fn(&str) -> bool,
    ) -> bool {
        match spec {
            Spec::Prop(prop) => holds(&prop.desc),
            Spec::Neg(term) => visit(term, !negated, holds),
            Spec::Conj(terms) => {
                // Every term is visited; nothing short-circuits.
                let results: Vec<bool> = terms
                    .iter()
                    .map(|term| visit(term, negated, holds))
                    .collect();
                if negated {
                    results.into_iter().any(|held| held)
                } else {
                    results.into_iter().all(|held| held)
                }
            }
        }
    }
    visit(spec, false, holds)
}

/// The part of a specification made of the properties `keep` keeps.
///
/// Negations and conjunctions are kept around the kept properties, so
/// each is evaluated under the same negation as in the whole
/// specification; a conjunction holds or fails over its kept terms only.
/// `None` when no property is kept.
///
/// One of the runner's internals, public for tools built on minigun:
/// it may change in any 0.x release.
#[must_use]
pub fn select(spec: &Spec, keep: &impl Fn(&Prop) -> bool) -> Option<Spec> {
    match spec {
        Spec::Prop(prop) => keep(prop).then(|| spec.clone()),
        Spec::Neg(term) => {
            select(term, keep).map(|kept| Spec::Neg(Box::new(kept)))
        }
        Spec::Conj(terms) => {
            let kept: Vec<Spec> =
                terms.iter().filter_map(|term| select(term, keep)).collect();
            (!kept.is_empty()).then_some(Spec::Conj(kept))
        }
    }
}

/// A specification cannot be evaluated as written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpecificationError {
    message: String,
}

impl SpecificationError {
    pub(crate) fn new(message: impl Into<String>) -> SpecificationError {
        SpecificationError {
            message: message.into(),
        }
    }

    /// The reason the specification could not be evaluated.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for SpecificationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for SpecificationError {}

/// Check that every property of a specification has a description of its
/// own.
///
/// # Errors
///
/// A [`SpecificationError`] naming the first duplicate description.
///
/// One of the runner's internals, public for tools built on minigun:
/// it may change in any 0.x release.
pub fn check_unique(spec: &Spec) -> Result<(), SpecificationError> {
    let mut seen = BTreeSet::new();
    for prop in collect(spec) {
        if !seen.insert(prop.desc.as_str()) {
            return Err(SpecificationError::new(format!(
                "Duplicate property description \"{}\"; descriptions must be \
                 unique within a specification",
                prop.desc
            )));
        }
    }
    Ok(())
}

/// Fraction of attempts that may be discarded before a property fails for
/// not being tested.
pub const MAX_DISCARD_RATIO: f64 = 0.9;

/// What a property may spend: build it with [`Allowance::new`].
///
/// Fields may be added in any 0.x release, so it cannot be built field
/// by field outside minigun.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Allowance {
    /// The most attempts to make.
    pub max_attempts: usize,
    /// An instant after which no further attempt starts once the law has
    /// been evaluated [`MINIMUM_BASELINE`](crate::budget::MINIMUM_BASELINE)
    /// times, or `None`. Attempts continue past it until that many
    /// non-discarded evaluations have run, bounded by `max_attempts`.
    pub deadline: Option<Instant>,
    /// An instant after which no shrunk candidate of a counterexample is
    /// evaluated, or `None`.
    pub shrink_deadline: Option<Instant>,
}

/// The outcome of evaluating one property.
///
/// Plain data, so it can cross threads and be serialized. Fields may be
/// added in any 0.x release, so outside minigun it cannot be built field
/// by field: start from [`Outcome::new`] and set the fields.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Outcome {
    /// The property's description.
    pub desc: String,
    /// Whether the property was evaluated under negation.
    pub negated: bool,
    /// Whether the property held, negation applied.
    pub holds: bool,
    /// Wall-clock time spent.
    pub duration: Duration,
    /// Attempts performed, discards included.
    pub attempts: usize,
    /// Attempts whose arguments were rejected, by a filtered generator or
    /// by the law through [`assume`](crate::assume).
    pub discards: usize,
    /// The counterexample found, if any.
    pub counter_example: Option<CounterExample>,
    /// Why the property did not hold when the reason is not a
    /// counterexample: none found where one was expected, too many
    /// discards, or unmet coverage.
    pub error: Option<String>,
    /// Per label given with [`label`](crate::label) or
    /// [`cover`](crate::cover), the tested attempts that gave it.
    pub labels: BTreeMap<String, usize>,
    /// The requirements made with [`cover`](crate::cover), in the order
    /// they were first made.
    pub coverage: Vec<Coverage>,
    /// Recorded draws replayed before the attempts, counting only those
    /// on which the law was evaluated.
    pub replayed: usize,
    /// Recorded draws that no longer draw the arguments they drew when
    /// recorded, so a generator changed; they are not replayed, and the
    /// property does not hold.
    pub stale: Vec<Recorded>,
}

/// A failing draw recorded by an earlier run, for a property to replay
/// before its own attempts (see [`evaluate_recorded`]).
///
/// Fields may be added in any 0.x release: outside minigun, build one
/// with [`Recorded::new`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Recorded {
    /// The seed of the run that drew it.
    pub seed: u64,
    /// The zero-based index of the attempt that drew it.
    pub attempt: usize,
    /// The text of the arguments it drew, by parameter name in order
    /// (`_0` for a property that does not name them), which its replay
    /// must draw again.
    pub drawn: Vec<(String, String)>,
}

impl Recorded {
    /// The draw of attempt `attempt` in a run seeded with `seed`, which
    /// drew `drawn`.
    #[must_use]
    pub fn new(
        seed: u64,
        attempt: usize,
        drawn: Vec<(String, String)>,
    ) -> Recorded {
        Recorded {
            seed,
            attempt,
            drawn,
        }
    }
}

impl Allowance {
    /// At most `max_attempts` attempts, with no deadlines.
    #[must_use]
    pub fn new(max_attempts: usize) -> Allowance {
        Allowance {
            max_attempts,
            deadline: None,
            shrink_deadline: None,
        }
    }

    /// This allowance with `deadline` as its deadline.
    #[must_use]
    pub fn with_deadline(self, deadline: Instant) -> Allowance {
        Allowance {
            deadline: Some(deadline),
            ..self
        }
    }

    /// This allowance with `shrink_deadline` as its shrink deadline.
    #[must_use]
    pub fn with_shrink_deadline(self, shrink_deadline: Instant) -> Allowance {
        Allowance {
            shrink_deadline: Some(shrink_deadline),
            ..self
        }
    }
}

impl Outcome {
    /// The outcome of the property `desc`, holding or not: not negated,
    /// with no attempts, time, counterexample, error, labels or
    /// requirements: for a tool or a test that fills in the rest.
    #[must_use]
    pub fn new(desc: impl Into<String>, holds: bool) -> Outcome {
        Outcome {
            desc: desc.into(),
            negated: false,
            holds,
            duration: Duration::ZERO,
            attempts: 0,
            discards: 0,
            counter_example: None,
            error: None,
            labels: BTreeMap::new(),
            coverage: Vec::new(),
            replayed: 0,
            stale: Vec::new(),
        }
    }

    /// Attempts on which the law was evaluated.
    #[must_use]
    pub fn evaluations(&self) -> usize {
        self.attempts.saturating_sub(self.discards)
    }
}

/// The arguments of one attempt of a property, as text: what
/// [`first_arguments`] shows.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Example {
    /// The arguments as one value, rendered with `Debug` on one line.
    pub args: String,
    /// The arguments by parameter name; empty when the property does not
    /// name them, as one built with [`prop`].
    pub arguments: Vec<Argument>,
}

/// The arguments of the first `count` attempts of `prop` in a run seeded
/// with `seed` whose draws its generator keeps, for looking at what the
/// property is tested with, as minigun-py's `first_arguments`.
///
/// These are the arguments the run's attempts draw, in order, skipping
/// draws the generator discards; an attempt whose arguments the law
/// rejects with [`assume`](crate::assume) is included, since the law is
/// not evaluated.
///
/// ```
/// use minigun::generate::int_range;
/// use minigun::specify::{first_arguments, prop};
///
/// let small = prop("small", int_range(0, 9), |x: i32| x < 10);
/// let examples = first_arguments(&small, 42, 3).unwrap();
/// assert_eq!(examples.len(), 3);
/// assert!(examples.iter().all(|example| example.args.len() == 1));
/// ```
///
/// # Errors
///
/// A [`SpecificationError`] when the generator discards so many draws
/// that `count` arguments take more than
/// [`EXAMPLE_DRAWS_PER_VALUE`]` * count` draws.
pub fn first_arguments(
    prop: &Prop,
    seed: u64,
    count: usize,
) -> Result<Vec<Example>, SpecificationError> {
    let mut rng = property_rng(seed, &prop.desc);
    let draws = EXAMPLE_DRAWS_PER_VALUE.saturating_mul(count);
    let mut kept = Vec::with_capacity(count.min(1024));
    for _ in 0..draws {
        if kept.len() == count {
            break;
        }
        kept.extend(prop.law.draw(&mut rng));
    }
    if kept.len() < count {
        return Err(SpecificationError::new(format!(
            "The generators of \"{}\" discarded all but {} of {draws} draws; \
             {count} arguments were requested",
            prop.desc,
            kept.len()
        )));
    }
    Ok(kept)
}

/// The random source of the property described by `desc` in a run seeded
/// with `seed`: [`Rng::for_property`], which is stable.
///
/// One of the runner's internals, public for tools built on minigun:
/// it may change in any 0.x release.
#[must_use]
pub fn property_rng(seed: u64, desc: &str) -> Rng {
    Rng::for_property(seed, desc)
}

/// The z score of the coverage test: a requirement fails when the upper
/// bound of the Wilson score interval at this z lies below it. About six
/// standard deviations, so a property whose true fraction meets its
/// requirement fails on it in fewer than one run in a billion. The same
/// in minigun-py.
pub const COVERAGE_Z: f64 = 6.0;

/// The upper bound of the Wilson score interval, at [`COVERAGE_Z`], of
/// the fraction of draws in a class seen `hits` times in `evaluations`
/// draws.
///
/// # Panics
///
/// When `evaluations` is zero or `hits` exceeds it.
#[must_use]
#[allow(clippy::cast_precision_loss)]
pub fn coverage_upper_bound(hits: usize, evaluations: usize) -> f64 {
    assert!(
        evaluations >= 1 && hits <= evaluations,
        "coverage_upper_bound requires 0 <= hits <= evaluations and \
         evaluations >= 1, got {hits} of {evaluations}"
    );
    let n = evaluations as f64;
    let p = hits as f64 / n;
    let z2 = COVERAGE_Z * COVERAGE_Z;
    let centre = p + z2 / (2.0 * n);
    let spread = COVERAGE_Z * (p * (1.0 - p) / n + z2 / (4.0 * n * n)).sqrt();
    // The bound is never below the observed fraction; rounding can put
    // it there by an ulp when every draw was in the class.
    p.max(((centre + spread) / (1.0 + z2 / n)).min(1.0))
}

/// The covered labels whose requirement the attempts show is unmet, in
/// the order they were first required; none without evaluations.
///
/// # Panics
///
/// When a covered label's count in `labels` exceeds `evaluations`.
///
/// One of the runner's internals, public for tools built on minigun:
/// it may change in any 0.x release.
#[must_use]
pub fn coverage_shortfalls<'a>(
    labels: &BTreeMap<String, usize>,
    coverage: &'a [Coverage],
    evaluations: usize,
) -> Vec<&'a Coverage> {
    if evaluations == 0 {
        return Vec::new();
    }
    coverage
        .iter()
        .filter(|required| {
            let hits = labels.get(&required.name).copied().unwrap_or(0);
            coverage_upper_bound(hits, evaluations) < required.fraction
        })
        .collect()
}

/// A percentage as Python's `format(x, "g")` writes it: six significant
/// digits, trailing zeros dropped, in exponent form below `1e-4` or from
/// `1e6`. minigun-py writes requirements so.
pub(crate) fn general(x: f64) -> String {
    if x == 0.0 || !x.is_finite() {
        return format!("{x}");
    }
    // Rounded to six significant digits first, so the exponent is that
    // of the rounded value.
    let scientific = format!("{x:.5e}");
    let (mantissa, exponent) = scientific.split_once('e').expect("an exponent");
    let exponent: i32 = exponent.parse().expect("an integer exponent");
    let trim = |digits: &str| -> String {
        if digits.contains('.') {
            digits
                .trim_end_matches('0')
                .trim_end_matches('.')
                .to_string()
        } else {
            digits.to_string()
        }
    };
    if (-4..6).contains(&exponent) {
        let decimals = usize::try_from(5 - exponent).expect("decimals");
        trim(&format!("{x:.decimals$}"))
    } else {
        let sign = if exponent < 0 { '-' } else { '+' };
        format!("{}e{sign}{:02}", trim(mantissa), exponent.abs())
    }
}

/// Why a property's coverage fell short, as minigun-py words it.
#[allow(clippy::cast_precision_loss)]
fn describe_shortfalls(
    desc: &str,
    search: &Search,
    shortfalls: &[&Coverage],
) -> String {
    let evaluations = search.evaluations();
    let details: Vec<String> = shortfalls
        .iter()
        .map(|required| {
            let hits = search.labels.get(&required.name).copied().unwrap_or(0);
            format!(
                "\"{}\" on {hits} ({:.1}%), required {}%",
                required.name,
                100.0 * hits as f64 / evaluations as f64,
                general(100.0 * required.fraction)
            )
        })
        .collect();
    format!(
        "Property \"{desc}\" did not reach its coverage over {evaluations} \
         tested attempts: {}",
        details.join("; ")
    )
}

/// Whether a property held from its search, negation applied, and why
/// not when the reason is not a counterexample.
#[allow(clippy::cast_precision_loss)]
fn judge(desc: &str, search: &Search, negated: bool) -> (bool, Option<String>) {
    // A replayed counterexample was found before any attempt was made.
    let replayed = search
        .counter_example
        .as_ref()
        .is_some_and(|example| example.seed.is_some());
    if !replayed
        && (search.evaluations() == 0
            || search.discards as f64
                > MAX_DISCARD_RATIO * search.attempts as f64)
    {
        return (
            false,
            Some(format!(
                "Property \"{desc}\" was not tested: {} of {} attempts were \
                 discarded by its generators or assumptions",
                search.discards, search.attempts
            )),
        );
    }
    match (&search.counter_example, negated) {
        (None, true) => (
            false,
            Some(format!(
                "Found no counter example for \"{desc}\" however one was \
                 expected"
            )),
        ),
        (None, false) => {
            let shortfalls = coverage_shortfalls(
                &search.labels,
                &search.coverage,
                search.evaluations(),
            );
            if shortfalls.is_empty() {
                (true, None)
            } else {
                (false, Some(describe_shortfalls(desc, search, &shortfalls)))
            }
        }
        (Some(_), negated) => (negated, None),
    }
}

/// Evaluate one property of a run seeded with `seed`.
///
/// `on_found` is called when a counterexample is found that makes the
/// property fail, before it is shrunk; never under negation, where a
/// counterexample is what the property expects.
///
/// One of the runner's internals, public for tools built on minigun:
/// it may change in any 0.x release.
#[must_use]
pub fn evaluate_property(
    seed: u64,
    prop: &Prop,
    negated: bool,
    allowance: &Allowance,
    on_found: Option<&mut dyn FnMut(&CounterExample)>,
) -> Outcome {
    evaluate_recorded(seed, prop, negated, allowance, on_found, &[])
}

/// Assemble the final [`Outcome`] of a property from its [`Search`] and any
/// stale recorded draws, applying [`judge`] and [`stale_error`].
pub(crate) fn finish_outcome(
    desc: &str,
    negated: bool,
    duration: Duration,
    search: Search,
    stale: Vec<Recorded>,
) -> Outcome {
    let (mut holds, mut error) = judge(desc, &search, negated);
    if !stale.is_empty() {
        holds = false;
        let mut text = stale_error(desc, &stale);
        if let Some(error) = error {
            text.push('\n');
            text.push_str(&error);
        }
        error = Some(text);
    }
    Outcome {
        desc: desc.to_string(),
        negated,
        holds,
        duration,
        attempts: search.attempts,
        discards: search.discards,
        counter_example: search.counter_example,
        error,
        labels: search.labels,
        coverage: search.coverage,
        replayed: search.replayed,
        stale,
    }
}

/// [`evaluate_recorded`], emitting replay checks and [`SearchEvent`] progress
/// callbacks for process-mode workers. Unlike [`evaluate_recorded`], `on_found`
/// is forwarded even when `negated` is `true` so a supervisor can track
/// in-process shrinking before gating user-facing reporting on `!negated`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn evaluate_with_progress(
    seed: u64,
    prop: &Prop,
    negated: bool,
    allowance: &Allowance,
    on_found: Option<&mut dyn FnMut(&CounterExample)>,
    recorded: &[Recorded],
    on_replays_checked: Option<ReplaysChecked<'_>>,
    progress: Option<Progress<'_>>,
) -> Outcome {
    let started = Instant::now();
    let mut rng = property_rng(seed, &prop.desc);
    let (search, stale) = prop.law.search(
        &mut rng,
        allowance,
        on_found,
        (&prop.desc, recorded),
        on_replays_checked,
        progress,
    );
    finish_outcome(&prop.desc, negated, started.elapsed(), search, stale)
}

/// [`evaluate_property`], replaying the `recorded` draws of earlier runs
/// in order before the property's own attempts. One whose attempt no
/// longer draws the arguments it recorded is stale: it is not replayed,
/// and the property does not hold, its error naming the stale draws. A
/// replay that still fails is the counterexample, shrunk and marked with
/// the recorded seed ([`CounterExample::seed`]), and no attempt is made;
/// `on_found` is called with it, the seed set. A recorded attempt index
/// is drawn up to, so a huge one takes as long.
///
/// One of the runner's internals, public for tools built on minigun:
/// it may change in any 0.x release.
#[must_use]
pub fn evaluate_recorded(
    seed: u64,
    prop: &Prop,
    negated: bool,
    allowance: &Allowance,
    on_found: Option<&mut dyn FnMut(&CounterExample)>,
    recorded: &[Recorded],
) -> Outcome {
    let on_found = if negated { None } else { on_found };
    evaluate_with_progress(
        seed, prop, negated, allowance, on_found, recorded, None, None,
    )
}

/// The error of a property with stale recorded draws, as minigun-py
/// words it.
pub(crate) fn stale_error(desc: &str, stale: &[Recorded]) -> String {
    let entries: Vec<String> = stale
        .iter()
        .map(|entry| {
            format!("attempt {} of seed {}", entry.attempt + 1, entry.seed)
        })
        .collect();
    format!(
        "Property \"{desc}\" has recorded counter examples that no longer \
         draw the arguments they drew when recorded, so one of its \
         generators changed: {}. They no longer cover the failures they \
         recorded; remove them from the regressions file",
        entries.join(", ")
    )
}

/// Callbacks of [`evaluate`].
pub trait Observer {
    /// The allowance of a property about to start.
    fn allowance(&mut self, prop: &Prop) -> Allowance;

    /// The draws recorded by earlier runs that a property about to start
    /// replays first (see [`evaluate_recorded`]); none by default.
    fn recorded(&mut self, _prop: &Prop) -> Vec<Recorded> {
        Vec::new()
    }

    /// A property starts.
    fn on_start(&mut self, _prop: &Prop) {}

    /// A counterexample was found that makes a property fail, before it
    /// is shrunk, so a run whose shrinking is slow can say what failed.
    /// Not called under negation.
    fn on_found(&mut self, _prop: &Prop, _found: &CounterExample) {}

    /// A property's outcome.
    fn on_outcome(&mut self, _outcome: &Outcome) {}
}

/// Evaluate a specification, reporting every property's outcome to
/// `observer`.
///
/// Every property is evaluated, in the order of [`leaves`]; nothing is
/// skipped on failure. The truth of the specification is computed from
/// the outcomes.
///
/// # Errors
///
/// A [`SpecificationError`] when two properties share a description,
/// before any property runs.
pub fn evaluate(
    seed: u64,
    spec: &Spec,
    observer: &mut impl Observer,
) -> Result<bool, SpecificationError> {
    check_unique(spec)?;
    let mut held = BTreeMap::new();
    for (prop, negated) in leaves(spec) {
        observer.on_start(prop);
        let allowance = observer.allowance(prop);
        let recorded = observer.recorded(prop);
        let mut on_found =
            |example: &CounterExample| observer.on_found(prop, example);
        let outcome = evaluate_recorded(
            seed,
            prop,
            negated,
            &allowance,
            Some(&mut on_found),
            &recorded,
        );
        held.insert(prop.desc.clone(), outcome.holds);
        observer.on_outcome(&outcome);
    }
    Ok(combine(spec, &|desc| held[desc]))
}

#[cfg(test)]
mod tests {
    use super::{
        Allowance, Observer, Outcome, Prop, Spec, check_unique, collect,
        combine, conj, coverage_upper_bound, evaluate, general, leaves, neg,
        prop, select,
    };
    use crate::generate::{bools, int_range};
    use crate::search::{CounterExample, discard};

    #[test]
    fn drawn_at_is_what_a_replay_accepts() {
        use super::{Recorded, evaluate_recorded};
        use crate::generate::{constant, tuples};
        let unnamed = prop("unnamed", int_range(0, 99), |x: i32| x < 50);
        let unit = prop("unit", constant(()), |()| false);
        let pairs = prop(
            "pairs",
            tuples((int_range(0, 9), int_range(0, 9))),
            |(a, b): (i32, i32)| a + b < 9,
        );
        // Named arguments are the self-tests' (recorded_replays), since
        // only #[prop] names them.
        for prop in [&unnamed, &unit, &pairs] {
            for attempt in 0..20 {
                let drawn = prop.drawn_at(7, attempt).unwrap();
                if prop.desc == "unit" {
                    assert_eq!(drawn, []);
                }
                let outcome = evaluate_recorded(
                    8,
                    prop,
                    false,
                    &Allowance::new(10),
                    None,
                    &[Recorded::new(7, attempt, drawn)],
                );
                assert!(outcome.stale.is_empty(), "{} {attempt}", prop.desc);
            }
        }
    }

    fn named(desc: &str) -> Prop {
        prop(desc, bools(), |_| true)
    }

    fn descs(spec: &Spec) -> Vec<(String, bool)> {
        leaves(spec)
            .into_iter()
            .map(|(prop, negated)| (prop.desc().to_string(), negated))
            .collect()
    }

    #[test]
    fn leaves_follow_evaluation_order_with_negation() {
        let spec = crate::conj![
            named("a"),
            neg(crate::conj![named("b"), neg(named("c"))])
        ];
        assert_eq!(
            descs(&spec),
            [("a".into(), false), ("b".into(), true), ("c".into(), false)]
        );
        assert_eq!(collect(&spec).len(), 3);
    }

    #[test]
    fn combine_applies_de_morgan_under_negation() {
        let spec = neg(crate::conj![named("a"), named("b")]);
        // Each outcome already applied the negation: the negated
        // conjunction holds when any negated term holds.
        assert!(combine(&spec, &|desc| desc == "a"));
        assert!(!combine(&spec, &|_| false));
        let spec = crate::conj![named("a"), named("b")];
        assert!(!combine(&spec, &|desc| desc == "a"));
        assert!(combine(&spec, &|_| true));
        assert!(combine(&conj([]), &|_| false));
    }

    #[test]
    fn select_keeps_negations_around_kept_properties() {
        let spec =
            crate::conj![named("a"), neg(crate::conj![named("b"), named("c")])];
        let kept = select(&spec, &|prop| prop.desc() != "b").unwrap();
        assert_eq!(descs(&kept), [("a".into(), false), ("c".into(), true)]);
        assert!(select(&spec, &|_| false).is_none());
    }

    #[test]
    fn duplicate_descriptions_are_rejected() {
        let spec = crate::conj![named("a"), neg(named("a"))];
        let error = check_unique(&spec).unwrap_err();
        assert!(
            error
                .message()
                .contains("Duplicate property description \"a\"")
        );
        assert!(check_unique(&crate::conj![named("a"), named("b")]).is_ok());
    }

    #[test]
    fn percentages_are_written_as_python_writes_them() {
        // Python's format(x, "g") of each.
        for (x, expected) in [
            (100.0 / 3.0, "33.3333"),
            (0.001, "0.001"),
            (1e-5, "1e-05"),
            (20.0, "20"),
            (12.5, "12.5"),
            (99.99995, "99.9999"),
            (123_456.7, "123457"),
            (1_234_567.0, "1.23457e+06"),
            (0.000_123_456_789, "0.000123457"),
        ] {
            assert_eq!(general(x), expected, "{x}");
        }
    }

    #[test]
    fn the_coverage_bound_agrees_with_minigun_py() {
        // minigun-py's coverage_upper_bound of each.
        for (hits, evaluations, expected) in [
            (0, 1, 0.972_972_972_972_973),
            (1, 1, 1.0),
            (0, 1000, 0.034_749_034_749_034_75),
            (250, 1000, 0.339_871_693_642_140_1),
            (1000, 1000, 1.0),
            (3, 7, 0.945_107_212_121_844_5),
            (50, 100, 0.757_247_877_713_763_3),
        ] {
            let bound = coverage_upper_bound(hits, evaluations);
            assert!(
                (bound - expected).abs() <= 1e-15,
                "{hits} of {evaluations}: {bound} against {expected}"
            );
        }
    }

    #[test]
    #[should_panic(expected = "attempts requires attempts >= 1")]
    fn zero_attempts_are_rejected() {
        let _ = named("a").attempts(0);
    }

    #[derive(Default)]
    struct Record {
        started: Vec<String>,
        found: Vec<String>,
        outcomes: Vec<Outcome>,
    }

    impl Observer for Record {
        fn allowance(&mut self, prop: &Prop) -> Allowance {
            Allowance {
                max_attempts: prop.declared_attempts().unwrap_or(100),
                deadline: None,
                shrink_deadline: None,
            }
        }
        fn on_start(&mut self, prop: &Prop) {
            self.started.push(prop.desc().into());
        }
        fn on_found(&mut self, prop: &Prop, found: &CounterExample) {
            // Announced as found, before shrinking.
            assert_eq!(found.path, Vec::<String>::new());
            self.found.push(prop.desc().into());
        }
        fn on_outcome(&mut self, outcome: &Outcome) {
            self.outcomes.push(outcome.clone());
        }
    }

    fn run(spec: &Spec) -> (bool, Record) {
        let mut record = Record::default();
        let holds = evaluate(7, spec, &mut record).unwrap();
        (holds, record)
    }

    #[test]
    fn every_property_is_evaluated_and_reported() {
        let spec = crate::conj![
            prop("fails", int_range(0, 100), |x| x < 50),
            prop("holds", int_range(0, 100), |x| x <= 100),
            neg(prop("expected to fail", int_range(0, 100), |x| x < 50)),
            neg(prop("expected to fail but holds", bools(), |_| true)),
        ];
        let (holds, record) = run(&spec);
        assert!(!holds);
        assert_eq!(record.started.len(), 4);
        let verdicts: Vec<bool> =
            record.outcomes.iter().map(|o| o.holds).collect();
        assert_eq!(verdicts, [false, true, true, false]);
        // Announced only where the counterexample makes the property fail.
        assert_eq!(record.found, ["fails"]);
        assert_eq!(
            record.outcomes[0].counter_example.as_ref().unwrap().args,
            "50"
        );
        assert_eq!(
            record.outcomes[3].error.as_deref(),
            Some(
                "Found no counter example for \"expected to fail but holds\" \
                 however one was expected"
            )
        );
    }

    #[test]
    fn a_property_mostly_discarded_was_not_tested() {
        let spec = crate::conj![
            prop("all discarded", bools(), |_| -> bool { discard() }),
            prop("mostly discarded", int_range(0, 99), |x| {
                crate::assume(x < 5);
                true
            }),
        ];
        let (holds, record) = run(&spec);
        assert!(!holds);
        let first = &record.outcomes[0];
        assert_eq!(first.evaluations(), 0);
        assert_eq!(
            first.error.as_deref(),
            Some(
                "Property \"all discarded\" was not tested: 100 of 100 \
                 attempts were discarded by its generators or assumptions"
            )
        );
        assert!(!record.outcomes[1].holds);
        assert!(record.outcomes[1].evaluations() > 0);
    }

    #[test]
    fn declared_attempts_are_made_and_outcomes_are_reproducible() {
        let spec: Spec = prop("x", int_range(0, 1_000_000), |_| true)
            .attempts(37)
            .into();
        let (holds, record) = run(&spec);
        assert!(holds);
        assert_eq!(record.outcomes[0].attempts, 37);
        let failing: Spec =
            prop("y", int_range(0, 1_000_000), |x| x % 1000 != 999).into();
        let (_, first) = run(&failing);
        let (_, second) = run(&failing);
        assert_eq!(
            first.outcomes[0].counter_example,
            second.outcomes[0].counter_example
        );
    }

    #[test]
    fn duplicate_descriptions_fail_before_any_property_runs() {
        let spec = crate::conj![named("a"), named("a")];
        let mut record = Record::default();
        assert!(evaluate(1, &spec, &mut record).is_err());
        assert_eq!(record.started, Vec::<String>::new());
    }

    #[test]
    fn evaluate_with_progress_reports_replays_and_shrink_from_matches() {
        let p = prop("bounded", int_range(0, 200), |x: i32| x < 180);
        // Find a failing draw at attempt > 0 under seed 11 and a passing draw
        // under seed 12.
        let baseline =
            super::evaluate_property(11, &p, false, &Allowance::new(500), None);
        let failing = baseline.counter_example.expect("failing");
        assert!(
            failing.attempt > 0,
            "want attempt > 0 to exercise state capture"
        );
        let failing_drawn = p.drawn_at(11, failing.attempt).expect("drawn");
        let passing_attempt = (0..50)
            .find(|&i| {
                let d = p.drawn_at(12, i).expect("drawn");
                d[0].1.parse::<i32>().unwrap() < 180
            })
            .expect("passing attempt");
        let passing_drawn = p.drawn_at(12, passing_attempt).expect("drawn");

        let stale_entry =
            super::Recorded::new(99, 0, vec![("_0".into(), "999999".into())]);
        let recorded = vec![
            stale_entry.clone(),
            super::Recorded::new(12, passing_attempt, passing_drawn),
            super::Recorded::new(11, failing.attempt, failing_drawn),
        ];

        let mut checked = None;
        let mut replay_states = Vec::new();
        let outcome = super::evaluate_with_progress(
            7,
            &p,
            false,
            &Allowance::new(10),
            None,
            &recorded,
            Some(&mut |stale, valid| {
                checked = Some((stale.to_vec(), valid.to_vec()));
            }),
            Some(&mut |event| {
                if let crate::search::SearchEvent::TryingReplay {
                    index,
                    replayed,
                    rng_state,
                } = event
                {
                    replay_states.push((index, replayed, rng_state));
                }
            }),
        );
        assert_eq!(
            checked,
            Some((
                vec![stale_entry],
                vec![(12, passing_attempt), (11, failing.attempt)]
            ))
        );
        assert_eq!(replay_states.len(), 2);
        assert_eq!((replay_states[0].0, replay_states[0].1), (0, 0));
        assert_eq!((replay_states[1].0, replay_states[1].1), (1, 1));
        assert!(!outcome.holds);
        assert!(outcome.error.as_deref().is_some_and(
            |e| e.contains("stale") || e.contains("no longer draw")
        ));
        let replayed_ce = outcome.counter_example.expect("replayed ce");
        assert_eq!(replayed_ce.seed, Some(11));
        assert_eq!(replayed_ce.args, "180");

        // Prop::shrink_from + Prop::render_node on replay 1's captured
        // rng_state redraws and shrinks in O(1) to the exact same result.
        let fail_state = replay_states[1].2;
        let mut root = None;
        let shrunk = p.shrink_from(
            fail_state,
            &[],
            0,
            &crate::search::Failure::False,
            None,
            &mut |args, _| root = Some(args.to_string()),
            None,
        );
        let crate::search::ShrinkOutcome::Finished {
            node_args,
            minimal,
            steps,
            ..
        } = shrunk
        else {
            panic!("expected Finished");
        };
        assert!(minimal);
        assert_eq!(steps.last().map(|(_, a, _, _)| a.as_str()), Some("180"));
        assert_eq!(Some(node_args), root);
    }

    #[test]
    fn evaluate_with_progress_emits_replays_finished_and_negated_on_found() {
        let p = prop("bounded", int_range(0, 200), |x: i32| {
            crate::search::assume(x % 2 == 0);
            x < 50
        });
        let odd_attempt = (0..100)
            .find(|&i| {
                let d = p.drawn_at(12, i).expect("drawn");
                d[0].1.parse::<i32>().unwrap() % 2 != 0
            })
            .expect("odd attempt");
        let even_pass = (0..100)
            .find(|&i| {
                let d = p.drawn_at(12, i).expect("drawn");
                let v = d[0].1.parse::<i32>().unwrap();
                v % 2 == 0 && v < 50
            })
            .expect("even passing attempt");
        let recorded = vec![
            super::Recorded::new(
                12,
                even_pass,
                p.drawn_at(12, even_pass).unwrap(),
            ),
            super::Recorded::new(
                12,
                odd_attempt,
                p.drawn_at(12, odd_attempt).unwrap(),
            ),
        ];

        let mut finished_replayed = None;
        let mut saw_found = false;
        let negated_outcome = super::evaluate_with_progress(
            11,
            &p,
            true,
            &Allowance::new(500),
            Some(&mut |_| saw_found = true),
            &recorded,
            None,
            Some(&mut |event| {
                if let crate::search::SearchEvent::ReplaysFinished {
                    replayed,
                } = event
                {
                    finished_replayed = Some(replayed);
                }
            }),
        );
        assert!(negated_outcome.holds);
        assert_eq!(negated_outcome.replayed, 1);
        assert_eq!(finished_replayed, Some(1));
        assert!(saw_found);

        // evaluate_recorded still suppresses on_found when negated == true.
        let mut recorded_saw_found = false;
        let _ = super::evaluate_recorded(
            11,
            &p,
            true,
            &Allowance::new(500),
            Some(&mut |_| recorded_saw_found = true),
            &recorded,
        );
        assert!(!recorded_saw_found);
    }

    #[test]
    fn block_on_drives_ready_and_threaded_futures() {
        use std::future::Future;
        use std::pin::Pin;
        use std::sync::{Arc, Mutex};
        use std::task::{Context, Poll};

        struct ThreadedValue {
            value: Arc<Mutex<Option<i32>>>,
            spawned: bool,
        }

        impl Future for ThreadedValue {
            type Output = i32;

            fn poll(
                mut self: Pin<&mut Self>,
                cx: &mut Context<'_>,
            ) -> Poll<Self::Output> {
                if let Some(v) = self.value.lock().unwrap().take() {
                    return Poll::Ready(v);
                }
                if !self.spawned {
                    self.spawned = true;
                    let slot = Arc::clone(&self.value);
                    let waker = cx.waker().clone();
                    std::thread::spawn(move || {
                        *slot.lock().unwrap() = Some(99);
                        waker.wake();
                    });
                }
                Poll::Pending
            }
        }

        assert_eq!(super::block_on(async { 6 * 7 }), 42);

        let got = super::block_on(ThreadedValue {
            value: Arc::new(Mutex::new(None)),
            spawned: false,
        });
        assert_eq!(got, 99);
    }

    #[test]
    fn async_prop_passes_fails_shrinks_and_catches_panics() {
        let passing = super::async_prop(
            "async square non-negative",
            int_range(-50, 50),
            |x: i32| async move { x * x >= 0 },
        );
        let outcome = super::evaluate_property(
            1,
            &passing,
            false,
            &Allowance::new(50),
            None,
        );
        assert!(outcome.holds);

        let failing = super::async_prop(
            "async below ten",
            int_range(0, 100),
            |x: i32| async move { x < 10 },
        );
        let outcome = super::evaluate_property(
            1,
            &failing,
            false,
            &Allowance::new(100),
            None,
        );
        assert!(!outcome.holds);
        let ce = outcome.counter_example.expect("counterexample");
        assert_eq!(ce.args, "10");

        let panicking = super::async_prop(
            "async panic",
            int_range(0, 100),
            |x: i32| async move {
                assert!(x < 5, "boom");
            },
        );
        let outcome = super::evaluate_property(
            1,
            &panicking,
            false,
            &Allowance::new(100),
            None,
        );
        assert!(!outcome.holds);
        let ce = outcome.counter_example.expect("counterexample");
        assert_eq!(ce.args, "5");
    }

    #[test]
    fn async_prop_with_invokes_custom_runner() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let calls = Arc::new(AtomicUsize::new(0));
        let calls_ref = Arc::clone(&calls);
        let p = super::async_prop_with(
            "custom runner",
            int_range(0, 20),
            move |fut| {
                calls_ref.fetch_add(1, Ordering::Relaxed);
                super::block_on(fut)
            },
            |x: i32| async move { x >= 0 },
        );
        let outcome =
            super::evaluate_property(7, &p, false, &Allowance::new(15), None);
        assert!(outcome.holds);
        assert_eq!(calls.load(Ordering::Relaxed), 15);
    }

    #[test]
    fn nested_block_on_does_not_lose_outer_wakeup() {
        use std::future::Future;
        use std::pin::Pin;
        use std::sync::{Arc, Mutex};
        use std::task::{Context, Poll};

        struct Outer {
            ready: Arc<Mutex<bool>>,
            inner_ran: bool,
        }

        impl Future for Outer {
            type Output = i32;

            fn poll(
                mut self: Pin<&mut Self>,
                cx: &mut Context<'_>,
            ) -> Poll<Self::Output> {
                if *self.ready.lock().unwrap() {
                    return Poll::Ready(7);
                }
                if !self.inner_ran {
                    self.inner_ran = true;
                    let ready = Arc::clone(&self.ready);
                    let outer_waker = cx.waker().clone();
                    // Inner block_on parks while a thread wakes the outer waker
                    // first (consuming the thread's park token) and then wakes
                    // the inner waker.
                    let inner_val = super::block_on(Inner {
                        ready_outer: ready,
                        outer_waker: Some(outer_waker),
                        done: Arc::new(Mutex::new(false)),
                        spawned: false,
                    });
                    assert_eq!(inner_val, 3);
                }
                Poll::Pending
            }
        }

        struct Inner {
            ready_outer: Arc<Mutex<bool>>,
            outer_waker: Option<std::task::Waker>,
            done: Arc<Mutex<bool>>,
            spawned: bool,
        }

        impl Future for Inner {
            type Output = i32;

            fn poll(
                mut self: Pin<&mut Self>,
                cx: &mut Context<'_>,
            ) -> Poll<Self::Output> {
                if *self.done.lock().unwrap() {
                    return Poll::Ready(3);
                }
                if !self.spawned {
                    self.spawned = true;
                    let outer_waker = self.outer_waker.take().unwrap();
                    let ready_outer = Arc::clone(&self.ready_outer);
                    let done = Arc::clone(&self.done);
                    let inner_waker = cx.waker().clone();
                    std::thread::spawn(move || {
                        *ready_outer.lock().unwrap() = true;
                        outer_waker.wake();
                        std::thread::yield_now();
                        *done.lock().unwrap() = true;
                        inner_waker.wake();
                    });
                }
                Poll::Pending
            }
        }

        let got = super::block_on(Outer {
            ready: Arc::new(Mutex::new(false)),
            inner_ran: false,
        });
        assert_eq!(got, 7);
    }

    #[test]
    fn async_prop_supports_assume_label_cover_and_result() {
        let p = super::async_prop(
            "async assume cover result",
            int_range(-10, 10),
            |x: i32| async move {
                crate::search::assume(x != 0);
                crate::search::label(if x > 0 { "pos" } else { "neg" });
                crate::search::cover(0.1, x > 0, "positive");
                if x * x > 0 {
                    Ok(())
                } else {
                    Err("non-positive square")
                }
            },
        );
        let outcome =
            super::evaluate_property(3, &p, false, &Allowance::new(100), None);
        assert!(outcome.holds);
        assert!(outcome.labels.contains_key("pos"));
        assert!(outcome.labels.contains_key("neg"));
    }

    #[test]
    fn conj_macro_supports_empty_and_multiple_attributes() {
        let empty = crate::conj![];
        assert!(collect(&empty).is_empty());

        let all_disabled = crate::conj![
            #[cfg(any())]
            named("off"),
        ];
        assert!(collect(&all_disabled).is_empty());

        let mixed = crate::conj![
            named("plain"),
            #[cfg(all())]
            #[allow(unused)]
            named("multi_attr"),
            #[cfg(any())]
            named("skipped"),
        ];
        let names: Vec<&str> =
            collect(&mixed).into_iter().map(Prop::desc).collect();
        assert_eq!(names, ["plain", "multi_attr"]);
    }
}
