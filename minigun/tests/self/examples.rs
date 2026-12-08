//! The tutorial's examples, run as specifications, as minigun-py's
//! `examples` module runs its own: each example file is included here
//! and in the tutorial, where it runs as a doctest, so the tutorial
//! cannot drift from the library.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use minigun::generate::{btree_maps, ints, tuples};
use minigun::search::find_counter_example;
use minigun::specify::{self, Allowance, Observer};
use minigun::{Prop, Rng, Spec, cover, prop};

use crate::support::{isolated_fixtures, seeds};

// The examples' own `main` functions run in the tutorial's doctests
// only.
#[allow(dead_code)]
#[path = "../../src/tutorial/examples/basic.rs"]
mod basic;
#[allow(dead_code)]
#[path = "../../src/tutorial/examples/composition.rs"]
mod composition;
#[allow(dead_code)]
#[path = "../../src/tutorial/examples/custom_generator.rs"]
mod custom_generator;
#[allow(dead_code)]
#[path = "../../src/tutorial/examples/distribution.rs"]
mod distribution;
#[allow(dead_code)]
#[path = "../../src/tutorial/examples/domains.rs"]
mod domains;
#[allow(dead_code)]
#[path = "../../src/tutorial/examples/fixtures.rs"]
mod fixtures;
#[allow(dead_code)]
#[path = "../../src/tutorial/examples/lists.rs"]
mod lists;
#[allow(dead_code)]
#[path = "../../src/tutorial/examples/modeling.rs"]
mod modeling;
#[allow(dead_code)]
#[path = "../../src/tutorial/examples/nondeterminism.rs"]
mod nondeterminism;
#[allow(dead_code)]
#[path = "../../src/tutorial/examples/preconditions.rs"]
mod preconditions;
#[allow(dead_code)]
#[path = "../../src/tutorial/examples/programmatic.rs"]
mod programmatic;
#[allow(dead_code)]
#[path = "../../src/tutorial/examples/refine_bind.rs"]
mod refine_bind;
#[allow(dead_code)]
#[path = "../../src/tutorial/examples/refine_choice.rs"]
mod refine_choice;
#[allow(dead_code)]
#[path = "../../src/tutorial/examples/refine_map.rs"]
mod refine_map;
#[allow(dead_code)]
#[path = "../../src/tutorial/examples/stateful.rs"]
mod stateful;
#[allow(dead_code)]
#[path = "../../src/tutorial/examples/templates.rs"]
mod templates;

/// A specification builder for a tutorial example.
type ExampleSpec = (&'static str, fn() -> Spec);

/// The specification builder of each example, by name.
fn specs() -> Vec<ExampleSpec> {
    vec![
        ("basic", basic::spec),
        ("lists", lists::spec),
        ("composition", composition::spec),
        ("templates", templates::spec),
        ("refine_map", refine_map::spec),
        ("refine_bind", refine_bind::spec),
        ("refine_choice", refine_choice::spec),
        ("custom_generator", custom_generator::spec),
        ("domains", domains::spec),
        ("preconditions", preconditions::spec),
        ("distribution", distribution::spec),
        ("modeling", modeling::spec),
        ("stateful", stateful::spec),
        ("nondeterminism", nondeterminism::spec),
        ("fixtures", fixtures::spec),
        ("programmatic", programmatic::spec),
    ]
}

/// An allowance of `attempts` attempts, a declared count taking its
/// place as `check` gives it.
struct Attempts(usize);

impl Observer for Attempts {
    fn allowance(&mut self, prop: &Prop) -> Allowance {
        Allowance::new(prop.declared_attempts().unwrap_or(self.0))
    }
}

/// Build and evaluate an example under an isolated fixture root, removed
/// with every fixture the example created. Building happens under that root
/// because an example may create a permanent artifact directory in `spec()`.
fn holds_example(
    build: fn() -> Spec,
    seed: u64,
    attempts: usize,
    roots: Option<&mut Vec<PathBuf>>,
) -> bool {
    isolated_fixtures(|root| {
        if let Some(roots) = roots {
            roots.push(root.to_path_buf());
        }
        specify::evaluate(seed, &build(), &mut Attempts(attempts)) == Ok(true)
    })
}

/// The property that the example `name` holds, evaluated with 30
/// attempts a property from a drawn seed.
fn example(name: &'static str, build: fn() -> Spec) -> Prop {
    prop(format!("example {name} holds"), seeds(), move |seed| {
        holds_example(build, seed, 30, None)
    })
}

#[prop("examples leave no fixtures behind once reclaimed", seed = seeds())]
fn no_litter(seed: u64) -> bool {
    let mut roots = Vec::new();
    let holds = holds_example(fixtures::spec, seed, 5, Some(&mut roots));
    holds && roots.len() == 1 && !roots[0].exists()
}

#[prop("every example file is covered by a property and shown")]
fn all_covered() -> bool {
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/src/tutorial/examples");
    let files: BTreeSet<String> = std::fs::read_dir(folder)
        .expect("the examples folder is readable")
        .map(|entry| {
            let path = entry.expect("an entry is readable").path();
            let stem = path.file_stem().expect("a file has a name");
            stem.to_string_lossy().into_owned()
        })
        .collect();
    // Each is evaluated here and included in the tutorial.
    let tutorial = include_str!("../../src/tutorial.rs");
    let evaluated: BTreeSet<String> = specs()
        .iter()
        .map(|(name, _)| (*name).to_string())
        .collect();
    files == evaluated
        && files.iter().all(|name| {
            tutorial.contains(&format!("\"tutorial/examples/{name}.rs\""))
        })
}

/// The outcome of `spec`'s one property, evaluated from `seed` with
/// 1000 attempts, as `check` gives a property over an unbounded domain.
fn outcome_of(spec: &Spec, seed: u64) -> minigun::Outcome {
    struct Keep(Option<minigun::Outcome>);
    impl Observer for Keep {
        fn allowance(&mut self, _prop: &Prop) -> Allowance {
            Allowance::new(1000)
        }
        fn on_outcome(&mut self, outcome: &minigun::Outcome) {
            self.0 = Some(outcome.clone());
        }
    }
    let mut keep = Keep(None);
    specify::evaluate(seed, spec, &mut keep).expect("one property");
    keep.0.expect("the property was evaluated")
}

#[prop(
    "a key drawn apart from its table is absent nine times in ten",
    seed = seeds()
)]
fn labels_absent(seed: u64) -> bool {
    // The tutorial's label distribution: about 91% absent. Ten standard
    // deviations either side, over 1000 attempts.
    let outcome = outcome_of(&distribution::spec_of_delete(), seed);
    let absent = outcome.labels.get("absent").copied().unwrap_or(0);
    let share = absent as f64 / outcome.evaluations() as f64;
    outcome.holds && (0.8..0.98).contains(&share)
}

