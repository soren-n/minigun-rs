# Changelog

## 1.0.0 (2026-12-09)

First stable `1.0.0` release of `minigun` and `minigun-macros`: finalized
public API, internal subsystem cleanup with expanded property-based
regression coverage, and a full runtime and memory optimization pass
(2.20x geometric mean across `tools/bench` — up to 9.5x on integer draws,
6.7x on integer attempts, 5.5x on vector attempts, and 3.68x on held-out
composite workloads — with all pinned draw transcripts, shrink orders, and
external formats preserved).

### API freeze (breaking changes from 0.7.x)

- Aligned `specify::first_arguments(prop, count, seed)` parameter order with
  `generate::examples(generator, count, seed)`.
- Removed the redundant `run::main_with` wrapper (use `run::main_with_options`
  with `MainOptions`).
- Relaxed `specify::combine` and `specify::select` to accept `impl Fn(...)`
  directly (rather than `&impl Fn(...)`), and aligned
  `CheckOptions::regressions` to accept `impl AsRef<Path>` matching
  `MainOptions::regressions`.
- Stabilized the low-level runner/tooling API docs (removing `"may change in
  any 0.x release"` notices) and documented optional feature crate SemVer
  policy (`rand_core`, `arbitrary`, `jiff`, `chrono`).

### Performance and memory

- Inline zero-allocation `Stream` dissections for `<= 64-bit` integers,
  `f32`/`f64`, booleans, and short strings (`<= 22` UTF-8 bytes), eliminating
  per-draw heap allocations on scalar generators (`1.00 -> 0.00` allocs/op).
- Single-`Rc` `Source<T>` combinator streams, lazy sequence and tuple shrink
  children, and exact-capacity UTF-8 string shrinking (eliminating all
  reallocations in `shrink::string`).
- Specialized `Rng::draw_int` for `<= 64-bit` integer widths (`2.20x` faster
  small integer draws, `1.63x` faster `u128` draws), precomputed range bounds
  and `weighted_choice` totals, stack-allocated `draw_tiny`, and zero-realloc
  UTF-8 `draw_string`.
- Pure head-only `Generator` fast path in `search_with_progress` for built-in
  deterministic generators, skipping `Dissection`/`Stream`/`head.clone()` on
  passing attempts (`5.51x` faster `attempts/vecs` with `11.69 -> 0.79`
  allocs/op, `1.94x` faster `attempts/btree_maps` with `1.20` allocs/op) and
  redrawing from saved RNG state only on failure.
- Cached step wrappers and `()` singleton steps in `stateful`, precondition
  checks before step wrapping, preallocated program buffers, and single-`Rc`
  lazy `ProgramSource` shrinking validating slice views without allocating
  invalid candidates (`1.86x` faster `stateful/stack_programs` with `45.78 ->
  17.46` allocs/op).
- Consolidated thread-local search state (`SEARCH_TLS`) hoisted outside the
  attempt loop with cold-split panic/label helpers and pooled label strings
  (`6.67x` cumulative on `attempts/int_range` to `3.9 ns/op`, `3.50x` faster
  and `99.97%` fewer allocations on `attempts/labeled`).

### Correctness and internal cleanup

- Fixed bare-filename saves in `regressions::save` and `footprint::save` and
  unified atomic temp-file writes.
- Decomposed `run`, `process`, `report/json`, `changes`, and `footprint` into
  focused submodules, unified ordered worker-pool dispatch and shrink
  descent, and added property-based regression tests covering refactored
  subsystems and every optimization invariant.

## 0.7.1 (2026-12-09)

Macro ergonomics (`#[cfg(...)]` attributes on individual items in `main!`
and O(1)-depth proc-macro `conj!`, plus closure `runner` support with
borrowed parameters in `#[prop]`), tightened `footprint::load` and
`changes::skeleton_digest` edge-case validation, and expanded self-test
dogfooding (334 properties across 25 modules).

- `minigun::main!` and `minigun::conj!` now accept attributes (such as
  `#[cfg(feature = "...")]`) on individual module and specification items,
  with `conj!` backed by an O(1)-depth proc macro (`minigun-macros`) so
  large flat conjunctions never hit Rust's macro recursion limit.
- `#[prop(..., runner = |fut| ...)]` and `runner = move |fut| ...` closure
  runners on `async fn` properties now work with borrowed parameters
  (`&str`, `&[T]`, `&T`) without lifetime-monomorphization errors.
- Added mutation-killing unit tests for `fixture::copy_dir_contents`
  `MAX_COPY_DEPTH` enforcement and `<f32 as Float>::trunc`.
- Tightened `footprint::load` relative-path validation to reject backslashes
  and empty/`.`/`..` segments consistently across Unix and Windows, and
  tightened `changes::skeleton_digest` to return `None` when delimiters are
  globally unbalanced (for example a stray closing `}`).
- Expanded `minigun`'s dogfooding self-test suite (`tests/self`) from 248
  properties across 18 modules to 334 properties across 25 modules, adding
  dedicated property suites for `cardinality`, `footprint`, `changes`, `run`,
  and the optional ecosystem features (`rand_core`, `arbitrary`, `jiff`,
  `chrono`), plus closing property gaps across `rng`, `stream`, `shrink`,
  `generate` (`Integer`/`Float`), `collections`, `combinators`, `macros`,
  `derive`, `search`, `specify` (`block_on`/`async_prop`), `budget`,
  `regressions`, `fixture`, `stateful`, and `report`.

## 0.7.0 (2026-12-09)

`#[prop]` support for `async fn` laws (including borrowed parameters and
`runner = expr`), pre-1.0 public API audit polish, generator and shrink-tree
allocation optimizations (1.15x–1.62x speedups with all pinned draws and
shrink orders preserved), expanded tutorial and consumer smoke coverage, and
mutation-testing hardening. This is a minor bump with small breaking 0.x API
cleanups: `specify::SpecificationError` is now encapsulated behind
`.message()`, `footprint::FootprintsError` is renamed to `FootprintError`,
`generate::DEFAULT_MAX_BYTES` is renamed to `ARBITRARY_MAX_BYTES`,
`shrink::Product` and `generate::Tuple` are sealed, and `search::Failure`'s
struct variants (`Panic`, `Crash`, `Timeout`) are `#[non_exhaustive]`.

- Mutation-testing hardening (`cargo-mutants` via `tools/mutate.py` across
  453 mutants in `budget`, `cardinality`, `stream`, `shrink`, and `search`):
  removed dead negative-exponent branch in `Cardinality`'s `Display` and
  added unit tests killing survivors in `TimeBudget`, `Cardinality`,
  `Stream`, `shrink::floating`, `Failure::Display`, `Coverage::eq`,
  `cover`/`label`, `HookGuard`, and `shrink_from`.
- Generator and shrink-tree allocation optimizations (preserving all pinned
  draw transcripts and shrink orders): zero-allocation `Stream::empty()`
  with short-circuiting combinators, shared `Rc` mappers/predicates in
  `Generator::map`/`filter`/collection builders, direct `shrink::string`
  without `unfold` indirection, leaf fast-paths in `shrink::integer`/
  `sequence`/tuple products, and pre-allocated vector/string buffers.
- Documentation and consumer smoke coverage for `0.6.0`+ features:
  - Added async laws (`#[prop] async fn`, `runner = expr`, `async_prop`,
    `async_prop_with`, `block_on`) and optional ecosystem features
    (`rand_core`, `arbitrary`, `jiff`, `chrono`) to `minigun::tutorial`
    and removed the stale change-selection note in `running.md`.
  - Extended `tools/smoke/` to exercise `#[prop] async fn` and all four
    optional features under `clippy::pedantic`.
- 1.0.0 public API readiness polish:
  - Encapsulated `specify::SpecificationError` behind `.message()` (matching
    every other error type in the crate).
  - Sealed `shrink::Product` and `generate::Tuple` (matching `Integer` and
    `Float`).
  - Marked `search::Failure`'s struct variants (`Panic`, `Crash`, `Timeout`)
    `#[non_exhaustive]` and implemented `fmt::Display` for `Failure`.
  - Fixed `search::Coverage`'s `PartialEq`/`Eq` implementation to handle NaN
    reflexively, implemented `Eq` + `Ord` on `Cardinality`, implemented
    `Default` and owned `IntoIterator` on `Stream`, and guarded
    `Search::evaluations()` / `Outcome::evaluations()` with `saturating_sub`.
  - Renamed `footprint::FootprintsError` to `footprint::FootprintError`,
    re-exported `Changes` from `minigun::changes`, renamed
    `generate::DEFAULT_MAX_BYTES` to `generate::ARBITRARY_MAX_BYTES`, added
    `#[must_use]` on core constructors (`prop`, `async_prop`,
    `async_prop_with`, `neg`, `conj`, `combine`, `Generator::new`,
    `shrink::tuple`, `shrink::product`), and enabled `docs.rs` feature
    badges (`doc_cfg`).
- `#[prop("...")]` now supports `async fn` laws (including borrowed `&str`,
  `&[T]`, and `&T` parameters and named-argument counterexample rendering),
  driving them with `minigun::block_on` by default or a caller-supplied
  executor via `runner = expr`.

## 0.6.0 (2026-12-08)

Change-based test selection (`-f`/`--footprints`, `--since`, `--changed`),
runtime-agnostic async laws (`block_on`, `async_prop`, `async_prop_with`),
optional ecosystem Cargo features (`rand_core`, `arbitrary`, `jiff`,
`chrono`; all off by default so the core crate stays std-only with zero
extra runtime dependencies), a deadline attempt floor
(`budget::MINIMUM_BASELINE = 10`) preventing late-property starvation, and
standalone microbenchmark (`tools/bench/`) and mutation-testing
(`tools/mutate.py`) harnesses. This is a minor bump: new public modules
(`footprint`, `changes`), async helpers, and opt-in features are additive,
and nothing public was removed.

