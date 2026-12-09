//! Properties of the `#[prop]` attribute: a property it writes evaluates
//! as the property written by hand with `prop()`.

use minigun::generate::{
    DEFAULT_ALPHABET, Generator, bounded_strings, bounded_vecs, constant,
    int_range, tuples,
};
use minigun::search::{Argument, CounterExample};
use minigun::specify::{self, Allowance, evaluate_property};
use minigun::{
    Failure, Generate, Prop, Spec, async_prop, async_prop_with, block_on, conj,
    prop,
};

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
    let allowance = Allowance::new(100);
    let a = evaluate_property(seed, written, false, &allowance, None);
    let b = evaluate_property(seed, by_hand, false, &allowance, None);
    // Panic locations differ between the two laws' source lines.
    let failure = |o: &specify::Outcome| {
        o.counter_example.as_ref().map(|c| {
            let kind = match &c.failure {
                Failure::Panic { message, .. } => format!("panic:{message}"),
                other => format!("{other:?}"),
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

#[prop("patterns and raw identifiers", x = int_range(0u8, 9))]
// A reference pattern names its identifier.
#[allow(clippy::trivially_copy_pass_by_ref)]
fn patterned((a, b): (u8, u8), r#type: u8, &y: &u8, x: u8) -> bool {
    [a, b, r#type, y, x]
        .iter()
        .map(|&v| u16::from(v))
        .sum::<u16>()
        < 10
}

#[prop("wildcards")]
fn wildcards(_: u8, _x: u8, _: u8) -> bool {
    false
}

#[prop(
    "distinct ranges",
    a = int_range(0u16, 9),
    b = int_range(100u16, 109),
    c = int_range(1000u16, 1009)
)]
fn ranges(a: u16, b: u16, c: u16) -> bool {
    a + b + c < 1115
}

/// The counterexample `spec`'s one property finds from `seed`, if any,
/// and every counterexample announced before shrinking.
fn found(
    seed: u64,
    spec: &Spec,
) -> (Option<CounterExample>, Vec<CounterExample>) {
    let allowance = Allowance::new(1000);
    let mut announced = Vec::new();
    let mut on_found =
        |example: &CounterExample| announced.push(example.clone());
    let outcome = evaluate_property(
        seed,
        only(spec),
        false,
        &allowance,
        Some(&mut on_found),
    );
    (outcome.counter_example, announced)
}

/// `text` on one line again: each line break and the indentation after
/// it read as the space after a comma.
fn rejoined(text: &str) -> String {
    text.split('\n')
        .enumerate()
        .map(|(index, line)| if index == 0 { line } else { line.trim_start() })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Whether `arguments` are named `names`, their one-line values making
/// up `args`, the drawn value's one-line rendering, in order; and each
/// pretty form, there only for a value longer than 72 characters, is
/// that value over several lines.
fn named_as(arguments: &[Argument], args: &str, names: &[&str]) -> bool {
    let given: Vec<&str> = arguments
        .iter()
        .map(|argument| argument.name.as_str())
        .collect();
    let values: Vec<&str> = arguments
        .iter()
        .map(|argument| argument.value.as_str())
        .collect();
    let whole = if values.len() == 1 {
        values[0].to_string()
    } else {
        format!("({})", values.join(", "))
    };
    given == names
        && args == whole
        && arguments.iter().all(|argument| {
            argument.pretty.as_deref().is_none_or(|pretty| {
                argument.value.chars().count() > 72
                    && pretty.contains('\n')
                    && rejoined(pretty) == argument.value
            })
        })
}

/// Whether a search of `spec` from `seed` names every counterexample's
/// arguments `names`: the one announced before shrinking, the shrunk one
/// and each step of its path.
fn named(seed: u64, spec: &Spec, names: &[&str]) -> bool {
    let (example, announced) = found(seed, spec);
    let Some(example) = example else {
        return announced.is_empty();
    };
    announced.len() == 1
        && named_as(&announced[0].arguments, &announced[0].args, names)
        && named_as(&example.arguments, &example.args, names)
        && example.path_arguments.len() == example.path.len()
        && example
            .path_arguments
            .iter()
            .zip(&example.path)
            .all(|(arguments, args)| named_as(arguments, args, names))
        && example.path_arguments.last() == Some(&example.arguments)
}

// The laws fail often enough that 1000 attempts find a counterexample
// but for a vanishing chance; when none is found the law holds.
#[prop(
    "a counterexample names its arguments as the law's parameters",
    seed = seeds()
)]
fn arguments_named(seed: u64) -> bool {
    named(seed, &short(), &["xs", "y"])
        && named(seed, &borrowed(), &["s", "xs", "n"])
        && named(seed, &single(), &["x"])
        && named(seed, &second(), &["a", "b"])
        && named(seed, &patterned(), &["(a, b)", "type", "y", "x"])
        && named(seed, &wildcards(), &["_0", "_x", "_2"])
        && named(seed, &ranges(), &["a", "b", "c"])
        // Each value is its own parameter's: the ranges do not overlap.
        && found(seed, &ranges()).0.is_none_or(|example| {
            let value = |at: usize| -> u16 {
                example.arguments[at].value.parse().expect("a number")
            };
            value(0) < 10 && (100..110).contains(&value(1)) && value(2) >= 1000
        })
        // Without parameters, or written by hand, nothing is named.
        && found(seed, &nothing()).0.is_some_and(|example| {
            example.arguments.is_empty() && example.path_arguments.is_empty()
        })
        && found(seed, &short_by_hand().into()).0.is_none_or(|example| {
            example.arguments.is_empty() && example.path_arguments.is_empty()
        })
}

#[prop(
    "an argument renders on one line up to 72 characters, then one item a line",
    xs = bounded_vecs(0, 40, int_range(0u8, 255))
)]
fn render_width(xs: Vec<u8>) -> bool {
    // The boundary, on every attempt: 72 characters of `Debug` text stay
    // on one line, 73 break, and characters count, not bytes.
    let one_line =
        |texts: [String; 2]| Argument::new("s", &texts).pretty.is_none();
    let e = |count: usize| "\u{e9}".repeat(count);
    // As pprint lays out a list of numbers too long for a line: one a
    // line, after the bracket. A long string alone cannot break.
    let line = format!("{xs:?}");
    let expected = (line.chars().count() > 72).then(|| {
        let items: Vec<String> = xs.iter().map(u8::to_string).collect();
        format!("[{}]", items.join(",\n "))
    });
    let argument = Argument::new("xs", &xs);
    one_line([e(32), e(32)])
        && !one_line([e(32), e(33)])
        && Argument::new("s", &"a".repeat(100)).pretty.is_none()
        && argument.name == "xs"
        && argument.value == line
        && argument.pretty == expected
}

