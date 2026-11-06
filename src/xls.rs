//! BIFF（`.xls`／`.xlt`／`.xla`）讀取（#126）：calamine `Xls` 的 dense
//! `worksheet_range` 換算成稀疏 [`Worksheet`]。
//!
//! 與 xlsx 串流路徑（ADR-0025）不同，BIFF 沒有串流 cells API，calamine 在
//! `Xls::new` 就整本解析；本檔只負責把 dense range 的 `start` 偏移換成絕對
//! 位址、把值與公式寫進模型，不在 `io` 成長 loader 程式碼。
//!
//! 政策沿用 xlsx loader：表名與順序照檔、`> MAX_SHEETS` 拒絕、單表讀不動
//! 留空表、空簿兜底一張 `Sheet1`。

use std::io::BufReader;
use std::path::Path;

use calamine::{Reader, Xls};

use crate::io::{IoError, LoadSummary, data_to_value};
use crate::model::{Cell, MAX_SHEETS, Workbook, Worksheet};

/// 讀取 `.xls`／`.xlt`／`.xla` 成工作簿與載入摘要。
pub(crate) fn load_xls_workbook(path: &Path) -> Result<(Workbook, LoadSummary), IoError> {
    let file = std::fs::File::open(path).map_err(|e| IoError::Read(e.to_string()))?;
    let mut xl: Xls<BufReader<std::fs::File>> =
        calamine::open_workbook_from_rs(BufReader::new(file))
            .map_err(|e| IoError::Parse(format!("{e:?}")))?;
    let names = xl.sheet_names();
    if names.is_empty() {
        return Ok((Workbook::new(), LoadSummary::default()));
    }
    if names.len() > MAX_SHEETS {
        return Err(IoError::Read(format!("工作表超過上限 {MAX_SHEETS}")));
    }
    let mut out = Workbook { sheets: Vec::new() };
    for name in names {
        // 單表讀取失敗留成空表，開檔不失敗（沿用 xlsx loader 的容忍政策）。
        let Ok(range) = xl.worksheet_range(&name) else {
            out.sheets.push(Worksheet::new(name));
            continue;
        };
        let mut ws = Worksheet::new(name);
        let start = range.start();
        for (row, col, data) in range.used_cells() {
            let value = data_to_value(data);
            let Some((start_row, start_col)) = start else {
                continue;
            };
            let (row, col) = (start_row + row as u32, start_col + col as u32);
            let _ = ws.set(
                row as usize,
                col as usize,
                Cell {
                    formula: None,
                    value,
                },
            );
        }
        out.sheets.push(ws);
    }
    if out.sheets.is_empty() {
        return Ok((Workbook::new(), LoadSummary::default()));
    }
    Ok((out, LoadSummary::default()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::io::load_workbook;
    use crate::model::{CellError, Value};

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
}
