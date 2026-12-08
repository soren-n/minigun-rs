//! Reports: how a run writes its outcomes.
//!
//! The harness writes one of three reports, chosen with `-o` or
//! `--output`:
//!
//! - `rich`, the default: minigun-py's rich report, drawn with box
//!   characters and coloured on a terminal (see below): the run header
//!   and the table of properties, a progress line per property with its
//!   label distribution, each counterexample as it is found and each
//!   failure with the flags that reproduce it, a summary per module, the
//!   summary table, the verdict panel, and last the verdict line,
//!   `Tests: PASS` or `Tests: FAIL`;
//! - `quiet`: the verdict, then each failure, why it failed and the flags
//!   that reproduce it;
//! - `json`: one JSON document with minigun-py's schema, printed at the
//!   end.
//!
//! With `--verbose`, a failure shows its shrink path ([`describe_path`]):
//! in a panel of the rich report, indented in the quiet one, and in the
//! JSON report as each counterexample's `path`, every step's arguments.
//!
//! `--examples` prints no report: the arguments of each selected
//! property's first attempts, as text or, under `-o json`, a JSON
//! document, as minigun-py's `show_examples`.
//!
//! Counterexamples are announced as they are found, before they are
//! shrunk: in the rich report on stdout, in the others on stderr, where
//! broken modules are reported too, so stdout holds the report alone
//! (errors that stop a run before it starts are printed as text in
//! every report).
//!
//! The rich report is coloured when stdout is a terminal and `NO_COLOR`
//! is unset or empty, or as `--color always` or `never` says. Uncoloured
//! it has the layout and text of minigun-py's but for a few details: its
//! width is `COLUMNS` or 80 rather than the terminal's, a line too long
//! for a panel widens the panel rather than wraps, the verdict panel
//! names broken modules, and the verdict line follows it. On
//! the legacy Windows console, which shows escape codes unless a program
//! turns their processing on (std cannot, and minigun has no unsafe
//! code), set `NO_COLOR` or pass `--color never`; Windows Terminal shows
//! colours.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::budget::PropertyPlan;
use crate::footprint::{Changes, Selection};
use crate::json::Json;
use crate::search::{Argument, CounterExample, Failure};
use crate::specify::{Example, Outcome, general};

mod rich;

pub(crate) use rich::{Color, Painter};

/// A run's report, `-o`/`--output`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Output {
    /// minigun-py's rich report.
    #[default]
    Rich,
    /// The report of [`check`](crate::check), not an `--output` mode: each
    /// counterexample on stderr as it is found, and each label
    /// distribution and failure on stdout as its property ends.
    Plain,
    /// The verdict, then each failure.
    Quiet,
    /// One JSON document, printed at the end.
    Json,
}

impl Output {
    /// The report `text` names: `rich`, `quiet` or `json`.
    pub(crate) fn parse(text: &str) -> Option<Output> {
        match text {
            "rich" => Some(Output::Rich),
            "quiet" => Some(Output::Quiet),
            "json" => Some(Output::Json),
            _ => None,
        }
    }
}

/// Common Unix signal names on the current target.
///
/// Signal numbers for `SIGBUS` and `SIGSYS` vary across OSes and some
/// architectures (Linux MIPS/SPARC/Alpha use 10/12; x86/ARM/RISC-V/etc. use
/// 7/31).
fn signal_name(signal: i32) -> Option<&'static str> {
    match signal {
        4 => Some("SIGILL"),
        5 => Some("SIGTRAP"),
        6 => Some("SIGABRT"),
        8 => Some("SIGFPE"),
        9 => Some("SIGKILL"),
        11 => Some("SIGSEGV"),
        13 => Some("SIGPIPE"),
        15 => Some("SIGTERM"),
        #[cfg(all(
            any(target_os = "linux", target_os = "android"),
            not(any(
                target_arch = "mips",
                target_arch = "mips64",
                target_arch = "sparc",
                target_arch = "sparc64"
            ))
        ))]
        7 => Some("SIGBUS"),
        #[cfg(all(
            any(target_os = "linux", target_os = "android"),
            not(any(
                target_arch = "mips",
                target_arch = "mips64",
                target_arch = "sparc",
                target_arch = "sparc64"
            ))
        ))]
        31 => Some("SIGSYS"),
        #[cfg(any(
            target_os = "macos",
            target_os = "freebsd",
            target_os = "openbsd",
            target_os = "netbsd"
        ))]
        10 => Some("SIGBUS"),
        #[cfg(any(
            target_os = "macos",
            target_os = "freebsd",
            target_os = "openbsd",
            target_os = "netbsd"
        ))]
        12 => Some("SIGSYS"),
        _ => None,
    }
}

/// Common Windows NTSTATUS exception names for abnormal process exit codes.
fn ntstatus_name(raw: u32) -> Option<&'static str> {
    match raw {
        0xC000_0005 => Some("STATUS_ACCESS_VIOLATION"),
        0xC000_001D => Some("STATUS_ILLEGAL_INSTRUCTION"),
        0xC000_0094 => Some("STATUS_INTEGER_DIVIDE_BY_ZERO"),
        0xC000_00FD => Some("STATUS_STACK_OVERFLOW"),
        0xC000_0409 => Some("STATUS_STACK_BUFFER_OVERRUN"),
        _ => None,
    }
}

/// The text of a failure, after "A test case of "desc" ".
pub(crate) fn describe_failure_kind(failure: &Failure) -> String {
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
        Failure::Crash {
            signal: Some(signal),
            ..
        } => match signal_name(*signal) {
            Some(name) => format!("crashed with signal {signal} ({name})"),
            None => format!("crashed with signal {signal}"),
        },
        Failure::Crash {
            signal: None,
            code: Some(code),
        } => {
            let raw = code.cast_unsigned();
            match ntstatus_name(raw) {
                Some(name) => {
                    format!("crashed with status 0x{raw:08X} ({name})")
                }
                None => format!("exited with status {code}"),
            }
        }
        Failure::Crash {
            signal: None,
            code: None,
        } => "crashed".to_string(),
        Failure::Timeout { limit } => {
            format!("timed out after {}s", general(limit.as_secs_f64()))
        }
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
    argument_lines(&example.arguments)
}

/// Whether drawn arguments are none: no names and the unit value, as the
/// arguments of a property without parameters.
fn no_arguments(args: &str, arguments: &[Argument]) -> bool {
    arguments.is_empty() && args == "()"
}

