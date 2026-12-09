//! Stateful testing: the laws particular to machines and programs. The
//! universal laws of generators (values and shrinks in domain,
//! determinism, termination) cover `programs` through the `Stateful`
//! node of the generator-program model in `model`.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use minigun::generate::{
    PRINTABLE, bounded_btree_sets, constant, int_range, strings, vecs,
};
use minigun::specify::{Allowance, evaluate_property};
use minigun::stateful::{
    Command, DEFAULT_MAX_STEPS, Machine, ModelMismatch, Program, Rejected,
    Step, command, command_in, machine, programs,
};
use minigun::{Failure, Rng, Spec, conj, prop};

use crate::model::{
    Program as Gen, Value, breadth_first, member,
    programs as generator_programs, stateful_machine, steps_value,
};
use crate::support::{panic_message, seeds};

/// A stack that drops every push beyond `capacity` items, and panics on
/// a push when broken.
struct Stack {
    capacity: usize,
    items: Vec<u8>,
    broken: bool,
}

impl Stack {
    fn new(capacity: usize) -> Stack {
        Stack {
            capacity,
            items: Vec::new(),
            broken: false,
        }
    }

    fn push(&mut self, item: u8) {
        assert!(!self.broken, "a broken push of {item}");
        if self.items.len() < self.capacity {
            self.items.push(item);
        }
    }

    fn pop(&mut self) -> u8 {
        self.items.pop().expect("a pop from an empty stack")
    }

    fn size(&self) -> usize {
        self.items.len()
    }
}

type Model = Vec<u8>;

fn push() -> Command<Model, Stack, u8, ()> {
    command("push", int_range(0u8, 9), |stack: &mut Stack, item| {
        stack.push(*item);
    })
    .next_state(|model: &Model, item| {
        let mut next = model.clone();
        next.push(*item);
        next
    })
}

fn pop() -> Command<Model, Stack, (), u8> {
    command("pop", constant(()), |stack: &mut Stack, ()| stack.pop())
        .precondition(|model: &Model, ()| !model.is_empty())
        // Total, as minigun-py's model[:-1]: a hand-made program may pop
        // an empty model before its precondition is checked.
        .next_state(|model: &Model, ()| {
            model
                .split_last()
                .map_or_else(Vec::new, |(_, rest)| rest.to_vec())
        })
        .postcondition(|model: &Model, (), result| model.last() == Some(result))
}

fn size() -> Command<Model, Stack, (), usize> {
    command("size", constant(()), |stack: &mut Stack, ()| stack.size())
        .postcondition(|model: &Model, (), result| *result == model.len())
}

fn stack() -> Machine<Model, Stack> {
    machine(Vec::new())
        .command(push())
        .command(pop())
        .command(size())
}

/// How a program run on a stack ends.
#[derive(Debug, PartialEq, Eq)]
enum Ending {
    Holds,
    Mismatch(String),
    Panic(String),
}

fn ending(program: &Program<Model, Stack>, capacity: usize) -> Ending {
    let result = RefCell::new(None);
    let panicked = panic_message(|| {
        *result.borrow_mut() = Some(program.run(&mut Stack::new(capacity)));
    });
    match (panicked, result.into_inner()) {
        (Some(message), _) => Ending::Panic(message),
        (None, Some(Err(mismatch))) => {
            Ending::Mismatch(mismatch.message().to_string())
        }
        (None, _) => Ending::Holds,
    }
}

fn same_kind(left: &Ending, right: &Ending) -> bool {
    std::mem::discriminant(left) == std::mem::discriminant(right)
}

/// The stack property's outcome under `seed`, with the program the
/// counterexample shows, found among the programs the law failed on
/// (shrinking also tries candidates failing in another way, which it
/// rejects). Texts identify programs here: command names are distinct
/// and arguments are `u8` or `()`, so two programs never share a text,
/// and a counterexample whose program was not kept fails the law.
fn evaluate_stack(
    capacity: usize,
    seed: u64,
    max_attempts: usize,
) -> (minigun::Outcome, Option<Program<Model, Stack>>) {
    let failing = Rc::new(RefCell::new(BTreeMap::new()));
    let recorder = Rc::clone(&failing);
    let law = prop(
        "the stack matches its model",
        programs(&stack(), 30),
        move |program: Program<Model, Stack>| {
            // Kept before the run, which may panic.
            let text = format!("{program:?}");
            let fresh = !recorder.borrow().contains_key(&text);
            recorder.borrow_mut().insert(text.clone(), program.clone());
            let result = program.run(&mut Stack::new(capacity));
            if result.is_ok() && fresh {
                recorder.borrow_mut().remove(&text);
            }
            result
        },
    );
    let outcome = evaluate_property(
        seed,
        &law,
        false,
        &Allowance::new(max_attempts),
        None,
    );
    let program = outcome
        .counter_example
        .as_ref()
        .and_then(|example| failing.borrow().get(&example.args).cloned());
    (outcome, program)
}

#[minigun::prop(
    "a stack that drops pushes shrinks to a minimal failing program",
    capacity = int_range(1usize, 3),
    seed = seeds()
)]
fn minimal(capacity: usize, seed: u64) -> bool {
    let (outcome, program) = evaluate_stack(capacity, seed, 2000);
    let (Some(example), Some(program)) = (outcome.counter_example, program)
    else {
        return false;
    };
    // Shrinking ends at a locally minimal program: it fails, and every
    // program with a step removed that could still run fails differently
    // or not at all, since shrinking keeps the kind of failure (a removal
    // may turn a panic into a mismatch).
    let kind = ending(&program, capacity);
    let steps = program.steps();
    let runnable = (0..steps.len()).filter_map(|index| {
        let mut candidate = steps.to_vec();
        candidate.remove(index);
        let candidate = Program::new(&stack(), candidate);
        let models = candidate.models();
        candidate
            .steps()
            .iter()
            .zip(&models)
            .all(|(step, model)| step.name() != "pop" || !model.is_empty())
            .then_some(candidate)
    });
    let pushes = steps.iter().filter(|step| step.name() == "push").count();
    let failure_matches = match (&example.failure, &kind) {
        (Failure::Err(text), Ending::Mismatch(message)) => text == message,
        (Failure::Panic { message, .. }, Ending::Panic(panicked)) => {
            message == panicked && message == "a pop from an empty stack"
        }
        _ => false,
    };
    example.minimal
        && failure_matches
        && !runnable
            .into_iter()
            .any(|candidate| same_kind(&ending(&candidate, capacity), &kind))
        && pushes > capacity
}

#[minigun::prop("a stack that keeps every push matches its model", seed = seeds())]
fn holds(seed: u64) -> bool {
    evaluate_stack(1_000_000, seed, 200).0.holds
}

#[minigun::prop(
    "a run returns a mismatch at the first step whose result the model rejects",
    program = programs(&stack(), 30),
    capacity = int_range(0usize, 40)
)]
fn mismatch(program: Program<Model, Stack>, capacity: usize) -> bool {
    let models = program.models();
    let mut stack = Stack::new(capacity);
    let mut failing = None;
    let mut panics = false;
    for (index, step) in program.steps().iter().enumerate() {
        let model = &models[index];
        match step.name() {
            "push" => stack.push(*step.arguments::<u8>().unwrap()),
            "pop" => {
                // A stack that dropped pushes runs out of items first.
                if stack.items.is_empty() {
                    failing = Some(index);
                    panics = true;
                    break;
                }
                if Some(&stack.pop()) != model.last() {
                    failing = Some(index);
                    break;
                }
            }
            _ => {
                if stack.size() != model.len() {
                    failing = Some(index);
                    break;
                }
            }
        }
    }
    match (ending(&program, capacity), failing) {
        (Ending::Holds, None) => true,
        (Ending::Panic(message), Some(_)) => {
            panics && message == "a pop from an empty stack"
        }
        (Ending::Mismatch(message), Some(index)) if !panics => {
            let step = &program.steps()[index];
            message
                .starts_with(&format!("Step {}, {step:?}, returned", index + 1))
                && message
                    .ends_with(&format!("in the model {:?}", models[index]))
        }
        _ => false,
    }
}

