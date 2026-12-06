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

// A failing law is caught by unwinding; under panic = "abort" it would
// end the process instead of being reported and shrunk.
#[cfg(panic = "abort")]
compile_error!(
    "minigun requires panic = \"unwind\": under panic = \"abort\" a \
     failing law aborts the process instead of being caught and shrunk"
);

pub mod budget;
pub mod cardinality;
pub mod generate;
pub mod integer;
pub mod rng;
pub mod search;
pub mod shrink;
pub mod specify;
pub mod stream;

#[cfg(test)]
mod testing;

pub use cardinality::Cardinality;
pub use generate::Generator;
pub use integer::Integer;
pub use rng::Rng;
pub use search::{Failure, Verdict, assume, discard};
pub use shrink::Dissection;
pub use specify::{Outcome, Prop, Spec, neg, prop};
