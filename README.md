# minigun

A library for property-based testing of Rust programs: integrated shrinking
that bisects to the exact boundary of a failure, a spec algebra in which
every property is evaluated, a run-wide time budget, and runs reproducible
from a seed.

This is the Rust counterpart of
[minigun for Python](https://github.com/soren-n/minigun-py). It is under
development: 0.0.1 is a first end-to-end version, and its API will change
before 0.1.0. [PLAN.md](PLAN.md) holds the plan.

## Getting started

Add minigun as a dev-dependency and declare a test target without the
libtest harness:

```toml
[dev-dependencies]
minigun = "0.0.1"

[[test]]
name = "props"
harness = false
```

Then write `tests/props/main.rs`: one module per area, each with a
`spec()` of properties.

```rust
mod arithmetic {
    use minigun::generate::{int_range, tuples};
    use minigun::{Spec, conj, prop};

    pub fn spec() -> Spec {
        conj![
            prop("zero is neutral", int_range(-99, 99), |x: i32| x + 0 == x),
            prop(
                "addition commutes",
                tuples((int_range(-99, 99), int_range(-99, 99))),
                |(a, b): (i32, i32)| a + b == b + a,
            ),
        ]
    }
}

minigun::main!(time_budget = 10, modules = [arithmetic]);
```

`cargo test --test props` runs every property within the time budget,
prints the seed, and shrinks each counterexample it finds;
`-- --seed N` repeats a run and `-- --time-budget S` changes the budget.
Inside an ordinary `#[test]`, `minigun::check(spec)` runs a spec.

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or
  <https://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or
  <https://opensource.org/licenses/MIT>)

at your option.

Unless you explicitly state otherwise, any contribution intentionally
submitted for inclusion in the work by you, as defined in the Apache-2.0
license, shall be dual licensed as above, without any additional terms or
conditions.
