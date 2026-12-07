// A property left out of every `conj![...]` is unused code.
#![deny(dead_code)]

use minigun::prop;

#[prop("never listed")]
fn never_listed(x: u8) -> bool {
    x < 3
}

fn main() {}
