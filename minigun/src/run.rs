//! Runs: the harness behind [`main!`](crate::main!), and [`check`].
//!
//! A run owns one seed, one time budget divided into equal shares per
//! property, and one report. The harness takes its modules from
//! [`main!`](crate::main!) and its flags from the command line:
//!
//! - `-t`, `--time-budget SECONDS`: the budget, overriding the one
//!   declared in `main!`;
//! - `-s`, `--seed SEED`: the run seed, a `u64`; drawn fresh and printed
//!   when omitted;
//! - `-m`, `--modules NAME`: run only the named modules; repeatable;
//! - `-k`, `--select PATTERN`: run only the properties whose descriptions
//!   contain one of the patterns; repeatable. With `--seed`, a selected
//!   property draws the same values as in the full run;
//! - `-l`, `--list-modules`: list the modules and exit.
//!
//! `-m` and `-k` take one value each time they are given, where
//! minigun-py's take several: `-m lists maps` selects the module `lists`
//! and makes `maps` a filter.
//!
//! A positional argument is a filter, as cargo passes it (`cargo test
//! sort`): a `--select` pattern. Options end at `--`. An unknown module
//! name, and a pattern or filter matching no property, are errors that
//! fail the run, so `cargo test <filter>` fails on a harness target none
//! of whose properties match it: add `--lib` or `--test <name>` to run
//! one target. An empty pattern is refused.
//!
//! The libtest flags cargo and CI pass are accepted explicitly:
//!
//! - `--skip FILTER`, repeatable: leave out the properties whose
//!   descriptions contain it (equal it, with `--exact`); one that matches
//!   none skips nothing, as libtest's;
//! - `--nocapture`, `--show-output` and `--include-ignored` change
//!   nothing, and `--test-threads N` (a positive integer) neither;
//! - `--color auto|always|never` is checked;
//! - `--format pretty|terse` sets the format of `--list`, and `-q` or
//!   `--quiet` is the terse format. `json` and `junit` are refused, so a
//!   test window that asks for libtest's JSON (as some IDEs' do) gets an
//!   error, not output it cannot read.
//!
//! `--list` lists the whole run as the one test `minigun`, so a shared
//! budget holds under cargo-nextest, which runs it as `minigun
//! --nocapture --exact`; with `--exact` a filter naming `minigun` selects
//! the whole run (so a property described exactly `minigun` cannot be
//! selected alone), and any other filter selects the property it names
//! exactly. cargo-nextest does not pass on the selection flags: to select
//! properties, use `cargo test`. No property is ignored: `--list
//! --ignored` lists nothing, and `--ignored` runs nothing. `--list` and
//! `--list-modules` refuse filters and selections, and any other flag
//! is an error.
//!
//! Counterexamples are announced on stderr as they are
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

/// The name under which `--list` lists the whole run, as one test.
const RUN_NAME: &str = "minigun";

/// The settings a command line gives.
#[derive(Debug, Default, PartialEq)]
struct Settings {
    time_budget: Duration,
    seed: Option<u64>,
    /// `--modules`: the modules to run, all when empty.
    modules: Vec<String>,
    /// `--select` patterns and, unless `exact`, the positional filters.
    select: Vec<String>,
    /// With `--exact`, the positional filters: whole descriptions, or
    /// [`RUN_NAME`].
    exact: Vec<String>,
    /// `--skip` filters: properties whose descriptions contain one, or
    /// with `--exact` equal one, are not run.
    skip: Vec<String>,
    /// `--exact` was given.
    exact_mode: bool,
    /// `--ignored`: run only the ignored properties, of which there are
    /// none.
    ignored: bool,
}

/// The harness's usage, printed for `--help` and after an argument
/// error.
const USAGE: &str = "\
Usage: <test binary> [OPTIONS] [FILTER...]

A FILTER selects the properties whose descriptions contain it, as
--select does.

Options:
  -t, --time-budget SECONDS  the run's time budget, shared equally by its
                             properties
  -s, --seed SEED            the run seed, a u64; drawn fresh when omitted
  -m, --modules NAME         run only this module; repeatable
  -k, --select PATTERN       run only the properties whose descriptions
                             contain PATTERN; repeatable
  -l, --list-modules         list the modules and exit
  -h, --help                 print this help

Accepted for libtest compatibility: --skip FILTER, --exact, --list,
--format pretty|terse and -q/--quiet (the listing's format), --ignored,
--include-ignored, --nocapture, --show-output, --test-threads N,
--color auto|always|never. Options end at --.";

/// What parsing a command line gave: settings to run with, a request
/// for help, or an error.
#[derive(Debug, PartialEq)]
enum Parsed {
    Run(Settings),
    Help,
    /// `--list`: list the run as one test, or with `ignored` nothing.
    List {
        ignored: bool,
        terse: bool,
    },
    /// `--list-modules`.
    ListModules,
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
    let mut settings = Settings::default();
    let mut filters = Vec::new();
    let (mut list, mut list_modules, mut terse, mut include_ignored) =
        (false, false, false, false);
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        // As libtest's, options end at `--`; what follows is filters.
        if arg == "--" {
            filters.extend(args.by_ref());
            break;
        }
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
            "-t" | "--time-budget" => {
                let text = value("--time-budget")?;
                budget_text.clone_from(&text);
                time_budget = text.parse().map_err(|_| {
                    format!("--time-budget expects a number of seconds, got '{text}'")
                })?;
            }
            "-s" | "--seed" => {
                let text = value("--seed")?;
                settings.seed = Some(text.parse().map_err(|_| {
                    format!("--seed expects an unsigned 64-bit integer, got '{text}'")
                })?);
            }
            "-m" | "--modules" => settings.modules.push(value("--modules")?),
            "-k" | "--select" => settings.select.push(value("--select")?),
            "--skip" => settings.skip.push(value("--skip")?),
            "--format" | "--color" | "--test-threads" => {
                let text = value(&flag)?;
                if let Some(format) = libtest_value(&flag, &text)? {
                    terse = format;
                }
            }
            // The flags without a value refuse one rather than drop it.
            _ if attached.is_some() => {
                return Err(format!("unrecognized argument '{arg}'"));
            }
            "-h" | "--help" => return Ok(Parsed::Help),
            "-l" | "--list-modules" => list_modules = true,
            "--list" => list = true,
            "--exact" => settings.exact_mode = true,
            "--ignored" => settings.ignored = true,
            "--include-ignored" => include_ignored = true,
            // As libtest's, an alias of the terse format.
            "-q" | "--quiet" => terse = true,
            "--nocapture" | "--show-output" => {}
            _ if arg == "-" || !arg.starts_with('-') => filters.push(arg),
            _ => return Err(format!("unrecognized argument '{arg}'")),
        }
    }
    let listing = if list_modules {
        Some("--list-modules")
    } else {
        list.then_some("--list")
    };
    check_combination(&settings, &filters, listing, include_ignored)?;
    settings.time_budget = budget(time_budget, &budget_text)?;
    if settings.exact_mode {
        settings.exact = filters;
    } else {
        settings.select.extend(filters);
    }
    Ok(if list_modules {
        Parsed::ListModules
    } else if list {
        Parsed::List {
            ignored: settings.ignored,
            terse,
        }
    } else {
        Parsed::Run(settings)
    })
}

/// Refuse combinations of flags that contradict each other, or that
/// would select every property silently. `listing` is the listing flag
/// given, if any.
fn check_combination(
    settings: &Settings,
    filters: &[String],
    listing: Option<&str>,
    include_ignored: bool,
) -> Result<(), String> {
    if settings.ignored && include_ignored {
        return Err("--ignored and --include-ignored cannot be given together"
            .to_string());
    }
    let patterns = settings.select.iter().chain(filters).chain(&settings.skip);
    if patterns.into_iter().any(String::is_empty) {
        return Err("an empty pattern or filter would select every property"
            .to_string());
    }
    let selecting = !(filters.is_empty()
        && settings.select.is_empty()
        && settings.skip.is_empty()
        && settings.modules.is_empty());
    match listing {
        Some(flag) if selecting => Err(format!(
            "{flag} lists everything: it takes no filter, --modules, \
             --select or --skip"
        )),
        _ => Ok(()),
    }
}

/// Check the value of a libtest flag that takes one: for `--format`,
/// whether the listing is terse.
fn libtest_value(flag: &str, text: &str) -> Result<Option<bool>, String> {
    let expected = match flag {
        "--format" => match text {
            "pretty" => return Ok(Some(false)),
            "terse" => return Ok(Some(true)),
            _ => "pretty or terse",
        },
        "--color" if matches!(text, "auto" | "always" | "never") => {
            return Ok(None);
        }
        "--color" => "auto, always or never",
        _ if text.parse::<usize>().is_ok_and(|threads| threads > 0) => {
            return Ok(None);
        }
        _ => "a positive integer",
    };
    Err(format!("{flag} expects {expected}, got '{text}'"))
}

