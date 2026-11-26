//! 編輯器：Insert 模式的編輯緩衝、文字游標與編輯窗格幾何唯一擁有者。
//!
//! 依賴方向 `app → ui → editor → {model, vim, text}`：本模組不認識 `app` 或
//! `ui`，也不知道格位址、活頁簿、模式、狀態訊息、提交、陳舊或未存檔變更。
//! 文字游標不是格游標：它只在緩衝內移動，永不移動選取或格游標。
//!
//! 渲染層只讀取本模組的中性資料：[`Editor::paint`]（可見窗格行與文字游標）
//! 與 [`Editor::edit_row`]（欄＋硬行量測）；本模組不含任何 ratatui 型別。
//! 窗格寬度由渲染層給（ADR-0058），本模組只管折行、垂直窗與游標座標。

use std::ops::Range;

use crate::model::Align;
use crate::text::{align_offset, display_width};
use crate::vim::InsertAction;

/// 錨定內容相對可編輯區的位置（編輯器自己的方向型別，不依賴 `app`）。
///
/// 語意是「不可編輯的錨定內容在哪一側」：`After` 是 `i`（插入段在前、
/// 錨定內容在後），`Before` 是 `a`（錨定內容在前、插入段在後）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnchorSide {
    /// 錨定內容在可編輯區之前（`a`）。
    Before,
    /// 錨定內容在可編輯區之後（`i`）。
    After,
}

/// 錨定內容：所在端與字元數（`len` 已夾進緩衝長度）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Anchor {
    /// 錨定內容相對可編輯區的位置。
    at: AnchorSide,
    /// 錨定內容的字元數。
    len: usize,
}

/// Insert 鍵套用結果：app 依此留在 Insert、報錯、確認落格或取消。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApplyOutcome {
    /// 已編輯，留在 Insert。
    Edited,
    /// 插入被拒絕（附型別化原因）。
    Rejected(RejectReason),
    /// 確認編輯；附確認後的格游標方向。
    Confirm(ConfirmMove),
    /// 取消編輯。
    Cancel,
}

/// 確認編輯後的格游標移動方向（由 app 翻成位移）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfirmMove {
    /// 停留。
    Stay,
    /// 下移一列。
    Down,
    /// 右移一欄。
    Right,
}

/// 插入被拒絕的原因（app 翻成既有狀態訊息）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RejectReason {
    /// 公式不支援格內換行。
    FormulaLineBreak,
}

impl RejectReason {
    /// 狀態列訊息；文字與今日完全相同。
    pub fn message(&self) -> &'static str {
        match self {
            Self::FormulaLineBreak => "公式不支援格內換行",
        }
    }
}

/// 範圍編輯的逐格合成：把插入段接在錨定內容之前（`i`）或之後（`a`）。
///
/// 確認落格與預覽共用這條規則；預覽只再截斷，確認寫入的是這裡的原始文字。
/// 格內換行的顯示映射屬渲染層，不進本函式。
pub fn compose(base: &str, inserted: &str, insert_before: bool) -> String {
    if insert_before {
        format!("{inserted}{base}")
    } else {
        format!("{base}{inserted}")
    }
}

/// 編輯中格供 viewport 量測的輸入：欄索引 + 完整硬行。
///
/// owned、每次查詢現算、不快取；不含捲動窗與游標（ADR-0014）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditRow {
    /// 編輯格欄索引。
    pub col: usize,
    /// 完整硬行（含尾端空行）。
    pub lines: Vec<String>,
}

/// 編輯窗格的排版參數（ADR-0060 §10）：窗格寬、這一格的水平對齊，以及
/// 「借不到右鄰欄位時行內保留一欄給游標」。
///
/// 對齊只影響窗格行的排版與文字游標的螢幕位置，不影響緩衝、折行語意或提交
/// 結果；`None`（未設定）與 [`Align::Left`] 的窗格行為與舊版相同。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PaneLayout {
    /// 窗格寬（顯示欄）。
    pub width: usize,
    /// 這一格的水平對齊；`None` 是未設定（靠左）。
    pub align: Option<Align>,
    /// 右側沒有同一段的可見欄可借時，對齊的行保留一欄給游標。
    pub reserve: bool,
}

impl PaneLayout {
    /// 未設定對齊、也不保留游標欄的窗格（舊行為；測試與 `None` 的格共用）。
    pub fn plain(width: usize) -> Self {
        Self {
            width,
            align: None,
            reserve: false,
        }
    }

    /// 折行與對齊用的實際寬：保留游標欄時少一欄（只有對齊格需要）。
    fn room(&self) -> usize {
        if self.reserve && self.align.is_some() {
            self.width.saturating_sub(1).max(1)
        } else {
            self.width.max(1)
        }
    }
}

/// 編輯窗格（ADR-0058）：可見窗格行與文字游標，渲染層只讀這份中性資料。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pane {
    /// 可見窗格行（已依窗格寬折行、已垂直捲動；一條窗格行對應一條畫面列）。
    pub lines: Vec<String>,
    /// 文字游標；空緩衝也有一格可站。
    pub cursor: Option<PaneCursor>,
}

/// 文字游標在 [`Pane`] 裡的座標：可見行索引 + 該行內的字元索引。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PaneCursor {
    /// 可見窗格行索引（0 起）。
    pub line: usize,
    /// 該行內的字元索引；等於行長表示在行尾（反白格畫在最後一字之後）。
    pub col: usize,
}

/// Insert 模式編輯器：緩衝字元、文字游標、黏性目標欄與編輯窗格幾何的唯一擁有者。
///
/// 建構子有兩個：[`Editor::begin`] 供單格 Insert，[`Editor::begin_anchored`]
/// 供範圍編輯（緩衝仍是合成整串，另記一段不可編輯的錨定內容）。確認由 app
/// 讀取 [`Editor::text`]／[`Editor::inserted_text`] 後經提交接縫落格再丟棄，
/// 取消直接丟棄——刻意沒有消耗式的收尾方法（ADR-0014）。
pub struct Editor {
    /// 編輯緩衝（字元列）。
    pub(crate) buffer: Vec<char>,
    /// 文字游標（字元索引 `0..=len`）。
    pub(crate) cursor: usize,
    /// 垂直移動的黏性目標顯示欄（水平移動／輸入後清除）。
    pub(crate) goal_col: Option<usize>,
    /// 錨定內容（範圍編輯；單格 Insert 為 `None`）。
    anchor: Option<Anchor>,
}

impl Editor {
    /// 由格文字與插入點建立編輯器；`at_end` 決定文字游標在文尾或文首。
    pub fn begin(text: &str, at_end: bool) -> Editor {
        let buffer: Vec<char> = text.chars().collect();
        Editor {
            cursor: if at_end { buffer.len() } else { 0 },
            buffer,
            goal_col: None,
            anchor: None,
        }
    }

    /// 由合成後的整串建立範圍編輯器：`text` 是該格當下的文字，
    /// `anchor_at`／`anchor_len` 描述不可編輯的錨定內容。
    ///
    /// 游標在可編輯區起點：錨定在 `After`（`i`）→ 0；在 `Before`（`a`）→
    /// 尾端。`anchor_len` 防禦性夾進緩衝長度，呼叫端不必先自行驗證。
    pub fn begin_anchored(text: &str, anchor_at: AnchorSide, anchor_len: usize) -> Editor {
        let buffer: Vec<char> = text.chars().collect();
        let len = buffer.len();
        let cursor = match anchor_at {
            AnchorSide::Before => len,
            AnchorSide::After => 0,
        };
        Editor {
            buffer,
            cursor,
            goal_col: None,
            anchor: Some(Anchor {
                at: anchor_at,
                len: anchor_len.min(len),
            }),
        }
    }

