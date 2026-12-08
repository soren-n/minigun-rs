
The target's `main` comes from [`main!`](crate::main!), which lists the
modules and the default time budget in seconds. For the module above, in
`tests/props/lists.rs`, `tests/props/main.rs` is:

```rust,ignore
mod lists;

minigun::main!(time_budget = 30, modules = [lists]);
```

`cargo test --test props` then evaluates every property in every module,
and plain `cargo test` runs it along with the other targets. A filter
given to plain `cargo test` reaches this target too, where a filter that
matches no property is an error: add `--lib` or `--test <name>` to run
one target. Options for
the runner come after `--`:

```sh
cargo test --test props -- --time-budget 60
```

A property's description is its identity in the run: the time budget,
the report and the property's random source are all keyed by it, so
descriptions must be unique across all modules of a run, not only
within one. A description used twice is an error naming it, before
anything runs.

There is no calibration phase: the time budget is shared equally between
the properties, whatever their attempts cost. Each property runs until
it has spent its share or reached its attempt limit (how many attempts
its input domain is worth), and time a property leaves unspent flows to
the properties after it. A property whose attempts are expensive
therefore gets as much time as one whose attempts are cheap, and a small
finite domain is covered whenever its attempts fit in one share. A
property that held without reaching its attempt limit shows its attempts
against the limit, for example `42/2029 attempts`, and the summary counts
such properties. A property whose share has run out still makes attempts
until its law has been evaluated at least `MINIMUM_BASELINE` (10) times
(bounded by its attempt limit), so a property squeezed by the budget is
never starved or reported as untested just because its early attempts were
discarded. A property that declares its attempts is the exception: it
always makes all of them (see below).

Shrinking a counterexample may use whatever is left of the whole budget.
Once the budget is spent no further shrunk candidate is evaluated, and
the smallest counterexample found so far is reported with a note that it
may not be minimal; a candidate already being evaluated is not
interrupted. A counterexample is also announced as soon as it is found,
before shrinking starts, so a run whose shrinking is slow still says
what failed. The report ends with a summary table and a verdict line,
`Tests: PASS` or `Tests: FAIL`, and the exit code follows the verdict.

Every run is seeded, and the seed is printed in the run header and again
when a property fails. Each property draws from its own random source
derived from the run seed and the property's description, so to
reproduce a failing run exactly, pass the reported seed back:

```sh
cargo test --test props -- --seed 5015299433215186410
```

To replay only the failing property, add `--select` (`-k`) with part of
its description, or give it as a filter, as `cargo test` passes one.
Only the properties whose descriptions contain the given text run, and
each draws the same values as in the full run, so the counterexample is
found again without waiting for everything else:

```sh
cargo test --test props -- --seed 5015299433215186410 --select "concatenation"
```

Every failure in the rich and quiet reports ends with these flags spelled
out, its module included, as in `Reproduce with: --seed
5015299433215186410 --modules=lists --select='Length distributes over
concatenation via addition'`, quoted for a POSIX shell, and the JSON report gives them as
`reproduce`. A pattern that matches no property, and a module name that
is not listed, are errors, so a typo cannot pass as a run of nothing.

To see what a property is tested with without running it, `--examples
N` (`-e N`) prints the arguments of the first N attempts of each
selected property in a run with `--seed` (a fresh seed, printed, when
none is given). No law runs, so a slow or failing property can be looked
at too:

```sh
cargo test --test props -- --examples 3 --seed 5015299433215186410 --select "concatenation"
```

To use several cores, pass `--jobs` (`-j`) with a number of worker
threads, or `auto` for one per CPU:

```sh
cargo test --test props -- --time-budget 30 --jobs 4
```

Each worker builds the modules' specifications itself, by calling their
`spec()` functions, and evaluates whole properties, so `spec()` must
build the same specification each time. A property draws only from its
own random source, so it draws the same values whichever worker
evaluates it, and a seed replays a parallel run just as it does a
sequential one. The report lists the outcomes in the same order as a
sequential run. The time budget becomes worker time: with four workers,
each property's share comes out of four times the remaining time, less
what the properties already running hold, and no property runs past the
end of the run, except one that declares its attempts (see below). A law
that clears the fixture directories as a whole, such as one calling
[`fixture::cleanup_temporary`](crate::fixture::cleanup_temporary), sees
the fixtures of the properties running beside it unless isolated with
[`fixture::with_root`](crate::fixture::with_root).

A seed replays a failure on demand. To have every run replay it, before
the fix and long after, give the run a regressions directory with
`--regressions` (`-r`):

```sh
cargo test --test props -- --time-budget 30 --regressions tests/regressions
```

