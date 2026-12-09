//! Properties of specifications and their evaluation.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::thread;
use std::time::{Duration, Instant};

use minigun::generate::{
    EXAMPLE_DRAWS_PER_VALUE, bools, bounded_btree_maps, bounded_hash_sets,
    bounded_vecs, constant, float_range, int_range, one_of, tuples, vecs,
};
use minigun::search::{CounterExample, Coverage};
use minigun::specify::{
    self, Allowance, COVERAGE_Z, Observer, Outcome, Prop, Recorded,
    check_unique, combine, coverage_shortfalls, coverage_upper_bound, evaluate,
    evaluate_property, evaluate_recorded, first_arguments, leaves,
    property_rng, select,
};
use minigun::{
    Cardinality, Failure, Rng, Spec, assume, async_prop, async_prop_with,
    block_on, conj, cover, label, neg, prop,
};

use crate::support::{panic_message, seeds};

/// Records outcomes, with a fixed number of attempts per property.
#[derive(Default)]
struct Record {
    started: Vec<String>,
    outcomes: Vec<Outcome>,
}

impl Observer for Record {
    fn allowance(&mut self, _prop: &Prop) -> Allowance {
        Allowance::new(50)
    }

    fn on_start(&mut self, prop: &Prop) {
        self.started.push(prop.desc().to_string());
    }

    fn on_outcome(&mut self, outcome: &Outcome) {
        self.outcomes.push(outcome.clone());
    }
}

/// A conjunction of properties, the `i`th described by `p{i}`, whose
/// law always returns `results[i]`, negated where `negated[i]`.
fn constant_spec(leaves: &[(bool, bool)]) -> Spec {
    specify::conj(leaves.iter().enumerate().map(
        |(index, &(result, negated))| {
            let leaf = prop(format!("p{index}"), bools(), move |_| result);
            if negated { neg(leaf) } else { leaf.into() }
        },
    ))
}

#[prop(
    "a conjunction holds when every outcome holds, negation applied",
    seed = seeds(),
    leaves = bounded_vecs(0, 6, tuples((bools(), bools())))
)]
fn conjunction_holds(seed: u64, leaves: Vec<(bool, bool)>) -> bool {
    let spec = constant_spec(&leaves);
    let mut record = Record::default();
    let holds = evaluate(seed, &spec, &mut record).expect("unique");
    // A negated property holds when a counterexample is found.
    let expected: Vec<bool> = leaves
        .iter()
        .map(|&(result, negated)| result != negated)
        .collect();
    let reported: Vec<bool> = record.outcomes.iter().map(|o| o.holds).collect();
    reported == expected && holds == expected.iter().all(|&held| held)
}

#[prop(
    "a negated conjunction holds when any negated term holds",
    seed = seeds(),
    results = bounded_vecs(1, 6, bools())
)]
fn negated_conjunction(seed: u64, results: Vec<bool>) -> bool {
    let leaves: Vec<(bool, bool)> =
        results.iter().map(|&r| (r, false)).collect();
    let spec = neg(constant_spec(&leaves));
    let mut record = Record::default();
    let holds = evaluate(seed, &spec, &mut record).expect("unique");
    holds == results.iter().any(|&result| !result)
}

#[prop(
    "every property is evaluated in order, none skipped",
    seed = seeds(),
    leaves = bounded_vecs(0, 6, tuples((bools(), bools())))
)]
fn evaluated_in_order(seed: u64, leaves: Vec<(bool, bool)>) -> bool {
    let spec = constant_spec(&leaves);
    let mut record = Record::default();
    let _ = evaluate(seed, &spec, &mut record);
    let expected: Vec<String> =
        (0..leaves.len()).map(|i| format!("p{i}")).collect();
    let reported: Vec<String> =
        record.outcomes.iter().map(|o| o.desc.clone()).collect();
    record.started == expected && reported == expected
}

#[prop(
    "combine agrees with evaluation under nested negation",
    results = bounded_vecs(1, 5, bools()),
    outer = bools(),
    inner = bools()
)]
fn combine_agrees(results: Vec<bool>, outer: bool, inner: bool) -> bool {
    let terms: Vec<(bool, bool)> =
        results.iter().map(|&r| (r, inner)).collect();
    let body = constant_spec(&terms);
    let spec = if outer { neg(body) } else { body };
    // Outcomes apply their own negation: a leaf under an odd
    // number of negations holds when its law fails.
    let negations: Vec<bool> =
        leaves(&spec).iter().map(|&(_, negated)| negated).collect();
    let holds = |desc: &str| {
        let index: usize = desc[1..].parse().expect("p{index}");
        results[index] != negations[index]
    };
    let truth = combine(&spec, &holds);
    let model = if outer {
        (0..results.len()).any(|index| holds(&format!("p{index}")))
    } else {
        (0..results.len()).all(|index| holds(&format!("p{index}")))
    };
    truth == model
}

#[prop(
    "select keeps the negation around the kept properties",
    negated = bounded_vecs(1, 6, bools()),
    kept = bounded_vecs(1, 6, bools())
)]
fn select_keeps_negation(negated: Vec<bool>, kept: Vec<bool>) -> bool {
    let leaves_in: Vec<(bool, bool)> =
        negated.iter().map(|&n| (true, n)).collect();
    let spec = neg(constant_spec(&leaves_in));
    let keep = |prop: &Prop| {
        let index: usize = prop.desc()[1..].parse().expect("p{index}");
        kept.get(index).copied().unwrap_or(false)
    };
    let before: Vec<(String, bool)> = leaves(&spec)
        .iter()
        .map(|(p, n)| (p.desc().to_string(), *n))
        .collect();
    match select(&spec, &keep) {
        None => before.iter().all(|(desc, _)| {
            !kept
                .get(desc[1..].parse::<usize>().unwrap())
                .copied()
                .unwrap_or(false)
        }),
        Some(selected) => leaves(&selected).iter().all(|(prop, negated)| {
            keep(prop)
                && before
                    .iter()
                    .any(|(desc, n)| desc == prop.desc() && n == negated)
        }),
    }
}

#[prop(
    "duplicate descriptions are rejected before any property runs",
    seed = seeds(),
    ids = vecs(int_range(0u8, 5))
)]
fn duplicates_rejected(seed: u64, ids: Vec<u8>) -> bool {
    let spec = specify::conj(
        ids.iter()
            .map(|id| Spec::from(prop(format!("p{id}"), bools(), |_| true))),
    );
    let mut sorted = ids.clone();
    sorted.sort_unstable();
    sorted.dedup();
    let duplicated = sorted.len() < ids.len();
    let mut record = Record::default();
    let result = evaluate(seed, &spec, &mut record);
    check_unique(&spec).is_err() == duplicated
        && result.is_err() == duplicated
        && (!duplicated || record.started.is_empty())
}

#[prop(
    "a property mostly discarded was not tested",
    seed = seeds(),
    kept = int_range(0i32, 100)
)]
fn mostly_discarded(seed: u64, kept: i32) -> bool {
    let spec: Spec = prop("assumes", int_range(0, 99), move |x| {
        minigun::assume(x < kept);
        true
    })
    .into();
    let mut record = Record::default();
    let _ = evaluate(seed, &spec, &mut record);
    let outcome = &record.outcomes[0];
    #[allow(clippy::cast_precision_loss)]
    let tested = outcome.evaluations() > 0
        && outcome.discards as f64 <= 0.9 * outcome.attempts as f64;
    outcome.holds == tested && outcome.error.is_some() != tested
}

#[prop(
    "outcomes depend only on the seed and the property",
    seed = seeds(),
    threshold = int_range(0i32, 10_000)
)]
fn outcomes_depend_on_seed(seed: u64, threshold: i32) -> bool {
    let make = || -> Spec {
        prop("sum", vecs(int_range(0, 1000)), move |xs: Vec<i32>| {
            xs.iter().sum::<i32>() < threshold
        })
        .into()
    };
    let alone = make();
    let among = conj![prop("other", bools(), |_| true), make()];
    let mut first = Record::default();
    let mut second = Record::default();
    let _ = evaluate(seed, &alone, &mut first);
    let _ = evaluate(seed, &among, &mut second);
    first.outcomes[0].counter_example == second.outcomes[1].counter_example
        && first.outcomes[0].attempts == second.outcomes[1].attempts
}

#[prop(
    "the coverage bound lies between the observed fraction and one",
    evaluations = int_range(1usize, 100_000),
    drawn = int_range(0usize, 100_000)
)]
fn coverage_bound(evaluations: usize, drawn: usize) -> bool {
    let hits = drawn % (evaluations + 1);
    let bound = coverage_upper_bound(hits, evaluations);
    let more = coverage_upper_bound((hits + 1).min(evaluations), evaluations);
    hits as f64 / evaluations as f64 <= bound && bound <= more && more <= 1.0
}

#[prop(
    "the coverage bound rejects impossible counts",
    hits = int_range(0usize, 5),
    evaluations = int_range(0usize, 5)
)]
fn coverage_bound_rejects(hits: usize, evaluations: usize) -> bool {
    let refused = panic_message(|| {
        let _ = coverage_upper_bound(hits, evaluations);
    });
    refused.is_none() == (evaluations >= 1 && hits <= evaluations)
}

// The Wilson bound u solves n (u - p)^2 = z^2 u (1 - u) with u >= p;
// checked here in that form, independent of the closed form used.
#[prop(
    "the coverage bound is the upper root of the Wilson quadratic",
    evaluations = int_range(1usize, 100_000),
    drawn = int_range(0usize, 100_000)
)]
fn coverage_root(evaluations: usize, drawn: usize) -> bool {
    let hits = drawn % (evaluations + 1);
    let n = evaluations as f64;
    let p = hits as f64 / n;
    let u = coverage_upper_bound(hits, evaluations);
    let residual =
        n * (u - p).powi(2) - COVERAGE_Z * COVERAGE_Z * u * (1.0 - u);
    u >= p && residual.abs() <= 1e-9 * (n * (u - p).powi(2)).max(1.0)
}

/// Labels of the covered names `a`, `b` and `c`.
fn names() -> minigun::Generator<String> {
    one_of(&["a", "b", "c"]).map(str::to_string)
}

#[prop(
    "coverage shortfalls are the labels whose bound is below the requirement",
    evaluations = int_range(1usize, 1000),
    labels = bounded_btree_maps(0, 3, names(), int_range(0usize, 1000)),
    required = bounded_btree_maps(0, 3, names(), float_range(0.01, 1.0))
)]
fn coverage_shortfalls_law(
    evaluations: usize,
    labels: BTreeMap<String, usize>,
    required: BTreeMap<String, f64>,
) -> bool {
    let counts: BTreeMap<String, usize> = labels
        .into_iter()
        .map(|(name, count)| (name, count % (evaluations + 1)))
        .collect();
    let coverage: Vec<Coverage> = required
        .into_iter()
        .map(|(name, fraction)| Coverage::new(name, fraction))
        .collect();
    let expected: Vec<&Coverage> = coverage
        .iter()
        .filter(|required| {
            let hits = counts.get(&required.name).copied().unwrap_or(0);
            coverage_upper_bound(hits, evaluations) < required.fraction
        })
        .collect();
    // A single evaluation without the label is short of requiring it on
    // every attempt, checked on every attempt.
    let all = [Coverage::new("all", 1.0)];
    // A requirement at the bound itself is met, one just above it is
    // not: the comparison is strict, as in minigun-py.
    let hits = counts.get("a").copied().unwrap_or(0);
    let bound = coverage_upper_bound(hits, evaluations);
    let edge = |fraction: f64| {
        coverage_shortfalls(
            &counts,
            &[Coverage::new("a", fraction)],
            evaluations,
        )
        .len()
    };
    coverage_shortfalls(&counts, &coverage, evaluations) == expected
        && edge(bound) == 0
        && edge(bound.next_up()) == 1
        && coverage_shortfalls(&counts, &coverage, 0).is_empty()
        && coverage_shortfalls(&BTreeMap::new(), &all, 1).len() == 1
}

/// A property over 0..=99 requiring `required` of its draws below
/// `below`, and with `never`, also half of them in a class none is in.
fn covered(required: f64, below: u32, never: bool) -> Prop {
    prop("covered", int_range(0u32, 99), move |x| {
        cover(required, x < below, "low");
        if never {
            cover(0.5, false, "never");
        }
        true
    })
}

/// An allowance of `attempts` attempts without deadlines.
fn attempts(max_attempts: usize) -> Allowance {
    Allowance::new(max_attempts)
}

// Over 1000 attempts the bound is at most about 0.1 above the observed
// fraction, which deviates from the true one by far less than the 0.2
// margin; a met requirement fails in fewer than one run in a billion.
#[prop(
    "a coverage requirement fails a property exactly when clearly unmet",
    seed = seeds(),
    below = int_range(0u32, 40)
)]
fn coverage_judged(seed: u64, below: u32) -> bool {
    let met = covered(
        if below > 0 {
            f64::from(below) / 100.0
        } else {
            0.01
        },
        below,
        false,
    );
    let required = (2.0 * f64::from(below) / 100.0 + 0.2).min(1.0);
    let unmet = covered(required, below, true);
    let met =
        specify::evaluate_property(seed, &met, false, &attempts(1000), None);
    let unmet =
        specify::evaluate_property(seed, &unmet, false, &attempts(1000), None);
    let hits = unmet.labels.get("low").copied().unwrap_or(0);
    let share = 100.0 * hits as f64 / unmet.evaluations() as f64;
    let opening = format!(
        "Property \"covered\" did not reach its coverage over {} tested \
         attempts: \"low\" on {hits} ({share:.1}%), required ",
        unmet.evaluations()
    );
    let coverage: Vec<&str> = unmet
        .coverage
        .iter()
        .map(|made| made.name.as_str())
        .collect();
    (met.holds || below == 0)
        && !unmet.holds
        && unmet.counter_example.is_none()
        && unmet.error.as_deref().is_some_and(|error| {
            error.starts_with(&opening)
                && error.ends_with("%; \"never\" on 0 (0.0%), required 50%")
        })
        && unmet.labels == met.labels
        && coverage == ["low", "never"]
}

#[prop(
    "coverage is not judged when the search found a counterexample",
    seed = seeds(),
    negated = bools()
)]
fn coverage_counterexample(seed: u64, negated: bool) -> bool {
    let falsified =
        prop("uncovered and falsified", int_range(0u32, 99), |_| {
            cover(1.0, false, "never");
            false
        });
    let outcome = specify::evaluate_property(
        seed,
        &falsified,
        negated,
        &attempts(100),
        None,
    );
    outcome.holds == negated
        && outcome.error.is_none()
        && outcome.coverage == [Coverage::new("never", 1.0)]
}

// Each of the three verdicts is checked on every attempt; every law
// requires a label it never gives, over enough attempts to show it.
#[prop(
    "too many discards and an unmet negation are reported before coverage",
    seed = seeds()
)]
fn coverage_precedence(seed: u64) -> bool {
    let discarded = prop("mostly discarded", int_range(0u32, 99), |x| {
        cover(1.0, false, "never");
        assume(x == 0);
        true
    });
    let uncovered = || {
        prop("uncovered", int_range(0u32, 99), |_| {
            cover(1.0, false, "never");
            true
        })
    };
    let error = |prop: &Prop, negated: bool| {
        specify::evaluate_property(seed, prop, negated, &attempts(200), None)
            .error
            .unwrap_or_default()
    };
    error(&discarded, false).contains("was not tested")
        && error(&uncovered(), true).contains("however one was expected")
        && error(&uncovered(), false).contains("did not reach its coverage")
}

#[prop(
    "first arguments are the arguments a run's attempts draw",
    seed = int_range(0u64, u64::MAX),
    count = int_range(1usize, 20),
    filtered = bools()
)]
fn first_arguments_drawn(seed: u64, count: usize, filtered: bool) -> bool {
    let lists = bounded_vecs(0, 4, int_range(0u8, 50));
    // A filter discards draws the law never sees; `assume` discards
    // attempts whose arguments it saw.
    let lists = if filtered {
        lists.filter(|xs: &Vec<u8>| xs.len() != 2)
    } else {
        lists
    };
    let called = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&called);
    let property = prop("drawn", lists, move |xs: Vec<u8>| {
        record.borrow_mut().push(format!("{xs:?}"));
        assume(xs.first() != Some(&0));
    });
    let allowance = Allowance::new(EXAMPLE_DRAWS_PER_VALUE * count);
    let _ = evaluate_property(seed, &property, false, &allowance, None);
    let Ok(examples) = first_arguments(&property, seed, count) else {
        return false;
    };
    let called = called.borrow();
    examples.len() == count
        && examples.iter().all(|example| example.arguments.is_empty())
        && examples
            .iter()
            .map(|example| &example.args)
            .eq(called.iter().take(count))
}

#[prop(
    "a pair that never holds",
    x = int_range(0u32, 1000),
    xs = bounded_vecs(0, 4, int_range(0u8, 50))
)]
fn never_holds(x: u32, xs: Vec<u8>) -> bool {
    x > 1000 && xs.len() > 4
}

#[prop(
    "first arguments name a #[prop]'s parameters as its counterexample does",
    seed = int_range(0u64, u64::MAX)
)]
fn first_arguments_named(seed: u64) -> bool {
    let spec = never_holds();
    let property = specify::collect(&spec)[0];
    let allowance = Allowance::new(1);
    // The first attempt fails, and is announced before shrinking.
    let mut announced = None;
    let mut on_found = |example: &minigun::search::CounterExample| {
        announced = Some(example.clone());
    };
    let _ = evaluate_property(
        seed,
        property,
        false,
        &allowance,
        Some(&mut on_found),
    );
    let (Some(announced), Ok(examples)) =
        (announced, first_arguments(property, seed, 1))
    else {
        return false;
    };
    let names: Vec<&str> = examples[0]
        .arguments
        .iter()
        .map(|a| a.name.as_str())
        .collect();
    names == ["x", "xs"]
        && examples[0].arguments == announced.arguments
        && examples[0].args == announced.args
}

pub fn spec() -> Spec {
    conj![
        conjunction_holds(),
        negated_conjunction(),
        evaluated_in_order(),
        combine_agrees(),
        select_keeps_negation(),
        duplicates_rejected(),
        mostly_discarded(),
        outcomes_depend_on_seed(),
        coverage_bound(),
        coverage_bound_rejects(),
        coverage_root(),
        coverage_shortfalls_law(),
        coverage_judged(),
        coverage_counterexample(),
        coverage_precedence(),
        first_arguments_drawn(),
        first_arguments_named(),
        recorded_replays(),
        stale_fails(),
        recorded_holds(),
        recorded_assumed(),
        observer_recorded(),
        recorded_discards_and_sets(),
        renamed_stale(),
        stale_error_first(),
        replays_in_order(),
        block_on_wakers_and_nested(),
        async_prop_laws(),
        prop_allowance_outcome_and_negation(),
    ]
}

/// A future that stays pending until a background thread flips `ready` and
/// wakes the registered waker (exercising both wake-before-park and multi-poll).
struct Delayed<T> {
    ready: Arc<AtomicBool>,
    waker: Arc<Mutex<Option<Waker>>>,
    value: Option<T>,
}

impl<T: Unpin> Future for Delayed<T> {
    type Output = T;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<T> {
        if self.ready.load(Ordering::Acquire) {
            return Poll::Ready(self.value.take().expect("polled once ready"));
        }
        *self.waker.lock().expect("lock") = Some(cx.waker().clone());
        if self.ready.load(Ordering::Acquire) {
            Poll::Ready(self.value.take().expect("polled once ready"))
        } else {
            Poll::Pending
        }
    }
}

fn spawn_delayed<T: Unpin>(value: T, wake_immediately: bool) -> Delayed<T> {
    let ready = Arc::new(AtomicBool::new(false));
    let waker: Arc<Mutex<Option<Waker>>> = Arc::new(Mutex::new(None));
    let r = Arc::clone(&ready);
    let w = Arc::clone(&waker);
    thread::spawn(move || {
        if !wake_immediately {
            thread::sleep(Duration::from_millis(1));
        }
        r.store(true, Ordering::Release);
        if let Some(wk) = w.lock().expect("lock").take() {
            wk.wake();
        }
    });
    Delayed {
        ready,
        waker,
        value: Some(value),
    }
}

#[minigun::prop(
    "block_on drives cross-thread pending futures and nested block_on",
    x = int_range(-100i32, 100),
    immediate = bools(),
    attempts = 30
)]
fn block_on_wakers_and_nested(x: i32, immediate: bool) -> bool {
    let outer = block_on(async move {
        let a = spawn_delayed(x, immediate).await;
        let inner = block_on(spawn_delayed(x.wrapping_add(1), !immediate));
        a.wrapping_add(inner)
    });
    outer == x.wrapping_add(x.wrapping_add(1))
}

#[minigun::prop(
    "async_prop and async_prop_with shrink, catch panics/Err, honor assume/label/cover, and call custom runner",
    seed = seeds(),
    threshold = int_range(1i32, 40),
    attempts = 60
)]
fn async_prop_laws(seed: u64, threshold: i32) -> bool {
    let p_shrink =
        async_prop("async shrink", int_range(0, 100), move |x| async move {
            x < threshold
        });
    let out_shrink =
        evaluate_property(seed, &p_shrink, false, &Allowance::new(300), None);
    let shrink_ok = out_shrink.holds
        || out_shrink
            .counter_example
            .is_some_and(|ce| ce.args == threshold.to_string());

    let p_panic = async_prop("async panic", constant(1u8), |_| async {
        panic!("boom");
        #[allow(unreachable_code)]
        true
    });
    let out_panic =
        evaluate_property(seed, &p_panic, false, &Allowance::new(5), None);
    let panic_ok = !out_panic.holds
        && matches!(
            out_panic.counter_example.map(|c| c.failure),
            Some(Failure::Panic { message, .. }) if message == "boom"
        );

    let p_err =
        async_prop(
            "async err",
            constant(7u8),
            |x| async move { Err::<(), u8>(x) },
        );
    let out_err =
        evaluate_property(seed, &p_err, false, &Allowance::new(5), None);
    let err_ok = !out_err.holds
        && out_err
            .counter_example
            .is_some_and(|c| c.failure == Failure::Err("7".to_string()));

    let runner_calls = Rc::new(Cell::new(0usize));
    let calls_ref = Rc::clone(&runner_calls);
    let p_custom = async_prop_with(
        "async custom",
        int_range(0i32, 20),
        move |fut| {
            calls_ref.set(calls_ref.get() + 1);
            block_on(fut)
        },
        move |x| async move {
            assume(x >= 0);
            label("seen");
            cover(0.5, true, "always");
            true
        },
    );
    let out_custom =
        evaluate_property(seed, &p_custom, false, &Allowance::new(15), None);
    let custom_ok = out_custom.holds
        && runner_calls.get() == 15
        && out_custom.labels.get("seen") == Some(&15);

    shrink_ok && panic_ok && err_ok && custom_ok
}

#[minigun::prop(
    "Prop metadata, Allowance deadlines, Outcome, property_rng, on_found, and double negation",
    seed = seeds(),
    n = int_range(1usize, 20),
    attempts = 80
)]
fn prop_allowance_outcome_and_negation(seed: u64, n: usize) -> bool {
    let p = prop("meta", int_range(0u8, 9), |x: u8| x < 10).attempts(n);
    let meta_ok = p.desc() == "meta"
        && p.declared_attempts() == Some(n)
        && p.cardinality() == Cardinality::finite(10)
        && panic_message(|| {
            let _ = prop("zero", bools(), |_| true).attempts(0);
        })
        .is_some();

    let rng_ok = property_rng(seed, "meta") == Rng::for_property(seed, "meta");

    // Allowance::new(0) -> "was not tested"; deadlines accepted.
    let zero_out = evaluate_property(seed, &p, false, &Allowance::new(0), None);
    let zero_ok = !zero_out.holds
        && zero_out
            .error
            .as_deref()
            .is_some_and(|e| e.contains("was not tested"));
    let timed = Allowance::new(5)
        .with_deadline(Instant::now() + Duration::from_secs(5))
        .with_shrink_deadline(Instant::now() + Duration::from_secs(5));
    let timed_ok = evaluate_property(seed, &p, false, &timed, None).holds;

    // Outcome::new & saturating evaluations().
    let mut o = Outcome::new("x", true);
    o.attempts = 3;
    o.discards = 10;
    let outcome_ok = o.evaluations() == 0;

    // first_arguments(count == 0) and high-discard SpecificationError.
    let zero_args = first_arguments(&p, seed, 0) == Ok(Vec::new());
    let never_p = prop("never", constant(0u8).filter(|_| false), |_| true);
    let err_args = match first_arguments(&never_p, seed, 1) {
        Err(e) => {
            let _: &dyn std::error::Error = &e;
            !e.message().is_empty() && e.to_string() == e.message()
        }
        Ok(_) => false,
    };

    // Observer::on_found fires on non-negated failure, suppressed under neg.
    let failing = prop("fails", constant(1u8), |_: u8| false);
    let mut found_normal = 0usize;
    let mut cb1 = |_: &CounterExample| found_normal += 1;
    let _ = evaluate_property(
        seed,
        &failing,
        false,
        &Allowance::new(5),
        Some(&mut cb1),
    );
    let mut found_neg = 0usize;
    let mut cb2 = |_: &CounterExample| found_neg += 1;
    let neg_out = evaluate_property(
        seed,
        &failing,
        true,
        &Allowance::new(5),
        Some(&mut cb2),
    );
    // Double negation neg(neg(p)) agrees with p.
    let mut rec_plain = Record::default();
    let mut rec_dbl = Record::default();
    let h_plain =
        evaluate(seed, &Spec::from(p.clone()), &mut rec_plain).expect("unique");
    let h_dbl = evaluate(seed, &neg(neg(p)), &mut rec_dbl).expect("unique");
    // Negated evaluate_recorded with a failing replay holds and suppresses on_found.
    let recorded =
        Recorded::new(seed, 0, vec![("_0".to_string(), "1".to_string())]);
    let mut found_rec_neg = 0usize;
    let mut cb3 = |_: &CounterExample| found_rec_neg += 1;
    let rec_neg_out = evaluate_recorded(
        seed,
        &failing,
        true,
        &Allowance::new(5),
        Some(&mut cb3),
        &[recorded],
    );

    meta_ok
        && rng_ok
        && zero_ok
        && timed_ok
        && outcome_ok
        && zero_args
        && err_args
        && found_normal == 1
        && found_neg == 0
        && neg_out.holds
        && h_plain == h_dbl
        && rec_neg_out.holds
        && found_rec_neg == 0
}

/// What attempt `attempt` of `prop` drew in a run seeded with `seed`, by
/// parameter name, as a regressions file records it (`_0` for a
/// property that does not name its arguments). The property's generator
/// discards nothing, so the attempt's draw is its `attempt`-th example.
fn drawn_by(prop: &Prop, seed: u64, attempt: usize) -> Vec<(String, String)> {
    let examples =
        first_arguments(prop, seed, attempt + 1).expect("nothing discarded");
    let example = &examples[attempt];
    if example.arguments.is_empty() {
        vec![("_0".to_string(), example.args.clone())]
    } else {
        example
            .arguments
            .iter()
            .map(|argument| (argument.name.clone(), argument.value.clone()))
            .collect()
    }
}

/// A property failing on about one value in seven.
fn sevens() -> Prop {
    prop("not three mod seven", int_range(0u32, 1000), |x: u32| {
        x % 7 != 3
    })
}

#[minigun::prop(
    "pairs sum to three mod seven",
    a = int_range(0u32, 100),
    b = int_range(0u32, 100)
)]
fn named_sevens(a: u32, b: u32) -> bool {
    (a + b) % 7 != 3
}