- Repeatable microbenchmarks (`tools/bench/`) and mutation testing harness
  (`tools/mutate.py`):
  - `tools/bench/` is a standalone std-only Rust benchmark crate covering
    `rng`, `draw`, `shrink`, `attempts`, and `stateful` families, printing
    median rates and latencies and optionally persisting JSON results to
    `--out DIR` outside the repository.
  - `tools/mutate.py` drives `cargo-mutants` against `tests/self` (or
    `--suite lib` / `--suite process`), enforcing via Cargo's
    `--config target.<triple>.runner=[...]` array that a mutant survives
    only when BOTH the process exits 0 AND its JSON report records
    `overall_success == true`, `total_failed == 0`, and
    `total_passed == total_tests` matching the unmutated baseline count.
- Runtime-agnostic async laws and optional ecosystem Cargo features
  (`default = []`, keeping the core crate std-only with zero extra
  runtime dependencies):
  - `async_prop`, `async_prop_with`, and `block_on` (std-only,
    `#![forbid(unsafe_code)]`, thread-park executor) in `minigun::specify`
    and re-exported at the crate root, so async laws work out of the box
    or with any runtime's `block_on` (`Tokio`, `smol`, etc.).
  - `feature = "rand_core"`: implements `rand_core::TryRng` (and
    therefore `rand_core::Rng`) and `rand_core::SeedableRng` for
    `minigun::Rng` (mapping an all-zero 256-bit seed through `Rng::seed(0)`
    so xoshiro256** never starts at its zero fixed point).
  - `feature = "arbitrary"`: `generate::from_arbitrary`,
    `generate::from_arbitrary_bytes`, and `generate::DEFAULT_MAX_BYTES`,
    turning any `arbitrary::Arbitrary` type into a reproducible,
    shrinking `Generator<T>`.
  - `feature = "jiff"`: `generate::jiff::{dates, datetimes, timestamps}`
    at full nanosecond resolution and `Generate` impls for
    `jiff::civil::Date`, `jiff::civil::DateTime`, and `jiff::Timestamp`.
  - `feature = "chrono"`: `generate::chrono::{dates, datetimes, utc_datetimes}`
    at full nanosecond resolution and `Generate` impls for
    `chrono::NaiveDate`, `chrono::NaiveDateTime`, and `chrono::DateTime<Utc>`.
- Change-based selection (`--footprints FILE` / `-f FILE`, `--since REF`,
  `--changed PATH`), backed by `minigun::footprint` and `minigun::changes`:
  - Records per-property covered project files via process mode and
    `-C instrument-coverage` using toolchain-matched `llvm-profdata` and
    `llvm-cov` (`rustup component add llvm-tools`), with pure-Rust
    SHA-256 content digests and atomic JSON file persistence.
  - Uses a std-only Rust skeleton digest (`changes::skeleton_digest`) to
    distinguish runtime `fn`-body edits from non-body edits (`const`,
    `static`, `const fn`, signatures, `macro_rules!`, proc-macros) and
    non-`.rs` files (`Cargo.toml`, `build.rs`), conservatively running
    every property on non-body edits.
  - Supports read-only selection on normal (uninstrumented) builds when
    `--since` or `--changed` is passed, while failing loudly when
    recording footprints without `-C instrument-coverage` or `llvm-tools`.
  - Populates `config.changes` in the v3.0 JSON report and prints the
    selection summary in rich and quiet reports.
- A search cut short by its deadline now runs at least
  `budget::MINIMUM_BASELINE` (10) non-discarded evaluations (bounded by
  `max_attempts`), instead of stopping after 1, so properties started
  late after a slow property or machine load are not starved.
  `minigun-py` makes the same change.

## 0.5.0 (2026-12-08)

Opt-in process mode for `minigun::main!` targets (`--worker-mode
processes`, `--attempt-timeout SECONDS`, and `processes = true` /
`attempt_timeout = SECONDS` in `main!`), catching and shrinking
process-ending crashes (`abort`, stack overflow, `exit`, FFI segfaults)
and per-attempt hangs in `O(1)` per shrink respawn while isolating
process-global state and capturing law output. This is a minor bump:
`search::Failure` is `#[non_exhaustive]` and gains `Crash` and
`Timeout` variants, `minigun::main!` accepts optional `processes` and
`attempt_timeout` keys, and nothing public was removed.

- Opt-in process mode for `minigun::main!` targets (`--worker-mode
  threads|processes`, `--attempt-timeout SECONDS`, and optional
  `processes = true` / `attempt_timeout = SECONDS` in `main!`, backed by
  `run::MainOptions` and `run::main_with_options`, keeping `run::main`
  and `run::main_with` unchanged):
  - Evaluates each property in a freshly spawned worker copy of the test
    binary over std-only unsafe-free IPC (private `0700` Unix domain
    sockets on Unix with `/tmp` fallback under the macOS `sun_path`
    limit; loopback TCP with `TCP_NODELAY` on Windows; `stdin` 128-bit
    auth token handshake, no environment variables).
  - Catches, classifies and shrinks process-ending failures (`abort`,
    stack overflow, `exit`, FFI segfaults) and per-attempt timeouts in
    `O(1)` per shrink respawn by restoring the failing draw's 256-bit
    `Rng` state, and recovers in-process non-crash shrinking when a
    shrink candidate crashes or hangs.
  - Adds `Failure::Crash { signal, code }` and
    `Failure::Timeout { limit }` variants on `search::Failure`, with
    `same_kind` matching crashes by signal and exit code and timeouts
    with each other, and report formatting for Unix signals, Windows
    `NTSTATUS` crash codes and sub-second timeouts.
  - Captures worker `stdout` and `stderr`, suppresses them on pass (even
    under `--nocapture`), and displays a 16 KiB UTF-8-boundary tail on
    failure/error in the rich and quiet reports only (v3.0 JSON schema
    unchanged).
  - Tracks temporary filesystem fixtures immediately after directory
    creation so crashed or timed-out workers leak no temporary
    directories.
  - `--worker-mode threads` overrides `processes = true` cleanly for
    debugging; `--attempt-timeout` is strictly opt-in and refused without
    process mode or with `--examples`.

## 0.4.0 (2026-12-08)

Filesystem fixtures (`minigun::fixture`), module-file checking for
regressions directories (`regressions::check_modules`), and `Step::run`
for stepping through a stateful program by hand. This is a minor bump:
a regressions directory holding a `.json` file named after no module the
target declares now fails the run before any property runs, so each test
target needs its own regressions directory and `check_with`'s files
belong outside it. Nothing public was removed.

- The `fixture` module, minigun-py's filesystem fixtures: `ROOT`
  (`.minigun`), `temporary_path` / `temporary_path_from`,
  `permanent_path` / `permanent_path_from`, `scope`, `cleanup_temporary`,
  and thread-local `root` / `with_root`. Temporary directories are
  scoped per run (`main!`, including worker threads under `--jobs`,
  `--examples`, `--list-modules`, and `check` / `check_with` per
  `#[test]` thread) and removed when the run ends, read-only files and
  directories included; random directory names are drawn with std alone
  and never touch the draws' `Rng`. The tutorial gains its "Filesystem
  fixtures" section and example.

- A regressions directory holding the file of a module the run does not
  define, such as a module renamed or removed, fails the run before any
  property runs, as an entry of an undefined property already did: its
  counterexamples would otherwise never be replayed again. Every module
  of the target counts, run or not, so a directory shared by targets
  with other modules now fails: give each target its own, as the docs
  advised, and keep `check_with`'s files out of it (the docs' examples
  put them in `tests/regressions/` until now; they use
  `tests/spec_regressions.json`). `regressions::check_modules` is the
  check. minigun-py makes the same change.

- `Step::run` runs one step of a program and checks its postcondition,
  giving a `Rejected` with the result's text when it fails, so a loop of
  your own over `Program::steps` can check more between steps, such as
  an invariant of the system. `Program::models` no longer needs the
  model to implement `Debug`.

## 0.3.0 (2026-12-08)

Stateful testing, as minigun-py's: a machine of commands over a model,
programs whose every step meets its precondition, shrinking by removing
steps and then shrinking arguments, and `Program::run` naming the first
step the model rejects. Every phase of the plan's port of minigun-py is
now released; the deferred items stay in PLAN. Nothing public was
removed or changed.

