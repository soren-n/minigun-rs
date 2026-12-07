// main!'s regressions directory is a &str.
mod arithmetic {
    pub fn spec() -> minigun::Spec {
        minigun::prop("t", minigun::generate::bools(), |_: bool| true).into()
    }
}

minigun::main!(time_budget = 1, regressions = 3, modules = [arithmetic]);
