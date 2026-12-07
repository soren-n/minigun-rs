
The correct replicas converge. Checking the racy ones instead, with
`check(converges("racy replicas converge", racy_receive))`, finds a
counterexample within a few dozen attempts and shrinks it to two writes:

```text
FAIL [check] racy replicas converge
  A test case of "racy replicas converge" failed with the following counter example:
  [Write { node: 0, value: 0, time: 9 }, Write { node: 2, value: 1, time: 9 }]
```

Two nodes write different values at the same time before either hears of
the other's write. Each node then receives the other's write last and
adopts it, so the replicas swap values and never agree. The timestamps
do not shrink to zero, because shrinking either one alone would break
the tie that the failure needs. Had either node received the other's
write before writing its own, the replicas would have converged; the
interleaving is what exposes the bug.

This works because every step runs to completion before the next one
starts. A race *within* a step, such as two threads interleaving the
read and the write of a counter, needs interleaving points inside the
steps, for instance steps written as state machines or `async` code
polled step by step. Races between threads that run in parallel are
beyond what a generated schedule can reach.

minigun-py's tutorial goes on to filesystem fixtures, directories on disk
for laws to use; this version has none.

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
`minigun::check_with(spec(), &CheckOptions::new().regressions("tests/regressions/spec.json"))`.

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

