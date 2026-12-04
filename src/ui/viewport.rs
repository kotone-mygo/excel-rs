//! 視窗幾何：每幀一次的視窗推導、可見行／欄預算、顯示列高、高度感知原點與游標列可見性。
//!
//! 屬顯示層；[`derive`] 是唯一推導來源，回傳的 [`Slice`] 由 `app` 存回視窗並交給
//! [`crate::ui::draw`] 繪製。依賴方向：`model` + 共用 `text` + `editor`（只取
//! [`EditRow`] 作量測輸入），不依 `app`。

#[cfg(test)]
use std::cell::Cell;
use std::cell::{OnceCell, Ref, RefCell, RefMut};
use std::collections::HashMap;
use std::ops::Range;

use ratatui::layout::Rect;

use crate::editor::EditRow;
use crate::model::{Align, MAX_COLS, MAX_ROWS, MIN_COL_WIDTH, MergeRect, Worksheet};
use crate::text::{align_line, split_at_display_width};

use super::{
    DIVIDER_W, GRID_OVERHEAD_W, ROW_HEADER_W, TABLE_BORDER_W, cell_text, hard_line_slices,
};

/// 欄距：可見欄預算（[`col_draw_cost`]）與表格排版（`Table::column_spacing`）共用。
pub const COLUMN_SPACING: u16 = 1;

/// 跨幀保留的視窗與捲動錨點（[`derive`] 的輸入與輸出）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Viewport {
    /// 可捲動區的列原點（下界是凍結列數）。
    pub top: usize,
    /// 可捲動區的欄原點（下界是凍結欄數）。
    pub left: usize,
    /// 可捲動區的可見行預算。
    pub lines: usize,
    /// 可捲動區的可見欄預算。
    pub cols: usize,
    /// 實際繪製的凍結列數（凍結設定經終端高度裁切後）。
    pub frozen_rows: usize,
    /// 凍結段的顯示行上限（可見行扣掉分割線與可捲動區保留的一行；`0` 表
    /// 不畫凍結段）。這是預算，不是實際佔用的行數；`frozen_rows > 0` 時必
    /// 大於 0。
    pub frozen_line_budget: usize,
    /// 實際繪製的凍結欄數（凍結設定經終端寬度裁切後）。
    pub frozen_cols: usize,
}

impl Default for Viewport {
    /// 首幀前的預設預算（原點 0/0，20 行 × 8 欄，無凍結）。
    fn default() -> Self {
        Self {
            top: 0,
            left: 0,
            lines: 20,
            cols: 8,
            frozen_rows: 0,
            frozen_line_budget: 0,
            frozen_cols: 0,
        }
    }
}

/// 一列的列高：非內容驅動的存量列高，或內容驅動的顯示列高。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowHeight {
    /// W 關且無格內換行：存量列高。
    Stored(usize),
    /// W 開或含格內換行：封頂於所屬區段可見行數的顯示列高。
    Display(usize),
}

impl RowHeight {
    /// 這一列的列高（兩種變體共用）。
    pub fn height(self) -> usize {
        match self {
            Self::Stored(height) | Self::Display(height) => height,
        }
    }

    /// 內容驅動時回 `Some(顯示列高)`；否則 `None`（狀態列單值）。
    pub fn display_height(self) -> Option<usize> {
        match self {
            Self::Stored(_) => None,
            Self::Display(height) => Some(height),
        }
    }
}

/// 當幀一列：顯示列高，W 開啟或含格內換行時另帶各可見欄折行。
#[derive(Debug)]
pub struct RowLayout {
    /// 顯示列高。
    pub height: usize,
    /// 各可見欄折行；`None` 表示本列不折行（走溢出顯示）。
    pub wrapped: Option<Vec<Vec<String>>>,
}

/// 當幀切片：[`derive`] 的完整結果。
#[derive(Debug)]
pub struct Slice {
    /// 當幀視窗。
    pub viewport: Viewport,
    /// 凍結列切片（列 0 起、長度為 `viewport.frozen_rows`）。
    pub frozen: Vec<RowLayout>,
    /// 自 `viewport.top` 起、長度為 `min(lines, MAX_ROWS - top)` 的可捲動列。
    pub rows: Vec<RowLayout>,
}

/// 切片中的一個繪製列：絕對列號、是否屬凍結段、該列的配置。
#[derive(Debug, Clone, Copy)]
pub struct VisibleRow<'a> {
    /// 絕對列號。
    pub row: usize,
    /// 是否屬凍結段（`false` 表示可捲動段）。
    pub frozen: bool,
    /// 該列的顯示配置。
    pub layout: &'a RowLayout,
}

impl Slice {
    /// 是否有水平分割線列（凍結列與可捲動列之間）。
    pub fn has_row_divider(&self) -> bool {
        !self.frozen.is_empty()
    }

    /// 是否有垂直分割線欄（凍結欄與可捲動欄之間）。
    pub fn has_col_divider(&self) -> bool {
        self.viewport.frozen_cols > 0
    }

    /// 第 `offset` 個繪製列（0 起；凍結列在前、可捲動列在後）。
    ///
    /// 水平分割線列不在其中：它由 [`crate::ui::draw`] 產生。
    pub fn data_row(&self, offset: usize) -> Option<VisibleRow<'_>> {
        let frozen = self.frozen.len();
        if offset < frozen {
            return Some(VisibleRow {
                row: offset,
                frozen: true,
                layout: self.frozen.get(offset)?,
            });
        }
        let scroll_offset = offset - frozen;
        Some(VisibleRow {
            row: self.viewport.top + scroll_offset,
            frozen: false,
            layout: self.rows.get(scroll_offset)?,
        })
    }

    /// 繪製列總數（凍結列 + 可捲動列；不含分割線列）。
    pub fn data_row_count(&self) -> usize {
        self.frozen.len() + self.rows.len()
    }
}

/// 每幀命中幾何：由當幀 [`Slice`] 與 grid 區塊產出，供下一個事件使用。
///
/// 與繪製同一份事實（ADR-0022）：只留命中需要的資料——grid 區塊（含邊框）、
/// 視窗原點、凍結數、各可見列高（凍結段與可捲動段）與各可見欄寬；命中函式
/// 不重算排版常數。
#[derive(Debug, Clone, Default)]
pub struct HitGeometry {
    /// grid 區塊（含上下左右邊框，與 [`crate::ui::draw`] 同一塊）。
    grid: Rect,
    /// 可捲動區的列原點（切片第一可捲動列的絕對列號）。
    top: usize,
    /// 可捲動區的欄原點（切片第一可捲動欄的絕對欄號）。
    left: usize,
    /// 凍結列的顯示列高（自列 0 起）。
    frozen_row_heights: Vec<u16>,
    /// 可捲動列的顯示列高（自 `top` 起）。
    row_heights: Vec<u16>,
    /// 凍結欄的欄寬（自欄 0 起）。
    frozen_col_widths: Vec<u16>,
    /// 可捲動欄的欄寬（自 `left` 起）。
    col_widths: Vec<u16>,
}

impl HitGeometry {
    /// 由當幀切片與 grid 區塊建幾何：同一次推導的切片，不另算排版。
    pub fn from_slice(grid: Rect, slice: &Slice, sheet: &Worksheet) -> Self {
        let viewport = slice.viewport;
        let left = viewport.left;
        let end = painted_end(left, viewport.cols);
        let col_widths = (left..end).map(|c| sheet.col_width(c)).collect();
        let row_heights = slice
            .rows
            .iter()
            .map(|row| u16::try_from(row.height).unwrap_or(u16::MAX))
            .collect();
        let frozen_row_heights = slice
            .frozen
            .iter()
            .map(|row| u16::try_from(row.height).unwrap_or(u16::MAX))
            .collect();
        let frozen_col_widths = (0..viewport.frozen_cols)
            .map(|c| sheet.col_width(c))
            .collect();
        Self {
            grid,
            top: viewport.top,
            left,
            frozen_row_heights,
            row_heights,
            frozen_col_widths,
            col_widths,
        }
    }

    /// 是否有水平分割線列（凍結列與可捲動列之間）。
    fn has_row_divider(&self) -> bool {
        !self.frozen_row_heights.is_empty()
    }

    /// 是否有垂直分割線欄（凍結欄與可捲動欄之間）。
    fn has_col_divider(&self) -> bool {
        !self.frozen_col_widths.is_empty()
    }
}

/// grid 命中邊界（不含邊框的內緣與資料區起點）。
struct GridBounds {
    /// 第一可見資料列（欄名列之下）。
    data_top: u16,
    /// 第一可見資料欄（列號欄與欄距之後）。
    data_left: u16,
    /// 內緣右界（不含右邊框）。
    inner_right: u16,
    /// 內緣下界（不含下邊框）。
    inner_bottom: u16,
}

/// 由 grid 區塊推命中邊界；空區塊回 `None`（不 panic）。
fn grid_bounds(geometry: &HitGeometry) -> Option<GridBounds> {
    let grid = geometry.grid;
    if grid.width == 0 || grid.height == 0 {
        return None;
    }
    // 內緣不含四邊邊框：`Borders::ALL` 每邊 `TABLE_BORDER_W / 2`（左右合計
    // 即 [`TABLE_BORDER_W`]）；右／下邊框本身不命中。
    let border = TABLE_BORDER_W / 2;
    let inner_left = grid.x.checked_add(border)?;
    let inner_top = grid.y.checked_add(border)?;
    let inner_right = grid.x.checked_add(grid.width)?.checked_sub(border)?;
    let inner_bottom = grid.y.checked_add(grid.height)?.checked_sub(border)?;
    // 內緣第一列是欄名列；資料列自下一列起。
    let data_top = inner_top.checked_add(1)?;
    // 列號欄 + 欄距之後才是第一欄資料；右側空白與邊框不命中。
    let data_left = inner_left
        .checked_add(ROW_HEADER_W)?
        .checked_add(COLUMN_SPACING)?;
    Some(GridBounds {
        data_top,
        data_left,
        inner_right,
        inner_bottom,
    })
}

/// 一個畫得出的格帶：一列（垂直）或一欄（水平）在螢幕上的起點與長度。
///
/// 凍結段與可捲動段各產生自己的格帶；分割線列／欄不產生格帶（不接受命中）。
#[derive(Debug, Clone, Copy)]
struct CellSpan {
    /// 絕對列號或欄號。
    index: usize,
    /// 螢幕上的起始座標（含）。
    start: u16,
    /// 長度（至少 1；被邊框裁切時縮短）。
    extent: u16,
}

impl CellSpan {
    /// 結束座標（不含）。
    fn end(&self) -> u16 {
        self.start.saturating_add(self.extent)
    }

    /// 指標是否落在這一格帶內。
    fn contains(&self, at: u16) -> bool {
        at >= self.start && at < self.end()
    }
}

/// 畫得出的資料列格帶（凍結列自列 0 起、可捲動列自 `top` 起；分割線列跳過）。
fn row_spans(geometry: &HitGeometry, bounds: &GridBounds) -> Vec<CellSpan> {
    let mut spans = Vec::new();
    let mut y = bounds.data_top;
    for (offset, height) in geometry.frozen_row_heights.iter().enumerate() {
        if y >= bounds.inner_bottom {
            return spans;
        }
        let extent = (*height).max(1).min(bounds.inner_bottom - y);
        spans.push(CellSpan {
            index: offset,
            start: y,
            extent,
        });
        y = y.saturating_add((*height).max(1));
    }
    if geometry.has_row_divider() {
        y = y.saturating_add(1);
    }
    for (offset, height) in geometry.row_heights.iter().enumerate() {
        if y >= bounds.inner_bottom {
            break;
        }
        let extent = (*height).max(1).min(bounds.inner_bottom - y);
        spans.push(CellSpan {
            index: geometry.top.saturating_add(offset),
            start: y,
            extent,
        });
        y = y.saturating_add((*height).max(1));
    }
    spans
}

/// 畫得出的資料欄格帶（凍結欄自欄 0 起、可捲動欄自 `left` 起；分割線欄跳過）。
fn col_spans(geometry: &HitGeometry, bounds: &GridBounds) -> Vec<CellSpan> {
    let mut spans = Vec::new();
    let mut x = bounds.data_left;
    for (offset, width) in geometry.frozen_col_widths.iter().enumerate() {
        if x >= bounds.inner_right {
            return spans;
        }
        let extent = (*width).max(1).min(bounds.inner_right - x);
        spans.push(CellSpan {
            index: offset,
            start: x,
            extent,
        });
        x = x
            .saturating_add((*width).max(1))
            .saturating_add(COLUMN_SPACING);
    }
    if geometry.has_col_divider() {
        x = x
            .saturating_add(crate::ui::DIVIDER_W)
            .saturating_add(COLUMN_SPACING);
    }
    for (offset, width) in geometry.col_widths.iter().enumerate() {
        if x >= bounds.inner_right {
            break;
        }
        let extent = (*width).max(1).min(bounds.inner_right - x);
        spans.push(CellSpan {
            index: geometry.left.saturating_add(offset),
            start: x,
            extent,
        });
        x = x
            .saturating_add((*width).max(1))
            .saturating_add(COLUMN_SPACING);
    }
    spans
}

/// 螢幕座標 → 格位址 `(列, 欄)`；標頭、邊框、欄距、分割線與空白區回 `None`。
///
/// 純函式（ADR-0022）：列段與欄段各自映射——凍結段自 0 起、可捲動段自原點
/// 起；分割線那一列／欄不是資料格，回 `None`。最後一列／欄可被裁切，最後
/// 一欄右側空白忽略。溢出顯示的文字以指標所在欄為準，不追來源格。
pub fn hit_test(geometry: &HitGeometry, column: u16, row: u16) -> Option<(usize, usize)> {
    let bounds = grid_bounds(geometry)?;
    if row < bounds.data_top || row >= bounds.inner_bottom {
        return None;
    }
    if column < bounds.data_left || column >= bounds.inner_right {
        return None;
    }
    let hit_row = row_spans(geometry, &bounds)
        .iter()
        .find(|span| span.contains(row))?
        .index;
    let hit_col = col_spans(geometry, &bounds)
        .iter()
        .find(|span| span.contains(column))?
        .index;
    Some((hit_row, hit_col))
}

/// 螢幕座標 → 最近的合法可見格；命中時與 [`hit_test`] 相同。
///
/// 供拖曳夾取（ADR-0022）：指標在資料區外（標頭、邊框、狀態列、最後一欄
/// 右側空白、分割線、超界值）時投影到最近的可見資料格，正規化矩形因此永遠
/// 落在畫得出的格上。分割線位置與兩側資料列／欄等距，夾到下一段的第一格。
/// 沒有可見資料列／欄時回 `None`，不 panic。
pub fn hit_test_clamped(geometry: &HitGeometry, column: u16, row: u16) -> Option<(usize, usize)> {
    if let Some(hit) = hit_test(geometry, column, row) {
        return Some(hit);
    }
    let bounds = grid_bounds(geometry)?;
    if bounds.data_top >= bounds.inner_bottom || bounds.data_left >= bounds.inner_right {
        return None;
    }
    let rows = row_spans(geometry, &bounds);
    let cols = col_spans(geometry, &bounds);
    let row_index = nearest_span(&rows, row)?;
    let col_index = nearest_span(&cols, column)?;
    Some((row_index, col_index))
}

/// 指標座標 → 最近格帶的絕對索引；等距時取後面的格帶（右鄰／下鄰）。
///
/// 距離以格帶邊緣計算：格帶內為 0，左／上側算到起始格，右／下側算到最後一格。
fn nearest_span(spans: &[CellSpan], at: u16) -> Option<usize> {
    let mut best: Option<(u16, usize)> = None;
    for span in spans {
        let distance = if at < span.start {
            span.start - at
        } else if at >= span.end() {
            at - span.end().saturating_sub(1)
        } else {
            0
        };
        match best {
            Some((best_distance, _)) if distance <= best_distance => {
                best = Some((distance, span.index));
            }
            Some(_) => {}
            None => best = Some((distance, span.index)),
        }
    }
    best.map(|(_, index)| index)
}

/// 一列的列量測紀錄：同一會話每列一份。
///
/// 三段式填入（ADR-0039 §6）：① 基準折行與基準列高 → ② 區塊成長改寫
/// [`Self::height`] → ③ 列帶切片補上區塊欄的 [`Self::wrapped`]。逐欄折行每列
/// 每會話只算一次；[`MeasurementSession::take_layout`] 取走 `wrapped` 之後，
/// 紀錄仍留著列高，供後續查詢與上方列的列帶走訪使用。
struct MeasuredRow {
    /// 基準列高（不含區塊成長）。
    baseline: usize,
    /// 顯示列高（基準＋區塊成長）。
    height: usize,
    /// W 開或含格內換行（區塊列一律是內容驅動列）。
    content_driven: bool,
    /// 逐欄折行；[`MeasurementSession::take_layout`] 每會話每列只取走一次。
    wrapped: Option<Vec<Vec<String>>>,
}

/// 一個參與跨列顯示的合併區域（下稱**區塊**，#179）。
///
/// 觸發條件是「W 開」或「錨點含格內換行」；單列合併與 W 關的單行錨點不建立
/// 區塊，行為與 ADR-0038 §6 相同。`lines` 是錨點文字以合併寬度折行後的結果
/// （`L` 行），列帶切片直接共用，不再重算。
#[derive(Debug)]
struct Block {
    rect: MergeRect,
    lines: Vec<String>,
}

impl Block {
    /// 錨點文字需要的行數 `L`（空錨點也有一行空字串，`L = 1`）。
    fn line_count(&self) -> usize {
        self.lines.len()
    }

    /// 區塊列數 `n`。
    fn row_count(&self) -> usize {
        self.rect.bottom - self.rect.top + 1
    }

    /// 本列是否屬於區塊。
    fn covers_row(&self, row: usize) -> bool {
        self.rect.top <= row && row <= self.rect.bottom
    }
}

/// 一幀的區塊量測計畫：本會話的活動區塊。
///
/// `blocks` 依 `(top, left)` 列主序（`Worksheet::merges` 的儲存順序）；區塊
/// 成長直接改寫各列量測紀錄的 `height`，不再另存一份。計畫每會話只建一次，
/// 因此同一列在任何查詢順序下都得到同一個結果。
#[derive(Debug)]
struct BlockPlan {
    blocks: Vec<Block>,
}

impl BlockPlan {
    /// 本列是否屬於任何活動區塊（區塊列走跨列量測）。
    fn covers_row(&self, row: usize) -> bool {
        self.blocks.iter().any(|block| block.covers_row(row))
    }
}

/// 量測會話的可見欄窗口：欄原點與實際繪製的右緣（不含）。
///
/// 右緣是 [`painted_end`] 的語義：可見欄預算可能超出 [`MAX_COLS`]，實際繪製的
/// 可見欄分段：凍結欄（自 0 起）與可捲動欄（自 `left` 起）。
///
/// 兩段都以「實際繪製」為準：凍結段是終端寬度裁切後的欄數，可捲動段是寬度
/// 預算塞得下的欄數。量測、折行與列帶切片走同一份分段事實（#198）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ColumnWindows {
    /// 凍結欄數（欄 `0..frozen`）。
    frozen: usize,
    /// 可捲動段起點。
    left: usize,
    /// 可捲動段終點（不含）。
    end: usize,
}

impl ColumnWindows {
    fn new(frozen: usize, left: usize, cols: usize) -> Self {
        Self {
            frozen: frozen.min(MAX_COLS),
            left,
            end: painted_end(left, cols),
        }
    }

    /// 非空段（凍結在前、可捲動在後）。
    fn windows(&self) -> impl Iterator<Item = Range<usize>> {
        [0..self.frozen, self.left..self.end]
            .into_iter()
            .filter(|window| !window.is_empty())
    }

    /// 可見欄總數（凍結 + 可捲動）。
    fn len(&self) -> usize {
        self.frozen + self.end.saturating_sub(self.left)
    }

    /// 絕對欄號 → 串接後的索引（凍結段在前、可捲動段在後）。
    fn index_of(&self, col: usize) -> Option<usize> {
        if col < self.frozen {
            Some(col)
        } else if (self.left..self.end).contains(&col) {
            Some(self.frozen + (col - self.left))
        } else {
            None
        }
    }

    /// 是否與 `left..=right` 的欄區間相交（兩段各自判斷）。
    fn intersects(&self, left: usize, right: usize) -> bool {
        (self.frozen > 0 && left < self.frozen) || (left < self.end && self.left <= right)
    }
}

/// 編輯列覆蓋（ADR-0014）：只有這一列以編輯緩衝取代模型內容。
///
/// `row` 是編輯中的游標列：`derive` 傳 `cursor_row`，單列查詢傳被查的列。
#[derive(Debug, Clone, Copy)]
struct EditOverride<'a> {
    row: usize,
    edit: &'a EditRow,
}

/// 每幀一份的量測會話：列量測紀錄、編輯列覆蓋與可見欄窗口的唯一擁有者。
///
/// [`derive`]、[`row_height`] 與 [`scrolled_top`] 都建一個會話再查列高或取列
/// 配置，不各自重算折行、封頂與編輯列規則。同一會話內每列只有一份
/// [`MeasuredRow`]：基準折行與基準列高至多算一次，區塊成長併入同一筆紀錄；
/// 折行文字只在 [`Self::take_layout`] 取用時離開紀錄一次，列高仍留著。
struct MeasurementSession<'a> {
    sheet: &'a Worksheet,
    /// 可見欄分段（凍結段 + 可捲動段）。
    windows: ColumnWindows,
    /// 可見行預算（顯示列高的封頂）。
    lines: usize,
    wrap_enabled: bool,
    /// 編輯列覆蓋（ADR-0014）：只有這一列以編輯緩衝取代模型內容。
    edit: Option<EditOverride<'a>>,
    /// 列量測紀錄：一列一份，三段式填入（#193）。
    rows: RefCell<HashMap<usize, MeasuredRow>>,
    /// 區塊量測計畫；第一次量測時建立，之後整幀共用（#179）。
    plan: OnceCell<BlockPlan>,
    /// 測試觀測：本會話的逐欄折行次數（#193）。
    #[cfg(test)]
    wraps: Cell<usize>,
}

impl<'a> MeasurementSession<'a> {
    /// 由已推導的視窗預算建會話（[`row_height`]／[`scrolled_top`] 的入口）。
    fn from_viewport(
        sheet: &'a Worksheet,
        viewport: Viewport,
        wrap_enabled: bool,
        edit: Option<EditOverride<'a>>,
    ) -> Self {
        let (left, cols, lines) = clamped(viewport);
        Self::new(
            sheet,
            ColumnWindows::new(viewport.frozen_cols, left, cols),
            lines,
            wrap_enabled,
            edit,
        )
    }

    fn new(
        sheet: &'a Worksheet,
        windows: ColumnWindows,
        lines: usize,
        wrap_enabled: bool,
        edit: Option<EditOverride<'a>>,
    ) -> Self {
        Self {
            sheet,
            windows,
            lines,
            wrap_enabled,
            edit,
            rows: RefCell::new(HashMap::new()),
            plan: OnceCell::new(),
            #[cfg(test)]
            wraps: Cell::new(0),
        }
    }

    /// 這一列的列配置：列帶切片（③）在此補上。
    ///
    /// `wrapped` 每會話每列只交出去一次；紀錄本身不刪除，後續的列高查詢與
    /// 上方列的列帶走訪仍讀得到列高。
    fn take_layout(&self, row: usize) -> RowLayout {
        self.ensure_measured(row);
        let plan = self.plan();
        if plan.covers_row(row) {
            self.measure_block_row(row, plan);
        }
        let mut record = self.record_mut(row);
        debug_assert!(
            !record.content_driven || record.wrapped.is_some(),
            "take_layout 每會話每列只能取用一次：第 {row} 列的折行文字已交出"
        );
        RowLayout {
            height: record.height,
            wrapped: record.wrapped.take(),
        }
    }

    /// 單列列高查詢：[`RowHeight`] 的變體判定留在量測會話裡。
    fn row_height(&self, row: usize) -> RowHeight {
        self.ensure_measured(row);
        let record = self.record(row);
        if record.content_driven {
            RowHeight::Display(record.height)
        } else {
            RowHeight::Stored(record.height)
        }
    }

    /// 測試觀測：本會話做過的逐欄折行次數（每列至多一次）。
    #[cfg(test)]
    fn wrap_count(&self) -> usize {
        self.wraps.get()
    }

    /// 本列是否已有列量測紀錄（列帶可能尚未補上）。
    fn is_measured(&self, row: usize) -> bool {
        self.rows.borrow().contains_key(&row)
    }

    /// 本列的列量測紀錄；呼叫端必須先確保紀錄存在。
    ///
    /// 借用期間不得呼叫會再借用 `rows` 的方法（`measure`／`build_plan`／
    /// `fill_band`）；需要跨呼叫時先取出值、放掉借用。
    fn record(&self, row: usize) -> Ref<'_, MeasuredRow> {
        Ref::map(self.rows.borrow(), |rows| {
            rows.get(&row).expect("row record is measured")
        })
    }

    /// 可變的列量測紀錄；借用紀律同 [`Self::record`]。
    fn record_mut(&self, row: usize) -> RefMut<'_, MeasuredRow> {
        RefMut::map(self.rows.borrow_mut(), |rows| {
            rows.get_mut(&row).expect("row record is measured")
        })
    }

    /// 確保本列的列量測紀錄走完①②：基準折行＋基準列高（②的區塊成長由
    /// [`Self::build_plan`] 在計畫建置時併入）。
    ///
    /// 屬於區塊（#179）的列走區塊量測：基準的區塊欄留空（錨點文字不計入），
    /// 列帶（③）由 [`Self::take_layout`] 取用時才補，列高查詢不必付切帶成本；
    /// 其餘列沿用單列規則。編輯中的多列合併錨點所屬區塊暫停（#180，ADR-0039
    /// §8）：該區塊不進 [`Self::active_blocks`]，覆蓋列因此走普通的單列量測
    /// （不會產生錨點文字的列帶切片），錨點列仍走既有的編輯列規則；區塊不成長
    /// 也不分配。
    fn ensure_measured(&self, row: usize) {
        let plan = self.plan();
        if plan.covers_row(row) {
            self.ensure_baseline(row, &plan.blocks);
            return;
        }
        if self.is_measured(row) {
            return;
        }
        let measured = self.measure_row(row);
        self.rows.borrow_mut().insert(row, measured);
    }

    /// 本會話的區塊量測計畫，第一次取用時建立。
    ///
    /// 契約：[`Self::build_plan`] 不得回頭呼叫本函式（`OnceCell::get_or_init`
    /// 重入會 panic）；建置期間需要的區塊清單以參數傳遞。
    fn plan(&self) -> &BlockPlan {
        self.plan.get_or_init(|| self.build_plan())
    }

    /// 兩階段量測的順序本體：先算活動區塊，再依 `(top, left)` 列主序就地累積
    /// 短缺；列帶切片在 [`Self::take_layout`] 才發生。
    ///
    /// 每個區塊的 `B` 只在「可能成長」時才累加：`D > 0` 需要 `B < min(L, lines)`
    /// 且每列基準高至少 1，所以列數超過可見行數的區塊永不成長，連 B 都不必
    /// 算——單欄 10 萬列的合併是 O(1)，不隨區塊列數掃描。
    ///
    /// 契約：本函式不得回頭呼叫 [`Self::plan`]（`OnceCell::get_or_init` 重入會
    /// panic）；活動區塊清單只在這裡存在。
    fn build_plan(&self) -> BlockPlan {
        let blocks = self.active_blocks();
        for block in &blocks {
            let rows = block.row_count();
            if rows > self.lines {
                continue;
            }
            // T = max(B, min(L, lines))：短缺只可能來自 cap − B。
            let cap = block.line_count().min(self.lines);
            let mut required = 0usize;
            let mut offset = 0;
            while offset < rows && required < cap {
                let row = block.rect.top + offset;
                required += self.current_height(row, &blocks);
                offset += 1;
            }
            if required >= cap {
                continue;
            }
            let deficit = cap - required;
            let share = deficit / rows;
            let remainder = deficit % rows;
            for i in 0..rows {
                let row = block.rect.top + i;
                let extra = share + usize::from(i < remainder);
                self.add_growth(row, extra);
            }
        }
        BlockPlan { blocks }
    }

    /// 三段式的②：把區塊的成長加到本列紀錄的顯示列高。
    ///
    /// 呼叫端保證本列已在基準走訪（①）中建立紀錄；成長永不壓縮既有高度，
    /// 所以 `height` 只增不減（ADR-0039 §3）。
    fn add_growth(&self, row: usize, extra: usize) {
        let mut record = self.record_mut(row);
        record.height += extra;
        debug_assert!(
            record.height >= record.baseline,
            "第 {row} 列的顯示列高不得低於基準列高"
        );
    }

    /// 本會話的活動區塊，依儲存順序（`(top, left)` 列主序）。
    ///
    /// 只收可見欄窗口內的多列合併；觸發條件是 W 開或錨點含格內換行。編輯錨點
    /// 時區塊暫停（ADR-0039 §8）：它不參與分配，覆蓋列落回普通的單列量測，
    /// 錨點列仍走既有的編輯列規則。
    fn active_blocks(&self) -> Vec<Block> {
        let mut blocks = Vec::new();
        for merge in self.sheet.merges() {
            if merge.bottom <= merge.top || !self.windows.intersects(merge.left, merge.right) {
                continue;
            }
            if let Some(EditOverride {
                row: edit_row,
                edit,
            }) = self.edit
                && edit_row == merge.top
                && edit.col == merge.left
            {
                continue;
            }
            let text = cell_text(&self.sheet.get(merge.top, merge.left));
            if !self.wrap_enabled && !text.contains('\n') {
                continue;
            }
            blocks.push(Block {
                rect: *merge,
                lines: merge_wrapped_lines(self.sheet, merge),
            });
        }
        blocks
    }

    /// 三段式的③：把列帶切片補進本列紀錄的逐欄文字（區塊欄位）。
    ///
    /// 逐欄基準（①）與最終列高（②）已在紀錄裡；這裡不再折行、不再算基準列高，
    /// 只取用紀錄裡的逐欄文字。`wrapped` 已被 [`Self::take_layout`] 取走時什麼
    /// 都不做（第二次取用由 `take_layout` 的 `debug_assert!` 攔下）。
    fn measure_block_row(&self, row: usize, plan: &BlockPlan) {
        let mut per_col = match self.record_mut(row).wrapped.take() {
            Some(per_col) => per_col,
            None => return,
        };
        for block in plan.blocks.iter().filter(|block| block.covers_row(row)) {
            self.fill_band(row, block, plan, &mut per_col);
        }
        self.record_mut(row).wrapped = Some(per_col);
    }

    /// 本列目前的列高：基準（①）加上先前區塊已累積的成長（②）。
    ///
    /// 尚未量測的列先補基準；成長只存在於紀錄的 `height`，沒有第二份 `grown`
    /// 對照表。顯示列高永不低於基準列高（ADR-0039 §3）。
    fn current_height(&self, row: usize, blocks: &[Block]) -> usize {
        let baseline = self.baseline_height(row, blocks);
        let height = self.record(row).height;
        debug_assert!(height >= baseline, "第 {row} 列的顯示列高不得低於基準列高");
        height
    }

    /// 本列逐欄基準文字：活動區塊的欄位留空（由列帶切片補上），其餘欄位沿
    /// 用合併錨點與編輯列規則。
    ///
    /// 全會話唯一的折行站點：每列每會話至多折一次（`debug_assert!` 擋下重複
    /// 折行，`wraps` 供測試釘住次數）。
    fn baseline_columns(&self, row: usize, blocks: &[Block]) -> Vec<Vec<String>> {
        debug_assert!(
            !self.is_measured(row),
            "第 {row} 列的逐欄折行在一個會話內只能算一次"
        );
        #[cfg(test)]
        self.wraps.set(self.wraps.get() + 1);
        wrapped_columns(self.sheet, row, self.windows, self.edit_for(row), blocks)
    }

    /// 本列的編輯緩衝覆蓋（ADR-0014）；只有編輯中的游標列有。
    fn edit_for(&self, row: usize) -> Option<&'a EditRow> {
        self.edit.and_then(
            |EditOverride {
                 row: edit_row,
                 edit,
             }| (edit_row == row).then_some(edit),
        )
    }

    /// 確保本列的基準折行與基準列高（①）已在紀錄裡；每列每會話只量一次。
    fn ensure_baseline(&self, row: usize, blocks: &[Block]) {
        if self.is_measured(row) {
            return;
        }
        let per_col = self.baseline_columns(row, blocks);
        let baseline = self.baseline_height_from(row, &per_col);
        self.rows.borrow_mut().insert(
            row,
            MeasuredRow {
                baseline,
                height: baseline,
                content_driven: true,
                wrapped: Some(per_col),
            },
        );
    }

    /// 區塊內一列的基準列高：不含任何活動區塊的錨點文字。同一會話每列至多算
    /// 一次（#178 的驗收條件）；尚未量測的列先補基準（①）。
    ///
    /// - W 開：各欄折行數（至少 1），封頂可見行數（ADR-0004）。
    /// - W 關：存量列高是地板，加上各欄折行數，封頂可見行數（ADR-0009）。
    fn baseline_height(&self, row: usize, blocks: &[Block]) -> usize {
        self.ensure_baseline(row, blocks);
        self.record(row).baseline
    }

    /// 由逐欄基準文字推基準列高（公式與 [`Self::measure_row`] 共用）；不查記憶。
    fn baseline_height_from(&self, row: usize, per_col: &[Vec<String>]) -> usize {
        row_display_height(
            per_col,
            self.sheet.row_height(row) as usize,
            self.wrap_enabled,
            self.lines,
        )
    }

    /// 單列本體：非區塊列的列量測（#49 編輯緩衝覆蓋；ADR-0004/0009 規則）。
    ///
    /// `edit` 只供編輯中的游標列；`windows` 為實際繪製欄分段（凍結段 + 可捲動
    /// 段，右緣已夾至 [`MAX_COLS`]）。`wrapped` 於 `W` 開啟或含格內換行時為各
    /// 可見欄折行（凍結段在前、可捲動段在後）。列高公式見 [`row_display_height`]。
    ///
    /// - `W` 開啟：`min(各欄折行/硬行數最大值, lines)`（存量列高不參與，沿用 ADR-0004）。
    /// - `W` 關閉且含格內換行：`min(max(存量列高, 行數), lines)`；存量列高是地板，不壓縮。
    /// - `W` 關閉的編輯列：與其他列同一條公式——緩衝當已確認內容折行（ADR-0058）。
    /// - 其餘（非內容驅動）：存量列高（即使超過 `lines`，沿用 ADR-0005 的置頂裁剪降級）。
    ///
    /// 非區塊列不在任何區塊裡，基準列高就是顯示列高（沒有成長可分配）。
    fn measure_row(&self, row: usize) -> MeasuredRow {
        let stored = self.sheet.row_height(row) as usize;
        let edit = self.edit_for(row);
        let has_hard = row_has_hard_break(self.sheet, row, self.windows, edit);
        let content_driven = self.wrap_enabled || has_hard;
        if !content_driven {
            return MeasuredRow {
                baseline: stored,
                height: stored,
                content_driven: false,
                wrapped: None,
            };
        }
        let per_col = self.baseline_columns(row, &[]);
        let height = row_display_height(&per_col, stored, self.wrap_enabled, self.lines);
        MeasuredRow {
            baseline: height,
            height,
            content_driven: true,
            wrapped: Some(per_col),
        }
    }

    /// 把本列該顯示的錨點文字列帶寫進逐欄基準。
    ///
    /// 列帶 = `[Σ heights(top..r), +height(r)) ∩ [0, L)`；帶起點已達 `L` 的列
    /// 是空帶（區塊欄位沒有文字行）。走訪只累加 `min(該列之上的區塊列數, L)`
    /// 次（每列列高至少 1），不隨區塊列數成長；區塊頂端在畫面外時仍自區塊頂端
    /// 起算。
    fn fill_band(&self, row: usize, block: &Block, plan: &BlockPlan, per_col: &mut [Vec<String>]) {
        let line_count = block.line_count();
        // 區塊不跨凍結分割線（#198）：它只落在其中一段；逐段取交集。
        let segments: Vec<(usize, usize)> = self
            .windows
            .windows()
            .filter_map(|window| {
                let first = block.rect.left.max(window.start);
                let last = block.rect.right.min(window.end.saturating_sub(1));
                (first <= last).then_some((first, last))
            })
            .collect();
        let mut start = 0usize;
        for above in block.rect.top..row {
            if start >= line_count {
                break;
            }
            start += self.current_height(above, &plan.blocks);
        }
        if start >= line_count {
            // 帶起點已達 L：空帶，區塊欄位沒有文字行。
            for (first, last) in segments {
                for col in first..=last {
                    if let Some(index) = self.windows.index_of(col) {
                        per_col[index] = Vec::new();
                    }
                }
            }
            return;
        }
        let end = (start + self.current_height(row, &plan.blocks)).min(line_count);
        let lines = &block.lines[start..end];
        for (first, last) in segments {
            let offset: usize = (block.rect.left..first)
                .map(|col| self.sheet.col_width(col) as usize)
                .sum();
            for (col, slices) in
                (first..=last).zip(column_slices(self.sheet, lines, first, last, offset))
            {
                if let Some(index) = self.windows.index_of(col) {
                    per_col[index] = slices;
                }
            }
        }
    }
}

/// 由可用高度推可見行數（扣邊框/表頭/狀態列）。
fn visible_lines(area_height: u16) -> usize {
    (area_height.saturating_sub(3) as usize).max(1)
}

/// 每欄實際佔寬：欄寬 + [`COLUMN_SPACING`]（`Table::column_spacing`）。
fn col_draw_cost(width: u16) -> u16 {
    width.saturating_add(COLUMN_SPACING)
}

/// 可見欄預算的右緣（夾至 [`MAX_COLS`]）；`ui::row` 的 `cols` 與此共用同一份。
pub(super) fn painted_end(left: usize, cols: usize) -> usize {
    (left + cols).min(MAX_COLS)
}

/// 由 grid 寬 + 左欄 + 各欄實際欄寬推可視欄數（寬度預算制；無凍結的對照入口）。
///
/// 等於 [`fit_cols`] 套上扣掉外框與列號欄後的寬度預算；保留這個簽名給既有
/// 幾何測試與「沒有凍結欄」的對照。
#[cfg(test)]
fn visible_cols_for_sheet(grid_width: u16, left: usize, sheet: &Worksheet) -> usize {
    fit_cols(grid_width.saturating_sub(GRID_OVERHEAD_W), left, sheet)
}

/// 由可捲動段的寬度預算推塞得下的欄數（至少 1 欄）。
///
/// 從 `left` 起累加 `col_width(c)+COLUMN_SPACING`，總和 ≤ `budget` 為止；
/// 至少 1 欄（再窄也保證游標欄本身可見），上界到 [`MAX_COLS`]。
fn fit_cols(budget: u16, left: usize, sheet: &Worksheet) -> usize {
    if left >= MAX_COLS {
        return 1;
    }
    let mut used: u16 = 0;
    let mut count: usize = 0;
    for c in left..MAX_COLS {
        let cost = col_draw_cost(sheet.col_width(c));
        if used.saturating_add(cost) <= budget {
            used = used.saturating_add(cost);
            count += 1;
        } else {
            break;
        }
    }
    count.max(1)
}

/// 凍結段的寬度預算：回傳（實際凍結欄數、可捲動段剩餘寬度）。
///
/// 凍結欄優先但不得吃掉可捲動區：至少留一欄（以最窄欄成本估算；真正欄寬
/// 更寬時由 [`fit_cols`] 的單欄下限保證它仍可見），分割線欄另計。空間不足
/// 時從凍結段尾端裁切（#198）。
fn frozen_cols_budget(budget: u16, sheet: &Worksheet, configured: usize) -> (usize, u16) {
    let configured = configured.min(MAX_COLS);
    if configured == 0 {
        return (0, budget);
    }
    let divider = col_draw_cost(DIVIDER_W);
    let scroll_min = col_draw_cost(MIN_COL_WIDTH);
    let mut used: u16 = 0;
    let mut count: usize = 0;
    for c in 0..configured {
        let cost = col_draw_cost(sheet.col_width(c));
        let needed = used.saturating_add(cost).saturating_add(divider);
        if needed.saturating_add(scroll_min) <= budget {
            used = used.saturating_add(cost);
            count += 1;
        } else {
            break;
        }
    }
    if count == 0 {
        (0, budget)
    } else {
        (count, budget.saturating_sub(used).saturating_sub(divider))
    }
}

/// 凍結段的顯示行上限：可見行扣掉水平分割線與可捲動區保留的一行。
///
/// 回傳 `None` 表示不畫凍結段：沒有凍結列，或終端小到連分割線加一列可捲動
/// 區都放不下。凍結列數不參與上限；一列折成多條畫面列時，後續凍結列往下
/// 推，只有整段真的超過上限才在 [`derive`] 從尾端裁切（ADR-0046 修訂）。
fn frozen_lines_budget(available: usize, has_frozen_rows: bool) -> Option<usize> {
    if !has_frozen_rows || available < 3 {
        return None;
    }
    Some(available - 2)
}

/// 由游標欄反向長出視窗，回傳仍塞得下的最左原點（游標整欄可見）。
///
/// 與 [`fit_cols`] 同一寬度預算，但從游標欄往左累加，成本隨可見欄數而非欄
/// 號——遠端游標不再逐欄右移試預算（舊迴圈最多 [`MAX_COLS`] 次）。結果等於
/// 「保留最多左側脈絡」的最小原點；單欄永遠可見（[`fit_cols`] 的
/// `count.max(1)`）。`floor` 是凍結欄數：反向累加不跨進凍結段。
#[cfg(test)]
fn window_left_for_cursor(grid_width: u16, cursor_col: usize, sheet: &Worksheet) -> usize {
    window_left_for_cursor_with_floor(
        grid_width.saturating_sub(GRID_OVERHEAD_W),
        cursor_col,
        sheet,
        0,
    )
}

fn window_left_for_cursor_with_floor(
    budget: u16,
    cursor_col: usize,
    sheet: &Worksheet,
    floor: usize,
) -> usize {
    let mut budget = budget;
    let mut left = cursor_col;
    for c in (floor.min(cursor_col)..=cursor_col).rev() {
        let cost = col_draw_cost(sheet.col_width(c));
        if cost > budget {
            break;
        }
        budget -= cost;
        left = c;
    }
    left
}

/// 左錨定 + 游標整欄可見：由現 `left` 推新 `left`（寬度預算制）。
///
/// - `cursor_col < left` → 直接跳到 `cursor_col`。
/// - `cursor_col` 在 `[left, left+count(left))` 外 → `left` 右移到仍塞得下
///   游標的最小原點（[`window_left_for_cursor`]，不逐欄掃描位址空間）。
/// - 收窄/加寬未擠掉游標時 `left` 不動，右側由 [`fit_cols`] 動態補欄/擠欄。
/// - `frozen` 是可捲動段的欄下界：游標在原點左側時也不回到凍結欄。
fn left_for_sheet(
    budget: u16,
    cursor_col: usize,
    current_left: usize,
    sheet: &Worksheet,
    frozen: usize,
) -> usize {
    let left = current_left.min(cursor_col).max(frozen);
    if cursor_col < left {
        return cursor_col.max(frozen);
    }
    // 現有原點已塞得下游標：維持左錨定（不震盪）。
    if cursor_col < left.saturating_add(fit_cols(budget, left, sheet)) {
        return left;
    }
    // 右緣超出：直接由游標欄反向累加，取仍塞得下的最左原點。
    window_left_for_cursor_with_floor(budget, cursor_col, sheet, frozen)
        .max(left)
        .min(cursor_col.min(MAX_COLS.saturating_sub(1)))
}

/// 該列可見欄是否含格內換行；編輯中格以緩衝取代模型內容（#49）。
fn row_has_hard_break(
    sheet: &Worksheet,
    row: usize,
    windows: ColumnWindows,
    edit: Option<&EditRow>,
) -> bool {
    windows.windows().any(|window| {
        (window.start..window.end).any(|c| {
            if let Some(edit) = edit
                && c == edit.col
            {
                return edit.lines.len() > 1;
            }
            cell_text(&sheet.get(row, c)).contains('\n')
        })
    })
}

/// 顯示列高公式：由逐欄折行文字、存量列高與編輯列覆蓋推列高。
///
/// 單列本體（[`MeasurementSession::measure_row`]）與區塊列的基準列高共用這條
/// 公式：
///
/// - `W` 開啟：各欄折行數最大值（至少 1），封頂 `lines`（ADR-0004）。
/// - `W` 關閉：存量列高是地板，加上各欄折行數，封頂 `lines`（ADR-0009）。
///
/// 編輯列沒有特例：編輯器交給 `wrapped_columns_in` 的是「緩衝當已確認內容」
/// 的折行（ADR-0058 §5），所以游標列與其他列同一條公式，確認時列高不跳動。
fn row_display_height(
    per_col: &[Vec<String>],
    stored: usize,
    wrap_enabled: bool,
    lines: usize,
) -> usize {
    if !wrap_enabled {
        let needed = per_col.iter().map(Vec::len).fold(stored, usize::max);
        wrap_display_height(needed, lines)
    } else {
        let needed = per_col.iter().map(Vec::len).fold(1, usize::max);
        wrap_display_height(needed, lines)
    }
}

/// 一列上會參與逐欄文字的合併區域。
///
/// 非區塊的合併只有錨點列有內容（覆蓋列空白，ADR-0038 §6）；活動區塊
/// （#179）則連覆蓋列也收進來，讓列帶切片在同一條逐欄路徑上組裝。
fn content_merges(sheet: &Worksheet, row: usize, blocks: &[Block]) -> Vec<MergeRect> {
    sheet
        .merges_in_row(row)
        .filter(|merge| merge.top == row || blocks.iter().any(|block| block.rect == *merge))
        .collect()
}

/// 合併區域的可用文字寬：各欄寬之和。
///
/// `COLUMN_SPACING` 是表格欄與欄之間的間隔，不承載字形，因此不計入可用
/// 寬度；區域右緣的裁切仍由逐欄切片保證（ADR-0038 §6）。
pub(super) fn merge_usable_width(sheet: &Worksheet, merge: &MergeRect) -> usize {
    (merge.left..=merge.right)
        .map(|col| sheet.col_width(col) as usize)
        .sum()
}

/// 合併錨點文字依合併寬度折行，再依錨點的對齊排在區域寬內（`W` 或格內硬
/// 換行；D4、ADR-0060 §6）。
fn merge_wrapped_lines(sheet: &Worksheet, merge: &MergeRect) -> Vec<String> {
    let width = merge_usable_width(sheet, merge);
    let anchor = sheet.get(merge.top, merge.left);
    wrap_cell_text(&cell_text(&anchor), width)
        .into_iter()
        .map(|line| align_line(&line, width, anchor.style.alignment))
        .collect()
}

/// 編輯欄的折行：緩衝當已確認內容（先切硬行、再依可用寬折行，ADR-0058 §5）。
fn edit_wrapped_lines(edit: &EditRow, width: usize) -> Vec<String> {
    wrap_cell_text(&edit.lines.join("\n"), width)
}

/// 折行後第 `offset` 格之後、寬 `width` 的切片（寬字不切半）。
fn line_slice_at(line: &str, offset: usize, width: usize) -> String {
    let (_, rest) = split_at_display_width(line, offset);
    split_at_display_width(&rest, width).0
}

/// 把一段折行文字自 `first` 欄切到 `last` 欄，每欄一個切片清單。
///
/// `offset` 是文字在 `first` 欄之前已佔用的顯示寬度（合併區域左緣到第一個可見
/// 欄）；各欄依自己的欄寬累加，寬字不切半。合併錨點（[`wrapped_columns`]）與
/// 區塊列帶（[`MeasurementSession::fill_band`]）共用這條切片路徑。
fn column_slices(
    sheet: &Worksheet,
    lines: &[String],
    first: usize,
    last: usize,
    mut offset: usize,
) -> Vec<Vec<String>> {
    (first..=last)
        .map(|col| {
            let width = sheet.col_width(col) as usize;
            let slices = lines
                .iter()
                .map(|line| line_slice_at(line, offset, width))
                .collect();
            offset += width;
            slices
        })
        .collect()
}

/// 內容驅動列的逐欄折行文字：合併錨點以合併寬度折行後分散到可見欄，覆蓋欄
/// 承接同一行的切片；其餘欄各依欄寬折行（ADR-0004、ADR-0038 §6）。
///
/// `blocks` 是本次量測的活動區塊（#179）。它們的欄位在**逐欄基準**裡留空——
/// 錨點文字由列帶切片另外補上，先切帶會讓 `L` 漏進 `B`，區塊永遠不成長。
/// 非區塊的合併仍只有錨點列有內容。
fn wrapped_columns(
    sheet: &Worksheet,
    row: usize,
    windows: ColumnWindows,
    edit: Option<&EditRow>,
    blocks: &[Block],
) -> Vec<Vec<String>> {
    let mut per_col = Vec::with_capacity(windows.len());
    for window in windows.windows() {
        per_col.extend(wrapped_columns_in(
            sheet,
            row,
            window.start,
            window.end,
            edit,
            blocks,
        ));
    }
    per_col
}

/// 一個可見欄的折行文字（ADR-0058 §5、ADR-0060 §6）。
///
/// 編輯欄以「緩衝當已確認內容」量測（先切硬行、再依欄寬折行），其餘用模型的
/// 顯示文字；折完的每條行再依這一格的對齊補左側空白。
fn wrapped_column(
    sheet: &Worksheet,
    row: usize,
    col: usize,
    edit: Option<&EditRow>,
) -> Vec<String> {
    let width = sheet.col_width(col) as usize;
    let cell = sheet.get(row, col);
    let lines = match edit {
        Some(edit) if edit.col == col => wrap_cell_text(&edit.lines.join("\n"), width),
        _ => wrap_cell_text(&cell_text(&cell), width),
    };
    lines
        .into_iter()
        .map(|line| align_line(&line, width, cell.style.alignment))
        .collect()
}

/// 單一段的逐欄折行文字（[`wrapped_columns`] 的兩段共用本體）。
fn wrapped_columns_in(
    sheet: &Worksheet,
    row: usize,
    left: usize,
    end: usize,
    edit: Option<&EditRow>,
    blocks: &[Block],
) -> Vec<Vec<String>> {
    let merges = content_merges(sheet, row, blocks);
    if merges.is_empty() {
        return (left..end)
            .map(|col| wrapped_column(sheet, row, col, edit))
            .collect();
    }
    let mut per_col = Vec::with_capacity(end.saturating_sub(left));
    let mut col = left;
    while col < end {
        let Some(merge) = MergeRect::covering(&merges, row, col) else {
            per_col.push(wrapped_column(sheet, row, col, edit));
            col += 1;
            continue;
        };
        let last = merge.right.min(end - 1);
        if blocks.iter().any(|block| block.rect == merge) {
            // 兩階段：區塊欄位先留空；列帶切片由區塊量測補上。
            for _ in col..=last {
                per_col.push(vec![String::new()]);
            }
        } else if let Some(edit) = edit
            && edit.col == merge.left
            && merge.left == col
        {
            // 編輯中的錨點：單列區域與一般格同語意（ADR-0058 §5），緩衝依合併
            // 寬折行後逐欄切片，列高跟著折行數走。多列區域仍只看緩衝硬行數：
            // 跨列分配在編輯中暫停（ADR-0039），列高不該隨折行數長。
            if merge.top == merge.bottom {
                let lines = edit_wrapped_lines(edit, merge_usable_width(sheet, &merge));
                per_col.extend(column_slices(sheet, &lines, col, last, 0));
            } else {
                for c in col..=last {
                    per_col.push(if c == merge.left {
                        edit.lines.clone()
                    } else {
                        vec![String::new(); edit.lines.len()]
                    });
                }
            }
        } else {
            let lines = merge_wrapped_lines(sheet, &merge);
            let offset: usize = (merge.left..col).map(|c| sheet.col_width(c) as usize).sum();
            per_col.extend(column_slices(sheet, &lines, col, last, offset));
        }
        col = last + 1;
    }
    per_col
}

/// 視窗量測預算：欄原點夾回最大欄號（[`MAX_COLS`] - 1），可見欄與可見行各
/// 至少 1。
///
/// `top` 不在此列：它是捲動原點，與量測預算無關。[`derive`] 也不經過這裡，
/// 它的預算由 grid 寬高推導，不是夾已存值。
fn clamped(viewport: Viewport) -> (usize, usize, usize) {
    (
        viewport.left.min(MAX_COLS - 1),
        viewport.cols.max(1),
        viewport.lines.max(1),
    )
}

/// 編輯窗格在可見欄上的事實（ADR-0058 §2、ADR-0062 §1）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaneColumns {
    /// 窗格覆蓋的第一個可見欄槽位，對齊「凍結欄 + 可捲動欄」的串接；借右鄰
    /// 一欄畫游標時，那一欄也在 `widths` 裡。
    pub first: usize,
    /// 窗格各欄的顯示寬，左到右；最後一項可能是借來畫游標的鄰欄。
    pub widths: Vec<u16>,
    /// 文字折行用的窗格折行寬：覆蓋寬扣掉保留給游標的一欄（至少 1），不含
    /// 借來的鄰欄（ADR-0062 §1）。
    pub wrap_width: usize,
    /// 編輯格（合併時整個區域）自己佔的 slot 範圍：窗格再寬，這幾欄也一定被
    /// 蓋掉（ADR-0058 §2）。
    pub cell: Range<usize>,
    /// 這一格的水平對齊（ADR-0060 §10）。
    pub align: Option<Align>,
}

impl PaneColumns {
    /// 交給編輯器的排版參數：`ui` 與 `app` 都走這一個轉換，不各自重包一次
    /// （ADR-0058 §11 的「只有一份定義」、ADR-0062 §2）。
    pub fn layout(&self) -> crate::editor::PaneLayout {
        crate::editor::PaneLayout {
            width: self.wrap_width,
            align: self.align,
        }
    }
}

/// 由視窗、游標與換行設定推導編輯窗格的欄軸事實（ADR-0058 §2、ADR-0062 §1）。
///
/// `ui::draw` 用它排版，`app` 用它把窗格折行寬交給編輯器做垂直移動：兩邊共用
/// 同一份「文字在哪裡折行」的定義。游標欄不在可見範圍時回 `None`（防禦：
/// `app` 保證跟隨）。可見欄串接與 [`painted_end`] 的語意相同。
pub fn pane_columns(
    sheet: &Worksheet,
    viewport: Viewport,
    cursor: (usize, usize),
    wrap: bool,
    range_edit: bool,
) -> Option<PaneColumns> {
    let frozen_cols = viewport.frozen_cols.min(MAX_COLS);
    let visible: Vec<usize> = (0..frozen_cols)
        .chain(viewport.left..painted_end(viewport.left, viewport.cols))
        .collect();
    let (row, col) = cursor;
    let first = visible.iter().position(|&c| c == col)?;
    let (segment_first, segment_end) = if col < frozen_cols {
        (0, frozen_cols.min(visible.len()))
    } else {
        (frozen_cols.min(visible.len()), visible.len())
    };
    // 格（合併時整個區域）右緣之後的第一個 slot：W 開啟與靠右都從它往回算。
    let right = sheet.merge_at(row, col).map_or(col, |merge| merge.right);
    let end = visible[first..segment_end]
        .iter()
        .position(|&c| c > right)
        .map_or(segment_end, |index| first + index);
    let alignment = sheet.get(row, col).style.alignment;
    let aligned = matches!(alignment, Some(Align::Center | Align::Right));
    // 窗格範圍（ADR-0058 §2、ADR-0060 §10 修訂）：
    // - W 開啟、範圍編輯與置中：只到格（區域）的右緣，寬 = 格寬；
    // - 靠右：右緣錨在格的右緣，左緣是同一段的可見左緣——文字往左鋪、在
    //   那裡折行（Excel 的編輯狀態，2026-11-27 對照截圖）；
    // - 未設定／靠左：左緣是編輯欄、右緣是同一段的可見右緣。
    let (pane_first, pane_end) = match alignment {
        Some(Align::Right) if !wrap && !range_edit => (segment_first, end),
        Some(Align::Center) if !wrap && !range_edit => (first, end),
        _ if wrap || range_edit => (first, end),
        _ => (first, segment_end),
    };
    let widths: Vec<u16> = visible[pane_first..pane_end]
        .iter()
        .map(|&c| sheet.col_width(c))
        .collect();
    let covered_width = widths.iter().map(|&w| w as usize).sum::<usize>().max(1);
    // 游標貼在格的右緣（靠右的短行、空緩衝、置中滿行）時借右鄰一欄畫它；
    // 借不到（窗格已到段尾）就由折行寬讓出一欄（ADR-0060 §10、ADR-0062 §1）。
    let caret_width = if aligned && pane_end < segment_end {
        visible.get(pane_end).map(|&next| sheet.col_width(next))
    } else {
        None
    };
    // 折行寬在產生它的地方扣完：編輯器只收最終寬（ADR-0062 §1、§2）。
    let wrap_width = if aligned && caret_width.is_none() {
        covered_width.saturating_sub(1).max(1)
    } else {
        covered_width
    };
    // 畫游標借來的那一欄只參與畫面覆蓋，不進折行寬。
    let mut widths = widths;
    if let Some(caret_width) = caret_width {
        widths.push(caret_width);
    }
    Some(PaneColumns {
        first: pane_first,
        widths,
        wrap_width,
        cell: first..end,
        align: alignment,
    })
}

/// 單列列高查詢：`Stored` 為 W 關且無格內換行的存量列高，`Display` 為 W 開
/// 或含格內換行的顯示列高（封頂於所屬區段的可見行數）。
///
/// 收已推導的 [`Viewport`]，可見欄／可見行預算由 [`clamped`] 統一夾取；呼叫
/// 端不得自行準備 `left`／`cols`／`lines`。以[`MeasurementSession`] 量測，
/// 與 [`derive`] 及 [`scrolled_top`] 共用同一條路徑。
pub fn row_height(
    sheet: &Worksheet,
    viewport: Viewport,
    row: usize,
    wrap_enabled: bool,
    edit: Option<&EditRow>,
) -> RowHeight {
    // 凍結列以凍結段的顯示行上限封頂；這是上限，不是它在尾端被裁後實際
    // 畫出的行數——單列查詢不回推前序列已佔用的額度。
    let viewport = if row < sheet.frozen().rows() && viewport.frozen_rows > 0 {
        Viewport {
            lines: viewport.frozen_line_budget,
            ..viewport
        }
    } else {
        viewport
    };
    MeasurementSession::from_viewport(
        sheet,
        viewport,
        wrap_enabled,
        edit.map(|edit| EditOverride { row, edit }),
    )
    .row_height(row)
}

/// 滾輪垂直自由捲動後的列原點（ADR-0022）：由 `prev` 沿列累加顯示列高，
/// 跨越至少 `step_lines` 個顯示行（取整列、至少 1 列），夾在合法列範圍。
///
/// `down` 為真往後捲、否則往前捲；只量測 `prev` 已存的視窗預算，不追逐
/// 游標。以[`MeasurementSession`] 量測，與 [`derive`]／[`row_height`] 共用
/// 同一條路徑；純函數，超界原點與退化預算只夾取、不 panic。
pub fn scrolled_top(
    sheet: &Worksheet,
    prev: Viewport,
    wrap_enabled: bool,
    step_lines: usize,
    down: bool,
) -> usize {
    let session = MeasurementSession::from_viewport(sheet, prev, wrap_enabled, None);
    // 分割線是捲動硬下界（#198）：往左／往上捲不會把凍結列捲走。
    let floor = sheet.frozen().rows().min(MAX_ROWS - 2);
    let mut top = prev.top.min(MAX_ROWS - 1).max(floor);
    let mut covered = 0usize;
    if down {
        while covered < step_lines && top + 1 < MAX_ROWS {
            covered = covered.saturating_add(session.row_height(top).height());
            top += 1;
        }
    } else {
        while covered < step_lines && top > floor {
            top -= 1;
            covered = covered.saturating_add(session.row_height(top).height());
        }
    }
    top
}

/// 每幀唯一推導：由格游標、跟隨開關、前一個視窗與 grid 尺寸衍生當幀視窗與
/// 列切片。
///
/// `follow` 為真時追逐游標並保證游標列整列、游標欄在可見預算內
/// （ADR-0005／ADR-0011）；為假時兩個原點沿用 `prev` 並只夾回合法範圍，
/// 不追逐游標，游標可以離開畫面（ADR-0022 的自由捲動）。
///
/// 純函數，不修改輸入。每列只量測一次（原點與切片共用同一份結果）。
///
/// 外部單列量測查詢走 [`row_height`]；本函式與 [`row_height`]、
/// [`scrolled_top`] 共用同一個[`MeasurementSession`]：每列一份列量測紀錄，
/// 逐欄折行只算一次，列帶切片在 [`MeasurementSession::take_layout`] 取用時補上。
// 八個輸入即 ADR-0011 的推導介面；打包成結構只會讓呼叫端多一層轉接。
#[allow(clippy::too_many_arguments)]
pub fn derive(
    sheet: &Worksheet,
    cursor_row: usize,
    cursor_col: usize,
    follow: bool,
    prev: Viewport,
    grid_width: u16,
    grid_height: u16,
    wrap_enabled: bool,
    edit: Option<&EditRow>,
) -> Slice {
    let available = visible_lines(grid_height).max(1);
    let frozen_rows_total = sheet.frozen().rows().min(MAX_ROWS - 1);
    let frozen_cols_total = sheet.frozen().cols().min(MAX_COLS - 1);
    // 凍結優先、可捲動區至少 1 列／1 欄；空間不足時裁凍結段尾端（#198）。
    let frozen_cap = frozen_lines_budget(available, frozen_rows_total > 0);
    let budget = grid_width.saturating_sub(GRID_OVERHEAD_W);
    let (frozen_cols, scroll_budget) = frozen_cols_budget(budget, sheet, frozen_cols_total);
    // 原點是可捲動區原點：下界是凍結數（即使凍結段被裁到 0 也不回到 0，
    // 終端變大時才不會與凍結段重疊）。
    let prev_left = prev.left.min(MAX_COLS - 1).max(frozen_cols_total);
    // 跟隨時分軸：游標在凍結欄時水平原點不動，其餘照舊追逐（ADR-0046 §4）。
    let left = if follow && cursor_col >= frozen_cols_total {
        left_for_sheet(
            scroll_budget,
            cursor_col,
            prev_left,
            sheet,
            frozen_cols_total,
        )
    } else {
        prev_left
    };
    let cols = fit_cols(scroll_budget, left, sheet).max(1);
    let windows = ColumnWindows::new(frozen_cols, left, cols);
    let edit_override = edit.map(|edit| EditOverride {
        row: cursor_row,
        edit,
    });
    let prev_top = prev.top.min(MAX_ROWS - 1).max(frozen_rows_total);
    // 凍結段先量：每列用自己的顯示列高，依序吃掉凍結段上限；只有整段真的
    // 放不下時才從尾端裁切，最後一列可以只畫前幾條續行（ADR-0046 修訂）。
    let mut frozen = Vec::new();
    if let Some(cap) = frozen_cap {
        let frozen_session =
            MeasurementSession::new(sheet, windows, cap, wrap_enabled, edit_override);
        let mut remaining = cap;
        for row in 0..frozen_rows_total {
            if remaining == 0 {
                break;
            }
            let layout = frozen_session.take_layout(row);
            let height = layout.height.min(remaining);
            remaining -= height;
            frozen.push(RowLayout {
                height,
                wrapped: layout.wrapped,
            });
        }
    }
    // 可捲動區拿走凍結段與分割線之外的行；凍結列變高時它相應變矮。
    let frozen_height: usize = frozen.iter().map(|row| row.height).sum();
    let divider_lines = usize::from(!frozen.is_empty());
    let scroll_lines = available
        .saturating_sub(frozen_height)
        .saturating_sub(divider_lines)
        .max(1);
    // 每幀一份可捲動段量測會話：高度感知原點與切片共用同一份結果。
    let scroll_session =
        MeasurementSession::new(sheet, windows, scroll_lines, wrap_enabled, edit_override);
    let top = if follow && cursor_row >= frozen_rows_total {
        origin_height_aware(cursor_row, prev_top, scroll_lines, |row| {
            scroll_session.row_height(row).height()
        })
        .max(frozen_rows_total)
    } else {
        prev_top
    };
    let end_row = (top + scroll_lines).min(MAX_ROWS);
    let rows: Vec<RowLayout> = (top..end_row)
        .map(|row| scroll_session.take_layout(row))
        .collect();
    // `frozen_rows` 自此是實際畫得出的凍結列數（尾端可能被裁）。
    let frozen_rows = frozen.len();
    let viewport = Viewport {
        top,
        left,
        lines: scroll_lines,
        cols,
        frozen_rows,
        frozen_line_budget: frozen_cap.unwrap_or(0),
        frozen_cols,
    };
    // ADR-0005／ADR-0011 的可見性不變式只在跟隨時成立：自由捲動（含水平）
    // 刻意讓游標離開畫面，不可以斷言游標可見。游標在凍結段時該軸不動；
    // 凍結段被裁切時游標可以不在畫面上（狀態列仍顯示位址，#198）。
    if follow {
        if cursor_col >= frozen_cols_total {
            debug_assert!(
                left <= cursor_col && cursor_col < left + cols,
                "格游標欄必須在可捲動區的可見欄預算內：left={left}, cols={cols}, cursor_col={cursor_col}"
            );
        }
        if cursor_row >= frozen_rows_total {
            debug_assert!(
                {
                    let heights: Vec<usize> = rows.iter().map(|r| r.height).collect();
                    cursor_row_visible(top, cursor_row, &heights, scroll_lines)
                },
                "格游標列必須完整可見（超過 lines 時置頂裁剪，ADR-0005）：top={top}, cursor_row={cursor_row}, lines={scroll_lines}"
            );
        }
    }
    Slice {
        viewport,
        frozen,
        rows,
    }
}

/// 視窗原點（列）：高度感知，保證游標列整列可見（ADR-0005）。
///
/// - 游標列在原點之上：原點上移到游標列（置頂）。
/// - 目前原點已讓游標列全可見：原點不動（不震盪）。
/// - 否則最小捲動：取仍塞得下的最小原點，保留最多上方脈絡；
///   全列高 1 時逐格等於舊 `cursor_row + 1 - vis_lines`。
/// - 游標列自身超過可見行數（存量列高 > 可用行數）：置頂後裁剪（best effort）。
///
/// `height_at` 為顯示列高來源（見 [`MeasurementSession::row_height`]），與
/// [`derive`] 同序。
fn origin_height_aware(
    cursor_row: usize,
    prev_top: usize,
    vis_lines: usize,
    height_at: impl Fn(usize) -> usize,
) -> usize {
    let vis = vis_lines.max(1);
    if cursor_row < prev_top {
        return cursor_row;
    }
    // 矮視窗 + 高存量列：任何原點都塞不下游標列，只能置頂裁剪。
    if height_at(cursor_row) > vis {
        return cursor_row;
    }
    let fits = |top: usize| -> bool {
        let mut acc = 0usize;
        for r in top..=cursor_row {
            acc += height_at(r);
            if acc > vis {
                return false;
            }
        }
        true
    };
    if fits(prev_top) {
        return prev_top;
    }
    // 由游標列往上擴，取仍塞得下的最小原點。
    let mut top = cursor_row;
    let mut acc = height_at(cursor_row);
    while top > 0 {
        let above = height_at(top - 1);
        if acc + above > vis {
            break;
        }
        acc += above;
        top -= 1;
    }
    top
}

/// 游標列可見不變式：整列全可見；存量列高超過可用行數時退為置頂裁剪。
///
/// `heights_from_top` 為自 `top` 起算的顯示列高序列（與 [`derive`] 同序）；
/// 游標列不在序列內、或序列不足以覆蓋游標列即不成立。
fn cursor_row_visible(
    top: usize,
    cursor_row: usize,
    heights_from_top: &[usize],
    vis_lines: usize,
) -> bool {
    let vis = vis_lines.max(1);
    let Some(off) = cursor_row.checked_sub(top) else {
        return false;
    };
    let Some(&height) = heights_from_top.get(off) else {
        return false;
    };
    let above: usize = heights_from_top[..off].iter().sum();
    if height > vis {
        return above == 0;
    }
    above + height <= vis
}

/// 折行純函數（#35，Seam：獨立於表格排版；量測一律顯示寬）。
///
/// - 先依 `\n` 切硬行（#49），每個硬行再依欄寬折行；尾端空行保留。
/// - 輸入顯示文字與欄寬（顯示寬），輸出折後行列；右空不承接，阻擋格無義。
/// - 寬字放不下則整字換行（不切半）；空字串回一行空；欄寬 0 退化為各硬行原文。
/// - 超長不截斷（截斷由 [`wrap_display_height`] + 呼叫端切片負責，無省略號）。
pub fn wrap_cell_text(text: &str, col_width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    for hard in hard_line_slices(text) {
        lines.extend(crate::text::wrap_line(hard, col_width));
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

/// 折行顯示高度（#35，ADR-0004）：`min(needed, vis_lines)`，至少一行。
///
/// - `needed` 為該列折行所需（各欄行數之最大，空列為 1）。
/// - `vis_lines` 為可見行數（`visible_lines` 語義，至少 1）；超長硬截斷無省略號。
pub fn wrap_display_height(needed: usize, vis_lines: usize) -> usize {
    needed.max(1).min(vis_lines.max(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 測試輔助：量測預算視窗（`top` 預設 0）。
    fn vp(left: usize, cols: usize, lines: usize) -> Viewport {
        Viewport {
            top: 0,
            left,
            cols,
            lines,
            frozen_rows: 0,
            frozen_line_budget: 0,
            frozen_cols: 0,
        }
    }

    /// 合成命中幾何：grid 區塊、視窗原點、各列高與各欄寬直接給定（不經推導）。
    fn synthetic(
        grid: Rect,
        top: usize,
        left: usize,
        row_heights: &[u16],
        col_widths: &[u16],
    ) -> HitGeometry {
        HitGeometry {
            grid,
            top,
            left,
            frozen_row_heights: Vec::new(),
            row_heights: row_heights.to_vec(),
            frozen_col_widths: Vec::new(),
            col_widths: col_widths.to_vec(),
        }
    }

    #[test]
    fn hit_test_ignores_headers_borders_and_status_area() {
        // 固定版面：grid 80x17（表頭 y=1、資料 y=2..15、下邊框 y=16），欄名列 x=1..5。
        let g = synthetic(Rect::new(0, 0, 80, 17), 0, 0, &[1; 14], &[12; 5]);
        assert_eq!(hit_test(&g, 7, 2), Some((0, 0)), "first data cell");
        // 上緣、欄名列、左緣、列號欄、下邊框、狀態列、超界座標一律忽略。
        for (x, y) in [
            (8, 0),     // 上緣
            (8, 1),     // 欄名列
            (0, 4),     // 左緣
            (3, 4),     // 列號欄
            (8, 16),    // 下邊框
            (8, 17),    // 狀態列
            (8, 65535), // release 環繞的超界列
            (65535, 4), // 超界欄
        ] {
            assert_eq!(hit_test(&g, x, y), None, "({x},{y}) must be ignored");
        }
    }

    #[test]
    fn hit_test_accumulates_display_row_heights() {
        // 列高 2/3/1：同一邏輯列的不同顯示行都映到同一列。
        let g = synthetic(Rect::new(0, 0, 80, 20), 5, 0, &[2, 3, 1], &[12; 5]);
        for y in [2, 3] {
            assert_eq!(hit_test(&g, 7, y), Some((5, 0)), "row 5 at y={y}");
        }
        for y in [4, 5, 6] {
            assert_eq!(hit_test(&g, 7, y), Some((6, 0)), "row 6 at y={y}");
        }
        assert_eq!(hit_test(&g, 7, 7), Some((7, 0)));
    }

    #[test]
    fn hit_test_ignores_one_cell_column_gap() {
        // 欄距 1：欄 0 佔 x=7..18，x=19 是欄距，欄 1 自 x=20 起。
        let g = synthetic(Rect::new(0, 0, 80, 17), 0, 0, &[1; 14], &[12, 12]);
        assert_eq!(hit_test(&g, 7, 2), Some((0, 0)));
        assert_eq!(hit_test(&g, 18, 2), Some((0, 0)));
        assert_eq!(hit_test(&g, 19, 2), None, "spacing column must be ignored");
        assert_eq!(hit_test(&g, 20, 2), Some((0, 1)));
        assert_eq!(hit_test(&g, 31, 2), Some((0, 1)));
        assert_eq!(hit_test(&g, 32, 2), None, "gap after the last column");
    }

    #[test]
    fn hit_test_stops_clipped_last_row_at_bottom_border() {
        // grid 高 6：內緣 y=1..5；第三列名義高 3，但只露出第一行就被下邊框裁切。
        let g = synthetic(Rect::new(0, 0, 20, 6), 0, 0, &[1, 1, 3], &[12]);
        assert_eq!(hit_test(&g, 7, 2), Some((0, 0)));
        assert_eq!(hit_test(&g, 7, 3), Some((1, 0)));
        assert_eq!(hit_test(&g, 7, 4), Some((2, 0)), "clipped row still maps");
        assert_eq!(hit_test(&g, 7, 5), None, "bottom border");
        assert_eq!(hit_test(&g, 7, 6), None);
    }

    #[test]
    fn hit_test_clips_last_column_and_ignores_blank_right_of_it() {
        // 最後一欄名義寬 75 被右邊框裁切：欄內 x 仍選該欄，邊框本身忽略。
        let clipped = synthetic(Rect::new(0, 0, 80, 17), 0, 0, &[1; 14], &[75]);
        assert_eq!(hit_test(&clipped, 7, 2), Some((0, 0)));
        assert_eq!(hit_test(&clipped, 78, 2), Some((0, 0)));
        assert_eq!(hit_test(&clipped, 79, 2), None, "right border");

        // 最後一欄右側的空白（欄寬總和小於內寬）忽略。
        let blank = synthetic(Rect::new(0, 0, 80, 17), 0, 0, &[1; 14], &[12]);
        assert_eq!(hit_test(&blank, 18, 2), Some((0, 0)));
        for x in [20, 40, 78] {
            assert_eq!(hit_test(&blank, x, 2), None, "blank right of column");
        }
    }

    #[test]
    fn hit_test_maps_viewport_origin_to_absolute_addresses() {
        // 視窗原點 (3, 2)：螢幕左上資料格是 C4（0-based 列 3、欄 2）。
        let g = synthetic(Rect::new(0, 0, 80, 20), 3, 2, &[1; 14], &[12; 3]);
        assert_eq!(hit_test(&g, 7, 2), Some((3, 2)));
        assert_eq!(hit_test(&g, 20, 5), Some((6, 3)));
    }

    #[test]
    fn hit_test_clamped_snaps_above_data_area_to_first_visible_cell() {
        // 拖曳到上邊框、欄名列或螢幕外：夾到第一可見列與指標所在／最近欄。
        let g = synthetic(Rect::new(0, 0, 80, 17), 3, 2, &[1; 14], &[12; 5]);
        for (x, y) in [(8, 0), (8, 1), (7, 0)] {
            assert_eq!(hit_test_clamped(&g, x, y), Some((3, 2)), "({x},{y})");
        }
        // 欄已命中時只夾列：x=20 是第二可見欄（絕對欄 3）。
        assert_eq!(hit_test_clamped(&g, 20, 0), Some((3, 3)));
    }

    #[test]
    fn hit_test_clamped_snaps_below_bottom_border_to_last_visible_row() {
        // 下邊框、狀態列與超界列都夾到最後可見列（14 列資料的最後一列）。
        let g = synthetic(Rect::new(0, 0, 80, 17), 0, 0, &[1; 14], &[12; 5]);
        for (x, y) in [(8, 16), (8, 17), (8, 65535)] {
            assert_eq!(hit_test_clamped(&g, x, y), Some((13, 0)), "({x},{y})");
        }
    }

    #[test]
    fn hit_test_clamped_snaps_left_of_data_columns_to_first_visible_column() {
        // 左邊框與列號欄都夾到第一可見欄；列仍由 y 決定。
        let g = synthetic(Rect::new(0, 0, 80, 17), 0, 0, &[1; 14], &[12; 5]);
        for x in [0, 3, 6] {
            assert_eq!(hit_test_clamped(&g, x, 4), Some((2, 0)), "x={x}");
        }
    }

    #[test]
    fn hit_test_clamped_snaps_right_of_last_painted_column_to_last_column() {
        // 最後一欄右側空白、右邊框與超界欄都夾到最後可見欄。
        let g = synthetic(Rect::new(0, 0, 80, 17), 0, 0, &[1; 14], &[12; 5]);
        for x in [72, 75, 78, 79, 65535] {
            assert_eq!(hit_test_clamped(&g, x, 4), Some((2, 4)), "x={x}");
        }
    }

    #[test]
    fn hit_test_clamped_keeps_clipped_last_row_and_column() {
        // grid 高 6：第三列只露第一行就被下邊框裁切；最後一欄寬 75 被右邊框裁切。
        let g = synthetic(Rect::new(0, 0, 20, 6), 0, 0, &[1, 1, 3], &[75]);
        assert_eq!(hit_test_clamped(&g, 7, 5), Some((2, 0)), "bottom border");
        assert_eq!(hit_test_clamped(&g, 7, 6), Some((2, 0)), "outside grid");
        assert_eq!(hit_test_clamped(&g, 19, 2), Some((0, 0)), "right border");
    }

    #[test]
    fn hit_test_clamped_returns_none_without_visible_cells() {
        // 空幾何與無資料列的 grid 不可夾取：回 None 不 panic。
        let empty = synthetic(Rect::new(0, 0, 0, 0), 0, 0, &[], &[]);
        assert_eq!(hit_test_clamped(&empty, 3, 3), None);
        let no_rows = synthetic(Rect::new(0, 0, 80, 3), 0, 0, &[], &[12]);
        assert_eq!(hit_test_clamped(&no_rows, 3, 3), None);
        let no_cols = synthetic(Rect::new(0, 0, 80, 17), 0, 0, &[1; 14], &[]);
        assert_eq!(hit_test_clamped(&no_cols, 3, 3), None);
    }

    #[test]
    fn wrap_short_exact_ascii_and_empty() {
        // 短文全顯一行。
        assert_eq!(wrap_cell_text("hi", 12), vec!["hi".to_string()]);
        // 剛好整欄只佔一行（12 格）。
        assert_eq!(
            wrap_cell_text("123456789012", 12),
            vec!["123456789012".to_string()]
        );
        // ASCII 長文連續硬折（欄寬 12）。
        assert_eq!(
            wrap_cell_text("hello world long text", 12),
            vec!["hello world ".to_string(), "long text".to_string()]
        );
        // 空顯示維持一行空。
        assert_eq!(wrap_cell_text("", 12), vec!["".to_string()]);
    }

    #[test]
    fn wrap_cjk_no_split_and_height_capped_by_vis_lines() {
        // 寬字不切半：欄寬 5，"中文ABC" 佔 2+2+1=5 剛好，下一字換行。
        assert_eq!(
            wrap_cell_text("中文ABC", 5),
            vec!["中文A".to_string(), "BC".to_string()]
        );
        // 顯示高度 = min(needed, vis_lines)，至少一行；超長硬截斷無省略號。
        assert_eq!(wrap_display_height(1, 14), 1);
        assert_eq!(wrap_display_height(2, 14), 2);
        assert_eq!(wrap_display_height(10, 3), 3);
        assert_eq!(wrap_display_height(0, 5), 1);
        // 截斷無省略號：取前 vis_lines 行即是顯示內容。
        let lines = wrap_cell_text("hello world long text plus more plus more", 12);
        let h = wrap_display_height(lines.len(), 2);
        assert!(!lines[..h].join("\n").contains('…'));
        assert_eq!(h, 2);
    }

    #[test]
    fn origin_height_aware_matches_logical_rule_when_uniform() {
        // 全列高 1：逐格等於舊邏輯（`cursor < top → top=cursor`；`cursor ≥ top+vis → cursor+1-vis`）。
        for cursor in 0..14usize {
            for top in 0..14usize {
                for vis in 1..6usize {
                    let mut want = top;
                    if cursor < want {
                        want = cursor;
                    }
                    if cursor >= want + vis {
                        want = cursor + 1 - vis;
                    }
                    let got = origin_height_aware(cursor, top, vis, |_| 1);
                    assert_eq!(got, want, "cursor={cursor} top={top} vis={vis}");
                }
            }
        }
    }

    #[test]
    fn origin_height_aware_keeps_cursor_row_fully_visible() {
        // 高度序列（含與 vis 同高、以及超過 vis 的存量列高）。
        let h = |r: usize| [2usize, 1, 3, 1, 5][r.min(4)];
        for vis in 1..8usize {
            for top in 0..5usize {
                for cursor in 0..5usize {
                    let t = origin_height_aware(cursor, top, vis, h);
                    let heights: Vec<usize> = (t..=cursor).map(h).collect();
                    assert!(
                        cursor_row_visible(t, cursor, &heights, vis),
                        "cursor={cursor} top={top} vis={vis} got={t}"
                    );
                    // 僅在實際捲動時要求最小捲動（原點原本已可見時刻意不動；上移分支為置頂語意）。
                    if t != top && cursor >= top && t > 0 {
                        let sum: usize = (t - 1..=cursor).map(h).sum();
                        assert!(sum > vis, "not minimal: cursor={cursor} vis={vis} t={t}");
                    }
                    // 幂等：以結果為原點再算一次不動（不震盪）。
                    assert_eq!(origin_height_aware(cursor, t, vis, h), t);
                }
            }
        }
    }

    #[test]
    fn cursor_row_visible_requires_full_row_and_top_for_oversized() {
        assert!(cursor_row_visible(0, 1, &[2, 1], 3));
        assert!(!cursor_row_visible(0, 1, &[2, 1], 2));
        assert!(cursor_row_visible(1, 1, &[1], 2));
        // 存量列高 > 可見行數：只能置頂裁剪。
        assert!(cursor_row_visible(2, 2, &[8], 2));
        assert!(!cursor_row_visible(1, 2, &[1, 8], 2));
        // 游標列不在序列內（原點在游標列之下）即不成立。
        assert!(!cursor_row_visible(3, 2, &[1], 5));
    }

    #[test]
    fn wrap_all_types_share_same_hard_break_rule() {
        // 全型別同一折行規則：以下皆為各型別顯示文字的字元硬折（欄寬內按顯示寬切分）。
        assert_eq!(
            wrap_cell_text("987654321098765", 12),
            vec!["987654321098".to_string(), "765".to_string()]
        );
        assert_eq!(
            wrap_cell_text("2024-01-02", 5),
            vec!["2024-".to_string(), "01-02".to_string()]
        );
        assert_eq!(
            wrap_cell_text("FALSE", 4),
            vec!["FALS".to_string(), "E".to_string()]
        );
        assert_eq!(
            wrap_cell_text("ABCDE12345FGHIJ67890", 12),
            vec!["ABCDE12345FG".to_string(), "HIJ67890".to_string()]
        );
        assert_eq!(
            wrap_cell_text("#DIV/0!", 4),
            vec!["#DIV".to_string(), "/0!".to_string()]
        );
    }

    #[test]
    fn wrap_wide_char_boundary_never_splits() {
        // 放不下的寬字整字換行，不切半。
        assert_eq!(
            wrap_cell_text("AB中", 3),
            vec!["AB".to_string(), "中".to_string()]
        );
        assert_eq!(
            wrap_cell_text("A中文B", 4),
            vec!["A中".to_string(), "文B".to_string()]
        );
        assert_eq!(
            wrap_cell_text("中文測試", 6),
            vec!["中文測".to_string(), "試".to_string()]
        );
        // 欄比寬字窄：整字成行保證進展。
        assert_eq!(wrap_cell_text("中", 1), vec!["中".to_string()]);
        // 高度下限：可見行數退化為 0 仍至少一行。
        assert_eq!(wrap_display_height(5, 0), 1);
    }

    #[test]
    fn wrap_hard_line_breaks_before_width_wrap() {
        // #49：先按 `\n` 硬切，再依欄寬折行；尾端空行保留。
        assert_eq!(
            wrap_cell_text("a\nb", 12),
            vec!["a".to_string(), "b".to_string()]
        );
        assert_eq!(
            wrap_cell_text("a\n", 12),
            vec!["a".to_string(), "".to_string()]
        );
        assert_eq!(
            wrap_cell_text("\n", 12),
            vec!["".to_string(), "".to_string()]
        );
        assert_eq!(
            wrap_cell_text("ab\ncdef", 3),
            vec!["ab".to_string(), "cde".to_string(), "f".to_string()]
        );
        assert_eq!(
            wrap_cell_text("中文\nAB", 4),
            vec!["中文".to_string(), "AB".to_string()]
        );
    }

    #[test]
    fn row_height_grows_for_hard_break_and_edit_row() {
        use crate::model::Cell;
        let mut ws = Worksheet::new("S");
        ws.set(0, 0, Cell::from_input("a\nb")).unwrap();
        // W 關：內容行數成長，存量列高是地板。
        assert_eq!(
            row_height(&ws, vp(0, 8, 10), 0, false, None).display_height(),
            Some(2)
        );
        ws.set_row_height(0, 4).unwrap();
        assert_eq!(
            row_height(&ws, vp(0, 8, 10), 0, false, None).display_height(),
            Some(4)
        );
        // W 開：忽略存量，取內容高度。
        assert_eq!(
            row_height(&ws, vp(0, 8, 10), 0, true, None).display_height(),
            Some(2)
        );
        // 超過 vis_lines 封頂。
        ws.set(1, 0, Cell::from_input("1\n2\n3\n4\n5")).unwrap();
        assert_eq!(
            row_height(&ws, vp(0, 8, 3), 1, false, None).display_height(),
            Some(3)
        );
        // 無硬換行：存量列高原樣返回（即使超過 vis；狀態列不揭露）。
        ws.set(2, 0, Cell::from_input("plain")).unwrap();
        ws.set_row_height(2, 8).unwrap();
        assert_eq!(
            row_height(&ws, vp(0, 8, 3), 2, false, None).display_height(),
            None
        );
        assert_eq!(row_height(&ws, vp(0, 8, 3), 2, false, None).height(), 8);
        // 編輯緩衝：W 關取 max(存量, 硬行數)，W 開取全列內容高度。
        let edit = EditRow {
            col: 0,
            lines: vec!["x".to_string(), "y".to_string(), "z".to_string()],
        };
        assert_eq!(
            row_height(&ws, vp(0, 8, 10), 3, false, Some(&edit)).display_height(),
            Some(3)
        );
        ws.set_row_height(3, 5).unwrap();
        assert_eq!(
            row_height(&ws, vp(0, 8, 10), 3, false, Some(&edit)).display_height(),
            Some(5)
        );
        assert_eq!(
            row_height(&ws, vp(0, 8, 10), 3, true, Some(&edit)).display_height(),
            Some(3)
        );
        // 緩衝取代模型內容：模型無硬換行，緩衝有 → 仍成長。
        assert!(row_has_hard_break(
            &ws,
            3,
            ColumnWindows::new(0, 0, 8),
            Some(&edit)
        ));
    }

    #[test]
    fn edit_row_height_matches_the_committed_row_while_editing() {
        use crate::model::Cell;
        let mut ws = Worksheet::new("S");
        ws.set(0, 0, Cell::from_input("plain")).unwrap();
        // 鄰欄含六條硬行：確認後那一列本來就是六行高，編輯中不得縮短
        // （ADR-0058 §5：編輯列以「緩衝當已確認內容」計高，進出 Insert 不跳）。
        ws.set(0, 1, Cell::from_input("a\nb\nc\nd\ne\nf")).unwrap();
        let edit = EditRow {
            col: 0,
            lines: vec!["x".to_string(), "y".to_string(), "z".to_string()],
        };
        for wrap in [false, true] {
            assert_eq!(
                row_height(&ws, vp(0, 8, 10), 0, wrap, Some(&edit)).display_height(),
                Some(6),
                "wrap={wrap}: 編輯列與非編輯列同一條公式"
            );
        }
    }

    #[test]
    fn edit_row_height_wraps_the_buffer_at_the_column_width() {
        use crate::model::Cell;
        let mut ws = Worksheet::new("S");
        ws.set(0, 0, Cell::from_input("plain")).unwrap();
        ws.set_col_width(0, 8).unwrap();
        // 緩衝兩條硬行，其中一條長過欄寬：W 關閉時含格內換行的列照常折行
        // （ADR-0009），所以編輯列是三行高，不是硬行數的二。
        let edit = EditRow {
            col: 0,
            lines: vec!["0123456789ABCDEF".to_string(), "x".to_string()],
        };
        assert_eq!(
            row_height(&ws, vp(0, 8, 10), 0, false, Some(&edit)).display_height(),
            Some(3)
        );
    }

    #[test]
    fn row_height_of_a_frozen_row_uses_the_frozen_segment_budget() {
        // 凍結列不再以列數封頂：列數 2、顯示列高 3 的列照樣量到 3；
        // 封頂的是凍結段自己的顯示行上限（`frozen_line_budget`）。
        use crate::model::Cell;
        let mut ws = Worksheet::new("S");
        for row in [0, 5] {
            ws.set(
                row,
                0,
                Cell::from_input("0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ"),
            )
            .unwrap();
        }
        ws.set_frozen(crate::model::FrozenPanes::new(2, 0)).unwrap();
        let frozen = Viewport {
            frozen_rows: 2,
            frozen_line_budget: 12,
            ..vp(0, 8, 10)
        };
        assert_eq!(
            row_height(&ws, frozen, 0, true, None).height(),
            3,
            "the frozen row keeps its natural display height"
        );
        assert_eq!(
            row_height(&ws, frozen, 5, true, None).height(),
            3,
            "scrollable rows keep the line budget"
        );
        let tight = Viewport {
            frozen_line_budget: 2,
            ..frozen
        };
        assert_eq!(
            row_height(&ws, tight, 0, true, None).height(),
            2,
            "the frozen segment budget, not the row count, caps it"
        );
    }

    #[test]
    fn row_height_clamps_zero_and_out_of_range_viewport() {
        use crate::model::Cell;
        let mut ws = Worksheet::new("S");
        ws.set(0, 0, Cell::from_input("a\nb")).unwrap();
        // cols = 0 夾到 1：欄 0 的硬換行仍被量到。
        assert_eq!(
            row_height(&ws, vp(0, 0, 10), 0, false, None),
            RowHeight::Display(2)
        );
        // lines = 0 夾到 1：顯示列高封頂為 1。
        assert_eq!(
            row_height(&ws, vp(0, 8, 0), 0, false, None),
            RowHeight::Display(1)
        );
        // left 超界夾回最後一欄：與合法原點同答案，不 panic。
        let out = row_height(&ws, vp(MAX_COLS + 5, 8, 10), 0, false, None);
        assert_eq!(
            out,
            row_height(&ws, vp(MAX_COLS - 1, 8, 10), 0, false, None)
        );
        assert_eq!(out, RowHeight::Stored(1));
    }

    #[test]
    fn row_height_distinguishes_stored_from_display() {
        use crate::model::Cell;
        let ws = Worksheet::new("S");
        // W 關且無格內換行：存量列高，狀態列不揭露顯示值。
        let stored = row_height(&ws, vp(0, 8, 10), 0, false, None);
        assert_eq!(stored, RowHeight::Stored(1));
        assert_eq!(stored.height(), 1);
        assert_eq!(stored.display_height(), None);
        // 含格內換行：內容驅動，顯示列高。
        let mut ws = ws;
        ws.set(0, 0, Cell::from_input("a\nb")).unwrap();
        let display = row_height(&ws, vp(0, 8, 10), 0, false, None);
        assert_eq!(display, RowHeight::Display(2));
        assert_eq!(display.height(), 2);
        assert_eq!(display.display_height(), Some(2));
        // W 開即使無格內換行也是顯示列高，存量列高不參與。
        ws.set_row_height(0, 5).unwrap();
        assert_eq!(
            row_height(&ws, vp(0, 8, 10), 0, true, None),
            RowHeight::Display(2)
        );
    }

    #[test]
    fn derive_row_height_and_scrolled_top_share_one_measurement_path() {
        use crate::model::Cell;
        let mut ws = Worksheet::new("S");
        // 混合量測規則：格內換行、合併錨點折行、存量高列、普通長文。
        ws.set(0, 0, Cell::from_input("a\nb\nc")).unwrap();
        ws.set(
            1,
            0,
            Cell::from_input("merged heading text long enough to wrap"),
        )
        .unwrap();
        ws.apply_load_merges([MergeRect::new(1, 0, 1, 1)]);
        ws.set_row_height(2, 4).unwrap();
        ws.set(2, 0, Cell::from_input("plain")).unwrap();
        for row in 3..8 {
            ws.set(row, 0, Cell::from_input("hello world long text"))
                .unwrap();
        }
        for wrap in [false, true] {
            let slice = derive(&ws, 0, 0, true, Viewport::default(), 80, 20, wrap, None);
            // 單列列高查詢與畫面同一份顯示列高。
            for (offset, layout) in slice.rows.iter().enumerate() {
                let row = slice.viewport.top + offset;
                assert_eq!(
                    row_height(&ws, slice.viewport, row, wrap, None).height(),
                    layout.height,
                    "row {row} wrap={wrap}"
                );
            }
            // 滾輪步進在同一個顯示列高序列上累加。
            let mut covered = 0;
            let mut top = 0;
            while covered < 3 {
                covered += slice.rows[top].height;
                top += 1;
            }
            assert_eq!(
                scrolled_top(&ws, slice.viewport, wrap, 3, true),
                top,
                "wheel step must accumulate the drawn heights, wrap={wrap}"
            );
            // 編輯列覆蓋也走同一條路徑。
            let edit = EditRow {
                col: 0,
                lines: (0..4).map(|i| i.to_string()).collect(),
            };
            let editing = derive(
                &ws,
                0,
                0,
                true,
                Viewport::default(),
                80,
                20,
                wrap,
                Some(&edit),
            );
            assert_eq!(
                row_height(&ws, editing.viewport, 0, wrap, Some(&edit)).height(),
                editing.rows[0].height,
                "edit override wrap={wrap}"
            );
        }
    }

    #[test]
    fn scrolled_top_steps_three_flat_rows() {
        let ws = Worksheet::new("S");
        assert_eq!(scrolled_top(&ws, vp(0, 8, 20), false, 3, true), 3);
        assert_eq!(scrolled_top(&ws, vp(0, 8, 20), false, 3, false), 0);

        let lower = Viewport {
            top: 6,
            ..vp(0, 8, 20)
        };
        assert_eq!(scrolled_top(&ws, lower, false, 3, false), 3);
    }

    #[test]
    fn scrolled_top_rounds_tall_rows_up_to_whole_rows() {
        // 一次 3 顯示行：列高 h 每次前進 ceil(3/h) 列，至少 1 列。
        for height in 2..=8u16 {
            let mut ws = Worksheet::new("S");
            for row in 0..12 {
                ws.set_row_height(row, height).unwrap();
            }
            let prev = vp(0, 8, 20);
            let want = (3usize.div_ceil(height as usize)).max(1);
            assert_eq!(
                scrolled_top(&ws, prev, false, 3, true),
                want,
                "down at row height {height}"
            );
            let lower = Viewport { top: 8, ..prev };
            assert_eq!(
                scrolled_top(&ws, lower, false, 3, false),
                8 - want,
                "up at row height {height}"
            );
        }
    }

    #[test]
    fn scrolled_top_clamps_at_last_row_when_scrolling_down() {
        let ws = Worksheet::new("S");
        let prev = Viewport {
            top: MAX_ROWS - 1,
            ..vp(0, 8, 20)
        };
        assert_eq!(scrolled_top(&ws, prev, false, 3, true), MAX_ROWS - 1);
        let near = Viewport {
            top: MAX_ROWS - 2,
            ..prev
        };
        assert_eq!(scrolled_top(&ws, near, false, 3, true), MAX_ROWS - 1);
        let out = Viewport {
            top: MAX_ROWS + 5,
            ..prev
        };
        assert_eq!(
            scrolled_top(&ws, out, false, 3, true),
            MAX_ROWS - 1,
            "out-of-range origin clamps before stepping"
        );
    }

    #[test]
    fn scrolled_top_clamps_at_first_row_when_scrolling_up() {
        let ws = Worksheet::new("S");
        for top in [0, 1, 2] {
            let prev = Viewport {
                top,
                ..vp(0, 8, 20)
            };
            assert_eq!(
                scrolled_top(&ws, prev, false, 3, false),
                0,
                "up from row {top}"
            );
        }
    }

    #[test]
    fn scrolled_top_is_pure_and_never_panics() {
        // 相同輸入重複呼叫得到同一答案；退化預算與超界原點都不 panic。
        let ws = Worksheet::new("S");
        let cases = [
            Viewport::default(),
            Viewport {
                top: MAX_ROWS,
                ..vp(MAX_COLS, 0, 0)
            },
            Viewport {
                top: MAX_ROWS - 1,
                ..vp(0, 1, 1)
            },
        ];
        for prev in cases {
            for down in [false, true] {
                let first = scrolled_top(&ws, prev, false, 3, down);
                let second = scrolled_top(&ws, prev, false, 3, down);
                assert_eq!(first, second, "scrolled_top must be pure");
                assert!(first < MAX_ROWS, "origin must stay in range");
            }
        }
    }

    #[test]
    fn scrolled_top_uses_clamped_budget_once() {
        use crate::model::Cell;
        let mut ws = Worksheet::new("S");
        for row in 0..6 {
            ws.set(row, 0, Cell::from_input("a\nb")).unwrap();
        }
        // cols = 0 夾到 1：欄 0 的硬換行仍被量到，每列 2 顯示行，3 行前進 2 列。
        assert_eq!(scrolled_top(&ws, vp(0, 0, 10), false, 3, true), 2);
        // lines = 0 夾到 1：每列封頂 1 行，3 行前進 3 列。
        assert_eq!(scrolled_top(&ws, vp(0, 8, 0), false, 3, true), 3);
        // 非預設 lines = 2：每列封頂 2 行，3 行前進 2 列。
        assert_eq!(scrolled_top(&ws, vp(0, 8, 2), false, 3, true), 2);
    }

    #[test]
    fn derive_follows_cursor_or_preserves_free_scroll_origin() {
        use crate::model::Cell;

        // 取樣維度：grid 寬高、欄寬、存量列高（含超過行預算者）、W、格內換行、
        // 編輯範圍、前一個視窗（滯後）與跟隨開關。
        let grid_sizes = [(0u16, 0u16), (20, 3), (40, 4), (80, 8), (80, 20), (120, 30)];
        let widths = [4u16, 20];
        let cursor_rows = [0usize, 2, 7, MAX_ROWS - 1];
        let cursor_cols = [0usize, 1, 4];
        let prev_views = [
            Viewport::default(),
            Viewport {
                top: 0,
                left: 0,
                lines: 1,
                cols: 1,
                frozen_rows: 0,
                frozen_line_budget: 0,
                frozen_cols: 0,
            },
            Viewport {
                top: 7,
                left: 4,
                lines: 20,
                cols: 8,
                frozen_rows: 0,
                frozen_line_budget: 0,
                frozen_cols: 0,
            },
            Viewport {
                top: MAX_ROWS - 2,
                left: 0,
                lines: 20,
                cols: 8,
                frozen_rows: 0,
                frozen_line_budget: 0,
                frozen_cols: 0,
            },
            // 超界原點：自由捲動只夾回合法範圍。
            Viewport {
                top: MAX_ROWS,
                left: MAX_COLS,
                lines: 20,
                cols: 8,
                frozen_rows: 0,
                frozen_line_budget: 0,
                frozen_cols: 0,
            },
        ];
        let contents = [
            "plain",
            "hello world long text with enough words to wrap",
            "a\nb\nc",
            "0123456789ABCDEF\nsecond line also wraps",
            "中文測試長文本內容繼續延伸更多字元",
        ];
        let mut sheets: Vec<(&str, u16, Worksheet)> = Vec::new();
        for content in contents {
            for &width in &widths {
                let mut ws = Worksheet::new("S");
                for row in 0..10 {
                    ws.set(row, 0, Cell::from_input(content)).unwrap();
                    ws.set(row, 1, Cell::from_input("neighbour text long enough"))
                        .unwrap();
                    ws.set(row, 2, Cell::from_input("x")).unwrap();
                    ws.set(row, 4, Cell::from_input("a\nb")).unwrap();
                    // 存量列高 1..=8；部分列高超過矮視窗的行預算（ADR-0005 置頂）。
                    ws.set_row_height(row, ((row + width as usize) % 8 + 1) as u16)
                        .unwrap();
                }
                for col in 0..6 {
                    ws.set_col_width(col, width).unwrap();
                }
                sheets.push((content, width, ws));
            }
        }
        let edit_cases: [Option<Vec<String>>; 3] = [
            None,
            Some(vec!["abc".to_string()]),
            Some(vec!["a".to_string(), "b".to_string(), "c".to_string()]),
        ];
        for (content, width, ws) in &sheets {
            for &(grid_width, grid_height) in &grid_sizes {
                let lines = visible_lines(grid_height).max(1);
                for &wrap in &[false, true] {
                    for &cursor_row in &cursor_rows {
                        for &cursor_col in &cursor_cols {
                            for (edit_idx, edit_case) in edit_cases.iter().enumerate() {
                                let edit = edit_case.as_ref().map(|lines| EditRow {
                                    col: cursor_col,
                                    lines: lines.clone(),
                                });
                                for &prev in &prev_views {
                                    for &follow in &[true, false] {
                                        let ctx = || {
                                            format!(
                                                "content={content:?} width={width} grid={grid_width}x{grid_height} \
                                                 wrap={wrap} cursor=({cursor_row},{cursor_col}) edit={edit_idx} \
                                                 prev={prev:?} follow={follow}"
                                            )
                                        };
                                        let slice = derive(
                                            ws,
                                            cursor_row,
                                            cursor_col,
                                            follow,
                                            prev,
                                            grid_width,
                                            grid_height,
                                            wrap,
                                            edit.as_ref(),
                                        );
                                        // (e) 行預算與切片長度 = min(lines, MAX_ROWS - top)：
                                        // 跟隨與自由捲動同一契約。
                                        assert_eq!(slice.viewport.lines, lines, "{}", ctx());
                                        assert_eq!(
                                            slice.rows.len(),
                                            lines.min(MAX_ROWS - slice.viewport.top),
                                            "{}",
                                            ctx()
                                        );
                                        if follow {
                                            // (a) 列原點在格游標列之上或同列。
                                            assert!(slice.viewport.top <= cursor_row, "{}", ctx());
                                            // (c) 格游標欄落在 [left, left + cols)。
                                            assert!(slice.viewport.left <= cursor_col, "{}", ctx());
                                            assert!(
                                                cursor_col
                                                    < slice.viewport.left + slice.viewport.cols,
                                                "{}",
                                                ctx()
                                            );
                                            // (b) 游標列整列可見；存量列高超過行預算時置頂
                                            // （ADR-0005）。
                                            let offset = cursor_row - slice.viewport.top;
                                            assert!(offset < slice.rows.len(), "{}", ctx());
                                            let height = slice.rows[offset].height;
                                            if height > lines {
                                                assert_eq!(
                                                    slice.viewport.top,
                                                    cursor_row,
                                                    "{}",
                                                    ctx()
                                                );
                                            } else {
                                                let above: usize = slice.rows[..offset]
                                                    .iter()
                                                    .map(|r| r.height)
                                                    .sum();
                                                assert!(above + height <= lines, "{}", ctx());
                                            }
                                            // (f) 前一個原點在游標列之上卻被推到更上緣時，
                                            // 必是它原本就塞不下（最小捲動）；用回傳切片的高度
                                            // 檢查。
                                            if prev.top <= cursor_row
                                                && slice.viewport.top < prev.top
                                            {
                                                let start = prev.top - slice.viewport.top;
                                                let end = cursor_row - slice.viewport.top;
                                                assert!(end < slice.rows.len(), "{}", ctx());
                                                let sum: usize = slice.rows[start..=end]
                                                    .iter()
                                                    .map(|r| r.height)
                                                    .sum();
                                                assert!(
                                                    sum > lines,
                                                    "previous origin still fits: sum={sum} {}",
                                                    ctx()
                                                );
                                            }
                                        } else {
                                            // 自由捲動：兩個原點都沿用前值（只夾回合法範圍），
                                            // 不追逐游標；游標列／欄可見性刻意不成立。
                                            assert_eq!(
                                                slice.viewport.top,
                                                prev.top.min(MAX_ROWS - 1),
                                                "{}",
                                                ctx()
                                            );
                                            assert_eq!(
                                                slice.viewport.left,
                                                prev.left.min(MAX_COLS - 1),
                                                "{}",
                                                ctx()
                                            );
                                        }
                                        // (d) 同一 follow 下以結果自身為前一個視窗再推導不震盪。
                                        let again = derive(
                                            ws,
                                            cursor_row,
                                            cursor_col,
                                            follow,
                                            slice.viewport,
                                            grid_width,
                                            grid_height,
                                            wrap,
                                            edit.as_ref(),
                                        );
                                        assert_eq!(again.viewport, slice.viewport, "{}", ctx());
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    /// 合成分段命中幾何（凍結列／欄 + 分割線 + 可捲動段）。
    fn synthetic_frozen(
        grid: Rect,
        top: usize,
        left: usize,
        frozen_row_heights: &[u16],
        row_heights: &[u16],
        frozen_col_widths: &[u16],
        col_widths: &[u16],
    ) -> HitGeometry {
        HitGeometry {
            grid,
            top,
            left,
            frozen_row_heights: frozen_row_heights.to_vec(),
            row_heights: row_heights.to_vec(),
            frozen_col_widths: frozen_col_widths.to_vec(),
            col_widths: col_widths.to_vec(),
        }
    }

    #[test]
    fn hit_test_maps_both_segments_and_ignores_the_divider_cells() {
        // 凍結列 0,1（y=2,3）、分割線列 y=4、可捲動列自 top=5 起（y=5..）；
        // 凍結欄 A,B（x=7..18, 20..31）、分割線欄 x=33、可捲動欄自 left=9 起（x=35..）。
        let g = synthetic_frozen(
            Rect::new(0, 0, 80, 20),
            5,
            9,
            &[1, 1],
            &[1; 12],
            &[12, 12],
            &[12, 12],
        );
        assert_eq!(hit_test(&g, 7, 2), Some((0, 0)), "first frozen row/column");
        assert_eq!(hit_test(&g, 20, 3), Some((1, 1)), "frozen row 2 / column B");
        assert_eq!(hit_test(&g, 7, 4), None, "horizontal divider row");
        assert_eq!(hit_test(&g, 33, 2), None, "vertical divider column");
        assert_eq!(hit_test(&g, 33, 4), None, "divider crossing cell");
        assert_eq!(
            hit_test(&g, 7, 5),
            Some((5, 0)),
            "scrollable row with frozen A"
        );
        assert_eq!(
            hit_test(&g, 35, 3),
            Some((1, 9)),
            "scrollable column with frozen row"
        );
        assert_eq!(hit_test(&g, 35, 5), Some((5, 9)), "scrollable corner");
        assert_eq!(
            hit_test(&g, 32, 5),
            None,
            "spacing before the divider column"
        );
    }

    #[test]
    fn hit_test_clamped_on_a_divider_snaps_to_a_real_cell() {
        let g = synthetic_frozen(
            Rect::new(0, 0, 80, 20),
            5,
            9,
            &[1, 1],
            &[1; 12],
            &[12, 12],
            &[12, 12],
        );
        // 分割線與兩側等距：取後面的格（可捲動首列／首欄）。
        assert_eq!(hit_test_clamped(&g, 33, 4), Some((5, 9)));
        // 凍結末欄右側的欄距：右鄰是分割線，仍夾回凍結末欄。
        assert_eq!(hit_test_clamped(&g, 32, 4), Some((5, 1)));
        // 拖曳到凍結段內仍可命中；拖到畫面上方夾到凍結首列。
        assert_eq!(hit_test_clamped(&g, 20, 3), Some((1, 1)));
        assert_eq!(hit_test_clamped(&g, 7, 0), Some((0, 0)));
        // 拖到右側空白夾到最後可捲動欄（左=9，僅兩個可見欄：9、10）。
        assert_eq!(hit_test_clamped(&g, 70, 2), Some((0, 10)));
    }

    #[test]
    fn derive_reports_frozen_counts_and_keeps_the_scroll_origin_past_the_split() {
        use crate::model::Cell;
        let mut ws = Worksheet::new("S");
        for row in 0..40 {
            ws.set(row, 0, Cell::from_input(&format!("r{row}")))
                .unwrap();
        }
        ws.set_frozen(crate::model::FrozenPanes::new(2, 2)).unwrap();
        let slice = derive(&ws, 30, 10, true, Viewport::default(), 80, 20, false, None);
        let viewport = slice.viewport;
        assert_eq!((viewport.frozen_rows, viewport.frozen_cols), (2, 2));
        assert!(
            viewport.top >= 2,
            "scroll origin must stay past frozen rows"
        );
        assert!(
            viewport.left >= 2,
            "scroll origin must stay past frozen columns"
        );
        assert_eq!(slice.frozen.len(), 2);
        let first = slice.data_row(0).expect("first drawn row");
        assert_eq!((first.row, first.frozen), (0, true));
        assert_eq!(
            slice.rows.len(),
            viewport.lines,
            "scrollable pane keeps its line budget"
        );
        // 跟隨游標，但游標在凍結段時該軸不動。
        let a = derive(&ws, 1, 1, true, Viewport::default(), 80, 20, false, None);
        let b = derive(&ws, 1, 1, true, a.viewport, 80, 20, false, None);
        assert_eq!(a.viewport.top, b.viewport.top);
        assert_eq!(a.viewport.left, b.viewport.left);
        // 游標進入可捲動段：兩個原點都追逐。
        let c = derive(&ws, 35, 30, true, b.viewport, 80, 20, false, None);
        assert!(c.viewport.top > b.viewport.top, "scroll rows follow");
        assert!(c.viewport.left > b.viewport.left, "scroll columns follow");
        assert_eq!(slice.viewport.lines, c.viewport.lines);
    }

    #[test]
    fn freeze_budget_clips_the_frozen_segment_before_the_scrollable_pane() {
        // 可見行 1／2：連分割線加一列可捲動區都放不下 → 不畫凍結段。
        assert_eq!(frozen_lines_budget(1, true), None);
        assert_eq!(frozen_lines_budget(2, true), None);
        // 可見行 3：凍結段上限 1，分割線 1、可捲動區 1。
        assert_eq!(frozen_lines_budget(3, true), Some(1));
        // 凍結列數不是上限：可見 14 行一律留 12 行給凍結段。
        assert_eq!(frozen_lines_budget(14, true), Some(12));
        assert_eq!(frozen_lines_budget(14, false), None, "no frozen rows");

        // 欄：每個凍結欄 + 分割線 + 一欄可捲動的最小成本。
        let ws = Worksheet::new("S");
        let full = col_draw_cost(ws.col_width(0));
        assert_eq!(frozen_cols_budget(0, &ws, 2), (0, 0), "nothing fits");
        let one = full + col_draw_cost(DIVIDER_W) + col_draw_cost(MIN_COL_WIDTH);
        assert_eq!(
            frozen_cols_budget(one, &ws, 2),
            (1, col_draw_cost(MIN_COL_WIDTH))
        );
        assert_eq!(
            frozen_cols_budget(one - 1, &ws, 2),
            (0, one - 1),
            "frozen segment is clipped first"
        );
        assert_eq!(
            frozen_cols_budget(one + full, &ws, 5),
            (2, col_draw_cost(MIN_COL_WIDTH)),
            "frozen columns fill but leave the scrollable pane one column"
        );
    }

    #[test]
    fn a_tall_frozen_row_uses_the_budget_before_the_tail_is_clipped() {
        // 內容高到超過凍結段上限：最後一列只畫前幾條續行，後面的凍結列才
        // 整列消失；可捲動區仍保留一行（ADR-0046 修訂）。
        use crate::model::Cell;
        let mut ws = Worksheet::new("S");
        ws.set(0, 0, Cell::from_input(&"x".repeat(150))).unwrap();
        ws.set_frozen(crate::model::FrozenPanes::new(2, 0)).unwrap();

        let slice = derive(&ws, 2, 0, false, Viewport::default(), 80, 17, true, None);
        let viewport = slice.viewport;
        assert_eq!(viewport.frozen_line_budget, 12);
        assert_eq!(viewport.frozen_rows, 1, "the second frozen row has no room");
        assert_eq!(slice.frozen[0].height, 12, "the partial row fills the cap");
        assert_eq!(viewport.lines, 1, "scrollable pane keeps one line");
    }

    #[test]
    fn a_merged_frozen_span_uses_the_full_frozen_budget() {
        // 合併跨列也是列高來源：A1:A2 錨點 48 字、W 開，區塊需要 4 行；
        // 凍結段上限 12（不是列數 2）讓兩列各分 2 行。
        let mut ws = merged_sheet(
            &[MergeRect::new(0, 0, 1, 0)],
            &[(0, 0, "0123456789ABCDEFGHIJ0123456789abcdefghijABCDEFGH")],
        );
        ws.set_frozen(crate::model::FrozenPanes::new(2, 0)).unwrap();

        let slice = derive(&ws, 2, 0, false, Viewport::default(), 80, 17, true, None);
        let heights: Vec<usize> = slice.frozen.iter().map(|row| row.height).collect();
        assert_eq!(
            heights,
            [2, 2],
            "four wrapped lines split over two frozen rows"
        );
    }

    #[test]
    fn scrolled_top_never_enters_the_frozen_rows() {
        let ws = {
            let mut ws = Worksheet::new("S");
            ws.set_frozen(crate::model::FrozenPanes::new(5, 0)).unwrap();
            ws
        };
        let prev = vp(0, 8, 20);
        assert_eq!(
            scrolled_top(&ws, prev, false, 3, false),
            5,
            "wheel up stops at the split line"
        );
        assert_eq!(scrolled_top(&ws, prev, false, 3, true), 8);
        // 已經在冷凍段之下才正常往回捲。
        let lower = Viewport { top: 12, ..prev };
        assert_eq!(scrolled_top(&ws, lower, false, 3, false), 9);
    }

    #[test]
    fn remote_cursor_window_is_fitted_from_the_cursor_backwards() {
        use crate::model::col_name;

        let ws = Worksheet::new("S");
        let last = MAX_COLS - 1;
        // 80 欄終端：寬度預算 80-7=73，預設欄寬 12+1 間距 → 5 欄。游標在
        // XFD 時最左原點是 XEZ（16379），由游標欄反向累加得出。
        let left = window_left_for_cursor(80, last, &ws);
        assert_eq!(left, MAX_COLS - 5);
        assert_eq!(col_name(left), "XEZ");
        assert_eq!(col_name(left + 4), "XFD");
        // 左側空間足夠時保留四欄左側脈絡；到頂為 0。
        assert_eq!(window_left_for_cursor(80, 10, &ws), 6);
        assert_eq!(window_left_for_cursor(80, 0, &ws), 0);
        // 預算塞不下任何欄時，游標欄本身仍可見（單欄下限）。
        assert_eq!(window_left_for_cursor(0, 3, &ws), 3);

        // 可見欄預算與右緣在同一份寬度預算內：遠端原點只量預算內的欄。
        assert_eq!(visible_cols_for_sheet(80, left, &ws), 5);
        assert_eq!(visible_cols_for_sheet(80, MAX_COLS - 1, &ws), 1);
        assert_eq!(painted_end(left, 5), MAX_COLS);
    }

    // ---- 合併區域跨列顯示（#179） ----

    /// 測試輔助：先寫錨點再套用合併（`apply_load_merges` 會清掉覆蓋格）。
    fn merged_sheet(merges: &[MergeRect], anchors: &[(usize, usize, &str)]) -> Worksheet {
        use crate::model::Cell;
        let mut ws = Worksheet::new("S");
        for &(row, col, text) in anchors {
            ws.set(row, col, Cell::from_input(text)).unwrap();
        }
        ws.apply_load_merges(merges.iter().copied());
        ws
    }

    #[test]
    fn derive_bands_a_wrapped_anchor_across_a_multi_row_block() {
        // A1:B3 的合併寬 24；34 字在 W 開時折成 24 + 10 兩行。區塊各列基準
        // 高 1、B = 3 > L = 2：不長高，錨點文字的兩行依列帶分到前兩列。
        let ws = merged_sheet(
            &[MergeRect::new(0, 0, 2, 1)],
            &[(0, 0, "0123456789ABCDEFGHIJKLMNOPQRSTUV")],
        );
        let slice = derive(&ws, 0, 0, true, Viewport::default(), 100, 20, true, None);

        let heights: Vec<usize> = slice.rows[..3].iter().map(|row| row.height).collect();
        assert_eq!(heights, [1, 1, 1], "L 小於 B 時區塊不長高");
        let wrapped = |offset: usize| {
            slice.rows[offset]
                .wrapped
                .as_ref()
                .unwrap_or_else(|| panic!("block row {offset} must carry band slices"))
        };
        assert_eq!(wrapped(0)[0], vec!["0123456789AB"], "第一列的 A 欄帶");
        assert_eq!(wrapped(0)[1], vec!["CDEFGHIJKLMN"], "第一列的 B 欄帶");
        assert_eq!(wrapped(1)[0], vec!["OPQRSTUV"], "第二列的 A 欄帶");
        assert_eq!(wrapped(1)[1], vec![""], "第二列的 B 欄超過文字尾端");
        assert!(
            wrapped(2)[0].is_empty() && wrapped(2)[1].is_empty(),
            "帶起點已達 L 的覆蓋列在區塊欄是空帶"
        );
        assert_eq!(
            row_height(&ws, slice.viewport, 2, true, None),
            RowHeight::Display(1),
            "覆蓋列成為內容驅動列"
        );
    }

    #[test]
    fn derive_grows_a_block_and_puts_the_remainder_on_the_top_rows() {
        // A1:A2 的合併寬 12；56 字在 W 開時折成 5 行。B = 2、cap = min(5, 17) = 5、
        // D = 3：每列 +1、餘數 1 給最上方的列 → 顯示列高 [3, 2]。
        let ws = merged_sheet(&[MergeRect::new(0, 0, 1, 0)], &[(0, 0, &"A".repeat(56))]);
        let slice = derive(&ws, 0, 0, true, Viewport::default(), 100, 20, true, None);

        let heights: Vec<usize> = slice.rows[..2].iter().map(|row| row.height).collect();
        assert_eq!(heights, [3, 2], "D 平均分攤、餘數給最上方的列");
        let wrapped = |offset: usize| slice.rows[offset].wrapped.as_ref().unwrap();
        assert_eq!(wrapped(0)[0].len(), 3, "第一列拿前三行帶");
        assert_eq!(wrapped(1)[0].len(), 2, "第二列拿後兩行帶");
        assert_eq!(
            wrapped(1)[0].last().map(String::as_str),
            Some("AAAAAAAA"),
            "第二列的帶從第五行開始（56 字的最後 8 字）"
        );
        assert_eq!(
            row_height(&ws, slice.viewport, 1, true, None),
            RowHeight::Display(2)
        );
    }

    #[test]
    fn derive_caps_block_growth_at_one_screenful() {
        // L = 10（120 字 / 寬 12），可見行數只有 4：cap = min(10, 4) = 4、B = 2、
        // D = 2 → 列高 [2, 2]，總高 4，不是 10。
        let ws = merged_sheet(&[MergeRect::new(0, 0, 1, 0)], &[(0, 0, &"B".repeat(120))]);
        let slice = derive(&ws, 0, 0, true, Viewport::default(), 100, 7, true, None);

        assert_eq!(visible_lines(7), 4);
        let heights: Vec<usize> = slice.rows[..2].iter().map(|row| row.height).collect();
        assert_eq!(heights, [2, 2], "成長封頂在一次畫面高");
        assert!(
            heights.iter().sum::<usize>() <= visible_lines(7),
            "區塊不得長過可見行數"
        );
    }

    #[test]
    fn derive_never_grows_a_block_whose_rows_already_exceed_the_screen() {
        // W 關、錨點有格內換行：A1:A2 的存量列高各 8（模型上限），L 只有 2。
        // 存量列高是地板（B = 16 已超過可見行數 9），區塊不再成長，也不壓縮
        // 既有高度。
        let mut ws = merged_sheet(&[MergeRect::new(0, 0, 1, 0)], &[(0, 0, "a\nb")]);
        ws.set_row_height(0, 8).unwrap();
        ws.set_row_height(1, 8).unwrap();
        let slice = derive(&ws, 0, 0, true, Viewport::default(), 100, 12, false, None);

        assert_eq!(visible_lines(12), 9);
        let heights: Vec<usize> = slice.rows[..2].iter().map(|row| row.height).collect();
        assert_eq!(heights, [8, 8], "B 已超過 lines 時不再成長");
        // 第一列的帶是 [0, 10) ∩ [0, 2)：兩行字都在錨點列；第二列是空帶。
        let wrapped = |offset: usize| slice.rows[offset].wrapped.as_ref().unwrap();
        assert_eq!(wrapped(0)[0], vec!["a", "b"]);
        assert!(wrapped(1)[0].is_empty(), "第二列的帶起點已達 L");
    }

    #[test]
    fn derive_spans_in_cell_breaks_when_wrap_is_off() {
        // 錨點 "a\nb\nc"、A1:A2、W 關：L = 3、B = 2、D = 1 → 列高 [2, 1]；
        // 覆蓋列成為內容驅動列，顯示自己的帶。
        let ws = merged_sheet(&[MergeRect::new(0, 0, 1, 0)], &[(0, 0, "a\nb\nc")]);
        let slice = derive(&ws, 0, 0, true, Viewport::default(), 100, 20, false, None);

        let heights: Vec<usize> = slice.rows[..2].iter().map(|row| row.height).collect();
        assert_eq!(heights, [2, 1]);
        let wrapped = |offset: usize| slice.rows[offset].wrapped.as_ref().unwrap();
        assert_eq!(wrapped(0)[0], vec!["a", "b"], "錨點列拿前兩行");
        assert_eq!(wrapped(1)[0], vec!["c"], "覆蓋列拿第三行");
        assert_eq!(
            row_height(&ws, slice.viewport, 1, false, None),
            RowHeight::Display(1),
            "W 關時覆蓋列也是內容驅動列"
        );
    }

    #[test]
    fn derive_accumulates_blocks_sharing_rows_in_row_major_order() {
        // A1:A3 與 B2:B4 共用第 2、3 列；兩塊錨點各 56 字（寬 12 → L = 5）。
        // A 先（top 0）：B = 3、D = 2 → 第 1、2 列各 +1；B 後（top 1）看到已
        // 長高的列，B = 2+1+1 = 4、D = 1、餘數給最上方的列 → 列高 [2, 3, 1, 1]。
        let ws = merged_sheet(
            &[MergeRect::new(0, 0, 2, 0), MergeRect::new(1, 1, 3, 1)],
            &[(0, 0, &"A".repeat(56)), (1, 1, &"B".repeat(56))],
        );
        let slice = derive(&ws, 0, 0, true, Viewport::default(), 100, 20, true, None);

        let heights: Vec<usize> = slice.rows[..4].iter().map(|row| row.height).collect();
        assert_eq!(heights, [2, 3, 1, 1], "先處理的區塊先就地累積");
        let wrapped = |offset: usize| slice.rows[offset].wrapped.as_ref().unwrap();
        assert_eq!(wrapped(0)[0].len(), 2, "A 區塊第一列的帶");
        assert_eq!(wrapped(1)[0].len(), 3, "A 區塊第二列的帶被 B 區塊撐高");
        assert_eq!(wrapped(1)[1].len(), 3, "B 區塊錨點列拿自己的前三行");
        assert!(wrapped(2)[0].is_empty(), "A 區塊第三列的帶已達 L");
        assert_eq!(wrapped(2)[1].len(), 1, "B 區塊第二列的一行帶");
        assert_eq!(wrapped(3)[1].len(), 1, "B 區塊第三列的一行帶");

        // 同一份輸入重複推導、以及單列查詢，都得到同一組列高。
        let again = derive(&ws, 0, 0, true, Viewport::default(), 100, 20, true, None);
        assert_eq!(
            again.rows[..4]
                .iter()
                .map(|row| row.height)
                .collect::<Vec<_>>(),
            heights,
            "多區塊結果必須可重現"
        );
        for (row, height) in heights.iter().enumerate() {
            assert_eq!(
                row_height(&ws, slice.viewport, row, true, None).height(),
                *height,
                "第 {row} 列：單列查詢與切片同一份列高"
            );
        }
    }

    #[test]
    fn derive_bands_start_at_the_block_top_when_the_origin_is_inside_the_block() {
        // A1:A3 錨點 15 個硬行（L = 15）、W 關；存量列高是地板，B = 3、D = 12 →
        // 每列 +4，顯示列高 [5, 5, 5]。自由捲動原點落在第 2 列：第二列的帶仍是
        // [5, 10)，顯示第 6..10 行，不是從頭。
        let text = (1..=15)
            .map(|i| format!("line{i:02}"))
            .collect::<Vec<_>>()
            .join("\n");
        let ws = merged_sheet(&[MergeRect::new(0, 0, 2, 0)], &[(0, 0, &text)]);
        let start = Viewport {
            top: 0,
            ..vp(0, 8, 17)
        };
        let slice = derive(&ws, 3, 0, false, start, 100, 20, false, None);
        assert_eq!(slice.viewport.top, 0);
        let heights: Vec<usize> = slice.rows[..3].iter().map(|row| row.height).collect();
        assert_eq!(heights, [5, 5, 5]);

        let inner = Viewport { top: 1, ..start };
        let mid = derive(&ws, 3, 0, false, inner, 100, 20, false, None);
        assert_eq!(mid.viewport.top, 1, "原點可以落在區塊中間");
        assert_eq!(
            mid.rows[0].wrapped.as_ref().unwrap()[0],
            vec!["line06", "line07", "line08", "line09", "line10"],
            "區塊頂端在畫面外時，列帶仍自區塊頂端起算"
        );
        assert_eq!(
            scrolled_top(&ws, start, false, 3, true),
            1,
            "滾輪步進沿用同一份顯示列高"
        );
    }

    #[test]
    fn single_row_merges_keep_the_single_row_wrap_rule() {
        // A1:B1 的合併寬 24；34 字 W 開折成兩行，錨點列自己長高，區塊不參與。
        let ws = merged_sheet(
            &[MergeRect::new(0, 0, 0, 1)],
            &[(0, 0, "0123456789ABCDEFGHIJKLMNOPQRSTUV")],
        );
        let slice = derive(&ws, 0, 0, true, Viewport::default(), 100, 20, true, None);
        assert_eq!(slice.rows[0].height, 2, "單列合併仍由錨點列長高");
        let wrapped = slice.rows[0].wrapped.as_ref().unwrap();
        assert_eq!(wrapped[0], vec!["0123456789AB", "OPQRSTUV"]);
        assert_eq!(wrapped[1], vec!["CDEFGHIJKLMN", ""]);
        assert_eq!(slice.rows[1].height, 1);
    }

    #[test]
    fn wrap_off_single_line_anchor_keeps_the_spill_path() {
        // 單行錨點 + W 關：區塊不參與，覆蓋列仍是非內容驅動的存量列高。
        let ws = merged_sheet(&[MergeRect::new(0, 0, 2, 1)], &[(0, 0, "tall")]);
        let slice = derive(&ws, 0, 0, true, Viewport::default(), 100, 20, false, None);
        assert_eq!(
            slice.rows[..3]
                .iter()
                .map(|row| (row.height, row.wrapped.is_some()))
                .collect::<Vec<_>>(),
            [(1, false), (1, false), (1, false)],
            "W 關的單行錨點維持溢出顯示"
        );
        assert_eq!(
            row_height(&ws, slice.viewport, 1, false, None),
            RowHeight::Stored(1)
        );
    }

    #[test]
    fn block_participation_follows_the_visible_column_window() {
        // A1:B3 錨點 "a\nb\nc"、W 關：區塊在可見欄窗口內時各列拿自己的列帶
        // （[1, 1, 1]，第三列帶 = "c"）。水平捲到 B 欄之外後區塊不與窗口
        // 相交，不再參與量測：三列回到存量列高、不再是內容驅動列；捲回來又
        // 恢復分配。這與「量測只看可見欄」的既有規則一致（ADR-0039 §9）。
        let ws = merged_sheet(&[MergeRect::new(0, 0, 2, 1)], &[(0, 0, "a\nb\nc")]);
        let scrolled_off = Viewport {
            top: 0,
            left: 2,
            ..vp(2, 8, 17)
        };
        let hidden = derive(&ws, 0, 2, false, scrolled_off, 100, 20, false, None);
        assert_eq!(hidden.viewport.left, 2);
        assert_eq!(
            hidden.rows[..3]
                .iter()
                .map(|row| (row.height, row.wrapped.is_some()))
                .collect::<Vec<_>>(),
            [(1, false), (1, false), (1, false)],
            "區塊離開可見欄窗口後不再驅動覆蓋列"
        );
        assert_eq!(
            row_height(&ws, hidden.viewport, 1, false, None),
            RowHeight::Stored(1),
            "覆蓋列回到存量列高"
        );

        let visible = derive(&ws, 0, 0, false, Viewport::default(), 100, 20, false, None);
        assert_eq!(
            visible.rows[..3]
                .iter()
                .map(|row| row.height)
                .collect::<Vec<_>>(),
            [1, 1, 1],
            "捲回可見欄窗口後列帶分配恢復"
        );
        let covered = visible.rows[1]
            .wrapped
            .as_ref()
            .expect("the covered row is content-driven again");
        assert_eq!(covered[0], vec!["b"], "第一覆蓋列恢復自己的列帶");
        let last = visible.rows[2]
            .wrapped
            .as_ref()
            .expect("the last covered row is content-driven again");
        assert_eq!(last[0], vec!["c"], "最後一列也恢復自己的列帶");
        assert_eq!(
            row_height(&ws, visible.viewport, 1, false, None),
            RowHeight::Display(1),
            "覆蓋列再次成為內容驅動列"
        );
    }

    #[test]
    fn empty_multi_row_anchor_does_not_grow() {
        // 空錨點的 A1:B3、W 開：L = 1、B = 3 → 不長高；各列區塊欄都是空帶。
        let ws = merged_sheet(&[MergeRect::new(0, 0, 2, 1)], &[]);
        let slice = derive(&ws, 0, 0, true, Viewport::default(), 100, 20, true, None);
        assert_eq!(
            slice.rows[..3]
                .iter()
                .map(|row| row.height)
                .collect::<Vec<_>>(),
            [1, 1, 1]
        );
        let wrapped = |offset: usize| slice.rows[offset].wrapped.as_ref().unwrap();
        assert_eq!(wrapped(0)[0], vec![""], "錨點列帶只有一行空字串");
        assert!(wrapped(1)[0].is_empty(), "第一覆蓋列是空帶");
        assert!(wrapped(2)[0].is_empty(), "第二覆蓋列是空帶");
    }

    // ---- 編輯多列合併錨點時暫停跨列（#180） ----

    #[test]
    fn editing_an_anchor_pauses_block_growth_but_covered_rows_keep_ordinary_rules() {
        // A1:A3、錨點 34 字（合併寬 12）、W 開：穩定狀態三列各拿一條列帶。
        // 編輯錨點時區塊不參與（不成長、不切帶），覆蓋列落回普通的單列量測：
        // W 開是內容驅動（空列一顯示行），W 關且無格內換行是存量列高。
        let text = "0123456789ABCDEFGHIJKLMNOPQRSTUV";
        let mut ws = merged_sheet(&[MergeRect::new(0, 0, 2, 0)], &[(0, 0, text)]);
        ws.set_row_height(1, 2).unwrap();
        ws.set_row_height(2, 3).unwrap();
        let edit = EditRow {
            col: 0,
            lines: vec![text.to_string()],
        };

        // W 開：錨點列取緩衝硬行數，覆蓋列是普通的內容驅動列（不是存量）。
        let slice = derive(
            &ws,
            0,
            0,
            true,
            Viewport::default(),
            100,
            20,
            true,
            Some(&edit),
        );
        assert_eq!(slice.rows[0].height, 1, "錨點列只看緩衝硬行數");
        assert!(
            slice.rows[0].wrapped.is_some(),
            "錨點列仍是內容驅動的編輯列"
        );
        assert_eq!(slice.rows[1].height, 1, "W 開：覆蓋列走普通的折行量測");
        assert_eq!(slice.rows[2].height, 1);
        let covered = slice.rows[1]
            .wrapped
            .as_ref()
            .expect("W 開的覆蓋列仍是內容驅動列");
        assert_eq!(covered[0], vec![""], "區塊欄沒有錨點文字的列帶切片");

        // W 關且無格內換行：覆蓋列回到存量列高、非內容驅動。
        let off = derive(
            &ws,
            0,
            0,
            true,
            Viewport::default(),
            100,
            20,
            false,
            Some(&edit),
        );
        assert_eq!(off.rows[1].height, 2, "W 關：覆蓋列是存量列高");
        assert_eq!(off.rows[2].height, 3);
        assert!(
            off.rows[1].wrapped.is_none() && off.rows[2].wrapped.is_none(),
            "W 關的覆蓋列不是內容驅動列"
        );

        // 取消編輯（edit = None）立刻恢復跨列分配。
        let restored = derive(&ws, 0, 0, true, Viewport::default(), 100, 20, true, None);
        assert_eq!(
            restored.rows[..3]
                .iter()
                .map(|row| row.height)
                .collect::<Vec<_>>(),
            [1, 1, 1],
            "取消後跨列分配恢復"
        );
        assert_eq!(
            restored.rows[1]
                .wrapped
                .as_ref()
                .map(|per_col| per_col[0].clone()),
            Some(vec!["CDEFGHIJKLMN".to_string()])
        );
    }

    #[test]
    fn a_hundred_thousand_row_merge_is_not_scanned_per_row() {
        // 面積上限內的 10 萬列單欄合併：列數超過可見行數 → 永不長高，B 不必
        // 累加；空錨點 L = 1，列帶在第一次累加就判定為空。區塊頂端遠在畫面
        // 外時切片仍正確。
        let ws = merged_sheet(&[MergeRect::new(0, 0, 99_999, 0)], &[]);
        let far = Viewport {
            top: 50_000,
            ..vp(0, 8, 17)
        };
        let slice = derive(&ws, 50_000, 0, false, far, 100, 20, true, None);
        assert_eq!(slice.viewport.top, 50_000);
        assert!(slice.rows.iter().all(|row| row.height == 1));
        let covered = slice.rows[0]
            .wrapped
            .as_ref()
            .expect("a covered block row is content-driven");
        assert!(covered[0].is_empty(), "區塊頂端遠在畫面外：本列是空帶");
        assert_eq!(
            row_height(&ws, far, 50_000, true, None),
            RowHeight::Display(1)
        );
    }

    #[test]
    fn a_long_anchor_over_a_huge_block_stops_the_band_walk_at_the_line_count() {
        // 10 萬列的 A1:A100000 單欄合併、錨點 45 個硬行、W 關：區塊列數超過
        // 可見行數 → 永不成長（一次畫面仍是 17 列、每列 1 行）。列帶起點自
        // 區塊頂端累加，但走到 L = 45 行就停：原點深入區塊時（第 41 列仍有
        // 文字、第 46 列起是空帶）只走 40 步、更深的原點走 45 步，不隨 10 萬
        // 列成長。
        let text = (0..45)
            .map(|i| format!("line{i:02}"))
            .collect::<Vec<_>>()
            .join("\n");
        let ws = merged_sheet(&[MergeRect::new(0, 0, 99_999, 0)], &[(0, 0, &text)]);
        let lines = visible_lines(20);
        assert_eq!(lines, 17);

        let inner = Viewport {
            top: 40,
            ..vp(0, 8, lines)
        };
        let slice = derive(&ws, 40, 0, false, inner, 100, 20, false, None);
        assert_eq!(slice.viewport.top, 40);
        assert_eq!(slice.rows.len(), lines, "一次畫面仍是可見列數");
        assert!(
            slice.rows.iter().all(|row| row.height == 1),
            "列數超過可見行數的區塊不成長"
        );
        assert_eq!(
            slice.rows[0].wrapped.as_ref().expect("block row")[0],
            vec!["line40"],
            "深入區塊的第 41 列拿到自己的列帶"
        );
        assert_eq!(
            slice.rows[4].wrapped.as_ref().expect("block row")[0],
            vec!["line44"],
            "錨點的最後一行落在第 45 列"
        );
        assert!(
            slice.rows[5].wrapped.as_ref().expect("block row")[0].is_empty(),
            "文字行數用完後的列是空帶"
        );

        let far = Viewport {
            top: 50_000,
            ..vp(0, 8, lines)
        };
        let deep = derive(&ws, 50_000, 0, false, far, 100, 20, false, None);
        assert_eq!(deep.viewport.top, 50_000);
        assert!(deep.rows.iter().all(|row| row.height == 1));
        assert!(
            deep.rows
                .iter()
                .all(|row| row.wrapped.as_ref().expect("block row")[0].is_empty()),
            "更深的原點仍正確落在空帶，且不掃描整個區塊列數"
        );
        assert_eq!(
            row_height(&ws, deep.viewport, 50_000, false, None),
            RowHeight::Display(1),
            "單列查詢與切片共用同一份列高"
        );
    }

    // ---- 列量測紀錄：每列每會話只折一次（#193） ----

    #[test]
    fn every_row_wraps_once_per_session_even_with_blocks() {
        // 10 行預算、W 開：A1:A3 與 B2:B4 共用第 2、3 列，兩塊都落在 0..9
        // 內；錨點列另有一條會折行的長鄰欄文字。查詢序列照 derive：先只掃列高
        // （origin_height_aware），再逐列 take_layout（切片）。每列的逐欄折行
        // 在一個會話內都只該發生一次。
        use crate::model::Cell;

        let mut ws = merged_sheet(
            &[MergeRect::new(0, 0, 2, 0), MergeRect::new(1, 1, 3, 1)],
            &[(0, 0, &"A".repeat(56)), (1, 1, &"B".repeat(56))],
        );
        ws.set(0, 1, Cell::from_input("0123456789ABCDEFGHIJKLMNOPQRSTUV"))
            .unwrap();

        let session = MeasurementSession::from_viewport(&ws, vp(0, 8, 10), true, None);
        for row in 0..10 {
            session.row_height(row);
        }
        for row in 0..10 {
            session.take_layout(row);
        }
        assert_eq!(session.wrap_count(), 10, "每列的逐欄折行只算一次");
        assert_eq!(session.rows.borrow().len(), 10, "一列一份紀錄");

        session.row_height(2);
        assert_eq!(
            session.wrap_count(),
            10,
            "紀錄活過 take_layout，回頭讀列高不再折行"
        );
    }

    #[test]
    fn derive_slices_and_hits_at_xfd1048576() {
        use crate::model::{Cell, col_name};

        let mut ws = Worksheet::new("S");
        ws.set(MAX_ROWS - 1, MAX_COLS - 1, Cell::from_input("corner"))
            .unwrap();
        let grid = Rect::new(0, 0, 80, 20);
        let slice = derive(
            &ws,
            MAX_ROWS - 1,
            MAX_COLS - 1,
            true,
            Viewport::default(),
            grid.width,
            grid.height,
            false,
            None,
        );
        let vp = slice.viewport;
        // 切片：XFD 是最後可見欄、最後可見列是 1,048,576，不越界。
        assert_eq!(vp.left + vp.cols, MAX_COLS);
        assert_eq!(col_name(vp.left), "XEZ");
        assert_eq!(col_name(vp.left + vp.cols - 1), "XFD");
        assert_eq!(vp.top + slice.rows.len(), MAX_ROWS);
        assert_eq!(slice.rows.len(), visible_lines(grid.height));
        // 命中幾何與同一份切片同源：左上資料格是 XEZ1048560，最右欄是 XFD。
        let hit = HitGeometry::from_slice(grid, &slice, &ws);
        assert_eq!(hit_test(&hit, 7, 2), Some((vp.top, vp.left)));
        assert_eq!(
            hit_test(&hit, 70, 2),
            Some((vp.top, MAX_COLS - 1)),
            "rightmost visible column must hit XFD"
        );
    }

    // ---- 編輯窗格欄軸（ADR-0062）：一份事實，折行寬在這裡扣完。 ----

    use crate::model::{Cell as ModelCell, Workbook};

    /// 測試輔助：依序設定各欄欄寬的表格。
    fn ws_of_widths(widths: &[u16]) -> Worksheet {
        let mut ws = Worksheet::new("S");
        for (col, &width) in widths.iter().enumerate() {
            ws.set_col_width(col, width).unwrap();
        }
        ws
    }

    /// 測試輔助：把一格的對齊寫進模型（`pane_columns` 讀 `CellStyle`）。
    fn aligned_cell(ws: &mut Worksheet, row: usize, col: usize, align: Align) {
        let mut cell = ModelCell::from_input("x");
        cell.style.alignment = Some(align);
        ws.set(row, col, cell).unwrap();
    }

    #[test]
    fn a_pane_without_alignment_spans_to_the_segment_right_edge() {
        let ws = ws_of_widths(&[10, 10, 10, 10, 10]);
        // 可見欄 1、2、3：游標在 2，窗格鋪到同一段的可見右緣（3 之後）。
        let pane = pane_columns(&ws, vp(1, 3, 10), (0, 2), false, false).unwrap();
        assert_eq!(pane.first, 1);
        assert_eq!(pane.widths, vec![10, 10]);
        assert_eq!(
            pane.wrap_width, 20,
            "no borrowed column, no reservation: sum of widths"
        );
        assert_eq!(pane.cell, 1..2);
        assert_eq!(pane.align, None);
    }

    #[test]
    fn a_frozen_pane_stops_at_the_divider() {
        let ws = ws_of_widths(&[10, 10, 10, 10, 10]);
        let mut viewport = vp(2, 3, 10);
        viewport.frozen_cols = 2;
        // 凍結欄 0、1 後面接可捲動欄 2、3、4；游標在 0，窗格只到分割線。
        let pane = pane_columns(&ws, viewport, (0, 0), false, false).unwrap();
        assert_eq!(pane.first, 0);
        assert_eq!(pane.widths, vec![10, 10], "frozen segment only");
        assert_eq!(pane.wrap_width, 20);
        assert_eq!(pane.cell, 0..1);
    }

    #[test]
    fn wrapping_and_range_edit_narrow_to_the_cell() {
        let ws = ws_of_widths(&[10, 10, 10, 10]);
        // W 開：右緣是該格（欄 1）的右緣，不是段的可見右緣。
        let wrapped = pane_columns(&ws, vp(0, 4, 10), (0, 1), true, false).unwrap();
        assert_eq!(wrapped.first, 1);
        assert_eq!(wrapped.widths, vec![10]);
        assert_eq!(wrapped.wrap_width, 10);
        assert_eq!(wrapped.cell, 1..2);
        // 範圍編輯的作用格走同一條路。
        let ranged = pane_columns(&ws, vp(0, 4, 10), (0, 1), false, true).unwrap();
        assert_eq!(ranged.first, 1);
        assert_eq!(ranged.widths, vec![10]);
        assert_eq!(ranged.wrap_width, 10);
        // 合併區域：右緣是整個區域的右緣（ADR-0038 §6）。
        let mut wb = Workbook::new();
        for col in 0..4 {
            wb.sheets[0].set_col_width(col, 10).unwrap();
        }
        wb.merge_selection(0, MergeRect::new(0, 0, 0, 1)).unwrap();
        let pane = pane_columns(&wb.sheets[0], vp(0, 4, 10), (0, 0), true, false).unwrap();
        assert_eq!(pane.cell, 0..2, "the merge area is the cell");
        assert_eq!(pane.first, 0);
        assert_eq!(pane.widths, vec![10, 10]);
        assert_eq!(pane.wrap_width, 20);
    }

    #[test]
    fn a_right_aligned_pane_starts_at_the_segment_left_edge() {
        // 凍結欄 0 之後是可捲動段 1、2、3：靠右的窗格從**這一段**的左緣起，
        // 不跨進凍結欄（ADR-0058 §6、ADR-0060 §10）。
        let mut ws = ws_of_widths(&[10, 10, 10, 10]);
        aligned_cell(&mut ws, 0, 2, Align::Right);
        let mut viewport = vp(1, 3, 10);
        viewport.frozen_cols = 1;
        let pane = pane_columns(&ws, viewport, (0, 2), false, false).unwrap();
        // 可見欄 0（凍結）、1、2、3；段左緣是槽位 1，格在槽位 2。
        assert_eq!(pane.first, 1);
        assert_eq!(pane.cell, 2..3);
        assert_eq!(pane.wrap_width, 20, "only the covered columns wrap");
    }

    #[test]
    fn a_right_aligned_pane_borrows_the_next_column_width() {
        let mut ws = ws_of_widths(&[10, 10, 10, 7]);
        aligned_cell(&mut ws, 0, 2, Align::Right);
        let pane = pane_columns(&ws, vp(1, 3, 10), (0, 2), false, false).unwrap();
        // 文字只排到格右緣；右鄰那一欄只畫游標，不進折行寬。
        assert_eq!(pane.widths, vec![10, 10, 7]);
        assert_eq!(pane.wrap_width, 20);
    }

    #[test]
    fn a_right_aligned_pane_without_a_neighbour_wraps_one_narrower() {
        let mut ws = ws_of_widths(&[10, 10, 10]);
        aligned_cell(&mut ws, 0, 2, Align::Right);
        // 格已貼齊段的最右欄：借不到鄰欄，折行寬讓出一欄給游標。
        let pane = pane_columns(&ws, vp(0, 3, 10), (0, 2), false, false).unwrap();
        assert_eq!(pane.first, 0);
        assert_eq!(pane.widths, vec![10, 10, 10], "no extra caret column");
        assert_eq!(pane.wrap_width, 29, "one column reserved for the caret");
    }

    #[test]
    fn a_centred_pane_narrows_to_the_cell() {
        let mut ws = ws_of_widths(&[10, 10, 10, 10]);
        aligned_cell(&mut ws, 0, 1, Align::Center);
        let pane = pane_columns(&ws, vp(0, 4, 10), (0, 1), false, false).unwrap();
        assert_eq!(pane.first, 1);
        assert_eq!(pane.cell, 1..2);
        assert_eq!(pane.widths, vec![10, 10], "the cell plus its caret column");
        assert_eq!(pane.wrap_width, 10);
    }

    #[test]
    fn a_cursor_outside_the_visible_columns_answers_none() {
        let ws = ws_of_widths(&[10, 10, 10]);
        // 可見欄 2、3；游標欄 0 不在其中（防禦：`app` 保證跟隨）。
        assert!(pane_columns(&ws, vp(2, 2, 10), (0, 0), false, false).is_none());
    }
}
