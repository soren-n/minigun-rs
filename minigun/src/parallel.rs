//! Thread-parallel evaluation of a run's properties.
//!
//! A run's properties are evaluated by `jobs` worker threads, named
//! `minigun worker 1` and on, each evaluating one property at a time. A
//! worker builds a module's specification itself, by calling the module's
//! `spec()` the first time it evaluates one of its properties, since
//! generators are `Rc`-based and never cross threads; only a property's
//! [`Outcome`] and the counterexample it announces come back. That first
//! build counts against the time of the property it is built for. A property
//! draws only from the run seed and its description, so neither its
//! worker nor the number of jobs changes what it draws.
//!
//! Outcomes are reported in the order a sequential run reports them: the
//! property at the head of that order is reported live, as it starts,
//! finds a counterexample and ends; the others when their turn comes.

use std::collections::BTreeMap;
use std::panic::{self, AssertUnwindSafe};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use crate::search::CounterExample;
use crate::specify::{self, Allowance, Outcome, Recorded, Spec};

/// A property to evaluate: its module, by index, the function that
/// builds the module's specification, its description, whether it is
/// negated there, and the recorded draws it replays first.
#[derive(Clone)]
pub(crate) struct Entry {
    pub(crate) module: usize,
    pub(crate) build: fn() -> Spec,
    pub(crate) desc: String,
    pub(crate) negated: bool,
    pub(crate) recorded: Vec<Recorded>,
}

/// What [`evaluate`] reports, in sequential order, by index of entry.
pub(crate) trait Sink {
    /// The entry is the head of the order: it started, or started before
    /// the entries ahead of it ended.
    fn start(&mut self, entry: usize);
    /// The entry found a counterexample, about to be shrunk.
    fn found(&mut self, entry: usize, example: &CounterExample);
    /// The entry's outcome.
    fn outcome(&mut self, entry: usize, outcome: Outcome);
}

/// A property sent to a worker, by index of entry.
struct Task {
    index: usize,
    entry: Entry,
    allowance: Allowance,
}

/// What a worker sends back: a counterexample found, or an outcome and
/// the worker, now idle.
enum Event {
    Found(usize, CounterExample),
    Done(usize, usize, Outcome),
}

/// The outcome of a property whose worker failed outside its law: its
/// module's `spec()` panicked or does not have the property.
fn failed(entry: &Entry, why: &str) -> Outcome {
    Outcome {
        desc: entry.desc.clone(),
        negated: entry.negated,
        holds: false,
        duration: Duration::ZERO,
        attempts: 0,
        discards: 0,
        counter_example: None,
        error: Some(format!(
            "Property \"{}\" could not be evaluated: {why}",
            entry.desc
        )),
        labels: BTreeMap::new(),
        coverage: Vec::new(),
        replayed: 0,
        stale: Vec::new(),
    }
}

/// The text of a panic's payload.
fn panic_text(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(ToString::to_string)
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "Box<dyn Any>".to_string())
}

/// Evaluate `task` on the current thread, with its module's specification
/// as built here, sending what it finds.
fn run_task(
    seed: u64,
    task: &Task,
    spec: &Result<Spec, String>,
    events: &mpsc::Sender<Event>,
) -> Outcome {
    let entry = &task.entry;
    let spec = match spec {
        Ok(spec) => spec,
        Err(message) => {
            let why = format!("its module's spec() panicked: {message}");
            return failed(entry, &why);
        }
    };
    let Some(prop) = specify::collect(spec)
        .into_iter()
        .find(|prop| prop.desc() == entry.desc)
    else {
        return failed(entry, "its module's spec() does not have it");
    };
    let mut on_found = |example: &CounterExample| {
        // The receiver outlives every worker.
        let _ = events.send(Event::Found(task.index, example.clone()));
    };
    let outcome = panic::catch_unwind(AssertUnwindSafe(|| {
        specify::evaluate_recorded(
            seed,
            prop,
            entry.negated,
            &task.allowance,
            Some(&mut on_found),
            &entry.recorded,
        )
    }));
    outcome.unwrap_or_else(|payload| {
        let why =
            format!("it panicked outside its law: {}", panic_text(&*payload));
        failed(entry, &why)
    })
}

/// A worker: evaluate the tasks it is sent, building each module's
/// specification once, until its tasks end.
fn work(
    seed: u64,
    worker: usize,
    tasks: &mpsc::Receiver<Task>,
    events: &mpsc::Sender<Event>,
) {
    let mut built: BTreeMap<usize, Result<Spec, String>> = BTreeMap::new();
    while let Ok(task) = tasks.recv() {
        let spec = built.entry(task.entry.module).or_insert_with(|| {
            panic::catch_unwind(task.entry.build)
                .map_err(|payload| panic_text(&*payload))
        });
        let outcome = run_task(seed, &task, spec, events);
        let _ = events.send(Event::Done(task.index, worker, outcome));
    }
}

/// Evaluate `entries` on `jobs` worker threads, each with the allowance
/// `allowance` gives as it starts; `finished` is told when a property's
/// worker is done with it. `sink` sees every entry in order.
///
/// # Panics
///
/// When `jobs` is zero, or a worker cannot be spawned.
pub(crate) fn evaluate(
    seed: u64,
    entries: &[Entry],
    jobs: usize,
    allowance: &mut dyn FnMut(&str) -> Allowance,
    finished: &mut dyn FnMut(&str),
    sink: &mut dyn Sink,
) {
    assert!(jobs >= 1, "parallel evaluation needs a job, got jobs = 0");
    let count = entries.len();
    let (sender, events) = mpsc::channel();
    let mut workers = Vec::new();
    let mut idle = Vec::new();
    for worker in 0..jobs.min(count) {
        let (tasks, receiver) = mpsc::channel();
        let sender = sender.clone();
        let thread = thread::Builder::new()
            .name(format!("minigun worker {}", worker + 1))
            .spawn(move || work(seed, worker, &receiver, &sender))
            .unwrap_or_else(|error| {
                panic!("cannot spawn a minigun worker: {error}")
            });
        workers.push((tasks, thread));
        idle.push(worker);
    }
    // The workers are taken in order, the first first. Only workers send
    // events, so a worker that ended without its outcome is an error, not
    // a wait forever.
    idle.reverse();
    drop(sender);
    let mut outcomes: Vec<Option<Outcome>> = vec![None; count];
    let mut found: Vec<Option<CounterExample>> = vec![None; count];
    let (mut next, mut head) = (0, 0);
    let mut head_started = false;
    while head < count {
        // The head starts before it is sent, so its progress line is shown
        // even when its law aborts the process at once.
        if !head_started {
            sink.start(head);
            head_started = true;
        }
        while next < count {
            let Some(worker) = idle.pop() else {
                break;
            };
            let entry = entries[next].clone();
            let task = Task {
                index: next,
                allowance: allowance(&entry.desc),
                entry,
            };
            workers[worker]
                .0
                .send(task)
                .expect("a worker takes tasks until they end");
            next += 1;
        }
        // Report from the head of the order as far as the outcomes reach.
        while head < count {
            if !head_started {
                sink.start(head);
                head_started = true;
            }
            if let Some(example) = found[head].take() {
                sink.found(head, &example);
            }
            let Some(outcome) = outcomes[head].take() else {
                break;
            };
            sink.outcome(head, outcome);
            head += 1;
            head_started = false;
        }
        if head == count {
            break;
        }
        match events.recv().expect("a worker sends each outcome") {
            Event::Found(index, example) => found[index] = Some(example),
            Event::Done(index, worker, outcome) => {
                finished(&entries[index].desc);
                outcomes[index] = Some(outcome);
                idle.push(worker);
            }
        }
    }
    for (tasks, thread) in workers {
        drop(tasks);
        // A worker panics only outside every catch, with its message
        // already printed; its properties were all reported.
        let _ = thread.join();
    }
}

#[cfg(test)]
mod tests {
    use super::{Entry, Sink, evaluate};
    use crate::generate::int_range;
    use crate::search::CounterExample;
    use crate::specify::{Allowance, Outcome, Spec};

    fn spec() -> Spec {
        crate::conj![
            crate::prop("holds", int_range(0, 9), |_: i32| true).attempts(20),
            crate::prop("fails", int_range(0, 99), |x: i32| x < 50)
                .attempts(200),
            crate::prop("thread name", int_range(0, 9), |_: i32| {
                std::thread::current()
                    .name()
                    .is_some_and(|name| name.starts_with("minigun worker "))
            })
            .attempts(5),
        ]
    }

    fn broken() -> Spec {
        panic!("no spec")
    }

    /// What a sink saw, in order.
    #[derive(Default)]
    struct Log(Vec<String>, Vec<Outcome>);

    impl Sink for Log {
        fn start(&mut self, entry: usize) {
            self.0.push(format!("start {entry}"));
        }
        fn found(&mut self, entry: usize, _: &CounterExample) {
            self.0.push(format!("found {entry}"));
        }
        fn outcome(&mut self, entry: usize, outcome: Outcome) {
            self.0.push(format!("outcome {entry}"));
            self.1.push(outcome);
        }
    }

    fn entries() -> Vec<Entry> {
        ["holds", "fails", "thread name"]
            .into_iter()
            .map(|desc| Entry {
                recorded: Vec::new(),
                module: 0,
                build: spec,
                desc: desc.into(),
                negated: false,
            })
            .collect()
    }

    fn run(jobs: usize, entries: &[Entry]) -> Log {
        let mut log = Log::default();
        let mut started = Vec::new();
        let mut done = Vec::new();
        evaluate(
            7,
            entries,
            jobs,
            &mut |desc| {
                started.push(desc.to_string());
                Allowance {
                    max_attempts: 1000,
                    deadline: None,
                    shrink_deadline: None,
                }
            },
            &mut |desc| done.push(desc.to_string()),
            &mut log,
        );
        started.sort();
        done.sort();
        assert_eq!(started, done);
        log
    }

    #[test]
    fn outcomes_do_not_depend_on_the_number_of_jobs() {
        let one = run(1, &entries());
        let four = run(4, &entries());
        let expected = [
            "start 0",
            "outcome 0",
            "start 1",
            "found 1",
            "outcome 1",
            "start 2",
            "outcome 2",
        ];
        assert_eq!(one.0, expected);
        assert_eq!(four.0, expected);
        let timeless = |log: Log| -> Vec<Outcome> {
            log.1
                .into_iter()
                .map(|outcome| Outcome {
                    duration: std::time::Duration::ZERO,
                    ..outcome
                })
                .collect()
        };
        let one = timeless(one);
        assert_eq!(one, timeless(four));
        assert!(one[0].holds && !one[1].holds && one[2].holds);
    }

    static LATE_RAN: std::sync::atomic::AtomicBool =
        std::sync::atomic::AtomicBool::new(false);
    static HEAD_SLEPT: std::sync::atomic::AtomicBool =
        std::sync::atomic::AtomicBool::new(false);

    /// A head that ends only after the property behind it has failed, so
    /// its counterexample and outcome arrive before the head's.
    fn late() -> Spec {
        use std::sync::atomic::Ordering;
        crate::conj![
            crate::prop("slow head", int_range(0, 9), |_: i32| {
                let waited = std::time::Instant::now();
                while !LATE_RAN.load(Ordering::SeqCst)
                    && waited.elapsed().as_secs() < 5
                {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                // Once, for the failure's outcome to arrive first.
                if !HEAD_SLEPT.swap(true, Ordering::SeqCst) {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                true
            })
            .attempts(1),
            crate::prop("quick failure", int_range(0, 99), |x: i32| {
                LATE_RAN.store(true, Ordering::SeqCst);
                x < 50
            })
            .attempts(200),
        ]
    }

    #[test]
    fn what_arrives_before_its_turn_is_reported_in_order() {
        let entries: Vec<Entry> = ["slow head", "quick failure"]
            .into_iter()
            .map(|desc| Entry {
                recorded: Vec::new(),
                module: 0,
                build: late,
                desc: desc.into(),
                negated: false,
            })
            .collect();
        let log = run(2, &entries);
        assert_eq!(
            log.0,
            ["start 0", "outcome 0", "start 1", "found 1", "outcome 1"]
        );
    }

    #[test]
    fn more_jobs_than_properties_pair_every_allowance() {
        let log = run(8, &entries());
        assert_eq!(log.1.len(), 3);
    }

    #[test]
    fn a_property_that_cannot_be_built_fails() {
        let mut entries = entries();
        entries[0].module = 1;
        entries[0].build = broken;
        entries[2].desc = "gone".into();
        let log = run(2, &entries);
        let errors: Vec<Option<&str>> = log
            .1
            .iter()
            .map(|outcome| outcome.error.as_deref())
            .collect();
        assert_eq!(
            errors[0],
            Some(
                "Property \"holds\" could not be evaluated: its module's \
                 spec() panicked: no spec"
            )
        );
        assert_eq!(
            errors[2],
            Some(
                "Property \"gone\" could not be evaluated: its module's \
                 spec() does not have it"
            )
        );
        assert!(log.1[1].counter_example.is_some());
    }
}
