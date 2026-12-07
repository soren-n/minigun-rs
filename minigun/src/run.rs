//! Runs: the harness behind [`main!`](crate::main!), and [`check`].
//!
//! A run owns one seed, one time budget divided into equal shares per
//! property, and one report. The harness takes its modules from
//! [`main!`](crate::main!) and its flags from the command line:
//!
//! - `-t`, `--time-budget SECONDS`: the budget, overriding the one
//!   declared in `main!`;
//! - `-s`, `--seed SEED`: the run seed, a `u64`; drawn fresh and printed
//!   when omitted.
//!
//! Any other argument is an error, a test-name filter included (libtest's
//! flags and filters come in phase 4), so `cargo test -p <crate> <filter>`
//! fails on a harness target: add `--lib` or `--test <name>` to run one
//! libtest target. Counterexamples are announced on stderr as they are
//! found; failures, and the label distributions of properties that
//! label their attempts, are printed on stdout when their property ends;
//! the last line is the verdict, `Tests: PASS` or `Tests: FAIL`, and the
//! exit code follows it.

use std::fmt::Write as _;
use std::panic::{self, AssertUnwindSafe};
use std::process::ExitCode;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::budget::{TimeBudget, baseline_attempts, plan};
use crate::search::{CounterExample, Failure};
use crate::specify::{
    self, Allowance, Observer, Outcome, Prop, Spec, SpecificationError, general,
};

/// A module of a run: its name and the function that builds its
/// specification.
pub type Module = (&'static str, fn() -> Spec);

/// The settings a command line gives.
#[derive(Debug, PartialEq)]
struct Settings {
    time_budget: Duration,
    seed: Option<u64>,
}

/// The harness's usage, printed for `--help` and after an argument
/// error.
const USAGE: &str = "\
Usage: <test binary> [-t SECONDS] [-s SEED]

Options:
  -t, --time-budget SECONDS  the run's time budget, shared equally by its
                             properties
  -s, --seed SEED            the run seed, a u64; drawn fresh when omitted
  -h, --help                 print this help";

/// What parsing a command line gave: settings to run with, a request
/// for help, or an error.
#[derive(Debug, PartialEq)]
enum Parsed {
    Run(Settings),
    Help,
}

/// Parse the harness's arguments, `default_budget` seconds unless
/// `--time-budget` overrides it.
fn parse(
    args: impl IntoIterator<Item = String>,
    default_budget: f64,
) -> Result<Parsed, String> {
    let mut time_budget = default_budget;
    // As given, for messages: the flag's text, or the declared budget.
    let mut budget_text = default_budget.to_string();
    let mut seed = None;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let (flag, attached) = match arg.split_once('=') {
            Some((flag, value)) if flag.starts_with("--") => {
                (flag.to_string(), Some(value.to_string()))
            }
            _ => (arg.clone(), None),
        };
        let mut value = |name: &str| {
            attached
                .clone()
                .or_else(|| args.next())
                .ok_or_else(|| format!("{name} requires a value"))
        };
        match flag.as_str() {
            "-h" | "--help" => return Ok(Parsed::Help),
            "-t" | "--time-budget" => {
                let text = value("--time-budget")?;
                budget_text.clone_from(&text);
                time_budget = text.parse().map_err(|_| {
                    format!("--time-budget expects a number of seconds, got '{text}'")
                })?;
            }
            "-s" | "--seed" => {
                let text = value("--seed")?;
                seed = Some(text.parse().map_err(|_| {
                    format!("--seed expects an unsigned 64-bit integer, got '{text}'")
                })?);
            }
            _ => return Err(format!("unrecognized argument '{arg}'")),
        }
    }
    if !(time_budget.is_finite() && time_budget > 0.0) {
        return Err(format!(
            "--time-budget must be a positive number of seconds, got {budget_text}"
        ));
    }
    let time_budget = Duration::try_from_secs_f64(time_budget)
        .map_err(|_| format!("--time-budget is too long, got {budget_text}"))?;
    // A budget below a nanosecond rounds to zero.
    if time_budget.is_zero() {
        return Err(format!(
            "--time-budget must be a positive number of seconds, got {budget_text}"
        ));
    }
    Ok(Parsed::Run(Settings { time_budget, seed }))
}

