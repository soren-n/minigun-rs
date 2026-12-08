#!/usr/bin/env bash
# The consumer smoke test, run by CI: the README's example as a user's
# harness target, check() inside #[test]s, check_with's regressions file,
# main!'s regressions directory recorded and replayed, process mode with
# crash shrinking and regressions replay, the libtest flags cargo passes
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
rm -rf target/smoke-main-regressions target/smoke-process-regressions
cargo test -- --no-capture | tee all.log
grep -qx 'Tests: PASS' all.log
grep -q 'test result: ok. 6 passed' all.log

# Optional ecosystem features compile cleanly under pedantic clippy and pass.
cargo clippy --features ecosystem --all-targets -- -D warnings -W clippy::pedantic
cargo test --features ecosystem --lib optional_ecosystem_features_work_for_consumers | tee eco.log
grep -q 'test result: ok. 1 passed' eco.log

# A failing check points at the test that called it: the last check( in
# src/lib.rs, in sorted_set_keeps_its_length.
line=$(grep -n 'minigun::check(' src/lib.rs | tail -1 | cut -d: -f1)
cargo test --lib sorted_set_keeps_its_length -- --no-capture 2>&1 | tee check.log
grep -q "panicked at src/lib.rs:$line:" check.log

# check_with records a failure in its regressions file, and the next run
# replays it.
rm -rf target/smoke-regressions
cargo test --lib keeps_its_length_recorded -- --no-capture | tee record.log
grep -q 'RECORDED \[check\] a sorted set keeps the length, recorded in' record.log
test -f target/smoke-regressions/length.json
cargo test --lib keeps_its_length_recorded -- --no-capture | tee replay.log
grep -q 'It replays a recorded failure' replay.log
if grep -q 'RECORDED' replay.log; then
  echo "a replayed failure was recorded again" >&2
  exit 1
fi

# main!'s regressions directory: a run without --regressions records,
# and the next one replays.
rm -rf target/smoke-main-regressions
if SMOKE_FAIL=1 cargo test --test replayed > main-record.log 2>&1; then
  echo "the failing replayed target passed" >&2
  exit 1
fi
grep -q 'Recorded in target/smoke-main-regressions/sets.json' main-record.log
if SMOKE_FAIL=1 cargo test --test replayed > main-replay.log 2>&1; then
  echo "the replayed target passed" >&2
  exit 1
fi
grep -q 'It replays a recorded failure' main-replay.log
grep -q '(1 replayed, 0 attempts' main-replay.log
# A file named after no module, as a renamed module leaves, fails the run.
mv target/smoke-main-regressions/sets.json target/smoke-main-regressions/old.json
if cargo test --test replayed > main-renamed.log 2>&1; then
  echo "a file of no module passed the replayed target" >&2
  exit 1
fi
grep -q 'test modules the run does not define: "old.json"' main-renamed.log
rm -rf target/smoke-main-regressions

# Process mode: CLI --worker-mode processes on props, plus crash shrinking,
# captured output, and regressions record+replay on crashes.
cargo test --test props -- --worker-mode=processes --output quiet | tee proc-props.log
grep -qx 'Tests: PASS' proc-props.log
rm -rf target/smoke-process-regressions
if SMOKE_CRASH=1 cargo test --test crashes -- --seed 19 > crash-record.log 2>&1; then
  echo "the crashing target passed" >&2
  exit 1
fi
grep -q 'Recorded in target/smoke-process-regressions/boom.json' crash-record.log
grep -q 'Captured output' crash-record.log
grep -q 'SMOKE_BOOM_STDOUT x=10' crash-record.log
if SMOKE_CRASH=1 cargo test --test crashes -- --seed 99 > crash-replay.log 2>&1; then
  echo "the replayed crashing target passed" >&2
  exit 1
fi
grep -q 'It replays a recorded failure' crash-replay.log
grep -q '(1 replayed, 0 attempts' crash-replay.log
rm -rf target/smoke-process-regressions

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
