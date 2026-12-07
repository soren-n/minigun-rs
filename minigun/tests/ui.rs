//! The compile errors of `#[prop]`, `#[derive(Generate)]` and `main!`, each case
//! in `tests/ui/` with its expected output beside it.
//!
//! The expected output is the compiler's, so a new Rust release may
//! change it: CI runs these on stable only. After checking a difference,
//! regenerate the files with `TRYBUILD=overwrite cargo test -p minigun
//! --test ui`.

#[test]
fn compile_errors() {
    trybuild::TestCases::new().compile_fail("tests/ui/*.rs");
}
