//! Worker child-process lifecycle, authenticated IPC handshake, and tail-capped
//! output capture.

use std::fs::{self, File};
use std::io::{self, Read as _, Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command as ProcessCommand, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use crate::search::Failure;

use super::transport::{
    LineReader, Listener, ReadLine, auth_token, encode_path,
};

/// Maximum tail kept from a failing worker's combined `stdout`/`stderr`.
const MAX_CAPTURE_BYTES: usize = 16 * 1024;

/// Maximum time to wait for a newly spawned worker to connect and send its
/// auth token before assuming startup failed.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);

/// Maximum time to wait for the auth token on any single accepted connection
/// so a silent stray local peer cannot block the real worker.
const AUTH_LINE_TIMEOUT: Duration = Duration::from_secs(1);

/// Monotonic sequence number for capture and `.profraw` files within a
/// supervisor's scratch directory.
static CAPTURE_SEQ: AtomicU64 = AtomicU64::new(0);

/// Allocate a unique scratch filename sequence number.
pub(super) fn next_capture_seq() -> u64 {
    CAPTURE_SEQ.fetch_add(1, Ordering::Relaxed)
}

pub(super) enum ProfileEnv {
    Inherit,
    Discard,
    File(PathBuf),
}

pub(super) enum AcceptError {
    Exited(ExitStatus),
    Cancelled,
    Timeout,
    Io(io::Error),
}

pub(super) enum SpawnFailure {
    ExitedBeforeConnect(ExitStatus, Option<String>),
    HandshakeTimeout(Option<String>),
    Cancelled,
    Io(io::Error),
}

/// Running worker process paired with its capture file; kills, reaps, and
/// removes the capture (and optional `.profraw`) file on drop if not
/// explicitly finished.
pub(super) struct WorkerProcess {
    child: Child,
    capture_path: PathBuf,
    profraw_path: Option<PathBuf>,
    reaped: bool,
}

impl WorkerProcess {
    /// Spawn a worker process, write its handshake to `stdin`, and accept its
    /// authenticated IPC connection.
    pub(super) fn spawn_and_connect(
        exe: &Path,
        listener: &Listener,
        fixture_root: &Path,
        cancelled: &AtomicBool,
        profile_env: ProfileEnv,
    ) -> Result<(WorkerProcess, LineReader), SpawnFailure> {
        let seq = next_capture_seq();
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
    pub(super) fn finish_with_profraw(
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
    pub(super) fn finish_and_capture(
        self,
    ) -> (Option<ExitStatus>, Option<String>) {
        let (status, captured, profraw) = self.finish_with_profraw();
        if let Some(path) = profraw {
            let _ = fs::remove_file(path);
        }
        (status, captured)
    }

    /// Kill and reap the child process, then read + delete its capture file.
    pub(super) fn kill_and_capture(mut self) -> Option<String> {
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

/// Fail fast if `child` already exited or `deadline` has passed.
fn check_child_or_deadline(
    child: &mut Child,
    deadline: Instant,
) -> Result<(), AcceptError> {
    if let Some(status) = child.try_wait().map_err(AcceptError::Io)? {
        return Err(AcceptError::Exited(status));
    }
    if Instant::now() >= deadline {
        return Err(AcceptError::Timeout);
    }
    Ok(())
}

/// Wait for the freshly spawned worker to connect on `listener` and present
/// `expected_token` as its first line, polling `child.try_wait()` so a worker
/// that dies before connecting never hangs the supervisor.
pub(super) fn accept_authenticated(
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
                    | Err(_) => check_child_or_deadline(child, deadline)?,
                }
            }
            Ok(None) => {
                check_child_or_deadline(child, deadline)?;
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
                check_child_or_deadline(child, deadline)?;
            }
            Err(error) => return Err(AcceptError::Io(error)),
        }
    }
}

/// Read at most the tail `max_bytes` of `path` on a valid UTF-8 boundary,
/// prepending a truncation banner when truncated, and return `None` when empty.
pub(super) fn read_tail_capped(
    path: &Path,
    max_bytes: usize,
) -> Option<String> {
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
pub(super) fn crash_failure(status: Option<ExitStatus>) -> Failure {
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
