//! Command-line flag parsing and validated run/examples configurations.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::report::{Color, Output};

use super::MainOptions;

/// The name under which `--list` lists the whole run, as one test.
pub(super) const RUN_NAME: &str = "minigun";

/// The harness's usage, printed for `--help` and after an argument
/// error.
pub(super) const USAGE: &str = "\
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

/// How properties are evaluated: in-process worker threads (default) or
/// isolated worker processes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum WorkerMode {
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

/// Module and property selection filters shared by runs and `--examples`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct SelectionFilter {
    /// `--modules`: the modules to run, all when empty.
    pub(super) modules: Vec<String>,
    /// `--select` patterns and, unless `exact_mode`, the positional filters.
    pub(super) select: Vec<String>,
    /// With `--exact`, the positional filters: whole descriptions, or
    /// [`RUN_NAME`].
    pub(super) exact: Vec<String>,
    /// `--skip` filters: properties whose descriptions contain one, or
    /// with `--exact` equal one, are not run.
    pub(super) skip: Vec<String>,
    /// `--exact` was given.
    pub(super) exact_mode: bool,
    /// `--ignored`: run only the ignored properties, of which there are none.
    pub(super) ignored: bool,
}

/// Where changed files come from for footprint-based change selection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum FootprintSource {
    Since(String),
    Changed(Vec<String>),
}

/// Read-only or refreshing change selection against a footprints file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct FootprintSelect {
    pub(super) path: PathBuf,
    pub(super) source: FootprintSource,
}

/// Footprint plan available in process mode: either explicit recording or
/// change selection (which also refreshes footprints if instrumented).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum FootprintPlan {
    Record(PathBuf),
    Select(FootprintSelect),
}

/// Validated worker-execution plan: invalid combinations (`Threads` with
/// `attempt_timeout` or explicit footprint recording) are unrepresentable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ExecutionPlan {
    Threads {
        footprints: Option<FootprintSelect>,
    },
    Processes {
        attempt_timeout: Option<Duration>,
        footprints: Option<FootprintPlan>,
    },
}

/// Validated configuration for `--examples COUNT`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ExamplesConfig {
    pub(super) count: usize,
    pub(super) seed: Option<u64>,
    pub(super) filter: SelectionFilter,
    pub(super) output: Output,
}

/// Validated configuration for a test run (after `MainOptions` defaults).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RunConfig {
    pub(super) time_budget: Duration,
    pub(super) seed: Option<u64>,
    pub(super) filter: SelectionFilter,
    pub(super) output: Output,
    pub(super) color: Color,
    pub(super) jobs: usize,
    pub(super) verbose: bool,
    pub(super) regressions: Option<PathBuf>,
    pub(super) execution: ExecutionPlan,
}

/// Raw pre-defaults run settings parsed from the command line.
#[derive(Debug, Default, PartialEq)]
pub(super) struct CliRun {
    pub(super) time_budget: Duration,
    pub(super) seed: Option<u64>,
    pub(super) filter: SelectionFilter,
    pub(super) output: Output,
    pub(super) color: Color,
    pub(super) jobs: Option<usize>,
    pub(super) verbose: bool,
    pub(super) regressions: Option<PathBuf>,
    pub(super) worker_mode: Option<WorkerMode>,
    pub(super) attempt_timeout: Option<Duration>,
    pub(super) footprints: Option<FootprintPlan>,
}

/// What parsing a command line gave, before [`MainOptions`] defaults apply.
#[derive(Debug, PartialEq)]
pub(super) enum Parsed {
    Run(CliRun),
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
    Examples(ExamplesConfig),
}

/// Validated command-line action after [`apply_defaults`].
#[derive(Debug, PartialEq)]
pub(super) enum Action {
    Run(RunConfig),
    Help,
    Version,
    List { ignored: bool, terse: bool },
    ListModules,
    Examples(ExamplesConfig),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Listing {
    List,
    ListModules,
}

impl Listing {
    fn flag(self) -> &'static str {
        match self {
            Listing::List => "--list",
            Listing::ListModules => "--list-modules",
        }
    }
}

