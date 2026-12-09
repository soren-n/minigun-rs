//! The counterexample search.
//!
//! Draw arguments, evaluate the law, and on failure shrink the arguments
//! to a locally minimal counterexample: one none of whose immediate
//! alternatives fails in the same way. Every candidate is evaluated
//! exactly once.
//!
//! A law returns anything implementing [`Verdict`]: `bool`, `()` or
//! `Result<(), E>`. A panic is a failure too, so `assert!`, `unwrap` and
//! arithmetic overflow work in laws. Shrinking preserves the kind of
//! [`Failure`]: a shrunk alternative is accepted only when it fails as
//! the found counterexample did, by returning `false`, by returning
//! `Err`, by panicking at the same source location, by crashing with the
//! same signal and exit code, or by timing out. Without this a
//! counterexample found by a `false` result could shrink into arguments
//! that merely crash the law, and the report would describe a different
//! failure than the one found.
//!
//! While a law is evaluated, a panic hook records the location and
//! message of its panics and prints nothing; the hook is installed while
//! any search runs and chains to the hook it replaced for every other
//! panic. [`assume`] and [`discard`] reject arguments by unwinding with
//! [`std::panic::resume_unwind`], which skips the hook. The hook is
//! process-global: code that replaces it while a search runs replaces
//! minigun's too, and its own hook is dropped when the last search ends.
//!
//! A law is called inside [`std::panic::catch_unwind`], with its
//! arguments and captures asserted unwind safe. Shared state a law
//! mutates (an `Rc<RefCell<_>>` in its arguments or captures) may be left
//! half-updated by a panic and seen by later evaluations; a law should
//! not rely on such state. A panic in a generator's own functions (the
//! function given to `map` or `filter`, or `Clone` of a drawn value) is
//! not a failure of the law: it propagates out of the search.
//!
//! Shrinking can be given a deadline: past it no further candidate is
//! evaluated, and the smallest counterexample accepted so far is
//! reported, marked as not minimal. A candidate already being evaluated
//! is not interrupted.
//!
//! Attempts draw in sequence from the property's random source, so the
//! whole sequence of draws is a function of the property's seed, and the
//! reported attempt index identifies the failing draw within it.
//!
//! A law can label its attempts with [`label`] and require that a label
//! covers a fraction of them with [`cover`]. The search counts, per
//! label, the attempts on which the law was evaluated and gave it; a
//! discarded attempt's labels are dropped, and shrunk candidates are not
//! counted. The labels are recorded per thread, and a search run by a
//! law records its own, apart from the search evaluating the law.
//!
//! A search can be given replays: failing draws recorded by earlier
//! runs, drawn again (see [`crate::specify::evaluate_recorded`]). They
//! are evaluated before the search's own attempts, and one that still
//! fails is shrunk and reported like a counterexample the search drew,
//! marked with the seed of the run that recorded it
//! ([`CounterExample::seed`]). Replays are not attempts, and their labels
//! are not counted.
//!
//! Every counterexample keeps its shrink path: the arguments found and
//! those of every accepted shrink step, so a report can show how it was
//! reached.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::fmt::Debug;
use std::panic::{self, AssertUnwindSafe, PanicHookInfo};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::generate::Generator;
use crate::rng::Rng;
use crate::shrink::Dissection;

/// How a law failed.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Failure {
    /// The law returned `false`.
    False,
    /// The law returned `Err`, rendered with `Debug`.
    Err(String),
    /// The law panicked.
    #[non_exhaustive]
    Panic {
        /// The source location of the panic, `file:line:column`; `None`
        /// when the panic was not raised through the panic hook (a
        /// `resume_unwind` with a payload of the law's own).
        location: Option<String>,
        /// The panic message.
        message: String,
    },
    /// The worker process ended abnormally (or exited before reporting) while
    /// evaluating the law in process mode.
    #[non_exhaustive]
    Crash {
        /// Unix signal number (e.g. `6` for `SIGABRT`, `11` for `SIGSEGV`),
        /// when terminated by a signal.
        signal: Option<i32>,
        /// Process exit code (including Windows NTSTATUS codes), when the
        /// process exited with a status.
        code: Option<i32>,
    },
    /// A single evaluation exceeded the configured attempt timeout in process
    /// mode and its worker was killed.
    #[non_exhaustive]
    Timeout {
        /// The configured per-attempt timeout that expired.
        limit: Duration,
    },
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&crate::report::describe_failure_kind(self))
    }
}

impl Failure {
    /// Whether two failures are of the same kind: both `false`, both
    /// `Err`, both panics at the same location, both crashes with the same
    /// signal and exit code, or both timeouts. Shrinking accepts only an
    /// alternative that fails in the same kind as the counterexample found.
    #[must_use]
    pub fn same_kind(&self, other: &Failure) -> bool {
        match (self, other) {
            (Failure::False, Failure::False)
            | (Failure::Err(_), Failure::Err(_))
            | (Failure::Timeout { .. }, Failure::Timeout { .. }) => true,
            (
                Failure::Panic { location, .. },
                Failure::Panic {
                    location: other, ..
                },
            ) => location == other,
            (
                Failure::Crash { signal, code },
                Failure::Crash {
                    signal: other_signal,
                    code: other_code,
                },
            ) => signal == other_signal && code == other_code,
            _ => false,
        }
    }
}

/// What a law returns: whether it held on its arguments.
pub trait Verdict {
    /// `Ok` when the law held, the failure otherwise.
    ///
    /// # Errors
    ///
    /// The [`Failure`] when the law did not hold.
    fn verdict(self) -> Result<(), Failure>;
}

/// `true` holds; `false` is [`Failure::False`].
impl Verdict for bool {
    fn verdict(self) -> Result<(), Failure> {
        if self { Ok(()) } else { Err(Failure::False) }
    }
}

/// Always holds; such a law fails only by panicking.
impl Verdict for () {
    fn verdict(self) -> Result<(), Failure> {
        Ok(())
    }
}

/// `Ok(())` holds; `Err(e)` is [`Failure::Err`] with `e` rendered by
/// `Debug`.
impl<E: Debug> Verdict for Result<(), E> {
    fn verdict(self) -> Result<(), Failure> {
        self.map_err(|error| Failure::Err(format!("{error:?}")))
    }
}

/// The payload with which [`assume`] and [`discard`] unwind.
struct Discard;

/// Reject the law's arguments unless `condition` holds.
///
/// For preconditions that involve several arguments, where a filtered
/// generator would have to draw them together. Rejected attempts count as
/// discards, and a property most of whose attempts are discarded fails.
/// Outside a search the rejection unwinds like a panic.
pub fn assume(condition: bool) {
    if !condition {
        discard();
    }
}

/// Reject the law's arguments unconditionally; see [`assume`].
pub fn discard() -> ! {
    panic::resume_unwind(Box::new(Discard))
}

/// A requirement, made by [`cover`], that a share of a property's tested
/// attempts carry a label.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Coverage {
    /// The label.
    pub name: String,
    /// The required fraction of the tested attempts, `0 < fraction <= 1`.
    pub fraction: f64,
}

impl PartialEq for Coverage {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
            && (self.fraction == other.fraction
                || (self.fraction.is_nan() && other.fraction.is_nan()))
    }
}

impl Eq for Coverage {}

impl Coverage {
    /// The requirement that `fraction` of the tested attempts give the
    /// label `name`, as plain data for a tool or a test: unlike
    /// [`cover`], it does not check the fraction.
    #[must_use]
    pub fn new(name: impl Into<String>, fraction: f64) -> Coverage {
        Coverage {
            name: name.into(),
            fraction,
        }
    }
}

/// The labels and requirements of a search's attempts.
#[derive(Default)]
struct Recorder {
    /// Pool of reusable label strings for the current attempt; the active
    /// deduplicated set is `&given_pool[..given_len]`.
    given_pool: Vec<String>,
    /// Number of active labels recorded on the current attempt.
    given_len: usize,
    /// Per label, the tested attempts that gave it.
    counts: BTreeMap<String, usize>,
    /// The requirements, in the order they were first made.
    coverage: Vec<Coverage>,
}

impl Recorder {
    /// Record `name` on the current attempt, reusing pooled `String` storage.
    fn give(&mut self, name: &str) {
        if self.given_pool[..self.given_len]
            .iter()
            .any(|existing| existing == name)
        {
            return;
        }
        if let Some(slot) = self.given_pool.get_mut(self.given_len) {
            slot.clear();
            slot.push_str(name);
        } else {
            self.given_pool.push(name.to_string());
        }
        self.given_len += 1;
    }

    fn clear_given(&mut self) {
        self.given_len = 0;
    }

    /// Count the labels of the current attempt, which was tested.
    fn count(&mut self) {
        for name in &self.given_pool[..self.given_len] {
            if let Some(count) = self.counts.get_mut(name.as_str()) {
                *count += 1;
            } else {
                self.counts.insert(name.clone(), 1);
            }
        }
        self.given_len = 0;
    }
}

/// Consolidated per-thread search state so each attempt pays only two TLS
/// lookups instead of seven, and unlabeled no-panic attempts skip `RefCell`
/// borrows completely.
struct SearchTls {
    /// Whether this thread is evaluating a law, so its panics are
    /// captured instead of printed.
    capturing: Cell<bool>,
    /// Whether `captured` holds `Some(...)`.
    has_captured: Cell<bool>,
    /// Whether the active recorder has any labels recorded on the current
    /// attempt.
    has_given: Cell<bool>,
    /// The location and message of the last panic captured on this thread.
    captured: RefCell<Option<(String, String)>>,
    /// The recorder of the attempt being evaluated on this thread; `None`
    /// outside a search and while a counterexample is shrunk.
    recorder: RefCell<Option<Recorder>>,
}

impl SearchTls {
    const fn new() -> Self {
        Self {
            capturing: Cell::new(false),
            has_captured: Cell::new(false),
            has_given: Cell::new(false),
            captured: RefCell::new(None),
            recorder: RefCell::new(None),
        }
    }
}

thread_local! {
    static SEARCH_TLS: SearchTls = const { SearchTls::new() };
}

/// Installs a recorder for this thread while it lives, restoring the one
/// it replaced when finished or dropped, so a search run by a law, or
/// one left by a panic, gives the outer search its recorder back.
struct Recording {
    /// The recorder this one replaced, given back once.
    outer: Option<Recorder>,
    /// Whether the outer recorder had active labels on its current attempt.
    outer_has_given: bool,
    restored: bool,
}

impl Recording {
    fn start(recorder: Option<Recorder>) -> Recording {
        let (outer, outer_has_given) = SEARCH_TLS.with(|tls| {
            let outer = tls.recorder.replace(recorder);
            let outer_has_given = tls.has_given.replace(false);
            (outer, outer_has_given)
        });
        Recording {
            outer,
            outer_has_given,
            restored: false,
        }
    }

    /// Restore the outer recorder and return this one.
    fn finish(mut self) -> Option<Recorder> {
        self.restore()
    }

    fn restore(&mut self) -> Option<Recorder> {
        if std::mem::replace(&mut self.restored, true) {
            return None;
        }
        let outer = self.outer.take();
        let outer_has_given = self.outer_has_given;
        SEARCH_TLS.with(|tls| {
            tls.has_given.set(outer_has_given);
            tls.recorder.replace(outer)
        })
    }
}

impl Drop for Recording {
    fn drop(&mut self) {
        self.restore();
    }
}

/// Label the current attempt.
///
/// A property's outcome reports, per label, how many of its tested
/// attempts were given it, so a run shows what the generators actually
/// produced:
///
/// ```
/// use minigun::generate::{int_range, vecs};
/// use minigun::{label, prop};
///
/// let spec = prop("sorting keeps the length", vecs(int_range(0, 9)), |xs: Vec<u8>| {
///     label(if xs.is_empty() { "empty" } else { "non-empty" });
///     let mut ys = xs.clone();
///     ys.sort();
///     ys.len() == xs.len()
/// });
/// minigun::check(spec);
/// ```
///
/// Labelling an attempt twice with the same name counts once. Outside a
/// search, such as when a law is called directly or while a
/// counterexample is being shrunk, the call does nothing. The search
/// records on the thread that runs the law, so a label given on a thread
/// the law spawns is not counted, and neither is a [`cover`] there; a
/// panic on such a thread is not the law's failure either, and prints
/// through the default panic hook.
pub fn label(name: &str) {
    // A thread being torn down has no search running.
    let _ = SEARCH_TLS.try_with(|tls| {
        if let Some(recorder) = tls.recorder.borrow_mut().as_mut() {
            recorder.give(name);
            tls.has_given.set(true);
        }
    });
}

/// Require that at least `fraction` of the attempts satisfy `condition`,
/// labelling the current attempt `name` when it does.
///
/// ```
/// use minigun::generate::int_range;
/// use minigun::{cover, prop};
///
/// let spec = prop("halving rounds toward zero", int_range(-99, 99), |x: i32| {
///     cover(0.3, x < 0, "negative");
///     (x / 2).abs() <= x.abs()
/// });
/// minigun::check(spec);
/// ```
///
/// The property fails when its tested attempts show, with overwhelming
/// confidence, that the condition holds on less than `fraction` of the
/// draws: when the upper bound of the Wilson score interval at
/// [`COVERAGE_Z`](crate::specify::COVERAGE_Z) lies below it. A run too
/// short to tell does not fail on it. The requirement is checked only
/// when no counterexample was found. Outside a search the call does
/// nothing beyond checking its arguments, and so does a call on a thread
/// the law spawns (see [`label`]).
///
/// # Panics
///
/// When `fraction` is not in `0 < fraction <= 1`, or when a law requires
/// two different fractions of the same label. Inside a law the panic is
/// a failure of the law.
pub fn cover(fraction: f64, condition: bool, name: &str) {
    assert!(
        fraction > 0.0 && fraction <= 1.0,
        "cover requires 0 < fraction <= 1, got {fraction:?}; a percentage \
         must be given as a fraction"
    );
    let mut conflict = None;
    let _ = SEARCH_TLS.try_with(|tls| {
        if let Some(recorder) = tls.recorder.borrow_mut().as_mut() {
            match recorder.coverage.iter().find(|made| made.name == name) {
                // The requirement must be the one made before, exactly.
                #[allow(clippy::float_cmp)]
                Some(made) if made.fraction != fraction => {
                    conflict = Some(made.fraction);
                }
                Some(_) => {}
                None => recorder.coverage.push(Coverage {
                    name: name.to_string(),
                    fraction,
                }),
            }
            if condition && conflict.is_none() {
                recorder.give(name);
                tls.has_given.set(true);
            }
        }
    });
    if let Some(required) = conflict {
        panic!(
            "cover requires {required:?} of label \"{name}\" and also \
             {fraction:?}; a label has one requirement"
        );
    }
}

/// A panic hook as `std::panic` holds it.
type Hook = Box<dyn Fn(&PanicHookInfo<'_>) + Sync + Send + 'static>;

/// The installation of the capturing hook, shared by every search in the
/// process.
struct HookState {
    /// The searches running now.
    users: usize,
    /// The hook replaced by the capturing hook, while it is installed.
    previous: Option<Arc<Hook>>,
}

static HOOK: Mutex<HookState> = Mutex::new(HookState {
    users: 0,
    previous: None,
});

/// Keeps the capturing hook installed while it lives. The first guard
/// installs it, chaining to the hook it replaces; the last one dropped
/// restores that hook.
struct HookGuard;

impl HookGuard {
    fn acquire() -> HookGuard {
        assert!(
            !std::thread::panicking(),
            "a minigun search cannot start on a thread that is panicking"
        );
        let mut state = HOOK.lock().unwrap_or_else(PoisonError::into_inner);
        if state.previous.is_none() {
            let previous: Arc<Hook> = Arc::new(panic::take_hook());
            let chained = Arc::clone(&previous);
            panic::set_hook(Box::new(move |info| {
                if !capture(info) {
                    chained(info);
                }
            }));
            state.previous = Some(previous);
        }
        state.users += 1;
        HookGuard
    }
}

impl Drop for HookGuard {
    fn drop(&mut self) {
        let mut state = HOOK.lock().unwrap_or_else(PoisonError::into_inner);
        state.users -= 1;
        // The hook cannot be changed while this thread panics; the
        // capturing hook then stays installed, delegating every panic
        // outside a law to the previous hook, and the next search reuses
        // it.
        if state.users > 0 || std::thread::panicking() {
            return;
        }
        drop(panic::take_hook());
        if let Some(previous) = state.previous.take() {
            match Arc::try_unwrap(previous) {
                Ok(hook) => panic::set_hook(hook),
                Err(shared) => {
                    panic::set_hook(Box::new(move |info| shared(info)));
                }
            }
        }
    }
}

/// Record a panic raised while this thread evaluates a law; `false` when
/// it is not evaluating one.
fn capture(info: &PanicHookInfo<'_>) -> bool {
    let capturing = SEARCH_TLS
        .try_with(|tls| tls.capturing.get())
        .unwrap_or(false);
    if !capturing {
        return false;
    }
    let location = info.location().map_or_else(String::new, |location| {
        format!(
            "{}:{}:{}",
            location.file(),
            location.line(),
            location.column()
        )
    });
    let message = payload_message(info.payload());
    let _ = SEARCH_TLS.try_with(|tls| {
        *tls.captured.borrow_mut() = Some((location, message));
        tls.has_captured.set(true);
    });
    true
}

/// The text of a panic payload: the message of `panic!` and friends.
pub(crate) fn payload_message(payload: &(dyn Any + Send)) -> String {
    if let Some(message) = payload.downcast_ref::<&str>() {
        (*message).to_string()
    } else if let Some(message) = payload.downcast_ref::<String>() {
        message.clone()
    } else {
        "Box<dyn Any>".to_string()
    }
}

/// The result of evaluating a law once.
enum Evaluation {
    Holds,
    Fails(Failure),
    Discarded,
}

#[cold]
#[inline(never)]
fn clear_given_cold(tls: &SearchTls) {
    if let Some(recorder) = tls.recorder.borrow_mut().as_mut() {
        recorder.clear_given();
    }
    tls.has_given.set(false);
}

#[cold]
#[inline(never)]
fn finish_given_cold(tls: &SearchTls, discarded: bool) {
    if let Some(recorder) = tls.recorder.borrow_mut().as_mut() {
        if discarded {
            recorder.clear_given();
        } else {
            recorder.count();
        }
    }
    tls.has_given.set(false);
}

#[cold]
#[inline(never)]
fn clear_captured_cold(tls: &SearchTls) {
    *tls.captured.borrow_mut() = None;
    tls.has_captured.set(false);
}

#[cold]
#[inline(never)]
#[allow(clippy::needless_pass_by_value)] // Keep Box drop out of the hot loop.
fn finish_unwind_cold(
    tls: &SearchTls,
    payload: Box<dyn Any + Send>,
    outer: Option<(String, String)>,
    count_labels: bool,
) -> Evaluation {
    let captured = if tls.has_captured.get() || outer.is_some() {
        tls.has_captured.set(outer.is_some());
        tls.captured.replace(outer)
    } else {
        None
    };
    let discarded = payload.is::<Discard>();
    if count_labels && tls.has_given.get() {
        finish_given_cold(tls, discarded);
    }
    if discarded {
        return Evaluation::Discarded;
    }
    let message = payload_message(payload.as_ref());
    // The record is the unwinding panic's only when the messages
    // agree: a panic the law caught itself may have left one
    // behind before it unwound with a payload of its own.
    let location = captured
        .filter(|(_, recorded)| *recorded == message)
        .map(|(location, _)| location);
    Evaluation::Fails(Failure::Panic { location, message })
}

#[cold]
#[inline(never)]
fn evaluate_with_outer_captured<A, V: Verdict>(
    tls: &SearchTls,
    law: &impl Fn(A) -> V,
    args: A,
    count_labels: bool,
) -> Evaluation {
    let outer = tls.captured.borrow_mut().take();
    tls.has_captured.set(false);
    let was_capturing = tls.capturing.replace(true);
    let result = panic::catch_unwind(AssertUnwindSafe(|| law(args).verdict()));
    tls.capturing.set(was_capturing);
    match result {
        Ok(Ok(())) => {
            tls.has_captured.set(outer.is_some());
            *tls.captured.borrow_mut() = outer;
            if count_labels && tls.has_given.get() {
                finish_given_cold(tls, false);
            }
            Evaluation::Holds
        }
        Ok(Err(failure)) => {
            tls.has_captured.set(outer.is_some());
            *tls.captured.borrow_mut() = outer;
            if count_labels && tls.has_given.get() {
                finish_given_cold(tls, false);
            }
            Evaluation::Fails(failure)
        }
        Err(payload) => finish_unwind_cold(tls, payload, outer, count_labels),
    }
}

/// Evaluate a law once, capturing a panic as a failure.
///
/// The capture state is saved and restored around the call, so a law
/// that itself runs a search (as minigun's self-tests do) keeps its own
/// panics captured.
#[inline]
fn evaluate<A, V: Verdict>(law: &impl Fn(A) -> V, args: A) -> Evaluation {
    SEARCH_TLS.with(|tls| evaluate_with_tls(tls, law, args, false))
}

#[inline]
fn evaluate_with_tls<A, V: Verdict>(
    tls: &SearchTls,
    law: &impl Fn(A) -> V,
    args: A,
    count_labels: bool,
) -> Evaluation {
    if count_labels && tls.has_given.get() {
        clear_given_cold(tls);
    }
    if tls.has_captured.get() {
        return evaluate_with_outer_captured(tls, law, args, count_labels);
    }
    let was_capturing = tls.capturing.replace(true);
    let result = panic::catch_unwind(AssertUnwindSafe(|| law(args).verdict()));
    tls.capturing.set(was_capturing);
    match result {
        Ok(Ok(())) => {
            if tls.has_captured.get() {
                clear_captured_cold(tls);
            }
            if count_labels && tls.has_given.get() {
                finish_given_cold(tls, false);
            }
            Evaluation::Holds
        }
        Ok(Err(failure)) => {
            if tls.has_captured.get() {
                clear_captured_cold(tls);
            }
            if count_labels && tls.has_given.get() {
                finish_given_cold(tls, false);
            }
            Evaluation::Fails(failure)
        }
        Err(payload) => finish_unwind_cold(tls, payload, None, count_labels),
    }
}

/// Arguments falsifying a law, rendered as text.
///
/// Plain data, so it can cross threads and be serialized.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct CounterExample {
    /// The counterexample's arguments, rendered with `Debug`.
    pub args: String,
    /// The counterexample's arguments by parameter name, when the
    /// property names them (as [`#[prop]`](macro@crate::prop) does);
    /// empty otherwise.
    pub arguments: Vec<Argument>,
    /// The zero-based index of the attempt that found it.
    pub attempt: usize,
    /// How the law failed on these arguments.
    pub failure: Failure,
    /// The shrink steps taken from the arguments first found.
    pub shrinks: usize,
    /// Whether shrinking reached a locally minimal counterexample;
    /// `false` when it stopped at its deadline.
    pub minimal: bool,
    /// The arguments first found followed by those of every accepted
    /// shrink step, ending with `args`; empty when the counterexample has
    /// not been shrunk yet, as when it is announced.
    pub path: Vec<String>,
    /// The arguments of each step of `path` by parameter name, when the
    /// property names them; empty otherwise.
    pub path_arguments: Vec<Vec<Argument>>,
    /// The seed of the earlier run whose recorded draw this
    /// counterexample replays, `attempt` being its index in that run;
    /// `None` when the search drew it.
    pub seed: Option<u64>,
}

/// An argument of a counterexample, by its parameter's name.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Argument {
    /// The parameter's name.
    pub name: String,
    /// The value rendered with `Debug` on one line.
    pub value: String,
    /// The value laid out over several lines, when the one-line form is
    /// longer than 72 characters and holds brackets that can break: as
    /// minigun-py lays out arguments with `pprint` at width 72, a bracket
    /// breaks only when it does not fit, its items one per line after it.
    /// A long string is not split, and `Debug` text that does not read
    /// as balanced brackets stays on one line.
    pub pretty: Option<String>,
}

impl Argument {
    /// The argument `value` of the parameter `name`.
    #[must_use]
    pub fn new<T: Debug + ?Sized>(name: &str, value: &T) -> Argument {
        let line = format!("{value:?}");
        let pretty = crate::layout::layout(&line);
        Argument {
            name: name.to_string(),
            value: line,
            pretty,
        }
    }
}

/// Renders arguments by parameter name.
pub(crate) type Render<A> = dyn Fn(&A) -> Vec<Argument>;

/// The outcome of a counterexample search.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Search {
    /// Attempts performed, discarded ones included.
    pub attempts: usize,
    /// Attempts whose arguments were rejected, by a filtered generator or
    /// by the law through [`assume`].
    pub discards: usize,
    /// The counterexample found, if any.
    pub counter_example: Option<CounterExample>,
    /// Per label given with [`label`] or [`cover`], the tested attempts
    /// that gave it.
    pub labels: BTreeMap<String, usize>,
    /// The requirements made with [`cover`], in the order they were first
    /// made.
    pub coverage: Vec<Coverage>,
    /// Replays of recorded draws on which the law was evaluated; a replay
    /// whose arguments the law rejects with [`assume`] is skipped.
    pub replayed: usize,
}

/// A failing draw recorded by an earlier run, drawn again, to evaluate
/// before a search's own attempts.
pub(crate) struct Replay<A> {
    /// The seed of the run that recorded it.
    pub(crate) seed: u64,
    /// The zero-based index of the attempt that drew it.
    pub(crate) attempt: usize,
    /// The arguments drawn again.
    pub(crate) dissection: Dissection<A>,
    /// The `Rng` state captured immediately before drawing this replay, so a
    /// respawned shrink worker can redraw it in `O(1)`.
    pub(crate) rng_state: [u64; 4],
}

/// Progress events emitted by [`search_with_progress`] and [`shrink_from`].
///
/// Passed explicitly rather than stored in a thread-local, so a law that runs
/// a nested search (such as `minigun::check`) never emits events into an outer
/// process-mode worker's IPC channel.
pub(crate) enum SearchEvent<'a> {
    /// About to evaluate recorded replay `index` (after `replayed` replays
    /// have already been evaluated), with the `Rng` state that draws it.
    TryingReplay {
        index: usize,
        replayed: usize,
        rng_state: [u64; 4],
    },
    /// About to call the law for recorded replay `index`.
    RunningReplay { index: usize },
    /// All recorded replays finished without failing; `replayed` is the
    /// exact count of non-discarded replays.
    ReplaysFinished { replayed: usize },
    /// About to draw attempt `attempt` (with `discards` prior discards) from
    /// `rng_state`.
    TryingDraw {
        attempt: usize,
        discards: usize,
        rng_state: [u64; 4],
    },
    /// About to call the law for attempt `attempt`.
    RunningAttempt { attempt: usize },
    /// About to advance `shrinks.next()` to build the next shrink candidate,
    /// clearing any previous `RunningShrink` attribution.
    PreparingShrink,
    /// About to call the law for immediate shrink child `index` of the
    /// current node.
    RunningShrink { index: usize },
    /// Shrinking accepted child `index` of the current node in-process.
    AcceptedShrink {
        index: usize,
        args: &'a str,
        arguments: &'a [Argument],
        failure: &'a Failure,
    },
}

/// Result of resuming shrinking from an already-accepted path in a dissection
/// (used by process mode's respawned shrink workers).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ShrinkOutcome {
    /// The root draw was discarded or `accepted_path` did not exist
    /// (non-deterministic generator).
    InvalidPath,
    /// Reached a local minimum (`minimal = true`) or stopped at `deadline`
    /// (`minimal = false`) without crashing. Carries the formatted node at
    /// `accepted_path` plus any further in-process accepted steps.
    Finished {
        node_args: String,
        node_arguments: Vec<Argument>,
        minimal: bool,
        steps: Vec<(usize, String, Vec<Argument>, Failure)>,
    },
}

impl Search {
    /// Attempts on which the law was evaluated.
    #[must_use]
    pub fn evaluations(&self) -> usize {
        self.attempts.saturating_sub(self.discards)
    }
}

/// Configuration for [`search_with_progress`].
pub(crate) struct SearchConfig<'a, A> {
    pub(crate) max_attempts: usize,
    pub(crate) deadline: Option<Instant>,
    pub(crate) shrink_deadline: Option<Instant>,
    pub(crate) render: Option<&'a Render<A>>,
    pub(crate) replays: Vec<Replay<A>>,
}

/// Callbacks for [`search_with_progress`].
#[derive(Default)]
pub(crate) struct SearchHooks<'a> {
    pub(crate) on_found: Option<&'a mut dyn FnMut(&CounterExample)>,
    pub(crate) progress: Option<&'a mut dyn FnMut(SearchEvent<'_>)>,
}

/// Parameters describing where and how to resume shrinking in [`shrink_from`].
pub(crate) struct ShrinkRequest<'a> {
    pub(crate) rng_state: [u64; 4],
    pub(crate) accepted_path: &'a [usize],
    pub(crate) start_index: usize,
    pub(crate) expected_failure: &'a Failure,
    pub(crate) deadline: Option<Instant>,
}

/// Callbacks for [`shrink_from`].
pub(crate) struct ShrinkHooks<'a> {
    pub(crate) on_node: &'a mut dyn FnMut(&str, &[Argument]),
    pub(crate) progress: Option<&'a mut dyn FnMut(SearchEvent<'_>)>,
}

/// Search for a counterexample to `law` over arguments drawn from
/// `generator`.
///
/// - `rng`: the property's random source, advanced by every attempt.
/// - `max_attempts`: the most attempts to make.
/// - `deadline`: an instant after which no further attempt starts once
///   the law has been evaluated [`MINIMUM_BASELINE`](crate::budget::MINIMUM_BASELINE)
///   times. Attempts continue past it until that many evaluations have
///   run (not counting discards), so a property started late in a run is
///   never starved; `max_attempts` bounds them.
/// - `shrink_deadline`: an instant after which no shrunk candidate is
///   evaluated.
/// - `on_found`: called with the counterexample as found, before it is
///   shrunk.
///
/// # Panics
///
/// When a generator's own functions panic (the function given to `map`
/// or `filter`, or `Clone` of a drawn value): such a panic is not a
/// failure of the law, and it propagates, with any recorder of an outer
/// search restored.
pub fn find_counter_example<A, V>(
    rng: &mut Rng,
    law: impl Fn(A) -> V,
    generator: &Generator<A>,
    max_attempts: usize,
    deadline: Option<Instant>,
    shrink_deadline: Option<Instant>,
    on_found: Option<&mut dyn FnMut(&CounterExample)>,
) -> Search
where
    A: Clone + Debug + 'static,
    V: Verdict,
{
    search_with_progress(
        rng,
        law,
        generator,
        SearchConfig {
            max_attempts,
            deadline,
            shrink_deadline,
            render: None,
            replays: Vec::new(),
        },
        SearchHooks {
            on_found,
            progress: None,
        },
    )
}

/// The first failing candidate found by replays or fresh draws, ready to trim.
struct FailedAttempt<A> {
    dissection: Dissection<A>,
    attempt: usize,
    failure: Failure,
    seed: Option<u64>,
}

/// Run recorded regressions before any fresh draws, returning
/// how many were evaluated (not discarded) and the first failing replay.
fn run_replays<'p, A, V>(
    law: &impl Fn(A) -> V,
    replays: Vec<Replay<A>>,
    mut progress: Option<&mut (dyn FnMut(SearchEvent<'_>) + 'p)>,
) -> (usize, Option<FailedAttempt<A>>)
where
    A: Clone + 'static,
    V: Verdict,
{
    if replays.is_empty() {
        return (0, None);
    }
    let _replaying = Recording::start(None);
    let mut replayed = 0;
    for (index, replay) in replays.into_iter().enumerate() {
        if let Some(progress) = progress.as_deref_mut() {
            progress(SearchEvent::TryingReplay {
                index,
                replayed,
                rng_state: replay.rng_state,
            });
        }
        let args = replay.dissection.head.clone();
        if let Some(progress) = progress.as_deref_mut() {
            progress(SearchEvent::RunningReplay { index });
        }
        match evaluate(law, args) {
            Evaluation::Discarded => {}
            Evaluation::Holds => replayed += 1,
            Evaluation::Fails(failure) => {
                replayed += 1;
                return (
                    replayed,
                    Some(FailedAttempt {
                        dissection: replay.dissection,
                        attempt: replay.attempt,
                        failure,
                        seed: Some(replay.seed),
                    }),
                );
            }
        }
    }
    if let Some(progress) = progress {
        progress(SearchEvent::ReplaysFinished { replayed });
    }
    (replayed, None)
}

/// [`find_counter_example`], naming arguments, replaying recorded draws, and
/// emitting explicit [`SearchEvent`] progress callbacks when configured.
#[allow(clippy::too_many_lines)]
pub(crate) fn search_with_progress<A, V>(
    rng: &mut Rng,
    law: impl Fn(A) -> V,
    generator: &Generator<A>,
    config: SearchConfig<'_, A>,
    mut hooks: SearchHooks<'_>,
) -> Search
where
    A: Clone + Debug + 'static,
    V: Verdict,
{
    let SearchConfig {
        max_attempts,
        deadline,
        shrink_deadline,
        render,
        replays,
    } = config;
    let arguments =
        |value: &A| render.map_or_else(Vec::new, |render| render(value));
    let _hook = HookGuard::acquire();
    // Replays come first, their labels unrecorded; the first that still
    // fails is the counterexample, and no attempt is made.
    let (replayed, mut failed) =
        run_replays(&law, replays, hooks.progress.as_deref_mut());
    let recording = Recording::start(Some(Recorder::default()));
    let limit = if failed.is_some() { 0 } else { max_attempts };
    let mut attempts = limit;
    let mut discards = 0;
    let pure = generator.is_pure();
    SEARCH_TLS.with(|tls| {
        for attempt in 0..limit {
            if attempt - discards >= crate::budget::MINIMUM_BASELINE
                && deadline.is_some_and(|deadline| Instant::now() >= deadline)
            {
                attempts = attempt;
                break;
            }
            let rng_state = if pure || hooks.progress.is_some() {
                rng.state()
            } else {
                [0; 4]
            };
            if let Some(progress) = hooks.progress.as_deref_mut() {
                progress(SearchEvent::TryingDraw {
                    attempt,
                    discards,
                    rng_state,
                });
            }
            let (args, dissection) = if pure {
                let Some(args) = generator.sample_head_pure(rng) else {
                    discards += 1;
                    continue;
                };
                (args, None)
            } else {
                let Some(dissection) = generator.sample(rng) else {
                    discards += 1;
                    continue;
                };
                let args = dissection.head.clone();
                (args, Some(dissection))
            };
            if let Some(progress) = hooks.progress.as_deref_mut() {
                progress(SearchEvent::RunningAttempt { attempt });
            }
            match evaluate_with_tls(tls, &law, args, true) {
                Evaluation::Holds => {}
                Evaluation::Discarded => discards += 1,
                Evaluation::Fails(failure) => {
                    let dissection = match dissection {
                        Some(d) => d,
                        None => generator
                            .sample(&mut Rng::from_state(rng_state))
                            .expect(
                                "pure generator redraw from saved state cannot discard",
                            ),
                    };
                    attempts = attempt + 1;
                    failed = Some(FailedAttempt {
                        dissection,
                        attempt,
                        failure,
                        seed: None,
                    });
                    break;
                }
            }
        }
    });
    let recorder = recording
        .finish()
        .expect("the search's recorder is installed until finished");
    let counter_example = failed.map(|failed| {
        let FailedAttempt {
            dissection,
            attempt,
            failure,
            seed,
        } = failed;
        if let Some(on_found) = hooks.on_found {
            on_found(&CounterExample {
                args: format!("{:?}", dissection.head),
                arguments: arguments(&dissection.head),
                attempt,
                failure: failure.clone(),
                shrinks: 0,
                minimal: true,
                path: Vec::new(),
                path_arguments: Vec::new(),
                seed,
            });
        }
        let mut found = trim(
            &law,
            dissection,
            (attempt, failure),
            shrink_deadline,
            &arguments,
            hooks.progress,
        );
        found.seed = seed;
        found
    });
    Search {
        attempts,
        discards,
        counter_example,
        labels: recorder.counts,
        coverage: recorder.coverage,
        replayed,
    }
}

/// Walk `accepted_path` from the dissection drawn by `rng_state`.
fn walk_dissection<A: Clone + 'static>(
    generator: &Generator<A>,
    rng_state: [u64; 4],
    accepted_path: &[usize],
) -> Option<Dissection<A>> {
    let mut rng = Rng::from_state(rng_state);
    let mut node = generator.sample(&mut rng)?;
    for &step in accepted_path {
        node = node.shrinks.iter().nth(step)?;
    }
    Some(node)
}

/// Controls for [`descend_shrinks`].
struct Descent<'a> {
    start_index: usize,
    deadline: Option<Instant>,
    progress: Option<&'a mut dyn FnMut(SearchEvent<'_>)>,
}

/// Walk from `node` to a locally minimal dissection failing in the same way,
/// notifying `on_accept` for each accepted shrink step. When `start_index > 0`,
/// skips the first `start_index` immediate children of the starting node only.
/// Returns `(final_failure, minimal)`.
fn descend_shrinks<A, V>(
    law: &impl Fn(A) -> V,
    mut node: Dissection<A>,
    mut failure: Failure,
    arguments: &dyn Fn(&A) -> Vec<Argument>,
    mut descent: Descent<'_>,
    mut on_accept: impl FnMut(usize, String, Vec<Argument>, &Failure),
) -> (Failure, bool)
where
    A: Clone + Debug + 'static,
    V: Verdict,
{
    let mut skip = descent.start_index;
    let minimal = 'descend: loop {
        let mut iter = node.shrinks.iter();
        let mut index = 0;
        if skip > 0 {
            if let Some(progress) = descent.progress.as_deref_mut() {
                progress(SearchEvent::PreparingShrink);
            }
            while index < skip {
                if iter.next().is_none() {
                    break 'descend true;
                }
                index += 1;
            }
            skip = 0;
        }
        loop {
            if let Some(progress) = descent.progress.as_deref_mut() {
                progress(SearchEvent::PreparingShrink);
            }
            let Some(child) = iter.next() else {
                break;
            };
            if descent
                .deadline
                .is_some_and(|deadline| Instant::now() >= deadline)
            {
                break 'descend false;
            }
            let args = child.head.clone();
            if let Some(progress) = descent.progress.as_deref_mut() {
                progress(SearchEvent::RunningShrink { index });
            }
            if let Evaluation::Fails(child_failure) = evaluate(law, args)
                && failure.same_kind(&child_failure)
            {
                node = child;
                failure = child_failure;
                let args = format!("{:?}", node.head);
                let named = arguments(&node.head);
                if let Some(progress) = descent.progress.as_deref_mut() {
                    progress(SearchEvent::AcceptedShrink {
                        index,
                        args: &args,
                        arguments: &named,
                        failure: &failure,
                    });
                }
                on_accept(index, args, named, &failure);
                continue 'descend;
            }
            index += 1;
        }
        break true;
    };
    (failure, minimal)
}

/// Resume shrinking from `request.accepted_path` in the dissection drawn by
/// `request.rng_state`, skipping the first `request.start_index` immediate
/// children of that node.
///
/// Calls `hooks.on_node` once with the formatted `(args, arguments)` of the
/// node at `accepted_path` before evaluating any child, so a supervisor always
/// has the accepted node's text even if child `start_index` crashes
/// immediately. Emits [`SearchEvent::PreparingShrink`] before advancing
/// `iter.next()`, [`SearchEvent::RunningShrink`] before calling `law`, and
/// [`SearchEvent::AcceptedShrink`] whenever an in-process candidate fails with
/// a failure matching `request.expected_failure` (for resuming non-crash
/// shrinks).
pub(crate) fn shrink_from<A, V>(
    law: &impl Fn(A) -> V,
    generator: &Generator<A>,
    render: Option<&Render<A>>,
    request: &ShrinkRequest<'_>,
    hooks: ShrinkHooks<'_>,
) -> ShrinkOutcome
where
    A: Clone + Debug + 'static,
    V: Verdict,
{
    let Some(node) =
        walk_dissection(generator, request.rng_state, request.accepted_path)
    else {
        return ShrinkOutcome::InvalidPath;
    };
    let arguments =
        |value: &A| render.map_or_else(Vec::new, |render| render(value));
    let node_args = format!("{:?}", node.head);
    let node_arguments = arguments(&node.head);
    (hooks.on_node)(&node_args, &node_arguments);

    let _hook = HookGuard::acquire();
    let _shrinking = Recording::start(None);
    let mut steps = Vec::new();
    let (_failure, minimal) = descend_shrinks(
        law,
        node,
        request.expected_failure.clone(),
        &arguments,
        Descent {
            start_index: request.start_index,
            deadline: request.deadline,
            progress: hooks.progress,
        },
        |index, args, named, failure| {
            steps.push((index, args, named, failure.clone()));
        },
    );
    ShrinkOutcome::Finished {
        node_args,
        node_arguments,
        minimal,
        steps,
    }
}

/// Walk to a locally minimal dissection failing in the same way. Each
/// candidate is evaluated once; the failure of the last accepted
/// candidate is kept, so the report matches the arguments shown. No
/// candidate is evaluated past the deadline.
fn trim<A, V>(
    law: &impl Fn(A) -> V,
    found: Dissection<A>,
    (attempt, found_failure): (usize, Failure),
    deadline: Option<Instant>,
    arguments: &dyn Fn(&A) -> Vec<Argument>,
    progress: Option<&mut dyn FnMut(SearchEvent<'_>)>,
) -> CounterExample
where
    A: Clone + Debug + 'static,
    V: Verdict,
{
    // Shrunk candidates' labels are not recorded.
    let _shrinking = Recording::start(None);
    let mut path = vec![format!("{:?}", found.head)];
    let mut path_arguments = vec![arguments(&found.head)];
    let (failure, minimal) = descend_shrinks(
        law,
        found,
        found_failure,
        arguments,
        Descent {
            start_index: 0,
            deadline,
            progress,
        },
        |_index, args, named, _failure| {
            path.push(args);
            path_arguments.push(named);
        },
    );
    let args = path.last().expect("path starts with found").clone();
    let final_arguments = path_arguments
        .last()
        .expect("path_arguments starts with found")
        .clone();
    CounterExample {
        args,
        arguments: final_arguments,
        attempt,
        failure,
        shrinks: path.len() - 1,
        minimal,
        seed: None,
        path,
        // Nothing is named without a renderer.
        path_arguments: if path_arguments.iter().all(Vec::is_empty) {
            Vec::new()
        } else {
            path_arguments
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CounterExample, Failure, Verdict, assume, discard, find_counter_example,
    };
    use crate::generate::{Generator, int_range, tuples, vecs};
    use crate::rng::Rng;
    use std::cell::Cell;
    use std::time::{Duration, Instant};

    fn search<A, V>(
        generator: &Generator<A>,
        max_attempts: usize,
        law: impl Fn(A) -> V,
    ) -> super::Search
    where
        A: Clone + std::fmt::Debug + 'static,
        V: Verdict,
    {
        find_counter_example(
            &mut Rng::seed(11),
            law,
            generator,
            max_attempts,
            None,
            None,
            None,
        )
    }

    #[test]
    fn verdicts_map_to_failures() {
        assert_eq!(true.verdict(), Ok(()));
        assert_eq!(false.verdict(), Err(Failure::False));
        assert_eq!(().verdict(), Ok(()));
        assert_eq!(Ok::<(), u8>(()).verdict(), Ok(()));
        assert_eq!(
            Err::<(), _>("no").verdict(),
            Err(Failure::Err("\"no\"".into()))
        );
    }

    #[test]
    fn integer_counterexamples_shrink_to_the_exact_boundary() {
        for threshold in [1, 37, 500] {
            let found = search(&int_range(0, 10_000), 200, |x| x < threshold)
                .counter_example
                .unwrap();
            assert_eq!(found.args, threshold.to_string());
            assert_eq!(found.failure, Failure::False);
            assert!(found.minimal);
            assert_eq!(found.path.last(), Some(&found.args));
            assert_eq!(found.shrinks + 1, found.path.len());
        }
    }

    #[test]
    fn list_counterexamples_shrink_to_the_shortest_list_of_zeros() {
        for length in 1..=4 {
            let found =
                search(&vecs(int_range(-50, 50)), 300, |xs: Vec<i32>| {
                    xs.len() < length
                })
                .counter_example
                .unwrap();
            assert_eq!(found.args, format!("{:?}", vec![0; length]));
        }
    }

    #[test]
    fn a_panic_shrinks_only_to_a_panic_at_the_same_location() {
        // Values above 100 panic at one location, values from 11 to 100
        // at another; a counterexample found above 100 stays above it.
        let law = |x: i32| {
            assert!(x <= 100, "big");
            assert!(x <= 10, "medium");
        };
        let found = search(&int_range(101, 10_000), 50, law)
            .counter_example
            .unwrap();
        assert_eq!(found.args, "101");
        let Failure::Panic { location, message } = &found.failure else {
            panic!("not a panic: {:?}", found.failure);
        };
        assert_eq!(message, "big");
        assert!(location.as_ref().unwrap().contains("search.rs"));
        // Found between 11 and 100, it shrinks to the boundary of the
        // other location.
        let found = search(&int_range(11, 100), 50, law)
            .counter_example
            .unwrap();
        assert_eq!(found.args, "11");
        let Failure::Panic { message, .. } = &found.failure else {
            panic!("not a panic: {:?}", found.failure);
        };
        assert_eq!(message, "medium");
    }

    #[test]
    fn a_false_result_does_not_shrink_into_a_panic() {
        // Values below 50 panic; the law is false from 50 to 99.
        let law = |x: i32| {
            assert!(x >= 50, "small");
            x >= 100
        };
        let found =
            search(&int_range(50, 99), 20, law).counter_example.unwrap();
        assert_eq!(found.args, "50");
        assert_eq!(found.failure, Failure::False);
    }

    #[test]
    fn errors_shrink_as_errors_keeping_the_last_message() {
        let law = |x: i32| if x < 7 { Ok(()) } else { Err(x) };
        let found = search(&int_range(0, 1000), 200, law)
            .counter_example
            .unwrap();
        assert_eq!(found.args, "7");
        assert_eq!(found.failure, Failure::Err("7".into()));
    }

    #[test]
    fn same_kind_compares_panics_by_location() {
        let panic_at = |location: &str, message: &str| Failure::Panic {
            location: Some(location.into()),
            message: message.into(),
        };
        assert!(panic_at("a:1:1", "x").same_kind(&panic_at("a:1:1", "y")));
        assert!(!panic_at("a:1:1", "x").same_kind(&panic_at("a:2:1", "x")));
        assert!(Failure::Err("a".into()).same_kind(&Failure::Err("b".into())));
        assert!(!Failure::False.same_kind(&Failure::Err("b".into())));
        assert!(!Failure::False.same_kind(&panic_at("a:1:1", "x")));

        let sigabrt = Failure::Crash {
            signal: Some(6),
            code: None,
        };
        let sigsegv = Failure::Crash {
            signal: Some(11),
            code: None,
        };
        let exit1 = Failure::Crash {
            signal: None,
            code: Some(1),
        };
        let exit2 = Failure::Crash {
            signal: None,
            code: Some(2),
        };
        let bare_crash = Failure::Crash {
            signal: None,
            code: None,
        };
        let timeout1 = Failure::Timeout {
            limit: Duration::from_millis(50),
        };
        let timeout2 = Failure::Timeout {
            limit: Duration::from_secs(2),
        };
        assert!(sigabrt.same_kind(&sigabrt));
        assert!(!sigabrt.same_kind(&sigsegv));
        assert!(exit1.same_kind(&exit1));
        assert!(!exit1.same_kind(&exit2));
        assert!(!sigabrt.same_kind(&exit1));
        assert!(bare_crash.same_kind(&bare_crash));
        assert!(!bare_crash.same_kind(&sigabrt));
        assert!(!bare_crash.same_kind(&exit1));
        assert!(timeout1.same_kind(&timeout2));
        assert!(!sigabrt.same_kind(&timeout1));
        assert!(!Failure::False.same_kind(&sigabrt));
        assert!(!Failure::False.same_kind(&timeout1));
        assert!(!panic_at("a:1:1", "x").same_kind(&sigabrt));
    }

    #[test]
    fn a_law_that_always_holds_has_no_counterexample() {
        let result = search(&int_range(0, 9), 37, |_| true);
        assert_eq!((result.attempts, result.discards), (37, 0));
        assert!(result.counter_example.is_none());
    }

    #[test]
    fn a_search_stops_at_the_attempt_that_finds_a_counterexample() {
        let calls = Cell::new(0);
        let result = search(&int_range(0, 9), 100, |_| {
            calls.set(calls.get() + 1);
            calls.get() < 5
        });
        let found = result.counter_example.unwrap();
        assert_eq!(
            (found.attempt, result.attempts, result.discards),
            (4, 5, 0)
        );
    }

    #[test]
    fn rejected_draws_and_assumptions_are_discards() {
        let never = int_range(0, 9).filter(|_| false);
        let result = search(&never, 20, |_| true);
        assert_eq!(
            (result.attempts, result.discards, result.evaluations()),
            (20, 20, 0)
        );
        let result = search(&int_range(0, 9), 20, |_| -> bool { discard() });
        assert_eq!((result.discards, result.evaluations()), (20, 0));
        let result = search(&int_range(0, 9), 200, |x| {
            assume(x % 2 == 0);
            true
        });
        assert!(result.discards > 0 && result.discards < 200);
    }

    #[test]
    fn assumptions_are_respected_while_shrinking() {
        let pairs = tuples((int_range(0, 1000), int_range(0, 1000)));
        let found = search(&pairs, 500, |(x, y)| {
            assume(x > y);
            x < 300
        })
        .counter_example
        .unwrap();
        assert_eq!(found.args, "(300, 0)");
    }

    #[test]
    fn attempts_continue_past_the_deadline_until_minimum_baseline() {
        let past = Some(Instant::now());
        let mut rng = Rng::seed(3);
        let half = int_range(0, 9).filter(|x| x % 2 == 0);
        let result = find_counter_example(
            &mut rng,
            |_| true,
            &half,
            100,
            past,
            None,
            None,
        );
        assert_eq!(result.evaluations(), crate::budget::MINIMUM_BASELINE);
        assert!(result.attempts < 100);

        // max_attempts below MINIMUM_BASELINE (including 0) bounds the floor.
        for limit in [0, 4] {
            let small = find_counter_example(
                &mut Rng::seed(3),
                |_| true,
                &int_range(0, 9),
                limit,
                past,
                None,
                None,
            );
            assert_eq!(small.attempts, limit);
            assert_eq!(small.evaluations(), limit);
        }

        // Discards cannot push past max_attempts.
        let calls = std::cell::Cell::new(0usize);
        let mostly_discarded = find_counter_example(
            &mut Rng::seed(3),
            |_| {
                let n = calls.get() + 1;
                calls.set(n);
                if n <= 95 {
                    discard();
                }
                true
            },
            &int_range(0, 9),
            100,
            past,
            None,
            None,
        );
        assert_eq!(mostly_discarded.attempts, 100);
        assert_eq!(mostly_discarded.discards, 95);
        assert_eq!(mostly_discarded.evaluations(), 5);
    }

    #[test]
    fn past_the_shrink_deadline_the_counterexample_is_not_minimal() {
        let past = Instant::now().checked_sub(Duration::from_secs(1));
        let mut found = Vec::new();
        let mut on_found =
            |example: &CounterExample| found.push(example.clone());
        let result = find_counter_example(
            &mut Rng::seed(5),
            |x: i32| x < 10,
            &int_range(100, 1000),
            10,
            None,
            past,
            Some(&mut on_found),
        );
        let example = result.counter_example.unwrap();
        assert!(!example.minimal);
        assert_eq!(example.shrinks, 0);
        assert_eq!(example.path, std::slice::from_ref(&example.args));
        // Announced as found, before shrinking, with an empty path.
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].args, example.args);
        assert_eq!(found[0].path, Vec::<String>::new());
    }

    #[test]
    fn a_law_running_a_search_keeps_its_own_panics_captured() {
        let found = search(&int_range(0, 1000), 100, |x| {
            let inner = search(&int_range(0, 9), 20, |y| y < 5);
            assert!(inner.counter_example.is_some());
            assert!(x < 10, "outer");
        })
        .counter_example
        .unwrap();
        assert_eq!(found.args, "10");
        let Failure::Panic { location, message } = &found.failure else {
            panic!("not a panic: {:?}", found.failure);
        };
        assert_eq!(message, "outer");
        assert!(location.is_some());
    }

    #[test]
    fn a_panic_the_law_caught_is_not_blamed_for_a_later_one() {
        let found = search(&int_range(0, 9), 5, |_| -> bool {
            let _ = std::panic::catch_unwind(|| panic!("caught"));
            std::panic::resume_unwind(Box::new(42u8));
        })
        .counter_example
        .unwrap();
        assert_eq!(
            found.failure,
            Failure::Panic {
                location: None,
                message: "Box<dyn Any>".into()
            }
        );
    }

    #[test]
    fn results_are_plain_data_that_crosses_threads() {
        fn send<T: Send + 'static>() {}
        send::<CounterExample>();
        send::<super::Search>();
        send::<crate::specify::Outcome>();
    }

    #[test]
    fn panics_outside_laws_still_reach_the_previous_hook() {
        // A search leaves the process's hook in place: a panic outside a
        // law, here caught, unwinds as usual.
        let _ = search(&int_range(0, 9), 5, |x| x < 3);
        let caught = std::panic::catch_unwind(|| panic!("outside"));
        assert!(caught.is_err());
    }

    struct ShrinkFixture {
        generator: Generator<(i32, Vec<i32>)>,
        expected: CounterExample,
        rng_state: [u64; 4],
        accepted_indices: Vec<usize>,
    }

    fn shrink_baseline_fixture() -> ShrinkFixture {
        let generator = tuples((int_range(0, 500), vecs(int_range(0, 9))));
        let render = |pair: &(i32, Vec<i32>)| {
            vec![
                super::Argument::new("x", &pair.0),
                super::Argument::new("xs", &pair.1),
            ]
        };
        let mut rng = Rng::seed(19);
        let mut captured_state = None;
        let mut accepted_indices = Vec::new();
        let baseline = super::search_with_progress(
            &mut rng,
            |(x, xs): (i32, Vec<i32>)| x < 42 || xs.len() < 3,
            &generator,
            super::SearchConfig {
                max_attempts: 500,
                deadline: None,
                shrink_deadline: None,
                render: Some(&render),
                replays: Vec::new(),
            },
            super::SearchHooks {
                on_found: None,
                progress: Some(&mut |event| match event {
                    super::SearchEvent::TryingDraw { rng_state, .. } => {
                        captured_state = Some(rng_state);
                    }
                    super::SearchEvent::AcceptedShrink { index, .. } => {
                        accepted_indices.push(index);
                    }
                    _ => {}
                }),
            },
        );
        ShrinkFixture {
            generator,
            expected: baseline.counter_example.expect("counterexample"),
            rng_state: captured_state.expect("captured rng state"),
            accepted_indices,
        }
    }

    fn shrink_req<'a>(
        rng_state: [u64; 4],
        accepted_path: &'a [usize],
        start_index: usize,
        expected_failure: &'a Failure,
    ) -> super::ShrinkRequest<'a> {
        super::ShrinkRequest {
            rng_state,
            accepted_path,
            start_index,
            expected_failure,
            deadline: None,
        }
    }

    #[test]
    fn shrink_from_matches_in_process_trim_across_respawns() {
        let ShrinkFixture {
            generator,
            expected,
            rng_state,
            accepted_indices,
        } = shrink_baseline_fixture();
        let render = |pair: &(i32, Vec<i32>)| {
            vec![
                super::Argument::new("x", &pair.0),
                super::Argument::new("xs", &pair.1),
            ]
        };
        let law = |(x, xs): (i32, Vec<i32>)| x < 42 || xs.len() < 3;
        assert_ne!(accepted_indices, [] as [usize; 0]);

        let mut root_node = None;
        let outcome = super::shrink_from(
            &law,
            &generator,
            Some(&render),
            &shrink_req(rng_state, &[], 0, &Failure::False),
            super::ShrinkHooks {
                on_node: &mut |args, arguments| {
                    root_node = Some((args.to_string(), arguments.to_vec()));
                },
                progress: None,
            },
        );
        let super::ShrinkOutcome::Finished {
            node_args,
            node_arguments,
            minimal,
            steps,
        } = outcome
        else {
            panic!("expected Finished");
        };
        assert!(minimal);
        assert_eq!(root_node, Some((node_args.clone(), node_arguments)));
        assert_eq!(steps.len(), expected.shrinks);
        let mut rebuilt_path = vec![node_args];
        rebuilt_path.extend(steps.iter().map(|(_, a, _, _)| a.clone()));
        assert_eq!(rebuilt_path, expected.path);
        assert_eq!(
            steps.last().map(|(_, a, _, _)| a.as_str()),
            Some(expected.args.as_str())
        );

        let mut path = Vec::new();
        let crash = Failure::Crash {
            signal: Some(6),
            code: None,
        };
        for &idx in &accepted_indices {
            let mut first_run = None;
            let step_outcome = super::shrink_from(
                &law,
                &generator,
                Some(&render),
                &shrink_req(rng_state, &path, idx, &crash),
                super::ShrinkHooks {
                    on_node: &mut |_, _| {},
                    progress: Some(&mut |event| {
                        if let super::SearchEvent::RunningShrink { index } =
                            event
                        {
                            first_run.get_or_insert(index);
                        }
                    }),
                },
            );
            assert!(matches!(
                step_outcome,
                super::ShrinkOutcome::Finished { minimal: true, .. }
            ));
            assert_eq!(first_run, Some(idx));
            path.push(idx);
        }
        let mut final_node = None;
        let final_outcome = super::shrink_from(
            &law,
            &generator,
            Some(&render),
            &shrink_req(rng_state, &path, 0, &crash),
            super::ShrinkHooks {
                on_node: &mut |args, arguments| {
                    final_node = Some((args.to_string(), arguments.to_vec()));
                },
                progress: None,
            },
        );
        assert!(matches!(
            final_outcome,
            super::ShrinkOutcome::Finished { minimal: true, .. }
        ));
        assert_eq!(final_node, Some((expected.args, expected.arguments)));
    }

    #[test]
    fn shrink_from_handles_invalid_paths_deadlines_and_skips() {
        let generator = int_range(0, 100);
        let rng_state = Rng::seed(5).state();
        let law = |x: i32| x < 10;

        assert_eq!(
            super::shrink_from(
                &law,
                &generator,
                None,
                &super::ShrinkRequest {
                    rng_state,
                    accepted_path: &[999_999],
                    start_index: 0,
                    expected_failure: &Failure::False,
                    deadline: None,
                },
                super::ShrinkHooks {
                    on_node: &mut |_, _| {
                        panic!("on_node must not run for InvalidPath")
                    },
                    progress: None,
                },
            ),
            super::ShrinkOutcome::InvalidPath
        );
        let empty_gen = int_range(0, 9).filter(|_| false);
        assert_eq!(
            super::shrink_from(
                &|_: i32| false,
                &empty_gen,
                None,
                &super::ShrinkRequest {
                    rng_state,
                    accepted_path: &[],
                    start_index: 0,
                    expected_failure: &Failure::False,
                    deadline: None,
                },
                super::ShrinkHooks {
                    on_node: &mut |_, _| {
                        panic!("on_node must not run for discarded root")
                    },
                    progress: None,
                },
            ),
            super::ShrinkOutcome::InvalidPath
        );
        let expired = Instant::now().checked_sub(Duration::from_secs(1));
        assert!(matches!(
            super::shrink_from(
                &law,
                &generator,
                None,
                &super::ShrinkRequest {
                    rng_state,
                    accepted_path: &[],
                    start_index: 0,
                    expected_failure: &Failure::False,
                    deadline: expired,
                },
                super::ShrinkHooks {
                    on_node: &mut |_, _| {},
                    progress: None,
                },
            ),
            super::ShrinkOutcome::Finished {
                minimal: false,
                steps,
                ..
            } if steps.is_empty()
        ));
    }

    #[test]
    fn shrink_from_skip_resets_child_index_and_handles_exhaustion() {
        let generator = int_range(0, 100);
        let rng_state = Rng::seed(5).state();
        let law = |x: i32| x < 10;
        let expired = Instant::now().checked_sub(Duration::from_secs(1));
        assert!(matches!(
            super::shrink_from(
                &law,
                &generator,
                None,
                &super::ShrinkRequest {
                    rng_state,
                    accepted_path: &[],
                    start_index: 100_000,
                    expected_failure: &Failure::False,
                    deadline: expired,
                },
                super::ShrinkHooks {
                    on_node: &mut |_, _| {},
                    progress: None,
                },
            ),
            super::ShrinkOutcome::Finished {
                minimal: true,
                steps,
                ..
            } if steps.is_empty()
        ));
        // skip == children.len() past deadline also reports minimal = true.
        let child_count = {
            let mut r = Rng::from_state(rng_state);
            generator.sample(&mut r).unwrap().shrinks.iter().count()
        };
        assert!(matches!(
            super::shrink_from(
                &law,
                &generator,
                None,
                &super::ShrinkRequest {
                    rng_state,
                    accepted_path: &[],
                    start_index: child_count,
                    expected_failure: &Failure::False,
                    deadline: expired,
                },
                super::ShrinkHooks {
                    on_node: &mut |_, _| {},
                    progress: None,
                },
            ),
            super::ShrinkOutcome::Finished {
                minimal: true,
                steps,
                ..
            } if steps.is_empty()
        ));
        // Starting with skip > 0 and accepting a shrink resets child index to
        // 0 on the new node.
        let mut run_indices = Vec::new();
        let mut accepted = Vec::new();
        let skipped = super::shrink_from(
            &law,
            &generator,
            None,
            &super::ShrinkRequest {
                rng_state,
                accepted_path: &[],
                start_index: 1,
                expected_failure: &Failure::False,
                deadline: None,
            },
            super::ShrinkHooks {
                on_node: &mut |_, _| {},
                progress: Some(&mut |event| match event {
                    super::SearchEvent::RunningShrink { index } => {
                        run_indices.push(index);
                    }
                    super::SearchEvent::AcceptedShrink { index, .. } => {
                        accepted.push(index);
                    }
                    _ => {}
                }),
            },
        );
        assert!(matches!(
            skipped,
            super::ShrinkOutcome::Finished { minimal: true, .. }
        ));
        assert_eq!(run_indices.first().copied(), Some(1));
        assert_ne!(accepted, [] as [usize; 0]);
        assert!(run_indices.contains(&0));
    }

    #[test]
    fn progress_events_track_discards_and_ignore_nested_searches() {
        let mut log = Vec::new();
        let mut rng = Rng::seed(7);
        let generator = int_range(0, 20).filter(|&x| x % 2 == 0);
        let result = super::search_with_progress(
            &mut rng,
            |x: i32| {
                let inner = find_counter_example(
                    &mut Rng::seed(1),
                    |y: i32| y < 5,
                    &int_range(0, 9),
                    20,
                    None,
                    None,
                    None,
                );
                assert!(inner.counter_example.is_some());
                x < 10
            },
            &generator,
            super::SearchConfig {
                max_attempts: 50,
                deadline: None,
                shrink_deadline: None,
                render: None,
                replays: Vec::new(),
            },
            super::SearchHooks {
                on_found: None,
                progress: Some(&mut |event| match event {
                    super::SearchEvent::TryingDraw {
                        attempt,
                        discards,
                        ..
                    } => log.push(format!("D:{attempt}:{discards}")),
                    super::SearchEvent::RunningAttempt { attempt } => {
                        log.push(format!("A:{attempt}"));
                    }
                    super::SearchEvent::PreparingShrink => {
                        log.push("P".to_string());
                    }
                    super::SearchEvent::RunningShrink { index } => {
                        log.push(format!("S:{index}"));
                    }
                    super::SearchEvent::AcceptedShrink { index, .. } => {
                        log.push(format!("OK:{index}"));
                    }
                    super::SearchEvent::TryingReplay { .. }
                    | super::SearchEvent::RunningReplay { .. }
                    | super::SearchEvent::ReplaysFinished { .. } => {
                        log.push("R".to_string());
                    }
                }),
            },
        );
        let found = result.counter_example.expect("failing draw");
        assert_eq!(found.args, "10");
        // Every RunningAttempt was preceded by a TryingDraw for the same
        // attempt, and every RunningShrink was preceded by PreparingShrink.
        for pair in log.windows(2) {
            if let Some(attempt) = pair[1].strip_prefix("A:") {
                assert!(
                    pair[0].starts_with(&format!("D:{attempt}:")),
                    "{log:?}"
                );
            }
            if pair[1].starts_with("S:") {
                assert_eq!(pair[0], "P", "{log:?}");
            }
        }
        // Final TryingDraw reported the exact discard count before the failing
        // attempt, there were no inner-search D: events, and no replay events
        // were emitted.
        assert!(log.iter().all(|entry| entry != "R"));
        let draw_count = log.iter().filter(|e| e.starts_with("D:")).count();
        assert_eq!(draw_count, result.attempts);
        assert!(
            log.contains(&format!("D:{}:{}", found.attempt, result.discards))
        );
        assert!(log.contains(&format!("A:{}", found.attempt)));
        assert!(log.iter().any(|entry| entry.starts_with("OK:")));
    }

    #[test]
    fn failure_display_and_coverage_eq_cover_all_variants_and_nan() {
        assert_ne!(Failure::False.to_string(), "");
        assert!(Failure::Err("bad".to_string()).to_string().contains("bad"));
        assert!(
            Failure::Panic {
                location: None,
                message: "boom".to_string(),
            }
            .to_string()
            .contains("boom")
        );
        assert!(
            Failure::Timeout {
                limit: Duration::from_secs(2),
            }
            .to_string()
            .contains("2s")
        );

        let a = super::Coverage::new("pos", 0.5);
        let b = super::Coverage::new("pos", 0.5);
        let diff_name = super::Coverage::new("neg", 0.5);
        let diff_frac = super::Coverage::new("pos", 0.25);
        let nan_a = super::Coverage::new("x", f64::NAN);
        let nan_b = super::Coverage::new("x", f64::NAN);
        assert_eq!(a, b);
        assert_ne!(a, diff_name);
        assert_ne!(a, diff_frac);
        assert_eq!(nan_a, nan_b);
        assert_ne!(nan_a, a);
        assert_ne!(
            super::Coverage::new("x", f64::NAN),
            super::Coverage::new("x", 0.5)
        );
    }

    #[test]
    fn cover_and_label_record_counts_and_reject_conflicting_requirements() {
        let mut rng = Rng::seed(3);
        let result = find_counter_example(
            &mut rng,
            |x: i32| {
                super::label("seen");
                super::cover(0.2, x >= 0, "nonneg");
                // Repeated identical requirement is allowed and deduplicated.
                super::cover(0.2, x >= 0, "nonneg");
                true
            },
            &int_range(-10, 10),
            40,
            None,
            None,
            None,
        );
        assert_eq!(result.labels.get("seen"), Some(&40));
        assert_eq!(result.coverage, vec![super::Coverage::new("nonneg", 0.2)]);
        let nonneg_count = *result.labels.get("nonneg").unwrap_or(&0);
        assert!(nonneg_count > 1 && nonneg_count < 40);

        // Conflicting cover requirements fail the law with a clear panic.
        let conflict = find_counter_example(
            &mut Rng::seed(1),
            |_: i32| {
                super::cover(0.2, true, "dup");
                super::cover(0.5, true, "dup");
                true
            },
            &int_range(0, 5),
            5,
            None,
            None,
            None,
        );
        let ce = conflict.counter_example.expect("conflicting cover panics");
        assert!(
            ce.failure
                .to_string()
                .contains("a label has one requirement")
        );
    }

    #[test]
    fn hook_guard_tracks_nesting_and_restores_previous_hook() {
        // Repeated acquire/drop cycles must not leak user counts.
        for _ in 0..100 {
            let g1 = super::HookGuard::acquire();
            let g2 = super::HookGuard::acquire();
            assert!(super::HOOK.lock().unwrap().users >= 2);
            assert!(super::HOOK.lock().unwrap().previous.is_some());
            drop(g2);
            drop(g1);
        }
        assert!(super::HOOK.lock().unwrap().users < 64);

        // Once all active searches finish (users == 0), the previous hook
        // must be restored (previous.is_none()).
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let state = super::HOOK.lock().unwrap();
            if state.users == 0 {
                assert!(
                    state.previous.is_none(),
                    "HookGuard leaked previous hook when users reached 0"
                );
                break;
            }
            drop(state);
            assert!(
                Instant::now() < deadline,
                "HOOK.users never returned to 0"
            );
            std::thread::yield_now();
        }
    }

    #[test]
    fn shrink_from_tracks_exact_indices_and_preparing_events() {
        let generator = int_range(0i32, 100);
        let mut rng = Rng::seed(9);
        let state = loop {
            let s = rng.state();
            if generator.sample(&mut rng).unwrap().head >= 50 {
                break s;
            }
        };
        let law = |x: i32| x < 50;
        let mut prev_preparing = false;
        let mut prep_zero = 0usize;
        let out = super::shrink_from(
            &law,
            &generator,
            None,
            &super::ShrinkRequest {
                rng_state: state,
                accepted_path: &[],
                start_index: 0,
                expected_failure: &Failure::False,
                deadline: None,
            },
            super::ShrinkHooks {
                on_node: &mut |_, _| {},
                progress: Some(&mut |ev| {
                    let is_prep =
                        matches!(ev, super::SearchEvent::PreparingShrink);
                    assert!(
                        !(prev_preparing && is_prep),
                        "start_index == 0 must not emit consecutive PreparingShrink events"
                    );
                    prev_preparing = is_prep;
                    if is_prep {
                        prep_zero += 1;
                    }
                }),
            },
        );
        let super::ShrinkOutcome::Finished { steps, minimal, .. } = out else {
            panic!("expected Finished");
        };
        assert!(minimal);
        // At least one step must accept a child at index > 0 (since child 0 is
        // target 0, which holds!).
        assert!(steps.iter().any(|(idx, ..)| *idx > 0));
        // Skipping index 0 still finishes minimally and emits one fewer inner
        // PreparingShrink plus the skip PreparingShrink (equal total count).
        let mut prep_skip = 0usize;
        let out_skip = super::shrink_from(
            &law,
            &generator,
            None,
            &super::ShrinkRequest {
                rng_state: state,
                accepted_path: &[],
                start_index: 1,
                expected_failure: &Failure::False,
                deadline: None,
            },
            super::ShrinkHooks {
                on_node: &mut |_, _| {},
                progress: Some(&mut |ev| {
                    if matches!(ev, super::SearchEvent::PreparingShrink) {
                        prep_skip += 1;
                    }
                }),
            },
        );
        assert!(matches!(
            out_skip,
            super::ShrinkOutcome::Finished { minimal: true, .. }
        ));
        assert_eq!(prep_skip, prep_zero);
    }

    #[test]
    fn payload_message_formats_str_string_and_other_payloads() {
        let s: Box<dyn std::any::Any + Send> = Box::new("boom");
        assert_eq!(super::payload_message(&*s), "boom");
        let owned: Box<dyn std::any::Any + Send> =
            Box::new(String::from("bang"));
        assert_eq!(super::payload_message(&*owned), "bang");
        let other: Box<dyn std::any::Any + Send> = Box::new(42_u32);
        assert_eq!(super::payload_message(&*other), "Box<dyn Any>");
    }

    fn record_shrink_event(log: &mut Vec<String>, ev: &super::SearchEvent<'_>) {
        match ev {
            super::SearchEvent::PreparingShrink => log.push("P".to_string()),
            super::SearchEvent::RunningShrink { index } => {
                log.push(format!("S:{index}"));
            }
            super::SearchEvent::AcceptedShrink {
                index,
                args,
                arguments,
                failure,
            } => {
                log.push(format!(
                    "A:{index}:{args}:{}:{failure}",
                    arguments.len()
                ));
            }
            _ => {}
        }
    }

    #[test]
    fn trim_and_shrink_from_emit_identical_events_and_paths() {
        let generator = tuples((int_range(0i32, 80), int_range(0i32, 80)));
        let law = |(a, b): (i32, i32)| a + b < 60;
        let render = |(a, b): &(i32, i32)| {
            vec![super::Argument::new("a", a), super::Argument::new("b", b)]
        };

        let mut fail_state = None;
        let mut trim_events = Vec::new();
        let result = super::search_with_progress(
            &mut Rng::seed(19),
            law,
            &generator,
            super::SearchConfig {
                max_attempts: 200,
                deadline: None,
                shrink_deadline: None,
                render: Some(&render),
                replays: Vec::new(),
            },
            super::SearchHooks {
                on_found: None,
                progress: Some(&mut |ev| {
                    if let super::SearchEvent::TryingDraw {
                        rng_state, ..
                    } = ev
                    {
                        fail_state = Some(rng_state);
                    } else {
                        record_shrink_event(&mut trim_events, &ev);
                    }
                }),
            },
        );
        let ce = result.counter_example.expect("failing draw");
        let state = fail_state.expect("captured rng state");

        let mut shrink_events = Vec::new();
        let mut node_seen = None;
        let out = super::shrink_from(
            &law,
            &generator,
            Some(&render),
            &shrink_req(state, &[], 0, &Failure::False),
            super::ShrinkHooks {
                on_node: &mut |args, arguments| {
                    node_seen = Some((args.to_string(), arguments.to_vec()));
                },
                progress: Some(&mut |ev| {
                    record_shrink_event(&mut shrink_events, &ev);
                }),
            },
        );
        let super::ShrinkOutcome::Finished {
            node_args,
            node_arguments,
            minimal,
            steps,
        } = out
        else {
            panic!("expected Finished");
        };
        assert_eq!(
            node_seen,
            Some((node_args.clone(), node_arguments.clone()))
        );
        assert_eq!(shrink_events, trim_events);
        assert_eq!(minimal, ce.minimal);
        assert_eq!(steps.len(), ce.shrinks);

        let mut expected_path = vec![node_args];
        let mut expected_path_args = vec![node_arguments];
        for (_, args, named, _) in &steps {
            expected_path.push(args.clone());
            expected_path_args.push(named.clone());
        }
        assert_eq!(expected_path, ce.path);
        assert_eq!(expected_path_args, ce.path_arguments);
        assert_eq!(expected_path.last().unwrap(), &ce.args);
        assert_eq!(expected_path_args.last().unwrap(), &ce.arguments);

        let past_end = super::shrink_from(
            &law,
            &generator,
            Some(&render),
            &shrink_req(state, &[], 10_000, &Failure::False),
            super::ShrinkHooks {
                on_node: &mut |_, _| {},
                progress: None,
            },
        );
        assert!(matches!(
            past_end,
            super::ShrinkOutcome::Finished {
                minimal: true,
                ref steps,
                ..
            } if steps.is_empty()
        ));
    }

    fn verify_trim_vs_shrink_from<V: Verdict>(
        seed: u64,
        generator: &Generator<(i32, Vec<i32>)>,
        law: impl Fn((i32, Vec<i32>)) -> V,
        split_at: usize,
    ) -> bool {
        let render = |pair: &(i32, Vec<i32>)| {
            vec![
                super::Argument::new("x", &pair.0),
                super::Argument::new("xs", &pair.1),
            ]
        };
        let mut rng = Rng::seed(seed);
        let mut fail_state = None;
        let mut trim_events = Vec::new();
        let result = super::search_with_progress(
            &mut rng,
            &law,
            generator,
            super::SearchConfig {
                max_attempts: 200,
                deadline: None,
                shrink_deadline: None,
                render: Some(&render),
                replays: Vec::new(),
            },
            super::SearchHooks {
                on_found: None,
                progress: Some(&mut |ev| {
                    if let super::SearchEvent::TryingDraw {
                        rng_state, ..
                    } = ev
                    {
                        fail_state = Some(rng_state);
                    } else {
                        record_shrink_event(&mut trim_events, &ev);
                    }
                }),
            },
        );
        let Some(ce) = result.counter_example else {
            return true;
        };
        let state = fail_state.expect("captured rng state");
        let mut shrink_events = Vec::new();
        let super::ShrinkOutcome::Finished {
            node_args,
            node_arguments,
            minimal,
            steps,
        } = super::shrink_from(
            &law,
            generator,
            Some(&render),
            &shrink_req(state, &[], 0, &ce.failure),
            super::ShrinkHooks {
                on_node: &mut |_, _| {},
                progress: Some(&mut |ev| {
                    record_shrink_event(&mut shrink_events, &ev);
                }),
            },
        )
        else {
            return false;
        };
        let mut path = vec![node_args];
        let mut path_args = vec![node_arguments];
        for (_, a, named, _) in &steps {
            path.push(a.clone());
            path_args.push(named.clone());
        }
        if !(shrink_events == trim_events
            && minimal == ce.minimal
            && steps.len() == ce.shrinks
            && path == ce.path
            && path_args == ce.path_arguments)
        {
            return false;
        }
        let prefix_len = if steps.is_empty() {
            0
        } else {
            split_at % steps.len()
        };
        let prefix: Vec<usize> =
            steps[..prefix_len].iter().map(|(idx, ..)| *idx).collect();
        verify_mid_shrink_resume(&law, generator, &render, state, &ce, &prefix)
    }

    fn verify_mid_shrink_resume<V: Verdict>(
        law: &impl Fn((i32, Vec<i32>)) -> V,
        generator: &Generator<(i32, Vec<i32>)>,
        render: &super::Render<(i32, Vec<i32>)>,
        state: [u64; 4],
        ce: &CounterExample,
        prefix: &[usize],
    ) -> bool {
        let super::ShrinkOutcome::Finished {
            node_args: mid_args,
            minimal: mid_minimal,
            steps: tail,
            ..
        } = super::shrink_from(
            law,
            generator,
            Some(render),
            &shrink_req(state, prefix, 0, &ce.failure),
            super::ShrinkHooks {
                on_node: &mut |_, _| {},
                progress: None,
            },
        )
        else {
            return false;
        };
        let resumed_final = tail
            .last()
            .map_or(mid_args.as_str(), |(_, a, ..)| a.as_str());
        mid_minimal == ce.minimal
            && prefix.len() + tail.len() == ce.shrinks
            && resumed_final == ce.args
    }

    #[test]
    fn trim_and_shrink_from_agree_across_seeds_laws_and_resumes() {
        let input = tuples((
            crate::generate::ints::<u64>(),
            int_range(1i32, 80),
            int_range(1usize, 3),
            int_range(0u8, 2),
            int_range(0usize, 16),
        ));
        crate::check_with_seed(
            crate::prop(
                "trim and shrink_from agree across seeds, verdicts, and resumes",
                input,
                |(seed, threshold, min_len, kind, split): (
                    u64,
                    i32,
                    usize,
                    u8,
                    usize,
                )| {
                    let generator = tuples((
                        int_range(0, 120),
                        crate::generate::bounded_vecs(0, 5, int_range(-20, 20)),
                    ));
                    match kind {
                        0 => verify_trim_vs_shrink_from(
                            seed,
                            &generator,
                            move |(x, xs): (i32, Vec<i32>)| {
                                x < threshold || xs.len() < min_len
                            },
                            split,
                        ),
                        1 => verify_trim_vs_shrink_from(
                            seed,
                            &generator,
                            move |(x, xs): (i32, Vec<i32>)| {
                                if x < threshold || xs.len() < min_len {
                                    Ok(())
                                } else {
                                    Err(x)
                                }
                            },
                            split,
                        ),
                        _ => verify_trim_vs_shrink_from(
                            seed,
                            &generator,
                            move |(x, xs): (i32, Vec<i32>)| {
                                assert!(
                                    x < threshold || xs.len() < min_len,
                                    "boom {x}"
                                );
                            },
                            split,
                        ),
                    }
                },
            )
            .attempts(60),
            19,
        );
    }

    #[test]
    fn custom_stateful_generator_is_never_redrawn_on_failure() {
        let calls = std::rc::Rc::new(std::cell::Cell::new(0usize));
        let counter = std::rc::Rc::clone(&calls);
        let generator = crate::generate::Generator::new(
            crate::Cardinality::INFINITE,
            move |rng| {
                let n = counter.get() + 1;
                counter.set(n);
                Some(crate::shrink::integer(0, rng.draw_int(0i32, 100)))
            },
        );
        let mut rng = Rng::seed(7);
        let found = find_counter_example(
            &mut rng,
            |x| x < 50,
            &generator,
            100,
            None,
            None,
            None,
        );
        let ce = found.counter_example.expect("must fail");
        // Attempt index is 0-based; exact number of draws is attempt + 1 (no redraw!).
        assert_eq!(calls.get(), ce.attempt + 1);
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn pure_search_matches_full_dissection_search_outcomes() {
        use crate::generate::{
            DEFAULT_ALPHABET, arrays, bounded_btree_maps, bounded_btree_sets,
            bounded_strings, bounded_vec_deques, bounded_vecs, boxes,
            btree_map_insert, btree_maps, btree_set_insert, btree_sets,
            char_range, chars, choice, float_range, floats, ints,
            map_btree_map, map_btree_set, map_vec, nonzero_int_range, options,
            results, strings, uniform_float_range, vec_deques, vec_push, vecs,
            weighted_choice,
        };

        fn check_search<A: Clone + std::fmt::Debug + 'static>(
            seed: u64,
            generator: &crate::Generator<A>,
            law: impl Fn(A) -> bool + Copy,
            attempts: usize,
        ) {
            // Wrap in an impure Generator::new to force the classic dissection path.
            let g_clone = generator.clone();
            let impure =
                crate::Generator::new(generator.cardinality(), move |rng| {
                    g_clone.sample(rng)
                });
            let mut r1 = Rng::seed(seed);
            let mut r2 = Rng::seed(seed);
            let s1 = find_counter_example(
                &mut r1, law, generator, attempts, None, None, None,
            );
            let s2 = find_counter_example(
                &mut r2, law, &impure, attempts, None, None, None,
            );
            assert_eq!(s1.attempts, s2.attempts);
            assert_eq!(s1.discards, s2.discards);
            assert_eq!(s1.counter_example, s2.counter_example);
            assert_eq!(r1.state(), r2.state());
        }

        check_search(1, &crate::generate::bools(), |b| !b, 50);
        check_search(2, &int_range(-50i32, 50), |x| x < 20, 100);
        check_search(3, &ints::<i64>(), |x| x < 500, 100);
        check_search(4, &nonzero_int_range(-20i32, 20), |x| x != 5, 100);
        check_search(5, &floats::<f64>(), |x| x <= 10.0, 100);
        check_search(6, &floats::<f32>(), |x| x <= 10.0, 100);
        check_search(7, &float_range(-10.0f64, 10.0), |x| x <= 5.0, 100);
        check_search(
            8,
            &uniform_float_range(-10.0f32, 10.0),
            |x| x <= 5.0,
            100,
        );
        check_search(9, &chars("abcdef"), |c| c != 'd', 100);
        check_search(10, &char_range('a', 'z'), |c| c != 'm', 100);
        check_search(11, &strings(DEFAULT_ALPHABET), |s| s.len() < 15, 100);
        check_search(
            12,
            &bounded_strings(1, 20, DEFAULT_ALPHABET),
            |s| !s.contains('a'),
            100,
        );
        check_search(13, &vecs(int_range(0u8, 50)), |xs| !xs.contains(&7), 100);
        check_search(
            14,
            &bounded_vecs(2, 10, int_range(0u8, 20)),
            |xs| xs.iter().sum::<u8>() < 50,
            100,
        );
        check_search(15, &vec_deques(int_range(0u8, 20)), |d| d.len() < 8, 100);
        check_search(
            16,
            &bounded_vec_deques(1, 5, int_range(0u8, 20)),
            |d| d.front() != Some(&3),
            100,
        );
        check_search(
            17,
            &arrays::<_, 4>(int_range(0u8, 20)),
            |a| a[0] < 15,
            100,
        );
        check_search(18, &boxes(int_range(0i32, 50)), |b| *b < 25, 100);
        check_search(
            19,
            &options(int_range(0i32, 50)),
            |o| o.unwrap_or(0) < 25,
            100,
        );
        check_search(
            20,
            &results(int_range(0i32, 50), int_range(0u8, 20)),
            |r| r.is_ok(),
            100,
        );
        check_search(
            21,
            &btree_maps(int_range(0u8, 15), int_range(0i32, 20)),
            |m| m.len() < 5,
            100,
        );
        check_search(
            22,
            &bounded_btree_maps(1, 6, int_range(0u8, 10), int_range(0i32, 10)),
            |m| !m.contains_key(&2),
            100,
        );
        check_search(23, &btree_sets(int_range(0u8, 20)), |s| s.len() < 6, 100);
        check_search(
            24,
            &bounded_btree_sets(1, 6, int_range(0u8, 20)),
            |s| !s.contains(&4),
            100,
        );
        check_search(
            25,
            &tuples((int_range(0i32, 30), vecs(int_range(0u8, 10)))),
            |(x, xs)| x < 15 || xs.len() < 3,
            100,
        );
        check_search(
            26,
            &choice(vec![int_range(0, 10), int_range(10, 20)]),
            |x| x < 15,
            100,
        );
        check_search(
            27,
            &weighted_choice(vec![
                (1, int_range(0, 10)),
                (3, int_range(10, 20)),
            ]),
            |x| x < 15,
            100,
        );
        check_search(
            28,
            &map_vec(vec![int_range(0u8, 10), int_range(0u8, 10)]),
            |xs| xs[0] + xs[1] < 12,
            100,
        );
        check_search(
            29,
            &vec_push(
                bounded_vecs(1, 3, int_range(0u8, 10)),
                int_range(0u8, 10),
            ),
            |xs| xs.len() < 4,
            100,
        );
        check_search(
            30,
            &map_btree_map(vec![
                (1u8, int_range(0, 10)),
                (2u8, int_range(0, 10)),
            ]),
            |m| m[&1] < 6,
            100,
        );
        check_search(
            31,
            &btree_map_insert(
                btree_maps(int_range(0u8, 5), int_range(0, 10)),
                int_range(0u8, 5),
                int_range(0, 10),
            ),
            |m| m.len() < 3,
            100,
        );
        check_search(
            32,
            &map_btree_set(vec![int_range(0u8, 10), int_range(0u8, 10)]),
            |s| s.len() < 2,
            100,
        );
        check_search(
            33,
            &btree_set_insert(
                btree_sets(int_range(0u8, 10)),
                int_range(0u8, 10),
            ),
            |s| s.len() < 4,
            100,
        );
        // Passing law (full run without failure):
        check_search(34, &vecs(int_range(0u8, 99)), |xs| xs.len() <= 100, 200);
        check_search(
            35,
            &btree_maps(int_range(0u8, 31), int_range(0i32, 99)),
            |m| m.len() <= 32,
            200,
        );
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn sample_head_pure_matches_sample_head_and_rng_state() {
        use crate::generate::{
            DEFAULT_ALPHABET, arrays, bounded_btree_maps, bounded_btree_sets,
            bounded_strings, bounded_vec_deques, bounded_vecs, boxes,
            btree_map_insert, btree_maps, btree_set_insert, btree_sets,
            char_range, chars, choice, constant, float_range, floats,
            hash_maps, hash_sets, int_range, ints, map_btree_map,
            map_btree_set, map_vec, nonzero_int_range, options, results,
            strings, tuples, uniform_float_range, vec_deques, vec_push, vecs,
            weighted_choice,
        };

        fn assert_pure_matches<
            T: Clone + PartialEq + std::fmt::Debug + 'static,
        >(
            generator: &Generator<T>,
            eq: fn(&T, &T) -> bool,
        ) {
            assert!(generator.is_pure(), "expected generator to be pure");
            let gen_clone = generator.clone();
            crate::check_with_seed(
                crate::prop(
                    "pure_matches_sample",
                    ints::<u64>(),
                    move |seed| {
                        let mut r_pure = Rng::seed(seed);
                        let mut r_full = Rng::seed(seed);
                        for _ in 0..8 {
                            let h_pure =
                                gen_clone.sample_head_pure(&mut r_pure);
                            let h_full =
                                gen_clone.sample(&mut r_full).map(|d| d.head);
                            if r_pure.state() != r_full.state() {
                                return false;
                            }
                            match (h_pure, h_full) {
                                (Some(a), Some(b)) if eq(&a, &b) => {}
                                (None, None) => {}
                                _ => return false,
                            }
                        }
                        true
                    },
                )
                .attempts(32),
                0x5A17_F00D,
            );
        }

        assert_pure_matches(&crate::generate::bools(), |a, b| a == b);
        assert_pure_matches(&int_range(-50i32, 50), |a, b| a == b);
        assert_pure_matches(&ints::<i128>(), |a, b| a == b);
        assert_pure_matches(&nonzero_int_range(-20i64, 20), |a, b| a == b);
        assert_pure_matches(&floats::<f64>(), |a, b| {
            a.to_bits() == b.to_bits()
        });
        assert_pure_matches(&floats::<f32>(), |a, b| {
            a.to_bits() == b.to_bits()
        });
        assert_pure_matches(&float_range(-10.0f64, 10.0), |a, b| {
            a.to_bits() == b.to_bits()
        });
        assert_pure_matches(&float_range(-10.0f32, 10.0), |a, b| {
            a.to_bits() == b.to_bits()
        });
        assert_pure_matches(&uniform_float_range(-5.0f64, 5.0), |a, b| {
            a.to_bits() == b.to_bits()
        });
        assert_pure_matches(&uniform_float_range(-5.0f32, 5.0), |a, b| {
            a.to_bits() == b.to_bits()
        });
        assert_pure_matches(&chars("abcdef😀β"), |a, b| a == b);
        assert_pure_matches(&char_range('a', 'z'), |a, b| a == b);
        assert_pure_matches(&strings(DEFAULT_ALPHABET), |a, b| a == b);
        assert_pure_matches(&bounded_strings(1, 20, "ab😀"), |a, b| a == b);
        assert_pure_matches(&vecs(int_range(0u8, 50)), |a, b| a == b);
        assert_pure_matches(
            &bounded_vecs(2, 10, int_range(0u8, 20)),
            |a, b| a == b,
        );
        assert_pure_matches(&vec_deques(int_range(0u8, 20)), |a, b| a == b);
        assert_pure_matches(
            &bounded_vec_deques(1, 5, int_range(0u8, 20)),
            |a, b| a == b,
        );
        assert_pure_matches(&arrays::<_, 4>(int_range(0u8, 20)), |a, b| a == b);
        assert_pure_matches(&boxes(int_range(0i32, 50)), |a, b| a == b);
        assert_pure_matches(&options(int_range(0i32, 50)), |a, b| a == b);
        assert_pure_matches(
            &results(int_range(0i32, 50), int_range(0u8, 20)),
            |a, b| a == b,
        );
        assert_pure_matches(
            &btree_maps(int_range(0u8, 15), int_range(0i32, 20)),
            |a, b| a == b,
        );
        assert_pure_matches(
            &bounded_btree_maps(1, 6, int_range(0u8, 10), int_range(0i32, 10)),
            |a, b| a == b,
        );
        assert_pure_matches(&btree_sets(int_range(0u8, 20)), |a, b| a == b);
        assert_pure_matches(
            &bounded_btree_sets(1, 6, int_range(0u8, 20)),
            |a, b| a == b,
        );
        assert_pure_matches(
            &tuples((
                int_range(0i32, 30),
                vecs(int_range(0u8, 10)),
                floats::<f32>(),
            )),
            |(a0, a1, a2), (b0, b1, b2)| {
                a0 == b0 && a1 == b1 && a2.to_bits() == b2.to_bits()
            },
        );
        assert_pure_matches(
            &choice(vec![int_range(0, 10), int_range(10, 20)]),
            |a, b| a == b,
        );
        assert_pure_matches(
            &weighted_choice(vec![
                (1, int_range(0, 10)),
                (3, int_range(10, 20)),
            ]),
            |a, b| a == b,
        );
        assert_pure_matches(
            &map_vec(vec![int_range(0u8, 10), int_range(0u8, 10)]),
            |a, b| a == b,
        );
        assert_pure_matches(
            &vec_push(
                bounded_vecs(1, 3, int_range(0u8, 10)),
                int_range(0u8, 10),
            ),
            |a, b| a == b,
        );
        assert_pure_matches(
            &map_btree_map(vec![
                (1u8, int_range(0, 10)),
                (2u8, int_range(0, 10)),
            ]),
            |a, b| a == b,
        );
        assert_pure_matches(
            &btree_map_insert(
                btree_maps(int_range(0u8, 5), int_range(0, 10)),
                int_range(0u8, 5),
                int_range(0, 10),
            ),
            |a, b| a == b,
        );
        assert_pure_matches(
            &map_btree_set(vec![int_range(0u8, 10), int_range(0u8, 10)]),
            |a, b| a == b,
        );
        assert_pure_matches(
            &btree_set_insert(
                btree_sets(int_range(0u8, 10)),
                int_range(0u8, 10),
            ),
            |a, b| a == b,
        );

        // Impure generators must stay impure (never take the head-only path).
        assert!(!constant(7i32).is_pure());
        assert!(!float_range(1.0f64, 1.0).is_pure());
        assert!(!int_range(0, 10).map(|x| x + 1).is_pure());
        assert!(!int_range(0, 10).filter(|x| *x > 0).is_pure());
        assert!(!int_range(0, 10).bind(constant).is_pure());
        assert!(!hash_maps(int_range(0u8, 5), int_range(0u8, 5)).is_pure());
        assert!(!hash_sets(int_range(0u8, 5)).is_pure());
        assert!(!choice(vec![int_range(0, 10), constant(5)]).is_pure());
        assert!(
            !weighted_choice(vec![(1, int_range(0, 10)), (2, constant(5))])
                .is_pure()
        );
        assert!(!vecs(constant(1i32)).is_pure());
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn search_tls_nested_labels_cover_discards_and_panics_are_preserved() {
        use super::{cover, label};

        // 1. Duplicate labels, cover, and discards over random seeds.
        crate::check_with_seed(
            crate::prop(
                "tls_labels_and_discards",
                crate::generate::ints::<u64>(),
                |seed| {
                    let generator = int_range(0i32, 9);
                    let mut expected_tested = 0usize;
                    let mut expected_even = 0usize;
                    let mut expected_discards = 0usize;
                    let mut ref_rng = Rng::seed(seed);
                    for _ in 0..40 {
                        let x = generator.sample(&mut ref_rng).unwrap().head;
                        if x == 7 {
                            expected_discards += 1;
                        } else {
                            expected_tested += 1;
                            if x % 2 == 0 {
                                expected_even += 1;
                            }
                        }
                    }

                    let mut rng = Rng::seed(seed);
                    let search = find_counter_example(
                        &mut rng,
                        |x: i32| {
                            label("a");
                            label("a");
                            label("b");
                            cover(0.1, x % 2 == 0, "even");
                            cover(0.1, x % 2 == 0, "even");
                            assume(x != 7);
                            true
                        },
                        &generator,
                        40,
                        None,
                        None,
                        None,
                    );
                    if search.attempts != 40
                        || search.discards != expected_discards
                    {
                        return false;
                    }
                    if search.labels.get("a").copied().unwrap_or(0)
                        != expected_tested
                        || search.labels.get("b").copied().unwrap_or(0)
                            != expected_tested
                        || search.labels.get("even").copied().unwrap_or(0)
                            != expected_even
                    {
                        return false;
                    }
                    search.coverage.len() == 1
                        && search.coverage[0].name == "even"
                },
            )
            .attempts(25),
            0x7150_C0DE,
        );

        // 2. Nested search: outer labels before AND after inner search (both
        //    normal inner failure+shrink and inner generator unwind), plus
        //    outer discard after inner search.
        let outer = find_counter_example(
            &mut Rng::seed(99),
            |x: i32| {
                label("outer_before");
                if x % 3 == 0 {
                    // Inner search finds a failing counterexample and shrinks it.
                    let inner = find_counter_example(
                        &mut Rng::seed(7),
                        |y: i32| {
                            label("inner");
                            y < 3
                        },
                        &int_range(0i32, 10),
                        30,
                        None,
                        None,
                        None,
                    );
                    assert!(inner.counter_example.is_some());
                    assert!(!inner.labels.contains_key("outer_before"));
                    assert!(inner.labels.contains_key("inner"));
                } else if x % 3 == 1 {
                    // Inner search unwinds from a panicking generator.
                    let bad_gen = int_range(0i32, 5)
                        .map(|_: i32| -> i32 { panic!("gen boom") });
                    let unwound = std::panic::catch_unwind(
                        std::panic::AssertUnwindSafe(|| {
                            let _ = find_counter_example(
                                &mut Rng::seed(1),
                                |_| true,
                                &bad_gen,
                                5,
                                None,
                                None,
                                None,
                            );
                        }),
                    );
                    assert!(unwound.is_err());
                }
                if x == 5 {
                    discard();
                }
                label("outer_after");
                true
            },
            &int_range(0i32, 5),
            30,
            None,
            None,
            None,
        );
        let tested = outer.attempts - outer.discards;
        assert_eq!(outer.labels.get("outer_before").copied(), Some(tested));
        assert_eq!(outer.labels.get("outer_after").copied(), Some(tested));
        assert!(!outer.labels.contains_key("inner"));

        // 3. Swallowed inner panic vs escaping outer panic after nested search.
        let panic_search = find_counter_example(
            &mut Rng::seed(1),
            |x: i32| {
                let _ = std::panic::catch_unwind(|| panic!("swallowed"));
                let _ = find_counter_example(
                    &mut Rng::seed(2),
                    |y: i32| {
                        assert!(y < 2, "inner_panic");
                        true
                    },
                    &int_range(0i32, 5),
                    10,
                    None,
                    None,
                    None,
                );
                assert!(x < 2, "outer_boom");
                true
            },
            &int_range(0i32, 5),
            30,
            None,
            None,
            None,
        );
        let ce = panic_search.counter_example.expect("should fail");
        assert!(
            matches!(
                ce.failure,
                Failure::Panic {
                    location: Some(_),
                    ref message
                } if message == "outer_boom"
            ),
            "unexpected failure: {:?}",
            ce.failure
        );
    }
}
