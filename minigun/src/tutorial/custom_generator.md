
Use [`Cardinality::finite(n)`](crate::Cardinality::finite) when the
domain has `n` values and
[`Cardinality::INFINITE`](crate::Cardinality::INFINITE) when it is
unbounded for practical purposes.

The bundled shrinkers cover the primitive types:
[`shrink::boolean`](crate::shrink::boolean) shrinks `true` to `false`;
[`shrink::integer`](crate::shrink::integer) and
[`shrink::floating`](crate::shrink::floating) shrink toward a target;
[`shrink::string`](crate::shrink::string) and
[`shrink::sequence`](crate::shrink::sequence) remove chunks, largest
first, down to a minimum length. [`Dissection::map`](crate::Dissection::map)
maps a dissection with a function, [`shrink::tuple`](crate::shrink::tuple)
combines dissections, shrinking one part at a time, and
[`shrink::filter`](crate::shrink::filter) restricts a dissection to
values satisfying a predicate. The generators of
[`minigun::generate`](crate::generate) are built from these, and their
source is a good place to look for more.

# Bounded domains

Numerical code is usually specified over ranges of its parameters, and
it tends to fail at the edges of those ranges: at the limits themselves,
and near zero, where products underflow and special functions lose
precision. [`float_range(lower, upper)`](crate::generate::float_range)
draws floats in a closed range with those edges in mind. Each bound is
drawn with probability 5%; when the range holds zero, zero and tiny
magnitudes down to the smallest subnormal float are drawn with
probability 10% together; every other draw is uniform over the range.
[`uniform_float_range`](crate::generate::uniform_float_range) draws
uniformly only. Values shrink toward zero, or toward the bound nearest
zero, and never leave the range.

[`nonzero_int_range(lower, upper)`](crate::generate::nonzero_int_range)
draws the integers of a closed range other than zero, each equally
likely, for divisors, step counts and similar parameters. A value
shrinks toward the non-zero value nearest zero on its own side, so it
never shrinks to zero.

[`strings(alphabet)`](crate::generate::strings) and
[`bounded_strings(lower, upper, alphabet)`](crate::generate::bounded_strings)
draw strings over an alphabet of your choosing, for example ticker
symbols of one to five capital letters:

