//! The [`Generate`] trait: a type's default generator.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::hash::{BuildHasher, Hash};

use super::{
    DEFAULT_ALPHABET, Generator, arrays, bools, boxes, btree_maps, btree_sets,
    chars, constant, floats, hash_maps, hash_sets, ints, options, results,
    rngs, strings, tuples, vec_deques, vecs,
};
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
///
/// ```
/// use minigun::generate::Generate;
/// use minigun::Rng;
///
/// let pairs = <(bool, Vec<u8>)>::generator();
/// let drawn = pairs.sample(&mut Rng::seed(1)).unwrap();
/// assert!(drawn.head.1.len() <= 100);
/// ```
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
    use crate::cardinality::Cardinality;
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
}
