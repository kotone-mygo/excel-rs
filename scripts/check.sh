#!/bin/sh
# Repo check command: formatting, clippy (every warning is an error), tests,
# and the script self-tests. The pre-commit hook and CI run this same command.
#
# Every stage streams to target/check.log; a failure prints the tail and names
# the stage, and a success ends with the verdict to quote ("check.sh: green —
# 1617 tests"). `grep 'test result' target/check.log` has the per-binary counts.
set -eu
root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
. "$root/scripts/env.sh"
cd "$root"

log=target/check.log
mkdir -p target
: >"$log"

report() {
    tail -n 60 "$log"
    printf 'check.sh: FAILED — %s (full log: %s)\n' "$1" "$log" >&2
    exit 1
}

cargo fmt -- --check >>"$log" 2>&1 || report "cargo fmt -- --check"
cargo clippy --all-targets -- -D warnings >>"$log" 2>&1 || report "cargo clippy"
cargo test --quiet >>"$log" 2>&1 || report "cargo test"
# The spec checklist ticker is the oracle the reviewer trusts, so a silent
# regression there would pass every Rust check; `scripts/*_test.py` covers it.
for test in scripts/*_test.py; do
    [ -e "$test" ] || continue
    python3 "$test" >>"$log" 2>&1 || report "$test"
done
# A duplicated comment line is what a copy-paste rewrite leaves behind and no
# other check can see; this lints the diff being committed (empty in CI).
./scripts/diff_lint.py --staged >>"$log" 2>&1 || report "diff_lint.py (staged)"

cargo_tests=$(awk '/^test result:/ { passed += $4 } END { print passed + 0 }' "$log")
self_tests=$(awk '/^Ran [0-9]+ tests/ { total += $2 } END { print total + 0 }' "$log")
printf 'check.sh: green — %s tests, %s script self-tests\n' "$cargo_tests" "$self_tests"
