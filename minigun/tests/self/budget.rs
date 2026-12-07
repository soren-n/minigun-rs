//! Properties of the attempt policy and the time budget.

use std::time::Duration;

use minigun::budget::{
    COVERAGE_MISS, MINIMUM_BASELINE, PropertyPlan, TimeBudget,
    UNBOUNDED_BASELINE, UNBOUNDED_LIMIT, attempt_limit, baseline_attempts,
    coverage_attempts, share,
};
use minigun::generate::{bools, bounded_vecs, int_range};
use minigun::{Cardinality, Spec, conj, prop};

/// Plans of properties `p0`, `p1`, ..., declared where `declared[i]`.
fn plans(declared: &[bool]) -> Vec<PropertyPlan> {
    declared
        .iter()
        .enumerate()
        .map(|(index, &declared)| {
            PropertyPlan::new(
                format!("p{index}"),
                Cardinality::INFINITE,
                100,
                declared,
            )
        })
        .collect()
}

#[prop(
    "coverage attempts leave a value undrawn with chance at most the miss",
    size = int_range(2u32, 700)
)]
fn coverage_miss(size: u32) -> bool {
    let size = f64::from(size);
    let attempts = coverage_attempts(size, UNBOUNDED_LIMIT);
    let miss = |k: usize| size * (1.0 - 1.0 / size).powf(k as f64);
    // The least such count: one fewer misses too often.
    miss(attempts) <= COVERAGE_MISS * (1.0 + 1e-9)
        && miss(attempts - 1) > COVERAGE_MISS * (1.0 - 1e-9)
}

#[prop(
    "coverage attempts grow with the domain and stop at the cap",
    a = int_range(0u32, 2000),
    b = int_range(0u32, 2000),
    cap = int_range(1usize, 20_000)
)]
fn coverage_grows(a: u32, b: u32, cap: usize) -> bool {
    let (small, large) = (f64::from(a.min(b)), f64::from(a.max(b)));
    let (fewer, more) =
        (coverage_attempts(small, cap), coverage_attempts(large, cap));
    fewer <= more && more <= cap.max(1) && fewer >= 1
}

#[prop(
    "limits and baselines stay within their bounds",
    size = int_range(0u64, 1_000_000)
)]
fn limits_baselines(size: u64) -> bool {
    let cardinality = Cardinality::finite(size);
    let limit = attempt_limit(cardinality);
    let baseline = baseline_attempts(cardinality);
    (1..=UNBOUNDED_LIMIT).contains(&limit)
        && (MINIMUM_BASELINE..=UNBOUNDED_BASELINE).contains(&baseline)
        && baseline <= limit.max(MINIMUM_BASELINE)
}

#[prop(
    "shares divide the remaining time equally",
    millis = int_range(0u64, 100_000),
    properties = int_range(1usize, 50)
)]
fn shares_equal(millis: u64, properties: usize) -> bool {
    let remaining = Duration::from_millis(millis);
    let part = share(remaining, properties);
    let whole = part.as_secs_f64() * properties as f64;
    (whole - remaining.as_secs_f64()).abs() < 1e-6
}

#[prop(
    "declared properties get no deadline, others never pass the end",
    declared = bounded_vecs(1, 8, bools())
)]
fn declared_deadlines(declared: Vec<bool>) -> bool {
    let plans = plans(&declared);
    let mut budget = TimeBudget::new(Duration::from_secs(60), &plans, 1);
    plans.iter().all(|plan| {
        let allowance = budget.allowance(&plan.desc);
        let shrinks_to_the_end =
            allowance.shrink_deadline == Some(budget.end());
        let deadline_ok = if plan.declared {
            allowance.deadline.is_none()
        } else {
            allowance
                .deadline
                .is_some_and(|deadline| deadline <= budget.end())
        };
        allowance.max_attempts == plan.attempt_limit
            && shrinks_to_the_end
            && deadline_ok
    })
}

#[prop(
    "the first property's share is the budget divided among all",
    count = int_range(1usize, 20),
    seconds = int_range(1u64, 3600)
)]
fn first_share(count: usize, seconds: u64) -> bool {
    let plans = plans(&vec![false; count]);
    let total = Duration::from_secs(seconds);
    let before = std::time::Instant::now();
    let mut budget = TimeBudget::new(total, &plans, 1);
    let start = budget.end().checked_sub(total).expect("after the epoch");
    let deadline = budget.allowance("p0").deadline.expect("not declared");
    let passed = before.elapsed().as_secs_f64();
    let given = deadline.saturating_duration_since(start).as_secs_f64();
    let expected = total.as_secs_f64() / count as f64;
    // The allowance came `d` after construction, at most `passed`: its
    // share is d + (total - d) / count, between `expected` and
    // `expected + passed`, however long a busy machine took.
    let slack = 1e-6;
    expected - slack <= given && given <= expected + passed + slack
}

pub fn spec() -> Spec {
    conj![
        coverage_miss(),
        coverage_grows(),
        limits_baselines(),
        shares_equal(),
        declared_deadlines(),
        first_share(),
    ]
}
