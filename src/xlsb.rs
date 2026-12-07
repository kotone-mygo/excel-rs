//! `.xlsb` 串流讀取（#127）：calamine 的 cells reader 跑兩趟，以絕對位址 join。
//!
//! 這是讀取接縫的一個 source（#130）：只提供表名與一次一張表的 Cells；空簿
//! 兜底、`MAX_SHEETS`、單表容忍與摘要合併由 [`crate::load::assemble`] 獨家
//! 負責。
//!
//! - 值：`next_cell` 逐格串流（`BrtRowHdr` 給絕對列、記錄本文給絕對欄），
//!   直接寫進稀疏 [`crate::model::Worksheet`]，不建構 `worksheet_range` 的
//!   dense buffer（ADR-0025 的同一條規則）。
//! - 公式：同一張表第二次開 cells reader，`next_formula` 只吐公式格；
//!   以 `(row, col)` 對回值格後交給 [`crate::load::load_formula_cell`] 這道
//!   唯一守門。沒有快取值的公式格仍保留（值為空）。
//! - 讀不動的表回 `Err`，`assemble` 留一張同名的空表；`.xlsb` 是唯讀格式
//!   （#124）。錯誤分級（密碼／容器不符／通用）由 #125 在分派層與共用的
//!   [`crate::load::open_reader`] 統一處理，這裡不複製判斷。

use std::collections::HashMap;
use std::io::BufReader;
use std::path::Path;

use calamine::{Reader, Xlsb, XlsbError};

use crate::load::{
    LoadError, LoadSummary, MergeSupport, SheetLoad, Source, StyleSupport, data_ref_to_value,
    load_formula_cell, open_reader,
};
use crate::model::{Value, Worksheet};

/// `.xlsb` 的來源：已開啟、兩趟串流的 cells reader。
pub(crate) struct XlsbSource {
    xl: Xlsb<BufReader<std::fs::File>>,
}

impl XlsbSource {
    /// 開檔並建立來源；密碼與解析錯誤由共用的 [`open_reader`] 分類。
    pub(crate) fn open(path: &Path) -> Result<Self, LoadError> {
        let xl = open_reader(path, calamine::open_workbook_from_rs, |e| {
            matches!(e, XlsbError::Password)
        })?;
        Ok(Self { xl })
    }

    /// 讀一張表：值與公式各開一次 cells reader，以絕對位址 join。
    ///
    /// 兩趟都直接消費串流，不呼叫 `worksheet_range`／`worksheet_formula`；
    /// 任何一趟讀到錯誤就回 `None`（整張表留空），不保留半套資料。
    fn read_sheet_two_pass(&mut self, name: &str, summary: &mut LoadSummary) -> Option<Worksheet> {
        let mut values: HashMap<(u32, u32), Value> = HashMap::new();
        {
            let mut reader = self.xl.worksheet_cells_reader(name).ok()?;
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
            let mut reader = self.xl.worksheet_cells_reader(name).ok()?;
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
        let mut sheet = Worksheet::new(name);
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
}

impl Source for XlsbSource {
    /// 合併：xlsb 沒有合併 API（ADR-0038 §2、ADR-0041）。
    fn merge_support(&self) -> MergeSupport {
        MergeSupport::Unavailable
    }

    /// 填色：xlsb 沒有樣式 API（#200）。
    fn style_support(&self) -> StyleSupport {
        StyleSupport::Unavailable
    }

    fn sheet_names(&mut self) -> Vec<String> {
        self.xl.sheet_names()
    }

    fn read_sheet(&mut self, name: &str) -> Result<SheetLoad, LoadError> {
        let mut summary = LoadSummary::default();
        let worksheet = self
            .read_sheet_two_pass(name, &mut summary)
            .ok_or(LoadError::Sheet)?;
        Ok(SheetLoad {
            worksheet,
            summary,
            // xlsb 沒有合併 API（ADR-0038 §2）：維持不讀。
            merges: Vec::new(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::load::{Loaded, MergeSummary};
    use crate::model::Value;
    use crate::test_support::{assert_formula_references, committed_fixture};

    #[test]
    fn xlsb_reads_no_merges() {
        // #174：xlsb 沒有 merge API，維持不讀；摘要也沒有任何合併計數。
        let Loaded {
            workbook: wb,
            summary,
            merge_support,
            ..
        } = crate::io::load_workbook_with_summary(&committed_fixture("xlsb/sparse.xlsb"))
            .expect("sparse.xlsb must load");
        assert_eq!(merge_support, MergeSupport::Unavailable);
        assert!(
            wb.sheets.iter().all(|sheet| sheet.merges().is_empty()),
            "xlsb must not invent merged regions"
        );
        assert_eq!(summary.merges, MergeSummary::default());
    }

    #[test]
    fn xlsb_loads_values_dates_formulas_and_sheet_order() {
        // #127 Seam 1：`issues.xlsb` 是 calamine 的 MIT fixture，六張表；
        // 值型別（數字／字串／布林／日期）與 A1 公式原文照 xlsx 政策映射。
        let Loaded {
            workbook: wb,
            summary,
            ..
        } = crate::io::load_workbook_with_summary(&committed_fixture("xlsb/issues.xlsb"))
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
        // #161：fixture 的 token 串最後是 PtgGt（0x0D），MS-XLSB 定義為 `>`；
        // 舊的 `>=` 是 calamine 0.36.1 的 transposed mapping（上游 #712 修掉），
        // 不是 fixture 的原文。
        assert_eq!(
            datatypes.get(3, 0).formula.as_ref().map(|f| f.as_str()),
            Some("=A1>A2")
        );
        assert_eq!(summary.dropped_formulas, 0);
    }

    #[test]
    fn xlsb_keeps_a_future_function_formula_with_its_cached_value() {
        // #127 Seam 1 → #159：calamine 的 `formula_values.xlsb` 三格都是公式格；
        // `User(_xlfn.CONCAT,…)` 現在解析得過（函數名可帶 `_xlfn.` 前綴），
        // 依 ADR-0033 保留原文與快取值、不計入 dropped_formulas。真正的解析
        // 失敗路徑仍由 xls／ods 的 fixtures 覆蓋。
        let path = committed_fixture("xlsb/formula_values.xlsb");
        let Loaded {
            workbook: wb,
            summary,
            ..
        } = crate::io::load_workbook_with_summary(&path).expect("formula_values must load");
        let sheet = &wb.sheets[0];
        assert_eq!(sheet.name, "formula_vals");

        assert_eq!(
            sheet.get(0, 0).formula.as_ref().map(|f| f.as_str()),
            Some("=1+2")
        );
        assert_eq!(sheet.get(0, 0).value, Value::Number(3.0));

        assert_eq!(
            sheet.get(1, 0).formula.as_ref().map(|f| f.as_str()),
            Some("=User(_xlfn.CONCAT,\"A\",\"b\")"),
            "a parseable future-function formula must reach the model unchanged"
        );
        assert_eq!(
            sheet.get(1, 0).value,
            Value::Text("Ab".to_string()),
            "the cached value must survive load"
        );

        assert_eq!(
            sheet.get(2, 0).formula.as_ref().map(|f| f.as_str()),
            Some("=ISERROR(1)")
        );
        assert_eq!(sheet.get(2, 0).value, Value::Bool(false));

        assert_eq!(summary.dropped_formulas, 0);
    }

    #[test]
    fn xlsb_formula_references_match_upstream() {
        // #160：期待清單逐字抄自上游 `tests/test.rs::test_xlsb_formula_references`
        // （calamine `57011cf6`）。fixture 把公式放在 D 欄；0.36.1 的同一份
        // fixture 會把欄參照重建錯，這個測試守住 #776。
        const EXPECTED: [&str; 14] = [
            "A1",
            "$A$1",
            "$A1",
            "A$1",
            "SUM(A1:B2)",
            "SUM($A$1:$B$2)",
            "SUM($A1:B$2)",
            "Sheet2!A1",
            "Sheet2!$A$1",
            "Sheet2!$A1",
            "Sheet2!A$1",
            "SUM(Sheet2!A1:B2)",
            "SUM(Sheet2!$A$1:$B$2)",
            "SUM(Sheet2!$A1:B$2)",
        ];
        let Loaded {
            workbook: mut wb,
            summary,
            ..
        } = crate::io::load_workbook_with_summary(&committed_fixture(
            "xlsb/formula_references.xlsb",
        ))
        .expect("formula_references.xlsb must load");
        assert_eq!(summary.dropped_formulas, 0);
        assert_formula_references(&mut wb, 0, 3, &EXPECTED);
    }

    #[test]
    fn xlsb_uses_the_1904_date_system() {
        // #127 Seam 1：`date_1904.xlsb` 的 serial 42735 是 2021-01-01（1904
        // 系統），不是 1900 系統的 2017-01-01。轉換由 calamine 的
        // `ExcelDateTime` 帶入，loader 不再手動加 1462 天。
        let Loaded { workbook: wb, .. } =
            crate::io::load_workbook_with_summary(&committed_fixture("xlsb/date_1904.xlsb"))
                .expect("date_1904.xlsb must load");
        let sheet = &wb.sheets[0];
        assert_eq!(sheet.get(0, 0).value, Value::Date("2021-01-01".to_string()));
        assert_eq!(sheet.get(0, 1).value, Value::Number(15.0));
        assert_eq!(sheet.get(1, 0).value, Value::Date("2021-01-02".to_string()));
        assert_eq!(sheet.get(1, 1).value, Value::Number(16.0));
    }

    #[test]
    fn xlsb_formula_recomputes_after_editing_a_dependency() {
        // #127 Seam 1：A4 `=A1>A2` 的快取值是 FALSE；把 A1 改成 3 後
        // 走提交接縫的 recalc，A4 必須變 TRUE。
        use crate::model::Cell;

        let Loaded {
            workbook: mut wb, ..
        } = crate::io::load_workbook_with_summary(&committed_fixture("xlsb/issues.xlsb"))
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
            "=A1>A2 must recompute against the edited A1"
        );
    }

    #[test]
    fn xlsb_unreadable_sheet_opens_as_an_empty_sheet() {
        // #127 Seam 1：`any_sheets.xlsb` 的 Chart 表讀到一半 `UnexpectedEof`；
        // 該表留空、其他表照常載入，開檔不失敗（xlsb 的 lazy reader 才做得到）。
        let Loaded { workbook: wb, .. } =
            crate::io::load_workbook_with_summary(&committed_fixture("xlsb/any_sheets.xlsb"))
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
        let err = crate::io::load_workbook_with_summary(&committed_fixture("xlsb/sheets33.xlsb"))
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
        let Loaded {
            workbook: wb,
            summary,
            ..
        } = crate::io::load_workbook_with_summary(&committed_fixture("xlsb/sparse.xlsb"))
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
            let Loaded { workbook: wb, .. } = crate::io::load_workbook_with_summary(
                &committed_fixture(&format!("xlsb/{source}")),
            )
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
        let err = crate::io::load_workbook_with_summary(&committed_fixture(
            "xlsb/password_protected.xlsb",
        ))
        .expect_err("a password-protected xlsb must not load");
        assert_eq!(err.to_string(), "檔案有密碼保護，無法開啟");
        match err {
            LoadError::Password(detail) => assert!(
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
        let err = crate::io::load_workbook_with_summary(&path)
            .expect_err("OLE content named .xlsb must not load");
        let _ = std::fs::remove_file(&path);

        assert_eq!(err.to_string(), "內容不是 xlsb（副檔名與內容不符？）");
        match err {
            LoadError::Mismatch { format, detail } => {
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
