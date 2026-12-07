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
//! - [`specify`]: specifications, [`Spec`], [`prop()`], [`conj!`] and
//!   [`neg`], and their evaluation into [`Outcome`]s.
//! - The [`#[prop]`](macro@prop) attribute: a property written as a
//!   function of its arguments.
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

// The macros' expansions name `::minigun` paths, which this makes valid
// inside the crate too.
extern crate self as minigun;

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

/// A property written as a function of its arguments: `#[prop("desc")]`
/// turns `fn name(args) -> V` into `fn name() -> Spec`.
///
/// The function's parameters are the law's arguments. Each is drawn from
/// the generator its type gives through [`Generate`], or from a generator
/// named in the attribute; `attempts = n` declares the property's
/// attempts (see [`Prop::attempts`]). The law returns a [`Verdict`]
/// (`bool`, `()` or `Result<(), E>`), and a panic is a failure, as with
/// [`prop()`]. This attribute shares its name with that function, which
/// it expands to; `use minigun::prop` imports both.
///
/// ```
/// use minigun::generate::{int_range, vecs};
/// use minigun::{Spec, conj, prop};
///
/// // Generators from the parameter types.
/// #[prop("length distributes over concatenation")]
/// fn len_concat(xs: Vec<i64>, ys: Vec<i64>) -> bool {
///     [&xs[..], &ys[..]].concat().len() == xs.len() + ys.len()
/// }
///
/// // A named generator and declared attempts; a panic is a failure.
/// #[prop("sorting is idempotent", xs = vecs(int_range(0u8, 9)), attempts = 50)]
/// fn sort_idempotent(mut xs: Vec<u8>) {
///     xs.sort();
///     let once = xs.clone();
///     xs.sort();
///     assert_eq!(xs, once);
/// }
///
/// fn spec() -> Spec {
///     conj![len_concat(), sort_idempotent()]
/// }
/// # minigun::check(spec());
/// ```
///
/// - A parameter of type `&str`, `&[T]` or `&T` draws a `String`, a
///   `Vec<T>` or a `T` and the law borrows it; a named generator for it
///   draws that owned type. A borrowed parameter's lifetime is left out.
/// - Several parameters are drawn as a tuple, shrunk as one, and a
///   counterexample shows them as a tuple; a single parameter is drawn
///   alone, and a law without parameters is evaluated once per attempt.
/// - The function keeps its visibility and attributes and is marked
///   `#[must_use]`. A property left out of its module's `conj![...]` is
///   unused code, which the compiler reports; `#[allow(dead_code)]`
///   parks one. Lint levels apply to the law's body too, and `expect` to
///   the body only.
/// - A named generator is an expression evaluated each time the function
///   is called. A parameter written as a pattern (`(a, b): (u8, u8)`)
///   cannot be given one, nor can a parameter named `attempts`, since
///   that name declares the attempts.
/// - The law is a nested function, so it cannot name `Self` or the
///   generics of an enclosing `impl`, and the expansion names the crate
///   `::minigun`, so the dependency must not be renamed.
///
/// The expansion is refused, with a compile error, for a description
/// that is not a string literal, a generator naming no parameter or given
/// twice, more than twelve parameters, a `&mut` parameter or one with a
/// lifetime, `#[test]`, and for methods and generic, `const`, `async`,
/// `unsafe` or `extern` functions. A parameter whose type has no
/// [`Generate`] impl and no named generator fails to compile at that
/// type.
#[doc(inline)]
pub use minigun_macros::prop;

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
