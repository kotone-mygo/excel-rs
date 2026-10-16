# #28 vim numeric prefix — exploration

Recovered from the explore subagent session log (`ses_ec294c68`, which could
not write files). Written against branch `integration/28-numeric-prefix` @
`fd3b3f4`; line numbers below refer to that revision and may have shifted.
The implemented seam is now `discard_count()` / `take_repeat()` /
`go_absolute()` / `repeat_word_motion()` in `src/app.rs` (see `dbfa74c`).

## 1. Files/functions to touch for numeric buffer
- `/home/av_user/my_dev/excel-rs/src/app.rs:89-158` `AppState` — add `pending_count: Option<usize>` (or `u32`)
  next to `pending_g:115`, `pending_r:117`, `pending_c:119`; init at `179-181`.
- `/home/av_user/my_dev/excel-rs/src/app.rs:467-471` `clear_pending()` — extend to clear numeric; called by
  every op (`move_cursor:356`, `go_top:368`, `go_bottom:375`, `row_start:382`, `row_end:389`,
  `word_forward:398`, `word_backward:416`, `half_page_*:449,458`, sheets/clipboard/struct/undo/search).
- `/home/av_user/my_dev/excel-rs/src/app.rs:1660-2070` `handle_key` — intercept digits **before**
  pending-second-key block (`1758-1819`) + in both `Visual:1822-1941` and `Normal:1943-2057` dispatches.
  Add helpers: `push_digit(d)`, `take_count() -> Option<usize>`, `go_to_row_1based(n)` (new; keep col),
  `move_cursor_repeat(dr,dc,n)`, `word_forward/backward_repeat(n)`.
- `/home/av_user/my_dev/excel-rs/src/vim.rs:261-347` `translate_normal` — stays pure/stateless; do NOT
  accumulate there. Note `Char('0'):326 → RowStart`, `Char('1'-'9')` currently `None:345` (fallthrough).
  Optional pure helper `is_digit_key(code,mods)` only.
- `/home/av_user/my_dev/excel-rs/src/ui.rs:43-78` `RenderState` + `550-559` status + `app.rs:2073-2106`
  `draw_to` — add `pending_prefix: Option<...>` plumbed to status line.
- `/home/av_user/my_dev/excel-rs/src/vim.rs:420-863` `help_entries()` — update `desc` for `hjkl/gg/G/w/b`.
- Bounds: `/home/av_user/my_dev/excel-rs/src/model.rs:10` `MAX_ROWS=10_000`, `:12` `MAX_COLS=256`.

## 2. `pending_g/r/c` today + numeric coexistence (`g29g` order)
- Set: `FirstG→pending_g=true:1833-1835(Visual)/1948-1950(Normal)`; `FirstR:1837/1952`,
  `FirstC:1841/1956`. Consumed at `1758-1813`: `pending_g+g→go_top:1760`, `+t/T→next/prev_sheet:1765,1769`,
  `pending_r+i/o/d→insert/delete_row:1774-1792`, `pending_c+i/o/d→insert/delete_col:1795-1813`.
- Miss: `clear_pending:1816` then fall through so current key re-decodes (e.g. `g`→re-pend, `j`→move).
  Vim-off guard: `1758` requires `vim_enabled`, else `1817-1818` clears.
- Numeric must be orthogonal buffer surviving `FirstG`: intercept `Char('0'-'9')` with
  `no_ctrl_alt && vim_enabled && Normal/Visual && !help_visible && !cmd_input` **before** line 1758,
  and NOT treat digits as pending-miss. Both orders work: `29gg` (buffer then `g,g`) and
  `g29g` (`g` pends, digits accumulate with `pending_g` held, final `g` consumes both).
- Consume: `Move(hjkl/arrows)` → repeat N (default 1); `GoBottom(G)` → `N?go_to_row(N):go_bottom`;
  second-`g` of `gg` → `N?go_to_row(N):go_top`; `w/b` → loop N; `gt/gT/y/d/p/i/a/v/r/c>/</+/-///n/N/u/Ctrl-R`
  → discard (`take_count().drop`) then execute once. `0G` = bare-`0` executes `row_start` immediately,
  buffer stays empty, `G` sees `None` → `go_bottom`.

## 3. Status line (`ui.rs`) + pending display slot
- Format `ui.rs:550-559`: `[{mode.short}][vim:on|off] {Sheet!A1|A1:B2} [{si+1}/{total}]  {status}{ [+]}`.
  `mode.short:vim.rs:25-33` (`N/I/V/:/`); cursor `532-549` (anchor normalizes `A1:B2`); `status:59`
  from `app.status_message`; dirty ` [+]`; cmdline overrides at `561-573` (`:`/`/`+`edit_line`).
- Today no pending display. Add e.g. `RenderState::pending_prefix: Option<String>` (set in
  `draw_to:2086-2104`), render as `… [3/1]  29 {status}` or `29` prefix segment; must vanish after
  exec/clear and not collide with `status_message`. Assert via `buffer_text()` contains `"29"`.

## 4. Help overlay entries to update
- Source: `vim.rs:367-388` consts + `420-863` `help_entries()`; render only at `ui.rs:632-680`
  (`draw_help`), counts at `683-690` (`help_total_lines = 2+groups+entries`, comment says 71).
- Touch `Normal 導覽` group: `hjkl:422-428`, `方向鍵:429-435`, `gg:437-443`, `G:444-450`,
  `w:464-470`, `b:471-477` — amend `desc` (keep `key` stable so `help_directory_covers_*:1350` still
  passes) e.g. `N+hjkl 重複N格`, `N+G/N+gg 到第N列(1-based)`, `N+w/b 連跳N詞首`.
- Overlay behavior `app.rs:1677-1724`: `help_visible` early-returns, `j/k/↑/↓` scroll (`1691-1705`),
  digits must be inert there (no accumulation).

## 5. Harness seam (only seam for #28 tests)
- `/home/av_user/my_dev/excel-rs/src/app.rs:2109-2190`: `Harness{state, terminal:TestBackend}`,
  `Harness::new(80,20):2119`, `press:2134`, `press_with_mods:2129`, `keys:2139`, `render:2146`,
  `buffer_text:2163`, `cursor_a1:220-222`, `selected_bounds:484`, `pipe_columns:2176`.
- Example (`2201-2230`, `2241-2253`):
  ```rust
  let mut h = Harness::new(80, 20);
  h.press(KeyCode::Char('3')); h.press(KeyCode::Char('0')); h.press(KeyCode::Char('j'));
  assert_eq!(h.state.cursor_a1(), "A31");
  h.render(); assert!(h.buffer_text().contains("A31"));
  // Visual: anchor fixed
  h.press(KeyCode::Char('v')); /* digits+j */ assert_eq!(h.state.selected_bounds(), (t,l,b,r));
  ```
- #28 rule: assert only `cursor_a1`, `selected_bounds`/`selection`, `buffer_text`, `help_visible`;
  never internal pending fields (existing `pending_g` asserts at `2248` are legacy, not to copy).

## 6. Edge cases
- Bare `0`: buffer `None` + `Char('0')` → `RowStart:382` immediately (`vim.rs:326`); only `1-9` starts
  buffer, `0-9` appends when `Some`. `007j` = decimal 7 (no octal).
- Saturation: `buf = buf.saturating_mul(10).saturating_add(d)` (cap `usize::MAX`); huge `99999G`/huge
  `j` never panic, then clamp: relative via `move_cursor:356-365` clamp; absolute
  `go_to_row = min(n-1, MAX_ROWS-1)` keep col; `w/b` loop N with existing edge-stop (`398-446`).
- Clearing: `Esc:1749-1755` (Visual→`exit_visual`, Normal→`clear_pending`) + every movement/op clears;
  `open_help:531` (also `?` at `1728`), `close_help:551`, `set_vim/toggle_vim:596-616`,
  `enter_insert:1307`, `enter_cmd_input:1407` (`enter_search:1420`, `enter_command:1519`),
  `ToggleVim pre-intercept:1741-1747` must all drop numeric (via extended `clear_pending`).
- Inert: vim-off (`!vim_enabled` gate; `translate_normal:302` returns `None`, arrows `271-276` stay
  single-step); Insert `1662-1664→Type`, cmdline/search `1667-1668→Type` (digits are text);
  help-open `1677-1724` (digits ignored, `j/k` scroll); `?/Esc/q` open/close must discard pending.
