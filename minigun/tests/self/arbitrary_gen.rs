//! Properties of `feature = "arbitrary"`: `ARBITRARY_MAX_BYTES`,
//! `from_arbitrary`, and `from_arbitrary_bytes`.

use arbitrary::{Arbitrary, Error, Unstructured};
use minigun::generate::{
    ARBITRARY_MAX_BYTES, from_arbitrary, from_arbitrary_bytes, int_range,
};
use minigun::specify::{Allowance, evaluate_property};
use minigun::{Rng, Spec, conj, prop};

use crate::support::{first_failing, panic_message, seeds};

#[derive(Clone, Debug, PartialEq, Eq)]
struct AlwaysErr;

impl<'a> Arbitrary<'a> for AlwaysErr {
    fn arbitrary(_u: &mut Unstructured<'a>) -> arbitrary::Result<Self> {
        Err(Error::IncorrectFormat)
    }
}

#[derive(Clone)]
struct NoDebug(u8);

impl<'a> Arbitrary<'a> for NoDebug {
    fn arbitrary(u: &mut Unstructured<'a>) -> arbitrary::Result<Self> {
        Ok(NoDebug(u8::arbitrary(u)?))
    }
}

#[minigun::prop(
    "from_arbitrary is reproducible from the seed",
    seed = seeds(),
    attempts = 100
)]
fn reproducible(seed: u64) -> bool {
    let g = from_arbitrary::<(u16, Vec<u8>)>();
    let a = g.sample(&mut Rng::seed(seed));
    let b = g.sample(&mut Rng::seed(seed));
    ARBITRARY_MAX_BYTES == 1024
        && a.as_ref().map(|d| &d.head) == b.as_ref().map(|d| &d.head)
}

#[minigun::prop(
    "from_arbitrary_bytes shrinks failing u8 and Vec<u8> counterexamples",
    seed = seeds(),
    target = int_range(1u8, 250),
    attempts = 60
)]
fn shrinks_counterexample(seed: u64, target: u8) -> bool {
    // Direct u8 shrinks monotonically to the exact threshold `target`.
    let p_u8 = prop(
        "below target",
        from_arbitrary_bytes::<u8>(1, 16),
        move |x: u8| x < target,
    );
    let out_u8 =
        evaluate_property(seed, &p_u8, false, &Allowance::new(300), None);
    let u8_ok = out_u8.holds
        || out_u8
            .counter_example
            .is_some_and(|ce| ce.args == target.to_string());

    // Vec<u8> shrinks to a locally minimal counterexample containing `target`.
    let p_vec = prop(
        "avoids target",
        from_arbitrary_bytes::<Vec<u8>>(0, 64),
        move |xs: Vec<u8>| !xs.contains(&target),
    );
    let out_vec =
        evaluate_property(seed, &p_vec, false, &Allowance::new(300), None);
    let vec_ok = out_vec.holds
        || out_vec.counter_example.is_some_and(|ce| {
            let trimmed = ce.args.trim_matches(['[', ']']);
            let elems: Vec<&str> = trimmed.split(", ").collect();
            ce.minimal && elems.contains(&target.to_string().as_str())
        });
    u8_ok && vec_ok
}

#[minigun::prop(
    "from_arbitrary_bytes shrinks Vec<u8> toward empty",
    seed = seeds(),
    max_bytes = int_range(0usize, 32),
    attempts = 80
)]
fn shrinks_toward_empty(seed: u64, max_bytes: usize) -> bool {
    let g = from_arbitrary_bytes::<Vec<u8>>(0, max_bytes);
    let Some(drawn) = g.sample(&mut Rng::seed(seed)) else {
        return false;
    };
    let (min, _) = first_failing(drawn, |_| true);
    min.is_empty()
}

#[minigun::prop(
    "from_arbitrary_bytes discards when Arbitrary::arbitrary returns Err",
    seed = seeds(),
    min_b = int_range(0usize, 8),
    extra = int_range(0usize, 8),
    attempts = 60
)]
fn discards_on_err(seed: u64, min_b: usize, extra: usize) -> bool {
    let g = from_arbitrary_bytes::<AlwaysErr>(min_b, min_b + extra);
    g.sample(&mut Rng::seed(seed)).is_none()
}

#[minigun::prop(
    "from_arbitrary_bytes works with zero-byte bounds and non-Debug types",
    seed = seeds(),
    attempts = 50
)]
fn zero_bytes_and_non_debug(seed: u64) -> bool {
    let unit = from_arbitrary_bytes::<()>(0, 0)
        .sample(&mut Rng::seed(seed))
        .map(|d| d.head);
    let nd = from_arbitrary_bytes::<NoDebug>(1, 4)
        .sample(&mut Rng::seed(seed))
        .map(|d| d.head.0);
    unit == Some(()) && nd.is_some()
}

#[minigun::prop(
    "from_arbitrary_bytes panics when min_bytes > max_bytes",
    max_b = int_range(0usize, 100),
    delta = int_range(1usize, 50)
)]
fn rejects_reversed_bounds(max_b: usize, delta: usize) -> bool {
    panic_message(|| {
        let _ = from_arbitrary_bytes::<u8>(max_b + delta, max_b);
    })
    .is_some_and(|m| m.contains("min_bytes"))
}

pub fn spec() -> Spec {
    conj![
        reproducible(),
        shrinks_counterexample(),
        shrinks_toward_empty(),
        discards_on_err(),
        zero_bytes_and_non_debug(),
        rejects_reversed_bounds(),
    ]
}
