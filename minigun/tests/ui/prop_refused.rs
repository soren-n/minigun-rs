// Functions a property cannot be, and arguments it cannot take.
use minigun::prop;

#[prop("constant")]
const fn constant(x: u8) -> bool {
    x < 3
}

#[prop("runner on sync", runner = minigun::block_on)]
fn sync_runner(x: u8) -> bool {
    x < 3
}

#[prop("generic")]
fn generic<T: Clone>(_x: T) -> bool {
    true
}

#[prop("mutable borrow")]
fn mutable(x: &mut u8) -> bool {
    *x < 3
}

#[prop("a test")]
#[test]
fn a_test(x: u8) -> bool {
    x < 3
}

#[prop(description)]
fn undescribed(x: u8) -> bool {
    x < 3
}

fn main() {}
