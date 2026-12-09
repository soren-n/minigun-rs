//! Properties of the string, wrapper and collection generators.
//!
//! As in `generate`, each law draws the generator's parameters from other
//! generators and samples the generator under test from its own source.

use std::collections::{BTreeMap, HashSet};

use minigun::generate::{
    DEFAULT_ALPHABET, PRINTABLE, arrays, bools, bounded_btree_maps,
    bounded_btree_sets, bounded_hash_maps, bounded_hash_sets, bounded_strings,
    bounded_vec_deques, bounded_vecs, boxes, btree_maps, btree_sets,
    char_range, chars, hash_maps, hash_sets, int_range, options, results,
    strings, vec_deques,
};
use minigun::shrink;
use minigun::{Cardinality, Spec, conj, prop};

use crate::support::{
    every_node, first_failing, heads, panic_message, samples, seeds,
};

/// Alphabets: one to eight distinct characters from `DEFAULT_ALPHABET`.
fn alphabets() -> minigun::Generator<String> {
    bounded_vecs(1, 8, chars(DEFAULT_ALPHABET)).map(|chars| {
        let mut seen = String::new();
        for c in chars {
            if !seen.contains(c) {
                seen.push(c);
            }
        }
        seen
    })
}

#[prop(
    "string alternatives remove characters, keeping the minimum length",
    value = bounded_strings(0, 12, DEFAULT_ALPHABET),
    min_length = int_range(0usize, 12)
)]
fn string_alternatives(value: String, min_length: usize) -> bool {
    let length = value.chars().count();
    let is_subsequence = |shorter: &str| {
        let mut rest = value.chars();
        shorter.chars().all(|c| rest.any(|d| d == c))
    };
    let alternatives = heads(&shrink::string(value.clone(), min_length));
    alternatives.iter().all(|alternative| {
        let shorter = alternative.chars().count();
        shorter < length
            && shorter >= min_length.min(length)
            && is_subsequence(alternative)
    }) && (length <= min_length || !alternatives.is_empty())
}

#[prop(
    "strings keep their alphabet and bounds while shrinking",
    seed = seeds(),
    alphabet = alphabets(),
    a = int_range(0usize, 10),
    b = int_range(0usize, 10)
)]
fn bounded_strings_shrink(
    seed: u64,
    alphabet: String,
    a: usize,
    b: usize,
) -> bool {
    let (low, high) = (a.min(b), a.max(b));
    let valid = |s: &String| {
        (low..=high).contains(&s.chars().count())
            && s.chars().all(|c| alphabet.contains(c))
    };
    samples(&bounded_strings(low, high, &alphabet), seed, 10)
        .into_iter()
        .all(|drawn| {
            every_node(&drawn, 2, &valid)
                && first_failing(drawn, |_| true).0.chars().count() == low
        })
}

#[prop(
    "unsized strings stay within 100 characters of their alphabet",
    seed = seeds(),
    alphabet = alphabets()
)]
fn unsized_strings(seed: u64, alphabet: String) -> bool {
    samples(&strings(&alphabet), seed, 20).iter().all(|drawn| {
        drawn.head.chars().count() <= 100
            && drawn.head.chars().all(|c| alphabet.contains(c))
    })
}

#[prop(
    "default-alphabet strings hold multi-byte characters",
    seed = seeds()
)]
fn multi_byte_strings(seed: u64) -> bool {
    // A character is multi-byte with chance 1/11: no
    // multi-byte character among the drawn ones has chance
    // far below 1e-12.
    let text: String = samples(&strings(DEFAULT_ALPHABET), seed, 100)
        .into_iter()
        .map(|drawn| drawn.head)
        .collect();
    text.chars().count() < 400 || text.len() > text.chars().count()
}

#[prop(
    "characters come from their alphabet and shrink to its first",
    seed = seeds(),
    alphabet = alphabets()
)]
fn characters(seed: u64, alphabet: String) -> bool {
    let first = alphabet.chars().next().expect("non-empty");
    samples(&chars(&alphabet), seed, 10)
        .into_iter()
        .all(|drawn| {
            every_node(&drawn, 2, &|c| alphabet.contains(*c))
                && first_failing(drawn, |_| true).0 == first
        })
}

