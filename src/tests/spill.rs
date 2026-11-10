//! 左右溢出顯示與欄寬推移。
//!
//! #131 從 `src/tests.rs` 依區域拆出；行為與介面不變。

use crossterm::event::{KeyCode, MouseEventKind};

use crate::model::{MAX_COLS, MAX_ROWS};

use crate::test_support::*;
use crate::vim::Mode;

// ---- 欄寬推移與溢出顯示 ----

/// 畫面某一列（0 基）的文字列；列號欄的 `│<n> ` 是定位錨點。
fn row_line(text: &str, row: usize) -> &str {
    let marker = format!("│{} ", row + 1);
    text.lines()
        .find(|line| line.contains(&marker))
        .unwrap_or_else(|| panic!("row {} must render:\n{text}", row + 1))
}

/// 畫面文字首次出現處的左上格座標（#118：遠端原點的命中點由畫面反推，
/// 不重用命中公式；欄名可為多位字母，故不適用 `screen_cell`）。
fn screen_text_position(h: &Harness, needle: &str) -> (u16, u16) {
    let buf = h.terminal.backend().buffer();
    for y in 0..buf.area.height {
        let row = row_text(buf, y);
        if let Some(byte) = row.find(needle) {
            let x = crate::text::display_width(&row[..byte]) as u16;
            return (x, y);
        }
    }
    panic!("{needle:?} must be on screen:\n{}", h.buffer_text());
}

/// 借欄續格不得繼承來源的作用中樣式（ADR-0003／ADR-0030）。
fn assert_borrowed_cell_keeps_default_style(h: &Harness, needle: &str) {
    use ratatui::style::Color;
    let (x, y) = screen_text_position(h, needle);
    let cell = &h.terminal.backend().buffer()[(x, y)];
    assert_eq!(cell.fg, Color::Reset, "borrowed cell fg must stay default");
    assert_eq!(cell.bg, Color::Reset, "borrowed cell bg must stay default");
    assert!(
        cell.modifier.is_empty(),
        "borrowed cell must not inherit the source style"
    );
}

#[test]
fn widen_col_shrinks_visible_count_by_width_budget() {
    // 加寬→同畫面容納欄數變少（寬度預算制，Q1/Q3）。
    let mut h = Harness::new(80, 20);
    h.render();
    let base = h.state.viewport().cols;
    assert!(base >= 3, "need baseline cols, got {base}");
    // 游標欄加寬 40 次（無上限，ADR-0003）：12 + 40 = 52。
    h.place_cursor(h.state.cursor().0, 0);
    for _ in 0..40 {
        h.state.widen_col();
    }
    assert_eq!(h.state.col_width(0), 52);
    h.render();
    let narrowed = h.state.viewport().cols;
    assert!(
        narrowed < base,
        "widen to 52 must shrink visible cols: {base} -> {narrowed}"
    );
    // 游標仍可見（左錨定，Q6）。
    assert_eq!(h.state.viewport().left, 0);
    assert!(h.state.cursor().1 < h.state.viewport().left + narrowed);
}

#[test]
fn narrow_col_fills_right_columns_by_width_budget() {
    // 收窄→右側畫面外新欄補進來（Q2/Q3），非僅最右欄左移。
    let mut h = Harness::new(80, 20);
    h.render();
    let base = h.state.viewport().cols;
    let base_left = h.state.viewport().left;
    h.place_cursor(h.state.cursor().0, 0);
    for _ in 0..20 {
        h.state.narrow_col();
    }
    assert_eq!(h.state.col_width(0), 4);
    h.render();
    let grown = h.state.viewport().cols;
    assert!(
        grown > base,
        "narrow to 4 must grow visible cols: {base} -> {grown}"
    );
    // 左錨定：left 不動，end_col 右移補欄。
    assert_eq!(h.state.viewport().left, base_left);
    assert!(h.state.viewport().left + grown > base_left + base);
}

#[test]
fn spill_empty_right_shows_continuation_in_buffer() {
    // ADR-0003 溢出：A1 超寬 21，B/C 空、D 有值 → B 出現後續。
    let mut h = Harness::new(100, 20);
    put_text(&mut h, 0, 0, "hello world long text");
    put_text(&mut h, 0, 3, "D");
    h.place_cursor(2, 0);
    h.render();
    let text = h.buffer_text();
    assert!(
        text.contains("hello world"),
        "source head must render:\n{text}"
    );
    assert!(
        text.contains("long text"),
        "spill continuation must render in empty B:\n{text}"
    );
}

#[test]
fn spill_blocked_by_value_hides_continuation() {
    // 右有值則硬截斷：B 有值 → 後續不出現。
    let mut h = Harness::new(100, 20);
    put_text(&mut h, 0, 0, "hello world long text");
    put_text(&mut h, 0, 1, "X");
    h.place_cursor(2, 0);
    h.render();
    let text = h.buffer_text();
    assert!(
        text.contains("hello world"),
        "truncated head must render:\n{text}"
    );
    assert!(
        !text.contains("long text"),
        "blocked spill must not render:\n{text}"
    );
}

#[test]
fn spill_visible_active_source_borrowed_cell_keeps_default_style() {
    // 可見的游標來源仍可溢出；續格不得繼承藍底／粗體。離屏來源由
    // `spill_off_left_borrowed_cells_keep_inactive_style` 釘住。
    use ratatui::style::Color;
    let mut h = Harness::new(100, 20);
    put_text(&mut h, 0, 0, "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ");
    h.place_cursor(0, 0);
    h.render();
    assert_borrowed_cell_keeps_default_style(&h, "CDEFGHIJKLMN");
    let (x, y) = screen_text_position(&h, "0123456789AB");
    assert_eq!(
        h.terminal.backend().buffer()[(x, y)].bg,
        Color::Blue,
        "source cell keeps the cursor style"
    );
}

// ---- 左側溢出（spill_left_tests） ----

mod spill_left_tests {
    //! #47：溢出來源欄捲出視窗左緣後，可見空欄仍按絕對欄位顯示正確片段。
    use super::*;

    #[test]
    fn spill_off_left_at_left_two_continues_previous_slice() {
        let mut h = Harness::new(100, 20);
        put_text(&mut h, 0, 0, "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ");
        h.place_cursor(2, 2);
        stage_viewport_left(&mut h, 2);
        h.render();
        assert_eq!(h.state.viewport().left, 2);
        let text = h.buffer_text();
        let line = row_line(&text, 0);
        assert!(
            line.contains("OPQRSTUVWXYZ"),
            "C must show the slice after B's middle slice:\n{text}"
        );
        assert!(
            !line.contains("CDEFGHIJKLMN"),
            "C must not repeat B's slice:\n{text}"
        );
    }

    #[test]
    fn spill_off_left_blocked_by_offscreen_value() {
        let mut h = Harness::new(100, 20);
        put_text(&mut h, 0, 0, "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ");
        put_text(&mut h, 0, 3, "BLOCK");
        h.place_cursor(2, 4);
        stage_viewport_left(&mut h, 4);
        h.render();
        assert_eq!(h.state.viewport().left, 4);
        let text = h.buffer_text();
        let line = row_line(&text, 0);
        assert!(
            !line.contains("KLMNOPQRSTUVWXYZ") && !line.contains("0123456789AB"),
            "offscreen blocker must stop spill before visible E:\n{text}"
        );
        assert!(
            !line.contains("BLOCK"),
            "offscreen blocker itself must stay offscreen:\n{text}"
        );
    }

    #[test]
    fn spill_off_left_stops_at_visible_value() {
        let mut h = Harness::new(100, 20);
        put_text(&mut h, 0, 0, "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ");
        put_text(&mut h, 0, 1, "VISIBLE");
        h.place_cursor(2, 1);
        stage_viewport_left(&mut h, 1);
        h.render();
        let text = h.buffer_text();
        let line = row_line(&text, 0);
        assert!(line.contains("VISIBLE"), "blocker must render:\n{text}");
        assert!(
            !line.contains("CDEFGHIJKLMN"),
            "visible blocker must stop the offscreen source:\n{text}"
        );
        assert!(
            !line.contains("OPQRSTUVWXYZ"),
            "nothing may spill past the visible blocker:\n{text}"
        );
    }

    #[test]
    fn spill_off_left_stops_at_cursor_and_fills_after_it_moves_right() {
        let source = "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
        let mut h = Harness::new(100, 20);
        put_text(&mut h, 0, 0, source);
        h.place_cursor(0, 5); // F blocks.
        stage_viewport_left(&mut h, 2);
        h.render();
        assert_eq!(h.state.viewport().left, 2);
        let text = h.buffer_text();
        let line = row_line(&text, 0);
        for want in ["OPQRSTUVWXYZ", "abcdefghijkl", "mnopqrstuvwx"] {
            assert!(line.contains(want), "C..E must show {want}:\n{text}");
        }
        assert!(
            !line.contains("yz"),
            "F cursor cell must block its own slice:\n{text}"
        );

        h.place_cursor(h.state.cursor().0, 6); // G blocks; F is now empty and gets filled.
        h.render();
        assert_eq!(h.state.viewport().left, 2);
        let text = h.buffer_text();
        let line = row_line(&text, 0);
        for want in ["OPQRSTUVWXYZ", "abcdefghijkl", "mnopqrstuvwx", "yz"] {
            assert!(line.contains(want), "C..F must show {want}:\n{text}");
        }
    }

    #[test]
    fn spill_off_left_blocked_by_visual_selection() {
        let mut h = Harness::new(100, 20);
        put_text(&mut h, 0, 0, "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ");
        // Visual 是可達的選取鋪排：錨點在 A1，游標在 F1。
        h.place_cursor(0, 0);
        h.press(KeyCode::Char('v'));
        h.place_cursor(0, 5);
        stage_viewport_left(&mut h, 2);
        h.render();
        assert_eq!(h.state.viewport().left, 2);
        let text = h.buffer_text();
        let line = row_line(&text, 0);
        assert!(
            !line.contains("OPQRSTUVWXYZ"),
            "selected offscreen/visible cells must block spill:\n{text}"
        );
    }

    #[test]
    fn spill_off_left_disabled_by_wrap_and_restored_when_off() {
        let mut h = Harness::new(100, 20);
        put_text(&mut h, 0, 0, "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ");
        h.place_cursor(2, 1);
        stage_viewport_left(&mut h, 1);
        h.state.toggle_wrap();
        h.render();
        let wrapped = h.buffer_text();
        assert!(
            !row_line(&wrapped, 0).contains("CDEFGHIJKLMN"),
            "wrap on must not borrow offscreen columns:\n{wrapped}"
        );
        h.state.toggle_wrap();
        h.render();
        let off = h.buffer_text();
        assert!(
            row_line(&off, 0).contains("CDEFGHIJKLMN"),
            "wrap off must restore cross-window spill:\n{off}"
        );
    }

    #[test]
    fn spill_off_left_cjk_never_splits_wide_char() {
        let mut h = Harness::new(100, 20);
        put_text(&mut h, 0, 0, "中文測試長文本內容繼續延伸更多字元");
        h.stage_col_width(0, 5);
        h.place_cursor(2, 1);
        stage_viewport_left(&mut h, 1);
        h.render();
        assert_eq!(h.state.viewport().left, 1);
        let text = h.buffer_text();
        let compact_line = compact(row_line(&text, 0));
        assert!(
            compact_line.contains("測試長文本內容"),
            "B must show whole CJK characters after the boundary:\n{text}"
        );
        assert!(
            !compact_line.contains("中測"),
            "a half-character boundary must not shift or duplicate text:\n{text}"
        );

        // 來源可見時 B 的續行片段必須相同，證明切分規則只有一套。
        let mut visible = Harness::new(100, 20);
        put_text(&mut visible, 0, 0, "中文測試長文本內容繼續延伸更多字元");
        visible.stage_col_width(0, 5);
        visible.place_cursor(2, 0);
        visible.render();
        let visible_text = visible.buffer_text();
        let visible_line = compact(row_line(&visible_text, 0));
        assert!(
            visible_line.contains("測試長文本內容"),
            "source-visible spill must match the offscreen slice:\n{visible_text}"
        );
    }

    #[test]
    fn spill_off_left_source_ending_before_viewport_stays_blank() {
        let mut short = Harness::new(100, 20);
        put_text(&mut short, 0, 0, "0123456789XYABC");
        short.place_cursor(2, 1);
        stage_viewport_left(&mut short, 1);
        short.render();
        assert!(
            row_line(&short.buffer_text(), 0).contains("ABC"),
            "left=1 should show the tail in offscreen B"
        );

        let mut h = Harness::new(100, 20);
        put_text(&mut h, 0, 0, "0123456789XYABC");
        h.place_cursor(2, 2);
        stage_viewport_left(&mut h, 2);
        h.render();
        let text = h.buffer_text();
        assert!(
            !text.contains("ABC"),
            "source must end before the viewport and leave it blank:\n{text}"
        );
    }

