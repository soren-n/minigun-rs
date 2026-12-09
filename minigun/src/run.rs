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
//! - `-o`, `--output MODE`: the report, `rich` (the default), `quiet`
//!   or `json` (see [`report`](crate::report));
//! - `--verbose`: show each failure's shrink path, the arguments
//!   first found and what each accepted shrink step changed (in the JSON
//!   report, a `path` of every step's arguments);
//! - `-j`, `--jobs N|auto`: evaluate N properties at once, or one per
//!   CPU; one by default. The time budget is worker time: the run still
//!   ends when it runs out, and each property's share grows with the
//!   jobs. Properties run on worker threads, `minigun worker 1` and
//!   on, each of which builds a module's specification by calling the
//!   module's function the first time it needs it (within the time of
//!   the property it needs it for), so `spec()` must build the same
//!   specification each time. `auto` is
//!   [`std::thread::available_parallelism`], which respects CPU affinity
//!   and quotas. Reports keep the order of a sequential run, but what
//!   laws print themselves interleaves with it in no fixed order;
//! - `-e`, `--examples COUNT`: show the arguments of each selected
//!   property's first COUNT attempts, the ones a run with the same seed
//!   tests it with ([`first_arguments`](crate::specify::first_arguments)),
//!   without evaluating any law, as text or, under `-o json`, a JSON
//!   document; `--time-budget`, `--jobs`, `--regressions`, `--verbose`,
//!   `--worker-mode`, `--attempt-timeout`, `--footprints`, `--since` and
//!   `--changed` are refused with it, as they are about running tests;
//! - `-r`, `--regressions DIR`: replay the counterexamples recorded in
//!   `DIR/<module>.json` (see [`regressions`])
//!   before each property's own attempts, and record the counterexample
//!   of every new failure there, as each property's outcome is
//!   reported. Each module run has its file read and checked against
//!   all its properties, selected or not, before any runs; one that
//!   cannot be read, or records a property its module does not define,
//!   fails the run, as does a `.json` file in `DIR` named after no
//!   module the target declares, whether `-m` runs it or not (a module
//!   renamed or removed), so each test target needs its own directory
//!   and `check_with`'s files belong elsewhere. A file that cannot be
//!   written is reported as an `ERROR` before the verdict;
//! - `--worker-mode threads|processes`: evaluate properties on worker
//!   threads (the default) or in freshly spawned worker processes.
//!   Process mode catches and shrinks process-ending failures (`abort`,
//!   stack overflow, `exit`, FFI segfaults), isolates process-global
//!   state between properties, and captures law `stdout`/`stderr`
//!   (suppressed on pass even under `--nocapture`, tail-capped at
//!   16 KiB and shown on failure in the rich and quiet reports only,
//!   omitted from the JSON report). Overrides `processes = true` in
//!   [`main!`](crate::main!) so `--worker-mode threads` can be used
//!   with a debugger; refused with `--examples`;
//! - `--attempt-timeout SECONDS`: kill and shrink an evaluation that
//!   runs longer than `SECONDS` (a positive finite number) in process
//!   mode. Strictly opt-in: refused without process mode and refused
//!   with `--examples`. Overrides `attempt_timeout` in
//!   [`main!`](crate::main!);
//! - `-f`, `--footprints FILE`: record per-property covered project files
//!   in `FILE` (see [`footprint`]) using process mode, `-C
//!   instrument-coverage` and rustup's `llvm-tools` component. Defaults
//!   `--worker-mode` to `processes` unless `--worker-mode threads` is
//!   explicitly passed with `--since`/`--changed` (read-only selection);
//!   refused with `--examples`, `--list` and `--list-modules`;
//! - `--since REF`: run only properties reached by git changes since the
//!   merge base of `REF` and `HEAD` (see [`changes`]). Mutually exclusive
//!   with `--changed`; requires `--footprints`;
//! - `--changed PATH`: run only properties reached by `PATH` (repeatable;
//!   `-` reads paths from stdin). Mutually exclusive with `--since`;
//!   requires `--footprints`;
//! - `-l`, `--list-modules`: list the modules and exit;
//! - `-v`, `--version`: print minigun's version, `Minigun X.Y.Z`, as
//!   minigun-py's, and exit.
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
//! - `--nocapture` (or `--no-capture`), `--show-output` and
//!   `--include-ignored` change
//!   nothing, and `--test-threads N` (a positive integer) neither;
//! - `--color auto|always|never` colours the rich report: `auto`, the
//!   default, when stdout is a terminal and `NO_COLOR` is unset or
//!   empty;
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
//! Counterexamples are announced as they are found, before they are
//! shrunk. The rich report shows each property's progress as it runs,
//! and its last line is the verdict, `Tests: PASS` or `Tests: FAIL`. The
//! exit code follows the verdict in every report. Errors that stop a run
//! before it starts are printed as text whatever the report.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::io::BufRead as _;
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::budget::{PropertyPlan, TimeBudget, baseline_attempts, plan};
use crate::changes;
use crate::fixture;
use crate::footprint::{self, Footprint};
use crate::parallel;
use crate::process::{self, FootprintRecorder, ProcessSummary};
use crate::regressions::{self, Regression, RegressionsError};
use crate::report::{
    ChangesReport, Color, ModuleReport, Output, Painter, Report,
    arguments_text, describe_changes, describe_found, describe_outcome,
    describe_path, examples_json, examples_text, exception_text,
    format_distribution, indent, short_of_limit,
};
use crate::search::CounterExample;
use crate::specify::{
    self, Allowance, Observer, Outcome, Prop, Recorded, Spec,
    SpecificationError,
};

/// A module of a run: its name and the function that builds its
/// specification.
pub type Module = (&'static str, fn() -> Spec);

/// The name under which `--list` lists the whole run, as one test.
const RUN_NAME: &str = "minigun";

/// How properties are evaluated: in-process worker threads (default) or
/// isolated worker processes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum WorkerMode {
    #[default]
    Threads,
    Processes,
}

impl WorkerMode {
    /// The choice `text` names: `threads` or `processes`.
    fn parse(text: &str) -> Option<WorkerMode> {
        match text {
            "threads" => Some(WorkerMode::Threads),
            "processes" => Some(WorkerMode::Processes),
            _ => None,
        }
    }
}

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
    /// `--output`: the report.
    output: Output,
    /// `--color`: when the rich report is coloured.
    color: Color,
    /// `--jobs`: how many properties run at once; one when `None`.
    jobs: Option<usize>,
    /// `--verbose`: failures show their shrink paths.
    verbose: bool,
    /// `--examples`: show the arguments of each property's first attempts
    /// instead of running.
    examples: Option<usize>,
    /// `--regressions`: the directory of the modules' regressions files.
    regressions: Option<PathBuf>,
    /// `--worker-mode`: explicit CLI override; `None` defers to `MainOptions`.
    worker_mode: Option<WorkerMode>,
    /// `--attempt-timeout`: per-attempt timeout in process mode.
    attempt_timeout: Option<Duration>,
    /// `--footprints`: JSON file recording which project files each property
    /// runs.
    footprints: Option<PathBuf>,
    /// `--since`: git reference for change-based selection.
    since: Option<String>,
    /// `--changed`: explicitly listed changed file paths (`-` reads stdin).
    changed: Option<Vec<String>>,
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
  -o, --output MODE          the report: rich (the default), quiet or json
      --verbose              show each counterexample's shrink path
  -e, --examples COUNT       show the arguments of each property's first
                             COUNT attempts with the seed, run nothing
  -j, --jobs N|auto          run N properties at once, or one per CPU
                             (default 1); the budget is worker time
  -r, --regressions DIR      replay the counterexamples recorded in
                             DIR/<module>.json before each property's
                             own attempts, and record every new failure
                             there; keep DIR in version control
      --worker-mode MODE     where properties run: threads (the default)
                             or processes (catches aborts/crashes and
                             captures output)
      --attempt-timeout SEC  kill and shrink an evaluation after SEC
                             seconds (requires --worker-mode processes)
  -f, --footprints FILE      record per-property project file footprints in
                             FILE (requires -C instrument-coverage and
                             rustup's llvm-tools component)
      --since REF            run only properties reached by git changes
                             since REF (requires --footprints)
      --changed PATH         run only properties reached by PATH (repeatable;
                             '-' reads paths from stdin; requires --footprints)
  -l, --list-modules         list the modules and exit
  -v, --version              print minigun's version and exit
  -h, --help                 print this help

Accepted for libtest compatibility: --skip FILTER, --exact, --list,
--format pretty|terse and -q/--quiet (the listing's format), --ignored,
--include-ignored, --nocapture/--no-capture, --show-output,
--test-threads N,
--color auto|always|never (the rich report's colour). Options end at
--.";

/// What parsing a command line gave: settings to run with, a request
/// for help, or an error.
#[derive(Debug, PartialEq)]
enum Parsed {
    Run(Settings),
    Help,
    /// `--version`.
    Version,
    /// `--list`: list the run as one test, or with `ignored` nothing.
    List {
        ignored: bool,
        terse: bool,
    },
    /// `--list-modules`.
    ListModules,
    /// `--examples COUNT`: show the arguments of each selected property's
    /// first `count` attempts.
    Examples {
        count: usize,
        settings: Settings,
    },
}

/// Parse the harness's arguments, `default_budget` seconds unless
/// `--time-budget` overrides it.
#[allow(clippy::too_many_lines)]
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
    let mut budget_given = false;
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
                budget_given = true;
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
            "-r" | "--regressions" => {
                let text = value("--regressions")?;
                if text.is_empty() {
                    return Err(
                        "--regressions expects a directory, got ''".to_string()
                    );
                }
                settings.regressions = Some(PathBuf::from(text));
            }
            "-f" | "--footprints" => {
                let text = value("--footprints")?;
                if text.is_empty() {
                    return Err(
                        "--footprints expects a file path, got ''".to_string()
                    );
                }
                settings.footprints = Some(PathBuf::from(text));
            }
            "--since" => {
                let text = value("--since")?;
                if text.is_empty() {
                    return Err(
                        "--since expects a git reference, got ''".to_string()
                    );
                }
                settings.since = Some(text);
            }
            "--changed" => {
                let text = value("--changed")?;
                if text.is_empty() {
                    return Err(
                        "--changed expects a file path, got ''".to_string()
                    );
                }
                settings.changed.get_or_insert_with(Vec::new).push(text);
            }
            "-o" | "--output" | "-j" | "--jobs" | "-e" | "--examples"
            | "--color" | "--worker-mode" | "--attempt-timeout" => {
                let name = match flag.as_str() {
                    "-o" => "--output",
                    "-j" => "--jobs",
                    "-e" => "--examples",
                    long => long,
                };
                report_flag(&mut settings, name, &value(name)?)?;
            }
            "--format" | "--test-threads" => {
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
            "-v" | "--version" => return Ok(Parsed::Version),
            "-l" | "--list-modules" => list_modules = true,
            "--verbose" => settings.verbose = true,
            "--list" => list = true,
            "--exact" => settings.exact_mode = true,
            "--ignored" => settings.ignored = true,
            "--include-ignored" => include_ignored = true,
            // As libtest's, an alias of the terse format.
            "-q" | "--quiet" => terse = true,
            // libtest's own help spells it --no-capture; cargo and
            // cargo-nextest pass --nocapture.
            "--nocapture" | "--no-capture" | "--show-output" => {}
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
    request(settings, listing, terse, budget_given)
}

/// What a command line asks for, given its settings, the listing flag
/// given (if any), whether a listing is terse and whether
/// `--time-budget` was given.
fn request(
    settings: Settings,
    listing: Option<&str>,
    terse: bool,
    budget_given: bool,
) -> Result<Parsed, String> {
    Ok(match (listing, settings.examples) {
        (Some("--list-modules"), _) => Parsed::ListModules,
        (Some(_), _) => Parsed::List {
            ignored: settings.ignored,
            terse,
        },
        (None, Some(count)) => {
            check_examples(&settings, budget_given)?;
            Parsed::Examples { count, settings }
        }
        (None, None) => Parsed::Run(settings),
    })
}

/// Refuse the flags of how tests run with `--examples`, as minigun-py
/// does: `--time-budget` (when `budget_given`), `--jobs` other than one,
/// `--regressions`, `--verbose`, `--worker-mode` and `--attempt-timeout`.
fn check_examples(
    settings: &Settings,
    budget_given: bool,
) -> Result<(), String> {
    let conflicting: Vec<&str> = [
        ("--time-budget", budget_given),
        ("--jobs", settings.jobs.is_some_and(|jobs| jobs != 1)),
        ("--regressions", settings.regressions.is_some()),
        ("--verbose", settings.verbose),
        ("--worker-mode", settings.worker_mode.is_some()),
        ("--attempt-timeout", settings.attempt_timeout.is_some()),
        ("--footprints", settings.footprints.is_some()),
        ("--since", settings.since.is_some()),
        ("--changed", settings.changed.is_some()),
    ]
    .into_iter()
    .filter_map(|(flag, given)| given.then_some(flag))
    .collect();
    if conflicting.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "--examples runs no tests and takes no {}",
            conflicting.join(", ")
        ))
    }
}

/// The count `--examples` takes: a positive integer.
fn example_count(text: &str) -> Result<usize, String> {
    text.parse()
        .ok()
        .filter(|&count: &usize| count > 0)
        .ok_or_else(|| {
            format!("--examples expects a positive integer, got '{text}'")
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
    if let (Some(flag), Some(_)) = (listing, settings.examples) {
        return Err(format!("{flag} takes no --examples"));
    }
    if settings.since.is_some() && settings.changed.is_some() {
        return Err(
            "--since and --changed cannot be given together".to_string()
        );
    }
    if (settings.since.is_some() || settings.changed.is_some())
        && settings.footprints.is_none()
    {
        return Err("--since and --changed require --footprints".to_string());
    }
    let patterns = settings.select.iter().chain(filters).chain(&settings.skip);
    if patterns.into_iter().any(String::is_empty) {
        return Err("an empty pattern or filter would select every property"
            .to_string());
    }
    let selecting = !(filters.is_empty()
        && settings.select.is_empty()
        && settings.skip.is_empty()
        && settings.modules.is_empty()
        && settings.footprints.is_none());
    match listing {
        Some(flag) if selecting => Err(format!(
            "{flag} lists everything: it takes no filter, --modules, \
             --select, --skip or --footprints"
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
        _ if text.parse::<usize>().is_ok_and(|threads| threads > 0) => {
            return Ok(None);
        }
        _ => "a positive integer",
    };
    Err(format!("{flag} expects {expected}, got '{text}'"))
}

/// Set the value `text` of `flag`, one of the flags of how a run is
/// evaluated and reported: `--output`, `--jobs`, `--examples`,
/// `--worker-mode`, `--attempt-timeout` or `--color`.
fn report_flag(
    settings: &mut Settings,
    flag: &str,
    text: &str,
) -> Result<(), String> {
    match flag {
        "--output" => {
            settings.output = Output::parse(text).ok_or_else(|| {
                format!("--output expects rich, quiet or json, got '{text}'")
            })?;
        }
        "--jobs" => settings.jobs = Some(jobs(text)?),
        "--examples" => settings.examples = Some(example_count(text)?),
        "--worker-mode" => {
            settings.worker_mode =
                Some(WorkerMode::parse(text).ok_or_else(|| {
                    format!(
                        "--worker-mode expects threads or processes, got '{text}'"
                    )
                })?);
        }
        "--attempt-timeout" => {
            let seconds: f64 = text.parse().map_err(|_| {
                format!(
                    "--attempt-timeout expects a number of seconds, got '{text}'"
                )
            })?;
            settings.attempt_timeout =
                Some(positive_seconds("--attempt-timeout", seconds, text)?);
        }
        _ => {
            settings.color = Color::parse(text).ok_or_else(|| {
                format!("--color expects auto, always or never, got '{text}'")
            })?;
        }
    }
    Ok(())
}

/// The number of jobs `text` gives: a positive count, or `auto`, one
/// per CPU as the system reports them (one when it cannot), as
/// minigun-py's `--jobs`.
fn jobs(text: &str) -> Result<usize, String> {
    if text == "auto" {
        return Ok(std::thread::available_parallelism()
            .map_or(1, std::num::NonZeroUsize::get));
    }
    text.parse()
        .ok()
        .filter(|&jobs: &usize| jobs > 0)
        .ok_or_else(|| {
            format!("--jobs expects a positive integer or auto, got '{text}'")
        })
}

/// Parse a positive finite duration in seconds for `flag`, given as `text`.
fn positive_seconds(
    flag: &str,
    seconds: f64,
    text: &str,
) -> Result<Duration, String> {
    let positive =
        || format!("{flag} must be a positive number of seconds, got {text}");
    if !(seconds.is_finite() && seconds > 0.0) {
        return Err(positive());
    }
    let duration = Duration::try_from_secs_f64(seconds)
        .map_err(|_| format!("{flag} is too long, got {text}"))?;
    // A duration below a nanosecond rounds to zero.
    if duration.is_zero() {
        return Err(positive());
    }
    if Instant::now().checked_add(duration).is_none() {
        return Err(format!("{flag} is too long, got {text}"));
    }
    Ok(duration)
}

/// The time budget of `seconds`, given as `text`.
fn budget(seconds: f64, text: &str) -> Result<Duration, String> {
    positive_seconds("--time-budget", seconds, text)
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

/// The reporting of a run's properties as they run, or a check's.
struct Reporter<'a> {
    /// The module of the properties being reported.
    module: &'a str,
    seed: u64,
    output: Output,
    painter: Painter,
    /// Whether failures show their shrink paths.
    verbose: bool,
    /// The run's plans, for the attempt limits of the rich report.
    plans: &'a [PropertyPlan],
    out: &'a mut Out,
    outcomes: Vec<Outcome>,
}

/// Where a report's stdout goes: stdout, through `print!` so that
/// libtest captures a check's output, or a string, in tests.
enum Out {
    Stdout,
    #[cfg_attr(not(test), allow(dead_code))]
    Captured(String),
}

impl Out {
    /// Write `text` and end the line.
    fn line(&mut self, text: &str) {
        match self {
            Out::Stdout => println!("{text}"),
            Out::Captured(captured) => {
                captured.push_str(text);
                captured.push('\n');
            }
        }
    }

    /// Write `text` without ending the line, and show it now.
    fn part(&mut self, text: &str) {
        match self {
            Out::Stdout => {
                use std::io::Write as _;
                // print! panics on a write error, as println! does; a
                // flush that fails only delays the text to the next line.
                print!("{text}");
                let _ = std::io::stdout().flush();
            }
            Out::Captured(captured) => captured.push_str(text),
        }
    }
}

impl Reporter<'_> {
    /// The property described by `desc` starts.
    fn start(&mut self, desc: &str) {
        if self.output == Output::Rich {
            self.out.part(&self.painter.running(desc));
        }
    }

    /// The property described by `desc` found a counterexample, about to
    /// be shrunk.
    fn found(&mut self, desc: &str, found: &CounterExample) {
        if self.output == Output::Rich {
            self.out.part(&self.painter.found(desc, found));
            return;
        }
        eprintln!("FOUND [{}] {desc} (seed {})", self.module, self.seed);
        eprintln!("{}", indent(&describe_found(desc, found)));
    }

    /// A property's outcome, with optional captured worker output on failure.
    fn outcome_with_output(
        &mut self,
        outcome: &Outcome,
        captured: Option<&str>,
    ) {
        self.outcomes.push(outcome.clone());
        if self.output == Output::Rich {
            let limit = short_of_limit(self.plans, outcome);
            let ended = self.painter.ended(
                outcome,
                limit,
                self.module,
                self.seed,
                self.verbose,
            );
            self.out.line(&ended);
            if let Some(captured) = captured.filter(|_| !outcome.holds) {
                self.out.line(&self.painter.captured(captured));
            }
            return;
        }
        if self.output != Output::Plain {
            return;
        }
        if let Some(distribution) = format_distribution(outcome) {
            self.out.line(&format!(
                "LABELS [{}] {} ({} tested)",
                self.module,
                outcome.desc,
                outcome.evaluations()
            ));
            self.out.line(&indent(&distribution));
        }
        if !outcome.holds {
            self.out
                .line(&format!("FAIL [{}] {}", self.module, outcome.desc));
            self.out.line(&indent(&describe_outcome(outcome)));
            let path = outcome.counter_example.as_ref().and_then(describe_path);
            if let (true, Some(path)) = (self.verbose, path) {
                self.out.line(&indent(&path));
            }
        }
    }

    /// A property's outcome.
    fn outcome(&mut self, outcome: &Outcome) {
        self.outcome_with_output(outcome, None);
    }
}

impl Reporter<'_> {
    /// The new counterexample of the property described by `desc`, which
    /// just ended, was recorded in the regressions file `file`. Quiet and
    /// JSON reports say so at the end.
    fn recorded(&mut self, desc: &str, file: &str) {
        match self.output {
            Output::Rich => self.out.line(&self.painter.recorded(file)),
            Output::Plain => self
                .out
                .line(&format!("RECORDED [{}] {desc} in {file}", self.module)),
            Output::Quiet | Output::Json => {}
        }
    }
}

/// The regressions of a run: what each property replays, and the file a
/// new counterexample of each is recorded in, as minigun-py's
/// `_Regressions`.
struct Regressions {
    seed: u64,
    /// The regressions file of each property by description.
    files: BTreeMap<String, PathBuf>,
    /// The recorded draws of each property by description.
    recorded: BTreeMap<String, Vec<Recorded>>,
    /// Where each property's new counterexample was recorded.
    recorded_in: BTreeMap<String, String>,
    /// Files that could not be written.
    errors: Vec<String>,
}

impl Regressions {
    /// Load the regressions file of each specification of `files`,
    /// refusing one that cannot be read or records a property its
    /// specification does not define.
    fn load<'s>(
        seed: u64,
        files: impl IntoIterator<Item = (&'s Spec, PathBuf)>,
    ) -> Result<Regressions, RegressionsError> {
        let mut kept = Regressions {
            seed,
            files: BTreeMap::new(),
            recorded: BTreeMap::new(),
            recorded_in: BTreeMap::new(),
            errors: Vec::new(),
        };
        for (spec, path) in files {
            let entries = regressions::load(&path)?;
            let props = specify::collect(spec);
            regressions::check_properties(
                &path,
                &entries,
                props.iter().map(|prop| prop.desc()),
            )?;
            for prop in props {
                kept.files.insert(prop.desc().to_string(), path.clone());
            }
            for entry in entries {
                kept.recorded.entry(entry.desc.clone()).or_default().push(
                    Recorded::new(entry.seed, entry.attempt, entry.drawn),
                );
            }
        }
        Ok(kept)
    }

    /// Record the counterexample of `prop`'s reported outcome, when it is
    /// a new one the run drew, and tell `reporter` where.
    ///
    /// # Panics
    ///
    /// When the failing attempt is discarded when drawn again: the
    /// property's generators are not deterministic.
    fn record(
        &mut self,
        prop: &Prop,
        outcome: &Outcome,
        reporter: &mut Reporter<'_>,
    ) {
        let Some(path) = self.files.get(&outcome.desc) else {
            return;
        };
        let Some(example) = &outcome.counter_example else {
            return;
        };
        if outcome.holds || outcome.negated || example.seed.is_some() {
            return;
        }
        // The law may have changed the arguments it was given, so what
        // the attempt drew is drawn again.
        let drawn = prop.drawn_at(self.seed, example.attempt).unwrap_or_else(
            || {
                panic!(
                    "The failing attempt {} of \"{}\" is discarded when drawn \
                 again; its generators are not deterministic",
                    example.attempt, outcome.desc
                )
            },
        );
        let regression = Regression::new(
            outcome.desc.clone(),
            self.seed,
            example.attempt,
            drawn,
            arguments_text(&example.arguments, &example.args),
            exception_text(&example.failure),
        );
        match regressions::record(path, &regression) {
            Ok(true) => {
                let file = path.display().to_string();
                reporter.recorded(&outcome.desc, &file);
                self.recorded_in.insert(outcome.desc.clone(), file);
            }
            Ok(false) => {}
            Err(error) => self.errors.push(error.message().to_string()),
        }
    }
}

/// The observer of a check: its allowances, its reporter, and its
/// regressions with the properties they record.
struct Checker<'a> {
    allowance: &'a mut dyn FnMut(&Prop) -> Allowance,
    reporter: Reporter<'a>,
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

    fn on_start(&mut self, prop: &Prop) {
        self.reporter.start(prop.desc());
    }

    fn on_found(&mut self, prop: &Prop, found: &CounterExample) {
        self.reporter.found(prop.desc(), found);
    }

    fn on_outcome(&mut self, outcome: &Outcome) {
        self.reporter.outcome(outcome);
        if let Some((kept, props)) = &mut self.regressions {
            kept.record(&props[&outcome.desc], outcome, &mut self.reporter);
        }
    }
}

/// The reporting of a run's properties as [`parallel::evaluate`] hands
/// them over, opening and closing their modules in order.
struct RunSink<'a> {
    reporter: Reporter<'a>,
    /// The modules' names, in order.
    names: Vec<&'a str>,
    /// Each entry's module and description.
    entries: Vec<(usize, String)>,
    /// The number of modules opened so far.
    opened: usize,
    modules: Vec<ModuleReport>,
    /// The run's properties by description, to record their failures.
    props: BTreeMap<&'a str, &'a Prop>,
    /// The run's regressions, when it keeps them.
    regressions: Option<Regressions>,
    /// Captured output delivered just before the next `outcome` call.
    pending_captured: Option<String>,
    /// Captured output of failing properties, by description, for Quiet report.
    captured: BTreeMap<String, String>,
}

