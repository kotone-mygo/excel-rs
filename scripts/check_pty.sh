#!/bin/sh
# Rendered-screen acceptance: build the debug binary, then drive every case in
# tmux. Each case declares its own terminal size and argv (`startup_size`/
# `startup_sizes`, `startup_arguments`), so `--all` is a full run with nothing
# to remember per case.
#
# Takes about six minutes, so CI runs it and the pre-commit hook does not.
# Release verification passes the unpacked binary instead of building one:
#   ./scripts/check_pty.sh --bin <dir>/excel-rs
set -eu
root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
. "$root/scripts/env.sh"
cd "$root"

for argument in "$@"; do
    case "$argument" in
        --bin|--bin=*) build=no ;;
    esac
done
if [ "${build:-yes}" = yes ]; then
    ./scripts/cargo.sh build
fi

exec ./scripts/pty_accept.py --all scripts/pty_cases "$@"
