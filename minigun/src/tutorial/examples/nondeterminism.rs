//! Nondeterminism: replicas that converge under any delivery order.

use std::collections::{BTreeMap, VecDeque};

use minigun::generate::{
    Generator, choice, int_range, interleave, one_of, tuples, vecs,
};
use minigun::{Spec, prop};

/// The number of replicas in the simulated network.
pub const NODES: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Message {
    time: u64,
    sender: usize,
    value: u64,
}

/// A last-writer-wins register: of all writes it has seen, a replica
/// holds the one with the latest time.
#[derive(Clone, Debug)]
pub struct Replica {
    node: usize,
    stamp: Option<(u64, usize)>,
    value: Option<u64>,
}

/// How a replica takes in a write, its own or another node's.
pub type Receive = fn(&mut Replica, Message);

impl Replica {
    fn new(node: usize) -> Replica {
        Replica {
            node,
            stamp: None,
            value: None,
        }
    }

    fn write(&mut self, receive: Receive, value: u64, time: u64) -> Message {
        let message = Message {
            time,
            sender: self.node,
            value,
        };
        receive(self, message);
        message
    }
}

/// The writing node breaks ties between writes at the same time.
pub fn receive(replica: &mut Replica, message: Message) {
    let stamp = Some((message.time, message.sender));
    if stamp > replica.stamp {
        replica.stamp = stamp;
        replica.value = Some(message.value);
    }
}

/// Compares times only, so of two writes at the same time the one that
/// arrives last wins.
pub fn racy_receive(replica: &mut Replica, message: Message) {
    if replica.stamp.is_none_or(|(time, _)| message.time >= time) {
        replica.stamp = Some((message.time, message.sender));
        replica.value = Some(message.value);
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Event {
    Write { node: usize, value: u64, time: u64 },
    Receive { node: usize, sender: usize },
}

/// Run events against replicas joined by first-in first-out channels,
/// then deliver every message still in flight; the replicas' values.
pub fn simulate(receive: Receive, events: &[Event]) -> Vec<Option<u64>> {
    let mut replicas: Vec<Replica> = (0..NODES).map(Replica::new).collect();
    let mut channels: BTreeMap<(usize, usize), VecDeque<Message>> = (0..NODES)
        .flat_map(|sender| (0..NODES).map(move |receiver| (sender, receiver)))
        .filter(|(sender, receiver)| sender != receiver)
        .map(|link| (link, VecDeque::new()))
        .collect();
    for event in events {
        match *event {
            Event::Write { node, value, time } => {
                let message = replicas[node].write(receive, value, time);
                for receiver in (0..NODES).filter(|&receiver| receiver != node)
                {
                    channels
                        .get_mut(&(node, receiver))
                        .expect("a channel joins every two nodes")
                        .push_back(message);
                }
            }
            Event::Receive { node, sender } => {
                // Receiving from an empty channel is waiting: nothing yet.
                let channel = channels
                    .get_mut(&(sender, node))
                    .expect("a channel joins every two nodes");
                if let Some(message) = channel.pop_front() {
                    receive(&mut replicas[node], message);
                }
            }
        }
    }
    for (&(_, receiver), channel) in &mut channels {
        while let Some(message) = channel.pop_front() {
            receive(&mut replicas[receiver], message);
        }
    }
    replicas.iter().map(|replica| replica.value).collect()
}

/// What one node does: write values at times on a coarse clock, and
/// receive from the others.
fn node_events(node: usize) -> Generator<Vec<Event>> {
    let senders: Vec<usize> =
        (0..NODES).filter(|&sender| sender != node).collect();
    let write = tuples((int_range(0, 100), int_range(0, 9)))
        .map(move |(value, time)| Event::Write { node, value, time });
    let receive =
        one_of(&senders).map(move |sender| Event::Receive { node, sender });
    vecs(choice(vec![write, receive]))
}

pub fn schedules() -> Generator<Vec<Event>> {
    interleave((0..NODES).map(node_events).collect())
}

pub fn converges(desc: &str, receive: Receive) -> Spec {
    prop(desc, schedules(), move |events: Vec<Event>| {
        let values = simulate(receive, &events);
        values.iter().all(|value| *value == values[0])
    })
    .into()
}

pub fn spec() -> Spec {
    converges("replicas converge under any delivery order", receive)
}

fn main() {
    minigun::check(spec());
}
