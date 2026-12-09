//! Checking specifications inside ordinary `#[test]` functions.

use std::collections::BTreeMap;
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};

use crate::budget::baseline_attempts;
use crate::fixture;
use crate::report::{
    describe_found, describe_outcome, describe_path, format_distribution,
    indent,
};
use crate::search::CounterExample;
use crate::specify::{
    self, Allowance, Observer, Outcome, Prop, Recorded, Spec,
};

use super::{Out, Regressions, fresh_seed};

/// Why an empty regressions file is refused.
const EMPTY_REGRESSIONS: &str =
    "CheckOptions::regressions requires a file, got an empty path";

/// Check a specification inside an ordinary `#[test]`, with a fresh seed.
///
/// Every property makes the attempts it declares, or else a baseline
/// number derived from the size of its argument domain, with no time
/// budget. Failures are printed; on failure `check` panics, naming the
/// seed, so the test fails. Use it in an ordinary test target or a
/// `#[cfg(test)]` module: in a `harness = false` target, `#[test]`
/// functions are never run.
///
/// ```
/// use minigun::generate::{int_range, vecs};
///
/// minigun::check(minigun::prop("reverse twice is identity", vecs(int_range(0, 9)), |xs: Vec<u8>| {
///     let mut ys = xs.clone();
///     ys.reverse();
///     ys.reverse();
///     ys == xs
/// }));
/// ```
///
/// # Panics
///
/// When the specification does not hold, or two of its properties share
/// a description.
#[track_caller]
pub fn check(spec: impl Into<Spec>) {
    check_with_seed(spec, fresh_seed());
}

/// [`check`] with a given seed, to repeat a failing check.
///
/// # Panics
///
/// When the specification does not hold, or two of its properties share
/// a description, and when a generator panics, after printing the seed.
#[track_caller]
pub fn check_with_seed(spec: impl Into<Spec>, seed: u64) {
    check_with(spec, &CheckOptions::new().seed(seed));
}

/// The options of [`check_with`], as minigun-py's `check` takes them.
///
/// ```
/// use minigun::CheckOptions;
///
/// let options = CheckOptions::new().seed(42).verbose(true);
/// assert_eq!(options.seed, Some(42));
/// ```
///
/// Fields may be added in future minor releases: build one with
/// [`CheckOptions::new`] and its setters.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct CheckOptions {
    /// The seed; a fresh one, printed on failure, when `None`.
    pub seed: Option<u64>,
    /// Whether each failure shows its shrink path.
    pub verbose: bool,
    /// A regressions file (see [`regressions`](crate::regressions)): its
    /// counterexamples are replayed before each property's own attempts,
    /// and the counterexample of every new failure is recorded in it. It
    /// is created when missing.
    pub regressions: Option<PathBuf>,
}

impl CheckOptions {
    /// No seed (a fresh one), no shrink paths and no regressions file.
    #[must_use]
    pub fn new() -> CheckOptions {
        CheckOptions::default()
    }

    /// Check with `seed`, to repeat a failing check.
    #[must_use]
    pub fn seed(mut self, seed: u64) -> CheckOptions {
        self.seed = Some(seed);
        self
    }

    /// Whether each failure shows its shrink path.
    #[must_use]
    pub fn verbose(mut self, verbose: bool) -> CheckOptions {
        self.verbose = verbose;
        self
    }

    /// Replay and record counterexamples in the regressions file `file`,
    /// one file per specification: a file recording another
    /// specification's properties is refused. Keep it out of a test
    /// target's regressions directory, where the target's runs refuse
    /// it as the file of no module.
    ///
    /// # Panics
    ///
    /// When `file` is empty.
    #[must_use]
    pub fn regressions(mut self, file: impl AsRef<Path>) -> CheckOptions {
        let file = file.as_ref();
        assert!(!file.as_os_str().is_empty(), "{EMPTY_REGRESSIONS}");
        self.regressions = Some(file.to_path_buf());
        self
    }
}

