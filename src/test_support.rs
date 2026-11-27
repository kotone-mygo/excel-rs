//! Crate-root test support: `Harness`, screen/input helpers, and fixtures.
//!
//! Test-only (`#[cfg(test)] mod test_support;` in `main.rs`). The dependency
//! direction is pinned by `test_support_has_no_format_dependency`: this module
//! must not import `io`, `format`, `load` or any format module. Helpers used by
//! a single area stay with that area's test module.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crossterm::event::{KeyCode, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

use ratatui::{Terminal, backend::TestBackend};

use crate::app::AppState;
use crate::commit::Commit;
use crate::config::Config;
use crate::editor::Editor;
use crate::model::Cell as ModelCell;
use crate::vim::Mode;

// ---- 測試 harness（#75）：腳本化按鍵 → AppState → TestBackend ----

/// Headless 測試 harness：腳本化按鍵 → `AppState` → `TestBackend` 斷言。
#[cfg(test)]
pub struct Harness {
    /// 被測狀態。
    pub state: AppState,
    /// 記憶體終端。
    pub terminal: Terminal<TestBackend>,
    /// 上一幀是否顯示全螢幕覆蓋（一覽或公式速查；跨 `render` 保存，
    /// 清除策略與主迴圈共用）。
    was_overlay: bool,
}

#[cfg(test)]
impl Harness {
    /// 建立 harness（預設 80×20）。
    pub fn new(width: u16, height: u16) -> Self {
        Self::build(width, height, AppState::with_defaults())
    }

    /// 一覽測試用的 harness：120 欄，高度剛好放得下整份目錄。
    ///
    /// 高度由 [`crate::ui::help_total_lines`] 推導（內容列加上框、下框、圖例
    /// 與 footer 共 4 列），所以目錄加一條時不必再手改任何測試的高度。
    pub fn help_overlay() -> Self {
        let height = u16::try_from(crate::ui::help_total_lines() + 4)
            .expect("the help directory fits in a u16");
        Self::new(120, height)
    }

    /// 建立 harness，啟動時狀態列帶一則警告（例如 `Config` 解析失敗）。
    pub fn with_status(width: u16, height: u16, message: impl Into<String>) -> Self {
        Self::build(
            width,
            height,
            AppState::new(&Config::default(), Some(message.into())),
        )
    }

    /// 建立 harness，以非預設 [`Config`] 建構 `AppState`（#104 滑鼠設定）。
    pub fn with_config(width: u16, height: u16, config: &Config) -> Self {
        Self::build(width, height, AppState::new(config, None))
    }

    /// 共用建構：只建立測試終端與清除旗標，狀態由呼叫端提供。
    fn build(width: u16, height: u16, state: AppState) -> Self {
        let backend = TestBackend::new(width, height);
        let terminal = Terminal::new(backend).expect("test terminal");
        Self {
            state,
            terminal,
            was_overlay: false,
        }
    }

    /// 按一鍵（含修飾鍵）。
    pub fn press_with_mods(&mut self, code: KeyCode, mods: KeyModifiers) -> bool {
        self.state.handle_key(code, mods)
    }

    /// 按一鍵（無修飾）。
    pub fn press(&mut self, code: KeyCode) -> bool {
        self.press_with_mods(code, KeyModifiers::empty())
    }

    /// 情境 hook：把格游標放到指定格（只夾取；不動模式、錨點、前綴或歷史）。
    pub fn place_cursor(&mut self, row: usize, col: usize) {
        self.state.place_cursor(row, col);
    }

    /// 情境 hook：模擬啟動時滑鼠擷取失敗的通報（`main` 的 production 路徑）。
    pub fn warn_mouse_capture_failed(&mut self, detail: &str) {
        self.state.warn_mouse_capture_failed(detail);
    }

    /// 情境 hook：把原始格寫到作用中工作表（保留白空格、空字串與型別）。
    pub fn stage_cell(&mut self, row: usize, col: usize, cell: ModelCell) {
        self.state.stage_cell(row, col, cell);
    }

    /// 情境 hook：把原始格寫到指定工作表（多表 fixture；越界忽略）。
    pub fn stage_cell_in(&mut self, sheet: usize, row: usize, col: usize, cell: ModelCell) {
        self.state.stage_cell_in(sheet, row, col, cell);
    }

    /// 情境 hook：設定作用中工作表欄寬（與命令同一套夾取規則）。
    pub fn stage_col_width(&mut self, col: usize, width: u16) {
        self.state.stage_col_width(col, width);
    }

    /// 情境 hook：設定指定工作表欄寬（多表 fixture；越界忽略）。
    pub fn stage_col_width_in(&mut self, sheet: usize, col: usize, width: u16) {
        self.state.stage_col_width_in(sheet, col, width);
    }

    /// 情境 hook：設定跨幀視窗錨點（只寫 top/left，保留 lines/cols）。
    pub fn stage_viewport_anchor(&mut self, top: usize, left: usize) {
        self.state.stage_viewport_anchor(top, left);
    }

    /// 情境 hook：不經按鍵直接進入 Insert（驗證入口的跟隨不變式，#133）。
    pub fn stage_insert(&mut self, at_end: bool) {
        self.state.stage_insert(at_end);
    }

    /// 情境 hook：設定存檔目標（不落盤、不改未存檔基準）。
    pub fn stage_save_target(&mut self, path: impl Into<PathBuf>) {
        self.state.stage_save_target(path);
    }

    /// 情境 hook：以注入的 `now` 呼叫 production 自動暫存 tick（#153）。
    ///
    /// 測試不 sleep 60 秒；到期邊界由呼叫端給的 `SystemTime` 決定。
    pub fn autosave_tick(&mut self, now: std::time::SystemTime) {
        self.state.autosave_tick(now);
    }

    /// 情境 hook：全量餵公式種子後驅動引擎（略過提交接縫）。
    pub fn recalc_for_test(&mut self) -> usize {
        self.state.recalc_for_test()
    }

    /// 貼上文字（單一事件；與 `press` 同接縫，直接走 `handle_paste`）。
    pub fn paste(&mut self, text: &str) {
        self.state.handle_paste(text);
    }

    /// 送一個滑鼠事件（與 `press`／`paste` 同接縫；主迴圈也是先畫再讀）。
    pub fn mouse(&mut self, kind: MouseEventKind, column: u16, row: u16) {
        self.state.handle_mouse(MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::empty(),
        });
    }

    /// 重繪到 `TestBackend`（經 `AppState::render_frame` 與主迴圈共用清除策略）。
    pub fn render(&mut self) {
        self.state
            .render_frame(&mut self.terminal, &mut self.was_overlay)
            .expect("draw to TestBackend");
    }

    /// 重設終端尺寸（測 viewport 自適應；下次 `render` 生效）。
    pub fn resize(&mut self, width: u16, height: u16) {
        self.terminal.backend_mut().resize(width, height);
    }

    /// 整個 buffer 的文字拼接（供 `contains` 斷言）。
    pub fn buffer_text(&self) -> String {
        let buf = self.terminal.backend().buffer().clone();
        let mut out = String::new();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                out.push_str(buf[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    /// 狀態區三列各自去尾端空白（#83 公式列斷言用）：列 1 狀態、列 2 公式列、
    /// 列 3 公式提示列。
    ///
    /// 逐格讀 buffer 並跳過寬字元的尾格：TestBackend 的增量 diff 不重寫被寬字
    /// 蓋住的尾格（正式終端由寬字本身覆蓋），naive 串接會把殘留讀成文字。
    pub fn status_rows(&self) -> Vec<String> {
        let buf = self.terminal.backend().buffer();
        let area = buf.area;
        (area.height.saturating_sub(3)..area.height)
            .map(|y| row_text(buf, y))
            .collect()
    }
}

/// 測試輔助：Insert 模式必擁有編輯器。
pub(crate) fn editing(state: &AppState) -> &Editor {
    state.editor().expect("Insert must own an editor")
}

/// 去空白後比對（寬字元斷言共用，沿既有手法，#26）。
pub(crate) fn compact(s: &str) -> String {
    s.chars().filter(|c| *c != ' ').collect()
}

/// 一覽內容可見列數（扣上下邊框、固定圖例與 footer；#199／#107）。
///
/// 與 `ui` 的繪製、`overlay` 的捲動上限同一份推導；畫面斷言的另一側是
/// 實際量到的內容列（footer 之上的列數），兩者必須相等。`width` 是終端
/// 寬（不是框內寬）。
pub(crate) fn help_content_rows(height: u16, width: u16) -> usize {
    crate::ui::overlay_content_lines(
        height,
        crate::ui::help_legend_rows(crate::ui::overlay_inner_width(width)),
        false,
    )
}

/// 畫面第 `y` 列的顯示文字（跳過寬字元尾格；`status_rows` 與 `screen_row` 共用）。
pub(crate) fn row_text(buf: &ratatui::buffer::Buffer, y: u16) -> String {
    let mut row = String::new();
    let mut x = 0;
    while x < buf.area.width {
        let symbol = buf[(x, y)].symbol();
        row.push_str(symbol);
        x += crate::text::display_width(symbol).max(1) as u16;
    }
    row.trim_end().to_string()
}

/// 畫面第 `y` 列的顯示文字（`row_text` 的 harness 便利入口）。
pub(crate) fn screen_row(h: &Harness, y: u16) -> String {
    row_text(h.terminal.backend().buffer(), y)
}

/// 畫面首個含指定子串的列索引（找不到時 panic 並附整屏）。
pub(crate) fn row_with(h: &Harness, needle: &str) -> u16 {
    let buf = h.terminal.backend().buffer();
    (0..buf.area.height)
        .find(|&y| row_text(buf, y).contains(needle))
        .unwrap_or_else(|| panic!("must show {needle}:\n{}", h.buffer_text()))
}

/// 全螢幕覆蓋右緣徽章欄的字元（#199：`V` 或空白；每列以右邊框收尾）。
///
/// 只在說明欄被畫面寬度夾住、徽章貼齊右緣時有效；寬終端請改用
/// [`last_symbol_x`]／[`symbol_at`] 檢查徽章欄。
pub(crate) fn badge_at(h: &Harness, y: u16) -> char {
    let row = screen_row(h, y);
    let mut chars = row.chars().rev();
    assert_eq!(
        chars.next(),
        Some('│'),
        "row must end at the right border: {row:?}"
    );
    chars.next().unwrap_or(' ')
}

/// 畫面第 `y` 列中符號 `symbol` 的最後一個顯示欄（跳過寬字尾格；#199）。
pub(crate) fn last_symbol_x(h: &Harness, y: u16, symbol: &str) -> Option<u16> {
    let buf = h.terminal.backend().buffer();
    let mut found = None;
    let mut x = 0;
    while x < buf.area.width {
        let cell = buf[(x, y)].symbol();
        if cell == symbol {
            found = Some(x);
        }
        x += crate::text::display_width(cell).max(1) as u16;
    }
    found
}

/// 畫面 `(x, y)` 的符號（寬字尾格為空字串；#199 徽章欄對齊斷言用）。
pub(crate) fn symbol_at(h: &Harness, x: u16, y: u16) -> String {
    h.terminal.backend().buffer()[(x, y)].symbol().to_string()
}

/// 畫面第 `y` 列中 `needle` 首次出現的顯示欄（跳過寬字尾格；#199 直欄
/// 對齊斷言用）。
pub(crate) fn text_x(h: &Harness, y: u16, needle: &str) -> Option<u16> {
    let buf = h.terminal.backend().buffer();
    let mut row = String::new();
    let mut starts: Vec<(usize, u16)> = Vec::new();
    let mut x = 0;
    while x < buf.area.width {
        let symbol = buf[(x, y)].symbol();
        starts.push((row.len(), x));
        row.push_str(symbol);
        x += crate::text::display_width(symbol).max(1) as u16;
    }
    let at = row.find(needle)?;
    starts
        .iter()
        .rev()
        .find(|(start, _)| *start <= at)
        .map(|(_, x)| *x)
}

// ---- 畫面查詢輔助 ----

/// 欄名標頭的畫面欄（`y=1`）；找不到時 panic 並附整屏。
pub(crate) fn column_x(h: &Harness, column_name: &str) -> u16 {
    let buf = h.terminal.backend().buffer();
    (0..buf.area.width)
        .find(|&x| buf[(x, 1)].symbol() == column_name)
        .unwrap_or_else(|| {
            panic!(
                "column {column_name} must be on screen:\n{}",
                h.buffer_text()
            )
        })
}

/// 列號標頭的畫面列（`x=1..=5`；列號可取多位數，`14`）。
pub(crate) fn row_y(h: &Harness, row_label: &str) -> u16 {
    let buf = h.terminal.backend().buffer();
    (2..buf.area.height)
        .find(|&y| {
            let label: String = (1..=5u16).map(|x| buf[(x, y)].symbol()).collect();
            label.trim() == row_label
        })
        .unwrap_or_else(|| panic!("row {row_label} must be on screen:\n{}", h.buffer_text()))
}

/// 由畫面推點擊點（#104：不重用命中公式）：欄名在〈欄名標頭〉`y=1`，
/// 列號在〈列號標頭〉`x=1..=5`；回傳兩者交叉的格內左上角座標。
pub(crate) fn screen_cell(h: &Harness, column_name: &str, row_label: &str) -> (u16, u16) {
    (column_x(h, column_name), row_y(h, row_label))
}

/// 凍結窗格的垂直分割線畫面欄：欄名標頭的第一個 `│` 是外框，第二個才是分割線。
pub(crate) fn divider_x(h: &Harness) -> u16 {
    let header = screen_row(h, 1);
    let (offset, _) = header
        .match_indices('│')
        .nth(1)
        .expect("the frozen header must carry the vertical divider");
    // `match_indices` 給的是位元組位移；畫面欄要的是顯示寬。
    u16::try_from(crate::text::display_width(&header[..offset]))
        .expect("the divider column must fit on screen")
}

/// 狀態列文字（末 3 列；數字前綴待定顯示斷言用，沿 Harness 接縫）。
pub(crate) fn status_text(h: &Harness) -> String {
    h.status_rows().join("\n")
}

/// 畫面某格的背景色（#105 選取、#162 命中高亮共用的緩衝區斷言）。
pub(crate) fn cell_bg(h: &Harness, column: u16, row: u16) -> ratatui::style::Color {
    h.terminal.backend().buffer()[(column, row)].bg
}

/// 畫面某格的前景色（#162 命中高亮可讀性斷言）。
pub(crate) fn cell_fg(h: &Harness, column: u16, row: u16) -> ratatui::style::Color {
    h.terminal.backend().buffer()[(column, row)].fg
}

/// 畫面某格的修飾鍵（#200：填色格的游標／選取／命中提示只用屬性）。
pub(crate) fn cell_modifier(h: &Harness, column: u16, row: u16) -> ratatui::style::Modifier {
    h.terminal.backend().buffer()[(column, row)].modifier
}

// ---- 輸入與鋪排輔助 ----

pub(crate) fn put_text(h: &mut Harness, row: usize, col: usize, s: &str) {
    use crate::model::{Cell, CellStyle, Value};
    h.stage_cell(
        row,
        col,
        Cell {
            formula: None,
            value: Value::Text(s.to_string()),
            style: CellStyle::default(),
        },
    );
}

pub(crate) fn put_cell(h: &mut Harness, row: usize, col: usize, s: &str) {
    use crate::model::Cell;
    h.stage_cell(row, col, Cell::from_input(s));
}

/// 情境鋪排：文字＋填色＋字色的格；空字串是空值（ADR-0059 的溢出測試用，
/// 其餘鋪排需要單獨的樣式時也沿用它）。
pub(crate) fn styled_cell(text: &str, fill: Option<u32>, font_colour: Option<u32>) -> ModelCell {
    use crate::model::{Cell, CellStyle, Fill, FontColour, Value};
    Cell {
        formula: None,
        value: if text.is_empty() {
            Value::Empty
        } else {
            Value::Text(text.to_string())
        },
        style: CellStyle {
            fill: fill.map(Fill::from_rgb),
            font_colour: font_colour.map(FontColour::from_rgb),
            alignment: None,
        },
    }
}

pub(crate) fn type_str(h: &mut Harness, s: &str) {
    for ch in s.chars() {
        h.press(KeyCode::Char(ch));
    }
}

pub(crate) fn type_cmd(h: &mut Harness, s: &str) -> bool {
    // 前導 `:` 進命令列，逐字輸入，`Enter` 執行；回傳是否離開。
    h.press(KeyCode::Char(':'));
    assert_eq!(h.state.mode(), Mode::CommandLine);
    type_str(h, s);
    h.press(KeyCode::Enter)
}

/// 從 xlsx 家族載入的文件的第一次存檔（#165、#169）：不離開、只顯示
/// 「保留合併」版的來源存檔揭露（重建版）。
///
/// 呼叫端負責「不寫檔」與檔案內容的斷言；這裡只釘住命令結果與揭露文字。
pub(crate) fn type_cmd_warns_source_disclosure(h: &mut Harness, s: &str) {
    type_cmd_warns_source_disclosure_with(h, s, crate::status::SAVE_KEEP_MERGES_AND_STYLES);
}

/// 從不讀合併的來源（xlsb／ods）載入的文件的第一次存檔（#169、#200）：
/// 顯示「來源的合併與填色都不保留」版。
pub(crate) fn type_cmd_warns_source_disclosure_without_merges(h: &mut Harness, s: &str) {
    type_cmd_warns_source_disclosure_with(h, s, crate::status::SAVE_DROP_MERGES_AND_STYLES);
}

/// 從讀得到合併但讀不到填色的來源（xls）載入的文件的第一次存檔（#200）：
/// 顯示「不保留來源填色」版。
pub(crate) fn type_cmd_warns_source_disclosure_without_styles(h: &mut Harness, s: &str) {
    type_cmd_warns_source_disclosure_with(h, s, crate::status::SAVE_KEEP_MERGES_NO_STYLES);
}

/// 第一次存檔只顯示給定的來源存檔揭露（重建版）：不離開、不寫檔。
fn type_cmd_warns_source_disclosure_with(h: &mut Harness, s: &str, wording: &str) {
    assert!(!type_cmd(h, s), "the first save must not quit: {s}");
    assert_eq!(h.state.status(), Some(wording), "{s}");
}

pub(crate) fn press_digits(h: &mut Harness, digits: &str) {
    type_str(h, digits);
}

/// 依序按 `g`、`=` 觸發自動適寬（#43）。
pub(crate) fn press_autofit(h: &mut Harness) {
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('='));
}

/// 在指定格以 Insert 緩衝輸入並確認，回傳該次提交統計。
///
/// 走使用者路徑：游標鋪排 → `i` 載入目標格 → Home + Delete 清空既有可編輯
/// 文字 → 貼上輸入 → 確認。回傳 `confirm_edit` 的 [`Commit`]，統計語義不變。
pub(crate) fn edit_commit(h: &mut Harness, row: usize, col: usize, text: &str) -> Commit {
    h.place_cursor(row, col);
    h.press(KeyCode::Char('i'));
    let existing = h
        .state
        .formula_text(row, col)
        .unwrap_or_else(|| h.state.cell_text(row, col));
    h.press(KeyCode::Home);
    for _ in 0..existing.chars().count() {
        h.press(KeyCode::Delete);
    }
    if !text.is_empty() {
        h.paste(text);
    }
    h.state.confirm_edit(0, 0)
}

/// 情境腳本：游標放到 `top,left`，`v` 後以 `hjkl` 擴張到 `bottom,right`。
///
/// 作用格停在選取右下角（`bottom,right`），用來釘住「貼上以正規化選取左上
/// 起算，而不是作用格」。
pub(crate) fn select_rect(h: &mut Harness, top: usize, left: usize, bottom: usize, right: usize) {
    h.place_cursor(top, left);
    h.press(KeyCode::Char('v'));
    for _ in left..right {
        h.press(KeyCode::Char('l'));
    }
    for _ in top..bottom {
        h.press(KeyCode::Char('j'));
    }
}

/// 2x2 剪貼簿 fixture：A1:B2 放值與相對公式，`v l j y` 複製後回 Normal。
pub(crate) fn clipboard_2x2(h: &mut Harness) {
    put_cell(h, 0, 0, "1");
    put_cell(h, 0, 1, "=A1");
    put_cell(h, 1, 0, "2");
    put_cell(h, 1, 1, "=A2");
    select_rect(h, 0, 0, 1, 1);
    h.press(KeyCode::Char('y'));
}

// ---- 滑鼠事件形狀 ----

/// 左鍵按下（#104 點擊的唯一事件形狀）。
pub(crate) fn left_click(h: &mut Harness, column: u16, row: u16) {
    h.mouse(MouseEventKind::Down(MouseButton::Left), column, row);
}

/// 左鍵按住拖曳（#105：按下後的第一個 Drag 才進 Visual）。
pub(crate) fn left_drag(h: &mut Harness, column: u16, row: u16) {
    h.mouse(MouseEventKind::Drag(MouseButton::Left), column, row);
}

/// 左鍵放開（#105：Visual 中單格選取回 Normal，其餘留在 Visual）；座標即
/// 指標放開的位置，必須命中資料格才會收合。
pub(crate) fn left_up(h: &mut Harness, column: u16, row: u16) {
    h.mouse(MouseEventKind::Up(MouseButton::Left), column, row);
}

// ---- 日誌沙箱（#157） ----

/// 序列化會設定行程層級 `XDG_DATA_HOME` 並讀日誌檔的測試。
///
/// `log_path()` 每次呼叫都讀環境變數；兩支以上的測試各自改寫它時，日誌行
/// 會落到對方目錄。設定與讀取整段都在這把鎖內完成。
static LOG_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// 專屬 `XDG_DATA_HOME` 的日誌沙箱：與其他讀日誌的測試互斥。
///
/// 持鎖直到 `Drop`（還原環境變數、刪除目錄）；`text()` 在沙箱內讀日誌，
/// 測試因此不必各自抄一份存檔／還原儀式。
pub(crate) struct LogSandbox {
    /// 序列化環境變數的鎖（`Drop` 時才放開）。
    _lock: std::sync::MutexGuard<'static, ()>,
    /// 這次的資料目錄。
    dir: PathBuf,
    /// 進來前的值。
    previous: Option<std::ffi::OsString>,
}

impl LogSandbox {
    /// 建立專屬資料目錄並把 `XDG_DATA_HOME` 指過去。
    pub(crate) fn new() -> Self {
        let lock = LOG_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let dir = tmp_path("log-sandbox");
        std::fs::create_dir_all(&dir).expect("create log sandbox");
        let previous = std::env::var_os("XDG_DATA_HOME");
        // SAFETY: 單測行程內設 env；LOG_ENV_LOCK 序列化所有讀寫此變數的測試。
        unsafe { std::env::set_var("XDG_DATA_HOME", &dir) };
        Self {
            _lock: lock,
            dir,
            previous,
        }
    }

    /// 沙箱的資料目錄（放其他 fixture 檔用）。
    pub(crate) fn dir(&self) -> &Path {
        &self.dir
    }

    /// 目前日誌檔路徑（環境變數仍指向沙箱）。
    pub(crate) fn path(&self) -> PathBuf {
        crate::app::log_path()
    }

    /// 目前日誌檔全文。
    pub(crate) fn text(&self) -> String {
        std::fs::read_to_string(self.path()).unwrap_or_default()
    }

    /// 日誌中含 `needle` 的行數。
    pub(crate) fn lines_with(&self, needle: &str) -> usize {
        self.text()
            .lines()
            .filter(|line| line.contains(needle))
            .count()
    }
}

impl Drop for LogSandbox {
    fn drop(&mut self) {
        // SAFETY: 同 `new`。
        unsafe {
            match &self.previous {
                Some(value) => std::env::set_var("XDG_DATA_HOME", value),
                None => std::env::remove_var("XDG_DATA_HOME"),
            }
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

// ---- fixture 與 temp 檔（#131） ----

/// 讀 repo 內已提交的 fixture（`tests/fixtures/<relative>`）。
pub(crate) fn committed_fixture(relative: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(relative)
}

/// 把 `xls/formulas.xls` 第一條公式（A2 `A1*2`）的 token 首 byte 換成未定義
/// 的 Ptg（0xFF），calamine 會回 `Unrecognised formula ...` 佔位字串。
fn corrupt_xls_formula() -> Vec<u8> {
    // A1*2 的 rgce：PtgRef A1、PtgInt 2、PtgMul。
    const TOKENS: &[u8] = &[0x44, 0x00, 0x00, 0x00, 0xC0, 0x1E, 0x02, 0x00, 0x05];
    let mut bytes = std::fs::read(committed_fixture("xls/formulas.xls")).expect("read fixture");
    let at = bytes
        .windows(TOKENS.len())
        .position(|window| window == TOKENS)
        .expect("A1*2 token stream must exist in the fixture");
    bytes[at] = 0xFF;
    bytes
}

/// 把 corrupt 後的公式 fixture 寫到專屬 temp 路徑並回傳。
pub(crate) fn corrupt_xls_formula_fixture(name: &str) -> std::path::PathBuf {
    let path = tmp_path(name);
    std::fs::write(&path, corrupt_xls_formula()).expect("write corrupt formula fixture");
    path
}

pub(crate) fn tmp_path(name: &str) -> std::path::PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!("excel-rs-test-{nanos}-{name}"))
}

/// 專屬 temp 目錄：`Drop` 時還原可寫權限（權限測試用）並刪除整棵目錄。
///
/// 每個用到真實檔案的行為測試各自建立、各自清理；不共用固定路徑。
pub(crate) struct TempDir {
    path: PathBuf,
}

impl TempDir {
    /// 建立唯一目錄（名稱只用於除錯）。
    pub(crate) fn new(name: &str) -> Self {
        let path = tmp_path(&format!("dir-{name}"));
        std::fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    /// 目錄路徑。
    pub(crate) fn path(&self) -> &std::path::Path {
        &self.path
    }

    /// 目錄下的路徑（不建立）。
    pub(crate) fn join(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&self.path, std::fs::Permissions::from_mode(0o755));
        }
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// 把目前活頁簿存成未存檔基準（隔離 setup 直接改簿造成的差異）。
pub(crate) fn save_baseline(h: &mut Harness) -> std::path::PathBuf {
    let path = tmp_path("baseline.xlsx");
    h.stage_save_target(path.clone());
    h.state.save().expect("baseline save");
    assert!(!h.state.is_dirty(), "baseline must be clean");
    path
}

/// 寫一個 `.csv` fixture 到專屬 temp 目錄：檔名可控（供工作表名斷言）。
pub(crate) fn write_csv_fixture(name: &str, content: impl AsRef<[u8]>) -> std::path::PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("excel-rs-behavior-csv-{nanos}"));
    std::fs::create_dir_all(&dir).expect("create csv fixture dir");
    let path = dir.join(name);
    std::fs::write(&path, content).expect("write csv fixture");
    path
}

/// 清掉 CSV fixture 的專屬目錄。
pub(crate) fn cleanup_csv_fixture(path: &std::path::Path) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// xlsx zip 內某個 part 的文字（`:w` 型別驗收用）。
pub(crate) fn xlsx_part(path: &std::path::Path, name: &str) -> String {
    use std::io::Read;
    let file = std::fs::File::open(path).expect("open xlsx");
    let mut archive = zip::ZipArchive::new(file).expect("xlsx is a zip");
    let mut text = String::new();
    archive
        .by_name(name)
        .unwrap_or_else(|_| panic!("{name} exists"))
        .read_to_string(&mut text)
        .expect("read xlsx part");
    text
}

/// `xl/worksheets/sheet1.xml` 的文字（zip 檢查用）。
pub(crate) fn sheet_xml(path: &std::path::Path) -> String {
    xlsx_part(path, "xl/worksheets/sheet1.xml")
}

/// 把 xlsx 內的某個 part 換成指定內容（#174 的壞 merge XML fixture）。
///
/// 其餘 part 原樣複製；只給測試產生「生成後再破壞」的 fixture 用，呼叫端
/// 負責之後刪檔。
pub(crate) fn rewrite_xlsx_part(path: &std::path::Path, part: &str, content: &str) {
    use std::io::{Read, Write};
    let file = std::fs::File::open(path).expect("open xlsx");
    let mut archive = zip::ZipArchive::new(file).expect("xlsx is a zip");
    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).expect("zip entry");
        let name = entry.name().to_string();
        let mut data = Vec::new();
        entry.read_to_end(&mut data).expect("read zip entry");
        entries.push((name, data));
    }
    drop(archive);
    let file = std::fs::File::create(path).expect("rewrite xlsx");
    let mut writer = zip::ZipWriter::new(file);
    for (name, data) in entries {
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        writer.start_file(&name, options).expect("start zip entry");
        if name == part {
            writer.write_all(content.as_bytes()).expect("write part");
        } else {
            writer.write_all(&data).expect("copy zip entry");
        }
    }
    writer.finish().expect("finish xlsx");
}

/// sheet1.xml 內某一格的完整 `<c ...>...</c>` 元素。
pub(crate) fn cell_xml<'a>(xml: &'a str, reference: &str) -> &'a str {
    let open = format!(r#"<c r="{reference}""#);
    let start = xml
        .find(&open)
        .unwrap_or_else(|| panic!("cell {reference} missing; got: {xml}"));
    let end = xml[start..].find("</c>").expect("cell element closes") + 4;
    &xml[start..start + end]
}

// ---- 檔案 mtime 鋪排（#152） ----

/// 整秒的固定瞬間（避開粗粒度 FS 的進位）。
pub(crate) fn instant(secs: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(secs)
}

/// 以 `std::fs::File::set_times` 鋪排 mtime，不 sleep。
pub(crate) fn set_mtime(path: &Path, time: SystemTime) {
    let file = std::fs::OpenOptions::new()
        .write(true)
        .open(path)
        .expect("open fixture to set times");
    file.set_times(std::fs::FileTimes::new().set_modified(time))
        .expect("set fixture mtime");
}

// ---- 上游公式參照回歸（#160） ----

/// 比對上游 `formula_references` fixture 的公式原文，並確認 `recalc` 後的值
/// 等於 fixture 的快取值。
///
/// 兩份上游 fixture（xls／xlsb）都把公式放在 D 欄、值在 A/B 與 D 欄；
/// `expected` 逐字取自上游 `tests/test.rs` 的同名測試，不是目前讀取器的
/// 輸出快照。
pub(crate) fn assert_formula_references(
    workbook: &mut crate::model::Workbook,
    sheet: usize,
    column: usize,
    expected: &[&str],
) {
    let formulas: Vec<Option<String>> = (0..expected.len())
        .map(|row| {
            workbook.sheets[sheet]
                .get(row, column)
                .formula
                .as_ref()
                .map(|formula| formula.as_str().to_string())
        })
        .collect();
    let want: Vec<Option<String>> = expected
        .iter()
        .map(|formula| Some(format!("={formula}")))
        .collect();
    assert_eq!(formulas, want, "formula text must match upstream");

    let cached: Vec<crate::model::Value> = (0..expected.len())
        .map(|row| workbook.sheets[sheet].get(row, column).value.clone())
        .collect();
    let mut seed = crate::formula::all_formula_seed(workbook);
    crate::formula::recalc(workbook, &mut seed);
    let recomputed: Vec<crate::model::Value> = (0..expected.len())
        .map(|row| workbook.sheets[sheet].get(row, column).value.clone())
        .collect();
    assert_eq!(
        recomputed, cached,
        "recalc must reproduce the cached values of every reference shape"
    );
}

