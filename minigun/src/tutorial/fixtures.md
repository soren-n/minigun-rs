
Cleanup is scoped to the run that created the paths: a minigun test that
itself calls [`check`](crate::check) or runs another harness does not disturb
the outer run's fixtures, and parallel `#[test]` threads calling `check`
isolate their own temporary paths. In a run with worker threads (`--jobs`)
or worker processes (`--worker-mode processes`), the temporary paths a
worker creates --- including a worker that crashes or times out --- also
belong to the run and are removed when it ends. Note that [`cleanup_temporary`](crate::fixture::cleanup_temporary)
removes every temporary directory under the active [`root()`](crate::fixture::root)
as a whole: isolate with [`with_root`](crate::fixture::with_root) when calling
it alongside other `--jobs` properties or parallel `#[test]` threads. Because
[`main!`](crate::main!) calls each module's `spec()` on
the main thread and once per worker, put [`permanent_path`](crate::fixture::permanent_path)
in a `std::sync::OnceLock` initialized on first use if you want a single
artifact directory per `main!` run rather than one per worker.

# Running specifications programmatically

Below the runner of [`main!`](crate::main!), which is
[`run::main`](crate::run::main) reading the command line, there are two
entry points for tools and tests of your own.
[`check`](crate::check) and [`check_with_seed`](crate::check_with_seed)
evaluate a specification without a time budget, each property making as
many attempts as its domain is worth (or its declared count), print the
failures and panic when the specification does not hold, naming the
seed, so they suit an ordinary `#[test]`.
[`check_with`](crate::check_with) takes a
[`CheckOptions`](crate::CheckOptions): a seed, shrink paths
(`verbose`), and a regressions file, which works as `--regressions`
does for a module, with one file per specification:
`minigun::check_with(spec(), &CheckOptions::new().regressions("tests/spec_regressions.json"))`.

Below that, [`specify::evaluate`](crate::specify::evaluate) runs a
specification with allowances of your choosing and hands every
property's [`Outcome`](crate::Outcome) to an
[`Observer`](crate::specify::Observer): whether it held, attempts and
discards, the counterexample with the attempt that found it and its
arguments by name, and the reason when the failure is not a
counterexample. The observer's `on_found` receives each counterexample
that makes a property fail as soon as it is found, before it is shrunk,
and an [`Allowance`](crate::specify::Allowance)'s shrink deadline
([`with_shrink_deadline`](crate::specify::Allowance::with_shrink_deadline))
bounds the shrinking. `evaluate` returns a
[`SpecificationError`](crate::specify::SpecificationError) for a
description used twice, before anything runs.
[`first_arguments(prop, seed, n)`](crate::specify::first_arguments) gives
the arguments of a property's first `n` attempts in a run with a seed,
as `--examples` prints them:
