//! Process-isolated evaluation of a run's properties.
//!
//! Each property runs in a freshly spawned worker copy of the test binary
//! (`["--minigun-worker", addr]`, authenticated via a 128-bit token passed on
//! `stdin`). Worker `stdout`/`stderr` are redirected to a temporary capture
//! file, suppressed on pass and tail-capped at 16 KiB on failure. Process-ending
//! crashes and per-attempt timeouts are caught, classified, and shrunk in
//! `O(1)` per respawn by restoring the failing draw's 256-bit [`Rng`](crate::Rng)
//! state.

mod child;
mod protocol;
mod shrink;
mod transport;
mod worker;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use crate::fixture;
use crate::footprint::{self, LlvmTools};
use crate::parallel::{self, Entry, PoolConfig, PoolEvent, Sink};
use crate::report::describe_failure_kind;
use crate::search::Failure;
use crate::specify::{self, Allowance, Outcome, Recorded};

use child::{
    ProfileEnv, SpawnFailure, WorkerProcess, crash_failure, next_capture_seq,
};
use protocol::{
    Command, RunCommand, WorkerEvent, decode_event, encode_command,
};
use shrink::{ShrinkResume, finish_shrunk, shrink_loop};
use transport::{LineReader, Listener, ReadLine};

pub(crate) use worker::{run_worker, worker_addr_from_args};

/// A property sent to a supervisor thread.
struct Task {
    index: usize,
    module_name: &'static str,
    entry: Entry,
    allowance: Allowance,
}

/// Configuration for recording per-property coverage footprints from workers.
pub(crate) struct FootprintRecorder {
    pub(crate) tools: LlvmTools,
    pub(crate) project_root: PathBuf,
}

/// Configuration for [`evaluate`].
pub(crate) struct ProcessConfig<'a> {
    pub(crate) seed: u64,
    pub(crate) module_names: &'a [&'static str],
    pub(crate) entries: &'a [Entry],
    pub(crate) jobs: usize,
    pub(crate) attempt_timeout: Option<Duration>,
    pub(crate) footprints: Option<FootprintRecorder>,
}

/// Coverage footprint data collected during [`evaluate`].
#[derive(Default)]
pub(crate) struct ProcessSummary {
    pub(crate) recorded_files: BTreeMap<String, Vec<String>>,
    pub(crate) any_profraw: bool,
    pub(crate) any_no_profraw: bool,
    pub(crate) footprint_errors: Vec<String>,
}

enum FootprintCapture {
    None,
    NoProfraw,
    Recorded(Vec<String>),
    Error(String),
}

/// Outcome of a property whose worker failed outside its law.
fn failed_outcome(
    entry: &Entry,
    why: &str,
    duration: Duration,
    replayed: usize,
    attempts: usize,
    discards: usize,
    stale: Vec<Recorded>,
) -> Outcome {
    let mut error =
        format!("Property \"{}\" could not be evaluated: {why}", entry.desc);
    if !stale.is_empty() {
        let stale_msg = specify::stale_error(&entry.desc, &stale);
        error = format!("{stale_msg}\n{error}");
    }
    Outcome {
        desc: entry.desc.clone(),
        negated: entry.negated,
        holds: false,
        duration,
        attempts,
        discards,
        counter_example: None,
        error: Some(error),
        labels: BTreeMap::new(),
        coverage: Vec::new(),
        replayed,
        stale,
    }
}

/// Minimum of two optional deadlines.
fn min_deadline(a: Option<Instant>, b: Option<Instant>) -> Option<Instant> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.min(y)),
        (Some(x), None) | (None, Some(x)) => Some(x),
        (None, None) => None,
    }
}

/// Whether `attempt_dl` governed a timeout before `shrink_dl`, decided from
/// the deadlines themselves rather than re-measuring wall time after killing
/// the worker.
fn attempt_timed_out_first(
    attempt_dl: Option<Instant>,
    shrink_dl: Option<Instant>,
) -> bool {
    match (attempt_dl, shrink_dl) {
        (Some(a), Some(s)) => a <= s,
        (Some(_), None) => true,
        (None, _) => false,
    }
}

/// State machine tracked by the supervisor during the initial `RunProperty`
/// worker execution.
enum RunState {
    BuildingSpec,
    TryingReplay {
        index: usize,
        replayed: usize,
        rng_state: [u64; 4],
    },
    RunningReplay {
        index: usize,
        replayed: usize,
        rng_state: [u64; 4],
    },
    BetweenReplays {
        replayed: usize,
    },
    TryingDraw {
        attempt: usize,
        discards: usize,
        rng_state: [u64; 4],
    },
    RunningAttempt {
        attempt: usize,
        discards: usize,
        rng_state: [u64; 4],
    },
    ShrinkingNonCrash(Box<ShrinkResume>),
}

