//! 終端機渲染：grid 視窗 + 狀態列。
//!
//! 每幀全量重繪視窗可見區（只渲染視窗切片，大表可看不卡由 `app`
//! 的 viewport 切片保證）。
//!
//! 依賴方向：`ui` 只依 `model` / `vim` / `editor` / `text`（型別與共用
//! primitive），不依 `app`；由 `app` 組出 [`RenderState`] 後呼叫 [`draw`]
//! （單向 `app → ui`）。覆蓋的種類與渲染輸入（[`OverlayKind`]／
//! [`OverlayRender`]）定義在本層，`overlay` 模組單向取用，`ui` 不依賴
//! `overlay`（ADR-0051 §4）。

pub mod pane;
pub mod row;
pub mod viewport;

use std::time::SystemTime;

use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    widgets::{Block, Borders, Cell as CellWidget, Clear, Paragraph, Row, Table, TableState},
};

use crate::editor::{Editor, PaneLayout, compose};
use crate::model::{
    Align, Cell as ModelCell, CellStyle, Fill, MergeRect, Workbook, Worksheet, col_name,
};
use crate::selection::SelectionFootprint;
use crate::text::{char_display_width, display_width, split_at_display_width};
use crate::vim::Mode;

use self::pane::PaneSlices;
use self::row::RowCell;
use self::viewport::{COLUMN_SPACING, Slice};

/// 行首欄寬（列號欄，`Table` 第一欄 `Length(5)`）。
pub const ROW_HEADER_W: u16 = 5;
/// 表格外框佔寬（左右 `Borders::ALL` 各 1）。
pub const TABLE_BORDER_W: u16 = 2;
/// 凍結分割線欄寬（#198）：垂直分割線佔一欄，水平分割線佔一列。
pub const DIVIDER_W: u16 = 1;
/// 固定開銷（行首欄 + 外框）。
pub const GRID_OVERHEAD_W: u16 = ROW_HEADER_W + TABLE_BORDER_W;

/// 硬換行佔位字形：範圍編輯的單列預覽使用（顯示寬 1）。Edit 的 `⏎` 佔位
/// 已由 ADR-0058 退場。
const BREAK_GLYPH: &str = "⏎";

/// 凍結分割線字形（#198）：垂直線、水平線、交角。
const VERTICAL_DIVIDER: &str = "│";
const HORIZONTAL_DIVIDER: &str = "─";
const CROSS_DIVIDER: &str = "┼";

/// 搜尋命中格底色（#162）：深綠，避免亮綠底把終端預設前景洗淡。
const SEARCH_HIT_BG: Color = Color::Rgb(0, 95, 0);
/// 搜尋命中格前景（#162）：固定白色，淺色主題下也不依賴終端預設前景。
const SEARCH_HIT_FG: Color = Color::White;

/// 填色格的自動前景（#200）：相對亮度大於 0.5 用黑，否則白。
///
/// 亮度以 sRGB 通道（0.0–1.0）計算 `0.2126R + 0.7152G + 0.0722B`，只在渲染
/// 時決定，不進模型、不寫檔（ADR-0048 §6）。
fn auto_foreground(fill: Fill) -> Color {
    let rgb = fill.rgb();
    let channel = |shift: u32| f64::from((rgb >> shift) & 0xFF) / 255.0;
    let luminance = 0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0);
    if luminance > 0.5 {
        Color::Black
    } else {
        Color::White
    }
}

/// `0xRRGGBB` → ratatui 24-bit 顏色。
fn rgb_color(rgb: u32) -> Color {
    Color::Rgb(
        ((rgb >> 16) & 0xFF) as u8,
        ((rgb >> 8) & 0xFF) as u8,
        (rgb & 0xFF) as u8,
    )
}

/// 儲存格的底層樣式（#200、#201）：填色是 `bg`，字色是 `fg`。
///
/// 明設字色蓋過自動前景；沒有字色但有填色時用自動前景；兩者都沒有就留終端
/// 預設（不渲染活頁簿的預設字色，ADR-0049 §4）。水平對齊不影響顏色
/// （ADR-0060 §8），由 `ui::row` 在排版層處理。
fn cell_style(style: CellStyle) -> Style {
    let mut out = Style::default();
    if let Some(fill) = style.fill {
        out = out.bg(rgb_color(fill.rgb()));
    }
    match style.font_colour {
        Some(colour) => out.fg(rgb_color(colour.rgb())),
        None => match style.fill {
            Some(fill) => out.fg(auto_foreground(fill)),
            None => out,
        },
    }
}

/// 一格（或它所屬合併區域的錨點）的樣式（ADR-0038 §6、ADR-0059）。
///
/// 合併區域整區用錨點的樣式：覆蓋格沒有自己的格，而多列合併的錨點可能不在
/// 本列。`region` 是 `MergeRect::covering` 或 `Worksheet::merge_at` 的回傳值。
fn region_style(sheet: &Worksheet, region: Option<MergeRect>, row: usize, col: usize) -> CellStyle {
    let (row, col) = region.map_or((row, col), |merge| (merge.top, merge.left));
    sheet.get(row, col).style
}

/// 游標格的提示樣式（ADR-0061）：藍底粗體；無填色／字色的格與欄列標頭共用。
fn cursor_style() -> Style {
    Style::default()
        .bg(Color::Blue)
        .add_modifier(Modifier::BOLD)
}

/// 選取格的提示樣式（ADR-0061）：黃底黑字；無填色／字色的格與欄列標頭共用。
fn selection_style() -> Style {
    Style::default().bg(Color::Yellow).fg(Color::Black)
}

/// 欄列標頭的高亮（ADR-0061 §2 修訂）：中性灰底白字，游標那一欄／列再加粗。
///
/// 不沿用游標藍／選取黃：同色標頭會與格游標黏成一塊（2026-11-27 回報）。
/// `cursor` 與 `footprint` 是同一軸上的 1 維範圍（欄或列），`index` 是該軸
/// 的索引。
fn header_style(index: usize, cursor: (usize, usize), footprint: (usize, usize)) -> Style {
    let header = Style::default().bg(Color::DarkGray).fg(Color::White);
    if (cursor.0..=cursor.1).contains(&index) {
        header.add_modifier(Modifier::BOLD)
    } else if (footprint.0..=footprint.1).contains(&index) {
        header
    } else {
        Style::default()
    }
}

/// 垂直分割線格：該列的顯示列高有幾條畫面列就幾個 `│`（ADR-0046 §4 修訂）。
///
/// `Table` 的一格只把 `Text` 由上往下貼齊；單列的 `│` 在顯示列高 > 1 的續行
/// 會留白，分割線因此斷掉。表頭列與水平分割線列高度都是 1，維持單一字形。
fn divider_cell(display_height: usize) -> CellWidget<'static> {
    let lines = vec![ratatui::text::Line::from(VERTICAL_DIVIDER); display_height];
    CellWidget::from(ratatui::text::Text::from(lines))
}

/// 全螢幕覆蓋的種類：`ui` 按它選排版器，`overlay` 按它選規格。
///
/// 定義在渲染層（下層）而非 `overlay` 模組，`overlay` 單向取用，
/// `ui` 因此不依賴 `overlay`（ADR-0051 §4）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayKind {
    /// 按鍵綁定一覽（`?`／`:help`；#21／#199）。
    Help,
    /// 公式速查（`F1`；#85）。
    CheatSheet,
    /// 書籤清單（`:marks`；#195／#196）。
    Marks,
    /// 工作表清單（`:sheets`；#206）。
    Sheets,
}

/// 覆蓋的渲染輸入（`app` 每幀組一次，`ui` 只按 [`OverlayKind`] 排版）。
///
/// 一次只有一個覆蓋，所以欄位是同一份資料而不是三個 `*_visible`；哪些欄位
/// 有作用由 `kind` 決定（一覽自己組列、速查與清單取 `lines`、只有清單有
/// `cursor` 與 `preview`）。
pub struct OverlayRender<'a> {
    /// 覆蓋種類。
    pub kind: OverlayKind,
    /// 內容行（一覽由本層自己組，傳空；速查與清單由 `app` 推導）。
    pub lines: &'a [String],
    /// 垂直捲動偏移（`layout` 已夾取）。
    pub scroll: usize,
    /// 水平偏移（只有一覽非 0；`layout` 已夾取）。
    pub h_offset: usize,
    /// 清單游標（清單類才有）。
    pub cursor: Option<usize>,
    /// footer 上方的預覽列（只有書籤清單有；不含 `預覽：` 標籤）。
    pub preview: Option<&'a str>,
}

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
    /// 選取足跡（原始選取經合併區域擴張；Normal 為游標格或它所在的合併區域，#187）。
    pub footprint: SelectionFootprint,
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
    /// 自動換行（`W`）；決定編輯窗格的寬度（ADR-0058 §2）。
    pub wrap: bool,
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
    /// 要畫出來的命中格（列主序；由 `app` 快取，#162；Esc 清除後給空，#202）。
    ///
    /// `ui` 只對視窗內命中格套用底色；集合本身不在此重算，也不改寬度、
    /// 溢出顯示、自動換行或編輯窗格。
    pub hits: &'a [(usize, usize)],
    /// 未存檔變更（狀態列尾 ` [+]` 標記）。
    pub unsaved: bool,
    /// 存檔目標的檔名（basename；`None` 表示未命名，標題列用，#91）。
    pub file_name: Option<String>,
    /// 開著的覆蓋與它的渲染輸入（一次只開一個；`None` 表示一般畫面）。
    pub overlay: Option<OverlayRender<'a>>,
    /// 游標格上的書籤指示（`◆a`／`◆ab`；空字串表示沒有；`app` 每幀算，#195）。
    pub marks_here: String,
    /// 當機還原 modal（`Some` 時置中覆蓋在一般畫面上；#154）。
    pub recovery: Option<RecoveryView>,
}

impl RenderState<'_> {
    /// 該格是否為要畫出來的命中（#162；Esc 清除後 `hits` 為空，#202）。
    pub fn is_hit(&self, row: usize, col: usize) -> bool {
        self.hits.binary_search(&(row, col)).is_ok()
    }
}

/// 當機還原 modal 的顯示內容（`app` 組，`ui` 只排版；#154）。
pub struct RecoveryView {
    /// 主檔路徑。
    pub main_path: String,
    /// 主檔狀態字（較舊／不存在／時間相同）。
    pub main_state: &'static str,
    /// 暫存檔路徑。
    pub autosave_path: String,
    /// 暫存時間（本地 `YYYY-MM-DD HH:MM:SS`）。
    pub autosave_time: String,
    /// 上一次選擇的失敗原因（下一次選擇時由 `app` 清除）。
    pub error: Option<String>,
    /// `s` 之後的另存輸入列（#155；`None` 時只有三選）。
    pub save_as: Option<RecoverySaveAsView>,
}

/// 當機還原 modal 的另存輸入列（#155）：路徑文字與文字游標。
pub struct RecoverySaveAsView {
    /// 目前輸入的路徑（字元）。
    pub text: Vec<char>,
    /// 文字游標（字元索引 `0..=len`）。
    pub cursor: usize,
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
/// Insert edit 的游標改由編輯窗格繪製（`pane_caret_text`），本函式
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

/// 窗格欄在一個繪製列上的文字：文字游標所在的字元畫成反白塊（文末則畫
/// 反白空白），其餘畫面列原樣。
fn pane_caret_text(lines: &[String], line: usize, col: usize) -> ratatui::text::Text<'static> {
    use ratatui::style::{Color, Style};
    use ratatui::text::{Line, Span, Text};

    let reverse = Style::default().bg(Color::White).fg(Color::Black);
    let mut out: Vec<Line<'static>> = Vec::with_capacity(lines.len());
    for (index, text) in lines.iter().enumerate() {
        if index != line {
            out.push(Line::raw(text.clone()));
            continue;
        }
        let before: String = text.chars().take(col).collect();
        let mut rest = text.chars().skip(col);
        let cell = match rest.next() {
            Some(ch) => Span::styled(ch.to_string(), reverse),
            // 游標在該行最後一字之後：畫反白空白（文末）。
            None => Span::styled(" ".to_string(), Style::default().bg(Color::White)),
        };
        let after: String = rest.collect();
        out.push(cursor_line(&before, cell, &after));
    }
    Text::from(out)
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
///
/// 全螢幕覆蓋（一覽／公式速查／清單）優先且與當機還原 modal 互斥；
/// 一次只開一個覆蓋由 `overlay` 模組保證，這裡只按種類選排版器。modal 疊在
/// 一般畫面上，只有一條畫幀路徑（#154、#195）。
pub fn draw(frame: &mut Frame, state: &RenderState) {
    if let Some(overlay) = &state.overlay {
        match overlay.kind {
            // 按鍵綁定一覽覆蓋（#21）：全螢幕唯讀，不露底層 grid/狀態列。
            OverlayKind::Help => draw_help(frame, overlay.scroll, overlay.h_offset),
            // 公式速查覆蓋（#85）：全螢幕唯讀，不露底層 grid/狀態列。
            OverlayKind::CheatSheet => {
                draw_cheat_sheet(frame, overlay.lines, overlay.scroll);
            }
            // 書籤清單覆蓋（#195／#196）：全螢幕可導覽清單，不露底層 grid/狀態列。
            OverlayKind::Marks => draw_marks(
                frame,
                overlay.lines,
                overlay.scroll,
                overlay.cursor,
                overlay.preview,
            ),
            // 工作表清單覆蓋（#206）：同一個清單排版，沒有附加列。
            OverlayKind::Sheets => {
                draw_sheets(frame, overlay.lines, overlay.scroll, overlay.cursor)
            }
        }
        return;
    }
    draw_main(frame, state);
    if let Some(recovery) = &state.recovery {
        draw_recovery(frame, recovery);
    }
}

/// 當幀編輯窗格的幾何：可見欄槽位範圍、各欄寬、繪製列範圍與高度（ADR-0058）。
struct PaneGeometry {
    /// 窗格覆蓋的可見欄槽位範圍（對齊 `visible_cols` 的索引）。
    cols: std::ops::Range<usize>,
    /// 窗格各欄的顯示寬，左到右。
    widths: Vec<u16>,
    /// 窗格第一條畫面列所在的繪製列 offset。
    row_start: usize,
    /// 窗格最後一列的下一列 offset（同一段）。
    row_end: usize,
    /// 窗格高度（還能畫幾條畫面列；見下方預算說明）。
    height: usize,
    /// 窗格寬（顯示欄數）。
    width: usize,
    /// 編輯格（合併時整個區域）自己的 slot 範圍：窗格再寬也一定蓋掉它
    /// （ADR-0058 §2）。
    cell: std::ops::Range<usize>,
    /// 編輯格的水平對齊與保留游標欄（ADR-0060 §10）。
    align: Option<Align>,
    reserve: bool,
}

/// 由當幀切片、游標與換行設定推導編輯窗格幾何（ADR-0058 §2、§6）。
///
/// 欄：`W` 關閉時從編輯欄鋪到同一段的可見右緣；`W` 開啟或範圍編輯的作用格
/// 只到該格（合併錨點為整個區域）的右緣。列：一律到同一段的最後一條畫面列，
/// 範圍編輯的作用格只佔本列（預覽不參與版面，ADR-0023）。
/// 游標列或游標欄不在當幀切片裡時回 `None`（防禦：`app` 保證跟隨）。
fn pane_geometry(
    sheet: &Worksheet,
    slice: &Slice,
    cursor: (usize, usize),
    wrap: bool,
    range_edit: bool,
) -> Option<PaneGeometry> {
    let (row, _) = cursor;
    let frozen_rows = slice.frozen.len();
    let mut row_start = None;
    for offset in 0..slice.data_row_count() {
        let drawn = slice.data_row(offset)?;
        if drawn.row == row && drawn.frozen == (row < frozen_rows) {
            row_start = Some(offset);
            break;
        }
    }
    let row_start = row_start?;
    // 向右：換行格與範圍編輯的作用格都只到本格（矩形內其他格的預覽不被蓋掉，
    // ADR-0023）；其餘鋪到同一段的可見右緣。向下：範圍編輯只佔本列（版面不動），
    // 其餘到同一段的最後一條畫面列。
    let row_end = if range_edit {
        row_start + 1
    } else if row < frozen_rows {
        frozen_rows
    } else {
        slice.data_row_count()
    };
    // 窗格高度是「還能畫幾條畫面列」，不是各列列高相加：列高各自封頂在行預算，
    // 相加可能超過畫面（矮終端時 ratatui 只畫得下前面幾條）。可捲動段的預算
    // 是 `viewport.lines` 扣掉上方已用掉的列；凍結段沒有同一份預算，取列高和。
    let rows_from_start = (row_start..row_end)
        .filter_map(|offset| slice.data_row(offset).map(|drawn| drawn.layout.height));
    let sum_from_start = rows_from_start.sum::<usize>().max(1);
    let height = if row < frozen_rows {
        sum_from_start
    } else {
        let above: usize = (frozen_rows..row_start)
            .filter_map(|offset| slice.data_row(offset).map(|drawn| drawn.layout.height))
            .sum();
        sum_from_start.min(slice.viewport.lines.saturating_sub(above).max(1))
    };
    // 欄範圍與寬度由 `viewport::pane_columns` 推導：`app` 做垂直移動時要用同
    // 一份寬度，兩邊不能各算一次。
    let pane = viewport::pane_columns(sheet, slice.viewport, cursor, wrap, range_edit)?;
    // 游標貼在格的右緣時多收右鄰一欄（ADR-0060 §10）：那一欄只畫游標，
    // 不屬於對齊框，也不進 `width`（折行寬）。
    let mut cols = pane.cols.clone();
    let mut widths = pane.widths.clone();
    if let Some(gutter) = pane.gutter {
        widths.push(gutter);
        cols.end += 1;
    }
    Some(PaneGeometry {
        cols,
        widths,
        row_start,
        row_end,
        height,
        width: pane.width,
        cell: pane.cell.clone(),
        align: pane.align,
        reserve: pane.reserve,
    })
}

/// grid 與狀態列（一般畫面）；覆蓋層由 [`draw`] 在其上疊加。
fn draw_main(frame: &mut Frame, state: &RenderState) {
    let area = frame.area();
    let (grid_area, status_area) = split_areas(area);
    // 防禦：越界表索引夾取（`app` 已保證有效，此處兜底不 panic）。
    let si = state
        .sheet
        .min(state.workbook.sheets.len().saturating_sub(1));
    // 視窗與列切片由 `app` 每幀推導一次（ADR-0011）；此處只畫，不重算、不夾取。
    let sheet = &state.workbook.sheets[si];
    let sheet_total = state.workbook.sheet_count();
    let sheet_name: &str = state
        .workbook
        .sheets
        .get(si)
        .map(|s| s.name.as_str())
        .unwrap_or("?");
    // 游標所在的合併區域：整區都畫游標樣式，內容與插入游標反白留在錨點。
    let cursor_merge = sheet.merge_at(state.cursor_row, state.cursor_col);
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
    // 欄列標頭高亮（ADR-0061）：游標區域藍、足跡其餘欄列黃；游標在合併
    // 區域時整個區域都算游標（與格高亮一致）。
    let footprint = state.footprint.bounds();
    let (footprint_top, footprint_left, footprint_bottom, footprint_right) = footprint;
    let (cursor_top, cursor_left, cursor_bottom, cursor_right) = cursor_merge.map_or(
        (
            state.cursor_row,
            state.cursor_col,
            state.cursor_row,
            state.cursor_col,
        ),
        |merge| (merge.top, merge.left, merge.bottom, merge.right),
    );
    let column_header_style = |col: usize| {
        header_style(
            col,
            (cursor_left, cursor_right),
            (footprint_left, footprint_right),
        )
    };
    let row_header_style = |row: usize| {
        header_style(
            row,
            (cursor_top, cursor_bottom),
            (footprint_top, footprint_bottom),
        )
    };

    // 每列顯示文字由 `ui::row` 每幀推導一次（ADR-0030）；本層只做樣式與模式覆蓋。
    let display = row::RowDisplay::new(
        sheet,
        state.slice,
        (state.cursor_row, state.cursor_col),
        state.editor.is_some(),
        Some(footprint),
    );
    let frozen_cols = display.frozen_cols();
    let cols = display.cols();
    let has_col_divider = state.slice.has_col_divider();
    let frozen_len = frozen_cols.len();
    // 可見欄的串接順序：凍結欄、分割線欄、可捲動欄（2×2 由串接自然形成）。
    let visible_cols: Vec<usize> = frozen_cols.chain(cols).collect();

    // 編輯窗格（ADR-0058）：寬度看換行設定、範圍到編輯格所在的段；每幀算一次。
    let pane_geom = state.editor.and_then(|_| {
        pane_geometry(
            sheet,
            state.slice,
            (state.cursor_row, state.cursor_col),
            state.wrap,
            state.range_edit.is_some(),
        )
    });
    let pane_slices = match (&pane_geom, state.editor) {
        (Some(geom), Some(editor)) => Some(PaneSlices::new(
            &editor.paint(
                PaneLayout {
                    width: geom.width,
                    align: geom.align,
                    reserve: geom.reserve,
                },
                geom.height,
            ),
            &geom.widths,
        )),
        _ => None,
    };
    // 編輯格的明設字色（ADR-0059 §6）：窗格文字（含被覆蓋的欄）跟它走，
    // 被覆蓋的格仍保留自己的填色。
    let editing_font = state.editor.and_then(|_| {
        region_style(sheet, cursor_merge, state.cursor_row, state.cursor_col).font_colour
    });

    let mut header = vec![CellWidget::from("")];
    for (index, c) in visible_cols.iter().copied().enumerate() {
        if has_col_divider && index == frozen_len {
            header.push(divider_cell(1));
        }
        header.push(CellWidget::from(col_name(c)).style(column_header_style(c)));
    }
    // 凍結列之後、可捲動列之前的一列：水平分割線（`─`；交角 `┼`）。
    let divider_row = || {
        let mut cells = vec![CellWidget::from(
            HORIZONTAL_DIVIDER.repeat(ROW_HEADER_W as usize),
        )];
        for (index, c) in visible_cols.iter().copied().enumerate() {
            if has_col_divider && index == frozen_len {
                cells.push(CellWidget::from(CROSS_DIVIDER));
            }
            cells.push(CellWidget::from(
                HORIZONTAL_DIVIDER.repeat(sheet.col_width(c) as usize),
            ));
        }
        Row::new(cells).height(DIVIDER_W)
    };
    let mut table_rows: Vec<Row> = vec![Row::new(header)];
    let frozen_rows = state.slice.frozen.len();
    let has_row_divider = state.slice.has_row_divider();
    let data_rows = state.slice.data_row_count();
    let mut pane_line = 0usize;
    for offset in 0..data_rows {
        if has_row_divider && offset == frozen_rows {
            table_rows.push(divider_row());
        }
        let Some(drawn) = state.slice.data_row(offset) else {
            debug_assert!(false, "data_row must cover every drawn row");
            continue;
        };
        let r = drawn.row;
        let h = drawn.layout.height;
        let editing_row = state.editor.is_some() && r == state.cursor_row;
        // 顯示文字由 `ui::row` 每列推導（ADR-0030）；本層只做樣式與模式覆蓋。
        let texts = if drawn.frozen {
            display.frozen_row(offset)
        } else {
            display.row(offset - frozen_rows)
        };
        // 窗格覆蓋本列嗎：列在窗格範圍內，而且還有窗格行可放（ADR-0058）。
        // `reach` 是這幾條畫面列蓋到的欄數：文字沒碰到的欄看得到自己的內容。
        // 編輯格自己的欄另有保證：靠右的窗格往左鋪時，空緩衝或短行只碰到
        // 右緣，那幾欄仍要被窗格取代（ADR-0058 §2）。
        let (covered, reach, cell_start) = match (&pane_slices, &pane_geom) {
            (Some(slices), Some(geom)) => {
                let covered = offset >= geom.row_start
                    && offset < geom.row_end
                    && pane_line < slices.line_count();
                let reach = if covered {
                    slices.reach(pane_line, h)
                } else {
                    0
                };
                (covered, reach, geom.cell.start)
            }
            _ => (false, 0, usize::MAX),
        };
        let cell_end = pane_geom.as_ref().map_or(0, |geom| geom.cell.end);
        let mut cells = vec![CellWidget::from((r + 1).to_string()).style(row_header_style(r))];
        // 本列的合併區域（含多列合併的覆蓋列）：用於整區著色。
        let row_merges: Vec<MergeRect> = sheet.merges_in_row(r).collect();
        for (index, (cell, c)) in texts
            .into_iter()
            .zip(visible_cols.iter().copied())
            .enumerate()
        {
            let RowCell {
                text,
                borrowed_from,
            } = cell;
            // 凍結欄與可捲動欄之間是垂直分割線（`│`）：顯示列高 > 1 時續行
            // 也要有線（單列 Cell 只有第一條畫面列有字形，ADR-0046 §4 修訂）。
            if index == frozen_len && has_col_divider {
                cells.push(divider_cell(h));
            }
            let region = MergeRect::covering(&row_merges, r, c);
            // #200／#201：填色與字色是畫面底層；合併區域整區用錨點的樣式
            // （覆蓋格沒有自己的格）。
            let base_style = region_style(sheet, region, r, c);
            // ADR-0059：借欄續格的字色跟來源文字走，續格自己的字色不參與。
            // 合併覆蓋格不查 `borrowed_from`（錨點可能不在本列），它的樣式
            // 已由上面的 `region` 分支給。
            let font = match borrowed_from {
                Some(col) if region.is_none() => sheet.get(r, col).style.font_colour,
                _ => base_style.font_colour,
            };
            let styled = base_style.fill.is_some() || font.is_some();
            let at_cursor = r == state.cursor_row && c == state.cursor_col;
            // 游標塗滿整個合併矩形（ADR-0038 §6）；選取色由足跡決定（#187）。
            let is_cursor = at_cursor || cursor_merge.is_some_and(|merge| merge.contains(r, c));
            let selected = state.footprint.contains(r, c);
            let hit = state.is_hit(r, c)
                || region.is_some_and(|merge| state.is_hit(merge.top, merge.left));
            let mut style = cell_style(CellStyle {
                fill: base_style.fill,
                font_colour: font,
                alignment: base_style.alignment,
            });
            // #200／#201：提示不得抹掉填色或字色；有樣式（填色或字色）的格
            // 改用屬性提示，前景仍是格自己的字色／自動前景。沒有樣式的格維持
            // 既有樣式（游標藍底、選取黃底、命中綠底）。
            //
            // Insert 的編輯格例外：文字游標由編輯窗格畫成白底方塊，
            // 有樣式的格若再套整格提示，REVERSED 會把方塊變成黑底、和反轉後
            // 的底色一起消失；BOLD／UNDERLINED 也會替整個編輯格加底線。編輯格
            // 因此只留格自己的底色與字色（游標塊自己的前景優先）。
            let editing_here = at_cursor && editing_row;
            if editing_here && styled {
                // 編輯器自己畫文字游標，格層不加提示。
            } else if is_cursor {
                style = if styled {
                    style.add_modifier(Modifier::REVERSED | Modifier::BOLD)
                } else {
                    cursor_style()
                };
            } else if selected {
                style = if styled {
                    style.add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
                } else {
                    selection_style()
                };
            } else if hit {
                // #162：深綠底＋白字，游標與選取仍優先。
                style = if styled {
                    style.add_modifier(Modifier::UNDERLINED | Modifier::BOLD)
                } else {
                    style.bg(SEARCH_HIT_BG).fg(SEARCH_HIT_FG)
                };
            }
            // 編輯窗格（ADR-0058）：窗格覆蓋的畫面列改由窗格切片組字——被蓋住
            // 的格不得露出自己的內容；文字游標落在文字真正的螢幕位置。
            if let (Some(slices), Some(geom)) = (&pane_slices, &pane_geom)
                && covered
                && index >= geom.cols.start
                && (index - geom.cols.start < reach || index < cell_end && index >= cell_start)
            {
                let slot = index - geom.cols.start;
                let lines = slices.column_lines(pane_line, h, slot);
                let caret = slices.cursor().and_then(|(line, caret_slot, col)| {
                    (caret_slot == slot && (pane_line..pane_line + h).contains(&line))
                        .then(|| (line - pane_line, col))
                });
                let widget = match caret {
                    Some((line, col)) => CellWidget::from(pane_caret_text(&lines, line, col)),
                    None => CellWidget::from(lines.join("\n")),
                };
                // ADR-0059 §6：編輯格有明設字色時，窗格文字（含被覆蓋的欄）
                // 用該字色；被覆蓋的格仍保留自己的填色。沒有明設字色時維持
                // 各格自己的樣式（ADR-0058 §7）。
                let style = match editing_font {
                    Some(font) => style.fg(rgb_color(font.rgb())),
                    None => style,
                };
                cells.push(widget.style(style));
                continue;
            }
            // 範圍編輯預覽（#110）：矩形內非作用格改顯示確認後會寫進去的原始
            // 文字，截斷到欄寬並保留選取底色。預覽不參與版面（ADR-0023）；
            // 合併覆蓋格永不寫入，因此也不預覽（#172）。
            if !is_cursor
                && !sheet.is_covered(r, c)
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
                    CellWidget::from(text)
                        .style(style.fg(Color::DarkGray).add_modifier(Modifier::ITALIC)),
                );
                continue;
            }
            cells.push(CellWidget::from(text).style(style));
        }
        if covered {
            pane_line += h;
        }
        table_rows.push(Row::new(cells).height(h as u16));
    }
    // 可捲動段沒有可見列時（極矮終端），分割線仍畫在凍結段之後。
    if has_row_divider && frozen_rows >= data_rows {
        table_rows.push(divider_row());
    }

    let mut widths = vec![Constraint::Length(ROW_HEADER_W)];
    for (index, c) in visible_cols.iter().copied().enumerate() {
        if has_col_divider && index == frozen_len {
            widths.push(Constraint::Length(DIVIDER_W));
        }
        widths.push(Constraint::Length(sheet.col_width(c)));
    }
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
    // 位址顯示足跡：單格 `A1`、矩形 `A1:C4`（#187；合併是一格，ADR-0038 §6）。
    // #195：位址後接游標格上的書籤指示（`◆a`／`◆ab`；沒有則不插）。
    let cursor = format!(
        "{sheet_name}!{}{}",
        state.footprint.to_a1(),
        state.marks_here
    );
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

/// 當機還原 modal（#154、#155）：置中覆蓋、先清底再畫框，內容逐字照 checklist。
///
/// 三選為 `[r] 取回   [d] 丟棄   [s] 另存`；`s` 之後在提示下方多一列另存
/// 輸入列（預填路徑、與命令列同一種游標反白）。錯誤行（上一次選擇失敗）
/// 排在最後，下一次選擇由 `app` 清除。框寬依內容顯示寬量測，窄終端夾到
/// 畫面寬度；不換行、不越界。
fn draw_recovery(frame: &mut Frame, view: &RecoveryView) {
    use ratatui::text::{Line, Span};

    let mut lines: Vec<Line> = vec![
        Line::from(format!("主檔    {}（{}）", view.main_path, view.main_state)),
        Line::from(format!("暫存檔  {}", view.autosave_path)),
        Line::from(format!("暫存時間 {}", view.autosave_time)),
        Line::from(String::new()),
        Line::from("[r] 取回   [d] 丟棄   [s] 另存"),
        Line::from("請選擇 r／d／s"),
    ];
    if let Some(save_as) = &view.save_as {
        let mut spans = vec![Span::raw("另存為 ")];
        spans.extend(edit_line(&save_as.text, save_as.cursor).spans);
        lines.push(Line::from(spans));
    }
    if let Some(error) = &view.error {
        lines.push(Line::from(error.clone()));
    }
    let area = frame.area();
    let content_width = lines.iter().map(Line::width).max().unwrap_or(0);
    let width = content_width.saturating_add(2).min(area.width as usize) as u16;
    let height = (lines.len() as u16 + 2).min(area.height);
    let popup = Rect {
        x: area.x + area.width.saturating_sub(width) / 2,
        y: area.y + area.height.saturating_sub(height) / 2,
        width,
        height,
    };
    // 沿用全螢幕覆蓋的清除策略：先清 modal 面積，底下的 grid 不得透出殘影。
    frame.render_widget(Clear, popup);
    frame.render_widget(
        Paragraph::new(lines).block(Block::default().borders(Borders::ALL).title("當機還原")),
        popup,
    );
}

/// 搜尋大小寫標記（#122）：`aa` 不敏感、`Aa` 敏感；命中訊息與輸入列共用。
pub fn case_marker(case_sensitive: bool) -> &'static str {
    if case_sensitive { "Aa" } else { "aa" }
}

