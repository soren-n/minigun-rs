//! Algebraic laws of Rust's own types, checked end to end through the
//! public API, as minigun-py's `algebra` module checks Python's: template
//! specifications (monoid, abelian group, ring) instantiated for several
//! types, the default generators' draws, and negated properties whose
//! counterexamples must be found.
//!
//! Python's integers are unbounded; here the ring is `i64` with wrapping
//! arithmetic, the integers modulo 2^64, a ring too. Python checks
//! inference with `isinstance`, which Rust's types make vacuous; here a
//! type's default generator must draw as the generator it names.

use std::collections::BTreeMap;
use std::fmt::Debug;
use std::rc::Rc;

use minigun::generate::{
    DEFAULT_ALPHABET, Generator, bools, btree_maps, examples, floats, ints,
    options, strings, tuples, vecs,
};
use minigun::specify::neg;
use minigun::{Generate, Spec, conj, prop};

use crate::support::seeds;

///////////////////////////////////////////////////////////////////////////
// Abstract specifications
///////////////////////////////////////////////////////////////////////////

/// A binary operator on `T`.
type Operator<T> = Rc<dyn Fn(T, T) -> T>;

/// A unary operator on `T`, an inverse.
type Inverse<T> = Rc<dyn Fn(T) -> T>;

/// A value type the templates can check: drawn, shown and compared.
trait Value: Clone + Debug + PartialEq + 'static {}

impl<T: Clone + Debug + PartialEq + 'static> Value for T {}

fn commutative<T: Value>(
    name: &str,
    values: &Generator<T>,
    operator: &Operator<T>,
) -> Spec {
    let operator = Rc::clone(operator);
    prop(
        format!("{name} is commutative"),
        tuples((values.clone(), values.clone())),
        move |(a, b)| operator(a.clone(), b.clone()) == operator(b, a),
    )
    .into()
}

fn associative<T: Value>(
    name: &str,
    values: &Generator<T>,
    operator: &Operator<T>,
) -> Spec {
    let operator = Rc::clone(operator);
    prop(
        format!("{name} is associative"),
        tuples((values.clone(), values.clone(), values.clone())),
        move |(a, b, c)| {
            operator(a.clone(), operator(b.clone(), c.clone()))
                == operator(operator(a, b), c)
        },
    )
    .into()
}

/// `identity` is the identity under the operator; `shown` is how
/// minigun-py's description shows it.
fn identity<T: Value>(
    name: &str,
    (identity, shown): (T, &str),
    values: &Generator<T>,
    operator: &Operator<T>,
) -> Spec {
    let operator = Rc::clone(operator);
    prop(
        format!("\"{shown}\" is identity under {name}"),
        values.clone(),
        move |a| operator(a.clone(), identity.clone()) == a,
    )
    .into()
}

fn inverse<T: Value>(
    name: &str,
    identity: T,
    values: &Generator<T>,
    operator: &Operator<T>,
    inverse: &Inverse<T>,
) -> Spec {
    let (operator, inverse) = (Rc::clone(operator), Rc::clone(inverse));
    prop(
        format!("Domain has inverse under {name}"),
        values.clone(),
        move |a| operator(a.clone(), inverse(a)) == identity,
    )
    .into()
}

fn distributive<T: Value>(
    (plus_name, times_name): (&str, &str),
    values: &Generator<T>,
    plus: &Operator<T>,
    times: &Operator<T>,
) -> Spec {
    let (plus, times) = (Rc::clone(plus), Rc::clone(times));
    prop(
        format!("{plus_name} and {times_name} are distributive"),
        tuples((values.clone(), values.clone(), values.clone())),
        move |(a, b, c)| {
            let left = times(a.clone(), plus(b.clone(), c.clone()))
                == plus(
                    times(a.clone(), b.clone()),
                    times(a.clone(), c.clone()),
                );
            let right = times(plus(b.clone(), c.clone()), a.clone())
                == plus(times(b, a.clone()), times(c, a));
            left && right
        },
    )
    .into()
}

