//! 終端機渲染：grid 視窗 + 狀態列。
//!
//! 每幀全量重繪視窗可見區（只渲染視窗切片，大表可看不卡由 `app`
//! 的 viewport 切片保證）。
//!
//! 依賴方向：`ui` 只依 `model` / `vim`（型別層），不依 `app`；
//! 由 `app` 組出 [`RenderState`] 後呼叫 [`draw`]（單向 `app → ui`）。

pub mod viewport;

use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout},
    style::{Color, Modifier, Style},
    widgets::{Block, Borders, Cell as CellWidget, Clear, Paragraph, Row, Table, TableState},
};

use crate::model::{Cell as ModelCell, MAX_COLS, Workbook, col_name};
use crate::vim::Mode;

use self::viewport::{
    COLUMN_SPACING, cursor_row_visible, row_display_height, row_has_hard_break, visible_cols,
    visible_cols_for_sheet, visible_lines, wrap_cell_text,
};

/// 儲存格寬（字元列數，預設值；可視欄數以各欄實際欄寬預算為準）。
pub const CELL_W: u16 = 12;

/// 行首欄寬（列號欄，`Table` 第一欄 `Length(5)`）。
pub const ROW_HEADER_W: u16 = 5;
/// 表格外框佔寬（左右 `Borders::ALL` 各 1）。
pub const TABLE_BORDER_W: u16 = 2;
/// 固定開銷（行首欄 + 外框，與舊 `visible_cols` 的 `-7` 同源）。
pub const GRID_OVERHEAD_W: u16 = ROW_HEADER_W + TABLE_BORDER_W;

/// 渲染輸入（由 `app` 組裝，`ui` 只讀）。
pub struct RenderState<'a> {
    /// 活頁簿。
    pub workbook: &'a Workbook,
    /// 作用中工作表。
    pub sheet: usize,
    /// 游標列。
    pub cursor_row: usize,
    /// 游標欄。
    pub cursor_col: usize,
    /// Visual 錨點（`mode == Visual` 時 `Some`，#14）。
    pub anchor: Option<(usize, usize)>,
    /// 模式。
    pub mode: Mode,
    /// Vim 開關。
    pub vim_enabled: bool,
    /// 狀態列訊息。
    pub status: Option<&'a str>,
    /// 待定數字前綴（#29：狀態列可見，執行或清除後消失）。
    pub pending_prefix: Option<String>,
    /// 視窗原點（列）。
    pub viewport_top: usize,
    /// 視窗原點（欄）。
    pub viewport_left: usize,
    /// Insert 編輯緩衝（`mode == Insert` 時 `Some`，否則 `None`）。
    pub edit_buffer: Option<&'a [char]>,
    /// Insert 文字游標（字元索引）。
    pub edit_cursor: usize,
    /// 命令列 / 搜尋輸入緩衝（`mode == CommandLine|Search` 時 `Some`）。
    pub cmd_buffer: Option<&'a [char]>,
    /// 命令列 / 搜尋文字游標（字元索引）。
    pub cmd_cursor: usize,
    /// 未存檔變更（狀態列尾 ` [+]` 標記）。
    pub file_dirty: bool,
    /// 按鍵綁定一覽是否可見（`?` 開關，#21 全螢幕唯讀覆蓋）。
    pub help_visible: bool,
    /// 按鍵綁定一覽捲動偏移（行數，#23 矮視窗捲動）。
    pub help_scroll: usize,
    /// 全域自動換行旗標（#35 欄內折行顯示；預設關，關時走溢出顯示）。
    pub wrap_enabled: bool,
}

impl<'a> RenderState<'a> {
    /// 編輯中第 `row` 列的緩衝覆蓋；非編輯列回 `None`。
    fn edit_scope(&self, row: usize) -> Option<viewport::EditScope<'a>> {
        if self.mode == Mode::Insert && row == self.cursor_row {
            self.edit_buffer.map(|buffer| viewport::EditScope {
                col: self.cursor_col,
                buffer,
            })
        } else {
            None
        }
    }
}

/// Insert 文字游標渲染：游標處反白（原型已驗證做法）。
pub fn edit_line(chars: &[char], cursor: usize) -> ratatui::text::Line<'static> {
    use ratatui::style::{Color, Style};
    use ratatui::text::{Line, Span};
    let cursor = cursor.min(chars.len());
    let mut spans = Vec::new();
    let before: String = chars[..cursor].iter().collect();
    if !before.is_empty() {
        spans.push(Span::raw(before));
    }
    if cursor < chars.len() {
        spans.push(Span::styled(
            chars[cursor].to_string(),
            Style::default().bg(Color::White).fg(Color::Black),
        ));
        let after: String = chars[cursor + 1..].iter().collect();
        if !after.is_empty() {
            spans.push(Span::raw(after));
        }
    } else {
        spans.push(Span::styled(
            " ".to_string(),
            Style::default().bg(Color::White),
        ));
    }
    Line::from(spans)
}

/// 格內捲動可視窗：欄寬不足時回傳 `(start, end)` 使文字游標可見。
///
/// - 量測一律顯示寬（CJK 2、ASCII 1），寬字不切半，與溢出同語義。
/// - 最小位移（左偏）：由 `0` 起找第一個含游標且 `end` 撐到最右的可視窗。
/// - 文末游標預留 1 格空白反白寬；`width == 0` 退化為游標孤位。
pub fn edit_scroll_window(chars: &[char], cursor: usize, width: usize) -> (usize, usize) {
    let n = chars.len();
    let cursor = cursor.min(n);
    if width == 0 {
        return (cursor, cursor);
    }
    let cw: Vec<usize> = chars.iter().map(|c| char_display_width(*c)).collect();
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

/// 格內捲動版文字游標渲染：只畫可視窗，保證反白塊在欄寬內。
pub fn edit_line_scrolled(
    chars: &[char],
    cursor: usize,
    width: usize,
) -> ratatui::text::Line<'static> {
    use ratatui::style::{Color, Style};
    use ratatui::text::{Line, Span};
    let n = chars.len();
    let cursor = cursor.min(n);
    let (s, e) = edit_scroll_window(chars, cursor, width);
    let mut spans = Vec::new();
    let before: String = chars[s..cursor].iter().collect();
    if !before.is_empty() {
        spans.push(Span::raw(before));
    }
    if cursor < n {
        spans.push(Span::styled(
            chars[cursor].to_string(),
            Style::default().bg(Color::White).fg(Color::Black),
        ));
        if cursor + 1 < e {
            let after: String = chars[cursor + 1..e].iter().collect();
            if !after.is_empty() {
                spans.push(Span::raw(after));
            }
        }
    } else {
        spans.push(Span::styled(
            " ".to_string(),
            Style::default().bg(Color::White),
        ));
    }
    Line::from(spans)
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

/// 編輯緩衝的硬行數（至少 1；尾端 `\n` 也形成一個空硬行）。
pub fn edit_line_count(chars: &[char]) -> usize {
    hard_line_ranges(chars).len()
}

/// 依 `\n` 切出硬行（保留尾端空行），供多行編輯與列高量測。
pub fn edit_hard_lines(chars: &[char]) -> Vec<String> {
    hard_line_ranges(chars)
        .into_iter()
        .map(|(start, end)| chars[start..end].iter().collect())
        .collect()
}

/// 字串版硬行切分（保留尾端空行），供折行與自動適寬共用。
pub(crate) fn hard_line_slices(text: &str) -> Vec<&str> {
    text.split('\n').collect()
}

/// 游標所在硬行索引（游標停在 `\n` 上時仍屬該行）。
pub fn edit_cursor_line(chars: &[char], cursor: usize) -> usize {
    chars[..cursor.min(chars.len())]
        .iter()
        .filter(|&&c| c == '\n')
        .count()
}

/// 游標所在硬行的起點（字元索引）。
pub fn edit_line_start(chars: &[char], cursor: usize) -> usize {
    let c = cursor.min(chars.len());
    chars[..c]
        .iter()
        .rposition(|&ch| ch == '\n')
        .map_or(0, |i| i + 1)
}

/// 游標所在硬行的終點（不含 `\n`）。
pub fn edit_line_end(chars: &[char], cursor: usize) -> usize {
    let start = edit_line_start(chars, cursor);
    chars[start..]
        .iter()
        .position(|&ch| ch == '\n')
        .map_or(chars.len(), |i| start + i)
}

/// 游標在硬行內的顯示欄（CJK 以顯示寬計；停在 `\n` 時等於行寬）。
pub fn edit_cursor_col(chars: &[char], cursor: usize) -> usize {
    let c = cursor.min(chars.len());
    let start = edit_line_start(chars, c);
    chars[start..c]
        .iter()
        .map(|&ch| char_display_width(ch))
        .sum()
}

/// 依目標顯示欄找同硬行內最近的合法游標位置（不超過目標，寬字不切半）。
fn edit_cursor_at_col(chars: &[char], line_start: usize, line_end: usize, goal: usize) -> usize {
    let mut used = 0;
    for (i, &ch) in chars.iter().enumerate().take(line_end).skip(line_start) {
        let w = char_display_width(ch);
        if used + w > goal {
            return i;
        }
        used += w;
    }
    line_end
}

/// 垂直移動 `dir` 個硬行（-1 上、+1 下），保留目標顯示欄；到邊界回原游標。
pub fn edit_move_vertical(chars: &[char], cursor: usize, dir: isize, goal: usize) -> usize {
    let c = cursor.min(chars.len());
    let ranges = hard_line_ranges(chars);
    let line = edit_cursor_line(chars, c);
    let target = line as isize + dir;
    if target < 0 || target as usize >= ranges.len() {
        return c;
    }
    let (start, end) = ranges[target as usize];
    edit_cursor_at_col(chars, start, end, goal)
}

/// 格內垂直捲動窗：矮於硬行數時，保證游標行可見（靠近底部時游標置底）。
fn edit_vertical_window(n: usize, cursor_line: usize, height: usize) -> (usize, usize) {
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

/// 多行編輯渲染：每個硬行獨立水平捲動（只有游標行捲動），垂直窗保證游標行可見。
///
/// 游標停在 `\n` 時，行尾顯示反白 `⏎`；其他行尾不顯示（#49）。
pub fn edit_lines_scrolled(
    chars: &[char],
    cursor: usize,
    width: usize,
    height: usize,
) -> ratatui::text::Text<'static> {
    use ratatui::text::{Line, Text};
    let ranges = hard_line_ranges(chars);
    let cursor = cursor.min(chars.len());
    let cursor_line = edit_cursor_line(chars, cursor);
    let (vstart, vend) = edit_vertical_window(ranges.len(), cursor_line, height);
    let mut out: Vec<Line<'static>> = Vec::with_capacity(vend.saturating_sub(vstart));
    for (idx, &(start, end)) in ranges.iter().enumerate().take(vend).skip(vstart) {
        if idx == cursor_line {
            let mut display: Vec<char> = chars[start..end].to_vec();
            let local = cursor.saturating_sub(start).min(end - start);
            if cursor == end && end < chars.len() {
                display.push('⏎');
            }
            out.push(edit_line_scrolled(&display, local, width));
        } else {
            let text: String = chars[start..end].iter().collect();
            let (head, _) = split_at_display_width(&text, width);
            out.push(Line::raw(head));
        }
    }
    Text::from(out)
}

/// 儲存格顯示文字（渲染層擁有；`model` 只存公式原文 + 值）。
pub fn cell_text(cell: &ModelCell) -> String {
    if let Some(f) = &cell.formula {
        if crate::model::Formula::is_formula_str(f.as_str()) {
            return cell.value.to_string();
        }
        return f.to_string();
    }
    cell.value.to_string()
}

/// 由整幅 `Frame` 面積推可見行欄數（含垂直切分，扣狀態列）。
///
/// 與 [`draw`] 內切分一致：全高扣 3 列狀態列後為 grid 高，再扣
/// 表頭/邊框 3 列得 `vis_lines`；全寬扣行首欄 7 列後按欄寬得 `vis_cols`。
/// `app` 於每幀先以此同步 `vis_*` 與視窗原點，保證縮放終端機後
/// 可見範圍跟著變（原型已驗證做法）。
/// 將整幅面積切為 grid 區與狀態列區（與原型一致：下 3 列為狀態列）。
pub(crate) fn split_areas(
    area: ratatui::layout::Rect,
) -> (ratatui::layout::Rect, ratatui::layout::Rect) {
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(3), Constraint::Length(3)])
        .split(area);
    (rows[0], rows[1])
}

/// 整幅面積的 grid 區尺寸（供 `app` 同步寬度預算；與 [`draw`] 內切分一致）。
pub fn grid_dimensions(area: ratatui::layout::Rect) -> (u16, u16) {
    let (grid, _) = split_areas(area);
    (grid.width, grid.height)
}

/// 繪製整個畫面：上方面板為 grid，下方一列為狀態列。
pub fn draw(frame: &mut Frame, state: &RenderState) {
    use crate::model::Address;

    // 按鍵綁定一覽覆蓋（#21）：全螢幕唯讀，不露底層 grid/狀態列。
    if state.help_visible {
        draw_help(frame, state.help_scroll);
        return;
    }

    let area = frame.area();
    let (grid_area, status_area) = split_areas(area);
    // 防禦：越界表索引夾取（`app` 已保證有效，此處兜底不 panic）。
    let si = state
        .sheet
        .min(state.workbook.sheets.len().saturating_sub(1));
    let vis_lines = visible_lines(grid_area.height);
    // 視窗原點（含游標列可見保證）由 `app` 每幀同步（單一實作來源，ADR-0005）；
    // 此處只做防禦夾取，夾取方向保證游標列／欄仍可見。
    let top = state.viewport_top.min(state.cursor_row);
    let left = state.viewport_left.min(state.cursor_col);
    let vis_cols = match state.workbook.sheets.get(si) {
        Some(sheet) => visible_cols_for_sheet(grid_area.width, left, sheet),
        None => visible_cols(grid_area.width),
    };
    let end_row = (top + vis_lines).min(crate::model::MAX_ROWS);
    let end_col = (left + vis_cols).min(crate::model::MAX_COLS);
    let sheet_total = state.workbook.sheet_count();
    let sheet_name: &str = state
        .workbook
        .sheets
        .get(si)
        .map(|s| s.name.as_str())
        .unwrap_or("?");
    // Visual 矩形（含錨點 + 作用格，#14）。
    let sel: Option<(usize, usize, usize, usize)> = state.anchor.map(|(ar, ac)| {
        (
            ar.min(state.cursor_row),
            ac.min(state.cursor_col),
            ar.max(state.cursor_row),
            ac.max(state.cursor_col),
        )
    });
    let in_sel = |r: usize, c: usize| -> bool {
        match sel {
            Some((t, l, b, rr)) => r >= t && r <= b && c >= l && c <= rr,
            None => false,
        }
    };

    let mut header = vec![CellWidget::from("")];
    for c in left..end_col {
        header.push(CellWidget::from(col_name(c)));
    }
    let mut table_rows: Vec<Row> = vec![Row::new(header)];
    // 顯示列高序列（自 `top` 起算）：供游標列可見不變式檢查。
    let mut heights: Vec<usize> = Vec::with_capacity(end_row.saturating_sub(top));
    for r in top..end_row {
        let sheet = &state.workbook.sheets[si];
        // #49：編輯中列以緩衝取代模型內容參與換行/列高判定。
        let edit_here = state.edit_scope(r);
        let row_has_hard =
            row_has_hard_break(sheet, r, left, end_col.saturating_sub(left), edit_here);
        let row_wrapped = state.wrap_enabled || row_has_hard;
        // 本列作用中格：游標或選取；編輯中必為游標格，故不需另列條件。
        let active_at = |c: usize| (r == state.cursor_row && c == state.cursor_col) || in_sel(r, c);
        // #47：來源欄在視窗左側外時，從左緣往左找最近候選（顯示非空或作用中），
        // 把候選到左緣的離屏欄接在可見欄前，交由同一支溢出演算法切片。
        // 掃描時每欄只讀一次顯示文字／欄寬／作用中旗標；結果反向後供前綴使用。
        let mut prefix: Vec<(String, u16, bool)> = Vec::new();
        if !row_wrapped && left > 0 {
            let mut found = false;
            for c in (0..left.min(MAX_COLS)).rev() {
                let text = cell_text(&sheet.get(r, c));
                let active = active_at(c);
                if !text.is_empty() {
                    if text.contains('\n') {
                        // 離屏硬換行不借欄；本列不進入折行（僅可見欄判定）。
                        break;
                    }
                    prefix.push((text, sheet.col_width(c), active));
                    found = true;
                    break;
                }
                if active {
                    // 空顯示的作用中候選會阻擋溢出，不組成前綴。
                    break;
                }
                prefix.push((text, sheet.col_width(c), active));
            }
            if found {
                prefix.reverse();
            } else {
                prefix.clear();
            }
        }
        // 以下 `texts` / `widths_row` / `actives` / `styles` 皆為「離屏前綴 + 可見欄」
        // 的合併序列，索引一律用同一個全域欄序（0 起算），不再換算可見區域索引。
        let prefix_len = prefix.len();
        let capacity = prefix_len + end_col.saturating_sub(left);
        let mut texts: Vec<String> = Vec::with_capacity(capacity);
        let mut widths_row: Vec<u16> = Vec::with_capacity(capacity);
        let mut actives: Vec<bool> = Vec::with_capacity(capacity);
        let mut styles: Vec<Style> = Vec::with_capacity(capacity);
        for (text, width, active) in prefix {
            texts.push(text);
            widths_row.push(width);
            actives.push(active);
            // 離屏來源樣式不回溯；前綴格只用預設樣式。
            styles.push(Style::default());
        }
        for c in left..end_col {
            let is_cursor = r == state.cursor_row && c == state.cursor_col;
            let selected = in_sel(r, c);
            let is_editing = state.mode == Mode::Insert && is_cursor && state.edit_buffer.is_some();
            let mut style = Style::default();
            if is_cursor {
                style = style.bg(Color::Blue).add_modifier(Modifier::BOLD);
            } else if selected {
                style = style.bg(Color::Yellow).fg(Color::Black);
            }
            styles.push(style);
            // 編輯中游標格以截斷頭參與溢出長度計算（格內捲動：不外溢），繪製時再換為捲動游標行。
            let t = if is_editing {
                let full: String = state
                    .edit_buffer
                    .map(|b| b.iter().collect())
                    .unwrap_or_default();
                let w = sheet.col_width(c) as usize;
                let (head, _) = split_at_display_width(&full, w);
                head
            } else {
                cell_text(&sheet.get(r, c))
            };
            texts.push(t);
            widths_row.push(sheet.col_width(c));
            actives.push(active_at(c));
        }
        let spilled = spill_row_display(&texts, &widths_row, &actives);
        // 顯示列高（#14/#35/#49）：W 開啟或含格內換行時由內容決定，否則存量。
        let h = row_display_height(
            sheet,
            r,
            left,
            end_col.saturating_sub(left),
            state.wrap_enabled,
            vis_lines,
            edit_here,
        );
        // 折行顯示（#35/#49）：W 開啟或含格內換行時每欄只顯自身折行，不借欄。
        let wrapped: Option<Vec<Vec<String>>> = if row_wrapped {
            debug_assert_eq!(
                prefix_len, 0,
                "wrapped row must not carry off-screen prefix"
            );
            let mut per_col: Vec<Vec<String>> = Vec::with_capacity(texts.len());
            for (idx, t) in texts.iter().enumerate() {
                let c = left + idx;
                if let Some(edit) = edit_here
                    && c == edit.col
                {
                    per_col.push(edit_hard_lines(edit.buffer));
                } else {
                    let w = widths_row[idx] as usize;
                    per_col.push(wrap_cell_text(t, w));
                }
            }
            Some(per_col)
        } else {
            None
        };
        let mut cells = vec![CellWidget::from((r + 1).to_string())];
        for (gi, c) in (prefix_len..texts.len()).zip(left..end_col) {
            let is_cursor = r == state.cursor_row && c == state.cursor_col;
            // Insert 編輯格：多行時走垂直窗 + 逐硬行捲動；單行沿用既有捲動游標行。
            if is_cursor && let Some(edit) = edit_here {
                let w = widths_row[gi] as usize;
                if edit.buffer.contains(&'\n') {
                    let text = edit_lines_scrolled(edit.buffer, state.edit_cursor, w, h);
                    cells.push(CellWidget::from(text).style(styles[gi]));
                } else {
                    let line = edit_line_scrolled(edit.buffer, state.edit_cursor, w);
                    cells.push(CellWidget::from(line).style(styles[gi]));
                }
                continue;
            }
            if let Some(per_col) = wrapped.as_ref() {
                // 折行分支：只顯自身折行，右空保持空白；游標/選取底色保留，借欄樣式短路。
                let lines = &per_col[gi];
                let take = h.min(lines.len());
                let content = if take == 0 {
                    String::new()
                } else {
                    // 超長硬截斷無省略號：只取前 h 行。
                    lines[..take].join("\n")
                };
                cells.push(CellWidget::from(content).style(styles[gi]));
                continue;
            }
            // 借欄延續格沿用可見來源格樣式；離屏來源不回溯樣式。
            let mut style = styles[gi];
            if texts[gi].is_empty() && !spilled[gi].is_empty() && !actives[gi] {
                let mut src: Option<usize> = None;
                // 只找可見來源（前綴之後）；離屏前綴樣式不參與回溯。
                for j in (prefix_len..gi).rev() {
                    if texts[j].is_empty() || actives[j] {
                        break;
                    }
                    // 中間須全為可借空欄。
                    let mut ok = true;
                    for k in (j + 1)..gi {
                        if !texts[k].is_empty() || actives[k] {
                            ok = false;
                            break;
                        }
                    }
                    if !ok {
                        continue;
                    }
                    // 來源超寬且累計借欄仍在溢出範圍內。
                    let acc: usize = widths_row[j..gi].iter().map(|w| *w as usize).sum();
                    if display_width(&texts[j]) > acc {
                        src = Some(j);
                        break;
                    }
                }
                if let Some(j) = src {
                    style = styles[j];
                }
            }
            cells.push(CellWidget::from(spilled[gi].clone()).style(style));
        }
        // 列高已由 `row_display_height` 統一計算（含編輯/硬換行覆蓋）。
        heights.push(h);
        table_rows.push(Row::new(cells).height(h as u16));
    }
    // 不變式（ADR-0005）：游標列整列可見（存量列高超過可用行數時置頂裁剪）。
    debug_assert!(
        cursor_row_visible(top, state.cursor_row, &heights, vis_lines),
        "游標列必須在可視範圍內：top={top}, cursor_row={}, vis_lines={vis_lines}, heights={heights:?}",
        state.cursor_row
    );

    let mut widths = vec![Constraint::Length(5)];
    widths.extend(
        (left..end_col).map(|c| Constraint::Length(state.workbook.sheets[si].col_width(c))),
    );
    let mut table_state = TableState::default();
    frame.render_stateful_widget(
        Table::new(table_rows, widths)
            .block(Block::default().borders(Borders::ALL).title("excel-rs"))
            .column_spacing(COLUMN_SPACING),
        grid_area,
        &mut table_state,
    );

    // 狀態列：Visual 顯示範圍 `A1:B2`，否則單格；前綴表名與 `i/n` 供多表斷言。
    // 待定數字（#29）插於訊息前，無待定時格式與舊字串完全一致。
    let pending = match &state.pending_prefix {
        Some(p) => format!("{p} "),
        None => String::new(),
    };
    let cursor = match state.anchor {
        Some((ar, ac)) => {
            // 正規化顯示（左上:右下）以穩定斷言。
            let (t, l, bb, rr) = (
                ar.min(state.cursor_row),
                ac.min(state.cursor_col),
                ar.max(state.cursor_row),
                ac.max(state.cursor_col),
            );
            let nt = Address::new(si, t, l).to_a1();
            let nb = Address::new(si, bb, rr).to_a1();
            format!("{sheet_name}!{nt}:{nb}")
        }
        None => {
            let a1 = Address::new(si, state.cursor_row, state.cursor_col).to_a1();
            format!("{sheet_name}!{a1}")
        }
    };
    let status = format!(
        "[{}][vim:{}] {} [{}/{}]  {}{}{}",
        state.mode.short(),
        if state.vim_enabled { "on" } else { "off" },
        cursor,
        si + 1,
        sheet_total.max(1),
        pending,
        state.status.unwrap_or_default(),
        if state.file_dirty { " [+]" } else { "" },
    );
    // 命令列 / 搜尋輸入列：前綴 `:`/`/` + 緩衝 + 文字游標（Insert 同式反白）。
    if state.mode.is_cmd_input()
        && let Some(buf) = state.cmd_buffer
    {
        use ratatui::text::{Line, Span};
        let prefix = if state.mode == Mode::CommandLine {
            ":"
        } else {
            "/"
        };
        let mut spans = vec![Span::raw(prefix)];
        spans.extend(edit_line(buf, state.cmd_cursor).spans);
        frame.render_widget(Paragraph::new(Line::from(spans)), status_area);
        return;
    }
    frame.render_widget(Paragraph::new(status), status_area);
}

/// 顯示寬度（渲染框架既有能力；寬字元兩格，ASCII 一格，#26）。
fn help_display_width(s: &str) -> usize {
    ratatui::text::Span::raw(s).width()
}

/// 左對齊右補空格至目標顯示寬（#26 直欄對齊）。
fn help_pad_to(s: &str, width: usize) -> String {
    let w = help_display_width(s);
    if w >= width {
        s.to_string()
    } else {
        format!("{s}{}", " ".repeat(width - w))
    }
}

/// #26 四欄一列（按鍵、動作、說明、Vim 標註）：`cells[i]` 與 `widths[i]`
/// 同序綑綁，以 `zip` 同步走訪避免平行索引錯位。
type HelpCells<'a> = [&'a str; 4];

/// 條目轉四欄（目錄真相源仍在 `vim`，本層只取文案排版）。
fn help_cells_of(e: &crate::vim::KeybindingEntry) -> HelpCells<'_> {
    [e.key, e.action, e.desc, e.vim_label()]
}

/// 全域欄寬＝六群全部條目與標頭列的四欄最大顯示寬（執行期計算，#26）。
fn help_max_widths(header: HelpCells<'_>, entries: &[crate::vim::KeybindingEntry]) -> [usize; 4] {
    let mut widths = [0usize; 4];
    for row in std::iter::once(header).chain(entries.iter().map(help_cells_of)) {
        for (cell, w) in row.iter().zip(widths.iter_mut()) {
            *w = (*w).max(help_display_width(cell));
        }
    }
    widths
}

/// 四欄左對齊右補空格後以 `" | "` 連接（樣式不變，#26）。
fn help_format_row(cells: HelpCells<'_>, widths: [usize; 4]) -> ratatui::text::Line<'static> {
    let padded: Vec<String> = cells
        .into_iter()
        .zip(widths)
        .map(|(c, w)| help_pad_to(c, w))
        .collect();
    ratatui::text::Line::from(padded.join(" | "))
}

/// 按鍵綁定一覽覆蓋（#22 全量六群，唯讀；#23 矮視窗捲動）。
///
/// 只排版：標題、分群順序、欄標頭與每列文案全取自
/// [`crate::vim`] 目錄真相源（`HELP_*` 常數 + [`crate::vim::help_entries`]），
/// 本層不擁有按鍵文案；`|` 分隔供畫面斷言。
/// `scroll` 為行偏移，夾取於 `0..=help_max_scroll(visible)`，超界不 panic。
///
/// #26：四欄（按鍵、動作、說明、Vim 標註）在六群全表範圍內共用同一組
/// 最大顯示寬（含標頭列），左對齊右補空格；群標題維持獨立行。
pub fn draw_help(frame: &mut Frame, scroll: usize) {
    use ratatui::text::Line;

    let entries = crate::vim::help_entries();
    // #26：標頭拆自 `HELP_COLUMNS` 常數（必為四欄）；`debug_assert` 鎖定，
    // release 回退原文行以永不 panic，總行數語義不變（由 `help_total_lines` 計算）。
    // 回退僅防常數漂移（未曾發生）：仍佔一行，內容為原文不斷言對齊，避免靜默錯位。
    let header_parts: Vec<&str> = crate::vim::HELP_COLUMNS.split(" | ").collect();
    debug_assert!(
        header_parts.len() == 4,
        "HELP_COLUMNS must split into 4 columns"
    );
    let header: Option<HelpCells<'_>> = header_parts.try_into().ok();
    // 全域欄寬：標頭（解析成功時）+ 六群全部條目；回退時空標頭寬為零，
    // 等價於僅條目取最大（空字串不影響 `max`），渲染行仍佔一行。
    let widths = match header {
        Some(h) => help_max_widths(h, entries),
        None => help_max_widths(["", "", "", ""], entries),
    };

    let mut lines: Vec<Line> = Vec::new();
    lines.push(Line::from(crate::vim::HELP_TITLE));
    match header {
        Some(h) => lines.push(help_format_row(h, widths)),
        None => lines.push(Line::from(crate::vim::HELP_COLUMNS)),
    }
    for group in crate::vim::HELP_GROUPS {
        lines.push(Line::from(group));
        for e in entries.iter().filter(|e| e.group == group) {
            lines.push(help_format_row(help_cells_of(e), widths));
        }
    }
    let visible = help_visible_lines(frame.area().height);
    let max = help_max_scroll(visible);
    let scroll = scroll.min(max);
    // 全螢幕覆蓋前先清底，避免捲動前後寬字元殘留（TestBackend 重繪必清）。
    // 矮視窗下只取可見切片（不用 `Paragraph::scroll`，寬字元下更穩）。
    frame.render_widget(Clear, frame.area());
    let end = (scroll + visible).min(lines.len());
    let view: Vec<Line> = lines[scroll..end].to_vec();
    frame.render_widget(
        Paragraph::new(view).block(
            Block::default()
                .borders(Borders::ALL)
                .title(crate::vim::HELP_BLOCK_TITLE),
        ),
        frame.area(),
    );
}

/// 按鍵綁定一覽總行數（標題 + 欄頭 + 群標題 + 條目，#23 捲動上限依據）。
pub fn help_total_lines() -> usize {
    2 + crate::vim::HELP_GROUPS.len() + crate::vim::help_entries().len()
}

/// 按鍵綁定一覽可見行數（框內高，扣上下邊框；至少 1，#23 自適應）。
pub fn help_visible_lines(area_height: u16) -> usize {
    (area_height.saturating_sub(2) as usize).max(1)
}

/// 顯示寬度（ASCII 1 格，CJK 2 格；與 help 共用框架能力）。
pub fn display_width(s: &str) -> usize {
    ratatui::text::Span::raw(s).width()
}

/// 單字元顯示寬（供溢出切片，避免切半寬字）。
fn char_display_width(c: char) -> usize {
    ratatui::text::Span::raw(c.to_string()).width()
}

/// 按顯示寬切分：`head` 放得下 `max_width`，`tail` 為剩餘；寬字放不下則整字歸 `tail`。
pub(crate) fn split_at_display_width(s: &str, max_width: usize) -> (String, String) {
    let mut head = String::new();
    let mut used = 0usize;
    let mut tail_start: Option<usize> = None;
    for (idx, c) in s.char_indices() {
        let cw = char_display_width(c);
        if used + cw <= max_width {
            head.push(c);
            used += cw;
        } else {
            tail_start = Some(idx);
            break;
        }
    }
    match tail_start {
        Some(i) => (head, s[i..].to_string()),
        None => (head, String::new()),
    }
}

/// 溢出顯示列計算（Seam B 純函數，ADR-0003）。
///
/// - `texts` 為本列可視欄的顯示文字，`widths` 為對應欄寬，
///   `active` 為該格是否覆蓋溢出（游標／選取／編輯中）；三者等長。
/// - 右空（顯示空且非 `active`）則借欄延續，遇阻擋格或視窗右緣硬截斷；CJK 不切半.
pub fn spill_row_display(texts: &[String], widths: &[u16], active: &[bool]) -> Vec<String> {
    let n = texts.len();
    let mut out = vec![String::new(); n];
    let mut spill: String = String::new();
    let mut spilling = false;
    for (i, slot) in out.iter_mut().enumerate().take(n) {
        let w = widths
            .get(i)
            .copied()
            .unwrap_or(crate::model::DEFAULT_COL_WIDTH) as usize;
        let is_active = active.get(i).copied().unwrap_or(false);
        let own_empty = texts.get(i).map(|s| s.is_empty()).unwrap_or(true);
        if spilling {
            // 承接上游溢出：空且非 active 才借欄。
            if !own_empty || is_active {
                spilling = false;
                spill.clear();
            } else {
                let (head, tail) = split_at_display_width(&spill, w);
                *slot = head;
                spill = tail;
                if spill.is_empty() {
                    spilling = false;
                }
                continue;
            }
        }
        let own = texts.get(i).cloned().unwrap_or_default();
        if display_width(&own) <= w {
            *slot = own;
        } else {
            // 超寬：下一欄可借才溢出，否則硬截斷。
            let next_spillable = i + 1 < n
                && texts.get(i + 1).map(|s| s.is_empty()).unwrap_or(false)
                && !active.get(i + 1).copied().unwrap_or(false);
            if next_spillable {
                let (head, tail) = split_at_display_width(&own, w);
                *slot = head;
                spill = tail;
                spilling = !spill.is_empty();
            } else {
                let (head, _) = split_at_display_width(&own, w);
                *slot = head;
            }
        }
    }
    out
}

/// 自動適寬量測（#49）：含格內換行時取最長硬行的顯示寬。
pub fn autofit_width(text: &str) -> usize {
    hard_line_slices(text)
        .into_iter()
        .map(display_width)
        .max()
        .unwrap_or(0)
}

/// 按鍵綁定一覽最大捲動偏移（總行 - 可見，飽和 0，#23 夾取）。
pub fn help_max_scroll(visible: usize) -> usize {
    help_total_lines().saturating_sub(visible)
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let out = spill_row_display(&texts, &widths, &active);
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
        let out = spill_row_display(&texts, &[12, 12], &[false, false]);
        assert_eq!(out[0], "abcdefghijkl");
        assert_eq!(out[1], "X");
        // active 空格亦阻擋（Q10）。
        let texts2 = vec!["abcdefghijklmno".to_string(), "".to_string()];
        let out2 = spill_row_display(&texts2, &[12, 12], &[false, true]);
        assert_eq!(out2[0], "abcdefghijkl");
        assert_eq!(out2[1], "");
        // CJK 不切半：欄寬 5，"中文AB" 佔 2+2+1=5 剛好，下一字不擠入。
        let texts3 = vec!["中文ABC".to_string(), "X".to_string()];
        let out3 = spill_row_display(&texts3, &[5, 12], &[false, false]);
        assert_eq!(out3[0], "中文A");
    }

    #[test]
    fn edit_line_navigation_and_vertical_window() {
        use ratatui::text::Line;
        fn line_text(line: &Line<'_>) -> String {
            line.spans.iter().map(|s| s.content.as_ref()).collect()
        }
        let buf: Vec<char> = "abcdef\nxy\nabcd".chars().collect();
        // 行首/行尾。
        assert_eq!(edit_line_start(&buf, 8), 7);
        assert_eq!(edit_line_end(&buf, 8), 9);
        assert_eq!(edit_line_start(&buf, 12), 10);
        assert_eq!(edit_line_end(&buf, 12), 14);
        // 黏性目標欄：游標在首行第 4 欄，往下短行夾到行尾，再回長行復原。
        assert_eq!(edit_move_vertical(&buf, 4, 1, 4), 9);
        assert_eq!(edit_move_vertical(&buf, 9, 1, 4), 14);
        assert_eq!(edit_move_vertical(&buf, 9, -1, 4), 4);
        // 邊界不動。
        assert_eq!(edit_move_vertical(&buf, 4, -1, 4), 4);
        assert_eq!(edit_move_vertical(&buf, 14, 1, 4), 14);
        // CJK 顯示寬：第 2 欄在「中」之後。
        let cjk: Vec<char> = "中文字\nab".chars().collect();
        assert_eq!(edit_cursor_col(&cjk, 1), 2);
        assert_eq!(edit_move_vertical(&cjk, 1, 1, 2), 6);
        assert_eq!(edit_move_vertical(&cjk, 1, 1, 1), 5);
        // 多行渲染：游標在第 1 行時，垂直窗顯示前 2 行。
        let text = edit_lines_scrolled(&buf, 7, 10, 2);
        assert_eq!(text.lines.len(), 2);
        assert_eq!(line_text(&text.lines[0]), "abcdef");
        assert_eq!(line_text(&text.lines[1]), "xy");
        // 游標停在 `\n` 上：行尾顯示 `⏎`。
        let newline: Vec<char> = "a\nb".chars().collect();
        let text = edit_lines_scrolled(&newline, 1, 10, 2);
        assert_eq!(line_text(&text.lines[0]), "a⏎");
        assert_eq!(line_text(&text.lines[1]), "b");
        // 尾端 `\n`：游標在最後空行，顯示反白空白。
        let trailing: Vec<char> = "a\n".chars().collect();
        let text = edit_lines_scrolled(&trailing, 2, 10, 2);
        assert_eq!(line_text(&text.lines[0]), "a");
        assert_eq!(line_text(&text.lines[1]), " ");
        // 5 行、高 2、游標在第 4 行：顯示第 3、4 行（游標置底）。
        let many: Vec<char> = "a\nb\nc\nd\ne".chars().collect();
        let text = edit_lines_scrolled(&many, 6, 10, 2);
        assert_eq!(line_text(&text.lines[0]), "c");
        assert_eq!(line_text(&text.lines[1]), "d");
    }

    #[test]
    fn autofit_width_uses_longest_hard_line() {
        assert_eq!(autofit_width("abc\ndefgh"), 5);
        assert_eq!(autofit_width("中\nab"), 2);
        assert_eq!(autofit_width("abc"), 3);
        assert_eq!(autofit_width(""), 0);
    }

    #[test]
    fn edit_scroll_keeps_cursor_visible_with_display_width() {
        // 短文全顯。
        let chars: Vec<char> = "hi".chars().collect();
        assert_eq!(edit_scroll_window(&chars, 1, 12), (0, 2));
        // 超寬：游標在尾，左偏最小位移，尾空格預留 1。
        let long: Vec<char> = "hello world long".chars().collect();
        let (s, e) = edit_scroll_window(&long, 16, 12);
        assert!(s <= 16 && 16 - s <= e - s);
        assert_eq!(e, 16);
        // 可視窗顯示寬 + 尾空格 <= 欄寬。
        let slice: String = long[s..e].iter().collect();
        assert!(display_width(&slice) + 1 <= 12);
        // 游標在中段亦可見，且窗含游標。
        let (s2, e2) = edit_scroll_window(&long, 8, 5);
        assert!(s2 <= 8 && 8 < e2);
        let slice2: String = long[s2..e2].iter().collect();
        assert!(display_width(&slice2) <= 5);
        // CJK 不切半：欄寬 5，中文 2 格，窗內不拆字。
        let cjk: Vec<char> = "中文ABCDEF".chars().collect();
        let (s3, e3) = edit_scroll_window(&cjk, 0, 5);
        assert_eq!((s3, e3), (0, 3)); // 中(2)+文(2)+A(1)=5
        // 捲動版行寬不超欄寬（中段游標）。
        let line = edit_line_scrolled(&long, 8, 5);
        let w: usize = line
            .spans
            .iter()
            .map(|sp| display_width(sp.content.as_ref()))
            .sum();
        assert!(w <= 5);
    }
}
