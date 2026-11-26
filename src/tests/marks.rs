//! 書籤（具名 mark）：設定、跳轉、生命週期與清單（#195／#196、ADR-0044／0045）。
//!
//! 行為一律走使用者路徑（`Harness` 按鍵／命令列）與畫面斷言；書籤本身不可
//! 從測試讀取，`◆`、狀態訊息與 `:marks` 清單就是它的觀察面。

use crossterm::event::{KeyCode, KeyModifiers, MouseEventKind};
use ratatui::style::Color;

use crate::model::{Cell as ModelCell, CellError, CellStyle};
use crate::prefix::PendingKey;
use crate::test_support::*;
use crate::ui::OverlayKind;
use crate::vim::Mode;

// ---- 設定、覆寫與命令（#195） ----

#[test]
fn mark_sets_overwrites_and_reports_the_target() {
    let mut h = Harness::new(80, 20);
    h.place_cursor(4, 2);
    h.press(KeyCode::Char('m'));
    assert_eq!(h.state.pending_key(), Some(PendingKey::M));
    h.press(KeyCode::Char('a'));
    assert_eq!(h.state.pending_key(), None);
    assert_eq!(h.state.status(), Some("記下 a：Sheet1!C5"));
    // 導覽不移動游標、不換模式、不入 undo、不弄髒文件（US24）。
    assert_eq!(h.state.cursor(), (4, 2));
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.undo_depth(), 0);
    assert!(!h.state.is_dirty());

    h.place_cursor(5, 3);
    h.press(KeyCode::Char('m'));
    h.press(KeyCode::Char('a'));
    assert_eq!(h.state.status(), Some("覆寫 a：Sheet1!D6"));
    assert_eq!(h.state.cursor(), (5, 3));
}

#[test]
fn mark_commands_work_without_vim_and_validate_letters() {
    let mut h = Harness::new(80, 20);
    assert!(!type_cmd(&mut h, "set vim off"));
    h.place_cursor(2, 1);
    assert!(!type_cmd(&mut h, "mark a"));
    assert_eq!(h.state.status(), Some("記下 a：Sheet1!B3"));
    h.place_cursor(3, 2);
    assert!(!type_cmd(&mut h, "mark a"));
    assert_eq!(h.state.status(), Some("覆寫 a：Sheet1!C4"));
    assert_eq!(h.state.undo_depth(), 0);
    assert!(!h.state.is_dirty());

    for bad in ["mark", "mark B", "mark ab", "mark 1"] {
        assert!(!type_cmd(&mut h, bad));
        assert_eq!(h.state.status(), Some("用法：:mark <a-z>"), "{bad}");
    }
    for bad in ["delmark", "delmark B", "delmark a b"] {
        assert!(!type_cmd(&mut h, bad));
        assert_eq!(h.state.status(), Some("用法：:delmark <a-z>"), "{bad}");
    }
    assert!(!type_cmd(&mut h, "delmark b"));
    assert_eq!(h.state.status(), Some("書籤 b 未設定"));
    assert!(!type_cmd(&mut h, "delmark a"));
    assert_eq!(h.state.status(), Some("已刪除書籤 a"));
    assert!(!type_cmd(&mut h, "delmark a"));
    assert_eq!(h.state.status(), Some("書籤 a 未設定"));
}

// ---- 跳轉（#195） ----

#[test]
fn quote_and_backtick_jump_to_the_same_sheet_mark() {
    let mut h = Harness::new(80, 20);
    h.place_cursor(4, 2);
    h.press(KeyCode::Char('m'));
    h.press(KeyCode::Char('a'));
    h.place_cursor(0, 0);

    h.press(KeyCode::Char('\''));
    assert_eq!(h.state.pending_key(), Some(PendingKey::Jump));
    h.press(KeyCode::Char('a'));
    assert_eq!(h.state.cursor(), (4, 2));
    assert_eq!(h.state.mode(), Mode::Normal);

    // 反引號與 `'` 同義（試算表沒有行首非空白的分別）。
    h.place_cursor(1, 1);
    h.press(KeyCode::Char('`'));
    h.press(KeyCode::Char('a'));
    assert_eq!(h.state.cursor(), (4, 2));

    // 跳轉是導覽：不進 undo、不弄髒。
    assert_eq!(h.state.undo_depth(), 0);
    assert!(!h.state.is_dirty());
}

#[test]
fn mark_jumps_across_sheets_and_reports_the_sheet() {
    let mut h = Harness::new(80, 20);
    h.place_cursor(4, 2);
    h.press(KeyCode::Char('m'));
    h.press(KeyCode::Char('a'));
    assert!(!type_cmd(&mut h, "sheetnew Data"));
    assert_eq!(h.state.active_sheet(), 1);

    h.press(KeyCode::Char('\''));
    h.press(KeyCode::Char('a'));
    assert_eq!(h.state.active_sheet(), 0);
    assert_eq!(h.state.cursor(), (4, 2));
    assert_eq!(h.state.status(), Some("工作表 Sheet1"));
}

#[test]
fn jump_to_unset_letter_reports_and_keeps_cursor() {
    let mut h = Harness::new(80, 20);
    h.place_cursor(1, 1);
    h.press(KeyCode::Char('\''));
    h.press(KeyCode::Char('b'));
    assert_eq!(h.state.status(), Some("書籤 b 未設定"));
    assert_eq!(h.state.cursor(), (1, 1));
    assert_eq!(h.state.mode(), Mode::Normal);
}

// ---- 非法字母與數字前綴（#195） ----

#[test]
fn invalid_mark_letter_reports_the_range_without_setting_a_mark() {
    let mut h = Harness::new(80, 20);
    h.place_cursor(2, 2);
    h.press(KeyCode::Char('m'));
    h.press(KeyCode::Char('B'));
    assert_eq!(h.state.status(), Some("書籤字母須為 a–z"));
    assert_eq!(h.state.pending_key(), None);
    h.press(KeyCode::Char('\''));
    h.press(KeyCode::Char('B'));
    assert_eq!(h.state.status(), Some("書籤字母須為 a–z"));

    // 非法鍵不被吃掉：提示後仍執行原本鍵義（`G` 到最後使用列）。
    put_cell(&mut h, 9, 0, "x");
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('m'));
    h.press(KeyCode::Char('G'));
    assert_eq!(h.state.cursor(), (9, 0));
    assert_eq!(h.state.status(), Some("書籤字母須為 a–z"));

    // 沒有留下任何書籤。
    assert!(!type_cmd(&mut h, "marks"));
    h.render();
    assert!(
        compact(&h.buffer_text()).contains(&compact("沒有書籤")),
        "invalid letters must not set marks:\n{}",
        h.buffer_text()
    );
}

#[test]
fn numeric_prefix_is_discarded_by_mark_keys() {
    let mut h = Harness::new(80, 20);
    h.place_cursor(4, 2);
    type_str(&mut h, "3");
    assert_eq!(h.state.pending_count(), Some(3));
    h.press(KeyCode::Char('m'));
    h.press(KeyCode::Char('a'));
    assert_eq!(h.state.status(), Some("記下 a：Sheet1!C5"));
    assert_eq!(h.state.pending_count(), None);

    // `m3b`：數字出現在前綴後也一樣丟棄，只記下 b。
    h.place_cursor(6, 1);
    type_str(&mut h, "m3b");
    assert_eq!(h.state.status(), Some("記下 b：Sheet1!B7"));
    assert_eq!(h.state.pending_count(), None);

    // `3'b` 只跳一次（絕對跳轉）。
    h.place_cursor(0, 0);
    type_str(&mut h, "3'b");
    assert_eq!(h.state.cursor(), (6, 1));
    assert_eq!(h.state.pending_count(), None);
}

// ---- Visual 下的書籤（#195） ----

#[test]
fn visual_mark_records_the_cursor_and_keeps_the_selection() {
    let mut h = Harness::new(80, 20);
    h.place_cursor(1, 1);
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('l'));
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.cursor(), (2, 2));

    h.press(KeyCode::Char('m'));
    h.press(KeyCode::Char('a'));
    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(h.state.selection().anchor, Some((1, 1)));
    assert_eq!(h.state.cursor(), (2, 2));
    assert_eq!(h.state.status(), Some("記下 a：Sheet1!C3"));
}

#[test]
fn visual_jump_to_the_same_sheet_extends_the_selection() {
    let mut h = Harness::new(80, 20);
    h.place_cursor(2, 2);
    h.press(KeyCode::Char('m'));
    h.press(KeyCode::Char('a'));
    h.place_cursor(4, 4);
    h.press(KeyCode::Char('v'));
    assert_eq!(h.state.selection().anchor, Some((4, 4)));

    h.press(KeyCode::Char('\''));
    h.press(KeyCode::Char('a'));
    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(h.state.selection().anchor, Some((4, 4)));
    assert_eq!(h.state.cursor(), (2, 2));
    h.render();
    assert!(
        status_text(&h).contains("Sheet1!C3:E5"),
        "same-sheet jump must keep the anchor and extend the footprint:\n{}",
        status_text(&h)
    );
}

#[test]
fn visual_jump_across_sheets_exits_visual() {
    let mut h = Harness::new(80, 20);
    h.place_cursor(2, 2);
    h.press(KeyCode::Char('m'));
    h.press(KeyCode::Char('a'));
    assert!(!type_cmd(&mut h, "sheetnew Data"));

    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('\''));
    h.press(KeyCode::Char('a'));
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.selection().anchor, None);
    assert_eq!(h.state.active_sheet(), 0);
    assert_eq!(h.state.cursor(), (2, 2));
    assert_eq!(h.state.status(), Some("工作表 Sheet1"));
}

// ---- 結構操作（#195） ----

#[test]
fn insert_row_shifts_the_mark_with_the_content() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 4, 0, "x");
    h.place_cursor(4, 2);
    h.press(KeyCode::Char('m'));
    h.press(KeyCode::Char('a'));

    h.place_cursor(1, 0);
    h.press(KeyCode::Char('r'));
    h.press(KeyCode::Char('i'));
    assert_eq!(h.state.undo_depth(), 1);

    h.place_cursor(0, 0);
    h.press(KeyCode::Char('\''));
    h.press(KeyCode::Char('a'));
    assert_eq!(h.state.cursor(), (5, 2), "C5 must follow the inserted row");
}

#[test]
fn delete_row_drops_the_mark_on_that_row() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 4, 4, "x");
    h.place_cursor(4, 2);
    h.press(KeyCode::Char('m'));
    h.press(KeyCode::Char('a'));

    h.place_cursor(4, 0);
    h.press(KeyCode::Char('r'));
    h.press(KeyCode::Char('d'));

    h.place_cursor(0, 0);
    h.press(KeyCode::Char('\''));
    h.press(KeyCode::Char('a'));
    assert_eq!(h.state.status(), Some("書籤 a 未設定"));
    assert_eq!(h.state.cursor(), (0, 0));
}

#[test]
fn insert_col_shifts_the_mark_with_the_content() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 2, 2, "x");
    h.place_cursor(2, 2);
    h.press(KeyCode::Char('m'));
    h.press(KeyCode::Char('a'));

    h.place_cursor(0, 1);
    h.press(KeyCode::Char('c'));
    h.press(KeyCode::Char('i'));
    assert_eq!(h.state.undo_depth(), 1);

    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('\''));
    h.press(KeyCode::Char('a'));
    assert_eq!(h.state.cursor(), (2, 3), "C3 must follow the inserted col");
}

#[test]
fn delete_col_drops_the_mark_on_that_col() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 2, 2, "x");
    h.place_cursor(2, 2);
    h.press(KeyCode::Char('m'));
    h.press(KeyCode::Char('a'));

    h.place_cursor(0, 2);
    h.press(KeyCode::Char('c'));
    h.press(KeyCode::Char('d'));

    h.press(KeyCode::Char('\''));
    h.press(KeyCode::Char('a'));
    assert_eq!(h.state.status(), Some("書籤 a 未設定"));
}

#[test]
fn structural_shift_leaves_other_sheets_marks_alone() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 4, 0, "x");
    h.place_cursor(4, 4);
    h.press(KeyCode::Char('m'));
    h.press(KeyCode::Char('a'));
    assert!(!type_cmd(&mut h, "sheetnew Data"));
    h.place_cursor(5, 5);
    h.press(KeyCode::Char('m'));
    h.press(KeyCode::Char('b'));

    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('T'));
    assert_eq!(h.state.active_sheet(), 0);
    h.place_cursor(4, 0);
    h.press(KeyCode::Char('r'));
    h.press(KeyCode::Char('d'));

    // Data 上的 b 不受 Sheet1 的刪列影響。
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('t'));
    assert_eq!(h.state.active_sheet(), 1);
    h.press(KeyCode::Char('\''));
    h.press(KeyCode::Char('b'));
    assert_eq!(h.state.cursor(), (5, 5));

    // Sheet1 上的 a 已被刪列帶走；未設定的跳轉留在目前表。
    h.press(KeyCode::Char('\''));
    h.press(KeyCode::Char('a'));
    assert_eq!(h.state.active_sheet(), 1);
    assert_eq!(h.state.status(), Some("書籤 a 未設定"));
}

// ---- 工作表生命週期（#195） ----

#[test]
fn sheet_rename_keeps_marks_reachable() {
    let mut h = Harness::new(80, 20);
    assert!(!type_cmd(&mut h, "sheetnew Data"));
    h.place_cursor(2, 3);
    h.press(KeyCode::Char('m'));
    h.press(KeyCode::Char('a'));

    assert!(!type_cmd(&mut h, "sheetrename 2 Nums"));
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('T'));
    assert_eq!(h.state.active_sheet(), 0);

    h.press(KeyCode::Char('\''));
    h.press(KeyCode::Char('a'));
    assert_eq!(h.state.active_sheet(), 1);
    assert_eq!(h.state.cursor(), (2, 3));
    assert_eq!(h.state.status(), Some("工作表 Nums"));
}

#[test]
fn sheet_move_keeps_the_mark_on_the_same_sheet() {
    let mut h = Harness::new(80, 20);
    h.place_cursor(2, 2);
    h.press(KeyCode::Char('m'));
    h.press(KeyCode::Char('a'));
    assert!(!type_cmd(&mut h, "sheetnew Data"));

    assert!(!type_cmd(&mut h, "sheetmove 1 2"));
    assert_eq!(h.state.sheet_name(0), Some("Data"));
    assert_eq!(h.state.active_sheet(), 0);

    h.press(KeyCode::Char('\''));
    h.press(KeyCode::Char('a'));
    assert_eq!(h.state.active_sheet(), 1);
    assert_eq!(h.state.sheet_name(1), Some("Sheet1"));
    assert_eq!(h.state.cursor(), (2, 2));
}

#[test]
fn deleting_a_sheet_drops_its_marks() {
    let mut h = Harness::new(80, 20);
    assert!(!type_cmd(&mut h, "sheetnew Data"));
    h.place_cursor(1, 1);
    h.press(KeyCode::Char('m'));
    h.press(KeyCode::Char('a'));

    assert!(!type_cmd(&mut h, "sheetdelete 2"));
    assert_eq!(h.state.active_sheet(), 0);
    h.press(KeyCode::Char('\''));
    h.press(KeyCode::Char('a'));
    assert_eq!(h.state.status(), Some("書籤 a 未設定"));
}

// ---- 換文件與 undo 漂移（#195） ----

#[test]
fn changing_documents_clears_marks() {
    let mut h = Harness::new(80, 20);
    h.place_cursor(2, 2);
    h.press(KeyCode::Char('m'));
    h.press(KeyCode::Char('a'));

    assert!(!type_cmd(&mut h, "new"));
    assert_eq!(h.state.cursor(), (0, 0));
    h.press(KeyCode::Char('\''));
    h.press(KeyCode::Char('a'));
    assert_eq!(h.state.status(), Some("書籤 a 未設定"));

    h.place_cursor(1, 1);
    h.press(KeyCode::Char('m'));
    h.press(KeyCode::Char('b'));
    let path = committed_fixture("xls/formulas.xls");
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));
    h.press(KeyCode::Char('\''));
    h.press(KeyCode::Char('b'));
    assert_eq!(h.state.status(), Some("書籤 b 未設定"));
}

