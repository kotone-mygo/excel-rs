//! 終端機渲染：grid 視窗 + 狀態列。
//!
//! 每幀全量重繪視窗可見區（只渲染視窗切片，大表可看不卡由 `app`
//! 的 viewport 切片保證）。
//!
//! 依賴方向：`ui` 只依 `model` / `vim` / `editor` / `text`（型別與共用
//! primitive），不依 `app`；由 `app` 組出 [`RenderState`] 後呼叫 [`draw`]
//! （單向 `app → ui`）。

pub mod viewport;

use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    widgets::{Block, Borders, Cell as CellWidget, Clear, Paragraph, Row, Table, TableState},
};

use crate::editor::{CursorCell, Editor, Paint, compose};
use crate::model::{Cell as ModelCell, MAX_COLS, Workbook, col_name};
use crate::text::{display_width, split_at_display_width};
use crate::vim::Mode;

use self::viewport::{COLUMN_SPACING, Slice};

/// 行首欄寬（列號欄，`Table` 第一欄 `Length(5)`）。
pub const ROW_HEADER_W: u16 = 5;
/// 表格外框佔寬（左右 `Borders::ALL` 各 1）。
pub const TABLE_BORDER_W: u16 = 2;
/// 固定開銷（行首欄 + 外框）。
pub const GRID_OVERHEAD_W: u16 = ROW_HEADER_W + TABLE_BORDER_W;

/// 硬換行佔位字形：作用格的 paint 與範圍編輯的單列預覽共用（顯示寬 1）。
const BREAK_GLYPH: &str = "⏎";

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
    /// 公式列文字（狀態區第 2 列，#83；由 `app` 每幀推導一次，`ui` 只排版）。
    pub formula_line: String,
    /// 公式提示列文字（狀態區第 3 列，#84；由 `app` 每幀推導一次，`ui` 只排版）。
    pub hint_line: String,
    /// 當幀視窗與列切片（由 `app` 每幀推導一次，ADR-0011）。
    pub slice: &'a Slice,
    /// Insert 編輯器（`mode == Insert` 時 `Some`，否則 `None`）。
    pub editor: Option<&'a Editor>,
    /// 範圍編輯矩形（上、左、下、右；`mode == Insert` 且有範圍時 `Some`，#110 預覽用）。
    pub range_edit: Option<(usize, usize, usize, usize)>,
    /// 命令列 / 搜尋輸入緩衝（`mode == CommandLine|Search` 時 `Some`）。
    pub cmd_buffer: Option<&'a [char]>,
    /// 命令列 / 搜尋文字游標（字元索引）。
    pub cmd_cursor: usize,
    /// 搜尋比對大小寫敏感（#122；輸入列右端指示與命中訊息共用）。
    pub case_sensitive: bool,
    /// 未存檔變更（狀態列尾 ` [+]` 標記）。
    pub unsaved: bool,
    /// 存檔目標的檔名（basename；`None` 表示未命名，標題列用，#91）。
    pub file_name: Option<String>,
    /// 按鍵綁定一覽是否可見（`?` 開關，#21 全螢幕唯讀覆蓋）。
    pub help_visible: bool,
    /// 按鍵綁定一覽捲動偏移（行數，#23 矮視窗捲動）。
    pub help_scroll: usize,
    /// 公式速查是否可見（`F1` 開關，#85 全螢幕唯讀覆蓋）。
    pub cheat_sheet_visible: bool,
    /// 公式速查捲動偏移（行數，#85）。
    pub cheat_sheet_scroll: usize,
    /// 公式速查內容行（僅可見時由 `app` 推導；`ui` 只排版與捲動，#85）。
    pub cheat_sheet_lines: &'a [String],
}

