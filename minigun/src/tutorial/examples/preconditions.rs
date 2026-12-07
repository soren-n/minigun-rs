//! Preconditions over several parameters, and declared attempts.

use minigun::generate::int_range;
use minigun::{Rng, Spec, assume, conj, prop};

#[prop(
    "Sides of a proper triangle have a positive area by Heron's formula",
    a = int_range(1, 20),
    b = int_range(1, 20),
    c = int_range(1, 20)
)]
fn heron(a: i64, b: i64, c: i64) -> bool {
    assume(a + b > c && a + c > b && b + c > a);
    // Sixteen times the squared area, in exact integers.
    (a + b + c) * (-a + b + c) * (a - b + c) * (a + b - c) > 0
}

#[prop("The mean of uniform samples is close to one half", attempts = 20)]
fn mean(rng: Rng) -> bool {
    // A statistical law: each attempt is a whole experiment, and the
    // tolerance is eleven standard errors, so a false alarm is negligible.
    let mut rng = rng;
    let mean = (0..1000).map(|_| rng.probability()).sum::<f64>() / 1000.0;
    (mean - 0.5).abs() < 0.1
}

pub fn spec() -> Spec {
    conj![heron(), mean()]
}

fn main() {
    minigun::check(spec());
}
