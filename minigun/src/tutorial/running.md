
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
against the limit, for example `3/2029 attempts`, and the summary counts
such properties. A property whose share has run out still makes attempts
until its law has been evaluated once, so a property squeezed by the
budget is never reported as untested just because its only attempt was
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
end of the run, except one that declares its attempts (see below).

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

minigun-py's regressions files, which replay recorded failures on every
run, and its selection of the properties a change can affect, have no
counterpart in this version: replay a failure with its seed.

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

