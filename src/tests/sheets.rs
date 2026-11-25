//! 工作表清單：`:sheets` 列出所有工作表並以 `Enter` 切換（#206）。
//!
//! 行為一律走使用者路徑（`Harness` 按鍵／命令列）與畫面斷言；清單游標、
//! 列文字與切換結果就是它的觀察面。

use crossterm::event::{KeyCode, KeyModifiers};

use crate::test_support::*;
use crate::ui::OverlayKind;
use crate::vim::Mode;

// ---- 列出工作表（#206） ----

#[test]
fn sheets_lists_every_worksheet_in_workbook_order() {
    let mut h = Harness::new(80, 20);
    assert!(!type_cmd(&mut h, "sheetnew Data"));
    assert!(!type_cmd(&mut h, "sheetnew Summary"));

    assert!(!type_cmd(&mut h, "sheets"));
    assert_eq!(h.state.overlay().kind(), Some(OverlayKind::Sheets));
    h.render();
    let text = h.buffer_text();
    let first = text
        .find("  1  Sheet1")
        .unwrap_or_else(|| panic!("the list must number and name every sheet:\n{text}"));
    let second = text
        .find("  2  Data")
        .unwrap_or_else(|| panic!("the list must follow workbook order:\n{text}"));
    let third = text
        .find(" *3  Summary")
        .unwrap_or_else(|| panic!("the active sheet must carry the marker:\n{text}"));
    assert!(
        first < second && second < third,
        "rows must follow workbook order:\n{text}"
    );
}

#[test]
fn sheets_list_cursor_starts_on_the_active_sheet_and_clamps() {
    let mut h = Harness::new(80, 20);
    assert!(!type_cmd(&mut h, "sheetnew Data"));
    assert!(!type_cmd(&mut h, "sheetnew Summary"));
    assert_eq!(h.state.active_sheet(), 2, "the newest sheet is active");
    // `:sheetnew` 自己會進 undo、也會弄髒文件（新表是檔案內容）；清單的
    // 導覽不得再推任何一筆、也不得改變未存檔狀態。
    let depth = h.state.undo_depth();
    let dirty = h.state.is_dirty();

    assert!(!type_cmd(&mut h, "sheets"));
    assert_eq!(
        h.state.overlay().cursor(),
        Some(2),
        "the cursor starts on the active sheet, not on the first row"
    );
    // 兩端夾取、不繞回。
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.overlay().cursor(), Some(2));
    h.press(KeyCode::Char('k'));
    assert_eq!(h.state.overlay().cursor(), Some(1));
    h.press(KeyCode::Char('k'));
    h.press(KeyCode::Char('k'));
    assert_eq!(h.state.overlay().cursor(), Some(0));

    // 清單游標不是格游標：開清單不動格位址、不換模式、不入 undo、不弄髒。
    assert_eq!(h.state.cursor(), (0, 0));
    assert_eq!(h.state.undo_depth(), depth);
    assert_eq!(h.state.is_dirty(), dirty);
}

#[test]
fn enter_switches_to_the_sheet_under_the_list_cursor() {
    let mut h = Harness::new(80, 20);
    assert!(!type_cmd(&mut h, "sheetnew Data"));
    let depth = h.state.undo_depth();
    let dirty = h.state.is_dirty();
    // 一個可辨識的狀態訊息：在作用中那張按 Enter 不得重選、重報。
    assert!(!type_cmd(&mut h, "mark a"));
    assert_eq!(h.state.status(), Some("記下 a：Data!A1"));
    assert!(!type_cmd(&mut h, "sheets"));

    // 作用中那張（Data）：Enter 只關清單，不換表、不報錯。
    h.press(KeyCode::Enter);
    assert_eq!(h.state.overlay().kind(), None);
    assert_eq!(h.state.active_sheet(), 1);
    assert_eq!(
        h.state.status(),
        Some("記下 a：Data!A1"),
        "closing the list on the active sheet must not re-report it"
    );

    // 往上一列到 Sheet1：Enter 先關清單再切換，狀態列看得到「工作表 X」。
    assert!(!type_cmd(&mut h, "sheets"));
    h.press(KeyCode::Char('k'));
    h.press(KeyCode::Enter);
    assert_eq!(h.state.overlay().kind(), None);
    assert_eq!(h.state.active_sheet(), 0);
    assert_eq!(h.state.status(), Some("工作表 Sheet1"));
    // 導覽不進 undo、不影響未存檔（切表是檢視狀態）。
    assert_eq!(h.state.undo_depth(), depth);
    assert_eq!(h.state.is_dirty(), dirty);
    h.render();
    assert!(h.buffer_text().contains("[1/2]"), "{}", h.buffer_text());
}

#[test]
fn sheets_rejects_arguments_and_closes_with_esc_or_q() {
    let mut h = Harness::new(80, 20);
    assert!(!type_cmd(&mut h, "sheets x"));
    assert_eq!(h.state.status(), Some("用法：:sheets（無參數）"));
    assert_ne!(h.state.overlay().kind(), Some(OverlayKind::Sheets));

    for close in [KeyCode::Esc, KeyCode::Char('q')] {
        assert!(!type_cmd(&mut h, "sheets"));
        assert_eq!(h.state.overlay().kind(), Some(OverlayKind::Sheets));
        h.press(close);
        assert_eq!(h.state.overlay().kind(), None, "{close:?} must close");
        assert_eq!(h.state.mode(), Mode::Normal);
    }
}

#[test]
fn sheets_rows_are_truncated_and_carry_no_preview_row() {
    let long = "很長的工作表名稱".repeat(12);
    let mut h = Harness::new(80, 20);
    assert!(!type_cmd(&mut h, &format!("sheetnew {long}")));
    assert!(!type_cmd(&mut h, &format!("sheetnew {}", "B".repeat(200))));

    assert!(!type_cmd(&mut h, "sheets"));
    h.render();
    let text = h.buffer_text();
    assert!(
        text.contains('…'),
        "an overlong sheet name must be truncated with an ellipsis:\n{text}"
    );
    assert!(
        !text.contains(&"B".repeat(100)),
        "the row must not run past the frame:\n{text}"
    );
    assert!(
        !text.contains("預覽："),
        "the sheet list has no preview row:\n{text}"
    );
    // `buffer_text` 對寬字元每個 cell 補一格空白，比對前先壓掉。
    assert!(
        compact(&text).contains(&compact("工作表 (j/k 移動，Enter 切換)")),
        "the list must carry its title:\n{text}"
    );
}

#[test]
fn sheets_half_page_moves_the_list_cursor_by_half_the_window() {
    let mut h = Harness::new(80, 20);
    for i in 1..20 {
        assert!(!type_cmd(&mut h, &format!("sheetnew S{i}")));
    }
    assert_eq!(h.state.active_sheet(), 19);
    assert!(!type_cmd(&mut h, "sheets"));
    // 80×20：內寬 78、footer 一列、沒有附加列 → 可見 17 列，半頁 8 列。
    h.render();
    h.press(KeyCode::PageUp);
    assert_eq!(h.state.overlay().cursor(), Some(11));
    h.press_with_mods(KeyCode::Char('d'), KeyModifiers::CONTROL);
    assert_eq!(
        h.state.overlay().cursor(),
        Some(19),
        "half a page down clamps at the last row"
    );
    h.press(KeyCode::Char('k'));
    assert_eq!(h.state.overlay().cursor(), Some(18));
}
