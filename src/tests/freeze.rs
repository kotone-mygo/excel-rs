//! 凍結窗格：以游標為分割點固定列與欄（#198、ADR-0046）。
//!
//! 行為只從外面看：`:freeze` 之後捲動時凍結列／欄停在畫面上、分割線字形、
//! 每表各自的檢視狀態、undo 與未存檔的邊界，以及合併的跨線拒絕。

use crossterm::event::{KeyCode, KeyModifiers, MouseEventKind};

use crate::test_support::*;
use crate::ui::OverlayKind;

/// 畫面某個資料列的完整文字（不含列號 gutter 之後的裁切）。
fn grid_line(h: &Harness, y: u16) -> String {
    screen_row(h, y)
}

/// 垂直分割線所在的畫面欄：表頭列第一個 `│` 是外框，第二個才是分割線。
fn divider_x(h: &Harness) -> u16 {
    let header = grid_line(h, 1);
    let (offset, _) = header
        .match_indices('│')
        .nth(1)
        .expect("the frozen header must carry the vertical divider");
    // `match_indices` 給的是位元組位移；畫面欄要的是顯示寬。
    u16::try_from(crate::text::display_width(&header[..offset]))
        .expect("the divider column must fit on screen")
}

/// 斷言某列的列號在它的第一條畫面列上；回傳該畫面列。
fn assert_row_number_at_first_line(h: &Harness, label: &str) -> u16 {
    let (_, y) = screen_cell(h, "A", label);
    assert!(
        grid_line(h, y).starts_with(&format!("│{label}")),
        "row {label} must keep its number on the first display line:\n{}",
        h.buffer_text()
    );
    y
}

/// 斷言分割線欄在 `first..=last` 這幾條畫面列上都在。
fn assert_divider_down(h: &Harness, x: u16, first: u16, last: u16) {
    for y in first..=last {
        assert_eq!(
            symbol_at(h, x, y),
            "│",
            "the divider must run down display line {y}:\n{}",
            h.buffer_text()
        );
    }
}

/// 在 A 欄鋪出可辨識的列標記，讓捲動後能看出畫面換了內容。
fn stage_rows(h: &mut Harness, count: usize) {
    for row in 0..count {
        put_text(h, row, 0, &format!("r{row:02}"));
    }
}

// ---- 命令與狀態（#198） ----

#[test]
fn freeze_splits_at_the_cursor_and_reports_both_axes() {
    let mut h = Harness::new(80, 20);
    h.place_cursor(2, 2);
    assert!(!type_cmd(&mut h, "freeze"));
    assert_eq!(h.state.status(), Some("凍結 2 列、2 欄"));
    assert_eq!(h.state.frozen(), (2, 2));
    assert!(!h.state.is_dirty(), "檢視狀態不得弄髒文件");
}

#[test]
fn freeze_off_clears_both_axes() {
    let mut h = Harness::new(80, 20);
    h.place_cursor(2, 2);
    type_cmd(&mut h, "freeze");
    assert!(!type_cmd(&mut h, "freeze off"));
    assert_eq!(h.state.status(), Some("已取消凍結"));
    assert_eq!(h.state.frozen(), (0, 0));
    h.render();
    let text = h.buffer_text();
    assert!(!text.contains('┼'), "取消後不得留下分割線：\n{text}");
}

#[test]
fn freeze_at_a1_is_refused_without_touching_the_document() {
    let mut h = Harness::new(80, 20);
    assert!(!type_cmd(&mut h, "freeze"));
    let status = h.state.status().unwrap_or_default();
    assert!(status.contains("A1"), "refusal must name A1: {status}");
    assert_eq!(h.state.frozen(), (0, 0));
    assert!(!h.state.is_dirty());
    assert_eq!(h.state.undo_depth(), 0, "拒絕不得推歷史");
}

#[test]
fn freeze_one_axis_at_a_time() {
    // B1：只凍結欄（游標上方沒有列）；A3：只凍結列。
    let mut h = Harness::new(80, 20);
    h.place_cursor(0, 1);
    type_cmd(&mut h, "freeze");
    assert_eq!(h.state.frozen(), (0, 1));
    assert_eq!(h.state.status(), Some("凍結 1 欄"));

    h.place_cursor(2, 0);
    type_cmd(&mut h, "freeze");
    assert_eq!(h.state.frozen(), (2, 0));
    assert_eq!(h.state.status(), Some("凍結 2 列"));
}

#[test]
fn freeze_usage_error_is_reported() {
    let mut h = Harness::new(80, 20);
    type_cmd(&mut h, "freeze on");
    let status = h.state.status().unwrap_or_default();
    assert!(
        status.contains("用法"),
        "unknown form must show usage: {status}"
    );
    assert_eq!(h.state.frozen(), (0, 0));
}

#[test]
fn help_mentions_the_freeze_command() {
    // #198／#199：`:help` 開的一覽列 `:freeze` 與 `:freeze off`。
    let mut h = Harness::help_overlay();
    assert!(!type_cmd(&mut h, "help"));
    assert_eq!(h.state.overlay().kind(), Some(OverlayKind::Help));
    assert_eq!(h.state.status(), None);
    h.render();
    let text = compact(&h.buffer_text());
    for want in [":freeze", ":freeze off"] {
        assert!(
            text.contains(&compact(want)),
            "help must list {want}:\n{}",
            h.buffer_text()
        );
    }
}
#[test]
fn freeze_works_with_vim_disabled() {
    // #198 US24：`:freeze` 走命令列，不需要 Vim 按鍵。
    let mut h = Harness::new(80, 20);
    h.state.set_vim(false);
    h.place_cursor(2, 2);
    assert!(!type_cmd(&mut h, "freeze"));
    assert_eq!(h.state.frozen(), (2, 2));
    assert!(!type_cmd(&mut h, "freeze off"));
    assert_eq!(h.state.frozen(), (0, 0));
}

#[test]
fn freeze_does_not_block_quit_when_it_is_the_only_change() {
    let mut h = Harness::new(80, 20);
    h.place_cursor(2, 2);
    type_cmd(&mut h, "freeze");
    assert!(!h.state.is_dirty(), "freeze is view state");
    assert!(
        type_cmd(&mut h, "q"),
        ":q must leave after a freeze-only change"
    );
}

#[test]
fn help_overlay_lists_both_freeze_commands() {
    // `:help` 與 `?` 一覽都找得到命令（#198；一覽是唯一的完整按鍵表）。
    let entries: Vec<_> = crate::vim::help_entries()
        .iter()
        .filter(|entry| entry.key.starts_with(":freeze"))
        .collect();
    assert_eq!(
        entries.len(),
        2,
        "directory must list :freeze and :freeze off"
    );
    for entry in &entries {
        assert_eq!(entry.group, "命令區");
        assert!(!entry.needs_vim, "freeze does not need vim");
        assert!(entry.action.contains("凍結"), "action names the feature");
        assert!(!entry.desc.is_empty(), "each entry carries a description");
    }
    let mut h = Harness::help_overlay();
    h.press(KeyCode::Char('?'));
    assert_eq!(h.state.overlay().kind(), Some(OverlayKind::Help));
    h.render();
    let text = h.buffer_text();
    assert!(
        text.contains(":freeze off"),
        "overlay must list :freeze off:\n{text}"
    );
    assert!(
        compact(&text).contains(&compact("凍結窗格")),
        "overlay must list the action"
    );
}

// ---- 繪製：2×2 畫面與分割線（#198） ----

#[test]
fn narrow_terminal_clips_frozen_columns_and_keeps_one_scrollable_column() {
    // 寬 30：扣掉外框與列號欄的預算只塞得下一個凍結欄、分割線與一欄可捲動；
    // 凍結欄優先，但可捲動區至少留一欄（欄寬可能被右邊框裁切）。
    let mut h = Harness::new(30, 20);
    put_text(&mut h, 0, 0, "frozen-A");
    h.place_cursor(0, 1);
    type_cmd(&mut h, "freeze");
    h.render();
    let viewport = h.state.viewport();
    assert_eq!(viewport.frozen_cols, 1, "one frozen column fits");
    assert!(viewport.cols >= 1, "the scrollable pane keeps one column");
    assert!(h.buffer_text().contains('│'), "the divider is still drawn");
}

#[test]
fn freeze_draws_two_divider_lines_with_a_crossing_cell() {
    let mut h = Harness::new(80, 20);
    h.place_cursor(2, 2);
    type_cmd(&mut h, "freeze");
    h.render();
    let text = h.buffer_text();
    assert!(
        text.contains('─'),
        "horizontal divider must be drawn:\n{text}"
    );
    assert!(text.contains('┼'), "crossing cell must be drawn:\n{text}");
    // 垂直分割線在資料列上（表頭與每一列都有）；表頭的欄名順序 A B │ C。
    let header = grid_line(&h, 1);
    let b = header.find('B').expect("frozen column B in header");
    let divider = header[b..]
        .find('│')
        .map(|offset| b + offset)
        .expect("vertical divider after enclosed columns");
    let c = header.find('C').expect("scrollable column C in header");
    assert!(
        b < divider && divider < c,
        "order must be A B │ C: {header}"
    );
}

#[test]
fn scrolling_down_keeps_frozen_rows_and_their_content() {
    let mut h = Harness::new(80, 20);
    stage_rows(&mut h, 40);
    put_text(&mut h, 0, 1, "HEAD");
    h.place_cursor(2, 1);
    type_cmd(&mut h, "freeze");
    h.render();
    let before_top = h.state.viewport().top;
    assert_eq!(
        before_top, 2,
        "frozen rows are not part of the scroll origin"
    );

    h.place_cursor(30, 1);
    h.render();
    assert!(
        h.state.viewport().top > before_top,
        "following the cursor must scroll the scrollable pane"
    );
    assert_eq!(h.state.viewport().frozen_rows, 2);
    h.render();
    let frozen_row = grid_line(&h, 2);
    assert!(
        frozen_row.contains("r00"),
        "row 1 must stay pinned: {frozen_row}"
    );
    assert!(
        frozen_row.contains("HEAD"),
        "row 1 cell B must stay: {frozen_row}"
    );
    let second = grid_line(&h, 3);
    assert!(second.contains("r01"), "row 2 must stay pinned: {second}");
    // 分割線仍在凍結列正下方。
    let divider = grid_line(&h, 4);
    assert!(
        divider.contains('─'),
        "divider must stay under frozen rows: {divider}"
    );
    assert!(
        !grid_line(&h, 5).contains("r00"),
        "scrollable rows must start after the divider"
    );
}

#[test]
fn scrolling_right_keeps_frozen_columns_and_their_content() {
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 0, "ID");
    put_text(&mut h, 1, 0, "A-1");
    put_text(&mut h, 0, 1, "NAME");
    put_text(&mut h, 1, 1, "Ada");
    h.place_cursor(0, 2);
    type_cmd(&mut h, "freeze");
    h.render();
    assert_eq!(
        h.state.viewport().left,
        2,
        "left starts after the frozen columns"
    );

    h.place_cursor(1, 30);
    h.render();
    assert!(
        h.state.viewport().left > 2,
        "following the cursor must scroll the scrollable pane"
    );
    assert_eq!(h.state.viewport().frozen_cols, 2);
    h.render();
    let header = grid_line(&h, 1);
    assert!(header.contains('A'), "frozen column A must stay: {header}");
    assert!(header.contains('B'), "frozen column B must stay: {header}");
    assert!(!header.contains(" C "), "column C scrolled away: {header}");
    let first = grid_line(&h, 2);
    assert!(first.contains("ID"), "frozen cell A1 must stay: {first}");
    assert!(first.contains("NAME"), "frozen cell B1 must stay: {first}");
}

#[test]
fn frozen_rows_still_follow_horizontal_scroll() {
    // Excel 2×2：凍結列不隨垂直捲動，但仍跟著水平捲動（#198 US9）。
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 0, "label");
    put_text(&mut h, 0, 20, "far-cell");
    h.place_cursor(2, 0);
    type_cmd(&mut h, "freeze");
    h.render();
    assert!(!h.buffer_text().contains("far-cell"));
    h.place_cursor(1, 20);
    h.render();
    assert!(
        h.state.viewport().left > 0,
        "horizontal follow scrolled right"
    );
    let frozen_row = grid_line(&h, 2);
    assert!(
        frozen_row.contains("far-cell"),
        "the frozen row shows the scrolled columns: {frozen_row}"
    );
}

#[test]
fn frozen_columns_still_follow_vertical_scroll() {
    // Excel 2×2：凍結欄不隨水平捲動，但仍跟著垂直捲動（#198 US9）。
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 10, 1, "b-eleven");
    put_text(&mut h, 20, 1, "b-twenty-one");
    h.place_cursor(2, 1);
    type_cmd(&mut h, "freeze");
    h.render();
    h.place_cursor(20, 1);
    h.render();
    assert!(h.state.viewport().top > 0, "vertical follow scrolled down");
    let (x, y) = screen_cell(&h, "B", "11");
    let drawn = screen_row(&h, y);
    assert!(
        drawn[x as usize..].contains("b-eleven"),
        "the frozen column shows the scrolled row: {drawn}"
    );
}

#[test]
fn freeze_clips_the_frozen_segment_before_the_scrollable_pane() {
    // 高度 9：grid 6 列 → 可見行 3；凍結 2 列時只能畫 1 列 + 分割線，
    // 可捲動區至少留 1 列（凍結段從尾端裁切）。
    let mut h = Harness::new(80, 9);
    stage_rows(&mut h, 10);
    h.place_cursor(8, 0);
    type_cmd(&mut h, "freeze");
    h.render();
    assert_eq!(
        h.state.frozen(),
        (8, 0),
        "configured split keeps both numbers"
    );
    let viewport = h.state.viewport();
    assert_eq!(viewport.frozen_rows, 1, "only one frozen row fits");
    assert_eq!(viewport.lines, 1, "the scrollable pane keeps one line");
    let text = h.buffer_text();
    assert!(text.contains("r00"), "frozen row is drawn first:\n{text}");
    assert!(text.contains('─'), "divider still fits:\n{text}");
    assert!(
        !text.contains("r01"),
        "clipped frozen rows are not drawn:\n{text}"
    );
}

#[test]
fn divider_runs_down_a_hard_newline_rows_continuation_line() {
    // 使用者回報：凍結後在編輯窗格按 Ctrl-J，列長成兩條畫面列，第二條的
    // 垂直分割線不見了。分割線欄是畫面家具：列有幾條畫面列，它就有幾個
    // `│`（ADR-0046 §4 修訂）。
    let mut h = Harness::new(80, 20);
    h.place_cursor(1, 1);
    type_cmd(&mut h, "freeze");
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "hello");
    h.press_with_mods(KeyCode::Char('j'), KeyModifiers::CONTROL);
    type_str(&mut h, "world");
    h.render();
    let first = row_with(&h, "hello");
    let second = row_with(&h, "world");
    assert_eq!(
        second,
        first + 1,
        "the hard newline takes the next display line"
    );
    // 續行必須留在同一列：列號 gutter 只在該列的第一條畫面列出現。若 Ctrl-J
    // 退化成確認下移，「world」會是下一列（gutter 有數字）的第一行。
    assert!(
        grid_line(&h, first).starts_with("│2"),
        "the first line is row 2:\n{}",
        h.buffer_text()
    );
    assert!(
        grid_line(&h, second).starts_with("│ "),
        "the continuation line keeps a blank gutter:\n{}",
        h.buffer_text()
    );
    assert!(
        grid_line(&h, second + 1).starts_with("│3"),
        "the next row starts after the continuation line:\n{}",
        h.buffer_text()
    );
    assert_divider_down(&h, divider_x(&h), first, second);
}

#[test]
fn divider_runs_down_a_wrapped_rows_continuation_lines() {
    // 另一個列高來源是 W 折行（不靠編輯緩衝）：續行的分割線同樣不能斷。
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 1, 0, "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ");
    h.place_cursor(0, 1);
    type_cmd(&mut h, "freeze");
    h.press(KeyCode::Char('W'));
    h.render();
    let first = row_with(&h, "0123456789AB");
    let last = row_with(&h, "OPQRSTUVWXYZ");
    assert_eq!(last, first + 2, "the column width wraps into three lines");
    assert_divider_down(&h, divider_x(&h), first, last);
}

