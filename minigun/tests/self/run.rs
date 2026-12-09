//! Properties of `minigun::run`: `check`, `check_with_seed`, `check_with`,
//! `CheckOptions`, and `MainOptions` / `main_with_options` validation.
//!
//! Every property here avoids letting `check*` print failing output to
//! stdout, so `tests/self --output json` stays valid JSON.

use std::path::PathBuf;

use minigun::generate::{
    bools, bounded_strings, choice, constant, float_range, int_range,
};
use minigun::run::{MainOptions, main_with_options};
use minigun::{
    CheckOptions, Spec, check, check_with, check_with_seed, conj, prop,
};

use crate::support::{panic_message, seeds};

const LOWERCASE: &str = "abcdefghijklmnopqrstuvwxyz";

#[minigun::prop(
    "check, check_with_seed, and check_with succeed quietly on holding specs",
    seed = seeds(),
    verbose = bools(),
    attempts = 50
)]
fn check_holding(seed: u64, verbose: bool) -> bool {
    let spec = || {
        prop("bounded", int_range(-10i32, 10), |x: i32| x.abs() <= 10)
            .attempts(5)
    };
    check(spec());
    check_with_seed(spec(), seed);
    check_with(spec(), &CheckOptions::new().seed(seed).verbose(verbose));
    true
}

#[minigun::prop(
    "check variants refuse duplicate descriptions before running",
    seed = seeds(),
    desc = bounded_strings(1, 10, LOWERCASE),
    attempts = 40
)]
fn check_refuses_duplicate_descriptions(seed: u64, desc: String) -> bool {
    let dup = || {
        conj![
            prop(desc.clone(), constant(0u8), |_: u8| true),
            prop(desc.clone(), constant(0u8), |_: u8| true),
        ]
    };
    let m1 = panic_message(|| check(dup()));
    let m2 = panic_message(|| check_with_seed(dup(), seed));
    let m3 = panic_message(|| {
        check_with(dup(), &CheckOptions::new().seed(seed).verbose(true));
    });
    let expected = |m: Option<String>| {
        m.is_some_and(|s| s.contains("Duplicate property description"))
    };
    expected(m1) && expected(m2) && expected(m3)
}

#[minigun::prop(
    "CheckOptions defaults, setters, and empty-path refusal",
    seed = seeds(),
    verbose = bools(),
    file = bounded_strings(1, 12, LOWERCASE)
)]
fn check_options_contract(seed: u64, verbose: bool, file: String) -> bool {
    let defaults = CheckOptions::new();
    let built = CheckOptions::new()
        .seed(seed)
        .verbose(verbose)
        .regressions(&file);
    let empty_panic = panic_message(|| {
        let _ = CheckOptions::new().regressions("");
    });
    defaults.seed.is_none()
        && !defaults.verbose
        && defaults.regressions.is_none()
        && built.seed == Some(seed)
        && built.verbose == verbose
        && built.regressions == Some(PathBuf::from(file))
        && empty_panic.is_some_and(|m| m.contains("empty path"))
}

#[minigun::prop(
    "MainOptions defaults, setters, and empty regressions refusal",
    dir = bounded_strings(1, 12, LOWERCASE),
    processes = bools(),
    timeout = float_range(0.01, 60.0)
)]
fn main_options_contract(dir: String, processes: bool, timeout: f64) -> bool {
    let defaults = MainOptions::new();
    let built = MainOptions::new()
        .regressions(&dir)
        .processes(processes)
        .attempt_timeout(timeout);
    let empty_builder = panic_message(|| {
        let _ = MainOptions::new().regressions("");
    });
    let empty_options = panic_message(|| {
        let mut opts = MainOptions::new();
        opts.regressions = Some(PathBuf::new());
        let _ = main_with_options(&[], 1.0, &opts);
    });
    defaults.regressions.is_none()
        && !defaults.processes
        && defaults.attempt_timeout.is_none()
        && built.regressions == Some(PathBuf::from(dir))
        && built.processes == processes
        && built.attempt_timeout == Some(timeout)
        && empty_builder.is_some_and(|m| m.contains("empty"))
        && empty_options.is_some_and(|m| m.contains("empty"))
}

#[minigun::prop(
    "main_with_options validates attempt_timeout preconditions",
    bad_timeout = choice(vec![
        constant(0.0),
        constant(-0.0),
        float_range(-100.0, -1e-9),
        constant(f64::NAN),
        constant(f64::INFINITY),
        constant(f64::NEG_INFINITY),
        constant(f64::MAX),
    ]),
    good_timeout = float_range(0.01, 60.0),
    attempts = 50
)]
fn main_with_options_timeout_validation(
    bad_timeout: f64,
    good_timeout: f64,
) -> bool {
    let no_processes = panic_message(|| {
        let opts = MainOptions::new().attempt_timeout(good_timeout);
        let _ = main_with_options(&[], 1.0, &opts);
    });
    let bad_value = panic_message(|| {
        let opts = MainOptions::new()
            .processes(true)
            .attempt_timeout(bad_timeout);
        let _ = main_with_options(&[], 1.0, &opts);
    });
    no_processes.is_some_and(|m| m.contains("processes = true"))
        && bad_value.is_some_and(|m| {
            m.contains("positive number of seconds") || m.contains("too long")
        })
}

pub fn spec() -> Spec {
    conj![
        check_holding(),
        check_refuses_duplicate_descriptions(),
        check_options_contract(),
        main_options_contract(),
        main_with_options_timeout_validation(),
    ]
}
