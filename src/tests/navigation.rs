//! 游標移動、跳躍、使用範圍與半頁捲動。
//!
//! #131 從 `src/tests.rs` 依區域拆出；行為與介面不變。

use crossterm::event::{KeyCode, KeyModifiers, MouseEventKind};

use crate::model::{MAX_COLS, MAX_ROWS};
use crate::prefix::PendingKey;

use crate::test_support::*;

// ---- 游標移動與邊界 ----

#[test]
fn hjkl_moves_cursor_and_renders_in_test_backend() {
    // Seam 1 demo：腳本化按鍵 → AppState → TestBackend 斷言。
    let mut h = Harness::new(80, 20);
    assert_eq!(h.state.cursor(), (0, 0));

    h.press(KeyCode::Char('l'));
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.cursor(), (1, 1));
    assert_eq!(h.state.cursor_a1(), "B2");

    h.press(KeyCode::Char('k'));
    h.press(KeyCode::Char('h'));
    assert_eq!(h.state.cursor(), (0, 0));

    h.render();
    let text = h.buffer_text();
    // 狀態列含模式 + 位址（獨立字面量，非重算 expected）。
    assert!(
        text.contains("[N]"),
        "buffer must show Normal mode:\n{text}"
    );
    assert!(text.contains("A1"), "buffer must show cursor A1:\n{text}");

    // 再走一步，位址跟著變。
    h.press(KeyCode::Char('l'));
    h.render();
    let text2 = h.buffer_text();
    assert!(text2.contains("B1"), "buffer must show B1:\n{text2}");
}

#[test]
fn movement_clamps_at_grid_edges() {
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('h'));
    h.press(KeyCode::Char('k'));
    assert_eq!(h.state.cursor(), (0, 0));
}

// ---- gg／G／0／$ 跳躍 ----

#[test]
fn gg_goes_to_first_row_keeping_col() {
    let mut h = Harness::new(80, 20);
    h.place_cursor(50, 3);
    h.press(KeyCode::Char('g'));
    // 單 g 只 pend，不跳（原型已驗證做法）。
    assert_eq!(h.state.cursor().0, 50);
    assert_eq!(h.state.pending_key(), Some(PendingKey::G));
    h.press(KeyCode::Char('g'));
    assert_eq!(h.state.cursor(), (0, 3));
    assert_eq!(h.state.cursor_a1(), "D1");
    assert_ne!(h.state.pending_key(), Some(PendingKey::G));
}

#[test]
fn single_g_cleared_by_other_key() {
    let mut h = Harness::new(80, 20);
    h.place_cursor(10, h.state.cursor().1);
    h.press(KeyCode::Char('g'));
    assert_eq!(h.state.pending_key(), Some(PendingKey::G));
    h.press(KeyCode::Char('j'));
    assert_ne!(h.state.pending_key(), Some(PendingKey::G));
    assert_eq!(h.state.cursor().0, 11);
}

#[test]
fn big_g_goes_to_last_used_row_keeping_col() {
    // #114：最後內容在 0-based 列 4,999 → `G` 到第 5,000 列，欄不變。
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 4_999, 2, "x");
    h.place_cursor(0, 2);
    h.press(KeyCode::Char('G'));
    assert_eq!(h.state.cursor(), (4_999, 2));
    assert_eq!(h.state.cursor_a1(), "C5000");
}

#[test]
fn zero_and_dollar_follow_used_range_row_ends() {
    // #114：`$` 到最後使用欄 AB，列不變；`0` 回行首。
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 3, 27, "x");
    h.place_cursor(3, 0);
    h.press(KeyCode::Char('$'));
    assert_eq!(h.state.cursor(), (3, 27));
    assert_eq!(h.state.cursor_a1(), "AB4");
    h.press(KeyCode::Char('0'));
    assert_eq!(h.state.cursor(), (3, 0));
    assert_eq!(h.state.cursor_a1(), "A4");
}

#[test]
fn vim_off_ignores_extended_motions() {
    let mut h = Harness::new(80, 20);
    h.state.set_vim(false);
    h.place_cursor(5, 5);
    for code in [
        KeyCode::Char('g'),
        KeyCode::Char('G'),
        KeyCode::Char('0'),
        KeyCode::Char('$'),
        KeyCode::Char('w'),
        KeyCode::Char('b'),
        KeyCode::Char('h'),
        KeyCode::Char('j'),
    ] {
        h.press(code);
    }
    h.press_with_mods(KeyCode::Char('d'), KeyModifiers::CONTROL);
    h.press_with_mods(KeyCode::Char('u'), KeyModifiers::CONTROL);
    assert_eq!(h.state.cursor(), (5, 5));
    // 方向鍵仍可用（無 modal 保證）。
    h.press(KeyCode::Right);
    assert_eq!(h.state.cursor(), (5, 6));
}

#[test]
fn grid_edges_never_panic_and_clamp() {
    let mut h = Harness::new(80, 20);
    // 左上超界夾取。
    for _ in 0..5 {
        h.press(KeyCode::Char('h'));
        h.press(KeyCode::Char('k'));
        h.press(KeyCode::Char('0'));
        h.press_with_mods(KeyCode::Char('u'), KeyModifiers::CONTROL);
    }
    assert_eq!(h.state.cursor(), (0, 0));
    // 右下超界夾取：位置型操作（數字前綴方向鍵、半頁）走到位址空間邊界，
    // 再走不超界。找內容的 `$`／`G` 已改以使用範圍為界（#114），不在此列。
    press_digits(&mut h, "9999999");
    h.press(KeyCode::Char('j'));
    press_digits(&mut h, "9999999");
    h.press(KeyCode::Char('l'));
    assert_eq!(h.state.cursor(), (MAX_ROWS - 1, MAX_COLS - 1));
    h.press(KeyCode::Char('l'));
    h.press(KeyCode::Char('j'));
    h.press_with_mods(KeyCode::Char('d'), KeyModifiers::CONTROL);
    assert_eq!(h.state.cursor(), (MAX_ROWS - 1, MAX_COLS - 1));
    // 超界 `0`/`gg` 回界內亦不 panic。
    h.press(KeyCode::Char('0'));
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('g'));
    assert_eq!(h.state.cursor().0, 0);
}

// ---- Excel 全格位址空間（#117） ----

#[test]
fn cursor_and_scroll_clamp_to_the_excel_grid_edge() {
    // #117：絕對移動（點擊等命令路徑）與自由捲動都夾在新的位址空間邊界。
    let mut h = Harness::new(80, 20);
    h.state.move_cursor_to(usize::MAX, usize::MAX);
    assert_eq!(
        h.state.cursor(),
        (MAX_ROWS - 1, MAX_COLS - 1),
        "absolute move must clamp to XFD1048576"
    );

    h.place_cursor(0, 0);
    h.stage_viewport_anchor(0, MAX_COLS - 2);
    h.mouse(MouseEventKind::ScrollRight, 10, 5);
    assert_eq!(h.state.viewport().left, MAX_COLS - 1);
    h.mouse(MouseEventKind::ScrollRight, 10, 5);
    assert_eq!(
        h.state.viewport().left,
        MAX_COLS - 1,
        "horizontal scroll must stop at the last column"
    );

    h.stage_viewport_anchor(MAX_ROWS - 2, 0);
    h.mouse(MouseEventKind::ScrollDown, 10, 5);
    assert_eq!(
        h.state.viewport().top,
        MAX_ROWS - 1,
        "vertical scroll must stop at the last row"
    );
    h.mouse(MouseEventKind::ScrollDown, 10, 5);
    assert_eq!(h.state.viewport().top, MAX_ROWS - 1);
}

#[test]
fn remote_corner_edit_saves_and_reopens_at_xfd1048576() {
    // #117：在最末格用鍵盤編輯，狀態列顯示完整位址，存檔後讀回同一格。
    let mut h = Harness::new(80, 20);
    h.place_cursor(MAX_ROWS - 1, MAX_COLS - 1);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "corner");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.cell_text(MAX_ROWS - 1, MAX_COLS - 1), "corner");
    h.render();
    let text = compact(&h.buffer_text());
    assert!(
        text.contains("XFD1048576"),
        "status must show XFD1048576:\n{text}"
    );

    let path = tmp_path("xfd-edit.xlsx");
    assert!(!type_cmd(&mut h, &format!("w {}", path.display())));
    let back = crate::io::load_workbook(&path).expect("saved workbook must load");
    assert_eq!(
        back.sheets[0].get(MAX_ROWS - 1, MAX_COLS - 1).value,
        crate::model::Value::Text("corner".to_string()),
        "the edited last cell must round-trip through save/open"
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn g_and_dollar_follow_remote_used_content() {
    // #117：使用範圍導覽在遠端內容上仍正確（不是舊上限、也不是位址空間邊界）。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 100_000, 300, "remote");
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('G'));
    assert_eq!(
        h.state.cursor(),
        (100_000, 0),
        "G must target the last used row"
    );
    h.press(KeyCode::Char('$'));
    assert_eq!(
        h.state.cursor(),
        (100_000, 300),
        "$ must target the last used column"
    );
    assert_eq!(h.state.cursor_a1(), "KO100001");
}

#[test]
fn visual_paste_at_xfd1048576_keeps_only_the_corner() {
    // #117：貼上夾取同時看列與欄；在最後一格只有左上角那一格落得進去。
    let mut h = Harness::new(80, 20);
    clipboard_2x2(&mut h);
    h.place_cursor(MAX_ROWS - 1, MAX_COLS - 1);
    h.press(KeyCode::Char('v')); // 1x1 selection at the last cell
    h.press(KeyCode::Char('p'));

    assert_eq!(h.state.cell_text(MAX_ROWS - 1, MAX_COLS - 1), "1");
    assert_eq!(
        h.state.status(),
        Some("已貼上 1 格"),
        "only the corner cell lands"
    );
    assert_eq!(h.state.last_undo_label(), Some("貼上 1 格"));
    assert_eq!(h.state.undo_depth(), 1);
}

#[test]
fn formula_range_spans_the_whole_grid() {
    // #117：grid 內最大範圍有效；#115 的稀疏求值讓它不逐座標展開。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "5");
    h.place_cursor(0, 1);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "=SUM(A1:A1048576)");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.cell_text(0, 1), "5");

    h.place_cursor(0, 2);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "=A1048577");
    h.press(KeyCode::Esc);
    assert_eq!(
        h.state.cell_text(0, 2),
        "#REF!",
        "one row past the grid must stay #REF!"
    );
}

// ---- 使用範圍導覽（#114） ----

#[test]
fn empty_sheet_g_and_dollar_fall_back_to_first_row_and_a() {
    // 空表的使用範圍不存在：`G` 回第 1 列、`$` 回 A 欄，皆不 underflow。
    let mut h = Harness::new(80, 20);
    h.place_cursor(5, 3);
    h.press(KeyCode::Char('G'));
    assert_eq!(
        h.state.cursor(),
        (0, 3),
        "G must fall back to row 1 and keep the column"
    );
    h.press(KeyCode::Char('$'));
    assert_eq!(
        h.state.cursor(),
        (0, 0),
        "$ must fall back to column A and keep the row"
    );
    // `w` 的行末同一個「最後使用欄」邊界，空表回退 A 欄。
    h.press(KeyCode::Char('w'));
    assert_eq!(h.state.cursor(), (0, 0));
}

#[test]
fn formula_cell_counts_as_content_but_view_state_does_not() {
    // 使用範圍只認有值或有公式的格；欄寬、列高不算。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('>'));
    h.press(KeyCode::Char('+'));
    h.press(KeyCode::Char('G'));
    h.press(KeyCode::Char('$'));
    assert_eq!(
        h.state.cursor(),
        (0, 0),
        "column width and row height are not content"
    );

    // 公式格（快取值仍是空）算內容：`G`／`$` 指向它。
    put_cell(&mut h, 6, 4, "=1+1");
    h.press(KeyCode::Char('G'));
    assert_eq!(h.state.cursor().0, 6, "formula-only row is used");
    h.press(KeyCode::Char('$'));
    assert_eq!(h.state.cursor(), (6, 4), "formula-only column is used");
}

#[test]
fn used_range_follows_delete_and_undo_redo() {
    // 刪掉最遠的內容後 `G`／`$` 指向新的最後內容；undo／redo 即時反映。
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 1, 1, "near");
    put_text(&mut h, 10, 5, "far");
    h.place_cursor(10, 5);
    h.press(KeyCode::Char('G'));
    assert_eq!(h.state.cursor(), (10, 5));
    h.press(KeyCode::Char('$'));
    assert_eq!(h.state.cursor(), (10, 5));

    h.press(KeyCode::Char('d')); // 剪下最遠的格。
    assert_eq!(h.state.cell_text(10, 5), "");
    h.press(KeyCode::Char('G'));
    assert_eq!(h.state.cursor().0, 1, "G follows the new last used row");
    h.press(KeyCode::Char('$'));
    assert_eq!(h.state.cursor().1, 1, "$ follows the new last used column");

    h.press(KeyCode::Char('u'));
    h.press(KeyCode::Char('G'));
    assert_eq!(h.state.cursor().0, 10, "undo restores the used range");
    h.press(KeyCode::Char('$'));
    assert_eq!(h.state.cursor().1, 5, "undo restores the last used column");

    h.press_with_mods(KeyCode::Char('r'), KeyModifiers::CONTROL);
    h.press(KeyCode::Char('G'));
    assert_eq!(h.state.cursor().0, 1, "redo shrinks the used range again");
    h.press(KeyCode::Char('$'));
    assert_eq!(h.state.cursor().1, 1, "redo shrinks the last used column");
}

#[test]
fn status_line_does_not_gain_used_range_field() {
    // 狀態列不新增使用範圍顯示：遠端內容存在時格式與只有 A1 內容時相同。
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 10, 3, "x");
    h.render();
    assert_eq!(
        h.status_rows()[0],
        "[N][vim:on] Sheet1!A1 [1/1]",
        "status row must stay byte-identical"
    );
}

// ---- 單字移動（w／b） ----

#[test]
fn w_jumps_to_next_word_start_on_same_row() {
    let mut h = Harness::new(80, 20);
    // 列 0：A1=字、B1=空、C1D1=連段、E1=空、F1=字。
    put_text(&mut h, 0, 0, "a");
    put_text(&mut h, 0, 2, "c");
    put_text(&mut h, 0, 3, "d");
    put_text(&mut h, 0, 5, "f");
    assert_eq!(h.state.cursor(), (0, 0));
    h.press(KeyCode::Char('w'));
    assert_eq!(
        h.state.cursor().1,
        2,
        "w from word start jumps to next word"
    );
    h.press(KeyCode::Char('w'));
    assert_eq!(h.state.cursor().1, 5);
    // 已無下個詞 → 夾到最後使用欄 F（#114）。
    h.press(KeyCode::Char('w'));
    assert_eq!(h.state.cursor().1, 5);
}

#[test]
fn b_jumps_to_prev_word_start_on_same_row() {
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 0, "a");
    put_text(&mut h, 0, 2, "c");
    put_text(&mut h, 0, 3, "d");
    put_text(&mut h, 0, 5, "f");
    h.place_cursor(h.state.cursor().0, 5);
    h.press(KeyCode::Char('b'));
    assert_eq!(h.state.cursor().1, 2);
    h.press(KeyCode::Char('b'));
    assert_eq!(h.state.cursor().1, 0);
    // 已在首詞詞首 → 行首夾取。
    h.press(KeyCode::Char('b'));
    assert_eq!(h.state.cursor().1, 0);
}

#[test]
fn w_b_inside_word_and_on_blank_behave_like_vim() {
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 2, "c");
    put_text(&mut h, 0, 3, "d");
    put_text(&mut h, 0, 4, "e");
    // 在詞中（D1）按 b 回本詞詞首 C1。
    h.place_cursor(h.state.cursor().0, 3);
    h.press(KeyCode::Char('b'));
    assert_eq!(h.state.cursor().1, 2);
    // 在空白（B1）按 w 到下個詞首 C1。
    h.place_cursor(h.state.cursor().0, 1);
    h.press(KeyCode::Char('w'));
    assert_eq!(h.state.cursor().1, 2);
    // 在空白（B1）按 b 到上個詞首 → 無上個詞則行首。
    h.place_cursor(h.state.cursor().0, 1);
    h.press(KeyCode::Char('b'));
    assert_eq!(h.state.cursor().1, 0);
}

#[test]
fn w_b_on_empty_row_clamp_to_last_used_col_and_row_start() {
    // #114：空列的水平邊界跟著使用範圍——`w` 夾到最後使用欄 H，
    // `b` 仍夾到行首 A（行首語義不變）。
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 5, 7, "x");
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('w'));
    assert_eq!(h.state.cursor(), (0, 7), "w clamps to the last used column");
    h.press(KeyCode::Char('b'));
    assert_eq!(h.state.cursor(), (0, 0), "b clamps to the row start");
}

// ---- 半頁捲動與視窗跟隨 ----

#[test]
fn ctrl_d_u_move_half_page_by_visible_lines() {
    let mut h = Harness::new(80, 20);
    h.render();
    let vis = h.state.viewport().lines;
    assert!(vis >= 2, "need at least 2 visible rows, got {vis}");
    let half = (vis / 2).max(1);
    h.press_with_mods(KeyCode::Char('d'), KeyModifiers::CONTROL);
    assert_eq!(h.state.cursor().0, half);
    h.press_with_mods(KeyCode::Char('d'), KeyModifiers::CONTROL);
    assert_eq!(h.state.cursor().0, half * 2);
    h.press_with_mods(KeyCode::Char('u'), KeyModifiers::CONTROL);
    assert_eq!(h.state.cursor().0, half);
    // 頂部夾取不 panic。
    h.press_with_mods(KeyCode::Char('u'), KeyModifiers::CONTROL);
    h.press_with_mods(KeyCode::Char('u'), KeyModifiers::CONTROL);
    assert_eq!(h.state.cursor().0, 0);
}

#[test]
fn viewport_follows_cursor_and_status_shows_address() {
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 200, 0, "END");
    h.render();
    assert_eq!((h.state.viewport().top, h.state.viewport().left), (0, 0));
    // 跳到最後使用列：視窗原點跟著走，狀態列位址一致。
    h.press(KeyCode::Char('G'));
    h.render();
    assert!(h.state.viewport().top > 0, "viewport must follow to bottom");
    assert_eq!(h.state.viewport().top + h.state.viewport().lines, 201);
    let text = h.buffer_text();
    assert!(
        text.contains("A201"),
        "status must show the last used row, got:\n{text}"
    );
    // 回頂：視窗回到原點。
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('g'));
    h.render();
    assert_eq!(h.state.viewport().top, 0);
    let text2 = h.buffer_text();
    assert!(text2.contains("A1"));
}

#[test]
fn resize_adapts_visible_range() {
    let mut h = Harness::new(80, 20);
    h.render();
    let (small_rows, small_cols) = (h.state.viewport().lines, h.state.viewport().cols);
    h.resize(120, 30);
    h.render();
    let (big_rows, big_cols) = (h.state.viewport().lines, h.state.viewport().cols);
    assert!(
        big_rows > small_rows,
        "taller terminal must show more rows: {small_rows} -> {big_rows}"
    );
    assert!(
        big_cols > small_cols,
        "wider terminal must show more cols: {small_cols} -> {big_cols}"
    );
    // 可見範圍確實跟著變：大視窗 buffer 含更多列頭。
    let text = h.buffer_text();
    assert!(text.contains("A"), "header must show col A:\n{text}");
}

#[test]
fn grid_shows_headers_cursor_and_status_address() {
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 1, 1, "Hello");
    h.place_cursor(1, 1);
    h.render();
    let text = h.buffer_text();
    // A1 位址制欄列頭。
    assert!(text.contains('A'), "must show col header A:\n{text}");
    assert!(text.contains('B'), "must show col header B:\n{text}");
    assert!(text.contains('1'), "must show row header 1:\n{text}");
    assert!(text.contains('2'), "must show row header 2:\n{text}");
    // 格內容 + 游標位址 + 模式列。
    assert!(text.contains("Hello"), "must render cell value:\n{text}");
    assert!(text.contains("B2"), "status must show cursor B2:\n{text}");
    assert!(text.contains("[N]"), "status must show Normal:\n{text}");
    // 按鍵序列後三者一致（harness 斷言：位址、視窗偏移、狀態列）。
    h.press(KeyCode::Char('l'));
    h.render();
    assert_eq!(h.state.cursor_a1(), "C2");
    let text2 = h.buffer_text();
    assert!(text2.contains("C2"), "status must follow to C2:\n{text2}");
}

#[test]
fn bad_config_warning_surfaces_in_status_bar() {
    let mut h = Harness::with_status(80, 20, "config 解析失敗，已用預設啟動");
    h.render();
    let text = h.buffer_text();
    // 寬字元在 buffer 佔 2 列（延續格為空白），壓掉空白再斷言。
    let compact: String = text.chars().filter(|c| *c != ' ').collect();
    assert!(
        compact.contains("預設"),
        "status bar must surface config warning, got:\n{text}"
    );
}
