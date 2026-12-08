#!/usr/bin/env python3
"""
Mutation testing harness for minigun-rs using cargo-mutants.

Because minigun tests itself, a mutant changes the harness running the
tests as well as the code under test. As in minigun-py's scripts/mutate.py,
the exit code is computed by the code under test, so a mutant survives only
when BOTH:

1. the self-test binary exits cleanly (exit code 0), AND
2. its JSON report says overall_success is true, total_failed is 0, and
   total_passed equals both total_tests and the unmutated baseline count
   (so a mutant that skips properties or corrupts the verdict cannot pass).

This script measures the unmutated baseline count first, passes a Cargo
`--config target.<triple>.runner=[...]` array pointing back at itself
(`--verify-runner`), and drives cargo-mutants against `tests/self` (or
`--suite lib` / `--suite process`).

Examples:

    # Verify baseline + JSON verdict runner end-to-end (no cargo-mutants needed):
    python3 tools/mutate.py --out /tmp/minigun-mutants --check-only

    # Run built-in unit tests for the JSON verdict checker:
    python3 tools/mutate.py --self-test

    # Run cargo-mutants on specific files (requires `cargo install cargo-mutants`):
    python3 tools/mutate.py --out /tmp/minigun-mutants --file minigun/src/search.rs
"""

from __future__ import annotations

import argparse
import json
import math
import shutil
import subprocess
import sys
from pathlib import Path

REPO = Path(__file__).resolve().parents[1]
COMMON_EXCLUDES = (
    "minigun/src/tutorial.rs",
    "minigun/src/tutorial/**",
    "minigun/src/testing.rs",
)
# Modules covered by `tests/process` and `--lib` rather than `tests/self`.
SELF_ONLY_EXCLUDES = (
    "minigun/src/process/**",
    "minigun/src/wire.rs",
    "minigun/src/footprint.rs",
    "minigun/src/changes.rs",
)


def verify_json_verdict(
    returncode: int, stdout: str, expected: int | None
) -> tuple[bool, int, str]:
    """Verify a `tests/self --output json` run.

    Returns ``(passed, total_passed, reason)``. A run passes only when
    the process exited 0, stdout parses as a JSON report with
    ``summary.overall_success is True``, ``summary.total_failed == 0``,
    ``summary.total_passed == summary.total_tests > 0``, and (when
    ``expected`` is given) ``summary.total_passed == expected``.
    """
    try:
        doc = json.loads(stdout)
        summary = doc["summary"]
        overall = summary["overall_success"]
        total_tests = summary["total_tests"]
        total_passed = summary["total_passed"]
        total_failed = summary["total_failed"]
    except (ValueError, KeyError, TypeError) as exc:
        return False, 0, f"invalid JSON report: {exc}"

    if not isinstance(overall, bool):
        return False, 0, f"overall_success is not bool: {overall!r}"
    if (
        isinstance(total_tests, bool)
        or isinstance(total_passed, bool)
        or isinstance(total_failed, bool)
        or not isinstance(total_tests, int)
        or not isinstance(total_passed, int)
        or not isinstance(total_failed, int)
    ):
        return False, 0, "summary counts are not integers"

    if returncode != 0:
        return False, total_passed, f"non-zero exit code: {returncode}"
    if overall is not True:
        return False, total_passed, f"overall_success is {overall!r}"
    if total_failed != 0:
        return False, total_passed, f"total_failed is {total_failed}"
    if total_tests <= 0:
        return False, total_passed, f"total_tests is {total_tests}"
    if total_passed != total_tests:
        return (
            False,
            total_passed,
            f"total_passed ({total_passed}) != total_tests ({total_tests})",
        )
    if expected is not None and total_passed != expected:
        return (
            False,
            total_passed,
            f"total_passed ({total_passed}) != expected ({expected})",
        )
    return True, total_passed, "ok"


def host_triple() -> str:
    """Return the rustc host target triple (e.g. aarch64-apple-darwin)."""
    result = subprocess.run(
        ["rustc", "-vV"],
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        check=True,
    )
    for line in result.stdout.splitlines():
        if line.startswith("host:"):
            return line.split(":", 1)[1].strip()
    raise RuntimeError("could not determine host triple from `rustc -vV`")


