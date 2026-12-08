// The tutorial, ported from minigun-py's: each section is a markdown
// file, and each example a complete program, shown here and run as a
// doctest, and run by the self-test module `examples`. A section's file
// holds the text up to the next example.
#![doc = include_str!("tutorial/introduction.md")]
#![doc = concat!(
    "```rust\n",
    include_str!("tutorial/examples/basic.rs"),
    "```\n"
)]
#![doc = include_str!("tutorial/basic.md")]
#![doc = concat!(
    "```rust\n",
    include_str!("tutorial/examples/lists.rs"),
    "```\n"
)]
#![doc = include_str!("tutorial/running.md")]
#![doc = concat!(
    "```rust\n",
    include_str!("tutorial/examples/composition.rs"),
    "```\n"
)]
#![doc = include_str!("tutorial/composition.md")]
#![doc = concat!(
    "```rust\n",
    include_str!("tutorial/examples/templates.rs"),
    "```\n"
)]
#![doc = include_str!("tutorial/templates.md")]
#![doc = concat!(
    "```rust\n",
    include_str!("tutorial/examples/refine_map.rs"),
    "```\n"
)]
#![doc = include_str!("tutorial/refine_map.md")]
#![doc = concat!(
    "```rust\n",
    include_str!("tutorial/examples/refine_bind.rs"),
    "```\n"
)]
#![doc = include_str!("tutorial/refine_bind.md")]
#![doc = concat!(
    "```rust\n",
    include_str!("tutorial/examples/refine_choice.rs"),
    "```\n"
)]
#![doc = include_str!("tutorial/refine_choice.md")]
#![doc = concat!(
    "```rust\n",
    include_str!("tutorial/examples/custom_generator.rs"),
    "```\n"
)]
#![doc = include_str!("tutorial/custom_generator.md")]
#![doc = concat!(
    "```rust\n",
    include_str!("tutorial/examples/domains.rs"),
    "```\n"
)]
#![doc = include_str!("tutorial/domains.md")]
#![doc = concat!(
    "```rust\n",
    include_str!("tutorial/examples/preconditions.rs"),
    "```\n"
)]
#![doc = include_str!("tutorial/preconditions.md")]
#![doc = concat!(
    "```rust\n",
    include_str!("tutorial/examples/distribution.rs"),
    "```\n"
)]
#![doc = include_str!("tutorial/distribution.md")]
#![doc = concat!(
    "```rust\n",
    include_str!("tutorial/examples/modeling.rs"),
    "```\n"
)]
#![doc = include_str!("tutorial/modeling.md")]
#![doc = concat!(
    "```rust\n",
    include_str!("tutorial/examples/stateful.rs"),
    "```\n"
)]
#![doc = include_str!("tutorial/stateful.md")]
#![doc = concat!(
    "```rust\n",
    include_str!("tutorial/examples/nondeterminism.rs"),
    "```\n"
)]
#![doc = include_str!("tutorial/nondeterminism.md")]
// Compile-checked here and evaluated under an isolated fixture root by the
// self-tests, so running doctests leaves no permanent directory behind.
#![doc = concat!(
    "```rust,no_run\n",
    include_str!("tutorial/examples/fixtures.rs"),
    "```\n"
)]
#![doc = include_str!("tutorial/fixtures.md")]
#![doc = concat!(
    "```rust\n",
    include_str!("tutorial/examples/programmatic.rs"),
    "```\n"
)]
#![doc = include_str!("tutorial/summary.md")]
