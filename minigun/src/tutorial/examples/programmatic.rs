//! Running specifications programmatically.

use minigun::generate::ints;
use minigun::specify::{
    self, Allowance, Example, Observer, Outcome, SpecificationError,
};
use minigun::{Prop, Spec, conj, prop};

#[prop(
    "Addition is commutative",
    x = ints::<i32>(),
    y = ints::<i32>()
)]
fn commutative(x: i32, y: i32) -> bool {
    x.wrapping_add(y) == y.wrapping_add(x)
}

#[prop(
    "Multiplication distributes over addition",
    x = ints::<i32>(),
    y = ints::<i32>(),
    z = ints::<i32>()
)]
fn distributes(x: i32, y: i32, z: i32) -> bool {
    x.wrapping_mul(y.wrapping_add(z))
        == x.wrapping_mul(y).wrapping_add(x.wrapping_mul(z))
}

pub fn spec() -> Spec {
    conj![commutative(), distributes()]
}

/// Keeps the outcomes, giving every property 200 attempts.
struct Collect(Vec<Outcome>);

impl Observer for Collect {
    fn allowance(&mut self, _prop: &Prop) -> Allowance {
        Allowance {
            max_attempts: 200,
            deadline: None,
            shrink_deadline: None,
        }
    }

    fn on_outcome(&mut self, outcome: &Outcome) {
        self.0.push(outcome.clone());
    }
}

/// Drive the evaluator directly and keep the structured outcomes.
pub fn collect_outcomes() -> Result<Vec<Outcome>, SpecificationError> {
    let mut collect = Collect(Vec::new());
    specify::evaluate(42, &spec(), &mut collect)?;
    Ok(collect.0)
}

/// The arguments of the first three attempts of the first property in a
/// run seeded with 42, as `--examples 3 --seed 42` shows them.
pub fn first_examples() -> Result<Vec<Example>, SpecificationError> {
    let spec = spec();
    let first = specify::collect(&spec)[0];
    specify::first_arguments(first, 42, 3)
}

fn main() {
    for outcome in collect_outcomes().expect("descriptions are unique") {
        let verdict = if outcome.holds { "held" } else { "failed" };
        println!("{} {verdict}", outcome.desc);
    }
    for example in first_examples().expect("the generators draw") {
        println!("{}", example.args);
    }
    minigun::check_with_seed(spec(), 42);
}
