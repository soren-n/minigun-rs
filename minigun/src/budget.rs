//! The time budget.
//!
//! A run has a fixed time budget and no calibration phase. Every property
//! receives an equal share of the time remaining when it starts, divided
//! among the properties not yet started, and runs until it has spent that
//! share or reached its attempt limit. Time a property leaves unspent
//! flows to the properties after it.
//!
//! Shares are equal per property, not per attempt. The cost of an
//! attempt varies by orders of magnitude between properties: with equal
//! shares a small finite domain is covered whenever its attempts fit in
//! one share, and properties that need more than a share divide what the
//! others leave. The time saved flows only forward.
//!
//! A property that declares its attempts always makes all of them: the
//! count is a statement of what the property needs, such as the sample
//! size of a statistical test. It still counts as one of the properties
//! sharing the time, so the others leave it one share of room, but it has
//! no deadline, and a run whose declared properties take longer than
//! their share overruns its budget. Every other property stops at its
//! share once it has reached [`MINIMUM_BASELINE`] evaluations.
//!
//! Shrinking a counterexample may use what is left of the whole budget,
//! not only the failing property's share. No shrunk candidate is
//! evaluated once the budget is spent, and properties started after the
//! budget runs out still make at least [`MINIMUM_BASELINE`] evaluations
//! each (bounded by their attempt limit) so late properties are never
//! starved.
//!
//! The policy and its constants are minigun-py's.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use crate::cardinality::Cardinality;
use crate::specify::{Allowance, Prop};

/// Attempts an unbounded domain is worth in one run.
pub const UNBOUNDED_LIMIT: usize = 10_000;

/// Baseline attempts for an unbounded domain when no time budget applies.
pub const UNBOUNDED_BASELINE: usize = 1000;

/// Baseline attempts for a domain of at most one value, and the minimum
/// non-discarded evaluations a budgeted search runs past its deadline.
pub const MINIMUM_BASELINE: usize = 10;

/// Chance, at most, that the coverage count of a finite domain leaves
/// some value undrawn.
pub const COVERAGE_MISS: f64 = 1e-3;

/// Uniform draws needed to see every value of a finite domain of `size`
/// values, at most `cap`.
///
/// The least `k` with `size * (1 - 1 / size)^k <= COVERAGE_MISS`: by the
/// union bound, `k` uniform draws then leave some value undrawn with
/// chance at most [`COVERAGE_MISS`]. That is about
/// `size * ln(size / COVERAGE_MISS)`. One for a domain of at most one
/// value.
#[must_use]
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]
pub fn coverage_attempts(size: f64, cap: usize) -> usize {
    if size <= 1.0 {
        return 1;
    }
    let attempts = (size / COVERAGE_MISS).ln() / -(-1.0 / size).ln_1p();
    if attempts >= cap as f64 {
        return cap;
    }
    // Below the cap, so the cast is exact.
    attempts.ceil() as usize
}

/// The cap on useful attempts for a domain.
///
/// A finite domain is worth enough attempts to draw each of its values
/// with high probability ([`coverage_attempts`]), so a property over a
/// small domain sees all of it. No domain, finite or not, is worth more
/// than [`UNBOUNDED_LIMIT`], which domains of more than about 740 values
/// reach.
#[must_use]
pub fn attempt_limit(cardinality: Cardinality) -> usize {
    if !cardinality.is_finite() {
        return UNBOUNDED_LIMIT;
    }
    coverage_attempts(cardinality.size(), UNBOUNDED_LIMIT)
}

/// Attempts for a domain when no time budget applies.
///
/// The coverage count of a finite domain, as for [`attempt_limit`], but
/// at least [`MINIMUM_BASELINE`] and at most [`UNBOUNDED_BASELINE`],
/// which is what unbounded domains get and domains of more than about 90
/// values reach.
#[must_use]
pub fn baseline_attempts(cardinality: Cardinality) -> usize {
    if !cardinality.is_finite() {
        return UNBOUNDED_BASELINE;
    }
    MINIMUM_BASELINE
        .max(coverage_attempts(cardinality.size(), UNBOUNDED_BASELINE))
}

/// The time share of a property about to start: an equal part of the
/// `remaining` time among `properties` not yet started, this one
/// included. Zero when no time or no property remains.
///
/// One of the runner's internals, public for tools built on minigun:
/// it may change in any 0.x release.
#[must_use]
#[allow(clippy::cast_precision_loss)]
pub fn share(remaining: Duration, properties: usize) -> Duration {
    if remaining.is_zero() || properties == 0 {
        return Duration::ZERO;
    }
    remaining.div_f64(properties as f64)
}

/// What is known about a property before the run.
///
/// Fields may be added in any 0.x release: outside minigun, build one
/// with [`PropertyPlan::new`].
///
/// One of the runner's internals, public for tools built on minigun:
/// it may change in any 0.x release.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct PropertyPlan {
    /// The property's description.
    pub desc: String,
    /// The cardinality of its argument domain.
    pub cardinality: Cardinality,
    /// Its attempt limit.
    pub attempt_limit: usize,
    /// Whether the property declares its attempts, making the limit a
    /// number of attempts it always makes.
    pub declared: bool,
}

impl PropertyPlan {
    /// The plan of the property `desc`, of a domain of `cardinality`,
    /// making at most `attempt_limit` attempts, or exactly that many when
    /// `declared`.
    #[must_use]
    pub fn new(
        desc: impl Into<String>,
        cardinality: Cardinality,
        attempt_limit: usize,
        declared: bool,
    ) -> PropertyPlan {
        PropertyPlan {
            desc: desc.into(),
            cardinality,
            attempt_limit,
            declared,
        }
    }
}

/// The plan for a list of properties: each one's attempt limit is the
/// number of attempts it declares, or else the limit of its domain.
///
/// One of the runner's internals, public for tools built on minigun:
/// it may change in any 0.x release.
#[must_use]
pub fn plan(props: &[&Prop]) -> Vec<PropertyPlan> {
    props
        .iter()
        .map(|prop| PropertyPlan {
            desc: prop.desc().to_string(),
            cardinality: prop.cardinality(),
            attempt_limit: prop
                .declared_attempts()
                .unwrap_or_else(|| attempt_limit(prop.cardinality())),
            declared: prop.declared_attempts().is_some(),
        })
        .collect()
}

/// Hands out allowances from a fixed budget as properties start.
///
/// With several workers the budget is worker time: each worker has the
/// time until the end of the run, less what the properties running on the
/// others still hold. A property reports that it ended with
/// [`finished`](TimeBudget::finished), which returns what it held to the
/// others.
///
/// One of the runner's internals, public for tools built on minigun:
/// it may change in any 0.x release.
#[derive(Debug)]
pub struct TimeBudget {
    total: Duration,
    workers: usize,
    end: Instant,
    limits: BTreeMap<String, usize>,
    declared: BTreeSet<String>,
    pending: BTreeSet<String>,
    /// Deadlines of the properties that started and have not finished.
    running: BTreeMap<String, Instant>,
}

impl TimeBudget {
    /// A budget of `total` for the properties of `plans`, in any order,
    /// with `workers` properties running at once. The run ends `total`
    /// after construction.
    ///
    /// # Panics
    ///
    /// When `total` is zero or too long to add to the current instant,
    /// `workers` is zero, or two plans share a description.
    #[must_use]
    pub fn new(
        total: Duration,
        plans: &[PropertyPlan],
        workers: usize,
    ) -> TimeBudget {
        assert!(
            !total.is_zero(),
            "the time budget must be positive, got total = 0"
        );
        assert!(workers >= 1, "a budget needs a worker, got workers = 0");
        let mut limits = BTreeMap::new();
        for plan in plans {
            let duplicate = limits
                .insert(plan.desc.clone(), plan.attempt_limit)
                .is_some();
            assert!(
                !duplicate,
                "property plans must have unique descriptions, got \"{}\" twice",
                plan.desc
            );
        }
        let end = Instant::now().checked_add(total).unwrap_or_else(|| {
            panic!("the time budget is too long, got total = {total:?}")
        });
        TimeBudget {
            total,
            workers,
            end,
            pending: limits.keys().cloned().collect(),
            declared: plans
                .iter()
                .filter(|plan| plan.declared)
                .map(|plan| plan.desc.clone())
                .collect(),
            limits,
            running: BTreeMap::new(),
        }
    }

    /// The budget's total.
    #[must_use]
    pub fn total(&self) -> Duration {
        self.total
    }

    /// The instant the run ends.
    #[must_use]
    pub fn end(&self) -> Instant {
        self.end
    }

    /// The allowance of the property described by `desc`, starting now.
    ///
    /// A property that declares its attempts gets them all, with no
    /// deadline; any other gets a deadline at the end of its share of the
    /// worker time, never past the end of the run. Either may shrink a
    /// counterexample until the budget ends.
    ///
    /// # Panics
    ///
    /// When the property is not in the plan or has already started.
    pub fn allowance(&mut self, desc: &str) -> Allowance {
        assert!(
            self.pending.remove(desc),
            "property \"{desc}\" is not pending in the budget"
        );
        let now = Instant::now();
        let limit = self.limits[desc];
        if self.declared.contains(desc) {
            return Allowance {
                max_attempts: limit,
                deadline: None,
                shrink_deadline: Some(self.end),
            };
        }
        if self.workers == 1 {
            // One worker runs one property at a time: whatever started
            // before this one has ended.
            self.running.clear();
        }
        let remaining = self.end.saturating_duration_since(now);
        let held: Duration = self
            .running
            .values()
            .map(|deadline| deadline.saturating_duration_since(now))
            .sum();
        let workers = u32::try_from(self.workers).unwrap_or(u32::MAX);
        let available = remaining
            .checked_mul(workers)
            .unwrap_or(Duration::MAX)
            .saturating_sub(held);
        let seconds = remaining.min(share(available, 1 + self.pending.len()));
        let deadline = now + seconds;
        self.running.insert(desc.to_string(), deadline);
        Allowance {
            max_attempts: limit,
            deadline: Some(deadline),
            shrink_deadline: Some(self.end),
        }
    }

    /// A property that started has ended; the time it held is free.
    /// Needed with several workers; with one, the next start implies it.
    ///
    /// # Panics
    ///
    /// When the property has not started.
    pub fn finished(&mut self, desc: &str) {
        assert!(
            self.limits.contains_key(desc) && !self.pending.contains(desc),
            "property \"{desc}\" has not started"
        );
        self.running.remove(desc);
    }
}

#[cfg(test)]
mod tests {
    use super::{
        PropertyPlan, TimeBudget, attempt_limit, baseline_attempts,
        coverage_attempts, plan, share,
    };
    use crate::cardinality::Cardinality;
    use crate::generate::{bools, int_range};
    use crate::specify::prop;
    use std::time::Duration;

    /// Values computed by minigun-py.
    #[test]
    fn the_attempt_policy_agrees_with_minigun_py() {
        let cases = [
            (0.0, 1, 1, 10),
            (1.0, 1, 1, 10),
            (2.0, 11, 11, 11),
            (3.0, 20, 20, 20),
            (10.0, 88, 88, 88),
            (20.0, 194, 194, 194),
            (90.0, 1021, 1021, 1000),
            (91.0, 1034, 1034, 1000),
            (100.0, 1146, 1146, 1000),
            (256.0, 3182, 3182, 1000),
            (740.0, 9994, 9994, 1000),
            (741.0, 10_000, 10_000, 1000),
            (1e6, 10_000, 10_000, 1000),
        ];
        for (size, coverage, limit, baseline) in cases {
            let cardinality = Cardinality::new(size);
            assert_eq!(coverage_attempts(size, 10_000), coverage, "{size}");
            assert_eq!(attempt_limit(cardinality), limit, "{size}");
            assert_eq!(baseline_attempts(cardinality), baseline, "{size}");
        }
        assert_eq!(attempt_limit(Cardinality::INFINITE), 10_000);
        assert_eq!(baseline_attempts(Cardinality::INFINITE), 1000);
    }

    #[test]
    fn shares_are_equal_parts_of_the_remaining_time() {
        assert_eq!(share(Duration::from_secs(9), 3), Duration::from_secs(3));
        assert_eq!(share(Duration::ZERO, 3), Duration::ZERO);
        assert_eq!(share(Duration::from_secs(9), 0), Duration::ZERO);
    }

    fn plans() -> Vec<PropertyPlan> {
        let a = prop("a", int_range(0, 9), |_| true);
        let b = prop("b", bools(), |_| true).attempts(5);
        let c = prop("c", int_range(0, 1_000_000), |_| true);
        plan(&[&a, &b, &c])
    }

    #[test]
    fn plans_take_declared_attempts_or_the_domain_limit() {
        let plans = plans();
        let limits: Vec<(usize, bool)> = plans
            .iter()
            .map(|p| (p.attempt_limit, p.declared))
            .collect();
        assert_eq!(limits, [(88, false), (5, true), (10_000, false)]);
    }

