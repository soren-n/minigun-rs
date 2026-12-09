//! Combinators: choices among values and generators, recursion, random
//! sources, fixed-shape collections, interleavings and examples.

use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::hash::Hash;
use std::rc::Rc;

use super::{Generator, bounded_btree_sets, constant, int_range};
use crate::cardinality::Cardinality;
use crate::rng::Rng;
use crate::shrink::{self, Dissection, Product};
use crate::stream::Stream;

/// The sum of the generators' cardinalities.
fn sum<T>(generators: &[Generator<T>]) -> Cardinality {
    generators
        .iter()
        .fold(Cardinality::ZERO, |total, generator| {
            total + generator.cardinality
        })
}

/// The product of the generators' cardinalities.
fn product<T>(generators: &[Generator<T>]) -> Cardinality {
    generators
        .iter()
        .fold(Cardinality::ONE, |total, generator| {
            total * generator.cardinality
        })
}

/// One dissection from each generator in order, or `None` on any discard.
fn sample_all<T: Clone + 'static>(
    rng: &mut Rng,
    generators: &[Generator<T>],
) -> Option<Vec<Dissection<T>>> {
    generators
        .iter()
        .map(|generator| generator.sample(rng))
        .collect()
}

/// A generator of one of `values`, each equally likely, shrinking toward
/// the first.
///
/// ```
/// use minigun::generate::one_of;
/// use minigun::Rng;
///
/// let colors = one_of(&["red", "green", "blue"]);
/// let drawn = colors.sample(&mut Rng::seed(1)).unwrap();
/// assert!(["red", "green", "blue"].contains(&drawn.head));
/// ```
///
/// # Panics
///
/// When `values` is empty.
#[must_use]
pub fn one_of<T: Clone + 'static>(values: &[T]) -> Generator<T> {
    assert!(!values.is_empty(), "one_of requires at least one value");
    let values: Rc<[T]> = values.into();
    int_range(0, values.len() - 1).map(move |index| values[index].clone())
}

/// A generator of subsets of `values`, kept in the order of the slice.
///
/// A size up to the slice's length is drawn, then that many positions,
/// each equally likely; repeated positions collapse, so large subsets are
/// rare (as in minigun-py). Positions, not values, are chosen, so a value
/// listed twice may appear twice. Subsets shrink by removing values, then toward the values that
/// come first. minigun-py orders a set's values by their canonical text;
/// a slice has an order of its own. The cardinality is `2^n` for `n`
/// values.
///
/// ```
/// use minigun::generate::subset_of;
/// use minigun::Rng;
///
/// let flags = subset_of(&['a', 'b', 'c']);
/// let drawn = flags.sample(&mut Rng::seed(1)).unwrap();
/// assert!(drawn.head.is_sorted());
/// ```
#[must_use]
pub fn subset_of<T: Clone + 'static>(values: &[T]) -> Generator<Vec<T>> {
    if values.is_empty() {
        return constant(Vec::new());
    }
    let count = values.len();
    let values: Rc<[T]> = values.into();
    let exponent =
        Cardinality::finite(u64::try_from(count).unwrap_or(u64::MAX));
    bounded_btree_sets(0, count, int_range(0, count - 1))
        .map(move |indices| {
            indices
                .into_iter()
                .map(|index| values[index].clone())
                .collect()
        })
        .with_cardinality(Cardinality::finite(2).pow(exponent))
}

/// A generator that draws from one of `generators`, each equally likely.
///
/// A value shrinks as its generator's draws do. The cardinality is the
/// sum of the generators'.
///
/// # Panics
///
/// When `generators` is empty.
#[must_use]
pub fn choice<T: Clone + 'static>(
    generators: Vec<Generator<T>>,
) -> Generator<T> {
    assert!(
        !generators.is_empty(),
        "choice requires at least one generator"
    );
    let pure = generators.iter().all(Generator::is_pure);
    Generator::with_pure_state(
        sum(&generators),
        pure,
        generators,
        |generators, rng| rng.choice(generators).sample(rng),
        |generators, rng| rng.choice(generators).sample_head_pure(rng),
    )
}

/// A generator that draws from one of the generators with probability
/// proportional to its weight; a generator of weight zero is never
/// drawn from.
///
/// A value shrinks as its generator's draws do. The cardinality is the
/// sum of the generators', those of weight zero included.
///
/// # Panics
///
/// When `weighted` is empty, or the total weight is zero or overflows
/// `u64`.
#[must_use]
pub fn weighted_choice<T: Clone + 'static>(
    weighted: Vec<(u64, Generator<T>)>,
) -> Generator<T> {
    assert!(
        !weighted.is_empty(),
        "weighted_choice requires at least one generator"
    );
    let (weights, generators): (Vec<u64>, Vec<Generator<T>>) =
        weighted.into_iter().unzip();
    let total = weights
        .iter()
        .try_fold(0u64, |total, &weight| total.checked_add(weight))
        .expect("weighted_choice requires a total weight within u64");
    assert!(
        total > 0,
        "weighted_choice requires a positive total weight"
    );
    let span = total - 1;
    let pure = generators.iter().all(Generator::is_pure);
    let pick = |weights: &[u64], rng: &mut Rng, span: u64| -> usize {
        let mut point = rng.lemire(span);
        for (i, &weight) in weights.iter().enumerate() {
            if point < weight {
                return i;
            }
            point -= weight;
        }
        unreachable!("the drawn point lies below the total weight")
    };
    Generator::with_pure_state(
        sum(&generators),
        pure,
        (weights, generators, span),
        move |(weights, generators, span), rng| {
            let idx = pick(weights, rng, *span);
            generators[idx].sample(rng)
        },
        move |(weights, generators, span), rng| {
            let idx = pick(weights, rng, *span);
            generators[idx].sample_head_pure(rng)
        },
    )
}

/// A generator built by `thunk` on its first draw, then reused.
///
/// Recursive generators need it: built eagerly, a generator that refers
/// to itself would recurse without end. The cardinality is
/// [`INFINITE`](Cardinality::INFINITE), since the inner generator is
/// unknown when this one is built.
///
/// The thunk must only build generators, never sample them. Weight a
/// recursive choice toward its base case: with one leaf for each node of
/// two children, trees have no finite mean size.
///
/// ```
/// use minigun::generate::{constant, lazy, tuples, weighted_choice, Generator};
///
/// #[derive(Clone, Debug)]
/// enum Tree {
///     Leaf,
///     Node(Box<Tree>, Box<Tree>),
/// }
///
/// fn trees() -> Generator<Tree> {
///     let nodes = tuples((lazy(trees), lazy(trees)))
///         .map(|(left, right)| Tree::Node(Box::new(left), Box::new(right)));
///     weighted_choice(vec![(2, constant(Tree::Leaf)), (1, nodes)])
/// }
///
/// let tree = trees().sample(&mut minigun::Rng::seed(1));
/// assert!(tree.is_some());
/// ```
#[must_use]
pub fn lazy<T: Clone + 'static>(
    thunk: impl Fn() -> Generator<T> + 'static,
) -> Generator<T> {
    let cache = OnceCell::new();
    Generator::new(Cardinality::INFINITE, move |rng| {
        cache.get_or_init(&thunk).sample(rng)
    })
}

/// A generator of independent random sources, for a law that needs
/// randomness of its own.
///
/// Each draw forks a child of the sampling source (see [`Rng::fork`]),
/// so the source is reproducible from the run's seed. Sources do not
/// shrink.
#[must_use]
pub fn rngs() -> Generator<Rng> {
    Generator::new(Cardinality::INFINITE, |rng| {
        Some(shrink::singleton(rng.fork()))
    })
}

/// A generator of vectors with one element from each generator, in
/// order: minigun-py's `map_list`.
///
/// Vectors keep their length and shrink one element at a time,
/// interleaved round-robin (see [`shrink::braid`]). The cardinality is
/// the product of the generators'.
#[must_use]
pub fn map_vec<T: Clone + 'static>(
    generators: Vec<Generator<T>>,
) -> Generator<Vec<T>> {
    let pure = generators.iter().all(Generator::is_pure);
    Generator::with_pure_state(
        product(&generators),
        pure,
        generators,
        |generators, rng| Some(shrink::braid(sample_all(rng, generators)?)),
        |generators, rng| {
            generators.iter().map(|g| g.sample_head_pure(rng)).collect()
        },
    )
}

/// A generator of pairs, one value from each generator, shrinking
/// round-robin (see [`shrink::product`]): minigun-py's `map` over two
/// generators.
fn braided_pair<A: Clone + 'static, B: Clone + 'static>(
    first: Generator<A>,
    second: Generator<B>,
) -> Generator<(A, B)> {
    let cardinality = first.cardinality * second.cardinality;
    Generator::new(cardinality, move |rng| {
        let a = first.sample(rng)?;
        let b = second.sample(rng)?;
        Some((a, b).product())
    })
}

/// A generator of triples, one value from each generator, shrinking
/// round-robin: minigun-py's `map` over three generators.
fn braided_triple<
    A: Clone + 'static,
    B: Clone + 'static,
    C: Clone + 'static,
>(
    first: Generator<A>,
    second: Generator<B>,
    third: Generator<C>,
) -> Generator<(A, B, C)> {
    let cardinality =
        first.cardinality * second.cardinality * third.cardinality;
    Generator::new(cardinality, move |rng| {
        let a = first.sample(rng)?;
        let b = second.sample(rng)?;
        let c = third.sample(rng)?;
        Some((a, b, c).product())
    })
}

type MapFn<I, O> = Rc<dyn Fn(I) -> O>;

/// A generator of vectors from `items` with a value from `item` pushed:
/// minigun-py's `list_append`. The vector and the value shrink
/// round-robin.
#[must_use]
pub fn vec_push<T: Clone + 'static>(
    items: Generator<Vec<T>>,
    item: Generator<T>,
) -> Generator<Vec<T>> {
    let cardinality = items.cardinality * item.cardinality;
    let pure = items.is_pure() && item.is_pure();
    let push_fn: MapFn<(Vec<T>, T), Vec<T>> = Rc::new(|(mut items, item)| {
        items.push(item);
        items
    });
    Generator::with_pure_state(
        cardinality,
        pure,
        (items, item, push_fn),
        |(items, item, push_fn), rng| {
            let a = items.sample(rng)?;
            let b = item.sample(rng)?;
            Some(shrink::map_rc((a, b).product(), push_fn))
        },
        |(items, item, _), rng| {
            let mut a = items.sample_head_pure(rng)?;
            let b = item.sample_head_pure(rng)?;
            a.push(b);
            Some(a)
        },
    )
}

/// The keys and value generators of a fixed-key map.
///
/// # Panics
///
/// When `distinct` is false: two keys are equal.
fn split_entries<K, V>(
    name: &str,
    entries: Vec<(K, Generator<V>)>,
    distinct: impl FnOnce(&[K]) -> bool,
) -> (Rc<[K]>, Vec<Generator<V>>) {
    let (keys, generators): (Vec<K>, Vec<Generator<V>>) =
        entries.into_iter().unzip();
    assert!(distinct(&keys), "{name} requires distinct keys");
    (keys.into(), generators)
}

/// A generator of `BTreeMap`s with fixed keys, one value per key from its
/// generator, drawn in the order given: minigun-py's `map_dict`.
///
/// The values shrink one at a time, round-robin. The cardinality is the
/// product of the generators'.
///
/// # Panics
///
/// When two keys are equal.
#[must_use]
pub fn map_btree_map<K, V>(
    entries: Vec<(K, Generator<V>)>,
) -> Generator<BTreeMap<K, V>>
where
    K: Ord + Clone + 'static,
    V: Clone + 'static,
{
    let (keys, generators) = split_entries("map_btree_map", entries, |keys| {
        keys.iter().collect::<BTreeSet<_>>().len() == keys.len()
    });
    let pure = generators.iter().all(Generator::is_pure);
    let keys_map = Rc::clone(&keys);
    let to_map: Rc<dyn Fn(Vec<V>) -> BTreeMap<K, V>> =
        Rc::new(move |values| keys_map.iter().cloned().zip(values).collect());
    Generator::with_pure_state(
        product(&generators),
        pure,
        (keys, generators, to_map),
        |(_, generators, to_map), rng| {
            Some(shrink::map_rc(
                shrink::braid(sample_all(rng, generators)?),
                to_map,
            ))
        },
        |(keys, generators, _), rng| {
            let mut map = BTreeMap::new();
            for (k, g) in keys.iter().zip(generators) {
                map.insert(k.clone(), g.sample_head_pure(rng)?);
            }
            Some(map)
        },
    )
}

/// A generator of `HashMap`s with fixed keys, one value per key from its
/// generator, drawn in the order given: minigun-py's `map_dict`.
///
/// The values shrink one at a time, round-robin. The cardinality is the
/// product of the generators'.
///
/// # Panics
///
/// When two keys are equal.
#[must_use]
pub fn map_hash_map<K, V>(
    entries: Vec<(K, Generator<V>)>,
) -> Generator<HashMap<K, V>>
where
    K: Hash + Eq + Clone + 'static,
    V: Clone + 'static,
{
    let (keys, generators) = split_entries("map_hash_map", entries, |keys| {
        keys.iter().collect::<HashSet<_>>().len() == keys.len()
    });
    map_vec(generators)
        .map(move |values| keys.iter().cloned().zip(values).collect())
}

/// A generator of `BTreeMap`s from `entries` with an entry from `key`
/// and `value` inserted, replacing an equal key's: minigun-py's
/// `dict_insert`. The map, key and value shrink round-robin.
#[must_use]
pub fn btree_map_insert<K, V>(
    entries: Generator<BTreeMap<K, V>>,
    key: Generator<K>,
    value: Generator<V>,
) -> Generator<BTreeMap<K, V>>
where
    K: Ord + Clone + 'static,
    V: Clone + 'static,
{
    type InsertFn<K, V> = Rc<dyn Fn((BTreeMap<K, V>, K, V)) -> BTreeMap<K, V>>;
    let cardinality = entries.cardinality * key.cardinality * value.cardinality;
    let pure = entries.is_pure() && key.is_pure() && value.is_pure();
    let insert_fn: InsertFn<K, V> = Rc::new(|(mut entries, key, value)| {
        entries.insert(key, value);
        entries
    });
    Generator::with_pure_state(
        cardinality,
        pure,
        (entries, key, value, insert_fn),
        |(entries, key, value, insert_fn), rng| {
            let a = entries.sample(rng)?;
            let b = key.sample(rng)?;
            let c = value.sample(rng)?;
            Some(shrink::map_rc((a, b, c).product(), insert_fn))
        },
        |(entries, key, value, _), rng| {
            let mut a = entries.sample_head_pure(rng)?;
            let b = key.sample_head_pure(rng)?;
            let c = value.sample_head_pure(rng)?;
            a.insert(b, c);
            Some(a)
        },
    )
}

/// A generator of `HashMap`s from `entries` with an entry from `key` and
/// `value` inserted, replacing an equal key's: minigun-py's
/// `dict_insert`. The map, key and value shrink round-robin.
#[must_use]
// The default hasher, as every hash generator of the crate builds.
#[allow(clippy::implicit_hasher)]
pub fn hash_map_insert<K, V>(
    entries: Generator<HashMap<K, V>>,
    key: Generator<K>,
    value: Generator<V>,
) -> Generator<HashMap<K, V>>
where
    K: Hash + Eq + Clone + 'static,
    V: Clone + 'static,
{
    braided_triple(entries, key, value).map(|(mut entries, key, value)| {
        entries.insert(key, value);
        entries
    })
}

/// A generator of `BTreeSet`s with one element from each generator,
/// drawn in order: minigun-py's `map_set`. Equal elements collapse, so a
/// set may hold fewer elements than there are generators. The elements
/// shrink one at a time, round-robin.
#[must_use]
pub fn map_btree_set<T: Ord + Clone + 'static>(
    generators: Vec<Generator<T>>,
) -> Generator<BTreeSet<T>> {
    let pure = generators.iter().all(Generator::is_pure);
    let to_set: Rc<dyn Fn(Vec<T>) -> BTreeSet<T>> =
        Rc::new(|elements| elements.into_iter().collect());
    Generator::with_pure_state(
        product(&generators),
        pure,
        (generators, to_set),
        |(generators, to_set), rng| {
            Some(shrink::map_rc(
                shrink::braid(sample_all(rng, generators)?),
                to_set,
            ))
        },
        |(generators, _), rng| {
            let mut set = BTreeSet::new();
            for g in generators {
                set.insert(g.sample_head_pure(rng)?);
            }
            Some(set)
        },
    )
}

/// A generator of `HashSet`s with one element from each generator, drawn
/// in order: minigun-py's `map_set`. Equal elements collapse, so a set
/// may hold fewer elements than there are generators. The elements
/// shrink one at a time, round-robin.
#[must_use]
pub fn map_hash_set<T: Hash + Eq + Clone + 'static>(
    generators: Vec<Generator<T>>,
) -> Generator<HashSet<T>> {
    map_vec(generators).map(|elements| elements.into_iter().collect())
}

/// A generator of `BTreeSet`s from `items` with a value from `item`
/// inserted: minigun-py's `set_add`. The set and the value shrink
/// round-robin.
#[must_use]
pub fn btree_set_insert<T: Ord + Clone + 'static>(
    items: Generator<BTreeSet<T>>,
    item: Generator<T>,
) -> Generator<BTreeSet<T>> {
    let cardinality = items.cardinality * item.cardinality;
    let pure = items.is_pure() && item.is_pure();
    let insert_fn: MapFn<(BTreeSet<T>, T), BTreeSet<T>> =
        Rc::new(|(mut items, item)| {
            items.insert(item);
            items
        });
    Generator::with_pure_state(
        cardinality,
        pure,
        (items, item, insert_fn),
        |(items, item, insert_fn), rng| {
            let a = items.sample(rng)?;
            let b = item.sample(rng)?;
            Some(shrink::map_rc((a, b).product(), insert_fn))
        },
        |(items, item, _), rng| {
            let mut a = items.sample_head_pure(rng)?;
            let b = item.sample_head_pure(rng)?;
            a.insert(b);
            Some(a)
        },
    )
}

/// A generator of `HashSet`s from `items` with a value from `item`
/// inserted: minigun-py's `set_add`. The set and the value shrink
/// round-robin.
#[must_use]
// The default hasher, as every hash generator of the crate builds.
#[allow(clippy::implicit_hasher)]
pub fn hash_set_insert<T>(
    items: Generator<HashSet<T>>,
    item: Generator<T>,
) -> Generator<HashSet<T>>
where
    T: Hash + Eq + Clone + 'static,
{
    braided_pair(items, item).map(|(mut items, item)| {
        items.insert(item);
        items
    })
}

/// The maximal runs of equal owners in a schedule, as half-open
/// `(start, end)` ranges.
fn runs(schedule: &[usize]) -> Vec<(usize, usize)> {
    let mut runs = Vec::new();
    let mut start = 0;
    for index in 1..=schedule.len() {
        if index == schedule.len() || schedule[index] != schedule[start] {
            runs.push((start, index));
            start = index;
        }
    }
    runs
}

