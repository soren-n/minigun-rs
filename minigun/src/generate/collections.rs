//! Generators of standard library wrappers and collections; see the
//! [`generate`](super) module docs for how maps and sets shrink.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::hash::Hash;

use super::{
    COLLECTION_BOUND, Generator, draw_small_nat, draw_vec, draw_vec_head,
    sized_cardinality,
};
use crate::cardinality::Cardinality;
use crate::rng::Rng;
use crate::shrink::{self, Dissection, Product};

/// Chance that [`options`] draws `None`, as minigun-py's `optional`.
const NONE_CHANCE: f64 = 0.05;

/// A generator of `Option`s: `None` with probability 5%, otherwise
/// `Some` of a value from `generator`.
///
/// A `Some` shrinks through the value's alternatives, and then to `None`,
/// the last alternative of every node, as minigun-py's `optional` does.
/// The cardinality is the value's plus one.
#[must_use]
pub fn options<T: Clone + 'static>(
    generator: Generator<T>,
) -> Generator<Option<T>> {
    let cardinality = generator.cardinality() + Cardinality::ONE;
    let pure = generator.is_pure();
    Generator::with_pure_state(
        cardinality,
        pure,
        generator,
        |generator, rng| {
            if rng.probability() < NONE_CHANCE {
                return Some(shrink::singleton(None));
            }
            Some(shrink::option_some(generator.sample(rng)?))
        },
        |generator, rng| {
            if rng.probability() < NONE_CHANCE {
                return Some(None);
            }
            Some(Some(generator.sample_head_pure(rng)?))
        },
    )
}

/// A generator of `Result`s: `Ok` of a value from `ok` or `Err` of a
/// value from `err`, each with probability 1/2.
///
/// A value shrinks within its variant. The cardinality is the sum of the
/// two.
#[must_use]
pub fn results<T: Clone + 'static, E: Clone + 'static>(
    ok: Generator<T>,
    err: Generator<E>,
) -> Generator<Result<T, E>> {
    let cardinality = ok.cardinality() + err.cardinality();
    let pure = ok.is_pure() && err.is_pure();
    let wrap_ok: std::rc::Rc<dyn Fn(T) -> Result<T, E>> = std::rc::Rc::new(Ok);
    let wrap_err: std::rc::Rc<dyn Fn(E) -> Result<T, E>> =
        std::rc::Rc::new(Err);
    Generator::with_pure_state(
        cardinality,
        pure,
        (ok, err, wrap_ok, wrap_err),
        |(ok, err, wrap_ok, wrap_err), rng| {
            if rng.draw_bool() {
                Some(shrink::map_rc(ok.sample(rng)?, wrap_ok))
            } else {
                Some(shrink::map_rc(err.sample(rng)?, wrap_err))
            }
        },
        |(ok, err, _, _), rng| {
            if rng.draw_bool() {
                Some(Ok(ok.sample_head_pure(rng)?))
            } else {
                Some(Err(err.sample_head_pure(rng)?))
            }
        },
    )
}

/// A generator of boxed values from `generator`, shrinking as its values
/// do.
#[must_use]
// By value, as every generator constructor takes its parts.
#[allow(clippy::needless_pass_by_value)]
pub fn boxes<T: Clone + 'static>(generator: Generator<T>) -> Generator<Box<T>> {
    let cardinality = generator.cardinality();
    let pure = generator.is_pure();
    let wrap: std::rc::Rc<dyn Fn(T) -> Box<T>> = std::rc::Rc::new(Box::new);
    Generator::with_pure_state(
        cardinality,
        pure,
        (generator, wrap),
        |(generator, wrap), rng| {
            Some(shrink::map_rc(generator.sample(rng)?, wrap))
        },
        |(generator, _), rng| Some(Box::new(generator.sample_head_pure(rng)?)),
    )
}

/// A generator of arrays of `N` values from `generator`, drawn in order.
///
/// Arrays shrink one element at a time in order, each through all of its
/// alternatives before the next, as tuples do. The cardinality is the
/// element's to the power `N`.
///
/// ```
/// use minigun::generate::{arrays, int_range};
/// use minigun::Rng;
///
/// let triples = arrays::<_, 3>(int_range(0u8, 9));
/// let drawn = triples.sample(&mut Rng::seed(1)).unwrap();
/// assert!(drawn.head.iter().all(|&digit| digit <= 9));
/// ```
#[must_use]
pub fn arrays<T: Clone + 'static, const N: usize>(
    generator: Generator<T>,
) -> Generator<[T; N]> {
    let exponent = Cardinality::finite(u64::try_from(N).unwrap_or(u64::MAX));
    let cardinality = generator.cardinality().pow(exponent);
    let pure = generator.is_pure();
    let to_array: std::rc::Rc<dyn Fn(Vec<T>) -> [T; N]> =
        std::rc::Rc::new(|elements: Vec<T>| {
            // The sequence keeps N elements: no removals below N.
            let Ok(array) = <[T; N]>::try_from(elements) else {
                unreachable!("a sequence of N elements keeps N")
            };
            array
        });
    Generator::with_pure_state(
        cardinality,
        pure,
        (generator, to_array),
        |(generator, to_array), rng| {
            let elements = (0..N)
                .map(|_| generator.sample(rng))
                .collect::<Option<Vec<_>>>()?;
            Some(shrink::map_rc(shrink::sequence(elements, N), to_array))
        },
        |(generator, _), rng| {
            let elements = (0..N)
                .map(|_| generator.sample_head_pure(rng))
                .collect::<Option<Vec<_>>>()?;
            let Ok(array) = <[T; N]>::try_from(elements) else {
                unreachable!("N elements fit in [T; N]")
            };
            Some(array)
        },
    )
}

/// A generator of `VecDeque`s, drawn and shrunk as [`vecs`](super::vecs)'
/// vectors.
#[must_use]
pub fn vec_deques<T: Clone + 'static>(
    generator: Generator<T>,
) -> Generator<VecDeque<T>> {
    let cardinality =
        sized_cardinality(0, COLLECTION_BOUND, generator.cardinality());
    let pure = generator.is_pure();
    let to_deque: std::rc::Rc<dyn Fn(Vec<T>) -> VecDeque<T>> =
        std::rc::Rc::new(VecDeque::from);
    Generator::with_pure_state(
        cardinality,
        pure,
        (generator, to_deque),
        |(generator, to_deque), rng| {
            let bound = draw_small_nat(rng);
            Some(shrink::map_rc(
                draw_vec(rng, 0, bound, generator)?,
                to_deque,
            ))
        },
        |(generator, _), rng| {
            let bound = draw_small_nat(rng);
            Some(VecDeque::from(draw_vec_head(rng, 0, bound, generator)?))
        },
    )
}

/// A generator of `VecDeque`s, drawn and shrunk as
/// [`bounded_vecs`](super::bounded_vecs)' vectors.
///
/// # Panics
///
/// When `lower_bound > upper_bound`.
#[must_use]
pub fn bounded_vec_deques<T: Clone + 'static>(
    lower_bound: usize,
    upper_bound: usize,
    generator: Generator<T>,
) -> Generator<VecDeque<T>> {
    assert!(
        lower_bound <= upper_bound,
        "bounded_vecs requires lower_bound <= upper_bound, got \
         {lower_bound} > {upper_bound}"
    );
    let cardinality =
        sized_cardinality(lower_bound, upper_bound, generator.cardinality());
    let pure = generator.is_pure();
    let to_deque: std::rc::Rc<dyn Fn(Vec<T>) -> VecDeque<T>> =
        std::rc::Rc::new(VecDeque::from);
    Generator::with_pure_state(
        cardinality,
        pure,
        (lower_bound, upper_bound, generator, to_deque),
        |(lo, hi, generator, to_deque), rng| {
            Some(shrink::map_rc(
                draw_vec(rng, *lo, *hi, generator)?,
                to_deque,
            ))
        },
        |(lo, hi, generator, _), rng| {
            Some(VecDeque::from(draw_vec_head(rng, *lo, *hi, generator)?))
        },
    )
}

/// Panics unless `lower_bound <= upper_bound`, naming `name`.
fn check_bounds(name: &str, lower_bound: usize, upper_bound: usize) {
    assert!(
        lower_bound <= upper_bound,
        "{name} requires lower_bound <= upper_bound, got {lower_bound} > \
         {upper_bound}"
    );
}

/// `lower_bound..=upper_bound` entries, each a key and then a value, as
/// minigun-py's `_draw_dict`: an entry shrinks its key and value
/// round-robin, and the sequence of entries shrinks as a vector's does.
fn draw_entries<K: Clone + 'static, V: Clone + 'static>(
    rng: &mut Rng,
    lower_bound: usize,
    upper_bound: usize,
    keys: &Generator<K>,
    values: &Generator<V>,
) -> Option<Dissection<Vec<(K, V)>>> {
    let size = rng.draw_int(lower_bound, upper_bound);
    let mut entries = Vec::with_capacity(size);
    for _ in 0..size {
        let key = keys.sample(rng)?;
        let value = values.sample(rng)?;
        entries.push((key, value).product());
    }
    Some(shrink::sequence(entries, lower_bound))
}

type MapCollector<K, V, M> = std::rc::Rc<dyn Fn(Vec<(K, V)>) -> M>;

/// A generator of maps of up to 100 entries drawn, biased small, built
/// by `collect`.
fn unsized_map<K, V, M>(
    keys: Generator<K>,
    values: Generator<V>,
    collect: fn(Vec<(K, V)>) -> M,
) -> Generator<M>
where
    K: Clone + 'static,
    V: Clone + 'static,
    M: Clone + 'static,
{
    let item = keys.cardinality() * values.cardinality();
    let collect: MapCollector<K, V, M> = std::rc::Rc::new(collect);
    Generator::new(sized_cardinality(0, COLLECTION_BOUND, item), move |rng| {
        let bound = draw_small_nat(rng);
        Some(shrink::map_rc(
            draw_entries(rng, 0, bound, &keys, &values)?,
            &collect,
        ))
    })
}

/// A generator of maps of `lower_bound..=upper_bound` entries drawn,
/// built by `collect`.
fn bounded_map<K, V, M>(
    lower_bound: usize,
    upper_bound: usize,
    keys: Generator<K>,
    values: Generator<V>,
    collect: fn(Vec<(K, V)>) -> M,
) -> Generator<M>
where
    K: Clone + 'static,
    V: Clone + 'static,
    M: Clone + 'static,
{
    let item = keys.cardinality() * values.cardinality();
    let collect: MapCollector<K, V, M> = std::rc::Rc::new(collect);
    Generator::new(
        sized_cardinality(lower_bound, upper_bound, item),
        move |rng| {
            let entries =
                draw_entries(rng, lower_bound, upper_bound, &keys, &values)?;
            Some(shrink::map_rc(entries, &collect))
        },
    )
}

/// A generator of sets of up to 100 elements drawn, biased small, built
/// by `collect`.
fn unsized_set<T, S>(
    generator: Generator<T>,
    collect: fn(Vec<T>) -> S,
) -> Generator<S>
where
    T: Clone + 'static,
    S: Clone + 'static,
{
    let cardinality =
        sized_cardinality(0, COLLECTION_BOUND, generator.cardinality());
    let collect: std::rc::Rc<dyn Fn(Vec<T>) -> S> = std::rc::Rc::new(collect);
    Generator::new(cardinality, move |rng| {
        let bound = draw_small_nat(rng);
        Some(shrink::map_rc(
            draw_vec(rng, 0, bound, &generator)?,
            &collect,
        ))
    })
}

/// A generator of sets of `lower_bound..=upper_bound` elements drawn,
/// built by `collect`.
fn bounded_set<T, S>(
    lower_bound: usize,
    upper_bound: usize,
    generator: Generator<T>,
    collect: fn(Vec<T>) -> S,
) -> Generator<S>
where
    T: Clone + 'static,
    S: Clone + 'static,
{
    let cardinality =
        sized_cardinality(lower_bound, upper_bound, generator.cardinality());
    let collect: std::rc::Rc<dyn Fn(Vec<T>) -> S> = std::rc::Rc::new(collect);
    Generator::new(cardinality, move |rng| {
        Some(shrink::map_rc(
            draw_vec(rng, lower_bound, upper_bound, &generator)?,
            &collect,
        ))
    })
}

/// A generator of `BTreeMap`s of up to 100 entries drawn, biased small,
/// as minigun-py's `dicts`; see the [module docs](super#maps-and-sets)
/// for how maps shrink.
#[must_use]
pub fn btree_maps<K, V>(
    keys: Generator<K>,
    values: Generator<V>,
) -> Generator<BTreeMap<K, V>>
where
    K: Ord + Clone + 'static,
    V: Clone + 'static,
{
    let item = keys.cardinality() * values.cardinality();
    let pure = keys.is_pure() && values.is_pure();
    let collect: MapCollector<K, V, BTreeMap<K, V>> =
        std::rc::Rc::new(|entries| entries.into_iter().collect());
    Generator::with_pure_state(
        sized_cardinality(0, COLLECTION_BOUND, item),
        pure,
        (keys, values, collect),
        |(keys, values, collect), rng| {
            let bound = draw_small_nat(rng);
            Some(shrink::map_rc(
                draw_entries(rng, 0, bound, keys, values)?,
                collect,
            ))
        },
        |(keys, values, _), rng| {
            let bound = draw_small_nat(rng);
            let size = rng.draw_int(0, bound);
            let mut map = BTreeMap::new();
            for _ in 0..size {
                let k = keys.sample_head_pure(rng)?;
                let v = values.sample_head_pure(rng)?;
                map.insert(k, v);
            }
            Some(map)
        },
    )
}

/// A generator of `BTreeMap`s of `lower_bound..=upper_bound` entries
/// drawn, before equal keys collapse, as minigun-py's `bounded_dicts`.
///
/// # Panics
///
/// When `lower_bound > upper_bound`.
#[must_use]
pub fn bounded_btree_maps<K, V>(
    lower_bound: usize,
    upper_bound: usize,
    keys: Generator<K>,
    values: Generator<V>,
) -> Generator<BTreeMap<K, V>>
where
    K: Ord + Clone + 'static,
    V: Clone + 'static,
{
    check_bounds("bounded_btree_maps", lower_bound, upper_bound);
    let item = keys.cardinality() * values.cardinality();
    let pure = keys.is_pure() && values.is_pure();
    let collect: MapCollector<K, V, BTreeMap<K, V>> =
        std::rc::Rc::new(|entries| entries.into_iter().collect());
    Generator::with_pure_state(
        sized_cardinality(lower_bound, upper_bound, item),
        pure,
        (lower_bound, upper_bound, keys, values, collect),
        |(lo, hi, keys, values, collect), rng| {
            Some(shrink::map_rc(
                draw_entries(rng, *lo, *hi, keys, values)?,
                collect,
            ))
        },
        |(lo, hi, keys, values, _), rng| {
            let size = rng.draw_int(*lo, *hi);
            let mut map = BTreeMap::new();
            for _ in 0..size {
                let k = keys.sample_head_pure(rng)?;
                let v = values.sample_head_pure(rng)?;
                map.insert(k, v);
            }
            Some(map)
        },
    )
}

/// A generator of `HashMap`s of up to 100 entries drawn, biased small,
/// as minigun-py's `dicts`; see the [module docs](super#maps-and-sets)
/// for how maps shrink.
#[must_use]
pub fn hash_maps<K, V>(
    keys: Generator<K>,
    values: Generator<V>,
) -> Generator<HashMap<K, V>>
where
    K: Hash + Eq + Clone + 'static,
    V: Clone + 'static,
{
    unsized_map(keys, values, |entries| entries.into_iter().collect())
}

/// A generator of `HashMap`s of `lower_bound..=upper_bound` entries
/// drawn, before equal keys collapse, as minigun-py's `bounded_dicts`.
///
/// # Panics
///
/// When `lower_bound > upper_bound`.
#[must_use]
pub fn bounded_hash_maps<K, V>(
    lower_bound: usize,
    upper_bound: usize,
    keys: Generator<K>,
    values: Generator<V>,
) -> Generator<HashMap<K, V>>
where
    K: Hash + Eq + Clone + 'static,
    V: Clone + 'static,
{
    check_bounds("bounded_hash_maps", lower_bound, upper_bound);
    bounded_map(lower_bound, upper_bound, keys, values, |entries| {
        entries.into_iter().collect()
    })
}

/// A generator of `BTreeSet`s of up to 100 elements drawn, biased small,
/// as minigun-py's `sets`; see the [module docs](super#maps-and-sets)
/// for how sets shrink.
#[must_use]
pub fn btree_sets<T: Ord + Clone + 'static>(
    generator: Generator<T>,
) -> Generator<BTreeSet<T>> {
    let cardinality =
        sized_cardinality(0, COLLECTION_BOUND, generator.cardinality());
    let pure = generator.is_pure();
    let collect: std::rc::Rc<dyn Fn(Vec<T>) -> BTreeSet<T>> =
        std::rc::Rc::new(|elements| elements.into_iter().collect());
    Generator::with_pure_state(
        cardinality,
        pure,
        (generator, collect),
        |(generator, collect), rng| {
            let bound = draw_small_nat(rng);
            Some(shrink::map_rc(draw_vec(rng, 0, bound, generator)?, collect))
        },
        |(generator, _), rng| {
            let bound = draw_small_nat(rng);
            let length = rng.draw_int(0, bound);
            let mut set = BTreeSet::new();
            for _ in 0..length {
                set.insert(generator.sample_head_pure(rng)?);
            }
            Some(set)
        },
    )
}

/// A generator of `BTreeSet`s of `lower_bound..=upper_bound` elements
/// drawn, before equal elements collapse, as minigun-py's
/// `bounded_sets`.
///
/// # Panics
///
/// When `lower_bound > upper_bound`.
#[must_use]
pub fn bounded_btree_sets<T: Ord + Clone + 'static>(
    lower_bound: usize,
    upper_bound: usize,
    generator: Generator<T>,
) -> Generator<BTreeSet<T>> {
    check_bounds("bounded_btree_sets", lower_bound, upper_bound);
    let cardinality =
        sized_cardinality(lower_bound, upper_bound, generator.cardinality());
    let pure = generator.is_pure();
    let collect: std::rc::Rc<dyn Fn(Vec<T>) -> BTreeSet<T>> =
        std::rc::Rc::new(|elements| elements.into_iter().collect());
    Generator::with_pure_state(
        cardinality,
        pure,
        (lower_bound, upper_bound, generator, collect),
        |(lo, hi, generator, collect), rng| {
            Some(shrink::map_rc(draw_vec(rng, *lo, *hi, generator)?, collect))
        },
        |(lo, hi, generator, _), rng| {
            let length = rng.draw_int(*lo, *hi);
            let mut set = BTreeSet::new();
            for _ in 0..length {
                set.insert(generator.sample_head_pure(rng)?);
            }
            Some(set)
        },
    )
}

/// A generator of `HashSet`s of up to 100 elements drawn, biased small,
/// as minigun-py's `sets`; see the [module docs](super#maps-and-sets)
/// for how sets shrink.
#[must_use]
pub fn hash_sets<T: Hash + Eq + Clone + 'static>(
    generator: Generator<T>,
) -> Generator<HashSet<T>> {
    unsized_set(generator, |elements| elements.into_iter().collect())
}

/// A generator of `HashSet`s of `lower_bound..=upper_bound` elements
/// drawn, before equal elements collapse, as minigun-py's
/// `bounded_sets`.
///
/// # Panics
///
/// When `lower_bound > upper_bound`.
#[must_use]
pub fn bounded_hash_sets<T: Hash + Eq + Clone + 'static>(
    lower_bound: usize,
    upper_bound: usize,
    generator: Generator<T>,
) -> Generator<HashSet<T>> {
    check_bounds("bounded_hash_sets", lower_bound, upper_bound);
    bounded_set(lower_bound, upper_bound, generator, |elements| {
        elements.into_iter().collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::generate::{bools, constant, int_range, vecs};
    use crate::testing::heads;

    fn draws<T: Clone + 'static>(
        generator: &Generator<T>,
        seed: u64,
        count: usize,
    ) -> Vec<T> {
        let mut rng = Rng::seed(seed);
        (0..count)
            .map(|_| generator.sample(&mut rng).expect("no discards").head)
            .collect()
    }

    #[test]
    fn options_offer_none_last_at_every_node() {
        let generator = options(int_range(0, 100));
        let drawn = draws(&generator, 1, 400);
        let nones = drawn.iter().filter(|x| x.is_none()).count();
        assert!((5..=40).contains(&nones), "{nones} of 400");
        let mut rng = Rng::seed(2);
        let tree = loop {
            let tree = generator.sample(&mut rng).unwrap();
            if tree.head.is_some() {
                break tree;
            }
        };
        let alternatives = heads(&tree);
        assert_eq!(alternatives.last(), Some(&None));
        for child in tree.shrinks.iter().filter(|child| child.head.is_some()) {
            assert_eq!(heads(&child).last(), Some(&None));
        }
        assert_eq!(options(bools()).cardinality(), Cardinality::finite(3));
    }

    #[test]
    fn results_draw_both_variants_and_shrink_within_them() {
        let generator = results(int_range(0, 9), constant("no"));
        let drawn = draws(&generator, 3, 100);
        assert!(
            drawn.iter().any(Result::is_ok) && drawn.iter().any(Result::is_err)
        );
        let mut rng = Rng::seed(4);
        for _ in 0..50 {
            let tree = generator.sample(&mut rng).unwrap();
            let ok = tree.head.is_ok();
            assert!(heads(&tree).iter().all(|x| x.is_ok() == ok));
        }
        assert_eq!(generator.cardinality(), Cardinality::finite(11));
    }

    #[test]
    fn arrays_hold_n_elements_and_shrink_in_order() {
        let tree = arrays::<_, 3>(int_range(0, 9))
            .sample(&mut Rng::seed(5))
            .unwrap();
        let [a, b, c] = tree.head;
        for [x, y, z] in heads(&tree) {
            let changed =
                usize::from(x != a) + usize::from(y != b) + usize::from(z != c);
            assert_eq!(changed, 1);
        }
        assert_eq!(
            arrays::<_, 3>(int_range(0, 9)).cardinality(),
            Cardinality::finite(1000)
        );
        assert_eq!(
            arrays::<u8, 0>(int_range(0, 9))
                .sample(&mut Rng::seed(6))
                .unwrap()
                .head,
            [0u8; 0]
        );
    }

    #[test]
    fn maps_collapse_equal_keys_and_shrink_by_entries() {
        let generator = bounded_btree_maps(3, 6, int_range(0, 3), bools());
        let mut rng = Rng::seed(7);
        for _ in 0..100 {
            let tree = generator.sample(&mut rng).unwrap();
            assert!((1..=4).contains(&tree.head.len()));
            assert!(tree.head.keys().all(|k| (0..=3).contains(k)));
        }
        // Shrinking removes entries first, down to an empty map.
        let tree = btree_maps(int_range(0, 9), bools())
            .sample(&mut Rng::seed(8))
            .unwrap();
        if !tree.head.is_empty() {
            assert!(heads(&tree)[0].is_empty());
        }
        let hashed = draws(&hash_maps(int_range(0, 9), bools()), 9, 50);
        assert!(hashed.iter().all(|map| map.len() <= 10));
    }

    #[test]
    fn sets_collapse_equal_elements() {
        let drawn = draws(&bounded_btree_sets(5, 5, int_range(0, 2)), 10, 50);
        assert!(drawn.iter().all(|set| (1..=3).contains(&set.len())));
        let hashed = draws(&hash_sets(int_range(0, 1000)), 11, 50);
        assert!(hashed.iter().any(|set| set.len() > 3));
        let cardinality = bounded_hash_sets(0, 2, bools()).cardinality();
        // minigun-py: _sized_cardinality(0, 2, finite(2)) == 7.
        assert_eq!(cardinality, Cardinality::finite(7));
    }

    #[test]
    fn deques_and_boxes_follow_their_inner_generators() {
        let deques = draws(&bounded_vec_deques(2, 2, int_range(0, 9)), 12, 20);
        assert!(deques.iter().all(|deque| deque.len() == 2));
        let boxed = boxes(int_range(5, 9)).sample(&mut Rng::seed(13)).unwrap();
        assert!(heads(&boxed).iter().all(|x| (5..=9).contains(x.as_ref())));
        assert_eq!(
            vec_deques(bools()).cardinality(),
            vecs(bools()).cardinality()
        );
    }

    #[test]
    #[should_panic(
        expected = "bounded_hash_maps requires lower_bound <= upper_bound"
    )]
    fn bounded_maps_refuse_reversed_bounds() {
        let _ = bounded_hash_maps(2, 1, bools(), bools());
    }

    #[test]
    #[should_panic(
        expected = "bounded_btree_sets requires lower_bound <= upper_bound"
    )]
    fn bounded_sets_refuse_reversed_bounds() {
        let _ = bounded_btree_sets(2, 1, bools());
    }

    /// Draws cross-checked against an independent Python reimplementation
    /// of minigun-py's draw procedures over the same random source.
    #[test]
    fn collection_draws_are_pinned() {
        assert_eq!(
            draws(&options(int_range(0, 100)), 23, 30),
            [
                Some(40),
                Some(21),
                Some(90),
                Some(67),
                Some(93),
                Some(21),
                Some(95),
                Some(17),
                Some(74),
                Some(43),
                Some(8),
                Some(81),
                None,
                Some(82),
                Some(96),
                Some(92),
                Some(24),
                Some(7),
                Some(72),
                Some(70),
                Some(32),
                Some(45),
                Some(35),
                Some(19),
                Some(2),
                Some(99),
                Some(45),
                Some(30),
                Some(35),
                Some(97),
            ]
        );
        let maps =
            draws(&bounded_btree_maps(0, 4, int_range(0, 9), bools()), 24, 5);
        let entries: Vec<Vec<(i32, bool)>> = maps
            .into_iter()
            .map(|map| map.into_iter().collect())
            .collect();
        assert_eq!(
            entries,
            [
                vec![(0, false), (1, false), (8, true), (9, true)],
                vec![(7, false), (8, false)],
                vec![(3, false), (5, true)],
                vec![(1, false)],
                vec![],
            ]
        );
    }

    /// The shrink order of map entries, from minigun-py's
    /// `_sequence_dissection` of `shrink.map` pairs.
    #[test]
    fn map_shrinks_follow_minigun_py() {
        let entry = |key: i32, value: bool| {
            (shrink::integer(0, key), shrink::boolean(value)).product()
        };
        let tree = shrink::sequence(vec![entry(3, true), entry(2, false)], 0)
            .map(|entries: Vec<(i32, bool)>| -> BTreeMap<i32, bool> {
                entries.into_iter().collect()
            });
        let alternatives: Vec<Vec<(i32, bool)>> = heads(&tree)
            .into_iter()
            .map(|map| map.into_iter().collect())
            .collect();
        assert_eq!(
            alternatives,
            [
                vec![],
                vec![(2, false)],
                vec![(3, true)],
                vec![(0, true), (2, false)],
                vec![(2, false), (3, false)],
                vec![(1, true), (2, false)],
                vec![(2, false)],
                vec![(0, false), (3, true)],
                vec![(1, false), (3, true)],
            ]
        );
    }
}