    #[test]
    fn allowances_divide_the_remaining_time_equally() {
        let mut budget = TimeBudget::new(Duration::from_secs(30), &plans(), 1);
        let end = budget.end();
        let first = budget.allowance("a");
        assert_eq!(first.max_attempts, 88);
        assert_eq!(first.shrink_deadline, Some(end));
        // A third of the time left: three properties share it. From the
        // start of the budget that is 10 s plus two thirds of the time
        // that passed before the allowance.
        let start = end.checked_sub(Duration::from_secs(30)).unwrap();
        let given = first.deadline.unwrap().saturating_duration_since(start);
        assert!(given >= Duration::from_secs(10), "{given:?}");
        assert!(given < Duration::from_secs(11), "{given:?}");
        let declared = budget.allowance("b");
        assert_eq!((declared.max_attempts, declared.deadline), (5, None));
        let last = budget.allowance("c");
        assert!(last.deadline.unwrap() <= end);
    }

    #[test]
    fn several_workers_share_worker_time() {
        let mut budget = TimeBudget::new(Duration::from_secs(30), &plans(), 2);
        let start = budget.end().checked_sub(Duration::from_secs(30)).unwrap();
        let a = budget.allowance("a").deadline.unwrap();
        // Two workers hold 60 worker-seconds among three properties.
        assert_eq!(budget.total(), Duration::from_secs(30));
        assert!(a.saturating_duration_since(start) > Duration::from_secs(19));
        let c = budget.allowance("c").deadline.unwrap();
        assert!(c <= budget.end());
        budget.finished("a");
        budget.finished("c");
    }

    #[test]
    fn single_worker_clears_previous_running_deadline_while_multi_worker_tracks_it()
     {
        let plans = vec![
            PropertyPlan::new("a", Cardinality::INFINITE, 1000, false),
            PropertyPlan::new("b", Cardinality::INFINITE, 1000, false),
        ];
        // One worker: starting "b" without calling finished("a") clears "a",
        // so "b" receives the full remaining ~30s instead of ~15s.
        let mut single = TimeBudget::new(Duration::from_secs(30), &plans, 1);
        let start = std::time::Instant::now();
        let _ = single.allowance("a");
        let b_single = single.allowance("b").deadline.unwrap();
        assert!(
            b_single.saturating_duration_since(start) > Duration::from_secs(25)
        );

        // Two workers: starting "b" without finished("a") keeps "a" running,
        // so "b" receives <= 30s (remaining 60 worker-secs minus "a"'s ~30s).
        let mut multi = TimeBudget::new(Duration::from_secs(30), &plans, 2);
        let mstart = std::time::Instant::now();
        let a_multi = multi.allowance("a").deadline.unwrap();
        let b_multi = multi.allowance("b").deadline.unwrap();
        assert!(
            a_multi.saturating_duration_since(mstart) > Duration::from_secs(25)
        );
        assert!(b_multi <= multi.end());
    }

    #[test]
    #[should_panic(expected = "property \"a\" is not pending in the budget")]
    fn a_property_starts_once() {
        let mut budget = TimeBudget::new(Duration::from_secs(1), &plans(), 1);
        let _ = budget.allowance("a");
        let _ = budget.allowance("a");
    }

    #[test]
    #[should_panic(expected = "property \"c\" has not started")]
    fn finishing_requires_a_start() {
        let mut budget = TimeBudget::new(Duration::from_secs(1), &plans(), 1);
        budget.finished("c");
    }

    #[test]
    #[should_panic(expected = "the time budget must be positive")]
    fn a_zero_budget_is_rejected() {
        let _ = TimeBudget::new(Duration::ZERO, &plans(), 1);
    }

    #[test]
    #[should_panic(expected = "the time budget is too long")]
    fn an_endless_budget_is_rejected() {
        let _ = TimeBudget::new(Duration::MAX, &plans(), 1);
    }

    #[test]
    #[should_panic(expected = "a budget needs a worker")]
    fn zero_workers_are_rejected() {
        let _ = TimeBudget::new(Duration::from_secs(1), &plans(), 0);
    }

    #[test]
    #[should_panic(
        expected = "property plans must have unique descriptions, got \"a\" twice"
    )]
    fn duplicate_plans_are_rejected() {
        let mut plans = plans();
        plans.push(plans[0].clone());
        let _ = TimeBudget::new(Duration::from_secs(1), &plans, 1);
    }
}
