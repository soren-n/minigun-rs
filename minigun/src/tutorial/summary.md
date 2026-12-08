
# Summary

Let us end this tutorial with a brief summary of what we covered:

- Why we want to do testing, and what the problems are.
- What property-based testing is, and what problems it solves.
- QuickCheck is a conceptual framework for property-based testing, and
  minigun is an instantiation of it.
- How to define basic specifications, and run them with the runner
  (threads, process isolation and timeouts) or `check`.
- How to compose specifications.
- How to abstract over specifications.
- How to make generators and shrinkers of your own.
- Bounded domains, preconditions and declaring effort.
- How to look at the test data with examples, labels and coverage
  requirements.
- Modeling, and testing systems with mutable state.
- Testing nondeterministic systems by generating random orders of
  operations.
- Filesystem fixtures, and running specifications from your own tools.

Moving on from this tutorial, please:

- Consult the [crate documentation](crate) to see what else is in
  minigun's toolbox.
- [File an issue](https://github.com/soren-n/minigun-rs/issues) if you
  find anything that is broken or missing!

**Happy testing!**
