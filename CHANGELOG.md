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
