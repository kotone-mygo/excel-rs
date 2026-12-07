//! 未存檔標記、復原／重做、提交接縫與 . 重播。
//!
//! #131 從 `src/tests.rs` 依區域拆出；行為與介面不變。

use crossterm::event::{KeyCode, KeyModifiers};

use crate::commit::Commit;
use crate::model::{MAX_COLS, MAX_ROWS};

use crate::test_support::*;
use crate::vim::Mode;

// ---- 未存檔標記與復原／重做 ----

#[test]
fn dirty_marker_shows_until_saved() {
    let mut h = Harness::new(80, 20);
    h.render();
    assert!(
        !h.buffer_text().contains("[+]"),
        "clean buffer must not mark"
    );
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "x");
    h.press(KeyCode::Esc);
    h.render();
    assert!(
        h.buffer_text().contains("[+]"),
        "dirty buffer must mark [+]"
    );
    let path = tmp_path("marker.xlsx");
    h.stage_save_target(path.clone());
    assert!(!type_cmd(&mut h, "w"));
    h.render();
    assert!(
        !h.buffer_text().contains("[+]"),
        "saved buffer must clear mark"
    );
    let _ = std::fs::remove_file(&path);
}

// ── #19 Undo/Redo 與錯誤呈現（Seam 1 harness 主驗收） ──

#[test]
fn edit_undo_redo_roundtrip_via_u_ctrl_r() {
    // 編輯→undo→值還原→redo→值回來（含 `u` / `Ctrl-R` 鍵）。
    let mut h = Harness::new(80, 20);
    assert!(h.state.undo_depth() == 0);
    assert!(h.state.redo_depth() == 0);
    // 編輯 A1=hello（`i` 文首進，`Esc` 確認停留）。
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "hello");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.cell_text(0, 0), "hello");
    assert_eq!(h.state.undo_depth(), 1);
    assert!(h.state.redo_depth() == 0);
    // `u` 復原：值還原為空。
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.cell_text(0, 0), "");
    assert!(h.state.undo_depth() == 0);
    assert_eq!(h.state.redo_depth(), 1);
    assert!(h.state.status().is_some_and(|s| s.contains("復原")));
    h.render();
    let undo_text = h.buffer_text();
    let undo_compact: String = undo_text.chars().filter(|c| *c != ' ').collect();
    assert!(
        undo_compact.contains("復原"),
        "status must show undo:\n{undo_text}"
    );
    // `Ctrl-R` 重做：值回來。
    h.press_with_mods(KeyCode::Char('r'), KeyModifiers::CONTROL);
    assert_eq!(h.state.cell_text(0, 0), "hello");
    assert_eq!(h.state.undo_depth(), 1);
    assert!(h.state.redo_depth() == 0);
    assert!(h.state.status().is_some_and(|s| s.contains("重做")));
    // 新操作清空 redo：undo 後再編輯，redo 棧清空。
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.redo_depth(), 1);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "new");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.cell_text(0, 0), "new");
    assert!(h.state.redo_depth() == 0, "new op must clear redo");
    // 空棧 undo/redo 報錯可見（不 panic）。
    let mut h2 = Harness::new(80, 20);
    h2.press(KeyCode::Char('u'));
    assert!(h2.state.status().is_some_and(|s| s.contains("無可復原")));
    h2.press_with_mods(KeyCode::Char('r'), KeyModifiers::CONTROL);
    assert!(h2.state.status().is_some_and(|s| s.contains("無可重做")));
}

#[test]
fn typing_mid_input_does_not_push_until_confirm() {
    // 輸入中途不入棧：Insert 內打字不推，取消不留步，確認才一步。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('i'));
    assert_eq!(h.state.mode(), Mode::Insert);
    type_str(&mut h, "AB");
    assert!(h.state.undo_depth() == 0, "typing must not push");
    // Insert 內 `u` 為輸入字非復原。
    h.press(KeyCode::Char('u'));
    assert_eq!(editing(&h.state).text(), "ABu");
    assert!(h.state.undo_depth() == 0);
    // Ctrl-C 取消：原文保留且不入棧。
    h.press_with_mods(KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cell_text(0, 0), "");
    assert!(h.state.undo_depth() == 0, "cancel must not push");
    assert!(!h.state.is_dirty(), "cancel must not mark unsaved");
    // 確認才一步：兩次確認兩步。
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "x");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.undo_depth(), 1);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "y");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.cell_text(0, 0), "yx");
    assert_eq!(h.state.undo_depth(), 2);
    // no-op 確認不入棧（同值再確認）。
    h.press(KeyCode::Char('i'));
    h.press(KeyCode::Esc);
    assert_eq!(h.state.undo_depth(), 2, "no-op must not push");
}

#[test]
fn confirm_unchanged_formula_still_moves_without_history() {
    // 未改公式原文的確認是 no-op，但游標移動照舊（與非公式同值確認一致）。
    let mut h = Harness::new(80, 20);
    let first = edit_commit(&mut h, 0, 0, "=1+1");
    assert!(first.pushed);
    assert_eq!(h.state.cell_text(0, 0), "2");
    let undo_before = h.state.undo_depth();
    let dirty_before = h.state.is_dirty();

    for (drow, dcol, want_row, want_col) in [(1, 0, 1, 0), (0, 1, 0, 1)] {
        h.place_cursor(0, 0);
        h.state.enter_insert(true);
        assert_eq!(editing(&h.state).text(), "=1+1");
        let committed = h.state.confirm_edit(drow, dcol);
        assert!(!committed.pushed, "unchanged formula is a no-op");
        assert_eq!(
            committed.evaluated, 0,
            "unchanged formula exits before the seam"
        );
        assert_eq!(committed.circ, 0);
        assert_eq!(
            h.state.cursor(),
            (want_row, want_col),
            "confirm direction must still apply"
        );
        assert_eq!(h.state.undo_depth(), undo_before);
        assert_eq!(h.state.is_dirty(), dirty_before);
    }

    // 非公式同值確認走 early no-op，也要照樣移動。
    edit_commit(&mut h, 2, 0, "keep");
    let undo_before = h.state.undo_depth();
    let dirty_before = h.state.is_dirty();
    h.place_cursor(2, 0);
    h.state.enter_insert(true);
    let committed = h.state.confirm_edit(1, 0);
    assert!(!committed.pushed);
    assert_eq!(h.state.cursor(), (3, 0));
    assert_eq!(h.state.undo_depth(), undo_before);
    assert_eq!(h.state.is_dirty(), dirty_before);
}

