//! 書籤（具名 mark）：設定、跳轉、生命週期與清單（#195、ADR-0044）。
//!
//! 行為一律走使用者路徑（`Harness` 按鍵／命令列）與畫面斷言；書籤本身不可
//! 從測試讀取，`◆`、狀態訊息與 `:marks` 清單就是它的觀察面。

use crossterm::event::KeyCode;

use crate::prefix::PendingKey;
use crate::test_support::*;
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

// ---- `:marks` 清單與狀態列（#195） ----

#[test]
fn marks_overlay_lists_nothing_with_an_explicit_empty_line() {
    let mut h = Harness::new(80, 20);
    assert!(!type_cmd(&mut h, "marks x"));
    assert_eq!(h.state.status(), Some("用法：:marks（無參數）"));
    assert!(!h.state.marks_visible());

    assert!(!type_cmd(&mut h, "marks"));
    assert!(h.state.marks_visible());
    assert_eq!(h.state.marks_scroll(), 0);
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
    assert!(!h.state.marks_visible());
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
        "the list must not show cell contents:\n{text}"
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

// ---- `?` 一覽與 Vim 關閉（#195） ----

#[test]
fn help_directory_lists_mark_keys_and_commands() {
    assert_eq!(crate::vim::help_entries().len(), 86);
    assert_eq!(crate::ui::help_total_lines(), 94);

    let mut h = Harness::new(120, 100);
    h.press(KeyCode::Char('?'));
    assert!(h.state.help_visible());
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
