//! Properties of shrink trees and shrink orders.

use std::rc::Rc;

use minigun::generate::{bools, choice, constant, floats, int_range, vecs};
use minigun::shrink::{self, Trimmer, chunk_removals};
use minigun::stream::Stream;
use minigun::{Dissection, Spec, conj, prop};

use crate::support::{every_node, first_failing, heads};

/// Whether a bisection over `distance` took few enough evaluations: each
/// halves the interval, and the final node's alternatives are walked once
/// more, so at most 2 (log2(distance) + 2), as in minigun-py.
fn within_bisection_bound(evaluations: usize, distance: f64) -> bool {
    evaluations as f64 <= 2.0 * (distance.log2() + 2.0)
}

#[prop(
    "an integer shrink bisects to the exact boundary within 2 log2 evaluations",
    target = int_range(-1000i64, 1000),
    distance = int_range(1i64, 1_000_000),
    offset = int_range(0i64, 1_000_000),
    upward = bools()
)]
fn integer_bisects(
    target: i64,
    distance: i64,
    offset: i64,
    upward: bool,
) -> bool {
    // Anywhere from the target (offset 0) to the value.
    let offset = offset % (distance + 1);
    let sign = if upward { 1 } else { -1 };
    let value = target + sign * distance;
    let boundary = target + sign * offset;
    let fails = |x: &i64| {
        if upward {
            *x >= boundary
        } else {
            *x <= boundary
        }
    };
    let (minimum, evaluations) =
        first_failing(shrink::integer(target, value), fails);
    minimum == boundary && within_bisection_bound(evaluations, distance as f64)
}

#[prop(
    "integer shrinks bisect across the whole range of the widest types",
    a = int_range(i128::MIN, i128::MAX),
    b = int_range(i128::MIN, i128::MAX)
)]
fn integer_widest(a: i128, b: i128) -> bool {
    // From MAX toward MIN, failing at and above a; from 0
    // toward u128::MAX, failing at and below |b|: each finds
    // its boundary exactly, with no overflow.
    let (signed, signed_steps) =
        first_failing(shrink::integer(i128::MIN, i128::MAX), |x| *x >= a);
    let (unsigned, _) = first_failing(shrink::integer(u128::MAX, 0), |x| {
        *x <= b.unsigned_abs()
    });
    signed == a
        && unsigned == b.unsigned_abs()
        && within_bisection_bound(signed_steps, 2f64.powi(128))
}

#[prop(
    "every node of an integer shrink tree lies between target and root",
    target = int_range(-50, 50),
    value = int_range(-500, 500)
)]
fn integer_nodes_between(target: i32, value: i32) -> bool {
    let (low, high) = (target.min(value), target.max(value));
    every_node(&shrink::integer(target, value), 3, &|x| {
        (low..=high).contains(x)
    })
}

#[prop(
    "below the root, integer alternatives never repeat the target",
    target = int_range(-50, 50),
    value = int_range(-500, 500)
)]
fn integer_no_repeat(target: i32, value: i32) -> bool {
    shrink::integer(target, value)
        .shrinks
        .iter()
        .skip(1)
        .all(|child| heads(&child).iter().all(|&x| x != target))
}

#[prop(
    "integer alternatives start at the target and approach the value",
    target = int_range(-50i32, 50),
    value = int_range(-500i32, 500)
)]
fn integer_approach(target: i32, value: i32) -> bool {
    let alternatives = heads(&shrink::integer(target, value));
    let distances: Vec<i32> = alternatives
        .iter()
        .map(|x: &i32| (value - x).abs())
        .collect();
    (target == value || alternatives.first() == Some(&target))
        && distances.windows(2).all(|pair| pair[0] > pair[1])
}

#[prop(
    "float alternatives start at the target and are strictly closer to it",
    target = floats::<f64>(),
    value = floats::<f64>()
)]
fn float_approach(target: f64, value: f64) -> bool {
    let alternatives = heads(&shrink::floating(target, value));
    #[allow(clippy::float_cmp)]
    if value == target {
        return alternatives.is_empty();
    }
    alternatives.first() == Some(&target)
        && alternatives
            .iter()
            .all(|x| (x - target).abs() < (value - target).abs())
}

#[prop(
    "every node of a float shrink tree lies between target and root",
    target = floats::<f64>(),
    value = floats::<f64>()
)]
fn float_nodes_between(target: f64, value: f64) -> bool {
    let (low, high) = (target.min(value), target.max(value));
    every_node(&shrink::floating(target, value), 3, &|x| {
        (low..=high).contains(x)
    })
}

#[prop("booleans shrink only from true to false", value = bools())]
fn booleans(value: bool) -> bool {
    let tree = shrink::boolean(value);
    tree.head == value
        && heads(&tree) == if value { vec![false] } else { vec![] }
}

#[prop(
    "chunk removals cover every position with descending chunk sizes",
    length = int_range(0usize, 60),
    max_removed = int_range(0usize, 60)
)]
fn chunk_removals_cover(length: usize, max_removed: usize) -> bool {
    let ranges: Vec<(usize, usize)> =
        chunk_removals(length, max_removed).collect();
    let sizes: Vec<usize> =
        ranges.iter().map(|(start, end)| end - start).collect();
    let in_range = ranges
        .iter()
        .all(|&(start, end)| start < end && end <= length);
    let descending = sizes.windows(2).all(|pair| pair[0] >= pair[1]);
    let largest = length.min(max_removed);
    // The single-element chunks remove every position.
    let singles = ranges
        .iter()
        .filter(|(start, end)| end - start == 1)
        .count();
    in_range
        && descending
        && sizes.first().is_none_or(|&size| size == largest)
        && (largest == 0 || singles == length)
}

#[prop(
    "sequence alternatives keep the minimum length, removals first",
    xs = vecs(int_range(0, 5)),
    min_length = int_range(0usize, 10)
)]
fn sequence_alternatives(xs: Vec<i32>, min_length: usize) -> bool {
    let elements = xs.iter().map(|&x| shrink::integer(0, x)).collect();
    let tree = shrink::sequence(elements, min_length);
    let lengths: Vec<usize> = heads(&tree).iter().map(Vec::len).collect();
    let removals = lengths
        .iter()
        .take_while(|&&length| length < xs.len())
        .count();
    // Above the minimum length, some alternative removes.
    tree.head == xs
        && (xs.len() <= min_length || removals > 0)
        && lengths
            .iter()
            .all(|&length| length >= min_length.min(xs.len()))
        && lengths[removals..].iter().all(|&length| length == xs.len())
}

#[prop(
    "tuple and product alternatives change one component at a time",
    a = int_range(-20, 20),
    b = int_range(-20, 20),
    c = bools()
)]
fn tuple_product(a: i32, b: i32, c: bool) -> bool {
    let parts = || {
        (
            shrink::integer(0, a),
            shrink::integer(0, b),
            shrink::boolean(c),
        )
    };
    let changes_one = |(x, y, z): &(i32, i32, bool)| {
        usize::from(*x != a) + usize::from(*y != b) + usize::from(*z != c) == 1
    };
    let tuple = shrink::tuple(parts());
    let product = shrink::product(parts());
    let mut in_order = heads(&tuple);
    let mut braided = heads(&product);
    let same_set = {
        in_order.sort_unstable();
        braided.sort_unstable();
        in_order == braided
    };
    tuple.head == (a, b, c)
        && product.head == (a, b, c)
        && heads(&tuple).iter().all(changes_one)
        && same_set
}

#[prop(
    "filter keeps only nodes satisfying the predicate",
    value = int_range(-500, 500),
    modulus = int_range(2, 5)
)]
fn filter_nodes(value: i32, modulus: i32) -> bool {
    match shrink::filter(shrink::integer(0, value), move |x| x % modulus == 0) {
        None => value % modulus != 0,
        Some(tree) => every_node(&tree, 3, &|x| x % modulus == 0),
    }
}

#[prop(
    "Dissection::new, map, and clone satisfy functor laws",
    value = int_range(-100i32, 100)
)]
fn dissection_functor_laws(value: i32) -> bool {
    let tree = shrink::integer(0, value);
    let manual = Dissection::new(value, tree.shrinks.clone());
    let cloned = tree.clone();
    let mapped_id = tree.clone().map(|x| x);
    let comp_a = tree.clone().map(|x| x + 3).map(|x| x * 2);
    let comp_b = tree.map(|x| (x + 3) * 2);
    manual.head == value
        && heads(&manual) == heads(&cloned)
        && heads(&mapped_id) == heads(&cloned)
        && heads(&comp_a) == heads(&comp_b)
}

#[prop(
    "singleton, prepend, append, and unfold build the expected shrink trees",
    value = int_range(0i32, 30),
    extra = int_range(-10i32, 10)
)]
fn singleton_prepend_append_unfold(value: i32, extra: i32) -> bool {
    let single = shrink::singleton(value);
    let prep = shrink::prepend(value, shrink::singleton(extra));
    let app = shrink::append(prep.clone(), extra + 1);
    let trimmer: Trimmer<i32> = Rc::new(|x: &i32| {
        if *x > 0 {
            Stream::from_vec(vec![0, x / 2, x - 1])
        } else {
            Stream::empty()
        }
    });
    let unfolded = shrink::unfold(value, &[trimmer]);
    let (min, _) = first_failing(unfolded, |_| true);
    single.head == value
        && heads(&single).is_empty()
        && heads(&prep) == vec![extra]
        && heads(&app) == vec![extra, extra + 1]
        && min == 0
}

#[prop(
    "f32 floating shrinks stay in bounds, truncate, and handle non-finite roots",
    target = floats::<f32>(),
    value = floats::<f32>(),
    non_finite = choice(vec![
        constant(f32::NAN),
        constant(f32::INFINITY),
        constant(f32::NEG_INFINITY),
    ])
)]
fn float_f32_and_non_finite(target: f32, value: f32, non_finite: f32) -> bool {
    let (lo, hi) = (target.min(value), target.max(value));
    let bounded = every_node(&shrink::floating(target, value), 2, &|x| {
        (lo..=hi).contains(x)
    });
    let nf_heads = heads(&shrink::floating(target, non_finite));
    let nf_ok = nf_heads == vec![target];
    bounded && nf_ok
}

#[prop(
    "shrink::braid and product vs tuple ordering",
    a = int_range(2i32, 20),
    b = int_range(2i32, 20)
)]
fn braid_and_product_order(a: i32, b: i32) -> bool {
    let empty_braid = shrink::braid::<i32>(Vec::new());
    let one_braid = heads(&shrink::braid(vec![shrink::integer(0, a)]));
    let one_ok = one_braid
        .into_iter()
        .eq(heads(&shrink::integer(0, a)).into_iter().map(|x| vec![x]));

    let tup = heads(&shrink::tuple((
        shrink::integer(0, a),
        shrink::integer(0, b),
    )));
    let prod = heads(&shrink::product((
        shrink::integer(0, a),
        shrink::integer(0, b),
    )));
    // Tuple exhausts every first-component shrink before shrinking the second.
    let first_only = tup.iter().take_while(|&&(x, y)| x != a && y == b).count();
    let tup_ordered = first_only == heads(&shrink::integer(0, a)).len()
        && tup[first_only..].iter().all(|&(x, y)| x == a && y != b);
    // Product alternates: index 0 shrinks first, index 1 shrinks second.
    let prod_interleaved = prod.len() >= 2
        && prod[0].0 != a
        && prod[0].1 == b
        && prod[1].0 == a
        && prod[1].1 != b;
    empty_braid.head.is_empty()
        && heads(&empty_braid).is_empty()
        && one_ok
        && tup_ordered
        && prod_interleaved
}

pub fn spec() -> Spec {
    conj![
        integer_bisects(),
        integer_widest(),
        integer_nodes_between(),
        integer_no_repeat(),
        integer_approach(),
        float_approach(),
        float_nodes_between(),
        float_f32_and_non_finite(),
        booleans(),
        chunk_removals_cover(),
        sequence_alternatives(),
        tuple_product(),
        braid_and_product_order(),
        filter_nodes(),
        dissection_functor_laws(),
        singleton_prepend_append_unfold(),
    ]
}
