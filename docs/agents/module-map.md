# Module map

Where things live in `src/`, so a session spends its first steps reading the
right file instead of grepping a 5,000-line one. Symbols are names, not line
numbers: searching `fn assemble` finds the seam again after a refactor, an
offset does not. Rules about *how* to change a seam live in
`CODING_STANDARDS.md`; this file only answers *where*.

A count quoted in a review, an ADR or a commit body comes from
`./scripts/survey.py lines|fns|fields|tests`, not from a hand count — the
2026-11-23 review shipped six wrong ones. `./scripts/doc_refs.py` refuses a
**new** `path:line` reference in these documents and `--list` shows the ones
still standing; the paragraph above is why the ratchet exists.

## Orchestration and input

| Module | Job | Reach for |
|---|---|---|
| `app.rs` | `AppState`: the only orchestrator. Owns the state, the undo stack and the commit seam. | `AppState`, `handle_key`, `handle_paste`, `handle_mouse`, `commit`, `exec_command`, `exec_freeze`, `exec_save`, `render_frame`, `autosave_tick`, `install_document` |
| `main.rs` | Process entry: argv → `cli::Startup` → terminal modes → poll loop. | `main`, `run`, `run_terminal`, `run_loop` |
| `vim.rs` | Modes, key → command translation, the help directory. | `Mode`, `NormalAction`, `SecondKeyAction`, `InsertAction`, `CmdlineAction`, `translate_normal`, `translate_second_key`, `translate_commandline`, `help_entries` |
| `prefix.rs` | Count and second-key prefix lifecycles. | `NumericPrefix`, `CountUse`, `PendingKey` |
| `input.rs` | The one input state: which mode is active, each mode's carried data (editor + range edit, selection anchor, command-line buffer), and every mode transition (ADR-0064). | `Input`, `RangeBlock`, `PendingEdit`, `apply_text_edit` |
| `command.rs` | The colon-command language: the 26 spellings, their argument grammar, the value vocabularies (colour palettes, alignment words, `:set` names; encoding names via `encoding::FileEncoding`), usage copy and grammar errors (ADR-0065). | `parse`, `Request`, `CommandError`, `Setting`, `ColonCommand`, `parse_fill_spec`, `parse_font_spec`, `parse_align_spec` |
| `recovery.rs` | The crash-recovery decision: the pending open's facts, which phase eats the keyboard (三選 or the save-as row), the save-as text and the last error line, and every transition; loading, writing, installing, status and log stay in `app` (ADR-0066). | `Pending`, `Facts`, `Phase`, `SaveAs`, `Decision`, `key`, `fail` |
| `cli.rs` | argv parsing and startup resolution. | `parse_args`, `resolve_startup`, `Invocation`, `Startup`, `UsageError` |
| `config.rs` | Tolerant TOML config. | `Config`, `load`, `parse_tolerant`, `default_path` |

## Model and editing

| Module | Job | Reach for |
|---|---|---|
| `model.rs` | Workbook, worksheet, address, cell, style (fill, font colour, alignment), value, merge and selection primitives. `std` only. | `Workbook`, `Worksheet`, `Address`, `Cell`, `CellStyle`, `Fill`, `FontColour`, `Align`, `Value`, `MergeRect`, `MAX_MERGED_AREA`, `FrozenPanes`, `frozen`, `set_frozen`, `crosses_freeze` |
| `formula.rs` | Formula parse, reference rewriting, dependency graph, recalc. | `parse`, `evaluate`, `recalc`, `RecalcStats`, `reference_sites`, `rewrite_refs`, `Rewrite`, `shift_refs`, `cheat_sheet_lines` |
| `text.rs` | The one definition of display text (formula → cached value, stored non-formula text → raw, else value), its display width (`ratatui::text::Span::raw(s).width()`), hard lines, autofit measure, truncation and line endings. | `cell_text`, `hard_lines`, `autofit_width`, `truncate_to_display_width`, `display_width`, `char_display_width`, `split_at_display_width`, `align_offset`, `normalize_line_endings` |
| `editor.rs` | Insert-mode buffer, text cursor, edit-pane wrapping over a caller-given width (ADR-0062), alignment padding, vertical window, caret. | `Editor`, `EditRow`, `Pane`, `PaneCursor`, `PaneLayout`, `compose`, `ApplyOutcome` |
| `commit.rs` | Commit-seam arithmetic: file-content projection, stale diff, style diff. | `Commit`, `file_content`, `stale_diff`, `StaleDiff`, `merges_changed`, `styles_changed` |
| `structural.rs` | Row/column insert and delete, sheet rename, as one workbook operation. | `apply`, `StructuralChange`, `StructuralShift`, `rename_sheet` |
| `selection.rs` | The selection resolved to a rectangle. | `SelectionFootprint` |
| `fill.rs` | Fill series planning: seeds from the selection's leading cells. | `plan`, `FillPlan`, `FillRefusal` |
| `marks.rs` | Named letter marks: one 0-based target per `a`–`z`, overwrite, sheet rename/delete. `std` only. | `Marks`, `MarkTarget`, `set`, `get`, `letters_at`, `rename_sheet`, `drop_sheet` |

## Document and disk

| Module | Job | Reach for |
|---|---|---|
| `document.rs` | The one document: identity, save target, write convention, saved baseline, disclosures. | `Document`, `Install`, `SourceDisclosure`, `WriteKind` |
| `admission.rs` | Path + intent → executable plan or structured refusal; also the forced-swap flag (`Forced`). | `admit`, `admit_startup`, `Intent`, `Admitted`, `Forced`, `Refusal` |
| `path.rs` | Effective file name and missing-parent questions. | `has_file_name`, `missing_parent` |
| `format.rs` | Extension → format, expected container, format → reader, save-target boundary; leaf (`std` only). | `Format`, `Reader`, `Container`, `is_save_target`, `SAVE_TARGET_REASON` |
| `save.rs` | One write-out: decide (`prepare`), then write (`WriteJob`). Refusal precedes disclosure. | `SavePlan`, `prepare`, `Prepared`, `SaveRefusal`, `SaveDisclosure`, `Loss`, `WriteJob`, `Written`, `Saved` |
| `io.rs` | The disk: dispatch sequence (open, sniff, escalate), writing, autosave, recovery. | `load_workbook`, `load_workbook_with_encoding`, `save_workbook_with`, `Writer`, `IoError`, `autosave_path_for`, `clear_autosave_at`, `check_recovery` |
| `load.rs` | Load seam: `Source` contract, assembly policy, read errors. | `Source`, `assemble`, `Loaded`, `LoadSummary`, `MergeSupport`, `StyleSupport`, `MergeSummary`, `StyleSummary`, `load_formula_cell` |
| `csv.rs` | CSV source: rows, field classification, truncation, write convention. | `CsvSource`, `read_rows`, `CsvRows`, `CsvLimits`, `CsvError` |
| `encoding.rs` | Encoding labels, aliases, detection, write conventions. | `FileEncoding`, `EncodingChoice`, `WriteConvention`, `EncodingOutcome`, `detect` |
| `xlsx.rs`, `xls.rs`, `xlsb.rs`, `ods.rs` | One `load::Source` per format; xlsx also reads solid fills and explicit font colours in a second style scan. | `XlsxSource`, `XlsSource`, `XlsbSource`, `OdsSource`, `apply_styles`, `collect_styles`, `FILL_SCAN_LIMIT`, `font_at` |

## Display

