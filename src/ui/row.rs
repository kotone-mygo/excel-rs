//! 一列在畫面上要顯示的文字：離屏前綴、溢出切片、折行截斷（ADR-0030）。
//!
//! `ui::draw` 每幀建一次 [`RowDisplay`]，逐列取回每個可見欄（凍結欄 + 可捲動
//! 欄）的最終文字；`draw` 只留樣式、表格與模式覆蓋（窗格覆蓋、範圍編輯
//! 預覽），並在兩段之間插入分割線欄。視窗、欄寬預算、可見行預算、顯示列高與
//! 折行文字仍由 [`crate::ui::viewport::derive`] 每幀推導（ADR-0011），本模組只
//! 做「取切片、截斷、串接」，不重算折行、不動 model。
//!
//! 依賴方向：`ui::row` 只依 `model`、共用 `text` 與 `ui::viewport` 的切片
//! 型別，不依 `app`。編輯中的窗格（ADR-0058）在 `ui::draw` 逐列覆蓋，本模組
//! 不認識編輯器。

use std::ops::Range;

use crate::model::{DEFAULT_COL_WIDTH, MAX_COLS, MergeRect, Worksheet};
use crate::text::{display_width, split_at_display_width};

use super::cell_text;
use super::viewport::{Slice, painted_end};

/// 一欄最終要顯示的內容（ADR-0059）。
///
/// `borrowed_from` 是借來的文字所屬來源欄的**絕對欄號**；本格自己的文字是
/// `None`。折行與範圍編輯覆蓋不借欄，因此一律 `None`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowCell {
    /// 這一欄要畫的文字。
    pub text: String,
    /// 借欄續格的來源欄（絕對欄號）；本格自己的文字為 `None`。
    pub borrowed_from: Option<usize>,
}

impl RowCell {
    /// 本格自己的文字（不是借來的）。
    fn own(text: String) -> RowCell {
        RowCell {
            text,
            borrowed_from: None,
        }
    }
}

/// 當幀的列顯示推導器：每幀建一次，逐列取文字。
///
/// 每幀只推導一次的輸入都在 [`RowDisplay::new`] 結算：可見欄範圍
/// （[`RowDisplay::cols`]）與溢出掃描的左下界（#118）。
pub struct RowDisplay<'a> {
    /// 作用中工作表。
    sheet: &'a Worksheet,
    /// 當幀切片（視窗原點、可見列與折行文字）。
    slice: &'a Slice,
    /// 格游標（列、欄）。
    cursor: (usize, usize),
    /// 游標格是否正在編輯（Insert）：編輯格的字由窗格畫，自己不參與逐欄組字。
    editing: bool,
    /// Visual 選取矩形（上、左、下、右；含作用格），`None` 表示沒有選取。
    selection: Option<(usize, usize, usize, usize)>,
    /// 實際繪製的凍結欄範圍（`0..frozen_cols`；無凍結或尾端被裁時可空）。
    frozen_cols: Range<usize>,
    /// 可捲動段前綴的硬邊界（設定的凍結欄數）。
    ///
    /// 終端太窄時凍結段可能只畫得出一部分；前綴仍不得掃進**設定的**凍結欄
    /// （即使它們沒被畫出來），否則被裁掉的凍結格文字會漏進可捲動段（#198）。
    frozen_floor: usize,
    /// 當幀可捲動欄範圍（`left..min(left + cols, MAX_COLS)`）。
    cols: Range<usize>,
    /// 使用範圍左緣（只在原點不在最左時求值；#118）。
    used_left: Option<usize>,
}

