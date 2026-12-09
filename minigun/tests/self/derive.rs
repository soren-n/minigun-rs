//! Properties of `#[derive(Generate)]`: a derived generator draws and
//! shrinks as the generator written by hand from its fields'.

use std::marker::PhantomData;

use minigun::generate::{
    Generator, bounded_vecs, boxes, choice, constant, int_range, lazy, tuples,
    weighted_choice,
};
use minigun::{Cardinality, Generate, Spec, conj, prop};

use crate::support::{every_node, heads, samples, seeds};

#[derive(Clone, Debug, PartialEq, Generate)]
struct Point {
    #[generate(with = int_range(-10, 10))]
    x: i32,
    y: u8,
}

fn point_by_hand() -> Generator<Point> {
    tuples((int_range(-10, 10), u8::generator())).map(|(x, y)| Point { x, y })
}

#[derive(Clone, Debug, PartialEq, Generate)]
struct Wrapped(bool);

#[derive(Clone, Debug, PartialEq, Generate)]
enum Shape {
    Empty,
    Dot(Point),
    Segment { from: Point, to: Wrapped },
}

fn shape_by_hand() -> Generator<Shape> {
    choice(vec![
        constant(Shape::Empty),
        point_by_hand().map(Shape::Dot),
        tuples((point_by_hand(), bool::generator().map(Wrapped)))
            .map(|(from, to)| Shape::Segment { from, to }),
    ])
}

#[derive(Clone, Debug, PartialEq, Generate)]
enum Weighted {
    #[generate(weight = 0)]
    Never,
    #[generate(weight = 3)]
    Often(u8),
    Rarely,
}

fn weighted_by_hand() -> Generator<Weighted> {
    weighted_choice(vec![
        (0, constant(Weighted::Never)),
        (3, u8::generator().map(Weighted::Often)),
        (1, constant(Weighted::Rarely)),
    ])
}

#[derive(Clone, Debug, PartialEq, Generate)]
enum Colour {
    Red,
    Green,
    Blue,
}

#[derive(Clone, Debug, PartialEq, Generate)]
enum Tree {
    #[generate(weight = 3)]
    Leaf(u8),
    Node(Box<Tree>, Box<Tree>),
}

#[derive(Clone, Debug, PartialEq, Generate)]
enum List<T> {
    #[generate(weight = 2)]
    Nil,
    Cons(T, Box<List<T>>),
}

fn list_by_hand() -> Generator<List<u8>> {
    weighted_choice(vec![
        (2, constant(List::Nil)),
        (
            1,
            tuples((u8::generator(), boxes(lazy(list_by_hand))))
                .map(|(x, rest)| List::Cons(x, rest)),
        ),
    ])
}

impl<T> List<T> {
    fn len(&self) -> usize {
        match self {
            List::Nil => 0,
            List::Cons(_, rest) => 1 + rest.len(),
        }
    }
}

/// Thirteen fields: past the largest tuple, so the last nest.
#[derive(Clone, Debug, PartialEq, Generate)]
struct Wide(u8, u8, u8, u8, u8, u8, u8, u8, u8, u8, u8, u8, bool);

fn wide_by_hand() -> Generator<Wide> {
    let u = u8::generator;
    tuples((
        u(),
        u(),
        u(),
        u(),
        u(),
        u(),
        u(),
        u(),
        u(),
        u(),
        u(),
        tuples((u(), bool::generator())),
    ))
    .map(|(a, b, c, d, e, f, g, h, i, j, k, (l, m))| {
        Wide(a, b, c, d, e, f, g, h, i, j, k, l, m)
    })
}

/// Whether two generators draw the same values from `seed`, with the
/// same immediate shrinks, and have the same cardinality.
fn alike<T: Clone + PartialEq + 'static>(
    seed: u64,
    derived: &Generator<T>,
    by_hand: &Generator<T>,
) -> bool {
    let a = samples(derived, seed, 10);
    let b = samples(by_hand, seed, 10);
    derived.cardinality() == by_hand.cardinality()
        && a.len() == b.len()
        && a.iter()
            .zip(&b)
            .all(|(a, b)| a.head == b.head && heads(a) == heads(b))
}

/// The depth of a tree.
fn depth(tree: &Tree) -> usize {
    match tree {
        Tree::Leaf(_) => 1,
        Tree::Node(left, right) => 1 + depth(left).max(depth(right)),
    }
}

#[prop("a derived struct draws its fields as a tuple", seed = seeds())]
fn derived_struct(seed: u64) -> bool {
    alike(seed, &Point::generator(), &point_by_hand())
}

#[prop("a derived enum draws a variant by choice", seed = seeds())]
fn derived_enum(seed: u64) -> bool {
    alike(seed, &Shape::generator(), &shape_by_hand())
}

