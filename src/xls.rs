//! BIFF（`.xls`／`.xlt`／`.xla`）讀取（#126）：calamine `Xls` 的 dense
//! `worksheet_range` 換算成稀疏 [`Worksheet`]。
//!
//! 與 xlsx 串流路徑（ADR-0025）不同，BIFF 沒有串流 cells API，calamine 在
//! `Xls::new` 就整本解析；本檔只負責把 dense range 的 `start` 偏移換成絕對
//! 位址、把值與公式寫進模型，不在 `io` 成長 loader 程式碼。
//!
//! 政策沿用 xlsx loader：表名與順序照檔、`> MAX_SHEETS` 拒絕、空簿兜底
//! 一張 `Sheet1`。逐表 `worksheet_range` 的錯誤仍留成空表，但 BIFF 在
//! `Xls::new` 就整本解析，實務上單表損壞會讓整個開檔失敗（M4）——這是 xls
//! 結構上做不到單表容忍的誠實結果，不做假的逐表復原。錯誤分級（密碼／
//! 容器不符／通用）由 #125 在分派層與 [`classify_reader_error`] 統一處理，
//! 本檔不複製判斷。

use std::io::BufReader;
use std::path::Path;

use calamine::{Reader, Xls, XlsError};

use crate::io::{IoError, LoadSummary, classify_reader_error, data_to_value, load_formula_cell};
use crate::model::{Cell, MAX_SHEETS, Value, Workbook, Worksheet};

/// 讀取 `.xls`／`.xlt`／`.xla` 成工作簿與載入摘要。
pub(crate) fn load_xls_workbook(path: &Path) -> Result<(Workbook, LoadSummary), IoError> {
    let file = std::fs::File::open(path).map_err(|e| IoError::Read(e.to_string()))?;
    let mut xl: Xls<BufReader<std::fs::File>> =
        calamine::open_workbook_from_rs(BufReader::new(file)).map_err(|e| {
            classify_reader_error(matches!(&e, XlsError::Password), format!("{e:?}"))
        })?;
    let names = xl.sheet_names();
    if names.is_empty() {
        return Ok((Workbook::new(), LoadSummary::default()));
    }
    if names.len() > MAX_SHEETS {
        return Err(IoError::Read(format!("工作表超過上限 {MAX_SHEETS}")));
    }
    let mut out = Workbook { sheets: Vec::new() };
    let mut summary = LoadSummary::default();
    for name in names {
        // 單表讀取失敗留成空表，開檔不失敗（沿用 xlsx loader 的容忍政策）。
        let Ok(range) = xl.worksheet_range(&name) else {
            out.sheets.push(Worksheet::new(name));
            continue;
        };
        // 公式 range 有自己的 `start`（與資料 range 無關）；先換算成絕對位址
        // 再用來與值格 join。
        let formulas = xl.worksheet_formula(&name).unwrap_or_default();
        let mut pending: std::collections::HashMap<(u32, u32), &str> = Default::default();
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
                // 公式原文一律走 `io::load_formula_cell`（空字串已由
                // `used_cells` 略過）：可解析才進模型，否則退回只有值並計數。
                Some(raw) => load_formula_cell(value, Some(raw), None, &mut summary),
                None => Cell {
                    formula: None,
                    value,
                },
            };
            let _ = ws.set(row as usize, col as usize, cell);
        }
        // 快取值為空的公式格也要保留公式（與 xlsx loader 一致）。
        for ((row, col), raw) in pending {
            let cell = load_formula_cell(Value::Empty, Some(raw), None, &mut summary);
            let _ = ws.set(row as usize, col as usize, cell);
        }
        out.sheets.push(ws);
    }
    if out.sheets.is_empty() {
        return Ok((Workbook::new(), summary));
    }
    Ok((out, summary))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::io::{load_workbook, load_workbook_with_truncation};
    use crate::model::{CellError, Formula, Value};

    /// 提交進 repo 的 `.xls` fixture（`tests/fixtures/xls/`）。
    fn fixture(name: &str) -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/xls")
            .join(name)
    }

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
        let wb = load_workbook(&fixture("types.xls")).expect("types.xls must load");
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
        let wb = load_workbook(&fixture("date_1904.xls")).expect("date_1904.xls must load");
        let ws = &wb.sheets[0];
        assert_eq!(ws.get(0, 0).value, Value::Date("2021-01-01".to_string()));
        assert_eq!(ws.get(0, 1).value, Value::Number(15.0));
        assert_eq!(ws.get(1, 0).value, Value::Date("2021-01-02".to_string()));
        assert_eq!(ws.get(1, 1).value, Value::Number(16.0));
    }

    #[test]
    fn xls_merges_formulas_by_absolute_address() {
        // #126 驗收：calamine MIT `xls_formula.xls` 的公式 range 有獨立
        // `start`（資料 (0,0)、公式 (1,0)）；公式須依絕對位址併進 A2:A4，
        // 不是從資料 range 的偏移猜。快取值照檔案呈現。
        let (wb, summary) =
            load_workbook_with_truncation(&fixture("formulas.xls")).expect("must load");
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

    /// 把 `formulas.xls` 第一條公式（A2 `A1*2`）的 token 首 byte 換成
    /// 未定義的 Ptg（0xFF），calamine 會回 `Unrecognised formula ...`
    /// 佔位字串。回傳 temp 檔路徑。
    fn corrupt_first_formula_fixture() -> std::path::PathBuf {
        // A1*2 的 rgce：PtgRef A1、PtgInt 2、PtgMul。
        const TOKENS: &[u8] = &[0x44, 0x00, 0x00, 0x00, 0xC0, 0x1E, 0x02, 0x00, 0x05];
        let mut bytes = std::fs::read(fixture("formulas.xls")).expect("read fixture");
        let at = bytes
            .windows(TOKENS.len())
            .position(|window| window == TOKENS)
            .expect("A1*2 token stream must exist in the fixture");
        bytes[at] = 0xFF;
        let path = std::env::temp_dir().join(format!(
            "excel-rs-xls-unparseable-{}-{}.xls",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::write(&path, bytes).expect("write corrupted fixture");
        path
    }

    #[test]
    fn xls_rejects_more_than_32_sheets() {
        // #126 驗收：33 張表的 BIFF 檔在讀格前就以與 xlsx 相同的訊息拒絕。
        let err = load_workbook(&fixture("sheets33.xls")).expect_err("33 sheets must be rejected");
        assert!(
            err.to_string().contains("工作表超過上限 32"),
            "expected the sheet-cap message, got: {err}"
        );
    }

    #[test]
    fn xls_family_extensions_are_case_insensitive() {
        // #126 驗收：`.XLS` 與 `.xlt`／`.xla` 都走 BIFF loader，內容與原檔
        // 相同（副檔名只影響分派，不影響內容）。
        let expected = load_workbook(&fixture("types.xls")).expect("types.xls must load");
        let bytes = std::fs::read(fixture("types.xls")).expect("read fixture");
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
        let bytes = std::fs::read(fixture("types.xls")).expect("read fixture");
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

    /// 專屬 temp 路徑（測試平行執行，名稱帶奈秒）。
    fn tmp_path(name: &str) -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("excel-rs-xls-{nanos}-{name}"))
    }

    #[test]
    fn xls_unparseable_formula_falls_back_to_the_cached_value() {
        // #126 驗收：非空但解析失敗的公式不進模型，該格退回只有值，並計入
        // 載入摘要；同一張表的其他公式照常保留。
        let path = corrupt_first_formula_fixture();
        let (wb, summary) = load_workbook_with_truncation(&path).expect("open must succeed");
        let _ = std::fs::remove_file(&path);

        assert_eq!(summary.dropped_formulas, 1);
        let ws = &wb.sheets[0];
        assert_eq!(
            ws.get(1, 0),
            Cell {
                formula: None,
                value: Value::Number(20.0),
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
        let err = load_workbook(&fixture("password_protected.xls"))
            .expect_err("password-protected xls must not load");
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
            IoError::Mismatch { format, detail } => {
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
        let mut bytes = std::fs::read(fixture("types.xls")).expect("read fixture");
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