When a property fails, its counterexample is recorded in
`tests/regressions/<module>.json`, and from then on every run replays
the property's recorded counterexamples before its own attempts. A
replay that still fails is shrunk and reported like any counterexample,
marked with the recorded seed and attempt; a replay that holds, because
the bug was fixed, lets the property go on to its attempts. A failure
found by a replay is not recorded again.
`check_with(spec, &CheckOptions::new().regressions("tests/spec_regressions.json"))`
does the same with one file per specification: a file recording another
specification's properties is refused, so give each `#[test]` its own,
outside any target's regressions directory, where it would be the file
of no module.
So that every run replays them without the flag, plain `cargo test`
and runners that do not pass your flags on (cargo-nextest) included,
give the target's `main!` the directory, relative to the package's root
under `cargo test`; `--regressions` on the command line overrides it.
Give each target its own directory, since files are named by module and
a file named after no module of the target fails its runs:

```rust,ignore
minigun::main!(
    time_budget = 10,
    regressions = "tests/regressions",
    modules = [lists],
);
```

An entry records the seed of the run that found the failure and the
index of the attempt that drew it, the arguments that attempt drew, and
the shrunk arguments and the failure for whoever reads the file, all as
text (the `Debug` text of each value):

```json
{
  "property": "sums stay small",
  "seed": 7,
  "attempt": 4,
  "drawn": {"xs": "[64, 59, 53, 74, 82, 68, 91, 77]", "k": "12"},
  "arguments": {"xs": "[64, 59, 53, 74, 82, 68]", "k": "0"},
  "exception": null
}
```

A property's draws depend only on the seed and its description, so the
entry draws exactly the same arguments again, and shrinking reaches the
same counterexample, for as long as the property's generators are
unchanged. Nothing is replayed from the recorded text, so no value has
to survive being written to a file and read back.

After a generator changes, the entry's attempt draws something else,
which no longer covers the recorded failure. The replay compares the
text of what it draws with `drawn`, and an entry that does not match is
stale: it is not replayed, and its property fails, naming the stale
entries, so the lost coverage cannot go unnoticed. Remove the stale
entries, after turning the recorded case into a test of its own if it
is worth keeping. The items between braces are compared in any order,
since a `HashMap`'s or `HashSet`'s `Debug` text lists them in an order
that changes from one process to the next; but a value whose `Debug`
text shows other per-process state, such as an address, makes its
entries stale in every other run, so give its type a `Debug` of its
own. For the same reason, a change to a type's `Debug`, the standard
library's included, makes its entries stale. Keep the directory in
version control so that everyone replays
the same failures. Entries are only removed by hand, and an entry
naming a property its module no longer defines is an error reported
before anything runs, so renaming a property cannot silently drop the
failures recorded for it; nor can renaming a module, since a file in
the directory named after no module of the target is an error too. The files have minigun-py's layout, but
their entries belong to one language: a Rust value's text is not a
Python value's.

A shrunk counterexample can be surprising. `--verbose` shows how it was
reached: the arguments first found, then, at each accepted shrink step,
the arguments it changed:

```text
Shrink path, 7 steps:
found:
  xs = [3, 8, 30, 40, 13, 14, 61, 91, 52, 34, 40]
  k = 2
step 1:
  xs = [30, 40, 13, 14, 61, 91, 52, 34, 40]
step 2:
  xs = [0, 40, 13, 14, 61, 91, 52, 34, 40]
...
step 6:
  k = 0
step 7:
  xs = [8, 14, 61, 91, 52, 34, 40]
```

Every step fails the law in the same way as the arguments found. With
`--output json` each counterexample then carries its path as a list of
the arguments at every step.

See `cargo test --test props -- --help` for all options, including
`--modules` (`-m`) to run the named modules only and `--output quiet` or
`--output json` for CI and tool integration. The runner documentation in
[`run`](crate::run) describes each of them, and the libtest flags it
accepts for cargo and CI. Under cargo-nextest the whole run is one test,
so the time budget holds; to select properties, use `cargo test`.

Modules are ordinary Rust modules, so helpers shared between test modules
go in a module of the target that `main!` does not list.

minigun-py's selection of the properties a change can affect has no
counterpart in this version.

## Process isolation and timeouts

By default, [`main!`](crate::main!) evaluates properties on worker threads.
A panic inside a law is caught and shrunk, but a failure that terminates
the process --- `std::process::abort()`, a stack overflow, a double panic,
`std::process::exit()`, or a segfault in FFI code --- ends the whole test
binary.

Passing `--worker-mode processes` runs each property in a freshly spawned
worker copy of the test binary instead:

```sh
cargo test --test props -- --worker-mode processes
```

To catch hangs (infinite loops or deadlocks), add an explicit per-attempt
timeout in seconds:

```sh
cargo test --test props -- --worker-mode processes --attempt-timeout 2
```

To opt a target into process mode by default so plain `cargo test` and
cargo-nextest isolate its properties without extra flags, pass
`processes = true` (and optionally `attempt_timeout = SECONDS`) to
[`main!`](crate::main!):

```rust,ignore
minigun::main!(
    time_budget = 30,
    processes = true,
    attempt_timeout = 2,
    modules = [ffi_tests],
);
```

`--worker-mode threads` overrides `processes = true` on the command line
(and drops any default `attempt_timeout`), so you can still attach a
debugger to a process-mode target. `--attempt-timeout` is strictly opt-in:
it is refused without process mode and refused with `--examples`.

In process mode:

- Crashes and timeouts are reported with their signal, exit status (with
  Windows `NTSTATUS` names when known), or timeout duration, and shrunk
  just like ordinary counterexamples: only candidates failing in the same
  way (same signal and exit code, or another timeout) are accepted.
- Each property starts in a fresh process, isolating process-global state
  (working directory, environment, FFI globals) between properties.
- Each worker's `stdout` and `stderr` are captured, suppressed when the
  property holds (even under `--nocapture`), and shown on failure (tail-capped
  at 16 KiB) in the rich and quiet reports; the JSON report schema is
  unchanged. Flush buffered `stdout` before an intentional `abort()` if
  you want buffered output to appear in the capture.
- Temporary filesystem fixtures created by a worker (including one that
  aborts or times out) are still removed when the run ends.

Process mode has a few documented limits: module `spec()` builders still
run in the parent process for discovery and must remain pure;
[`check`](crate::check) stays in-process (libtest owns `main`);
`panic = "unwind"` remains required; and grandchild processes spawned by a
law are not killed automatically when a worker is killed.

## Change-based selection

To run only the properties reached by recent edits, first record each
property's covered project files with `-C instrument-coverage` and
rustup's `llvm-tools` component (`rustup component add llvm-tools`):

```sh
LLVM_PROFILE_FILE=/dev/null RUSTFLAGS="-C instrument-coverage" \
  cargo test --test props -- --footprints .minigun/footprints.json
```

Recording runs in process mode so every worker writes an isolated profile.
Keep `.minigun/` (including the footprints file) out of version control by
adding it to `.gitignore`. Later runs pass `--since`
(git merge base against the working tree, untracked files included) or
`--changed` (repeatable, `-` reads paths from stdin):

```sh
cargo test --test props -- \
  --footprints .minigun/footprints.json --since main
```

When only runtime `fn` bodies changed in `.rs` files, only the properties
whose recorded footprints include those files (plus any unrecorded or
stale properties) run; non-body `.rs` edits (`const`, `static`, `const
fn`, `struct`, `enum`, `macro_rules!`, proc-macro crates, signatures) and
non-`.rs` edits (`Cargo.toml`, `build.rs`) conservatively run every
property. `--footprints` defaults `--worker-mode` to `processes` so an
instrumented `--since`/`--changed` run automatically refreshes the
footprints file; on a normal build it runs read-only and notes that
footprints were not updated (pass `--worker-mode threads` to run a
read-only selection in threads).

## Measuring coverage

The runner is an ordinary test binary, so
[cargo-llvm-cov](https://github.com/taiki-e/cargo-llvm-cov) measures it
like any other, passing the runner's options after `--`:

```sh
cargo llvm-cov --test props -- --time-budget 60
```

A property is only as good as the values it is tested on. When a
generator discards most of its draws, for example because a
[`filter`](crate::Generator::filter) predicate is too restrictive, the
property fails with a message saying how many attempts were discarded,
rather than passing untested. A discard propagates to everything built
from the discarded value: a vector with one rejected element is discarded
whole, so filtering elements multiplies the rate. For elements, prefer a
generator of exactly the wanted values, such as
[`nonzero_int_range`](crate::generate::nonzero_int_range) rather than
`ints().filter(|x| *x != 0)`.

# Composing specifications

A specification is a value of type [`Spec`](crate::Spec): a property, or
a composition of specifications. You have seen properties; there are two
compositions:

- [`conj!`](crate::conj!) and [`conj`](crate::specify::conj): for a check
  of a conjunction to succeed, checks of all of its terms must succeed.
  Every term is evaluated and reported, even after a failure.
- [`neg`](crate::neg): for a check of a negation to succeed, the check of
  its term must fail; that is, a counterexample must be found.

A simple example of how to use `conj!` is to extend our example from
earlier with another property:

