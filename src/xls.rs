//! BIFF（`.xls`／`.xlt`／`.xla`）讀取（#126）：calamine `Xls` 的 dense
//! `worksheet_range` 換算成稀疏 [`Worksheet`]。
//!
//! 這是讀取接縫的一個 source（#130）：只提供表名與一次一張表的 Cells；組裝
//! 政策（空簿兜底、`MAX_SHEETS`、單表容忍、摘要合併）由
//! [`crate::load::assemble`] 獨家負責。BIFF 沒有串流 cells API，calamine 在
//! `Xls::new` 就整本解析；逐表 `worksheet_range` 的錯誤由 source 回 `Err`，
//! 但實務上單表損壞會讓整個開檔失敗（M4）——這是 xls 結構上做不到單表容忍
//! 的誠實結果，不做假的逐表復原。錯誤分級（密碼／容器不符／通用）由 #125
//! 在分派層與共用的 [`open_reader`] 統一處理，本檔不複製判斷。
//!
//! 公式：xls 的 calamine 原文不帶 `=`，一律走 [`load_formula_cell`] 這道
//! 非 xlsx 的唯一守門。
//!
//! 合併：calamine 在 `Xls::new` 已解析 `MERGEDCELLS`，source 只取回原始矩形
//! （[`SheetLoad::merges`]）並交給 `assemble` 驗證／降級／套用（ADR-0029、
//! ADR-0038）；讀不到時值照常載入並計入摘要（#174）。

use std::collections::HashMap;
use std::io::BufReader;
use std::path::Path;

use calamine::{Reader, Xls, XlsError};

use crate::load::{
    LoadError, LoadSummary, MergeSupport, SheetLoad, Source, StyleSupport, data_to_value,
    dimensions_to_merges, load_formula_cell, open_reader,
};
use crate::model::{Cell, CellStyle, Value, Worksheet};

/// `.xls`／`.xlt`／`.xla` 的來源：已開啟、整本解析完的 BIFF reader。
pub(crate) struct XlsSource {
    xl: Xls<BufReader<std::fs::File>>,
}

impl XlsSource {
    /// 開檔並建立來源；密碼與解析錯誤由共用的 [`open_reader`] 分類。
    pub(crate) fn open(path: &Path) -> Result<Self, LoadError> {
        let xl = open_reader(path, calamine::open_workbook_from_rs, |e| {
            matches!(e, XlsError::Password)
        })?;
        Ok(Self { xl })
    }
}

impl Source for XlsSource {
    /// 合併：calamine 在開檔時已解析 BIFF 的 `MERGEDCELLS`（#174、ADR-0041）。
    fn merge_support(&self) -> MergeSupport {
        MergeSupport::Reads
    }

    /// 填色：xls reader 沒有樣式 API（#200）。
    fn style_support(&self) -> StyleSupport {
        StyleSupport::Unavailable
    }

    fn sheet_names(&mut self) -> Vec<String> {
        self.xl.sheet_names()
    }

    fn read_sheet(&mut self, name: &str) -> Result<SheetLoad, LoadError> {
        // 單表讀取失敗回 `Err`；`assemble` 留一張同名的空表（容忍政策）。
        let range = match self.xl.worksheet_range(name) {
            Ok(range) => range,
            Err(_) => return Err(LoadError::Sheet),
        };
        let mut summary = LoadSummary::default();
        // 公式 range 有自己的 `start`（與資料 range 無關）；先換算成絕對位址
        // 再用來與值格 join。
        let formulas = self.xl.worksheet_formula(name).unwrap_or_default();
        let mut pending: HashMap<(u32, u32), &str> = Default::default();
        if let Some((start_row, start_col)) = formulas.start() {
            for (row, col, raw) in formulas.used_cells() {
                pending.insert(
                    (start_row + row as u32, start_col + col as u32),
                    raw.as_str(),
                );
            }
        }
        let mut ws = Worksheet::new(name);
        let start = range.start();
        for (row, col, data) in range.used_cells() {
            let value = data_to_value(data);
            let Some((start_row, start_col)) = start else {
                continue;
            };
            let (row, col) = (start_row + row as u32, start_col + col as u32);
            let cell = match pending.remove(&(row, col)) {
                // 公式原文一律走 `load::load_formula_cell`（空字串已由
                // `used_cells` 略過）：可解析才進模型，否則退回只有值並計數。
                Some(raw) => load_formula_cell(value, Some(raw), None, &mut summary),
                None => Cell {
                    formula: None,
                    value,
                    style: CellStyle {
                        fill: None,
                        font_colour: None,
                        alignment: None,
                    },
                },
            };
            let _ = ws.set(row as usize, col as usize, cell);
        }
        // 快取值為空的公式格也要保留公式（與 xlsx loader 一致）。
        for ((row, col), raw) in pending {
            let cell = load_formula_cell(Value::Empty, Some(raw), None, &mut summary);
            let _ = ws.set(row as usize, col as usize, cell);
        }
        // 合併：calamine 在 `Xls::new` 就解析好，這裡只取回原始矩形；套用與
        // 降級政策在 `assemble`（ADR-0029）。讀不到（例如表名對不上）不讓
        // 這張表失敗，值照常回傳並在摘要計數（#174）。
        let merges = match self.xl.merge_cells_by_sheet_name(name) {
            Ok(dimensions) => dimensions_to_merges(dimensions),
            Err(_) => {
                summary.merges.read_failures += 1;
                Vec::new()
            }
        };
        Ok(SheetLoad {
            worksheet: ws,
            summary,
            merges,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::io::{load_workbook, load_workbook_with_summary};
    use crate::load::Loaded;
    use crate::model::{CellError, CellStyle, Formula, MergeRect, Value, Workbook};
    use crate::test_support::{
        assert_formula_references, committed_fixture, corrupt_xls_formula_fixture, tmp_path,
    };

    fn sheet_names(workbook: &Workbook) -> Vec<&str> {
        workbook
            .sheets
            .iter()
            .map(|sheet| sheet.name.as_str())
            .collect()
    }

    #[test]
    fn xls_loads_known_cell_types_and_sheet_order() {
        // #126 驗收：SheetJS 產生的已知內容檔（數值／文字／布林／錯誤）與
        // 多表名稱、順序；空表留成空表。期望值是 fixture 的輸入內容，不是
        // 從程式重算。
        let wb = load_workbook(&committed_fixture("xls/types.xls")).expect("types.xls must load");
        assert_eq!(sheet_names(&wb), ["Sheet1", "Other", "Empty"]);

        let ws = &wb.sheets[0];
        assert_eq!(ws.get(0, 0).value, Value::Text("num".to_string()));
        assert_eq!(ws.get(0, 1).value, Value::Number(42.0));
        assert_eq!(ws.get(1, 0).value, Value::Text("str".to_string()));
        assert_eq!(ws.get(1, 1).value, Value::Text("hello".to_string()));
        assert_eq!(ws.get(2, 0).value, Value::Text("bool".to_string()));
        assert_eq!(ws.get(2, 1).value, Value::Bool(true));
        assert_eq!(ws.get(3, 0).value, Value::Text("err".to_string()));
        assert_eq!(ws.get(3, 1).value, Value::Error(CellError::Div0));

        assert_eq!(
            wb.sheets[1].get(0, 0).value,
            Value::Text("second".to_string())
        );
        assert_eq!(wb.sheets[1].get(0, 1).value, Value::Number(7.0));
        assert_eq!(
            wb.sheets[2].iter_cells().count(),
            0,
            "an empty sheet must stay empty"
        );
    }

    #[test]
    fn xls_maps_1904_dates_without_a_four_year_shift() {
        // #126 驗收：1904 日期系統（calamine 的 MIT `date_1904.xls`）。
        // 序號 42735 在 1904 系統是 2021-01-01；若誤用 1900 基準會差 1462 天。
        let wb = load_workbook(&committed_fixture("xls/date_1904.xls"))
            .expect("date_1904.xls must load");
        let ws = &wb.sheets[0];
        assert_eq!(ws.get(0, 0).value, Value::Date("2021-01-01".to_string()));
        assert_eq!(ws.get(0, 1).value, Value::Number(15.0));
        assert_eq!(ws.get(1, 0).value, Value::Date("2021-01-02".to_string()));
        assert_eq!(ws.get(1, 1).value, Value::Number(16.0));
    }

    #[test]
    fn xls_merge_fixture_loads_regions_and_anchor_values() {
        // #174：calamine MIT `merge_cells.xls` 的合併與錨點內容。期待值是
        // fixture 的輸入（上游 `test_xls_merge_cells_by_sheet_name`），不是
        // 從 reader 反推。
        let Loaded {
            workbook: wb,
            summary,
            merge_support,
            ..
        } = load_workbook_with_summary(&committed_fixture("xls/merge_cells.xls"))
            .expect("merge_cells.xls must load");
        assert_eq!(merge_support, MergeSupport::Reads);
        assert_eq!(summary.merges.read_failures, 0);
        assert_eq!(sheet_names(&wb), ["Sheet1"]);

        let ws = &wb.sheets[0];
        assert_eq!(
            ws.merges(),
            &[
                MergeRect::new(0, 0, 0, 1),
                MergeRect::new(1, 0, 3, 0),
                MergeRect::new(1, 1, 3, 3),
            ],
            "xls merge rectangles are 0-based inclusive"
        );
        // 錨點內容是 fixture 的輸入；覆蓋格在套用後必須是空格。
        for (row, col, text) in [
            (0, 0, "Row Merge"),
            (1, 0, "Column Merge"),
            (1, 1, "Chunk Merged"),
            (0, 2, "Not Merged"),
        ] {
            assert_eq!(
                ws.get(row, col).value,
                Value::Text(text.to_string()),
                "{row},{col}"
            );
        }
        for (row, col) in [(0, 1), (2, 0), (3, 0), (2, 1), (3, 3)] {
            assert_eq!(
                ws.get(row, col),
                Cell::default(),
                "covered cell {row},{col} must stay empty"
            );
        }
        assert_eq!(ws.iter_cells().count(), 4);
        assert_eq!(ws.used_range(), Some((0, 0, 3, 3)));
    }

    #[test]
    fn xls_merges_formulas_by_absolute_address() {
        // #126 驗收：calamine MIT `xls_formula.xls` 的公式 range 有獨立
        // `start`（資料 (0,0)、公式 (1,0)）；公式須依絕對位址併進 A2:A4，
        // 不是從資料 range 的偏移猜。快取值照檔案呈現。
        let Loaded {
            workbook: wb,
            summary,
            ..
        } = load_workbook_with_summary(&committed_fixture("xls/formulas.xls")).expect("must load");
        assert_eq!(summary.dropped_formulas, 0);

        let ws = &wb.sheets[0];
        for (row, value) in [(0, 10.0), (1, 20.0), (2, 110.0), (3, 65.0)] {
            assert_eq!(ws.get(row, 0).value, Value::Number(value), "A{}", row + 1);
        }
        assert_eq!(
            ws.get(1, 0),
            Cell {
                formula: Some(Formula::new("=A1*2")),
                value: Value::Number(20.0),
                style: CellStyle {
                    fill: None,
                    font_colour: None,
                    alignment: None
                },
            }
        );
        assert_eq!(
            ws.get(2, 0).formula.as_ref().map(|f| f.as_str()),
            Some("=2*Sheet2!A1"),
            "cross-sheet formula must keep calamine's A1 text with an = prefix"
        );
        assert_eq!(
            ws.get(3, 0).formula.as_ref().map(|f| f.as_str()),
            Some("=A1+Sheet2!A1")
        );
        assert_eq!(wb.sheets[1].get(0, 0).value, Value::Number(55.0));
        assert_eq!(wb.sheets[1].get(0, 0).formula, None);
    }

    #[test]
    fn xls_formulas_beyond_z_keep_exact_references() {
        // #160：0.36.1 把 ≥ AA 的欄參照重建錯（`AA1` → `UTM1`）。期待值來自
        // fixture 的輸入，不是 reader 目前的輸出。
        let Loaded {
            workbook: wb,
            summary,
            ..
        } = load_workbook_with_summary(&committed_fixture("xls/formula_columns_beyond_z.xls"))
            .expect("formula_columns_beyond_z.xls must load");
        assert_eq!(summary.dropped_formulas, 0);

        let ws = &wb.sheets[0];
        assert_eq!(
            ws.get(0, 0).formula.as_ref().map(|f| f.as_str()),
            Some("=SUM(AA1:AA3)")
        );
        assert_eq!(
            ws.get(1, 0).formula.as_ref().map(|f| f.as_str()),
            Some("=AA1+AB1")
        );
        let aa = 26; // AA 欄（A = 0）
        for (row, value) in [(0, 1.0), (1, 2.0), (2, 3.0)] {
            assert_eq!(ws.get(row, aa).value, Value::Number(value), "AA{}", row + 1);
        }
    }

    #[test]
    fn xls_truncated_ptgexp_opens_without_panic() {
        // #160：0.36.1 對截斷的 `PtgExp` operand 直接 panic（上游 #707，0.37.0
        // 修）；master 不再 panic，這份 fixture 的 22 條格公式全部解析得動，
        // 所以 dropped_formulas 仍是 0。格數與唯一公式是 fixture 的輸入事實。
        let Loaded {
            workbook: wb,
            summary,
            ..
        } = load_workbook_with_summary(&committed_fixture("xls/ptgexp_truncated_operand.xls"))
            .expect("ptgexp_truncated_operand.xls must open");
        assert_eq!(summary.dropped_formulas, 0);
        assert_eq!(wb.sheet_count(), 1);
        let ws = &wb.sheets[0];
        assert_eq!(ws.name, "Tab 1");
        assert_eq!(ws.iter_cells().count(), 66);
        assert_eq!(
            ws.get(23, 0).formula.as_ref().map(|f| f.as_str()),
            Some("=CELL(\"filename\")")
        );
    }

    #[test]
    fn xls_formula_references_match_upstream() {
        // #160：期待清單逐字抄自上游 `tests/test.rs::test_xls_formula_references`
        // （calamine `57011cf6`）。fixture 把公式放在 D 欄；快取值在
        // A/B 與 D 欄，重算必須得到同樣的值。
        const EXPECTED: [&str; 16] = [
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
            "Sheet2!B2",
            "Sheet2!$B2",
            "SUM(Sheet2!A1:B2)",
            "SUM(Sheet2!$A$1:$B$2)",
            "SUM(Sheet2!$A1:B$2)",
        ];
        let Loaded {
            workbook: mut wb,
            summary,
            ..
        } = load_workbook_with_summary(&committed_fixture("xls/formula_references.xls"))
            .expect("formula_references.xls must load");
        assert_eq!(summary.dropped_formulas, 0);
        assert_formula_references(&mut wb, 0, 3, &EXPECTED);
    }

    #[test]
    fn xls_rejects_more_than_32_sheets() {
        // #126 驗收：33 張表的 BIFF 檔在讀格前就以與 xlsx 相同的訊息拒絕。
        let err = load_workbook(&committed_fixture("xls/sheets33.xls"))
            .expect_err("33 sheets must be rejected");
        assert!(
            err.to_string().contains("工作表超過上限 32"),
            "expected the sheet-cap message, got: {err}"
        );
    }

    #[test]
    fn xls_family_extensions_are_case_insensitive() {
        // #126 驗收：`.XLS` 與 `.xlt`／`.xla` 都走 BIFF loader，內容與原檔
        // 相同（副檔名只影響分派，不影響內容）。
        let expected =
            load_workbook(&committed_fixture("xls/types.xls")).expect("types.xls must load");
        let bytes = std::fs::read(committed_fixture("xls/types.xls")).expect("read fixture");
        for name in ["DATA.XLS", "SHEET.XLT", "ADDIN.xla"] {
            let path = tmp_path(name);
            std::fs::write(&path, &bytes).expect("write copy");
            let back = load_workbook(&path).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(back, expected, "{name} must open like the .xls source");
            let _ = std::fs::remove_file(&path);
        }
    }

    #[test]
    fn xls_corrupt_sheet_fails_the_whole_open() {
        // #126／M4：calamine 的 `Xls::new` 一次解析整本；單張表損壞是整檔
        // 開檔失敗，不是留空表。把第一張表的 Dimensions 記錄長度改成 12
        // （合法值是 10 或 14），`Xls::new` 回 `Len`。這是誠實結果，不做
        // xls 結構上做不到的單表容忍。
        let bytes = std::fs::read(committed_fixture("xls/types.xls")).expect("read fixture");
        let dimensions = [0x00, 0x02, 0x0E, 0x00];
        let at = bytes
            .windows(dimensions.len())
            .position(|window| window == dimensions)
            .expect("Dimensions record must exist in the fixture");
        let mut corrupt = bytes;
        corrupt[at + 2..at + 4].copy_from_slice(&[0x0C, 0x00]);
        let path = tmp_path("corrupt-sheet.xls");
        std::fs::write(&path, corrupt).expect("write corrupt copy");
        let err = load_workbook(&path).expect_err("a corrupt sheet must fail the whole open");
        let _ = std::fs::remove_file(&path);
        assert!(
            !err.to_string().is_empty(),
            "the open failure must keep a user-visible message"
        );
    }

    #[test]
    fn xls_unparseable_formula_falls_back_to_the_cached_value() {
        // #126 驗收：非空但解析失敗的公式不進模型，該格退回只有值，並計入
        // 載入摘要；同一張表的其他公式照常保留。
        let path = corrupt_xls_formula_fixture("unparseable.xls");
        let Loaded {
            workbook: wb,
            summary,
            ..
        } = load_workbook_with_summary(&path).expect("open must succeed");
        let _ = std::fs::remove_file(&path);

        assert_eq!(summary.dropped_formulas, 1);
        let ws = &wb.sheets[0];
        assert_eq!(
            ws.get(1, 0),
            Cell {
                formula: None,
                value: Value::Number(20.0),
                style: CellStyle {
                    fill: None,
                    font_colour: None,
                    alignment: None
                },
            },
            "the unparseable formula's cell must keep only its cached value"
        );
        assert_eq!(
            ws.get(2, 0).formula.as_ref().map(|f| f.as_str()),
            Some("=2*Sheet2!A1"),
            "other formulas on the same sheet must survive"
        );
    }

    #[test]
    fn xls_password_protected_file_reports_password() {
        // #126 驗收（#125 分級）：BIFF 的 FilePass 由 calamine 回
        // `XlsError::Password`，loader 升成一級密碼訊息，細節留在 payload。
        let err = load_workbook(&committed_fixture("xls/password_protected.xls"))
            .expect_err("password-protected xls must not load");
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
    fn xls_with_zip_content_reports_a_container_mismatch() {
        // #126 驗收（#125 分級）：`.xls` 內容其實是 ZIP（xlsx）時，分派層的
        // 容器矛盾把通用解析失敗升級成「內容不是 xls」；細節只進 log。
        let source = tmp_path("source.xlsx");
        crate::io::save_workbook(&Workbook::new(), &source).expect("write xlsx source");
        let bytes = std::fs::read(&source).expect("read xlsx source");
        let disguised = tmp_path("disguised.xls");
        std::fs::write(&disguised, bytes).expect("write ZIP-disguised xls");
        let err = load_workbook(&disguised).expect_err("ZIP content named .xls must not load");
        let _ = std::fs::remove_file(&source);
        let _ = std::fs::remove_file(&disguised);

        assert_eq!(err.to_string(), "內容不是 xls（副檔名與內容不符？）");
        match err {
            LoadError::Mismatch { format, detail } => {
                assert_eq!(format, "xls");
                assert!(
                    detail.contains("ZIP"),
                    "the container magic must stay in the payload, got: {detail}"
                );
            }
            other => panic!("expected a container mismatch, got {other:?}"),
        }
    }

    #[test]
    fn xls_empty_workbook_falls_back_to_a_sheet1() {
        // #126：沒有 BoundSheet8 的 BIFF 檔 calamine 開得起來但 `sheet_names()`
        // 是空的；沿用 xlsx loader 的兜底，回一張空的 `Sheet1`，不是零表簿。
        let mut bytes = std::fs::read(committed_fixture("xls/types.xls")).expect("read fixture");
        let mut patched = 0;
        let mut offset = 0;
        while offset + 4 <= bytes.len() {
            if bytes[offset..offset + 2] == [0x85, 0x00] {
                let len = u16::from_le_bytes([bytes[offset + 2], bytes[offset + 3]]) as usize;
                if (6..=40).contains(&len) && offset + 4 + len <= bytes.len() {
                    // 把 BoundSheet8 換成未定義記錄：工作表清單變空。
                    bytes[offset..offset + 2].copy_from_slice(&[0x00, 0x00]);
                    patched += 1;
                }
            }
            offset += 1;
        }
        assert!(patched > 0, "fixture must contain BoundSheet8 records");
        let path = tmp_path("no-sheets.xls");
        std::fs::write(&path, bytes).expect("write zero-sheet fixture");
        let wb = load_workbook(&path).expect("a zero-sheet BIFF must still open");
        let _ = std::fs::remove_file(&path);

        assert_eq!(wb.sheet_count(), 1);
        assert_eq!(wb.sheets[0].name, "Sheet1");
        assert_eq!(wb.sheets[0].iter_cells().count(), 0);
    }
}
