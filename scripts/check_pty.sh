#!/bin/sh
# Rendered-screen acceptance: build the debug binary, then drive every case in
# tmux. Each case declares its own terminal size and argv (`startup_size`/
# `startup_sizes`, `startup_arguments`), so `--all` is a full run with nothing
# to remember per case.
#
# Takes about six minutes, so CI runs it and the pre-commit hook does not.
# Release verification passes the unpacked binary instead of building one:
#   ./scripts/check_pty.sh --bin <dir>/excel-rs
#
# The run streams to target/check_pty.log and only the tail reaches the
# terminal: a pipe buffers, so a stuck run and a slow one used to look alike.
# CI keeps the log as the artefact; `tail -3 target/check_pty.log` is the way
# to watch a background run.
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
else
    # An unpacked binary need not be newer than the checkout it is verified in.
    set -- "$@" --allow-stale
fi

log=target/check_pty.log
mkdir -p target
status=0
./scripts/pty_accept.py --all scripts/pty_cases "$@" >"$log" 2>&1 || status=$?
tail -n 25 "$log"
echo "check_pty: full log in $log"
exit "$status"
