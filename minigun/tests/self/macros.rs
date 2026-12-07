//! Properties of the `#[prop]` attribute: a property it writes evaluates
//! as the property written by hand with `prop()`.

use minigun::generate::{
    DEFAULT_ALPHABET, Generator, bounded_strings, constant, int_range, tuples,
};
use minigun::specify::{self, Allowance, evaluate_property};
use minigun::{Failure, Generate, Prop, Spec, conj, prop};

use crate::support::seeds;

#[prop("short lists and small numbers")]
fn short(xs: Vec<u8>, y: u8) -> bool {
    xs.len() + usize::from(y) < 40
}

fn short_by_hand() -> Prop {
    prop(
        "short lists and small numbers",
        tuples((Vec::<u8>::generator(), u8::generator())),
        |(xs, y): (Vec<u8>, u8)| xs.len() + usize::from(y) < 40,
    )
}

fn words() -> Generator<String> {
    bounded_strings(0, 8, DEFAULT_ALPHABET)
}

#[prop("borrowed arguments", s = words(), attempts = 7)]
fn borrowed(s: &str, xs: &[i32], n: &[u8; 16]) -> bool {
    s.chars().count() + xs.len() + usize::from(n[0]) < 30
}

fn borrowed_by_hand() -> Prop {
    prop(
        "borrowed arguments",
        tuples((words(), Vec::<i32>::generator(), <[u8; 16]>::generator())),
        |(s, xs, n): (String, Vec<i32>, [u8; 16])| {
            s.chars().count() + xs.len() + usize::from(n[0]) < 30
        },
    )
    .attempts(7)
}

#[prop("one argument", x = int_range(-500, 500))]
fn single(x: i32) {
    assert!(x < 100, "too large");
}

fn single_by_hand() -> Prop {
    prop("one argument", int_range(-500, 500), |x: i32| {
        assert!(x < 100, "too large");
    })
}

#[prop("the second of two", b = int_range(1000u16, 1009))]
fn second(a: u16, b: u16) -> bool {
    a < 1000 && b < 1005
}

fn second_by_hand() -> Prop {
    prop(
        "the second of two",
        tuples((u16::generator(), int_range(1000u16, 1009))),
        |(a, b): (u16, u16)| a < 1000 && b < 1005,
    )
}

#[prop("no arguments")]
fn nothing() -> Result<(), String> {
    Err("never holds".to_string())
}

fn nothing_by_hand() -> Prop {
    prop("no arguments", constant(()), |()| {
        Err::<(), String>("never holds".to_string())
    })
}

/// The one property of a specification.
fn only(spec: &Spec) -> &Prop {
    let props = specify::collect(spec);
    assert_eq!(props.len(), 1, "one property");
    props[0]
}

/// Whether two properties evaluate alike from `seed`: the same
/// description, declared attempts and cardinality, and the same outcome
/// apart from its duration.
fn alike(seed: u64, written: &Spec, by_hand: &Prop) -> bool {
    let written = only(written);
    let allowance = Allowance {
        max_attempts: 100,
        deadline: None,
        shrink_deadline: None,
    };
    let a = evaluate_property(seed, written, false, &allowance, None);
    let b = evaluate_property(seed, by_hand, false, &allowance, None);
    // Panic locations differ between the two laws' source lines.
    let failure = |o: &specify::Outcome| {
        o.counter_example.as_ref().map(|c| {
            let kind = match &c.failure {
                Failure::Panic { message, .. } => Failure::Panic {
                    location: None,
                    message: message.clone(),
                },
                other => other.clone(),
            };
            (kind, c.args.clone(), c.attempt, c.shrinks, c.path.clone())
        })
    };
    written.desc() == by_hand.desc()
        && written.declared_attempts() == by_hand.declared_attempts()
        && written.cardinality() == by_hand.cardinality()
        && a.holds == b.holds
        && a.attempts == b.attempts
        && a.discards == b.discards
        && failure(&a) == failure(&b)
}

#[prop(
    "parameters drawn from their types evaluate as a tuple",
    seed = seeds()
)]
fn types_as_tuple(seed: u64) -> bool {
    alike(seed, &short(), &short_by_hand())
}

#[prop(
    "borrowed parameters draw owned values, with overrides",
    seed = seeds()
)]
fn borrowed_owned(seed: u64) -> bool {
    alike(seed, &borrowed(), &borrowed_by_hand())
}

#[prop("a single parameter draws from its generator alone", seed = seeds())]
fn single_alone(seed: u64) -> bool {
    alike(seed, &single(), &single_by_hand())
}

#[prop("a named generator draws for its own parameter only", seed = seeds())]
fn named_generator_own(seed: u64) -> bool {
    alike(seed, &second(), &second_by_hand())
}

#[prop(
    "a law without parameters is evaluated on the unit value",
    seed = seeds()
)]
fn no_parameters_unit(seed: u64) -> bool {
    alike(seed, &nothing(), &nothing_by_hand())
}

pub fn spec() -> Spec {
    conj![
        types_as_tuple(),
        borrowed_owned(),
        single_alone(),
        named_generator_own(),
        no_parameters_unit(),
    ]
}
