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
- File content is sheet names, sheet order, every cell's formula text, value,
  style (fill colour, font colour, horizontal alignment) and the merged-region
  list. Column width, row height, wrap, viewport and named marks are view state
  and never reach the file (ADR-0013, ADR-0038, ADR-0044, ADR-0048, ADR-0049,
  ADR-0060).

## Numeric prefix (`src/prefix.rs`)

- `NumericPrefix` owns the pending digits and the `g`/`r`/`c`/`m`/`'` second
  key (`Option<PendingKey>`, so "at most one" is structural). `handle_key`
  accumulates, the second-key block consumes, the status line reads
  `display()`. No command, mode helper or executor reads or clears it: only
  the two input seams do — `handle_key`, and `handle_mouse` through its
  `mouse_*` helpers.
- Count use is data on the action. `NormalAction::count_use` and
  `SecondKeyAction::count_use` return `Times`, `Absolute`, `Pending` or
  `Discard`, and one `NumericPrefix::resolve` applies it per input event:
  the dispatcher does it once before its match, the second-key block once
  before `apply_second_key`. The match has no `_` arm, so a new action that
  does not answer the count question fails to compile.
- Repeat is data on the action too (ADR-0056).
  `NormalAction::repeat_form` and `SecondKeyAction::repeat_form` return the
  `Repeat` form or `None`, computed from state before the command runs; the
  match has no `_` arm, so a new action must answer. One
  `record(Option<Repeat>, Commit)` per entry point writes the register after
  the commit (`commit.pushed`, or `Repeat::records_when_noop` for the style
  commands). The dispatchers record from `repeat_form`; a command that is
  its own entry point (`:merge`/`:unmerge`, `:bg`/`:fg`, the Insert
  confirms) calls `record` itself. A replay path never calls `record`.
- `resolve` is the only consume point. `Absolute` stays `Option<usize>`, so
  `None` still means "to the edge" for `G`/`gg`; `go_absolute(to_bottom,
  count)` never re-reads the prefix.
- A prefix ends where the input ends: Esc, Ctrl-C, F1, `?`, Ctrl-Alt-O, the
  second-key miss, and an accepted mouse down/drag/release. Wheel scrolling,
  ignored mouse events, the Insert same-cell click and `handle_paste` keep a
  pending count on purpose.
- One helper per repeated shape: `move_cursor_repeat`,
  `repeat_word_motion`, `go_absolute`. A third copy of a consume pattern is
  the signal to extract, not duplicate.

## Input state (`src/input.rs`)

- One module owns the active mode and the data each mode carries (ADR-0064):
  the editor and range edit for Insert, the selection anchor for Visual, the
  buffer and selection bounds for the command line, and every transition
  between them. `AppState` keeps one `input: Input` field; never add a
  second `mode`, `editor`, `range_edit`, `anchor`, `cmd_buffer` or
  `paste_unconfirmed` field, and never re-derive a mode from booleans.
- The invariants are structural, not asserted: Insert is the only variant
  with an editor, a range edit only exists inside Insert and carries the
  original selection anchor there, and the command-line buffer only exists
  inside `CmdLine`.
  A new mode is a `State` variant with its payload, a `Mode` label in
  `vim.rs`, the `Input::mode` projection, and a dispatch arm in
  `handle_key` — not a new field beside the session.
- The module never calls the commit seam. A confirm reads `pending_edit()`
  before the seam (single text, or range block plus inserted text and
  side), and only a successful or no-op commit calls `finish_edit()`; a
  failed commit leaves the editor, range and anchor untouched (the paste
  flag is cleared when the confirm begins, as before). Cancel is
  `cancel_edit()`. A document install resets the whole session with
  `Input::default()`.
- Not owned: the grid cursor, the selection (derived from cursor + anchor),
  `follow`, the numeric prefix, search query and highlight, the clipboard,
  the repeat register, marks, status messages, the recovery modal and the
  overlays. Those outlive a mode or belong to another owner; moving one in
  would make the session a second `AppState`.
- The module is a leaf below `app`: it may use `editor`/`vim`/`model`, and
  must not mention `app` or `ui` (`input_has_no_sibling_dependency`).
  Rendering still reads a `RenderState` projected by `app`; `ui` never
  imports `input`.

## Colon commands (`src/command.rs`)

- The spellings, argument grammar, value vocabularies and usage copy of the
  冒號命令 live only in `command` (ADR-0065). `AppState::exec_command` keeps
  the input prologue (`take_cmd_bounds`, `finish_cmd`), calls
  `command::parse`, and dispatches the 22 `Request` variants — no string
  splitting, no per-arm argument checks, no usage literals.
- Two layers, both matched without `_`: `ColonCommand` is the spelling table
  (26 unit variants; `spelling()` is the needle the help-coverage test reads)
  and `Request` is the intent (22 payload variants). `ColonCommand::parse`
  and `ColonCommand::request` make a new spelling answer for its arguments
  before it compiles; `exec_command` does the same for a new request.
- `CommandError` is the only grammar error type; `message()` returns the
  status-line sentence. It lives here, not in `status.rs`: usage copy is the
  grammar's own fact. The one duplicate — `編碼只適用於 CSV 檔`, also produced
  by `save` — is recorded in ADR-0065. `app` only calls `report_error`.
- Value vocabularies are grammar; workbook facts are not. A sheet ordinal
  arrives as `usize` and `app` answers whether it exists (`工作表 N 不存在`);
  style values are parsed at execution by `StyleDimension::parse`, a one-line
  delegate to `command::parse_*_spec`.
- The module is a leaf below `app`: it may use `encoding`/`format`/`model`,
  and must not mention `app` or `ui` (`command_has_no_sibling_dependency`).
- The help directory stays in `vim::help_entries`; this module owns the
  needle, not the prose (ADR-0047).

## Crash recovery (`src/recovery.rs`)

- The crash-recovery decision (ADR-0066) lives only in `recovery`: the facts
  of the open it intercepted (the admitted plan, its encoding,
  `io::RecoveryInfo`, `Forced`), which phase eats the keyboard (`Choosing` or
  `Saving`), the save-as text and cursor, the last attempt's error line, and
  every transition. `AppState` keeps one `recovery: Option<Pending>` field;
  never add a second `save_as` or `recovery_error` beside it.
- Commands in, facts out: `Pending::key` owns the swallow policy — only the
  `r`/`d`/`s` character keys with neither Ctrl nor Alt choose, and while
  `Saving` the keys follow `translate_commandline` so `r`/`d`/`s` are text.
  It answers `Decision::{Recover, Discard, SaveAs(path)}`; `app` copies the
  facts from `facts()`, runs the effect, clears the field on success and calls
  `fail(reason)` on failure. The module never loads, writes, installs, logs or
  formats a status sentence — doing so would drag `save`/`document`/`load`/
  `status` into it.
- The error line is cleared at every new attempt (`r`, `d`, `s`, `Enter`,
  `Esc`) and kept through a plain edit; do not clear it at the effect sites.
- The entry check (same save target, `io::check_recovery`) belongs to
  `apply_admitted`: the module starts from a decision that a prompt is due.
- The module may use `admission`/`encoding`/`input`/`io`/`vim` and must not
  mention the sequencing modules (`app`, `ui`, `commit`, `save`, `document`,
  `load`, `status`) — `recovery_has_no_forbidden_sibling_dependency`.
- A new choice is a `Decision` variant, a `key` arm and one effect in `app`;
  the sentence it shows belongs to `app`/`status`. Rendering still reads the
  `RecoveryView` that `app` projects; `ui` never imports `recovery`.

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
- A new format is one source (`sheet_names` + `read_sheet` + `merge_support`)
  and one row in `Format::reader` (the match has no `_` arm); `io` grows a
  dispatch arm only when the format needs a new reader. `read_sheet` returning
  `Err` (currently `LoadError::Sheet`) means "blank this sheet", not "fail the
  open"; per-sheet tolerance is the shell's decision.