#[minigun::prop(
    "models are the initial model followed by each step's next state",
    program = programs(&stack(), 30)
)]
fn models(program: Program<Model, Stack>) -> bool {
    let mut expected = vec![Vec::new()];
    for step in program.steps() {
        let mut model: Model = expected.last().unwrap().clone();
        match step.name() {
            "push" => model.push(*step.arguments::<u8>().unwrap()),
            "pop" => {
                model.pop();
            }
            _ => {}
        }
        expected.push(model);
    }
    program.models() == expected
}

#[minigun::prop(
    "a run of a step whose precondition fails is a mismatch",
    item = int_range(0u8, 9)
)]
fn precondition(item: u8) -> bool {
    let (push, pop) = (push(), pop());
    let invalid = Program::new(
        &stack(),
        vec![push.step(item), pop.step(()), pop.step(())],
    );
    invalid
        .run(&mut Stack::new(10))
        .err()
        .map(|error| error.to_string())
        == Some(
            "Step 3, pop(), does not meet its precondition in the model []"
                .to_string(),
        )
}

#[minigun::prop(
    "a panic of the system propagates as it is",
    item = int_range(0u8, 9)
)]
fn panics(item: u8) -> bool {
    let program = Program::new(&stack(), vec![push().step(item)]);
    panic_message(|| {
        let mut broken = Stack::new(10);
        broken.broken = true;
        let _ = program.run(&mut broken);
    }) == Some(format!("a broken push of {item}"))
}

/// The lengths of 200 programs of a machine whose command always runs.
fn counting(max_steps: usize, seed: u64) -> Vec<usize> {
    let always: Machine<u8, ()> =
        machine(0).command(command("tick", constant(()), |(), ()| ()));
    let generator = programs(&always, max_steps);
    let mut rng = Rng::seed(seed);
    (0..200)
        .map(|_| {
            generator
                .sample(&mut rng)
                .expect("never discarded")
                .head
                .len()
        })
        .collect()
}

#[minigun::prop(
    "program lengths range from empty to the bound",
    max_steps = int_range(0usize, 5),
    seed = seeds()
)]
fn lengths(max_steps: usize, seed: u64) -> bool {
    // 200 uniform draws of at most six lengths miss one about once in
    // 10^15 runs.
    let lengths: BTreeSet<usize> =
        counting(max_steps, seed).into_iter().collect();
    lengths == (0..=max_steps).collect()
}

#[minigun::prop(
    "a bound of zero steps draws only the empty program",
    seed = seeds()
)]
fn empty(seed: u64) -> bool {
    let Some(program) = programs(&stack(), 0).sample(&mut Rng::seed(seed))
    else {
        return false;
    };
    let program = program.head;
    program.is_empty()
        && format!("{program:?}") == "[]"
        && programs(&stack(), 0).cardinality() == minigun::Cardinality::ONE
        && programs(&stack(), 30).cardinality()
            == minigun::Cardinality::INFINITE
}