/// 搜尋輸入列右端指示（`[aa]`／`[Aa]`，#122；寬度由顯示寬量測）。
pub fn case_indicator(case_sensitive: bool) -> String {
    format!("[{}]", case_marker(case_sensitive))
}

/// 當機還原 modal 的暫存時間：本地時間 `YYYY-MM-DD HH:MM:SS`（#154）。
///
/// `time` crate 的 `local-offset` feature 取目前時區；取不到時退回 UTC，
/// 開檔檢查不因時區查詢失敗而消失。
pub fn format_autosave_time(at: SystemTime) -> String {
    let offset = time::UtcOffset::current_local_offset().unwrap_or(time::UtcOffset::UTC);
    format_at_offset(at, offset)
}

/// 以指定時區格式化（單元測試釘住格式，不依賴執行環境的時區）。
fn format_at_offset(at: SystemTime, offset: time::UtcOffset) -> String {
    let local = time::OffsetDateTime::from(at).to_offset(offset);
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        local.year(),
        u8::from(local.month()),
        local.day(),
        local.hour(),
        local.minute(),
        local.second()
    )
}

// ---- 按鍵綁定一覽（#21／#199） ----

/// 一覽群標題記號（Cyan／Bold，置於群名前；#199）。
const HELP_GROUP_MARK: &str = "▍";
/// 一覽條目列縮排（顯示欄）。
const HELP_INDENT: usize = 2;
/// 一覽按鍵與動作、動作與說明之間的間隔（顯示欄）。
const HELP_GAP: usize = 2;
/// 一覽徽章欄寬（1 個空格＋`V`；緊接在說明欄之後，#199）。
const HELP_BADGE_W: usize = 2;
/// 一覽需 Vim 開啟的徽章（開關無關留空；#199）。
const HELP_BADGE: &str = "V";
/// 一覽截斷與被藏內容的邊緣記號（#199）。
const HELP_ELLIPSIS: &str = "…";
/// 一覽固定圖例的自動暫存段（存檔規則段取自 [`crate::format`]；#199）。
const HELP_LEGEND_AUTOSAVE: &str = "自動暫存每 60 秒";
/// 一覽固定圖例的徽章段（#199）。
const HELP_LEGEND_BADGE: &str = "V＝需 Vim，空白＝開關無關";

/// 一覽固定圖例全文（三段以全形 `｜` 分隔；68 欄；#199）。
fn help_legend() -> String {
    format!(
        "{}｜{}｜{}",
        crate::format::SAVE_TARGET_REASON,
        HELP_LEGEND_AUTOSAVE,
        HELP_LEGEND_BADGE
    )
}

/// 一覽固定圖例列數（內寬放得下 68 欄圖例時 1 列，否則折成 2 列；#199）。
///
/// 也是 `overlay` 模組一覽規格的 `header_rows`：可見列數與繪製共用同一個
/// 推導（ADR-0051 §2）。
pub fn help_legend_rows(inner_width: usize) -> usize {
    usize::from(display_width(&help_legend()) > inner_width) + 1
}

/// 一覽固定圖例（Dim；內寬不足 68 欄時在最後一段前折成兩列，更窄時逐列
/// 截斷；#199）。
fn help_legend_lines(inner_width: usize) -> Vec<ratatui::text::Line<'static>> {
    let dim = Style::default().add_modifier(Modifier::DIM);
    let full = help_legend();
    let lines: Vec<String> = if help_legend_rows(inner_width) == 1 {
        vec![full]
    } else {
        // 折在最後一個全形分隔符：存檔規則＋自動暫存一列、徽章說明一列。
        match full.rsplit_once('｜') {
            Some((head, tail)) => vec![head.to_string(), tail.to_string()],
            None => vec![full],
        }
    };
    lines
        .into_iter()
        .map(|line| ratatui::text::Line::styled(truncate_to_display_width(&line, inner_width), dim))
        .collect()
}

/// 一覽某群的條目（目錄真相源在 `vim`；渲染層只取文案，#199）。
fn help_group_entries(
    group: &str,
) -> impl Iterator<Item = &'static crate::vim::KeybindingEntry> + '_ {
    crate::vim::help_entries()
        .iter()
        .filter(move |entry| entry.group == group)
}

/// 一覽每群的按鍵欄寬（該群 key 的最大顯示寬；#199 每群自適應）。
fn help_group_key_width(group: &str) -> usize {
    help_group_entries(group)
        .map(|entry| display_width(entry.key))
        .max()
        .unwrap_or(0)
}

/// 一覽某群的動作欄寬（該群 action 的最大顯示寬；#199 每群自成一張表）。
fn help_group_action_width(group: &str) -> usize {
    help_group_entries(group)
        .map(|entry| display_width(entry.action))
        .max()
        .unwrap_or(0)
}

/// 一覽某群的說明欄寬（該群 desc 的最大顯示寬；#199）。
fn help_group_desc_width(group: &str) -> usize {
    help_group_entries(group)
        .map(|entry| display_width(entry.desc))
        .max()
        .unwrap_or(0)
}

/// 一覽說明欄可用寬度：內寬扣掉縮排、按鍵欄、動作欄、兩個間隔與徽章欄。
fn help_desc_available(inner_width: usize, key_width: usize, action_width: usize) -> usize {
    inner_width
        .saturating_sub(HELP_INDENT + key_width + HELP_GAP + action_width + HELP_GAP + HELP_BADGE_W)
}

/// 一覽說明欄寬：該群最寬說明與可用寬度的較小者（#199）。
///
/// 寬終端下說明欄就是該群最寬說明，`V` 徽章欄因此緊接在說明欄之後；窄
/// 終端下說明欄被夾成可用寬度，徽章欄留在右緣，超出的說明由 `h/l` 橫向
/// 查看。
fn help_desc_field(
    inner_width: usize,
    key_width: usize,
    action_width: usize,
    desc_width: usize,
) -> usize {
    desc_width.min(help_desc_available(inner_width, key_width, action_width))
}

/// 一覽水平偏移上限（各群說明欄超出可用寬度的量取最大；#199）。
///
/// 全部放得下時為 0（`h/l` 不作用）。80×24 為 8（Normal 4、Visual 8）、
/// 70×24 為 18（Visual 18）、100×30 為 0。
pub fn help_max_h_offset(inner_width: usize) -> usize {
    crate::vim::HELP_GROUPS
        .iter()
        .map(|group| {
            let desc_width = help_group_desc_width(group);
            desc_width
                - help_desc_field(
                    inner_width,
                    help_group_key_width(group),
                    help_group_action_width(group),
                    desc_width,
                )
        })
        .max()
        .unwrap_or(0)
}

/// 一覽說明欄的一列（#199）：取說明在顯示欄 `offset..offset+width` 的
/// 切片；左右還有被藏內容時，在欄位邊緣「覆蓋」一個 Dim `…`（佔邊緣字元、
/// 不加寬），因此偏移上限就是說明寬減欄寬。
///
/// 以顯示欄格線切片：寬字元跨界時整字略去、缺口補空白，直欄不會錯位。
fn help_desc_line(desc: &str, offset: usize, width: usize) -> ratatui::text::Line<'static> {
    use ratatui::text::{Line, Span};

    let chars: Vec<(char, Style)> = desc.chars().map(|c| (c, Style::default())).collect();
    let total: usize = chars.iter().map(|(c, _)| char_display_width(*c)).sum();
    // 每個顯示欄一格：寬字元佔首格，續格為 `None`（轉 Span 時略過）。
    let mut grid: Vec<Option<(char, Style)>> = Vec::with_capacity(total);
    for (c, style) in &chars {
        grid.push(Some((*c, *style)));
        for _ in 1..char_display_width(*c) {
            grid.push(None);
        }
    }
    let mut cells: Vec<Option<(char, Style)>> = (offset..offset + width)
        .map(|col| grid.get(col).copied().flatten())
        .collect();
    let dim = Style::default().add_modifier(Modifier::DIM);
    if offset > 0 && !cells.is_empty() {
        // 左緣：標記佔用第一格；若原字是寬字，續格留白（只有一格時略過）。
        let wide = grid
            .get(offset)
            .is_some_and(|cell| cell.is_some_and(|(c, _)| char_display_width(c) > 1));
        if wide && cells.len() > 1 {
            cells[1] = Some((' ', Style::default()));
        }
        cells[0] = Some((HELP_ELLIPSIS.chars().next().unwrap_or('…'), dim));
    }
    if !cells.is_empty() && offset + width < total {
        // 右緣：標記佔用最後一格；若最後一格是寬字的續格，先清掉該寬字。
        let last = cells.len() - 1;
        if last > 0 && cells[last].is_none() {
            cells[last - 1] = Some((' ', Style::default()));
        }
        cells[last] = Some((HELP_ELLIPSIS.chars().next().unwrap_or('…'), dim));
    }

    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut text = String::new();
    let mut current: Option<Style> = None;
    let mut col = 0usize;
    while col < cells.len() {
        let (c, style) = match cells[col] {
            Some((c, style)) => (c, style),
            // 視窗邊緣切到寬字的一半：留白維持欄寬。
            None => (' ', Style::default()),
        };
        if current.is_some_and(|running| running != style) {
            spans.push(Span::styled(
                std::mem::take(&mut text),
                current.unwrap_or_default(),
            ));
            current = Some(style);
        } else if current.is_none() {
            current = Some(style);
        }
        text.push(c);
        col += char_display_width(c).max(1);
    }
    if let Some(style) = current {
        spans.push(Span::styled(text, style));
    }
    Line::from(spans)
}

/// 一覽一列（#199）：縮排、按鍵欄、動作欄、說明欄與緊接的徽章欄。
///
/// 同一群的按鍵、動作與說明欄起點固定，說明欄補滿到該群寬度，`V` 徽章
/// 因此逐列對齊、且緊接在說明欄之後（窄窗時說明欄被夾到右緣）。
fn help_row_line(
    entry: &crate::vim::KeybindingEntry,
    key_width: usize,
    action_width: usize,
    offset: usize,
    desc_width: usize,
) -> ratatui::text::Line<'static> {
    use ratatui::text::{Line, Span};

    let bold = Style::default().add_modifier(Modifier::BOLD);
    let dim = Style::default().add_modifier(Modifier::DIM);
    let mut spans = vec![Span::raw(" ".repeat(HELP_INDENT))];
    spans.push(Span::styled(entry.key.to_string(), bold));
    let key_pad = key_width.saturating_sub(display_width(entry.key)) + HELP_GAP;
    spans.push(Span::raw(" ".repeat(key_pad)));
    spans.push(Span::styled(entry.action.to_string(), bold));
    let action_pad = action_width.saturating_sub(display_width(entry.action)) + HELP_GAP;
    spans.push(Span::raw(" ".repeat(action_pad)));
    spans.extend(help_desc_line(entry.desc, offset, desc_width).spans);
    let badge = if entry.needs_vim { HELP_BADGE } else { " " };
    spans.push(Span::styled(format!(" {badge}"), dim));
    Line::from(spans)
}

/// 一覽群標題（`▍ 群名`；Cyan／Bold；#199）。
fn help_group_line(group: &str) -> ratatui::text::Line<'static> {
    ratatui::text::Line::styled(
        format!("{HELP_GROUP_MARK} {group}"),
        Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD),
    )
}

/// 一覽內容行：群標題、條目與群間空行（`offset` 為說明欄水平偏移；#199）。
fn help_lines(inner_width: usize, offset: usize) -> Vec<ratatui::text::Line<'static>> {
    let mut lines = Vec::with_capacity(help_total_lines());
    for (index, group) in crate::vim::HELP_GROUPS.iter().enumerate() {
        if index > 0 {
            lines.push(ratatui::text::Line::default());
        }
        lines.push(help_group_line(group));
        let key_width = help_group_key_width(group);
        let action_width = help_group_action_width(group);
        let desc_width = help_desc_field(
            inner_width,
            key_width,
            action_width,
            help_group_desc_width(group),
        );
        for entry in help_group_entries(group) {
            lines.push(help_row_line(
                entry,
                key_width,
                action_width,
                offset,
                desc_width,
            ));
        }
    }
    lines
}

/// 按鍵綁定一覽覆蓋（#199：`:help` 與 `?` 共用的唯一說明入口）。
///
/// 只排版：群序、按鍵、動作與說明全取自 [`crate::vim`] 目錄真相源，本層
/// 只擁有每群四欄寬、截斷、水平偏移與徽章。固定圖例在框內頂端（不隨
/// 捲動），footer 由 [`draw_overlay`] 畫；`scroll` 與 `h_offset` 超界都在
/// 此夾取，永不 panic。
pub fn draw_help(frame: &mut Frame, scroll: usize, h_offset: usize) {
    let inner_width = overlay_inner_width(frame.area().width);
    let h_offset = h_offset.min(help_max_h_offset(inner_width));
    let header = help_legend_lines(inner_width);
    let lines = help_lines(inner_width, h_offset);
    draw_overlay(frame, crate::vim::HELP_TITLE, &lines, scroll, &header, None);
}

/// 按鍵綁定一覽總行數（群標題＋條目＋群間空行；圖例與 footer 不計，#199）。
pub fn help_total_lines() -> usize {
    let groups = crate::vim::HELP_GROUPS.len();
    groups + crate::vim::help_entries().len() + groups.saturating_sub(1)
}

/// 公式速查覆蓋框標題（#85）：內容行由公式模組產生，框與標題屬渲染層。
pub const CHEAT_SHEET_BLOCK_TITLE: &str = "公式速查 (Esc/q/F1 關閉)";

/// 公式速查覆蓋（#85 全螢幕唯讀）：只排版；內容行由 `app` 從公式模組推導
/// 後經 [`OverlayRender::lines`] 傳入。行偏移夾取於
/// `0..=overlay_max_scroll(總行, 可見)`，超界不 panic；框內最後一列同樣
/// 固定為 [`OVERLAY_FOOTER`]（#107）。
pub fn draw_cheat_sheet(frame: &mut Frame, lines: &[String], scroll: usize) {
    use ratatui::text::Line;

    let lines: Vec<Line> = lines.iter().map(|line| Line::from(line.clone())).collect();
    draw_overlay(frame, CHEAT_SHEET_BLOCK_TITLE, &lines, scroll, &[], None);
}

/// 書籤清單覆蓋框標題（#195／#196）：內容行由 `app` 產生，框與標題屬渲染層。
pub const MARKS_BLOCK_TITLE: &str = "書籤 (j/k 移動，Enter 跳轉)";

/// 書籤清單預覽列標籤（#196）：預覽的是顯示文字，不是檔案內容。
const MARKS_PREVIEW_LABEL: &str = "預覽：";

/// 工作表清單覆蓋框標題（#206）：內容行由 `app` 產生，框與標題屬渲染層。
pub const SHEETS_BLOCK_TITLE: &str = "工作表 (j/k 移動，Enter 切換)";

/// 清單類的列與游標反白（書籤清單、工作表清單共用；#196／#206）。
///
/// 游標列整列白底黑字並補滿框內寬，行首不加記號（ADR-0045 §3）。
fn list_lines(
    lines: &[String],
    cursor: Option<usize>,
    inner_width: usize,
) -> Vec<ratatui::text::Line<'static>> {
    use ratatui::text::{Line, Span};

    let cursor_style = Style::default().bg(Color::White).fg(Color::Black);
    lines
        .iter()
        .enumerate()
        .map(|(index, line)| {
            if cursor == Some(index) {
                let padding = inner_width.saturating_sub(display_width(line));
                Line::from(Span::styled(
                    format!("{line}{}", " ".repeat(padding)),
                    cursor_style,
                ))
            } else {
                Line::from(line.clone())
            }
        })
        .collect()
}

/// 工作表清單覆蓋（#206）：只排版、上色與截斷。
///
/// 內容行由 `app` 依活頁簿順序推導後經 [`OverlayRender::lines`] 傳入；沒有
/// 附加列（列上沒有東西可預覽），因此 `draw_overlay` 的 `reserved` 永遠是
/// `None`。行偏移夾取於 `0..=overlay_max_scroll(總行, 清單可見)`，超界不
/// panic；框內最後一列固定為 [`OVERLAY_FOOTER`]（#107）。
pub fn draw_sheets(frame: &mut Frame, lines: &[String], scroll: usize, cursor: Option<usize>) {
    let inner_width = usize::from(frame.area().width.saturating_sub(2));
    // 工作表名稱沒有長度上限（`validate_sheet_name` 只擋空字串與保留字元），
    // 所以列文字在這裡以顯示寬截斷成 `…`（一覽與清單的清單列原本都短到
    // 不必截斷；工作表名是第一個例子）。
    let truncated: Vec<String> = lines
        .iter()
        .map(|line| truncate_to_display_width(line, inner_width))
        .collect();
    let lines = list_lines(&truncated, cursor, inner_width);
    draw_overlay(frame, SHEETS_BLOCK_TITLE, &lines, scroll, &[], None);
}

/// 書籤清單覆蓋（#195／#196）：只排版、上色與截斷。
///
/// 內容行由 `app` 依字母序推導後經 [`OverlayRender::lines`] 傳入；游標
/// 所指列整列反白（白底黑字，行首不加記號），反白補滿框內寬。`preview` 不含
/// 標籤，`ui` 加上 [`MARKS_PREVIEW_LABEL`]、把格內換行換成 [`BREAK_GLYPH`]
/// 並以顯示寬截斷。行偏移夾取於 `0..=overlay_max_scroll(總行, 清單可見)`，
/// 超界不 panic；框內最後一列固定為 [`OVERLAY_FOOTER`]（#107）。
pub fn draw_marks(
    frame: &mut Frame,
    lines: &[String],
    scroll: usize,
    cursor: Option<usize>,
    preview: Option<&str>,
) {
    let inner_width = usize::from(frame.area().width.saturating_sub(2));
    let lines = list_lines(lines, cursor, inner_width);
    let reserved =
        preview.map(|text| format!("{MARKS_PREVIEW_LABEL}{}", text.replace('\n', BREAK_GLYPH)));
    draw_overlay(
        frame,
        MARKS_BLOCK_TITLE,
        &lines,
        scroll,
        &[],
        reserved.as_deref(),
    );
}

/// 全螢幕覆蓋底部固定說明列（#107）：滑鼠手勢與交還終端機原生選取的方法。
///
/// 一覽與公式速查共用同一行；以全形 `｜` 分隔，避免 ASCII `|` 干擾一覽的
/// 直欄對齊斷言。內容不隨捲動移動，矮視窗由渲染層夾取。
pub const OVERLAY_FOOTER: &str =
    "點擊移動/拖曳選取/滾輪捲動｜複製 Shift/Alt/Option(依終端機)或 :set mouse off";

/// 覆蓋框內固定列配置（表頭、內容、附加列、footer；#199）。
///
/// 繪製與捲動上限共用這一份推導：表頭與附加列讓位給內容，框內至少留一列
/// 條目；附加列只在扣掉表頭與 footer 後還有兩列時出現（清單至少留一列）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct OverlayRows {
    header: u16,
    content: u16,
    reserved: u16,
    footer: u16,
}

/// 覆蓋框內各段列數（`area_height` 含上下邊框；#199）。
fn overlay_rows(area_height: u16, header_rows: usize, reserved: bool) -> OverlayRows {
    let inner = area_height.saturating_sub(2);
    let footer = u16::from(inner > 0);
    let body = inner.saturating_sub(footer);
    let header = u16::try_from(header_rows)
        .unwrap_or(u16::MAX)
        .min(body.saturating_sub(1));
    let rest = body.saturating_sub(header);
    let reserved_rows = u16::from(reserved && rest >= 2);
    OverlayRows {
        header,
        content: rest.saturating_sub(reserved_rows),
        reserved: reserved_rows,
        footer,
    }
}

/// 全螢幕覆蓋共用的框＋固定表頭／footer 排版（#107；#196 附加列；#199 表頭）。
///
/// 清底後只畫一次邊框與標題，再把框內切成固定表頭（一覽圖例）、內容、
/// 可選的附加列（footer 上方）與 footer；內容只取可見切片（不用
/// `Paragraph::scroll`，寬字元下更穩），表頭與 footer 不隨 `scroll` 移動。
/// 附加列只用於書籤預覽；一覽以外的覆蓋傳空表頭。
fn draw_overlay(
    frame: &mut Frame,
    title: &str,
    lines: &[ratatui::text::Line<'_>],
    scroll: usize,
    header: &[ratatui::text::Line<'static>],
    reserved: Option<&str>,
) {
    let area = frame.area();
    let rows = overlay_rows(area.height, header.len(), reserved.is_some());
    let visible = usize::from(rows.content);
    let scroll = scroll.min(overlay_max_scroll(lines.len(), visible));
    // 全螢幕覆蓋前先清底，避免捲動前後寬字元殘留（TestBackend 重繪必清）。
    frame.render_widget(Clear, area);
    let block = Block::default().borders(Borders::ALL).title(title);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let header_area = Rect {
        height: rows.header,
        ..inner
    };
    // ADR-0057：內容區與命中（`overlay::layout`）共用同一個推導。
    let content_area = overlay_content_rect(area, header.len(), reserved.is_some());
    let reserved_area = Rect {
        y: inner.y + rows.header + rows.content,
        height: rows.reserved,
        ..inner
    };
    let footer_area = Rect {
        y: inner.y + rows.header + rows.content + rows.reserved,
        height: rows.footer,
        ..inner
    };
    if rows.header > 0 {
        frame.render_widget(Paragraph::new(header.to_vec()), header_area);
    }
    if rows.content > 0 {
        // 可見切片只取畫得出來的列數（與捲動上限同一個推導）。
        let end = (scroll + visible).min(lines.len());
        let view: Vec<_> = lines[scroll..end].to_vec();
        frame.render_widget(Paragraph::new(view), content_area);
    }
    if rows.reserved > 0
        && let Some(text) = reserved
    {
        let text = truncate_to_display_width(text, usize::from(inner.width));
        frame.render_widget(Paragraph::new(text), reserved_area);
    }
    if rows.footer > 0 {
        frame.render_widget(Paragraph::new(OVERLAY_FOOTER), footer_area);
    }
}

/// 全螢幕覆蓋框內寬（左右邊框各 1 欄；#199 一覽用）。
pub fn overlay_inner_width(area_width: u16) -> usize {
    usize::from(area_width.saturating_sub(2))
}

/// 覆蓋內容可見行數，扣掉固定表頭與 footer 上方的附加列（#196／#199）。
///
/// 表頭列數由呼叫端算好（一覽圖例 1 或 2、其餘 0）；附加列只在扣完表頭與
/// footer 後還有至少兩列時出現（矮視窗讓給清單，清單至少留一列）。書籤
/// 清單的預覽列與 `app` 的捲動夾取共用這一個算法。
pub fn overlay_content_lines(area_height: u16, header_rows: usize, reserved: bool) -> usize {
    usize::from(
        overlay_rows(area_height, header_rows, reserved)
            .content
            .max(1),
    )
}

/// 全螢幕覆蓋的內容區矩形（螢幕座標；高可以是 0；ADR-0057）。
///
/// 與 [`draw_overlay`] 共用 [`overlay_rows`] 的推導，所以「畫在哪幾列」與
/// 「點哪幾列算命中」不會是兩份排版常數。左右各讓一欄邊框、footer 讓一列、
/// 表頭依 `header_rows` 讓位；預覽的附加列在內容之下、footer 之上，不屬於
/// 這個矩形（點它不算點到清單列）。
pub fn overlay_content_rect(area: Rect, header_rows: usize, reserved: bool) -> Rect {
    let rows = overlay_rows(area.height, header_rows, reserved);
    Rect {
        x: area.x.saturating_add(1),
        y: area.y.saturating_add(1).saturating_add(rows.header),
        width: area.width.saturating_sub(2),
        height: rows.content,
    }
}

/// 依顯示寬截斷並以 `…` 收尾（#196 預覽列用；寬字元不拆）。
///
/// 顯示寬仍只由 [`crate::text`] 定義；`max_width` 為 0 或放不下 `…` 時回
/// 空字串，呼叫端只會得到不多於 `max_width` 的顯示寬。
fn truncate_to_display_width(text: &str, max_width: usize) -> String {
    if display_width(text) <= max_width {
        return text.to_string();
    }
    let ellipsis = "…";
    let ellipsis_width = display_width(ellipsis);
    if max_width < ellipsis_width {
        return String::new();
    }
    let (head, _) = split_at_display_width(text, max_width - ellipsis_width);
    format!("{head}{ellipsis}")
}

/// 自動適寬量測（#49）：含格內換行時取最長硬行的顯示寬。
pub fn autofit_width(text: &str) -> usize {
    hard_line_slices(text)
        .into_iter()
        .map(display_width)
        .max()
        .unwrap_or(0)
}

/// 覆蓋最大捲動偏移（總行 - 可見，飽和 0；全螢幕覆蓋共用）。
pub fn overlay_max_scroll(total_lines: usize, visible: usize) -> usize {
    total_lines.saturating_sub(visible)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ui_has_no_overlay_dependency() {
        // ADR-0051 §4：`ui` 只排版，覆蓋協定在 `overlay` 模組；方向是單向的
        // `overlay → ui`，反向取用會讓兩層互相依賴。
        let src = include_str!("ui.rs");
        let forbidden = format!("crate::{}", "overlay");
        assert!(
            !src.contains(&forbidden),
            "ui.rs must not depend on the overlay module"
        );
    }

    #[test]
    fn overlay_content_lines_reserves_a_row_only_when_a_list_row_survives() {
        assert_eq!(overlay_content_lines(20, 0, false), 17);
        assert_eq!(overlay_content_lines(20, 0, true), 16);
        assert_eq!(
            overlay_content_lines(5, 0, true),
            1,
            "two rows leave one to the list"
        );
        assert_eq!(overlay_content_lines(4, 0, true), 1, "one row is not split");
        assert_eq!(
            overlay_content_lines(3, 0, true),
            1,
            "no inner body stays at one budgeted row"
        );
        // #199：一覽固定圖例佔用內容預算一列（或兩列）。
        assert_eq!(overlay_content_lines(20, 1, false), 16);
        assert_eq!(overlay_content_lines(20, 2, false), 15);
    }

    #[test]
    fn overlay_content_rect_is_the_drawn_content_area() {
        // ADR-0057：命中與繪製共用這一個推導；高度是「畫出來的列數」，
        // 不是 `overlay_content_lines` 的 `.max(1)`。
        let list = Rect::new(0, 0, 80, 20);
        assert_eq!(
            overlay_content_rect(list, 0, false),
            Rect::new(1, 1, 78, 17),
            "80×20 list: inner rows 1..18 minus the footer row"
        );
        assert_eq!(
            overlay_content_rect(list, 0, true),
            Rect::new(1, 1, 78, 16),
            "the bookmark preview row sits below the content, above the footer"
        );
        assert_eq!(
            overlay_content_rect(list, 1, false),
            Rect::new(1, 2, 78, 16),
            "the help legend pushes the content down one row"
        );
        assert_eq!(
            overlay_content_rect(Rect::new(5, 3, 80, 20), 0, false),
            Rect::new(6, 4, 78, 17)
        );
        // 矮終端機：只剩 footer 時內容區是 0 列（命中不得落到 footer 上）。
        assert_eq!(
            overlay_content_rect(Rect::new(0, 0, 80, 3), 0, false),
            Rect::new(1, 1, 78, 0)
        );
        assert_eq!(
            overlay_content_rect(Rect::new(0, 0, 80, 2), 0, false),
            Rect::new(1, 1, 78, 0)
        );
        // 兩份推導的關係：內容列數 ≥1 時兩者相同，矮到 0 時只有命中看得到 0。
        for height in [4, 5, 10, 20, 40] {
            assert_eq!(
                usize::from(overlay_content_rect(Rect::new(0, 0, 80, height), 0, true).height),
                overlay_content_lines(height, 0, true)
            );
        }
    }

    #[test]
    fn help_legend_is_sixty_eight_columns_and_folds_below_it() {
        assert_eq!(display_width(&help_legend()), 68);
        assert_eq!(help_legend_rows(78), 1);
        assert_eq!(help_legend_rows(68), 1, "68 columns is exactly enough");
        assert_eq!(help_legend_rows(67), 2, "narrower folds into two rows");
    }

    #[test]
    fn help_horizontal_limit_comes_from_each_groups_description_column() {
        // 80×24（內寬 78）：Normal 藏 4 欄、Visual 藏 8 欄，其餘說明放得下。
        assert_eq!(help_max_h_offset(78), 8);
        // 70×24（內寬 68）：Visual 的 g= 說明還藏著 18 欄。
        assert_eq!(help_max_h_offset(68), 18);
        // 100×30（內寬 98）：全部說明放得下，徽章緊接在各群說明欄之後。
        assert_eq!(help_max_h_offset(98), 0);
    }

    #[test]
    fn auto_foreground_picks_black_on_light_and_white_on_dark_fills() {
        // #200：相對亮度 0.2126R + 0.7152G + 0.0722B 大於 0.5 用黑，否則白。
        assert_eq!(auto_foreground(Fill::from_rgb(0xFFEB9C)), Color::Black);
        assert_eq!(auto_foreground(Fill::from_rgb(0xFFFFFF)), Color::Black);
        assert_eq!(auto_foreground(Fill::from_rgb(0x000000)), Color::White);
        assert_eq!(auto_foreground(Fill::from_rgb(0xFFC7CE)), Color::Black);
        // 灰色邊界：0x808080 的亮度略大於 0.5，0x7F7F7F 略小於。
        assert_eq!(auto_foreground(Fill::from_rgb(0x808080)), Color::Black);
        assert_eq!(auto_foreground(Fill::from_rgb(0x7F7F7F)), Color::White);
        // 綠色權重最高、藍色最低：以同一個通道值比較。
        assert_eq!(auto_foreground(Fill::from_rgb(0x00FF00)), Color::Black);
        assert_eq!(auto_foreground(Fill::from_rgb(0x0000FF)), Color::White);
    }

    #[test]
    fn help_total_lines_counts_groups_entries_and_blank_separators() {
        // 8 群 + 102 條 + 7 個群間空行；圖例與 footer 不計
        // （#199、#200、#202、#206、ADR-0060）。
        assert_eq!(help_total_lines(), 117);
    }

    #[test]
    fn truncate_to_display_width_marks_truncation_with_an_ellipsis() {
        assert_eq!(truncate_to_display_width("abc", 5), "abc");
        assert_eq!(truncate_to_display_width("abcdef", 5), "abcd…");
        assert_eq!(truncate_to_display_width("中中中", 5), "中中…");
        assert_eq!(
            truncate_to_display_width("中", 1),
            "…",
            "never split a wide char"
        );
        assert_eq!(truncate_to_display_width("abc", 0), "");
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
    fn autosave_time_formats_wall_clock_with_seconds() {
        // #154：固定瞬間 UTC 2023-11-14 22:13:20；+08:00 是隔日 06:13:20。
        let t = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        assert_eq!(
            format_at_offset(t, time::UtcOffset::UTC),
            "2023-11-14 22:13:20"
        );
        let offset = time::UtcOffset::from_hms(8, 0, 0).expect("valid UTC+8 offset");
        assert_eq!(format_at_offset(t, offset), "2023-11-15 06:13:20");
    }

    #[test]
    fn pane_caret_text_styles_only_the_cursor_cell() {
        use ratatui::style::{Color, Style};

        let lines = vec![
            "plain".to_string(),
            "hello".to_string(),
            "abc".to_string(),
            String::new(),
        ];
        let styled = Style::default().bg(Color::White).fg(Color::Black);

        // 游標在中段：前段、反白字元、後段；其他列原樣輸出。
        let text = pane_caret_text(&lines, 1, 2);
        assert_eq!(text.lines.len(), lines.len());
        let spans = &text.lines[0].spans;
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].content.as_ref(), "plain");
        assert_eq!(spans[0].style, Style::default());
        let spans = &text.lines[1].spans;
        assert_eq!(spans.len(), 3);
        assert_eq!(spans[0].content.as_ref(), "he");
        assert_eq!(spans[1].content.as_ref(), "l");
        assert_eq!(spans[1].style, styled);
        assert_eq!(spans[2].content.as_ref(), "lo");

        // 文末游標：反白空白（不帶前景色）。
        let text = pane_caret_text(&lines, 2, 3);
        let spans = &text.lines[2].spans;
        assert_eq!(spans.len(), 2);
        assert_eq!(spans[0].content.as_ref(), "abc");
        assert_eq!(spans[1].content.as_ref(), " ");
        assert_eq!(spans[1].style, Style::default().bg(Color::White));

        // 空行游標：只有反白空白。
        let text = pane_caret_text(&lines, 3, 0);
        let spans = &text.lines[3].spans;
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].content.as_ref(), " ");
        assert_eq!(spans[0].style, Style::default().bg(Color::White));
    }
}
