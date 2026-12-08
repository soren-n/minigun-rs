//! Helpers shared by the self-test modules.

use std::path::Path;

use minigun::fixture;
use minigun::generate::{Generator, constant, int_range};
use minigun::search::{Search, Verdict, find_counter_example};
use minigun::{Dissection, Failure, Rng};

/// Point the current thread's fixtures at a fresh root of their own, removed
/// with everything in it when `f` returns or unwinds.
///
/// A law that scans or clears its temporary fixtures then sees only its own,
/// even while other properties run beside it on worker threads.
pub fn isolated_fixtures<R>(f: impl FnOnce(&Path) -> R) -> R {
    fixture::scope(|| {
        let root = fixture::temporary_path()
            .expect("isolated fixture root is writable");
        fixture::with_root(&root, || f(&root))
    })
}

/// Seeds: every `u64`.
pub fn seeds() -> Generator<u64> {
    int_range(0, u64::MAX)
}

/// The first-failing-child search over a dissection: from a failing
/// root, move to the first alternative that fails until none does.
/// Returns the minimum and the number of evaluations.
pub fn first_failing<T: Clone + 'static>(
    root: Dissection<T>,
    fails: impl Fn(&T) -> bool,
) -> (T, usize) {
    let mut node = root;
    let mut evaluations = 0;
    'descend: loop {
        for child in &node.shrinks {
            evaluations += 1;
            if fails(&child.head) {
                node = child;
                continue 'descend;
            }
        }
        return (node.head, evaluations);
    }
}

/// A search of `max_attempts` attempts from a source seeded with `seed`,
/// with no deadlines.
pub fn search<A, V>(
    seed: u64,
    generator: &Generator<A>,
    max_attempts: usize,
    law: impl Fn(A) -> V,
) -> Search
where
    A: Clone + std::fmt::Debug + 'static,
    V: Verdict,
{
    find_counter_example(
        &mut Rng::seed(seed),
        law,
        generator,
        max_attempts,
        None,
        None,
        None,
    )
}

/// The heads of a dissection's immediate alternatives.
pub fn heads<T: 'static>(dissection: &Dissection<T>) -> Vec<T> {
    dissection.shrinks.iter().map(|child| child.head).collect()
}

/// Samples from `generator`, discards skipped, up to `count` of them.
pub fn samples<T: Clone + 'static>(
    generator: &Generator<T>,
    seed: u64,
    count: usize,
) -> Vec<Dissection<T>> {
    let mut rng = Rng::seed(seed);
    (0..count)
        .filter_map(|_| generator.sample(&mut rng))
        .collect()
}

/// Every node of `node`'s tree to `depth` levels satisfies `holds`.
pub fn every_node<T: 'static>(
    node: &Dissection<T>,
    depth: u32,
    holds: &impl Fn(&T) -> bool,
) -> bool {
    holds(&node.head)
        && (depth == 0
            || node
                .shrinks
                .iter()
                .all(|child| every_node(&child, depth - 1, holds)))
}

/// The message of the panic `f` raises, or `None` when it returns. A
/// search of one attempt catches the panic, so nothing is printed.
pub fn panic_message(f: impl Fn()) -> Option<String> {
    match search(0, &constant(()), 1, |()| f())
        .counter_example?
        .failure
    {
        Failure::Panic { message, .. } => Some(message),
        _ => None,
    }
}
