//! 合併區域（#168）：xlsx 讀取後的可見行為——裁剪、阻擋溢出、折行、整區著色、
//! 狀態列範圍、使用範圍與自動適寬。
//!
//! 主要接縫是 `Harness` + 真實暫存 xlsx（`:e <path>`，ADR-0015）；fixture 由
//! `rust_xlsxwriter` 現場產生，不提交二進位檔。

use std::path::PathBuf;

use crossterm::event::KeyCode;
use rust_xlsxwriter::{Format, Workbook as XlsxWorkbook};

use crate::model::DEFAULT_COL_WIDTH;

use crate::test_support::*;

// ---- fixture（#168）：rust_xlsxwriter 現場產生含合併的 xlsx ----

/// 產生一張表的 xlsx：`merges` 為 `(top, left, bottom, right, 錨點文字)`，
/// `cells` 為 `(row, col, 文字)`，寫入順序在合併之後（可造出覆蓋格有值的
/// 壞檔）。
fn write_merge_fixture(
    name: &str,
    merges: &[(u32, u16, u32, u16, &str)],
    cells: &[(u32, u16, &str)],
) -> PathBuf {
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
