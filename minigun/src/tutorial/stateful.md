The store holds. Checking the leaky store instead, with
`minigun::check(behaves("leaky store behaves like a map", Store::leaky))`,
fails within a few attempts, and the program shrinks to the three steps
that show the bug; the failure as `check` reports it, after the lines
announcing the counterexample found:

```text
FAIL [check] leaky store behaves like a map
  A test case of "leaky store behaves like a map" returned Err(Step 3, size(), returned 1, which its postcondition rejects in the model {})
  [put("b", 0), delete("b"), size()]
```

A failing program shrinks by removing steps, largest chunks first, then
by shrinking the arguments of single steps, and only programs whose
every step meets its precondition are tried. A run returns a
[`ModelMismatch`](crate::stateful::ModelMismatch) at the first step
whose precondition does not hold or whose postcondition rejects its
result, saying which step it was and in which model; a panic of the
system propagates as it is, and shrinks as a panic. The key above may
shrink to `"a"` or `"c"` instead of `"b"` in another run: the delete's
key was drawn from the model, so changing the put's key alone would make
the delete invalid.

A step shows its arguments by their `Debug` text, a tuple's items
between the command's parentheses. A command's arguments in a model,
its precondition and its next state also run while programs are drawn
and shrunk, outside the law: a panic in one of them is not a failure to
shrink but ends the search, so `check` reports it with the seed and
panics, and a run fails the property as having panicked outside its
law. Keep them total.

## Nondeterminism

When several clients use a system at once, or the nodes of a distributed
system exchange messages, the order in which requests and messages
arrive is not under our control. Different runs of the same work may
produce different results, depending on scheduling and network delays.

We do not need to run anything concurrently to test this. When each step
runs to completion before the next one starts, such as a request handled
by a server, a message handled by a node, or a transaction in a
database, the order of arrival is the only nondeterminism there is. A
generator can draw that order, and running the steps sequentially in
that order then covers every behaviour the real system can have. The
test stays reproducible from its seed, and a failing order shrinks like
any other value.

[`interleave`](crate::generate::interleave) draws one program from each
of several generators, a vector of steps per client or node, and merges
them in a random order that keeps the order of each program. The
interleaving shrinks each program with its own generator's shrinks, so a
program keeps whatever structure its generator gives it, and it shrinks
toward fewer switches between programs, so a counterexample keeps only
the switches it needs.

Let us consider a replicated register, as found in distributed key-value
stores. Each node holds a replica; a client writes a value at a node
with a timestamp, and the node sends the write to every other node. A
replica keeps the write with the latest timestamp, and when two writes
have the same timestamp the node that wrote it breaks the tie.
`racy_receive` gets that last part wrong: it compares timestamps only,
so of two writes with the same timestamp the one that arrives last wins.

What can happen in the network are writes at a node and receipts of
messages from another node. The simulation runs the events against the
replicas, connected by first-in first-out channels, as TCP connections
would be. A node receiving from an empty channel is waiting, so nothing
happens. The network delivers every message eventually, so the
simulation ends by delivering what is still in flight. Each node's
program is a vector of writes and receipts, and the schedule interleaves
the programs of all nodes. The property needs no reference model of the
schedule: it states what the replicas must agree on once the network is
quiet, whatever order the messages arrived in, which is that they
converge on the same value:

