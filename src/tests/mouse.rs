//! 滑鼠點擊、滾輪、拖曳選取與跟隨。
//!
//! #131 從 `src/tests.rs` 依區域拆出；行為與介面不變。

use crossterm::event::{KeyCode, KeyModifiers, MouseButton, MouseEventKind};

use crate::config::Config;
use crate::model::Cell as ModelCell;

use crate::test_support::*;
use crate::ui::OverlayKind;
use crate::vim::Mode;

// ---- 滑鼠：點擊、滾輪與跟隨（#103） ----

#[test]
fn mouse_click_moves_cell_cursor_and_status_to_hit_cell() {
    // #104：點擊可見格 → 格游標與狀態列位址都落在該格；座標由畫面推導。
    let mut h = Harness::new(80, 20);
    h.render();
    let (x, y) = screen_cell(&h, "C", "5");
    left_click(&mut h, x, y);
    assert_eq!(h.state.cursor(), (4, 2));
    assert_eq!(h.state.mode(), Mode::Normal);
    assert!(!h.state.is_dirty(), "click must not change file content");

    h.render();
    let text = h.buffer_text();
    assert!(text.contains("C5"), "status must show C5:\n{text}");

    // 同一份畫面再推 A1，點回左上。
    let (x, y) = screen_cell(&h, "A", "1");
    left_click(&mut h, x, y);
    assert_eq!(h.state.cursor(), (0, 0));
    h.render();
    assert!(h.buffer_text().contains("A1"), "status must show A1");
}

#[test]
fn mouse_click_reaches_blank_cell_outside_used_range() {
    // #104／US12：已用範圍外的空白格也可點，座標由畫面列號／欄名交叉推導。
    let mut h = Harness::new(80, 20);
    h.render();
    let (x, y) = screen_cell(&h, "D", "9");
    left_click(&mut h, x, y);
    assert_eq!(h.state.cursor(), (8, 3));
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cell_text(8, 3), "");
}

#[test]
fn mouse_click_ignores_header_border_status_and_blank_right_area() {
    // #104：欄名列、列號欄、邊框、狀態列與最後一欄右側空白都不改變狀態。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('j'));
    h.press(KeyCode::Char('l'));
    h.render();
    // 固定 80×20 版面硬編的忽略區（表頭 y=1、資料 y=2..15、下邊框 y=16、
    // 狀態列 y=17..；最後一欄右側空白 x=71..=78）。
    for (x, y) in [
        (8, 1),  // 欄名列
        (3, 4),  // 列號欄
        (0, 4),  // 左邊框
        (79, 4), // 右邊框
        (8, 0),  // 上邊框
        (8, 16), // 下邊框
        (8, 18), // 狀態列
        (75, 4), // 最後一欄右側空白
    ] {
        left_click(&mut h, x, y);
        assert_eq!(h.state.cursor(), (1, 1), "({x},{y}) must not move");
        assert_eq!(h.state.mode(), Mode::Normal);
    }
    assert_eq!(h.state.undo_depth(), 0, "ignored clicks must not record");
}

#[test]
fn mouse_moved_buttons_and_release_change_nothing() {
    // #104：`Moved`、右／中鍵與非 Visual 的放開不改變可觀察狀態；Drag 的
    // 選取行為由 #105 的測試釘住，滾輪改動視窗由 #106 的測試釘住。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('j'));
    h.render();
    let status = h.state.status().map(str::to_string);
    for kind in [
        MouseEventKind::Moved,
        MouseEventKind::Down(MouseButton::Right),
        MouseEventKind::Down(MouseButton::Middle),
        MouseEventKind::Up(MouseButton::Left),
    ] {
        h.mouse(kind, 33, 6); // C5
        assert_eq!(h.state.cursor(), (1, 0), "{kind:?} must not move");
        assert_eq!(
            h.state.mode(),
            Mode::Normal,
            "{kind:?} must not change mode"
        );
        assert_eq!(
            h.state.status().map(str::to_string),
            status,
            "{kind:?} must not change status"
        );
        assert_eq!(h.state.selection().anchor, None, "{kind:?} must not select");
    }
}

#[test]
fn mouse_wheel_scrolls_view_without_moving_cursor_or_status() {
    // #106／US13、US14：滾輪動視窗、不動格游標；狀態列與公式列仍顯示游標格。
    let mut h = Harness::new(80, 20);
    for row in 0..20 {
        put_text(&mut h, row, 0, &format!("R{row:02}"));
    }
    put_cell(&mut h, 1, 0, "=2+2");
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.cursor(), (1, 0));
    let dirty = h.state.is_dirty();
    h.render();
    let before = h.buffer_text();
    let status_before = h.status_rows();
    assert!(
        before.contains("R00") && before.contains("R13"),
        "first frame must paint rows 1-14:\n{before}"
    );
    assert_eq!(status_before[1], "=2+2", "A2 formula on the formula line");

    // 預設列高 1：3 顯示行 = 3 列。
    h.mouse(MouseEventKind::ScrollDown, 10, 5);
    assert_eq!(h.state.cursor(), (1, 0), "wheel must not move the cursor");
    assert_eq!(h.state.viewport().top, 3, "default row height steps 3 rows");
    assert_eq!(h.state.viewport().left, 0);
    assert_eq!(h.state.undo_depth(), 0, "wheel must not record history");
    assert_eq!(
        h.state.is_dirty(),
        dirty,
        "wheel must not change unsaved state"
    );
    h.render();
    let after = h.buffer_text();
    assert!(
        !after.contains("R00"),
        "row 1 must scroll off the screen:\n{after}"
    );
    assert!(
        after.contains("R03") && after.contains("R14"),
        "scrolled frame must paint rows 4-17:\n{after}"
    );
    let status_after = h.status_rows();
    assert_eq!(
        status_after[0], status_before[0],
        "status address must not change with the view"
    );
    assert!(
        status_after[0].contains("A2"),
        "status still shows the off-screen cursor cell:\n{}",
        status_after[0]
    );
    assert_eq!(
        status_after[1], "=2+2",
        "formula line still shows the off-screen cursor cell"
    );

    // 向上捲回同一批列。
    h.mouse(MouseEventKind::ScrollUp, 10, 5);
    assert_eq!(h.state.cursor(), (1, 0));
    assert_eq!(h.state.viewport().top, 0);
    h.render();
    assert!(
        h.buffer_text().contains("R00"),
        "scrolling back must paint row 1 again"
    );
    assert_eq!(h.status_rows(), status_before);
}

#[test]
fn mouse_wheel_step_rounds_up_to_whole_rows() {
    // #106：3 顯示行向上取整到整列；列高 2..=8 都至少前進 1 列，
    // 高度 3 以上的單列吃掉整個步長，高度 2 需要第二列補滿。
    for height in 2..=8u16 {
        let mut h = Harness::new(80, 20);
        for _ in 1..height {
            h.press(KeyCode::Char('+'));
        }
        assert_eq!(h.state.row_height(0), height);
        h.render();
        h.mouse(MouseEventKind::ScrollDown, 10, 5);
        let step = if height >= 3 { 1 } else { 2 };
        assert_eq!(
            h.state.viewport().top,
            step,
            "3 display lines with row height {height}"
        );
        h.render();
        h.mouse(MouseEventKind::ScrollUp, 10, 5);
        assert_eq!(
            h.state.viewport().top,
            0,
            "the up step mirrors the down step at row height {height}"
        );
    }

    // 兩列各高 2：3 顯示行跨兩列（2+2），取整到兩列之後。
    let mut w = Harness::new(80, 20);
    w.press(KeyCode::Char('+'));
    w.press(KeyCode::Char('j'));
    w.press(KeyCode::Char('+'));
    w.press(KeyCode::Char('g'));
    w.press(KeyCode::Char('g'));
    assert_eq!((w.state.row_height(0), w.state.row_height(1)), (2, 2));
    w.render();
    w.mouse(MouseEventKind::ScrollDown, 10, 5);
    assert_eq!(w.state.viewport().top, 2, "2+2 display lines take two rows");
    w.render();
    w.mouse(MouseEventKind::ScrollUp, 10, 5);
    assert_eq!(
        w.state.viewport().top,
        0,
        "the up step mirrors the down step"
    );
}

#[test]
fn any_key_restores_follow_and_cursor_row_visibility() {
    // #106／US15：捲動後按任何鍵（含不移動游標的鍵）把視窗拉回游標。
    let mut h = Harness::new(80, 20);
    for row in 0..20 {
        put_text(&mut h, row, 0, &format!("R{row:02}"));
    }
    h.render();
    h.mouse(MouseEventKind::ScrollDown, 10, 5);
    h.mouse(MouseEventKind::ScrollDown, 10, 5);
    assert_eq!(h.state.viewport().top, 6);
    h.render();
    assert!(
        !h.buffer_text().contains("R00"),
        "cursor row must be off screen after free scrolling"
    );
    // `q` 在 Normal 是 no-op（#18）；仍屬任何鍵盤輸入。
    h.press(KeyCode::Char('q'));
    assert_eq!(
        h.state.cursor(),
        (0, 0),
        "no-op key must not move the cursor"
    );
    h.render();
    assert_eq!(
        h.state.viewport().top,
        0,
        "follow must pull the view back to the cursor"
    );
    let text = h.buffer_text();
    assert!(
        text.contains("R00"),
        "cursor row must be visible again:\n{text}"
    );
    assert!(h.status_rows()[0].contains("A1"));
}

#[test]
fn insert_entry_restores_follow_after_horizontal_free_scroll() {
    // #133：任何按鍵都會先恢復跟隨（`handle_key`），所以 Insert 入口本身的
    // 不變式只能用入口鋪排——不經按鍵直接進入 Insert。水平滾輪把 A1 捲出
    // 左緣後，下一幀必須把游標欄拉回畫面，畫面只畫編輯格的 paint 截斷頭。
    let mut h = Harness::new(100, 20);
    put_text(&mut h, 0, 0, "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ");
    h.place_cursor(0, 0);
    h.render();
    h.mouse(MouseEventKind::ScrollRight, 10, 5);
    assert_eq!(
        h.state.viewport().left,
        1,
        "free scroll must move the origin"
    );
    h.stage_insert(false);
    h.render();
    assert_eq!(
        h.state.viewport().left,
        0,
        "Insert entry must restore follow so the editing cell is visible"
    );
    let text = h.buffer_text();
    assert!(
        text.contains("0123456789AB"),
        "A1 must show the editing head:\n{text}"
    );
    // 編輯窗格把緩衝鋪過整列（ADR-0058）：字只出現一次，不會既有模型續段又有
    // 窗格切片。
    assert_eq!(
        text.matches("0123456789AB").count(),
        1,
        "the buffer must render once, not model-then-pane:\n{text}"
    );
}

#[test]
fn native_horizontal_wheel_scrolls_one_column() {
    // #106／US30：原生水平滾輪一次一欄，游標與狀態列不動；不做 Shift 映射。
    let mut h = Harness::new(80, 20);
    for col in 0..10 {
        put_text(&mut h, 0, col, &format!("C{col:02}"));
    }
    h.render();
    h.mouse(MouseEventKind::ScrollRight, 10, 5);
    assert_eq!(h.state.viewport().left, 1);
    assert_eq!(
        h.state.cursor(),
        (0, 0),
        "horizontal wheel must not move the cursor"
    );
    h.render();
    let text = h.buffer_text();
    assert!(!text.contains("C00"), "column A must scroll off:\n{text}");
    assert!(
        text.contains("C01"),
        "column B must be the first painted data column:\n{text}"
    );
    assert!(
        h.status_rows()[0].contains("A1"),
        "status still shows the cursor cell"
    );

    h.mouse(MouseEventKind::ScrollLeft, 10, 5);
    assert_eq!(h.state.viewport().left, 0);
    // 左緣夾取：再往左仍停在欄 A。
    h.mouse(MouseEventKind::ScrollLeft, 10, 5);
    assert_eq!(h.state.viewport().left, 0);
}

#[test]
fn wheel_is_a_noop_in_insert_and_cmdline_but_scrolls_overlays() {
    // #106／US17、US18：模態輸入中滾輪不改變任何可觀察狀態；#107：兩個
    // 覆蓋層開啟時滾輪改捲覆蓋內容，不動底下的 grid，也不關閉覆蓋。
    let mut h = Harness::new(80, 20);
    for row in 0..20 {
        put_text(&mut h, row, 0, &format!("R{row:02}"));
    }

    h.press(KeyCode::Char('i'));
    h.render();
    for kind in [MouseEventKind::ScrollDown, MouseEventKind::ScrollRight] {
        h.mouse(kind, 10, 5);
    }
    assert_eq!(
        (h.state.viewport().top, h.state.viewport().left),
        (0, 0),
        "Insert: wheel must not scroll"
    );
    assert_eq!(h.state.cursor(), (0, 0));
    assert_eq!(h.state.mode(), Mode::Insert);
    h.press(KeyCode::Esc);

    for open in [KeyCode::Char(':'), KeyCode::Char('/')] {
        h.press(open);
        h.render();
        let mode = h.state.mode();
        assert!(mode.is_cmd_input(), "{mode:?} must be an input mode");
        h.mouse(MouseEventKind::ScrollDown, 10, 5);
        assert_eq!(h.state.viewport().top, 0, "{mode:?}: wheel must be a no-op");
        assert_eq!(h.state.mode(), mode);
        assert_eq!(h.state.cmdline_text(), "");
        h.press(KeyCode::Esc);
    }

    // 說明覆蓋：垂直滾輪捲動覆蓋內容（#107），底下的 grid 不動。
    h.press(KeyCode::Char('?'));
    assert_eq!(h.state.overlay().kind(), Some(OverlayKind::Help));
    h.render();
    h.mouse(MouseEventKind::ScrollDown, 10, 5);
    assert_eq!(h.state.overlay().kind(), Some(OverlayKind::Help));
    assert_eq!(h.state.overlay().scroll(), 3);
    assert_eq!(h.state.viewport().top, 0);
    h.press(KeyCode::Esc);

    // 公式速查覆蓋同樣捲自己的內容。
    h.press(KeyCode::F(1));
    h.render();
    h.mouse(MouseEventKind::ScrollDown, 10, 5);
    assert!(
        compact(&h.buffer_text()).contains("公式"),
        "cheat sheet must stay open"
    );
    assert_eq!(h.state.overlay().scroll(), 3);
    assert_eq!(h.state.viewport().top, 0);
}

#[test]
fn help_overlay_wheel_scrolls_three_lines_and_clamps() {
    // #107／US19：一覽開啟時滾輪一次 3 行，沿用既有捲動的上下限夾取；
    // 底層 grid 視窗不動。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('?'));
    assert_eq!(h.state.overlay().kind(), Some(OverlayKind::Help));
    h.render();
    let top = h.buffer_text();

    h.mouse(MouseEventKind::ScrollDown, 10, 5);
    assert_eq!(
        h.state.overlay().scroll(),
        3,
        "wheel down must scroll 3 lines"
    );
    h.render();
    assert_ne!(top, h.buffer_text(), "wheel down must change the overlay");
    assert_eq!(
        h.state.viewport().top,
        0,
        "overlay wheel must not scroll the grid"
    );

    h.mouse(MouseEventKind::ScrollUp, 10, 5);
    assert_eq!(
        h.state.overlay().scroll(),
        0,
        "wheel up must scroll 3 lines back"
    );
    h.render();
    assert_eq!(
        top,
        h.buffer_text(),
        "wheel back to the top must restore the screen"
    );
    assert!(!h.state.is_dirty(), "wheel over help must stay read-only");
    assert_eq!(h.state.undo_depth(), 0, "wheel must not push undo");

    // 頂端夾取：再往上仍停在 0。
    h.mouse(MouseEventKind::ScrollUp, 10, 5);
    assert_eq!(h.state.overlay().scroll(), 0);
    // 底端夾取：一路往下停在最大偏移，重繪穩定。
    for _ in 0..300 {
        h.mouse(MouseEventKind::ScrollDown, 10, 5);
    }
    assert_eq!(
        h.state.overlay().scroll(),
        h.state.overlay().geometry().max_scroll
    );
    h.render();
    let bottom = h.buffer_text();
    h.mouse(MouseEventKind::ScrollDown, 10, 5);
    assert_eq!(
        h.state.overlay().scroll(),
        h.state.overlay().geometry().max_scroll
    );
    h.render();
    assert_eq!(bottom, h.buffer_text(), "bottom clamp must stay stable");
    assert!(
        h.state.overlay().kind() == Some(OverlayKind::Help),
        "wheel must not close the overlay"
    );
}

#[test]
fn cheat_sheet_wheel_scrolls_three_lines_and_clamps() {
    // #107：公式速查的滾輪語義與一覽相同（一次 3 行、上下限夾取），
    // 底層 grid 視窗不動。
    let mut h = Harness::new(80, 10);
    h.press(KeyCode::F(1));
    h.render();
    let top = h.buffer_text();

    h.mouse(MouseEventKind::ScrollDown, 10, 5);
    assert_eq!(
        h.state.overlay().scroll(),
        3,
        "wheel down must scroll 3 lines"
    );
    h.render();
    assert_ne!(top, h.buffer_text(), "wheel down must change the overlay");
    assert_eq!(
        h.state.viewport().top,
        0,
        "overlay wheel must not scroll the grid"
    );

    h.mouse(MouseEventKind::ScrollUp, 10, 5);
    assert_eq!(h.state.overlay().scroll(), 0);
    h.render();
    assert_eq!(
        top,
        h.buffer_text(),
        "wheel back to the top must restore the screen"
    );

    // 頂端與底端夾取：多滾不越界，重繪穩定。
    h.mouse(MouseEventKind::ScrollUp, 10, 5);
    assert_eq!(h.state.overlay().scroll(), 0);
    for _ in 0..300 {
        h.mouse(MouseEventKind::ScrollDown, 10, 5);
    }
    let bottom_scroll = h.state.overlay().scroll();
    assert!(bottom_scroll > 0, "cheat sheet must have scrolled");
    h.render();
    let bottom = h.buffer_text();
    h.mouse(MouseEventKind::ScrollDown, 10, 5);
    assert_eq!(h.state.overlay().scroll(), bottom_scroll);
    h.render();
    assert_eq!(bottom, h.buffer_text(), "bottom clamp must stay stable");
    assert!(
        compact(&bottom).contains("#REF!"),
        "bottom must show the last error line:\n{bottom}"
    );
}

#[test]
fn overlay_jk_and_wheel_share_one_offset() {
    // #107：j/k 與滾輪改同一個偏移，交錯使用後位置一致，畫面也一致。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('?'));
    h.render();
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.overlay().scroll(), 1, "j scrolls one line");
    h.mouse(MouseEventKind::ScrollDown, 10, 5);
    assert_eq!(h.state.overlay().scroll(), 4, "wheel adds three lines");
    h.press(KeyCode::Char('k'));
    assert_eq!(h.state.overlay().scroll(), 3, "k scrolls one line back");
    h.mouse(MouseEventKind::ScrollUp, 10, 5);
    assert_eq!(h.state.overlay().scroll(), 0, "wheel subtracts three lines");
    // 相同偏移（3 行）由鍵盤與滾輪各自到達，畫面必須一致。
    for _ in 0..3 {
        h.press(KeyCode::Char('j'));
    }
    h.render();
    let keyboard_screen = h.buffer_text();
    h.mouse(MouseEventKind::ScrollUp, 10, 5);
    assert_eq!(h.state.overlay().scroll(), 0);
    h.mouse(MouseEventKind::ScrollDown, 10, 5);
    assert_eq!(h.state.overlay().scroll(), 3);
    h.render();
    assert_eq!(
        keyboard_screen,
        h.buffer_text(),
        "same offset must render the same help screen"
    );
    h.press(KeyCode::Esc);

    // 公式速查共用同一套偏移。
    let mut c = Harness::new(80, 12);
    c.press(KeyCode::F(1));
    c.render();
    c.mouse(MouseEventKind::ScrollDown, 10, 5);
    c.press(KeyCode::Char('j'));
    assert_eq!(c.state.overlay().scroll(), 4);
    c.mouse(MouseEventKind::ScrollUp, 10, 5);
    c.press(KeyCode::Char('k'));
    assert_eq!(c.state.overlay().scroll(), 0);
    assert!(
        compact(&c.buffer_text()).contains("新手入口"),
        "top offset must restore the first cheat sheet line"
    );
}

#[test]
fn overlay_clicks_change_nothing() {
    // #107／US20：覆蓋層中的點擊、拖曳與其他滑鼠事件都不改變可見性、
    // 捲動位置、游標或模式。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('l'));
    let cursor = h.state.cursor();
    let anchor = h.state.selection().anchor;
    h.press(KeyCode::Char('?'));
    h.render();
    h.mouse(MouseEventKind::ScrollDown, 10, 5);
    h.mouse(MouseEventKind::ScrollDown, 10, 5);
    h.render();
    let before = h.buffer_text();
    let scroll = h.state.overlay().scroll();

    left_click(&mut h, 10, 5);
    left_drag(&mut h, 15, 6);
    left_up(&mut h, 15, 6);
    h.mouse(MouseEventKind::Down(MouseButton::Right), 10, 5);
    h.mouse(MouseEventKind::Down(MouseButton::Middle), 10, 5);
    h.mouse(MouseEventKind::Moved, 20, 8);
    h.mouse(MouseEventKind::ScrollLeft, 10, 5);
    h.mouse(MouseEventKind::ScrollRight, 10, 5);
    assert!(
        h.state.overlay().kind() == Some(OverlayKind::Help),
        "click must not close help"
    );
    assert_eq!(h.state.overlay().scroll(), scroll, "click must not scroll");
    assert_eq!(h.state.cursor(), cursor, "click must not move the cursor");
    assert_eq!(h.state.mode(), Mode::Visual, "click must not change mode");
    assert_eq!(h.state.selection().anchor, anchor);
    h.render();
    assert_eq!(before, h.buffer_text(), "screen must not change");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.mode(), Mode::Visual, "Esc returns to Visual");

    // 公式速查在 Insert 中：點擊不提交、不移動、不關閉也不捲動；滾輪
    // 依優先序捲動覆蓋內容（覆蓋優先於 Insert）。
    let mut c = Harness::new(80, 20);
    c.press(KeyCode::Char('i'));
    type_str(&mut c, "=SUM(");
    let text = editing(&c.state).text();
    let cursor = c.state.cursor();
    c.press(KeyCode::F(1));
    c.render();
    c.mouse(MouseEventKind::ScrollDown, 10, 5);
    let scroll = c.state.overlay().scroll();
    assert_eq!(scroll, 3, "wheel must scroll the cheat sheet over Insert");
    c.render();
    let before = c.buffer_text();
    left_click(&mut c, 10, 5);
    left_drag(&mut c, 15, 6);
    left_up(&mut c, 15, 6);
    assert_eq!(c.state.mode(), Mode::Insert);
    assert_eq!(editing(&c.state).text(), text);
    assert_eq!(c.state.cursor(), cursor);
    assert_eq!(c.state.overlay().scroll(), scroll);
    c.render();
    assert_eq!(before, c.buffer_text(), "screen must not change");
}

#[test]
fn overlay_footer_is_fixed_on_last_inner_row_for_both_overlays() {
    // #107：footer 固定在框內最後一列、兩覆蓋共用同一行文字、不隨內容捲動，
    // 也不會重複出現在內容列；80×20 的內寬 78 足以完整顯示 76 欄，不得截斷。
    let footer = crate::ui::OVERLAY_FOOTER;
    assert_eq!(
        crate::text::display_width(footer),
        76,
        "footer must stay 76 display columns"
    );
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('?'));
    h.render();
    let footer_y = 18; // 80×20：最後一列內緣（上下邊框各佔 1 列）。
    let top_footer = screen_row(&h, footer_y);
    assert!(
        top_footer.contains(footer),
        "help footer must render whole on the last inner row (no truncation):\n{top_footer}"
    );
    let top = h.buffer_text();
    h.mouse(MouseEventKind::ScrollDown, 10, 5);
    h.render();
    assert_ne!(top, h.buffer_text(), "help content must scroll");
    assert_eq!(
        screen_row(&h, footer_y),
        top_footer,
        "footer must not scroll with the content"
    );
    for y in 1..footer_y {
        assert!(
            !screen_row(&h, y).contains(footer),
            "footer text must not repeat in content row {y}"
        );
    }
    h.press(KeyCode::Esc);

    let mut c = Harness::new(80, 20);
    c.press(KeyCode::F(1));
    c.render();
    let cheat_footer = screen_row(&c, footer_y);
    assert!(
        cheat_footer.contains(footer),
        "cheat sheet footer must render whole on the last inner row:\n{cheat_footer}"
    );
    assert_eq!(
        cheat_footer, top_footer,
        "both overlays must share the same footer line"
    );
    c.mouse(MouseEventKind::ScrollDown, 10, 5);
    c.render();
    assert_eq!(
        screen_row(&c, footer_y),
        top_footer,
        "cheat sheet footer must not scroll either"
    );
}

#[test]
fn overlay_visible_budget_and_limit_match_rendered_content_rows() {
    // #107／#199：一覽可見內容列 = 高 - 3（上下邊框 + footer）- 1（固定
    // 圖例於 80 欄的一列），捲動上限同步扣掉；預算以畫面量到的內容列為
    // 獨立基準，不重算實作公式。
    for height in [8u16, 10, 20, 40] {
        let mut h = Harness::new(80, height);
        h.press(KeyCode::Char('?'));
        h.render();
        let footer_y = (0..height)
            .find(|&y| screen_row(&h, y).contains(crate::ui::OVERLAY_FOOTER))
            .unwrap_or_else(|| panic!("footer must render at height {height}"));
        assert_eq!(
            footer_y,
            height - 2,
            "footer must occupy the last inner row at height {height}"
        );
        let header_y = (0..height)
            .find(|&y| screen_row(&h, y).contains("Normal 導覽"))
            .unwrap_or_else(|| panic!("first group must render at height {height}"));
        let content_rows = usize::from(footer_y - header_y);
        assert_eq!(
            content_rows,
            usize::from(height) - 4,
            "content rows must subtract both borders, the one-row legend and the footer"
        );
        assert_eq!(
            content_rows,
            help_content_rows(height, 80),
            "rendered content rows must match the scroll budget"
        );
        assert_eq!(
            h.state.overlay().geometry().max_scroll,
            crate::ui::help_total_lines() - content_rows,
            "scroll limit must use the legend/footer-reduced budget at height {height}"
        );
    }

    // 公式速查共用同一預算：高 8 只有 5 列內容，滾到底時最後一行可見且
    // 再多滾不再改變；上限即「內容總行 - 5」。
    let mut c = Harness::new(80, 8);
    c.press(KeyCode::F(1));
    c.render();
    let content_rows = 5usize; // 畫面上 footer 之上、上邊框之下的列數。
    for _ in 0..300 {
        c.mouse(MouseEventKind::ScrollDown, 10, 3);
    }
    assert_eq!(
        c.state.overlay().scroll(),
        crate::formula::cheat_sheet_lines().len() - content_rows,
        "cheat sheet limit must subtract the footer row"
    );
    c.render();
    assert!(
        compact(&c.buffer_text()).contains("#REF!"),
        "bottom must show the last error line with only five content rows:\n{}",
        c.buffer_text()
    );
    let bottom = c.buffer_text();
    c.mouse(MouseEventKind::ScrollDown, 10, 3);
    assert_eq!(
        c.state.overlay().scroll(),
        crate::formula::cheat_sheet_lines().len() - content_rows
    );
    c.render();
    assert_eq!(bottom, c.buffer_text(), "bottom clamp must stay stable");

    // 半頁步長也吃同一份預算：80×10 內容 6 列 → Ctrl-D 捲 3 列。一覽與
    // 公式速查共用 `draw_to` 更新的可見行數。
    let mut half = Harness::new(80, 10);
    half.press(KeyCode::Char('?'));
    half.render();
    half.press_with_mods(KeyCode::Char('d'), KeyModifiers::CONTROL);
    assert_eq!(
        half.state.overlay().scroll(),
        3,
        "help half-page step must use footer-reduced content rows"
    );
    let mut cheat_half = Harness::new(80, 10);
    cheat_half.press(KeyCode::F(1));
    cheat_half.render();
    cheat_half.press_with_mods(KeyCode::Char('d'), KeyModifiers::CONTROL);
    assert_eq!(
        cheat_half.state.overlay().scroll(),
        3,
        "cheat sheet half-page step must use footer-reduced content rows"
    );
}

#[test]
fn overlay_short_windows_keep_border_content_and_footer() {
    // #107：80×8／120×8 這類矮視窗仍畫出邊框、至少一列內容與 footer，
    // 內容捲動後也不破版；80×20 對照。
    fn assert_chrome(h: &Harness, width: u16, height: u16, overlay: &str) {
        let top = screen_row(h, 0);
        let bottom = screen_row(h, height - 1);
        assert!(
            top.starts_with('┌') && top.contains('┐'),
            "{overlay} {width}×{height}: top border missing:\n{top}"
        );
        assert!(
            bottom.starts_with('└') && bottom.contains('┘'),
            "{overlay} {width}×{height}: bottom border missing:\n{bottom}"
        );
        assert!(
            screen_row(h, height - 2).contains(crate::ui::OVERLAY_FOOTER),
            "{overlay} {width}×{height}: footer missing or truncated on last inner row"
        );
        if height > 3 {
            assert!(
                !screen_row(h, 1).trim().is_empty(),
                "{overlay} {width}×{height}: at least one content row must render"
            );
        }
    }

    for (width, height) in [(80u16, 8u16), (120, 8), (80, 20)] {
        let mut help = Harness::new(width, height);
        help.press(KeyCode::Char('?'));
        help.render();
        assert_chrome(&help, width, height, "help");
        help.press(KeyCode::Char('j'));
        help.render();
        assert_chrome(&help, width, height, "help scrolled");
        help.press(KeyCode::Esc);

        let mut cheat = Harness::new(width, height);
        cheat.press(KeyCode::F(1));
        cheat.render();
        assert_chrome(&cheat, width, height, "cheat");
        cheat.mouse(MouseEventKind::ScrollDown, 10, 3);
        cheat.render();
        assert_chrome(&cheat, width, height, "cheat scrolled");
    }
}

#[test]
fn click_after_free_scroll_lands_on_pointer_cell() {
    // #106／US16：捲動後的點擊以捲動幀的幾何命中，游標落在指標下的格。
    let mut h = Harness::new(80, 20);
    for row in 0..20 {
        put_text(&mut h, row, 0, &format!("R{row:02}"));
    }
    h.render();
    h.mouse(MouseEventKind::ScrollDown, 10, 5);
    h.mouse(MouseEventKind::ScrollDown, 10, 5);
    h.render();
    assert_eq!(h.state.viewport().top, 6);
    // 固定 80×20 版面：資料列 y=2、欄 B 的資料 x=20；列 9 在捲動後仍可見。
    let (x, y) = screen_cell(&h, "B", "9");
    left_click(&mut h, x, y);
    assert_eq!(h.state.cursor(), (8, 1), "click must land on B9");
    h.render();
    let text = h.buffer_text();
    assert!(
        h.status_rows()[0].contains("B9"),
        "status must show the clicked cell:\n{text}"
    );
}

#[test]
fn click_after_horizontal_scroll_lands_on_pointer_cell() {
    // #104 AC「水平捲動後」／#103「水平捲動後命中」：原生右捲兩次後，由畫面
    // 的欄名與列號交叉推導點擊點，不重用命中公式；左捲回原點後同樣可點。
    let mut h = Harness::new(80, 20);
    for col in 0..8 {
        put_text(&mut h, 4, col, &format!("V{col}"));
    }
    h.render();
    h.mouse(MouseEventKind::ScrollRight, 10, 5);
    h.mouse(MouseEventKind::ScrollRight, 10, 5);
    assert_eq!(
        h.state.viewport().left,
        2,
        "two native right-wheel events scroll two columns"
    );
    h.render();
    let text = h.buffer_text();
    assert!(
        !text.contains("VA") && !text.contains("VB"),
        "columns A/B must be off screen:\n{text}"
    );

    let (x, y) = screen_cell(&h, "D", "5");
    left_click(&mut h, x, y);
    assert_eq!(
        h.state.cursor(),
        (4, 3),
        "click must land on D5 in the scrolled viewport"
    );
    h.render();
    assert!(
        h.status_rows()[0].contains("D5"),
        "status must show the clicked address:\n{}",
        h.status_rows()[0]
    );

    // 左捲兩次回到 A 起點，再用同一套畫面推導點 B2。
    h.mouse(MouseEventKind::ScrollLeft, 10, 5);
    h.mouse(MouseEventKind::ScrollLeft, 10, 5);
    assert_eq!(h.state.viewport().left, 0);
    h.render();
    let (x, y) = screen_cell(&h, "B", "2");
    left_click(&mut h, x, y);
    assert_eq!(h.state.cursor(), (1, 1), "click after scrolling back left");
    h.render();
    assert!(
        h.status_rows()[0].contains("B2"),
        "status must show B2 after scrolling back:\n{}",
        h.status_rows()[0]
    );
}

#[test]
fn left_press_restores_follow_before_overlay_and_cmdline_early_returns() {
    // #106／spec「任何 Down(Left) 都把 follow 設回 true」：覆蓋層與命令列即使
    // 忽略點擊，也必須恢復跟隨。兩者用既有命令開啟（按鍵本身就會恢復跟隨，
    // 蓋掉 free-scroll 原點），再驗證下一幀把視窗拉回游標。
    fn stage_scrolled_rows() -> Harness {
        let mut h = Harness::new(80, 20);
        for row in 0..20 {
            put_text(&mut h, row, 0, &format!("R{row:02}"));
        }
        h.render();
        h.mouse(MouseEventKind::ScrollDown, 10, 5);
        h.mouse(MouseEventKind::ScrollDown, 10, 5);
        assert_eq!(h.state.viewport().top, 6);
        h
    }

    let mut help = stage_scrolled_rows();
    help.state.open_help();
    help.render();
    assert_eq!(
        help.state.viewport().top,
        6,
        "opening help by command keeps the free-scroll origin"
    );
    left_click(&mut help, 10, 5);
    assert!(
        help.state.overlay().kind() == Some(OverlayKind::Help),
        "overlay click stays ignored"
    );
    help.render();
    assert_eq!(
        help.state.viewport().top,
        0,
        "ignored left press in help must still restore follow"
    );

    let mut cmdline = stage_scrolled_rows();
    cmdline.state.enter_command();
    cmdline.render();
    assert_eq!(cmdline.state.viewport().top, 6);
    left_click(&mut cmdline, 10, 5);
    assert!(cmdline.state.mode().is_cmd_input());
    cmdline.render();
    assert_eq!(
        cmdline.state.viewport().top,
        0,
        "ignored left press in the command line must still restore follow"
    );
}