def cargo_runner_config(triple: str, expected: int) -> str:
    """Build a Cargo `--config` TOML value for `target.<triple>.runner`.

    Passing a TOML array via `--config` avoids Cargo's whitespace-splitting
    behavior on `CARGO_TARGET_<TRIPLE>_RUNNER` and needs no platform-specific
    `.sh`/`.cmd` shim script.
    """
    script = str(Path(__file__).resolve())
    runner = [sys.executable, script, "--verify-runner", str(expected), "--"]
    # JSON string-array serialization is valid TOML basic-string array syntax.
    return f"target.{triple}.runner={json.dumps(runner)}"


def ensure_outside_repo(out: Path, repo: Path = REPO) -> Path:
    resolved_out = out.resolve()
    resolved_repo = repo.resolve()
    if resolved_out == resolved_repo or resolved_out.is_relative_to(
        resolved_repo
    ):
        raise ValueError(
            f"--out ({resolved_out}) must lie outside the repository ({resolved_repo})"
        )
    return resolved_out


def self_test_args(
    budget: float, seed: int, modules: list[str] | None
) -> list[str]:
    args = [
        "--time-budget",
        str(budget),
        "--seed",
        str(seed),
        "--output",
        "json",
    ]
    if modules:
        for mod in modules:
            args.extend(["-m", mod])
    return args


def _has_json_output_flag(cmd: list[str]) -> bool:
    for idx, arg in enumerate(cmd):
        if arg in ("--output=json", "-o=json"):
            return True
        if arg in ("--output", "-o") and idx + 1 < len(cmd) and cmd[idx + 1] == "json":
            return True
    return False


def run_verify_runner(expected: int, cmd: list[str]) -> int:
    """Execute a compiled test binary and enforce the JSON verdict check."""
    if not cmd:
        print("verify-runner: missing test binary command", file=sys.stderr)
        return 2

    if not _has_json_output_flag(cmd):
        return subprocess.run(cmd, check=False).returncode

    result = subprocess.run(
        cmd,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        check=False,
    )
    passed, count, reason = verify_json_verdict(
        result.returncode, result.stdout, expected
    )
    if passed:
        return 0

    print(
        f"minigun mutant check failed ({reason}; passed={count}, expected={expected})",
        file=sys.stderr,
    )
    if reason.startswith("invalid JSON report") and result.stdout:
        snippet = result.stdout[:400].replace("\n", "\\n")
        print(f"stdout snippet: {snippet}", file=sys.stderr)
    if result.stderr:
        sys.stderr.write(result.stderr)
    return 1


def measure_baseline(
    budget: float, seed: int, modules: list[str] | None
) -> int:
    cmd = [
        "cargo",
        "test",
        "-q",
        "-p",
        "minigun",
        "--test",
        "self",
        "--",
        *self_test_args(budget, seed, modules),
    ]
    result = subprocess.run(
        cmd,
        cwd=REPO,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        check=False,
    )
    passed, count, reason = verify_json_verdict(
        result.returncode, result.stdout, expected=None
    )
    if not passed:
        if result.stderr:
            sys.stderr.write(result.stderr)
        raise RuntimeError(
            f"unmutated self-test baseline failed ({reason}); refusing to run mutants"
        )
    return count


def print_outcomes_summary(out: Path) -> None:
    outcomes_path = out / "mutants.out" / "outcomes.json"
    if not outcomes_path.is_file():
        return
    data = json.loads(outcomes_path.read_text(encoding="utf-8"))
    print(
        "\nSummary: "
        f"total={data.get('total_mutants', '?')} "
        f"caught={data.get('caught', '?')} "
        f"missed={data.get('missed', '?')} "
        f"unviable={data.get('unviable', '?')} "
        f"timeout={data.get('timeout', '?')}"
    )


def run_self_test() -> int:
    def report(
        overall: object = True,
        total_tests: object = 247,
        total_passed: object = 247,
        total_failed: object = 0,
    ) -> str:
        return json.dumps(
            {
                "summary": {
                    "overall_success": overall,
                    "total_tests": total_tests,
                    "total_passed": total_passed,
                    "total_failed": total_failed,
                }
            }
        )

    cases = [
        # Genuine pass.
        (0, report(), 247, True),
        # Exit 0, but verdict is false (mutant corrupted exit code).
        (0, report(overall=False), 247, False),
        # Exit 0, but runner evaluated 0 properties (mutant broke discovery).
        (0, report(total_tests=0, total_passed=0), 247, False),
        (0, report(total_tests=0, total_passed=0), None, False),
        # Exit 0, but runner dropped one property.
        (0, report(total_tests=246, total_passed=246), 247, False),
        # Exit 0, but total_failed > 0.
        (0, report(total_passed=246, total_failed=1), 247, False),
        # Exit 0, but corrupt/empty JSON.
        (0, "", 247, False),
        (0, "{not json", 247, False),
        # Exit 1, even if JSON says overall_success: true.
        (1, report(), 247, False),
        # Boolean masquerading as int.
        (0, report(total_tests=True, total_passed=True), 1, False),
    ]
    for code, stdout, expected, want in cases:
        got, _, reason = verify_json_verdict(code, stdout, expected)
        assert (
            got is want
        ), f"verify_json_verdict({code}, {stdout!r}, {expected}) -> {got} ({reason}), want {want}"

    assert _has_json_output_flag(["self", "--output", "json"])
    assert _has_json_output_flag(["self", "--output=json"])
    assert _has_json_output_flag(["self", "-o", "json"])
    assert not _has_json_output_flag(["self", "--output", "quiet", "json"])

    cfg = cargo_runner_config("x86_64-unknown-linux-gnu", 247)
    assert cfg.startswith("target.x86_64-unknown-linux-gnu.runner=[")
    assert '"--verify-runner"' in cfg

    try:
        ensure_outside_repo(REPO / "tmp-mutants")
    except ValueError:
        pass
    else:
        raise AssertionError("ensure_outside_repo accepted a path inside REPO")

    print(f"mutate.py self-test: PASS ({len(cases)} cases)")
    return 0


def main(argv: list[str] | None = None) -> int:
    # Handle internal --verify-runner early so test binary args pass verbatim.
    raw = list(sys.argv[1:] if argv is None else argv)
    if raw and raw[0] == "--verify-runner":
        if len(raw) < 4 or raw[2] != "--":
            print(
                "usage: mutate.py --verify-runner EXPECTED -- CMD...",
                file=sys.stderr,
            )
            return 2
        return run_verify_runner(int(raw[1]), raw[3:])

    parser = argparse.ArgumentParser(
        description=__doc__,
        formatter_class=argparse.RawDescriptionHelpFormatter,
    )
    parser.add_argument(
        "--out",
        type=Path,
        help="Output directory outside the repository (required unless --self-test or --list)",
    )
    parser.add_argument(
        "--suite",
        choices=("self", "lib", "process"),
        default="self",
        help="Test suite to run per mutant (default: self)",
    )
    parser.add_argument(
        "--budget",
        type=float,
        default=4.0,
        help="Time budget in seconds for tests/self (default: 4.0)",
    )
    parser.add_argument(
        "--seed",
        type=int,
        default=7,
        help="Deterministic seed for tests/self (default: 7)",
    )
    parser.add_argument(
        "--modules",
        nargs="+",
        help="Optional tests/self modules to run (passed as -m MODULE)",
    )
    parser.add_argument(
        "--file",
        action="append",
        dest="files",
        help="Glob passed through to `cargo mutants --file` (repeatable)",
    )
    parser.add_argument(
        "--jobs",
        type=int,
        help="Parallel jobs passed to `cargo mutants --jobs`",
    )
    parser.add_argument(
        "--timeout",
        type=float,
        help="Per-mutant timeout in seconds passed to `cargo mutants --timeout`",
    )
    parser.add_argument(
        "--list",
        action="store_true",
        help="List prospective mutants via `cargo mutants --list` without running them",
    )
    parser.add_argument(
        "--check-only",
        action="store_true",
        help="Run baseline + verify-runner end-to-end without invoking cargo-mutants",
    )
    parser.add_argument(
        "--self-test",
        action="store_true",
        help="Run built-in unit tests for verdict verification and exit",
    )
    args = parser.parse_args(raw)

    if args.self_test:
        return run_self_test()

    if not math.isfinite(args.budget) or args.budget <= 0:
        parser.error("--budget must be a finite positive number")

    out: Path | None = None
    if not args.list:
        if args.out is None:
            parser.error("--out is required")
        try:
            out = ensure_outside_repo(args.out)
        except ValueError as exc:
            parser.error(str(exc))

    if not args.check_only and shutil.which("cargo-mutants") is None:
        print(
            "error: cargo-mutants is not installed. Install it with:\n"
            "  cargo install --locked cargo-mutants",
            file=sys.stderr,
        )
        return 1

    if args.list:
        cmd = ["cargo", "mutants", "--package", "minigun", "--list"]
        for pattern in COMMON_EXCLUDES:
            cmd.extend(["--exclude", pattern])
        if args.suite == "self" and not args.files:
            for pattern in SELF_ONLY_EXCLUDES:
                cmd.extend(["--exclude", pattern])
        if args.files:
            for pattern in args.files:
                cmd.extend(["--file", pattern])
        return subprocess.run(cmd, cwd=REPO, check=False).returncode

    runner_cfg: str | None = None
    if args.suite == "self":
        print("Measuring unmutated self-test baseline...", flush=True)
        expected = measure_baseline(args.budget, args.seed, args.modules)
        print(f"Baseline passed: {expected}/{expected} properties", flush=True)
        runner_cfg = cargo_runner_config(host_triple(), expected)

        if args.check_only:
            print(
                f"Verifying cargo --config {runner_cfg} end-to-end...",
                flush=True,
            )
            check_cmd = [
                "cargo",
                "test",
                "-q",
                "--config",
                runner_cfg,
                "-p",
                "minigun",
                "--test",
                "self",
                "--",
                *self_test_args(args.budget, args.seed, args.modules),
            ]
            res = subprocess.run(check_cmd, cwd=REPO, check=False)
            if res.returncode != 0:
                return res.returncode
            print("mutate.py check-only: PASS", flush=True)
            return 0
    elif args.check_only:
        suite_args = (
            ["--lib"]
            if args.suite == "lib"
            else ["--test", "process", "--", "--output", "quiet"]
        )
        res = subprocess.run(
            ["cargo", "test", "-p", "minigun", *suite_args],
            cwd=REPO,
            check=False,
        )
        if res.returncode == 0:
            print(f"mutate.py check-only ({args.suite}): PASS", flush=True)
        return res.returncode

    assert out is not None
    cmd = [
        "cargo",
        "mutants",
        "--package",
        "minigun",
        "--output",
        str(out),
    ]
    for pattern in COMMON_EXCLUDES:
        cmd.extend(["--exclude", pattern])
    if args.suite == "self" and not args.files:
        for pattern in SELF_ONLY_EXCLUDES:
            cmd.extend(["--exclude", pattern])
    if args.files:
        for pattern in args.files:
            cmd.extend(["--file", pattern])
    if args.jobs is not None:
        cmd.extend(["--jobs", str(args.jobs)])
    if args.timeout is not None:
        cmd.extend(["--timeout", str(args.timeout)])

    if args.suite == "self":
        assert runner_cfg is not None
        cmd.extend(
            [
                "--cargo-arg=--config",
                f"--cargo-arg={runner_cfg}",
                "--",
                "--test",
                "self",
                "--",
                *self_test_args(args.budget, args.seed, args.modules),
            ]
        )
    elif args.suite == "lib":
        cmd.extend(["--", "--lib"])
    else:
        cmd.extend(["--", "--test", "process", "--", "--output", "quiet"])

    res = subprocess.run(cmd, cwd=REPO, check=False)
    print_outcomes_summary(out)
    return res.returncode


if __name__ == "__main__":
    raise SystemExit(main())
