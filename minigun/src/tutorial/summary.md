
# Async laws and optional ecosystem features

## Async properties

An `async fn` can be annotated directly with [`#[prop]`](macro@crate::prop),
taking owned or borrowed parameters and naming arguments in counterexamples
just like a synchronous property:

```rust
use minigun::generate::int_range;
use minigun::{Spec, check, conj, prop};

#[prop("async addition commutes", a = int_range(-50, 50), b = int_range(-50, 50))]
async fn async_commutes(a: i32, b: i32) -> bool {
    let left = std::future::ready(a + b).await;
    let right = std::future::ready(b + a).await;
    left == right
}

// Pass `runner = expr` to drive the future on an async runtime such as Tokio
// (`runner = move |fut| handle.block_on(fut)`).
#[prop("async borrowed string length", runner = minigun::block_on)]
async fn async_len(s: &str) -> bool {
    let len = std::future::ready(s.len()).await;
    len == s.as_bytes().len()
}

let spec: Spec = conj![async_commutes(), async_len()];
check(spec);
```

By default `#[prop]` drives the future with [`block_on`](crate::block_on), a
minimal std-only thread-park executor with no runtime dependency. For laws
that need a runtime's I/O reactor or timers (such as Tokio or `smol`), pass
`runner = move |fut| handle.block_on(fut)` — or construct properties
programmatically with [`async_prop`](crate::async_prop) and
[`async_prop_with`](crate::async_prop_with). Note that
[`assume`](crate::assume), [`discard`](crate::discard),
[`label`](crate::label), and [`cover`](crate::cover) record on the thread
running the root future (not inside tasks spawned onto other threads).

## Optional Cargo features

Default features are empty (`default = []`), keeping the core crate std-only
with zero extra runtime dependencies. Four opt-in features add ecosystem
interop when enabled in `Cargo.toml`:

- `rand_core`: implements `rand_core::TryRng` (and therefore `rand_core::Rng`)
  and `rand_core::SeedableRng` for [`Rng`](crate::Rng).
- `arbitrary`: adds `generate::from_arbitrary`,
  `generate::from_arbitrary_bytes`, and `generate::ARBITRARY_MAX_BYTES`,
  turning any owned `arbitrary::Arbitrary` type into a reproducible,
  shrinking [`Generator`](crate::Generator).
- `jiff`: adds `generate::jiff::{dates, datetimes, timestamps}` at nanosecond
  resolution and [`Generate`](crate::Generate) impls for `jiff::civil::Date`,
  `DateTime`, and `Timestamp`.
- `chrono`: adds `generate::chrono::{dates, datetimes, utc_datetimes}` at
  nanosecond resolution and [`Generate`](crate::Generate) impls for
  `chrono::NaiveDate`, `NaiveDateTime`, and `DateTime<Utc>`.

# Summary

Let us end this tutorial with a brief summary of what we covered:

- Why we want to do testing, and what the problems are.
- What property-based testing is, and what problems it solves.
- QuickCheck is a conceptual framework for property-based testing, and
  minigun is an instantiation of it.
- How to define basic specifications, and run them with the runner
  (threads, process isolation, timeouts, and change-based selection) or
  `check`.
- How to compose specifications.
- How to abstract over specifications.
- How to make generators and shrinkers of your own.
- Bounded domains, preconditions and declaring effort.
- How to look at the test data with examples, labels and coverage
  requirements.
- Modeling, and testing systems with mutable state.
- Testing nondeterministic systems by generating random orders of
  operations.
- Filesystem fixtures, running specifications programmatically, async laws,
  and optional ecosystem features.

Moving on from this tutorial, please:

- Consult the [crate documentation](crate) to see what else is in
  minigun's toolbox.
- [File an issue](https://github.com/soren-n/minigun-rs/issues) if you
  find anything that is broken or missing!

**Happy testing!**
