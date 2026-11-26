//! 未支援函數的重算揭露（#157）與落格文案（#158），ADR-0033。
//!
//! 值由非 `#NAME?` 變成 `#NAME?` **且**公式原文含未支援名字，才在提交接縫
//! 揭露：狀態列一則統計、日誌逐格一行。本來就是 `#NAME?` 的格不計；呼叫端
//! 自己回報的編輯格不重複計數。鍵入／範圍編輯的落格文案由呼叫端指名未支援
//! 名字，並說清楚值在本機算不出來、存檔後由 Excel 重算。

use std::path::PathBuf;

use crossterm::event::KeyCode;

use crate::model::{Cell as ModelCell, CellError, CellStyle, Formula, Value, Workbook};
use crate::test_support::*;
use crate::vim::Mode;

// ---- fixture（#157） ----

/// 寫出「公式 + 快取值」的 xlsx：xlsx 來源保留快取，開檔不重算。
///
/// 公式放 B1、引數取自 A1 與 B2。`TEXTJOIN` 是 #159 之後仍未支援的名字
/// （#157 原本用 `CONCATENATE`，它在 #159 進表後會真的算出值）；票上的
/// `=CONCATENATE(A1,B1)` 落在 B1 也會先被循環參照判成 `#CIRC!`，這裡保留
/// 「編輯 A1 → B1 變 `#NAME?`」的驗收形狀，只把自我參照換成 B2。
fn write_cached_formula(name: &str, formula: &str, cached: Value) -> PathBuf {
    let path = tmp_path(name);
    let mut wb = Workbook::new();
    wb.sheets[0]
        .set(0, 0, ModelCell::from_input("1"))
        .expect("A1 is in bounds");
    wb.sheets[0]
        .set(1, 1, ModelCell::from_input("2"))
        .expect("B2 is in bounds");
    wb.sheets[0]
        .set(
            0,
            1,
            ModelCell {
                formula: Some(Formula::new(formula)),
                value: cached,
                style: CellStyle {
                    fill: None,
                    font_colour: None,
                    alignment: None,
                },
            },
        )
        .expect("B1 is in bounds");
    crate::io::save_workbook(&wb, &path).expect("write xlsx fixture");
    path
}

fn open(h: &mut Harness, path: &std::path::Path) {
    assert!(!type_cmd(h, &format!("e! {}", path.display())));
}

// ---- 相依格的重算揭露（#157） ----

#[test]
fn editing_a_source_cell_surfaces_the_dependent_unsupported_formula() {
    // 驗收：載入含 `=TEXTJOIN(...)`（有快取值）的檔案，編輯 A1 → B1 變
    // `#NAME?`；狀態列含 `1 格公式不支援` 與函數名，log 有對應一行。票上
    // 字面的 `B1` 引數是自我參照，fixture 改用 B2（見 `write_cached_formula`）。
    let log = LogSandbox::new();
    let path = write_cached_formula(
        "cached-textjoin.xlsx",
        "=TEXTJOIN(A1,B2)",
        Value::Number(12.0),
    );
    let mut h = Harness::new(120, 20);
    open(&mut h, &path);
    assert_eq!(h.state.cell_text(0, 1), "12", "載入沿檔案快取值、不先重算");

    edit_commit(&mut h, 0, 0, "2");

    assert_eq!(h.state.cell_text(0, 1), "#NAME?");
    let status = h.state.status().unwrap_or_default().to_string();
    assert!(status.contains("1 格公式不支援"), "狀態列須計數：{status}");
    assert!(status.contains("TEXTJOIN"), "狀態列須指名函數：{status}");
    assert!(status.contains("#NAME?"), "狀態列須說明顯示值：{status}");
    let logged = log.text();
    assert!(
        logged
            .lines()
            .any(|line| line.contains("WARN") && line.contains("B1") && line.contains("TEXTJOIN")),
        "log 須逐格留下揭露：{logged}"
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn resubmitting_an_unrelated_cell_does_not_repeat_the_disclosure() {
    // 驗收：值沒再變（B1 已是 `#NAME?`）就不得重複通報，日誌也不再添行。
    let log = LogSandbox::new();
    let path = write_cached_formula("no-repeat.xlsx", "=TEXTJOIN(A1,B2)", Value::Number(12.0));
    let mut h = Harness::new(120, 20);
    open(&mut h, &path);
    edit_commit(&mut h, 0, 0, "2");
    assert_eq!(
        log.lines_with("公式不支援"),
        1,
        "第一次揭露逐格一行：{}",
        log.text()
    );

    edit_commit(&mut h, 4, 4, "unrelated");

    assert_eq!(
        log.lines_with("公式不支援"),
        1,
        "值沒再變不得重複通報：{}",
        log.text()
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn the_tickets_literal_formula_flips_when_its_source_changes() {
    // #157 的原始字面 `=CONCATENATE(A1,B1)` 在 #159 已進表；改用仍未支援的
    // `TEXTJOIN` 保持同一形狀：落在 B1 是自我參照（先判 `#CIRC!`），同一條
    // 原文放 C1，就能驗到「編輯 A1 → 公式格變 `#NAME?`」的驗收行為。
    let log = LogSandbox::new();
    let path = tmp_path("ticket-literal.xlsx");
    let mut wb = Workbook::new();
    wb.sheets[0]
        .set(0, 0, ModelCell::from_input("1"))
        .expect("A1 is in bounds");
    wb.sheets[0]
        .set(0, 1, ModelCell::from_input("2"))
        .expect("B1 is in bounds");
    wb.sheets[0]
        .set(
            0,
            2,
            ModelCell {
                formula: Some(Formula::new("=TEXTJOIN(A1,B1)")),
                value: Value::Number(12.0),
                style: CellStyle {
                    fill: None,
                    font_colour: None,
                    alignment: None,
                },
            },
        )
        .expect("C1 is in bounds");
    crate::io::save_workbook(&wb, &path).expect("write xlsx fixture");

    let mut h = Harness::new(120, 20);
    open(&mut h, &path);
    assert_eq!(h.state.cell_text(0, 2), "12", "載入沿檔案快取值");
    edit_commit(&mut h, 0, 0, "3");

    assert_eq!(h.state.cell_text(0, 2), "#NAME?");
    let status = h.state.status().unwrap_or_default().to_string();
    assert!(status.contains("1 格公式不支援"), "狀態列須計數：{status}");
    assert!(status.contains("TEXTJOIN"), "狀態列須指名函數：{status}");
    assert_eq!(log.lines_with("公式不支援"), 1, "逐格一行：{}", log.text());
    let _ = std::fs::remove_file(&path);
}

// ---- 整簿重算：去重、上限與一則訊息（#157） ----

#[test]
fn whole_workbook_recalc_lists_deduped_names_up_to_three_in_one_message() {
    // 驗收：改工作表名造成整簿重算，函數名去重、最多 3 個、訊息只出現一次
    // （狀態列一則；日誌仍逐格一行）。
    let log = LogSandbox::new();
    let mut h = Harness::new(160, 20);
    for (row, formula) in [
        "=TEXTJOIN(1,2)",
        "=VLOOKUP(1,C1:D2,2,FALSE)",
        "=SUMIF(C1:C2,1,D1:D2)",
        "=IFNA(1,0)",
        "=TEXTJOIN(3,4)",
    ]
    .into_iter()
    .enumerate()
    {
        h.stage_cell(
            row,
            0,
            ModelCell {
                formula: Some(Formula::new(formula)),
                // 快取值非 `#NAME?`：重算才發生「由非 `#NAME?` 變成 `#NAME?`」。
                value: Value::Number(1.0),
                style: CellStyle {
                    fill: None,
                    font_colour: None,
                    alignment: None,
                },
            },
        );
    }

    h.state.rename_sheet(0, "Data");

    for row in 0..5 {
        assert_eq!(
            h.state.cell_text(row, 0),
            "#NAME?",
            "整簿重算後每格都應是 #NAME?（列 {row}）"
        );
    }
    let status = h.state.status().unwrap_or_default().to_string();
    assert_eq!(
        status, "工作表 Data；5 格公式不支援（TEXTJOIN、VLOOKUP、SUMIF 等），顯示 #NAME?",
        "去重、保留書寫順序、上限 3 個並接在命令狀態後"
    );
    assert_eq!(
        status.matches("格公式不支援").count(),
        1,
        "同一則訊息只出現一次：{status}"
    );
    let logged = log.text();
    assert_eq!(
        log.lines_with("公式不支援"),
        5,
        "逐筆寫 log、不逐格洗狀態列：{logged}"
    );
    for row in 1..=5 {
        assert!(
            logged.contains(&format!("Data!A{row}：公式不支援")),
            "每格都要有一行（A{row}）：{logged}"
        );
    }
}

// ---- 不誤報與不重複計數（#157） ----

#[test]
fn name_errors_from_passthrough_and_literal_are_not_reported_as_unsupported() {
    // 驗收：`#NAME?` 也來自檔案錯誤格、`=#NAME?` 字面量與參照透傳（`=A1`
    // 而 A1 是 `#NAME?`）。判準看公式原文，不看錯誤值。
    let log = LogSandbox::new();
    let mut h = Harness::new(120, 20);
    h.stage_cell(
        0,
        0,
        ModelCell {
            formula: None,
            value: Value::Error(CellError::Name),
            style: CellStyle {
                fill: None,
                font_colour: None,
                alignment: None,
            },
        },
    );
    for (col, formula) in [(1, "=A1"), (2, "=#NAME?")] {
        h.stage_cell(
            0,
            col,
            ModelCell {
                formula: Some(Formula::new(formula)),
                // 快取值非 `#NAME?`：整簿重算會把它們變成 `#NAME?`。
                value: Value::Number(1.0),
                style: CellStyle {
                    fill: None,
                    font_colour: None,
                    alignment: None,
                },
            },
        );
    }

    h.state.rename_sheet(0, "Data");

    assert_eq!(h.state.cell_text(0, 1), "#NAME?", "參照透傳");
    assert_eq!(h.state.cell_text(0, 2), "#NAME?", "錯誤字面量");
    assert_eq!(
        h.state.status(),
        Some("工作表 Data"),
        "透傳與字面量不是白名單問題，不得觸發揭露"
    );
    assert_eq!(
        log.lines_with("公式不支援"),
        0,
        "日誌不得把透傳誤報成未支援函數：{}",
        log.text()
    );
}

#[test]
fn a_typed_unsupported_formula_is_not_double_counted_by_the_batch() {
    // 被編輯格由 #158 的落格文案負責；本票的批次揭露不得再計它一次。
    let log = LogSandbox::new();
    let mut h = Harness::new(120, 20);
    edit_commit(&mut h, 0, 1, "=TEXTJOIN(1,2)");

    assert_eq!(h.state.cell_text(0, 1), "#NAME?");
    let status = h.state.status().unwrap_or_default().to_string();
    assert!(
        status.contains("不支援的函數 TEXTJOIN"),
        "編輯格使用落格文案：{status}"
    );
    assert!(
        !status.contains("公式錯誤"),
        "落格文案取代泛用的公式錯誤：{status}"
    );
    assert!(
        !status.contains("格公式不支援"),
        "編輯格不得重複進批次揭露：{status}"
    );
    assert_eq!(
        log.lines_with("公式不支援"),
        0,
        "編輯格不得留下批次揭露的日誌：{}",
        log.text()
    );
}

#[test]
fn a_range_edit_keeps_the_dependent_disclosure_in_the_status_line() {
    // 範圍編輯的「已套用」狀態不得洗掉相依格的揭露；被編輯格本身不計。
    let log = LogSandbox::new();
    let mut h = Harness::new(160, 20);
    put_cell(&mut h, 0, 0, "1");
    put_cell(&mut h, 1, 0, "2");
    h.stage_cell(
        0,
        1,
        ModelCell {
            formula: Some(Formula::new("=TEXTJOIN(A1,A2)")),
            value: Value::Number(12.0),
            style: CellStyle {
                fill: None,
                font_colour: None,
                alignment: None,
            },
        },
    );

    select_rect(&mut h, 0, 0, 1, 0);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "1");
    h.press(KeyCode::Enter);

    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cell_text(0, 1), "#NAME?");
    let status = h.state.status().unwrap_or_default().to_string();
    assert!(status.contains("已套用 2 格"), "範圍編輯統計：{status}");
    assert!(status.contains("1 格公式不支援"), "相依格揭露：{status}");
    assert!(status.contains("TEXTJOIN"), "指名函數：{status}");
    assert_eq!(
        status.matches("格公式不支援").count(),
        1,
        "一則訊息：{status}"
    );
    assert_eq!(log.lines_with("公式不支援"), 1, "逐格一行：{}", log.text());
}

// ---- 結構調整的重算揭露（#157） ----

#[test]
fn a_row_insert_discloses_a_formula_shifted_onto_an_error_cell() {
    // 結構位移把公式搬到一個「本來是錯誤值格」的座標：那不是同一格的身分，
    // 值確實由非 `#NAME?` 變成 `#NAME?`，必須揭露。
    let log = LogSandbox::new();
    let mut h = Harness::new(160, 20);
    h.stage_cell(
        0,
        0,
        ModelCell {
            formula: Some(Formula::new("=TEXTJOIN(1,2)")),
            value: Value::Number(5.0),
            style: CellStyle {
                fill: None,
                font_colour: None,
                alignment: None,
            },
        },
    );
    h.stage_cell(
        1,
        0,
        ModelCell {
            formula: None,
            value: Value::Error(CellError::Name),
            style: CellStyle {
                fill: None,
                font_colour: None,
                alignment: None,
            },
        },
    );

    h.state.insert_row_at(0);

    assert_eq!(h.state.cell_text(1, 0), "#NAME?", "A2 是搬過來的公式");
    let status = h.state.status().unwrap_or_default().to_string();
    assert!(status.contains("已插入一列"), "命令狀態保留：{status}");
    assert!(
        status.contains("1 格公式不支援"),
        "位移後仍要揭露：{status}"
    );
    assert!(status.contains("TEXTJOIN"), "指名函數：{status}");
    assert_eq!(log.lines_with("公式不支援"), 1, "逐格一行：{}", log.text());
}

// ---- 未支援函數的落格文案（#158） ----

#[test]
fn typing_an_unsupported_formula_names_it_instead_of_a_generic_error() {
    // 驗收：Insert 鍵入 `=VLOOKUP(A1,B1:C2,2,FALSE)` 確認：格值 `#NAME?`；
    // 狀態列含「不支援的函數 VLOOKUP」「F1」，不含「公式錯誤」。落在 D1：
    // 公式才不會參照到自己（先判 `#CIRC!`）。值不變，狀態列才是說明。
    let mut h = Harness::new(120, 20);
    edit_commit(&mut h, 0, 3, "=VLOOKUP(A1,B1:C2,2,FALSE)");

    assert_eq!(h.state.cell_text(0, 3), "#NAME?", "格子裡的值就是值");
    assert_eq!(
        h.state.status(),
        Some("不支援的函數 VLOOKUP：本機顯示 #NAME?；存檔後由 Excel 重算（F1 清單）")
    );
    h.render();
    let status = compact(&h.status_rows()[0]);
    assert!(
        status.contains(&compact("不支援的函數 VLOOKUP")),
        "狀態列須指名函數：{:?}",
        h.status_rows()[0]
    );
    assert!(status.contains("F1"), "狀態列須指向 F1 清單");
    assert!(!status.contains("公式錯誤"), "不再共用泛用文案：{status}");
}

#[test]
fn the_landing_message_lists_at_most_three_names_in_written_order() {
    // 多名稱：去重、保留書寫順序、最多 3 個、其餘以「等」收尾。
    let mut h = Harness::new(200, 20);
    // 落在 F2：公式引用的 A1、B1、C1:D2、E1 都不含自己。
    edit_commit(
        &mut h,
        1,
        5,
        "=SUMIF(A1)+VLOOKUP(B1,C1:D2,2,FALSE)+TEXTJOIN(E1)+IFNA(1,0)",
    );

    assert_eq!(
        h.state.status(),
        Some(
            "不支援的函數 SUMIF、VLOOKUP、TEXTJOIN 等：\
             本機顯示 #NAME?；存檔後由 Excel 重算（F1 清單）"
        )
    );
}

#[test]
fn a_range_edit_of_only_unsupported_formulas_counts_them_as_unsupported() {
    // 驗收：範圍編輯含未支援公式 → `已套用 …（N 格公式不支援：VLOOKUP）`，
    // 與揭露票同一組詞。
    let mut h = Harness::new(160, 20);
    select_rect(&mut h, 0, 0, 1, 0);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "=VLOOKUP(C1,D1:E2,2,FALSE)");
    h.press(KeyCode::Enter);

    assert_eq!(h.state.mode(), Mode::Normal);
    for row in 0..=1 {
        assert_eq!(
            h.state.cell_text(row, 0),
            "#NAME?",
            "A{} 落在未支援公式上（列 {row}）",
            row + 1
        );
    }
    assert_eq!(
        h.state.status(),
        Some("已套用 2 格（2 格公式不支援：VLOOKUP）")
    );
    h.render();
    assert!(
        compact(&h.status_rows()[0]).contains(&compact("已套用 2 格（2 格公式不支援：VLOOKUP）")),
        "狀態列要看得到新統計：{:?}",
        h.status_rows()[0]
    );
}

#[test]
fn a_range_edit_with_mixed_errors_keeps_the_generic_formula_error_count() {
    // 「全是未支援函數」才改詞；一顆解析失敗的公式仍讓整區用泛用統計。
    let mut h = Harness::new(160, 20);
    edit_commit(&mut h, 1, 0, "=SUM(");
    select_rect(&mut h, 0, 0, 1, 0);
    h.press(KeyCode::Char('a'));
    type_str(&mut h, "=VLOOKUP(C1,D1:E2,2,FALSE)");
    h.press(KeyCode::Enter);

    assert_eq!(h.state.cell_text(0, 0), "#NAME?", "A1 是未支援函數");
    assert!(
        matches!(h.state.value(1, 0), Value::Error(CellError::Value)),
        "A2 是解析失敗的 #VALUE!"
    );
    assert_eq!(h.state.status(), Some("已套用 2 格（2 格公式錯誤）"));
}

#[test]
fn a_name_error_passed_through_a_reference_keeps_the_generic_copy() {
    // 判準看原文：`=D1` 的 `#NAME?` 是參照透傳，不是白名單問題——落格仍用
    // 泛用文案，公式列给通用說明＋支援清單（#158 驗收）。
    let mut h = Harness::new(140, 20);
    // 落在 D1；引數取 F1:G2，才不會讓下面的 `=D1` 形成循環。
    edit_commit(&mut h, 0, 3, "=VLOOKUP(A1,F1:G2,2,FALSE)");
    assert_eq!(h.state.cell_text(0, 3), "#NAME?", "來源格是未支援函數");

    edit_commit(&mut h, 0, 2, "=D1");
    assert_eq!(h.state.cell_text(0, 2), "#NAME?", "參照透傳");
    assert_eq!(h.state.status(), Some("公式錯誤 #NAME?"), "透傳不指名函數");
    h.render();
    let reason = compact(&h.status_rows()[1]);
    assert!(
        reason.contains(&compact("公式裡有不支援的名稱")),
        "透傳仍給通用說明：{:?}",
        h.status_rows()[1]
    );
    assert!(
        reason.contains(&compact("支援的函數共 16 個，F1 看清單")),
        "通用說明仍要附支援函數的數量與 F1 指路：{:?}",
        h.status_rows()[1]
    );
}

#[test]
fn the_landing_message_fits_a_100_column_status_line() {
    // 決策：訊息長度以 100 欄狀態列為預算。單名訊息（含存檔承諾與 F1
    // 指路）在標準 100 欄終端要整句看得到，不被截掉尾巴。
    let mut h = Harness::new(100, 20);
    edit_commit(&mut h, 0, 3, "=VLOOKUP(A1,B1:C2,2,FALSE)");
    h.render();
    let rows = h.status_rows();
    assert!(
        compact(&rows[0]).contains(&compact(
            "不支援的函數 VLOOKUP：本機顯示 #NAME?；存檔後由 Excel 重算（F1 清單）"
        )),
        "100 欄要容納完整訊息：{:?}",
        rows[0]
    );
    assert!(
        crate::text::display_width(&rows[0]) <= 100,
        "狀態列不得超出終端寬：{:?}",
        rows[0]
    );
}

#[test]
fn the_landing_message_truncates_on_an_80_column_terminal_without_panicking() {
    // 驗收：80 欄終端截斷不 panic；狀態列仍是單行，不換到公式列／提示列。
    let mut h = Harness::new(80, 20);
    edit_commit(&mut h, 0, 3, "=VLOOKUP(A1,B1:C2,2,FALSE)");
    h.render();
    let rows = h.status_rows();
    assert!(
        compact(&rows[0]).contains(&compact("不支援的函數 VLOOKUP")),
        "指名訊息要在截斷後的前段看得到：{:?}",
        rows[0]
    );
    assert!(
        crate::text::display_width(&rows[0]) <= 80,
        "狀態列不得超出終端寬：{:?}",
        rows[0]
    );
    assert!(
        rows[1].starts_with("#NAME?："),
        "公式列仍是自己的那一列：{:?}",
        rows[1]
    );
    assert_eq!(rows[2], "", "提示列不得被狀態列溢入");
}
