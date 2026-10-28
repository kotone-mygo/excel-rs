# Coding Standards

Judgement calls for the reviewer. Mechanical checks (formatting, naming,
`approx_constant`) are gated by CI and the pre-commit hook, not restated here.

## Numeric prefix lifecycle (`src/app.rs`)

- Default-discard: keys that don't consume the pending count route through
  `discard_count()`. Only repeatable motions call `take_repeat()`, and only
  absolute jumps go through `go_absolute()`.
- One helper per repeated shape: `move_cursor_repeat`,
  `repeat_word_motion`, `go_absolute`. A third copy of a consume/discard
  pattern is the signal to extract, not duplicate.

## Structural changes (`src/structural.rs`)

- Operations that move rows or columns, or rename a sheet, go through
  `src/structural.rs`. It owns the reference rewrite, the workbook-wide stale
  marking and the recalc; `model` keeps cells, sizes and the moving primitives.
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
