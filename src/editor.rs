//! 編輯器：Insert 模式的編輯緩衝、文字游標與格內幾何唯一擁有者。
//!
//! 依賴方向 `app → ui → editor → {model, vim, text}`：本模組不認識 `app` 或
//! `ui`，也不知道格位址、活頁簿、模式、狀態訊息、提交、陳舊或未存檔變更。
//! 文字游標不是格游標：它只在緩衝內移動，永不移動選取或格游標。
//!
//! #70 的渲染層仍暫時以 `buffer()`／`cursor()` 讀取，繪製切換留給 #71；
//! 本模組因此只提供緩衝、游標與幾何，不含任何 ratatui 型別。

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

/// 編輯緩衝的硬行數（至少 1；尾端 `\n` 也形成一個空硬行）。
pub(crate) fn hard_line_count(chars: &[char]) -> usize {
    hard_line_ranges(chars).len()
}

/// 依 `\n` 切出硬行（保留尾端空行），供多行編輯與列高量測。
pub(crate) fn hard_lines(chars: &[char]) -> Vec<String> {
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
        assert_eq!(hard_line_count(&buf), 3);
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
}
