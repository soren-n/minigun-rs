//! Stateful testing.
//!
//! A system with mutable state is tested by running random programs of
//! commands against it and against a model, a simple value that says
//! what the system should do. A [`Machine`] describes the commands: how
//! each draws its arguments, when it may run (its precondition, over the
//! model), how it changes the model (its next state) and what it must
//! return (its postcondition, over the model before it ran).
//! [`programs`] draws programs whose every step meets its precondition,
//! and a law runs a program against a fresh system with
//! [`Program::run`]:
//!
//! ```
//! use minigun::generate::{constant, int_range};
//! use minigun::stateful::{Machine, command, machine, programs};
//!
//! #[derive(Default)]
//! struct Counter {
//!     total: u32,
//! }
//!
//! // A function, not a static: a machine is built on the thread that
//! // uses it.
//! fn counter() -> Machine<u32, Counter> {
//!     machine(0)
//!         .command(
//!             command("add", int_range(1, 9), |system: &mut Counter, n| {
//!                 system.total += n;
//!             })
//!             .next_state(|total: &u32, n| total + n),
//!         )
//!         .command(
//!             command("total", constant(()), |system: &mut Counter, ()| {
//!                 system.total
//!             })
//!             .postcondition(|total: &u32, (), result| result == total),
//!         )
//! }
//!
//! minigun::check(minigun::prop(
//!     "the counter adds up",
//!     programs(&counter(), 30),
//!     |program| program.run(&mut Counter::default()),
//! ));
//! ```
//!
//! A failing program shrinks by removing steps, largest chunks first,
//! and then by shrinking the arguments of each step in order, keeping
//! only programs whose every step still meets its precondition, so a
//! counterexample is a short program that could have run. Its failure
//! is the [`ModelMismatch`] that [`Program::run`] returns, or a panic of
//! the system, kept as it is.
//!
//! The model is never changed in place: `next_state` returns the next
//! model, and generation and shrinking replay the model through a
//! program many times. Preconditions decide what a valid program is, so
//! a step whose arguments depend on the model (an existing key, say)
//! needs a precondition saying so: shrinking may remove the step that
//! made them valid.
//!
//! A command's arguments in a model, its precondition and its next
//! state also run while programs are drawn and shrunk, outside the law:
//! a panic there is not a failure of the law to shrink: it ends the
//! search, so [`check`](crate::check) reports it with the seed and
//! panics, and a run fails the property as having panicked outside its
//! law. [`label`](crate::label) and [`cover`](crate::cover) there count
//! draws and shrinks, not tested cases. Inside the law, in [`Program::run`]
//! and [`Program::models`], a panic is a failure as usual.

use std::any::{Any, TypeId};
use std::cell::RefCell;
use std::fmt::{self, Debug};
use std::rc::Rc;

use crate::cardinality::Cardinality;
use crate::generate::Generator;
use crate::rng::Rng;
use crate::shrink::{Dissection, chunk_removals};
use crate::stream::{Source, Stream};

/// The usual bound on a program's steps for [`programs`], minigun-py's
/// default.
pub const DEFAULT_MAX_STEPS: usize = 30;

/// Commands tried per step, per command of the machine, before a
/// program ends early because no command can run.
const TRIES_PER_COMMAND: usize = 10;

type ArgumentsIn<M, A> = Rc<dyn Fn(&M) -> Option<Generator<A>>>;
type Runs<S, A, R> = Rc<dyn Fn(&mut S, &A) -> R>;
type Holds<M, A> = Rc<dyn Fn(&M, &A) -> bool>;
type Advances<M, A> = Rc<dyn Fn(&M, &A) -> M>;
type Accepts<M, A, R> = Rc<dyn Fn(&M, &A, &R) -> bool>;

/// A command's functions, shared by the command and its steps.
struct Functions<M, S, A, R> {
    name: String,
    arguments: ArgumentsIn<M, A>,
    run: Runs<S, A, R>,
    precondition: Holds<M, A>,
    next_state: Advances<M, A>,
    postcondition: Accepts<M, A, R>,
}

impl<M, S, A, R> Clone for Functions<M, S, A, R> {
    fn clone(&self) -> Self {
        Functions {
            name: self.name.clone(),
            arguments: Rc::clone(&self.arguments),
            run: Rc::clone(&self.run),
            precondition: Rc::clone(&self.precondition),
            next_state: Rc::clone(&self.next_state),
            postcondition: Rc::clone(&self.postcondition),
        }
    }
}

/// A command of a state machine, acting on a system of type `S` with
/// arguments of type `A` and returning a result of type `R`, over a
/// model of type `M`; made with [`command`] and added to a machine with
/// [`Machine::command`].
pub struct Command<M, S, A, R> {
    functions: Functions<M, S, A, R>,
}

impl<M, S, A, R> Clone for Command<M, S, A, R> {
    fn clone(&self) -> Self {
        Command {
            functions: self.functions.clone(),
        }
    }
}

impl<M, S, A, R> Debug for Command<M, S, A, R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Command")
            .field("name", &self.functions.name)
            .finish_non_exhaustive()
    }
}

/// A command named `name` whose arguments `arguments` draws, and which
/// `run` runs on the system, returning the result its postcondition
/// checks. A command without arguments draws them from
/// [`constant(())`](crate::generate::constant).
///
/// It may always run, leaves the model unchanged and accepts any result
/// until [`Command::precondition`], [`Command::next_state`] and
/// [`Command::postcondition`] say otherwise.
///
/// # Panics
///
/// When `name` is empty.
pub fn command<M, S, A, R>(
    name: &str,
    arguments: Generator<A>,
    run: impl Fn(&mut S, &A) -> R + 'static,
) -> Command<M, S, A, R>
where
    M: Clone + 'static,
    A: Clone + 'static,
{
    command_in(name, move |_: &M| Some(arguments.clone()), run)
}

/// A command named `name` whose arguments are drawn from the generator
/// `arguments` gives for the model before it runs, and which cannot run
/// in a model for which it gives `None` (such as a removal from an empty
/// collection); otherwise as [`command`]. [`Command::arguments_in`]
/// explains how shrinking treats such arguments.
///
/// # Panics
///
/// When `name` is empty.
pub fn command_in<M, S, A, R>(
    name: &str,
    arguments: impl Fn(&M) -> Option<Generator<A>> + 'static,
    run: impl Fn(&mut S, &A) -> R + 'static,
) -> Command<M, S, A, R>
where
    M: Clone + 'static,
    A: Clone + 'static,
{
    assert!(!name.is_empty(), "A command needs a name");
    Command {
        functions: Functions {
            name: name.to_string(),
            arguments: Rc::new(arguments),
            run: Rc::new(run),
            precondition: Rc::new(|_, _| true),
            next_state: Rc::new(|model: &M, _| model.clone()),
            postcondition: Rc::new(|_, _, _| true),
        },
    }
}

impl<M, S, A, R> Command<M, S, A, R> {
    /// The command with its arguments drawn from the generator
    /// `arguments` gives for the model before it runs, or unable to run
    /// in a model for which it gives `None` (such as a removal from an
    /// empty collection). The function is consulted only when a step is
    /// drawn; shrinking does not call it again, and checks the
    /// precondition alone, so a constraint on the arguments in a model
    /// belongs in the precondition too.
    #[must_use]
    pub fn arguments_in(
        mut self,
        arguments: impl Fn(&M) -> Option<Generator<A>> + 'static,
    ) -> Self {
        self.functions.arguments = Rc::new(arguments);
        self
    }

    /// The command allowed to run with its arguments in a model only
    /// when `precondition` holds.
    #[must_use]
    pub fn precondition(
        mut self,
        precondition: impl Fn(&M, &A) -> bool + 'static,
    ) -> Self {
        self.functions.precondition = Rc::new(precondition);
        self
    }

    /// The command with `next_state` giving the model after it ran with
    /// its arguments, from the model before.
    #[must_use]
    pub fn next_state(
        mut self,
        next_state: impl Fn(&M, &A) -> M + 'static,
    ) -> Self {
        self.functions.next_state = Rc::new(next_state);
        self
    }

    /// The command with its result accepted only when `postcondition`
    /// holds, given the model before it ran and its arguments.
    #[must_use]
    pub fn postcondition(
        mut self,
        postcondition: impl Fn(&M, &A, &R) -> bool + 'static,
    ) -> Self {
        self.functions.postcondition = Rc::new(postcondition);
        self
    }
}

impl<M, S, A, R> Command<M, S, A, R>
where
    M: 'static,
    S: 'static,
    A: Clone + Debug + 'static,
    R: Debug + 'static,
{
    /// The step of this command with `arguments`, for a program made by
    /// hand with [`Program::new`].
    #[must_use]
    pub fn step(&self, arguments: A) -> Step<M, S> {
        Step {
            step: Rc::new(Typed {
                functions: Rc::new(self.functions.clone()),
                arguments,
            }),
        }
    }
}

/// A command with its types erased, as a machine holds it.
trait Erased<M, S> {
    fn name(&self) -> &str;
    /// The generator of its steps in the model, or `None` when it cannot
    /// run there.
    #[cfg(test)]
    fn steps_in(&self, model: &M) -> Option<Generator<Step<M, S>>>;
    /// Draw a step that meets its precondition in `model`, advancing `rng`
    /// identically to sampling `steps_in(model)` without building a mapped
    /// generator per try or wrapping rejected arguments.
    fn draw_step(
        &self,
        model: &M,
        rng: &mut Rng,
    ) -> Option<Dissection<Step<M, S>>>;
}

/// A command's functions, shared by the machine and the steps drawn.
struct Shared<M, S, A, R> {
    functions: Rc<Functions<M, S, A, R>>,
    wrap: Rc<dyn Fn(A) -> Step<M, S>>,
    unit_step: RefCell<Option<Step<M, S>>>,
}

impl<M, S, A, R> Erased<M, S> for Shared<M, S, A, R>
where
    M: 'static,
    S: 'static,
    A: Clone + Debug + 'static,
    R: Debug + 'static,
{
    fn name(&self) -> &str {
        &self.functions.name
    }

    #[cfg(test)]
    fn steps_in(&self, model: &M) -> Option<Generator<Step<M, S>>> {
        let generator = (self.functions.arguments)(model)?;
        let wrap = Rc::clone(&self.wrap);
        Some(generator.map(move |arguments| wrap(arguments)))
    }

    fn draw_step(
        &self,
        model: &M,
        rng: &mut Rng,
    ) -> Option<Dissection<Step<M, S>>> {
        let generator = (self.functions.arguments)(model)?;
        let dissection = generator.sample(rng)?;
        if !(self.functions.precondition)(model, &dissection.head) {
            return None;
        }
        if TypeId::of::<A>() == TypeId::of::<()>()
            && dissection.shrinks.is_known_empty()
        {
            let step = self
                .unit_step
                .borrow_mut()
                .get_or_insert_with(|| (self.wrap)(dissection.head))
                .clone();
            return Some(Dissection::new(step, Stream::empty()));
        }
        Some(crate::shrink::map_rc(dissection, &self.wrap))
    }
}

/// A step with its command's types erased.
trait ErasedStep<M, S> {
    fn name(&self) -> &str;
    fn arguments(&self) -> &dyn Any;
    fn arguments_text(&self) -> String;
    fn precondition(&self, model: &M) -> bool;
    fn next_state(&self, model: &M) -> M;
    /// Run the step on the system; the result's text when its
    /// postcondition rejects it.
    fn run(&self, model: &M, system: &mut S) -> Result<(), String>;
}

struct Typed<M, S, A, R> {
    functions: Rc<Functions<M, S, A, R>>,
    arguments: A,
}

impl<M, S, A, R> ErasedStep<M, S> for Typed<M, S, A, R>
where
    A: Debug + 'static,
    R: Debug,
{
    fn name(&self) -> &str {
        &self.functions.name
    }

    fn arguments(&self) -> &dyn Any {
        &self.arguments
    }

    fn arguments_text(&self) -> String {
        format!("{:?}", self.arguments)
    }

    fn precondition(&self, model: &M) -> bool {
        (self.functions.precondition)(model, &self.arguments)
    }

    fn next_state(&self, model: &M) -> M {
        (self.functions.next_state)(model, &self.arguments)
    }

    fn run(&self, model: &M, system: &mut S) -> Result<(), String> {
        let result = (self.functions.run)(system, &self.arguments);
        if (self.functions.postcondition)(model, &self.arguments, &result) {
            Ok(())
        } else {
            Err(format!("{result:?}"))
        }
    }
}

/// A state machine: an initial model and the commands that act on a
/// system of type `S` and its model of type `M`; made with [`machine`].
///
/// A machine shares its commands through `Rc`, so it is not `Send`:
/// build it in a function the specification calls, as generators are.
pub struct Machine<M, S> {
    initial: M,
    commands: Vec<Rc<dyn Erased<M, S>>>,
}

impl<M: Clone, S> Clone for Machine<M, S> {
    fn clone(&self) -> Self {
        Machine {
            initial: self.initial.clone(),
            commands: self.commands.clone(),
        }
    }
}

impl<M: Debug, S> Debug for Machine<M, S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names: Vec<&str> =
            self.commands.iter().map(|command| command.name()).collect();
        f.debug_struct("Machine")
            .field("initial", &self.initial)
            .field("commands", &names)
            .finish()
    }
}

/// A state machine whose model starts as `initial`, the model of a fresh
/// system, and which has no commands until [`Machine::command`] adds
/// them.
pub fn machine<M, S>(initial: M) -> Machine<M, S> {
    Machine {
        initial,
        commands: Vec::new(),
    }
}

impl<M, S> Machine<M, S> {
    /// The machine with `command` added after its commands.
    ///
    /// # Panics
    ///
    /// When the machine has a command of the same name, naming it.
    #[must_use]
    pub fn command<A, R>(mut self, command: Command<M, S, A, R>) -> Self
    where
        M: 'static,
        S: 'static,
        A: Clone + Debug + 'static,
        R: Debug + 'static,
    {
        let name = &command.functions.name;
        assert!(
            self.commands.iter().all(|other| other.name() != name),
            "Commands of a machine need distinct names; repeated: {name}"
        );
        let functions = Rc::new(command.functions);
        let wrap_functions = Rc::clone(&functions);
        let wrap: Rc<dyn Fn(A) -> Step<M, S>> =
            Rc::new(move |arguments| Step {
                step: Rc::new(Typed {
                    functions: Rc::clone(&wrap_functions),
                    arguments,
                }),
            });
        self.commands.push(Rc::new(Shared {
            functions,
            wrap,
            unit_step: RefCell::new(None),
        }));
        self
    }

