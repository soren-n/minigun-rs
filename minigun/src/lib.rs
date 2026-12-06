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

pub mod cardinality;
pub mod integer;
pub mod rng;
pub mod shrink;
pub mod stream;

pub use cardinality::Cardinality;
pub use integer::Integer;
pub use rng::Rng;
pub use shrink::Dissection;