    /// 緩衝文字。
    pub fn text(&self) -> String {
        self.buffer.iter().collect()
    }

    /// 可編輯區（插入段）的內容；無錨定時即整個緩衝。
    pub fn inserted_text(&self) -> String {
        let range = self.editable_span();
        self.buffer[range].iter().collect()
    }

    /// 插入段是否落在錨定內容之前；`Some(true)` 即 `i`，`Some(false)` 即 `a`，
    /// 單格 Insert 回 `None`（供 app 落格與渲染預覽）。
    pub fn insert_before(&self) -> Option<bool> {
        self.anchor.map(|anchor| anchor.at == AnchorSide::After)
    }

    /// 可編輯區的字元索引範圍：無錨定＝整串；`Before`＝錨定之後；
    /// `After`＝錨定之前。
    fn editable_span(&self) -> Range<usize> {
        let len = self.buffer.len();
        match self.anchor {
            None => 0..len,
            Some(Anchor {
                at: AnchorSide::Before,
                len: anchor,
            }) => anchor..len,
            Some(Anchor {
                at: AnchorSide::After,
                len: anchor,
            }) => 0..len - anchor,
        }
    }

    /// 把文字游標夾進可編輯區（導覽與刪除後的唯一收斂點）。
    fn clamp_cursor(&mut self) {
        let range = self.editable_span();
        self.cursor = self.cursor.clamp(range.start, range.end);
    }

    /// 文字游標前的緩衝切片（#84 公式提示列的窄查詢；不含公式語意）。
    pub fn text_before_cursor(&self) -> String {
        self.buffer[..self.cursor.min(self.buffer.len())]
            .iter()
            .collect()
    }

    /// 緩衝字元（測試專用；生產路徑只讀 [`Editor::text`] 與 [`Editor::paint`]）。
    #[cfg(test)]
    pub fn buffer(&self) -> &[char] {
        &self.buffer
    }

    /// 文字游標（字元索引；測試專用）。
    #[cfg(test)]
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// 編輯格量測輸入：欄索引 + 完整硬行（不含捲動與游標）。
    pub fn edit_row(&self, col: usize) -> EditRow {
        EditRow {
            col,
            lines: hard_lines(&self.buffer),
        }
    }

    /// 編輯窗格（ADR-0058、ADR-0060 §10）：可見窗格行與文字游標。
    ///
    /// `layout` 帶窗格寬、這一格的水平對齊與保留游標欄的旗標；`height` 是
    /// 窗格高度（畫面列數）。緩衝先依格內換行切硬行、每條硬行再依窗格寬折行，
    /// 每條行再依對齊補左側空白；行數超過高度時只留游標所在行可見的垂直窗
    /// （游標行跑出下緣時置底）。水平方向不捲動：折行取代了舊的格內水平捲動
    /// 窗，`⏎` 佔位也隨之退場（下一行直接畫在下面）。
    pub fn paint(&self, layout: PaneLayout, height: usize) -> Pane {
        let room = layout.room();
        let (rows, line, col) =
            pane_layout(&self.buffer, room, self.cursor, layout.align.is_some());
        let (vstart, vend) = vertical_window(rows.len(), line, height);
        Pane {
            lines: rows[vstart..vend]
                .iter()
                .map(|row| padded(&row.text, room, layout.align))
                .collect(),
            cursor: Some(PaneCursor {
                line: line - vstart,
                col: pane_pad(&rows[line], room, layout.align) + col,
            }),
        }
    }

    /// 唯一插入 primitive：打字、貼上與 `Ctrl+J` 都走這裡。
    ///
    /// 只有插入 `\n` 時檢查公式（`trim_start` 後以 `=` 起頭即拒絕），
    /// 與今日的判定與訊息完全相同；拒絕不插入任何字元。
    pub fn insert(&mut self, ch: char) -> Result<(), RejectReason> {
        if ch == '\n' && self.text().trim_start().starts_with('=') {
            return Err(RejectReason::FormulaLineBreak);
        }
        self.buffer.insert(self.cursor, ch);
        self.cursor += 1;
        self.goal_col = None;
        Ok(())
    }

    /// 以窗格行為單位的垂直移動（ADR-0058 §11）。
    ///
    /// 黏性目標欄是**窗格行內的顯示欄**：第一次垂直移動記下當下的顯示欄，
    /// 後續保留；目標行的文字較短時夾到行尾（寬字不切半），回到長行再復原。
    /// 走到緩衝的頭或尾就停在原地。
    fn move_vertical(&mut self, dir: isize, layout: PaneLayout) {
        let room = layout.room();
        let (rows, line, col) =
            pane_layout(&self.buffer, room, self.cursor, layout.align.is_some());
        let prefix: String = rows
            .get(line)
            .map_or_else(String::new, |row| row.text.chars().take(col).collect());
        // 目標欄是**畫面欄**：含對齊空白（ADR-0058 §11、ADR-0060 §10）。
        let goal = self
            .goal_col
            .unwrap_or_else(|| pane_pad(&rows[line], room, layout.align) + display_width(&prefix));
        self.goal_col = Some(goal);
        let target = line as isize + dir;
        if target < 0 || target as usize >= rows.len() {
            return;
        }
        let row = &rows[target as usize];
        let inner = goal.saturating_sub(pane_pad(row, room, layout.align));
        self.cursor = char_at_pane_col(&self.buffer, row, inner);
    }

    /// Insert 鍵唯一入口：回傳已編輯／拒絕／確認（方向）／取消。
    ///
    /// `layout` 是呼叫端算好的窗格排版（寬、對齊、保留游標欄）：垂直移動以
    /// 窗格行為單位，需要同一份折行寬度與同一份對齊空白（ADR-0058 §11、
    /// ADR-0060 §10）。其餘動作不看它。
    pub fn apply(&mut self, action: InsertAction, layout: PaneLayout) -> ApplyOutcome {
        match action {
            InsertAction::Type(ch) => match self.insert(ch) {
                Ok(()) => ApplyOutcome::Edited,
                Err(reason) => ApplyOutcome::Rejected(reason),
            },
            InsertAction::MoveLeft => {
                self.goal_col = None;
                self.cursor = self.cursor.saturating_sub(1);
                self.clamp_cursor();
                ApplyOutcome::Edited
            }
            InsertAction::MoveRight => {
                self.goal_col = None;
                self.cursor = (self.cursor + 1).min(self.buffer.len());
                self.clamp_cursor();
                ApplyOutcome::Edited
            }
            InsertAction::MoveUp | InsertAction::MoveDown => {
                let dir = if matches!(action, InsertAction::MoveUp) {
                    -1
                } else {
                    1
                };
                self.move_vertical(dir, layout);
                self.clamp_cursor();
                ApplyOutcome::Edited
            }
            InsertAction::Home => {
                self.goal_col = None;
                self.cursor = line_start(&self.buffer, self.cursor);
                self.clamp_cursor();
                ApplyOutcome::Edited
            }
            InsertAction::End => {
                self.goal_col = None;
                self.cursor = line_end(&self.buffer, self.cursor);
                self.clamp_cursor();
                ApplyOutcome::Edited
            }
            InsertAction::Backspace => {
                self.goal_col = None;
                if self.cursor > self.editable_span().start {
                    self.cursor -= 1;
                    self.buffer.remove(self.cursor);
                }
                ApplyOutcome::Edited
            }
            InsertAction::Delete => {
                self.goal_col = None;
                if self.cursor < self.editable_span().end {
                    self.buffer.remove(self.cursor);
                }
                ApplyOutcome::Edited
            }
            InsertAction::Newline => match self.insert('\n') {
                Ok(()) => ApplyOutcome::Edited,
                Err(reason) => ApplyOutcome::Rejected(reason),
            },
            // 工作階段回傳後即結束（app 立刻丟棄編輯器），此清除對使用者不可觀察；
            // 仍清除是讓 ADR-0014 的確認／取消規則對未來保留編輯器的呼叫者成立。
            InsertAction::ConfirmStay => {
                self.goal_col = None;
                ApplyOutcome::Confirm(ConfirmMove::Stay)
            }
            InsertAction::ConfirmDown => {
                self.goal_col = None;
                ApplyOutcome::Confirm(ConfirmMove::Down)
            }
            InsertAction::ConfirmRight => {
                self.goal_col = None;
                ApplyOutcome::Confirm(ConfirmMove::Right)
            }
            InsertAction::Cancel => {
                self.goal_col = None;
                ApplyOutcome::Cancel
            }
        }
    }
}

/// 編輯窗格的一條行：在緩衝字元上的起點與它的文字（不含硬換行）。
struct PaneRow {
    /// 這條行在緩衝裡的字元起點。
    start: usize,
    /// 行文字；顯示寬不超過窗格寬（窗格寬 1 遇上寬字時例外，整字成行）。
    text: String,
}

impl PaneRow {
    /// 這條行在緩衝裡的字元終點（不含）。
    fn end(&self) -> usize {
        self.start + self.text.chars().count()
    }
}

/// 把緩衝切成窗格行：先依格內換行切硬行，每條硬行再依窗格寬折行。
fn pane_rows(chars: &[char], width: usize) -> Vec<PaneRow> {
    let mut rows = Vec::new();
    for (start, end) in hard_line_ranges(chars) {
        if start == end {
            rows.push(PaneRow {
                start,
                text: String::new(),
            });
            continue;
        }
        let mut piece = start;
        while piece < end {
            let rest: String = chars[piece..end].iter().collect();
            let head = crate::text::split_at_display_width(&rest, width).0;
            let keep = if head.is_empty() {
                // 行首放不下寬字：整字成行，保證進展（窗格寬 >= 1）。
                1
            } else {
                head.chars().count()
            };
            let stop = (piece + keep).min(end);
            rows.push(PaneRow {
                start: piece,
                text: chars[piece..stop].iter().collect(),
            });
            piece = stop;
        }
    }
    rows
}

/// 游標在窗格行裡的座標：找到包含游標的行，軟折行的接縫優先給下一行。
fn caret_position(rows: &[PaneRow], cursor: usize) -> (usize, usize) {
    for (i, row) in rows.iter().enumerate() {
        if cursor < row.start {
            break;
        }
        if cursor < row.end() {
            return (i, cursor - row.start);
        }
        if cursor == row.end() {
            // 軟折行：接縫屬於下一行（游標停在折行後的起點）；硬換行的行尾
            // 留在本行，滿行時再由 [`Editor::paint`] 移到下一條畫面列。
            if rows.get(i + 1).is_some_and(|next| next.start == cursor) {
                return (i + 1, 0);
            }
            return (i, cursor - row.start);
        }
    }
    let last = rows.len().saturating_sub(1);
    (
        last,
        rows.get(last)
            .map_or(0, |row| cursor.saturating_sub(row.start)),
    )
}
/// 所有硬行的 `(start, end)`；`end` 不含 `\n`。尾端 `\n` 也形成一個空硬行。
fn hard_line_ranges(chars: &[char]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start = 0;
    for (i, &c) in chars.iter().enumerate() {
        if c == '\n' {
            out.push((start, i));
            start = i + 1;
        }
    }
    out.push((start, chars.len()));
    out
}

/// 依 `\n` 切出硬行（保留尾端空行），供多行編輯與列高量測。
fn hard_lines(chars: &[char]) -> Vec<String> {
    hard_line_ranges(chars)
        .into_iter()
        .map(|(start, end)| chars[start..end].iter().collect())
        .collect()
}

/// 游標所在硬行的起點（字元索引）。
fn line_start(chars: &[char], cursor: usize) -> usize {
    let c = cursor.min(chars.len());
    chars[..c]
        .iter()
        .rposition(|&ch| ch == '\n')
        .map_or(0, |i| i + 1)
}

/// 游標所在硬行的終點（不含 `\n`）。
fn line_end(chars: &[char], cursor: usize) -> usize {
    let start = line_start(chars, cursor);
    chars[start..]
        .iter()
        .position(|&ch| ch == '\n')
        .map_or(chars.len(), |i| start + i)
}

/// 一條窗格行的左側對齊空白（ADR-0060 §10）：空白是顯示事實，不進緩衝，
/// 也不改提交結果。
fn pane_pad(row: &PaneRow, room: usize, alignment: Option<Align>) -> usize {
    align_offset(room, display_width(&row.text), alignment).max(0) as usize
}

/// 補好左側空白的窗格行。
fn padded(text: &str, room: usize, alignment: Option<Align>) -> String {
    let pad = align_offset(room, display_width(text), alignment).max(0) as usize;
    if pad == 0 {
        text.to_string()
    } else {
        format!("{}{text}", " ".repeat(pad))
    }
}

/// 緩衝在窗格寬下的行，以及文字游標落在哪一行、該行第幾個字元（ADR-0058）。
///
/// 游標在滿行的行尾時換到下一條畫面列的開頭（Excel 的行為）：反白格要有
/// 位置，而滿行沒有多餘的格子。需要時補一條空行（文末剛好滿行）。
fn pane_layout(
    buffer: &[char],
    width: usize,
    cursor: usize,
    aligned: bool,
) -> (Vec<PaneRow>, usize, usize) {
    let width = width.max(1);
    let mut rows = pane_rows(buffer, width);
    let (mut line, mut col) = caret_position(&rows, cursor.min(buffer.len()));
    // 對齊格的行尾游標留在本行：靠右的空行或短行，行尾就是它的位置
    // （ADR-0060 §10）；未設定／靠左維持原本「滿行折下去」的行為。
    let at_full_end = !aligned
        && rows.get(line).is_some_and(|row| {
            col == row.text.chars().count() && display_width(&row.text) >= width
        });
    if at_full_end {
        line += 1;
        col = 0;
        if line == rows.len() {
            rows.push(PaneRow {
                start: buffer.len(),
                text: String::new(),
            });
        }
    }
    (rows, line, col)
}

/// 窗格行內不超過 `goal` 顯示欄的游標位置（寬字不切半；`goal` 超過行寬取行尾）。
fn char_at_pane_col(chars: &[char], row: &PaneRow, goal: usize) -> usize {
    let mut used = 0;
    let mut at = row.start;
    for ch in &chars[row.start..row.end()] {
        let width = crate::text::char_display_width(*ch);
        if used + width > goal {
            return at;
        }
        used += width;
        at += 1;
    }
    at
}

/// 編輯窗格的垂直捲動窗：矮於行數時，保證游標行可見（靠近底部時游標置底）。
fn vertical_window(n: usize, cursor_line: usize, height: usize) -> (usize, usize) {
    let h = height.max(1);
    if n <= h {
        return (0, n);
    }
    let start = if cursor_line < h {
        0
    } else {
        cursor_line + 1 - h
    };
    (start, (start + h).min(n))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 測試用的窗格寬：夠寬，每條硬行都只佔一條窗格行（垂直移動等同過去的硬行移動）。
    const PANE_W: usize = 80;

    #[test]
    fn edit_line_navigation_and_vertical_window() {
        let buf: Vec<char> = "abcdef\nxy\nabcd".chars().collect();
        assert_eq!(hard_line_ranges(&buf).len(), 3);
        assert_eq!(
            hard_lines(&buf),
            vec!["abcdef".to_string(), "xy".to_string(), "abcd".to_string()]
        );
        assert_eq!(hard_line_ranges(&buf), vec![(0, 6), (7, 9), (10, 14)]);
        // 行首/行尾。
        assert_eq!(line_start(&buf, 8), 7);
        assert_eq!(line_end(&buf, 8), 9);
        assert_eq!(line_start(&buf, 12), 10);
        assert_eq!(line_end(&buf, 12), 14);
        // 窗格行內的目標欄：CJK 以顯示寬計，寬字不切半、超過行寬夾到行尾。
        let cjk: Vec<char> = "中文字".chars().collect();
        let (rows, _, _) = pane_layout(&cjk, 80, 1, false);
        assert_eq!(char_at_pane_col(&cjk, &rows[0], 2), 1);
        assert_eq!(char_at_pane_col(&cjk, &rows[0], 1), 0);
        assert_eq!(char_at_pane_col(&cjk, &rows[0], 9), 3);
    }

    #[test]
    fn edit_row_carries_col_and_every_hard_line_without_cursor_or_window() {
        let editor = Editor::begin("a\nbc\n", true);
        let row = editor.edit_row(3);
        assert_eq!(row.col, 3);
        assert_eq!(
            row.lines,
            vec!["a".to_string(), "bc".to_string(), String::new()]
        );
        // 尾端硬換行形成空硬行；完整硬行不截斷、不捲動。
        assert_eq!(row.lines.len(), 3);
        let wide = Editor::begin("0123456789ABCDEF", false);
        assert_eq!(wide.edit_row(0).lines, vec!["0123456789ABCDEF".to_string()]);
        // 同一份緩衝、不同游標：量測輸入相同（不含游標資訊）。
        let mut at_head = Editor::begin("a\nbc", false);
        let at_tail = Editor::begin("a\nbc", true);
        assert_eq!(at_head.edit_row(2), at_tail.edit_row(2));
        at_head.apply(InsertAction::MoveRight, PaneLayout::plain(PANE_W));
        assert_eq!(at_head.edit_row(2), at_tail.edit_row(2));
    }

    // ---- 編輯窗格（ADR-0058）：折行、游標與垂直窗。 ----

    #[test]
    fn vertical_move_keeps_the_screen_column_under_alignment() {
        // ADR-0060 §10：黏性目標欄是畫面欄（含對齊空白），長短行之間不漂移。
        let mut ed = Editor::begin("abcd\nab", true);
        let layout = PaneLayout {
            width: 10,
            align: Some(Align::Right),
            reserve: false,
        };
        // 游標在第二行「ab」的行尾：畫面 x = 8 + 2 = 10。
        // 移到第一行「abcd」（位移 6）→ 行內第 4 欄＝行尾。
        assert_eq!(ed.apply(InsertAction::MoveUp, layout), ApplyOutcome::Edited);
        assert_eq!(
            ed.cursor(),
            4,
            "the caret lands at the end of the longer line"
        );
    }

    #[test]
    fn pane_pads_lines_by_alignment_and_keeps_the_caret_on_the_text() {
        // ADR-0060 §10：窗格行依對齊補左側空白；游標是畫面欄（含空白）。
        let right = PaneLayout {
            width: 12,
            align: Some(Align::Right),
            reserve: false,
        };
        let pane = Editor::begin("abc", true).paint(right, 1);
        assert_eq!(pane.lines, vec!["         abc".to_string()]);
        assert_eq!(
            pane.cursor,
            Some(PaneCursor { line: 0, col: 12 }),
            "the caret sits at the cell's right edge"
        );

        let centred = PaneLayout {
            width: 12,
            align: Some(Align::Center),
            reserve: false,
        };
        let pane = Editor::begin("abc", true).paint(centred, 1);
        assert_eq!(pane.lines, vec!["    abc".to_string()]);
        assert_eq!(pane.cursor, Some(PaneCursor { line: 0, col: 7 }));

        // 借不到右鄰時保留一欄：窗格寬減一，游標留在格內（width − 1）。
        let reserved = PaneLayout {
            width: 12,
            align: Some(Align::Right),
            reserve: true,
        };
        let pane = Editor::begin("abc", true).paint(reserved, 1);
        assert_eq!(pane.lines, vec!["        abc".to_string()]);
        assert_eq!(pane.cursor, Some(PaneCursor { line: 0, col: 11 }));

        // 靠右的空緩衝：整行空白，游標在格的右緣（由借欄或保留欄接住）。
        let pane = Editor::begin("", true).paint(right, 1);
        assert_eq!(pane.lines, vec![" ".repeat(12)]);
        assert_eq!(pane.cursor, Some(PaneCursor { line: 0, col: 12 }));

        // 置中剛好滿行：位移 0，游標也在格的右緣。
        let pane = Editor::begin("abcdefghijkl", true).paint(centred, 1);
        assert_eq!(pane.lines, vec!["abcdefghijkl".to_string()]);
        assert_eq!(pane.cursor, Some(PaneCursor { line: 0, col: 12 }));
    }

    #[test]
    fn pane_wraps_hard_lines_at_the_pane_width() {
        // 10 字、寬 4：三條窗格行，游標在最後一條的第 2 個字元。
        let pane = Editor::begin("abcdefghij", true).paint(PaneLayout::plain(4), 3);
        assert_eq!(
            pane.lines,
            vec!["abcd".to_string(), "efgh".to_string(), "ij".to_string()]
        );
        assert_eq!(pane.cursor, Some(PaneCursor { line: 2, col: 2 }));

        // 硬行是短行：`ab\ncdefgh` 的兩條硬行不會被接在一起。
        let pane = Editor::begin("ab\ncdefgh", true).paint(PaneLayout::plain(4), 3);
        assert_eq!(
            pane.lines,
            vec!["ab".to_string(), "cdef".to_string(), "gh".to_string()]
        );
        assert_eq!(pane.cursor, Some(PaneCursor { line: 2, col: 2 }));

        // CJK 不切半：寬 4 時「中文」剛好占滿，下一條從「字」起。
        let mut cjk = Editor::begin("中文字AB", false);
        assert_eq!(
            cjk.paint(PaneLayout::plain(4), 3).lines,
            vec!["中文".to_string(), "字AB".to_string()]
        );
        for _ in 0..3 {
            cjk.apply(InsertAction::MoveRight, PaneLayout::plain(PANE_W));
        }
        assert_eq!(
            cjk.paint(PaneLayout::plain(4), 3).cursor,
            Some(PaneCursor { line: 1, col: 1 })
        );
    }

    #[test]
    fn pane_cursor_stays_inside_a_line_and_wraps_at_full_ends() {
        let mut mid = Editor::begin("abcdefgh", false);
        for _ in 0..2 {
            mid.apply(InsertAction::MoveRight, PaneLayout::plain(PANE_W));
        }
        assert_eq!(
            mid.paint(PaneLayout::plain(4), 2).cursor,
            Some(PaneCursor { line: 0, col: 2 })
        );

        // 滿行的行尾：反白格落到下一條畫面列的開頭。
        let mut edge = Editor::begin("abcdefgh", false);
        for _ in 0..4 {
            edge.apply(InsertAction::MoveRight, PaneLayout::plain(PANE_W));
        }
        let pane = edge.paint(PaneLayout::plain(4), 2);
        assert_eq!(pane.lines, vec!["abcd".to_string(), "efgh".to_string()]);
        assert_eq!(pane.cursor, Some(PaneCursor { line: 1, col: 0 }));

        // 文末剛好滿行：補一條空行，反白格在那一行開頭。
        let full = Editor::begin("abcd", true).paint(PaneLayout::plain(4), 2);
        assert_eq!(full.lines, vec!["abcd".to_string(), String::new()]);
        assert_eq!(full.cursor, Some(PaneCursor { line: 1, col: 0 }));

        // 短的文末：留在同一行行尾。
        let short = Editor::begin("ab", true).paint(PaneLayout::plain(4), 1);
        assert_eq!(short.lines, vec!["ab".to_string()]);
        assert_eq!(short.cursor, Some(PaneCursor { line: 0, col: 2 }));

        // 硬換行前剛好滿行：反白格落在下一條硬行的開頭。
        let mut brk = Editor::begin("abcd\nxy", false);
        for _ in 0..4 {
            brk.apply(InsertAction::MoveRight, PaneLayout::plain(PANE_W));
        }
        let pane = brk.paint(PaneLayout::plain(4), 2);
        assert_eq!(pane.lines, vec!["abcd".to_string(), "xy".to_string()]);
        assert_eq!(pane.cursor, Some(PaneCursor { line: 1, col: 0 }));
    }

    #[test]
    fn pane_vertical_window_follows_the_cursor() {
        // 5 條窗格行、高 2、游標在文末（第 5 條之後）→ 窗只留最後兩條。
        let mut editor = Editor::begin("abcdefghijklmnopqrst", false);
        for _ in 0..20 {
            editor.apply(InsertAction::MoveRight, PaneLayout::plain(PANE_W));
        }
        let pane = editor.paint(PaneLayout::plain(4), 2);
        assert_eq!(pane.lines, vec!["qrst".to_string(), String::new()]);
        assert_eq!(pane.cursor, Some(PaneCursor { line: 1, col: 0 }));

        // 游標回到中段：窗跟著回去，游標行仍可見。
        for _ in 0..8 {
            editor.apply(InsertAction::MoveLeft, PaneLayout::plain(PANE_W));
        }
        let pane = editor.paint(PaneLayout::plain(4), 2);
        assert_eq!(pane.lines, vec!["ijkl".to_string(), "mnop".to_string()]);
        assert_eq!(pane.cursor, Some(PaneCursor { line: 1, col: 0 }));
    }

    #[test]
    fn pane_keeps_a_trailing_hard_break_reachable() {
        let pane = Editor::begin("a\n", true).paint(PaneLayout::plain(10), 2);
        assert_eq!(pane.lines, vec!["a".to_string(), String::new()]);
        assert_eq!(pane.cursor, Some(PaneCursor { line: 1, col: 0 }));
    }

    #[test]
    fn pane_degenerate_geometry_does_not_panic() {
        let empty = Editor::begin("", false).paint(PaneLayout::plain(5), 1);
        assert_eq!(empty.lines, vec![String::new()]);
        assert_eq!(empty.cursor, Some(PaneCursor { line: 0, col: 0 }));

        // 寬高 0 夾到 1：每條窗格行一個字，游標在可見窗內。
        let zero = Editor::begin("abc", false).paint(PaneLayout::plain(0), 0);
        assert_eq!(zero.lines, vec!["a".to_string()]);
        assert_eq!(zero.cursor, Some(PaneCursor { line: 0, col: 0 }));
    }
    // ---- Editor 狀態擁有者（#70）：先釘住表徵，再改 app。 ----

    #[test]
    fn begin_sets_text_cursor_at_head_or_tail() {
        let head = Editor::begin("abc", false);
        assert_eq!(head.text(), "abc");
        assert_eq!(head.buffer(), &['a', 'b', 'c']);
        assert_eq!(head.cursor(), 0);

        let tail = Editor::begin("abc", true);
        assert_eq!(tail.text(), "abc");
        assert_eq!(tail.cursor(), 3);

        let empty = Editor::begin("", false);
        assert_eq!(empty.text(), "");
        assert_eq!(empty.buffer(), &[]);
        assert_eq!(empty.cursor(), 0);
    }

    #[test]
    fn text_before_cursor_is_the_char_prefix_up_to_the_text_cursor() {
        // #84 的窄查詢：只回傳文字游標前的切片，不含公式語意。
        let empty = Editor::begin("", false);
        assert_eq!(empty.text_before_cursor(), "");

        let at_head = Editor::begin("abc", false);
        assert_eq!(at_head.text_before_cursor(), "");
        let at_tail = Editor::begin("abc", true);
        assert_eq!(at_tail.text_before_cursor(), "abc");

        // 格內換行原樣保留：游標停在 `\n` 上時前綴不含它，過了才含。
        let mut multiline = Editor::begin("a\nbc", false);
        assert_eq!(multiline.text_before_cursor(), "");
        multiline.apply(InsertAction::MoveRight, PaneLayout::plain(PANE_W));
        assert_eq!(multiline.text_before_cursor(), "a");
        multiline.apply(InsertAction::MoveRight, PaneLayout::plain(PANE_W));
        assert_eq!(multiline.text_before_cursor(), "a\n");
        multiline.apply(InsertAction::End, PaneLayout::plain(PANE_W));
        assert_eq!(multiline.text_before_cursor(), "a\nbc");
    }

    #[test]
    fn insert_is_the_only_mutation_path() {
        // 貼上式逐字插入（paste 只透過 insert）堆出與 begin 相同的緩衝。
        let mut pasted = Editor::begin("", false);
        for ch in "Hi 公文😀".chars() {
            pasted.insert(ch).expect("plain char must be accepted");
        }
        assert_eq!(pasted.text(), "Hi 公文😀");
        assert_eq!(pasted.buffer(), "Hi 公文😀".chars().collect::<Vec<_>>());
        assert_eq!(pasted.cursor(), 6);

        // 打字與貼上共用同一 primitive：自文字游標處插入、推進游標。
        let mut editor = Editor::begin("Hi", false);
        editor.apply(InsertAction::MoveRight, PaneLayout::plain(PANE_W));
        assert_eq!(editor.insert('X'), Ok(()));
        assert_eq!(editor.text(), "HXi");
        assert_eq!(editor.cursor(), 2);

        // 公式拒絕不插入任何字元，游標與緩衝原狀保留。
        let mut formula = Editor::begin("=1", true);
        assert_eq!(formula.insert('\n'), Err(RejectReason::FormulaLineBreak));
        assert_eq!(formula.text(), "=1");
        assert_eq!(formula.cursor(), 2);
    }

    #[test]
    fn apply_moves_cursor_and_deletes_like_the_key_table() {
        let mut editor = Editor::begin("ab\ncd", true);
        // 左移後退格刪字元。
        assert_eq!(
            editor.apply(InsertAction::MoveLeft, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Edited
        );
        assert_eq!(editor.cursor(), 4);
        assert_eq!(
            editor.apply(InsertAction::Backspace, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Edited
        );
        assert_eq!(editor.text(), "ab\nd");
        assert_eq!(editor.cursor(), 3);
        // 文末 Delete 為 no-op。
        assert_eq!(
            editor.apply(InsertAction::MoveRight, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Edited
        );
        assert_eq!(editor.cursor(), 4);
        assert_eq!(
            editor.apply(InsertAction::Delete, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Edited
        );
        assert_eq!(editor.text(), "ab\nd");
        assert_eq!(editor.cursor(), 4);
        // 游標移到硬換行上 Delete，兩行合併。
        assert_eq!(
            editor.apply(InsertAction::Home, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Edited
        );
        assert_eq!(editor.cursor(), 3);
        assert_eq!(
            editor.apply(InsertAction::MoveLeft, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Edited
        );
        assert_eq!(editor.cursor(), 2);
        assert_eq!(
            editor.apply(InsertAction::Delete, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Edited
        );
        assert_eq!(editor.text(), "abd");
        assert_eq!(editor.cursor(), 2);
        // 右界夾取；左界 Backspace 為 no-op。
        assert_eq!(
            editor.apply(InsertAction::End, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Edited
        );
        assert_eq!(editor.cursor(), 3);
        assert_eq!(
            editor.apply(InsertAction::MoveRight, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Edited
        );
        assert_eq!(editor.cursor(), 3);
        assert_eq!(
            editor.apply(InsertAction::Home, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Edited
        );
        assert_eq!(editor.cursor(), 0);
        assert_eq!(
            editor.apply(InsertAction::Backspace, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Edited
        );
        assert_eq!(editor.text(), "abd");
        assert_eq!(editor.cursor(), 0);
    }

    #[test]
    fn formula_line_break_is_rejected_through_apply_without_mutation() {
        // 目標欄 5：長公式行下移到短行時夾到行尾；拒絕不得清掉它，
        // 下一次下移仍落在目標欄 5。
        let mut editor = Editor::begin("=12+34\nab\nabcdefgh", false);
        for _ in 0..5 {
            editor.apply(InsertAction::MoveRight, PaneLayout::plain(PANE_W));
        }
        assert_eq!(editor.cursor(), 5);
        assert_eq!(
            editor.apply(InsertAction::MoveDown, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Edited
        );
        assert_eq!(editor.cursor(), 9, "the short line clamps the goal column");
        assert_eq!(
            editor.apply(InsertAction::Newline, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Rejected(RejectReason::FormulaLineBreak)
        );
        assert_eq!(editor.text(), "=12+34\nab\nabcdefgh");
        assert_eq!(editor.cursor(), 9);
        assert_eq!(
            editor.apply(InsertAction::MoveDown, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Edited
        );
        assert_eq!(
            editor.cursor(),
            15,
            "rejection leaves the goal column (5) intact"
        );
        // 空白開頭的公式同樣依 trim 判定；Type 路徑也映射成 Rejected。
        let mut spaced = Editor::begin("  =1", true);
        assert_eq!(
            spaced.apply(InsertAction::Type('\n'), PaneLayout::plain(PANE_W)),
            ApplyOutcome::Rejected(RejectReason::FormulaLineBreak)
        );
        assert_eq!(spaced.text(), "  =1");
        assert_eq!(spaced.cursor(), 4);
        assert_eq!(
            RejectReason::FormulaLineBreak.message(),
            "公式不支援格內換行"
        );
        // 一般多行文字可插入換行。
        let mut plain = Editor::begin("a", true);
        assert_eq!(
            plain.apply(InsertAction::Newline, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Edited
        );
        assert_eq!(plain.text(), "a\n");
        assert_eq!(plain.cursor(), 2);
    }

    // ---- 垂直移動走窗格行（ADR-0058 §11） ----

    #[test]
    fn vertical_move_walks_pane_lines_and_stops_at_the_ends() {
        // 10 字、窗格寬 4：三條窗格行，上下各走一條。
        let mut editor = Editor::begin("abcdefghij", false);
        assert_eq!(
            editor.apply(InsertAction::MoveDown, PaneLayout::plain(4)),
            ApplyOutcome::Edited
        );
        assert_eq!(editor.cursor(), 4, "one pane line down lands on 'e'");
        assert_eq!(
            editor.apply(InsertAction::MoveDown, PaneLayout::plain(4)),
            ApplyOutcome::Edited
        );
        assert_eq!(editor.cursor(), 8);
        // 最後一條窗格行再往下就停在原地。
        assert_eq!(
            editor.apply(InsertAction::MoveDown, PaneLayout::plain(4)),
            ApplyOutcome::Edited
        );
        assert_eq!(editor.cursor(), 8);
        assert_eq!(
            editor.apply(InsertAction::MoveUp, PaneLayout::plain(4)),
            ApplyOutcome::Edited
        );
        assert_eq!(editor.cursor(), 4);
        assert_eq!(
            editor.apply(InsertAction::MoveUp, PaneLayout::plain(4)),
            ApplyOutcome::Edited
        );
        assert_eq!(editor.cursor(), 0);
        assert_eq!(
            editor.apply(InsertAction::MoveUp, PaneLayout::plain(4)),
            ApplyOutcome::Edited
        );
        assert_eq!(editor.cursor(), 0);
    }

    #[test]
    fn vertical_move_clamps_on_a_short_pane_line_and_restores_the_goal() {
        // 目標欄 3：第二條窗格行放得下，第三條（"ij"）夾到行尾，回到長行復原。
        let mut editor = Editor::begin("abcdefghij", false);
        for _ in 0..3 {
            editor.apply(InsertAction::MoveRight, PaneLayout::plain(4));
        }
        assert_eq!(
            editor.apply(InsertAction::MoveDown, PaneLayout::plain(4)),
            ApplyOutcome::Edited
        );
        assert_eq!(
            editor.cursor(),
            7,
            "goal 3 fits inside the second pane line"
        );
        assert_eq!(
            editor.apply(InsertAction::MoveDown, PaneLayout::plain(4)),
            ApplyOutcome::Edited
        );
        assert_eq!(editor.cursor(), 10, "the short last line clamps to its end");
        assert_eq!(
            editor.apply(InsertAction::MoveUp, PaneLayout::plain(4)),
            ApplyOutcome::Edited
        );
        assert_eq!(editor.cursor(), 7, "the goal column is restored");
    }

    #[test]
    fn vertical_move_crosses_hard_breaks_as_pane_lines() {
        // 硬行是窗格行的邊界：下一條硬行的第一條窗格行就是「下一行」。
        let mut editor = Editor::begin("ab\ncdefgh", false);
        assert_eq!(
            editor.apply(InsertAction::MoveDown, PaneLayout::plain(4)),
            ApplyOutcome::Edited
        );
        assert_eq!(editor.cursor(), 3, "down enters the next hard line");
        assert_eq!(
            editor.apply(InsertAction::MoveDown, PaneLayout::plain(4)),
            ApplyOutcome::Edited
        );
        assert_eq!(editor.cursor(), 7, "and its second pane line");
        assert_eq!(
            editor.apply(InsertAction::MoveUp, PaneLayout::plain(4)),
            ApplyOutcome::Edited
        );
        assert_eq!(editor.cursor(), 3);
    }

    #[test]
    fn goal_column_is_kept_across_vertical_moves_and_clamped_on_short_lines() {
        let mut editor = Editor::begin("abcdef\nxy\nabcd", false);
        for _ in 0..4 {
            editor.apply(InsertAction::MoveRight, PaneLayout::plain(PANE_W));
        }
        assert_eq!(editor.cursor(), 4);
        // 第一次垂直移動記下當前顯示欄 4，短行夾到行尾。
        assert_eq!(
            editor.apply(InsertAction::MoveDown, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Edited
        );
        assert_eq!(editor.cursor(), 9, "short line clamps to its end");
        assert_eq!(
            editor.apply(InsertAction::MoveDown, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Edited
        );
        assert_eq!(editor.cursor(), 14, "goal column 4 lands on abcd's end");
        // 連續上移保留目標欄：短行仍夾住，回到長行復原到欄 4。
        assert_eq!(
            editor.apply(InsertAction::MoveUp, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Edited
        );
        assert_eq!(editor.cursor(), 9);
        assert_eq!(
            editor.apply(InsertAction::MoveUp, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Edited
        );
        assert_eq!(
            editor.cursor(),
            4,
            "goal column 4 restored on the long line"
        );
    }

    /// 目標欄 5、游標被短行夾到欄 2：任何水平編輯／移動都必須清掉舊目標欄，
    /// 下一次垂直移動改用當前顯示欄。
    fn editor_clamped_onto_a_short_line() -> Editor {
        let mut editor = Editor::begin("abcdef\nxy\nabcdef", false);
        for _ in 0..5 {
            editor.apply(InsertAction::MoveRight, PaneLayout::plain(PANE_W));
        }
        assert_eq!(
            editor.apply(InsertAction::MoveDown, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Edited
        );
        assert_eq!(editor.cursor(), 9, "goal column 5 clamps to the short line");
        editor
    }

    #[test]
    fn motion_and_edit_actions_clear_the_goal_column() {
        // 舊目標欄 5 若未清除，`Up` 會落在欄 5；清除後改用當前顯示欄。
        let cases: [(InsertAction, usize); 7] = [
            (InsertAction::Type('Z'), 3),
            (InsertAction::Backspace, 1),
            (InsertAction::Delete, 2),
            (InsertAction::MoveLeft, 1),
            (InsertAction::MoveRight, 7),
            (InsertAction::Home, 0),
            (InsertAction::End, 2),
        ];
        for (action, want_up) in cases {
            let mut editor = editor_clamped_onto_a_short_line();
            assert_eq!(
                editor.apply(action, PaneLayout::plain(PANE_W)),
                ApplyOutcome::Edited
            );
            assert_eq!(
                editor.apply(InsertAction::MoveUp, PaneLayout::plain(PANE_W)),
                ApplyOutcome::Edited
            );
            assert_eq!(
                editor.cursor(),
                want_up,
                "{action:?} must clear the goal column before the next upward move"
            );
        }
        // 同一個舊目標欄 5：清除後 `Down` 落在新欄位，而非舊目標的欄 5。
        let down_cases: [(InsertAction, usize); 5] = [
            (InsertAction::Type('Z'), 14),
            (InsertAction::Backspace, 10),
            (InsertAction::MoveLeft, 11),
            (InsertAction::Home, 10),
            (InsertAction::End, 12),
        ];
        for (action, want_down) in down_cases {
            let mut editor = editor_clamped_onto_a_short_line();
            assert_eq!(
                editor.apply(action, PaneLayout::plain(PANE_W)),
                ApplyOutcome::Edited
            );
            assert_eq!(
                editor.apply(InsertAction::MoveDown, PaneLayout::plain(PANE_W)),
                ApplyOutcome::Edited
            );
            assert_eq!(
                editor.cursor(),
                want_down,
                "{action:?} must clear the goal column before the next downward move"
            );
        }
    }

    #[test]
    fn confirm_and_cancel_are_reported_without_ending_the_editor() {
        let mut editor = Editor::begin("=1", true);
        assert_eq!(
            editor.apply(InsertAction::ConfirmStay, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Confirm(ConfirmMove::Stay)
        );
        assert_eq!(
            editor.apply(InsertAction::ConfirmDown, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Confirm(ConfirmMove::Down)
        );
        assert_eq!(
            editor.apply(InsertAction::ConfirmRight, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Confirm(ConfirmMove::Right)
        );
        assert_eq!(editor.text(), "=1", "confirm must not mutate the buffer");
        assert_eq!(
            editor.apply(InsertAction::Cancel, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Cancel
        );
        assert_eq!(editor.text(), "=1", "cancel must leave the drop to the app");
    }

    #[test]
    fn empty_buffer_and_trailing_hard_line_cursor_placement() {
        let mut empty = Editor::begin("", false);
        assert_eq!(
            empty.apply(InsertAction::Home, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Edited
        );
        assert_eq!(empty.cursor(), 0);
        assert_eq!(
            empty.apply(InsertAction::End, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Edited
        );
        assert_eq!(empty.cursor(), 0);
        assert_eq!(
            empty.apply(InsertAction::Backspace, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Edited
        );
        assert_eq!(
            empty.apply(InsertAction::Delete, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Edited
        );
        assert_eq!(empty.text(), "");
        empty.insert('x').expect("plain char");
        assert_eq!(empty.text(), "x");
        assert_eq!(empty.cursor(), 1);

        // 尾端硬換行形成一個空硬行，游標可以停在那裡。
        let mut trailing = Editor::begin("a\n", true);
        assert_eq!(trailing.cursor(), 2);
        assert_eq!(
            trailing.apply(InsertAction::Home, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Edited
        );
        assert_eq!(trailing.cursor(), 2);
        assert_eq!(
            trailing.apply(InsertAction::End, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Edited
        );
        assert_eq!(trailing.cursor(), 2);
        assert_eq!(
            trailing.apply(InsertAction::MoveUp, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Edited
        );
        assert_eq!(trailing.cursor(), 0);
        assert_eq!(
            trailing.apply(InsertAction::End, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Edited
        );
        assert_eq!(trailing.cursor(), 1, "End stops on the hard break");
        assert_eq!(
            trailing.apply(InsertAction::MoveDown, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Edited
        );
        assert_eq!(trailing.cursor(), 2, "empty last hard line stays reachable");
        trailing.insert('b').expect("plain char");
        assert_eq!(trailing.text(), "a\nb");
        assert_eq!(trailing.cursor(), 3);

        // Home/End 在硬換行分隔的行之間移動。
        let mut lines = Editor::begin("ab\ncde", false);
        for _ in 0..4 {
            lines.apply(InsertAction::MoveRight, PaneLayout::plain(PANE_W));
        }
        assert_eq!(lines.cursor(), 4);
        assert_eq!(
            lines.apply(InsertAction::Home, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Edited
        );
        assert_eq!(lines.cursor(), 3);
        assert_eq!(
            lines.apply(InsertAction::End, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Edited
        );
        assert_eq!(lines.cursor(), 6);
        assert_eq!(
            lines.apply(InsertAction::MoveUp, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Edited
        );
        assert_eq!(lines.cursor(), 2, "target column clamps to the line end");
        assert_eq!(
            lines.apply(InsertAction::Home, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Edited
        );
        assert_eq!(lines.cursor(), 0);
        assert_eq!(
            lines.apply(InsertAction::End, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Edited
        );
        assert_eq!(lines.cursor(), 2);
        assert_eq!(
            lines.apply(InsertAction::MoveDown, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Edited
        );
        assert_eq!(lines.cursor(), 5);
    }

    #[test]
    fn editor_has_no_sibling_dependency() {
        let src = include_str!("editor.rs");
        for sibling in ["app", "ui"] {
            for prefix in ["crate::", "super::"] {
                assert!(
                    !src.contains(&format!("{prefix}{sibling}")),
                    "editor.rs must not depend on sibling `{sibling}`"
                );
            }
            assert!(
                !src.contains(&format!("mod {sibling}")),
                "editor.rs must not declare sibling `{sibling}`"
            );
        }
    }

    #[test]
    fn compose_puts_the_insert_on_the_requested_side() {
        assert_eq!(compose("abc", "x", true), "xabc");
        assert_eq!(compose("abc", "x", false), "abcx");
        assert_eq!(compose("", "x", true), "x");
        assert_eq!(compose("abc", "", false), "abc");
        // 插入段可含格內換行；合成不改寫，顯示映射屬渲染層。
        assert_eq!(compose("b", "x\ny", true), "x\nyb");
    }

    // ---- 錨定內容（#109）：錨定內容唯讀，插入段是唯一可編輯區。 ----

    #[test]
    fn begin_anchored_puts_the_cursor_at_the_editable_start() {
        // `i`：錨定內容在插入段之後（After），游標在 0。
        let head = Editor::begin_anchored("abc", AnchorSide::After, 3);
        assert_eq!(head.text(), "abc");
        assert_eq!(head.buffer(), &['a', 'b', 'c']);
        assert_eq!(head.cursor(), 0);
        assert_eq!(head.insert_before(), Some(true));
        assert_eq!(head.inserted_text(), "");

        // `a`：錨定內容在插入段之前（Before），游標在文尾。
        let tail = Editor::begin_anchored("abc", AnchorSide::Before, 3);
        assert_eq!(tail.text(), "abc");
        assert_eq!(tail.cursor(), 3);
        assert_eq!(tail.insert_before(), Some(false));
        assert_eq!(tail.inserted_text(), "");

        // 單格 Insert 沒有錨定區間。
        assert_eq!(Editor::begin("abc", false).insert_before(), None);
        assert_eq!(
            Editor::begin("abc", true).inserted_text(),
            "abc",
            "without an anchored span the whole buffer is editable"
        );
    }

    #[test]
    fn inserted_text_is_only_the_editable_span() {
        // `i`：打的字在前，錨定內容完整保留。
        let mut head = Editor::begin_anchored("abc", AnchorSide::After, 3);
        head.insert('X').expect("plain char");
        head.insert('Y').expect("plain char");
        assert_eq!(head.text(), "XYabc");
        assert_eq!(head.inserted_text(), "XY");

        // `a`：打的字在後，錨定內容完整保留。
        let mut tail = Editor::begin_anchored("abc", AnchorSide::Before, 3);
        tail.insert('X').expect("plain char");
        assert_eq!(tail.text(), "abcX");
        assert_eq!(tail.inserted_text(), "X");

        // 空錨定長度＝與 begin 相同的可編輯整串。
        let empty = Editor::begin_anchored("abc", AnchorSide::Before, 0);
        assert_eq!(empty.inserted_text(), "abc");
    }

    #[test]
    fn anchored_navigation_clamps_to_the_editable_span() {
        // `i`：游標不能往左跨進錨定內容，Backspace/Delete 也不吃它。
        let mut head = Editor::begin_anchored("abc", AnchorSide::After, 3);
        assert_eq!(
            head.apply(InsertAction::MoveLeft, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Edited
        );
        assert_eq!(head.cursor(), 0, "MoveLeft stops at the editable start");
        assert_eq!(
            head.apply(InsertAction::Backspace, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Edited
        );
        assert_eq!(
            head.text(),
            "abc",
            "Backspace must not delete anchored text"
        );
        assert_eq!(
            head.apply(InsertAction::Delete, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Edited
        );
        assert_eq!(head.text(), "abc", "Delete must not delete anchored text");
        head.insert('X').expect("plain char");
        head.insert('Y').expect("plain char");
        assert_eq!(head.text(), "XYabc");
        assert_eq!(
            head.apply(InsertAction::End, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Edited
        );
        assert_eq!(head.cursor(), 2, "End clamps to the editable end");
        assert_eq!(
            head.apply(InsertAction::MoveRight, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Edited
        );
        assert_eq!(head.cursor(), 2, "MoveRight stops at the editable end");
        assert_eq!(
            head.apply(InsertAction::Home, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Edited
        );
        assert_eq!(head.cursor(), 0);
        assert_eq!(
            head.apply(InsertAction::Delete, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Edited
        );
        assert_eq!(head.text(), "Yabc", "Delete removes only the editable span");

        // `a`：游標不能往右跨進錨定內容；Home/End 夾在可編輯區。
        let mut tail = Editor::begin_anchored("abc", AnchorSide::Before, 3);
        assert_eq!(
            tail.apply(InsertAction::MoveRight, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Edited
        );
        assert_eq!(tail.cursor(), 3, "MoveRight stops at the editable end");
        assert_eq!(
            tail.apply(InsertAction::Backspace, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Edited
        );
        assert_eq!(
            tail.text(),
            "abc",
            "Backspace must not delete anchored text"
        );
        tail.insert('X').expect("plain char");
        assert_eq!(tail.text(), "abcX");
        assert_eq!(
            tail.apply(InsertAction::Backspace, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Edited
        );
        assert_eq!(tail.text(), "abc");
        assert_eq!(tail.cursor(), 3);
        assert_eq!(
            tail.apply(InsertAction::Home, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Edited
        );
        assert_eq!(tail.cursor(), 3, "Home clamps to the editable start");
        assert_eq!(
            tail.apply(InsertAction::MoveLeft, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Edited
        );
        assert_eq!(tail.cursor(), 3, "MoveLeft stops at the editable start");

        // 垂直移動同樣夾在可編輯區（錨定內容跨硬行也一樣）。
        let mut multi = Editor::begin_anchored("ab\ncd", AnchorSide::Before, 5);
        assert_eq!(multi.cursor(), 5);
        assert_eq!(
            multi.apply(InsertAction::MoveUp, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Edited
        );
        assert_eq!(multi.cursor(), 5, "MoveUp must not enter anchored text");
        assert_eq!(
            multi.apply(InsertAction::MoveDown, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Edited
        );
        assert_eq!(multi.cursor(), 5, "MoveDown must not enter anchored text");
        let mut head_multi = Editor::begin_anchored("ab\ncd", AnchorSide::After, 5);
        assert_eq!(
            head_multi.apply(InsertAction::MoveDown, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Edited
        );
        assert_eq!(
            head_multi.cursor(),
            0,
            "MoveDown must not enter anchored text"
        );
    }

    #[test]
    fn paint_and_edit_row_include_the_anchored_content() {
        // `i`：畫面是「插入段＋錨定內容」，窗格行與硬行都照合成的整串。
        let mut head = Editor::begin_anchored("abc", AnchorSide::After, 3);
        head.insert('X').expect("plain char");
        let pane = head.paint(PaneLayout::plain(10), 1);
        assert_eq!(pane.lines, vec!["Xabc".to_string()]);
        assert_eq!(pane.cursor, Some(PaneCursor { line: 0, col: 1 }));
        assert_eq!(head.edit_row(2).lines, vec!["Xabc".to_string()]);

        // `a`：錨定內容在前，插入段在後。
        let mut tail = Editor::begin_anchored("abc", AnchorSide::Before, 3);
        tail.insert('X').expect("plain char");
        assert_eq!(
            tail.paint(PaneLayout::plain(10), 1).lines,
            vec!["abcX".to_string()]
        );
        assert_eq!(tail.edit_row(0).lines, vec!["abcX".to_string()]);

        // 錨定內容含硬換行：硬行推導仍以整串為準。
        let mut multiline = Editor::begin_anchored("a\nb", AnchorSide::After, 3);
        multiline.insert('X').expect("plain char");
        assert_eq!(
            multiline.edit_row(0).lines,
            vec!["Xa".to_string(), "b".to_string()]
        );
        let pane = multiline.paint(PaneLayout::plain(10), 2);
        assert_eq!(pane.lines, vec!["Xa".to_string(), "b".to_string()]);
        assert_eq!(pane.cursor, Some(PaneCursor { line: 0, col: 1 }));
    }

    #[test]
    fn anchored_formula_cell_rejects_newline_on_the_tail() {
        // `a` 在公式格：緩衝仍是合成整串，換行拒絕規則與單格逐位元相同。
        let mut editor = Editor::begin_anchored("=A1+1", AnchorSide::Before, 5);
        editor.insert('x').expect("plain char");
        assert_eq!(editor.text(), "=A1+1x");
        assert_eq!(
            editor.apply(InsertAction::Newline, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Rejected(RejectReason::FormulaLineBreak)
        );
        assert_eq!(editor.text(), "=A1+1x");
        assert_eq!(editor.cursor(), 6);
        // `i` 也一樣：合成的整串以 `=` 起頭。
        let mut head = Editor::begin_anchored("=1", AnchorSide::After, 2);
        assert_eq!(
            head.apply(InsertAction::Newline, PaneLayout::plain(PANE_W)),
            ApplyOutcome::Rejected(RejectReason::FormulaLineBreak)
        );
        assert_eq!(head.text(), "=1");
    }
}
