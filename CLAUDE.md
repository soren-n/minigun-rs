# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working
with code in this repository.

minigun-rs is the Rust version of minigun-py
(<https://github.com/soren-n/minigun-py>, usually checked out at
`../minigun-py`): a property-based testing library and test runner.
`PLAN.md` holds the agreed plan, its decisions and the phase status: read
it before starting work, and keep its status table current as phases
land.

## Development Commands

```bash
# Build and test the workspace
cargo build --workspace
cargo test --workspace

# Formatting (width 80, see rustfmt.toml)
cargo fmt --all
cargo fmt --all --check

# Lints (the workspace lints in Cargo.toml; warnings are denied here, by
# the pre-push hook and by CI)
cargo clippy --workspace --all-targets -- -D warnings

# Documentation (every public item is documented)
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps

# The minimum supported Rust version
cargo +1.88 check --workspace

# Git hooks: fmt at commit, clippy at push
git config core.hooksPath .githooks
```

From phase 1, minigun tests itself through its own harness:

```bash
cargo test -p minigun --test self -- --time-budget 30
cargo test -p minigun --test self -- --time-budget 30 --seed 42
cargo test -p minigun --test self -- -m search -k label --seed 42
```

The `self` target takes a test-name filter as a `--select` pattern, and
a pattern matching no property fails the run, so `cargo test -p minigun
<filter>` fails on it unless a property's description contains the
filter: add `--lib` to filter only the unit tests.

The macros' compile errors are trybuild cases in `minigun/tests/ui/`,
each with the compiler's expected output beside it (`cargo test
--workspace` on stable runs them; another toolchain fails them on the
output alone). A new stable release may change that output and fail CI
without a code change: check the difference, then regenerate with
`TRYBUILD=overwrite cargo test -p minigun --test ui`.

## Workspace

- `minigun/` - the library and runner (from phase 1). Users will add it as
  a dev-dependency and declare a `[[test]]` target with `harness = false`
  whose `main` comes from `minigun::main!`; `minigun::check(spec)` will
  run a spec inside an ordinary `#[test]`.
- `minigun-macros/` - `#[prop]` and `#[derive(Generate)]`, re-exported
  by `minigun`. Its doc examples live
  on the re-exports in `minigun`, where they run as doctests.

Both crates share the workspace version. `minigun` pins `minigun-macros`
to the exact version and both are released together.
Each crate directory holds copies of the license files, since cargo does
not package the root ones.

## Shared Model with minigun-py

The two versions keep the same model and separate, idiomatic APIs.
Identical in both: shrink orders and bisection, failure kinds, the budget
and attempt policies and their constants, the coverage test (Wilson bound,
z = 6), the discard ratio (0.9), CLI flag names and the JSON report
schema: its fields and their meaning, with the values written
differently (exception text, label order, the time zone and others)
listed in PLAN's phase 4 notes. When one of these changes here, check whether minigun-py needs the
same change, and the other way round. minigun-py's CLAUDE.md and modules
document the semantics in detail.

## Key Patterns

### No Silent Fallbacks
Invalid arguments to generators and combinators panic at construction
with a message naming the argument, documented under `# Panics`. A module
whose `spec()` panics is reported as broken and fails the run. Duplicate
property descriptions, `--select` patterns matching nothing, unknown
module names, unknown flags, and regressions entries of undefined
properties or files of undefined modules are hard errors. The libtest flags the
harness accepts are listed explicitly, not ignored wholesale.

### Seeded Reproducibility
Every run has a concrete `u64` seed, printed in the run header and on
failure. Each property draws from `Rng::for_property(seed, desc)`, and its
attempts draw in sequence from that source, so a property's draws depend
only on the seed and its description.

### Draws Are Pinned
The random source (xoshiro256**, seeded through SplitMix64) and the hash
of `(seed, desc)` are implemented in the crate. Never use `rand::StdRng`,
`std::hash::DefaultHasher` or `RandomState` for anything that decides
draws, and never let draws follow `HashMap` or `HashSet` iteration order.
Golden tests pin the outputs. A change to draws is a breaking change: it
makes every regressions file stale.

### Failures
A law returns `bool`, `()` or `Result<(), E>`, and a panic is a failure.
Shrinking keeps the kind of failure: false, `Err`, or a panic at the same
source location. `assume` and `discard` unwind with `resume_unwind`, which
skips the panic hook. A build with `panic = "abort"` is refused.

### Threads
Generators are `Rc`-based and never cross threads. Parallel workers build
their own specs by calling the modules' `spec()` functions; only `Outcome`
and the `CounterExample` announced before shrinking (plain data,
arguments rendered as text) cross threads. Keep both serializable, so a
process mode stays possible.

## Golden Files

The golden files in `minigun/src/golden/` are minigun-py's own output
on the fixed data of the tests that read them (reports, the layout of
long values, a regressions file, a stateful program and its mismatch
texts), written by the scripts in `tools/golden/` (run from
minigun-py's checkout with its venv; each script's docstring has the
command). When minigun-py's reporters, regressions files or stateful
texts change, or the fixed data does, regenerate them and look at the
diff.

## Self-testing

- minigun tests itself with its own harness: one module per library
  module, plus `algebra` (end-to-end laws) and `examples` (the tutorial
  examples).
- The tutorial is `minigun::tutorial`: a markdown file per section in
  `minigun/src/tutorial/`, stitched together by `tutorial.rs` with the
  example files of `minigun/src/tutorial/examples/`, each a complete
  program compiled as a doctest (and run there, except `fixtures.rs`,
  which is `no_run` so doctests leave no permanent directory behind) and
  evaluated by the `examples` module. A new example file joins
  `tutorial.rs` and the `examples` module's `specs()`: the module fails
  on a file missing from either.
- Laws are `#[prop]` functions listed in their module's `conj![...]`,
  each naming every generator (`x = gen`) rather than relying on a
  type's `Generate` default; properties built from data inside a law or
  a helper use `prop()`.
- A test of a generator draws its inputs from another generator: a
  mutated generator would also draw the test's own arguments.
- A law that must see boundary values, or every case of a list, checks
  them on every attempt instead of drawing one.
- A test of what `label` and `cover` do outside a search runs them on a
  fresh thread, since the recorder is thread-local.
- A self-test that creates permanent fixtures or calls
  `fixture::cleanup_temporary` runs inside `support::isolated_fixtures`
  (`fixture::scope` + `fixture::with_root`), so properties running in
  parallel under `-j auto` do not disturb each other and leave no
  fixtures behind.
- Every new generator joins the generator-program model of the self-tests
  (from phase 2), or a shrink leaving its domain goes unnoticed.

## CI and Releasing

- CI (`.github/workflows/ci.yml`) runs on every push and pull request to
  `main`: fmt, clippy, docs, the compile-error tests and a packaging
  dry run on Linux stable, with the self-tests on worker threads
  (`-j auto`) and `--examples`' JSON parsed; the unit tests, doctests
  and the self-tests (verdict line checked) on Linux stable, Linux 1.88
  and Windows stable; line coverage of the unit tests and self-tests
  (cargo-llvm-cov, at least 90%) and the workspace under cargo-nextest,
  each a Linux job installing its tool from a release archive; and a
  consumer smoke test on Linux (`tools/smoke/run.sh`: the README's
  example as a user's harness target under clippy pedantic, `check` in
  `#[test]`s, `check_with` and `main!`'s `regressions` recording and
  replaying and refusing a file of no module, `--no-capture` and a filter matching no property; its
  `Cargo.lock` is not kept, so it resolves dependencies as a new user
  does). `deny.yml` runs cargo-deny
  (`deny.toml`) on every change and weekly. CI does not replace the local
  gates: run them before pushing, since a push lands on `main` directly.
- Locally, run the packaging dry run with a fresh target directory
  (`CARGO_TARGET_DIR=$(mktemp -d) cargo publish --workspace --dry-run`):
  at an unchanged version, cargo reuses the `minigun-macros` it built
  from its temporary registry before, so the check can fail, or pass,
  against stale macros.
- Dependabot opens weekly grouped PRs for cargo and GitHub Actions;
  `dependabot-auto-merge.yml` squash-merges them once CI passes. They are
  the one exception to landing without pull requests.
- A release is a pushed `v*` tag: `release.yml` refuses a tag not on
  `main`, or one that does not match the workspace version or has no
  `## X.Y.Z` section in `CHANGELOG.md`, tests, publishes with the `CRATES_API_TOKEN` secret and
  creates the GitHub release with that section as its notes. It publishes
  both crates with `cargo publish --workspace`, `minigun-macros` first.
  The token needs the `publish-new` scope for the first `minigun-macros`
  release. If `minigun-macros` is published and `minigun` then fails, a
  rerun fails on the existing version: publish the rest by hand with
  `cargo publish -p minigun`.
- Versions are managed by hand and never bumped, tagged or published
  unprompted. `cargo set-version --workspace X.Y.Z` (from cargo-edit)
  updates both crates and the pinned dependency.
- Record changes under `## Unreleased` in `CHANGELOG.md` as they land.
- Publish `minigun-macros` before `minigun`.
- Commit messages are free-form and do not decide versions.
- Changes land directly on `main` with a linear history: work on a topic
  branch, rebase it onto `origin/main`, fast-forward `main` and push. No
  pull requests, no merge commits.

## Project Configuration

- Edition 2024, `rust-version` 1.88, license MIT OR Apache-2.0.
- Workspace lints: `unsafe_code` forbidden, `missing_docs` and clippy
  pedantic warned (denied by the pre-push hook and by CI).
- Dependencies stay small, since users compile them into their tests:
  `serde_json` without derive in `minigun`; `syn`, `quote` and
  `proc-macro2` in `minigun-macros` only; no clap, no color crate.
- `Cargo.lock` is committed.
