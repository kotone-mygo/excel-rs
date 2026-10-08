//! 單一 `AppState` 主迴圈雛形：crossterm 事件 → `vim` 轉命令 → 改 `model`
//! → 標 dirty →（#15 重算）→ 每幀全量重繪視窗。
//!
//! 跨層只許 `app` 調度；`model` 不依賴兄弟。

use std::collections::HashSet;

use crossterm::event::{KeyCode, KeyModifiers};
use ratatui::{backend::TestBackend, Terminal};

use crate::config::Config;
use crate::model::{Address, Workbook, MAX_COLS, MAX_ROWS};
use crate::vim::{translate_move, Mode};

/// Undo 深度（沿 spec：100 步環形丟棄，骨架只記筆數）。
pub const UNDO_DEPTH: usize = 100;

/// Undo 佔位（#19 實作 command pattern 前後快照）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UndoEntry {
    /// 操作標籤。
    pub label: String,
}

/// 單一應用狀態（簿 + 選取 + 模式 + undo 棧 + dirty 集）。
pub struct AppState {
    /// 活頁簿。
    pub workbook: Workbook,
    /// 作用中工作表。
    pub sheet: usize,
    /// 游標列。
    pub cursor_row: usize,
    /// 游標欄。
    pub cursor_col: usize,
    /// 模式。
    pub mode: Mode,
    /// Vim 開關。
    pub vim_enabled: bool,
    /// 狀態列訊息（含 config 警告）。
    pub status_message: Option<String>,
    /// 視窗原點（列）。
    pub viewport_top: usize,
    /// 視窗原點（欄）。
    pub viewport_left: usize,
    /// 待重算 dirty 集。
    pub dirty: HashSet<Address>,
    /// Undo 棧。
    pub undo_stack: Vec<UndoEntry>,
}

impl AppState {
    /// 由設定建立（含可選警告訊息）。
    pub fn new(config: &Config, status_message: Option<String>) -> Self {
        Self {
            workbook: Workbook::new(),
            sheet: 0,
            cursor_row: 0,
            cursor_col: 0,
            mode: Mode::Normal,
            vim_enabled: config.vim.enabled,
            status_message,
            viewport_top: 0,
            viewport_left: 0,
            dirty: HashSet::new(),
            undo_stack: Vec::new(),
        }
    }

    /// 無警告的便捷建立。
    pub fn with_defaults() -> Self {
        Self::new(&Config::default(), None)
    }

    /// 列數（spec 上限）。
    pub fn row_count(&self) -> usize {
        MAX_ROWS
    }

    /// 欄數（spec 上限）。
    pub fn col_count(&self) -> usize {
        MAX_COLS
    }

    /// 游標 `A1` 字串。
    pub fn cursor_a1(&self) -> String {
        Address::new(self.sheet, self.cursor_row, self.cursor_col).to_a1()
    }

    /// 格顯示文字（渲染層 `ui::cell_text` 擁有；此處轉交）。
    pub fn cell_display(&self, row: usize, col: usize) -> String {
        crate::ui::cell_text(&self.workbook.sheets[self.sheet].get(row, col))
    }

    /// 由可用高度推可見列數（轉交 `ui`，單向 `app → ui`）。
    pub fn visible_rows(&self, area_height: u16) -> usize {
        crate::ui::visible_rows(area_height)
    }

    /// 由可用寬度推可見欄數（轉交 `ui`）。
    pub fn visible_cols(&self, area_width: u16) -> usize {
        crate::ui::visible_cols(area_width)
    }

    /// 視窗原點（保證游標可見，轉交 `ui`）。
    pub fn viewport_origin(&self, vis_rows: usize, vis_cols: usize) -> (usize, usize) {
        crate::ui::viewport_origin(
            self.cursor_row,
            self.cursor_col,
            self.viewport_top,
            self.viewport_left,
            vis_rows,
            vis_cols,
        )
    }

    fn keep_visible_with(&mut self, vis_rows: usize, vis_cols: usize) {
        let (top, left) = self.viewport_origin(vis_rows, vis_cols);
        self.viewport_top = top;
        self.viewport_left = left;
    }

    /// 移動游標（含夾取與視窗跟隨；`vis` 為未知時用保守預設）。
    pub fn move_cursor(&mut self, drow: isize, dcol: isize) {
        let rows = self.row_count() as isize;
        let cols = self.col_count() as isize;
        let r = (self.cursor_row as isize + drow).clamp(0, rows - 1) as usize;
        let c = (self.cursor_col as isize + dcol).clamp(0, cols - 1) as usize;
        self.cursor_row = r;
        self.cursor_col = c;
        // 骨架用預設視窗跟隨（真實尺寸於 draw 時修正）。
        self.keep_visible_with(20, 8);
    }

    /// 標 dirty（後續票由編輯路徑呼叫；骨架先立形狀）。
    pub fn mark_dirty(&mut self, addr: Address) {
        self.dirty.insert(addr);
    }

    /// 處理單鍵；回傳 `true` 表示離開主迴圈（骨架：`q` / `Ctrl-C`）。
    pub fn handle_key(&mut self, code: KeyCode, mods: KeyModifiers) -> bool {
        if code == KeyCode::Char('c') && mods.contains(KeyModifiers::CONTROL) {
            return true;
        }
        if let Some((dr, dc)) = translate_move(self.mode, self.vim_enabled, code, mods) {
            self.move_cursor(dr, dc);
            return false;
        }
        // 骨架最小命令：Normal 下 `q` 離開（完整 `:q` 見 #18）。
        if self.mode == Mode::Normal && code == KeyCode::Char('q') {
            return true;
        }
        false
    }

    /// 繪製到給定 `Frame`（組 `RenderState` 轉交 `ui`，單向 `app → ui`）。
    pub fn draw_to(&self, frame: &mut ratatui::Frame) {
        let rs = crate::ui::RenderState {
            workbook: &self.workbook,
            sheet: self.sheet,
            cursor_row: self.cursor_row,
            cursor_col: self.cursor_col,
            mode: self.mode,
            vim_enabled: self.vim_enabled,
            status: self.status_message.as_deref(),
            viewport_top: self.viewport_top,
            viewport_left: self.viewport_left,
        };
        crate::ui::draw(frame, &rs);
    }
}

/// Headless 測試 harness：腳本化按鍵 → `AppState` → `TestBackend` 斷言。
pub struct Harness {
    /// 被測狀態。
    pub state: AppState,
    /// 記憶體終端。
    pub terminal: Terminal<TestBackend>,
}

impl Harness {
    /// 建立 harness（預設 80×20）。
    pub fn new(width: u16, height: u16) -> Self {
        let backend = TestBackend::new(width, height);
        let terminal = Terminal::new(backend).expect("test terminal");
        Self {
            state: AppState::with_defaults(),
            terminal,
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

    /// 依序按多鍵。
    pub fn keys(&mut self, seq: &[(KeyCode, KeyModifiers)]) {
        for (code, mods) in seq {
            self.state.handle_key(*code, *mods);
        }
    }

    /// 重繪到 `TestBackend`。
    pub fn render(&mut self) {
        let rs = crate::ui::RenderState {
            workbook: &self.state.workbook,
            sheet: self.state.sheet,
            cursor_row: self.state.cursor_row,
            cursor_col: self.state.cursor_col,
            mode: self.state.mode,
            vim_enabled: self.state.vim_enabled,
            status: self.state.status_message.as_deref(),
            viewport_top: self.state.viewport_top,
            viewport_left: self.state.viewport_left,
        };
        self.terminal
            .draw(|f| crate::ui::draw(f, &rs))
            .expect("draw to TestBackend");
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hjkl_moves_cursor_and_renders_in_test_backend() {
        // Seam 1 demo：腳本化按鍵 → AppState → TestBackend 斷言。
        let mut h = Harness::new(80, 20);
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (0, 0));

        h.press(KeyCode::Char('l'));
        h.press(KeyCode::Char('j'));
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (1, 1));
        assert_eq!(h.state.cursor_a1(), "B2");

        h.press(KeyCode::Char('k'));
        h.press(KeyCode::Char('h'));
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (0, 0));

        h.render();
        let text = h.buffer_text();
        // 狀態列含模式 + 位址（獨立字面量，非重算 expected）。
        assert!(text.contains("[N]"), "buffer must show Normal mode:\n{text}");
        assert!(
            text.contains("A1"),
            "buffer must show cursor A1:\n{text}"
        );

        // 再走一步，位址跟著變。
        h.press(KeyCode::Char('l'));
        h.render();
        let text2 = h.buffer_text();
        assert!(text2.contains("B1"), "buffer must show B1:\n{text2}");
    }

    #[test]
    fn movement_clamps_at_grid_edges() {
        let mut h = Harness::new(80, 20);
        h.press(KeyCode::Char('h'));
        h.press(KeyCode::Char('k'));
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (0, 0));
    }

    #[test]
    fn bad_config_warning_surfaces_in_status_bar() {
        let cfg = Config::default();
        let mut h = Harness::new(80, 20);
        h.state = AppState::new(&cfg, Some("config 解析失敗，已用預設啟動".to_string()));
        h.render();
        let text = h.buffer_text();
        // 寬字元在 buffer 佔 2 列（延續格為空白），壓掉空白再斷言。
        let compact: String = text.chars().filter(|c| *c != ' ').collect();
        assert!(
            compact.contains("預設"),
            "status bar must surface config warning, got:\n{text}"
        );
    }
}
