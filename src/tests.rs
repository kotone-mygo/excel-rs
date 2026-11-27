//! Crate-root behavior tests: one module per area (#131).
//!
//! `Harness`, screen/input helpers and fixtures live in `crate::test_support`;
//! this file only declares the area modules. Each module's `// ----` markers
//! index its blocks, and every test observes behavior through `Harness`
//! (ADR-0015).
//!
//! - `navigation` — cursor motion, jumps, used range, word motions, half-page.
//! - `mouse` — clicks, wheel, follow, drag selection.
//! - `layout` — wrap, row height, autofit.
//! - `edit_pane` — the Insert edit pane: overdraw, reach, wrap, caret (ADR-0058).
//! - `marks` — named marks: set, jump, structure, lifecycle, list, status tag (#195).
//! - `sheets` — the worksheet list: rows, cursor, `Enter` switch (#206).
//! - `merge` — merged regions: load, display, navigation, authoring, status, ranges.
//! - `input` — Insert, multiline, formula recalc, precision, quote prefix.
//! - `open` — multi-format open, failures, `:e`/`:new`, CSV, ODS.
//! - `autosave` — production autosave tick, cleanup moments, failure visibility.
//! - `recovery` — crash-recovery check, modal and recover (#154).
//! - `cell_fill` — cell fill: `:bg`, content preservation, rendering, xlsx (#200).
//! - `cell_font` — cell font colour: `:fg`, content preservation, rendering, xlsx (#201).
//! - `cell_align` — horizontal alignment: `:align`, directional spill, edit pane (ADR-0060).
//! - `cmdline` — save boundary, `:help`, command line, error reporting.
//! - `fill` — fill series from the selection's leading cells (#194).
//! - `freeze` — frozen panes: per-sheet view state and 2×2 rows/columns (#198).
//! - `header` — column/row header highlight for the cursor and selection (ADR-0061).
//! - `document` — one install seam and save disclosures (#184, #185).
//! - `modes` — Visual/clipboard, paste fill, vim toggle, `:set`.
//! - `structure` — worksheet lifecycle, row/column structure.
//! - `search` — search and case sensitivity.
//! - `history` — dirty/undo, commit seam, dot repeat.
//! - `overlays` — keybinding overlay and formula cheat sheet.
//! - `spill` — column widths and left/right overflow.
//! - `formula_rows` — formula line and hint line.
//! - `prefix` — numeric prefix.
//! - `paste` — terminal paste.
//! - `range_edit` — range edit, replay, preview.
//! - `unsupported` — unsupported-function recalc disclosure (#157).

mod autosave;
mod cell_align;
mod cell_fill;
mod cell_font;
mod cmdline;
mod document;
mod edit_pane;
mod fill;
mod formula_rows;
mod freeze;
mod header;
mod history;
mod input;
mod layout;
mod marks;
mod merge;
mod modes;
mod mouse;
mod navigation;
mod open;
mod overlays;
mod paste;
mod prefix;
mod range_edit;
mod recovery;
mod search;
mod sheets;
mod spill;
mod structure;
mod unsupported;