#[minigun::prop(
    "a recorded failing draw replays first, shrinking as in its run",
    seed = seeds(),
    other = seeds(),
    named = bools()
)]
fn recorded_replays(seed: u64, other: u64, named: bool) -> bool {
    let prop = if named {
        specify::collect(&named_sevens())[0].clone()
    } else {
        sevens()
    };
    let found = evaluate_property(seed, &prop, false, &attempts(1000), None)
        .counter_example
        .expect("one value in seven fails");
    let recorded = Recorded::new(
        seed,
        found.attempt,
        drawn_by(&prop, seed, found.attempt),
    );
    // From another run's seed: the replay is the counterexample, marked
    // with the recorded seed, and no attempt is made.
    let outcome = evaluate_recorded(
        other,
        &prop,
        false,
        &attempts(1000),
        None,
        &[recorded],
    );
    let Some(replayed) = outcome.counter_example else {
        return false;
    };
    !outcome.holds
        && outcome.error.is_none()
        && outcome.attempts == 0
        && outcome.replayed == 1
        && outcome.stale.is_empty()
        && replayed.seed == Some(seed)
        && replayed.attempt == found.attempt
        && replayed.args == found.args
        && replayed.path == found.path
}

#[minigun::prop(
    "a stale recorded draw fails its property, naming the draw",
    seed = seeds(),
    attempt = int_range(0usize, 20),
    holds = bools()
)]
fn stale_fails(seed: u64, attempt: usize, holds: bool) -> bool {
    let prop = if holds {
        prop("holds", int_range(0u32, 1000), |_: u32| true)
    } else {
        sevens()
    };
    // Text no attempt draws.
    let recorded = Recorded::new(
        seed,
        attempt,
        vec![("_0".to_string(), "not drawn".to_string())],
    );
    let outcome = evaluate_recorded(
        seed,
        &prop,
        false,
        &attempts(1000),
        None,
        std::slice::from_ref(&recorded),
    );
    let stale = format!(
        "Property \"{}\" has recorded counter examples that no longer draw \
         the arguments they drew when recorded, so one of its generators \
         changed: attempt {} of seed {seed}. They no longer cover the \
         failures they recorded; remove them from the regressions file",
        prop.desc(),
        attempt + 1
    );
    // The property's own attempts still run, and its counterexample is
    // its own.
    !outcome.holds
        && outcome.stale == [recorded]
        && outcome.replayed == 0
        && outcome.error.as_deref() == Some(stale.as_str())
        && outcome.attempts > 0
        && outcome
            .counter_example
            .is_none_or(|example| example.seed.is_none())
}

#[minigun::prop(
    "a recorded draw that holds lets the attempts run, its labels uncounted",
    seed = seeds(),
    attempt = int_range(0usize, 20)
)]
fn recorded_holds(seed: u64, attempt: usize) -> bool {
    let prop = prop("labelled", int_range(0u32, 1000), |_: u32| {
        minigun::label("seen");
    });
    let recorded = Recorded::new(seed, attempt, drawn_by(&prop, seed, attempt));
    let outcome =
        evaluate_recorded(seed, &prop, false, &attempts(50), None, &[recorded]);
    outcome.holds
        && outcome.replayed == 1
        && outcome.attempts == 50
        && outcome.labels.get("seen") == Some(&50)
}

#[minigun::prop(
    "a recorded draw the law rejects with assume is skipped",
    seed = seeds(),
    attempt = int_range(0usize, 20)
)]
fn recorded_assumed(seed: u64, attempt: usize) -> bool {
    let probe = prop("rejects", int_range(0u32, 1000), |_: u32| true);
    let drawn = drawn_by(&probe, seed, attempt);
    let rejected: u32 = drawn[0].1.parse().expect("a number");
    let prop = prop("rejects", int_range(0u32, 1000), move |x: u32| {
        assume(x != rejected);
    });
    let recorded = Recorded::new(seed, attempt, drawn);
    let outcome =
        evaluate_recorded(seed, &prop, false, &attempts(50), None, &[recorded]);
    outcome.replayed == 0 && outcome.stale.is_empty() && outcome.attempts == 50
}

#[minigun::prop(
    "evaluate replays the draws its observer gives",
    seed = seeds(),
    other = seeds()
)]
fn observer_recorded(seed: u64, other: u64) -> bool {
    struct Replaying(Vec<Recorded>, Vec<Outcome>);
    impl Observer for Replaying {
        fn allowance(&mut self, _prop: &Prop) -> Allowance {
            Allowance::new(1000)
        }
        fn recorded(&mut self, _prop: &Prop) -> Vec<Recorded> {
            self.0.clone()
        }
        fn on_outcome(&mut self, outcome: &Outcome) {
            self.1.push(outcome.clone());
        }
    }
    let prop = sevens();
    let found = evaluate_property(seed, &prop, false, &attempts(1000), None)
        .counter_example
        .expect("one value in seven fails");
    let recorded = Recorded::new(
        seed,
        found.attempt,
        drawn_by(&prop, seed, found.attempt),
    );
    let mut observer = Replaying(vec![recorded], Vec::new());
    let spec: Spec = prop.into();
    evaluate(other, &spec, &mut observer) == Ok(false)
        && observer.1.len() == 1
        && observer.1[0].replayed == 1
        && observer.1[0]
            .counter_example
            .as_ref()
            .is_some_and(|example| example.seed == Some(seed))
}

/// The draw a counterexample was found at, from its run's own record,
/// by parameter name.
fn found_drawn(
    example: &minigun::search::CounterExample,
) -> Vec<(String, String)> {
    match example.path_arguments.first() {
        Some(arguments) => arguments
            .iter()
            .map(|argument| (argument.name.clone(), argument.value.clone()))
            .collect(),
        None => vec![("_0".to_string(), example.path[0].clone())],
    }
}

#[minigun::prop(
    "a recorded draw replays past discarded attempts and unordered sets",
    seed = seeds(),
    other = seeds(),
    sets = bools()
)]
fn recorded_discards_and_sets(seed: u64, other: u64, sets: bool) -> bool {
    let prop = if sets {
        prop(
            "big sets",
            bounded_hash_sets(0, 12, int_range(0u32, 1000)),
            |xs: HashSet<u32>| xs.len() < 6,
        )
    } else {
        let evens = int_range(0u32, 1000).filter(|x: &u32| x.is_multiple_of(2));
        prop("evens", evens, |x: u32| x % 7 != 3)
    };
    let Some(found) =
        evaluate_property(seed, &prop, false, &attempts(1000), None)
            .counter_example
    else {
        return true;
    };
    let recorded = Recorded::new(seed, found.attempt, found_drawn(&found));
    let outcome = evaluate_recorded(
        other,
        &prop,
        false,
        &attempts(1000),
        None,
        &[recorded],
    );
    outcome.replayed == 1
        && outcome.stale.is_empty()
        && outcome
            .counter_example
            .is_some_and(|example| example.seed == Some(seed))
}

#[minigun::prop(
    "a recorded draw under another name is stale",
    seed = seeds(),
    attempt = int_range(0usize, 20)
)]
fn renamed_stale(seed: u64, attempt: usize) -> bool {
    let prop = specify::collect(&named_sevens())[0].clone();
    let mut drawn = drawn_by(&prop, seed, attempt);
    drawn[1].0 = "c".to_string();
    let recorded = Recorded::new(seed, attempt, drawn);
    let outcome =
        evaluate_recorded(seed, &prop, false, &attempts(50), None, &[recorded]);
    outcome.stale.len() == 1 && outcome.replayed == 0
}

#[minigun::prop(
    "a stale draw's error comes before the property's own",
    seed = seeds(),
    attempt = int_range(0usize, 20)
)]
fn stale_error_first(seed: u64, attempt: usize) -> bool {
    let holds = prop("holds", int_range(0u32, 1000), |_: u32| true);
    let recorded = Recorded::new(
        seed,
        attempt,
        vec![("_0".to_string(), "not drawn".to_string())],
    );
    // Negated, the property expects a counterexample and finds none.
    let outcome =
        evaluate_recorded(seed, &holds, true, &attempts(50), None, &[recorded]);
    let expected = format!(
        "Property \"holds\" has recorded counter examples that no longer \
         draw the arguments they drew when recorded, so one of its \
         generators changed: attempt {} of seed {seed}. They no longer \
         cover the failures they recorded; remove them from the \
         regressions file\nFound no counter example for \"holds\" however \
         one was expected",
        attempt + 1
    );
    !outcome.holds && outcome.error.as_deref() == Some(expected.as_str())
}

#[minigun::prop(
    "replays run in order: holding ones counted, the first failing one wins",
    seed = seeds(),
    other = seeds()
)]
fn replays_in_order(seed: u64, other: u64) -> bool {
    let prop = sevens();
    let examples = first_arguments(&prop, seed, 200).expect("no discards");
    let fails = |k: &usize| {
        examples[*k].args.parse::<u32>().expect("a number") % 7 == 3
    };
    let failing: Vec<usize> =
        (0..examples.len()).filter(fails).take(2).collect();
    let Some(holding) = (0..examples.len()).find(|k| !fails(k)) else {
        return true;
    };
    if failing.len() < 2 {
        return true;
    }
    let entry = |k: usize| Recorded::new(seed, k, drawn_by(&prop, seed, k));
    let entries = [entry(holding), entry(failing[1]), entry(failing[0])];
    let outcome =
        evaluate_recorded(other, &prop, false, &attempts(50), None, &entries);
    outcome.replayed == 2
        && outcome.attempts == 0
        && outcome.counter_example.is_some_and(|example| {
            example.seed == Some(seed) && example.attempt == failing[1]
        })
}
