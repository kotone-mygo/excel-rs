//! `.xlsb` 串流讀取（#127）：calamine 的 cells reader 跑兩趟，以絕對位址 join。
//!
//! - 值：`next_cell` 逐格串流（`BrtRowHdr` 給絕對列、記錄本文給絕對欄），
//!   直接寫進稀疏 [`crate::model::Worksheet`]，不建構 `worksheet_range` 的
//!   dense buffer（ADR-0025 的同一條規則）。
//! - 公式：同一張表第二次開 cells reader，`next_formula` 只吐公式格；
//!   以 `(row, col)` 對回值格後交給 [`crate::io::load_formula_cell`] 這道唯一
//!   守門。沒有快取值的公式格仍保留（值為空）。
//! - 表序、`MAX_SHEETS`、單表讀取失敗留空表、讀不動就整表留空的容忍政策
//!   都與 xlsx 串流路徑相同；`.xlsb` 是唯讀格式（#124）。
//! - 錯誤分級（密碼／容器不符／通用）由 #125 在分派層與
//!   [`classify_reader_error`] 統一處理，這裡不複製判斷。

use std::collections::HashMap;
use std::io::BufReader;
use std::path::Path;

use calamine::{Reader, Xlsb, XlsbError};

use crate::io::{
    IoError, LoadSummary, classify_reader_error, data_ref_to_value, load_formula_cell,
};
use crate::model::{MAX_SHEETS, Value, Workbook, Worksheet};

/// 讀取 `.xlsb` 成工作簿 + 載入摘要。
pub(crate) fn load_xlsb_workbook(path: &Path) -> Result<(Workbook, LoadSummary), IoError> {
    let file = std::fs::File::open(path).map_err(|e| IoError::Read(e.to_string()))?;
    let mut xl: Xlsb<BufReader<std::fs::File>> =
        calamine::open_workbook_from_rs(BufReader::new(file)).map_err(|e| {
            classify_reader_error(matches!(&e, XlsbError::Password), format!("{e:?}"))
        })?;
    let names = xl.sheet_names();
    if names.is_empty() {
        return Ok((Workbook::new(), LoadSummary::default()));
    }
    if names.len() > MAX_SHEETS {
        return Err(IoError::Read(format!("工作表超過上限 {MAX_SHEETS}")));
    }
    let mut summary = LoadSummary::default();
    let mut out = Workbook { sheets: Vec::new() };
    for name in names {
        let sheet = read_sheet(&mut xl, &name, &mut summary).unwrap_or_else(|| {
            // 與 xlsx 串流路徑相同：讀不動的表整張留空，開檔不失敗。
            Worksheet::new(name)
        });
        out.sheets.push(sheet);
    }
    Ok((out, summary))
}

/// 讀一張表：值與公式各開一次 cells reader，以絕對位址 join。
///
/// 兩趟都直接消費串流，不呼叫 `worksheet_range`／`worksheet_formula`；
/// 任何一趟讀到錯誤就回 `None`（整張表留空），不保留半套資料。
fn read_sheet(
    workbook: &mut Xlsb<BufReader<std::fs::File>>,
    name: &str,
    summary: &mut LoadSummary,
) -> Option<Worksheet> {
    let mut values: HashMap<(u32, u32), Value> = HashMap::new();
    {
        let mut reader = workbook.worksheet_cells_reader(name).ok()?;
        loop {
            match reader.next_cell() {
                Ok(Some(cell)) => {
                    values.insert(cell.get_position(), data_ref_to_value(cell.get_value()));
                }
                Ok(None) => break,
                Err(_) => return None,
            }
        }
    }
    let mut formulas: HashMap<(u32, u32), String> = HashMap::new();
    {
        // 第二趟：同一張表重開 reader；`next_formula` 只吐公式格。
        let mut reader = workbook.worksheet_cells_reader(name).ok()?;
        loop {
            match reader.next_formula() {
                Ok(Some(cell)) => {
                    formulas.insert(cell.get_position(), cell.get_value().clone());
                }
                Ok(None) => break,
                Err(_) => return None,
            }
        }
    }
    let mut sheet = Worksheet::new(name.to_string());
    for ((row, col), value) in &values {
        let raw = formulas.remove(&(*row, *col));
        let cell = load_formula_cell(value.clone(), raw.as_deref(), None, summary);
        let _ = sheet.set(*row as usize, *col as usize, cell);
    }
    // 沒有快取值的公式格仍進模型（值為空）；`load_formula_cell` 照舊驗證。
    for ((row, col), raw) in formulas {
        let cell = load_formula_cell(Value::Empty, Some(&raw), None, summary);
        let _ = sheet.set(row as usize, col as usize, cell);
    }
    Some(sheet)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Value;
    use std::path::PathBuf;

    /// `tests/fixtures/xlsb/<name>`（提交的 fixture，測試不生成）。
    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/xlsb")
            .join(name)
    }

    #[test]
    fn xlsb_loads_values_dates_formulas_and_sheet_order() {
        // #127 Seam 1：`issues.xlsb` 是 calamine 的 MIT fixture，六張表；
        // 值型別（數字／字串／布林／日期）與 A1 公式原文照 xlsx 政策映射。
        let (wb, summary) = crate::io::load_workbook_with_truncation(&fixture("issues.xlsb"))
            .expect("issues.xlsb must load through the dispatcher");
        let names: Vec<&str> = wb.sheets.iter().map(|sheet| sheet.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "datatypes",
                "issue2",
                "Sheet1",
                "issue5",
                "issue6",
                "spc_chrs"
            ],
            "sheet names and order must follow the workbook"
        );
        let datatypes = &wb.sheets[0];
        assert_eq!(datatypes.get(0, 0).value, Value::Number(1.0));
        assert_eq!(datatypes.get(1, 0).value, Value::Number(1.5));
        assert_eq!(datatypes.get(2, 0).value, Value::Text("ab".to_string()));
        assert_eq!(datatypes.get(3, 0).value, Value::Bool(false));
        assert_eq!(datatypes.get(4, 0).value, Value::Text("test".to_string()));
        assert_eq!(
            datatypes.get(5, 0).value,
            Value::Date("2016-10-20".to_string()),
            "1900-system Excel serial 42663 is 2016-10-20"
        );
        assert_eq!(
            datatypes.get(2, 0).formula.as_ref().map(|f| f.as_str()),
            Some("=CONCATENATE(\"a\",\"b\")"),
            "formula text gains the model's `=` prefix"
        );
        assert_eq!(
            datatypes.get(3, 0).formula.as_ref().map(|f| f.as_str()),
            Some("=A1>=A2")
        );
        assert_eq!(summary.dropped_formulas, 0);
    }

    #[test]
    fn xlsb_drops_an_unparseable_formula_but_keeps_its_cached_value() {
        // #127 Seam 1：calamine 的 `formula_values.xlsb` 三格都是公式格；
        // `User(_xlfn.CONCAT,…)` 不是引擎語法 → 退回只有值並計數；
        // 另外兩格保留公式原文（補 `=` 頭）與快取值。
        let path = fixture("formula_values.xlsb");
        let (wb, summary) =
            crate::io::load_workbook_with_truncation(&path).expect("formula_values must load");
        let sheet = &wb.sheets[0];
        assert_eq!(sheet.name, "formula_vals");

        assert_eq!(
            sheet.get(0, 0).formula.as_ref().map(|f| f.as_str()),
            Some("=1+2")
        );
        assert_eq!(sheet.get(0, 0).value, Value::Number(3.0));

        assert_eq!(
            sheet.get(1, 0).formula,
            None,
            "an unparseable formula must not reach the model"
        );
        assert_eq!(
            sheet.get(1, 0).value,
            Value::Text("Ab".to_string()),
            "the cached value must survive the dropped formula"
        );

        assert_eq!(
            sheet.get(2, 0).formula.as_ref().map(|f| f.as_str()),
            Some("=ISERROR(1)")
        );
        assert_eq!(sheet.get(2, 0).value, Value::Bool(false));

        assert_eq!(summary.dropped_formulas, 1);
        assert_eq!(
            crate::app::opened_status(&path, &summary),
            format!(
                "已開啟 {}（部分公式未載入 1 格；唯讀格式，存檔請用 :w <檔名>.xlsx）",
                path.display()
            )
        );
    }

    #[test]
    fn xlsb_uses_the_1904_date_system() {
        // #127 Seam 1：`date_1904.xlsb` 的 serial 42735 是 2021-01-01（1904
        // 系統），不是 1900 系統的 2017-01-01。轉換由 calamine 的
        // `ExcelDateTime` 帶入，loader 不再手動加 1462 天。
        let (wb, _) = crate::io::load_workbook_with_truncation(&fixture("date_1904.xlsb"))
            .expect("date_1904.xlsb must load");
        let sheet = &wb.sheets[0];
        assert_eq!(sheet.get(0, 0).value, Value::Date("2021-01-01".to_string()));
        assert_eq!(sheet.get(0, 1).value, Value::Number(15.0));
        assert_eq!(sheet.get(1, 0).value, Value::Date("2021-01-02".to_string()));
        assert_eq!(sheet.get(1, 1).value, Value::Number(16.0));
    }

    #[test]
    fn xlsb_formula_recomputes_after_editing_a_dependency() {
        // #127 Seam 1：A4 `=A1>=A2` 的快取值是 FALSE；把 A1 改成 3 後
        // 走提交接縫的 recalc，A4 必須變 TRUE。
        use crate::model::Cell;

        let (mut wb, _) = crate::io::load_workbook_with_truncation(&fixture("issues.xlsb"))
            .expect("issues.xlsb must load");
        assert_eq!(wb.sheets[0].get(3, 0).value, Value::Bool(false));

        wb.sheets[0]
            .set(0, 0, Cell::from_input("3"))
            .expect("A1 in bounds");
        let mut seed = crate::formula::all_formula_seed(&wb);
        crate::formula::recalc(&mut wb, &mut seed);
        assert_eq!(
            wb.sheets[0].get(3, 0).value,
            Value::Bool(true),
            "=A1>=A2 must recompute against the edited A1"
        );
    }

    #[test]
    fn xlsb_unreadable_sheet_opens_as_an_empty_sheet() {
        // #127 Seam 1：`any_sheets.xlsb` 的 Chart 表讀到一半 `UnexpectedEof`；
        // 該表留空、其他表照常載入，開檔不失敗（xlsb 的 lazy reader 才做得到）。
        let (wb, _) = crate::io::load_workbook_with_truncation(&fixture("any_sheets.xlsb"))
            .expect("a broken sheet must not fail the open");
        let names: Vec<&str> = wb.sheets.iter().map(|sheet| sheet.name.as_str()).collect();
        assert_eq!(names, ["Visible", "Hidden", "VeryHidden", "Chart"]);
        assert_eq!(wb.sheets[0].get(0, 0).value, Value::Number(1.0));
        assert_eq!(wb.sheets[0].get(0, 1).value, Value::Number(2.0));
        assert_eq!(wb.sheets[0].get(2, 1).value, Value::Number(6.0));
        assert_eq!(
            wb.sheets[0].get(4, 0).value,
            Value::Text(
                "This workbook contains 4 sheets: Visible, Hidden, VeryHidden and Chart"
                    .to_string()
            )
        );
        assert_eq!(wb.sheets[1].iter_cells().count(), 0);
        assert_eq!(wb.sheets[2].iter_cells().count(), 0);
        assert_eq!(
            wb.sheets[3].iter_cells().count(),
            0,
            "the unreadable Chart sheet must stay empty"
        );
    }

    #[test]
    fn xlsb_rejects_more_than_32_sheets() {
        // #127 Seam 1：工作表上限沿用模型常數與 xlsx 的訊息；33 表在看格
        // 之前就被拒絕（SheetJS 的 xlsb 值不可靠不影響這條）。
        let err = crate::io::load_workbook_with_truncation(&fixture("sheets33.xlsb"))
            .expect_err("33 sheets must be rejected");
        assert!(
            err.to_string().contains("工作表超過上限 32"),
            "expected the sheet-cap message, got: {err}"
        );
    }

    #[test]
    fn xlsb_sparse_fixture_keeps_only_the_used_cells() {
        // #127 Seam 1：`sparse.xlsb` 的 bounding box 是 10,000 × 702（約 700
        // 萬格），實際只有三格。串流路徑只把這三格寫進模型；`iter_cells`
        // 的格數就是行為證據，dense range 會展開整個矩形並留下七百万個
        // 空位（本測試不量記憶體，形狀由 code review 確認）。
        let (wb, summary) = crate::io::load_workbook_with_truncation(&fixture("sparse.xlsb"))
            .expect("sparse.xlsb must load");
        assert_eq!(wb.sheet_count(), 1);
        let sheet = &wb.sheets[0];
        assert_eq!(sheet.name, "Sparse");
        assert_eq!(sheet.get(0, 0).value, Value::Number(1.0));
        assert_eq!(sheet.get(1, 1).value, Value::Text("mid".to_string()));
        assert_eq!(sheet.get(9_999, 701).value, Value::Number(2.0));
        assert_eq!(
            sheet.iter_cells().count(),
            3,
            "only the three used cells may enter the model"
        );
        assert_eq!(summary, LoadSummary::default());
    }

    #[test]
    fn xlsb_content_survives_saving_as_xlsx_and_reopening() {
        // #127 Seam 1：`:w out.xlsx` 的 loader 層等價——xlsb 載入後全量寫出
        // xlsx，再用 xlsx reader 讀回；工作表順序、值與公式原文都相同。
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        for source in ["issues.xlsb", "formula_values.xlsb"] {
            let (wb, _) = crate::io::load_workbook_with_truncation(&fixture(source))
                .unwrap_or_else(|e| panic!("{source} must load: {e}"));
            let out = std::env::temp_dir().join(format!("excel-rs-xlsb-{nanos}-{source}.xlsx"));
            crate::io::save_workbook(&wb, &out)
                .unwrap_or_else(|e| panic!("{source} must save as xlsx: {e}"));
            let back = crate::io::load_workbook(&out)
                .unwrap_or_else(|e| panic!("{source} xlsx copy must reopen: {e}"));
            assert_eq!(
                back, wb,
                "{source}: values and formula text must survive the xlsx save"
            );
            let _ = std::fs::remove_file(&out);
        }
    }

    #[test]
    fn xlsb_password_protected_file_reports_password() {
        // #127／#125 Seam 1：加密的 xlsb 是 OLE 容器；calamine 回
        // `XlsbError::Password` 後由共用分類升成一級原因，容器矛盾不得
        // 蓋過密碼訊息。讀取器細節留在 payload 供 log。
        let err = crate::io::load_workbook_with_truncation(&fixture("password_protected.xlsb"))
            .expect_err("a password-protected xlsb must not load");
        assert_eq!(err.to_string(), "檔案有密碼保護，無法開啟");
        match err {
            IoError::Password(detail) => assert!(
                detail.contains("Password"),
                "the reader detail must stay in the payload, got: {detail}"
            ),
            other => panic!("expected a password error, got {other:?}"),
        }
    }

    #[test]
    fn xlsb_with_ole_content_reports_a_container_mismatch() {
        // #127／#125 Seam 1：副檔名說 xlsb（ZIP），檔首是 OLE → 讀取器
        // 失敗後由分派層升級成「內容不是 xlsb」。容器判斷留在 `io`，
        // loader 不自己嗅檔首。
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("excel-rs-xlsb-{nanos}-ole-disguised.xlsb"));
        std::fs::write(&path, b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1rest")
            .expect("write OLE-headed .xlsb");
        let err = crate::io::load_workbook_with_truncation(&path)
            .expect_err("OLE content named .xlsb must not load");
        let _ = std::fs::remove_file(&path);

        assert_eq!(err.to_string(), "內容不是 xlsb（副檔名與內容不符？）");
        match err {
            IoError::Mismatch { format, detail } => {
                assert_eq!(format, "xlsb");
                assert!(
                    detail.contains("OLE"),
                    "the container magic must stay in the payload, got: {detail}"
                );
            }
            other => panic!("expected a container mismatch, got {other:?}"),
        }
    }
}
