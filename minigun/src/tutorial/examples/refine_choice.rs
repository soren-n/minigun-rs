//! Refining generators with choice: an arithmetic expression tree.

use minigun::generate::{
    Generator, int_range, ints, lazy, tuples, weighted_choice,
};
use minigun::{Spec, prop};

#[derive(Clone, Debug)]
pub enum Arith {
    Number(i64),
    Plus(Box<Arith>, Box<Arith>),
    Minus(Box<Arith>, Box<Arith>),
    Times(Box<Arith>, Box<Arith>),
    Divide(Box<Arith>, Box<Arith>),
}

/// The generator of `node` over two subtrees drawn from `sub`.
fn binary(
    sub: &Generator<Arith>,
    node: fn(Box<Arith>, Box<Arith>) -> Arith,
) -> Generator<Arith> {
    tuples((sub.clone(), sub.clone()))
        .map(move |(left, right)| node(Box::new(left), Box::new(right)))
}

fn sized_arith(size: u64) -> Generator<Arith> {
    let number = ints().map(Arith::Number);
    if size == 0 {
        return number;
    }
    let half = size / 2;
    let sub = lazy(move || sized_arith(half));
    weighted_choice(vec![
        (1, number),
        (half, binary(&sub, Arith::Plus)),
        (half, binary(&sub, Arith::Minus)),
        (half, binary(&sub, Arith::Times)),
        (half, binary(&sub, Arith::Divide)),
    ])
}

fn arith() -> Generator<Arith> {
    int_range(0, 100).bind(sized_arith)
}

fn leaves(expr: &Arith) -> usize {
    match expr {
        Arith::Number(_) => 1,
        Arith::Plus(left, right)
        | Arith::Minus(left, right)
        | Arith::Times(left, right)
        | Arith::Divide(left, right) => leaves(left) + leaves(right),
    }
}

#[prop("An arithmetic expression has at least one number", expr = arith())]
fn has_a_number(expr: Arith) -> bool {
    leaves(&expr) >= 1
}

pub fn spec() -> Spec {
    has_a_number()
}

fn main() {
    minigun::check(spec());
}
