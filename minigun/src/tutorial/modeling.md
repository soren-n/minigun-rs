
Notice how the property is expressed at a high level: we simply state
that running any random stack program should yield the same observable
behavior from both the model and the implementation. The generator takes
care of producing valid programs, the evaluator compares the two
systems, and the shrinker finds a minimal failing program if the
implementation diverges.

If you would like to see an example of modeling in the real world,
[Typeset](https://github.com/soren-n/typeset-py), an embedded DSL for
defining source code pretty printers, uses it to test a more complex and
performant compiler of the DSL against a much simpler and slower one.

## State machines

The stack example built every piece by hand: the denotation of programs,
their generator and shrinker, and the evaluator.
[`stateful`](crate::stateful) provides those pieces for any system with
mutable state. We describe each command once: how it draws its
arguments, when it may run (its precondition, over the model), how it
changes the model (its next state) and what it must return (its
postcondition, over the model before it ran).
[`programs`](crate::stateful::programs) then draws programs whose every
step meets its precondition, and
[`Program::run`](crate::stateful::Program::run) runs one against a fresh
system, checking every result against the model.

Let us consider a key-value store that keeps a count of its entries, and
a leaky one that forgets to count down when a key is deleted. The model
is a plain map. It is never changed in place, because generation and
shrinking replay it through a program many times, so each next state is
a new map. Every function of a command gets the command's arguments,
`()` for a command drawing them from `constant(())`. A deletion draws
its key from the model, and says so in its precondition: made with
[`command_in`](crate::stateful::command_in), its arguments come from a
function of the model, which gives `None` when the model is empty,
meaning the command cannot run yet, and the precondition keeps a shrunk
program from deleting a key whose put was removed. The machine is built by a
function, as generators are, and the property runs each program against
a fresh store:

