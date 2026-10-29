# Coding Standards

Judgement calls for the reviewer. Mechanical checks (formatting, naming,
`approx_constant`) are gated by CI and the pre-commit hook, not restated here.

## Commit seam (`src/app.rs`)

- Every mutation that enters the undo stack goes through the commit entry
  point: pre-snapshot, closure, stale diff, one recalc, post-snapshot,
  history. Every command that enters the undo stack owns its
  workbook/sheet/cursor change inside the closure; a no-op path that leaves
  file content unchanged may finish its own mode/buffer/cursor outside the
  seam because it records no history.
- Never write an unsaved flag. Unsaved state is derived by comparing current
  file content with the last-saved baseline; `is_dirty()` is the only query.
  The status line reads it every frame.
- Never call recalc from a command. The commit seam is the only caller; the
  stale set comes from its before/after diff, never from an address set the
  command reports.
- A failing command must leave the workbook unchanged.
- File content is sheet names, sheet order and every cell's formula text and
  value. Column width, row height, wrap and viewport are view state and never
  reach the file (ADR-0013).

## Numeric prefix lifecycle (`src/app.rs`)

- Default-discard: keys that don't consume the pending count route through
  `discard_count()`. Only repeatable motions call `take_repeat()`, and only
  absolute jumps go through `go_absolute()`.
- One helper per repeated shape: `move_cursor_repeat`,
  `repeat_word_motion`, `go_absolute`. A third copy of a consume/discard
  pattern is the signal to extract, not duplicate.

## Structural changes (`src/structural.rs`)

- Operations that move rows or columns, or rename a sheet, go through
  `src/structural.rs`. It owns the reference rewrite and the geometry shift;
  it does not mark stale or recalc, because the commit seam owns both
  (ADR-0013). `model` keeps cells, sizes and the moving primitives.
- `model` never reads or rewrites formula text. Reference syntax lives in
  `formula`; the paste path shifts clipboard formulas before `paste_clipboard`.
- A new structural operation is one entry in `StructuralChange`, not a new
  per-sheet loop. Cursor moves reuse `StructuralShift::map_row`/`map_col`.

## Help directory (`src/vim.rs`)

- Keep `help_entries()` `key` values stable; only amend `desc`. Renaming a
  key breaks `help_directory_covers_*` in `src/app.rs` and the overlay counts
  in `src/ui.rs`.

## Glossary

- Name domain concepts with `GLOSSARY.md` terms (`儲存格`, `格游標`,
  `文字游標`, `列`/`欄`). A term the glossary marks `_Avoid_` is a breach when
  it names the concept (a type, field, function, command or UI label).
  Technical prose that describes a measurement or mechanism — for example
  「顯示寬度」 for terminal columns — is not a naming breach; the avoid list
  targets the domain term (`欄寬`).
