#!/bin/sh
# Repo cargo entry point: ./scripts/cargo.sh build | clippy | test | run ...
#
# Exists so every cargo invocation gets the same CARGO_TARGET_DIR fallback as
# the repo check command. See scripts/env.sh.
set -eu
. "$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)/env.sh"
exec cargo "$@"