fn monoid<T: Value>(
    name: &str,
    unit: (T, &str),
    values: &Generator<T>,
    operator: &Operator<T>,
) -> Spec {
    conj![
        identity(name, unit, values, operator),
        associative(name, values, operator),
    ]
}

fn abelian<T: Value>(
    name: &str,
    unit: (T, &str),
    values: &Generator<T>,
    operator: &Operator<T>,
    negate: &Inverse<T>,
) -> Spec {
    conj![
        identity(name, unit.clone(), values, operator),
        inverse(name, unit.0, values, operator, negate),
        associative(name, values, operator),
        commutative(name, values, operator),
    ]
}

/// The operators of a ring and their units.
struct Ring<T> {
    names: (&'static str, &'static str),
    zero: (T, &'static str),
    one: (T, &'static str),
    plus: Operator<T>,
    times: Operator<T>,
    negate: Inverse<T>,
}

fn ring<T: Value>(ring: &Ring<T>, values: &Generator<T>) -> Spec {
    let (plus_name, times_name) = ring.names;
    conj![
        abelian(
            plus_name,
            ring.zero.clone(),
            values,
            &ring.plus,
            &ring.negate
        ),
        monoid(times_name, ring.one.clone(), values, &ring.times),
        distributive(ring.names, values, &ring.plus, &ring.times),
    ]
}

///////////////////////////////////////////////////////////////////////////
// Integers
///////////////////////////////////////////////////////////////////////////

fn int_ring() -> Spec {
    let integers = Ring {
        names: ("integer addition", "integer multiplication"),
        zero: (0, "0"),
        one: (1, "1"),
        plus: Rc::new(i64::wrapping_add),
        times: Rc::new(i64::wrapping_mul),
        negate: Rc::new(i64::wrapping_neg),
    };
    ring(&integers, &ints::<i64>())
}

///////////////////////////////////////////////////////////////////////////
// Floats
///////////////////////////////////////////////////////////////////////////

/// Equal up to rounding: every draw is below e^15 in magnitude, where
/// each side of a law rounds by under 3e-9.
fn float_equal(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-8
}

#[prop("Zero is neutral element of float addition", a = floats())]
fn float_add_zero(a: f64) -> bool {
    float_equal(a + 0.0, a)
}

#[prop("One is neutral element of float multiplication", a = floats())]
fn float_mul_one(a: f64) -> bool {
    float_equal(a * 1.0, a)
}

#[prop("Float addition is commutative", a = floats(), b = floats())]
fn float_add_commute(a: f64, b: f64) -> bool {
    float_equal(a + b, b + a)
}

#[prop(
    "Float addition is associative",
    a = floats(),
    b = floats(),
    c = floats()
)]
fn float_add_assoc(a: f64, b: f64, c: f64) -> bool {
    float_equal(a + (b + c), (a + b) + c)
}

#[prop("Float addition has inverse", a = floats())]
fn float_add_inverse(a: f64) -> bool {
    float_equal(a + (-a), 0.0)
}

#[prop("Float multiplication is commutative", a = floats(), b = floats())]
fn float_mul_commute(a: f64, b: f64) -> bool {
    float_equal(a * b, b * a)
}

///////////////////////////////////////////////////////////////////////////
// Strings
///////////////////////////////////////////////////////////////////////////

fn text() -> Generator<String> {
    strings(DEFAULT_ALPHABET)
}

fn string_concat_monoid() -> Spec {
    let concat: Operator<String> = Rc::new(|a, b| a + &b);
    monoid(
        "string concatenation",
        (String::new(), ""),
        &text(),
        &concat,
    )
}

#[prop("String append length identity", s = text())]
fn str_append_length_identity(s: String) -> bool {
    let s1 = s.clone() + "a";
    s1.chars().count() == s.chars().count() + 1
}

#[prop("String concat length distribute", xs = text(), ys = text())]
fn str_concat_length_dist(xs: String, ys: String) -> bool {
    (xs.clone() + &ys).chars().count()
        == xs.chars().count() + ys.chars().count()
}

///////////////////////////////////////////////////////////////////////////
// Vectors
///////////////////////////////////////////////////////////////////////////

fn int_vecs() -> Generator<Vec<i64>> {
    vecs(ints())
}

fn vec_concat_monoid() -> Spec {
    let concat: Operator<Vec<i64>> = Rc::new(|mut a, b| {
        a.extend(b);
        a
    });
    monoid(
        "list concatenation",
        (Vec::new(), "[]"),
        &int_vecs(),
        &concat,
    )
}

#[prop("list append identity", xs = int_vecs(), x = ints())]
fn vec_append_identity(mut xs: Vec<i64>, x: i64) -> bool {
    xs.push(x);
    xs.last() == Some(&x)
}

#[prop("list append length identity", xs = int_vecs(), x = ints())]
fn vec_append_length_identity(xs: Vec<i64>, x: i64) -> bool {
    let mut xs1 = xs.clone();
    xs1.push(x);
    xs1.len() == xs.len() + 1
}

#[prop("list remove identity", xs = int_vecs(), x = ints())]
fn vec_remove_identity(xs: Vec<i64>, x: i64) -> bool {
    let mut xs1 = xs.clone();
    xs1.push(x);
    xs1.pop();
    xs == xs1
}

#[prop("list remove length identity", xs = int_vecs(), x = ints())]
fn vec_remove_length_identity(mut xs: Vec<i64>, x: i64) -> bool {
    xs.push(x);
    let mut xs1 = xs.clone();
    xs1.pop();
    xs1.len() == xs.len() - 1
}

#[prop(
    "list length concat distributes with add",
    xs = int_vecs(),
    ys = int_vecs()
)]
fn vec_concat_length_add_dist(xs: Vec<i64>, ys: Vec<i64>) -> bool {
    let mut both = xs.clone();
    both.extend(&ys);
    both.len() == xs.len() + ys.len()
}

// minigun-py draws ordered lists with `ordered=True`; minigun-rs has no
// such flag (map the vector to sort it), so this law, kept for parity,
// checks the mapping rather than the library.
#[prop(
    "Ordered list items are sorted",
    xs = int_vecs().map(|mut xs| {
        xs.sort_unstable();
        xs
    })
)]
fn vec_sorted(xs: Vec<i64>) -> bool {
    xs.windows(2).all(|pair| pair[0] <= pair[1])
}

///////////////////////////////////////////////////////////////////////////
// Maps
///////////////////////////////////////////////////////////////////////////

fn int_maps() -> Generator<BTreeMap<i64, i64>> {
    btree_maps(ints(), ints())
}

#[prop(
    "Dictionary insert identity",
    kvs = int_maps(),
    k = ints(),
    v = ints()
)]
fn map_insert_identity(mut kvs: BTreeMap<i64, i64>, k: i64, v: i64) -> bool {
    kvs.insert(k, v);
    kvs.get(&k) == Some(&v)
}

#[prop(
    "Dictionary remove identity",
    kvs = int_maps(),
    k = ints(),
    v = ints()
)]
fn map_remove_identity(mut kvs: BTreeMap<i64, i64>, k: i64, v: i64) -> bool {
    kvs.insert(k, v);
    kvs.remove(&k);
    !kvs.contains_key(&k)
}

///////////////////////////////////////////////////////////////////////////
// Default generators
///////////////////////////////////////////////////////////////////////////

/// Whether `T`'s default generator draws as `named`, from `seed`: the
/// draws only, as `generate`'s "default generators draw as the
/// generators they name" does for nested types.
fn draws_as<T: Generate + PartialEq>(named: &Generator<T>, seed: u64) -> bool {
    examples(&T::generator(), 10, seed) == examples(named, 10, seed)
}

