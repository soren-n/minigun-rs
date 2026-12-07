// A named generator of another type than its field's.
use minigun::Generate;

#[derive(Clone, Debug, Generate)]
struct Holder {
    #[generate(with = minigun::generate::bools())]
    x: u8,
}

fn main() {
    let _ = Holder::generator();
}
