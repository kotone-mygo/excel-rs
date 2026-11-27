# Spec work and delegation

Rules for multi-ticket spec work. They keep subagent workspaces usable and the
waiting cheap. These repo rules take precedence over generic skill defaults
when they conflict (for example, `implement-spec`'s instruction to save notes
outside the repo).

## Scratch notes

- Put per-spec notes in `.scratch/<spec>/` in the **primary worktree** (the one
  where `.agents/` exists). `<spec>` is the issue number plus a slug —
  `.scratch/108-range-edit/` — so the next session finds it by number.
- The spec and its tickets stay in the issue tracker. A `SPEC.md` or `tickets/`
  copy under `.scratch/` is a snapshot; the issue wins.
- Give subagents the absolute path to the primary worktree's note, e.g.
  `<primary>/.scratch/50-viewport/NOTES.md`.
- `.scratch/<spec>/` is session scratch; do not commit it. Add it to
  `.git/info/exclude` if it shows up in `git status`.

## Worktrees

`git worktree` checks out tracked files only. `.agents/` is gitignored, so a new
worktree has no local skills and `Skill("tdd")` is unavailable there. Create
worktrees with the repo script; it links the primary worktree's skills in and
keeps `.git/info/exclude` current:

```sh
./scripts/worktree.sh add 52 viewport-module integration/50-viewport
./scripts/worktree.sh rm 52        # -f when the worktree is dirty
```

Notes stay in the primary worktree; pass their absolute path, do not copy them.
If a skill is still unavailable, say so in the report and use the existing
suite as the characterization contract for behaviour-preserving refactors.

## Waiting for subagents

- Dispatch the subagent, then end the turn and wait for the completion notice.
- Do not poll `list_agents`, `git status`, or file mtimes while it works.
- At most one `send_message` checkpoint if a long run needs steering.
- Use a bounded wait only when no independent work is left; repeated status
  calls are the expensive failure mode.

## Spec checklist

Before implementing a spec, write `.scratch/<spec>/CHECKLIST.md` with its
Implementation Decisions, Testing Decisions and explicit deletions as tickable
lines, grouped by ticket. Give it to every implementer and to the Spec reviewer;
the reviewer reports any unticked line.

The implementer ticks the lines it covered, in the primary worktree's copy,
before reporting done — while the rename or the changed approach is still in
view. Ticking stays with the implementers; the orchestrator reads what is left
with `grep -c '^- \[ \]'`.

Tick with `./scripts/tick.py <checklist> [--section TEXT] <pattern>...`: it
ticks the items whose marker line contains every pattern, prints what moved,
and exits non-zero when a pattern matches nothing, so a typo cannot pass as a
no-op. Ticking every open item needs `--all`; an empty pattern list is a usage
error, so a forgotten pattern cannot check off a whole spec. `--list` prints
what is still open in scope.

## Checks

The rule is in `AGENTS.md` § Checks. If hooks are not active in a clone, run
`git config core.hooksPath .githooks`.

## Rendered-screen acceptance

`TestBackend` assertions cannot see layout, wrap, spill, overlay or cursor bugs.
`./scripts/check_pty.sh` builds the debug binary and drives **every** case in
`scripts/pty_cases/` in tmux (about six minutes); CI runs it, the pre-commit
hook does not. A single case is `./scripts/pty_accept.py <case>`; start one from
`scripts/pty_cases/smoke.py`, and read the pane with its
`cell`/`row`/`status`/`columns` helpers, `click` for a pointer event, and
`styled_screen()` with `style_at`/`cell_style`/`header_style` for the fg, bg,
bold, reverse and underline a terminal actually paints (`screen_ansi`/`raw_row`
when a case needs the raw escapes).

The runner drives `target/debug/excel-rs` and refuses a binary older than the
newest `src/**/*.rs`, so a verdict always names a fresh binary; `check_pty.sh`
builds first, and release verification passes `--bin` (which implies
`--allow-stale`). The suite writes `target/check_pty.log`: read a background run
with `tail -3 target/check_pty.log`, not `| tail` — a pipe buffers, so a stuck
run and a slow one look alike.

A case declares its own launch environment so a batch run needs nothing
remembered: `startup_size()`/`startup_sizes()` for a terminal width whose
layout it pins, and `startup_arguments()` for a fixture. `--size`/`--args`
override them for one-off debugging.

Run `./scripts/check_pty.sh` before closing a spec that changes what the
terminal draws, and cite the case path from the ADR's acceptance note. A case
that only holds at one width says so in `startup_sizes()`, not in ADR prose.
A fixture that can make one row taller than one display line asserts frame
structure — the frozen gutter's row numbers and every line of the divider
column — not a fixed line index: see `freeze_panes.py`'s `_assert_frame`.

## Landing the spec

Finish by reporting the integration branch and closing the tickets. Merging to
`main` and pushing are the user's call: do them only when the request asked for
them.

`./scripts/spec_close.py <ticket>... --spec <issue> --integration <branch>`
writes the closure comments with the merge commits, the tickets' commits and the
tip already filled in. Add a line under each heading saying what landed, then
re-run with `--dry-run` to check the bodies and `--apply` to post them.