#[prop("Domain infer int: i64 draws as ints", seed = seeds())]
fn infer_int(seed: u64) -> bool {
    draws_as::<i64>(&ints(), seed)
}

#[prop("Domain infer float: f64 draws as floats", seed = seeds())]
fn infer_float(seed: u64) -> bool {
    // By bits, so a negative zero must be one.
    let bits = |drawn: Vec<f64>| -> Vec<u64> {
        drawn.into_iter().map(f64::to_bits).collect()
    };
    bits(examples(&f64::generator(), 10, seed))
        == bits(examples(&floats(), 10, seed))
}

#[prop("Domain infer string: String draws as strings", seed = seeds())]
fn infer_str(seed: u64) -> bool {
    draws_as::<String>(&text(), seed)
}

#[prop("Domain infer tuple: (i64,) draws as tuples", seed = seeds())]
fn infer_tuple(seed: u64) -> bool {
    draws_as::<(i64,)>(&tuples((ints(),)), seed)
}

#[prop("Domain infer list: Vec<i64> draws as vecs", seed = seeds())]
fn infer_list(seed: u64) -> bool {
    draws_as::<Vec<i64>>(&int_vecs(), seed)
}

#[prop(
    "Domain infer dict: BTreeMap<i64, i64> draws as btree_maps",
    seed = seeds()
)]
fn infer_dict(seed: u64) -> bool {
    draws_as::<BTreeMap<i64, i64>>(&int_maps(), seed)
}

#[prop(
    "Domain infer optional: Option<i64> draws as options",
    seed = seeds()
)]
fn infer_optional(seed: u64) -> bool {
    draws_as::<Option<i64>>(&options(ints()), seed)
}

///////////////////////////////////////////////////////////////////////////
// Negated properties: laws that must be refuted
///////////////////////////////////////////////////////////////////////////

#[prop("bool value not equal to negated value", a = bools())]
fn neg_bool_eq(a: bool) -> bool {
    // As minigun-py writes it; clippy would fold `a == !a` to `a != a`.
    a == std::ops::Not::not(a)
}

#[prop(
    "int add and mul are not associative",
    a = ints(),
    b = ints(),
    c = ints()
)]
fn neg_int_add_mul_assoc(a: i64, b: i64, c: i64) -> bool {
    c.wrapping_mul(a.wrapping_add(b)) == c.wrapping_mul(a).wrapping_add(b)
}

#[prop(
    "list reverse does not distribute with concatenate",
    xs = int_vecs(),
    ys = int_vecs()
)]
fn neg_vec_reverse_concat_dist(xs: Vec<i64>, ys: Vec<i64>) -> bool {
    let reversed = |xs: &[i64]| xs.iter().rev().copied().collect::<Vec<_>>();
    let mut both = xs.clone();
    both.extend(&ys);
    let mut parts = reversed(&xs);
    parts.extend(reversed(&ys));
    reversed(&both) == parts
}

pub fn spec() -> Spec {
    conj![
        neg(neg_bool_eq()),
        neg(neg_int_add_mul_assoc()),
        neg(neg_vec_reverse_concat_dist()),
        int_ring(),
        float_add_zero(),
        float_mul_one(),
        float_add_commute(),
        float_add_assoc(),
        float_add_inverse(),
        float_mul_commute(),
        string_concat_monoid(),
        str_append_length_identity(),
        str_concat_length_dist(),
        vec_concat_monoid(),
        vec_append_identity(),
        vec_append_length_identity(),
        vec_remove_identity(),
        vec_remove_length_identity(),
        vec_concat_length_add_dist(),
        vec_sorted(),
        map_insert_identity(),
        map_remove_identity(),
        infer_int(),
        infer_float(),
        infer_str(),
        infer_tuple(),
        infer_list(),
        infer_dict(),
        infer_optional(),
    ]
}
