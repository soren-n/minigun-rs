// A named generator of another type than its parameter's.
use minigun::prop;

#[prop("mismatched", x = minigun::generate::bools())]
fn mismatched(x: u8) -> bool {
    x < 3
}

fn main() {
    let _ = mismatched();
}
