//! A custom generator and shrinker for a type of your own.

use std::rc::Rc;

use minigun::generate::Generator;
use minigun::shrink::{self, Trimmer};
use minigun::stream::Stream;
use minigun::{Cardinality, Dissection, Spec, prop};

/// A closed interval of integers, `lower <= upper`.
#[derive(Clone, Copy, Debug)]
pub struct Interval {
    lower: i64,
    upper: i64,
}

/// Shrink the width toward zero, most aggressive first.
fn narrow(interval: &Interval) -> Stream<Interval> {
    let Interval { lower, upper } = *interval;
    shrink::integer(0, upper - lower)
        .shrinks
        .map(move |width| Interval {
            lower,
            upper: lower + width.head,
        })
}

/// Move the interval toward zero, keeping its width.
fn recenter(interval: &Interval) -> Stream<Interval> {
    let Interval { lower, upper } = *interval;
    let width = upper - lower;
    shrink::integer(0, lower)
        .shrinks
        .map(move |lower| Interval {
            lower: lower.head,
            upper: lower.head + width,
        })
}

fn interval_shrinker(interval: Interval) -> Dissection<Interval> {
    let trimmers: [Trimmer<Interval>; 2] = [Rc::new(narrow), Rc::new(recenter)];
    shrink::unfold(interval, &trimmers)
}

fn intervals(bound: i64) -> Generator<Interval> {
    // 2 * bound + 1 endpoints; ordered pairs with lower <= upper.
    let endpoints = 2 * bound.unsigned_abs() + 1;
    let cardinality = Cardinality::finite(endpoints * (endpoints + 1) / 2);
    Generator::new(cardinality, move |rng| {
        let lower = rng.draw_int(-bound, bound);
        let upper = rng.draw_int(lower, bound);
        Some(interval_shrinker(Interval { lower, upper }))
    })
}

#[prop("Intervals are well formed", interval = intervals(1000))]
fn well_formed(interval: Interval) -> bool {
    interval.lower <= interval.upper
}

pub fn spec() -> Spec {
    well_formed()
}

fn main() {
    minigun::check(spec());
}