#[prop("async borrowed arguments", s = words(), attempts = 7)]
async fn async_borrowed(s: &str, xs: &[u8]) -> bool {
    let len = std::future::ready(s.chars().count() + xs.len()).await;
    len < 12
}

fn async_borrowed_by_hand() -> Prop {
    async_prop(
        "async borrowed arguments",
        tuples((words(), Vec::<u8>::generator())),
        |(s, xs): (String, Vec<u8>)| async move {
            let len = std::future::ready(s.chars().count() + xs.len()).await;
            len < 12
        },
    )
    .attempts(7)
}

#[prop("async custom runner", x = int_range(0, 50), runner = block_on)]
async fn async_custom(x: i32) -> bool {
    std::future::ready(x < 10).await
}

fn async_custom_by_hand() -> Prop {
    async_prop_with(
        "async custom runner",
        int_range(0, 50),
        block_on,
        |x: i32| async move { std::future::ready(x < 10).await },
    )
}

#[prop("async properties evaluate and name arguments like async_prop", seed = seeds())]
fn async_macro_matches_hand(seed: u64) -> bool {
    alike(seed, &async_borrowed(), &async_borrowed_by_hand())
        && alike(seed, &async_custom(), &async_custom_by_hand())
        && named(seed, &async_borrowed(), &["s", "xs"])
        && named(seed, &async_custom(), &["x"])
}

#[prop("async zero args unit")]
async fn async_unit() {
    let v = std::future::ready(1u8).await;
    assert_eq!(v, 1);
}

struct CustomRunner(u8);

impl CustomRunner {
    fn run<F: std::future::Future>(&self, fut: F) -> F::Output {
        let _ = self.0;
        block_on(fut)
    }
}

#[prop(
    "async result closure runner",
    x = int_range(0u8, 20),
    runner = |fut| CustomRunner(1).run(fut)
)]
#[allow(clippy::trivially_copy_pass_by_ref)]
async fn async_result_closure(x: &u8, _: bool) -> Result<(), &'static str> {
    if std::future::ready(*x < 10).await {
        Ok(())
    } else {
        Err("too large")
    }
}

#[prop(
    "async move closure runner with borrowed str",
    s = words(),
    runner = move |fut| CustomRunner(2).run(fut)
)]
async fn async_move_closure_borrowed(s: &str) -> bool {
    std::future::ready(s.len() < 1000).await
}

#[allow(clippy::too_many_arguments, clippy::many_single_char_names)]
#[prop("twelve parameters")]
fn twelve_params(
    a: u8,
    b: u8,
    c: u8,
    d: u8,
    e: u8,
    f: u8,
    g: u8,
    h: u8,
    i: u8,
    j: u8,
    k: u8,
    l: u8,
) -> bool {
    let sum: u16 = [a, b, c, d, e, f, g, h, i, j, k, l]
        .into_iter()
        .map(u16::from)
        .sum();
    sum <= 12 * 255
}

#[prop("async verdicts, closure runner, and 12-parameter prop", seed = seeds())]
fn async_extra_and_twelve(seed: u64) -> bool {
    let unit_ok = evaluate_property(
        seed,
        only(&async_unit()),
        false,
        &Allowance::new(5),
        None,
    )
    .holds;
    let res_out = evaluate_property(
        seed,
        only(&async_result_closure()),
        false,
        &Allowance::new(200),
        None,
    );
    let res_ok = res_out.holds
        || res_out.counter_example.as_ref().is_some_and(|ce| {
            ce.args == "(10, false)"
                && ce.failure
                    == minigun::Failure::Err("\"too large\"".to_string())
        });
    let twelve_ok = evaluate_property(
        seed,
        only(&twelve_params()),
        false,
        &Allowance::new(10),
        None,
    )
    .holds;
    let move_ok = evaluate_property(
        seed,
        only(&async_move_closure_borrowed()),
        false,
        &Allowance::new(10),
        None,
    )
    .holds;
    unit_ok
        && res_ok
        && move_ok
        && twelve_ok
        && named(seed, &async_result_closure(), &["x", "_1"])
}

pub fn spec() -> Spec {
    conj![
        types_as_tuple(),
        borrowed_owned(),
        single_alone(),
        named_generator_own(),
        no_parameters_unit(),
        arguments_named(),
        render_width(),
        async_macro_matches_hand(),
        async_extra_and_twelve(),
    ]
}
