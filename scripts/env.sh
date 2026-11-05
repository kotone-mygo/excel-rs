#!/bin/sh
# Shared cargo environment, sourced by scripts/check.sh and scripts/cargo.sh.
#
# The harness may export CARGO_TARGET_DIR pointing at a read-only cache, which
# makes every cargo command die at the build lock. Fall back to the repo target
# so the pre-commit hook and direct cargo invocations keep working.
if [ -n "${CARGO_TARGET_DIR:-}" ] && [ -d "$CARGO_TARGET_DIR" ] && [ ! -w "$CARGO_TARGET_DIR" ]; then
    _root=$(git rev-parse --show-toplevel 2>/dev/null) || _root=$(pwd)
    printf 'cargo: %s is not writable; using %s/target\n' "$CARGO_TARGET_DIR" "$_root" >&2
    CARGO_TARGET_DIR="$_root/target"
    export CARGO_TARGET_DIR
fi