#[prop(
    "covering present keys of a table drawn apart fails over 1000 attempts",
    seed = seeds()
)]
fn cover_fails_apart(seed: u64) -> bool {
    // As the tutorial says: with the first table generator, cover(0.2)
    // fails, where the second property's generators meet it.
    let spec: Spec = prop(
        "present keys are covered",
        tuples((ints::<i64>(), btree_maps(ints::<i64>(), ints::<i64>()))),
        |(key, table): (i64, BTreeMap<i64, i64>)| {
            cover(0.2, table.contains_key(&key), "present");
        },
    )
    .into();
    let outcome = outcome_of(&spec, seed);
    !outcome.holds && outcome.counter_example.is_none()
}

#[prop(
    "racy replicas shrink to two writes from two nodes at one time",
    seed = seeds()
)]
fn racy_replicas(seed: u64) -> bool {
    use nondeterminism::{Event, racy_receive, schedules, simulate};
    // The tutorial shows this counterexample. The racy replicas diverge
    // in about one attempt in six, so 2000 attempts always find it. The
    // last schedule that fails is the shrunk counterexample.
    let last = RefCell::new(Vec::new());
    let law = |events: Vec<Event>| {
        let values = simulate(racy_receive, &events);
        let agree = values.iter().all(|value| *value == values[0]);
        if !agree {
            *last.borrow_mut() = events;
        }
        agree
    };
    let search = find_counter_example(
        &mut Rng::seed(seed),
        law,
        &schedules(),
        2000,
        None,
        None,
        None,
    );
    let Some(found) = search.counter_example else {
        return false;
    };
    let events = last.into_inner();
    let [
        Event::Write {
            node: n0,
            value: v0,
            time: t0,
        },
        Event::Write {
            node: n1,
            value: v1,
            time: t1,
        },
    ] = events[..]
    else {
        return false;
    };
    found.args == format!("{events:?}")
        && n0 != n1
        && t0 == t1
        && BTreeSet::from([v0, v1]) == BTreeSet::from([0, 1])
}

#[prop(
    "a leaky store shrinks to a put, its delete and a size",
    seed = seeds()
)]
fn leaky_store(seed: u64) -> bool {
    use minigun::stateful::{Program, programs};
    use stateful::{Model, Store, store};
    // The tutorial shows this counterexample. Its program is found by
    // its text among those the law failed on: names are distinct and
    // arguments are keys and values, so texts identify programs.
    let failing = RefCell::new(BTreeMap::new());
    let law = |program: Program<Model, Store>| {
        let result = program.run(&mut Store::leaky());
        if result.is_err() {
            failing
                .borrow_mut()
                .insert(format!("{program:?}"), program.clone());
        }
        result
    };
    let search = find_counter_example(
        &mut Rng::seed(seed),
        law,
        &programs(&store(), 30),
        1000,
        None,
        None,
        None,
    );
    let Some(found) = search.counter_example else {
        return false;
    };
    let Some(program) = failing.borrow().get(&found.args).cloned() else {
        return false;
    };
    let steps = program.steps();
    let names: Vec<&str> =
        steps.iter().map(minigun::stateful::Step::name).collect();
    let put = steps[0].arguments::<(String, i32)>();
    let deleted = steps.get(1).and_then(|step| step.arguments::<String>());
    names == ["put", "delete", "size"]
        && put.is_some_and(|(key, value)| *value == 0 && Some(key) == deleted)
}

pub fn spec() -> Spec {
    let mut terms: Vec<Spec> = vec![
        all_covered(),
        no_litter(),
        leaky_store(),
        racy_replicas(),
        labels_absent(),
        cover_fails_apart(),
    ];
    terms.extend(
        specs()
            .into_iter()
            .map(|(name, build)| example(name, build).into()),
    );
    specify::conj(terms)
}
