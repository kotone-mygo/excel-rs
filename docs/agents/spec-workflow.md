# Spec work and delegation

Rules for multi-ticket spec work. They keep subagent workspaces usable and the
waiting cheap. These repo rules take precedence over generic skill defaults
when they conflict (for example, `implement-spec`'s instruction to save notes
outside the repo).

## Scratch notes

- Put per-spec notes in `.scratch/<spec>/` in the **primary worktree** (the one
  where `.agents/` exists).
- Do not use `/tmp`: the harness may reset it between tool calls, and worktree
  subagents do not share it.
- Give subagents the absolute path to the primary worktree's note, e.g.
  `<primary>/.scratch/50-viewport/NOTES.md`.
- `.scratch/<spec>/` is session scratch; do not commit it. Add it to
  `.git/info/exclude` if it shows up in `git status`.

## Worktrees

`git worktree` checks out tracked files only. `.agents/` is gitignored, so a new
worktree has no local skills and `Skill("tdd")` is unavailable there. Link the
primary worktree's skills into each new worktree:

```sh
primary=/path/to/excel-rs   # primary worktree
worktree=$primary/.worktrees/52
mkdir -p "$primary/.worktrees"
git worktree add "$worktree" -b ticket/52-viewport-module integration/50-viewport
ln -s "$primary/.agents" "$worktree/.agents"
```

`.worktrees/` is not ignored by the repo; add it to `.git/info/exclude`.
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
lines. Give it to every implementer and to the Spec reviewer; the reviewer
reports any unticked line.

## Checks

Run `./scripts/check.sh` from the repo root. The pre-commit hook uses it, and it
falls back to the repo `target/` when the inherited `CARGO_TARGET_DIR` is
read-only. If hooks are not active in a clone, run
`git config core.hooksPath .githooks`.
