//! 合併區域（#167）：xlsx 讀取後的可見行為——裁剪、阻擋溢出、折行、整區著色、
//! 狀態列範圍、使用範圍與自動適寬；列／欄結構調整的拒絕與平移；以及 #170 的
//! 建立／取消（`M`、`:merge`、`:unmerge`、`.`、undo 與存檔重開）。
//!
//! 主要接縫是 `Harness` + 真實暫存 xlsx（`:e <path>`，ADR-0015）；fixture 由
//! `rust_xlsxwriter` 現場產生，不提交二進位檔。

use std::path::PathBuf;

use crossterm::event::{KeyCode, KeyModifiers, MouseEventKind};
use rust_xlsxwriter::{Format, Workbook as XlsxWorkbook};

use crate::model::MergeRect;

use crate::test_support::*;
use crate::ui::OverlayKind;
use crate::vim::Mode;

// ---- fixture（#168）：rust_xlsxwriter 現場產生含合併的 xlsx ----

/// fixture 的單一合併：`(top, left, bottom, right, 錨點文字)`。
type MergeSpec<'a> = (u32, u16, u32, u16, &'a str);

/// 一組合併 fixture 描述（#173 起沿用的名字）。
type MergeList<'a> = &'a [MergeSpec<'a>];

/// fixture 的單一儲存格：`(row, col, 文字)`。
type CellSpec<'a> = (u32, u16, &'a str);

/// 一組儲存格 fixture 描述。
type CellList<'a> = &'a [CellSpec<'a>];

/// fixture 的一張表：`(表名, merges, cells)`。
type SheetSpec<'a> = (&'a str, MergeList<'a>, CellList<'a>);

/// 產生多表 xlsx：每張表是 `(表名, merges, cells)`，寫入順序在合併之後
/// （可造出覆蓋格有值的壞檔；多表供換表吸附與生命週期測試）。
fn write_merge_workbook(name: &str, sheets: &[SheetSpec<'_>]) -> PathBuf {
    let path = tmp_path(name);
    let mut wb = XlsxWorkbook::new();
    for &(sheet_name, merges, cells) in sheets {
        let ws = wb.add_worksheet();
        ws.set_name(sheet_name).expect("sheet name");
        for &(top, left, bottom, right, text) in merges {
            ws.merge_range(top, left, bottom, right, text, &Format::new())
                .expect("merge fixture range");
        }
        for &(row, col, text) in cells {
            ws.write_string(row, col, text).expect("fixture cell");
        }
    }
    wb.save(&path).expect("save merge fixture");
    path
}

/// 單表版本的 [`write_merge_workbook`]（#168 起的既有 fixture）。
fn write_merge_fixture(name: &str, merges: MergeList<'_>, cells: CellList<'_>) -> PathBuf {
    write_merge_workbook(name, &[("Sheet1", merges, cells)])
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
fn g_and_dollar_snap_to_the_anchor_when_the_used_range_target_is_covered() {
    // 空錨點的 A1:C3 合併：沒有儲存格，使用範圍仍涵蓋整個矩形（ADR-0038 §1）。
    // 游標只能停在錨點：G 的落點列與 $ 的落點欄都在覆蓋格，因此吸附回 A1（#171）。
    let path = write_merge_fixture("bottom_right.xlsx", &[(0, 0, 2, 2, "")], &[]);
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);

    h.press(KeyCode::Char('G'));
    assert_eq!(
        h.state.cursor(),
        (0, 0),
        "G targets the merge's last row but must land on the anchor"
    );
    h.press(KeyCode::Char('$'));
    assert_eq!(
        h.state.cursor(),
        (0, 0),
        "$ targets the merge's last column but must land on the anchor"
    );
}

#[test]
fn autofit_normal_fits_a_loaded_merged_anchor_across_the_region() {
    // 合併 A1:C1 的標題寬 53；A2 的 "abc" 給 A 欄基礎寬 4，B/C 空欄為預設 12。
    // 缺口 25 分攤成 A +9（含餘數）、B/C 各 +8，區域和剛好 53（#176）。
    let title = "T".repeat(53);
    let path = write_merge_fixture("autofit_g.xlsx", &[(0, 0, 0, 2, &title)], &[(1, 0, "abc")]);
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);

    h.place_cursor(1, 0);
    press_autofit(&mut h);
    assert_eq!(
        (
            h.state.col_width(0),
            h.state.col_width(1),
            h.state.col_width(2)
        ),
        (13, 20, 20),
        "a loaded merge's anchor text sizes every column it spans"
    );
}

#[test]
fn autofit_used_range_fits_a_loaded_merged_anchor_across_the_region() {
    // `:g=` 掃使用範圍（含合併矩形）的每一欄，套用與按鍵 `g=` 相同的約束。
    let title = "T".repeat(53);
    let path = write_merge_fixture(
        "autofit_used.xlsx",
        &[(0, 0, 0, 2, &title)],
        &[(1, 0, "abc")],
    );
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);

    assert!(!type_cmd(&mut h, "g="));
    assert_eq!(
        (
            h.state.col_width(0),
            h.state.col_width(1),
            h.state.col_width(2)
        ),
        (13, 20, 20),
        ":g= applies the same merge constraint as g="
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
fn single_line_anchor_with_wrap_off_does_not_activate_cross_row_display() {
    // A1:B3 的 3×2 合併、錨點單行、W 關：跨列顯示的觸發條件（W 開或錨點含
    // 格內換行）不成立，維持今天的溢出顯示——只有錨點列有內容，覆蓋列空白、
    // 各列一顯示行。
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
fn visual_selection_does_not_clip_the_merged_anchor_text() {
    // A1:C1 的長標題以 `v`+`l` 選取：游標移到 D1，選取涵蓋 B1/C1。覆蓋格
    // 屬同一區域，選取樣式不得讓錨點文字提前在 A 欄截斷；文字照常填滿區域，
    // 並在區域右緣裁剪，D1 不得出現任何字形。
    let text = "AAAABBBBCCCCDDDDEEEEFFFFGGGGHHHHIIIIJJJJ";
    let path = write_merge_fixture("visual_spill.xlsx", &[(0, 0, 0, 2, text)], &[]);
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);

    h.place_cursor(0, 0);
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('l'));
    assert_eq!(h.state.cursor(), (0, 3), "l leaves the region for D1");
    assert_eq!(
        h.state.selection_footprint().bounds(),
        (0, 0, 0, 3),
        "the selection covers the whole region plus D1"
    );
    h.render();

    let screen = h.buffer_text();
    assert!(
        screen.contains("AAAABBBBCCCC"),
        "the anchor head renders:\n{screen}"
    );
    assert!(
        screen.contains("DDDDEEEEFFFF"),
        "the covered B1 still carries the anchor's own spill:\n{screen}"
    );
    assert!(
        screen.contains("GGGGHHHHIIII"),
        "the covered C1 carries the last slice:\n{screen}"
    );
    assert!(
        !screen.contains("JJJJ"),
        "text past the region is clipped, not spilled:\n{screen}"
    );
    assert_eq!(
        cell_symbol(&h, "D", "1"),
        " ",
        "no glyph escapes the region, even though D1 is selected:\n{screen}"
    );
}

#[test]
fn visual_selection_keeps_the_off_screen_merged_prefix_spilling() {
    // 同一個選取，但 A/B 欄各 40 寬、原點捲到 B 欄：離屏前綴的覆蓋格同樣
    // 不得阻擋錨點文字，B1 要顯示對應切片；文字仍在 C1 右緣結束。
    let text = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let path = write_merge_fixture("visual_prefix.xlsx", &[(0, 0, 0, 2, text)], &[]);
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);

    h.stage_col_width(0, 40);
    h.stage_col_width(1, 40);
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('l'));
    h.stage_viewport_anchor(0, 1);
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
        cell_symbol(&h, "D", "1"),
        " ",
        "nothing spills past the region:\n{screen}"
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
fn wrap_on_wrapped_anchor_spans_the_covered_rows_of_a_multi_row_merge() {
    // A1:B3 的合併寬 24：34 字在 W 開時折成 24 + 10 兩行。L = 2 小於 B = 3，
    // 區塊不長高，兩行依列帶分到前兩列，第三列是空帶。
    let text = "0123456789ABCDEFGHIJKLMNOPQRSTUV";
    let path = write_merge_fixture("wrap_multirow.xlsx", &[(0, 0, 2, 1, text)], &[]);
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);
    h.press(KeyCode::Char('W'));
    h.render();

    let y1 = screen_cell(&h, "A", "1").1;
    let y2 = screen_cell(&h, "A", "2").1;
    let y3 = screen_cell(&h, "A", "3").1;
    assert_eq!(y2, y1 + 1, "the covered row carries the second band line");
    assert_eq!(y3, y2 + 1, "covered rows are not grown or repeated");
    let first = screen_row(&h, y1);
    assert!(
        first.contains("0123456789AB") && first.contains("CDEFGHIJKLMN"),
        "the first band line spreads across the region's columns:\n{first}"
    );
    assert!(
        screen_row(&h, y2).contains("OPQRSTUV"),
        "the wrapped tail lands on the first covered row"
    );
    assert!(
        !screen_row(&h, y3).contains("OPQRSTUV") && !screen_row(&h, y3).contains("0123456789"),
        "the empty band leaves no text on the last covered row"
    );
    assert!(
        !first.contains(text),
        "the title must wrap, not fit on one line"
    );
}

// ---- 顯示：多列合併的跨列顯示（#179） ----

#[test]
fn in_cell_break_spans_covered_rows_when_wrap_is_off() {
    // A1:B3 錨點 "tall\nlabel"、W 關：格內換行本身就是觸發條件。L = 2、B = 3
    // → 不長高；硬換行跨列，第三列是空帶。
    let path = write_merge_fixture("hard_break_span.xlsx", &[(0, 0, 2, 1, "tall\nlabel")], &[]);
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);
    h.render();

    let y1 = screen_cell(&h, "A", "1").1;
    let y2 = screen_cell(&h, "A", "2").1;
    let y3 = screen_cell(&h, "A", "3").1;
    assert_eq!(y2, y1 + 1, "the hard break spans the adjacent covered row");
    assert_eq!(y3, y2 + 1, "the empty band stays one display line");
    assert!(
        screen_row(&h, y1).contains("tall"),
        "the anchor row shows the first hard line"
    );
    assert!(
        screen_row(&h, y2).contains("label"),
        "the covered row shows the second hard line"
    );
    assert!(
        !screen_row(&h, y3).contains("label") && !screen_row(&h, y3).contains("tall"),
        "the empty band leaves no text behind"
    );
}

#[test]
fn wrap_on_short_anchor_stays_top_aligned_with_blank_rows_below() {
    // A1:B3、錨點單行、W 開：跨列顯示觸發，但 L = 1 小於區塊高度（3 列）→
    // 文字靠上、下方兩列空白，區塊不長高。
    let path = write_merge_fixture("top_aligned.xlsx", &[(0, 0, 2, 1, "top")], &[]);
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);
    h.press(KeyCode::Char('W'));
    h.render();

    let y1 = screen_cell(&h, "A", "1").1;
    let y2 = screen_cell(&h, "A", "2").1;
    let y3 = screen_cell(&h, "A", "3").1;
    assert_eq!(y2, y1 + 1, "a short label does not grow the block");
    assert_eq!(y3, y2 + 1);
    assert!(
        screen_row(&h, y1).contains("top"),
        "the label stays at the block's top"
    );
    assert!(
        !screen_row(&h, y2).contains("top") && !screen_row(&h, y3).contains("top"),
        "rows below the label are blank"
    );
}

#[test]
fn multi_row_merge_grows_the_block_to_fit_in_cell_breaks() {
    // A1:A2 錨點五個硬行、W 關：L = 5、B = 2、D = 3 → 顯示列高 [3, 2]；
    // 第一列拿前三行、第二列拿後兩行。
    let path = write_merge_fixture(
        "grow_span.xlsx",
        &[(0, 0, 1, 0, "one\ntwo\nthree\nfour\nfive")],
        &[],
    );
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);
    h.render();

    let y1 = screen_cell(&h, "A", "1").1;
    let y2 = screen_cell(&h, "A", "2").1;
    assert_eq!(y2, y1 + 3, "the shortage is split across the block's rows");
    for (offset, line) in ["one", "two", "three", "four", "five"].iter().enumerate() {
        assert!(
            screen_row(&h, y1 + offset as u16).contains(line),
            "display line {offset} must show {line}"
        );
    }
}

#[test]
fn multi_row_merge_caps_block_growth_at_one_screenful() {
    // A1:A2 錨點折成 25 行，但可見行數是 14：區塊封頂在 14 行，兩列各 7 行。
    let text: String = (0..25).map(|i| format!("{i:012}")).collect();
    let path = write_merge_fixture("cap_span.xlsx", &[(0, 0, 1, 0, &text)], &[]);
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);
    h.press(KeyCode::Char('W'));
    h.render();

    let y1 = screen_cell(&h, "A", "1").1;
    let y2 = screen_cell(&h, "A", "2").1;
    assert_eq!(
        y2,
        y1 + 7,
        "growth stops at one screenful (14 lines over two rows)"
    );
    assert!(
        screen_row(&h, y1).contains("000000000000"),
        "the first band starts at the anchor text's first line"
    );
    assert!(
        screen_row(&h, y2).contains("000000000007"),
        "the second row starts at the eighth line"
    );
    assert!(
        !h.buffer_text().contains("000000000024"),
        "lines past the screenful are clipped"
    );
}

#[test]
fn scrolling_into_the_middle_of_a_block_shows_the_matching_band() {
    // A1:A3 錨點 15 個硬行、W 關：L = 15、B = 3，成長封頂 14 行 → 列高
    // [5, 5, 4]。滾輪下 3 行把原點移到第 2 列：畫面最上面是第二列的帶
    // （第 6..10 行），區塊頂端在畫面外時切片仍自區塊頂端起算。
    let text = (1..=15)
        .map(|i| format!("line{i:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    let path = write_merge_fixture("mid_block.xlsx", &[(0, 0, 2, 0, &text)], &[]);
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);
    h.render();
    let y1 = screen_cell(&h, "A", "1").1;
    assert!(screen_row(&h, y1).contains("line01"));

    h.mouse(MouseEventKind::ScrollDown, 10, 5);
    assert_eq!(
        h.state.viewport().top,
        1,
        "the wheel does not snap to the block"
    );
    h.render();
    let y2 = screen_cell(&h, "A", "2").1;
    assert!(
        screen_row(&h, y2).contains("line06"),
        "the band starts at the block top even though it is off screen"
    );
    assert!(
        screen_row(&h, y2 + 4).contains("line10"),
        "the covered row keeps its five-line band"
    );
    assert!(
        !h.buffer_text().contains("line01"),
        "the block top has scrolled off screen"
    );
}

#[test]
fn partially_visible_covered_rows_keep_the_horizontal_band_slice() {
    // A1:B3 的合併寬 80（A/B 各 40）：170 字 W 開折成 80 + 80 + 10 三行，
    // 列帶剛好一列一行。原點捲到 B 欄（A 欄在畫面外）：覆蓋列顯示自己的
    // 帶，橫向切片自合併區域左緣起算（第 120..160 字），不是從 B 欄重新折行。
    let text: String = (0..17).map(|i| format!("{i:010}")).collect();
    let path = write_merge_fixture("partial_multirow.xlsx", &[(0, 0, 2, 1, &text)], &[]);
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);
    h.stage_col_width(0, 40);
    h.stage_col_width(1, 40);
    h.press(KeyCode::Char('W'));
    h.place_cursor(0, 2);
    h.render();
    assert_eq!(
        h.state.viewport().left,
        1,
        "the anchor column must scroll off-screen left"
    );

    let y1 = screen_cell(&h, "B", "1").1;
    let y2 = screen_cell(&h, "B", "2").1;
    assert_eq!(y2, y1 + 1, "the covered row carries the second band line");
    assert!(
        screen_row(&h, y1).contains("0000000004000000000500000000060000000007")
            && !screen_row(&h, y1).contains("0000000012"),
        "the anchor row shows its own band's middle slice:\n{}",
        screen_row(&h, y1)
    );
    assert!(
        screen_row(&h, y2).contains("0000000012000000001300000000140000000015"),
        "the covered row's slice starts at the region left edge:\n{}",
        screen_row(&h, y2)
    );
}

#[test]
fn wrap_off_covered_row_wraps_a_long_neighbour_inside_its_column() {
    // A1:A3 錨點 "tall\nlabel"（W 關也觸發跨列），B2 是 20 字長鄰欄。覆蓋列
    // 是內容驅動列：W 關時鄰欄在自己的欄寬內折行（與硬換行列同一條規則），
    // 不再溢出到右側空欄；錨點列帶仍是第 1 列 "tall"、第 2 列 "label"、第 3
    // 列空帶（ADR-0039 §9）。
    let neighbour = "0123456789ABCDEFGHIJ";
    let path = write_merge_fixture(
        "covered_neighbour_wrap.xlsx",
        &[(0, 0, 2, 0, "tall\nlabel")],
        &[(1, 1, neighbour)],
    );
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);
    h.render();

    let y1 = screen_cell(&h, "A", "1").1;
    let y2 = screen_cell(&h, "A", "2").1;
    let y3 = screen_cell(&h, "A", "3").1;
    assert_eq!(y2, y1 + 1, "the anchor row takes the first band line");
    assert_eq!(y3, y2 + 2, "the covered row grows to B2's wrapped height");
    assert!(
        screen_row(&h, y1).contains("tall"),
        "the anchor row shows the first hard line"
    );
    let covered = screen_row(&h, y2);
    assert!(
        covered.contains("label") && covered.contains("0123456789AB"),
        "the covered row carries the second band line and B2's first wrapped line:\n{covered}"
    );
    assert!(
        !covered.contains("CDEFGHIJ"),
        "B2's tail wraps inside its column instead of spilling into C:\n{covered}"
    );
    assert_eq!(cell_symbol(&h, "C", "2"), " ", "no spill reaches C2");
    assert!(
        screen_row(&h, y2 + 1).contains("CDEFGHIJ"),
        "B2's second wrapped line stays inside its column"
    );
    assert_eq!(
        cell_symbol(&h, "A", "3"),
        " ",
        "the empty band leaves the last covered row blank"
    );
}

#[test]
fn two_blocks_sharing_rows_both_fit_in_row_major_order() {
    // A1:A3 與 B2:B4 共用第 2、3 列；兩塊錨點各 56 字（寬 12 → 各 5 行）。
    // A 先：D = 2 → 第 1、2 列各 +1；B 後：B = 2+1+1 = 4、D = 1、餘數給最上方
    // → 列高 [2, 3, 1, 1]。
    let a = "A".repeat(56);
    let b = "B".repeat(56);
    let path = write_merge_fixture(
        "shared_rows.xlsx",
        &[(0, 0, 2, 0, &a), (1, 1, 3, 1, &b)],
        &[],
    );
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);
    h.press(KeyCode::Char('W'));
    h.render();

    let y1 = screen_cell(&h, "A", "1").1;
    let y2 = screen_cell(&h, "A", "2").1;
    let y3 = screen_cell(&h, "A", "3").1;
    let y4 = screen_cell(&h, "A", "4").1;
    assert_eq!(
        y2,
        y1 + 2,
        "the first block's remainder goes to its top row"
    );
    assert_eq!(
        y3,
        y2 + 3,
        "the later block fills the shared row's shortfall"
    );
    assert_eq!(y4, y3 + 1);
    let shared = screen_row(&h, y2);
    assert!(
        shared.contains("AAAAAAAAAAAA") && shared.contains("BBBBBBBBBBBB"),
        "the shared row carries both blocks' bands:\n{shared}"
    );
    assert!(
        screen_row(&h, y4).contains("BBBBBBBB"),
        "the later block's tail lands on its last row"
    );
    assert!(
        !screen_row(&h, y3).contains("AAAAAAAAAAAA"),
        "the first block's empty band leaves no text"
    );
}

// ---- 顯示：編輯多列合併錨點時暫停跨列（#180） ----

#[test]
fn editing_a_multi_row_merge_anchor_suspends_cross_row_display() {
    // A1:A3 錨點 34 字、合併寬 12 → W 開時 L = 3，三列各拿一條列帶。編輯
    // 錨點時區塊暫停（不成長、不切帶）：覆蓋列落回普通的單列量測（空列一
    // 顯示行、沒有錨點文字切片），錨點列只依編輯列規則（W 開取緩衝硬行
    // 數）。取消後版面回到進入編輯前（W 開的跨列分配）。
    let text = "0123456789ABCDEFGHIJKLMNOPQRSTUV";
    let path = write_merge_fixture("edit_pause.xlsx", &[(0, 0, 2, 0, text)], &[]);
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);

    h.press(KeyCode::Char('W'));
    h.render();

    let y1 = screen_cell(&h, "A", "1").1;
    let y2 = screen_cell(&h, "A", "2").1;
    let y3 = screen_cell(&h, "A", "3").1;
    assert_eq!(y2, y1 + 1, "W 開時區塊三列各分到一條列帶");
    assert_eq!(y3, y2 + 1, "W 開時覆蓋列各一顯示行");
    assert!(
        screen_row(&h, y2).contains("CDEFGHIJKLMN"),
        "the second band line lands on the first covered row"
    );

    h.press(KeyCode::Char('i'));
    assert_eq!(h.state.mode(), crate::vim::Mode::Insert);
    h.render();

    let y1 = screen_cell(&h, "A", "1").1;
    let y2 = screen_cell(&h, "A", "2").1;
    let y3 = screen_cell(&h, "A", "3").1;
    assert_eq!(
        y2,
        y1 + 1,
        "the edit buffer occupies one line on the anchor row (W on)"
    );
    assert_eq!(
        y3,
        y2 + 1,
        "covered rows keep the ordinary W-on measurement (one line)"
    );
    // 版面暫停（每列一列高），但顯示由編輯窗格負責（ADR-0058）：折行的續行
    // 蓋過覆蓋列，看起來和穩定狀態的跨列分配一樣，只是來源是窗格。
    assert!(
        screen_row(&h, y1).contains("0123456789AB"),
        "the anchor row shows the edit buffer"
    );
    assert!(
        screen_row(&h, y2).contains("CDEFGHIJKLMN"),
        "the wrapped buffer continues over the first covered row"
    );
    assert!(
        screen_row(&h, y3).contains("OPQRSTUV"),
        "and over the second covered row"
    );

    h.press_with_mods(KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert_eq!(h.state.mode(), crate::vim::Mode::Normal);
    h.render();

    let y1 = screen_cell(&h, "A", "1").1;
    let y2 = screen_cell(&h, "A", "2").1;
    let y3 = screen_cell(&h, "A", "3").1;
    assert_eq!(y2, y1 + 1, "cancelling restores the pre-edit block layout");
    assert_eq!(y3, y2 + 1, "cancelling restores the pre-edit block layout");
    assert!(
        screen_row(&h, y2).contains("CDEFGHIJKLMN"),
        "cancelling restores the covered row's band"
    );
}

#[test]
fn confirming_a_multi_row_merge_edit_restores_cross_row_allocation() {
    // A1:A3 錨點 "top"、W 開：L = 1、B = 3，區塊不高，覆蓋列空白。編輯成
    // 34 字（L = 3）並確認：不重新載入就恢復跨列分配，三列各拿一條列帶。
    let text = "0123456789ABCDEFGHIJKLMNOPQRSTUV";
    let path = write_merge_fixture("confirm_resume.xlsx", &[(0, 0, 2, 0, "top")], &[]);
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);

    h.press(KeyCode::Char('W'));
    h.render();
    assert_eq!(
        cell_symbol(&h, "A", "2"),
        " ",
        "a short anchor leaves the first covered row blank"
    );
    assert_eq!(
        cell_symbol(&h, "A", "3"),
        " ",
        "a short anchor leaves the second covered row blank"
    );

    h.place_cursor(0, 0);
    h.press(KeyCode::Char('i'));
    h.press(KeyCode::Home);
    for _ in 0..3 {
        h.press(KeyCode::Delete);
    }
    h.paste(text);
    h.render();
    // 編輯中的顯示由編輯窗格負責（ADR-0058）：文字折在錨點列自己的列高裡，
    // 覆蓋列照舊空白——跨列分配仍然暫停，只是編輯中的那一份現在完整可見。
    assert!(
        h.buffer_text().contains("CDEFGHIJKLMN"),
        "the wrapped buffer is visible while editing"
    );
    assert_eq!(
        cell_symbol(&h, "A", "2"),
        "C",
        "the pane continues on the first covered row"
    );

    h.press(KeyCode::Enter);
    assert_eq!(h.state.mode(), crate::vim::Mode::Normal);
    assert_eq!(h.state.cell_text(0, 0), text, "the edit is committed");
    h.render();

    let y1 = screen_cell(&h, "A", "1").1;
    let y2 = screen_cell(&h, "A", "2").1;
    let y3 = screen_cell(&h, "A", "3").1;
    assert_eq!(y2, y1 + 1, "confirming resumes cross-row display");
    assert_eq!(
        y3,
        y2 + 1,
        "the third band line lands on the second covered row"
    );
    assert!(
        screen_row(&h, y2).contains("CDEFGHIJKLMN"),
        "the first covered row shows its band without a reload"
    );
    assert!(
        screen_row(&h, y3).contains("OPQRSTUV"),
        "the second covered row shows the tail without a reload"
    );
}

#[test]
fn editing_an_anchor_keeps_a_neighbour_hard_break_on_a_covered_row() {
    // A1:A3 錨點三行、B2 = "x\ny"、W 關。編輯錨點時區塊暫停（不成長、不切
    // 帶），但覆蓋列不是空白資料：B2 的格內換行照普通單列規則把第 2 列撐成
    // 兩行——非折行的列文字不得含硬換行（RowDisplay 的不變式）。
    let path = write_merge_fixture(
        "edit_pause_hard_break.xlsx",
        &[(0, 0, 2, 0, "top\nmiddle\ntail")],
        &[(1, 1, "x\ny")],
    );
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);

    h.place_cursor(0, 0);
    h.press(KeyCode::Char('i'));
    h.render();

    let y1 = screen_cell(&h, "A", "1").1;
    let y2 = screen_cell(&h, "A", "2").1;
    let y3 = screen_cell(&h, "A", "3").1;
    assert_eq!(y2, y1 + 3, "the anchor row shows the three buffer lines");
    assert_eq!(y3, y2 + 2, "B2's hard break still grows the covered row");
    let (bx, _) = screen_cell(&h, "B", "2");
    let buf = h.terminal.backend().buffer();
    assert_eq!(buf[(bx, y2)].symbol(), "x", "B2's first hard line stays");
    assert_eq!(
        buf[(bx, y2 + 1)].symbol(),
        "y",
        "B2's second hard line stays"
    );
    assert_eq!(
        cell_symbol(&h, "A", "2"),
        " ",
        "the first covered cell carries no anchor-text band"
    );
    assert_eq!(
        cell_symbol(&h, "A", "3"),
        " ",
        "the second covered cell carries no anchor-text band"
    );
}

#[test]
fn editing_an_anchor_keeps_a_neighbour_wrapped_cell_on_a_covered_row() {
    // A1:A3 錨點三行、B2 = 20 字、W 開。編輯錨點時區塊暫停，但覆蓋列仍照
    // W 開的普通單列規則折行：B2 的兩行不能因為暫停而消失。
    let neighbour = "0123456789ABCDEFGHIJ";
    let path = write_merge_fixture(
        "edit_pause_neighbour_wrap.xlsx",
        &[(0, 0, 2, 0, "top\nmiddle\ntail")],
        &[(1, 1, neighbour)],
    );
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);

    h.press(KeyCode::Char('W'));
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('i'));
    h.render();

    let y1 = screen_cell(&h, "A", "1").1;
    let y2 = screen_cell(&h, "A", "2").1;
    let y3 = screen_cell(&h, "A", "3").1;
    assert_eq!(y2, y1 + 3, "the anchor row shows the three buffer lines");
    assert_eq!(
        y3,
        y2 + 2,
        "W still wraps B2 into two lines on the covered row"
    );
    assert!(
        screen_row(&h, y2).contains("0123456789AB"),
        "B2's first wrapped line stays"
    );
    assert!(
        screen_row(&h, y2 + 1).contains("CDEFGHIJ"),
        "B2's second wrapped line stays"
    );
    assert_eq!(
        cell_symbol(&h, "A", "2"),
        " ",
        "the first covered cell carries no anchor-text band"
    );
    assert_eq!(
        cell_symbol(&h, "A", "3"),
        " ",
        "the second covered cell carries no anchor-text band"
    );
}

#[test]
fn empty_multi_row_anchor_stays_blank_and_does_not_grow() {
    // 空錨點的 A1:B3、W 開：觸發跨列但 L = 1、B = 3 → 不長高，各列區塊欄
    // 都是空白。
    let path = write_merge_fixture("empty_multirow.xlsx", &[(0, 0, 2, 1, "")], &[]);
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);
    h.press(KeyCode::Char('W'));
    h.render();

    let y1 = screen_cell(&h, "A", "1").1;
    let y2 = screen_cell(&h, "A", "2").1;
    let y3 = screen_cell(&h, "A", "3").1;
    assert_eq!(y2, y1 + 1, "an empty anchor does not grow the block");
    assert_eq!(y3, y2 + 1);
    for (column, row) in [("A", "1"), ("B", "1"), ("A", "2"), ("B", "2"), ("A", "3")] {
        assert_eq!(
            cell_symbol(&h, column, row),
            " ",
            "{column}{row} must stay blank"
        );
    }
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
    // #171：露出的選取矩形永遠是完整區域（B1 所屬的 A1:C1）。
    assert_eq!(h.state.selection_footprint().bounds(), (0, 0, 1, 2));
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
fn visual_selection_footprint_paints_chained_regions_and_names_the_same_rect() {
    // 錨點 A1、游標 B2；合併 B2:C3 與 A3:A4 鏈式相接，足跡是 A1:C4。這是審查
    // #2 的案例：畫面、狀態列與 `y` 必須是同一個矩形（#187）。
    let path = write_merge_fixture(
        "chain_footprint.xlsx",
        &[(1, 1, 2, 2, "mid"), (2, 0, 3, 0, "tail")],
        &[(0, 2, "c1")],
    );
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('v'));
    // 單格 Visual 也走同一條格式化：`A1`，不是舊的 `A1:A1`（#187）。
    h.render();
    let status = status_text(&h);
    assert!(
        status.contains("[V]") && status.contains("Sheet1!A1"),
        "a one-cell Visual selection names the cell:\n{status}"
    );
    assert!(
        !status.contains("A1:A1"),
        "the old `A1:A1` form is gone:\n{status}"
    );
    h.press(KeyCode::Char('l'));
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.cursor(), (1, 1), "the cursor stops at B2's anchor");
    assert_eq!(
        h.state.selection_footprint().bounds(),
        (0, 0, 3, 2),
        "the footprint closes over both chained regions"
    );
    h.render();

    // 足跡的每一格都是選取色；游標所在的 B2:C3 整區是游標色。
    for (column, row) in [
        ("A", "1"),
        ("B", "1"),
        ("C", "1"),
        ("A", "2"),
        ("A", "3"),
        ("A", "4"),
        ("B", "4"),
        ("C", "4"),
    ] {
        assert_eq!(
            bg(&h, column, row),
            ratatui::style::Color::Yellow,
            "{column}{row} is inside the footprint"
        );
    }
    for (column, row) in [("B", "2"), ("C", "2"), ("B", "3"), ("C", "3")] {
        assert_eq!(
            bg(&h, column, row),
            ratatui::style::Color::Blue,
            "{column}{row} keeps the cursor style"
        );
    }
    let status = status_text(&h);
    assert!(
        status.contains("Sheet1!A1:C4"),
        "status names the same footprint:\n{status}"
    );

    // `y` 複製同一個矩形（4 列 × 3 欄），包含只被邊界框圈到的 C1。
    h.press(KeyCode::Char('y'));
    h.render();
    assert_eq!(
        h.state.status(),
        Some("已複製 4x3（不含合併）"),
        "yank reports the footprint's exact shape"
    );

    // 貼到 D1 證明 C1 真的在剪貼簿裡：C1 的偏移 (0, 2) 落在 F1。
    h.place_cursor(0, 3);
    h.press(KeyCode::Char('p'));
    assert_eq!(
        h.state.cell_text(0, 5),
        "c1",
        "the bounding-box-only C1 travels in the clipboard"
    );
}

