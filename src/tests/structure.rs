//! 工作表生命週期、列欄結構調整與結構命令。
//!
//! #131 從 `src/tests.rs` 依區域拆出；行為與介面不變。

use crossterm::event::{KeyCode, KeyModifiers};

use crate::model::{Cell as ModelCell, MAX_COLS, MAX_ROWS};
use crate::prefix::PendingKey;

use crate::test_support::*;
use crate::ui::OverlayKind;
use crate::vim::Mode;

// ---- 工作表命令（:sheetnew 等） ----

#[test]
fn colon_sheetnew_adds_named_sheet_and_undoes() {
    // 工作表生命週期走產品入口：命令列輸入，不再只有方法呼叫。
    let mut h = Harness::new(80, 20);
    assert_eq!(h.state.sheet_count(), 1);
    assert!(!type_cmd(&mut h, "sheetnew Data"));
    assert_eq!(h.state.sheet_count(), 2);
    assert_eq!(h.state.sheet_name(1), Some("Data"));
    assert_eq!(h.state.active_sheet(), 1);
    assert_eq!(h.state.status(), Some("工作表 Data"));
    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(h.state.last_undo_label(), Some("新增工作表 Data"));
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.sheet_count(), 1);
    assert_eq!(h.state.sheet_name(0), Some("Sheet1"));
    assert_eq!(h.state.active_sheet(), 0);
}

#[test]
fn colon_sheetnew_takes_rest_of_line_as_name_with_spaces() {
    let mut h = Harness::new(80, 20);
    assert!(!type_cmd(&mut h, "sheetnew   My Sheet  "));
    assert_eq!(h.state.sheet_name(1), Some("My Sheet"));
    assert_eq!(h.state.active_sheet(), 1);
}

#[test]
fn colon_sheetnew_rejects_bad_names_usage_and_overflow_without_mutation() {
    let mut h = Harness::new(80, 20);
    assert!(!type_cmd(&mut h, "sheetnew"));
    assert!(
        h.state
            .status()
            .is_some_and(|s| s.contains("用法：:sheetnew"))
    );
    assert_eq!((h.state.sheet_count(), h.state.undo_depth()), (1, 0));
    assert_eq!(h.state.active_sheet(), 0);
    assert!(!h.state.is_dirty());

    assert!(!type_cmd(&mut h, "sheetnew A:B"));
    assert!(h.state.status().is_some_and(|s| s.contains("非法工作表名")));
    assert_eq!(h.state.sheet_count(), 1);
    assert_eq!(h.state.undo_depth(), 0);
    assert_eq!(h.state.active_sheet(), 0);

    assert!(!type_cmd(&mut h, "sheetnew Data"));
    assert_eq!(h.state.undo_depth(), 1);
    let dirty = h.state.is_dirty();
    assert!(dirty);
    assert!(!type_cmd(&mut h, "sheetnew data"));
    assert!(h.state.status().is_some_and(|s| s.contains("非法工作表名")));
    assert_eq!(h.state.sheet_count(), 2);
    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(h.state.active_sheet(), 1);
    assert_eq!(h.state.is_dirty(), dirty);

    // 補到上限後再新增一張：拒絕且不入棧。
    for i in 3..=crate::model::MAX_SHEETS {
        assert!(!type_cmd(&mut h, &format!("sheetnew S{i}")));
        assert_eq!(h.state.sheet_count(), i);
    }
    let before = h.state.undo_depth();
    assert!(!type_cmd(&mut h, "sheetnew Overflow"));
    assert!(h.state.status().is_some_and(|s| s.contains("超過上限")));
    assert_eq!(h.state.sheet_count(), crate::model::MAX_SHEETS);
    assert_eq!(h.state.undo_depth(), before);
    assert_eq!(h.state.active_sheet(), crate::model::MAX_SHEETS - 1);
}

#[test]
fn colon_sheetrename_uses_one_based_index_and_rewrites_prefixes() {
    let mut h = Harness::new(80, 20);
    assert!(!type_cmd(&mut h, "sheetnew Data"));
    h.stage_cell_in(1, 0, 0, ModelCell::from_input("5"));
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('T'));
    assert_eq!(h.state.active_sheet(), 0);
    put_cell(&mut h, 0, 1, "=Data!A1");
    h.recalc_for_test();
    assert_eq!(h.state.cell_text(0, 1), "5");
    let before = h.state.undo_depth();
    assert!(!type_cmd(&mut h, "sheetrename 2 Nums"));
    assert_eq!(h.state.sheet_name(1), Some("Nums"));
    assert_eq!(h.state.active_sheet(), 0);
    assert_eq!(h.state.formula_text(0, 1), Some("=Nums!A1".to_string()));
    assert_eq!(h.state.cell_text(0, 1), "5");
    assert_eq!(h.state.status(), Some("工作表 Nums"));
    assert_eq!(h.state.undo_depth(), before + 1);
    assert_eq!(h.state.last_undo_label(), Some("改名工作表 Nums"));
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.sheet_name(1), Some("Data"));
    assert_eq!(h.state.formula_text(0, 1), Some("=Data!A1".to_string()));
    assert_eq!(h.state.cell_text(0, 1), "5");
    let depth = h.state.undo_depth();
    assert!(!type_cmd(&mut h, "sheetrename 2 Data"));
    assert_eq!(h.state.sheet_name(1), Some("Data"));
    assert_eq!(h.state.status(), Some("工作表 Data"));
    assert_eq!(
        h.state.undo_depth(),
        depth,
        "same-name rename must not push"
    );
}

#[test]
fn colon_sheetrename_reports_unparseable_formula_kept() {
    let mut h = Harness::new(120, 20);
    assert!(!type_cmd(&mut h, "sheetnew Data"));
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('T'));
    put_cell(&mut h, 0, 0, "=SUMIF(A:A,A1,B:B)");
    assert!(!type_cmd(&mut h, "sheetrename 2 Nums"));
    let msg = h.state.status().unwrap_or_default().to_string();
    assert!(
        msg.contains("工作表 Nums") && msg.contains("未改寫"),
        "status must keep the skipped-formula note, got: {msg}"
    );
    assert_eq!(
        h.state.formula_text(0, 0),
        Some("=SUMIF(A:A,A1,B:B)".to_string())
    );
}

#[test]
fn colon_sheetrename_rejects_usage_bad_index_and_bad_names_without_mutation() {
    let mut h = Harness::new(80, 20);
    assert!(!type_cmd(&mut h, "sheetnew Data"));
    let before = h.state.undo_depth();
    let dirty = h.state.is_dirty();
    assert!(dirty);
    for (cmd, want) in [
        ("sheetrename", "用法：:sheetrename"),
        ("sheetrename 2", "用法：:sheetrename"),
        ("sheetrename x Nums", "必須是數字"),
        ("sheetrename 0 Nums", "工作表 0 不存在"),
        ("sheetrename 9 Nums", "工作表 9 不存在"),
        ("sheetrename 2 A:B", "非法工作表名"),
        ("sheetrename 2 Sheet1", "非法工作表名"),
    ] {
        assert!(!type_cmd(&mut h, cmd));
        let msg = h.state.status().unwrap_or_default().to_string();
        assert!(msg.contains(want), "{cmd} must report {want}, got: {msg}");
        assert_eq!(h.state.sheet_count(), 2);
        assert_eq!(h.state.sheet_name(1), Some("Data"));
        assert_eq!(h.state.active_sheet(), 1);
        assert_eq!(h.state.undo_depth(), before);
        assert_eq!(h.state.is_dirty(), dirty);
    }
}

#[test]
fn colon_sheetdelete_uses_one_based_index_and_undoes() {
    let mut h = Harness::new(80, 20);
    assert!(!type_cmd(&mut h, "sheetnew B"));
    assert!(!type_cmd(&mut h, "sheetnew C"));
    assert_eq!(h.state.active_sheet(), 2);
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('T'));
    assert_eq!(h.state.active_sheet(), 1);
    let before = h.state.undo_depth();
    assert!(!type_cmd(&mut h, "sheetdelete 1"));
    assert_eq!(h.state.sheet_count(), 2);
    assert_eq!(h.state.sheet_name(0), Some("B"));
    assert_eq!(h.state.sheet_name(1), Some("C"));
    assert_eq!(h.state.active_sheet(), 0);
    assert_eq!(h.state.undo_depth(), before + 1);
    assert_eq!(h.state.last_undo_label(), Some("刪除工作表 1"));
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.sheet_count(), 3);
    assert_eq!(h.state.sheet_name(0), Some("Sheet1"));
    assert_eq!(h.state.active_sheet(), 1);
}

#[test]
fn colon_sheetdelete_cross_sheet_ref_becomes_ref_error_and_undo_restores() {
    let mut h = Harness::new(80, 20);
    assert!(!type_cmd(&mut h, "sheetnew Data"));
    h.stage_cell_in(1, 0, 0, ModelCell::from_input("5"));
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('T'));
    put_cell(&mut h, 0, 1, "=Data!A1");
    h.recalc_for_test();
    assert_eq!(h.state.cell_text(0, 1), "5");
    assert!(!type_cmd(&mut h, "sheetdelete 2"));
    assert_eq!(h.state.sheet_count(), 1);
    assert_eq!(h.state.active_sheet(), 0);
    assert_eq!(h.state.cell_text(0, 1), "#REF!");
    assert_eq!(h.state.undo_depth(), 2);
    assert_eq!(h.state.last_undo_label(), Some("刪除工作表 2"));
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.sheet_count(), 2);
    assert_eq!(h.state.sheet_name(1), Some("Data"));
    assert_eq!(h.state.active_sheet(), 0);
    assert_eq!(h.state.cell_text(0, 1), "5");
    assert_eq!(h.state.formula_text(0, 1), Some("=Data!A1".to_string()));
}

#[test]
fn colon_sheetdelete_active_middle_slides_in_and_undoes() {
    let mut h = Harness::new(80, 20);
    assert!(!type_cmd(&mut h, "sheetnew B"));
    assert!(!type_cmd(&mut h, "sheetnew C"));
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('T'));
    assert_eq!(h.state.active_sheet(), 1);
    assert!(!type_cmd(&mut h, "sheetdelete 2"));
    assert_eq!(h.state.sheet_count(), 2);
    assert_eq!(h.state.sheet_name(0), Some("Sheet1"));
    assert_eq!(h.state.sheet_name(1), Some("C"));
    assert_eq!(
        h.state.active_sheet(),
        1,
        "next sheet must slide into the same index"
    );
    assert_eq!(h.state.last_undo_label(), Some("刪除工作表 2"));
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.sheet_name(1), Some("B"));
    assert_eq!(h.state.active_sheet(), 1);
}

#[test]
fn colon_sheetdelete_active_last_clamps_and_undoes() {
    let mut h = Harness::new(80, 20);
    assert!(!type_cmd(&mut h, "sheetnew Data"));
    assert_eq!(h.state.active_sheet(), 1);
    assert!(!type_cmd(&mut h, "sheetdelete 2"));
    assert_eq!(h.state.sheet_count(), 1);
    assert_eq!(h.state.active_sheet(), 0);
    assert_eq!(h.state.last_undo_label(), Some("刪除工作表 2"));
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.sheet_count(), 2);
    assert_eq!(h.state.sheet_name(1), Some("Data"));
    assert_eq!(h.state.active_sheet(), 1);
}

#[test]
fn colon_sheetdelete_rejects_last_sheet_and_bad_arguments_without_mutation() {
    let mut h = Harness::new(80, 20);
    assert!(!type_cmd(&mut h, "sheetdelete 1"));
    assert!(
        h.state
            .status()
            .is_some_and(|s| s.contains("不可刪除最後一個工作表"))
    );
    assert_eq!(h.state.sheet_count(), 1);
    assert_eq!(h.state.undo_depth(), 0);
    assert!(!h.state.is_dirty());

    for (cmd, want) in [
        ("sheetdelete", "用法：:sheetdelete"),
        ("sheetdelete 0", "工作表 0 不存在"),
        ("sheetdelete 2", "工作表 2 不存在"),
        ("sheetdelete x", "必須是數字"),
        ("sheetdelete 1 extra", "用法：:sheetdelete"),
    ] {
        assert!(!type_cmd(&mut h, cmd));
        let msg = h.state.status().unwrap_or_default().to_string();
        assert!(msg.contains(want), "{cmd} must report {want}, got: {msg}");
        assert_eq!(h.state.sheet_count(), 1);
        assert_eq!(h.state.undo_depth(), 0);
        assert_eq!(h.state.active_sheet(), 0);
        assert!(!h.state.is_dirty());
    }

    assert!(!type_cmd(&mut h, "sheetnew B"));
    assert!(!type_cmd(&mut h, "sheetnew C"));
    let before = h.state.undo_depth();
    assert!(!type_cmd(&mut h, "sheetdelete 4"));
    assert!(
        h.state
            .status()
            .is_some_and(|s| s.contains("工作表 4 不存在"))
    );
    assert_eq!(h.state.sheet_count(), 3);
    assert_eq!(h.state.undo_depth(), before);
    assert_eq!(h.state.active_sheet(), 2);
}

#[test]
fn syntax_errors_precede_sheet_existence_checks() {
    // ADR-0065 §行為變更：序號的「不是數字」（語法）先於「不存在」（活頁簿
    // 事實）。舊版逐 token 先驗存在性，雙重錯誤輸入的訊息因此不同；這裡釘住
    // 新次序，免得以後當成回歸又改回去。
    let mut h = Harness::new(80, 20);
    assert!(!type_cmd(&mut h, "sheetdelete 2 extra"));
    assert_eq!(h.state.status(), Some("用法：:sheetdelete <索引>"));
    assert!(!type_cmd(&mut h, "sheetmove 9 x"));
    assert_eq!(h.state.status(), Some("工作表編號必須是數字：x"));
}

#[test]
fn colon_sheetmove_uses_one_based_positions_and_carries_active() {
    let mut h = Harness::new(80, 20);
    assert!(!type_cmd(&mut h, "sheetnew B"));
    assert!(!type_cmd(&mut h, "sheetnew C"));
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('T'));
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('T'));
    assert_eq!(h.state.active_sheet(), 0);
    let before = h.state.undo_depth();
    assert!(!type_cmd(&mut h, "sheetmove 1 3"));
    assert_eq!(h.state.sheet_name(0), Some("B"));
    assert_eq!(h.state.sheet_name(1), Some("C"));
    assert_eq!(h.state.sheet_name(2), Some("Sheet1"));
    assert_eq!(h.state.active_sheet(), 2);
    assert_eq!(h.state.status(), Some("工作表 1->3"));
    assert_eq!(h.state.undo_depth(), before + 1);
    assert_eq!(h.state.last_undo_label(), Some("移動工作表 1->3"));
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.sheet_name(0), Some("Sheet1"));
    assert_eq!(h.state.sheet_name(1), Some("B"));
    assert_eq!(h.state.sheet_name(2), Some("C"));
    assert_eq!(h.state.active_sheet(), 0);
}

#[test]
fn colon_sheetmove_noop_and_bad_arguments_leave_history_unchanged() {
    let mut h = Harness::new(80, 20);
    assert!(!type_cmd(&mut h, "sheetnew B"));
    assert!(!type_cmd(&mut h, "sheetnew C"));
    let before = h.state.undo_depth();
    let dirty = h.state.is_dirty();
    assert!(!type_cmd(&mut h, "sheetmove 2 2"));
    assert_eq!(h.state.undo_depth(), before);
    assert_eq!(h.state.sheet_name(0), Some("Sheet1"));
    assert_eq!(h.state.sheet_name(1), Some("B"));
    assert_eq!(h.state.sheet_name(2), Some("C"));
    assert_eq!(h.state.is_dirty(), dirty);

    for (cmd, want) in [
        ("sheetmove", "用法：:sheetmove"),
        ("sheetmove 1", "用法：:sheetmove"),
        ("sheetmove 1 2 extra", "用法：:sheetmove"),
        ("sheetmove x 1", "必須是數字"),
        ("sheetmove 1 x", "必須是數字"),
        ("sheetmove 0 1", "工作表 0 不存在"),
        ("sheetmove 1 4", "工作表 4 不存在"),
    ] {
        assert!(!type_cmd(&mut h, cmd));
        let msg = h.state.status().unwrap_or_default().to_string();
        assert!(msg.contains(want), "{cmd} must report {want}, got: {msg}");
        assert_eq!(h.state.sheet_count(), 3);
        assert_eq!(h.state.sheet_name(0), Some("Sheet1"));
        assert_eq!(h.state.sheet_name(1), Some("B"));
        assert_eq!(h.state.sheet_name(2), Some("C"));
        assert_eq!(h.state.active_sheet(), 2);
        assert_eq!(h.state.undo_depth(), before);
        assert_eq!(h.state.is_dirty(), dirty);
    }
}

#[test]
fn colon_sheet_commands_appear_in_help_overlay() {
    // #80／#199：工作表命令在 `:help` 開的一覽裡，`?` 也顯示同一份目錄。
    let mut h = Harness::help_overlay();
    assert!(!type_cmd(&mut h, "help"));
    assert_eq!(h.state.overlay().kind(), Some(OverlayKind::Help));
    assert_eq!(h.state.status(), None);
    h.render();
    let text = compact(&h.buffer_text());
    for want in [":sheetnew", ":sheetrename", ":sheetdelete", ":sheetmove"] {
        assert!(
            text.contains(&compact(want)),
            "overlay must list {want}:\n{text}"
        );
    }
    for want in ["<名稱>", "<索引>", "<起點>", "<終點>"] {
        assert!(
            text.contains(want),
            "overlay must show argument syntax {want}:\n{text}"
        );
    }
}
// ---- 插入／刪除列與欄 ----

#[test]
fn row_insert_delete_keeps_addresses_coherent() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "R1");
    put_cell(&mut h, 1, 0, "R2");
    put_cell(&mut h, 2, 0, "=A1");
    // `ri` 在第 2 列前插入（游標先到 (1,0)）。
    h.place_cursor(1, h.state.cursor().1);
    h.press(KeyCode::Char('r'));
    assert_eq!(h.state.pending_key(), Some(PendingKey::R));
    h.press(KeyCode::Char('i'));
    assert_ne!(h.state.pending_key(), Some(PendingKey::R));
    assert_eq!(h.state.cell_text(0, 0), "R1");
    assert_eq!(h.state.cell_text(1, 0), "");
    assert_eq!(h.state.cell_text(2, 0), "R2");
    // 公式 =A1 在插入後應為 =A1？原 (2,0)=A1 參照 (0,0)，插入點 1 在參照後？
    // 原 A3(=A1)：參照列 0 < 插入點 1 不移，格本身 2→3，故 (3,0) 仍 =A1。
    assert_eq!(h.state.formula_text(3, 0).unwrap(), "=A1");
    // `rd` 刪剛插入的空列，位址回連貫。
    h.place_cursor(1, h.state.cursor().1);
    h.press(KeyCode::Char('r'));
    h.press(KeyCode::Char('d'));
    assert_eq!(h.state.cell_text(1, 0), "R2");
    assert_eq!(h.state.mode(), crate::vim::Mode::Normal);
    assert_eq!(h.state.selection().anchor, None);
}

#[test]
fn col_insert_delete_and_resize_via_keys() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "C1");
    put_cell(&mut h, 0, 1, "C2");
    // `ci` 在第 2 欄前插入。
    h.place_cursor(h.state.cursor().0, 1);
    h.press(KeyCode::Char('c'));
    assert_eq!(h.state.pending_key(), Some(PendingKey::C));
    h.press(KeyCode::Char('i'));
    assert_eq!(h.state.cell_text(0, 0), "C1");
    assert_eq!(h.state.cell_text(0, 1), "");
    assert_eq!(h.state.cell_text(0, 2), "C2");
    // `cd` 刪空欄回連貫。
    h.place_cursor(h.state.cursor().0, 1);
    h.press(KeyCode::Char('c'));
    h.press(KeyCode::Char('d'));
    assert_eq!(h.state.cell_text(0, 1), "C2");
    // 調寬高：`>`/`<`/`+`/`-`。
    let w0 = h.state.col_width(1);
    h.place_cursor(h.state.cursor().0, 1);
    h.press(KeyCode::Char('>'));
    assert_eq!(h.state.col_width(1), w0 + 1);
    h.press(KeyCode::Char('<'));
    assert_eq!(h.state.col_width(1), w0);
    let h0 = h.state.row_height(0);
    h.place_cursor(0, h.state.cursor().1);
    h.press(KeyCode::Char('+'));
    assert_eq!(h.state.row_height(0), h0 + 1);
    h.press(KeyCode::Char('-'));
    assert_eq!(h.state.row_height(0), h0);
    // 連續操作無殘留。
    assert_eq!(h.state.mode(), crate::vim::Mode::Normal);
    assert_eq!(h.state.selection().anchor, None);
    assert_eq!(h.state.pending_key(), None);
}

// ---- 多表操作與模式殘留 ----

#[test]
fn multiple_ops_leave_no_anchor_or_mode_residue() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "a");
    // v→y→移→p→d→p 連續。
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('y'));
    assert_eq!(h.state.selection().anchor, None);
    h.press(KeyCode::Char('l'));
    h.press(KeyCode::Char('p'));
    assert_eq!(h.state.selection().anchor, None);
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('l'));
    h.press(KeyCode::Char('d'));
    assert_eq!(h.state.selection().anchor, None);
    h.press(KeyCode::Char('p'));
    assert_eq!(h.state.mode(), crate::vim::Mode::Normal);
    assert_eq!(h.state.selection().anchor, None);
    assert_eq!(h.state.pending_key(), None);
    // r 前綴被他鍵取消不殘留。
    h.press(KeyCode::Char('r'));
    assert_eq!(h.state.pending_key(), Some(PendingKey::R));
    h.press(KeyCode::Char('j'));
    assert_ne!(h.state.pending_key(), Some(PendingKey::R));
    assert_eq!(h.state.cursor().0, 1);
}

#[test]
fn row_col_insert_below_right_via_ro_co() {
    // `ro` 下插、`co` 右插（與 `ri`/`ci` 對稱，補驗收）。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "R1");
    put_cell(&mut h, 1, 0, "R2");
    h.place_cursor(0, h.state.cursor().1);
    h.press(KeyCode::Char('r'));
    h.press(KeyCode::Char('o'));
    assert_eq!(h.state.cell_text(0, 0), "R1");
    assert_eq!(h.state.cell_text(1, 0), "");
    assert_eq!(h.state.cell_text(2, 0), "R2");
    put_cell(&mut h, 0, 0, "C1");
    // 清表重測欄：回到單列情境。
    let mut h2 = Harness::new(80, 20);
    put_cell(&mut h2, 0, 0, "C1");
    put_cell(&mut h2, 0, 1, "C2");
    h2.place_cursor(h2.state.cursor().0, 0);
    h2.press(KeyCode::Char('c'));
    h2.press(KeyCode::Char('o'));
    assert_eq!(h2.state.cell_text(0, 0), "C1");
    assert_eq!(h2.state.cell_text(0, 1), "");
    assert_eq!(h2.state.cell_text(0, 2), "C2");
    assert_eq!(h2.state.mode(), crate::vim::Mode::Normal);
    assert_eq!(h2.state.selection().anchor, None);
}

#[test]
fn visual_motions_beyond_hjkl_expand_and_vim_off_blocks_visual() {
    // Visual 下 gg/G/0/$ 亦展開（hjkl 外）。
    let mut h = Harness::new(80, 20);
    h.place_cursor(5, 5);
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('g'));
    assert_eq!(h.state.cursor(), (0, 5));
    assert_eq!(h.state.selection_footprint().bounds(), (0, 5, 5, 5));
    h.press(KeyCode::Esc);
    // vim 關閉時 v 不進 Visual。
    h.state.set_vim(false);
    h.press(KeyCode::Char('v'));
    assert_eq!(h.state.mode(), crate::vim::Mode::Normal);
    assert_eq!(h.state.selection().anchor, None);
}

#[test]
fn sheets_e2e_create_rename_switch_cross_formula() {
    // #16 主驗收：建表→改名→切表→跨表公式求值端到端。
    use crate::model::Cell;
    let mut h = Harness::new(80, 20);
    assert_eq!(h.state.sheet_count(), 1);
    // 建表 Data 並切過去。
    h.state.add_sheet("Data");
    assert_eq!(h.state.sheet_count(), 2);
    assert_eq!(h.state.active_sheet(), 1);
    h.stage_cell_in(1, 0, 0, Cell::from_input("10"));
    // 改名 Data→Nums（跨表前綴跟著改）。
    h.state.rename_sheet(1, "Nums");
    assert_eq!(h.state.sheet_name(1), Some("Nums"));
    // 切回首表，跨表公式求值。
    h.state.switch_to_sheet(0);
    assert_eq!(h.state.active_sheet(), 0);
    h.stage_cell(0, 1, Cell::from_input("=Nums!A1*2"));
    let n = h.recalc_for_test();
    assert!(n >= 1, "cross-sheet must eval, got {n}");
    assert_eq!(h.state.cell_text(0, 1), "20");
    // `gt` 下一表（含切表狀態可見）。
    h.press(KeyCode::Char('g'));
    assert_eq!(h.state.pending_key(), Some(PendingKey::G));
    h.press(KeyCode::Char('t'));
    assert_eq!(h.state.active_sheet(), 1);
    assert_ne!(h.state.pending_key(), Some(PendingKey::G));
    h.render();
    let text = h.buffer_text();
    assert!(
        text.contains("Nums"),
        "buffer must show sheet Nums:\n{text}"
    );
    assert!(
        text.contains("[1/2]") || text.contains("2/2") || text.contains("Nums!"),
        "buffer must show sheet position:\n{text}"
    );
    // `gT` 上一表回首表。
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('T'));
    assert_eq!(h.state.active_sheet(), 0);
    h.render();
    let text2 = h.buffer_text();
    assert!(
        text2.contains("Sheet1"),
        "buffer must show Sheet1:\n{text2}"
    );
    assert!(
        text2.contains("20"),
        "grid must show cross value 20:\n{text2}"
    );
}

#[test]
fn gt_g_t_wrap_and_vim_off_and_visual_exit() {
    let mut h = Harness::new(80, 20);
    h.state.add_sheet("B");
    h.state.add_sheet("C");
    assert_eq!(h.state.sheet_count(), 3);
    h.state.switch_to_sheet(2);
    // 末表 `gt` 環繞到首表。
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('t'));
    assert_eq!(h.state.active_sheet(), 0);
    // 首表 `gT` 環繞到末表。
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('T'));
    assert_eq!(h.state.active_sheet(), 2);
    // Visual 中切表退 Visual 回 Normal。
    h.press(KeyCode::Char('v'));
    assert_eq!(h.state.mode(), crate::vim::Mode::Visual);
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('t'));
    assert_eq!(h.state.active_sheet(), 0);
    assert_eq!(h.state.mode(), crate::vim::Mode::Normal);
    assert_eq!(h.state.selection().anchor, None);
    // vim 關閉時 `g` 不進前綴，`gt` 不切表。
    h.state.set_vim(false);
    h.state.switch_to_sheet(0);
    h.press(KeyCode::Char('g'));
    assert_ne!(h.state.pending_key(), Some(PendingKey::G));
    h.press(KeyCode::Char('t'));
    assert_eq!(h.state.active_sheet(), 0);
}

// ---- 工作表限制與移動 ----

#[test]
fn sheet_name_violations_report_via_status() {
    let mut h = Harness::new(80, 20);
    h.state.add_sheet("Data");
    // 空名 / 禁字元 / 重名大小寫不同皆拒絕並報錯。
    h.state.add_sheet("");
    assert!(h.state.status().is_some_and(|s| s.contains("非法")));
    assert_eq!(h.state.sheet_count(), 2);
    h.state.add_sheet("A:B");
    assert!(h.state.status().is_some_and(|s| s.contains("非法")));
    h.state.add_sheet("data");
    assert!(h.state.status().is_some_and(|s| s.contains("非法")));
    h.state.rename_sheet(0, "");
    assert!(h.state.status().is_some_and(|s| s.contains("非法")));
    assert_eq!(h.state.sheet_name(0), Some("Sheet1"));
    h.state.rename_sheet(0, "x/y");
    assert!(h.state.status().is_some_and(|s| s.contains("非法")));
    h.state.rename_sheet(0, "DATA");
    assert!(h.state.status().is_some_and(|s| s.contains("非法")));
    // 越界切表報錯不切。
    h.state.switch_to_sheet(9);
    assert_eq!(h.state.active_sheet(), 1);
    assert!(h.state.status().is_some_and(|s| s.contains("不存在")));
}

#[test]
fn sheet_limit_and_delete_ref_to_error_without_panic() {
    use crate::model::{Cell, MAX_SHEETS};
    let mut h = Harness::new(80, 20);
    for i in 2..=MAX_SHEETS {
        h.state.add_sheet(format!("S{i}"));
    }
    assert_eq!(h.state.sheet_count(), MAX_SHEETS);
    h.state.add_sheet("Overflow");
    assert!(
        h.state
            .status()
            .is_some_and(|s| s.contains("超過上限") || s.contains("32"))
    );
    assert_eq!(h.state.sheet_count(), MAX_SHEETS);
    // 跨表參照後刪表轉 `#REF!` 不 panic（含重繪）。
    let mut h2 = Harness::new(80, 20);
    h2.state.add_sheet("Data");
    h2.stage_cell_in(1, 0, 0, Cell::from_input("5"));
    h2.state.switch_to_sheet(0);
    h2.stage_cell(0, 1, Cell::from_input("=Data!A1"));
    h2.recalc_for_test();
    assert_eq!(h2.state.cell_text(0, 1), "5");
    h2.state.delete_sheet(1);
    assert_eq!(h2.state.sheet_count(), 1);
    assert_eq!(h2.state.active_sheet(), 0);
    assert_eq!(h2.state.cell_text(0, 1), "#REF!");
    h2.render();
    let text = h2.buffer_text();
    assert!(
        text.contains("#REF!"),
        "deleted ref must render #REF!:\n{text}"
    );
    // 末表不可刪。
    h2.state.delete_sheet(0);
    assert_eq!(h2.state.sheet_count(), 1);
    assert!(
        h2.state
            .status()
            .is_some_and(|s| s.contains("最後") || s.contains("不可"))
    );
    h2.render();
}

#[test]
fn move_sheet_remaps_active_and_keeps_values() {
    use crate::model::Cell;
    let mut h = Harness::new(80, 20);
    h.state.add_sheet("B");
    h.state.add_sheet("C");
    h.stage_cell_in(0, 0, 0, Cell::from_input("a"));
    h.stage_cell_in(1, 0, 0, Cell::from_input("b"));
    h.stage_cell_in(2, 0, 0, Cell::from_input("c"));
    h.state.switch_to_sheet(0);
    h.state.move_sheet(0, 2);
    assert_eq!(h.state.sheet_name(0), Some("B"));
    assert_eq!(h.state.sheet_name(1), Some("C"));
    assert_eq!(h.state.sheet_name(2), Some("Sheet1"));
    // 作用中跟著被搬的表走（0→2）。
    assert_eq!(h.state.active_sheet(), 2);
    assert_eq!(
        h.state.value_in(2, 0, 0).expect("moved cell").to_string(),
        "a"
    );
    // 越界重排報錯。
    h.state.move_sheet(0, 9);
    assert!(h.state.status().is_some_and(|s| !s.is_empty()));
    h.render();
}

// ---- 結構性操作與復原 ----

#[test]
fn structural_and_formula_undo_keep_addresses_coherent() {
    // 結構操作（增刪列欄/表）與公式變更皆可 undo 不錯位。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "1");
    put_cell(&mut h, 0, 1, "=A1+1");
    h.recalc_for_test();
    assert_eq!(h.state.cell_text(0, 1), "2");
    // setup 直接寫簿與 recalc，不入棧；公式變更即為第一步，無須清歷史。
    // 公式源變更：A1 1→10，B1 2→11。
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('a'));
    h.press(KeyCode::Char('0'));
    h.press(KeyCode::Esc);
    assert_eq!(h.state.cell_text(0, 0), "10");
    assert_eq!(h.state.cell_text(0, 1), "11");
    // undo：兩格同回，不錯位。
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.cell_text(0, 0), "1");
    assert_eq!(h.state.cell_text(0, 1), "2");
    h.press_with_mods(KeyCode::Char('r'), KeyModifiers::CONTROL);
    assert_eq!(h.state.cell_text(0, 1), "11");
    // 列插入 undo：上方插入使公式跟著移，undo 不錯位回來。
    // `ri` 在第 1 列前插入（游標先到 (0,0)）。
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('r'));
    h.press(KeyCode::Char('i'));
    // 插入後：舊 A1(10)→A2，舊 B1(=A1+1)→B2(=A2+1)=11。
    assert_eq!(h.state.cell_text(0, 0), "");
    assert_eq!(h.state.cell_text(1, 0), "10");
    assert_eq!(h.state.cell_text(1, 1), "11");
    assert_eq!(h.state.formula_text(1, 1).unwrap(), "=A2+1");
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.cell_text(0, 0), "10");
    assert_eq!(h.state.cell_text(0, 1), "11");
    assert_eq!(h.state.formula_text(0, 1).unwrap(), "=A1+1");
    // 欄刪除 undo。
    h.place_cursor(h.state.cursor().0, 1);
    h.press(KeyCode::Char('c'));
    h.press(KeyCode::Char('d'));
    assert_eq!(h.state.cell_text(0, 1), "");
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.cell_text(0, 1), "11");
    // 加表 undo：表數回來。
    let n0 = h.state.sheet_count();
    h.state.add_sheet("Tmp");
    assert_eq!(h.state.sheet_count(), n0 + 1);
    h.state.undo();
    assert_eq!(h.state.sheet_count(), n0);
    h.state.redo();
    assert_eq!(h.state.sheet_count(), n0 + 1);
    // 改名 undo：名與跨表公式同回。
    h.stage_cell_in(0, 2, 0, crate::model::Cell::from_input("=Tmp!A1"));
    h.recalc_for_test();
    // 改名提交疊在既有歷史之上；undo 取最新一筆（LIFO），無須清歷史。
    h.state.rename_sheet(n0, "Renamed");
    assert_eq!(h.state.sheet_name(n0), Some("Renamed"));
    assert_eq!(
        h.state
            .cell_in(0, 2, 0)
            .expect("sheet A3 exists")
            .formula
            .unwrap()
            .as_str(),
        "=Renamed!A1"
    );
    h.state.undo();
    assert_eq!(h.state.sheet_name(n0), Some("Tmp"));
    assert_eq!(
        h.state
            .cell_in(0, 2, 0)
            .expect("sheet A3 exists")
            .formula
            .unwrap()
            .as_str(),
        "=Tmp!A1",
        "undo 須把名稱與改寫後的跨表前綴一起還原"
    );
    // 刪表 undo：表與值同回。
    h.state.delete_sheet(n0);
    assert_eq!(h.state.sheet_count(), n0);
    h.state.undo();
    assert_eq!(h.state.sheet_count(), n0 + 1);
    assert_eq!(h.state.sheet_name(n0), Some("Tmp"));
    // 剪下/貼上 undo。
    h.state.switch_to_sheet(0);
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('d'));
    assert_eq!(h.state.cell_text(0, 0), "");
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.cell_text(0, 0), "10");
}

// ---- 結構性命令（六個） ----

#[test]
fn six_structural_commands_move_cells_and_keep_status() {
    // 列：A 在第 2 列、B 在第 4 列；游標第 2 列。
    for (key, status, a_row, b_row, cursor) in [
        ('i', "已插入一列", Some(2), 4, 2),
        ('o', "已插入一列", Some(1), 4, 1),
        ('d', "已刪除一列", None, 2, 1),
    ] {
        let mut h = Harness::new(80, 20);
        put_cell(&mut h, 1, 0, "A");
        put_cell(&mut h, 3, 0, "B");
        h.place_cursor(1, h.state.cursor().1);
        h.press(KeyCode::Char('r'));
        h.press(KeyCode::Char(key));
        assert_eq!(h.state.status(), Some(status), "r{key}");
        match a_row {
            Some(row) => assert_eq!(h.state.cell_text(row, 0), "A", "r{key} 的 A"),
            None => assert_eq!(h.state.cell_text(1, 0), "", "r{key} 刪除 A"),
        }
        assert_eq!(h.state.cell_text(b_row, 0), "B", "r{key} 的 B");
        assert_eq!(h.state.cursor().0, cursor, "r{key} 的游標");
        assert_eq!(h.state.mode(), Mode::Normal);
        assert!(h.state.is_dirty());
        assert_eq!(h.state.undo_depth(), 1, "r{key} 入棧一步");
    }
    // 欄：A 在第 2 欄、B 在第 4 欄；游標第 2 欄。
    for (key, status, a_col, b_col, cursor) in [
        ('i', "已插入一欄", Some(2), 4, 2),
        ('o', "已插入一欄", Some(1), 4, 1),
        ('d', "已刪除一欄", None, 2, 1),
    ] {
        let mut h = Harness::new(80, 20);
        put_cell(&mut h, 0, 1, "A");
        put_cell(&mut h, 0, 3, "B");
        h.place_cursor(h.state.cursor().0, 1);
        h.press(KeyCode::Char('c'));
        h.press(KeyCode::Char(key));
        assert_eq!(h.state.status(), Some(status), "c{key}");
        match a_col {
            Some(col) => assert_eq!(h.state.cell_text(0, col), "A", "c{key} 的 A"),
            None => assert_eq!(h.state.cell_text(0, 1), "", "c{key} 刪除 A"),
        }
        assert_eq!(h.state.cell_text(0, b_col), "B", "c{key} 的 B");
        assert_eq!(h.state.cursor().1, cursor, "c{key} 的游標");
        assert_eq!(h.state.mode(), Mode::Normal);
    }
}

#[test]
fn structural_change_recalcs_cross_sheet_value_and_undo_restores() {
    // 跨表快取值：Data 刪列後 Sheet1 的 SUM 範圍收縮並重算。
    let mut h = Harness::new(80, 20);
    h.state.add_sheet("Data");
    h.state.switch_to_sheet(0);
    h.stage_cell_in(1, 0, 0, ModelCell::from_input("7"));
    h.stage_cell_in(1, 1, 0, ModelCell::from_input("20"));
    put_cell(&mut h, 0, 0, "=SUM(Data!A1:A2)");
    h.recalc_for_test();
    assert_eq!(h.state.cell_text(0, 0), "27");

    h.state.switch_to_sheet(1);
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('r'));
    h.press(KeyCode::Char('d'));
    assert_eq!(h.state.status(), Some("已刪除一列"));
    let f = h.state.cell_in(0, 0, 0).expect("sheet A1 exists");
    assert_eq!(f.formula.unwrap().as_str(), "=SUM(Data!A1:A1)");
    assert_eq!(f.value, crate::model::Value::Number(20.0));
    assert_eq!(
        h.state.value_in(1, 0, 0),
        Some(crate::model::Value::Number(20.0))
    );

    // undo：文字、快取值與游標一起回來。
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.active_sheet(), 1);
    assert_eq!(h.state.cursor(), (0, 0));
    let back = h.state.cell_in(0, 0, 0).expect("sheet A1 exists");
    assert_eq!(back.formula.unwrap().as_str(), "=SUM(Data!A1:A2)");
    assert_eq!(back.value, crate::model::Value::Number(27.0));
    assert_eq!(
        h.state.value_in(1, 0, 0),
        Some(crate::model::Value::Number(7.0))
    );
}

#[test]
fn structural_shift_moves_cursor_and_anchor_and_clamps_overflow() {
    let mut h = Harness::new(80, 20);
    // 被搬動的格讓插入成為真變更（空白表插入是 no-op）。
    put_cell(&mut h, 3, 0, "x");
    // 錨點只存在於 Visual；以可達的按鍵鋪排後再叫結構命令。
    // 結構命令一律退出 Visual 並清錨點，因此「映射後的錨點」不可觀察；
    // 這裡釘住游標映射、模式與選取收尾（見 #76 的覆蓋取捨）。
    h.place_cursor(2, 1);
    h.press(KeyCode::Char('v'));
    assert_eq!(h.state.selection().anchor, Some((2, 1)));
    h.place_cursor(3, 1);
    h.state.insert_row_at(2);
    assert_eq!(h.state.cursor(), (4, 1));
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(
        h.state.selection().anchor,
        None,
        "結構命令後退出 Visual，錨點清除"
    );

    // 刪除命中游標：留在原位；Visual 收尾同樣清錨點。
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('v'));
    h.place_cursor(3, 1);
    h.state.delete_row_at(3);
    assert_eq!(h.state.cursor(), (3, 1));
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.selection().anchor, None);

    // 插入導致游標越界：夾取回 grid 末列。
    h.place_cursor(MAX_ROWS - 1, 1);
    h.state.insert_row_at(MAX_ROWS - 1);
    assert_eq!(h.state.cursor().0, MAX_ROWS - 1);

    // Visual 收尾行為不變：退出並清錨點。
    let mut v = Harness::new(80, 20);
    put_cell(&mut v, 1, 0, "x");
    v.press(KeyCode::Char('v'));
    v.press(KeyCode::Char('l'));
    v.press(KeyCode::Char('j'));
    v.press(KeyCode::Char('r'));
    v.press(KeyCode::Char('i'));
    assert_eq!(v.state.mode(), Mode::Normal);
    assert_eq!(v.state.selection().anchor, None);
    assert_eq!(v.state.cursor(), (2, 1));
}

#[test]
fn refused_structural_insert_leaves_workbook_untouched() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, MAX_ROWS - 1, 0, "last");
    put_cell(&mut h, 0, 1, "=A5+1");
    let before = h.state.workbook_snapshot();
    h.place_cursor(0, h.state.cursor().1);
    h.press(KeyCode::Char('r'));
    h.press(KeyCode::Char('i'));
    assert_eq!(
        h.state.workbook_snapshot(),
        before,
        "被拒絕的插入不得改寫或重算"
    );
    assert!(
        h.state.status().is_some_and(|s| s.contains("超出範圍")),
        "狀態列須報超界，實得 {:?}",
        h.state.status()
    );
    assert!(h.state.undo_depth() == 0);

    // 欄鏡射。
    let mut c = Harness::new(80, 20);
    c.stage_cell(0, MAX_COLS - 1, ModelCell::from_input("last"));
    let before = c.state.workbook_snapshot();
    c.press(KeyCode::Char('c'));
    c.press(KeyCode::Char('i'));
    assert_eq!(c.state.workbook_snapshot(), before);
}

#[test]
fn structural_skipped_formula_warns_on_status_and_neighbours_shift() {
    let mut h = Harness::new(120, 20);
    put_cell(&mut h, 0, 0, "=SUMIF(A:A,A1,B:B)");
    put_cell(&mut h, 0, 1, "=A5+1");
    put_cell(&mut h, 4, 0, "1");
    h.place_cursor(2, h.state.cursor().1);
    h.press(KeyCode::Char('r'));
    h.press(KeyCode::Char('i'));
    let msg = h.state.status().unwrap_or_default().to_string();
    assert!(
        msg.contains("已插入一列") && msg.contains('1') && msg.contains("未改寫"),
        "狀態列須帶 skipped 尾註，實得 {msg}"
    );
    assert_eq!(
        h.state.formula_text(0, 0).unwrap(),
        "=SUMIF(A:A,A1,B:B)",
        "語法外公式原文不得改寫"
    );
    assert_eq!(h.state.cell_text(0, 1), "2", "鄰居照常改寫與重算");
    h.render();
    let text = h.buffer_text();
    assert!(
        compact(&text).contains(&compact(&msg)),
        "狀態列渲染須看見尾註:\n{text}"
    );
}

#[test]
fn rename_sheet_sets_unsaved_only_when_name_changes() {
    let mut h = Harness::new(80, 20);
    assert!(!h.state.is_dirty());
    h.state.rename_sheet(0, "Sheet1");
    assert!(!h.state.is_dirty(), "同名 no-op 不得標未存檔");
    assert_eq!(h.state.status(), Some("工作表 Sheet1"));
    h.state.rename_sheet(0, "SHEET1");
    assert!(h.state.is_dirty(), "大小寫改名是真變更");
    assert_eq!(h.state.sheet_name(0), Some("SHEET1"));
    assert_eq!(h.state.status(), Some("工作表 SHEET1"));
}

#[test]
fn rename_skipped_formula_warns_and_neighbour_prefix_rewrites() {
    let mut h = Harness::new(120, 20);
    h.state.add_sheet("Data");
    h.state.switch_to_sheet(0);
    put_cell(&mut h, 0, 0, "=SUMIF(A:A,A1,B:B)");
    put_cell(&mut h, 0, 1, "=Data!A1");
    h.state.rename_sheet(1, "Nums");
    let msg = h.state.status().unwrap_or_default().to_string();
    assert!(
        msg.contains("工作表 Nums") && msg.contains('1') && msg.contains("未改寫"),
        "狀態列須帶 skipped 尾註，實得 {msg}"
    );
    assert_eq!(
        h.state.formula_text(0, 0).unwrap(),
        "=SUMIF(A:A,A1,B:B)",
        "語法外公式原文不得改寫"
    );
    assert_eq!(
        h.state.formula_text(0, 1).unwrap(),
        "=Nums!A1",
        "可解析鄰居照常改寫"
    );
    h.render();
    let text = h.buffer_text();
    assert!(
        compact(&text).contains(&compact(&msg)),
        "狀態列渲染須看見尾註:\n{text}"
    );
}