#[prop(
    "character ranges stay in range and shrink to their lower bound",
    seed = seeds(),
    a = int_range(0u32, 0x10_ffff),
    b = int_range(0u32, 0x10_ffff)
)]
fn character_ranges(seed: u64, a: u32, b: u32) -> bool {
    let valid = |code: u32| char::from_u32(code).is_some();
    minigun::assume(valid(a) && valid(b));
    let (low, high) = (a.min(b), a.max(b));
    let drawn = (
        char::from_u32(low).expect("valid"),
        char::from_u32(high).expect("valid"),
    );
    // The edges of the surrogate gap and of Unicode, on every
    // attempt, since uniform bounds almost never reach them.
    let edges = [
        drawn,
        ('\u{d7ff}', '\u{e000}'),
        ('\u{d7ff}', '\u{d7ff}'),
        ('\u{e000}', '\u{e000}'),
        ('\0', char::MAX),
        (char::MAX, char::MAX),
        ('\0', '\0'),
    ];
    edges.into_iter().all(|(low, high)| {
        samples(&char_range(low, high), seed, 10)
            .into_iter()
            .all(|drawn| {
                every_node(&drawn, 2, &|c| (low..=high).contains(c))
                    && first_failing(drawn, |_| true).0 == low
            })
    })
}

#[prop(
    "a Some shrinks through its value and then to None",
    seed = seeds(),
    low = int_range(-100i32, 100),
    width = int_range(0i32, 100)
)]
fn options_shrink(seed: u64, low: i32, width: i32) -> bool {
    let high = low + width;
    samples(&options(int_range(low, high)), seed, 20)
        .into_iter()
        .all(|drawn| {
            let in_range =
                |x: &Option<i32>| x.is_none_or(|x| (low..=high).contains(&x));
            every_node(&drawn, 2, &in_range)
                && (drawn.head.is_none() || heads(&drawn).last() == Some(&None))
        })
}

#[prop("results shrink within their variant", seed = seeds())]
fn results_shrink(seed: u64) -> bool {
    let generator =
        results(int_range(0, 1000), bounded_strings(0, 5, PRINTABLE));
    samples(&generator, seed, 20).into_iter().all(|drawn| {
        let ok = drawn.head.is_ok();
        every_node(&drawn, 2, &|x| x.is_ok() == ok)
    })
}

#[prop(
    "arrays shrink one element at a time, to all zeros",
    seed = seeds()
)]
fn arrays_shrink(seed: u64) -> bool {
    samples(&arrays::<_, 4>(int_range(-50, 50)), seed, 10)
        .into_iter()
        .all(|drawn| {
            let head = drawn.head;
            heads(&drawn).iter().all(|array| {
                array.iter().zip(&head).filter(|(x, y)| x != y).count() == 1
            }) && first_failing(drawn, |_| true).0 == [0; 4]
        })
}

#[prop(
    "maps keep keys and values in their domains while shrinking, to empty",
    seed = seeds(),
    a = int_range(0usize, 6),
    b = int_range(0usize, 6)
)]
fn maps_shrink(seed: u64, a: usize, b: usize) -> bool {
    let (low, high) = (a.min(b), a.max(b));
    let generator =
        bounded_btree_maps(low, high, int_range(0, 20), int_range(-5, 5));
    let valid = |map: &BTreeMap<i32, i32>| {
        map.len() <= high
            && map
                .iter()
                .all(|(k, v)| (0..=20).contains(k) && (-5..=5).contains(v))
    };
    let hashed =
        bounded_hash_maps(low, high, int_range(0, 20), int_range(-5, 5));
    samples(&generator, seed, 10).into_iter().all(|drawn| {
        // Equal keys collapse, so the minimum, all keys and
        // values 0, holds one entry, or none.
        let minimum = BTreeMap::from([(0, 0)]);
        every_node(&drawn, 2, &valid)
            && first_failing(drawn, |_| true).0
                == if low > 0 { minimum } else { BTreeMap::new() }
    }) && samples(&hashed, seed, 10).into_iter().all(|drawn| {
        every_node(&drawn, 2, &|map| {
            map.len() <= high
                && map
                    .iter()
                    .all(|(k, v)| (0..=20).contains(k) && (-5..=5).contains(v))
        })
    })
}

#[prop(
    "sets keep their elements in their domain while shrinking",
    seed = seeds(),
    a = int_range(0usize, 6),
    b = int_range(0usize, 6)
)]
fn sets_shrink(seed: u64, a: usize, b: usize) -> bool {
    let (low, high) = (a.min(b), a.max(b));
    let ordered =
        samples(&bounded_btree_sets(low, high, int_range(-9, 9)), seed, 10);
    let hashed = samples(&bounded_hash_sets(low, high, bools()), seed, 10);
    ordered.into_iter().all(|drawn| {
        every_node(&drawn, 2, &|set| {
            set.len() <= high && set.iter().all(|x| (-9..=9).contains(x))
        })
    }) && hashed.into_iter().all(|drawn| {
        every_node(&drawn, 2, &|set: &HashSet<bool>| set.len() <= high.min(2))
    })
}

#[prop(
    "boxes, deques, zero-length arrays, and unbounded maps/sets stay in domain",
    seed = seeds(),
    a = int_range(0usize, 5),
    b = int_range(0usize, 5)
)]
fn boxes_deques_and_unbounded(seed: u64, a: usize, b: usize) -> bool {
    let (low, high) = (a.min(b), a.max(b));
    let box_ok = samples(&boxes(int_range(-20, 20)), seed, 10)
        .into_iter()
        .all(|d| {
            every_node(&d, 2, &|v| (-20..=20).contains(v.as_ref()))
                && *first_failing(d, |_| true).0 == 0
        });
    let zero_arr = arrays::<i32, 0>(int_range(0, 9));
    let zero_arr_ok = zero_arr.cardinality() == Cardinality::ONE
        && samples(&zero_arr, seed, 5)
            .iter()
            .all(|d| d.head.is_empty() && heads(d).is_empty());
    let bdeq_ok =
        samples(&bounded_vec_deques(low, high, int_range(0, 9)), seed, 10)
            .into_iter()
            .all(|d| {
                every_node(&d, 2, &|dq| {
                    (low..=high).contains(&dq.len())
                        && dq.iter().all(|x| (0..=9).contains(x))
                })
            });
    let udeq_ok =
        samples(&vec_deques(int_range(0, 9)), seed, 10)
            .iter()
            .all(|d| {
                d.head.len() <= 100
                    && d.head.iter().all(|x| (0..=9).contains(x))
            });
    let umaps_ok = samples(&btree_maps(int_range(0, 20), bools()), seed, 10)
        .iter()
        .all(|d| d.head.keys().all(|k| (0..=20).contains(k)))
        && samples(&hash_maps(int_range(0, 20), bools()), seed, 10)
            .iter()
            .all(|d| d.head.keys().all(|k| (0..=20).contains(k)));
    let usets_ok = samples(&btree_sets(int_range(0, 20)), seed, 10)
        .iter()
        .all(|d| d.head.iter().all(|x| (0..=20).contains(x)))
        && samples(&hash_sets(int_range(0, 20)), seed, 10)
            .iter()
            .all(|d| d.head.iter().all(|x| (0..=20).contains(x)));
    box_ok && zero_arr_ok && bdeq_ok && udeq_ok && umaps_ok && usets_ok
}

#[prop(
    "duplicate alphabet chars work and invalid collection/string bounds panic",
    seed = seeds(),
    low = int_range(0usize, 10),
    delta = int_range(1usize, 5),
    attempts = 100
)]
fn alphabet_duplicates_and_panics(seed: u64, low: usize, delta: usize) -> bool {
    let hi = low + delta;
    let dup_ok = samples(&chars("aaabbb"), seed, 10).into_iter().all(|d| {
        matches!(d.head, 'a' | 'b') && first_failing(d, |_| true).0 == 'a'
    });
    let panics = panic_message(|| {
        let _ = chars("");
    })
    .is_some()
        && panic_message(|| {
            let _ = strings("");
        })
        .is_some()
        && panic_message(|| {
            let _ = bounded_strings(0, 3, "");
        })
        .is_some()
        && panic_message(|| {
            let _ = bounded_strings(hi, low, "ab");
        })
        .is_some()
        && panic_message(|| {
            let _ = char_range('z', 'a');
        })
        .is_some()
        && panic_message(|| {
            let _ = bounded_vecs(hi, low, bools());
        })
        .is_some()
        && panic_message(|| {
            let _ = bounded_vec_deques(hi, low, bools());
        })
        .is_some()
        && panic_message(|| {
            let _ = bounded_btree_maps(hi, low, bools(), bools());
        })
        .is_some()
        && panic_message(|| {
            let _ = bounded_hash_maps(hi, low, bools(), bools());
        })
        .is_some()
        && panic_message(|| {
            let _ = bounded_btree_sets(hi, low, bools());
        })
        .is_some()
        && panic_message(|| {
            let _ = bounded_hash_sets(hi, low, bools());
        })
        .is_some();
    dup_ok && panics
}

pub fn spec() -> Spec {
    conj![
        string_alternatives(),
        bounded_strings_shrink(),
        unsized_strings(),
        multi_byte_strings(),
        characters(),
        character_ranges(),
        options_shrink(),
        results_shrink(),
        arrays_shrink(),
        maps_shrink(),
        sets_shrink(),
        boxes_deques_and_unbounded(),
        alphabet_duplicates_and_panics(),
    ]
}
