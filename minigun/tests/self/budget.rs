//! Properties of the attempt policy and the time budget.

use std::time::Duration;

use minigun::budget::{
    COVERAGE_MISS, MINIMUM_BASELINE, PropertyPlan, TimeBudget,
    UNBOUNDED_BASELINE, UNBOUNDED_LIMIT, attempt_limit, baseline_attempts,
    coverage_attempts, share,
};
use minigun::generate::{bools, bounded_vecs, int_range, tuples};
use minigun::{Cardinality, Spec, conj, prop};

/// Plans of properties `p0`, `p1`, ..., declared where `declared[i]`.
fn plans(declared: &[bool]) -> Vec<PropertyPlan> {
    declared
        .iter()
        .enumerate()
        .map(|(index, &declared)| PropertyPlan {
            desc: format!("p{index}"),
            cardinality: Cardinality::INFINITE,
            attempt_limit: 100,
            declared,
        })
        .collect()
}

pub fn spec() -> Spec {
    conj![
        prop(
            "coverage attempts leave a value undrawn with chance at most the miss",
            int_range(2u32, 700),
            |size| {
                let size = f64::from(size);
                let attempts = coverage_attempts(size, UNBOUNDED_LIMIT);
                let miss = |k: usize| size * (1.0 - 1.0 / size).powf(k as f64);
                // The least such count: one fewer misses too often.
                miss(attempts) <= COVERAGE_MISS * (1.0 + 1e-9)
                    && miss(attempts - 1) > COVERAGE_MISS * (1.0 - 1e-9)
            }
        ),
        prop(
            "coverage attempts grow with the domain and stop at the cap",
            tuples((
                int_range(0u32, 2000),
                int_range(0u32, 2000),
                int_range(1usize, 20_000)
            )),
            |(a, b, cap)| {
                let (small, large) = (f64::from(a.min(b)), f64::from(a.max(b)));
                let (fewer, more) = (
                    coverage_attempts(small, cap),
                    coverage_attempts(large, cap),
                );
                fewer <= more && more <= cap.max(1) && fewer >= 1
            }
        ),
        prop(
            "limits and baselines stay within their bounds",
            int_range(0u64, 1_000_000),
            |size| {
                let cardinality = Cardinality::finite(size);
                let limit = attempt_limit(cardinality);
                let baseline = baseline_attempts(cardinality);
                (1..=UNBOUNDED_LIMIT).contains(&limit)
                    && (MINIMUM_BASELINE..=UNBOUNDED_BASELINE)
                        .contains(&baseline)
                    && baseline <= limit.max(MINIMUM_BASELINE)
            }
        ),
        prop(
            "shares divide the remaining time equally",
            tuples((int_range(0u64, 100_000), int_range(1usize, 50))),
            |(millis, properties)| {
                let remaining = Duration::from_millis(millis);
                let part = share(remaining, properties);
                let whole = part.as_secs_f64() * properties as f64;
                (whole - remaining.as_secs_f64()).abs() < 1e-6
            }
        ),
        prop(
            "declared properties get no deadline, others never pass the end",
            bounded_vecs(1, 8, bools()),
            |declared| {
                let plans = plans(&declared);
                let mut budget =
                    TimeBudget::new(Duration::from_secs(60), &plans, 1);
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
        ),
        prop(
            "the first property's share is the budget divided among all",
            tuples((int_range(1usize, 20), int_range(1u64, 3600))),
            |(count, seconds)| {
                let plans = plans(&vec![false; count]);
                let total = Duration::from_secs(seconds);
                let mut budget = TimeBudget::new(total, &plans, 1);
                let start =
                    budget.end().checked_sub(total).expect("after the epoch");
                let deadline =
                    budget.allowance("p0").deadline.expect("not declared");
                let given =
                    deadline.saturating_duration_since(start).as_secs_f64();
                let expected = total.as_secs_f64() / count as f64;
                // Time passes between construction and the allowance;
                // allow a tenth of a second.
                (given - expected).abs() < 0.1
            }
        ),
    ]
}
