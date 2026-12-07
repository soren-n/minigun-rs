//! Properties of the combinators.
//!
//! As in `generate`, each law draws the combinator's parameters from
//! other generators and samples the generator under test from its own
//! source.

use std::collections::BTreeSet;

use minigun::generate::{
    Generator, bounded_vecs, btree_set_insert, choice, constant, examples,
    int_range, interleave, lazy, map_btree_map, map_btree_set, map_vec, one_of,
    rngs, subset_of, tuples, vec_push, weighted_choice,
};
use minigun::shrink::{self, Product};
use minigun::{Spec, conj, prop};

use crate::support::{every_node, first_failing, heads, samples, seeds};

/// Ranges: a lower bound and a width.
fn ranges() -> Generator<(i32, i32)> {
    tuples((int_range(-100, 100), int_range(0, 20)))
}

/// Whether `shorter` is `longer` with some elements left out.
fn is_subsequence<T: PartialEq>(shorter: &[T], longer: &[T]) -> bool {
    let mut rest = longer.iter();
    shorter.iter().all(|x| rest.any(|y| y == x))
}

/// The steps of `owner` in an interleaving.
fn projection(merged: &[(usize, i32)], owner: usize) -> Vec<i32> {
    merged
        .iter()
        .filter(|&&(o, _)| o == owner)
        .map(|&(_, x)| x)
        .collect()
}

/// Whether `child`, when it shrinks one program of `parent`, keeps every
/// step before that program's first changed step in its place. A child
/// that moves the schedule keeps every program and passes.
fn keeps_places(
    parent: &[(usize, i32)],
    child: &[(usize, i32)],
    owners: usize,
) -> bool {
    let changed: Vec<usize> = (0..owners)
        .filter(|&o| projection(parent, o) != projection(child, o))
        .collect();
    let [owner] = changed[..] else {
        return changed.is_empty();
    };
    let (old, new) = (projection(parent, owner), projection(child, owner));
    let prefix = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let cut = parent
        .iter()
        .enumerate()
        .filter(|&(_, &(o, _))| o == owner)
        .nth(prefix)
        .map_or(parent.len(), |(index, _)| index);
    child.len() >= cut && child[..cut] == parent[..cut]
}

pub fn spec() -> Spec {
    conj![
        prop(
            "one_of draws a listed value and shrinks to the first",
            tuples((seeds(), bounded_vecs(1, 8, int_range(-50, 50)))),
            |(seed, values)| {
                samples(&one_of(&values), seed, 10)
                    .into_iter()
                    .all(|drawn| {
                        every_node(&drawn, 2, &|x| values.contains(x))
                            && first_failing(drawn, |_| true).0 == values[0]
                    })
            }
        ),
        prop(
            "subsets keep slice order while shrinking, to empty",
            tuples((seeds(), bounded_vecs(0, 8, int_range(-50, 50)))),
            |(seed, values)| {
                samples(&subset_of(&values), seed, 10).into_iter().all(
                    |drawn| {
                        every_node(&drawn, 2, &|subset| {
                            is_subsequence(subset, &values)
                        }) && first_failing(drawn, |_| true).0.is_empty()
                    },
                )
            }
        ),
        prop(
            "a choice shrinks within the chosen generator's domain",
            tuples((seeds(), bounded_vecs(1, 5, ranges()))),
            |(seed, bounds)| {
                // Disjoint ranges, so a value names its generator.
                let shifted: Vec<(i32, i32)> = bounds
                    .iter()
                    .enumerate()
                    .map(|(i, &(low, width))| {
                        let offset = i32::try_from(i).expect("small") * 1000;
                        (low + offset, low + offset + width)
                    })
                    .collect();
                let generators = shifted
                    .iter()
                    .map(|&(low, high)| int_range(low, high))
                    .collect();
                let range_of = |x: i32| {
                    shifted
                        .iter()
                        .position(|&(low, high)| (low..=high).contains(&x))
                };
                samples(&choice(generators), seed, 10).into_iter().all(
                    |drawn| {
                        let chosen = range_of(drawn.head);
                        chosen.is_some()
                            && every_node(&drawn, 2, &|&x| {
                                range_of(x) == chosen
                            })
                    },
                )
            }
        ),
        prop(
            "a weighted choice never draws from a generator of weight zero",
            tuples((seeds(), bounded_vecs(1, 6, int_range(0u64, 3)))),
            |(seed, weights)| {
                minigun::assume(weights.iter().any(|&w| w > 0));
                let weighted = weights
                    .iter()
                    .enumerate()
                    .map(|(i, &weight)| (weight, constant(i)))
                    .collect();
                samples(&weighted_choice(weighted), seed, 50)
                    .iter()
                    .all(|drawn| weights[drawn.head] > 0)
            }
        ),
        prop(
            "lazy draws as the generator it builds",
            tuples((seeds(), ranges())),
            |(seed, (low, width))| {
                let direct = samples(&int_range(low, low + width), seed, 10);
                let deferred = samples(
                    &lazy(move || int_range(low, low + width)),
                    seed,
                    10,
                );
                direct
                    .iter()
                    .map(|d| d.head)
                    .eq(deferred.iter().map(|d| d.head))
            }
        ),
        prop("random sources replay from the seed", seeds(), |seed| {
            let mut first = examples(&rngs(), 3, seed);
            let mut again = examples(&rngs(), 3, seed);
            first
                .iter_mut()
                .zip(&mut again)
                .all(|(a, b)| (0..4).all(|_| a.next_u64() == b.next_u64()))
        }),
        prop(
            "map_vec keeps one element per generator, each in its domain",
            tuples((seeds(), bounded_vecs(0, 6, ranges()))),
            |(seed, bounds)| {
                let generators =
                    bounds.iter().map(|&(l, w)| int_range(l, l + w)).collect();
                let valid = |xs: &Vec<i32>| {
                    xs.len() == bounds.len()
                        && xs
                            .iter()
                            .zip(&bounds)
                            .all(|(x, &(l, w))| (l..=l + w).contains(x))
                };
                // Each element shrinks to its range's value nearest zero.
                let targets: Vec<i32> =
                    bounds.iter().map(|&(l, w)| 0.clamp(l, l + w)).collect();
                samples(&map_vec(generators), seed, 10).into_iter().all(
                    |drawn| {
                        let head = drawn.head.clone();
                        every_node(&drawn, 2, &valid)
                            && heads(&drawn).iter().all(|xs| {
                                xs.iter()
                                    .zip(&head)
                                    .filter(|(a, b)| a != b)
                                    .count()
                                    == 1
                            })
                            && first_failing(drawn, |_| true).0 == targets
                    },
                )
            }
        ),
        prop(
            "a braid of two elements shrinks as their round-robin product",
            tuples((int_range(-50, 50), int_range(-50, 50))),
            |(a, b)| {
                let braided = shrink::braid(vec![
                    shrink::integer(0, a),
                    shrink::integer(0, b),
                ]);
                let paired =
                    (shrink::integer(0, a), shrink::integer(0, b)).product();
                heads(&braided)
                    .into_iter()
                    .eq(heads(&paired).into_iter().map(|(x, y)| vec![x, y]))
            }
        ),
        prop(
            "pushed and inserted values stay while shrinking",
            tuples((seeds(), ranges())),
            |(seed, (low, width))| {
                let item = int_range(low, low + width);
                let pushed = vec_push(
                    bounded_vecs(0, 4, int_range(-5, 5)),
                    item.clone(),
                );
                let inserted = btree_set_insert(
                    map_btree_set(vec![int_range(-5, 5)]),
                    item,
                );
                let in_range = |x: &i32| (low..=low + width).contains(x);
                samples(&pushed, seed, 10).into_iter().all(|drawn| {
                    every_node(&drawn, 2, &|xs| xs.last().is_some_and(in_range))
                }) && samples(&inserted, seed, 10).into_iter().all(|drawn| {
                    every_node(&drawn, 2, &|set: &BTreeSet<i32>| {
                        set.iter().any(in_range)
                    })
                })
            }
        ),
        prop(
            "fixed-key maps keep their keys while shrinking",
            tuples((seeds(), subset_of(&[0, 1, 2, 3, 4, 5, 6, 7, 8, 9]))),
            |(seed, keys)| {
                let entries =
                    keys.iter().map(|&k| (k, int_range(-5, 5))).collect();
                let expected: BTreeSet<i32> = keys.iter().copied().collect();
                samples(&map_btree_map(entries), seed, 10).into_iter().all(
                    |drawn| {
                        every_node(&drawn, 2, &|map| {
                            map.keys().copied().collect::<BTreeSet<_>>()
                                == expected
                        })
                    },
                )
            }
        ),
        prop(
            "interleavings keep each program's steps in order and domain",
            tuples((seeds(), int_range(1usize, 4))),
            |(seed, owners)| {
                let programs = (0..owners)
                    .map(|owner| {
                        bounded_vecs(0, 4, int_range(0, 9)).map(move |steps| {
                            steps.into_iter().map(|x| (owner, x)).collect()
                        })
                    })
                    .collect();
                let valid = |merged: &Vec<(usize, i32)>| {
                    merged.iter().all(|&(owner, x)| {
                        owner < owners && (0..=9).contains(&x)
                    })
                };
                samples(&interleave(programs), seed, 10).into_iter().all(
                    |drawn| {
                        every_node(&drawn, 2, &valid)
                            && first_failing(drawn, |_| true).0.is_empty()
                    },
                )
            }
        ),
        prop(
            "a shrunk program's steps keep their places up to the first change",
            tuples((seeds(), int_range(1usize, 4))),
            |(seed, owners)| {
                let programs = (0..owners)
                    .map(|owner| {
                        bounded_vecs(0, 4, int_range(0, 9)).map(move |steps| {
                            steps.into_iter().map(|x| (owner, x)).collect()
                        })
                    })
                    .collect();
                samples(&interleave(programs), seed, 10).into_iter().all(
                    |drawn| {
                        let parent = drawn.head.clone();
                        heads(&drawn)
                            .iter()
                            .all(|child| keeps_places(&parent, child, owners))
                    },
                )
            }
        ),
        prop(
            "an interleaving shrinks to one switch between two programs",
            seeds(),
            |seed| {
                let tagged = |owner: u8| {
                    bounded_vecs(0, 6, int_range(0, 9)).map(move |steps| {
                        steps.into_iter().map(|x| (owner, x)).collect()
                    })
                };
                // Two steps of each program: the minimum keeps two of
                // each, and only schedule moves bring it to one switch.
                let both = |merged: &Vec<(u8, i32)>| {
                    let of = |o: u8| {
                        merged.iter().filter(|&&(owner, _)| owner == o).count()
                    };
                    of(0) >= 2 && of(1) >= 2
                };
                samples(&interleave(vec![tagged(0), tagged(1)]), seed, 10)
                    .into_iter()
                    .filter(|drawn| both(&drawn.head))
                    .all(|drawn| {
                        let minimum = first_failing(drawn, both).0;
                        let switches = minimum
                            .windows(2)
                            .filter(|pair| pair[0].0 != pair[1].0)
                            .count();
                        minimum.len() == 4
                            && minimum.iter().all(|&(_, x)| x == 0)
                            && switches == 1
                    })
            }
        ),
        prop(
            "examples are the draws, discards skipped",
            tuples((seeds(), ranges(), int_range(0usize, 20))),
            |(seed, (low, width), count)| {
                let generator =
                    int_range(low, low + width).filter(|x| x % 3 != 0);
                // Three or more values hold one the filter keeps.
                minigun::assume(width >= 2);
                let drawn: Vec<i32> = samples(&generator, seed, 10 * count)
                    .into_iter()
                    .map(|drawn| drawn.head)
                    .take(count)
                    .collect();
                drawn.len() < count
                    || examples(&generator, count, seed) == drawn
            }
        ),
    ]
}
