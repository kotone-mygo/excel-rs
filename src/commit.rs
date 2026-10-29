//! 提交接縫的純推導：`Commit` 統計與檔案內容投影。
//!
//! 本模組只依賴 `model`：投影與比對不需要終端、渲染或輸入層，因此可以在
//! 沒有 UI 的情況下單元測試。`AppState` 是唯一呼叫者（ADR-0013）。

use crate::model::{Value, Workbook};

/// 一次提交的可觀測統計。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Commit {
    /// 本次重算的公式格數。
    pub evaluated: usize,
    /// 本次標為循環參照（`#CIRC!`）的格數。
    pub circ: usize,
    /// 是否真的推入一筆復原紀錄（no-op 為 `false`）。
    pub pushed: bool,
}

/// 檔案內容投影：工作表名、工作表順序、每格的公式原文與值。
///
/// 欄寬、列高、格旗標、模式、游標與檢視狀態都不在投影裡；兩份投影相等
/// 就代表「檔案內容相同」（ADR-0013）。
#[derive(Debug, Clone, PartialEq)]
pub struct FileContent {
    /// 依檔案中的表序排列。
    sheets: Vec<SheetContent>,
}

/// 一張工作表的檔案內容。
#[derive(Debug, Clone, PartialEq)]
struct SheetContent {
    /// 表名（檔案內容的一部分）。
    name: String,
    /// 依 `(row, col)` 排序的格投影。
    cells: Vec<((usize, usize), CellContent)>,
}

/// 一格的檔案內容：公式原文與值。
#[derive(Debug, Clone, PartialEq)]
struct CellContent {
    /// 公式原文；`None` 為非公式格。
    formula: Option<String>,
    /// 快取值。
    value: Value,
}

/// 取活頁簿目前的檔案內容投影。
///
/// 工作表依 `Workbook::sheets` 的順序（即檔案中的表序）；每張表的格依
/// `(row, col)` 排序，讓兩份投影可以逐格比較。
pub fn file_content(workbook: &Workbook) -> FileContent {
    FileContent {
        sheets: workbook
            .sheets
            .iter()
            .map(|worksheet| {
                let mut cells: Vec<((usize, usize), CellContent)> = worksheet
                    .iter_cells()
                    .map(|((row, col), cell)| {
                        (
                            (row, col),
                            CellContent {
                                formula: cell.formula.as_ref().map(|f| f.as_str().to_string()),
                                value: cell.value.clone(),
                            },
                        )
                    })
                    .collect();
                cells.sort_unstable_by_key(|(position, _)| *position);
                SheetContent {
                    name: worksheet.name.clone(),
                    cells,
                }
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Cell, Formula};

    #[test]
    fn file_content_ignores_view_state_and_cell_flags() {
        let mut wb = Workbook::new();
        wb.sheets[0]
            .set(0, 0, Cell::from_input("=1+1"))
            .expect("in-bounds");
        let baseline = file_content(&wb);

        // 只改欄寬、列高與格旗標：檔案內容不變。
        let mut view_only = wb.clone();
        view_only.sheets[0].set_col_width(0, 30).expect("in-bounds");
        view_only.sheets[0].set_row_height(3, 7).expect("in-bounds");
        view_only.sheets[0]
            .set(
                0,
                0,
                Cell {
                    formula: Some(Formula::new("=1+1")),
                    value: Value::Empty,
                    dirty: false,
                },
            )
            .expect("in-bounds");
        assert_eq!(file_content(&view_only), baseline);
    }

    #[test]
    fn file_content_sees_formula_text_and_value_changes() {
        let mut wb = Workbook::new();
        wb.sheets[0]
            .set(0, 0, Cell::from_input("=1+1"))
            .expect("in-bounds");
        let baseline = file_content(&wb);

        let mut text = wb.clone();
        text.sheets[0]
            .set(0, 0, Cell::from_input("=2+2"))
            .expect("in-bounds");
        assert_ne!(file_content(&text), baseline, "公式原文改變必須看見");

        let mut value = wb.clone();
        value.sheets[0]
            .set(
                0,
                0,
                Cell {
                    formula: Some(Formula::new("=1+1")),
                    value: Value::Number(2.0),
                    dirty: false,
                },
            )
            .expect("in-bounds");
        assert_ne!(file_content(&value), baseline, "快取值改變必須看見");

        let mut added = wb.clone();
        added.sheets[0]
            .set(5, 2, Cell::from_input("x"))
            .expect("in-bounds");
        assert_ne!(file_content(&added), baseline, "新增格必須看見");

        let mut removed = wb.clone();
        removed.sheets[0]
            .set(0, 0, Cell::default())
            .expect("in-bounds");
        assert_ne!(file_content(&removed), baseline, "移除格必須看見");
    }

    #[test]
    fn file_content_sees_sheet_name_order_and_membership() {
        let mut wb = Workbook::new();
        wb.add_sheet("Data").expect("add");
        wb.sheets[0]
            .set(0, 0, Cell::from_input("a"))
            .expect("in-bounds");
        wb.sheets[1]
            .set(0, 0, Cell::from_input("b"))
            .expect("in-bounds");
        let baseline = file_content(&wb);

        let mut renamed = wb.clone();
        renamed.sheets[1].name = "Numbers".to_string();
        assert_ne!(file_content(&renamed), baseline, "表名改變必須看見");

        let mut reordered = wb.clone();
        reordered.sheets.swap(0, 1);
        assert_ne!(file_content(&reordered), baseline, "表序改變必須看見");

        let mut added = wb.clone();
        added.add_sheet("Extra").expect("add");
        assert_ne!(file_content(&added), baseline, "增表必須看見");

        let mut removed = wb.clone();
        removed.sheets[1].name = "Sheet1".to_string();
        removed.sheets.remove(1);
        assert_ne!(file_content(&removed), baseline, "刪表必須看見");
    }

    #[test]
    fn commit_has_no_sibling_dependency() {
        let src = include_str!("commit.rs");
        for sibling in ["app", "ui", "vim", "io", "config", "formula", "structural"] {
            assert!(
                !src.contains(&format!("crate::{sibling}")),
                "commit.rs must not depend on sibling `{sibling}`"
            );
            assert!(
                !src.contains(&format!("super::{sibling}")),
                "commit.rs must not depend on sibling `{sibling}`"
            );
            assert!(
                !src.contains(&format!("mod {sibling}")),
                "commit.rs must not declare sibling `{sibling}`"
            );
        }
    }
}
