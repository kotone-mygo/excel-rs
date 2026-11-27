//! 欄列標頭高亮（ADR-0061）：游標與選取對應的欄名標頭、列號標頭。
//!
//! 只從畫面看：`Harness` 的 `TestBackend` buffer 讀欄名標頭與列號標頭的
//! 底色、前景與修飾鍵；選取語意由既有的 footprint 測試釘住。

use crossterm::event::{KeyCode, MouseEventKind};
use ratatui::style::{Color, Modifier};

use crate::model::DEFAULT_COL_WIDTH;
use crate::test_support::{
    Harness, cell_bg, cell_fg, cell_modifier, column_x, divider_x, row_with, row_y, select_rect,
    type_cmd,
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

// ---- 游標與選取的欄列標頭（ADR-0061） ----

#[test]
fn a_single_cell_lights_its_column_and_row_headers() {
    let mut h = Harness::new(80, 20);
    h.place_cursor(2, 2);
    h.render();

    let (cx, cy) = column_header(&h, "C");
    assert_eq!(cell_bg(&h, cx, cy), Color::Blue, "the C header");
    assert_eq!(
        cell_fg(&h, cx, cy),
        Color::Reset,
        "the cursor header keeps the default fg"
    );
    assert!(
        cell_modifier(&h, cx, cy).contains(Modifier::BOLD),
        "the cursor header is bold"
    );

    let (rx, ry) = row_header(&h, "3");
    assert_eq!(cell_bg(&h, rx, ry), Color::Blue, "the row 3 header");
    assert_eq!(
        cell_bg(&h, ROW_HEADER_W, ry),
        Color::Blue,
        "the row header covers its full width"
    );
    assert!(
        cell_modifier(&h, rx, ry).contains(Modifier::BOLD),
        "the cursor row header is bold"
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
        let (x, y) = column_header(&h, name);
        assert_eq!(cell_bg(&h, x, y), Color::Yellow, "column {name}");
        assert_eq!(cell_fg(&h, x, y), Color::Black, "column {name} fg");
        assert!(
            !cell_modifier(&h, x, y).contains(Modifier::BOLD),
            "a selected header is not bold"
        );
    }
    let (ex, ey) = column_header(&h, "E");
    assert_eq!(
        cell_bg(&h, ex + DEFAULT_COL_WIDTH - 1, ey),
        Color::Yellow,
        "the E header covers its full column width"
    );
    for offset in 0..COLUMN_SPACING {
        assert_eq!(
            cell_bg(&h, ex + DEFAULT_COL_WIDTH + offset, ey),
            Color::Reset,
            "the column spacing after E stays plain ({offset})"
        );
    }
    let (gx, gy) = column_header(&h, "G");
    assert_eq!(cell_bg(&h, gx, gy), Color::Blue, "the cursor column G");

    for label in ["5", "6"] {
        let (x, y) = row_header(&h, label);
        assert_eq!(cell_bg(&h, x, y), Color::Yellow, "row {label}");
        assert_eq!(cell_fg(&h, x, y), Color::Black, "row {label} fg");
    }
    let (_, y7) = row_header(&h, "7");
    assert_eq!(cell_bg(&h, 1, y7), Color::Blue, "the cursor row 7");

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
        let (x, y) = column_header(&h, name);
        assert_eq!(cell_bg(&h, x, y), Color::Blue, "merged column {name}");
    }
    for label in ["2", "3"] {
        let (x, y) = row_header(&h, label);
        assert_eq!(cell_bg(&h, x, y), Color::Blue, "merged row {label}");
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
        let (x, y) = column_header(&h, name);
        assert_eq!(cell_bg(&h, x, y), Color::Yellow, "column {name}");
    }
    let (ex, ey) = column_header(&h, "E");
    assert_eq!(cell_bg(&h, ex, ey), Color::Blue, "the cursor column E");

    for label in ["1", "2", "3", "4"] {
        let (x, y) = row_header(&h, label);
        assert_eq!(cell_bg(&h, x, y), Color::Yellow, "row {label}");
    }
    let (_, y5) = row_header(&h, "5");
    assert_eq!(cell_bg(&h, 1, y5), Color::Blue, "the cursor row 5");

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
        assert_eq!(
            cell_bg(&h, x, y + offset),
            Color::Blue,
            "display line {offset} of row 3"
        );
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
        let (x, y) = column_header(&h, name);
        assert_eq!(cell_bg(&h, x, y), Color::Yellow, "visible column {name}");
    }
    let (ex, ey) = column_header(&h, "E");
    assert_eq!(cell_bg(&h, ex, ey), Color::Blue, "the cursor column E");
}

#[test]
fn a_wider_selection_keeps_the_cursor_merge_blue_and_the_rest_yellow() {
    let mut h = Harness::new(80, 20);
    select_rect(&mut h, 1, 1, 2, 2);
    type_cmd(&mut h, "merge");
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('v'));
    h.place_cursor(1, 1);
    h.render();

    for name in ["B", "C"] {
        let (x, y) = column_header(&h, name);
        assert_eq!(
            cell_bg(&h, x, y),
            Color::Blue,
            "merged cursor column {name}"
        );
    }
    let (ax, ay) = column_header(&h, "A");
    assert_eq!(
        cell_bg(&h, ax, ay),
        Color::Yellow,
        "A belongs to the wider selection"
    );
    for label in ["2", "3"] {
        let (x, y) = row_header(&h, label);
        assert_eq!(cell_bg(&h, x, y), Color::Blue, "merged cursor row {label}");
    }
    let (_, y1) = row_header(&h, "1");
    assert_eq!(
        cell_bg(&h, 1, y1),
        Color::Yellow,
        "row 1 belongs to the wider selection"
    );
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

    let (_, y1) = row_header(&h, "1");
    assert_eq!(
        cell_bg(&h, 1, y1),
        Color::Blue,
        "the cursor row is still on screen"
    );
    let (dx, dy) = column_header(&h, "D");
    assert_eq!(
        cell_bg(&h, dx, dy),
        Color::Reset,
        "D is outside the footprint"
    );
}
