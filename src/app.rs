//! 單一 `AppState` 主迴圈雛形：crossterm 事件 → `vim` 轉命令 → 提交接縫
//! （前快照 → 命令 → 重算 → 後快照）→ 每幀全量重繪視窗。
//!
//! 跨層只許 `app` 調度；`model` 不依賴兄弟；`commit` 只依賴 `model`；
//! `editor` 位在 `ui` 之下（`app → ui → editor`），不回頭依 `app`／`ui`。

use std::collections::HashSet;
use std::path::PathBuf;

use crossterm::event::{KeyCode, KeyModifiers};
#[cfg(test)]
use ratatui::{Terminal, backend::TestBackend};

use crate::commit::{self, Commit};
use crate::config::Config;
use crate::editor::{ApplyOutcome, ConfirmMove, Editor};
use crate::formula;
#[cfg(test)]
use crate::model::Selection;
use crate::model::{
    Address, Cell as ModelCell, Clipboard, DEFAULT_COL_WIDTH, Formula, MAX_COLS, MAX_ROWS,
    MIN_COL_WIDTH, Workbook, col_name,
};
use crate::structural::{self, Axis, StructuralChange, StructuralKind, StructuralShift};
use crate::vim::{
    CmdlineAction, GPrefixAction, Mode, NormalAction, translate_commandline, translate_g_prefix,
    translate_insert, translate_normal,
};

/// Undo 深度（沿 spec：100 步環形丟棄）。
pub const UNDO_DEPTH: usize = 100;

/// 快照：command pattern 前後快照（活頁簿 + 作用中工作表 + 游標）。
///
/// 模式、選取 anchor、內部剪貼簿、自動換行與視窗不在快照裡（ADR-0013）。
/// 未存檔變更也不是快照欄位：它由檔案內容與上次存檔比對得出。
#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    /// 活頁簿全量（稀疏，100 步內可接受）。
    pub workbook: Workbook,
    /// 作用中工作表。
    pub sheet: usize,
    /// 游標列。
    pub cursor_row: usize,
    /// 游標欄。
    pub cursor_col: usize,
}

/// Undo 條目：command pattern 前後快照 + 標籤（#19）。
#[derive(Debug, Clone)]
pub struct UndoEntry {
    /// 操作標籤（狀態列可見，如 `編輯 A1`）。
    pub label: String,
    /// 操作前快照。
    pub before: Snapshot,
    /// 操作後快照。
    pub after: Snapshot,
}

/// 日誌檔路徑：`~/.local/share/excel-rs/excel-rs.log`
///（`XDG_DATA_HOME` 有設則用之）。
pub fn log_path() -> PathBuf {
    if let Ok(xdg) = std::env::var("XDG_DATA_HOME") {
        if !xdg.trim().is_empty() {
            return PathBuf::from(xdg).join("excel-rs").join("excel-rs.log");
        }
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
    PathBuf::from(home)
        .join(".local")
        .join("share")
        .join("excel-rs")
        .join("excel-rs.log")
}

/// 附加一行日誌（最佳努力，永不 panic；供錯誤可見性）。
pub fn append_log_line(line: &str) {
    let path = log_path();
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        use std::io::Write as _;
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let _ = writeln!(f, "[{ts}] {line}");
    }
}

/// 貼上時可插入輸入緩衝的一般字元：所有控制字元（C0、C1、DEL）除外（#40、#38）；
/// Insert 的 `\t`／`\n` 在正規化時已先保留為分段鍵義。
fn is_paste_char(ch: char) -> bool {
    !ch.is_control()
}

/// 貼上文字的換行正規化與控制字元過濾（#41）：`\r\n` 與孤立 `\r` 一律視為
/// 一次換行；`\t`／`\n` 保留為分段鍵義，其餘控制字元（C0、C1、DEL）丟棄。
fn normalize_paste(text: &str) -> String {
    crate::text::normalize_line_endings(text)
        .chars()
        .filter(|ch| matches!(ch, '\t' | '\n') || is_paste_char(*ch))
        .collect()
}

/// 單一應用狀態（簿 + 選取 + 模式 + undo 棧 + 未存檔快取）。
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
    /// 全域自動換行旗標（#34 純檢視：預設關，不寫檔不入復原棧）。
    pub wrap_enabled: bool,
    /// 狀態列訊息（含 config 警告）。
    pub status_message: Option<String>,
    /// 跨幀保留的視窗（每幀由 [`crate::ui::viewport::derive`] 推導一次，ADR-0011）。
    pub viewport: crate::ui::viewport::Viewport,
    /// Undo 棧（前後快照，至多 [`UNDO_DEPTH`] 步，環形丟棄最早）。
    pub undo_stack: Vec<UndoEntry>,
    /// Redo 棧（undo 後可重做；新操作清空）。
    pub redo_stack: Vec<UndoEntry>,
    /// `g` 前綴等待（`gg` 到頂；原型已驗證做法）。
    pub pending_g: bool,
    /// `r` 前綴等待（`ri`/`ro`/`rd` 列操作，#14）。
    pub pending_r: bool,
    /// `c` 前綴等待（`ci`/`co`/`cd` 欄操作，#14）。
    pub pending_c: bool,
    /// 數字前綴待定（`1-9` 起累、後續 `0-9` 附加；裸 `0` 仍為行首，#29）。
    ///
    /// 只在 Normal/Visual 且 Vim 開啟時累積；相對移動（`hjkl` 含方向鍵）
    /// 消費一次走 N 個儲存格（Visual 下錨點不動只動格游標），絕對跳轉
    /// （`G`/`gg`）消費為 1-based 列號（無數字時維持到底與到頂）；
    /// 其餘鍵由既有 `clear_pending` 連帶丟棄（#31 詞跳再接線）。
    pub pending_count: Option<usize>,
    /// Visual 錨點（`mode == Visual` 時 `Some`，#14）。
    pub anchor: Option<(usize, usize)>,
    /// 內部剪貼簿（`y`/`d` 存，`p` 取，#14）。
    pub clipboard: Option<Clipboard>,
    /// Insert 編輯工作階段（`mode == Insert` 時 `Some`，其餘 `None`）。
    pub editor: Option<Editor>,
    /// 貼上工作階段尚有未確認內容（終端機貼上插入一般字元時設；確認、取消
    /// 或手動進入 Insert 時清。供 `Esc` 在貼上後取消，#38）。
    pub paste_unconfirmed: bool,
    /// 存檔目標（`:w` 落盤路徑；`None` 表示尚未指定）。
    pub file_path: Option<PathBuf>,
    /// 上次載入或上次 `:w` 的檔案內容（未存檔比對基準）。
    saved_content: commit::FileContent,
    /// 目前檔案內容是否與基準不同（私有快取；唯一查詢是 [`AppState::is_dirty`]）。
    unsaved: bool,
    /// 命令列 / 搜尋輸入緩衝（`mode == CommandLine|Search` 時有效）。
    pub cmd_buffer: Vec<char>,
    /// 命令列 / 搜尋文字游標（字元索引 `0..=len`）。
    pub cmd_cursor: usize,
    /// 上次搜尋字串（`n`/`N` 走訪依據，作用中工作表即時重算）。
    pub search_query: Option<String>,
    /// 按鍵綁定一覽是否可見（`?` 開關，#21 全螢幕唯讀覆蓋）。
    pub help_visible: bool,
    /// 按鍵綁定一覽捲動偏移（行數，#23 矮視窗 `j/k/↑/↓` 逐列、半頁翻頁）。
    pub help_scroll: usize,
    /// 一覽上次已知可見行數（半頁步長與夾取依據，`draw_to` 更新，#23）。
    pub help_vis_lines: usize,
    /// 開啟一覽前的模式（僅 `Normal`/`Visual`，關閉後原位返回）。
    pub help_return_mode: Mode,
    /// 開啟一覽前的游標（關閉後原位返回；一覽內不改游標）。
    pub help_return_cursor: (usize, usize),
    /// 開啟一覽前的選取錨點（`Visual` 保留，關閉後還原）。
    pub help_return_anchor: Option<(usize, usize)>,
}

impl AppState {
    /// 由設定建立（含可選警告訊息）。
    pub fn new(config: &Config, status_message: Option<String>) -> Self {
        if let Some(ref w) = status_message {
            append_log_line(&format!("WARN {w}"));
        }
        // 啟動尚無檔案載入器：基準就是這本空白活頁簿的檔案內容。
        let workbook = Workbook::new();
        let saved_content = commit::file_content(&workbook);
        Self {
            workbook,
            sheet: 0,
            cursor_row: 0,
            cursor_col: 0,
            mode: Mode::Normal,
            vim_enabled: config.vim.enabled,
            wrap_enabled: false,
            status_message,
            viewport: crate::ui::viewport::Viewport::default(),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            pending_g: false,
            pending_r: false,
            pending_c: false,
            pending_count: None,
            anchor: None,
            clipboard: None,
            editor: None,
            paste_unconfirmed: false,
            file_path: None,
            saved_content,
            unsaved: false,
            cmd_buffer: Vec::new(),
            cmd_cursor: 0,
            search_query: None,
            help_visible: false,
            help_scroll: 0,
            help_vis_lines: crate::ui::help_visible_lines(20),
            help_return_mode: Mode::Normal,
            help_return_cursor: (0, 0),
            help_return_anchor: None,
        }
    }

    /// 無警告的便捷建立（測試 harness 用）。
    #[cfg(test)]
    pub fn with_defaults() -> Self {
        Self::new(&Config::default(), None)
    }

    /// 目前檔案內容是否與上次存檔（或載入）不同。
    ///
    /// 唯一公開查詢；狀態列 `[+]` 與 `:q` 都讀這個答案。
    pub fn is_dirty(&self) -> bool {
        self.unsaved
    }

    /// 以目前活頁簿重新投影檔案內容，更新私有未存檔快取。
    fn refresh_unsaved(&mut self) {
        self.unsaved = commit::file_content(&self.workbook) != self.saved_content;
    }

    /// 列數（spec 上限）。
    pub fn row_count(&self) -> usize {
        MAX_ROWS
    }

    /// 欄數（spec 上限）。
    pub fn col_count(&self) -> usize {
        MAX_COLS
    }

    /// 游標 `A1` 字串（測試斷言用）。
    #[cfg(test)]
    pub fn cursor_a1(&self) -> String {
        Address::new(self.sheet, self.cursor_row, self.cursor_col).to_a1()
    }

    /// 格顯示文字（渲染層 `ui::cell_text` 擁有；測試斷言用）。
    #[cfg(test)]
    pub fn cell_display(&self, row: usize, col: usize) -> String {
        crate::ui::cell_text(&self.workbook.sheets[self.sheet].get(row, col))
    }

    /// 該格是否為空（`w`/`b` 詞跳的空白定義：預設空儲存格）。
    fn is_empty_cell(&self, row: usize, col: usize) -> bool {
        self.workbook.sheets[self.sheet].get(row, col) == ModelCell::default()
    }

    /// 移動游標（含夾取；視窗由下一幀推導跟隨）。
    pub fn move_cursor(&mut self, drow: isize, dcol: isize) {
        let rows = self.row_count() as isize;
        let cols = self.col_count() as isize;
        let r = (self.cursor_row as isize + drow).clamp(0, rows - 1) as usize;
        let c = (self.cursor_col as isize + dcol).clamp(0, cols - 1) as usize;
        self.cursor_row = r;
        self.cursor_col = c;
        self.clear_pending();
    }

    /// `gg` 到頂（保持欄不變）。
    pub fn go_top(&mut self) {
        self.cursor_row = 0;
        self.clear_pending();
    }

    /// `G` 到底（保持欄不變，夾取於 10,000 列邊界）。
    pub fn go_bottom(&mut self) {
        self.cursor_row = self.row_count() - 1;
        self.clear_pending();
    }

    /// `0` 行首。
    pub fn row_start(&mut self) {
        self.cursor_col = 0;
        self.clear_pending();
    }

    /// `$` 行末（末欄 256 欄邊界）。
    pub fn row_end(&mut self) {
        self.cursor_col = self.col_count() - 1;
        self.clear_pending();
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
        self.clear_pending();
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
        self.clear_pending();
    }

    /// 詞跳重複共用迴圈（`N+w`/`N+b` 同形：夾取步數、撞邊即停）。
    ///
    /// 直接迴圈單步語義，不改單步行為；步數夾於欄數上限故超大
    /// 數字亦飽和不 panic；到行首/行末即停不換列；錨點由單步
    /// 保留（Visual 下即擴展選取）。
    fn repeat_word_motion(&mut self, n: usize, forward: bool) {
        let steps = n.max(1).min(self.col_count());
        for _ in 0..steps {
            if forward {
                self.word_forward();
                if self.cursor_col + 1 >= self.col_count() {
                    break;
                }
            } else {
                self.word_backward();
                if self.cursor_col == 0 {
                    break;
                }
            }
        }
    }

    /// `N+w` 連跑 N 次下個詞首（同列撞行末即停；#31）。
    fn word_forward_repeat(&mut self, n: usize) {
        self.repeat_word_motion(n, true);
    }

    /// `N+b` 連跑 N 次上個詞首（同列撞行首即停；#31）。
    fn word_backward_repeat(&mut self, n: usize) {
        self.repeat_word_motion(n, false);
    }

    /// `Ctrl-D` 下半頁（步長為已存視窗 `lines/2` 個邏輯列，至少 1 格）。
    pub fn half_page_down(&mut self) {
        let step = (self.viewport.lines.max(1) / 2).max(1) as isize;
        let r = ((self.cursor_row as isize + step).min(self.row_count() as isize - 1)) as usize;
        self.cursor_row = r;
        self.clear_pending();
    }

    /// `Ctrl-U` 上半頁（步長同 `Ctrl-D`）。
    pub fn half_page_up(&mut self) {
        let step = (self.viewport.lines.max(1) / 2).max(1) as isize;
        let r = (self.cursor_row as isize - step).max(0) as usize;
        self.cursor_row = r;
        self.clear_pending();
    }

    /// 清所有前綴等待（`g`/`r`/`c` + 數字前綴待定，#29）。
    fn clear_pending(&mut self) {
        self.pending_g = false;
        self.pending_r = false;
        self.pending_c = false;
        self.pending_count = None;
    }

    /// 捨棄待定數字（#32：不可重複鍵只執行本鍵，不污染後續）。
    ///
    /// 只清數字待定，保留 `g`/`r`/`c` 前綴等待；與清全部的
    /// [`clear_pending`] 區分（後者亦清 `pending_g/r/c`）。
    fn discard_count(&mut self) {
        self.pending_count.take();
    }

    /// 取出重複次數（預設 1；相對移動與詞跳消費，#29/#31）。
    ///
    /// 無待定時回傳 1（裸 `hjkl`/`w`/`b`/方向鍵走一步）；有待定時
    /// 取出數字（消費一次）。絕對跳轉（`G`/`gg`）不用此函數：
    /// 無數字時須維持到底與到頂，故走 [`go_absolute`] 區分
    /// `Some`/`None`。
    fn take_repeat(&mut self) -> usize {
        self.pending_count.take().unwrap_or(1)
    }

    /// 待定數字顯示文字（狀態列 `pending_prefix` 唯一轉換點，#29）。
    fn pending_prefix_text(&self) -> Option<String> {
        self.pending_count.map(|n| n.to_string())
    }

    /// 絕對列跳轉（`G`/`gg` 共用：有數字到第 N 列 1-based，無則到邊）。
    ///
    /// `to_bottom` 為真走到底（`G` 語義），否則到頂（`gg` 語義）；
    /// 保持欄不變，Visual 下錨點不動即擴展選取。
    fn go_absolute(&mut self, to_bottom: bool) {
        match self.pending_count.take() {
            Some(n) => self.go_to_row_1based(n),
            None => {
                if to_bottom {
                    self.go_bottom();
                } else {
                    self.go_top();
                }
            }
        }
    }

    /// 相對移動重複走 N 個儲存格（數字前綴消費；越界夾取，錨點不動）。
    ///
    /// 步數先夾於列欄上限再乘方向，永不溢位不 panic；底層 `move_cursor`
    /// 夾取邊界並清待定，Visual 下錨點保留即擴展選取。
    fn move_cursor_repeat(&mut self, drow: isize, dcol: isize, n: usize) {
        let steps = n.min(self.row_count().max(self.col_count())) as isize;
        self.move_cursor(drow.saturating_mul(steps), dcol.saturating_mul(steps));
    }

    /// 以 1-based 列號跳到指定列（保持欄不變，越界夾取；#30 絕對跳轉）。
    ///
    /// 與 `go_top`/`go_bottom` 同形：只動格游標列、清待定（視窗由下一幀推導）；
    /// Visual 下錨點不動即擴展選取。
    fn go_to_row_1based(&mut self, n: usize) {
        let row = n.saturating_sub(1).min(self.row_count().saturating_sub(1));
        self.cursor_row = row;
        self.clear_pending();
    }

    /// 當前選取（Visual 有錨點，否則單格；測試斷言用）。
    #[cfg(test)]
    pub fn selection(&self) -> Selection {
        Selection {
            sheet: self.sheet,
            row: self.cursor_row,
            col: self.cursor_col,
            anchor: self.anchor,
        }
    }

    /// 正規化選取範圍 `(top, left, bottom, right)`。
    pub fn selected_bounds(&self) -> (usize, usize, usize, usize) {
        match self.anchor {
            Some((ar, ac)) => {
                let (t, b) = (ar.min(self.cursor_row), ar.max(self.cursor_row));
                let (l, r) = (ac.min(self.cursor_col), ac.max(self.cursor_col));
                (t, l, b, r)
            }
            None => (
                self.cursor_row,
                self.cursor_col,
                self.cursor_row,
                self.cursor_col,
            ),
        }
    }

    /// 進入 Visual（錨點為當前格）。
    pub fn enter_visual(&mut self) {
        self.anchor = Some((self.cursor_row, self.cursor_col));
        self.mode = Mode::Visual;
        self.clear_pending();
    }

    /// 退出 Visual 回 Normal（錨點復位，無殘留）。
    pub fn exit_visual(&mut self) {
        self.anchor = None;
        if self.mode == Mode::Visual {
            self.mode = Mode::Normal;
        }
        self.clear_pending();
    }

    /// 是否為 Visual。
    pub fn is_visual(&self) -> bool {
        self.mode == Mode::Visual && self.anchor.is_some()
    }

    /// 是否可顯示按鍵綁定一覽（僅 `Normal`/`Visual`）。
    fn can_show_help(&self) -> bool {
        matches!(self.mode, Mode::Normal | Mode::Visual)
    }

    /// 開啟按鍵綁定一覽（#21 全螢幕唯讀覆蓋）。
    ///
    /// 僅 `Normal`/`Visual` 可開（Vim 開關無關）；記住返回前模式、
    /// 游標與錨點，清空 `g`/`r`/`c` 待定前綴；不改活頁簿、工作表、
    /// 游標、錨點與未存檔旗標。#23：捲動偏移歸零由頂開始。
    pub fn open_help(&mut self) {
        if self.help_visible {
            return;
        }
        if !self.can_show_help() {
            return;
        }
        self.help_return_mode = self.mode;
        self.help_return_cursor = (self.cursor_row, self.cursor_col);
        self.help_return_anchor = self.anchor;
        self.clear_pending();
        self.help_scroll = 0;
        self.clamp_help_scroll();
        self.help_visible = true;
    }

    /// 關閉按鍵綁定一覽並回到原游標與原模式（`Esc`/`?`/`q` 共用）。
    ///
    /// 唯讀還原：游標與錨點寫回開啟前快照（期間本就不改，兜底），
    /// 清前綴殘留；不改活頁簿、工作表與未存檔旗標，永不離開主迴圈。
    pub fn close_help(&mut self) {
        if !self.help_visible {
            return;
        }
        self.help_visible = false;
        self.cursor_row = self.help_return_cursor.0;
        self.cursor_col = self.help_return_cursor.1;
        self.anchor = self.help_return_anchor;
        self.mode = self.help_return_mode;
        self.clear_pending();
    }

    /// 一覽最大捲動偏移（總行 - 可見，飽和 0，#23）。
    fn help_max_scroll(&self) -> usize {
        crate::ui::help_max_scroll(self.help_vis_lines.max(1))
    }

    /// 一覽偏移夾取於合法範圍（縮放後重夾取，永不 panic，#23）。
    fn clamp_help_scroll(&mut self) {
        let max = self.help_max_scroll();
        if self.help_scroll > max {
            self.help_scroll = max;
        }
    }

    /// 一覽逐列捲動（`delta` 正下負上，夾取不 panic；不改簿/游標/選取，#23）。
    pub fn scroll_help(&mut self, delta: isize) {
        if delta >= 0 {
            let max = self.help_max_scroll();
            self.help_scroll = (self.help_scroll.saturating_add(delta as usize)).min(max);
        } else {
            self.help_scroll = self.help_scroll.saturating_sub((-delta) as usize);
        }
    }

    /// 一覽半頁捲動（步長 `可見/2` 至少 1，`dir` 正下負上，#23）。
    pub fn scroll_help_half(&mut self, dir: isize) {
        let step = (self.help_vis_lines.max(1) / 2).max(1) as isize;
        self.scroll_help(step * dir.signum());
    }

    /// 切換 Vim 開關（`Ctrl-Alt-O` / `:set vim on|off` 共用）。
    ///
    /// 關閉時若在 Visual 則退回 Normal（無 modal 不留選取）。
    pub fn toggle_vim(&mut self) {
        self.set_vim(!self.vim_enabled);
    }

    /// 設定 Vim 開關（冪等；狀態列明示開/關）。
    pub fn set_vim(&mut self, enabled: bool) {
        self.vim_enabled = enabled;
        if !enabled && self.mode == Mode::Visual {
            self.exit_visual();
        } else {
            self.clear_pending();
        }
        self.set_status(
            if enabled {
                "Vim 已開啟"
            } else {
                "Vim 已關閉"
            }
            .to_string(),
        );
    }

    /// 切換全域自動換行（`W`，#34 骨架：只翻旗標加狀態列訊息）。
    ///
    /// 不動活頁簿、工作表、格游標、選取錨點與未存檔旗標，不入復原棧；
    /// 清空 `g/r/c` 與數字待定（渲染仍走溢出顯示，本張只以狀態列驗證）。
    pub fn toggle_wrap(&mut self) {
        self.wrap_enabled = !self.wrap_enabled;
        self.clear_pending();
        self.set_status(
            if self.wrap_enabled {
                "自動換行已開啟"
            } else {
                "自動換行已關閉"
            }
            .to_string(),
        );
    }

    /// `y` 複製：範圍（Visual）或單格（Normal）進內部剪貼簿，後復位為 Normal。
    pub fn yank(&mut self) {
        let (t, l, b, r) = self.selected_bounds();
        let clip = self.workbook.sheets[self.sheet].copy_range(t, l, b, r);
        let (rows, cols) = (clip.rows, clip.cols);
        self.clipboard = Some(clip);
        self.set_status(format!("已複製 {rows}x{cols}"));
        // 複製後復位（錨點/模式無殘留，游標停留作用格）。
        self.exit_visual();
        self.mode = Mode::Normal;
    }

    /// `d` 剪下：複製後清空來源，後復位。
    pub fn cut(&mut self) -> Commit {
        let (t, l, b, r) = self.selected_bounds();
        let (rows, cols) = (b - t + 1, r - l + 1);
        let sheet = self.sheet;
        self.commit(format!("剪下 {rows}x{cols}"), move |state| {
            let clip = state.workbook.sheets[sheet].copy_range(t, l, b, r);
            state.clipboard = Some(clip);
            state.workbook.sheets[sheet].clear_range(t, l, b, r);
            state.set_status(format!("已剪下 {rows}x{cols}"));
            state.exit_visual();
            state.mode = Mode::Normal;
            Ok(())
        })
    }

    /// `p` 貼上：剪貼簿左上對齊游標；公式先以文法位移（`$` 不動、越界裸
    /// `#REF!`），語法外者原文保留並計入 skipped 警示；空剪貼簿則提示。
    pub fn paste(&mut self) -> Commit {
        let clip = match &self.clipboard {
            Some(c) if !c.is_empty() => c.clone(),
            _ => {
                self.report_error("剪貼簿為空".to_string());
                self.exit_visual();
                self.mode = Mode::Normal;
                return Commit::default();
            }
        };
        let (dr, dc) = (self.cursor_row, self.cursor_col);
        // 預先算標籤：貼上格數即實際落格數（超界格由 model 跳過）。
        let rows = clip.rows.min(MAX_ROWS.saturating_sub(dr));
        let cols = clip.cols.min(MAX_COLS.saturating_sub(dc));
        let label = format!("貼上 {} 格", rows * cols);
        let sheet = self.sheet;
        self.commit(label, move |state| {
            let drow = dr as isize - clip.src_row as isize;
            let dcol = dc as isize - clip.src_col as isize;
            // model 只落格：公式位移在 app 以同一套文法做，語法外者原樣並計數。
            let mut clip = clip;
            let mut skipped = 0usize;
            for row in &mut clip.cells {
                for cell in row {
                    let Some(cell_formula) = &mut cell.formula else {
                        continue;
                    };
                    // 文法無法解析者保留原文（不局部改寫），與結構調整同一套判定。
                    let Some(shifted) = formula::shift_refs(cell_formula.as_str(), drow, dcol)
                    else {
                        skipped += 1;
                        continue;
                    };
                    *cell_formula = Formula::new(shifted);
                }
            }
            let outcome = match state.workbook.sheets[sheet].paste_clipboard(dr, dc, &clip) {
                Ok(pasted) => {
                    state.set_skipped_status(&format!("已貼上 {} 格", pasted.len()), skipped);
                    Ok(())
                }
                Err(e) => Err(e.to_string()),
            };
            state.exit_visual();
            state.mode = Mode::Normal;
            outcome
        })
    }

    /// 依接縫回傳的位移映射格游標與錨點（`unwrap_or` 原值後夾取 grid）。
    fn apply_shift(&mut self, shift: &StructuralShift) {
        self.cursor_row = shift
            .map_row(self.cursor_row)
            .unwrap_or(self.cursor_row)
            .min(MAX_ROWS - 1);
        self.cursor_col = shift
            .map_col(self.cursor_col)
            .unwrap_or(self.cursor_col)
            .min(MAX_COLS - 1);
        if let Some((row, col)) = self.anchor {
            self.anchor = Some((
                shift.map_row(row).unwrap_or(row).min(MAX_ROWS - 1),
                shift.map_col(col).unwrap_or(col).min(MAX_COLS - 1),
            ));
        }
    }

    /// Visual／前綴收尾共用路徑：Visual 退出，否則清待定；一律回 Normal。
    fn leave_visual_and_clear_pending(&mut self) {
        if self.mode == Mode::Visual {
            self.exit_visual();
        } else {
            self.clear_pending();
        }
        self.mode = Mode::Normal;
    }

    /// 四個列／欄命令的共同路徑：提交接縫、游標／錨點、狀態與 Visual 收尾。
    fn apply_structural(&mut self, change: StructuralChange, label: &str, status: &str) -> Commit {
        self.commit(label, move |state| {
            let outcome = match structural::apply(&mut state.workbook, change) {
                Ok(shift) => {
                    state.apply_shift(&shift);
                    state.set_skipped_status(status, shift.skipped);
                    Ok(())
                }
                Err(e) => Err(e.to_string()),
            };
            // 結構操作後復位 Visual（無殘留），留 Normal（成敗皆同）。
            state.leave_visual_and_clear_pending();
            outcome
        })
    }

    /// 在 `at` 列前插入一列。
    pub fn insert_row_at(&mut self, at: usize) -> Commit {
        self.apply_structural(
            StructuralChange {
                sheet: self.sheet,
                axis: Axis::Row,
                at,
                kind: StructuralKind::Insert,
            },
            "插入一列",
            "已插入一列",
        )
    }

    /// 刪除 `at` 列（游標若在刪除列留在原位）。
    pub fn delete_row_at(&mut self, at: usize) -> Commit {
        self.apply_structural(
            StructuralChange {
                sheet: self.sheet,
                axis: Axis::Row,
                at,
                kind: StructuralKind::Delete,
            },
            "刪除一列",
            "已刪除一列",
        )
    }

    /// 在 `at` 欄前插入一欄。
    pub fn insert_col_at(&mut self, at: usize) -> Commit {
        self.apply_structural(
            StructuralChange {
                sheet: self.sheet,
                axis: Axis::Col,
                at,
                kind: StructuralKind::Insert,
            },
            "插入一欄",
            "已插入一欄",
        )
    }

    /// 刪除 `at` 欄（游標若在刪除欄留在原位）。
    pub fn delete_col_at(&mut self, at: usize) -> Commit {
        self.apply_structural(
            StructuralChange {
                sheet: self.sheet,
                axis: Axis::Col,
                at,
                kind: StructuralKind::Delete,
            },
            "刪除一欄",
            "已刪除一欄",
        )
    }

    /// 加寬游標欄。
    pub fn widen_col(&mut self) -> Commit {
        let c = self.cursor_col;
        let width = self.workbook.sheets[self.sheet]
            .adjusted_col_width(c, 1)
            .unwrap_or_else(|_| self.workbook.sheets[self.sheet].col_width(c));
        self.adjust_col_width(c, 1, width)
    }

    /// 收窄游標欄。
    pub fn narrow_col(&mut self) -> Commit {
        let c = self.cursor_col;
        let width = self.workbook.sheets[self.sheet]
            .adjusted_col_width(c, -1)
            .unwrap_or_else(|_| self.workbook.sheets[self.sheet].col_width(c));
        self.adjust_col_width(c, -1, width)
    }

    /// 欄寬命令共同路徑：提交接縫內調整，標籤為調整後的寬度。
    fn adjust_col_width(&mut self, col: usize, delta: isize, width: u16) -> Commit {
        let sheet = self.sheet;
        self.commit(format!("欄寬 {width}"), move |state| {
            let outcome = match state.workbook.sheets[sheet].adjust_col_width(col, delta) {
                Ok(w) => {
                    state.set_status(format!("欄寬 {w}"));
                    Ok(())
                }
                Err(e) => Err(e.to_string()),
            };
            state.leave_visual_and_clear_pending();
            outcome
        })
    }

    /// `g=` 依整欄顯示文字自動適寬（#44、#45）。
    ///
    /// Normal 作用於游標欄；Visual 作用於正規化選取涵蓋的每一欄，列選取
    /// 不限制量測範圍。量測使用 `ui::cell_text` + `ui::autofit_width`（公式
    /// 取結果、CJK 佔 2 欄、格內換行取最長硬行），空欄回預設寬、其餘為
    /// `max(最長顯示寬, MIN_COL_WIDTH)`。所有實際變更合併為一筆 undo，無變更不入棧。
    /// 游標、檔案內容與換行旗標皆不動，且一律退出 Visual／清除前綴。
    fn autofit_cols(&mut self) -> Commit {
        let targets: Vec<usize> = if self.is_visual() {
            let (_, left, _, right) = self.selected_bounds();
            (left..=right).collect()
        } else {
            vec![self.cursor_col]
        };
        let mut changed: Vec<(usize, u16)> = Vec::new();
        for col in targets {
            let max_display_width = self.workbook.sheets[self.sheet]
                .iter_cells()
                .filter(|((_, c), _)| *c == col)
                .map(|(_, cell)| crate::ui::autofit_width(&crate::ui::cell_text(cell)))
                .max()
                .unwrap_or(0);
            let target_width = if max_display_width == 0 {
                DEFAULT_COL_WIDTH
            } else {
                u16::try_from(max_display_width)
                    .unwrap_or(u16::MAX)
                    .max(MIN_COL_WIDTH)
            };
            if self.workbook.sheets[self.sheet].col_width(col) == target_width {
                continue;
            }
            changed.push((col, target_width));
        }
        let label = match changed.as_slice() {
            [] => "自動適寬".to_string(),
            [(col, width)] => format!("自動適寬 {} → {width}", col_name(*col)),
            many => format!("自動適寬 {} 欄", many.len()),
        };
        let status = label.clone();
        let sheet = self.sheet;
        self.commit(label, move |state| {
            let outcome = if changed.is_empty() {
                state.set_status("欄寬未變".to_string());
                Ok(())
            } else {
                let mut outcome = Ok(());
                for (col, width) in changed {
                    if let Err(e) = state.workbook.sheets[sheet].set_col_width(col, width) {
                        outcome = Err(e.to_string());
                        break;
                    }
                }
                if outcome.is_ok() {
                    state.set_status(status);
                }
                outcome
            };
            state.exit_visual();
            outcome
        })
    }

    /// 加高游標列。
    pub fn taller_row(&mut self) -> Commit {
        let r = self.cursor_row;
        let height = self.workbook.sheets[self.sheet]
            .adjusted_row_height(r, 1)
            .unwrap_or_else(|_| self.workbook.sheets[self.sheet].row_height(r));
        self.adjust_row_height(r, 1, height)
    }

    /// 降低游標列。
    pub fn shorter_row(&mut self) -> Commit {
        let r = self.cursor_row;
        let height = self.workbook.sheets[self.sheet]
            .adjusted_row_height(r, -1)
            .unwrap_or_else(|_| self.workbook.sheets[self.sheet].row_height(r));
        self.adjust_row_height(r, -1, height)
    }

    /// 列高命令共同路徑：提交接縫內調整，標籤為調整後的高度。
    fn adjust_row_height(&mut self, row: usize, delta: isize, height: u16) -> Commit {
        let sheet = self.sheet;
        self.commit(format!("列高 {height}"), move |state| {
            let outcome = match state.workbook.sheets[sheet].adjust_row_height(row, delta) {
                Ok(h) => {
                    let status = state.row_height_status(h);
                    state.set_status(status);
                    Ok(())
                }
                Err(e) => Err(e.to_string()),
            };
            state.leave_visual_and_clear_pending();
            outcome
        })
    }

    /// 列高狀態：內容驅動顯示列高時揭露雙值（`列高 N（顯示 M）`）。
    ///
    /// W 開啟或列含格內換行（含編輯緩衝）一律雙值；其餘單值。
    fn row_height_status(&self, stored: u16) -> String {
        if let Some(display) = self.display_height_for_row(self.cursor_row) {
            return format!("列高 {stored}（顯示 {display}）");
        }
        format!("列高 {stored}")
    }

    /// 編輯器對游標列的量測輸入（欄＋完整硬行，ADR-0014）。
    ///
    /// 只對游標列有意義：`viewport::derive` 也只把這份結果套在該列上。
    fn edit_row(&self) -> Option<crate::editor::EditRow> {
        self.editor
            .as_ref()
            .map(|editor| editor.edit_row(self.cursor_col))
    }

    /// 內容驅動的單列顯示列高（狀態列查詢）；非內容驅動回 `None`。
    ///
    /// 以已存視窗的 `left/cols/lines` 與剛寫入的存量列高查詢，沿用上一幀預算
    /// （按鍵後、畫幀前不重新推導）。
    fn display_height_for_row(&self, row: usize) -> Option<usize> {
        let si = self.sheet.min(self.workbook.sheets.len().saturating_sub(1));
        let sheet = self.workbook.sheets.get(si)?;
        // 只有編輯列以編輯器的量測輸入取代模型內容（ADR-0014）。
        let edit_row = if row == self.cursor_row {
            self.edit_row()
        } else {
            None
        };
        crate::ui::viewport::row_display_height(
            sheet,
            row,
            self.viewport.left,
            self.viewport.cols.max(1),
            self.wrap_enabled,
            self.viewport.lines.max(1),
            edit_row.as_ref(),
        )
    }

    /// 提交接縫：所有會進復原棧的命令唯一入口。
    ///
    /// 前快照 → 命令閉包 → 由前後快照差分陳舊集 → 重算一次 → 後快照 →
    /// 差分與游標有變才推歷史 → 更新未存檔快取。空差分（欄寬／列高或真
    /// no-op）不重算；重算後仍以完整快照（活頁簿、工作表、游標）決定是否
    /// 入棧。閉包回傳 `Err` 時還原前快照並在狀態列報錯，回傳空 [`Commit`]：
    /// 命令失敗不得留下部分改動（ADR-0013）。
    fn commit<F>(&mut self, label: impl Into<String>, command: F) -> Commit
    where
        F: FnOnce(&mut AppState) -> Result<(), String>,
    {
        let before = self.snapshot();
        if let Err(error) = command(self) {
            self.restore_workbook_and_cursor(&before);
            self.report_error(error);
            return Commit::default();
        }
        let stale = commit::stale_diff(&before.workbook, &self.workbook);
        if stale.is_empty() {
            // 空差分且有原始差異＝只差欄寬／列高：檔案內容不含檢視狀態，
            // 所以不重算也不影響未存檔；版面仍可復原。
            if self.workbook != before.workbook {
                self.refresh_unsaved();
                let pushed = self.push_history(label, before);
                return Commit {
                    evaluated: 0,
                    circ: 0,
                    pushed,
                };
            }
            // 活頁簿完全相同＝不是一次變更。結構命令在空白表仍會依位移搬
            // 游標；還原它，游標移動本身不得推歷史。
            self.restore_sheet_and_cursor(&before);
            return Commit::default();
        }
        let mut seed: HashSet<Address> = stale.seed(&self.workbook).into_iter().collect();
        let stats = crate::formula::recalc(&mut self.workbook, &mut seed);
        self.refresh_unsaved();
        let pushed = self.push_history(label, before);
        Commit {
            evaluated: stats.evaluated,
            circ: stats.circ,
            pushed,
        }
    }

    /// 目前狀態快照（command pattern 前快照）。
    fn snapshot(&self) -> Snapshot {
        Snapshot {
            workbook: self.workbook.clone(),
            sheet: self.sheet,
            cursor_row: self.cursor_row,
            cursor_col: self.cursor_col,
        }
    }

    /// 由快照還原（undo/redo 共用；退 Visual；視窗由下一幀推導跟隨）。
    fn restore(&mut self, snap: &Snapshot) {
        self.restore_workbook_and_cursor(snap);
        if self.mode == Mode::Visual {
            self.exit_visual();
        } else {
            self.clear_pending();
        }
        self.mode = Mode::Normal;
    }

    /// 只還原作用中工作表與游標（活頁簿已回到命令前時的 no-op 收尾）。
    fn restore_sheet_and_cursor(&mut self, snap: &Snapshot) {
        self.sheet = snap.sheet;
        self.cursor_row = snap.cursor_row;
        self.cursor_col = snap.cursor_col;
    }

    /// 還原活頁簿／工作表／游標（undo／redo 與命令失敗共用；模式與前綴由
    /// 呼叫端收尾）。
    fn restore_workbook_and_cursor(&mut self, snap: &Snapshot) {
        self.workbook = snap.workbook.clone();
        self.sheet = snap.sheet;
        self.cursor_row = snap.cursor_row;
        self.cursor_col = snap.cursor_col;
        // 存檔基準可能在條目記錄後才移動，還原後要重新比對。
        self.refresh_unsaved();
        self.ensure_sheet_valid();
    }

    /// 推入一筆歷史（取操作後快照為 `after`；清空 redo；100 步環形丟棄最早）。
    ///
    /// 只有整個快照（活頁簿、工作表、游標）都相同才不入棧：差分與游標皆
    /// 沒變才不是一次變更（ADR-0013）。回傳是否真的入棧。
    fn push_history(&mut self, label: impl Into<String>, before: Snapshot) -> bool {
        let after = self.snapshot();
        if before == after {
            return false;
        }
        let entry = UndoEntry {
            label: label.into(),
            before,
            after,
        };
        self.undo_stack.push(entry);
        if self.undo_stack.len() > UNDO_DEPTH {
            self.undo_stack.remove(0);
        }
        self.redo_stack.clear();
        true
    }

    /// 使用者可見錯誤一律狀態列一行 + 寫 log 檔（#19）。
    fn report_error(&mut self, msg: String) {
        self.status_message = Some(msg.clone());
        append_log_line(&format!("ERROR {msg}"));
    }

    /// 一般狀態（成功/提示，不寫 log）。
    fn set_status(&mut self, msg: String) {
        self.status_message = Some(msg);
    }

    /// 成功狀態共用路徑：結構調整、貼上與工作表改名都走這裡；`skipped > 0`
    /// 時在狀態列加尾註並寫 log。
    fn set_skipped_status(&mut self, base: &str, skipped: usize) {
        if skipped == 0 {
            self.set_status(base.to_string());
            return;
        }
        self.set_status(format!("{base}（{skipped} 條公式無法解析，未改寫）"));
        append_log_line(&format!("WARN {base}：{skipped} 條公式無法解析，原文保留"));
    }

    /// 復原一步（`u`；空棧則報錯可見）。
    pub fn undo(&mut self) {
        let entry = match self.undo_stack.pop() {
            Some(e) => e,
            None => {
                self.report_error("無可復原".to_string());
                if self.mode == Mode::Visual {
                    self.exit_visual();
                } else {
                    self.clear_pending();
                }
                self.mode = Mode::Normal;
                return;
            }
        };
        let label = entry.label.clone();
        self.restore(&entry.before);
        self.redo_stack.push(entry);
        self.set_status(format!("已復原 {label}"));
    }

    /// 重做一步（`Ctrl-R`；空棧則報錯可見）。
    pub fn redo(&mut self) {
        let entry = match self.redo_stack.pop() {
            Some(e) => e,
            None => {
                self.report_error("無可重做".to_string());
                if self.mode == Mode::Visual {
                    self.exit_visual();
                } else {
                    self.clear_pending();
                }
                self.mode = Mode::Normal;
                return;
            }
        };
        let label = entry.label.clone();
        self.restore(&entry.after);
        self.undo_stack.push(entry);
        if self.undo_stack.len() > UNDO_DEPTH {
            self.undo_stack.remove(0);
        }
        self.set_status(format!("已重做 {label}"));
    }

    /// 保證作用中工作表索引有效（刪表後夾取，空簿兜底 0）。
    fn ensure_sheet_valid(&mut self) {
        let n = self.workbook.sheet_count();
        if n == 0 {
            self.sheet = 0;
            return;
        }
        if self.sheet >= n {
            self.sheet = n - 1;
        }
    }

    /// 切到指定工作表（越界則狀態列報錯不切）。
    pub fn switch_to_sheet(&mut self, index: usize) {
        let n = self.workbook.sheet_count();
        if index >= n {
            self.report_error(format!("工作表 {index} 不存在"));
            self.clear_pending();
            return;
        }
        self.sheet = index;
        if self.mode == Mode::Visual {
            self.exit_visual();
        } else {
            self.clear_pending();
        }
        self.mode = Mode::Normal;
        let name = self.workbook.sheets[self.sheet].name.clone();
        self.set_status(format!("工作表 {name}"));
    }

    /// `gt` 下一張工作表（含環繞）。
    pub fn next_sheet(&mut self) {
        let n = self.workbook.sheet_count();
        if n == 0 {
            self.clear_pending();
            return;
        }
        let next = (self.sheet + 1) % n;
        self.switch_to_sheet(next);
    }

    /// `gT` 上一張工作表（含環繞）。
    pub fn prev_sheet(&mut self) {
        let n = self.workbook.sheet_count();
        if n == 0 {
            self.clear_pending();
            return;
        }
        let prev = (self.sheet + n - 1) % n;
        self.switch_to_sheet(prev);
    }

    /// 新增工作表並切過去（名須合法唯一；超限/違規則狀態列報錯）。
    /// 尚未接上命令列，現由測試覆蓋。
    #[allow(dead_code)]
    pub fn add_sheet(&mut self, name: impl Into<String>) -> Commit {
        let name_str = name.into();
        let status = format!("工作表 {name_str}");
        self.commit(format!("新增工作表 {name_str}"), move |state| {
            let idx = match state.workbook.add_sheet(name_str) {
                Ok(idx) => idx,
                Err(e) => {
                    state.clear_pending();
                    return Err(e.to_string());
                }
            };
            state.sheet = idx;
            state.leave_visual_and_clear_pending();
            state.set_status(status);
            Ok(())
        })
    }

    /// 工作表改名（接縫改寫全簿前綴；違規則報錯）。
    /// 尚未接上命令列，現由測試覆蓋。
    #[allow(dead_code)]
    pub fn rename_sheet(&mut self, index: usize, new_name: impl Into<String>) -> Commit {
        let new_str = new_name.into();
        let status = format!("工作表 {new_str}");
        self.commit(format!("改名工作表 {new_str}"), move |state| {
            let outcome = match structural::rename_sheet(&mut state.workbook, index, new_str) {
                Ok(outcome) => outcome,
                Err(e) => {
                    state.clear_pending();
                    return Err(e.to_string());
                }
            };
            state.set_skipped_status(&status, outcome.skipped);
            state.clear_pending();
            Ok(())
        })
    }

    /// 刪除工作表（末表拒絕；殘留參照重算轉 `#REF!`）。
    /// 尚未接上命令列，現由測試覆蓋。
    #[allow(dead_code)]
    pub fn delete_sheet(&mut self, index: usize) -> Commit {
        self.commit(format!("刪除工作表 {index}"), move |state| {
            if let Err(e) = state.workbook.remove_sheet(index) {
                state.clear_pending();
                return Err(e.to_string());
            }
            if state.sheet == index {
                // 刪作用中：停在同索引（已滑入下一表）或末表。
                if state.sheet >= state.workbook.sheet_count() {
                    state.sheet = state.workbook.sheet_count().saturating_sub(1);
                }
            } else if state.sheet > index {
                state.sheet -= 1;
            }
            state.ensure_sheet_valid();
            state.leave_visual_and_clear_pending();
            let name = state
                .workbook
                .sheets
                .get(state.sheet)
                .map(|s| s.name.clone())
                .unwrap_or_default();
            state.set_status(format!("工作表 {name}"));
            Ok(())
        })
    }

    /// 工作表重排（`from` 移到 `to`；作用中工作表跟著移到新索引）。
    /// 尚未接上命令列，現由測試覆蓋。
    #[allow(dead_code)]
    pub fn move_sheet(&mut self, from: usize, to: usize) -> Commit {
        self.commit(format!("移動工作表 {from}->{to}"), move |state| {
            if let Err(e) = state.workbook.move_sheet(from, to) {
                state.clear_pending();
                return Err(e.to_string());
            }
            if from != to {
                if state.sheet == from {
                    state.sheet = to;
                } else if from < to && state.sheet > from && state.sheet <= to {
                    state.sheet -= 1;
                } else if from > to && state.sheet >= to && state.sheet < from {
                    state.sheet += 1;
                }
            }
            state.ensure_sheet_valid();
            state.set_status(format!("工作表 {from}->{to}"));
            state.clear_pending();
            Ok(())
        })
    }

    /// 進入 Insert 的共同收尾：設模式、清待定前綴（目標欄由編輯器建立時清除）。
    fn start_insert(&mut self) {
        self.mode = Mode::Insert;
        self.clear_pending();
    }

    /// 進入 Insert：取當前格可編輯文字為緩衝；`at_end` 決定文首/文尾。
    pub fn enter_insert(&mut self, at_end: bool) {
        let text = self.workbook.sheets[self.sheet]
            .get(self.cursor_row, self.cursor_col)
            .editable_text();
        self.editor = Some(Editor::begin(&text, at_end));
        self.paste_unconfirmed = false;
        self.start_insert();
    }

    /// 確認編輯：提交接縫內落格（陳舊由接縫差分得出），回 Normal 並依參數移格。
    ///
    /// 內容真變才經提交入 undo 棧（空格確認與同公式原文確認等 no-op 不擋
    /// `:q`；輸入中途不入棧，#19）；公式求值為錯誤值則狀態列報錯 + 寫 log。
    pub fn confirm_edit(&mut self, drow: isize, dcol: isize) -> Commit {
        self.paste_unconfirmed = false;
        // Insert ⇔ `Some`（ADR-0014）；防禦 fallback 只為讓主迴圈不 panic。
        debug_assert!(self.editor.is_some(), "Insert 模式必擁有編輯器（ADR-0014）");
        let text = self.editor.as_ref().map(Editor::text).unwrap_or_default();
        let cell = ModelCell::from_input(&text);
        let old = self.workbook.sheets[self.sheet].get(self.cursor_row, self.cursor_col);
        let changed = old != cell;
        // 同公式原文＝no-op：接縫保證快取值已是最新，重輸同式不可能改變檔案
        // 內容，因此不重算、不入棧、不標未存檔（ADR-0013）。
        let same_formula = old.formula.is_some() && old.formula == cell.formula;
        // no-op 不入棧（仍需清緩衝回 Normal，游標可按鍵移動）。
        if !changed || same_formula {
            self.mode = Mode::Normal;
            self.editor = None;
            if drow != 0 || dcol != 0 {
                self.move_cursor(drow, dcol);
            } else {
                self.clear_pending();
            }
            return Commit::default();
        }
        let addr = Address::new(self.sheet, self.cursor_row, self.cursor_col);
        let a1 = addr.to_a1();
        let sheet = self.sheet;
        let row = self.cursor_row;
        let col = self.cursor_col;
        let committed = self.commit(format!("編輯 {a1}"), |state| {
            state.workbook.sheets[sheet]
                .set(row, col, cell)
                .map_err(|e| e.to_string())?;
            // 先落格、成功才丟棄（失敗時編輯器與 Insert 原狀保留）。
            state.mode = Mode::Normal;
            state.editor = None;
            if drow != 0 || dcol != 0 {
                state.move_cursor(drow, dcol);
            } else {
                state.clear_pending();
            }
            Ok(())
        });
        // 壞公式可見性：錯誤值一律狀態列一行 + log 檔（重算已由接縫完成）。
        let cur = self.workbook.sheets[addr.sheet].get(addr.row, addr.col);
        if let crate::model::Value::Error(e) = &cur.value {
            self.report_error(format!("公式錯誤 {e}"));
        }
        committed
    }

    /// 取消編輯：丟棄緩衝、原文保留（模型未動）、回 Normal 停留。
    pub fn cancel_edit(&mut self) {
        self.paste_unconfirmed = false;
        self.mode = Mode::Normal;
        self.editor = None;
        self.clear_pending();
    }

    /// Insert 單鍵（永不離開主迴圈；`Ctrl-C` 為取消非離開）。
    fn handle_insert_key(&mut self, code: KeyCode, mods: KeyModifiers) {
        // 貼上工作階段：未確認前裸 `Esc` 取消（#38／US4、US21）；一般 Insert
        // 的 `Esc` 仍走既有按鍵表的確認停留。
        if code == KeyCode::Esc && mods.is_empty() && self.paste_unconfirmed {
            self.cancel_edit();
            return;
        }
        let Some(action) = translate_insert(code, mods) else {
            return;
        };
        // Insert ⇔ `Some`（ADR-0014）；防禦 fallback 只為讓主迴圈不 panic。
        debug_assert!(self.editor.is_some(), "Insert 模式必擁有編輯器（ADR-0014）");
        let Some(editor) = self.editor.as_mut() else {
            return;
        };
        match editor.apply(action) {
            ApplyOutcome::Edited => {}
            ApplyOutcome::Rejected(reason) => self.set_status(reason.message().to_string()),
            ApplyOutcome::Confirm(mv) => {
                let (drow, dcol) = match mv {
                    ConfirmMove::Stay => (0, 0),
                    ConfirmMove::Down => (1, 0),
                    ConfirmMove::Right => (0, 1),
                };
                self.confirm_edit(drow, dcol);
            }
            ApplyOutcome::Cancel => self.cancel_edit(),
        }
    }

    /// 進入命令列 / 搜尋輸入（Visual 先退選取；緩衝清空）。
    fn enter_cmd_input(&mut self, mode: Mode) {
        debug_assert!(mode.is_cmd_input());
        if self.mode == Mode::Visual {
            self.exit_visual();
        } else {
            self.clear_pending();
        }
        self.mode = mode;
        self.cmd_buffer.clear();
        self.cmd_cursor = 0;
    }

    /// 進入搜尋輸入（`/`）。
    pub fn enter_search(&mut self) {
        self.enter_cmd_input(Mode::Search);
    }

    /// 當前工作表的值命中（列主序；空查詢回空）。
    fn search_matches(&self, query: &str) -> Vec<(usize, usize)> {
        let mut out = Vec::new();
        if query.is_empty() {
            return out;
        }
        let ws = match self.workbook.sheets.get(self.sheet) {
            Some(ws) => ws,
            None => return out,
        };
        for ((row, col), cell) in ws.iter_cells() {
            if crate::ui::cell_text(cell).contains(query) {
                out.push((row, col));
            }
        }
        out.sort();
        out
    }

    /// 執行搜尋（`Enter`）：首命中跳轉（含游標後繞回），無命中提示不跳。
    fn run_search(&mut self, query: &str) -> bool {
        let q = query.to_string();
        self.cmd_buffer.clear();
        self.cmd_cursor = 0;
        self.mode = Mode::Normal;
        self.clear_pending();
        if q.is_empty() {
            return false;
        }
        let hits = self.search_matches(&q);
        if hits.is_empty() {
            self.search_query = Some(q.clone());
            self.set_status(format!("無命中：{q}"));
            return false;
        }
        let (cr, cc) = (self.cursor_row, self.cursor_col);
        let pos = hits
            .iter()
            .position(|(r, c)| (*r, *c) >= (cr, cc))
            .unwrap_or(0);
        let (nr, nc) = hits[pos];
        self.cursor_row = nr;
        self.cursor_col = nc;
        self.search_query = Some(q.clone());
        self.set_status(format!("搜尋「{q}」 {}/{}", pos + 1, hits.len()));
        false
    }

    /// `n`/`N` 走訪（`dir = +1/-1`，含繞回；游標不在命中上則就近接續）。
    pub fn search_step(&mut self, dir: isize) {
        if self.mode == Mode::Visual {
            self.exit_visual();
        } else {
            self.clear_pending();
        }
        let q = match &self.search_query {
            Some(q) => q.clone(),
            None => {
                self.set_status("無搜尋，先用 / 搜尋".to_string());
                return;
            }
        };
        let hits = self.search_matches(&q);
        if hits.is_empty() {
            self.set_status(format!("無命中：{q}"));
            return;
        }
        let len = hits.len();
        let next = match hits
            .iter()
            .position(|(r, c)| (*r, *c) == (self.cursor_row, self.cursor_col))
        {
            Some(i) => (i as isize + dir).rem_euclid(len as isize) as usize,
            None => {
                if dir >= 0 {
                    hits.iter()
                        .position(|(r, c)| (*r, *c) > (self.cursor_row, self.cursor_col))
                        .unwrap_or(0)
                } else {
                    hits.iter()
                        .rposition(|(r, c)| (*r, *c) < (self.cursor_row, self.cursor_col))
                        .unwrap_or(len - 1)
                }
            }
        };
        let (nr, nc) = hits[next];
        self.cursor_row = nr;
        self.cursor_col = nc;
        self.set_status(format!("搜尋「{q}」 {}/{}", next + 1, len));
    }

    /// 進入命令列（`:`）。
    pub fn enter_command(&mut self) {
        self.enter_cmd_input(Mode::CommandLine);
    }

    /// 命令列 / 搜尋輸入緩衝文字（測試斷言用）。
    #[cfg(test)]
    pub fn cmd_text(&self) -> String {
        self.cmd_buffer.iter().collect()
    }

    /// 取消命令列 / 搜尋輸入（緩衝丟棄，回 Normal 停留）。
    fn cancel_cmdline(&mut self) {
        self.cmd_buffer.clear();
        self.cmd_cursor = 0;
        self.mode = Mode::Normal;
        self.clear_pending();
    }

    /// 存檔到 `file_path`（`:w` 真存檔；成功後更新未存檔基準）。
    pub fn save(&mut self) -> Result<(), String> {
        let path = self
            .file_path
            .clone()
            .ok_or_else(|| "未指定檔名，用 :w <路徑> 存檔".to_string())?;
        crate::io::save_workbook_and_clear_autosave(&self.workbook, &path)
            .map_err(|e| e.to_string())?;
        // 先寫檔成功，才把基準換成目前檔案內容；失敗保留舊基準與髒狀態。
        self.saved_content = commit::file_content(&self.workbook);
        self.refresh_unsaved();
        self.set_status(format!("已存檔 {}", path.display()));
        Ok(())
    }

    /// `:set` 子命令（MVP 只認 `vim on|off`，空白寬容）。
    fn exec_set(&mut self, rest: &str) {
        match rest.split_whitespace().collect::<Vec<_>>().as_slice() {
            ["vim", "on"] => self.set_vim(true),
            ["vim", "off"] => self.set_vim(false),
            _ => {
                self.report_error("用法：:set vim on|off".to_string());
            }
        }
    }

    /// 執行命令列（回傳是否離開主迴圈；執行前一律回 Normal 清緩衝）。
    fn exec_command(&mut self, raw: &str) -> bool {
        let cmd = raw.trim().to_string();
        self.cmd_buffer.clear();
        self.cmd_cursor = 0;
        self.mode = Mode::Normal;
        self.clear_pending();
        if cmd.is_empty() {
            return false;
        }
        let (head, rest) = match cmd.split_once(char::is_whitespace) {
            Some((h, r)) => (h.to_string(), r.trim().to_string()),
            None => (cmd.clone(), String::new()),
        };
        match head.as_str() {
            "w" => {
                if !rest.is_empty() {
                    self.file_path = Some(PathBuf::from(&rest));
                }
                match self.save() {
                    Ok(()) => false,
                    Err(e) => {
                        self.report_error(e);
                        false
                    }
                }
            }
            "q" => {
                if self.is_dirty() {
                    self.report_error("未存檔變更，先 :w 存檔或 :wq 存檔離開".to_string());
                    false
                } else {
                    true
                }
            }
            "q!" => true,
            "wq" => {
                if !rest.is_empty() {
                    self.file_path = Some(PathBuf::from(&rest));
                }
                match self.save() {
                    Ok(()) => true,
                    Err(e) => {
                        self.report_error(e);
                        false
                    }
                }
            }
            "help" => {
                self.set_status(
                    ":w [路徑] 存檔 | :q 離開 | :wq [路徑] 存檔離開 | \
                     :set vim on|off 切換 | / 搜尋 n/N 走訪 | \
                     Ctrl-Alt-O 切換 | :help 說明 | ? 按鍵綁定一覽"
                        .to_string(),
                );
                false
            }
            "set" => {
                self.exec_set(&rest);
                false
            }
            _ => {
                self.report_error(format!("未知命令：{cmd}"));
                false
            }
        }
    }

    /// 在命令列／搜尋文字游標處插入一個字元並推進游標。
    fn insert_cmd_char(&mut self, ch: char) {
        self.cmd_buffer.insert(self.cmd_cursor, ch);
        self.cmd_cursor += 1;
    }

    /// 命令列單鍵（`Enter` 執行回傳是否離開，其餘永不離開）。
    fn handle_cmdline_key(&mut self, code: KeyCode, mods: KeyModifiers) -> bool {
        match translate_commandline(code, mods) {
            Some(CmdlineAction::Type(ch)) => self.insert_cmd_char(ch),
            Some(CmdlineAction::Backspace) => {
                if self.cmd_cursor > 0 {
                    self.cmd_cursor -= 1;
                    self.cmd_buffer.remove(self.cmd_cursor);
                }
            }
            Some(CmdlineAction::MoveLeft) => {
                self.cmd_cursor = self.cmd_cursor.saturating_sub(1);
            }
            Some(CmdlineAction::MoveRight) => {
                self.cmd_cursor = (self.cmd_cursor + 1).min(self.cmd_buffer.len());
            }
            Some(CmdlineAction::Confirm) => {
                let text: String = self.cmd_buffer.iter().collect();
                if self.mode == Mode::Search {
                    return self.run_search(&text);
                }
                return self.exec_command(&text);
            }
            Some(CmdlineAction::Cancel) => self.cancel_cmdline(),
            None => {}
        }
        false
    }

    /// 分派翻譯後的 Normal/Visual 動作（#56：兩模式共用一張表）。
    ///
    /// 不讀 `self.mode`；數字前綴類別在此明示：`Move`/`WordNext`/`WordPrev`
    /// 用 [`take_repeat`]，`GoBottom` 由 [`go_absolute`] 自行消費，
    /// `FirstG`/`FirstR`/`FirstC` 保留待定，其餘動作與未映射鍵 [`discard_count`]。
    fn dispatch_normal_action(&mut self, action: Option<NormalAction>) {
        match action {
            Some(NormalAction::Move(dr, dc)) => {
                let n = self.take_repeat();
                self.move_cursor_repeat(dr, dc, n);
            }
            Some(NormalAction::FirstG) => self.pending_g = true,
            Some(NormalAction::GoBottom) => self.go_absolute(true),
            Some(NormalAction::RowStart) => {
                self.discard_count();
                self.row_start();
            }
            Some(NormalAction::RowEnd) => {
                self.discard_count();
                self.row_end();
            }
            Some(NormalAction::WordNext) => {
                let n = self.take_repeat();
                self.word_forward_repeat(n);
            }
            Some(NormalAction::WordPrev) => {
                let n = self.take_repeat();
                self.word_backward_repeat(n);
            }
            Some(NormalAction::HalfUp) => {
                self.discard_count();
                self.half_page_up();
            }
            Some(NormalAction::HalfDown) => {
                self.discard_count();
                self.half_page_down();
            }
            Some(NormalAction::EnterInsertHead) => {
                self.discard_count();
                self.enter_insert(false);
            }
            Some(NormalAction::EnterInsertTail) => {
                self.discard_count();
                self.enter_insert(true);
            }
            Some(NormalAction::EnterVisual) => {
                self.discard_count();
                self.enter_visual();
            }
            Some(NormalAction::ExitVisual) => {
                self.discard_count();
                self.exit_visual();
            }
            Some(NormalAction::Yank) => {
                self.discard_count();
                self.yank();
            }
            Some(NormalAction::Cut) => {
                self.discard_count();
                self.cut();
            }
            Some(NormalAction::Paste) => {
                self.discard_count();
                self.paste();
            }
            Some(NormalAction::FirstR) => self.pending_r = true,
            Some(NormalAction::FirstC) => self.pending_c = true,
            Some(NormalAction::WidenCol) => {
                self.discard_count();
                self.widen_col();
            }
            Some(NormalAction::NarrowCol) => {
                self.discard_count();
                self.narrow_col();
            }
            Some(NormalAction::TallerRow) => {
                self.discard_count();
                self.taller_row();
            }
            Some(NormalAction::ShorterRow) => {
                self.discard_count();
                self.shorter_row();
            }
            Some(NormalAction::ToggleWrap) => {
                self.discard_count();
                self.toggle_wrap();
            }
            Some(NormalAction::EnterCommand) => {
                self.discard_count();
                self.enter_command();
            }
            Some(NormalAction::EnterSearch) => {
                self.discard_count();
                self.enter_search();
            }
            Some(NormalAction::SearchNext) => {
                self.discard_count();
                self.search_step(1);
            }
            Some(NormalAction::SearchPrev) => {
                self.discard_count();
                self.search_step(-1);
            }
            // 開關已於 `handle_key` 的 Ctrl-Alt-O 預攔，此 arm 僅為窮舉。
            Some(NormalAction::ToggleVim) => self.discard_count(),
            Some(NormalAction::Undo) => {
                self.discard_count();
                self.undo();
            }
            Some(NormalAction::Redo) => {
                self.discard_count();
                self.redo();
            }
            // #32：未映射鍵捨棄待定數字，不污染後續。
            None => self.discard_count(),
        }
    }

    /// 處理單鍵；回傳 `true` 表示離開主迴圈（`:q`/`:wq`/`Ctrl-C`，裸 `q` 無動作）。
    pub fn handle_key(&mut self, code: KeyCode, mods: KeyModifiers) -> bool {
        // Insert 內按鍵（含 Ctrl-C 取消）一律不離開。
        if self.mode == Mode::Insert {
            self.handle_insert_key(code, mods);
            return false;
        }
        // 命令列 / 搜尋輸入（`Enter` 執行可離開，`Esc`/`Ctrl-C` 取消）。
        if self.mode.is_cmd_input() {
            return self.handle_cmdline_key(code, mods);
        }
        let ctrl = mods.contains(KeyModifiers::CONTROL);
        let alt = mods.contains(KeyModifiers::ALT);
        let no_ctrl_alt = !ctrl && !alt;
        // 按鍵綁定一覽覆蓋（#21 全螢幕唯讀）：開著時 `Esc`/`?`/`q` 關閉
        // 且不離開主迴圈；#23 矮視窗捲動 `j/k/↑/↓` 逐列、`Ctrl-D/U` 與
        // `PageDown/PageUp` 翻半頁（Vim 開關無關），偏移夾取不 panic；
        // 其餘鍵（含 `Ctrl-C`）一律忽略，不改簿/表/游標/錨點與未存檔旗標。
        if self.help_visible {
            if code == KeyCode::Esc && !ctrl && !alt {
                self.close_help();
                return false;
            }
            if no_ctrl_alt && matches!(code, KeyCode::Char('?')) {
                self.close_help();
                return false;
            }
            if no_ctrl_alt && matches!(code, KeyCode::Char('q') | KeyCode::Char('Q')) {
                self.close_help();
                return false;
            }
            // #23 逐列捲動（Vim 開關無關；Shift 大小寫皆認）。
            if no_ctrl_alt && matches!(code, KeyCode::Char('j') | KeyCode::Char('J')) {
                self.scroll_help(1);
                return false;
            }
            if no_ctrl_alt && matches!(code, KeyCode::Char('k') | KeyCode::Char('K')) {
                self.scroll_help(-1);
                return false;
            }
            if !ctrl && !alt && matches!(code, KeyCode::Down) {
                self.scroll_help(1);
                return false;
            }
            if !ctrl && !alt && matches!(code, KeyCode::Up) {
                self.scroll_help(-1);
                return false;
            }
            // #23 半頁翻頁（Vim 開關無關；`Ctrl-D/U` 為 Normal 半頁同鍵）。
            if ctrl && !alt && matches!(code, KeyCode::Char('d') | KeyCode::Char('D')) {
                self.scroll_help_half(1);
                return false;
            }
            if ctrl && !alt && matches!(code, KeyCode::Char('u') | KeyCode::Char('U')) {
                self.scroll_help_half(-1);
                return false;
            }
            if !ctrl && !alt && matches!(code, KeyCode::PageDown) {
                self.scroll_help_half(1);
                return false;
            }
            if !ctrl && !alt && matches!(code, KeyCode::PageUp) {
                self.scroll_help_half(-1);
                return false;
            }
            return false;
        }
        // `?` 開啟一覽：僅 Normal/Visual，無 Ctrl/Alt 修飾（Shift 可，
        // `?` 本就需 Shift），Vim 開關無關（逃生口語義）。
        if self.can_show_help() && no_ctrl_alt && matches!(code, KeyCode::Char('?')) {
            self.open_help();
            return false;
        }
        // Ctrl-C：Normal 離開，Visual 退出選取（避免誤關）。
        if ctrl && !alt && matches!(code, KeyCode::Char('c') | KeyCode::Char('C')) {
            if self.mode == Mode::Visual {
                self.exit_visual();
                return false;
            }
            return true;
        }
        // `Ctrl-Alt-O` 切換 Vim 開關（Normal/Visual，開關無關；#18）。
        if (self.mode == Mode::Normal || self.mode == Mode::Visual)
            && let Some(NormalAction::ToggleVim) =
                translate_normal(self.mode, self.vim_enabled, code, mods)
        {
            self.toggle_vim();
            return false;
        }
        // Esc：Visual 退出，Normal 清前綴。
        if code == KeyCode::Esc && !ctrl && !alt {
            if self.mode == Mode::Visual {
                self.exit_visual();
                return false;
            }
            self.clear_pending();
            return false;
        }
        // 數字前綴累積（#29）：Normal/Visual 且 Vim 開啟、無 Ctrl/Alt 才吃。
        // Insert、命令列/搜尋輸入、一覽覆蓋已於上方早退，故此處不觸及；
        // Vim 關閉不累積。vim 相容：無待定時裸 `0` 為行首（落到底層
        // RowStart），只有 `1-9` 起累，之後 `0-9` 附加（十進位，飽和不溢位）。
        // 本攔截在前綴第二鍵之前且不碰 `pending_g/r/c`，故 `g29g` 兩種順序共存。
        if self.vim_enabled
            && matches!(self.mode, Mode::Normal | Mode::Visual)
            && no_ctrl_alt
            && let KeyCode::Char(ch) = code
            && ch.is_ascii_digit()
        {
            if ch == '0' && self.pending_count.is_none() {
                // 裸 0：不累積，繼續往下走 RowStart。
            } else {
                let d = (ch as u8 - b'0') as usize;
                let cur = self.pending_count.unwrap_or(0);
                self.pending_count = Some(cur.saturating_mul(10).saturating_add(d));
                return false;
            }
        }
        // 前綴第二鍵（Normal/Visual 共用，錨點保留由各 op 處理）。
        if (self.pending_g || self.pending_r || self.pending_c) && self.vim_enabled {
            // `g` 前綴第二鍵由 `vim::translate_g_prefix` 擁有（#43）。
            // `gg` 到頂（有數字則到第 N 列 1-based、保持欄不變；保留錨點即展開）。
            if self.pending_g {
                match translate_g_prefix(code, mods) {
                    Some(GPrefixAction::Top) => {
                        self.go_absolute(false);
                        return false;
                    }
                    // `gt` 下一表 / `gT` 上一表（含環繞，切表退 Visual）。
                    Some(GPrefixAction::NextSheet) => {
                        self.discard_count();
                        self.next_sheet();
                        return false;
                    }
                    Some(GPrefixAction::PrevSheet) => {
                        self.discard_count();
                        self.prev_sheet();
                        return false;
                    }
                    // `g=` 依顯示文字自動適寬游標欄或選取欄；數字前綴只執行一次。
                    Some(GPrefixAction::AutoFit) => {
                        self.discard_count();
                        self.autofit_cols();
                        return false;
                    }
                    None => {}
                }
            }
            // 列操作：`ri` 上插、`ro` 下插、`rd` 刪。
            if self.pending_r && no_ctrl_alt {
                match code {
                    KeyCode::Char('i') | KeyCode::Char('I') => {
                        self.discard_count();
                        let at = self.cursor_row;
                        self.insert_row_at(at);
                        return false;
                    }
                    KeyCode::Char('o') | KeyCode::Char('O') => {
                        self.discard_count();
                        let at = self.cursor_row + 1;
                        self.insert_row_at(at);
                        return false;
                    }
                    KeyCode::Char('d') | KeyCode::Char('D') => {
                        self.discard_count();
                        let at = self.cursor_row;
                        self.delete_row_at(at);
                        return false;
                    }
                    _ => {}
                }
            }
            // 欄操作：`ci` 左插、`co` 右插、`cd` 刪。
            if self.pending_c && no_ctrl_alt {
                match code {
                    KeyCode::Char('i') | KeyCode::Char('I') => {
                        self.discard_count();
                        let at = self.cursor_col;
                        self.insert_col_at(at);
                        return false;
                    }
                    KeyCode::Char('o') | KeyCode::Char('O') => {
                        self.discard_count();
                        let at = self.cursor_col + 1;
                        self.insert_col_at(at);
                        return false;
                    }
                    KeyCode::Char('d') | KeyCode::Char('D') => {
                        self.discard_count();
                        let at = self.cursor_col;
                        self.delete_col_at(at);
                        return false;
                    }
                    _ => {}
                }
            }
            // 前綴未命中第二鍵：清掉後繼續解本鍵（本鍵若為 g/r/c 會重進前綴）。
            self.clear_pending();
        } else if self.pending_g || self.pending_r || self.pending_c {
            self.clear_pending();
        }
        // Normal/Visual 一次翻譯、一張分派表（模式差異由 `translate_normal`
        // 擁有；分派不讀模式，#56）。
        self.dispatch_normal_action(translate_normal(self.mode, self.vim_enabled, code, mods));
        // vim 關閉時 `Enter` 進編輯（文尾，原型已驗證做法；無修飾 Ctrl/Alt）。
        if !self.vim_enabled
            && self.mode == Mode::Normal
            && code == KeyCode::Enter
            && !mods.contains(KeyModifiers::CONTROL)
            && !mods.contains(KeyModifiers::ALT)
        {
            self.enter_insert(true);
            return false;
        }
        // #18 起 Normal 下裸 `q` 無動作（離開改走 `:q`/`:wq`，`Ctrl-C` 仍可離開）。
        false
    }

    /// 處理終端機貼上（單一事件；#40）：一般字元落當前輸入緩衝、控制字元
    /// 忽略；Normal／Visual／一覽覆蓋忽略整段，永不觸發確認或離開主迴圈。
    ///
    /// Insert 內定位點／換行依確認鍵義分段落格（#41）：定位點右移一欄、
    /// 換行下移一列並回到貼上起始欄；空段只移動不寫入，尾端分隔符結束於
    /// Normal；最後一段留在 Insert 待確認。
    pub fn handle_paste(&mut self, text: &str) {
        if self.help_visible {
            return;
        }
        if self.mode == Mode::Insert {
            self.paste_into_insert(text);
            return;
        }
        if self.mode.is_cmd_input() {
            for ch in text.chars().filter(|ch| is_paste_char(*ch)) {
                self.insert_cmd_char(ch);
            }
        }
    }

    /// Insert 貼上的分段鍵義（#41）：一般字元累積進編輯器緩衝，遇 `\t`／
    /// `\n` 依確認鍵義落格；`\n` 的欄位移回貼上起始欄（Excel 式表格貼上）。
    fn paste_into_insert(&mut self, text: &str) {
        // Insert ⇔ `Some`（ADR-0014）；防禦 `and_then` 只為讓主迴圈不 panic。
        debug_assert!(self.editor.is_some(), "Insert 模式必擁有編輯器（ADR-0014）");
        let start_col = self.cursor_col;
        let normalized = normalize_paste(text);
        let mut chars = normalized.chars().peekable();
        let mut is_first_segment = true;
        while let Some(ch) = chars.next() {
            match ch {
                '\t' => {
                    self.paste_separator(0, 1, chars.peek().is_some(), is_first_segment);
                    is_first_segment = false;
                }
                '\n' => {
                    let dcol = start_col as isize - self.cursor_col as isize;
                    self.paste_separator(1, dcol, chars.peek().is_some(), is_first_segment);
                    is_first_segment = false;
                }
                _ => {
                    let rejection = self
                        .editor
                        .as_mut()
                        .and_then(|editor| editor.insert(ch).err());
                    if let Some(reason) = rejection {
                        self.set_status(reason.message().to_string());
                    }
                    self.paste_unconfirmed = true;
                }
            }
        }
    }

    /// 貼上遇到分段鍵義：首段若有待確認的使用者編輯（緩衝文字與目標格不同，
    /// 含刪成空緩衝）或緩衝非空，先確認落格；其餘空段只移動不寫入。
    /// `has_following_content` 為真以空緩衝續進 Insert，否則尾端分隔符回 Normal。
    fn paste_separator(
        &mut self,
        drow: isize,
        dcol: isize,
        has_following_content: bool,
        is_first_segment: bool,
    ) {
        let pending_user_edit = is_first_segment && {
            let target = self.workbook.sheets[self.sheet]
                .get(self.cursor_row, self.cursor_col)
                .editable_text();
            self.editor.as_ref().map(Editor::text).unwrap_or_default() != target
        };
        if self
            .editor
            .as_ref()
            .is_some_and(|editor| !editor.text().is_empty())
            || pending_user_edit
        {
            self.confirm_edit(drow, dcol);
        } else {
            self.move_cursor(drow, dcol);
        }
        if has_following_content {
            self.enter_insert_blank();
        } else {
            self.cancel_edit();
        }
    }

    /// 以空緩衝續進 Insert（貼上分段用；不載入目標格既有文字，#41）。
    fn enter_insert_blank(&mut self) {
        self.editor = Some(Editor::begin("", false));
        self.start_insert();
    }

    /// 繪製到給定 `Frame`：推導一次視窗，存回狀態，再把切片交給 `ui`。
    pub fn draw_to(&mut self, frame: &mut ratatui::Frame) {
        self.ensure_sheet_valid();
        let area = frame.area();
        // #23：一覽可見行數跟著終端高自適應，偏移重夾取不 panic。
        self.help_vis_lines = crate::ui::help_visible_lines(area.height).max(1);
        self.clamp_help_scroll();
        let (grid_width, grid_height) = crate::ui::grid_dimensions(area);
        let edit_row = self.edit_row();
        let slice = crate::ui::viewport::derive(
            &self.workbook.sheets[self.sheet],
            self.cursor_row,
            self.cursor_col,
            self.viewport,
            grid_width,
            grid_height,
            self.wrap_enabled,
            edit_row.as_ref(),
        );
        self.viewport = slice.viewport;
        let cmd_buffer = if self.mode.is_cmd_input() {
            Some(self.cmd_buffer.as_slice())
        } else {
            None
        };
        let rs = crate::ui::RenderState {
            workbook: &self.workbook,
            sheet: self.sheet,
            cursor_row: self.cursor_row,
            cursor_col: self.cursor_col,
            anchor: self.anchor,
            mode: self.mode,
            vim_enabled: self.vim_enabled,
            status: self.status_message.as_deref(),
            pending_prefix: self.pending_prefix_text(),
            slice: &slice,
            editor: self.editor.as_ref(),
            cmd_buffer,
            cmd_cursor: self.cmd_cursor,
            unsaved: self.is_dirty(),
            help_visible: self.help_visible,
            help_scroll: self.help_scroll,
        };
        crate::ui::draw(frame, &rs);
    }

    /// 畫一幀：清除策略、`was_help` 更新與繪製的唯一入口。
    ///
    /// #23：一覽為全螢幕 CJK 覆蓋，捲動與關閉後首幀的增量 diff 易殘留
    /// 寬字元尾格；`was_help` 由呼叫端跨幀保存，`*was_help || help_visible`
    /// 時先全量清除，再更新 `*was_help` 並畫入終端機。
    pub fn render_frame<B: ratatui::backend::Backend>(
        &mut self,
        terminal: &mut ratatui::Terminal<B>,
        was_help: &mut bool,
    ) -> Result<(), B::Error> {
        if *was_help || self.help_visible {
            terminal.clear()?;
        }
        *was_help = self.help_visible;
        terminal.draw(|f| self.draw_to(f))?;
        Ok(())
    }
}

/// Headless 測試 harness：腳本化按鍵 → `AppState` → `TestBackend` 斷言。
#[cfg(test)]
pub struct Harness {
    /// 被測狀態。
    pub state: AppState,
    /// 記憶體終端。
    pub terminal: Terminal<TestBackend>,
    /// 上一幀是否顯示說明覆蓋（跨 `render` 保存，清除策略與主迴圈共用）。
    was_help: bool,
}

#[cfg(test)]
impl Harness {
    /// 建立 harness（預設 80×20）。
    pub fn new(width: u16, height: u16) -> Self {
        let backend = TestBackend::new(width, height);
        let terminal = Terminal::new(backend).expect("test terminal");
        Self {
            state: AppState::with_defaults(),
            terminal,
            was_help: false,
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

    /// 貼上文字（單一事件；與 `press` 同接縫，直接走 `handle_paste`）。
    pub fn paste(&mut self, text: &str) {
        self.state.handle_paste(text);
    }

    /// 重繪到 `TestBackend`（經 `AppState::render_frame` 與主迴圈共用清除策略）。
    pub fn render(&mut self) {
        self.state
            .render_frame(&mut self.terminal, &mut self.was_help)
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

    /// 每列 `|` 的顯示欄位置（#26 直欄對齊斷言共用；隱藏 `backend().buffer()` 鏈）。
    pub fn pipe_columns(&self) -> Vec<Vec<u16>> {
        let buf = self.terminal.backend().buffer();
        let area = buf.area;
        let mut out = Vec::new();
        for y in 0..area.height {
            let xs: Vec<u16> = (0..area.width)
                .filter(|&x| buf[(x, y)].symbol() == "|")
                .collect();
            if !xs.is_empty() {
                out.push(xs);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 測試輔助：Insert 模式必擁有編輯器。
    fn editing(state: &AppState) -> &Editor {
        state.editor.as_ref().expect("Insert must own an editor")
    }

    /// 去空白後比對（寬字元斷言共用，沿既有手法，#26）。
    fn compact(s: &str) -> String {
        s.chars().filter(|c| *c != ' ').collect()
    }

    /// 測試 setup：略過提交接縫直接驅動公式引擎（公開 `recalc` 已由接縫取代）。
    /// 引擎只吃呼叫端給的種子，因此這裡顯式餵每個公式格（全量語義）。
    fn engine_recalc(state: &mut AppState) -> usize {
        let mut seed = crate::formula::all_formula_seed(&state.workbook);
        crate::formula::recalc(&mut state.workbook, &mut seed).evaluated
    }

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
    fn wrap_toggle_flips_flag_in_normal_with_status_and_stable_cursor() {
        // #34：Normal 下 `W` 翻轉全域換行旗標，狀態列明示開/關，格游標不動。
        let mut h = Harness::new(80, 20);
        assert!(h.state.vim_enabled, "vim must default on");
        assert!(!h.state.wrap_enabled, "wrap must default off");
        h.press(KeyCode::Char('l'));
        h.press(KeyCode::Char('j'));
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (1, 1));

        h.press(KeyCode::Char('W'));
        assert!(h.state.wrap_enabled, "W must flip wrap on");
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (1, 1));
        assert_eq!(h.state.mode, Mode::Normal);
        let msg = h.state.status_message.clone().unwrap_or_default();
        assert!(
            msg.contains("開啟"),
            "status must show wrap open, got: {msg}"
        );
        h.render();
        let text = h.buffer_text();
        assert!(
            compact(&text).contains(&compact(&msg)),
            "status line must show wrap open:\n{text}"
        );

        h.press(KeyCode::Char('W'));
        assert!(!h.state.wrap_enabled, "second W must flip wrap off");
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (1, 1));
        let msg2 = h.state.status_message.clone().unwrap_or_default();
        assert!(
            msg2.contains("關閉"),
            "status must show wrap close, got: {msg2}"
        );
    }

    #[test]
    fn wrap_toggle_in_visual_keeps_selection_and_mode() {
        // #34：Visual 下 `W` 只切換旗標，不退出且選取範圍保留。
        let mut h = Harness::new(80, 20);
        h.press(KeyCode::Char('v'));
        h.press(KeyCode::Char('l'));
        h.press(KeyCode::Char('j'));
        assert_eq!(h.state.mode, Mode::Visual);
        let anchor = h.state.anchor;
        assert_eq!(anchor, Some((0, 0)));
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (1, 1));

        h.press(KeyCode::Char('W'));
        assert!(h.state.wrap_enabled, "Visual W must flip wrap on");
        assert_eq!(h.state.mode, Mode::Visual);
        assert_eq!(h.state.anchor, anchor);
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (1, 1));
        assert_eq!(h.state.selected_bounds(), (0, 0, 1, 1));
        let msg = h.state.status_message.clone().unwrap_or_default();
        assert!(msg.contains("開啟"), "status must show wrap open: {msg}");
    }

    #[test]
    fn wrap_toggle_with_numeric_prefix_toggles_once_and_discards() {
        // #34：`2W` 只切換一次並丟棄數字（後續 `j` 走單步）。
        let mut h = Harness::new(80, 20);
        h.press(KeyCode::Char('2'));
        assert_eq!(h.state.pending_count, Some(2));
        h.press(KeyCode::Char('W'));
        assert!(h.state.wrap_enabled, "2W must toggle once");
        assert_eq!(h.state.pending_count, None, "2W must discard count");
        h.press(KeyCode::Char('j'));
        assert_eq!(
            (h.state.cursor_row, h.state.cursor_col),
            (1, 0),
            "count must not leak into next motion"
        );
    }

    #[test]
    fn wrap_toggle_ignored_when_vim_off_without_error() {
        // #34：Vim 關閉時 `W` 無反應無報錯。
        let mut h = Harness::new(80, 20);
        h.state.set_vim(false);
        h.state.status_message = None;
        h.press(KeyCode::Char('W'));
        assert!(!h.state.wrap_enabled, "vim-off W must not flip wrap");
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (0, 0));
        assert!(
            h.state.status_message.is_none(),
            "vim-off W must stay silent, got: {:?}",
            h.state.status_message
        );
        assert!(!h.state.is_dirty());
        assert!(h.state.undo_stack.is_empty());
    }

    #[test]
    fn wrap_toggle_never_touches_undo_or_dirty() {
        // #34：切換不入復原棧且不動未存檔旗標。
        let mut h = Harness::new(80, 20);
        h.press(KeyCode::Char('W'));
        h.press(KeyCode::Char('W'));
        assert!(!h.state.wrap_enabled);
        assert!(h.state.undo_stack.is_empty(), "wrap must not push undo");
        assert!(h.state.redo_stack.is_empty(), "wrap must not touch redo");
        assert!(!h.state.is_dirty(), "wrap must not set dirty flag");
    }

    #[test]
    fn help_overlay_lists_wrap_toggle_with_vim_marker() {
        // #34：一覽含 `W` 條目並標註需 Vim 開啟。
        let mut h = Harness::new(100, 80);
        h.press(KeyCode::Char('?'));
        assert!(h.state.help_visible);
        h.render();
        let text = h.buffer_text();
        assert!(text.contains('W'), "help must list W entry:\n{text}");
        assert!(
            text.contains("全域折行顯示開關") || compact(&text).contains("全域折行顯示開關"),
            "help W entry must describe wrap toggle:\n{text}"
        );
        // `W` 行須同行標註需 Vim 開啟（逐行去空白後比對，沿既有手法）。
        let w_line = text.lines().find(|l| {
            let c = compact(l);
            c.contains('W') && c.contains("全域折行顯示開關")
        });
        let line = w_line.unwrap_or_else(|| panic!("help must have W wrap line:\n{text}"));
        assert!(
            compact(line).contains("需Vim開啟"),
            "help W line must mark 需 Vim 開啟:\n{line}"
        );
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
                },
            )
            .expect("in-bounds put");
    }

    #[test]
    fn wrap_on_long_text_wraps_in_col_and_right_empty_blank() {
        // 開啟時超寬文字按欄寬折行，右方空欄保持空白（不再向右借欄）。
        let mut h = Harness::new(80, 20);
        put_text(&mut h, 0, 0, "hello world long text");
        h.render();
        let off = h.buffer_text();
        let off_line = off
            .lines()
            .find(|l| l.contains("hello world"))
            .expect("off must show head");
        assert!(
            off_line.contains("long text"),
            "off must spill tail to right-empty on same line:\n{off}"
        );

        h.press(KeyCode::Char('W'));
        assert!(h.state.wrap_enabled);
        h.render();
        let on = h.buffer_text();
        assert!(on.contains("hello world"), "wrap on must show head:\n{on}");
        assert!(on.contains("long text"), "wrap on must show tail:\n{on}");
        let lines: Vec<&str> = on.lines().collect();
        let head_idx = lines
            .iter()
            .position(|l| l.contains("hello world"))
            .expect("wrap head line");
        let tail_idx = lines
            .iter()
            .position(|l| l.contains("long text"))
            .expect("wrap tail line");
        assert_ne!(
            head_idx, tail_idx,
            "wrap head and tail must be different lines:\n{on}"
        );
        assert!(
            !lines[head_idx].contains("long text"),
            "wrap on must keep right-empty blank on head line:\n{on}"
        );
    }

    #[test]
    fn wrap_on_with_blocker_left_still_fully_wraps() {
        // 右鄰有值時左鄰仍完整折行顯示（阻擋格不再截斷左鄰）。
        let mut h = Harness::new(80, 20);
        put_text(&mut h, 0, 0, "hello world long text");
        put_text(&mut h, 0, 1, "X");
        h.render();
        let off = h.buffer_text();
        assert!(off.contains("hello world"), "off must show head:\n{off}");
        assert!(off.contains('X'), "off must show blocker:\n{off}");
        assert!(
            !off.contains("long text"),
            "off with blocker must truncate tail:\n{off}"
        );

        h.press(KeyCode::Char('W'));
        h.render();
        let on = h.buffer_text();
        assert!(on.contains("hello world"), "wrap must show head:\n{on}");
        assert!(
            on.contains("long text"),
            "wrap with blocker must still show full tail:\n{on}"
        );
        assert!(on.contains('X'), "wrap must keep blocker value:\n{on}");
        let lines: Vec<&str> = on.lines().collect();
        let head_idx = lines
            .iter()
            .position(|l| l.contains("hello world"))
            .expect("head");
        let tail_idx = lines
            .iter()
            .position(|l| l.contains("long text"))
            .expect("tail");
        assert_ne!(
            head_idx, tail_idx,
            "wrap tail must be on next visual line:\n{on}"
        );
    }

    #[test]
    fn wrap_cjk_long_text_wraps_whole_char() {
        // 中文不斷裂：欄寬 12 內按顯示寬折行，寬字不切半。
        // 記憶體終端寬字佔兩格（後續格為空白），斷言前先去空白。
        let mut h = Harness::new(80, 20);
        put_text(&mut h, 0, 0, "中文測試長文本內容");
        h.press(KeyCode::Char('W'));
        h.render();
        let text = h.buffer_text();
        let lines: Vec<&str> = text.lines().collect();
        let head_idx = lines
            .iter()
            .position(|l| compact(l).contains("中文測試長文"))
            .unwrap_or_else(|| panic!("wrap must show CJK head line:\n{text}"));
        let tail_idx = lines
            .iter()
            .position(|l| compact(l).contains("本內容"))
            .unwrap_or_else(|| panic!("wrap must show CJK tail line:\n{text}"));
        assert_ne!(
            head_idx, tail_idx,
            "CJK head and tail must be different lines:\n{text}"
        );
        assert!(
            !compact(lines[head_idx]).contains("本內容"),
            "CJK head line must not leak tail:\n{text}"
        );
    }

    #[test]
    fn wrap_all_types_wrap_with_same_rule() {
        // 全型別同一折行規則：文字/數字/日期/布林/公式結果/錯誤值皆欄內折行。
        let mut h = Harness::new(80, 20);
        put_text(&mut h, 0, 0, "hello world long text");
        put_cell(&mut h, 1, 1, "987654321098765");
        put_cell(&mut h, 2, 2, "2024-01-02");
        put_cell(&mut h, 3, 3, "FALSE");
        put_cell(&mut h, 4, 4, "=\"ABCDE12345\"&\"FGHIJ67890\"");
        put_cell(&mut h, 5, 5, "=1/0");
        h.state.workbook.sheets[h.state.sheet]
            .set_col_width(2, 5)
            .expect("narrow date col");
        h.state.workbook.sheets[h.state.sheet]
            .set_col_width(3, 4)
            .expect("narrow bool col");
        h.state.workbook.sheets[h.state.sheet]
            .set_col_width(5, 4)
            .expect("narrow error col");
        engine_recalc(&mut h.state);
        assert_eq!(h.state.cell_display(4, 4), "ABCDE12345FGHIJ67890");
        assert_eq!(h.state.cell_display(5, 5), "#DIV/0!");

        h.press(KeyCode::Char('W'));
        h.render();
        let text = h.buffer_text();
        let lines: Vec<&str> = text.lines().collect();
        // 每型別頭尾落在不同視覺列（折行而非溢出/截斷）。
        for (head, tail) in [
            ("hello world ", "long text"),
            ("987654321098", "765"),
            ("2024-", "01-02"),
            ("ABCDE12345FG", "HIJ67890"),
            ("#DIV", "/0!"),
        ] {
            let hi = lines
                .iter()
                .position(|l| l.contains(head))
                .unwrap_or_else(|| panic!("wrap must show {head}:\n{text}"));
            // 尾片取最後一次出現（數字頭 `987654321098` 內含尾片 `765`）。
            let ti = lines
                .iter()
                .rposition(|l| l.contains(tail))
                .unwrap_or_else(|| panic!("wrap must show {tail}:\n{text}"));
            assert_ne!(hi, ti, "wrap {head}/{tail} must split lines:\n{text}");
        }
        // 布林 FALSE 佔兩列（FALS/E），以列標間距斷言高度。
        let b0 = lines
            .iter()
            .position(|l| l.contains("│4 "))
            .unwrap_or_else(|| panic!("must show row4 marker:\n{text}"));
        let b1 = lines
            .iter()
            .position(|l| l.contains("│5 "))
            .unwrap_or_else(|| panic!("must show row5 marker:\n{text}"));
        assert!(lines[b0].contains("FALS"), "bool head must wrap:\n{text}");
        assert_eq!(b1, b0 + 2, "bool FALSE must occupy 2 lines:\n{text}");
        assert!(
            lines[b0 + 1].contains('E'),
            "bool tail must render on next line:\n{text}"
        );
    }

    #[test]
    fn wrap_editing_cell_stays_single_line_and_confirm_returns_to_wrap() {
        // 編輯中格維持單行格內捲動；確認後回到折行顯示。
        let mut h = Harness::new(80, 20);
        put_text(&mut h, 0, 0, "hello world long text");
        h.press(KeyCode::Char('W'));
        h.render();
        let text = h.buffer_text();
        let lines: Vec<&str> = text.lines().collect();
        let w0 = lines
            .iter()
            .position(|l| l.contains("│1 "))
            .unwrap_or_else(|| panic!("must show row1:\n{text}"));
        let w1 = lines
            .iter()
            .position(|l| l.contains("│2 "))
            .unwrap_or_else(|| panic!("must show row2:\n{text}"));
        assert_eq!(w1, w0 + 2, "wrapped row must occupy 2 lines:\n{text}");

        // 文尾進入編輯並加字：格內捲動只顯單行（尾部可見，頭部捲出）。
        h.press(KeyCode::Char('a'));
        assert_eq!(h.state.mode, crate::vim::Mode::Insert);
        type_str(&mut h, "0123456789");
        h.render();
        let editing = h.buffer_text();
        let elines: Vec<&str> = editing.lines().collect();
        let e0 = elines
            .iter()
            .position(|l| l.contains("│1 "))
            .unwrap_or_else(|| panic!("editing must show row1:\n{editing}"));
        let e1 = elines
            .iter()
            .position(|l| l.contains("│2 "))
            .unwrap_or_else(|| panic!("editing must show row2:\n{editing}"));
        assert_eq!(e0 + 1, e1, "editing row must stay single line:\n{editing}");
        assert!(
            editing.contains("456789"),
            "editing must scroll tail into view:\n{editing}"
        );
        assert!(
            !editing.contains("hello world"),
            "editing must scroll head out (single-line window):\n{editing}"
        );

        // 確認後回到折行顯示（31 字佔 3 列）。
        h.press(KeyCode::Esc);
        assert_eq!(h.state.mode, crate::vim::Mode::Normal);
        assert_eq!(
            h.state.cell_display(0, 0),
            "hello world long text0123456789"
        );
        h.render();
        let done = h.buffer_text();
        let dlines: Vec<&str> = done.lines().collect();
        let d0 = dlines
            .iter()
            .position(|l| l.contains("│1 "))
            .unwrap_or_else(|| panic!("confirmed must show row1:\n{done}"));
        let d1 = dlines
            .iter()
            .position(|l| l.contains("│2 "))
            .unwrap_or_else(|| panic!("confirmed must show row2:\n{done}"));
        assert_eq!(d1, d0 + 3, "confirmed long text must wrap 3 lines:\n{done}");
        assert!(done.contains("3456789"), "must show wrap tail:\n{done}");
    }

    #[test]
    fn wrap_short_window_cap_shrinks_with_vis_lines() {
        // 上限跟著可見行數縮小：同內容高視窗看全，矮視窗截斷。
        let content = "ABCDEFGHIJ1234567890abcdefghij";
        let mut tall = Harness::new(80, 20);
        put_text(&mut tall, 0, 0, content);
        tall.press(KeyCode::Char('W'));
        tall.render();
        let tall_text = tall.buffer_text();
        assert!(
            tall_text.contains("efghij"),
            "tall window must show full 3 lines:\n{tall_text}"
        );

        let mut short = Harness::new(80, 8);
        put_text(&mut short, 0, 0, content);
        short.press(KeyCode::Char('W'));
        short.render();
        let short_text = short.buffer_text();
        assert!(
            short_text.contains("ABCDEFGHIJ12"),
            "short window must show line1:\n{short_text}"
        );
        assert!(
            short_text.contains("34567890abcd"),
            "short window must show line2:\n{short_text}"
        );
        assert!(
            !short_text.contains("efghij"),
            "short window cap must truncate line3:\n{short_text}"
        );
    }

    #[test]
    fn wrap_manual_row_height_overridden_but_stored_with_dual_status() {
        // 手動列高存量保留而顯示被覆蓋，狀態列揭露兩值；關閉後恢復存量。
        let mut h = Harness::new(80, 20);
        put_text(&mut h, 0, 0, "hello world long text");
        h.render();
        h.press(KeyCode::Char('W'));
        assert!(h.state.wrap_enabled);

        h.press(KeyCode::Char('+'));
        h.press(KeyCode::Char('+'));
        assert_eq!(h.state.workbook.sheets[0].row_height(0), 3);
        let msg = h.state.status_message.clone().unwrap_or_default();
        assert!(
            msg.contains("列高 3"),
            "status must show stored height, got: {msg}"
        );
        assert!(
            msg.contains("顯示 2"),
            "status must show wrap display height, got: {msg}"
        );

        // 顯示層覆蓋為折行高度（2），而非存量（3）。
        h.render();
        let text = h.buffer_text();
        let lines: Vec<&str> = text.lines().collect();
        let r0 = lines
            .iter()
            .position(|l| l.contains("│1 "))
            .unwrap_or_else(|| panic!("must show row1:\n{text}"));
        let r1 = lines
            .iter()
            .position(|l| l.contains("│2 "))
            .unwrap_or_else(|| panic!("must show row2:\n{text}"));
        assert_eq!(r1, r0 + 2, "wrap on must override stored height:\n{text}");

        // 較矮路徑亦揭露兩值。
        h.press(KeyCode::Char('-'));
        assert_eq!(h.state.workbook.sheets[0].row_height(0), 2);
        let msg2 = h.state.status_message.clone().unwrap_or_default();
        assert!(
            msg2.contains("列高 2") && msg2.contains("顯示 2"),
            "shorter must show both values, got: {msg2}"
        );
        h.press(KeyCode::Char('+'));
        assert_eq!(h.state.workbook.sheets[0].row_height(0), 3);

        // 關閉後恢復存量高度。
        h.press(KeyCode::Char('W'));
        assert!(!h.state.wrap_enabled);
        h.render();
        let off = h.buffer_text();
        let olines: Vec<&str> = off.lines().collect();
        let o0 = olines
            .iter()
            .position(|l| l.contains("│1 "))
            .unwrap_or_else(|| panic!("off must show row1:\n{off}"));
        let o1 = olines
            .iter()
            .position(|l| l.contains("│2 "))
            .unwrap_or_else(|| panic!("off must show row2:\n{off}"));
        assert_eq!(o1, o0 + 3, "wrap off must restore stored height:\n{off}");

        // 關閉後調整列高回到單值文案。
        h.press(KeyCode::Char('+'));
        let msg3 = h.state.status_message.clone().unwrap_or_default();
        assert_eq!(
            msg3, "列高 4",
            "wrap off must keep single value, got: {msg3}"
        );
    }

    #[test]
    fn wrap_row_height_status_dual_before_first_render() {
        // 尚未渲染時開啟換行後調列高，仍須以預設視窗預算揭露雙值。
        let mut h = Harness::new(80, 20);
        put_text(&mut h, 0, 0, "hello world long text");
        h.press(KeyCode::Char('W'));
        assert!(h.state.wrap_enabled);
        h.press(KeyCode::Char('+'));
        let msg = h.state.status_message.clone().unwrap_or_default();
        assert!(
            msg.contains("列高 2"),
            "pre-render must show stored height, got: {msg}"
        );
        assert!(
            msg.contains("顯示 2"),
            "pre-render wrap on must show display height, got: {msg}"
        );
    }

    #[test]
    fn wrap_cursor_row_fully_visible_for_tall_row() {
        // 游標列保證整列可見（ADR-0005）：高列不再被底部裁剪，置頂是必然結果（#37）。
        let mut h = Harness::new(80, 8);
        put_text(&mut h, 3, 0, "hello world long text");
        h.press(KeyCode::Char('W'));
        h.render();

        // 游標登上高列：整列（兩折行）可見，自動置頂。
        h.press(KeyCode::Char('j'));
        h.press(KeyCode::Char('j'));
        h.press(KeyCode::Char('j'));
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (3, 0));
        h.render();
        let on_tall = h.buffer_text();
        assert!(
            on_tall.contains("hello world") && on_tall.contains("long text"),
            "cursor row must be fully visible (pinned, not clipped):\n{on_tall}"
        );
        assert_eq!(h.state.viewport.top, 3);

        // 下移一列：游標列讓位，高列整列退出畫面。
        h.press(KeyCode::Char('j'));
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (4, 0));
        h.render();
        let below = h.buffer_text();
        assert_eq!(h.state.viewport.top, 4);
        assert!(
            !below.contains("hello world"),
            "tall row above must yield to the cursor row:\n{below}"
        );

        // 上移回來：高列回到置頂且看全。
        h.press(KeyCode::Char('k'));
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (3, 0));
        h.render();
        let back = h.buffer_text();
        assert!(
            back.contains("hello world") && back.contains("long text"),
            "cursor on tall row must stay full:\n{back}"
        );
    }

    #[test]
    fn wrap_cursor_row_stays_visible_when_row_fills_viewport() {
        // #37 回報情境：80×8 終端（可用行數 2）下 A1 折行被截斷後吃滿畫面，
        // 按 `j` 到 A2 時畫面必須跟著走（舊行為：狀態列 a1 → a2，畫面不動）。
        let mut h = Harness::new(80, 8);
        put_text(&mut h, 0, 0, "hello world long text extra words");
        put_text(&mut h, 1, 0, "MARKA2");
        h.press(KeyCode::Char('W'));
        h.render();
        h.press(KeyCode::Char('j'));
        h.render();
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (1, 0));
        let text = h.buffer_text();
        assert!(
            text.contains("MARKA2"),
            "cursor row A2 must be visible with wrap on:\n{text}"
        );
        assert_eq!(h.state.viewport.top, 1);
    }

    #[test]
    fn manual_row_height_cursor_row_stays_visible() {
        // 同一根因（#14 手動列高，換行關閉）：高列同樣不得擠掉游標列（#37）。
        let mut h = Harness::new(80, 8);
        put_text(&mut h, 0, 0, "TOP0");
        put_text(&mut h, 1, 0, "MARKA2");
        h.press(KeyCode::Char('+'));
        h.render();
        assert_eq!(h.state.workbook.sheets[0].row_height(0), 2);
        h.press(KeyCode::Char('j'));
        h.render();
        let text = h.buffer_text();
        assert!(
            text.contains("MARKA2"),
            "cursor row A2 must be visible with manual row height:\n{text}"
        );
        assert_eq!(h.state.viewport.top, 1);
    }

    #[test]
    fn tall_row_keeps_cursor_visible_through_motions() {
        // 動線與檢視操作共用同一個高度感知原點（#37）。
        let mut h = Harness::new(80, 10);
        put_text(&mut h, 0, 0, "hello world long text extra words");
        put_text(&mut h, 1, 0, "MARKA2");
        put_text(&mut h, 8, 0, "MARKA9");
        h.press(KeyCode::Char('W'));
        h.render();

        // 絕對跳躍（1-based）到第 9 列：游標列可見（高列遠在上方）。
        h.press(KeyCode::Char('9'));
        h.press(KeyCode::Char('G'));
        h.render();
        assert_eq!(h.state.cursor_row, 8);
        assert!(
            h.buffer_text().contains("MARKA9"),
            "absolute jump must keep cursor row visible:\n{}",
            h.buffer_text()
        );

        // `G` 到底（第 10,000 列）：游標列可見。
        h.press(KeyCode::Char('G'));
        h.render();
        assert_eq!(h.state.cursor_row, crate::model::MAX_ROWS - 1);
        assert!(
            h.buffer_text().contains("10000"),
            "G must keep cursor row visible:\n{}",
            h.buffer_text()
        );

        // `gg` 回頂：游標列即高列，整列可見。
        h.press(KeyCode::Char('g'));
        h.press(KeyCode::Char('g'));
        h.render();
        assert_eq!(h.state.cursor_row, 0);

        // `Ctrl-D`/`Ctrl-U` 半頁：步長維持邏輯列，游標列仍可見。
        h.press_with_mods(KeyCode::Char('d'), KeyModifiers::CONTROL);
        h.press_with_mods(KeyCode::Char('d'), KeyModifiers::CONTROL);
        h.render();
        h.press_with_mods(KeyCode::Char('u'), KeyModifiers::CONTROL);
        h.render();

        // 矮視窗縮放：可用行數縮小，游標列仍可見。
        h.press(KeyCode::Char('g'));
        h.press(KeyCode::Char('g'));
        h.press(KeyCode::Char('j'));
        h.render();
        h.resize(80, 8);
        h.render();
        assert!(
            h.buffer_text().contains("MARKA2"),
            "resize must keep cursor row visible:\n{}",
            h.buffer_text()
        );

        // `W` 開關（純檢視）：關閉與再開啟都不擠掉游標列。
        h.press(KeyCode::Char('W'));
        h.render();
        h.press(KeyCode::Char('W'));
        h.render();
        assert!(
            h.buffer_text().contains("MARKA2"),
            "wrap toggle must keep cursor row visible:\n{}",
            h.buffer_text()
        );
    }

    #[test]
    fn oversized_manual_row_height_pins_cursor_row_to_top() {
        // 存量列高 > 可用行數：整列可見不可達，退為置頂裁剪（best effort，#37）。
        let mut h = Harness::new(80, 8);
        for _ in 0..7 {
            h.press(KeyCode::Char('+'));
        }
        h.render();
        assert_eq!(h.state.workbook.sheets[0].row_height(0), 8);
        assert_eq!(h.state.viewport.top, 0);

        // 下移一列：游標列（一般列）完整可見，高列讓位。
        put_text(&mut h, 1, 0, "MARKA2");
        h.press(KeyCode::Char('j'));
        h.render();
        assert_eq!(h.state.viewport.top, 1);
        assert!(
            h.buffer_text().contains("MARKA2"),
            "cursor row must be visible below oversized row:\n{}",
            h.buffer_text()
        );

        // 1 行視窗（終端高 4）退化：不 panic，游標列仍可見。
        h.resize(80, 4);
        h.render();
        assert_eq!(h.state.viewport.lines, 1);
    }

    #[test]
    fn wrap_height_capped_by_vis_lines_truncates_without_ellipsis() {
        // 顯示高度 = min(needed, vis_lines)；超長硬截斷無省略號。
        let mut h = Harness::new(60, 8);
        put_text(&mut h, 0, 0, "ABCDEFGHIJ1234567890abcdefghij");
        h.press(KeyCode::Char('W'));
        h.render();
        let text = h.buffer_text();
        assert!(text.contains("ABCDEFGHIJ12"), "must show line1:\n{text}");
        assert!(text.contains("34567890abcd"), "must show line2:\n{text}");
        assert!(
            !text.contains("efghij"),
            "must truncate line3 beyond vis_lines:\n{text}"
        );
        assert!(
            !text.contains('…'),
            "overlong must hard truncate without ellipsis:\n{text}"
        );
    }

    #[test]
    fn wrap_short_exact_and_empty_stay_single_line() {
        // 短文、剛好整欄、空顯示皆只佔一行。
        let mut h = Harness::new(80, 20);
        put_text(&mut h, 0, 0, "hi");
        put_text(&mut h, 1, 0, "123456789012");
        put_text(&mut h, 3, 0, "after");
        h.press(KeyCode::Char('W'));
        h.render();
        let text = h.buffer_text();
        assert!(text.contains("hi"), "must show short:\n{text}");
        assert!(
            text.contains("123456789012"),
            "must show exact-fit:\n{text}"
        );
        assert!(
            text.contains("after"),
            "must show marker after empty:\n{text}"
        );
        let lines: Vec<&str> = text.lines().collect();
        let idx1 = lines.iter().position(|l| l.contains("│1 ")).expect("row1");
        let idx2 = lines.iter().position(|l| l.contains("│2 ")).expect("row2");
        let idx3 = lines.iter().position(|l| l.contains("│3 ")).expect("row3");
        let idx4 = lines.iter().position(|l| l.contains("│4 ")).expect("row4");
        assert_eq!(idx2, idx1 + 1, "short must stay 1 line:\n{text}");
        assert_eq!(idx3, idx2 + 1, "exact-fit must stay 1 line:\n{text}");
        assert_eq!(idx4, idx3 + 1, "empty must stay 1 line:\n{text}");
    }

    #[test]
    fn wrap_off_returns_to_spillover() {
        // 關閉時完整回到溢出顯示。
        let mut h = Harness::new(80, 20);
        put_text(&mut h, 0, 0, "hello world long text");
        h.press(KeyCode::Char('W'));
        h.render();
        let on = h.buffer_text();
        let head_line = on
            .lines()
            .find(|l| l.contains("hello world"))
            .expect("wrap head");
        assert!(
            !head_line.contains("long text"),
            "wrap on must separate tail:\n{on}"
        );

        h.press(KeyCode::Char('W'));
        assert!(!h.state.wrap_enabled);
        h.render();
        let off = h.buffer_text();
        let line = off
            .lines()
            .find(|l| l.contains("hello world"))
            .expect("off head");
        assert!(
            line.contains("long text"),
            "close must return to spillover:\n{off}"
        );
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
    fn ctrl_d_u_move_half_page_by_visible_lines() {
        let mut h = Harness::new(80, 20);
        h.render();
        let vis = h.state.viewport.lines;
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
        assert_eq!((h.state.viewport.top, h.state.viewport.left), (0, 0));
        // 跳到底：視窗原點跟著走，狀態列位址一致。
        h.press(KeyCode::Char('G'));
        h.render();
        assert!(h.state.viewport.top > 0, "viewport must follow to bottom");
        assert_eq!(h.state.viewport.top + h.state.viewport.lines, MAX_ROWS);
        let text = h.buffer_text();
        assert!(
            text.contains("C10000") || text.contains("10000"),
            "status must show bottom address, got:\n{text}"
        );
        // 回頂：視窗回到原點。
        h.press(KeyCode::Char('g'));
        h.press(KeyCode::Char('g'));
        h.render();
        assert_eq!(h.state.viewport.top, 0);
        let text2 = h.buffer_text();
        assert!(text2.contains("A1") || text2.contains("C1"));
    }

    #[test]
    fn resize_adapts_visible_range() {
        let mut h = Harness::new(80, 20);
        h.render();
        let (small_rows, small_cols) = (h.state.viewport.lines, h.state.viewport.cols);
        h.resize(120, 30);
        h.render();
        let (big_rows, big_cols) = (h.state.viewport.lines, h.state.viewport.cols);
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

    fn type_str(h: &mut Harness, s: &str) {
        for ch in s.chars() {
            h.press(KeyCode::Char(ch));
        }
    }

    #[test]
    fn i_enters_at_head_a_at_tail() {
        let mut h = Harness::new(80, 20);
        put_text(&mut h, 0, 0, "Hi");
        // `i` 文首。
        h.press(KeyCode::Char('i'));
        assert_eq!(h.state.mode, Mode::Insert);
        assert_eq!(editing(&h.state).cursor(), 0);
        assert_eq!(editing(&h.state).text(), "Hi");
        h.press(KeyCode::Esc);
        assert_eq!(h.state.mode, Mode::Normal);
        // `a` 文尾。
        h.press(KeyCode::Char('a'));
        assert_eq!(h.state.mode, Mode::Insert);
        assert_eq!(editing(&h.state).cursor(), 2);
        assert_eq!(editing(&h.state).text(), "Hi");
        h.press(KeyCode::Esc);
    }

    #[test]
    fn insert_arrows_move_text_cursor_and_typing_inserts() {
        let mut h = Harness::new(80, 20);
        put_text(&mut h, 0, 0, "Hi");
        h.press(KeyCode::Char('i'));
        assert_eq!(editing(&h.state).cursor(), 0);
        h.press(KeyCode::Right);
        assert_eq!(editing(&h.state).cursor(), 1);
        h.press(KeyCode::Char('X'));
        assert_eq!(editing(&h.state).text(), "HXi");
        h.press(KeyCode::Left);
        h.press(KeyCode::Left);
        assert_eq!(editing(&h.state).cursor(), 0);
        // 左界夾取不 panic。
        h.press(KeyCode::Left);
        assert_eq!(editing(&h.state).cursor(), 0);
        h.press(KeyCode::Backspace);
        assert_eq!(editing(&h.state).text(), "HXi");
        // 右界夾取。
        h.press(KeyCode::Right);
        h.press(KeyCode::Right);
        h.press(KeyCode::Right);
        h.press(KeyCode::Right);
        assert_eq!(editing(&h.state).cursor(), 3);
        h.press(KeyCode::Backspace);
        assert_eq!(editing(&h.state).text(), "HX");
        h.press(KeyCode::Esc);
    }

    #[test]
    fn ctrl_j_inserts_newline_and_confirm_keeps_it() {
        use crate::model::Value;
        let mut h = Harness::new(80, 20);
        h.press(KeyCode::Char('i'));
        type_str(&mut h, "alpha");
        h.press_with_mods(KeyCode::Char('j'), KeyModifiers::CONTROL);
        type_str(&mut h, "beta");
        assert_eq!(editing(&h.state).text(), "alpha\nbeta");
        assert_eq!(editing(&h.state).cursor(), 10);
        assert_eq!(h.state.mode, Mode::Insert);
        h.render();
        // 編輯中 W 關也成長為 2 行（存量 1）。
        assert_eq!(h.state.display_height_for_row(0), Some(2));
        let editing = h.buffer_text();
        let lines: Vec<&str> = editing.lines().collect();
        let a = lines
            .iter()
            .position(|l| l.contains("alpha"))
            .expect("editing must show first hard line");
        let b = lines
            .iter()
            .position(|l| l.contains("beta"))
            .expect("editing must show second hard line");
        assert_ne!(a, b, "hard lines must render separately:\n{editing}");

        h.press(KeyCode::Esc);
        assert_eq!(h.state.mode, Mode::Normal);
        assert_eq!(
            h.state.workbook.sheets[0].get(0, 0).value,
            Value::Text("alpha\nbeta".to_string())
        );
        assert!(h.state.is_dirty());
        assert!(!h.state.wrap_enabled);
        // 顯示列高不寫回存量。
        assert_eq!(h.state.workbook.sheets[0].row_height(0), 1);
        h.render();
        let after = h.buffer_text();
        let lines: Vec<&str> = after.lines().collect();
        let a = lines
            .iter()
            .position(|l| l.contains("alpha"))
            .expect("confirmed must show first hard line");
        let b = lines
            .iter()
            .position(|l| l.contains("beta"))
            .expect("confirmed must show second hard line");
        assert_ne!(
            a, b,
            "confirmed hard lines must render separately:\n{after}"
        );
        assert_eq!(h.state.display_height_for_row(0), Some(2));
        assert!(h.state.row_height_status(1).contains("顯示 2"));

        // 存量列高是地板：手動加高後不壓縮。
        h.state.workbook.sheets[0]
            .set_row_height(0, 4)
            .expect("stored row height");
        h.render();
        assert_eq!(h.state.display_height_for_row(0), Some(4));
    }

    #[test]
    fn hard_break_row_wraps_without_w_flag_and_does_not_spill() {
        let mut h = Harness::new(80, 20);
        put_text(&mut h, 0, 0, "0123456789ABCDEF\nsecond");
        h.state.workbook.sheets[0]
            .set_col_width(0, 10)
            .expect("narrow col");
        assert!(!h.state.wrap_enabled);
        h.render();
        let text = h.buffer_text();
        let lines: Vec<&str> = text.lines().collect();
        let head = lines
            .iter()
            .position(|l| l.contains("0123456789"))
            .unwrap_or_else(|| panic!("head must render:\n{text}"));
        let tail = lines
            .iter()
            .position(|l| l.contains("ABCDEF"))
            .unwrap_or_else(|| panic!("wrapped tail must render:\n{text}"));
        let second = lines
            .iter()
            .position(|l| l.contains("second"))
            .unwrap_or_else(|| panic!("hard-line tail must render:\n{text}"));
        assert_ne!(head, tail, "W off hard-break row must wrap:\n{text}");
        assert_ne!(head, second, "hard lines must render separately:\n{text}");
        assert!(
            !lines[head].contains("ABCDEF"),
            "hard-break row must not spill into the right column:\n{text}"
        );
        assert_eq!(h.state.display_height_for_row(0), Some(3));
    }

    #[test]
    fn ctrl_j_ignored_in_formula_buffer() {
        let mut h = Harness::new(80, 20);
        h.press(KeyCode::Char('i'));
        type_str(&mut h, "=1+1");
        h.press_with_mods(KeyCode::Char('j'), KeyModifiers::CONTROL);
        assert_eq!(editing(&h.state).text(), "=1+1");
        assert_eq!(
            h.state.status_message.as_deref(),
            Some("公式不支援格內換行")
        );
        assert_eq!(h.state.mode, Mode::Insert);
        // 一般 Enter 仍確認下移。
        h.press(KeyCode::Enter);
        assert_eq!(h.state.mode, Mode::Normal);
        assert_eq!(h.state.cursor_row, 1);
        assert!(h.state.workbook.sheets[0].get(0, 0).is_formula());
    }

    #[test]
    fn insert_owns_an_editor_and_every_exit_drops_it() {
        let mut h = Harness::new(80, 20);
        // 非 Insert 模式一律沒有編輯器。
        assert!(h.state.editor.is_none(), "Normal must not own an editor");
        h.press(KeyCode::Char('v'));
        assert_eq!(h.state.mode, Mode::Visual);
        assert!(h.state.editor.is_none(), "Visual must not own an editor");
        h.press(KeyCode::Esc);
        h.press(KeyCode::Char(':'));
        assert_eq!(h.state.mode, Mode::CommandLine);
        assert!(
            h.state.editor.is_none(),
            "CommandLine must not own an editor"
        );
        h.press(KeyCode::Esc);
        h.press(KeyCode::Char('/'));
        assert_eq!(h.state.mode, Mode::Search);
        assert!(h.state.editor.is_none(), "Search must not own an editor");
        h.press(KeyCode::Esc);

        // 每個進入路徑都建立編輯器，每個結束路徑都丟棄。
        h.press(KeyCode::Char('i'));
        assert_eq!(h.state.mode, Mode::Insert);
        assert!(h.state.editor.is_some(), "Insert must own an editor");
        h.press(KeyCode::Esc); // 確認停留。
        assert_eq!(h.state.mode, Mode::Normal);
        assert!(h.state.editor.is_none(), "Esc must drop the editor");

        h.press(KeyCode::Char('a'));
        assert!(h.state.editor.is_some());
        h.press(KeyCode::Enter); // 確認下移。
        assert!(h.state.editor.is_none(), "Enter must drop the editor");

        h.press(KeyCode::Char('i'));
        assert!(h.state.editor.is_some());
        h.press(KeyCode::Tab); // 確認右移。
        assert!(h.state.editor.is_none(), "Tab must drop the editor");

        h.press(KeyCode::Char('i'));
        assert!(h.state.editor.is_some());
        h.press_with_mods(KeyCode::Char('c'), KeyModifiers::CONTROL); // 取消。
        assert!(h.state.editor.is_none(), "Ctrl-C must drop the editor");

        // 貼上未確認的 `Esc` 取消整段。
        h.press(KeyCode::Char('i'));
        h.paste("x");
        assert!(h.state.editor.is_some());
        h.press(KeyCode::Esc);
        assert!(h.state.editor.is_none(), "paste Esc must drop the editor");

        // 尾端分隔符結束於 Normal；續段仍在 Insert。
        h.press(KeyCode::Char('i'));
        h.paste("x\n");
        assert_eq!(h.state.mode, Mode::Normal);
        assert!(h.state.editor.is_none(), "trailing separator ends Normal");
        h.press(KeyCode::Char('i'));
        h.paste("x\ny");
        assert_eq!(h.state.mode, Mode::Insert);
        assert!(h.state.editor.is_some(), "continued paste stays Insert");
        h.press(KeyCode::Esc);

        // vim 關閉時 Enter 進入 Insert 也建立編輯器。
        let mut off = Harness::new(80, 20);
        off.state.vim_enabled = false;
        off.press(KeyCode::Enter);
        assert_eq!(off.state.mode, Mode::Insert);
        assert!(off.state.editor.is_some());
        off.press(KeyCode::Esc);
        assert!(off.state.editor.is_none());
    }

    #[test]
    fn insert_up_down_home_end_and_join_lines() {
        let mut h = Harness::new(80, 20);
        put_text(&mut h, 0, 0, "ab\ncde\nf");
        h.press(KeyCode::Char('i'));
        h.press(KeyCode::End);
        assert_eq!(editing(&h.state).cursor(), 2);
        h.press(KeyCode::Down);
        assert_eq!(
            editing(&h.state).cursor(),
            5,
            "goal col 2 on cde -> index 5"
        );
        h.press(KeyCode::Down);
        assert_eq!(
            editing(&h.state).cursor(),
            8,
            "short last line clamps to end"
        );
        h.press(KeyCode::Up);
        assert_eq!(editing(&h.state).cursor(), 5);
        h.press(KeyCode::Home);
        assert_eq!(editing(&h.state).cursor(), 3);
        h.press(KeyCode::End);
        assert_eq!(
            editing(&h.state).cursor(),
            6,
            "End lands on the hard newline"
        );

        // 行首 Backspace 刪 `\n` 合併。
        h.press(KeyCode::Home);
        h.press(KeyCode::Backspace);
        assert_eq!(editing(&h.state).text(), "abcde\nf");
        assert_eq!(editing(&h.state).cursor(), 2);
        // 行尾 Delete 刪 `\n` 合併。
        h.press(KeyCode::End);
        assert_eq!(editing(&h.state).cursor(), 5);
        h.press(KeyCode::Delete);
        assert_eq!(editing(&h.state).text(), "abcdef");
        assert_eq!(editing(&h.state).cursor(), 5);

        // Ctrl-C 取消：還原原格。
        h.press_with_mods(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert_eq!(h.state.mode, Mode::Normal);
        assert_eq!(
            h.state.workbook.sheets[0].get(0, 0).value,
            crate::model::Value::Text("ab\ncde\nf".to_string())
        );
    }

    #[test]
    fn ctrl_j_newline_survives_tab_and_enter_confirms() {
        let mut h = Harness::new(80, 20);
        h.press(KeyCode::Char('i'));
        type_str(&mut h, "one");
        h.press_with_mods(KeyCode::Char('j'), KeyModifiers::CONTROL);
        type_str(&mut h, "two");
        // Tab 確認右移，換行保留。
        h.press(KeyCode::Tab);
        assert_eq!(h.state.mode, Mode::Normal);
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (0, 1));
        assert_eq!(
            h.state.workbook.sheets[0].get(0, 0).value,
            crate::model::Value::Text("one\ntwo".to_string())
        );
        // Enter 確認下移，換行保留。
        h.press(KeyCode::Char('i'));
        type_str(&mut h, "x");
        h.press_with_mods(KeyCode::Char('j'), KeyModifiers::CONTROL);
        type_str(&mut h, "y");
        h.press(KeyCode::Enter);
        assert_eq!(h.state.mode, Mode::Normal);
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (1, 1));
        assert_eq!(
            h.state.workbook.sheets[0].get(0, 1).value,
            crate::model::Value::Text("x\ny".to_string())
        );
    }

    #[test]
    fn alt_enter_is_ignored_after_rebind() {
        let mut h = Harness::new(80, 20);
        h.press(KeyCode::Char('i'));
        type_str(&mut h, "alpha");
        h.press_with_mods(KeyCode::Enter, KeyModifiers::ALT);
        assert_eq!(editing(&h.state).text(), "alpha");
        assert_eq!(editing(&h.state).cursor(), 5);
        assert_eq!(h.state.mode, Mode::Insert);
    }

    #[test]
    fn shift_enter_confirms_down_not_newline() {
        use crate::model::Value;
        let mut h = Harness::new(80, 20);
        h.press(KeyCode::Char('i'));
        type_str(&mut h, "alpha");
        h.press_with_mods(KeyCode::Enter, KeyModifiers::SHIFT);
        assert_eq!(h.state.mode, Mode::Normal);
        assert_eq!(
            h.state.workbook.sheets[0].get(0, 0).value,
            Value::Text("alpha".to_string())
        );
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (1, 0));
    }

    #[test]
    fn multiline_edit_scrolls_vertically_when_vis_capped() {
        let mut h = Harness::new(80, 10);
        let long = (0..10)
            .map(|i| format!("line{i}"))
            .collect::<Vec<_>>()
            .join("\n");
        put_text(&mut h, 0, 0, &long);
        h.press(KeyCode::Char('i'));
        h.press(KeyCode::End);
        for _ in 0..9 {
            h.press(KeyCode::Down);
        }
        h.render();
        let vis = h.state.viewport.lines;
        assert!(vis < 10, "test needs a capped height, vis={vis}");
        assert_eq!(h.state.display_height_for_row(0), Some(vis));
        let text = h.buffer_text();
        assert!(
            text.contains("line9"),
            "cursor hard line must stay visible:\n{text}"
        );
        assert!(
            !text.contains("line0"),
            "window must scroll past the first hard line:\n{text}"
        );
    }

    #[test]
    fn autofit_uses_longest_hard_line() {
        let mut h = Harness::new(80, 20);
        put_text(&mut h, 0, 0, "abc\ndefgh");
        h.press(KeyCode::Char('g'));
        h.press(KeyCode::Char('='));
        assert_eq!(h.state.workbook.sheets[0].col_width(0), 5);
    }

    #[test]
    fn insert_confirm_lands_value_and_moves_per_key() {
        use crate::model::Value;
        // Enter 確認下移。
        let mut h = Harness::new(80, 20);
        h.press(KeyCode::Char('i'));
        type_str(&mut h, "hello");
        h.press(KeyCode::Enter);
        assert_eq!(h.state.mode, Mode::Normal);
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (1, 0));
        assert_eq!(
            h.state.workbook.sheets[0].get(0, 0).value,
            Value::Text("hello".to_string())
        );
        assert_eq!(h.state.cell_display(0, 0), "hello");
        // Tab 確認右移。
        h.state.cursor_row = 0;
        h.state.cursor_col = 0;
        h.press(KeyCode::Char('i'));
        type_str(&mut h, "X");
        // 緩衝已有 hello，i 從文首進入故為 Xhello。
        h.press(KeyCode::Tab);
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (0, 1));
        assert_eq!(h.state.cell_display(0, 0), "Xhello");
        // Esc 確認停留。
        h.press(KeyCode::Char('i'));
        type_str(&mut h, "Z");
        let (r, c) = (h.state.cursor_row, h.state.cursor_col);
        h.press(KeyCode::Esc);
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (r, c));
        assert_eq!(h.state.mode, Mode::Normal);
    }

    #[test]
    fn four_types_end_to_end_display_and_memory() {
        use crate::model::Value;
        let mut h = Harness::new(80, 20);
        // string。
        h.press(KeyCode::Char('i'));
        type_str(&mut h, "hello");
        h.press(KeyCode::Esc);
        assert_eq!(
            h.state.workbook.sheets[0].get(0, 0).value,
            Value::Text("hello".to_string())
        );
        assert_eq!(h.state.cell_display(0, 0), "hello");
        // number。
        h.state.cursor_row = 1;
        h.press(KeyCode::Char('i'));
        type_str(&mut h, "42");
        h.press(KeyCode::Esc);
        assert_eq!(
            h.state.workbook.sheets[0].get(1, 0).value,
            Value::Number(42.0)
        );
        assert_eq!(h.state.cell_display(1, 0), "42");
        // bool。
        h.state.cursor_row = 2;
        h.press(KeyCode::Char('i'));
        type_str(&mut h, "TRUE");
        h.press(KeyCode::Esc);
        assert_eq!(
            h.state.workbook.sheets[0].get(2, 0).value,
            Value::Bool(true)
        );
        assert_eq!(h.state.cell_display(2, 0), "TRUE");
        // date。
        h.state.cursor_row = 3;
        h.press(KeyCode::Char('i'));
        type_str(&mut h, "2024-01-02");
        h.press(KeyCode::Esc);
        assert_eq!(
            h.state.workbook.sheets[0].get(3, 0).value,
            Value::Date("2024-01-02".to_string())
        );
        assert_eq!(h.state.cell_display(3, 0), "2024-01-02");
        // 重開仍在：以記憶體態為準（clone 後一致）。
        let wb = h.state.workbook.clone();
        assert_eq!(
            wb.sheets[0].get(0, 0).value,
            Value::Text("hello".to_string())
        );
        assert_eq!(wb.sheets[0].get(1, 0).value, Value::Number(42.0));
        // 渲染含四值 + Insert 標。
        h.state.cursor_row = 0;
        h.render();
        let text = h.buffer_text();
        assert!(text.contains("hello"), "must show text:\n{text}");
        assert!(text.contains("42"), "must show number:\n{text}");
        assert!(text.contains("TRUE"), "must show bool:\n{text}");
        assert!(text.contains("2024-01-02"), "must show date:\n{text}");
    }

    #[test]
    fn ctrl_c_cancels_and_restores_original() {
        let mut h = Harness::new(80, 20);
        put_text(&mut h, 0, 0, "orig");
        h.press(KeyCode::Char('i'));
        type_str(&mut h, "XXX");
        assert_eq!(editing(&h.state).text(), "XXXorig");
        let quit = h.press_with_mods(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert!(!quit, "Ctrl-C in Insert must not quit");
        assert_eq!(h.state.mode, Mode::Normal);
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (0, 0));
        assert_eq!(h.state.cell_display(0, 0), "orig");
        // 取消不落格：不標未存檔。
        assert!(!h.state.is_dirty(), "cancel must not mark unsaved");
    }

    #[test]
    fn insert_lands_value_and_esc_stays_enter_down_tab_right() {
        let mut h = Harness::new(80, 20);
        h.press(KeyCode::Char('i'));
        type_str(&mut h, "v");
        h.press(KeyCode::Esc);
        assert_eq!(h.state.mode, Mode::Normal);
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (0, 0));
        // 落格是真變更：未存檔由檔案內容比對得出。
        assert!(h.state.is_dirty(), "edit must mark unsaved");
        assert_eq!(h.state.cell_display(0, 0), "v");
        // Enter 下移。
        h.press(KeyCode::Char('i'));
        h.press(KeyCode::Enter);
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (1, 0));
        // Tab 右移。
        h.press(KeyCode::Char('i'));
        h.press(KeyCode::Tab);
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (1, 1));
    }

    #[test]
    fn formula_edit_recalcs_and_shows_values_in_harness() {
        // Seam 2 經 harness：公式落格即算、改源格連動（差分種子觸發閉包）。
        let mut h = Harness::new(80, 20);
        put_cell(&mut h, 0, 0, "1");
        put_cell(&mut h, 0, 1, "=A1+1");
        let n = engine_recalc(&mut h.state);
        assert!(n >= 1, "must eval at least B1, got {n}");
        assert_eq!(h.state.cell_display(0, 1), "2");
        // 改 A1=10（`a` 文尾進，緩衝 "1" + "0" = "10"）。
        h.state.cursor_row = 0;
        h.state.cursor_col = 0;
        h.press(KeyCode::Char('a'));
        h.press(KeyCode::Char('0'));
        h.press(KeyCode::Esc);
        assert_eq!(h.state.cell_display(0, 1), "11");
        h.render();
        let text = h.buffer_text();
        assert!(text.contains("11"), "grid must show recalced 11:\n{text}");
    }

    #[test]
    fn harness_incremental_does_not_degrade_to_full() {
        // 50 無關公式 + 2 格鏈：改鏈頭只算閉包（計數可觀測不退化全量）。
        use crate::model::Cell;
        let mut h = Harness::new(80, 20);
        for i in 0..50 {
            h.state.workbook.sheets[0]
                .set(i, 5, Cell::from_input(&format!("={}+1", i + 1000)))
                .expect("in-bounds");
        }
        put_cell(&mut h, 0, 0, "1");
        put_cell(&mut h, 1, 0, "=A1+1");
        put_cell(&mut h, 2, 0, "=A2+1");
        let full = engine_recalc(&mut h.state);
        assert!(full >= 52, "full must cover all, got {full}");
        // 改 A1=10 經提交接縫：差分只種 A1，重算閉包只有 A2/A3 鏈。
        let inc = edit_commit(&mut h, 0, 0, "10");
        assert_eq!(h.state.cell_display(2, 0), "12");
        assert!(
            inc.evaluated <= 2,
            "incremental must be <=2 (A2/A3), got {} (full {full})",
            inc.evaluated
        );
    }

    #[test]
    fn vim_off_enter_edits_and_esc_confirms_ctrl_c_cancels() {
        let mut h = Harness::new(80, 20);
        h.state.vim_enabled = false;
        put_text(&mut h, 0, 0, "AB");
        // vim 關閉時 i/a 不進 Insert。
        h.press(KeyCode::Char('i'));
        assert_eq!(h.state.mode, Mode::Normal);
        h.press(KeyCode::Char('a'));
        assert_eq!(h.state.mode, Mode::Normal);
        // Enter 文尾進入。
        h.press(KeyCode::Enter);
        assert_eq!(h.state.mode, Mode::Insert);
        assert_eq!(editing(&h.state).cursor(), 2);
        h.press(KeyCode::Char('Z'));
        h.press(KeyCode::Esc);
        assert_eq!(h.state.mode, Mode::Normal);
        assert_eq!(h.state.cell_display(0, 0), "ABZ");
        // Ctrl-C 取消。
        h.press(KeyCode::Enter);
        type_str(&mut h, "Q");
        h.press_with_mods(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert_eq!(h.state.cell_display(0, 0), "ABZ");
    }

    #[test]
    fn insert_shows_mode_and_editor_in_backend() {
        let mut h = Harness::new(80, 20);
        put_text(&mut h, 0, 0, "Hi");
        h.press(KeyCode::Char('a'));
        h.press(KeyCode::Char('!'));
        h.render();
        let text = h.buffer_text();
        assert!(text.contains("[I]"), "must show Insert mode:\n{text}");
        assert!(text.contains("Hi!"), "must show edit buffer:\n{text}");
    }

    #[test]
    fn insert_q_types_not_quit_and_normal_ctrl_c_quits() {
        let mut h = Harness::new(80, 20);
        h.press(KeyCode::Char('i'));
        let quit = h.press(KeyCode::Char('q'));
        assert!(!quit);
        assert_eq!(editing(&h.state).text(), "q");
        h.press(KeyCode::Esc);
        // #18 起 Normal 下 `q` 不再離開（改走 `:q`，dirty 則擋）。
        let quit2 = h.press(KeyCode::Char('q'));
        assert!(!quit2, "plain q must not quit after #18");
        let mut h2 = Harness::new(80, 20);
        let quit3 = h2.press_with_mods(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert!(quit3);
    }

    fn type_cmd(h: &mut Harness, s: &str) -> bool {
        // 前導 `:` 進命令列，逐字輸入，`Enter` 執行；回傳是否離開。
        h.press(KeyCode::Char(':'));
        assert_eq!(h.state.mode, Mode::CommandLine);
        for ch in s.chars() {
            h.press(KeyCode::Char(ch));
        }
        h.press(KeyCode::Enter)
    }

    fn tmp_xlsx(name: &str) -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("excel-rs-18-{nanos}-{name}"))
    }

    /// 把目前活頁簿存成未存檔基準（隔離 setup 直接改簿造成的差異）。
    fn save_baseline(h: &mut Harness) -> std::path::PathBuf {
        let path = tmp_xlsx("baseline.xlsx");
        h.state.file_path = Some(path.clone());
        h.state.save().expect("baseline save");
        assert!(!h.state.is_dirty(), "baseline must be clean");
        path
    }

    /// 在指定格以 Insert 緩衝輸入並確認，回傳該次提交統計。
    fn edit_commit(h: &mut Harness, row: usize, col: usize, text: &str) -> Commit {
        h.state.cursor_row = row;
        h.state.cursor_col = col;
        h.state.enter_insert(true);
        h.state.editor = Some(Editor::begin(text, true));
        h.state.mode = Mode::Insert;
        h.state.confirm_edit(0, 0)
    }

    #[test]
    fn colon_set_vim_switches_with_status_and_rejects_bad_arg() {
        let mut h = Harness::new(80, 20);
        assert!(h.state.vim_enabled);
        assert!(!type_cmd(&mut h, "set vim off"));
        assert!(!h.state.vim_enabled);
        assert_eq!(h.state.mode, Mode::Normal);
        assert!(
            h.state
                .status_message
                .as_deref()
                .is_some_and(|s| s.contains('關'))
        );
        // 關閉後 `:` 仍可進（重開逃生口）。
        assert!(!type_cmd(&mut h, "set vim on"));
        assert!(h.state.vim_enabled);
        // 壞參數：報錯不切。
        assert!(!type_cmd(&mut h, "set vim foo"));
        assert!(
            h.state
                .status_message
                .as_deref()
                .is_some_and(|s| s.contains("用法"))
        );
        assert!(h.state.vim_enabled);
        // 未知命令：報錯回 Normal。
        assert!(!type_cmd(&mut h, "zzz"));
        assert!(
            h.state
                .status_message
                .as_deref()
                .is_some_and(|s| s.contains("未知"))
        );
        assert_eq!(h.state.mode, Mode::Normal);
    }

    #[test]
    fn colon_esc_cancels_and_backspace_edits_buffer() {
        let mut h = Harness::new(80, 20);
        h.press(KeyCode::Char(':'));
        h.press(KeyCode::Char('q'));
        assert_eq!(h.state.cmd_text(), "q");
        h.press(KeyCode::Esc);
        assert_eq!(h.state.mode, Mode::Normal);
        assert_eq!(h.state.cmd_text(), "");
        // Backspace 刪字：`wq` 刪成 `w`，執行後存檔不斷手（不離開）。
        let path = tmp_xlsx("cancel.xlsx");
        h.state.file_path = Some(path.clone());
        h.press(KeyCode::Char(':'));
        for ch in ['w', 'q'] {
            h.press(KeyCode::Char(ch));
        }
        h.press(KeyCode::Backspace);
        assert_eq!(h.state.cmd_text(), "w");
        let quit = h.press(KeyCode::Enter);
        assert!(!quit);
        assert!(path.exists(), ":w must save even after backspace edit");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn colon_w_saves_and_q_guards_dirty_wq_quits() {
        // Seam 1 + Seam 3：`:w` 落盤可用 Excel 開（讀回驗值），`:q` dirty 擋。
        let mut h = Harness::new(80, 20);
        // 無檔名 `:w` 報錯不存。
        h.press(KeyCode::Char('i'));
        type_str(&mut h, "hello");
        h.press(KeyCode::Esc);
        assert!(h.state.is_dirty());
        assert!(!type_cmd(&mut h, "w"));
        assert!(
            h.state
                .status_message
                .as_deref()
                .is_some_and(|s| s.contains("檔名"))
        );
        assert!(h.state.is_dirty(), "failed save must stay dirty");
        // `:w <path>` 落盤，讀回值一致（Excel 可開 = calamine 可讀）。
        let path = tmp_xlsx("save.xlsx");
        let arg = format!("w {}", path.display());
        assert!(!type_cmd(&mut h, &arg));
        assert!(!h.state.is_dirty());
        assert!(
            h.state
                .status_message
                .as_deref()
                .is_some_and(|s| s.contains("已存檔"))
        );
        let back = crate::io::load_workbook(&path).expect("saved file must load");
        assert_eq!(
            back.sheets[0].get(0, 0).value.to_string(),
            "hello",
            "roundtrip value must match"
        );
        // 乾淨 `:q` 離開。
        assert!(type_cmd(&mut h, "q"));
        // 再改一格：`:q` 拒絕並提示，不離開。
        let mut h2 = Harness::new(80, 20);
        h2.state.file_path = Some(path.clone());
        h2.press(KeyCode::Char('i'));
        type_str(&mut h2, "v2");
        h2.press(KeyCode::Esc);
        assert!(!type_cmd(&mut h2, "q"));
        assert_eq!(h2.state.mode, Mode::Normal);
        assert!(
            h2.state
                .status_message
                .as_deref()
                .is_some_and(|s| s.contains(":w"))
        );
        // `:wq` 存檔離開，落盤為新值。
        assert!(type_cmd(&mut h2, "wq"));
        let back2 = crate::io::load_workbook(&path).expect("wq must save");
        assert_eq!(back2.sheets[0].get(0, 0).value.to_string(), "v2");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn colon_help_lists_commands_in_status() {
        let mut h = Harness::new(80, 20);
        assert!(!type_cmd(&mut h, "help"));
        assert_eq!(h.state.mode, Mode::Normal);
        let msg = h.state.status_message.clone().unwrap_or_default();
        for want in [":w", ":q", ":wq", ":help", "set vim", "/"] {
            assert!(msg.contains(want), "help must mention {want}, got: {msg}");
        }
        h.render();
        let text = h.buffer_text();
        let compact: String = text.chars().filter(|c| *c != ' ').collect();
        assert!(
            compact.contains(":wq") || text.contains(":wq"),
            "help must render in status bar:\n{text}"
        );
    }

    fn put_cell(h: &mut Harness, row: usize, col: usize, s: &str) {
        use crate::model::Cell;
        h.state.workbook.sheets[h.state.sheet]
            .set(row, col, Cell::from_input(s))
            .expect("in-bounds put");
    }

    #[test]
    fn visual_enter_expand_and_esc_resets() {
        use crate::vim::Mode;
        let mut h = Harness::new(80, 20);
        assert_eq!(h.state.mode, Mode::Normal);
        h.press(KeyCode::Char('v'));
        assert_eq!(h.state.mode, Mode::Visual);
        assert_eq!(h.state.anchor, Some((0, 0)));
        h.press(KeyCode::Char('l'));
        h.press(KeyCode::Char('j'));
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (1, 1));
        assert_eq!(h.state.selected_bounds(), (0, 0, 1, 1));
        assert_eq!(h.state.selection().normalized_bounds(), (0, 0, 1, 1));
        h.render();
        let text = h.buffer_text();
        assert!(text.contains("[V]"), "must show Visual:\n{text}");
        assert!(
            text.contains("A1:B2"),
            "status must show range A1:B2, got:\n{text}"
        );
        // Esc 回 Normal 且錨點清除。
        h.press(KeyCode::Esc);
        assert_eq!(h.state.mode, Mode::Normal);
        assert_eq!(h.state.anchor, None);
        assert_eq!(h.state.selected_bounds(), (1, 1, 1, 1));
    }

    #[test]
    fn second_v_in_visual_exits_selection() {
        // #55：Visual 下再按 v 退出選取：模式回 Normal、錨點清除。
        let mut h = Harness::new(80, 20);
        assert!(!h.press(KeyCode::Char('v')));
        assert_eq!(h.state.mode, Mode::Visual);
        assert_eq!(h.state.anchor, Some((0, 0)));
        assert!(!h.press(KeyCode::Char('v')), "second v must not leave app");
        assert_eq!(h.state.mode, Mode::Normal);
        assert_eq!(h.state.anchor, None);
    }

    #[test]
    fn visual_q_exits_selection_without_leaving_app() {
        // #55：Visual 下 q 只退出選取並回報不離開；後續 j 單步（無殘留前綴）。
        let mut h = Harness::new(80, 20);
        h.press(KeyCode::Char('v'));
        h.press(KeyCode::Char('l'));
        assert_eq!(h.state.mode, Mode::Visual);
        assert_eq!(h.state.anchor, Some((0, 0)));
        assert!(!h.press(KeyCode::Char('q')), "visual q must not leave app");
        assert_eq!(h.state.mode, Mode::Normal);
        assert_eq!(h.state.anchor, None);
        assert_eq!(h.state.cursor_a1(), "B1");
        h.press(KeyCode::Char('j'));
        assert_eq!(h.state.cursor_a1(), "B2");
        assert_eq!(h.state.selected_bounds(), (1, 1, 1, 1));
    }

    #[test]
    fn visual_ctrl_c_exits_selection_without_leaving_app() {
        // #55：Visual 下 Ctrl-C 退出選取且不離開。
        let mut h = Harness::new(80, 20);
        h.press(KeyCode::Char('v'));
        h.press(KeyCode::Char('l'));
        assert_eq!(h.state.mode, Mode::Visual);
        assert_eq!(h.state.anchor, Some((0, 0)));
        let leave = h.press_with_mods(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert!(!leave, "visual Ctrl-C must not leave app");
        assert_eq!(h.state.mode, Mode::Normal);
        assert_eq!(h.state.anchor, None);
        assert_eq!(h.state.cursor_a1(), "B1");
    }

    #[test]
    fn yank_paste_block_shifts_values_and_formula_refs() {
        // harness：框選→複製→貼上，值與公式參照偏移正確（#14 主驗收）。
        let mut h = Harness::new(80, 20);
        put_cell(&mut h, 0, 0, "1");
        put_cell(&mut h, 0, 1, "=A1");
        put_cell(&mut h, 1, 0, "2");
        put_cell(&mut h, 1, 1, "=A2");
        // v 框 A1:B2。
        h.press(KeyCode::Char('v'));
        h.press(KeyCode::Char('l'));
        h.press(KeyCode::Char('j'));
        assert_eq!(h.state.selected_bounds(), (0, 0, 1, 1));
        h.press(KeyCode::Char('y'));
        // 複製後復位 Normal 無殘留。
        assert_eq!(h.state.mode, crate::vim::Mode::Normal);
        assert_eq!(h.state.anchor, None);
        assert!(h.state.clipboard.is_some());
        // 移到 C3 貼上（delta +2,+2）。
        h.state.cursor_row = 2;
        h.state.cursor_col = 2;
        h.press(KeyCode::Char('p'));
        assert_eq!(h.state.cell_display(2, 2), "1");
        assert_eq!(h.state.cell_display(3, 2), "2");
        // 公式偏移：C3 格為 =C3？驗原文（B1(=A1)→D2(=C2)? 算 delta）。
        // 來源左上 A1(0,0) → 貼上左上 C3(2,2)，delta (2,2)：
        // B1(=A1)→D3(=C3)，B2(=A2)→D4(=C4)。
        let f1 = h.state.workbook.sheets[0].get(2, 3);
        assert_eq!(f1.formula.unwrap().as_str(), "=C3");
        let f2 = h.state.workbook.sheets[0].get(3, 3);
        assert_eq!(f2.formula.unwrap().as_str(), "=C4");
        // 貼上的公式由提交接縫的差分種子重算（不再有格旗標）。
        assert_eq!(h.state.cell_display(2, 3), "1");
        assert_eq!(h.state.cell_display(3, 3), "2");
        // 貼後仍 Normal 無錨點，剪貼簿保留可連貼。
        assert_eq!(h.state.anchor, None);
        assert!(h.state.clipboard.is_some());
        h.render();
        let text = h.buffer_text();
        assert!(text.contains("1"), "pasted value must render:\n{text}");
    }

    #[test]
    fn paste_unparseable_formula_keeps_text_and_warns_skipped() {
        // 語法外公式貼上後原文不變，並與結構調整共用 skipped 警示。
        let mut h = Harness::new(120, 20);
        put_cell(&mut h, 0, 0, "=SUMIF(A:A,A1,B:B)");
        h.press(KeyCode::Char('y'));
        h.state.cursor_row = 2;
        h.state.cursor_col = 1;
        h.press(KeyCode::Char('p'));
        assert_eq!(
            h.state.workbook.sheets[0]
                .get(2, 1)
                .formula
                .expect("pasted formula")
                .as_str(),
            "=SUMIF(A:A,A1,B:B)",
            "語法外公式原文不得被手寫 lexer 改寫"
        );
        let msg = h.state.status_message.clone().unwrap_or_default();
        assert!(
            msg.contains("已貼上 1 格") && msg.contains("1 條公式無法解析"),
            "狀態列須帶 skipped 尾註，實得 {msg}"
        );
        h.render();
        let text = h.buffer_text();
        assert!(
            compact(&text).contains(&compact(&msg)),
            "狀態列渲染須看見尾註:\n{text}"
        );
    }

    #[test]
    fn paste_reference_out_of_grid_becomes_bare_ref() {
        // 從 B1 貼到 A1（delta 0,-1）：=A1 的左移越界成裸 #REF!。
        let mut h = Harness::new(120, 20);
        put_cell(&mut h, 0, 1, "=A1");
        h.state.cursor_col = 1;
        h.press(KeyCode::Char('y'));
        h.state.cursor_col = 0;
        h.press(KeyCode::Char('p'));
        assert_eq!(
            h.state.workbook.sheets[0]
                .get(0, 0)
                .formula
                .expect("pasted formula")
                .as_str(),
            "=#REF!",
            "越界參照須成裸 #REF!，不得留下表前綴"
        );
        assert_eq!(h.state.cell_display(0, 0), "#REF!");
        let msg = h.state.status_message.clone().unwrap_or_default();
        assert!(
            msg.contains("已貼上 1 格") && !msg.contains("無法解析"),
            "合法公式不該警告，實得 {msg}"
        );
    }

    #[test]
    fn paste_recalcs_dependent_formula_from_diff() {
        // 既有公式指著貼上目標：陳舊由差分得出，重算閉包帶上依賴公式。
        let mut h = Harness::new(120, 20);
        put_cell(&mut h, 4, 0, "=C3+10");
        engine_recalc(&mut h.state);
        assert_eq!(h.state.cell_display(4, 0), "10");
        put_cell(&mut h, 0, 0, "1");
        h.state.yank();
        h.state.cursor_row = 2;
        h.state.cursor_col = 2;
        let pasted = h.state.paste();
        assert_eq!(h.state.cell_display(2, 2), "1");
        assert_eq!(
            h.state.cell_display(4, 0),
            "11",
            "被貼上位址的依賴公式須重算"
        );
        assert!(pasted.pushed, "貼上非空內容是真變更");
        assert!(
            pasted.evaluated >= 1,
            "差分種子須觸發依賴公式重算，實得 {}",
            pasted.evaluated
        );
    }

    #[test]
    fn cut_clears_source_and_paste_keeps_clipboard() {
        let mut h = Harness::new(80, 20);
        put_cell(&mut h, 0, 0, "x");
        put_cell(&mut h, 0, 1, "y");
        h.press(KeyCode::Char('v'));
        h.press(KeyCode::Char('l'));
        h.press(KeyCode::Char('d'));
        // 來源清空。
        assert_eq!(h.state.cell_display(0, 0), "");
        assert_eq!(h.state.cell_display(0, 1), "");
        assert_eq!(h.state.mode, crate::vim::Mode::Normal);
        assert_eq!(h.state.anchor, None);
        // 貼到次列。
        h.state.cursor_row = 1;
        h.state.cursor_col = 0;
        h.press(KeyCode::Char('p'));
        assert_eq!(h.state.cell_display(1, 0), "x");
        assert_eq!(h.state.cell_display(1, 1), "y");
    }

    #[test]
    fn single_cell_yank_cut_paste_without_visual() {
        // Normal 下 y/d/p 對單格生效。
        let mut h = Harness::new(80, 20);
        put_cell(&mut h, 0, 0, "solo");
        h.press(KeyCode::Char('y'));
        assert!(h.state.clipboard.is_some());
        h.state.cursor_col = 2;
        h.press(KeyCode::Char('p'));
        assert_eq!(h.state.cell_display(0, 2), "solo");
        // d 剪下單格。
        h.state.cursor_row = 0;
        h.state.cursor_col = 2;
        h.press(KeyCode::Char('d'));
        assert_eq!(h.state.cell_display(0, 2), "");
        h.state.cursor_col = 3;
        h.press(KeyCode::Char('p'));
        assert_eq!(h.state.cell_display(0, 3), "solo");
    }

    #[test]
    fn row_insert_delete_keeps_addresses_coherent() {
        let mut h = Harness::new(80, 20);
        put_cell(&mut h, 0, 0, "R1");
        put_cell(&mut h, 1, 0, "R2");
        put_cell(&mut h, 2, 0, "=A1");
        // `ri` 在第 2 列前插入（游標先到 (1,0)）。
        h.state.cursor_row = 1;
        h.press(KeyCode::Char('r'));
        assert!(h.state.pending_r);
        h.press(KeyCode::Char('i'));
        assert!(!h.state.pending_r);
        assert_eq!(h.state.cell_display(0, 0), "R1");
        assert_eq!(h.state.cell_display(1, 0), "");
        assert_eq!(h.state.cell_display(2, 0), "R2");
        // 公式 =A1 在插入後應為 =A1？原 (2,0)=A1 參照 (0,0)，插入點 1 在參照後？
        // 原 A3(=A1)：參照列 0 < 插入點 1 不移，格本身 2→3，故 (3,0) 仍 =A1。
        let f = h.state.workbook.sheets[0].get(3, 0);
        assert_eq!(f.formula.unwrap().as_str(), "=A1");
        // `rd` 刪剛插入的空列，位址回連貫。
        h.state.cursor_row = 1;
        h.press(KeyCode::Char('r'));
        h.press(KeyCode::Char('d'));
        assert_eq!(h.state.cell_display(1, 0), "R2");
        assert_eq!(h.state.mode, crate::vim::Mode::Normal);
        assert_eq!(h.state.anchor, None);
    }

    #[test]
    fn col_insert_delete_and_resize_via_keys() {
        let mut h = Harness::new(80, 20);
        put_cell(&mut h, 0, 0, "C1");
        put_cell(&mut h, 0, 1, "C2");
        // `ci` 在第 2 欄前插入。
        h.state.cursor_col = 1;
        h.press(KeyCode::Char('c'));
        assert!(h.state.pending_c);
        h.press(KeyCode::Char('i'));
        assert_eq!(h.state.cell_display(0, 0), "C1");
        assert_eq!(h.state.cell_display(0, 1), "");
        assert_eq!(h.state.cell_display(0, 2), "C2");
        // `cd` 刪空欄回連貫。
        h.state.cursor_col = 1;
        h.press(KeyCode::Char('c'));
        h.press(KeyCode::Char('d'));
        assert_eq!(h.state.cell_display(0, 1), "C2");
        // 調寬高：`>`/`<`/`+`/`-`。
        let w0 = h.state.workbook.sheets[0].col_width(1);
        h.state.cursor_col = 1;
        h.press(KeyCode::Char('>'));
        assert_eq!(h.state.workbook.sheets[0].col_width(1), w0 + 1);
        h.press(KeyCode::Char('<'));
        assert_eq!(h.state.workbook.sheets[0].col_width(1), w0);
        let h0 = h.state.workbook.sheets[0].row_height(0);
        h.state.cursor_row = 0;
        h.press(KeyCode::Char('+'));
        assert_eq!(h.state.workbook.sheets[0].row_height(0), h0 + 1);
        h.press(KeyCode::Char('-'));
        assert_eq!(h.state.workbook.sheets[0].row_height(0), h0);
        // 連續操作無殘留。
        assert_eq!(h.state.mode, crate::vim::Mode::Normal);
        assert_eq!(h.state.anchor, None);
        assert!(!h.state.pending_r && !h.state.pending_c && !h.state.pending_g);
    }

    /// 依序按 `g`、`=` 觸發自動適寬（#43）。
    fn press_autofit(h: &mut Harness) {
        h.press(KeyCode::Char('g'));
        h.press(KeyCode::Char('='));
    }

    #[test]
    fn autofit_normal_g_equals_fits_cursor_column_and_reports_width() {
        let mut h = Harness::new(80, 20);
        put_text(&mut h, 0, 0, "hello");
        put_text(&mut h, 500, 0, "abcdefghij");
        h.state.cursor_row = 0;
        h.state.cursor_col = 0;
        let saved = save_baseline(&mut h);
        press_autofit(&mut h);
        assert_eq!(h.state.workbook.sheets[0].col_width(0), 10);
        assert_eq!(h.state.status_message.as_deref(), Some("自動適寬 A → 10"));
        assert_eq!(h.state.undo_stack.len(), 1);
        assert_eq!(h.state.undo_stack[0].label, "自動適寬 A → 10");
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (0, 0));
        assert!(!h.state.is_dirty());
        assert_eq!(h.state.mode, Mode::Normal);
        assert!(!h.state.pending_g);
        assert_eq!(h.state.pending_count, None);
        h.render();
        assert!(
            compact(&status_text(&h)).contains("自動適寬A→10"),
            "status bar must report result:\n{}",
            status_text(&h)
        );
        let _ = std::fs::remove_file(&saved);
    }

    #[test]
    fn autofit_measures_formula_results_and_value_display_strings() {
        use crate::model::{Cell, CellError, Value};

        let mut h = Harness::new(100, 20);
        h.state.workbook.sheets[0]
            .set(
                0,
                0,
                Cell {
                    formula: Some("=1".into()),
                    value: Value::Number(123456.0),
                },
            )
            .unwrap();
        put_cell(&mut h, 0, 1, "2024-01-02");
        put_cell(&mut h, 0, 2, "12345");
        put_cell(&mut h, 0, 3, "TRUE");
        h.state.workbook.sheets[0]
            .set(
                0,
                4,
                Cell {
                    formula: None,
                    value: Value::Error(CellError::Div0),
                },
            )
            .unwrap();

        // 公式原文 `=1` 寬 2，但顯示結果 `123456` 寬 6 才是量測依據。
        for (col, width, name) in [
            (0, 6, "A"),
            (1, 10, "B"),
            (2, 5, "C"),
            (3, 4, "D"),
            (4, 7, "E"),
        ] {
            h.state.cursor_col = col;
            press_autofit(&mut h);
            assert_eq!(
                h.state.workbook.sheets[0].col_width(col),
                width,
                "{name} width must use display text"
            );
            assert_eq!(
                h.state.status_message.as_deref(),
                Some(format!("自動適寬 {name} → {width}").as_str())
            );
        }
    }

    #[test]
    fn autofit_uses_cjk_width_and_counts_spaces() {
        let mut h = Harness::new(100, 20);
        put_text(&mut h, 0, 0, "日本語");
        put_text(&mut h, 0, 1, "   ");
        put_text(&mut h, 0, 2, "  abc  ");

        for (col, width, name) in [(0, 6, "A"), (1, 4, "B"), (2, 7, "C")] {
            h.state.cursor_col = col;
            press_autofit(&mut h);
            assert_eq!(
                h.state.workbook.sheets[0].col_width(col),
                width,
                "{name} width must use display width"
            );
            assert_eq!(
                h.state.status_message.as_deref(),
                Some(format!("自動適寬 {name} → {width}").as_str())
            );
        }
    }

    #[test]
    fn autofit_empty_and_long_columns_are_exact_and_idempotent() {
        let mut h = Harness::new(100, 20);
        put_text(&mut h, 0, 0, &"x".repeat(300));
        h.state.workbook.sheets[0].set_col_width(1, 20).unwrap();
        put_text(&mut h, 0, 2, "");

        // 超長不封頂，只受欄寬型別上限約束。
        h.state.cursor_col = 0;
        press_autofit(&mut h);
        assert_eq!(h.state.workbook.sheets[0].col_width(0), 300);
        assert_eq!(h.state.status_message.as_deref(), Some("自動適寬 A → 300"));
        // 已適寬再按：狀態明示未變且不入 undo。
        press_autofit(&mut h);
        assert_eq!(h.state.workbook.sheets[0].col_width(0), 300);
        assert_eq!(h.state.status_message.as_deref(), Some("欄寬未變"));
        assert_eq!(h.state.undo_stack.len(), 1, "no-op must not push undo");

        // 完全沒有顯示文字的欄回預設 12（含空顯示文字格）。
        h.state.cursor_col = 1;
        press_autofit(&mut h);
        assert_eq!(h.state.workbook.sheets[0].col_width(1), 12);
        assert_eq!(h.state.status_message.as_deref(), Some("自動適寬 B → 12"));
        h.state.cursor_col = 2;
        press_autofit(&mut h);
        assert_eq!(h.state.workbook.sheets[0].col_width(2), 12);
        assert_eq!(h.state.status_message.as_deref(), Some("欄寬未變"));
        assert_eq!(h.state.undo_stack.len(), 2);
    }

    #[test]
    fn autofit_sparse_worksheet_is_noop_then_resets_preset_width() {
        // 稀疏表：遠端有格，游標欄完全沒有顯示文字，仍不得 panic。
        let mut h = Harness::new(100, 20);
        put_text(&mut h, 40, 5, "x");
        h.state.cursor_col = 0;
        press_autofit(&mut h);
        assert_eq!(h.state.workbook.sheets[0].col_width(0), 12);
        assert_eq!(h.state.status_message.as_deref(), Some("欄寬未變"));
        assert_eq!(h.state.undo_stack.len(), 0, "no-op must not push undo");

        // 已有非預設寬時，空欄 g= 應重設回 12 並留下一筆 undo。
        h.state.workbook.sheets[0].set_col_width(0, 20).unwrap();
        press_autofit(&mut h);
        assert_eq!(h.state.workbook.sheets[0].col_width(0), 12);
        assert_eq!(h.state.status_message.as_deref(), Some("自動適寬 A → 12"));
        assert_eq!(h.state.undo_stack.len(), 1);
        assert_eq!(h.state.undo_stack[0].label, "自動適寬 A → 12");
    }

    #[test]
    fn autofit_undo_restores_width_without_moving_cursor_or_flags() {
        let mut h = Harness::new(100, 20);
        put_text(&mut h, 0, 0, "abcdef");
        h.state.cursor_row = 5;
        h.state.cursor_col = 0;
        h.state.wrap_enabled = true;
        let saved = save_baseline(&mut h);
        press_autofit(&mut h);
        assert_eq!(h.state.workbook.sheets[0].col_width(0), 6);
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (5, 0));
        assert!(h.state.wrap_enabled, "auto-fit must not change wrap");
        assert!(!h.state.is_dirty(), "auto-fit must not set dirty");
        assert_eq!(h.state.undo_stack.len(), 1);

        h.press(KeyCode::Char('u'));
        assert_eq!(h.state.workbook.sheets[0].col_width(0), 12);
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (5, 0));
        assert!(h.state.wrap_enabled);
        assert!(!h.state.is_dirty());
        let _ = std::fs::remove_file(&saved);

        // 已存檔旗標為真時維持為真（不因適寬被清除）。
        let mut dirty = Harness::new(100, 20);
        put_text(&mut dirty, 0, 0, "abcdef");
        // 以真實編輯弄髒，不用手寫旗標。
        dirty.press(KeyCode::Char('i'));
        type_str(&mut dirty, "x");
        dirty.press(KeyCode::Esc);
        assert!(dirty.state.is_dirty(), "setup edit must dirty");
        press_autofit(&mut dirty);
        assert!(dirty.state.is_dirty(), "auto-fit must keep unsaved state");
    }

    #[test]
    fn autofit_discards_numeric_prefix_and_ignores_modified_second_key() {
        let mut h = Harness::new(100, 20);
        put_text(&mut h, 0, 0, "abcdefghij");
        press_digits(&mut h, "3");
        assert_eq!(h.state.pending_count, Some(3));
        press_autofit(&mut h);
        assert_eq!(h.state.workbook.sheets[0].col_width(0), 10);
        assert_eq!(h.state.pending_count, None);
        assert!(!h.state.pending_g);
        assert_eq!(h.state.undo_stack.len(), 1);
        assert_eq!(h.state.status_message.as_deref(), Some("自動適寬 A → 10"));

        // Ctrl/Alt 修飾的第二鍵不觸發，且裸 `=` 也不綁定。
        let mut modified = Harness::new(100, 20);
        put_text(&mut modified, 0, 0, "abcdefghij");
        modified.press(KeyCode::Char('g'));
        modified.press_with_mods(KeyCode::Char('='), KeyModifiers::CONTROL);
        modified.press(KeyCode::Char('g'));
        modified.press_with_mods(KeyCode::Char('='), KeyModifiers::ALT);
        modified.press(KeyCode::Char('='));
        assert_eq!(modified.state.workbook.sheets[0].col_width(0), 12);
        assert!(!modified.state.pending_g);
        assert_eq!(modified.state.undo_stack.len(), 0);
        assert_eq!(modified.state.status_message, None);
    }

    #[test]
    fn autofit_is_ignored_in_input_modes_and_when_vim_off() {
        let mut insert = Harness::new(100, 20);
        insert.press(KeyCode::Char('i'));
        insert.press(KeyCode::Char('='));
        assert_eq!(insert.state.mode, Mode::Insert);
        assert_eq!(editing(&insert.state).text(), "=");
        assert_eq!(insert.state.workbook.sheets[0].col_width(0), 12);
        assert_eq!(insert.state.undo_stack.len(), 0);

        let mut cmd = Harness::new(100, 20);
        cmd.press(KeyCode::Char(':'));
        cmd.press(KeyCode::Char('='));
        assert_eq!(cmd.state.mode, Mode::CommandLine);
        assert_eq!(cmd.state.cmd_text(), "=");
        assert_eq!(cmd.state.workbook.sheets[0].col_width(0), 12);
        assert_eq!(cmd.state.undo_stack.len(), 0);

        let mut search = Harness::new(100, 20);
        search.press(KeyCode::Char('/'));
        search.press(KeyCode::Char('='));
        assert_eq!(search.state.mode, Mode::Search);
        assert_eq!(search.state.cmd_text(), "=");
        assert_eq!(search.state.workbook.sheets[0].col_width(0), 12);
        assert_eq!(search.state.undo_stack.len(), 0);

        let mut off = Harness::new(100, 20);
        put_text(&mut off, 0, 0, "abcdefghij");
        off.state.vim_enabled = false;
        press_autofit(&mut off);
        assert_eq!(off.state.workbook.sheets[0].col_width(0), 12);
        assert!(!off.state.pending_g);
        assert_eq!(off.state.undo_stack.len(), 0);
        assert_eq!(off.state.status_message, None);
    }

    #[test]
    fn autofit_normal_changes_only_active_sheet() {
        let mut h = Harness::new(100, 20);
        h.state.add_sheet("Data");
        put_text(&mut h, 0, 0, "abcdefghij");
        h.state.switch_to_sheet(0);
        put_text(&mut h, 0, 0, "ab");
        put_text(&mut h, 0, 1, "abcdef");
        h.state.cursor_row = 0;
        h.state.cursor_col = 0;
        let undo_before = h.state.undo_stack.len();

        press_autofit(&mut h);

        assert_eq!(h.state.sheet, 0);
        assert_eq!(h.state.workbook.sheets[0].col_width(0), 4);
        assert_eq!(
            h.state.workbook.sheets[0].col_width(1),
            12,
            "normal g= must not fit neighboring columns"
        );
        assert_eq!(
            h.state.workbook.sheets[1].col_width(0),
            12,
            "inactive sheet must keep its width"
        );
        assert_eq!(h.state.status_message.as_deref(), Some("自動適寬 A → 4"));
        assert_eq!(
            h.state.undo_stack.len(),
            undo_before + 1,
            "g= must add exactly one undo entry"
        );
    }

    #[test]
    fn autofit_visual_fits_every_selected_column_in_one_undo() {
        let mut h = Harness::new(100, 20);
        put_text(&mut h, 0, 1, "b");
        put_text(&mut h, 0, 2, "cc");
        put_text(&mut h, 0, 3, "ddddddd");
        h.state.cursor_row = 0;
        h.state.cursor_col = 1;
        let saved = save_baseline(&mut h);
        h.press(KeyCode::Char('v'));
        h.press(KeyCode::Char('l'));
        h.press(KeyCode::Char('l'));
        assert_eq!(h.state.mode, Mode::Visual);
        assert_eq!(h.state.selected_bounds(), (0, 1, 0, 3));

        press_autofit(&mut h);

        // B、C、D 皆依各自整欄顯示文字適寬（短字取 MIN_COL_WIDTH）。
        assert_eq!(h.state.workbook.sheets[0].col_width(1), 4);
        assert_eq!(h.state.workbook.sheets[0].col_width(2), 4);
        assert_eq!(h.state.workbook.sheets[0].col_width(3), 7);
        assert_eq!(h.state.status_message.as_deref(), Some("自動適寬 3 欄"));
        assert_eq!(h.state.undo_stack.len(), 1, "multi-column fit is one undo");
        assert_eq!(h.state.undo_stack[0].label, "自動適寬 3 欄");
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (0, 3));
        assert_eq!(h.state.mode, Mode::Normal);
        assert_eq!(h.state.anchor, None);
        assert!(!h.state.pending_g);
        assert!(!h.state.is_dirty());

        h.render();
        assert!(
            compact(&status_text(&h)).contains("自動適寬3欄"),
            "status bar must report changed column count:\n{}",
            status_text(&h)
        );

        // 一次 undo 還原所有受影響欄寬。
        h.press(KeyCode::Char('u'));
        assert_eq!(h.state.workbook.sheets[0].col_width(1), 12);
        assert_eq!(h.state.workbook.sheets[0].col_width(2), 12);
        assert_eq!(h.state.workbook.sheets[0].col_width(3), 12);
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (0, 3));
        assert!(!h.state.is_dirty());
        let _ = std::fs::remove_file(&saved);
    }

    #[test]
    fn autofit_visual_measures_long_cells_outside_selected_rows() {
        let mut h = Harness::new(100, 20);
        put_text(&mut h, 0, 1, "b");
        put_text(&mut h, 0, 2, "cc");
        put_text(&mut h, 0, 3, "d");
        // 選取僅在第 0 列，但量測涵蓋整欄所有列。
        put_text(&mut h, 40, 1, "abcdefgh");
        put_text(&mut h, 200, 2, "0123456789");
        h.state.cursor_col = 1;
        h.press(KeyCode::Char('v'));
        h.press(KeyCode::Char('l'));
        h.press(KeyCode::Char('l'));
        assert_eq!(h.state.selected_bounds(), (0, 1, 0, 3));

        press_autofit(&mut h);

        assert_eq!(h.state.workbook.sheets[0].col_width(1), 8);
        assert_eq!(h.state.workbook.sheets[0].col_width(2), 10);
        assert_eq!(h.state.workbook.sheets[0].col_width(3), 4);
        assert_eq!(h.state.status_message.as_deref(), Some("自動適寬 3 欄"));
        assert_eq!(h.state.undo_stack.len(), 1);
    }

    #[test]
    fn autofit_visual_uses_single_column_status_when_only_one_changes() {
        let mut h = Harness::new(100, 20);
        put_text(&mut h, 0, 1, "b");
        put_text(&mut h, 0, 2, "cccccccc");
        put_text(&mut h, 0, 3, "d");
        // B、D 已適寬；選取三欄但只有 C 實際變動。
        h.state.workbook.sheets[0].set_col_width(1, 4).unwrap();
        h.state.workbook.sheets[0].set_col_width(3, 4).unwrap();
        h.state.cursor_col = 1;
        h.press(KeyCode::Char('v'));
        h.press(KeyCode::Char('l'));
        h.press(KeyCode::Char('l'));

        press_autofit(&mut h);

        assert_eq!(h.state.workbook.sheets[0].col_width(2), 8);
        assert_eq!(h.state.status_message.as_deref(), Some("自動適寬 C → 8"));
        assert_eq!(h.state.undo_stack.len(), 1);
        assert_eq!(h.state.undo_stack[0].label, "自動適寬 C → 8");
        h.press(KeyCode::Char('u'));
        assert_eq!(h.state.workbook.sheets[0].col_width(1), 4);
        assert_eq!(h.state.workbook.sheets[0].col_width(2), 12);
        assert_eq!(h.state.workbook.sheets[0].col_width(3), 4);
    }

    #[test]
    fn autofit_visual_exits_and_only_active_sheet_changes() {
        // Visual 無變更仍退出並清錨點。
        let mut visual_noop = Harness::new(100, 20);
        put_text(&mut visual_noop, 0, 0, "123456789012");
        visual_noop.press(KeyCode::Char('v'));
        press_autofit(&mut visual_noop);
        assert_eq!(visual_noop.state.workbook.sheets[0].col_width(0), 12);
        assert_eq!(
            visual_noop.state.status_message.as_deref(),
            Some("欄寬未變")
        );
        assert_eq!(visual_noop.state.mode, Mode::Normal);
        assert_eq!(visual_noop.state.anchor, None);
        assert_eq!(visual_noop.state.undo_stack.len(), 0);

        // 只量測／只改作用中工作表。
        let mut sheets = Harness::new(100, 20);
        sheets.state.add_sheet("Data");
        put_text(&mut sheets, 0, 1, "abcdefghij");
        put_text(&mut sheets, 0, 2, "123456789012345");
        sheets.state.switch_to_sheet(0);
        put_text(&mut sheets, 0, 1, "b");
        put_text(&mut sheets, 0, 2, "cc");
        put_text(&mut sheets, 0, 3, "dddddd");
        sheets.state.cursor_col = 1;
        sheets.press(KeyCode::Char('v'));
        sheets.press(KeyCode::Char('l'));
        sheets.press(KeyCode::Char('l'));
        press_autofit(&mut sheets);
        assert_eq!(sheets.state.sheet, 0);
        assert_eq!(sheets.state.workbook.sheets[0].col_width(1), 4);
        assert_eq!(sheets.state.workbook.sheets[0].col_width(2), 4);
        assert_eq!(sheets.state.workbook.sheets[0].col_width(3), 6);
        for col in 1..=3 {
            assert_eq!(
                sheets.state.workbook.sheets[1].col_width(col),
                12,
                "inactive sheet column {col} must keep its width"
            );
        }
        assert_eq!(sheets.state.cell_display(0, 2), "cc");
    }

    #[test]
    fn autofit_keeps_cursor_visible_after_large_width_increase() {
        let mut h = Harness::new(80, 20);
        put_text(&mut h, 0, 30, &"y".repeat(200));
        h.state.cursor_row = 0;
        h.state.cursor_col = 30;
        h.render();
        press_autofit(&mut h);
        assert_eq!(h.state.workbook.sheets[0].col_width(30), 200);
        // 視窗在下一幀推導：先 render 再斷言 autofit 後的游標欄可見。
        h.render();
        assert!(
            h.state.cursor_col >= h.state.viewport.left
                && h.state.cursor_col < h.state.viewport.left + h.state.viewport.cols.max(1),
            "cursor column must stay visible: left={} cols={}",
            h.state.viewport.left,
            h.state.viewport.cols
        );
    }

    #[test]
    fn help_overlay_lists_autofit_with_cursor_or_selection_description() {
        let mut h = Harness::new(120, 80);
        h.press(KeyCode::Char('?'));
        assert!(h.state.help_visible);
        h.render();
        let text = h.buffer_text();
        let line = text
            .lines()
            .find(|l| {
                let c = compact(l);
                c.contains("g=") && c.contains("自動適寬")
            })
            .unwrap_or_else(|| panic!("help must list g= auto-fit:\n{text}"));
        let line = compact(line);
        assert!(
            line.contains("游標欄或選取欄依顯示文字適寬"),
            "g= description must cover cursor column or selection:\n{text}"
        );
        assert!(
            line.contains("需Vim開啟"),
            "g= must be marked Vim-required:\n{text}"
        );
    }

    #[test]
    fn multiple_ops_leave_no_anchor_or_mode_residue() {
        let mut h = Harness::new(80, 20);
        put_cell(&mut h, 0, 0, "a");
        // v→y→移→p→d→p 連續。
        h.press(KeyCode::Char('v'));
        h.press(KeyCode::Char('y'));
        assert_eq!(h.state.anchor, None);
        h.press(KeyCode::Char('l'));
        h.press(KeyCode::Char('p'));
        assert_eq!(h.state.anchor, None);
        h.press(KeyCode::Char('v'));
        h.press(KeyCode::Char('l'));
        h.press(KeyCode::Char('d'));
        assert_eq!(h.state.anchor, None);
        h.press(KeyCode::Char('p'));
        assert_eq!(h.state.mode, crate::vim::Mode::Normal);
        assert_eq!(h.state.anchor, None);
        assert!(!h.state.pending_g && !h.state.pending_r && !h.state.pending_c);
        // r 前綴被他鍵取消不殘留。
        h.press(KeyCode::Char('r'));
        assert!(h.state.pending_r);
        h.press(KeyCode::Char('j'));
        assert!(!h.state.pending_r);
        assert_eq!(h.state.cursor_row, 1);
    }

    #[test]
    fn row_col_insert_below_right_via_ro_co() {
        // `ro` 下插、`co` 右插（與 `ri`/`ci` 對稱，補驗收）。
        let mut h = Harness::new(80, 20);
        put_cell(&mut h, 0, 0, "R1");
        put_cell(&mut h, 1, 0, "R2");
        h.state.cursor_row = 0;
        h.press(KeyCode::Char('r'));
        h.press(KeyCode::Char('o'));
        assert_eq!(h.state.cell_display(0, 0), "R1");
        assert_eq!(h.state.cell_display(1, 0), "");
        assert_eq!(h.state.cell_display(2, 0), "R2");
        put_cell(&mut h, 0, 0, "C1");
        // 清表重測欄：回到單列情境。
        let mut h2 = Harness::new(80, 20);
        put_cell(&mut h2, 0, 0, "C1");
        put_cell(&mut h2, 0, 1, "C2");
        h2.state.cursor_col = 0;
        h2.press(KeyCode::Char('c'));
        h2.press(KeyCode::Char('o'));
        assert_eq!(h2.state.cell_display(0, 0), "C1");
        assert_eq!(h2.state.cell_display(0, 1), "");
        assert_eq!(h2.state.cell_display(0, 2), "C2");
        assert_eq!(h2.state.mode, crate::vim::Mode::Normal);
        assert_eq!(h2.state.anchor, None);
    }

    #[test]
    fn visual_motions_beyond_hjkl_expand_and_vim_off_blocks_visual() {
        // Visual 下 gg/G/0/$ 亦展開（hjkl 外）。
        let mut h = Harness::new(80, 20);
        h.state.cursor_row = 5;
        h.state.cursor_col = 5;
        h.press(KeyCode::Char('v'));
        h.press(KeyCode::Char('g'));
        h.press(KeyCode::Char('g'));
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (0, 5));
        assert_eq!(h.state.selected_bounds(), (0, 5, 5, 5));
        h.press(KeyCode::Esc);
        // vim 關閉時 v 不進 Visual。
        h.state.vim_enabled = false;
        h.press(KeyCode::Char('v'));
        assert_eq!(h.state.mode, crate::vim::Mode::Normal);
        assert_eq!(h.state.anchor, None);
    }

    #[test]
    fn sheets_e2e_create_rename_switch_cross_formula() {
        // #16 主驗收：建表→改名→切表→跨表公式求值端到端。
        use crate::model::Cell;
        let mut h = Harness::new(80, 20);
        assert_eq!(h.state.workbook.sheet_count(), 1);
        // 建表 Data 並切過去。
        h.state.add_sheet("Data");
        assert_eq!(h.state.workbook.sheet_count(), 2);
        assert_eq!(h.state.sheet, 1);
        h.state.workbook.sheets[1]
            .set(0, 0, Cell::from_input("10"))
            .unwrap();
        // 改名 Data→Nums（跨表前綴跟著改）。
        h.state.rename_sheet(1, "Nums");
        assert_eq!(h.state.workbook.sheets[1].name, "Nums");
        // 切回首表，跨表公式求值。
        h.state.switch_to_sheet(0);
        assert_eq!(h.state.sheet, 0);
        h.state.workbook.sheets[0]
            .set(0, 1, Cell::from_input("=Nums!A1*2"))
            .unwrap();
        let n = engine_recalc(&mut h.state);
        assert!(n >= 1, "cross-sheet must eval, got {n}");
        assert_eq!(h.state.cell_display(0, 1), "20");
        // `gt` 下一表（含切表狀態可見）。
        h.press(KeyCode::Char('g'));
        assert!(h.state.pending_g);
        h.press(KeyCode::Char('t'));
        assert_eq!(h.state.sheet, 1);
        assert!(!h.state.pending_g);
        h.render();
        let text = h.buffer_text();
        assert!(
            text.contains("Nums"),
            "buffer must show sheet Nums:\n{text}"
        );
        assert!(
            text.contains("[1/2]") || text.contains("2/2") || text.contains("Nums!"),
            "buffer must show sheet position:\n{text}"
        );
        // `gT` 上一表回首表。
        h.press(KeyCode::Char('g'));
        h.press(KeyCode::Char('T'));
        assert_eq!(h.state.sheet, 0);
        h.render();
        let text2 = h.buffer_text();
        assert!(
            text2.contains("Sheet1"),
            "buffer must show Sheet1:\n{text2}"
        );
        assert!(
            text2.contains("20"),
            "grid must show cross value 20:\n{text2}"
        );
    }

    #[test]
    fn gt_g_t_wrap_and_vim_off_and_visual_exit() {
        let mut h = Harness::new(80, 20);
        h.state.add_sheet("B");
        h.state.add_sheet("C");
        assert_eq!(h.state.workbook.sheet_count(), 3);
        h.state.switch_to_sheet(2);
        // 末表 `gt` 環繞到首表。
        h.press(KeyCode::Char('g'));
        h.press(KeyCode::Char('t'));
        assert_eq!(h.state.sheet, 0);
        // 首表 `gT` 環繞到末表。
        h.press(KeyCode::Char('g'));
        h.press(KeyCode::Char('T'));
        assert_eq!(h.state.sheet, 2);
        // Visual 中切表退 Visual 回 Normal。
        h.press(KeyCode::Char('v'));
        assert_eq!(h.state.mode, crate::vim::Mode::Visual);
        h.press(KeyCode::Char('g'));
        h.press(KeyCode::Char('t'));
        assert_eq!(h.state.sheet, 0);
        assert_eq!(h.state.mode, crate::vim::Mode::Normal);
        assert_eq!(h.state.anchor, None);
        // vim 關閉時 `g` 不進前綴，`gt` 不切表。
        h.state.vim_enabled = false;
        h.state.switch_to_sheet(0);
        h.press(KeyCode::Char('g'));
        assert!(!h.state.pending_g);
        h.press(KeyCode::Char('t'));
        assert_eq!(h.state.sheet, 0);
    }

    #[test]
    fn sheet_name_violations_report_via_status() {
        let mut h = Harness::new(80, 20);
        h.state.add_sheet("Data");
        // 空名 / 禁字元 / 重名大小寫不同皆拒絕並報錯。
        h.state.add_sheet("");
        assert!(
            h.state
                .status_message
                .as_deref()
                .is_some_and(|s| s.contains("非法"))
        );
        assert_eq!(h.state.workbook.sheet_count(), 2);
        h.state.add_sheet("A:B");
        assert!(
            h.state
                .status_message
                .as_deref()
                .is_some_and(|s| s.contains("非法"))
        );
        h.state.add_sheet("data");
        assert!(
            h.state
                .status_message
                .as_deref()
                .is_some_and(|s| s.contains("非法"))
        );
        h.state.rename_sheet(0, "");
        assert!(
            h.state
                .status_message
                .as_deref()
                .is_some_and(|s| s.contains("非法"))
        );
        assert_eq!(h.state.workbook.sheets[0].name, "Sheet1");
        h.state.rename_sheet(0, "x/y");
        assert!(
            h.state
                .status_message
                .as_deref()
                .is_some_and(|s| s.contains("非法"))
        );
        h.state.rename_sheet(0, "DATA");
        assert!(
            h.state
                .status_message
                .as_deref()
                .is_some_and(|s| s.contains("非法"))
        );
        // 越界切表報錯不切。
        h.state.switch_to_sheet(9);
        assert_eq!(h.state.sheet, 1);
        assert!(
            h.state
                .status_message
                .as_deref()
                .is_some_and(|s| s.contains("不存在"))
        );
    }

    #[test]
    fn sheet_limit_and_delete_ref_to_error_without_panic() {
        use crate::model::{Cell, MAX_SHEETS};
        let mut h = Harness::new(80, 20);
        for i in 2..=MAX_SHEETS {
            h.state.add_sheet(format!("S{i}"));
        }
        assert_eq!(h.state.workbook.sheet_count(), MAX_SHEETS);
        h.state.add_sheet("Overflow");
        assert!(
            h.state
                .status_message
                .as_deref()
                .is_some_and(|s| s.contains("超過上限") || s.contains("32"))
        );
        assert_eq!(h.state.workbook.sheet_count(), MAX_SHEETS);
        // 跨表參照後刪表轉 `#REF!` 不 panic（含重繪）。
        let mut h2 = Harness::new(80, 20);
        h2.state.add_sheet("Data");
        h2.state.workbook.sheets[1]
            .set(0, 0, Cell::from_input("5"))
            .unwrap();
        h2.state.switch_to_sheet(0);
        h2.state.workbook.sheets[0]
            .set(0, 1, Cell::from_input("=Data!A1"))
            .unwrap();
        engine_recalc(&mut h2.state);
        assert_eq!(h2.state.cell_display(0, 1), "5");
        h2.state.delete_sheet(1);
        assert_eq!(h2.state.workbook.sheet_count(), 1);
        assert_eq!(h2.state.sheet, 0);
        assert_eq!(h2.state.cell_display(0, 1), "#REF!");
        h2.render();
        let text = h2.buffer_text();
        assert!(
            text.contains("#REF!"),
            "deleted ref must render #REF!:\n{text}"
        );
        // 末表不可刪。
        h2.state.delete_sheet(0);
        assert_eq!(h2.state.workbook.sheet_count(), 1);
        assert!(
            h2.state
                .status_message
                .as_deref()
                .is_some_and(|s| s.contains("最後") || s.contains("不可"))
        );
        h2.render();
    }

    #[test]
    fn move_sheet_remaps_active_and_keeps_values() {
        use crate::model::Cell;
        let mut h = Harness::new(80, 20);
        h.state.add_sheet("B");
        h.state.add_sheet("C");
        h.state.workbook.sheets[0]
            .set(0, 0, Cell::from_input("a"))
            .unwrap();
        h.state.workbook.sheets[1]
            .set(0, 0, Cell::from_input("b"))
            .unwrap();
        h.state.workbook.sheets[2]
            .set(0, 0, Cell::from_input("c"))
            .unwrap();
        h.state.switch_to_sheet(0);
        h.state.move_sheet(0, 2);
        assert_eq!(
            h.state
                .workbook
                .sheets
                .iter()
                .map(|s| s.name.clone())
                .collect::<Vec<_>>(),
            vec!["B".to_string(), "C".to_string(), "Sheet1".to_string()]
        );
        // 作用中跟著被搬的表走（0→2）。
        assert_eq!(h.state.sheet, 2);
        assert_eq!(h.state.workbook.sheets[2].get(0, 0).value.to_string(), "a");
        // 越界重排報錯。
        h.state.move_sheet(0, 9);
        assert!(
            h.state
                .status_message
                .as_deref()
                .is_some_and(|s| !s.is_empty())
        );
        h.render();
    }

    #[test]
    fn ctrl_alt_o_toggles_vim_and_flips_key_semantics_with_fallback() {
        use crossterm::event::{KeyCode, KeyModifiers};
        let both = KeyModifiers::CONTROL | KeyModifiers::ALT;
        let mut h = Harness::new(80, 20);
        assert!(h.state.vim_enabled);

        // vim 開：hjkl 動，Enter 無 modal 動作。
        h.press(KeyCode::Char('l'));
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (0, 1));
        h.press(KeyCode::Enter);
        assert_eq!(h.state.mode, crate::vim::Mode::Normal);

        // Ctrl-Alt-O 關閉（不離開主迴圈）。
        let quit = h.press_with_mods(KeyCode::Char('o'), both);
        assert!(!quit);
        assert!(!h.state.vim_enabled);
        assert!(
            h.state
                .status_message
                .as_deref()
                .is_some_and(|s| s.contains('關'))
        );
        h.render();
        let off_text = h.buffer_text();
        assert!(
            off_text.contains("vim:off"),
            "status must show vim:off:\n{off_text}"
        );

        // 關閉後整組翻轉：vim 鍵一律無動作。
        let (r, c) = (h.state.cursor_row, h.state.cursor_col);
        for code in [
            KeyCode::Char('h'),
            KeyCode::Char('j'),
            KeyCode::Char('k'),
            KeyCode::Char('l'),
            KeyCode::Char('g'),
            KeyCode::Char('G'),
            KeyCode::Char('0'),
            KeyCode::Char('$'),
            KeyCode::Char('w'),
            KeyCode::Char('b'),
            KeyCode::Char('i'),
            KeyCode::Char('a'),
            KeyCode::Char('v'),
            KeyCode::Char('n'),
            KeyCode::Char('/'),
            KeyCode::Char('中'),
        ] {
            h.press(code);
        }
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (r, c));
        assert_eq!(h.state.mode, crate::vim::Mode::Normal);

        // fallback 路徑：方向鍵仍動、Enter 進編輯、Esc 確認停留。
        h.press(KeyCode::Right);
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (r, c + 1));
        h.press(KeyCode::Enter);
        assert_eq!(h.state.mode, crate::vim::Mode::Insert);
        h.press(KeyCode::Esc);
        assert_eq!(h.state.mode, crate::vim::Mode::Normal);
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (r, c + 1));

        // Ctrl-Alt-O 重開：語義翻回。
        h.press_with_mods(KeyCode::Char('o'), both);
        assert!(h.state.vim_enabled);
        assert!(
            h.state
                .status_message
                .as_deref()
                .is_some_and(|s| s.contains('開'))
        );
        h.press(KeyCode::Char('h'));
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (r, c));
        h.render();
        let on_text = h.buffer_text();
        assert!(
            on_text.contains("vim:on"),
            "status must show vim:on:\n{on_text}"
        );
        // Visual 中關閉：退回 Normal 無殘留（無 modal 保證）。
        h.press(KeyCode::Char('v'));
        assert_eq!(h.state.mode, crate::vim::Mode::Visual);
        h.press_with_mods(KeyCode::Char('o'), both);
        assert!(!h.state.vim_enabled);
        assert_eq!(h.state.mode, crate::vim::Mode::Normal);
        assert_eq!(h.state.anchor, None);
    }

    fn type_search(h: &mut Harness, s: &str) {
        // 前導 `/` 進搜尋，逐字輸入，`Enter` 執行。
        h.press(KeyCode::Char('/'));
        assert_eq!(h.state.mode, Mode::Search);
        for ch in s.chars() {
            h.press(KeyCode::Char(ch));
        }
        h.press(KeyCode::Enter);
        assert_eq!(h.state.mode, Mode::Normal);
    }

    #[test]
    fn slash_search_jumps_and_n_n_walk_with_wrap() {
        let mut h = Harness::new(80, 20);
        put_cell(&mut h, 0, 0, "apple");
        put_cell(&mut h, 0, 1, "banana");
        put_cell(&mut h, 0, 2, "apple pie");
        put_cell(&mut h, 1, 0, "cherry");
        put_cell(&mut h, 1, 1, "apple");
        h.state.cursor_row = 0;
        h.state.cursor_col = 1; // 從 B1 往後找，首命中應為 C1。
        type_search(&mut h, "apple");
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (0, 2));
        assert!(
            h.state
                .status_message
                .as_deref()
                .is_some_and(|s| s.contains("2/3"))
        );
        // `n` 前走：B2 → 繞回 A1。
        h.press(KeyCode::Char('n'));
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (1, 1));
        h.press(KeyCode::Char('n'));
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (0, 0));
        // `N` 後走：B2。
        h.press(KeyCode::Char('N'));
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (1, 1));
        h.render();
        let text = h.buffer_text();
        assert!(text.contains("B2"), "status must follow to B2:\n{text}");
    }

    #[test]
    fn search_miss_hints_without_jumping_and_n_without_query_hints() {
        let mut h = Harness::new(80, 20);
        put_cell(&mut h, 0, 0, "apple");
        // 無命中：提示不跳。
        type_search(&mut h, "zzz");
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (0, 0));
        assert!(
            h.state
                .status_message
                .as_deref()
                .is_some_and(|s| s.contains("無命中"))
        );
        // 無查詢 `n`：提示不跳。
        let mut h2 = Harness::new(80, 20);
        h2.press(KeyCode::Char('n'));
        assert_eq!((h2.state.cursor_row, h2.state.cursor_col), (0, 0));
        assert!(
            h2.state
                .status_message
                .as_deref()
                .is_some_and(|s| s.contains("無搜尋"))
        );
        // vim 關閉：`/` 與 `n` 皆無動作。
        h2.state.vim_enabled = false;
        h2.press(KeyCode::Char('/'));
        assert_eq!(h2.state.mode, Mode::Normal);
        h2.press(KeyCode::Char('N'));
        assert_eq!((h2.state.cursor_row, h2.state.cursor_col), (0, 0));
    }

    #[test]
    fn search_esc_cancels_and_keeps_prior_cursor() {
        let mut h = Harness::new(80, 20);
        put_cell(&mut h, 2, 2, "target");
        h.press(KeyCode::Char('/'));
        assert_eq!(h.state.mode, Mode::Search);
        for ch in "targ".chars() {
            h.press(KeyCode::Char(ch));
        }
        h.press(KeyCode::Esc);
        assert_eq!(h.state.mode, Mode::Normal);
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (0, 0));
        assert!(h.state.search_query.is_none());
    }

    #[test]
    fn cmdline_and_search_input_render_with_prefix() {
        let mut h = Harness::new(80, 20);
        h.press(KeyCode::Char(':'));
        h.press(KeyCode::Char('w'));
        assert_eq!(h.state.mode, Mode::CommandLine);
        h.render();
        let text = h.buffer_text();
        assert!(text.contains(":w"), "status must show :w input:\n{text}");
        h.press(KeyCode::Esc);
        h.press(KeyCode::Char('/'));
        h.press(KeyCode::Char('a'));
        assert_eq!(h.state.mode, Mode::Search);
        h.render();
        let text2 = h.buffer_text();
        assert!(text2.contains("/a"), "status must show /a input:\n{text2}");
        h.press(KeyCode::Esc);
    }

    #[test]
    fn dirty_marker_shows_until_saved() {
        let mut h = Harness::new(80, 20);
        h.render();
        assert!(
            !h.buffer_text().contains("[+]"),
            "clean buffer must not mark"
        );
        h.press(KeyCode::Char('i'));
        type_str(&mut h, "x");
        h.press(KeyCode::Esc);
        h.render();
        assert!(
            h.buffer_text().contains("[+]"),
            "dirty buffer must mark [+]"
        );
        let path = tmp_xlsx("marker.xlsx");
        h.state.file_path = Some(path.clone());
        assert!(!type_cmd(&mut h, "w"));
        h.render();
        assert!(
            !h.buffer_text().contains("[+]"),
            "saved buffer must clear mark"
        );
        let _ = std::fs::remove_file(&path);
    }

    // ── #19 Undo/Redo 與錯誤呈現（Seam 1 harness 主驗收） ──

    #[test]
    fn edit_undo_redo_roundtrip_via_u_ctrl_r() {
        // 編輯→undo→值還原→redo→值回來（含 `u` / `Ctrl-R` 鍵）。
        let mut h = Harness::new(80, 20);
        assert!(h.state.undo_stack.is_empty());
        assert!(h.state.redo_stack.is_empty());
        // 編輯 A1=hello（`i` 文首進，`Esc` 確認停留）。
        h.press(KeyCode::Char('i'));
        type_str(&mut h, "hello");
        h.press(KeyCode::Esc);
        assert_eq!(h.state.cell_display(0, 0), "hello");
        assert_eq!(h.state.undo_stack.len(), 1);
        assert!(h.state.redo_stack.is_empty());
        // `u` 復原：值還原為空。
        h.press(KeyCode::Char('u'));
        assert_eq!(h.state.cell_display(0, 0), "");
        assert!(h.state.undo_stack.is_empty());
        assert_eq!(h.state.redo_stack.len(), 1);
        assert!(
            h.state
                .status_message
                .as_deref()
                .is_some_and(|s| s.contains("復原"))
        );
        h.render();
        let undo_text = h.buffer_text();
        let undo_compact: String = undo_text.chars().filter(|c| *c != ' ').collect();
        assert!(
            undo_compact.contains("復原"),
            "status must show undo:\n{undo_text}"
        );
        // `Ctrl-R` 重做：值回來。
        h.press_with_mods(KeyCode::Char('r'), KeyModifiers::CONTROL);
        assert_eq!(h.state.cell_display(0, 0), "hello");
        assert_eq!(h.state.undo_stack.len(), 1);
        assert!(h.state.redo_stack.is_empty());
        assert!(
            h.state
                .status_message
                .as_deref()
                .is_some_and(|s| s.contains("重做"))
        );
        // 新操作清空 redo：undo 後再編輯，redo 棧清空。
        h.press(KeyCode::Char('u'));
        assert_eq!(h.state.redo_stack.len(), 1);
        h.press(KeyCode::Char('i'));
        type_str(&mut h, "new");
        h.press(KeyCode::Esc);
        assert_eq!(h.state.cell_display(0, 0), "new");
        assert!(h.state.redo_stack.is_empty(), "new op must clear redo");
        // 空棧 undo/redo 報錯可見（不 panic）。
        let mut h2 = Harness::new(80, 20);
        h2.press(KeyCode::Char('u'));
        assert!(
            h2.state
                .status_message
                .as_deref()
                .is_some_and(|s| s.contains("無可復原"))
        );
        h2.press_with_mods(KeyCode::Char('r'), KeyModifiers::CONTROL);
        assert!(
            h2.state
                .status_message
                .as_deref()
                .is_some_and(|s| s.contains("無可重做"))
        );
    }

    #[test]
    fn typing_mid_input_does_not_push_until_confirm() {
        // 輸入中途不入棧：Insert 內打字不推，取消不留步，確認才一步。
        let mut h = Harness::new(80, 20);
        h.press(KeyCode::Char('i'));
        assert_eq!(h.state.mode, Mode::Insert);
        type_str(&mut h, "AB");
        assert!(h.state.undo_stack.is_empty(), "typing must not push");
        // Insert 內 `u` 為輸入字非復原。
        h.press(KeyCode::Char('u'));
        assert_eq!(editing(&h.state).text(), "ABu");
        assert!(h.state.undo_stack.is_empty());
        // Ctrl-C 取消：原文保留且不入棧。
        h.press_with_mods(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert_eq!(h.state.mode, Mode::Normal);
        assert_eq!(h.state.cell_display(0, 0), "");
        assert!(h.state.undo_stack.is_empty(), "cancel must not push");
        assert!(!h.state.is_dirty(), "cancel must not mark unsaved");
        // 確認才一步：兩次確認兩步。
        h.press(KeyCode::Char('i'));
        type_str(&mut h, "x");
        h.press(KeyCode::Esc);
        assert_eq!(h.state.undo_stack.len(), 1);
        h.press(KeyCode::Char('i'));
        type_str(&mut h, "y");
        h.press(KeyCode::Esc);
        assert_eq!(h.state.cell_display(0, 0), "yx");
        assert_eq!(h.state.undo_stack.len(), 2);
        // no-op 確認不入棧（同值再確認）。
        h.press(KeyCode::Char('i'));
        h.press(KeyCode::Esc);
        assert_eq!(h.state.undo_stack.len(), 2, "no-op must not push");
    }

    #[test]
    fn confirm_unchanged_formula_still_moves_without_history() {
        // 未改公式原文的確認是 no-op，但游標移動照舊（與非公式同值確認一致）。
        let mut h = Harness::new(80, 20);
        let first = edit_commit(&mut h, 0, 0, "=1+1");
        assert!(first.pushed);
        assert_eq!(h.state.cell_display(0, 0), "2");
        let undo_before = h.state.undo_stack.len();
        let dirty_before = h.state.is_dirty();

        for (drow, dcol, want_row, want_col) in [(1, 0, 1, 0), (0, 1, 0, 1)] {
            h.state.cursor_row = 0;
            h.state.cursor_col = 0;
            h.state.enter_insert(true);
            assert_eq!(editing(&h.state).text(), "=1+1");
            let committed = h.state.confirm_edit(drow, dcol);
            assert!(!committed.pushed, "unchanged formula is a no-op");
            assert_eq!(
                committed.evaluated, 0,
                "unchanged formula exits before the seam"
            );
            assert_eq!(committed.circ, 0);
            assert_eq!(
                (h.state.cursor_row, h.state.cursor_col),
                (want_row, want_col),
                "confirm direction must still apply"
            );
            assert_eq!(h.state.undo_stack.len(), undo_before);
            assert_eq!(h.state.is_dirty(), dirty_before);
        }

        // 非公式同值確認走 early no-op，也要照樣移動。
        edit_commit(&mut h, 2, 0, "keep");
        let undo_before = h.state.undo_stack.len();
        let dirty_before = h.state.is_dirty();
        h.state.cursor_row = 2;
        h.state.cursor_col = 0;
        h.state.enter_insert(true);
        let committed = h.state.confirm_edit(1, 0);
        assert!(!committed.pushed);
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (3, 0));
        assert_eq!(h.state.undo_stack.len(), undo_before);
        assert_eq!(h.state.is_dirty(), dirty_before);
    }

    #[test]
    fn undo_ring_drops_oldest_beyond_100() {
        // 100 步環形：105 步後最早丟棄，undo 100 步回到第 5 步態。
        let mut h = Harness::new(80, 20);
        for i in 0..105 {
            h.state.cursor_row = 0;
            h.state.cursor_col = 0;
            h.state.enter_insert(true);
            h.state.editor = Some(Editor::begin(&format!("v{i}"), true));
            h.state.mode = Mode::Insert;
            h.state.confirm_edit(0, 0);
        }
        assert_eq!(h.state.undo_stack.len(), super::UNDO_DEPTH);
        assert_eq!(h.state.cell_display(0, 0), "v104");
        // undo 100 步：回到 v4（前 5 步已丟棄，v0..v4 不可回）。
        for _ in 0..100 {
            h.state.undo();
        }
        assert_eq!(h.state.cell_display(0, 0), "v4");
        assert!(h.state.undo_stack.is_empty());
        assert_eq!(h.state.redo_stack.len(), 100);
        // 再 undo 報錯（已到底）。
        h.state.undo();
        assert!(
            h.state
                .status_message
                .as_deref()
                .is_some_and(|s| s.contains("無可復原"))
        );
        // redo 100 步回到 v104。
        for _ in 0..100 {
            h.state.redo();
        }
        assert_eq!(h.state.cell_display(0, 0), "v104");
    }

    #[test]
    fn structural_and_formula_undo_keep_addresses_coherent() {
        // 結構操作（增刪列欄/表）與公式變更皆可 undo 不錯位。
        let mut h = Harness::new(80, 20);
        put_cell(&mut h, 0, 0, "1");
        put_cell(&mut h, 0, 1, "=A1+1");
        engine_recalc(&mut h.state);
        assert_eq!(h.state.cell_display(0, 1), "2");
        // 清歷史，以公式變更為第一步（避免 setup 污染）。
        h.state.undo_stack.clear();
        h.state.redo_stack.clear();
        // 公式源變更：A1 1→10，B1 2→11。
        h.state.cursor_row = 0;
        h.state.cursor_col = 0;
        h.press(KeyCode::Char('a'));
        h.press(KeyCode::Char('0'));
        h.press(KeyCode::Esc);
        assert_eq!(h.state.cell_display(0, 0), "10");
        assert_eq!(h.state.cell_display(0, 1), "11");
        // undo：兩格同回，不錯位。
        h.press(KeyCode::Char('u'));
        assert_eq!(h.state.cell_display(0, 0), "1");
        assert_eq!(h.state.cell_display(0, 1), "2");
        h.press_with_mods(KeyCode::Char('r'), KeyModifiers::CONTROL);
        assert_eq!(h.state.cell_display(0, 1), "11");
        // 列插入 undo：上方插入使公式跟著移，undo 不錯位回來。
        // `ri` 在第 1 列前插入（游標先到 (0,0)）。
        h.state.cursor_row = 0;
        h.state.cursor_col = 0;
        h.press(KeyCode::Char('r'));
        h.press(KeyCode::Char('i'));
        // 插入後：舊 A1(10)→A2，舊 B1(=A1+1)→B2(=A2+1)=11。
        assert_eq!(h.state.cell_display(0, 0), "");
        assert_eq!(h.state.cell_display(1, 0), "10");
        assert_eq!(h.state.cell_display(1, 1), "11");
        let f_shifted = h.state.workbook.sheets[0].get(1, 1);
        assert_eq!(f_shifted.formula.unwrap().as_str(), "=A2+1");
        h.press(KeyCode::Char('u'));
        assert_eq!(h.state.cell_display(0, 0), "10");
        assert_eq!(h.state.cell_display(0, 1), "11");
        let f_back = h.state.workbook.sheets[0].get(0, 1);
        assert_eq!(f_back.formula.unwrap().as_str(), "=A1+1");
        // 欄刪除 undo。
        h.state.cursor_col = 1;
        h.press(KeyCode::Char('c'));
        h.press(KeyCode::Char('d'));
        assert_eq!(h.state.cell_display(0, 1), "");
        h.press(KeyCode::Char('u'));
        assert_eq!(h.state.cell_display(0, 1), "11");
        // 加表 undo：表數回來。
        let n0 = h.state.workbook.sheet_count();
        h.state.add_sheet("Tmp");
        assert_eq!(h.state.workbook.sheet_count(), n0 + 1);
        h.state.undo();
        assert_eq!(h.state.workbook.sheet_count(), n0);
        h.state.redo();
        assert_eq!(h.state.workbook.sheet_count(), n0 + 1);
        // 改名 undo：名與跨表公式同回。
        h.state.workbook.sheets[0]
            .set(2, 0, crate::model::Cell::from_input("=Tmp!A1"))
            .unwrap();
        engine_recalc(&mut h.state);
        h.state.undo_stack.clear();
        h.state.redo_stack.clear();
        h.state.rename_sheet(n0, "Renamed");
        assert_eq!(h.state.workbook.sheets[n0].name, "Renamed");
        assert_eq!(
            h.state.workbook.sheets[0]
                .get(2, 0)
                .formula
                .unwrap()
                .as_str(),
            "=Renamed!A1"
        );
        h.state.undo();
        assert_eq!(h.state.workbook.sheets[n0].name, "Tmp");
        assert_eq!(
            h.state.workbook.sheets[0]
                .get(2, 0)
                .formula
                .unwrap()
                .as_str(),
            "=Tmp!A1",
            "undo 須把名稱與改寫後的跨表前綴一起還原"
        );
        // 刪表 undo：表與值同回。
        h.state.delete_sheet(n0);
        assert_eq!(h.state.workbook.sheet_count(), n0);
        h.state.undo();
        assert_eq!(h.state.workbook.sheet_count(), n0 + 1);
        assert_eq!(h.state.workbook.sheets[n0].name, "Tmp");
        // 剪下/貼上 undo。
        h.state.switch_to_sheet(0);
        h.state.cursor_row = 0;
        h.state.cursor_col = 0;
        h.press(KeyCode::Char('d'));
        assert_eq!(h.state.cell_display(0, 0), "");
        h.press(KeyCode::Char('u'));
        assert_eq!(h.state.cell_display(0, 0), "10");
    }

    #[test]
    fn user_errors_surface_in_status_and_log() {
        // 錯誤一律 status bar 一行 + log 檔：壞公式、IO 失敗、命名違規。
        let dir = std::env::temp_dir().join(format!(
            "excel-rs-log-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let prev = std::env::var("XDG_DATA_HOME").ok();
        // SAFETY: 單測行程內設 env；並行他測僅多寫幾行 log，不影響斷言。
        unsafe { std::env::set_var("XDG_DATA_HOME", &dir) };
        let log_p = super::log_path();
        // 壞公式：`=1/0` 落格即 status + log。
        let mut h = Harness::new(80, 20);
        h.press(KeyCode::Char('i'));
        type_str(&mut h, "=1/0");
        h.press(KeyCode::Esc);
        assert_eq!(h.state.cell_display(0, 0), "#DIV/0!");
        let msg = h.state.status_message.clone().unwrap_or_default();
        assert!(
            msg.contains("公式錯誤") && msg.contains("#DIV/0!"),
            "bad formula must surface, got: {msg}"
        );
        h.render();
        let text = h.buffer_text();
        assert!(text.contains("#DIV/0!"), "grid must show #DIV/0!:\n{text}");
        // IO 失敗：`:w` 無檔名報錯。
        assert!(!type_cmd(&mut h, "w"));
        let msg2 = h.state.status_message.clone().unwrap_or_default();
        assert!(
            msg2.contains("檔名"),
            "io failure must surface, got: {msg2}"
        );
        // IO 失敗：存到不可寫路徑亦報錯。
        h.state.file_path = Some(dir.join("no-such-dir").join("x.xlsx"));
        let save_res = h.state.save();
        assert!(save_res.is_err());
        h.state.report_error(save_res.unwrap_err());
        // 命名違規：空名/禁字元。
        h.state.add_sheet("");
        let msg3 = h.state.status_message.clone().unwrap_or_default();
        assert!(msg3.contains("非法"), "bad name must surface, got: {msg3}");
        h.state.add_sheet("a/b");
        let msg4 = h.state.status_message.clone().unwrap_or_default();
        assert!(msg4.contains("非法"), "bad name must surface, got: {msg4}");
        // log 檔含三類錯誤各一行以上。
        let log_text = std::fs::read_to_string(&log_p).unwrap_or_default();
        assert!(
            log_text.contains("#DIV/0!"),
            "log must contain bad formula, got:\n{log_text}"
        );
        assert!(
            log_text.contains("檔名") || log_text.contains("失敗"),
            "log must contain io failure, got:\n{log_text}"
        );
        assert!(
            log_text.contains("非法"),
            "log must contain bad name, got:\n{log_text}"
        );
        // 狀態列渲染含錯誤（一行）。
        h.render();
        let rendered = h.buffer_text();
        let compact: String = rendered.chars().filter(|c| *c != ' ').collect();
        assert!(
            compact.contains("非法"),
            "status bar must render error:\n{rendered}"
        );
        // 結構調整 skipped：狀態列尾註 + log 一行。
        put_cell(&mut h, 0, 1, "=SUMIF(A:A,A1,B:B)");
        h.state.insert_row_at(0);
        let msg_skip = h.state.status_message.clone().unwrap_or_default();
        assert!(
            msg_skip.contains("未改寫") && msg_skip.contains('1'),
            "skipped 須上狀態列，實得 {msg_skip}"
        );
        let log_text = std::fs::read_to_string(&log_p).unwrap_or_default();
        assert!(
            log_text.contains("WARN") && log_text.contains("1 條公式無法解析"),
            "skipped 須寫 log，got:\n{log_text}"
        );
        // 還原 env。
        unsafe {
            if let Some(v) = prev {
                std::env::set_var("XDG_DATA_HOME", v);
            } else {
                std::env::remove_var("XDG_DATA_HOME");
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn help_overlay_opens_in_normal_with_header_and_nav_entries() {
        // #21：Normal 下 `?` 開啟一覽，畫面含三欄標頭與 hjkl/gg/G。
        let mut h = Harness::new(80, 20);
        assert!(!h.state.help_visible);
        h.press(KeyCode::Char('?'));
        assert!(h.state.help_visible, "Normal ? must open help overlay");
        h.render();
        let text = h.buffer_text();
        let compact: String = text.chars().filter(|c| *c != ' ').collect();
        for want in ["按鍵", "動作", "說明"] {
            assert!(
                compact.contains(want),
                "help must show header {want}:\n{text}"
            );
        }
        assert!(text.contains("hjkl"), "help must list hjkl:\n{text}");
        assert!(text.contains("gg"), "help must list gg:\n{text}");
        assert!(text.contains('G'), "help must list G:\n{text}");
        assert!(
            text.contains('|'),
            "help must render three-col separator |:\n{text}"
        );
        // 全螢幕覆蓋：底層狀態列標記被遮住。
        assert!(
            !text.contains("[N]") && !text.contains("[V]"),
            "help must cover grid status line:\n{text}"
        );
    }

    #[test]
    fn help_overlay_close_clears_first_frame_without_remnants() {
        // #74：關閉說明覆蓋後的第一幀須與主迴圈同策全量重繪；舊 harness 只在
        // 覆蓋可見時清除，關閉後首幀會留下說明文字（diff 只覆寫有畫到的格）。
        // A2 放寬字元：正常畫面的寬字元尾格會被 diff 跳過，若未清除覆蓋前的
        // 緩衝，尾格會留下說明列的「導」字（寬字元殘影）。
        let mut h = Harness::new(80, 20);
        put_text(&mut h, 1, 0, "你");
        h.press(KeyCode::Char('?'));
        assert!(h.state.help_visible);
        h.render();
        let open = h.buffer_text();
        assert!(
            compact(&open).contains(&compact(crate::vim::HELP_TITLE)),
            "help overlay must render its title while open:\n{open}"
        );

        h.press(KeyCode::Esc);
        assert!(!h.state.help_visible);
        h.render();
        let text = h.buffer_text();
        let compact_text = compact(&text);

        // 獨立基準：同尺寸、同狀態的乾淨 harness 首幀；殘影會使兩者不同。
        let mut baseline = Harness::new(80, 20);
        put_text(&mut baseline, 1, 0, "你");
        baseline.render();
        assert_eq!(
            text,
            baseline.buffer_text(),
            "first frame after closing help must be fully repainted:\n{text}"
        );
        for remnant in [crate::vim::HELP_TITLE, crate::vim::VIM_REQUIRED] {
            assert!(
                !compact_text.contains(&compact(remnant)),
                "first frame after closing help must not keep {remnant:?}:\n{text}"
            );
        }
        assert!(
            !text.contains("hjkl"),
            "first frame after closing help must not keep help entries:\n{text}"
        );
        // 舊 harness 的寬字元尾格殘影：A2「你」的下一格會留著說明列的「導」。
        assert!(
            !text.contains('導'),
            "wide-character trailing cell must not retain help text:\n{text}"
        );
        assert!(
            text.contains("[N]"),
            "restored frame must show the status line:\n{text}"
        );
    }

    #[test]
    fn help_overlay_opens_in_visual_and_closes_back_to_cursor_without_quit() {
        // #21：Visual 下 `?` 也能開啟；Esc/?/q 皆關閉且回到原游標，q 不離開主迴圈。
        let mut h = Harness::new(80, 20);
        h.press(KeyCode::Char('v'));
        h.press(KeyCode::Char('l'));
        h.press(KeyCode::Char('j'));
        assert_eq!(h.state.mode, Mode::Visual);
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (1, 1));
        let anchor = h.state.anchor;
        assert_eq!(anchor, Some((0, 0)));

        h.press(KeyCode::Char('?'));
        assert!(h.state.help_visible, "Visual ? must open help");
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (1, 1));

        h.press(KeyCode::Esc);
        assert!(!h.state.help_visible, "Esc must close help");
        assert_eq!(h.state.mode, Mode::Visual);
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (1, 1));
        assert_eq!(h.state.anchor, anchor);

        h.press(KeyCode::Char('?'));
        assert!(h.state.help_visible);
        h.press(KeyCode::Char('?'));
        assert!(!h.state.help_visible, "? must close help");
        assert_eq!(h.state.mode, Mode::Visual);
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (1, 1));
        assert_eq!(h.state.anchor, anchor);

        h.press(KeyCode::Char('?'));
        assert!(h.state.help_visible);
        let quit = h.press(KeyCode::Char('q'));
        assert!(!quit, "q closing help must not quit main loop");
        assert!(!h.state.help_visible, "q must close help");
        assert_eq!(h.state.mode, Mode::Visual);
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (1, 1));
        assert_eq!(h.state.anchor, anchor);

        // Normal 下 q 關閉同樣不離開，且游標原位。
        h.press(KeyCode::Esc);
        assert_eq!(h.state.mode, Mode::Normal);
        h.state.cursor_row = 4;
        h.state.cursor_col = 2;
        h.press(KeyCode::Char('?'));
        assert!(h.state.help_visible);
        let quit2 = h.press(KeyCode::Char('q'));
        assert!(!quit2, "q closing help in Normal must not quit");
        assert!(!h.state.help_visible);
        assert_eq!(h.state.mode, Mode::Normal);
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (4, 2));
    }

    #[test]
    fn help_overlay_toggle_is_readonly() {
        // #21：一覽唯讀，不改活頁簿、工作表、游標、錨點與未存檔狀態。
        let mut h = Harness::new(80, 20);
        put_cell(&mut h, 0, 0, "v");
        // 以真實編輯弄髒（A2），不用手寫旗標；A1 保留給下方內容斷言。
        h.state.cursor_row = 1;
        h.press(KeyCode::Char('i'));
        type_str(&mut h, "dirty");
        h.press(KeyCode::Esc);
        assert!(h.state.is_dirty(), "setup edit must dirty");
        h.state.cursor_row = 2;
        h.state.cursor_col = 3;
        let wb = h.state.workbook.clone();
        let sheet = h.state.sheet;
        let anchor = h.state.anchor;
        let undo_len = h.state.undo_stack.len();

        h.press(KeyCode::Char('?'));
        assert!(h.state.help_visible);
        // 一覽內移動鍵不動游標（其餘鍵忽略）。
        h.press(KeyCode::Char('l'));
        h.press(KeyCode::Char('j'));
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (2, 3));
        h.render();
        let text = h.buffer_text();
        assert!(
            text.contains("hjkl"),
            "help must render while open:\n{text}"
        );

        h.press(KeyCode::Esc);
        assert!(!h.state.help_visible);
        assert_eq!(h.state.workbook, wb, "help must not mutate workbook");
        assert_eq!(h.state.sheet, sheet, "help must not switch sheet");
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (2, 3));
        assert_eq!(h.state.anchor, anchor);
        assert!(h.state.is_dirty(), "help must not clear dirty flag");
        assert_eq!(h.state.undo_stack.len(), undo_len);
        assert_eq!(h.state.cell_display(0, 0), "v");

        // 乾淨態開關不誤設髒。
        let mut h2 = Harness::new(80, 20);
        assert!(!h2.state.is_dirty());
        h2.press(KeyCode::Char('?'));
        assert!(h2.state.help_visible);
        h2.press(KeyCode::Char('q'));
        assert!(!h2.state.help_visible);
        assert!(!h2.state.is_dirty(), "help must not dirty a clean buffer");
    }

    #[test]
    fn help_overlay_shows_six_groups_combos_and_vim_markers() {
        // #22 主切面：一覽呈現六群全量條目，含組合鍵與 Vim 標註。
        // 高終端機容納全量（捲動為 #23，小高度截斷屬預期）。
        let mut h = Harness::new(100, 80);
        h.press(KeyCode::Char('?'));
        assert!(h.state.help_visible);
        h.render();
        let text = h.buffer_text();
        let compact: String = text.chars().filter(|c| *c != ' ').collect();
        // 三欄標頭（沿 #21 手法，去空白後比對寬字元）。
        for want in ["按鍵", "動作", "說明"] {
            assert!(
                compact.contains(want),
                "help must show header {want}:\n{text}"
            );
        }
        // 六群標題全量。
        for g in [
            "Normal 導覽",
            "Visual 與剪貼結構",
            "Insert",
            "命令列與搜尋輸入",
            "全域",
            "命令區",
        ] {
            let nospace: String = g.chars().filter(|c| *c != ' ').collect();
            assert!(
                text.contains(g) || compact.contains(nospace.as_str()),
                "help must show group {g}:\n{text}"
            );
        }
        // 組合鍵兩鍵序列。
        for k in ["gg", "gt", "ri", "ro", "rd", "ci", "co", "cd"] {
            assert!(text.contains(k), "help must list combo {k}:\n{text}");
        }
        // Vim 標註代表字串（兩種皆須出現；寬字元佔 2 欄，去空白後比對）。
        assert!(
            text.contains("需 Vim") || compact.contains("需Vim"),
            "help must mark 需 Vim 開啟:\n{text}"
        );
        assert!(
            compact.contains("開關無關"),
            "help must mark 開關無關:\n{text}"
        );
        // 命令區代表條目。
        for k in [":w", ":q", ":wq", "set vim", "/"] {
            assert!(text.contains(k), "help command zone must list {k}:\n{text}");
        }
        assert!(
            text.contains('|'),
            "help must render col separator |:\n{text}"
        );
    }

    #[test]
    fn help_overlay_scrolls_with_jk_arrows_and_clamps() {
        // #23：小高度下 j/k/↑/↓ 改變可見條目，頂底超界夾取不 panic。
        let mut h = Harness::new(80, 10);
        h.press(KeyCode::Char('?'));
        assert!(h.state.help_visible);
        h.render();
        let top_text = h.buffer_text();
        // 同偏移重繪必須穩定（除錯用：若此斷言失敗，渲染層有殘留）。
        h.render();
        assert_eq!(top_text, h.buffer_text(), "double render must be stable");
        assert!(top_text.contains("hjkl"), "top must show hjkl:\n{top_text}");
        // j 下滾一列，畫面必變。
        h.press(KeyCode::Char('j'));
        h.render();
        let scrolled = h.buffer_text();
        assert_ne!(top_text, scrolled, "j must change visible help entries");
        // k 回頂。
        h.press(KeyCode::Char('k'));
        h.render();
        assert_eq!(top_text, h.buffer_text(), "k must scroll back to top");
        // 方向鍵同理。
        h.press(KeyCode::Down);
        h.render();
        assert_ne!(top_text, h.buffer_text(), "Down must scroll");
        h.press(KeyCode::Up);
        h.render();
        assert_eq!(top_text, h.buffer_text(), "Up must scroll back");
        // 頂部超界夾取不 panic，仍停頂。
        for _ in 0..10 {
            h.press(KeyCode::Char('k'));
            h.press(KeyCode::Up);
        }
        h.render();
        assert_eq!(top_text, h.buffer_text(), "top clamp must stay");
        // 底部超界夾取不 panic，到底顯示命令區。
        for _ in 0..200 {
            h.press(KeyCode::Char('j'));
        }
        h.render();
        let bottom = h.buffer_text();
        assert!(bottom.contains(":wq"), "bottom must show :wq:\n{bottom}");
        h.press(KeyCode::Char('j'));
        h.press(KeyCode::Down);
        h.render();
        assert_eq!(bottom, h.buffer_text(), "bottom clamp must stay");
    }

    #[test]
    fn help_overlay_half_page_and_resize_reclamps() {
        // #23：半頁鍵翻半頁，縮放視窗後重夾取不 panic。
        let mut h = Harness::new(80, 12);
        h.press(KeyCode::Char('?'));
        h.render();
        let top = h.buffer_text();
        h.press_with_mods(KeyCode::Char('d'), KeyModifiers::CONTROL);
        h.render();
        let half = h.buffer_text();
        assert_ne!(top, half, "Ctrl-D must half-page scroll");
        h.press_with_mods(KeyCode::Char('u'), KeyModifiers::CONTROL);
        h.render();
        assert_eq!(top, h.buffer_text(), "Ctrl-U must scroll back");
        // 到底後放大：重夾取不 panic，畫面仍合法。
        for _ in 0..200 {
            h.press(KeyCode::Char('j'));
        }
        h.render();
        assert!(h.buffer_text().contains(":wq"));
        h.resize(80, 30);
        h.render();
        let enlarged = h.buffer_text();
        assert!(
            enlarged.contains('|'),
            "enlarged help must render:\n{enlarged}"
        );
        // 再縮小：仍可捲且不 panic。
        h.resize(80, 10);
        h.render();
        let shrunk = h.buffer_text();
        assert!(shrunk.contains('|'), "shrunk help must render:\n{shrunk}");
        for _ in 0..5 {
            h.press(KeyCode::Char('k'));
        }
        h.render();
    }

    #[test]
    fn help_overlay_scroll_is_readonly_and_returns_cursor() {
        // #23：捲動不改簿/游標/選取，關閉後原位返回。
        let mut h = Harness::new(80, 10);
        h.press(KeyCode::Char('i'));
        type_str(&mut h, "x");
        h.press(KeyCode::Esc);
        assert!(h.state.is_dirty(), "setup edit must dirty");
        h.state.cursor_row = 3;
        h.state.cursor_col = 2;
        let wb = h.state.workbook.clone();
        let sheet = h.state.sheet;
        h.press(KeyCode::Char('?'));
        assert!(h.state.help_visible);
        h.press(KeyCode::Char('j'));
        h.press_with_mods(KeyCode::Char('d'), KeyModifiers::CONTROL);
        h.press(KeyCode::Down);
        h.render();
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (3, 2));
        assert_eq!(h.state.workbook, wb);
        assert_eq!(h.state.sheet, sheet);
        assert!(h.state.is_dirty());
        assert_eq!(h.state.mode, Mode::Normal);
        h.press(KeyCode::Esc);
        assert!(!h.state.help_visible);
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (3, 2));
        assert_eq!(h.state.mode, Mode::Normal);
        assert_eq!(h.state.workbook, wb);
        assert!(h.state.is_dirty());
        // 重開由頂開始（偏移歸零）。
        h.press(KeyCode::Char('?'));
        assert!(h.state.help_visible);
        assert_eq!(h.state.help_scroll, 0);
        h.render();
        assert!(h.buffer_text().contains("hjkl"));
        h.press(KeyCode::Esc);

        // Visual 下捲動仍保留錨點，關閉後原位返回。
        let mut v = Harness::new(80, 10);
        v.press(KeyCode::Char('v'));
        v.press(KeyCode::Char('l'));
        assert_eq!(v.state.mode, Mode::Visual);
        let anchor = v.state.anchor;
        let cursor = (v.state.cursor_row, v.state.cursor_col);
        v.press(KeyCode::Char('?'));
        assert!(v.state.help_visible);
        v.press(KeyCode::Char('j'));
        v.press(KeyCode::Down);
        v.render();
        assert_eq!((v.state.cursor_row, v.state.cursor_col), cursor);
        assert_eq!(v.state.anchor, anchor);
        v.press(KeyCode::Esc);
        assert!(!v.state.help_visible);
        assert_eq!(v.state.mode, Mode::Visual);
        assert_eq!((v.state.cursor_row, v.state.cursor_col), cursor);
        assert_eq!(v.state.anchor, anchor);
    }

    #[test]
    fn help_mode_semantics_insert_cmdline_question_is_text() {
        // #24：Insert / 命令列 / 搜尋輸入內按 `?` 只輸入文字，不開一覽。
        let mut h = Harness::new(80, 20);
        // Insert 內 `?` 為輸入問號。
        h.press(KeyCode::Char('i'));
        assert_eq!(h.state.mode, Mode::Insert);
        h.press(KeyCode::Char('?'));
        assert!(!h.state.help_visible, "Insert ? must not open help overlay");
        assert_eq!(h.state.mode, Mode::Insert);
        assert_eq!(editing(&h.state).text(), "?");
        h.press(KeyCode::Esc);
        assert_eq!(h.state.mode, Mode::Normal);
        assert_eq!(h.state.cell_display(0, 0), "?");

        // 命令列內 `?` 為輸入問號（`:w?` 不受干擾）。
        let mut c = Harness::new(80, 20);
        c.press(KeyCode::Char(':'));
        assert_eq!(c.state.mode, Mode::CommandLine);
        c.press(KeyCode::Char('?'));
        assert!(
            !c.state.help_visible,
            "CommandLine ? must not open help overlay"
        );
        assert_eq!(c.state.mode, Mode::CommandLine);
        assert_eq!(c.state.cmd_text(), "?");
        c.press(KeyCode::Esc);
        assert_eq!(c.state.mode, Mode::Normal);
        assert!(!c.state.help_visible);

        // 搜尋輸入內 `?` 為輸入問號。
        let mut s = Harness::new(80, 20);
        s.press(KeyCode::Char('/'));
        assert_eq!(s.state.mode, Mode::Search);
        s.press(KeyCode::Char('?'));
        assert!(!s.state.help_visible, "Search ? must not open help overlay");
        assert_eq!(s.state.mode, Mode::Search);
        assert_eq!(s.state.cmd_text(), "?");
        s.press(KeyCode::Esc);
        assert_eq!(s.state.mode, Mode::Normal);
        assert!(!s.state.help_visible);
    }

    #[test]
    fn help_opens_with_vim_off_and_marks_vim() {
        // #24：Vim 關閉時 Normal / Visual 按 `?` 仍可開啟，且 Vim 標註正確。
        // #26：對齊後表格總顯示寬約九十格，80 欄窄窗右側截斷為已知取捨；
        // 標註可見性改以容納全寬的視窗斷言（窄窗不斷言另見 #27）。
        let mut h = Harness::new(100, 20);
        h.state.set_vim(false);
        assert!(!h.state.vim_enabled);
        assert_eq!(h.state.mode, Mode::Normal);
        h.press(KeyCode::Char('?'));
        assert!(h.state.help_visible, "vim off Normal ? must open help");
        h.render();
        let text = h.buffer_text();
        let compact: String = text.chars().filter(|c| *c != ' ').collect();
        assert!(text.contains("hjkl"), "help must list hjkl:\n{text}");
        assert!(
            text.contains("需 Vim") || compact.contains("需Vim"),
            "help must mark 需 Vim 開啟:\n{text}"
        );
        assert!(
            compact.contains("開關無關"),
            "help must mark 開關無關:\n{text}"
        );
        h.press(KeyCode::Esc);
        assert!(!h.state.help_visible);
        assert_eq!(h.state.mode, Mode::Normal);
        assert!(!h.state.vim_enabled);

        // 可達路徑：Visual 中 Ctrl-Alt-O 關 Vim（退回 Normal）後 `?` 仍可開啟。
        let mut r = Harness::new(80, 20);
        r.press(KeyCode::Char('v'));
        assert_eq!(r.state.mode, Mode::Visual);
        r.press_with_mods(
            KeyCode::Char('o'),
            KeyModifiers::CONTROL | KeyModifiers::ALT,
        );
        assert!(!r.state.vim_enabled);
        assert_eq!(r.state.mode, Mode::Normal);
        r.press(KeyCode::Char('?'));
        assert!(
            r.state.help_visible,
            "after vim toggle off, ? must still open help"
        );
        r.press(KeyCode::Esc);
        assert!(!r.state.help_visible);

        // Vim 關閉 + Visual 下亦可開啟（直接置 Visual 模擬無 modal 下的選取態）。
        // #26：同上以全寬視窗斷言標註（80 欄窄窗右側截斷為已知取捨）。
        let mut v = Harness::new(100, 20);
        v.state.set_vim(false);
        v.state.mode = Mode::Visual;
        v.state.anchor = Some((0, 0));
        v.state.cursor_row = 1;
        v.state.cursor_col = 1;
        v.press(KeyCode::Char('?'));
        assert!(v.state.help_visible, "vim off Visual ? must open help");
        v.render();
        let vtext = v.buffer_text();
        let vcompact: String = vtext.chars().filter(|c| *c != ' ').collect();
        assert!(
            vtext.contains("需 Vim") || vcompact.contains("需Vim"),
            "vim off help must keep Vim markers:\n{vtext}"
        );
        assert!(
            vcompact.contains("開關無關"),
            "vim off help must keep 開關無關:\n{vtext}"
        );
        v.press(KeyCode::Char('?'));
        assert!(!v.state.help_visible);
        assert_eq!(v.state.mode, Mode::Visual);
        assert_eq!(v.state.anchor, Some((0, 0)));
    }

    #[test]
    fn help_visual_selection_return_is_preserved_and_documented() {
        // #24：Visual 下開關一覽的選取返回語義確定（保留）且有測試鎖定，
        // 並在一覽說明中寫明（`選取保留`）。
        // 高終端機容納全量（沿 #22 手法，小高度截斷屬預期，捲動見 #23）。
        let mut h = Harness::new(100, 80);
        h.press(KeyCode::Char('v'));
        h.press(KeyCode::Char('l'));
        h.press(KeyCode::Char('j'));
        assert_eq!(h.state.mode, Mode::Visual);
        let anchor = h.state.anchor;
        assert_eq!(anchor, Some((0, 0)));
        let cursor = (h.state.cursor_row, h.state.cursor_col);
        assert_eq!(cursor, (1, 1));

        h.press(KeyCode::Char('?'));
        assert!(h.state.help_visible);
        // 開啟期間錨點與游標不動。
        assert_eq!(h.state.anchor, anchor);
        assert_eq!((h.state.cursor_row, h.state.cursor_col), cursor);
        h.render();
        let text = h.buffer_text();
        let compact: String = text.chars().filter(|c| *c != ' ').collect();
        assert!(
            compact.contains("選取保留"),
            "help must document selection preservation:\n{text}"
        );

        // Esc 關閉：模式/錨點/游標原位返回。
        h.press(KeyCode::Esc);
        assert!(!h.state.help_visible);
        assert_eq!(h.state.mode, Mode::Visual);
        assert_eq!(h.state.anchor, anchor);
        assert_eq!((h.state.cursor_row, h.state.cursor_col), cursor);

        // `?` 關閉同樣保留。
        h.press(KeyCode::Char('?'));
        assert!(h.state.help_visible);
        h.press(KeyCode::Char('?'));
        assert!(!h.state.help_visible);
        assert_eq!(h.state.mode, Mode::Visual);
        assert_eq!(h.state.anchor, anchor);
        assert_eq!((h.state.cursor_row, h.state.cursor_col), cursor);

        // `q` 關閉不離開主迴圈，同樣保留。
        h.press(KeyCode::Char('?'));
        assert!(h.state.help_visible);
        let quit = h.press(KeyCode::Char('q'));
        assert!(!quit, "q closing help must not quit main loop");
        assert!(!h.state.help_visible);
        assert_eq!(h.state.mode, Mode::Visual);
        assert_eq!(h.state.anchor, anchor);
        assert_eq!((h.state.cursor_row, h.state.cursor_col), cursor);

        // 返回後選取範圍顯示回到狀態列。
        h.render();
        let back = h.buffer_text();
        assert!(
            back.contains("A1:B2"),
            "status must show restored range A1:B2:\n{back}"
        );
    }

    #[test]
    fn colon_help_keeps_commands_and_points_to_overlay() {
        // #24：`:help` 仍含原命令字串並新增 `?` 指引；一覽含命令區。
        let mut h = Harness::new(80, 20);
        assert!(!type_cmd(&mut h, "help"));
        assert_eq!(h.state.mode, Mode::Normal);
        let msg = h.state.status_message.clone().unwrap_or_default();
        for want in [":w", ":q", ":wq", ":help", "set vim", "/"] {
            assert!(msg.contains(want), "help must mention {want}, got: {msg}");
        }
        assert!(
            msg.contains('?'),
            "help must point to ? overlay, got: {msg}"
        );
        let compact: String = msg.chars().filter(|c| *c != ' ').collect();
        assert!(
            compact.contains("按鍵綁定"),
            "help must name 按鍵綁定一覽, got: {msg}"
        );
        h.render();
        let text = h.buffer_text();
        assert!(
            text.contains(":wq")
                || text
                    .chars()
                    .filter(|c| *c != ' ')
                    .collect::<String>()
                    .contains(":wq"),
            "help must render in status bar:\n{text}"
        );

        // 一覽命令區列出存檔離開與開關設定（含搜尋走訪 n/N，沿 #20 故事 14）。
        let mut o = Harness::new(100, 80);
        o.press(KeyCode::Char('?'));
        assert!(o.state.help_visible);
        o.render();
        let otext = o.buffer_text();
        for want in [":w", ":q", ":wq", "set vim", "/"] {
            assert!(
                otext.contains(want),
                "help overlay command zone must list {want}:\n{otext}"
            );
        }
        // 搜尋走訪 n/N 以動作名斷言（單字母含则太弱，易誤過）。
        let ocompact: String = otext.chars().filter(|c| *c != ' ').collect();
        for want in ["下個命中", "上個命中"] {
            assert!(
                ocompact.contains(want),
                "help overlay command zone must list {want}:\n{otext}"
            );
        }
    }

    #[test]
    fn help_overlay_columns_align_by_display_width() {
        // #26：六群全表共用欄寬，四欄左對齊右補空格，分隔符同顯示欄。
        // 以 buffer 格線（即顯示欄）量測分隔符 `|` 的 x 位置，全表一致。
        let mut h = Harness::new(120, 80);
        h.press(KeyCode::Char('?'));
        assert!(h.state.help_visible);
        h.render();
        let text = h.buffer_text();
        // 雙重繪穩定（沿 #23 手法）。
        h.render();
        assert_eq!(text, h.buffer_text(), "help double render must be stable");
        let sep_rows: Vec<Vec<u16>> = h.pipe_columns();
        for (y, xs) in sep_rows.iter().enumerate() {
            assert_eq!(xs.len(), 3, "each content row has 3 separators (y={y})");
        }
        // 內容列：標頭 1 + 條目 63（群標題與一覽標題為獨立行，不含 `|`）。
        assert_eq!(
            sep_rows.len(),
            1 + crate::vim::help_entries().len(),
            "header + entries must each render one |-row:\n{text}"
        );
        for row in &sep_rows[1..] {
            assert_eq!(
                row, &sep_rows[0],
                "separator display columns must align:\n{text}"
            );
        }
        // 標頭文字正對其直欄（去空白後仍含四欄名，沿既有手法）。
        let compact: String = compact(&text);
        for want in ["按鍵", "動作", "說明", "Vim"] {
            assert!(compact.contains(want), "header must name {want}:\n{text}");
        }
    }

    #[test]
    fn help_overlay_narrow_truncates_without_panic_and_wide_shows_all_columns() {
        // #27：對齊後總顯示寬約九十格，窄窗右截斷不 panic，寬窗四欄全見。
        // 水平不換行不新增捲動，依賴 ratatui 既有截斷。
        let mut narrow = Harness::new(80, 20);
        narrow.press(KeyCode::Char('?'));
        assert!(narrow.state.help_visible);
        narrow.render();
        let ntop = narrow.buffer_text();
        narrow.render();
        assert_eq!(ntop, narrow.buffer_text(), "narrow double render stable");
        assert!(ntop.contains("hjkl"), "narrow must keep left cols:\n{ntop}");
        assert!(ntop.contains('|'), "narrow must keep separators:\n{ntop}");
        // 右截斷：Vim 標註欄在窄窗頂部不可見（寬窗對照見下）。
        let ncompact: String = compact(&ntop);
        assert!(
            !ncompact.contains("開關無關"),
            "narrow must truncate right Vim column:\n{ntop}"
        );
        // 窄窗仍可捲到底（描述欄可見即算可用），不 panic。
        for _ in 0..200 {
            narrow.press(KeyCode::Char('j'));
        }
        narrow.render();
        let nbottom = narrow.buffer_text();
        assert!(
            nbottom.contains(":wq"),
            "narrow bottom must show :wq:\n{nbottom}"
        );
        narrow.render();
        assert_eq!(nbottom, narrow.buffer_text(), "narrow bottom stable");

        // 寬窗：四欄完整可見。
        let mut wide = Harness::new(120, 80);
        wide.press(KeyCode::Char('?'));
        assert!(wide.state.help_visible);
        wide.render();
        let wtext = wide.buffer_text();
        wide.render();
        assert_eq!(wtext, wide.buffer_text(), "wide double render stable");
        let wcompact: String = compact(&wtext);
        for want in ["按鍵", "動作", "說明", "Vim"] {
            assert!(
                wcompact.contains(want),
                "wide must show header {want}:\n{wtext}"
            );
        }
        assert!(
            wcompact.contains("開關無關"),
            "wide must show Vim markers:\n{wtext}"
        );
        assert!(wtext.contains(":wq"), "wide must show :wq:\n{wtext}");

        // 截斷對照：窄窗每內容列分隔符少於寬窗（不 hardcode 欄寬）。
        let npipes: Vec<usize> = narrow.pipe_columns().iter().map(|r| r.len()).collect();
        let wpipes: Vec<usize> = wide.pipe_columns().iter().map(|r| r.len()).collect();
        assert!(!npipes.is_empty() && !wpipes.is_empty());
        assert!(
            npipes.iter().all(|&n| n < wpipes[0]),
            "narrow rows must show fewer separators than wide:\n{ntop}"
        );
    }

    #[test]
    fn help_overlay_short_scroll_clamps_stable_and_returns_cursor() {
        // #27：矮窗下對齊表仍可捲到頂到底並夾取，重繪穩定，resize 重夾取合法；
        // 一覽唯讀，關閉後游標與選取不變（既有 return 語義）。
        let mut h = Harness::new(80, 10);
        h.press(KeyCode::Char('i'));
        type_str(&mut h, "x");
        h.press(KeyCode::Esc);
        assert!(h.state.is_dirty(), "setup edit must dirty");
        h.state.cursor_row = 3;
        h.state.cursor_col = 2;
        let wb = h.state.workbook.clone();
        let sheet = h.state.sheet;
        h.press(KeyCode::Char('?'));
        assert!(h.state.help_visible);
        h.render();
        let top = h.buffer_text();
        h.render();
        assert_eq!(top, h.buffer_text(), "short top double render stable");
        h.press(KeyCode::Char('j'));
        h.render();
        assert_ne!(top, h.buffer_text(), "j must scroll in short window");
        h.press(KeyCode::Char('k'));
        h.render();
        assert_eq!(top, h.buffer_text(), "k must return to top");
        for _ in 0..10 {
            h.press(KeyCode::Char('k'));
        }
        h.render();
        assert_eq!(top, h.buffer_text(), "top clamp must stay");
        for _ in 0..200 {
            h.press(KeyCode::Char('j'));
        }
        h.render();
        let bottom = h.buffer_text();
        assert!(
            bottom.contains(":wq"),
            "short bottom must show :wq:\n{bottom}"
        );
        h.render();
        assert_eq!(bottom, h.buffer_text(), "short bottom stable");
        for _ in 0..5 {
            h.press(KeyCode::Char('j'));
        }
        h.render();
        assert_eq!(bottom, h.buffer_text(), "bottom clamp must stay");
        let max = crate::ui::help_max_scroll(h.state.help_vis_lines.max(1));
        assert!(
            h.state.help_scroll <= max,
            "scroll must be within max {max}"
        );
        h.resize(80, 30);
        h.render();
        let max2 = crate::ui::help_max_scroll(h.state.help_vis_lines.max(1));
        assert!(h.state.help_scroll <= max2);
        assert!(h.buffer_text().contains('|'));
        h.resize(80, 10);
        h.render();
        let max3 = crate::ui::help_max_scroll(h.state.help_vis_lines.max(1));
        assert!(h.state.help_scroll <= max3);
        assert!(h.buffer_text().contains('|'));
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (3, 2));
        assert_eq!(h.state.workbook, wb);
        assert_eq!(h.state.sheet, sheet);
        assert!(h.state.is_dirty());
        h.press(KeyCode::Esc);
        assert!(!h.state.help_visible);
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (3, 2));
        h.press(KeyCode::Char('?'));
        assert_eq!(h.state.help_scroll, 0);
        h.render();
        assert!(h.buffer_text().contains("hjkl"));
        h.press(KeyCode::Esc);

        // Visual 錨點保留（關閉後原選取）。
        let mut v = Harness::new(80, 10);
        v.press(KeyCode::Char('v'));
        v.press(KeyCode::Char('l'));
        let cursor = (v.state.cursor_row, v.state.cursor_col);
        let anchor = v.state.anchor;
        v.press(KeyCode::Char('?'));
        v.press(KeyCode::Char('j'));
        v.render();
        assert_eq!((v.state.cursor_row, v.state.cursor_col), cursor);
        assert_eq!(v.state.anchor, anchor);
        v.press(KeyCode::Esc);
        assert_eq!(v.state.mode, Mode::Visual);
        assert_eq!((v.state.cursor_row, v.state.cursor_col), cursor);
        assert_eq!(v.state.anchor, anchor);
    }

    #[test]
    fn widen_col_shrinks_visible_count_by_width_budget() {
        // 加寬→同畫面容納欄數變少（寬度預算制，Q1/Q3）。
        let mut h = Harness::new(80, 20);
        h.render();
        let base = h.state.viewport.cols;
        assert!(base >= 3, "need baseline cols, got {base}");
        // 游標欄加寬 40 次（無上限，ADR-0003）：12 + 40 = 52。
        h.state.cursor_col = 0;
        for _ in 0..40 {
            h.state.widen_col();
        }
        assert_eq!(h.state.workbook.sheets[0].col_width(0), 52);
        h.render();
        let narrowed = h.state.viewport.cols;
        assert!(
            narrowed < base,
            "widen to 52 must shrink visible cols: {base} -> {narrowed}"
        );
        // 游標仍可見（左錨定，Q6）。
        assert_eq!(h.state.viewport.left, 0);
        assert!(h.state.cursor_col < h.state.viewport.left + narrowed);
    }

    #[test]
    fn narrow_col_fills_right_columns_by_width_budget() {
        // 收窄→右側畫面外新欄補進來（Q2/Q3），非僅最右欄左移。
        let mut h = Harness::new(80, 20);
        h.render();
        let base = h.state.viewport.cols;
        let base_left = h.state.viewport.left;
        h.state.cursor_col = 0;
        for _ in 0..20 {
            h.state.narrow_col();
        }
        assert_eq!(h.state.workbook.sheets[0].col_width(0), 4);
        h.render();
        let grown = h.state.viewport.cols;
        assert!(
            grown > base,
            "narrow to 4 must grow visible cols: {base} -> {grown}"
        );
        // 左錨定：left 不動，end_col 右移補欄。
        assert_eq!(h.state.viewport.left, base_left);
        assert!(h.state.viewport.left + grown > base_left + base);
    }

    #[test]
    fn spill_empty_right_shows_continuation_in_buffer() {
        // ADR-0003 溢出：A1 超寬 21，B/C 空、D 有值 → B 出現後續。
        let mut h = Harness::new(100, 20);
        put_text(&mut h, 0, 0, "hello world long text");
        put_text(&mut h, 0, 3, "D");
        h.state.cursor_row = 2;
        h.state.cursor_col = 0;
        h.render();
        let text = h.buffer_text();
        assert!(
            text.contains("hello world"),
            "source head must render:\n{text}"
        );
        assert!(
            text.contains("long text"),
            "spill continuation must render in empty B:\n{text}"
        );
    }

    #[test]
    fn spill_blocked_by_value_hides_continuation() {
        // 右有值則硬截斷：B 有值 → 後續不出現。
        let mut h = Harness::new(100, 20);
        put_text(&mut h, 0, 0, "hello world long text");
        put_text(&mut h, 0, 1, "X");
        h.state.cursor_row = 2;
        h.state.cursor_col = 0;
        h.render();
        let text = h.buffer_text();
        assert!(
            text.contains("hello world"),
            "truncated head must render:\n{text}"
        );
        assert!(
            !text.contains("long text"),
            "blocked spill must not render:\n{text}"
        );
    }

    /// 狀態列文字（末 3 列；數字前綴待定顯示斷言用，沿 Harness 接縫）。
    fn status_text(h: &Harness) -> String {
        let text = h.buffer_text();
        let lines: Vec<&str> = text.lines().collect();
        let n = lines.len();
        lines[n.saturating_sub(3)..].join("\n")
    }

    #[test]
    fn six_structural_commands_move_cells_and_keep_status() {
        // 列：A 在第 2 列、B 在第 4 列；游標第 2 列。
        for (key, status, a_row, b_row, cursor) in [
            ('i', "已插入一列", Some(2), 4, 2),
            ('o', "已插入一列", Some(1), 4, 1),
            ('d', "已刪除一列", None, 2, 1),
        ] {
            let mut h = Harness::new(80, 20);
            put_cell(&mut h, 1, 0, "A");
            put_cell(&mut h, 3, 0, "B");
            h.state.cursor_row = 1;
            h.press(KeyCode::Char('r'));
            h.press(KeyCode::Char(key));
            assert_eq!(h.state.status_message.as_deref(), Some(status), "r{key}");
            match a_row {
                Some(row) => assert_eq!(h.state.cell_display(row, 0), "A", "r{key} 的 A"),
                None => assert_eq!(h.state.cell_display(1, 0), "", "r{key} 刪除 A"),
            }
            assert_eq!(h.state.cell_display(b_row, 0), "B", "r{key} 的 B");
            assert_eq!(h.state.cursor_row, cursor, "r{key} 的游標");
            assert_eq!(h.state.mode, Mode::Normal);
            assert!(h.state.is_dirty());
            assert_eq!(h.state.undo_stack.len(), 1, "r{key} 入棧一步");
        }
        // 欄：A 在第 2 欄、B 在第 4 欄；游標第 2 欄。
        for (key, status, a_col, b_col, cursor) in [
            ('i', "已插入一欄", Some(2), 4, 2),
            ('o', "已插入一欄", Some(1), 4, 1),
            ('d', "已刪除一欄", None, 2, 1),
        ] {
            let mut h = Harness::new(80, 20);
            put_cell(&mut h, 0, 1, "A");
            put_cell(&mut h, 0, 3, "B");
            h.state.cursor_col = 1;
            h.press(KeyCode::Char('c'));
            h.press(KeyCode::Char(key));
            assert_eq!(h.state.status_message.as_deref(), Some(status), "c{key}");
            match a_col {
                Some(col) => assert_eq!(h.state.cell_display(0, col), "A", "c{key} 的 A"),
                None => assert_eq!(h.state.cell_display(0, 1), "", "c{key} 刪除 A"),
            }
            assert_eq!(h.state.cell_display(0, b_col), "B", "c{key} 的 B");
            assert_eq!(h.state.cursor_col, cursor, "c{key} 的游標");
            assert_eq!(h.state.mode, Mode::Normal);
        }
    }

    #[test]
    fn structural_change_recalcs_cross_sheet_value_and_undo_restores() {
        // 跨表快取值：Data 刪列後 Sheet1 的 SUM 範圍收縮並重算。
        let mut h = Harness::new(80, 20);
        h.state.workbook.add_sheet("Data").unwrap();
        h.state.workbook.sheets[1]
            .set(0, 0, ModelCell::from_input("7"))
            .unwrap();
        h.state.workbook.sheets[1]
            .set(1, 0, ModelCell::from_input("20"))
            .unwrap();
        put_cell(&mut h, 0, 0, "=SUM(Data!A1:A2)");
        engine_recalc(&mut h.state);
        assert_eq!(h.state.cell_display(0, 0), "27");

        h.state.switch_to_sheet(1);
        h.state.cursor_row = 0;
        h.state.cursor_col = 0;
        h.press(KeyCode::Char('r'));
        h.press(KeyCode::Char('d'));
        assert_eq!(h.state.status_message.as_deref(), Some("已刪除一列"));
        let f = h.state.workbook.sheets[0].get(0, 0);
        assert_eq!(f.formula.unwrap().as_str(), "=SUM(Data!A1:A1)");
        assert_eq!(f.value, crate::model::Value::Number(20.0));
        assert_eq!(
            h.state.workbook.sheets[1].get(0, 0).value,
            crate::model::Value::Number(20.0)
        );

        // undo：文字、快取值與游標一起回來。
        h.press(KeyCode::Char('u'));
        assert_eq!(h.state.sheet, 1);
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (0, 0));
        let back = h.state.workbook.sheets[0].get(0, 0);
        assert_eq!(back.formula.unwrap().as_str(), "=SUM(Data!A1:A2)");
        assert_eq!(back.value, crate::model::Value::Number(27.0));
        assert_eq!(
            h.state.workbook.sheets[1].get(0, 0).value,
            crate::model::Value::Number(7.0)
        );
    }

    #[test]
    fn structural_shift_moves_cursor_and_anchor_and_clamps_overflow() {
        let mut h = Harness::new(80, 20);
        // 被搬動的格讓插入成為真變更（空白表插入是 no-op）。
        put_cell(&mut h, 3, 0, "x");
        h.state.cursor_row = 3;
        h.state.cursor_col = 1;
        h.state.anchor = Some((2, 1));
        h.state.insert_row_at(2);
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (4, 1));
        assert_eq!(h.state.anchor, Some((3, 1)), "錨點走同一條 map_row");

        // 刪除命中游標／錨點：留在原位；上方錨點不動。
        h.state.cursor_row = 3;
        h.state.cursor_col = 1;
        h.state.anchor = Some((0, 0));
        h.state.delete_row_at(3);
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (3, 1));
        assert_eq!(h.state.anchor, Some((0, 0)));

        // 插入導致游標越界：夾取回 grid 末列。
        h.state.cursor_row = MAX_ROWS - 1;
        h.state.insert_row_at(MAX_ROWS - 1);
        assert_eq!(h.state.cursor_row, MAX_ROWS - 1);

        // Visual 收尾行為不變：退出並清錨點。
        let mut v = Harness::new(80, 20);
        put_cell(&mut v, 1, 0, "x");
        v.press(KeyCode::Char('v'));
        v.press(KeyCode::Char('l'));
        v.press(KeyCode::Char('j'));
        v.press(KeyCode::Char('r'));
        v.press(KeyCode::Char('i'));
        assert_eq!(v.state.mode, Mode::Normal);
        assert_eq!(v.state.anchor, None);
        assert_eq!((v.state.cursor_row, v.state.cursor_col), (2, 1));
    }

    #[test]
    fn refused_structural_insert_leaves_workbook_untouched() {
        let mut h = Harness::new(80, 20);
        put_cell(&mut h, MAX_ROWS - 1, 0, "last");
        put_cell(&mut h, 0, 1, "=A5+1");
        let before = h.state.workbook.clone();
        h.state.cursor_row = 0;
        h.press(KeyCode::Char('r'));
        h.press(KeyCode::Char('i'));
        assert_eq!(h.state.workbook, before, "被拒絕的插入不得改寫或重算");
        assert!(
            h.state
                .status_message
                .as_deref()
                .is_some_and(|s| s.contains("超出範圍")),
            "狀態列須報超界，實得 {:?}",
            h.state.status_message
        );
        assert!(h.state.undo_stack.is_empty());

        // 欄鏡射。
        let mut c = Harness::new(80, 20);
        c.state.workbook.sheets[0]
            .set(0, MAX_COLS - 1, ModelCell::from_input("last"))
            .unwrap();
        let before = c.state.workbook.clone();
        c.press(KeyCode::Char('c'));
        c.press(KeyCode::Char('i'));
        assert_eq!(c.state.workbook, before);
    }

    #[test]
    fn structural_skipped_formula_warns_on_status_and_neighbours_shift() {
        let mut h = Harness::new(120, 20);
        put_cell(&mut h, 0, 0, "=SUMIF(A:A,A1,B:B)");
        put_cell(&mut h, 0, 1, "=A5+1");
        put_cell(&mut h, 4, 0, "1");
        h.state.cursor_row = 2;
        h.press(KeyCode::Char('r'));
        h.press(KeyCode::Char('i'));
        let msg = h.state.status_message.clone().unwrap_or_default();
        assert!(
            msg.contains("已插入一列") && msg.contains('1') && msg.contains("未改寫"),
            "狀態列須帶 skipped 尾註，實得 {msg}"
        );
        assert_eq!(
            h.state.workbook.sheets[0]
                .get(0, 0)
                .formula
                .unwrap()
                .as_str(),
            "=SUMIF(A:A,A1,B:B)",
            "語法外公式原文不得改寫"
        );
        assert_eq!(h.state.cell_display(0, 1), "2", "鄰居照常改寫與重算");
        h.render();
        let text = h.buffer_text();
        assert!(
            compact(&text).contains(&compact(&msg)),
            "狀態列渲染須看見尾註:\n{text}"
        );
    }

    #[test]
    fn rename_sheet_sets_unsaved_only_when_name_changes() {
        let mut h = Harness::new(80, 20);
        assert!(!h.state.is_dirty());
        h.state.rename_sheet(0, "Sheet1");
        assert!(!h.state.is_dirty(), "同名 no-op 不得標未存檔");
        assert_eq!(h.state.status_message.as_deref(), Some("工作表 Sheet1"));
        h.state.rename_sheet(0, "SHEET1");
        assert!(h.state.is_dirty(), "大小寫改名是真變更");
        assert_eq!(h.state.workbook.sheets[0].name, "SHEET1");
        assert_eq!(h.state.status_message.as_deref(), Some("工作表 SHEET1"));
    }

    #[test]
    fn rename_skipped_formula_warns_and_neighbour_prefix_rewrites() {
        let mut h = Harness::new(120, 20);
        h.state.add_sheet("Data");
        h.state.switch_to_sheet(0);
        put_cell(&mut h, 0, 0, "=SUMIF(A:A,A1,B:B)");
        put_cell(&mut h, 0, 1, "=Data!A1");
        h.state.rename_sheet(1, "Nums");
        let msg = h.state.status_message.clone().unwrap_or_default();
        assert!(
            msg.contains("工作表 Nums") && msg.contains('1') && msg.contains("未改寫"),
            "狀態列須帶 skipped 尾註，實得 {msg}"
        );
        assert_eq!(
            h.state.workbook.sheets[0]
                .get(0, 0)
                .formula
                .unwrap()
                .as_str(),
            "=SUMIF(A:A,A1,B:B)",
            "語法外公式原文不得改寫"
        );
        assert_eq!(
            h.state.workbook.sheets[0]
                .get(0, 1)
                .formula
                .unwrap()
                .as_str(),
            "=Nums!A1",
            "可解析鄰居照常改寫"
        );
        h.render();
        let text = h.buffer_text();
        assert!(
            compact(&text).contains(&compact(&msg)),
            "狀態列渲染須看見尾註:\n{text}"
        );
    }

    fn press_digits(h: &mut Harness, digits: &str) {
        for ch in digits.chars() {
            h.press(KeyCode::Char(ch));
        }
    }

    #[test]
    fn numeric_prefix_repeats_relative_moves() {
        // #29：30j 下移 30、10k 上移 10、5h/5l 左右 5。
        let mut h = Harness::new(80, 20);
        press_digits(&mut h, "30");
        h.press(KeyCode::Char('j'));
        assert_eq!(h.state.cursor_a1(), "A31");
        press_digits(&mut h, "10");
        h.press(KeyCode::Char('k'));
        assert_eq!(h.state.cursor_a1(), "A21");
        press_digits(&mut h, "5");
        h.press(KeyCode::Char('l'));
        assert_eq!(h.state.cursor_a1(), "F21");
        press_digits(&mut h, "5");
        h.press(KeyCode::Char('h'));
        assert_eq!(h.state.cursor_a1(), "A21");
    }

    #[test]
    fn numeric_prefix_applies_to_arrow_keys_and_clamps() {
        // #29：方向鍵同等生效，越界夾取不 panic。
        let mut h = Harness::new(80, 20);
        press_digits(&mut h, "10");
        h.press(KeyCode::Down);
        assert_eq!(h.state.cursor_a1(), "A11");
        press_digits(&mut h, "5");
        h.press(KeyCode::Right);
        assert_eq!(h.state.cursor_a1(), "F11");
        press_digits(&mut h, "5");
        h.press(KeyCode::Left);
        assert_eq!(h.state.cursor_a1(), "A11");
        press_digits(&mut h, "10");
        h.press(KeyCode::Up);
        assert_eq!(h.state.cursor_a1(), "A1");
        // 超大數字夾取到底不 panic。
        press_digits(&mut h, "99999");
        h.press(KeyCode::Char('j'));
        assert_eq!(h.state.cursor_a1(), "A10000");
        h.render();
        press_digits(&mut h, "99999");
        h.press(KeyCode::Char('k'));
        assert_eq!(h.state.cursor_a1(), "A1");
    }

    #[test]
    fn bare_zero_goes_row_start_and_leading_zeros_are_decimal() {
        // #29：裸 0 仍為行首；30j 的 0 為數字；007j 等同 7。
        let mut h = Harness::new(80, 20);
        h.press(KeyCode::Char('$'));
        assert_eq!(h.state.cursor_a1(), "IV1");
        h.press(KeyCode::Char('0'));
        assert_eq!(h.state.cursor_a1(), "A1");
        press_digits(&mut h, "007");
        h.press(KeyCode::Char('j'));
        assert_eq!(h.state.cursor_a1(), "A8");
        press_digits(&mut h, "30");
        h.press(KeyCode::Char('j'));
        assert_eq!(h.state.cursor_a1(), "A38");
    }

    #[test]
    fn visual_prefix_expands_selection_keeping_anchor() {
        // #29：Visual 下 30j 錨點不動、格游標移動 30 來擴展選取。
        let mut h = Harness::new(80, 20);
        h.press(KeyCode::Char('v'));
        press_digits(&mut h, "30");
        h.press(KeyCode::Char('j'));
        assert_eq!(h.state.cursor_a1(), "A31");
        assert_eq!(h.state.selected_bounds(), (0, 0, 30, 0));
        h.render();
        let text = h.buffer_text();
        assert!(
            text.contains("Sheet1!A1:A31"),
            "status must show expanded selection:\n{text}"
        );
    }

    #[test]
    fn pending_digits_show_in_status_until_executed_or_escaped() {
        // #29：待定數字狀態列可見，執行或 Esc 後消失；Esc 不留殘留。
        let mut h = Harness::new(80, 20);
        press_digits(&mut h, "29");
        h.render();
        assert!(
            status_text(&h).contains("29"),
            "status must show pending 29:\n{}",
            h.buffer_text()
        );
        h.press(KeyCode::Char('j'));
        assert_eq!(h.state.cursor_a1(), "A30");
        h.render();
        assert!(
            !status_text(&h).contains("29"),
            "pending must clear after exec:\n{}",
            h.buffer_text()
        );
        // Esc 路徑：清除且不留殘留（下個 j 只走一格）。
        press_digits(&mut h, "29");
        h.press(KeyCode::Esc);
        h.render();
        assert!(
            !status_text(&h).contains("29"),
            "pending must clear after Esc:\n{}",
            h.buffer_text()
        );
        h.press(KeyCode::Char('j'));
        assert_eq!(h.state.cursor_a1(), "A31");
    }

    #[test]
    fn digits_do_not_accumulate_when_vim_off() {
        // #29：Vim 關閉不累積；方向鍵仍單步。
        let mut h = Harness::new(80, 20);
        h.state.vim_enabled = false;
        press_digits(&mut h, "30");
        h.press(KeyCode::Char('j'));
        assert_eq!(h.state.cursor_a1(), "A1");
        h.render();
        assert!(
            !status_text(&h).contains("30"),
            "vim off must not show pending:\n{}",
            h.buffer_text()
        );
        h.press(KeyCode::Down);
        assert_eq!(h.state.cursor_a1(), "A2");
    }

    #[test]
    fn digits_type_literally_in_insert_cmdline_and_search() {
        // #29：Insert 與命令列/搜尋輸入的數字為輸入字元。
        let mut h = Harness::new(80, 20);
        h.press(KeyCode::Char('i'));
        press_digits(&mut h, "30");
        h.render();
        assert!(
            h.buffer_text().contains("30"),
            "insert must type digits:\n{}",
            h.buffer_text()
        );
        h.press(KeyCode::Esc);
        assert_eq!(h.state.cursor_a1(), "A1");
        // 命令列。
        h.press(KeyCode::Char(':'));
        press_digits(&mut h, "30");
        h.render();
        assert!(
            h.buffer_text().contains(":30"),
            "cmdline must type digits:\n{}",
            h.buffer_text()
        );
        h.press(KeyCode::Esc);
        assert_eq!(h.state.cursor_a1(), "A1");
        // 搜尋輸入。
        h.press(KeyCode::Char('/'));
        press_digits(&mut h, "30");
        h.render();
        assert!(
            h.buffer_text().contains("/30"),
            "search must type digits:\n{}",
            h.buffer_text()
        );
        h.press(KeyCode::Esc);
        assert_eq!(h.state.cursor_a1(), "A1");
    }

    #[test]
    fn digits_inert_in_help_overlay_and_jk_still_scroll() {
        // #29：一覽內數字不累積且 j/k 仍為捲動；關閉後無殘留。
        let mut h = Harness::new(80, 20);
        h.press(KeyCode::Char('?'));
        assert!(h.state.help_visible);
        press_digits(&mut h, "30");
        h.press(KeyCode::Char('j'));
        h.press(KeyCode::Char('k'));
        assert!(h.state.help_visible);
        assert_eq!(h.state.cursor_a1(), "A1");
        h.press(KeyCode::Esc);
        assert!(!h.state.help_visible);
        h.press(KeyCode::Char('j'));
        assert_eq!(h.state.cursor_a1(), "A2");
    }

    #[test]
    fn absolute_g_jumps_to_1based_row_keeping_col() {
        // #30：`290G` 到第 290 列且欄不變；`1G` 等同首列；
        // 裸 `G` 到末列；`99999G` 夾取到末列不 panic。
        let mut h = Harness::new(80, 20);
        for _ in 0..4 {
            h.press(KeyCode::Char('l'));
        }
        assert_eq!(h.state.cursor_a1(), "E1");
        press_digits(&mut h, "290");
        h.press(KeyCode::Char('G'));
        assert_eq!(h.state.cursor_a1(), "E290");
        h.render();
        assert!(
            h.buffer_text().contains("E290"),
            "status must show E290:\n{}",
            h.buffer_text()
        );
        press_digits(&mut h, "1");
        h.press(KeyCode::Char('G'));
        assert_eq!(h.state.cursor_a1(), "E1");
        h.press(KeyCode::Char('G'));
        assert_eq!(h.state.cursor_a1(), "E10000");
        h.press(KeyCode::Char('g'));
        h.press(KeyCode::Char('g'));
        assert_eq!(h.state.cursor_a1(), "E1");
        press_digits(&mut h, "99999");
        h.press(KeyCode::Char('G'));
        assert_eq!(h.state.cursor_a1(), "E10000");
    }

    #[test]
    fn absolute_gg_jumps_to_1based_row_both_prefix_orders_and_zero_g() {
        // #30：`10gg` 到第 10 列且欄不變；`29gg` 與 `g29g` 皆到第 29 列；
        // `0G` 為先行首再到底（`0` 不起累）。
        let mut h = Harness::new(80, 20);
        for _ in 0..4 {
            h.press(KeyCode::Char('l'));
        }
        assert_eq!(h.state.cursor_a1(), "E1");
        press_digits(&mut h, "10");
        h.press(KeyCode::Char('g'));
        h.press(KeyCode::Char('g'));
        assert_eq!(h.state.cursor_a1(), "E10");
        h.render();
        assert!(
            h.buffer_text().contains("E10"),
            "status must show E10:\n{}",
            h.buffer_text()
        );
        // 數字在前：`29gg`。
        press_digits(&mut h, "29");
        h.press(KeyCode::Char('g'));
        h.press(KeyCode::Char('g'));
        assert_eq!(h.state.cursor_a1(), "E29");
        // `g` 在前：`g29g`（數字與 `g` 等待共存）。
        h.press(KeyCode::Char('g'));
        press_digits(&mut h, "29");
        h.press(KeyCode::Char('g'));
        assert_eq!(h.state.cursor_a1(), "E29");
        // `0G`：先行首（欄歸 0）再到底。
        h.press(KeyCode::Char('0'));
        assert_eq!(h.state.cursor_a1(), "A29");
        h.press(KeyCode::Char('G'));
        assert_eq!(h.state.cursor_a1(), "A10000");
    }

    #[test]
    fn visual_absolute_jump_keeps_anchor_and_expands() {
        // #30：Visual 下 `290G` 錨點不動、格游標到目標列來擴展選取；
        // `10gg` 亦同（錨點不動只動格游標）。
        let mut h = Harness::new(80, 20);
        h.press(KeyCode::Char('v'));
        press_digits(&mut h, "290");
        h.press(KeyCode::Char('G'));
        assert_eq!(h.state.cursor_a1(), "A290");
        assert_eq!(h.state.selected_bounds(), (0, 0, 289, 0));
        h.render();
        let text = h.buffer_text();
        assert!(
            text.contains("Sheet1!A1:A290"),
            "status must show expanded selection:\n{text}"
        );
        // `gg` 絕對亦擴展：退選後重進，錨點在新位不動。
        h.press(KeyCode::Char('v'));
        assert_eq!(h.state.selected_bounds(), (289, 0, 289, 0));
        h.press(KeyCode::Char('v'));
        press_digits(&mut h, "10");
        h.press(KeyCode::Char('g'));
        h.press(KeyCode::Char('g'));
        assert_eq!(h.state.cursor_a1(), "A10");
        assert_eq!(h.state.selected_bounds(), (9, 0, 289, 0));
    }

    fn put_word_text(h: &mut Harness, row: usize, col: usize, s: &str) {
        use crate::model::{Cell, Value};
        h.state.workbook.sheets[h.state.sheet]
            .set(
                row,
                col,
                Cell {
                    formula: None,
                    value: Value::Text(s.to_string()),
                },
            )
            .expect("in-bounds put");
    }

    fn seed_word_row(h: &mut Harness) {
        // 列 0：A1/C1/E1/G1/I1/K1 六個單格詞（偶數欄），供 5w/5b 連跳。
        for col in [0, 2, 4, 6, 8, 10] {
            put_word_text(h, 0, col, "x");
        }
    }

    #[test]
    fn word_prefix_repeats_forward_and_backward() {
        // #31：5w 連跳 5 個下個詞首、5b 連跳 5 個上個詞首；無數字視為 1。
        let mut h = Harness::new(80, 20);
        seed_word_row(&mut h);
        assert_eq!(h.state.cursor_a1(), "A1");
        press_digits(&mut h, "5");
        h.press(KeyCode::Char('w'));
        assert_eq!(h.state.cursor_a1(), "K1");
        press_digits(&mut h, "5");
        h.press(KeyCode::Char('b'));
        assert_eq!(h.state.cursor_a1(), "A1");
        // 無數字視為 1：裸 w 走一詞、裸 b 走一詞。
        h.press(KeyCode::Char('w'));
        assert_eq!(h.state.cursor_a1(), "C1");
        h.press(KeyCode::Char('b'));
        assert_eq!(h.state.cursor_a1(), "A1");
    }

    #[test]
    fn word_prefix_stops_at_row_edge_without_changing_row() {
        // #31：同列撞行末或行首即停，不 panic 不換列。
        let mut h = Harness::new(80, 20);
        seed_word_row(&mut h);
        // 撞行末：K1 之後已無詞首，5w 應停在行末 IV1 且列不變。
        h.state.cursor_row = 0;
        h.state.cursor_col = 10;
        press_digits(&mut h, "5");
        h.press(KeyCode::Char('w'));
        assert_eq!(h.state.cursor_a1(), "IV1");
        assert_eq!(h.state.cursor_row, 0);
        // 撞行首：A1 之上已無詞首，5b 應停在行首 A1 且列不變。
        h.state.cursor_row = 0;
        h.state.cursor_col = 0;
        press_digits(&mut h, "5");
        h.press(KeyCode::Char('b'));
        assert_eq!(h.state.cursor_a1(), "A1");
        assert_eq!(h.state.cursor_row, 0);
        // 超大數字飽和不 panic：全空列上 99999w 夾取行末、99999b 夾取行首。
        let mut e = Harness::new(80, 20);
        press_digits(&mut e, "99999");
        e.press(KeyCode::Char('w'));
        assert_eq!(e.state.cursor_a1(), "IV1");
        assert_eq!(e.state.cursor_row, 0);
        press_digits(&mut e, "99999");
        e.press(KeyCode::Char('b'));
        assert_eq!(e.state.cursor_a1(), "A1");
        assert_eq!(e.state.cursor_row, 0);
    }

    #[test]
    fn visual_word_prefix_keeps_anchor_and_expands() {
        // #31：Visual 下 5w/5b 錨點不動、格游標跟進擴展選取。
        let mut h = Harness::new(80, 20);
        seed_word_row(&mut h);
        h.press(KeyCode::Char('v'));
        press_digits(&mut h, "5");
        h.press(KeyCode::Char('w'));
        assert_eq!(h.state.cursor_a1(), "K1");
        assert_eq!(h.state.selected_bounds(), (0, 0, 0, 10));
        h.render();
        assert!(
            h.buffer_text().contains("Sheet1!A1:K1"),
            "status must show expanded selection:\n{}",
            h.buffer_text()
        );
        // 同錨點下 5b 縮回行首，錨點仍在原位。
        press_digits(&mut h, "5");
        h.press(KeyCode::Char('b'));
        assert_eq!(h.state.cursor_a1(), "A1");
        assert_eq!(h.state.selected_bounds(), (0, 0, 0, 0));
    }

    // ── #32 收尾：捨棄語義與生命週期（只斷言外部行為） ──

    #[test]
    fn nonrepeatable_gt_discards_prefix_and_switches_once() {
        // #32：`2gt` 捨棄 2 只切下一張工作表（+1 而非 +2）。
        let mut h = Harness::new(80, 20);
        h.state.add_sheet("B");
        h.state.add_sheet("C");
        h.state.switch_to_sheet(0);
        h.render();
        assert!(
            h.buffer_text().contains("Sheet1!A1"),
            "must start at Sheet1:\n{}",
            h.buffer_text()
        );
        press_digits(&mut h, "2");
        h.press(KeyCode::Char('g'));
        h.press(KeyCode::Char('t'));
        assert_eq!(h.state.cursor_a1(), "A1");
        h.render();
        let text = h.buffer_text();
        assert!(
            text.contains("B!A1"),
            "2gt must land on B (single step), got:\n{text}"
        );
        assert!(
            text.contains("[2/3]") || text.contains("2/3"),
            "status must show sheet 2/3, got:\n{text}"
        );
        // 後續 j 只走一格（待定已丟棄不污染）。
        h.press(KeyCode::Char('j'));
        assert_eq!(h.state.cursor_a1(), "A2");
    }

    #[test]
    fn nonrepeatable_y_d_p_i_discard_prefix_and_leave_no_residue() {
        // #32：`3y`/`3d`/`3p`/`3i` 捨棄數字只執行本鍵，後續移動只走一格。
        // 3y：複製單格後 j 只走一格。
        let mut h = Harness::new(80, 20);
        put_cell(&mut h, 0, 0, "solo");
        press_digits(&mut h, "3");
        h.press(KeyCode::Char('y'));
        assert_eq!(h.state.cursor_a1(), "A1");
        h.render();
        assert!(
            compact(&h.buffer_text()).contains("已複製"),
            "3y must copy once:\n{}",
            h.buffer_text()
        );
        h.press(KeyCode::Char('j'));
        assert_eq!(h.state.cursor_a1(), "A2");
        // 3d：剪下單格後 j 只走一格。
        let mut d = Harness::new(80, 20);
        put_cell(&mut d, 0, 0, "x");
        press_digits(&mut d, "3");
        d.press(KeyCode::Char('d'));
        assert_eq!(d.state.cursor_a1(), "A1");
        d.render();
        assert!(
            compact(&d.buffer_text()).contains("已剪下"),
            "3d must cut once:\n{}",
            d.buffer_text()
        );
        d.press(KeyCode::Char('j'));
        assert_eq!(d.state.cursor_a1(), "A2");
        // 3p：先 yank 填剪貼簿，移到次列後 3p 只貼一次，後續 j 只走一格。
        let mut p = Harness::new(80, 20);
        put_cell(&mut p, 0, 0, "solo");
        p.press(KeyCode::Char('y'));
        p.state.cursor_row = 2;
        press_digits(&mut p, "3");
        p.press(KeyCode::Char('p'));
        assert_eq!(p.state.cursor_a1(), "A3");
        p.render();
        assert!(
            compact(&p.buffer_text()).contains("已貼上"),
            "3p must paste once:\n{}",
            p.buffer_text()
        );
        p.press(KeyCode::Char('j'));
        assert_eq!(p.state.cursor_a1(), "A4");
        // 3i：進入 Insert（本鍵一次），取消後 j 只走一格。
        let mut ins = Harness::new(80, 20);
        press_digits(&mut ins, "3");
        ins.press(KeyCode::Char('i'));
        ins.render();
        assert!(
            ins.buffer_text().contains("[I]"),
            "3i must enter Insert once:\n{}",
            ins.buffer_text()
        );
        ins.press(KeyCode::Esc);
        assert_eq!(ins.state.cursor_a1(), "A1");
        ins.press(KeyCode::Char('j'));
        assert_eq!(ins.state.cursor_a1(), "A2");
    }

    #[test]
    fn nonrepeatable_misc_keys_discard_prefix_single_step() {
        // #32：結構、寬高、搜尋走訪、半頁、行首行末、復原重做遇到前綴一律捨棄只走一次。
        // 3> 加寬一次後 j 單步。
        let mut h = Harness::new(80, 20);
        press_digits(&mut h, "3");
        h.press(KeyCode::Char('>'));
        h.render();
        assert!(
            compact(&h.buffer_text()).contains("欄寬"),
            "3> must widen once:\n{}",
            h.buffer_text()
        );
        h.press(KeyCode::Char('j'));
        assert_eq!(h.state.cursor_a1(), "A2");
        // 3+ 加高一次後 j 單步。
        press_digits(&mut h, "3");
        h.press(KeyCode::Char('+'));
        h.press(KeyCode::Char('j'));
        assert_eq!(h.state.cursor_a1(), "A3");
        // 3$ 行末一次（欄到末欄），後續 0 回行首。
        press_digits(&mut h, "3");
        h.press(KeyCode::Char('$'));
        assert_eq!(h.state.cursor_a1(), "IV3");
        h.press(KeyCode::Char('0'));
        assert_eq!(h.state.cursor_a1(), "A3");
        // 3 Ctrl-D 半頁只走半頁一次（非 3 倍），後續 j 單步。
        let mut pg = Harness::new(80, 20);
        pg.render();
        let half = (pg.state.viewport.lines.max(1) / 2).max(1);
        press_digits(&mut pg, "3");
        pg.press_with_mods(KeyCode::Char('d'), KeyModifiers::CONTROL);
        assert_eq!(pg.state.cursor_a1(), format!("A{}", half + 1));
        pg.press(KeyCode::Char('j'));
        assert_eq!(pg.state.cursor_a1(), format!("A{}", half + 2));
        // 3n 搜尋走訪只走一步（無查詢提示一次），後續 j 單步。
        let mut s = Harness::new(80, 20);
        put_cell(&mut s, 0, 2, "hit");
        s.press(KeyCode::Char('/'));
        for ch in "hit".chars() {
            s.press(KeyCode::Char(ch));
        }
        s.press(KeyCode::Enter);
        assert_eq!(s.state.cursor_a1(), "C1");
        s.state.cursor_row = 0;
        s.state.cursor_col = 0;
        press_digits(&mut s, "3");
        s.press(KeyCode::Char('n'));
        assert_eq!(s.state.cursor_a1(), "C1");
        s.render();
        assert!(
            s.buffer_text().contains("C1"),
            "3n must step once to C1:\n{}",
            s.buffer_text()
        );
        // 3u 復原報錯一次（空棧）後 j 單步。
        let mut u = Harness::new(80, 20);
        press_digits(&mut u, "3");
        u.press(KeyCode::Char('u'));
        u.render();
        assert!(
            compact(&u.buffer_text()).contains("無可復原"),
            "3u must report once:\n{}",
            u.buffer_text()
        );
        u.press(KeyCode::Char('j'));
        assert_eq!(u.state.cursor_a1(), "A2");
    }

    #[test]
    fn pending_cleared_on_help_toggle_insert_cmdline() {
        // #32：開啟一覽、切換 Vim 開關、進入 Insert 與命令列時待定丟棄。
        // 29 + ? 開關後 j 單步。
        let mut h = Harness::new(80, 20);
        press_digits(&mut h, "29");
        h.press(KeyCode::Char('?'));
        assert!(h.state.help_visible);
        h.press(KeyCode::Esc);
        assert!(!h.state.help_visible);
        h.press(KeyCode::Char('j'));
        assert_eq!(h.state.cursor_a1(), "A2");
        // 29 + 切換開關（關再開）後 j 單步。
        let mut v = Harness::new(80, 20);
        press_digits(&mut v, "29");
        v.press_with_mods(
            KeyCode::Char('o'),
            KeyModifiers::CONTROL | KeyModifiers::ALT,
        );
        v.press_with_mods(
            KeyCode::Char('o'),
            KeyModifiers::CONTROL | KeyModifiers::ALT,
        );
        v.render();
        assert!(
            v.buffer_text().contains("vim:on"),
            "must be back on:\n{}",
            v.buffer_text()
        );
        v.press(KeyCode::Char('j'));
        assert_eq!(v.state.cursor_a1(), "A2");
        // 29 + i 進 Insert 再取消後 j 單步。
        let mut ins = Harness::new(80, 20);
        press_digits(&mut ins, "29");
        ins.press(KeyCode::Char('i'));
        ins.press(KeyCode::Esc);
        ins.press(KeyCode::Char('j'));
        assert_eq!(ins.state.cursor_a1(), "A2");
        // 29 + : 進命令列再取消後 j 單步。
        let mut c = Harness::new(80, 20);
        press_digits(&mut c, "29");
        c.press(KeyCode::Char(':'));
        c.press(KeyCode::Esc);
        c.press(KeyCode::Char('j'));
        assert_eq!(c.state.cursor_a1(), "A2");
        // 29 + / 進搜尋再取消後 j 單步。
        let mut se = Harness::new(80, 20);
        press_digits(&mut se, "29");
        se.press(KeyCode::Char('/'));
        se.press(KeyCode::Esc);
        se.press(KeyCode::Char('j'));
        assert_eq!(se.state.cursor_a1(), "A2");
    }

    #[test]
    fn unmapped_and_visual_insert_discard_pending_without_pollution() {
        // #32：無綁定鍵與 Visual 下 i/a 亦丟棄待定，不污染後續。
        let mut h = Harness::new(80, 20);
        press_digits(&mut h, "3");
        h.press(KeyCode::Char('q'));
        assert_eq!(h.state.cursor_a1(), "A1");
        h.press(KeyCode::Char('j'));
        assert_eq!(h.state.cursor_a1(), "A2");
        // Visual 下 3i 忽略本鍵但丟棄數字，後續 j 只走一格且選取為單步。
        let mut vv = Harness::new(80, 20);
        vv.press(KeyCode::Char('v'));
        press_digits(&mut vv, "3");
        vv.press(KeyCode::Char('i'));
        assert_eq!(vv.state.cursor_a1(), "A1");
        vv.press(KeyCode::Char('j'));
        assert_eq!(vv.state.cursor_a1(), "A2");
        assert_eq!(vv.state.selected_bounds(), (0, 0, 1, 0));
        vv.render();
        assert!(
            vv.buffer_text().contains("Sheet1!A1:A2"),
            "visual residue must be single step:\n{}",
            vv.buffer_text()
        );
    }

    #[test]
    fn visual_count_then_v_exits_selection_and_discards_count() {
        // #55：Visual 下 `3v` 退出選取並丟棄待定數字，後續 j 只走一格。
        let mut h = Harness::new(80, 20);
        h.press(KeyCode::Char('v'));
        press_digits(&mut h, "3");
        h.press(KeyCode::Char('v'));
        assert_eq!(h.state.mode, Mode::Normal);
        assert_eq!(h.state.anchor, None);
        assert_eq!(h.state.cursor_a1(), "A1");
        h.press(KeyCode::Char('j'));
        assert_eq!(h.state.cursor_a1(), "A2");
    }

    #[test]
    fn visual_count_then_unmapped_key_discards_count_and_keeps_selection() {
        // #55：Visual 下 `3z` 忽略 z、丟棄待定數字，錨點保留且後續 j 單步。
        let mut h = Harness::new(80, 20);
        h.press(KeyCode::Char('v'));
        press_digits(&mut h, "3");
        h.press(KeyCode::Char('z'));
        assert_eq!(h.state.mode, Mode::Visual);
        assert_eq!(h.state.anchor, Some((0, 0)));
        assert_eq!(h.state.cursor_a1(), "A1");
        h.press(KeyCode::Char('j'));
        assert_eq!(h.state.cursor_a1(), "A2");
        assert_eq!(h.state.selected_bounds(), (0, 0, 1, 0));
    }

    #[test]
    fn help_documents_numeric_prefix_semantics() {
        // #32：一覽載明 N+hjkl、N+G、N+gg、N+w/b。
        let mut h = Harness::new(100, 80);
        h.press(KeyCode::Char('?'));
        assert!(h.state.help_visible);
        h.render();
        let text = h.buffer_text();
        for want in ["N+hjkl", "N+G", "N+gg", "N+w/b"] {
            assert!(text.contains(want), "help must document {want}:\n{text}");
        }
    }

    #[test]
    fn arrow_prefix_help_and_behavior_parity() {
        // Review fix 回歸鎖：方向鍵單步開關無關，但 N+ 重複須 Vim 開啟；
        // 一覽文案須同時反映兩者（key 保持 `方向鍵` 穩定）。
        let mut h = Harness::new(100, 80);
        h.press(KeyCode::Char('?'));
        assert!(h.state.help_visible);
        h.render();
        let text = h.buffer_text();
        assert!(
            compact(&text).contains("方向鍵"),
            "help must keep 方向鍵 key:\n{text}"
        );
        assert!(
            compact(&text).contains("Vim開啟時"),
            "arrow help must clarify prefix needs vim on:\n{text}"
        );
        h.press(KeyCode::Esc);
        // Vim 開啟時 N+方向鍵重複 N 格（與 hjkl 同語義）。
        press_digits(&mut h, "3");
        h.press(KeyCode::Down);
        assert_eq!(h.state.cursor_a1(), "A4");
        // Vim 關閉時方向鍵仍單步，數字不累積。
        let mut off = Harness::new(80, 20);
        off.state.vim_enabled = false;
        press_digits(&mut off, "3");
        off.press(KeyCode::Down);
        assert_eq!(off.state.cursor_a1(), "A2");
    }

    #[test]
    fn pending_display_vanishes_after_discard_without_status_conflict() {
        // #32：待定顯示執行或清除後消失，與既有狀態訊息不衝突。
        let mut h = Harness::new(80, 20);
        press_digits(&mut h, "3");
        h.render();
        assert!(
            status_text(&h).contains('3'),
            "status must show pending 3:\n{}",
            h.buffer_text()
        );
        // 3y 捨棄後：待定消失，複製訊息仍在。
        h.press(KeyCode::Char('y'));
        h.render();
        let st = status_text(&h);
        assert!(
            compact(&st).contains("已複製"),
            "status must keep copy message:\n{}",
            h.buffer_text()
        );
        assert!(
            !st.contains(" 3 ") && !st.contains(" 3\n"),
            "pending 3 must vanish after discard:\n{}",
            h.buffer_text()
        );
        // 待定 + Esc 清除後消失且 j 單步。
        press_digits(&mut h, "29");
        h.render();
        assert!(status_text(&h).contains("29"));
        h.press(KeyCode::Esc);
        h.render();
        assert!(
            !status_text(&h).contains("29"),
            "pending must vanish after Esc:\n{}",
            h.buffer_text()
        );
        h.press(KeyCode::Char('j'));
        assert_eq!(h.state.cursor_a1(), "A2");
    }

    #[test]
    fn paste_single_line_lands_fully_and_enter_confirms() {
        // #40：3000 字單行一次完整進緩衝；Enter 逐字元落格（不截斷）。
        use crate::model::Value;
        let mut h = Harness::new(80, 20);
        let text = format!("{}ZTAIL", "A".repeat(2995));
        assert_eq!(text.chars().count(), 3000);
        h.press(KeyCode::Char('i'));
        h.paste(&text);
        assert_eq!(h.state.mode, Mode::Insert, "paste must not change mode");
        assert_eq!(editing(&h.state).text(), text, "paste must land in full");
        assert_eq!(
            editing(&h.state).cursor(),
            3000,
            "cursor must advance to the end"
        );
        assert_eq!(
            h.state.undo_stack.len(),
            0,
            "buffer edit must not push undo"
        );
        h.press(KeyCode::Enter);
        assert_eq!(h.state.mode, Mode::Normal);
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (1, 0));
        assert_eq!(
            h.state.workbook.sheets[0].get(0, 0).value,
            Value::Text(text),
            "confirmed cell must match paste char-for-char"
        );
        assert_eq!(h.state.undo_stack.len(), 1, "one confirm = one undo entry");
    }

    #[test]
    fn paste_inserts_from_current_text_cursor_mid_buffer() {
        // #40：文字游標不在文尾時自文字游標處插入，文字游標推進到插入內容之後。
        let mut h = Harness::new(80, 20);
        put_text(&mut h, 0, 0, "Hi");
        h.press(KeyCode::Char('i'));
        h.press(KeyCode::Right); // 文字游標在 H 與 i 之間。
        h.paste("XY");
        assert_eq!(editing(&h.state).text(), "HXYi");
        assert_eq!(editing(&h.state).cursor(), 3);
        h.press(KeyCode::Enter);
        assert_eq!(h.state.cell_display(0, 0), "HXYi");
    }

    #[test]
    fn paste_drops_control_chars_and_keeps_cjk_emoji_whole() {
        // #40：ESC／BS／BEL／DEL 不入緩衝；CJK 與 emoji 以字元完整保留。
        //（定位點／換行的分段鍵義由 #41 測試覆蓋。）
        use crate::model::Value;
        let mut h = Harness::new(80, 20);
        h.press(KeyCode::Char('i'));
        h.paste("公\x1b\x08\x07\x7f文😀");
        assert_eq!(
            h.state.mode,
            Mode::Insert,
            "paste must never confirm/cancel"
        );
        assert_eq!(editing(&h.state).text(), "公文😀");
        assert_eq!(editing(&h.state).cursor(), 3);
        assert_eq!(editing(&h.state).buffer(), vec!['公', '文', '😀']);
        h.press(KeyCode::Enter);
        assert_eq!(
            h.state.workbook.sheets[0].get(0, 0).value,
            Value::Text("公文😀".to_string())
        );
    }

    #[test]
    fn paste_drops_c1_controls_in_insert_and_cmdline() {
        // #38：C1（U+0080–U+009F）與 DEL 同屬控制字元，Insert 與命令列緩衝
        // 都不得收；一般字元照常保留。
        let mut h = Harness::new(80, 20);
        h.press(KeyCode::Char('i'));
        h.paste("a\u{85}b\u{9b}c");
        assert_eq!(editing(&h.state).text(), "abc");
        h.press(KeyCode::Esc);
        h.press(KeyCode::Char(':'));
        h.paste("a\u{85}b\u{9b}c");
        assert_eq!(h.state.cmd_text(), "abc");
    }

    #[test]
    fn paste_formula_prefix_matches_typing_on_confirm() {
        // #40：`=` 開頭貼上照既有輸入規則成為公式，與逐字打字結果一致。
        use crate::model::Value;
        let mut h = Harness::new(80, 20);
        h.press(KeyCode::Char('i'));
        h.paste("=1+2");
        h.press(KeyCode::Enter);
        let mut typed = Harness::new(80, 20);
        typed.press(KeyCode::Char('i'));
        type_str(&mut typed, "=1+2");
        typed.press(KeyCode::Enter);
        assert_eq!(
            h.state.workbook.sheets[0].get(0, 0),
            typed.state.workbook.sheets[0].get(0, 0),
            "pasted formula must equal typed formula"
        );
        assert_eq!(
            h.state.workbook.sheets[0].get(0, 0).value,
            Value::Number(3.0)
        );
    }

    #[test]
    fn paste_renders_full_buffer_without_extra_key() {
        // #40：貼上後第一次 render 即反映緩衝（超長時格內捲動顯示文字游標附近）。
        let mut h = Harness::new(80, 20);
        h.press(KeyCode::Char('i'));
        h.paste("hello paste");
        h.render();
        let text = h.buffer_text();
        assert!(
            text.contains("hello paste"),
            "first frame must show buffer:\n{text}"
        );
        assert!(text.contains("[I]"), "must still show Insert mode:\n{text}");

        let mut long = Harness::new(80, 20);
        long.press(KeyCode::Char('i'));
        let long_text = format!("{}ZTAILZ", "A".repeat(2994));
        long.paste(&long_text);
        long.render();
        let text = long.buffer_text();
        assert!(
            text.contains("ZTAILZ"),
            "first frame must show tail near text cursor:\n{text}"
        );
    }

    #[test]
    fn paste_cmdline_and_search_insert_without_executing() {
        // #40：命令列／搜尋只插入一般字元、控制字元忽略，貼上永不代按 Enter。
        let mut h = Harness::new(80, 20);
        // `:q!` 貼上只進緩衝：不執行、不離開、模式不變。
        h.press(KeyCode::Char(':'));
        h.paste("q!\r\n");
        assert_eq!(h.state.mode, Mode::CommandLine);
        assert_eq!(h.state.cmd_text(), "q!");
        assert_eq!(h.state.cmd_cursor, 2);
        h.render();
        assert!(
            h.buffer_text().contains(":q!"),
            "input line must render pasted buffer:\n{}",
            h.buffer_text()
        );
        h.press(KeyCode::Esc);
        assert_eq!(h.state.mode, Mode::Normal);
        // 裸 `:q` 亦不執行（不離開）。
        h.press(KeyCode::Char(':'));
        h.paste("q");
        assert_eq!(h.state.mode, Mode::CommandLine);
        assert_eq!(h.state.cmd_text(), "q");
        h.press(KeyCode::Esc);
        // 文字游標不在文尾：自 `cmd_cursor` 插入。
        h.press(KeyCode::Char(':'));
        h.press(KeyCode::Char('w'));
        h.press(KeyCode::Left);
        h.paste("XY");
        assert_eq!(h.state.cmd_text(), "XYw");
        assert_eq!(h.state.cmd_cursor, 2);
        h.press(KeyCode::Esc);
        // 控制字元全部忽略。
        h.press(KeyCode::Char(':'));
        h.paste("a\x1b\x08\x07\x7f\t\n\rb");
        assert_eq!(h.state.cmd_text(), "ab");
        assert_eq!(h.state.cmd_cursor, 2);
        h.press(KeyCode::Esc);
        // `/q` 貼上（含 `\r`）：不執行搜尋、格游標不動、無查詢。
        put_cell(&mut h, 1, 1, "q");
        h.state.cursor_row = 0;
        h.state.cursor_col = 0;
        h.press(KeyCode::Char('/'));
        h.paste("q\r");
        assert_eq!(h.state.mode, Mode::Search);
        assert_eq!(h.state.cmd_text(), "q");
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (0, 0));
        assert!(h.state.search_query.is_none(), "paste must not run search");
        h.press(KeyCode::Esc);
    }

    /// #41 分段貼上表驅動案例；期望格內容為 `cell_display` 所見（公式為求值
    /// 結果），未列出的格不驗。
    struct PasteSegCase {
        name: &'static str,
        setup: fn(&mut Harness),
        text: &'static str,
        cells: &'static [((usize, usize), &'static str)],
        cursor: (usize, usize),
        mode: Mode,
        buffer: &'static str,
    }

    /// 表驅動案例預設前置：自 A1 以空緩衝進 Insert。
    fn insert_at_a1(h: &mut Harness) {
        h.press(KeyCode::Char('i'));
    }

    /// 套用單一分段貼上案例並驗外部可觀察結果；緩衝單行不變量一律驗。
    fn assert_paste_seg_case(case: &PasteSegCase) {
        let mut h = Harness::new(80, 20);
        (case.setup)(&mut h);
        h.paste(case.text);
        for ((row, col), want) in case.cells {
            assert_eq!(
                h.state.cell_display(*row, *col),
                *want,
                "{}: cell ({row},{col})",
                case.name
            );
        }
        assert_eq!(
            (h.state.cursor_row, h.state.cursor_col),
            case.cursor,
            "{}: 格游標",
            case.name
        );
        assert_eq!(h.state.mode, case.mode, "{}: 模式", case.name);
        match h.state.editor.as_ref() {
            Some(editor) => {
                assert_eq!(editor.text(), case.buffer, "{}: 編輯緩衝", case.name);
                assert!(
                    editor.buffer().iter().all(|c| *c != '\n' && *c != '\t'),
                    "{}: 緩衝必須維持單行: {:?}",
                    case.name,
                    editor.buffer()
                );
            }
            None => {
                assert_eq!(
                    case.mode,
                    Mode::Normal,
                    "{}: 無編輯器必為 Normal",
                    case.name
                );
                assert_eq!(case.buffer, "", "{}: 無編輯器即無緩衝", case.name);
            }
        }
    }

    #[test]
    fn paste_segmentation_table_lands_tab_and_newline_cells() {
        // #41：定位點換欄、換行下移一列並回到貼上起始欄；`\r\n`／孤立 `\r`
        // 正規化為一次換列；空段只移動不寫入；尾端分隔符回 Normal。
        let cases: [PasteSegCase; 16] = [
            PasteSegCase {
                name: "多行逐列",
                setup: insert_at_a1,
                text: "a\nb\nc",
                cells: &[((0, 0), "a"), ((1, 0), "b")],
                cursor: (2, 0),
                mode: Mode::Insert,
                buffer: "c",
            },
            PasteSegCase {
                name: "定位點換欄接換列",
                setup: insert_at_a1,
                text: "a\tb\nc",
                cells: &[((0, 0), "a"), ((0, 1), "b")],
                cursor: (1, 0),
                mode: Mode::Insert,
                buffer: "c",
            },
            PasteSegCase {
                name: "定位點換行混合兩列",
                setup: insert_at_a1,
                text: "a\tb\nc\td",
                cells: &[((0, 0), "a"), ((0, 1), "b"), ((1, 0), "c")],
                cursor: (1, 1),
                mode: Mode::Insert,
                buffer: "d",
            },
            PasteSegCase {
                name: "自 B1 起換行回起始欄",
                setup: |h| {
                    h.state.cursor_col = 1;
                    h.press(KeyCode::Char('i'));
                },
                text: "a\tb\nc",
                cells: &[((0, 1), "a"), ((0, 2), "b")],
                cursor: (1, 1),
                mode: Mode::Insert,
                buffer: "c",
            },
            PasteSegCase {
                name: "CRLF 視為一次換列",
                setup: insert_at_a1,
                text: "a\r\nb",
                cells: &[((0, 0), "a")],
                cursor: (1, 0),
                mode: Mode::Insert,
                buffer: "b",
            },
            PasteSegCase {
                name: "孤立 CR 視為一次換列",
                setup: insert_at_a1,
                text: "a\rb",
                cells: &[((0, 0), "a")],
                cursor: (1, 0),
                mode: Mode::Insert,
                buffer: "b",
            },
            PasteSegCase {
                name: "連續 CR 各為一次換列",
                setup: |h| {
                    put_text(h, 1, 0, "keep");
                    h.press(KeyCode::Char('i'));
                },
                text: "a\r\r\nb",
                cells: &[((0, 0), "a"), ((1, 0), "keep")],
                cursor: (2, 0),
                mode: Mode::Insert,
                buffer: "b",
            },
            PasteSegCase {
                name: "空段跳列不寫入既有值",
                setup: |h| {
                    put_text(h, 1, 0, "keep");
                    h.press(KeyCode::Char('i'));
                },
                text: "a\n\nb",
                cells: &[((0, 0), "a"), ((1, 0), "keep")],
                cursor: (2, 0),
                mode: Mode::Insert,
                buffer: "b",
            },
            PasteSegCase {
                name: "空段跳欄不寫入既有值",
                setup: |h| {
                    put_text(h, 0, 1, "keep");
                    h.press(KeyCode::Char('i'));
                },
                text: "a\t\tb",
                cells: &[((0, 0), "a"), ((0, 1), "keep")],
                cursor: (0, 2),
                mode: Mode::Insert,
                buffer: "b",
            },
            PasteSegCase {
                name: "尾端換行回 Normal",
                setup: insert_at_a1,
                text: "a\n",
                cells: &[((0, 0), "a")],
                cursor: (1, 0),
                mode: Mode::Normal,
                buffer: "",
            },
            PasteSegCase {
                name: "連續尾端分隔符回 Normal",
                setup: insert_at_a1,
                text: "a\n\n",
                cells: &[((0, 0), "a")],
                cursor: (2, 0),
                mode: Mode::Normal,
                buffer: "",
            },
            PasteSegCase {
                name: "尾端換行後控制字元不算內容",
                setup: insert_at_a1,
                text: "a\n\x1b\x08\x7f",
                cells: &[((0, 0), "a")],
                cursor: (1, 0),
                mode: Mode::Normal,
                buffer: "",
            },
            PasteSegCase {
                name: "前導分隔符空緩衝只移動",
                setup: insert_at_a1,
                text: "\nb",
                cells: &[],
                cursor: (1, 0),
                mode: Mode::Insert,
                buffer: "b",
            },
            PasteSegCase {
                name: "前導分隔符先確認既有格文字",
                setup: |h| {
                    put_text(h, 0, 0, "x");
                    h.press(KeyCode::Char('i'));
                },
                text: "\nb",
                cells: &[((0, 0), "x")],
                cursor: (1, 0),
                mode: Mode::Insert,
                buffer: "b",
            },
            PasteSegCase {
                name: "首段自文字游標插入",
                setup: |h| {
                    put_text(h, 0, 0, "hello");
                    h.press(KeyCode::Char('i'));
                    h.press(KeyCode::Right);
                    h.press(KeyCode::Right);
                },
                text: "XY\nZ",
                cells: &[((0, 0), "heXYllo")],
                cursor: (1, 0),
                mode: Mode::Insert,
                buffer: "Z",
            },
            PasteSegCase {
                name: "控制字元忽略且 CJK 完整",
                setup: insert_at_a1,
                text: "公\t文😀\n好",
                cells: &[((0, 0), "公"), ((0, 1), "文😀")],
                cursor: (1, 0),
                mode: Mode::Insert,
                buffer: "好",
            },
        ];
        for case in &cases {
            assert_paste_seg_case(case);
        }
    }

    #[test]
    fn paste_segmentation_final_segment_stays_insert_until_enter() {
        // #41／US2、US3、US27：貼上停在最後一格的 Insert，Enter 才落格並下移；
        // 狀態列即時反映模態與位址（無需補按鍵）。
        use crate::model::Value;
        let mut h = Harness::new(80, 20);
        h.press(KeyCode::Char('i'));
        h.paste("a\nb\nc");
        assert_eq!(h.state.mode, Mode::Insert);
        assert_eq!(h.state.cursor_a1(), "A3");
        assert_eq!(editing(&h.state).text(), "c");
        assert_eq!(h.state.undo_stack.len(), 2, "前兩段各確認一筆");
        h.render();
        let text = h.buffer_text();
        assert!(text.contains("[I]"), "狀態列須顯示 Insert:\n{text}");
        assert!(text.contains("Sheet1!A3"), "狀態列須顯示 A3:\n{text}");
        h.press(KeyCode::Enter);
        assert_eq!(h.state.mode, Mode::Normal);
        assert_eq!(h.state.cursor_a1(), "A4");
        assert_eq!(
            h.state.workbook.sheets[0].get(2, 0).value,
            Value::Text("c".to_string()),
            "Enter 確認最後一段"
        );
        assert_eq!(h.state.undo_stack.len(), 3, "Enter 確認亦一筆");
    }

    #[test]
    fn paste_segmentation_trailing_separator_ends_normal_without_empty_insert() {
        // #41／US9：尾端分隔符確認後回 Normal；後續鍵走 Normal 移動，不留空 Insert。
        let mut h = Harness::new(80, 20);
        put_text(&mut h, 1, 0, "kept");
        h.press(KeyCode::Char('i'));
        h.paste("a\n");
        assert_eq!(h.state.mode, Mode::Normal);
        assert_eq!(h.state.cursor_a1(), "A2");
        assert!(h.state.editor.is_none(), "尾端分隔符後不得留下編輯工作階段");
        assert_eq!(h.state.cell_display(0, 0), "a");
        assert_eq!(h.state.cell_display(1, 0), "kept", "跳過的格不寫入");
        h.press(KeyCode::Char('j'));
        assert_eq!(h.state.cursor_a1(), "A3", "j 必須是 Normal 移動");
        assert_eq!(h.state.cell_display(1, 0), "kept");
        assert_eq!(h.state.undo_stack.len(), 1);
    }

    #[test]
    fn paste_segmentation_undo_grain_and_dirty_only_on_change() {
        // #41／US20、US22：每次確認一筆 undo、內容未變不入棧；空段不寫入；
        // 後續段取代目標格既有內容；undo 逐段還原。
        let mut h = Harness::new(80, 20);
        put_text(&mut h, 1, 0, "mid");
        put_text(&mut h, 2, 0, "keep");
        let saved = save_baseline(&mut h);
        h.press(KeyCode::Char('i'));
        h.paste("a\n\nb");
        assert_eq!(h.state.cell_display(0, 0), "a");
        assert_eq!(h.state.cell_display(1, 0), "mid", "空段不得清空既有值");
        assert_eq!(h.state.undo_stack.len(), 1, "貼上期間只有 A1 確認");
        assert!(h.state.is_dirty(), "真變更標未存檔");
        assert_eq!(h.state.cursor_a1(), "A3");
        assert_eq!(editing(&h.state).text(), "b");
        h.press(KeyCode::Enter);
        assert_eq!(h.state.undo_stack.len(), 2, "Enter 確認最後一段一筆");
        assert_eq!(h.state.cell_display(2, 0), "b", "後續段取代目標格既有內容");
        h.press(KeyCode::Char('u'));
        assert_eq!(h.state.cell_display(2, 0), "keep", "undo 還原被取代的格");
        assert_eq!(h.state.undo_stack.len(), 1);
        assert_eq!(h.state.redo_stack.len(), 1);
        h.press(KeyCode::Char('u'));
        assert_eq!(h.state.cell_display(0, 0), "", "再 undo 還原 A1");
        assert!(!h.state.is_dirty(), "還原到起點清除未存檔旗標");
        let _ = std::fs::remove_file(&saved);
    }

    #[test]
    fn paste_segmentation_noop_confirm_keeps_history_clean() {
        // #41／US22：段落確認內容未變即 no-op——原文保留、不入棧、不動未存檔
        // 旗標；下一次真變更才入棧。
        let mut h = Harness::new(80, 20);
        put_text(&mut h, 0, 0, "a");
        h.press(KeyCode::Char('i'));
        h.press(KeyCode::Delete); // 清成空緩衝，使首段確認與格內容相同。
        h.paste("a\nb");
        assert_eq!(h.state.cell_display(0, 0), "a", "no-op 確認原文保留");
        assert_eq!(h.state.undo_stack.len(), 0, "no-op 不入棧");
        assert!(!h.state.is_dirty(), "no-op 不動未存檔旗標");
        assert_eq!(h.state.cursor_a1(), "A2");
        assert_eq!(editing(&h.state).text(), "b");
        h.press(KeyCode::Enter);
        assert_eq!(h.state.cell_display(1, 0), "b");
        assert_eq!(h.state.undo_stack.len(), 1, "下一次確認才入棧");
        assert!(h.state.is_dirty());
    }

    #[test]
    fn paste_segmentation_leading_separator_confirms_pending_edit() {
        // #41／US26：首段前的分隔符先確認既有編輯（先編輯一半再貼上）；
        // 空緩衝則只移動不寫入。
        let mut h = Harness::new(80, 20);
        put_text(&mut h, 0, 0, "x");
        h.press(KeyCode::Char('i'));
        type_str(&mut h, "AB");
        h.paste("\nZ");
        assert_eq!(h.state.cell_display(0, 0), "ABx", "既有編輯先確認落格");
        assert_eq!(h.state.undo_stack.len(), 1);
        assert_eq!(h.state.cursor_a1(), "A2");
        assert_eq!(editing(&h.state).text(), "Z");

        let mut empty = Harness::new(80, 20);
        empty.press(KeyCode::Char('i'));
        empty.paste("\nb");
        assert_eq!(empty.state.cell_display(0, 0), "", "空緩衝只移動不寫入");
        assert_eq!(empty.state.cursor_a1(), "A2");
        assert_eq!(editing(&empty.state).text(), "b");
        assert_eq!(empty.state.undo_stack.len(), 0, "純移動不入棧");
        assert!(!empty.state.is_dirty());
    }

    #[test]
    fn paste_segmentation_leading_separator_confirms_pending_deletion() {
        // #38／#41：首段未動過的緩衝若與目標格文字不同（此處使用者先刪光），
        // 分隔符先確認這筆待確認的刪除，不讓它被靜默丟棄；續段空緩衝仍只移動
        // 不寫入（US10）。
        let mut h = Harness::new(80, 20);
        put_text(&mut h, 0, 0, "abc");
        h.press(KeyCode::Char('i'));
        h.press(KeyCode::Delete);
        h.press(KeyCode::Delete);
        h.press(KeyCode::Delete);
        assert_eq!(editing(&h.state).text(), "");
        h.paste("\nZ");
        assert_eq!(h.state.cell_display(0, 0), "", "待確認刪除先落格");
        assert_eq!(h.state.undo_stack.len(), 1, "刪除確認一筆");
        assert_eq!(h.state.cursor_a1(), "A2");
        assert_eq!(editing(&h.state).text(), "Z");
        h.press(KeyCode::Esc); // 取消未確認的 Z（#38 貼上工作階段）。
        h.press(KeyCode::Char('u'));
        assert_eq!(h.state.cell_display(0, 0), "abc", "undo 還原刪除");
        assert_eq!(h.state.undo_stack.len(), 0);

        // 未動過的緩衝與目標格相同：首段 no-op，不寫入、不入棧。
        let mut untouched = Harness::new(80, 20);
        put_text(&mut untouched, 0, 0, "keep");
        untouched.press(KeyCode::Char('i'));
        untouched.paste("\nZ");
        assert_eq!(untouched.state.cell_display(0, 0), "keep");
        assert_eq!(untouched.state.undo_stack.len(), 0, "未變更不入棧");
        assert_eq!(untouched.state.cursor_a1(), "A2");
        assert_eq!(editing(&untouched.state).text(), "Z");
    }

    #[test]
    fn paste_segmentation_cancel_cancels_last_segment_without_history() {
        // #41／US21：取消最後一段——已確認段落保留、目標格原文不變、歷史不
        // 污染（undo 不增、redo 乾淨）。Insert 既有按鍵表中 `Esc` 為確認停
        // 留、`Ctrl-C` 才是取消；#41 的「Esc 取消」依既有鍵義以 `Ctrl-C` 對
        // 應（按鍵表不改動）。
        let mut h = Harness::new(80, 20);
        put_text(&mut h, 1, 0, "keep");
        h.press(KeyCode::Char('i'));
        h.paste("a\nb");
        assert_eq!(h.state.undo_stack.len(), 1, "A1 已確認");
        assert_eq!(editing(&h.state).text(), "b");
        h.press_with_mods(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert_eq!(h.state.mode, Mode::Normal);
        assert_eq!(h.state.cell_display(0, 0), "a", "已確認段落保留");
        assert_eq!(h.state.cell_display(1, 0), "keep", "取消段不落格");
        assert_eq!(h.state.undo_stack.len(), 1, "取消不動歷史");
        assert_eq!(h.state.redo_stack.len(), 0);
    }

    #[test]
    fn paste_segmentation_esc_cancels_unconfirmed_last_segment() {
        // #38／US4、US21（#41 複核）：貼上後未確認前按 `Esc` 取消最後一段——
        // 已確認段落保留、目標格原文不變、歷史不污染。按鍵翻譯表不改：一般
        // Insert（無貼上）的 `Esc` 仍是確認停留。
        let mut h = Harness::new(80, 20);
        put_text(&mut h, 1, 0, "keep");
        h.press(KeyCode::Char('i'));
        h.paste("a\nb");
        h.press(KeyCode::Esc);
        assert_eq!(h.state.mode, Mode::Normal);
        assert_eq!(h.state.cell_display(0, 0), "a", "已確認段落保留");
        assert_eq!(h.state.cell_display(1, 0), "keep", "取消段不落格");
        assert_eq!(h.state.undo_stack.len(), 1, "取消不動歷史");
        assert_eq!(h.state.redo_stack.len(), 0);
        assert!(h.state.editor.is_none(), "取消丟棄編輯器");
        assert_eq!(h.state.cursor_a1(), "A2", "取消停留原位");
    }

    #[test]
    fn paste_esc_cancels_single_line_without_history_or_dirty() {
        // #38／US4、US21：單行貼上後 `Esc` 丟棄整段——模型不動、無 undo／redo、
        // 不動未存檔旗標；一般 Insert（無貼上）的 `Esc` 仍確認落格。
        let mut h = Harness::new(80, 20);
        put_text(&mut h, 0, 0, "orig");
        h.press(KeyCode::Char('i'));
        h.paste("discard");
        h.press(KeyCode::Esc);
        assert_eq!(h.state.mode, Mode::Normal);
        assert_eq!(h.state.cell_display(0, 0), "orig", "模型不受貼上影響");
        assert!(h.state.editor.is_none(), "取消丟棄編輯器");
        assert_eq!(h.state.undo_stack.len(), 0, "取消不入歷史");
        assert_eq!(h.state.redo_stack.len(), 0);
        assert!(!h.state.is_dirty(), "取消不動未存檔旗標");
    }

    #[test]
    fn paste_segmentation_formula_segments_evaluate_like_typing() {
        // #41／US13：每段照既有輸入規則；公式段落格求值、續段保留公式原文。
        use crate::model::Value;
        let mut h = Harness::new(80, 20);
        h.press(KeyCode::Char('i'));
        h.paste("=1+1\n=2+2");
        assert_eq!(
            h.state.workbook.sheets[0].get(0, 0).value,
            Value::Number(2.0)
        );
        assert_eq!(h.state.cell_display(0, 0), "2");
        assert_eq!(h.state.cursor_a1(), "A2");
        assert_eq!(editing(&h.state).text(), "=2+2");
        assert_eq!(h.state.undo_stack.len(), 1);
        h.press(KeyCode::Enter);
        assert_eq!(
            h.state.workbook.sheets[0].get(1, 0).value,
            Value::Number(4.0)
        );
        assert_eq!(h.state.cell_display(1, 0), "4");
        assert_eq!(h.state.undo_stack.len(), 2);
    }

    #[test]
    fn paste_segmentation_control_only_is_noop_mid_edit() {
        // #41：全控制字元（無分隔符）的貼上不動模式、緩衝、文字游標或歷史。
        let mut h = Harness::new(80, 20);
        h.press(KeyCode::Char('i'));
        type_str(&mut h, "hi");
        h.press(KeyCode::Left);
        h.paste("\x1b\x08\x07\x7f");
        assert_eq!(h.state.mode, Mode::Insert);
        assert_eq!(editing(&h.state).text(), "hi");
        assert_eq!(editing(&h.state).cursor(), 1);
        assert_eq!(h.state.undo_stack.len(), 0);
        assert!(!h.state.is_dirty());
    }

    #[test]
    fn paste_segmentation_render_reflects_mode_and_address() {
        // #41／US27：貼上完成後狀態列的模態與位址即時正確；確認過的格標 dirty。
        let mut h = Harness::new(80, 20);
        h.press(KeyCode::Char('i'));
        h.paste("a\tb\nc");
        h.render();
        let st = status_text(&h);
        assert!(st.contains("[I]"), "須顯示 Insert:\n{st}");
        assert!(st.contains("Sheet1!A2"), "須顯示 A2:\n{st}");
        assert!(st.contains("[+]"), "已確認變更須標未存檔:\n{st}");

        let mut done = Harness::new(80, 20);
        done.press(KeyCode::Char('i'));
        done.paste("a\n");
        done.render();
        let st = status_text(&done);
        assert!(st.contains("[N]"), "尾端分隔符後須為 Normal:\n{st}");
        assert!(st.contains("Sheet1!A2"), "須顯示 A2:\n{st}");
    }

    /// #40 貼上忽略情境的狀態快照（簿、格游標、選取、undo/redo 疊、旗標、模式）。
    #[derive(Debug, PartialEq)]
    struct PasteInvariant {
        workbook: Workbook,
        sheet: usize,
        cursor: (usize, usize),
        anchor: Option<(usize, usize)>,
        undo_len: usize,
        redo_len: usize,
        unsaved: bool,
        mode: Mode,
        pending_count: Option<usize>,
        edit_text: String,
        cmd_text: String,
        help_visible: bool,
        help_scroll: usize,
    }

    fn paste_invariant(h: &Harness) -> PasteInvariant {
        PasteInvariant {
            workbook: h.state.workbook.clone(),
            sheet: h.state.sheet,
            cursor: (h.state.cursor_row, h.state.cursor_col),
            anchor: h.state.anchor,
            undo_len: h.state.undo_stack.len(),
            redo_len: h.state.redo_stack.len(),
            unsaved: h.state.is_dirty(),
            mode: h.state.mode,
            pending_count: h.state.pending_count,
            edit_text: h
                .state
                .editor
                .as_ref()
                .map(Editor::text)
                .unwrap_or_default(),
            cmd_text: h.state.cmd_text(),
            help_visible: h.state.help_visible,
            help_scroll: h.state.help_scroll,
        }
    }

    /// #40 貼上忽略案例：情境名稱與建立該情境的按鍵腳本。
    struct PasteSetup {
        name: &'static str,
        setup: fn(&mut Harness),
    }

    #[test]
    fn paste_ignored_in_normal_visual_and_help_overlay() {
        // #40：Normal／Visual／一覽覆蓋中貼上為純忽略——含 undo/redo 深度、
        // 未存檔旗標、選取錨點與格游標全不變；待定前綴亦不動。
        let setups: [PasteSetup; 3] = [
            PasteSetup {
                name: "Normal",
                setup: |_| {},
            },
            PasteSetup {
                name: "Visual",
                setup: |h| {
                    h.press(KeyCode::Char('v'));
                },
            },
            PasteSetup {
                name: "一覽",
                setup: |h| {
                    h.press(KeyCode::Char('?'));
                    h.press(KeyCode::Char('j')); // 捲動一列，貼上不得再動。
                },
            },
        ];
        for setup in setups {
            let mut h = Harness::new(80, 20);
            // 編輯兩格再 undo 一次：undo=1、redo=1、dirty=true、A1 有內容。
            h.press(KeyCode::Char('i'));
            type_str(&mut h, "a");
            h.press(KeyCode::Esc);
            h.press(KeyCode::Char('j'));
            h.press(KeyCode::Char('i'));
            type_str(&mut h, "b");
            h.press(KeyCode::Esc);
            h.press(KeyCode::Char('u'));
            h.state.cursor_row = 2;
            h.state.cursor_col = 2;
            (setup.setup)(&mut h);
            let before = paste_invariant(&h);
            h.paste("?vq:\x1b\r\n貼");
            assert_eq!(
                paste_invariant(&h),
                before,
                "{}: paste must be a pure no-op",
                setup.name
            );
        }
    }

    mod spill_left_tests {
        //! #47：溢出來源欄捲出視窗左緣後，可見空欄仍按絕對欄位顯示正確片段。
        use super::*;

        fn row_line(text: &str, row: usize) -> &str {
            let marker = format!("│{} ", row + 1);
            text.lines()
                .find(|line| line.contains(&marker))
                .unwrap_or_else(|| panic!("row {} must render:\n{text}", row + 1))
        }

        #[test]
        fn spill_off_left_at_left_two_continues_previous_slice() {
            let mut h = Harness::new(100, 20);
            put_text(&mut h, 0, 0, "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ");
            h.state.cursor_row = 2;
            h.state.cursor_col = 2;
            h.state.viewport.left = 2;
            h.render();
            assert_eq!(h.state.viewport.left, 2);
            let text = h.buffer_text();
            let line = row_line(&text, 0);
            assert!(
                line.contains("OPQRSTUVWXYZ"),
                "C must show the slice after B's middle slice:\n{text}"
            );
            assert!(
                !line.contains("CDEFGHIJKLMN"),
                "C must not repeat B's slice:\n{text}"
            );
        }

        #[test]
        fn spill_off_left_blocked_by_offscreen_value() {
            let mut h = Harness::new(100, 20);
            put_text(&mut h, 0, 0, "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ");
            put_text(&mut h, 0, 3, "BLOCK");
            h.state.cursor_row = 2;
            h.state.cursor_col = 4;
            h.state.viewport.left = 4;
            h.render();
            assert_eq!(h.state.viewport.left, 4);
            let text = h.buffer_text();
            let line = row_line(&text, 0);
            assert!(
                !line.contains("KLMNOPQRSTUVWXYZ") && !line.contains("0123456789AB"),
                "offscreen blocker must stop spill before visible E:\n{text}"
            );
            assert!(
                !line.contains("BLOCK"),
                "offscreen blocker itself must stay offscreen:\n{text}"
            );
        }

        #[test]
        fn spill_off_left_stops_at_visible_value() {
            let mut h = Harness::new(100, 20);
            put_text(&mut h, 0, 0, "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ");
            put_text(&mut h, 0, 1, "VISIBLE");
            h.state.cursor_row = 2;
            h.state.cursor_col = 1;
            h.state.viewport.left = 1;
            h.render();
            let text = h.buffer_text();
            let line = row_line(&text, 0);
            assert!(line.contains("VISIBLE"), "blocker must render:\n{text}");
            assert!(
                !line.contains("CDEFGHIJKLMN"),
                "visible blocker must stop the offscreen source:\n{text}"
            );
            assert!(
                !line.contains("OPQRSTUVWXYZ"),
                "nothing may spill past the visible blocker:\n{text}"
            );
        }

        #[test]
        fn spill_off_left_stops_at_cursor_and_fills_after_it_moves_right() {
            let source = "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
            let mut h = Harness::new(100, 20);
            put_text(&mut h, 0, 0, source);
            h.state.cursor_row = 0;
            h.state.cursor_col = 5; // F blocks.
            h.state.viewport.left = 2;
            h.render();
            assert_eq!(h.state.viewport.left, 2);
            let text = h.buffer_text();
            let line = row_line(&text, 0);
            for want in ["OPQRSTUVWXYZ", "abcdefghijkl", "mnopqrstuvwx"] {
                assert!(line.contains(want), "C..E must show {want}:\n{text}");
            }
            assert!(
                !line.contains("yz"),
                "F cursor cell must block its own slice:\n{text}"
            );

            h.state.cursor_col = 6; // G blocks; F is now empty and gets filled.
            h.render();
            assert_eq!(h.state.viewport.left, 2);
            let text = h.buffer_text();
            let line = row_line(&text, 0);
            for want in ["OPQRSTUVWXYZ", "abcdefghijkl", "mnopqrstuvwx", "yz"] {
                assert!(line.contains(want), "C..F must show {want}:\n{text}");
            }
        }

        #[test]
        fn spill_off_left_blocked_by_visual_selection() {
            let mut h = Harness::new(100, 20);
            put_text(&mut h, 0, 0, "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ");
            h.state.anchor = Some((0, 0));
            h.state.cursor_row = 0;
            h.state.cursor_col = 5;
            h.state.mode = Mode::Visual;
            h.state.viewport.left = 2;
            h.render();
            assert_eq!(h.state.viewport.left, 2);
            let text = h.buffer_text();
            let line = row_line(&text, 0);
            assert!(
                !line.contains("OPQRSTUVWXYZ"),
                "selected offscreen/visible cells must block spill:\n{text}"
            );
        }

        #[test]
        fn spill_off_left_disabled_by_wrap_and_restored_when_off() {
            let mut h = Harness::new(100, 20);
            put_text(&mut h, 0, 0, "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ");
            h.state.cursor_row = 2;
            h.state.cursor_col = 1;
            h.state.viewport.left = 1;
            h.state.wrap_enabled = true;
            h.render();
            let wrapped = h.buffer_text();
            assert!(
                !row_line(&wrapped, 0).contains("CDEFGHIJKLMN"),
                "wrap on must not borrow offscreen columns:\n{wrapped}"
            );
            h.state.wrap_enabled = false;
            h.render();
            let off = h.buffer_text();
            assert!(
                row_line(&off, 0).contains("CDEFGHIJKLMN"),
                "wrap off must restore cross-window spill:\n{off}"
            );
        }

        #[test]
        fn spill_off_left_cjk_never_splits_wide_char() {
            let mut h = Harness::new(100, 20);
            put_text(&mut h, 0, 0, "中文測試長文本內容繼續延伸更多字元");
            h.state.workbook.sheets[0].set_col_width(0, 5).unwrap();
            h.state.cursor_row = 2;
            h.state.cursor_col = 1;
            h.state.viewport.left = 1;
            h.render();
            assert_eq!(h.state.viewport.left, 1);
            let text = h.buffer_text();
            let compact_line = compact(row_line(&text, 0));
            assert!(
                compact_line.contains("測試長文本內容"),
                "B must show whole CJK characters after the boundary:\n{text}"
            );
            assert!(
                !compact_line.contains("中測"),
                "a half-character boundary must not shift or duplicate text:\n{text}"
            );

            // 來源可見時 B 的續行片段必須相同，證明切分規則只有一套。
            let mut visible = Harness::new(100, 20);
            put_text(&mut visible, 0, 0, "中文測試長文本內容繼續延伸更多字元");
            visible.state.workbook.sheets[0]
                .set_col_width(0, 5)
                .unwrap();
            visible.state.cursor_row = 2;
            visible.state.cursor_col = 0;
            visible.render();
            let visible_text = visible.buffer_text();
            let visible_line = compact(row_line(&visible_text, 0));
            assert!(
                visible_line.contains("測試長文本內容"),
                "source-visible spill must match the offscreen slice:\n{visible_text}"
            );
        }

        #[test]
        fn spill_off_left_source_ending_before_viewport_stays_blank() {
            let mut short = Harness::new(100, 20);
            put_text(&mut short, 0, 0, "0123456789XYABC");
            short.state.cursor_row = 2;
            short.state.cursor_col = 1;
            short.state.viewport.left = 1;
            short.render();
            assert!(
                row_line(&short.buffer_text(), 0).contains("ABC"),
                "left=1 should show the tail in offscreen B"
            );

            let mut h = Harness::new(100, 20);
            put_text(&mut h, 0, 0, "0123456789XYABC");
            h.state.cursor_row = 2;
            h.state.cursor_col = 2;
            h.state.viewport.left = 2;
            h.render();
            let text = h.buffer_text();
            assert!(
                !text.contains("ABC"),
                "source must end before the viewport and leave it blank:\n{text}"
            );
        }

        #[test]
        fn spill_off_left_short_source_never_borrows() {
            let mut h = Harness::new(100, 20);
            put_text(&mut h, 0, 0, "short");
            h.state.cursor_row = 2;
            h.state.cursor_col = 1;
            h.state.viewport.left = 1;
            h.render();
            let text = h.buffer_text();
            assert!(
                !text.contains("short"),
                "source fitting its column must not appear when offscreen:\n{text}"
            );
        }

        #[test]
        fn spill_off_left_rows_continue_independently() {
            let mut h = Harness::new(100, 20);
            put_text(&mut h, 0, 0, "ROWONE012345ABCDEFGHIJKLMNOPQRSTUVWXYZ");
            put_text(&mut h, 1, 0, "ROWTWO987654ZYXWVUTSRQPONMLKJIHGFEDCBA");
            h.state.cursor_row = 2;
            h.state.cursor_col = 1;
            h.state.viewport.left = 1;
            h.render();
            let text = h.buffer_text();
            let first = row_line(&text, 0);
            let second = row_line(&text, 1);
            assert!(first.contains("ABCDEFGHIJKL"), "row1 slice:\n{text}");
            assert!(second.contains("ZYXWVUTSRQPO"), "row2 slice:\n{text}");
            assert!(
                !first.contains("ZYXWVUTSRQPO") && !second.contains("ABCDEFGHIJKL"),
                "rows must not share continuation:\n{text}"
            );
        }

        #[test]
        fn spill_off_left_uses_actual_column_widths() {
            let mut h = Harness::new(100, 20);
            put_text(&mut h, 0, 0, "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ");
            h.state.workbook.sheets[0].set_col_width(0, 10).unwrap();
            h.state.workbook.sheets[0].set_col_width(1, 4).unwrap();
            h.state.workbook.sheets[0].set_col_width(2, 12).unwrap();
            h.state.cursor_row = 2;
            h.state.cursor_col = 1;
            h.state.viewport.left = 1;
            h.render();
            let text = h.buffer_text();
            let line = row_line(&text, 0);
            assert!(line.contains("ABCD"), "B width 4:\n{text}");
            assert!(line.contains("EFGHIJKLMNOP"), "C width 12:\n{text}");
            assert!(
                !line.contains("ABCDE"),
                "B must not take C's wider slice:\n{text}"
            );
        }

        #[test]
        fn spill_off_left_uses_computed_formula_value() {
            let mut h = Harness::new(100, 20);
            put_cell(
                &mut h,
                0,
                0,
                "=\"0123456789\"&\"ABCDEFGHIJKLMNOPQRSTUVWXYZ\"",
            );
            engine_recalc(&mut h.state);
            assert_eq!(
                h.state.cell_display(0, 0),
                "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ"
            );
            h.state.cursor_row = 2;
            h.state.cursor_col = 1;
            h.state.viewport.left = 1;
            h.render();
            let text = h.buffer_text();
            let line = row_line(&text, 0);
            assert!(line.contains("CDEFGHIJKLMN"), "computed tail:\n{text}");
            assert!(
                !line.contains("&"),
                "formula source must not render literally:\n{text}"
            );
        }

        #[test]
        fn spill_off_left_empty_display_formula_is_not_a_blocker() {
            let mut h = Harness::new(100, 20);
            put_text(&mut h, 0, 0, "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ");
            put_cell(&mut h, 0, 1, "=\"\"");
            engine_recalc(&mut h.state);
            assert_eq!(
                h.state.cell_display(0, 1),
                "",
                "empty formula result must be empty display"
            );
            h.state.cursor_row = 2;
            h.state.cursor_col = 2;
            h.state.viewport.left = 2;
            h.render();
            assert_eq!(h.state.viewport.left, 2);
            let text = h.buffer_text();
            let line = row_line(&text, 0);
            // A (12) + B (12) prefix offscreen; C starts at source index 24.
            assert!(
                line.contains("OPQRSTUVWXYZ"),
                "C must show the absolute slice, not treat B's empty formula as a blocker:\n{text}"
            );
            assert!(
                !line.contains("=\"\""),
                "empty formula source must not render literally:\n{text}"
            );
        }

        #[test]
        fn spill_off_left_number_bool_error_follow_absolute_positions() {
            let mut h = Harness::new(100, 20);
            put_cell(&mut h, 0, 0, "1234567890");
            put_cell(&mut h, 1, 0, "FALSE");
            put_cell(&mut h, 2, 0, "=1/0");
            engine_recalc(&mut h.state);
            assert_eq!(h.state.cell_display(0, 0), "1234567890");
            assert_eq!(h.state.cell_display(1, 0), "FALSE");
            assert_eq!(h.state.cell_display(2, 0), "#DIV/0!");
            h.state.workbook.sheets[0].set_col_width(0, 4).unwrap();
            h.state.cursor_row = 5;
            h.state.cursor_col = 1;
            h.state.viewport.left = 1;
            h.render();
            let text = h.buffer_text();
            // left=1: B is the first visible column at x=7, width 12.
            let col_b = |row: usize| -> String {
                row_line(&text, row)
                    .chars()
                    .skip(7)
                    .take(12)
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            };
            assert_eq!(col_b(0), "567890", "number continuation:\n{text}");
            assert_eq!(col_b(1), "E", "boolean continuation past width 4:\n{text}");
            assert_eq!(col_b(2), "/0!", "error continuation:\n{text}");
            assert!(
                !text.contains("1234567890") && !text.contains("FALSE"),
                "sources must stay offscreen, not re-pasted:\n{text}"
            );
        }

        #[test]
        fn spill_off_left_right_edge_truncates_inside_grid() {
            // 12-char blocks are unique so a repeated chunk cannot fake either assertion.
            let source = concat!(
                "HEAD00000001",
                "ABCDEFGHIJ02",
                "KLMNOPQRST03",
                "UVWXYZabcd04",
                "efghijklmn05",
                "opqrstuvwx06",
                "yz0123456707",
                "MIDDLE000008",
                "SENTINELZZZ9",
            );
            let mut h = Harness::new(100, 20);
            put_text(&mut h, 0, 0, source);
            h.state.cursor_row = 2;
            h.state.cursor_col = 1;
            h.state.viewport.left = 1;
            h.render();
            assert_eq!(h.state.viewport.left, 1);
            assert_eq!(h.state.viewport.cols, 7, "test assumes B..H are visible");
            let text = h.buffer_text();
            let line = row_line(&text, 0);
            // left=1: offscreen A is the prefix; B..H consume blocks 1..7.
            assert!(
                line.contains("MIDDLE000008"),
                "last visible column H must show its exact slice:\n{text}"
            );
            assert!(
                !line.contains("SENTINELZZZ9"),
                "text past the right edge must stay unrendered:\n{text}"
            );
            assert!(
                !line.contains("HEAD00000001"),
                "offscreen source head must not be re-pasted:\n{text}"
            );
        }

        #[test]
        fn spill_off_left_render_keeps_viewport_cursor_and_cols() {
            let mut h = Harness::new(100, 20);
            put_text(&mut h, 0, 0, "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ");
            h.state.cursor_row = 2;
            h.state.cursor_col = 1;
            h.state.viewport.left = 1;
            // 第一次 render 執行正常的 viewport sync；之後的 spill 路徑不得再改動狀態。
            h.render();
            assert_eq!(h.state.viewport.left, 1);
            let before = (
                h.state.viewport.left,
                h.state.viewport.top,
                h.state.cursor_row,
                h.state.cursor_col,
                h.state.viewport.cols,
            );
            h.render();
            let after = (
                h.state.viewport.left,
                h.state.viewport.top,
                h.state.cursor_row,
                h.state.cursor_col,
                h.state.viewport.cols,
            );
            assert_eq!(
                before, after,
                "settled render must not change viewport/cursor"
            );
        }

        #[test]
        fn spill_off_left_resize_recomputes_slices() {
            let mut h = Harness::new(100, 20);
            put_text(
                &mut h,
                0,
                0,
                "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz",
            );
            h.state.cursor_row = 2;
            h.state.cursor_col = 1;
            h.state.viewport.left = 1;
            h.render();
            assert!(row_line(&h.buffer_text(), 0).contains("CDEFGHIJKLMN"));

            h.resize(60, 20);
            h.render();
            assert_eq!(h.state.viewport.left, 1);
            let small = h.buffer_text();
            assert!(
                row_line(&small, 0).contains("CDEFGHIJKLMN"),
                "resize must keep absolute slice:\n{small}"
            );
            assert!(
                h.state.viewport.cols < 7,
                "narrow resize must reduce visible columns, got {}",
                h.state.viewport.cols
            );

            h.resize(100, 20);
            h.render();
            let large = h.buffer_text();
            assert!(
                row_line(&large, 0).contains("OPQRSTUVWXYZ"),
                "wider resize must reveal later slice:\n{large}"
            );
        }

        #[test]
        fn spill_off_left_does_not_leak_across_sheet_switch() {
            let mut h = Harness::new(100, 20);
            put_text(&mut h, 0, 0, "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ");
            h.state.cursor_row = 2;
            h.state.cursor_col = 1;
            h.state.viewport.left = 1;
            h.render();
            assert!(row_line(&h.buffer_text(), 0).contains("CDEFGHIJKLMN"));

            h.state.add_sheet("Data");
            h.state.cursor_row = 2;
            h.state.cursor_col = 1;
            h.state.viewport.left = 1;
            h.render();
            let other = h.buffer_text();
            assert!(
                !row_line(&other, 0).contains("CDEFGHIJKLMN"),
                "new sheet must not inherit prior spill:\n{other}"
            );

            h.state.switch_to_sheet(0);
            h.state.cursor_row = 2;
            h.state.cursor_col = 1;
            h.state.viewport.left = 1;
            h.render();
            let back = h.buffer_text();
            assert!(
                row_line(&back, 0).contains("CDEFGHIJKLMN"),
                "returning to the source sheet must restore spill:\n{back}"
            );
        }

        #[test]
        fn spill_off_left_near_max_col_does_not_panic() {
            let mut h = Harness::new(100, 20);
            put_text(&mut h, 0, 0, "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ");
            h.state.cursor_row = 0;
            h.state.cursor_col = crate::model::MAX_COLS - 1;
            h.state.viewport.left = crate::model::MAX_COLS - 1;
            h.render();
            assert_eq!(h.state.cursor_col, crate::model::MAX_COLS - 1);
            let text = h.buffer_text();
            let line = row_line(&text, 0);
            assert!(
                !line.contains("0123456789AB"),
                "far-right viewport must not show the source head:\n{text}"
            );
        }

        #[test]
        fn spill_off_left_insert_edit_line_does_not_leak_buffer() {
            let mut h = Harness::new(100, 20);
            put_text(&mut h, 0, 0, "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ");
            h.state.cursor_row = 0;
            h.state.cursor_col = 2;
            h.state.viewport.left = 1;
            h.press(KeyCode::Char('i'));
            type_str(&mut h, "EDITBUFFERLONGTEXT");
            assert_eq!(h.state.mode, Mode::Insert);
            h.render();
            let text = h.buffer_text();
            let line = row_line(&text, 0);
            assert!(
                line.contains("CDEFGHIJKLMN"),
                "spill may fill columns before the editing cell:\n{text}"
            );
            assert!(
                line.contains("LONGTEXT"),
                "edit cell must show its in-cell scroll window:\n{text}"
            );
            assert_eq!(
                line.matches("LONGTEXT").count(),
                1,
                "edit buffer must render only in its own cell:\n{text}"
            );
            assert!(
                !line.contains("CDEFGHIJKLMNOP"),
                "editing active cell must stop spill after its left neighbor:\n{text}"
            );
        }

        #[test]
        fn spill_off_left_borrowed_cells_keep_inactive_style() {
            use ratatui::style::Color;
            let mut h = Harness::new(100, 20);
            put_text(&mut h, 0, 0, "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ");
            h.state.cursor_row = 2;
            h.state.cursor_col = 1;
            h.state.viewport.left = 1;
            h.render();
            let text = h.buffer_text();
            let line_y = text
                .lines()
                .position(|line| line.contains("CDEFGHIJKLMN"))
                .expect("continuation row");
            let line = text.lines().nth(line_y).unwrap();
            let byte_x = line.find("CDEFGHIJKLMN").expect("continuation offset");
            let x = line[..byte_x].chars().count() as u16;
            let buf = h.terminal.backend().buffer();
            let cell = &buf[(x, line_y as u16)];
            assert_eq!(cell.fg, Color::Reset, "borrowed cell fg must stay default");
            assert_eq!(cell.bg, Color::Reset, "borrowed cell bg must stay default");
            assert!(
                cell.modifier.is_empty(),
                "borrowed cell must not inherit offscreen source modifiers"
            );
        }

        #[test]
        fn spill_off_left_shows_middle_slice_not_head() {
            let mut h = Harness::new(100, 20);
            put_text(&mut h, 0, 0, "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ");
            h.state.cursor_row = 2;
            h.state.cursor_col = 1;
            h.state.viewport.left = 1;
            h.render();
            assert_eq!(h.state.viewport.left, 1, "test must scroll source off left");
            let text = h.buffer_text();
            let line = row_line(&text, 0);
            assert!(
                line.contains("CDEFGHIJKLMN"),
                "B must show the absolute middle slice:\n{text}"
            );
            assert!(
                !line.contains("0123456789AB"),
                "B must not re-paste the source head:\n{text}"
            );
        }
    }

    #[test]
    fn save_then_undo_reports_unsaved_blocks_q_and_redo_clears_it() {
        let mut h = Harness::new(80, 20);
        h.render();
        assert!(!h.state.is_dirty(), "fresh workbook is clean");
        assert!(
            !h.buffer_text().contains("[+]"),
            "clean buffer must not show [+]:\n{}",
            h.buffer_text()
        );

        h.press(KeyCode::Char('i'));
        type_str(&mut h, "one");
        h.press(KeyCode::Esc);
        let saved = save_baseline(&mut h);

        // undo 回到存檔前內容：磁碟仍是 "one"，狀態列必須說有未存檔變更。
        h.press(KeyCode::Char('u'));
        assert!(h.state.is_dirty(), "undo to pre-save content is unsaved");
        h.render();
        assert!(
            h.buffer_text().contains("[+]"),
            "status must show [+]:\n{}",
            h.buffer_text()
        );
        assert!(
            !type_cmd(&mut h, "q"),
            ":q must refuse when undo diverged from disk"
        );
        assert!(
            h.state
                .status_message
                .as_deref()
                .is_some_and(|s| s.contains("未存檔"))
        );

        // redo 回到存檔內容：`[+]` 消失，`:q` 放行。
        h.press_with_mods(KeyCode::Char('r'), KeyModifiers::CONTROL);
        assert!(!h.state.is_dirty(), "redo back to saved content is clean");
        h.render();
        assert!(
            !h.buffer_text().contains("[+]"),
            "saved content must clear [+]:\n{}",
            h.buffer_text()
        );
        assert!(
            type_cmd(&mut h, "q"),
            ":q must leave when content matches save"
        );

        // 存檔後再編輯，undo 回到存檔內容同樣清除未存檔。
        h.press(KeyCode::Char('i'));
        type_str(&mut h, "!");
        h.press(KeyCode::Esc);
        assert!(h.state.is_dirty());
        h.press(KeyCode::Char('u'));
        assert!(!h.state.is_dirty(), "undo to saved content clears unsaved");
        let _ = std::fs::remove_file(&saved);
    }

    #[test]
    fn no_change_commands_keep_status_without_history_or_unsaved() {
        // 空剪下：狀態訊息照舊，但不入棧、不動未存檔、不動游標。
        let mut h = Harness::new(80, 20);
        h.state.cursor_row = 2;
        h.state.cursor_col = 3;
        let cut = h.state.cut();
        assert_eq!(cut, Commit::default());
        assert_eq!(h.state.status_message.as_deref(), Some("已剪下 1x1"));
        assert!(h.state.undo_stack.is_empty(), "empty cut must not push");
        assert!(!h.state.is_dirty());
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (2, 3));

        // 空貼上（剪貼簿只有空格）：同樣 no-op，狀態訊息照舊。
        h.press(KeyCode::Char('y'));
        let paste = h.state.paste();
        assert_eq!(paste, Commit::default());
        assert_eq!(h.state.status_message.as_deref(), Some("已貼上 1 格"));
        assert!(h.state.undo_stack.is_empty(), "empty paste must not push");
        assert!(!h.state.is_dirty());
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (2, 3));

        // 空剪貼簿：提示不變，回空提交。
        let mut none = Harness::new(80, 20);
        let empty = none.state.paste();
        assert_eq!(empty, Commit::default());
        assert_eq!(none.state.status_message.as_deref(), Some("剪貼簿為空"));
        assert!(none.state.undo_stack.is_empty());
        assert!(!none.state.is_dirty());

        // 空白表插入：不是一次變更，游標回到命令前。
        let mut blank = Harness::new(80, 20);
        blank.state.cursor_row = 4;
        blank.state.cursor_col = 2;
        let insert = blank.state.insert_row_at(4);
        assert_eq!(insert, Commit::default());
        assert_eq!(blank.state.status_message.as_deref(), Some("已插入一列"));
        assert!(
            blank.state.undo_stack.is_empty(),
            "blank insert must not push"
        );
        assert!(!blank.state.is_dirty());
        assert_eq!(
            (blank.state.cursor_row, blank.state.cursor_col),
            (4, 2),
            "blank insert must restore the pre-commit cursor"
        );

        // 公式表上、插入點在所有內容之後：活頁簿回到原樣，短路成 no-op（不重算）。
        let mut formula = Harness::new(80, 20);
        edit_commit(&mut formula, 0, 0, "1");
        edit_commit(&mut formula, 1, 0, "=A1+1");
        formula.state.cursor_row = 5;
        formula.state.cursor_col = 3;
        let undo_before = formula.state.undo_stack.len();
        let insert = formula.state.insert_row_at(5);
        assert!(!insert.pushed);
        assert_eq!(
            insert.evaluated, 0,
            "no-op must short-circuit on the diff before recalc"
        );
        assert_eq!(
            formula.state.undo_stack.len(),
            undo_before,
            "structural no-op must not push"
        );
        assert_eq!(
            (formula.state.cursor_row, formula.state.cursor_col),
            (5, 3),
            "structural no-op restores the cursor"
        );
        assert_eq!(formula.state.status_message.as_deref(), Some("已插入一列"));

        // 已髒時 no-op 不得改變未存檔狀態。
        let mut dirty = Harness::new(80, 20);
        edit_commit(&mut dirty, 0, 0, "x");
        assert!(dirty.state.is_dirty());
        let insert = dirty.state.insert_row_at(5);
        assert!(!insert.pushed);
        assert!(
            dirty.state.is_dirty(),
            "no-op must leave existing unsaved state"
        );
    }

    #[test]
    fn empty_cut_and_paste_leave_dirty_state_unchanged() {
        // 已髒時的空剪下與空貼上：狀態訊息照舊，但不進棧、不改未存檔。
        let mut h = Harness::new(80, 20);
        edit_commit(&mut h, 0, 0, "x");
        assert!(h.state.is_dirty());
        let undo_before = h.state.undo_stack.len();

        // 空剪貼簿貼上：提示不變，不進棧、不動未存檔。
        h.state.cursor_row = 2;
        h.state.cursor_col = 3;
        assert!(h.state.clipboard.is_none());
        let empty_paste = h.state.paste();
        assert_eq!(empty_paste, Commit::default());
        assert_eq!(h.state.status_message.as_deref(), Some("剪貼簿為空"));
        assert_eq!(
            h.state.undo_stack.len(),
            undo_before,
            "empty clipboard paste must not push"
        );
        assert!(
            h.state.is_dirty(),
            "empty clipboard paste must keep unsaved state"
        );

        // 空剪下（空白格）：狀態訊息照舊，不進棧、不動未存檔。
        let cut = h.state.cut();
        assert_eq!(cut, Commit::default());
        assert_eq!(h.state.status_message.as_deref(), Some("已剪下 1x1"));
        assert_eq!(
            h.state.undo_stack.len(),
            undo_before,
            "empty cut must not push"
        );
        assert!(h.state.is_dirty(), "empty cut must keep unsaved state");

        // 貼上空白剪貼簿：同樣 no-op，不進棧、不動未存檔。
        let blank_paste = h.state.paste();
        assert_eq!(blank_paste, Commit::default());
        assert_eq!(h.state.status_message.as_deref(), Some("已貼上 1 格"));
        assert_eq!(
            h.state.undo_stack.len(),
            undo_before,
            "blank clipboard paste must not push"
        );
        assert!(
            h.state.is_dirty(),
            "blank clipboard paste must keep unsaved state"
        );
    }

    #[test]
    fn layout_commits_are_undoable_but_never_unsaved() {
        let mut h = Harness::new(80, 20);
        let saved = save_baseline(&mut h);

        let widen = h.state.widen_col();
        assert!(widen.pushed);
        assert_eq!(widen.evaluated, 0, "layout changes need no formula recalc");
        assert_eq!(widen.circ, 0, "layout changes never evaluate cycles");
        assert_eq!(h.state.workbook.sheets[0].col_width(0), 13);
        assert!(!h.state.is_dirty(), "column width is view state");
        assert!(
            type_cmd(&mut h, "q"),
            ":q must leave after width-only change"
        );
        assert_eq!(h.state.undo_stack.len(), 1);
        h.press(KeyCode::Char('u'));
        assert_eq!(h.state.workbook.sheets[0].col_width(0), 12);
        assert!(!h.state.is_dirty(), "undo of width stays clean");

        // 有快取公式在簿時，版面提交仍不得重算（差分為空、種子為空）。
        let mut with_formula = Harness::new(80, 20);
        edit_commit(&mut with_formula, 0, 0, "=1+1");
        let dirty_before = with_formula.state.is_dirty();
        let widened = with_formula.state.widen_col();
        assert!(widened.pushed, "width change stays undoable with formulas");
        assert_eq!(
            widened.evaluated, 0,
            "width change must not recalc formulas"
        );
        assert_eq!(widened.circ, 0);
        assert_eq!(with_formula.state.cell_display(0, 0), "2");
        assert_eq!(
            with_formula.state.is_dirty(),
            dirty_before,
            "width must not change unsaved state"
        );

        let taller = h.state.taller_row();
        assert!(taller.pushed);
        assert_eq!(taller.evaluated, 0, "row height is view state");
        assert_eq!(taller.circ, 0);
        assert_eq!(h.state.workbook.sheets[0].row_height(0), 2);
        assert!(!h.state.is_dirty(), "row height is view state");
        assert!(
            type_cmd(&mut h, "q"),
            ":q must leave after height-only change"
        );
        h.press(KeyCode::Char('u'));
        assert_eq!(h.state.workbook.sheets[0].row_height(0), 1);
        assert!(!h.state.is_dirty(), "undo of height stays clean");
        let _ = std::fs::remove_file(&saved);
    }

    #[test]
    fn failed_commands_leave_workbook_identical_and_push_nothing() {
        let mut h = Harness::new(80, 20);
        h.state.add_sheet("Data");
        let before = h.state.workbook.clone();
        let undo_before = h.state.undo_stack.len();
        let dirty_before = h.state.is_dirty();

        // 重複表名：model 在改寫前拒絕。
        let duplicate = h.state.rename_sheet(1, "Sheet1");
        assert_eq!(duplicate, Commit::default());
        assert_eq!(h.state.workbook, before, "failed rename must not mutate");
        assert_eq!(
            h.state.undo_stack.len(),
            undo_before,
            "failed rename must not push"
        );
        assert_eq!(h.state.is_dirty(), dirty_before);
        assert!(
            h.state
                .status_message
                .as_deref()
                .is_some_and(|s| s.contains("非法"))
        );

        // 非法表名同樣不動簿、不入棧。
        let invalid = h.state.rename_sheet(1, "");
        assert_eq!(invalid, Commit::default());
        assert_eq!(h.state.workbook, before);

        // 被拒絕的結構插入：活頁簿逐位元相同。
        let mut full = Harness::new(80, 20);
        put_cell(&mut full, MAX_ROWS - 1, 0, "last");
        let saved = save_baseline(&mut full);
        let before = full.state.workbook.clone();
        let refused = full.state.insert_row_at(0);
        assert_eq!(refused, Commit::default());
        assert_eq!(full.state.workbook, before);
        assert!(full.state.undo_stack.is_empty());
        assert!(!full.state.is_dirty());
        assert!(
            full.state
                .status_message
                .as_deref()
                .is_some_and(|s| s.contains("超出範圍"))
        );
        let _ = std::fs::remove_file(&saved);
    }

    #[test]
    fn failed_closure_restores_workbook_after_mutation() {
        // 閉包先改簿再報錯：接縫必須事後回滾，不是只擋預檢失敗。
        let mut h = Harness::new(80, 20);
        let before = h.state.workbook.clone();
        let dirty_before = h.state.is_dirty();

        let failed = h.state.commit("測試失敗", |state| {
            state.workbook.sheets[0]
                .set(0, 0, ModelCell::from_input("mutated"))
                .expect("in-bounds mutation");
            state.cursor_row = 3;
            Err("boom".to_string())
        });

        assert_eq!(failed, Commit::default());
        assert_eq!(
            h.state.workbook, before,
            "workbook must roll back after a post-mutation failure"
        );
        assert!(
            h.state.undo_stack.is_empty(),
            "failed command must not push history"
        );
        assert_eq!(h.state.is_dirty(), dirty_before);
        assert_eq!(
            (h.state.cursor_row, h.state.cursor_col),
            (0, 0),
            "failed command must restore the cursor"
        );
        assert!(
            h.state
                .status_message
                .as_deref()
                .is_some_and(|s| s.contains("boom")),
            "error must reach the status line, got: {:?}",
            h.state.status_message
        );
    }

    #[test]
    fn push_history_compares_the_whole_snapshot() {
        // ADR-0013：差分與游標都沒變才不入棧；游標是快照的一部分。
        let mut h = Harness::new(80, 20);
        let before = h.state.snapshot();
        assert!(
            !h.state.push_history("no-op", before.clone()),
            "identical snapshot must not push"
        );
        assert!(h.state.undo_stack.is_empty());

        let before = h.state.snapshot();
        h.state.cursor_col = 2;
        assert!(
            h.state.push_history("游標", before),
            "a cursor-only change is part of the commit diff"
        );
        assert_eq!(h.state.undo_stack.len(), 1);
        assert_eq!(h.state.undo_stack[0].after.cursor_col, 2);
    }

    #[test]
    fn commit_stats_report_recalc_and_history() {
        let mut h = Harness::new(80, 20);
        let formula = edit_commit(&mut h, 0, 0, "=1+1");
        assert!(formula.pushed);
        assert!(formula.evaluated >= 1, "formula edit must evaluate");
        assert_eq!(formula.circ, 0);
        assert_eq!(h.state.cell_display(0, 0), "2");

        // 循環一對：第二次提交把兩格都標 `#CIRC!`。
        let mut cycle = Harness::new(80, 20);
        let first = edit_commit(&mut cycle, 0, 0, "=B1");
        assert!(first.pushed);
        let second = edit_commit(&mut cycle, 0, 1, "=A1");
        assert!(second.pushed);
        assert!(second.evaluated >= 2, "both cycle cells evaluated");
        assert_eq!(second.circ, 2, "circular pair marks both cells");
        assert_eq!(cycle.state.cell_display(0, 0), "#CIRC!");
        assert_eq!(cycle.state.cell_display(0, 1), "#CIRC!");

        // 結構調整：被搬動的公式仍由提交接縫重算。
        let mut structural = Harness::new(80, 20);
        edit_commit(&mut structural, 1, 0, "=1+1");
        let moved = structural.state.insert_row_at(0);
        assert!(moved.pushed, "moving a formula is a real change");
        assert!(moved.evaluated >= 1, "structural op recalculates once");
        assert_eq!(moved.circ, 0);
        assert_eq!(structural.state.cell_display(2, 0), "2");

        // 刪除列：被搬動的公式同樣只重算一次。
        let mut deleted = Harness::new(80, 20);
        edit_commit(&mut deleted, 1, 0, "=1+1");
        let removed = deleted.state.delete_row_at(0);
        assert!(
            removed.pushed,
            "deleting a row above a formula is a real change"
        );
        assert!(
            removed.evaluated >= 1,
            "delete recalculates the moved formula once"
        );
        assert_eq!(removed.circ, 0);
        assert_eq!(deleted.state.cell_display(0, 0), "2");

        // 工作表改名：整簿陳舊（公式解析移動），仍只重算一次且值正確。
        let mut renamed = Harness::new(80, 20);
        edit_commit(&mut renamed, 0, 0, "=1+1");
        let rename = renamed.state.rename_sheet(0, "Renamed");
        assert!(rename.pushed, "rename is a real change");
        assert!(
            rename.evaluated >= 1,
            "rename seeds every formula in the workbook"
        );
        assert_eq!(rename.circ, 0);
        assert_eq!(renamed.state.cell_display(0, 0), "2");

        // 無變更提交不重算、不入棧。
        let mut noop = Harness::new(80, 20);
        let empty = noop.state.insert_row_at(0);
        assert_eq!(empty, Commit::default());
        assert!(!empty.pushed);
        assert_eq!(empty.evaluated, 0);
    }

    #[test]
    fn all_sixteen_commands_go_through_commit() {
        // 1 cut：刪除直接 setup 的內容後回到空白基準。
        let mut h = Harness::new(80, 20);
        edit_commit(&mut h, 0, 0, "x");
        h.state.cursor_row = 0;
        h.state.cursor_col = 0;
        let cut = h.state.cut();
        assert!(cut.pushed, "cut of a non-empty cell pushes");
        assert_eq!(h.state.cell_display(0, 0), "");
        h.state.undo();
        assert_eq!(h.state.cell_display(0, 0), "x");

        // 2 paste。
        let mut h = Harness::new(80, 20);
        edit_commit(&mut h, 0, 0, "x");
        h.state.cursor_row = 0;
        h.state.cursor_col = 0;
        h.state.yank();
        h.state.cursor_row = 1;
        let paste = h.state.paste();
        assert!(paste.pushed, "non-empty paste pushes");
        assert_eq!(h.state.cell_display(1, 0), "x");
        h.state.undo();
        assert_eq!(h.state.cell_display(1, 0), "");

        // 3 insert_row_at：游標停在位移後的位置，redo 也回到那裡。
        let mut h = Harness::new(80, 20);
        edit_commit(&mut h, 1, 0, "x");
        h.state.cursor_row = 1;
        let insert = h.state.insert_row_at(0);
        assert!(insert.pushed);
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (2, 0));
        h.state.undo();
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (1, 0));
        h.state.redo();
        assert_eq!(
            (h.state.cursor_row, h.state.cursor_col),
            (2, 0),
            "redo restores post-shift cursor"
        );
        h.state.undo();
        assert_eq!(h.state.cell_display(1, 0), "x");
        h.state.undo();
        assert_eq!(h.state.cell_display(1, 0), "");

        // 4 delete_row_at。
        let mut h = Harness::new(80, 20);
        edit_commit(&mut h, 1, 0, "x");
        let delete = h.state.delete_row_at(0);
        assert!(delete.pushed);
        assert_eq!(h.state.cell_display(0, 0), "x");
        h.state.undo();
        assert_eq!(h.state.cell_display(1, 0), "x");

        // 5 insert_col_at。
        let mut h = Harness::new(80, 20);
        edit_commit(&mut h, 0, 1, "x");
        let insert = h.state.insert_col_at(0);
        assert!(insert.pushed);
        assert_eq!(h.state.cell_display(0, 2), "x");
        h.state.undo();
        assert_eq!(h.state.cell_display(0, 1), "x");

        // 6 delete_col_at。
        let mut h = Harness::new(80, 20);
        edit_commit(&mut h, 0, 1, "x");
        let delete = h.state.delete_col_at(0);
        assert!(delete.pushed);
        assert_eq!(h.state.cell_display(0, 0), "x");
        h.state.undo();
        assert_eq!(h.state.cell_display(0, 1), "x");

        // 7 widen_col / 8 narrow_col。
        let mut h = Harness::new(80, 20);
        assert!(h.state.widen_col().pushed);
        assert_eq!(h.state.workbook.sheets[0].col_width(0), 13);
        h.state.undo();
        assert!(h.state.narrow_col().pushed);
        assert_eq!(h.state.workbook.sheets[0].col_width(0), 11);
        h.state.undo();
        assert_eq!(h.state.workbook.sheets[0].col_width(0), 12);

        // 9 autofit_cols。
        let mut h = Harness::new(80, 20);
        put_text(&mut h, 0, 0, "abcdef");
        assert!(h.state.autofit_cols().pushed);
        assert_eq!(h.state.workbook.sheets[0].col_width(0), 6);
        h.state.undo();
        assert_eq!(h.state.workbook.sheets[0].col_width(0), 12);

        // 10 taller_row / 11 shorter_row。
        let mut h = Harness::new(80, 20);
        assert!(h.state.taller_row().pushed);
        assert_eq!(h.state.workbook.sheets[0].row_height(0), 2);
        h.state.undo();
        h.state.workbook.sheets[0]
            .set_row_height(0, 3)
            .expect("setup");
        assert!(h.state.shorter_row().pushed);
        assert_eq!(h.state.workbook.sheets[0].row_height(0), 2);
        h.state.undo();
        assert_eq!(h.state.workbook.sheets[0].row_height(0), 3);

        // 12 add_sheet。
        let mut h = Harness::new(80, 20);
        assert!(h.state.add_sheet("Data").pushed);
        assert_eq!(h.state.workbook.sheet_count(), 2);
        h.state.undo();
        assert_eq!(h.state.workbook.sheet_count(), 1);

        // 13 rename_sheet。
        let mut h = Harness::new(80, 20);
        assert!(h.state.rename_sheet(0, "Renamed").pushed);
        assert_eq!(h.state.workbook.sheets[0].name, "Renamed");
        h.state.undo();
        assert_eq!(h.state.workbook.sheets[0].name, "Sheet1");

        // 14 delete_sheet。
        let mut h = Harness::new(80, 20);
        h.state.workbook.add_sheet("Data").expect("setup");
        assert!(h.state.delete_sheet(1).pushed);
        assert_eq!(h.state.workbook.sheet_count(), 1);
        h.state.undo();
        assert_eq!(h.state.workbook.sheet_count(), 2);

        // 15 move_sheet。
        let mut h = Harness::new(80, 20);
        h.state.workbook.add_sheet("Data").expect("setup");
        assert!(h.state.move_sheet(0, 1).pushed);
        assert_eq!(h.state.workbook.sheets[0].name, "Data");
        h.state.undo();
        assert_eq!(h.state.workbook.sheets[0].name, "Sheet1");

        // 16 confirm_edit。
        let mut h = Harness::new(80, 20);
        let edit = edit_commit(&mut h, 0, 0, "v");
        assert!(edit.pushed);
        assert_eq!(h.state.cell_display(0, 0), "v");
        h.state.undo();
        assert_eq!(h.state.cell_display(0, 0), "");
    }
}