impl<'a> RowDisplay<'a> {
    /// 由當幀切片與作用中事實建推導器。
    ///
    pub fn new(
        sheet: &'a Worksheet,
        slice: &'a Slice,
        cursor: (usize, usize),
        editing: bool,
        selection: Option<(usize, usize, usize, usize)>,
    ) -> RowDisplay<'a> {
        let left = slice.viewport.left;
        let frozen_cols = 0..slice.viewport.frozen_cols.min(MAX_COLS);
        let frozen_floor = sheet.frozen().cols().min(MAX_COLS);
        let cols = left..painted_end(left, slice.viewport.cols);
        // #118：使用範圍左緣每幀只求一次（O(已用格)），且原點在最左時不需要。
        let used_left = if left > 0 {
            sheet.used_range().map(|(_, used_left, _, _)| used_left)
        } else {
            None
        };
        RowDisplay {
            sheet,
            slice,
            cursor,
            editing,
            selection,
            frozen_cols,
            frozen_floor,
            cols,
            used_left,
        }
    }

    /// 凍結欄範圍（左含、右不含）；與 [`Self::cols`] 串接後才能組出表頭、
    /// 表格欄寬與列文字。
    pub fn frozen_cols(&self) -> Range<usize> {
        self.frozen_cols.clone()
    }

    /// 當幀可捲動欄範圍（左含、右不含）；與 [`Self::frozen_cols`] 串接後才能
    /// 組出表頭、表格欄寬與列文字。
    pub fn cols(&self) -> Range<usize> {
        self.cols.clone()
    }

    /// 切片中第 `offset` 個可捲動列（自 `viewport.top` 起算）要顯示的內容。
    ///
    /// 長度與順序對齊「凍結欄 + 可捲動欄」的串接；呼叫端在兩段之間插入分割
    /// 線格。折行列取前 `height` 行、以 `\n` 串接；非折行列走離屏前綴＋溢出
    /// 顯示。編輯中的窗格覆蓋由呼叫端逐列處理（ADR-0058），本模組照常組字。
    /// 借欄續格帶來源欄（ADR-0059），呼叫端據此取字色。
    pub fn row(&self, offset: usize) -> Vec<RowCell> {
        let layout = &self.slice.rows[offset];
        let row = self.slice.viewport.top + offset;
        self.texts(row, layout)
    }

    /// 凍結列（列 `offset`，自列 0 起）要顯示的內容，格式同 [`Self::row`]。
    pub fn frozen_row(&self, offset: usize) -> Vec<RowCell> {
        let layout = &self.slice.frozen[offset];
        self.texts(offset, layout)
    }

    /// 一列的最終內容（凍結欄在前、可捲動欄在後；不含分割線格）。
    fn texts(&self, row: usize, layout: &crate::ui::viewport::RowLayout) -> Vec<RowCell> {
        if let Some(per_col) = &layout.wrapped {
            debug_assert_eq!(
                per_col.len(),
                self.frozen_cols.len() + self.cols.len(),
                "wrapped row must carry one slice per visible column"
            );
            let height = layout.height;
            return per_col
                .iter()
                .map(|lines| {
                    let take = height.min(lines.len());
                    if take == 0 {
                        RowCell::own(String::new())
                    } else {
                        // 超長硬截斷無省略號：只取前 height 行。
                        RowCell::own(lines[..take].join("\n"))
                    }
                })
                .collect();
        }

        let merges: Vec<MergeRect> = self.sheet.merges_in_row(row).collect();
        let mut texts = self.spill_texts(row, &merges, Vec::new(), self.frozen_cols.clone());
        // 可捲動段的前綴只往左掃到凍結欄之後，不借用凍結格（ADR-0046 §5）。
        let prefix = self.prefix(row, &merges);
        texts.extend(self.spill_texts(row, &merges, prefix, self.cols.clone()));
        texts
    }

    /// 一段可見欄的溢出內容：離屏前綴 + 該段可見欄，逐段各自計算、互不借用。
    ///
    /// `prefix` 是該段左側的離屏來源（左到右）；凍結段沒有前綴，其右緣因此
    /// 自然截斷。一般格與合併區域的溢出阻擋規則沿用 [`spill_row_display`]；
    /// 借欄續格的來源欄一併帶回（ADR-0059）。
    fn spill_texts(
        &self,
        row: usize,
        merges: &[MergeRect],
        prefix: Vec<(String, u16, bool)>,
        cols: Range<usize>,
    ) -> Vec<RowCell> {
        if cols.is_empty() {
            return Vec::new();
        }
        let prefix_len = prefix.len();
        let mut texts = Vec::with_capacity(prefix_len + cols.len());
        let mut widths = Vec::with_capacity(prefix_len + cols.len());
        let mut actives = Vec::with_capacity(prefix_len + cols.len());
        for (text, width, active) in prefix {
            texts.push(text);
            widths.push(width);
            actives.push(active);
        }
        for col in cols.clone() {
            let text = self.display_text(row, col);
            debug_assert!(
                !text.contains('\n'),
                "non-wrapped row text must not contain a hard break"
            );
            texts.push(text);
            widths.push(self.sheet.col_width(col));
            actives.push(self.is_active(row, col));
        }
        // 前綴 + 可見欄的合併歸屬（錨點欄；一般格為 None），供溢出阻擋。
        let first_col = cols.start - prefix_len;
        let members: Vec<Option<usize>> = (first_col..cols.end)
            .map(|col| MergeRect::covering(merges, row, col).map(|merge| merge.left))
            .collect();
        // 四份輸入等長；長度不一致是模組 bug，不是可容忍的呼叫端錯誤。
        debug_assert_eq!(texts.len(), widths.len(), "text/width arrays must align");
        debug_assert_eq!(texts.len(), actives.len(), "text/active arrays must align");
        debug_assert_eq!(texts.len(), members.len(), "text/region arrays must align");
        // 前綴只是溢出的前置段，不屬於可見欄輸出。
        spill_row_display(&texts, &widths, &actives, &members, first_col).split_off(prefix_len)
    }

    /// 本列某格的顯示來源：模型的顯示文字。
    ///
    /// 編輯中的游標格回空字串：它的字由窗格（ADR-0058）逐列畫，若照模型原文
    /// 組字，超出窗格範圍的續段（尤其是文字沒碰到的右鄰）會露出已確認的內容。
    fn display_text(&self, row: usize, col: usize) -> String {
        if self.editing && (row, col) == self.cursor {
            return String::new();
        }
        cell_text(&self.sheet.get(row, col))
    }

    /// 來源欄在視窗左側外時的離屏前綴（#47、ADR-0008）。
    ///
    /// 從左緣往左找最近的非空顯示格（或作用中格）：非空格成為候選、空且非
    /// 作用中的欄併入前綴，空的作用中格則阻擋溢出。離屏硬換行（`\n`）不借
    /// 欄：本列不因離屏內容進入折行，前綴整個丟棄。回傳順序為左到右。
    fn prefix(&self, row: usize, merges: &[MergeRect]) -> Vec<(String, u16, bool)> {
        let left = self.slice.viewport.left;
        // 凍結欄是硬邊界：可捲動段的前綴不往左掃進凍結段（含被裁掉的
        // 凍結欄，#198）。
        let floor = self.frozen_floor;
        if left <= floor {
            return Vec::new();
        }
        let mut prefix = Vec::new();
        let mut found = false;
        // #118：起點以使用範圍與作用中欄為界，不隨遠端欄號走到第 0 欄；
        // 兩者都不在原點左側時 `start == left`，迴圈不做任何事。
        let scan_start = self.scan_start(row).max(floor);
        for col in (scan_start..left.min(MAX_COLS)).rev() {
            let text = self.display_text(row, col);
            let active = self.is_active(row, col);
            // 合併區域：錨點可能是來源；覆蓋格只是同一區域的前綴段；空錨點
            // 是結構格，即使沒有文字也阻擋外來溢出（D3）。
            if let Some(merge) = MergeRect::covering(merges, row, col) {
                if merge.left == col {
                    if text.is_empty() || text.contains('\n') {
                        break;
                    }
                    prefix.push((text, self.sheet.col_width(col), active));
                    found = true;
                    break;
                }
                prefix.push((text, self.sheet.col_width(col), active));
                continue;
            }
            if !text.is_empty() {
                if text.contains('\n') {
                    // 離屏硬換行不借欄；本列不進入折行（僅可見欄判定）。
                    break;
                }
                prefix.push((text, self.sheet.col_width(col), active));
                found = true;
                break;
            }
            if active {
                // 空顯示的作用中候選會阻擋溢出，不組成前綴。
                break;
            }
            prefix.push((text, self.sheet.col_width(col), active));
        }
        if found {
            // 掃描方向是右到左；溢出演算法需要左到右的前綴。
            prefix.reverse();
            prefix
        } else {
            Vec::new()
        }
    }

    /// 本列的離屏掃描左下界（#118）：使用範圍、游標與選取都已在建構時結算。
    ///
    /// 純函式 [`spill_scan_start`] 仍收顯式界線，讓它的單元測試能餵合成值；
    /// 呼叫端只透過這個方法，不再把五個欄位攤成參數。
    fn scan_start(&self, row: usize) -> usize {
        spill_scan_start(
            self.used_left,
            self.slice.viewport.left,
            row,
            self.cursor.0,
            self.cursor.1,
            self.selection,
        )
    }

    /// 本列某格是否作用中：游標或選取；編輯中必為游標格，故不需另列條件。
    fn is_active(&self, row: usize, col: usize) -> bool {
        (row, col) == self.cursor || self.in_selection(row, col)
    }

    /// 是否落在 Visual 選取矩形內（含邊界）。
    fn in_selection(&self, row: usize, col: usize) -> bool {
        match self.selection {
            Some((top, left, bottom, right)) => {
                row >= top && row <= bottom && col >= left && col <= right
            }
            None => false,
        }
    }
}

/// 溢出顯示列計算（ADR-0003、ADR-0038 §6、ADR-0059）。
///
/// - `texts` 為本列可視欄的顯示文字，`widths` 為對應欄寬，
///   `active` 為該格是否覆蓋溢出（游標／選取／編輯中），`region` 為該欄
///   所屬合併區域的錨點欄（一般格為 `None`）；四者等長。`first_col` 是
///   第一個 slot 的絕對欄號，借欄續格的 `borrowed_from` 由它換算。
/// - 右空（顯示空且非 `active`）則借欄延續，遇阻擋格或視窗右緣硬截斷；CJK
///   不切半。合併錨點的溢出目標若在同一區域，`active` 不阻擋：整個區域是
///   一個繪製單位（`ui::draw` 的整區著色），選取／游標樣式不能把錨點文字
///   提前裁在區域左欄。
/// - 合併區域是結構邊界：一般格的溢出一律不得進入（左緣阻擋），錨點自己的
///   文字只能流進同一區域的覆蓋格，並在區域右緣裁剪（D3）。
/// - 承接格帶回來源欄（`RowCell::borrowed_from`），供 `ui::draw` 取來源字色；
///   錨點流進自己覆蓋格時來源欄是錨點欄。
fn spill_row_display(
    texts: &[String],
    widths: &[u16],
    active: &[bool],
    region: &[Option<usize>],
    first_col: usize,
) -> Vec<RowCell> {
    let n = texts.len();
    let mut out = vec![RowCell::own(String::new()); n];
    let mut spill: Option<Spill> = None;
    for (i, slot) in out.iter_mut().enumerate() {
        let w = widths.get(i).copied().unwrap_or(DEFAULT_COL_WIDTH) as usize;
        let is_active = active.get(i).copied().unwrap_or(false);
        let own_empty = texts.get(i).map(|s| s.is_empty()).unwrap_or(true);
        if let Some(mut current) = spill.take() {
            // 承接上游溢出：空，而且目標與來源同屬一個合併歸屬（一般格只能
            // 進一般格，錨點只能進自己的覆蓋格）。一般格維持 active 阻擋；
            // 錨點自己的覆蓋格不因 active 阻擋（見函式文件）。被阻擋時這
            // 一段溢出到此結束，落到下面的自有文字處理。
            let target_region = region.get(i).copied().flatten();
            let same_region = current.owner == target_region;
            let region_owns_target = same_merged_region(current.owner, target_region);
            if own_empty && same_region && (!is_active || region_owns_target) {
                let (head, tail) = split_at_display_width(&current.text, w);
                *slot = RowCell {
                    text: head,
                    borrowed_from: Some(current.source),
                };
                current.text = tail;
                if !current.text.is_empty() {
                    spill = Some(current);
                }
                continue;
            }
        }
        let own = texts.get(i).cloned().unwrap_or_default();
        if display_width(&own) <= w {
            *slot = RowCell::own(own);
            continue;
        }
        // 超寬：下一欄可承接才溢出，否則硬截斷。錨點自己的覆蓋格即使
        // active 仍可承接；一般格的承接格維持 active 阻擋。
        let own_region = region.get(i).copied().flatten();
        let next_region = region.get(i + 1).copied().flatten();
        let region_owns_next = same_merged_region(own_region, next_region);
        let same_region = own_region == next_region;
        let next_spillable = i + 1 < n
            && texts.get(i + 1).map(|s| s.is_empty()).unwrap_or(false)
            && same_region
            && (region_owns_next || !active.get(i + 1).copied().unwrap_or(false));
        let (head, tail) = split_at_display_width(&own, w);
        *slot = RowCell::own(head);
        if next_spillable && !tail.is_empty() {
            spill = Some(Spill {
                text: tail,
                owner: own_region,
                source: first_col + i,
            });
        }
    }
    out
}

/// 正在進行的一段溢出（ADR-0003、ADR-0059）：剩下的文字與它的來源。
struct Spill {
    /// 還沒畫出去的文字。
    text: String,
    /// 來源的合併歸屬：一般格 `None`，合併錨點 `Some(錨點欄)`。
    owner: Option<usize>,
    /// 來源欄（絕對欄號）：承接格用它找字色。
    source: usize,
}

/// 目標欄是否屬來源的同一合併區域（兩者都是 `Some` 且錨點欄相同）。
///
/// 同區的覆蓋格是區域的一部分，`active` 只影響樣式、不影響錨點文字能否
/// 流入；一般格（`None`）與跨區組合都不算。
fn same_merged_region(owner: Option<usize>, target: Option<usize>) -> bool {
    matches!((owner, target), (Some(anchor), Some(member)) if anchor == member)
}

/// 離屏溢出前綴掃描的左下界（含）：`left` 左側仍可能需要檢視的最左欄。
///
/// 掃描只需要看可能有顯示文字的欄與作用中欄：使用範圍由稀疏格推導，左緣
/// 之下沒有內容；游標與 Visual 選取是唯一可能落在使用範圍外的作用中欄
/// （ADR-0008 的阻擋規則），所以左下界取三者的最小值。三者都不在 `left`
/// 左側時回傳 `left`，呼叫端不必掃描——成本隨內容，不隨位址空間寬度
/// （ADR-0024 的效能契約）。凍結欄數由呼叫端另行夾取（[`RowDisplay::prefix`]）：
/// 本函式只回答內容與作用中的下界。
///
/// `used_left` 是 [`RowDisplay::new`] 每幀推導一次的使用範圍左緣（空表
/// `None`）。本函式不接收工作表，因此不會逐列重掃已用格。殘餘成本誠實揭露：
/// 下界就是使用範圍左緣，若使用範圍從 A 欄起（`used_left == Some(0)`），該列
/// 的離屏掃描仍會從原點走到 `left`；上界由內容推導，不是位址空間寬度。
fn spill_scan_start(
    used_left: Option<usize>,
    left: usize,
    row: usize,
    cursor_row: usize,
    cursor_col: usize,
    selection: Option<(usize, usize, usize, usize)>,
) -> usize {
    let used_left = used_left.unwrap_or(usize::MAX);
    let cursor_floor = if row == cursor_row {
        cursor_col
    } else {
        usize::MAX
    };
    let selection_floor = match selection {
        Some((top, sel_left, bottom, _)) if row >= top && row <= bottom => sel_left,
        _ => usize::MAX,
    };
    left.min(used_left).min(cursor_floor).min(selection_floor)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Cell, MAX_COLS, MAX_ROWS};
    use crate::ui::viewport::{RowLayout, Viewport};

    /// 單列、非折行的切片（高度 1、無折行文字）。
    fn flat(top: usize, left: usize, cols: usize, rows: usize) -> Slice {
        flat_frozen(top, left, cols, 0, rows)
    }

    /// 單列、非折行的凍結切片（`frozen_cols` 個凍結欄 + `cols` 個可捲動欄）。
    fn flat_frozen(top: usize, left: usize, cols: usize, frozen_cols: usize, rows: usize) -> Slice {
        Slice {
            viewport: Viewport {
                top,
                left,
                lines: rows,
                cols,
                frozen_rows: 0,
                frozen_line_budget: 0,
                frozen_cols,
            },
            frozen: Vec::new(),
            rows: (0..rows)
                .map(|_| RowLayout {
                    height: 1,
                    wrapped: None,
                })
                .collect(),
        }
    }

    /// 每幀算一次的使用範圍左緣（空表 `None`）；測試以同一份事實餵 helper。
    fn used_left(ws: &Worksheet) -> Option<usize> {
        ws.used_range().map(|(_, left, _, _)| left)
    }

    /// 只取文字：文字斷言維持 `Vec<String>` 的形狀，來源欄另以欄位斷言
    /// （ADR-0059）。
    fn text_only(cells: Vec<RowCell>) -> Vec<String> {
        cells.into_iter().map(|cell| cell.text).collect()
    }

    #[test]
    fn prefix_middle_slice_uses_absolute_positions() {
        let mut ws = Worksheet::new("S");
        ws.set(
            0,
            0,
            Cell::from_input("0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ"),
        )
        .unwrap();
        // 來源 A 欄在左緣外、B 欄空；可見從 C 起，C 應是絕對位置的中間切片。
        let slice = flat(0, 2, 4, 1);
        let out = text_only(RowDisplay::new(&ws, &slice, (5, 0), false, None).row(0));
        assert_eq!(
            out,
            vec![
                "OPQRSTUVWXYZ".to_string(),
                String::new(),
                String::new(),
                String::new()
            ]
        );
    }

    #[test]
    fn spill_borrowed_cells_name_their_source_column() {
        // A1 超寬 36 字母、欄寬 12：B、C 都承接 A1，來源欄都是絕對的 0
        // （ADR-0059）；A 自己的 slice 不是借來的。
        let mut ws = Worksheet::new("S");
        ws.set(
            0,
            0,
            Cell::from_input("0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ"),
        )
        .unwrap();
        let slice = flat(0, 0, 3, 1);
        let cells = RowDisplay::new(&ws, &slice, (2, 0), false, None).row(0);
        assert_eq!(
            text_only(cells.clone()),
            vec!["0123456789AB", "CDEFGHIJKLMN", "OPQRSTUVWXYZ"]
        );
        assert_eq!(cells[0].borrowed_from, None, "the head is A's own text");
        assert_eq!(cells[1].borrowed_from, Some(0), "B continues A");
        assert_eq!(cells[2].borrowed_from, Some(0), "C continues A too");
    }

    #[test]
    fn a_middle_column_is_reported_as_its_own_source() {
        // B1 超寬、A1 空白：C 承接 B 的續段，來源欄是 1（不是第一欄）。
        let mut ws = Worksheet::new("S");
        ws.set(
            0,
            1,
            Cell::from_input("0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ"),
        )
        .unwrap();
        let slice = flat(0, 0, 3, 1);
        let cells = RowDisplay::new(&ws, &slice, (9, 0), false, None).row(0);
        assert_eq!(cells[1].borrowed_from, None, "B is the source");
        assert_eq!(cells[2].borrowed_from, Some(1), "C continues B");
    }

    #[test]
    fn off_screen_prefix_names_the_absolute_source_column() {
        // A 捲出左緣（原點 C）：C 的續段仍是 A 的，來源欄是絕對的 0，不是
        // 可見段的第一個 slot。
        let mut ws = Worksheet::new("S");
        ws.set(
            0,
            0,
            Cell::from_input("0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ"),
        )
        .unwrap();
        let slice = flat(0, 2, 3, 1);
        let cells = RowDisplay::new(&ws, &slice, (9, 0), false, None).row(0);
        assert_eq!(cells[0].text, "OPQRSTUVWXYZ");
        assert_eq!(
            cells[0].borrowed_from,
            Some(0),
            "the off-screen source is column A"
        );
    }

    #[test]
    fn merged_anchor_spill_names_the_anchor_column() {
        // A1:B1 合併：錨點 A 的文字流進覆蓋格 B，來源欄是錨點欄 0；區域
        // 右緣之後的 C 不承接（ADR-0038 §6）。
        let mut ws = Worksheet::new("S");
        ws.set(
            0,
            0,
            Cell::from_input("0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ"),
        )
        .unwrap();
        ws.apply_load_merges([MergeRect::new(0, 0, 0, 1)]);
        let slice = flat(0, 0, 3, 1);
        let cells = RowDisplay::new(&ws, &slice, (9, 0), false, None).row(0);
        assert_eq!(cells[1].text, "CDEFGHIJKLMN");
        assert_eq!(cells[1].borrowed_from, Some(0), "the anchor is the source");
        assert_eq!(
            cells[2],
            RowCell::own(String::new()),
            "nothing spills past the region"
        );
    }

    #[test]
    fn prefix_hard_break_discards_continuation() {
        // 離屏硬換行不借欄：本列不是折行列，但前綴整個丟棄。
        //
        // 文字必須寬過「來源 + 中間空欄」的總寬：若拿掉 `\n` 守衛，溢位會
        // 真的推進到可見的 C 欄，這條測試才具備反證能力。
        let mut ws = Worksheet::new("S");
        ws.set(
            0,
            0,
            Cell::from_input("0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ\nTAIL"),
        )
        .unwrap();
        let slice = flat(0, 2, 3, 1);
        let out = text_only(RowDisplay::new(&ws, &slice, (5, 0), false, None).row(0));
        assert_eq!(out, vec![String::new(), String::new(), String::new()]);
    }

    #[test]
    fn active_offscreen_source_still_spills() {
        // 游標就是離屏來源格：作用中不阻止「自己」溢出（只阻擋承接）。
        let mut ws = Worksheet::new("S");
        ws.set(
            0,
            0,
            Cell::from_input("0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ"),
        )
        .unwrap();
        let slice = flat(0, 2, 3, 1);
        let out = text_only(RowDisplay::new(&ws, &slice, (0, 0), false, None).row(0));
        assert_eq!(
            out,
            vec!["OPQRSTUVWXYZ".to_string(), String::new(), String::new()]
        );
    }

    #[test]
    fn editing_cell_composes_to_empty_and_never_spills() {
        // Insert 中游標格的字由窗格畫（ADR-0058）：這裡回空字串，模型的原文
        // 不得從窗格蓋不到的地方（文字沒碰到的右鄰）溢出去。
        let mut ws = Worksheet::new("S");
        ws.set(
            0,
            0,
            Cell::from_input("0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ"),
        )
        .unwrap();
        let slice = flat(0, 0, 3, 1);
        let out = text_only(RowDisplay::new(&ws, &slice, (0, 0), true, None).row(0));
        assert_eq!(out, vec![String::new(); 3]);

        // 右鄰自己的內容照常顯示（窗格沒碰到它）。
        ws.set(0, 1, Cell::from_input("keep")).unwrap();
        let out = text_only(RowDisplay::new(&ws, &slice, (0, 0), true, None).row(0));
        assert_eq!(out[1], "keep");
    }

    #[test]
    fn active_visible_source_still_spills() {
        // 可見作用中來源可溢出；續格維持自身（未作用）樣式的語意由 screen test 釘住。
        let mut ws = Worksheet::new("S");
        ws.set(
            0,
            0,
            Cell::from_input("0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ"),
        )
        .unwrap();
        let slice = flat(0, 0, 3, 1);
        let out = text_only(RowDisplay::new(&ws, &slice, (0, 0), false, None).row(0));
        assert_eq!(
            out,
            vec![
                "0123456789AB".to_string(),
                "CDEFGHIJKLMN".to_string(),
                "OPQRSTUVWXYZ".to_string()
            ]
        );
    }

    #[test]
    fn empty_active_offscreen_column_blocks_prefix() {
        // 空顯示的離屏作用中格阻擋溢出，不組成前綴。
        let mut ws = Worksheet::new("S");
        ws.set(
            0,
            0,
            Cell::from_input("0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ"),
        )
        .unwrap();
        let slice = flat(0, 2, 3, 1);
        let out = text_only(RowDisplay::new(&ws, &slice, (0, 1), false, None).row(0));
        assert_eq!(out, vec![String::new(), String::new(), String::new()]);
    }

    #[test]
    fn exact_width_source_does_not_borrow() {
        // 顯示寬剛好等於欄寬：不溢出，右空保持空白。
        let mut ws = Worksheet::new("S");
        ws.set(0, 0, Cell::from_input("123456789012")).unwrap();
        let slice = flat(0, 0, 3, 1);
        let out = text_only(RowDisplay::new(&ws, &slice, (2, 0), false, None).row(0));
        assert_eq!(
            out,
            vec!["123456789012".to_string(), String::new(), String::new()]
        );
    }

    #[test]
    fn frozen_right_edge_truncates_and_does_not_leak_right() {
        // A1 超寬文字：凍結段的 A 只能溢出到同一段的 B，B 右緣硬截斷；
        // 可捲動段 C/D 不得借用凍結格的文字（ADR-0046 §5）。
        let mut ws = Worksheet::new("S");
        ws.set_frozen(crate::model::FrozenPanes::new(0, 2)).unwrap();
        ws.set(
            0,
            0,
            Cell::from_input("0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ"),
        )
        .unwrap();
        let slice = flat_frozen(0, 2, 2, 2, 1);
        let out = text_only(RowDisplay::new(&ws, &slice, (9, 0), false, None).row(0));
        assert_eq!(
            out,
            vec![
                "0123456789AB".to_string(),
                "CDEFGHIJKLMN".to_string(),
                String::new(),
                String::new()
            ]
        );
        // 對照：同樣四欄但不凍結時，A 會一路溢出到 C、D。
        let plain = flat(0, 0, 4, 1);
        let spilled = text_only(RowDisplay::new(&ws, &plain, (9, 0), false, None).row(0));
        assert_eq!(
            spilled[2], "OPQRSTUVWXYZ",
            "without a divider the spill goes on"
        );
    }

    #[test]
    fn scrollable_prefix_stops_at_the_frozen_column_edge() {
        // C1 是隱藏的非凍結欄（left=3 之前的 C），可捲動段的 D/E 可以承接它；
        // 凍結段 A/B 的內容不算來源。
        let mut ws = Worksheet::new("S");
        ws.set_frozen(crate::model::FrozenPanes::new(0, 2)).unwrap();
        ws.set(
            0,
            2,
            Cell::from_input("0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ"),
        )
        .unwrap();
        let slice = flat_frozen(0, 3, 2, 2, 1);
        let out = text_only(RowDisplay::new(&ws, &slice, (9, 0), false, None).row(0));
        assert_eq!(
            out,
            vec![
                String::new(),
                String::new(),
                "CDEFGHIJKLMN".to_string(),
                "OPQRSTUVWXYZ".to_string()
            ],
            "the hidden scrollable column C feeds D/E; frozen A/B stay empty"
        );

        // 同一段文字在凍結欄 A：只在凍結段內溢出，D/E 不得承接。
        let mut frozen_source = Worksheet::new("S");
        frozen_source
            .set_frozen(crate::model::FrozenPanes::new(0, 2))
            .unwrap();
        frozen_source
            .set(
                0,
                0,
                Cell::from_input("0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ"),
            )
            .unwrap();
        let out = text_only(RowDisplay::new(&frozen_source, &slice, (9, 0), false, None).row(0));
        assert_eq!(
            out,
            vec![
                "0123456789AB".to_string(),
                "CDEFGHIJKLMN".to_string(),
                String::new(),
                String::new()
            ]
        );
    }

    #[test]
    fn clipped_frozen_columns_do_not_feed_the_scrollable_prefix() {
        // 設定凍結 A/B，但終端只畫得出 A（B 在凍結段尾端被裁、left=2）。
        // B 的文字不得成為可捲動段 C/D 的前綴來源。
        let mut ws = Worksheet::new("S");
        ws.set_frozen(crate::model::FrozenPanes::new(0, 2)).unwrap();
        ws.set(
            0,
            1,
            Cell::from_input("0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ"),
        )
        .unwrap();
        let slice = flat_frozen(0, 2, 2, 1, 1);
        let out = text_only(RowDisplay::new(&ws, &slice, (9, 0), false, None).row(0));
        assert_eq!(
            out,
            vec![String::new(), String::new(), String::new()],
            "the clipped frozen column must not leak into C/D"
        );
        // 對照：可捲動段自己的離屏欄仍可當前綴（left=3 時的 C）。
        ws.set_frozen(crate::model::FrozenPanes::NONE).unwrap();
        ws.set(
            0,
            2,
            Cell::from_input("0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ"),
        )
        .unwrap();
        let slice = flat_frozen(0, 3, 2, 0, 1);
        let out = text_only(RowDisplay::new(&ws, &slice, (9, 0), false, None).row(0));
        assert_eq!(out[0], "CDEFGHIJKLMN", "hidden scrollable C still feeds D");
    }

    #[test]
    fn wrapped_row_joins_and_truncates_to_height() {
        // 折行列：取前 height 行 join；即使有離屏內容也不建前綴。
        let mut ws = Worksheet::new("S");
        ws.set(
            0,
            0,
            Cell::from_input("0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ"),
        )
        .unwrap();
        let slice = Slice {
            viewport: Viewport {
                top: 0,
                left: 2,
                lines: 1,
                cols: 3,
                frozen_rows: 0,
                frozen_line_budget: 0,
                frozen_cols: 0,
            },
            frozen: Vec::new(),
            rows: vec![RowLayout {
                height: 2,
                wrapped: Some(vec![
                    vec!["a".to_string(), "b".to_string(), "c".to_string()],
                    vec!["d".to_string()],
                    Vec::new(),
                ]),
            }],
        };
        let cells = RowDisplay::new(&ws, &slice, (9, 0), false, None).row(0);
        assert!(
            cells.iter().all(|cell| cell.borrowed_from.is_none()),
            "wrapped rows never borrow, so they have no source column"
        );
        assert_eq!(
            text_only(cells),
            vec!["a\nb".to_string(), "d".to_string(), String::new()]
        );
    }

    #[test]
    fn prefix_source_column_is_absolute_not_a_slot_index() {
        // 原點 F（left=5）、使用範圍從 D 起（A–C 空）：前綴是 D、E，來源欄
        // 是絕對的 3（D），不是 slot 0。`source = first_col + i` 若退化成
        // `source = i`，這裡會拿到 0。
        let mut ws = Worksheet::new("S");
        ws.set(
            0,
            3,
            Cell::from_input("0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ"),
        )
        .unwrap();
        let slice = flat(0, 5, 3, 1);
        let cells = RowDisplay::new(&ws, &slice, (9, 0), false, None).row(0);
        assert_eq!(cells[0].text, "OPQRSTUVWXYZ");
        assert_eq!(cells[0].borrowed_from, Some(3));
    }

    #[test]
    fn right_edge_truncates_at_last_visible_column() {
        let mut ws = Worksheet::new("S");
        ws.set(
            0,
            0,
            Cell::from_input("0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ"),
        )
        .unwrap();
        let slice = flat(0, 0, 2, 1);
        let out = text_only(RowDisplay::new(&ws, &slice, (5, 0), false, None).row(0));
        assert_eq!(
            out,
            vec!["0123456789AB".to_string(), "CDEFGHIJKLMN".to_string()]
        );
    }

    #[test]
    fn cjk_prefix_boundary_never_splits_wide_char() {
        let mut ws = Worksheet::new("S");
        ws.set(0, 0, Cell::from_input("中文測試長文本內容繼續延伸"))
            .unwrap();
        for col in 0..4 {
            ws.set_col_width(col, 5).unwrap();
        }
        let slice = flat(0, 1, 3, 1);
        let out = text_only(RowDisplay::new(&ws, &slice, (5, 0), false, None).row(0));
        assert_eq!(
            out,
            vec!["測試".to_string(), "長文".to_string(), "本內".to_string()]
        );
    }

    #[test]
    fn cols_is_the_clamped_visible_range() {
        let ws = Worksheet::new("S");
        let slice = flat(0, MAX_COLS - 2, 8, 0);
        let display = RowDisplay::new(&ws, &slice, (0, 0), false, None);
        assert_eq!(display.cols(), (MAX_COLS - 2)..MAX_COLS);
    }

    /// 無合併的區域欄位（等長 `None`）：既有溢出測試沿用。
    fn no_regions(n: usize) -> Vec<Option<usize>> {
        vec![None; n]
    }

    #[test]
    fn spill_merges_own_text_into_covered_cells_and_blocks_foreign_spill() {
        // A1:C1：錨點 A 的長文字流進 B、C，並在區域右緣裁剪；D 一般格。
        let texts = vec![
            "0123456789AB".to_string(),
            String::new(),
            String::new(),
            String::new(),
        ];
        let widths = vec![12u16; 4];
        let active = vec![false; 4];
        let region = vec![Some(0), Some(0), Some(0), None];
        let out = text_only(spill_row_display(&texts, &widths, &active, &region, 0));
        assert_eq!(out[0], "0123456789AB", "the anchor keeps its own slice");
        // 其餘文字已無（剛好 12 格），B/C 空白且不外溢。
        assert_eq!(out[1], "");
        assert_eq!(out[2], "");
        assert_eq!(out[3], "");

        // 更長的錨點文字：B、C 承接同一區域，D 不得承接。
        let texts = vec![
            "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ".to_string(),
            String::new(),
            String::new(),
            String::new(),
        ];
        let out = text_only(spill_row_display(&texts, &widths, &active, &region, 0));
        assert_eq!(out[0], "0123456789AB");
        assert_eq!(
            out[1], "CDEFGHIJKLMN",
            "covered cell carries the anchor text"
        );
        assert_eq!(out[2], "OPQRSTUVWXYZ", "the last region column is the edge");
        assert_eq!(out[3], "", "nothing spills past the region");

        // 一般格的溢出一律不得進入合併區域（即使區域空白）。
        let texts = vec![
            "0123456789ABCDEFGHIJ".to_string(),
            String::new(),
            String::new(),
            String::new(),
        ];
        let region = vec![None, Some(1), Some(1), None];
        let out = text_only(spill_row_display(&texts, &widths, &active, &region, 0));
        assert_eq!(out[0], "0123456789AB");
        assert_eq!(out[1], "", "the region's left edge blocks foreign spill");
        assert_eq!(out[2], "");
    }

    #[test]
    fn active_covered_cells_do_not_block_the_anchors_own_spill() {
        // 選取／游標塗滿合併矩形時，覆蓋格是 active；錨點自己的文字仍要
        // 流過整個區域，只在區域右緣停止（#167 review）。
        let texts = vec![
            "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ".to_string(),
            String::new(),
            String::new(),
            String::new(),
        ];
        let widths = vec![12u16; 4];
        let active = vec![false, true, true, true];
        let region = vec![Some(0), Some(0), Some(0), None];
        let out = text_only(spill_row_display(&texts, &widths, &active, &region, 0));
        assert_eq!(out[0], "0123456789AB");
        assert_eq!(
            out[1], "CDEFGHIJKLMN",
            "an active covered cell still receives the anchor's own spill"
        );
        assert_eq!(out[2], "OPQRSTUVWXYZ");
        assert_eq!(out[3], "", "active outside the region stays a barrier");
    }

    #[test]
    fn spill_empty_right_continues_and_blocked_truncates() {
        // 右空則溢出：A 超寬 12，B/C 空，D 有值 → A 借 B/C，D 前停。
        let texts = vec![
            "hello world long text".to_string(),
            "".to_string(),
            "".to_string(),
            "D".to_string(),
        ];
        let widths = vec![12u16, 12, 12, 12];
        let active = vec![false; 4];
        let out = text_only(spill_row_display(
            &texts,
            &widths,
            &active,
            &no_regions(4),
            0,
        ));
        assert_eq!(out.len(), 4);
        // A 取前 12 格。
        assert_eq!(out[0], "hello world ");
        // B 取後續 12 格（"long text" 剩餘 + 截斷語義由實作保證連續）。
        assert_eq!(out[1], "long text");
        // C 已無剩餘，維持空。
        assert_eq!(out[2], "");
        assert_eq!(out[3], "D");
    }

    #[test]
    fn spill_blocked_by_value_and_active_and_cjk_no_split() {
        // 右有值則硬截斷。
        let texts = vec!["abcdefghijklmno".to_string(), "X".to_string()];
        let out = text_only(spill_row_display(
            &texts,
            &[12, 12],
            &[false, false],
            &no_regions(2),
            0,
        ));
        assert_eq!(out[0], "abcdefghijkl");
        assert_eq!(out[1], "X");
        // active 空格亦阻擋（Q10）。
        let texts2 = vec!["abcdefghijklmno".to_string(), "".to_string()];
        let out2 = text_only(spill_row_display(
            &texts2,
            &[12, 12],
            &[false, true],
            &no_regions(2),
            0,
        ));
        assert_eq!(out2[0], "abcdefghijkl");
        assert_eq!(out2[1], "");
        // CJK 不切半：欄寬 5，"中文AB" 佔 2+2+1=5 剛好，下一字不擠入。
        let texts3 = vec!["中文ABC".to_string(), "X".to_string()];
        let out3 = text_only(spill_row_display(
            &texts3,
            &[5, 12],
            &[false, false],
            &no_regions(2),
            0,
        ));
        assert_eq!(out3[0], "中文A");
    }

    #[test]
    fn spill_scan_start_is_bounded_by_used_range_not_address_space() {
        let left = MAX_COLS - 5;
        let mut ws = Worksheet::new("S");
        // 空表：原點左側既無內容也無作用中欄，掃描起點等於原點（不做任何事）。
        assert_eq!(spill_scan_start(used_left(&ws), left, 5, 0, 0, None), left);

        // 內容在遠端 C 欄：掃描從 C 起，而不是走到第 0 欄。
        let c = MAX_COLS - 30;
        ws.set(3, c, Cell::from_input("source")).unwrap();
        assert_eq!(spill_scan_start(used_left(&ws), left, 5, 0, 0, None), c);

        // 使用範圍整個在原點右側：原點左側無內容，仍不掃描。
        let mut right = Worksheet::new("S");
        right.set(0, left + 2, Cell::from_input("x")).unwrap();
        assert_eq!(
            spill_scan_start(used_left(&right), left, 5, 0, 0, None),
            left
        );

        // 游標在原點左側時仍是作用中欄（自由捲動）；在原點內則不縮小下界。
        assert_eq!(spill_scan_start(used_left(&ws), left, 0, 0, 0, None), 0);
        assert_eq!(spill_scan_start(used_left(&ws), left, 5, 0, left, None), c);
    }

    #[test]
    fn spill_scan_start_reuses_one_used_left_bound_across_rows() {
        // 誠實的不利情境：使用範圍從 A 欄起，遠端原點左側的列掃描下界就是 0，
        // 每一列都可能從原點掃起——但界線是每幀一次推導的內容值，helper 不
        // 接收工作表，結構上不可能逐列重掃已用格。
        let left = MAX_COLS - 5;
        let mut ws = Worksheet::new("S");
        ws.set(0, 0, Cell::from_input("at-origin")).unwrap();
        let used = used_left(&ws);
        assert_eq!(used, Some(0), "content in column A is the honest floor");
        for row in [0, 1, 999] {
            assert_eq!(
                spill_scan_start(used, left, row, 0, 0, None),
                0,
                "row {row} must scan from the used-range left edge, not address-space width"
            );
        }
    }

    #[test]
    fn spill_scan_start_keeps_active_columns_left_of_used_range() {
        let mut ws = Worksheet::new("S");
        ws.set(0, 100, Cell::from_input("x")).unwrap();
        let left = 90;
        // 游標列：離屏游標欄（20）比使用範圍左緣更左，仍是作用中欄。
        assert_eq!(spill_scan_start(used_left(&ws), left, 5, 5, 20, None), 20);
        // 其他列：游標不在該列，沒有作用中欄。
        assert_eq!(spill_scan_start(used_left(&ws), left, 6, 5, 20, None), left);

        // Visual 選取左緣（30）延伸到使用範圍左側，涵蓋的列都要納入。
        let sel = Some((4, 30, 8, 120));
        assert_eq!(spill_scan_start(used_left(&ws), left, 5, 5, 20, sel), 20);
        assert_eq!(spill_scan_start(used_left(&ws), left, 6, 5, 20, sel), 30);
        assert_eq!(spill_scan_start(used_left(&ws), left, 9, 5, 20, sel), left);
    }

    #[test]
    fn spill_scan_start_at_xfd_does_not_scan_left() {
        // 遠端角落：使用範圍與游標都在 XFD，原點左側沒有內容 → 不掃描。
        // 原斷言住在 viewport 的 XFD 測試，隨 `spill_scan_start` 搬來，維持
        // #118 的位址空間上界覆蓋。
        let left = MAX_COLS - 5;
        let mut ws = Worksheet::new("S");
        ws.set(MAX_ROWS - 1, MAX_COLS - 1, Cell::from_input("corner"))
            .unwrap();
        assert_eq!(
            spill_scan_start(
                used_left(&ws),
                left,
                MAX_ROWS - 1,
                MAX_ROWS - 1,
                MAX_COLS - 1,
                None
            ),
            left
        );
    }
}
