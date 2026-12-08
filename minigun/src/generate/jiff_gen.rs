//! Generators for [`::jiff`] calendar dates, civil date-times, and timestamps
//! (`feature = "jiff"`).

use ::jiff::SignedDuration;
use ::jiff::Timestamp;
use ::jiff::civil::{Date, DateTime};

use crate::generate::{Generate, Generator, int_range};

const EPOCH_DATE: Date = Date::constant(1970, 1, 1);
const EPOCH_DATETIME: DateTime = DateTime::constant(1970, 1, 1, 0, 0, 0, 0);
const DEFAULT_START_DATE: Date = Date::constant(1970, 1, 1);
const DEFAULT_END_DATE: Date = Date::constant(2099, 12, 31);
const DEFAULT_START_DATETIME: DateTime =
    DateTime::constant(1970, 1, 1, 0, 0, 0, 0);
const DEFAULT_END_DATETIME: DateTime =
    DateTime::constant(2099, 12, 31, 23, 59, 59, 999_999_999);
const SECS_PER_DAY: i64 = 86_400;
const NANOS_PER_SEC: i128 = 1_000_000_000;

fn days_since_epoch(date: Date) -> i64 {
    date.duration_since(EPOCH_DATE).as_secs() / SECS_PER_DAY
}

fn date_from_days(days: i64) -> Date {
    EPOCH_DATE
        .checked_add(SignedDuration::from_secs(days * SECS_PER_DAY))
        .expect("date offset stays within jiff::civil::Date bounds")
}

fn nanos_since_epoch(dt: DateTime) -> i128 {
    dt.duration_since(EPOCH_DATETIME).as_nanos()
}

fn datetime_from_nanos(nanos: i128) -> DateTime {
    let secs = i64::try_from(nanos.div_euclid(NANOS_PER_SEC))
        .expect("datetime seconds stay within i64");
    let subsec = i32::try_from(nanos.rem_euclid(NANOS_PER_SEC))
        .expect("subsecond nanoseconds stay within 0..1e9");
    // SignedDuration::new adds secs + subsec nanoseconds cleanly even when
    // secs is negative and subsec is positive.
    let dur = SignedDuration::new(secs, subsec);
    EPOCH_DATETIME
        .checked_add(dur)
        .expect("datetime offset stays within jiff::civil::DateTime bounds")
}

/// Uniform calendar dates in the closed range `start..=end`, shrinking toward
/// `1970-01-01` (clamped into `start..=end`).
///
/// # Panics
///
/// Panics if `start > end`.
#[must_use]
pub fn dates(start: Date, end: Date) -> Generator<Date> {
    assert!(
        start <= end,
        "jiff::dates requires start ({start}) <= end ({end})"
    );
    int_range(days_since_epoch(start), days_since_epoch(end))
        .map(date_from_days)
}

/// Uniform civil date-times in `start..=end` at nanosecond resolution,
/// shrinking toward `1970-01-01T00:00:00` (clamped into `start..=end`).
///
/// # Panics
///
/// Panics if `start > end`.
#[must_use]
pub fn datetimes(start: DateTime, end: DateTime) -> Generator<DateTime> {
    assert!(
        start <= end,
        "jiff::datetimes requires start ({start}) <= end ({end})"
    );
    int_range(nanos_since_epoch(start), nanos_since_epoch(end))
        .map(datetime_from_nanos)
}

/// Uniform [`Timestamp`] values in `start..=end` at nanosecond resolution,
/// shrinking toward the Unix epoch (clamped into `start..=end`).
///
/// # Panics
///
/// Panics if `start > end`.
#[must_use]
pub fn timestamps(start: Timestamp, end: Timestamp) -> Generator<Timestamp> {
    assert!(
        start <= end,
        "jiff::timestamps requires start ({start}) <= end ({end})"
    );
    int_range(start.as_nanosecond(), end.as_nanosecond()).map(|ns| {
        Timestamp::from_nanosecond(ns)
            .expect("timestamp offset stays within jiff::Timestamp bounds")
    })
}

impl Generate for Date {
    fn generator() -> Generator<Date> {
        dates(DEFAULT_START_DATE, DEFAULT_END_DATE)
    }
}

impl Generate for DateTime {
    fn generator() -> Generator<DateTime> {
        datetimes(DEFAULT_START_DATETIME, DEFAULT_END_DATETIME)
    }
}

impl Generate for Timestamp {
    fn generator() -> Generator<Timestamp> {
        let start = Timestamp::UNIX_EPOCH;
        let end =
            Timestamp::from_nanosecond(nanos_since_epoch(DEFAULT_END_DATETIME))
                .expect("2099-12-31 fits in Timestamp");
        timestamps(start, end)
    }
}

#[cfg(test)]
mod tests {
    use ::jiff::Timestamp;
    use ::jiff::civil::{Date, DateTime};

    use super::{dates, datetimes, timestamps};
    use crate::Rng;
    use crate::generate::Generate;
    use crate::specify::{Allowance, evaluate_property, prop};

