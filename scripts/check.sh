#!/bin/sh
# Repo check command: formatting, clippy (every warning is an error), tests.
# The pre-commit hook and CI run this same command.
set -eu
root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
. "$root/scripts/env.sh"
cd "$root"
cargo fmt -- --check
cargo clippy --all-targets -- -D warnings
cargo test --quiet