/// The text `--examples` prints: the seed, then for each property its
/// module and description and each example's arguments, as minigun-py's
/// `show_examples` prints them.
pub(crate) fn examples_text(
    seed: u64,
    shown: &[(&str, &str, Vec<Example>)],
) -> String {
    let mut text = format!("Seed: {seed}");
    for (module, desc, examples) in shown {
        let _ = write!(text, "\n\n[{module}] {desc}");
        for (index, example) in examples.iter().enumerate() {
            let arguments = if no_arguments(&example.args, &example.arguments) {
                "(no arguments)".to_string()
            } else if example.arguments.is_empty() {
                example.args.clone()
            } else {
                argument_lines(&example.arguments)
            };
            let _ = write!(
                text,
                "\n  Example {}:\n{}",
                index + 1,
                indent(&indent(&arguments))
            );
        }
    }
    text
}

/// The JSON document `--examples` prints, as minigun-py's: the seed, then
/// for each property its module, description and examples, each example
/// an object of its arguments' texts.
pub(crate) fn examples_json(
    seed: u64,
    shown: &[(&str, &str, Vec<Example>)],
) -> String {
    let properties = shown
        .iter()
        .map(|(module, desc, examples)| {
            Json::Object(vec![
                ("module".into(), Json::Str((*module).to_string())),
                ("name".into(), Json::Str((*desc).to_string())),
                (
                    "examples".into(),
                    Json::Array(
                        examples
                            .iter()
                            .map(|example| {
                                arguments_json(
                                    &example.arguments,
                                    &example.args,
                                )
                            })
                            .collect(),
                    ),
                ),
            ])
        })
        .collect();
    let document = Json::Object(vec![
        ("seed".into(), Json::Int(seed)),
        ("properties".into(), Json::Array(properties)),
    ]);
    let mut text = String::new();
    document.write(&mut text, 0);
    text
}

/// `arguments` as `name = value` lines, a value of several lines indented
/// below its name.
fn argument_lines(arguments: &[Argument]) -> String {
    arguments
        .iter()
        .map(|argument| match &argument.pretty {
            Some(pretty) => format!("{} =\n{}", argument.name, indent(pretty)),
            None => format!("{} = {}", argument.name, argument.value),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The shrink path of a counterexample, as minigun-py's `describe_path`:
/// the arguments first found, then at each accepted shrink step the
/// arguments it changed; `None` when it took no step, or has no path, as
/// a counterexample announced before shrinking.
///
/// ```text
/// Shrink path, 2 steps:
/// found:
///   x = 7
///   xs = [1, 2, 3]
/// step 1:
///   x = 3
/// step 2:
///   xs = [1, 2]
/// ```
///
/// A property that does not name its arguments shows them as one value
/// at each step.
#[must_use]
pub fn describe_path(example: &CounterExample) -> Option<String> {
    let named = !example.path_arguments.is_empty();
    let steps = if named {
        example.path_arguments.len()
    } else {
        example.path.len()
    };
    if steps < 2 {
        return None;
    }
    // The arguments of a step that differ from the step before it.
    let changed = |step: usize| -> String {
        let text = if named {
            let before = &example.path_arguments[step - 1];
            let changed: Vec<Argument> = example.path_arguments[step]
                .iter()
                .filter(|argument| {
                    !before.iter().any(|earlier| {
                        earlier.name == argument.name
                            && earlier.value == argument.value
                    })
                })
                .cloned()
                .collect();
            argument_lines(&changed)
        } else if example.path[step] == example.path[step - 1] {
            String::new()
        } else {
            example.path[step].clone()
        };
        if text.is_empty() {
            "(the arguments print as before)".to_string()
        } else {
            text
        }
    };
    let found = if named {
        argument_lines(&example.path_arguments[0])
    } else {
        example.path[0].clone()
    };
    let mut blocks = vec![
        format!(
            "Shrink path, {} step{}:",
            steps - 1,
            if steps == 2 { "" } else { "s" }
        ),
        format!("found:\n{}", indent(&found)),
    ];
    for step in 1..steps {
        blocks.push(format!("step {step}:\n{}", indent(&changed(step))));
    }
    Some(blocks.join("\n"))
}

/// One paragraph announcing a counterexample found, before shrinking.
pub(crate) fn describe_found(desc: &str, example: &CounterExample) -> String {
    format!(
        "A test case of \"{desc}\" {} on attempt {}; shrinking the counter \
         example:\n{}",
        describe_failure_kind(&example.failure),
        example.attempt + 1,
        format_arguments(example)
    )
}

/// Why an outcome did not hold: its error, its counterexample, or both,
/// a paragraph each, as minigun-py's `describe_failure`.
#[must_use]
pub fn describe_outcome(outcome: &Outcome) -> String {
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
        if let Some(seed) = example.seed {
            let _ = write!(
                text,
                "\nIt replays a recorded failure: attempt {} of seed {seed}.",
                example.attempt + 1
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

/// Every line of `text` indented by two spaces, but for lines of
/// whitespace only, as Python's `textwrap.indent`.
pub(crate) fn indent(text: &str) -> String {
    text.lines()
        .map(|line| {
            if line.trim().is_empty() {
                line.to_string()
            } else {
                format!("  {line}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The command line flags that run one property of a run again: the
/// seed, its module and its description as the selection, quoted for a
/// POSIX shell, as minigun-py's `reproduce_flags`. A selected property
/// draws what it draws in the full run, so it fails again on the same
/// attempt. The values are attached with `=`, so one starting with a
/// dash is not taken for a flag. They are the harness's flags: pass them
/// after `cargo test --test NAME --`. In `cmd.exe` or PowerShell, quote
/// the description as that shell does instead.
#[must_use]
pub fn reproduce_flags(seed: u64, module: &str, desc: &str) -> String {
    format!(
        "--seed {seed} --modules={} --select={}",
        shell_quote(module),
        shell_quote(desc)
    )
}

/// `text` quoted for a POSIX shell, as Python's `shlex.quote`: as it is
/// when every character is safe, else in single quotes.
fn shell_quote(text: &str) -> String {
    let safe = |c: char| c.is_ascii_alphanumeric() || "@%+=:,./-_".contains(c);
    if !text.is_empty() && text.chars().all(safe) {
        return text.to_string();
    }
    format!("'{}'", text.replace('\'', "'\"'\"'"))
}

/// The attempt limit of a property, planned in `plans`, that held without
/// reaching it, as one whose time share ran out: it passed without
/// trying as much of its domain as it is worth.
pub(crate) fn short_of_limit(
    plans: &[PropertyPlan],
    outcome: &Outcome,
) -> Option<usize> {
    let plan = plans.iter().find(|plan| plan.desc == outcome.desc)?;
    (outcome.holds
        && outcome.counter_example.is_none()
        && outcome.attempts < plan.attempt_limit)
        .then_some(plan.attempt_limit)
}

/// The outcomes of one module of a run.
pub(crate) struct ModuleReport {
    /// The module's name.
    pub(crate) name: String,
    /// Its properties' outcomes, in evaluation order.
    pub(crate) outcomes: Vec<Outcome>,
    /// Whether its `spec()` panicked, so it has no outcomes and fails.
    pub(crate) broken: bool,
}

impl ModuleReport {
    fn failed(&self) -> usize {
        self.outcomes
            .iter()
            .filter(|outcome| !outcome.holds)
            .count()
    }

    fn holds(&self) -> bool {
        !self.broken && self.failed() == 0
    }

    fn duration(&self) -> Duration {
        self.outcomes.iter().map(|outcome| outcome.duration).sum()
    }
}

/// Change-selection summary attached to a [`Report`].
#[derive(Clone, Debug)]
pub(crate) struct ChangesReport {
    pub(crate) changes: Changes,
    pub(crate) selection: Selection,
    pub(crate) considered: usize,
    pub(crate) note: Option<String>,
}

/// Human-readable description of a footprint-based change selection,
/// matching `minigun-py`'s `describe_changes`.
#[must_use]
pub(crate) fn describe_changes(
    changes: &Changes,
    selection: &Selection,
    considered: usize,
) -> String {
    let file_count = changes.files.len();
    let files = format!(
        "{file_count} {}",
        if file_count == 1 {
            "changed file"
        } else {
            "changed files"
        }
    );
    let count = selection.selected.len();
    let verb = if file_count == 1 { "reaches" } else { "reach" };
    let reach = if count > 0 {
        format!(
            "{verb} {count} of {considered} {}",
            if considered == 1 {
                "property"
            } else {
                "properties"
            }
        )
    } else {
        format!("{verb} no property")
    };
    let mut reasons = Vec::new();
    if !selection.unrecorded.is_empty() {
        reasons.push(format!(
            "{} without a footprint",
            selection.unrecorded.len()
        ));
    }
    if !selection.stale.is_empty() {
        reasons.push(format!(
            "{} whose files changed since recorded",
            selection.stale.len()
        ));
    }
    let suffix = if reasons.is_empty() {
        String::new()
    } else {
        format!(" ({})", reasons.join(", "))
    };
    let mut lines = vec![format!(
        "Changes {}: {files} {reach}{suffix}",
        changes.source
    )];
    if selection.fallback_all && !changes.module_level.is_empty() {
        let listed: Vec<&str> =
            changes.module_level.iter().map(String::as_str).collect();
        lines.push(format!(
            "Running all properties: non-body changes in {}",
            listed.join(", ")
        ));
    }
    if !selection.unattributed.is_empty() {
        lines.push(format!(
            "No property depends on: {}",
            selection.unattributed.join(", ")
        ));
    }
    lines.join("\n")
}

/// A run's outcomes, for the end of every report.
pub(crate) struct Report {
    pub(crate) seed: u64,
    pub(crate) time_budget: Duration,
    pub(crate) plans: Vec<PropertyPlan>,
    /// `--verbose`: whether failures show their shrink paths, and the JSON
    /// report every counterexample's, a negated property's included.
    pub(crate) verbose: bool,
    /// The modules run, broken ones included, in their declared order.
    pub(crate) modules: Vec<ModuleReport>,
    pub(crate) started: Instant,
    /// The regressions file each property's new counterexample was
    /// recorded in, by description.
    pub(crate) recorded: BTreeMap<String, String>,
    /// Errors that failed the run outside property outcomes (such as
    /// regressions or footprints files that could not be written).
    pub(crate) errors: Vec<String>,
    /// Tail-capped worker `stdout`/`stderr` captured from failing properties
    /// in process mode, by description (omitted from JSON reports).
    pub(crate) captured: BTreeMap<String, String>,
    /// Change-selection details when `--since` or `--changed` was given.
    pub(crate) changes: Option<ChangesReport>,
}

impl Report {
    /// Whether the run holds: every module built and held.
    pub(crate) fn holds(&self) -> bool {
        self.errors.is_empty() && self.modules.iter().all(ModuleReport::holds)
    }

    /// The shrink path of an outcome's counterexample when verbose.
    pub(crate) fn shrink_path(&self, outcome: &Outcome) -> Option<String> {
        if !self.verbose {
            return None;
        }
        describe_path(outcome.counter_example.as_ref()?)
    }

    /// The attempt limit of a property that held without reaching it, as
    /// one whose time share ran out, as minigun-py's `short_of_limit`.
    pub(crate) fn short_of_limit(&self, outcome: &Outcome) -> Option<usize> {
        short_of_limit(&self.plans, outcome)
    }

    /// The quiet report: the verdict, then each failing property, why it
    /// failed (with its shrink path when verbose) and the flags that
    /// reproduce it, and the run's seed.
    pub(crate) fn quiet(&self) -> String {
        let holds = self.holds();
        let mut text = String::new();
        if let Some(ch) = &self.changes {
            text.push_str(&describe_changes(
                &ch.changes,
                &ch.selection,
                ch.considered,
            ));
            text.push('\n');
            if let Some(note) = &ch.note {
                text.push_str(note);
                text.push('\n');
            }
        }
        let _ = write!(text, "Tests: {}", if holds { "PASS" } else { "FAIL" });
        if holds {
            return text;
        }
        for module in &self.modules {
            for outcome in module.outcomes.iter().filter(|o| !o.holds) {
                let _ = write!(
                    text,
                    "\nFAIL [{}] {}\n{}",
                    module.name,
                    outcome.desc,
                    indent(&describe_outcome(outcome)),
                );
                if let Some(path) = self.shrink_path(outcome) {
                    let _ = write!(text, "\n{}", indent(&path));
                }
                if let Some(output) = self.captured.get(&outcome.desc) {
                    let normalized = output
                        .replace("\r\n", "\n")
                        .replace('\r', "\n")
                        .trim_end_matches('\n')
                        .to_string();
                    let _ = write!(
                        text,
                        "\n  Captured output:\n{}",
                        indent(&indent(&normalized))
                    );
                }
                if let Some(file) = self.recorded.get(&outcome.desc) {
                    let _ = write!(text, "\n  Recorded in {file}");
                }
                let _ = write!(
                    text,
                    "\n  Reproduce with: {}",
                    reproduce_flags(self.seed, &module.name, &outcome.desc)
                );
            }
        }
        let _ = write!(text, "\nReproduce with: --seed {}", self.seed);
        text
    }

    /// The JSON report, with minigun-py's schema (version 3.0), written
    /// at `now`, `elapsed` after the run started. A broken module is an
    /// entry without tests that does not succeed.
    pub(crate) fn json(&self, now: SystemTime, elapsed: Duration) -> String {
        let outcomes = || self.modules.iter().flat_map(|m| &m.outcomes);
        let total = outcomes().count();
        let failed = outcomes().filter(|outcome| !outcome.holds).count();
        let execution: Duration =
            self.modules.iter().map(ModuleReport::duration).sum();
        let document = Json::Object(vec![
            ("version".into(), Json::Str("3.0".into())),
            ("timestamp".into(), Json::Str(timestamp(now))),
            (
                "config".into(),
                Json::Object(vec![
                    (
                        "time_budget".into(),
                        Json::Float(self.time_budget.as_secs_f64()),
                    ),
                    ("seed".into(), Json::Int(self.seed)),
                    (
                        "modules".into(),
                        Json::Array(
                            self.modules
                                .iter()
                                .map(|module| Json::Str(module.name.clone()))
                                .collect(),
                        ),
                    ),
                    (
                        "changes".into(),
                        self.changes.as_ref().map_or(Json::Null, changes_json),
                    ),
                ]),
            ),
            (
                "summary".into(),
                Json::Object(vec![
                    ("total_tests".into(), Json::count(total)),
                    ("total_passed".into(), Json::count(total - failed)),
                    ("total_failed".into(), Json::count(failed)),
                    (
                        "total_duration".into(),
                        Json::Float(rounded(elapsed.as_secs_f64(), 3)),
                    ),
                    (
                        "execution_duration".into(),
                        Json::Float(rounded(execution.as_secs_f64(), 3)),
                    ),
                    ("overall_success".into(), Json::Bool(self.holds())),
                ]),
            ),
            (
                "modules".into(),
                Json::Array(
                    self.modules
                        .iter()
                        .map(|module| self.module_json(module))
                        .collect(),
                ),
            ),
        ]);
        let mut text = String::new();
        document.write(&mut text, 0);
        text
    }

    fn module_json(&self, module: &ModuleReport) -> Json {
        let failed = module.failed();
        let total = module.outcomes.len();
        Json::Object(vec![
            ("name".into(), Json::Str(module.name.clone())),
            (
                "tests".into(),
                Json::Array(
                    module
                        .outcomes
                        .iter()
                        .map(|outcome| self.outcome_json(&module.name, outcome))
                        .collect(),
                ),
            ),
            ("passed".into(), Json::count(total - failed)),
            ("failed".into(), Json::count(failed)),
            ("total".into(), Json::count(total)),
            (
                "duration".into(),
                Json::Float(rounded(module.duration().as_secs_f64(), 3)),
            ),
            ("success".into(), Json::Bool(module.holds())),
        ])
    }

    fn outcome_json(&self, module: &str, outcome: &Outcome) -> Json {
        let plan = self.plans.iter().find(|plan| plan.desc == outcome.desc);
        Json::Object(vec![
            ("name".into(), Json::Str(outcome.desc.clone())),
            ("negated".into(), Json::Bool(outcome.negated)),
            ("success".into(), Json::Bool(outcome.holds)),
            (
                "duration".into(),
                Json::Float(rounded(outcome.duration.as_secs_f64(), 6)),
            ),
            ("attempts".into(), Json::count(outcome.attempts)),
            ("discards".into(), Json::count(outcome.discards)),
            (
                "counter_example".into(),
                outcome
                    .counter_example
                    .as_ref()
                    .map_or(Json::Null, |example| {
                        counter_example_json(example, self.verbose)
                    }),
            ),
            (
                "error".into(),
                outcome.error.clone().map_or(Json::Null, Json::Str),
            ),
            (
                "labels".into(),
                Json::Object(
                    outcome
                        .labels
                        .iter()
                        .map(|(name, count)| {
                            (name.clone(), Json::count(*count))
                        })
                        .collect(),
                ),
            ),
            (
                "coverage".into(),
                Json::Object(
                    outcome
                        .coverage
                        .iter()
                        .map(|made| {
                            (made.name.clone(), Json::Float(made.fraction))
                        })
                        .collect(),
                ),
            ),
            ("replayed".into(), Json::count(outcome.replayed)),
            (
                "stale".into(),
                Json::Array(
                    outcome
                        .stale
                        .iter()
                        .map(|entry| {
                            Json::Object(vec![
                                ("seed".into(), Json::Int(entry.seed)),
                                ("attempt".into(), Json::count(entry.attempt)),
                            ])
                        })
                        .collect(),
                ),
            ),
            (
                "recorded".into(),
                self.recorded
                    .get(&outcome.desc)
                    .map_or(Json::Null, |file| Json::Str(file.clone())),
            ),
            (
                "reproduce".into(),
                if outcome.holds {
                    Json::Null
                } else {
                    Json::Str(reproduce_flags(self.seed, module, &outcome.desc))
                },
            ),
            (
                "domain_size".into(),
                plan.map_or(Json::Null, |plan| {
                    Json::Str(plan.cardinality.to_string())
                }),
            ),
            (
                "attempt_limit".into(),
                plan.map_or(Json::Null, |plan| Json::count(plan.attempt_limit)),
            ),
        ])
    }
}

fn changes_json(ch: &ChangesReport) -> Json {
    Json::Object(vec![
        ("unimported".into(), Json::Array(Vec::new())),
        ("imported_every".into(), Json::Null),
        ("source".into(), Json::Str(ch.changes.source.clone())),
        (
            "files".into(),
            Json::Array(
                ch.changes.files.iter().cloned().map(Json::Str).collect(),
            ),
        ),
        (
            "module_level".into(),
            Json::Array(
                ch.changes
                    .module_level
                    .iter()
                    .cloned()
                    .map(Json::Str)
                    .collect(),
            ),
        ),
        ("considered".into(), Json::count(ch.considered)),
        ("selected".into(), Json::count(ch.selection.selected.len())),
        (
            "unrecorded".into(),
            Json::count(ch.selection.unrecorded.len()),
        ),
        ("stale".into(), Json::count(ch.selection.stale.len())),
        (
            "unattributed".into(),
            Json::Array(
                ch.selection
                    .unattributed
                    .iter()
                    .cloned()
                    .map(Json::Str)
                    .collect(),
            ),
        ),
    ])
}

/// Drawn arguments as a JSON object of their texts by parameter name:
/// empty for no arguments, and keyed `_0`, as one value, for a property
/// that does not name them, as `#[prop]` names a wildcard parameter.
fn arguments_json(arguments: &[Argument], args: &str) -> Json {
    Json::Object(
        arguments_text(arguments, args)
            .into_iter()
            .map(|(name, text)| (name, Json::Str(text)))
            .collect(),
    )
}

/// Drawn arguments as their texts by parameter name, as the JSON report
/// and a regressions file write them: none for no arguments, and `_0`,
/// as one value, for a property that does not name them.
pub(crate) fn arguments_text(
    arguments: &[Argument],
    args: &str,
) -> Vec<(String, String)> {
    if no_arguments(args, arguments) {
        Vec::new()
    } else if arguments.is_empty() {
        vec![("_0".to_string(), args.to_string())]
    } else {
        arguments
            .iter()
            .map(|argument| (argument.name.clone(), argument.value.clone()))
            .collect()
    }
}

/// The text of a failure other than returning `false`, as the JSON
/// report and a regressions file write it.
pub(crate) fn exception_text(failure: &Failure) -> Option<String> {
    match failure {
        Failure::False => None,
        failure => Some(describe_failure_kind(failure)),
    }
}

/// A counterexample in the JSON report, its arguments as
/// [`arguments_json`] writes them; with `verbose`, its shrink path.
fn counter_example_json(example: &CounterExample, verbose: bool) -> Json {
    let mut fields = vec![
        (
            "arguments".into(),
            arguments_json(&example.arguments, &example.args),
        ),
        ("attempt".into(), Json::count(example.attempt)),
        ("seed".into(), example.seed.map_or(Json::Null, Json::Int)),
        ("shrinks".into(), Json::count(example.shrinks)),
        ("minimal".into(), Json::Bool(example.minimal)),
        (
            "exception".into(),
            exception_text(&example.failure).map_or(Json::Null, Json::Str),
        ),
    ];
    if verbose {
        // Named as `describe_path` names them: by parameter when the
        // property names its arguments.
        let path = if example.path_arguments.is_empty() {
            example
                .path
                .iter()
                .map(|args| arguments_json(&[], args))
                .collect()
        } else {
            example
                .path_arguments
                .iter()
                .map(|arguments| arguments_json(arguments, ""))
                .collect()
        };
        fields.push(("path".into(), Json::Array(path)));
    }
    Json::Object(fields)
}

/// `value` rounded to `digits` decimals, as Python's `round`.
fn rounded(value: f64, digits: usize) -> f64 {
    format!("{value:.digits$}")
        .parse()
        .expect("a formatted float reads back")
}

/// `now` in ISO 8601, in UTC: `2026-12-07T13:12:00.123456+00:00`, as
/// Python's `isoformat` writes an aware time (the microseconds left out
/// when zero).
fn timestamp(now: SystemTime) -> String {
    let since = now.duration_since(UNIX_EPOCH).unwrap_or_default();
    let seconds = since.as_secs();
    let (year, month, day) = civil(seconds / 86_400);
    let time = seconds % 86_400;
    let mut text = format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}",
        time / 3600,
        time % 3600 / 60,
        time % 60
    );
    let micros = since.subsec_micros();
    if micros != 0 {
        let _ = write!(text, ".{micros:06}");
    }
    text.push_str("+00:00");
    text
}

/// The civil date `days` after 1970-01-01, by Howard Hinnant's
/// algorithm.
fn civil(days: u64) -> (u64, u64, u64) {
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::{
        Example, Json, ModuleReport, Report, civil, describe_failure_kind,
        describe_outcome, describe_path, examples_json, examples_text,
        exception_text, format_arguments, format_distribution, reproduce_flags,
        rounded, shell_quote, timestamp,
    };
    use crate::budget::PropertyPlan;
    use crate::cardinality::Cardinality;
    use crate::json::{float_text, write_string};
    use crate::search::{Argument, CounterExample, Coverage, Failure};
    use crate::specify::{Outcome, Recorded};
    use std::collections::BTreeMap;
    use std::time::{Duration, Instant, UNIX_EPOCH};

    fn outcome(desc: &str, holds: bool, seconds: f64) -> Outcome {
        Outcome {
            replayed: 0,
            stale: Vec::new(),
            desc: desc.into(),
            negated: false,
            holds,
            duration: Duration::from_secs_f64(seconds),
            attempts: 0,
            discards: 0,
            counter_example: None,
            error: None,
            labels: BTreeMap::new(),
            coverage: Vec::new(),
        }
    }

    fn example(arguments: &[(&str, &str)], attempt: usize) -> CounterExample {
        let arguments: Vec<Argument> = arguments
            .iter()
            .map(|&(name, value)| Argument {
                name: name.into(),
                value: value.into(),
                pretty: None,
            })
            .collect();
        CounterExample {
            seed: None,
            args: String::new(),
            arguments,
            attempt,
            failure: Failure::False,
            shrinks: 0,
            minimal: true,
            path: vec![],
            path_arguments: vec![],
        }
    }

    /// The outcomes and plans minigun-py's reporters wrote the files in
    /// `src/golden/` from.
    /// A failure replayed from a regressions file, of the golden data.
    fn replays() -> Outcome {
        Outcome {
            replayed: 2,
            counter_example: Some(CounterExample {
                seed: Some(11),
                args: "3".into(),
                path: vec!["3".into()],
                path_arguments: vec![example(&[("x", "3")], 0).arguments],
                ..example(&[("x", "3")], 8)
            }),
            ..outcome("replays", false, 0.25)
        }
    }

    pub(crate) fn golden_report() -> Report {
        let plan = |desc: &str, cardinality, attempt_limit| PropertyPlan {
            desc: desc.into(),
            cardinality,
            attempt_limit,
            declared: false,
        };
        let holds = Outcome {
            replayed: 0,
            stale: Vec::new(),
            attempts: 100,
            discards: 3,
            labels: BTreeMap::from([("even".into(), 50), ("odd".into(), 47)]),
            coverage: vec![Coverage {
                name: "even".into(),
                fraction: 0.25,
            }],
            ..outcome("holds", true, 0.012_345_6)
        };
        let step =
            |x: &str, xs: &str| example(&[("x", x), ("xs", xs)], 0).arguments;
        let fails = Outcome {
            replayed: 0,
            stale: Vec::new(),
            attempts: 5,
            counter_example: Some(CounterExample {
                seed: None,
                shrinks: 2,
                args: "(3, [1, 2])".into(),
                path: vec![
                    "(7, [1, 2, 3])".into(),
                    "(3, [1, 2, 3])".into(),
                    "(3, [1, 2])".into(),
                ],
                path_arguments: vec![
                    step("7", "[1, 2, 3]"),
                    step("3", "[1, 2, 3]"),
                    step("3", "[1, 2]"),
                ],
                ..example(&[("x", "3"), ("xs", "[1, 2]")], 4)
            }),
            ..outcome("fails 'x'", false, 0.5)
        };
        let drawn = |x: &str| vec![("x".to_string(), x.to_string())];
        let errs = Outcome {
            replayed: 0,
            stale: vec![
                Recorded::new(5, 3, drawn("1")),
                Recorded::new(6, 0, drawn("2")),
            ],
            attempts: 10,
            error: Some("Property \"errs\" did not reach its coverage".into()),
            ..outcome("errs", false, 2.5e-7)
        };
        let negated = Outcome {
            replayed: 0,
            stale: Vec::new(),
            negated: true,
            attempts: 7,
            discards: 1,
            counter_example: Some(CounterExample {
                seed: None,
                minimal: false,
                args: "0".into(),
                path: vec!["0".into()],
                path_arguments: vec![example(&[("y", "0")], 0).arguments],
                ..example(&[("y", "0")], 6)
            }),
            ..outcome("negated", true, 1.0)
        };
        let replays = replays();
        Report {
            seed: 42,
            time_budget: Duration::from_secs(30),
            plans: vec![
                plan("holds", Cardinality::finite(256), 200),
                plan("fails 'x'", Cardinality::INFINITE, 10_000),
                plan("errs", Cardinality::new(1e7), 50),
            ],
            verbose: false,
            modules: vec![ModuleReport {
                name: "m".into(),
                outcomes: vec![holds, fails, errs, negated, replays],
                broken: false,
            }],
            started: Instant::now(),
            recorded: BTreeMap::from([(
                "fails 'x'".to_string(),
                "regressions/m.json".to_string(),
            )]),
            errors: Vec::new(),
            captured: BTreeMap::new(),
            changes: None,
        }
    }

    #[test]
    fn reports_are_written_as_minigun_py_writes_them() {
        let report = golden_report();
        // minigun-py's JSONReporter and QuietReporter on the same data,
        // but for the timestamp: minigun-py's is a local time without an
        // offset.
        let json = report.json(
            UNIX_EPOCH + Duration::new(1_796_649_120, 5_000),
            Duration::from_secs_f64(1.234_56),
        );
        // A checkout may turn the files' line endings into CRLF.
        let golden = |text: &str| text.replace("\r\n", "\n");
        let expected = golden(include_str!("golden/report.json")).replace(
            "\"2026-12-07T13:12:00.000005\"",
            "\"2026-12-07T13:12:00.000005+00:00\"",
        );
        assert_eq!(format!("{json}\n"), expected);
        assert_eq!(
            format!("{}\n", report.quiet()),
            golden(include_str!("golden/report-quiet.txt"))
        );
    }

    #[test]
    fn verbose_reports_show_shrink_paths_as_minigun_py_does() {
        let report = Report {
            verbose: true,
            ..golden_report()
        };
        let json = report.json(
            UNIX_EPOCH + Duration::new(1_796_649_120, 5_000),
            Duration::from_secs_f64(1.234_56),
        );
        let golden = |text: &str| text.replace("\r\n", "\n");
        let expected = golden(include_str!("golden/report-verbose.json"))
            .replace(
                "\"2026-12-07T13:12:00.000005\"",
                "\"2026-12-07T13:12:00.000005+00:00\"",
            );
        assert_eq!(format!("{json}\n"), expected);
        assert_eq!(
            format!("{}\n", report.quiet()),
            golden(include_str!("golden/report-quiet-verbose.txt"))
        );
    }

    /// The examples minigun-py's `show_examples` printed the golden
    /// files `examples.txt` and `examples.json` from.
    fn golden_examples() -> Vec<(&'static str, &'static str, Vec<Example>)> {
        let drawn = |pairs: &[(&str, &str)], args: &str| Example {
            args: args.into(),
            arguments: example(pairs, 0).arguments,
        };
        vec![
            (
                "m",
                "pairs",
                vec![
                    drawn(&[("x", "3"), ("xs", "[1, 2]")], "(3, [1, 2])"),
                    drawn(&[("x", "0"), ("xs", "[]")], "(0, [])"),
                ],
            ),
            (
                "m",
                "no arguments",
                vec![drawn(&[], "()"), drawn(&[], "()")],
            ),
            (
                "n",
                "quoted \"name\"",
                vec![drawn(&[("s", "'caf\u{e9}\\n'")], "'caf\u{e9}\\n'")],
            ),
        ]
    }

    #[test]
    fn examples_are_shown_as_minigun_py_shows_them() {
        let golden = |text: &str| text.replace("\r\n", "\n");
        let shown = golden_examples();
        assert_eq!(
            format!("{}\n", examples_text(42, &shown)),
            golden(include_str!("golden/examples.txt"))
        );
        assert_eq!(
            format!("{}\n", examples_json(42, &shown)),
            golden(include_str!("golden/examples.json"))
        );
        // Unnamed arguments show as one value, keyed `_0` in JSON.
        let unnamed = [(
            "m",
            "unnamed",
            vec![Example {
                args: "(1, 2)".into(),
                arguments: Vec::new(),
            }],
        )];
        assert!(examples_text(1, &unnamed).ends_with("Example 1:\n    (1, 2)"));
        assert!(examples_json(1, &unnamed).contains("\"_0\": \"(1, 2)\""));
    }

    #[test]
    fn shrink_paths_show_what_each_step_changed() {
        let named = |steps: &[&[(&str, &str)]]| CounterExample {
            seed: None,
            path: steps.iter().map(|_| String::new()).collect(),
            path_arguments: steps
                .iter()
                .map(|step| example(step, 0).arguments)
                .collect(),
            ..example(&[], 0)
        };
        assert_eq!(describe_path(&named(&[&[("x", "1")]])), None);
        assert_eq!(describe_path(&named(&[])), None);
        let repeated = CounterExample {
            seed: None,
            path: vec!["(2, 3)".into(), "(2, 3)".into()],
            ..example(&[], 0)
        };
        assert_eq!(
            describe_path(&repeated).as_deref(),
            Some(
                "Shrink path, 1 step:\nfound:\n  (2, 3)\nstep 1:\n  (the \
                 arguments print as before)"
            )
        );
        assert_eq!(
            describe_path(&named(&[&[("x", "1")], &[("x", "1")]])).as_deref(),
            Some(
                "Shrink path, 1 step:\nfound:\n  x = 1\nstep 1:\n  (the \
                 arguments print as before)"
            )
        );
        let unnamed = CounterExample {
            seed: None,
            path: vec!["(2, 3)".into(), "(0, 3)".into()],
            ..example(&[], 0)
        };
        assert_eq!(
            describe_path(&unnamed).as_deref(),
            Some("Shrink path, 1 step:\nfound:\n  (2, 3)\nstep 1:\n  (0, 3)")
        );
        let mut long = named(&[&[("xs", "[0, 1]")], &[("xs", "[]")]]);
        long.path_arguments[0][0].pretty = Some("[0,\n 1]".into());
        assert_eq!(
            describe_path(&long).as_deref(),
            Some(
                "Shrink path, 1 step:\nfound:\n  xs =\n    [0,\n     1]\nstep \
                 1:\n  xs = []"
            )
        );
    }

    #[test]
    fn a_broken_module_is_a_failing_entry_without_tests() {
        let mut report = golden_report();
        report.modules = vec![ModuleReport {
            name: "b".into(),
            outcomes: Vec::new(),
            broken: true,
        }];
        assert!(!report.holds());
        assert_eq!(report.quiet(), "Tests: FAIL\nReproduce with: --seed 42");
        let json = report.json(UNIX_EPOCH, Duration::ZERO);
        assert!(json.contains("\"modules\": [\n      \"b\"\n    ],"));
        assert!(json.contains(
            "{\n      \"name\": \"b\",\n      \"tests\": [],\n      \
             \"passed\": 0,\n      \"failed\": 0,\n      \"total\": 0,\n      \
             \"duration\": 0.0,\n      \"success\": false\n    }"
        ));
        assert!(json.contains("\"overall_success\": false"));
    }

    #[test]
    fn failures_are_described_as_minigun_py_describes_them() {
        let outcome = |failure: Failure, minimal: bool| Outcome {
            replayed: 0,
            stale: Vec::new(),
            desc: "p".into(),
            negated: false,
            holds: false,
            duration: Duration::ZERO,
            attempts: 1,
            discards: 0,
            counter_example: Some(CounterExample {
                seed: None,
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
    fn crash_signals_and_statuses_are_formatted() {
        let sig_text = |s| {
            describe_failure_kind(&Failure::Crash {
                signal: Some(s),
                code: None,
            })
        };
        for (sig, name) in [
            (4, "SIGILL"),
            (5, "SIGTRAP"),
            (6, "SIGABRT"),
            (8, "SIGFPE"),
            (9, "SIGKILL"),
            (11, "SIGSEGV"),
            (13, "SIGPIPE"),
            (15, "SIGTERM"),
        ] {
            assert_eq!(
                sig_text(sig),
                format!("crashed with signal {sig} ({name})")
            );
        }
        #[cfg(any(
            target_os = "macos",
            target_os = "freebsd",
            target_os = "openbsd",
            target_os = "netbsd"
        ))]
        {
            assert_eq!(sig_text(10), "crashed with signal 10 (SIGBUS)");
            assert_eq!(sig_text(12), "crashed with signal 12 (SIGSYS)");
        }
        #[cfg(all(
            any(target_os = "linux", target_os = "android"),
            not(any(
                target_arch = "mips",
                target_arch = "mips64",
                target_arch = "sparc",
                target_arch = "sparc64"
            ))
        ))]
        {
            assert_eq!(sig_text(7), "crashed with signal 7 (SIGBUS)");
            assert_eq!(sig_text(31), "crashed with signal 31 (SIGSYS)");
        }
        assert_eq!(sig_text(99), "crashed with signal 99");
        assert_eq!(
            describe_failure_kind(&Failure::Crash {
                signal: None,
                code: Some(42),
            }),
            "exited with status 42"
        );
        for (raw, name) in [
            (0xC000_0005u32, "STATUS_ACCESS_VIOLATION"),
            (0xC000_001D, "STATUS_ILLEGAL_INSTRUCTION"),
            (0xC000_0094, "STATUS_INTEGER_DIVIDE_BY_ZERO"),
            (0xC000_00FD, "STATUS_STACK_OVERFLOW"),
            (0xC000_0409, "STATUS_STACK_BUFFER_OVERRUN"),
        ] {
            let f = Failure::Crash {
                signal: None,
                code: Some(raw.cast_signed()),
            };
            assert_eq!(
                describe_failure_kind(&f),
                format!("crashed with status 0x{raw:08X} ({name})")
            );
        }
        assert_eq!(
            describe_failure_kind(&Failure::Crash {
                signal: None,
                code: None,
            }),
            "crashed"
        );
    }

    #[test]
    fn timeouts_and_found_crashes_are_formatted() {
        let make = |failure: Failure| CounterExample {
            seed: None,
            args: "3".into(),
            arguments: vec![],
            attempt: 4,
            failure,
            shrinks: 0,
            minimal: true,
            path: vec![],
            path_arguments: vec![],
        };
        for (limit, expected) in [
            (Duration::ZERO, "timed out after 0s"),
            (Duration::from_nanos(1), "timed out after 1e-09s"),
            (Duration::from_millis(25), "timed out after 0.025s"),
            (Duration::from_secs(5), "timed out after 5s"),
            (Duration::from_secs(1_000_000), "timed out after 1e+06s"),
        ] {
            let f = Failure::Timeout { limit };
            assert_eq!(describe_failure_kind(&f), expected);
            assert_eq!(exception_text(&f).as_deref(), Some(expected));
        }

        let abort = Failure::Crash {
            signal: Some(6),
            code: None,
        };
        assert_eq!(
            exception_text(&abort).as_deref(),
            Some("crashed with signal 6 (SIGABRT)")
        );
        assert_eq!(
            super::describe_found("p", &make(abort)),
            "A test case of \"p\" crashed with signal 6 (SIGABRT) on attempt \
             5; shrinking the counter example:\n3"
        );
        let timeout = Failure::Timeout {
            limit: Duration::from_millis(25),
        };
        assert_eq!(
            super::describe_found("p", &make(timeout)),
            "A test case of \"p\" timed out after 0.025s on attempt 5; \
             shrinking the counter example:\n3"
        );
    }

    #[test]
    fn named_arguments_are_written_as_minigun_py_writes_them() {
        let example = CounterExample {
            seed: None,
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
                    pretty: Some("[1,\n 2]".into()),
                },
            ],
            attempt: 0,
            failure: Failure::False,
            shrinks: 0,
            minimal: true,
            path: vec![],
            path_arguments: vec![],
        };
        assert_eq!(format_arguments(&example), "x = 3\nxs =\n  [1,\n   2]");
        let unnamed = CounterExample {
            seed: None,
            arguments: Vec::new(),
            ..example
        };
        assert_eq!(format_arguments(&unnamed), "(3, [1, 2])");
    }

    #[test]
    fn distributions_are_written_as_minigun_py_writes_them() {
        let mut outcome = Outcome {
            replayed: 0,
            stale: Vec::new(),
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
    fn shell_quoting_follows_shlex() {
        // Python's shlex.quote of the same texts.
        assert_eq!(
            shell_quote("plain-text_1.2/x@%+=:,"),
            "plain-text_1.2/x@%+=:,"
        );
        assert_eq!(shell_quote(""), "''");
        assert_eq!(shell_quote("two words"), "'two words'");
        assert_eq!(shell_quote("it's"), "'it'\"'\"'s'");
        assert_eq!(shell_quote("\u{e9}"), "'\u{e9}'");
        assert_eq!(
            reproduce_flags(7, "lists", "-sorted lists"),
            "--seed 7 --modules=lists --select='-sorted lists'"
        );
    }

    #[test]
    fn json_is_written_as_python_writes_it() {
        // Python's json.dumps of the same values, indent=2.
        let mut text = String::new();
        write_string(&mut text, "a\"b\\c\n\t\u{1}\u{7f}\u{e9}\u{1f600}~");
        assert_eq!(text, r#""a\"b\\c\n\t\u0001\u007f\u00e9\ud83d\ude00~""#);
        let value = Json::Object(vec![
            ("a".into(), Json::Array(vec![Json::Int(1), Json::Null])),
            ("b".into(), Json::Object(Vec::new())),
            ("c".into(), Json::Array(Vec::new())),
            ("d".into(), Json::Bool(true)),
        ]);
        let mut text = String::new();
        value.write(&mut text, 0);
        assert_eq!(
            text,
            "{\n  \"a\": [\n    1,\n    null\n  ],\n  \"b\": {},\n  \"c\": [],\n  \"d\": true\n}"
        );
        // Python's repr of the same floats.
        for (value, repr) in [
            (0.25, "0.25"),
            (30.0, "30.0"),
            (1e-5, "1e-05"),
            (1.5e-7, "1.5e-07"),
            (0.0001, "0.0001"),
            (1e16, "1e+16"),
            (1e15, "1000000000000000.0"),
            (1.0 / 3.0, "0.3333333333333333"),
        ] {
            assert_eq!(float_text(value), repr);
        }
        assert_eq!(rounded(0.012_345_6, 3), 0.012);
        assert_eq!(rounded(2.5e-7, 6), 0.0);
    }

    /// The text a JSON string literal holds, for the escapes
    /// `write_string` writes.
    fn read_string(literal: &str) -> Option<String> {
        let inner = literal.strip_prefix('"')?.strip_suffix('"')?;
        let mut units = Vec::new();
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c != '\\' {
                units.extend(c.encode_utf16(&mut [0; 2]).iter());
                continue;
            }
            let unit = match chars.next()? {
                '"' => '"' as u16,
                '\\' => '\\' as u16,
                'n' => '\n' as u16,
                'r' => '\r' as u16,
                't' => '\t' as u16,
                'b' => 8,
                'f' => 12,
                'u' => {
                    let hex: String = chars.by_ref().take(4).collect();
                    u16::from_str_radix(&hex, 16).ok()?
                }
                _ => return None,
            };
            units.push(unit);
        }
        String::from_utf16(&units).ok()
    }

    #[test]
    fn json_strings_are_ascii_and_read_back() {
        crate::check(crate::prop(
            "a JSON string is ASCII and reads back as its text",
            crate::generate::strings(
                "a~ \"\\\n\r\t\u{8}\u{c}\u{1}\u{7f}\u{e9}\u{1f600}",
            ),
            |text: String| {
                let mut literal = String::new();
                write_string(&mut literal, &text);
                literal.chars().all(|c| (' '..='~').contains(&c))
                    && read_string(&literal) == Some(text)
            },
        ));
    }

    #[test]
    fn timestamps_are_iso_dates_in_utc() {
        assert_eq!(civil(0), (1970, 1, 1));
        assert_eq!(civil(11_016), (2000, 2, 29));
        assert_eq!(civil(20_794), (2026, 12, 7));
        assert_eq!(timestamp(UNIX_EPOCH), "1970-01-01T00:00:00+00:00");
        assert_eq!(
            timestamp(UNIX_EPOCH + Duration::new(1_796_649_120, 5_000)),
            "2026-12-07T13:12:00.000005+00:00"
        );
    }

    #[test]
    fn captured_output_normalizes_carriage_returns() {
        let mut report = golden_report();
        let raw = "step 1\rstep 2\r\nstep 3\r";
        report.captured.insert("fails 'x'".into(), raw.to_string());
        let quiet = report.quiet();
        assert!(quiet.contains("step 1\n    step 2\n    step 3"), "{quiet}");
        assert!(!quiet.contains('\r'), "raw CR in quiet report:\n{quiet:?}");
        let rich =
            super::rich::Painter::detect(super::Color::Never).captured(raw);
        assert!(rich.contains("step 1"), "{rich}");
        assert!(rich.contains("step 2"), "{rich}");
        assert!(rich.contains("step 3"), "{rich}");
        assert!(!rich.contains('\r'), "raw CR in rich panel:\n{rich:?}");
    }

    #[test]
    fn changes_report_formats_quiet_and_json() {
        use std::collections::BTreeSet;
        let mut report = golden_report();
        let changes = super::Changes::new(
            BTreeSet::from(["src/a.rs".into(), "src/unused.rs".into()]),
            BTreeSet::new(),
            "since main",
        );
        let selection = super::Selection {
            selected: BTreeSet::from(["holds".into()]),
            unrecorded: BTreeSet::new(),
            stale: BTreeSet::new(),
            unattributed: vec!["src/unused.rs".into()],
            fallback_all: false,
        };
        report.changes = Some(super::ChangesReport {
            changes,
            selection,
            considered: 3,
            note: Some("Footprints not updated".into()),
        });
        let quiet = report.quiet();
        assert!(
            quiet.contains(
                "Changes since main: 2 changed files reach 1 of 3 properties"
            ),
            "{quiet}"
        );
        assert!(
            quiet.contains("No property depends on: src/unused.rs"),
            "{quiet}"
        );
        assert!(quiet.contains("Footprints not updated"), "{quiet}");
        let json = report.json(UNIX_EPOCH, Duration::from_secs(1));
        assert!(json.contains("\"source\": \"since main\""), "{json}");
        assert!(json.contains("\"considered\": 3"), "{json}");
        assert!(json.contains("\"selected\": 1"), "{json}");
    }
}