// ---- 測試支援依賴守門（#131） ----

#[cfg(test)]
mod tests {
    /// `use` 路徑是否提到某個兄弟模組：涵蓋 grouped 與 super 形式，但不把
    /// 標準函式庫的同名模組當成 crate 內的兄弟。
    fn imports_module(src: &str, module: &str) -> bool {
        src.lines().any(|line| {
            let line = line.trim_start();
            let crate_path = line.starts_with("use crate::")
                || line.starts_with("use super::")
                || line.starts_with("use self::");
            crate_path
                && line
                    .split(|c: char| !c.is_alphanumeric() && c != '_')
                    .any(|word| word == module)
        })
    }

    #[test]
    fn test_support_has_no_format_dependency() {
        // 方向：支援模組只依賴 app/model/editor/commit/config，不依賴 io 或格式模組。
        let src = include_str!("test_support.rs");
        for sibling in ["io", "format", "load", "csv", "xls", "xlsb", "ods", "xlsx"] {
            assert!(
                !src.contains(&format!("crate::{sibling}")),
                "test_support.rs must not depend on `{sibling}`"
            );
            assert!(
                !src.contains(&format!("super::{sibling}")),
                "test_support.rs must not depend on `{sibling}`"
            );
            assert!(
                !imports_module(src, sibling),
                "test_support.rs must not import `{sibling}` (grouped and super paths count)"
            );
        }
        // 守門本身要抓得到 grouped 與 super 形式，且不誤判標準函式庫的 io。
        let grouped = format!("use crate::{{{}, model}};", "io");
        let direct = format!("use super::{};", "io");
        assert!(imports_module(&grouped, "io"));
        assert!(imports_module(&direct, "io"));
        assert!(!imports_module("use crate::model::Cell;", "io"));
        assert!(!imports_module("use std::io::Read;", "io"));
    }
}
