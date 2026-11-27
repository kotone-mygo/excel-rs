## Agent skills

### Issue tracker

Issues live in GitHub Issues for kotone-mygo/excel-rs (via `gh` CLI). See `docs/agents/issue-tracker.md`.

### Triage labels

Using the default five canonical labels (`needs-triage`, `needs-info`, `ready-for-agent`, `ready-for-human`, `wontfix`). See `docs/agents/triage-labels.md`.

### Domain docs

Single-context layout (root `GLOSSARY.md` + `docs/adr/`). See `docs/agents/domain.md`.
Excel is the user's to observe: `docs/agents/excel-observations.md` records what
was actually observed, and a question about Excel's behaviour is a fact to ask
for, never a decision to recommend.

### Numeric prefix

Touching the prefix lifecycle: `NumericPrefix` in `src/prefix.rs`
(`resolve`; `clear` only from the input seams), and `count_use` on the
action enums in `src/vim.rs`. Design rationale:
`.scratch/28-numeric-prefix/exploration.md` and #134.

## Navigation

`docs/agents/module-map.md` — module → job → the symbols to grep, and the
keystroke/open/save/frame paths — before exploring `src/` by hand.

## Editing

`edit` for a single-site change, however many lines the anchor spans: it takes
the literal text, so no shell quoting, and refuses a missing or ambiguous
anchor. `./scripts/replace.py <path>… --old '…' --new '…'` when the same text
changes at several sites (`--count N` / `--all`), for several anchors or files
in one all-or-nothing write (repeat `--old/--new`, name several paths), for a
line range (`--lines A:B`), or when the anchor should not be retyped
(`--old-file`/`--new-file`, the way to pass multi-line CJK). It asserts every
anchor before writing anything, and on a `.rs` inside the crate it refuses a
result rustfmt cannot parse. An inline `python3` `str.replace` is the failure
mode this replaced: it writes the file back unchanged and exits 0.

## Spec work and delegation

Before spec or multi-agent work, read `docs/agents/spec-workflow.md`.

## Scratch and output files

Generated output (reports, logs, diffs) goes in `target/`; per-spec notes go in
the primary worktree's `.scratch/<spec>/` (see `docs/agents/spec-workflow.md`).
Both are gitignored.
`/tmp` is wiped between tool calls, so a file written there is gone by the next
step. Hand files to the user with the `present` tool when the harness has one.
A file another session has to read is Markdown: keep the HTML for the user and
write the twin beside it.

## Checks

`./scripts/check.sh` is fmt + clippy (`-D warnings`) + tests + the
`scripts/*_test.py` self-tests, and the pre-commit hook and CI run it for you: a
commit that fails it is refused with the output, so running it just before a
commit repeats the same work. Iterate with `./scripts/cargo.sh test <filter>`
and let the hook carry the full run; reach for `check.sh` itself when you need
the whole answer before acting on it.
Invoke cargo through `./scripts/cargo.sh` (`build`, `clippy`, `test`, `run`):
the harness may export a read-only `CARGO_TARGET_DIR`, and a bare `cargo` then
dies at the build lock. When `~/.cargo` is read-only, cargo falls back to the
repo's `.cargo-home` (see `scripts/env.sh`).

`./scripts/check_pty.sh` runs every rendered-screen case (tmux, ~6 min); CI
runs it, the hook does not. A change that alters what the grid, status line or
help draws needs one case before the commit —
`./scripts/pty_accept.py scripts/pty_cases/<case>.py`, seconds — and the ADR's
acceptance note names that path. The runner refuses a binary older than the
newest `src/**/*.rs`, and a background suite run writes `target/check_pty.log`:
watch it with `tail -3 target/check_pty.log`, never `| tail` (the pipe buffers,
so a stuck run looks like a slow one).

## Release

Follow `docs/release.md`. Tag-driven releases build a draft first; do not
publish until the runbook's manual verification passes. User-facing known
limitations live in `README.md` §已知限制.

## Commit Conventions

All commit messages must follow the Conventional Commits spec.

Format: `<type>[optional scope]: <description>`

- `type`: `feat`, `fix`, `docs`, `style`, `refactor`, `perf`, `test`, `build`, `ci`, `chore`, `revert`
- `scope` (optional): area affected, e.g. `parser`, `cli`, `deps`. Omit when the change is repo-wide.
- `description`: imperative, lowercase, no trailing period, max ~72 chars. e.g. `add xlsx cell reader`, not `Added...`.
- Body (optional): `WHAT` and `WHY`, wrapped at ~72 chars. Explain motivation, not mechanics.
- Footer (optional): `BREAKING CHANGE: <migration>`, `Refs #<n>`, `Fixes #<n>`.
- Breaking changes: append `!` after type/scope, e.g. `feat(api)!: drop sync reader`, plus a `BREAKING CHANGE:` footer.
- One logical change per commit. Don't mix `feat` + unrelated `fix` or reformatting.
- Merge commits keep git's default subject and are exempt from the format.
- Never amend shared history; use a new commit or `revert: <original subject>`.
- Unpushed commits are not shared history: fold a review fix into its commit
  with `git commit --fixup=<sha>` + `GIT_SEQUENCE_EDITOR=true git rebase -i
  --autosquash <base>`. Never `git reset --mixed` + `git checkout -- .` to
  rebuild them — that discards every other dirty file.

Examples:

- `feat(parser): support merged cells in xlsx`
- `fix(cli): handle missing sheet name gracefully`
- `docs: update usage in README`
- `refactor(api)!: return Result from Workbook::open`
