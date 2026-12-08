// main!'s processes option is a bool.
mod arithmetic {
    pub fn spec() -> minigun::Spec {
        minigun::prop("t", minigun::generate::bools(), |_: bool| true).into()
    }
}

minigun::main!(time_budget = 1, processes = "yes", modules = [arithmetic]);
