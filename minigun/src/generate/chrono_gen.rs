//! Generators for [`::chrono`] dates, naive date-times, and UTC date-times
//! (`feature = "chrono"`).

use ::chrono::{DateTime, Datelike as _, NaiveDate, NaiveDateTime, Utc};

use crate::generate::{Generate, Generator, int_range};

const NANOS_PER_SEC: i128 = 1_000_000_000;
/// `NaiveDate::from_ymd_opt(1970, 1, 1).unwrap().num_days_from_ce()`.
const EPOCH_CE_DAYS: i32 = 719_163;

fn default_start_date() -> NaiveDate {
    NaiveDate::from_ymd_opt(1970, 1, 1).expect("valid date")
}

fn default_end_date() -> NaiveDate {
    NaiveDate::from_ymd_opt(2099, 12, 31).expect("valid date")
}

fn default_start_datetime() -> NaiveDateTime {
    default_start_date()
        .and_hms_opt(0, 0, 0)
        .expect("valid datetime")
}

fn default_end_datetime() -> NaiveDateTime {
    default_end_date()
        .and_hms_nano_opt(23, 59, 59, 999_999_999)
        .expect("valid datetime")
}

/// Convert `dt` to nanoseconds since Unix epoch as an inclusive lower bound.
/// If `dt` lies inside a chrono leap second (`subsec_nanos >= 1_000_000_000`),
/// advance to the first nanosecond of the following second so generated
/// non-leap timestamps never fall before `dt`.
fn utc_to_start_nanos(dt: DateTime<Utc>) -> i128 {
    let secs = i128::from(dt.timestamp());
    let subsec = dt.timestamp_subsec_nanos();
    if subsec >= 1_000_000_000 {
        (secs + 1) * NANOS_PER_SEC
    } else {
        secs * NANOS_PER_SEC + i128::from(subsec)
    }
}

/// Convert `dt` to nanoseconds since Unix epoch as an inclusive upper bound.
/// If `dt` lies inside a chrono leap second (`subsec_nanos >= 1_000_000_000`),
/// clamp to `999_999_999` of the same second so generated non-leap timestamps
/// never exceed `dt` (which also makes `NaiveDateTime::MAX` / `DateTime::MAX_UTC`
/// usable as an upper bound).
fn utc_to_end_nanos(dt: DateTime<Utc>) -> i128 {
    let secs = i128::from(dt.timestamp());
    let subsec = dt.timestamp_subsec_nanos().min(999_999_999);
    secs * NANOS_PER_SEC + i128::from(subsec)
}

fn utc_from_nanos(nanos: i128) -> DateTime<Utc> {
    let secs = i64::try_from(nanos.div_euclid(NANOS_PER_SEC))
        .expect("datetime seconds stay within i64");
    let subsec = u32::try_from(nanos.rem_euclid(NANOS_PER_SEC))
        .expect("subsecond nanoseconds stay within 0..1e9");
    DateTime::from_timestamp(secs, subsec)
        .expect("datetime offset stays within chrono::DateTime<Utc> bounds")
}

/// Uniform [`NaiveDate`] values in the closed range `start..=end`, shrinking
/// toward `1970-01-01` (clamped into `start..=end`).
///
/// # Panics
///
/// Panics if `start > end`.
#[must_use]
pub fn dates(start: NaiveDate, end: NaiveDate) -> Generator<NaiveDate> {
    assert!(
        start <= end,
        "chrono::dates requires start ({start}) <= end ({end})"
    );
    int_range(
        start.num_days_from_ce() - EPOCH_CE_DAYS,
        end.num_days_from_ce() - EPOCH_CE_DAYS,
    )
    .map(|days| {
        NaiveDate::from_num_days_from_ce_opt(days + EPOCH_CE_DAYS)
            .expect("date offset stays within chrono::NaiveDate bounds")
    })
}

/// Uniform [`NaiveDateTime`] values in `start..=end` at nanosecond
/// resolution, shrinking toward `1970-01-01T00:00:00` (clamped into
/// `start..=end`).
///
/// # Panics
///
/// Panics if `start > end`, or if `start..=end` contains only leap-second
/// timestamps.
#[must_use]
pub fn datetimes(
    start: NaiveDateTime,
    end: NaiveDateTime,
) -> Generator<NaiveDateTime> {
    assert!(
        start <= end,
        "chrono::datetimes requires start ({start}) <= end ({end})"
    );
    let lo = utc_to_start_nanos(start.and_utc());
    let hi = utc_to_end_nanos(end.and_utc());
    assert!(
        lo <= hi,
        "chrono::datetimes range {start}..={end} contains no non-leap-second timestamps"
    );
    int_range(lo, hi).map(|ns| utc_from_nanos(ns).naive_utc())
}

/// Uniform [`DateTime<Utc>`] values in `start..=end` at nanosecond
/// resolution, shrinking toward the Unix epoch (clamped into `start..=end`).
///
/// # Panics
///
/// Panics if `start > end`, or if `start..=end` contains only leap-second
/// timestamps.
#[must_use]
pub fn utc_datetimes(
    start: DateTime<Utc>,
    end: DateTime<Utc>,
) -> Generator<DateTime<Utc>> {
    assert!(
        start <= end,
        "chrono::utc_datetimes requires start ({start}) <= end ({end})"
    );
    let lo = utc_to_start_nanos(start);
    let hi = utc_to_end_nanos(end);
    assert!(
        lo <= hi,
        "chrono::utc_datetimes range {start}..={end} contains no non-leap-second timestamps"
    );
    int_range(lo, hi).map(utc_from_nanos)
}

impl Generate for NaiveDate {
    fn generator() -> Generator<NaiveDate> {
        dates(default_start_date(), default_end_date())
    }
}

impl Generate for NaiveDateTime {
    fn generator() -> Generator<NaiveDateTime> {
        datetimes(default_start_datetime(), default_end_datetime())
    }
}

impl Generate for DateTime<Utc> {
    fn generator() -> Generator<DateTime<Utc>> {
        utc_datetimes(
            default_start_datetime().and_utc(),
            default_end_datetime().and_utc(),
        )
    }
}

#[cfg(test)]
mod tests {
    use ::chrono::{DateTime, Datelike as _, NaiveDate, NaiveDateTime, Utc};

    use super::{dates, datetimes, utc_datetimes};
    use crate::Rng;
    use crate::generate::Generate;
    use crate::specify::{Allowance, evaluate_property, prop};

    #[test]
    fn chrono_dates_datetimes_and_utc_stay_in_bounds_and_shrink() {
        let start = NaiveDate::from_ymd_opt(2020, 1, 1).unwrap();
        let end = NaiveDate::from_ymd_opt(2025, 12, 31).unwrap();
        let target = NaiveDate::from_ymd_opt(2023, 6, 15).unwrap();
        let p =
            prop("before target", dates(start, end), move |d: NaiveDate| {
                d < target
            });
        let outcome =
            evaluate_property(9, &p, false, &Allowance::new(200), None);
        assert!(!outcome.holds);
        let found = outcome.counter_example.expect("counterexample");
        assert_eq!(found.args, format!("{target:?}"));

        let dt = NaiveDateTime::generator()
            .sample(&mut Rng::seed(3))
            .unwrap()
            .head;
        assert!(dt.year() >= 1970 && dt.year() <= 2099);

        let d = NaiveDate::generator()
            .sample(&mut Rng::seed(4))
            .unwrap()
            .head;
        assert!(d.year() >= 1970 && d.year() <= 2099);

        let u_default = DateTime::<Utc>::generator()
            .sample(&mut Rng::seed(5))
            .unwrap()
            .head;
        assert!(u_default.year() >= 1970 && u_default.year() <= 2099);

        let u0 = DateTime::<Utc>::from_timestamp(1_000_000, 0).unwrap();
        let u1 = DateTime::<Utc>::from_timestamp(2_000_000, 0).unwrap();
        let u = utc_datetimes(u0, u1)
            .sample(&mut Rng::seed(5))
            .unwrap()
            .head;
        assert!(u >= u0 && u <= u1);
    }

