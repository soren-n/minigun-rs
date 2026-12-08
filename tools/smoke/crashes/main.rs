//! `main!` with `processes = true`, `attempt_timeout`, and `regressions`:
//! aborts only when `SMOKE_CRASH` is set, so plain `cargo test` passes while
//! `tools/smoke/run.sh` verifies crash shrinking, captured output, and `-r`
//! replay end to end.

mod boom {
    use std::io::Write as _;

    use minigun::generate::int_range;
    use minigun::{Spec, prop};

    pub fn spec() -> Spec {
        prop("stays small, unless asked to crash", int_range(0, 200), |x: i32| {
            if std::env::var_os("SMOKE_CRASH").is_some() && x >= 10 {
                println!("SMOKE_BOOM_STDOUT x={x}");
                let _ = std::io::stdout().flush();
                std::process::abort();
            }
            true
        })
        .attempts(100)
        .into()
    }
}

minigun::main!(
    time_budget = 2,
    regressions = "target/smoke-process-regressions",
    processes = true,
    attempt_timeout = 1,
    modules = [boom],
);
