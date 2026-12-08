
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

# Filesystem fixtures

Some laws need a place on disk: a file to round-trip through, or a
directory of inputs to copy and mutate. [`fixture`](crate::fixture)
provides directories under [`.minigun`](crate::fixture::ROOT) for this.
[`temporary_path`](crate::fixture::temporary_path) gives a fresh
directory that is removed when the run ends (and
[`temporary_path_from`](crate::fixture::temporary_path_from) populates
it with a copy of a source directory).
[`permanent_path`](crate::fixture::permanent_path) (and
[`permanent_path_from`](crate::fixture::permanent_path_from)) gives a
fresh directory that outlives the run, for artifacts you want to inspect
afterwards, such as renderings of generated structures. Create it once
per specification rather than once per attempt:


