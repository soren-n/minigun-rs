//! Properties of the attempt policy and the time budget.

use std::time::Duration;

use minigun::budget::{
    COVERAGE_MISS, MINIMUM_BASELINE, PropertyPlan, TimeBudget,
    UNBOUNDED_BASELINE, UNBOUNDED_LIMIT, attempt_limit, baseline_attempts,
    coverage_attempts, plan, share,
};
use minigun::generate::{bools, bounded_vecs, int_range};
use minigun::{Cardinality, Spec, conj, prop};

use crate::support::panic_message;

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

#[prop(
    "plan() honors declared attempts and infinite limits/zero shares match bounds",
    declared = int_range(1usize, 500),
    millis = int_range(0u64, 10_000)
)]
fn plan_and_infinite(declared: usize, millis: u64) -> bool {
    let p_decl =
        prop("decl", int_range(0u8, 9), |_: u8| true).attempts(declared);
    let p_auto = prop("auto", int_range(0u8, 9), |_: u8| true);
    let built = plan(&[&p_decl, &p_auto]);
    built.len() == 2
        && built[0].desc == "decl"
        && built[0].declared
        && built[0].attempt_limit == declared
        && built[1].desc == "auto"
        && !built[1].declared
        && built[1].attempt_limit == attempt_limit(Cardinality::finite(10))
        && attempt_limit(Cardinality::INFINITE) == UNBOUNDED_LIMIT
        && baseline_attempts(Cardinality::INFINITE) == UNBOUNDED_BASELINE
        && share(Duration::from_millis(millis), 0) == Duration::ZERO
}

#[prop(
    "multi-worker TimeBudget tracks total() and frees slots via finished()",
    workers = int_range(2usize, 8),
    count = int_range(2usize, 10)
)]
fn multi_worker_and_finished(workers: usize, count: usize) -> bool {
    let ps = plans(&vec![false; count]);
    let total = Duration::from_secs(30);
    let mut budget = TimeBudget::new(total, &ps, workers);
    let total_ok = budget.total() == total;
    for p in &ps {
        let a = budget.allowance(&p.desc);
        if a.deadline.is_none() || a.shrink_deadline != Some(budget.end()) {
            return false;
        }
        budget.finished(&p.desc);
    }
    total_ok
}

#[prop(
    "TimeBudget rejects invalid construction and misuse",
    count = int_range(1usize, 4),
    attempts = 50
)]
fn time_budget_panics(count: usize) -> bool {
    let ps = plans(&vec![false; count]);
    let zero_dur = panic_message(|| {
        let _ = TimeBudget::new(Duration::ZERO, &ps, 1);
    })
    .is_some();
    let max_dur = panic_message(|| {
        let _ = TimeBudget::new(Duration::MAX, &ps, 1);
    })
    .is_some();
    let zero_workers = panic_message(|| {
        let _ = TimeBudget::new(Duration::from_secs(5), &ps, 0);
    })
    .is_some();
    let dup = panic_message(|| {
        let dup_plans = vec![ps[0].clone(), ps[0].clone()];
        let _ = TimeBudget::new(Duration::from_secs(5), &dup_plans, 1);
    })
    .is_some();
    let double_start = panic_message(|| {
        let mut b = TimeBudget::new(Duration::from_secs(5), &ps, 1);
        let _ = b.allowance("p0");
        let _ = b.allowance("p0");
    })
    .is_some();
    let finish_early = panic_message(|| {
        let mut b = TimeBudget::new(Duration::from_secs(5), &ps, 1);
        b.finished("p0");
    })
    .is_some();
    zero_dur && max_dur && zero_workers && dup && double_start && finish_early
}

pub fn spec() -> Spec {
    conj![
        coverage_miss(),
        coverage_grows(),
        limits_baselines(),
        shares_equal(),
        declared_deadlines(),
        first_share(),
        plan_and_infinite(),
        multi_worker_and_finished(),
        time_budget_panics(),
    ]
}
