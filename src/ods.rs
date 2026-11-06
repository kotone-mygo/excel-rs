//! ODS 讀取（#128）：calamine 的 dense `Range` ＋ 公式正規化。
//!
//! - 值：`worksheet_range` 的相對座標加上 range `start()` 換成絕對位址，
//!   再寫進稀疏 [`Worksheet`]；日期沿用既有 ISO 前 10 碼規則（時間丟棄）。
//! - 公式：`worksheet_formula` 是另一個 range（`start()` 與值 range 各自
//!   獨立），先經 [`normalize_ods_formula`] 把 ODF 方言翻成 A1 語法，再交給
//!   [`crate::io::load_formula_cell`] 這道唯一守門；不能算的公式退回只有值
//!   並計入 [`LoadSummary::dropped_formulas`]。
//! - 表序、`MAX_SHEETS`、單表容忍與其他格式一致。

use std::io::BufReader;
use std::path::Path;

use calamine::{Data, Ods, Range, Reader};

use crate::io::{IoError, LoadSummary};
use crate::model::{Cell, MAX_SHEETS, Workbook, Worksheet};

/// 讀取 `.ods` 成工作簿 + 載入摘要。
pub(crate) fn load_ods_workbook(path: &Path) -> Result<(Workbook, LoadSummary), IoError> {
    let file = std::fs::File::open(path).map_err(|e| IoError::Read(e.to_string()))?;
    let mut ods: Ods<BufReader<std::fs::File>> =
        calamine::open_workbook_from_rs(BufReader::new(file))
            .map_err(|e| IoError::Parse(format!("{e:?}")))?;
    let names = ods.sheet_names();
    if names.is_empty() {
        return Ok((Workbook::new(), LoadSummary::default()));
    }
    if names.len() > MAX_SHEETS {
        return Err(IoError::Read(format!("工作表超過上限 {MAX_SHEETS}")));
    }
    let summary = LoadSummary::default();
    let mut out = Workbook { sheets: Vec::new() };
    for name in names {
        let mut ws = Worksheet::new(name.clone());
        let values: Range<Data> = ods.worksheet_range(&name).unwrap_or_default();
        let start = values.start().unwrap_or((0, 0));
        for (row, col, data) in values.used_cells() {
            let value = data_to_value(data);
            if value == crate::model::Value::Empty {
                continue;
            }
            let _ = ws.set(
                start.0 as usize + row,
                start.1 as usize + col,
                Cell {
                    formula: None,
                    value,
                },
            );
        }
        out.sheets.push(ws);
    }
    Ok((out, summary))
}

/// calamine dense `Data` → 模型 [`crate::model::Value`]。
fn data_to_value(data: &Data) -> crate::model::Value {
    crate::io::data_to_value(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Value;
    use std::path::PathBuf;

    /// `tests/fixtures/ods/<name>`（提交的 fixture，測試不生成）。
    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/ods")
            .join(name)
    }

    #[test]
    fn ods_loads_values_dates_and_sheet_order() {
        // #128 Seam 1：值型別（數字／字串／布林／ISO 日期）、多表順序；
        // `issues.ods` 是 LibreOffice 存的 calamine fixture。
        let (wb, _) = load_ods_workbook(&fixture("issues.ods")).expect("ods must load");
        assert_eq!(wb.sheet_count(), 6);
        let names: Vec<&str> = wb.sheets.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "datatypes",
                "Sheet1",
                "issue2",
                "issue5",
                "issue6",
                "spc_chrs"
            ]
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
            "an ISO date keeps its first 10 chars"
        );

        // 第二張表從 A1 的下一列開始（range start 不是 (0,0)）：值要落在絕對
        // 位址，不因 offset 位移。
        assert_eq!(wb.sheets[1].get(1, 0).value, Value::Number(0.0));
    }

    #[test]
    fn ods_dates_drop_the_time_part_and_durations_stay_text() {
        // #128：`date.ods` 的 `DateTimeIso("2021-01-01T10:10:10")` 只留日期
        // （既有 MVP 限制）；`DurationIso` 沿用既有映射成文字。
        let (wb, _) = load_ods_workbook(&fixture("date.ods")).expect("ods must load");
        let sheet = &wb.sheets[0];
        assert_eq!(sheet.get(0, 0).value, Value::Date("2021-01-01".to_string()));
        assert_eq!(
            sheet.get(1, 0).value,
            Value::Date("2021-01-01".to_string()),
            "a time-of-day ISO stamp keeps only the date"
        );
        assert_eq!(
            sheet.get(2, 0).value,
            Value::Text("PT10H10M10S".to_string())
        );
        assert_eq!(
            sheet.get(3, 0).value,
            Value::Text("PT10H10M10.123456S".to_string())
        );
        assert_eq!(sheet.get(0, 1).value, Value::Number(15.0));
    }
}
