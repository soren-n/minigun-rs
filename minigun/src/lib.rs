//! Property-based testing with integrated shrinking, a run-wide time
//! budget and reproducible runs.
//!
//! This is the Rust counterpart of
//! [minigun for Python](https://github.com/soren-n/minigun-py), with the
//! same model, flags and reports; `PLAN.md` in the repository holds the
//! plan, and the API may still change before 1.0. The
//! [`tutorial`] introduces property-based testing and walks through
//! minigun with complete examples.
//!
//! - [`rng`]: the random source, [`Rng`], whose draws are pinned.
//! - [`integer`]: the sealed [`Integer`] trait over primitive integer types.
//! - [`float`]: the sealed [`Float`] trait over `f32` and `f64`.
//! - [`stream`]: lazy, re-traversable streams.
//! - [`cardinality`]: the sizes of generator domains, [`Cardinality`].
//! - [`shrink`]: shrink trees, [`Dissection`], and minigun's shrink
//!   orders.
//! - [`generate`]: generators, [`Generator`], and their constructors and
//!   combinators.
//! - [`search`]: the counterexample search, laws' [`Verdict`]s and
//!   [`Failure`]s, [`assume`] and [`discard`], [`label`] and [`cover`].
//! - [`specify`]: specifications, [`Spec`], [`prop()`], [`async_prop`],
//!   [`async_prop_with`], [`block_on`], [`conj!`] and [`neg`], and their
//!   evaluation into [`Outcome`]s.
//! - The [`#[prop]`](macro@prop) attribute: a property written as a
//!   function of its arguments (sync or `async`).
//! - [`budget`]: the attempt policy and the time budget.
//! - [`stateful`]: stateful testing, programs of a state machine's
//!   commands run against a system and a model.
//! - [`regressions`]: regressions files, the recorded failing draws a
//!   run replays first.
//! - [`footprint`] and [`changes`]: per-property file coverage footprints
//!   and change-based selection (`--footprints`, `--since`, `--changed`).
//! - [`fixture`]: filesystem fixtures, temporary and permanent directories
//!   under [`.minigun`](fixture::ROOT).
//! - [`run`]: the harness behind [`main!`], and [`check`] and
//!   [`check_with`].
//! - [`report`]: how a run writes its outcomes: the rich, quiet and JSON
//!   reports.
//! - [`tutorial`]: the tutorial, ported from minigun-py's.
//!
//! # Optional Cargo features
//!
//! Default features are empty (`default = []`), keeping the core crate
//! std-only with zero extra runtime dependencies:
//!
//! - `rand_core`: implements `rand_core::TryRng` (and `rand_core::Rng`) and
//!   `rand_core::SeedableRng` for [`Rng`].
//! - `arbitrary`: adds `generate::from_arbitrary` and
//!   `generate::from_arbitrary_bytes` for `arbitrary::Arbitrary` types.
//! - `jiff`: adds `generate::jiff` (`dates`, `datetimes`, `timestamps`) and
//!   [`Generate`] impls for `jiff::civil::Date`, `DateTime`, and `Timestamp`.
//! - `chrono`: adds `generate::chrono` (`dates`, `datetimes`,
//!   `utc_datetimes`) and [`Generate`] impls for `chrono::NaiveDate`,
//!   `NaiveDateTime`, and `DateTime<Utc>`.
//!
//! Optional feature crates (`rand_core`, `arbitrary`, `jiff`, `chrono`) are
//! public dependencies when enabled; their semver compatibility follows the
//! respective upstream crate (including 0.x ecosystem crates such as
//! `rand_core` and `chrono`).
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
//! budget and fixes the seed; `cargo test --test props sort` runs only
//! the properties whose descriptions contain `sort`. The [`run`] module
//! lists every flag.

#![cfg_attr(docsrs, feature(doc_cfg))]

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

mod atomic;
pub mod budget;
pub mod cardinality;
pub mod changes;
pub mod fixture;
pub mod float;
pub mod footprint;
pub mod generate;
pub mod integer;
mod json;
mod layout;
mod parallel;
mod process;
pub mod regressions;
pub mod report;
pub mod rng;
pub mod run;
pub mod search;
pub mod shrink;
pub mod specify;
pub mod stateful;
pub mod stream;
pub mod tutorial;
mod wire;

#[cfg(test)]
mod testing;

pub use cardinality::Cardinality;
pub use float::Float;
pub use generate::{Generate, Generator};
pub use integer::Integer;
pub use rng::Rng;
pub use run::{CheckOptions, check, check_with, check_with_seed};
pub use search::{Failure, Verdict, assume, cover, discard, label};
pub use shrink::Dissection;
pub use specify::{
    Outcome, Prop, Spec, async_prop, async_prop_with, block_on, neg, prop,
};

/// A property written as a function of its arguments: `#[prop("desc")]`
/// turns `fn name(args) -> V` (or `async fn name(args) -> V`) into
/// `fn name() -> Spec`.
///
/// The function's parameters are the law's arguments. Each is drawn from
/// the generator its type gives through [`Generate`], or from a generator
/// named in the attribute; `attempts = n` declares the property's
/// attempts (see [`Prop::attempts`]). An `async fn` law is driven with
/// [`block_on`] by default, or with a caller-supplied executor via
/// `runner = expr` (for example `runner = move |fut| handle.block_on(fut)`).
/// The law returns a [`Verdict`] (`bool`, `()` or `Result<(), E>`), and a
/// panic is a failure, as with [`prop()`]. This attribute shares its name
/// with that function, which it expands to; `use minigun::prop` imports
/// both.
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
/// // An async law driven by minigun::block_on (or `runner = expr`).
/// #[prop("async non-negative square", x = int_range(-100, 100))]
/// async fn async_square(x: i32) -> bool {
///     x * x >= 0
/// }
///
/// fn spec() -> Spec {
///     conj![len_concat(), sort_idempotent(), async_square()]
/// }
/// # minigun::check(spec());
/// ```
///
/// - A parameter of type `&str`, `&[T]` or `&T` draws a `String`, a
///   `Vec<T>` or a `T` and the law borrows it; a named generator for it
///   draws that owned type. A borrowed parameter's lifetime is left out.
/// - Several parameters are drawn as a tuple and shrunk as one; a single
///   parameter is drawn alone, and a law without parameters is evaluated
///   once per attempt. A counterexample shows each argument by its
///   parameter's name (`xs = [0]`), by its pattern's text for a pattern
///   parameter, or as `_` and its position (`_1`) for a wildcard.
/// - The function keeps its visibility and attributes and is marked
///   `#[must_use]`. A property left out of its module's `conj![...]` is
///   unused code, which the compiler reports; `#[allow(dead_code)]`
///   parks one. Lint levels apply to the law's body too, and `expect` to
///   the body only.
/// - A named generator is an expression evaluated each time the function
///   is called. A parameter written as a pattern (`(a, b): (u8, u8)`)
///   cannot be given one, nor can parameters named `attempts` or
///   `runner`, since those names declare the attempts and async runner.
/// - The law is a nested function, so it cannot name `Self` or the
///   generics of an enclosing `impl`, and the expansion names the crate
///   `::minigun`, so the dependency must not be renamed.
///
/// The expansion is refused, with a compile error, for a description
/// that is not a string literal, a generator naming no parameter or given
/// twice, `runner = ...` on a non-`async` function, more than twelve
/// parameters, a `&mut` parameter or one with a lifetime, `#[test]`, and
/// for methods and generic, `const`, `unsafe` or `extern` functions. A
/// parameter whose type has no [`Generate`] impl and no named generator
/// fails to compile at that type.
#[doc(inline)]
pub use minigun_macros::prop;

#[doc(hidden)]
pub use minigun_macros::__conj;

/// Derives [`Generate`](trait@Generate) for a struct or enum: its
/// default generator, drawn from its fields' generators.
///
/// A struct draws its fields as a tuple, shrinking as
/// [`tuples`](generate::tuples) does, and builds itself from them. An
/// enum draws a variant with [`choice`](generate::choice), or with
/// [`weighted_choice`](generate::weighted_choice) when a variant declares
/// a weight, then that
/// variant's fields; a value shrinks within its variant, never into
/// another. Each type parameter is bound by `Generate`, even one used
/// only in a `PhantomData`, as std's derives do; write the impl by hand
/// when that bound is unwanted.
///
/// - `#[generate(with = expr)]` on a field draws it from `expr`, a
///   generator of the field's type.
/// - `#[generate(weight = n)]` on a variant, an integer literal, weighs
///   it; variants without one weigh 1, and weight 0 never draws it.
///
/// The generator is built once per thread and shared, so a `with`
/// expression is evaluated once per thread: it should only build a
/// generator, without side effects or state read at run time. It must
/// not draw from the type's own generator while building it, which
/// recurses without end; referring to it (as
/// `boxes(Self::generator())` does) is fine.
///
/// ```
/// use minigun::generate::int_range;
/// use minigun::{Generate, Rng};
///
/// #[derive(Clone, Debug, Generate)]
/// struct Point {
///     #[generate(with = int_range(-10, 10))]
///     x: i32,
///     y: u8,
/// }
///
/// #[derive(Clone, Debug, Generate)]
/// enum Shape {
///     Dot(Point),
///     #[generate(weight = 3)]
///     Segment { from: Point, to: Point },
/// }
///
/// let shape = Shape::generator().sample(&mut Rng::seed(1)).unwrap().head;
/// # let _ = shape;
/// assert!(minigun::generate::examples(&Point::generator(), 20, 1)
///     .iter()
///     .all(|p| (-10..=10).contains(&p.x)));
/// ```
///
/// A type may contain itself, through a `Box`, `Vec` or other
/// container, or contain another derived type that contains it. Its
/// generator refers back to itself, so the generator is a finite
/// structure (and its cardinality infinite). Weigh the variants so that
/// a value has fewer than one recursive child on average, counting a
/// `Vec<Self>` field as the mean length of [`vecs`](generate::vecs):
/// at one or more, drawn values have no finite mean size and a draw may
/// never end, and the time budget cannot interrupt a draw.
///
/// ```
/// use minigun::{Generate, Rng};
///
/// #[derive(Clone, Debug, Generate)]
/// enum Tree {
///     // Three leaves to each node: half a child per value on average.
///     #[generate(weight = 3)]
///     Leaf(u8),
///     Node(Box<Tree>, Box<Tree>),
/// }
///
/// let trees = minigun::generate::examples(&Tree::generator(), 50, 7);
/// assert_eq!(trees.len(), 50);
/// ```
///
/// The derive is refused, with a compile error, for unions, enums
/// without variants, whose variants all weigh 0 or whose weights add up
/// past `u64::MAX`, types with lifetime parameters, and `with` or
/// `weight` in the wrong place, given twice, or unknown options.
#[doc(inline)]
pub use minigun_macros::Generate;

