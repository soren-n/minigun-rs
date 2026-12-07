//! Properties of `#[derive(Generate)]`: a derived generator draws and
//! shrinks as the generator written by hand from its fields'.

use minigun::generate::{
    Generator, boxes, choice, constant, int_range, lazy, tuples,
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

pub fn spec() -> Spec {
    conj![
        prop(
            "a derived struct draws its fields as a tuple",
            seeds(),
            |seed| alike(seed, &Point::generator(), &point_by_hand())
        ),
        prop(
            "a derived enum draws a variant by choice",
            seeds(),
            |seed| alike(seed, &Shape::generator(), &shape_by_hand())
        ),
        prop(
            "declared weights draw a variant by weighted choice",
            seeds(),
            |seed| {
                alike(seed, &Weighted::generator(), &weighted_by_hand())
                    && samples(&Weighted::generator(), seed, 50)
                        .iter()
                        .all(|drawn| drawn.head != Weighted::Never)
            }
        ),
        prop("past twelve fields the last fields nest", seeds(), |seed| {
            alike(seed, &Wide::generator(), &wide_by_hand())
        }),
        prop(
            "a type without recursion keeps its exact cardinality",
            seeds(),
            |_| {
                Colour::generator().cardinality() == Cardinality::finite(3)
                    && Wrapped::generator().cardinality()
                        == Cardinality::finite(2)
            }
        ),
        prop(
            "a recursive type draws finite values that shrink within it",
            seeds(),
            |seed| {
                let trees = Tree::generator();
                trees.cardinality() == Cardinality::INFINITE
                    && samples(&trees, seed, 10).iter().all(|drawn| {
                        every_node(drawn, 2, &|tree| {
                            depth(tree) <= depth(&drawn.head)
                        })
                    })
            }
        ),
        prop(
            "a generic recursive type draws as its hand-written knot",
            seeds(),
            |seed| {
                alike(seed, &List::<u8>::generator(), &list_by_hand())
                    && samples(&List::<u8>::generator(), seed, 10)
                        .iter()
                        .all(|drawn| drawn.head.len() < 1000)
            }
        ),
    ]
}
