//! xlsx 串流讀取（#113、ADR-0025）：calamine 的 cells reader 逐格串流。
//!
//! 這是讀取接縫的一個 source（#130）：只提供表名與一次一張表的 Cells；空簿
//! 兜底、`MAX_SHEETS`、單表容忍與摘要合併由 [`crate::load::assemble`] 獨家
//! 負責。
//!
//! - 逐表、逐格串流（`XlsxCellReader::next_cell_with_formula`）：開檔記憶體與
//!   已用格數成正比，不隨最遠兩格的 bounding box 面積展開。串流回的是絕對
//!   位址，直接寫進稀疏 [`Worksheet`]，不再加 range offset。
//! - 公式原文：calamine 存無 `=` 頭（如 `A1+1`），此處補 `=` 為模型形式；
//!   空公式字串視為沒有公式（快取值非空仍是值格）。xlsx 是唯一直接建
//!   [`Formula::new`]、不經過 `load_formula_cell` 的來源（ADR-0025、
//!   ADR-0028 的刻意例外）。
//! - 公式格保留檔案內快取值（重算由提交接縫負責）；快取為空也保留公式格。
//! - 空白 `<c>`（無值、無公式）不進模型。
//! - 非 worksheet 的 sheet（chartsheet／dialogsheet）與任何讀不動的表回
//!   `Err`，`assemble` 留一張同名的空表，開檔不失敗（ADR-0025 的容忍政策）。

use std::io::BufReader;
use std::path::Path;

use calamine::{Reader, Xlsx, XlsxError};

use crate::load::{LoadError, LoadSummary, SheetLoad, Source, data_ref_to_value, open_reader};
use crate::model::{Cell, Formula, Value, Worksheet};

/// `.xlsx` 家族的來源：已開啟的串流 cells reader。
pub(crate) struct XlsxSource {
    xl: Xlsx<BufReader<std::fs::File>>,
}

impl XlsxSource {
    /// 開檔並建立來源；密碼與解析錯誤由共用的 [`open_reader`] 分類。
    pub(crate) fn open(path: &Path) -> Result<Self, LoadError> {
        let xl = open_reader(path, calamine::open_workbook_from_rs, |e| {
            matches!(e, XlsxError::Password)
        })?;
        Ok(Self { xl })
    }
}

impl Source for XlsxSource {
    fn sheet_names(&mut self) -> Vec<String> {
        self.xl.sheet_names()
    }

    fn read_sheet(&mut self, name: &str) -> Result<SheetLoad, LoadError> {
        let mut ws = Worksheet::new(name);
        // 舊 dense 路徑對任何單表讀取錯誤都 `unwrap_or_default()`；這裡回
        // `Err`，`assemble` 留空表，不讓一張表讀不動就讓整個檔案開不起來。
        // 非 worksheet（chartsheet／dialogsheet）沒有 sheetData，也走同一個
        // 分支。
        let mut reader = match self.xl.worksheet_cells_reader(name) {
            Ok(reader) => reader,
            Err(e) => return Err(LoadError::Read(format!("工作表讀取失敗：{e:?}"))),
        };
        loop {
            let cell = match reader.next_cell_with_formula() {
                Ok(Some(cell)) => cell,
                Ok(None) => break,
                // 讀到一半失敗：整張表留空，不保留半套資料。
                Err(e) => return Err(LoadError::Read(format!("工作表讀取失敗：{e:?}"))),
            };
            let (row, col) = (cell.pos.0 as usize, cell.pos.1 as usize);
            let value = data_ref_to_value(&cell.value);
            let cell = match cell.formula.as_deref() {
                Some(formula) if !formula.is_empty() => Cell {
                    formula: Some(Formula::new(if formula.starts_with('=') {
                        formula.to_string()
                    } else {
                        format!("={formula}")
                    })),
                    value,
                },
                // 無公式（含空公式字串）且無值：空白 `<c>`，不進模型。
                _ if value == Value::Empty => continue,
                _ => Cell {
                    formula: None,
                    value,
                },
            };
            let _ = ws.set(row, col, cell);
        }
        Ok(SheetLoad {
            worksheet: ws,
            summary: LoadSummary::default(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::io::save_workbook;
    use crate::load::{LoadSummary, assemble};
    use crate::model::Workbook;

    fn temp_path(name: &str) -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("excel-rs-xlsx-{nanos}-{name}"))
    }

    #[test]
    fn xlsx_source_returns_the_default_summary() {
        // xlsx 沒有 CSV 截斷，也不丟棄公式 → 預設摘要（#130）。
        let path = temp_path("summary.xlsx");
        let mut wb = Workbook::new();
        wb.sheets[0]
            .set(0, 0, Cell::from_input("1"))
            .expect("A1 is in bounds");
        save_workbook(&wb, &path).expect("write xlsx fixture");
        let mut source = XlsxSource::open(&path).expect("open xlsx source");
        let loaded = assemble(&mut source).expect("assemble");
        let _ = std::fs::remove_file(&path);
        assert_eq!(loaded.summary, LoadSummary::default());
        assert_eq!(
            loaded.workbook.sheets[0].get(0, 0).value,
            Value::Number(1.0)
        );
    }
}
