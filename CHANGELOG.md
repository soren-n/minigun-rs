# Changelog

## Unreleased

- The repository is a Cargo workspace of `minigun` and `minigun-macros`
  (edition 2024, Rust 1.88 or later), licensed MIT OR Apache-2.0. Nothing
  is published yet.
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
