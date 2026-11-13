//! 合併區域（#168、#173）：xlsx 讀取後的可見行為——裁剪、阻擋溢出、折行、整區著色、
//! 狀態列範圍、使用範圍與自動適寬；以及列／欄結構調整的拒絕與平移。
//!
//! 主要接縫是 `Harness` + 真實暫存 xlsx（`:e <path>`，ADR-0015）；fixture 由
//! `rust_xlsxwriter` 現場產生，不提交二進位檔。

use std::path::PathBuf;

use crossterm::event::KeyCode;
use rust_xlsxwriter::{Format, Workbook as XlsxWorkbook};

use crate::model::DEFAULT_COL_WIDTH;

use crate::test_support::*;

// ---- fixture（#168）：rust_xlsxwriter 現場產生含合併的 xlsx ----

/// 合併 fixture 描述：`(top, left, bottom, right, 錨點文字)`。
type MergeSpec<'a> = (u32, u16, u32, u16, &'a str);

/// 一組合併 fixture 描述。
type MergeList<'a> = &'a [MergeSpec<'a>];

/// 產生一張表的 xlsx：`merges` 為 `(top, left, bottom, right, 錨點文字)`，
/// `cells` 為 `(row, col, 文字)`，寫入順序在合併之後（可造出覆蓋格有值的
/// 壞檔）。
fn write_merge_fixture(name: &str, merges: MergeList<'_>, cells: &[(u32, u16, &str)]) -> PathBuf {
    let path = tmp_path(name);
    let mut wb = XlsxWorkbook::new();
    let ws = wb.add_worksheet();
    ws.set_name("Sheet1").expect("sheet name");
    for &(top, left, bottom, right, text) in merges {
        ws.merge_range(top, left, bottom, right, text, &Format::new())
            .expect("merge fixture range");
    }
    for &(row, col, text) in cells {
        ws.write_string(row, col, text).expect("fixture cell");
    }
    wb.save(&path).expect("save merge fixture");
    path
}

/// 開啟 fixture（`:e <path>`）後刪檔；回傳 harness。
fn open_fixture(path: &std::path::Path) -> Harness {
    let mut h = Harness::new(100, 20);
    assert!(
        !type_cmd(&mut h, &format!("e {}", path.display())),
        ":e must open the fixture"
    );
    h
}

// ---- 使用範圍與自動適寬（#168） ----

#[test]
fn g_and_dollar_reach_the_bottom_right_of_an_empty_anchor_merge() {
    // 空錨點的 A1:C3 合併：沒有儲存格，使用範圍仍涵蓋整個矩形（ADR-0038 §1）。
    let path = write_merge_fixture("bottom_right.xlsx", &[(0, 0, 2, 2, "")], &[]);
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);

    h.press(KeyCode::Char('G'));
    assert_eq!(h.state.cursor(), (2, 0), "G reaches the merge's last row");
    h.press(KeyCode::Char('$'));
    assert_eq!(
        h.state.cursor(),
        (2, 2),
        "$ reaches the merge's last column"
    );
}

#[test]
fn autofit_columns_skips_merged_anchor_text() {
    // 合併 A1:C1 的標題很長；`g=` 只看得到 A2 的內容，不得被標題撐爆。
    let path = write_merge_fixture(
        "autofit_g.xlsx",
        &[(
            0,
            0,
            0,
            2,
            "a very long merged title that must not widen column A",
        )],
        &[(1, 0, "abc")],
    );
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);

    h.place_cursor(1, 0);
    press_autofit(&mut h);
    assert_eq!(
        h.state.col_width(0),
        crate::model::MIN_COL_WIDTH,
        "the merged title must not participate in g="
    );
}

#[test]
fn autofit_used_range_skips_merged_anchor_text() {
    // `:g=` 掃使用範圍（含合併矩形）的每一欄；合併錨點的文字要跳過。
    let path = write_merge_fixture(
        "autofit_used.xlsx",
        &[(
            0,
            0,
            0,
            2,
            "a very long merged title that must not widen column A",
        )],
        &[(1, 0, "abc")],
    );
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);

    assert!(!type_cmd(&mut h, "g="));
    assert_eq!(
        h.state.col_width(0),
        crate::model::MIN_COL_WIDTH,
        ":g= measures only real cells, not merged anchors"
    );
    assert_eq!(
        h.state.col_width(1),
        DEFAULT_COL_WIDTH,
        "the empty covered column keeps the default width"
    );
}

// ---- 顯示：裁剪、阻擋溢出、多列（#168） ----

/// 畫面某格（欄名、列號）左緣的字元（空白格回 `" "`）。
fn cell_symbol(h: &Harness, column_name: &str, row_label: &str) -> String {
    let (x, y) = screen_cell(h, column_name, row_label);
    h.terminal.backend().buffer()[(x, y)].symbol().to_string()
}

#[test]
fn one_by_n_merge_shows_the_anchor_once_and_covered_cells_blank() {
    let path = write_merge_fixture("one_by_n.xlsx", &[(0, 0, 0, 2, "Title")], &[]);
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);
    h.render();

    let screen = h.buffer_text();
    assert_eq!(
        screen.matches("Title").count(),
        1,
        "the anchor value appears exactly once:\n{screen}"
    );
    assert_eq!(
        cell_symbol(&h, "A", "1"),
        "T",
        "the anchor carries the value"
    );
    assert_eq!(cell_symbol(&h, "B", "1"), " ", "a covered cell stays blank");
    assert_eq!(cell_symbol(&h, "C", "1"), " ", "a covered cell stays blank");
}

#[test]
fn anchor_text_is_clipped_at_the_region_right_edge() {
    // 40 字 > A1:C1 的 36 格可用寬：前 36 字分散在三欄，尾端裁剪、不出區域。
    let text = "AAAABBBBCCCCDDDDEEEEFFFFGGGGHHHHIIIIJJJJ";
    let path = write_merge_fixture("clipped.xlsx", &[(0, 0, 0, 2, text)], &[]);
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);
    h.render();

    let screen = h.buffer_text();
    assert!(
        screen.contains("AAAABBBBCCCC"),
        "the anchor head renders:\n{screen}"
    );
    assert!(
        screen.contains("DDDDEEEEFFFF"),
        "the anchor's own text may fill its covered cells:\n{screen}"
    );
    assert!(
        screen.contains("GGGGHHHHIIII"),
        "the last region column carries the third slice:\n{screen}"
    );
    assert!(
        !screen.contains("JJJJ"),
        "text past the region is clipped, not spilled:\n{screen}"
    );
    assert_eq!(
        cell_symbol(&h, "D", "1"),
        " ",
        "no glyph outside the region:\n{screen}"
    );
}

#[test]
fn any_merge_blocks_foreign_spill_from_the_left_even_when_empty() {
    // A1 的長文字不得穿過空白錨點的 B1:D1 合併（結構格，不是空白格）。
    let path = write_merge_fixture(
        "blocked.xlsx",
        &[(0, 1, 0, 3, "")],
        &[(0, 0, "AAAABBBBCCCCDDDDEEEE")],
    );
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);
    h.render();

    let screen = h.buffer_text();
    assert!(
        screen.contains("AAAABBBBCCCC"),
        "the foreign source renders up to its own width:\n{screen}"
    );
    assert!(
        !screen.contains("DDDD"),
        "the empty merge blocks the foreign continuation:\n{screen}"
    );
    assert_eq!(cell_symbol(&h, "B", "1"), " ", "the merge is a barrier");
    assert_eq!(cell_symbol(&h, "C", "1"), " ", "the merge is a barrier");
    assert_eq!(cell_symbol(&h, "D", "1"), " ", "the merge is a barrier");
}

#[test]
fn multi_row_merge_shows_content_only_on_the_anchor_row() {
    // A1:B3 的 3x2 合併：只有錨點列顯示內容，覆蓋列空白（v1 不做 row span）。
    let path = write_merge_fixture("multi_row.xlsx", &[(0, 0, 2, 1, "tall")], &[]);
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);
    h.render();

    let y1 = screen_cell(&h, "A", "1").1;
    let y2 = screen_cell(&h, "A", "2").1;
    let y3 = screen_cell(&h, "A", "3").1;
    assert_eq!(y2, y1 + 1, "a 3-row merge must not grow the anchor row");
    assert_eq!(y3, y1 + 2, "covered rows stay single-line");
    assert!(
        screen_row(&h, y1).contains("tall"),
        "anchor row shows content"
    );
    assert!(
        !screen_row(&h, y2).contains("tall"),
        "the first covered row stays blank"
    );
    assert!(
        !screen_row(&h, y3).contains("tall"),
        "the second covered row stays blank"
    );
}

#[test]
fn partial_visibility_shows_the_anchor_text_slice() {
    // 寬欄把 A1:C1 的錨點捲出左緣：B 要顯示錨點文字的續段切片，不是從頭。
    let text = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let path = write_merge_fixture("partial.xlsx", &[(0, 0, 0, 2, text)], &[]);
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);

    h.stage_col_width(0, 40);
    h.stage_col_width(1, 40);
    h.place_cursor(0, 2);
    h.render();
    assert_eq!(
        h.state.viewport().left,
        1,
        "the anchor column must scroll off-screen left"
    );
    let screen = h.buffer_text();
    assert!(
        screen.contains("opqrstuvwxyz"),
        "the visible covered column shows the correct slice:\n{screen}"
    );
    assert!(
        !screen.contains("ABCDEFGHIJ"),
        "the head of the anchor text must stay off-screen:\n{screen}"
    );
    assert_eq!(
        cell_symbol(&h, "C", "1"),
        " ",
        "nothing spills past the region:\n{screen}"
    );
}

// ---- 顯示：W 以合併寬度折行（#168） ----

#[test]
fn wrap_uses_the_merged_width_and_spreads_lines_across_columns() {
    // A1:C1 可用寬 36：40 字折成 36 + 4，兩行分散在 A/B/C 三欄。
    let text = "0123456789ABCDEFGHIJ0123456789abcdefghij";
    let path = write_merge_fixture("wrap.xlsx", &[(0, 0, 0, 2, text)], &[]);
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);
    h.press(KeyCode::Char('W'));
    h.render();

    let y1 = screen_cell(&h, "A", "1").1;
    let first = screen_row(&h, y1);
    let second = screen_row(&h, y1 + 1);
    assert!(
        first.contains("0123456789AB")
            && first.contains("CDEFGHIJ0123")
            && first.contains("456789abcdef"),
        "the first wrapped line spreads across the region's columns:\n{first}"
    );
    assert!(
        second.contains("ghij"),
        "the wrapped tail starts the second display line:\n{second}"
    );
    assert_eq!(
        screen_cell(&h, "A", "2").1,
        y1 + 2,
        "the anchor row is two display lines tall"
    );
    assert_eq!(
        cell_symbol(&h, "D", "1"),
        " ",
        "nothing spills past the region"
    );
    assert_eq!(
        h.terminal.backend().buffer()[(screen_cell(&h, "B", "1").0, y1 + 1)].symbol(),
        " ",
        "a covered column has no second-line text when the line ended"
    );
}

#[test]
fn wrap_does_not_span_covered_rows_of_a_multi_row_merge() {
    // A1:B3 的合併：W 只在錨點列折行（列高 2），覆蓋列維持空白單列。
    let text = "0123456789ABCDEFGHIJKLMNOPQRSTUV";
    let path = write_merge_fixture("wrap_multirow.xlsx", &[(0, 0, 2, 1, text)], &[]);
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);
    h.press(KeyCode::Char('W'));
    h.render();

    let y1 = screen_cell(&h, "A", "1").1;
    let y2 = screen_cell(&h, "A", "2").1;
    let y3 = screen_cell(&h, "A", "3").1;
    assert_eq!(y2, y1 + 2, "the anchor row carries both wrapped lines");
    assert_eq!(y3, y2 + 1, "covered rows are not grown or repeated");
    assert!(
        !screen_row(&h, y2).contains("0123") && !screen_row(&h, y3).contains("0123"),
        "the merge content must not repeat on covered rows"
    );
    assert!(
        !screen_row(&h, y1).contains("0123456789ABCDEFGHIJKLMNOPQRSTUV"),
        "the title must wrap, not fit on one line"
    );
}

// ---- 顯示：整區著色與狀態列範圍（#168） ----

/// #162 命中配色（與 search.rs 同一組使用者可見常數）。
const HIT_BG: ratatui::style::Color = ratatui::style::Color::Rgb(0, 95, 0);

/// 送出一個已提交的搜尋查詢。
fn search(h: &mut Harness, query: &str) {
    h.press(KeyCode::Char('/'));
    type_str(h, query);
    h.press(KeyCode::Enter);
}

/// 畫面某格（欄名＋列號）的背景色。
fn bg(h: &Harness, column: &str, row: &str) -> ratatui::style::Color {
    let (x, y) = screen_cell(h, column, row);
    cell_bg(h, x, y)
}

#[test]
fn cursor_paints_the_whole_region_and_content_stays_at_the_anchor() {
    let path = write_merge_fixture("cursor_region.xlsx", &[(0, 0, 0, 2, "Title")], &[]);
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);
    h.place_cursor(0, 0);
    h.render();

    for column in ["A", "B", "C"] {
        assert_eq!(
            bg(&h, column, "1"),
            ratatui::style::Color::Blue,
            "column {column} belongs to the cursor's merged region"
        );
    }
    assert_eq!(
        bg(&h, "D", "1"),
        ratatui::style::Color::Reset,
        "outside the region stays unstyled"
    );
    // 內容只在錨點：A 是 T，覆蓋格沒有重複的文字。
    assert_eq!(cell_symbol(&h, "A", "1"), "T");
    assert_eq!(cell_symbol(&h, "B", "1"), " ");
    assert_eq!(cell_symbol(&h, "C", "1"), " ");
}

#[test]
fn visual_selection_paints_the_whole_region() {
    // 選取只碰到覆蓋格 B1（B1:B2），整個 A1:C1 都要塗滿選取色。
    let path = write_merge_fixture("visual_region.xlsx", &[(0, 0, 0, 2, "Title")], &[]);
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);
    h.place_cursor(0, 1);
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.selected_bounds(), (0, 1, 1, 1));
    h.render();

    for column in ["A", "B", "C"] {
        assert_eq!(
            bg(&h, column, "1"),
            ratatui::style::Color::Yellow,
            "column {column} is part of the selected region"
        );
    }
    assert_eq!(
        bg(&h, "B", "2"),
        ratatui::style::Color::Blue,
        "the cursor cell keeps the cursor style"
    );
}

#[test]
fn search_hit_paints_the_whole_region() {
    let path = write_merge_fixture("search_region.xlsx", &[(0, 0, 0, 2, "Title")], &[]);
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);
    search(&mut h, "Title");
    assert_eq!(h.state.cursor(), (0, 0), "search lands on the anchor");
    // 游標移出命中格，才看得到命中底色（游標優先）。
    h.press(KeyCode::Char('j'));
    h.render();

    for column in ["A", "B", "C"] {
        assert_eq!(
            bg(&h, column, "1"),
            HIT_BG,
            "the search hit paints column {column} of the region"
        );
    }
    assert_eq!(
        bg(&h, "D", "1"),
        ratatui::style::Color::Reset,
        "matching stops at the region's right edge"
    );
}

#[test]
fn normal_status_shows_the_full_merged_range() {
    let path = write_merge_fixture("status_range.xlsx", &[(0, 0, 2, 1, "tall")], &[]);
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);
    h.render();

    let status = status_text(&h);
    assert!(
        status.contains("Sheet1!A1:B3"),
        "Normal status must show the whole merged range:\n{status}"
    );
}

#[test]
fn insert_cursor_and_content_stay_at_the_anchor() {
    // 在合併錨點進入 Insert：反白游標與編輯內容只在錨點，覆蓋格仍是空的。
    let path = write_merge_fixture("insert_anchor.xlsx", &[(0, 0, 0, 2, "Title")], &[]);
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('i'));
    assert_eq!(h.state.mode(), crate::vim::Mode::Insert);
    h.render();

    let (ax, ay) = screen_cell(&h, "A", "1");
    assert_eq!(
        cell_bg(&h, ax, ay),
        ratatui::style::Color::White,
        "the reverse-video insert cursor stays on the anchor"
    );
    assert_eq!(
        cell_symbol(&h, "A", "1"),
        "T",
        "content starts at the anchor"
    );
    assert_eq!(
        cell_symbol(&h, "B", "1"),
        " ",
        "the editor text is not repeated"
    );
    assert_eq!(
        cell_symbol(&h, "C", "1"),
        " ",
        "the editor text is not repeated"
    );
}

// ---- 結構調整切過合併就拒絕（#173） ----

/// 一次「切過合併」的結構命令案例。
struct CutCase<'a> {
    /// 案例名稱（fixture 檔名與失敗訊息用）。
    name: &'a str,
    /// 合併 fixture 描述。
    merges: MergeList<'a>,
    /// 放置游標的格。
    cursor: (usize, usize),
    /// 送出的兩鍵。
    keys: [KeyCode; 2],
    /// 狀態列應指出的區域。
    range: &'a str,
}

#[test]
fn structural_keys_refuse_merge_cuts_and_leave_the_workbook_unchanged() {
    // 六個結構鍵：插入在區域內、刪到錨點列／欄、刪到區域內，一律拒絕。
    let vertical = [(0u32, 0u16, 2u32, 0u16, "V")]; // A1:A3
    let tall = [(0u32, 0u16, 3u32, 0u16, "V")]; // A1:A4
    let horizontal = [(0u32, 0u16, 0u32, 2u16, "H")]; // A1:C1
    let wide = [(0u32, 0u16, 0u32, 3u16, "H")]; // A1:D1
    let cases = [
        CutCase {
            name: "ri",
            merges: &vertical,
            cursor: (1, 0),
            keys: [KeyCode::Char('r'), KeyCode::Char('i')],
            range: "A1:A3",
        },
        CutCase {
            name: "ro",
            merges: &tall,
            cursor: (0, 0),
            keys: [KeyCode::Char('r'), KeyCode::Char('o')],
            range: "A1:A4",
        },
        CutCase {
            name: "rd_anchor",
            merges: &vertical,
            cursor: (0, 0),
            keys: [KeyCode::Char('r'), KeyCode::Char('d')],
            range: "A1:A3",
        },
        CutCase {
            name: "rd_inside",
            merges: &vertical,
            cursor: (1, 0),
            keys: [KeyCode::Char('r'), KeyCode::Char('d')],
            range: "A1:A3",
        },
        CutCase {
            name: "ci",
            merges: &horizontal,
            cursor: (0, 1),
            keys: [KeyCode::Char('c'), KeyCode::Char('i')],
            range: "A1:C1",
        },
        CutCase {
            name: "co",
            merges: &wide,
            cursor: (0, 0),
            keys: [KeyCode::Char('c'), KeyCode::Char('o')],
            range: "A1:D1",
        },
        CutCase {
            name: "cd_anchor",
            merges: &horizontal,
            cursor: (0, 0),
            keys: [KeyCode::Char('c'), KeyCode::Char('d')],
            range: "A1:C1",
        },
    ];
    for case in cases {
        let path = write_merge_fixture(&format!("173_refuse_{}.xlsx", case.name), case.merges, &[]);
        let mut h = open_fixture(&path);
        let _ = std::fs::remove_file(&path);

        // 尺寸也屬必須原封不動的部分。
        h.stage_col_width(0, 30);
        h.place_cursor(case.cursor.0, case.cursor.1);
        let before = h.state.workbook_snapshot();
        let depth = h.state.undo_depth();
        let dirty = h.state.is_dirty();
        for key in case.keys {
            h.press(key);
        }
        let expected = format!("合併區域 {} 會被切過；先取消合併", case.range);
        assert_eq!(h.state.status(), Some(expected.as_str()), "{}", case.name);
        assert_eq!(
            h.state.workbook_snapshot(),
            before,
            "{}: no cell, size, merge or formula may move",
            case.name
        );
        assert_eq!(h.state.undo_depth(), depth, "{}: no undo entry", case.name);
        assert_eq!(
            h.state.last_undo_label(),
            None,
            "{}: no undo entry",
            case.name
        );
        assert_eq!(
            h.state.is_dirty(),
            dirty,
            "{}: dirty state unchanged",
            case.name
        );
        assert_eq!(
            h.state.cursor(),
            case.cursor,
            "{}: cursor restored",
            case.name
        );
        assert_eq!(
            h.state.selection().anchor,
            None,
            "{}: Normal mode",
            case.name
        );
        h.render();
        assert!(
            compact(&status_text(&h)).contains(&compact(&expected)),
            "{}: the status line must print the refusal:\n{}",
            case.name,
            status_text(&h)
        );
    }
}

// ---- 結構調整在合併區域外：整區平移或不受影響（#173） ----

#[test]
fn row_changes_outside_a_merge_shift_or_leave_the_region() {
    // `ri` 在區域上方：整區下移，undo 還原座標與內容。
    let path = write_merge_fixture("173_row_insert_before.xlsx", &[(1, 0, 2, 0, "V")], &[]);
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);
    let before = h.state.workbook_snapshot();
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('r'));
    h.press(KeyCode::Char('i'));
    assert_eq!(h.state.status(), Some("已插入一列"));
    assert_eq!(
        h.state.cell_text(2, 0),
        "V",
        "the anchor moved with the region"
    );
    assert_eq!(h.state.cell_text(1, 0), "");
    h.place_cursor(2, 0);
    h.render();
    let status = status_text(&h);
    assert!(
        status.contains("Sheet1!A3:A4"),
        "the whole region shifted, never split or resized:\n{status}"
    );
    h.press(KeyCode::Char('u'));
    assert_eq!(
        h.state.workbook_snapshot(),
        before,
        "undo restores the merge"
    );

    // `rd` 在區域上方：整區上移。
    let path = write_merge_fixture(
        "173_row_delete_before.xlsx",
        &[(2, 0, 3, 0, "V")],
        &[(0, 0, "x")],
    );
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('r'));
    h.press(KeyCode::Char('d'));
    assert_eq!(h.state.status(), Some("已刪除一列"));
    assert_eq!(h.state.cell_text(1, 0), "V", "the anchor moved up");
    h.place_cursor(1, 0);
    h.render();
    let status = status_text(&h);
    assert!(
        status.contains("Sheet1!A2:A3"),
        "deleting above shifts the whole region:\n{status}"
    );

    // `ro` 在區域下方：合併不動，下方資料照常下移。
    let path = write_merge_fixture(
        "173_row_insert_after.xlsx",
        &[(0, 0, 1, 0, "V")],
        &[(3, 0, "x")],
    );
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);
    h.place_cursor(2, 0);
    h.press(KeyCode::Char('r'));
    h.press(KeyCode::Char('o'));
    assert_eq!(h.state.status(), Some("已插入一列"));
    assert_eq!(h.state.cell_text(4, 0), "x", "content below still shifts");
    h.place_cursor(0, 0);
    h.render();
    let status = status_text(&h);
    assert!(
        status.contains("Sheet1!A1:A2"),
        "inserting below leaves the region:\n{status}"
    );

    // `rd` 在區域下方：合併不動。
    let path = write_merge_fixture(
        "173_row_delete_after.xlsx",
        &[(0, 0, 1, 0, "V")],
        &[(3, 0, "x")],
    );
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);
    h.place_cursor(3, 0);
    h.press(KeyCode::Char('r'));
    h.press(KeyCode::Char('d'));
    assert_eq!(h.state.status(), Some("已刪除一列"));
    assert_eq!(h.state.cell_text(3, 0), "", "the row below was deleted");
    h.place_cursor(0, 0);
    h.render();
    let status = status_text(&h);
    assert!(
        status.contains("Sheet1!A1:A2"),
        "deleting below leaves the region:\n{status}"
    );
}

#[test]
fn col_changes_outside_a_merge_shift_or_leave_the_region() {
    // `ci` 在區域左方：整區右移，undo 還原。
    let path = write_merge_fixture("173_col_insert_before.xlsx", &[(0, 1, 0, 2, "H")], &[]);
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);
    let before = h.state.workbook_snapshot();
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('c'));
    h.press(KeyCode::Char('i'));
    assert_eq!(h.state.status(), Some("已插入一欄"));
    assert_eq!(
        h.state.cell_text(0, 2),
        "H",
        "the anchor moved with the region"
    );
    h.place_cursor(0, 2);
    h.render();
    let status = status_text(&h);
    assert!(
        status.contains("Sheet1!C1:D1"),
        "the whole region shifted right:\n{status}"
    );
    h.press(KeyCode::Char('u'));
    assert_eq!(
        h.state.workbook_snapshot(),
        before,
        "undo restores the merge"
    );

    // `cd` 在區域左方：整區左移。
    let path = write_merge_fixture(
        "173_col_delete_before.xlsx",
        &[(0, 2, 0, 3, "H")],
        &[(0, 0, "x")],
    );
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('c'));
    h.press(KeyCode::Char('d'));
    assert_eq!(h.state.status(), Some("已刪除一欄"));
    assert_eq!(h.state.cell_text(0, 1), "H", "the anchor moved left");
    h.place_cursor(0, 1);
    h.render();
    let status = status_text(&h);
    assert!(
        status.contains("Sheet1!B1:C1"),
        "deleting on the left shifts the whole region:\n{status}"
    );

    // `co` 在區域右方：合併不動，右方資料照常右移。
    let path = write_merge_fixture(
        "173_col_insert_after.xlsx",
        &[(0, 0, 0, 1, "H")],
        &[(0, 3, "x")],
    );
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);
    h.place_cursor(0, 2);
    h.press(KeyCode::Char('c'));
    h.press(KeyCode::Char('o'));
    assert_eq!(h.state.status(), Some("已插入一欄"));
    assert_eq!(
        h.state.cell_text(0, 4),
        "x",
        "content right of the merge shifts"
    );
    h.place_cursor(0, 0);
    h.render();
    let status = status_text(&h);
    assert!(
        status.contains("Sheet1!A1:B1"),
        "inserting right of the region leaves it:\n{status}"
    );

    // `cd` 在區域右方：合併不動。
    let path = write_merge_fixture(
        "173_col_delete_after.xlsx",
        &[(0, 0, 0, 1, "H")],
        &[(0, 3, "x")],
    );
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);
    h.place_cursor(0, 3);
    h.press(KeyCode::Char('c'));
    h.press(KeyCode::Char('d'));
    assert_eq!(h.state.status(), Some("已刪除一欄"));
    assert_eq!(
        h.state.cell_text(0, 3),
        "",
        "the column right of the merge was deleted"
    );
    h.place_cursor(0, 0);
    h.render();
    let status = status_text(&h);
    assert!(
        status.contains("Sheet1!A1:B1"),
        "deleting right of the region leaves it:\n{status}"
    );
}

// ---- 工作表生命週期與合併（#173） ----

/// 產生兩張表的 xlsx，各帶自己的合併區域（工作表生命週期斷言用）。
fn write_two_sheet_merge_fixture(
    name: &str,
    first: (&str, MergeList<'_>),
    second: (&str, MergeList<'_>),
) -> PathBuf {
    let path = tmp_path(name);
    let mut wb = XlsxWorkbook::new();
    for (sheet_name, merges) in [first, second] {
        let ws = wb.add_worksheet();
        ws.set_name(sheet_name).expect("sheet name");
        for &(top, left, bottom, right, text) in merges {
            ws.merge_range(top, left, bottom, right, text, &Format::new())
                .expect("merge fixture range");
        }
    }
    wb.save(&path).expect("save merge fixture");
    path
}

#[test]
fn sheet_rename_and_move_keep_merges_and_delete_drops_them_with_undo() {
    let path = write_two_sheet_merge_fixture(
        "173_sheet_lifecycle.xlsx",
        ("Sheet1", &[(0, 0, 0, 1, "M")]), // A1:B1
        ("Data", &[(1, 1, 2, 2, "D")]),   // B2:C3
    );
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);

    // 改名與移動都不碰合併：切到被搬過的表仍看到完整範圍。
    assert!(!type_cmd(&mut h, "sheetrename 2 Nums"));
    assert!(!type_cmd(&mut h, "sheetmove 2 1"));
    assert_eq!(h.state.sheet_name(0), Some("Nums"));
    assert_eq!(h.state.sheet_name(1), Some("Sheet1"));
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('T'));
    assert_eq!(h.state.active_sheet(), 0);
    h.place_cursor(1, 1);
    h.render();
    let status = status_text(&h);
    assert!(
        status.contains("Nums!B2:C3"),
        "rename and move must not touch the merged region:\n{status}"
    );

    // 刪表把合併一起帶走；另一張表的合併不動。
    assert!(!type_cmd(&mut h, "sheetdelete 1"));
    assert_eq!(h.state.sheet_count(), 1);
    assert_eq!(h.state.sheet_name(0), Some("Sheet1"));
    h.place_cursor(0, 0);
    h.render();
    let status = status_text(&h);
    assert!(
        status.contains("Sheet1!A1:B1"),
        "the surviving sheet keeps its merge:\n{status}"
    );

    // undo 把整張表（含合併）帶回來。
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.sheet_count(), 2);
    assert_eq!(h.state.sheet_name(0), Some("Nums"));
    h.place_cursor(1, 1);
    h.render();
    let status = status_text(&h);
    assert!(
        status.contains("Nums!B2:C3"),
        "undo restores the deleted sheet's merge:\n{status}"
    );
}