#[test]
fn click_on_ignored_area_after_free_scroll_restores_follow() {
    // #106：任何左鍵按下都恢復跟隨，即使它落在欄名列上而被忽略、不移動游標。
    let mut h = Harness::new(80, 20);
    for row in 0..20 {
        put_text(&mut h, row, 0, &format!("R{row:02}"));
    }
    h.render();
    h.mouse(MouseEventKind::ScrollDown, 10, 5);
    h.render();
    assert_eq!(h.state.viewport().top, 3);
    left_click(&mut h, 33, 1); // 欄名列：不命中任何格
    assert_eq!(h.state.cursor(), (0, 0), "header click must not move");
    h.render();
    assert_eq!(
        h.state.viewport().top,
        0,
        "down on an ignored area must still restore follow"
    );
    assert!(h.buffer_text().contains("R00"));
}

#[test]
fn click_after_free_scroll_restores_follow_for_tall_rows() {
    // #106：點擊先恢復跟隨，下一幀把只露出一部分的高游標列整列拉進畫面。
    let mut h = Harness::new(80, 20);
    for _ in 0..7 {
        h.press(KeyCode::Char('+'));
    }
    h.press(KeyCode::Char('j'));
    for _ in 0..7 {
        h.press(KeyCode::Char('+'));
    }
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('g'));
    h.render();
    assert_eq!(h.state.cursor(), (0, 0));
    assert_eq!(h.state.viewport().top, 0);
    // 頂端滾輪把跟隨關掉（原點已夾在 0）。
    h.mouse(MouseEventKind::ScrollUp, 10, 5);
    h.render();
    assert_eq!(h.state.viewport().top, 0);
    // 80×20：可用 14 顯示行；列 1 高 8、列 2 高 8，row 2 只露出 6 行。
    // 點它露出的最後一行 y=15（資料自 y=2 起算），x=7 是第一資料欄。
    left_click(&mut h, 7, 15);
    assert_eq!(
        h.state.cursor(),
        (1, 0),
        "click must map to the partially visible row"
    );
    h.render();
    assert_eq!(
        h.state.viewport().top,
        1,
        "follow must pull the tall cursor row fully into view"
    );
    assert!(h.status_rows()[0].contains("A2"));
}

#[test]
fn mouse_click_in_insert_commits_value_then_moves() {
    // #104／US21：Insert 中點別格先走一般提交保留已輸入內容，再絕對移格。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "hello");
    assert_eq!(h.state.mode(), Mode::Insert);
    h.render();

    let (x, y) = screen_cell(&h, "B", "2");
    left_click(&mut h, x, y);
    assert_eq!(h.state.mode(), Mode::Normal, "click must finish editing");
    assert_eq!(h.state.cursor(), (1, 1));
    assert_eq!(h.state.cell_text(0, 0), "hello", "typed value must survive");
    assert!(h.state.is_dirty());

    h.render();
    let text = h.buffer_text();
    assert!(
        text.contains("hello"),
        "committed value must render:\n{text}"
    );
    assert!(text.contains("B2"), "status must show B2:\n{text}");
}

#[test]
fn mouse_click_on_same_cell_in_insert_keeps_editing() {
    // #104／US22：Insert 中點同一格是 no-op，不提交、不結束編輯。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "x");
    h.render();
    let (x, y) = screen_cell(&h, "A", "1");
    left_click(&mut h, x, y);
    assert_eq!(h.state.mode(), Mode::Insert);
    assert_eq!(h.state.cursor(), (0, 0));
    assert_eq!(editing(&h.state).text(), "x");
    assert!(!h.state.is_dirty(), "same-cell click must not commit");
}

#[test]
fn mouse_click_in_visual_collapses_selection_and_moves() {
    // #104／US7：Visual 中點擊收合選取回 Normal，並把游標移到命中格。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('l'));
    h.press(KeyCode::Char('j'));
    assert!(h.state.is_visual());
    h.render();

    let (x, y) = screen_cell(&h, "C", "3");
    left_click(&mut h, x, y);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor(), (2, 2));
    assert_eq!(h.state.selection().anchor, None);
    h.render();
    assert!(h.buffer_text().contains("C3"));
}

#[test]
fn mouse_click_is_ignored_by_overlays_and_command_input() {
    // #104：覆蓋層與命令列中的點擊依既有優先序被忽略（不移動、不關閉）。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('?'));
    assert_eq!(h.state.overlay().kind(), Some(OverlayKind::Help));
    h.render();
    left_click(&mut h, 33, 6);
    assert!(
        h.state.overlay().kind() == Some(OverlayKind::Help),
        "help must stay open"
    );
    assert_eq!(h.state.cursor(), (0, 0));
    h.press(KeyCode::Esc);

    h.press(KeyCode::F(1));
    h.render();
    assert!(
        compact(&h.buffer_text()).contains("公式"),
        "cheat sheet must be open"
    );
    left_click(&mut h, 33, 6);
    assert_eq!(h.state.cursor(), (0, 0));
    assert!(
        compact(&h.buffer_text()).contains("公式"),
        "cheat sheet click must be ignored, not close it"
    );
    h.press(KeyCode::Esc);

    h.press(KeyCode::Char(':'));
    assert_eq!(h.state.mode(), Mode::CommandLine);
    h.render();
    left_click(&mut h, 33, 6);
    assert_eq!(h.state.mode(), Mode::CommandLine);
    assert_eq!(h.state.cursor(), (0, 0));
    h.press(KeyCode::Esc);

    h.press(KeyCode::Char('/'));
    assert_eq!(h.state.mode(), Mode::Search);
    h.render();
    left_click(&mut h, 33, 6);
    assert_eq!(h.state.mode(), Mode::Search);
    assert_eq!(h.state.cursor(), (0, 0));
}

#[test]
fn mouse_click_on_spilled_text_selects_column_under_pointer() {
    // #104／US31：溢出顯示的文字以指標所在欄為準，不追回來源格。
    let mut h = Harness::new(80, 20);
    h.stage_cell(0, 0, ModelCell::from_input("abcdefghijklmnopqrstuvwxyz"));
    h.render();
    let text = h.buffer_text();
    assert!(
        compact(&text).contains("abcdefghijklmnopqrstuvwxyz"),
        "long value must spill across columns:\n{text}"
    );
    // x=22 落在 B 欄（x=20..31）的溢出文字上。
    left_click(&mut h, 22, 2);
    assert_eq!(h.state.cursor(), (0, 1), "must select B1, not source A1");
}

#[test]
fn mouse_click_discards_pending_numeric_prefix() {
    // #104：點擊是絕對移動，與既有移動命令一致丟棄數字前綴。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('3'));
    assert_eq!(h.state.pending_count(), Some(3));
    h.render();
    let (x, y) = screen_cell(&h, "B", "2");
    left_click(&mut h, x, y);
    assert_eq!(h.state.cursor(), (1, 1));
    assert_eq!(h.state.pending_count(), None);
    // 後續 `j` 走一步，不吞先前的 3。
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.cursor(), (2, 1));
}

#[test]
fn mouse_click_miss_keeps_pending_numeric_prefix() {
    // #134：只有命中的點擊結束前綴；表頭、邊框等 miss 沿用「忽略」語意。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('3'));
    h.render();
    left_click(&mut h, 8, 1); // 欄名列
    left_click(&mut h, 0, 4); // 左邊框
    assert_eq!(
        h.state.pending_count(),
        Some(3),
        "missed clicks must keep the prefix"
    );
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.cursor(), (3, 0), "the kept 3 must still compound");
}

#[test]
fn mouse_wheel_keeps_pending_numeric_prefix() {
    // #134：滾輪只捲視窗、不動格游標，前綴存活到下一次按鍵。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('3'));
    h.mouse(MouseEventKind::ScrollDown, 10, 5);
    assert_eq!(h.state.pending_count(), Some(3));
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.cursor(), (3, 0));
}

#[test]
fn mouse_events_are_ignored_when_mouse_disabled() {
    // #104／#105：`:set mouse off` 與 `[mouse] enabled = false` 都讓事件被忽略。
    let mut h = Harness::new(80, 20);
    h.render();
    assert!(!type_cmd(&mut h, "set mouse off"));
    left_click(&mut h, 33, 6);
    left_drag(&mut h, 33, 6);
    left_up(&mut h, 33, 6);
    assert_eq!(h.state.cursor(), (0, 0));
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.selection().anchor, None);
    h.mouse(MouseEventKind::ScrollDown, 10, 5);
    h.mouse(MouseEventKind::ScrollRight, 10, 5);
    assert_eq!(
        (h.state.viewport().top, h.state.viewport().left),
        (0, 0),
        "wheel must be ignored while capture is off"
    );

    let config = Config {
        mouse: crate::config::MouseConfig { enabled: false },
        ..Config::default()
    };
    let mut c = Harness::with_config(80, 20, &config);
    c.render();
    left_click(&mut c, 33, 6);
    left_drag(&mut c, 33, 6);
    assert_eq!(c.state.cursor(), (0, 0));
    assert_eq!(c.state.mode(), Mode::Normal);
    c.mouse(MouseEventKind::ScrollDown, 10, 5);
    assert_eq!(
        (c.state.viewport().top, c.state.viewport().left),
        (0, 0),
        "config-disabled capture must ignore the wheel too"
    );
    // `:set mouse on` 交回後同一個事件形狀立即生效（下一輪主迴圈對帳）。
    assert!(!type_cmd(&mut c, "set mouse on"));
    c.render();
    left_click(&mut c, 33, 6);
    assert_eq!(c.state.cursor(), (4, 2));
}

#[test]
fn mouse_events_do_not_enter_dot_replay_or_overwrite_repeat() {
    // #104：滑鼠不進 `.` 重播、不寫 `Repeat`；先前的編輯仍可重播。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "hi");
    h.press(KeyCode::Enter); // 提交 A1 並下移到 A2；Repeat 記住這次編輯
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cell_text(0, 0), "hi");

    h.render();
    h.mouse(MouseEventKind::Moved, 33, 6);
    let (x, y) = screen_cell(&h, "B", "3");
    left_click(&mut h, x, y);
    assert_eq!(h.state.cursor(), (2, 1));

    // `.` 仍重播剛才的編輯（若點擊污染 Repeat 就不會落到 B3）。
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.cell_text(2, 1), "hi", "dot must replay the edit");
    assert_eq!(h.state.cursor(), (3, 1), "edit's confirm move must apply");
}

#[test]
fn mouse_capture_failure_warns_and_keeps_keyboard_usable() {
    // #104：擷取失敗不中止啟動；狀態列留一則警告，鍵盤照常可用。終端機
    // 序列沒有注入點（見 spec Testing Decisions），此處走 `main` 的
    // production 通報接縫，經 `Harness` 的一行委派。
    let mut h = Harness::new(80, 20);
    h.warn_mouse_capture_failed("unsupported");
    let msg = h.state.status().unwrap_or_default().to_string();
    assert!(
        msg.contains("滑鼠擷取失敗") && msg.contains("unsupported"),
        "status must warn about capture failure, got: {msg}"
    );
    assert_eq!(
        msg.matches("滑鼠擷取失敗").count(),
        1,
        "exactly one warning status must exist"
    );
    // 警告後 app 仍可用：按 `l` 把格游標移到 B1。
    h.press(KeyCode::Char('l'));
    assert_eq!(h.state.cursor(), (0, 1), "keyboard must stay usable");
    h.render();
    let status = h.status_rows()[0].clone();
    assert_eq!(
        status.matches("滑鼠擷取失敗").count(),
        1,
        "warning must render exactly once in the status bar:\n{status}"
    );
}

#[test]
fn mouse_click_works_with_vim_disabled() {
    // #104／US29：滑鼠不依賴 Vim 開關，關閉時點擊行為相同。
    let mut h = Harness::new(80, 20);
    h.state.set_vim(false);
    h.render();
    let (x, y) = screen_cell(&h, "B", "3");
    left_click(&mut h, x, y);
    assert_eq!(h.state.cursor(), (2, 1));
    assert_eq!(h.state.mode(), Mode::Normal);
}

#[test]
fn mouse_click_lands_correctly_with_tall_rows_and_wrapped_text() {
    // #104：命中 y 累加顯示列高，不假設一邏輯列一顯示行。
    let mut h = Harness::new(80, 20);
    for _ in 0..6 {
        h.press(KeyCode::Char('+'));
    }
    assert_eq!(h.state.row_height(0), 7);
    h.render();
    // 列 0 佔 y=2..=8，列 1 自 y=9 起；座標由畫面列號推導。
    let (x, y) = screen_cell(&h, "B", "2");
    left_click(&mut h, x, y);
    assert_eq!(h.state.cursor(), (1, 1));

    // 折行：W 開啟後長文把列 0 撐成兩行，列 1 自 y=4 起。
    let mut w = Harness::new(80, 20);
    w.stage_cell(0, 0, ModelCell::from_input("hello world long text"));
    w.press(KeyCode::Char('W'));
    w.render();
    let (x, y) = screen_cell(&w, "B", "2");
    left_click(&mut w, x, y);
    assert_eq!(w.state.cursor(), (1, 1));
}

#[test]
fn mouse_click_lands_correctly_in_clipped_last_column() {
    // #104：最後一欄被右邊框裁切時，欄內 x 仍命中該欄；邊框本身忽略。
    let mut h = Harness::new(80, 20);
    h.stage_col_width(0, 75);
    h.render();
    left_click(&mut h, 60, 3);
    assert_eq!(h.state.cursor(), (1, 0));
    left_click(&mut h, 79, 3);
    assert_eq!(h.state.cursor(), (1, 0), "right border must be ignored");
}

// ---- 滑鼠：拖曳選取（#103） ----

#[test]
fn mouse_drag_selects_range_live_and_stays_visual_after_release() {
    // #105／US3：按住拖曳即時更新 Visual 選取，放開後仍留在 Visual，
    // `y` 以該選取為目標；拖曳不影響未存檔狀態、不進復原棧。
    let mut h = Harness::new(80, 20);
    h.render();
    let (ax, ay) = screen_cell(&h, "A", "1");
    left_click(&mut h, ax, ay);
    assert_eq!(h.state.cursor(), (0, 0));
    assert_eq!(h.state.mode(), Mode::Normal);

    // 每次跨格都即時更新：A1→B1→B2→C3。
    let (bx, by) = screen_cell(&h, "B", "1");
    left_drag(&mut h, bx, by);
    assert_eq!(h.state.mode(), Mode::Visual, "first drag enters Visual");
    assert_eq!(h.state.selection_footprint().bounds(), (0, 0, 0, 1));
    assert_eq!(
        h.state.selection().anchor,
        Some((0, 0)),
        "press cell anchors"
    );

    let (bx, by) = screen_cell(&h, "B", "2");
    left_drag(&mut h, bx, by);
    h.render();
    assert!(
        h.buffer_text().contains("A1:B2"),
        "drag must update live:\n{}",
        h.buffer_text()
    );

    let (cx, cy) = screen_cell(&h, "C", "3");
    left_drag(&mut h, cx, cy);
    assert_eq!(h.state.selection_footprint().bounds(), (0, 0, 2, 2));
    h.render();
    let text = h.buffer_text();
    assert!(text.contains("[V]"), "drag must stay Visual:\n{text}");
    assert!(text.contains("A1:C3"), "status must show range:\n{text}");
    assert!(!h.state.is_dirty(), "drag must not change file content");
    assert_eq!(h.state.undo_depth(), 0, "drag must not record undo");

    // 放開後仍在 Visual，選取不變；`y` 以該選取為目標。
    left_up(&mut h, cx, cy);
    assert_eq!(h.state.mode(), Mode::Visual, "release keeps the range");
    assert_eq!(h.state.selection_footprint().bounds(), (0, 0, 2, 2));
    h.press(KeyCode::Char('y'));
    let clip = h.state.clipboard().expect("y must copy the dragged range");
    assert_eq!((clip.rows, clip.cols), (3, 3));
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.undo_depth(), 0, "yank must not record undo");
}

#[test]
fn mouse_drag_reverse_produces_same_normalized_rectangle() {
    // #105／US4：右下往左上拖與左上往右下拖得到同一個矩形；畫面選取與
    // 狀態列範圍一致（選取格黃底、游標格藍底、範圍外無底色）。
    let mut forward = Harness::new(80, 20);
    forward.render();
    let (ax, ay) = screen_cell(&forward, "A", "1");
    let (cx, cy) = screen_cell(&forward, "C", "3");
    let (bx, by) = screen_cell(&forward, "B", "2");
    let (ex, ey) = screen_cell(&forward, "E", "5");
    left_click(&mut forward, ax, ay);
    left_drag(&mut forward, cx, cy);
    left_up(&mut forward, cx, cy);

    let mut reverse = Harness::new(80, 20);
    reverse.render();
    let (rax, ray) = screen_cell(&reverse, "A", "1");
    let (rcx, rcy) = screen_cell(&reverse, "C", "3");
    left_click(&mut reverse, rcx, rcy);
    left_drag(&mut reverse, rax, ray);
    left_up(&mut reverse, rax, ray);

    assert_eq!(reverse.state.mode(), Mode::Visual);
    assert_eq!(reverse.state.cursor(), (0, 0), "drag cell is the cursor");
    assert_eq!(
        reverse.state.selection().anchor,
        Some((2, 2)),
        "press cell is the anchor"
    );
    assert_eq!(reverse.state.selection_footprint().bounds(), (0, 0, 2, 2));
    assert_eq!(
        forward.state.selection_footprint().bounds(),
        reverse.state.selection_footprint().bounds()
    );

    forward.render();
    reverse.render();
    for h in [&forward, &reverse] {
        let text = h.buffer_text();
        assert!(text.contains("A1:C3"), "status must show A1:C3:\n{text}");
        // 畫面選取與狀態列一致：矩形內 B2 是選取底色，矩形外 E5 無底色。
        assert_eq!(
            cell_bg(h, bx, by),
            ratatui::style::Color::Yellow,
            "selected cell must be highlighted"
        );
        assert_ne!(
            cell_bg(h, ex, ey),
            ratatui::style::Color::Yellow,
            "cell outside the range must stay unselected"
        );
    }
}

#[test]
fn mouse_drag_outside_grid_clamps_to_nearest_visible_cell() {
    // #105／US9：拖出 grid 邊界夾到最近合法可見格，不 panic。
    let mut h = Harness::new(80, 20);
    h.render();
    let (bx, by) = screen_cell(&h, "B", "2");
    left_click(&mut h, bx, by);
    // 固定 80×20：14 列資料（最後一列 y=15）、5 欄可見（最後一欄 E），
    // 狀態列 y=17..19 與超界值都夾到 E14。
    left_drag(&mut h, 79, 18);
    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(h.state.selection_footprint().bounds(), (1, 1, 13, 4));
    left_drag(&mut h, 65535, 65535);
    assert_eq!(
        h.state.selection_footprint().bounds(),
        (1, 1, 13, 4),
        "out-of-range coordinates clamp, not panic"
    );
    left_up(&mut h, 65535, 65535);
    assert_eq!(h.state.mode(), Mode::Visual, "range > 1 cell stays Visual");
    h.render();
    assert!(
        h.buffer_text().contains("B2:E14"),
        "status must show clamped range:\n{}",
        h.buffer_text()
    );

    // 另一側：拖到左上角外夾到 A1。
    let mut up = Harness::new(80, 20);
    up.render();
    let (bx, by) = screen_cell(&up, "B", "2");
    left_click(&mut up, bx, by);
    left_drag(&mut up, 0, 0);
    assert_eq!(up.state.selection_footprint().bounds(), (0, 0, 1, 1));
    assert_eq!(up.state.mode(), Mode::Visual);
}

#[test]
fn mouse_drag_back_to_pressed_cell_exits_visual_on_release() {
    // #105：拖出去再拖回按下格，正規化選取只有一格；放開回 Normal，
    // 不留下單格選取。
    let mut h = Harness::new(80, 20);
    h.render();
    let (ax, ay) = screen_cell(&h, "A", "1");
    let (bx, by) = screen_cell(&h, "B", "2");
    left_click(&mut h, ax, ay);
    left_drag(&mut h, bx, by);
    assert_eq!(h.state.mode(), Mode::Visual);
    left_drag(&mut h, ax, ay);
    assert_eq!(h.state.selection_footprint().bounds(), (0, 0, 0, 0));

    left_up(&mut h, ax, ay);
    assert_eq!(h.state.mode(), Mode::Normal, "one-cell release collapses");
    assert_eq!(h.state.selection().anchor, None);
    h.render();
    let text = h.buffer_text();
    assert!(text.contains("[N]"), "must be back to Normal:\n{text}");
    assert!(!text.contains("A1:A1"), "no single-cell range:\n{text}");
}

#[test]
fn mouse_click_without_drag_ends_normal_without_selection() {
    // #105／US6：只有按下與放開（同格、沒有 Drag）留在 Normal，選取不存在。
    let mut h = Harness::new(80, 20);
    h.render();
    let (x, y) = screen_cell(&h, "B", "3");
    left_click(&mut h, x, y);
    left_up(&mut h, x, y);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor(), (2, 1));
    assert_eq!(h.state.selection().anchor, None);
    let (t, l, b, r) = h.state.selection_footprint().bounds();
    assert_eq!((t, l, b, r), (2, 1, 2, 1));
    h.render();
    let text = h.buffer_text();
    assert!(text.contains("[N]"), "click must stay Normal:\n{text}");
    assert!(!text.contains("B3:B3"), "no single-cell range:\n{text}");
    assert_eq!(h.state.undo_depth(), 0);
}

#[test]
fn mouse_release_on_header_or_border_does_not_collapse_visual() {
    // #104：標頭／邊框／狀態列上的按下與放開都不得改變可觀察狀態；放開
    // 即使屬於被忽略的點擊對，也不能收合鍵盤建立的單格 Visual。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('v'));
    assert_eq!(h.state.mode(), Mode::Visual);
    let anchor = h.state.selection().anchor;
    let bounds = h.state.selection_footprint().bounds();
    h.render();

    for (x, y) in [(33, 1), (0, 3), (79, 3), (10, 18)] {
        left_click(&mut h, x, y);
        left_up(&mut h, x, y);
        assert_eq!(h.state.mode(), Mode::Visual, "({x},{y}) must keep Visual");
        assert_eq!(h.state.selection().anchor, anchor, "({x},{y}) anchor");
        assert_eq!(
            h.state.selection_footprint().bounds(),
            bounds,
            "({x},{y}) selection"
        );
    }

    // 對照：放開在資料格上仍會收合單格選取。
    let (x, y) = screen_cell(&h, "A", "1");
    left_up(&mut h, x, y);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.selection().anchor, None);
}

#[test]
fn mouse_redrag_in_visual_replaces_selection_anchored_at_new_press() {
    // #105／US8：#104 的按下先收合舊選取，Drag 再以新的按下格為錨點，
    // 所以 Visual 中重新拖一段會換成新選取。
    let mut h = Harness::new(80, 20);
    h.render();
    let (ax, ay) = screen_cell(&h, "A", "1");
    let (bx, by) = screen_cell(&h, "B", "2");
    left_click(&mut h, ax, ay);
    left_drag(&mut h, bx, by);
    left_up(&mut h, bx, by);
    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(h.state.selection_footprint().bounds(), (0, 0, 1, 1));

    let (cx, cy) = screen_cell(&h, "C", "3");
    let (dx, dy) = screen_cell(&h, "D", "4");
    left_click(&mut h, cx, cy);
    assert_eq!(
        h.state.mode(),
        Mode::Normal,
        "new press collapses the range"
    );
    assert_eq!(h.state.selection().anchor, None);
    left_drag(&mut h, dx, dy);
    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(
        h.state.selection().anchor,
        Some((2, 2)),
        "new press cell anchors"
    );
    assert_eq!(h.state.selection_footprint().bounds(), (2, 2, 3, 3));
    left_up(&mut h, dx, dy);
    assert_eq!(h.state.mode(), Mode::Visual);
    h.render();
    let text = h.buffer_text();
    assert!(text.contains("C3:D4"), "new range:\n{text}");
    assert!(!text.contains("A1:B2"), "old range must be gone:\n{text}");
}

#[test]
fn mouse_drag_does_not_touch_undo_dot_replay_or_dirty() {
    // #105：拖曳與放開不進復原棧、不改 `.` 重播內容、不影響未存檔變更。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "hi");
    h.press(KeyCode::Enter); // 提交 A1 並下移；Repeat 記住這次編輯
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cell_text(0, 0), "hi");
    assert_eq!(h.state.undo_depth(), 1);
    assert!(h.state.is_dirty());

    h.render();
    let (ax, ay) = screen_cell(&h, "A", "1");
    let (cx, cy) = screen_cell(&h, "C", "3");
    left_click(&mut h, ax, ay);
    left_drag(&mut h, cx, cy);
    left_up(&mut h, cx, cy);
    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(h.state.undo_depth(), 1, "drag must not push undo");
    assert!(h.state.is_dirty(), "drag must not change unsaved state");

    // `.` 仍重播剛才的編輯：Esc 離開 Visual 後在拖曳終點 C3 重播。
    h.press(KeyCode::Esc);
    assert_eq!(h.state.mode(), Mode::Normal);
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.cell_text(2, 2), "hi", "dot must replay the edit");
    assert_eq!(h.state.cursor(), (3, 2), "edit's confirm move must apply");
}

#[test]
fn mouse_drag_release_lets_d_cut_the_selected_range() {
    // #105／US5：放開後仍在 Visual，`d` 以拖曳出的範圍為目標。
    let mut h = Harness::new(80, 20);
    h.stage_cell(0, 0, ModelCell::from_input("x"));
    h.render();
    let (ax, ay) = screen_cell(&h, "A", "1");
    let (cx, cy) = screen_cell(&h, "C", "3");
    left_click(&mut h, ax, ay);
    left_drag(&mut h, cx, cy);
    left_up(&mut h, cx, cy);
    assert_eq!(h.state.mode(), Mode::Visual);

    h.press(KeyCode::Char('d'));
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cell_text(0, 0), "", "cut must clear the range");
    assert_eq!(h.state.undo_depth(), 1, "cut is the only undo push");
    let clip = h.state.clipboard().expect("cut must fill clipboard");
    assert_eq!((clip.rows, clip.cols), (3, 3));
}

#[test]
fn mouse_drag_discards_pending_numeric_prefix() {
    // #105：Drag 走既有相對移動路徑，數字前綴照既有規則丟棄、不套用。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('3'));
    assert_eq!(h.state.pending_count(), Some(3));
    h.render();
    let (bx, by) = screen_cell(&h, "B", "2");
    left_drag(&mut h, bx, by);
    assert_eq!(h.state.pending_count(), None, "drag must discard the count");
    assert_eq!(h.state.cursor(), (1, 1), "drag moves one cell, not three");
    assert_eq!(h.state.mode(), Mode::Visual);
}

#[test]
fn mouse_drag_in_insert_keeps_editing() {
    // #105：Insert 的滑鼠語意只有點擊；拖曳／放開不切換模式（ADR-0014）。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "x");
    h.render();
    let (bx, by) = screen_cell(&h, "B", "2");
    left_drag(&mut h, bx, by);
    left_up(&mut h, bx, by);
    assert_eq!(h.state.mode(), Mode::Insert);
    assert_eq!(h.state.cursor(), (0, 0));
    assert_eq!(h.state.selection().anchor, None);
    assert_eq!(editing(&h.state).text(), "x");
    assert!(!h.state.is_dirty(), "drag must not commit");
}

#[test]
fn mouse_drag_works_with_vim_disabled() {
    // #105／US29：關閉 Vim 時拖曳建立相同的選取；沒拖的點擊仍回 Normal。
    let mut h = Harness::new(80, 20);
    h.state.set_vim(false);
    h.render();
    let (ax, ay) = screen_cell(&h, "A", "1");
    let (cx, cy) = screen_cell(&h, "C", "3");
    left_click(&mut h, ax, ay);
    left_drag(&mut h, cx, cy);
    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(h.state.selection_footprint().bounds(), (0, 0, 2, 2));
    h.render();
    assert!(h.buffer_text().contains("A1:C3"));
    left_up(&mut h, cx, cy);
    assert_eq!(h.state.mode(), Mode::Visual, "release keeps the range");

    let (bx, by) = screen_cell(&h, "B", "2");
    left_click(&mut h, bx, by);
    left_up(&mut h, bx, by);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.selection().anchor, None);
}

// ---- 清單類覆蓋的點擊（ADR-0057） ----

/// 在 (row, col) 設一個字母書籤（滑鼠測試只透過使用者路徑準備狀態）。
fn mark_at(h: &mut Harness, letter: char, row: usize, col: usize) {
    h.place_cursor(row, col);
    h.press(KeyCode::Char('m'));
    h.press(KeyCode::Char(letter));
}

#[test]
fn list_click_moves_the_cursor_and_clicking_the_cursor_row_jumps() {
    // ADR-0057：清單類覆蓋的列點擊移動清單游標；點到已在游標上的列＝Enter
    // （先關清單再跳，狀態列看得到目標位址）。
    let mut h = Harness::new(80, 20);
    mark_at(&mut h, 'a', 2, 2); // C3
    mark_at(&mut h, 'b', 5, 3); // D6
    h.place_cursor(0, 0);
    assert!(!type_cmd(&mut h, "marks"));
    h.render();
    assert_eq!(h.state.overlay().cursor(), Some(0));

    // 清單第二列（螢幕 y=2）＝書籤 b：第一次點只移動游標、不關閉。
    left_click(&mut h, 10, 2);
    assert_eq!(
        h.state.overlay().cursor(),
        Some(1),
        "the click moves the list cursor"
    );
    assert_eq!(
        h.state.overlay().kind(),
        Some(OverlayKind::Marks),
        "moving the cursor keeps the list open"
    );
    assert_eq!(h.state.cursor(), (0, 0), "the grid cursor stays put");

    // 同一列再點一次：等於 Enter。
    left_click(&mut h, 10, 2);
    assert_eq!(h.state.overlay().kind(), None, "the second click closes it");
    assert_eq!(h.state.cursor(), (5, 3), "the jump lands on mark b");
}

#[test]
fn sheet_list_click_moves_and_clicking_the_cursor_row_switches() {
    // ADR-0057：工作表清單沒有預覽列；同一組點擊以「仍開著／切換」驗證。
    let mut h = Harness::new(80, 20);
    assert!(!type_cmd(&mut h, "sheetnew Data"));
    assert!(!type_cmd(&mut h, "sheetnew Summary"));
    assert!(!type_cmd(&mut h, "sheets"));
    h.render();
    assert_eq!(
        h.state.overlay().cursor(),
        Some(2),
        "the list starts on the active sheet"
    );

    // 第一列＝Sheet1（索引 0）：第一次點只移動，不切表。
    left_click(&mut h, 10, 1);
    assert_eq!(h.state.overlay().cursor(), Some(0));
    assert_eq!(
        h.state.overlay().kind(),
        Some(OverlayKind::Sheets),
        "the first click keeps the list open"
    );
    assert_eq!(h.state.active_sheet(), 2, "the active sheet is untouched");

    left_click(&mut h, 10, 1);
    assert_eq!(h.state.overlay().kind(), None);
    assert_eq!(h.state.active_sheet(), 0);
    assert_eq!(h.state.status(), Some("工作表 Sheet1"));

    // ADR-0057 §4：清單游標在作用中的那張時，點它只關清單——不重選、不重報。
    assert!(!type_cmd(&mut h, "sheets"));
    h.render();
    assert_eq!(h.state.overlay().cursor(), Some(0));
    left_click(&mut h, 10, 1);
    assert_eq!(
        h.state.overlay().kind(),
        None,
        "one click on the active row closes the list"
    );
    assert_eq!(h.state.active_sheet(), 0, "the active sheet is unchanged");
    assert_eq!(
        h.state.status(),
        Some("工作表 Sheet1"),
        "closing on the active row must not re-report it"
    );
}

#[test]
fn list_click_ignores_chrome_blank_rows_and_disabled_mouse() {
    // ADR-0057：只有畫出來的內容列能命中；框線、footer、預覽列、末項以下的
    // 空白都不關、不動。`:set mouse off` 之後連清單的點擊也不作用。
    let mut h = Harness::new(80, 20);
    mark_at(&mut h, 'a', 0, 0);
    mark_at(&mut h, 'b', 1, 0);
    assert!(!type_cmd(&mut h, "marks"));
    h.render();
    let grid_cursor = h.state.cursor();
    // 版面由 `geometry().content` 推導，不重抄 80×20 的常數（模組測試釘
    // 住那個矩形，這裡只釘路由）。
    let content = h.state.overlay().geometry().content;
    let (left, top) = (content.x, content.y);
    let (right, bottom) = (
        content.x + content.width - 1,
        content.y + content.height - 1,
    );
    for (column, row) in [
        (10, top - 1),    // 上邊框與標題
        (left - 1, top),  // 左邊框欄
        (right + 1, top), // 右邊框欄
        (10, bottom + 1), // 預覽列
        (10, bottom + 2), // footer
        (10, bottom + 3), // 下邊框
        (10, top + 8),    // 末項以下的空白（只有 2 個書籤）
    ] {
        left_click(&mut h, column, row);
        assert_eq!(
            h.state.overlay().cursor(),
            Some(0),
            "({column},{row}) moved the list cursor"
        );
        assert_eq!(
            h.state.overlay().kind(),
            Some(OverlayKind::Marks),
            "({column},{row}) closed the list"
        );
        assert_eq!(
            h.state.cursor(),
            grid_cursor,
            "({column},{row}) moved the grid cursor"
        );
    }

    // 清單中的其他滑鼠事件仍不作用（ADR-0057 §1：Up、拖曳、移動、右／
    // 中鍵都不算點擊）。
    left_up(&mut h, 10, 2);
    left_drag(&mut h, 10, 2);
    h.mouse(MouseEventKind::Moved, 10, 2);
    h.mouse(MouseEventKind::Down(MouseButton::Right), 10, 2);
    h.mouse(MouseEventKind::Down(MouseButton::Middle), 10, 2);
    assert_eq!(
        h.state.overlay().cursor(),
        Some(0),
        "other events move nothing"
    );
    assert_eq!(h.state.overlay().kind(), Some(OverlayKind::Marks));
    assert_eq!(h.state.mode(), Mode::Normal, "no drag selection in a list");

    // 關閉滑鼠後，清單中的點擊一律忽略（`:set mouse off` 的降級）。
    h.press(KeyCode::Esc);
    assert!(!type_cmd(&mut h, "set mouse off"));
    assert!(!type_cmd(&mut h, "marks"));
    h.render();
    left_click(&mut h, 10, 2);
    assert_eq!(
        h.state.overlay().cursor(),
        Some(0),
        "mouse off: no movement"
    );
    left_click(&mut h, 10, 2);
    assert_eq!(
        h.state.overlay().kind(),
        Some(OverlayKind::Marks),
        "mouse off: the second click must not activate"
    );
}