- A source declares its own style capability through `style_support` (#200,
  #201): it is required, and only xlsx answers `Reads`. Fill and font-colour
  read failures and bbox-scan skips share per-sheet counters in
  `LoadSummary.styles`, disclosed on the open status line, never an open
  failure.
- A source declares its own merge capability through `merge_support` (ADR-0041).
  Do not restate reader ability in an extension table: the merge-disclosure
  version is derived from the loaded document (`Loaded.merge_support` +
  `read_failures`). Path-based `Format` checks still decide whether a rebuild
  disclosure applies at all (CSV) and which advisory recovery starts from
  (ADR-0041 §3–§4).
- Non-xlsx formulas go through `load::load_formula_cell` after normalisation.
  xlsx keeps its direct `Formula::new` path (ADR-0025, ADR-0028).
- `load` must not depend on `io` or on any format module; the dependency test
  pins it. The sheet cap is checked before any sheet is read. This direction
  applies to production code; format tests get their fixtures from
  `crate::test_support` (#131), not from `io`.
- `io` owns the dispatch sequence: opening the reader that `Format::reader`
  names, container sniffing, and mismatch escalation; plus writing, autosave
  and recovery. The format → reader table lives in `format` (ADR-0055). Read
  errors are `load::LoadError`; write and filesystem-cleanup errors are
  `io::IoError`.

## Document admission (`src/admission.rs`)

- Every "can this path become a document?" answer lives in `admission::admit`
  (per `Intent`) or `admission::admit_startup`; `cli` and `app` must not
  re-order or re-run the checks. Startup and `:e`/`:new` apply the resulting
  `Admitted` plan exactly once.
- `Intent::Open` never consults the extension: an existing file goes to the
  reader. The save-target rule (xlsx and csv, #166) belongs to `Intent::New`
  and `save_to`; `Format::is_save_target` stays its only owner (ADR-0028,
  ADR-0037).
- Refusals are structured (`Refusal`) and never repeat the admitted path;
  `MissingParent` carries only the parent it names, because the reason does.
  The startup prefix and the status line add their own framing at the edge.
  Never recover wording by stripping a prefix from an error string.
- `AppState::install_document` is the only installer/swapper: startup and all
  five swapping entries (`:e`, `:new <path>`, `:new`, recovery `r`, recovery
  `s Enter`) go through it. `AppState::apply_admitted` remains the admission
  funnel and may fail before `install_document`; `new_untitled` is the
  no-path `:new` caller. Do not add path-taking open/new methods that validate
  on their own. `Admitted::New` never reads, so applying it cannot fail; a load
  failure can only come from `Admitted::Open`.
- The decision table lives in `src/admission.rs` unit tests; edge wording stays
  pinned by the existing `src/cli.rs` unit tests and the `src/tests/` and
  `tests/cli.rs` seams. No new test seam is added (ADR-0015's four are
  unchanged).

## Autosave and crash recovery (`src/io.rs`, `src/app.rs`)

- `AppState::autosave_tick` is the only autosave entry. `main::run_loop` calls
  it once per poll iteration (at most 1 s) before the frame; tests inject `now`
  through `Harness::autosave_tick`. Do not add a second caller, a background
  thread, or a config switch.
- A tick is due 60 s after the session, a document swap or the last successful
  `:w`. Only a dirty document writes, and only committed workbook content
  (never the Insert buffer). A clean due tick still counts as elapsed; a
  failed tick waits for the next due tick, with no catch-up writes. Success
  is log-only; failure reports `自動暫存失敗：<原因>` once per distinct reason,
  logs it, and leaves `[+]` and the baseline untouched. An unnamed dirty
  document gets the one-time prompt and is never written.
- Autosave is not a save: it never changes the save target, the baseline or
  the undo history, and a failure must not block `:q`.
- Clear an autosave only after the action it belongs to succeeded: a
  successful `:w` (its target), a changed save target (the old target),
  undo/redo back to the baseline, clean `:q`, `:q!`, successful
  `:e!`/`:new!`/recovery save-as (the old document), and a successful
  recovery discard. Recover keeps the autosave until the next `:w`.
  Deletion failure only logs; when the main write succeeded it is reported as
  `已存檔 …（暫存檔清除失敗）`, never as a failed save. Never delete an
  autosave before its main file loaded successfully.
- The recovery check runs once, in `apply_admitted`, after path admission and
  before loading the main file; same-target `:e!` skips it. The pending keeps
  that open's encoding: discard loads the main file with it, recover loads the
  xlsx autosave and uses the encoding for the unsaved baseline; when the main
  file still loads, its `WriteConvention` becomes the recovered document's
  write convention (#166). Startup
  builds the pending before `TerminalModes::enter`, so the first frame already
  draws the modal; a missing or corrupt main plus a recoverable autosave is
  not a startup error. Without an autosave the admission/read/exit-1 boundary
  is unchanged.
- While `recovery` is `Some`, no other input path runs: only `r`/`d`/`s`
  (plus the save-as input row) act, and the autosave timer is paused. Do not
  add a second modal frame path or clear the overlay outside `render_frame`.

## CSV encoding (`src/encoding.rs`)

- Detection lives only in `encoding::detect`. The CSV reader decides *whether*
  to call it — `Auto` samples the head, 0 invalid UTF-8 sequences means UTF-8,
  1–2 mean the UTF-8 error, and only 3+ reach detection — but `csv` never
  scores, ranks or selects a codec itself. A second detector or a fallback
  decoder in `csv` is a breach.
- The encoding choice is a read parameter. `cli` and `:e` parse
  `--encoding`/`++enc=` into `EncodingChoice`, pass it through
  `io::load_workbook_with_encoding` to the CSV reader, and into
  `Loaded`/`Source::encoding` so the status line can report it. It never
  enters `admission`: `Intent`, `Admitted` and `Refusal` stay path-only.
- The *result* of a CSV open is document state (ADR-0037): `Source` also
  reports a `WriteConvention` (actual encoding, BOM, EOL), `AppState` remembers
  it across `:w`, and `:w ++enc=` overrides only the encoding. It still has no
  config default, `:set encoding` or title-bar display, and does not affect
  `:w <file>.xlsx`.
- The head sniff has one order and one owner: ZIP/OLE magic → UTF-16 BOM error
  → UTF-8 BOM → NUL → explicit choice → `Auto` UTF-8 check/detection. A UTF-8
  BOM is the file's declaration and wins over `++enc=` (strip it, decode
  UTF-8); a UTF-16 BOM is always refused. Never decode UTF-16 here: its line
  breaks sit inside code units and need a different reader shape.
- Display and payload are split (ADR-0029). `CsvDecode`/`CsvUtf16`/`CsvNul`/
  `CsvEncodingUnidentified` Display is one user-facing sentence carrying the
  canonical label; byte offsets, BOM kinds and detection score summaries ride
  in the `detail` payload to the log only. Never put "byte" or a raw score on
  the status line.
- Labels are canonical. Aliases (`cp950`, `gb2312`, `sjis`, `latin1`, …) are
  parse input only; status lines and error messages always print
  `FileEncoding::label`/`error_label`.
- Fixtures are test inputs, not repo artifacts: generate the bytes from UTF-8
  text with `encoding_rs` (or a byte literal) in the test, or with the case's
  encoder in `startup_arguments()`. Do not commit encoded CSV files, and do not
  test score weights or `encoding_rs`'s mapping — the contract is the chosen
  label plus what the grid and status line show.

## Row display (`src/ui/row.rs`)

- Visible-row text composition lives only in `RowDisplay`: the off-screen
  prefix/suffix scans, run planning and wrapped-row truncation. `draw` owns
  styles, the table and the mode overlays (edit-pane overlay, range preview);
  it must not scan the sheet for prefixes, call the spill algorithm, or index
  `layout.wrapped` itself (ADR-0030).
- One `RowDisplay` per frame. `frozen_cols()` is the frozen visible range and
  `cols()` the scrollable one; together, with the divider column that `draw`
  inserts between them, they compose the header, the table constraints and the
  row texts (#198). `used_range()` is derived once per frame and both bounds
  (`used_left`, `used_right`) feed the scans (`used_range()` is O(used cells),
  #118; the right bound is what makes ADR-0060's left-spilling runs position
  faithful).
- `place_runs` (the run planner) and `spill_scan_start`/`spill_scan_end` are
  private to the module and their unit tests live next to them. The plan is
  over **absolute columns**: a run's alignment decides which side it extends,
  a blocked side clips instead of shifting, and the smaller source column wins
  when two runs want the same empty column. Alignment padding is inserted into
  the source's text *before* slicing — never by padding whole cells, because
  the planner reads per-column `is_empty()`. `ui::row` must not depend on
  `app` or on `Editor`.
- A borrowed continuation cell keeps its own (inactive) background and
  highlight: the source's cursor/selection/hit style never bleeds into it; do
  not reintroduce a style backtrace over the spill source. ADR-0059 adds one
  exception: the source's font colour belongs to the text and travels with it,
  so the borrowed cell's `fg` comes from the source column
  (`RowCell::borrowed_from`), never from its own font colour. Merged regions are
  the separate case: `draw` paints the whole region (cursor/hit) because the
  cells are one structural unit, and active covered cells must still accept the
  anchor's own spill (#167 review). The region style comes from membership, not
  from the spill source, so the anchor's text style still never bleeds through.
  The selection style is not a second exception: it is the selection footprint
  (`SelectionFootprint::contains`, #187), which already covers every merged
  region the selection touches.
- Row text is display text, not value text: keep `text::cell_text` as the one
  mapper. The editing cursor cell is the one override: it composes to the empty
  string, because `draw` replaces it with the edit pane's slices
  (`ui::pane::PaneSlices`, ADR-0058); letting the model text through would spill
  the committed value past the pane's reach. Non-wrapped row text must not
  contain a hard break, and the spill input arrays must stay aligned (debug
  assertions in the module). Wrapped rows cannot carry an off-screen prefix: the
  wrapped branch returns before the prefix scan.

## Viewport measurement (`src/ui/viewport.rs`)

- External row-height queries go through `viewport::row_height` only. Callers
  pass the stored `Viewport` and must not clamp `left`/`cols`/`lines`
  themselves.
- `derive` remains the only per-frame entry point and the only source of the
  wrapped text that drawing consumes; other queries must not re-run it
  (ADR-0011, ADR-0031).
- `RowHeight::{Stored, Display}` carry the glossary's `列高` and `顯示列高`;
  do not substitute one for the other. `height()` is the scroll step's
  effective height across both variants; `display_height()` is `Some` only for
  a content-driven row.
- Do not add another public measurement function. Budget clamping lives only in
  `clamped`, shared by `row_height` and `scrolled_top`.
- `scrolled_top` consumes the same measurement rules for scrolling and must not
  depend on `app` in reverse.
- One row, one measurement record: `MeasurementSession.rows` holds one
  `MeasuredRow` per row per session (baseline, display height, content-driven
  flag, wrapped text). Do not add a second per-row cache for baselines or block
  growth; wrapping has a single site, and a test pins one wrap per row per
  session (#193).

## Search highlight (`src/app.rs`, `src/ui.rs`)

- `AppState::search_matches` is the one matcher. Its result lives in
  `SearchHitCache`, keyed by query, `case_sensitive`, active sheet and
  `content_revision`; `draw` must consume that cached sorted slice, never rescan
  the used cells per frame (#162).
- Every path that can change displayed cell text bumps `content_revision`:
  content-changing commits, undo/redo rolls back, document replacement and test
  staging. Width/height-only commits and no-op commits must not bump it.
- `search_highlight` only gates painting: `Esc` clears it after pending-prefix
  and Visual handling; `seek_search` and `search_step` restore it. It never
  changes the query, `content_revision`, undo or the unsaved baseline.
- `RenderState::hits` is the sorted slice to paint and `RenderState::is_hit` is
  the visible-cell query. The slice is empty while the highlight is dismissed
  (`search_highlight`, view state, #202); dismissal never skips the cache
  invalidation above. Hit background applies only to visible cells; cursor and
  selection styles keep precedence. The hit style is a dark green background
  with white text so the terminal's default foreground cannot wash it out. A
  styled cell (fill or font colour) keeps its own colours; cursor, selection
  and hit then add `REVERSED`/`BOLD`/`UNDERLINED` instead of a background. The
  Insert editing cell is the one exception: it keeps only the cell's own
  colours, because the editor paints its own white text-cursor block and a
  cell-level `REVERSED` would turn that block and the background into the same
  colour (ADR-0048 §6, ADR-0049 §6).
  The highlight changes no text, width, wrap, spill or in-cell scroll
  behaviour.

## Overlay (`src/overlay.rs`)

- One protocol owns every full-screen overlay (help, formula cheat sheet,
  marks list, sheet list): open state, offsets, the list cursor, per-frame
  geometry and clamping, keys and the wheel. `AppState` keeps one
  `overlay: Overlay` field; never re-derive "which overlay is open" from
  booleans, and never add a second `*_visible` flag.
- An overlay's differences are data: one `Spec` (key rows plus `open_in`,
  `h_limit`, `header_rows`, `list_cursor`, `preview`) in `overlay.rs` and one
  `OverlayKind` variant in `ui.rs`. `preview` decides the reserved row, not
  the presence of a cursor. Two list specs with the same key semantics share
  one key table on purpose (`MARKS` and `SHEETS` share `LIST_KEYS`): that is
  not the "unify the grammars" mistake in the bullet below, because both are
  `Bare` and a change to either is a change to both. A fifth overlay is that
  spec, its kind, its draw fn, its two content sites in `draw_to` (length and
  lines) and one open site — not new `AppState` fields or another clamp
  helper.
- `layout(area, content_len)` runs once per frame in `draw_to` and is the only
  place that derives the limits and re-clamps after a resize (including the
  list cursor's reveal). Key actions only step within the stored limits, and a
  list cursor's move reveals it (ADR-0045 §2); they never re-measure the frame.
  Drawing reads `geometry()` for the offsets and still `min`s them locally as
  defence (`draw_overlay` slices with the scroll value). Before the first
  `layout` nothing scrolls: `Geometry::default()` is one row and zero limits
  (the run loop draws before it reads, so a user never sees this).
- Key rows are frozen one by one (ADR-0051 appendix A). The three modifier
  grammars differ on purpose (`Bare` ignores Shift, `Plain` requires no
  modifier at all), and the module parity test pins every difference. Do not
  merge or "unify" rows; changing one is its own ticket.
- `open` takes the current mode (only for the `open_in` gate), the list length
  and an optional initial
  cursor; only a spec with `list_cursor` gets a cursor and an empty list has
  none. The start index is per-open input, not `Spec` data (`None` = first
  row, `Some(i)` = that row, clamped by `open` itself) — a second setter is
  the thing to avoid. `handle_key` closes
  the module first and hands the activated row back (`Outcome::Closed` /
  `Outcome::Jump`); `app` jumps only after the close, so a cross-sheet status
  line is never covered (ADR-0045 §5). Nothing is restored on close: an open
  overlay never changes the mode, grid cursor or anchor (ADR-0064).
  Unmatched keys are swallowed and clear the pending `g`; no overlay closes on
  a key it does not own. The module owns the wheel step (3 lines); `app` only
  maps a wheel event to a direction.
- `ui` owns `OverlayKind`/`OverlayRender` and the pure geometry helpers; the
  dependency stays one-way `overlay → ui` (pinned by
  `ui_has_no_overlay_dependency`) and `overlay` never mentions `crate::app`.
  Behaviour stays frozen by the existing screen tests; add module tests for the
  protocol itself (parity, single open, resize reclamp), not a second copy of
  the screen assertions.

## Status messages (`src/status.rs`)

- Status-line copy that carries another module's fact, needs an envelope or an
  order between several facts, needs a width budget, or appears at more than
  one call site lives in `status.rs` and only there. The module takes facts
  and returns the sentence (`String` or `&'static str`); it never takes
  `&mut self`, logs, reads the clock or the filesystem, and it does not know
  `ui` (the line head `[mode][vim:on] sheet!A1 [i/n]` stays in
  `ui::draw_main`) or `app` (`status_has_no_app_dependency`,
  `status_has_no_ui_dependency`, `status_has_no_side_effects`, which also
  forbids `crate::io`).
- `app` keeps the sink: `set_status`／`report_error`／`set_skipped_status`, the
  `status_message` field, `status()` and the log side effects. Domain modules
  keep returning facts, not sentences; an error type's `Display` is the
  stderr/log channel, not a status message.
- A one-line message with no foreign fact and a single call site stays there
  (`已撤回`, `已複製 N 格`, `自動暫存失敗：<原因>`, the `:q` refusals). The
  save/save-as ack is not one: it carries `save::Saved`'s clear-failure fact and
  the note is shared by both call sites, so it lives in `status`
  (`saved`, `saved_as`). `StyleDimension`'s copy
  methods stay too: `NOUN` also feeds commit labels, so moving them would make
  history depend on the copy module.
- Width is a test-time budget, not runtime truncation. `status.rs::tests` holds
  the `(sentence, sample input, limit)` table for fixed-text shapes; a limit is
  today's measured width and may only shrink. User data (paths, sheet names,
  queries, function names, list lengths) is not in the table, and numbers are
  substituted at the model bounds (`MAX_ROWS`／`MAX_COLS`) as the worst case.
  CSV-loss sentences are capped at 70 columns (ADR-0049 §7) and source
  disclosures at 66 (the 34-column prefix plus the sentence fits 100, and
  nothing else — the `[+]` unsaved marker rides after it). A new file-content
  dimension may re-cut a fixed sentence's wording, but it must stay under the
  cap: ADR-0060 §9 kept the four source sentences at 62–66 by merging two
  clauses and dropping "來源", and the recorded width is the new measured one.
- Put the sentence test next to the sentence, not in `src/tests/`: the
  behaviour tests already pin every message through the status line, so the
  module test pins only the shape and the budget.
- Commit reporting belongs to the commit seam, not to the caller: `commit`
  takes a `Report` (`None`／`Single`／`Range`) that names the cells the commit
  reports on, composes the base line plus the recalc disclosure once, writes
  the status line and the logs, and returns `Commit`. A caller never appends
  `with_disclosure` itself; a no-op (no commit) keeps its own line at the call
  site (`已套用 0 格`). The single-cell and range-edit sentences are different
  facts (landed error vs recalc disclosure), so both shapes live in `status`
  and the seam picks by mode. See ADR-0054.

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
  `stage_save_target`, `recalc_for_test`).
- Never add a public field or promote a private helper for a test. Observation
  queries are read-only crate-visible methods on `AppState`; new ones are
  test-only, and a new fact gets a named query before it gets a test. Do not
  return mutable references or mirror fields in an `observe()` struct.
- `AppState::render_frame` is the only frame step shared by `run_loop` and
  `Harness::render`; do not add a second clear/draw path for tests.

## Help directory (`src/vim.rs`)

- Keep `help_entries()` `key` values stable; only amend `desc`. Renaming a
  key breaks `help_directory_covers_*` in `src/vim.rs` and the overlay counts
  in `src/ui.rs`. The one recorded exception is #199, whose spec merged
  `:set vim on`／`:set vim off` into `:set vim` (ADR-0047 §3); a further merge
  needs the same explicit spec decision.

## Glossary

- Name domain concepts with `GLOSSARY.md` terms (`儲存格`, `格游標`,
  `文字游標`, `列`/`欄`). A term the glossary marks `_Avoid_` is a breach when
  it names the concept (a type, field, function, command or UI label).
  Technical prose that describes a measurement or mechanism — for example
  「顯示寬度」 for terminal columns — is not a naming breach; the avoid list
  targets the domain term (`欄寬`).
