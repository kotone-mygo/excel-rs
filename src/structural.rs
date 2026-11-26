//! 結構調整：列／欄插入刪除與工作表改名都是一次活頁簿操作（ADR-0012）。
//!
//! 一次 [`apply`] 同時：經 `model` 的 primitive 搬格與欄寬／列高、把全簿參照
//! 經 `formula` 的站點改寫，並回傳 [`StructuralShift`] 供呼叫端映射格游標與
//! 錨點。[`rename_sheet`] 走同一條路：`model` 只驗證與設名，這裡改寫全簿前綴。
//! 陳舊推導與重算都屬提交接縫（ADR-0013），本模組不標記、不呼叫重算。
//!
//! 架構約束：`structural` 可依賴 `model` 與 `formula`，不可依賴兄弟
//! `app`／`ui`／`vim`／`io`／`config`。

use std::ops::Range;

use crate::formula::{self, ReferenceSite, SheetPrefix, splice_refs};
use crate::model::{Formula, MAX_COLS, MAX_ROWS, ModelError, Workbook, Worksheet};

/// 結構調整的軸：列或欄。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Axis {
    /// 列。
    Row,
    /// 欄。
    Col,
}

/// 結構調整的種類：插入或刪除。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StructuralKind {
    /// 插入。
    Insert,
    /// 刪除。
    Delete,
}

/// 一次結構調整的描述。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StructuralChange {
    /// 被調整的工作表索引。
    pub sheet: usize,
    /// 列或欄。
    pub axis: Axis,
    /// 插入點／刪除點的 0-based 索引。
    pub at: usize,
    /// 插入或刪除。
    pub kind: StructuralKind,
}

/// 已套用的結構調整；呼叫端據此映射格游標與錨點。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StructuralShift {
    /// 被調整的工作表索引。
    pub sheet: usize,
    /// 列或欄。
    pub axis: Axis,
    /// 插入點／刪除點的 0-based 索引。
    pub at: usize,
    /// 插入或刪除。
    pub kind: StructuralKind,
    /// 文法無法解析、原樣保留的公式數。
    pub skipped: usize,
}

impl StructuralShift {
    /// 同一條位移規則套用到列座標；越界（插入導致 `MAX_ROWS`）回 `None`。
    ///
    /// 刪除命中自身時留在原列（呼叫端的格游標語意）；欄軸不影響列。
    pub fn map_row(&self, row: usize) -> Option<usize> {
        match self.axis {
            Axis::Row => shift_coord(row, self.at, self.kind, false, MAX_ROWS),
            Axis::Col => Some(row),
        }
    }

    /// 同一條位移規則套用到欄座標；越界（插入導致 `MAX_COLS`）回 `None`。
    ///
    /// 刪除命中自身時留在原欄；列軸不影響欄。
    pub fn map_col(&self, col: usize) -> Option<usize> {
        match self.axis {
            Axis::Col => shift_coord(col, self.at, self.kind, false, MAX_COLS),
            Axis::Row => Some(col),
        }
    }

    /// 目標語意的座標映射：目標正是被刪的列／欄、或插入後越界時回 `None`。
    ///
    /// 與游標語意的 [`Self::map_row`]／[`Self::map_col`] 差在「刪到自己」：
    /// 游標留在原位（格還在座標上），但書籤這種目標的不變式是「位址還在」，
    /// 被刪就消失（ADR-0044 §5）。其他座標的規則完全相同。
    pub fn map_target(&self, row: usize, col: usize) -> Option<(usize, usize)> {
        let deleted = self.kind == StructuralKind::Delete
            && match self.axis {
                Axis::Row => row == self.at,
                Axis::Col => col == self.at,
            };
        if deleted {
            return None;
        }
        Some((self.map_row(row)?, self.map_col(col)?))
    }
}

/// 套用一次結構調整：搬格與尺寸、改寫全簿參照。
///
/// 插入的最後一列／欄佔用預檢由 `model` primitive 先跑；被拒絕時
/// [`ModelError::OutOfBounds`] 且活頁簿未留下任何改寫。插入／刪除線切過合併
/// 區域時 primitive 在搬任何格之前回 [`ModelError::MergeCut`]，區域完全在線外
/// 才整區平移（ADR-0038 §5、#173）。陳舊推導與重算由提交接縫在命令完成後
/// 執行（ADR-0013）。
pub fn apply(
    workbook: &mut Workbook,
    change: StructuralChange,
) -> Result<StructuralShift, ModelError> {
    if change.sheet >= workbook.sheets.len() {
        return Err(ModelError::OutOfBounds {
            row: change.sheet,
            col: 0,
        });
    }
    // 先搬格與尺寸：模型的插入預檢在此拒絕，失敗時尚未改寫任何公式。
    let sheet = &mut workbook.sheets[change.sheet];
    match (change.axis, change.kind) {
        (Axis::Row, StructuralKind::Insert) => sheet.insert_row(change.at)?,
        (Axis::Row, StructuralKind::Delete) => sheet.delete_row(change.at)?,
        (Axis::Col, StructuralKind::Insert) => sheet.insert_col(change.at)?,
        (Axis::Col, StructuralKind::Delete) => sheet.delete_col(change.at)?,
    }
    // 表名先快照，改寫期間才能同時可變借出各表儲存格。
    let names: Vec<String> = workbook.sheets.iter().map(|s| s.name.clone()).collect();
    let mut skipped = 0usize;
    for (sheet_index, worksheet) in workbook.sheets.iter_mut().enumerate() {
        skipped += rewrite_sheet(worksheet, sheet_index, &names, &change);
    }
    Ok(StructuralShift {
        sheet: change.sheet,
        axis: change.axis,
        at: change.at,
        kind: change.kind,
        skipped,
    })
}

/// 工作表改名的結果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RenameOutcome {
    /// 表名是否改變（大小寫僅差異也算改變）。
    pub changed: bool,
    /// 文法無法解析、原樣保留的公式數。
    pub skipped: usize,
}

/// 工作表改名：`model` 只驗證與設名，這裡改寫全簿前綴。
///
/// 大小寫僅差異的改名不改寫任何前綴（與 `formula` 解析表名一樣用 ASCII 大小寫
/// 比較，求值大小寫無關）；完全相同的新名在驗證後直接回報未改變，不改寫。
/// 解析失敗的公式原文保留並計入 [`RenameOutcome::skipped`]。整簿陳舊的
/// 推導與重算由提交接縫負責（ADR-0013）。
pub fn rename_sheet(
    workbook: &mut Workbook,
    index: usize,
    new_name: impl Into<String>,
) -> Result<RenameOutcome, ModelError> {
    let old = workbook
        .sheets
        .get(index)
        .map(|sheet| sheet.name.clone())
        .ok_or(ModelError::OutOfBounds { row: index, col: 0 })?;
    let new_name = new_name.into();
    workbook.rename_sheet(index, new_name.clone())?;
    if old == new_name {
        return Ok(RenameOutcome {
            changed: false,
            skipped: 0,
        });
    }
    let rewrite = !old.eq_ignore_ascii_case(&new_name);
    let new_prefix = formula::format_sheet_prefix(&new_name);
    let mut skipped = 0usize;
    for worksheet in &mut workbook.sheets {
        // 即使不改寫（大小寫僅差異）也要掃描：語法外公式一樣要計數。
        skipped += rename_prefixes(worksheet, &old, rewrite.then_some(new_prefix.as_str()));
    }
    Ok(RenameOutcome {
        changed: old != new_name,
        skipped,
    })
}

/// 掃描一張表所有公式，`new_prefix` 有值時改寫舊表前綴；回傳無法解析而原樣
/// 保留的公式數。
fn rename_prefixes(worksheet: &mut Worksheet, old: &str, new_prefix: Option<&str>) -> usize {
    rewrite_formulas(worksheet, |text, sites| {
        let Some(new_prefix) = new_prefix else {
            return text.to_string();
        };
        splice_refs(text, sites, |site| {
            rewrite_site_prefixes(text, site, old, new_prefix)
        })
    })
}

/// 改寫站點中的表前綴；沒有命中舊表名回 `None`（原文原樣拼接）。
///
/// 範圍可能兩端各帶一次前綴，兩段都要換；只換第一段會留下語法拒絕的跨表
/// 範圍。重複的 span（只有第二端帶前綴時 `sheet` 與 `sheet_end` 相同）只換
/// 一次。
fn rewrite_site_prefixes(
    formula: &str,
    site: &ReferenceSite,
    old: &str,
    new_prefix: &str,
) -> Option<String> {
    let mut prefixes: Vec<&SheetPrefix> = Vec::new();
    if let Some(prefix) = &site.sheet {
        prefixes.push(prefix);
    }
    if let Some(prefix) = &site.sheet_end {
        prefixes.push(prefix);
    }
    prefixes.sort_by_key(|prefix| prefix.span.start);
    prefixes.dedup_by_key(|prefix| prefix.span.start);
    if !prefixes
        .iter()
        .any(|prefix| prefix.name.eq_ignore_ascii_case(old))
    {
        return None;
    }
    let mut out = String::with_capacity(site.span.len());
    let mut cursor = site.span.start;
    for prefix in prefixes {
        if !prefix.name.eq_ignore_ascii_case(old) {
            continue;
        }
        out.push_str(&formula[cursor..prefix.span.start]);
        out.push_str(new_prefix);
        cursor = prefix.span.end;
    }
    out.push_str(&formula[cursor..site.span.end]);
    Some(out)
}

/// 改寫一張工作表的所有公式；回傳無法解析而原樣保留的公式數。
fn rewrite_sheet(
    worksheet: &mut Worksheet,
    formula_sheet: usize,
    names: &[String],
    change: &StructuralChange,
) -> usize {
    rewrite_formulas(worksheet, |text, sites| {
        splice_refs(text, sites, |site| {
            rewrite_site(text, site, formula_sheet, names, change)
        })
    })
}

/// 走訪一張表的所有公式並以 `rewrite` 重組文字；回傳無法解析的公式數。
///
/// 語法外公式原文與快取值都留給 recalc，只計數；改寫結果與原文相同時不寫回。
fn rewrite_formulas(
    worksheet: &mut Worksheet,
    mut rewrite: impl FnMut(&str, &[ReferenceSite]) -> String,
) -> usize {
    let keys: Vec<(usize, usize)> = worksheet
        .iter_cells()
        .filter(|(_, cell)| cell.is_formula())
        .map(|(key, _)| key)
        .collect();
    let mut skipped = 0usize;
    for (row, col) in keys {
        let mut cell = worksheet.get(row, col);
        let Some(formula) = cell.formula.clone() else {
            continue;
        };
        let text = formula.as_str();
        let Some(sites) = formula::reference_sites(text) else {
            skipped += 1;
            continue;
        };
        let rewritten = rewrite(text, &sites);
        if rewritten != text {
            cell.formula = Some(Formula::new(rewritten));
            worksheet.set(row, col, cell).expect("既有格的座標必在界內");
        }
    }
    skipped
}

/// 單一參照站點的改寫結果。
enum SiteRewrite {
    /// 原樣保留（Byte-identical，含大小寫與 `$` 位置）。
    Keep,
    /// 整段換成裸 `#REF!`（整段被刪或端點越界）。
    RefError,
    /// 只替換兩端 A1 文字，其餘原文保留。
    Moved { start: String, end: Option<String> },
}

/// 站點是否指向被調整的工作表；無前綴只看公式所在工作表。
fn site_moves(
    site: &ReferenceSite,
    formula_sheet: usize,
    names: &[String],
    change: &StructuralChange,
) -> bool {
    match &site.sheet {
        Some(prefix) => {
            names
                .iter()
                .position(|name| name.eq_ignore_ascii_case(&prefix.name))
                == Some(change.sheet)
        }
        None => formula_sheet == change.sheet,
    }
}

/// 改寫一個站點；不動（含解析不到的表前綴）回 `None` 讓原文原樣拼接。
fn rewrite_site(
    formula: &str,
    site: &ReferenceSite,
    formula_sheet: usize,
    names: &[String],
    change: &StructuralChange,
) -> Option<String> {
    if !site_moves(site, formula_sheet, names, change) {
        return None;
    }
    match map_site(site, change) {
        SiteRewrite::Keep => None,
        SiteRewrite::RefError => Some("#REF!".to_string()),
        SiteRewrite::Moved { start, end } => {
            Some(splice_endpoints(formula, site, &start, end.as_deref()))
        }
    }
}

/// 依 ADR-0012 的範圍規則映射一個站點。
///
/// 範圍先正規化為 `lo..=hi` 再套規則：起點規則套 `lo`、終點規則套 `hi`；
/// 書寫順序（可能是 `B2:A1` 這種遞減範圍）與原文的 `$`、冒號一律保留。
fn map_site(site: &ReferenceSite, change: &StructuralChange) -> SiteRewrite {
    let start_coord = axis_coord(&site.start, change.axis);
    let (lo, hi) = match &site.end {
        Some(end) => {
            let end_coord = axis_coord(end, change.axis);
            (start_coord.min(end_coord), start_coord.max(end_coord))
        }
        // 單格視為兩端重合的範圍。
        None => (start_coord, start_coord),
    };
    // 範圍視為單位：整段都在被刪的列／欄上 → 單一裸 `#REF!`。
    if change.kind == StructuralKind::Delete && lo == hi && lo == change.at {
        return SiteRewrite::RefError;
    }

    let max = axis_max(change.axis);
    let Some(lo_next) = shift_coord(lo, change.at, change.kind, false, max) else {
        return SiteRewrite::RefError;
    };
    let hi_next = if site.end.is_some() {
        match shift_coord(hi, change.at, change.kind, true, max) {
            Some(next) => next,
            None => return SiteRewrite::RefError,
        }
    } else {
        lo_next
    };
    // 把映射後的 lo／hi 寫回原本持有該座標的端點，維持書寫順序。
    let remap = |original: usize| if original == lo { lo_next } else { hi_next };
    let start = axis_position(&site.start, change.axis, remap(start_coord));
    let end = site
        .end
        .as_ref()
        .map(|end| axis_position(end, change.axis, remap(axis_coord(end, change.axis))));
    let start_moved = moved(&site.start, start);
    let end_moved = match (&site.end, end) {
        (Some(end), Some((col, row))) => moved(end, (col, row)),
        _ => false,
    };
    if !start_moved && !end_moved {
        // 兩端都沒動：保留原文（大小寫、`$` 位置皆 byte-identical）。
        return SiteRewrite::Keep;
    }
    SiteRewrite::Moved {
        start: formula::endpoint_text(&site.start, start.0, start.1),
        end: match (&site.end, end) {
            (Some(end), Some((col, row))) => Some(formula::endpoint_text(end, col, row)),
            _ => None,
        },
    }
}

/// 該軸的座標上限（不含）。
fn axis_max(axis: Axis) -> usize {
    match axis {
        Axis::Row => MAX_ROWS,
        Axis::Col => MAX_COLS,
    }
}

/// 把端點放到指定軸座標上（另一軸不動）。
fn axis_position(
    endpoint: &crate::formula::RefEndpoint,
    axis: Axis,
    coord: usize,
) -> (usize, usize) {
    match axis {
        Axis::Row => (endpoint.col, coord),
        Axis::Col => (coord, endpoint.row),
    }
}

/// 單軸座標的位移（ADR-0012）：插入 `at <= coord` 右移；刪除時起點用
/// `at < coord`、範圍終點用 `at <= coord`。越界（含插入推到上限）回 `None`。
fn shift_coord(
    coord: usize,
    at: usize,
    kind: StructuralKind,
    is_range_end: bool,
    max: usize,
) -> Option<usize> {
    let next = match kind {
        StructuralKind::Insert => coord + usize::from(at <= coord),
        StructuralKind::Delete => {
            let shifts = if is_range_end {
                at <= coord
            } else {
                at < coord
            };
            coord - usize::from(shifts)
        }
    };
    (next < max).then_some(next)
}

/// 端點映射後是否真的換了座標。
fn moved(endpoint: &crate::formula::RefEndpoint, (col, row): (usize, usize)) -> bool {
    endpoint.col != col || endpoint.row != row
}

/// 站點在該軸上的座標。
fn axis_coord(endpoint: &crate::formula::RefEndpoint, axis: Axis) -> usize {
    match axis {
        Axis::Row => endpoint.row,
        Axis::Col => endpoint.col,
    }
}

/// 在站點原文內只替換兩端 A1 span，其餘 byte 原樣搬移。
fn splice_endpoints(formula: &str, site: &ReferenceSite, start: &str, end: Option<&str>) -> String {
    let raw = &formula[site.span.clone()];
    let mut out = String::with_capacity(raw.len());
    let mut cursor = 0usize;
    push_endpoint(
        &mut out,
        raw,
        &mut cursor,
        &site.start.span,
        start,
        site.span.start,
    );
    if let (Some(endpoint), Some(text)) = (&site.end, end) {
        push_endpoint(
            &mut out,
            raw,
            &mut cursor,
            &endpoint.span,
            text,
            site.span.start,
        );
    }
    out.push_str(&raw[cursor..]);
    out
}

/// 把一個 endpoint span（絕對位移）換成 `text`。
fn push_endpoint(
    out: &mut String,
    raw: &str,
    cursor: &mut usize,
    span: &Range<usize>,
    text: &str,
    base: usize,
) {
    let start = span.start - base;
    let end = span.end - base;
    out.push_str(&raw[*cursor..start]);
    out.push_str(text);
    *cursor = end;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Cell, CellError, CellStyle, Value};

    fn change(sheet: usize, axis: Axis, at: usize, kind: StructuralKind) -> StructuralChange {
        StructuralChange {
            sheet,
            axis,
            at,
            kind,
        }
    }

    fn set(wb: &mut Workbook, sheet: usize, row: usize, col: usize, input: &str) {
        wb.sheets[sheet]
            .set(row, col, Cell::from_input(input))
            .expect("in-bounds set");
    }

    /// 測試端補算：結構調整與改名不再標陳舊或重算；這裡以全公式種子模擬
    /// 提交接縫的整簿補算（ADR-0013）。
    fn recalc(wb: &mut Workbook) {
        let mut seed = crate::formula::all_formula_seed(wb);
        formula::recalc(wb, &mut seed);
    }

    fn formula_at(wb: &Workbook, sheet: usize, row: usize, col: usize) -> Option<String> {
        wb.sheets[sheet]
            .get(row, col)
            .formula
            .map(|f| f.as_str().to_string())
    }

    fn sheet_formulas(wb: &Workbook, sheet: usize) -> Vec<String> {
        let mut texts: Vec<String> = wb.sheets[sheet]
            .iter_cells()
            .filter_map(|(_, cell)| cell.formula.as_ref().map(|f| f.as_str().to_string()))
            .collect();
        texts.sort();
        texts
    }

    fn only_formula(wb: &Workbook) -> String {
        let mut texts: Vec<String> = Vec::new();
        for ws in &wb.sheets {
            for (_, cell) in ws.iter_cells() {
                if let Some(f) = &cell.formula {
                    texts.push(f.as_str().to_string());
                }
            }
        }
        assert_eq!(texts.len(), 1, "預期一條公式，實得 {texts:?}");
        texts.pop().unwrap()
    }

    #[test]
    fn insert_row_shifts_same_sheet_unprefixed_ref() {
        let mut wb = Workbook::new();
        set(&mut wb, 0, 0, 0, "=A5");
        let shift =
            apply(&mut wb, change(0, Axis::Row, 2, StructuralKind::Insert)).expect("insert");
        assert_eq!(shift.skipped, 0);
        assert_eq!(formula_at(&wb, 0, 0, 0).as_deref(), Some("=A6"));
    }

    /// 跨表語意：同表無前綴、自己的顯式前綴、兩方向跨表、無關前綴。
    fn cross_sheet_case(
        axis: Axis,
        kind: StructuralKind,
        sheet1: &[&str],
        data: &[&str],
        other: &[&str],
    ) {
        let mut wb = Workbook::new();
        wb.add_sheet("Data").unwrap();
        wb.add_sheet("Other").unwrap();
        match axis {
            Axis::Row => {
                set(&mut wb, 0, 0, 0, "=A5");
                set(&mut wb, 0, 0, 1, "=Sheet1!A5");
                set(&mut wb, 0, 0, 2, "=Data!A5");
                set(&mut wb, 0, 0, 3, "=Ghost!A5");
                set(&mut wb, 0, 1, 0, "=Other!A5");
                set(&mut wb, 1, 0, 0, "=Sheet1!A5");
                set(&mut wb, 1, 0, 1, "=A5");
                set(&mut wb, 1, 0, 2, "=Other!A5");
                set(&mut wb, 2, 0, 0, "=Data!A5");
            }
            Axis::Col => {
                set(&mut wb, 0, 0, 0, "=E5");
                set(&mut wb, 0, 0, 1, "=Sheet1!E5");
                set(&mut wb, 0, 1, 0, "=Data!E5");
                set(&mut wb, 0, 1, 1, "=Ghost!E5");
                set(&mut wb, 1, 0, 0, "=Sheet1!E5");
                set(&mut wb, 1, 0, 1, "=A5");
                set(&mut wb, 1, 1, 0, "=Other!E5");
                set(&mut wb, 2, 0, 0, "=Data!E5");
            }
        }
        apply(&mut wb, change(0, axis, 2, kind)).expect("structural change");
        let cells: Vec<Option<String>> = match axis {
            Axis::Row => vec![
                formula_at(&wb, 0, 0, 0),
                formula_at(&wb, 0, 0, 1),
                formula_at(&wb, 0, 0, 2),
                formula_at(&wb, 0, 0, 3),
                formula_at(&wb, 0, 1, 0),
            ],
            Axis::Col => vec![
                formula_at(&wb, 0, 0, 0),
                formula_at(&wb, 0, 0, 1),
                formula_at(&wb, 0, 1, 0),
                formula_at(&wb, 0, 1, 1),
            ],
        };
        assert_eq!(
            cells,
            sheet1
                .iter()
                .map(|s| Some(s.to_string()))
                .collect::<Vec<_>>()
        );
        let data_cells: Vec<Option<String>> = match axis {
            Axis::Row => vec![
                formula_at(&wb, 1, 0, 0),
                formula_at(&wb, 1, 0, 1),
                formula_at(&wb, 1, 0, 2),
            ],
            Axis::Col => vec![
                formula_at(&wb, 1, 0, 0),
                formula_at(&wb, 1, 0, 1),
                formula_at(&wb, 1, 1, 0),
            ],
        };
        assert_eq!(
            data_cells,
            data.iter().map(|s| Some(s.to_string())).collect::<Vec<_>>()
        );
        assert_eq!(
            formula_at(&wb, 2, 0, 0),
            Some(other[0].to_string()),
            "其他表之間的參照不得改寫"
        );
    }

    #[test]
    fn row_insert_rewrites_same_own_and_cross_sheet_refs() {
        cross_sheet_case(
            Axis::Row,
            StructuralKind::Insert,
            &["=A6", "=Sheet1!A6", "=Data!A5", "=Ghost!A5", "=Other!A5"],
            &["=Sheet1!A6", "=A5", "=Other!A5"],
            &["=Data!A5"],
        );
    }

    #[test]
    fn row_delete_rewrites_same_own_and_cross_sheet_refs() {
        cross_sheet_case(
            Axis::Row,
            StructuralKind::Delete,
            &["=A4", "=Sheet1!A4", "=Data!A5", "=Ghost!A5", "=Other!A5"],
            &["=Sheet1!A4", "=A5", "=Other!A5"],
            &["=Data!A5"],
        );
    }

    #[test]
    fn col_insert_rewrites_same_own_and_cross_sheet_refs() {
        cross_sheet_case(
            Axis::Col,
            StructuralKind::Insert,
            &["=F5", "=Sheet1!F5", "=Data!E5", "=Ghost!E5"],
            &["=Sheet1!F5", "=A5", "=Other!E5"],
            &["=Data!E5"],
        );
    }

    #[test]
    fn col_delete_rewrites_same_own_and_cross_sheet_refs() {
        cross_sheet_case(
            Axis::Col,
            StructuralKind::Delete,
            &["=D5", "=Sheet1!D5", "=Data!E5", "=Ghost!E5"],
            &["=Sheet1!D5", "=A5", "=Other!E5"],
            &["=Data!E5"],
        );
    }

    /// 範圍表：公式放在不受 `at` 影響的列（或欄），逐格比對原文。
    fn range_case(axis: Axis, kind: StructuralKind, cases: &[(&str, &str)]) {
        let mut wb = Workbook::new();
        for (i, (input, _)) in cases.iter().enumerate() {
            match axis {
                Axis::Row => set(&mut wb, 0, 0, i, input),
                Axis::Col => set(&mut wb, 0, i, 0, input),
            }
        }
        apply(&mut wb, change(0, axis, 5, kind)).expect("structural change");
        for (i, (input, expected)) in cases.iter().enumerate() {
            let got = match axis {
                Axis::Row => formula_at(&wb, 0, 0, i),
                Axis::Col => formula_at(&wb, 0, i, 0),
            };
            assert_eq!(
                got.as_deref(),
                Some(*expected),
                "{axis:?} {kind:?} 案例 {input} 期望 {expected}"
            );
        }
    }

    #[test]
    fn row_insert_moves_or_expands_ranges() {
        // `at` 5 是 0-based，即第 6 列（A6）。
        range_case(
            Axis::Row,
            StructuralKind::Insert,
            &[
                ("=A1:A4", "=A1:A4"),  // 上方
                ("=A6:A8", "=A7:A9"),  // 起點命中
                ("=A5:A8", "=A5:A9"),  // 內部
                ("=A7:A9", "=A8:A10"), // 下方
            ],
        );
    }

    #[test]
    fn row_delete_shrinks_ranges_and_collapses_whole_span() {
        range_case(
            Axis::Row,
            StructuralKind::Delete,
            &[
                ("=A1:A4", "=A1:A4"), // 上方
                ("=A6:A8", "=A6:A7"), // 起點命中
                ("=A5:A8", "=A5:A7"), // 內部
                ("=A4:A7", "=A4:A6"), // 終點命中
                ("=A7:A9", "=A6:A8"), // 下方
                ("=A6:A6", "=#REF!"), // 整段消失
                ("=A6", "=#REF!"),    // 單格消失
            ],
        );
    }

    #[test]
    fn col_insert_moves_or_expands_ranges() {
        // `at` 5 是 0-based，即第 6 欄（F）。
        range_case(
            Axis::Col,
            StructuralKind::Insert,
            &[
                ("=A1:D1", "=A1:D1"),
                ("=F1:H1", "=G1:I1"),
                ("=E1:H1", "=E1:I1"),
                ("=G1:I1", "=H1:J1"),
            ],
        );
    }

    #[test]
    fn col_delete_shrinks_ranges_and_collapses_whole_span() {
        range_case(
            Axis::Col,
            StructuralKind::Delete,
            &[
                ("=A1:D1", "=A1:D1"),
                ("=F1:H1", "=F1:G1"),
                ("=E1:H1", "=E1:G1"),
                ("=D1:G1", "=D1:F1"),
                ("=G1:I1", "=F1:H1"),
                ("=F1:F1", "=#REF!"),
                ("=F1", "=#REF!"),
            ],
        );
    }

    /// 單一公式（放在不受 `at` 影響的座標）套用一次調整後的原文。
    fn range_text(axis: Axis, kind: StructuralKind, at: usize, input: &str) -> String {
        let mut wb = Workbook::new();
        match axis {
            Axis::Row => set(&mut wb, 0, 20, 0, input),
            Axis::Col => set(&mut wb, 0, 0, 20, input),
        }
        apply(&mut wb, change(0, axis, at, kind)).expect("structural change");
        only_formula(&wb)
    }

    #[test]
    fn descending_ranges_normalize_to_lo_hi_before_mapping() {
        // 書寫順序與座標高低相反：起點規則套在 lo、終點規則套在 hi，再寫回
        // 原本持有 lo／hi 的端點；`$` 與冒號以外的原文不動。
        let cases = [
            (
                Axis::Row,
                StructuralKind::Insert,
                0,
                "=SUM(A5:A1)",
                "=SUM(A6:A2)",
            ),
            (
                Axis::Row,
                StructuralKind::Insert,
                2,
                "=SUM(A5:A1)",
                "=SUM(A6:A1)",
            ),
            // at 0 曾對範圍終點做 0 - 1，debug 下溢位 panic。
            (
                Axis::Row,
                StructuralKind::Delete,
                0,
                "=SUM(A5:A1)",
                "=SUM(A4:A1)",
            ),
            (
                Axis::Row,
                StructuralKind::Delete,
                1,
                "=SUM(A6:A2)",
                "=SUM(A5:A2)",
            ),
            // 刪除寫在前的端點（A5）也要收縮。
            (
                Axis::Row,
                StructuralKind::Delete,
                4,
                "=SUM(A5:A1)",
                "=SUM(A4:A1)",
            ),
            (
                Axis::Col,
                StructuralKind::Insert,
                0,
                "=SUM(E1:A1)",
                "=SUM(F1:B1)",
            ),
            (
                Axis::Col,
                StructuralKind::Insert,
                2,
                "=SUM(E1:A1)",
                "=SUM(F1:A1)",
            ),
            (
                Axis::Col,
                StructuralKind::Delete,
                0,
                "=SUM(E1:A1)",
                "=SUM(D1:A1)",
            ),
            (
                Axis::Col,
                StructuralKind::Delete,
                1,
                "=SUM(E1:B1)",
                "=SUM(D1:B1)",
            ),
            (
                Axis::Col,
                StructuralKind::Delete,
                4,
                "=SUM(E1:A1)",
                "=SUM(D1:A1)",
            ),
        ];
        for (axis, kind, at, input, expected) in cases {
            assert_eq!(
                range_text(axis, kind, at, input),
                expected,
                "{axis:?} {kind:?} at {at}: {input}"
            );
        }
    }

    #[test]
    fn structural_change_moves_cells_and_rewrites_their_formulas() {
        // 舊 model 測試搬來的新家：格移動、表上公式與快取值一起看。
        let mut wb = Workbook::new();
        set(&mut wb, 0, 0, 0, "top");
        set(&mut wb, 0, 1, 0, "=A1");
        apply(&mut wb, change(0, Axis::Row, 0, StructuralKind::Insert)).unwrap();
        recalc(&mut wb);
        assert_eq!(wb.sheets[0].get(1, 0).value, Value::Text("top".to_string()));
        assert_eq!(formula_at(&wb, 0, 2, 0).as_deref(), Some("=A2"));
        assert_eq!(wb.sheets[0].get(2, 0).value, Value::Text("top".to_string()));
        apply(&mut wb, change(0, Axis::Row, 0, StructuralKind::Delete)).unwrap();
        assert_eq!(wb.sheets[0].get(0, 0).value, Value::Text("top".to_string()));
        assert_eq!(formula_at(&wb, 0, 1, 0).as_deref(), Some("=A1"));
        assert_eq!(wb.sheets[0].get(1, 0).value, Value::Text("top".to_string()));

        // 刪除命中參照列：公式格本身下移，參照轉 #REF!。
        let mut wb = Workbook::new();
        set(&mut wb, 0, 1, 1, "=A1");
        apply(&mut wb, change(0, Axis::Row, 0, StructuralKind::Delete)).unwrap();
        recalc(&mut wb);
        assert_eq!(formula_at(&wb, 0, 0, 1).as_deref(), Some("=#REF!"));
        assert_eq!(wb.sheets[0].get(0, 1).value, Value::Error(CellError::Ref));
    }

    #[test]
    fn cross_sheet_range_with_prefix_on_both_endpoints_keeps_prefixes() {
        let mut wb = Workbook::new();
        wb.add_sheet("My Sheet").unwrap();
        wb.add_sheet("Other").unwrap();
        set(&mut wb, 2, 0, 0, "=SUM('My Sheet'!A1:'My Sheet'!A5)");
        set(&mut wb, 1, 0, 0, "=SUM('My Sheet'!A1:'My Sheet'!A5)");
        set(&mut wb, 2, 1, 0, "=SUM(Ghost!A1:Ghost!A5)");
        apply(&mut wb, change(1, Axis::Row, 2, StructuralKind::Insert)).unwrap();
        assert_eq!(
            formula_at(&wb, 2, 0, 0).as_deref(),
            Some("=SUM('My Sheet'!A1:'My Sheet'!A6)")
        );
        assert_eq!(
            formula_at(&wb, 1, 0, 0).as_deref(),
            Some("=SUM('My Sheet'!A1:'My Sheet'!A6)")
        );
        assert_eq!(
            formula_at(&wb, 2, 1, 0).as_deref(),
            Some("=SUM(Ghost!A1:Ghost!A5)"),
            "解析不到的表前綴（含範圍）原樣保留"
        );
    }

    #[test]
    fn dollar_markers_survive_and_still_shift() {
        let mut wb = Workbook::new();
        set(&mut wb, 0, 0, 0, "=$A$5+$A5+A$5");
        apply(&mut wb, change(0, Axis::Row, 2, StructuralKind::Insert)).unwrap();
        assert_eq!(formula_at(&wb, 0, 0, 0).as_deref(), Some("=$A$6+$A6+A$6"));

        let mut wb = Workbook::new();
        set(&mut wb, 0, 0, 0, "=$A$5+$A5+A$5");
        apply(&mut wb, change(0, Axis::Row, 2, StructuralKind::Delete)).unwrap();
        assert_eq!(formula_at(&wb, 0, 0, 0).as_deref(), Some("=$A$4+$A4+A$4"));

        // 範圍端點同樣保留 `$`。
        let mut wb = Workbook::new();
        set(&mut wb, 0, 0, 0, "=SUM($A$5:$A$7)");
        apply(&mut wb, change(0, Axis::Row, 2, StructuralKind::Insert)).unwrap();
        assert_eq!(formula_at(&wb, 0, 0, 0).as_deref(), Some("=SUM($A$6:$A$8)"));

        // 欄軸同樣保留 `$`。
        let mut wb = Workbook::new();
        set(&mut wb, 0, 0, 0, "=$E$1+$E1+E$1");
        apply(&mut wb, change(0, Axis::Col, 2, StructuralKind::Insert)).unwrap();
        assert_eq!(formula_at(&wb, 0, 0, 0).as_deref(), Some("=$F$1+$F1+F$1"));
    }

    #[test]
    fn quoted_sheet_names_resolve_case_insensitively() {
        let mut wb = Workbook::new();
        wb.add_sheet("My Sheet").unwrap();
        wb.add_sheet("O'Brien").unwrap();
        // 被調整的是 `My Sheet`（index 1）。
        set(&mut wb, 1, 0, 0, "='My Sheet'!A5");
        set(&mut wb, 1, 1, 0, "='my sheet'!A5");
        set(&mut wb, 0, 0, 0, "='My Sheet'!A5");
        set(&mut wb, 0, 0, 1, "='O''Brien'!A5");
        set(&mut wb, 2, 0, 0, "='My Sheet'!A5");
        apply(&mut wb, change(1, Axis::Row, 2, StructuralKind::Insert)).unwrap();
        assert_eq!(formula_at(&wb, 1, 0, 0).as_deref(), Some("='My Sheet'!A6"));
        assert_eq!(formula_at(&wb, 1, 1, 0).as_deref(), Some("='my sheet'!A6"));
        assert_eq!(formula_at(&wb, 0, 0, 0).as_deref(), Some("='My Sheet'!A6"));
        assert_eq!(formula_at(&wb, 0, 0, 1).as_deref(), Some("='O''Brien'!A5"));
        assert_eq!(formula_at(&wb, 2, 0, 0).as_deref(), Some("='My Sheet'!A6"));

        // 改調整 `O'Brien` 本身：跳脫引號的前綴（case-insensitive）也要命中。
        apply(&mut wb, change(2, Axis::Row, 2, StructuralKind::Insert)).unwrap();
        assert_eq!(
            formula_at(&wb, 0, 0, 1).as_deref(),
            Some("='O''Brien'!A6"),
            "`''` 正規化後要解析到被調整的表"
        );
        assert_eq!(
            formula_at(&wb, 0, 0, 0).as_deref(),
            Some("='My Sheet'!A6"),
            "指向別表的前綴不動"
        );
    }

    #[test]
    fn out_of_bounds_references_become_bare_ref() {
        // #117：倒數第二列／欄仍在 grid 內，移位後落到最後一格；最後一格
        // 再往外才是越界。
        let mut wb = Workbook::new();
        wb.add_sheet("Data").unwrap();
        set(&mut wb, 0, 0, 0, "=A1048575");
        set(&mut wb, 0, 0, 1, "=Sheet1!A1048575:A1048576");
        set(&mut wb, 1, 0, 0, "=Sheet1!A1048576");
        apply(&mut wb, change(0, Axis::Row, 0, StructuralKind::Insert)).unwrap();
        assert_eq!(
            sheet_formulas(&wb, 0),
            vec!["=#REF!", "=A1048576"],
            "倒數第二列移位後仍在 grid 內；尾端越界整段收成裸 #REF!"
        );
        assert_eq!(sheet_formulas(&wb, 1), vec!["=#REF!"]);

        let mut wb = Workbook::new();
        set(&mut wb, 0, 0, 0, "=XFC1");
        set(&mut wb, 0, 0, 1, "=Sheet1!XFD1");
        set(&mut wb, 0, 0, 2, "=XFC1:XFD1");
        apply(&mut wb, change(0, Axis::Col, 0, StructuralKind::Insert)).unwrap();
        assert_eq!(
            sheet_formulas(&wb, 0),
            vec!["=#REF!", "=#REF!", "=XFD1"],
            "倒數第二欄移位後仍在 grid 內；欄越界（含範圍）一律裸 #REF!"
        );
    }

    #[test]
    fn unparseable_formula_keeps_text_counts_skipped_and_neighbours_shift() {
        let mut wb = Workbook::new();
        set(&mut wb, 0, 0, 0, "=SUMIF(A:A,A1,B:B)");
        set(&mut wb, 0, 0, 1, "=A5+1");
        set(&mut wb, 0, 4, 0, "1");
        let shift =
            apply(&mut wb, change(0, Axis::Row, 2, StructuralKind::Insert)).expect("insert");
        assert_eq!(shift.skipped, 1);
        assert_eq!(
            formula_at(&wb, 0, 0, 0).as_deref(),
            Some("=SUMIF(A:A,A1,B:B)"),
            "語法外公式原文不得改寫"
        );
        assert_eq!(formula_at(&wb, 0, 0, 1).as_deref(), Some("=A6+1"));
        recalc(&mut wb);
        assert_eq!(
            wb.sheets[0].get(0, 1).value,
            Value::Number(2.0),
            "鄰居照常重算"
        );
        assert_eq!(
            wb.sheets[0].get(0, 0).value,
            Value::Error(CellError::Value),
            "語法外公式以種子參與接縫補算"
        );
    }

    #[test]
    fn structural_change_rewrites_formula_and_leaves_recalculation_to_the_seam() {
        // ADR-0013：結構調整只改寫；陳舊推導與重算都屬提交接縫。
        let mut wb = Workbook::new();
        set(&mut wb, 0, 1, 0, "41");
        // 哨兵快取：結構調整不得自行重算（重算屬提交接縫）。
        wb.sheets[0]
            .set(
                0,
                0,
                Cell {
                    formula: Some(Formula::new("=A2+1")),
                    value: Value::Number(999.0),
                    style: CellStyle {
                        fill: None,
                        font_colour: None,
                        alignment: None,
                    },
                },
            )
            .expect("in-bounds");
        apply(&mut wb, change(0, Axis::Row, 0, StructuralKind::Insert)).expect("insert");
        let cell = wb.sheets[0].get(1, 0);
        assert_eq!(cell.formula.unwrap().as_str(), "=A3+1");
        assert_eq!(cell.value, Value::Number(999.0), "結構調整不得自行重算");
        recalc(&mut wb);
        assert_eq!(
            wb.sheets[0].get(1, 0).value,
            Value::Number(42.0),
            "接縫補算後快取值正確"
        );
    }

    #[test]
    fn cross_sheet_cached_value_is_recalculated_after_the_seam_recalc() {
        let mut wb = Workbook::new();
        wb.add_sheet("Data").unwrap();
        set(&mut wb, 0, 0, 0, "=SUM(Data!A1:A2)");
        set(&mut wb, 1, 0, 0, "7");
        set(&mut wb, 1, 1, 0, "20");
        let shift =
            apply(&mut wb, change(1, Axis::Row, 0, StructuralKind::Delete)).expect("delete");
        assert_eq!(shift.skipped, 0);
        assert_eq!(
            formula_at(&wb, 0, 0, 0).as_deref(),
            Some("=SUM(Data!A1:A1)")
        );
        assert_eq!(wb.sheets[0].get(0, 0).value, Value::Empty);
        recalc(&mut wb);
        assert_eq!(wb.sheets[0].get(0, 0).value, Value::Number(20.0));
    }

    #[test]
    fn oracle_rewrite_reparses_to_expected_mapping() {
        // 獨立字面量 oracle：改寫後 re-parse 的座標須等於期望原文的座標。
        let row_input = "=A1+A3+A3:A3+A1:A2+A2:A4+A5:A6";
        let row_cases = [
            (StructuralKind::Insert, 0, "=A2+A4+A4:A4+A2:A3+A3:A5+A6:A7"),
            (StructuralKind::Insert, 1, "=A1+A4+A4:A4+A1:A3+A3:A5+A6:A7"),
            (StructuralKind::Insert, 2, "=A1+A4+A4:A4+A1:A2+A2:A5+A6:A7"),
            (StructuralKind::Insert, 3, "=A1+A3+A3:A3+A1:A2+A2:A5+A6:A7"),
            (StructuralKind::Insert, 4, "=A1+A3+A3:A3+A1:A2+A2:A4+A6:A7"),
            (
                StructuralKind::Delete,
                0,
                "=#REF!+A2+A2:A2+A1:A1+A1:A3+A4:A5",
            ),
            (StructuralKind::Delete, 1, "=A1+A2+A2:A2+A1:A1+A2:A3+A4:A5"),
            (
                StructuralKind::Delete,
                2,
                "=A1+#REF!+#REF!+A1:A2+A2:A3+A4:A5",
            ),
            (StructuralKind::Delete, 3, "=A1+A3+A3:A3+A1:A2+A2:A3+A4:A5"),
            (StructuralKind::Delete, 4, "=A1+A3+A3:A3+A1:A2+A2:A4+A5:A5"),
        ];
        let col_input = "=A1+C1+C1:C1+A1:B1+B1:D1+E1:F1";
        let col_cases = [
            (StructuralKind::Insert, 0, "=B1+D1+D1:D1+B1:C1+C1:E1+F1:G1"),
            (StructuralKind::Insert, 1, "=A1+D1+D1:D1+A1:C1+C1:E1+F1:G1"),
            (StructuralKind::Insert, 2, "=A1+D1+D1:D1+A1:B1+B1:E1+F1:G1"),
            (StructuralKind::Insert, 3, "=A1+C1+C1:C1+A1:B1+B1:E1+F1:G1"),
            (StructuralKind::Insert, 4, "=A1+C1+C1:C1+A1:B1+B1:D1+F1:G1"),
            (
                StructuralKind::Delete,
                0,
                "=#REF!+B1+B1:B1+A1:A1+A1:C1+D1:E1",
            ),
            (StructuralKind::Delete, 1, "=A1+B1+B1:B1+A1:A1+B1:C1+D1:E1"),
            (
                StructuralKind::Delete,
                2,
                "=A1+#REF!+#REF!+A1:B1+B1:C1+D1:E1",
            ),
            (StructuralKind::Delete, 3, "=A1+C1+C1:C1+A1:B1+B1:C1+D1:E1"),
            (StructuralKind::Delete, 4, "=A1+C1+C1:C1+A1:B1+B1:D1+E1:E1"),
        ];
        for (axis, input, cases) in [
            (Axis::Row, row_input, &row_cases[..]),
            (Axis::Col, col_input, &col_cases[..]),
        ] {
            for (kind, at, expected) in cases {
                let mut wb = Workbook::new();
                match axis {
                    Axis::Row => set(&mut wb, 0, 20, 0, input),
                    Axis::Col => set(&mut wb, 0, 0, 20, input),
                }
                apply(&mut wb, change(0, axis, *at, *kind)).expect("structural change");
                let got = only_formula(&wb);
                let got_ast = formula::parse(&got).unwrap_or_else(|e| {
                    panic!("{axis:?} {kind:?} at {at}: 改寫後無法解析 {got:?}: {e}")
                });
                let expected_ast = formula::parse(expected).expect("期望原文可解析");
                assert_eq!(
                    got_ast, expected_ast,
                    "{axis:?} {kind:?} at {at}: 改寫為 {got:?}，期望 {expected:?}"
                );
            }
        }
    }

    #[test]
    fn refused_insert_leaves_workbook_untouched() {
        let mut wb = Workbook::new();
        set(&mut wb, 0, 0, 0, "=A1+1");
        set(&mut wb, 0, MAX_ROWS - 1, 0, "last");
        let before = wb.clone();
        let got = apply(&mut wb, change(0, Axis::Row, 0, StructuralKind::Insert));
        assert_eq!(
            got,
            Err(ModelError::OutOfBounds {
                row: MAX_ROWS - 1,
                col: 0
            })
        );
        assert_eq!(wb, before, "被拒絕的插入不得改寫公式或重算");

        let mut wb = Workbook::new();
        set(&mut wb, 0, 0, 0, "=A1+1");
        set(&mut wb, 0, 0, MAX_COLS - 1, "last");
        let before = wb.clone();
        let got = apply(&mut wb, change(0, Axis::Col, 0, StructuralKind::Insert));
        assert_eq!(
            got,
            Err(ModelError::OutOfBounds {
                row: 0,
                col: MAX_COLS - 1
            })
        );
        assert_eq!(wb, before);
    }

    #[test]
    fn shift_maps_cursor_rows_and_columns() {
        let insert_row = StructuralShift {
            sheet: 0,
            axis: Axis::Row,
            at: 2,
            kind: StructuralKind::Insert,
            skipped: 0,
        };
        assert_eq!(insert_row.map_row(1), Some(1), "插入點上方不動");
        assert_eq!(insert_row.map_row(2), Some(3), "插入點本身下移");
        assert_eq!(insert_row.map_row(3), Some(4), "插入點下方下移");
        assert_eq!(insert_row.map_col(7), Some(7), "列操作不動欄");

        let delete_row = StructuralShift {
            kind: StructuralKind::Delete,
            ..insert_row
        };
        assert_eq!(delete_row.map_row(1), Some(1), "刪除點上方不動");
        assert_eq!(delete_row.map_row(2), Some(2), "刪除點留在原位");
        assert_eq!(delete_row.map_row(3), Some(2), "刪除點下方上移");

        let insert_col = StructuralShift {
            axis: Axis::Col,
            kind: StructuralKind::Insert,
            ..delete_row
        };
        assert_eq!(insert_col.map_col(1), Some(1));
        assert_eq!(insert_col.map_col(2), Some(3));
        assert_eq!(insert_col.map_col(3), Some(4));
        assert_eq!(insert_col.map_row(2), Some(2), "欄操作不動列");

        let delete_col = StructuralShift {
            kind: StructuralKind::Delete,
            ..insert_col
        };
        assert_eq!(delete_col.map_col(1), Some(1));
        assert_eq!(delete_col.map_col(2), Some(2));
        assert_eq!(delete_col.map_col(3), Some(2));

        let overflow_row = StructuralShift {
            axis: Axis::Row,
            kind: StructuralKind::Insert,
            at: MAX_ROWS - 1,
            ..delete_col
        };
        assert_eq!(overflow_row.map_row(MAX_ROWS - 1), None);
        assert_eq!(overflow_row.map_row(MAX_ROWS - 2), Some(MAX_ROWS - 2));
        let overflow_col = StructuralShift {
            axis: Axis::Col,
            kind: StructuralKind::Insert,
            at: MAX_COLS - 1,
            ..overflow_row
        };
        assert_eq!(overflow_col.map_col(MAX_COLS - 1), None);
        assert_eq!(overflow_col.map_col(MAX_COLS - 2), Some(MAX_COLS - 2));

        // 目標語意：刪到自己的列／欄就消失，其他座標沿用游標映射。
        assert_eq!(insert_row.map_target(2, 7), Some((3, 7)));
        assert_eq!(delete_row.map_target(2, 7), None);
        assert_eq!(delete_row.map_target(3, 7), Some((2, 7)));
        assert_eq!(delete_col.map_target(2, 2), None);
        assert_eq!(delete_col.map_target(2, 1), Some((2, 1)));
        assert_eq!(insert_col.map_target(2, 2), Some((2, 3)));
        assert_eq!(overflow_row.map_target(MAX_ROWS - 1, 0), None);
    }

    #[test]
    fn rename_rewrites_explicit_prefixes_across_sheets() {
        let mut wb = Workbook::new();
        wb.add_sheet("Data").unwrap();
        wb.add_sheet("Other").unwrap();
        set(&mut wb, 1, 0, 0, "11");
        set(&mut wb, 0, 0, 0, "=Data!A1");
        set(&mut wb, 0, 0, 1, "='data'!B2");
        set(&mut wb, 0, 0, 2, "=SUM(Data!A1:B2)");
        set(&mut wb, 0, 0, 3, "=Data!A1+A1+Other!A1");
        set(&mut wb, 0, 0, 4, "=\"Data!A1\"&Data!A1");
        set(&mut wb, 0, 0, 5, "=SUM(A1:Data!B2)");
        set(&mut wb, 1, 0, 1, "=Data!A1");
        set(&mut wb, 2, 0, 0, "=Data!A1");

        let outcome = rename_sheet(&mut wb, 1, "My Sheet").expect("rename");
        recalc(&mut wb);

        assert_eq!(
            outcome,
            RenameOutcome {
                changed: true,
                skipped: 0
            }
        );
        assert_eq!(wb.sheets[1].name, "My Sheet");
        assert_eq!(formula_at(&wb, 0, 0, 0).as_deref(), Some("='My Sheet'!A1"));
        assert_eq!(
            formula_at(&wb, 0, 0, 1).as_deref(),
            Some("='My Sheet'!B2"),
            "大小寫無關、引號形式照樣命中"
        );
        assert_eq!(
            formula_at(&wb, 0, 0, 2).as_deref(),
            Some("=SUM('My Sheet'!A1:B2)")
        );
        assert_eq!(
            formula_at(&wb, 0, 0, 3).as_deref(),
            Some("='My Sheet'!A1+A1+Other!A1"),
            "無前綴與無關前綴不動"
        );
        assert_eq!(
            formula_at(&wb, 0, 0, 4).as_deref(),
            Some("=\"Data!A1\"&'My Sheet'!A1"),
            "字串字面量不動"
        );
        assert_eq!(
            formula_at(&wb, 0, 0, 5).as_deref(),
            Some("=SUM(A1:'My Sheet'!B2)"),
            "只有第二端帶前綴時只換一次（span 去重）"
        );
        assert_eq!(
            formula_at(&wb, 1, 0, 1).as_deref(),
            Some("='My Sheet'!A1"),
            "自己的顯式前綴也改寫"
        );
        assert_eq!(
            formula_at(&wb, 2, 0, 0).as_deref(),
            Some("='My Sheet'!A1"),
            "其他表的跨表前綴也改寫"
        );
        assert_eq!(
            wb.sheets[0].get(0, 0).value,
            Value::Number(11.0),
            "接縫須重算快取值"
        );
        assert_eq!(
            wb.sheets[0].get(0, 2).value,
            Value::Number(22.0),
            "範圍首前綴改寫後仍歸新表（A1:B2 含 Data!B1 的 11）"
        );
    }

    #[test]
    fn rename_rewrites_prefix_on_both_range_endpoints() {
        let mut wb = Workbook::new();
        wb.add_sheet("Data").unwrap();
        set(&mut wb, 0, 0, 0, "=SUM(Data!A1:Data!B2)");
        set(&mut wb, 1, 0, 0, "1");
        set(&mut wb, 1, 1, 1, "2");

        let outcome = rename_sheet(&mut wb, 1, "Nums").expect("rename");
        recalc(&mut wb);

        assert_eq!(outcome.skipped, 0);
        assert_eq!(
            formula_at(&wb, 0, 0, 0).as_deref(),
            Some("=SUM(Nums!A1:Nums!B2)"),
            "範圍兩端的前綴都要改寫，否則語法拒絕跨表範圍"
        );
        assert_eq!(wb.sheets[0].get(0, 0).value, Value::Number(3.0));
    }

    #[test]
    fn rename_rewrites_quoted_old_name_and_doubles_new_apostrophes() {
        let mut wb = Workbook::new();
        wb.add_sheet("My Data").unwrap();
        set(&mut wb, 0, 0, 0, "=SUM('My Data'!A1:'My Data'!B2)");

        let outcome = rename_sheet(&mut wb, 1, "O'Brien").expect("rename");

        assert!(outcome.changed);
        assert_eq!(wb.sheets[1].name, "O'Brien");
        assert_eq!(
            formula_at(&wb, 0, 0, 0).as_deref(),
            Some("=SUM('O''Brien'!A1:'O''Brien'!B2)"),
            "舊名含引號也要命中，新名含單引號要跳脫成 ''"
        );
    }

    #[test]
    fn case_only_rename_changes_name_and_rewrites_nothing() {
        let mut wb = Workbook::new();
        wb.add_sheet("Data").unwrap();
        set(&mut wb, 1, 0, 0, "5");
        set(&mut wb, 0, 0, 0, "=Data!A1");

        let outcome = rename_sheet(&mut wb, 1, "DATA").expect("rename");

        assert_eq!(
            outcome,
            RenameOutcome {
                changed: true,
                skipped: 0
            }
        );
        assert_eq!(wb.sheets[1].name, "DATA");
        assert_eq!(
            formula_at(&wb, 0, 0, 0).as_deref(),
            Some("=Data!A1"),
            "大小寫僅差異不改寫前綴"
        );
        recalc(&mut wb);
        assert_eq!(
            wb.sheets[0].get(0, 0).value,
            Value::Number(5.0),
            "補算後大小寫改名的值正確"
        );
    }

    #[test]
    fn case_only_rename_still_counts_unparseable_formulas() {
        let mut wb = Workbook::new();
        wb.add_sheet("Data").unwrap();
        set(&mut wb, 0, 0, 0, "=SUMIF(A:A,A1,B:B)");

        let outcome = rename_sheet(&mut wb, 1, "DATA").expect("rename");

        assert_eq!(
            outcome,
            RenameOutcome {
                changed: true,
                skipped: 1
            },
            "大小寫僅差異不改寫，但仍要掃描並計數語法外公式"
        );
        assert_eq!(wb.sheets[1].name, "DATA");
        assert_eq!(
            formula_at(&wb, 0, 0, 0).as_deref(),
            Some("=SUMIF(A:A,A1,B:B)"),
            "語法外公式原文保留"
        );
    }

    #[test]
    fn identical_name_rename_is_a_true_no_op() {
        let mut wb = Workbook::new();
        set(&mut wb, 0, 0, 0, "=1+1");
        let before = wb.clone();

        let outcome = rename_sheet(&mut wb, 0, "Sheet1").expect("rename");

        assert_eq!(
            outcome,
            RenameOutcome {
                changed: false,
                skipped: 0
            }
        );
        assert_eq!(wb, before, "同名改名不得改寫或重算");
        assert_eq!(wb.sheets[0].get(0, 0).value, Value::Empty);
    }

    #[test]
    fn rename_rejects_duplicate_invalid_and_out_of_range_names() {
        let mut wb = Workbook::new();
        wb.add_sheet("Data").unwrap();

        assert_eq!(
            rename_sheet(&mut wb, 1, "sheet1"),
            Err(ModelError::BadSheetName("sheet1".to_string()))
        );
        assert_eq!(
            rename_sheet(&mut wb, 1, ""),
            Err(ModelError::BadSheetName(String::new()))
        );
        assert_eq!(
            rename_sheet(&mut wb, 1, "x/y"),
            Err(ModelError::BadSheetName("x/y".to_string()))
        );
        assert_eq!(
            rename_sheet(&mut wb, 1, "Sheet1"),
            Err(ModelError::BadSheetName("Sheet1".to_string()))
        );
        assert_eq!(
            rename_sheet(&mut wb, 9, "New"),
            Err(ModelError::OutOfBounds { row: 9, col: 0 })
        );
        assert_eq!(wb.sheets[1].name, "Data");
    }

    #[test]
    fn unparseable_formula_keeps_text_and_counts_once() {
        let mut wb = Workbook::new();
        wb.add_sheet("Data").unwrap();
        wb.add_sheet("Other").unwrap();
        set(&mut wb, 0, 0, 0, "=SUMIF(A:A,A1,B:B)");
        set(&mut wb, 0, 0, 1, "=Data!A1");
        set(&mut wb, 0, 0, 2, "=Other!A1");

        let outcome = rename_sheet(&mut wb, 1, "Nums").expect("rename");

        assert_eq!(outcome.skipped, 1, "語法外公式只計一次");
        assert_eq!(
            formula_at(&wb, 0, 0, 0).as_deref(),
            Some("=SUMIF(A:A,A1,B:B)"),
            "語法外公式原文保留"
        );
        assert_eq!(
            formula_at(&wb, 0, 0, 1).as_deref(),
            Some("=Nums!A1"),
            "可解析的鄰居照常改寫"
        );
        assert_eq!(
            formula_at(&wb, 0, 0, 2).as_deref(),
            Some("=Other!A1"),
            "無關前綴不動"
        );
    }

    #[test]
    fn apply_preserves_the_frozen_panes() {
        // #198：`structural::apply` 就地改 `Worksheet`，凍結（含每軸各自）
        // 不隨列／欄搬移；分割線是固定列數／欄數。
        use crate::model::FrozenPanes;
        let mut wb = Workbook::new();
        wb.sheets[0]
            .set_frozen(FrozenPanes::new(2, 3))
            .expect("freeze");
        set(&mut wb, 0, 5, 5, "x");
        apply(&mut wb, change(0, Axis::Row, 1, StructuralKind::Insert)).expect("insert row");
        apply(&mut wb, change(0, Axis::Col, 0, StructuralKind::Delete)).expect("delete col");
        assert_eq!(wb.sheets[0].frozen(), FrozenPanes::new(2, 3));
    }

    #[test]
    fn apply_refuses_a_shift_that_would_push_a_merge_across_the_split() {
        // 凍結 2 列、合併 A1:A2 在凍結側；插在最上方會推到 A2:A3、跨線。
        use crate::model::FrozenPanes;
        let mut wb = Workbook::new();
        set(&mut wb, 0, 0, 0, "anchor");
        wb.sheets[0].apply_load_merges([crate::model::MergeRect::new(0, 0, 1, 0)]);
        wb.sheets[0]
            .set_frozen(FrozenPanes::new(2, 0))
            .expect("freeze");
        let before = wb.clone();
        let error = apply(&mut wb, change(0, Axis::Row, 0, StructuralKind::Insert))
            .expect_err("crossing shift must be refused");
        assert!(matches!(error, crate::model::ModelError::FreezeCut(_)));
        assert_eq!(wb, before, "refused shift writes nothing");
    }

    #[test]
    fn structural_has_no_forbidden_sibling_dependency() {
        let src = include_str!("structural.rs");
        for sibling in ["app", "ui", "vim", "io", "config"] {
            assert!(
                !src.contains(&format!("crate::{sibling}")),
                "structural.rs must not depend on sibling `{sibling}`"
            );
            assert!(
                !src.contains(&format!("super::{sibling}")),
                "structural.rs must not depend on sibling `{sibling}`"
            );
            assert!(
                !src.contains(&format!("mod {sibling}")),
                "structural.rs must not declare sibling `{sibling}`"
            );
        }
    }
}