#[test]
fn undo_ring_drops_oldest_beyond_100() {
    // 100 步環形：105 步後最早丟棄，undo 100 步回到第 5 步態。
    let mut h = Harness::new(80, 20);
    for i in 0..105 {
        edit_commit(&mut h, 0, 0, &format!("v{i}"));
    }
    assert_eq!(h.state.undo_depth(), crate::app::UNDO_DEPTH);
    assert_eq!(h.state.cell_text(0, 0), "v104");
    // undo 100 步：回到 v4（前 5 步已丟棄，v0..v4 不可回）。
    for _ in 0..100 {
        h.state.undo();
    }
    assert_eq!(h.state.cell_text(0, 0), "v4");
    assert!(h.state.undo_depth() == 0);
    assert_eq!(h.state.redo_depth(), 100);
    // 再 undo 報錯（已到底）。
    h.state.undo();
    assert!(h.state.status().is_some_and(|s| s.contains("無可復原")));
    // redo 100 步回到 v104。
    for _ in 0..100 {
        h.state.redo();
    }
    assert_eq!(h.state.cell_text(0, 0), "v104");
}

// ---- 提交接縫與未存檔基線 ----

#[test]
fn save_then_undo_reports_unsaved_blocks_q_and_redo_clears_it() {
    let mut h = Harness::new(80, 20);
    h.render();
    assert!(!h.state.is_dirty(), "fresh workbook is clean");
    assert!(
        !h.buffer_text().contains("[+]"),
        "clean buffer must not show [+]:\n{}",
        h.buffer_text()
    );

    h.press(KeyCode::Char('i'));
    type_str(&mut h, "one");
    h.press(KeyCode::Esc);
    let saved = save_baseline(&mut h);

    // undo 回到存檔前內容：磁碟仍是 "one"，狀態列必須說有未存檔變更。
    h.press(KeyCode::Char('u'));
    assert!(h.state.is_dirty(), "undo to pre-save content is unsaved");
    h.render();
    assert!(
        h.buffer_text().contains("[+]"),
        "status must show [+]:\n{}",
        h.buffer_text()
    );
    assert!(
        !type_cmd(&mut h, "q"),
        ":q must refuse when undo diverged from disk"
    );
    assert!(h.state.status().is_some_and(|s| s.contains("未存檔")));

    // redo 回到存檔內容：`[+]` 消失，`:q` 放行。
    h.press_with_mods(KeyCode::Char('r'), KeyModifiers::CONTROL);
    assert!(!h.state.is_dirty(), "redo back to saved content is clean");
    h.render();
    assert!(
        !h.buffer_text().contains("[+]"),
        "saved content must clear [+]:\n{}",
        h.buffer_text()
    );
    assert!(
        type_cmd(&mut h, "q"),
        ":q must leave when content matches save"
    );

    // 存檔後再編輯，undo 回到存檔內容同樣清除未存檔。
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "!");
    h.press(KeyCode::Esc);
    assert!(h.state.is_dirty());
    h.press(KeyCode::Char('u'));
    assert!(!h.state.is_dirty(), "undo to saved content clears unsaved");
    let _ = std::fs::remove_file(&saved);
}

#[test]
fn no_change_commands_keep_status_without_history_or_unsaved() {
    // 空剪下：狀態訊息照舊，但不入棧、不動未存檔、不動游標。
    let mut h = Harness::new(80, 20);
    h.place_cursor(2, 3);
    let cut = h.state.cut();
    assert_eq!(cut, Commit::default());
    assert_eq!(h.state.status(), Some("已剪下 1x1"));
    assert!(h.state.undo_depth() == 0, "empty cut must not push");
    assert!(!h.state.is_dirty());
    assert_eq!(h.state.cursor(), (2, 3));

    // 空貼上（剪貼簿只有空格）：同樣 no-op，狀態訊息照舊。
    h.press(KeyCode::Char('y'));
    let paste = h.state.paste();
    assert_eq!(paste, Commit::default());
    assert_eq!(h.state.status(), Some("已貼上 1 格"));
    assert!(h.state.undo_depth() == 0, "empty paste must not push");
    assert!(!h.state.is_dirty());
    assert_eq!(h.state.cursor(), (2, 3));

    // 空剪貼簿：提示不變，回空提交。
    let mut none = Harness::new(80, 20);
    let empty = none.state.paste();
    assert_eq!(empty, Commit::default());
    assert_eq!(none.state.status(), Some("剪貼簿為空"));
    assert!(none.state.undo_depth() == 0);
    assert!(!none.state.is_dirty());

    // 空白表插入：不是一次變更，游標回到命令前。
    let mut blank = Harness::new(80, 20);
    blank.place_cursor(4, 2);
    let insert = blank.state.insert_row_at(4);
    assert_eq!(insert, Commit::default());
    assert_eq!(blank.state.status(), Some("已插入一列"));
    assert!(blank.state.undo_depth() == 0, "blank insert must not push");
    assert!(!blank.state.is_dirty());
    assert_eq!(
        blank.state.cursor(),
        (4, 2),
        "blank insert must restore the pre-commit cursor"
    );

    // 公式表上、插入點在所有內容之後：活頁簿回到原樣，短路成 no-op（不重算）。
    let mut formula = Harness::new(80, 20);
    edit_commit(&mut formula, 0, 0, "1");
    edit_commit(&mut formula, 1, 0, "=A1+1");
    formula.place_cursor(5, 3);
    let undo_before = formula.state.undo_depth();
    let insert = formula.state.insert_row_at(5);
    assert!(!insert.pushed);
    assert_eq!(
        insert.evaluated, 0,
        "no-op must short-circuit on the diff before recalc"
    );
    assert_eq!(
        formula.state.undo_depth(),
        undo_before,
        "structural no-op must not push"
    );
    assert_eq!(
        formula.state.cursor(),
        (5, 3),
        "structural no-op restores the cursor"
    );
    assert_eq!(formula.state.status(), Some("已插入一列"));

    // 已髒時 no-op 不得改變未存檔狀態。
    let mut dirty = Harness::new(80, 20);
    edit_commit(&mut dirty, 0, 0, "x");
    assert!(dirty.state.is_dirty());
    let insert = dirty.state.insert_row_at(5);
    assert!(!insert.pushed);
    assert!(
        dirty.state.is_dirty(),
        "no-op must leave existing unsaved state"
    );
}

#[test]
fn empty_cut_and_paste_leave_dirty_state_unchanged() {
    // 已髒時的空剪下與空貼上：狀態訊息照舊，但不進棧、不改未存檔。
    let mut h = Harness::new(80, 20);
    edit_commit(&mut h, 0, 0, "x");
    assert!(h.state.is_dirty());
    let undo_before = h.state.undo_depth();

    // 空剪貼簿貼上：提示不變，不進棧、不動未存檔。
    h.place_cursor(2, 3);
    assert!(h.state.clipboard().is_none());
    let empty_paste = h.state.paste();
    assert_eq!(empty_paste, Commit::default());
    assert_eq!(h.state.status(), Some("剪貼簿為空"));
    assert_eq!(
        h.state.undo_depth(),
        undo_before,
        "empty clipboard paste must not push"
    );
    assert!(
        h.state.is_dirty(),
        "empty clipboard paste must keep unsaved state"
    );

    // 空剪下（空白格）：狀態訊息照舊，不進棧、不動未存檔、不覆寫剪貼簿。
    let cut = h.state.cut();
    assert_eq!(cut, Commit::default());
    assert_eq!(h.state.status(), Some("已剪下 1x1"));
    assert_eq!(h.state.undo_depth(), undo_before, "empty cut must not push");
    assert!(h.state.is_dirty(), "empty cut must keep unsaved state");
    assert!(
        h.state.clipboard().is_none(),
        "empty cut must not replace the clipboard"
    );

    // 剪貼簿仍是空：貼上提示不變，不進棧、不動未存檔。
    let blank_paste = h.state.paste();
    assert_eq!(blank_paste, Commit::default());
    assert_eq!(h.state.status(), Some("剪貼簿為空"));
    assert_eq!(
        h.state.undo_depth(),
        undo_before,
        "blank clipboard paste must not push"
    );
    assert!(
        h.state.is_dirty(),
        "blank clipboard paste must keep unsaved state"
    );
}

#[test]
fn layout_commits_are_undoable_but_never_unsaved() {
    let mut h = Harness::new(80, 20);
    let saved = save_baseline(&mut h);

    let widen = h.state.widen_col();
    assert!(widen.pushed);
    assert_eq!(widen.evaluated, 0, "layout changes need no formula recalc");
    assert_eq!(widen.circ, 0, "layout changes never evaluate cycles");
    assert_eq!(h.state.col_width(0), 13);
    assert!(!h.state.is_dirty(), "column width is view state");
    assert!(
        type_cmd(&mut h, "q"),
        ":q must leave after width-only change"
    );
    assert_eq!(h.state.undo_depth(), 1);
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.col_width(0), 12);
    assert!(!h.state.is_dirty(), "undo of width stays clean");

    // 有快取公式在簿時，版面提交仍不得重算（差分為空、種子為空）。
    let mut with_formula = Harness::new(80, 20);
    edit_commit(&mut with_formula, 0, 0, "=1+1");
    let dirty_before = with_formula.state.is_dirty();
    let widened = with_formula.state.widen_col();
    assert!(widened.pushed, "width change stays undoable with formulas");
    assert_eq!(
        widened.evaluated, 0,
        "width change must not recalc formulas"
    );
    assert_eq!(widened.circ, 0);
    assert_eq!(with_formula.state.cell_text(0, 0), "2");
    assert_eq!(
        with_formula.state.is_dirty(),
        dirty_before,
        "width must not change unsaved state"
    );

    let taller = h.state.taller_row();
    assert!(taller.pushed);
    assert_eq!(taller.evaluated, 0, "row height is view state");
    assert_eq!(taller.circ, 0);
    assert_eq!(h.state.row_height(0), 2);
    assert!(!h.state.is_dirty(), "row height is view state");
    assert!(
        type_cmd(&mut h, "q"),
        ":q must leave after height-only change"
    );
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.row_height(0), 1);
    assert!(!h.state.is_dirty(), "undo of height stays clean");
    let _ = std::fs::remove_file(&saved);
}

#[test]
fn failed_commands_leave_workbook_identical_and_push_nothing() {
    let mut h = Harness::new(80, 20);
    h.state.add_sheet("Data");
    let before = h.state.workbook_snapshot();
    let undo_before = h.state.undo_depth();
    let dirty_before = h.state.is_dirty();

    // 重複表名：model 在改寫前拒絕。
    let duplicate = h.state.rename_sheet(1, "Sheet1");
    assert_eq!(duplicate, Commit::default());
    assert_eq!(
        h.state.workbook_snapshot(),
        before,
        "failed rename must not mutate"
    );
    assert_eq!(
        h.state.undo_depth(),
        undo_before,
        "failed rename must not push"
    );
    assert_eq!(h.state.is_dirty(), dirty_before);
    assert!(h.state.status().is_some_and(|s| s.contains("非法")));

    // 非法表名同樣不動簿、不入棧。
    let invalid = h.state.rename_sheet(1, "");
    assert_eq!(invalid, Commit::default());
    assert_eq!(h.state.workbook_snapshot(), before);

    // 被拒絕的結構插入：活頁簿逐位元相同。
    let mut full = Harness::new(80, 20);
    put_cell(&mut full, MAX_ROWS - 1, 0, "last");
    let saved = save_baseline(&mut full);
    let before = full.state.workbook_snapshot();
    let refused = full.state.insert_row_at(0);
    assert_eq!(refused, Commit::default());
    assert_eq!(full.state.workbook_snapshot(), before);
    assert!(full.state.undo_depth() == 0);
    assert!(!full.state.is_dirty());
    assert!(full.state.status().is_some_and(|s| s.contains("超出範圍")));
    let _ = std::fs::remove_file(&saved);
}

#[test]
fn commit_stats_report_recalc_and_history() {
    let mut h = Harness::new(80, 20);
    let formula = edit_commit(&mut h, 0, 0, "=1+1");
    assert!(formula.pushed);
    assert!(formula.evaluated >= 1, "formula edit must evaluate");
    assert_eq!(formula.circ, 0);
    assert_eq!(h.state.cell_text(0, 0), "2");

    // 循環一對：第二次提交把兩格都標 `#CIRC!`。
    let mut cycle = Harness::new(80, 20);
    let first = edit_commit(&mut cycle, 0, 0, "=B1");
    assert!(first.pushed);
    let second = edit_commit(&mut cycle, 0, 1, "=A1");
    assert!(second.pushed);
    assert!(second.evaluated >= 2, "both cycle cells evaluated");
    assert_eq!(second.circ, 2, "circular pair marks both cells");
    assert_eq!(cycle.state.cell_text(0, 0), "#CIRC!");
    assert_eq!(cycle.state.cell_text(0, 1), "#CIRC!");

    // 結構調整：被搬動的公式仍由提交接縫重算。
    let mut structural = Harness::new(80, 20);
    edit_commit(&mut structural, 1, 0, "=1+1");
    let moved = structural.state.insert_row_at(0);
    assert!(moved.pushed, "moving a formula is a real change");
    assert!(moved.evaluated >= 1, "structural op recalculates once");
    assert_eq!(moved.circ, 0);
    assert_eq!(structural.state.cell_text(2, 0), "2");

    // 刪除列：被搬動的公式同樣只重算一次。
    let mut deleted = Harness::new(80, 20);
    edit_commit(&mut deleted, 1, 0, "=1+1");
    let removed = deleted.state.delete_row_at(0);
    assert!(
        removed.pushed,
        "deleting a row above a formula is a real change"
    );
    assert!(
        removed.evaluated >= 1,
        "delete recalculates the moved formula once"
    );
    assert_eq!(removed.circ, 0);
    assert_eq!(deleted.state.cell_text(0, 0), "2");

    // 工作表改名：整簿陳舊（公式解析移動），仍只重算一次且值正確。
    let mut renamed = Harness::new(80, 20);
    edit_commit(&mut renamed, 0, 0, "=1+1");
    let rename = renamed.state.rename_sheet(0, "Renamed");
    assert!(rename.pushed, "rename is a real change");
    assert!(
        rename.evaluated >= 1,
        "rename seeds every formula in the workbook"
    );
    assert_eq!(rename.circ, 0);
    assert_eq!(renamed.state.cell_text(0, 0), "2");

    // 無變更提交不重算、不入棧。
    let mut noop = Harness::new(80, 20);
    let empty = noop.state.insert_row_at(0);
    assert_eq!(empty, Commit::default());
    assert!(!empty.pushed);
    assert_eq!(empty.evaluated, 0);
}

#[test]
fn all_sixteen_commands_go_through_commit() {
    // 1 cut：刪除直接 setup 的內容後回到空白基準。
    let mut h = Harness::new(80, 20);
    edit_commit(&mut h, 0, 0, "x");
    h.place_cursor(0, 0);
    let cut = h.state.cut();
    assert!(cut.pushed, "cut of a non-empty cell pushes");
    assert_eq!(h.state.cell_text(0, 0), "");
    h.state.undo();
    assert_eq!(h.state.cell_text(0, 0), "x");

    // 2 paste。
    let mut h = Harness::new(80, 20);
    edit_commit(&mut h, 0, 0, "x");
    h.place_cursor(0, 0);
    h.state.yank();
    h.place_cursor(1, h.state.cursor().1);
    let paste = h.state.paste();
    assert!(paste.pushed, "non-empty paste pushes");
    assert_eq!(h.state.cell_text(1, 0), "x");
    h.state.undo();
    assert_eq!(h.state.cell_text(1, 0), "");

    // 3 insert_row_at：游標停在位移後的位置，redo 也回到那裡。
    let mut h = Harness::new(80, 20);
    edit_commit(&mut h, 1, 0, "x");
    h.place_cursor(1, h.state.cursor().1);
    let insert = h.state.insert_row_at(0);
    assert!(insert.pushed);
    assert_eq!(h.state.cursor(), (2, 0));
    h.state.undo();
    assert_eq!(h.state.cursor(), (1, 0));
    h.state.redo();
    assert_eq!(h.state.cursor(), (2, 0), "redo restores post-shift cursor");
    h.state.undo();
    assert_eq!(h.state.cell_text(1, 0), "x");
    h.state.undo();
    assert_eq!(h.state.cell_text(1, 0), "");

    // 4 delete_row_at。
    let mut h = Harness::new(80, 20);
    edit_commit(&mut h, 1, 0, "x");
    let delete = h.state.delete_row_at(0);
    assert!(delete.pushed);
    assert_eq!(h.state.cell_text(0, 0), "x");
    h.state.undo();
    assert_eq!(h.state.cell_text(1, 0), "x");

    // 5 insert_col_at。
    let mut h = Harness::new(80, 20);
    edit_commit(&mut h, 0, 1, "x");
    let insert = h.state.insert_col_at(0);
    assert!(insert.pushed);
    assert_eq!(h.state.cell_text(0, 2), "x");
    h.state.undo();
    assert_eq!(h.state.cell_text(0, 1), "x");

    // 6 delete_col_at。
    let mut h = Harness::new(80, 20);
    edit_commit(&mut h, 0, 1, "x");
    let delete = h.state.delete_col_at(0);
    assert!(delete.pushed);
    assert_eq!(h.state.cell_text(0, 0), "x");
    h.state.undo();
    assert_eq!(h.state.cell_text(0, 1), "x");

    // 7 widen_col / 8 narrow_col。
    let mut h = Harness::new(80, 20);
    assert!(h.state.widen_col().pushed);
    assert_eq!(h.state.col_width(0), 13);
    h.state.undo();
    assert!(h.state.narrow_col().pushed);
    assert_eq!(h.state.col_width(0), 11);
    h.state.undo();
    assert_eq!(h.state.col_width(0), 12);

    // 9 autofit（`g=` 走公開命令）。
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 0, "abcdef");
    press_autofit(&mut h);
    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(h.state.last_undo_label(), Some("自動適寬 A → 6"));
    assert_eq!(h.state.col_width(0), 6);
    h.state.undo();
    assert_eq!(h.state.col_width(0), 12);

    // 10 taller_row / 11 shorter_row。
    let mut h = Harness::new(80, 20);
    assert!(h.state.taller_row().pushed);
    assert_eq!(h.state.row_height(0), 2);
    h.state.undo();
    h.press(KeyCode::Char('+'));
    h.press(KeyCode::Char('+'));
    assert!(h.state.shorter_row().pushed);
    assert_eq!(h.state.row_height(0), 2);
    h.state.undo();
    assert_eq!(h.state.row_height(0), 3);

    // 12 add_sheet。
    let mut h = Harness::new(80, 20);
    assert!(h.state.add_sheet("Data").pushed);
    assert_eq!(h.state.sheet_count(), 2);
    h.state.undo();
    assert_eq!(h.state.sheet_count(), 1);

    // 13 rename_sheet。
    let mut h = Harness::new(80, 20);
    assert!(h.state.rename_sheet(0, "Renamed").pushed);
    assert_eq!(h.state.sheet_name(0), Some("Renamed"));
    h.state.undo();
    assert_eq!(h.state.sheet_name(0), Some("Sheet1"));

    // 14 delete_sheet。
    let mut h = Harness::new(80, 20);
    h.state.add_sheet("Data");
    assert!(h.state.delete_sheet(1).pushed);
    assert_eq!(h.state.sheet_count(), 1);
    h.state.undo();
    assert_eq!(h.state.sheet_count(), 2);

    // 15 move_sheet。
    let mut h = Harness::new(80, 20);
    h.state.add_sheet("Data");
    assert!(h.state.move_sheet(0, 1).pushed);
    assert_eq!(h.state.sheet_name(0), Some("Data"));
    h.state.undo();
    assert_eq!(h.state.sheet_name(0), Some("Sheet1"));

    // 16 confirm_edit。
    let mut h = Harness::new(80, 20);
    let edit = edit_commit(&mut h, 0, 0, "v");
    assert!(edit.pushed);
    assert_eq!(h.state.cell_text(0, 0), "v");
    h.state.undo();
    assert_eq!(h.state.cell_text(0, 0), "");
}

// ---- .（重播） ----

#[test]
fn dot_repeats_column_width_at_current_column() {
    // #86：`.` 重播加寬，且套用在當前欄（位置語意）；連續 `.` 可再重播。
    let mut h = Harness::new(80, 20);
    let base = h.state.col_width(0);
    h.press(KeyCode::Char('>'));
    assert_eq!(h.state.col_width(0), base + 1);
    h.press(KeyCode::Char('l'));
    h.press(KeyCode::Char('l'));
    let target = h.state.col_width(2);
    h.press(KeyCode::Char('.'));
    assert_eq!(
        h.state.col_width(2),
        target + 1,
        "dot must widen the current column"
    );
    assert_eq!(
        h.state.col_width(0),
        base + 1,
        "original column must not change"
    );
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.col_width(2), target + 2, "dot must repeat again");
    assert_eq!(h.state.undo_depth(), 3);
}

#[test]
fn dot_repeats_visual_cut_shape_at_cursor() {
    // #86：Visual 2x2 剪下後，`.` 以當前格為左上剪同樣 2x2（越界夾取）。
    let mut h = Harness::new(80, 20);
    for (row, col, text) in [
        (0, 0, "a"),
        (0, 1, "b"),
        (1, 0, "c"),
        (1, 1, "d"),
        (3, 3, "j"),
        (4, 3, "e"),
        (4, 4, "f"),
        (4, 5, "i"),
        (5, 3, "g"),
        (5, 4, "h"),
    ] {
        put_cell(&mut h, row, col, text);
    }
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('l'));
    h.press(KeyCode::Char('j'));
    h.press(KeyCode::Char('d'));
    assert_eq!(h.state.cell_text(0, 0), "");
    assert_eq!(h.state.cell_text(1, 1), "");
    h.place_cursor(4, 3);
    h.press(KeyCode::Char('.'));
    for (row, col) in [(4, 3), (4, 4), (5, 3), (5, 4)] {
        assert_eq!(
            h.state.cell_text(row, col),
            "",
            "dot must cut the same 2x2 shape at {row},{col}"
        );
    }
    assert_eq!(h.state.cell_text(3, 3), "j", "outside the shape must stay");
    assert_eq!(h.state.cell_text(4, 5), "i", "outside the shape must stay");
    assert_eq!(h.state.undo_depth(), 2);
}

#[test]
fn dot_repeats_row_delete_positionally() {
    // #86：刪列後下一列上移；`.` 刪的是「新的當前列」。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "a");
    put_cell(&mut h, 1, 0, "b");
    put_cell(&mut h, 2, 0, "c");
    h.press(KeyCode::Char('r'));
    h.press(KeyCode::Char('d'));
    assert_eq!(h.state.cell_text(0, 0), "b");
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.cell_text(0, 0), "c");
    assert_eq!(h.state.undo_depth(), 2);
}

#[test]
fn dot_repeats_edit_text_and_confirm_move() {
    // #86：Insert 落格以整格文字＋確認鍵移動重播（往下填同一欄）。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "x");
    h.press(KeyCode::Enter);
    assert_eq!(h.state.cell_text(0, 0), "x");
    assert_eq!(h.state.cursor(), (1, 0));
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.cell_text(1, 0), "x");
    assert_eq!(h.state.cursor(), (2, 0));
    assert_eq!(h.state.undo_depth(), 2);
}

#[test]
fn dot_repeats_edit_formula_with_shifted_references() {
    // #86：重播編輯時公式依「目標 − 來源」位移（與貼上同一套語意）。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "1");
    put_cell(&mut h, 1, 0, "2");
    h.place_cursor(0, 1);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "=A1*2");
    h.press(KeyCode::Enter);
    assert_eq!(h.state.formula_text(0, 1).as_deref(), Some("=A1*2"));
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.formula_text(1, 1).as_deref(), Some("=A2*2"));
    assert_eq!(h.state.cell_text(1, 1), "4");
}

#[test]
fn dot_reports_the_unparsable_formula_it_kept() {
    // ADR-0067：重播保留原文時，落格錯誤後接上與另外三條路徑相同的尾註。
    let log = LogSandbox::new();
    let mut h = Harness::new(120, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "=SUMIF(A:A,A1,B:B)");
    h.press(KeyCode::Enter);
    assert_eq!(
        h.state.formula_text(0, 0).as_deref(),
        Some("=SUMIF(A:A,A1,B:B)")
    );
    h.press(KeyCode::Char('.'));
    assert_eq!(
        h.state.formula_text(1, 0).as_deref(),
        Some("=SUMIF(A:A,A1,B:B)"),
        "語法外公式原文不得被改寫"
    );
    assert_eq!(
        h.state.status(),
        Some("公式錯誤 #VALUE!（1 條公式無法解析，未改寫）")
    );
    // 尾註只上狀態列（ADR-0067 §3）：log 仍是落格錯誤那一行。
    let log_text = std::fs::read_to_string(log.path()).unwrap_or_default();
    assert!(
        log_text.contains("ERROR") && log_text.contains("公式錯誤 #VALUE!"),
        "落格錯誤須進 log：\n{log_text}"
    );
    assert!(
        !log_text.contains("無法解析"),
        "尾註不得進 log：\n{log_text}"
    );
}

#[test]
fn dot_without_history_reports_status() {
    // #86：沒有可重播的變更時狀態列報錯、不動游標、不入歷史。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.undo_depth(), 0);
    assert_eq!(h.state.cursor(), (0, 0));
    let status = h.state.status().unwrap_or_default();
    assert!(status.contains("無可重複"), "status must explain: {status}");
}

#[test]
fn dot_ignored_when_vim_off_and_in_visual() {
    // #86：Vim 關閉時無效；Visual 內忽略且不離開 Visual。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('>'));
    let widened = h.state.col_width(0);
    h.state.set_vim(false);
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.col_width(0), widened, "vim-off dot must be inert");

    use crate::vim::Mode;
    let mut v = Harness::new(80, 20);
    v.press(KeyCode::Char('>'));
    let width = v.state.col_width(0);
    v.press(KeyCode::Char('v'));
    v.press(KeyCode::Char('.'));
    assert_eq!(v.state.mode(), Mode::Visual, "dot must not leave Visual");
    assert_eq!(v.state.col_width(0), width, "dot must not repeat in Visual");
}

#[test]
fn dot_discards_numeric_prefix() {
    // #86：變更不吃數字前綴，`2.` 只重播一次並丟棄待定數字。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('>'));
    let width = h.state.col_width(0);
    h.press(KeyCode::Char('2'));
    assert_eq!(h.state.pending_count(), Some(2));
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.pending_count(), None);
    assert_eq!(h.state.col_width(0), width + 1, "2. must repeat once");
}

#[test]
fn dot_noop_command_keeps_previous_register() {
    // #86：無效命令不覆寫暫存器（空格剪下不推歷史，`.` 仍重播加寬）。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('>'));
    let width = h.state.col_width(0);
    h.press(KeyCode::Char('d'));
    assert_eq!(h.state.undo_depth(), 1, "cutting an empty cell is a no-op");
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.col_width(0), width + 1);
    assert_eq!(h.state.undo_depth(), 2);
}

#[test]
fn dot_after_undo_reapplies_as_new_change() {
    // #86：undo 不清暫存器；`.` 把被復原的變更當新變更再套一次。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('>'));
    let widened = h.state.col_width(0);
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.col_width(0), widened - 1);
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.col_width(0), widened);
    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(h.state.redo_depth(), 0, "new change must clear redo");
}

#[test]
fn dot_repeats_visual_autofit_column_span() {
    // #86：Visual `g=` 的欄數會保留，`.` 以當前欄起算同樣欄數。
    let mut h = Harness::new(80, 20);
    let long = "aaaaaaaaaaaaaaaaaaaa"; // 20 顯示欄
    for col in 0..4 {
        put_cell(&mut h, 0, col, long);
    }
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('l'));
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('='));
    assert_eq!(h.state.col_width(0), 20);
    assert_eq!(h.state.col_width(1), 20);
    h.press(KeyCode::Char('l'));
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.col_width(2), 20);
    assert_eq!(h.state.col_width(3), 20);
    assert_eq!(h.state.undo_depth(), 2);
}

#[test]
fn dot_repeats_normal_cut_at_cursor() {
    // #86：Normal 單格剪下記 1x1 形狀，`.` 剪當前格。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "a");
    put_cell(&mut h, 1, 0, "b");
    h.press(KeyCode::Char('d'));
    assert_eq!(h.state.cell_text(0, 0), "");
    h.press(KeyCode::Char('j'));
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.cell_text(1, 0), "");
    assert_eq!(h.state.undo_depth(), 2);
}

#[test]
fn dot_repeats_paste_at_current_cursor() {
    // #86：`p` 重播在當前格；`y` 不更新暫存器（`.` 不會重播複製）。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "a");
    h.press(KeyCode::Char('y'));
    h.press(KeyCode::Char('j'));
    h.press(KeyCode::Char('p'));
    assert_eq!(h.state.cell_text(1, 0), "a");
    h.press(KeyCode::Char('j'));
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.cell_text(2, 0), "a");
    assert_eq!(h.state.undo_depth(), 2);
}

#[test]
fn dot_replays_visual_fill_size_at_current_cell() {
    // #102：Visual 填 2x2 記錄選取尺寸；移動後 `.` 在新位置重播同尺寸，
    // 公式依新位置重新位移，狀態只有命令自己的訊息。
    let mut h = Harness::new(80, 20);
    clipboard_2x2(&mut h);
    select_rect(&mut h, 4, 3, 5, 4);
    h.press(KeyCode::Char('p'));
    assert_eq!(h.state.status(), Some("已貼上 4 格"));
    assert_eq!(h.state.undo_depth(), 1);

    h.place_cursor(8, 6);
    h.press(KeyCode::Char('.'));

    assert_eq!(h.state.cell_text(8, 6), "1");
    assert_eq!(h.state.cell_text(8, 7), "1");
    assert_eq!(h.state.cell_text(9, 6), "2");
    assert_eq!(h.state.cell_text(9, 7), "2");
    assert_eq!(
        h.state.formula_text(8, 7).unwrap(),
        "=G9",
        "replay must shift the block formula to the new position"
    );
    assert_eq!(h.state.formula_text(9, 7).unwrap(), "=G10");
    assert_eq!(h.state.status(), Some("已貼上 4 格"));
    assert_eq!(h.state.last_undo_label(), Some("貼上 4 格"));
    assert_eq!(h.state.undo_depth(), 2);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor(), (8, 6), "replay must not move the cursor");
    assert!(
        !h.state.status().unwrap_or_default().contains("重複"),
        "replay must not add a repeat message"
    );
}

#[test]
fn dot_replay_size_mismatch_writes_nothing_and_keeps_register() {
    // #102：Visual 填 3x3 記選取尺寸；改 2x2 剪貼簿後 `.` 套用同一尺寸規則 →
    // 不寫入、既有尺寸錯誤、留在 Normal，且失敗不覆寫暫存器。
    let mut h = Harness::new(80, 20);
    for row in 0..3 {
        for col in 0..3 {
            put_cell(&mut h, row, col, &format!("v{row}{col}"));
        }
    }
    select_rect(&mut h, 0, 0, 2, 2);
    h.press(KeyCode::Char('y'));
    select_rect(&mut h, 4, 3, 6, 5);
    h.press(KeyCode::Char('p'));
    assert_eq!(h.state.status(), Some("已貼上 9 格"));
    assert_eq!(h.state.undo_depth(), 1);

    clipboard_2x2(&mut h);
    h.place_cursor(8, 7);
    h.press(KeyCode::Char('.'));

    assert_eq!(
        h.state.status(),
        Some("區域 3x3 與剪貼簿 2x2 不成倍數"),
        "Normal replay has no selection, so the error names the recorded 區域"
    );
    assert_eq!(h.state.mode(), Mode::Normal, "replay stays in Normal");
    assert_eq!(h.state.undo_depth(), 1, "failed replay pushes no history");
    assert_eq!(
        h.state.cursor(),
        (8, 7),
        "failed replay must not move the cursor"
    );
    assert_eq!(h.state.cell_text(8, 7), "", "failed replay writes nothing");
    assert_eq!(h.state.cell_text(9, 8), "");
    assert!(
        !h.state.status().unwrap_or_default().contains("重複"),
        "replay must not add a repeat message"
    );

    // 失敗不覆寫暫存器：換回 3x3 剪貼簿後 `.` 仍以記錄的 3x3 重播。
    for row in 0..3 {
        for col in 0..3 {
            put_cell(&mut h, row, 10 + col, &format!("w{row}{col}"));
        }
    }
    select_rect(&mut h, 0, 10, 2, 12);
    h.press(KeyCode::Char('y'));
    h.place_cursor(12, 6);
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.status(), Some("已貼上 9 格"));
    assert_eq!(h.state.cell_text(12, 6), "w00");
    assert_eq!(h.state.cell_text(14, 8), "w22");
    assert_eq!(h.state.undo_depth(), 2);
}

#[test]
fn dot_replays_recorded_region_with_current_clipboard() {
    // #102：Normal 的 p 記剪貼簿尺寸；改 1x1 剪貼簿後 `.` 仍以記錄的 2x2 區域
    // 填滿，且重播不覆寫暫存器（再按一次 `.` 仍是 2x2）。
    let mut h = Harness::new(80, 20);
    clipboard_2x2(&mut h);
    h.place_cursor(4, 3);
    h.press(KeyCode::Char('p'));
    assert_eq!(h.state.status(), Some("已貼上 4 格"));
    assert_eq!(h.state.undo_depth(), 1);

    put_cell(&mut h, 0, 0, "solo");
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('y'));
    assert_eq!(
        h.state.clipboard().map(|c| (c.rows, c.cols)),
        Some((1, 1)),
        "fixture must switch to a 1x1 clipboard"
    );

    h.place_cursor(8, 6);
    h.press(KeyCode::Char('.'));

    for row in 8..=9 {
        for col in 6..=7 {
            assert_eq!(
                h.state.cell_text(row, col),
                "solo",
                "recorded 2x2 region must be filled by the 1x1 clipboard ({row},{col})"
            );
        }
    }
    assert_eq!(h.state.status(), Some("已貼上 4 格"));
    assert_eq!(h.state.last_undo_label(), Some("貼上 4 格"));
    assert_eq!(h.state.undo_depth(), 2);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor(), (8, 6));
    assert!(
        !h.state.status().unwrap_or_default().contains("重複"),
        "replay must not add a repeat message"
    );

    // 重播路徑不重新記錄：第二次 `.` 仍用記錄的 2x2，不會退化成 1x1。
    h.place_cursor(12, 10);
    h.press(KeyCode::Char('.'));
    for row in 12..=13 {
        for col in 10..=11 {
            assert_eq!(h.state.cell_text(row, col), "solo");
        }
    }
    assert_eq!(h.state.undo_depth(), 3);
    assert_eq!(h.state.status(), Some("已貼上 4 格"));
}

#[test]
fn dot_replay_skips_blocks_whose_origin_is_off_grid() {
    // #100 review（硬性）：Normal 貼 2x2 → 改 1x1 剪貼簿 → 在最後一列／欄按 `.`。
    // 記錄區域的後續塊起點落在 grid 外；整塊跳過，不能讓 `paste_clipboard`
    // 擲回（提交接縫會把整次重播回滾）。狀態 / undo 標籤只算實際落格。
    let mut h = Harness::new(80, 20);
    clipboard_2x2(&mut h);
    h.place_cursor(4, 3);
    h.press(KeyCode::Char('p'));
    assert_eq!(h.state.undo_depth(), 1);

    put_cell(&mut h, 0, 0, "solo");
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('y'));
    assert_eq!(
        h.state.clipboard().map(|c| (c.rows, c.cols)),
        Some((1, 1)),
        "fixture must switch to a 1x1 clipboard"
    );

    let edge = (MAX_ROWS - 1, MAX_COLS - 1);
    h.place_cursor(edge.0, edge.1);
    h.press(KeyCode::Char('.'));

    assert_eq!(h.state.cell_text(edge.0, edge.1), "solo");
    assert_eq!(
        h.state.status(),
        Some("已貼上 1 格"),
        "replay must clip at the grid edge instead of failing"
    );
    assert_eq!(h.state.last_undo_label(), Some("貼上 1 格"));
    assert_eq!(h.state.undo_depth(), 2);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor(), edge);
    assert_eq!(
        h.state.clipboard().map(|c| (c.rows, c.cols)),
        Some((1, 1)),
        "clipped replay must leave the clipboard unchanged"
    );

    // 重播成功不覆寫暫存器：換到空曠處再 `.` 仍以記錄的 2x2 區域填滿。
    h.place_cursor(8, 6);
    h.press(KeyCode::Char('.'));
    for row in 8..=9 {
        for col in 6..=7 {
            assert_eq!(
                h.state.cell_text(row, col),
                "solo",
                "recorded 2x2 region must still replay after the clipped replay"
            );
        }
    }
    assert_eq!(h.state.status(), Some("已貼上 4 格"));
    assert_eq!(h.state.undo_depth(), 3);
}

#[test]
fn empty_cut_keeps_clipboard_for_paste() {
    // #86 review：空剪下是 no-op，不覆寫剪貼簿；之後 `p` 仍貼得出先前複製的內容。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "a");
    h.press(KeyCode::Char('y'));
    h.place_cursor(2, 3);
    h.press(KeyCode::Char('d'));
    assert_eq!(h.state.status(), Some("已剪下 1x1"));
    h.press(KeyCode::Char('p'));
    assert_eq!(h.state.cell_text(2, 3), "a");
}

#[test]
fn dot_repeat_shows_only_the_command_status() {
    // #86：重播不額外加「重複」訊息，狀態列仍是命令自己的訊息。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('>'));
    let widened = h.state.col_width(0);
    h.press(KeyCode::Char('.'));
    let status = h.state.status().unwrap_or_default();
    assert_eq!(status, format!("欄寬 {}", widened + 1));
    assert!(
        !status.contains("重複"),
        "no extra repeat message: {status}"
    );
}

#[test]
fn dot_visual_ignored_keeps_register() {
    // #86：Visual 內 `.` 忽略且不清暫存器；離開 Visual 後仍可重播。
    use crate::vim::Mode;
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('>'));
    let widened = h.state.col_width(0);
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.mode(), Mode::Visual);
    h.press(KeyCode::Esc);
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.col_width(0), widened + 1);
}

#[test]
fn dot_repeats_row_insert_below_at_cursor() {
    // #86：`ro` 重播仍在游標列後插入（側別由 Side 記錄）。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "a");
    put_cell(&mut h, 1, 0, "b");
    h.press(KeyCode::Char('r'));
    h.press(KeyCode::Char('o'));
    assert_eq!(h.state.cell_text(0, 0), "a");
    assert_eq!(h.state.cell_text(1, 0), "");
    assert_eq!(h.state.cell_text(2, 0), "b");
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.cell_text(0, 0), "a");
    assert_eq!(h.state.cell_text(1, 0), "");
    assert_eq!(h.state.cell_text(2, 0), "");
    assert_eq!(h.state.cell_text(3, 0), "b");
    assert_eq!(h.state.undo_depth(), 2);
}