#[test]
fn divider_runs_through_the_frozen_segments_wrapped_lines() {
    // 凍結段內被列高預算裁切的折行列也一樣：裁掉的是列，不是分割線。
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 0, "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ");
    h.place_cursor(2, 1);
    type_cmd(&mut h, "freeze");
    h.press(KeyCode::Char('W'));
    h.render();
    let first = row_with(&h, "0123456789AB");
    let second = row_with(&h, "CDEFGHIJKLMN");
    assert_eq!(second, first + 1, "the frozen row keeps two display lines");
    assert_divider_down(&h, divider_x(&h), first, second);
}

// ---- 生命週期（#198） ----

#[test]
fn freeze_is_per_sheet_and_survives_switching_back() {
    let mut h = Harness::new(80, 20);
    h.place_cursor(2, 2);
    type_cmd(&mut h, "freeze");
    assert_eq!(h.state.frozen(), (2, 2));

    // 新增第二張表會切過去：那裡沒有凍結。
    h.state.add_sheet("Data");
    h.render();
    assert_eq!(h.state.active_sheet(), 1);
    assert_eq!(h.state.frozen(), (0, 0), "freeze is per worksheet");

    // 切回第一張：凍結還在。
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('T'));
    h.render();
    assert_eq!(h.state.active_sheet(), 0);
    assert_eq!(h.state.frozen(), (2, 2));
}

#[test]
fn freeze_is_cleared_by_a_new_document() {
    let mut h = Harness::new(80, 20);
    h.place_cursor(2, 2);
    type_cmd(&mut h, "freeze");
    assert!(!type_cmd(&mut h, "new"));
    assert_eq!(h.state.frozen(), (0, 0), ":new replaces the workbook");
}

#[test]
fn opening_another_document_clears_the_freeze() {
    let fixture = committed_fixture("xls/formulas.xls");
    let mut h = Harness::new(80, 20);
    h.place_cursor(2, 2);
    type_cmd(&mut h, "freeze");
    let command = format!("e {}", fixture.display());
    assert!(!type_cmd(&mut h, &command));
    assert_eq!(h.state.frozen(), (0, 0), ":e installs a fresh workbook");
}

#[test]
fn undo_restores_the_freeze_and_redo_reapplies_it() {
    let mut h = Harness::new(80, 20);
    h.place_cursor(2, 2);
    type_cmd(&mut h, "freeze");
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.frozen(), (0, 0), "u must revert the freeze");
    h.press_with_mods(KeyCode::Char('r'), crossterm::event::KeyModifiers::CONTROL);
    assert_eq!(h.state.frozen(), (2, 2), "Ctrl-R must reapply");
}

// ---- 游標、選取與滑鼠（#198） ----

#[test]
fn cursor_can_enter_the_frozen_pane_and_edit() {
    let mut h = Harness::new(80, 20);
    h.place_cursor(2, 2);
    type_cmd(&mut h, "freeze");
    h.place_cursor(0, 0);
    h.render();
    // 直接編輯凍結區：選取列 0 欄 0、輸入後確認。
    edit_commit(&mut h, 0, 0, "top-left");
    assert_eq!(
        h.state.value(0, 0),
        crate::model::Value::Text("top-left".into())
    );
    assert_eq!(
        h.state.frozen(),
        (2, 2),
        "editing must not clear the freeze"
    );
    h.render();
    assert_eq!(h.state.cursor(), (0, 0));
    let (x, y) = screen_cell(&h, "A", "1");
    let drawn = screen_row(&h, y);
    let start = x as usize;
    assert!(
        drawn[start..].contains("top-left"),
        "the frozen row must draw the edit: {drawn}"
    );
}

#[test]
fn mouse_click_selects_a_frozen_cell_and_wheel_only_scrolls_the_scrollable_pane() {
    let mut h = Harness::new(80, 20);
    stage_rows(&mut h, 40);
    h.place_cursor(2, 2);
    type_cmd(&mut h, "freeze");
    h.render();

    // 點凍結區的 A3（列 2、欄 0）：游標落到該格，仍是同一個凍結設定。
    let (x, y) = screen_cell(&h, "A", "3");
    h.mouse(
        MouseEventKind::Down(crossterm::event::MouseButton::Left),
        x,
        y,
    );
    assert_eq!(h.state.cursor(), (2, 0));
    assert_eq!(h.state.frozen(), (2, 2));

    // 滾輪在任何位置都只捲可捲動區；水平滾輪不把凍結欄捲走。
    let top_before = h.state.viewport().top;
    h.mouse(MouseEventKind::ScrollDown, 10, 5);
    assert!(h.state.viewport().top > top_before);
    h.mouse(MouseEventKind::ScrollUp, 10, 5);
    h.mouse(MouseEventKind::ScrollUp, 10, 5);
    h.mouse(MouseEventKind::ScrollUp, 10, 5);
    assert_eq!(
        h.state.viewport().top,
        h.state.frozen().0,
        "wheel up stops at the split line"
    );
    h.mouse(MouseEventKind::ScrollLeft, 10, 5);
    h.mouse(MouseEventKind::ScrollLeft, 10, 5);
    assert_eq!(
        h.state.viewport().left,
        h.state.frozen().1,
        "wheel left stops at the split line"
    );
}

#[test]
fn overflow_stops_at_the_vertical_divider() {
    // A1 寬過凍結欄：凍結段右緣截斷，可捲動段不得承接（ADR-0046 §5）。
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 0, "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ");
    h.place_cursor(0, 1);
    type_cmd(&mut h, "freeze");
    h.render();
    let row = grid_line(&h, 2);
    assert!(
        row.contains("0123456789AB"),
        "frozen column keeps its slice: {row}"
    );
    assert!(
        !row.contains("CDEFGHIJKLMN"),
        "the next frozen column must not borrow: {row}"
    );
    assert!(
        !row.contains("OPQRSTUVWXYZ"),
        "the scrollable pane must not borrow frozen text: {row}"
    );

    // 對照：取消凍結、回到 A 欄後，A 的溢出照 ADR-0008 一路往右。
    type_cmd(&mut h, "freeze off");
    h.place_cursor(0, 0);
    h.render();
    let spilled = grid_line(&h, 2);
    assert!(
        spilled.contains("CDEFGHIJKLMN"),
        "without a divider spill goes on: {spilled}"
    );
}

// ---- 凍結段高度預算（ADR-0046 修訂） ----

#[test]
fn wrapped_frozen_row_keeps_the_next_frozen_row_visible() {
    // 回歸（ADR-0046 修訂）：B3 凍結、A1 約 40 字、W 開啟。A1 折成四條畫面
    // 列，第 2 列的列號接在續行下面；舊算法把凍結段的顯示行預算當成凍結列
    // 數（B3 → 2 行），A1 一折行就把兩行用光，第 2 列連列號一起被跳過。
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 0, "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcd");
    h.place_cursor(2, 1);
    type_cmd(&mut h, "freeze");
    assert_eq!(h.state.frozen(), (2, 1));
    h.press(KeyCode::Char('W'));
    h.render();

    let viewport = h.state.viewport();
    assert_eq!(viewport.frozen_rows, 2, "both frozen rows are drawn");
    assert_eq!(
        viewport.lines, 8,
        "the scrollable pane gives the wrapped row its four lines"
    );
    assert!(grid_line(&h, 2).starts_with("│1"), "first frozen row");
    for (y, text) in [
        (2, "0123456789AB"),
        (3, "CDEFGHIJKLMN"),
        (4, "OPQRSTUVWXYZ"),
        (5, "abcd"),
    ] {
        assert!(
            grid_line(&h, y).contains(text),
            "A1 wrapped line at {y} must read {text}: {}",
            h.buffer_text()
        );
    }

    let second_row = assert_row_number_at_first_line(&h, "2");
    let divider = grid_line(&h, second_row + 1);
    assert!(
        divider.contains('─'),
        "divider follows the second frozen row: {divider}"
    );
    let first_scroll = grid_line(&h, second_row + 2);
    assert!(
        first_scroll.starts_with("│3"),
        "scroll pane starts at row 3: {first_scroll}"
    );
}

#[test]
fn a_tall_stored_frozen_row_keeps_the_next_frozen_row_visible() {
    // 列高來源不只 W：手動列高 3 的凍結列也把後續列往下推，不再以凍結列數
    // （B3 → 2 行）封頂。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('+'));
    h.press(KeyCode::Char('+'));
    assert_eq!(h.state.row_height(0), 3);
    h.place_cursor(2, 1);
    type_cmd(&mut h, "freeze");
    h.render();

    let viewport = h.state.viewport();
    assert_eq!(viewport.frozen_rows, 2, "both frozen rows are drawn");
    assert_eq!(viewport.lines, 9, "14 − (3 + 1) − 1");
    assert_row_number_at_first_line(&h, "2");
}

#[test]
fn a_hard_break_in_a_frozen_row_keeps_the_next_frozen_row_visible() {
    // W 關但含格內換行：顯示列高同樣往下推，不佔用後續凍結列的額度。
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 0, "a\nb\nc\nd");
    h.place_cursor(2, 1);
    type_cmd(&mut h, "freeze");
    h.render();

    let viewport = h.state.viewport();
    assert_eq!(viewport.frozen_rows, 2, "both frozen rows are drawn");
    assert_eq!(viewport.lines, 8, "14 − (4 + 1) − 1");
    assert_row_number_at_first_line(&h, "2");
}

#[test]
fn editing_a_frozen_row_keeps_the_next_frozen_row_visible() {
    // 編輯緩衝也是列高來源（ADR-0058 §5）：Insert 中把凍結列撐高時，後續
    // 凍結列不能消失。
    let mut h = Harness::new(80, 20);
    h.place_cursor(2, 1);
    type_cmd(&mut h, "freeze");
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "hello");
    h.press_with_mods(KeyCode::Char('j'), KeyModifiers::CONTROL);
    type_str(&mut h, "world");
    h.render();

    let viewport = h.state.viewport();
    assert_eq!(viewport.frozen_rows, 2, "both frozen rows are drawn");
    assert_eq!(viewport.lines, 10, "14 − (2 + 1) − 1");
    assert_row_number_at_first_line(&h, "2");
}

#[test]
fn a_partially_clipped_frozen_row_keeps_its_number() {
    // 終端小到放不下第二個凍結列：第一列只畫前三條續行，列號留在第一條；
    // 第二列被裁到 0 行，整列（含列號）不出現。
    let mut h = Harness::new(80, 11);
    put_text(&mut h, 0, 0, &"x".repeat(150));
    h.place_cursor(2, 1);
    type_cmd(&mut h, "freeze");
    h.press(KeyCode::Char('W'));
    h.render();

    let viewport = h.state.viewport();
    assert_eq!(viewport.frozen_rows, 1, "the second frozen row is clipped");
    assert_eq!(viewport.lines, 1, "the scrollable pane keeps one line");
    let first_row = assert_row_number_at_first_line(&h, "1");
    assert!(
        grid_line(&h, first_row + 2).contains('x'),
        "the partial row draws three display lines:\n{}",
        h.buffer_text()
    );
    assert!(
        !h.buffer_text().lines().any(|line| line.starts_with("│2")),
        "a row clipped to zero lines leaves no ghost row number:\n{}",
        h.buffer_text()
    );
}

// ---- 游標、選取與滑鼠（續，#198） ----

#[test]
fn half_page_step_uses_the_scrollable_pane_height() {
    // 可見行 14、凍結 2 列 + 分割線 1 列 → 可捲動區 11 列；半頁 = 5。
    let mut h = Harness::new(80, 20);
    h.place_cursor(2, 0);
    type_cmd(&mut h, "freeze");
    h.render();
    assert_eq!(h.state.viewport().lines, 11);
    h.press_with_mods(KeyCode::Char('d'), crossterm::event::KeyModifiers::CONTROL);
    assert_eq!(
        h.state.cursor().0,
        7,
        "Ctrl-D moves half the scrollable pane"
    );
    h.press_with_mods(KeyCode::Char('u'), crossterm::event::KeyModifiers::CONTROL);
    assert_eq!(h.state.cursor().0, 2, "Ctrl-U returns the same step");
}

#[test]
fn selection_spans_the_divider_and_styles_both_segments() {
    use ratatui::style::Color;
    let mut h = Harness::new(80, 20);
    h.place_cursor(2, 2);
    type_cmd(&mut h, "freeze");
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('v'));
    h.place_cursor(4, 4);
    h.render();
    assert_eq!(h.state.selection_footprint().bounds(), (0, 0, 4, 4));
    let (x1, y1) = screen_cell(&h, "A", "1");
    assert_eq!(
        cell_bg(&h, x1, y1),
        Color::Yellow,
        "frozen corner is selected"
    );
    let (x2, y2) = screen_cell(&h, "E", "5");
    assert_eq!(
        cell_bg(&h, x2, y2),
        Color::Blue,
        "active corner is the cursor"
    );
}

#[test]
fn structural_changes_keep_the_split_line_counts() {
    let mut h = Harness::new(80, 20);
    h.place_cursor(2, 2);
    type_cmd(&mut h, "freeze");
    h.state.insert_row_at(0);
    h.state.delete_row_at(0);
    h.state.insert_col_at(0);
    h.state.delete_col_at(0);
    assert_eq!(h.state.frozen(), (2, 2), "the split line is a fixed count");
}

// ---- 合併的跨線規則（#198） ----

#[test]
fn merge_cannot_cross_an_existing_split_line() {
    let mut h = Harness::new(80, 20);
    h.place_cursor(2, 2);
    type_cmd(&mut h, "freeze");
    // 選取橫跨列分割線（B2:C3）：凍結的列在上、選取跨到下面。
    h.place_cursor(1, 1);
    h.press(KeyCode::Char('v'));
    h.place_cursor(2, 2);
    assert!(!type_cmd(&mut h, "merge"));
    let status = h.state.status().unwrap_or_default();
    assert!(
        status.contains("分割線"),
        "refusal must name the split: {status}"
    );
    assert_eq!(h.state.merged_count(), 0, "refused merge writes nothing");
    assert_eq!(h.state.frozen(), (2, 2));
    // Visual 的 `M` 走同一個接縫，同樣拒絕。
    h.press(KeyCode::Char('v'));
    h.place_cursor(1, 1);
    h.press(KeyCode::Char('M'));
    assert_eq!(
        h.state.merged_count(),
        0,
        "Visual M must obey the split too"
    );
}

#[test]
fn merge_below_and_right_of_the_split_still_works() {
    let mut h = Harness::new(80, 20);
    h.place_cursor(2, 2);
    type_cmd(&mut h, "freeze");
    h.place_cursor(3, 3);
    h.press(KeyCode::Char('v'));
    h.place_cursor(4, 4);
    assert!(!type_cmd(&mut h, "merge"));
    assert_eq!(h.state.merged_count(), 1);
    assert_eq!(
        h.state.status().unwrap_or_default().split('；').next(),
        Some("合併 D4:E5")
    );
}

#[test]
fn freeze_is_refused_when_the_split_would_cut_a_merge() {
    let mut h = Harness::new(80, 20);
    // 直向合併 A1:A3；分割線落在其內部（列 2）。
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('v'));
    h.place_cursor(2, 0);
    type_cmd(&mut h, "merge");
    assert_eq!(h.state.merged_count(), 1);
    // B3 不在合併內，游標停那裡；凍結列 2 會切開 A1:A3。
    h.place_cursor(2, 1);
    let depth = h.state.undo_depth();
    assert!(!type_cmd(&mut h, "freeze"));
    let status = h.state.status().unwrap_or_default();
    assert!(
        status.contains("A1:A3"),
        "refusal must name the region: {status}"
    );
    assert_eq!(h.state.frozen(), (0, 0));
    assert_eq!(
        h.state.undo_depth(),
        depth,
        "freeze refusal must not push history"
    );
}
