//! The generator-program model, a port of minigun-py's
//! `tests/_support.py`, and the universal laws over it.
//!
//! A small AST of generator programs is interpreted into real
//! generators of a dynamic [`Value`], and a denotation, [`member`],
//! decides whether a value lies in a program's domain. The laws quantify
//! over programs, so they cover every generator and every combination
//! the program generators reach: shrinks stay in the domain, sampling is
//! a function of the seed, cardinalities bound what is drawn. A
//! counterexample is a readable program. Every new generator joins the
//! model.

use std::collections::BTreeSet;
use std::marker::PhantomData;

use minigun::generate::{
    DEFAULT_ALPHABET, EXAMPLE_DRAWS_PER_VALUE, PRINTABLE, arrays, bools,
    bounded_btree_maps, bounded_btree_sets, bounded_hash_maps,
    bounded_hash_sets, bounded_strings, bounded_vec_deques, bounded_vecs,
    boxes, btree_map_insert, btree_maps, btree_set_insert, btree_sets,
    char_range, chars, choice, constant, examples, float_range, floats,
    hash_map_insert, hash_maps, hash_set_insert, hash_sets, int_range,
    interleave, ints, lazy, map_btree_map, map_btree_set, map_hash_map,
    map_hash_set, map_vec, nonzero_int_range, one_of, options, results, rngs,
    strings, subset_of, tuples, uniform_float_range, vec_deques, vec_push,
    vecs, weighted_choice,
};
use minigun::stateful::{
    self as stateful, Machine, Program as StateProgram, command, machine,
};
use minigun::{
    Cardinality, Dissection, Generate, Generator, Rng, Spec, conj, prop,
};

use crate::support::seeds;

/// A drawn value, whatever its generator's type. Floats are kept as
/// their bits, so values are ordered and hashed and can be set elements
/// and map keys.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Value {
    Bool(bool),
    Int(i128),
    /// A `u128` beyond the `i128` range never fits `Int`.
    Nat(u128),
    Float(u64),
    Char(char),
    Str(String),
    /// A vector, deque or array.
    List(Vec<Value>),
    Tuple(Vec<Value>),
    /// A set's elements in order.
    Set(Vec<Value>),
    /// A map's entries in key order.
    Map(Vec<(Value, Value)>),
    Opt(Option<Box<Value>>),
    Ok(Box<Value>),
    Err(Box<Value>),
    /// A program of a `Stateful` machine: its steps by command name and
    /// arguments.
    Steps(Vec<(String, Value)>),
}

fn float(x: f64) -> Value {
    Value::Float(x.to_bits())
}

fn set<I: IntoIterator<Item = Value>>(elements: I) -> Value {
    let mut elements: Vec<Value> = elements.into_iter().collect();
    elements.sort();
    Value::Set(elements)
}

fn map<I: IntoIterator<Item = (Value, Value)>>(entries: I) -> Value {
    let mut entries: Vec<(Value, Value)> = entries.into_iter().collect();
    entries.sort();
    Value::Map(entries)
}

/// Integer types of the integer programs.
#[derive(Clone, Copy, Debug)]
pub enum Width {
    I8,
    U8,
    I16,
    U16,
    I32,
    U32,
    U64,
    I64,
    ISize,
    USize,
}

impl Width {
    const ALL: [Width; 10] = [
        Width::I8,
        Width::U8,
        Width::I16,
        Width::U16,
        Width::I32,
        Width::U32,
        Width::U64,
        Width::I64,
        Width::ISize,
        Width::USize,
    ];

    fn bounds(self) -> (i128, i128) {
        match self {
            Width::I8 => (i8::MIN.into(), i8::MAX.into()),
            Width::U8 => (0, u8::MAX.into()),
            Width::I16 => (i16::MIN.into(), i16::MAX.into()),
            Width::U16 => (0, u16::MAX.into()),
            Width::I32 => (i32::MIN.into(), i32::MAX.into()),
            Width::U32 => (0, u32::MAX.into()),
            Width::U64 => (0, u64::MAX.into()),
            Width::I64 => (i64::MIN.into(), i64::MAX.into()),
            Width::ISize => (
                isize::MIN.try_into().expect("fits"),
                isize::MAX.try_into().expect("fits"),
            ),
            Width::USize => (0, usize::MAX.try_into().expect("fits")),
        }
    }

    fn generator(self) -> Generator<Value> {
        let int = |x: i128| Value::Int(x);
        match self {
            Width::I8 => ints::<i8>().map(move |x| int(x.into())),
            Width::U8 => {
                minigun::generate::ints::<u8>().map(move |x| int(x.into()))
            }
            Width::I16 => ints::<i16>().map(move |x| int(x.into())),
            Width::U16 => ints::<u16>().map(move |x| int(x.into())),
            Width::I32 => ints::<i32>().map(move |x| int(x.into())),
            Width::U32 => ints::<u32>().map(move |x| int(x.into())),
            Width::U64 => ints::<u64>().map(move |x| int(x.into())),
            Width::I64 => {
                minigun::generate::ints::<i64>().map(move |x| int(x.into()))
            }
            Width::ISize => {
                ints::<isize>().map(move |x| int(x.try_into().expect("fits")))
            }
            Width::USize => {
                ints::<usize>().map(move |x| int(x.try_into().expect("fits")))
            }
        }
    }
}

/// Alphabets of character and string programs: minigun-py's three and
/// the default.
const ALPHABETS: [&str; 4] = [
    PRINTABLE,
    DEFAULT_ALPHABET,
    "ABCDEFGHIJKLMNOPQRSTUVWXYZ",
    "a",
];

/// Predicates of filtered programs.
#[derive(Clone, Copy, Debug)]
pub enum Predicate {
    Even,
    Positive,
    Small,
}

impl Predicate {
    const ALL: [Predicate; 3] =
        [Predicate::Even, Predicate::Positive, Predicate::Small];

    fn holds(self, x: i128) -> bool {
        match self {
            Predicate::Even => x % 2 == 0,
            Predicate::Positive => x > 0,
            // A set's values meet the predicates of every element program,
            // so wide integers reach these.
            Predicate::Small => x.unsigned_abs() < 50,
        }
    }
}

/// Functions of mapped programs, with their inverse images for the
/// denotation.
#[derive(Clone, Copy, Debug)]
pub enum Function {
    Double,
    Negate,
    Succ,
}

impl Function {
    const ALL: [Function; 3] =
        [Function::Double, Function::Negate, Function::Succ];

    fn apply(self, x: i128) -> i128 {
        match self {
            Function::Double => x * 2,
            Function::Negate => -x,
            Function::Succ => x + 1,
        }
    }

    /// `None` also for a value no mapped program reaches, such as a
    /// wide integer whose preimage overflows.
    fn inverse(self, y: i128) -> Option<i128> {
        match self {
            Function::Double => (y % 2 == 0).then_some(y / 2),
            Function::Negate => y.checked_neg(),
            Function::Succ => y.checked_sub(1),
        }
    }
}

/// `Replicate` programs draw fewer elements than this: their count
/// modulo it, as in minigun-py.
const REPLICATE_MODULUS: i128 = 4;

/// A generator program. `hashed` picks the hash form of a map or set.
#[derive(Clone, Debug)]
pub enum Program {
    Bools,
    Ints(Width),
    Ints128,
    IntsU128,
    IntRange(i64, i64),
    NonzeroRange(i64, i64),
    IntRangeU8(u8, u8),
    NonzeroRangeU8(u8, u8),
    Floats64,
    Floats32,
    FloatRange(f64, f64, bool),
    FloatRange32(f32, f32, bool),
    Rngs,
    /// `()`, `char`, `String`, `Option<u8>` and `[i16; 2]` through
    /// `Generate`, by index.
    Inferred(usize),
    Chars(usize),
    CharRange(char, char),
    Strings(usize),
    BoundedStrings(usize, usize, usize),
    Const(i64),
    OneOf(Vec<i64>),
    SubsetOf(Vec<i64>),
    Vecs(Box<Program>),
    BoundedVecs(usize, usize, Box<Program>),
    VecDeques(Box<Program>),
    BoundedVecDeques(usize, usize, Box<Program>),
    Arrays(Box<Program>),
    Sets(Box<Program>, bool),
    BoundedSets(usize, usize, Box<Program>, bool),
    Maps(Box<Program>, Box<Program>, bool),
    BoundedMaps(usize, usize, Box<Program>, Box<Program>, bool),
    Tuples(Box<Program>, Box<Program>),
    Triples(Box<Program>, Box<Program>, Box<Program>),
    Options(Box<Program>),
    Results(Box<Program>, Box<Program>),
    Boxes(Box<Program>),
    Choice(Box<Program>, Box<Program>),
    Choice3(Box<Program>, Box<Program>, Box<Program>),
    Weighted(u64, Box<Program>, u64, Box<Program>),
    Filtered(Predicate, Box<Program>),
    Mapped(Function, Box<Program>),
    Replicate(Box<Program>, Box<Program>),
    VecPush(Box<Program>, Box<Program>),
    MapInsert(Box<Program>, Box<Program>, bool),
    SetInsert(Box<Program>, bool),
    MapVec(Vec<Program>),
    MapMap(Vec<Program>, bool),
    MapSet(Vec<Program>, bool),
    Interleave(Vec<(usize, usize, Program)>),
    Lazy(Box<Program>),
    /// The inner generator with an unbounded cardinality.
    Unsized(Box<Program>),
    /// Programs of the machine [`stateful_machine`] builds, with up to
    /// `max_steps` steps: a put command per argument program and a take
    /// command drawing from the model.
    Stateful {
        puts: Vec<Program>,
        modulus: usize,
        max_steps: usize,
    },
}

use Program as P;

fn key(index: usize) -> Value {
    Value::Str(format!("k{index}"))
}

fn int_of(value: &Value) -> Option<i128> {
    match value {
        Value::Int(x) => Some(*x),
        _ => None,
    }
}

/// The generator denoted by a program.
#[allow(clippy::too_many_lines)]
pub fn interpret(program: &Program) -> Generator<Value> {
    match program {
        P::Bools => bools().map(Value::Bool),
        P::Ints(width) => width.generator(),
        P::IntRange(low, high) => {
            int_range(*low, *high).map(|x| Value::Int(x.into()))
        }
        P::NonzeroRange(low, high) => {
            nonzero_int_range(*low, *high).map(|x| Value::Int(x.into()))
        }
        P::Ints128 => ints::<i128>().map(Value::Int),
        P::IntsU128 => ints::<u128>().map(Value::Nat),
        P::IntRangeU8(low, high) => {
            int_range(*low, *high).map(|x| Value::Int(x.into()))
        }
        P::NonzeroRangeU8(low, high) => {
            nonzero_int_range(*low, *high).map(|x| Value::Int(x.into()))
        }
        P::FloatRange32(low, high, true) => {
            uniform_float_range(*low, *high).map(|x| float(x.into()))
        }
        P::FloatRange32(low, high, false) => {
            float_range(*low, *high).map(|x| float(x.into()))
        }
        P::Rngs => rngs().map(|mut rng| Value::Int(rng.next_u64().into())),
        P::Inferred(index) => inferred(*index),
        P::Floats64 => floats::<f64>().map(float),
        P::Floats32 => floats::<f32>().map(|x| float(x.into())),
        P::FloatRange(low, high, true) => {
            uniform_float_range(*low, *high).map(float)
        }
        P::FloatRange(low, high, false) => float_range(*low, *high).map(float),
        P::Chars(alphabet) => chars(ALPHABETS[*alphabet]).map(Value::Char),
        P::CharRange(low, high) => char_range(*low, *high).map(Value::Char),
        P::Strings(alphabet) => strings(ALPHABETS[*alphabet]).map(Value::Str),
        P::BoundedStrings(low, high, alphabet) => {
            bounded_strings(*low, *high, ALPHABETS[*alphabet]).map(Value::Str)
        }
        P::Const(x) => constant(Value::Int((*x).into())),
        P::OneOf(values) => one_of(values).map(|x| Value::Int(x.into())),
        P::SubsetOf(values) => subset_of(values).map(|xs| {
            Value::List(xs.into_iter().map(|x| Value::Int(x.into())).collect())
        }),
        P::Vecs(inner) => vecs(interpret(inner)).map(Value::List),
        P::BoundedVecs(low, high, inner) => {
            bounded_vecs(*low, *high, interpret(inner)).map(Value::List)
        }
        P::VecDeques(inner) => vec_deques(interpret(inner))
            .map(|deque| Value::List(deque.into_iter().collect())),
        P::BoundedVecDeques(low, high, inner) => {
            bounded_vec_deques(*low, *high, interpret(inner))
                .map(|deque| Value::List(deque.into_iter().collect()))
        }
        P::Arrays(inner) => arrays::<_, 3>(interpret(inner))
            .map(|array| Value::List(array.to_vec())),
        P::Sets(inner, false) => btree_sets(interpret(inner)).map(set),
        P::Sets(inner, true) => hash_sets(interpret(inner)).map(set),
        P::BoundedSets(low, high, inner, false) => {
            bounded_btree_sets(*low, *high, interpret(inner)).map(set)
        }
        P::BoundedSets(low, high, inner, true) => {
            bounded_hash_sets(*low, *high, interpret(inner)).map(set)
        }
        P::Maps(keys, values, false) => {
            btree_maps(interpret(keys), interpret(values)).map(map)
        }
        P::Maps(keys, values, true) => {
            hash_maps(interpret(keys), interpret(values)).map(map)
        }
        P::BoundedMaps(low, high, keys, values, false) => {
            bounded_btree_maps(*low, *high, interpret(keys), interpret(values))
                .map(map)
        }
        P::BoundedMaps(low, high, keys, values, true) => {
            bounded_hash_maps(*low, *high, interpret(keys), interpret(values))
                .map(map)
        }
        P::Tuples(a, b) => tuples((interpret(a), interpret(b)))
            .map(|(a, b)| Value::Tuple(vec![a, b])),
        P::Triples(a, b, c) => {
            tuples((interpret(a), interpret(b), interpret(c)))
                .map(|(a, b, c)| Value::Tuple(vec![a, b, c]))
        }
        P::Choice3(a, b, c) => {
            choice(vec![interpret(a), interpret(b), interpret(c)])
        }
        P::Unsized(inner) => {
            interpret(inner).with_cardinality(Cardinality::INFINITE)
        }
        P::Options(inner) => {
            options(interpret(inner)).map(|x| Value::Opt(x.map(Box::new)))
        }
        P::Results(ok, err) => {
            results(interpret(ok), interpret(err)).map(|x| match x {
                Ok(x) => Value::Ok(Box::new(x)),
                Err(x) => Value::Err(Box::new(x)),
            })
        }
        P::Boxes(inner) => boxes(interpret(inner)).map(|x| *x),
        P::Choice(a, b) => choice(vec![interpret(a), interpret(b)]),
        P::Weighted(wa, a, wb, b) => {
            weighted_choice(vec![(*wa, interpret(a)), (*wb, interpret(b))])
        }
        P::Filtered(predicate, inner) => {
            let predicate = *predicate;
            interpret(inner)
                .filter(move |x| int_of(x).is_some_and(|x| predicate.holds(x)))
        }
        P::Mapped(function, inner) => {
            let function = *function;
            interpret(inner).map(move |x| {
                Value::Int(function.apply(int_of(&x).expect("an integer")))
            })
        }
        P::Replicate(count, inner) => {
            let element = interpret(inner);
            interpret(count).bind(move |n| {
                let n = int_of(&n).expect("an integer") % REPLICATE_MODULUS;
                let length = usize::try_from(n.abs()).expect("small");
                bounded_vecs(length, length, element.clone()).map(Value::List)
            })
        }
        P::VecPush(items, item) => {
            let items = vecs(interpret(items));
            vec_push(items, interpret(item)).map(Value::List)
        }
        P::MapInsert(k, v, false) => btree_map_insert(
            btree_maps(interpret(k), interpret(v)),
            interpret(k),
            interpret(v),
        )
        .map(map),
        P::MapInsert(k, v, true) => hash_map_insert(
            hash_maps(interpret(k), interpret(v)),
            interpret(k),
            interpret(v),
        )
        .map(map),
        P::SetInsert(item, false) => {
            btree_set_insert(btree_sets(interpret(item)), interpret(item))
                .map(set)
        }
        P::SetInsert(item, true) => {
            hash_set_insert(hash_sets(interpret(item)), interpret(item))
                .map(set)
        }
        P::MapVec(items) => {
            map_vec(items.iter().map(interpret).collect()).map(Value::List)
        }
        P::MapMap(items, hashed) => {
            let entries: Vec<(Value, Generator<Value>)> = items
                .iter()
                .enumerate()
                .map(|(i, item)| (key(i), interpret(item)))
                .collect();
            if *hashed {
                map_hash_map(entries).map(map)
            } else {
                map_btree_map(entries).map(map)
            }
        }
        P::MapSet(items, false) => {
            map_btree_set(items.iter().map(interpret).collect()).map(set)
        }
        P::MapSet(items, true) => {
            map_hash_set(items.iter().map(interpret).collect()).map(set)
        }
        P::Interleave(programs) => interleave(
            programs
                .iter()
                .map(|(low, high, inner)| {
                    bounded_vecs(*low, *high, interpret(inner))
                })
                .collect(),
        )
        .map(Value::List),
        P::Lazy(inner) => {
            let inner = (**inner).clone();
            lazy(move || interpret(&inner))
        }
        P::Stateful {
            puts,
            modulus,
            max_steps,
        } => stateful::programs(&stateful_machine(puts, *modulus), *max_steps)
            .map(|program| steps_value(&program)),
    }
}

/// The number of nodes of a value: itself and those of its parts.
fn nodes(value: &Value) -> usize {
    use Value as V;
    1 + match value {
        V::List(items) | V::Tuple(items) | V::Set(items) => {
            items.iter().map(nodes).sum()
        }
        V::Map(entries) => {
            entries.iter().map(|(k, v)| nodes(k) + nodes(v)).sum()
        }
        V::Opt(Some(inner)) | V::Ok(inner) | V::Err(inner) => nodes(inner),
        V::Steps(steps) => steps.iter().map(|(_, v)| nodes(v)).sum(),
        V::Str(text) => text.chars().count(),
        _ => 0,
    }
}

/// An arbitrary precondition of `put<index>` over the model and the
/// arguments, as minigun-py's, counting the arguments' nodes where
/// minigun-py counts their canonical text: it runs on every step of
/// every shrink candidate, and formatting floats there made some
/// attempts take over a second.
fn put_allowed(
    index: usize,
    modulus: usize,
    model: &[Value],
    arguments: &Value,
) -> bool {
    !(model.len() + nodes(arguments) + index).is_multiple_of(modulus)
}

/// The model with the first occurrence of `taken` removed; its callers
/// check first that the model holds it.
fn taken(model: &[Value], taken: &Value) -> Vec<Value> {
    let mut next = model.to_vec();
    let index = next
        .iter()
        .position(|value| value == taken)
        .expect("a take of a value the model holds");
    next.remove(index);
    next
}

/// The machine of a `Stateful` program. Its model is what was put and
/// not yet taken; `put<i>` puts an argument of program `i` when an
/// arbitrary precondition allows, `take` takes something put, its
/// arguments drawn from the model.
pub fn stateful_machine(
    puts: &[Program],
    modulus: usize,
) -> Machine<Vec<Value>, ()> {
    let mut machine = machine(Vec::new());
    for (index, inner) in puts.iter().enumerate() {
        machine = machine.command(
            command(&format!("put{index}"), interpret(inner), |(), _| ())
                .precondition(move |model: &Vec<Value>, arguments| {
                    put_allowed(index, modulus, model, arguments)
                })
                .next_state(|model: &Vec<Value>, arguments| {
                    let mut next = model.clone();
                    next.push(arguments.clone());
                    next
                }),
        );
    }
    machine.command(
        command("take", constant(Value::Bool(false)), |(), _| ())
            .arguments_in(|model: &Vec<Value>| {
                (!model.is_empty()).then(|| one_of(model))
            })
            .precondition(|model: &Vec<Value>, arguments| {
                model.contains(arguments)
            })
            .next_state(|model: &Vec<Value>, arguments| {
                taken(model, arguments)
            }),
    )
}

/// The steps of a program of a `Stateful` machine, as a value.
pub fn steps_value(program: &StateProgram<Vec<Value>, ()>) -> Value {
    Value::Steps(
        program
            .steps()
            .iter()
            .map(|step| {
                let arguments = step
                    .arguments::<Value>()
                    .expect("every command of the machine draws values");
                (step.name().to_string(), arguments.clone())
            })
            .collect(),
    )
}

/// Whether `steps` is a program of the machine of a `Stateful` program:
/// no longer than its bound, every step meeting its precondition and
/// every put's arguments in its argument program's domain.
fn runs_in(
    puts: &[Program],
    modulus: usize,
    max_steps: usize,
    steps: &[(String, Value)],
) -> bool {
    if steps.len() > max_steps {
        return false;
    }
    let mut model: Vec<Value> = Vec::new();
    for (name, arguments) in steps {
        if name == "take" {
            if !model.contains(arguments) {
                return false;
            }
            model = taken(&model, arguments);
            continue;
        }
        // A value of another machine may name puts this one lacks.
        let Some(index) = (0..puts.len()).find(|i| *name == format!("put{i}"))
        else {
            return false;
        };
        if !(member(&puts[index], arguments)
            && put_allowed(index, modulus, &model, arguments))
        {
            return false;
        }
        model.push(arguments.clone());
    }
    true
}

/// The generators `Program::Inferred` names, through `Generate`.
fn inferred(index: usize) -> Generator<Value> {
    let int = |x: i128| Value::Int(x);
    match index {
        0 => <()>::generator().map(|()| Value::Tuple(Vec::new())),
        1 => char::generator().map(Value::Char),
        2 => String::generator().map(Value::Str),
        3 => Option::<u8>::generator()
            .map(move |x| Value::Opt(x.map(|x| Box::new(int(x.into()))))),
        4 => <[i16; 2]>::generator().map(move |array| {
            Value::List(array.iter().map(|&x| int(x.into())).collect())
        }),
        5 => PhantomData::<u8>::generator()
            .map(|PhantomData| Value::Tuple(Vec::new())),
        6 => Pick::generator().map(move |pick| match pick {
            Pick::Flag(flag) => Value::Tuple(vec![int(0), Value::Bool(flag)]),
            Pick::Pair { a, b } => {
                Value::Tuple(vec![int(1), int(a.into()), int(b.into())])
            }
            Pick::Nothing => Value::Tuple(vec![int(2)]),
        }),
        _ => Chain::generator().map(move |mut chain| {
            let mut links = Vec::new();
            while let Chain::Link(x, rest) = chain {
                links.push(int(x.into()));
                chain = *rest;
            }
            Value::List(links)
        }),
    }
}

/// A derived enum of every variant shape, with declared weights.
#[derive(Clone, Generate)]
enum Pick {
    Flag(bool),
    #[generate(weight = 2)]
    Pair {
        a: u8,
        b: i16,
    },
    Nothing,
}

/// A derived recursive type: a list of bytes.
#[derive(Clone, Generate)]
enum Chain {
    #[generate(weight = 2)]
    End,
    Link(u8, Box<Chain>),
}

/// The number of `Program::Inferred` generators.
const INFERRED: usize = 8;

/// Whether the values split into one subsequence per program, each in
/// its program's domain: the reachable counts of steps per program.
fn interleaves(programs: &[(usize, usize, Program)], values: &[Value]) -> bool {
    let mut counts = BTreeSet::from([vec![0; programs.len()]]);
    for value in values {
        counts = counts
            .iter()
            .flat_map(|count| {
                programs.iter().enumerate().filter_map(move |(i, program)| {
                    let (_, high, inner) = program;
                    (count[i] < *high && member(inner, value)).then(|| {
                        let mut next = count.clone();
                        next[i] += 1;
                        next
                    })
                })
            })
            .collect();
    }
    counts.iter().any(|count| {
        programs.iter().zip(count).all(|((low, _, _), n)| low <= n)
    })
}

fn in_alphabet(text: &str, alphabet: usize) -> bool {
    text.chars().all(|c| ALPHABETS[alphabet].contains(c))
}

fn all_in(program: &Program, values: &[Value]) -> bool {
    values.iter().all(|value| member(program, value))
}

/// Whether a value lies in the domain denoted by a program.
// One arm per program, though some share a body.
#[allow(clippy::too_many_lines, clippy::match_same_arms)]
pub fn member(program: &Program, value: &Value) -> bool {
    use Value as V;
    match (program, value) {
        (P::Bools, V::Bool(_)) => true,
        (P::Ints(width), V::Int(x)) => {
            let (low, high) = width.bounds();
            (low..=high).contains(x)
        }
        (P::IntRange(low, high), V::Int(x)) => {
            (i128::from(*low)..=i128::from(*high)).contains(x)
        }
        (P::NonzeroRange(low, high), V::Int(x)) => {
            *x != 0 && (i128::from(*low)..=i128::from(*high)).contains(x)
        }
        (P::Ints128 | P::Rngs, V::Int(_)) | (P::IntsU128, V::Nat(_)) => true,
        (P::Rngs, _) => false,
        (P::IntRangeU8(low, high), V::Int(x)) => {
            (i128::from(*low)..=i128::from(*high)).contains(x)
        }
        (P::NonzeroRangeU8(low, high), V::Int(x)) => {
            *x != 0 && (i128::from(*low)..=i128::from(*high)).contains(x)
        }
        (P::FloatRange32(low, high, _), V::Float(bits)) => {
            let x = f64::from_bits(*bits);
            member(&P::Floats32, value)
                && f64::from(*low) <= x
                && x <= f64::from(*high)
        }
        (P::Inferred(index), _) => match (index, value) {
            (0, V::Tuple(items)) => items.is_empty(),
            (1, _) => member(&P::Chars(1), value),
            (2, _) => member(&P::Strings(1), value),
            (3, _) => member(&P::Options(Box::new(P::Ints(Width::U8))), value),
            (4, V::List(items)) => {
                items.len() == 2 && all_in(&P::Ints(Width::I16), items)
            }
            (5, V::Tuple(items)) => items.is_empty(),
            (6, V::Tuple(items)) => match &items[..] {
                [V::Int(0), V::Bool(_)] | [V::Int(2)] => true,
                [V::Int(1), a, b] => {
                    member(&P::Ints(Width::U8), a)
                        && member(&P::Ints(Width::I16), b)
                }
                _ => false,
            },
            (7, V::List(items)) => all_in(&P::Ints(Width::U8), items),
            _ => false,
        },
        (P::Floats64, V::Float(bits)) => f64::from_bits(*bits).is_finite(),
        (P::Floats32, V::Float(bits)) => {
            let x = f64::from_bits(*bits);
            #[allow(clippy::cast_possible_truncation)]
            let narrow = x as f32;
            x.is_finite() && f64::from(narrow).to_bits() == *bits
        }
        (P::FloatRange(low, high, _), V::Float(bits)) => {
            let x = f64::from_bits(*bits);
            *low <= x && x <= *high
        }
        (P::Chars(alphabet), V::Char(c)) => ALPHABETS[*alphabet].contains(*c),
        (P::CharRange(low, high), V::Char(c)) => (low..=high).contains(&c),
        (P::Strings(alphabet), V::Str(text)) => {
            text.chars().count() <= 100 && in_alphabet(text, *alphabet)
        }
        (P::BoundedStrings(low, high, alphabet), V::Str(text)) => {
            (low..=high).contains(&&text.chars().count())
                && in_alphabet(text, *alphabet)
        }
        (P::Const(x), V::Int(y)) => i128::from(*x) == *y,
        (P::OneOf(values), V::Int(y)) => {
            values.iter().any(|&x| i128::from(x) == *y)
        }
        (P::SubsetOf(values), V::List(chosen)) => {
            // A subsequence of the values, in their order.
            let mut rest = values.iter();
            chosen.iter().all(|x| rest.any(|&y| V::Int(y.into()) == *x))
        }
        (P::Vecs(inner) | P::VecDeques(inner), V::List(items)) => {
            items.len() <= 100 && all_in(inner, items)
        }
        (P::BoundedVecs(low, high, inner), V::List(items)) => {
            (low..=high).contains(&&items.len()) && all_in(inner, items)
        }
        (P::BoundedVecDeques(low, high, inner), V::List(items)) => {
            (low..=high).contains(&&items.len()) && all_in(inner, items)
        }
        (P::Arrays(inner), V::List(items)) => {
            items.len() == 3 && all_in(inner, items)
        }
        (P::Sets(inner, _), V::Set(items)) => {
            items.len() <= 100 && all_in(inner, items)
        }
        // At least `low` elements are drawn, but equal draws collapse, so
        // a non-empty lower bound only promises one.
        (P::BoundedSets(low, high, inner, _), V::Set(items)) => {
            (*low.min(&1)..=*high).contains(&items.len())
                && all_in(inner, items)
        }
        (P::Maps(keys, values, _), V::Map(entries)) => {
            entries.len() <= 100
                && entries
                    .iter()
                    .all(|(k, v)| member(keys, k) && member(values, v))
        }
        (P::BoundedMaps(low, high, keys, values, _), V::Map(entries)) => {
            (*low.min(&1)..=*high).contains(&entries.len())
                && entries
                    .iter()
                    .all(|(k, v)| member(keys, k) && member(values, v))
        }
        (P::Tuples(a, b), V::Tuple(items)) => {
            items.len() == 2 && member(a, &items[0]) && member(b, &items[1])
        }
        (P::Triples(a, b, c), V::Tuple(items)) => {
            items.len() == 3
                && member(a, &items[0])
                && member(b, &items[1])
                && member(c, &items[2])
        }
        (P::Choice3(a, b, c), _) => {
            member(a, value) || member(b, value) || member(c, value)
        }
        (P::Options(inner), V::Opt(x)) => {
            x.as_ref().is_none_or(|x| member(inner, x))
        }
        (P::Results(ok, _), V::Ok(x)) => member(ok, x),
        (P::Results(_, err), V::Err(x)) => member(err, x),
        (P::Boxes(inner) | P::Lazy(inner) | P::Unsized(inner), _) => {
            member(inner, value)
        }
        (P::Choice(a, b), _) => member(a, value) || member(b, value),
        // A branch of weight zero is never drawn.
        (P::Weighted(wa, a, wb, b), _) => {
            (*wa > 0 && member(a, value)) || (*wb > 0 && member(b, value))
        }
        (P::Filtered(predicate, inner), V::Int(x)) => {
            predicate.holds(*x) && member(inner, value)
        }
        (P::Mapped(function, inner), V::Int(y)) => function
            .inverse(*y)
            .is_some_and(|x| member(inner, &V::Int(x))),
        (P::Replicate(_, inner), V::List(items)) => {
            (items.len() as i128) < REPLICATE_MODULUS && all_in(inner, items)
        }
        (P::VecPush(items, item), V::List(values)) => {
            values.split_last().is_some_and(|(last, rest)| {
                member(item, last) && rest.len() <= 100 && all_in(items, rest)
            })
        }
        // The base map and set are unbounded ones over the same key or
        // item program, so the inserted entry is any of them.
        (P::MapInsert(k, v, _), V::Map(entries)) => {
            (1..=101).contains(&entries.len())
                && entries.iter().all(|(a, b)| member(k, a) && member(v, b))
        }
        (P::SetInsert(item, _), V::Set(items)) => {
            (1..=101).contains(&items.len()) && all_in(item, items)
        }
        (P::MapVec(items), V::List(values)) => {
            items.len() == values.len()
                && items.iter().zip(values).all(|(p, x)| member(p, x))
        }
        (P::MapMap(items, _), V::Map(entries)) => {
            entries.len() == items.len()
                && items.iter().enumerate().all(|(i, item)| {
                    entries
                        .iter()
                        .find(|(k, _)| *k == key(i))
                        .is_some_and(|(_, x)| member(item, x))
                })
        }
        // Equal draws collapse, so the set may be smaller than the number
        // of generators; every element came from one of them.
        (P::MapSet(items, _), V::Set(values)) => {
            (1..=items.len()).contains(&values.len())
                && values.iter().all(|x| items.iter().any(|p| member(p, x)))
        }
        (P::Interleave(programs), V::List(values)) => {
            interleaves(programs, values)
        }
        (
            P::Stateful {
                puts,
                modulus,
                max_steps,
            },
            V::Steps(steps),
        ) => runs_in(puts, *modulus, *max_steps, steps),
        _ => false,
    }
}

/// Generators of programs, as minigun-py's.
// The model's own items, all of which the program generators use.
#[allow(clippy::wildcard_imports)]
mod programs {
    use super::*;

    fn ordered<T: PartialOrd + Copy>(a: T, b: T) -> (T, T) {
        if b < a { (b, a) } else { (a, b) }
    }

    fn small_ints() -> Generator<i64> {
        int_range(-100, 100)
    }

    /// Range bounds: mostly small, sometimes anywhere in `i64`.
    fn bounds_i64() -> Generator<i64> {
        weighted_choice(vec![
            (3, small_ints()),
            (1, minigun::generate::ints::<i64>()),
        ])
    }

    /// Float bounds: drawn floats, and the extremes of `f64`.
    fn bounds_f64() -> Generator<f64> {
        weighted_choice(vec![
            (4, floats::<f64>()),
            (1, one_of(&[f64::MAX, -f64::MAX, f64::MIN_POSITIVE, -0.0])),
        ])
    }

    fn sized() -> Generator<usize> {
        int_range(0usize, 5)
    }

    // By value, as the generator constructors take their parts.
    #[allow(clippy::needless_pass_by_value)]
    fn boxed(program: Generator<Program>) -> Generator<Box<Program>> {
        program.map(Box::new)
    }

    /// Programs whose values are integers, filtered and mapped up to
    /// twice, so discards propagate through `filter` and `map`.
    pub fn ints() -> Generator<Program> {
        let base = choice(vec![
            one_of(&Width::ALL).map(P::Ints),
            tuples((bounds_i64(), bounds_i64())).map(|(a, b)| {
                let (low, high) = ordered(a, b);
                P::IntRange(low, high)
            }),
            tuples((
                minigun::generate::ints::<u8>(),
                minigun::generate::ints::<u8>(),
            ))
            .map(|(a, b)| {
                let (low, high) = ordered(a, b);
                P::IntRangeU8(low, high)
            }),
            tuples((
                minigun::generate::ints::<u8>(),
                minigun::generate::ints::<u8>(),
            ))
            .map(|(a, b)| {
                let (low, high) = ordered(a, b);
                P::NonzeroRangeU8(low, if high == 0 { 1 } else { high })
            }),
            tuples((bounds_i64(), bounds_i64())).map(|(a, b)| {
                let (low, high) = ordered(a, b);
                // The one range without a non-zero value is widened.
                P::NonzeroRange(
                    low,
                    if (low, high) == (0, 0) { 1 } else { high },
                )
            }),
            small_ints().map(P::Const),
            tuples((small_ints(), bounded_vecs(0, 4, small_ints()))).map(
                |(first, mut rest)| {
                    rest.insert(0, first);
                    P::OneOf(rest)
                },
            ),
        ]);
        let wrapped = |inner: Generator<Program>| {
            weighted_choice(vec![
                (4, inner.clone()),
                (
                    1,
                    tuples((one_of(&Predicate::ALL), boxed(inner.clone())))
                        .map(|(p, inner)| P::Filtered(p, inner)),
                ),
                (
                    1,
                    tuples((one_of(&Function::ALL), boxed(inner)))
                        .map(|(f, inner)| P::Mapped(f, inner)),
                ),
            ])
        };
        wrapped(wrapped(base))
    }

    fn alphabet() -> Generator<usize> {
        int_range(0, ALPHABETS.len() - 1)
    }

    /// Programs fit for set elements and map keys.
    pub fn hashable() -> Generator<Program> {
        let unicode = char_range('\0', char::MAX);
        let leaves = choice(vec![
            constant(P::Bools),
            alphabet().map(P::Chars),
            tuples((unicode.clone(), unicode)).map(|(a, b)| {
                let (low, high) = ordered(a, b);
                P::CharRange(low, high)
            }),
            alphabet().map(P::Strings),
            tuples((int_range(0usize, 8), int_range(0usize, 8), alphabet()))
                .map(|(a, b, alphabet)| {
                    let (low, high) = ordered(a, b);
                    P::BoundedStrings(low, high, alphabet)
                }),
            ints(),
            // Wide integers stay out of `ints()`: mapping could overflow.
            one_of(&[P::Ints128, P::IntsU128, P::Rngs]),
            int_range(0, INFERRED - 1).map(P::Inferred),
        ]);
        weighted_choice(vec![
            (4, leaves.clone()),
            (1, boxed(leaves.clone()).map(P::Options)),
            (
                1,
                tuples((boxed(leaves.clone()), boxed(leaves)))
                    .map(|(a, b)| P::Tuples(a, b)),
            ),
        ])
    }

    fn leaves() -> Generator<Program> {
        choice(vec![
            hashable(),
            one_of(&[P::Floats64, P::Floats32]),
            tuples((bounds_f64(), bounds_f64(), bools())).map(
                |(a, b, uniform)| {
                    let (low, high) = ordered(a, b);
                    P::FloatRange(low, high, uniform)
                },
            ),
            tuples((floats::<f32>(), floats::<f32>(), bools())).map(
                |(a, b, uniform)| {
                    let (low, high) = ordered(a, b);
                    P::FloatRange32(low, high, uniform)
                },
            ),
            bounded_vecs(0, 6, small_ints()).map(P::SubsetOf),
        ])
    }

    #[allow(clippy::too_many_lines)]
    fn nested(depth: u32) -> Generator<Program> {
        if depth == 0 {
            return leaves();
        }
        let sub = || boxed(nested(depth - 1));
        let keys = || boxed(hashable());
        let bounds = || tuples((sized(), sized())).map(|(a, b)| ordered(a, b));
        let weight = int_range(0u64, 3);
        weighted_choice(vec![
            (4, leaves()),
            (1, sub().map(P::Vecs)),
            (
                1,
                tuples((bounds(), sub())).map(|((low, high), inner)| {
                    P::BoundedVecs(low, high, inner)
                }),
            ),
            (1, sub().map(P::VecDeques)),
            (
                1,
                tuples((bounds(), sub())).map(|((low, high), inner)| {
                    P::BoundedVecDeques(low, high, inner)
                }),
            ),
            (
                1,
                tuples((sub(), sub(), sub()))
                    .map(|(a, b, c)| P::Triples(a, b, c)),
            ),
            (
                1,
                tuples((sub(), sub(), sub()))
                    .map(|(a, b, c)| P::Choice3(a, b, c)),
            ),
            (1, sub().map(P::Unsized)),
            (1, sub().map(P::Arrays)),
            (1, tuples((keys(), bools())).map(|(k, h)| P::Sets(k, h))),
            (
                1,
                tuples((bounds(), keys(), bools()))
                    .map(|((low, high), k, h)| P::BoundedSets(low, high, k, h)),
            ),
            (
                1,
                tuples((keys(), sub(), bools()))
                    .map(|(k, v, h)| P::Maps(k, v, h)),
            ),
            (
                1,
                tuples((bounds(), keys(), sub(), bools())).map(
                    |((low, high), k, v, h)| P::BoundedMaps(low, high, k, v, h),
                ),
            ),
            (1, tuples((sub(), sub())).map(|(a, b)| P::Tuples(a, b))),
            (1, sub().map(P::Options)),
            (1, tuples((sub(), sub())).map(|(a, b)| P::Results(a, b))),
            (1, sub().map(P::Boxes)),
            (1, tuples((sub(), sub())).map(|(a, b)| P::Choice(a, b))),
            (
                1,
                // One weight may be zero, never both.
                tuples((weight.clone(), sub(), weight, sub())).map(
                    |(wa, a, wb, b)| {
                        P::Weighted(wa, a, if wa == 0 { wb + 1 } else { wb }, b)
                    },
                ),
            ),
            (
                1,
                tuples((boxed(ints()), sub()))
                    .map(|(count, inner)| P::Replicate(count, inner)),
            ),
            (1, tuples((sub(), sub())).map(|(a, b)| P::VecPush(a, b))),
            (
                1,
                tuples((keys(), sub(), bools()))
                    .map(|(k, v, h)| P::MapInsert(k, v, h)),
            ),
            (
                1,
                tuples((keys(), bools())).map(|(k, h)| P::SetInsert(k, h)),
            ),
            (1, bounded_vecs(1, 3, ints()).map(P::MapVec)),
            (
                1,
                tuples((bounded_vecs(0, 3, nested(depth - 1)), bools()))
                    .map(|(items, h)| P::MapMap(items, h)),
            ),
            (
                1,
                tuples((bounded_vecs(1, 3, hashable()), bools()))
                    .map(|(items, h)| P::MapSet(items, h)),
            ),
            (
                1,
                bounded_vecs(
                    0,
                    3,
                    tuples((
                        int_range(0usize, 3),
                        int_range(0usize, 3),
                        nested(depth - 1),
                    )),
                )
                .map(|steps| {
                    P::Interleave(
                        steps
                            .into_iter()
                            .map(|(a, b, inner)| {
                                let (low, high) = ordered(a, b);
                                (low, high, inner)
                            })
                            .collect(),
                    )
                }),
            ),
            (1, sub().map(P::Lazy)),
            (
                1,
                tuples((
                    bounded_vecs(1, 3, nested(depth - 1)),
                    int_range(2usize, 4),
                    int_range(0usize, 8),
                ))
                .map(|(puts, modulus, max_steps)| {
                    P::Stateful {
                        puts,
                        modulus,
                        max_steps,
                    }
                }),
            ),
        ])
    }

    /// Generator programs of bounded nesting depth.
    pub fn all() -> Generator<Program> {
        nested(2)
    }
}

pub use programs::all as programs;

/// The heads of the first `limit` nodes of a shrink tree in
/// breadth-first order, the root first.
pub fn breadth_first<T: 'static>(
    dissection: Dissection<T>,
    limit: usize,
) -> Vec<T> {
    let mut frontier = std::collections::VecDeque::from([dissection]);
    let mut heads = Vec::new();
    while let Some(node) = frontier.pop_front() {
        if heads.len() >= limit {
            break;
        }
        for child in &node.shrinks {
            if frontier.len() + heads.len() + 1 >= limit {
                break;
            }
            frontier.push_back(child);
        }
        heads.push(node.head);
    }
    heads
}

/// The steps taken following first children to a leaf, or `limit` when
/// the descent does not end within `limit` steps.
fn greedy_descent<T: 'static>(
    dissection: Dissection<T>,
    limit: usize,
) -> usize {
    let mut node = dissection;
    for steps in 0..limit {
        match node.shrinks.iter().next() {
            Some(child) => node = child,
            None => return steps,
        }
    }
    limit
}

/// Cardinalities equal up to rounding: float products depend on the
/// order of multiplication.
fn same(x: Cardinality, y: Cardinality) -> bool {
    x.is_finite() == y.is_finite()
        && (!x.is_finite()
            || (x.size() - y.size()).abs()
                <= 1e-9 * x.size().abs().max(y.size().abs()))
}

#[prop(
    "drawn values lie in the program's domain",
    program = programs(),
    seed = seeds()
)]
fn draws_in_domain(program: Program, seed: u64) -> bool {
    interpret(&program)
        .sample(&mut Rng::seed(seed))
        .is_none_or(|drawn| member(&program, &drawn.head))
}

#[prop(
    "every shrink tree node lies in the program's domain",
    program = programs(),
    seed = seeds()
)]
fn shrinks_in_domain(program: Program, seed: u64) -> bool {
    interpret(&program)
        .sample(&mut Rng::seed(seed))
        .is_none_or(|drawn| {
            breadth_first(drawn, 30)
                .iter()
                .all(|value| member(&program, value))
        })
}

#[prop(
    "sampling is a function of the random source",
    program = programs(),
    seed = seeds()
)]
fn sampling_deterministic(program: Program, seed: u64) -> bool {
    let generator = interpret(&program);
    let first = generator.sample(&mut Rng::seed(seed));
    let second = generator.sample(&mut Rng::seed(seed));
    match (first, second) {
        (None, None) => true,
        (Some(first), Some(second)) => {
            breadth_first(first, 10) == breadth_first(second, 10)
        }
        _ => false,
    }
}

#[prop(
    "a finite cardinality bounds the number of distinct values",
    program = programs(),
    seed = seeds()
)]
fn cardinality_bounds_values(program: Program, seed: u64) -> bool {
    let generator = interpret(&program);
    let cardinality = generator.cardinality();
    if !cardinality.is_finite() || cardinality.size() > 64.0 {
        return true;
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let size = cardinality.size() as usize;
    let mut rng = Rng::seed(seed);
    let distinct: BTreeSet<Value> = (0..4 * size + 8)
        .filter_map(|_| generator.sample(&mut rng))
        .map(|drawn| drawn.head)
        .collect();
    distinct.len() <= size
}

#[prop(
    "greedy shrinking terminates",
    program = programs(),
    seed = seeds()
)]
fn greedy_terminates(program: Program, seed: u64) -> bool {
    interpret(&program)
        .sample(&mut Rng::seed(seed))
        .is_none_or(|drawn| greedy_descent(drawn, 5000) < 5000)
}

#[prop(
    "cardinality is monotone under wrapping in a vector",
    program = programs()
)]
fn cardinality_vec_monotone(program: Program) -> bool {
    let inner = interpret(&program).cardinality();
    let outer = interpret(&P::Vecs(Box::new(program))).cardinality();
    outer.size() >= inner.size()
}

#[prop(
    "cardinality of tuples multiplies and of choice adds",
    left = programs(),
    right = programs()
)]
fn cardinality_tuples_choice(left: Program, right: Program) -> bool {
    let l = interpret(&left).cardinality();
    let r = interpret(&right).cardinality();
    let (a, b) = (Box::new(left), Box::new(right));
    same(
        interpret(&P::Tuples(a.clone(), b.clone())).cardinality(),
        l * r,
    ) && same(interpret(&P::Choice(a.clone(), b)).cardinality(), l + r)
        && same(
            interpret(&P::Options(a)).cardinality(),
            l + Cardinality::ONE,
        )
}

#[prop(
    "examples draw values of the domain, a shorter list a prefix",
    program = programs(),
    n = int_range(0usize, 20),
    m = int_range(0usize, 20),
    seed = seeds()
)]
fn examples_in_domain(program: Program, n: usize, m: usize, seed: u64) -> bool {
    let generator = interpret(&program);
    let (shorter, longer) = (n.min(m), n.max(m));
    // examples gives up past ten draws per value; a generator
    // that discards nearly everything is skipped.
    let feasible = |count: usize| {
        let mut rng = Rng::seed(seed);
        (0..EXAMPLE_DRAWS_PER_VALUE * count)
            .filter(|_| generator.sample(&mut rng).is_some())
            .count()
            >= count
    };
    minigun::assume(feasible(longer) && feasible(shorter));
    let values = examples(&generator, longer, seed);
    let prefix = examples(&generator, shorter, seed);
    values.len() == longer
        && values.iter().all(|value| member(&program, value))
        && prefix[..] == values[..shorter]
}

pub fn spec() -> Spec {
    conj![
        draws_in_domain(),
        shrinks_in_domain(),
        sampling_deterministic(),
        cardinality_bounds_values(),
        greedy_terminates(),
        cardinality_vec_monotone(),
        cardinality_tuples_choice(),
        examples_in_domain(),
    ]
}
