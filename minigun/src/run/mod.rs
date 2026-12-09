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
//!   in `FILE` (see [`crate::footprint`]) using process mode, `-C
//!   instrument-coverage` and rustup's `llvm-tools` component. Defaults
//!   `--worker-mode` to `processes` unless `--worker-mode threads` is
//!   explicitly passed with `--since`/`--changed` (read-only selection);
//!   refused with `--examples`, `--list` and `--list-modules`;
//! - `--since REF`: run only properties reached by git changes since the
//!   merge base of `REF` and `HEAD` (see [`crate::changes`]). Mutually exclusive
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

mod check;
mod cli;
mod footprints;
mod select;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::budget::{PropertyPlan, TimeBudget, plan};
use crate::fixture;
use crate::parallel;
use crate::process::{self, FootprintRecorder, ProcessSummary};
use crate::regressions::{self, Regression, RegressionsError};
use crate::report::{
    ModuleReport, Output, Painter, Report, arguments_text, describe_changes,
    describe_found, examples_json, examples_text, exception_text, indent,
    short_of_limit,
};
use crate::search::CounterExample;
use crate::specify::{self, Outcome, Prop, Recorded, Spec, SpecificationError};

pub use check::{CheckOptions, check, check_with, check_with_seed};

use cli::{
    Action, ExamplesConfig, ExecutionPlan, RUN_NAME, RunConfig, USAGE,
    apply_defaults, parse, positive_seconds,
};
use footprints::{FootprintState, finalize_footprints, prepare_footprints};
use select::{Refusal, select_modules, select_properties};

/// A module of a run: its name and the function that builds its
/// specification.
pub type Module = (&'static str, fn() -> Spec);

/// A fresh run seed, from the clock and the process id. It is printed
/// in the run header, so the run can be repeated.
pub(super) fn fresh_seed() -> u64 {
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

/// The reporting of a harness run's properties as they run (`rich`, `quiet`,
/// or `json`).
struct RunReporter<'a> {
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
pub(super) enum Out {
    Stdout,
    #[cfg_attr(not(test), allow(dead_code))]
    Captured(String),
}

impl Out {
    /// Write `text` and end the line.
    pub(super) fn line(&mut self, text: &str) {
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

impl RunReporter<'_> {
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
        }
    }

    /// The new counterexample of the property that just ended was recorded
    /// in the regressions file `file`. Quiet and JSON reports say so at the
    /// end.
    fn recorded(&mut self, file: &str) {
        if self.output == Output::Rich {
            self.out.line(&self.painter.recorded(file));
        }
    }
}

/// The regressions of a run: what each property replays, and the file a
/// new counterexample of each is recorded in, as minigun-py's
/// `_Regressions`.
pub(super) struct Regressions {
    seed: u64,
    /// The regressions file of each property by description.
    files: BTreeMap<String, PathBuf>,
    /// The recorded draws of each property by description.
    pub(super) recorded: BTreeMap<String, Vec<Recorded>>,
    /// Where each property's new counterexample was recorded.
    recorded_in: BTreeMap<String, String>,
    /// Files that could not be written.
    pub(super) errors: Vec<String>,
}

impl Regressions {
    /// Load the regressions file of each specification of `files`,
    /// refusing one that cannot be read or records a property its
    /// specification does not define.
    pub(super) fn load<'s>(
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
    /// a new one the run drew, and notify `on_recorded` with `(desc, file)`.
    ///
    /// # Panics
    ///
    /// When the failing attempt is discarded when drawn again: the
    /// property's generators are not deterministic.
    pub(super) fn record(
        &mut self,
        prop: &Prop,
        outcome: &Outcome,
        mut on_recorded: impl FnMut(&str, &str),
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
                on_recorded(&outcome.desc, &file);
                self.recorded_in.insert(outcome.desc.clone(), file);
            }
            Ok(false) => {}
            Err(error) => self.errors.push(error.message().to_string()),
        }
    }
}

/// The reporting of a run's properties as [`parallel::evaluate`] hands
/// them over, opening and closing their modules in order.
struct RunSink<'a> {
    reporter: RunReporter<'a>,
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
            regressions.record(prop, &outcome, |_, file| {
                self.reporter.recorded(file);
            });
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
        positive_seconds(
            "main!'s attempt_timeout",
            seconds,
            &seconds.to_string(),
        )
        .unwrap_or_else(|message| panic!("{message}"))
    });
    let parsed = parse(std::env::args().skip(1), default_budget);
    match apply_defaults(parsed, options, default_timeout) {
        Ok(Action::Help) => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        Ok(Action::Version) => {
            println!("{}", version());
            ExitCode::SUCCESS
        }
        Ok(Action::List { ignored, terse }) => {
            print!("{}", list(ignored, terse));
            ExitCode::SUCCESS
        }
        Ok(Action::ListModules) => exit_code(list_modules(modules)),
        Ok(Action::Run(config)) => exit_code(run(modules, &config)),
        Ok(Action::Examples(config)) => {
            exit_code(show_examples(modules, &config, &mut Out::Stdout))
        }
        Err(message) => {
            eprintln!("error: {message}\n\n{USAGE}");
            ExitCode::from(2)
        }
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

/// Show the arguments of the first `config.count` attempts of each property
/// `config` selects in `modules`, as a run with its seed draws them,
/// without evaluating any law, as minigun-py's `show_examples`; whether
/// every selected property's arguments were drawn. Errors a run reports
/// before it starts, a broken module and a generator that discards
/// nearly every draw are printed instead and fail.
fn show_examples(
    modules: &[Module],
    config: &ExamplesConfig,
    out: &mut Out,
) -> bool {
    fixture::scope(|| show_examples_scoped(modules, config, out))
}

fn show_examples_scoped(
    modules: &[Module],
    config: &ExamplesConfig,
    out: &mut Out,
) -> bool {
    let fail = |errors: Vec<String>, out: &mut Out| {
        for error in errors {
            out.line(&format!("ERROR {error}"));
        }
        false
    };
    let seed = config.seed.unwrap_or_else(fresh_seed);
    let modules = match select_modules(modules, &config.filter.modules) {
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
    let specs = match select_properties(specs, &config.filter) {
        // No property is ignored, so --ignored shows none.
        Ok(_) if config.filter.ignored => Vec::new(),
        Ok(specs) => specs,
        Err(errors) => return fail(errors, out),
    };
    let mut shown = Vec::new();
    for (name, spec) in &specs {
        for prop in specify::collect(spec) {
            match specify::first_arguments(prop, config.count, seed) {
                Ok(examples) => shown.push((*name, prop.desc(), examples)),
                Err(error) => return fail(vec![error.to_string()], out),
            }
        }
    }
    out.line(&if config.output == Output::Json {
        examples_json(seed, &shown)
    } else {
        examples_text(seed, &shown)
    });
    true
}

/// Run `modules` with `config`; whether every module holds.
fn run(modules: &[Module], config: &RunConfig) -> bool {
    let painter = Painter::detect(config.color);
    run_to(modules, config, painter, &mut Out::Stdout)
}

/// Run `modules` with `config`, drawing the rich report with `painter`
/// and writing stdout's report to `out`; whether every module holds.
fn run_to(
    modules: &[Module],
    config: &RunConfig,
    painter: Painter,
    out: &mut Out,
) -> bool {
    fixture::scope(|| run_to_scoped(modules, config, painter, out))
}

fn emit_broken_modules(
    broken: &[(&str, &String)],
    output: Output,
    painter: Painter,
    out: &mut Out,
) {
    // On stderr under quiet and JSON, so stdout holds their report.
    for (name, message) in broken {
        let line = format!("BROKEN [{name}] its spec() panicked: {message}");
        if output == Output::Rich {
            out.line(&painter.broken(&line));
        } else {
            eprintln!("{line}");
        }
    }
}

struct PreparedRun<'a> {
    modules: Vec<Module>,
    built: Vec<(&'static str, Result<Spec, String>)>,
    specs: Vec<(&'a str, Spec)>,
    all_module_props: BTreeMap<String, BTreeSet<String>>,
    regressions: Option<Regressions>,
    fp_state: FootprintState,
}

fn prepare_run(
    modules: &[Module],
    config: &RunConfig,
    seed: u64,
    painter: Painter,
    out: &mut Out,
) -> Option<PreparedRun<'static>> {
    // Every module defined, run or not, owns its regressions file.
    let defined: Vec<&str> = modules.iter().map(|(name, _)| *name).collect();
    let selected = match select_modules(modules, &config.filter.modules) {
        Ok(modules) => modules,
        Err(refusal) => {
            refuse(refusal, out);
            return None;
        }
    };
    let built = build(&selected);
    let broken: Vec<(&str, &String)> = built
        .iter()
        .filter_map(|(name, spec)| Some((*name, spec.as_ref().err()?)))
        .collect();
    let specs: Vec<(&'static str, Spec)> = built
        .iter()
        .filter_map(|(name, spec)| Some((*name, spec.as_ref().ok()?.clone())))
        .collect();
    let all: Vec<Spec> = specs.iter().map(|(_, spec)| spec.clone()).collect();
    if let Err(error) = check_run_unique(&all) {
        emit_broken_modules(&broken, config.output, painter, out);
        refuse((vec![error.to_string()], None), out);
        return None;
    }
    // Every module's file is read and checked against all its
    // properties, selected or not, before any property runs.
    let loaded = config.regressions.as_deref().map(|directory: &Path| {
        regressions::check_modules(directory, defined.iter().copied())?;
        let files = specs.iter().map(|(name, spec)| {
            (spec, regressions::module_file(directory, name))
        });
        Regressions::load(seed, files)
    });
    let regressions = match loaded.transpose() {
        Ok(regressions) => regressions,
        Err(error) => {
            emit_broken_modules(&broken, config.output, painter, out);
            refuse((vec![error.message().to_string()], None), out);
            return None;
        }
    };
    let all_module_props = specs
        .iter()
        .map(|(name, spec)| {
            let descs = specify::collect(spec)
                .into_iter()
                .map(|p| p.desc().to_string())
                .collect();
            ((*name).to_string(), descs)
        })
        .collect();
    let specs = match select_properties(specs, &config.filter) {
        Ok(specs) => specs,
        Err(errors) => {
            emit_broken_modules(&broken, config.output, painter, out);
            refuse((errors, None), out);
            return None;
        }
    };
    let (specs, fp_state) = match prepare_footprints(specs, &config.execution) {
        Ok(pair) => pair,
        Err(error) => {
            emit_broken_modules(&broken, config.output, painter, out);
            refuse((vec![error], None), out);
            return None;
        }
    };
    Some(PreparedRun {
        modules: selected,
        built,
        specs,
        all_module_props,
        regressions,
        fp_state,
    })
}

struct RunContext<'a> {
    built: &'a [(&'static str, Result<Spec, String>)],
    seed: u64,
    config: &'a RunConfig,
    started: Instant,
    painter: Painter,
}

impl RunContext<'_> {
    fn finish(
        &self,
        plans: Vec<PropertyPlan>,
        eval: EvalSummary,
        changes: Option<crate::report::ChangesReport>,
        extra_errors: Vec<String>,
        out: &mut Out,
    ) -> bool {
        let mut report = Report {
            seed: self.seed,
            time_budget: self.config.time_budget,
            plans,
            verbose: self.config.verbose,
            started: self.started,
            captured: eval.captured,
            changes,
            ..assemble(self.built, eval.modules, eval.regressions)
        };
        report.errors.extend(extra_errors);
        finish(&report, self.config.output, self.painter, out)
    }
}

fn run_to_scoped(
    modules: &[Module],
    config: &RunConfig,
    painter: Painter,
    out: &mut Out,
) -> bool {
    let started = Instant::now();
    let seed = config.seed.unwrap_or_else(fresh_seed);
    let output = config.output;
    let Some(mut prepared) = prepare_run(modules, config, seed, painter, out)
    else {
        return false;
    };
    let ctx = RunContext {
        built: &prepared.built,
        seed,
        config,
        started,
        painter,
    };
    let broken: Vec<(&str, &String)> = prepared
        .built
        .iter()
        .filter_map(|(name, spec)| Some((*name, spec.as_ref().err()?)))
        .collect();
    if config.filter.ignored {
        // A broken module fails the run whatever runs.
        emit_broken_modules(&broken, output, painter, out);
        if output == Output::Rich {
            out.line("minigun: no property is ignored, so --ignored runs none");
        }
        return ctx.finish(
            Vec::new(),
            EvalSummary::default(),
            None,
            Vec::new(),
            out,
        );
    }
    let props: Vec<Prop> = prepared
        .specs
        .iter()
        .flat_map(|(_, spec)| specify::collect(spec).into_iter().cloned())
        .collect();
    let prop_refs: Vec<&Prop> = props.iter().collect();
    let plans = plan(&prop_refs);
    if output == Output::Rich {
        out.line(&painter.header(seed, config.time_budget, &plans));
        if let Some(cr) = prepared.fp_state.changes_report() {
            out.line(&describe_changes(
                &cr.changes,
                &cr.selection,
                cr.considered,
            ));
        }
    }
    emit_broken_modules(&broken, output, painter, out);
    if prepared.specs.is_empty() && prepared.fp_state.changes_report().is_some()
    {
        let changes_rep = prepared.fp_state.into_changes_report();
        let empty = EvalSummary {
            regressions: prepared.regressions.take(),
            ..EvalSummary::default()
        };
        return ctx.finish(plans, empty, changes_rep, Vec::new(), out);
    }
    let recorder = prepared.fp_state.take_recorder();
    let eval = evaluate_modules(
        EvalRun {
            modules: &prepared.modules,
            specs: &prepared.specs,
            props: &props,
            seed,
            config,
            plans: &plans,
            painter,
            regressions: prepared.regressions.take(),
            footprints: recorder,
        },
        out,
    );
    let mut fp_errors = Vec::new();
    let prop_modules: BTreeMap<String, String> = prepared
        .specs
        .iter()
        .flat_map(|(name, spec)| {
            specify::collect(spec)
                .into_iter()
                .map(move |p| (p.desc().to_string(), (*name).to_string()))
        })
        .collect();
    let changes_rep = finalize_footprints(
        std::mem::replace(&mut prepared.fp_state, FootprintState::Inactive),
        &eval.process_summary,
        &prop_modules,
        &prepared.all_module_props,
        !props.is_empty(),
        &mut fp_errors,
    );
    if output == Output::Rich
        && let Some(note) =
            changes_rep.as_ref().and_then(|cr| cr.note.as_deref())
    {
        out.line(note);
    }
    ctx.finish(plans, eval, changes_rep, fp_errors, out)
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
    }
    report.holds()
}

