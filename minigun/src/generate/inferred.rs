//! The [`Generate`] trait: a type's default generator.

use std::any::{Any, TypeId};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::hash::{BuildHasher, Hash};
use std::marker::PhantomData;

use super::{
    DEFAULT_ALPHABET, Generator, arrays, bools, boxes, btree_maps, btree_sets,
    chars, constant, floats, hash_maps, hash_sets, ints, options, results,
    rngs, strings, tuples, vec_deques, vecs,
};
use crate::cardinality::Cardinality;
use crate::rng::Rng;

/// Types with a default generator: the counterpart of minigun-py's
/// `infer`, where a type without one is a compile error rather than
/// `None`.
///
/// A property macro draws a parameter from its type's generator when no
/// generator is named for it. Rust adds `char`, `Result`, `Box`, arrays,
/// `VecDeque` and the B-tree collections, and strings draw from
/// [`DEFAULT_ALPHABET`] where minigun-py's draw from `string.printable`.
/// The defaults:
///
/// | Type | Generator |
/// |---|---|
/// | `bool` | [`bools`] |
/// | integers | [`ints`] |
/// | `f32`, `f64` | [`floats`] |
/// | `char` | [`chars`]`(`[`DEFAULT_ALPHABET`]`)` |
/// | `String` | [`strings`]`(`[`DEFAULT_ALPHABET`]`)` |
/// | `()` | [`constant`]`(())` |
/// | [`Rng`] | [`rngs`] |
/// | `Option<T>`, `Result<T, E>`, `Box<T>`, `[T; N]` | [`options`], [`results`], [`boxes`], [`arrays`] |
/// | `Vec<T>`, `VecDeque<T>` | [`vecs`], [`vec_deques`] |
/// | `BTreeMap`, `HashMap` (any hasher), `BTreeSet`, `HashSet` (any hasher) | [`btree_maps`], [`hash_maps`], [`btree_sets`], [`hash_sets`] |
/// | tuples of one to twelve | [`tuples`] |
/// | `PhantomData<T>` | [`constant`]`(PhantomData)` |
///
/// Structs and enums get one with `#[derive(Generate)]` (see
/// [`crate::Generate`](macro@crate::Generate)), from their fields'
/// generators.
///
/// ```
/// use minigun::generate::Generate;
/// use minigun::Rng;
///
/// let pairs = <(bool, Vec<u8>)>::generator();
/// let drawn = pairs.sample(&mut Rng::seed(1)).unwrap();
/// assert!(drawn.head.1.len() <= 100);
/// ```
#[diagnostic::on_unimplemented(
    message = "`{Self}` has no default generator: it does not implement \
               `Generate`",
    label = "no default generator",
    note = "derive `Generate` for it, implement it by hand, or name a \
            generator for this argument or field"
)]
pub trait Generate: Clone + 'static {
    /// The type's default generator.
    fn generator() -> Generator<Self>;
}

impl Generate for bool {
    fn generator() -> Generator<Self> {
        bools()
    }
}

macro_rules! integer_impls {
    ($($T:ty)+) => {$(
        impl Generate for $T {
            fn generator() -> Generator<Self> {
                ints()
            }
        }
    )+};
}

integer_impls! { u8 u16 u32 u64 u128 usize i8 i16 i32 i64 i128 isize }

impl Generate for f32 {
    fn generator() -> Generator<Self> {
        floats()
    }
}

impl Generate for f64 {
    fn generator() -> Generator<Self> {
        floats()
    }
}

impl Generate for char {
    fn generator() -> Generator<Self> {
        chars(DEFAULT_ALPHABET)
    }
}

impl Generate for String {
    fn generator() -> Generator<Self> {
        strings(DEFAULT_ALPHABET)
    }
}

impl Generate for () {
    fn generator() -> Generator<Self> {
        constant(())
    }
}

impl Generate for Rng {
    fn generator() -> Generator<Self> {
        rngs()
    }
}

impl<T: Generate> Generate for Option<T> {
    fn generator() -> Generator<Self> {
        options(T::generator())
    }
}

impl<T: Generate, E: Generate> Generate for Result<T, E> {
    fn generator() -> Generator<Self> {
        results(T::generator(), E::generator())
    }
}

impl<T: Generate> Generate for Box<T> {
    fn generator() -> Generator<Self> {
        boxes(T::generator())
    }
}

impl<T: Generate, const N: usize> Generate for [T; N] {
    fn generator() -> Generator<Self> {
        arrays(T::generator())
    }
}

impl<T: Generate> Generate for Vec<T> {
    fn generator() -> Generator<Self> {
        vecs(T::generator())
    }
}

impl<T: Generate> Generate for VecDeque<T> {
    fn generator() -> Generator<Self> {
        vec_deques(T::generator())
    }
}

impl<K: Generate + Ord, V: Generate> Generate for BTreeMap<K, V> {
    fn generator() -> Generator<Self> {
        btree_maps(K::generator(), V::generator())
    }
}

impl<K, V, S> Generate for HashMap<K, V, S>
where
    K: Generate + Hash + Eq,
    V: Generate,
    S: BuildHasher + Default + Clone + 'static,
{
    fn generator() -> Generator<Self> {
        // Rebuilt with the hasher; draws and shrinks are hash_maps'.
        hash_maps(K::generator(), V::generator())
            .map(|map| map.into_iter().collect())
    }
}

impl<T: Generate + Ord> Generate for BTreeSet<T> {
    fn generator() -> Generator<Self> {
        btree_sets(T::generator())
    }
}

impl<T, S> Generate for HashSet<T, S>
where
    T: Generate + Hash + Eq,
    S: BuildHasher + Default + Clone + 'static,
{
    fn generator() -> Generator<Self> {
        // Rebuilt with the hasher; draws and shrinks are hash_sets'.
        hash_sets(T::generator()).map(|set| set.into_iter().collect())
    }
}

impl<T: ?Sized + 'static> Generate for PhantomData<T> {
    fn generator() -> Generator<Self> {
        constant(PhantomData)
    }
}

/// The state of a derived type's generator on this thread.
enum Knot {
    /// `build` is running; a generator asked for now is a reference back.
    Building,
    /// Built, ready to be shared.
    Built(Box<dyn Any>),
}

thread_local! {
    /// Derived types' generators by type, built once per thread. Only
    /// looked up, never iterated.
    static KNOTS: RefCell<BTreeMap<TypeId, Knot>> =
        const { RefCell::new(BTreeMap::new()) };
}

/// Resets a type's state when `build` unwinds, so a later call builds
/// again rather than refer to a generator that never existed.
struct Unbuilt(TypeId);

impl Drop for Unbuilt {
    fn drop(&mut self) {
        let _ = KNOTS.try_with(|knots| knots.borrow_mut().remove(&self.0));
    }
}

/// What the table holds for `T`, after marking it as being built when
/// it holds nothing; `None` when it must be built now.
fn known<T: Generate>() -> Option<Generator<T>> {
    let key = TypeId::of::<T>();
    let entry = KNOTS.try_with(|knots| {
        let mut knots = knots.borrow_mut();
        match knots.get(&key) {
            Some(Knot::Built(shared)) => Some(
                shared
                    .downcast_ref::<Generator<T>>()
                    .expect("a generator of the type it is keyed by")
                    .clone(),
            ),
            // A reference back, drawn only once `build` has returned.
            // It looks the generator up at each draw rather than hold
            // it, so no generator holds itself and the table stays its
            // only owner.
            Some(Knot::Building) => {
                Some(Generator::new(Cardinality::INFINITE, |rng| {
                    T::generator().sample(rng)
                }))
            }
            None => {
                knots.insert(key, Knot::Building);
                None
            }
        }
    });
    // Past the table's destruction at thread exit, nothing is cached.
    entry.unwrap_or(None)
}

/// The generator `#[derive(Generate)]` gives a type: `build`'s, built
/// once per thread and shared.
///
/// A type that contains itself asks for its own generator while `build`
/// is running; it then gets a generator that refers back to the one
/// being built, looked up at each draw, so a recursive type's generator
/// is finite and its cardinality infinite, while a type that does not
/// contain itself keeps its exact cardinality. The table is keyed by
/// type and never iterated, so draws do not depend on its order.
#[doc(hidden)]
pub fn derived<T: Generate>(
    build: impl FnOnce() -> Generator<T>,
) -> Generator<T> {
    if let Some(generator) = known::<T>() {
        return generator;
    }
    let key = TypeId::of::<T>();
    let unbuilt = Unbuilt(key);
    let generator = build();
    std::mem::forget(unbuilt);
    let _ = KNOTS.try_with(|knots| {
        knots
            .borrow_mut()
            .insert(key, Knot::Built(Box::new(generator.clone())));
    });
    generator
}

macro_rules! tuple_impls {
    ($( ($($T:ident),+) )+) => {$(
        impl<$($T: Generate),+> Generate for ($($T,)+) {
            fn generator() -> Generator<Self> {
                tuples(($($T::generator(),)+))
            }
        }
    )+};
}

tuple_impls! {
    (A)
    (A, B)
    (A, B, C)
    (A, B, C, D)
    (A, B, C, D, E)
    (A, B, C, D, E, F)
    (A, B, C, D, E, F, G)
    (A, B, C, D, E, F, G, H)
    (A, B, C, D, E, F, G, H, I)
    (A, B, C, D, E, F, G, H, I, J)
    (A, B, C, D, E, F, G, H, I, J, K)
    (A, B, C, D, E, F, G, H, I, J, K, L)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::generate::examples;

    /// The default generator draws as the generator it names.
    fn same_draws<T: Generate + PartialEq + std::fmt::Debug>(
        named: &Generator<T>,
    ) {
        for seed in 0..5 {
            assert_eq!(
                examples(&T::generator(), 20, seed),
                examples(named, 20, seed)
            );
        }
    }

    #[test]
    fn defaults_are_the_named_generators() {
        same_draws(&bools());
        same_draws(&ints::<i32>());
        same_draws(&ints::<u128>());
        same_draws(&floats::<f64>());
        same_draws(&chars(DEFAULT_ALPHABET));
        same_draws(&strings(DEFAULT_ALPHABET));
        same_draws(&options(ints::<u8>()));
        same_draws(&results(bools(), strings(DEFAULT_ALPHABET)));
        same_draws(&arrays::<i16, 3>(ints()));
        same_draws(&vecs(ints::<i64>()));
        same_draws(&btree_maps(ints::<u8>(), bools()));
        same_draws(&hash_sets(chars(DEFAULT_ALPHABET)));
        same_draws(&tuples((bools(), ints::<u8>(), constant(()))));
        assert_eq!(<()>::generator().cardinality(), Cardinality::ONE);
        assert_eq!(bool::generator().cardinality(), Cardinality::finite(2));
    }

    /// A hasher of its own, to check the hasher-generic impls.
    #[derive(Default)]
    struct Fnv(u64);

    impl std::hash::Hasher for Fnv {
        fn finish(&self) -> u64 {
            self.0
        }

        fn write(&mut self, bytes: &[u8]) {
            for &byte in bytes {
                self.0 =
                    (self.0 ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
            }
        }
    }

    type FnvState = std::hash::BuildHasherDefault<Fnv>;

    #[test]
    fn hash_collections_take_any_hasher() {
        let custom =
            examples(&HashMap::<u8, bool, FnvState>::generator(), 20, 3);
        let default = examples(&hash_maps(ints::<u8>(), bools()), 20, 3);
        for (a, b) in custom.iter().zip(&default) {
            assert_eq!(
                a.iter().collect::<BTreeMap<_, _>>(),
                b.iter().collect()
            );
        }
        let custom = examples(&HashSet::<char, FnvState>::generator(), 20, 4);
        let default = examples(&hash_sets(chars(DEFAULT_ALPHABET)), 20, 4);
        for (a, b) in custom.iter().zip(&default) {
            assert_eq!(a.iter().collect::<BTreeSet<_>>(), b.iter().collect());
        }
    }

    #[test]
    fn nested_defaults_compose() {
        type Nested =
            (Option<Box<u8>>, VecDeque<[bool; 2]>, HashMap<char, String>);
        let drawn = examples(&Nested::generator(), 20, 9);
        assert_eq!(drawn.len(), 20);
        let mut rngs = examples(&Rng::generator(), 2, 9);
        assert_ne!(rngs[0].next_u64(), rngs[1].next_u64());
    }

    /// Runs `body` on a fresh thread, with an empty table of derived
    /// generators.
    fn fresh<R: Send + 'static>(
        body: impl FnOnce() -> R + Send + 'static,
    ) -> R {
        std::thread::spawn(body)
            .join()
            .expect("the thread finishes")
    }

    thread_local! {
        static BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
        static FRAGILE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    /// `u8`'s generator, counting the builds that ask for it.
    fn counted() -> Generator<u8> {
        BUILDS.with(|builds| builds.set(builds.get() + 1));
        u8::generator()
    }

    /// `u8`'s generator, or a panic while `FRAGILE` is set.
    fn fragile() -> Generator<u8> {
        assert!(!FRAGILE.with(std::cell::Cell::get), "fragile");
        u8::generator()
    }

    #[derive(Clone, Debug, PartialEq, crate::Generate)]
    struct Counted(#[generate(with = counted())] u8);

    #[derive(Clone, Debug, PartialEq, crate::Generate)]
    enum Rec {
        #[generate(weight = 3)]
        Leaf(#[generate(with = counted())] u8),
        Node(Box<Rec>, Box<Rec>),
    }

    #[derive(Clone, Debug, PartialEq, crate::Generate)]
    struct Fragile(#[generate(with = fragile())] u8);

    #[derive(Clone, Debug, PartialEq, crate::Generate)]
    enum Ping {
        #[generate(weight = 2)]
        Stop,
        Go(Box<Pong>),
    }

    #[derive(Clone, Debug, PartialEq, crate::Generate)]
    struct Pong(u8, Ping);

    #[test]
    fn derived_generators_build_once_per_thread() {
        let builds = fresh(|| {
            let _ = Counted::generator();
            let _ = Counted::generator();
            BUILDS.with(std::cell::Cell::get)
        });
        assert_eq!(builds, 1);
        let builds = fresh(|| {
            let trees = examples(&Rec::generator(), 30, 1);
            let _ = Rec::generator();
            assert_eq!(trees.len(), 30);
            BUILDS.with(std::cell::Cell::get)
        });
        assert_eq!(builds, 1);
    }

    #[test]
    fn a_failed_build_is_retried() {
        let drawn = fresh(|| {
            FRAGILE.with(|fragile| fragile.set(true));
            let failed = std::panic::catch_unwind(Fragile::generator);
            FRAGILE.with(|fragile| fragile.set(false));
            assert!(failed.is_err());
            examples(&Fragile::generator(), 5, 1)
        });
        assert_eq!(drawn.len(), 5);
    }

    #[test]
    fn mutually_recursive_types_tie_their_knots() {
        let pings_first = fresh(|| {
            let pings = Ping::generator();
            assert_eq!(pings.cardinality(), Cardinality::INFINITE);
            assert_eq!(Pong::generator().cardinality(), Cardinality::INFINITE);
            (examples(&pings, 30, 3), examples(&Pong::generator(), 30, 3))
        });
        let reversed = fresh(|| {
            let pongs = examples(&Pong::generator(), 30, 3);
            (examples(&Ping::generator(), 30, 3), pongs)
        });
        assert_eq!(pings_first, reversed);
    }

    #[test]
    #[allow(dead_code)] // The fields are drawn, never read.
    fn wide_structs_nest_their_tuples() {
        #[derive(Clone, crate::Generate)]
        struct Eleven(u8, u8, u8, u8, u8, u8, u8, u8, u8, u8, bool);
        #[derive(Clone, crate::Generate)]
        struct Twelve(u8, u8, u8, u8, u8, u8, u8, u8, u8, u8, u8, bool);
        #[derive(Clone, crate::Generate)]
        #[rustfmt::skip]
        struct TwentyFour(
            u8, u8, u8, u8, u8, u8, u8, u8, u8, u8, u8, u8,
            u8, u8, u8, u8, u8, u8, u8, u8, u8, u8, u8, bool,
        );
        let byte = Cardinality::finite(256);
        let power = |n| (0..n).fold(Cardinality::ONE, |c, _| c * byte);
        let two = Cardinality::finite(2);
        assert_eq!(Eleven::generator().cardinality(), power(10) * two);
        assert_eq!(Twelve::generator().cardinality(), power(11) * two);
        assert_eq!(TwentyFour::generator().cardinality(), power(23) * two);
        assert_eq!(examples(&TwentyFour::generator(), 3, 1).len(), 3);
    }
}
