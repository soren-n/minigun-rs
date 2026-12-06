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