    #[test]
    fn chrono_handles_full_extremes_pre_epoch_and_sub_microsecond_ranges() {
        let mut rng = Rng::seed(19);

        assert_eq!(
            NaiveDate::from_ymd_opt(1970, 1, 1)
                .unwrap()
                .num_days_from_ce(),
            super::EPOCH_CE_DAYS
        );

        let d = dates(NaiveDate::MIN, NaiveDate::MAX)
            .sample(&mut rng)
            .unwrap()
            .head;
        assert!(d >= NaiveDate::MIN && d <= NaiveDate::MAX);
        assert_eq!(
            dates(NaiveDate::MIN, NaiveDate::MIN)
                .sample(&mut rng)
                .unwrap()
                .head,
            NaiveDate::MIN
        );
        assert_eq!(
            dates(NaiveDate::MAX, NaiveDate::MAX)
                .sample(&mut rng)
                .unwrap()
                .head,
            NaiveDate::MAX
        );

        let dt = datetimes(NaiveDateTime::MIN, NaiveDateTime::MAX)
            .sample(&mut rng)
            .unwrap()
            .head;
        assert!(dt >= NaiveDateTime::MIN && dt <= NaiveDateTime::MAX);
        assert_eq!(
            datetimes(NaiveDateTime::MIN, NaiveDateTime::MIN)
                .sample(&mut rng)
                .unwrap()
                .head,
            NaiveDateTime::MIN
        );
        assert_eq!(
            datetimes(NaiveDateTime::MAX, NaiveDateTime::MAX)
                .sample(&mut rng)
                .unwrap()
                .head,
            NaiveDateTime::MAX
        );

        let u =
            utc_datetimes(DateTime::<Utc>::MIN_UTC, DateTime::<Utc>::MAX_UTC)
                .sample(&mut rng)
                .unwrap()
                .head;
        assert!(u >= DateTime::<Utc>::MIN_UTC && u <= DateTime::<Utc>::MAX_UTC);

        // Leap-second start advances to next second; leap-second end clamps down.
        let leap_start = NaiveDate::from_ymd_opt(2016, 12, 31)
            .unwrap()
            .and_hms_nano_opt(23, 59, 59, 1_500_000_000)
            .unwrap();
        let after_leap = NaiveDate::from_ymd_opt(2017, 1, 1)
            .unwrap()
            .and_hms_nano_opt(0, 0, 0, 500)
            .unwrap();
        for _ in 0..20 {
            let v = datetimes(leap_start, after_leap)
                .sample(&mut rng)
                .unwrap()
                .head;
            assert!(v >= leap_start && v <= after_leap);
        }

        // Pre-epoch sub-microsecond range stays strictly inside start..=end.
        let pre_start = NaiveDate::from_ymd_opt(1969, 12, 31)
            .unwrap()
            .and_hms_nano_opt(23, 59, 59, 100)
            .unwrap();
        let pre_end = NaiveDate::from_ymd_opt(1969, 12, 31)
            .unwrap()
            .and_hms_nano_opt(23, 59, 59, 200)
            .unwrap();
        for _ in 0..20 {
            let v =
                datetimes(pre_start, pre_end).sample(&mut rng).unwrap().head;
            assert!(v >= pre_start && v <= pre_end);
        }
    }

    #[test]
    #[should_panic(expected = "contains no non-leap-second timestamps")]
    fn chrono_datetimes_rejects_leap_second_only_range() {
        let leap_lo = NaiveDate::from_ymd_opt(2016, 12, 31)
            .unwrap()
            .and_hms_nano_opt(23, 59, 59, 1_100_000_000)
            .unwrap();
        let leap_hi = NaiveDate::from_ymd_opt(2016, 12, 31)
            .unwrap()
            .and_hms_nano_opt(23, 59, 59, 1_900_000_000)
            .unwrap();
        let _ = datetimes(leap_lo, leap_hi);
    }

    #[test]
    #[should_panic(expected = "chrono::dates requires")]
    fn chrono_dates_rejects_reversed_bounds() {
        let _ = dates(
            NaiveDate::from_ymd_opt(2025, 1, 2).unwrap(),
            NaiveDate::from_ymd_opt(2025, 1, 1).unwrap(),
        );
    }

    #[test]
    #[should_panic(expected = "chrono::datetimes requires")]
    fn chrono_datetimes_rejects_reversed_bounds() {
        let d1 = NaiveDate::from_ymd_opt(2025, 1, 1)
            .unwrap()
            .and_hms_opt(0, 0, 0)
            .unwrap();
        let d2 = NaiveDate::from_ymd_opt(2025, 1, 2)
            .unwrap()
            .and_hms_opt(0, 0, 0)
            .unwrap();
        let _ = datetimes(d2, d1);
    }

    #[test]
    #[should_panic(expected = "chrono::utc_datetimes requires")]
    fn chrono_utc_datetimes_rejects_reversed_bounds() {
        let u1 = DateTime::<Utc>::from_timestamp(1, 0).unwrap();
        let u2 = DateTime::<Utc>::from_timestamp(2, 0).unwrap();
        let _ = utc_datetimes(u2, u1);
    }
}