/// [`check`] with `options`: a seed, shrink paths, and a regressions
/// file whose counterexamples are replayed first and in which new
/// failures are recorded.
///
/// ```no_run
/// use minigun::CheckOptions;
/// use minigun::generate::int_range;
///
/// let spec = minigun::prop("small", int_range(0, 99), |x: u8| x < 100);
/// minigun::check_with(
///     spec,
///     &CheckOptions::new().regressions("tests/small_regressions.json"),
/// );
/// ```
///
/// # Panics
///
/// When the specification does not hold, two of its properties share a
/// description, or the regressions file cannot be read or records a
/// property the specification does not define; and when a generator
/// panics, after printing the seed.
#[track_caller]
pub fn check_with(spec: impl Into<Spec>, options: &CheckOptions) {
    let mut out = Out::Stdout;
    if let Err(message) = check_to(&spec.into(), options, &mut out) {
        panic!("{message}");
    }
}

/// Plain incremental reporter for [`check_with`]: each counterexample on
/// stderr as it is found, and each label distribution, failure, and recording
/// on stdout as its property ends.
struct PlainReporter<'a> {
    seed: u64,
    verbose: bool,
    out: &'a mut Out,
    outcomes: Vec<Outcome>,
}

impl PlainReporter<'_> {
    fn found(&self, desc: &str, found: &CounterExample) {
        eprintln!("FOUND [check] {desc} (seed {})", self.seed);
        eprintln!("{}", indent(&describe_found(desc, found)));
    }

    fn outcome(&mut self, outcome: &Outcome) {
        self.outcomes.push(outcome.clone());
        if let Some(distribution) = format_distribution(outcome) {
            self.out.line(&format!(
                "LABELS [check] {} ({} tested)",
                outcome.desc,
                outcome.evaluations()
            ));
            self.out.line(&indent(&distribution));
        }
        if !outcome.holds {
            self.out.line(&format!("FAIL [check] {}", outcome.desc));
            self.out.line(&indent(&describe_outcome(outcome)));
            let path = outcome.counter_example.as_ref().and_then(describe_path);
            if let (true, Some(path)) = (self.verbose, path) {
                self.out.line(&indent(&path));
            }
        }
    }

    fn recorded(&mut self, desc: &str, file: &str) {
        self.out.line(&format!("RECORDED [check] {desc} in {file}"));
    }
}

/// The observer of a check: its allowances, its reporter, and its
/// regressions with the properties they record.
struct Checker<'a> {
    allowance: &'a mut dyn FnMut(&Prop) -> Allowance,
    reporter: PlainReporter<'a>,
    regressions: Option<(Regressions, BTreeMap<String, Prop>)>,
}

impl Observer for Checker<'_> {
    fn allowance(&mut self, prop: &Prop) -> Allowance {
        (self.allowance)(prop)
    }

    fn recorded(&mut self, prop: &Prop) -> Vec<Recorded> {
        self.regressions
            .as_ref()
            .and_then(|(kept, _)| kept.recorded.get(prop.desc()))
            .cloned()
            .unwrap_or_default()
    }

    fn on_found(&mut self, prop: &Prop, found: &CounterExample) {
        self.reporter.found(prop.desc(), found);
    }

    fn on_outcome(&mut self, outcome: &Outcome) {
        self.reporter.outcome(outcome);
        if let Some((kept, props)) = &mut self.regressions {
            kept.record(&props[&outcome.desc], outcome, |desc, file| {
                self.reporter.recorded(desc, file);
            });
        }
    }
}

/// The call that repeats a failed check seeded with `seed`: with its
/// regressions file, when it has one, since a replay may be the failure.
fn reproduce_check(seed: u64, regressions: Option<&Path>) -> String {
    match regressions {
        None => format!("minigun::check_with_seed(spec, {seed})"),
        Some(file) => format!(
            "minigun::check_with(spec, &CheckOptions::new().seed({seed})\
             .regressions({:?}))",
            file.display().to_string()
        ),
    }
}

