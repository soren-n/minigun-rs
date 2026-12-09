//! Wire protocol between process-mode supervisors and workers.
//!
//! Hot-path progress ticks (`RD`, `R`, `RF`, `D`, `A`, `P`, `S`) are formatted
//! into a stack buffer with zero heap allocation and sent immediately. Cold-path
//! commands and outcomes use compact single-line JSON through [`crate::wire`].

use std::io::{self, Cursor, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::json::Json;
use crate::search::{Argument, CounterExample, Failure};
use crate::specify::{Outcome, Recorded};
use crate::wire;

use super::transport::{decode_path, encode_path};

/// Payload of [`Command::RunProperty`].
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RunCommand {
    pub(crate) module: String,
    pub(crate) desc: String,
    pub(crate) seed: u64,
    pub(crate) negated: bool,
    pub(crate) max_attempts: usize,
    pub(crate) deadline: Option<Duration>,
    pub(crate) shrink_deadline: Option<Duration>,
    pub(crate) recorded: Vec<Recorded>,
}

/// Payload of [`Command::Shrink`].
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ShrinkCommand {
    pub(crate) module: String,
    pub(crate) desc: String,
    pub(crate) rng_state: [u64; 4],
    pub(crate) accepted_path: Vec<usize>,
    pub(crate) start_index: usize,
    pub(crate) shrink_deadline: Option<Duration>,
    pub(crate) expected_failure: Failure,
}

/// Command sent from supervisor to a freshly spawned worker (one per worker).
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Command {
    /// Evaluate a single property from scratch (with recorded replays).
    RunProperty(RunCommand),
    /// Resume shrinking from `accepted_path` in the dissection drawn by
    /// `rng_state`, skipping the first `start_index` children.
    Shrink(ShrinkCommand),
}

/// Event sent from worker to supervisor.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum WorkerEvent {
    TryingReplay {
        index: usize,
        replayed: usize,
        rng_state: [u64; 4],
    },
    RunningReplay {
        index: usize,
    },
    ReplaysFinished {
        replayed: usize,
    },
    TryingDraw {
        attempt: usize,
        discards: usize,
        rng_state: [u64; 4],
    },
    RunningAttempt {
        attempt: usize,
    },
    PreparingShrink,
    RunningShrink {
        index: usize,
    },
    TempFixture(PathBuf),
    ReplaysChecked {
        stale: Vec<Recorded>,
        valid: Vec<(u64, usize)>,
    },
    Found(CounterExample),
    Node {
        args: String,
        arguments: Vec<Argument>,
    },
    AcceptedShrink {
        index: usize,
        args: String,
        arguments: Vec<Argument>,
        failure: Failure,
    },
    Done(Outcome),
    ShrinkDone {
        minimal: bool,
    },
    ShrinkInvalid,
    Error(String),
}

fn opt_duration_to_json(duration: Option<Duration>) -> Json {
    duration.map_or(Json::Null, wire::duration_to_json)
}

fn opt_duration_from_json(value: &Json) -> Result<Option<Duration>, String> {
    match value {
        Json::Null => Ok(None),
        other => wire::duration_from_json(other).map(Some),
    }
}

fn state_to_json(state: [u64; 4]) -> Json {
    Json::Array(state.into_iter().map(Json::Int).collect())
}

fn state_from_json(value: &Json) -> Result<[u64; 4], String> {
    let items = wire::as_array(value)?;
    if items.len() != 4 {
        return Err("rng_state must have 4 elements".to_string());
    }
    Ok([
        wire::as_u64(&items[0])?,
        wire::as_u64(&items[1])?,
        wire::as_u64(&items[2])?,
        wire::as_u64(&items[3])?,
    ])
}

/// Encode a [`Command`] as a single `\n`-terminated JSON line.
pub(crate) fn encode_command(command: &Command) -> String {
    let json = match command {
        Command::RunProperty(run) => Json::Object(vec![
            ("cmd".into(), Json::Str("run".into())),
            ("module".into(), Json::Str(run.module.clone())),
            ("desc".into(), Json::Str(run.desc.clone())),
            ("seed".into(), Json::Int(run.seed)),
            ("negated".into(), Json::Bool(run.negated)),
            ("max_attempts".into(), Json::count(run.max_attempts)),
            ("deadline".into(), opt_duration_to_json(run.deadline)),
            (
                "shrink_deadline".into(),
                opt_duration_to_json(run.shrink_deadline),
            ),
            (
                "recorded".into(),
                Json::Array(
                    run.recorded.iter().map(wire::recorded_to_json).collect(),
                ),
            ),
        ]),
        Command::Shrink(shrink) => Json::Object(vec![
            ("cmd".into(), Json::Str("shrink".into())),
            ("module".into(), Json::Str(shrink.module.clone())),
            ("desc".into(), Json::Str(shrink.desc.clone())),
            ("rng_state".into(), state_to_json(shrink.rng_state)),
            (
                "accepted_path".into(),
                Json::Array(
                    shrink
                        .accepted_path
                        .iter()
                        .copied()
                        .map(Json::count)
                        .collect(),
                ),
            ),
            ("start_index".into(), Json::count(shrink.start_index)),
            (
                "shrink_deadline".into(),
                opt_duration_to_json(shrink.shrink_deadline),
            ),
            (
                "expected_failure".into(),
                wire::failure_to_json(&shrink.expected_failure),
            ),
        ]),
    };
    let mut line = wire::encode(&json);
    line.push('\n');
    line
}

/// Decode a single command line.
pub(crate) fn decode_command(line: &str) -> Result<Command, String> {
    let parsed = wire::decode(line)?;
    let entries = wire::as_object(&parsed)?;
    match wire::as_str(wire::field(entries, "cmd")?)? {
        "run" => {
            let recorded = wire::as_array(wire::field(entries, "recorded")?)?
                .iter()
                .map(wire::recorded_from_json)
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Command::RunProperty(RunCommand {
                module: wire::as_str(wire::field(entries, "module")?)?.into(),
                desc: wire::as_str(wire::field(entries, "desc")?)?.into(),
                seed: wire::as_u64(wire::field(entries, "seed")?)?,
                negated: wire::as_bool(wire::field(entries, "negated")?)?,
                max_attempts: wire::as_usize(wire::field(
                    entries,
                    "max_attempts",
                )?)?,
                deadline: opt_duration_from_json(wire::field(
                    entries, "deadline",
                )?)?,
                shrink_deadline: opt_duration_from_json(wire::field(
                    entries,
                    "shrink_deadline",
                )?)?,
                recorded,
            }))
        }
        "shrink" => {
            let accepted_path =
                wire::as_array(wire::field(entries, "accepted_path")?)?
                    .iter()
                    .map(wire::as_usize)
                    .collect::<Result<Vec<_>, _>>()?;
            Ok(Command::Shrink(ShrinkCommand {
                module: wire::as_str(wire::field(entries, "module")?)?.into(),
                desc: wire::as_str(wire::field(entries, "desc")?)?.into(),
                rng_state: state_from_json(wire::field(entries, "rng_state")?)?,
                accepted_path,
                start_index: wire::as_usize(wire::field(
                    entries,
                    "start_index",
                )?)?,
                shrink_deadline: opt_duration_from_json(wire::field(
                    entries,
                    "shrink_deadline",
                )?)?,
                expected_failure: wire::failure_from_json(wire::field(
                    entries,
                    "expected_failure",
                )?)?,
            }))
        }
        other => Err(format!("unknown command \"{other}\"")),
    }
}

/// Format a hot-path tick into a 128-byte stack buffer and send it in one
/// `write_all` call with zero heap allocation.
fn write_stack_tick(
    writer: &mut impl Write,
    f: impl FnOnce(&mut Cursor<&mut [u8]>) -> io::Result<()>,
) -> io::Result<()> {
    let mut buf = [0u8; 128];
    let len = {
        let mut cursor = Cursor::new(&mut buf[..]);
        f(&mut cursor)?;
        usize::try_from(cursor.position()).expect("buffer fits usize")
    };
    writer.write_all(&buf[..len])
}

pub(crate) fn write_trying_replay(
    writer: &mut impl Write,
    index: usize,
    replayed: usize,
    s: [u64; 4],
) -> io::Result<()> {
    write_stack_tick(writer, |w| {
        writeln!(
            w,
            "RD {index} {replayed} {:x} {:x} {:x} {:x}",
            s[0], s[1], s[2], s[3]
        )
    })
}

pub(crate) fn write_running_replay(
    writer: &mut impl Write,
    index: usize,
) -> io::Result<()> {
    write_stack_tick(writer, |w| writeln!(w, "R {index}"))
}

pub(crate) fn write_replays_finished(
    writer: &mut impl Write,
    replayed: usize,
) -> io::Result<()> {
    write_stack_tick(writer, |w| writeln!(w, "RF {replayed}"))
}

pub(crate) fn write_trying_draw(
    writer: &mut impl Write,
    attempt: usize,
    discards: usize,
    s: [u64; 4],
) -> io::Result<()> {
    write_stack_tick(writer, |w| {
        writeln!(
            w,
            "D {attempt} {discards} {:x} {:x} {:x} {:x}",
            s[0], s[1], s[2], s[3]
        )
    })
}

pub(crate) fn write_running_attempt(
    writer: &mut impl Write,
    attempt: usize,
) -> io::Result<()> {
    write_stack_tick(writer, |w| writeln!(w, "A {attempt}"))
}

pub(crate) fn write_preparing_shrink(
    writer: &mut impl Write,
) -> io::Result<()> {
    writer.write_all(b"P\n")
}

pub(crate) fn write_running_shrink(
    writer: &mut impl Write,
    index: usize,
) -> io::Result<()> {
    write_stack_tick(writer, |w| writeln!(w, "S {index}"))
}

pub(crate) fn write_temp_fixture(
    writer: &mut impl Write,
    path: &Path,
) -> io::Result<()> {
    let encoded = encode_path(path);
    let mut line = String::with_capacity(encoded.len() + 3);
    line.push_str("T ");
    line.push_str(&encoded);
    line.push('\n');
    writer.write_all(line.as_bytes())
}

fn write_json_line(writer: &mut impl Write, value: &Json) -> io::Result<()> {
    let mut line = wire::encode(value);
    line.push('\n');
    writer.write_all(line.as_bytes())
}

pub(crate) fn write_replays_checked(
    writer: &mut impl Write,
    stale: &[Recorded],
    valid: &[(u64, usize)],
) -> io::Result<()> {
    let value = Json::Object(vec![
        ("ev".into(), Json::Str("replays_checked".into())),
        (
            "stale".into(),
            Json::Array(stale.iter().map(wire::recorded_to_json).collect()),
        ),
        (
            "valid".into(),
            Json::Array(
                valid
                    .iter()
                    .map(|&(seed, attempt)| {
                        Json::Array(vec![Json::Int(seed), Json::count(attempt)])
                    })
                    .collect(),
            ),
        ),
    ]);
    write_json_line(writer, &value)
}

pub(crate) fn write_found(
    writer: &mut impl Write,
    example: &CounterExample,
) -> io::Result<()> {
    let value = Json::Object(vec![
        ("ev".into(), Json::Str("found".into())),
        ("example".into(), wire::counter_example_to_json(example)),
    ]);
    write_json_line(writer, &value)
}

pub(crate) fn write_node(
    writer: &mut impl Write,
    args: &str,
    arguments: &[Argument],
) -> io::Result<()> {
    let value = Json::Object(vec![
        ("ev".into(), Json::Str("node".into())),
        ("args".into(), Json::Str(args.to_string())),
        (
            "arguments".into(),
            Json::Array(arguments.iter().map(wire::argument_to_json).collect()),
        ),
    ]);
    write_json_line(writer, &value)
}

pub(crate) fn write_accepted_shrink(
    writer: &mut impl Write,
    index: usize,
    args: &str,
    arguments: &[Argument],
    failure: &Failure,
) -> io::Result<()> {
    let value = Json::Object(vec![
        ("ev".into(), Json::Str("accepted".into())),
        ("index".into(), Json::count(index)),
        ("args".into(), Json::Str(args.to_string())),
        (
            "arguments".into(),
            Json::Array(arguments.iter().map(wire::argument_to_json).collect()),
        ),
        ("failure".into(), wire::failure_to_json(failure)),
    ]);
    write_json_line(writer, &value)
}

pub(crate) fn write_done(
    writer: &mut impl Write,
    outcome: &Outcome,
) -> io::Result<()> {
    let value = Json::Object(vec![
        ("ev".into(), Json::Str("done".into())),
        ("outcome".into(), wire::outcome_to_json(outcome)),
    ]);
    write_json_line(writer, &value)
}

pub(crate) fn write_shrink_done(
    writer: &mut impl Write,
    minimal: bool,
) -> io::Result<()> {
    let value = Json::Object(vec![
        ("ev".into(), Json::Str("shrink_done".into())),
        ("minimal".into(), Json::Bool(minimal)),
    ]);
    write_json_line(writer, &value)
}

pub(crate) fn write_shrink_invalid(writer: &mut impl Write) -> io::Result<()> {
    let value =
        Json::Object(vec![("ev".into(), Json::Str("shrink_invalid".into()))]);
    write_json_line(writer, &value)
}

pub(crate) fn write_error(
    writer: &mut impl Write,
    message: &str,
) -> io::Result<()> {
    let value = Json::Object(vec![
        ("ev".into(), Json::Str("error".into())),
        ("message".into(), Json::Str(message.to_string())),
    ]);
    write_json_line(writer, &value)
}

fn parse_usize(token: Option<&str>) -> Result<usize, String> {
    token
        .ok_or_else(|| "missing integer field".to_string())?
        .parse()
        .map_err(|_| "invalid integer field".to_string())
}

fn parse_hex_u64(token: Option<&str>) -> Result<u64, String> {
    let raw = token.ok_or_else(|| "missing hex state word".to_string())?;
    u64::from_str_radix(raw, 16)
        .map_err(|_| "invalid hex state word".to_string())
}

fn parse_state_fields(
    parts: &mut std::str::SplitAsciiWhitespace<'_>,
) -> Result<[u64; 4], String> {
    let state = [
        parse_hex_u64(parts.next())?,
        parse_hex_u64(parts.next())?,
        parse_hex_u64(parts.next())?,
        parse_hex_u64(parts.next())?,
    ];
    if parts.next().is_some() {
        return Err("unexpected trailing field in tick".to_string());
    }
    Ok(state)
}

/// Decode one worker-to-supervisor line (either an ASCII tick or a JSON event).
pub(crate) fn decode_event(line: &str) -> Result<WorkerEvent, String> {
    if line.starts_with('{') {
        return decode_json_event(line);
    }
    if line == "P" {
        return Ok(WorkerEvent::PreparingShrink);
    }
    if let Some(hex) = line.strip_prefix("T ") {
        return Ok(WorkerEvent::TempFixture(decode_path(hex)?));
    }
    let mut parts = line.split_ascii_whitespace();
    match parts.next() {
        Some("RD") => {
            let index = parse_usize(parts.next())?;
            let replayed = parse_usize(parts.next())?;
            let rng_state = parse_state_fields(&mut parts)?;
            Ok(WorkerEvent::TryingReplay {
                index,
                replayed,
                rng_state,
            })
        }
        Some("R") => {
            let index = parse_usize(parts.next())?;
            if parts.next().is_some() {
                return Err("unexpected trailing field in R tick".to_string());
            }
            Ok(WorkerEvent::RunningReplay { index })
        }
        Some("RF") => {
            let replayed = parse_usize(parts.next())?;
            if parts.next().is_some() {
                return Err("unexpected trailing field in RF tick".to_string());
            }
            Ok(WorkerEvent::ReplaysFinished { replayed })
        }
        Some("D") => {
            let attempt = parse_usize(parts.next())?;
            let discards = parse_usize(parts.next())?;
            let rng_state = parse_state_fields(&mut parts)?;
            Ok(WorkerEvent::TryingDraw {
                attempt,
                discards,
                rng_state,
            })
        }
        Some("A") => {
            let attempt = parse_usize(parts.next())?;
            if parts.next().is_some() {
                return Err("unexpected trailing field in A tick".to_string());
            }
            Ok(WorkerEvent::RunningAttempt { attempt })
        }
        Some("S") => {
            let index = parse_usize(parts.next())?;
            if parts.next().is_some() {
                return Err("unexpected trailing field in S tick".to_string());
            }
            Ok(WorkerEvent::RunningShrink { index })
        }
        _ => Err(format!("unrecognized worker frame \"{line}\"")),
    }
}

fn decode_json_event(line: &str) -> Result<WorkerEvent, String> {
    let parsed = wire::decode(line)?;
    let entries = wire::as_object(&parsed)?;
    match wire::as_str(wire::field(entries, "ev")?)? {
        "replays_checked" => {
            let stale = wire::as_array(wire::field(entries, "stale")?)?
                .iter()
                .map(wire::recorded_from_json)
                .collect::<Result<Vec<_>, _>>()?;
            let valid = wire::as_array(wire::field(entries, "valid")?)?
                .iter()
                .map(|pair| {
                    let items = wire::as_array(pair)?;
                    if items.len() != 2 {
                        return Err(
                            "valid replay entry must be [seed, attempt]"
                                .to_string(),
                        );
                    }
                    Ok((wire::as_u64(&items[0])?, wire::as_usize(&items[1])?))
                })
                .collect::<Result<Vec<_>, _>>()?;
            Ok(WorkerEvent::ReplaysChecked { stale, valid })
        }
        "found" => Ok(WorkerEvent::Found(wire::counter_example_from_json(
            wire::field(entries, "example")?,
        )?)),
        "node" => {
            let arguments = wire::as_array(wire::field(entries, "arguments")?)?
                .iter()
                .map(wire::argument_from_json)
                .collect::<Result<Vec<_>, _>>()?;
            Ok(WorkerEvent::Node {
                args: wire::as_str(wire::field(entries, "args")?)?.into(),
                arguments,
            })
        }
        "accepted" => {
            let arguments = wire::as_array(wire::field(entries, "arguments")?)?
                .iter()
                .map(wire::argument_from_json)
                .collect::<Result<Vec<_>, _>>()?;
            Ok(WorkerEvent::AcceptedShrink {
                index: wire::as_usize(wire::field(entries, "index")?)?,
                args: wire::as_str(wire::field(entries, "args")?)?.into(),
                arguments,
                failure: wire::failure_from_json(wire::field(
                    entries, "failure",
                )?)?,
            })
        }
        "done" => Ok(WorkerEvent::Done(wire::outcome_from_json(wire::field(
            entries, "outcome",
        )?)?)),
        "shrink_done" => Ok(WorkerEvent::ShrinkDone {
            minimal: wire::as_bool(wire::field(entries, "minimal")?)?,
        }),
        "shrink_invalid" => Ok(WorkerEvent::ShrinkInvalid),
        "error" => Ok(WorkerEvent::Error(
            wire::as_str(wire::field(entries, "message")?)?.into(),
        )),
        other => Err(format!("unknown worker event \"{other}\"")),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::PathBuf;
    use std::time::Duration;

    use super::{
        Command, WorkerEvent, decode_command, decode_event, encode_command,
        write_accepted_shrink, write_done, write_error, write_found,
        write_node, write_preparing_shrink, write_replays_checked,
        write_replays_finished, write_running_attempt, write_running_replay,
        write_running_shrink, write_shrink_done, write_shrink_invalid,
        write_temp_fixture, write_trying_draw, write_trying_replay,
    };
    use crate::search::{Argument, CounterExample, Failure};
    use crate::specify::{Outcome, Recorded};

    #[test]
    fn commands_round_trip() {
        let run = Command::RunProperty(super::RunCommand {
            module: "lists".into(),
            desc: "sorted\n\"quoted\"".into(),
            seed: u64::MAX,
            negated: true,
            max_attempts: 250,
            deadline: Some(Duration::new(12, 345_000_000)),
            shrink_deadline: None,
            recorded: vec![Recorded::new(
                9,
                3,
                vec![("x".into(), "42".into())],
            )],
        });
        let encoded = encode_command(&run);
        assert!(encoded.ends_with('\n'));
        assert_eq!(decode_command(encoded.trim_end_matches('\n')), Ok(run));

        let shrink = Command::Shrink(super::ShrinkCommand {
            module: "crashes".into(),
            desc: "aborts".into(),
            rng_state: [0, 1, u64::MAX, 0xdead_beef_cafe_babe],
            accepted_path: vec![0, 4, 2],
            start_index: 7,
            shrink_deadline: Some(Duration::ZERO),
            expected_failure: Failure::Crash {
                signal: Some(6),
                code: None,
            },
        });
        let encoded = encode_command(&shrink);
        assert_eq!(decode_command(encoded.trim_end_matches('\n')), Ok(shrink));
    }

    #[test]
    fn hot_ticks_round_trip() {
        let mut buf = Vec::new();
        let state = [0, 1, u64::MAX, 0x0123_4567_89ab_cdef];
        let temp = PathBuf::from(".minigun/temporary/deadbeef");

        write_trying_replay(&mut buf, 0, 2, state).unwrap();
        write_running_replay(&mut buf, 0).unwrap();
        write_replays_finished(&mut buf, 3).unwrap();
        write_trying_draw(&mut buf, 5, 1, state).unwrap();
        write_running_attempt(&mut buf, 5).unwrap();
        write_preparing_shrink(&mut buf).unwrap();
        write_running_shrink(&mut buf, 4).unwrap();
        write_temp_fixture(&mut buf, &temp).unwrap();

        let text = String::from_utf8(buf).expect("utf8");
        let events: Vec<WorkerEvent> = text
            .lines()
            .map(|line| decode_event(line).expect(line))
            .collect();
        assert_eq!(
            events,
            vec![
                WorkerEvent::TryingReplay {
                    index: 0,
                    replayed: 2,
                    rng_state: state,
                },
                WorkerEvent::RunningReplay { index: 0 },
                WorkerEvent::ReplaysFinished { replayed: 3 },
                WorkerEvent::TryingDraw {
                    attempt: 5,
                    discards: 1,
                    rng_state: state,
                },
                WorkerEvent::RunningAttempt { attempt: 5 },
                WorkerEvent::PreparingShrink,
                WorkerEvent::RunningShrink { index: 4 },
                WorkerEvent::TempFixture(temp),
            ]
        );
        for bad in ["", "X 1", "A 1 2", "D 0 0 1 2 3", "T zz", "{}"] {
            assert!(decode_event(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn cold_json_events_round_trip() {
        let mut buf = Vec::new();
        let arg = Argument {
            name: "x".into(),
            value: "10".into(),
            pretty: None,
        };
        let ce = CounterExample {
            args: "10".into(),
            arguments: vec![arg.clone()],
            attempt: 2,
            failure: Failure::False,
            shrinks: 0,
            minimal: true,
            path: Vec::new(),
            path_arguments: Vec::new(),
            seed: Some(7),
        };
        let outcome = Outcome {
            desc: "p".into(),
            negated: false,
            holds: true,
            duration: Duration::from_millis(5),
            attempts: 10,
            discards: 1,
            counter_example: None,
            error: None,
            labels: BTreeMap::new(),
            coverage: Vec::new(),
            replayed: 1,
            stale: Vec::new(),
        };
        let rec = Recorded::new(3, 1, vec![("_0".into(), "9".into())]);

        write_replays_checked(&mut buf, std::slice::from_ref(&rec), &[(7, 2)])
            .unwrap();
        write_found(&mut buf, &ce).unwrap();
        write_node(&mut buf, "10", std::slice::from_ref(&arg)).unwrap();
        write_accepted_shrink(
            &mut buf,
            1,
            "5",
            std::slice::from_ref(&arg),
            &Failure::False,
        )
        .unwrap();
        write_done(&mut buf, &outcome).unwrap();
        write_shrink_done(&mut buf, false).unwrap();
        write_shrink_invalid(&mut buf).unwrap();
        write_error(&mut buf, "spec panicked").unwrap();

        let text = String::from_utf8(buf).expect("utf8");
        let events: Vec<WorkerEvent> = text
            .lines()
            .map(|line| decode_event(line).expect(line))
            .collect();
        assert_eq!(
            events,
            vec![
                WorkerEvent::ReplaysChecked {
                    stale: vec![rec],
                    valid: vec![(7, 2)],
                },
                WorkerEvent::Found(ce),
                WorkerEvent::Node {
                    args: "10".into(),
                    arguments: vec![arg.clone()],
                },
                WorkerEvent::AcceptedShrink {
                    index: 1,
                    args: "5".into(),
                    arguments: vec![arg],
                    failure: Failure::False,
                },
                WorkerEvent::Done(outcome),
                WorkerEvent::ShrinkDone { minimal: false },
                WorkerEvent::ShrinkInvalid,
                WorkerEvent::Error("spec panicked".into()),
            ]
        );
    }

    fn wire_text() -> crate::generate::Generator<String> {
        crate::generate::bounded_strings(
            0,
            24,
            "ab\"'\\\n\r\t\u{1}\u{7f}\u{e9}\u{1f600} ",
        )
    }

    fn wire_failure() -> crate::generate::Generator<Failure> {
        use crate::generate::{choice, constant, int_range, options, tuples};
        choice(vec![
            constant(Failure::False),
            wire_text().map(Failure::Err),
            tuples((options(wire_text()), wire_text())).map(
                |(location, message)| Failure::Panic { location, message },
            ),
            tuples((
                options(int_range(1i32, 31)),
                options(int_range(-5i32, 255)),
            ))
            .map(|(signal, code)| Failure::Crash { signal, code }),
            int_range(0u64, 10_000_000).map(|micros| Failure::Timeout {
                limit: Duration::from_micros(micros),
            }),
        ])
    }

    #[derive(Clone, Debug)]
    struct FrameSample {
        module: String,
        desc: String,
        seed: u64,
        negated: bool,
        max_attempts: usize,
        deadline: Option<Duration>,
        failure: Failure,
        accepted_path: Vec<usize>,
        rng_state: [u64; 4],
    }

    fn command_frame_ok(cmd: Command) -> bool {
        let encoded = encode_command(&cmd);
        let line = encoded.strip_suffix('\n').unwrap_or("");
        encoded.ends_with('\n')
            && !line.contains('\n')
            && !line.contains('\r')
            && decode_command(line) == Ok(cmd)
    }

    fn events_frame_ok(s: &FrameSample) -> bool {
        let arg = Argument {
            name: "a".into(),
            value: s.desc.clone(),
            pretty: s.negated.then(|| s.desc.clone()),
        };
        let mut buf = Vec::new();
        write_accepted_shrink(
            &mut buf,
            s.max_attempts,
            &s.desc,
            std::slice::from_ref(&arg),
            &s.failure,
        )
        .unwrap();
        write_error(&mut buf, &s.desc).unwrap();
        write_temp_fixture(&mut buf, &PathBuf::from(&s.desc)).unwrap();
        let text = String::from_utf8(buf).unwrap();
        let lines: Vec<&str> = text.split('\n').collect();
        lines.len() == 4
            && lines[3].is_empty()
            && lines[..3].iter().all(|l| !l.contains('\r'))
            && decode_event(lines[0])
                == Ok(WorkerEvent::AcceptedShrink {
                    index: s.max_attempts,
                    args: s.desc.clone(),
                    arguments: vec![arg],
                    failure: s.failure.clone(),
                })
            && decode_event(lines[1]) == Ok(WorkerEvent::Error(s.desc.clone()))
            && decode_event(lines[2])
                == Ok(WorkerEvent::TempFixture(PathBuf::from(&s.desc)))
    }

    #[test]
    fn protocol_frames_are_single_line_and_round_trip() {
        use crate::generate::{
            bools, bounded_vecs, int_range, ints, options, tuples,
        };

        let sample_gen = tuples((
            wire_text(),
            wire_text(),
            ints::<u64>(),
            bools(),
            int_range(0usize, 10_000),
            options(int_range(0u64, 5_000_000).map(Duration::from_micros)),
            wire_failure(),
            bounded_vecs(0, 4, int_range(0usize, 32)),
            tuples((
                ints::<u64>(),
                ints::<u64>(),
                ints::<u64>(),
                ints::<u64>(),
            )),
        ))
        .map(
            |(
                module,
                desc,
                seed,
                negated,
                max_attempts,
                deadline,
                failure,
                accepted_path,
                (s0, s1, s2, s3),
            )| FrameSample {
                module,
                desc,
                seed,
                negated,
                max_attempts,
                deadline,
                failure,
                accepted_path,
                rng_state: [s0, s1, s2, s3],
            },
        );
        crate::check_with_seed(
            crate::prop(
                "protocol commands and events encode to single lines and round-trip",
                sample_gen,
                |s: FrameSample| {
                    let run_ok = command_frame_ok(Command::RunProperty(
                        super::RunCommand {
                            module: s.module.clone(),
                            desc: s.desc.clone(),
                            seed: s.seed,
                            negated: s.negated,
                            max_attempts: s.max_attempts,
                            deadline: s.deadline,
                            shrink_deadline: s.deadline,
                            recorded: vec![Recorded::new(
                                s.seed,
                                s.max_attempts,
                                vec![("x".into(), s.desc.clone())],
                            )],
                        },
                    ));
                    let shrink_ok = command_frame_ok(Command::Shrink(
                        super::ShrinkCommand {
                            module: s.module.clone(),
                            desc: s.desc.clone(),
                            rng_state: s.rng_state,
                            accepted_path: s.accepted_path.clone(),
                            start_index: s.max_attempts,
                            shrink_deadline: s.deadline,
                            expected_failure: s.failure.clone(),
                        },
                    ));
                    run_ok && shrink_ok && events_frame_ok(&s)
                },
            )
            .attempts(100),
            23,
        );
    }
}
