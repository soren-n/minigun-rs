//! Process-mode worker dispatcher.
//!
//! Invoked when the test binary starts with exact arguments
//! `["--minigun-worker", addr]` and a non-terminal `stdin`. Reads the auth
//! token and fixture root from `stdin`, authenticates on the IPC socket,
//! reads a single command, executes it while streaming hot-path progress
//! ticks, and exits with status 0.

use std::io::{self, IsTerminal as _, Write as _};
use std::panic::{self, AssertUnwindSafe};
use std::path::Path;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::fixture;
use crate::run::Module;
use crate::search::{SearchEvent, ShrinkOutcome};
use crate::specify::{self, Allowance, Prop, Spec};

use super::protocol::{
    self, Command, write_accepted_shrink, write_done, write_error, write_found,
    write_node, write_preparing_shrink, write_replays_checked,
    write_replays_finished, write_running_attempt, write_running_replay,
    write_running_shrink, write_shrink_done, write_shrink_invalid,
    write_temp_fixture, write_trying_draw, write_trying_replay,
};
use super::transport::{LineReader, ReadLine, Stream, decode_path};

/// Check whether this process was spawned as an internal process-mode worker.
///
/// Requires exact argc (`["--minigun-worker", addr]`) so normal CLI flags
/// never collide with worker dispatch.
pub(crate) fn worker_addr_from_args() -> Option<String> {
    let mut args = std::env::args();
    let _exe = args.next()?;
    let flag = args.next()?;
    let addr = args.next()?;
    if flag == "--minigun-worker" && args.next().is_none() {
        Some(addr)
    } else {
        None
    }
}

/// Entry point of a spawned process-mode worker.
pub(crate) fn run_worker(modules: &[Module], addr: &str) -> ExitCode {
    if io::stdin().is_terminal() {
        eprintln!("error: --minigun-worker is an internal flag");
        return ExitCode::from(2);
    }
    let mut handshake = String::new();
    if io::stdin().read_line(&mut handshake).is_err() {
        return ExitCode::from(2);
    }
    let trimmed = handshake.trim_end_matches(['\r', '\n']);
    let Some((token, root_hex)) = trimmed.split_once(' ') else {
        return ExitCode::from(2);
    };
    let Ok(fixture_root) = decode_path(root_hex) else {
        return ExitCode::from(2);
    };
    let Ok(mut stream) = Stream::connect(addr) else {
        return ExitCode::from(2);
    };
    if stream.send_all(format!("{token}\n").as_bytes()).is_err() {
        return ExitCode::from(2);
    }
    let mut reader = LineReader::new(stream);
    let command = match reader.read_line_until(None, None) {
        Ok(ReadLine::Line(line)) => match protocol::decode_command(&line) {
            Ok(command) => command,
            Err(_) => return ExitCode::from(2),
        },
        _ => return ExitCode::from(2),
    };
    let writer = Arc::new(Mutex::new(reader.into_stream()));
    let hook_writer = Arc::clone(&writer);
    fixture::with_root(&fixture_root, || {
        fixture::with_temporary_hook(
            move |path: &Path| {
                let abs = if path.is_relative() {
                    std::env::current_dir().map_or_else(
                        |_| path.to_path_buf(),
                        |cwd| cwd.join(path),
                    )
                } else {
                    path.to_path_buf()
                };
                let mut stream = hook_writer
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let _ = write_temp_fixture(&mut *stream, &abs);
            },
            || execute_command(modules, command, &writer),
        );
    });
    let _ = io::stdout().flush();
    let _ = io::stderr().flush();
    ExitCode::SUCCESS
}

fn send_event(writer: &Mutex<Stream>, event: &SearchEvent<'_>) {
    let mut stream = writer
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _ = match *event {
        SearchEvent::TryingReplay {
            index,
            replayed,
            rng_state,
        } => write_trying_replay(&mut *stream, index, replayed, rng_state),
        SearchEvent::RunningReplay { index } => {
            write_running_replay(&mut *stream, index)
        }
        SearchEvent::ReplaysFinished { replayed } => {
            write_replays_finished(&mut *stream, replayed)
        }
        SearchEvent::TryingDraw {
            attempt,
            discards,
            rng_state,
        } => write_trying_draw(&mut *stream, attempt, discards, rng_state),
        SearchEvent::RunningAttempt { attempt } => {
            write_running_attempt(&mut *stream, attempt)
        }
        SearchEvent::PreparingShrink => write_preparing_shrink(&mut *stream),
        SearchEvent::RunningShrink { index } => {
            write_running_shrink(&mut *stream, index)
        }
        SearchEvent::AcceptedShrink {
            index,
            args,
            arguments,
            failure,
        } => {
            write_accepted_shrink(&mut *stream, index, args, arguments, failure)
        }
    };
}

fn find_prop<'a>(
    modules: &[Module],
    module_name: &str,
    desc: &str,
    storage: &'a mut Option<Spec>,
) -> Result<&'a Prop, String> {
    let Some(&(_, build)) =
        modules.iter().find(|&&(name, _)| name == module_name)
    else {
        return Err(format!("module '{module_name}' is not declared"));
    };
    let spec = panic::catch_unwind(AssertUnwindSafe(build)).map_err(|p| {
        format!(
            "its module's spec() panicked: {}",
            crate::search::payload_message(&*p)
        )
    })?;
    let spec = storage.insert(spec);
    specify::collect(spec)
        .into_iter()
        .find(|prop| prop.desc() == desc)
        .ok_or_else(|| "its module's spec() does not have it".to_string())
}

fn execute_command(
    modules: &[Module],
    command: Command,
    writer: &Mutex<Stream>,
) {
    match command {
        Command::RunProperty {
            module,
            desc,
            seed,
            negated,
            max_attempts,
            deadline,
            shrink_deadline,
            recorded,
        } => execute_run(
            modules,
            (&module, &desc),
            (seed, negated, max_attempts),
            (deadline, shrink_deadline),
            &recorded,
            writer,
        ),
        Command::Shrink {
            module,
            desc,
            rng_state,
            accepted_path,
            start_index,
            shrink_deadline,
            expected_failure,
        } => execute_shrink(
            modules,
            (&module, &desc),
            rng_state,
            (&accepted_path, start_index),
            shrink_deadline,
            &expected_failure,
            writer,
        ),
    }
}

fn execute_run(
    modules: &[Module],
    (module, desc): (&str, &str),
    (seed, negated, max_attempts): (u64, bool, usize),
    (deadline, shrink_deadline): (
        Option<std::time::Duration>,
        Option<std::time::Duration>,
    ),
    recorded: &[specify::Recorded],
    writer: &Mutex<Stream>,
) {
    let mut spec_slot = None;
    let prop = match find_prop(modules, module, desc, &mut spec_slot) {
        Ok(prop) => prop,
        Err(why) => {
            let mut stream = writer
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let _ = write_error(&mut *stream, &why);
            return;
        }
    };
    let now = Instant::now();
    let allowance = Allowance {
        max_attempts,
        deadline: deadline.and_then(|d| now.checked_add(d)),
        shrink_deadline: shrink_deadline.and_then(|d| now.checked_add(d)),
    };
    let mut on_found = |example: &crate::search::CounterExample| {
        let mut stream = writer
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _ = write_found(&mut *stream, example);
    };
    let mut on_replays_checked =
        |stale: &[specify::Recorded], valid: &[(u64, usize)]| {
            let mut stream = writer
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let _ = write_replays_checked(&mut *stream, stale, valid);
        };
    let mut progress = |event: SearchEvent<'_>| send_event(writer, &event);
    let result = panic::catch_unwind(AssertUnwindSafe(|| {
        specify::evaluate_with_progress(
            seed,
            prop,
            negated,
            &allowance,
            recorded,
            specify::EvalHooks {
                on_found: Some(&mut on_found),
                on_replays_checked: Some(&mut on_replays_checked),
                progress: Some(&mut progress),
            },
        )
    }));
    let mut stream = writer
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    match result {
        Ok(outcome) => {
            let _ = write_done(&mut *stream, &outcome);
        }
        Err(payload) => {
            let why = format!(
                "it panicked outside its law: {}",
                crate::search::payload_message(&*payload)
            );
            let _ = write_error(&mut *stream, &why);
        }
    }
}

fn execute_shrink(
    modules: &[Module],
    (module, desc): (&str, &str),
    rng_state: [u64; 4],
    (accepted_path, start_index): (&[usize], usize),
    shrink_deadline: Option<std::time::Duration>,
    expected_failure: &crate::search::Failure,
    writer: &Mutex<Stream>,
) {
    let mut spec_slot = None;
    let prop = match find_prop(modules, module, desc, &mut spec_slot) {
        Ok(prop) => prop,
        Err(why) => {
            let mut stream = writer
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let _ = write_error(&mut *stream, &why);
            return;
        }
    };
    let deadline = shrink_deadline.and_then(|d| Instant::now().checked_add(d));
    let mut on_node = |args: &str, arguments: &[crate::search::Argument]| {
        let mut stream = writer
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _ = write_node(&mut *stream, args, arguments);
    };
    let mut progress = |event: SearchEvent<'_>| send_event(writer, &event);
    let result = panic::catch_unwind(AssertUnwindSafe(|| {
        prop.shrink_from(
            &crate::search::ShrinkRequest {
                rng_state,
                accepted_path,
                start_index,
                expected_failure,
                deadline,
            },
            crate::search::ShrinkHooks {
                on_node: &mut on_node,
                progress: Some(&mut progress),
            },
        )
    }));
    let mut stream = writer
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    match result {
        Ok(ShrinkOutcome::InvalidPath) => {
            let _ = write_shrink_invalid(&mut *stream);
        }
        Ok(ShrinkOutcome::Finished { minimal, .. }) => {
            let _ = write_shrink_done(&mut *stream, minimal);
        }
        Err(payload) => {
            let why = format!(
                "it panicked while shrinking: {}",
                crate::search::payload_message(&*payload)
            );
            let _ = write_error(&mut *stream, &why);
        }
    }
}