    #[test]
    fn spill_off_left_short_source_never_borrows() {
        let mut h = Harness::new(100, 20);
        put_text(&mut h, 0, 0, "short");
        h.place_cursor(2, 1);
        stage_viewport_left(&mut h, 1);
        h.render();
        let text = h.buffer_text();
        assert!(
            !text.contains("short"),
            "source fitting its column must not appear when offscreen:\n{text}"
        );
    }

    #[test]
    fn spill_off_left_rows_continue_independently() {
        let mut h = Harness::new(100, 20);
        put_text(&mut h, 0, 0, "ROWONE012345ABCDEFGHIJKLMNOPQRSTUVWXYZ");
        put_text(&mut h, 1, 0, "ROWTWO987654ZYXWVUTSRQPONMLKJIHGFEDCBA");
        h.place_cursor(2, 1);
        stage_viewport_left(&mut h, 1);
        h.render();
        let text = h.buffer_text();
        let first = row_line(&text, 0);
        let second = row_line(&text, 1);
        assert!(first.contains("ABCDEFGHIJKL"), "row1 slice:\n{text}");
        assert!(second.contains("ZYXWVUTSRQPO"), "row2 slice:\n{text}");
        assert!(
            !first.contains("ZYXWVUTSRQPO") && !second.contains("ABCDEFGHIJKL"),
            "rows must not share continuation:\n{text}"
        );
    }

    #[test]
    fn spill_off_left_uses_actual_column_widths() {
        let mut h = Harness::new(100, 20);
        put_text(&mut h, 0, 0, "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ");
        h.stage_col_width(0, 10);
        h.stage_col_width(1, 4);
        h.stage_col_width(2, 12);
        h.place_cursor(2, 1);
        stage_viewport_left(&mut h, 1);
        h.render();
        let text = h.buffer_text();
        let line = row_line(&text, 0);
        assert!(line.contains("ABCD"), "B width 4:\n{text}");
        assert!(line.contains("EFGHIJKLMNOP"), "C width 12:\n{text}");
        assert!(
            !line.contains("ABCDE"),
            "B must not take C's wider slice:\n{text}"
        );
    }

    #[test]
    fn spill_off_left_uses_computed_formula_value() {
        let mut h = Harness::new(100, 20);
        put_cell(
            &mut h,
            0,
            0,
            "=\"0123456789\"&\"ABCDEFGHIJKLMNOPQRSTUVWXYZ\"",
        );
        h.recalc_for_test();
        assert_eq!(
            h.state.cell_text(0, 0),
            "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ"
        );
        h.place_cursor(2, 1);
        stage_viewport_left(&mut h, 1);
        h.render();
        let text = h.buffer_text();
        let line = row_line(&text, 0);
        assert!(line.contains("CDEFGHIJKLMN"), "computed tail:\n{text}");
        assert!(
            !line.contains("&"),
            "formula source must not render literally:\n{text}"
        );
    }

    #[test]
    fn spill_off_left_empty_display_formula_is_not_a_blocker() {
        let mut h = Harness::new(100, 20);
        put_text(&mut h, 0, 0, "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ");
        put_cell(&mut h, 0, 1, "=\"\"");
        h.recalc_for_test();
        assert_eq!(
            h.state.cell_text(0, 1),
            "",
            "empty formula result must be empty display"
        );
        h.place_cursor(2, 2);
        stage_viewport_left(&mut h, 2);
        h.render();
        assert_eq!(h.state.viewport().left, 2);
        let text = h.buffer_text();
        let line = row_line(&text, 0);
        // A (12) + B (12) prefix offscreen; C starts at source index 24.
        assert!(
            line.contains("OPQRSTUVWXYZ"),
            "C must show the absolute slice, not treat B's empty formula as a blocker:\n{text}"
        );
        assert!(
            !line.contains("=\"\""),
            "empty formula source must not render literally:\n{text}"
        );
    }

    #[test]
    fn spill_off_left_number_bool_error_follow_absolute_positions() {
        let mut h = Harness::new(100, 20);
        put_cell(&mut h, 0, 0, "1234567890");
        put_cell(&mut h, 1, 0, "FALSE");
        put_cell(&mut h, 2, 0, "=1/0");
        h.recalc_for_test();
        assert_eq!(h.state.cell_text(0, 0), "1234567890");
        assert_eq!(h.state.cell_text(1, 0), "FALSE");
        assert_eq!(h.state.cell_text(2, 0), "#DIV/0!");
        h.stage_col_width(0, 4);
        h.place_cursor(5, 1);
        stage_viewport_left(&mut h, 1);
        h.render();
        let text = h.buffer_text();
        // left=1: B is the first visible column at x=7, width 12.
        let col_b = |row: usize| -> String {
            row_line(&text, row)
                .chars()
                .skip(7)
                .take(12)
                .collect::<String>()
                .trim_end()
                .to_string()
        };
        assert_eq!(col_b(0), "567890", "number continuation:\n{text}");
        assert_eq!(col_b(1), "E", "boolean continuation past width 4:\n{text}");
        assert_eq!(col_b(2), "/0!", "error continuation:\n{text}");
        assert!(
            !text.contains("1234567890") && !text.contains("FALSE"),
            "sources must stay offscreen, not re-pasted:\n{text}"
        );
    }

    #[test]
    fn spill_off_left_right_edge_truncates_inside_grid() {
        // 12-char blocks are unique so a repeated chunk cannot fake either assertion.
        let source = concat!(
            "HEAD00000001",
            "ABCDEFGHIJ02",
            "KLMNOPQRST03",
            "UVWXYZabcd04",
            "efghijklmn05",
            "opqrstuvwx06",
            "yz0123456707",
            "MIDDLE000008",
            "SENTINELZZZ9",
        );
        let mut h = Harness::new(100, 20);
        put_text(&mut h, 0, 0, source);
        h.place_cursor(2, 1);
        stage_viewport_left(&mut h, 1);
        h.render();
        assert_eq!(h.state.viewport().left, 1);
        assert_eq!(h.state.viewport().cols, 7, "test assumes B..H are visible");
        let text = h.buffer_text();
        let line = row_line(&text, 0);
        // left=1: offscreen A is the prefix; B..H consume blocks 1..7.
        assert!(
            line.contains("MIDDLE000008"),
            "last visible column H must show its exact slice:\n{text}"
        );
        assert!(
            !line.contains("SENTINELZZZ9"),
            "text past the right edge must stay unrendered:\n{text}"
        );
        assert!(
            !line.contains("HEAD00000001"),
            "offscreen source head must not be re-pasted:\n{text}"
        );
    }

    #[test]
    fn spill_off_left_render_keeps_viewport_cursor_and_cols() {
        let mut h = Harness::new(100, 20);
        put_text(&mut h, 0, 0, "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ");
        h.place_cursor(2, 1);
        stage_viewport_left(&mut h, 1);
        // 第一次 render 執行正常的 viewport sync；之後的 spill 路徑不得再改動狀態。
        h.render();
        assert_eq!(h.state.viewport().left, 1);
        let before = (
            h.state.viewport().left,
            h.state.viewport().top,
            h.state.cursor(),
            h.state.viewport().cols,
        );
        h.render();
        let after = (
            h.state.viewport().left,
            h.state.viewport().top,
            h.state.cursor(),
            h.state.viewport().cols,
        );
        assert_eq!(
            before, after,
            "settled render must not change viewport/cursor"
        );
    }

    #[test]
    fn spill_off_left_resize_recomputes_slices() {
        let mut h = Harness::new(100, 20);
        put_text(
            &mut h,
            0,
            0,
            "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz",
        );
        h.place_cursor(2, 1);
        stage_viewport_left(&mut h, 1);
        h.render();
        assert!(row_line(&h.buffer_text(), 0).contains("CDEFGHIJKLMN"));

        h.resize(60, 20);
        h.render();
        assert_eq!(h.state.viewport().left, 1);
        let small = h.buffer_text();
        assert!(
            row_line(&small, 0).contains("CDEFGHIJKLMN"),
            "resize must keep absolute slice:\n{small}"
        );
        assert!(
            h.state.viewport().cols < 7,
            "narrow resize must reduce visible columns, got {}",
            h.state.viewport().cols
        );

        h.resize(100, 20);
        h.render();
        let large = h.buffer_text();
        assert!(
            row_line(&large, 0).contains("OPQRSTUVWXYZ"),
            "wider resize must reveal later slice:\n{large}"
        );
    }

    #[test]
    fn spill_off_left_does_not_leak_across_sheet_switch() {
        let mut h = Harness::new(100, 20);
        put_text(&mut h, 0, 0, "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ");
        h.place_cursor(2, 1);
        stage_viewport_left(&mut h, 1);
        h.render();
        assert!(row_line(&h.buffer_text(), 0).contains("CDEFGHIJKLMN"));

        h.state.add_sheet("Data");
        h.place_cursor(2, 1);
        stage_viewport_left(&mut h, 1);
        h.render();
        let other = h.buffer_text();
        assert!(
            !row_line(&other, 0).contains("CDEFGHIJKLMN"),
            "new sheet must not inherit prior spill:\n{other}"
        );

        h.state.switch_to_sheet(0);
        h.place_cursor(2, 1);
        stage_viewport_left(&mut h, 1);
        h.render();
        let back = h.buffer_text();
        assert!(
            row_line(&back, 0).contains("CDEFGHIJKLMN"),
            "returning to the source sheet must restore spill:\n{back}"
        );
    }

    #[test]
    fn spill_off_left_near_max_col_does_not_panic() {
        let mut h = Harness::new(100, 20);
        put_text(&mut h, 0, 0, "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ");
        h.place_cursor(0, crate::model::MAX_COLS - 1);
        stage_viewport_left(&mut h, crate::model::MAX_COLS - 1);
        h.render();
        assert_eq!(h.state.cursor().1, crate::model::MAX_COLS - 1);
        let text = h.buffer_text();
        let line = row_line(&text, 0);
        assert!(
            !line.contains("0123456789AB"),
            "far-right viewport must not show the source head:\n{text}"
        );
    }

    #[test]
    fn spill_off_left_insert_key_restores_follow_before_paint() {
        // #133：可達路徑——滾輪把 A1 捲出左緣後按 `i`／`a`，下一幀跟隨把
        // 游標欄拉回畫面；編輯格顯示 paint，第一個可見空欄不得有模型續段。
        for key in ['i', 'a'] {
            let mut h = Harness::new(100, 20);
            put_text(&mut h, 0, 0, "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ");
            h.place_cursor(0, 0);
            h.render();
            h.mouse(MouseEventKind::ScrollRight, 10, 5);
            h.mouse(MouseEventKind::ScrollRight, 10, 5);
            assert_eq!(h.state.viewport().left, 2);
            h.press(KeyCode::Char(key));
            type_str(&mut h, "hi");
            h.render();
            assert_eq!(
                h.state.viewport().left,
                0,
                "`{key}` must restore follow before the next frame"
            );
            let text = h.buffer_text();
            let line = row_line(&text, 0);
            assert!(
                line.contains("hi"),
                "`{key}` must render the edit buffer:\n{text}"
            );
            assert!(
                !line.contains("CDEFGHIJKL"),
                "`{key}` must not leak the model tail into the next column:\n{text}"
            );
        }
    }

    #[test]
    fn insert_entry_restores_follow_after_horizontal_free_scroll() {
        // #133：直接呼叫 Insert 入口（不經 `handle_key` 的副作用），入口本身
        // 必須恢復跟隨，讓編輯格可見；前綴因此看不到編輯格，也不得讀模型文字。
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
        h.state.enter_insert(false);
        h.render();
        assert_eq!(
            h.state.viewport().left,
            0,
            "Insert entry must restore follow so the editing cell is visible"
        );
        let text = h.buffer_text();
        let line = row_line(&text, 0);
        assert!(
            line.contains("0123456789AB"),
            "A1 must show the editing head:\n{text}"
        );
        assert!(
            !line.contains("CDEFGHIJKL"),
            "first visible empty column must not show the model tail:\n{text}"
        );
    }

    #[test]
    fn spill_off_left_insert_edit_line_does_not_leak_buffer() {
        let mut h = Harness::new(100, 20);
        put_text(&mut h, 0, 0, "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ");
        h.place_cursor(0, 2);
        stage_viewport_left(&mut h, 1);
        h.press(KeyCode::Char('i'));
        type_str(&mut h, "EDITBUFFERLONGTEXT");
        assert_eq!(h.state.mode(), Mode::Insert);
        h.render();
        let text = h.buffer_text();
        let line = row_line(&text, 0);
        assert!(
            line.contains("CDEFGHIJKLMN"),
            "spill may fill columns before the editing cell:\n{text}"
        );
        assert!(
            line.contains("LONGTEXT"),
            "edit cell must show its in-cell scroll window:\n{text}"
        );
        assert_eq!(
            line.matches("LONGTEXT").count(),
            1,
            "edit buffer must render only in its own cell:\n{text}"
        );
        assert!(
            !line.contains("CDEFGHIJKLMNOP"),
            "editing active cell must stop spill after its left neighbor:\n{text}"
        );
    }

    #[test]
    fn spill_off_left_borrowed_cells_keep_inactive_style() {
        let mut h = Harness::new(100, 20);
        put_text(&mut h, 0, 0, "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ");
        h.place_cursor(2, 1);
        stage_viewport_left(&mut h, 1);
        h.render();
        assert_borrowed_cell_keeps_default_style(&h, "CDEFGHIJKLMN");
    }

    #[test]
    fn spill_off_left_shows_middle_slice_not_head() {
        let mut h = Harness::new(100, 20);
        put_text(&mut h, 0, 0, "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ");
        h.place_cursor(2, 1);
        stage_viewport_left(&mut h, 1);
        h.render();
        assert_eq!(
            h.state.viewport().left,
            1,
            "test must scroll source off left"
        );
        let text = h.buffer_text();
        let line = row_line(&text, 0);
        assert!(
            line.contains("CDEFGHIJKLMN"),
            "B must show the absolute middle slice:\n{text}"
        );
        assert!(
            !line.contains("0123456789AB"),
            "B must not re-paste the source head:\n{text}"
        );
    }

    #[test]
    fn remote_origin_renders_xfd1048576_and_click_hits_drawn_cell() {
        // #118：遠端原點（游標在最後一欄／列附近）切片與欄名正確；命中
        // 幾何與同一幀畫出的格一致。
        let mut h = Harness::new(100, 20);
        let corner = (MAX_ROWS - 1, MAX_COLS - 1);
        let neighbour = (MAX_ROWS - 1, MAX_COLS - 2);
        put_text(&mut h, corner.0, corner.1, "corner");
        put_text(&mut h, neighbour.0, neighbour.1, "nearby");
        h.place_cursor(corner.0, corner.1);
        h.render();
        assert_eq!(
            h.state.viewport().left + h.state.viewport().cols,
            MAX_COLS,
            "viewport must end at XFD"
        );
        let text = h.buffer_text();
        assert!(text.contains("XFD"), "header must name XFD:\n{text}");
        assert!(
            text.contains("1048576"),
            "row numbers must reach 1048576:\n{text}"
        );
        assert!(
            text.contains("XFD1048576"),
            "status must show the remote address:\n{text}"
        );
        assert!(
            text.contains("corner") && text.contains("nearby"),
            "remote cells must render:\n{text}"
        );

        // 點畫面反推的位置：游標落在畫出 nearby 的那一格。
        let (x, y) = screen_text_position(&h, "nearby");
        left_click(&mut h, x, y);
        assert_eq!(h.state.cursor(), neighbour, "click must hit XFC1048576");

        h.render();
        let (x, y) = screen_text_position(&h, "corner");
        left_click(&mut h, x, y);
        assert_eq!(
            h.state.cursor(),
            corner,
            "click must hit the drawn XFD1048576 cell"
        );
    }

    #[test]
    fn remote_origin_spill_off_left_matches_visible_slice() {
        // #118：遠端欄號的離屏前綴仍按絕對欄位顯示正確片段（掃描以使用
        // 範圍為界，不是從第 0 欄走過來）。
        let mut h = Harness::new(100, 20);
        let source_col = MAX_COLS - 8;
        let left = MAX_COLS - 6;
        put_text(
            &mut h,
            0,
            source_col,
            "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ",
        );
        h.place_cursor(2, left);
        stage_viewport_left(&mut h, left);
        h.render();
        assert_eq!(h.state.viewport().left, left, "source must stay off left");
        let text = h.buffer_text();
        assert!(text.contains("XFD"), "header must still name XFD:\n{text}");
        let line = row_line(&text, 0);
        assert!(
            line.contains("OPQRSTUVWXYZ"),
            "visible suffix must follow the absolute column:\n{text}"
        );
        assert!(
            !line.contains("0123456789AB"),
            "spill must not re-paste the source head:\n{text}"
        );
    }
}

/// 情境 hook：只改視窗左錨點，保留 `top` 與 `lines`/`cols`（同直接寫 `viewport.left`）。
fn stage_viewport_left(h: &mut Harness, left: usize) {
    let top = h.state.viewport().top;
    h.stage_viewport_anchor(top, left);
}
