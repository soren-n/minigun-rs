
An enum's variants are its node types, and a tuple variant is a function
of its fields, so `Arith::Plus` passes as a
`fn(Box<Arith>, Box<Arith>) -> Arith`. The parameter `size` controls the
height of the tree; you can think of `size` as fuel for growing the
tree. It is used in the weights of `weighted_choice` to skew the
probability of a branch away from terminating with a leaf while `size`
is relatively large.

For recursive generators, [`lazy`](crate::generate::lazy) defers
construction of the inner generator until the first sample is drawn.
Without it, `sized_arith` would build its subtrees eagerly and the
construction cost would grow exponentially with the depth.

## Beyond

You will not be able to compose generators for all data types with the
combinators that minigun provides. If you do not see a way to compose one
for your use case, you can implement your own shrinker and generator.
Three pieces are involved:

- **Stream.** A [`Stream<T>`](crate::stream::Stream) is a lazy,
  re-traversable sequence: nothing is computed until it is iterated, so
  a stream can describe a large space of values without materializing
  it, and iterating it again walks the same values afresh.
- **Trimmer.** A [`Trimmer<T>`](crate::shrink::Trimmer) takes a value of
  `T` and produces a stream of its immediate shrunk alternatives, most
  aggressive first.
- **Dissection.** A [`Dissection<T>`](crate::Dissection) is a value
  together with a lazy tree of shrunk alternatives.
  [`shrink::unfold`](crate::shrink::unfold) builds one from trimmers,
  applying every trimmer recursively to every alternative.

Consider closed integer intervals, a type whose invariant `lower <=
upper` a generic shrinker would break. Two trimmers describe what a
smaller interval is: narrower, and closer to zero. Both reuse the
bundled integer shrinker for the numbers involved, so the alternatives
come in the same most-aggressive-first order as for plain integers.
Moving an interval keeps its width, so its far end may move away from
zero, even past the bound the generator drew within: a shrunk value need
only keep the type's invariant and still fail the law. A
generator is then a sampler paired with the cardinality of its domain:
the sampler takes the random source, draws with the methods of
[`Rng`](crate::Rng), and returns the dissection of the drawn value, or
`None` when the draw is to be discarded:

