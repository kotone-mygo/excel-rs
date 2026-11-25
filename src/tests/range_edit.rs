//! 範圍編輯、重播與預覽。
//!
//! #131 從 `src/tests.rs` 依區域拆出；行為與介面不變。

use crossterm::event::{KeyCode, KeyModifiers};

use crate::model::{MAX_COLS, MAX_ROWS};

use crate::test_support::*;
use crate::vim::Mode;

/// 畫面某格的前景、背景與修飾（#110：預覽暗色、選取底色保留的斷言）。
fn cell_style(
    h: &Harness,
    column: u16,
    row: u16,
) -> (
    ratatui::style::Color,
    ratatui::style::Color,
    ratatui::style::Modifier,
) {
    let cell = &h.terminal.backend().buffer()[(column, row)];
    (cell.fg, cell.bg, cell.modifier)
}

// ---- 範圍編輯（#109）：Visual `i`／`a` 逐格插入、整區一筆提交。 ----

/// 3x2 混合內容 fixture：文字／公式／空格／數字各一，另兩格空白。
///
/// 選取左上 `(0,0)` 到右下 `(2,1)`，作用格停在右下角。
fn stage_range_edit_mixed(h: &mut Harness) {
    put_cell(h, 0, 0, "alpha");
    put_cell(h, 0, 1, "=1+1");
    put_cell(h, 1, 1, "42");
    put_cell(h, 2, 0, "tail");
    select_rect(h, 0, 0, 2, 1);
}

#[test]
fn range_edit_i_prefixes_every_cell_and_commits_once() {
    use crate::model::Value;
    let mut h = Harness::new(80, 20);
    stage_range_edit_mixed(&mut h);

    h.press(KeyCode::Char('i'));
    assert_eq!(h.state.mode(), Mode::Insert);
    assert_eq!(h.state.status(), Some("範圍編輯 3x2"));
    assert_eq!(
        h.state.selection_footprint().bounds(),
        (0, 0, 2, 1),
        "the Visual rectangle must survive into the edit session"
    );
    h.render();
    assert!(
        compact(&h.buffer_text()).contains(&compact("範圍編輯 3x2")),
        "entry status must show the region size:\n{}",
        h.buffer_text()
    );
    assert!(
        h.buffer_text().contains("Sheet1!A1:B3"),
        "range edit must keep the Visual rectangle highlighted:\n{}",
        h.buffer_text()
    );

    type_str(&mut h, "x");
    h.press(KeyCode::Enter);

    // 六格都是插入段＋錨定內容；公式格變成文字（同一套輸入分類規則）。
    assert_eq!(h.state.cell_text(0, 0), "xalpha");
    assert_eq!(h.state.cell_text(0, 1), "x=1+1");
    assert_eq!(h.state.cell(0, 1).formula, None);
    assert_eq!(h.state.value(0, 1), Value::Text("x=1+1".to_string()));
    assert_eq!(h.state.cell_text(1, 0), "x");
    assert_eq!(h.state.cell_text(1, 1), "x42");
    assert_eq!(h.state.cell_text(2, 0), "xtail");
    assert_eq!(h.state.cell_text(2, 1), "x");
    // 整區一筆提交、一筆 undo，標籤與狀態都看得到。
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.selection().anchor, None, "confirm must exit Visual");
    assert_eq!(h.state.cursor(), (3, 1), "Enter moves down from the anchor");
    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(h.state.last_undo_label(), Some("範圍編輯 3x2"));
    assert_eq!(h.state.status(), Some("已套用 6 格"));
    h.render();
    assert!(
        compact(&h.status_rows()[0]).contains(&compact("已套用 6 格")),
        "status line must show the applied count:\n{}",
        h.buffer_text()
    );

    // 一次 `u` 還原整區。
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.cell_text(0, 0), "alpha");
    assert_eq!(
        h.state.cell(0, 1).formula.as_ref().map(|f| f.as_str()),
        Some("=1+1")
    );
    assert_eq!(h.state.cell_text(1, 0), "");
    assert_eq!(h.state.cell_text(1, 1), "42");
    assert_eq!(h.state.cell_text(2, 0), "tail");
}

#[test]
fn range_edit_a_appends_every_cell_and_footnotes_formula_errors() {
    use crate::model::Value;
    let mut h = Harness::new(80, 20);
    stage_range_edit_mixed(&mut h);

    h.press(KeyCode::Char('a'));
    assert_eq!(h.state.mode(), Mode::Insert);
    assert_eq!(h.state.status(), Some("範圍編輯 3x2"));
    type_str(&mut h, "x");
    h.press(KeyCode::Enter);

    assert_eq!(h.state.cell_text(0, 0), "alphax");
    // 公式格尾端接字變成解析失敗的公式，錯誤在狀態列以格數尾註。
    assert_eq!(
        h.state.cell(0, 1).formula.as_ref().map(|f| f.as_str()),
        Some("=1+1x")
    );
    assert!(
        matches!(h.state.value(0, 1), Value::Error(_)),
        "appended formula must evaluate to an error value"
    );
    assert_eq!(h.state.cell_text(1, 0), "x");
    assert_eq!(h.state.cell_text(1, 1), "42x");
    assert_eq!(h.state.cell_text(2, 0), "tailx");
    assert_eq!(h.state.cell_text(2, 1), "x");
    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(h.state.last_undo_label(), Some("範圍編輯 3x2"));
    assert_eq!(h.state.status(), Some("已套用 6 格（1 格公式錯誤）"));
    h.render();
    assert!(
        compact(&h.status_rows()[0]).contains(&compact("已套用 6 格（1 格公式錯誤）")),
        "status must footnote the formula error count:\n{}",
        h.buffer_text()
    );
}

#[test]
fn range_edit_footnotes_precision_loss_after_formula_errors() {
    // 同一段插入段：數字格變成 16 位有效數字（精度損失）、公式格解析失敗。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "123456789012345");
    put_cell(&mut h, 0, 1, "=SUM(");
    select_rect(&mut h, 0, 0, 0, 1);

    h.press(KeyCode::Char('a'));
    type_str(&mut h, "0");
    h.press(KeyCode::Enter);

    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(
        h.state.status(),
        Some("已套用 2 格（1 格公式錯誤、1 格精度損失）")
    );
    h.render();
    assert!(
        compact(&h.status_rows()[0])
            .contains(&compact("已套用 2 格（1 格公式錯誤、1 格精度損失）")),
        "status must footnote errors before precision:\n{}",
        h.buffer_text()
    );
}

#[test]
fn range_edit_cancel_writes_nothing_and_keeps_selection() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "a");
    put_cell(&mut h, 1, 1, "b");
    select_rect(&mut h, 0, 0, 1, 1);
    let before_cells = [(0, 0, "a"), (0, 1, ""), (1, 0, ""), (1, 1, "b")];

    h.press(KeyCode::Char('i'));
    type_str(&mut h, "Z");
    h.press_with_mods(KeyCode::Char('c'), KeyModifiers::CONTROL);

    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(h.state.selection_footprint().bounds(), (0, 0, 1, 1));
    assert_eq!(h.state.selection().anchor, Some((0, 0)));
    assert_eq!(h.state.cursor(), (1, 1));
    assert!(h.state.editor().is_none());
    for (row, col, want) in before_cells {
        assert_eq!(
            h.state.cell_text(row, col),
            want,
            "cancel must not write ({row},{col})"
        );
    }
    assert_eq!(h.state.undo_depth(), 0);
    // 取消後不得留下進入時的範圍訊息（回 Visual，選取保留）。
    assert_eq!(h.state.status(), None, "cancel must clear the entry status");
    h.render();
    assert!(
        !h.buffer_text().contains("範圍編輯"),
        "cancel must not leave the stale entry status:\n{}",
        h.buffer_text()
    );

    // 選取保留，可直接 `a` 重來。
    h.press(KeyCode::Char('a'));
    type_str(&mut h, "Q");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.cell_text(0, 0), "aQ");
    assert_eq!(h.state.cell_text(1, 1), "bQ");
    assert_eq!(h.state.undo_depth(), 1);
}

#[test]
fn single_cell_insert_cancel_keeps_existing_status() {
    // 只有範圍編輯的取消清狀態；單格 Insert 的取消不碰先前訊息。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('/'));
    type_str(&mut h, "zzz");
    h.press(KeyCode::Enter);
    assert_eq!(h.state.status(), Some("無命中：zzz"));

    h.press(KeyCode::Char('i'));
    type_str(&mut h, "X");
    h.press_with_mods(KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert!(h.state.editor().is_none());
    assert_eq!(
        h.state.status(),
        Some("無命中：zzz"),
        "single-cell cancel must not clear the status"
    );
}

#[test]
fn range_edit_empty_confirm_is_noop_but_still_exits() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "a");
    put_cell(&mut h, 1, 1, "b");
    select_rect(&mut h, 0, 0, 1, 1);
    let workbook = h.state.workbook_snapshot();

    h.press(KeyCode::Char('i'));
    h.press(KeyCode::Enter);

    assert_eq!(h.state.workbook_snapshot(), workbook);
    assert_eq!(h.state.undo_depth(), 0);
    assert_eq!(h.state.last_undo_label(), None);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.selection().anchor, None);
    assert_eq!(h.state.cursor(), (2, 1), "Enter still applies its move");
    assert_eq!(
        h.state.status(),
        Some("已套用 0 格"),
        "an empty confirm must report zero applied cells"
    );
    h.render();
    assert!(
        compact(&h.status_rows()[0]).contains(&compact("已套用 0 格")),
        "status line must report zero applied cells:\n{}",
        h.buffer_text()
    );
    assert!(
        !h.buffer_text().contains("範圍編輯"),
        "the entry status must not survive a no-op confirm:\n{}",
        h.buffer_text()
    );
}

#[test]
fn range_edit_empty_confirm_does_not_overwrite_repeat() {
    // 先建立一筆可重播的編輯，再做一次空範圍確認：重播暫存器不得被覆寫。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 2, 2, "seed");
    h.place_cursor(2, 2);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "R");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.cell_text(2, 2), "Rseed");

    put_cell(&mut h, 0, 0, "a");
    put_cell(&mut h, 1, 1, "b");
    select_rect(&mut h, 0, 0, 1, 1);
    h.press(KeyCode::Char('a'));
    h.press(KeyCode::Enter);
    assert_eq!(h.state.undo_depth(), 1, "empty confirm must not push");

    // `.` 仍重播先前的單格編輯（C3 的整格結果），不是空的範圍編輯。
    h.place_cursor(4, 0);
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.cell_text(4, 0), "Rseed");
    assert_eq!(h.state.undo_depth(), 2);
}

#[test]
fn visual_single_cell_a_matches_normal_append() {
    let mut baseline = Harness::new(80, 20);
    put_cell(&mut baseline, 0, 0, "Hi");
    baseline.press(KeyCode::Char('a'));
    type_str(&mut baseline, "X");
    baseline.press(KeyCode::Esc);

    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "Hi");
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('a'));
    assert_eq!(h.state.mode(), Mode::Insert);
    type_str(&mut h, "X");
    h.press(KeyCode::Esc);

    assert_eq!(h.state.cell_text(0, 0), "HiX");
    assert_eq!(h.state.cell(0, 0), baseline.state.cell(0, 0));
    assert_eq!(h.state.cursor(), baseline.state.cursor());
    assert_eq!(h.state.undo_depth(), baseline.state.undo_depth());
    assert_eq!(h.state.last_undo_label(), baseline.state.last_undo_label());
    assert_eq!(h.state.selection().anchor, None, "no residual selection");
}

#[test]
fn visual_single_cell_i_matches_normal_insert() {
    use crate::model::Value;
    let mut baseline = Harness::new(80, 20);
    put_cell(&mut baseline, 0, 0, "Hi");
    baseline.press(KeyCode::Char('i'));
    type_str(&mut baseline, "X");
    baseline.press(KeyCode::Enter);

    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "Hi");
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('i'));
    assert_eq!(h.state.mode(), Mode::Insert);
    type_str(&mut h, "X");
    h.press(KeyCode::Enter);

    assert_eq!(h.state.cell_text(0, 0), "XHi");
    assert_eq!(h.state.cell(0, 0), baseline.state.cell(0, 0));
    assert_eq!(h.state.value(0, 0), Value::Text("XHi".to_string()));
    assert_eq!(h.state.cursor(), baseline.state.cursor());
    assert_eq!(h.state.undo_depth(), baseline.state.undo_depth());
    assert_eq!(h.state.last_undo_label(), baseline.state.last_undo_label());
    assert_eq!(h.state.selection().anchor, None, "no residual selection");
}

#[test]
fn range_edit_anchored_content_survives_navigation() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "B");
    put_cell(&mut h, 0, 1, "C");
    select_rect(&mut h, 0, 0, 0, 1);

    h.press(KeyCode::Char('i'));
    type_str(&mut h, "X");
    // Delete／Left／Home／Backspace 都不能跨進錨定內容。
    h.press(KeyCode::Delete);
    h.press(KeyCode::Left);
    h.press(KeyCode::Home);
    h.press(KeyCode::Backspace);
    h.press(KeyCode::Esc);

    assert_eq!(h.state.cell_text(0, 0), "XB");
    assert_eq!(h.state.cell_text(0, 1), "XC");
    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(h.state.status(), Some("已套用 2 格"));
}

#[test]
fn range_edit_esc_confirms_stay_and_tab_confirms_right() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "a");
    put_cell(&mut h, 0, 1, "b");
    select_rect(&mut h, 0, 0, 0, 1);

    h.press(KeyCode::Char('i'));
    type_str(&mut h, "X");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor(), (0, 1), "Esc confirms and stays");
    assert_eq!(h.state.cell_text(0, 0), "Xa");
    assert_eq!(h.state.cell_text(0, 1), "Xb");
    assert_eq!(h.state.undo_depth(), 1);

    // Tab：確認整區後右移一格。
    put_cell(&mut h, 2, 0, "c");
    put_cell(&mut h, 2, 1, "d");
    select_rect(&mut h, 2, 0, 2, 1);
    h.press(KeyCode::Char('a'));
    type_str(&mut h, "Y");
    h.press(KeyCode::Tab);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor(), (2, 2), "Tab confirms and moves right");
    assert_eq!(h.state.cell_text(2, 0), "cY");
    assert_eq!(h.state.cell_text(2, 1), "dY");
    assert_eq!(h.state.undo_depth(), 2);
}

#[test]
fn range_edit_terminal_paste_stays_in_the_session() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "a");
    put_cell(&mut h, 0, 1, "b");
    select_rect(&mut h, 0, 0, 0, 1);

    h.press(KeyCode::Char('i'));
    h.paste("a\nb");
    h.render();

    // 整段只進插入段：不分段落格、不提交、格游標不動，仍留在 Insert。
    assert_eq!(h.state.mode(), Mode::Insert);
    assert_eq!(
        h.state.cursor(),
        (0, 1),
        "paste must not move the cell cursor"
    );
    assert_eq!(h.state.undo_depth(), 0, "paste must not commit a cell");
    assert_eq!(h.state.cell_text(0, 0), "a", "no cell was written by paste");
    assert_eq!(h.state.cell_text(0, 1), "b");
    // 畫面：矩形內看到「貼上的插入段＋錨定內容」，換行顯示成 `⏎`。
    let row = screen_row(&h, screen_cell(&h, "A", "1").1);
    assert!(
        row.contains("a⏎ba"),
        "the preview must show the pasted insert text:\n{row}"
    );
    assert!(
        h.buffer_text().contains("[I]"),
        "paste must keep the Insert session:\n{}",
        h.buffer_text()
    );
}

#[test]
fn range_edit_is_unavailable_with_vim_disabled() {
    // Vim 關閉時 Visual 只能由滑鼠拖曳建立（#105）；`i`／`a` 必須沒有動作。
    let mut h = Harness::new(80, 20);
    h.state.set_vim(false);
    put_cell(&mut h, 0, 0, "a");
    put_cell(&mut h, 1, 1, "b");
    h.render();
    let (x0, y0) = screen_cell(&h, "A", "1");
    let (x1, y1) = screen_cell(&h, "B", "2");
    left_click(&mut h, x0, y0);
    left_drag(&mut h, x1, y1);
    assert_eq!(h.state.mode(), Mode::Visual);
    let bounds = h.state.selection_footprint().bounds();
    let anchor = h.state.selection().anchor;

    h.press(KeyCode::Char('i'));
    h.press(KeyCode::Char('a'));

    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(h.state.selection_footprint().bounds(), bounds);
    assert_eq!(h.state.selection().anchor, anchor);
    assert!(h.state.editor().is_none());
    assert_eq!(h.state.undo_depth(), 0);
    assert_eq!(h.state.cell_text(0, 0), "a");
    assert_eq!(h.state.cell_text(1, 1), "b");
}

#[test]
fn range_edit_mouse_click_confirms_region_then_moves() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "a");
    put_cell(&mut h, 0, 1, "b");
    select_rect(&mut h, 0, 0, 0, 1);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "X");
    h.render();

    let (x, y) = screen_cell(&h, "D", "4");
    left_click(&mut h, x, y);

    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor(), (3, 3), "click moves after the commit");
    assert_eq!(h.state.selection().anchor, None);
    assert_eq!(h.state.cell_text(0, 0), "Xa");
    assert_eq!(h.state.cell_text(0, 1), "Xb");
    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(h.state.last_undo_label(), Some("範圍編輯 1x2"));
}

#[test]
fn range_edit_undo_redo_roundtrip() {
    let mut h = Harness::new(80, 20);
    stage_range_edit_mixed(&mut h);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "x");
    h.press(KeyCode::Enter);
    assert_eq!(h.state.undo_depth(), 1);

    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.cell_text(0, 0), "alpha");
    assert_eq!(
        h.state.cell(0, 1).formula.as_ref().map(|f| f.as_str()),
        Some("=1+1")
    );
    assert_eq!(h.state.cell_text(2, 1), "");
    assert_eq!(h.state.redo_depth(), 1);

    h.press_with_mods(KeyCode::Char('r'), KeyModifiers::CONTROL);
    assert_eq!(h.state.cell_text(0, 0), "xalpha");
    assert_eq!(h.state.cell_text(0, 1), "x=1+1");
    assert_eq!(h.state.cell_text(2, 1), "x");
    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(h.state.redo_depth(), 0);
}

// ---- 範圍編輯重播（#111）：`.` 在當前格重播同尺寸的範圍編輯。 ----

#[test]
fn range_edit_repeat_replays_region_size() {
    // 完成一次 3x2 的 `a` 後移到別處按 `.`：以當前格為左上，同尺寸、同插入段、
    // 同插入側重播，整區一筆提交；重播不重新記錄暫存器。
    let mut h = Harness::new(80, 20);
    stage_range_edit_mixed(&mut h);
    h.press(KeyCode::Char('a'));
    type_str(&mut h, "x");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.undo_depth(), 1);

    // 目標區先放文字：`a` 的插入段必須接在每一格尾端（方向被保留）。
    for (row, col, text) in [
        (5, 4, "p"),
        (5, 5, "q"),
        (6, 4, "r"),
        (6, 5, "s"),
        (7, 4, "t"),
        (7, 5, "=1+1"),
    ] {
        put_cell(&mut h, row, col, text);
    }
    h.place_cursor(5, 4);
    h.press(KeyCode::Char('.'));

    assert_eq!(h.state.cell_text(5, 4), "px");
    assert_eq!(h.state.cell_text(5, 5), "qx");
    assert_eq!(h.state.cell_text(6, 4), "rx");
    assert_eq!(h.state.cell_text(6, 5), "sx");
    assert_eq!(h.state.cell_text(7, 4), "tx");
    // 公式格尾端接字變成解析失敗的公式：重播沿用 #109 的公式錯誤尾註。
    assert_eq!(h.state.formula_text(7, 5).as_deref(), Some("=1+1x"));
    assert_eq!(h.state.undo_depth(), 2, "replay is one more undo entry");
    assert_eq!(h.state.last_undo_label(), Some("範圍編輯 3x2"));
    assert_eq!(h.state.status(), Some("已套用 6 格（1 格公式錯誤）"));
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor(), (5, 4), "replay must not move the cursor");

    // 重播不覆寫暫存器：第二次 `.` 仍是同一個 3x2 命令。
    h.place_cursor(10, 2);
    h.press(KeyCode::Char('.'));
    for row in 10..=12 {
        for col in 2..=3 {
            assert_eq!(h.state.cell_text(row, col), "x");
        }
    }
    assert_eq!(h.state.undo_depth(), 3);
    assert_eq!(h.state.last_undo_label(), Some("範圍編輯 3x2"));
}

#[test]
fn range_edit_repeat_clamps_to_grid_edge() {
    // 重播區域碰到表邊界時夾到表內：不報錯、不留部分結果，標籤與狀態用
    // 夾取後的有效尺寸；暫存器仍記原尺寸。
    let mut h = Harness::new(80, 20);
    select_rect(&mut h, 0, 0, 2, 1);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "x");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(h.state.last_undo_label(), Some("範圍編輯 3x2"));

    // 最後兩列、最後一欄：列夾成 2、欄夾成 1。
    let edge_row = MAX_ROWS - 2;
    let edge_col = MAX_COLS - 1;
    h.place_cursor(edge_row, edge_col);
    h.press(KeyCode::Char('.'));

    assert_eq!(h.state.cell_text(edge_row, edge_col), "x");
    assert_eq!(h.state.cell_text(edge_row + 1, edge_col), "x");
    assert_eq!(
        h.state.cell_text(edge_row, edge_col - 1),
        "",
        "cells outside the clamped region must stay untouched"
    );
    assert_eq!(h.state.undo_depth(), 2);
    assert_eq!(h.state.last_undo_label(), Some("範圍編輯 2x1"));
    assert_eq!(h.state.status(), Some("已套用 2 格"));

    // 最後一列、最後一欄：兩個軸都夾成 1x1，仍是一筆提交。
    h.place_cursor(MAX_ROWS - 1, MAX_COLS - 1);
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.cell_text(MAX_ROWS - 1, MAX_COLS - 1), "xx");
    assert_eq!(h.state.undo_depth(), 3);
    assert_eq!(h.state.last_undo_label(), Some("範圍編輯 1x1"));
    assert_eq!(h.state.status(), Some("已套用 1 格"));

    // 重播不覆寫暫存器：離開邊界後 `.` 仍是原本的 3x2。
    h.place_cursor(10, 10);
    h.press(KeyCode::Char('.'));
    for row in 10..=12 {
        for col in 10..=11 {
            assert_eq!(h.state.cell_text(row, col), "x");
        }
    }
    assert_eq!(h.state.undo_depth(), 4);
    assert_eq!(h.state.last_undo_label(), Some("範圍編輯 3x2"));
    assert_eq!(h.state.status(), Some("已套用 6 格"));
    assert_eq!(h.state.cursor(), (10, 10));
}

#[test]
fn range_edit_repeat_noop_keeps_history_and_register() {
    // 插入段是空白：文字格會多出空白（原命令因此被記錄），但數字格與公式格
    // 重新分類後與原字串相同；重播到只有數字／公式的區域即 no-op。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "abc");
    put_cell(&mut h, 1, 0, "42");
    select_rect(&mut h, 0, 0, 1, 0);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, " ");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.cell_text(0, 0), " abc");
    assert_eq!(h.state.cell_text(1, 0), "42");
    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(h.state.last_undo_label(), Some("範圍編輯 2x1"));

    put_cell(&mut h, 5, 5, "42");
    put_cell(&mut h, 6, 5, "=1+1");
    let before = h.state.workbook_snapshot();
    let status_before = h.state.status().map(str::to_string);
    h.place_cursor(5, 5);
    h.press(KeyCode::Char('.'));

    assert_eq!(
        h.state.workbook_snapshot(),
        before,
        "no-op replay must not write any cell"
    );
    assert_eq!(h.state.undo_depth(), 1, "no-op replay pushes no history");
    assert_eq!(
        h.state.status(),
        status_before.as_deref(),
        "no-op replay must stay silent"
    );
    assert_eq!(h.state.last_undo_label(), Some("範圍編輯 2x1"));
    assert_eq!(h.state.cursor(), (5, 5));

    // 暫存器未被覆寫：`.` 到文字格仍以 2x1、插入段空白、前綴重播。
    put_cell(&mut h, 8, 8, "xyz");
    h.place_cursor(8, 8);
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.cell_text(8, 8), " xyz");
    assert_eq!(h.state.cell_text(9, 8), "");
    assert_eq!(h.state.undo_depth(), 2);
    assert_eq!(h.state.last_undo_label(), Some("範圍編輯 2x1"));
    assert_eq!(h.state.status(), Some("已套用 1 格"));
}

// ---- 範圍編輯預覽與說明（#110） ----

#[test]
fn single_cell_insert_and_append_dot_repeat_unchanged() {
    // #111：單格 `i`／`a` 的 `.` 仍重播整格文字與確認鍵移動，不因範圍編輯改變。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "abc");
    h.press(KeyCode::Char('a'));
    type_str(&mut h, "X");
    h.press(KeyCode::Tab);
    assert_eq!(h.state.cell_text(0, 0), "abcX");
    assert_eq!(h.state.cursor(), (0, 1));

    h.press(KeyCode::Char('.'));
    assert_eq!(
        h.state.cell_text(0, 1),
        "abcX",
        "dot must replay the whole final text"
    );
    assert_eq!(h.state.cursor(), (0, 2), "dot applies the confirm move");
    assert_eq!(h.state.undo_depth(), 2);
    assert_eq!(h.state.last_undo_label(), Some("編輯 B1"));

    // `i`：同樣的整格重播（Enter 下移）。
    put_cell(&mut h, 4, 0, "seed");
    h.place_cursor(4, 0);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "P");
    h.press(KeyCode::Enter);
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.cell_text(5, 0), "Pseed");
    assert_eq!(h.state.cursor(), (6, 0));
    assert_eq!(h.state.undo_depth(), 4);
}

#[test]
fn range_edit_help_descriptions_cover_visual_and_keep_keys() {
    // 只改 `desc`：`i`／`a` 的 key 與所在群不變，說明涵蓋 Visual 整區。
    let entries = crate::vim::help_entries();
    let i: Vec<_> = entries.iter().filter(|entry| entry.key == "i").collect();
    let a: Vec<_> = entries.iter().filter(|entry| entry.key == "a").collect();
    assert_eq!(i.len(), 1, "directory must have exactly one i entry");
    assert_eq!(a.len(), 1, "directory must have exactly one a entry");
    assert_eq!(i[0].desc, "文首編輯（Visual 整區）");
    assert_eq!(a[0].desc, "文尾編輯（Visual 整區）");
    assert_eq!(i[0].group, "Insert");
    assert_eq!(a[0].group, "Insert");

    let mut h = Harness::new(120, 90);
    h.press(KeyCode::Char('?'));
    h.render();
    let text = compact(&h.buffer_text());
    for want in ["文首編輯（Visual 整區）", "文尾編輯（Visual 整區）"] {
        assert!(
            text.contains(&compact(want)),
            "help overlay must show {want}:\n{}",
            h.buffer_text()
        );
    }
}

#[test]
fn range_edit_multiline_insert_lands_in_every_cell() {
    use crate::model::Value;
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "a");
    put_cell(&mut h, 0, 1, "b");
    put_cell(&mut h, 1, 0, "c");
    select_rect(&mut h, 0, 0, 1, 1);

    h.press(KeyCode::Char('i'));
    h.render();
    // 作用格的多行緩衝本來就會依 ADR-0009 長高；預覽列（第 1 列）不得被
    // 撐高，所以用第 2 列的起點觀察「預覽不參與版面」。
    let layout_row2 = screen_cell(&h, "A", "2");
    type_str(&mut h, "x");
    h.press_with_mods(KeyCode::Char('j'), KeyModifiers::CONTROL);
    type_str(&mut h, "y");
    assert_eq!(h.state.mode(), Mode::Insert);
    h.render();

    // 預覽是單列：格內換行顯示成既有 `⏎` 佔位，破口之後的插入段仍看得到。
    let row1 = screen_row(&h, screen_cell(&h, "A", "1").1);
    assert!(
        row1.contains("x⏎ya"),
        "A1 preview must show the break placeholder:\n{row1}"
    );
    assert!(
        row1.contains("x⏎yb"),
        "B1 preview must show the text after the break:\n{row1}"
    );
    let row2 = screen_row(&h, screen_cell(&h, "A", "2").1);
    assert!(
        row2.contains("x⏎yc"),
        "A2 preview must show the text after the break:\n{row2}"
    );
    assert_eq!(
        screen_cell(&h, "A", "2"),
        layout_row2,
        "the multiline preview must keep the preview row single-line"
    );

    // 確認：每一格都寫入含格內換行的同一個插入段，值仍是文字。
    h.press(KeyCode::Enter);
    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(h.state.status(), Some("已套用 4 格"));
    for (row, col, want) in [
        (0, 0, "x\nya"),
        (0, 1, "x\nyb"),
        (1, 0, "x\nyc"),
        (1, 1, "x\ny"),
    ] {
        assert_eq!(h.state.cell_text(row, col), want, "cell ({row},{col})");
        assert_eq!(h.state.formula_text(row, col), None);
        assert!(
            matches!(h.state.value(row, col), Value::Text(v) if v.contains('\n')),
            "cell ({row},{col}) must keep the line break in its text value"
        );
    }

    // 佔位先算進顯示寬再截斷：欄寬 5 時看得到 `xxxx⏎`，不會先把換行截掉。
    let mut n = Harness::new(80, 20);
    n.stage_col_width(0, 5);
    put_cell(&mut n, 0, 0, "a");
    put_cell(&mut n, 0, 1, "b");
    select_rect(&mut n, 0, 0, 0, 1);
    n.press(KeyCode::Char('i'));
    type_str(&mut n, "xxxx");
    n.press_with_mods(KeyCode::Char('j'), KeyModifiers::CONTROL);
    type_str(&mut n, "y");
    n.render();
    let row = screen_row(&n, screen_cell(&n, "A", "1").1);
    assert!(
        row.contains("xxxx⏎"),
        "the break placeholder must be measured before truncation:\n{row}"
    );
}

#[test]
fn range_edit_preview_shows_composed_text() {
    use ratatui::style::{Color, Modifier};
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "alpha");
    put_cell(&mut h, 0, 1, "=5*7");
    put_cell(&mut h, 1, 0, "beta");
    put_cell(&mut h, 1, 1, "42");
    put_cell(&mut h, 2, 0, "tail");
    put_cell(&mut h, 2, 1, "0123456789AB");
    h.recalc_for_test();
    select_rect(&mut h, 0, 0, 2, 1);

    h.press(KeyCode::Char('i'));
    type_str(&mut h, "x");
    h.render();

    // 五個非作用格：插入段 + 錨定內容；公式格是組合後的原文，不是值。
    let row1 = screen_row(&h, screen_cell(&h, "A", "1").1);
    assert!(row1.contains("xalpha"), "A1 preview must compose:\n{row1}");
    assert!(
        row1.contains("x=5*7"),
        "formula preview must be the raw composed text:\n{row1}"
    );
    assert!(
        !row1.contains("35"),
        "formula preview must not evaluate:\n{row1}"
    );
    let row2 = screen_row(&h, screen_cell(&h, "A", "2").1);
    assert!(row2.contains("xbeta"), "A2 preview must compose:\n{row2}");
    assert!(row2.contains("x42"), "B2 preview must compose:\n{row2}");
    let row3 = screen_row(&h, screen_cell(&h, "A", "3").1);
    assert!(row3.contains("xtail"), "A3 preview must compose:\n{row3}");
    // 作用格仍是編輯器的 paint：長錨定內容格內捲動、游標反白都照舊。
    assert!(
        row3.contains("x0123456789A"),
        "active cell must keep the editor scroll window:\n{row3}"
    );

    // 預覽格暗色、保留選取底色；作用格不是預覽樣式。
    let (ax, ay) = screen_cell(&h, "A", "1");
    let (fg, bg, modifier) = cell_style(&h, ax, ay);
    assert_eq!(fg, Color::DarkGray, "preview text must be dim");
    assert!(
        modifier.contains(Modifier::ITALIC),
        "preview text must be dim"
    );
    assert_eq!(bg, Color::Yellow, "preview must keep the selection bg");
    let (bx, by) = screen_cell(&h, "B", "3");
    let (active_fg, active_bg, active_modifier) = cell_style(&h, bx, by);
    assert_ne!(
        active_fg,
        Color::DarkGray,
        "active cell keeps the editor paint"
    );
    assert_eq!(active_bg, Color::Blue, "active cell keeps the cursor bg");
    assert!(!active_modifier.contains(Modifier::ITALIC));
    // 游標格（第二個字元）仍是反白。
    assert_eq!(
        cell_style(&h, bx + 1, by).1,
        Color::White,
        "cursor cell must stay reverse-video"
    );

    // 刪字：預覽同步回到「插入段為空」的組合文字（公式格仍是原文）。
    h.press(KeyCode::Backspace);
    h.render();
    let row1 = screen_row(&h, screen_cell(&h, "A", "1").1);
    assert!(
        row1.contains("alpha"),
        "A1 must return to its content:\n{row1}"
    );
    assert!(
        row1.contains("=5*7"),
        "empty insert must preview the raw formula:\n{row1}"
    );
    assert!(
        !row1.contains("35"),
        "preview must stay raw after deleting:\n{row1}"
    );
    assert!(!row1.contains("xalpha"), "preview must be gone:\n{row1}");

    // 再打一次，Ctrl-C 取消：畫面回到確實的內容、選取保留。
    type_str(&mut h, "x");
    h.render();
    h.press_with_mods(KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert_eq!(h.state.mode(), Mode::Visual);
    h.render();
    let row1 = screen_row(&h, screen_cell(&h, "A", "1").1);
    assert!(row1.contains("alpha"), "cancel must restore A1:\n{row1}");
    assert!(
        row1.contains("35"),
        "cancel must restore the formula value:\n{row1}\n{}",
        h.buffer_text()
    );
    assert!(
        !row1.contains("xalpha"),
        "cancel must drop the preview:\n{row1}"
    );
    let (fg, bg, modifier) = cell_style(&h, ax, ay);
    assert_ne!(fg, Color::DarkGray, "cancel must drop the dim style");
    assert!(!modifier.contains(Modifier::ITALIC));
    assert_eq!(bg, Color::Yellow, "cancel must keep the selection");

    // `a`：預覽是錨定內容 + 插入段（方向由編輯器的錨定端決定）。
    h.press(KeyCode::Char('a'));
    type_str(&mut h, "y");
    h.render();
    let row1 = screen_row(&h, screen_cell(&h, "A", "1").1);
    assert!(
        row1.contains("alphay"),
        "`a` preview must append after the content:\n{row1}"
    );
    assert!(
        row1.contains("=5*7y"),
        "`a` preview must append to the raw formula:\n{row1}"
    );
    let row2 = screen_row(&h, screen_cell(&h, "A", "2").1);
    assert!(row2.contains("betay"), "`a` must append to A2:\n{row2}");
    assert!(row2.contains("42y"), "`a` must append to B2:\n{row2}");

    // 作用格走編輯窗格：格內換行是一條短行（不再有 `⏎` 佔位）；矩形內其他
    // 格仍顯示預覽（窗格寬度只到作用格，ADR-0058）。
    let mut t = Harness::new(80, 20);
    put_cell(&mut t, 0, 0, "ab\ncd");
    put_cell(&mut t, 0, 1, "z");
    t.place_cursor(0, 0);
    t.press(KeyCode::Char('v'));
    t.press(KeyCode::Char('l'));
    t.press(KeyCode::Char('h'));
    t.press(KeyCode::Char('i'));
    t.press(KeyCode::Right);
    t.press(KeyCode::Right);
    t.render();
    let top = screen_cell(&t, "A", "1").1;
    let head = screen_row(&t, top);
    let tail = screen_row(&t, top + 1);
    assert!(head.contains("ab"), "head hard line must render:\n{head}");
    assert!(
        tail.contains("cd"),
        "the break must be a second pane line:\n{tail}"
    );
    assert!(
        !head.contains('⏎'),
        "the break placeholder is gone (ADR-0058 §8):\n{head}"
    );
    assert!(
        head.contains("z"),
        "non-active cell must stay visible:\n{head}"
    );
}

#[test]
fn range_edit_preview_does_not_change_layout() {
    // 長插入段：預覽截斷到欄寬，欄寬、列高與右鄰格既有文字都不動。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "a");
    put_cell(&mut h, 0, 1, "b");
    put_cell(&mut h, 0, 2, "neighbour");
    select_rect(&mut h, 0, 0, 0, 1);
    h.press(KeyCode::Char('i'));
    h.render();
    let before_c = screen_cell(&h, "C", "1");
    let before_d = screen_cell(&h, "D", "1");
    let before_row2 = screen_cell(&h, "A", "2");

    type_str(&mut h, "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ");
    h.render();

    let row = screen_row(&h, screen_cell(&h, "A", "1").1);
    assert!(
        row.contains("0123456789AB"),
        "the preview must be truncated to the column width:\n{row}"
    );
    assert!(
        row.contains("neighbour"),
        "the right neighbour must keep its text:\n{row}"
    );
    assert_eq!(
        screen_cell(&h, "C", "1"),
        before_c,
        "preview must not change the column width"
    );
    assert_eq!(
        screen_cell(&h, "D", "1"),
        before_d,
        "preview must not change the column width"
    );
    assert_eq!(
        screen_cell(&h, "A", "2"),
        before_row2,
        "preview must not change the row height"
    );

    // W 開啟、矩形內的非作用格比作用格長：預覽再多字也不撐高列高。
    let mut w = Harness::new(80, 20);
    let long = "0123456789".repeat(6);
    put_cell(&mut w, 0, 0, &long);
    put_cell(&mut w, 0, 1, "b");
    w.press(KeyCode::Char('W'));
    select_rect(&mut w, 0, 0, 0, 1);
    w.press(KeyCode::Char('i'));
    w.render();
    let before_next = screen_cell(&w, "A", "2").1;
    type_str(&mut w, "x");
    w.render();
    assert_eq!(
        screen_cell(&w, "A", "2").1,
        before_next,
        "wrapped row height must stay derived from real content:\n{}",
        w.buffer_text()
    );
}