/// Schedules with one run moved next to the owner's adjacent run.
///
/// For each two consecutive runs of one owner, the later run is moved
/// back to the earlier, then the earlier forward to the later. Each owner
/// keeps the order of its steps, and every move removes at least one
/// switch between owners, so repeated moves end.
fn joined(schedule: &[usize], owners: usize) -> Vec<Vec<usize>> {
    let mut moves = Vec::new();
    let mut previous: Vec<Option<(usize, usize)>> = vec![None; owners];
    for (start, end) in runs(schedule) {
        let owner = schedule[start];
        if let Some((first, last)) = previous[owner] {
            let between = &schedule[last..start];
            let run = &schedule[start..end];
            let earlier = &schedule[first..last];
            let rest = &schedule[end..];
            moves.push([&schedule[..last], run, between, rest].concat());
            moves.push(
                [&schedule[..first], between, earlier, run, rest].concat(),
            );
        }
        previous[owner] = Some((start, end));
    }
    moves
}

/// Whether two steps match: equal, or both unequal to themselves (NaN),
/// where minigun-py matches a step by identity.
fn same<T: PartialEq>(a: &T, b: &T) -> bool {
    a == b || (a.ne(a) && b.ne(b))
}

/// The schedule with an owner's steps realigned to a shrunk program.
///
/// Steps up to the first element that differs keep their places; steps
/// beyond the common prefix are removed from, or inserted at, the place
/// where the programs first differ.
fn realigned<T: PartialEq>(
    schedule: &[usize],
    owner: usize,
    old: &[T],
    new: &[T],
) -> Vec<usize> {
    let prefix = old.iter().zip(new).take_while(|(a, b)| same(a, b)).count();
    let places: Vec<usize> = (0..schedule.len())
        .filter(|&index| schedule[index] == owner)
        .collect();
    if new.len() <= old.len() {
        let dropped = &places[prefix..prefix + (old.len() - new.len())];
        return (0..schedule.len())
            .filter(|index| !dropped.contains(index))
            .map(|index| schedule[index])
            .collect();
    }
    let at = if prefix > 0 {
        places[prefix - 1] + 1
    } else {
        places.first().copied().unwrap_or(0)
    };
    let inserted = std::iter::repeat_n(owner, new.len() - old.len());
    schedule[..at]
        .iter()
        .copied()
        .chain(inserted)
        .chain(schedule[at..].iter().copied())
        .collect()
}

/// The dissection of the interleaving of `programs` by `schedule`.
fn interleaving<T: Clone + PartialEq + 'static>(
    programs: Rc<Vec<Dissection<Vec<T>>>>,
    schedule: Rc<[usize]>,
) -> Dissection<Vec<T>> {
    let mut cursors = vec![0; programs.len()];
    let head = schedule
        .iter()
        .map(|&owner| {
            let step = programs[owner].head[cursors[owner]].clone();
            cursors[owner] += 1;
            step
        })
        .collect();
    let mut dimensions: Vec<_> = (0..programs.len())
        .map(|owner| {
            let programs = Rc::clone(&programs);
            let schedule = Rc::clone(&schedule);
            Stream::new(move || {
                let children = programs[owner].shrinks.iter();
                let programs = Rc::clone(&programs);
                let schedule = Rc::clone(&schedule);
                children.map(move |child| {
                    let old = &programs[owner].head;
                    let schedule =
                        realigned(&schedule, owner, old, &child.head);
                    let mut replaced = (*programs).clone();
                    replaced[owner] = child;
                    interleaving(Rc::new(replaced), schedule.into())
                })
            })
        })
        .collect();
    dimensions.push(Stream::new(move || {
        let programs = Rc::clone(&programs);
        joined(&schedule, programs.len())
            .into_iter()
            .map(move |schedule| {
                interleaving(Rc::clone(&programs), schedule.into())
            })
    }));
    Dissection::new(head, Stream::braid(dimensions))
}