#[test]
fn footprint_cells_block_spill_from_a_selected_cell() {
    // US6：塗成選取色的格不再被當成空白借欄。B1 的文字比欄寬長，C1 是鏈式
    // 擴張才進足跡、不屬於任何合併區域的空格：收成足跡之前 C1 會承接 B1 的
    // 溢出，現在 C1 是 active，溢出必須停在 B 欄（#187）。
    let path = write_merge_fixture(
        "footprint_spill.xlsx",
        &[(1, 1, 2, 2, "mid"), (2, 0, 3, 0, "tail")],
        &[(0, 1, "spill-into-c1")],
    );
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('l'));
    h.press(KeyCode::Char('j'));
    assert_eq!(
        h.state.selection_footprint().bounds(),
        (0, 0, 3, 2),
        "the footprint covers the gap cell C1"
    );
    h.render();

    let screen = h.buffer_text();
    assert!(
        screen.contains("spill-into"),
        "the selected source still renders its head:\n{screen}"
    );
    assert_eq!(
        cell_symbol(&h, "C", "1"),
        " ",
        "a footprint-only cell must not receive the spill:\n{screen}"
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

// ---- 導覽：游標只停錨點，相對移動跳過整區（#171） ----

#[test]
fn hjkl_and_arrows_snap_to_the_anchor_and_skip_the_whole_region() {
    // A2:C3 合併（2 列 × 3 欄）：從上方 j 進入覆蓋列要吸附錨點 A2；從錨點
    // 往右／下要整區算一步；從右側／下方回來要落到錨點（ADR-0038 §5）。
    let path = write_merge_fixture("nav_snap.xlsx", &[(1, 0, 2, 2, "M")], &[]);
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);

    // 先到 B1，再往下踩進覆蓋的 B2：吸附錨點 A2。
    h.press(KeyCode::Char('l'));
    h.press(KeyCode::Char('j'));
    assert_eq!(
        h.state.cursor(),
        (1, 0),
        "j into a covered cell must land on the anchor"
    );
    h.press(KeyCode::Char('l'));
    assert_eq!(
        h.state.cursor(),
        (1, 3),
        "l out of the anchor must skip the whole region"
    );
    h.press(KeyCode::Char('h'));
    assert_eq!(
        h.state.cursor(),
        (1, 0),
        "h from the far side must land on the anchor"
    );

    // 方向鍵走同一條相對移動路徑。
    h.press(KeyCode::Right);
    assert_eq!(h.state.cursor(), (1, 3), "Right skips the region");
    h.press(KeyCode::Left);
    assert_eq!(h.state.cursor(), (1, 0), "Left lands on the anchor");
    h.press(KeyCode::Down);
    assert_eq!(
        h.state.cursor(),
        (3, 0),
        "Down out of the anchor skips the region rows"
    );
    h.press(KeyCode::Up);
    assert_eq!(
        h.state.cursor(),
        (1, 0),
        "Up from below lands on the anchor"
    );
}

#[test]
fn counts_take_region_aware_steps_and_never_end_on_a_covered_cell() {
    // A1:C2 合併。一步＝一個區域感知的位置：整區算一步、不落覆蓋格。
    let path = write_merge_fixture("nav_count.xlsx", &[(0, 0, 1, 2, "M")], &[]);
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);

    // 3l：第一步跳出整區到 D1，之後逐步 E1、F1（不是 A1+3=D1）。
    press_digits(&mut h, "3");
    h.press(KeyCode::Char('l'));
    assert_eq!(
        h.state.cursor(),
        (0, 5),
        "each counted step is one region-aware step"
    );
    // 3h：F1→E1→D1，第三步踩到覆蓋的 C1 時吸附錨點 A1。
    press_digits(&mut h, "3");
    h.press(KeyCode::Char('h'));
    assert_eq!(
        h.state.cursor(),
        (0, 0),
        "a counted left step onto a covered cell snaps to the anchor"
    );
    // 3j：A1→A3（跳過整區）→A4→A5。
    press_digits(&mut h, "3");
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.cursor(), (4, 0), "3j skips the region then steps");
    // 4k：A5→A4→A3→覆蓋的 A2 吸附 A1；第四步在頂端夾取。
    press_digits(&mut h, "4");
    h.press(KeyCode::Char('k'));
    assert_eq!(
        h.state.cursor(),
        (0, 0),
        "a count never ends on a covered cell"
    );
    // 方向鍵共用同一個 Move 指令與 count 語意。
    press_digits(&mut h, "3");
    h.press(KeyCode::Right);
    assert_eq!(
        h.state.cursor(),
        (0, 5),
        "counted arrows take the same region-aware steps"
    );
}

#[test]
fn load_lands_on_the_anchor_and_exposes_the_whole_region() {
    // 載入一律從 A1 起；A1 是錨點，露出的選取直接是完整區域（#171）。
    let path = write_merge_fixture("load_snap.xlsx", &[(0, 0, 2, 2, "M")], &[]);
    let h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);

    assert_eq!(h.state.cursor(), (0, 0), "load starts on the region anchor");
    assert_eq!(
        h.state.selection_footprint().bounds(),
        (0, 0, 2, 2),
        "the exposed selection after load is the whole region"
    );
}

#[test]
fn half_page_targets_snap_to_the_anchor() {
    // 步長取可見行的半頁；把合併放在 Ctrl-D／Ctrl-U 的落點列上。
    let mut probe = Harness::new(80, 20);
    probe.render();
    let half = (probe.state.viewport().lines / 2).max(1);
    assert!(half >= 2, "the 80×20 harness pins a usable half page");
    let merge_top = half - 1;
    let merge_bottom = half + 1;
    let content_row = 2 * half + 1;
    let path = write_merge_fixture(
        "half_page.xlsx",
        &[(merge_top as u32, 0, merge_bottom as u32, 1, "")],
        &[(content_row as u32, 0, "end")],
    );
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);
    h.render();

    h.press_with_mods(KeyCode::Char('d'), KeyModifiers::CONTROL);
    assert_eq!(
        h.state.cursor(),
        (merge_top, 0),
        "Ctrl-D target row is covered, so it lands on the anchor"
    );
    h.press(KeyCode::Char('G'));
    assert_eq!(h.state.cursor(), (content_row, 0), "G reaches the content");
    h.press_with_mods(KeyCode::Char('u'), KeyModifiers::CONTROL);
    assert_eq!(
        h.state.cursor(),
        (merge_top, 0),
        "Ctrl-U target row is covered, so it lands on the anchor"
    );
}

#[test]
fn big_g_gg_and_dollar_snap_to_the_anchor_when_the_jump_target_is_covered() {
    // 兩個橫向合併；B5 的內容讓游標能停在 B 欄再 gg 回覆蓋的 B1。
    let path = write_merge_fixture(
        "jump_snap.xlsx",
        &[(0, 0, 0, 2, "Title"), (2, 0, 2, 2, "Lower")],
        &[(4, 1, "x")],
    );
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);

    h.press(KeyCode::Char('G'));
    assert_eq!(h.state.cursor(), (4, 0), "G reaches the last used row");
    h.press(KeyCode::Char('l'));
    assert_eq!(h.state.cursor(), (4, 1), "B5 has real content");
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('g'));
    assert_eq!(
        h.state.cursor(),
        (0, 0),
        "gg targets covered B1 and snaps to the region anchor"
    );

    h.press(KeyCode::Char('j'));
    h.press(KeyCode::Char('j'));
    assert_eq!(
        h.state.cursor(),
        (2, 0),
        "two steps reach the lower region's anchor"
    );
    h.press(KeyCode::Char('$'));
    assert_eq!(
        h.state.cursor(),
        (2, 0),
        "$ targets covered C3 and snaps to the region anchor"
    );
    h.press(KeyCode::Char('0'));
    assert_eq!(h.state.cursor(), (2, 0), "0 keeps the anchor");
}

#[test]
fn word_motion_targets_snap_to_the_anchor() {
    // B1:D1 是空錨點合併：`w` 找不到下一個詞時落點是最後使用欄 D1（覆蓋格）。
    let path = write_merge_fixture("word_snap.xlsx", &[(0, 1, 0, 3, "")], &[(0, 0, "start")]);
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);

    h.press(KeyCode::Char('w'));
    assert_eq!(
        h.state.cursor(),
        (0, 1),
        "w must snap a covered fallback target to the region anchor"
    );
    h.press(KeyCode::Char('b'));
    assert_eq!(
        h.state.cursor(),
        (0, 0),
        "b still returns to the word start"
    );
}

// ---- Visual 選取擴張到完整區域（#171） ----

#[test]
fn visual_selection_expands_to_whole_regions() {
    // 原始選取 A1:B2 只碰到 B2:D2 的錨點；露出的矩形要擴張到整區。
    let path = write_merge_fixture("visual_expand.xlsx", &[(1, 1, 1, 3, "wide")], &[]);
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);

    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('j'));
    h.press(KeyCode::Char('l'));
    assert_eq!(h.state.cursor(), (1, 1), "B2 is the region anchor");
    assert_eq!(
        h.state.selection_footprint().bounds(),
        (0, 0, 1, 3),
        "the exposed selection grows to the whole merged region"
    );
}

#[test]
fn visual_expansion_repeats_until_no_new_region_intersects() {
    // B2:C3 與 A3:A4 不重疊但相鄰；第一次擴張後的邊界框才碰到 A3:A4，
    // 因此要不斷取聯集直到穩定（單次掃描會留下 A3:A4 的切片）。
    let path = write_merge_fixture(
        "visual_chain.xlsx",
        &[(1, 1, 2, 2, "block"), (2, 0, 3, 0, "tail")],
        &[],
    );
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);

    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('j'));
    h.press(KeyCode::Char('l'));
    assert_eq!(h.state.cursor(), (1, 1), "B2 is the first region anchor");
    assert_eq!(
        h.state.selection_footprint().bounds(),
        (0, 0, 3, 2),
        "expansion must iterate to a stable union of every touched region"
    );
}

// ---- 滑鼠、換表、undo／redo 的吸附（#171） ----

#[test]
fn mouse_click_on_a_covered_cell_selects_the_anchor() {
    // A1:C2 合併：點覆蓋格 C2 等於點錨點 A1；點真正的鄰格仍命中該格。
    let path = write_merge_fixture("mouse_click_snap.xlsx", &[(0, 0, 1, 2, "M")], &[]);
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);
    h.render();

    let (x, y) = screen_cell(&h, "C", "2");
    left_click(&mut h, x, y);
    assert_eq!(
        h.state.cursor(),
        (0, 0),
        "clicking a covered cell selects the anchor"
    );
    assert_eq!(h.state.mode(), crate::vim::Mode::Normal);
    // 沒有 Drag 的點擊放開仍是 Normal（維持既有語意）。
    left_up(&mut h, x, y);
    assert_eq!(h.state.mode(), crate::vim::Mode::Normal);
    h.render();
    let status = status_text(&h);
    assert!(
        status.contains("Sheet1!A1:C2"),
        "status keeps showing the whole merged range:\n{status}"
    );

    // 命中仍以指標所在欄為準：D2 不屬於合併。
    let (x, y) = screen_cell(&h, "D", "2");
    left_click(&mut h, x, y);
    assert_eq!(h.state.cursor(), (1, 3), "hit testing stays cell-accurate");
}

#[test]
fn mouse_drag_snaps_selection_to_whole_regions() {
    // 從覆蓋格按下、在區域內拖曳：游標留在錨點，選取露出完整區域；
    // 放開時區域不是「單格」，不得收合成單格選取。
    let path = write_merge_fixture("mouse_drag_snap.xlsx", &[(0, 0, 1, 2, "M")], &[]);
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);
    h.render();

    let (bx, by) = screen_cell(&h, "B", "1");
    let (cx, cy) = screen_cell(&h, "C", "2");
    left_click(&mut h, bx, by);
    assert_eq!(h.state.cursor(), (0, 0), "press on B1 selects the anchor");
    left_drag(&mut h, cx, cy);
    assert_eq!(h.state.mode(), crate::vim::Mode::Visual);
    assert_eq!(h.state.cursor(), (0, 0), "drag inside the region keeps A1");
    assert_eq!(h.state.selection().anchor, Some((0, 0)));
    assert_eq!(
        h.state.selection_footprint().bounds(),
        (0, 0, 1, 2),
        "the exposed selection is the whole merged region"
    );
    left_up(&mut h, cx, cy);
    assert_eq!(
        h.state.mode(),
        crate::vim::Mode::Visual,
        "a region-sized selection must not collapse to a single cell"
    );
    assert_eq!(h.state.selection_footprint().bounds(), (0, 0, 1, 2));

    // 再拖到區域外：端點落在指標格，矩形仍完整包含合併區域。
    let (ex, ey) = screen_cell(&h, "E", "4");
    left_drag(&mut h, ex, ey);
    assert_eq!(h.state.cursor(), (3, 4));
    assert_eq!(h.state.selection_footprint().bounds(), (0, 0, 3, 4));
    left_up(&mut h, ex, ey);
    assert_eq!(h.state.mode(), crate::vim::Mode::Visual);
}

#[test]
fn undo_and_redo_snap_a_covered_restored_cursor_to_the_anchor() {
    // 快照可能帶著覆蓋格游標（合併建立／還原的交界）；undo／redo 還原後
    // 必須落回錨點。用欄寬提交製造一筆快照，place_cursor 鋪排到 B1。
    let path = write_merge_fixture("undo_snap.xlsx", &[(0, 0, 0, 2, "Title")], &[]);
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);
    let width = h.state.col_width(1);

    h.place_cursor(0, 1);
    h.press(KeyCode::Char('>'));
    assert!(h.state.col_width(1) > width, "the width commit landed");
    assert_eq!(h.state.undo_depth(), 1);

    h.press(KeyCode::Char('u'));
    assert_eq!(
        h.state.cursor(),
        (0, 0),
        "undo restores the file but snaps the cursor to the anchor"
    );
    assert_eq!(h.state.col_width(1), width);

    h.press_with_mods(KeyCode::Char('r'), KeyModifiers::CONTROL);
    assert_eq!(
        h.state.cursor(),
        (0, 0),
        "redo snaps the restored cursor to the anchor too"
    );
    assert!(h.state.col_width(1) > width);
}

#[test]
fn switching_sheets_snaps_a_covered_cursor_to_the_anchor() {
    // Sheet1 的 B1 是普通格；Sheet2 的同一格被 A1:C1 合併覆蓋，換表要吸附。
    let path = write_merge_workbook(
        "switch_snap.xlsx",
        &[("Sheet1", &[], &[]), ("Sheet2", &[(0, 0, 0, 2, "M")], &[])],
    );
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);

    h.press(KeyCode::Char('l'));
    assert_eq!(h.state.cursor(), (0, 1), "Sheet1 B1 is a plain cell");
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('t'));
    assert_eq!(h.state.active_sheet(), 1);
    assert_eq!(
        h.state.cursor(),
        (0, 0),
        "switching to a sheet whose merge covers the cell snaps to its anchor"
    );
    h.render();
    let status = status_text(&h);
    assert!(
        status.contains("Sheet2!A1:C1"),
        "status shows the full range on the new sheet:\n{status}"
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
        // #171：游標只能停錨點；以 `place_cursor` 鋪排的覆蓋格落點在失敗
        // 還原後吸附到錨點（這些 fixture 的錨點都是 A1）。結構拒絕本身不變。
        assert_eq!(
            h.state.cursor(),
            (0, 0),
            "{}: a restored covered cursor snaps to the anchor",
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
    write_merge_workbook(name, &[(first.0, first.1, &[]), (second.0, second.1, &[])])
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

// ---- 建立與取消合併：:merge／:unmerge／M／.／存檔重開（#170） ----

#[test]
fn visual_m_merges_selection_clears_other_cells_and_undoes_as_one_step() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "title");
    put_cell(&mut h, 0, 1, "b");
    put_cell(&mut h, 0, 2, "c");

    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('l'));
    h.press(KeyCode::Char('l'));
    h.press(KeyCode::Char('M'));

    assert_eq!(
        h.state.status(),
        Some("合併 A1:C1；清除 2 格內容"),
        "the status discloses the range and how many cells were cleared"
    );
    assert_eq!(h.state.cursor(), (0, 0), "the cursor lands on the anchor");
    assert_eq!(h.state.mode(), Mode::Normal, "merge exits Visual");
    assert_eq!(h.state.selection().anchor, None);
    assert_eq!(h.state.undo_depth(), 1, "one commit, one undo entry");
    assert_eq!(h.state.last_undo_label(), Some("合併"));
    assert!(h.state.is_dirty(), "a merge is file content");
    assert_eq!(
        h.state.workbook_snapshot().sheets[0].merges(),
        &[MergeRect::new(0, 0, 0, 2)]
    );
    assert_eq!(h.state.cell_text(0, 0), "title", "the anchor keeps content");
    assert_eq!(h.state.cell_text(0, 1), "");
    assert_eq!(h.state.cell_text(0, 2), "");

    // 一筆 undo 還原全部清除的內容與區域。
    h.press(KeyCode::Char('u'));
    assert!(
        h.state.workbook_snapshot().sheets[0].merges().is_empty(),
        "undo removes the region"
    );
    assert_eq!(h.state.cell_text(0, 1), "b");
    assert_eq!(h.state.cell_text(0, 2), "c");
    assert_eq!(
        h.state.cursor(),
        (0, 2),
        "undo restores the pre-merge cursor"
    );

    // 重做把合併與清除一起帶回來。
    h.press_with_mods(KeyCode::Char('r'), KeyModifiers::CONTROL);
    assert_eq!(
        h.state.workbook_snapshot().sheets[0].merges(),
        &[MergeRect::new(0, 0, 0, 2)]
    );
    assert_eq!(h.state.cell_text(0, 1), "");
}

#[test]
fn single_cell_and_identical_region_merges_are_silent_noops() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "title");
    put_cell(&mut h, 0, 1, "b");
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('l'));
    h.press(KeyCode::Char('M'));
    assert_eq!(h.state.undo_depth(), 1);
    let merged = h.state.workbook_snapshot();
    let status = h.state.status().map(str::to_string);

    // Visual 單格（未合併的格）：no-op，不寫狀態、不推歷史。
    h.place_cursor(5, 5);
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('M'));
    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(h.state.status().map(str::to_string), status);
    assert_eq!(h.state.workbook_snapshot(), merged);
    assert!(h.state.is_visual(), "a no-op keeps the selection");
    h.press(KeyCode::Char('q'));

    // 選取已合併的格：selection_footprint 擴張成同一區域，no-op。
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('M'));
    assert_eq!(h.state.undo_depth(), 1, "identical region adds no history");
    assert_eq!(h.state.status().map(str::to_string), status);
    assert_eq!(h.state.workbook_snapshot(), merged);
    assert!(h.state.is_visual());
}

#[test]
fn visual_colon_merge_merges_and_normal_colon_merge_is_refused() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "title");
    put_cell(&mut h, 0, 1, "b");

    h.place_cursor(0, 0);
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('l'));
    assert!(!type_cmd(&mut h, "merge"));
    assert_eq!(
        h.state.status(),
        Some("合併 A1:B1；清除 1 格內容"),
        "Visual :merge uses the selection captured at :"
    );
    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(
        h.state.workbook_snapshot().sheets[0].merges(),
        &[MergeRect::new(0, 0, 0, 1)]
    );

    // 命令列的合併也進重播暫存器：`.` 以同一選取尺寸在當前格重播。
    h.place_cursor(1, 0);
    h.press(KeyCode::Char('.'));
    assert_eq!(
        h.state.status(),
        Some("合併 A2:B2"),
        "a Visual :merge is replayable with ."
    );
    assert_eq!(h.state.undo_depth(), 2);
    h.press(KeyCode::Char('u'));
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.undo_depth(), 0);
    assert_eq!(h.state.cursor(), (0, 1), "undo restores the Visual cursor");

    // Normal `:merge` 需要多格選取：拒絕、不寫入、不入歷史。
    assert!(!type_cmd(&mut h, "merge"));
    assert_eq!(h.state.status(), Some("選取單格不能合併"));
    assert_eq!(h.state.undo_depth(), 0, "the refusal records no history");
    assert!(
        h.state.workbook_snapshot().sheets[0].merges().is_empty(),
        "the refusal writes nothing"
    );

    // 參數不是這個命令的形狀。
    assert!(!type_cmd(&mut h, "merge now"));
    assert_eq!(h.state.status(), Some("用法：:merge（無參數）"));
    assert_eq!(h.state.undo_depth(), 0);
}

#[test]
fn normal_m_unmerges_and_visual_colon_unmerge_removes_intersecting_regions() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "A");
    put_cell(&mut h, 0, 2, "C");
    // A1:B1 與 C1:D1 兩個合併（皆由 Visual M 建立）。
    for left in [0u16, 2] {
        h.place_cursor(0, left.into());
        h.press(KeyCode::Char('v'));
        h.press(KeyCode::Char('l'));
        h.press(KeyCode::Char('M'));
    }
    assert_eq!(
        h.state.workbook_snapshot().sheets[0].merges(),
        &[MergeRect::new(0, 0, 0, 1), MergeRect::new(0, 2, 0, 3)]
    );

    // Normal `M` 取消所在區域：只拆版面，錨點內容留著。
    h.place_cursor(0, 1);
    h.press(KeyCode::Char('M'));
    assert_eq!(h.state.status(), Some("取消合併 A1:B1"));
    assert_eq!(h.state.cursor(), (0, 0), "the cursor lands on the anchor");
    assert_eq!(
        h.state.workbook_snapshot().sheets[0].merges(),
        &[MergeRect::new(0, 2, 0, 3)],
        "only the cursor's region is removed"
    );
    assert_eq!(
        h.state.cell_text(0, 0),
        "A",
        "unmerge keeps the anchor value"
    );

    // undo 把區域帶回來，內容本來就沒動。
    h.press(KeyCode::Char('u'));
    assert_eq!(
        h.state.workbook_snapshot().sheets[0].merges(),
        &[MergeRect::new(0, 0, 0, 1), MergeRect::new(0, 2, 0, 3)]
    );
    assert_eq!(h.state.cell_text(0, 0), "A");

    // Visual `:unmerge` 移除選取內所有相交區域。
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('v'));
    for _ in 0..3 {
        h.press(KeyCode::Char('l'));
    }
    assert!(!type_cmd(&mut h, "unmerge"));
    assert_eq!(h.state.status(), Some("取消合併 A1:B1、C1:D1"));
    assert!(
        h.state.workbook_snapshot().sheets[0].merges().is_empty(),
        "every intersecting region is removed"
    );
    assert_eq!(h.state.cell_text(0, 0), "A");
    assert_eq!(h.state.cell_text(0, 2), "C");
    assert_eq!(
        h.state.cursor(),
        (0, 0),
        "the cursor lands on the first anchor"
    );
    assert_eq!(h.state.mode(), Mode::Normal);

    // 沒有合併時只揭露，不寫入、不入歷史。
    let depth = h.state.undo_depth();
    h.place_cursor(5, 5);
    h.press(KeyCode::Char('M'));
    assert_eq!(h.state.status(), Some("此格沒有合併"));
    assert_eq!(h.state.undo_depth(), depth);
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('l'));
    assert!(!type_cmd(&mut h, "unmerge"));
    assert_eq!(h.state.status(), Some("此範圍沒有合併"));
    assert_eq!(h.state.undo_depth(), depth);
}

#[test]
fn m_requires_vim_and_count_prefix_is_ignored() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "A");
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('l'));
    h.press(KeyCode::Char('M'));
    assert_eq!(h.state.undo_depth(), 1);

    // Vim 關閉：`M` 不翻譯（合併保留）；`:unmerge` 命令不受影響。
    assert!(!type_cmd(&mut h, "set vim off"));
    h.place_cursor(0, 1);
    h.press(KeyCode::Char('M'));
    assert_eq!(
        h.state.workbook_snapshot().sheets[0].merges(),
        &[MergeRect::new(0, 0, 0, 1)],
        "M needs Vim on"
    );
    assert_eq!(h.state.undo_depth(), 1);
    assert!(!type_cmd(&mut h, "unmerge"));
    assert_eq!(h.state.status(), Some("取消合併 A1:B1"));
    assert_eq!(h.state.undo_depth(), 2);

    // count 前綴丟棄：`3M` 與 `M` 相同（一次取消、一筆歷史）。
    assert!(!type_cmd(&mut h, "set vim on"));
    h.state.undo();
    assert_eq!(h.state.undo_depth(), 1);
    h.place_cursor(0, 0);
    press_digits(&mut h, "3");
    h.press(KeyCode::Char('M'));
    assert_eq!(h.state.status(), Some("取消合併 A1:B1"));
    assert_eq!(h.state.undo_depth(), 2, "one unmerge, not three");
}

#[test]
fn dot_replays_merge_and_unmerge_at_the_current_cell() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "a");
    put_cell(&mut h, 0, 1, "b");
    put_cell(&mut h, 1, 0, "a2");
    put_cell(&mut h, 1, 1, "b2");

    // 記住 1x2 的選取尺寸。
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('l'));
    h.press(KeyCode::Char('M'));
    assert_eq!(h.state.status(), Some("合併 A1:B1；清除 1 格內容"));

    // `.` 在當前格重播同一尺寸，重新清除與計數。
    h.place_cursor(1, 0);
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.status(), Some("合併 A2:B2；清除 1 格內容"));
    assert_eq!(h.state.cursor(), (1, 0));
    assert_eq!(h.state.cell_text(1, 0), "a2");
    assert_eq!(h.state.cell_text(1, 1), "");
    assert_eq!(h.state.undo_depth(), 2);

    // 同一格再 `.`：與既有區域相同，no-op 不推歷史。
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.undo_depth(), 2, "an identical replay is a no-op");

    // 再往下一列：空格，狀態不再帶清除句。
    h.press(KeyCode::Char('j'));
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.status(), Some("合併 A3:B3"));
    assert_eq!(h.state.undo_depth(), 3);
    assert_eq!(
        h.state.workbook_snapshot().sheets[0].merges(),
        &[
            MergeRect::new(0, 0, 0, 1),
            MergeRect::new(1, 0, 1, 1),
            MergeRect::new(2, 0, 2, 1),
        ]
    );

    // 取消合併也可重播：先拆 A3:B3，再到 A1 用 `.` 拆同一尺寸的區域。
    h.press(KeyCode::Char('M'));
    assert_eq!(h.state.status(), Some("取消合併 A3:B3"));
    assert_eq!(h.state.undo_depth(), 4);
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.status(), Some("取消合併 A1:B1"));
    assert_eq!(h.state.undo_depth(), 5);
    assert_eq!(
        h.state.workbook_snapshot().sheets[0].merges(),
        &[MergeRect::new(1, 0, 1, 1)],
        "the replay removes the same-size region at the current cell"
    );

    // 區域空著的格重播取消合併：no-op，不推歷史。
    h.place_cursor(5, 5);
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.status(), Some("此格沒有合併"));
    assert_eq!(h.state.undo_depth(), 5, "a region-free replay is a no-op");
}

#[test]
fn authored_merge_survives_save_and_reopen_and_unmerge_leaves_merge_cells() {
    let path = tmp_path("170_save_reopen.xlsx");
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "title");
    put_cell(&mut h, 0, 1, "b");
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('l'));
    h.press(KeyCode::Char('M'));
    h.stage_save_target(path.clone());
    assert!(
        !type_cmd(&mut h, "w"),
        "a new document saves without warning"
    );
    assert!(path.exists(), ":w must write the file");
    assert!(!h.state.is_dirty());
    let xml = sheet_xml(&path);
    assert!(
        xml.contains(r#"<mergeCell ref="A1:B1"/>"#),
        "the saved xlsx carries the merge: {xml}"
    );

    // 重開：合併與錨點值都在，Normal 狀態列顯示完整範圍。
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));
    assert_eq!(
        h.state.workbook_snapshot().sheets[0].merges(),
        vec![MergeRect::new(0, 0, 0, 1)]
    );
    assert_eq!(h.state.cell_text(0, 0), "title");
    h.place_cursor(0, 0);
    h.render();
    let status = status_text(&h);
    assert!(
        status.contains("Sheet1!A1:B1"),
        "reopened Normal status shows the full range:\n{status}"
    );

    // 取消合併後再存：`<mergeCells>` 消失。
    assert!(!type_cmd(&mut h, "unmerge"));
    assert!(h.state.workbook_snapshot().sheets[0].merges().is_empty());
    type_cmd_warns_source_disclosure(&mut h, "w");
    assert!(!type_cmd(&mut h, "w"));
    let xml = sheet_xml(&path);
    assert!(
        !xml.contains("<mergeCell"),
        "the unmerged save has no mergeCells: {xml}"
    );
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));
    assert!(
        h.state.workbook_snapshot().sheets[0].merges().is_empty(),
        "reopening the unmerged save has no region"
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn over_cap_merge_is_refused_before_the_commit_and_writes_nothing() {
    let mut h = Harness::new(80, 20);
    // 10 列 × 10,000 欄 = 100,000 格，剛好打滿全簿上限。
    h.press(KeyCode::Char('v'));
    press_digits(&mut h, "9999");
    h.press(KeyCode::Char('l'));
    press_digits(&mut h, "9");
    h.press(KeyCode::Char('j'));
    h.press(KeyCode::Char('M'));
    assert_eq!(h.state.undo_depth(), 1, "the boundary merge is accepted");
    let before = h.state.workbook_snapshot();

    // 再選 1×1,001 格：總面積 101,001 超過上限，commit 之前拒絕。
    h.place_cursor(10, 0);
    h.press(KeyCode::Char('v'));
    press_digits(&mut h, "1000");
    h.press(KeyCode::Char('l'));
    h.press(KeyCode::Char('M'));

    assert_eq!(
        h.state.status(),
        Some("合併後總面積 101001 格超過上限 100000 格"),
        "the refusal discloses the reason"
    );
    assert_eq!(h.state.undo_depth(), 1, "no undo entry for a refused merge");
    assert_eq!(
        h.state.workbook_snapshot(),
        before,
        "the refused merge leaves the workbook untouched"
    );
}

#[test]
fn help_directory_and_colon_help_list_the_merge_actions() {
    // #170／#199：`M`（Normal/Visual 共用）與 `:merge`／`:unmerge` 都在
    // 目錄；`M` 一列帶出兩個命令，`:help` 開同一個一覽。
    let entries = crate::vim::help_entries();
    let m: Vec<_> = entries.iter().filter(|entry| entry.key == "M").collect();
    assert_eq!(m.len(), 1, "directory must have exactly one M entry");
    assert_eq!(m[0].group, "Visual 與剪貼結構");
    assert_eq!(m[0].action, "合併／取消合併");
    assert!(m[0].needs_vim, "M needs Vim enabled");
    for key in [":merge", ":unmerge"] {
        assert!(
            m[0].desc.contains(key),
            "the combined M row must name {key}: {}",
            m[0].desc
        );
        assert!(
            entries.iter().all(|entry| entry.key != key),
            "{key} must not keep a separate row (help budget)"
        );
    }

    let mut h = Harness::help_overlay();
    h.press(KeyCode::Char('?'));
    h.render();
    let text = h.buffer_text();
    for want in [":merge", ":unmerge"] {
        assert!(
            text.contains(want),
            "help overlay must list {want}:\n{text}"
        );
    }
    let compact_text = compact(&text);
    for want in ["合併／取消合併", "Visual合併選取"] {
        assert!(
            compact_text.contains(want),
            "help overlay must list {want}:\n{text}"
        );
    }
    h.press(KeyCode::Char('q'));

    // `:help` 開同一個一覽，狀態列不多訊息。
    assert!(!type_cmd(&mut h, "help"));
    assert_eq!(h.state.overlay().kind(), Some(OverlayKind::Help));
    assert_eq!(h.state.status(), None);
    h.render();
    let text = compact(&h.buffer_text());
    for want in [":merge", ":unmerge"] {
        assert!(text.contains(want), ":help must mention {want}:\n{text}");
    }
}
#[test]
fn dot_replay_absorbs_a_touched_region_at_the_current_cell() {
    let mut h = Harness::new(80, 20);
    // 先建立 B1:C2（2x2），讓 `.` 記住 2x2 的選取尺寸。
    h.place_cursor(0, 1);
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('j'));
    h.press(KeyCode::Char('l'));
    h.press(KeyCode::Char('M'));
    assert_eq!(h.state.status(), Some("合併 B1:C2"));

    // 移到 A1 重播：A1:B2 與 B1:C2 相交，擴張吸收成 A1:C2。
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.status(), Some("合併 A1:C2"));
    assert_eq!(
        h.state.workbook_snapshot().sheets[0].merges(),
        &[MergeRect::new(0, 0, 1, 2)],
        "the replay expands to the union bounding box"
    );
    assert_eq!(h.state.undo_depth(), 2);
    assert_eq!(
        h.state.cursor(),
        (0, 0),
        "the cursor lands on the new anchor"
    );

    // undo 回到重播前的 B1:C2。
    h.press(KeyCode::Char('u'));
    assert_eq!(
        h.state.workbook_snapshot().sheets[0].merges(),
        &[MergeRect::new(0, 1, 1, 2)]
    );
}
// ---- 剪貼簿只搬值（#172） ----

#[test]
fn yank_on_a_merged_region_copies_only_the_anchor_and_notes_no_merge() {
    let path = write_merge_fixture("172_yank_merge.xlsx", &[(0, 0, 0, 2, "Title")], &[]);
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);

    h.press(KeyCode::Char('y'));
    assert_eq!(h.state.status(), Some("已複製 1x1（不含合併）"));
    let clip = h.state.clipboard().expect("clipboard");
    assert_eq!(
        (clip.rows, clip.cols),
        (1, 1),
        "the region copies as one cell"
    );
    assert_eq!(
        (clip.src_row, clip.src_col),
        (0, 0),
        "the anchor is the source"
    );

    h.place_cursor(4, 4);
    h.press(KeyCode::Char('p'));
    assert_eq!(h.state.cell_text(4, 4), "Title");
    assert_eq!(h.state.cell_text(4, 5), "", "no blank tail from the region");
    assert_eq!(h.state.status(), Some("已貼上 1 格"));
    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(
        h.state.workbook_snapshot().sheets[0].merges(),
        &[crate::model::MergeRect::new(0, 0, 0, 2)],
        "the clipboard carries values only; pasting creates no merge"
    );
}

#[test]
fn visual_yank_over_a_merged_region_copies_the_rectangle_without_cover_values() {
    // A1:C1 是合併標題；把選取拉到 A2:B2（展開成 A1:C2）後 `y`：
    // 剪貼簿是完整 2x3 矩形，覆蓋格（B1/C1）本來就是空的。
    let path = write_merge_fixture(
        "172_yank_visual.xlsx",
        &[(0, 0, 0, 2, "Title")],
        &[(1, 0, "body")],
    );
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);

    h.place_cursor(0, 0);
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('j'));
    h.press(KeyCode::Char('l'));
    assert_eq!(h.state.selection_footprint().bounds(), (0, 0, 1, 2));
    h.press(KeyCode::Char('y'));

    assert_eq!(h.state.status(), Some("已複製 2x3（不含合併）"));
    let clip = h.state.clipboard().expect("clipboard");
    assert_eq!(
        (clip.rows, clip.cols),
        (2, 3),
        "the whole selection is copied"
    );

    h.place_cursor(4, 4);
    h.press(KeyCode::Char('p'));
    assert_eq!(h.state.cell_text(4, 4), "Title");
    assert_eq!(h.state.cell_text(5, 4), "body");
    for (row, col) in [(4, 5), (4, 6), (5, 5), (5, 6)] {
        assert_eq!(
            h.state.cell_text(row, col),
            "",
            "covered cells copy as blanks, never as content ({row},{col})"
        );
    }
    assert_eq!(h.state.status(), Some("已貼上 6 格"));
    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(
        h.state.workbook_snapshot().sheets[0].merges(),
        &[crate::model::MergeRect::new(0, 0, 0, 2)],
        "pasting a larger copy still carries values only"
    );
}

#[test]
fn cut_clears_the_merged_anchor_but_keeps_the_region_and_saves_it() {
    let path = write_merge_fixture("172_cut_merge.xlsx", &[(0, 0, 0, 2, "Title")], &[]);
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);

    h.press(KeyCode::Char('d'));
    assert_eq!(h.state.status(), Some("已剪下 1x1（不含合併）"));
    assert_eq!(h.state.cell_text(0, 0), "", "the anchor value is cleared");
    assert_eq!(h.state.cell_text(0, 1), "", "covered cells stay empty");
    assert_eq!(h.state.undo_depth(), 1);
    let region = crate::model::MergeRect::new(0, 0, 0, 2);
    assert_eq!(
        h.state.workbook_snapshot().sheets[0].merges(),
        &[region],
        "cutting the anchor keeps the merge"
    );
    assert_eq!(
        h.state.clipboard().map(|clip| (clip.rows, clip.cols)),
        Some((1, 1)),
        "the clipboard carries the anchor value only"
    );

    // 存檔：空錨點是真正的空白格，`<mergeCells>` 保留；重開仍是同一區。
    let out = tmp_path("172_cut_merge_out.xlsx");
    h.stage_save_target(out.clone());
    h.state.save().expect("save the cut workbook");
    let xml = sheet_xml(&out);
    assert!(
        xml.contains("<mergeCell ref=\"A1:C1\"/>"),
        "the writer keeps the merge after the anchor was cut:\n{xml}"
    );

    let mut reopened = open_fixture(&out);
    let _ = std::fs::remove_file(&out);
    assert_eq!(
        reopened.state.workbook_snapshot().sheets[0].merges(),
        &[region],
        "save/reopen keeps the merge"
    );
    assert_eq!(
        reopened.state.cell(0, 0),
        crate::model::Cell::default(),
        "the empty anchor reloads as a genuinely empty cell"
    );
    assert_eq!(reopened.state.cell_text(0, 1), "");
    reopened.render();
    assert!(
        status_text(&reopened).contains("Sheet1!A1:C1"),
        "the reopened merge still owns the whole range:\n{}",
        status_text(&reopened)
    );

    // 一次 undo 把錨點值還原，區域不受影響。
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.cell_text(0, 0), "Title");
    assert_eq!(h.state.workbook_snapshot().sheets[0].merges(), &[region]);
}

#[test]
fn editing_the_anchor_empty_keeps_the_merge() {
    let path = write_merge_fixture("172_edit_empty.xlsx", &[(0, 0, 1, 1, "Title")], &[]);
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);
    let region = crate::model::MergeRect::new(0, 0, 1, 1);

    edit_commit(&mut h, 0, 0, "");
    assert_eq!(h.state.cell_text(0, 0), "", "the anchor text is cleared");
    assert_eq!(
        h.state.workbook_snapshot().sheets[0].merges(),
        &[region],
        "clearing the anchor value must not clear the merge"
    );
    h.render();
    assert!(
        status_text(&h).contains("Sheet1!A1:B2"),
        "the cleared region still owns the whole range:\n{}",
        status_text(&h)
    );
}

#[test]
fn paste_over_a_covered_target_is_refused_before_the_commit() {
    let path = write_merge_fixture(
        "172_paste_refused.xlsx",
        &[(0, 0, 0, 2, "Title"), (0, 4, 0, 6, "")],
        &[(2, 0, "a"), (2, 1, "b")],
    );
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);

    // 1x2 剪貼簿（A3:B3，沒有合併）貼到合併錨點 A1：目標 B1 是覆蓋格。
    h.place_cursor(2, 0);
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('l'));
    h.press(KeyCode::Char('y'));
    assert_eq!(h.state.status(), Some("已複製 1x2"));
    h.place_cursor(0, 0);
    let before = h.state.workbook_snapshot();
    let before_clip = h.state.clipboard().cloned();

    h.press(KeyCode::Char('p'));

    assert_eq!(h.state.status(), Some("目標含合併區域；先取消合併"));
    assert_eq!(h.state.mode(), crate::vim::Mode::Normal);
    assert_eq!(
        h.state.cursor(),
        (0, 0),
        "a refusal must not move the cursor"
    );
    assert_eq!(h.state.undo_depth(), 0, "a refusal adds no undo entry");
    assert_eq!(h.state.last_undo_label(), None);
    assert!(!h.state.is_dirty(), "a refusal writes nothing");
    assert_eq!(h.state.workbook_snapshot(), before, "nothing was written");
    assert_eq!(
        h.state.clipboard(),
        before_clip.as_ref(),
        "a refusal must not consume or rewrite the clipboard"
    );

    // 1x1 剪貼簿貼到另一個合併的錨點格（目標正好是錨點）：允許。
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('y'));
    assert_eq!(h.state.status(), Some("已複製 1x1（不含合併）"));
    h.place_cursor(0, 4);
    h.press(KeyCode::Char('P'));

    assert_eq!(h.state.status(), Some("已貼上 1 格"));
    assert_eq!(h.state.cell_text(0, 4), "Title");
    assert_eq!(h.state.cell_text(0, 5), "", "the covered cell stays empty");
    assert_eq!(h.state.cell_text(0, 6), "", "the covered cell stays empty");
    assert_eq!(h.state.undo_depth(), 1);
    h.render();
    assert!(
        compact(&status_text(&h)).contains(&compact("已貼上 1 格")),
        "the successful anchor paste is on the status line:\n{}",
        status_text(&h)
    );
}

#[test]
fn visual_paste_onto_a_merged_selection_is_refused_and_keeps_visual() {
    let path = write_merge_fixture(
        "172_paste_visual_refused.xlsx",
        &[(0, 0, 0, 2, "Title")],
        &[(2, 0, "a")],
    );
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);

    h.place_cursor(2, 0);
    h.press(KeyCode::Char('y'));
    assert_eq!(h.state.status(), Some("已複製 1x1"));
    // Visual 選取碰到合併會擴張成 A1:C2；1x1 剪貼簿的目標矩形含覆蓋格。
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('j'));
    h.press(KeyCode::Char('l'));
    assert_eq!(h.state.selection_footprint().bounds(), (0, 0, 1, 2));
    let before = h.state.workbook_snapshot();
    let before_clip = h.state.clipboard().cloned();

    h.press(KeyCode::Char('p'));

    assert_eq!(h.state.status(), Some("目標含合併區域；先取消合併"));
    assert_eq!(
        h.state.mode(),
        crate::vim::Mode::Visual,
        "a fixable refusal keeps the selection"
    );
    assert_eq!(h.state.selection().anchor, Some((0, 0)));
    assert_eq!(h.state.selection_footprint().bounds(), (0, 0, 1, 2));
    assert_eq!(h.state.undo_depth(), 0);
    assert_eq!(h.state.workbook_snapshot(), before);
    assert_eq!(h.state.clipboard(), before_clip.as_ref());
}

#[test]
fn range_edit_previews_and_applies_only_to_merged_anchors() {
    // 合併 A1:C1 + A2/B2 內容；Visual A1:B2 會擴張成 A1:C2。
    let path = write_merge_fixture(
        "172_range_edit.xlsx",
        &[(0, 0, 0, 2, "Title")],
        &[(1, 0, "alpha"), (1, 1, "beta")],
    );
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);

    h.place_cursor(0, 0);
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('j'));
    h.press(KeyCode::Char('l'));
    assert_eq!(h.state.selection_footprint().bounds(), (0, 0, 1, 2));

    h.press(KeyCode::Char('i'));
    assert_eq!(h.state.mode(), crate::vim::Mode::Insert);
    type_str(&mut h, "x");
    h.render();

    // 預覽只出現在錨點與一般格：覆蓋格 B1/C1 不得出現插入段。
    let row1 = screen_row(&h, screen_cell(&h, "A", "1").1);
    assert!(
        row1.contains("xTitle"),
        "the anchor preview shows the composed text:\n{row1}"
    );
    assert_eq!(
        cell_symbol(&h, "B", "1"),
        " ",
        "a covered cell must never preview a write"
    );
    assert_eq!(
        cell_symbol(&h, "C", "1"),
        " ",
        "a covered cell must never preview a write"
    );
    assert_eq!(cell_symbol(&h, "A", "2"), "x", "A2 is an anchor");
    assert_eq!(cell_symbol(&h, "B", "2"), "x", "B2 is a normal cell");
    assert_eq!(cell_symbol(&h, "C", "2"), "x", "C2 is a normal cell");

    h.press(KeyCode::Enter);

    // 只套用到 4 個可寫格；覆蓋格跳過，合併保留。
    assert_eq!(h.state.cell_text(0, 0), "xTitle");
    assert_eq!(h.state.cell_text(1, 0), "xalpha");
    assert_eq!(h.state.cell_text(1, 1), "xbeta");
    assert_eq!(h.state.cell_text(1, 2), "x");
    assert_eq!(h.state.cell_text(0, 1), "");
    assert_eq!(h.state.cell_text(0, 2), "");
    assert_eq!(
        h.state.workbook_snapshot().sheets[0].merges(),
        &[crate::model::MergeRect::new(0, 0, 0, 2)],
        "range editing keeps the merge"
    );
    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(h.state.last_undo_label(), Some("範圍編輯 2x3"));
    assert_eq!(h.state.status(), Some("已套用 4 格"));

    // 一次 undo 還原整區（覆蓋格本來就沒有變更）。
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.cell_text(0, 0), "Title");
    assert_eq!(h.state.cell_text(1, 0), "alpha");
    assert_eq!(h.state.cell_text(1, 1), "beta");
    assert_eq!(h.state.cell_text(1, 2), "");
}

#[test]
fn cutting_a_larger_selection_with_a_merge_never_writes_covered_cells() {
    let path = write_merge_fixture(
        "172_cut_visual.xlsx",
        &[(0, 0, 0, 2, "Title")],
        &[(1, 0, "alpha"), (1, 1, "beta"), (1, 2, "gamma")],
    );
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);
    let region = crate::model::MergeRect::new(0, 0, 0, 2);

    h.place_cursor(0, 0);
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('j'));
    h.press(KeyCode::Char('l'));
    assert_eq!(h.state.selection_footprint().bounds(), (0, 0, 1, 2));
    h.press(KeyCode::Char('d'));

    assert_eq!(h.state.status(), Some("已剪下 2x3（不含合併）"));
    for (row, col) in [(1, 0), (1, 1), (1, 2)] {
        assert_eq!(
            h.state.cell_text(row, col),
            "",
            "the cut clears the ordinary anchor ({row},{col})"
        );
    }
    assert_eq!(h.state.cell_text(0, 0), "", "the merged anchor is cleared");
    assert_eq!(h.state.cell_text(0, 1), "", "covered cells stay empty");
    assert_eq!(h.state.cell_text(0, 2), "", "covered cells stay empty");
    assert_eq!(
        h.state.workbook_snapshot().sheets[0].merges(),
        &[region],
        "the merge survives a larger cut"
    );
    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(h.state.last_undo_label(), Some("剪下 2x3"));
    assert_eq!(
        h.state.clipboard().map(|clip| (clip.rows, clip.cols)),
        Some((2, 3)),
        "a larger selection still copies its whole rectangle"
    );
}

#[test]
fn visual_paste_expansion_that_reaches_covered_cells_is_refused() {
    // 1x3 剪貼簿貼進 1x1 選取 A1：沿兩軸擴張後目標是 A1:C1，其中 C1 是
    // 合併 B1:C1 的覆蓋格——即使選取本身只有一格，也必須整次拒絕。
    let path = write_merge_fixture(
        "172_paste_expansion.xlsx",
        &[(0, 1, 0, 2, "Merged")],
        &[(4, 0, "p"), (4, 1, "q"), (4, 2, "r")],
    );
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);

    h.place_cursor(4, 0);
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('l'));
    h.press(KeyCode::Char('l'));
    h.press(KeyCode::Char('y'));
    assert_eq!(h.state.status(), Some("已複製 1x3"));
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('v'));
    assert_eq!(h.state.selection_footprint().bounds(), (0, 0, 0, 0));
    let before = h.state.workbook_snapshot();
    let before_clip = h.state.clipboard().cloned();

    h.press(KeyCode::Char('p'));

    assert_eq!(h.state.status(), Some("目標含合併區域；先取消合併"));
    assert_eq!(h.state.mode(), crate::vim::Mode::Visual);
    assert_eq!(h.state.undo_depth(), 0);
    assert_eq!(h.state.workbook_snapshot(), before);
    assert_eq!(h.state.clipboard(), before_clip.as_ref());
    assert_eq!(h.state.cell_text(0, 0), "", "nothing may land");
}

// ---- 欄寬：合併區域每欄各一（ADR-0038 修訂，2026-11-24） ----

#[test]
fn widening_a_merged_region_takes_one_step_in_every_column() {
    // 游標只能停在錨點（§5），`>` 過去因此只動錨點那一欄。定案規則：區域內
    // 每一欄各 ±1，合併欄寬因此 ±n。三欄都是預設 12：36 → 13+13+13 = 39。
    let path = write_merge_fixture("widen_merge.xlsx", &[(0, 0, 0, 2, "Title")], &[]);
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);

    h.press(KeyCode::Char('>'));

    assert_eq!(h.state.col_width(0), 13);
    assert_eq!(h.state.col_width(1), 13);
    assert_eq!(h.state.col_width(2), 13);
    assert_eq!(h.state.col_width(3), 12, "columns outside the region stay");
    assert_eq!(h.state.status(), Some("合併欄寬 39"));
}

#[test]
fn narrowing_a_merged_region_takes_one_step_in_every_column() {
    let path = write_merge_fixture("narrow_merge.xlsx", &[(0, 0, 0, 2, "Title")], &[]);
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);

    h.press(KeyCode::Char('<'));

    assert_eq!(h.state.col_width(0), 11);
    assert_eq!(h.state.col_width(1), 11);
    assert_eq!(h.state.col_width(2), 11);
    assert_eq!(h.state.status(), Some("合併欄寬 33"));
}

#[test]
fn one_undo_restores_every_column_of_the_region() {
    // 區域是一次提交：undo 必須把三欄一起還原，不是逐欄一件事。
    let path = write_merge_fixture("undo_merge_width.xlsx", &[(0, 0, 0, 2, "Title")], &[]);
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);

    h.press(KeyCode::Char('>'));
    assert_eq!(h.state.undo_depth(), 1, "one commit for the whole region");
    assert_eq!(
        h.state.last_undo_label(),
        Some("合併欄寬 39"),
        "the undo label names the merged width"
    );
    h.press(KeyCode::Char('u'));

    assert_eq!(h.state.col_width(0), 12);
    assert_eq!(h.state.col_width(1), 12);
    assert_eq!(h.state.col_width(2), 12);
    assert_eq!(h.state.undo_depth(), 0);
}

#[test]
fn narrowing_clamps_each_column_at_the_minimum() {
    // B 欄已在 MIN_COL_WIDTH（4）：能縮的縮、已在底的不動，合併欄寬因此
    // 只減 2（12+4+12 = 28 → 11+4+11 = 26）。
    let path = write_merge_fixture("clamp_merge.xlsx", &[(0, 0, 0, 2, "Title")], &[]);
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);
    h.stage_col_width(1, 4);

    h.press(KeyCode::Char('<'));

    assert_eq!(h.state.col_width(0), 11);
    assert_eq!(h.state.col_width(1), 4, "already at the floor");
    assert_eq!(h.state.col_width(2), 11);
    assert_eq!(h.state.status(), Some("合併欄寬 26"));
}

#[test]
fn narrowing_a_region_already_at_the_minimum_pushes_no_undo() {
    let path = write_merge_fixture("floor_merge.xlsx", &[(0, 0, 0, 2, "Title")], &[]);
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);
    for col in 0..=2 {
        h.stage_col_width(col, 4);
    }

    h.press(KeyCode::Char('<'));

    assert_eq!(h.state.col_width(0), 4);
    assert_eq!(h.state.col_width(1), 4);
    assert_eq!(h.state.col_width(2), 4);
    assert_eq!(
        h.state.undo_depth(),
        0,
        "an unchanged workbook is no change"
    );
}

#[test]
fn a_single_column_merge_keeps_the_plain_column_sentence() {
    // 直合併 A1:A4 只有一欄：作用對象就是那一欄，句子與行為逐字不變。
    let path = write_merge_fixture("single_col_merge.xlsx", &[(0, 0, 3, 0, "Tall")], &[]);
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);

    h.press(KeyCode::Char('>'));

    assert_eq!(h.state.col_width(0), 13);
    assert_eq!(h.state.col_width(1), 12);
    assert_eq!(h.state.status(), Some("欄寬 13"));
}

#[test]
fn dot_repeats_the_region_rule_at_the_region_under_the_cursor() {
    // `.` 重播的是命令不是效果：在新位置重新推導游標所在的區域（ADR-0017）。
    let path = write_merge_fixture(
        "dot_merge_width.xlsx",
        &[(0, 0, 0, 2, "One"), (0, 4, 0, 6, "Two")],
        &[],
    );
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);

    h.press(KeyCode::Char('>'));
    h.press(KeyCode::Char('l'));
    h.press(KeyCode::Char('l'));
    assert_eq!(
        h.state.cursor(),
        (0, 4),
        "the cursor leaves the first region"
    );
    h.press(KeyCode::Char('.'));

    assert_eq!(h.state.col_width(0), 13, "the first region keeps its step");
    assert_eq!(h.state.col_width(4), 13);
    assert_eq!(h.state.col_width(5), 13);
    assert_eq!(h.state.col_width(6), 13);
}

#[test]
fn visual_width_command_acts_on_the_region_and_leaves_visual() {
    let path = write_merge_fixture("visual_merge_width.xlsx", &[(0, 0, 0, 2, "Title")], &[]);
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);

    h.press(KeyCode::Char('v'));
    assert_eq!(h.state.mode(), Mode::Visual);
    h.press(KeyCode::Char('>'));

    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.col_width(0), 13);
    assert_eq!(h.state.col_width(1), 13);
    assert_eq!(h.state.col_width(2), 13);
    assert_eq!(h.state.status(), Some("合併欄寬 39"));
}

#[test]
fn a_selection_wider_than_the_region_widens_only_the_cursor_column() {
    // 選取足跡 A1:D1 蓋到合併，但游標在 D1：作用對象是游標所在的那一欄。
    // Visual 多欄加寬不在這條規則（ADR-0038 修訂）。
    let path = write_merge_fixture("visual_wide_width.xlsx", &[(0, 0, 0, 2, "Title")], &[]);
    let mut h = open_fixture(&path);
    let _ = std::fs::remove_file(&path);

    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('l'));
    assert_eq!(
        h.state.cursor(),
        (0, 3),
        "the anchor skips the whole region"
    );
    assert_eq!(h.state.selection_footprint().bounds(), (0, 0, 0, 3));
    h.press(KeyCode::Char('>'));

    assert_eq!(h.state.col_width(3), 13, "only the cursor column moves");
    assert_eq!(h.state.col_width(0), 12);
    assert_eq!(h.state.col_width(1), 12);
    assert_eq!(h.state.col_width(2), 12);
    assert_eq!(h.state.status(), Some("欄寬 13"));
}
