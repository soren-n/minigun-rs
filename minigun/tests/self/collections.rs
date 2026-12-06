//! Properties of the string, wrapper and collection generators.
//!
//! As in `generate`, each law draws the generator's parameters from other
//! generators and samples the generator under test from its own source.

use std::collections::BTreeMap;

use minigun::generate::{
    DEFAULT_ALPHABET, PRINTABLE, arrays, bools, bounded_btree_maps,
    bounded_btree_sets, bounded_hash_maps, bounded_hash_sets, bounded_strings,
    bounded_vecs, char_range, chars, int_range, options, results, strings,
    tuples,
};
use minigun::shrink;
use minigun::{Spec, conj, prop};

use crate::support::{every_node, first_failing, heads, samples, seeds};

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

pub fn spec() -> Spec {
    conj![
        prop(
            "string alternatives remove characters, keeping the minimum length",
            tuples((
                bounded_strings(0, 12, DEFAULT_ALPHABET),
                int_range(0usize, 12)
            )),
            |(value, min_length): (String, usize)| {
                let length = value.chars().count();
                let is_subsequence = |shorter: &str| {
                    let mut rest = value.chars();
                    shorter.chars().all(|c| rest.any(|d| d == c))
                };
                let alternatives =
                    heads(&shrink::string(value.clone(), min_length));
                alternatives.iter().all(|alternative| {
                    let shorter = alternative.chars().count();
                    shorter < length
                        && shorter >= min_length.min(length)
                        && is_subsequence(alternative)
                }) && (length <= min_length || !alternatives.is_empty())
            }
        ),
        prop(
            "strings keep their alphabet and bounds while shrinking",
            tuples((
                seeds(),
                alphabets(),
                int_range(0usize, 10),
                int_range(0usize, 10)
            )),
            |(seed, alphabet, a, b)| {
                let (low, high) = (a.min(b), a.max(b));
                let valid = |s: &String| {
                    (low..=high).contains(&s.chars().count())
                        && s.chars().all(|c| alphabet.contains(c))
                };
                samples(&bounded_strings(low, high, &alphabet), seed, 10)
                    .into_iter()
                    .all(|drawn| {
                        every_node(&drawn, 2, &valid)
                            && first_failing(drawn, |_| true).0.chars().count()
                                == low
                    })
            }
        ),
        prop(
            "unsized strings stay within 100 characters of their alphabet",
            tuples((seeds(), alphabets())),
            |(seed, alphabet)| {
                samples(&strings(&alphabet), seed, 20).iter().all(|drawn| {
                    drawn.head.chars().count() <= 100
                        && drawn.head.chars().all(|c| alphabet.contains(c))
                })
            }
        ),
        prop(
            "default-alphabet strings hold multi-byte characters",
            seeds(),
            |seed| {
                // A character is multi-byte with chance 1/11: no
                // multi-byte character among the drawn ones has chance
                // far below 1e-12.
                let text: String =
                    samples(&strings(DEFAULT_ALPHABET), seed, 100)
                        .into_iter()
                        .map(|drawn| drawn.head)
                        .collect();
                text.chars().count() < 400 || text.len() > text.chars().count()
            }
        ),
        prop(
            "characters come from their alphabet and shrink to its first",
            tuples((seeds(), alphabets())),
            |(seed, alphabet)| {
                let first = alphabet.chars().next().expect("non-empty");
                samples(&chars(&alphabet), seed, 10)
                    .into_iter()
                    .all(|drawn| {
                        every_node(&drawn, 2, &|c| alphabet.contains(*c))
                            && first_failing(drawn, |_| true).0 == first
                    })
            }
        ),
        prop(
            "character ranges stay in range and shrink to their lower bound",
            tuples((
                seeds(),
                int_range(0u32, 0x10_ffff),
                int_range(0u32, 0x10_ffff)
            )),
            |(seed, a, b)| {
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
                    samples(&char_range(low, high), seed, 10).into_iter().all(
                        |drawn| {
                            every_node(&drawn, 2, &|c| (low..=high).contains(c))
                                && first_failing(drawn, |_| true).0 == low
                        },
                    )
                })
            }
        ),
        prop(
            "a Some shrinks through its value and then to None",
            tuples((seeds(), int_range(-100i32, 100), int_range(0i32, 100))),
            |(seed, low, width)| {
                let high = low + width;
                samples(&options(int_range(low, high)), seed, 20)
                    .into_iter()
                    .all(|drawn| {
                        let in_range = |x: &Option<i32>| {
                            x.is_none_or(|x| (low..=high).contains(&x))
                        };
                        every_node(&drawn, 2, &in_range)
                            && (drawn.head.is_none()
                                || heads(&drawn).last() == Some(&None))
                    })
            }
        ),
        prop("results shrink within their variant", seeds(), |seed| {
            let generator =
                results(int_range(0, 1000), bounded_strings(0, 5, PRINTABLE));
            samples(&generator, seed, 20).into_iter().all(|drawn| {
                let ok = drawn.head.is_ok();
                every_node(&drawn, 2, &|x| x.is_ok() == ok)
            })
        }),
        prop(
            "arrays shrink one element at a time, to all zeros",
            seeds(),
            |seed| {
                samples(&arrays::<_, 4>(int_range(-50, 50)), seed, 10)
                    .into_iter()
                    .all(|drawn| {
                        let head = drawn.head;
                        heads(&drawn).iter().all(|array| {
                            array
                                .iter()
                                .zip(&head)
                                .filter(|(x, y)| x != y)
                                .count()
                                == 1
                        }) && first_failing(drawn, |_| true).0 == [0; 4]
                    })
            }
        ),
        prop(
            "maps keep keys and values in their domains while shrinking, to empty",
            tuples((seeds(), int_range(0usize, 6), int_range(0usize, 6))),
            |(seed, a, b)| {
                let (low, high) = (a.min(b), a.max(b));
                let generator = bounded_btree_maps(
                    low,
                    high,
                    int_range(0, 20),
                    int_range(-5, 5),
                );
                let valid = |map: &BTreeMap<i32, i32>| {
                    map.len() <= high
                        && map.iter().all(|(k, v)| {
                            (0..=20).contains(k) && (-5..=5).contains(v)
                        })
                };
                let hashed = bounded_hash_maps(
                    low,
                    high,
                    int_range(0, 20),
                    int_range(-5, 5),
                );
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
                            && map.iter().all(|(k, v)| {
                                (0..=20).contains(k) && (-5..=5).contains(v)
                            })
                    })
                })
            }
        ),
        prop(
            "sets keep their elements in their domain while shrinking",
            tuples((seeds(), int_range(0usize, 6), int_range(0usize, 6))),
            |(seed, a, b)| {
                let (low, high) = (a.min(b), a.max(b));
                let ordered = samples(
                    &bounded_btree_sets(low, high, int_range(-9, 9)),
                    seed,
                    10,
                );
                let hashed =
                    samples(&bounded_hash_sets(low, high, bools()), seed, 10);
                ordered.into_iter().all(|drawn| {
                    every_node(&drawn, 2, &|set| {
                        set.len() <= high
                            && set.iter().all(|x| (-9..=9).contains(x))
                    })
                }) && hashed.iter().all(|drawn| drawn.head.len() <= 2)
            }
        ),
    ]
}
