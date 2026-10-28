#!/bin/sh
# Repo check command: formatting, scoped clippy lints, dead code, tests.
# The harness may export a read-only CARGO_TARGET_DIR; fall back to the repo
# target so the pre-commit hook still works in that environment.
set -eu
root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$root"
if [ -n "${CARGO_TARGET_DIR:-}" ] && [ -d "$CARGO_TARGET_DIR" ] && [ ! -w "$CARGO_TARGET_DIR" ]; then
    echo "check: $CARGO_TARGET_DIR is not writable; using $root/target" >&2
    CARGO_TARGET_DIR="$root/target"
    export CARGO_TARGET_DIR
fi
cargo fmt -- --check
cargo clippy --all-targets -- -D nonstandard-style -D clippy::approx_constant -D dead_code
cargo test --quiet
