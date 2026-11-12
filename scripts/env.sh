#!/bin/sh
# Shared cargo environment, sourced by scripts/check.sh and scripts/cargo.sh.
#
# The harness may make cargo's caches read-only:
# - CARGO_TARGET_DIR can point at a read-only cache, which makes every cargo
#   command die at the build lock. Fall back to the repo target.
# - ~/.cargo can be a read-only mount, which breaks fetching a crate or git
#   dependency missing from its cache. Fall back to the repo's .cargo-home
#   (not target/cargo-home: `cargo clean` must not take the registry with it).
_root=$(git rev-parse --show-toplevel 2>/dev/null) || _root=$(pwd)

_cargo_home=${CARGO_HOME:-${HOME:-/nonexistent}/.cargo}
if [ ! -w "$_cargo_home" ]; then
    printf 'cargo: %s is not writable; using %s/.cargo-home\n' "$_cargo_home" "$_root" >&2
    CARGO_HOME="$_root/.cargo-home"
    export CARGO_HOME
    mkdir -p "$CARGO_HOME"
fi

if [ -n "${CARGO_TARGET_DIR:-}" ] && [ -d "$CARGO_TARGET_DIR" ] && [ ! -w "$CARGO_TARGET_DIR" ]; then
    printf 'cargo: %s is not writable; using %s/target\n' "$CARGO_TARGET_DIR" "$_root" >&2
    CARGO_TARGET_DIR="$_root/target"
    export CARGO_TARGET_DIR
fi
