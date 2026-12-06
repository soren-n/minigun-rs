//! Properties of specifications and their evaluation.

use minigun::generate::{bools, bounded_vecs, int_range, tuples, vecs};
use minigun::specify::{
    self, Allowance, Observer, Outcome, Prop, check_unique, combine, evaluate,
    leaves, select,
};
use minigun::{Spec, conj, neg, prop};

use crate::support::seeds;

/// Records outcomes, with a fixed number of attempts per property.
#[derive(Default)]
struct Record {
    started: Vec<String>,
    outcomes: Vec<Outcome>,
}

impl Observer for Record {
    fn allowance(&mut self, _prop: &Prop) -> Allowance {
        Allowance {
            max_attempts: 50,
            deadline: None,
            shrink_deadline: None,
        }
    }

    fn on_start(&mut self, prop: &Prop) {
        self.started.push(prop.desc().to_string());
    }

    fn on_outcome(&mut self, outcome: &Outcome) {
        self.outcomes.push(outcome.clone());
    }
}

/// A conjunction of properties, the `i`th described by `p{i}`, whose
/// law always returns `results[i]`, negated where `negated[i]`.
fn constant_spec(leaves: &[(bool, bool)]) -> Spec {
    specify::conj(leaves.iter().enumerate().map(
        |(index, &(result, negated))| {
            let leaf = prop(format!("p{index}"), bools(), move |_| result);
            if negated { neg(leaf) } else { leaf.into() }
        },
    ))
}

pub fn spec() -> Spec {
    conj![
        prop(
            "a conjunction holds when every outcome holds, negation applied",
            tuples((seeds(), bounded_vecs(0, 6, tuples((bools(), bools()))))),
            |(seed, leaves)| {
                let spec = constant_spec(&leaves);
                let mut record = Record::default();
                let holds = evaluate(seed, &spec, &mut record).expect("unique");
                // A negated property holds when a counterexample is found.
                let expected: Vec<bool> = leaves
                    .iter()
                    .map(|&(result, negated)| result != negated)
                    .collect();
                let reported: Vec<bool> =
                    record.outcomes.iter().map(|o| o.holds).collect();
                reported == expected
                    && holds == expected.iter().all(|&held| held)
            }
        ),
        prop(
            "a negated conjunction holds when any negated term holds",
            tuples((seeds(), bounded_vecs(1, 6, bools()))),
            |(seed, results)| {
                let leaves: Vec<(bool, bool)> =
                    results.iter().map(|&r| (r, false)).collect();
                let spec = neg(constant_spec(&leaves));
                let mut record = Record::default();
                let holds = evaluate(seed, &spec, &mut record).expect("unique");
                holds == results.iter().any(|&result| !result)
            }
        ),
        prop(
            "every property is evaluated in order, none skipped",
            tuples((seeds(), bounded_vecs(0, 6, tuples((bools(), bools()))))),
            |(seed, leaves)| {
                let spec = constant_spec(&leaves);
                let mut record = Record::default();
                let _ = evaluate(seed, &spec, &mut record);
                let expected: Vec<String> =
                    (0..leaves.len()).map(|i| format!("p{i}")).collect();
                let reported: Vec<String> =
                    record.outcomes.iter().map(|o| o.desc.clone()).collect();
                record.started == expected && reported == expected
            }
        ),
        prop(
            "combine agrees with evaluation under nested negation",
            tuples((bounded_vecs(1, 5, bools()), bools(), bools())),
            |(results, outer, inner)| {
                let terms: Vec<(bool, bool)> =
                    results.iter().map(|&r| (r, inner)).collect();
                let body = constant_spec(&terms);
                let spec = if outer { neg(body) } else { body };
                // Outcomes apply their own negation: a leaf under an odd
                // number of negations holds when its law fails.
                let negations: Vec<bool> =
                    leaves(&spec).iter().map(|&(_, negated)| negated).collect();
                let holds = |desc: &str| {
                    let index: usize = desc[1..].parse().expect("p{index}");
                    results[index] != negations[index]
                };
                let truth = combine(&spec, &holds);
                let model = if outer {
                    (0..results.len()).any(|index| holds(&format!("p{index}")))
                } else {
                    (0..results.len()).all(|index| holds(&format!("p{index}")))
                };
                truth == model
            }
        ),
        prop(
            "select keeps the negation around the kept properties",
            tuples((bounded_vecs(1, 6, bools()), bounded_vecs(1, 6, bools()))),
            |(negated, kept)| {
                let leaves_in: Vec<(bool, bool)> =
                    negated.iter().map(|&n| (true, n)).collect();
                let spec = neg(constant_spec(&leaves_in));
                let keep = |prop: &Prop| {
                    let index: usize =
                        prop.desc()[1..].parse().expect("p{index}");
                    kept.get(index).copied().unwrap_or(false)
                };
                let before: Vec<(String, bool)> = leaves(&spec)
                    .iter()
                    .map(|(p, n)| (p.desc().to_string(), *n))
                    .collect();
                match select(&spec, &keep) {
                    None => before.iter().all(|(desc, _)| {
                        !kept
                            .get(desc[1..].parse::<usize>().unwrap())
                            .copied()
                            .unwrap_or(false)
                    }),
                    Some(selected) => {
                        leaves(&selected).iter().all(|(prop, negated)| {
                            keep(prop)
                                && before.iter().any(|(desc, n)| {
                                    desc == prop.desc() && n == negated
                                })
                        })
                    }
                }
            }
        ),
        prop(
            "duplicate descriptions are rejected before any property runs",
            tuples((seeds(), vecs(int_range(0u8, 5)))),
            |(seed, ids)| {
                let spec = specify::conj(ids.iter().map(|id| {
                    Spec::from(prop(format!("p{id}"), bools(), |_| true))
                }));
                let mut sorted = ids.clone();
                sorted.sort_unstable();
                sorted.dedup();
                let duplicated = sorted.len() < ids.len();
                let mut record = Record::default();
                let result = evaluate(seed, &spec, &mut record);
                check_unique(&spec).is_err() == duplicated
                    && result.is_err() == duplicated
                    && (!duplicated || record.started.is_empty())
            }
        ),
        prop(
            "a property mostly discarded was not tested",
            tuples((seeds(), int_range(0i32, 100))),
            |(seed, kept)| {
                let spec: Spec = prop("assumes", int_range(0, 99), move |x| {
                    minigun::assume(x < kept);
                    true
                })
                .into();
                let mut record = Record::default();
                let _ = evaluate(seed, &spec, &mut record);
                let outcome = &record.outcomes[0];
                #[allow(clippy::cast_precision_loss)]
                let tested = outcome.evaluations() > 0
                    && outcome.discards as f64 <= 0.9 * outcome.attempts as f64;
                outcome.holds == tested && outcome.error.is_some() != tested
            }
        ),
        prop(
            "outcomes depend only on the seed and the property",
            tuples((seeds(), int_range(0i32, 10_000))),
            |(seed, threshold)| {
                let make = || -> Spec {
                    prop(
                        "sum",
                        vecs(int_range(0, 1000)),
                        move |xs: Vec<i32>| xs.iter().sum::<i32>() < threshold,
                    )
                    .into()
                };
                let alone = make();
                let among = conj![prop("other", bools(), |_| true), make()];
                let mut first = Record::default();
                let mut second = Record::default();
                let _ = evaluate(seed, &alone, &mut first);
                let _ = evaluate(seed, &among, &mut second);
                first.outcomes[0].counter_example
                    == second.outcomes[1].counter_example
                    && first.outcomes[0].attempts == second.outcomes[1].attempts
            }
        ),
    ]
}