/// The time budget of `seconds`, given as `text`.
fn budget(seconds: f64, text: &str) -> Result<Duration, String> {
    let positive = || {
        format!(
            "--time-budget must be a positive number of seconds, got {text}"
        )
    };
    if !(seconds.is_finite() && seconds > 0.0) {
        return Err(positive());
    }
    let budget = Duration::try_from_secs_f64(seconds)
        .map_err(|_| format!("--time-budget is too long, got {text}"))?;
    // A budget below a nanosecond rounds to zero.
    if budget.is_zero() {
        return Err(positive());
    }
    Ok(budget)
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

/// A counterexample's arguments as `name = value` lines, a value of
/// several lines indented below its name, as minigun-py's
/// `format_arguments`; the arguments as one value when the property does
/// not name them.
#[must_use]
pub fn format_arguments(example: &CounterExample) -> String {
    if example.arguments.is_empty() {
        return example.args.clone();
    }
    example
        .arguments
        .iter()
        .map(|argument| match &argument.pretty {
            Some(pretty) => format!("{} =\n{}", argument.name, indent(pretty)),
            None => format!("{} = {}", argument.name, argument.value),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// One paragraph announcing a counterexample found, before shrinking.
fn describe_found(desc: &str, example: &CounterExample) -> String {
    format!(
        "A test case of \"{desc}\" {} on attempt {}; shrinking the counter \
         example:\n{}",
        describe_failure_kind(&example.failure),
        example.attempt + 1,
        format_arguments(example)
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
                outcome.desc,
                format_arguments(example)
            ),
            failure => format!(
                "A test case of \"{}\" {}\n{}",
                outcome.desc,
                describe_failure_kind(failure),
                format_arguments(example)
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
/// Every selected property is evaluated, in order, with an equal
/// share of the budget. A module whose specification panics is reported
/// as broken and fails the run; so do duplicate descriptions, before any
/// property runs. Argument errors exit with code 2.
pub fn main(modules: &[Module], default_budget: f64) -> ExitCode {
    match parse(std::env::args().skip(1), default_budget) {
        Ok(Parsed::Help) => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        Ok(Parsed::List { ignored, terse }) => {
            print!("{}", list(ignored, terse));
            ExitCode::SUCCESS
        }
        Ok(Parsed::ListModules) => exit_code(list_modules(modules)),
        Ok(Parsed::Run(settings)) => exit_code(run(modules, &settings)),
        Err(message) => {
            eprintln!("error: {message}\n\n{USAGE}");
            ExitCode::from(2)
        }
    }
}

/// The exit code of a run that held or not.
fn exit_code(holds: bool) -> ExitCode {
    if holds {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// `--list`: the whole run as the one test [`RUN_NAME`], as libtest lists
/// tests; nothing with `--ignored`, since no property is ignored.
fn list(ignored: bool, terse: bool) -> String {
    let tests = usize::from(!ignored);
    let mut text = String::new();
    if tests == 1 {
        let _ = writeln!(text, "{RUN_NAME}: test");
    }
    if !terse {
        if tests == 1 {
            text.push('\n');
        }
        let _ =
            writeln!(text, "{}, 0 benchmarks", plural(tests, "test", "tests"));
    }
    text
}

/// `--list-modules`: the modules by name, and those whose `spec()`
/// panics; whether none does.
fn list_modules(modules: &[Module]) -> bool {
    let mut built = build(modules);
    built.sort_by_key(|(name, _)| *name);
    if built.is_empty() {
        println!("No test modules.");
    }
    if built.iter().any(|(_, spec)| spec.is_ok()) {
        println!("Test modules:");
        for (name, _) in built.iter().filter(|(_, spec)| spec.is_ok()) {
            println!("  - {name}");
        }
    }
    let broken: Vec<_> = built
        .iter()
        .filter_map(|(name, spec)| Some((name, spec.as_ref().err()?)))
        .collect();
    if !broken.is_empty() {
        println!("Broken test modules:");
        for (name, message) in &broken {
            println!("  - {name}: its spec() panicked: {message}");
        }
    }
    broken.is_empty()
}

/// Errors that stop a run before it starts, and a note after them.
type Refusal = (Vec<String>, Option<String>);

/// The modules `--modules` names, in the order named and each once, or
/// all; errors naming the unknown names, noting the modules there are.
fn select_modules(
    modules: &[Module],
    names: &[String],
) -> Result<Vec<Module>, Refusal> {
    if names.is_empty() {
        return Ok(modules.to_vec());
    }
    let find = |name: &str| modules.iter().find(|(known, _)| *known == name);
    let unknown: Vec<String> = names
        .iter()
        .filter(|name| find(name).is_none())
        .map(|name| format!("Module '{name}' not found."))
        .collect();
    if !unknown.is_empty() {
        let mut available: Vec<&str> =
            modules.iter().map(|(name, _)| *name).collect();
        available.sort_unstable();
        return Err((
            unknown,
            Some(format!("Available modules: {}", available.join(", "))),
        ));
    }
    let mut selected: Vec<Module> = Vec::new();
    for name in names {
        let module = *find(name).expect("every name is known");
        if !selected.iter().any(|(known, _)| *known == module.0) {
            selected.push(module);
        }
    }
    Ok(selected)
}

/// The specifications pruned to the properties the settings' patterns
/// and exact filters select, less those its `--skip` filters skip,
/// without modules none of whose properties is kept. Without patterns
/// and filters, or with the exact filter [`RUN_NAME`], every property is
/// selected. An error names the patterns and filters that match no
/// property; a `--skip` filter that matches none skips nothing, as
/// libtest's.
fn select_properties<'a>(
    specs: Vec<(&'a str, Spec)>,
    settings: &Settings,
) -> Result<Vec<(&'a str, Spec)>, Vec<String>> {
    let (patterns, exact) = (&settings.select, &settings.exact);
    let whole = exact.iter().any(|filter| filter == RUN_NAME);
    let names: Vec<&String> =
        exact.iter().filter(|filter| *filter != RUN_NAME).collect();
    let skipped = |prop: &Prop| {
        settings.skip.iter().any(|skip| {
            if settings.exact_mode {
                prop.desc() == skip.as_str()
            } else {
                prop.desc().contains(skip.as_str())
            }
        })
    };
    let prune = |specs: Vec<(&'a str, Spec)>, keep: &dyn Fn(&Prop) -> bool| {
        specs
            .into_iter()
            .filter_map(|(name, spec)| {
                Some((name, specify::select(&spec, &|prop| keep(prop))?))
            })
            .collect()
    };
    if patterns.is_empty() && names.is_empty() {
        return Ok(prune(specs, &|prop| !skipped(prop)));
    }
    let descs: Vec<&str> = specs
        .iter()
        .flat_map(|(_, spec)| specify::collect(spec))
        .map(Prop::desc)
        .collect();
    let mut errors = Vec::new();
    let quoted = |unmatched: Vec<&String>| {
        unmatched
            .iter()
            .map(|text| format!("'{text}'"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let uncontained: Vec<&String> = patterns
        .iter()
        .filter(|pattern| !descs.iter().any(|desc| desc.contains(*pattern)))
        .collect();
    if !uncontained.is_empty() {
        errors.push(format!(
            "No property description contains {}",
            quoted(uncontained)
        ));
    }
    let unnamed: Vec<&String> = names
        .iter()
        .copied()
        .filter(|name| !descs.contains(&name.as_str()))
        .collect();
    if !unnamed.is_empty() {
        errors.push(format!("No property description is {}", quoted(unnamed)));
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    let selected = |prop: &Prop| {
        whole
            || patterns
                .iter()
                .any(|pattern| prop.desc().contains(pattern.as_str()))
            || names.iter().any(|name| prop.desc() == name.as_str())
    };
    Ok(prune(specs, &|prop| selected(prop) && !skipped(prop)))
}

/// Print errors that stop a run before it starts, a note, and the
/// verdict.
fn refuse((errors, note): Refusal) -> bool {
    for error in errors {
        println!("ERROR {error}");
    }
    if let Some(note) = note {
        println!("{note}");
    }
    println!("Tests: FAIL");
    false
}

/// Run `modules` with `settings`; whether every module holds.
fn run(modules: &[Module], settings: &Settings) -> bool {
    let seed = settings.seed.unwrap_or_else(fresh_seed);
    let modules = match select_modules(modules, &settings.modules) {
        Ok(modules) => modules,
        Err(refusal) => return refuse(refusal),
    };
    let built = build(&modules);
    let broken: Vec<(&str, &String)> = built
        .iter()
        .filter_map(|(name, spec)| Some((*name, spec.as_ref().err()?)))
        .collect();
    let specs: Vec<(&str, Spec)> = built
        .iter()
        .filter_map(|(name, spec)| Some((*name, spec.as_ref().ok()?.clone())))
        .collect();
    let report_broken = || {
        for (name, message) in &broken {
            println!("BROKEN [{name}] its spec() panicked: {message}");
        }
    };
    let all: Vec<Spec> = specs.iter().map(|(_, spec)| spec.clone()).collect();
    if let Err(error) = check_run_unique(&all) {
        report_broken();
        return refuse((vec![error.to_string()], None));
    }
    let specs = match select_properties(specs, settings) {
        Ok(specs) => specs,
        Err(errors) => {
            report_broken();
            return refuse((errors, None));
        }
    };
    if settings.ignored {
        // A broken module fails the run whatever runs.
        report_broken();
        println!("minigun: no property is ignored, so --ignored runs none");
        return verdict(broken.is_empty(), seed);
    }
    let props: Vec<Prop> = specs
        .iter()
        .flat_map(|(_, spec)| specify::collect(spec).into_iter().cloned())
        .collect();
    println!(
        "minigun: seed {seed}, time budget {:.1}s, {} in {}",
        settings.time_budget.as_secs_f64(),
        plural(props.len(), "property", "properties"),
        plural(specs.len() + broken.len(), "module", "modules"),
    );
    report_broken();
    let broken = broken.len();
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
        Module, Parsed, Settings, describe_outcome, format_distribution, parse,
        select_modules, select_properties,
    };
    use crate::search::{Argument, CounterExample, Coverage, Failure};
    use crate::specify::Outcome;
    use crate::specify::{self, Spec};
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
            ..Settings::default()
        });
        assert_eq!(
            parsed(&["--time-budget", "5", "--seed", "42"]),
            Ok(expected)
        );
        let expected = Parsed::Run(Settings {
            time_budget: Duration::from_millis(2500),
            seed: Some(7),
            ..Settings::default()
        });
        assert_eq!(parsed(&["-t", "2.5", "-s", "7"]), Ok(expected));
        let expected = Parsed::Run(Settings {
            time_budget: Duration::from_secs(1),
            seed: None,
            ..Settings::default()
        });
        assert_eq!(parsed(&["--time-budget=1"]), Ok(expected));
        assert_eq!(
            parsed(&[]),
            Ok(Parsed::Run(Settings {
                time_budget: Duration::from_secs(30),
                ..Settings::default()
            }))
        );
        assert_eq!(parsed(&["--help"]), Ok(Parsed::Help));
    }

    #[test]
    fn selection_flags_and_filters_are_parsed() {
        let run = |args: &[&str]| match parsed(args) {
            Ok(Parsed::Run(settings)) => settings,
            other => panic!("expected a run, got {other:?}"),
        };
        let settings = run(&[
            "-m",
            "a",
            "--modules=b",
            "-k",
            "x",
            "sort",
            "--select",
            "y",
        ]);
        assert_eq!(settings.modules, ["a", "b"]);
        assert_eq!(settings.select, ["x", "y", "sort"]);
        assert_eq!(settings.exact, Vec::<String>::new());
        let settings = run(&["minigun", "--nocapture", "--exact", "-k", "x"]);
        assert_eq!(settings.select, ["x"]);
        assert_eq!(settings.exact, ["minigun"]);
        // The libtest flags that change nothing.
        let settings = run(&[
            "--nocapture",
            "--show-output",
            "--include-ignored",
            "-q",
            "--quiet",
            "--test-threads",
            "4",
            "--color=never",
            "--format",
            "pretty",
        ]);
        assert_eq!(
            settings,
            Settings {
                time_budget: Duration::from_secs(30),
                ..Settings::default()
            }
        );
        assert!(run(&["--ignored"]).ignored);
        // Options end at --; a lone - is a filter.
        let settings = run(&["-k", "a", "--", "-m", "--seed", "-"]);
        assert_eq!(settings.select, ["a", "-m", "--seed", "-"]);
        assert_eq!(run(&["-"]).select, ["-"]);
        // -q is libtest's alias of the terse format.
        assert_eq!(
            parsed(&["--list", "-q"]),
            Ok(Parsed::List {
                ignored: false,
                terse: true
            })
        );
        assert_eq!(
            parsed(&["--list", "--format", "terse"]),
            Ok(Parsed::List {
                ignored: false,
                terse: true
            })
        );
        assert_eq!(
            parsed(&["--format=terse", "--ignored", "--list"]),
            Ok(Parsed::List {
                ignored: true,
                terse: true
            })
        );
        assert_eq!(
            parsed(&["--list"]),
            Ok(Parsed::List {
                ignored: false,
                terse: false
            })
        );
        assert_eq!(parsed(&["-l", "--list"]), Ok(Parsed::ListModules));
        assert_eq!(parsed(&["--list-modules"]), Ok(Parsed::ListModules));
    }

    fn spec_a() -> Spec {
        crate::conj![
            crate::prop("sorts a list", crate::generate::bools(), |_| true),
            crate::neg(crate::prop(
                "reverses",
                crate::generate::bools(),
                |_| false
            )),
        ]
    }

    fn spec_b() -> Spec {
        crate::prop("sorts a map", crate::generate::bools(), |_| true).into()
    }

    const MODULES: [Module; 2] = [("a", spec_a), ("b", spec_b)];

    #[test]
    fn modules_are_selected_by_name() {
        let names = |selected: Vec<Module>| -> Vec<&str> {
            selected.into_iter().map(|(name, _)| name).collect()
        };
        assert_eq!(names(select_modules(&MODULES, &[]).unwrap()), ["a", "b"]);
        let given = ["b".to_string(), "a".to_string(), "b".to_string()];
        assert_eq!(
            names(select_modules(&MODULES, &given).unwrap()),
            ["b", "a"]
        );
        let given = ["c".to_string(), "a".to_string(), "d".to_string()];
        assert_eq!(
            select_modules(&MODULES, &given).err().unwrap(),
            (
                vec![
                    "Module 'c' not found.".to_string(),
                    "Module 'd' not found.".to_string()
                ],
                Some("Available modules: a, b".to_string())
            )
        );
    }

    /// The selection the arguments make from modules a and b, each module
    /// as `name: desc, desc`.
    fn selected(args: &[&str]) -> Result<Vec<String>, Vec<String>> {
        let Ok(Parsed::Run(settings)) = parsed(args) else {
            panic!("expected a run from {args:?}");
        };
        let modules = select_modules(&MODULES, &settings.modules)
            .map_err(|(errors, _)| errors)?;
        let specs =
            modules.iter().map(|&(name, spec)| (name, spec())).collect();
        select_properties(specs, &settings).map(|specs| {
            specs
                .iter()
                .map(|(name, spec)| {
                    let descs: Vec<String> = specify::leaves(spec)
                        .iter()
                        .map(|(prop, negated)| {
                            let neg = if *negated { "not " } else { "" };
                            format!("{neg}{}", prop.desc())
                        })
                        .collect();
                    format!("{name}: {}", descs.join(", "))
                })
                .collect()
        })
    }

    #[test]
    fn properties_are_selected_by_pattern_and_exact_filter() {
        let everything = ["a: sorts a list, not reverses", "b: sorts a map"];
        assert_eq!(selected(&[]).unwrap(), everything);
        assert_eq!(selected(&["--exact", "minigun"]).unwrap(), everything);
        assert_eq!(
            selected(&["sorts"]).unwrap(),
            ["a: sorts a list", "b: sorts a map"]
        );
        // A negation is kept around the property it selects.
        assert_eq!(selected(&["-k", "rev"]).unwrap(), ["a: not reverses"]);
        assert_eq!(
            selected(&["--exact", "-k", "map", "reverses"]).unwrap(),
            ["a: not reverses", "b: sorts a map"]
        );
        // With the whole run named, -k adds nothing.
        assert_eq!(
            selected(&["--exact", "minigun", "-k", "map"]).unwrap(),
            everything
        );
        assert_eq!(
            selected(&["sort", "x", "y"]).unwrap_err(),
            ["No property description contains 'x', 'y'"]
        );
        assert_eq!(
            selected(&["--exact", "sorts", "minigun"]).unwrap_err(),
            ["No property description is 'sorts'"]
        );
        assert_eq!(
            selected(&["-k", "x", "--exact", "sorts"]).unwrap_err(),
            [
                "No property description contains 'x'",
                "No property description is 'sorts'"
            ]
        );
        // Patterns match only the modules selected.
        assert_eq!(
            selected(&["-m", "b", "-k", "list"]).unwrap_err(),
            ["No property description contains 'list'"]
        );
        assert_eq!(
            selected(&["-m", "b", "-m", "a", "-k", "sorts"]).unwrap(),
            ["b: sorts a map", "a: sorts a list"]
        );
    }

    #[test]
    fn skipped_properties_are_left_out() {
        assert_eq!(
            selected(&["--skip", "sorts"]).unwrap(),
            ["a: not reverses"]
        );
        assert_eq!(
            selected(&["--skip", "map", "sorts"]).unwrap(),
            ["a: sorts a list"]
        );
        // Under --exact a skip names a whole description.
        assert_eq!(
            selected(&["--exact", "--skip", "sorts"]).unwrap(),
            ["a: sorts a list, not reverses", "b: sorts a map"]
        );
        assert_eq!(
            selected(&["--exact", "--skip", "sorts a map"]).unwrap(),
            ["a: sorts a list, not reverses"]
        );
        // Skipping nothing is not an error.
        assert_eq!(selected(&["--skip", "x"]).unwrap().len(), 2);
    }

    #[test]
    fn the_run_lists_as_one_test() {
        assert_eq!(super::list(false, true), "minigun: test\n");
        assert_eq!(super::list(true, true), "");
        assert_eq!(
            super::list(false, false),
            "minigun: test\n\n1 test, 0 benchmarks\n"
        );
        assert_eq!(super::list(true, false), "0 tests, 0 benchmarks\n");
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
            (&["--sort"][..], "unrecognized argument '--sort'"),
            (
                &["--nocapture=yes"][..],
                "unrecognized argument '--nocapture=yes'",
            ),
            (
                &["--format", "json"][..],
                "--format expects pretty or terse, got 'json'",
            ),
            (
                &["--color", "red"][..],
                "--color expects auto, always or never, got 'red'",
            ),
            (
                &["--test-threads", "0"][..],
                "--test-threads expects a positive integer, got '0'",
            ),
            (&["-m"][..], "--modules requires a value"),
            (
                &["--ignored=false"][..],
                "unrecognized argument '--ignored=false'",
            ),
            (&["--list=no"][..], "unrecognized argument '--list=no'"),
            (&["--exact=x"][..], "unrecognized argument '--exact=x'"),
            (&["--help=1"][..], "unrecognized argument '--help=1'"),
            (
                &["--ignored", "--include-ignored"][..],
                "--ignored and --include-ignored cannot be given together",
            ),
            (
                &["--select="][..],
                "an empty pattern or filter would select every property",
            ),
            (
                &["--", ""][..],
                "an empty pattern or filter would select every property",
            ),
            (
                &["--list", "sort"][..],
                "--list lists everything: it takes no filter, --modules, \
                 --select or --skip",
            ),
            (
                &["-l", "-m", "a"][..],
                "--list-modules lists everything: it takes no filter, \
                 --modules, --select or --skip",
            ),
            (&["-k"][..], "--select requires a value"),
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
                arguments: Vec::new(),
                attempt: 0,
                failure,
                shrinks: 2,
                minimal,
                path: vec![],
                path_arguments: vec![],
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
    fn named_arguments_are_written_as_minigun_py_writes_them() {
        let example = CounterExample {
            args: "(3, [1, 2])".into(),
            arguments: vec![
                Argument {
                    name: "x".into(),
                    value: "3".into(),
                    pretty: None,
                },
                Argument {
                    name: "xs".into(),
                    value: "[1, 2]".into(),
                    pretty: Some("[\n    1,\n    2,\n]".into()),
                },
            ],
            attempt: 0,
            failure: Failure::False,
            shrinks: 0,
            minimal: true,
            path: vec![],
            path_arguments: vec![],
        };
        assert_eq!(
            super::format_arguments(&example),
            "x = 3\nxs =\n  [\n      1,\n      2,\n  ]"
        );
        let unnamed = CounterExample {
            arguments: Vec::new(),
            ..example
        };
        assert_eq!(super::format_arguments(&unnamed), "(3, [1, 2])");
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