/// Mutable accumulator while scanning CLI tokens.
struct ParseAcc {
    default_budget: f64,
    given_budget: Option<(f64, String)>,
    filter: SelectionFilter,
    seed: Option<u64>,
    output: Output,
    color: Color,
    jobs: Option<usize>,
    verbose: bool,
    examples: Option<usize>,
    regressions: Option<PathBuf>,
    worker_mode: Option<WorkerMode>,
    attempt_timeout: Option<Duration>,
    footprints: Option<PathBuf>,
    since: Option<String>,
    changed: Option<Vec<String>>,
    filters: Vec<String>,
    listing: Option<Listing>,
    terse: bool,
    include_ignored: bool,
}

impl ParseAcc {
    fn new(default_budget: f64) -> Self {
        Self {
            default_budget,
            given_budget: None,
            filter: SelectionFilter::default(),
            seed: None,
            output: Output::default(),
            color: Color::default(),
            jobs: None,
            verbose: false,
            examples: None,
            regressions: None,
            worker_mode: None,
            attempt_timeout: None,
            footprints: None,
            since: None,
            changed: None,
            filters: Vec::new(),
            listing: None,
            terse: false,
            include_ignored: false,
        }
    }

    fn listing_flag(&self) -> Option<&'static str> {
        self.listing.map(Listing::flag)
    }
}

enum EarlyExit {
    Help,
    Version,
}

fn require_non_empty(
    text: String,
    flag: &str,
    expected: &str,
) -> Result<String, String> {
    if text.is_empty() {
        Err(format!("{flag} expects {expected}, got ''"))
    } else {
        Ok(text)
    }
}

fn parse_one_arg(
    acc: &mut ParseAcc,
    arg: String,
    args: &mut impl Iterator<Item = String>,
) -> Result<Option<EarlyExit>, String> {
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
    if parse_value_flag(acc, flag.as_str(), &mut value)? {
        return Ok(None);
    }
    // The flags without a value refuse one rather than drop it.
    if attached.is_some() {
        return Err(format!("unrecognized argument '{arg}'"));
    }
    parse_bare_flag(acc, arg)
}

