#!/usr/bin/env bash
# The consumer smoke test, run by CI: the README's example as a user's
# harness target, check() inside #[test]s, the libtest flags cargo passes
# to every target, and the error for a filter that matches no property.
set -euo pipefail
cd "$(dirname "$0")"

# The README's rust block that calls minigun::main! is its
# tests/props/main.rs.
mkdir -p tests/props
awk '
  /^```rust$/ { on = 1; block = ""; next }
  /^```$/ && on { on = 0; if (block ~ /minigun::main!/) { printf "%s", block; exit } }
  on { block = block $0 "\n" }
' ../../README.md > tests/props/main.rs
if ! grep -q 'minigun::main!' tests/props/main.rs; then
  echo "the README has no rust block calling minigun::main!" >&2
  exit 1
fi

# Clippy's pedantic lints pass on the README's example and this crate,
# as a user's CI may require.
cargo clippy --all-targets -- -D warnings -W clippy::pedantic

cargo test --test props | tee props.log
grep -qx 'Tests: PASS' props.log

# Every target, with a flag libtest's help spells this way.
cargo test -- --no-capture | tee all.log
grep -qx 'Tests: PASS' all.log
grep -q 'test result: ok. 3 passed' all.log

# A failing check points at the test that called it: the last check( in
# src/lib.rs, in sorted_set_keeps_its_length.
line=$(grep -n 'minigun::check(' src/lib.rs | tail -1 | cut -d: -f1)
cargo test --lib sorted_set_keeps_its_length -- --no-capture 2>&1 | tee check.log
grep -q "panicked at src/lib.rs:$line:" check.log

# A filter naming a unit test runs with --lib, and fails the harness
# target without it, saying how to run one target.
cargo test --lib sorted_set_of_nothing | tee lib.log
grep -q 'test result: ok. 1 passed' lib.log
if cargo test sorted_set_of_nothing > filter.log 2>&1; then
  echo "a filter matching no property passed the harness target" >&2
  exit 1
fi
grep -q 'add --lib or --test NAME' filter.log
echo "smoke: PASS"
