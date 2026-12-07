
Here we [`map`](crate::Generator::map) over drawn integers, and use them
as indices into the even and the odd natural numbers. A mapped value
shrinks as the value it was mapped from, so an even number shrinks
through even numbers. Our new generators are used as any generator of
[`minigun::generate`](crate::generate) is.

## Bind

As another example, let us consider representing directed graphs as a
`BTreeMap<usize, Vec<usize>>`. Each node in the graph is represented by
an index, and the edges by a map from indices to the indices they point
at.

If we were to simply define the input domain with the direct translation
of the type, `btree_maps(ints(), vecs(ints()))`, we would end up testing
with maps that do not represent valid directed graphs. To generate valid
instances we need a refined generator:

