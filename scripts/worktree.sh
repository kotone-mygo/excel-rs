#!/bin/sh
# Per-ticket worktrees for spec work (docs/agents/spec-workflow.md).
#
#   ./scripts/worktree.sh add <n> <slug> <base>   # .worktrees/<n> on ticket/<n>-<slug>
#   ./scripts/worktree.sh rm [-f] <n>...          # remove worktrees, keep branches
#
# `add` links the primary worktree's `.agents` in and keeps `.git/info/exclude`
# current. The exclude step is load-bearing: `.gitignore` has `.agents/`, which
# matches directories only, so the skills symlink itself shows up as untracked
# in every worktree without it. Removal forces past that symlink after checking
# the worktree is clean.
set -eu

root=$(git rev-parse --show-toplevel)
cd "$root"
worktrees=$root/.worktrees
exclude=$(git rev-parse --git-path info/exclude)
case $exclude in /*) ;; *) exclude=$root/$exclude ;; esac

exclude_line() {
    grep -qxF "$1" "$exclude" 2>/dev/null || printf '%s\n' "$1" >>"$exclude"
}

usage() {
    printf 'usage: worktree.sh add <n> <slug> <base> | rm [-f] <n>...\n' >&2
    exit 2
}

cmd=${1:-}
[ -n "$cmd" ] || usage
shift

case $cmd in
add)
    n=${1:?add needs a ticket number}
    slug=${2:?add needs a slug}
    base=${3:?add needs a base branch}
    wt=$worktrees/$n
    if [ -e "$wt" ]; then
        printf 'worktree: %s already exists\n' "$wt" >&2
        exit 1
    fi
    mkdir -p "$worktrees"
    git worktree add "$wt" -b "ticket/$n-$slug" "$base"
    ln -sfn "$root/.agents" "$wt/.agents"
    exclude_line '.worktrees/'
    exclude_line '.agents'
    ;;
rm)
    force=""
    if [ "${1:-}" = "-f" ]; then
        force=1
        shift
    fi
    [ $# -gt 0 ] || usage
    for n in "$@"; do
        wt=$worktrees/$n
        case $wt in
        "$worktrees"/*) ;;
        *)
            printf 'worktree: refusing path %s\n' "$wt" >&2
            exit 1
            ;;
        esac
        if [ ! -d "$wt" ]; then
            printf 'worktree: no such worktree: %s\n' "$wt" >&2
            exit 1
        fi
        if [ -z "$force" ] && [ -n "$(git -C "$wt" status --porcelain)" ]; then
            printf 'worktree: %s is dirty; commit or pass -f\n' "$wt" >&2
            exit 1
        fi
        git worktree remove --force "$wt"
        printf 'worktree: removed %s\n' "$wt"
    done
    ;;
*)
    usage
    ;;
esac