/// [`check_with`], writing its report to `out`; why it fails.
pub(super) fn check_to(
    spec: &Spec,
    options: &CheckOptions,
    out: &mut Out,
) -> Result<(), String> {
    let seed = options.seed.unwrap_or_else(fresh_seed);
    specify::check_unique(spec).map_err(|error| error.to_string())?;
    let regressions = match &options.regressions {
        Some(file) if file.as_os_str().is_empty() => {
            return Err(EMPTY_REGRESSIONS.to_string());
        }
        Some(file) => {
            let kept = Regressions::load(seed, [(spec, file.clone())])
                .map_err(|error| error.message().to_string())?;
            let props = specify::collect(spec)
                .into_iter()
                .map(|prop| (prop.desc().to_string(), prop.clone()))
                .collect();
            Some((kept, props))
        }
        None => None,
    };
    let mut allowance = |prop: &Prop| Allowance {
        max_attempts: prop
            .declared_attempts()
            .unwrap_or_else(|| baseline_attempts(prop.cardinality())),
        deadline: None,
        shrink_deadline: None,
    };
    let mut checker = Checker {
        allowance: &mut allowance,
        reporter: PlainReporter {
            seed,
            verbose: options.verbose,
            out,
            outcomes: Vec::new(),
        },
        regressions,
    };
    // A law's panic is a failure, caught by the search; any other panic
    // (a generator's, say) ends the check, so name the seed first.
    let evaluated = panic::catch_unwind(AssertUnwindSafe(|| {
        fixture::scope(|| specify::evaluate(seed, spec, &mut checker))
    }));
    let evaluated = evaluated.unwrap_or_else(|payload| {
        eprintln!(
            "minigun: a check panicked outside its laws; reproduce with \
             minigun::check_with_seed(spec, {seed})"
        );
        panic::resume_unwind(payload)
    });
    let errors = checker
        .regressions
        .map(|(kept, _)| kept.errors)
        .unwrap_or_default();
    for error in &errors {
        checker.reporter.out.line(&format!("ERROR {error}"));
    }
    // Only failures are recorded, so a check with errors has failed.
    match evaluated {
        Err(error) => Err(error.to_string()),
        Ok(false) => Err(format!(
            "{} of the specification's properties failed; reproduce with \
             {}",
            checker
                .reporter
                .outcomes
                .iter()
                .filter(|o| !o.holds)
                .count(),
            reproduce_check(seed, options.regressions.as_deref())
        )),
        Ok(true) => Ok(()),
    }
}

#[cfg(test)]
mod check_tests {
    use super::{CheckOptions, Out, check_to, check_with_seed};
    use crate::generate::int_range;
    use crate::prop;
    use crate::regressions::{Regression, load, record};
    use crate::specify::Spec;

    /// The verdict and report of a check of `spec` with `options`.
    fn checked(
        spec: &Spec,
        options: &CheckOptions,
    ) -> (Result<(), String>, String) {
        let mut out = Out::Captured(String::new());
        let verdict = check_to(spec, options, &mut out);
        let Out::Captured(text) = out else {
            unreachable!()
        };
        (verdict, text)
    }