/// Immutable per-supervisor context shared across property and shrink runs.
struct SupervisorCtx<'a> {
    exe: &'a Path,
    listener: &'a Listener,
    fixture_root: &'a Path,
    seed: u64,
    attempt_timeout: Option<Duration>,
    footprints: Option<&'a FootprintRecorder>,
    cancelled: &'a AtomicBool,
    events: &'a mpsc::Sender<PoolEvent<FootprintCapture>>,
}

fn spawn_failure_outcome(
    entry: &Entry,
    started: Instant,
    err: SpawnFailure,
) -> (Outcome, Option<String>) {
    let (why, captured) = match err {
        SpawnFailure::ExitedBeforeConnect(status, captured) => (
            format!(
                "worker {} before starting",
                describe_failure_kind(&crash_failure(Some(status)))
            ),
            captured,
        ),
        SpawnFailure::HandshakeTimeout(captured) => (
            "worker timed out during startup handshake".to_string(),
            captured,
        ),
        SpawnFailure::Cancelled => ("cancelled".to_string(), None),
        SpawnFailure::Io(error) => {
            (format!("failed to spawn worker process: {error}"), None)
        }
    };
    (
        failed_outcome(entry, &why, started.elapsed(), 0, 0, 0, Vec::new()),
        captured,
    )
}

/// Execute one property task in freshly spawned worker processes, shrinking
/// crashes and timeouts in `O(1)` per respawn.
fn run_property(
    ctx: &SupervisorCtx<'_>,
    task: &Task,
    temp_paths: &mut Vec<PathBuf>,
) -> (Outcome, Option<String>, FootprintCapture) {
    let started = Instant::now();
    let profile_env = ctx.footprints.map_or(ProfileEnv::Inherit, |_| {
        let seq = next_capture_seq();
        ProfileEnv::File(
            ctx.listener
                .scratch_dir()
                .join(format!("cov-{seq}.profraw")),
        )
    });
    let (process, mut reader) = match WorkerProcess::spawn_and_connect(
        ctx.exe,
        ctx.listener,
        ctx.fixture_root,
        ctx.cancelled,
        profile_env,
    ) {
        Ok(pair) => pair,
        Err(err) => {
            let (outcome, captured) =
                spawn_failure_outcome(&task.entry, started, err);
            return (outcome, captured, FootprintCapture::None);
        }
    };

    let now = Instant::now();
    let command = Command::RunProperty(RunCommand {
        module: task.module_name.to_string(),
        desc: task.entry.desc.clone(),
        seed: ctx.seed,
        negated: task.entry.negated,
        max_attempts: task.allowance.max_attempts,
        deadline: task
            .allowance
            .deadline
            .map(|dl| dl.saturating_duration_since(now)),
        shrink_deadline: task
            .allowance
            .shrink_deadline
            .map(|dl| dl.saturating_duration_since(now)),
        recorded: task.entry.recorded.clone(),
    });
    if reader
        .stream_mut()
        .send_all(encode_command(&command).as_bytes())
        .is_err()
    {
        drop(reader);
        let (status, captured) = process.finish_and_capture();
        let why = format!(
            "worker {} before receiving command",
            describe_failure_kind(&crash_failure(status))
        );
        return (
            failed_outcome(
                &task.entry,
                &why,
                started.elapsed(),
                0,
                0,
                0,
                Vec::new(),
            ),
            captured,
            FootprintCapture::None,
        );
    }

    let mut profraw_done = None;
    let (outcome, captured) = drive_initial_run(
        ctx,
        task,
        started,
        process,
        reader,
        temp_paths,
        &mut profraw_done,
    );
    let fp = extract_footprint(ctx, profraw_done);
    (outcome, captured, fp)
}

fn extract_footprint(
    ctx: &SupervisorCtx<'_>,
    profraw: Option<PathBuf>,
) -> FootprintCapture {
    let (Some(rec), Some(profraw)) = (ctx.footprints, profraw) else {
        return FootprintCapture::None;
    };
    let exists = fs::metadata(&profraw).is_ok_and(|meta| meta.len() > 0);
    if !exists {
        let _ = fs::remove_file(&profraw);
        return FootprintCapture::NoProfraw;
    }
    let result = footprint::extract_covered_files(
        &rec.tools,
        ctx.exe,
        &profraw,
        &rec.project_root,
    );
    let _ = fs::remove_file(&profraw);
    match result {
        Ok(files) => FootprintCapture::Recorded(files),
        Err(error) => FootprintCapture::Error(error.to_string()),
    }
}

struct InitialRun {
    phase: RunState,
    stale: Vec<Recorded>,
    valid_replays: Vec<(u64, usize)>,
    replayed_total: usize,
    step_started: Instant,
}

enum InitialAction {
    Done(Box<Outcome>),
    Error(String),
    ProtocolError(&'static str),
}

impl InitialRun {
    fn new() -> Self {
        Self {
            phase: RunState::BuildingSpec,
            stale: Vec::new(),
            valid_replays: Vec::new(),
            replayed_total: 0,
            step_started: Instant::now(),
        }
    }

    fn attempts_and_discards(&self) -> (usize, usize) {
        match &self.phase {
            RunState::TryingDraw {
                attempt, discards, ..
            } => (*attempt, *discards),
            RunState::RunningAttempt {
                attempt, discards, ..
            } => (attempt + 1, *discards),
            RunState::ShrinkingNonCrash(r) => (r.attempts, r.discards),
            _ => (0, 0),
        }
    }

    fn apply_event(
        &mut self,
        ctx: &SupervisorCtx<'_>,
        task: &Task,
        temp_paths: &mut Vec<PathBuf>,
        event: WorkerEvent,
    ) -> Option<InitialAction> {
        match event {
            WorkerEvent::TempFixture(path) => {
                // Never resets attempt_timeout.
                temp_paths.push(path);
            }
            WorkerEvent::ReplaysChecked { stale, valid } => {
                self.stale = stale;
                self.valid_replays = valid;
                self.step_started = Instant::now();
            }
            WorkerEvent::TryingReplay {
                index,
                replayed,
                rng_state,
            } => {
                self.replayed_total = replayed;
                self.phase = RunState::TryingReplay {
                    index,
                    replayed,
                    rng_state,
                };
                self.step_started = Instant::now();
            }
            WorkerEvent::RunningReplay { index } => {
                if let RunState::TryingReplay {
                    replayed,
                    rng_state,
                    ..
                } = self.phase
                {
                    self.phase = RunState::RunningReplay {
                        index,
                        replayed,
                        rng_state,
                    };
                    self.step_started = Instant::now();
                }
            }
            WorkerEvent::ReplaysFinished { replayed } => {
                self.replayed_total = replayed;
                self.phase = RunState::BetweenReplays { replayed };
                self.step_started = Instant::now();
            }
            WorkerEvent::TryingDraw {
                attempt,
                discards,
                rng_state,
            } => {
                self.phase = RunState::TryingDraw {
                    attempt,
                    discards,
                    rng_state,
                };
                self.step_started = Instant::now();
            }
            WorkerEvent::RunningAttempt { attempt } => {
                if let RunState::TryingDraw {
                    discards,
                    rng_state,
                    ..
                } = self.phase
                {
                    self.phase = RunState::RunningAttempt {
                        attempt,
                        discards,
                        rng_state,
                    };
                    self.step_started = Instant::now();
                }
            }
            WorkerEvent::Found(example) => {
                return self.handle_found(ctx, task, example);
            }
            WorkerEvent::PreparingShrink
            | WorkerEvent::RunningShrink { .. }
            | WorkerEvent::AcceptedShrink { .. } => {
                self.apply_shrink_tick(event);
            }
            WorkerEvent::Done(outcome) => {
                return Some(InitialAction::Done(Box::new(outcome)));
            }
            WorkerEvent::Error(why) => return Some(InitialAction::Error(why)),
            WorkerEvent::Node { .. }
            | WorkerEvent::ShrinkDone { .. }
            | WorkerEvent::ShrinkInvalid => {
                return Some(InitialAction::ProtocolError(
                    "worker sent an unexpected protocol frame",
                ));
            }
        }
        None
    }

    fn handle_found(
        &mut self,
        ctx: &SupervisorCtx<'_>,
        task: &Task,
        example: crate::search::CounterExample,
    ) -> Option<InitialAction> {
        let (rng_state, attempts, discards, replayed) = match self.phase {
            RunState::RunningReplay {
                replayed,
                rng_state,
                ..
            } => (rng_state, 0, 0, replayed + 1),
            RunState::RunningAttempt {
                attempt,
                discards,
                rng_state,
            } => (rng_state, attempt + 1, discards, self.replayed_total),
            _ => {
                return Some(InitialAction::ProtocolError(
                    "worker sent Found outside a running attempt or replay",
                ));
            }
        };
        if !task.entry.negated {
            let _ = ctx
                .events
                .send(PoolEvent::Found(task.index, example.clone()));
        }
        self.phase = RunState::ShrinkingNonCrash(Box::new(ShrinkResume {
            rng_state,
            attempt: example.attempt,
            attempts,
            discards,
            replayed,
            seed: example.seed,
            current_failure: example.failure,
            accepted_path: Vec::new(),
            start_index: 0,
            path_texts: vec![example.args],
            path_arguments: vec![example.arguments],
            announced: true,
            running_shrink: None,
            last_captured: None,
        }));
        self.step_started = Instant::now();
        None
    }

