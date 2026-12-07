// A named generator that names no parameter, or a pattern parameter.
// Full paths: an import used only in a refused attribute is unused.
use minigun::prop;

#[prop("misnamed", y = minigun::generate::int_range(0, 9))]
fn misnamed(x: i32) -> bool {
    x < 10
}

#[prop("pattern", a = minigun::generate::int_range(0, 9))]
fn pattern((a, b): (i32, i32)) -> bool {
    a + b < 20
}

fn main() {
    let _ = (misnamed(), pattern());
}