impl RunSink<'_> {
    /// Close the open module, if any, and open the modules up to
    /// `module`, through any without properties.
    fn enter(&mut self, module: usize) {
        while self.opened <= module {
            self.close();
            let name = self.names[self.opened];
            self.reporter.module = name;
            if self.reporter.output == Output::Rich {
                self.reporter
                    .out
                    .line(&self.reporter.painter.module_start(name));
            }
            self.opened += 1;
        }
    }

    /// Close the open module, if any.
    fn close(&mut self) {
        if self.opened == 0 || self.modules.len() == self.opened {
            return;
        }
        let module = ModuleReport {
            name: self.names[self.opened - 1].to_string(),
            outcomes: std::mem::take(&mut self.reporter.outcomes),
            broken: false,
        };
        if self.reporter.output == Output::Rich {
            self.reporter
                .out
                .line(&self.reporter.painter.module_end(&module));
        }
        self.modules.push(module);
    }
}

impl parallel::Sink for RunSink<'_> {
    fn start(&mut self, entry: usize) {
        self.enter(self.entries[entry].0);
        let desc = self.entries[entry].1.clone();
        self.reporter.start(&desc);
    }

    fn found(&mut self, entry: usize, example: &CounterExample) {
        let desc = self.entries[entry].1.clone();
        self.reporter.found(&desc, example);
    }

    fn captured_output(&mut self, _: usize, output: String) {
        self.pending_captured = Some(output);
    }

    fn outcome(&mut self, _: usize, outcome: Outcome) {
        let captured = self.pending_captured.take();
        self.reporter
            .outcome_with_output(&outcome, captured.as_deref());
        if let Some(text) = captured.filter(|_| !outcome.holds) {
            self.captured.insert(outcome.desc.clone(), text);
        }
        // Recorded here, on the main thread, as each outcome is reported:
        // a file is loaded and saved whole, so workers must not race.
        if let Some(regressions) = &mut self.regressions {
            let prop = self.props[outcome.desc.as_str()];
            regressions.record(prop, &outcome, &mut self.reporter);
        }
    }
}

/// `count` and the noun in its number, as minigun-py's `_plural`.
fn plural(count: usize, noun: &str, nouns: &str) -> String {
    format!("{count} {}", if count == 1 { noun } else { nouns })
}