- The `stateful` module, minigun-py's stateful testing: `command(name,
  arguments, run)` with `precondition`, `next_state`, `postcondition`
  and `arguments_in`, `machine(initial).command(..)`, `programs(&machine,
  max_steps)` drawing programs whose every step meets its precondition,
  and `Program::run`, which returns a `ModelMismatch` naming the first
  step whose precondition or postcondition fails. A failing program
  shrinks by removing steps, largest chunks first, then by shrinking
  each step's arguments, keeping only programs that could have run.
  `command_in` takes the arguments' generator as a function of the
  model. `Program::steps` and `models`, `Step::name` and `arguments`,
  `Machine::initial` and `names`, and `DEFAULT_MAX_STEPS` (minigun-py's
  default bound) expose what tests of programs need; `Command::step`
  and `Program::new` make a program by hand. The tutorial's state
  machines section tests a key-value store with it.

## 0.2.0 (2026-12-07)

Regressions files, as minigun-py's: failing draws recorded per module
and replayed before each property's own attempts, stale entries failing
their property, with `-r`/`--regressions DIR`, `main!`'s optional
`regressions = "DIR"`, and `check_with` with `CheckOptions` for a file
per specification. Stateful testing comes next (0.3.0). Nothing public
was removed or changed; the new fields are on non-exhaustive types.

- The `regressions` module, minigun-py's regressions files: JSON with
  the format tag `minigun-regressions` and version 2, each entry a
  property's description, the seed and attempt that drew a failure, the
  text of what the attempt drew (to find a stale entry) and, for
  reading, the shrunk arguments and the failure's text. `load` reads a
  file strictly, with minigun-py's messages (JSON syntax errors are
  worded differently); `record` adds an entry once per draw, writing
  the file whole through a temporary file; `check_properties` refuses
  entries of properties a specification does not define. `record` holds
  a process-wide lock and writes through a temporary file named for the
  process, so threads recording into one file keep each other's
  entries.
- Replays of recorded draws, as minigun-py's: `specify::Recorded` (a
  run's seed, an attempt index and the text of what it drew) and
  `specify::evaluate_recorded`, which draws each recorded attempt again
  and replays it before the property's own attempts. A replay that
  still fails is the counterexample, shrunk and marked with the recorded
  seed (`CounterExample::seed`), and no attempt is made; replays are
  not attempts, and their labels are not counted (`Search::replayed`,
  `Outcome::replayed`). A recorded draw whose attempt now draws
  arguments with other `Debug` text (maps and sets compared whatever
  their order) is stale (`Outcome::stale`): it is not replayed, and the
  property fails, naming it. `Observer::recorded` gives `evaluate` the
  draws to replay, none by default.
- `-r`/`--regressions DIR`, as minigun-py's: each module's recorded
  counterexamples in `DIR/<module>.json` are replayed before its
  properties' own attempts, and the counterexample of every new failure
  is recorded there, drawn again on the main thread. Files are read and
  checked against every property of the modules run before any runs: an
  unreadable file or an entry of an undefined property fails the run.
  The reports say where a failure was recorded ("Recorded in"), how many
  draws a property replayed, and that a counterexample replays a
  recorded failure; the JSON report fills `replayed`, `stale`,
  `recorded` and a counterexample's `seed`. A file that cannot be
  written is reported as an error before the verdict. `--examples` refuses
  `--regressions`. `main!` takes an optional `regressions = "DIR"`
  between the budget and the modules (`run::main_with`), so a plain
  `cargo test`, or a runner that does not pass your flags on, such as
  cargo-nextest, replays recorded failures; `--regressions` overrides
  it. The tutorial's section on running tests explains
  regressions files: what an entry holds, why it replays exactly, and
  when it goes stale.
- `check_with(spec, &CheckOptions)`, as minigun-py's `check` takes its
  options: `CheckOptions` (non-exhaustive, built with `new()` and the
  setters `seed`, `verbose` and `regressions`) gives a seed, shrink
  paths in the failures, and a regressions file replayed first and
  recorded in (`RECORDED [check] desc in FILE`), one file per
  specification; a failed check with a file names it in the call that
  reproduces it. `check` and `check_with_seed` are unchanged.

## 0.1.0 (2026-12-07)

The core, the runner and the docs: minigun-py's runner (rich, quiet and
JSON reports, worker threads with `--jobs`, shrink paths with
`--verbose`, `--examples`), `label` and `cover`, counterexamples by
parameter name, laid out as minigun-py's, and the tutorial as the
module `minigun::tutorial`. Regressions files come next (0.2.0), then
stateful testing (0.3.0).

Breaking changes from 0.0.2:

- `Allowance`, `Outcome`, `CounterExample`, `Search`, `Failure` and the
  other plain-data types are `#[non_exhaustive]`: an `Observer` builds
  its allowance with `Allowance::new(n)`, and a `match` on `Failure`
  needs a `_` arm.
- Laws run on worker threads, not the harness's main thread, with the
  2 MiB stack of a libtest thread unless `RUST_MIN_STACK` sets another,
  and a module's `spec()` is called once per worker, so it must build
  the same specification each time.
- The runner's output is minigun-py's rich report by default: the
  `minigun: seed ...` line is gone (the seed is in the header panel),
  and `Reproduce with: --seed S` is in the verdict panel. The last line
  is still `Tests: PASS` or `Tests: FAIL`; `-o quiet` prints only the
  verdict and the failures.
- A duplicate property description fails the run before its header.

- `label(name)` and `cover(fraction, condition, name)`, as minigun-py's.
  A property's outcome counts, per label, the tested attempts that gave
  it (not discards, not shrunk candidates), in `Outcome::labels`. A
  requirement made with `cover` (in `Outcome::coverage`) fails a
  property that found no counterexample when the upper bound of the
  Wilson score interval at `specify::COVERAGE_Z` (6) lies below it. The
  runner and `check` print each labelled property's distribution
  (`report::format_distribution`), most frequent label first.
- A counterexample of a `#[prop]` property shows its arguments by
  parameter name, as `name = value` lines, as minigun-py's
  `format_arguments`: `CounterExample::arguments` and, for each shrink
  step, `path_arguments` hold `search::Argument`s (the name, the
  one-line `Debug` text, and the multi-line text past 72 characters).
  A wildcard parameter is named `_` and its position, so names are
  unique. A property written with `prop()` has no names and shows its
  argument as one value. `report::format_arguments` writes them.
