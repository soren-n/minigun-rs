
Here we define two generators of directed graphs. The first generates
directed graphs of a given size, as square matrices of edges; the second
is defined using [`bind`](crate::Generator::bind), which draws a size
from 0 to 20 and uses it as the size argument of the first.

A generator built with `bind` does not know the size of its domain up
front, so it reports an unbounded cardinality. When you do know the
size, wrap it with [`with_cardinality`](crate::Generator::with_cardinality);
the runner uses cardinality to decide how many attempts a property is
worth.

## Choice

When defining generators for inductive data structures such as various
forms of trees, e.g. abstract syntax trees, it is useful to use
[`choice`](crate::generate::choice) and
[`weighted_choice`](crate::generate::weighted_choice). `choice` takes
generators of the same type and uniformly selects one for each draw.
`weighted_choice` is the weighted version of `choice`, where you
additionally give the relative weight of each generator.

Let us consider expression trees of arithmetic, and a generator of them:

