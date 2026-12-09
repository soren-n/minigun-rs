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
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;

use crate::fixture;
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
    /// Tail-capped `stdout`/`stderr` captured from a failing worker process,
    /// delivered immediately before [`outcome`](Sink::outcome).
    fn captured_output(&mut self, _entry: usize, _output: String) {}
    /// The entry's outcome.
    fn outcome(&mut self, entry: usize, outcome: Outcome);
}

/// A property sent to a worker, by index of entry.
struct Task {
    index: usize,
    entry: Entry,
    allowance: Allowance,
}

/// What a worker sends back to [`dispatch`]: a counterexample found, or a
/// completed task's outcome, optional captured output, temporary fixture paths,
/// and caller-specific metadata `D`.
pub(crate) enum PoolEvent<D> {
    Found(usize, CounterExample),
    Done {
        index: usize,
        worker: usize,
        outcome: Box<Outcome>,
        captured: Option<String>,
        paths: Vec<PathBuf>,
        extra: D,
    },
}

/// Configuration for [`dispatch`].
pub(crate) struct PoolConfig<'a> {
    pub(crate) count: usize,
    pub(crate) jobs: usize,
    pub(crate) thread_prefix: &'a str,
    pub(crate) cancelled: Option<Arc<AtomicBool>>,
}

/// Joins every worker thread and adopts any unread temporary fixture paths
/// from the event channel on exit or unwind, so no worker outlives
/// [`dispatch`] and no temporary path is leaked or removed while a worker
/// still runs.
struct Pool<T, D> {
    cancelled: Option<Arc<AtomicBool>>,
    workers: Vec<(mpsc::Sender<T>, thread::JoinHandle<()>)>,
    events: mpsc::Receiver<PoolEvent<D>>,
}

impl<T, D> Drop for Pool<T, D> {
    fn drop(&mut self) {
        if let Some(cancelled) = &self.cancelled {
            cancelled.store(true, Ordering::Relaxed);
        }
        // Drop all task senders first so idle workers leave their loop,
        // then join every thread before draining any remaining Done
        // events (all Sender clones are gone once every worker exits).
        let handles: Vec<_> = self
            .workers
            .drain(..)
            .map(|(_tasks, thread)| thread)
            .collect();
        for thread in handles {
            // A worker panics only outside every catch, with its message
            // already printed; its properties were all reported.
            let _ = thread.join();
        }
        for event in self.events.try_iter() {
            if let PoolEvent::Done { paths, .. } = event {
                fixture::adopt(paths);
            }
        }
    }
}

/// Drive `config.count` indexed tasks across up to `config.jobs` worker
/// threads, reporting `start`, `found`, `captured_output`, and `outcome` to
/// `sink` in strict index order while adopting every returned temporary fixture
/// path into the caller's [`fixture::scope`] even on unwind.
///
/// # Panics
///
/// When `config.jobs` is zero, or a worker thread cannot be spawned.
pub(crate) fn dispatch<T, D>(
    config: &PoolConfig<'_>,
    mut spawn_worker: impl FnMut(
        usize,
        mpsc::Receiver<T>,
        mpsc::Sender<PoolEvent<D>>,
    ) -> thread::JoinHandle<()>,
    mut make_task: impl FnMut(usize) -> T,
    mut on_done: impl FnMut(usize, D),
    sink: &mut dyn Sink,
) {
    assert!(
        config.jobs >= 1,
        "{} evaluation needs a job, got jobs = 0",
        config.thread_prefix
    );
    let count = config.count;
    if count == 0 {
        return;
    }
    let (sender, events) = mpsc::channel();
    let mut pool = Pool {
        cancelled: config.cancelled.clone(),
        workers: Vec::new(),
        events,
    };
    let mut idle = Vec::new();
    for worker in 0..config.jobs.min(count) {
        let (tasks, receiver) = mpsc::channel();
        let thread = spawn_worker(worker, receiver, sender.clone());
        pool.workers.push((tasks, thread));
        idle.push(worker);
    }
    // The workers are taken in order, the first first. Only workers send
    // events, so a worker that ended without its outcome is an error, not
    // a wait forever.
    idle.reverse();
    drop(sender);

    let mut outcomes: Vec<Option<(Outcome, Option<String>)>> =
        vec![None; count];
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
            let task = make_task(next);
            pool.workers[worker]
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
            let Some((outcome, captured)) = outcomes[head].take() else {
                break;
            };
            if let Some(output) = captured {
                sink.captured_output(head, output);
            }
            sink.outcome(head, outcome);
            head += 1;
            head_started = false;
        }
        if head == count {
            break;
        }
        match pool.events.recv().expect("a worker sends each outcome") {
            PoolEvent::Found(index, example) => found[index] = Some(example),
            PoolEvent::Done {
                index,
                worker,
                outcome,
                captured,
                paths,
                extra,
            } => {
                fixture::adopt(paths);
                on_done(index, extra);
                outcomes[index] = Some((*outcome, captured));
                idle.push(worker);
            }
        }
    }
    drop(pool);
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

/// Evaluate `task` on the current thread, with its module's specification
/// as built here, sending what it finds.
fn run_task(
    seed: u64,
    task: &Task,
    spec: &Result<Spec, String>,
    events: &mpsc::Sender<PoolEvent<()>>,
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
        let _ = events.send(PoolEvent::Found(task.index, example.clone()));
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
        let why = format!(
            "it panicked outside its law: {}",
            crate::search::payload_message(&*payload)
        );
        failed(entry, &why)
    })
}

/// A worker: evaluate the tasks it is sent, building each module's
/// specification once, until its tasks end. Temporary fixture paths created
/// while building a module or evaluating a task are detached after each task
/// and handed back to the run's scope.
fn work(
    seed: u64,
    worker: usize,
    root: &Path,
    tasks: &mpsc::Receiver<Task>,
    events: &mpsc::Sender<PoolEvent<()>>,
) {
    fixture::with_root(root, || {
        fixture::scope(|| {
            let mut built: BTreeMap<usize, Result<Spec, String>> =
                BTreeMap::new();
            while let Ok(task) = tasks.recv() {
                let spec =
                    built.entry(task.entry.module).or_insert_with(|| {
                        panic::catch_unwind(task.entry.build).map_err(
                            |payload| crate::search::payload_message(&*payload),
                        )
                    });
                let outcome = run_task(seed, &task, spec, events);
                let paths = fixture::detach();
                if let Err(mpsc::SendError(PoolEvent::Done { paths, .. })) =
                    events.send(PoolEvent::Done {
                        index: task.index,
                        worker,
                        outcome: Box::new(outcome),
                        captured: None,
                        paths,
                        extra: (),
                    })
                {
                    // The main thread dropped its receiver (e.g. unwinding);
                    // hand the paths back to this worker's own scope.
                    fixture::adopt(paths);
                    break;
                }
            }
        });
    });
}

/// Evaluate `entries` on `jobs` worker threads, each with the allowance
/// `allowance` gives as it starts; `finished` is told when a property's
/// worker is done with it. `sink` sees every entry in order.
///
/// Workers inherit the caller's [`fixture::root()`] and hand their temporary
/// fixture paths back to the caller's innermost [`fixture::scope`] (callers
/// that expect automatic cleanup must hold one).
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
    let root = fixture::root();
    dispatch(
        &PoolConfig {
            count: entries.len(),
            jobs,
            thread_prefix: "minigun worker",
            cancelled: None,
        },
        |worker, receiver, sender| {
            let root = root.clone();
            thread::Builder::new()
                .name(format!("minigun worker {}", worker + 1))
                .spawn(move || work(seed, worker, &root, &receiver, &sender))
                .unwrap_or_else(|error| {
                    panic!("cannot spawn a minigun worker: {error}")
                })
        },
        |index| {
            let entry = entries[index].clone();
            Task {
                index,
                allowance: allowance(&entry.desc),
                entry,
            }
        },
        |index, ()| finished(&entries[index].desc),
        sink,
    );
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

    static WORKER_PATHS: std::sync::Mutex<Vec<std::path::PathBuf>> =
        std::sync::Mutex::new(Vec::new());

    fn fixture_spec() -> Spec {
        crate::conj![
            crate::prop("worker a", int_range(0, 9), |_: i32| {
                let path = crate::fixture::temporary_path().expect("temp a");
                assert!(path.is_dir());
                WORKER_PATHS.lock().unwrap().push(path);
                true
            })
            .attempts(3),
            crate::prop("worker b", int_range(0, 9), |_: i32| {
                let path = crate::fixture::temporary_path().expect("temp b");
                assert!(path.is_dir());
                WORKER_PATHS.lock().unwrap().push(path);
                true
            })
            .attempts(3),
        ]
    }

    #[test]
    fn worker_temporary_paths_are_adopted_and_removed_at_scope_end() {
        let dir = std::env::temp_dir()
            .join("minigun-unit-parallel-fixtures")
            .join(format!("p-{}", std::process::id()));
        let _ = crate::fixture::remove_tree(&dir);
        WORKER_PATHS.lock().unwrap().clear();
        let entries: Vec<Entry> = ["worker a", "worker b"]
            .into_iter()
            .map(|desc| Entry {
                recorded: Vec::new(),
                module: 0,
                build: fixture_spec,
                desc: desc.into(),
                negated: false,
            })
            .collect();
        let created = crate::fixture::with_root(&dir, || {
            crate::fixture::scope(|| {
                let mut log = Log::default();
                evaluate(
                    7,
                    &entries,
                    2,
                    &mut |_| Allowance {
                        max_attempts: 3,
                        deadline: None,
                        shrink_deadline: None,
                    },
                    &mut |_| {},
                    &mut log,
                );
                assert!(log.1.iter().all(|outcome| outcome.holds));
                let paths = WORKER_PATHS.lock().unwrap().clone();
                assert_eq!(paths.len(), 6);
                // Every path lives under the inherited root until the
                // enclosing scope ends.
                assert!(
                    paths.iter().all(|p| p.starts_with(&dir) && p.is_dir())
                );
                paths
            })
        });
        assert!(created.iter().all(|p| !p.exists()));
        let _ = crate::fixture::remove_tree(&dir);
    }

    static SHARED_SPEC_PATHS: std::sync::Mutex<Vec<std::path::PathBuf>> =
        std::sync::Mutex::new(Vec::new());

    /// A module whose `spec()` creates a shared temporary directory used by
    /// both of its properties on the same worker.
    fn shared_fixture_spec() -> Spec {
        let shared = crate::fixture::temporary_path().expect("shared temp");
        SHARED_SPEC_PATHS.lock().unwrap().push(shared.clone());
        let first = shared.clone();
        crate::conj![
            crate::prop("uses shared 1", int_range(0, 9), move |_: i32| {
                first.is_dir()
            })
            .attempts(2),
            crate::prop("uses shared 2", int_range(0, 9), move |_: i32| {
                shared.is_dir()
            })
            .attempts(2),
        ]
    }

    /// A module whose `spec()` creates a temporary directory and then panics.
    fn panicking_fixture_spec() -> Spec {
        let path = crate::fixture::temporary_path().expect("panicking temp");
        SHARED_SPEC_PATHS.lock().unwrap().push(path);
        panic!("spec failed after creating fixture")
    }

    #[test]
    fn spec_fixtures_survive_across_tasks_and_clean_up_on_panic_or_unwind() {
        struct PanickingSink;
        impl Sink for PanickingSink {
            fn start(&mut self, _: usize) {}
            fn found(&mut self, _: usize, _: &CounterExample) {}
            fn outcome(&mut self, _: usize, _: Outcome) {
                panic!("sink boom");
            }
        }

        let dir = std::env::temp_dir()
            .join("minigun-unit-parallel-spec-fixtures")
            .join(format!("s-{}", std::process::id()));
        let _ = crate::fixture::remove_tree(&dir);
        SHARED_SPEC_PATHS.lock().unwrap().clear();

        // 1. Both properties on one worker see the `spec()` fixture, and a
        // panicking `spec()`'s fixture is also cleaned up at scope end.
        let entries = vec![
            Entry {
                recorded: Vec::new(),
                module: 0,
                build: shared_fixture_spec,
                desc: "uses shared 1".into(),
                negated: false,
            },
            Entry {
                recorded: Vec::new(),
                module: 0,
                build: shared_fixture_spec,
                desc: "uses shared 2".into(),
                negated: false,
            },
            Entry {
                recorded: Vec::new(),
                module: 1,
                build: panicking_fixture_spec,
                desc: "broken".into(),
                negated: false,
            },
        ];
        crate::fixture::with_root(&dir, || {
            crate::fixture::scope(|| {
                let mut log = Log::default();
                evaluate(
                    7,
                    &entries,
                    1,
                    &mut |_| Allowance {
                        max_attempts: 2,
                        deadline: None,
                        shrink_deadline: None,
                    },
                    &mut |_| {},
                    &mut log,
                );
                assert!(log.1[0].holds && log.1[1].holds);
                assert!(log.1[2].error.is_some());
            });
        });
        let paths = SHARED_SPEC_PATHS.lock().unwrap().clone();
        assert_eq!(paths.len(), 2);
        assert!(paths.iter().all(|p| !p.exists()));

        // 2. If `sink.outcome` panics mid-run, workers are joined and no
        // temporary directory is leaked.
        SHARED_SPEC_PATHS.lock().unwrap().clear();
        let caught = std::panic::catch_unwind(|| {
            crate::fixture::with_root(&dir, || {
                crate::fixture::scope(|| {
                    let mut sink = PanickingSink;
                    evaluate(
                        7,
                        &entries[..2],
                        2,
                        &mut |_| Allowance {
                            max_attempts: 2,
                            deadline: None,
                            shrink_deadline: None,
                        },
                        &mut |_| {},
                        &mut sink,
                    );
                });
            });
        });
        assert!(caught.is_err());
        let after_unwind = SHARED_SPEC_PATHS.lock().unwrap().clone();
        assert_ne!(after_unwind.len(), 0);
        assert!(after_unwind.iter().all(|p| !p.exists()));
        let _ = crate::fixture::remove_tree(&dir);
    }

    fn mixed_spec() -> Spec {
        crate::conj![
            crate::prop("pass_fast", int_range(0, 9), |_: i32| true)
                .attempts(10),
            crate::prop("fail_threshold", int_range(0, 99), |x: i32| x < 35)
                .attempts(100),
            crate::prop("panic_threshold", int_range(0, 99), |x: i32| {
                assert!(x < 40, "too big");
                true
            })
            .attempts(100),
            crate::prop("err_threshold", int_range(0, 99), |x: i32| {
                if x < 45 { Ok(()) } else { Err(x) }
            })
            .attempts(100),
        ]
    }

    #[test]
    fn ordered_dispatcher_matches_sequential_across_jobs_and_mixes() {
        use crate::generate::{bools, bounded_vecs, ints, one_of, tuples};

        let item_gen = tuples((
            one_of(&[
                "pass_fast",
                "fail_threshold",
                "panic_threshold",
                "err_threshold",
            ])
            .map(str::to_string),
            bools(),
        ));
        let case_gen = tuples((
            ints::<u64>(),
            int_range(2usize, 6),
            bounded_vecs(0, 8, item_gen),
        ));
        crate::check_with_seed(
            crate::prop(
                "parallel::evaluate matches single-job order and outcomes",
                case_gen,
                |(seed, jobs, spec_items): (
                    u64,
                    usize,
                    Vec<(String, bool)>,
                )| {
                    let entries: Vec<Entry> = spec_items
                        .into_iter()
                        .map(|(desc, negated)| Entry {
                            recorded: Vec::new(),
                            module: 0,
                            build: mixed_spec,
                            desc,
                            negated,
                        })
                        .collect();
                    let eval_with = |j: usize| {
                        let mut log = Log::default();
                        evaluate(
                            seed,
                            &entries,
                            j,
                            &mut |_| Allowance {
                                max_attempts: 100,
                                deadline: None,
                                shrink_deadline: None,
                            },
                            &mut |_| {},
                            &mut log,
                        );
                        let timeless: Vec<Outcome> = log
                            .1
                            .into_iter()
                            .map(|o| Outcome {
                                duration: std::time::Duration::ZERO,
                                ..o
                            })
                            .collect();
                        (log.0, timeless)
                    };
                    eval_with(1) == eval_with(jobs)
                },
            )
            .attempts(40),
            29,
        );
    }
}
