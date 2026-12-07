
At the top are the imports. When defining basic specifications, you
should not need more than [`minigun::generate`](crate::generate) and
the items of the crate root.

Next a law is defined with the name `list_len_concat_add_dist`. The
[`#[prop]`](macro@crate::prop) attribute turns it into a property: its
first argument is a human readable description, and the rest quantify
the law's parameters over generators, here giving both `xs` and `ys`
vectors of integers through `vecs(ints())`. The function it expands to,
`list_len_concat_add_dist()`, takes no arguments and returns the
property as a [`Spec`](crate::Spec), a specification.

At last there is `main`, where the implementation is checked against the
specification with [`check`](crate::check), which panics when the
specification does not hold. Inside a test suite, call it from an
ordinary `#[test]` function.

For general input domains such as vectors of integers, the generator
can be left out: a parameter is then drawn from its type's default
generator, through the [`Generate`](trait@crate::Generate) trait. The
following property is the same as the one above:

```rust
use minigun::prop;

#[prop("Length distributes over concatenation via addition")]
fn list_len_concat_add_dist(xs: Vec<i64>, ys: Vec<i64>) -> bool {
    [&xs[..], &ys[..]].concat().len() == xs.len() + ys.len()
}
# minigun::check(list_len_concat_add_dist());
```

Default generators cover `bool`, the integer and float types, `char`,
`String`, `()`, `Option`, `Result`, `Box`, arrays, tuples of up to twelve
values, `Vec`, `VecDeque`, `BTreeMap`, `HashMap`, `BTreeSet` and
`HashSet` of those. A parameter of type [`Rng`](crate::Rng) gives the
law a random source of its own, reproducible from the run seed, and
[`#[derive(Generate)]`](derive@crate::Generate) gives your own structs
and enums a default generator drawn from their fields'.

A property can also be built from a generator and a closure with the
[`prop()`](fn@crate::prop) function, which suits properties built from
data, as in the templates below. Several arguments are then drawn as a
tuple:

```rust
use minigun::generate::{ints, tuples, vecs};

let property = minigun::prop(
    "Length distributes over concatenation via addition",
    tuples((vecs(ints()), vecs(ints()))),
    |(xs, ys): (Vec<i64>, Vec<i64>)| {
        [&xs[..], &ys[..]].concat().len() == xs.len() + ys.len()
    },
);
minigun::check(property);
```

A law returns `bool`, `()` or `Result<(), E>`, and a panic is a failure,
so `assert_eq!` works in a law as it does in a test.

## Running tests

minigun also comes with a test runner that runs every property within a
time budget. It replaces the libtest harness of a test target, so
declare the target with `harness = false` in `Cargo.toml`:

```toml
[[test]]
name = "props"
harness = false
```

A test module is a Rust module with a `pub fn spec() -> Spec` returning
its specification:

