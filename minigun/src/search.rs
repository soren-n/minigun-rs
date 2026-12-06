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
//! `Err`, or by panicking at the same source location. Without this a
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
//! Every counterexample keeps its shrink path: the arguments found and
//! those of every accepted shrink step, so a report can show how it was
//! reached.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::fmt::Debug;
use std::panic::{self, AssertUnwindSafe, PanicHookInfo};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use crate::generate::Generator;
use crate::rng::Rng;
use crate::shrink::Dissection;

/// How a law failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    /// The law returned `false`.
    False,
    /// The law returned `Err`, rendered with `Debug`.
    Err(String),
    /// The law panicked.
    Panic {
        /// The source location of the panic, `file:line:column`; `None`
        /// when the panic was not raised through the panic hook (a
        /// `resume_unwind` with a payload of the law's own).
        location: Option<String>,
        /// The panic message.
        message: String,
    },
}

impl Failure {
    /// Whether two failures are of the same kind: both `false`, both
    /// `Err`, or both panics at the same location. Shrinking accepts
    /// only an alternative that fails in the same kind as the
    /// counterexample found.
    #[must_use]
    pub fn same_kind(&self, other: &Failure) -> bool {
        match (self, other) {
            (Failure::False, Failure::False)
            | (Failure::Err(_), Failure::Err(_)) => true,
            (
                Failure::Panic { location, .. },
                Failure::Panic {
                    location: other, ..
                },
            ) => location == other,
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

thread_local! {
    /// Whether this thread is evaluating a law, so its panics are
    /// captured instead of printed.
    static CAPTURING: Cell<bool> = const { Cell::new(false) };

    /// The location and message of the last panic captured on this
    /// thread.
    static CAPTURED: RefCell<Option<(String, String)>> =
        const { RefCell::new(None) };
}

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
    if !CAPTURING.with(Cell::get) {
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
    CAPTURED
        .with(|captured| *captured.borrow_mut() = Some((location, message)));
    true
}

/// The text of a panic payload: the message of `panic!` and friends.
fn payload_message(payload: &(dyn Any + Send)) -> String {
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

/// Evaluate a law once, capturing a panic as a failure.
///
/// The capture state is saved and restored around the call, so a law
/// that itself runs a search (as minigun's self-tests do) keeps its own
/// panics captured.
fn evaluate<A, V: Verdict>(law: &impl Fn(A) -> V, args: A) -> Evaluation {
    let was_capturing = CAPTURING.with(|capturing| capturing.replace(true));
    let outer = CAPTURED.with(|captured| captured.borrow_mut().take());
    let result = panic::catch_unwind(AssertUnwindSafe(|| law(args).verdict()));
    CAPTURING.with(|capturing| capturing.set(was_capturing));
    let captured = CAPTURED.with(|captured| captured.replace(outer));
    match result {
        Ok(Ok(())) => Evaluation::Holds,
        Ok(Err(failure)) => Evaluation::Fails(failure),
        Err(payload) if payload.is::<Discard>() => Evaluation::Discarded,
        Err(payload) => {
            let message = payload_message(payload.as_ref());
            // The record is the unwinding panic's only when the messages
            // agree: a panic the law caught itself may have left one
            // behind before it unwound with a payload of its own.
            let location = captured
                .filter(|(_, recorded)| *recorded == message)
                .map(|(location, _)| location);
            Evaluation::Fails(Failure::Panic { location, message })
        }
    }
}

/// Arguments falsifying a law, rendered as text.
///
/// Plain data, so it can cross threads and be serialized.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CounterExample {
    /// The counterexample's arguments, rendered with `Debug`.
    pub args: String,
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
}

/// The outcome of a counterexample search.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Search {
    /// Attempts performed, discarded ones included.
    pub attempts: usize,
    /// Attempts whose arguments were rejected, by a filtered generator or
    /// by the law through [`assume`].
    pub discards: usize,
    /// The counterexample found, if any.
    pub counter_example: Option<CounterExample>,
}

impl Search {
    /// Attempts on which the law was evaluated.
    #[must_use]
    pub fn evaluations(&self) -> usize {
        self.attempts - self.discards
    }
}

/// Search for a counterexample to `law` over arguments drawn from
/// `generator`.
///
/// - `rng`: the property's random source, advanced by every attempt.
/// - `max_attempts`: the most attempts to make.
/// - `deadline`: an instant after which no further attempt starts once
///   the law has been evaluated. Attempts continue past it until one is
///   not discarded, so a search cut short by the budget has still tested
///   the law; `max_attempts` bounds them.
/// - `shrink_deadline`: an instant after which no shrunk candidate is
///   evaluated.
/// - `on_found`: called with the counterexample as found, before it is
///   shrunk.
#[allow(clippy::needless_pass_by_value)]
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
    let _hook = HookGuard::acquire();
    let mut discards = 0;
    for attempt in 0..max_attempts {
        if attempt > discards
            && deadline.is_some_and(|deadline| Instant::now() >= deadline)
        {
            return Search {
                attempts: attempt,
                discards,
                counter_example: None,
            };
        }
        let Some(dissection) = generator.sample(rng) else {
            discards += 1;
            continue;
        };
        match evaluate(&law, dissection.head.clone()) {
            Evaluation::Holds => {}
            Evaluation::Discarded => discards += 1,
            Evaluation::Fails(failure) => {
                if let Some(on_found) = on_found {
                    on_found(&CounterExample {
                        args: format!("{:?}", dissection.head),
                        attempt,
                        failure: failure.clone(),
                        shrinks: 0,
                        minimal: true,
                        path: Vec::new(),
                    });
                }
                let counter_example =
                    trim(&law, dissection, attempt, failure, shrink_deadline);
                return Search {
                    attempts: attempt + 1,
                    discards,
                    counter_example: Some(counter_example),
                };
            }
        }
    }
    Search {
        attempts: max_attempts,
        discards,
        counter_example: None,
    }
}

/// Walk to a locally minimal dissection failing in the same way. Each
/// candidate is evaluated once; the failure of the last accepted
/// candidate is kept, so the report matches the arguments shown. No
/// candidate is evaluated past the deadline.
fn trim<A, V>(
    law: &impl Fn(A) -> V,
    found: Dissection<A>,
    attempt: usize,
    found_failure: Failure,
    deadline: Option<Instant>,
) -> CounterExample
where
    A: Clone + Debug + 'static,
    V: Verdict,
{
    let mut node = found;
    let mut failure = found_failure;
    let mut path = vec![format!("{:?}", node.head)];
    let minimal = 'descend: loop {
        for child in &node.shrinks {
            if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                break 'descend false;
            }
            if let Evaluation::Fails(child_failure) =
                evaluate(law, child.head.clone())
                && failure.same_kind(&child_failure)
            {
                node = child;
                failure = child_failure;
                path.push(format!("{:?}", node.head));
                continue 'descend;
            }
        }
        break true;
    };
    CounterExample {
        args: format!("{:?}", node.head),
        attempt,
        failure,
        shrinks: path.len() - 1,
        minimal,
        path,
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
    fn attempts_continue_past_the_deadline_until_the_law_is_evaluated() {
        let past = Instant::now().checked_sub(Duration::from_secs(1));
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
        assert_eq!(result.evaluations(), 1);
        assert!(result.attempts < 100);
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
}
