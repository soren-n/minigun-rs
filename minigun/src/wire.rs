//! Wire serialization for process mode IPC.
//!
//! Encodes and decodes minigun's plain-data types (`Outcome`,
//! `CounterExample`, `Argument`, `Failure`, `Coverage`, `Recorded`) as
//! compact single-line JSON through [`crate::json`], with no extra
//! dependencies.

use std::collections::BTreeMap;
use std::time::Duration;

use crate::json::{self, Json};
use crate::search::{Argument, CounterExample, Coverage, Failure};
use crate::specify::{Outcome, Recorded};

/// Encode `value` to a single-line JSON string.
pub(crate) fn encode(value: &Json) -> String {
    value.compact()
}

/// Decode a JSON line into a [`Json`] value.
pub(crate) fn decode(line: &str) -> Result<Json, String> {
    json::parse(line)
}

pub(crate) fn as_object(value: &Json) -> Result<&[(String, Json)], String> {
    match value {
        Json::Object(entries) => Ok(entries),
        _ => Err("expected JSON object".to_string()),
    }
}

pub(crate) fn field<'a>(
    entries: &'a [(String, Json)],
    key: &str,
) -> Result<&'a Json, String> {
    entries
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value)
        .ok_or_else(|| format!("missing field \"{key}\""))
}

pub(crate) fn as_str(value: &Json) -> Result<&str, String> {
    match value {
        Json::Str(text) => Ok(text),
        _ => Err("expected JSON string".to_string()),
    }
}

fn as_opt_str(value: &Json) -> Result<Option<String>, String> {
    match value {
        Json::Null => Ok(None),
        Json::Str(text) => Ok(Some(text.clone())),
        _ => Err("expected JSON string or null".to_string()),
    }
}

pub(crate) fn as_bool(value: &Json) -> Result<bool, String> {
    match value {
        Json::Bool(flag) => Ok(*flag),
        _ => Err("expected JSON bool".to_string()),
    }
}

pub(crate) fn as_u64(value: &Json) -> Result<u64, String> {
    match value {
        Json::Int(n) => Ok(*n),
        _ => Err("expected JSON non-negative integer".to_string()),
    }
}

fn as_opt_u64(value: &Json) -> Result<Option<u64>, String> {
    match value {
        Json::Null => Ok(None),
        Json::Int(n) => Ok(Some(*n)),
        _ => Err("expected JSON non-negative integer or null".to_string()),
    }
}

pub(crate) fn as_usize(value: &Json) -> Result<usize, String> {
    usize::try_from(as_u64(value)?)
        .map_err(|_| "integer out of usize range".to_string())
}

fn as_u32(value: &Json) -> Result<u32, String> {
    u32::try_from(as_u64(value)?)
        .map_err(|_| "integer out of u32 range".to_string())
}

fn as_opt_i32(value: &Json) -> Result<Option<i32>, String> {
    match value {
        Json::Null => Ok(None),
        Json::Int(n) => i32::try_from(*n)
            .map(Some)
            .map_err(|_| "integer out of i32 range".to_string()),
        Json::BigInt(text) => text
            .parse::<i32>()
            .map(Some)
            .map_err(|_| "integer out of i32 range".to_string()),
        _ => Err("expected JSON integer or null".to_string()),
    }
}

fn as_f64(value: &Json) -> Result<f64, String> {
    match value {
        Json::Float(x) => Ok(*x),
        #[allow(clippy::cast_precision_loss)]
        Json::Int(n) => Ok(*n as f64),
        Json::BigInt(text) => text
            .parse::<f64>()
            .ok()
            .filter(|x| x.is_finite())
            .ok_or_else(|| "number out of f64 range".to_string()),
        _ => Err("expected JSON number".to_string()),
    }
}

pub(crate) fn as_array(value: &Json) -> Result<&[Json], String> {
    match value {
        Json::Array(items) => Ok(items),
        _ => Err("expected JSON array".to_string()),
    }
}

pub(crate) fn duration_to_json(duration: Duration) -> Json {
    Json::Array(vec![
        Json::Int(duration.as_secs()),
        Json::Int(u64::from(duration.subsec_nanos())),
    ])
}

pub(crate) fn duration_from_json(value: &Json) -> Result<Duration, String> {
    let items = as_array(value)?;
    if items.len() != 2 {
        return Err("duration must be [secs, nanos]".to_string());
    }
    let secs = as_u64(&items[0])?;
    let nanos = as_u32(&items[1])?;
    if nanos >= 1_000_000_000 {
        return Err("duration nanos out of range".to_string());
    }
    Ok(Duration::new(secs, nanos))
}

