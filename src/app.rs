//! 單一 `AppState` 主迴圈雛形：crossterm 事件 → `vim` 轉命令 → 改 `model`
//! → 標 dirty →（#15 重算）→ 每幀全量重繪視窗。
//!
//! 跨層只許 `app` 調度；`model` 不依賴兄弟。

use std::collections::HashSet;

use crossterm::event::{KeyCode, KeyModifiers};
use ratatui::{Terminal, backend::TestBackend};

use crate::config::Config;
use crate::model::{Address, Cell as ModelCell, MAX_COLS, MAX_ROWS, Workbook};
use crate::vim::{Mode, NormalAction, translate_normal};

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
    /// `g` 前綴等待（`gg` 到頂；原型已驗證做法）。
    pub pending_g: bool,
    /// 上次已知可見列數（draw 時自適應更新；半頁以此為步長）。
    pub vis_rows: usize,
    /// 上次已知可見欄數。
    pub vis_cols: usize,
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
            pending_g: false,
            vis_rows: 20,
            vis_cols: 8,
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

    /// 以目前已知視窗保證游標可見。
    fn keep_visible(&mut self) {
        let (vr, vc) = (self.vis_rows.max(1), self.vis_cols.max(1));
        self.keep_visible_with(vr, vc);
    }

    /// 同步視窗到實際終端面積（每幀呼叫；縮放自適應）。
    fn sync_to_area(&mut self, area: ratatui::layout::Rect) {
        let (vr, vc) = crate::ui::vis_from_area(area);
        self.vis_rows = vr.max(1);
        self.vis_cols = vc.max(1);
        self.keep_visible();
    }

    /// 該格是否為空（`w`/`b` 詞跳的空白定義：預設空儲存格）。
    fn is_empty_cell(&self, row: usize, col: usize) -> bool {
        self.workbook.sheets[self.sheet].get(row, col) == ModelCell::default()
    }

    /// 移動游標（含夾取與視窗跟隨；步長以已知視窗跟隨）。
    pub fn move_cursor(&mut self, drow: isize, dcol: isize) {
        let rows = self.row_count() as isize;
        let cols = self.col_count() as isize;
        let r = (self.cursor_row as isize + drow).clamp(0, rows - 1) as usize;
        let c = (self.cursor_col as isize + dcol).clamp(0, cols - 1) as usize;
        self.cursor_row = r;
        self.cursor_col = c;
        self.pending_g = false;
        self.keep_visible();
    }

    /// `gg` 到頂（保持欄不變）。
    pub fn go_top(&mut self) {
        self.cursor_row = 0;
        self.pending_g = false;
        self.keep_visible();
    }

    /// `G` 到底（保持欄不變，夾取於 10,000 列邊界）。
    pub fn go_bottom(&mut self) {
        self.cursor_row = self.row_count() - 1;
        self.pending_g = false;
        self.keep_visible();
    }

    /// `0` 行首。
    pub fn row_start(&mut self) {
        self.cursor_col = 0;
        self.pending_g = false;
        self.keep_visible();
    }

    /// `$` 行末（末欄 256 欄邊界）。
    pub fn row_end(&mut self) {
        self.cursor_col = self.col_count() - 1;
        self.pending_g = false;
        self.keep_visible();
    }

    /// `w` 下個詞首：同列向右找下個非空連段起點；無則行末夾取。
    ///
    /// 詞定義：連續非空格為一詞（空格 = 空儲存格）。
    pub fn word_forward(&mut self) {
        let row = self.cursor_row;
        let cur = self.cursor_col;
        let mut target = self.col_count() - 1;
        for c in (cur + 1)..self.col_count() {
            if !self.is_empty_cell(row, c) && (c == 0 || self.is_empty_cell(row, c - 1)) {
                target = c;
                break;
            }
        }
        self.cursor_col = target;
        self.pending_g = false;
        self.keep_visible();
    }

    /// `b` 上個詞首：同列向左找上個非空連段起點；無則行首夾取。
    ///
    /// 已在詞首則跳向上個詞首；在詞中則回本詞詞首；在空白則跳向上個詞首。
    pub fn word_backward(&mut self) {
        let row = self.cursor_row;
        let cur = self.cursor_col;
        let cur_is_word_start =
            !self.is_empty_cell(row, cur) && (cur == 0 || self.is_empty_cell(row, cur - 1));
        let start_search = if cur_is_word_start {
            cur.saturating_sub(1)
        } else {
            cur
        };
        let mut target = 0;
        let mut found = false;
        for c in (0..=start_search).rev() {
            if !self.is_empty_cell(row, c) && (c == 0 || self.is_empty_cell(row, c - 1)) {
                target = c;
                found = true;
                break;
            }
            if c == 0 {
                break;
            }
        }
        // 在詞中（非詞首的非空格）但迴圈未命中時，`found` 已涵蓋本詞詞首；
        // 全空列則維持行首。
        if !found {
            target = 0;
        }
        self.cursor_col = target;
        self.pending_g = false;
        self.keep_visible();
    }

    /// `Ctrl-D` 下半頁（步長 `vis_rows/2`，至少 1 格，夾取不 panic）。
    pub fn half_page_down(&mut self) {
        let step = (self.vis_rows.max(1) / 2).max(1) as isize;
        let r = ((self.cursor_row as isize + step).min(self.row_count() as isize - 1)) as usize;
        self.cursor_row = r;
        self.pending_g = false;
        self.keep_visible();
    }

    /// `Ctrl-U` 上半頁。
    pub fn half_page_up(&mut self) {
        let step = (self.vis_rows.max(1) / 2).max(1) as isize;
        let r = (self.cursor_row as isize - step).max(0) as usize;
        self.cursor_row = r;
        self.pending_g = false;
        self.keep_visible();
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
        // `gg` 前綴：上鍵為 `g` 且本鍵仍是無修飾 `g` 即到頂；
        // 否則清除前綴後繼續解本鍵（本鍵為 `g` 則重新進入前綴）。
        if self.pending_g
            && self.mode == Mode::Normal
            && self.vim_enabled
            && code == KeyCode::Char('g')
            && !mods.contains(KeyModifiers::CONTROL)
            && !mods.contains(KeyModifiers::ALT)
        {
            self.go_top();
            return false;
        }
        self.pending_g = false;
        match translate_normal(self.mode, self.vim_enabled, code, mods) {
            Some(NormalAction::Move(dr, dc)) => {
                self.move_cursor(dr, dc);
                return false;
            }
            Some(NormalAction::FirstG) => {
                self.pending_g = true;
                return false;
            }
            Some(NormalAction::GoBottom) => {
                self.go_bottom();
                return false;
            }
            Some(NormalAction::RowStart) => {
                self.row_start();
                return false;
            }
            Some(NormalAction::RowEnd) => {
                self.row_end();
                return false;
            }
            Some(NormalAction::WordNext) => {
                self.word_forward();
                return false;
            }
            Some(NormalAction::WordPrev) => {
                self.word_backward();
                return false;
            }
            Some(NormalAction::HalfUp) => {
                self.half_page_up();
                return false;
            }
            Some(NormalAction::HalfDown) => {
                self.half_page_down();
                return false;
            }
            None => {}
        }
        // 骨架最小命令：Normal 下無修飾 `q` 離開（完整 `:q` 見 #18）。
        if self.mode == Mode::Normal
            && code == KeyCode::Char('q')
            && !mods.contains(KeyModifiers::CONTROL)
            && !mods.contains(KeyModifiers::ALT)
        {
            return true;
        }
        false
    }

    /// 繪製到給定 `Frame`（先同步視窗自適應，再組 `RenderState` 轉交 `ui`）。
    pub fn draw_to(&mut self, frame: &mut ratatui::Frame) {
        self.sync_to_area(frame.area());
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

    /// 重繪到 `TestBackend`（經 `AppState::draw_to` 同步視窗自適應）。
    pub fn render(&mut self) {
        let state = &mut self.state;
        self.terminal
            .draw(|f| state.draw_to(f))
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
        assert!(
            text.contains("[N]"),
            "buffer must show Normal mode:\n{text}"
        );
        assert!(text.contains("A1"), "buffer must show cursor A1:\n{text}");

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
    fn gg_goes_to_first_row_keeping_col() {
        let mut h = Harness::new(80, 20);
        h.state.cursor_row = 50;
        h.state.cursor_col = 3;
        h.press(KeyCode::Char('g'));
        // 單 g 只 pend，不跳（原型已驗證做法）。
        assert_eq!(h.state.cursor_row, 50);
        assert!(h.state.pending_g);
        h.press(KeyCode::Char('g'));
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (0, 3));
        assert_eq!(h.state.cursor_a1(), "D1");
        assert!(!h.state.pending_g);
    }

    #[test]
    fn single_g_cleared_by_other_key() {
        let mut h = Harness::new(80, 20);
        h.state.cursor_row = 10;
        h.press(KeyCode::Char('g'));
        assert!(h.state.pending_g);
        h.press(KeyCode::Char('j'));
        assert!(!h.state.pending_g);
        assert_eq!(h.state.cursor_row, 11);
    }

    #[test]
    fn big_g_goes_to_last_row_keeping_col() {
        let mut h = Harness::new(80, 20);
        h.state.cursor_col = 2;
        h.press(KeyCode::Char('G'));
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (MAX_ROWS - 1, 2));
        assert_eq!(h.state.cursor_a1(), "C10000");
    }

    #[test]
    fn zero_and_dollar_jump_row_ends() {
        let mut h = Harness::new(80, 20);
        h.press(KeyCode::Char('$'));
        assert_eq!(h.state.cursor_col, MAX_COLS - 1);
        assert_eq!(h.state.cursor_a1(), "IV1");
        h.press(KeyCode::Char('0'));
        assert_eq!(h.state.cursor_col, 0);
        assert_eq!(h.state.cursor_a1(), "A1");
    }

    #[test]
    fn vim_off_ignores_extended_motions() {
        let mut h = Harness::new(80, 20);
        h.state.vim_enabled = false;
        h.state.cursor_row = 5;
        h.state.cursor_col = 5;
        for code in [
            KeyCode::Char('g'),
            KeyCode::Char('G'),
            KeyCode::Char('0'),
            KeyCode::Char('$'),
            KeyCode::Char('w'),
            KeyCode::Char('b'),
            KeyCode::Char('h'),
            KeyCode::Char('j'),
        ] {
            h.press(code);
        }
        h.press_with_mods(KeyCode::Char('d'), KeyModifiers::CONTROL);
        h.press_with_mods(KeyCode::Char('u'), KeyModifiers::CONTROL);
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (5, 5));
        // 方向鍵仍可用（無 modal 保證）。
        h.press(KeyCode::Right);
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (5, 6));
    }

    #[test]
    fn grid_edges_never_panic_and_clamp() {
        let mut h = Harness::new(80, 20);
        // 左上超界夾取。
        for _ in 0..5 {
            h.press(KeyCode::Char('h'));
            h.press(KeyCode::Char('k'));
            h.press(KeyCode::Char('0'));
            h.press_with_mods(KeyCode::Char('u'), KeyModifiers::CONTROL);
        }
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (0, 0));
        // 右下超界夾取：$ 到末欄、G 到末列、再走不超界。
        h.press(KeyCode::Char('$'));
        h.press(KeyCode::Char('G'));
        assert_eq!(
            (h.state.cursor_row, h.state.cursor_col),
            (MAX_ROWS - 1, MAX_COLS - 1)
        );
        h.press(KeyCode::Char('l'));
        h.press(KeyCode::Char('j'));
        h.press(KeyCode::Char('w'));
        h.press_with_mods(KeyCode::Char('d'), KeyModifiers::CONTROL);
        assert_eq!(
            (h.state.cursor_row, h.state.cursor_col),
            (MAX_ROWS - 1, MAX_COLS - 1)
        );
        // 超界 `b`/`0`/`gg` 回界內亦不 panic。
        h.press(KeyCode::Char('0'));
        h.press(KeyCode::Char('g'));
        h.press(KeyCode::Char('g'));
        assert_eq!(h.state.cursor_row, 0);
    }

    fn put_text(h: &mut Harness, row: usize, col: usize, s: &str) {
        use crate::model::{Cell, Value};
        h.state.workbook.sheets[h.state.sheet]
            .set(
                row,
                col,
                Cell {
                    formula: None,
                    value: Value::Text(s.to_string()),
                    dirty: false,
                },
            )
            .expect("in-bounds put");
    }

    #[test]
    fn w_jumps_to_next_word_start_on_same_row() {
        let mut h = Harness::new(80, 20);
        // 列 0：A1=字、B1=空、C1D1=連段、E1=空、F1=字。
        put_text(&mut h, 0, 0, "a");
        put_text(&mut h, 0, 2, "c");
        put_text(&mut h, 0, 3, "d");
        put_text(&mut h, 0, 5, "f");
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (0, 0));
        h.press(KeyCode::Char('w'));
        assert_eq!(
            h.state.cursor_col, 2,
            "w from word start jumps to next word"
        );
        h.press(KeyCode::Char('w'));
        assert_eq!(h.state.cursor_col, 5);
        // 已無下個詞 → 行末夾取。
        h.press(KeyCode::Char('w'));
        assert_eq!(h.state.cursor_col, MAX_COLS - 1);
    }

    #[test]
    fn b_jumps_to_prev_word_start_on_same_row() {
        let mut h = Harness::new(80, 20);
        put_text(&mut h, 0, 0, "a");
        put_text(&mut h, 0, 2, "c");
        put_text(&mut h, 0, 3, "d");
        put_text(&mut h, 0, 5, "f");
        h.state.cursor_col = 5;
        h.press(KeyCode::Char('b'));
        assert_eq!(h.state.cursor_col, 2);
        h.press(KeyCode::Char('b'));
        assert_eq!(h.state.cursor_col, 0);
        // 已在首詞詞首 → 行首夾取。
        h.press(KeyCode::Char('b'));
        assert_eq!(h.state.cursor_col, 0);
    }

    #[test]
    fn w_b_inside_word_and_on_blank_behave_like_vim() {
        let mut h = Harness::new(80, 20);
        put_text(&mut h, 0, 2, "c");
        put_text(&mut h, 0, 3, "d");
        put_text(&mut h, 0, 4, "e");
        // 在詞中（D1）按 b 回本詞詞首 C1。
        h.state.cursor_col = 3;
        h.press(KeyCode::Char('b'));
        assert_eq!(h.state.cursor_col, 2);
        // 在空白（B1）按 w 到下個詞首 C1。
        h.state.cursor_col = 1;
        h.press(KeyCode::Char('w'));
        assert_eq!(h.state.cursor_col, 2);
        // 在空白（B1）按 b 到上個詞首 → 無上個詞則行首。
        h.state.cursor_col = 1;
        h.press(KeyCode::Char('b'));
        assert_eq!(h.state.cursor_col, 0);
    }

    #[test]
    fn w_b_on_empty_row_clamp_without_panic() {
        let mut h = Harness::new(80, 20);
        h.press(KeyCode::Char('w'));
        assert_eq!(h.state.cursor_col, MAX_COLS - 1);
        h.press(KeyCode::Char('b'));
        assert_eq!(h.state.cursor_col, 0);
    }

    #[test]
    fn ctrl_d_u_move_half_page_by_visible_rows() {
        let mut h = Harness::new(80, 20);
        h.render();
        let vis = h.state.vis_rows;
        assert!(vis >= 2, "need at least 2 visible rows, got {vis}");
        let half = (vis / 2).max(1);
        h.press_with_mods(KeyCode::Char('d'), KeyModifiers::CONTROL);
        assert_eq!(h.state.cursor_row, half);
        h.press_with_mods(KeyCode::Char('d'), KeyModifiers::CONTROL);
        assert_eq!(h.state.cursor_row, half * 2);
        h.press_with_mods(KeyCode::Char('u'), KeyModifiers::CONTROL);
        assert_eq!(h.state.cursor_row, half);
        // 頂部夾取不 panic。
        h.press_with_mods(KeyCode::Char('u'), KeyModifiers::CONTROL);
        h.press_with_mods(KeyCode::Char('u'), KeyModifiers::CONTROL);
        assert_eq!(h.state.cursor_row, 0);
    }

    #[test]
    fn viewport_follows_cursor_and_status_shows_address() {
        let mut h = Harness::new(80, 20);
        h.render();
        assert_eq!((h.state.viewport_top, h.state.viewport_left), (0, 0));
        // 跳到底：視窗原點跟著走，狀態列位址一致。
        h.press(KeyCode::Char('G'));
        h.render();
        assert!(h.state.viewport_top > 0, "viewport must follow to bottom");
        assert_eq!(h.state.viewport_top + h.state.vis_rows, MAX_ROWS);
        let text = h.buffer_text();
        assert!(
            text.contains("C10000") || text.contains("10000"),
            "status must show bottom address, got:\n{text}"
        );
        // 回頂：視窗回到原點。
        h.press(KeyCode::Char('g'));
        h.press(KeyCode::Char('g'));
        h.render();
        assert_eq!(h.state.viewport_top, 0);
        let text2 = h.buffer_text();
        assert!(text2.contains("A1") || text2.contains("C1"));
    }

    #[test]
    fn resize_adapts_visible_range() {
        let mut h = Harness::new(80, 20);
        h.render();
        let (small_rows, small_cols) = (h.state.vis_rows, h.state.vis_cols);
        h.resize(120, 30);
        h.render();
        let (big_rows, big_cols) = (h.state.vis_rows, h.state.vis_cols);
        assert!(
            big_rows > small_rows,
            "taller terminal must show more rows: {small_rows} -> {big_rows}"
        );
        assert!(
            big_cols > small_cols,
            "wider terminal must show more cols: {small_cols} -> {big_cols}"
        );
        // 可見範圍確實跟著變：大視窗 buffer 含更多列頭。
        let text = h.buffer_text();
        assert!(text.contains("A"), "header must show col A:\n{text}");
    }

    #[test]
    fn grid_shows_headers_cursor_and_status_address() {
        let mut h = Harness::new(80, 20);
        put_text(&mut h, 1, 1, "Hello");
        h.state.cursor_row = 1;
        h.state.cursor_col = 1;
        h.render();
        let text = h.buffer_text();
        // A1 位址制欄列頭。
        assert!(text.contains('A'), "must show col header A:\n{text}");
        assert!(text.contains('B'), "must show col header B:\n{text}");
        assert!(text.contains('1'), "must show row header 1:\n{text}");
        assert!(text.contains('2'), "must show row header 2:\n{text}");
        // 格內容 + 游標位址 + 模式列。
        assert!(text.contains("Hello"), "must render cell value:\n{text}");
        assert!(text.contains("B2"), "status must show cursor B2:\n{text}");
        assert!(text.contains("[N]"), "status must show Normal:\n{text}");
        // 按鍵序列後三者一致（harness 斷言：位址、視窗偏移、狀態列）。
        h.press(KeyCode::Char('l'));
        h.render();
        assert_eq!(h.state.cursor_a1(), "C2");
        let text2 = h.buffer_text();
        assert!(text2.contains("C2"), "status must follow to C2:\n{text2}");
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
