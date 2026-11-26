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

use crate::model::{Align, MAX_COLS, MergeRect, Worksheet};
use crate::text::{display_width, split_at_display_width};

use super::cell_text;
use super::viewport::{Slice, painted_end};
use crate::text::align_offset;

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
    /// 使用範圍左緣（每幀求一次；#118）。
    used_left: Option<usize>,
    /// 使用範圍右緣（每幀求一次；ADR-0060 §7 的右側反向掃描用它）。
    used_right: Option<usize>,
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
        // #118／ADR-0060 §7：使用範圍每幀只求一次（O(已用格)），左右兩側的
        // 離屏掃描共用同一份。
        let (used_left, used_right) = match sheet.used_range() {
            Some((_, used_left, _, used_right)) => (Some(used_left), Some(used_right)),
            None => (None, None),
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
            used_right,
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
        // 凍結段的兩緣都是硬邊界：不外借、也不被借（ADR-0046 §5）。
        let mut texts = self.spill_texts(
            row,
            &merges,
            Vec::new(),
            Vec::new(),
            self.frozen_cols.clone(),
        );
        // 可捲動段的前綴／後綴只掃到自己的段內（ADR-0008、ADR-0060 §7）。
        let prefix = self.prefix(row, &merges);
        let suffix = self.suffix(row, &merges);
        texts.extend(self.spill_texts(row, &merges, prefix, suffix, self.cols.clone()));
        texts
    }

    /// 一段可見欄的排版：左側前綴 + 該段可見欄 + 右側後綴，逐段各自計算、
    /// 互不借用（ADR-0046 §5、ADR-0060 §7）。
    ///
    /// `prefix`／`suffix` 是段外的鄰接欄（左到右）：來源在那裡時，可見的是
    /// 它的字中段或字首段，位置忠實（ADR-0008 的鏡射）。回傳只含可見欄。
    fn spill_texts(
        &self,
        row: usize,
        merges: &[MergeRect],
        prefix: Vec<Slot>,
        suffix: Vec<Slot>,
        cols: Range<usize>,
    ) -> Vec<RowCell> {
        if cols.is_empty() {
            return Vec::new();
        }
        let prefix_len = prefix.len();
        let visible_len = cols.len();
        let mut slots = prefix;
        slots.reserve(visible_len + suffix.len());
        for col in cols.clone() {
            let slot = self.slot_at(row, merges, col);
            debug_assert!(
                !slot.text.contains('\n'),
                "non-wrapped row text must not contain a hard break"
            );
            slots.push(slot);
        }
        slots.extend(suffix);
        let first_col = cols.start - prefix_len;
        let mut cells = place_runs(&slots, first_col);
        // 前綴與後綴只是排版的前置／後置段，不屬於可見欄輸出。
        cells.truncate(prefix_len + visible_len);
        cells.split_off(prefix_len)
    }

    /// 一欄的排版輸入：自己的顯示文字、欄寬、對齊可用寬、作用中、合併歸屬
    /// 與水平對齊（ADR-0060 §6、§7）。
    fn slot_at(&self, row: usize, merges: &[MergeRect], col: usize) -> Slot {
        let text = self.display_text(row, col);
        let width = self.sheet.col_width(col);
        let region = MergeRect::covering(merges, row, col).map(|merge| merge.left);
        // 錨點的可用寬是整個區域；覆蓋格與一般格是自己的欄寬。
        let usable = match (region, MergeRect::covering(merges, row, col)) {
            (Some(anchor), Some(merge)) if anchor == col => self.merge_width(&merge),
            _ => width as usize,
        };
        Slot {
            text,
            width,
            usable,
            active: self.is_active(row, col),
            region,
            align: self.sheet.get(row, col).style.alignment,
        }
    }

    /// 合併區域的可用文字寬：各欄寬之和（與 `viewport::merge_usable_width` 同
    /// 一個數字；兩邊不能各算一次）。
    fn merge_width(&self, merge: &MergeRect) -> usize {
        (merge.left..=merge.right)
            .map(|col| self.sheet.col_width(col) as usize)
            .sum()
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
    fn prefix(&self, row: usize, merges: &[MergeRect]) -> Vec<Slot> {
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
            let slot = self.slot_at(row, merges, col);
            // 合併區域：錨點可能是來源；覆蓋格只是同一區域的前綴段；空錨點
            // 是結構格，即使沒有文字也阻擋外來溢出（D3）。
            if let Some(merge) = MergeRect::covering(merges, row, col) {
                if merge.left == col {
                    if slot.text.is_empty() || slot.text.contains('\n') {
                        break;
                    }
                    prefix.push(slot);
                    found = true;
                    break;
                }
                prefix.push(slot);
                continue;
            }
            if !slot.text.is_empty() {
                if slot.text.contains('\n') {
                    // 離屏硬換行不借欄；本列不進入折行（僅可見欄判定）。
                    break;
                }
                prefix.push(slot);
                found = true;
                break;
            }
            if slot.active {
                // 空顯示的作用中候選會阻擋溢出，不組成前綴。
                break;
            }
            prefix.push(slot);
        }
        if found {
            // 掃描方向是右到左；溢出演算法需要左到右的前綴。
            prefix.reverse();
            prefix
        } else {
            Vec::new()
        }
    }

    /// 段右側的離屏來源（ADR-0060 §7 的鏡射）：從可見右緣往右掃，找最近的
    /// 顯示文字並把中間的空欄一起帶回（左到右）。
    ///
    /// 靠右或置中的 run 會往左延伸：來源捲到視窗右側外時，可見的是字首段，
    /// 與 `prefix` 處理的另一個方向對稱（ADR-0008）。
    fn suffix(&self, row: usize, merges: &[MergeRect]) -> Vec<Slot> {
        let end = self.cols.end;
        if end >= MAX_COLS {
            return Vec::new();
        }
        let scan_end = self.scan_end(row);
        let mut suffix = Vec::new();
        let mut found = false;
        for col in end..scan_end {
            let slot = self.slot_at(row, merges, col);
            if let Some(merge) = MergeRect::covering(merges, row, col) {
                if merge.left == col {
                    if slot.text.is_empty() || slot.text.contains('\n') {
                        break;
                    }
                    suffix.push(slot);
                    found = true;
                    break;
                }
                suffix.push(slot);
                continue;
            }
            if !slot.text.is_empty() {
                if slot.text.contains('\n') {
                    break;
                }
                suffix.push(slot);
                found = true;
                break;
            }
            if slot.active {
                break;
            }
            suffix.push(slot);
        }
        if found { suffix } else { Vec::new() }
    }

    /// 本列的離屏掃描右下界（不含；ADR-0060 §7）：使用範圍、游標與選取的
    /// 最大右緣，夾到 [`MAX_COLS`]。
    fn scan_end(&self, row: usize) -> usize {
        spill_scan_end(
            self.used_right,
            self.cols.end,
            row,
            self.cursor.0,
            self.cursor.1,
            self.selection,
        )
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

/// 一條 run 的排版輸入之外，一格在排版時的完整輸入（ADR-0060 §6、§7）。
struct Slot {
    /// 本格自己的顯示文字（覆蓋格與空白格是空字串）。
    text: String,
    /// 欄寬（顯示欄）。
    width: u16,
    /// 對齊的可用寬：一般格是欄寬，合併錨點是整個區域的欄寬和。
    usable: usize,
    /// 是否作用中（游標或選取）。
    active: bool,
    /// 合併歸屬：錨點欄（一般格 `None`，覆蓋格是自己的錨點欄）。
    region: Option<usize>,
    /// 水平對齊；`None` 是未設定（靠左）。
    align: Option<Align>,
}

/// 一列文字的最終內容：先算每條 run，再由左往右擺放並裁切
/// （ADR-0003、ADR-0038 §6、ADR-0059、ADR-0060 §7）。
///
/// 每條 run 的起點由對齊決定：靠左／未設定往右延伸，靠右往左，置中兩側。
/// 延伸只借用〈空顯示〉且合併歸屬相同的鄰欄；撞到障礙就從那一側裁掉，文字
/// 不位移。兩條 run 搶同一格時**來源絕對欄號小的贏**：來源由左往右處理，
/// 先被佔用的欄不再外借。
///
/// `first_col` 是 `slots[0]` 的絕對欄號，用來回填借欄續格的來源欄。回傳與
/// `slots` 等長，每格恰一個輸出。
fn place_runs(slots: &[Slot], first_col: usize) -> Vec<RowCell> {
    let n = slots.len();
    let mut out: Vec<Option<RowCell>> = vec![None; n];
    let mut claimed = vec![false; n];

    for i in 0..n {
        let source = &slots[i];
        if source.text.is_empty() {
            continue;
        }
        debug_assert!(
            !source.text.contains('\n'),
            "run text must not contain a hard break"
        );
        let used = display_width(&source.text);
        let offset = align_offset(source.usable, used, source.align);
        let need_left = offset.unsigned_abs();
        let need_right = (offset + used as isize - source.width as isize).max(0) as usize;

        // 往左：整欄吃，湊滿 need_left 或撞到障礙／別條 run 佔住的欄。
        let mut left: Vec<usize> = Vec::new();
        let mut left_width = 0usize;
        let mut k = i;
        while left_width < need_left && k > 0 {
            let target = k - 1;
            if claimed[target] || !can_borrow(&slots[target], source.region) {
                break;
            }
            left_width += slots[target].width as usize;
            left.push(target);
            k = target;
        }
        // 往右：同樣逐欄吃。
        let mut right: Vec<usize> = Vec::new();
        let mut right_width = 0usize;
        let mut k = i + 1;
        while right_width < need_right && k < n {
            if claimed[k] || !can_borrow(&slots[k], source.region) {
                break;
            }
            right_width += slots[k].width as usize;
            right.push(k);
            k += 1;
        }

        // 從最左那一欄開始吃字：最左欄的左側空白由起點決定，撞牆時裁字首。
        let mut rest = source.text.clone();
        let mut pad = 0usize;
        match left.last().copied() {
            Some(first) => {
                if left_width >= need_left {
                    pad = left_width - need_left;
                } else {
                    // 左側被擋：字的頭被裁掉多少，可見的就是剩下的部分。
                    rest = split_at_display_width(&rest, need_left - left_width).1;
                }
                debug_assert!(pad < slots[first].width as usize);
            }
            None if offset > 0 => pad = offset as usize,
            None if offset < 0 => {
                rest = split_at_display_width(&rest, need_left).1;
            }
            None => {}
        }
        if pad > 0 {
            rest = format!("{}{rest}", " ".repeat(pad));
        }

        let mut order: Vec<usize> = left.iter().rev().copied().collect();
        order.push(i);
        order.extend(right.iter().copied());
        for &k in &order {
            let (head, tail) = split_at_display_width(&rest, slots[k].width as usize);
            out[k] = Some(if k == i {
                RowCell::own(head)
            } else {
                RowCell {
                    text: head,
                    borrowed_from: Some(first_col + i),
                }
            });
            claimed[k] = true;
            rest = tail;
        }
        // `rest` 還有剩就是右側被裁掉的字尾：丟棄，不位移（ADR-0060 §7）。
    }

    out.into_iter()
        .map(|cell| cell.unwrap_or_else(|| RowCell::own(String::new())))
        .collect()
}

/// 這一欄能不能承接歸屬為 `owner` 的 run（ADR-0003、ADR-0038 §6）。
///
/// 顯示文字必須空、合併歸屬必須相同（一般格只進一般格，錨點只進自己的
/// 覆蓋格）。一般 run 的空作用中格阻擋；錨點進自己的覆蓋格不擋——整個區域
/// 是一個繪製單位，提示不能把錨點文字提前裁在區域內。
fn can_borrow(slot: &Slot, owner: Option<usize>) -> bool {
    if !slot.text.is_empty() || slot.region != owner {
        return false;
    }
    !slot.active || owner.is_some()
}

/// 本列的離屏掃描右下界（不含；ADR-0060 §7）：使用範圍、游標與選取的最大
/// 右緣，夾到 [`MAX_COLS`]。
///
/// `used_right` 是 [`RowDisplay::new`] 每幀推導一次的使用範圍右緣（空表
/// `None`）：沒有內容時只掃到視窗右緣，除非游標或選取在更右邊（空的作用中
/// 格也阻擋溢出）。
fn spill_scan_end(
    used_right: Option<usize>,
    end: usize,
    row: usize,
    cursor_row: usize,
    cursor_col: usize,
    selection: Option<(usize, usize, usize, usize)>,
) -> usize {
    let used = used_right.map_or(end, |right| (right + 1).max(end));
    let cursor = if row == cursor_row { cursor_col + 1 } else { 0 };
    let selected = match selection {
        Some((top, _, bottom, right)) if row >= top && row <= bottom => right + 1,
        _ => 0,
    };
    used.max(cursor).max(selected).min(MAX_COLS)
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

    /// 規劃器的合成輸入：`(文字, 對齊)` 的等寬欄，不含合併與作用中。
    fn run_slots(specs: &[(&str, Option<Align>)]) -> Vec<Slot> {
        specs
            .iter()
            .map(|(text, align)| Slot {
                text: text.to_string(),
                width: 4,
                usable: 4,
                active: false,
                region: None,
                align: *align,
            })
            .collect()
    }

    #[test]
    fn a_right_aligned_run_extends_left_and_stays_flush_right() {
        let slots = run_slots(&[("", None), ("", None), ("abcdefgh", Some(Align::Right))]);
        let out = place_runs(&slots, 0);
        assert_eq!(text_only(out.clone()), vec!["", "abcd", "efgh"]);
        assert_eq!(
            out[1].borrowed_from,
            Some(2),
            "the borrowed cell names the source column"
        );
    }

    #[test]
    fn a_center_aligned_run_extends_both_ways() {
        let slots = run_slots(&[
            ("", None),
            ("", None),
            ("abcdefgh", Some(Align::Center)),
            ("", None),
        ]);
        assert_eq!(
            text_only(place_runs(&slots, 0)),
            vec!["", "  ab", "cdef", "gh"]
        );
    }

    #[test]
    fn a_blocked_side_clips_the_head_and_keeps_the_tail() {
        let slots = run_slots(&[("X", None), ("Y", None), ("abcdefgh", Some(Align::Right))]);
        assert_eq!(
            text_only(place_runs(&slots, 0)),
            vec!["X", "Y", "efgh"],
            "the head is clipped, not shifted"
        );
    }

    #[test]
    fn the_leftmost_source_wins_a_contested_empty_column() {
        let slots = run_slots(&[
            ("abcdefgh", None),
            ("", None),
            ("hgfedcba", Some(Align::Right)),
        ]);
        assert_eq!(
            text_only(place_runs(&slots, 0)),
            vec!["abcd", "efgh", "dcba"],
            "the left source takes the middle column; the right run clips"
        );
    }

    #[test]
    fn an_anchor_stays_inside_its_region() {
        // 兩欄寬的合併區域：錨點在欄 1、覆蓋格在欄 2；文字比區域寬時從區域
        // 左緣裁掉，不借區域外的欄（ADR-0038 §6、ADR-0060 §7）。
        let mut slots = run_slots(&[("", None), ("abcdefghijkl", Some(Align::Right)), ("", None)]);
        slots[1].usable = 8;
        slots[1].region = Some(1);
        slots[2].region = Some(1);
        let out = place_runs(&slots, 0);
        assert_eq!(text_only(out.clone()), vec!["", "efgh", "ijkl"]);
        assert_eq!(out[2].borrowed_from, Some(1));
    }

    /// 測試轉接：舊的 `(texts, widths, active, region, first_col)` 輸入等於
    /// 「全部未設定（靠左）」；對齊與方向的案例另外用 [`place_runs`] 直接餵
    /// [`Slot`]（ADR-0060 §7）。
    fn spill_row_display(
        texts: &[String],
        widths: &[u16],
        active: &[bool],
        region: &[Option<usize>],
        first_col: usize,
    ) -> Vec<RowCell> {
        let slots: Vec<Slot> = texts
            .iter()
            .enumerate()
            .map(|(index, text)| Slot {
                text: text.clone(),
                width: widths[index],
                usable: widths[index] as usize,
                active: active[index],
                region: region[index],
                align: None,
            })
            .collect();
        place_runs(&slots, first_col)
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
