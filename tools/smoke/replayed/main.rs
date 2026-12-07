//! `main!` with a regressions directory: a failure is recorded there and
//! replayed by later runs without `--regressions`. The property fails
//! only when `SMOKE_FAIL` is set, so the run of every target passes.

mod sets {
    use minigun::generate::{int_range, vecs};
    use minigun::{Spec, prop};

    pub fn spec() -> Spec {
        prop(
            "a sorted set keeps the length, unless asked to fail",
            vecs(int_range(0u8, 9)),
            |xs: Vec<u8>| {
                std::env::var_os("SMOKE_FAIL").is_none()
                    || smoke::sorted_set(&xs).len() == xs.len()
            },
        )
        .into()
    }
}

minigun::main!(
    time_budget = 1,
    regressions = "target/smoke-main-regressions",
    modules = [sets],
);