| Module | Job | Reach for |
|---|---|---|
| `overlay.rs` | Full-screen overlay protocol: one open at a time, per-frame geometry and clamping, one key spec per overlay. Open overlays never touch the grid state, so no prior-state snapshot (ADR-0064). | `Overlay`, `Spec`, `Row`, `Geometry`, `Outcome`, `layout`, `handle_key`, `handle_wheel` |
| `ui.rs` | Frame: grid window, status line, overlays, fill and font colour as the base style. | `draw`, `RenderState`, `OverlayKind`, `OverlayRender`, `cell_style`, `auto_foreground`, `split_areas`, `pane_geometry`, `pane_caret_text`, `help_total_lines`, `help_legend_rows`, `help_max_h_offset`, `overlay_content_lines`, `overlay_max_scroll` |
| `ui/viewport.rs` | Per-frame geometry: frozen/scrollable budgets, row heights, wrapped-line alignment, origin, hit test, the edit pane's one column fact (ADR-0062). | `derive`, `Viewport`, `Slice`, `RowLayout`, `RowHeight`, `row_height`, `pane_columns`, `PaneColumns`, `align_line`, `scrolled_top`, `hit_test`, `hit_test_clamped`, `MeasurementSession`, `ColumnWindows`, `frozen_lines_budget`, `frozen_cols_budget` |
| `ui/row.rs` | A visible row's final text: run planning (alignment direction, clip-not-shift), per-segment off-screen prefix and suffix, wrap truncation. Each cell carries the column its text was borrowed from (ADR-0059). | `RowDisplay`, `RowCell`, `Slot`, `place_runs`, `borrowed_from`, `frozen_row`, `spill_texts` |
| `ui/pane.rs` | Edit pane → screen cells: per-column slices, which rows/columns the text reaches, caret slot (ADR-0058). | `PaneSlices`, `column_lines`, `reach`, `cursor` |
| `status.rs` | Status-message text: envelope, the order of several facts, the sentences and the width budget. Pure text — no log, clock, filesystem or `ui`; `app` keeps the sink. | `opened`, `recovered`, `admission_refusal`, `save_refusal`, `saved`, `saved_as`, `save_disclosure`, `source_disclosure`, `csv_loss`, `fill_refusal`, `merge`, `frozen`, `unmerge`, `landed_error`, `unsupported_reveal`, `name_list`, `with_disclosure`, `merge_clip_note`, `skipped_note`, `with_skipped_note`, `SAVE_*` |

## Tests

| Module | Job | Reach for |
|---|---|---|
| `test_support.rs` | `Harness`, screen and input helpers, fixtures. | `Harness`, `press`, `screen_cell`, `status_text`, `type_cmd`, `committed_fixture`, `tmp_path` |
| `tests.rs` + `src/tests/<area>.rs` | Behaviour tests, one module per area; `// ---- name（#issue） ----` indexes the blocks. | `src/tests/open.rs`, `src/tests/merge.rs`, `src/tests/document.rs`, `src/tests/cmdline.rs` |

## Paths

**A keystroke** — `main::run_loop` → `AppState::handle_key` (`input::Input::mode`
answers the active mode) → `vim::translate_normal`
(or `translate_second_key`, `translate_insert`, `translate_commandline` by mode) →
the action dispatch → `AppState::commit` → `commit::stale_diff` → `formula::recalc`.

**Opening a file** — `cli::parse_args` → `cli::resolve_startup` →
`admission::admit_startup` → `AppState::apply_admitted_now` / `install_document`
→ `io::load_workbook` → `load::assemble` + one `load::Source` → `Document`.

**Saving** — `AppState::exec_command` → `exec_save` → `save::SavePlan::prepare` →
`save::WriteJob::write` (`io::save_workbook_with`, then `io::clear_autosave_at`) →
`Document::record_write` → `save::WriteJob::finish`.

**Recovery** — `io::check_recovery` → `recovery::Pending` (三選 and the save-as
row live in the module) → `app`'s effects: `r` is `io::load_workbook`, `d` is
`apply_admitted_now`, `s` is `WriteJob` → `Install::saved_as`.

**A frame** — `AppState::render_frame` → `draw_to` → `ui::viewport::derive` (once
per frame) → one `ui::row::RowDisplay` → `ui::pane::PaneSlices` (only while
editing) → `ui::draw`.

## Dependency direction

`app` dispatches everything below it. `overlay` → `ui`/`vim` (never `app`);
`ui` → `model`/`vim`/`editor`/`text`;
`input` → `editor`/`vim`/`model` (never `app`/`ui`);
`command` → `encoding`/`format`/`model` (never `app`/`ui`);
`recovery` → `admission`/`encoding`/`input`/`io`/`vim` (never `app`/`ui`/`commit`/`save`/`document`/`load`/`status`);
`editor` → `model`/`vim`/`text`; `text` → `model` (the `Align` value
`align_offset` takes, plus `Cell` for the display projection);
`document` → `model`/`commit`/`encoding`;
`commit` → `model`; `fill` → `model`/`formula`/`std`; `marks` → `std` only;
`status` → `admission`/`document`/`encoding`/`fill`/`format`/`formula`/`load`/`model`/`save`
(never `app`, `ui` or `io`); `load` → neither `io` nor a format module;
`model` → `std` only. Each edge is
pinned by a named test to grep: `load_has_no_format_dependency`,
`model_has_no_sibling_dependency`, `commit_has_no_sibling_dependency`,
`editor_has_no_sibling_dependency`, `input_has_no_sibling_dependency`,
`command_has_no_sibling_dependency`,
`recovery_has_no_forbidden_sibling_dependency`,
`fill_has_no_forbidden_sibling_dependency`,
`structural_has_no_forbidden_sibling_dependency`,
`marks_has_no_forbidden_sibling_dependency`,
`overlay_has_no_app_dependency`, `ui_has_no_overlay_dependency`,
`status_has_no_app_dependency`, `status_has_no_ui_dependency`,
`status_has_no_side_effects`, `test_support_has_no_format_dependency`.

## Adding things

| Task | Start at |
|---|---|
| A new input format | a `load::Source` impl beside the format, one row in `Format::reader` (the match has no `_` arm), `format::Format`, `MergeSupport` + `StyleSupport`, tests in `src/tests/open.rs` |
| A normal-mode command | `vim::NormalAction` + `translate_normal`, a `count_use` and `repeat_form` answer (both matches have no `_` arm), the dispatch and commit in `app.rs`, and one `record` call at the dispatcher tail for a repeatable change (ADR-0056) |
| A `:` command | `command::ColonCommand` (a spelling plus its `spelling()` needle), its `request` arm, a `Request` variant, and an `AppState::exec_command` arm (e.g. `:bg`/`:fg`/`:align` → `exec_dimension` with a `StyleDimension`); usage copy goes in `command`, the help row in `vim::help_entries`; a repeatable one calls `record` itself (ADR-0056, ADR-0065) |
| A new input mode | a private `State` variant carrying that mode's data plus its transitions in `input.rs`, a `Mode` label and its `Input::mode` projection, and a dispatch arm in `AppState::handle_key`; no new `AppState` field (ADR-0064) |
| A recovery choice | a `Decision` variant and a `Pending::key` arm in `recovery.rs`, plus the effect the decision names in `app.rs` (load/install, write, or status); the sentence it shows stays in `app`/`status` (ADR-0066) |
| A status-line sentence | `status.rs`, with the fact type kept in its owner (`save.rs`, `load.rs`, `admission.rs`, `fill.rs`, `model.rs`) and the sentence test in `status.rs::tests`; a one-line message with no foreign fact stays at its call site (`CODING_STANDARDS.md` § Status messages) |
| A new overlay | a `Spec` in `overlay.rs` (key rows + `open_in`／`h_limit`／`header_rows`／`list_cursor`／`preview`), an `OverlayKind` variant and its draw fn in `ui.rs`, its content lines and length in `draw_to`, and one open site (`?`／`F1`／`:`); a list with a cursor also answers `open`'s initial-cursor argument in `open_overlay` — no new `AppState` field |
| What a row draws | `ui/row.rs`; wrapping, budgets and heights belong to `ui/viewport.rs`'s `derive` |
| Save behaviour | `save.rs` (ADR-0042) and `Document::record_write` |
| A test | `src/tests/<area>.rs` opening with `// ---- name（#issue） ----`, helpers in `test_support.rs` |