fn parse_value_flag(
    acc: &mut ParseAcc,
    flag: &str,
    value: &mut impl FnMut(&str) -> Result<String, String>,
) -> Result<bool, String> {
    match flag {
        "-t" | "--time-budget" => {
            let text = value("--time-budget")?;
            let seconds = text.parse().map_err(|_| {
                format!(
                    "--time-budget expects a number of seconds, got '{text}'"
                )
            })?;
            acc.given_budget = Some((seconds, text));
        }
        "-s" | "--seed" => {
            let text = value("--seed")?;
            acc.seed = Some(text.parse().map_err(|_| {
                format!(
                    "--seed expects an unsigned 64-bit integer, got '{text}'"
                )
            })?);
        }
        "-m" | "--modules" => acc.filter.modules.push(value("--modules")?),
        "-k" | "--select" => acc.filter.select.push(value("--select")?),
        "--skip" => acc.filter.skip.push(value("--skip")?),
        "-r" | "--regressions" => {
            let text = require_non_empty(
                value("--regressions")?,
                "--regressions",
                "a directory",
            )?;
            acc.regressions = Some(PathBuf::from(text));
        }
        "-f" | "--footprints" => {
            let text = require_non_empty(
                value("--footprints")?,
                "--footprints",
                "a file path",
            )?;
            acc.footprints = Some(PathBuf::from(text));
        }
        "--since" => {
            acc.since = Some(require_non_empty(
                value("--since")?,
                "--since",
                "a git reference",
            )?);
        }
        "--changed" => {
            let text = require_non_empty(
                value("--changed")?,
                "--changed",
                "a file path",
            )?;
            acc.changed.get_or_insert_with(Vec::new).push(text);
        }
        "-o" | "--output" | "-j" | "--jobs" | "-e" | "--examples"
        | "--color" | "--worker-mode" | "--attempt-timeout" => {
            let name = match flag {
                "-o" => "--output",
                "-j" => "--jobs",
                "-e" => "--examples",
                long => long,
            };
            report_flag(acc, name, &value(name)?)?;
        }
        "--format" | "--test-threads" => {
            let text = value(flag)?;
            if let Some(format) = libtest_value(flag, &text)? {
                acc.terse = format;
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}

fn parse_bare_flag(
    acc: &mut ParseAcc,
    arg: String,
) -> Result<Option<EarlyExit>, String> {
    match arg.as_str() {
        "-h" | "--help" => return Ok(Some(EarlyExit::Help)),
        "-v" | "--version" => return Ok(Some(EarlyExit::Version)),
        "-l" | "--list-modules" => acc.listing = Some(Listing::ListModules),
        "--verbose" => acc.verbose = true,
        "--list" => {
            if acc.listing.is_none() {
                acc.listing = Some(Listing::List);
            }
        }
        "--exact" => acc.filter.exact_mode = true,
        "--ignored" => acc.filter.ignored = true,
        "--include-ignored" => acc.include_ignored = true,
        // As libtest's, an alias of the terse format.
        "-q" | "--quiet" => acc.terse = true,
        // libtest's own help spells it --no-capture; cargo and
        // cargo-nextest pass --nocapture.
        "--nocapture" | "--no-capture" | "--show-output" => {}
        _ if arg == "-" || !arg.starts_with('-') => acc.filters.push(arg),
        _ => return Err(format!("unrecognized argument '{arg}'")),
    }
    Ok(None)
}

/// Parse the harness's arguments, `default_budget` seconds unless
/// `--time-budget` overrides it.
pub(super) fn parse(
    args: impl IntoIterator<Item = String>,
    default_budget: f64,
) -> Result<Parsed, String> {
    let mut acc = ParseAcc::new(default_budget);
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        // As libtest's, options end at `--`; what follows is filters.
        if arg == "--" {
            acc.filters.extend(args.by_ref());
            break;
        }
        if let Some(exit) = parse_one_arg(&mut acc, arg, &mut args)? {
            return Ok(match exit {
                EarlyExit::Help => Parsed::Help,
                EarlyExit::Version => Parsed::Version,
            });
        }
    }
    check_combination(&acc)?;
    let (seconds, text) = acc.given_budget.as_ref().map_or_else(
        || (acc.default_budget, acc.default_budget.to_string()),
        |(s, t)| (*s, t.clone()),
    );
    let time_budget = budget(seconds, &text)?;
    let filters = std::mem::take(&mut acc.filters);
    if acc.filter.exact_mode {
        acc.filter.exact = filters;
    } else {
        acc.filter.select.extend(filters);
    }
    build_parsed(acc, time_budget)
}

fn build_parsed(
    acc: ParseAcc,
    time_budget: Duration,
) -> Result<Parsed, String> {
    if let Some(listing) = acc.listing {
        return Ok(match listing {
            Listing::ListModules => Parsed::ListModules,
            Listing::List => Parsed::List {
                ignored: acc.filter.ignored,
                terse: acc.terse,
            },
        });
    }
    if let Some(count) = acc.examples {
        check_examples(&acc)?;
        return Ok(Parsed::Examples(ExamplesConfig {
            count,
            seed: acc.seed,
            filter: acc.filter,
            output: acc.output,
        }));
    }
    let footprints = acc.footprints.map(|path| {
        if let Some(reference) = acc.since {
            FootprintPlan::Select(FootprintSelect {
                path,
                source: FootprintSource::Since(reference),
            })
        } else if let Some(paths) = acc.changed {
            FootprintPlan::Select(FootprintSelect {
                path,
                source: FootprintSource::Changed(paths),
            })
        } else {
            FootprintPlan::Record(path)
        }
    });
    Ok(Parsed::Run(CliRun {
        time_budget,
        seed: acc.seed,
        filter: acc.filter,
        output: acc.output,
        color: acc.color,
        jobs: acc.jobs,
        verbose: acc.verbose,
        regressions: acc.regressions,
        worker_mode: acc.worker_mode,
        attempt_timeout: acc.attempt_timeout,
        footprints,
    }))
}

/// Apply `MainOptions` defaults to a parsed command line (not `--examples`),
/// producing a validated [`Action`] whose invalid combinations are
/// unrepresentable.
pub(super) fn apply_defaults(
    parsed: Result<Parsed, String>,
    options: &MainOptions,
    default_timeout: Option<Duration>,
) -> Result<Action, String> {
    match parsed? {
        Parsed::Help => Ok(Action::Help),
        Parsed::Version => Ok(Action::Version),
        Parsed::List { ignored, terse } => Ok(Action::List { ignored, terse }),
        Parsed::ListModules => Ok(Action::ListModules),
        Parsed::Examples(config) => Ok(Action::Examples(config)),
        Parsed::Run(mut cli) => {
            if let Some(directory) = &options.regressions {
                cli.regressions.get_or_insert_with(|| directory.clone());
            }
            let effective_mode = cli.worker_mode.unwrap_or(
                if options.processes || cli.footprints.is_some() {
                    WorkerMode::Processes
                } else {
                    WorkerMode::Threads
                },
            );
            let execution = match effective_mode {
                WorkerMode::Threads => {
                    let footprints = match cli.footprints {
                        None => None,
                        Some(FootprintPlan::Record(_)) => {
                            return Err(
                                "recording --footprints requires --worker-mode \
                                 processes"
                                    .to_string(),
                            );
                        }
                        Some(FootprintPlan::Select(select)) => Some(select),
                    };
                    if cli.attempt_timeout.is_some() {
                        return Err(
                            "--attempt-timeout requires --worker-mode processes"
                                .to_string(),
                        );
                    }
                    ExecutionPlan::Threads { footprints }
                }
                WorkerMode::Processes => ExecutionPlan::Processes {
                    attempt_timeout: cli.attempt_timeout.or(default_timeout),
                    footprints: cli.footprints,
                },
            };
            Ok(Action::Run(RunConfig {
                time_budget: cli.time_budget,
                seed: cli.seed,
                filter: cli.filter,
                output: cli.output,
                color: cli.color,
                jobs: cli.jobs.unwrap_or(1),
                verbose: cli.verbose,
                regressions: cli.regressions,
                execution,
            }))
        }
    }
}

/// Refuse the flags of how tests run with `--examples`, as minigun-py does.
fn check_examples(acc: &ParseAcc) -> Result<(), String> {
    let conflicting: Vec<&str> = [
        ("--time-budget", acc.given_budget.is_some()),
        ("--jobs", acc.jobs.is_some_and(|jobs| jobs != 1)),
        ("--regressions", acc.regressions.is_some()),
        ("--verbose", acc.verbose),
        ("--worker-mode", acc.worker_mode.is_some()),
        ("--attempt-timeout", acc.attempt_timeout.is_some()),
        ("--footprints", acc.footprints.is_some()),
        ("--since", acc.since.is_some()),
        ("--changed", acc.changed.is_some()),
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
/// would select every property silently.
fn check_combination(acc: &ParseAcc) -> Result<(), String> {
    let listing = acc.listing_flag();
    if acc.filter.ignored && acc.include_ignored {
        return Err("--ignored and --include-ignored cannot be given together"
            .to_string());
    }
    if let (Some(flag), Some(_)) = (listing, acc.examples) {
        return Err(format!("{flag} takes no --examples"));
    }
    if acc.since.is_some() && acc.changed.is_some() {
        return Err(
            "--since and --changed cannot be given together".to_string()
        );
    }
    if (acc.since.is_some() || acc.changed.is_some())
        && acc.footprints.is_none()
    {
        return Err("--since and --changed require --footprints".to_string());
    }
    let patterns = acc
        .filter
        .select
        .iter()
        .chain(&acc.filters)
        .chain(&acc.filter.skip);
    if patterns.into_iter().any(String::is_empty) {
        return Err("an empty pattern or filter would select every property"
            .to_string());
    }
    let selecting = !(acc.filters.is_empty()
        && acc.filter.select.is_empty()
        && acc.filter.skip.is_empty()
        && acc.filter.modules.is_empty()
        && acc.footprints.is_none());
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
    acc: &mut ParseAcc,
    flag: &str,
    text: &str,
) -> Result<(), String> {
    match flag {
        "--output" => {
            acc.output = Output::parse(text).ok_or_else(|| {
                format!("--output expects rich, quiet or json, got '{text}'")
            })?;
        }
        "--jobs" => acc.jobs = Some(jobs(text)?),
        "--examples" => acc.examples = Some(example_count(text)?),
        "--worker-mode" => {
            acc.worker_mode =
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
            acc.attempt_timeout =
                Some(positive_seconds("--attempt-timeout", seconds, text)?);
        }
        _ => {
            acc.color = Color::parse(text).ok_or_else(|| {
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
pub(super) fn positive_seconds(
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

#[cfg(test)]
mod tests {
    use super::{
        Action, ExecutionPlan, FootprintPlan, MainOptions, Parsed,
        apply_defaults, parse,
    };
    use crate::generate::{
        bools, bounded_strings, bounded_vecs, ints, one_of, tuples,
    };
    use crate::report::reproduce_flags;
    use std::time::Duration;

    /// POSIX shell word splitting for [`reproduce_flags`].
    fn split_shell_words(line: &str) -> Option<Vec<String>> {
        let mut words = Vec::new();
        let mut word = None::<String>;
        let mut quote = None::<char>;
        for c in line.chars() {
            match (quote, c) {
                (None, '\'' | '"') => {
                    quote = Some(c);
                    word.get_or_insert_with(String::new);
                }
                (Some(open), c) if c == open => quote = None,
                (Some('"'), '$' | '`' | '\\' | '!') => return None,
                (None, ' ') => words.extend(word.take()),
                (_, c) => word.get_or_insert_with(String::new).push(c),
            }
        }
        words.extend(word);
        Some(words)
    }

    #[test]
    fn reproduce_flags_round_trip_through_cli_parse() {
        let input = tuples((
            ints::<u64>(),
            bounded_strings(0, 14, "ab_ -'\"\\$\u{e9}"),
            bounded_strings(1, 20, "ab \"'\\$-\u{e9}\n="),
        ));
        crate::check_with_seed(
            crate::prop(
                "reproduce_flags parses back via cli::parse to the same target",
                input,
                |(seed, module, desc): (u64, String, String)| {
                    let rendered = reproduce_flags(seed, &module, &desc);
                    let Some(words) = split_shell_words(&rendered) else {
                        return false;
                    };
                    match parse(words, 30.0) {
                        Ok(Parsed::Run(cli)) => {
                            cli.seed == Some(seed)
                                && cli.filter.modules == vec![module]
                                && cli.filter.select == vec![desc]
                        }
                        _ => false,
                    }
                },
            )
            .attempts(150),
            31,
        );
    }

    fn action_invariants_hold(
        args: &[String],
        result: &Result<Action, String>,
    ) -> bool {
        let has_since = args.iter().any(|a| a == "--since");
        let has_changed = args.iter().any(|a| a == "--changed");
        let has_fp = args.iter().any(|a| a == "-f" || a == "--footprints");
        match result {
            Ok(Action::Run(cfg)) => {
                let fp_ok = match &cfg.execution {
                    ExecutionPlan::Threads { footprints } => {
                        footprints.is_none() || has_fp
                    }
                    ExecutionPlan::Processes {
                        footprints: Some(FootprintPlan::Record(_)),
                        ..
                    } => has_fp,
                    ExecutionPlan::Processes {
                        footprints: Some(FootprintPlan::Select(_)),
                        ..
                    } => has_fp && (has_since || has_changed),
                    ExecutionPlan::Processes {
                        footprints: None, ..
                    } => true,
                };
                cfg.jobs >= 1 && !cfg.time_budget.is_zero() && fp_ok
            }
            Ok(Action::Examples(ex)) => ex.count > 0,
            Err(_)
            | Ok(
                Action::Help
                | Action::Version
                | Action::List { .. }
                | Action::ListModules,
            ) => true,
        }
    }

    #[test]
    fn cli_flag_combinations_satisfy_invariants_and_never_panic() {
        let token = one_of(&[
            "-t",
            "5",
            "0",
            "-s",
            "42",
            "-m",
            "mod_a",
            "-k",
            "pat",
            "--skip",
            "bad",
            "--exact",
            "--ignored",
            "--include-ignored",
            "-o",
            "quiet",
            "json",
            "--verbose",
            "-j",
            "2",
            "auto",
            "-e",
            "1",
            "-r",
            "regs",
            "--worker-mode",
            "threads",
            "processes",
            "--attempt-timeout",
            "0.5",
            "-f",
            "fp.json",
            "--since",
            "main",
            "--changed",
            "src/a.rs",
            "--list",
            "-l",
            "--",
            "filter",
        ])
        .map(str::to_string);

        let input = tuples((bounded_vecs(0, 8, token), bools(), bools()));
        crate::check_with_seed(
            crate::prop(
                "arbitrary CLI token sequences satisfy parse and apply_defaults invariants",
                input,
                |(args, default_procs, has_default_timeout): (
                    Vec<String>,
                    bool,
                    bool,
                )| {
                    let opts = if default_procs {
                        MainOptions::new().processes(true)
                    } else {
                        MainOptions::new()
                    };
                    let default_to = (default_procs && has_default_timeout)
                        .then_some(Duration::from_secs(2));
                    let result = apply_defaults(
                        parse(args.clone(), 30.0),
                        &opts,
                        default_to,
                    );
                    action_invariants_hold(&args, &result)
                },
            )
            .attempts(300),
            37,
        );
    }
}