/// A fresh run seed, from the clock and the process id. It is printed
/// in the run header, so the run can be repeated.
fn fresh_seed() -> u64 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    // The low 64 bits of the clock change fastest; the process id tells
    // apart processes started in the same instant.
    #[allow(clippy::cast_possible_truncation)]
    let clock = nanos as u64;
    let mut rng = crate::Rng::seed(clock ^ u64::from(std::process::id()) << 32);
    rng.next_u64()
}

/// The text of a failure, after "A test case of "desc" ".
fn describe_failure_kind(failure: &Failure) -> String {
    match failure {
        Failure::False => "failed".to_string(),
        Failure::Err(error) => format!("returned Err({error})"),
        Failure::Panic {
            location: Some(location),
            message,
        } => format!("panicked at {location}: {message}"),
        Failure::Panic {
            location: None,
            message,
        } => format!("panicked: {message}"),
    }
}

/// One paragraph announcing a counterexample found, before shrinking.
fn describe_found(desc: &str, example: &CounterExample) -> String {
    format!(
        "A test case of \"{desc}\" {} on attempt {}; shrinking the counter \
         example:\n{}",
        describe_failure_kind(&example.failure),
        example.attempt + 1,
        example.args
    )
}

/// Why an outcome did not hold: its error, its counterexample, or both.
fn describe_outcome(outcome: &Outcome) -> String {
    let mut paragraphs = Vec::new();
    if let Some(error) = &outcome.error {
        paragraphs.push(error.clone());
    }
    if let Some(example) = &outcome.counter_example {
        let mut text = match &example.failure {
            Failure::False => format!(
                "A test case of \"{}\" failed with the following counter \
                 example:\n{}",
                outcome.desc, example.args
            ),
            failure => format!(
                "A test case of \"{}\" {}\n{}",
                outcome.desc,
                describe_failure_kind(failure),
                example.args
            ),
        };
        if !example.minimal {
            let _ = write!(
                text,
                "\nShrinking stopped at the time budget after {} steps; the \
                 counter example may not be minimal.",
                example.shrinks
            );
        }
        paragraphs.push(text);
    }
    if paragraphs.is_empty() {
        return format!("Property \"{}\" did not hold", outcome.desc);
    }
    paragraphs.join("\n")
}

/// The labels of a property's tested attempts as `percent label (count)`
/// lines, most frequent first, each covered label with its requirement,
/// as minigun-py writes them; `None` when the law gave no labels and
/// required no coverage.
///
/// ```text
///  62.0% non-empty (62)
///  38.0% empty (38), required 25%
/// ```
#[must_use]
#[allow(clippy::cast_precision_loss)]
pub fn format_distribution(outcome: &Outcome) -> Option<String> {
    let mut names: Vec<&str> =
        outcome.labels.keys().map(String::as_str).collect();
    for required in &outcome.coverage {
        if !outcome.labels.contains_key(&required.name) {
            names.push(&required.name);
        }
    }
    if names.is_empty() {
        return None;
    }
    let count = |name: &str| outcome.labels.get(name).copied().unwrap_or(0);
    names.sort_by(|a, b| count(b).cmp(&count(a)).then_with(|| a.cmp(b)));
    let evaluations = outcome.evaluations();
    let lines: Vec<String> = names
        .into_iter()
        .map(|name| {
            let hits = count(name);
            let share = if evaluations == 0 {
                0.0
            } else {
                100.0 * hits as f64 / evaluations as f64
            };
            let mut line = format!("{share:5.1}% {name} ({hits})");
            if let Some(required) = outcome
                .coverage
                .iter()
                .find(|required| required.name == name)
            {
                let _ = write!(
                    line,
                    ", required {}%",
                    general(100.0 * required.fraction)
                );
            }
            line
        })
        .collect();
    Some(lines.join("\n"))
}

/// Allowances and plain reporting for one module of a run.
struct Reporter<'a> {
    module: &'a str,
    seed: u64,
    allowance: &'a mut dyn FnMut(&Prop) -> Allowance,
    failed: usize,
}

impl Observer for Reporter<'_> {
    fn allowance(&mut self, prop: &Prop) -> Allowance {
        (self.allowance)(prop)
    }

    fn on_found(&mut self, prop: &Prop, found: &CounterExample) {
        eprintln!(
            "FOUND [{}] {} (seed {})",
            self.module,
            prop.desc(),
            self.seed
        );
        eprintln!("{}", indent(&describe_found(prop.desc(), found)));
    }

    fn on_outcome(&mut self, outcome: &Outcome) {
        if let Some(distribution) = format_distribution(outcome) {
            println!(
                "LABELS [{}] {} ({} tested)",
                self.module,
                outcome.desc,
                outcome.evaluations()
            );
            println!("{}", indent(&distribution));
        }
        if !outcome.holds {
            self.failed += 1;
            println!("FAIL [{}] {}", self.module, outcome.desc);
            println!("{}", indent(&describe_outcome(outcome)));
        }
    }
}

/// `count` and the noun in its number, as minigun-py's `_plural`.
fn plural(count: usize, noun: &str, nouns: &str) -> String {
    format!("{count} {}", if count == 1 { noun } else { nouns })
}

