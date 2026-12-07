
minigun-py also draws dates and datetimes in a range; this version has
no date types.

# Preconditions and effort

A generator decides which values a single parameter takes. When a
precondition relates several parameters, filtering would mean generating
them together as one value; instead, the law can reject its arguments
with [`assume(condition)`](crate::assume), or unconditionally with
[`discard()`](crate::discard).

A rejected attempt counts as a discard, just like a draw a filtered
generator rejected, and a shrunk counterexample always satisfies the
precondition. A property most of whose attempts are discarded fails, so
a precondition that is rarely met is reported rather than silently
leaving the law untested.

By default the number of attempts a property gets follows the size of
its argument domain. A small finite domain gets enough attempts to draw
each of its values with 99.9% confidence, so a property over a `bool`
makes 11 attempts and one over ten values 88, which sees every case
without being told to. The number stops growing at a cap: in the runner,
10,000 attempts, reached by domains of more than about 740 values; under
`check`, which has no time budget to share, 1000, reached at about 90
values. Floats, and any other unbounded domain, get the cap. A property whose
attempts are expensive, or which is statistical so that each attempt is
a whole experiment, can say how many attempts it is worth with
`attempts = n` in `#[prop]`, or [`Prop::attempts`](crate::Prop::attempts):

