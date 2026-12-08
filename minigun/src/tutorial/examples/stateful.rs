//! Stateful testing: a key-value store against a map model.

use std::collections::BTreeMap;

use minigun::generate::{Generator, constant, int_range, one_of, tuples};
use minigun::stateful::{
    Machine, Program, command, command_in, machine, programs,
};
use minigun::{Spec, prop};

/// A key-value store that keeps a count of its entries; a leaky one
/// forgets to count down when a key is deleted.
#[derive(Default)]
pub struct Store {
    entries: BTreeMap<String, i32>,
    count: usize,
    leaky: bool,
}

impl Store {
    pub fn leaky() -> Store {
        Store {
            leaky: true,
            ..Store::default()
        }
    }

    fn put(&mut self, key: &str, value: i32) {
        if self.entries.insert(key.to_string(), value).is_none() {
            self.count += 1;
        }
    }

    fn get(&self, key: &str) -> Option<i32> {
        self.entries.get(key).copied()
    }

    fn delete(&mut self, key: &str) {
        self.entries.remove(key).expect("a key the store holds");
        if !self.leaky {
            self.count -= 1;
        }
    }

    fn size(&self) -> usize {
        self.count
    }
}

// The model is a map that is never changed in place: each next state is
// a new map.
pub type Model = BTreeMap<String, i32>;

fn keys() -> Generator<String> {
    one_of(&["a", "b", "c"].map(String::from))
}

pub fn store() -> Machine<Model, Store> {
    machine(Model::new())
        .command(
            command(
                "put",
                tuples((keys(), int_range(0, 9))),
                |store: &mut Store, (key, value)| store.put(key, *value),
            )
            .next_state(|model: &Model, (key, value)| {
                let mut next = model.clone();
                next.insert(key.clone(), *value);
                next
            }),
        )
        .command(
            command("get", keys(), |store: &mut Store, key| store.get(key))
                .postcondition(|model: &Model, key, result| {
                    *result == model.get(key).copied()
                }),
        )
        .command(
            // Only keys the model holds; none to delete in an empty store.
            command_in(
                "delete",
                |model: &Model| {
                    let held: Vec<String> = model.keys().cloned().collect();
                    (!held.is_empty()).then(|| one_of(&held))
                },
                |store: &mut Store, key| store.delete(key),
            )
            .precondition(|model: &Model, key| model.contains_key(key))
            .next_state(|model: &Model, key| {
                let mut next = model.clone();
                next.remove(key);
                next
            }),
        )
        .command(
            command("size", constant(()), |store: &mut Store, ()| store.size())
                .postcondition(|model: &Model, (), result| {
                    *result == model.len()
                }),
        )
}

pub fn behaves(desc: &str, make: fn() -> Store) -> Spec {
    prop(
        desc,
        programs(&store(), 30),
        move |program: Program<Model, Store>| program.run(&mut make()),
    )
    .into()
}

pub fn spec() -> Spec {
    behaves("the store behaves like a map", Store::default)
}

fn main() {
    minigun::check(spec());
}
