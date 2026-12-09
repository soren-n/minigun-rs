//! Process-isolated evaluation of a run's properties.
//!
//! Each property runs in a freshly spawned worker copy of the test binary
//! (`["--minigun-worker", addr]`, authenticated via a 128-bit token passed on
//! `stdin`). Worker `stdout`/`stderr` are redirected to a temporary capture
//! file, suppressed on pass and tail-capped at 16 KiB on failure. Process-ending
//! crashes and per-attempt timeouts are caught, classified, and shrunk in
//! `O(1)` per respawn by restoring the failing draw's 256-bit [`Rng`](crate::Rng)
//! state.

mod protocol;
mod transport;
mod worker;

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Read as _, Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command as ProcessCommand, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use crate::fixture;
use crate::footprint::{self, LlvmTools};
use crate::parallel::{Entry, Sink};
use crate::report::describe_failure_kind;
use crate::search::{Argument, CounterExample, Failure, Search};
use crate::specify::{self, Allowance, Outcome, Recorded};

use protocol::{Command, WorkerEvent, decode_event, encode_command};
use transport::{LineReader, Listener, ReadLine, auth_token, encode_path};

pub(crate) use worker::{run_worker, worker_addr_from_args};

/// Maximum tail kept from a failing worker's combined `stdout`/`stderr`.
const MAX_CAPTURE_BYTES: usize = 16 * 1024;

/// Maximum time to wait for a newly spawned worker to connect and send its
/// auth token before assuming startup failed.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);

/// Maximum time to wait for the auth token on any single accepted connection
/// so a silent stray local peer cannot block the real worker.
const AUTH_LINE_TIMEOUT: Duration = Duration::from_secs(1);

/// Monotonic sequence number for capture files within a supervisor's scratch
/// directory.
static CAPTURE_SEQ: AtomicU64 = AtomicU64::new(0);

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

/// Coverage footprint data collected during [`evaluate`].
#[derive(Default)]
pub(crate) struct ProcessSummary {
    pub(crate) recorded_files: BTreeMap<String, Vec<String>>,
    pub(crate) any_profraw: bool,
    pub(crate) any_no_profraw: bool,
    pub(crate) footprint_errors: Vec<String>,
}

enum ProfileEnv {
    Inherit,
    Discard,
    File(PathBuf),
}

enum FootprintCapture {
    None,
    NoProfraw,
    Recorded(Vec<String>),
    Error(String),
}

/// What a supervisor thread sends back to the main thread.
enum Event {
    Found(usize, CounterExample),
    Done(
        usize,
        usize,
        Box<Outcome>,
        Option<String>,
        Vec<PathBuf>,
        FootprintCapture,
    ),
}

/// Running worker process paired with its capture file; kills, reaps, and
/// removes the capture (and optional `.profraw`) file on drop if not
/// explicitly finished.
struct WorkerProcess {
    child: Child,
    capture_path: PathBuf,
    profraw_path: Option<PathBuf>,
    reaped: bool,
}

impl WorkerProcess {
    /// Spawn a worker process, write its handshake to `stdin`, and accept its
    /// authenticated IPC connection.
    fn spawn_and_connect(
        exe: &Path,
        listener: &Listener,
        fixture_root: &Path,
        cancelled: &AtomicBool,
        profile_env: ProfileEnv,
    ) -> Result<(WorkerProcess, LineReader), SpawnFailure> {
        let seq = CAPTURE_SEQ.fetch_add(1, Ordering::Relaxed);
        let capture_path =
            listener.scratch_dir().join(format!("out-{seq}.log"));
        let stdout_file =
            File::create(&capture_path).map_err(SpawnFailure::Io)?;
        let stderr_file = stdout_file.try_clone().map_err(|error| {
            let _ = fs::remove_file(&capture_path);
            SpawnFailure::Io(error)
        })?;
        let mut cmd = ProcessCommand::new(exe);
        cmd.args(["--minigun-worker", listener.addr()])
            .stdin(Stdio::piped())
            .stdout(Stdio::from(stdout_file))
            .stderr(Stdio::from(stderr_file));
        let profraw_path = match profile_env {
            ProfileEnv::Inherit => None,
            ProfileEnv::Discard => {
                let sink = if cfg!(windows) { "NUL" } else { "/dev/null" };
                cmd.env("LLVM_PROFILE_FILE", sink);
                None
            }
            ProfileEnv::File(path) => {
                // LLVM expands `%` format specifiers in LLVM_PROFILE_FILE.
                let escaped = path.to_string_lossy().replace('%', "%%");
                cmd.env("LLVM_PROFILE_FILE", escaped);
                Some(path)
            }
        };
        let mut child = cmd.spawn().map_err(|error| {
            let _ = fs::remove_file(&capture_path);
            SpawnFailure::Io(error)
        })?;
        let token = auth_token();
        if let Some(mut stdin) = child.stdin.take() {
            let line = format!("{token} {}\n", encode_path(fixture_root));
            let _ = stdin.write_all(line.as_bytes());
        }
        let mut process = WorkerProcess {
            child,
            capture_path,
            profraw_path,
            reaped: false,
        };
        match accept_authenticated(
            listener,
            &mut process.child,
            &token,
            cancelled,
        ) {
            Ok(reader) => Ok((process, reader)),
            Err(AcceptError::Exited(status)) => {
                process.reaped = true;
                let captured = read_and_remove_capture(&process.capture_path);
                Err(SpawnFailure::ExitedBeforeConnect(status, captured))
            }
            Err(AcceptError::Cancelled) => Err(SpawnFailure::Cancelled),
            Err(AcceptError::Timeout) => {
                let captured = process.kill_and_capture();
                Err(SpawnFailure::HandshakeTimeout(captured))
            }
            Err(AcceptError::Io(io_err)) => Err(SpawnFailure::Io(io_err)),
        }
    }

    /// Reap the child process, read + delete its capture file, and return any
    /// configured `.profraw` path (caller is responsible for removing it).
    fn finish_with_profraw(
        mut self,
    ) -> (Option<ExitStatus>, Option<String>, Option<PathBuf>) {
        let status = if self.reaped {
            None
        } else {
            self.reaped = true;
            self.child.wait().ok()
        };
        let captured = read_and_remove_capture(&self.capture_path);
        let profraw = self.profraw_path.take();
        (status, captured, profraw)
    }

    /// Reap the child process and read + delete its capture file.
    fn finish_and_capture(self) -> (Option<ExitStatus>, Option<String>) {
        let (status, captured, profraw) = self.finish_with_profraw();
        if let Some(path) = profraw {
            let _ = fs::remove_file(path);
        }
        (status, captured)
    }

    /// Kill and reap the child process, then read + delete its capture file.
    fn kill_and_capture(mut self) -> Option<String> {
        if !self.reaped {
            self.reaped = true;
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        if let Some(path) = self.profraw_path.take() {
            let _ = fs::remove_file(path);
        }
        read_and_remove_capture(&self.capture_path)
    }
}

impl Drop for WorkerProcess {
    fn drop(&mut self) {
        if !self.reaped {
            self.reaped = true;
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        let _ = fs::remove_file(&self.capture_path);
        if let Some(path) = self.profraw_path.take() {
            let _ = fs::remove_file(path);
        }
    }
}

enum AcceptError {
    Exited(ExitStatus),
    Cancelled,
    Timeout,
    Io(io::Error),
}

enum SpawnFailure {
    ExitedBeforeConnect(ExitStatus, Option<String>),
    HandshakeTimeout(Option<String>),
    Cancelled,
    Io(io::Error),
}

/// Wait for the freshly spawned worker to connect on `listener` and present
/// `expected_token` as its first line, polling `child.try_wait()` so a worker
/// that dies before connecting never hangs the supervisor.
fn accept_authenticated(
    listener: &Listener,
    child: &mut Child,
    expected_token: &str,
    cancelled: &AtomicBool,
) -> Result<LineReader, AcceptError> {
    let deadline = Instant::now() + HANDSHAKE_TIMEOUT;
    let mut sleep_ms = 1u64;
    loop {
        if cancelled.load(Ordering::Relaxed) {
            return Err(AcceptError::Cancelled);
        }
        match listener.try_accept() {
            Ok(Some(stream)) => {
                let mut reader = LineReader::new(stream);
                let auth_dl = deadline.min(Instant::now() + AUTH_LINE_TIMEOUT);
                match reader.read_line_until(Some(auth_dl), Some(cancelled)) {
                    Ok(ReadLine::Line(line)) if line == expected_token => {
                        return Ok(reader);
                    }
                    Ok(ReadLine::Cancelled) => {
                        return Err(AcceptError::Cancelled);
                    }
                    // Wrong token, stray silent peer, or broken connection:
                    // drop it, check child exit and overall deadline, and keep
                    // waiting.
                    Ok(
                        ReadLine::Line(_) | ReadLine::Eof | ReadLine::TimedOut,
                    )
                    | Err(_) => {
                        if let Some(status) =
                            child.try_wait().map_err(AcceptError::Io)?
                        {
                            return Err(AcceptError::Exited(status));
                        }
                        if Instant::now() >= deadline {
                            return Err(AcceptError::Timeout);
                        }
                    }
                }
            }
            Ok(None) => {
                if let Some(status) =
                    child.try_wait().map_err(AcceptError::Io)?
                {
                    return Err(AcceptError::Exited(status));
                }
                if Instant::now() >= deadline {
                    return Err(AcceptError::Timeout);
                }
                thread::sleep(Duration::from_millis(sleep_ms));
                sleep_ms = (sleep_ms * 2).min(10);
            }
            // A stray peer reset between accept() and socket option setup:
            // ignore it instead of failing the worker spawn.
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::ConnectionReset
                        | io::ErrorKind::ConnectionAborted
                        | io::ErrorKind::InvalidInput
                ) =>
            {
                if let Some(status) =
                    child.try_wait().map_err(AcceptError::Io)?
                {
                    return Err(AcceptError::Exited(status));
                }
                if Instant::now() >= deadline {
                    return Err(AcceptError::Timeout);
                }
            }
            Err(error) => return Err(AcceptError::Io(error)),
        }
    }
}

/// Read at most the tail `max_bytes` of `path` on a valid UTF-8 boundary,
/// prepending a truncation banner when truncated, and return `None` when empty.
fn read_tail_capped(path: &Path, max_bytes: usize) -> Option<String> {
    let mut file = File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    if len == 0 {
        return None;
    }
    let max_u64 = u64::try_from(max_bytes).unwrap_or(u64::MAX);
    let truncated = len > max_u64;
    if truncated {
        file.seek(SeekFrom::End(-i64::try_from(max_bytes).ok()?))
            .ok()?;
    }
    let mut bytes = Vec::with_capacity(if truncated {
        max_bytes
    } else {
        usize::try_from(len).unwrap_or(max_bytes)
    });
    file.read_to_end(&mut bytes).ok()?;
    if bytes.is_empty() {
        return None;
    }
    let start = if truncated {
        // Advance past up to 3 leading UTF-8 continuation bytes (10xxxxxx).
        bytes
            .iter()
            .take(4)
            .position(|&b| (b & 0b1100_0000) != 0b1000_0000)
            .unwrap_or(0)
    } else {
        0
    };
    let text = String::from_utf8_lossy(&bytes[start..]);
    if truncated {
        let limit = if max_bytes >= 1024 && max_bytes.is_multiple_of(1024) {
            format!("{} KiB", max_bytes / 1024)
        } else {
            format!("{max_bytes} bytes")
        };
        Some(format!("... (output truncated to last {limit})\n{text}"))
    } else {
        Some(text.into_owned())
    }
}

fn read_and_remove_capture(path: &Path) -> Option<String> {
    let text = read_tail_capped(path, MAX_CAPTURE_BYTES);
    let _ = fs::remove_file(path);
    text
}

/// Convert an unexpected worker [`ExitStatus`] into [`Failure::Crash`].
fn crash_failure(status: Option<ExitStatus>) -> Failure {
    let Some(status) = status else {
        return Failure::Crash {
            signal: None,
            code: None,
        };
    };
    #[cfg(unix)]
    let signal = {
        use std::os::unix::process::ExitStatusExt as _;
        status.signal()
    };
    #[cfg(not(unix))]
    let signal = None;
    Failure::Crash {
        signal,
        code: status.code(),
    }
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

/// State carried into `shrink_loop` when a property fails by crash/timeout or
/// when in-process `trim` of a non-crash failure crashes/times out mid-shrink.
struct ShrinkResume {
    rng_state: [u64; 4],
    attempt: usize,
    attempts: usize,
    discards: usize,
    replayed: usize,
    seed: Option<u64>,
    current_failure: Failure,
    accepted_path: Vec<usize>,
    start_index: usize,
    path_texts: Vec<String>,
    path_arguments: Vec<Vec<Argument>>,
    announced: bool,
    running_shrink: Option<usize>,
    last_captured: Option<String>,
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
    events: &'a mpsc::Sender<Event>,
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
        let seq = CAPTURE_SEQ.fetch_add(1, Ordering::Relaxed);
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
    let command = Command::RunProperty {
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
    };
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

#[allow(clippy::too_many_lines)]
fn drive_initial_run(
    ctx: &SupervisorCtx<'_>,
    task: &Task,
    started: Instant,
    process: WorkerProcess,
    mut reader: LineReader,
    temp_paths: &mut Vec<PathBuf>,
    profraw_out: &mut Option<PathBuf>,
) -> (Outcome, Option<String>) {
    let mut phase = RunState::BuildingSpec;
    let mut stale: Vec<Recorded> = Vec::new();
    let mut valid_replays: Vec<(u64, usize)> = Vec::new();
    let mut replayed_total = 0usize;
    let mut step_started = Instant::now();

    loop {
        let attempt_dl = ctx
            .attempt_timeout
            .and_then(|lim| step_started.checked_add(lim));
        let active_shrink_dl = match &phase {
            RunState::ShrinkingNonCrash(resume)
                if resume.running_shrink.is_some() =>
            {
                task.allowance.shrink_deadline
            }
            _ => None,
        };
        let read_dl = min_deadline(attempt_dl, active_shrink_dl);
        match reader.read_line_until(read_dl, Some(ctx.cancelled)) {
            Ok(ReadLine::Line(line)) => match decode_event(&line) {
                Ok(WorkerEvent::TempFixture(path)) => {
                    // Never resets attempt_timeout.
                    temp_paths.push(path);
                }
                Ok(WorkerEvent::ReplaysChecked { stale: s, valid: v }) => {
                    stale = s;
                    valid_replays = v;
                    step_started = Instant::now();
                }
                Ok(WorkerEvent::TryingReplay {
                    index,
                    replayed,
                    rng_state,
                }) => {
                    replayed_total = replayed;
                    phase = RunState::TryingReplay {
                        index,
                        replayed,
                        rng_state,
                    };
                    step_started = Instant::now();
                }
                Ok(WorkerEvent::RunningReplay { index }) => {
                    if let RunState::TryingReplay {
                        replayed,
                        rng_state,
                        ..
                    } = phase
                    {
                        phase = RunState::RunningReplay {
                            index,
                            replayed,
                            rng_state,
                        };
                        step_started = Instant::now();
                    }
                }
                Ok(WorkerEvent::ReplaysFinished { replayed }) => {
                    replayed_total = replayed;
                    phase = RunState::BetweenReplays { replayed };
                    step_started = Instant::now();
                }
                Ok(WorkerEvent::TryingDraw {
                    attempt,
                    discards,
                    rng_state,
                }) => {
                    phase = RunState::TryingDraw {
                        attempt,
                        discards,
                        rng_state,
                    };
                    step_started = Instant::now();
                }
                Ok(WorkerEvent::RunningAttempt { attempt }) => {
                    if let RunState::TryingDraw {
                        discards,
                        rng_state,
                        ..
                    } = phase
                    {
                        phase = RunState::RunningAttempt {
                            attempt,
                            discards,
                            rng_state,
                        };
                        step_started = Instant::now();
                    }
                }
                Ok(WorkerEvent::Found(example)) => {
                    if !task.entry.negated {
                        let _ = ctx
                            .events
                            .send(Event::Found(task.index, example.clone()));
                    }
                    let (rng_state, attempts, discards, replayed) = match phase
                    {
                        RunState::RunningReplay {
                            replayed,
                            rng_state,
                            ..
                        } => (rng_state, 0, 0, replayed + 1),
                        RunState::RunningAttempt {
                            attempt,
                            discards,
                            rng_state,
                        } => (rng_state, attempt + 1, discards, replayed_total),
                        _ => ([0; 4], example.attempt + 1, 0, replayed_total),
                    };
                    phase =
                        RunState::ShrinkingNonCrash(Box::new(ShrinkResume {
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
                    step_started = Instant::now();
                }
                Ok(WorkerEvent::PreparingShrink) => {
                    if let RunState::ShrinkingNonCrash(resume) = &mut phase {
                        resume.running_shrink = None;
                        step_started = Instant::now();
                    }
                }
                Ok(WorkerEvent::RunningShrink { index }) => {
                    if let RunState::ShrinkingNonCrash(resume) = &mut phase {
                        resume.running_shrink = Some(index);
                        step_started = Instant::now();
                    }
                }
                Ok(WorkerEvent::AcceptedShrink {
                    index,
                    args,
                    arguments,
                    failure,
                }) => {
                    if let RunState::ShrinkingNonCrash(resume) = &mut phase {
                        resume.accepted_path.push(index);
                        resume.path_texts.push(args);
                        resume.path_arguments.push(arguments);
                        resume.current_failure = failure;
                        resume.running_shrink = None;
                        step_started = Instant::now();
                    }
                }
                Ok(WorkerEvent::Done(outcome)) => {
                    let (_, captured, profraw) = process.finish_with_profraw();
                    *profraw_out = profraw;
                    let captured = if outcome.holds { None } else { captured };
                    return (outcome, captured);
                }
                Ok(WorkerEvent::Error(why)) => {
                    let (_, captured) = process.finish_and_capture();
                    let (attempts, discards) = match &phase {
                        RunState::TryingDraw {
                            attempt, discards, ..
                        } => (*attempt, *discards),
                        RunState::RunningAttempt {
                            attempt, discards, ..
                        } => (attempt + 1, *discards),
                        RunState::ShrinkingNonCrash(r) => {
                            (r.attempts, r.discards)
                        }
                        _ => (0, 0),
                    };
                    return (
                        failed_outcome(
                            &task.entry,
                            &why,
                            started.elapsed(),
                            replayed_total,
                            attempts,
                            discards,
                            stale,
                        ),
                        captured,
                    );
                }
                Ok(
                    WorkerEvent::Node { .. }
                    | WorkerEvent::ShrinkDone { .. }
                    | WorkerEvent::ShrinkInvalid,
                )
                | Err(_) => {
                    let captured = process.kill_and_capture();
                    return (
                        failed_outcome(
                            &task.entry,
                            "worker sent an unexpected protocol frame",
                            started.elapsed(),
                            replayed_total,
                            0,
                            0,
                            stale,
                        ),
                        captured,
                    );
                }
            },
            Ok(ReadLine::Cancelled) => {
                let _ = process.kill_and_capture();
                return (
                    failed_outcome(
                        &task.entry,
                        "cancelled",
                        started.elapsed(),
                        replayed_total,
                        0,
                        0,
                        stale,
                    ),
                    None,
                );
            }
            Ok(ReadLine::TimedOut) => {
                let timed_out_by_attempt =
                    attempt_timed_out_first(attempt_dl, active_shrink_dl);
                let captured = process.kill_and_capture();
                match (timed_out_by_attempt, phase) {
                    (false, RunState::ShrinkingNonCrash(mut resume)) => {
                        resume.last_captured = captured;
                        return finish_shrunk(
                            &task.entry,
                            started,
                            *resume,
                            false,
                            stale,
                        );
                    }
                    (_, phase) => {
                        let limit = ctx.attempt_timeout.unwrap_or_default();
                        return handle_initial_abnormal(
                            ctx,
                            task,
                            started,
                            phase,
                            Failure::Timeout { limit },
                            captured,
                            stale,
                            &valid_replays,
                            replayed_total,
                            temp_paths,
                        );
                    }
                }
            }
            Ok(ReadLine::Eof) => {
                let (status, captured) = process.finish_and_capture();
                return handle_initial_abnormal(
                    ctx,
                    task,
                    started,
                    phase,
                    crash_failure(status),
                    captured,
                    stale,
                    &valid_replays,
                    replayed_total,
                    temp_paths,
                );
            }
            Err(error) => {
                let captured = process.kill_and_capture();
                return (
                    failed_outcome(
                        &task.entry,
                        &format!("IPC read error: {error}"),
                        started.elapsed(),
                        replayed_total,
                        0,
                        0,
                        stale,
                    ),
                    captured,
                );
            }
        }
    }
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn handle_initial_abnormal(
    ctx: &SupervisorCtx<'_>,
    task: &Task,
    started: Instant,
    phase: RunState,
    failure: Failure,
    captured: Option<String>,
    stale: Vec<Recorded>,
    valid_replays: &[(u64, usize)],
    replayed_total: usize,
    temp_paths: &mut Vec<PathBuf>,
) -> (Outcome, Option<String>) {
    match phase {
        RunState::BuildingSpec => {
            let why = format!(
                "worker {} while building its module's spec()",
                describe_failure_kind(&failure)
            );
            (
                failed_outcome(
                    &task.entry,
                    &why,
                    started.elapsed(),
                    0,
                    0,
                    0,
                    stale,
                ),
                captured,
            )
        }
        RunState::TryingReplay {
            index, replayed, ..
        } => {
            let why = format!(
                "worker {} while preparing recorded replay {}",
                describe_failure_kind(&failure),
                index + 1
            );
            (
                failed_outcome(
                    &task.entry,
                    &why,
                    started.elapsed(),
                    replayed,
                    0,
                    0,
                    stale,
                ),
                captured,
            )
        }
        RunState::BetweenReplays { replayed } => {
            let why = format!(
                "worker {} between replays and attempts",
                describe_failure_kind(&failure)
            );
            (
                failed_outcome(
                    &task.entry,
                    &why,
                    started.elapsed(),
                    replayed,
                    0,
                    0,
                    stale,
                ),
                captured,
            )
        }
        RunState::TryingDraw {
            attempt, discards, ..
        } => {
            let why = format!(
                "worker {} while drawing arguments (attempt {})",
                describe_failure_kind(&failure),
                attempt + 1
            );
            (
                failed_outcome(
                    &task.entry,
                    &why,
                    started.elapsed(),
                    replayed_total,
                    attempt,
                    discards,
                    stale,
                ),
                captured,
            )
        }
        RunState::RunningReplay {
            index,
            replayed,
            rng_state,
        } => {
            let Some(&(replay_seed, replay_attempt)) = valid_replays.get(index)
            else {
                return (
                    failed_outcome(
                        &task.entry,
                        "worker reported an unknown replay index",
                        started.elapsed(),
                        replayed,
                        0,
                        0,
                        stale,
                    ),
                    captured,
                );
            };
            let resume = ShrinkResume {
                rng_state,
                attempt: replay_attempt,
                attempts: 0,
                discards: 0,
                replayed: replayed + 1,
                seed: Some(replay_seed),
                current_failure: failure,
                accepted_path: Vec::new(),
                start_index: 0,
                path_texts: Vec::new(),
                path_arguments: Vec::new(),
                announced: false,
                running_shrink: None,
                last_captured: captured,
            };
            shrink_loop(ctx, task, started, resume, stale, temp_paths)
        }
        RunState::RunningAttempt {
            attempt,
            discards,
            rng_state,
        } => {
            let resume = ShrinkResume {
                rng_state,
                attempt,
                attempts: attempt + 1,
                discards,
                replayed: replayed_total,
                seed: None,
                current_failure: failure,
                accepted_path: Vec::new(),
                start_index: 0,
                path_texts: Vec::new(),
                path_arguments: Vec::new(),
                announced: false,
                running_shrink: None,
                last_captured: captured,
            };
            shrink_loop(ctx, task, started, resume, stale, temp_paths)
        }
        RunState::ShrinkingNonCrash(mut resume) => {
            if let Some(idx) = resume.running_shrink {
                // Skip the crashing/hanging shrink child and keep shrinking
                // the original non-crash failure.
                resume.start_index = idx + 1;
                resume.running_shrink = None;
                if resume.last_captured.is_none() {
                    resume.last_captured = captured;
                }
                shrink_loop(ctx, task, started, *resume, stale, temp_paths)
            } else {
                // Generator's shrinker crashed in PreparingShrink; keep the
                // last accepted non-crash counterexample as non-minimal.
                if resume.last_captured.is_none() {
                    resume.last_captured = captured;
                }
                finish_shrunk(&task.entry, started, *resume, false, stale)
            }
        }
    }
}

/// Outcome of one spawned `Command::Shrink` worker.
enum ShrinkStep {
    /// Worker finished shrinking (local minimum or deadline reached).
    Finished { minimal: bool },
    /// Candidate `idx` crashed/timed out with a matching failure kind.
    AcceptedCrash {
        index: usize,
        failure: Failure,
        captured: Option<String>,
    },
    /// Candidate `idx` crashed/timed out with a different failure kind.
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
#[allow(clippy::too_many_lines)]
fn shrink_loop(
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
            ShrinkStep::Finished { minimal } => {
                return finish_shrunk(
                    &task.entry,
                    started,
                    resume,
                    minimal,
                    stale,
                );
            }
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
            ShrinkStep::BudgetExpired => {
                return finish_shrunk(
                    &task.entry,
                    started,
                    resume,
                    false,
                    stale,
                );
            }
            ShrinkStep::InvalidPath => {
                let why = format!(
                    "the failing attempt {} could not be reproduced for \
                     shrinking; its generators are not deterministic",
                    resume.attempt + 1
                );
                return (
                    failed_outcome(
                        &task.entry,
                        &why,
                        started.elapsed(),
                        resume.replayed,
                        resume.attempts,
                        resume.discards,
                        stale,
                    ),
                    resume.last_captured,
                );
            }
            ShrinkStep::WorkerFailed(why, captured) => {
                if resume.path_texts.is_empty() {
                    return (
                        failed_outcome(
                            &task.entry,
                            &why,
                            started.elapsed(),
                            resume.replayed,
                            resume.attempts,
                            resume.discards,
                            stale,
                        ),
                        captured.or(resume.last_captured),
                    );
                }
                return finish_shrunk(
                    &task.entry,
                    started,
                    resume,
                    false,
                    stale,
                );
            }
            ShrinkStep::Cancelled => {
                return (
                    failed_outcome(
                        &task.entry,
                        "cancelled",
                        started.elapsed(),
                        resume.replayed,
                        resume.attempts,
                        resume.discards,
                        stale,
                    ),
                    None,
                );
            }
        }
    }
}

#[allow(clippy::too_many_lines)]
fn run_shrink_worker(
    ctx: &SupervisorCtx<'_>,
    task: &Task,
    resume: &mut ShrinkResume,
    remaining_shrink: Option<Duration>,
    temp_paths: &mut Vec<PathBuf>,
) -> ShrinkStep {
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
            return ShrinkStep::WorkerFailed(
                format!(
                    "shrink worker {} before starting",
                    describe_failure_kind(&crash_failure(Some(status)))
                ),
                captured,
            );
        }
        Err(SpawnFailure::HandshakeTimeout(captured)) => {
            return ShrinkStep::WorkerFailed(
                "shrink worker timed out during startup handshake".into(),
                captured,
            );
        }
        Err(SpawnFailure::Cancelled) => return ShrinkStep::Cancelled,
        Err(SpawnFailure::Io(error)) => {
            return ShrinkStep::WorkerFailed(
                format!("failed to spawn shrink worker: {error}"),
                None,
            );
        }
    };

    let command = Command::Shrink {
        module: task.module_name.to_string(),
        desc: task.entry.desc.clone(),
        rng_state: resume.rng_state,
        accepted_path: resume.accepted_path.clone(),
        start_index: resume.start_index,
        shrink_deadline: remaining_shrink,
        expected_failure: resume.current_failure.clone(),
    };
    if reader
        .stream_mut()
        .send_all(encode_command(&command).as_bytes())
        .is_err()
    {
        drop(reader);
        let (status, captured) = process.finish_and_capture();
        return ShrinkStep::WorkerFailed(
            format!(
                "shrink worker {} before receiving command",
                describe_failure_kind(&crash_failure(status))
            ),
            captured,
        );
    }

    let mut running_shrink: Option<usize> = None;
    let mut step_started = Instant::now();
    let mut saw_node = false;
    let mut accepted_in_worker = false;

    loop {
        let attempt_dl = ctx
            .attempt_timeout
            .and_then(|lim| step_started.checked_add(lim));
        // Only apply shrink_deadline once Node has been rendered and a
        // candidate is actively running, so a zero-budget final render worker
        // still gets to emit Node + ShrinkDone cleanly.
        let active_shrink_dl = if saw_node && running_shrink.is_some() {
            task.allowance.shrink_deadline
        } else {
            None
        };
        let read_dl = min_deadline(attempt_dl, active_shrink_dl);
        match reader.read_line_until(read_dl, Some(ctx.cancelled)) {
            Ok(ReadLine::Line(line)) => match decode_event(&line) {
                Ok(WorkerEvent::TempFixture(path)) => {
                    temp_paths.push(path);
                }
                Ok(WorkerEvent::Node { args, arguments }) => {
                    saw_node = true;
                    step_started = Instant::now();
                    if resume.path_texts.len() == resume.accepted_path.len() {
                        resume.path_texts.push(args.clone());
                        resume.path_arguments.push(arguments.clone());
                    }
                    if !resume.announced {
                        resume.announced = true;
                        if !task.entry.negated {
                            let _ = ctx.events.send(Event::Found(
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
                Ok(WorkerEvent::PreparingShrink) => {
                    running_shrink = None;
                    step_started = Instant::now();
                }
                Ok(WorkerEvent::RunningShrink { index }) => {
                    running_shrink = Some(index);
                    step_started = Instant::now();
                }
                Ok(WorkerEvent::AcceptedShrink {
                    index,
                    args,
                    arguments,
                    failure,
                }) => {
                    resume.accepted_path.push(index);
                    resume.path_texts.push(args);
                    resume.path_arguments.push(arguments);
                    resume.current_failure = failure;
                    running_shrink = None;
                    accepted_in_worker = true;
                    step_started = Instant::now();
                }
                Ok(WorkerEvent::ShrinkDone { minimal }) => {
                    let (_, captured) = process.finish_and_capture();
                    if accepted_in_worker && captured.is_some() {
                        resume.last_captured = captured;
                    }
                    return ShrinkStep::Finished { minimal };
                }
                Ok(WorkerEvent::ShrinkInvalid) => {
                    let _ = process.finish_and_capture();
                    return ShrinkStep::InvalidPath;
                }
                Ok(WorkerEvent::Error(why)) => {
                    let (_, captured) = process.finish_and_capture();
                    return ShrinkStep::WorkerFailed(why, captured);
                }
                Ok(_) | Err(_) => {
                    let captured = process.kill_and_capture();
                    return ShrinkStep::WorkerFailed(
                        "shrink worker sent an unexpected protocol frame"
                            .into(),
                        captured,
                    );
                }
            },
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
                let failure = Failure::Timeout { limit };
                return match running_shrink {
                    Some(index)
                        if resume.current_failure.same_kind(&failure) =>
                    {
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
                };
            }
            Ok(ReadLine::Eof) => {
                let (status, captured) = process.finish_and_capture();
                let failure = crash_failure(status);
                return match running_shrink {
                    Some(index)
                        if resume.current_failure.same_kind(&failure) =>
                    {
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
                };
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

/// Assemble the final [`Outcome`] after shrinking completes or stops early.
fn finish_shrunk(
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
    events: &mpsc::Sender<Event>,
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
                    .send(Event::Done(
                        task.index,
                        config.worker,
                        Box::new(outcome),
                        None,
                        Vec::new(),
                        FootprintCapture::None,
                    ))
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
        if let Err(mpsc::SendError(Event::Done(_, _, _, _, paths, _))) = events
            .send(Event::Done(
                task.index,
                config.worker,
                Box::new(outcome),
                captured,
                temp_paths,
                fp,
            ))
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

/// Signals cancellation, drops task senders, joins all supervisor threads
/// (which kill/reap any active children and remove socket/capture dirs),
/// and adopts any unread temporary fixture paths from the event channel.
struct Pool {
    cancelled: Arc<AtomicBool>,
    workers: Vec<(mpsc::Sender<Task>, thread::JoinHandle<()>)>,
    events: mpsc::Receiver<Event>,
}

impl Drop for Pool {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
        let handles: Vec<_> = self
            .workers
            .drain(..)
            .map(|(_tasks, thread)| thread)
            .collect();
        for thread in handles {
            let _ = thread.join();
        }
        for event in self.events.try_iter() {
            if let Event::Done(_, _, _, _, paths, _) = event {
                fixture::adopt(paths);
            }
        }
    }
}

/// Evaluate `entries` using `jobs` supervisor threads, each running one
/// freshly spawned worker process at a time.
///
/// Mirrors [`crate::parallel::evaluate`]: preserves sequential reporting order,
/// adopts every worker-created temporary fixture directory into the caller's
/// [`fixture::scope`] (even on crash, timeout, or unwind), and delivers
/// tail-capped captured output on failure through [`Sink::captured_output`].
///
/// # Panics
///
/// When `jobs` is zero, `current_exe` cannot be determined, or a supervisor
/// thread cannot be spawned.
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
pub(crate) fn evaluate(
    seed: u64,
    module_names: &[&'static str],
    entries: &[Entry],
    jobs: usize,
    attempt_timeout: Option<Duration>,
    footprints: Option<FootprintRecorder>,
    allowance: &mut dyn FnMut(&str) -> Allowance,
    finished: &mut dyn FnMut(&str),
    sink: &mut dyn Sink,
) -> ProcessSummary {
    assert!(jobs >= 1, "process evaluation needs a job, got jobs = 0");
    let count = entries.len();
    let mut summary = ProcessSummary::default();
    if count == 0 {
        return summary;
    }
    let exe = std::env::current_exe().unwrap_or_else(|error| {
        panic!("cannot determine current test binary for process mode: {error}")
    });
    let root = fixture::root();
    let cancelled = Arc::new(AtomicBool::new(false));
    let footprints = footprints.map(Arc::new);
    let (sender, events) = mpsc::channel();
    let mut pool = Pool {
        cancelled: Arc::clone(&cancelled),
        workers: Vec::new(),
        events,
    };
    let mut idle = Vec::new();
    for worker in 0..jobs.min(count) {
        let (tasks, receiver) = mpsc::channel();
        let sender = sender.clone();
        let config = SuperviseConfig {
            seed,
            worker,
            exe: exe.clone(),
            fixture_root: root.clone(),
            attempt_timeout,
            footprints: footprints.clone(),
            cancelled: Arc::clone(&cancelled),
        };
        let thread = thread::Builder::new()
            .name(format!("minigun supervisor {}", worker + 1))
            .spawn(move || supervise(&config, &receiver, &sender))
            .unwrap_or_else(|error| {
                panic!("cannot spawn a minigun supervisor: {error}")
            });
        pool.workers.push((tasks, thread));
        idle.push(worker);
    }
    idle.reverse();
    drop(sender);

    let mut outcomes: Vec<Option<(Outcome, Option<String>)>> =
        vec![None; count];
    let mut found: Vec<Option<CounterExample>> = vec![None; count];
    let (mut next, mut head) = (0, 0);
    let mut head_started = false;
    while head < count {
        if !head_started {
            sink.start(head);
            head_started = true;
        }
        while next < count {
            let Some(worker) = idle.pop() else {
                break;
            };
            let entry = entries[next].clone();
            let task = Task {
                index: next,
                module_name: module_names[entry.module],
                allowance: allowance(&entry.desc),
                entry,
            };
            pool.workers[worker]
                .0
                .send(task)
                .expect("a supervisor takes tasks until they end");
            next += 1;
        }
        while head < count {
            if !head_started {
                sink.start(head);
                head_started = true;
            }
            if let Some(example) = found[head].take() {
                sink.found(head, &example);
            }
            let Some((outcome, captured)) = outcomes[head].take() else {
                break;
            };
            if let Some(output) = captured {
                sink.captured_output(head, output);
            }
            sink.outcome(head, outcome);
            head += 1;
            head_started = false;
        }
        if head == count {
            break;
        }
        match pool.events.recv().expect("a supervisor sends each outcome") {
            Event::Found(index, example) => found[index] = Some(example),
            Event::Done(index, worker, outcome, captured, paths, fp) => {
                fixture::adopt(paths);
                finished(&entries[index].desc);
                match fp {
                    FootprintCapture::None => {}
                    FootprintCapture::NoProfraw => {
                        summary.any_no_profraw = true;
                    }
                    FootprintCapture::Recorded(files) => {
                        summary.any_profraw = true;
                        summary
                            .recorded_files
                            .insert(entries[index].desc.clone(), files);
                    }
                    FootprintCapture::Error(err) => {
                        summary.any_profraw = true;
                        summary.footprint_errors.push(format!(
                            "Footprint for \"{}\": {err}",
                            entries[index].desc
                        ));
                    }
                }
                outcomes[index] = Some((*outcome, captured));
                idle.push(worker);
            }
        }
    }
    drop(pool);
    summary
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    use super::{
        AcceptError, ShrinkResume, accept_authenticated,
        attempt_timed_out_first, failed_outcome, finish_shrunk,
        read_tail_capped,
        transport::{Listener, Stream, short_hex},
    };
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
