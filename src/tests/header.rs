//! 欄列標頭高亮（ADR-0061）：游標與選取對應的欄名標頭、列號標頭。
//!
//! 只從畫面看：`Harness` 的 `TestBackend` buffer 讀欄名標頭與列號標頭的
//! 底色、前景與修飾鍵；選取語意由既有的 footprint 測試釘住。

use crossterm::event::{KeyCode, MouseEventKind};
use ratatui::style::{Color, Modifier};

use crate::model::DEFAULT_COL_WIDTH;
use crate::test_support::{
    Harness, cell_bg, cell_fg, cell_modifier, column_x, divider_x, row_with, row_y, screen_cell,
    select_rect, type_cmd,
};
use crate::ui::ROW_HEADER_W;
use crate::ui::viewport::COLUMN_SPACING;

/// 欄名標頭的畫面座標（`y=1`；字母在格首）。
fn column_header(h: &Harness, name: &str) -> (u16, u16) {
    (column_x(h, name), 1)
}

/// 列號標頭的畫面座標（第一格 `x=1`；數字在格首）。
fn row_header(h: &Harness, label: &str) -> (u16, u16) {
    (1, row_y(h, label))
}

/// 斷言標頭是中性灰底白字；`bold` 是游標那一欄／列（ADR-0061 §2 修訂）。
fn assert_header(h: &Harness, (x, y): (u16, u16), bold: bool) {
    assert_eq!(cell_bg(h, x, y), Color::DarkGray, "header bg at ({x}, {y})");
    assert_eq!(cell_fg(h, x, y), Color::White, "header fg at ({x}, {y})");
    assert_eq!(
        cell_modifier(h, x, y).contains(Modifier::BOLD),
        bold,
        "header bold at ({x}, {y})"
    );
}

// ---- 游標與選取的欄列標頭（ADR-0061） ----

#[test]
fn a_single_cell_lights_its_column_and_row_headers() {
    let mut h = Harness::new(80, 20);
    h.place_cursor(2, 2);
    h.render();

    assert_header(&h, column_header(&h, "C"), true);
    let (rx, ry) = row_header(&h, "3");
    assert_header(&h, (rx, ry), true);
    assert_eq!(
        cell_bg(&h, ROW_HEADER_W, ry),
        Color::DarkGray,
        "the row header covers its full width"
    );

    // 標頭條與它底下／旁邊的游標格不能同色：同色時兩者在實機上黏成一整塊，
    // 2026-11-27 的回報就是這樣（ADR-0061 §2 修訂）。這裡比的是兩塊畫面的
    // 關係，不是一個字面顏色，所以換色不會把測試弄成必然失敗。
    let (cx, cy) = screen_cell(&h, "C", "3");
    assert_ne!(
        cell_bg(&h, column_x(&h, "C"), 1),
        cell_bg(&h, cx, cy),
        "the C header must not merge with the cursor cell under it"
    );
    assert_ne!(
        cell_bg(&h, 1, ry),
        cell_bg(&h, cx, cy),
        "the row 3 header must not merge with the cursor cell beside it"
    );

    let (bx, by) = column_header(&h, "B");
    assert_eq!(cell_bg(&h, bx, by), Color::Reset, "B is outside the cursor");
    let (_, ry2) = row_header(&h, "2");
    assert_eq!(
        cell_bg(&h, 1, ry2),
        Color::Reset,
        "row 2 is outside the cursor"
    );
    assert_eq!(cell_bg(&h, 1, 1), Color::Reset, "the corner stays plain");
}

#[test]
fn a_visual_selection_lights_every_covered_header() {
    let mut h = Harness::new(80, 20);
    select_rect(&mut h, 4, 4, 6, 6);
    h.render();

    for name in ["E", "F"] {
        assert_header(&h, column_header(&h, name), false);
    }
    let (ex, ey) = column_header(&h, "E");
    assert_eq!(
        cell_bg(&h, ex + DEFAULT_COL_WIDTH - 1, ey),
        Color::DarkGray,
        "the E header covers its full column width"
    );
    for offset in 0..COLUMN_SPACING {
        assert_eq!(
            cell_bg(&h, ex + DEFAULT_COL_WIDTH + offset, ey),
            Color::Reset,
            "the column spacing after E stays plain ({offset})"
        );
    }
    assert_header(&h, column_header(&h, "G"), true);

    for label in ["5", "6"] {
        assert_header(&h, row_header(&h, label), false);
    }
    assert_header(&h, row_header(&h, "7"), true);

    for name in ["C", "D"] {
        let (x, y) = column_header(&h, name);
        assert_eq!(
            cell_bg(&h, x, y),
            Color::Reset,
            "column {name} is outside the selection"
        );
    }
    let (_, y8) = row_header(&h, "8");
    assert_eq!(
        cell_bg(&h, 1, y8),
        Color::Reset,
        "row 8 is outside the selection"
    );
}

#[test]
fn a_merged_region_lights_all_of_its_columns_and_rows() {
    let mut h = Harness::new(80, 20);
    select_rect(&mut h, 1, 1, 2, 2);
    type_cmd(&mut h, "merge");
    h.place_cursor(1, 1);
    h.render();

    for name in ["B", "C"] {
        assert_header(&h, column_header(&h, name), true);
    }
    for label in ["2", "3"] {
        assert_header(&h, row_header(&h, label), true);
    }
    let (ax, ay) = column_header(&h, "A");
    assert_eq!(cell_bg(&h, ax, ay), Color::Reset, "A is outside the merge");
    let (_, y1) = row_header(&h, "1");
    assert_eq!(
        cell_bg(&h, 1, y1),
        Color::Reset,
        "row 1 is outside the merge"
    );
}

#[test]
fn frozen_headers_light_on_both_sides_and_dividers_stay_plain() {
    let mut h = Harness::new(80, 20);
    h.place_cursor(2, 2);
    type_cmd(&mut h, "freeze");
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('v'));
    h.place_cursor(4, 4);
    h.render();

    for name in ["A", "B", "C", "D"] {
        assert_header(&h, column_header(&h, name), false);
    }
    assert_header(&h, column_header(&h, "E"), true);

    for label in ["1", "2", "3", "4"] {
        assert_header(&h, row_header(&h, label), false);
    }
    assert_header(&h, row_header(&h, "5"), true);

    let divider = divider_x(&h);
    assert_eq!(
        cell_bg(&h, divider, 1),
        Color::Reset,
        "the vertical divider header is not part of the footprint"
    );
    let horizontal = row_with(&h, "┼");
    assert_eq!(
        cell_bg(&h, 1, horizontal),
        Color::Reset,
        "the horizontal divider row is not part of the footprint"
    );
}

#[test]
fn a_tall_rows_header_covers_every_display_line() {
    let mut h = Harness::new(80, 20);
    h.place_cursor(2, 2);
    h.press(KeyCode::Char('+'));
    h.press(KeyCode::Char('+'));
    h.render();

    let (x, y) = row_header(&h, "3");
    for offset in 0..3 {
        assert_header(&h, (x, y + offset), true);
    }
    let (_, y4) = row_header(&h, "4");
    assert_eq!(cell_bg(&h, 1, y4), Color::Reset, "row 4 is outside it");
}

#[test]
fn a_scrolled_view_lights_only_the_visible_part_of_the_selection() {
    let mut h = Harness::new(80, 20);
    h.place_cursor(0, 2);
    h.press(KeyCode::Char('v'));
    h.place_cursor(0, 4);
    h.mouse(MouseEventKind::ScrollRight, 10, 5);
    h.mouse(MouseEventKind::ScrollRight, 10, 5);
    assert_eq!(h.state.viewport().left, 2, "the wheel scrolls to C");
    h.render();

    for name in ["C", "D"] {
        assert_header(&h, column_header(&h, name), false);
    }
    assert_header(&h, column_header(&h, "E"), true);
}

#[test]
fn a_wider_selection_keeps_the_cursor_merge_bold_and_the_rest_plain() {
    let mut h = Harness::new(80, 20);
    select_rect(&mut h, 1, 1, 2, 2);
    type_cmd(&mut h, "merge");
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('v'));
    h.place_cursor(1, 1);
    h.render();

    for name in ["B", "C"] {
        assert_header(&h, column_header(&h, name), true);
    }
    assert_header(&h, column_header(&h, "A"), false);
    for label in ["2", "3"] {
        assert_header(&h, row_header(&h, label), true);
    }
    assert_header(&h, row_header(&h, "1"), false);
}

#[test]
fn an_off_screen_cursor_column_keeps_the_visible_row_header() {
    let mut h = Harness::new(80, 20);
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('v'));
    h.place_cursor(0, 2);
    for _ in 0..3 {
        h.mouse(MouseEventKind::ScrollRight, 10, 5);
    }
    assert_eq!(h.state.viewport().left, 3, "the wheel scrolls past C");
    h.render();

    assert_header(&h, row_header(&h, "1"), true);
    let (dx, dy) = column_header(&h, "D");
    assert_eq!(
        cell_bg(&h, dx, dy),
        Color::Reset,
        "D is outside the footprint"
    );
}
