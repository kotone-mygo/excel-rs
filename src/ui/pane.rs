//! 編輯窗格到畫面格子的切片（ADR-0058）。
//!
//! `editor` 交出 [`crate::editor::Pane`]（可見窗格行與文字游標，已折行、已
//! 垂直捲動）；本模組把每一條窗格行依窗格欄寬切成每欄一段，回答「這一欄在
//! 這幾條畫面列上要放什麼字」與「文字游標落在哪一欄、哪一個字元」。
//!
//! 窗格行與畫面列的對應不在這裡：它要各繪製列的顯示列高，屬 `ui::draw` 的
//! 每幀排版。本模組只做欄向切片，純函式、不碰 ratatui 型別。
//!
//! 依賴方向：只依 `editor::Pane` 與共用 `text`，不依 `app` 或 `ui` 其餘模組。

use crate::editor::Pane;
use crate::text::{char_display_width, display_width, split_at_display_width};

/// 當幀編輯窗格的切片：每條窗格行 × 每個窗格欄，外加游標落點。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaneSlices {
    /// [窗格行][窗格欄] 的文字；每段都是原窗格行的連續切片。
    cells: Vec<Vec<String>>,
    /// 每條窗格行蓋到第幾欄（不含）：文字沒碰到的欄不蓋，鄰格看得到自己的內容。
    reaches: Vec<usize>,
    /// 文字游標：(窗格行, 窗格欄, 該欄切片內的字元索引)。
    cursor: Option<(usize, usize, usize)>,
}

impl PaneSlices {
    /// 依窗格各欄的顯示寬把每條窗格行切成每欄一段。
    ///
    /// `widths` 依左到右排列，是窗格覆蓋的可見欄寬（不合併、不含分割線欄）。
    /// 文字比欄寬短時後面的欄得到空字串：被窗格蓋住的格一律以切片取代，
    /// 不得露出自己的內容。
    pub fn new(pane: &Pane, widths: &[u16]) -> PaneSlices {
        let caret = pane.cursor.map(|cursor| {
            let line = pane.lines.get(cursor.line).map_or("", String::as_str);
            let prefix: String = line.chars().take(cursor.col).collect();
            (cursor.line, display_width(&prefix))
        });
        let mut cells = Vec::with_capacity(pane.lines.len());
        let mut reaches = Vec::with_capacity(pane.lines.len());
        let mut found = None;
        for (line, text) in pane.lines.iter().enumerate() {
            let mut row = Vec::with_capacity(widths.len());
            let mut rest = text.clone();
            let mut start = 0usize;
            for (slot, &width) in widths.iter().enumerate() {
                let width = width as usize;
                let (head, tail) = split_at_display_width(&rest, width);
                if found.is_none()
                    && let Some((caret_line, caret_display)) = caret
                    && caret_line == line
                    && caret_display >= start
                    && (caret_display < start + width || slot + 1 == widths.len())
                {
                    found = Some((
                        line,
                        slot,
                        char_index_at_display_width(&head, caret_display - start),
                    ));
                }
                start += width;
                row.push(head);
                rest = tail;
            }
            // 文字沒碰到的欄留給鄰格自己的內容；編輯格本身永遠蓋住（它的已確認
            // 內容要被緩衝取代），所以至少一欄。
            let last = row.iter().rposition(|cell| !cell.is_empty());
            reaches.push(last.map_or(1, |slot| slot + 1));
            cells.push(row);
        }
        // 游標所在的欄一定要蓋到：文字剛好在欄邊界結束時，反白塊落在下一欄
        // 的第一格，而那一欄的切片是空的。
        if let Some((line, slot, _)) = found
            && let Some(reach) = reaches.get_mut(line)
        {
            *reach = (*reach).max(slot + 1);
        }
        PaneSlices {
            cells,
            reaches,
            cursor: found,
        }
    }

    /// 第 `slot` 欄在窗格行 `start..start + height` 上的文字，一條畫面列一項。
    ///
    /// 超出窗格行數或該欄沒有文字的列補空字串：呼叫端要拿到與列高同長的清單。
    pub fn column_lines(&self, start: usize, height: usize, slot: usize) -> Vec<String> {
        (0..height)
            .map(|i| {
                self.cells
                    .get(start + i)
                    .and_then(|row| row.get(slot))
                    .cloned()
                    .unwrap_or_default()
            })
            .collect()
    }

    /// 窗格行 `start..start + height` 這幾條畫面列一共蓋到第幾欄（不含）。
    pub fn reach(&self, start: usize, height: usize) -> usize {
        (start..start + height)
            .filter_map(|line| self.reaches.get(line).copied())
            .max()
            .unwrap_or(0)
    }

    /// 文字游標：(窗格行, 窗格欄, 該欄切片內的字元索引)。
    pub fn cursor(&self) -> Option<(usize, usize, usize)> {
        self.cursor
    }

    /// 窗格行的數量（切片矩陣的列數）。
    pub fn line_count(&self) -> usize {
        self.cells.len()
    }
}

/// 把顯示位移換成字串內的字元索引；落在寬字內部時取該字元的起點。
fn char_index_at_display_width(text: &str, offset: usize) -> usize {
    let mut used = 0;
    for (index, ch) in text.chars().enumerate() {
        if used + char_display_width(ch) > offset {
            return index;
        }
        used += char_display_width(ch);
    }
    text.chars().count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::PaneCursor;

    fn pane(lines: &[&str], cursor: Option<PaneCursor>) -> Pane {
        Pane {
            lines: lines.iter().map(|line| (*line).to_string()).collect(),
            cursor,
        }
    }

    #[test]
    fn slices_each_line_at_the_column_widths() {
        let slices = PaneSlices::new(
            &pane(&["abcdef", "gh"], Some(PaneCursor { line: 1, col: 2 })),
            &[4, 2, 3],
        );
        assert_eq!(slices.column_lines(0, 2, 0), vec!["abcd", "gh"]);
        assert_eq!(slices.column_lines(0, 2, 1), vec!["ef", ""]);
        // 第三欄沒有字：被蓋住的格必須是空的，不得露出自己的內容。
        assert_eq!(slices.column_lines(0, 2, 2), vec!["", ""]);
        // 超出窗格行數的畫面列也補空。
        assert_eq!(slices.column_lines(0, 4, 0), vec!["abcd", "gh", "", ""]);
    }

    #[test]
    fn cursor_lands_in_the_column_that_holds_it() {
        // 行內第 5 個字元：第一欄 4 寬，落在第二欄的第 1 個字元。
        let slices = PaneSlices::new(
            &pane(&["abcdef"], Some(PaneCursor { line: 0, col: 5 })),
            &[4, 2],
        );
        assert_eq!(slices.cursor(), Some((0, 1, 1)));
        // 欄邊界上的文末：游標交給下一欄的開頭。
        let slices = PaneSlices::new(
            &pane(&["abcd"], Some(PaneCursor { line: 0, col: 4 })),
            &[4, 4],
        );
        assert_eq!(slices.cursor(), Some((0, 1, 0)));
        // CJK：游標在「字」之後（顯示位移 6）落在第二欄的第二個字元。
        let slices = PaneSlices::new(
            &pane(&["中文字"], Some(PaneCursor { line: 0, col: 3 })),
            &[4, 4],
        );
        assert_eq!(slices.cursor(), Some((0, 1, 1)));
    }

    #[test]
    fn a_caret_on_a_column_boundary_is_covered() {
        // 文字剛好塞滿第一欄：游標落在第二欄的第一格，那一欄必須算進 reach。
        let slices = PaneSlices::new(
            &pane(&["abcdefghijkl"], Some(PaneCursor { line: 0, col: 12 })),
            &[12, 12],
        );
        assert_eq!(slices.cursor(), Some((0, 1, 0)));
        assert_eq!(slices.reach(0, 1), 2, "the caret's column must be covered");
    }

    #[test]
    fn empty_and_degenerate_panes_do_not_panic() {
        let slices = PaneSlices::new(&pane(&[""], Some(PaneCursor { line: 0, col: 0 })), &[4]);
        assert_eq!(slices.cursor(), Some((0, 0, 0)));
        assert_eq!(slices.column_lines(0, 1, 0), vec![""]);
        // 沒有欄寬（不該發生）：切片是零欄，游標找不到落點也不 panic。
        let slices = PaneSlices::new(&pane(&["abc"], Some(PaneCursor { line: 0, col: 1 })), &[]);
        assert_eq!(slices.cursor(), None);
        assert_eq!(slices.line_count(), 1);
    }
}