/// Every line of `text`, indented by two spaces.
fn indent(text: &str) -> String {
    text.lines()
        .map(|line| format!("  {line}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The specification of each module, or the message of the panic that
/// broke it.
fn build(modules: &[Module]) -> Vec<(&'static str, Result<Spec, String>)> {
    modules
        .iter()
        .map(|&(name, spec)| {
            let built = panic::catch_unwind(AssertUnwindSafe(spec)).map_err(
                |payload| {
                    payload
                        .downcast_ref::<&str>()
                        .map(ToString::to_string)
                        .or_else(|| payload.downcast_ref::<String>().cloned())
                        .unwrap_or_else(|| "Box<dyn Any>".to_string())
                },
            );
            (name, built)
        })
        .collect()
}

/// Check that no two properties of a run share a description.
fn check_run_unique(specs: &[Spec]) -> Result<(), SpecificationError> {
    specify::check_unique(&specify::conj(specs.iter().cloned()))
}

/// Run `modules` with the arguments of this process, a budget of
/// `default_budget` seconds unless `--time-budget` overrides it; the
/// `main` of [`main!`](crate::main!).
///
/// Every property of every module is evaluated, in order, with an equal
/// share of the budget. A module whose specification panics is reported
/// as broken and fails the run; so do duplicate descriptions, before any
/// property runs. Argument errors exit with code 2.
pub fn main(modules: &[Module], default_budget: f64) -> ExitCode {
    match parse(std::env::args().skip(1), default_budget) {
        Ok(Parsed::Help) => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        Ok(Parsed::Run(settings)) => {
            if run(modules, &settings) {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(message) => {
            eprintln!("error: {message}\n\n{USAGE}");
            ExitCode::from(2)
        }
    }
}

/// Run `modules` with `settings`; whether every module holds.
fn run(modules: &[Module], settings: &Settings) -> bool {
    let seed = settings.seed.unwrap_or_else(fresh_seed);
    let built = build(modules);
    let specs: Vec<(&str, Spec)> = built
        .iter()
        .filter_map(|(name, spec)| Some((*name, spec.as_ref().ok()?.clone())))
        .collect();
    let all: Vec<Spec> = specs.iter().map(|(_, spec)| spec.clone()).collect();
    let props: Vec<Prop> = all
        .iter()
        .flat_map(|spec| specify::collect(spec).into_iter().cloned())
        .collect();
    println!(
        "minigun: seed {seed}, time budget {:.1}s, {} in {}",
        settings.time_budget.as_secs_f64(),
        plural(props.len(), "property", "properties"),
        plural(modules.len(), "module", "modules"),
    );
    let mut broken = 0;
    for (name, spec) in &built {
        if let Err(message) = spec {
            broken += 1;
            println!("BROKEN [{name}] its spec() panicked: {message}");
        }
    }
    if let Err(error) = check_run_unique(&all) {
        println!("ERROR {error}");
        return verdict(false, seed);
    }
    let prop_refs: Vec<&Prop> = props.iter().collect();
    let mut budget =
        TimeBudget::new(settings.time_budget, &plan(&prop_refs), 1);
    let mut allowance = |prop: &Prop| budget.allowance(prop.desc());
    let mut holds = broken == 0;
    for (name, spec) in &specs {
        let mut reporter = Reporter {
            module: name,
            seed,
            allowance: &mut allowance,
            failed: 0,
        };
        let module_holds = specify::evaluate(seed, spec, &mut reporter)
            .expect("descriptions were checked unique across the run");
        holds &= module_holds;
    }
    verdict(holds, seed)
}

/// Print the verdict line and, on failure, how to reproduce the run.
fn verdict(holds: bool, seed: u64) -> bool {
    if holds {
        println!("Tests: PASS");
    } else {
        println!("Tests: FAIL");
        println!("Reproduce with: --seed {seed}");
    }
    holds
}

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
pub fn check(spec: impl Into<Spec>) {
    check_with_seed(spec, fresh_seed());
}

/// [`check`] with a given seed, to repeat a failing check.
///
/// # Panics
///
/// When the specification does not hold, or two of its properties share
/// a description.
pub fn check_with_seed(spec: impl Into<Spec>, seed: u64) {
    let spec = spec.into();
    let mut allowance = |prop: &Prop| Allowance {
        max_attempts: prop
            .declared_attempts()
            .unwrap_or_else(|| baseline_attempts(prop.cardinality())),
        deadline: None,
        shrink_deadline: None,
    };
    let mut reporter = Reporter {
        module: "check",
        seed,
        allowance: &mut allowance,
        failed: 0,
    };
    match specify::evaluate(seed, &spec, &mut reporter) {
        Err(error) => panic!("{error}"),
        Ok(false) => panic!(
            "{} of the specification's properties failed; reproduce with \
             minigun::check_with_seed(spec, {seed})",
            reporter.failed
        ),
        Ok(true) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Parsed, Settings, describe_outcome, format_distribution, parse,
    };
    use crate::search::{CounterExample, Coverage, Failure};
    use crate::specify::Outcome;
    use std::collections::BTreeMap;
    use std::time::Duration;

    fn parsed(args: &[&str]) -> Result<Parsed, String> {
        parse(args.iter().map(ToString::to_string), 30.0)
    }

    #[test]
    fn flags_take_values_in_every_form() {
        let expected = Parsed::Run(Settings {
            time_budget: Duration::from_secs(5),
            seed: Some(42),
        });
        assert_eq!(
            parsed(&["--time-budget", "5", "--seed", "42"]),
            Ok(expected)
        );
        let expected = Parsed::Run(Settings {
            time_budget: Duration::from_millis(2500),
            seed: Some(7),
        });
        assert_eq!(parsed(&["-t", "2.5", "-s", "7"]), Ok(expected));
        let expected = Parsed::Run(Settings {
            time_budget: Duration::from_secs(1),
            seed: None,
        });
        assert_eq!(parsed(&["--time-budget=1"]), Ok(expected));
        assert_eq!(
            parsed(&[]),
            Ok(Parsed::Run(Settings {
                time_budget: Duration::from_secs(30),
                seed: None
            }))
        );
        assert_eq!(parsed(&["--help"]), Ok(Parsed::Help));
    }

    #[test]
    fn bad_arguments_are_errors() {
        for (args, message) in [
            (&["--seed"][..], "--seed requires a value"),
            (
                &["--seed", "-1"][..],
                "--seed expects an unsigned 64-bit integer, got '-1'",
            ),
            (
                &["-t", "soon"][..],
                "--time-budget expects a number of seconds, got 'soon'",
            ),
            (
                &["-t", "0"][..],
                "--time-budget must be a positive number of seconds, got 0",
            ),
            (
                &["-t", "NaN"][..],
                "--time-budget must be a positive number of seconds, got NaN",
            ),
            (&["-t", "1e300"][..], "--time-budget is too long, got 1e300"),
            (
                &["-t", "1e-10"][..],
                "--time-budget must be a positive number of seconds, got 1e-10",
            ),
            (&["sort"][..], "unrecognized argument 'sort'"),
            (&["--nocapture"][..], "unrecognized argument '--nocapture'"),
        ] {
            assert_eq!(parsed(args), Err(message.to_string()), "{args:?}");
        }
    }

    #[test]
    fn failures_are_described_as_minigun_py_describes_them() {
        let outcome = |failure: Failure, minimal: bool| Outcome {
            desc: "p".into(),
            negated: false,
            holds: false,
            duration: Duration::ZERO,
            attempts: 1,
            discards: 0,
            counter_example: Some(CounterExample {
                args: "3".into(),
                attempt: 0,
                failure,
                shrinks: 2,
                minimal,
                path: vec![],
            }),
            error: None,
            labels: BTreeMap::new(),
            coverage: Vec::new(),
        };
        assert_eq!(
            describe_outcome(&outcome(Failure::False, true)),
            "A test case of \"p\" failed with the following counter example:\n3"
        );
        assert_eq!(
            describe_outcome(&outcome(Failure::Err("\"no\"".into()), false)),
            "A test case of \"p\" returned Err(\"no\")\n3\nShrinking stopped at \
             the time budget after 2 steps; the counter example may not be \
             minimal."
        );
        let panic = Failure::Panic {
            location: Some("a.rs:1:2".into()),
            message: "boom".into(),
        };
        assert_eq!(
            describe_outcome(&outcome(panic, true)),
            "A test case of \"p\" panicked at a.rs:1:2: boom\n3"
        );
    }

    #[test]
    fn distributions_are_written_as_minigun_py_writes_them() {
        let mut outcome = Outcome {
            desc: "p".into(),
            negated: false,
            holds: true,
            duration: Duration::ZERO,
            attempts: 103,
            discards: 3,
            counter_example: None,
            error: None,
            labels: BTreeMap::new(),
            coverage: Vec::new(),
        };
        assert_eq!(format_distribution(&outcome), None);
        outcome.labels = BTreeMap::from([
            ("non-empty".into(), 62),
            ("empty".into(), 38),
            ("b".into(), 0),
        ]);
        outcome.coverage = vec![
            Coverage {
                name: "empty".into(),
                fraction: 0.25,
            },
            Coverage {
                name: "never".into(),
                fraction: 1.0 / 3.0,
            },
        ];
        // minigun-py's format_distribution of the same outcome.
        assert_eq!(
            format_distribution(&outcome).unwrap(),
            " 62.0% non-empty (62)\n 38.0% empty (38), required 25%\n  \
             0.0% b (0)\n  0.0% never (0), required 33.3333%"
        );
    }

    #[test]
    fn check_passes_a_holding_specification() {
        super::check_with_seed(
            crate::prop(
                "addition commutes",
                crate::generate::tuples((
                    crate::generate::int_range(0, 99),
                    crate::generate::int_range(0, 99),
                )),
                |(a, b): (i32, i32)| a + b == b + a,
            ),
            1,
        );
    }

    #[test]
    #[should_panic(
        expected = "reproduce with minigun::check_with_seed(spec, 1)"
    )]
    fn check_panics_on_failure_naming_the_seed() {
        super::check_with_seed(
            crate::prop("small", crate::generate::int_range(0, 99), |x| x < 50),
            1,
        );
    }
}