#[test]
fn undoing_a_structural_change_does_not_roll_marks_back() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 4, 0, "x");
    h.place_cursor(4, 2);
    h.press(KeyCode::Char('m'));
    h.press(KeyCode::Char('a'));

    h.place_cursor(1, 0);
    h.press(KeyCode::Char('r'));
    h.press(KeyCode::Char('i'));
    assert_eq!(h.state.undo_depth(), 1);
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.undo_depth(), 0);

    // 已知限制（ADR-0044 §4）：undo 只回捲內容與游標，書籤停在平移後的位置。
    h.press(KeyCode::Char('\''));
    h.press(KeyCode::Char('a'));
    assert_eq!(h.state.cursor(), (5, 2));
}

// ---- `:marks` 清單與狀態列（#195／#196） ----

#[test]
fn marks_overlay_lists_nothing_with_an_explicit_empty_line() {
    let mut h = Harness::new(80, 20);
    assert!(!type_cmd(&mut h, "marks x"));
    assert_eq!(h.state.status(), Some("用法：:marks（無參數）"));
    assert_ne!(h.state.overlay().kind(), Some(OverlayKind::Marks));

    assert!(!type_cmd(&mut h, "marks"));
    assert_eq!(h.state.overlay().kind(), Some(OverlayKind::Marks));
    assert_eq!(h.state.overlay().scroll(), 0);
    h.render();
    let text = h.buffer_text();
    let compacted = compact(&text);
    assert!(
        compacted.contains(&compact("書籤")),
        "overlay must carry its title:\n{text}"
    );
    assert!(
        compacted.contains(&compact("沒有書籤")),
        "empty list must say so:\n{text}"
    );
    assert!(
        !text.contains("[N]"),
        "marks overlay must cover the status line:\n{text}"
    );

    h.press(KeyCode::Esc);
    assert_ne!(h.state.overlay().kind(), Some(OverlayKind::Marks));
    h.render();
    assert!(
        h.buffer_text().contains("[N]"),
        "closing must return to the grid:\n{}",
        h.buffer_text()
    );
}

#[test]
fn marks_overlay_lists_letters_sorted_with_sheet_and_address() {
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 1, 1, "SECRET");
    h.place_cursor(1, 1);
    h.press(KeyCode::Char('m'));
    h.press(KeyCode::Char('b'));
    assert!(!type_cmd(&mut h, "sheetnew Data"));
    h.place_cursor(1, 1);
    h.press(KeyCode::Char('m'));
    h.press(KeyCode::Char('a'));

    assert!(!type_cmd(&mut h, "marks"));
    h.render();
    let text = h.buffer_text();
    let a_at = text
        .find("a  Data!B2")
        .unwrap_or_else(|| panic!("marks list must hold Data!B2:\n{text}"));
    let b_at = text
        .find("b  Sheet1!B2")
        .unwrap_or_else(|| panic!("marks list must hold Sheet1!B2:\n{text}"));
    assert!(
        a_at < b_at,
        "letters must be listed in alphabetical order:\n{text}"
    );
    assert!(
        !text.contains("SECRET"),
        "unselected rows must not show cell contents:\n{text}"
    );

    // 游標移到 b：只有被選中的那一列提供預覽，清單列本身仍只有位址。
    h.press(KeyCode::Char('j'));
    h.render();
    let text = h.buffer_text();
    assert!(
        preview_row(&h).contains("預覽：SECRET"),
        "the preview must show the selected mark's cell:\n{text}"
    );
    assert!(
        !screen_row(&h, 2).contains("SECRET"),
        "the list row still answers only where:\n{text}"
    );
}

#[test]
fn status_line_marks_the_cursor_cell_with_its_letters() {
    let mut h = Harness::new(80, 20);
    h.place_cursor(6, 1);
    h.press(KeyCode::Char('m'));
    h.press(KeyCode::Char('a'));
    h.render();
    assert!(
        status_text(&h).contains("Sheet1!B7◆a"),
        "status must tag the marked cell:\n{}",
        status_text(&h)
    );

    h.press(KeyCode::Char('m'));
    h.press(KeyCode::Char('b'));
    h.render();
    assert!(
        status_text(&h).contains("Sheet1!B7◆ab"),
        "all letters on the cell must show in order:\n{}",
        status_text(&h)
    );

    h.press(KeyCode::Char('l'));
    h.render();
    assert!(
        !status_text(&h).contains('◆'),
        "moving off the cell must clear the tag:\n{}",
        status_text(&h)
    );
}

// ---- `:marks` 清單游標：初始、移動與夾取（#196） ----

#[test]
fn marks_cursor_starts_on_the_first_mark_and_resets_on_each_open() {
    let mut h = Harness::new(80, 20);
    mark_at(&mut h, 'b', 1, 0);
    mark_at(&mut h, 'a', 0, 0);

    assert!(!type_cmd(&mut h, "marks"));
    assert_eq!(h.state.overlay().cursor(), Some(0), "letters sort a first");
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.overlay().cursor(), Some(1));

    h.press(KeyCode::Esc);
    assert_ne!(h.state.overlay().kind(), Some(OverlayKind::Marks));
    assert_eq!(
        h.state.overlay().cursor(),
        None,
        "closing drops the list cursor"
    );

    assert!(!type_cmd(&mut h, "marks"));
    assert_eq!(
        h.state.overlay().cursor(),
        Some(0),
        "every open resets to the first mark"
    );
}

#[test]
fn marks_list_starts_at_the_first_set_letter_even_when_a_is_unset() {
    let mut h = Harness::new(80, 20);
    mark_at(&mut h, 'c', 0, 0);
    mark_at(&mut h, 'e', 1, 0);
    assert!(!type_cmd(&mut h, "marks"));
    assert_eq!(
        h.state.overlay().cursor(),
        Some(0),
        "the ordinal points at the first set letter, not slot a"
    );
    h.render();
    assert!(
        screen_row(&h, 1).starts_with("│c  Sheet1!A1"),
        "the first row is the first set letter:\n{}",
        h.buffer_text()
    );
}

#[test]
fn reopening_the_list_forgets_the_previous_scroll() {
    let mut h = Harness::new(80, 20);
    mark_rows(&mut h, "abcdefghijklmnopqrst");
    assert!(!type_cmd(&mut h, "marks"));
    h.render();
    for _ in 0..17 {
        h.press(KeyCode::Char('j'));
    }
    assert_eq!(h.state.overlay().scroll(), 2);

    h.press(KeyCode::Esc);
    assert!(!type_cmd(&mut h, "marks"));
    assert_eq!(h.state.overlay().cursor(), Some(0));
    assert_eq!(
        h.state.overlay().scroll(),
        0,
        "every open starts at the top"
    );
}

#[test]
fn marks_cursor_clamps_at_both_ends_without_wrapping() {
    let mut h = Harness::new(80, 20);
    mark_rows(&mut h, "abc");
    assert!(!type_cmd(&mut h, "marks"));

    for _ in 0..4 {
        h.press(KeyCode::Char('j'));
    }
    assert_eq!(
        h.state.overlay().cursor(),
        Some(2),
        "bottom clamps, no wrap"
    );
    h.press(KeyCode::Down);
    assert_eq!(h.state.overlay().cursor(), Some(2));

    for _ in 0..4 {
        h.press(KeyCode::Char('k'));
    }
    assert_eq!(h.state.overlay().cursor(), Some(0), "top clamps, no wrap");
    h.press(KeyCode::Up);
    assert_eq!(h.state.overlay().cursor(), Some(0));
}

#[test]
fn empty_marks_list_has_no_list_cursor() {
    let mut h = Harness::new(80, 20);
    assert!(!type_cmd(&mut h, "marks"));
    assert_eq!(h.state.overlay().cursor(), None);
    h.press(KeyCode::Char('j'));
    h.press(KeyCode::Char('k'));
    assert_eq!(h.state.overlay().cursor(), None, "no cursor to move");
    assert!(
        h.state.overlay().kind() == Some(OverlayKind::Marks),
        "movement keys must not close the empty list"
    );
    h.render();
    assert!(
        !h.buffer_text().contains("預覽："),
        "an empty list has nothing to preview"
    );
}

#[test]
fn marks_cursor_moves_half_a_page_and_the_wheel_by_three_rows() {
    let mut h = Harness::new(80, 20);
    mark_rows(&mut h, "abcdefghijklmnopqrst");
    assert!(!type_cmd(&mut h, "marks"));
    h.render();

    h.press_with_mods(KeyCode::Char('d'), KeyModifiers::CONTROL);
    assert_eq!(
        h.state.overlay().cursor(),
        Some(8),
        "Ctrl-D moves half the visible rows"
    );
    h.press(KeyCode::PageDown);
    assert_eq!(h.state.overlay().cursor(), Some(16));
    h.press_with_mods(KeyCode::Char('u'), KeyModifiers::CONTROL);
    assert_eq!(h.state.overlay().cursor(), Some(8));
    h.press(KeyCode::PageUp);
    assert_eq!(h.state.overlay().cursor(), Some(0));

    h.mouse(MouseEventKind::ScrollDown, 10, 3);
    assert_eq!(h.state.overlay().cursor(), Some(3));
    h.mouse(MouseEventKind::ScrollDown, 10, 3);
    assert_eq!(h.state.overlay().cursor(), Some(6));
    h.mouse(MouseEventKind::ScrollUp, 10, 3);
    assert_eq!(h.state.overlay().cursor(), Some(3));
}

// ---- `:marks` Enter 跳轉（#196） ----

#[test]
fn enter_closes_the_list_and_jumps_within_the_sheet() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 4, 2, "x");
    mark_at(&mut h, 'a', 4, 2);
    h.place_cursor(0, 0);
    assert!(!type_cmd(&mut h, "marks"));
    h.render();

    h.press(KeyCode::Enter);
    assert!(
        h.state.overlay().kind() != Some(OverlayKind::Marks),
        "Enter closes the list"
    );
    assert_eq!(h.state.overlay().cursor(), None);
    assert_eq!(h.state.cursor(), (4, 2));
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.undo_depth(), 0, "a jump is not a change");
    assert!(!h.state.is_dirty(), "a jump never dirties the document");

    h.render();
    assert!(
        status_text(&h).contains("Sheet1!C5◆a"),
        "the cursor lands on the mark and the tag returns:\n{}",
        status_text(&h)
    );
    assert!(
        !h.buffer_text().contains("預覽："),
        "the closed list leaves no overlay behind"
    );
}

#[test]
fn enter_across_sheets_closes_first_so_the_status_line_reports_the_sheet() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 2, 1, "x");
    mark_at(&mut h, 'a', 2, 1);
    assert!(!type_cmd(&mut h, "sheetnew Data"));
    assert_eq!(h.state.active_sheet(), 1);

    // `:sheetnew` 本身會進 undo 並弄髒文件；Enter 不得再改變這兩者。
    let undo = h.state.undo_depth();
    let dirty = h.state.is_dirty();

    assert!(!type_cmd(&mut h, "marks"));
    h.render();
    h.press(KeyCode::Enter);
    assert_ne!(h.state.overlay().kind(), Some(OverlayKind::Marks));
    assert_eq!(
        h.state.active_sheet(),
        0,
        "Enter follows the mark across sheets (status: {:?})",
        h.state.status()
    );
    assert_eq!(h.state.cursor(), (2, 1));
    assert_eq!(h.state.undo_depth(), undo, "a jump adds no history");
    assert_eq!(h.state.is_dirty(), dirty, "a jump changes no file content");

    h.render();
    assert!(
        status_text(&h).contains("工作表 Sheet1"),
        "closing first lets the cross-sheet status show:\n{}",
        status_text(&h)
    );
    assert!(
        status_text(&h).contains("Sheet1!B3◆a"),
        "the jumped-to cell carries its tag:\n{}",
        status_text(&h)
    );
}

#[test]
fn enter_on_an_empty_list_does_nothing() {
    let mut h = Harness::new(80, 20);
    assert!(!type_cmd(&mut h, "marks"));
    h.render();
    let before = h.buffer_text();

    h.press(KeyCode::Enter);
    assert!(
        h.state.overlay().kind() == Some(OverlayKind::Marks),
        "an empty list stays open"
    );
    assert_eq!(h.state.overlay().cursor(), None);
    assert_eq!(h.state.status(), None, "an empty Enter reports nothing");
    h.render();
    assert_eq!(before, h.buffer_text(), "an empty Enter changes nothing");
}

#[test]
fn marks_navigation_and_enter_work_with_vim_off() {
    let mut h = Harness::new(80, 20);
    assert!(!type_cmd(&mut h, "set vim off"));
    put_text(&mut h, 3, 1, "target");
    h.place_cursor(3, 1);
    assert!(!type_cmd(&mut h, "mark a"));
    h.place_cursor(0, 0);
    assert!(!type_cmd(&mut h, "mark b"));

    assert!(!type_cmd(&mut h, "marks"));
    h.render();
    assert!(
        preview_row(&h).contains("預覽：target"),
        "the first mark previews its cell:\n{}",
        preview_row(&h)
    );
    h.press(KeyCode::Char('j'));
    h.render();
    h.press(KeyCode::Enter);
    assert_ne!(h.state.overlay().kind(), Some(OverlayKind::Marks));
    assert_eq!(h.state.cursor(), (0, 0));
}

#[test]
fn marks_half_page_uses_the_preview_reduced_row_budget() {
    // 80×9：覆蓋內容 6 列，扣預覽剩 5 列清單，所以半頁是 2 列（不是 3）。
    let mut h = Harness::new(80, 9);
    mark_rows(&mut h, "abcdef");
    assert!(!type_cmd(&mut h, "marks"));
    h.render();

    h.press_with_mods(KeyCode::Char('d'), KeyModifiers::CONTROL);
    assert_eq!(
        h.state.overlay().cursor(),
        Some(2),
        "the half-page step must use the list rows left after the preview"
    );
    h.press(KeyCode::PageDown);
    assert_eq!(h.state.overlay().cursor(), Some(4));
    h.press_with_mods(KeyCode::Char('u'), KeyModifiers::CONTROL);
    assert_eq!(h.state.overlay().cursor(), Some(2));
    h.press(KeyCode::PageUp);
    assert_eq!(h.state.overlay().cursor(), Some(0));
}

#[test]
fn marks_scroll_follows_the_cursor_and_never_pages_without_it() {
    let mut h = Harness::new(80, 20);
    mark_rows(&mut h, "abcdefghijklmnopqrst");
    assert!(!type_cmd(&mut h, "marks"));
    h.render();
    assert_eq!(h.state.overlay().scroll(), 0, "opening starts at the top");

    for _ in 0..17 {
        h.press(KeyCode::Char('j'));
    }
    assert_eq!(h.state.overlay().cursor(), Some(17));
    assert_eq!(
        h.state.overlay().scroll(),
        2,
        "the offset is the minimum that keeps cursor 17 visible in 16 rows"
    );
    h.render();
    assert_eq!(
        cell_bg(&h, 1, 16),
        Color::White,
        "the cursor row is the last visible list row"
    );
    assert!(
        screen_row(&h, 16).contains("r  Sheet1!A18"),
        "the list scrolls with the cursor:\n{}",
        h.buffer_text()
    );

    // 視窗內上移不動偏移；跨出視窗上緣才拉動。
    h.press(KeyCode::Char('k'));
    assert_eq!(h.state.overlay().cursor(), Some(16));
    assert_eq!(
        h.state.overlay().scroll(),
        2,
        "moving inside the window keeps it"
    );
    for _ in 0..15 {
        h.press(KeyCode::Char('k'));
    }
    assert_eq!(h.state.overlay().cursor(), Some(1));
    assert_eq!(h.state.overlay().scroll(), 1);
    h.press(KeyCode::Char('k'));
    assert_eq!(h.state.overlay().cursor(), Some(0));
    assert_eq!(h.state.overlay().scroll(), 0);

    // 滾輪同樣只移動游標，兩端夾取（不繞回、不越過偏移上限）。
    for _ in 0..10 {
        h.mouse(MouseEventKind::ScrollDown, 10, 3);
    }
    assert_eq!(h.state.overlay().cursor(), Some(19));
    assert_eq!(h.state.overlay().scroll(), 4);
}

// ---- `:marks` 預覽與版面（#196） ----

#[test]
fn marks_overlay_puts_the_preview_above_a_fixed_footer() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "42");
    mark_at(&mut h, 'a', 0, 0);
    assert!(!type_cmd(&mut h, "marks"));
    h.render();

    let title = screen_row(&h, 0);
    assert!(
        title.contains("書籤 (j/k 移動，Enter 跳轉)"),
        "the title must advertise movement and Enter:\n{title}"
    );
    let preview = screen_row(&h, 17);
    assert!(
        preview.contains("預覽：42"),
        "the preview must sit directly above the footer:\n{preview}"
    );
    assert!(
        screen_row(&h, 18).contains(crate::ui::OVERLAY_FOOTER),
        "the shared footer must stay on the last inner row"
    );
    assert!(
        !screen_row(&h, 16).contains("預覽："),
        "the preview must occupy exactly one row"
    );
}

#[test]
fn marks_cursor_row_is_reversed_across_the_full_frame_width() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "one");
    mark_at(&mut h, 'a', 0, 0);
    put_cell(&mut h, 1, 0, "two");
    mark_at(&mut h, 'b', 1, 0);
    assert!(!type_cmd(&mut h, "marks"));
    h.render();

    assert!(
        screen_row(&h, 1).starts_with("│a  Sheet1!A1"),
        "the row keeps the bare address with no marker prefix"
    );
    assert_eq!(cell_bg(&h, 1, 1), Color::White);
    assert_eq!(cell_fg(&h, 1, 1), Color::Black);
    assert_eq!(
        cell_bg(&h, 78, 1),
        Color::White,
        "the highlight must fill the whole inner width"
    );
    assert_ne!(
        cell_bg(&h, 1, 2),
        Color::White,
        "only the cursor row is reversed"
    );

    h.press(KeyCode::Char('j'));
    h.render();
    assert_ne!(cell_bg(&h, 1, 1), Color::White);
    assert_eq!(cell_bg(&h, 1, 2), Color::White);
}

#[test]
fn marks_preview_shows_each_cell_kind_as_display_text() {
    let mut h = Harness::new(120, 20);
    put_cell(&mut h, 0, 0, "42");
    put_cell(&mut h, 1, 0, "1");
    put_cell(&mut h, 2, 0, "2");
    put_cell(&mut h, 3, 0, "=SUM(A2:A3)");
    put_text(&mut h, 4, 0, "x\ny");
    put_cell(&mut h, 5, 0, "=1/0");
    put_cell(&mut h, 6, 0, "TRUE");
    h.recalc_for_test();
    // 公式格的值為空（重建／未支援的載入結果）是最後才鋪的狀態：重算會把
    // 它填成 2，所以放在 `recalc_for_test` 之後。
    h.stage_cell(
        7,
        0,
        ModelCell {
            formula: Some(crate::model::Formula::new("=1+1")),
            value: crate::model::Value::Empty,
            style: CellStyle {
                fill: None,
                font_colour: None,
                alignment: None,
            },
        },
    );
    h.stage_cell(
        9,
        0,
        ModelCell {
            formula: None,
            value: crate::model::Value::Error(CellError::Div0),
            style: CellStyle {
                fill: None,
                font_colour: None,
                alignment: None,
            },
        },
    );
    for (letter, row) in [
        ('a', 0),
        ('b', 3),
        ('c', 4),
        ('d', 5),
        ('e', 6),
        ('f', 7),
        ('g', 8),
        ('h', 9),
    ] {
        mark_at(&mut h, letter, row, 0);
    }
    assert!(!type_cmd(&mut h, "marks"));
    h.render();

    assert!(preview_row(&h).contains("預覽：42"), "{}", preview_row(&h));
    h.press(KeyCode::Char('j'));
    h.render();
    assert!(
        preview_row(&h).contains("預覽：=SUM(A2:A3) → 3"),
        "a formula cell previews its source and value:\n{}",
        preview_row(&h)
    );
    h.press(KeyCode::Char('j'));
    h.render();
    assert!(
        preview_row(&h).contains("預覽：x⏎y"),
        "in-cell newlines use the range-editor glyph:\n{}",
        preview_row(&h)
    );
    h.press(KeyCode::Char('j'));
    h.render();
    assert!(
        preview_row(&h).contains("預覽：=1/0 → #DIV/0!"),
        "a formula error keeps both source and value:\n{}",
        preview_row(&h)
    );
    h.press(KeyCode::Char('j'));
    h.render();
    assert!(
        preview_row(&h).contains("預覽：TRUE"),
        "{}",
        preview_row(&h)
    );
    h.press(KeyCode::Char('j'));
    h.render();
    assert!(
        preview_row(&h).contains("預覽：=1+1 → （空白）"),
        "an empty formula value is spelled out:\n{}",
        preview_row(&h)
    );
    h.press(KeyCode::Char('j'));
    h.render();
    assert!(
        preview_row(&h).contains("預覽：（空白）"),
        "an empty cell says so:\n{}",
        preview_row(&h)
    );
    h.press(KeyCode::Char('j'));
    h.render();
    assert!(
        preview_row(&h).contains("預覽：#DIV/0!"),
        "a bare error value stays as it is:\n{}",
        preview_row(&h)
    );
}

#[test]
fn marks_preview_truncates_overwide_text_with_an_ellipsis() {
    let mut h = Harness::new(40, 20);
    put_text(&mut h, 0, 0, &"中".repeat(40));
    mark_at(&mut h, 'a', 0, 0);
    assert!(!type_cmd(&mut h, "marks"));
    h.render();

    let row = screen_row(&h, 17);
    let inner = row.trim_matches('│').trim_end();
    assert!(
        inner.contains("預覽：中"),
        "preview must show its head:\n{row}"
    );
    assert!(
        inner.ends_with('…'),
        "an overwide preview must end in an ellipsis:\n{row}"
    );
    assert!(
        crate::text::display_width(inner) <= 38,
        "truncation never exceeds the inner width without splitting wide chars:\n{row}"
    );
}

#[test]
fn marks_preview_resolves_a_merged_target_to_the_anchor() {
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 0, "anchor");
    mark_at(&mut h, 'a', 1, 1);
    select_rect(&mut h, 0, 0, 1, 2);
    assert!(!type_cmd(&mut h, "merge"));
    assert!(!type_cmd(&mut h, "marks"));
    h.render();

    let text = h.buffer_text();
    assert!(
        text.contains("a  Sheet1!B2"),
        "the list row keeps the mark's own address:\n{text}"
    );
    assert!(
        screen_row(&h, 17).contains("預覽：anchor"),
        "a merge-covered target previews the anchor text:\n{text}"
    );
}

#[test]
fn marks_preview_reports_a_missing_target_sheet() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "x");
    mark_at(&mut h, 'a', 0, 0);
    assert!(!type_cmd(&mut h, "sheetrename 1 Nums"));
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.sheet_name(0), Some("Sheet1"));

    assert!(!type_cmd(&mut h, "marks"));
    h.render();
    let text = h.buffer_text();
    assert!(
        text.contains("a  Nums!A1"),
        "the mark keeps the name it was renamed to:\n{text}"
    );
    assert!(
        screen_row(&h, 17).contains("預覽：（工作表不存在）"),
        "a vanished sheet must not panic the preview:\n{text}"
    );

    // Enter 走既有跳轉防禦路徑：先關清單、報未設定並移除該書籤。
    h.press(KeyCode::Enter);
    assert_ne!(h.state.overlay().kind(), Some(OverlayKind::Marks));
    assert_eq!(h.state.status(), Some("書籤 a 未設定"));
    assert!(!type_cmd(&mut h, "marks"));
    h.render();
    assert!(
        compact(&h.buffer_text()).contains(&compact("沒有書籤")),
        "the defensive jump must remove the stale mark:\n{}",
        h.buffer_text()
    );
}

#[test]
fn marks_preview_yields_to_the_list_in_short_windows() {
    for height in [4u16, 5, 8] {
        let mut h = Harness::new(80, height);
        mark_rows(&mut h, "ab");
        assert!(!type_cmd(&mut h, "marks"));
        h.render();

        let footer_y = height - 2;
        assert!(
            screen_row(&h, footer_y).contains(crate::ui::OVERLAY_FOOTER),
            "{height}: footer must stay on the last inner row:\n{}",
            h.buffer_text()
        );
        assert!(
            screen_row(&h, 1).contains("a  Sheet1!A1"),
            "{height}: the list must keep at least one row:\n{}",
            h.buffer_text()
        );
        if height >= 5 {
            assert!(
                screen_row(&h, footer_y - 1).contains("預覽："),
                "{height}: the preview row sits above the footer:\n{}",
                h.buffer_text()
            );
        } else {
            assert!(
                !h.buffer_text().contains("預覽："),
                "{height}: the preview yields when only one row is left:\n{}",
                h.buffer_text()
            );
        }
    }
}

// ---- `?` 一覽與 Vim 關閉（#195／#197） ----

#[test]
fn help_directory_lists_mark_keys_and_commands() {
    // #197 新增「清空並編輯」條目；#198 再補凍結兩條；#199 併入 `:help`
    // 並補一覽內與當機還原群；#200 再補 `:bg`、#201 再補 `:fg`、#202 再補
    // 清除命中高亮。目錄總數與行數由 `vim`／`ui` 的 golden 各自釘一次。
    let mut h = Harness::help_overlay();
    h.press(KeyCode::Char('?'));
    assert_eq!(h.state.overlay().kind(), Some(OverlayKind::Help));
    h.render();
    let text = h.buffer_text();
    let compacted = compact(&text);
    for want in [
        "m{a-z}",
        "'{a-z}／`{a-z}",
        ":mark <a-z>",
        ":delmark <a-z>",
        ":marks",
    ] {
        assert!(
            compacted.contains(&compact(want)),
            "help must list {want}:\n{text}"
        );
    }
}

#[test]
fn mark_commands_work_with_vim_off_but_m_keys_do_not() {
    let mut h = Harness::new(80, 20);
    assert!(!type_cmd(&mut h, "set vim off"));
    h.place_cursor(0, 0);
    assert!(!type_cmd(&mut h, "mark a"));
    assert_eq!(h.state.status(), Some("記下 a：Sheet1!A1"));

    // `m` 需 Vim 開啟：不記下任何東西，游標也不動。
    h.place_cursor(2, 2);
    h.press(KeyCode::Char('m'));
    h.press(KeyCode::Char('b'));
    assert_eq!(h.state.cursor(), (2, 2));

    assert!(!type_cmd(&mut h, "marks"));
    h.render();
    let text = h.buffer_text();
    assert!(
        text.contains("a  Sheet1!A1"),
        "`:mark` must work with Vim off:\n{text}"
    );
    assert!(
        !text.contains("b  Sheet1!C3"),
        "`m` must not set a mark with Vim off:\n{text}"
    );
}

// ---- 測試輔助（#196） ----

/// 在 `(row, col)` 記下書籤 `letter`（游標鋪排 → `m` → 字母）。
fn mark_at(h: &mut Harness, letter: char, row: usize, col: usize) {
    h.place_cursor(row, col);
    h.press(KeyCode::Char('m'));
    h.press(KeyCode::Char(letter));
}

/// 依序記下 `letters`，每枚書籤落在第 i 列同欄（清單列數＝字母數）。
fn mark_rows(h: &mut Harness, letters: &str) {
    for (index, letter) in letters.chars().enumerate() {
        mark_at(h, letter, index, 0);
    }
}

/// 80×20／120×20 書籤清單的預覽列（footer 上方一列，#196 斷言共用）。
fn preview_row(h: &Harness) -> String {
    screen_row(h, 17)
}