- Reports, chosen with `-o`/`--output rich|quiet|json` as in minigun-py,
  in the new `report` module (with `report::describe_outcome` and
  `report::reproduce_flags`; `format_arguments` and
  `format_distribution` moved there from `run`). `rich`, the default,
  is minigun-py's rich report, drawn with rounded box characters and
  ANSI colours and no colour crate: a header panel (budget and seed,
  replacing the `minigun: seed ...` line) and the table of properties
  with their domain sizes and attempt limits, a progress line per
  property (`Running:`, then `PASS` or `FAIL` with attempts, discards
  and duration, out of the attempt limit when it stopped short), each
  counterexample in a panel as it is found, each failure in a panel
  with the flags that reproduce it (`--seed S --modules=M --select=D`,
  quoted for a POSIX shell, as minigun-py's `reproduce_flags`), a line
  per module, the summary table and the verdict panel, with the run
  time against the budget, the properties that stopped short and, on
  failure, the run's seed. The last line is still `Tests: PASS` or
  `Tests: FAIL`, now always last: `Reproduce with: --seed S` moved into
  the verdict panel. Uncoloured, it has the layout and text of
  minigun-py's (a golden test compares them), at the width `COLUMNS`
  gives or 80. `quiet` prints the verdict, then each failure with its
  reproduce flags. `json` prints one document with minigun-py's schema
  (version 3.0), formatted as Python's `json.dumps(..., indent=2)`:
  labels and coverage as objects, coverage in first-made order,
  arguments keyed by parameter name (`_0` for a property that does not
  name them). Its timestamp is in UTC with an offset (`+00:00`), where
  minigun-py writes a local time without one, so Python compares the
  two only after making them alike. A broken module is a failing entry
  without tests, reported on stderr under `quiet` and `json`, so stdout
  holds their report alone; `--ignored` writes an empty report.
  Counterexamples are announced as they are found: on stdout in the rich
  report, on stderr in the others and in `check`.
- `--color auto|always|never` colours the rich report: `auto`, the
  default, when stdout is a terminal and `NO_COLOR` is unset or empty.
- The harness's selection flags, named as minigun-py's:
  `-m`/`--modules NAME` and `-k`/`--select PATTERN`, each taking one
  value and repeatable (minigun-py's take several), and
  `-l`/`--list-modules`. A positional filter, as `cargo test <filter>`
  passes it, is a `--select` pattern; options end at `--`. An unknown
  module, or a pattern matching no property, fails the run before it
  starts; an empty pattern is refused.
- The libtest flags cargo, CI and cargo-nextest pass are accepted:
  `--skip FILTER` leaves properties out; `--list` lists the whole run as
  the one test `minigun` (with `--format terse` or `-q`, and nothing
  with `--ignored`), so cargo-nextest runs it as one unit within its
  budget; `--exact` with that name selects the whole run.
  `--nocapture`, `--show-output`, `--include-ignored` and
  `--test-threads N` change nothing. `--format json` and
  `junit` are refused, so IntelliJ's test window gets an error.
  `--ignored` runs nothing, but still fails on a broken module.
- `-v`/`--version` prints `Minigun X.Y.Z`, as minigun-py's, and exits.
- Breaking: the public plain-data types (`Outcome`, `CounterExample`,
  `Argument`, `Example`, `Coverage`, `Search`, `Allowance`,
  `PropertyPlan`) are `#[non_exhaustive]`, so later releases can add
  fields, and `Failure` is, so they can add failure kinds. Code that
  built an `Allowance` field by field (in an `Observer`) uses
  `Allowance::new(n)`, with `with_deadline` and `with_shrink_deadline`;
  a `match` on `Failure` needs a `_` arm. `Outcome::new`,
  `Coverage::new` and `PropertyPlan::new` build the others.
- The runner's internals that are public for tools built on minigun
  (`budget::{plan, share, TimeBudget, PropertyPlan}`,
  `specify::{leaves, combine, select, check_unique, property_rng,
  coverage_shortfalls, evaluate_property}`,
  `search::find_counter_example`) say they may change in any 0.x
  release.
- The README's example passes clippy (its `a + b == b + a` tripped the
  deny-by-default `eq_op` lint), and CI checks it from a crate of its
  own (`tools/smoke/`) with the libtest flags cargo passes. The release
  workflow passes the crates.io token in `CARGO_REGISTRY_TOKEN`, and
  refuses a tag on a commit that is not on `main`.
- The harness accepts `--no-capture`, as libtest's help now spells
  `--nocapture`, and a filter matching no property says how to run one
  target (`--lib`, `--test NAME`), since `cargo test <filter>` passes it
  to every target.
- `check` and `check_with_seed` report their failure at the caller's
  line, and a panic outside the laws (a generator's) prints the seed to
  reproduce it before it passes through.
- The `tutorial` module: minigun-py's tutorial, ported to this crate,
  from the introduction to running specifications programmatically.
  Each example compiles as a doctest (the complete programs run there)
  and its specification is evaluated by the self-tests. Filesystem fixtures and the `minigun.stateful` part of
  Modeling are left out, as this version has neither; so are dates.
- A long argument is laid out as minigun-py's `pprint` lays it out at
  width 72, rather than as `{:#?}`: a bracket breaks only when it does not
  fit, its items one per line after it, so a list of 20 pairs takes 20
  lines, not 82. A long string stays on one line, and so does `Debug`
  text that does not read as balanced brackets or nests them more than
  200 deep.
- `--verbose` shows each failure's shrink path, as minigun-py's:
  the arguments first found, then at each accepted shrink step the
  arguments it changed (`report::describe_path`), in a panel of the rich
  report and indented in the quiet one; the JSON report writes each
  counterexample's `path`, every step's arguments. `check` shows no
  shrink paths yet.
- `-e`/`--examples COUNT` shows the arguments of each selected
  property's first COUNT attempts with the seed, the ones a run tests
  it with, without evaluating any law, as minigun-py's: text, or a JSON
  document under `-o json`. It refuses `--time-budget`, `--jobs` and
  `--verbose`. `specify::first_arguments` returns the same arguments as
  text (`specify::Example`). The JSON report writes the arguments of a
  property without parameters as an empty object, as minigun-py's.
- `-j`/`--jobs N|auto` evaluates N properties at once (`auto`: one per
  CPU), as minigun-py's. The time budget is worker time, the run still
  ending when it runs out. Reports keep the order of a sequential run.
  Every run now evaluates its properties on worker threads (one by
  default), each building a module's specification by calling its
  `spec()` the first time it needs it, so a `spec()` must build the same
  specification each time; a worker thread has the 2 MiB stack of a
  libtest test thread, unless `RUST_MIN_STACK` sets another. With more
  than one job, what laws print themselves interleaves with the report
  in no fixed order. A module whose `spec()` panics on a worker, or
  lacks a property there, fails that property with an error, where
  minigun-py stops the run.
- A duplicate description now fails the run before its header is
  printed, like the other errors that stop a run; broken modules are
  reported before such errors.

## 0.0.2 (2026-12-07)

The generators, and the first release of `minigun-macros`: `#[prop]`
and `#[derive(Generate)]`.

- `ints::<T>()` for every integer type: `u8` and `i8` uniformly; wider
  types draw a boundary value (`0`, `1`, `-1`, `MIN`, `MAX`) with
  probability 10% and otherwise minigun-py's `ints` tiers, shrinking
  toward zero.
- `nonzero_int_range` for every integer type, as minigun-py's.
- `floats`, `float_range` and `uniform_float_range` for `f32` and `f64`
  (the sealed `Float` trait), with minigun-py's draw procedures:
  `float_range` draws the bounds, zero and tiny magnitudes down to the
  smallest subnormal often (minigun-py's `edges`), `uniform_float_range`
  draws uniformly. Their exponentials use an in-crate `exp2`, so draws
  are the same on every platform.
- `shrink::floating`, minigun-py's float shrink order, matched bit for
  bit for `f64`; `f32` halves in `f32`, to its own precision.
- `strings(alphabet)` and `bounded_strings`, minigun-py's draws and
  string shrink order (`shrink::string`: removals by character, never
  splitting one); `PRINTABLE` (Python's `string.printable`) and
  `DEFAULT_ALPHABET`, which adds ten characters of two to four bytes.
- `chars(alphabet)`; `char_range`, which skips surrogates.
- `options` (minigun-py's `optional`), `results`, `boxes`, `arrays` and
  `vec_deques`/`bounded_vec_deques`.
- `btree_maps`, `hash_maps`, `btree_sets`, `hash_sets` and their
  `bounded_` forms, drawn and shrunk as sequences of entries or elements,
  as minigun-py's dicts and sets.
- `one_of`, `subset_of` (subsets in slice order), `choice`,
  `weighted_choice`, `lazy` (recursive generators), `rngs`, `interleave`
  (minigun-py's shrinks toward fewer switches) and `examples(gen, n,
  seed)`.
- Fixed-shape collections, shrinking round-robin as minigun-py's `map`
  (`shrink::braid`): `map_vec` and `vec_push` (minigun-py's `map_list`
  and `list_append`), `map_btree_map`/`map_hash_map` and
  `btree_map_insert`/`hash_map_insert` (`map_dict`, `dict_insert`),
  `map_btree_set`/`map_hash_set` and `btree_set_insert`/`hash_set_insert`
  (`map_set`, `set_add`). The fixed-key maps refuse duplicate keys.
- The `Generate` trait, a type's default generator (minigun-py's
  `infer`), for `bool`, the integers, `f32`, `f64`, `char` and `String`
  (from `DEFAULT_ALPHABET`), `()`, `Rng`, `Option`, `Result`, `Box`,
  arrays, `Vec`, `VecDeque`, the std maps and sets, and tuples of one to
  twelve (hash maps and sets with any default-constructible hasher);
  re-exported at the crate root.
- The generator-program model, a port of minigun-py's
  `tests/_support.py`: programs over every generator and combinator, at
  representative types, interpreted into
  generators of a dynamic value with a membership denotation, and the
  universal laws over them (shrinks stay in the domain, sampling is a
  function of the seed, finite cardinalities bound the values drawn,
  greedy shrinking terminates, cardinality arithmetic, `examples`).
- `#[prop("desc")]`, from the new `minigun-macros` crate, re-exported as
  `minigun::prop` beside the `prop` function: a law written as a function
  of its arguments becomes a function returning a `Spec`. Parameters draw
  from their types' `Generate` generators or from named generators
  (`xs = vecs(..)`); `attempts = n` declares attempts; `&str`, `&[T]`
  and `&T` parameters draw owned values and pass borrows. Unsupported
  functions and unknown or repeated names are compile errors.
- `#[derive(Generate)]` for structs and enums, re-exported as
  `minigun::Generate` beside the trait: a struct draws its fields as a
  tuple, an enum a variant by `choice` (or `weighted_choice`, with
  `#[generate(weight = n)]` on variants), and `#[generate(with = expr)]`
  names a field's generator. A type that contains itself gets a finite
  generator that refers to itself; other types keep their exact
  cardinality. `Generate` for `PhantomData`.
- A type without a default generator is reported as such, with what to
  do about it (`diagnostic::on_unimplemented` on `Generate`), and a
  named generator of the wrong type is reported at the generator.
  trybuild cases pin the macros' compile errors.
- `minigun` depends on `minigun-macros` at the exact same version; the
  release workflow publishes both, `minigun-macros` first.

## 0.0.1 (2026-12-06)

The first end-to-end version of `minigun`.

- The repository is a Cargo workspace of `minigun` and `minigun-macros`
  (edition 2024, Rust 1.88 or later), licensed MIT OR Apache-2.0.
  `minigun-macros` is empty and stays unpublished until it has macros.
- `Rng`, the random source: xoshiro256** seeded through SplitMix64, with
  `Rng::for_property(seed, desc)` mixing the run seed and a property's
  description by a stable in-crate hash, `fork`, and draws of booleans,
  integers of every width in a closed range (unbiased, with no overflow
  at `MIN`/`MAX` or for 128-bit types), floats in a closed range,
  `probability`, `choice` and `weighted_choice`. Golden tests pin the
  draws.
- The sealed `Integer` trait over the primitive integer types, mapping
  each into an order-preserving `u128` offset space.
- `Stream`, a lazy, re-traversable stream, with `map`, `filter`,
  `prepend`, `append`, `concat`, `braid` and `unfold`.
- `Cardinality`, the saturating size of a generator domain, rendered as
  minigun-py renders it.
- Shrinking: `Dissection`, `singleton`, `prepend`, `append`, `filter`,
  `unfold` over trimmers, `chunk_removals`, `boolean`, `integer` (a
  bisection toward a target for every integer width, with no overflow at
  `MIN`/`MAX`) and the round-robin `product` of up to twelve
  dissections, in minigun-py's shrink orders.
- `shrink::sequence` and `shrink::tuple`: minigun-py's sequence order
  for vectors (chunk removals, then elements in order) and tuples.
- Generators: `Generator` with `map`, `filter`, `bind` and
  `with_cardinality`; `constant`, `bools`, `int_range` for every integer
  type, `vecs`, `bounded_vecs` and `tuples` of up to twelve generators,
  with minigun-py's cardinalities.
- The counterexample search: laws return a `Verdict` (`bool`, `()` or
  `Result<(), E>`), and a panic is a failure, captured by a chained panic
  hook that prints nothing while a law runs. `assume` and `discard`
  reject arguments. Shrinking keeps the kind of `Failure` (false, `Err`,
  or a panic at the same location), stops at a shrink deadline, and
  keeps the shrink path; attempts continue past their deadline until the
  law has been evaluated once.
- Specifications: `prop`, `Prop::attempts`, `conj!`, `neg`, `collect`,
  `leaves`, `combine`, `select`, duplicate descriptions rejected, and
  `evaluate` (every property, no short-circuit) reporting an `Outcome`
  per property, with minigun-py's discard ratio (0.9).
- The time budget: minigun-py's attempt policy and constants and its
  `TimeBudget` of equal shares per property.
- A build with `panic = "abort"` is refused at compile time.
- The harness: `minigun::main!(time_budget = .., modules = [..])` builds
  a test binary's `main` (a `[[test]]` target with `harness = false`)
  that accepts `--time-budget`/`-t` and `--seed`/`-s`, prints a run
  header with the seed, `FOUND`, `FAIL` and `BROKEN` lines and a
  `Tests: PASS`/`Tests: FAIL` verdict with the seed to reproduce. It
  exits 0 when the tests pass, 1 when they fail and 2 on a bad argument. A module whose `spec()` panics is
  reported as broken and fails the run.
- `minigun::check(spec)` and `check_with_seed(spec, seed)` run a spec
  inside an ordinary `#[test]` and panic naming the seed on failure.
- minigun tests itself through its own harness
  (`cargo test -p minigun --test self`), with modules `rng`, `stream`,
  `shrink`, `generate`, `search`, `specify` and `budget`.
