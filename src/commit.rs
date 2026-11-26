//! 提交接縫的純推導：`Commit` 統計、檔案內容投影與陳舊差分。
//!
//! 本模組只依賴 `model`：投影、比對與差分不需要終端、渲染或輸入層，因此
//! 可以在沒有 UI 的情況下單元測試。`AppState` 是唯一呼叫者（ADR-0013）。

use crate::model::{Address, Cell, MergeRect, Workbook, Worksheet};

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

/// 檔案內容投影：工作表名、工作表順序、每格的公式原文、值、填色與字色、
/// 每張表的合併區域。
///
/// 欄寬、列高、模式、游標與檢視狀態都不在投影裡；合併區域是檔案內容
/// （ADR-0038），所以未存檔比對與 undo／redo 快照都看得到它。兩份投影相等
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
    /// 依 `(row, col)` 排序的格投影；[`Cell`] 帶公式原文、值、填色與字色。
    cells: Vec<((usize, usize), Cell)>,
    /// 這張表的合併區域（儲存本身即排序，投影沿用同一順序）。
    merges: Vec<MergeRect>,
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
                let mut cells: Vec<((usize, usize), Cell)> = worksheet
                    .iter_cells()
                    .map(|(position, cell)| (position, cell.clone()))
                    .collect();
                cells.sort_unstable_by_key(|(position, _)| *position);
                SheetContent {
                    name: worksheet.name.clone(),
                    cells,
                    merges: worksheet.merges().to_vec(),
                }
            })
            .collect(),
    }
}

/// 由前後快照差分出的陳舊集合（ADR-0013）。
///
/// 陳舊只由差分得出：格層級比較公式原文與值，新增或移除的格也算陳舊；
/// 工作表數量、順序或名稱改變時整本活頁簿陳舊。欄寬與列高不是檔案內容，
/// 也不造成陳舊。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StaleDiff {
    /// 整本活頁簿陳舊（工作表增刪、改名或重排）。
    pub whole_workbook: bool,
    /// 個別陳舊的格位址，依 `(sheet, row, col)` 排序且不重複。
    pub cells: Vec<Address>,
}

impl StaleDiff {
    /// 是否沒有任何陳舊格；欄寬或列高變更即此情況。
    pub fn is_empty(&self) -> bool {
        !self.whole_workbook && self.cells.is_empty()
    }

    /// 重算種子：整簿陳舊時取 `workbook`（後快照）的每個公式格，否則取
    /// 個別陳舊位址。命令本身不需要回報位址，接縫只把這份種子交給重算。
    pub fn seed(&self, workbook: &Workbook) -> Vec<Address> {
        if !self.whole_workbook {
            return self.cells.clone();
        }
        workbook
            .sheets
            .iter()
            .enumerate()
            .flat_map(|(sheet, worksheet)| {
                worksheet
                    .iter_cells()
                    .filter(|(_, cell)| cell.is_formula())
                    .map(move |((row, col), _)| Address::new(sheet, row, col))
            })
            .collect()
    }
}

/// 兩份活頁簿的樣式（填色、字色與水平對齊）是否不同（#200、#201、ADR-0060）。
///
/// 樣式是檔案內容（ADR-0048、ADR-0049、ADR-0060）卻不在 [`stale_diff`] 裡：只改
/// 樣式不會讓任何格陳舊，所以提交接縫的空差分分支另外問這一個問題，決定是否換
/// 內容世代。只比格位置聯集上的 [`crate::model::CellStyle`]，不做第二次整本投影。
pub fn styles_changed(before: &Workbook, after: &Workbook) -> bool {
    before.sheets.len() != after.sheets.len()
        || before
            .sheets
            .iter()
            .zip(&after.sheets)
            .any(|(before, after)| {
                cell_positions(before, after)
                    .into_iter()
                    .any(|(row, col)| before.get(row, col).style != after.get(row, col).style)
            })
}

/// 兩份活頁簿的合併區域是否不同（#185）。
///
/// 合併是檔案內容（ADR-0038）卻不在 [`stale_diff`] 裡：只改合併不會讓任何
/// 格陳舊，所以提交接縫的空差分分支另外問這一個問題，決定是否換內容世代。
/// 只比表數與每張表的 `merges()` 切片，不做第二次整本投影。
pub fn merges_changed(before: &Workbook, after: &Workbook) -> bool {
    before.sheets.len() != after.sheets.len()
        || before
            .sheets
            .iter()
            .zip(&after.sheets)
            .any(|(before, after)| before.merges() != after.merges())
}

/// 由前後活頁簿推導陳舊集。
///
/// 工作表數量或順序（以索引上的表名序列判定）改變時，公式解析與索引都會
/// 移動，直接回報整簿陳舊；否則逐格比較公式原文與快取值，新增或移除的格
/// 同樣陳舊。欄寬與列高不參與比較。
pub fn stale_diff(before: &Workbook, after: &Workbook) -> StaleDiff {
    let sheet_structure_changed = before.sheets.len() != after.sheets.len()
        || before
            .sheets
            .iter()
            .zip(&after.sheets)
            .any(|(before, after)| before.name != after.name);
    if sheet_structure_changed {
        return StaleDiff {
            whole_workbook: true,
            cells: Vec::new(),
        };
    }
    let mut cells = Vec::new();
    for (sheet, (before, after)) in before.sheets.iter().zip(&after.sheets).enumerate() {
        for (row, col) in cell_positions(before, after) {
            let before_cell = before.get(row, col);
            let after_cell = after.get(row, col);
            if before_cell.formula != after_cell.formula || before_cell.value != after_cell.value {
                cells.push(Address::new(sheet, row, col));
            }
        }
    }
    StaleDiff {
        whole_workbook: false,
        cells,
    }
}

/// 兩張工作表所有格的聯集（排序且不重複），讓新增與移除的格都可比對。
fn cell_positions(before: &Worksheet, after: &Worksheet) -> Vec<(usize, usize)> {
    let mut positions: Vec<(usize, usize)> = before
        .iter_cells()
        .map(|(position, _)| position)
        .chain(after.iter_cells().map(|(position, _)| position))
        .collect();
    positions.sort_unstable();
    positions.dedup();
    positions
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{CellStyle, Formula, MergeRect, Value};

    #[test]
    fn file_content_ignores_view_state() {
        let mut wb = Workbook::new();
        wb.sheets[0]
            .set(0, 0, Cell::from_input("=1+1"))
            .expect("in-bounds");
        let baseline = file_content(&wb);

        // 只改欄寬、列高與凍結窗格：檔案內容不變（#198）。
        let mut view_only = wb.clone();
        view_only.sheets[0].set_col_width(0, 30).expect("in-bounds");
        view_only.sheets[0].set_row_height(3, 7).expect("in-bounds");
        view_only.sheets[0]
            .set_frozen(crate::model::FrozenPanes::new(2, 2))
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
                    style: CellStyle {
                        fill: None,
                        font_colour: None,
                        alignment: None,
                    },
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
    fn diff_reports_changed_formula_text_and_value() {
        let mut before = Workbook::new();
        before.sheets[0]
            .set(0, 0, Cell::from_input("=1+1"))
            .expect("in-bounds");
        let addr = Address::new(0, 0, 0);

        // 公式原文改變：即使快取值相同也算陳舊。
        let mut text = before.clone();
        text.sheets[0]
            .set(0, 0, Cell::from_input("=2+2"))
            .expect("in-bounds");
        let diff = stale_diff(&before, &text);
        assert!(!diff.whole_workbook, "格層級變更不是整簿陳舊");
        assert_eq!(diff.cells, [addr], "公式原文改變必須陳舊");
        assert_eq!(diff.seed(&text), vec![addr]);

        // 只有快取值改變（同公式原文）也算陳舊。
        let mut value = before.clone();
        value.sheets[0]
            .set(
                0,
                0,
                Cell {
                    formula: Some(Formula::new("=1+1")),
                    value: Value::Number(2.0),
                    style: CellStyle {
                        fill: None,
                        font_colour: None,
                        alignment: None,
                    },
                },
            )
            .expect("in-bounds");
        let diff = stale_diff(&before, &value);
        assert_eq!(diff.cells, [addr], "快取值改變必須陳舊");
    }

    #[test]
    fn diff_reports_added_and_removed_cells() {
        let mut before = Workbook::new();
        before.sheets[0]
            .set(1, 1, Cell::from_input("x"))
            .expect("in-bounds");

        let mut added = before.clone();
        added.sheets[0]
            .set(5, 2, Cell::from_input("y"))
            .expect("in-bounds");
        let diff = stale_diff(&before, &added);
        assert_eq!(diff.cells, [Address::new(0, 5, 2)], "新增格必須陳舊");
        assert_eq!(diff.seed(&added), vec![Address::new(0, 5, 2)]);

        let mut removed = before.clone();
        removed.sheets[0]
            .set(1, 1, Cell::default())
            .expect("in-bounds");
        let diff = stale_diff(&before, &removed);
        assert_eq!(diff.cells, [Address::new(0, 1, 1)], "移除格必須陳舊");
    }

    #[test]
    fn diff_reports_sheet_add_remove_rename_and_reorder_as_whole_workbook() {
        let mut before = Workbook::new();
        before.add_sheet("Data").expect("add");
        before.sheets[0]
            .set(0, 0, Cell::from_input("=1+1"))
            .expect("in-bounds");

        let mut added = before.clone();
        added.add_sheet("Extra").expect("add");
        assert!(stale_diff(&before, &added).whole_workbook, "增表");

        let mut removed = before.clone();
        removed.sheets.remove(1);
        assert!(stale_diff(&before, &removed).whole_workbook, "刪表");

        let mut renamed = before.clone();
        renamed.sheets[1].name = "Nums".to_string();
        assert!(stale_diff(&before, &renamed).whole_workbook, "改名");

        let mut reordered = before.clone();
        reordered.sheets.swap(0, 1);
        assert!(
            stale_diff(&before, &reordered).whole_workbook,
            "重排（索引移動）"
        );

        for changed in [&added, &removed, &renamed, &reordered] {
            let diff = stale_diff(&before, changed);
            assert!(
                diff.whole_workbook && diff.cells.is_empty(),
                "整簿陳舊以旗標表達，不列個別位址"
            );
        }
    }

    #[test]
    fn file_content_sees_merge_changes() {
        // #168：合併區域是檔案內容，投影與 undo 快照比對都看得到。
        let mut wb = Workbook::new();
        wb.sheets[0]
            .set(0, 0, Cell::from_input("title"))
            .expect("in-bounds");
        wb.sheets[0].apply_load_merges([MergeRect::new(0, 0, 0, 2)]);
        let baseline = file_content(&wb);

        let mut added = wb.clone();
        added.sheets[0].apply_load_merges([MergeRect::new(2, 0, 2, 1)]);
        assert_ne!(file_content(&added), baseline, "新增合併必須看見");

        // 反方向：有合併 → 沒有合併。
        assert_ne!(file_content(&wb), file_content(&added), "移除合併必須看見");

        // 套用順序不影響投影：儲存排序是穩定比較的基礎。
        let mut forward = Workbook::new();
        forward.sheets[0]
            .apply_load_merges([MergeRect::new(0, 0, 0, 1), MergeRect::new(2, 0, 2, 1)]);
        let mut backward = Workbook::new();
        backward.sheets[0]
            .apply_load_merges([MergeRect::new(2, 0, 2, 1), MergeRect::new(0, 0, 0, 1)]);
        assert_eq!(
            file_content(&forward),
            file_content(&backward),
            "同一組合併的投影必須逐位元組相同"
        );
    }

    #[test]
    fn diff_ignores_merge_only_changes() {
        // #168／ADR-0038：合併不進 stale_diff，只改版面不重算。
        let mut before = Workbook::new();
        before.sheets[0]
            .set(0, 0, Cell::from_input("x"))
            .expect("in-bounds");

        let mut merged = before.clone();
        merged.sheets[0].apply_load_merges([MergeRect::new(0, 0, 1, 0)]);
        let diff = stale_diff(&before, &merged);
        assert!(diff.is_empty(), "合併不得造成陳舊");
        assert!(diff.seed(&merged).is_empty(), "合併不得產生重算種子");
        assert!(stale_diff(&merged, &before).is_empty(), "取消合併亦然");

        assert_ne!(merged, before, "合併仍是活頁簿差異（undo 快照可比）");
        assert!(
            diff.is_empty() && file_content(&merged) != file_content(&before),
            "空差分＋檔案內容不同＝提交接縫的「只改版面」分支"
        );
    }

    #[test]
    fn merges_changed_sees_merge_edits_and_sheet_membership() {
        // #185：提交接縫的空差分分支用它決定是否換內容世代；只比表數與
        // 每張表的合併切片，不做整本投影。
        let mut before = Workbook::new();
        before.sheets[0]
            .set(0, 0, Cell::from_input("x"))
            .expect("in-bounds");
        assert!(!merges_changed(&before, &before.clone()), "同簿不算改變");

        let mut view = before.clone();
        view.sheets[0].set_col_width(0, 30).expect("in-bounds");
        assert!(!merges_changed(&before, &view), "檢視狀態不是合併");

        let mut merged = before.clone();
        merged.sheets[0].apply_load_merges([MergeRect::new(0, 0, 1, 0)]);
        assert!(merges_changed(&before, &merged), "新增合併必須看見");
        assert!(merges_changed(&merged, &before), "移除合併必須看見");

        let mut added_sheet = before.clone();
        added_sheet.add_sheet("Data").expect("add");
        assert!(merges_changed(&before, &added_sheet), "表數改變必須看見");
    }

    #[test]
    fn styles_changed_sees_fill_and_font_edits_and_sheet_membership() {
        // #200／#201：填色與字色是檔案內容、不進 stale_diff；提交接縫的空差分
        // 分支用它決定是否換內容世代與標未存檔。
        let mut before = Workbook::new();
        before.sheets[0]
            .set(0, 0, Cell::from_input("x"))
            .expect("in-bounds");
        assert!(!styles_changed(&before, &before.clone()), "同簿不算改變");

        let mut view = before.clone();
        view.sheets[0].set_col_width(0, 30).expect("in-bounds");
        assert!(!styles_changed(&before, &view), "檢視狀態不是樣式");

        let tint = crate::model::Fill::from_rgb(0xFFEB9C);
        let mut colored = before.clone();
        let mut cell = colored.sheets[0].get(0, 0);
        cell.style.fill = Some(tint);
        colored.sheets[0].set(0, 0, cell).expect("in-bounds");
        assert!(styles_changed(&before, &colored), "新增填色必須看見");
        assert!(styles_changed(&colored, &before), "移除填色必須看見");

        // 填色只存在於沒有值的格子上也算改變。
        let mut blank_colored = before.clone();
        blank_colored.sheets[0]
            .set(
                3,
                3,
                Cell {
                    formula: None,
                    value: Value::Empty,
                    style: CellStyle {
                        fill: Some(tint),
                        font_colour: None,
                        alignment: None,
                    },
                },
            )
            .expect("in-bounds");
        assert!(
            styles_changed(&before, &blank_colored),
            "空值有填色必須看見"
        );

        // 只改字色也算；字色只存在於沒有值的格子上同樣看見。
        let red = crate::model::FontColour::from_rgb(0xC00000);
        let mut fonted = before.clone();
        let mut cell = fonted.sheets[0].get(0, 0);
        cell.style.font_colour = Some(red);
        fonted.sheets[0].set(0, 0, cell).expect("in-bounds");
        assert!(styles_changed(&before, &fonted), "新增字色必須看見");
        assert!(styles_changed(&fonted, &before), "移除字色必須看見");
        let mut blank_fonted = before.clone();
        blank_fonted.sheets[0]
            .set(
                3,
                4,
                Cell {
                    formula: None,
                    value: Value::Empty,
                    style: CellStyle {
                        fill: None,
                        font_colour: Some(red),
                        alignment: None,
                    },
                },
            )
            .expect("in-bounds");
        assert!(styles_changed(&before, &blank_fonted), "空值有字色必須看見");

        let mut added_sheet = before.clone();
        added_sheet.add_sheet("Data").expect("add");
        assert!(styles_changed(&before, &added_sheet), "表數改變必須看見");

        // 只改樣式不讓任何格陳舊：兩件事分開問。
        assert!(stale_diff(&before, &colored).is_empty());
        assert!(stale_diff(&before, &fonted).is_empty());
        assert!(file_content(&colored) != file_content(&before));
        assert!(file_content(&fonted) != file_content(&before));
    }

    #[test]
    fn diff_ignores_column_widths_and_row_heights() {
        let mut before = Workbook::new();
        before.sheets[0]
            .set(0, 0, Cell::from_input("1"))
            .expect("in-bounds");

        let content = file_content(&before);

        // 欄寬單獨變更：檔案內容與差分都不變，但活頁簿本身有差（檢視狀態）。
        let mut width = before.clone();
        width.sheets[0].set_col_width(0, 30).expect("in-bounds");
        let diff = stale_diff(&before, &width);
        assert!(diff.is_empty(), "欄寬不得造成陳舊");
        assert!(diff.seed(&width).is_empty(), "欄寬不得產生重算種子");
        assert_ne!(width, before, "欄寬是活頁簿上的檢視狀態差異");
        assert_eq!(file_content(&width), content, "欄寬不是檔案內容");

        // 列高單獨變更：同樣空差分。
        let mut height = before.clone();
        height.sheets[0].set_row_height(3, 7).expect("in-bounds");
        let diff = stale_diff(&before, &height);
        assert!(diff.is_empty(), "列高不得造成陳舊");
        assert!(diff.seed(&height).is_empty(), "列高不得產生重算種子");
        assert_ne!(height, before, "列高是活頁簿上的檢視狀態差異");
        assert_eq!(file_content(&height), content, "列高不是檔案內容");

        // 兩者同時變更仍只有空差分。
        let mut view = before.clone();
        view.sheets[0].set_col_width(0, 30).expect("in-bounds");
        view.sheets[0].set_row_height(3, 7).expect("in-bounds");
        let diff = stale_diff(&before, &view);
        assert!(diff.is_empty(), "欄寬與列高不得造成陳舊");
        assert!(!diff.whole_workbook);
        assert!(diff.cells.is_empty());
        assert!(diff.seed(&view).is_empty(), "檢視狀態不得產生重算種子");
        assert_ne!(view, before, "檢視狀態仍是活頁簿差異");
        assert_eq!(file_content(&view), content);

        // 凍結窗格單獨變更：同樣空差分（#198）。
        let mut frozen = before.clone();
        frozen.sheets[0]
            .set_frozen(crate::model::FrozenPanes::new(2, 3))
            .expect("in-bounds");
        let diff = stale_diff(&before, &frozen);
        assert!(diff.is_empty(), "凍結不得造成陳舊");
        assert!(diff.seed(&frozen).is_empty(), "凍結不得產生重算種子");
        assert_ne!(frozen, before, "凍結是活頁簿上的檢視狀態差異");
        assert_eq!(file_content(&frozen), content, "凍結不是檔案內容");
    }

    #[test]
    fn whole_workbook_seed_expands_to_every_formula_cell_in_the_post_workbook() {
        let mut before = Workbook::new();
        before.add_sheet("Data").expect("add");
        before.sheets[0]
            .set(0, 0, Cell::from_input("=1+1"))
            .expect("in-bounds");
        before.sheets[0]
            .set(1, 0, Cell::from_input("text"))
            .expect("in-bounds");
        before.sheets[1]
            .set(0, 0, Cell::from_input("=2+2"))
            .expect("in-bounds");

        let mut renamed = before.clone();
        renamed.sheets[1].name = "Nums".to_string();
        let diff = stale_diff(&before, &renamed);
        assert!(diff.whole_workbook);
        assert_eq!(
            diff.seed(&renamed),
            vec![Address::new(0, 0, 0), Address::new(1, 0, 0)],
            "整簿陳舊時種子取後快照的每個公式格（非公式格除外）"
        );

        // 格層級陳舊只種子變動位址，不展開全簿。
        let mut edited = before.clone();
        edited.sheets[0]
            .set(1, 0, Cell::from_input("changed"))
            .expect("in-bounds");
        let diff = stale_diff(&before, &edited);
        assert!(!diff.whole_workbook);
        assert_eq!(diff.seed(&edited), vec![Address::new(0, 1, 0)]);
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