    /// The model of a fresh system.
    pub fn initial(&self) -> &M {
        &self.initial
    }

    /// The names of its commands, in order.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.commands.iter().map(|command| command.name())
    }
}

/// A command with its arguments, shown as `name(arguments)`: `name()`
/// for the arguments `()`, `name(a, b)` for a tuple (`name(a)` for a
/// one-element tuple) and `name(x)` otherwise, each argument by its
/// `Debug` text. A tuple is recognised by its text, so arguments of a
/// type whose `Debug` text is parenthesised show as a tuple's.
pub struct Step<M, S> {
    step: Rc<dyn ErasedStep<M, S>>,
}

impl<M, S> Clone for Step<M, S> {
    fn clone(&self) -> Self {
        Step {
            step: Rc::clone(&self.step),
        }
    }
}

impl<M, S> Step<M, S> {
    /// The name of its command.
    #[must_use]
    pub fn name(&self) -> &str {
        self.step.name()
    }

    /// Its arguments, when they are of type `A`, the type its command's
    /// arguments generator draws. Commands may share an argument type,
    /// so check [`Step::name`] first.
    #[must_use]
    pub fn arguments<A: 'static>(&self) -> Option<&A> {
        self.step.arguments().downcast_ref()
    }

    /// Whether it may run with its arguments in `model`.
    pub fn meets_precondition(&self, model: &M) -> bool {
        self.step.precondition(model)
    }

    /// Run it on `system` with its arguments, and check its result with
    /// its postcondition in `model`, the model before it runs; its
    /// precondition is not checked. [`Program::run`] runs every step
    /// this way: a loop of your own over [`Program::steps`] can check
    /// more between them, such as an invariant of the system. A panic of
    /// the system propagates as it is.
    ///
    /// minigun-py's `step.command.run` returns the result and leaves the
    /// postcondition to the caller; here the result's type is erased in a
    /// step, so the check is part of the run.
    ///
    /// # Errors
    ///
    /// [`Rejected`], with the result's `Debug` text, when its
    /// postcondition rejects it.
    ///
    /// # Examples
    ///
    /// A run checking, after every step, that a counter agrees with its
    /// model:
    ///
    /// ```
    /// use minigun::generate::int_range;
    /// use minigun::stateful::{Program, command, machine};
    ///
    /// let add = command("add", int_range(-9i64, 9), |total: &mut i64, x| {
    ///     *total += x;
    ///     *total
    /// })
    /// .next_state(|model: &i64, x| model + x)
    /// .postcondition(|model: &i64, x, result| *result == model + x);
    /// let counter = machine(0i64).command(add.clone());
    /// let program = Program::new(&counter, vec![add.step(3), add.step(-4)]);
    ///
    /// let mut system = 0;
    /// let mut model = *program.machine().initial();
    /// for step in program.steps() {
    ///     assert!(step.meets_precondition(&model));
    ///     step.run(&mut system, &model).unwrap();
    ///     model = step.next_state(&model);
    ///     assert_eq!(system, model);
    /// }
    /// assert_eq!(system, -1);
    /// ```
    pub fn run(&self, system: &mut S, model: &M) -> Result<(), Rejected> {
        self.step
            .run(model, system)
            .map_err(|result| Rejected { result })
    }

    /// The model after it ran with its arguments, from `model`.
    pub fn next_state(&self, model: &M) -> M {
        self.step.next_state(model)
    }
}

impl<M, S> Debug for Step<M, S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = self.step.arguments_text();
        // The Debug text of a tuple, or of (), is already parenthesised;
        // a one-element tuple's ends in ",)".
        if let Some(single) = text
            .strip_prefix('(')
            .and_then(|inner| inner.strip_suffix(",)"))
        {
            write!(f, "{}({single})", self.name())
        } else if text.starts_with('(') && text.ends_with(')') {
            write!(f, "{}{text}", self.name())
        } else {
            write!(f, "{}({text})", self.name())
        }
    }
}

/// A run of a program disagreed with the model: a postcondition rejected
/// a step's result, or a step's precondition did not hold. Its `Debug`
/// and `Display` texts are the message, which says which step and in
/// which model.
#[derive(Clone, PartialEq, Eq)]
pub struct ModelMismatch {
    message: String,
}

impl ModelMismatch {
    /// The message: which step, and in which model.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl Debug for ModelMismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl fmt::Display for ModelMismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ModelMismatch {}

/// A step's result its postcondition rejected; given by [`Step::run`].
/// Its `Debug` and `Display` texts are the result's `Debug` text.
#[derive(Clone, PartialEq, Eq)]
pub struct Rejected {
    result: String,
}

impl Rejected {
    /// The `Debug` text of the result.
    #[must_use]
    pub fn result(&self) -> &str {
        &self.result
    }
}

impl Debug for Rejected {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.result)
    }
}

impl fmt::Display for Rejected {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.result)
    }
}

impl std::error::Error for Rejected {}

/// A sequence of steps of a machine, shown as the list of its steps.
/// Drawn by [`programs`], every step meeting its precondition, or made
/// by hand with [`Program::new`].
///
/// A program has no `PartialEq`: minigun-py compares programs by their
/// commands' names and their arguments' equality, which would need every
/// command's arguments to implement `PartialEq`. Compare their texts,
/// which show both, instead:
///
/// ```
/// use minigun::generate::{constant, int_range};
/// use minigun::stateful::{Program, command, machine};
///
/// let push = command("push", int_range(0u8, 9), |_: &mut Vec<u8>, _| ());
/// let pop = command("pop", constant(()), |_: &mut Vec<u8>, ()| ());
/// let stack = machine(()).command(push.clone()).command(pop.clone());
/// let program = Program::new(&stack, vec![push.step(1), pop.step(())]);
/// assert_eq!(format!("{program:?}"), "[push(1), pop()]");
/// ```
pub struct Program<M, S> {
    machine: Rc<Machine<M, S>>,
    steps: Vec<Step<M, S>>,
}

impl<M, S> Clone for Program<M, S> {
    fn clone(&self) -> Self {
        Program {
            machine: Rc::clone(&self.machine),
            steps: self.steps.clone(),
        }
    }
}

impl<M, S> Debug for Program<M, S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(&self.steps).finish()
    }
}

impl<M: Clone, S> Program<M, S> {
    /// The program of `steps` over `machine`'s initial model, made by
    /// hand: unlike a drawn program, its steps need not meet their
    /// preconditions, which [`Program::run`] checks. Each step runs its
    /// own command's functions, whichever machine it was drawn from.
    #[must_use]
    pub fn new(machine: &Machine<M, S>, steps: Vec<Step<M, S>>) -> Self {
        Program {
            machine: Rc::new(machine.clone()),
            steps,
        }
    }
}

impl<M, S> Program<M, S> {
    /// The machine its steps are commands of.
    #[must_use]
    pub fn machine(&self) -> &Machine<M, S> {
        &self.machine
    }

    /// Its steps, in order.
    #[must_use]
    pub fn steps(&self) -> &[Step<M, S>] {
        &self.steps
    }