    fn apply_shrink_tick(&mut self, event: WorkerEvent) {
        let RunState::ShrinkingNonCrash(resume) = &mut self.phase else {
            return;
        };
        match event {
            WorkerEvent::PreparingShrink => resume.running_shrink = None,
            WorkerEvent::RunningShrink { index } => {
                resume.running_shrink = Some(index);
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
                resume.running_shrink = None;
            }
            _ => return,
        }
        self.step_started = Instant::now();
    }

    fn active_shrink_deadline(&self, task: &Task) -> Option<Instant> {
        match &self.phase {
            RunState::ShrinkingNonCrash(resume)
                if resume.running_shrink.is_some() =>
            {
                task.allowance.shrink_deadline
            }
            _ => None,
        }
    }
}

fn finish_initial_action(
    task: &Task,
    started: Instant,
    process: WorkerProcess,
    run: InitialRun,
    profraw_out: &mut Option<PathBuf>,
    action: InitialAction,
) -> (Outcome, Option<String>) {
    match action {
        InitialAction::Done(outcome) => {
            let (_, captured, profraw) = process.finish_with_profraw();
            *profraw_out = profraw;
            let captured = if outcome.holds { None } else { captured };
            (*outcome, captured)
        }
        InitialAction::Error(why) => {
            let (_, captured) = process.finish_and_capture();
            let (attempts, discards) = run.attempts_and_discards();
            (
                failed_outcome(
                    &task.entry,
                    &why,
                    started.elapsed(),
                    run.replayed_total,
                    attempts,
                    discards,
                    run.stale,
                ),
                captured,
            )
        }
        InitialAction::ProtocolError(why) => {
            let captured = process.kill_and_capture();
            (
                failed_outcome(
                    &task.entry,
                    why,
                    started.elapsed(),
                    run.replayed_total,
                    0,
                    0,
                    run.stale,
                ),
                captured,
            )
        }
    }
}

fn drive_initial_run(
    ctx: &SupervisorCtx<'_>,
    task: &Task,
    started: Instant,
    process: WorkerProcess,
    mut reader: LineReader,
    temp_paths: &mut Vec<PathBuf>,
    profraw_out: &mut Option<PathBuf>,
) -> (Outcome, Option<String>) {
    let mut run = InitialRun::new();
    loop {
        let attempt_dl = ctx
            .attempt_timeout
            .and_then(|lim| run.step_started.checked_add(lim));
        let active_shrink_dl = run.active_shrink_deadline(task);
        let read_dl = min_deadline(attempt_dl, active_shrink_dl);
        match reader.read_line_until(read_dl, Some(ctx.cancelled)) {
            Ok(ReadLine::Line(line)) => {
                let action = match decode_event(&line) {
                    Ok(event) => run.apply_event(ctx, task, temp_paths, event),
                    Err(_) => Some(InitialAction::ProtocolError(
                        "worker sent an unexpected protocol frame",
                    )),
                };
                if let Some(action) = action {
                    return finish_initial_action(
                        task,
                        started,
                        process,
                        run,
                        profraw_out,
                        action,
                    );
                }
            }
            Ok(ReadLine::Cancelled) => {
                let _ = process.kill_and_capture();
                let outcome = failed_outcome(
                    &task.entry,
                    "cancelled",
                    started.elapsed(),
                    run.replayed_total,
                    0,
                    0,
                    run.stale,
                );
                return (outcome, None);
            }
            Ok(ReadLine::TimedOut) => {
                let timed_out_by_attempt =
                    attempt_timed_out_first(attempt_dl, active_shrink_dl);
                let captured = process.kill_and_capture();
                if !timed_out_by_attempt
                    && let RunState::ShrinkingNonCrash(mut resume) = run.phase
                {
                    resume.last_captured = captured;
                    return finish_shrunk(
                        &task.entry,
                        started,
                        *resume,
                        false,
                        run.stale,
                    );
                }
                let limit = ctx.attempt_timeout.unwrap_or_default();
                return handle_initial_abnormal(
                    ctx,
                    task,
                    started,
                    run,
                    Failure::Timeout { limit },
                    captured,
                    temp_paths,
                );
            }
            Ok(ReadLine::Eof) => {
                let (status, captured) = process.finish_and_capture();
                return handle_initial_abnormal(
                    ctx,
                    task,
                    started,
                    run,
                    crash_failure(status),
                    captured,
                    temp_paths,
                );
            }
            Err(error) => {
                let captured = process.kill_and_capture();
                let outcome = failed_outcome(
                    &task.entry,
                    &format!("IPC read error: {error}"),
                    started.elapsed(),
                    run.replayed_total,
                    0,
                    0,
                    run.stale,
                );
                return (outcome, captured);
            }
        }
    }
}

fn new_crash_resume(
    rng_state: [u64; 4],
    attempt: usize,
    counts: (usize, usize, usize),
    seed: Option<u64>,
    failure: Failure,
    captured: Option<String>,
) -> ShrinkResume {
    let (attempts, discards, replayed) = counts;
    ShrinkResume {
        rng_state,
        attempt,
        attempts,
        discards,
        replayed,
        seed,
        current_failure: failure,
        accepted_path: Vec::new(),
        start_index: 0,
        path_texts: Vec::new(),
        path_arguments: Vec::new(),
        announced: false,
        running_shrink: None,
        last_captured: captured,
    }
}

fn pre_law_abnormal(
    phase: &RunState,
    kind: &str,
    replayed_total: usize,
) -> Option<(String, usize, usize, usize)> {
    match *phase {
        RunState::BuildingSpec => Some((
            format!("worker {kind} while building its module's spec()"),
            0,
            0,
            0,
        )),
        RunState::TryingReplay {
            index, replayed, ..
        } => Some((
            format!(
                "worker {kind} while preparing recorded replay {}",
                index + 1
            ),
            replayed,
            0,
            0,
        )),
        RunState::BetweenReplays { replayed } => Some((
            format!("worker {kind} between replays and attempts"),
            replayed,
            0,
            0,
        )),
        RunState::TryingDraw {
            attempt, discards, ..
        } => Some((
            format!(
                "worker {kind} while drawing arguments (attempt {})",
                attempt + 1
            ),
            replayed_total,
            attempt,
            discards,
        )),
        _ => None,
    }
}

fn handle_initial_abnormal(
    ctx: &SupervisorCtx<'_>,
    task: &Task,
    started: Instant,
    run: InitialRun,
    failure: Failure,
    captured: Option<String>,
    temp_paths: &mut Vec<PathBuf>,
) -> (Outcome, Option<String>) {
    let kind = describe_failure_kind(&failure);
    if let Some((why, replayed, attempts, discards)) =
        pre_law_abnormal(&run.phase, &kind, run.replayed_total)
    {
        return (
            failed_outcome(
                &task.entry,
                &why,
                started.elapsed(),
                replayed,
                attempts,
                discards,
                run.stale,
            ),
            captured,
        );
    }
    match run.phase {
        RunState::RunningReplay {
            index,
            replayed,
            rng_state,
        } => {
            let Some(&(replay_seed, replay_attempt)) =
                run.valid_replays.get(index)
            else {
                return (
                    failed_outcome(
                        &task.entry,
                        "worker reported an unknown replay index",
                        started.elapsed(),
                        replayed,
                        0,
                        0,
                        run.stale,
                    ),
                    captured,
                );
            };
            let resume = new_crash_resume(
                rng_state,
                replay_attempt,
                (0, 0, replayed + 1),
                Some(replay_seed),
                failure,
                captured,
            );
            shrink_loop(ctx, task, started, resume, run.stale, temp_paths)
        }
        RunState::RunningAttempt {
            attempt,
            discards,
            rng_state,
        } => {
            let resume = new_crash_resume(
                rng_state,
                attempt,
                (attempt + 1, discards, run.replayed_total),
                None,
                failure,
                captured,
            );
            shrink_loop(ctx, task, started, resume, run.stale, temp_paths)
        }
        RunState::ShrinkingNonCrash(mut resume) => {
            if resume.last_captured.is_none() {
                resume.last_captured = captured;
            }
            if let Some(idx) = resume.running_shrink {
                resume.start_index = idx + 1;
                resume.running_shrink = None;
                shrink_loop(ctx, task, started, *resume, run.stale, temp_paths)
            } else {
                finish_shrunk(&task.entry, started, *resume, false, run.stale)
            }
        }
        RunState::BuildingSpec
        | RunState::TryingReplay { .. }
        | RunState::BetweenReplays { .. }
        | RunState::TryingDraw { .. } => {
            unreachable!("pre-law phases handled above")
        }
    }
}

struct SuperviseConfig {
    seed: u64,
    worker: usize,
    exe: PathBuf,
    fixture_root: PathBuf,
    attempt_timeout: Option<Duration>,
    footprints: Option<Arc<FootprintRecorder>>,
    cancelled: Arc<AtomicBool>,
}

/// Supervisor thread loop: owns one IPC listener and executes tasks in freshly
/// spawned worker processes until its task channel closes or `cancelled` fires.
fn supervise(
    config: &SuperviseConfig,
    tasks: &mpsc::Receiver<Task>,
    events: &mpsc::Sender<PoolEvent<FootprintCapture>>,
) {
    let listener = match Listener::bind() {
        Ok(listener) => listener,
        Err(error) => {
            while let Ok(task) = tasks.recv() {
                let outcome = failed_outcome(
                    &task.entry,
                    &format!("failed to bind worker IPC listener: {error}"),
                    Duration::ZERO,
                    0,
                    0,
                    0,
                    Vec::new(),
                );
                if events
                    .send(PoolEvent::Done {
                        index: task.index,
                        worker: config.worker,
                        outcome: Box::new(outcome),
                        captured: None,
                        paths: Vec::new(),
                        extra: FootprintCapture::None,
                    })
                    .is_err()
                {
                    break;
                }
            }
            return;
        }
    };
    let ctx = SupervisorCtx {
        exe: &config.exe,
        listener: &listener,
        fixture_root: &config.fixture_root,
        seed: config.seed,
        attempt_timeout: config.attempt_timeout,
        footprints: config.footprints.as_deref(),
        cancelled: &config.cancelled,
        events,
    };
    while let Ok(task) = tasks.recv() {
        if config.cancelled.load(Ordering::Relaxed) {
            break;
        }
        let mut temp_paths = Vec::new();
        let (outcome, captured, fp) =
            run_property(&ctx, &task, &mut temp_paths);
        if let Err(mpsc::SendError(PoolEvent::Done { paths, .. })) = events
            .send(PoolEvent::Done {
                index: task.index,
                worker: config.worker,
                outcome: Box::new(outcome),
                captured,
                paths: temp_paths,
                extra: fp,
            })
        {
            // Main thread dropped its receiver (e.g. unwinding); clean up any
            // temporary fixture directories created by this task's workers.
            for path in paths.into_iter().rev() {
                let _ = fixture::remove_tree(&path);
            }
            break;
        }
    }
}

fn record_footprint_capture(
    summary: &mut ProcessSummary,
    desc: &str,
    capture: FootprintCapture,
) {
    match capture {
        FootprintCapture::None => {}
        FootprintCapture::NoProfraw => {
            summary.any_no_profraw = true;
        }
        FootprintCapture::Recorded(files) => {
            summary.any_profraw = true;
            summary.recorded_files.insert(desc.to_string(), files);
        }
        FootprintCapture::Error(err) => {
            summary.any_profraw = true;
            summary
                .footprint_errors
                .push(format!("Footprint for \"{desc}\": {err}"));
        }
    }
}

/// Evaluate `config.entries` using `config.jobs` supervisor threads, each
/// running one freshly spawned worker process at a time.
///
/// Mirrors [`crate::parallel::evaluate`]: preserves sequential reporting order,
/// adopts every worker-created temporary fixture directory into the caller's
/// [`fixture::scope`] (even on crash, timeout, or unwind), and delivers
/// tail-capped captured output on failure through [`Sink::captured_output`].
///
/// # Panics
///
/// When `config.jobs` is zero, `current_exe` cannot be determined, or a
/// supervisor thread cannot be spawned.
pub(crate) fn evaluate(
    config: ProcessConfig<'_>,
    allowance: &mut dyn FnMut(&str) -> Allowance,
    finished: &mut dyn FnMut(&str),
    sink: &mut dyn Sink,
) -> ProcessSummary {
    assert!(
        config.jobs >= 1,
        "process evaluation needs a job, got jobs = 0"
    );
    let mut summary = ProcessSummary::default();
    if config.entries.is_empty() {
        return summary;
    }
    let exe = std::env::current_exe().unwrap_or_else(|error| {
        panic!("cannot determine current test binary for process mode: {error}")
    });
    let root = fixture::root();
    let cancelled = Arc::new(AtomicBool::new(false));
    let footprints = config.footprints.map(Arc::new);
    parallel::dispatch(
        &PoolConfig {
            count: config.entries.len(),
            jobs: config.jobs,
            thread_prefix: "minigun supervisor",
            cancelled: Some(Arc::clone(&cancelled)),
        },
        |worker, receiver, sender| {
            let supervise_config = SuperviseConfig {
                seed: config.seed,
                worker,
                exe: exe.clone(),
                fixture_root: root.clone(),
                attempt_timeout: config.attempt_timeout,
                footprints: footprints.clone(),
                cancelled: Arc::clone(&cancelled),
            };
            thread::Builder::new()
                .name(format!("minigun supervisor {}", worker + 1))
                .spawn(move || supervise(&supervise_config, &receiver, &sender))
                .unwrap_or_else(|error| {
                    panic!("cannot spawn a minigun supervisor: {error}")
                })
        },
        |index| {
            let entry = config.entries[index].clone();
            Task {
                index,
                module_name: config.module_names[entry.module],
                allowance: allowance(&entry.desc),
                entry,
            }
        },
        |index, fp| {
            let desc = &config.entries[index].desc;
            finished(desc);
            record_footprint_capture(&mut summary, desc, fp);
        },
        sink,
    );
    summary
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    use super::child::{AcceptError, accept_authenticated, read_tail_capped};
    use super::shrink::{
        ShrinkResume, ShrinkStep, classify_shrink_abnormal, finish_shrunk,
    };
    use super::transport::{Listener, Stream, short_hex};
    use super::{attempt_timed_out_first, failed_outcome};
    use crate::parallel::Entry;
    use crate::search::{Argument, Failure};
    use crate::specify::{Recorded, Spec};

    fn temp_file(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "minigun-unit-process-{name}-{}-{}",
            std::process::id(),
            short_hex()
        ))
    }

    #[test]
    fn read_tail_capped_handles_empty_exact_utf8_boundary_and_binary() {
        let empty = temp_file("empty");
        fs::write(&empty, b"").unwrap();
        assert_eq!(read_tail_capped(&empty, 16), None);
        let _ = fs::remove_file(&empty);

        let short = temp_file("short");
        fs::write(&short, "hello\nworld\n").unwrap();
        assert_eq!(
            read_tail_capped(&short, 64),
            Some("hello\nworld\n".to_string())
        );
        let _ = fs::remove_file(&short);

        // Truncation landing on any of the 3 continuation bytes of a 4-byte
        // UTF-8 character advances cleanly to the next valid boundary.
        let utf8 = temp_file("utf8");
        let payload = format!("{}a\u{10348}tail", "x".repeat(20));
        fs::write(&utf8, payload.as_bytes()).unwrap();
        for max_bytes in [5, 6, 7] {
            let capped = read_tail_capped(&utf8, max_bytes).expect("capped");
            assert!(
                capped.starts_with(&format!(
                    "... (output truncated to last {max_bytes} bytes)"
                )),
                "{capped:?}"
            );
            assert!(capped.ends_with("\ntail"), "{capped:?}");
            assert!(!capped.contains('\u{fffd}'), "{capped:?}");
        }
        let _ = fs::remove_file(&utf8);

        // Arbitrary non-UTF-8 bytes from FFI do not fail.
        let bin = temp_file("bin");
        fs::write(&bin, [0xff, 0xfe, b'o', b'k']).unwrap();
        let text = read_tail_capped(&bin, 16).expect("bin");
        assert!(text.ends_with("ok"));
        let _ = fs::remove_file(&bin);
    }

    #[test]
    fn attempt_timed_out_first_never_misclassifies_shrink_deadline() {
        let now = Instant::now();
        let sooner = now + Duration::from_millis(10);
        let later = now + Duration::from_millis(50);
        assert!(attempt_timed_out_first(Some(sooner), Some(later)));
        assert!(attempt_timed_out_first(Some(sooner), Some(sooner)));
        assert!(!attempt_timed_out_first(Some(later), Some(sooner)));
        assert!(attempt_timed_out_first(Some(sooner), None));
        assert!(!attempt_timed_out_first(None, Some(sooner)));
        assert!(!attempt_timed_out_first(None, None));
    }

    #[test]
    fn failed_outcome_with_stale_has_no_spurious_not_tested_error() {
        fn empty_spec() -> Spec {
            crate::conj![]
        }
        let entry = Entry {
            module: 0,
            build: empty_spec,
            desc: "broken prop".into(),
            negated: false,
            recorded: Vec::new(),
        };
        let stale = vec![Recorded::new(11, 2, vec![("x".into(), "9".into())])];
        let outcome = failed_outcome(
            &entry,
            "worker crashed while drawing arguments",
            Duration::from_millis(5),
            0,
            0,
            0,
            stale.clone(),
        );
        assert!(!outcome.holds);
        assert_eq!(outcome.stale, stale);
        let err = outcome.error.expect("error");
        assert!(err.contains("no longer draw"), "{err}");
        assert!(err.contains("could not be evaluated"), "{err}");
        assert!(!err.contains("was not tested"), "{err}");
    }

    #[test]
    fn finish_shrunk_assembles_counter_example_and_drops_capture_when_holding()
    {
        fn empty_spec() -> Spec {
            crate::conj![]
        }
        let make_entry = |negated| Entry {
            module: 0,
            build: empty_spec,
            desc: "p".into(),
            negated,
            recorded: Vec::new(),
        };
        let make_resume = |named: bool| ShrinkResume {
            rng_state: [1, 2, 3, 4],
            attempt: 4,
            attempts: 5,
            discards: 1,
            replayed: 0,
            seed: None,
            current_failure: Failure::Crash {
                signal: Some(6),
                code: None,
            },
            accepted_path: vec![0],
            start_index: 0,
            path_texts: vec!["10".into(), "5".into()],
            path_arguments: if named {
                vec![
                    vec![Argument::new("x", &10)],
                    vec![Argument::new("x", &5)],
                ]
            } else {
                vec![Vec::new(), Vec::new()]
            },
            announced: true,
            running_shrink: None,
            last_captured: Some("stderr boom\n".into()),
        };

        let (outcome, captured) = finish_shrunk(
            &make_entry(false),
            Instant::now(),
            make_resume(true),
            true,
            Vec::new(),
        );
        assert!(!outcome.holds);
        assert_eq!(captured.as_deref(), Some("stderr boom\n"));
        let ce = outcome.counter_example.expect("counter example");
        assert_eq!(ce.args, "5");
        assert_eq!(ce.shrinks, 1);
        assert!(ce.minimal);
        assert_eq!(ce.path, vec!["10", "5"]);
        assert_eq!(ce.path_arguments.len(), 2);

        // Negated property holds on counterexample, so captured output is
        // suppressed and unnamed path_arguments collapse to empty.
        let (neg_outcome, neg_captured) = finish_shrunk(
            &make_entry(true),
            Instant::now(),
            make_resume(false),
            false,
            Vec::new(),
        );
        assert!(neg_outcome.holds);
        assert_eq!(neg_captured, None);
        let neg_ce = neg_outcome.counter_example.expect("negated ce");
        assert!(!neg_ce.minimal);
        assert_eq!(neg_ce.path_arguments, Vec::<Vec<Argument>>::new());
    }

    #[test]
    fn classify_shrink_abnormal_distinguishes_matching_skip_and_outside_law() {
        let abort = Failure::Crash {
            signal: Some(6),
            code: None,
        };
        let timeout = Failure::Timeout {
            limit: Duration::from_secs(1),
        };
        assert!(matches!(
            classify_shrink_abnormal(
                Some(3),
                &abort,
                abort.clone(),
                Some("log".into())
            ),
            ShrinkStep::AcceptedCrash {
                index: 3,
                captured: Some(_),
                ..
            }
        ));
        assert!(matches!(
            classify_shrink_abnormal(Some(3), &abort, timeout.clone(), None),
            ShrinkStep::Skip { index: 3 }
        ));
        assert!(matches!(
            classify_shrink_abnormal(None, &abort, timeout, Some("log".into())),
            ShrinkStep::WorkerFailed(why, Some(_))
                if why.contains("outside the law")
        ));
    }

    #[test]
    fn accept_authenticated_handles_cancel_early_exit_and_stray_peers() {
        use std::io::Read as _;
        use std::process::{Command as ProcessCommand, Stdio};
        use std::sync::atomic::AtomicBool;

        if std::env::var_os("MINIGUN_TEST_WAIT_STDIN").is_some() {
            let mut buf = [0u8; 1];
            let _ = std::io::stdin().read(&mut buf);
            return;
        }

        let listener = Listener::bind().expect("listener");
        let exe = std::env::current_exe().expect("test binary");
        let spawn_quick_exit = || {
            ProcessCommand::new(&exe)
                .args(["--exact", "__minigun_no_such_unit_test__", "--quiet"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("spawn quick exit")
        };

        // 1. Pre-cancelled returns Cancelled immediately.
        let mut child = spawn_quick_exit();
        let cancelled = AtomicBool::new(true);
        assert!(matches!(
            accept_authenticated(&listener, &mut child, "tok", &cancelled),
            Err(AcceptError::Cancelled)
        ));
        let _ = child.wait();

        // 2. Child exiting before connecting returns Exited.
        let mut child = spawn_quick_exit();
        let cancelled = AtomicBool::new(false);
        assert!(matches!(
            accept_authenticated(&listener, &mut child, "tok", &cancelled),
            Err(AcceptError::Exited(_))
        ));

        // 3. Stray wrong-token peer is ignored; valid token succeeds.
        let addr = listener.addr().to_string();
        let expected = "expected-auth-token";
        let peer = std::thread::spawn(move || {
            let mut bad = Stream::connect(&addr).expect("connect bad");
            let _ = bad.send_all(b"wrong-token\n");
            drop(bad);
            let mut good = Stream::connect(&addr).expect("connect good");
            good.send_all(format!("{expected}\n").as_bytes())
                .expect("send good");
            good
        });
        let mut live_child = ProcessCommand::new(&exe)
            .env("MINIGUN_TEST_WAIT_STDIN", "1")
            .args([
                "--exact",
                "process::tests::accept_authenticated_handles_cancel_early_exit_and_stray_peers",
                "--nocapture",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn waiting child");
        let reader = accept_authenticated(
            &listener,
            &mut live_child,
            expected,
            &cancelled,
        );
        assert!(reader.is_ok(), "expected valid auth after stray peer");
        let _good_peer = peer.join().expect("peer thread");
        let _ = live_child.kill();
        let _ = live_child.wait();
    }
}
