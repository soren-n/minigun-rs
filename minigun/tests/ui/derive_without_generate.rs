// A field whose type has no `Generate` impl and no named generator.
use minigun::Generate;

#[derive(Clone, Debug)]
struct Opaque;

#[derive(Clone, Debug, Generate)]
struct Holder {
    inner: Opaque,
}

fn main() {
    let _ = Holder::generator();
}