    /// The number of its steps.
    #[must_use]
    pub fn len(&self) -> usize {
        self.steps.len()
    }

    /// Whether it has no steps.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }
}

impl<M: Clone, S> Program<M, S> {
    /// The model before the first step and after each step.
    #[must_use]
    pub fn models(&self) -> Vec<M> {
        let mut model = self.machine.initial.clone();
        let mut models = Vec::with_capacity(self.steps.len() + 1);
        models.push(model.clone());
        for step in &self.steps {
            model = step.next_state(&model);
            models.push(model.clone());
        }
        models
    }
}

impl<M: Clone + Debug, S> Program<M, S> {
    /// Run the program on `system`, checking every step against the
    /// model: its precondition before it runs, then its result with its
    /// postcondition. A panic of the system propagates as it is.
    ///
    /// # Errors
    ///
    /// A [`ModelMismatch`] naming the first step whose precondition does
    /// not hold or whose result its postcondition rejects, with the
    /// model before it.
    pub fn run(&self, system: &mut S) -> Result<(), ModelMismatch> {
        let mut model = self.machine.initial.clone();
        for (index, step) in self.steps.iter().enumerate() {
            let number = index + 1;
            if !step.meets_precondition(&model) {
                return Err(ModelMismatch {
                    message: format!(
                        "Step {number}, {step:?}, does not meet its \
                         precondition in the model {model:?}"
                    ),
                });
            }
            if let Err(Rejected { result }) = step.run(system, &model) {
                return Err(ModelMismatch {
                    message: format!(
                        "Step {number}, {step:?}, returned {result}, which \
                         its postcondition rejects in the model {model:?}"
                    ),
                });
            }
            model = step.next_state(&model);
        }
        Ok(())
    }
}

/// Whether every step meets its precondition, replaying the model from
/// `initial`.
#[cfg(test)]
fn valid<M: Clone, S>(initial: &M, steps: &[Dissection<Step<M, S>>]) -> bool {
    let mut model = initial.clone();
    for step in steps {
        if !step.head.meets_precondition(&model) {
            return false;
        }
        model = step.head.next_state(&model);
    }
    true
}

/// Whether `steps` with `start..end` removed meets every precondition,
/// replaying the model from `initial` without allocating a candidate vector.
fn valid_without<M: Clone, S>(
    initial: &M,
    steps: &[Dissection<Step<M, S>>],
    start: usize,
    end: usize,
) -> bool {
    let mut model = initial.clone();
    for step in steps[..start].iter().chain(&steps[end..]) {
        if !step.head.meets_precondition(&model) {
            return false;
        }
        model = step.head.next_state(&model);
    }
    true
}

/// Whether `steps` with `index` replaced by `replacement` meets every
/// precondition, replaying the model from `initial` without allocating.
fn valid_replaced<M: Clone, S>(
    initial: &M,
    steps: &[Dissection<Step<M, S>>],
    index: usize,
    replacement: &Step<M, S>,
) -> bool {
    let mut model = initial.clone();
    for (i, step) in steps.iter().enumerate() {
        let head = if i == index { replacement } else { &step.head };
        if !head.meets_precondition(&model) {
            return false;
        }
        model = head.next_state(&model);
    }
    true
}

struct ProgramSource<M, S> {
    machine: Rc<Machine<M, S>>,
    steps: Vec<Dissection<Step<M, S>>>,
}

struct RemovedProgramSource<M, S> {
    parent: Rc<ProgramSource<M, S>>,
    start: usize,
    end: usize,
}

impl<M: Clone + 'static, S: 'static> Source<Dissection<Program<M, S>>>
    for RemovedProgramSource<M, S>
{
    fn iter(
        self: Rc<Self>,
    ) -> Box<dyn Iterator<Item = Dissection<Program<M, S>>>> {
        let remaining = self.parent.steps.len() - (self.end - self.start);
        let mut candidate = Vec::with_capacity(remaining);
        candidate.extend_from_slice(&self.parent.steps[..self.start]);
        candidate.extend_from_slice(&self.parent.steps[self.end..]);
        Rc::new(ProgramSource {
            machine: Rc::clone(&self.parent.machine),
            steps: candidate,
        })
        .iter()
    }
}

struct ReplacedProgramSource<M, S> {
    parent: Rc<ProgramSource<M, S>>,
    index: usize,
    child: Dissection<Step<M, S>>,
}

impl<M: Clone + 'static, S: 'static> Source<Dissection<Program<M, S>>>
    for ReplacedProgramSource<M, S>
{
    fn iter(
        self: Rc<Self>,
    ) -> Box<dyn Iterator<Item = Dissection<Program<M, S>>>> {
        let mut candidate = self.parent.steps.clone();
        candidate[self.index] = self.child.clone();
        Rc::new(ProgramSource {
            machine: Rc::clone(&self.parent.machine),
            steps: candidate,
        })
        .iter()
    }
}

impl<M: Clone + 'static, S: 'static> Source<Dissection<Program<M, S>>>
    for ProgramSource<M, S>
{
    fn iter(
        self: Rc<Self>,
    ) -> Box<dyn Iterator<Item = Dissection<Program<M, S>>>> {
        let length = self.steps.len();
        let removed_src = Rc::clone(&self);
        let removals =
            chunk_removals(length, length).filter_map(move |(start, end)| {
                if !valid_without(
                    &removed_src.machine.initial,
                    &removed_src.steps,
                    start,
                    end,
                ) {
                    return None;
                }
                let remaining = length - (end - start);
                if remaining == 0 {
                    return Some(Dissection::new(
                        Program {
                            machine: Rc::clone(&removed_src.machine),
                            steps: Vec::new(),
                        },
                        Stream::empty(),
                    ));
                }
                let mut steps = Vec::with_capacity(remaining);
                steps.extend(
                    removed_src.steps[..start]
                        .iter()
                        .chain(&removed_src.steps[end..])
                        .map(|s| s.head.clone()),
                );
                let program = Program {
                    machine: Rc::clone(&removed_src.machine),
                    steps,
                };
                let shrinks =
                    Stream::from_source(Rc::new(RemovedProgramSource {
                        parent: Rc::clone(&removed_src),
                        start,
                        end,
                    }));
                Some(Dissection::new(program, shrinks))
            });
        let arg_src = self;
        let arguments =
            (0..length).flat_map(move |index| {
                if arg_src.steps[index].shrinks.is_known_empty() {
                    return None.into_iter().flatten();
                }
                let parent = Rc::clone(&arg_src);
                Some(arg_src.steps[index].shrinks.iter().filter_map(
                    move |child| {
                        if !valid_replaced(
                            &parent.machine.initial,
                            &parent.steps,
                            index,
                            &child.head,
                        ) {
                            return None;
                        }
                        let mut steps = Vec::with_capacity(parent.steps.len());
                        for (i, step) in parent.steps.iter().enumerate() {
                            if i == index {
                                steps.push(child.head.clone());
                            } else {
                                steps.push(step.head.clone());
                            }
                        }
                        let program = Program {
                            machine: Rc::clone(&parent.machine),
                            steps,
                        };
                        let shrinks = Stream::from_source(Rc::new(
                            ReplacedProgramSource {
                                parent: Rc::clone(&parent),
                                index,
                                child,
                            },
                        ));
                        Some(Dissection::new(program, shrinks))
                    },
                ))
                .into_iter()
                .flatten()
            });
        Box::new(removals.chain(arguments))
    }
}

/// The dissection of the program of `steps`: its shrinks remove chunks
/// of steps, largest first, then shrink each step's arguments in order,
/// keeping the valid candidates.
fn node<M: Clone + 'static, S: 'static>(
    machine: &Rc<Machine<M, S>>,
    steps: Vec<Dissection<Step<M, S>>>,
) -> Dissection<Program<M, S>> {
    if steps.is_empty() {
        return Dissection::new(
            Program {
                machine: Rc::clone(machine),
                steps: Vec::new(),
            },
            Stream::empty(),
        );
    }
    let program = Program {
        machine: Rc::clone(machine),
        steps: steps.iter().map(|step| step.head.clone()).collect(),
    };
    let shrinks = Stream::from_source(Rc::new(ProgramSource {
        machine: Rc::clone(machine),
        steps,
    }));
    Dissection::new(program, shrinks)
}

/// A step of a command that may run in `model`, or `None` when none was
/// found to run within the tries.
fn draw_step<M: 'static, S: 'static>(
    rng: &mut Rng,
    machine: &Machine<M, S>,
    model: &M,
) -> Option<Dissection<Step<M, S>>> {
    for _ in 0..TRIES_PER_COMMAND * machine.commands.len() {
        let command = rng.choice(&machine.commands);
        if let Some(step) = command.draw_step(model, rng) {
            return Some(step);
        }
    }
    None
}

/// A generator of programs of `machine` with up to `max_steps` steps,
/// every step meeting its precondition.
///
/// The length is drawn uniformly. Each step draws a command and its
/// arguments in the model so far until its precondition holds; when no
/// command can run after ten tries per command, the program ends there.
/// The cardinality is one when `max_steps` is zero (only the empty
/// program), infinite otherwise.
///
/// Each accepted shrink tries every removal again, replaying the model
/// for each candidate, so shrinking costs grow quickly with the length:
/// negligible at the usual few dozen steps, around a second for a
/// failure needing hundreds.
///
/// # Panics
///
/// When the machine has no commands.
#[must_use]
pub fn programs<M, S>(
    machine: &Machine<M, S>,
    max_steps: usize,
) -> Generator<Program<M, S>>
where
    M: Clone + 'static,
    S: 'static,
{
    assert!(
        !machine.commands.is_empty(),
        "A machine needs at least one command"
    );
    let machine = Rc::new(machine.clone());
    let cardinality = if max_steps == 0 {
        Cardinality::ONE
    } else {
        Cardinality::INFINITE
    };
    Generator::new(cardinality, move |rng| {
        let length = rng.draw_int(0, max_steps);
        if length == 0 {
            return Some(Dissection::new(
                Program {
                    machine: Rc::clone(&machine),
                    steps: Vec::new(),
                },
                Stream::empty(),
            ));
        }
        let mut model = machine.initial.clone();
        let mut drawn = Vec::with_capacity(length);
        for _ in 0..length {
            let Some(step) = draw_step(rng, &machine, &model) else {
                break;
            };
            model = step.head.next_state(&model);
            drawn.push(step);
        }
        Some(node(&machine, drawn))
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    /// The programs `program_draws_are_pinned` draws.
    const PINNED: [&str; 8] = [
        "[push(4), pop(), push(5), pop()]",
        "[push(6), push(0), push(8), pop()]",
        "[]",
        "[push(5), push(3), push(7), pop()]",
        "[put(1), take(1), put(2), take(2)]",
        "[put(2), put(0), put(3), take(3)]",
        "[]",
        "[put(2), put(1), put(2), take(2)]",
    ];
    use crate::generate::{constant, int_range, one_of, tuples};

    /// A stack with a capacity past which it drops pushes.
    #[derive(Default)]
    struct Stack {
        items: Vec<u8>,
        capacity: Option<usize>,
    }

    fn stack() -> Machine<Vec<u8>, Stack> {
        machine(Vec::new())
            .command(
                command("push", int_range(0u8, 9), |stack: &mut Stack, x| {
                    if stack.capacity.is_none_or(|c| stack.items.len() < c) {
                        stack.items.push(*x);
                    }
                })
                .next_state(|model: &Vec<u8>, x| {
                    let mut next = model.clone();
                    next.push(*x);
                    next
                }),
            )
            .command(
                command("pop", constant(()), |stack: &mut Stack, ()| {
                    stack.items.pop()
                })
                .precondition(|model: &Vec<u8>, ()| !model.is_empty())
                .next_state(|model: &Vec<u8>, ()| {
                    model[..model.len() - 1].to_vec()
                })
                .postcondition(
                    |model: &Vec<u8>, (), result| {
                        *result == model.last().copied()
                    },
                ),
            )
    }

    fn sample(
        seed: u64,
        max_steps: usize,
    ) -> Dissection<Program<Vec<u8>, Stack>> {
        programs(&stack(), max_steps)
            .sample(&mut Rng::seed(seed))
            .expect("programs never discard")
    }

    #[test]
    fn steps_show_their_names_and_arguments() {
        let step = |text: &str| text.to_string();
        let pair: Machine<(), ()> = machine(()).command(command(
            "pair",
            tuples((constant(1u8), constant("a".to_string()))),
            |(), _| (),
        ));
        let program = programs(&pair, 1);
        let drawn = (0..10_000)
            .map(|seed| program.sample(&mut Rng::seed(seed)).unwrap().head)
            .find(|program| !program.is_empty())
            .unwrap();
        assert_eq!(format!("{drawn:?}"), step(r#"[pair(1, "a")]"#));
        let drawn = (0..10_000)
            .map(|seed| sample(seed, 3).head)
            .find(|program| program.len() == 3)
            .unwrap();
        let text = format!("{drawn:?}");
        assert!(text.starts_with('[') && text.ends_with(']'), "{text}");
        for (step, shown) in drawn.steps().iter().zip(text[1..].split(", ")) {
            match step.arguments::<u8>() {
                Some(x) => assert!(shown.starts_with(&format!("push({x})"))),
                None => assert!(shown.starts_with("pop()"), "{shown}"),
            }
        }
    }

    #[test]
    fn a_run_names_the_first_mismatch() {
        let leaky = |capacity| Stack {
            items: Vec::new(),
            capacity: Some(capacity),
        };
        let failing = (0..10_000)
            .map(|seed| sample(seed, 10).head)
            .find(|program| program.run(&mut leaky(0)).is_err())
            .unwrap();
        let error = failing.run(&mut leaky(0)).unwrap_err();
        let index = failing
            .steps()
            .iter()
            .position(|step| step.name() == "pop")
            .unwrap();
        let model = &failing.models()[index];
        let expected = format!(
            "Step {}, pop(), returned None, which its postcondition \
             rejects in the model {model:?}",
            index + 1
        );
        assert_eq!(error.message(), expected);
        assert_eq!(format!("{error:?}"), expected);
        assert_eq!(error.to_string(), expected);
        assert!(failing.run(&mut Stack::default()).is_ok());
    }

    #[test]
    fn a_run_checks_preconditions() {
        // A pop drawn where the stack holds an item, run on an empty one.
        let machine = Rc::new(stack());
        let pop = machine.commands[1]
            .steps_in(&vec![1])
            .unwrap()
            .sample(&mut Rng::seed(0))
            .unwrap()
            .head;
        let program = Program {
            machine,
            steps: vec![pop],
        };
        assert_eq!(
            program.run(&mut Stack::default()).unwrap_err().message(),
            "Step 1, pop(), does not meet its precondition in the model []"
        );
    }

    #[test]
    fn models_follow_the_steps() {
        for seed in 0..50 {
            let program = sample(seed, 10).head;
            let models = program.models();
            assert_eq!(models.len(), program.len() + 1);
            assert_eq!(models[0], Vec::<u8>::new());
            assert_eq!(
                program.machine().names().collect::<Vec<_>>(),
                ["push", "pop"]
            );
            let mut expected = Vec::new();
            for (step, model) in program.steps().iter().zip(&models[1..]) {
                match step.arguments::<u8>() {
                    Some(x) => expected.push(*x),
                    None => {
                        expected.pop();
                    }
                }
                assert_eq!(model, &expected);
            }
        }
    }

    #[test]
    fn a_step_run_alone_checks_its_result() {
        // A capacity of 2 drops a third push, so a later pop returns
        // another item than the model's last; without one, every step
        // is accepted.
        let mut failed = 0;
        for seed in 0..200 {
            let program = sample(seed, 8).head;
            for capacity in [None, Some(2)] {
                let mut system = Stack {
                    items: Vec::new(),
                    capacity,
                };
                let mut model = program.machine().initial().clone();
                for (index, step) in program.steps().iter().enumerate() {
                    assert!(step.meets_precondition(&model));
                    let top = system.items.last().copied();
                    match step.run(&mut system, &model) {
                        Ok(()) => {}
                        Err(rejected) => {
                            assert_eq!(capacity, Some(2), "{program:?}");
                            assert_eq!(step.name(), "pop");
                            assert_eq!(rejected.result(), format!("{top:?}"));
                            assert_ne!(top, model.last().copied());
                            assert_eq!(rejected.to_string(), rejected.result());
                            let whole = program.run(&mut Stack {
                                items: Vec::new(),
                                capacity,
                            });
                            let message = whole.unwrap_err().to_string();
                            assert!(message.starts_with(&format!(
                                "Step {}, pop(), returned {top:?}, ",
                                index + 1
                            )));
                            failed += 1;
                            break;
                        }
                    }
                    model = step.next_state(&model);
                }
            }
        }
        assert!(failed > 10, "{failed} failing programs");

        // Step::run does not check the step's precondition: running a step
        // whose precondition is false still executes the command.
        let pop =
            command("pop", constant(()), |s: &mut Stack, ()| s.items.pop())
                .precondition(|model: &Vec<u8>, ()| !model.is_empty())
                .postcondition(|model: &Vec<u8>, (), result: &Option<u8>| {
                    *result == model.last().copied()
                });
        let step = pop.step(());
        let empty: Vec<u8> = Vec::new();
        assert!(!step.meets_precondition(&empty));
        let mut system = Stack {
            items: Vec::new(),
            capacity: None,
        };
        assert_eq!(step.run(&mut system, &empty), Ok(()));
    }

    #[test]
    fn lengths_range_from_empty_to_the_bound() {
        let lengths: BTreeSet<usize> =
            (0..400).map(|seed| sample(seed, 4).head.len()).collect();
        assert_eq!(lengths, (0..=4).collect());
        assert!((0..20).all(|seed| sample(seed, 0).head.is_empty()));
        assert_eq!(programs(&stack(), 0).cardinality(), Cardinality::ONE);
        assert_eq!(programs(&stack(), 1).cardinality(), Cardinality::INFINITE);
    }

    #[test]
    fn a_program_ends_where_no_command_can_run() {
        let once: Machine<bool, ()> = machine(false).command(
            command("once", constant(()), |(), ()| ())
                .precondition(|ran: &bool, ()| !ran)
                .next_state(|_: &bool, ()| true),
        );
        let generator = programs(&once, 5);
        for seed in 0..50 {
            let program = generator.sample(&mut Rng::seed(seed)).unwrap();
            assert!(program.head.len() <= 1);
        }
    }

    #[test]
    fn shrinks_remove_chunks_first_then_shrink_arguments() {
        let program = (0..10_000)
            .map(|seed| sample(seed, 6))
            .find(|program| {
                program.head.len() >= 3
                    && program.head.steps().iter().any(|step| {
                        step.arguments::<u8>().is_some_and(|x| *x > 0)
                    })
            })
            .unwrap();
        let shrinks: Vec<_> = program.shrinks.iter().collect();
        assert!(shrinks[0].head.is_empty(), "the first shrink is empty");
        let steps = program.head.len();
        let mut seen_argument_shrink = false;
        for shrink in &shrinks {
            assert!(valid(
                &Vec::new(),
                &shrink
                    .head
                    .steps()
                    .iter()
                    .map(|step| crate::shrink::singleton(step.clone()))
                    .collect::<Vec<_>>()
            ));
            if shrink.head.len() == steps {
                seen_argument_shrink = true;
            } else {
                assert!(!seen_argument_shrink, "removals come first");
            }
        }
        // A full-length shrink is a step's arguments shrunk: some push
        // argument smaller, every name kept.
        let pushed = |program: &Program<Vec<u8>, Stack>| -> Vec<Option<u8>> {
            program
                .steps()
                .iter()
                .map(|step| step.arguments::<u8>().copied())
                .collect()
        };
        let drawn = pushed(&program.head);
        if drawn.iter().flatten().any(|x| *x > 0) {
            assert!(shrinks.iter().any(|shrink| {
                let shrunk = pushed(&shrink.head);
                shrunk.len() == drawn.len()
                    && shrunk
                        .iter()
                        .zip(&drawn)
                        .all(|(a, b)| a.is_some() == b.is_some() && a <= b)
                    && shrunk != drawn
            }));
        }
    }

    #[test]
    fn every_step_shrinks_its_arguments_in_place() {
        // A push's argument never decides validity, so each push above 0
        // has a full-length shrink differing at its index alone.
        for seed in 0..40 {
            let program = sample(seed, 8);
            let pushed =
                |program: &Program<Vec<u8>, Stack>| -> Vec<Option<u8>> {
                    program
                        .steps()
                        .iter()
                        .map(|step| step.arguments::<u8>().copied())
                        .collect()
                };
            let drawn = pushed(&program.head);
            let shrunk: Vec<Vec<Option<u8>>> = program
                .shrinks
                .iter()
                .map(|shrink| pushed(&shrink.head))
                .filter(|shrunk| shrunk.len() == drawn.len())
                .collect();
            for (index, argument) in drawn.iter().enumerate() {
                if argument.is_some_and(|x| x > 0) {
                    assert!(shrunk.iter().any(|candidate| {
                        (0..drawn.len())
                            .all(|i| (i == index) != (candidate[i] == drawn[i]))
                    }));
                }
            }
        }
    }

    #[test]
    fn removing_a_step_its_successors_depend_on_is_never_offered() {
        let keys: Machine<BTreeSet<u8>, ()> = machine(BTreeSet::new())
            .command(
                command("put", one_of(&[1u8, 2, 3]), |(), _| ()).next_state(
                    |model: &BTreeSet<u8>, key| {
                        let mut next = model.clone();
                        next.insert(*key);
                        next
                    },
                ),
            )
            .command(
                command("take", one_of(&[1u8, 2, 3]), |(), _| ())
                    .arguments_in(|model: &BTreeSet<u8>| {
                        let held: Vec<u8> = model.iter().copied().collect();
                        (!held.is_empty()).then(|| one_of(&held))
                    })
                    .precondition(|model: &BTreeSet<u8>, key| {
                        model.contains(key)
                    }),
            );
        let generator = programs(&keys, 8);
        for seed in 0..30 {
            let program = generator.sample(&mut Rng::seed(seed)).unwrap();
            for shrink in program.shrinks.iter().take(200) {
                let mut model = BTreeSet::new();
                for step in shrink.head.steps() {
                    if step.name() == "take" {
                        assert!(
                            model.contains(step.arguments::<u8>().unwrap())
                        );
                    }
                    model = step.next_state(&model);
                }
            }
        }
    }

    #[test]
    fn one_tuples_and_parenthesised_ends_show_plainly() {
        let shown = |generator: Generator<Step<(), ()>>| {
            format!("{:?}", generator.sample(&mut Rng::seed(0)).unwrap().head)
        };
        let single: Machine<(), ()> = machine(())
            .command(command("one", tuples((constant(1u8),)), |(), _| ()))
            .command(command("ends", constant(Some(3u8)), |(), _| ()));
        assert_eq!(shown(single.commands[0].steps_in(&()).unwrap()), "one(1)");
        assert_eq!(
            shown(single.commands[1].steps_in(&()).unwrap()),
            "ends(Some(3))"
        );
    }

    #[test]
    fn a_command_unable_to_run_gives_way_to_another() {
        // take never can run; tick always can. Each step tries 20
        // commands, so long programs stay common: about 2 in 11 of 400
        // programs of up to 10 steps have 9 or more. Were a command that
        // cannot run to end the program, it would end half the time.
        let ticks: Machine<u8, ()> = machine(0)
            .command(command_in(
                "take",
                |_: &u8| None::<Generator<u8>>,
                |(), _| (),
            ))
            .command(command("tick", constant(()), |(), ()| ()));
        let generator = programs(&ticks, 10);
        let mut rng = Rng::seed(1);
        let long = (0..400)
            .filter(|_| generator.sample(&mut rng).unwrap().head.len() >= 9)
            .count();
        assert!(long >= 30, "{long} long programs");
    }

    #[test]
    fn arguments_come_from_the_model() {
        let held: Machine<u8, ()> = machine(7).command(
            command("take", constant(0u8), |(), _| ())
                .arguments_in(|model: &u8| Some(constant(*model))),
        );
        let generator = programs(&held, 5);
        for seed in 0..20 {
            let program = generator.sample(&mut Rng::seed(seed)).unwrap().head;
            assert!(
                program
                    .steps()
                    .iter()
                    .all(|step| step.arguments() == Some(&7u8))
            );
        }
    }

    #[test]
    fn programs_and_mismatches_read_as_minigun_py_writes_them() {
        // The counter of tools/golden/stateful.py, whose move forgets its
        // second amount.
        let add = command("add", int_range(0i64, 9), |total: &mut i64, n| {
            *total += n;
        })
        .next_state(|total: &i64, n| total + n);
        let shift = command(
            "move",
            tuples((int_range(0i64, 9), int_range(0i64, 9))),
            |total: &mut i64, (a, _)| *total += a,
        )
        .next_state(|total: &i64, (a, b)| total + a + b);
        let sub = command("sub", int_range(0i64, 9), |total: &mut i64, n| {
            *total -= n;
        })
        .precondition(|total: &i64, n| total >= n)
        .next_state(|total: &i64, n| total - n);
        let total =
            command("total", constant(()), |total: &mut i64, ()| *total)
                .postcondition(|total: &i64, (), result| result == total);
        let counter = machine(0)
            .command(add.clone())
            .command(shift.clone())
            .command(sub.clone())
            .command(total.clone());
        let mismatch = |program: &Program<i64, i64>| {
            program.run(&mut 0).unwrap_err().to_string()
        };
        let rejected = Program::new(
            &counter,
            vec![add.step(3), shift.step((1, 2)), total.step(())],
        );
        let unmet = Program::new(&counter, vec![add.step(1), sub.step(5)]);
        assert_eq!(
            unmet.machine().names().collect::<Vec<_>>(),
            ["add", "move", "sub", "total"]
        );
        let written = [
            format!("{rejected:?}"),
            mismatch(&rejected),
            format!("{unmet:?}"),
            mismatch(&unmet),
        ]
        .join("\n")
            + "\n";
        let golden = include_str!("golden/stateful.txt").replace("\r\n", "\n");
        assert_eq!(written, golden);
    }

    #[test]
    fn program_draws_are_pinned() {
        // A change here changes draws: it makes every regressions file
        // recording a program stale.
        let keys: Machine<Vec<u8>, ()> = machine(Vec::new())
            .command(command("put", int_range(0u8, 3), |(), _| ()).next_state(
                |model: &Vec<u8>, key| {
                    let mut next = model.clone();
                    next.push(*key);
                    next
                },
            ))
            .command(
                command_in(
                    "take",
                    |model: &Vec<u8>| {
                        (!model.is_empty()).then(|| one_of(model))
                    },
                    |(), _| (),
                )
                .precondition(|model: &Vec<u8>, key| model.contains(key)),
            );
        let drawn: Vec<String> = (0..4)
            .map(|seed| format!("{:?}", sample(seed, 6).head))
            .chain((0..4).map(|seed| {
                let program = programs(&keys, 6).sample(&mut Rng::seed(seed));
                format!("{:?}", program.unwrap().head)
            }))
            .collect();
        assert_eq!(drawn, PINNED);
    }

    #[test]
    #[should_panic(expected = "A command needs a name")]
    fn a_command_needs_a_name() {
        let _: Command<(), (), (), ()> = command("", constant(()), |(), ()| ());
    }

    #[test]
    #[should_panic(
        expected = "Commands of a machine need distinct names; repeated: tick"
    )]
    fn commands_need_distinct_names() {
        let tick = || command("tick", constant(()), |(): &mut (), ()| ());
        let _: Machine<(), ()> = machine(()).command(tick()).command(tick());
    }

    #[test]
    #[should_panic(expected = "A machine needs at least one command")]
    fn a_machine_needs_a_command() {
        let _ = programs(&machine::<(), ()>(()), 3);
    }

    #[test]
    fn machines_show_their_initial_model_and_command_names() {
        let shown = format!("{:?}", stack());
        assert_eq!(
            shown,
            r#"Machine { initial: [], commands: ["push", "pop"] }"#
        );
        assert_eq!(stack().names().collect::<Vec<_>>(), ["push", "pop"]);
        assert_eq!(stack().initial(), &Vec::<u8>::new());
    }

    /// Reference unoptimized `node` / `draw_step` / `programs` used to check
    /// bit-for-bit draw, RNG-state, and shrink-tree equivalence.
    fn ref_node<M: Clone + 'static, S: 'static>(
        machine: &Rc<Machine<M, S>>,
        steps: Rc<Vec<Dissection<Step<M, S>>>>,
    ) -> Dissection<Program<M, S>> {
        let program = Program {
            machine: Rc::clone(machine),
            steps: steps.iter().map(|step| step.head.clone()).collect(),
        };
        let machine = Rc::clone(machine);
        let shrinks = Stream::new(move || {
            let length = steps.len();
            let removed = Rc::clone(&steps);
            let removals =
                chunk_removals(length, length).map(move |(start, end)| {
                    let mut candidate = removed[..start].to_vec();
                    candidate.extend_from_slice(&removed[end..]);
                    candidate
                });
            let shrunk = Rc::clone(&steps);
            let arguments = (0..length).flat_map(move |index| {
                let steps = Rc::clone(&shrunk);
                shrunk[index].shrinks.iter().map(move |child| {
                    let mut candidate = steps.to_vec();
                    candidate[index] = child;
                    candidate
                })
            });
            let machine = Rc::clone(&machine);
            removals
                .chain(arguments)
                .filter({
                    let machine = Rc::clone(&machine);
                    move |candidate| valid(&machine.initial, candidate)
                })
                .map(move |candidate| ref_node(&machine, Rc::new(candidate)))
        });
        Dissection::new(program, shrinks)
    }

    fn ref_draw_step<M: 'static, S: 'static>(
        rng: &mut Rng,
        machine: &Machine<M, S>,
        model: &M,
    ) -> Option<Dissection<Step<M, S>>> {
        for _ in 0..TRIES_PER_COMMAND * machine.commands.len() {
            let command = rng.choice(&machine.commands);
            let Some(generator) = command.steps_in(model) else {
                continue;
            };
            if let Some(step) = generator.sample(rng)
                && step.head.meets_precondition(model)
            {
                return Some(step);
            }
        }
        None
    }

    fn ref_programs<M: Clone + 'static, S: 'static>(
        machine: &Machine<M, S>,
        max_steps: usize,
    ) -> Generator<Program<M, S>> {
        let machine = Rc::new(machine.clone());
        let cardinality = if max_steps == 0 {
            Cardinality::ONE
        } else {
            Cardinality::INFINITE
        };
        Generator::new(cardinality, move |rng| {
            let length = rng.draw_int(0, max_steps);
            let mut model = machine.initial.clone();
            let mut drawn = Vec::new();
            for _ in 0..length {
                let Some(step) = ref_draw_step(rng, &machine, &model) else {
                    break;
                };
                model = step.head.next_state(&model);
                drawn.push(step);
            }
            Some(ref_node(&machine, Rc::new(drawn)))
        })
    }

    fn trees_match<M: Clone + 'static, S: 'static>(
        a: &Dissection<Program<M, S>>,
        b: &Dissection<Program<M, S>>,
        depth: usize,
        limit: usize,
    ) -> bool {
        if format!("{:?}", a.head) != format!("{:?}", b.head) {
            return false;
        }
        if depth == 0 {
            return true;
        }
        let ca: Vec<_> = a.shrinks.iter().take(limit).collect();
        let cb: Vec<_> = b.shrinks.iter().take(limit).collect();
        if ca.len() != cb.len() {
            return false;
        }
        ca.iter()
            .zip(&cb)
            .all(|(x, y)| trees_match(x, y, depth - 1, limit))
    }

    fn trim_program<M: Clone + Debug + 'static, S: 'static>(
        mut node: Dissection<Program<M, S>>,
        mut pred: impl FnMut(&Program<M, S>) -> bool,
    ) -> (String, usize, usize) {
        let mut steps = 0usize;
        let mut evals = 0usize;
        loop {
            let mut next = None;
            for child in &node.shrinks {
                evals += 1;
                if !pred(&child.head) {
                    steps += 1;
                    next = Some(child);
                    break;
                }
            }
            match next {
                Some(child) => node = child,
                None => return (format!("{:?}", node.head), steps, evals),
            }
        }
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn stateful_programs_match_reference_draws_and_shrinks() {
        // Machine with constant(()), non-singleton Generator<()>, preconditions
        // that frequently reject, and model-dependent arguments.
        let tricky = || -> Machine<Vec<u8>, Stack> {
            stack()
                .command(
                    // Non-singleton Generator<()>: advances RNG and has shrinks!
                    command(
                        "peek",
                        int_range(0u8, 4).map(|_| ()),
                        |stack: &mut Stack, ()| stack.items.last().copied(),
                    )
                    .precondition(|model: &Vec<u8>, ()| model.len() >= 2)
                    .postcondition(
                        |model: &Vec<u8>, (), got| {
                            *got == model.last().copied()
                        },
                    ),
                )
                .command(
                    command(
                        "push_even",
                        int_range(0u8, 9),
                        |s: &mut Stack, x| {
                            if s.capacity.is_none_or(|c| s.items.len() < c) {
                                s.items.push(*x);
                            }
                        },
                    )
                    .precondition(|_: &Vec<u8>, x| x % 2 == 0)
                    .next_state(|m: &Vec<u8>, x| {
                        let mut next = m.clone();
                        next.push(*x);
                        next
                    }),
                )
        };

        let m = tricky();
        // max_steps == 0
        for seed in 0..8 {
            let mut r1 = Rng::seed(seed);
            let mut r2 = Rng::seed(seed);
            let a = programs(&m, 0).sample(&mut r1).unwrap();
            let b = ref_programs(&m, 0).sample(&mut r2).unwrap();
            assert_eq!(r1.state(), r2.state());
            assert!(a.head.is_empty() && b.head.is_empty());
            assert_eq!(a.shrinks.iter().count(), 0);
            assert_eq!(b.shrinks.iter().count(), 0);
        }

        // Differential property check over random seeds & max_steps:
        // verifies RNG state, head, models(), run(), depth-3 shrink trees, and
        // multi-step shrinking convergence against a buggy stack (capacity=2).
        let gen_a = programs(&m, 10);
        let gen_b = ref_programs(&m, 10);
        crate::check_with_seed(
            crate::prop(
                "stateful_equivalence",
                crate::generate::ints::<u64>(),
                move |seed| {
                    let mut r1 = Rng::seed(seed);
                    let mut r2 = Rng::seed(seed);
                    let d1 = gen_a.sample(&mut r1).unwrap();
                    let d2 = gen_b.sample(&mut r2).unwrap();
                    if r1.state() != r2.state() {
                        return false;
                    }
                    if d1.head.models() != d2.head.models() {
                        return false;
                    }
                    let mut s1 = Stack::default();
                    let mut s2 = Stack::default();
                    if d1.head.run(&mut s1) != d2.head.run(&mut s2)
                        || s1.items != s2.items
                    {
                        return false;
                    }
                    if !trees_match(&d1, &d2, 3, 12) {
                        return false;
                    }
                    let buggy_ok = |prog: &Program<Vec<u8>, Stack>| {
                        prog.run(&mut Stack {
                            items: Vec::new(),
                            capacity: Some(2),
                        })
                        .is_ok()
                    };
                    if !buggy_ok(&d1.head) {
                        let t1 = trim_program(d1, buggy_ok);
                        let t2 = trim_program(d2, buggy_ok);
                        if t1 != t2 {
                            return false;
                        }
                    }
                    true
                },
            )
            .attempts(40),
            0x57A7_EF01,
        );
    }
}