#[prop("declared weights draw a variant by weighted choice", seed = seeds())]
fn declared_weights(seed: u64) -> bool {
    alike(seed, &Weighted::generator(), &weighted_by_hand())
        && samples(&Weighted::generator(), seed, 50)
            .iter()
            .all(|drawn| drawn.head != Weighted::Never)
}

#[prop("past twelve fields the last fields nest", seed = seeds())]
fn past_twelve_fields(seed: u64) -> bool {
    alike(seed, &Wide::generator(), &wide_by_hand())
}

#[prop(
    "a type without recursion keeps its exact cardinality",
    _seed = seeds()
)]
fn exact_cardinality(_seed: u64) -> bool {
    Colour::generator().cardinality() == Cardinality::finite(3)
        && Wrapped::generator().cardinality() == Cardinality::finite(2)
}

#[prop(
    "a recursive type draws finite values that shrink within it",
    seed = seeds()
)]
fn recursive_type(seed: u64) -> bool {
    let trees = Tree::generator();
    trees.cardinality() == Cardinality::INFINITE
        && samples(&trees, seed, 10).iter().all(|drawn| {
            every_node(drawn, 2, &|tree| depth(tree) <= depth(&drawn.head))
        })
}

#[prop(
    "a generic recursive type draws as its hand-written knot",
    seed = seeds()
)]
fn generic_recursive_type(seed: u64) -> bool {
    alike(seed, &List::<u8>::generator(), &list_by_hand())
        && samples(&List::<u8>::generator(), seed, 10)
            .iter()
            .all(|drawn| drawn.head.len() < 1000)
}

#[derive(Clone, Debug, PartialEq, Eq, Generate)]
struct UnitStruct;

#[derive(Clone, Debug, PartialEq, Eq, Generate)]
struct EmptyBraced {}

#[derive(Clone, Debug, PartialEq, Eq, Generate)]
struct EmptyTuple();

#[derive(Clone, Debug, PartialEq, Eq, Generate)]
struct GenericWithPhantom<T> {
    value: T,
    marker: PhantomData<T>,
}

#[derive(Clone, Debug, PartialEq, Eq, Generate)]
enum VariantWithFieldGen {
    Single(#[generate(with = int_range(10u8, 20))] u8),
    Named {
        #[generate(with = int_range(-5i16, 5))]
        delta: i16,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Generate)]
enum MutA {
    #[generate(weight = 3)]
    End(u8),
    Next(Box<MutB>),
}

#[derive(Clone, Debug, PartialEq, Eq, Generate)]
enum MutB {
    #[generate(weight = 3)]
    Stop,
    Back(Box<MutA>),
}

#[derive(Clone, Debug, PartialEq, Eq, Generate)]
enum Rose {
    #[generate(weight = 5)]
    Leaf(u8),
    Branch(#[generate(with = bounded_vecs(0, 2, Rose::generator()))] Vec<Rose>),
}

#[prop(
    "unit, empty, generic/PhantomData, variant-field with, and mutually recursive derives",
    seed = seeds(),
    attempts = 100
)]
fn extra_derive_shapes(seed: u64) -> bool {
    let unit_ok = UnitStruct::generator().cardinality() == Cardinality::ONE
        && EmptyBraced::generator().cardinality() == Cardinality::ONE
        && EmptyTuple::generator().cardinality() == Cardinality::ONE
        && samples(&UnitStruct::generator(), seed, 3)
            .iter()
            .all(|d| d.head == UnitStruct)
        && samples(&EmptyBraced::generator(), seed, 3)
            .iter()
            .all(|d| d.head == EmptyBraced {})
        && samples(&EmptyTuple::generator(), seed, 3)
            .iter()
            .all(|d| d.head == EmptyTuple());
    let gen_ok =
        samples(&GenericWithPhantom::<bool>::generator(), seed, 5).len() == 5;
    let var_ok = samples(&VariantWithFieldGen::generator(), seed, 15)
        .into_iter()
        .all(|d| {
            every_node(&d, 2, &|v| match v {
                VariantWithFieldGen::Single(n) => (10..=20).contains(n),
                VariantWithFieldGen::Named { delta } => {
                    (-5..=5).contains(delta)
                }
            })
        });
    let mut_ok = MutA::generator().cardinality() == Cardinality::INFINITE
        && !samples(&MutA::generator(), seed, 10).is_empty()
        && !samples(&Rose::generator(), seed, 10).is_empty();
    unit_ok && gen_ok && var_ok && mut_ok
}

pub fn spec() -> Spec {
    conj![
        derived_struct(),
        derived_enum(),
        declared_weights(),
        past_twelve_fields(),
        exact_cardinality(),
        recursive_type(),
        generic_recursive_type(),
        extra_derive_shapes(),
    ]
}
