// A parameter whose type has a generator but no `Debug`: the error is
// reported at the parameter's type.
use minigun::generate::constant;
use minigun::prop;

#[derive(Clone)]
struct Opaque;

#[prop("without debug", o = constant(Opaque))]
fn opaque(n: u8, o: Opaque) -> bool {
    let _ = o;
    n < 3
}

fn main() {
    let _ = opaque();
}
