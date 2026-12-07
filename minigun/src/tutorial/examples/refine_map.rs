//! Refining generators with `map`: even and odd natural numbers.

use minigun::generate::{Generator, ints};
use minigun::{Spec, conj, prop};

fn even_natural() -> Generator<u64> {
    ints::<u32>().map(|i| 2 * u64::from(i))
}

fn odd_natural() -> Generator<u64> {
    ints::<u32>().map(|i| 2 * u64::from(i) + 1)
}

#[prop("Even natural numbers are even", n = even_natural())]
fn even_is_even(n: u64) -> bool {
    n.is_multiple_of(2)
}

#[prop("Odd natural numbers are odd", n = odd_natural())]
fn odd_is_odd(n: u64) -> bool {
    n % 2 == 1
}

pub fn spec() -> Spec {
    conj![even_is_even(), odd_is_odd()]
}

fn main() {
    minigun::check(spec());
}