pub(crate) fn failure_to_json(failure: &Failure) -> Json {
    match failure {
        Failure::False => {
            Json::Object(vec![("kind".into(), Json::Str("false".into()))])
        }
        Failure::Err(message) => Json::Object(vec![
            ("kind".into(), Json::Str("err".into())),
            ("message".into(), Json::Str(message.clone())),
        ]),
        Failure::Panic { location, message } => Json::Object(vec![
            ("kind".into(), Json::Str("panic".into())),
            (
                "location".into(),
                location.clone().map_or(Json::Null, Json::Str),
            ),
            ("message".into(), Json::Str(message.clone())),
        ]),
        Failure::Crash { signal, code } => Json::Object(vec![
            ("kind".into(), Json::Str("crash".into())),
            (
                "signal".into(),
                signal.map_or(Json::Null, |s| Json::signed(i64::from(s))),
            ),
            (
                "code".into(),
                code.map_or(Json::Null, |c| Json::signed(i64::from(c))),
            ),
        ]),
        Failure::Timeout { limit } => Json::Object(vec![
            ("kind".into(), Json::Str("timeout".into())),
            ("limit".into(), duration_to_json(*limit)),
        ]),
    }
}

pub(crate) fn failure_from_json(value: &Json) -> Result<Failure, String> {
    let entries = as_object(value)?;
    match as_str(field(entries, "kind")?)? {
        "false" => Ok(Failure::False),
        "err" => Ok(Failure::Err(as_str(field(entries, "message")?)?.into())),
        "panic" => Ok(Failure::Panic {
            location: as_opt_str(field(entries, "location")?)?,
            message: as_str(field(entries, "message")?)?.into(),
        }),
        "crash" => Ok(Failure::Crash {
            signal: as_opt_i32(field(entries, "signal")?)?,
            code: as_opt_i32(field(entries, "code")?)?,
        }),
        "timeout" => Ok(Failure::Timeout {
            limit: duration_from_json(field(entries, "limit")?)?,
        }),
        other => Err(format!("unknown failure kind \"{other}\"")),
    }
}

pub(crate) fn argument_to_json(argument: &Argument) -> Json {
    Json::Object(vec![
        ("name".into(), Json::Str(argument.name.clone())),
        ("value".into(), Json::Str(argument.value.clone())),
        (
            "pretty".into(),
            argument.pretty.clone().map_or(Json::Null, Json::Str),
        ),
    ])
}

pub(crate) fn argument_from_json(value: &Json) -> Result<Argument, String> {
    let entries = as_object(value)?;
    Ok(Argument {
        name: as_str(field(entries, "name")?)?.into(),
        value: as_str(field(entries, "value")?)?.into(),
        pretty: as_opt_str(field(entries, "pretty")?)?,
    })
}

pub(crate) fn counter_example_to_json(example: &CounterExample) -> Json {
    Json::Object(vec![
        ("args".into(), Json::Str(example.args.clone())),
        (
            "arguments".into(),
            Json::Array(
                example.arguments.iter().map(argument_to_json).collect(),
            ),
        ),
        ("attempt".into(), Json::count(example.attempt)),
        ("failure".into(), failure_to_json(&example.failure)),
        ("shrinks".into(), Json::count(example.shrinks)),
        ("minimal".into(), Json::Bool(example.minimal)),
        (
            "path".into(),
            Json::Array(example.path.iter().cloned().map(Json::Str).collect()),
        ),
        (
            "path_arguments".into(),
            Json::Array(
                example
                    .path_arguments
                    .iter()
                    .map(|step| {
                        Json::Array(step.iter().map(argument_to_json).collect())
                    })
                    .collect(),
            ),
        ),
        ("seed".into(), example.seed.map_or(Json::Null, Json::Int)),
    ])
}

pub(crate) fn counter_example_from_json(
    value: &Json,
) -> Result<CounterExample, String> {
    let entries = as_object(value)?;
    let arguments = as_array(field(entries, "arguments")?)?
        .iter()
        .map(argument_from_json)
        .collect::<Result<Vec<_>, _>>()?;
    let path = as_array(field(entries, "path")?)?
        .iter()
        .map(|item| as_str(item).map(ToString::to_string))
        .collect::<Result<Vec<_>, _>>()?;
    let path_arguments = as_array(field(entries, "path_arguments")?)?
        .iter()
        .map(|step| {
            as_array(step)?
                .iter()
                .map(argument_from_json)
                .collect::<Result<Vec<_>, _>>()
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(CounterExample {
        args: as_str(field(entries, "args")?)?.into(),
        arguments,
        attempt: as_usize(field(entries, "attempt")?)?,
        failure: failure_from_json(field(entries, "failure")?)?,
        shrinks: as_usize(field(entries, "shrinks")?)?,
        minimal: as_bool(field(entries, "minimal")?)?,
        path,
        path_arguments,
        seed: as_opt_u64(field(entries, "seed")?)?,
    })
}

/// Encode a coverage requirement. `coverage.fraction` must be finite (as
/// [`crate::cover`] requires) to produce valid RFC 8259 JSON.
pub(crate) fn coverage_to_json(coverage: &Coverage) -> Json {
    Json::Object(vec![
        ("name".into(), Json::Str(coverage.name.clone())),
        ("fraction".into(), Json::Float(coverage.fraction)),
    ])
}

pub(crate) fn coverage_from_json(value: &Json) -> Result<Coverage, String> {
    let entries = as_object(value)?;
    Ok(Coverage::new(
        as_str(field(entries, "name")?)?,
        as_f64(field(entries, "fraction")?)?,
    ))
}

pub(crate) fn recorded_to_json(recorded: &Recorded) -> Json {
    Json::Object(vec![
        ("seed".into(), Json::Int(recorded.seed)),
        ("attempt".into(), Json::count(recorded.attempt)),
        (
            "drawn".into(),
            Json::Array(
                recorded
                    .drawn
                    .iter()
                    .map(|(name, text)| {
                        Json::Array(vec![
                            Json::Str(name.clone()),
                            Json::Str(text.clone()),
                        ])
                    })
                    .collect(),
            ),
        ),
    ])
}

pub(crate) fn recorded_from_json(value: &Json) -> Result<Recorded, String> {
    let entries = as_object(value)?;
    let drawn = as_array(field(entries, "drawn")?)?
        .iter()
        .map(|pair| {
            let items = as_array(pair)?;
            if items.len() != 2 {
                return Err("drawn entry must be [name, value]".to_string());
            }
            Ok((
                as_str(&items[0])?.to_string(),
                as_str(&items[1])?.to_string(),
            ))
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Recorded::new(
        as_u64(field(entries, "seed")?)?,
        as_usize(field(entries, "attempt")?)?,
        drawn,
    ))
}

pub(crate) fn outcome_to_json(outcome: &Outcome) -> Json {
    Json::Object(vec![
        ("desc".into(), Json::Str(outcome.desc.clone())),
        ("negated".into(), Json::Bool(outcome.negated)),
        ("holds".into(), Json::Bool(outcome.holds)),
        ("duration".into(), duration_to_json(outcome.duration)),
        ("attempts".into(), Json::count(outcome.attempts)),
        ("discards".into(), Json::count(outcome.discards)),
        (
            "counter_example".into(),
            outcome
                .counter_example
                .as_ref()
                .map_or(Json::Null, counter_example_to_json),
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
                    .map(|(name, count)| (name.clone(), Json::count(*count)))
                    .collect(),
            ),
        ),
        (
            "coverage".into(),
            Json::Array(
                outcome.coverage.iter().map(coverage_to_json).collect(),
            ),
        ),
        ("replayed".into(), Json::count(outcome.replayed)),
        (
            "stale".into(),
            Json::Array(outcome.stale.iter().map(recorded_to_json).collect()),
        ),
    ])
}

pub(crate) fn outcome_from_json(value: &Json) -> Result<Outcome, String> {
    let entries = as_object(value)?;
    let counter_example = match field(entries, "counter_example")? {
        Json::Null => None,
        other => Some(counter_example_from_json(other)?),
    };
    let mut labels = BTreeMap::new();
    for (name, count) in as_object(field(entries, "labels")?)? {
        labels.insert(name.clone(), as_usize(count)?);
    }
    let coverage = as_array(field(entries, "coverage")?)?
        .iter()
        .map(coverage_from_json)
        .collect::<Result<Vec<_>, _>>()?;
    let stale = as_array(field(entries, "stale")?)?
        .iter()
        .map(recorded_from_json)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Outcome {
        desc: as_str(field(entries, "desc")?)?.into(),
        negated: as_bool(field(entries, "negated")?)?,
        holds: as_bool(field(entries, "holds")?)?,
        duration: duration_from_json(field(entries, "duration")?)?,
        attempts: as_usize(field(entries, "attempts")?)?,
        discards: as_usize(field(entries, "discards")?)?,
        counter_example,
        error: as_opt_str(field(entries, "error")?)?,
        labels,
        coverage,
        replayed: as_usize(field(entries, "replayed")?)?,
        stale,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::time::Duration;

    use super::{
        counter_example_from_json, counter_example_to_json, coverage_from_json,
        decode, encode, failure_from_json, failure_to_json, outcome_from_json,
        outcome_to_json, recorded_from_json, recorded_to_json,
    };
    use crate::search::{Argument, CounterExample, Coverage, Failure};
    use crate::specify::{Outcome, Recorded};

    #[test]
    fn failures_round_trip_losslessly() {
        let ntstatus = 0xC000_0005u32.cast_signed();
        let cases = [
            Failure::False,
            Failure::Err("boom\n\"quoted\" \u{e9}".into()),
            Failure::Panic {
                location: Some("src/lib.rs:12:3".into()),
                message: "assertion failed".into(),
            },
            Failure::Panic {
                location: None,
                message: String::new(),
            },
            Failure::Crash {
                signal: Some(11),
                code: None,
            },
            Failure::Crash {
                signal: None,
                code: Some(0),
            },
            Failure::Crash {
                signal: Some(i32::MIN),
                code: Some(i32::MAX),
            },
            Failure::Crash {
                signal: None,
                code: Some(ntstatus),
            },
            Failure::Crash {
                signal: None,
                code: None,
            },
            Failure::Timeout {
                limit: Duration::ZERO,
            },
            Failure::Timeout {
                limit: Duration::new(12, 345_678_901),
            },
            Failure::Timeout {
                limit: Duration::MAX,
            },
        ];
        for failure in cases {
            let line = encode(&failure_to_json(&failure));
            assert!(!line.contains('\n') && !line.contains('\r'));
            let parsed = decode(&line).expect("valid JSON");
            assert_eq!(failure_from_json(&parsed), Ok(failure));
        }
    }

    #[test]
    fn outcome_and_counter_example_round_trip_losslessly() {
        let arg = |name: &str, value: &str, pretty: Option<&str>| Argument {
            name: name.into(),
            value: value.into(),
            pretty: pretty.map(ToString::to_string),
        };
        let example = CounterExample {
            args: "(\"a\nb\", [1, 2])".into(),
            arguments: vec![
                arg("s", "\"a\\nb\"", None),
                arg("xs", "[1, 2]", Some("[1,\n 2]")),
            ],
            attempt: 7,
            failure: Failure::Crash {
                signal: None,
                code: Some(0xC000_00FDu32.cast_signed()),
            },
            shrinks: 3,
            minimal: false,
            path: vec!["(\"abc\", [9, 9])".into(), "(\"a\nb\", [1, 2])".into()],
            path_arguments: vec![
                vec![arg("s", "\"abc\"", None)],
                vec![arg("s", "\"a\\nb\"", None), arg("xs", "[1, 2]", None)],
            ],
            seed: Some(u64::MAX),
        };
        let mut labels = BTreeMap::new();
        labels.insert("empty".into(), 12);
        labels.insert("non-empty".into(), 88);
        let outcome = Outcome {
            desc: "a \"property\" with\nnewlines".into(),
            negated: true,
            holds: false,
            duration: Duration::new(4, 999_999_999),
            attempts: 100,
            discards: 3,
            counter_example: Some(example.clone()),
            error: Some("stale entry".into()),
            labels,
            coverage: vec![
                Coverage::new("non-empty", 1.0 / 3.0),
                Coverage::new("empty", 0.05),
            ],
            replayed: 2,
            stale: vec![Recorded::new(
                42,
                1,
                vec![("z".into(), "1".into()), ("a".into(), "2".into())],
            )],
        };

        let ex_line = encode(&counter_example_to_json(&example));
        assert!(!ex_line.contains('\n') && !ex_line.contains('\r'));
        assert_eq!(
            counter_example_from_json(&decode(&ex_line).unwrap()),
            Ok(example)
        );

        let line = encode(&outcome_to_json(&outcome));
        assert!(!line.contains('\n') && !line.contains('\r'));
        assert_eq!(outcome_from_json(&decode(&line).unwrap()), Ok(outcome));

        // Passing outcome with no counterexample, error, labels or stale, and
        // a counterexample with `seed: None`.
        let clean = Outcome {
            desc: "clean".into(),
            negated: false,
            holds: true,
            duration: Duration::ZERO,
            attempts: 10,
            discards: 0,
            counter_example: None,
            error: None,
            labels: BTreeMap::new(),
            coverage: Vec::new(),
            replayed: 0,
            stale: Vec::new(),
        };
        let clean_line = encode(&outcome_to_json(&clean));
        assert_eq!(outcome_from_json(&decode(&clean_line).unwrap()), Ok(clean));

        let unseeded = CounterExample {
            args: "0".into(),
            arguments: Vec::new(),
            attempt: 0,
            failure: Failure::False,
            shrinks: 0,
            minimal: true,
            path: Vec::new(),
            path_arguments: Vec::new(),
            seed: None,
        };
        let unseeded_line = encode(&counter_example_to_json(&unseeded));
        assert_eq!(
            counter_example_from_json(&decode(&unseeded_line).unwrap()),
            Ok(unseeded)
        );
    }

    #[test]
    fn recorded_and_coverage_accept_valid_inputs_and_reject_malformed_frames() {
        let recorded = Recorded::new(
            99,
            4,
            vec![("b".into(), "2".into()), ("a".into(), "1".into())],
        );
        let line = encode(&recorded_to_json(&recorded));
        assert_eq!(recorded_from_json(&decode(&line).unwrap()), Ok(recorded));

        // Coverage accepts integer and negative-integer JSON numbers.
        assert_eq!(
            coverage_from_json(
                &decode(r#"{"name":"a","fraction":1}"#).unwrap()
            ),
            Ok(Coverage::new("a", 1.0))
        );
        assert_eq!(
            coverage_from_json(
                &decode(r#"{"name":"a","fraction":-1}"#).unwrap()
            ),
            Ok(Coverage::new("a", -1.0))
        );
        assert!(
            coverage_from_json(
                &decode(r#"{"name":"a","fraction":"x"}"#).unwrap()
            )
            .is_err()
        );
        assert!(
            coverage_from_json(
                &decode(&format!(
                    r#"{{"name":"a","fraction":{}}}"#,
                    "9".repeat(400)
                ))
                .unwrap()
            )
            .is_err()
        );

        for bad_failure in [
            "[]",
            "{}",
            r#"{"kind":1}"#,
            r#"{"kind":"unknown"}"#,
            r#"{"kind":"panic","location":1,"message":"x"}"#,
            r#"{"kind":"crash","signal":99999999999,"code":null}"#,
            r#"{"kind":"crash","signal":-99999999999,"code":null}"#,
            r#"{"kind":"crash","signal":"bad","code":null}"#,
            r#"{"kind":"timeout","limit":"bad"}"#,
            r#"{"kind":"timeout","limit":[1,1000000000]}"#,
            r#"{"kind":"timeout","limit":[1,5000000000]}"#,
            r#"{"kind":"timeout","limit":[1]}"#,
            r#"{"kind":"timeout","limit":["x",0]}"#,
        ] {
            let parsed = decode(bad_failure).expect("valid JSON");
            assert!(failure_from_json(&parsed).is_err(), "{bad_failure}");
        }

        // Malformed Recorded, CounterExample, and Outcome frames.
        assert!(
            recorded_from_json(
                &decode(r#"{"seed":1,"attempt":0,"drawn":[["a"]]}"#).unwrap()
            )
            .is_err()
        );
        assert!(
            counter_example_from_json(
                &decode(
                    r#"{"args":"0","arguments":[],"attempt":0,"failure":{"kind":"false"},"shrinks":0,"minimal":"no","path":[],"path_arguments":[],"seed":null}"#
                )
                .unwrap()
            )
            .is_err()
        );
        assert!(
            counter_example_from_json(
                &decode(
                    r#"{"args":"0","arguments":[],"attempt":0,"failure":{"kind":"false"},"shrinks":0,"minimal":true,"path":[],"path_arguments":[],"seed":"bad"}"#
                )
                .unwrap()
            )
            .is_err()
        );
        // Duplicate label keys are rejected by strict JSON parsing.
        assert!(
            decode(
                r#"{"desc":"p","negated":false,"holds":true,"duration":[0,0],"attempts":1,"discards":0,"counter_example":null,"error":null,"labels":{"a":1,"a":2},"coverage":[],"replayed":0,"stale":[]}"#
            )
            .is_err()
        );
        // Truncated JSON and trailing garbage are rejected by decode.
        assert!(decode("{\"kind\":").is_err());
        assert!(decode("{\"kind\":\"false\"} junk").is_err());
    }
}