#[minigun::prop(
    "a step retries other commands before a program ends",
    seed = seeds()
)]
fn retries(seed: u64) -> bool {
    // once runs only first; tick always can. Each step tries 20 commands,
    // so a program ends early about once in 10^6 steps, and about 2 in
    // 11 of 400 programs of up to 10 steps have 9 or more: fewer than 30
    // is about as likely as 10^-9. With one try a step would end the
    // program half the time.
    let machine: Machine<bool, ()> = machine(false)
        .command(
            command("once", constant(()), |(), ()| ())
                .precondition(|done: &bool, ()| !done)
                .next_state(|_: &bool, ()| true),
        )
        .command(command("tick", constant(()), |(), ()| ()));
    let generator = programs(&machine, 10);
    let mut rng = Rng::seed(seed);
    let long = (0..400)
        .filter_map(|_| generator.sample(&mut rng))
        .filter(|program| program.head.len() >= 9)
        .count();
    long >= 30
}

#[minigun::prop(
    "a program ends where no command can run",
    max_steps = int_range(1usize, 10),
    seed = seeds()
)]
fn stuck(max_steps: usize, seed: u64) -> bool {
    let once: Machine<bool, ()> = machine(false).command(
        command("once", constant(()), |(), ()| ())
            .precondition(|done: &bool, ()| !done)
            .next_state(|_: &bool, ()| true),
    );
    programs(&once, max_steps)
        .sample(&mut Rng::seed(seed))
        .is_some_and(|program| {
            ["[]", "[once()]"].contains(&format!("{:?}", program.head).as_str())
        })
}

#[minigun::prop(
    "removing a step its successors depend on is never offered",
    keys = vecs(int_range(0u8, 3))
)]
fn dependent(keys: Vec<u8>) -> bool {
    // put adds a key, take removes one drawn from the model: a take
    // whose put was removed would fail its precondition.
    let store: Machine<Vec<u8>, ()> = machine(Vec::new())
        .command(command("put", int_range(0u8, 3), |(), _| ()).next_state(
            |model: &Vec<u8>, key| {
                let mut next = model.clone();
                next.push(*key);
                next
            },
        ))
        .command(
            command("take", int_range(0u8, 3), |(), _| ())
                .arguments_in(|model: &Vec<u8>| {
                    let held: BTreeSet<u8> = model.iter().copied().collect();
                    let held: Vec<u8> = held.into_iter().collect();
                    (!held.is_empty()).then(|| minigun::generate::one_of(&held))
                })
                .precondition(|model: &Vec<u8>, key| model.contains(key))
                .next_state(|model: &Vec<u8>, key| {
                    model.iter().copied().filter(|k| k != key).collect()
                }),
        );
    let seed = keys.iter().map(|key| u64::from(*key)).sum();
    let program = programs(&store, 12)
        .sample(&mut Rng::seed(seed))
        .expect("never discarded");
    // Breadth first, up to 60 nodes.
    let mut queue = std::collections::VecDeque::from([program]);
    let mut visited = 0;
    while let Some(node) = queue.pop_front() {
        let mut model = Vec::new();
        for step in node.head.steps() {
            if step.name() == "take"
                && !model.contains(step.arguments::<u8>().unwrap())
            {
                return false;
            }
            model = step.next_state(&model);
        }
        visited += 1;
        if visited == 60 {
            break;
        }
        // Children are queued only while fewer than 60 nodes are known,
        // as minigun-py's breadth_first does.
        let room = 60usize.saturating_sub(visited + queue.len());
        queue.extend(node.shrinks.iter().take(room));
    }
    true
}

#[minigun::prop(
    "a step shows its command's name and its arguments' Debug text",
    words = bounded_btree_sets(0, 4, strings(PRINTABLE)),
    x = int_range(0u8, 9),
    y = int_range(0u8, 9)
)]
fn shown(words: BTreeSet<String>, x: u8, y: u8) -> bool {
    fn tick<A: Clone + std::fmt::Debug + 'static>(
        arguments: A,
    ) -> Step<u8, ()> {
        command("tick", constant(arguments.clone()), |(), _| ()).step(arguments)
    }
    let ticks: Machine<u8, ()> =
        machine(0).command(command("tick", constant(x), |(), _| ()));
    format!("{:?}", tick(())) == "tick()"
        && format!("{:?}", tick(x)) == format!("tick({x})")
        && format!("{:?}", tick((x, y))) == format!("tick({x}, {y})")
        && format!("{:?}", tick((x,))) == format!("tick({x})")
        && format!("{:?}", tick(Some(x))) == format!("tick(Some({x}))")
        && format!("{:?}", tick(words.clone())) == format!("tick({words:?})")
        && format!("{:?}", Program::new(&ticks, vec![tick(x)]))
            == format!("[tick({x})]")
}

#[minigun::prop("machines reject what cannot be a machine")]
fn rejects() -> bool {
    // Every case on every attempt.
    let tick = || command("tick", constant(()), |(): &mut (), ()| ());
    let empty_name = panic_message(|| {
        let _: Command<u8, (), (), ()> = command("", constant(()), |(), ()| ());
    });
    let no_commands = panic_message(|| {
        let _ = programs(&machine::<u8, ()>(0), 3);
    });
    let repeated = panic_message(|| {
        let _: Machine<u8, ()> = machine(0).command(tick()).command(tick());
    });
    empty_name.as_deref() == Some("A command needs a name")
        && no_commands.as_deref()
            == Some("A machine needs at least one command")
        && repeated.as_deref()
            == Some("Commands of a machine need distinct names; repeated: tick")
}

/// A mismatch's `Debug` and `Display` texts are its message, so a
/// failing run reads `returned Err(Step ...)` in a report.
#[minigun::prop(
    "a mismatch shows as its message",
    item = int_range(0u8, 9)
)]
fn mismatch_text(item: u8) -> bool {
    let program =
        Program::new(&stack(), vec![push().step(item), size().step(())]);
    let error: ModelMismatch = program.run(&mut Stack::new(0)).unwrap_err();
    let expected = format!(
        "Step 2, size(), returned 0, which its postcondition rejects in \
         the model [{item}]"
    );
    error.message() == expected
        && format!("{error:?}") == expected
        && error.to_string() == expected
}

/// A program of the machine of a `Stateful` generator program with the
/// puts `puts`, drawn under `seed`.
fn stateful_sample(
    puts: Vec<Gen>,
    modulus: usize,
    max_steps: usize,
    seed: u64,
) -> (Gen, minigun::Dissection<Program<Vec<Value>, ()>>) {
    let drawn = programs(&stateful_machine(&puts, modulus), max_steps)
        .sample(&mut Rng::seed(seed))
        .expect("programs never discard");
    let model = Gen::Stateful {
        puts,
        modulus,
        max_steps,
    };
    (model, drawn)
}

#[minigun::prop(
    "the first shrink of a program is the empty program",
    put = generator_programs(),
    modulus = int_range(2usize, 4),
    max_steps = int_range(1usize, 8),
    seed = seeds()
)]
fn first_shrink(put: Gen, modulus: usize, max_steps: usize, seed: u64) -> bool {
    let (_, drawn) = stateful_sample(vec![put], modulus, max_steps, seed);
    // A program of one step has one removal, itself: it would pass
    // whatever the order of removals.
    minigun::assume(drawn.head.len() >= 2);
    drawn
        .shrinks
        .iter()
        .next()
        .is_some_and(|first| first.head.is_empty())
}

#[minigun::prop(
    "every shrink of a program could have been drawn",
    put = generator_programs(),
    modulus = int_range(2usize, 4),
    max_steps = int_range(1usize, 8),
    seed = seeds()
)]
fn shrinks_valid(
    put: Gen,
    modulus: usize,
    max_steps: usize,
    seed: u64,
) -> bool {
    let (model, drawn) =
        stateful_sample(vec![put.clone(), put], modulus, max_steps, seed);
    let mut leaf = drawn.clone();
    while let Some(child) = leaf.shrinks.iter().next() {
        leaf = child;
    }
    breadth_first(drawn, 40)
        .iter()
        .all(|node| member(&model, &steps_value(node)))
        && leaf.head.is_empty()
}

#[minigun::prop(
    "Machine metadata, command_in, Step::meets_precondition/run, and Rejected",
    item = int_range(1u8, 9)
)]
fn machine_step_and_rejected(item: u8) -> bool {
    let m = stack();
    let meta_ok = DEFAULT_MAX_STEPS == 30
        && m.initial().is_empty()
        && m.names().collect::<Vec<_>>() == ["push", "pop", "size"];

    // command_in draws arguments from the model and rejects empty names.
    let empty_cmd_in = panic_message(|| {
        let _ = command_in(
            "",
            |_m: &Model| Some(constant(())),
            |_s: &mut Stack, ()| {},
        );
    })
    .is_some();
    let pick: Command<Model, Stack, u8, u8> = command_in(
        "echo",
        |model: &Model| Some(constant(u8::try_from(model.len()).unwrap_or(0))),
        |_s: &mut Stack, x: &u8| *x,
    )
    .postcondition(|model: &Model, _x, res| {
        *res == u8::try_from(model.len()).unwrap_or(0)
    });
    let m2 = machine(vec![item]).command(pick);
    let prog = Program::new(&m2, Vec::new());
    let machine_ref_ok = prog.machine().names().collect::<Vec<_>>() == ["echo"];

    // Step::meets_precondition, wrong-type arguments() -> None, Step::run Ok & Err(Rejected).
    let bad_post =
        command("bad", int_range(0u8, 9), |_s: &mut Stack, x: &u8| *x)
            .precondition(|model: &Model, _| !model.is_empty())
            .postcondition(|_m: &Model, _x, _r| false);
    let step = bad_post.step(item);
    let wrong_type = step.arguments::<String>().is_none();
    let pre_empty = !step.meets_precondition(&Vec::new());
    let pre_nonempty = step.meets_precondition(&vec![item]);
    let mut s = Stack::new(10);
    let rejected_ok = match step.run(&mut s, &vec![item]) {
        Err(rej) => {
            let _: &dyn std::error::Error = &rej;
            let r: Rejected = rej;
            r.result() == item.to_string() && !r.to_string().is_empty()
        }
        Ok(()) => false,
    };
    let ok_step = push().step(item);
    let run_ok = ok_step.run(&mut s, &Vec::new()).is_ok();

    meta_ok
        && empty_cmd_in
        && machine_ref_ok
        && wrong_type
        && pre_empty
        && pre_nonempty
        && rejected_ok
        && run_ok
}

#[minigun::prop(
    "step arguments shrink in place to the minimal failing argument",
    threshold = int_range(1u8, 8),
    seed = seeds(),
    attempts = 80
)]
fn step_arguments_shrink(threshold: u8, seed: u64) -> bool {
    let buggy = command(
        "push",
        int_range(0u8, 9),
        move |stack: &mut Stack, x: &u8| {
            if *x < threshold {
                stack.push(*x);
            }
        },
    )
    .next_state(|m: &Model, x: &u8| {
        let mut next = m.clone();
        next.push(*x);
        next
    });
    let m = machine(Vec::new()).command(buggy).command(size());
    let law = prop(
        "matches",
        programs(&m, 10),
        |prog: Program<Model, Stack>| prog.run(&mut Stack::new(20)),
    );
    let out = evaluate_property(seed, &law, false, &Allowance::new(500), None);
    out.holds
        || out
            .counter_example
            .is_some_and(|ce| ce.args == format!("[push({threshold}), size()]"))
}

pub fn spec() -> Spec {
    conj![
        minimal(),
        holds(),
        mismatch(),
        models(),
        precondition(),
        panics(),
        lengths(),
        empty(),
        stuck(),
        retries(),
        first_shrink(),
        shrinks_valid(),
        dependent(),
        shown(),
        rejects(),
        mismatch_text(),
        machine_step_and_rejected(),
        step_arguments_shrink(),
    ]
}
