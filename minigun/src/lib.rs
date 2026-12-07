//! Property-based testing with integrated shrinking, a run-wide time
//! budget and reproducible runs.
//!
//! This is the Rust counterpart of
//! [minigun for Python](https://github.com/soren-n/minigun-py). It is under
//! development; `PLAN.md` in the repository holds the plan.
//!
//! - [`rng`]: the random source, [`Rng`], whose draws are pinned.
//! - [`integer`]: the [`Integer`] trait over the primitive integer types.
//! - [`stream`]: lazy, re-traversable streams.
//! - [`cardinality`]: the sizes of generator domains, [`Cardinality`].
//! - [`shrink`]: shrink trees, [`Dissection`], and minigun's shrink
//!   orders.
//! - [`generate`]: generators, [`Generator`], and the first few
//!   constructors.
//! - [`search`]: the counterexample search, laws' [`Verdict`]s and
//!   [`Failure`]s, [`assume`] and [`discard`].
//! - [`specify`]: specifications, [`Spec`], [`prop`], [`conj!`] and
//!   [`neg`], and their evaluation into [`Outcome`]s.
//! - [`budget`]: the attempt policy and the time budget.
//! - [`run`]: the harness behind [`main!`], and [`check`].
//!
//! A test target that runs properties declares `harness = false` and
//! takes its `main` from [`main!`]:
//!
//! ```toml
//! [[test]]
//! name = "props"
//! harness = false
//! ```
//!
//! ```no_run
//! // tests/props/main.rs
//! mod lists {
//!     use minigun::generate::{int_range, vecs};
//!     use minigun::{Spec, prop};
//!
//!     pub fn spec() -> Spec {
//!         minigun::conj![prop("sorting is idempotent", vecs(int_range(0, 9)), |mut xs: Vec<u8>| {
//!             xs.sort();
//!             let once = xs.clone();
//!             xs.sort();
//!             xs == once
//!         })]
//!     }
//! }
//!
//! minigun::main!(time_budget = 30, modules = [lists]);
//! ```
//!
//! `cargo test --test props -- --time-budget 60 --seed 42` overrides the
//! budget and fixes the seed.

// A failing law is caught by unwinding; under panic = "abort" it would
// end the process instead of being reported and shrunk.
#[cfg(panic = "abort")]
compile_error!(
    "minigun requires panic = \"unwind\": under panic = \"abort\" a \
     failing law aborts the process instead of being caught and shrunk"
);

pub mod budget;
pub mod cardinality;
pub mod float;
pub mod generate;
pub mod integer;
pub mod rng;
pub mod run;
pub mod search;
pub mod shrink;
pub mod specify;
pub mod stream;

#[cfg(test)]
mod testing;

pub use cardinality::Cardinality;
pub use float::Float;
pub use generate::{Generate, Generator};
pub use integer::Integer;
pub use rng::Rng;
pub use run::{check, check_with_seed};
pub use search::{Failure, Verdict, assume, discard};
pub use shrink::Dissection;
pub use specify::{Outcome, Prop, Spec, neg, prop};

/// The `main` of a property-testing target: runs the given modules with
/// a time budget in seconds, which `--time-budget` overrides.
///
/// Each module is a module name in scope with a `pub fn spec() -> Spec`.
/// The budget is a number that converts to `f64` without loss: an integer
/// or float literal, or an `i32`, `u32`, `f32` or `f64`.
/// The target must declare `harness = false`. See [`run`] for the flags.
///
/// ```no_run
/// mod arithmetic {
///     use minigun::generate::int_range;
///     use minigun::{Spec, prop};
///
///     pub fn spec() -> Spec {
///         prop("zero is neutral", int_range(-99, 99), |x: i32| x + 0 == x).into()
///     }
/// }
///
/// minigun::main!(time_budget = 10, modules = [arithmetic]);
/// ```
#[macro_export]
macro_rules! main {
    (
        time_budget = $budget:expr,
        modules = [$($module:ident),* $(,)?] $(,)?
    ) => {
        fn main() -> ::std::process::ExitCode {
            $crate::run::main(
                &[$((
                    ::core::stringify!($module),
                    $module::spec as fn() -> $crate::Spec,
                )),*],
                ::core::primitive::f64::from($budget),
            )
        }
    };
}
