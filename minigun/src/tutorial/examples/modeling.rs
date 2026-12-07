//! Modeling: programs over a stack interface, evaluated against a model.

use std::collections::BTreeMap;
use std::fmt::Debug;
use std::rc::Rc;

use minigun::generate::{Generator, int_range, ints};
use minigun::shrink::{self, Trimmer};
use minigun::stream::Stream;
use minigun::{Cardinality, Spec, prop};

// The reference model: a stack as a vector, used by value.
fn model_init<T>() -> Vec<T> {
    Vec::new()
}

fn model_push<T: Clone>(stack: &[T], item: T) -> Vec<T> {
    let mut stack = stack.to_vec();
    stack.push(item);
    stack
}

fn model_pop<T: Clone>(stack: &[T]) -> (Vec<T>, T) {
    let (item, rest) = stack.split_last().expect("pop of a non-empty stack");
    (rest.to_vec(), item.clone())
}

// Every operation makes a new stack version, numbered so that later
// operations can refer to it.
#[derive(Clone, Debug, PartialEq)]
pub enum StackOp<T> {
    Init {
        after: usize,
    },
    Push {
        before: usize,
        after: usize,
        item: T,
    },
    Pop {
        before: usize,
        after: usize,
    },
}

pub type StackProg<T> = Vec<StackOp<T>>;

/// Drop one operation, later operations first.
fn drop_one<T: Clone + 'static>(prog: &StackProg<T>) -> Stream<StackProg<T>> {
    let prog = prog.clone();
    Stream::new(move || {
        let prog = prog.clone();
        (0..prog.len()).rev().map(move |index| {
            let mut shorter = prog.clone();
            shorter.remove(index);
            shorter
        })
    })
}

fn stack_prog_generator<T: Clone + 'static>(
    values: &Generator<T>,
    size: usize,
) -> Generator<StackProg<T>> {
    let values = values.clone();
    Generator::new(Cardinality::INFINITE, move |rng| {
        let mut prog = Vec::new();
        let mut stacks = 0;
        let mut nonempty = Vec::new();
        for fuel in (1..=size).rev() {
            if stacks == 0 && fuel < 2 {
                break;
            }
            let mut ops = vec!["init"];
            if stacks > 0 {
                ops.push("push");
            }
            if !nonempty.is_empty() {
                ops.push("pop");
            }
            let after = stacks;
            match *rng.choice(&ops) {
                "init" => prog.push(StackOp::Init { after }),
                "push" => {
                    let before = rng.draw_int(0, stacks - 1);
                    let item = values.sample(rng)?.head;
                    prog.push(StackOp::Push {
                        before,
                        after,
                        item,
                    });
                    nonempty.push(after);
                }
                _ => {
                    let before = *rng.choice(&nonempty);
                    prog.push(StackOp::Pop { before, after });
                }
            }
            stacks += 1;
        }
        prog.push(StackOp::Init { after: stacks });
        let trimmers: [Trimmer<StackProg<T>>; 1] = [Rc::new(drop_one)];
        Some(shrink::unfold(prog, &trimmers))
    })
}

fn stack_prog<T: Clone + 'static>(
    values: Generator<T>,
) -> Generator<StackProg<T>> {
    int_range(0, 30).bind(move |size| stack_prog_generator(&values, size))
}

/// Run a program on the model and the implementation side by side;
/// whether every popped item agrees. An operation on a stack version
/// that a shrunk program no longer makes panics, a failure of another
/// kind, which shrinking does not take for this one.
fn evaluate_stack_prog<S, T: Clone + PartialEq>(
    init: fn() -> S,
    push: fn(S, T) -> S,
    pop: fn(S) -> (S, T),
    prog: &StackProg<T>,
) -> bool
where
    S: Clone,
{
    let mut models: BTreeMap<usize, Vec<T>> = BTreeMap::new();
    let mut impls: BTreeMap<usize, S> = BTreeMap::new();
    for op in prog {
        match op {
            StackOp::Init { after } => {
                models.insert(*after, model_init());
                impls.insert(*after, init());
            }
            StackOp::Push {
                before,
                after,
                item,
            } => {
                models
                    .insert(*after, model_push(&models[before], item.clone()));
                impls.insert(*after, push(impls[before].clone(), item.clone()));
            }
            StackOp::Pop { before, after } => {
                let (model, model_item) = model_pop(&models[before]);
                let (stack, impl_item) = pop(impls[before].clone());
                models.insert(*after, model);
                impls.insert(*after, stack);
                if model_item != impl_item {
                    return false;
                }
            }
        }
    }
    true
}

// The implementation under test: a stack as a vector, used by value.
fn push<A>(mut xs: Vec<A>, x: A) -> Vec<A> {
    xs.push(x);
    xs
}

fn pop<A>(mut xs: Vec<A>) -> (Vec<A>, A) {
    let x = xs.pop().expect("pop requires a non-empty stack");
    (xs, x)
}

#[prop("Stack implementation matches model", prog = stack_prog(ints()))]
fn stack_model(prog: StackProg<i64>) -> bool {
    evaluate_stack_prog(Vec::new, push, pop, &prog)
}

pub fn spec() -> Spec {
    stack_model()
}

fn main() {
    minigun::check(spec());
}
