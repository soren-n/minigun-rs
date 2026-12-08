This tutorial covers property-based testing techniques and how to apply
them with minigun. It is the tutorial of
[minigun for Python](https://github.com/soren-n/minigun-py), ported to
this crate: the same model, the same runner flags and reports, and
examples written for Rust.

For motivation on why you should use a QuickCheck-like system for
testing, we recommend watching the following videos:

- [Computerphile ft. John Hughes - Code Checking Automation](https://www.youtube.com/watch?v=AfaNEebCDos)
- [John Hughes - Testing the Hard Stuff and Staying Sane](https://www.youtube.com/watch?v=zi0rHwfiX1Q)
- [John Hughes - Certifying your car with Erlang](https://vimeo.com/68331689)

If you wish to learn more about the subject beyond this tutorial, we
recommend Jan Midtgaard's
[lecture materials](https://janmidtgaard.dk/quickcheck/index.html). They
are OCaml based but translate easily to other QuickCheck-like libraries,
such as minigun.

# Installation

minigun requires Rust 1.88 or later. Add it as a dev-dependency:

```sh
cargo add --dev minigun
```

Property-based tests run a law hundreds or thousands of times, so they
gain much from optimization. Unless your tests must run unoptimized,
build them at `opt-level = 2`; the opt-level does not change the
overflow checks and debug assertions that the test profile inherits
from the dev profile:

```toml
[profile.test]
opt-level = 2
```

# Introduction

First an overview of the concept and history of property-based testing
and QuickCheck.

## Why do we want to test software?

At first software testing might seem paradoxical: what is the
implementation of a program, if not an expression of the intended
functionality? Why should we write additional code to express the
intended functionality? It seems like a duplicate effort.

From the perspective of a programmer, the discipline of testing and
verification forces us to abstract away the functionality of software
from its implementation details. That is, there might be many possible
implementations of a piece of software, but there should only be one
definition of its functionality.

When authoring production code we care about more than the bare minimum
of providing the intended functionality; we also care about performance
and other runtime characteristics. These additional properties add
complexity to our codebases, which during development *will* be at odds
with functionality. Testing pins down functionality regardless of how it
is optimized or what implementation details are used, such that we can
focus our efforts on the engineering of said implementation details
without losing functionality.

Additionally, having a testing strategy improves the maintainability of
our projects long term, making it possible to make large changes to the
codebase without loss of functionality: confidently upgrading
dependencies, large scale refactoring and rewrites, sometimes even
migrating to another language or platform. It encodes the semantics of
our projects, *what* they are supposed to do, in contrast to *how* they
do it. It becomes part of the documentation of our projects, making it
possible for programmers to come and go without leaving knowledge gaps.

## The problems with unit-testing

Traditionally we do software testing by writing unit tests by hand.
Since it is not tractable to test all input-output cases of a program
(neither to write nor to evaluate them), we instead break these cases
into classes based on some definition of similarity. We then find
representatives within these classes to write tests for, in the hope
that if a test passes for a representative, then the other cases in its
class would pass as well. Notice that this assumption relies on
implementations being well-behaved with regards to these classes; i.e.
that the evaluation of any test case in a given class would traverse
similar or the same code paths.

This leads us to the first problem with hand written unit tests: an
arbitrary implementation of an interface would most likely not be
well-behaved in this way. As such, a representative passing a test does
not give us much confidence; hand written unit tests give a very shallow
level of testing.

The second problem with hand written unit tests is that they become a
ball and chain around the interfaces of the programs we are developing;
they make it difficult to refactor them (which we often need to do
during development) because we need to rewrite a lot of unit tests
whenever we do. This incentivizes us to either try to define good
interfaces and tests prior to implementation, a.k.a. waterfall, or to
wait with testing altogether until we are much further with the
development, again not agile.

## Property-based testing is the solution

The solution to the first problem is to realize that the aforementioned
test case classes simply *are* the properties that our specifications
are composed of, and that the representatives should be automatically
and randomly selected rather than hand picked as a fixed set. This is
property-based testing in a nutshell.

Ideally we should formally verify our software against the specification
rather than test it, e.g. in Coq or some other proof assistant; however
this is still quite time consuming, and as such is still mostly reserved
for critical or foundational systems. It also requires a different
skillset from what most programmers have, and often programmers are not
even aware this is a possibility.

Property-based testing serves as a practical approximation of what we
do in formal verification. The random selection of test cases means
that with each evaluation of our testing strategy, we grow more
confident in our implementation as more cases are shown to be covered.

Regarding the second problem, property-based testing does not
definitively solve it; in general it is not solvable, we cannot avoid
having to write *some* testing code. But property-based testing does
alleviate the second problem, since we end up writing *much less*
testing code; as such refactoring it or entirely scrapping it is less
painful.

## QuickCheck

QuickCheck is a library and REPL for property-based testing. The initial
design and the first implementation were authored in
[Haskell](https://github.com/nick8325/quickcheck) by
[Koen Claessen](https://www.cse.chalmers.se/~koen/) and
[John Hughes](https://www.cse.chalmers.se/~rjmh/) at Chalmers
University, with initial release in 1999.

Implementations of QuickCheck-like libraries are now available for all
major and mainstream
[programming languages](https://en.wikipedia.org/wiki/QuickCheck). Some
of them test interfaces written in other languages than their own; watch
the presentations linked to earlier, where C interfaces were tested in
Erlang.

QuickCheck implements utilities for working with the following two
concepts:

- **Generation.** The library provides random instance generators for
  the built-in types of the target language, such as integers, floats,
  strings and collections, as well as combinators for users to define
  generators of their own.
- **Shrinking.** Since a randomly generated input can be quite large,
  and it is only a small or specific part of the input that causes the
  failure, the failing input is iteratively shrunk until a smallest
  failing input is found. Again, the library provides shrinkers of the
  built-in types, as well as combinators for shrinkers of your own.

In minigun these two concepts are joined under one type,
[`Generator<T>`](crate::Generator): a generator draws values together
with their shrink trees. Counterexamples are printed with their `Debug`
text.

Every example in this tutorial is a file under
`minigun/src/tutorial/examples` in the repository: a complete program,
except the test module of Running tests. Each is compiled here as a
doctest (the programs run, except the filesystem fixtures example, which
is compile-checked here so running doctests leaves no permanent
directory behind), and each specification is evaluated by minigun's own
test suite, so the tutorial cannot drift from the library.

# Basic usage

Let us start with a simple example where we define a law for an
interaction between vector concatenation, vector length and integer
addition, and a `main` that checks the implementation of those
interfaces against the specification.