/// A generator of interleavings of programs: one vector drawn from each
/// generator, merged in a random order that keeps the order of each.
///
/// Every interleaving of the drawn vectors is equally likely. This models
/// nondeterministic arrival, such as requests from concurrent clients or
/// messages between nodes, when each step runs to completion before the
/// next starts.
///
/// An interleaving shrinks its programs, each with its own generator's
/// shrinks, so a program keeps whatever structure its generator gives
/// it. The steps of a shrunk program keep their places in the schedule
/// up to the first step that changed (compared with `==`, two NaNs
/// matching, which is why steps must be `PartialEq`). An
/// interleaving also shrinks toward fewer switches between programs, by
/// moving a run of one program's steps next to its adjacent run, so a
/// counterexample keeps only the switches it needs. This is minigun-py's
/// `interleave`.
///
/// The domain of two or more programs is reported as
/// [`INFINITE`](Cardinality::INFINITE), as for
/// [`bind`](Generator::bind).
///
/// ```
/// use minigun::generate::{bounded_vecs, constant, interleave};
/// use minigun::Rng;
///
/// let merged = interleave(vec![
///     bounded_vecs(2, 2, constant('a')),
///     bounded_vecs(2, 2, constant('b')),
/// ]);
/// let drawn = merged.sample(&mut Rng::seed(1)).unwrap().head;
/// assert_eq!(drawn.iter().filter(|&&step| step == 'a').count(), 2);
/// ```
#[must_use]
pub fn interleave<T: Clone + PartialEq + 'static>(
    programs: Vec<Generator<Vec<T>>>,
) -> Generator<Vec<T>> {
    let product = product(&programs);
    let cardinality = if programs.len() < 2 || product == Cardinality::ZERO {
        product
    } else {
        Cardinality::INFINITE
    };
    Generator::new(cardinality, move |rng| {
        let dissections = sample_all(rng, &programs)?;
        let mut schedule: Vec<usize> = dissections
            .iter()
            .enumerate()
            .flat_map(|(owner, dissection)| {
                std::iter::repeat_n(owner, dissection.head.len())
            })
            .collect();
        for index in (1..schedule.len()).rev() {
            let other = rng.draw_int(0, index);
            schedule.swap(index, other);
        }
        Some(interleaving(Rc::new(dissections), schedule.into()))
    })
}

/// Draws [`examples`] may make per value requested before it gives up on
/// a generator that discards nearly everything it draws.
pub const EXAMPLE_DRAWS_PER_VALUE: usize = 10;

/// `count` values drawn from `generator` with the source
/// [`Rng::seed`]`(seed)`, discards skipped, for looking at what a
/// generator produces.
///
/// The values are the ones a property over the generator would be tested
/// with, so checking them is a quick way to see whether a generator
/// produces the cases a law needs.
///
/// ```
/// use minigun::generate::{examples, int_range};
///
/// let digits = examples(&int_range(0, 9), 5, 1);
/// assert_eq!(digits.len(), 5);
/// assert!(digits.iter().all(|digit| (0..=9).contains(digit)));
/// ```
///
/// # Panics
///
/// When the generator discards so many draws that `count` values take
/// more than [`EXAMPLE_DRAWS_PER_VALUE`]` * count` draws (at most
/// `usize::MAX`).
#[must_use]
pub fn examples<T: Clone + 'static>(
    generator: &Generator<T>,
    count: usize,
    seed: u64,
) -> Vec<T> {
    let mut rng = Rng::seed(seed);
    let draws = EXAMPLE_DRAWS_PER_VALUE.saturating_mul(count);
    let mut values = Vec::with_capacity(count.min(1024));
    for _ in 0..draws {
        if values.len() == count {
            break;
        }
        if let Some(dissection) = generator.sample(&mut rng) {
            values.push(dissection.head);
        }
    }
    assert!(
        values.len() == count,
        "examples drew {draws} times but the generator discarded all but \
         {} of the draws; {count} values were requested",
        values.len()
    );
    values
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::generate::{bools, bounded_vecs, vecs};
    use crate::testing::heads;

    fn draws<T: Clone + 'static>(
        generator: &Generator<T>,
        seed: u64,
        count: usize,
    ) -> Vec<T> {
        examples(generator, count, seed)
    }

    #[test]
    fn one_of_shrinks_toward_the_first_value() {
        let generator = one_of(&["x", "y", "z"]);
        assert_eq!(generator.cardinality(), Cardinality::finite(3));
        let mut rng = Rng::seed(1);
        for _ in 0..20 {
            let tree = generator.sample(&mut rng).unwrap();
            assert!(tree.head == "x" || heads(&tree)[0] == "x");
        }
    }

    #[test]
    fn subsets_keep_slice_order() {
        let generator = subset_of(&[1, 2, 3, 4]);
        assert_eq!(generator.cardinality(), Cardinality::finite(16));
        for subset in draws(&generator, 2, 100) {
            assert!(subset.is_sorted() && subset.len() <= 4);
        }
        assert_eq!(subset_of::<u8>(&[]).cardinality(), Cardinality::ONE);
    }

    #[test]
    fn choices_draw_from_every_generator() {
        let generator = choice(vec![constant(0), constant(1), constant(2)]);
        assert_eq!(generator.cardinality(), Cardinality::finite(3));
        let drawn = draws(&generator, 3, 60);
        assert!((0..3).all(|value| drawn.contains(&value)));
        let weighted =
            weighted_choice(vec![(0, constant(0)), (3, constant(1))]);
        assert!(draws(&weighted, 4, 50).iter().all(|&value| value == 1));
    }

    #[test]
    fn lazy_builds_once() {
        let built = Rc::new(std::cell::Cell::new(0));
        let counter = Rc::clone(&built);
        let generator = lazy(move || {
            counter.set(counter.get() + 1);
            bools()
        });
        assert_eq!(built.get(), 0);
        let _ = draws(&generator, 5, 10);
        assert_eq!(built.get(), 1);
    }

    #[test]
    fn rngs_fork_reproducibly() {
        let mut first = draws(&rngs(), 6, 2);
        let mut again = draws(&rngs(), 6, 2);
        assert_eq!(first[0].next_u64(), again[0].next_u64());
        assert_ne!(first[0].next_u64(), first[1].next_u64());
    }

    #[test]
    fn fixed_shape_collections() {
        let generator = map_vec(vec![int_range(0, 4), int_range(0, 2)]);
        assert_eq!(generator.cardinality(), Cardinality::finite(15));
        let pushed = vec_push(bounded_vecs(1, 1, constant(7)), constant(8));
        assert_eq!(draws(&pushed, 7, 1), [vec![7, 8]]);
        let map = map_btree_map(vec![("a", constant(1)), ("b", constant(2))]);
        assert_eq!(draws(&map, 8, 1)[0], BTreeMap::from([("a", 1), ("b", 2)]));
        let inserted =
            hash_map_insert(map_hash_map(vec![]), constant("k"), constant(3));
        assert_eq!(draws(&inserted, 9, 1)[0], HashMap::from([("k", 3)]));
        let set = map_btree_set(vec![constant(2), constant(2), constant(1)]);
        assert_eq!(draws(&set, 10, 1)[0], BTreeSet::from([1, 2]));
        let added =
            hash_set_insert(map_hash_set(vec![constant(1)]), constant(1));
        assert_eq!(draws(&added, 11, 1)[0], HashSet::from([1]));
        let added =
            btree_set_insert(map_btree_set(vec![constant(1)]), constant(0));
        assert_eq!(draws(&added, 12, 1)[0], BTreeSet::from([0, 1]));
        let inserted = btree_map_insert(
            map_btree_map(vec![(1, constant('a'))]),
            constant(1),
            constant('b'),
        );
        assert_eq!(draws(&inserted, 13, 1)[0], BTreeMap::from([(1, 'b')]));
    }

    #[test]
    fn interleavings_keep_each_programs_order() {
        let generator = interleave(vec![
            bounded_vecs(0, 5, int_range(0, 9)),
            bounded_vecs(0, 5, int_range(10, 19)),
        ]);
        assert_eq!(generator.cardinality(), Cardinality::INFINITE);
        let single = interleave(vec![bounded_vecs(0, 1, bools())]);
        assert_eq!(single.cardinality(), Cardinality::finite(3));
        let mut rng = Rng::seed(14);
        for _ in 0..50 {
            let tree = generator.sample(&mut rng).unwrap();
            for merged in std::iter::once(tree.head.clone()).chain(heads(&tree))
            {
                let low: Vec<_> = merged.iter().filter(|&&x| x < 10).collect();
                let high: Vec<_> =
                    merged.iter().filter(|&&x| x >= 10).collect();
                assert_eq!(merged.len(), low.len() + high.len());
            }
        }
    }

    #[test]
    fn schedule_moves_follow_minigun_py() {
        // minigun-py: list(_joined([0, 1, 0, 1, 1, 0])).
        assert_eq!(
            joined(&[0, 1, 0, 1, 1, 0], 2),
            [
                vec![0, 0, 1, 1, 1, 0],
                vec![1, 0, 0, 1, 1, 0],
                vec![0, 1, 1, 1, 0, 0],
                vec![0, 0, 1, 1, 1, 0],
                vec![0, 1, 0, 0, 1, 1],
                vec![0, 1, 1, 1, 0, 0],
            ]
        );
        assert_eq!(realigned(&[0, 1, 0, 1, 0], 0, &[5, 6, 7], &[5]), [0, 1, 1]);
        assert_eq!(realigned(&[1, 0, 1], 0, &[5], &[5, 8, 9]), [1, 0, 0, 0, 1]);
        assert_eq!(realigned(&[1, 1], 0, &[] as &[i32], &[4]), [0, 1, 1]);
        // minigun-py matches the NaN by identity and drops the last place.
        let nan = f64::NAN;
        assert_eq!(
            realigned(&[0, 1, 0, 0], 0, &[nan, 5.0, 5.0], &[nan, 5.0]),
            [0, 1, 0]
        );
        assert_eq!(
            realigned(&[0, 1, 0, 1, 0], 0, &[5, 6, 7], &[6, 7]),
            [1, 0, 1, 0]
        );
    }

    #[test]
    fn examples_skip_discards_and_refuse_a_hopeless_generator() {
        let even = vecs(bools()).filter(|xs| xs.len() % 2 == 0);
        assert!(examples(&even, 20, 15).iter().all(|xs| xs.len() % 2 == 0));
        assert_eq!(examples(&bools(), 0, 16), [false; 0]);
    }

    #[test]
    #[should_panic(expected = "examples drew 30 times")]
    fn examples_refuse_a_generator_that_discards_everything() {
        let _ = examples(&bools().filter(|_| false), 3, 17);
    }

    #[test]
    #[should_panic(expected = "map_btree_map requires distinct keys")]
    fn fixed_key_maps_refuse_duplicate_keys() {
        let _ = map_btree_map(vec![(1, bools()), (1, bools())]);
    }

    #[test]
    #[should_panic(expected = "map_hash_map requires distinct keys")]
    fn fixed_key_hash_maps_refuse_duplicate_keys() {
        let _ = map_hash_map(vec![(1, bools()), (1, bools())]);
    }

    #[test]
    #[should_panic(expected = "one_of requires at least one value")]
    fn one_of_refuses_no_values() {
        let _ = one_of::<u8>(&[]);
    }

    #[test]
    #[should_panic(expected = "choice requires at least one generator")]
    fn choice_refuses_no_generators() {
        let _ = choice::<u8>(vec![]);
    }

    #[test]
    #[should_panic(
        expected = "weighted_choice requires a positive total weight"
    )]
    fn weighted_choice_refuses_zero_weights() {
        let _ = weighted_choice(vec![(0, bools())]);
    }

    /// Interleaving trees from minigun-py's `_interleaving` over
    /// `_sequence_dissection` programs.
    #[test]
    fn interleaving_trees_follow_minigun_py() {
        let program = |values: &[i32]| {
            let elements =
                values.iter().map(|&x| shrink::integer(0, x)).collect();
            shrink::sequence(elements, 0)
        };
        let tree = interleaving(
            Rc::new(vec![program(&[2, 1]), program(&[3])]),
            vec![0, 1, 0].into(),
        );
        let expected: [&[i32]; 12] = [
            &[3],
            &[2, 1],
            &[2, 1, 3],
            &[3, 1],
            &[2, 0, 1],
            &[3, 2, 1],
            &[2, 3],
            &[2, 1, 1],
            &[0, 3, 1],
            &[2, 2, 1],
            &[1, 3, 1],
            &[2, 3, 0],
        ];
        assert_eq!(heads(&tree), expected);
        let grand: Vec<Vec<Vec<i32>>> = tree
            .shrinks
            .iter()
            .take(4)
            .map(|child| child.shrinks.iter().take(6).map(|g| g.head).collect())
            .collect();
        assert_eq!(
            grand,
            [
                vec![vec![], vec![0], vec![1], vec![2]],
                vec![
                    vec![],
                    vec![1],
                    vec![2],
                    vec![0, 1],
                    vec![1, 1],
                    vec![2, 0]
                ],
                vec![
                    vec![3],
                    vec![2, 1],
                    vec![1, 3],
                    vec![2, 1, 0],
                    vec![2, 3],
                    vec![2, 1, 1]
                ],
                vec![
                    vec![3],
                    vec![1],
                    vec![3, 0],
                    vec![0, 1],
                    vec![1, 1],
                    vec![2, 1]
                ],
            ]
        );
        let tree = interleaving(
            Rc::new(vec![program(&[1, 1]), program(&[1, 1])]),
            vec![0, 1, 0, 1].into(),
        );
        let lengths: Vec<usize> = heads(&tree).iter().map(Vec::len).collect();
        assert_eq!(lengths, [2, 2, 4, 3, 3, 4, 3, 3, 4, 4, 4, 4, 4, 4]);
        let values: Vec<Vec<i32>> = heads(&tree).into_iter().skip(9).collect();
        assert_eq!(
            values,
            [
                vec![0, 1, 1, 1],
                vec![1, 0, 1, 1],
                vec![1, 1, 1, 1],
                vec![1, 1, 0, 1],
                vec![1, 1, 1, 0]
            ]
        );
    }

    /// Draws cross-checked against an independent Python reimplementation
    /// of minigun-py's draw procedures over the same random source.
    #[test]
    fn combinator_draws_are_pinned() {
        let program = |owner: i32| {
            bounded_vecs(0, 4, int_range(owner * 10, owner * 10 + 9))
        };
        let merged = interleave(vec![program(0), program(1)]);
        let expected: [&[i32]; 5] = [
            &[5, 15, 4, 16, 15, 15, 4],
            &[16, 2, 6, 7],
            &[3, 11, 14],
            &[7, 4],
            &[10],
        ];
        assert_eq!(draws(&merged, 31, 5), expected);
        let weighted = weighted_choice(vec![
            (1, constant(0)),
            (3, constant(1)),
            (0, constant(2)),
            (2, constant(3)),
        ]);
        assert_eq!(
            draws(&weighted, 32, 16),
            [1, 1, 1, 1, 0, 0, 1, 3, 3, 0, 1, 1, 1, 1, 1, 1]
        );
        let expected: [&[i32]; 6] =
            [&[0, 3], &[0, 2, 3, 4], &[0, 3], &[4], &[0, 3], &[1, 2, 4]];
        assert_eq!(draws(&subset_of(&[0, 1, 2, 3, 4]), 33, 6), expected);
    }
}
