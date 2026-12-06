//! Helpers for the crate's unit tests.

use crate::shrink::Dissection;

/// The heads of a dissection's immediate alternatives, in order.
pub(crate) fn heads<T: 'static>(dissection: &Dissection<T>) -> Vec<T> {
    dissection.shrinks.iter().map(|child| child.head).collect()
}

/// The first-failing-child search: from a failing root, move to the
/// first alternative that fails until none does. Returns the minimum and
/// the number of evaluations.
pub(crate) fn first_failing<T: Clone + 'static>(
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
