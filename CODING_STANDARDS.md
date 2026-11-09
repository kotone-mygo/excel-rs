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

## Load seam (`src/load.rs`)

- Workbook assembly policy — empty-Workbook fallback, `MAX_SHEETS`, per-sheet
  tolerance and summary merging — lives only in `load::assemble`. A format
  module supplies sheet names and one sheet at a time through `load::Source`;
  it must not build a `Workbook` or re-check the cap.
- A new format is one source (`sheet_names` + `read_sheet`) and one row in the
  `io` dispatcher. `read_sheet` returning `Err` (currently `LoadError::Sheet`)
  means "blank this sheet", not "fail the open"; per-sheet tolerance is the
  shell's decision.
- Non-xlsx formulas go through `load::load_formula_cell` after normalisation.
  xlsx keeps its direct `Formula::new` path (ADR-0025, ADR-0028).
- `load` must not depend on `io` or on any format module; the dependency test
  pins it. The sheet cap is checked before any sheet is read. This direction
  applies to production code; `#[cfg(test)]` modules may still use `io`'s
  fixture helpers, writer and dispatch entry until the test-support pass
  (card 02).
- `io` owns extension dispatch, container sniffing, mismatch escalation,
  writing, autosave and recovery. Read errors are `load::LoadError`; write and
  filesystem-cleanup errors are `io::IoError`.

## Test surface（測試面）

- Behavior tests live in the crate-root `#[cfg(test)]` `tests` module
  (`src/tests.rs` index + one `src/tests/<area>.rs` per area), with the shared
  `Harness`, helpers and fixtures in `src/test_support.rs`; both sit outside
  `app`, and `app` keeps only the single internal seam test. Tests must not
  read `AppState` fields or call private helpers (ADR-0015).
- `test_support` must not import `io`, `format`, `load` or a format module;
  `test_support_has_no_format_dependency` pins it. Keep one area per file and do
  not split a `// ----` block across modules.
- Each block of a test module opens with `// ---- <名稱>（#<issue>） ----` so
  `grep -rn '^// ----' src/tests src/test_support.rs` reads as the index. Name the feature,
  or the helper group when the block is shared plumbing, and cite the issue when
  the block belongs to one. Add `：<一句>` after the name only when the name
  alone would under-specify the block.
- When a test already asserts the rendered screen, assert the facts the screen
  shows through the status line or grid (`buffer_text()`): address, mode,
  selection, `[+]`, pending digits, status message, visible cells, help
  overlay. Pre-render assertions and facts the screen cannot show use a named
  observation query. Screen-first is a preference at the screen seam, not a
  rule that every screen fact must be read from the buffer.
- Stage state with keys and existing commands (`press`/`paste`, `set_vim`,
  `toggle_wrap`). For states a user cannot reach, use the `Harness` scenario
  hooks (`place_cursor`, `stage_cell`/`stage_cell_in`,
  `stage_col_width`/`stage_col_width_in`, `stage_viewport_anchor`,
  `stage_file_path`, `recalc_for_test`).
- Never add a public field or promote a private helper for a test. Observation
  queries are read-only crate-visible methods on `AppState`; new ones are
  test-only, and a new fact gets a named query before it gets a test. Do not
  return mutable references or mirror fields in an `observe()` struct.
- `AppState::render_frame` is the only frame step shared by `run_loop` and
  `Harness::render`; do not add a second clear/draw path for tests.

## Help directory (`src/vim.rs`)

- Keep `help_entries()` `key` values stable; only amend `desc`. Renaming a
  key breaks `help_directory_covers_*` in `src/vim.rs` and the overlay counts
  in `src/ui.rs`.

## Glossary

- Name domain concepts with `GLOSSARY.md` terms (`儲存格`, `格游標`,
  `文字游標`, `列`/`欄`). A term the glossary marks `_Avoid_` is a breach when
  it names the concept (a type, field, function, command or UI label).
  Technical prose that describes a measurement or mechanism — for example
  「顯示寬度」 for terminal columns — is not a naming breach; the avoid list
  targets the domain term (`欄寬`).
