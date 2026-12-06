# minigun

A library for property-based testing of Rust programs: integrated shrinking
that bisects to the exact boundary of a failure, a spec algebra in which
every property is evaluated, a run-wide time budget, and runs reproducible
from a seed.

This is the Rust counterpart of
[minigun for Python](https://github.com/soren-n/minigun-py). It is under
development and not yet published; [PLAN.md](PLAN.md) holds the plan.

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
