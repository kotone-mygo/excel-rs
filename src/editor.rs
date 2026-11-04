//! 編輯器：Insert 模式的編輯緩衝、文字游標與格內幾何唯一擁有者。
//!
//! 依賴方向 `app → ui → editor → {model, vim, text}`：本模組不認識 `app` 或
//! `ui`，也不知道格位址、活頁簿、模式、狀態訊息、提交、陳舊或未存檔變更。
//! 文字游標不是格游標：它只在緩衝內移動，永不移動選取或格游標。
//!
//! 渲染層只讀取本模組的中性資料：[`Editor::paint`]（截斷頭、可見硬行與游標
//! 格）與 [`Editor::edit_row`]（欄＋硬行量測）；本模組不含任何 ratatui 型別。

use std::ops::Range;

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

/// 渲染層畫編輯格所需的中性資料：溢出用截斷頭 + 可見硬行（ADR-0014）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paint {
    /// 溢出顯示計算用的截斷頭（整個緩衝依欄寬截斷）。
    pub head: String,
    /// 可見硬行（游標附近的垂直窗，依序）。
    pub lines: Vec<PaintLine>,
}

/// 一條可見硬行：文字 +（僅游標行）游標格。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaintLine {
    /// 可見行文字（不含 `⏎` 佔位）。
    pub text: String,
    /// 游標格；非游標行為 `None`。
    pub cursor: Option<CursorCell>,
}

/// 游標格語意：字元索引或硬換行（反白與字形由渲染層決定）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CursorCell {
    /// 游標在 [`PaintLine::text`] 的指定字元索引；`Char(len)` 表示在最後一字之後。
    Char(usize),
    /// 游標停在硬換行上（渲染層畫反白 `⏎`，已保留 1 格寬度）。
    Break,
}

/// Insert 模式編輯器：緩衝字元、文字游標、黏性目標欄與格內幾何的唯一擁有者。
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

    /// 編輯格的 paint：截斷頭、可見硬行與游標格（中性資料，ADR-0014）。
    ///
    /// `width` 為格的可見顯示寬、`height` 為本次要畫的編輯列高。只有游標行
    /// 水平捲動；其他硬行自欄首截斷。`⏎` 佔位保留 1 格寬度，但不出現在
    /// [`PaintLine::text`] 中：游標格以 [`CursorCell::Break`] 表示，字形由
    /// 渲染層繪製。
    pub fn paint(&self, width: usize, height: usize) -> Paint {
        let head = crate::text::split_at_display_width(&self.text(), width).0;
        let ranges = hard_line_ranges(&self.buffer);
        let cursor = self.cursor.min(self.buffer.len());
        let cursor_line = cursor_line(&self.buffer, cursor);
        let (vstart, vend) = vertical_window(ranges.len(), cursor_line, height);
        let mut lines = Vec::with_capacity(vend.saturating_sub(vstart));
        for (idx, &(start, end)) in ranges.iter().enumerate().take(vend).skip(vstart) {
            if idx != cursor_line {
                let text: String = self.buffer[start..end].iter().collect();
                lines.push(PaintLine {
                    text: crate::text::split_at_display_width(&text, width).0,
                    cursor: None,
                });
                continue;
            }
            let mut display: Vec<char> = self.buffer[start..end].to_vec();
            let local = cursor.saturating_sub(start).min(end - start);
            // 游標停在硬換行上：佔位 1 格，讓捲動窗把 `⏎` 算進行寬。
            let on_break = cursor == end && end < self.buffer.len();
            if on_break {
                display.push('⏎');
            }
            let (wstart, wend) = scroll_window(&display, local, width);
            let mut text = String::new();
            for (offset, &ch) in display[wstart..wend].iter().enumerate() {
                // `⏎` 是游標格的呈現，不是行文字；只保留它佔用的寬度。
                if on_break && wstart + offset == local {
                    continue;
                }
                text.push(ch);
            }
            lines.push(PaintLine {
                text,
                cursor: Some(if on_break {
                    CursorCell::Break
                } else {
                    CursorCell::Char(local - wstart)
                }),
            });
        }
        Paint { head, lines }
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

    /// Insert 鍵唯一入口：回傳已編輯／拒絕／確認（方向）／取消。
    pub fn apply(&mut self, action: InsertAction) -> ApplyOutcome {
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
                let goal = self
                    .goal_col
                    .unwrap_or_else(|| cursor_col(&self.buffer, self.cursor));
                self.goal_col = Some(goal);
                self.cursor = move_vertical(&self.buffer, self.cursor, dir, goal);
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

/// 游標所在硬行索引（游標停在 `\n` 上時仍屬該行）。
fn cursor_line(chars: &[char], cursor: usize) -> usize {
    chars[..cursor.min(chars.len())]
        .iter()
        .filter(|&&c| c == '\n')
        .count()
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

/// 游標在硬行內的顯示欄（CJK 以顯示寬計；停在 `\n` 時等於行寬）。
fn cursor_col(chars: &[char], cursor: usize) -> usize {
    let c = cursor.min(chars.len());
    let start = line_start(chars, c);
    chars[start..c]
        .iter()
        .map(|&ch| crate::text::char_display_width(ch))
        .sum()
}

/// 依目標顯示欄找同硬行內最近的合法游標位置（不超過目標，寬字不切半）。
fn cursor_at_col(chars: &[char], line_start: usize, line_end: usize, goal: usize) -> usize {
    let mut used = 0;
    for (i, &ch) in chars.iter().enumerate().take(line_end).skip(line_start) {
        let w = crate::text::char_display_width(ch);
        if used + w > goal {
            return i;
        }
        used += w;
    }
    line_end
}

/// 垂直移動 `dir` 個硬行（-1 上、+1 下），保留目標顯示欄；到邊界回原游標。
fn move_vertical(chars: &[char], cursor: usize, dir: isize, goal: usize) -> usize {
    let c = cursor.min(chars.len());
    let ranges = hard_line_ranges(chars);
    let line = cursor_line(chars, c);
    let target = line as isize + dir;
    if target < 0 || target as usize >= ranges.len() {
        return c;
    }
    let (start, end) = ranges[target as usize];
    cursor_at_col(chars, start, end, goal)
}

/// 格內垂直捲動窗：矮於硬行數時，保證游標行可見（靠近底部時游標置底）。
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

/// 格內捲動可視窗：欄寬不足時回傳 `(start, end)` 使文字游標可見。
///
/// - 量測一律顯示寬（CJK 2、ASCII 1），寬字不切半，與溢出同語義。
/// - 最小位移（左偏）：由 `0` 起找第一個含游標且 `end` 撐到最右的可視窗。
/// - 文末游標預留 1 格空白反白寬；`width == 0` 退化為游標孤位。
fn scroll_window(chars: &[char], cursor: usize, width: usize) -> (usize, usize) {
    let n = chars.len();
    let cursor = cursor.min(n);
    if width == 0 {
        return (cursor, cursor);
    }
    let cw: Vec<usize> = chars
        .iter()
        .map(|c| crate::text::char_display_width(*c))
        .collect();
    let total: usize = cw.iter().sum();
    let need = if cursor == n { total + 1 } else { total };
    if need <= width {
        return (0, n);
    }
    let budget = if cursor == n {
        width.saturating_sub(1)
    } else {
        width
    };
    for start in 0..=cursor {
        let mut used = 0usize;
        let mut end = start;
        while end < n {
            let w = cw[end];
            if end == start && used == 0 && w > budget {
                // 單字再寬也保證游標字本身可見（欄寬 MIN=4 實務不會走到）。
                end += 1;
                break;
            }
            if used + w <= budget {
                used += w;
                end += 1;
            } else {
                break;
            }
        }
        if cursor == n {
            if end == n {
                return (start, end);
            }
        } else if start <= cursor && cursor < end {
            return (start, end);
        }
    }
    // 兜底：游標孤字（理論不可達，防 panic）。
    if cursor < n {
        (cursor, (cursor + 1).min(n))
    } else {
        (n, n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::display_width;

    #[test]
    fn edit_line_navigation_and_vertical_window() {
        let buf: Vec<char> = "abcdef\nxy\nabcd".chars().collect();
        assert_eq!(hard_line_ranges(&buf).len(), 3);
        assert_eq!(
            hard_lines(&buf),
            vec!["abcdef".to_string(), "xy".to_string(), "abcd".to_string()]
        );
        assert_eq!(hard_line_ranges(&buf), vec![(0, 6), (7, 9), (10, 14)]);
        assert_eq!(cursor_line(&buf, 7), 1);
        // 行首/行尾。
        assert_eq!(line_start(&buf, 8), 7);
        assert_eq!(line_end(&buf, 8), 9);
        assert_eq!(line_start(&buf, 12), 10);
        assert_eq!(line_end(&buf, 12), 14);
        // 黏性目標欄：游標在首行第 4 欄，往下短行夾到行尾，再回長行復原。
        assert_eq!(move_vertical(&buf, 4, 1, 4), 9);
        assert_eq!(move_vertical(&buf, 9, 1, 4), 14);
        assert_eq!(move_vertical(&buf, 9, -1, 4), 4);
        // 邊界不動。
        assert_eq!(move_vertical(&buf, 4, -1, 4), 4);
        assert_eq!(move_vertical(&buf, 14, 1, 4), 14);
        // CJK 顯示寬：第 2 欄在「中」之後。
        let cjk: Vec<char> = "中文字\nab".chars().collect();
        assert_eq!(cursor_col(&cjk, 1), 2);
        assert_eq!(move_vertical(&cjk, 1, 1, 2), 6);
        assert_eq!(move_vertical(&cjk, 1, 1, 1), 5);
    }

    #[test]
    fn edit_scroll_keeps_cursor_visible_with_display_width() {
        // 短文全顯。
        let chars: Vec<char> = "hi".chars().collect();
        assert_eq!(scroll_window(&chars, 1, 12), (0, 2));
        // 超寬：游標在尾，左偏最小位移，尾空格預留 1。
        let long: Vec<char> = "hello world long".chars().collect();
        let (s, e) = scroll_window(&long, 16, 12);
        assert!(s <= 16 && 16 - s <= e - s);
        assert_eq!(e, 16);
        // 可視窗顯示寬 + 尾空格 <= 欄寬。
        let slice: String = long[s..e].iter().collect();
        assert!(display_width(&slice) + 1 <= 12);
        // 游標在中段亦可見，且窗含游標。
        let (s2, e2) = scroll_window(&long, 8, 5);
        assert!(s2 <= 8 && 8 < e2);
        let slice2: String = long[s2..e2].iter().collect();
        assert!(display_width(&slice2) <= 5);
        // CJK 不切半：欄寬 5，中文 2 格，窗內不拆字。
        let cjk: Vec<char> = "中文ABCDEF".chars().collect();
        let (s3, e3) = scroll_window(&cjk, 0, 5);
        assert_eq!((s3, e3), (0, 3)); // 中(2)+文(2)+A(1)=5
        // 中段游標的捲動窗顯示寬不超欄寬。
        let (s4, e4) = scroll_window(&long, 8, 5);
        let slice4: String = long[s4..e4].iter().collect();
        assert!(display_width(&slice4) <= 5);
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
        at_head.apply(InsertAction::MoveRight);
        assert_eq!(at_head.edit_row(2), at_tail.edit_row(2));
    }

    // ---- paint（#71）：渲染層只讀中性資料，不碰 ratatui 型別。 ----

    #[test]
    fn paint_single_line_truncates_head_and_keeps_cursor_in_window() {
        // 短緩衝：一行、整行可見、游標是字元索引。
        let short = Editor::begin("hi", false).paint(12, 1);
        assert_eq!(short.head, "hi");
        assert_eq!(
            short.lines,
            vec![PaintLine {
                text: "hi".to_string(),
                cursor: Some(CursorCell::Char(0)),
            }]
        );

        // 超寬緩衝、游標在中段：只有游標行捲動，截斷頭依欄寬切。
        let mut mid = Editor::begin("hello", false);
        for _ in 0..2 {
            mid.apply(InsertAction::MoveRight);
        }
        let paint = mid.paint(4, 1);
        assert_eq!(paint.head, "hell");
        assert_eq!(paint.lines.len(), 1);
        assert_eq!(paint.lines[0].text, "hell");
        assert_eq!(paint.lines[0].cursor, Some(CursorCell::Char(2)));
        assert!(display_width(&paint.lines[0].text) <= 4);

        // 長行中段：最小左偏，游標字仍在窗內。
        let mut tail = Editor::begin("abcdefghij", false);
        for _ in 0..7 {
            tail.apply(InsertAction::MoveRight);
        }
        let paint = tail.paint(4, 1);
        assert_eq!(paint.lines[0].text, "efgh");
        assert_eq!(paint.lines[0].cursor, Some(CursorCell::Char(3)));
        assert!(display_width(&paint.lines[0].text) <= 4);
    }

    #[test]
    fn paint_cursor_on_hard_break_reserves_one_cell() {
        let mut editor = Editor::begin("a\nb", false);
        assert_eq!(editor.apply(InsertAction::MoveRight), ApplyOutcome::Edited);
        for width in [1usize, 2, 10] {
            let paint = editor.paint(width, 2);
            assert_eq!(paint.lines.len(), 2);
            assert_eq!(paint.lines[0].cursor, Some(CursorCell::Break));
            assert!(!paint.lines[0].text.contains('⏎'));
            assert!(
                display_width(&paint.lines[0].text) + 1 <= width,
                "the break glyph must fit inside width {width}"
            );
            assert_eq!(paint.lines[1].text, "b");
            assert_eq!(paint.lines[1].cursor, None);
        }
        assert_eq!(editor.paint(1, 2).lines[0].text, "");
        assert_eq!(editor.paint(2, 2).lines[0].text, "a");
        assert_eq!(editor.paint(10, 2).lines[0].text, "a");

        // CJK 寬字 + 硬換行：寬 3 時「中」與 `⏎` 剛好佔滿。
        let mut cjk = Editor::begin("中\n", false);
        cjk.apply(InsertAction::MoveRight);
        let paint = cjk.paint(3, 1);
        assert_eq!(paint.lines[0].text, "中");
        assert_eq!(paint.lines[0].cursor, Some(CursorCell::Break));
        assert!(display_width(&paint.lines[0].text) + 1 <= 3);
    }

    #[test]
    fn paint_cursor_at_end_of_buffer_is_past_the_last_char() {
        let editor = Editor::begin("abc", true);
        for width in [3usize, 5, 10] {
            let paint = editor.paint(width, 1);
            assert_eq!(paint.lines.len(), 1);
            let line = &paint.lines[0];
            assert_eq!(
                line.cursor,
                Some(CursorCell::Char(line.text.chars().count()))
            );
            assert!(display_width(&line.text) + 1 <= width);
        }
        // 寬度不足：窗向左捲動，尾端仍預留 1 格反白空白。
        assert_eq!(editor.paint(3, 1).lines[0].text, "bc");

        // 空緩衝：一個空硬行，游標格在行尾（渲染層畫反白空白）。
        let empty = Editor::begin("", false).paint(5, 1);
        assert_eq!(empty.head, "");
        assert_eq!(empty.lines.len(), 1);
        assert_eq!(empty.lines[0].text, "");
        assert_eq!(empty.lines[0].cursor, Some(CursorCell::Char(0)));
    }

    #[test]
    fn paint_cjk_window_never_splits_wide_chars() {
        // 游標在中段：窗以顯示寬捲動，游標格是字元索引而非顯示欄。
        let mut mid = Editor::begin("中文字AB", false);
        for _ in 0..2 {
            mid.apply(InsertAction::MoveRight);
        }
        let paint = mid.paint(5, 1);
        assert_eq!(paint.lines[0].text, "文字A");
        assert_eq!(paint.lines[0].cursor, Some(CursorCell::Char(1)));
        assert_eq!(display_width(&paint.lines[0].text), 5);

        // 文末：窗只含塞得下的完整寬字，並保留 1 格反白寬。
        let end = Editor::begin("中文字", true).paint(5, 1);
        assert_eq!(end.lines[0].text, "文字");
        assert_eq!(end.lines[0].cursor, Some(CursorCell::Char(2)));
        assert!(display_width(&end.lines[0].text) + 1 <= 5);
    }

    #[test]
    fn paint_vertical_window_keeps_the_cursor_line_visible() {
        // 5 個硬行、高 2、游標在第 4 行（d）：顯示 c、d（游標置底），首行離屏。
        let mut editor = Editor::begin("a\nb\ncccdef\nd\ne", false);
        for _ in 0..11 {
            editor.apply(InsertAction::MoveRight);
        }
        let paint = editor.paint(3, 2);
        assert_eq!(
            paint.lines,
            vec![
                PaintLine {
                    text: "ccc".to_string(),
                    cursor: None,
                },
                PaintLine {
                    text: "d".to_string(),
                    cursor: Some(CursorCell::Char(0)),
                },
            ]
        );
        assert!(!paint.lines.iter().any(|line| line.text == "a"));
    }

    #[test]
    fn paint_trailing_hard_break_is_an_empty_line_the_cursor_can_stand_on() {
        let paint = Editor::begin("a\n", true).paint(10, 2);
        assert_eq!(paint.lines.len(), 2);
        assert_eq!(paint.lines[0].text, "a");
        assert_eq!(paint.lines[0].cursor, None);
        assert_eq!(paint.lines[1].text, "");
        assert_eq!(paint.lines[1].cursor, Some(CursorCell::Char(0)));
        assert_eq!(paint.head, "a\n");
    }

    #[test]
    fn paint_degenerate_width_does_not_panic() {
        let paint = Editor::begin("abc", false).paint(0, 0);
        assert_eq!(paint.head, "");
        assert_eq!(paint.lines.len(), 1);
        assert!(
            paint.lines[0].text.is_empty(),
            "zero width shows no line text"
        );

        let empty = Editor::begin("", false).paint(0, 0);
        assert_eq!(empty.lines.len(), 1);
        assert!(empty.lines[0].text.is_empty());
        assert_eq!(empty.lines[0].cursor, Some(CursorCell::Char(0)));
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
        multiline.apply(InsertAction::MoveRight);
        assert_eq!(multiline.text_before_cursor(), "a");
        multiline.apply(InsertAction::MoveRight);
        assert_eq!(multiline.text_before_cursor(), "a\n");
        multiline.apply(InsertAction::End);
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
        editor.apply(InsertAction::MoveRight);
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
        assert_eq!(editor.apply(InsertAction::MoveLeft), ApplyOutcome::Edited);
        assert_eq!(editor.cursor(), 4);
        assert_eq!(editor.apply(InsertAction::Backspace), ApplyOutcome::Edited);
        assert_eq!(editor.text(), "ab\nd");
        assert_eq!(editor.cursor(), 3);
        // 文末 Delete 為 no-op。
        assert_eq!(editor.apply(InsertAction::MoveRight), ApplyOutcome::Edited);
        assert_eq!(editor.cursor(), 4);
        assert_eq!(editor.apply(InsertAction::Delete), ApplyOutcome::Edited);
        assert_eq!(editor.text(), "ab\nd");
        assert_eq!(editor.cursor(), 4);
        // 游標移到硬換行上 Delete，兩行合併。
        assert_eq!(editor.apply(InsertAction::Home), ApplyOutcome::Edited);
        assert_eq!(editor.cursor(), 3);
        assert_eq!(editor.apply(InsertAction::MoveLeft), ApplyOutcome::Edited);
        assert_eq!(editor.cursor(), 2);
        assert_eq!(editor.apply(InsertAction::Delete), ApplyOutcome::Edited);
        assert_eq!(editor.text(), "abd");
        assert_eq!(editor.cursor(), 2);
        // 右界夾取；左界 Backspace 為 no-op。
        assert_eq!(editor.apply(InsertAction::End), ApplyOutcome::Edited);
        assert_eq!(editor.cursor(), 3);
        assert_eq!(editor.apply(InsertAction::MoveRight), ApplyOutcome::Edited);
        assert_eq!(editor.cursor(), 3);
        assert_eq!(editor.apply(InsertAction::Home), ApplyOutcome::Edited);
        assert_eq!(editor.cursor(), 0);
        assert_eq!(editor.apply(InsertAction::Backspace), ApplyOutcome::Edited);
        assert_eq!(editor.text(), "abd");
        assert_eq!(editor.cursor(), 0);
    }

    #[test]
    fn formula_line_break_is_rejected_through_apply_without_mutation() {
        // 目標欄 5：長公式行下移到短行時夾到行尾；拒絕不得清掉它，
        // 下一次下移仍落在目標欄 5。
        let mut editor = Editor::begin("=12+34\nab\nabcdefgh", false);
        for _ in 0..5 {
            editor.apply(InsertAction::MoveRight);
        }
        assert_eq!(editor.cursor(), 5);
        assert_eq!(editor.apply(InsertAction::MoveDown), ApplyOutcome::Edited);
        assert_eq!(editor.cursor(), 9, "the short line clamps the goal column");
        assert_eq!(
            editor.apply(InsertAction::Newline),
            ApplyOutcome::Rejected(RejectReason::FormulaLineBreak)
        );
        assert_eq!(editor.text(), "=12+34\nab\nabcdefgh");
        assert_eq!(editor.cursor(), 9);
        assert_eq!(editor.apply(InsertAction::MoveDown), ApplyOutcome::Edited);
        assert_eq!(
            editor.cursor(),
            15,
            "rejection leaves the goal column (5) intact"
        );
        // 空白開頭的公式同樣依 trim 判定；Type 路徑也映射成 Rejected。
        let mut spaced = Editor::begin("  =1", true);
        assert_eq!(
            spaced.apply(InsertAction::Type('\n')),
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
        assert_eq!(plain.apply(InsertAction::Newline), ApplyOutcome::Edited);
        assert_eq!(plain.text(), "a\n");
        assert_eq!(plain.cursor(), 2);
    }

    #[test]
    fn goal_column_is_kept_across_vertical_moves_and_clamped_on_short_lines() {
        let mut editor = Editor::begin("abcdef\nxy\nabcd", false);
        for _ in 0..4 {
            editor.apply(InsertAction::MoveRight);
        }
        assert_eq!(editor.cursor(), 4);
        // 第一次垂直移動記下當前顯示欄 4，短行夾到行尾。
        assert_eq!(editor.apply(InsertAction::MoveDown), ApplyOutcome::Edited);
        assert_eq!(editor.cursor(), 9, "short line clamps to its end");
        assert_eq!(editor.apply(InsertAction::MoveDown), ApplyOutcome::Edited);
        assert_eq!(editor.cursor(), 14, "goal column 4 lands on abcd's end");
        // 連續上移保留目標欄：短行仍夾住，回到長行復原到欄 4。
        assert_eq!(editor.apply(InsertAction::MoveUp), ApplyOutcome::Edited);
        assert_eq!(editor.cursor(), 9);
        assert_eq!(editor.apply(InsertAction::MoveUp), ApplyOutcome::Edited);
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
            editor.apply(InsertAction::MoveRight);
        }
        assert_eq!(editor.apply(InsertAction::MoveDown), ApplyOutcome::Edited);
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
            assert_eq!(editor.apply(action), ApplyOutcome::Edited);
            assert_eq!(editor.apply(InsertAction::MoveUp), ApplyOutcome::Edited);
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
            assert_eq!(editor.apply(action), ApplyOutcome::Edited);
            assert_eq!(editor.apply(InsertAction::MoveDown), ApplyOutcome::Edited);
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
            editor.apply(InsertAction::ConfirmStay),
            ApplyOutcome::Confirm(ConfirmMove::Stay)
        );
        assert_eq!(
            editor.apply(InsertAction::ConfirmDown),
            ApplyOutcome::Confirm(ConfirmMove::Down)
        );
        assert_eq!(
            editor.apply(InsertAction::ConfirmRight),
            ApplyOutcome::Confirm(ConfirmMove::Right)
        );
        assert_eq!(editor.text(), "=1", "confirm must not mutate the buffer");
        assert_eq!(editor.apply(InsertAction::Cancel), ApplyOutcome::Cancel);
        assert_eq!(editor.text(), "=1", "cancel must leave the drop to the app");
    }

    #[test]
    fn empty_buffer_and_trailing_hard_line_cursor_placement() {
        let mut empty = Editor::begin("", false);
        assert_eq!(empty.apply(InsertAction::Home), ApplyOutcome::Edited);
        assert_eq!(empty.cursor(), 0);
        assert_eq!(empty.apply(InsertAction::End), ApplyOutcome::Edited);
        assert_eq!(empty.cursor(), 0);
        assert_eq!(empty.apply(InsertAction::Backspace), ApplyOutcome::Edited);
        assert_eq!(empty.apply(InsertAction::Delete), ApplyOutcome::Edited);
        assert_eq!(empty.text(), "");
        empty.insert('x').expect("plain char");
        assert_eq!(empty.text(), "x");
        assert_eq!(empty.cursor(), 1);

        // 尾端硬換行形成一個空硬行，游標可以停在那裡。
        let mut trailing = Editor::begin("a\n", true);
        assert_eq!(trailing.cursor(), 2);
        assert_eq!(trailing.apply(InsertAction::Home), ApplyOutcome::Edited);
        assert_eq!(trailing.cursor(), 2);
        assert_eq!(trailing.apply(InsertAction::End), ApplyOutcome::Edited);
        assert_eq!(trailing.cursor(), 2);
        assert_eq!(trailing.apply(InsertAction::MoveUp), ApplyOutcome::Edited);
        assert_eq!(trailing.cursor(), 0);
        assert_eq!(trailing.apply(InsertAction::End), ApplyOutcome::Edited);
        assert_eq!(trailing.cursor(), 1, "End stops on the hard break");
        assert_eq!(trailing.apply(InsertAction::MoveDown), ApplyOutcome::Edited);
        assert_eq!(trailing.cursor(), 2, "empty last hard line stays reachable");
        trailing.insert('b').expect("plain char");
        assert_eq!(trailing.text(), "a\nb");
        assert_eq!(trailing.cursor(), 3);

        // Home/End 在硬換行分隔的行之間移動。
        let mut lines = Editor::begin("ab\ncde", false);
        for _ in 0..4 {
            lines.apply(InsertAction::MoveRight);
        }
        assert_eq!(lines.cursor(), 4);
        assert_eq!(lines.apply(InsertAction::Home), ApplyOutcome::Edited);
        assert_eq!(lines.cursor(), 3);
        assert_eq!(lines.apply(InsertAction::End), ApplyOutcome::Edited);
        assert_eq!(lines.cursor(), 6);
        assert_eq!(lines.apply(InsertAction::MoveUp), ApplyOutcome::Edited);
        assert_eq!(lines.cursor(), 2, "target column clamps to the line end");
        assert_eq!(lines.apply(InsertAction::Home), ApplyOutcome::Edited);
        assert_eq!(lines.cursor(), 0);
        assert_eq!(lines.apply(InsertAction::End), ApplyOutcome::Edited);
        assert_eq!(lines.cursor(), 2);
        assert_eq!(lines.apply(InsertAction::MoveDown), ApplyOutcome::Edited);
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
        assert_eq!(head.apply(InsertAction::MoveLeft), ApplyOutcome::Edited);
        assert_eq!(head.cursor(), 0, "MoveLeft stops at the editable start");
        assert_eq!(head.apply(InsertAction::Backspace), ApplyOutcome::Edited);
        assert_eq!(
            head.text(),
            "abc",
            "Backspace must not delete anchored text"
        );
        assert_eq!(head.apply(InsertAction::Delete), ApplyOutcome::Edited);
        assert_eq!(head.text(), "abc", "Delete must not delete anchored text");
        head.insert('X').expect("plain char");
        head.insert('Y').expect("plain char");
        assert_eq!(head.text(), "XYabc");
        assert_eq!(head.apply(InsertAction::End), ApplyOutcome::Edited);
        assert_eq!(head.cursor(), 2, "End clamps to the editable end");
        assert_eq!(head.apply(InsertAction::MoveRight), ApplyOutcome::Edited);
        assert_eq!(head.cursor(), 2, "MoveRight stops at the editable end");
        assert_eq!(head.apply(InsertAction::Home), ApplyOutcome::Edited);
        assert_eq!(head.cursor(), 0);
        assert_eq!(head.apply(InsertAction::Delete), ApplyOutcome::Edited);
        assert_eq!(head.text(), "Yabc", "Delete removes only the editable span");

        // `a`：游標不能往右跨進錨定內容；Home/End 夾在可編輯區。
        let mut tail = Editor::begin_anchored("abc", AnchorSide::Before, 3);
        assert_eq!(tail.apply(InsertAction::MoveRight), ApplyOutcome::Edited);
        assert_eq!(tail.cursor(), 3, "MoveRight stops at the editable end");
        assert_eq!(tail.apply(InsertAction::Backspace), ApplyOutcome::Edited);
        assert_eq!(
            tail.text(),
            "abc",
            "Backspace must not delete anchored text"
        );
        tail.insert('X').expect("plain char");
        assert_eq!(tail.text(), "abcX");
        assert_eq!(tail.apply(InsertAction::Backspace), ApplyOutcome::Edited);
        assert_eq!(tail.text(), "abc");
        assert_eq!(tail.cursor(), 3);
        assert_eq!(tail.apply(InsertAction::Home), ApplyOutcome::Edited);
        assert_eq!(tail.cursor(), 3, "Home clamps to the editable start");
        assert_eq!(tail.apply(InsertAction::MoveLeft), ApplyOutcome::Edited);
        assert_eq!(tail.cursor(), 3, "MoveLeft stops at the editable start");

        // 垂直移動同樣夾在可編輯區（錨定內容跨硬行也一樣）。
        let mut multi = Editor::begin_anchored("ab\ncd", AnchorSide::Before, 5);
        assert_eq!(multi.cursor(), 5);
        assert_eq!(multi.apply(InsertAction::MoveUp), ApplyOutcome::Edited);
        assert_eq!(multi.cursor(), 5, "MoveUp must not enter anchored text");
        assert_eq!(multi.apply(InsertAction::MoveDown), ApplyOutcome::Edited);
        assert_eq!(multi.cursor(), 5, "MoveDown must not enter anchored text");
        let mut head_multi = Editor::begin_anchored("ab\ncd", AnchorSide::After, 5);
        assert_eq!(
            head_multi.apply(InsertAction::MoveDown),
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
        // `i`：畫面是「插入段＋錨定內容」，截斷頭與硬行都照合成的整串。
        let mut head = Editor::begin_anchored("abc", AnchorSide::After, 3);
        head.insert('X').expect("plain char");
        let paint = head.paint(10, 1);
        assert_eq!(paint.head, "Xabc");
        assert_eq!(
            paint.lines,
            vec![PaintLine {
                text: "Xabc".to_string(),
                cursor: Some(CursorCell::Char(1)),
            }]
        );
        assert_eq!(head.edit_row(2).lines, vec!["Xabc".to_string()]);

        // `a`：錨定內容在前，插入段在後。
        let mut tail = Editor::begin_anchored("abc", AnchorSide::Before, 3);
        tail.insert('X').expect("plain char");
        assert_eq!(tail.paint(10, 1).head, "abcX");
        assert_eq!(tail.paint(10, 1).lines[0].text, "abcX");
        assert_eq!(tail.edit_row(0).lines, vec!["abcX".to_string()]);

        // 錨定內容含硬換行：硬行推導仍以整串為準。
        let mut multiline = Editor::begin_anchored("a\nb", AnchorSide::After, 3);
        multiline.insert('X').expect("plain char");
        assert_eq!(
            multiline.edit_row(0).lines,
            vec!["Xa".to_string(), "b".to_string()]
        );
        let paint = multiline.paint(10, 2);
        assert_eq!(paint.lines.len(), 2);
        assert_eq!(paint.lines[0].text, "Xa");
        assert_eq!(paint.lines[1].text, "b");
    }

    #[test]
    fn anchored_formula_cell_rejects_newline_on_the_tail() {
        // `a` 在公式格：緩衝仍是合成整串，換行拒絕規則與單格逐位元相同。
        let mut editor = Editor::begin_anchored("=A1+1", AnchorSide::Before, 5);
        editor.insert('x').expect("plain char");
        assert_eq!(editor.text(), "=A1+1x");
        assert_eq!(
            editor.apply(InsertAction::Newline),
            ApplyOutcome::Rejected(RejectReason::FormulaLineBreak)
        );
        assert_eq!(editor.text(), "=A1+1x");
        assert_eq!(editor.cursor(), 6);
        // `i` 也一樣：合成的整串以 `=` 起頭。
        let mut head = Editor::begin_anchored("=1", AnchorSide::After, 2);
        assert_eq!(
            head.apply(InsertAction::Newline),
            ApplyOutcome::Rejected(RejectReason::FormulaLineBreak)
        );
        assert_eq!(head.text(), "=1");
    }
}