    /// A fresh regressions file for a test.
    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir()
            .join("minigun-unit")
            .join(format!("check-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join("spec.json")
    }

    fn small() -> Spec {
        prop("small", int_range(0, 99), |x: i32| x < 50).into()
    }

    #[test]
    fn options_are_built_with_setters() {
        let options = CheckOptions::new()
            .seed(3)
            .verbose(true)
            .regressions("f.json");
        assert_eq!(options.seed, Some(3));
        assert!(options.verbose);
        assert_eq!(options.regressions, Some("f.json".into()));
        assert_eq!(CheckOptions::new(), CheckOptions::default());
    }

    #[test]
    fn a_check_records_then_replays_failures() {
        let file = scratch("replays");
        let options = CheckOptions::new().seed(1).regressions(&file);
        let (verdict, text) = checked(&small(), &options);
        assert!(verdict.is_err());
        let recorded = format!("RECORDED [check] small in {}", file.display());
        assert!(text.contains(&recorded), "{text}");
        let entries = load(&file).unwrap();
        assert_eq!(entries.len(), 1);
        let (verdict, text) = checked(&small(), &options.clone().seed(2));
        assert!(verdict.is_err());
        assert!(
            text.contains("It replays a recorded failure: attempt"),
            "{text}"
        );
        assert!(!text.contains("RECORDED"), "{text}");
        assert_eq!(load(&file).unwrap(), entries);
        let _ = std::fs::remove_dir_all(file.parent().unwrap());
    }

    #[test]
    fn a_check_reports_a_file_it_cannot_write() {
        let file = scratch("unwritable");
        let temporary = format!("spec.json.{}.tmp", std::process::id());
        std::fs::create_dir_all(file.with_file_name(temporary)).unwrap();
        let options = CheckOptions::new().seed(1).regressions(&file);
        let (verdict, text) = checked(&small(), &options);
        let error = format!(
            "ERROR Cannot write the regressions file {}: ",
            file.display()
        );
        assert!(text.contains(&error), "{text}");
        assert!(!text.contains("RECORDED"), "{text}");
        let reproduce = format!(
            "reproduce with minigun::check_with(spec, \
             &CheckOptions::new().seed(1).regressions({:?}))",
            file.display().to_string()
        );
        assert!(verdict.is_err_and(|message| message.ends_with(&reproduce)));
        let _ = std::fs::remove_dir_all(file.parent().unwrap());
    }

    #[test]
    fn a_check_refuses_duplicates_before_reading_its_file() {
        let file = scratch("duplicates");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "not json").unwrap();
        let twice: Spec = crate::conj![small(), small()];
        let (verdict, text) =
            checked(&twice, &CheckOptions::new().regressions(&file));
        assert!(
            verdict
                .as_ref()
                .is_err_and(|message| message.contains("small")
                    && !message.contains("regressions file")),
            "{verdict:?}"
        );
        assert_eq!(text, "");
        let _ = std::fs::remove_dir_all(file.parent().unwrap());
    }

    #[test]
    #[should_panic(
        expected = "CheckOptions::regressions requires a file, got an empty path"
    )]
    fn an_empty_regressions_file_is_refused() {
        let _ = CheckOptions::new().regressions("");
    }

    #[test]
    fn a_verbose_check_shows_shrink_paths() {
        let (_, text) = checked(&small(), &CheckOptions::new().seed(1));
        assert!(!text.contains("Shrink path"), "{text}");
        let (_, text) =
            checked(&small(), &CheckOptions::new().seed(1).verbose(true));
        assert!(text.contains("\n  Shrink path, "), "{text}");
    }

    #[test]
    fn a_check_refuses_a_file_of_other_properties() {
        let file = scratch("undefined");
        let gone = Regression::new("gone", 1, 0, Vec::new(), Vec::new(), None);
        assert_eq!(record(&file, &gone), Ok(true));
        let (verdict, text) =
            checked(&small(), &CheckOptions::new().regressions(&file));
        assert_eq!(
            verdict,
            Err(format!(
                "The regressions file {} records counterexamples of \
                 properties the specification does not define: \"gone\"; \
                 rename or remove their entries",
                file.display()
            ))
        );
        assert_eq!(text, "");
        let _ = std::fs::remove_dir_all(file.parent().unwrap());
    }

    #[test]
    fn a_generator_panic_passes_through_check() {
        // Its own payload, after the seed is printed to stderr.
        let generator = int_range(0, 9).map(|x: u8| -> u8 {
            panic!("a generator broke on {x}");
        });
        let spec = prop("never reached", generator, |_: u8| true);
        let payload =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                check_with_seed(spec, 3);
            }))
            .expect_err("the generator panics");
        let message = payload.downcast_ref::<String>().expect("a message");
        assert!(message.starts_with("a generator broke on"), "{message}");
    }
}