/// The `main` of a property-testing target: runs the given modules with
/// a time budget in seconds, which `--time-budget` overrides.
///
/// Each module is a module name in scope with a `pub fn spec() -> Spec`,
/// and may carry attributes such as `#[cfg(feature = "...")]`.
/// The budget is a number that converts to `f64` without loss: an integer
/// or float literal, or an `i32`, `u32`, `f32` or `f64`.
///
/// Optional keys may appear in any order between `time_budget = ...` and
/// `modules = [...]`:
///
/// - `regressions = "DIR"`, a `&str`: keeps regressions files in `DIR` on
///   every run, as `--regressions DIR` does, so a plain `cargo test`, or a
///   runner that does not pass your flags on, such as cargo-nextest, replays
///   recorded failures; `--regressions` on the command line overrides it. A
///   relative directory is relative to the current directory, the package's
///   root under `cargo test` and cargo-nextest;
///   `concat!(env!("CARGO_MANIFEST_DIR"), "/tests/regressions")` gives an
///   absolute one. Give each target its own directory: files are named by
///   module, two targets may have modules of one name, and a file named
///   after no module of the target fails its runs.
/// - `processes = true`, a `bool`: runs each property in a freshly spawned
///   worker process by default, catching and shrinking aborts, stack
///   overflows, `exit`, and FFI crashes and capturing law `stdout`/`stderr`;
///   `--worker-mode threads|processes` on the command line overrides it.
/// - `attempt_timeout = SECONDS`, a number converting to `f64` without loss:
///   kills and shrinks any evaluation running longer than `SECONDS` in
///   process mode (requires `processes = true`); `--attempt-timeout` on the
///   command line overrides it.
///
/// # Panics
///
/// At run time, when `regressions` is empty, `attempt_timeout` is given
/// without `processes = true`, or `attempt_timeout` is not a positive
/// finite number of seconds.
/// The target must declare `harness = false`. See [`run`] for the flags.
///
/// ```no_run
/// # mod arithmetic {
/// #     pub fn spec() -> minigun::Spec {
/// #         minigun::prop("t", minigun::generate::bools(), |_: bool| true).into()
/// #     }
/// # }
/// minigun::main!(
///     time_budget = 10,
///     regressions = "tests/regressions",
///     processes = true,
///     attempt_timeout = 2,
///     modules = [arithmetic],
/// );
/// ```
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
        $($rest:tt)+
    ) => {
        $crate::main!(
            @parse $crate::run::MainOptions::new(), $budget; [_, _, _];
            $($rest)+
        );
    };
    (
        @parse $opts:expr, $budget:expr; [seen, $proc:tt, $to:tt];
        regressions = $regressions:expr,
        $($rest:tt)+
    ) => {
        ::core::compile_error!(
            "duplicate `regressions` option in `minigun::main!`"
        );
    };
    (
        @parse $opts:expr, $budget:expr; [_, $proc:tt, $to:tt];
        regressions = $regressions:expr,
        $($rest:tt)+
    ) => {
        $crate::main!(
            @parse
            $opts.regressions({
                let regressions: &::core::primitive::str = $regressions;
                regressions
            }),
            $budget; [seen, $proc, $to];
            $($rest)+
        );
    };
    (
        @parse $opts:expr, $budget:expr; [$reg:tt, seen, $to:tt];
        processes = $processes:expr,
        $($rest:tt)+
    ) => {
        ::core::compile_error!(
            "duplicate `processes` option in `minigun::main!`"
        );
    };
    (
        @parse $opts:expr, $budget:expr; [$reg:tt, _, $to:tt];
        processes = $processes:expr,
        $($rest:tt)+
    ) => {
        $crate::main!(
            @parse
            $opts.processes({
                let processes: ::core::primitive::bool = $processes;
                processes
            }),
            $budget; [$reg, seen, $to];
            $($rest)+
        );
    };
    (
        @parse $opts:expr, $budget:expr; [$reg:tt, $proc:tt, seen];
        attempt_timeout = $timeout:expr,
        $($rest:tt)+
    ) => {
        ::core::compile_error!(
            "duplicate `attempt_timeout` option in `minigun::main!`"
        );
    };
    (
        @parse $opts:expr, $budget:expr; [$reg:tt, $proc:tt, _];
        attempt_timeout = $timeout:expr,
        $($rest:tt)+
    ) => {
        $crate::main!(
            @parse
            $opts.attempt_timeout(::core::primitive::f64::from($timeout)),
            $budget; [$reg, $proc, seen];
            $($rest)+
        );
    };
    (
        @parse $opts:expr, $budget:expr; [$reg:tt, $proc:tt, $to:tt];
        modules = [$($(#[$meta:meta])* $module:ident),* $(,)?] $(,)?
    ) => {
        fn main() -> ::std::process::ExitCode {
            $crate::run::main_with_options(
                &[$($(#[$meta])* (
                    ::core::stringify!($module),
                    $module::spec as fn() -> $crate::Spec,
                )),*],
                ::core::primitive::f64::from($budget),
                &$opts,
            )
        }
    };
}
