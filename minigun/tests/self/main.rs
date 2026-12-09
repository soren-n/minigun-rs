//! minigun tests itself through its own harness: one module per library
//! module, plus `algebra`, end-to-end laws, and `examples`, the
//! tutorial's examples.
//!
//! ```text
//! cargo test -p minigun --test self -- --time-budget 30
//! cargo test -p minigun --test self -- --time-budget 30 --seed 42
//! ```

// A module's spec() lists all of its laws, so it runs long; laws compare
// counts with sizes in f64, all far below 2^52.
#![allow(clippy::too_many_lines, clippy::cast_precision_loss)]

mod algebra;
#[cfg(feature = "arbitrary")]
mod arbitrary_gen;
mod budget;
mod cardinality;
mod changes;
#[cfg(feature = "chrono")]
mod chrono_gen;
mod collections;
mod combinators;
mod derive;
mod examples;
mod fixture;
mod footprint;
mod generate;
#[cfg(feature = "jiff")]
mod jiff_gen;
mod macros;
mod model;
mod regressions;
mod report;
mod rng;
mod run;
mod search;
mod shrink;
mod specify;
mod stateful;
mod stream;
mod support;

minigun::main!(
    time_budget = 10,
    modules = [
        rng,
        stream,
        cardinality,
        shrink,
        generate,
        collections,
        combinators,
        #[cfg(feature = "arbitrary")]
        arbitrary_gen,
        #[cfg(feature = "jiff")]
        jiff_gen,
        #[cfg(feature = "chrono")]
        chrono_gen,
        macros,
        derive,
        model,
        search,
        specify,
        budget,
        regressions,
        footprint,
        changes,
        fixture,
        stateful,
        run,
        report,
        algebra,
        examples
    ]
);
