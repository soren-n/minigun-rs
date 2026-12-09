//! Properties of `feature = "chrono"`: `chrono::dates`, `chrono::datetimes`,
//! `chrono::utc_datetimes`, leap-second handling, and `Generate` defaults.

use chrono::{DateTime, Datelike as _, NaiveDate, NaiveDateTime, Utc};
use minigun::generate::{Generate, Generator, chrono as chrono_gen, int_range};
use minigun::{Cardinality, Rng, Spec, conj};

use crate::support::{every_node, first_failing, panic_message, seeds};

const EPOCH_CE_DAYS: i32 = 719_163;

fn epoch_date() -> NaiveDate {
    NaiveDate::from_ymd_opt(1970, 1, 1).expect("epoch")
}

fn epoch_dt() -> NaiveDateTime {
    epoch_date().and_hms_opt(0, 0, 0).expect("epoch dt")
}

fn epoch_utc() -> DateTime<Utc> {
    DateTime::UNIX_EPOCH
}

fn date_gen() -> Generator<NaiveDate> {
    int_range(-365_000i32, 365_000).map(|days| {
        NaiveDate::from_num_days_from_ce_opt(days + EPOCH_CE_DAYS)
            .expect("valid chrono date")
    })
}

fn utc_gen() -> Generator<DateTime<Utc>> {
    int_range(-10_000_000_000_000_000i128, 10_000_000_000_000_000).map(|ns| {
        let secs = i64::try_from(ns.div_euclid(1_000_000_000)).expect("i64");
        let sub = u32::try_from(ns.rem_euclid(1_000_000_000)).expect("u32");
        DateTime::from_timestamp(secs, sub).expect("valid utc")
    })
}

#[minigun::prop(
    "chrono::dates stays in bounds, has exact cardinality, shrinks toward epoch",
    seed = seeds(),
    a = date_gen(),
    b = date_gen(),
    attempts = 150
)]
fn dates_laws(seed: u64, a: NaiveDate, b: NaiveDate) -> bool {
    let (start, end) = if a <= b { (a, b) } else { (b, a) };
    let g = chrono_gen::dates(start, end);
    let Some(drawn) = g.sample(&mut Rng::seed(seed)) else {
        return false;
    };
    let in_bounds = every_node(&drawn, 2, &|d| (start..=end).contains(d));
    let target = epoch_date().clamp(start, end);
    let (min, _) = first_failing(drawn, |_| true);
    let span = u64::try_from(end.num_days_from_ce() - start.num_days_from_ce())
        .expect("non-negative")
        + 1;
    in_bounds && min == target && g.cardinality() == Cardinality::finite(span)
}

#[minigun::prop(
    "chrono::datetimes and utc_datetimes stay in bounds and shrink toward epoch",
    seed = seeds(),
    a = utc_gen(),
    b = utc_gen(),
    attempts = 150
)]
fn datetimes_laws(seed: u64, a: DateTime<Utc>, b: DateTime<Utc>) -> bool {
    let (start, end) = if a <= b { (a, b) } else { (b, a) };
    let g_utc = chrono_gen::utc_datetimes(start, end);
    let Some(d_utc) = g_utc.sample(&mut Rng::seed(seed)) else {
        return false;
    };
    let utc_ok = every_node(&d_utc, 2, &|t| (start..=end).contains(t))
        && first_failing(d_utc, |_| true).0 == epoch_utc().clamp(start, end);

    let (ns, ne) = (start.naive_utc(), end.naive_utc());
    let g_naive = chrono_gen::datetimes(ns, ne);
    let Some(d_naive) = g_naive.sample(&mut Rng::seed(seed)) else {
        return false;
    };
    let naive_ok = every_node(&d_naive, 2, &|t| (ns..=ne).contains(t))
        && first_failing(d_naive, |_| true).0 == epoch_dt().clamp(ns, ne);

    utc_ok && naive_ok
}

#[minigun::prop(
    "chrono generators handle full MIN..=MAX ranges without overflow",
    seed = seeds(),
    attempts = 60
)]
fn extremes_without_overflow(seed: u64) -> bool {
    let mut rng = Rng::seed(seed);
    let d = chrono_gen::dates(NaiveDate::MIN, NaiveDate::MAX).sample(&mut rng);
    let dt = chrono_gen::datetimes(NaiveDateTime::MIN, NaiveDateTime::MAX)
        .sample(&mut rng);
    let utc = chrono_gen::utc_datetimes(
        DateTime::<Utc>::MIN_UTC,
        DateTime::<Utc>::MAX_UTC,
    )
    .sample(&mut rng);
    d.is_some_and(|n| (NaiveDate::MIN..=NaiveDate::MAX).contains(&n.head))
        && dt.is_some_and(|n| {
            (NaiveDateTime::MIN..=NaiveDateTime::MAX).contains(&n.head)
        })
        && utc.is_some_and(|n| {
            (DateTime::<Utc>::MIN_UTC..=DateTime::<Utc>::MAX_UTC)
                .contains(&n.head)
        })
}

#[minigun::prop(
    "chrono leap-second clamping stays in bounds and leap-only ranges panic",
    seed = seeds(),
    lo_ns = int_range(1_000_000_000u32, 1_500_000_000),
    hi_ns = int_range(1_500_000_000u32, 1_999_999_999),
    attempts = 80
)]
fn leap_second_laws(seed: u64, lo_ns: u32, hi_ns: u32) -> bool {
    let day = NaiveDate::from_ymd_opt(2016, 12, 31).expect("date");
    let leap_lo = day.and_hms_nano_opt(23, 59, 59, lo_ns).expect("leap lo");
    let leap_hi = day.and_hms_nano_opt(23, 59, 59, hi_ns).expect("leap hi");
    let after = NaiveDate::from_ymd_opt(2017, 1, 1)
        .expect("next day")
        .and_hms_opt(0, 0, 1)
        .expect("after");

    // Leap-second-only range has no non-leap timestamps -> panics.
    let leap_only_naive = panic_message(|| {
        let _ = chrono_gen::datetimes(leap_lo, leap_hi);
    });
    let leap_only_utc = panic_message(|| {
        let _ = chrono_gen::utc_datetimes(leap_lo.and_utc(), leap_hi.and_utc());
    });

    // Range starting in a leap second and extending past it advances cleanly.
    let g = chrono_gen::datetimes(leap_lo, after);
    let drawn = g.sample(&mut Rng::seed(seed));
    let in_bounds = drawn
        .is_some_and(|d| every_node(&d, 2, &|t| (leap_lo..=after).contains(t)));

    leap_only_naive.is_some_and(|m| m.contains("non-leap-second"))
        && leap_only_utc.is_some_and(|m| m.contains("non-leap-second"))
        && in_bounds
}

#[minigun::prop(
    "chrono Generate defaults draw inside 1970..=2099",
    seed = seeds(),
    attempts = 100
)]
fn generate_defaults(seed: u64) -> bool {
    let mut rng = Rng::seed(seed);
    let date_lo = NaiveDate::from_ymd_opt(1970, 1, 1).expect("date_lo");
    let date_hi = NaiveDate::from_ymd_opt(2099, 12, 31).expect("date_hi");
    let dt_lo = date_lo.and_hms_opt(0, 0, 0).expect("dt_lo");
    let dt_hi = date_hi
        .and_hms_nano_opt(23, 59, 59, 999_999_999)
        .expect("dt_hi");

    let d = NaiveDate::generator().sample(&mut rng).expect("date");
    let dt = NaiveDateTime::generator().sample(&mut rng).expect("dt");
    let utc = DateTime::<Utc>::generator().sample(&mut rng).expect("utc");
    (date_lo..=date_hi).contains(&d.head)
        && (dt_lo..=dt_hi).contains(&dt.head)
        && (dt_lo.and_utc()..=dt_hi.and_utc()).contains(&utc.head)
}

#[minigun::prop(
    "chrono generators panic when start > end",
    a = date_gen(),
    b = date_gen(),
    attempts = 60
)]
fn rejects_reversed_bounds(a: NaiveDate, b: NaiveDate) -> bool {
    if a == b {
        return true;
    }
    let (lo, hi) = if a < b { (a, b) } else { (b, a) };
    let dt_lo = lo.and_hms_opt(0, 0, 0).expect("dt");
    let dt_hi = hi.and_hms_opt(0, 0, 0).expect("dt");
    panic_message(|| {
        let _ = chrono_gen::dates(hi, lo);
    })
    .is_some()
        && panic_message(|| {
            let _ = chrono_gen::datetimes(dt_hi, dt_lo);
        })
        .is_some()
        && panic_message(|| {
            let _ = chrono_gen::utc_datetimes(dt_hi.and_utc(), dt_lo.and_utc());
        })
        .is_some()
}

pub fn spec() -> Spec {
    conj![
        dates_laws(),
        datetimes_laws(),
        extremes_without_overflow(),
        leap_second_laws(),
        generate_defaults(),
        rejects_reversed_bounds(),
    ]
}
