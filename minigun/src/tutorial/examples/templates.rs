//! Template specifications: a stack specification instantiated for
//! vectors.

use std::fmt::Debug;

use minigun::generate::{Generator, constant, ints, tuples, vecs};
use minigun::{Spec, conj, prop};

// A specification of stacks, for any stack type `S` of items `A`: the
// operations are plain functions, which the laws move into their
// closures.
pub fn stack<S, A>(
    items: &Generator<A>,
    stacks: &Generator<S>,
    initial: S,
    length: fn(&S) -> usize,
    push: fn(S, A) -> S,
    pop: fn(S) -> (A, S),
) -> Spec
where
    S: Clone + Debug + PartialEq + 'static,
    A: Clone + Debug + PartialEq + 'static,
{
    let initial_empty =
        prop("Initial stack is empty", constant(initial), move |s: S| {
            length(&s) == 0
        });
    let push_inc = prop(
        "Stack push increments size",
        tuples((stacks.clone(), items.clone())),
        move |(s, a): (S, A)| length(&push(s.clone(), a)) == length(&s) + 1,
    );
    let pop_dec =
        prop("Stack pop decrements size", stacks.clone(), move |s: S| {
            if length(&s) == 0 {
                return true;
            }
            let (_, s1) = pop(s.clone());
            length(&s) - 1 == length(&s1)
        });
    let push_pop_inv = prop(
        "Stack push and pop are inverse",
        tuples((stacks.clone(), items.clone())),
        move |(s, a): (S, A)| {
            let (b, t) = pop(push(s.clone(), a.clone()));
            a == b && s == t
        },
    );
    conj![initial_empty, push_inc, pop_dec, push_pop_inv]
}

// An implementation of a stack of integers, as a vector used by value.
fn push(mut xs: Vec<i64>, x: i64) -> Vec<i64> {
    xs.push(x);
    xs
}

fn pop(mut xs: Vec<i64>) -> (i64, Vec<i64>) {
    let x = xs.pop().expect("pop requires a non-empty stack");
    (x, xs)
}

// A specification for the above implementation.
pub fn spec() -> Spec {
    stack(&ints(), &vecs(ints()), Vec::new(), Vec::len, push, pop)
}

fn main() {
    minigun::check(spec());
}
