
The fraction is a fraction, not a percentage, and must lie in `(0, 1]`.
Attempt counts vary with the time budget, so the requirement is checked
statistically: the property fails when its attempts show with
overwhelming confidence, about one chance in a billion of a false alarm,
that the condition holds less often than required. With the first table
generator above, a requirement of `0.2` fails over a thousand attempts;
a run of a few dozen attempts is too short to tell and does not fail on
it. Coverage is only checked when no counterexample was found. Outside a
search, such as when a law is called directly, `label` and `cover` do
nothing.

# Modeling

Modeling in the context of property-based testing is a general technique
where we build a simplified, unoptimized and ideally correct reference
implementation of an interface under test. We then use this
implementation as the ground truth to test other implementations
against; think of it as running both systems side by side and comparing
their behavior. There are various strategies for doing this, depending
on what we are testing.

Before we get into specifics, let us put emphasis on simplified and
unoptimized; this is so that we have a better argument for correctness:
the smaller the reference code is relative to the production code, all
else being equal, the fewer bugs it should have. Rust's type system and
ownership take care of some administrative aspects of a program, and a
reference written in the simplest safe Rust gains from them; ultimately,
if we were to extract the reference implementation from a specification
in a proof assistant, we would have the best grip on correctness.

Let us consider modeling strategies for software with different
challenges:

- **Immutable state.** E.g. functions or programs without side effects
  or mutable state between evaluations. Implement a simpler and correct
  version of the function, and compare its outputs against the outputs
  of the implementation under test.
- **Mutable state.** E.g. data structures or programs with IO. Create a
  denotation of programs over the system under test; e.g. for the stack
  example we can push and pop; then implement a generator and shrinker
  for sequences of these denoted commands. Define a correct reference
  implementation of the system, and an interpreter that evaluates
  programs while managing an instance of the system under test as well
  as an instance of the reference implementation. Compare observable
  values of the two systems that matter to the specification, e.g.
  outputs. Report failure and shrink the test case when the two systems
  diverge.
- **Nondeterminism.** E.g. concurrent clients of a server, or nodes of a
  distributed system exchanging messages. Generate what each client or
  node does, interleave those programs in a random order, and run the
  interleaving sequentially against the system under test, checking that
  it behaves correctly whatever the order.

Let us consider the modeling of the stack example from earlier. The
example below holds all the pieces. First the reference model; then a
denotation of programs over the stack interface, where every operation
makes a new version of a stack; then a generator of programs, whose
trimmer drops one operation at a time so that failing programs shrink to
the shortest sequence that still diverges; then the evaluator, which
runs a program against both the model and the implementation under test
and compares what is observable; and at last the property:

