#!/bin/sh
# Repo check command: formatting, clippy (every warning is an error), tests,
# and the script self-tests. The pre-commit hook and CI run this same command.
set -eu
root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
. "$root/scripts/env.sh"
cd "$root"
cargo fmt -- --check
cargo clippy --all-targets -- -D warnings
cargo test --quiet
# The spec checklist ticker is the oracle the reviewer trusts, so a silent
# regression there would pass every Rust check; `scripts/*_test.py` covers it.
for test in scripts/*_test.py; do
    [ -e "$test" ] || continue
    python3 "$test"
done
