//! Properties of the counterexample search and shrinking.

use std::cell::Cell;

use minigun::generate::{float_range, int_range, vecs};
use minigun::search::{CounterExample, find_counter_example};
use minigun::{Failure, Rng, Spec, conj, prop};

use crate::support::{search, seeds};

// At least half of the range fails, as for integers; halving
// stops one part in a billion from the boundary, well inside the
// tolerance. minigun-py's law.
#[prop(
    "float counterexamples shrink to the boundary",
    seed = seeds(),
    threshold = float_range(1.0, 1000.0),
    spread = float_range(2.0, 10.0)
)]
fn float_boundary(seed: u64, threshold: f64, spread: f64) -> bool {
    let upper = threshold * spread;
    let result =
        search(seed, &float_range(0.0, upper), 200, |x: f64| x < threshold);
    result.counter_example.is_some_and(|found| {
        found
            .args
            .parse::<f64>()
            .is_ok_and(|x| threshold <= x && x <= threshold * (1.0 + 1e-6))
    })
}

// With upper at least twice the threshold, half the draws fail
// the law, so 200 attempts find a counterexample but for a 2^-200
// chance.
#[prop(
    "integer counterexamples shrink to the exact boundary",
    seed = seeds(),
    threshold = int_range(1i64, 500),
    upper = int_range(1000i64, 10_000)
)]
fn integer_boundary(seed: u64, threshold: i64, upper: i64) -> bool {
    let result = search(seed, &int_range(0, upper), 200, |x| x < threshold);
    result.counter_example.is_some_and(|found| {
        found.args == threshold.to_string() && found.minimal
    })
}

#[prop(
    "shrinking evaluates the law a logarithmic number of times",
    seed = seeds(),
    threshold = int_range(1i64, 500),
    upper = int_range(1000i64, 10_000)
)]
fn logarithmic_evaluations(seed: u64, threshold: i64, upper: i64) -> bool {
    let calls = Cell::new(0usize);
    let result = search(seed, &int_range(0, upper), 200, |x| {
        calls.set(calls.get() + 1);
        x < threshold
    });
    // A bisection halves the interval per evaluation; the final
    // node's alternatives are walked once more, as minigun-py
    // bounds it.
    let depth = (upper as f64).log2() + 2.0;
    result.counter_example.is_some()
        && calls.get() as f64 <= result.evaluations() as f64 + 2.0 * depth
}

#[prop(
    "list counterexamples shrink to the shortest list of zeros",
    seed = seeds(),
    length = int_range(1usize, 4)
)]
fn list_of_zeros(seed: u64, length: usize) -> bool {
    let result = search(
        seed,
        &vecs(int_range(-10_000, 10_000)),
        300,
        |xs: Vec<i32>| xs.len() < length,
    );
    result
        .counter_example
        .is_some_and(|found| found.args == format!("{:?}", vec![0; length]))
}

#[prop(
    "a panic shrinks only to a panic at the same location",
    seed = seeds(),
    split = int_range(11i32, 1000)
)]
fn panic_same_location(seed: u64, split: i32) -> bool {
    // At and above the split the law panics at one location,
    // from 11 up to it at another, both with the message x.
    // Shrinks of a counterexample found above the split pass
    // through values that panic at the second location; none
    // may be accepted, while shrinks at the same location are
    // accepted though their messages differ.
    let law = move |x: i32| {
        assert!(x < split, "{x}");
        assert!(x <= 10, "{x}");
    };
    let mut found_failure = None;
    let mut on_found = |example: &CounterExample| {
        found_failure = Some(example.failure.clone());
    };
    let result = find_counter_example(
        &mut Rng::seed(seed),
        law,
        &int_range(0, 10_000),
        100,
        None,
        None,
        Some(&mut on_found),
    );
    let (
        Some(found),
        Some(Failure::Panic {
            message: first,
            location: Some(at),
        }),
    ) = (result.counter_example, found_failure)
    else {
        return false;
    };
    let Ok(drawn) = first.parse::<i32>() else {
        return false;
    };
    let expected = if drawn >= split { split } else { 11 };
    found.args == expected.to_string()
        && matches!(
            &found.failure,
            Failure::Panic { message, location: Some(location) }
                if *message == expected.to_string() && *location == at
        )
}

#[prop(
    "a false result never shrinks into a panic",
    seed = seeds(),
    floor = int_range(1i32, 1000)
)]
fn false_never_panic(seed: u64, floor: i32) -> bool {
    // Below the floor the law panics; from the floor up to
    // 999 above it, it is false. Shrinks of a false result
    // pass through values that panic; none may be accepted.
    let law = move |x: i32| {
        assert!(x >= floor, "below the floor");
        x >= floor + 1000
    };
    let mut found_failure = None;
    let mut on_found = |example: &CounterExample| {
        found_failure = Some(example.failure.clone());
    };
    let result = find_counter_example(
        &mut Rng::seed(seed),
        law,
        &int_range(0, floor + 999),
        100,
        None,
        None,
        Some(&mut on_found),
    );
    match (result.counter_example, found_failure) {
        (Some(found), Some(Failure::False)) => {
            found.args == floor.to_string() && found.failure == Failure::False
        }
        (Some(found), Some(Failure::Panic { .. })) => {
            found.args == "0" && matches!(found.failure, Failure::Panic { .. })
        }
        _ => false,
    }
}

#[prop(
    "an error shrinks as an error, reporting the last one",
    seed = seeds(),
    threshold = int_range(1i32, 500)
)]
fn error_as_error(seed: u64, threshold: i32) -> bool {
    let law = move |x: i32| if x < threshold { Ok(()) } else { Err(x) };
    let result = search(seed, &int_range(0, 10_000), 200, law);
    result.counter_example.is_some_and(|found| {
        found.args == threshold.to_string()
            && found.failure == Failure::Err(threshold.to_string())
    })
}

#[prop(
    "a law that always holds has no counterexample",
    seed = seeds(),
    bound = int_range(0usize, 50)
)]
fn always_holds(seed: u64, bound: usize) -> bool {
    let result = search(seed, &int_range(0, 9), bound, |_| true);
    result.counter_example.is_none()
        && result.attempts == bound
        && result.discards == 0
}

#[prop(
    "a search stops at the attempt that finds a counterexample",
    seed = seeds(),
    failing = int_range(1usize, 50)
)]
fn stops_at_failure(seed: u64, failing: usize) -> bool {
    let calls = Cell::new(0);
    let result = search(seed, &int_range(0, 9), 100, |_| {
        calls.set(calls.get() + 1);
        calls.get() < failing
    });
    result
        .counter_example
        .is_some_and(|found| found.attempt == failing - 1)
        && result.attempts == failing
        && result.discards == 0
}

#[prop(
    "rejected draws and assumptions are counted as discards",
    seed = seeds(),
    count = int_range(1usize, 50)
)]
fn discards_counted(seed: u64, count: usize) -> bool {
    let never = int_range(0, 9).filter(|_| false);
    let rejected = search(seed, &never, count, |_| true);
    let assumed = search(seed, &int_range(0, 9), count, |_| {
        minigun::assume(false);
        true
    });
    rejected.discards == count
        && rejected.evaluations() == 0
        && assumed.discards == count
        && assumed.evaluations() == 0
}

#[prop(
    "equal seeds give equal searches",
    seed = seeds(),
    threshold = int_range(0i32, 10_000)
)]
fn equal_seeds(seed: u64, threshold: i32) -> bool {
    let run = || {
        search(seed, &vecs(int_range(0, 10_000)), 100, |xs: Vec<i32>| {
            xs.iter().sum::<i32>() < threshold
        })
    };
    run() == run()
}

pub fn spec() -> Spec {
    conj![
        float_boundary(),
        integer_boundary(),
        logarithmic_evaluations(),
        list_of_zeros(),
        panic_same_location(),
        false_never_panic(),
        error_as_error(),
        always_holds(),
        stops_at_failure(),
        discards_counted(),
        equal_seeds(),
    ]
}
