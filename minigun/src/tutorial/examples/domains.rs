//! Bounded domains: float ranges, non-zero integers and strings.

use minigun::generate::{
    bounded_strings, float_range, ints, nonzero_int_range,
};
use minigun::{Spec, conj, prop};

#[prop(
    "Discount factors lie in the unit interval",
    rate = float_range(0.0, 0.25),
    years = float_range(0.0, 30.0)
)]
fn discount(rate: f64, years: f64) -> bool {
    let factor = (-rate * years).exp();
    0.0 < factor && factor <= 1.0
}

#[prop(
    "Euclidean division and remainder reconstruct the dividend",
    dividend = ints::<i32>(),
    divisor = nonzero_int_range(-100, 100)
)]
fn div_rem(dividend: i32, divisor: i32) -> bool {
    let (dividend, divisor) = (i64::from(dividend), i64::from(divisor));
    let (quotient, remainder) =
        (dividend.div_euclid(divisor), dividend.rem_euclid(divisor));
    quotient * divisor + remainder == dividend
}

#[prop(
    "Ticker symbols survive a round trip through lower case",
    symbol = bounded_strings(1, 5, "ABCDEFGHIJKLMNOPQRSTUVWXYZ")
)]
fn ticker(symbol: String) -> bool {
    symbol.to_lowercase().to_uppercase() == symbol
        && (1..=5).contains(&symbol.len())
}

pub fn spec() -> Spec {
    conj![discount(), div_rem(), ticker()]
}

fn main() {
    minigun::check(spec());
}
