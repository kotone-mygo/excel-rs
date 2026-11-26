//! 編輯窗格（ADR-0058）：Insert 的顯示是一塊蓋在 grid 上的畫面矩形。
//!
//! 每個測試都從 `Harness` 的畫面出發：窗格寬度看格的換行設定、只蓋到文字
//! 碰到的欄，折行往下蓋過畫面列；確認後回到既有的溢出顯示。

use crossterm::event::KeyCode;
use ratatui::style::Color;

use crate::test_support::*;

// ---- 編輯窗格（ADR-0058）：外蓋、只蓋碰到的欄、折行、游標落點。 ----

/// 畫面首個含指定子串的列索引（找不到時 panic 並附整屏）。
fn row_with(h: &Harness, needle: &str) -> u16 {
    let buf = h.terminal.backend().buffer();
    (0..buf.area.height)
        .find(|&y| row_text(buf, y).contains(needle))
        .unwrap_or_else(|| panic!("must show {needle}:\n{}", h.buffer_text()))
}

#[test]
fn edit_pane_covers_the_right_neighbour_that_the_text_reaches() {
    // 右鄰有內容：編輯中的文字蓋過去（值暫時看不到），確認後才回到阻擋規則。
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 0, "abcdefghijklMNOPQRSTUV");
    put_text(&mut h, 0, 1, "keep");
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('i'));
    h.render();
    let editing = h.buffer_text();
    assert!(
        editing.contains("MNOP"),
        "the buffer continues over the neighbour:\n{editing}"
    );
    assert!(
        !editing.contains("keep"),
        "the neighbour's text is covered while editing:\n{editing}"
    );

    h.press(KeyCode::Esc);
    h.render();
    let done = h.buffer_text();
    assert!(
        done.contains("keep"),
        "confirming brings the neighbour back:\n{done}"
    );
    assert!(
        !done.contains("MNOP"),
        "and clips the committed text at its neighbour:\n{done}"
    );
}

#[test]
fn edit_pane_stops_where_the_text_stops() {
    // 短文只蓋自己那一格：窗格沒碰到的欄看得到自己的內容。
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 1, "keep");
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "hi");
    h.render();
    let text = h.buffer_text();
    assert!(text.contains("hi"), "must show the buffer:\n{text}");
    assert!(
        text.contains("keep"),
        "an untouched neighbour keeps its text:\n{text}"
    );
}

#[test]
fn edit_pane_replaces_the_cells_committed_text() {
    // 清空並編輯：格自己的已確認內容不得從窗格縫裡露出來。
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 0, "OLDVALUE");
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('s'));
    type_str(&mut h, "new");
    h.render();
    let text = h.buffer_text();
    assert!(text.contains("new"), "must show the buffer:\n{text}");
    assert!(
        !text.contains("OLDVALUE"),
        "the committed text must not show while editing:\n{text}"
    );
}

#[test]
fn edit_pane_does_not_spill_the_committed_text() {
    // 長已確認文字 + 清空並編輯：緩衝只有一格（reach 1），模型的續段不得從
    // 窗格右邊露出來。
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 0, "0123456789ABCDEFGHIJKLMNOPQRSTUV");
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('s'));
    h.render();
    let text = h.buffer_text();
    assert!(
        !text.contains("CDEFGHIJKLMN") && !text.contains("OPQRSTUVWXYZ"),
        "the committed tail must not spill past the pane:\n{text}"
    );
}

#[test]
fn edit_pane_wraps_onto_the_rows_below() {
    // 文字到可見右緣折到下一條畫面列、蓋過下方的格；確認後只剩一列。
    let mut h = Harness::new(80, 20);
    let long = format!("HEAD{}TAIL", "x".repeat(200));
    put_text(&mut h, 0, 0, &long);
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('i'));
    h.render();
    let editing = h.buffer_text();
    let second = row_text(h.terminal.backend().buffer(), row_with(&h, "HEAD") + 1);
    assert!(
        second.contains('x'),
        "the pane continues on the next row:\n{editing}"
    );

    h.press(KeyCode::Esc);
    h.render();
    let done = h.buffer_text();
    let second = row_text(h.terminal.backend().buffer(), row_with(&h, "HEAD") + 1);
    assert!(
        !second.contains('x'),
        "confirming returns to the single-row overflow:\n{done}"
    );
}

#[test]
fn edit_pane_stops_at_the_frozen_divider() {
    // 凍結 A 欄：窗格寬度只到 A 的右緣，文字在 A 內折行、往下蓋過列。
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 1, "keep");
    put_text(&mut h, 0, 0, "abcdefghijklMNOPQRSTUVWXYZ1234");
    h.place_cursor(0, 1);
    type_cmd(&mut h, "freeze");
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('i'));
    h.render();
    let text = h.buffer_text();
    let first = row_with(&h, "abcdefghijkl");
    let head = row_text(h.terminal.backend().buffer(), first);
    assert!(
        head.contains("keep"),
        "the frozen divider keeps the next column's text:\n{text}"
    );
    assert!(
        !head.contains("MNOP"),
        "the pane wraps inside the frozen column, not over it:\n{text}"
    );
    let next = row_text(h.terminal.backend().buffer(), first + 1);
    assert!(
        next.contains("MNOP"),
        "the wrap continues on the next row inside the column:\n{text}"
    );
}

#[test]
fn edit_pane_keeps_the_caret_on_a_column_boundary() {
    // 文字剛好塞滿一欄：反白塊落在下一欄的第一格（不能因為那欄是空的而漏畫）。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "0123456789AB");
    h.render();
    let buf = h.terminal.backend().buffer();
    let y = row_with(&h, "0123456789AB");
    let last = (0..buf.area.width)
        .find(|&x| buf[(x, y)].symbol() == "B")
        .expect("the slice must render");
    let caret = (0..buf.area.width)
        .find(|&x| buf[(x, y)].bg == Color::White && buf[(x, y)].symbol() == " ")
        .unwrap_or_else(|| panic!("the caret block must render:\n{}", h.buffer_text()));
    assert!(
        caret > last,
        "the caret must sit past the last character on the row:\n{}",
        h.buffer_text()
    );
}

#[test]
fn edit_pane_stops_at_the_frozen_row_segment() {
    // 凍結列：窗格下緣停在凍結段的末端，續行不落到可捲動段的列上（§6 列軸）。
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 0, &format!("HEAD{}", "x".repeat(200)));
    put_text(&mut h, 2, 0, "keep");
    h.place_cursor(2, 0);
    type_cmd(&mut h, "freeze");
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('i'));
    h.render();
    let text = h.buffer_text();
    let buf = h.terminal.backend().buffer();
    let row3 = (0..buf.area.height)
        .find(|&y| row_text(buf, y).contains("│3 "))
        .unwrap_or_else(|| panic!("row 3 must render:\n{text}"));
    assert!(
        row_text(buf, row3).contains("keep"),
        "the pane stops above the scrollable segment:\n{text}"
    );
}

#[test]
fn edit_pane_scrolls_without_moving_the_grid() {
    // 折行數超過可見列：窗格自己捲動，表格原點與列號不動（§4）。
    let mut h = Harness::new(80, 12);
    let long = format!("HEAD{}TAIL", "x".repeat(400));
    put_text(&mut h, 0, 0, &long);
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('i'));
    h.press(KeyCode::End);
    h.render();
    let text = h.buffer_text();
    assert_eq!(
        h.state.viewport().top,
        0,
        "the grid must not scroll:\n{text}"
    );
    assert!(
        text.contains("TAIL"),
        "the caret's line stays visible:\n{text}"
    );
    assert!(
        !text.contains("HEAD"),
        "the pane scrolls the head out instead of moving the grid:\n{text}"
    );
}

/// 畫面裡反白游標塊的列（找不到時 panic 並附整屏）。
fn caret_row(h: &Harness) -> u16 {
    let buf = h.terminal.backend().buffer();
    (0..buf.area.height)
        .find(|&y| (0..buf.area.width).any(|x| buf[(x, y)].bg == Color::White))
        .unwrap_or_else(|| panic!("the caret block must render:\n{}", h.buffer_text()))
}

#[test]
fn edit_pane_up_down_walks_screen_lines() {
    // 上下鍵以窗格行為單位（ADR-0058 §11）：大量折行文字時游標一次走一條畫面行，
    // 不再只能在單一硬行裡左右移動。
    let mut h = Harness::new(40, 12);
    put_text(&mut h, 0, 0, &"x".repeat(120));
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('i'));
    h.render();
    let start = caret_row(&h);
    h.press(KeyCode::Down);
    h.render();
    let down = caret_row(&h);
    assert_eq!(
        down,
        start + 1,
        "Down must move one pane line:\n{}",
        h.buffer_text()
    );
    h.press(KeyCode::Down);
    h.render();
    assert_eq!(
        caret_row(&h),
        start + 2,
        "a second Down moves another:\n{}",
        h.buffer_text()
    );
    h.press(KeyCode::Up);
    h.render();
    assert_eq!(
        caret_row(&h),
        down,
        "Up walks back a pane line:\n{}",
        h.buffer_text()
    );
}

#[test]
fn edit_pane_puts_the_caret_in_the_neighbour_cell() {
    // 文字游標跟著文字走：第一欄塞滿後，反白塊落在第二欄的文字之後。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "0123456789ABCDEFGHIJ");
    h.render();
    let buf = h.terminal.backend().buffer();
    let y = row_with(&h, "CDEFGHIJ");
    let last = (0..buf.area.width)
        .find(|&x| buf[(x, y)].symbol() == "J")
        .unwrap_or_else(|| panic!("the second column slice must render:\n{}", h.buffer_text()));
    assert_eq!(
        buf[(last + 1, y)].bg,
        Color::White,
        "the caret block follows the text into the neighbour cell"
    );
}