/// 組合「游標前文字、反白游標格、游標後文字」的一行；空的 raw 段不佔 span。
///
/// 命令列列與編輯格共用同一種反白游標形狀；反白樣式由呼叫端決定。
fn cursor_line(
    before: &str,
    cell: ratatui::text::Span<'static>,
    after: &str,
) -> ratatui::text::Line<'static> {
    use ratatui::text::{Line, Span};
    let mut spans = Vec::with_capacity(3);
    if !before.is_empty() {
        spans.push(Span::raw(before.to_string()));
    }
    spans.push(cell);
    if !after.is_empty() {
        spans.push(Span::raw(after.to_string()));
    }
    Line::from(spans)
}

/// 命令列／搜尋列的游標文字：游標處反白（原型已驗證做法）。
///
/// Insert 編輯格的游標改由編輯器的 paint 結果繪製（`paint_text`），本函式
/// 只剩命令列／搜尋狀態列使用。
pub fn edit_line(chars: &[char], cursor: usize) -> ratatui::text::Line<'static> {
    use ratatui::style::{Color, Style};
    use ratatui::text::Span;
    let cursor = cursor.min(chars.len());
    let before: String = chars[..cursor].iter().collect();
    let (cell, after) = if cursor < chars.len() {
        (
            Span::styled(
                chars[cursor].to_string(),
                Style::default().bg(Color::White).fg(Color::Black),
            ),
            chars[cursor + 1..].iter().collect::<String>(),
        )
    } else {
        (
            Span::styled(" ".to_string(), Style::default().bg(Color::White)),
            String::new(),
        )
    };
    cursor_line(&before, cell, &after)
}

/// 編輯器 paint → ratatui 文字：非游標行原樣；游標行拆成
/// 「前段、反白游標格、後段」。反白游標格是字元、文末反白空白或硬換行 `⏎`。
fn paint_text(paint: &Paint) -> ratatui::text::Text<'static> {
    use ratatui::style::{Color, Style};
    use ratatui::text::{Line, Span, Text};

    let reverse = Style::default().bg(Color::White).fg(Color::Black);
    let mut lines: Vec<Line<'static>> = Vec::with_capacity(paint.lines.len());
    for line in &paint.lines {
        match &line.cursor {
            None => lines.push(Line::raw(line.text.clone())),
            Some(CursorCell::Char(i)) => {
                let before: String = line.text.chars().take(*i).collect();
                let mut rest = line.text.chars().skip(*i);
                let cell = match rest.next() {
                    Some(ch) => Span::styled(ch.to_string(), reverse),
                    // 游標在該行最後一字之後：畫反白空白（文末）。
                    None => Span::styled(" ".to_string(), Style::default().bg(Color::White)),
                };
                let after: String = rest.collect();
                lines.push(cursor_line(&before, cell, &after));
            }
            Some(CursorCell::Break) => {
                // 編輯器已為它保留 1 格寬度（`hard_break_glyph_is_one_cell_wide`）。
                lines.push(cursor_line(
                    &line.text,
                    Span::styled(BREAK_GLYPH.to_string(), reverse),
                    "",
                ));
            }
        }
    }
    Text::from(lines)
}

