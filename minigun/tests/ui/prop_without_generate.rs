// A parameter whose type has no `Generate` impl and no named generator.
use minigun::prop;

#[derive(Clone, Debug)]
struct Opaque;

#[prop("opaque values")]
fn opaque(_x: Opaque) -> bool {
    true
}

fn main() {
    let _ = opaque();
}
