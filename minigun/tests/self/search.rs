//! Properties of the counterexample search and shrinking.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::panic::AssertUnwindSafe;
use std::time::Instant;

use minigun::generate::{
    PRINTABLE, bools, bounded_btree_maps, bounded_strings, bounded_vecs,
    constant, float_range, floats, int_range, options, strings, tuples, vecs,
};
use minigun::search::{
    Argument, CounterExample, Coverage, find_counter_example,
};
use minigun::{Failure, Rng, Spec, assume, conj, cover, discard, label, prop};

use crate::support::{panic_message, search, seeds};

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
            ..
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
            Failure::Panic {
                message,
                location: Some(location),
                ..
            } if *message == expected.to_string() && *location == at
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

/// One label counted `count` times.
fn counted(name: &str, count: usize) -> BTreeMap<String, usize> {
    BTreeMap::from([(name.to_string(), count)])
}

#[prop(
    "labels count the tested attempts that carry them, once per attempt",
    seed = seeds(),
    modulus = int_range(1u32, 9),
    count = int_range(1usize, 200)
)]
fn labels_counted(seed: u64, modulus: u32, count: usize) -> bool {
    let remainders = RefCell::new(Vec::new());
    let result = search(seed, &int_range(0u32, 1000), count, |x| {
        remainders.borrow_mut().push(x % modulus);
        label(&format!("r{}", x % modulus));
        label("every");
        label("every");
        true
    });
    let mut expected = counted("every", count);
    for remainder in remainders.borrow().iter() {
        *expected.entry(format!("r{remainder}")).or_insert(0) += 1;
    }
    result.labels == expected && result.coverage.is_empty()
}

#[prop(
    "a discarded attempt's labels are dropped",
    seed = seeds(),
    modulus = int_range(2u32, 5),
    count = int_range(1usize, 200)
)]
fn labels_discarded(seed: u64, modulus: u32, count: usize) -> bool {
    let result = search(seed, &int_range(0u32, 1000), count, |x| {
        label("drawn");
        assume(x % modulus != 0);
        true
    });
    result.labels.get("drawn").copied().unwrap_or(0) == result.evaluations()
}

// Run by an outer search, which must not record the shrunk candidates'
// labels either.
#[prop(
    "shrunk candidates are not counted in the labels",
    seed = seeds(),
    threshold = int_range(1i64, 500),
    upper = int_range(1000i64, 10_000)
)]
fn labels_shrinking(seed: u64, threshold: i64, upper: i64) -> bool {
    let calls = Cell::new(0usize);
    let inner = RefCell::new(None);
    let outer = search(seed, &constant(()), 1, |()| {
        label("outer");
        *inner.borrow_mut() =
            Some(search(seed, &int_range(0, upper), 200, |x| {
                calls.set(calls.get() + 1);
                label("evaluated");
                x < threshold
            }));
        true
    });
    inner.into_inner().is_some_and(|result| {
        result.counter_example.is_some()
            && calls.get() > result.evaluations()
            && result.labels == counted("evaluated", result.evaluations())
    }) && outer.labels == counted("outer", 1)
}

#[prop(
    "a search run by a law keeps its labels apart from the outer search",
    seed = seeds(),
    count = int_range(1usize, 20)
)]
fn labels_nested(seed: u64, count: usize) -> bool {
    let inner = RefCell::new(Vec::new());
    let outer = search(seed, &int_range(0u64, 1000), count, |x| {
        label("before");
        let nested = search(seed ^ x, &int_range(0u32, 1000), count, |_| {
            label("inner");
            true
        });
        inner.borrow_mut().push(nested.labels);
        label("after");
        true
    });
    let mut expected = counted("before", count);
    expected.insert("after".to_string(), count);
    outer.labels == expected
        && inner
            .borrow()
            .iter()
            .all(|labels| *labels == counted("inner", count))
}

// The recorder is per thread and this law runs inside a search, so the
// calls run on a fresh thread, outside any search.
#[prop("labels outside a search do nothing", name = strings(PRINTABLE))]
fn labels_outside(name: String) -> bool {
    std::thread::spawn(move || {
        label(&name);
        cover(0.5, true, &name);
        // Two requirements of one label conflict only within a search.
        cover(0.25, true, &name);
    })
    .join()
    .is_ok()
}

// A panic escaping a search run by a law, here from its generator, must
// still give the outer search its recorder back.
#[prop(
    "a search left by a panic restores the outer search's labels",
    seed = seeds(),
    count = int_range(1usize, 20)
)]
fn labels_unwound(seed: u64, count: usize) -> bool {
    let outer = search(seed, &int_range(0u32, 1000), count, |_| {
        label("before");
        let panicking = int_range(0u32, 9).map(|_| -> u32 { panic!("drawn") });
        let escaped = std::panic::catch_unwind(AssertUnwindSafe(|| {
            search(seed, &panicking, count, |_| {
                label("inner");
                true
            })
        }));
        label("after");
        escaped.is_err()
    });
    let mut expected = counted("before", count);
    expected.insert("after".to_string(), count);
    outer.counter_example.is_none() && outer.labels == expected
}

// The boundary fractions are checked on every attempt; a drawn float
// would rarely be one. Each call is caught by a search of its own, so
// the label has no requirement yet.
#[prop("cover accepts exactly the fractions in (0, 1]", drawn = floats())]
fn cover_range(drawn: f64) -> bool {
    [
        drawn,
        -1.0,
        -0.0,
        0.0,
        1e-300,
        0.5,
        1.0,
        1.000_000_1,
        2.0,
        f64::NAN,
        f64::INFINITY,
    ]
    .into_iter()
    .all(|fraction| {
        let refused = panic_message(|| cover(fraction, true, "c"));
        refused.is_none() == (fraction > 0.0 && fraction <= 1.0)
            && refused.is_none_or(|message| {
                message.starts_with("cover requires 0 < fraction <= 1")
            })
    })
}

#[prop(
    "cover records its requirement and labels the attempts in its class",
    seed = seeds(),
    fraction = float_range(0.01, 1.0),
    below = int_range(0u32, 9),
    count = int_range(1usize, 100)
)]
fn cover_records(seed: u64, fraction: f64, below: u32, count: usize) -> bool {
    let hits = Cell::new(0usize);
    let result = search(seed, &int_range(0u32, 9), count, |x| {
        if x < below {
            hits.set(hits.get() + 1);
        }
        cover(fraction, x < below, "low");
        true
    });
    let expected = if hits.get() > 0 {
        counted("low", hits.get())
    } else {
        BTreeMap::new()
    };
    result.coverage == [Coverage::new("low", fraction)]
        && result.labels == expected
}

#[prop(
    "two requirements of one label fail the law with a panic",
    first = float_range(0.01, 0.5),
    second = float_range(0.51, 1.0)
)]
fn cover_conflict(first: f64, second: f64) -> bool {
    panic_message(|| {
        cover(first, true, "c");
        cover(second, true, "c");
    })
    .is_some_and(|message| message.ends_with("a label has one requirement"))
        && panic_message(|| {
            cover(first, true, "c");
            cover(first, false, "c");
        })
        .is_none()
}

#[prop(
    "a search cut short by its deadline keeps the labels of its attempts",
    seed = seeds(),
    discarded = int_range(0usize, 50)
)]
fn labels_deadline(seed: u64, discarded: usize) -> bool {
    let calls = Cell::new(0usize);
    let result = find_counter_example(
        &mut Rng::seed(seed),
        |_: u32| {
            calls.set(calls.get() + 1);
            label("drawn");
            if calls.get() <= discarded {
                discard();
            }
            cover(0.5, true, "tested");
            true
        },
        &int_range(0u32, 1000),
        100,
        Some(Instant::now()),
        None,
        None,
    );
    let floor = minigun::budget::MINIMUM_BASELINE;
    let mut expected = counted("drawn", floor);
    expected.insert("tested".to_string(), floor);
    result.attempts == discarded + floor
        && result.labels == expected
        && result.coverage == [Coverage::new("tested", 0.5)]
}

/// A long value's rows: numbers, strings holding brackets, commas and
/// quotes, and maps of options.
type Rows = Vec<(u32, Vec<String>, BTreeMap<u8, Option<u16>>)>;

#[prop(
    "a long argument lays out within 72 characters and rejoins to one line",
    rows = bounded_vecs(
        0,
        8,
        tuples((
            int_range(0u32, 100_000),
            bounded_vecs(0, 5, bounded_strings(0, 6, "ab[](){}, '\"\\")),
            bounded_btree_maps(0, 4, int_range(0u8, 255), options(int_range(0u16, 9999))),
        )),
    )
)]
fn long_layout(rows: Rows) -> bool {
    let argument = Argument::new("rows", &rows);
    let long = argument.value.chars().count() > 72;
    let Some(pretty) = argument.pretty else {
        return !long;
    };
    // Each break replaces the space after a comma; no line is too long,
    // since every piece that cannot break is short.
    let lines: Vec<&str> = pretty.split('\n').collect();
    let rejoined = lines
        .iter()
        .enumerate()
        .map(|(index, line)| if index == 0 { *line } else { line.trim_start() })
        .collect::<Vec<_>>()
        .join(" ");
    long && lines.len() > 1
        && rejoined == argument.value
        && lines.iter().all(|line| line.chars().count() <= 72)
        && lines[..lines.len() - 1]
            .iter()
            .all(|line| line.ends_with(','))
}

#[prop(
    "a long list of lists lays out as pprint lays it out",
    xss = bounded_vecs(0, 12, bounded_vecs(0, 30, int_range(0u8, 255)))
)]
fn nested_layout(xss: Vec<Vec<u8>>) -> bool {
    // pprint's layout: past 72 characters, one list a line after the
    // bracket; a list breaks too when, with the bracket before it and the
    // comma or bracket after it, it does not fit, one number a line.
    let flat = format!("{xss:?}");
    let expected = (flat.len() > 72).then(|| {
        let rows: Vec<String> = xss
            .iter()
            .map(|xs| {
                let line = format!("{xs:?}");
                if line.len() + 2 <= 72 {
                    line
                } else {
                    let items: Vec<String> =
                        xs.iter().map(u8::to_string).collect();
                    format!("[{}]", items.join(",\n  "))
                }
            })
            .collect();
        format!("[{}]", rows.join(",\n "))
    });
    Argument::new("xss", &xss).pretty == expected
}

fn failure_of(kind: u8) -> Failure {
    match kind {
        0 => Failure::False,
        1 => Failure::Err("e1".to_string()),
        2 => Failure::Err("e2".to_string()),
        3 => {
            search(0, &constant(0u8), 1, |_| {
                panic!("p1");
                #[allow(unreachable_code)]
                true
            })
            .counter_example
            .expect("panic")
            .failure
        }
        4 => {
            search(0, &constant(0u8), 1, |_| {
                panic!("p2");
                #[allow(unreachable_code)]
                true
            })
            .counter_example
            .expect("panic")
            .failure
        }
        _ => {
            search(0, &constant(0u8), 1, |_| {
                std::panic::resume_unwind(Box::new(7usize));
                #[allow(unreachable_code)]
                true
            })
            .counter_example
            .expect("unwind")
            .failure
        }
    }
}

#[prop(
    "Failure::same_kind is an equivalence relation and Display is non-empty",
    ka = int_range(0u8, 5),
    kb = int_range(0u8, 5),
    kc = int_range(0u8, 5),
    attempts = 200
)]
fn failure_same_kind_and_display(ka: u8, kb: u8, kc: u8) -> bool {
    let (a, b, c) = (failure_of(ka), failure_of(kb), failure_of(kc));
    let refl = a.same_kind(&a);
    let sym = a.same_kind(&b) == b.same_kind(&a);
    let trans = !(a.same_kind(&b) && b.same_kind(&c)) || a.same_kind(&c);
    let disp = !a.to_string().is_empty();
    refl && sym && trans && disp
}

#[prop(
    "shrink_deadline stops shrinking early with minimal == false, on_found fires once, and unit/Ok verdicts hold",
    seed = seeds(),
    use_unit = bools(),
    attempts = 100
)]
fn shrink_deadline_on_found_and_verdicts(seed: u64, use_unit: bool) -> bool {
    // Passing () and Ok(()) verdicts never call on_found.
    let mut pass_found = 0usize;
    let mut on_pass = |_: &CounterExample| pass_found += 1;
    let pass_res = if use_unit {
        find_counter_example(
            &mut Rng::seed(seed),
            |_: u8| {},
            &int_range(0u8, 10),
            10,
            None,
            None,
            Some(&mut on_pass),
        )
    } else {
        find_counter_example(
            &mut Rng::seed(seed),
            |_: u8| Ok::<(), &str>(()),
            &int_range(0u8, 10),
            10,
            None,
            None,
            Some(&mut on_pass),
        )
    };
    if pass_res.counter_example.is_some() || pass_found != 0 {
        return false;
    }

    // Expired shrink_deadline stops immediately on a shrinkable failure.
    // The shrink target (10) passes, so every failing value has non-empty shrinks.
    let mut found_snapshots = Vec::new();
    let mut on_fail = |ce: &CounterExample| {
        found_snapshots.push((ce.path.is_empty(), ce.shrinks, ce.minimal));
    };
    let past = Some(
        Instant::now()
            .checked_sub(std::time::Duration::from_secs(1))
            .unwrap_or_else(Instant::now),
    );
    let res = find_counter_example(
        &mut Rng::seed(seed),
        |x: i32| x <= 10,
        &int_range(10, 1000),
        10,
        None,
        past,
        Some(&mut on_fail),
    );
    let Some(ce) = res.counter_example else {
        return false;
    };
    let on_found_ok = found_snapshots == vec![(true, 0, true)];
    let deadline_ok = !ce.minimal && ce.shrinks == 0;

    // Non-string resume_unwind payload yields Panic { location: None, .. }.
    let unwind = find_counter_example(
        &mut Rng::seed(seed),
        |_: u8| {
            std::panic::resume_unwind(Box::new(12345usize));
            #[allow(unreachable_code)]
            true
        },
        &constant(0u8),
        1,
        None,
        None,
        None,
    );
    let unwind_ok = matches!(
        unwind.counter_example.map(|c| c.failure),
        Some(Failure::Panic { location: None, .. })
    );
    on_found_ok && deadline_ok && unwind_ok
}

pub fn spec() -> Spec {
    conj![
        long_layout(),
        nested_layout(),
        float_boundary(),
        integer_boundary(),
        logarithmic_evaluations(),
        list_of_zeros(),
        panic_same_location(),
        false_never_panic(),
        error_as_error(),
        failure_same_kind_and_display(),
        shrink_deadline_on_found_and_verdicts(),
        always_holds(),
        stops_at_failure(),
        discards_counted(),
        equal_seeds(),
        labels_counted(),
        labels_discarded(),
        labels_shrinking(),
        labels_nested(),
        labels_outside(),
        labels_unwound(),
        cover_range(),
        cover_records(),
        cover_conflict(),
        labels_deadline(),
    ]
}