    #[test]
    fn jiff_dates_datetimes_and_timestamps_stay_in_bounds_and_shrink() {
        let start = Date::constant(2020, 1, 1);
        let end = Date::constant(2025, 12, 31);
        let target = Date::constant(2023, 6, 15);
        let p = prop("before target", dates(start, end), move |d: Date| {
            d < target
        });
        let outcome =
            evaluate_property(9, &p, false, &Allowance::new(200), None);
        assert!(!outcome.holds);
        let found = outcome.counter_example.expect("counterexample");
        assert_eq!(found.args, format!("{target:?}"));

        let dt = DateTime::generator()
            .sample(&mut Rng::seed(3))
            .unwrap()
            .head;
        assert!(dt.year() >= 1970 && dt.year() <= 2099);

        let d = Date::generator().sample(&mut Rng::seed(4)).unwrap().head;
        assert!(d.year() >= 1970 && d.year() <= 2099);

        let ts_default = Timestamp::generator()
            .sample(&mut Rng::seed(5))
            .unwrap()
            .head;
        let default_end_ts = Timestamp::from_nanosecond(
            super::nanos_since_epoch(super::DEFAULT_END_DATETIME),
        )
        .unwrap();
        assert!(
            ts_default >= Timestamp::UNIX_EPOCH && ts_default <= default_end_ts
        );

        let t0 = Timestamp::from_second(1_000_000).unwrap();
        let t1 = Timestamp::from_second(2_000_000).unwrap();
        let ts = timestamps(t0, t1).sample(&mut Rng::seed(5)).unwrap().head;
        assert!(ts >= t0 && ts <= t1);

        // Verify Timestamp shrinks toward the boundary.
        let ts_target = Timestamp::from_second(1_500_000).unwrap();
        let p_ts = prop(
            "before ts target",
            timestamps(t0, t1),
            move |t: Timestamp| t < ts_target,
        );
        let outcome =
            evaluate_property(7, &p_ts, false, &Allowance::new(200), None);
        assert!(!outcome.holds);
        assert_eq!(
            outcome.counter_example.unwrap().args,
            format!("{ts_target:?}")
        );
    }

    #[test]
    fn jiff_handles_full_extremes_pre_epoch_and_sub_microsecond_ranges() {
        let mut rng = Rng::seed(17);

        // Full domain extremes never overflow.
        let d = dates(Date::MIN, Date::MAX).sample(&mut rng).unwrap().head;
        assert!(d >= Date::MIN && d <= Date::MAX);
        assert_eq!(
            dates(Date::MIN, Date::MIN).sample(&mut rng).unwrap().head,
            Date::MIN
        );
        assert_eq!(
            dates(Date::MAX, Date::MAX).sample(&mut rng).unwrap().head,
            Date::MAX
        );

        let dt = datetimes(DateTime::MIN, DateTime::MAX)
            .sample(&mut rng)
            .unwrap()
            .head;
        assert!(dt >= DateTime::MIN && dt <= DateTime::MAX);
        assert_eq!(
            datetimes(DateTime::MIN, DateTime::MIN)
                .sample(&mut rng)
                .unwrap()
                .head,
            DateTime::MIN
        );
        assert_eq!(
            datetimes(DateTime::MAX, DateTime::MAX)
                .sample(&mut rng)
                .unwrap()
                .head,
            DateTime::MAX
        );

        let ts = timestamps(Timestamp::MIN, Timestamp::MAX)
            .sample(&mut rng)
            .unwrap()
            .head;
        assert!(ts >= Timestamp::MIN && ts <= Timestamp::MAX);
        assert_eq!(
            timestamps(Timestamp::MIN, Timestamp::MIN)
                .sample(&mut rng)
                .unwrap()
                .head,
            Timestamp::MIN
        );
        assert_eq!(
            timestamps(Timestamp::MAX, Timestamp::MAX)
                .sample(&mut rng)
                .unwrap()
                .head,
            Timestamp::MAX
        );

        // Pre-epoch sub-microsecond range stays strictly inside start..=end.
        let pre_start = DateTime::constant(1969, 12, 31, 23, 59, 59, 100);
        let pre_end = DateTime::constant(1969, 12, 31, 23, 59, 59, 200);
        for _ in 0..20 {
            let v =
                datetimes(pre_start, pre_end).sample(&mut rng).unwrap().head;
            assert!(v >= pre_start && v <= pre_end);
        }
    }

    #[test]
    #[should_panic(expected = "jiff::dates requires")]
    fn jiff_dates_rejects_reversed_bounds() {
        let _ = dates(Date::constant(2025, 1, 2), Date::constant(2025, 1, 1));
    }

    #[test]
    #[should_panic(expected = "jiff::datetimes requires")]
    fn jiff_datetimes_rejects_reversed_bounds() {
        let _ = datetimes(
            DateTime::constant(2025, 1, 2, 0, 0, 0, 0),
            DateTime::constant(2025, 1, 1, 0, 0, 0, 0),
        );
    }

    #[test]
    #[should_panic(expected = "jiff::timestamps requires")]
    fn jiff_timestamps_rejects_reversed_bounds() {
        let _ = timestamps(
            Timestamp::from_second(2).unwrap(),
            Timestamp::from_second(1).unwrap(),
        );
    }
}
