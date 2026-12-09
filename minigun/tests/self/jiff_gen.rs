//! Properties of `feature = "jiff"`: `jiff::dates`, `jiff::datetimes`,
//! `jiff::timestamps`, and `Generate` defaults.

use jiff::civil::{Date, DateTime};
use jiff::{SignedDuration, Timestamp};
use minigun::generate::{Generate, Generator, int_range, jiff as jiff_gen};
use minigun::{Cardinality, Rng, Spec, conj};

use crate::support::{every_node, first_failing, panic_message, seeds};

const EPOCH_DATE: Date = Date::constant(1970, 1, 1);
const EPOCH_DT: DateTime = DateTime::constant(1970, 1, 1, 0, 0, 0, 0);

fn date_gen() -> Generator<Date> {
    int_range(-365_000i64, 365_000).map(|days| {
        EPOCH_DATE
            .checked_add(SignedDuration::from_secs(days * 86_400))
            .expect("valid jiff date")
    })
}

fn dt_gen() -> Generator<DateTime> {
    int_range(-10_000_000_000_000_000i128, 10_000_000_000_000_000).map(|ns| {
        let secs = i64::try_from(ns.div_euclid(1_000_000_000)).expect("i64");
        let sub = i32::try_from(ns.rem_euclid(1_000_000_000)).expect("i32");
        EPOCH_DT
            .checked_add(SignedDuration::new(secs, sub))
            .expect("valid jiff datetime")
    })
}

fn ts_gen() -> Generator<Timestamp> {
    int_range(-10_000_000_000_000_000i128, 10_000_000_000_000_000)
        .map(|ns| Timestamp::from_nanosecond(ns).expect("valid jiff timestamp"))
}

#[minigun::prop(
    "jiff::dates stays in bounds, has exact cardinality, and shrinks toward epoch",
    seed = seeds(),
    a = date_gen(),
    b = date_gen(),
    attempts = 150
)]
fn dates_laws(seed: u64, a: Date, b: Date) -> bool {
    let (start, end) = if a <= b { (a, b) } else { (b, a) };
    let g = jiff_gen::dates(start, end);
    let Some(drawn) = g.sample(&mut Rng::seed(seed)) else {
        return false;
    };
    let in_bounds = every_node(&drawn, 2, &|d| (start..=end).contains(d));
    let target = EPOCH_DATE.clamp(start, end);
    let (min, _) = first_failing(drawn, |_| true);
    let expected_days =
        (end.duration_since(start).as_secs() / 86_400).unsigned_abs() + 1;
    in_bounds
        && min == target
        && g.cardinality() == Cardinality::finite(expected_days)
}

#[minigun::prop(
    "jiff::datetimes stays in bounds and shrinks toward epoch",
    seed = seeds(),
    a = dt_gen(),
    b = dt_gen(),
    attempts = 150
)]
fn datetimes_laws(seed: u64, a: DateTime, b: DateTime) -> bool {
    let (start, end) = if a <= b { (a, b) } else { (b, a) };
    let g = jiff_gen::datetimes(start, end);
    let Some(drawn) = g.sample(&mut Rng::seed(seed)) else {
        return false;
    };
    let in_bounds = every_node(&drawn, 2, &|d| (start..=end).contains(d));
    let target = EPOCH_DT.clamp(start, end);
    let (min, _) = first_failing(drawn, |_| true);
    in_bounds && min == target
}

#[minigun::prop(
    "jiff::timestamps stays in bounds and shrinks toward UNIX_EPOCH",
    seed = seeds(),
    a = ts_gen(),
    b = ts_gen(),
    attempts = 150
)]
fn timestamps_laws(seed: u64, a: Timestamp, b: Timestamp) -> bool {
    let (start, end) = if a <= b { (a, b) } else { (b, a) };
    let g = jiff_gen::timestamps(start, end);
    let Some(drawn) = g.sample(&mut Rng::seed(seed)) else {
        return false;
    };
    let in_bounds = every_node(&drawn, 2, &|t| (start..=end).contains(t));
    let target = Timestamp::UNIX_EPOCH.clamp(start, end);
    let (min, _) = first_failing(drawn, |_| true);
    in_bounds && min == target
}

#[minigun::prop(
    "jiff generators handle full MIN..=MAX ranges without overflow",
    seed = seeds(),
    attempts = 60
)]
fn extremes_without_overflow(seed: u64) -> bool {
    let mut rng = Rng::seed(seed);
    let d = jiff_gen::dates(Date::MIN, Date::MAX).sample(&mut rng);
    let dt = jiff_gen::datetimes(DateTime::MIN, DateTime::MAX).sample(&mut rng);
    let ts =
        jiff_gen::timestamps(Timestamp::MIN, Timestamp::MAX).sample(&mut rng);
    d.is_some_and(|n| (Date::MIN..=Date::MAX).contains(&n.head))
        && dt.is_some_and(|n| (DateTime::MIN..=DateTime::MAX).contains(&n.head))
        && ts.is_some_and(|n| {
            (Timestamp::MIN..=Timestamp::MAX).contains(&n.head)
        })
}

#[minigun::prop(
    "jiff Generate defaults draw inside 1970..=2099",
    seed = seeds(),
    attempts = 100
)]
fn generate_defaults(seed: u64) -> bool {
    let mut rng = Rng::seed(seed);
    let date_lo = Date::constant(1970, 1, 1);
    let date_hi = Date::constant(2099, 12, 31);
    let dt_lo = DateTime::constant(1970, 1, 1, 0, 0, 0, 0);
    let dt_hi = DateTime::constant(2099, 12, 31, 23, 59, 59, 999_999_999);
    let ts_lo = Timestamp::UNIX_EPOCH;
    let ts_hi =
        Timestamp::from_nanosecond(dt_hi.duration_since(EPOCH_DT).as_nanos())
            .expect("2099 fits");

    let d = Date::generator().sample(&mut rng).expect("date");
    let dt = DateTime::generator().sample(&mut rng).expect("datetime");
    let ts = Timestamp::generator().sample(&mut rng).expect("timestamp");
    (date_lo..=date_hi).contains(&d.head)
        && (dt_lo..=dt_hi).contains(&dt.head)
        && (ts_lo..=ts_hi).contains(&ts.head)
}

#[minigun::prop(
    "jiff generators panic when start > end",
    a = date_gen(),
    b = date_gen(),
    attempts = 60
)]
fn rejects_reversed_bounds(a: Date, b: Date) -> bool {
    if a == b {
        return true;
    }
    let (lo, hi) = if a < b { (a, b) } else { (b, a) };
    let dt_lo = lo.at(0, 0, 0, 0);
    let dt_hi = hi.at(0, 0, 0, 0);
    let ts_lo =
        Timestamp::from_nanosecond(dt_lo.duration_since(EPOCH_DT).as_nanos())
            .expect("ts");
    let ts_hi =
        Timestamp::from_nanosecond(dt_hi.duration_since(EPOCH_DT).as_nanos())
            .expect("ts");

    panic_message(|| {
        let _ = jiff_gen::dates(hi, lo);
    })
    .is_some()
        && panic_message(|| {
            let _ = jiff_gen::datetimes(dt_hi, dt_lo);
        })
        .is_some()
        && panic_message(|| {
            let _ = jiff_gen::timestamps(ts_hi, ts_lo);
        })
        .is_some()
}

pub fn spec() -> Spec {
    conj![
        dates_laws(),
        datetimes_laws(),
        timestamps_laws(),
        extremes_without_overflow(),
        generate_defaults(),
        rejects_reversed_bounds(),
    ]
}
