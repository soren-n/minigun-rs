//! Integration tests for process-isolated property evaluation.
//!
//! Covers process-ending crashes (`abort`, `exit(0)`, `exit(42)`, stack
//! overflow), per-attempt hang timeouts, `O(1)` crash/hang shrinking,
//! non-crash shrink recovery across crashing candidates, distinct crash-kind
//! isolation, generator crashes, tail-capped `stdout`/`stderr` capture in Rich
//! and Quiet reports (suppressed on pass and omitted from JSON), temporary
//! fixture cleanup on crash, `-j 2` parallelism, and regressions recording +
//! replay of crashing failures.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, ExitCode};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use minigun::generate::{constant, int_range};
use minigun::run::{MainOptions, Module, main_with_options};
use minigun::{Spec, conj, fixture, neg, prop};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn fresh_temp_dir(label: &str) -> PathBuf {
    let n = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "minigun-process-it-{label}-{}-{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[inline(never)]
#[allow(unconditional_recursion, clippy::large_stack_arrays)]
fn overflow_stack(seed: u8) -> u8 {
    let buf = std::hint::black_box([seed; 65536]);
    buf[0].wrapping_add(overflow_stack(buf[65535]))
}

mod crashes {
    use super::{
        Duration, Spec, conj, fixture, int_range, neg, overflow_stack, prop,
    };

    pub fn spec() -> Spec {
        conj![
            neg(prop("abort on large input", int_range(0, 200), |x: i32| {
                if x >= 10 {
                    std::process::abort();
                }
                true
            })
            .attempts(100)),
            neg(prop(
                "exit zero on large input",
                int_range(0, 200),
                |x: i32| {
                    if x >= 10 {
                        std::process::exit(0);
                    }
                    true
                },
            )
            .attempts(100)),
            neg(prop("exit 42 on large input", int_range(0, 200), |x: i32| {
                if x >= 10 {
                    std::process::exit(42);
                }
                true
            },)
            .attempts(100)),
            neg(prop(
                "stack overflow on large input",
                int_range(0, 20),
                |x: i32| {
                    if x >= 5 {
                        let _ = overflow_stack(x.to_ne_bytes()[0]);
                    }
                    true
                },
            )
            .attempts(60)),
            neg(prop(
                "hang timeout on large input",
                int_range(0, 7),
                |x: i32| {
                    if x >= 3 {
                        loop {
                            std::thread::sleep(Duration::from_millis(20));
                        }
                    }
                    true
                },
            )
            .attempts(60)),
            neg(prop(
                "non-crash shrink skips crashing child",
                int_range(0, 50),
                |x: i32| {
                    if x == 5 {
                        std::process::abort();
                    }
                    x < 10
                },
            )
            .attempts(100)),
            neg(prop(
                "different crash kinds do not cross-shrink",
                int_range(0, 50),
                |x: i32| {
                    if x >= 20 {
                        std::process::exit(42);
                    }
                    if x >= 10 {
                        std::process::exit(7);
                    }
                    true
                },
            )
            .attempts(100)),
            neg(prop(
                "fixture cleanup on abort",
                int_range(0, 20),
                fixture_cleanup_law,
            )
            .attempts(40)),
        ]
    }

    fn fixture_cleanup_law(x: i32) -> bool {
        let dir = fixture::temporary_path().expect("temp fixture");
        std::fs::write(dir.join("marker.txt"), format!("{x}"))
            .expect("write marker");
        if x >= 5 {
            // When running inside our isolated temp workdir, also chdir into a
            // sibling directory so a relative temporary fixture tests
            // absolute-path reporting.
            if let Ok(cwd) = std::env::current_dir()
                && cwd.file_name().is_some_and(|n| {
                    n.to_string_lossy()
                        .starts_with("minigun-process-it-fixtures")
                })
            {
                let sibling = cwd.join("sub");
                let _ = std::fs::create_dir_all(&sibling);
                std::env::set_current_dir(&sibling).expect("chdir");
                let nested = fixture::temporary_path().expect("nested temp");
                std::fs::write(nested.join("inner.txt"), "x")
                    .expect("write inner");
            }
            std::process::abort();
        }
        true
    }
}

mod output_check {
    use std::io::Write as _;

    use super::{Spec, conj, int_range, prop};

    pub fn spec() -> Spec {
        conj![
            prop(
                "passing property suppresses stdout and stderr",
                int_range(0, 9),
                |x: i32| {
                    println!("MINIGUN_PASS_STDOUT_SENTINEL x={x}");
                    let _ = std::io::stdout().flush();
                    eprintln!("MINIGUN_PASS_STDERR_SENTINEL x={x}");
                    true
                },
            )
            .attempts(2)
        ]
    }
}

mod failing_fixture {
    use std::io::Write as _;

    use super::{Duration, Spec, conj, constant, fixture, int_range, prop};

    pub fn spec() -> Spec {
        conj![
            prop("failing crash with output", int_range(0, 200), |x: i32| {
                println!("MINIGUN_FAIL_STDOUT_SENTINEL x={x}");
                let _ = std::io::stdout().flush();
                eprintln!("MINIGUN_FAIL_STDERR_SENTINEL x={x}");
                if x >= 10 {
                    std::process::abort();
                }
                true
            })
            .attempts(100),
            prop(
                "failing crash with large output",
                constant(1),
                |_: i32| -> bool {
                    println!("MINIGUN_TRUNC_HEAD_SENTINEL");
                    let line = "x".repeat(60);
                    for i in 0..400 {
                        println!("{i:04}: {line}");
                    }
                    println!("MINIGUN_TRUNC_TAIL_SENTINEL");
                    let _ = std::io::stdout().flush();
                    std::process::abort();
                },
            )
            .attempts(1),
            prop("fixture cleanup on timeout", int_range(0, 3), |x: i32| {
                let dir = fixture::temporary_path().expect("temp fixture");
                std::fs::write(dir.join("hang.txt"), format!("{x}"))
                    .expect("write hang marker");
                if x >= 2 {
                    loop {
                        std::thread::sleep(Duration::from_millis(20));
                    }
                }
                true
            },)
            .attempts(20),
            prop(
                "generator crash fails with error",
                int_range(0, 20).map(|x| {
                    if x >= 0 {
                        std::process::abort();
                    }
                    x
                }),
                |_: i32| true,
            )
            .attempts(10),
        ]
    }
}

mod subprocess_checks {
    use super::{Command, fresh_temp_dir, fs};

    fn run_self(args: &[&str]) -> std::process::Output {
        let exe = std::env::current_exe().expect("current_exe");
        Command::new(exe)
            .args(args)
            .output()
            .expect("spawn process test binary")
    }

    fn test_block<'a>(json: &'a str, name: &str) -> &'a str {
        let marker = format!("\"name\": \"{name}\"");
        let start = json
            .find(&marker)
            .unwrap_or_else(|| panic!("missing test {name} in:\n{json}"));
        let rest = &json[start..];
        let end = rest[marker.len()..]
            .find("\n          \"name\": ")
            .map_or(rest.len(), |offset| marker.len() + offset);
        &rest[..end]
    }

    fn assert_crashes_json(json: &str) {
        assert!(json.contains("\"overall_success\": true"), "{json}");

        let abort = test_block(json, "abort on large input");
        assert!(abort.contains("\"_0\": \"10\""), "{abort}");
        assert!(abort.contains("\"minimal\": true"), "{abort}");
        assert!(
            abort.contains("crashed with")
                || abort.contains("exited with status 3"),
            "{abort}"
        );

        let exit0 = test_block(json, "exit zero on large input");
        assert!(exit0.contains("\"_0\": \"10\""), "{exit0}");
        assert!(exit0.contains("exited with status 0"), "{exit0}");
        assert!(exit0.contains("\"minimal\": true"), "{exit0}");

        let exit42 = test_block(json, "exit 42 on large input");
        assert!(exit42.contains("\"_0\": \"10\""), "{exit42}");
        assert!(exit42.contains("exited with status 42"), "{exit42}");
        assert!(exit42.contains("\"minimal\": true"), "{exit42}");

        let stack = test_block(json, "stack overflow on large input");
        assert!(stack.contains("\"_0\": \"5\""), "{stack}");
        assert!(stack.contains("\"minimal\": true"), "{stack}");

        let hang = test_block(json, "hang timeout on large input");
        assert!(hang.contains("\"_0\": \"3\""), "{hang}");
        assert!(hang.contains("timed out after 2s"), "{hang}");
        assert!(hang.contains("\"minimal\": true"), "{hang}");

        let non_crash =
            test_block(json, "non-crash shrink skips crashing child");
        assert!(non_crash.contains("\"_0\": \"10\""), "{non_crash}");
        assert!(non_crash.contains("\"exception\": null"), "{non_crash}");
        assert!(non_crash.contains("\"minimal\": true"), "{non_crash}");

        let distinct =
            test_block(json, "different crash kinds do not cross-shrink");
        assert!(distinct.contains("\"_0\": \"20\""), "{distinct}");
        assert!(distinct.contains("exited with status 42"), "{distinct}");
        assert!(distinct.contains("\"minimal\": true"), "{distinct}");
    }

    fn check_json_and_parallel() {
        let seq =
            run_self(&["--modules=crashes", "--output=json", "--seed=19"]);
        assert!(
            seq.status.success(),
            "stderr: {}",
            String::from_utf8_lossy(&seq.stderr)
        );
        let seq_json = String::from_utf8(seq.stdout).expect("utf8");
        assert_crashes_json(&seq_json);

        let par = run_self(&[
            "--modules=crashes",
            "--jobs=2",
            "--output=json",
            "--seed=19",
        ]);
        assert!(
            par.status.success(),
            "stderr: {}",
            String::from_utf8_lossy(&par.stderr)
        );
        let par_json = String::from_utf8(par.stdout).expect("utf8");
        assert_crashes_json(&par_json);
    }

    fn check_output_capture() {
        let pass = run_self(&[
            "--modules=output_check",
            "--output=rich",
            "--color=never",
            "--nocapture",
            "--seed=7",
        ]);
        assert!(pass.status.success());
        let pass_out = String::from_utf8_lossy(&pass.stdout);
        let pass_err = String::from_utf8_lossy(&pass.stderr);
        assert!(
            !pass_out.contains("MINIGUN_PASS_STDOUT_SENTINEL"),
            "{pass_out}"
        );
        assert!(
            !pass_out.contains("MINIGUN_PASS_STDERR_SENTINEL"),
            "{pass_out}"
        );
        assert!(
            !pass_err.contains("MINIGUN_PASS_STDOUT_SENTINEL"),
            "{pass_err}"
        );
        assert!(
            !pass_err.contains("MINIGUN_PASS_STDERR_SENTINEL"),
            "{pass_err}"
        );

        let rich = run_self(&[
            "--modules=failing_fixture",
            "--select=failing crash with output",
            "--output=rich",
            "--color=never",
            "--seed=19",
        ]);
        assert!(!rich.status.success());
        let rich_out = String::from_utf8_lossy(&rich.stdout);
        assert!(rich_out.contains("Captured output"), "{rich_out}");
        assert!(
            rich_out.contains("MINIGUN_FAIL_STDOUT_SENTINEL x=10"),
            "{rich_out}"
        );
        assert!(
            rich_out.contains("MINIGUN_FAIL_STDERR_SENTINEL x=10"),
            "{rich_out}"
        );

        let quiet = run_self(&[
            "--modules=failing_fixture",
            "--select=failing crash with output",
            "--output=quiet",
            "--seed=19",
        ]);
        assert!(!quiet.status.success());
        let quiet_out = String::from_utf8_lossy(&quiet.stdout);
        assert!(quiet_out.contains("Captured output:"), "{quiet_out}");
        assert!(
            quiet_out.contains("MINIGUN_FAIL_STDOUT_SENTINEL x=10"),
            "{quiet_out}"
        );

        let json = run_self(&[
            "--modules=failing_fixture",
            "--select=failing crash with output",
            "--output=json",
            "--seed=19",
        ]);
        assert!(!json.status.success());
        let json_out = String::from_utf8_lossy(&json.stdout);
        assert!(json_out.contains("\"_0\": \"10\""), "{json_out}");
        assert!(
            !json_out.contains("MINIGUN_FAIL_STDOUT_SENTINEL"),
            "JSON schema must not include captured output:\n{json_out}"
        );
    }

    fn check_output_truncation() {
        let trunc_rich = run_self(&[
            "--modules=failing_fixture",
            "--select=failing crash with large output",
            "--output=rich",
            "--color=never",
            "--seed=19",
        ]);
        assert!(!trunc_rich.status.success());
        let trunc_rich_out = String::from_utf8_lossy(&trunc_rich.stdout);
        assert!(
            trunc_rich_out.contains("... (output truncated to last 16 KiB)"),
            "{trunc_rich_out}"
        );
        assert!(
            trunc_rich_out.contains("MINIGUN_TRUNC_TAIL_SENTINEL"),
            "{trunc_rich_out}"
        );
        assert!(
            !trunc_rich_out.contains("MINIGUN_TRUNC_HEAD_SENTINEL"),
            "{trunc_rich_out}"
        );

        let trunc_quiet = run_self(&[
            "--modules=failing_fixture",
            "--select=failing crash with large output",
            "--output=quiet",
            "--seed=19",
        ]);
        assert!(!trunc_quiet.status.success());
        let trunc_quiet_out = String::from_utf8_lossy(&trunc_quiet.stdout);
        assert!(
            trunc_quiet_out.contains("... (output truncated to last 16 KiB)"),
            "{trunc_quiet_out}"
        );
        assert!(
            trunc_quiet_out.contains("MINIGUN_TRUNC_TAIL_SENTINEL"),
            "{trunc_quiet_out}"
        );
        assert!(
            !trunc_quiet_out.contains("MINIGUN_TRUNC_HEAD_SENTINEL"),
            "{trunc_quiet_out}"
        );

        let trunc_json = run_self(&[
            "--modules=failing_fixture",
            "--select=failing crash with large output",
            "--output=json",
            "--seed=19",
        ]);
        assert!(!trunc_json.status.success());
        let trunc_json_out = String::from_utf8_lossy(&trunc_json.stdout);
        assert!(
            !trunc_json_out.contains("MINIGUN_TRUNC_TAIL_SENTINEL")
                && !trunc_json_out.contains("output truncated"),
            "JSON schema must not include captured output:\n{trunc_json_out}"
        );
    }

    fn check_generator_crash_and_fixtures() {
        let gen_crash = run_self(&[
            "--modules=failing_fixture",
            "--select=generator crash",
            "--output=quiet",
            "--seed=7",
        ]);
        assert!(!gen_crash.status.success());
        let gen_out = String::from_utf8_lossy(&gen_crash.stdout);
        assert!(gen_out.contains("could not be evaluated"), "{gen_out}");
        assert!(gen_out.contains("while drawing arguments"), "{gen_out}");

        let workdir = fresh_temp_dir("fixtures");
        let exe = std::env::current_exe().expect("current_exe");
        let fix = Command::new(exe)
            .current_dir(&workdir)
            .args([
                "--modules=crashes",
                "--select=fixture cleanup on abort",
                "--output=quiet",
                "--seed=19",
            ])
            .output()
            .expect("spawn fixture test");
        assert!(
            fix.status.success(),
            "stdout: {}\nstderr: {}",
            String::from_utf8_lossy(&fix.stdout),
            String::from_utf8_lossy(&fix.stderr)
        );
        let temp_root = workdir.join(".minigun").join("temporary");
        let sub_temp_root =
            workdir.join("sub").join(".minigun").join("temporary");
        let count_entries = |p: &std::path::Path| {
            if p.is_dir() {
                fs::read_dir(p).expect("read_dir").count()
            } else {
                0
            }
        };
        let leftover =
            count_entries(&temp_root) + count_entries(&sub_temp_root);
        let _ = fs::remove_dir_all(&workdir);
        assert_eq!(leftover, 0, "temporary fixtures leaked after crash");

        let timeout_dir = fresh_temp_dir("timeout-fixtures");
        let exe = std::env::current_exe().expect("current_exe");
        let fix_to = Command::new(exe)
            .current_dir(&timeout_dir)
            .args([
                "--modules=failing_fixture",
                "--select=fixture cleanup on timeout",
                "--attempt-timeout=0.5",
                "--output=quiet",
                "--seed=19",
            ])
            .output()
            .expect("spawn timeout fixture test");
        assert!(
            !fix_to.status.success(),
            "expected timeout property to fail:\n{}",
            String::from_utf8_lossy(&fix_to.stdout)
        );
        let timeout_out = String::from_utf8_lossy(&fix_to.stdout);
        assert!(
            timeout_out.contains("timed out after 0.5s"),
            "{timeout_out}"
        );
        let timeout_leftover =
            count_entries(&timeout_dir.join(".minigun").join("temporary"));
        let _ = fs::remove_dir_all(&timeout_dir);
        assert_eq!(
            timeout_leftover, 0,
            "temporary fixtures leaked after timeout"
        );
    }

    fn check_regressions() {
        let reg_dir = fresh_temp_dir("regressions");
        let reg_arg = format!("--regressions={}", reg_dir.display());
        let first = run_self(&[
            "--modules=failing_fixture",
            "--select=failing crash with output",
            &reg_arg,
            "--output=quiet",
            "--seed=19",
        ]);
        assert!(!first.status.success());
        assert!(
            reg_dir.join("failing_fixture.json").is_file(),
            "regressions file not created"
        );

        let second = run_self(&[
            "--modules=failing_fixture",
            "--select=failing crash with output",
            &reg_arg,
            "--output=quiet",
            "--seed=99",
        ]);
        assert!(!second.status.success());
        let replay_out = String::from_utf8_lossy(&second.stdout);
        let _ = fs::remove_dir_all(&reg_dir);
        assert!(
            replay_out.contains("It replays a recorded failure: attempt")
                && replay_out.contains("of seed 19."),
            "{replay_out}"
        );
    }

    fn check_cli_overrides() {
        // --worker-mode=threads overrides processes = true (drops the default
        // attempt_timeout cleanly, and runs in-process so passing stdout is
        // NOT suppressed).
        let threaded = run_self(&[
            "--modules=output_check",
            "--worker-mode=threads",
            "--output=quiet",
            "--seed=7",
        ]);
        assert!(threaded.status.success());
        let threaded_out = String::from_utf8_lossy(&threaded.stdout);
        assert!(
            threaded_out.contains("MINIGUN_PASS_STDOUT_SENTINEL"),
            "expected thread mode to print passing stdout:\n{threaded_out}"
        );

        // --attempt-timeout overrides the main! default (2.0s) on a processes
        // target; use a distinct timeout (0.5s) and verify the report.
        let custom_to = run_self(&[
            "--modules=crashes",
            "--select=hang timeout on large input",
            "--attempt-timeout=0.5",
            "--output=json",
            "--seed=19",
        ]);
        assert!(custom_to.status.success());
        let json = String::from_utf8(custom_to.stdout).expect("utf8");
        assert!(json.contains("timed out after 0.5s"), "{json}");

        // --worker-mode=threads with explicit --attempt-timeout is refused.
        let bad = run_self(&[
            "--modules=output_check",
            "--worker-mode=threads",
            "--attempt-timeout=1",
        ]);
        assert_eq!(bad.status.code(), Some(2));
        let bad_err = String::from_utf8_lossy(&bad.stderr);
        assert!(
            bad_err
                .contains("--attempt-timeout requires --worker-mode processes"),
            "{bad_err}"
        );

        // --examples works on a processes = true target, while refusing
        // explicit --worker-mode / --attempt-timeout.
        let ex_ok =
            run_self(&["--modules=output_check", "--examples=1", "--seed=7"]);
        assert!(ex_ok.status.success());
        let ex_bad = run_self(&[
            "--modules=output_check",
            "--examples=1",
            "--worker-mode=processes",
        ]);
        assert_eq!(ex_bad.status.code(), Some(2));
    }

    pub fn run_all() {
        check_json_and_parallel();
        check_output_capture();
        check_output_truncation();
        check_generator_crash_and_fixtures();
        check_regressions();
        check_cli_overrides();
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    let is_worker = args.len() == 3 && args[1] == "--minigun-worker";
    let include_failing = is_worker
        || args.iter().any(|a| {
            a == "--modules=failing_fixture" || a == "failing_fixture"
        });
    let run_subchecks = !is_worker
        && !args.iter().skip(1).any(|a| {
            matches!(
                a.as_str(),
                "--list"
                    | "--list-modules"
                    | "-l"
                    | "--help"
                    | "-h"
                    | "--version"
                    | "-v"
                    | "--modules"
                    | "-m"
                    | "--select"
                    | "-k"
                    | "--examples"
                    | "-e"
            ) || a.starts_with("--modules=")
                || a.starts_with("--select=")
                || a.starts_with("--examples=")
        });

    let default_modules: &[Module] = &[
        ("crashes", crashes::spec),
        ("output_check", output_check::spec),
    ];
    let all_modules: &[Module] = &[
        ("crashes", crashes::spec),
        ("output_check", output_check::spec),
        ("failing_fixture", failing_fixture::spec),
    ];
    let modules = if include_failing {
        all_modules
    } else {
        default_modules
    };
    let options = MainOptions::new().processes(true).attempt_timeout(2.0);
    let code = main_with_options(modules, 30.0, &options);
    if code == ExitCode::SUCCESS && run_subchecks {
        subprocess_checks::run_all();
    }
    code
}
