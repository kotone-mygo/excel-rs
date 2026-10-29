//! 編輯器：Insert 模式的編輯緩衝、文字游標與格內幾何唯一擁有者。
//!
//! 依賴方向 `app → ui → editor → {model, vim, text}`：本模組不認識 `app` 或
//! `ui`，也不知道格位址、活頁簿、模式、狀態訊息、提交、陳舊或未存檔變更。
//! 文字游標不是格游標：它只在緩衝內移動，永不移動選取或格游標。
//!
//! #70 的渲染層仍暫時以 `buffer()`／`cursor()` 讀取，繪製切換留給 #71；
//! 本模組因此只提供緩衝、游標與幾何，不含任何 ratatui 型別。

use crate::vim::InsertAction;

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

/// Insert 模式編輯器：緩衝字元、文字游標、黏性目標欄與格內幾何的唯一擁有者。
///
/// 唯一建構子是 [`Editor::begin`]；確認由 app 讀取 [`Editor::text`] 後經提交
/// 接縫落格再丟棄，取消直接丟棄——刻意沒有消耗式的收尾方法（ADR-0014）。
pub struct Editor {
    /// 編輯緩衝（字元列）。
    pub(crate) buffer: Vec<char>,
    /// 文字游標（字元索引 `0..=len`）。
    pub(crate) cursor: usize,
    /// 垂直移動的黏性目標顯示欄（水平移動／輸入後清除）。
    pub(crate) goal_col: Option<usize>,
}

impl Editor {
    /// 由格文字與插入點建立編輯器；`at_end` 決定文字游標在文尾或文首。
    pub fn begin(text: &str, at_end: bool) -> Editor {
        let buffer: Vec<char> = text.chars().collect();
        Editor {
            cursor: if at_end { buffer.len() } else { 0 },
            buffer,
            goal_col: None,
        }
    }

    /// 緩衝文字。
    pub fn text(&self) -> String {
        self.buffer.iter().collect()
    }

    /// 緩衝字元（過渡期渲染層唯讀存取；#71 切換繪製後收斂）。
    pub fn buffer(&self) -> &[char] {
        &self.buffer
    }

    /// 文字游標（字元索引）。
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
                ApplyOutcome::Edited
            }
            InsertAction::MoveRight => {
                self.goal_col = None;
                self.cursor = (self.cursor + 1).min(self.buffer.len());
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
                ApplyOutcome::Edited
            }
            InsertAction::Home => {
                self.goal_col = None;
                self.cursor = line_start(&self.buffer, self.cursor);
                ApplyOutcome::Edited
            }
            InsertAction::End => {
                self.goal_col = None;
                self.cursor = line_end(&self.buffer, self.cursor);
                ApplyOutcome::Edited
            }
            InsertAction::Backspace => {
                self.goal_col = None;
                if self.cursor > 0 {
                    self.cursor -= 1;
                    self.buffer.remove(self.cursor);
                }
                ApplyOutcome::Edited
            }
            InsertAction::Delete => {
                self.goal_col = None;
                if self.cursor < self.buffer.len() {
                    self.buffer.remove(self.cursor);
                }
                ApplyOutcome::Edited
            }
            InsertAction::Newline => match self.insert('\n') {
                Ok(()) => ApplyOutcome::Edited,
                Err(reason) => ApplyOutcome::Rejected(reason),
            },
            InsertAction::ConfirmStay => ApplyOutcome::Confirm(ConfirmMove::Stay),
            InsertAction::ConfirmDown => ApplyOutcome::Confirm(ConfirmMove::Down),
            InsertAction::ConfirmRight => ApplyOutcome::Confirm(ConfirmMove::Right),
            InsertAction::Cancel => ApplyOutcome::Cancel,
        }
    }
}

/// 所有硬行的 `(start, end)`；`end` 不含 `\n`。尾端 `\n` 也形成一個空硬行。
pub(crate) fn hard_line_ranges(chars: &[char]) -> Vec<(usize, usize)> {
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
pub(crate) fn cursor_line(chars: &[char], cursor: usize) -> usize {
    chars[..cursor.min(chars.len())]
        .iter()
        .filter(|&&c| c == '\n')
        .count()
}

/// 游標所在硬行的起點（字元索引）。
pub(crate) fn line_start(chars: &[char], cursor: usize) -> usize {
    let c = cursor.min(chars.len());
    chars[..c]
        .iter()
        .rposition(|&ch| ch == '\n')
        .map_or(0, |i| i + 1)
}

/// 游標所在硬行的終點（不含 `\n`）。
pub(crate) fn line_end(chars: &[char], cursor: usize) -> usize {
    let start = line_start(chars, cursor);
    chars[start..]
        .iter()
        .position(|&ch| ch == '\n')
        .map_or(chars.len(), |i| start + i)
}

/// 游標在硬行內的顯示欄（CJK 以顯示寬計；停在 `\n` 時等於行寬）。
pub(crate) fn cursor_col(chars: &[char], cursor: usize) -> usize {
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
pub(crate) fn move_vertical(chars: &[char], cursor: usize, dir: isize, goal: usize) -> usize {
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
pub(crate) fn vertical_window(n: usize, cursor_line: usize, height: usize) -> (usize, usize) {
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
pub(crate) fn scroll_window(chars: &[char], cursor: usize, width: usize) -> (usize, usize) {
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
    use crate::text::{display_width, split_at_display_width};

    /// 測試輔助：以幾何函式重現渲染層 `edit_lines_scrolled` 的行文字
    /// （游標在文末時渲染層多畫一格反白空白）。
    fn rendered_lines(chars: &[char], cursor: usize, width: usize, height: usize) -> Vec<String> {
        let ranges = hard_line_ranges(chars);
        let cursor = cursor.min(chars.len());
        let cursor_line = cursor_line(chars, cursor);
        let (vstart, vend) = vertical_window(ranges.len(), cursor_line, height);
        let mut out = Vec::new();
        for (idx, &(start, end)) in ranges.iter().enumerate().take(vend).skip(vstart) {
            if idx == cursor_line {
                let mut display: Vec<char> = chars[start..end].to_vec();
                let local = cursor.saturating_sub(start).min(end - start);
                if cursor == end && end < chars.len() {
                    display.push('⏎');
                }
                let (s, e) = scroll_window(&display, local, width);
                let mut text: String = display[s..e].iter().collect();
                if local >= display.len() {
                    text.push(' ');
                }
                out.push(text);
            } else {
                let text: String = chars[start..end].iter().collect();
                let (head, _) = split_at_display_width(&text, width);
                out.push(head);
            }
        }
        out
    }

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
        // 多行渲染：游標在第 1 行時，垂直窗顯示前 2 行。
        assert_eq!(rendered_lines(&buf, 7, 10, 2), vec!["abcdef", "xy"]);
        // 游標停在 `\n` 上：行尾顯示 `⏎`。
        let newline: Vec<char> = "a\nb".chars().collect();
        assert_eq!(rendered_lines(&newline, 1, 10, 2), vec!["a⏎", "b"]);
        // 尾端 `\n`：游標在最後空行，顯示反白空白。
        let trailing: Vec<char> = "a\n".chars().collect();
        assert_eq!(rendered_lines(&trailing, 2, 10, 2), vec!["a", " "]);
        // 5 行、高 2、游標在第 4 行：顯示第 3、4 行（游標置底）。
        let many: Vec<char> = "a\nb\nc\nd\ne".chars().collect();
        assert_eq!(rendered_lines(&many, 6, 10, 2), vec!["c", "d"]);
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

    // ---- Editor 狀態擁有者（#70）：先釘住表徵，再改 app。 ----

    #[test]
    fn begin_sets_text_cursor_and_no_goal_column() {
        let head = Editor::begin("abc", false);
        assert_eq!(head.text(), "abc");
        assert_eq!(head.buffer(), &['a', 'b', 'c']);
        assert_eq!(head.cursor(), 0);
        assert_eq!(
            head.goal_col, None,
            "begin must start without a goal column"
        );

        let tail = Editor::begin("abc", true);
        assert_eq!(tail.text(), "abc");
        assert_eq!(tail.cursor(), 3);
        assert_eq!(tail.goal_col, None);

        let empty = Editor::begin("", false);
        assert_eq!(empty.text(), "");
        assert_eq!(empty.buffer(), &[]);
        assert_eq!(empty.cursor(), 0);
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
        assert_eq!(formula.goal_col, None);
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
        let mut editor = Editor::begin("=1+1", true);
        // 第一次垂直移動記下目標顯示欄；拒絕不得動它。
        assert_eq!(editor.apply(InsertAction::MoveUp), ApplyOutcome::Edited);
        assert_eq!(editor.goal_col, Some(4));
        assert_eq!(
            editor.apply(InsertAction::Newline),
            ApplyOutcome::Rejected(RejectReason::FormulaLineBreak)
        );
        assert_eq!(editor.text(), "=1+1");
        assert_eq!(editor.cursor(), 4);
        assert_eq!(editor.goal_col, Some(4), "rejection leaves the goal column");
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
        assert_eq!(editor.apply(InsertAction::MoveDown), ApplyOutcome::Edited);
        assert_eq!(editor.cursor(), 9, "short line clamps to its end");
        assert_eq!(editor.apply(InsertAction::MoveDown), ApplyOutcome::Edited);
        assert_eq!(editor.cursor(), 14, "goal column 4 lands on abcd's end");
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
    fn editor_with_stale_goal() -> Editor {
        let mut editor = Editor::begin("abcdef\nxy", false);
        for _ in 0..5 {
            editor.apply(InsertAction::MoveRight);
        }
        assert_eq!(editor.apply(InsertAction::MoveDown), ApplyOutcome::Edited);
        assert_eq!(editor.cursor(), 9);
        assert_eq!(editor.goal_col, Some(5));
        editor
    }

    #[test]
    fn motion_and_edit_actions_clear_the_goal_column() {
        let cases: [(InsertAction, usize); 7] = [
            (InsertAction::Type('Z'), 3),
            (InsertAction::Backspace, 1),
            (InsertAction::Delete, 2),
            (InsertAction::MoveLeft, 1),
            (InsertAction::MoveRight, 2),
            (InsertAction::Home, 0),
            (InsertAction::End, 2),
        ];
        for (action, want_up) in cases {
            let mut editor = editor_with_stale_goal();
            assert_eq!(editor.apply(action), ApplyOutcome::Edited);
            assert_eq!(editor.apply(InsertAction::MoveUp), ApplyOutcome::Edited);
            assert_eq!(
                editor.cursor(),
                want_up,
                "{action:?} must clear the goal column before the next vertical move"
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
}