/// The specification of each module, or the message of the panic that
/// broke it.
fn build(modules: &[Module]) -> Vec<(&'static str, Result<Spec, String>)> {
    modules
        .iter()
        .map(|&(name, spec)| {
            let built = panic::catch_unwind(AssertUnwindSafe(spec))
                .map_err(|payload| crate::search::payload_message(&*payload));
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
    main_with_options(modules, default_budget, &MainOptions::new())
}

/// Options for [`main_with_options`], the harness behind [`main!`](crate::main!).
///
/// Fields may be added in future minor releases: build one with
/// [`MainOptions::new`] and its setters.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct MainOptions {
    /// Default regressions directory (`--regressions` overrides it).
    pub regressions: Option<PathBuf>,
    /// Run each property in an isolated worker process by default.
    pub processes: bool,
    /// Per-attempt timeout in seconds when running in process mode.
    pub attempt_timeout: Option<f64>,
}

impl MainOptions {
    /// Default options: no regressions directory, thread workers, no per-attempt
    /// timeout.
    #[must_use]
    pub fn new() -> MainOptions {
        MainOptions::default()
    }

    /// Default regressions directory for runs (`--regressions` overrides it).
    ///
    /// # Panics
    ///
    /// When `directory` is empty.
    #[must_use]
    pub fn regressions(mut self, directory: impl AsRef<Path>) -> MainOptions {
        let directory = directory.as_ref();
        assert!(
            !directory.as_os_str().is_empty(),
            "main!'s regressions expects a directory, got an empty one"
        );
        self.regressions = Some(directory.to_path_buf());
        self
    }

    /// Whether properties run in isolated worker processes by default.
    #[must_use]
    pub fn processes(mut self, processes: bool) -> MainOptions {
        self.processes = processes;
        self
    }

    /// Per-attempt timeout in seconds when running in process mode.
    #[must_use]
    pub fn attempt_timeout(mut self, seconds: f64) -> MainOptions {
        self.attempt_timeout = Some(seconds);
        self
    }
}

/// [`main`], with default [`MainOptions`] (regressions directory, process
/// isolation, and per-attempt timeout); the `main` of [`main!`](crate::main!).
/// A relative regressions directory is relative to the current directory, the
/// package's root under `cargo test` and cargo-nextest.
///
/// # Panics
///
/// When `options.regressions` is empty, `options.attempt_timeout` is set
/// without `options.processes`, or `options.attempt_timeout` is not a positive
/// finite number of seconds.
pub fn main_with_options(
    modules: &[Module],
    default_budget: f64,
    options: &MainOptions,
) -> ExitCode {
    if let Some(addr) = process::worker_addr_from_args() {
        return process::run_worker(modules, &addr);
    }
    if let Some(dir) = &options.regressions {
        assert!(
            !dir.as_os_str().is_empty(),
            "main!'s regressions expects a directory, got an empty one"
        );
    }
    let default_timeout = options.attempt_timeout.map(|seconds| {
        assert!(
            options.processes,
            "main!'s attempt_timeout requires processes = true"
        );
        assert!(
            seconds.is_finite() && seconds > 0.0,
            "main!'s attempt_timeout must be a positive number of seconds, got {seconds}"
        );
        let duration = Duration::try_from_secs_f64(seconds).unwrap_or_else(|_| {
            panic!("main!'s attempt_timeout is too long, got {seconds}")
        });
        assert!(
            !duration.is_zero(),
            "main!'s attempt_timeout must be a positive number of seconds, got {seconds}"
        );
        assert!(
            Instant::now().checked_add(duration).is_some(),
            "main!'s attempt_timeout is too long, got {seconds}"
        );
        duration
    });
    let parsed = parse(std::env::args().skip(1), default_budget);
    match apply_defaults(parsed, options, default_timeout) {
        Ok(Parsed::Help) => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        Ok(Parsed::Version) => {
            println!("{}", version());
            ExitCode::SUCCESS
        }
        Ok(Parsed::List { ignored, terse }) => {
            print!("{}", list(ignored, terse));
            ExitCode::SUCCESS
        }
        Ok(Parsed::ListModules) => exit_code(list_modules(modules)),
        Ok(Parsed::Run(settings)) => exit_code(run(modules, &settings)),
        Ok(Parsed::Examples { count, settings }) => exit_code(show_examples(
            modules,
            &settings,
            count,
            &mut Out::Stdout,
        )),
        Err(message) => {
            eprintln!("error: {message}\n\n{USAGE}");
            ExitCode::from(2)
        }
    }
}

/// Apply `MainOptions` defaults to a parsed run (not `--examples`), and
/// refuse `--attempt-timeout` when the effective worker mode is `threads`.
fn apply_defaults(
    parsed: Result<Parsed, String>,
    options: &MainOptions,
    default_timeout: Option<Duration>,
) -> Result<Parsed, String> {
    match parsed {
        Ok(Parsed::Run(mut settings)) => {
            if let Some(directory) = &options.regressions {
                settings
                    .regressions
                    .get_or_insert_with(|| directory.clone());
            }
            let explicit_record = settings.footprints.is_some()
                && settings.since.is_none()
                && settings.changed.is_none();
            let effective_mode = settings.worker_mode.unwrap_or(
                if options.processes || settings.footprints.is_some() {
                    WorkerMode::Processes
                } else {
                    WorkerMode::Threads
                },
            );
            settings.worker_mode = Some(effective_mode);
            if explicit_record && effective_mode == WorkerMode::Threads {
                return Err(
                    "recording --footprints requires --worker-mode processes"
                        .to_string(),
                );
            }
            if effective_mode == WorkerMode::Threads
                && settings.attempt_timeout.is_some()
            {
                return Err(
                    "--attempt-timeout requires --worker-mode processes"
                        .to_string(),
                );
            }
            if effective_mode == WorkerMode::Processes
                && settings.attempt_timeout.is_none()
            {
                settings.attempt_timeout = default_timeout;
            }
            Ok(Parsed::Run(settings))
        }
        other => other,
    }
}

/// What `--version` prints: minigun's version, as minigun-py's
/// `Minigun X.Y.Z`.
fn version() -> String {
    format!("Minigun {}", env!("CARGO_PKG_VERSION"))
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
    fixture::scope(|| {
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
    })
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
                Some((name, specify::select(&spec, |prop| keep(prop))?))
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
            "No property description contains {} (cargo test passes a \
             filter to every test target: add --lib or --test NAME to run \
             one target)",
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
fn refuse((errors, note): Refusal, out: &mut Out) -> bool {
    for error in errors {
        out.line(&format!("ERROR {error}"));
    }
    if let Some(note) = note {
        out.line(&note);
    }
    out.line("Tests: FAIL");
    false
}

/// Show the arguments of the first `count` attempts of each property
/// `settings` selects in `modules`, as a run with its seed draws them,
/// without evaluating any law, as minigun-py's `show_examples`; whether
/// every selected property's arguments were drawn. Errors a run reports
/// before it starts, a broken module and a generator that discards
/// nearly every draw are printed instead and fail.
fn show_examples(
    modules: &[Module],
    settings: &Settings,
    count: usize,
    out: &mut Out,
) -> bool {
    fixture::scope(|| show_examples_scoped(modules, settings, count, out))
}

fn show_examples_scoped(
    modules: &[Module],
    settings: &Settings,
    count: usize,
    out: &mut Out,
) -> bool {
    let fail = |errors: Vec<String>, out: &mut Out| {
        for error in errors {
            out.line(&format!("ERROR {error}"));
        }
        false
    };
    let seed = settings.seed.unwrap_or_else(fresh_seed);
    let modules = match select_modules(modules, &settings.modules) {
        Ok(modules) => modules,
        Err((errors, note)) => {
            // The note of the modules there are is plain, as a run's.
            fail(errors, out);
            if let Some(note) = note {
                out.line(&note);
            }
            return false;
        }
    };
    let mut specs = Vec::new();
    let mut broken = Vec::new();
    for (name, spec) in build(&modules) {
        match spec {
            Ok(spec) => specs.push((name, spec)),
            Err(message) => {
                broken.push(format!("[{name}] its spec() panicked: {message}"));
            }
        }
    }
    if !broken.is_empty() {
        return fail(broken, out);
    }
    let all: Vec<Spec> = specs.iter().map(|(_, spec)| spec.clone()).collect();
    if let Err(error) = check_run_unique(&all) {
        return fail(vec![error.to_string()], out);
    }
    let specs = match select_properties(specs, settings) {
        // No property is ignored, so --ignored shows none.
        Ok(_) if settings.ignored => Vec::new(),
        Ok(specs) => specs,
        Err(errors) => return fail(errors, out),
    };
    let mut shown = Vec::new();
    for (name, spec) in &specs {
        for prop in specify::collect(spec) {
            match specify::first_arguments(prop, count, seed) {
                Ok(examples) => shown.push((*name, prop.desc(), examples)),
                Err(error) => return fail(vec![error.to_string()], out),
            }
        }
    }
    out.line(&if settings.output == Output::Json {
        examples_json(seed, &shown)
    } else {
        examples_text(seed, &shown)
    });
    true
}

/// Run `modules` with `settings`; whether every module holds.
fn run(modules: &[Module], settings: &Settings) -> bool {
    let painter = Painter::detect(settings.color);
    run_to(modules, settings, painter, &mut Out::Stdout)
}

/// Run `modules` with `settings`, drawing the rich report with `painter`
/// and writing stdout's report to `out`; whether every module holds.
fn run_to(
    modules: &[Module],
    settings: &Settings,
    painter: Painter,
    out: &mut Out,
) -> bool {
    fixture::scope(|| run_to_scoped(modules, settings, painter, out))
}

#[allow(clippy::too_many_lines)]
fn run_to_scoped(
    modules: &[Module],
    settings: &Settings,
    painter: Painter,
    out: &mut Out,
) -> bool {
    let started = Instant::now();
    let seed = settings.seed.unwrap_or_else(fresh_seed);
    let output = settings.output;
    // Every module defined, run or not, owns its regressions file.
    let defined: Vec<&str> = modules.iter().map(|(name, _)| *name).collect();
    let modules = match select_modules(modules, &settings.modules) {
        Ok(modules) => modules,
        Err(refusal) => return refuse(refusal, out),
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
    // On stderr under quiet and JSON, so stdout holds their report.
    let report_broken = |out: &mut Out| {
        for (name, message) in &broken {
            let line =
                format!("BROKEN [{name}] its spec() panicked: {message}");
            if output == Output::Rich {
                out.line(&painter.broken(&line));
            } else {
                eprintln!("{line}");
            }
        }
    };
    let all: Vec<Spec> = specs.iter().map(|(_, spec)| spec.clone()).collect();
    if let Err(error) = check_run_unique(&all) {
        report_broken(out);
        return refuse((vec![error.to_string()], None), out);
    }
    // Every module's file is read and checked against all its
    // properties, selected or not, before any property runs.
    let loaded = settings.regressions.as_deref().map(|directory: &Path| {
        regressions::check_modules(directory, defined.iter().copied())?;
        let files = specs.iter().map(|(name, spec)| {
            (spec, regressions::module_file(directory, name))
        });
        Regressions::load(seed, files)
    });
    let regressions = match loaded.transpose() {
        Ok(regressions) => regressions,
        Err(error) => {
            report_broken(out);
            return refuse((vec![error.message().to_string()], None), out);
        }
    };
    let all_module_props: BTreeMap<String, BTreeSet<String>> = specs
        .iter()
        .map(|(name, spec)| {
            let descs = specify::collect(spec)
                .into_iter()
                .map(|p| p.desc().to_string())
                .collect();
            ((*name).to_string(), descs)
        })
        .collect();
    let specs = match select_properties(specs, settings) {
        Ok(specs) => specs,
        Err(errors) => {
            report_broken(out);
            return refuse((errors, None), out);
        }
    };
    let (specs, mut fp_state) = match prepare_footprints(specs, settings) {
        Ok(pair) => pair,
        Err(error) => {
            report_broken(out);
            return refuse((vec![error], None), out);
        }
    };
    let report =
        |modules, plans, regressions, captured, changes, extra_errors| {
            let mut built_report = Report {
                seed,
                time_budget: settings.time_budget,
                plans,
                verbose: settings.verbose,
                started,
                captured,
                changes,
                ..assemble(&built, modules, regressions)
            };
            built_report.errors.extend(extra_errors);
            built_report
        };
    if settings.ignored {
        // A broken module fails the run whatever runs.
        report_broken(out);
        if output == Output::Rich {
            out.line("minigun: no property is ignored, so --ignored runs none");
        }
        return finish(
            &report(
                Vec::new(),
                Vec::new(),
                None,
                BTreeMap::new(),
                None,
                Vec::new(),
            ),
            output,
            painter,
            out,
        );
    }
    let props: Vec<Prop> = specs
        .iter()
        .flat_map(|(_, spec)| specify::collect(spec).into_iter().cloned())
        .collect();
    let prop_refs: Vec<&Prop> = props.iter().collect();
    let plans = plan(&prop_refs);
    if output == Output::Rich {
        out.line(&painter.header(seed, settings.time_budget, &plans));
        if let Some(cr) =
            fp_state.as_ref().and_then(|s| s.changes_report.as_ref())
        {
            out.line(&describe_changes(
                &cr.changes,
                &cr.selection,
                cr.considered,
            ));
        }
    }
    report_broken(out);
    if specs.is_empty()
        && fp_state
            .as_ref()
            .is_some_and(|s| s.changes_report.is_some())
    {
        let changes_rep = fp_state.and_then(|s| s.changes_report);
        let final_report = report(
            Vec::new(),
            plans,
            regressions,
            BTreeMap::new(),
            changes_rep,
            Vec::new(),
        );
        return finish(&final_report, output, painter, out);
    }
    let recorder = fp_state.as_mut().and_then(FootprintState::take_recorder);
    let (modules, regressions, captured, process_summary) = evaluate_modules(
        &modules,
        (&specs, &props),
        seed,
        settings,
        &plans,
        painter,
        out,
        regressions,
        recorder,
    );
    let mut fp_errors = Vec::new();
    let prop_modules: BTreeMap<String, String> = specs
        .iter()
        .flat_map(|(name, spec)| {
            specify::collect(spec)
                .into_iter()
                .map(move |p| (p.desc().to_string(), (*name).to_string()))
        })
        .collect();
    let changes_rep = finalize_footprints(
        fp_state,
        &process_summary,
        &prop_modules,
        &all_module_props,
        !props.is_empty(),
        &mut fp_errors,
    );
    if output == Output::Rich
        && let Some(note) =
            changes_rep.as_ref().and_then(|cr| cr.note.as_deref())
    {
        out.line(note);
    }
    let final_report = report(
        modules,
        plans,
        regressions,
        captured,
        changes_rep,
        fp_errors,
    );
    finish(&final_report, output, painter, out)
}

struct FootprintState {
    path: PathBuf,
    root: PathBuf,
    existing: BTreeMap<String, Footprint>,
    explicit_record: bool,
    recorder: Option<FootprintRecorder>,
    changes_report: Option<ChangesReport>,
}

impl FootprintState {
    fn take_recorder(&mut self) -> Option<FootprintRecorder> {
        self.recorder.take()
    }
}

fn expand_changed_paths(raw: &[String]) -> Result<Vec<PathBuf>, String> {
    let mut paths = Vec::new();
    for item in raw {
        if item == "-" {
            let stdin = std::io::stdin();
            for line in stdin.lock().lines() {
                let line = line.map_err(|error| {
                    format!(
                        "Could not read --changed paths from stdin: {error}"
                    )
                })?;
                let trimmed = line.trim();
                if !trimmed.is_empty() {
                    paths.push(PathBuf::from(trimmed));
                }
            }
        } else {
            paths.push(PathBuf::from(item));
        }
    }
    Ok(paths)
}

type PreparedFootprints<'a> = (Vec<(&'a str, Spec)>, Option<FootprintState>);

fn prepare_footprints<'a>(
    specs: Vec<(&'a str, Spec)>,
    settings: &Settings,
) -> Result<PreparedFootprints<'a>, String> {
    let Some(fp_path) = settings.footprints.clone() else {
        return Ok((specs, None));
    };
    let root = std::env::current_dir().map_err(|error| {
        format!(
            "Could not determine current directory for --footprints: {error}"
        )
    })?;
    let existing =
        footprint::load(&fp_path).map_err(|error| error.to_string())?;
    let explicit_record =
        settings.since.is_none() && settings.changed.is_none();
    let mode = settings.worker_mode.unwrap_or_default();
    let tools = if explicit_record {
        Some(footprint::find_llvm_tools().map_err(|error| error.to_string())?)
    } else if mode == WorkerMode::Processes {
        footprint::find_llvm_tools().ok()
    } else {
        None
    };
    let recorder = tools.map(|tools| FootprintRecorder {
        tools,
        project_root: root.clone(),
    });

    if explicit_record {
        return Ok((
            specs,
            Some(FootprintState {
                path: fp_path,
                root,
                existing,
                explicit_record: true,
                recorder,
                changes_report: None,
            }),
        ));
    }

    let changes = if let Some(reference) = &settings.since {
        changes::since(&root, reference).map_err(|error| error.to_string())?
    } else {
        let raw = settings.changed.as_deref().unwrap_or(&[]);
        let paths = expand_changed_paths(raw)?;
        changes::listed(&root, paths).map_err(|error| error.to_string())?
    };
    let descs: Vec<String> = specs
        .iter()
        .flat_map(|(_, spec)| specify::collect(spec))
        .map(|p| p.desc().to_string())
        .collect();
    let considered = descs.len();
    let selection = footprint::affected(
        &existing,
        &root,
        &changes,
        descs.iter().map(String::as_str),
    );
    let pruned: Vec<(&'a str, Spec)> = specs
        .into_iter()
        .filter_map(|(name, spec)| {
            Some((
                name,
                specify::select(&spec, |prop| {
                    selection.selected.contains(prop.desc())
                })?,
            ))
        })
        .collect();
    let changes_report = Some(ChangesReport {
        changes,
        selection,
        considered,
        note: None,
    });
    Ok((
        pruned,
        Some(FootprintState {
            path: fp_path,
            root,
            existing,
            explicit_record: false,
            recorder,
            changes_report,
        }),
    ))
}

fn finalize_footprints(
    state: Option<FootprintState>,
    summary: &ProcessSummary,
    prop_modules: &BTreeMap<String, String>,
    all_module_props: &BTreeMap<String, BTreeSet<String>>,
    ran_any: bool,
    errors: &mut Vec<String>,
) -> Option<ChangesReport> {
    let mut state = state?;
    let recorded: BTreeMap<String, (String, Vec<String>)> = summary
        .recorded_files
        .iter()
        .filter_map(|(desc, files)| {
            let module = prop_modules.get(desc)?.clone();
            Some((desc.clone(), (module, files.clone())))
        })
        .collect();
    if state.explicit_record {
        errors.extend(summary.footprint_errors.iter().cloned());
        if ran_any && !summary.any_profraw && summary.any_no_profraw {
            errors.push(
                "No coverage profiles were written: build with \
                 LLVM_PROFILE_FILE=/dev/null RUSTFLAGS=\"-C \
                 instrument-coverage\" to record footprints"
                    .to_string(),
            );
        }
        if errors.is_empty() {
            let updated = footprint::update(
                &state.existing,
                &state.root,
                &recorded,
                all_module_props,
            );
            if let Err(error) = footprint::save(&state.path, &updated) {
                errors.push(error.to_string());
            }
        }
        return state.changes_report;
    }

    if summary.any_profraw {
        errors.extend(summary.footprint_errors.iter().cloned());
        if summary.footprint_errors.is_empty() {
            let updated = footprint::update(
                &state.existing,
                &state.root,
                &recorded,
                all_module_props,
            );
            if let Err(error) = footprint::save(&state.path, &updated) {
                errors.push(error.to_string());
            }
        }
    } else if ran_any && let Some(ref mut cr) = state.changes_report {
        cr.note = Some(
            "Footprints not updated (build with -C instrument-coverage and \
             llvm-tools to refresh)"
                .to_string(),
        );
    }
    state.changes_report
}

/// The report of a run's `modules` and `regressions`, broken modules
/// included in their declared order, as `built`; its other fields to be
/// filled.
fn assemble(
    built: &[(&'static str, Result<Spec, String>)],
    modules: Vec<ModuleReport>,
    regressions: Option<Regressions>,
) -> Report {
    let mut modules = modules.into_iter().peekable();
    let modules = built
        .iter()
        .filter_map(|(name, spec)| match spec {
            Err(_) => Some(ModuleReport {
                name: (*name).to_string(),
                outcomes: Vec::new(),
                broken: true,
            }),
            Ok(_) => modules.next_if(|module| module.name == *name),
        })
        .collect();
    let (recorded, errors) = regressions
        .map(|kept| (kept.recorded_in, kept.errors))
        .unwrap_or_default();
    Report {
        seed: 0,
        time_budget: Duration::ZERO,
        plans: Vec::new(),
        verbose: false,
        modules,
        started: Instant::now(),
        recorded,
        errors,
        captured: BTreeMap::new(),
        changes: None,
    }
}

/// Print the end of a run's report; whether the run holds.
fn finish(
    report: &Report,
    output: Output,
    painter: Painter,
    out: &mut Out,
) -> bool {
    for error in &report.errors {
        let line = format!("ERROR {error}");
        if output == Output::Json {
            eprintln!("{line}");
        } else {
            out.line(&line);
        }
    }
    match output {
        Output::Rich => {
            out.line(&painter.summary(report, report.started.elapsed()));
            out.line(if report.holds() {
                "Tests: PASS"
            } else {
                "Tests: FAIL"
            });
        }
        Output::Quiet => out.line(&report.quiet()),
        Output::Json => {
            let elapsed = report.started.elapsed();
            out.line(&report.json(SystemTime::now(), elapsed));
        }
        Output::Plain => unreachable!("a check reports as it goes"),
    }
    report.holds()
}

/// Evaluate the properties of `specs`, built by `modules`, within the
/// run's budget, `settings.jobs` at once, reporting as `settings.output`
/// asks.
#[allow(clippy::too_many_arguments)]
fn evaluate_modules(
    modules: &[Module],
    (specs, props): (&[(&'static str, Spec)], &[Prop]),
    seed: u64,
    settings: &Settings,
    plans: &[PropertyPlan],
    painter: Painter,
    out: &mut Out,
    regressions: Option<Regressions>,
    footprints: Option<FootprintRecorder>,
) -> (
    Vec<ModuleReport>,
    Option<Regressions>,
    BTreeMap<String, String>,
    ProcessSummary,
) {
    let jobs = settings.jobs.unwrap_or(1);
    let mut entries = Vec::new();
    let mut owners = Vec::new();
    for (index, (name, spec)) in specs.iter().enumerate() {
        let build = modules
            .iter()
            .find(|(module, _)| module == name)
            .expect("each specification was built by a module")
            .1;
        for (prop, negated) in specify::leaves(spec) {
            let recorded = regressions
                .as_ref()
                .and_then(|kept| kept.recorded.get(prop.desc()))
                .cloned()
                .unwrap_or_default();
            entries.push(parallel::Entry {
                module: index,
                build,
                desc: prop.desc().to_string(),
                negated,
                recorded,
            });
            owners.push((index, prop.desc().to_string()));
        }
    }
    let module_names: Vec<&'static str> =
        specs.iter().map(|(name, _)| *name).collect();
    let budget =
        RefCell::new(TimeBudget::new(settings.time_budget, plans, jobs));
    let mut sink = RunSink {
        reporter: Reporter {
            module: "",
            seed,
            output: settings.output,
            painter,
            verbose: settings.verbose,
            plans,
            out,
            outcomes: Vec::new(),
        },
        names: module_names.clone(),
        entries: owners,
        opened: 0,
        modules: Vec::new(),
        props: props.iter().map(|prop| (prop.desc(), prop)).collect(),
        regressions,
        pending_captured: None,
        captured: BTreeMap::new(),
    };
    let summary = match settings.worker_mode.unwrap_or_default() {
        WorkerMode::Threads => {
            parallel::evaluate(
                seed,
                &entries,
                jobs,
                &mut |desc| budget.borrow_mut().allowance(desc),
                &mut |desc| budget.borrow_mut().finished(desc),
                &mut sink,
            );
            ProcessSummary::default()
        }
        WorkerMode::Processes => process::evaluate(
            process::ProcessConfig {
                seed,
                module_names: &module_names,
                entries: &entries,
                jobs,
                attempt_timeout: settings.attempt_timeout,
                footprints,
            },
            &mut |desc| budget.borrow_mut().allowance(desc),
            &mut |desc| budget.borrow_mut().finished(desc),
            &mut sink,
        ),
    };
    if !specs.is_empty() {
        sink.enter(specs.len() - 1);
    }
    sink.close();
    (sink.modules, sink.regressions, sink.captured, summary)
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

/// Why an empty regressions file is refused.
const EMPTY_REGRESSIONS: &str =
    "CheckOptions::regressions requires a file, got an empty path";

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
    /// A regressions file (see [`regressions`]): its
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
fn check_to(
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
        reporter: Reporter {
            module: "check",
            seed,
            output: Output::Plain,
            painter: Painter {
                styled: false,
                width: 80,
            },
            verbose: options.verbose,
            plans: &[],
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

#[cfg(test)]
mod tests {
    use super::{
        Module, Output, Parsed, Settings, parse, select_modules,
        select_properties,
    };
    use crate::report::Color;
    use crate::specify::{self, Spec};
    use std::time::Duration;

    fn parsed(args: &[&str]) -> Result<Parsed, String> {
        parse(args.iter().map(ToString::to_string), 30.0)
    }

    #[test]
    fn main_gives_a_default_regressions_directory() {
        let with_dir =
            super::MainOptions::new().regressions("tests/regressions");
        let directory = |args: &[&str]| match super::apply_defaults(
            parsed(args),
            &with_dir,
            None,
        ) {
            Ok(Parsed::Run(settings)) => settings.regressions,
            other => panic!("{args:?} gave {other:?}"),
        };
        assert_eq!(directory(&[]), Some("tests/regressions".into()));
        assert_eq!(directory(&["-r", "other"]), Some("other".into()));
        // --examples refuses only a command line's --regressions, and
        // gets no directory.
        assert!(matches!(
            super::apply_defaults(
                parsed(&["-e", "1"]),
                &super::MainOptions::new().regressions("dir"),
                None,
            ),
            Ok(Parsed::Examples { settings, .. }) if settings.regressions.is_none()
        ));
        assert!(matches!(
            super::apply_defaults(
                parsed(&[]),
                &super::MainOptions::new(),
                None,
            ),
            Ok(Parsed::Run(settings))
                if settings.regressions.is_none()
                    && settings.worker_mode == Some(super::WorkerMode::Threads)
                    && settings.attempt_timeout.is_none()
        ));
    }

    #[test]
    fn worker_mode_and_attempt_timeout_flags_and_defaults() {
        use super::{MainOptions, WorkerMode, apply_defaults};

        let proc_opts = MainOptions::new().processes(true).attempt_timeout(2.0);
        let default_to = Some(Duration::from_secs(2));

        // Default target runs in threads and refuses --attempt-timeout.
        assert!(
            apply_defaults(
                parsed(&["--attempt-timeout", "1"]),
                &MainOptions::new(),
                None
            )
            .unwrap_err()
            .contains("--attempt-timeout requires --worker-mode processes")
        );

        // CLI --worker-mode processes + --attempt-timeout works.
        assert!(matches!(
            apply_defaults(
                parsed(&["--worker-mode=processes", "--attempt-timeout=0.5"]),
                &MainOptions::new(),
                None,
            ),
            Ok(Parsed::Run(s))
                if s.worker_mode == Some(WorkerMode::Processes)
                    && s.attempt_timeout == Some(Duration::from_millis(500))
        ));

        // processes = true target uses process mode + default timeout, and
        // allows --attempt-timeout without repeating --worker-mode.
        assert!(matches!(
            apply_defaults(parsed(&[]), &proc_opts, default_to),
            Ok(Parsed::Run(s))
                if s.worker_mode == Some(WorkerMode::Processes)
                    && s.attempt_timeout == default_to
        ));
        assert!(matches!(
            apply_defaults(
                parsed(&["--attempt-timeout", "0.25"]),
                &proc_opts,
                default_to,
            ),
            Ok(Parsed::Run(s))
                if s.worker_mode == Some(WorkerMode::Processes)
                    && s.attempt_timeout == Some(Duration::from_millis(250))
        ));

        // --worker-mode threads overrides processes = true and drops default
        // timeout cleanly (for attaching a debugger).
        assert!(matches!(
            apply_defaults(
                parsed(&["--worker-mode", "threads"]),
                &proc_opts,
                default_to,
            ),
            Ok(Parsed::Run(s))
                if s.worker_mode == Some(WorkerMode::Threads)
                    && s.attempt_timeout.is_none()
        ));

        // Explicit --worker-mode threads with --attempt-timeout is refused.
        assert!(
            apply_defaults(
                parsed(
                    &["--worker-mode", "threads", "--attempt-timeout", "1",]
                ),
                &proc_opts,
                default_to,
            )
            .unwrap_err()
            .contains("--attempt-timeout requires --worker-mode processes")
        );

        // Invalid values are refused.
        assert!(
            parsed(&["--worker-mode", "forks"])
                .unwrap_err()
                .contains("--worker-mode expects threads or processes")
        );
        for bad in ["0", "1e-12", "1e20", "-1", "nan", "inf", "abc"] {
            assert!(
                parsed(&[
                    "--worker-mode",
                    "processes",
                    "--attempt-timeout",
                    bad
                ])
                .is_err(),
                "{bad}"
            );
        }
        // Fits in `Duration` but overflows `Instant::now().checked_add` on
        // Unix (`i64` seconds on Linux, `u64` nanos on macOS).
        #[cfg(unix)]
        assert!(
            parsed(&[
                "--worker-mode",
                "processes",
                "--attempt-timeout",
                "1e19"
            ])
            .is_err()
        );

        // --examples refuses CLI --worker-mode and --attempt-timeout, while
        // still accepting a processes = true target when neither flag is given.
        assert!(
            parsed(&["-e", "1", "--worker-mode", "processes"])
                .unwrap_err()
                .contains("--worker-mode")
        );
        assert!(
            parsed(&["-e", "1", "--attempt-timeout", "1"])
                .unwrap_err()
                .contains("--attempt-timeout")
        );
        assert!(matches!(
            apply_defaults(parsed(&["-e", "1"]), &proc_opts, default_to),
            Ok(Parsed::Examples { count: 1, .. })
        ));
    }

    #[test]
    fn footprints_flags_and_change_selection() {
        use super::{MainOptions, WorkerMode, apply_defaults};
        let parsed =
            |args: &[&str]| parse(args.iter().map(|s| (*s).to_string()), 30.0);
        assert!(
            parsed(&["--since", "main"])
                .unwrap_err()
                .contains("--since and --changed require --footprints")
        );
        assert!(
            parsed(&["--changed", "src/a.rs"])
                .unwrap_err()
                .contains("--since and --changed require --footprints")
        );
        assert!(
            parsed(&[
                "--footprints",
                "fp.json",
                "--since",
                "main",
                "--changed",
                "src/a.rs",
            ])
            .unwrap_err()
            .contains("--since and --changed cannot be given together")
        );
        assert!(
            parsed(&["-e", "1", "--footprints", "fp.json"])
                .unwrap_err()
                .contains("--footprints")
        );
        assert!(
            parsed(&["--list-modules", "--footprints", "fp.json"])
                .unwrap_err()
                .contains("--footprints")
        );
        // Recording --footprints auto-enables process mode and refuses threads.
        assert!(matches!(
            apply_defaults(
                parsed(&["-f", "fp.json"]),
                &MainOptions::new(),
                None
            ),
            Ok(Parsed::Run(s)) if s.worker_mode == Some(WorkerMode::Processes)
        ));
        assert!(
            apply_defaults(
                parsed(&["-f", "fp.json", "--worker-mode", "threads"]),
                &MainOptions::new(),
                None,
            )
            .unwrap_err()
            .contains(
                "recording --footprints requires --worker-mode processes"
            )
        );
        // Selecting with --changed allows --worker-mode threads (read-only).
        assert!(matches!(
            apply_defaults(
                parsed(&[
                    "-f",
                    "fp.json",
                    "--changed",
                    "src/a.rs",
                    "--worker-mode",
                    "threads",
                ]),
                &MainOptions::new(),
                None,
            ),
            Ok(Parsed::Run(s)) if s.worker_mode == Some(WorkerMode::Threads)
        ));
    }

    #[test]
    fn change_selection_runs_selected_properties_and_reports_json() {
        use super::{MainOptions, Out, Painter, apply_defaults, run_to};
        use std::collections::BTreeMap;

        fn m_spec() -> Spec {
            crate::conj![crate::prop(
                "holds",
                crate::generate::constant(1),
                |_: i32| true
            )]
        }

        let parsed =
            |args: &[&str]| parse(args.iter().map(|s| (*s).to_string()), 30.0);
        let dir = std::env::temp_dir()
            .join(format!("minigun-run-fp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let fp_file = dir.join("footprints.json");
        let root = std::env::current_dir().unwrap();
        let mut cache = BTreeMap::new();
        let mut fps = BTreeMap::new();
        let cargo_toml = "Cargo.toml".to_string();
        let d = crate::footprint::digest(&root, [&cargo_toml], &mut cache);
        fps.insert(
            "holds".to_string(),
            crate::footprint::Footprint::new("m", [&cargo_toml], &d),
        );
        crate::footprint::save(&fp_file, &fps).unwrap();

        let modules: &[Module] = &[("m", m_spec)];
        let Ok(Parsed::Run(settings)) = apply_defaults(
            parsed(&[
                "--footprints",
                fp_file.to_str().unwrap(),
                "--changed",
                "Cargo.toml",
                "--worker-mode",
                "threads",
                "--output",
                "json",
                "--seed",
                "7",
            ]),
            &MainOptions::new(),
            None,
        ) else {
            panic!("expected parsed run");
        };
        let mut out = Out::Captured(String::new());
        let ok =
            run_to(modules, &settings, Painter::detect(Color::Never), &mut out);
        let Out::Captured(joined) = out else {
            unreachable!();
        };
        assert!(ok, "{joined}");
        assert!(
            joined.contains("\"source\": \"in 1 listed file\""),
            "{joined}"
        );
        assert!(joined.contains("\"considered\": 1"), "{joined}");
        assert!(joined.contains("\"selected\": 1"), "{joined}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[should_panic(
        expected = "main!'s attempt_timeout requires processes = true"
    )]
    fn main_refuses_attempt_timeout_without_processes() {
        let _ = super::main_with_options(
            &[],
            1.0,
            &super::MainOptions::new().attempt_timeout(1.0),
        );
    }

    #[test]
    #[should_panic(
        expected = "main!'s attempt_timeout must be a positive number of seconds"
    )]
    fn main_refuses_non_positive_attempt_timeout() {
        let _ = super::main_with_options(
            &[],
            1.0,
            &super::MainOptions::new()
                .processes(true)
                .attempt_timeout(0.0),
        );
    }

    #[test]
    #[should_panic(
        expected = "main!'s regressions expects a directory, got an empty one"
    )]
    fn main_refuses_an_empty_regressions_directory() {
        let mut opts = super::MainOptions::new();
        opts.regressions = Some(std::path::PathBuf::new());
        let _ = super::main_with_options(&[], 1.0, &opts);
    }

    #[test]
    fn regressions_take_a_directory() {
        for args in [
            &["-r", "dir"][..],
            &["--regressions", "dir"],
            &["--regressions=dir"],
        ] {
            let Ok(Parsed::Run(settings)) = parsed(args) else {
                panic!("{args:?} parse as a run");
            };
            assert_eq!(settings.regressions, Some("dir".into()));
        }
        assert_eq!(
            parsed(&["-r"]),
            Err("--regressions requires a value".to_string())
        );
        assert_eq!(
            parsed(&["--regressions="]),
            Err("--regressions expects a directory, got ''".to_string())
        );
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
    fn verbose_and_version_are_parsed() {
        let run = |args: &[&str]| match parsed(args) {
            Ok(Parsed::Run(settings)) => settings,
            other => panic!("expected a run, got {other:?}"),
        };
        // --verbose takes no value and has no short form: -v is
        // --version, as minigun-py's.
        assert!(run(&["--verbose"]).verbose);
        assert_eq!(parsed(&["-v"]), Ok(Parsed::Version));
        // As --help, --version ends parsing where it is given; it takes
        // no value.
        assert_eq!(parsed(&["--version", "--nonsense"]), Ok(Parsed::Version));
        assert_eq!(
            parsed(&["--version=1"]),
            Err("unrecognized argument '--version=1'".to_string())
        );
        assert_eq!(
            super::version(),
            format!("Minigun {}", env!("CARGO_PKG_VERSION"))
        );
        assert!(!run(&[]).verbose);
        assert_eq!(
            parsed(&["--verbose=yes"]),
            Err("unrecognized argument '--verbose=yes'".to_string())
        );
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
            "--no-capture",
            "--show-output",
            "--include-ignored",
            "-q",
            "--quiet",
            "--test-threads",
            "4",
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
        // --jobs takes a positive count or auto.
        assert_eq!(run(&["-j", "3"]).jobs, Some(3));
        assert!(run(&["--jobs=auto"]).jobs.is_some_and(|jobs| jobs >= 1));
        assert_eq!(run(&[]).jobs, None);
        for bad in ["0", "-1", "many"] {
            assert_eq!(
                parsed(&["--jobs", bad]),
                Err(format!(
                    "--jobs expects a positive integer or auto, got '{bad}'"
                ))
            );
        }
        // --color chooses the rich report's colour.
        assert_eq!(run(&["--color=never"]).color, Color::Never);
        assert_eq!(run(&["--color", "always"]).color, Color::Always);
        assert_eq!(run(&[]).color, Color::Auto);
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
            [
                "No property description contains 'x', 'y' (cargo test passes a filter to every test target: add --lib or --test NAME to run one target)"
            ]
        );
        assert_eq!(
            selected(&["--exact", "sorts", "minigun"]).unwrap_err(),
            ["No property description is 'sorts'"]
        );
        assert_eq!(
            selected(&["-k", "x", "--exact", "sorts"]).unwrap_err(),
            [
                "No property description contains 'x' (cargo test passes a filter to every test target: add --lib or --test NAME to run one target)",
                "No property description is 'sorts'"
            ]
        );
        // Patterns match only the modules selected.
        assert_eq!(
            selected(&["-m", "b", "-k", "list"]).unwrap_err(),
            [
                "No property description contains 'list' (cargo test passes a filter to every test target: add --lib or --test NAME to run one target)"
            ]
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
    fn the_report_is_chosen_with_output() {
        let output = |args: &[&str]| match parsed(args) {
            Ok(Parsed::Run(settings)) => Ok(settings.output),
            Ok(other) => panic!("not a run: {other:?}"),
            Err(error) => Err(error),
        };
        assert_eq!(output(&[]), Ok(Output::Rich));
        assert_eq!(output(&["-o", "quiet"]), Ok(Output::Quiet));
        assert_eq!(output(&["--output=json"]), Ok(Output::Json));
        assert_eq!(output(&["--output", "rich"]), Ok(Output::Rich));
        assert_eq!(
            output(&["-o", "junit"]),
            Err("--output expects rich, quiet or json, got 'junit'".into())
        );
        assert_eq!(output(&["-o"]), Err("--output requires a value".into()));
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
                 --select, --skip or --footprints",
            ),
            (
                &["-l", "-m", "a"][..],
                "--list-modules lists everything: it takes no filter, \
                 --modules, --select, --skip or --footprints",
            ),
            (&["-k"][..], "--select requires a value"),
        ] {
            assert_eq!(parsed(args), Err(message.to_string()), "{args:?}");
        }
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

    /// The rich report of running `modules` with `args`, uncoloured.
    fn rich_run(modules: &[Module], args: &[&str]) -> (bool, String) {
        let Ok(Parsed::Run(settings)) = parsed(args) else {
            panic!("{args:?} parse as a run");
        };
        let painter = crate::report::Painter {
            styled: false,
            width: 80,
        };
        let mut out = super::Out::Captured(String::new());
        let holds = super::run_to(modules, &settings, painter, &mut out);
        let super::Out::Captured(text) = out else {
            unreachable!()
        };
        (holds, text)
    }

    /// Whether `pieces` occur in `text` in this order.
    fn in_order(text: &str, pieces: &[&str]) -> bool {
        let mut rest = text;
        pieces.iter().all(|piece| match rest.find(piece) {
            Some(at) => {
                rest = &rest[at + piece.len()..];
                true
            }
            None => false,
        })
    }

    fn holding() -> Spec {
        crate::prop("holds", crate::generate::int_range(0, 9), |_: i32| true)
            .into()
    }

    fn failing() -> Spec {
        crate::prop("fails", crate::generate::int_range(0, 99), |x: i32| x < 50)
            .into()
    }

    fn broken() -> Spec {
        panic!("no spec")
    }

    /// A fresh directory for a test's regressions files.
    fn scratch(name: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir()
            .join("minigun-unit")
            .join(format!("{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        path
    }

    #[test]
    fn failures_are_recorded_then_replayed() {
        use crate::regressions::load;
        let dir = scratch("replayed");
        let d = dir.to_str().unwrap();
        let modules: [Module; 2] = [("a", holding), ("c", failing)];
        let (holds, text) =
            rich_run(&modules, &["--seed", "1", "-t", "1", "-r", d]);
        assert!(!holds);
        let file = dir.join("c.json");
        let recorded = format!("  Recorded in {}", file.display());
        assert!(
            in_order(&text, &["Failure", &recorded, "1 FAILED"]),
            "{text}"
        );
        let entries = load(&file).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!((entries[0].desc.as_str(), entries[0].seed), ("fails", 1));
        assert_eq!(entries[0].drawn[0].0, "_0");
        assert_eq!(entries[0].arguments, [("_0".into(), "50".into())]);
        assert_eq!(entries[0].exception, None);
        // A module without failures gets no file.
        assert!(!dir.join("a.json").exists());
        // Other seeds replay it first, with one job or several, and record
        // nothing new.
        for jobs in ["1", "2"] {
            let (holds, text) = rich_run(
                &modules,
                &["--seed", "2", "-t", "1", "-r", d, "-j", jobs],
            );
            assert!(!holds);
            let replays = format!(
                "It replays a recorded failure: attempt {} of seed 1.",
                entries[0].attempt + 1
            );
            assert!(
                in_order(&text, &["(1 replayed, 0 attempts", &replays]),
                "{text}"
            );
            assert!(!text.contains("Recorded in"), "{text}");
            assert_eq!(load(&file).unwrap(), entries);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_that_cannot_be_written_is_reported() {
        let dir = scratch("unwritable");
        // A directory where the file is written first.
        let temporary = format!("c.json.{}.tmp", std::process::id());
        std::fs::create_dir_all(dir.join(temporary)).unwrap();
        let d = dir.to_str().unwrap();
        let modules: [Module; 1] = [("c", failing)];
        let (holds, text) =
            rich_run(&modules, &["--seed", "1", "-r", d, "-o", "quiet"]);
        assert!(!holds);
        let error = format!(
            "ERROR Cannot write the regressions file {}: ",
            dir.join("c.json").display()
        );
        assert!(
            text.starts_with(&error) && text.contains("\nTests: FAIL\n"),
            "{text}"
        );
        // Under JSON the error goes to stderr: stdout stays a document.
        let (holds, text) =
            rich_run(&modules, &["--seed", "1", "-r", d, "-o", "json"]);
        assert!(!holds);
        assert!(crate::json::parse(&text).is_ok(), "{text}");
        assert!(text.contains("\"recorded\": null"), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn negated_failing() -> Spec {
        crate::neg(failing())
    }

    #[test]
    fn a_negated_property_records_nothing() {
        use crate::regressions::{Regression, load, record};
        let dir = scratch("negated");
        let file = dir.join("n.json");
        // A stale entry fails the property, which finds the counterexample
        // it expects: nothing new to record.
        let stale = Regression::new(
            "fails",
            5,
            0,
            vec![("_0".into(), "not drawn".into())],
            Vec::new(),
            None,
        );
        assert_eq!(record(&file, &stale), Ok(true));
        let d = dir.to_str().unwrap();
        let modules: [Module; 1] = [("n", negated_failing)];
        let (holds, text) =
            rich_run(&modules, &["--seed", "1", "-t", "1", "-r", d]);
        assert!(!holds);
        assert!(!text.contains("Recorded in"), "{text}");
        assert_eq!(load(&file).unwrap(), [stale]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_stale_regression_fails_its_property() {
        use crate::regressions::{Regression, record};
        let dir = scratch("stale");
        let modules: [Module; 1] = [("a", holding)];
        let stale = Regression::new(
            "holds",
            5,
            2,
            vec![("_0".into(), "not drawn".into())],
            vec![("_0".into(), "1".into())],
            None,
        );
        assert_eq!(record(&dir.join("a.json"), &stale), Ok(true));
        let d = dir.to_str().unwrap();
        let (holds, text) =
            rich_run(&modules, &["--seed", "1", "-t", "1", "-r", d]);
        assert!(!holds);
        // The panel wraps the error's lines at its width.
        let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            flat.contains(
                "Property \"holds\" has recorded counter examples that no \
                 longer draw the arguments they drew when recorded"
            ),
            "{text}"
        );
        assert!(flat.contains("attempt 3 of seed 5."), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn regressions_of_undefined_properties_are_refused_before_running() {
        use crate::regressions::{Regression, record};
        let dir = scratch("undefined");
        let modules: [Module; 2] = [("a", holding), ("c", failing)];
        let gone = Regression::new("gone", 1, 0, Vec::new(), Vec::new(), None);
        let file = dir.join("c.json");
        assert_eq!(record(&file, &gone), Ok(true));
        let d = dir.to_str().unwrap();
        let error = format!(
            "ERROR The regressions file {} records counterexamples of \
             properties the specification does not define: \"gone\"; \
             rename or remove their entries",
            file.display()
        );
        // Selected or not, the properties of every module run are checked;
        // a module not run is not.
        for select in ["fails", "holds"] {
            let (holds, text) = rich_run(
                &modules,
                &["--seed", "1", "-t", "1", "-r", d, "-k", select],
            );
            assert!(!holds);
            assert_eq!(text, format!("{error}\nTests: FAIL\n"));
        }
        let (holds, _) =
            rich_run(&modules, &["--seed", "1", "-t", "1", "-r", d, "-m", "a"]);
        assert!(holds);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn regressions_of_undefined_modules_are_refused_before_running() {
        use crate::regressions::{Regression, module_file, record};
        let dir = scratch("modules");
        let modules: [Module; 3] =
            [("a", holding), ("b", broken), ("c", failing)];
        let d = dir.to_str().unwrap();
        // A module not run, or broken, still owns its file; other files and a
        // missing directory are not files of modules.
        let entry =
            Regression::new("holds", 1, 0, Vec::new(), Vec::new(), None);
        assert_eq!(record(&module_file(&dir, "a"), &entry), Ok(true));
        assert_eq!(record(&module_file(&dir, "b"), &entry), Ok(true));
        std::fs::write(dir.join("notes.txt"), "").unwrap();
        std::fs::create_dir_all(dir.join("old.json")).unwrap();
        let args = ["--seed", "1", "-t", "1", "-r", d, "-m", "c"];
        let (_, text) = rich_run(&modules, &args);
        assert!(text.contains("FAIL"), "{text}");
        assert!(!text.contains("regressions directory"), "{text}");
        let missing = dir.join("missing");
        let m = missing.to_str().unwrap();
        let (holds, _) =
            rich_run(&modules, &["--seed", "1", "-t", "1", "-r", m, "-m", "a"]);
        assert!(holds);
        // A renamed module's file fails the run, whatever is selected,
        // and a broken module is reported first.
        let gone = Regression::new("fails", 1, 0, Vec::new(), Vec::new(), None);
        assert_eq!(record(&module_file(&dir, "y"), &gone), Ok(true));
        assert_eq!(record(&module_file(&dir, "z"), &gone), Ok(true));
        let error = format!(
            "ERROR The regressions directory {d} holds the files of test \
             modules the run does not define: \"y.json\", \"z.json\"; \
             rename or remove them\nTests: FAIL\n"
        );
        let base = ["--seed", "1", "-t", "1", "-r", d];
        let (holds, text) = rich_run(&modules, &base);
        assert!(!holds);
        assert_eq!(
            text,
            format!("BROKEN [b] its spec() panicked: no spec\n{error}")
        );
        for select in ["a", "c"] {
            let (holds, text) =
                rich_run(&modules, &[&base[..], &["-m", select]].concat());
            assert!(!holds);
            assert_eq!(text, error);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_rich_report_prints_its_pieces_in_order() {
        let modules: [Module; 3] =
            [("a", holding), ("b", broken), ("c", failing)];
        let (holds, text) = rich_run(&modules, &["--seed", "1", "-t", "1"]);
        assert!(!holds);
        assert!(
            in_order(
                &text,
                &[
                    "Minigun Property-Based Testing",
                    "Seed: 1",
                    "Properties",
                    "BROKEN [b] its spec() panicked: no spec",
                    "Testing module: a",
                    "  Running: holds PASS (",
                    "ALL PASSED (1/1 tests",
                    "Testing module: c",
                    "  Running: fails counter example found on attempt",
                    "Found",
                    "  Shrinking: fails FAIL (",
                    "Failure",
                    "Reproduce with: --seed 1 --modules=c --select=fails",
                    "1 FAILED (0/1 tests",
                    "Test Summary",
                    "│ b ",
                    "TOTAL",
                    "1 of 2 tests failed",
                    "1 module broken: its spec() panicked",
                    "Run time:",
                    "Reproduce with: --seed 1",
                ]
            ),
            "{text}"
        );
        assert!(text.ends_with("\nTests: FAIL\n"), "{text}");
        assert!(!text.contains('\x1b'));
    }

    #[test]
    fn a_passing_rich_report_ends_with_its_verdict() {
        let modules: [Module; 1] = [("a", holding)];
        let (holds, text) = rich_run(&modules, &["--seed", "1"]);
        assert!(holds);
        assert!(in_order(&text, &["All 1 tests passed", "Run time:"]));
        assert!(!text.contains("Reproduce with"), "{text}");
        assert!(text.ends_with("╯\nTests: PASS\n"), "{text}");
    }

    #[test]
    fn a_run_of_nothing_draws_one_rule_above_the_totals() {
        let modules: [Module; 1] = [("a", holding)];
        let (holds, text) = rich_run(&modules, &["--ignored"]);
        assert!(holds);
        let rules = text.lines().filter(|line| line.starts_with('├')).count();
        assert_eq!(rules, 2, "{text}");
        assert!(in_order(
            &text,
            &["--ignored runs none", "All 0 tests passed"]
        ));
    }

    fn several() -> Spec {
        crate::conj![
            crate::prop("one", crate::generate::int_range(0, 9), |_: i32| true)
                .attempts(30),
            crate::prop("two", crate::generate::int_range(0, 99), |x: i32| {
                x < 50
            })
            .attempts(300),
        ]
    }

    #[test]
    fn jobs_change_neither_the_report_order_nor_the_outcomes() {
        let modules: [Module; 3] =
            [("a", several), ("b", holding), ("c", failing)];
        let quiet = |jobs: &str| {
            rich_run(&modules, &["--seed", "3", "-j", jobs, "-o", "quiet"])
        };
        assert_eq!(quiet("1"), quiet("4"));
        let (holds, text) = rich_run(&modules, &["--seed", "3", "-j", "4"]);
        assert!(!holds);
        assert!(
            in_order(
                &text,
                &[
                    "Testing module: a",
                    "Running: one PASS (30 attempts",
                    "Running: two counter example found",
                    "1 FAILED (1/2 tests",
                    "Testing module: b",
                    "Running: holds PASS",
                    "ALL PASSED (1/1 tests",
                    "Testing module: c",
                    "Running: fails counter example found",
                    "1 FAILED (0/1 tests",
                    "Tests: FAIL",
                ]
            ),
            "{text}"
        );
    }

    #[test]
    fn verbose_runs_show_shrink_paths() {
        let modules: [Module; 1] = [("c", failing)];
        let (_, plain) = rich_run(&modules, &["--seed", "1"]);
        assert!(!plain.contains("Shrink path"), "{plain}");
        let (_, rich) = rich_run(&modules, &["--seed", "1", "--verbose"]);
        assert!(
            in_order(&rich, &["Failure", "Shrink path ", "found:", "step 1:"]),
            "{rich}"
        );
        let (_, quiet) =
            rich_run(&modules, &["--seed", "1", "--verbose", "-o", "quiet"]);
        assert!(
            in_order(&quiet, &["FAIL [c] fails", "  Shrink path, "]),
            "{quiet}"
        );
        let (_, json) =
            rich_run(&modules, &["--seed", "1", "--verbose", "-o", "json"]);
        // The unnamed property's path: one `_0` per step, after the one
        // of its arguments.
        let shrinks: usize = json
            .split_once("\"shrinks\": ")
            .and_then(|(_, rest)| rest.split(',').next()?.trim().parse().ok())
            .expect("a shrink count");
        assert!(json.contains("\"path\": ["), "{json}");
        assert_eq!(json.matches("\"_0\"").count(), shrinks + 2, "{json}");
    }

    /// The output and verdict of `--examples` with `args`.
    fn examples_run(modules: &[Module], args: &[&str]) -> (bool, String) {
        let Ok(Parsed::Examples { count, settings }) = parsed(args) else {
            panic!("{args:?} parse as --examples");
        };
        let mut out = super::Out::Captured(String::new());
        let shown = super::show_examples(modules, &settings, count, &mut out);
        let super::Out::Captured(text) = out else {
            unreachable!()
        };
        (shown, text)
    }

    #[test]
    fn examples_take_a_positive_count_and_refuse_running_flags() {
        let examples = |args: &[&str]| match parsed(args) {
            Ok(Parsed::Examples { count, settings }) => {
                Ok((count, settings.seed))
            }
            Ok(other) => panic!("expected --examples, got {other:?}"),
            Err(error) => Err(error),
        };
        assert_eq!(examples(&["-e", "3"]), Ok((3, None)));
        assert_eq!(examples(&["--examples=2", "-s", "7"]), Ok((2, Some(7))));
        assert_eq!(examples(&["-e", "1", "-j", "1"]), Ok((1, None)));
        for text in ["0", "-1", "two", ""] {
            assert_eq!(
                examples(&["--examples", text]),
                Err(format!(
                    "--examples expects a positive integer, got '{text}'"
                ))
            );
        }
        assert_eq!(
            examples(&["-e", "1", "-t", "5", "-j", "2", "--verbose"]),
            Err("--examples runs no tests and takes no --time-budget, \
                 --jobs, --verbose"
                .to_string())
        );
        assert_eq!(
            examples(&["-e", "1", "--verbose", "-r", "dir"]),
            Err("--examples runs no tests and takes no --regressions, \
                 --verbose"
                .to_string())
        );
        // A listing shows no examples: refused, not dropped.
        for (given, listing) in [("-l", "--list-modules"), ("--list", "--list")]
        {
            assert_eq!(
                parsed(&["-e", "1", given]),
                Err(format!("{listing} takes no --examples"))
            );
        }
    }

    fn named() -> Spec {
        crate::conj![
            crate::prop("small", crate::generate::int_range(0, 9), |x: i32| {
                x < 10
            }),
            crate::prop(
                "never drawn",
                crate::generate::int_range(0, 9),
                |_: i32| -> bool { panic!("--examples evaluates no law") }
            ),
        ]
    }

    fn discarding() -> Spec {
        crate::prop(
            "discards",
            crate::generate::int_range(0, 9).filter(|_| false),
            |_: i32| true,
        )
        .into()
    }

    #[test]
    fn examples_show_what_a_run_draws_without_evaluating() {
        let modules: [Module; 2] = [("a", named), ("b", holding)];
        let (shown, text) =
            examples_run(&modules, &["-e", "2", "--seed", "5", "-m", "a"]);
        assert!(shown, "{text}");
        let first = crate::specify::first_arguments(
            crate::specify::collect(&named())[0],
            2,
            5,
        )
        .unwrap();
        assert!(
            in_order(
                &text,
                &[
                    "Seed: 5\n\n[a] small\n  Example 1:\n",
                    &format!("    {}\n  Example 2:\n", first[0].args),
                    "[a] never drawn",
                ]
            ),
            "{text}"
        );
        assert!(!text.contains("[b]"), "{text}");
        let (_, json) = examples_run(
            &modules,
            &["-e", "1", "-s", "5", "-o", "json", "-k", "small"],
        );
        assert!(json.starts_with("{\n  \"seed\": 5,"), "{json}");
        assert!(json.contains("\"_0\""), "{json}");
        assert!(!json.contains("never drawn"), "{json}");
    }

    #[test]
    fn examples_fail_on_what_would_stop_a_run() {
        let modules: [Module; 3] =
            [("a", named), ("b", broken), ("c", discarding)];
        let (shown, text) = examples_run(&modules, &["-e", "1", "-m", "z"]);
        assert!(!shown && text.starts_with("ERROR "), "{text}");
        assert!(text.contains("\nAvailable modules: "), "{text}");
        let (shown, text) = examples_run(&modules, &["-e", "1", "-m", "b"]);
        assert!(!shown, "{text}");
        assert!(text.contains("ERROR [b] its spec() panicked"), "{text}");
        let (shown, text) =
            examples_run(&modules, &["-e", "2", "-m", "c", "-s", "1"]);
        assert!(!shown, "{text}");
        assert_eq!(
            text,
            "ERROR The generators of \"discards\" discarded all but 0 of 20 \
             draws; 2 arguments were requested\n"
        );
        let (shown, text) =
            examples_run(&modules, &["-e", "1", "-m", "a", "-k", "nope"]);
        assert!(!shown && text.contains("nope"), "{text}");
    }

    static RUN_FIXTURES: std::sync::Mutex<Vec<std::path::PathBuf>> =
        std::sync::Mutex::new(Vec::new());

    fn fixture_module() -> Spec {
        let spec_dir = crate::fixture::temporary_path().expect("spec temp");
        RUN_FIXTURES.lock().unwrap().push(spec_dir);
        crate::prop(
            "creates a temporary fixture",
            crate::generate::int_range(0, 9),
            |_: i32| {
                let path = crate::fixture::temporary_path().expect("temp");
                assert!(path.is_dir());
                RUN_FIXTURES.lock().unwrap().push(path);
                true
            },
        )
        .attempts(4)
        .into()
    }

    fn with_fixture_scratch(name: &str, f: impl FnOnce(&std::path::Path)) {
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = crate::fixture::remove_tree(&self.0);
            }
        }
        let dir = std::env::temp_dir()
            .join("minigun-unit-run-fixtures")
            .join(format!("{name}-{}", std::process::id()));
        let _ = crate::fixture::remove_tree(&dir);
        let _cleanup = Cleanup(dir.clone());
        crate::fixture::with_root(&dir, || f(&dir));
    }

    #[test]
    fn run_examples_and_list_modules_clean_up_temporary_fixtures() {
        with_fixture_scratch("run", |_| {
            crate::fixture::scope(|| {
                let outer = crate::fixture::temporary_path().expect("outer");
                let modules: [Module; 1] = [("fixtures", fixture_module)];

                RUN_FIXTURES.lock().unwrap().clear();
                let (holds, _) =
                    rich_run(&modules, &["-t", "5", "-s", "1", "-j", "2"]);
                assert!(holds);
                let paths = RUN_FIXTURES.lock().unwrap().clone();
                assert!(paths.len() >= 5);
                assert!(paths.iter().all(|p| !p.exists()));

                // --examples and --list-modules also clean up paths built in
                // spec().
                RUN_FIXTURES.lock().unwrap().clear();
                let (shown, _) =
                    examples_run(&modules, &["-e", "1", "-s", "1"]);
                assert!(shown);
                let ex_paths = RUN_FIXTURES.lock().unwrap().clone();
                assert_eq!(ex_paths.len(), 1);
                assert!(ex_paths.iter().all(|p| !p.exists()));

                RUN_FIXTURES.lock().unwrap().clear();
                assert!(super::list_modules(&modules));
                let list_paths = RUN_FIXTURES.lock().unwrap().clone();
                assert_eq!(list_paths.len(), 1);
                assert!(list_paths.iter().all(|p| !p.exists()));

                assert!(outer.is_dir());
            });
        });
    }

    #[test]
    fn check_cleans_up_temporary_fixtures_on_pass_fail_panic_and_regressions() {
        with_fixture_scratch("check", |dir| {
            crate::fixture::scope(|| {
                let outer = crate::fixture::temporary_path().expect("outer");
                let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<
                    std::path::PathBuf,
                >::new(
                )));
                let seen_pass = std::sync::Arc::clone(&seen);
                let pass_spec: Spec = crate::prop(
                    "pass",
                    crate::generate::int_range(0, 5),
                    move |_: i32| {
                        let p = crate::fixture::temporary_path().expect("t");
                        seen_pass.lock().unwrap().push(p);
                        true
                    },
                )
                .attempts(3)
                .into();
                let mut out = super::Out::Captured(String::new());
                assert!(
                    super::check_to(
                        &pass_spec,
                        &super::CheckOptions::new().seed(1),
                        &mut out,
                    )
                    .is_ok()
                );
                assert_eq!(seen.lock().unwrap().len(), 3);
                assert!(seen.lock().unwrap().iter().all(|p| !p.exists()));

                // Failing check with regressions file: records, replays, and
                // removes temporary paths on both checks.
                let reg_file = dir.join("spec_regressions.json");
                let seen_fail = std::sync::Arc::clone(&seen);
                let fail_spec: Spec = crate::prop(
                    "fail",
                    crate::generate::int_range(0, 99),
                    move |x: i32| {
                        let p = crate::fixture::temporary_path().expect("t");
                        seen_fail.lock().unwrap().push(p);
                        x < 10
                    },
                )
                .attempts(50)
                .into();
                for seed in [1, 2] {
                    seen.lock().unwrap().clear();
                    let opts = super::CheckOptions::new()
                        .seed(seed)
                        .regressions(&reg_file);
                    assert!(
                        super::check_to(&fail_spec, &opts, &mut out).is_err()
                    );
                    assert_ne!(seen.lock().unwrap().len(), 0);
                    assert!(seen.lock().unwrap().iter().all(|p| !p.exists()));
                }
                assert!(reg_file.is_file());

                // Generator panic cleans up before unwinding.
                seen.lock().unwrap().clear();
                let seen_panic = std::sync::Arc::clone(&seen);
                let panic_spec: Spec = crate::prop(
                    "gen panics",
                    crate::generate::int_range(0, 9).map(move |x| {
                        let p = crate::fixture::temporary_path().expect("t");
                        seen_panic.lock().unwrap().push(p);
                        assert!(x < 0, "generator exploded");
                        x
                    }),
                    |_: i32| true,
                )
                .into();
                let caught = std::panic::catch_unwind(
                    std::panic::AssertUnwindSafe(|| {
                        let _ = super::check_to(
                            &panic_spec,
                            &super::CheckOptions::new().seed(1),
                            &mut out,
                        );
                    }),
                );
                assert!(caught.is_err());
                assert_eq!(seen.lock().unwrap().len(), 1);
                assert!(seen.lock().unwrap().iter().all(|p| !p.exists()));

                assert!(outer.is_dir());
            });
        });
    }

    #[test]
    fn quiet_and_json_keep_found_announcements_off_stdout() {
        let modules: &[Module] = &[("failing", failing)];
        let (holds, quiet_out) =
            rich_run(modules, &["--seed", "1", "-o", "quiet"]);
        assert!(!holds);
        assert!(
            !quiet_out.contains("FOUND ["),
            "quiet stdout must not contain FOUND:\n{quiet_out}"
        );
        assert!(quiet_out.contains("FAIL [failing]"), "{quiet_out}");

        let (holds, json_out) =
            rich_run(modules, &["--seed", "1", "-o", "json"]);
        assert!(!holds);
        assert!(
            crate::json::parse(&json_out).is_ok(),
            "json stdout must remain pure JSON:\n{json_out}"
        );
        assert!(
            !json_out.contains("FOUND ["),
            "json stdout must not contain FOUND:\n{json_out}"
        );
    }

    #[test]
    fn finalize_footprints_explicit_record_paths() {
        use std::collections::{BTreeMap, BTreeSet};
        let dir = scratch("finalize-fp-rec");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/a.rs"), "fn a() {}\n").unwrap();
        let fp_path = dir.join("fp.json");

        let prop_modules = BTreeMap::from([("p".to_string(), "m".to_string())]);
        let all_props = BTreeMap::from([(
            "m".to_string(),
            BTreeSet::from(["p".to_string()]),
        )]);

        let make_state = || super::FootprintState {
            path: fp_path.clone(),
            root: dir.clone(),
            existing: BTreeMap::new(),
            explicit_record: true,
            recorder: None,
            changes_report: None,
        };

        let mut errors = Vec::new();
        let no_profraw = super::ProcessSummary {
            any_no_profraw: true,
            ..super::ProcessSummary::default()
        };
        let cr = super::finalize_footprints(
            Some(make_state()),
            &no_profraw,
            &prop_modules,
            &all_props,
            true,
            &mut errors,
        );
        assert!(cr.is_none());
        assert_eq!(errors.len(), 1);
        assert!(errors[0].contains("No coverage profiles were written"));
        assert!(!fp_path.exists());

        let mut errors = Vec::new();
        let recorded = super::ProcessSummary {
            recorded_files: BTreeMap::from([(
                "p".to_string(),
                vec!["src/a.rs".to_string()],
            )]),
            any_profraw: true,
            any_no_profraw: true,
            ..super::ProcessSummary::default()
        };
        super::finalize_footprints(
            Some(make_state()),
            &recorded,
            &prop_modules,
            &all_props,
            true,
            &mut errors,
        );
        assert_eq!(errors, Vec::<String>::new());
        let saved = crate::footprint::load(&fp_path).unwrap();
        assert_eq!(saved["p"].files, vec!["src/a.rs"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn finalize_footprints_select_paths() {
        use std::collections::{BTreeMap, BTreeSet};
        let dir = scratch("finalize-fp-sel");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/a.rs"), "fn a() {}\n").unwrap();
        let fp_path = dir.join("fp.json");

        let prop_modules = BTreeMap::from([("p".to_string(), "m".to_string())]);
        let all_props = BTreeMap::from([(
            "m".to_string(),
            BTreeSet::from(["p".to_string()]),
        )]);
        let make_state = || super::FootprintState {
            path: fp_path.clone(),
            root: dir.clone(),
            existing: BTreeMap::new(),
            explicit_record: false,
            recorder: None,
            changes_report: Some(super::ChangesReport {
                changes: crate::footprint::Changes::new(
                    BTreeSet::from(["src/a.rs".into()]),
                    BTreeSet::new(),
                    "listed",
                ),
                selection: crate::footprint::Selection {
                    selected: BTreeSet::from(["p".into()]),
                    unrecorded: BTreeSet::new(),
                    stale: BTreeSet::new(),
                    unattributed: Vec::new(),
                    fallback_all: false,
                },
                considered: 1,
                note: None,
            }),
        };

        let mut errors = Vec::new();
        let cr = super::finalize_footprints(
            Some(make_state()),
            &super::ProcessSummary::default(),
            &prop_modules,
            &all_props,
            true,
            &mut errors,
        )
        .expect("changes report");
        assert_eq!(errors, Vec::<String>::new());
        assert!(
            cr.note
                .as_deref()
                .is_some_and(|n| n.contains("Footprints not updated"))
        );

        let mut errors = Vec::new();
        let recorded = super::ProcessSummary {
            recorded_files: BTreeMap::from([(
                "p".to_string(),
                vec!["src/a.rs".to_string()],
            )]),
            any_profraw: true,
            any_no_profraw: true,
            ..super::ProcessSummary::default()
        };
        let cr = super::finalize_footprints(
            Some(make_state()),
            &recorded,
            &prop_modules,
            &all_props,
            true,
            &mut errors,
        )
        .expect("changes report");
        assert_eq!(errors, Vec::<String>::new());
        assert_eq!(cr.note, None);
        assert!(fp_path.is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
