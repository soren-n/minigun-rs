//! JSON v3.0 report and `--examples --output json` rendering.

use std::fmt::Write as _;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::json::Json;
use crate::search::{Argument, CounterExample};
use crate::specify::{Example, Outcome};

use super::{
    ChangesReport, ModuleReport, Report, arguments_text, exception_text,
    reproduce_flags,
};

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

impl Report {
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
pub(super) fn rounded(value: f64, digits: usize) -> f64 {
    format!("{value:.digits$}")
        .parse()
        .expect("a formatted float reads back")
}

/// `now` in ISO 8601, in UTC: `2026-12-07T13:12:00.123456+00:00`, as
/// Python's `isoformat` writes an aware time (the microseconds left out
/// when zero).
pub(super) fn timestamp(now: SystemTime) -> String {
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
pub(super) fn civil(days: u64) -> (u64, u64, u64) {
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
