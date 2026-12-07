
Notice that we are checking the conjunction of the two properties.

# Template specifications

We might wish to capture certain concepts as specifications, and
repurpose them by instantiating them for different implementations. For
example we could wish to define specifications for queues, stacks or
some network protocol, or more abstractly for concepts such as monoids
or abelian groups.

To do this with minigun you can use the technique of template
specifications (we could also call them parameterized specifications).
Rust supports this naturally with generic functions, so we can template
our specifications as we would any other code:

