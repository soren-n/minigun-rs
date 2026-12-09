//! Crash and timeout shrink supervision across worker respawns.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::parallel::{Entry, PoolEvent};
use crate::report::describe_failure_kind;
use crate::search::{Argument, CounterExample, Failure, Search};
use crate::specify::{self, Outcome, Recorded};

use super::child::{ProfileEnv, SpawnFailure, WorkerProcess, crash_failure};
use super::protocol::{
    Command, ShrinkCommand, WorkerEvent, decode_event, encode_command,
};
use super::transport::{LineReader, ReadLine};
use super::{
    SupervisorCtx, Task, attempt_timed_out_first, failed_outcome, min_deadline,
};

/// State carried into [`shrink_loop`] when a property fails by crash/timeout or
/// when in-process `trim` of a non-crash failure crashes/times out mid-shrink.
pub(super) struct ShrinkResume {
    pub(super) rng_state: [u64; 4],
    pub(super) attempt: usize,
    pub(super) attempts: usize,
    pub(super) discards: usize,
    pub(super) replayed: usize,
    pub(super) seed: Option<u64>,
    pub(super) current_failure: Failure,
    pub(super) accepted_path: Vec<usize>,
    pub(super) start_index: usize,
    pub(super) path_texts: Vec<String>,
    pub(super) path_arguments: Vec<Vec<Argument>>,
    pub(super) announced: bool,
    pub(super) running_shrink: Option<usize>,
    pub(super) last_captured: Option<String>,
}

/// Outcome of one spawned [`Command::Shrink`] worker.
pub(super) enum ShrinkStep {
    /// Worker finished shrinking (local minimum or deadline reached).
    Finished { minimal: bool },
    /// Candidate `index` crashed/timed out with a matching failure kind.
    AcceptedCrash {
        index: usize,
        failure: Failure,
        captured: Option<String>,
    },
    /// Candidate `index` crashed/timed out with a different failure kind.
    Skip { index: usize },
    /// `shrink_deadline` expired mid-candidate; stop with `minimal = false`.
    BudgetExpired,
    /// Non-deterministic generator (`InvalidPath`).
    InvalidPath,
    /// Worker crashed/errored outside a candidate.
    WorkerFailed(String, Option<String>),
    /// Cancelled during unwind.
    Cancelled,
}

/// `O(1)` crash/hang shrink loop: each respawn restores `rng_state`, walks
/// `accepted_path`, formats the accepted node once via `Node`, and runs
/// non-crashing children in-process until the next crash, local minimum, or
/// `shrink_deadline`.
pub(super) fn shrink_loop(
    ctx: &SupervisorCtx<'_>,
    task: &Task,
    started: Instant,
    mut resume: ShrinkResume,
    stale: Vec<Recorded>,
    temp_paths: &mut Vec<PathBuf>,
) -> (Outcome, Option<String>) {
    loop {
        let remaining_shrink = task
            .allowance
            .shrink_deadline
            .map(|dl| dl.saturating_duration_since(Instant::now()));
        match run_shrink_worker(
            ctx,
            task,
            &mut resume,
            remaining_shrink,
            temp_paths,
        ) {
            ShrinkStep::AcceptedCrash {
                index,
                failure,
                captured,
            } => {
                resume.accepted_path.push(index);
                resume.current_failure = failure;
                resume.start_index = 0;
                resume.last_captured = captured;
            }
            ShrinkStep::Skip { index } => {
                resume.start_index = index + 1;
                if task
                    .allowance
                    .shrink_deadline
                    .is_some_and(|dl| Instant::now() >= dl)
                    && !resume.path_texts.is_empty()
                {
                    return finish_shrunk(
                        &task.entry,
                        started,
                        resume,
                        false,
                        stale,
                    );
                }
            }
            step => {
                return finish_shrink_step(
                    &task.entry,
                    started,
                    resume,
                    stale,
                    step,
                );
            }
        }
    }
}

fn finish_shrink_step(
    entry: &Entry,
    started: Instant,
    resume: ShrinkResume,
    stale: Vec<Recorded>,
    step: ShrinkStep,
) -> (Outcome, Option<String>) {
    let fail = |why: &str, stale, captured| {
        (
            failed_outcome(
                entry,
                why,
                started.elapsed(),
                resume.replayed,
                resume.attempts,
                resume.discards,
                stale,
            ),
            captured,
        )
    };
    match step {
        ShrinkStep::Finished { minimal } => {
            finish_shrunk(entry, started, resume, minimal, stale)
        }
        ShrinkStep::BudgetExpired => {
            finish_shrunk(entry, started, resume, false, stale)
        }
        ShrinkStep::InvalidPath => {
            let why = format!(
                "the failing attempt {} could not be reproduced for \
                 shrinking; its generators are not deterministic",
                resume.attempt + 1
            );
            fail(&why, stale, resume.last_captured)
        }
        ShrinkStep::WorkerFailed(why, captured) => {
            if resume.path_texts.is_empty() {
                fail(&why, stale, captured.or(resume.last_captured))
            } else {
                finish_shrunk(entry, started, resume, false, stale)
            }
        }
        ShrinkStep::Cancelled => fail("cancelled", stale, None),
        ShrinkStep::AcceptedCrash { .. } | ShrinkStep::Skip { .. } => {
            unreachable!("looping shrink steps are handled in shrink_loop")
        }
    }
}

fn spawn_shrink_worker(
    ctx: &SupervisorCtx<'_>,
    task: &Task,
    resume: &ShrinkResume,
    remaining_shrink: Option<Duration>,
) -> Result<(WorkerProcess, LineReader), ShrinkStep> {
    let shrink_profile = if ctx.footprints.is_some() {
        ProfileEnv::Discard
    } else {
        ProfileEnv::Inherit
    };
    let (process, mut reader) = match WorkerProcess::spawn_and_connect(
        ctx.exe,
        ctx.listener,
        ctx.fixture_root,
        ctx.cancelled,
        shrink_profile,
    ) {
        Ok(pair) => pair,
        Err(SpawnFailure::ExitedBeforeConnect(status, captured)) => {
            return Err(ShrinkStep::WorkerFailed(
                format!(
                    "shrink worker {} before starting",
                    describe_failure_kind(&crash_failure(Some(status)))
                ),
                captured,
            ));
        }
        Err(SpawnFailure::HandshakeTimeout(captured)) => {
            return Err(ShrinkStep::WorkerFailed(
                "shrink worker timed out during startup handshake".into(),
                captured,
            ));
        }
        Err(SpawnFailure::Cancelled) => return Err(ShrinkStep::Cancelled),
        Err(SpawnFailure::Io(error)) => {
            return Err(ShrinkStep::WorkerFailed(
                format!("failed to spawn shrink worker: {error}"),
                None,
            ));
        }
    };

    let command = Command::Shrink(ShrinkCommand {
        module: task.module_name.to_string(),
        desc: task.entry.desc.clone(),
        rng_state: resume.rng_state,
        accepted_path: resume.accepted_path.clone(),
        start_index: resume.start_index,
        shrink_deadline: remaining_shrink,
        expected_failure: resume.current_failure.clone(),
    });
    if reader
        .stream_mut()
        .send_all(encode_command(&command).as_bytes())
        .is_err()
    {
        drop(reader);
        let (status, captured) = process.finish_and_capture();
        return Err(ShrinkStep::WorkerFailed(
            format!(
                "shrink worker {} before receiving command",
                describe_failure_kind(&crash_failure(status))
            ),
            captured,
        ));
    }
    Ok((process, reader))
}

struct ShrinkProgress {
    running_shrink: Option<usize>,
    step_started: Instant,
    saw_node: bool,
    accepted_in_worker: bool,
}

/// Classify a timeout or crash (`Eof`) observed from a shrink worker.
pub(super) fn classify_shrink_abnormal(
    running_shrink: Option<usize>,
    current_failure: &Failure,
    failure: Failure,
    captured: Option<String>,
) -> ShrinkStep {
    match running_shrink {
        Some(index) if current_failure.same_kind(&failure) => {
            ShrinkStep::AcceptedCrash {
                index,
                failure,
                captured,
            }
        }
        Some(index) => ShrinkStep::Skip { index },
        None => ShrinkStep::WorkerFailed(
            format!(
                "shrink worker {} outside the law",
                describe_failure_kind(&failure)
            ),
            captured,
        ),
    }
}

enum ShrinkWorkerAction {
    Finished { minimal: bool },
    InvalidPath,
    Error(String),
    UnexpectedFrame,
}

fn apply_shrink_event(
    ctx: &SupervisorCtx<'_>,
    task: &Task,
    resume: &mut ShrinkResume,
    state: &mut ShrinkProgress,
    temp_paths: &mut Vec<PathBuf>,
    event: WorkerEvent,
) -> Option<ShrinkWorkerAction> {
    match event {
        WorkerEvent::TempFixture(path) => {
            temp_paths.push(path);
        }
        WorkerEvent::Node { args, arguments } => {
            state.saw_node = true;
            state.step_started = Instant::now();
            if resume.path_texts.len() == resume.accepted_path.len() {
                resume.path_texts.push(args.clone());
                resume.path_arguments.push(arguments.clone());
            }
            if !resume.announced {
                resume.announced = true;
                if !task.entry.negated {
                    let _ = ctx.events.send(PoolEvent::Found(
                        task.index,
                        CounterExample {
                            args,
                            arguments,
                            attempt: resume.attempt,
                            failure: resume.current_failure.clone(),
                            shrinks: 0,
                            minimal: true,
                            path: Vec::new(),
                            path_arguments: Vec::new(),
                            seed: resume.seed,
                        },
                    ));
                }
            }
        }
        WorkerEvent::PreparingShrink => {
            state.running_shrink = None;
            state.step_started = Instant::now();
        }
        WorkerEvent::RunningShrink { index } => {
            state.running_shrink = Some(index);
            state.step_started = Instant::now();
        }
        WorkerEvent::AcceptedShrink {
            index,
            args,
            arguments,
            failure,
        } => {
            resume.accepted_path.push(index);
            resume.path_texts.push(args);
            resume.path_arguments.push(arguments);
            resume.current_failure = failure;
            state.running_shrink = None;
            state.accepted_in_worker = true;
            state.step_started = Instant::now();
        }
        WorkerEvent::ShrinkDone { minimal } => {
            return Some(ShrinkWorkerAction::Finished { minimal });
        }
        WorkerEvent::ShrinkInvalid => {
            return Some(ShrinkWorkerAction::InvalidPath);
        }
        WorkerEvent::Error(why) => return Some(ShrinkWorkerAction::Error(why)),
        _ => return Some(ShrinkWorkerAction::UnexpectedFrame),
    }
    None
}

fn run_shrink_worker(
    ctx: &SupervisorCtx<'_>,
    task: &Task,
    resume: &mut ShrinkResume,
    remaining_shrink: Option<Duration>,
    temp_paths: &mut Vec<PathBuf>,
) -> ShrinkStep {
    let (process, mut reader) =
        match spawn_shrink_worker(ctx, task, resume, remaining_shrink) {
            Ok(pair) => pair,
            Err(step) => return step,
        };
    let mut state = ShrinkProgress {
        running_shrink: None,
        step_started: Instant::now(),
        saw_node: false,
        accepted_in_worker: false,
    };

    loop {
        let attempt_dl = ctx
            .attempt_timeout
            .and_then(|lim| state.step_started.checked_add(lim));
        // Only apply shrink_deadline once Node has been rendered and a
        // candidate is actively running, so a zero-budget final render worker
        // still gets to emit Node + ShrinkDone cleanly.
        let active_shrink_dl =
            if state.saw_node && state.running_shrink.is_some() {
                task.allowance.shrink_deadline
            } else {
                None
            };
        let read_dl = min_deadline(attempt_dl, active_shrink_dl);
        match reader.read_line_until(read_dl, Some(ctx.cancelled)) {
            Ok(ReadLine::Line(line)) => {
                if let Ok(event) = decode_event(&line) {
                    if let Some(action) = apply_shrink_event(
                        ctx, task, resume, &mut state, temp_paths, event,
                    ) {
                        return finish_shrink_worker_action(
                            process,
                            resume,
                            state.accepted_in_worker,
                            action,
                        );
                    }
                } else {
                    let captured = process.kill_and_capture();
                    return ShrinkStep::WorkerFailed(
                        "shrink worker sent an unexpected protocol frame"
                            .into(),
                        captured,
                    );
                }
            }
            Ok(ReadLine::Cancelled) => {
                let _ = process.kill_and_capture();
                return ShrinkStep::Cancelled;
            }
            Ok(ReadLine::TimedOut) => {
                let timed_out_by_attempt =
                    attempt_timed_out_first(attempt_dl, active_shrink_dl);
                let captured = process.kill_and_capture();
                if !timed_out_by_attempt {
                    return ShrinkStep::BudgetExpired;
                }
                let limit = ctx.attempt_timeout.unwrap_or_default();
                return classify_shrink_abnormal(
                    state.running_shrink,
                    &resume.current_failure,
                    Failure::Timeout { limit },
                    captured,
                );
            }
            Ok(ReadLine::Eof) => {
                let (status, captured) = process.finish_and_capture();
                return classify_shrink_abnormal(
                    state.running_shrink,
                    &resume.current_failure,
                    crash_failure(status),
                    captured,
                );
            }
            Err(error) => {
                let captured = process.kill_and_capture();
                return ShrinkStep::WorkerFailed(
                    format!("shrink worker IPC read error: {error}"),
                    captured,
                );
            }
        }
    }
}

fn finish_shrink_worker_action(
    process: WorkerProcess,
    resume: &mut ShrinkResume,
    accepted_in_worker: bool,
    action: ShrinkWorkerAction,
) -> ShrinkStep {
    match action {
        ShrinkWorkerAction::Finished { minimal } => {
            let (_, captured) = process.finish_and_capture();
            if accepted_in_worker && captured.is_some() {
                resume.last_captured = captured;
            }
            ShrinkStep::Finished { minimal }
        }
        ShrinkWorkerAction::InvalidPath => {
            let _ = process.finish_and_capture();
            ShrinkStep::InvalidPath
        }
        ShrinkWorkerAction::Error(why) => {
            let (_, captured) = process.finish_and_capture();
            ShrinkStep::WorkerFailed(why, captured)
        }
        ShrinkWorkerAction::UnexpectedFrame => {
            let captured = process.kill_and_capture();
            ShrinkStep::WorkerFailed(
                "shrink worker sent an unexpected protocol frame".into(),
                captured,
            )
        }
    }
}

/// Assemble the final [`Outcome`] after shrinking completes or stops early.
pub(super) fn finish_shrunk(
    entry: &Entry,
    started: Instant,
    resume: ShrinkResume,
    minimal: bool,
    stale: Vec<Recorded>,
) -> (Outcome, Option<String>) {
    let args = resume.path_texts.last().cloned().unwrap_or_default();
    let arguments = resume.path_arguments.last().cloned().unwrap_or_default();
    let path_arguments = if resume.path_arguments.iter().all(Vec::is_empty) {
        Vec::new()
    } else {
        resume.path_arguments
    };
    let example = CounterExample {
        args,
        arguments,
        attempt: resume.attempt,
        failure: resume.current_failure,
        shrinks: resume.path_texts.len().saturating_sub(1),
        minimal,
        path: resume.path_texts,
        path_arguments,
        seed: resume.seed,
    };
    let search = Search {
        attempts: resume.attempts,
        discards: resume.discards,
        counter_example: Some(example),
        labels: BTreeMap::new(),
        coverage: Vec::new(),
        replayed: resume.replayed,
    };
    let outcome = specify::finish_outcome(
        &entry.desc,
        entry.negated,
        started.elapsed(),
        search,
        stale,
    );
    let captured = if outcome.holds {
        None
    } else {
        resume.last_captured
    };
    (outcome, captured)
}