struct EvalRun<'a> {
    modules: &'a [Module],
    specs: &'a [(&'static str, Spec)],
    props: &'a [Prop],
    seed: u64,
    config: &'a RunConfig,
    plans: &'a [PropertyPlan],
    painter: Painter,
    regressions: Option<Regressions>,
    footprints: Option<FootprintRecorder>,
}

#[derive(Default)]
struct EvalSummary {
    modules: Vec<ModuleReport>,
    regressions: Option<Regressions>,
    captured: BTreeMap<String, String>,
    process_summary: ProcessSummary,
}

/// Evaluate the properties of `run.specs`, built by `run.modules`, within the
/// run's budget, `run.config.jobs` at once, reporting as `run.config.output`
/// asks.
fn evaluate_modules(run: EvalRun<'_>, out: &mut Out) -> EvalSummary {
    let jobs = run.config.jobs;
    let mut entries = Vec::new();
    let mut owners = Vec::new();
    for (index, (name, spec)) in run.specs.iter().enumerate() {
        let build = run
            .modules
            .iter()
            .find(|(module, _)| module == name)
            .expect("each specification was built by a module")
            .1;
        for (prop, negated) in specify::leaves(spec) {
            let recorded = run
                .regressions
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
        run.specs.iter().map(|(name, _)| *name).collect();
    let budget =
        RefCell::new(TimeBudget::new(run.config.time_budget, run.plans, jobs));
    let mut sink = RunSink {
        reporter: RunReporter {
            module: "",
            seed: run.seed,
            output: run.config.output,
            painter: run.painter,
            verbose: run.config.verbose,
            plans: run.plans,
            out,
            outcomes: Vec::new(),
        },
        names: module_names.clone(),
        entries: owners,
        opened: 0,
        modules: Vec::new(),
        props: run.props.iter().map(|prop| (prop.desc(), prop)).collect(),
        regressions: run.regressions,
        pending_captured: None,
        captured: BTreeMap::new(),
    };
    let process_summary = match run.config.execution {
        ExecutionPlan::Threads { .. } => {
            parallel::evaluate(
                run.seed,
                &entries,
                jobs,
                &mut |desc| budget.borrow_mut().allowance(desc),
                &mut |desc| budget.borrow_mut().finished(desc),
                &mut sink,
            );
            ProcessSummary::default()
        }
        ExecutionPlan::Processes {
            attempt_timeout, ..
        } => process::evaluate(
            process::ProcessConfig {
                seed: run.seed,
                module_names: &module_names,
                entries: &entries,
                jobs,
                attempt_timeout,
                footprints: run.footprints,
            },
            &mut |desc| budget.borrow_mut().allowance(desc),
            &mut |desc| budget.borrow_mut().finished(desc),
            &mut sink,
        ),
    };
    if !run.specs.is_empty() {
        sink.enter(run.specs.len() - 1);
    }
    sink.close();
    EvalSummary {
        modules: sink.modules,
        regressions: sink.regressions,
        captured: sink.captured,
        process_summary,
    }
}

#[cfg(test)]
mod tests {
    use super::cli::{
        Action, CliRun, ExamplesConfig, ExecutionPlan, Parsed, apply_defaults,
        parse,
    };
    use super::footprints::FootprintState;
    use super::{Module, Output, select_modules, select_properties};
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
        let directory =
            |args: &[&str]| match apply_defaults(parsed(args), &with_dir, None)
            {
                Ok(Action::Run(config)) => config.regressions,
                other => panic!("{args:?} gave {other:?}"),
            };
        assert_eq!(directory(&[]), Some("tests/regressions".into()));
        assert_eq!(directory(&["-r", "other"]), Some("other".into()));
        // --examples refuses only a command line's --regressions, and
        // gets no directory.
        assert!(matches!(
            apply_defaults(
                parsed(&["-e", "1"]),
                &super::MainOptions::new().regressions("dir"),
                None,
            ),
            Ok(Action::Examples(ExamplesConfig { count: 1, .. }))
        ));
        assert!(matches!(
            apply_defaults(parsed(&[]), &super::MainOptions::new(), None),
            Ok(Action::Run(config))
                if config.regressions.is_none()
                    && matches!(
                        config.execution,
                        ExecutionPlan::Threads { footprints: None }
                    )
        ));
    }

    #[test]
    fn worker_mode_and_attempt_timeout_flags_and_defaults() {
        use super::MainOptions;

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
            Ok(Action::Run(config))
                if matches!(
                    config.execution,
                    ExecutionPlan::Processes {
                        attempt_timeout: Some(d),
                        ..
                    } if d == Duration::from_millis(500)
                )
        ));

        // processes = true target uses process mode + default timeout, and
        // allows --attempt-timeout without repeating --worker-mode.
        assert!(matches!(
            apply_defaults(parsed(&[]), &proc_opts, default_to),
            Ok(Action::Run(config))
                if matches!(
                    config.execution,
                    ExecutionPlan::Processes {
                        attempt_timeout,
                        ..
                    } if attempt_timeout == default_to
                )
        ));
        assert!(matches!(
            apply_defaults(
                parsed(&["--attempt-timeout", "0.25"]),
                &proc_opts,
                default_to,
            ),
            Ok(Action::Run(config))
                if matches!(
                    config.execution,
                    ExecutionPlan::Processes {
                        attempt_timeout: Some(d),
                        ..
                    } if d == Duration::from_millis(250)
                )
        ));

        // --worker-mode threads overrides processes = true and drops default
        // timeout cleanly (for attaching a debugger).
        assert!(matches!(
            apply_defaults(
                parsed(&["--worker-mode", "threads"]),
                &proc_opts,
                default_to,
            ),
            Ok(Action::Run(config))
                if matches!(config.execution, ExecutionPlan::Threads { .. })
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
    }

    #[test]
    fn worker_mode_and_attempt_timeout_reject_invalid_and_examples() {
        use super::MainOptions;
        let proc_opts = MainOptions::new().processes(true).attempt_timeout(2.0);
        let default_to = Some(Duration::from_secs(2));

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
            Ok(Action::Examples(ExamplesConfig { count: 1, .. }))
        ));
    }

    #[test]
    fn footprints_flags_and_change_selection() {
        use super::MainOptions;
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
            Ok(Action::Run(config))
                if matches!(config.execution, ExecutionPlan::Processes { .. })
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
            Ok(Action::Run(config))
                if matches!(
                    config.execution,
                    ExecutionPlan::Threads {
                        footprints: Some(_)
                    }
                )
        ));
    }

    #[test]
    fn change_selection_runs_selected_properties_and_reports_json() {
        use super::{MainOptions, Out, Painter, run_to};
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
        let Ok(Action::Run(config)) = apply_defaults(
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
            run_to(modules, &config, Painter::detect(Color::Never), &mut out);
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
        let expected = Parsed::Run(CliRun {
            time_budget: Duration::from_secs(5),
            seed: Some(42),
            ..CliRun::default()
        });
        assert_eq!(
            parsed(&["--time-budget", "5", "--seed", "42"]),
            Ok(expected)
        );
        let expected = Parsed::Run(CliRun {
            time_budget: Duration::from_millis(2500),
            seed: Some(7),
            ..CliRun::default()
        });
        assert_eq!(parsed(&["-t", "2.5", "-s", "7"]), Ok(expected));
        let expected = Parsed::Run(CliRun {
            time_budget: Duration::from_secs(1),
            seed: None,
            ..CliRun::default()
        });
        assert_eq!(parsed(&["--time-budget=1"]), Ok(expected));
        assert_eq!(
            parsed(&[]),
            Ok(Parsed::Run(CliRun {
                time_budget: Duration::from_secs(30),
                ..CliRun::default()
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
        assert_eq!(settings.filter.modules, ["a", "b"]);
        assert_eq!(settings.filter.select, ["x", "y", "sort"]);
        assert_eq!(settings.filter.exact, Vec::<String>::new());
        let settings = run(&["minigun", "--nocapture", "--exact", "-k", "x"]);
        assert_eq!(settings.filter.select, ["x"]);
        assert_eq!(settings.filter.exact, ["minigun"]);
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
            CliRun {
                time_budget: Duration::from_secs(30),
                ..CliRun::default()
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
        assert!(run(&["--ignored"]).filter.ignored);
        // Options end at --; a lone - is a filter.
        let settings = run(&["-k", "a", "--", "-m", "--seed", "-"]);
        assert_eq!(settings.filter.select, ["a", "-m", "--seed", "-"]);
        assert_eq!(run(&["-"]).filter.select, ["-"]);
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
        let modules = select_modules(&MODULES, &settings.filter.modules)
            .map_err(|(errors, _)| errors)?;
        let specs =
            modules.iter().map(|&(name, spec)| (name, spec())).collect();
        select_properties(specs, &settings.filter).map(|specs| {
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
        let Ok(Action::Run(config)) =
            apply_defaults(parsed(args), &super::MainOptions::new(), None)
        else {
            panic!("{args:?} parse as a run");
        };
        let painter = crate::report::Painter {
            styled: false,
            width: 80,
        };
        let mut out = super::Out::Captured(String::new());
        let holds = super::run_to(modules, &config, painter, &mut out);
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
        let Ok(Parsed::Examples(config)) = parsed(args) else {
            panic!("{args:?} parse as --examples");
        };
        let mut out = super::Out::Captured(String::new());
        let shown = super::show_examples(modules, &config, &mut out);
        let super::Out::Captured(text) = out else {
            unreachable!()
        };
        (shown, text)
    }

    #[test]
    fn examples_take_a_positive_count_and_refuse_running_flags() {
        let examples = |args: &[&str]| match parsed(args) {
            Ok(Parsed::Examples(config)) => Ok((config.count, config.seed)),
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
                    super::check::check_to(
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
                        super::check::check_to(&fail_spec, &opts, &mut out)
                            .is_err()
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
                        let _ = super::check::check_to(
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

        let make_state = || FootprintState::Record {
            path: fp_path.clone(),
            root: dir.clone(),
            existing: BTreeMap::new(),
            recorder: None,
        };

        let mut errors = Vec::new();
        let no_profraw = super::ProcessSummary {
            any_no_profraw: true,
            ..super::ProcessSummary::default()
        };
        let cr = super::finalize_footprints(
            make_state(),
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
            make_state(),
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
        let make_state = || FootprintState::Select {
            path: fp_path.clone(),
            root: dir.clone(),
            existing: BTreeMap::new(),
            recorder: None,
            changes_report: Box::new(crate::report::ChangesReport {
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
            make_state(),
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
            make_state(),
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
