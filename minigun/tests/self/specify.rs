//! Properties of specifications and their evaluation.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use minigun::generate::{
    EXAMPLE_DRAWS_PER_VALUE, bools, bounded_btree_maps, bounded_vecs,
    float_range, int_range, one_of, tuples, vecs,
};
use minigun::search::Coverage;
use minigun::specify::{
    self, Allowance, COVERAGE_Z, Observer, Outcome, Prop, check_unique,
    combine, coverage_shortfalls, coverage_upper_bound, evaluate,
    evaluate_property, first_arguments, leaves, select,
};
use minigun::{Spec, assume, conj, cover, neg, prop};

use crate::support::{panic_message, seeds};

/// Records outcomes, with a fixed number of attempts per property.
#[derive(Default)]
struct Record {
    started: Vec<String>,
    outcomes: Vec<Outcome>,
}

impl Observer for Record {
    fn allowance(&mut self, _prop: &Prop) -> Allowance {
        Allowance {
            max_attempts: 50,
            deadline: None,
            shrink_deadline: None,
        }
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
        .map(|(name, fraction)| Coverage { name, fraction })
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
    let all = [Coverage {
        name: "all".to_string(),
        fraction: 1.0,
    }];
    // A requirement at the bound itself is met, one just above it is
    // not: the comparison is strict, as in minigun-py.
    let hits = counts.get("a").copied().unwrap_or(0);
    let bound = coverage_upper_bound(hits, evaluations);
    let edge = |fraction: f64| {
        coverage_shortfalls(
            &counts,
            &[Coverage {
                name: "a".to_string(),
                fraction,
            }],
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
    Allowance {
        max_attempts,
        deadline: None,
        shrink_deadline: None,
    }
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
        && outcome.coverage
            == [Coverage {
                name: "never".to_string(),
                fraction: 1.0,
            }]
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
    let allowance = Allowance {
        max_attempts: EXAMPLE_DRAWS_PER_VALUE * count,
        deadline: None,
        shrink_deadline: None,
    };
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
    let allowance = Allowance {
        max_attempts: 1,
        deadline: None,
        shrink_deadline: None,
    };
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
    ]
}
