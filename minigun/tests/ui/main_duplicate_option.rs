// main! refuses duplicate optional keys.
mod arithmetic {
    pub fn spec() -> minigun::Spec {
        minigun::prop("t", minigun::generate::bools(), |_: bool| true).into()
    }
}

minigun::main!(
    time_budget = 1,
    processes = true,
    processes = false,
    modules = [arithmetic],
);
