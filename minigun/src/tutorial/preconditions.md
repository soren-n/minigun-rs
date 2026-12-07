
`check` makes exactly that many attempts, and so does a budgeted run. A
declared count is what the property needs, such as the sample size of a
statistical test, so the time budget never cuts it short: the property
has no deadline and runs until it has made every attempt. It still
counts as one of the properties sharing the time, so the others leave it
a share of room; when its attempts take longer than that room, the run
takes longer than its budget, and the summary shows the time used
against the budget. Every other property is held to its share.

# Looking at the test data

A property that passes says nothing about the cases it never drew, and
generators are easy to get subtly wrong: a key drawn independently of a
table is rarely in it, so a law about lookups mostly tests lookups that
miss. Before trusting a generator, look at what it produces.
[`examples(generator, n, seed)`](crate::generate::examples) draws `n`
values, skipping discards, exactly as a property over the generator
would see them:

```rust
use minigun::generate::{btree_maps, examples, ints};

let tables = examples(&btree_maps(ints::<i64>(), ints::<i64>()), 3, 1);
println!("{tables:?}");
```

This prints a vector of three maps, the first attempts' draws, which
are mostly small maps of small keys and values with the odd extreme
integer among them.

For a property in a test module, `--examples N --select "<part of its
description>"` prints the arguments of its first N attempts, all its
parameters together, without running the law (see Running tests).

Examples show what values look like, but not how often the interesting
cases come up. For that, a law labels its attempts with
[`label(name)`](crate::label), and the run reports what fraction of the
tested attempts carried each label. With the first property below,
`check` draws a fresh seed on every run, so the counts vary a little;
one run printed:

```text
LABELS [check] A deleted key is no longer in the table (1000 tested)
   91.7% absent (917)
    8.3% present (83)
```

Nine attempts in ten delete a key that was never there. `check` prints
the distribution of every property that labels its attempts, the
runner's rich report prints it under the property's result, and the
JSON report has the counts under `labels`. A label counts once per
attempt however often it is given; discarded attempts and the candidates
tried while shrinking are not counted.

Once the cases that matter are known,
[`cover(fraction, condition, name)`](crate::cover) turns the observation
into a requirement: it labels the attempt `name` when `condition` holds
and fails the property when too few attempts do. In the second property
below, the key and the table's keys are drawn from the same small range,
so a good share of the deletions find their key:

