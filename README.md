# minigun

A library for property-based testing of Rust programs: integrated shrinking
that bisects to the exact boundary of a failure, a spec algebra in which
every property is evaluated, a run-wide time budget, and runs reproducible
from a seed.

This is the Rust counterpart of
[minigun for Python](https://github.com/soren-n/minigun-py), with the
same model and runner: the same flags, reports and JSON report fields. 0.6.0
has the core, the runner, the docs, regressions files, stateful testing,
filesystem fixtures, opt-in process mode, change-based selection, async laws
and optional ecosystem features; the API may still change before 1.0.
[PLAN.md](PLAN.md) holds the plan.

## Getting started

Add minigun as a dev-dependency and declare a test target without the
libtest harness:

```toml
[dev-dependencies]
minigun = "0.6"

[[test]]
name = "props"
harness = false
```

Then write `tests/props/main.rs`: one module per area, each with a
`spec()` of properties. A property is a function of its arguments, which
are drawn from named generators or from their types' default ones.

```rust
mod arithmetic {
    use minigun::generate::int_range;
    use minigun::{Generate, Spec, conj, prop};

    // A named generator for each argument.
    #[prop("addition commutes", a = int_range(-99, 99), b = int_range(-99, 99))]
    fn addition_commutes(a: i32, b: i32) -> bool {
        // Not `a + b == b + a`, which clippy's eq_op lint refuses.
        a.checked_add(b) == b.checked_add(a)
    }

    // Arguments drawn from their types' default generators. A panic, here
    // from assert_eq!, is a failure.
    #[prop("reversing twice is the identity")]
    fn reverse_twice(xs: Vec<u8>) {
        let mut ys = xs.clone();
        ys.reverse();
        ys.reverse();
        assert_eq!(ys, xs);
    }

    // Your own types draw through derive(Generate).
    #[derive(Clone, Debug, Generate)]
    enum Shape {
        Square { side: u8 },
        Rectangle { width: u8, height: u8 },
    }

    #[prop("an area fits in a u16")]
    fn area_fits(shape: Shape) -> bool {
        let area = match shape {
            Shape::Square { side } => u32::from(side).pow(2),
            Shape::Rectangle { width, height } => {
                u32::from(width) * u32::from(height)
            }
        };
        u16::try_from(area).is_ok()
    }

    pub fn spec() -> Spec {
        conj![addition_commutes(), reverse_twice(), area_fits()]
    }
}

minigun::main!(time_budget = 10, modules = [arithmetic]);
```

`cargo test --test props` runs every property within the time budget,
prints the seed, and shrinks each counterexample it finds;
`-- --seed N` repeats a run and `-- --time-budget S` changes the budget;
`-- -m arithmetic` runs one module and `-- -k commutes` (or `cargo test
--test props commutes`) the properties whose descriptions contain
`commutes`, drawing what they draw in the whole run;
`-- -r tests/regressions` records every failure there and replays the
recorded ones first in every later run; `-- --worker-mode processes`
(or `processes = true` in `main!`) runs each property in an isolated
worker process to catch and shrink aborts, stack overflows, FFI crashes,
and (with `--attempt-timeout`) hangs while capturing law output.
A property left out of its module's `conj![...]` is reported as unused
code. The `prop()` function builds the same property from a generator and
a closure, for properties built from data; `async_prop` and
`async_prop_with` run async laws via a built-in `block_on` or any
async runtime's executor. Optional Cargo features (`rand_core`,
`arbitrary`, `jiff`, `chrono`; all off by default) add `rand_core`
traits on `Rng`, `arbitrary::Arbitrary` interop, and date/time
generators. Inside an ordinary `#[test]`,
`minigun::check(spec)` runs a spec, and `minigun::check_with` takes a
seed, shrink paths and a regressions file.

The [tutorial](https://docs.rs/minigun/latest/minigun/tutorial/index.html)
(the `minigun::tutorial` module) introduces property-based testing and
walks through the runner, composing and templating specifications,
refining generators, writing generators and shrinkers of your own,
looking at the test data, modeling (state machines among them), and
filesystem fixtures, with complete examples.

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