/// 字串版硬行切分（保留尾端空行），供折行與自動適寬共用。
pub(crate) fn hard_line_slices(text: &str) -> Vec<&str> {
    text.split('\n').collect()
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

/// 範圍編輯預覽文字（#110）：該格確認後會寫進去的原始文字，截斷到欄寬。
///
/// 合成規則與確認共用 [`compose`]；`insert_before` 為真即 `i`。預覽是單列
/// 顯示：格內換行沿用作用格的 [`BREAK_GLYPH`] 佔位，先算進顯示寬再截斷
/// （不把換行交給 `CellWidget`，否則非作用格只看得到第一行）。預覽不求值、
/// 不參與版面（ADR-0023），呼叫端只拿它替換最後繪製的顯示文字。
fn preview_text(base: &str, inserted: &str, insert_before: bool, width: u16) -> String {
    let composed = compose(base, inserted, insert_before);
    let one_line = composed.replace('\n', BREAK_GLYPH);
    split_at_display_width(&one_line, width as usize).0
}

/// 範圍編輯預覽（#110）：矩形、插入段與插入側；每幀由 `app` 的矩形與編輯器推導一次。
struct RangePreview {
    /// 矩形最上列。
    top: usize,
    /// 矩形最左欄。
    left: usize,
    /// 矩形最下列。
    bottom: usize,
    /// 矩形最右欄。
    right: usize,
    /// 本次工作階段的插入段。
    inserted: String,
    /// 插入段是否落在每格錨定內容之前（`i`）。
    insert_before: bool,
}

impl RangePreview {
    /// `(row, col)` 是否落在矩形內（作用格由呼叫端另行排除）。
    fn covers(&self, row: usize, col: usize) -> bool {
        (self.top..=self.bottom).contains(&row) && (self.left..=self.right).contains(&col)
    }
}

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

/// 整幅面積的 grid 區（供 `app` 每幀推導視窗與命中幾何；與 [`draw`] 內切分一致）。
pub(crate) fn grid_area(area: ratatui::layout::Rect) -> ratatui::layout::Rect {
    let (grid, _) = split_areas(area);
    grid
}

/// 繪製整個畫面：上方面板為 grid，下方一列為狀態列。
pub fn draw(frame: &mut Frame, state: &RenderState) {
    use crate::model::Address;

    // 按鍵綁定一覽覆蓋（#21）：全螢幕唯讀，不露底層 grid/狀態列。
    if state.help_visible {
        draw_help(frame, state.help_scroll);
        return;
    }
    // 公式速查覆蓋（#85）：全螢幕唯讀，不露底層 grid/狀態列。
    if state.cheat_sheet_visible {
        draw_cheat_sheet(frame, state.cheat_sheet_lines, state.cheat_sheet_scroll);
        return;
    }

    let area = frame.area();
    let (grid_area, status_area) = split_areas(area);
    // 防禦：越界表索引夾取（`app` 已保證有效，此處兜底不 panic）。
    let si = state
        .sheet
        .min(state.workbook.sheets.len().saturating_sub(1));
    // 視窗與列切片由 `app` 每幀推導一次（ADR-0011）；此處只畫，不重算、不夾取。
    let top = state.slice.viewport.top;
    let left = state.slice.viewport.left;
    let end_col = (left + state.slice.viewport.cols).min(MAX_COLS);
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
    // 範圍編輯預覽（#110）：矩形、插入段與插入側每幀推導一次。編輯器缺席或
    // 插入側未知（非範圍編輯）時沒有預覽；預覽不求值、不參與版面（ADR-0023）。
    let range_preview = state.range_edit.and_then(|(top, left, bottom, right)| {
        let editor = state.editor?;
        let insert_before = editor.insert_before()?;
        Some(RangePreview {
            top,
            left,
            bottom,
            right,
            inserted: editor.inserted_text(),
            insert_before,
        })
    });

    let mut header = vec![CellWidget::from("")];
    for c in left..end_col {
        header.push(CellWidget::from(col_name(c)));
    }
    let mut table_rows: Vec<Row> = vec![Row::new(header)];
    // #118：溢出掃描的左下界每幀只推導一次，否則每個可見列都重掃已用格。
    let spill_used_left = state
        .workbook
        .sheets
        .get(si)
        .and_then(|sheet| sheet.used_range())
        .map(|(_, used_left, _, _)| used_left);
    for (offset, layout) in state.slice.rows.iter().enumerate() {
        let r = top + offset;
        let sheet = &state.workbook.sheets[si];
        // #49：編輯中列以編輯器為內容來源參與換行/列高判定，已於推導時結算。
        let row_wrapped = layout.wrapped.is_some();
        let h = layout.height;
        let editing_row = state.editor.is_some() && r == state.cursor_row;
        // 每幀只為編輯列 paint 一次：同一份結果供溢出截斷頭與格內繪製。
        let paint = if editing_row {
            state
                .editor
                .map(|editor| editor.paint(sheet.col_width(state.cursor_col) as usize, h))
        } else {
            None
        };
        // 本列作用中格：游標或選取；編輯中必為游標格，故不需另列條件。
        let active_at = |c: usize| (r == state.cursor_row && c == state.cursor_col) || in_sel(r, c);
        // #47：來源欄在視窗左側外時，從左緣往左找最近候選（顯示非空或作用中），
        // 把候選到左緣的離屏欄接在可見欄前，交由同一支溢出演算法切片。
        // 掃描時每欄只讀一次顯示文字／欄寬／作用中旗標；結果反向後供前綴使用。
        let mut prefix: Vec<(String, u16, bool)> = Vec::new();
        if !row_wrapped && left > 0 {
            let mut found = false;
            // #118：起點以使用範圍與作用中欄為界，不隨遠端欄號走到第 0 欄；
            // 兩者都不在原點左側時 `start == left`，迴圈不做任何事。
            let scan_start = crate::ui::viewport::spill_scan_start(
                spill_used_left,
                left,
                r,
                state.cursor_row,
                state.cursor_col,
                sel,
            );
            for c in (scan_start..left.min(MAX_COLS)).rev() {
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
        // `widths_row` / `styles` 為「離屏前綴 + 可見欄」的合併序列，每列都建；
        // `texts` / `actives` / `spilled` 只在非折行列需要，折行列直接用切片文字。
        let prefix_len = prefix.len();
        let capacity = prefix_len + end_col - left;
        let mut texts: Vec<String> = Vec::new();
        let mut widths_row: Vec<u16> = Vec::with_capacity(capacity);
        let mut actives: Vec<bool> = Vec::new();
        let mut styles: Vec<Style> = Vec::with_capacity(capacity);
        if !row_wrapped {
            texts.reserve(capacity);
            actives.reserve(capacity);
        }
        for (text, width, active) in prefix {
            widths_row.push(width);
            // 離屏來源樣式不回溯；前綴格只用預設樣式。
            styles.push(Style::default());
            if !row_wrapped {
                texts.push(text);
                actives.push(active);
            }
        }
        for c in left..end_col {
            let is_cursor = r == state.cursor_row && c == state.cursor_col;
            let selected = in_sel(r, c);
            let is_editing = editing_row && is_cursor;
            let mut style = Style::default();
            if is_cursor {
                style = style.bg(Color::Blue).add_modifier(Modifier::BOLD);
            } else if selected {
                style = style.bg(Color::Yellow).fg(Color::Black);
            }
            styles.push(style);
            widths_row.push(sheet.col_width(c));
            if !row_wrapped {
                // 編輯中游標格以 paint 的截斷頭參與溢出長度計算（格內捲動：不外溢），
                // 繪製時再換為 paint 的可見硬行。
                let t = if is_editing {
                    paint
                        .as_ref()
                        .map(|paint| paint.head.clone())
                        .unwrap_or_default()
                } else {
                    cell_text(&sheet.get(r, c))
                };
                texts.push(t);
                actives.push(active_at(c));
            }
        }
        let spilled = if row_wrapped {
            Vec::new()
        } else {
            spill_row_display(&texts, &widths_row, &actives)
        };
        // 折行文字與顯示列高已於推導時算好（ADR-0011）：本列只取切片。
        let wrapped = layout.wrapped.as_ref();
        if wrapped.is_some() {
            debug_assert_eq!(
                prefix_len, 0,
                "wrapped row must not carry off-screen prefix"
            );
        }
        let mut cells = vec![CellWidget::from((r + 1).to_string())];
        for (gi, c) in (prefix_len..capacity).zip(left..end_col) {
            let is_cursor = r == state.cursor_row && c == state.cursor_col;
            // Insert 編輯格：垂直窗、逐硬行捲動與反白游標格全部取自 paint。
            if is_cursor
                && editing_row
                && let Some(paint) = paint.as_ref()
            {
                cells.push(CellWidget::from(paint_text(paint)).style(styles[gi]));
                continue;
            }
            // 範圍編輯預覽（#110）：矩形內非作用格改顯示確認後會寫進去的原始
            // 文字，截斷到欄寬並保留選取底色。`texts`／`spilled`／列高推導仍
            // 用真實內容，所以預覽不參與版面（ADR-0023）。
            if !is_cursor
                && let Some(preview) = &range_preview
                && preview.covers(r, c)
            {
                let base = sheet.get(r, c).editable_text();
                let text = preview_text(
                    &base,
                    &preview.inserted,
                    preview.insert_before,
                    sheet.col_width(c),
                );
                cells.push(
                    CellWidget::from(text).style(
                        styles[gi]
                            .fg(Color::DarkGray)
                            .add_modifier(Modifier::ITALIC),
                    ),
                );
                continue;
            }
            if let Some(per_col) = wrapped {
                // 折行分支：只顯自身折行，右空保持空白；游標/選取底色保留，借欄樣式短路。
                let lines = &per_col[gi - prefix_len];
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
        table_rows.push(Row::new(cells).height(h as u16));
    }

    let mut widths = vec![Constraint::Length(5)];
    widths.extend(
        (left..end_col).map(|c| Constraint::Length(state.workbook.sheets[si].col_width(c))),
    );
    let mut table_state = TableState::default();
    // #91：標題列顯示檔名 basename；沒有存檔目標顯示「未命名」。
    let title = match &state.file_name {
        Some(name) => format!("excel-rs — {name}"),
        None => "excel-rs — 未命名".to_string(),
    };
    frame.render_stateful_widget(
        Table::new(table_rows, widths)
            .block(Block::default().borders(Borders::ALL).title(title))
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
        if state.unsaved { " [+]" } else { "" },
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
        // #122：右端大小寫指示，提前算輸入列寬（尾端游標格佔 1 欄）判斷是否放得下。
        let indicator = case_indicator(state.case_sensitive);
        let input_width = prefix.len()
            + display_width(&buf.iter().collect::<String>())
            + usize::from(state.cmd_cursor >= buf.len());
        frame.render_widget(Paragraph::new(Line::from(spans)), status_area);
        // #122：指示只在搜尋輸入；整段放不下（含 1 欄間隔）就整個省略，不擠輸入文字。
        if state.mode == Mode::Search
            && input_width + 1 + display_width(&indicator) <= status_area.width as usize
        {
            frame.render_widget(
                Paragraph::new(Line::from(indicator)).alignment(ratatui::layout::Alignment::Right),
                status_area,
            );
        }
        return;
    }
    // 公式列（#83）與公式提示列（#84）：狀態區第 2、3 列各一行，依終端顯示寬
    // 截斷、不換行；提示文字由 `app` 每幀推導，本層只排版。
    let width = status_area.width as usize;
    let formula_line = split_at_display_width(&state.formula_line, width).0;
    let hint_line = split_at_display_width(&state.hint_line, width).0;
    let lines = ratatui::text::Text::from(vec![
        ratatui::text::Line::from(status),
        ratatui::text::Line::from(formula_line),
        ratatui::text::Line::from(hint_line),
    ]);
    frame.render_widget(Paragraph::new(lines), status_area);
}

/// 搜尋大小寫標記（#122）：`aa` 不敏感、`Aa` 敏感；命中訊息與輸入列共用。
pub fn case_marker(case_sensitive: bool) -> &'static str {
    if case_sensitive { "Aa" } else { "aa" }
}

/// 搜尋輸入列右端指示（`[aa]`／`[Aa]`，#122；寬度由顯示寬量測）。
pub fn case_indicator(case_sensitive: bool) -> String {
    format!("[{}]", case_marker(case_sensitive))
}

/// 左對齊右補空格至目標顯示寬（#26 直欄對齊；寬度經共用 `text` 量測）。
fn help_pad_to(s: &str, width: usize) -> String {
    let w = display_width(s);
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
            *w = (*w).max(display_width(cell));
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
/// 框內最後一列固定為 [`OVERLAY_FOOTER`]（#107），不隨 `scroll` 移動。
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
    draw_overlay(frame, crate::vim::HELP_BLOCK_TITLE, &lines, scroll);
}

/// 按鍵綁定一覽總行數（標題 + 欄頭 + 群標題 + 條目，#23 捲動上限依據）。
pub fn help_total_lines() -> usize {
    2 + crate::vim::HELP_GROUPS.len() + crate::vim::help_entries().len()
}

/// 公式速查覆蓋框標題（#85）：內容行由公式模組產生，框與標題屬渲染層。
pub const CHEAT_SHEET_BLOCK_TITLE: &str = "公式速查 (Esc/q/F1 關閉)";

/// 公式速查覆蓋（#85 全螢幕唯讀）：只排版；內容行由 `app` 從公式模組推導
/// 後經 [`RenderState::cheat_sheet_lines`] 傳入。行偏移夾取於
/// `0..=overlay_max_scroll(總行, 可見)`，超界不 panic；框內最後一列同樣
/// 固定為 [`OVERLAY_FOOTER`]（#107）。
pub fn draw_cheat_sheet(frame: &mut Frame, lines: &[String], scroll: usize) {
    use ratatui::text::Line;

    let lines: Vec<Line> = lines.iter().map(|line| Line::from(line.clone())).collect();
    draw_overlay(frame, CHEAT_SHEET_BLOCK_TITLE, &lines, scroll);
}

/// 全螢幕覆蓋底部固定說明列（#107）：滑鼠手勢與交還終端機原生選取的方法。
///
/// 一覽與公式速查共用同一行；以全形 `｜` 分隔，避免 ASCII `|` 干擾一覽的
/// 直欄對齊斷言。內容不隨捲動移動，矮視窗由渲染層夾取。
pub const OVERLAY_FOOTER: &str =
    "點擊移動/拖曳選取/滾輪捲動｜複製 Shift/Alt/Option(依終端機)或 :set mouse off";

/// 覆蓋框的固定開銷列數（上邊框 + 下邊框 + footer；#107）。
const OVERLAY_CHROME_ROWS: u16 = 3;

/// 兩個全螢幕覆蓋共用的框＋固定 footer 排版（#107）。
///
/// 清底後只畫一次邊框與標題，再把框內切成內容（最後一列以外）與 footer；
/// 內容只取可見切片（不用 `Paragraph::scroll`，寬字元下更穩），footer 不隨
/// `scroll` 移動。矮視窗夾取：框內沒有列時只畫邊框，不 panic。
fn draw_overlay(frame: &mut Frame, title: &str, lines: &[ratatui::text::Line<'_>], scroll: usize) {
    let area = frame.area();
    let visible = overlay_visible_lines(area.height);
    let scroll = scroll.min(overlay_max_scroll(lines.len(), visible));
    // 全螢幕覆蓋前先清底，避免捲動前後寬字元殘留（TestBackend 重繪必清）。
    frame.render_widget(Clear, area);
    let block = Block::default().borders(Borders::ALL).title(title);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    // 框內最後一列固定給 footer；其餘給內容（矮窗夾成 0，只畫邊框）。
    let footer_rows = u16::from(inner.height > 0);
    let content_height = inner.height.saturating_sub(footer_rows);
    let content_area = Rect {
        height: content_height,
        ..inner
    };
    let footer_area = Rect {
        y: inner.y + content_height,
        height: footer_rows,
        ..inner
    };
    let end = (scroll + visible).min(lines.len());
    let view: Vec<_> = lines[scroll..end].to_vec();
    if content_area.height > 0 {
        frame.render_widget(Paragraph::new(view), content_area);
    }
    if footer_area.height > 0 {
        frame.render_widget(Paragraph::new(OVERLAY_FOOTER), footer_area);
    }
}

/// 全螢幕覆蓋內容可見行數（高扣上下邊框與固定 footer；至少 1；#23 一覽與
/// #85 公式速查共用，#107 同步扣掉 footer）。
pub fn overlay_visible_lines(area_height: u16) -> usize {
    (area_height.saturating_sub(OVERLAY_CHROME_ROWS) as usize).max(1)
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

/// 覆蓋最大捲動偏移（總行 - 可見，飽和 0；兩個全螢幕覆蓋共用）。
pub fn overlay_max_scroll(total_lines: usize, visible: usize) -> usize {
    total_lines.saturating_sub(visible)
}

/// 按鍵綁定一覽最大捲動偏移（#23 夾取）。
pub fn help_max_scroll(visible: usize) -> usize {
    overlay_max_scroll(help_total_lines(), visible)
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
    fn autofit_width_uses_longest_hard_line() {
        assert_eq!(autofit_width("abc\ndefgh"), 5);
        assert_eq!(autofit_width("中\nab"), 2);
        assert_eq!(autofit_width("abc"), 3);
        assert_eq!(autofit_width(""), 0);
    }

    #[test]
    fn hard_break_glyph_is_one_cell_wide() {
        // 編輯器為硬換行保留 1 格寬度；渲染層畫反白 `⏎` 時不得多佔一格。
        assert_eq!(crate::text::display_width("⏎"), 1);
    }

    #[test]
    fn paint_converts_to_plain_and_reverse_video_lines() {
        use crate::editor::{CursorCell, Paint, PaintLine};
        use ratatui::style::{Color, Style};

        let paint = Paint {
            head: String::new(),
            lines: vec![
                PaintLine {
                    text: "plain".to_string(),
                    cursor: None,
                },
                PaintLine {
                    text: "hello".to_string(),
                    cursor: Some(CursorCell::Char(2)),
                },
                PaintLine {
                    text: "abc".to_string(),
                    cursor: Some(CursorCell::Char(3)),
                },
                PaintLine {
                    text: "line".to_string(),
                    cursor: Some(CursorCell::Break),
                },
                PaintLine {
                    text: String::new(),
                    cursor: Some(CursorCell::Char(0)),
                },
            ],
        };
        let text = paint_text(&paint);
        assert_eq!(text.lines.len(), paint.lines.len());
        let styled = Style::default().bg(Color::White).fg(Color::Black);

        // 非游標行原樣輸出。
        let spans = &text.lines[0].spans;
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].content.as_ref(), "plain");
        assert_eq!(spans[0].style, Style::default());

        // 行中游標：前段、反白字元、後段。
        let spans = &text.lines[1].spans;
        assert_eq!(spans.len(), 3);
        assert_eq!(spans[0].content.as_ref(), "he");
        assert_eq!(spans[0].style, Style::default());
        assert_eq!(spans[1].content.as_ref(), "l");
        assert_eq!(spans[1].style, styled);
        assert_eq!(spans[2].content.as_ref(), "lo");
        assert_eq!(spans[2].style, Style::default());

        // 文末游標：反白空白（不帶前景色）。
        let spans = &text.lines[2].spans;
        assert_eq!(spans.len(), 2);
        assert_eq!(spans[0].content.as_ref(), "abc");
        assert_eq!(spans[1].content.as_ref(), " ");
        assert_eq!(spans[1].style, Style::default().bg(Color::White));

        // 硬換行：反白 `⏎` 接在可見行文字之後。
        let spans = &text.lines[3].spans;
        assert_eq!(spans.len(), 2);
        assert_eq!(spans[0].content.as_ref(), "line");
        assert_eq!(spans[1].content.as_ref(), "⏎");
        assert_eq!(spans[1].style, styled);

        // 空行游標：只有反白空白。
        let spans = &text.lines[4].spans;
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].content.as_ref(), " ");
        assert_eq!(spans[0].style, Style::default().bg(Color::White));
    }
}
