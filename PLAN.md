# Plan: minigun for Rust

Agreed with the maintainer on 2026-12-06. This is the plan for porting
[minigun-py](https://github.com/soren-n/minigun-py) (at 7.2.0) to Rust, as
a library and test runner for Rust projects. Keep the status table current
as work lands, and record a decision here when it changes.

## Status

| Phase | Content                  | Release | Status            |
|-------|--------------------------|---------|-------------------|
| 0     | Repository reset         |         | Done (2026-12-06) |
| 1     | First end-to-end version | 0.0.1   | Done (2026-12-06) |
| 2     | Generators               |         | Done (2026-12-07) |
| 3     | Macros                   | 0.0.2   | Done (2026-12-07) |
| 4     | Runner parity            |         | Done (2026-12-07) |
| 5     | Docs, CI                 | 0.1.0   | Done (2026-12-07) |
| 6     | Debugging aids           | 0.2.0   | Done (2026-12-07) |
| 7     | Stateful testing         | 0.3.0   | Done (2026-12-08) |
| 8     | Module files, fixtures   | 0.4.0   | Done (2026-12-08) |
| 9     | Process mode             | 0.5.0   | Done (2026-12-08) |
| 10    | Change selection, features, tools | 0.6.0   | Done (2026-12-08) |
| 11    | Async #[prop], API polish, perf, mutants | 0.7.0 | Done (2026-12-09) |

## Goals

A pure-Rust property-based testing library and runner with minigun's
model:

- integrated shrinking over lazy rose trees, with shrinkers that bisect to
  the exact boundary of a failing region;
- a spec algebra (`conj`, `neg`) in which every property is evaluated and
  reported;
- reproducibility from the run seed, the property description and the
  attempt index;
- a run-wide time budget divided into equal shares per property, with
  declared attempts honoured;
- `label` and `cover`, the coverage requirement checked with a Wilson
  bound;
- regressions files with staleness detection, stateful testing, JSON
  reports.

## Non-goals

- Draws identical to minigun-py. Regressions files belong to one language.
- A shared core or bindings between the two. A 2026-12-04 assessment in
  minigun-py found no case yet for moving its core to native code.
- Porting Python-specific machinery: `sys.monitoring` footprints, import
  planning, pickle round-trips, canonical `repr`.

## Decisions

1. **License: MIT OR Apache-2.0.** Test binaries are not distributed, so
   GPLv3 (minigun-py's license) would rarely bind anyone legally, but
   organizations' license allowlists (cargo-deny) reject GPL anywhere in a
   dependency tree. The dual license is the Rust norm and adds Apache's
   patent grant. The maintainer is the only human author of minigun-py,
   so relicensing the port was open.

2. **Entry point: a custom harness, plus `check()`.** minigun's distinctive
   features work at the level of a run (one seed, equal shares of one
   budget, one report, JSON output, regressions directories, `--jobs`),
   which needs one process to own the run; libtest does not allow that. A
   user declares a `[[test]]` target with `harness = false` whose `main`
   comes from `minigun::main!`, and `cargo test` runs it.
   - The budget is declared in `main!` and overridden by `--time-budget`,
     so plain `cargo test` works without flags and the budget is still
     explicit.
   - `#[prop] fn foo` expands to a function returning a `Spec`. A property
     left out of its module's `conj![...]`, or a module left out of
     `main!`, is unused code: rustc warns and clippy with `-D warnings`
     fails. minigun-py cannot detect either.
   - Cargo passes its test filter as a positional argument to every test
     binary; the harness treats it as a `--select` pattern. It accepts,
     explicitly, the libtest flags cargo, IDEs and CI pass (`--nocapture`,
     `--show-output`, `--test-threads N`, `-q`/`--quiet`, `--color`,
     `--format`, `--exact`, `--ignored`, `--include-ignored`, `--list`).
     Unknown flags remain errors.
   - cargo-nextest runs a `harness = false` binary only if it answers
     `--list --format terse` (and the same with `--ignored`) and
     `<name> --nocapture --exact`; a harness meant to run as one unit
     lists exactly one line. minigun lists the whole run as one test, so
     the shared budget holds under nextest too.
   - `minigun::check(spec)` evaluates a spec inside a `#[test]` with each
     property's declared or baseline attempts and no deadline. It prints
     the report as minigun-py's `check()` does, but panics on failure
     instead of returning a `bool`, so the `#[test]` fails. It belongs in
     an ordinary test target or a `#[cfg(test)]` module: inside a
     `harness = false` target, `#[test]` functions are never run.

3. **Parallelism: threads now, a process mode later.** Python uses
   processes because of the GIL. Rust does not need them for speed, and
   threads avoid an inter-process protocol, a worker launch path and
   worker-exit hangs. Each worker thread calls the modules' `spec()`
   functions itself, so generators can be `Rc`-based and user closures
   need not be `Send` or `Sync`; only `Outcome` (plain data, arguments
   rendered as text) crosses threads. Threads cannot survive a law that
   aborts the process (stack overflow, `abort`, a segfault in FFI code)
   or isolate process-global state; libtest has the same limits.
   Mitigations: `Outcome` stays serializable, so an opt-in process mode
   can be added without redesign. Revised in phase 4 (2026-12-07, the
   maintainer's choice): properties run on `jobs` long-lived worker
   threads (`minigun worker 1` and on), each building a module's
   specification once, instead of a thread per property named after its
   description. A thread per property rebuilt its module's `spec()` (and
   the per-thread derived generators) for every property: about 3.5 s of
   a 10 s budget in the self-tests, and runs overshooting the budget. A
   stack-overflow message now names the worker; with one job the rich
   report's flushed `Running:` line names the property.

4. **Parity with minigun-py: a shared model, separate APIs and
   schedules.** Kept identical: shrink orders and bisection, failure
   kinds, the budget and attempt policies and their constants, the
   coverage test, the discard ratio, CLI flag names (long and short), and
   the JSON report schema, so any tool reading one reads the other. Flags
   that cannot apply are dropped, not renamed: `-d`/`--test-dir` (modules
   are listed in `main!`); `-f`/`--footprints`, `--changed`, and `--since`
   were added in 0.6.0. APIs are idiomatic in
   each language, and features move across when they make sense. When a
   shared semantic changes in one, check the other.

5. **0.1.0 is core, runner and docs** (phases 0 to 5). Regressions files
   follow in 0.2.0, stateful testing in 0.3.0. The crate is usable as a
   git dependency from phase 1. If 0.1.0 should come sooner, parallel runs
   are the first thing to postpone.

6. **Tutorial: a rustdoc module.** Chapters are markdown files included
   into a `tutorial` module of the `minigun` crate (as clap does), hosted
   by docs.rs for every version. Their code blocks run as doctests, which
   gives the guarantee minigun-py's `tests/examples.py` gives. Not mdBook.

7. **Crate names: claimed with working releases, no placeholder.**
   `minigun` and `minigun-macros` were free on crates.io on 2026-12-06.
   `minigun` 0.0.1 is published once phase 1 works end to end;
   `minigun-macros` first when phase 3 gives it macros (in phase 1 it is
   empty and `minigun` does not depend on it). Each with the maintainer's
   go-ahead.

8. **Design defaults.** Accepted without discussion; revisit if they prove
   wrong.
   - **Failures.** A law returns anything implementing `Verdict`: `bool`,
     `()` or `Result<(), E: Debug>`. A panic is a failure, so `assert!`,
     `assert_eq!`, `unwrap` and arithmetic overflow work. Shrinking keeps
     the kind of failure: false, `Err`, or a panic at the same source
     location (stricter than minigun-py's exception type, and close to
     Hypothesis's interesting-origin rule). A chained panic hook records
     the location and message, and prints nothing while a law is being
     evaluated. `assume` and `discard` unwind with `resume_unwind`, which
     skips the hook. A build with `panic = "abort"` is refused with an
     error (`cfg(panic = "abort")`), since its failures cannot be caught.
   - **Arguments.** A law receives owned values cloned from the dissection
     head (`T: Clone + Debug + 'static`); the macro passes a reference
     instead for a parameter declared `&T`.
   - **Draws are pinned.** The random source is an in-crate xoshiro256**
     seeded through SplitMix64, and `(seed, desc)` is mixed by an in-crate
     stable hash. Never `rand::StdRng` (not reproducible across versions),
     `std::hash::DefaultHasher` (not stable across releases) or
     `RandomState` (random per process). Draws never follow `HashMap` or
     `HashSet` iteration order. Golden tests pin outputs; a change to
     draws is a breaking change, since it makes regressions files stale.
   - **Generators.** `Generator<T>` is one concrete type holding an
     `Rc<dyn Fn(&mut Rng) -> Option<Dissection<T>>>` and a cardinality, so
     signatures stay `fn tree() -> Generator<Tree>` and compile errors
     stay readable. Combinators are methods (`.map`, `.filter`, `.bind`),
     constructors free functions. Wide integer types draw small-value
     tiers plus boundary values (`0`, `1`, `-1`, `MIN`, `MAX`), which find
     overflow bugs because overflow checks are on in test builds; narrow
     types draw uniformly, so coverage counts hold. Decided in phase 2:
     `ints::<T>()` draws a boundary value with probability 10% and
     otherwise minigun-py's `ints` tiers; narrow means at most 256 values
     (`u8`, `i8`), since a 16-bit domain exceeds the attempt cap anyway.
     Both are Rust-only, not constants shared with minigun-py. Default
     strings mix in multi-byte UTF-8, to find byte-index slicing bugs:
     `strings` takes an alphabet, `DEFAULT_ALPHABET` is `PRINTABLE`
     plus ten multi-byte characters, and `Generate` for `String` and
     `char` (branch 3) draws from `DEFAULT_ALPHABET`.
     Maps and sets are drawn from sequences and shrink those sequences.
     minigun-py's `float_range(lo, hi, edges)` is two functions,
     `float_range` (edges) and `uniform_float_range`, since a bare `true`
     reads badly at a call site.
     The counterparts of `map_list`, `list_append`, `map_dict`,
     `dict_insert`, `map_set` and `set_add` are `map_vec`, `vec_push`,
     `map_btree_map`/`map_hash_map`, `btree_map_insert`/
     `hash_map_insert`, `map_btree_set`/`map_hash_set` and
     `btree_set_insert`/`hash_set_insert`, shrinking round-robin as
     minigun-py's `map`; `map_list`'s `ordered` flag is left out (map the
     vector to sort it). `examples` takes a concrete `u64` seed.
   - **Invalid arguments** to a generator or combinator panic at
     construction with a message naming the argument, documented under
     `# Panics` (minigun-py raises `ValueError` or `TypeError`). The
     harness reports a module whose `spec()` panics as broken and fails
     the run.
   - **Names.** Rust type names where the type differs (`vecs`,
     `hash_maps`, `btree_sets`, `options`); minigun-py names where the
     concept is the same (`int_range`, `float_range`, `strings`, `one_of`,
     `subset_of`, `choice`, `weighted_choice`, `interleave`). The
     `Generate` trait gives a type's default generator (minigun-py's
     `infer`).
   - **Dependencies.** `serde_json` without serde's derive in `minigun`;
     `syn`, `quote` and `proc-macro2` in `minigun-macros` only; a
     hand-written argument parser and ANSI output, no clap or color crate.
     Users compile all of it into their tests.
   - **Toolchain.** Edition 2024, `rust-version` 1.88 (checked in CI),
     clippy pedantic with warnings denied in CI, `forbid(unsafe_code)`,
     rustfmt width 80, `Cargo.lock` committed.

## Module map

| minigun-py                  | minigun-rs                  | Notes |
|-----------------------------|-----------------------------|-------|
| `arbitrary.py`              | `rng.rs`                    | `Rng`, `fork`, draws for every integer width (Lemire's unbiased method), floats, `choice`, `weighted_choice` |
| `stream.py`                 | `stream.rs`                 | `Stream<T>`: `Rc<dyn Fn() -> Box<dyn Iterator<Item = T>>>`, lazy and re-traversable |
| `shrink.py`                 | `shrink.rs`                 | Same orders; integer shrinking in offset space, so `MIN`, `MAX` and 128-bit types cannot overflow |
| `cardinality.py`            | `cardinality.rs`            | Saturating `f64` |
| `generate.py`               | `generate/`                 | Plus `char`, arrays, `Option`, `Result`, `Box`, std collections; `Generate` trait |
| `search.py`                 | `search.rs`                 | `Verdict`, panic capture, `assume`, thread-local label recorder |
| `specify.py`                | `specify.rs`                | `enum Spec { Prop, Neg, Conj }`, `prop()`, `conj!`, `neg`, `evaluate`, `Outcome` |
| `budget.py`                 | `budget.rs`                 | Same policy and constants |
| `reporter.py`               | `report/`                   | Plain, quiet, rich (ANSI), JSON with minigun-py's schema |
| `orchestrator.py`, `cli.py` | `run.rs`, `main!`           | An explicit module list instead of file discovery |
| `parallel.py`               | `parallel.rs`, `process/`, `wire.rs` | Threads by default; opt-in process mode (phase 9) |
| `regressions.py`            | `regressions.rs`            | `drawn` from `Debug` text (see open questions) |
| `canonical.py`              | none                        | `Debug` is deterministic apart from hash collections and user impls that print addresses |
| `stateful.py`               | `stateful.rs`               | API shape decided in phase 7 |
| `fixture.py`                | `fixture.rs`                | Temporary and permanent directories under `.minigun` |
| `footprint.py`, `changes.py`| `footprint.rs`, `changes.rs`| Per-property `-C instrument-coverage` footprints via process mode + git `--since` / `--changed` |

## API sketch

```toml
# Cargo.toml of a project under test
[dev-dependencies]
minigun = "0.1"

[[test]]
name = "props"
harness = false
```

```rust
// tests/props/main.rs
mod lists;
mod store;
minigun::main!(time_budget = 30, modules = [lists, store]);

// tests/props/lists.rs
use minigun::prelude::*;

// Generators inferred from the parameter types through `Generate`.
#[prop("length distributes over concatenation")]
fn len_concat(xs: Vec<i64>, ys: Vec<i64>) -> bool {
    [&xs[..], &ys[..]].concat().len() == xs.len() + ys.len()
}

// An explicit generator; a panic is a failure, shrunk at its location.
#[prop("sort is idempotent", xs = vecs(int_range(0u8, 9)))]
fn sort_idempotent(mut xs: Vec<u8>) {
    xs.sort();
    let once = xs.clone();
    xs.sort();
    assert_eq!(xs, once);
}

pub fn spec() -> Spec {
    conj![len_concat(), sort_idempotent()]
}

// Templates use the macro-free form.
pub fn round_trips(desc: &str, codec: Codec) -> Spec {
    prop(desc, strings(), move |s: String| {
        codec.decode(&codec.encode(&s)) == Ok(s)
    })
}
```

```rust
// Without the harness: in an ordinary test target (or a #[cfg(test)]
// module), not in the harness = false target, where #[test] never runs.
// Declared or baseline attempts, no deadline; panics on failure.
#[test]
fn reverse_is_involutive() {
    minigun::check(prop("reverse twice is identity", vecs(ints()), |xs| {
        let mut ys = xs.clone();
        ys.reverse();
        ys.reverse();
        ys == xs
    }));
}
```

```
cargo test --test props -- --time-budget 60 --seed 42 -k sort
cargo test sort          # cargo's filter becomes a --select pattern
```

## Layout

```
Cargo.toml             workspace: shared version, metadata and lints
minigun/               the library and runner
  src/
  tests/self/main.rs   self-test harness (harness = false): one module per
                       library module, plus algebra and examples
  tests/process.rs     process-mode integration harness (harness = false)
  tests/ui/            trybuild compile-error tests of the macros
minigun-macros/        #[prop], #[derive(Generate)] (phase 3)
PLAN.md  CLAUDE.md  CHANGELOG.md  README.md  LICENSE-MIT  LICENSE-APACHE
```

## Phases

### Phase 0: repository reset (done)

- A workspace of `minigun` and `minigun-macros`: shared version 0.0.0,
  edition 2024, `rust-version` 1.88, workspace lints.
- The 2023 stub removed (`src/main.rs`, the unused `bumpalo` dependency).
- `LICENSE-MIT` and `LICENSE-APACHE` (copies in both crate directories,
  so the packages carry them), README, CHANGELOG, rustfmt width 80,
  `.githooks/` (fmt at commit, clippy at push), CLAUDE.md, this plan.

### Phase 1: first end-to-end version (publish 0.0.1)

- `rng`: SplitMix64, xoshiro256**, `Rng::seed(u64)`,
  `Rng::for_property(seed, desc)`, `fork`; draws of `bool`, integers of
  every width in a closed range, `f64` in a closed range (spans that
  overflow are interpolated, as in minigun-py), `probability`, `choice`,
  `weighted_choice`. Golden tests.
- `stream`, `cardinality`.
- `shrink`: `Dissection`, `singleton`, `prepend`, `append`, `unfold`,
  `filter`, the round-robin product of tuples, `chunk_removals`,
  `boolean(value)`, a generic `integer(target, value)` (functions of the
  value rather than minigun-py's shrinker factories).
- `generate`, a first few: `Generator`, `map`, `filter`, `bind`,
  `constant`, `bools`, `int_range`, `vecs`, `bounded_vecs`, tuples.
- `search`: `Verdict`, panic capture, `assume` and `discard`; attempts
  with a deadline (they continue past it until the law has been
  evaluated once); shrinking with the same-failure rule and a shrink
  deadline; `on_found`; the shrink path.
- `specify`: `Spec`, `prop()`, `conj!`, `neg` (De Morgan over `Conj`),
  `collect`, `leaves`, `combine`, `select`, duplicate descriptions
  rejected, `evaluate` (every property, no short-circuit), `Outcome`, the
  discard ratio.
- `budget`: `attempt_limit`, `baseline_attempts`, `TimeBudget` (equal
  shares; declared attempts get no deadline; the shrink deadline is the
  end of the run).
- A minimal harness: `minigun::main!` (a `macro_rules!` macro, so no proc
  macro is needed yet) with `--time-budget`, `--seed`, plain output and
  the exit code; `check()`.
- The self-test harness `minigun/tests/self/` with modules `rng`,
  `stream`, `shrink`, `generate`, `search`, `specify` and `budget`.
- Done when `cargo test -p minigun --test self -- --time-budget 10`
  passes with, among others: an integer shrink bisects to the exact
  boundary within 2·log2 evaluations; a failing list shrinks to exactly
  `vec![0; k]`; equal seeds give equal draws; a panic shrinks only to a
  panic at the same location. Then `minigun` 0.0.1 is published, with the
  maintainer's go-ahead.

### Phase 2: generators

- Integers of every width with tiers and boundary values;
  `nonzero_int_range`; `f32` and `f64`; `float_range` with its bounds,
  zero and tiny magnitudes (`edges`); `char`; `strings` with alphabets;
  `bounded_strings`.
- `Option`, `Result`, `Box`, arrays `[T; N]`, `VecDeque`, `BTreeMap`,
  `HashMap`, `BTreeSet`, `HashSet`.
- `one_of`, `subset_of` (slice order), `choice`, `weighted_choice`,
  `options`, `lazy`, `with_cardinality`, `rngs`; counterparts of
  `map_list`, `list_append`, `map_dict`, `dict_insert`, `map_set` and
  `set_add`; `interleave`; `examples(gen, n, seed)`.
- The `Generate` trait for std types.
- A port of minigun-py's `tests/_support.py`: generator programs as an
  enum, interpreted into generators of a dynamic `Value`, with a `member`
  check, so universal laws (shrinks stay in the domain, determinism,
  cardinality bounds) cover every generator. Every new generator joins
  the model.

### Phase 3: macros

- `minigun-macros`, re-exported by `minigun`: `#[prop("desc")]` with named
  generator overrides (`xs = vecs(...)`) and `attempts = n`;
  `#[derive(Generate)]` for structs and enums (variant weights, field
  overrides, recursion tied by the derive itself; see the decision
  below).
- trybuild tests for the compile errors: a parameter type without
  `Generate`, an override naming no parameter. Done: they live in
  `minigun/tests/ui/` (the expansions need `minigun`, which would make
  `minigun-macros` dev-depend on it) and run on stable only in CI, since
  their expected output is the compiler's.
- `minigun` depends on `minigun-macros` at the exact version; the first
  `minigun-macros` release, with the maintainer's go-ahead.
- The self-tests move to the macro style. Done: every law is a `#[prop]`
  function with explicit generators, so the draws are unchanged;
  properties built from data inside a law or helper keep `prop()`.
- Decided in phase 3: `#[prop]` returns a `Spec`, marked `#[must_use]`,
  and keeps the function's other attributes, lint attributes moving to
  the law's body, where the expansion also allows clippy's
  `needless_pass_by_value` (laws take owned arguments by design). Several
  parameters are drawn and shrunk as a tuple; a single parameter is drawn
  alone; a law without parameters draws `()`. Arguments printed by name,
  as minigun-py does, came with the report work of phase 4
  (`CounterExample::arguments`). The description is a string literal;
  more than twelve parameters (the largest `tuples`) is a compile error.
  CI's
  packaging check and the release run `cargo publish --workspace`.
- Decided in phase 3: `#[derive(Generate)]` draws a struct's fields as
  a tuple (nested past twelve fields) and an enum's variant by `choice`,
  or by `weighted_choice` once any variant declares
  `#[generate(weight = n)]` (others weigh 1); `#[generate(with = expr)]`
  names a field's generator. A value shrinks within its variant, as
  `choice` shrinks. Every derived generator is built through
  `generate::derived`, which keeps one per type and thread (keyed by
  `TypeId`, so generic types too) and hands a type that asks for itself
  while being built a reference back: recursion needs no
  attribute or depth parameter, and non-recursive types keep their exact
  cardinality. The reference back looks the generator up at each draw,
  so no generator holds itself and none leaks. Weights must give fewer
  than one recursive child per value on average; a draw that grows
  without bound cannot be stopped by the budget. `PhantomData` has a `Generate` impl.

### Phase 4: runner parity

- `label` and `cover` (Wilson bound at z = 6); label distributions in
  reports.
- Flags, as in minigun-py: `-t`/`--time-budget`, `-s`/`--seed`,
  `-m`/`--modules`, `-k`/`--select` and the positional filter,
  `-o`/`--output rich|quiet|json`, `--verbose`,
  `-l`/`--list-modules`, `-e`/`--examples`, `-j`/`--jobs N|auto`; the
  libtest flags and the nextest listing.
- Reporters: rich (ANSI and live; respects `NO_COLOR` and non-terminals),
  quiet, JSON with minigun-py's schema, and the plain reporter `check()`
  uses (not an `--output` mode, as in minigun-py); reproduce flags on
  failures; counterexamples announced before shrinking.
- Thread-parallel evaluation, reported in sequential order, the budget
  counted as worker time. Done: `-j`/`--jobs N|auto`.
- `panic = "abort"` refused (done in phase 1, a compile error); worker
  threads instead of one named thread per property (see decision 3).
- Decided in phase 4: every run evaluates on worker threads, one by
  default, as libtest does (their stack is 2 MiB unless
  `RUST_MIN_STACK` says otherwise). The main thread hands out the
  allowances (`TimeBudget` with `jobs` workers, told when each
  property ends) and reports in sequential order, the head property
  live. A worker whose module's `spec()` panics, or lacks the property,
  fails that property with an error rather than stopping the run
  (minigun-py's run stops on a worker's failed loader). `auto` is
  `available_parallelism`, which respects affinity and quotas, where
  minigun-py's is `os.cpu_count()`. minigun-py refuses `--jobs`,
  `--time-budget`, `--verbose` and `--regressions` with `--examples`,
  and so does minigun-rs (see below).
  `--test-threads` still changes nothing: it is libtest's, and cargo
  passes it to every target.
- Decided in phase 4: the label recorder is per thread, installed by
  each search and restored after it, so a search run by a law keeps its
  labels apart; shrunk candidates' labels are not recorded. Coverage
  requirements keep the order they were first made (`Vec<Coverage>`),
  labels are a `BTreeMap`. The rich report and `check` print a
  `LABELS [module] desc (N tested)` block per labelled property, in
  minigun-py's distribution format. The JSON report writes `coverage`
  as an object in first-made order, as minigun-py's dict, and `labels`
  as an object.
- Decided in phase 4: the JSON report is written by hand, not with
  `serde_json` (which the dependency rules allow): it needs objects in
  insertion order (`serde_json`'s `preserve_order` brings `indexmap`)
  and Python's float text; the hand-written writer formats as
  `json.dumps(..., indent=2)` does, with no dependency (a golden test
  compares it with minigun-py's reporter on the same data; floats differ
  only in ties above about 1e12, which a report never holds). Fields
  minigun-py fills from regressions files and change selection
  (`replayed`, `stale`, `recorded`, `changes`, a counterexample's
  `seed`) are written empty until those land. A counterexample of a
  property that does not name its arguments has one, keyed `_0`;
  `exception` holds the failure's text (`panicked at ...: message`,
  `returned Err(...)`) where minigun-py writes `Type: message`. The
  timestamp is in UTC (`+00:00`), since std has no local time zone.
  minigun-py stops on a broken module; minigun-rs runs the rest and
  fails the run, writing the module as a failing entry without tests
  (`config.modules` keeps the declared order) and its message on stderr
  under `quiet` and `json`. Smaller differences: `labels` are written
  sorted (minigun-py's in first-seen order), `coverage` fractions always
  as floats, and `config.time_budget` as the `Duration` it became. The
  `run` module has no self-test module: its parser and selection are
  unit tests, and its reports are the `report` self-tests.
- Decided in phase 4: the rich report draws minigun-py's `RichReporter`
  with rounded box characters and SGR colour codes, no colour crate (a
  golden test compares its uncoloured text with minigun-py's at width
  80). Colour follows `--color` (libtest's flag, until then only
  checked), and under `auto` a terminal stdout with `NO_COLOR` unset or
  empty; `NO_COLOR` drops every style, where `rich` keeps bold and dim,
  and `TERM` and `FORCE_COLOR` are not read. The legacy Windows console
  shows the codes (turning their processing on needs unsafe code): set
  `NO_COLOR` there. Differences std or plain text impose: the width of
  full panels is `COLUMNS` or 80, not the terminal's; a line or title
  too long for a panel widens it instead of wrapping or being cut;
  widths count characters, so double-width characters misalign a
  border; colour has no automatic highlighting. Differences of the
  harness: the verdict panel names broken modules (minigun-py stops on
  one), and the `Tests: PASS` or `Tests: FAIL` line follows it, since
  CI and the release check it. Counterexamples are announced on stdout
  in the rich report, as minigun-py's; `check` keeps its plain report
  (`Output::Plain`, not an `--output` mode), announcing them on stderr.
- Decided in phase 4 (the maintainer, 2026-12-07): `--verbose` and
  `-e`/`--examples` land in phase 4, `--verbose` first, since phase 5's
  tutorial port uses both; `-e` is phase 4's last item, and
  `first_arguments` is public, giving each attempt's arguments as text
  by parameter name. `--verbose` (no short form: minigun-py's `-v` is
  `--version`, which minigun-rs has from phase 5) shows each failure's
  shrink path
  (`report::describe_path`, minigun-py's `describe_path`) in a panel of
  the rich report and indented in the quiet one, and writes a
  counterexample's `path` in the JSON report (every step's arguments,
  keyed `_0` for a property that does not name them); golden files
  from minigun-py's reporters with `verbose=True` compare all three.
  A step whose changed arguments print as before reads "(the arguments
  print as before)", as minigun-py's.
- Decided in phase 4: `-e`/`--examples COUNT` shows the arguments of
  each selected property's first COUNT attempts with the seed
  (`specify::first_arguments`, returning each attempt's arguments as
  text, `Example`), as minigun-py's `show_examples`: text under rich
  and quiet, a JSON document under json, golden files from minigun-py
  comparing both. It refuses `--time-budget`, `--jobs` (other than 1)
  and `--verbose`, as minigun-py's; `--regressions` and the change
  flags do not exist yet. Errors that stop a run, a broken module and
  a generator discarding all but a few draws print `ERROR` lines
  (minigun-rs's prefix, where minigun-py prints `Error:`) and fail,
  showing nothing. A property without parameters shows "(no
  arguments)", and its arguments are an empty JSON object, as
  minigun-py's; the JSON report's counterexample arguments now follow
  the same rule. Self-test laws check that the examples are the
  arguments the run's attempts draw, and that a `#[prop]`'s are named
  as its counterexample's. A listing (`-l`, `--list`) refuses
  `--examples` rather than drop it. Differences from minigun-py: a flag
  conflict is an argument error (exit 2, usage on stderr) where
  minigun-py prints `Error:` on stdout and exits 1, and example errors
  go to stdout under `-o json` too; an empty selection (`--ignored`,
  or `--skip` leaving nothing) prints the seed alone and succeeds, as
  minigun-py's. Like minigun-py's, `--examples` can show attempts a run
  never reaches, past its attempt limit or first failure.
- Golden files (phase 4): `tools/golden/reports.py` and
  `tools/golden/examples.py` write every report golden from minigun-py's
  own reporters; all eight matched minigun-py 4fb3a4b byte for byte on
  2026-12-07 (the milestone review regenerated them, and the layout
  golden, before 0.1.0). Long values are compared by `tools/golden/layout.py`
  (phase 5): pprint's layout of 150 random values, which the layout of
  long values matches.
- After phase 4, `specify::Example` keeps its name beside
  `generate::examples` (which returns values rather than text): it
  matches `--examples`' "Example 1:" lines and minigun-py's wording.
- Decided in phase 4: `-m` and `-k` take one value per occurrence and
  repeat (minigun-py's `nargs="+"` would make `-m a sort` ambiguous next
  to cargo's positional filter). A positional filter is a `--select`
  pattern; with `--exact` it selects the property it names exactly, or
  the whole run when it is `minigun`, the one test `--list` lists.
  `--format` takes `pretty` or `terse`: `json` and `junit` are refused
  rather than ignored, since the output would not be theirs. `--skip`
  is libtest's exclusion, and one matching nothing is not an error
  (`cargo test --workspace -- --skip slow` must not fail minigun
  targets). Flags without a value refuse `=value`; `--list` and
  `--list-modules` refuse filters and selections. Errors that
  stop a run (unknown modules, unmatched patterns, duplicate
  descriptions) print `ERROR` lines and `Tests: FAIL` without a header.

### Phase 5: docs, CI and 0.1.0

- Rustdoc on every public item. The tutorial module ports minigun-py's
  tutorial sections, all but "Filesystem fixtures" (deferred); each
  example is a single file included both by the
  tutorial (as a doctest) and by the self-test `examples` module. The
  tutorial recommends `[profile.test] opt-level = 2`, which keeps
  overflow checks on.
- CI, set up early (2026-12-06) on the model of typeset-rs, at the
  maintainer's request, replacing the earlier plan of CI on `v*` tags
  only: GitHub Actions on every push and pull request to `main`, with
  fmt, clippy, docs and `cargo publish --dry-run` on Linux stable, and
  tests on Linux stable, Linux 1.88 and Windows stable; every job
  time-limited. cargo-deny on every change and weekly. Added in this
  phase: coverage (`cargo llvm-cov`, 90% minimum of lines, raised from
  60% after the milestone review, the unit tests and the self-tests,
  which it runs as the tutorial's Measuring coverage shows) and a
  cargo-nextest job, each installing its tool from its release archive
  with curl, no new action; and a consumer smoke test
  (`tools/smoke/`, from the milestone review), a crate of its own that
  uses minigun as a user does: the README's example as its harness
  target, `check` in `#[test]`s, `--no-capture` and a filter matching
  no property.
- A release workflow (also set up early) that refuses a tag not matching
  the workspace version or lacking a changelog entry, publishes, and
  creates the GitHub release with the changelog entry as notes. From
  phase 3 it publishes `minigun-macros` before `minigun`. Both crate
  directories hold copies of the license files (cargo does not package
  the root ones), added in phase 0.
- Dependabot, weekly and grouped, for cargo and actions, auto-merged
  once CI passes (set up early).
- Decided for phase 5 (the maintainer, 2026-12-07): before 0.1.0 it
  also adds `-v`/`--version` (`Minigun X.Y.Z`, as minigun-py's); a
  layout of long values as minigun-py's `pprint` lays them out (a
  container breaks only when it does not fit in width 72), with a
  golden file holding long values; a cargo-nextest CI job (installed
  with nextest's script, no new action); and a port of minigun-py's
  `tests/algebra.py` as the self-test `algebra` module. The tutorial's
  "Modeling" section ports its hand-built stack model now; the part
  built on `minigun.stateful` joins in phase 7, with that API. Order:
  `--version`, the layout, `algebra`, the tutorial, the CI jobs, then a
  milestone review before the release.
- Done in phase 5: `-v`/`--version`; the layout of long values
  (`layout.rs`, used for `Argument::pretty`). It reads the one-line
  `Debug` text as brackets holding items separated by `, ` (skipping
  string and character literals) and lays it out as `pprint` lays out a
  `repr`: a bracket breaks only when it does not fit in what is left of
  72 columns, its items one per line after it, the closing bracket after
  the last; a map key or struct field name never breaks, the value after
  it does. `{ ... }` around a struct's fields keeps its spaces and aligns
  the fields after `{ `. The golden file `layout.txt` holds pprint's
  layout of 150 random values whose `repr` reads as Rust `Debug` text
  (ints, bools, short strings, lists, tuples, dicts), 96 of them over 72
  characters, matched byte for byte; a review matched 9,000 more. Unit
  tests cover structs, `Some(..)`, escapes and 1-tuples, and the
  self-test law `nested_layout` checks lists of lists against pprint's
  rule. Differences: a long string is not split into parts, as pprint
  splits one; text that does not read as balanced brackets, or nests
  them more than 200 deep (reading recurses, and a deeper value would
  overflow a worker's stack), stays on one line.
- Done in phase 5: the self-test module `algebra`, minigun-py's
  `tests/algebra.py` law for law (29 terms: the monoid, abelian group and
  ring templates, float, string, vector and map laws, three negated
  laws). The integer ring is `i64` with wrapping arithmetic (the
  integers modulo 2^64), since Rust's integers are bounded. The "Domain
  infer" laws check that a type's default generator draws as the
  generator it names, since `isinstance` has no counterpart, and their
  descriptions say so ("Domain infer int: i64 draws as ints"); ordered
  lists are vectors mapped to their sorted selves, so that law checks the
  mapping, not the library.
- Done in phase 5: the tutorial (`minigun::tutorial`). Each section is a
  markdown file in `minigun/src/tutorial/`, holding the text up to the
  next example, and each example a complete program in
  `minigun/src/tutorial/examples/`, included by `tutorial.rs` (as a
  doctest, its `main` calling `check`) and by the self-test module
  `examples` (each spec evaluated with 30 attempts a property from a
  drawn seed, the racy replicas' shrunk counterexample checked, and
  every file evaluated and shown). The test module `lists` has no
  `main`, so its doctest only compiles. All of minigun-py's sections but Filesystem
  fixtures and State machines; Bounded domains leaves out dates, and
  the runner's text leaves out regressions files and change selection,
  each said so where it would be. Running specifications
  programmatically shows `check`, `specify::evaluate` with an
  `Observer`, and `first_arguments`, for minigun-py's `run` and
  `evaluate`. The CI coverage job runs the cargo-llvm-cov command of
  Measuring coverage. `examples` also checks
  the tutorial's label share and that its first table generator fails
  `cover(0.2)`, and that `tutorial.rs` includes every example file.
- Done in phase 5, from the milestone review before 0.1.0 (a crate
  using minigun as a user does), with the maintainer's answers
  (2026-12-07): `--no-capture` accepted beside `--nocapture`; `check`
  is `#[track_caller]` and prints its seed when a generator panics; a
  filter matching no property says how to run one target; the
  plain-data types are `#[non_exhaustive]` with constructors, and the
  runner internals say they may change in any 0.x release (rather than
  hidden); the consumer smoke test in CI (`tools/smoke/`); the coverage
  floor at 90%; the release token in `CARGO_REGISTRY_TOKEN`. Left as
  they are: `Spec` and `SpecificationError` stay exhaustive.
- Release 0.1.0: the maintainer's (version bump, `## 0.1.0` heading in
  CHANGELOG, tag). minigun-rs's "as minigun-py's" holds for
  minigun-py's main, whose reporter fixes are unreleased: release it
  alongside.

### Phase 6: debugging aids (0.2.0)

- Regressions files (format tag and version, strict loading,
  deduplication, atomic writes), replayed first; stale entries fail their
  property; `-r`/`--regressions DIR`.
- `redraw`, which draws a recorded attempt again for the regressions
  replay (shrink paths, `--verbose`, and `first_arguments`, `--examples`,
  moved to phase 4 on 2026-12-07: phase 5's tutorial uses both).
- One options type for `check` (seed, verbose, regressions), as
  minigun-py's `check` takes them; until then `check` shows no shrink
  paths (the maintainer's choice, 2026-12-07). Done: `CheckOptions` and
  `check_with`, `check` and `check_with_seed` kept beside them as
  shorthands; the plain report gains the shrink path (indented, as the
  plain report indents a failure) and `RECORDED [check] desc in FILE`,
  minigun-py's `RECORDED: desc in path` in the plain report's own
  style. A file that cannot be written is printed as `ERROR` and fails
  the check, as a run does.
- Milestone review of phase 6 (Fable, 2026-12-07), applied: `record`
  locks process-wide and names its temporary file for the process,
  since `check_with` runs on libtest's threads (the review lost entries
  and corrupted a file with four threads); docs say one file per
  specification; stale statements in the tutorial and CHANGELOG fixed;
  `check_to`'s error path and check order tested, its unreachable arm
  dropped; an empty regressions path refused; a failed check with a
  file names `check_with` and the file in its reproduce hint.
- Done (the maintainer's choice, 2026-12-07, after the milestone
  review): `main!` takes an optional `regressions = "DIR"` between the
  budget and the modules, through `run::main_with`, so plain
  `cargo test` and runners that pass no flags replay; `-r` overrides it,
  and `--examples` refuses only a command line's `-r`.
- Closed (the maintainer, 2026-12-08): tools can replay through
  `evaluate_recorded` but not record: `Prop::drawn_at` stays
  crate-private, unlike minigun-py's exported `redraw` and
  `from_outcome`, until a tool needs it (`main!` and `check_with`
  record). A module's file not read once the module is renamed or
  removed moved to phase 8. The consumer smoke test records and
  replays through `check_with` and `main!`'s `regressions` setting.
- Order (decided under devloop auto, 2026-12-07): the file module; the
  replay of recorded attempts in the search, stale entries failing;
  the runner's `-r`, recording new failures and the report fields
  (`replayed`, `stale`, `recorded`, a counterexample's `seed`); the
  tutorial's section; the `check` options.
- Done in phase 6: the module `regressions` (format, strict loading
  with minigun-py's messages, `record` deduplicating by property, seed
  and attempt and writing through a temporary file, `check_properties`),
  over a JSON reader added to the crate's JSON module (`json.rs`, also
  the reports' writer). The reader is written by hand, not with
  `serde_json`: a parsed object must keep its keys in order, or
  recording an entry would reorder the arguments of every entry before
  it, and `serde_json`'s `preserve_order` brings `indexmap`. It reads
  RFC 8259 strictly (duplicate keys, lone surrogates and nesting past
  200 refused, with the line and column), and a unit test reads back
  what the writer writes. The file keeps minigun-py's layout, tag and
  version, though its entries belong to one language; a golden test
  compares the writer with minigun-py's `_save` (`tools/golden/
  regressions.py`). Messages are minigun-py's, values in them rendered
  as Python's `repr`, except that JSON syntax errors read differently,
  a seed must be a natural number (Rust seeds are `u64`), a number too
  large for an `f64` is refused (Python reads it as infinity), and
  `version: true` is not taken for version 1. `record` loads, appends
  and saves through one temporary name, unlocked: the runner item must
  record from one thread, as minigun-py records from the main process.
- Done in phase 6: the replay. `specify::Recorded` and
  `evaluate_recorded` (beside `evaluate_property`, which replays
  nothing, so the internals' signatures stay); `Observer::recorded`,
  defaulted. A recorded attempt is drawn again by drawing attempts 0 to
  k from the property's source, its text compared by parameter name
  (`_0` for `prop()`); the search evaluates the replays first, labels
  unrecorded, a failing one marked with its seed and its shrink the
  same as in its run; `judge` exempts a replayed counterexample from the
  not-tested check, as minigun-py's does. Drawn texts are compared with
  the items of every brace sorted (`layout::canonical`), since a
  `HashMap`'s or `HashSet`'s `Debug` order varies between processes;
  minigun-py compares its canonical text for the same reason. For the
  runner item: record a failure by drawing its attempt again on the main
  thread through the same `drawn_text`, as minigun-py does, so a
  property without parameters records `[]`; skip a counterexample whose
  `seed` is set.
- Done in phase 6: the runner's `-r`/`--regressions DIR`. Files are
  loaded and checked (`check_properties`) for every module run, before
  `--select` prunes, as minigun-py's run does; a broken module's file is
  not read. Each worker gets its properties' recorded draws with their
  entries (plain data); a new failure is recorded by `RunSink` on the
  main thread as its outcome is reported, its attempt drawn again with
  `Prop::drawn_at`, so files are never written by two threads. Report
  goldens regenerated from minigun-py with a stale entry, a replayed
  failure and a recording added to the fixed data. A file that cannot be
  written is reported as `ERROR` before the verdict (the run has failed
  already, since only failures are recorded), where minigun-py's run
  stops with `Error:`; the run goes on, so its other outcomes are
  reported. A `prop()` over `()` records no drawn arguments, as it
  records no arguments. The plain report (`check`) has no recorded line
  until the `check` options item.
- Done in phase 6: the tutorial's regressions paragraphs, in
  `running.md` after `--jobs`, as minigun-py's tutorial places them,
  with Rust's differences (`Debug` text, braces compared in any order,
  entries belonging to one language); the README's run paragraph names
  `-r`.
- Fixed in minigun-py (db6cede, released in 7.2.2 beside 0.2.0):
  `_Regressions.record` drew the attempt again before filtering the
  outcome, so a replayed counterexample could raise "not deterministic"
  when its attempt index was discarded under the run's seed.
- Closed (the maintainer, 2026-12-08), both versions: a recorded
  attempt index is drawn up to with no bound, so a hand-edited huge
  index runs for as long; documented. Only hand edits reach it, and a
  bound would have to be the largest attempt limit the property could
  have in any run (a run without a budget allows fewer), since a
  deadline would make a replay's verdict depend on the machine.

### Phase 7: stateful testing (0.3.0)

- `machine`, `command`, `programs`, `Program::run`, `ModelMismatch`;
  programs shrink by chunk removal, then by argument shrinks, filtered to
  valid programs. Port the key-value store example.
- Decided (devloop auto, 2026-12-07, after a design review on a second
  model with a prototype): the closure builder. `command(name,
  arguments, run)` returns a typed `Command<M, S, A, R>` configured with
  `arguments_in`, `precondition`, `next_state` and `postcondition`;
  `machine(initial).command(..)` erases it, so the command stays the
  unit as in minigun-py (the draw, the mismatch sentences and
  `name(args)` port one to one). A trait over a user command enum was
  set aside: results differ per command, so "returned X" would need a
  second enum, and the per-command retry would become a discard.
  Differences from minigun-py: a machine without commands panics in
  `programs` (the builder starts empty), `max_steps` has no default
  (`DEFAULT_MAX_STEPS` names minigun-py's), a step's arguments are shown
  by `Debug`, a tuple recognised by its parenthesised text (so a type
  whose `Debug` text is parenthesised shows as one), programs have no
  equality (erased arguments have no `PartialEq`), a repeated name
  panics at its first repeat (minigun-py lists every repeat, sorted), a
  command without arguments draws `()` where minigun-py passes `None`,
  `run` returns `Result<(), ModelMismatch>` where minigun-py returns
  `True` or raises, and arguments from the model take `command_in` (or
  `arguments_in`) where minigun-py's `arguments` takes either form.
  `Step::run` runs a step and checks its postcondition in one call,
  giving a `Rejected` with the result's `Debug` text, where minigun-py's
  `step.command.run` returns the result and leaves the postcondition to
  the caller: the result's type is erased in a step.
- Order (decided under devloop auto, 2026-12-07): the module with
  `programs`, generation and shrinking (one item: a program exists only
  as drawn); the self-test module porting tests/stateful.py; the
  `Stateful` variant of the generator-program model; a golden of a
  counter machine's program and mismatch texts from minigun-py; a
  regressions self-test with a program; the example, the tutorial
  section and its examples law; the milestone (README, CHANGELOG, PLAN,
  minigun-py check, review) before 0.3.0.
- Done in phase 7: the module `stateful`. Steps are erased behind a
  trait object holding the typed arguments, so `Step::arguments::<A>()`
  gives them back; `Program::models` and `run` as minigun-py's.
- Done in phase 7: the self-test module `stateful`, porting
  tests/stateful.py, with `Command::step` and `Program::new` added for
  programs made by hand (minigun-py's `Step(cmd, args)` and
  `Program(machine, steps)`). The stack's pop panics on an empty stack,
  as minigun-py's raises `IndexError`, so shrinking keeps two kinds of
  failure. The equality law is not ported (no equality).
- Done in phase 7: the `Stateful` node of the generator-program model
  (`tests/self/model.rs`), as minigun-py's: a put command per argument
  program under an arbitrary precondition and a take drawing from the
  model, its value the steps by name and arguments (`Value::Steps`), so
  the universal laws cover `programs`; with it the stateful laws of the
  first shrink and of shrinks that could have been drawn. The model
  holds the values put, where minigun-py holds their canonical texts,
  and the precondition counts the arguments' nodes, not their text,
  since it runs on every step of every shrink candidate and formatting
  floats there made some attempts take over a second.
- Decided, both versions (the maintainer, 2026-12-08): to prevent late
  properties from starving when earlier properties overrun their share
  under slow laws or machine load (seen once here under concurrent
  builds and once in minigun-py's `-j auto` run at seed 12), a search
  past its deadline now continues until `MINIMUM_BASELINE` (10)
  non-discarded evaluations have run (bounded by `max_attempts`),
  instead of stopping after 1. Done in both `minigun-rs` and
  `minigun-py`.
- Done in phase 7: a golden of minigun-py's texts
  (`tools/golden/stateful.py`, `golden/stateful.txt`): a counter
  machine over integers, so both languages write the same text, with
  steps of no arguments, one and a pair, two programs and both mismatch
  sentences, compared by a unit test of `stateful.rs`.
- Done in phase 7: a regressions self-test with a program property,
  minigun-py's bag of word sets: its failing draw recorded by seed and
  attempt replays under another seed, unstale although its steps' hash
  sets show in another order, and a changed text is stale. In-process,
  where minigun-py runs processes with different hash seeds: Rust's
  `RandomState` differs between set instances in one process, so the
  canonical comparison is exercised (a mutant without it fails).
- Done in phase 7 (milestone review on a second model, 2026-12-08):
  program draws pinned by a unit test; a command that cannot run giving
  way to another tested by the length of programs; `command_in`; the
  docs say how a panic outside the law is reported and what shrinking
  long programs costs; the release text came with 0.3.0. Done after
  0.3.0: `Step::run`, and `models` without `M: Debug`. Closed (the
  maintainer, 2026-12-08): equality of programs. minigun-py's compares
  arguments with `==`, which would need a `PartialEq` bound on every
  command (breaking), and equality by text would disagree with the
  arguments' own on floats (`0.0` and `-0.0`, `NaN`); `Program`'s docs
  show comparing texts.
- Done in phase 7: the tutorial's state machines section, as
  minigun-py's: the key-value store example (`examples/stateful.rs`,
  one file shown whole where minigun-py shows three parts), its text
  split around it (`modeling.md`, `stateful.md`), the leaky store's
  shrunk counterexample as `check` prints it, and the examples law that
  it shrinks to a put of 0, its delete and a size.

### Phase 8: module files and fixtures (0.4.0)

- Decided (the maintainer, 2026-12-08): a regressions directory holding
  the file of a module the runner does not define (renamed or removed)
  fails the run, in both versions, as `check_properties` fails one
  recording an undefined property: its entries would otherwise never be
  replayed again. Every module the runner defines counts, not only
  those `-m` selects; each test target needs its own directory. This
  changes shipped behaviour: minigun-rs 0.4.0 and a minigun-py release.
- Done in phase 8: `regressions::check_modules`, called by the runner
  before any property runs with every module `main!` declares (broken
  ones and those `-m` leaves out included); only `.json` files count,
  and a missing directory holds none. minigun-py's check compares with
  the candidate modules of its test directory, since a `--modules` run
  imports only the named ones.
- Done in phase 8: filesystem fixtures (`fixture` module: `ROOT`, `root`,
  `with_root`, `temporary_path`, `temporary_path_from`, `permanent_path`,
  `permanent_path_from`, `scope`, `cleanup_temporary`), std-only random
  directory names from `RandomState` + counter + PID (never touching the
  draws' `Rng`), read-only cleanup (POSIX permissions and Windows
  `set_readonly(false)`, skipping symlinks and Windows reparse points),
  cycle and self-containment checks when copying a source directory,
  scoped cleanup wired into `run` (with worker hand-off and unwind-safe
  worker joins), `check`/`check_with` per thread, the tutorial's
  "Filesystem fixtures" section and `examples/fixtures.rs` (`rust,no_run`
  doctest, runtime-evaluated under an isolated root by `examples`), and
  the self-test module `fixture`.
- Done in phase 8 (milestone review on a second model, 2026-12-08, no
  high or medium findings): README tutorial line names filesystem
  fixtures; `RegressionsError::message` doc names file or directory;
  tutorial and `CLAUDE.md` clarify `fixtures.rs` is `no_run` in doctests
  and document `cleanup_temporary` / `isolated_fixtures` concurrency;
  `PLAN.md` module map drops `cli.rs`; `CHANGELOG.md` wrapped cleanly;
  added tests for `Step::run` skipping preconditions, `check_modules`
  symlinks and file-as-directory, and `fixture::temporary_path` cleanup
  in the consumer smoke test.
- Next: 0.4.0 release (maintainer's go-ahead), then a process mode as
  its own phase (see Deferred).

### Phase 9: process mode (0.5.0)

- Decided (the maintainer, 2026-12-08, after a design review on a second
  model): an opt-in process mode for `minigun::main!` targets so runs
  survive and shrink process-ending failures (`abort`, stack overflow,
  `exit`, FFI segfaults) and hangs, isolate process-global state between
  properties, and capture law `stdout`/`stderr`.
  - **CLI & `main!` opt-in:** `--worker-mode threads|processes` on the
    CLI (default `threads`, overriding `main!` symmetrically so a user
    can attach a debugger to a `processes = true` target), plus optional
    `processes = true` and `attempt_timeout = SECONDS` in `main!`.
    `--attempt-timeout SECONDS` is strictly opt-in (no implicit kill at
    remaining run budget), refused without process mode and with
    `--examples`.
  - **Worker lifecycle:** fresh worker process per property by default
    (eliminating reused-fd truncation NUL holes, Windows append-truncate
    errors, and C-stdio bleed between properties, and isolating
    process-global state between properties), benchmarking `tests/self`
    in step 3 before considering persistent workers.
  - **Captured output:** suppressed on pass (also under `--nocapture`,
    since cargo-nextest passes it unconditionally), tail-capped at 16
    KiB and printed on failure/crash/error in rich and quiet reports
    only; not added to `CounterExample` or the v3.0 JSON schema (keeping
    exact parity with minigun-py).
  - **`spec()` location:** `build(&modules)` stays in the parent,
    keeping `BROKEN` reporting and main-thread `Regressions::record`
    unchanged; `spec()` must stay pure while laws and draws run in
    worker processes.
  - **Transport & protocol (std-only, `forbid(unsafe_code)`, Edition
    2024):** exact internal CLI sentinel `["--minigun-worker", addr]`
    (no env vars, since `remove_var` is unsafe in Edition 2024 and env
    vars would leak into grandchild processes) + `stdin` 128-bit auth
    token & fixture root handshake + `UnixListener` (short path under
    104/108-byte `sun_path` limit, `/tmp` fallback) on Unix and
    `TcpListener` (`127.0.0.1:0`, `set_nodelay(true)`) on Windows;
    strictly half-duplex during execution (preventing Winsock TCP `RST`
    frame loss), treating `ConnectionReset`/`ConnectionAborted`/
    `BrokenPipe` as crash-EOF.
  - **Hot-path ticks & `O(1)` crash shrinking:** stack-formatted ASCII
    ticks (`D`/`A`/`RD`/`R`/`P`/`S`/`T`) carry cumulative discards,
    replayed counts, and `Rng`'s `[u64; 4]` state so shrink respawns
    redraw the failing attempt in `O(1)` without formatting rejected
    shrink candidates; `T` (fixture creation hook after `create_dir`,
    before `copy_dir_contents`) never resets `attempt_timeout`;
    `Json::compact` carries cold-path control and result frames.
  - **Limitations (documented):** `check()` stays in-process (libtest
    owns `main`), `panic = "unwind"` stays required, and grandchild
    processes spawned by a law are not killed automatically (needs
    unsafe process groups / Job Objects).
- Done in phase 9:
  1. `Failure::Crash` & `Failure::Timeout`, report formatting (Unix
     signals, Windows `NTSTATUS`, sub-second timeouts), `Json::compact` +
     signed ints, and lossless wire round-trips (`wire.rs`).
  2. `Rng::state`/`from_state`, `SearchEvent` explicit progress hooks
     (including `ReplaysFinished`), `shrink_from` (verified against
     in-process `trim`), and `evaluate_with_progress`.
  3. `process` module (`transport.rs`, `protocol.rs`, `worker.rs`,
     `mod.rs`), process-wide `fixture` creation hook, `O(1)` crash/hang
     shrinker, 16 KiB tail-capped output capture, `Pool` drop guard, and
     `minigun/tests/process.rs`. Benchmark of all 247 `tests/self`
     properties in fresh-worker process mode (`-t 30 --seed 42`): 247/247
     pass in `-j 1` (30.1s total, 4.5s overhead, ~18 ms/property) and
     `-j auto` (30.2s total, 227.5s worker exec vs 232.3s thread mode,
     ~2% overhead) — confirms fresh worker per property needs no pooling.
  4. CLI `--worker-mode threads|processes` and `--attempt-timeout SECONDS`,
     `main!` optional `processes = true` and `attempt_timeout = SECONDS`
     (via `MainOptions` / `main_with_options`, keeping `run::main` and
     `run::main_with` unchanged), UI compile-fail test, CI Quality Gates +
     coverage job running `-p minigun --test process`, consumer smoke test
     covering process mode + crash shrinking + `-r` replay, and tutorial /
     `README.md` / `CHANGELOG.md` updates.
  5. Milestone review on a second model (2026-12-08; 0 High, 1 Medium,
     4 Low, all addressed): checked `Instant::now().checked_add(duration)`
     when parsing/configuring `attempt_timeout` and switched worker/supervisor
     deadline arithmetic to `checked_add`; enforced `accept_authenticated`
     deadline across rapid stray connections and ignored transient stray peer
     reset errors; added `tests/process` to `release.yml`; normalized lone
     `\r` in captured worker output for Rich and Quiet reports; added
     end-to-end tests for timeout fixture cleanup and >16 KiB output
     truncation, and enlarged `overflow_stack` frames / increased the
     integration test's default `attempt_timeout` to 0.5s so Linux CI stack
     overflows never collide with the hang timer.
- Released in 0.5.0 (2026-12-08).

## Deferred

(All deferred items from the 0.5.0 plan have been implemented.)

## 1.0 Readiness Notes

Completed pre-1.0 API polish (0.7.0): encapsulated `SpecificationError`,
sealed `shrink::Product` and `generate::Tuple`, marked `Failure`'s struct
variants `#[non_exhaustive]` and added `Display`, made `Coverage`'s `Eq`
NaN-safe, added `Eq`/`Ord` on `Cardinality` and `Default`/owned `IntoIterator`
on `Stream`, renamed `FootprintsError` -> `FootprintError` and
`DEFAULT_MAX_BYTES` -> `ARBITRARY_MAX_BYTES`, re-exported `Changes` from
`changes`, added `#[must_use]` on core constructors, and enabled
`docs.rs` `doc_cfg` feature badges.

Completed pre-1.0 API freeze decisions (post-0.7.1, held before `1.0.0`
for planned refactoring and optimization passes):
- Committed the low-level runner/tooling API (`find_counter_example`,
  `evaluate_property`, `evaluate_recorded`, `property_rng`, `TimeBudget`,
  `PropertyPlan`, `footprint::*`, `changes::*`) as stable public API,
  removed `"may change in any 0.x release"` disclaimers, and removed the
  redundant `run::main_with` wrapper in favor of `run::main_with_options`.
- Aligned `specify::first_arguments(prop, count, seed)` with
  `generate::examples(generator, count, seed)`.
- Relaxed `specify::combine` and `specify::select` to `impl Fn(...)`,
  aligned `CheckOptions::regressions` to `impl AsRef<Path>`, and kept
  `MainOptions::attempt_timeout` as `f64` (consistent with `run::main`
  and `main!`).
- Documented in `lib.rs` that optional ecosystem feature crates
  (`rand_core`, `arbitrary`, `jiff`, `chrono`) follow upstream SemVer.

Remaining before tagging `1.0.0`:
- Dedicated refactoring pass and dedicated optimization pass (no further
  breaking public API changes expected).
- Remove crate-level `"before 1.0"` notes in `minigun/src/lib.rs` and
  `README.md` when cutting `1.0.0`.

## Open questions (decide in their phase)

- **Staleness and hash collections (phase 6).** `Debug` of `HashMap` and
  `HashSet` follows a per-process random order, so an entry whose
  arguments contain one could be flagged stale falsely. Start with
  `Debug` and document it; add a canonical-text trait if it bites.
  Decided in phase 6 (2026-12-07): it bit at once (a review found every
  property drawing a `HashSet` stale), so drawn texts are compared with
  the items of every brace sorted (`layout::canonical`); no trait. Text
  showing addresses stays a documented limitation.
- **Stateful API (phase 7).** A closure builder mirroring minigun-py
  (per-command argument generators, erased internally), or a trait over a
  user command enum, in the style of proptest-state-machine. Leaning to
  the builder. Decided in phase 7 (2026-12-07): the builder (see
  phase 7).
- **Recursive derives (phase 3).** Decided: variant weights and a
  per-thread table of built generators (see phase 3).
- **References and markers (phase 3).** `Generate` is for owned
  `'static` types: `#[prop]` draws the owned type for a `&T`, `&str` or
  `&[T]` parameter and passes a borrow. `PhantomData` gets an impl with
  the derive. Both done in phase 3.
- **Output of laws.** libtest's output capture is unstable API, so a law's
  `println!` reaches the terminal. Capturing it needs the process mode.
- **Windows colors.** Enabling VT processing needs a system call, which
  `forbid(unsafe_code)` rules out in-crate: colors only where the
  terminal already supports them, or a small crate.

## Risks

- Unwinding costs microseconds per failure and per `assume` discard; a law
  that discards most of its draws pays it often.
- The panic hook is process-global: chain to the previous hook and
  restore it, also under libtest when `check()` is used.
- Laws are `'static`: template specs move their data into closures. The
  tutorial should teach this early.
- The self-test port is the largest piece of work, larger than the
  library.
