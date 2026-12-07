
What we are saying here is that `Vec::new()`, `Vec::len`, `push` and
`pop` together implement the specification of `stack`, a relationship
represented by `spec()`. We can then run `check` to test whether the
implementation adheres to the specification of `stack` (at least for the
cases generated during that run).

A law must be `'static`: it runs long after the template returns, so it
owns what it uses. The template takes its operations as function
pointers, which are `Copy`, and moves them and the initial stack into
its closures with `move`; a generator is cloned for each property that
draws from it. Data a closure cannot own, such as a borrowed value,
needs to be cloned or wrapped in an `Rc` first.

The above example is a naive and shallow specification for stacks; it
does not capture more complex interactions with the stack interface, and
therefore does not challenge the implementation very deeply. A more
complete specification would be to model programs over the stack
interface, i.e. arbitrary sequences of applications of `push` and `pop`;
see the section about Modeling.

# Refining generators

Often the input domains of interfaces are not as general as their types
suggest. Therefore, to make useful and concise specifications we need to
be able to define more refined generators.

## Map

As our first example, let us consider generators for even and odd
natural numbers, both of which are subsets of `u64`:

