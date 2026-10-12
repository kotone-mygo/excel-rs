//! 單一 `AppState` 主迴圈雛形：crossterm 事件 → `vim` 轉命令 → 改 `model`
//! → 標 dirty →（#15 重算）→ 每幀全量重繪視窗。
//!
//! 跨層只許 `app` 調度；`model` 不依賴兄弟。

use std::collections::HashSet;

use crossterm::event::{KeyCode, KeyModifiers};
use ratatui::{Terminal, backend::TestBackend};

use crate::config::Config;
use crate::model::{
    Address, Cell as ModelCell, Clipboard, MAX_COLS, MAX_ROWS, Selection, Workbook,
};
use crate::vim::{InsertAction, Mode, NormalAction, translate_insert, translate_normal};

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
    /// `r` 前綴等待（`ri`/`ro`/`rd` 列操作，#14）。
    pub pending_r: bool,
    /// `c` 前綴等待（`ci`/`co`/`cd` 欄操作，#14）。
    pub pending_c: bool,
    /// Visual 錨點（`mode == Visual` 時 `Some`，#14）。
    pub anchor: Option<(usize, usize)>,
    /// 內部剪貼簿（`y`/`d` 存，`p` 取，#14）。
    pub clipboard: Option<Clipboard>,
    /// 上次已知可見列數（draw 時自適應更新；半頁以此為步長）。
    pub vis_rows: usize,
    /// 上次已知可見欄數。
    pub vis_cols: usize,
    /// Insert 編輯緩衝（字元列，`mode == Insert` 時有效）。
    pub edit_buffer: Vec<char>,
    /// Insert 文字游標（字元索引 `0..=len`）。
    pub edit_cursor: usize,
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
            pending_r: false,
            pending_c: false,
            anchor: None,
            clipboard: None,
            vis_rows: 20,
            vis_cols: 8,
            edit_buffer: Vec::new(),
            edit_cursor: 0,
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
        self.clear_pending();
        self.keep_visible();
    }

    /// `gg` 到頂（保持欄不變）。
    pub fn go_top(&mut self) {
        self.cursor_row = 0;
        self.clear_pending();
        self.keep_visible();
    }

    /// `G` 到底（保持欄不變，夾取於 10,000 列邊界）。
    pub fn go_bottom(&mut self) {
        self.cursor_row = self.row_count() - 1;
        self.clear_pending();
        self.keep_visible();
    }

    /// `0` 行首。
    pub fn row_start(&mut self) {
        self.cursor_col = 0;
        self.clear_pending();
        self.keep_visible();
    }

    /// `$` 行末（末欄 256 欄邊界）。
    pub fn row_end(&mut self) {
        self.cursor_col = self.col_count() - 1;
        self.clear_pending();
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
        self.clear_pending();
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
        self.clear_pending();
        self.keep_visible();
    }

    /// `Ctrl-D` 下半頁（步長 `vis_rows/2`，至少 1 格，夾取不 panic）。
    pub fn half_page_down(&mut self) {
        let step = (self.vis_rows.max(1) / 2).max(1) as isize;
        let r = ((self.cursor_row as isize + step).min(self.row_count() as isize - 1)) as usize;
        self.cursor_row = r;
        self.clear_pending();
        self.keep_visible();
    }

    /// `Ctrl-U` 上半頁。
    pub fn half_page_up(&mut self) {
        let step = (self.vis_rows.max(1) / 2).max(1) as isize;
        let r = (self.cursor_row as isize - step).max(0) as usize;
        self.cursor_row = r;
        self.clear_pending();
        self.keep_visible();
    }

    /// 清所有前綴等待（`g`/`r`/`c`）。
    fn clear_pending(&mut self) {
        self.pending_g = false;
        self.pending_r = false;
        self.pending_c = false;
    }

    /// 當前選取（Visual 有錨點，否則單格）。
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

    /// `y` 複製：範圍（Visual）或單格（Normal）進內部剪貼簿，後復位為 Normal。
    pub fn yank(&mut self) {
        let (t, l, b, r) = self.selected_bounds();
        let clip = self.workbook.sheets[self.sheet].copy_range(t, l, b, r);
        let (rows, cols) = (clip.rows, clip.cols);
        self.clipboard = Some(clip);
        self.status_message = Some(format!("已複製 {rows}x{cols}"));
        // 複製後復位（錨點/模式無殘留，游標停留作用格）。
        self.exit_visual();
        self.mode = Mode::Normal;
    }

    /// `d` 剪下：複製後清空來源，後復位。
    pub fn cut(&mut self) {
        let (t, l, b, r) = self.selected_bounds();
        let clip = self.workbook.sheets[self.sheet].copy_range(t, l, b, r);
        let (rows, cols) = (clip.rows, clip.cols);
        self.clipboard = Some(clip);
        self.workbook.sheets[self.sheet].clear_range(t, l, b, r);
        for row in t..=b {
            for col in l..=r {
                self.mark_dirty(Address::new(self.sheet, row, col));
            }
        }
        self.recalc();
        self.status_message = Some(format!("已剪下 {rows}x{cols}"));
        self.exit_visual();
        self.mode = Mode::Normal;
    }

    /// `p` 貼上：剪貼簿左上對齊游標，公式依 Excel 規則偏移；空剪貼簿則提示。
    pub fn paste(&mut self) {
        let clip = match &self.clipboard {
            Some(c) if !c.is_empty() => c.clone(),
            _ => {
                self.status_message = Some("剪貼簿為空".to_string());
                self.exit_visual();
                self.mode = Mode::Normal;
                return;
            }
        };
        let (dr, dc) = (self.cursor_row, self.cursor_col);
        match self.workbook.sheets[self.sheet].paste_clipboard(dr, dc, &clip) {
            Ok(pasted) => {
                for (row, col) in pasted.clone() {
                    self.mark_dirty(Address::new(self.sheet, row, col));
                }
                self.recalc();
                self.status_message =
                    Some(format!("已貼上 {} 格", pasted.len()));
            }
            Err(e) => {
                self.status_message = Some(e.to_string());
            }
        }
        self.exit_visual();
        self.mode = Mode::Normal;
    }

    fn remap_dirty_for_insert_row(&mut self, at: usize) {
        // 結構後 `Worksheet` 已標 cell 旗 dirty；此處僅 remap `app.dirty` 集
        // （#15 增量重算以 cell 旗為準時足夠）。
        let mut next: HashSet<Address> = HashSet::new();
        for a in self.dirty.drain() {
            if a.sheet != self.sheet {
                next.insert(a);
                continue;
            }
            if a.row >= at {
                if a.row + 1 < MAX_ROWS {
                    next.insert(Address::new(a.sheet, a.row + 1, a.col));
                }
            } else {
                next.insert(a);
            }
        }
        self.dirty = next;
    }

    fn remap_dirty_for_delete_row(&mut self, at: usize) {
        let mut next: HashSet<Address> = HashSet::new();
        for a in self.dirty.drain() {
            if a.sheet != self.sheet {
                next.insert(a);
                continue;
            }
            if a.row == at {
                continue;
            }
            if a.row > at {
                next.insert(Address::new(a.sheet, a.row - 1, a.col));
            } else {
                next.insert(a);
            }
        }
        self.dirty = next;
    }

    fn remap_dirty_for_insert_col(&mut self, at: usize) {
        let mut next: HashSet<Address> = HashSet::new();
        for a in self.dirty.drain() {
            if a.sheet != self.sheet {
                next.insert(a);
                continue;
            }
            if a.col >= at {
                if a.col + 1 < MAX_COLS {
                    next.insert(Address::new(a.sheet, a.row, a.col + 1));
                }
            } else {
                next.insert(a);
            }
        }
        self.dirty = next;
    }

    fn remap_dirty_for_delete_col(&mut self, at: usize) {
        let mut next: HashSet<Address> = HashSet::new();
        for a in self.dirty.drain() {
            if a.sheet != self.sheet {
                next.insert(a);
                continue;
            }
            if a.col == at {
                continue;
            }
            if a.col > at {
                next.insert(Address::new(a.sheet, a.row, a.col - 1));
            } else {
                next.insert(a);
            }
        }
        self.dirty = next;
    }

    /// 在 `at` 列前插入一列（含 dirty remap + 狀態列）。
    pub fn insert_row_at(&mut self, at: usize) {
        match self.workbook.sheets[self.sheet].insert_row(at) {
            Ok(()) => {
                self.remap_dirty_for_insert_row(at);
                self.recalc();
                // 游標若在插入點下須跟著下移一位址連貫。
                if self.cursor_row >= at {
                    self.cursor_row += 1;
                    if let Some((ar, ac)) = self.anchor {
                        if ar >= at {
                            self.anchor = Some((ar + 1, ac));
                        }
                    }
                }
                self.status_message = Some("已插入一列".to_string());
                self.keep_visible();
            }
            Err(e) => {
                self.status_message = Some(e.to_string());
            }
        }
        // 結構操作後復位 Visual（無殘留），留 Normal。
        if self.mode == Mode::Visual {
            self.exit_visual();
        } else {
            self.clear_pending();
        }
        self.mode = Mode::Normal;
    }

    /// 刪除 `at` 列。
    pub fn delete_row_at(&mut self, at: usize) {
        match self.workbook.sheets[self.sheet].delete_row(at) {
            Ok(()) => {
                self.remap_dirty_for_delete_row(at);
                self.recalc();
                if self.cursor_row > at {
                    self.cursor_row -= 1;
                }
                // 游標夾取（刪末列時不超界）。
                if self.cursor_row >= MAX_ROWS {
                    self.cursor_row = MAX_ROWS - 1;
                }
                self.status_message = Some("已刪除一列".to_string());
                self.keep_visible();
            }
            Err(e) => {
                self.status_message = Some(e.to_string());
            }
        }
        if self.mode == Mode::Visual {
            self.exit_visual();
        } else {
            self.clear_pending();
        }
        self.mode = Mode::Normal;
    }

    /// 在 `at` 欄前插入一欄。
    pub fn insert_col_at(&mut self, at: usize) {
        match self.workbook.sheets[self.sheet].insert_col(at) {
            Ok(()) => {
                self.remap_dirty_for_insert_col(at);
                self.recalc();
                if self.cursor_col >= at {
                    self.cursor_col += 1;
                    if let Some((ar, ac)) = self.anchor {
                        if ac >= at {
                            self.anchor = Some((ar, ac + 1));
                        }
                    }
                }
                self.status_message = Some("已插入一欄".to_string());
                self.keep_visible();
            }
            Err(e) => {
                self.status_message = Some(e.to_string());
            }
        }
        if self.mode == Mode::Visual {
            self.exit_visual();
        } else {
            self.clear_pending();
        }
        self.mode = Mode::Normal;
    }

    /// 刪除 `at` 欄。
    pub fn delete_col_at(&mut self, at: usize) {
        match self.workbook.sheets[self.sheet].delete_col(at) {
            Ok(()) => {
                self.remap_dirty_for_delete_col(at);
                self.recalc();
                if self.cursor_col > at {
                    self.cursor_col -= 1;
                }
                self.status_message = Some("已刪除一欄".to_string());
                self.keep_visible();
            }
            Err(e) => {
                self.status_message = Some(e.to_string());
            }
        }
        if self.mode == Mode::Visual {
            self.exit_visual();
        } else {
            self.clear_pending();
        }
        self.mode = Mode::Normal;
    }

    /// 加寬游標欄。
    pub fn widen_col(&mut self) {
        let c = self.cursor_col;
        match self.workbook.sheets[self.sheet].adjust_col_width(c, 1) {
            Ok(w) => self.status_message = Some(format!("欄寬 {w}")),
            Err(e) => self.status_message = Some(e.to_string()),
        }
        if self.mode == Mode::Visual {
            self.exit_visual();
        } else {
            self.clear_pending();
        }
        if self.mode == Mode::Visual {
            self.mode = Mode::Normal;
        }
    }

    /// 收窄游標欄。
    pub fn narrow_col(&mut self) {
        let c = self.cursor_col;
        match self.workbook.sheets[self.sheet].adjust_col_width(c, -1) {
            Ok(w) => self.status_message = Some(format!("欄寬 {w}")),
            Err(e) => self.status_message = Some(e.to_string()),
        }
        if self.mode == Mode::Visual {
            self.exit_visual();
        } else {
            self.clear_pending();
        }
        if self.mode == Mode::Visual {
            self.mode = Mode::Normal;
        }
    }

    /// 加高游標列。
    pub fn taller_row(&mut self) {
        let r = self.cursor_row;
        match self.workbook.sheets[self.sheet].adjust_row_height(r, 1) {
            Ok(h) => self.status_message = Some(format!("列高 {h}")),
            Err(e) => self.status_message = Some(e.to_string()),
        }
        if self.mode == Mode::Visual {
            self.exit_visual();
        } else {
            self.clear_pending();
        }
        if self.mode == Mode::Visual {
            self.mode = Mode::Normal;
        }
    }

    /// 降低游標列。
    pub fn shorter_row(&mut self) {
        let r = self.cursor_row;
        match self.workbook.sheets[self.sheet].adjust_row_height(r, -1) {
            Ok(h) => self.status_message = Some(format!("列高 {h}")),
            Err(e) => self.status_message = Some(e.to_string()),
        }
        if self.mode == Mode::Visual {
            self.exit_visual();
        } else {
            self.clear_pending();
        }
        if self.mode == Mode::Visual {
            self.mode = Mode::Normal;
        }
    }

    /// 標 dirty（後續票由編輯路徑呼叫；骨架先立形狀）。
    pub fn mark_dirty(&mut self, addr: Address) {
        self.dirty.insert(addr);
    }

    /// 重算 dirty 閉包（#15 增量；回傳實算公式格數供可觀測斷言）。
    pub fn recalc(&mut self) -> usize {
        crate::formula::recalc(&mut self.workbook, &mut self.dirty).evaluated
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
            self.status_message = Some(format!("工作表 {index} 不存在"));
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
        self.status_message = Some(format!("工作表 {name}"));
        self.keep_visible();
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
    pub fn add_sheet(&mut self, name: impl Into<String>) {
        let name_str = name.into();
        match self.workbook.add_sheet(name_str.clone()) {
            Ok(idx) => {
                self.sheet = idx;
                if self.mode == Mode::Visual {
                    self.exit_visual();
                } else {
                    self.clear_pending();
                }
                self.mode = Mode::Normal;
                self.status_message = Some(format!("工作表 {name_str}"));
                self.keep_visible();
            }
            Err(e) => {
                self.status_message = Some(e.to_string());
                self.clear_pending();
            }
        }
    }

    /// 工作表改名（跨表公式跟著改並重算；違規則報錯）。
    pub fn rename_sheet(&mut self, index: usize, new_name: impl Into<String>) {
        let new_str = new_name.into();
        match self.workbook.rename_sheet(index, new_str.clone()) {
            Ok(()) => {
                self.recalc();
                self.status_message = Some(format!("工作表 {new_str}"));
                self.clear_pending();
            }
            Err(e) => {
                self.status_message = Some(e.to_string());
                self.clear_pending();
            }
        }
    }

    /// 作用中工作表改名（`rename_sheet` 的便捷封裝）。
    pub fn rename_active_sheet(&mut self, new_name: impl Into<String>) {
        let idx = self.sheet;
        self.rename_sheet(idx, new_name);
    }

    fn remap_dirty_for_remove_sheet(&mut self, idx: usize) {
        let mut next: HashSet<Address> = HashSet::new();
        for a in self.dirty.drain() {
            if a.sheet == idx {
                continue;
            }
            if a.sheet > idx {
                next.insert(Address::new(a.sheet - 1, a.row, a.col));
            } else {
                next.insert(a);
            }
        }
        self.dirty = next;
    }

    fn remap_dirty_for_move_sheet(&mut self, from: usize, to: usize) {
        if from == to {
            return;
        }
        let mut next: HashSet<Address> = HashSet::new();
        for a in self.dirty.drain() {
            let s = if a.sheet == from {
                to
            } else if from < to && a.sheet > from && a.sheet <= to {
                a.sheet - 1
            } else if from > to && a.sheet >= to && a.sheet < from {
                a.sheet + 1
            } else {
                a.sheet
            };
            next.insert(Address::new(s, a.row, a.col));
        }
        self.dirty = next;
    }

    fn remap_active_for_move_sheet(&mut self, from: usize, to: usize) {
        if from == to {
            return;
        }
        if self.sheet == from {
            self.sheet = to;
        } else if from < to && self.sheet > from && self.sheet <= to {
            self.sheet -= 1;
        } else if from > to && self.sheet >= to && self.sheet < from {
            self.sheet += 1;
        }
    }

    /// 刪除工作表（末表拒絕；殘留參照重算轉 `#REF!`）。
    pub fn delete_sheet(&mut self, index: usize) {
        match self.workbook.remove_sheet(index) {
            Ok(()) => {
                self.remap_dirty_for_remove_sheet(index);
                if self.sheet == index {
                    // 刪作用中：停在同索引（已滑入下一表）或末表。
                    if self.sheet >= self.workbook.sheet_count() {
                        self.sheet = self.workbook.sheet_count().saturating_sub(1);
                    }
                } else if self.sheet > index {
                    self.sheet -= 1;
                }
                self.ensure_sheet_valid();
                self.recalc();
                if self.mode == Mode::Visual {
                    self.exit_visual();
                } else {
                    self.clear_pending();
                }
                self.mode = Mode::Normal;
                let name = self
                    .workbook
                    .sheets
                    .get(self.sheet)
                    .map(|s| s.name.clone())
                    .unwrap_or_default();
                self.status_message = Some(format!("工作表 {name}"));
                self.keep_visible();
            }
            Err(e) => {
                self.status_message = Some(e.to_string());
                self.clear_pending();
            }
        }
    }

    /// 工作表重排（`from` 移到 `to`；作用中與 dirty 跟著 remap）。
    pub fn move_sheet(&mut self, from: usize, to: usize) {
        match self.workbook.move_sheet(from, to) {
            Ok(()) => {
                self.remap_dirty_for_move_sheet(from, to);
                self.remap_active_for_move_sheet(from, to);
                self.ensure_sheet_valid();
                self.status_message = Some(format!("工作表 {from}->{to}"));
                self.clear_pending();
                self.keep_visible();
            }
            Err(e) => {
                self.status_message = Some(e.to_string());
                self.clear_pending();
            }
        }
    }

    /// 進入 Insert：取當前格可編輯文字為緩衝；`at_end` 決定文首/文尾。
    pub fn enter_insert(&mut self, at_end: bool) {
        let text = self.workbook.sheets[self.sheet]
            .get(self.cursor_row, self.cursor_col)
            .editable_text();
        self.edit_buffer = text.chars().collect();
        self.edit_cursor = if at_end { self.edit_buffer.len() } else { 0 };
        self.mode = Mode::Insert;
        self.clear_pending();
    }

    /// Insert 緩衝文字。
    pub fn edit_text(&self) -> String {
        self.edit_buffer.iter().collect()
    }

    /// 確認編輯：解析落格 + 標 dirty + 重算閉包 + 回 Normal + 依參數移格。
    pub fn confirm_edit(&mut self, drow: isize, dcol: isize) {
        let text: String = self.edit_buffer.iter().collect();
        let cell = ModelCell::from_input(&text);
        let addr = Address::new(self.sheet, self.cursor_row, self.cursor_col);
        let _ = self.workbook.sheets[self.sheet].set(
            self.cursor_row,
            self.cursor_col,
            cell,
        );
        self.mark_dirty(addr);
        self.recalc();
        self.mode = Mode::Normal;
        self.edit_buffer.clear();
        self.edit_cursor = 0;
        if drow != 0 || dcol != 0 {
            self.move_cursor(drow, dcol);
        } else {
            self.clear_pending();
        }
    }

    /// 取消編輯：丟棄緩衝、原文保留（模型未動）、回 Normal 停留。
    pub fn cancel_edit(&mut self) {
        self.mode = Mode::Normal;
        self.edit_buffer.clear();
        self.edit_cursor = 0;
        self.clear_pending();
    }

    /// Insert 單鍵（永不離開主迴圈；`Ctrl-C` 為取消非離開）。
    fn handle_insert_key(&mut self, code: KeyCode, mods: KeyModifiers) {
        match translate_insert(code, mods) {
            Some(InsertAction::Type(ch)) => {
                self.edit_buffer.insert(self.edit_cursor, ch);
                self.edit_cursor += 1;
            }
            Some(InsertAction::MoveLeft) => {
                self.edit_cursor = self.edit_cursor.saturating_sub(1);
            }
            Some(InsertAction::MoveRight) => {
                self.edit_cursor = (self.edit_cursor + 1).min(self.edit_buffer.len());
            }
            Some(InsertAction::Backspace) => {
                if self.edit_cursor > 0 {
                    self.edit_cursor -= 1;
                    self.edit_buffer.remove(self.edit_cursor);
                }
            }
            Some(InsertAction::Delete) => {
                if self.edit_cursor < self.edit_buffer.len() {
                    self.edit_buffer.remove(self.edit_cursor);
                }
            }
            Some(InsertAction::ConfirmStay) => self.confirm_edit(0, 0),
            Some(InsertAction::ConfirmDown) => self.confirm_edit(1, 0),
            Some(InsertAction::ConfirmRight) => self.confirm_edit(0, 1),
            Some(InsertAction::Cancel) => self.cancel_edit(),
            None => {}
        }
    }

    /// 處理單鍵；回傳 `true` 表示離開主迴圈（`q` / `Ctrl-C`，完整 `:q` 見 #18）。
    pub fn handle_key(&mut self, code: KeyCode, mods: KeyModifiers) -> bool {
        // Insert 內按鍵（含 Ctrl-C 取消）一律不離開。
        if self.mode == Mode::Insert {
            self.handle_insert_key(code, mods);
            return false;
        }
        let ctrl = mods.contains(KeyModifiers::CONTROL);
        let alt = mods.contains(KeyModifiers::ALT);
        let no_ctrl_alt = !ctrl && !alt;
        // Ctrl-C：Normal 離開，Visual 退出選取（避免誤關）。
        if ctrl
            && !alt
            && matches!(code, KeyCode::Char('c') | KeyCode::Char('C'))
        {
            if self.mode == Mode::Visual {
                self.exit_visual();
                return false;
            }
            return true;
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
        // 前綴第二鍵（Normal/Visual 共用，錨點保留由各 op 處理）。
        if (self.pending_g || self.pending_r || self.pending_c) && self.vim_enabled {
            // `gg` 到頂（保留錨點即展開）。
            if self.pending_g && no_ctrl_alt && code == KeyCode::Char('g') {
                self.go_top();
                return false;
            }
            // `gt` 下一表 / `gT` 上一表（含環繞，切表退 Visual）。
            if self.pending_g && no_ctrl_alt && code == KeyCode::Char('t') {
                self.next_sheet();
                return false;
            }
            if self.pending_g && no_ctrl_alt && code == KeyCode::Char('T') {
                self.prev_sheet();
                return false;
            }
            // 列操作：`ri` 上插、`ro` 下插、`rd` 刪。
            if self.pending_r && no_ctrl_alt {
                match code {
                    KeyCode::Char('i') | KeyCode::Char('I') => {
                        let at = self.cursor_row;
                        self.insert_row_at(at);
                        return false;
                    }
                    KeyCode::Char('o') | KeyCode::Char('O') => {
                        let at = self.cursor_row + 1;
                        self.insert_row_at(at);
                        return false;
                    }
                    KeyCode::Char('d') | KeyCode::Char('D') => {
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
                        let at = self.cursor_col;
                        self.insert_col_at(at);
                        return false;
                    }
                    KeyCode::Char('o') | KeyCode::Char('O') => {
                        let at = self.cursor_col + 1;
                        self.insert_col_at(at);
                        return false;
                    }
                    KeyCode::Char('d') | KeyCode::Char('D') => {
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
        // Visual 借用 Normal 映射（`translate_normal` 已接受 Visual）。
        // `v` 在 Visual 為退出，`i`/`a` 在 Visual 忽略，`q` 在 Visual 為退出非離開。
        if self.mode == Mode::Visual {
            // `q` 在 Visual 僅退出，不離開。
            if no_ctrl_alt && matches!(code, KeyCode::Char('q')) {
                self.exit_visual();
                return false;
            }
            match translate_normal(self.mode, self.vim_enabled, code, mods) {
                Some(NormalAction::Move(dr, dc)) => {
                    self.move_cursor(dr, dc);
                    return false;
                }
                Some(NormalAction::FirstG) => {
                    self.pending_g = true;
                    return false;
                }
                Some(NormalAction::FirstR) => {
                    self.pending_r = true;
                    return false;
                }
                Some(NormalAction::FirstC) => {
                    self.pending_c = true;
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
                Some(NormalAction::EnterVisual) => {
                    self.exit_visual();
                    return false;
                }
                Some(NormalAction::Yank) => {
                    self.yank();
                    return false;
                }
                Some(NormalAction::Cut) => {
                    self.cut();
                    return false;
                }
                Some(NormalAction::Paste) => {
                    self.paste();
                    return false;
                }
                Some(NormalAction::WidenCol) => {
                    self.widen_col();
                    return false;
                }
                Some(NormalAction::NarrowCol) => {
                    self.narrow_col();
                    return false;
                }
                Some(NormalAction::TallerRow) => {
                    self.taller_row();
                    return false;
                }
                Some(NormalAction::ShorterRow) => {
                    self.shorter_row();
                    return false;
                }
                Some(NormalAction::EnterInsertHead)
                | Some(NormalAction::EnterInsertTail) => {
                    // Visual 不直接進 Insert。
                    return false;
                }
                None => {}
            }
            // 方向鍵在 vim 關閉時仍可展開（`translate_normal` 已處理）；
            // 其餘未映射鍵忽略。
            return false;
        }
        match translate_normal(self.mode, self.vim_enabled, code, mods) {
            Some(NormalAction::Move(dr, dc)) => {
                self.move_cursor(dr, dc);
                return false;
            }
            Some(NormalAction::FirstG) => {
                self.pending_g = true;
                return false;
            }
            Some(NormalAction::FirstR) => {
                self.pending_r = true;
                return false;
            }
            Some(NormalAction::FirstC) => {
                self.pending_c = true;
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
            Some(NormalAction::EnterInsertHead) => {
                self.enter_insert(false);
                return false;
            }
            Some(NormalAction::EnterInsertTail) => {
                self.enter_insert(true);
                return false;
            }
            Some(NormalAction::EnterVisual) => {
                self.enter_visual();
                return false;
            }
            Some(NormalAction::Yank) => {
                self.yank();
                return false;
            }
            Some(NormalAction::Cut) => {
                self.cut();
                return false;
            }
            Some(NormalAction::Paste) => {
                self.paste();
                return false;
            }
            Some(NormalAction::WidenCol) => {
                self.widen_col();
                return false;
            }
            Some(NormalAction::NarrowCol) => {
                self.narrow_col();
                return false;
            }
            Some(NormalAction::TallerRow) => {
                self.taller_row();
                return false;
            }
            Some(NormalAction::ShorterRow) => {
                self.shorter_row();
                return false;
            }
            None => {}
        }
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
        self.ensure_sheet_valid();
        self.sync_to_area(frame.area());
        let edit_buffer = if self.mode == Mode::Insert {
            Some(self.edit_buffer.as_slice())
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
            viewport_top: self.viewport_top,
            viewport_left: self.viewport_left,
            edit_buffer,
            edit_cursor: self.edit_cursor,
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
        assert_eq!(h.state.edit_cursor, 0);
        assert_eq!(h.state.edit_text(), "Hi");
        h.press(KeyCode::Esc);
        assert_eq!(h.state.mode, Mode::Normal);
        // `a` 文尾。
        h.press(KeyCode::Char('a'));
        assert_eq!(h.state.mode, Mode::Insert);
        assert_eq!(h.state.edit_cursor, 2);
        assert_eq!(h.state.edit_text(), "Hi");
        h.press(KeyCode::Esc);
    }

    #[test]
    fn insert_arrows_move_text_cursor_and_typing_inserts() {
        let mut h = Harness::new(80, 20);
        put_text(&mut h, 0, 0, "Hi");
        h.press(KeyCode::Char('i'));
        assert_eq!(h.state.edit_cursor, 0);
        h.press(KeyCode::Right);
        assert_eq!(h.state.edit_cursor, 1);
        h.press(KeyCode::Char('X'));
        assert_eq!(h.state.edit_text(), "HXi");
        h.press(KeyCode::Left);
        h.press(KeyCode::Left);
        assert_eq!(h.state.edit_cursor, 0);
        // 左界夾取不 panic。
        h.press(KeyCode::Left);
        assert_eq!(h.state.edit_cursor, 0);
        h.press(KeyCode::Backspace);
        assert_eq!(h.state.edit_text(), "HXi");
        // 右界夾取。
        h.press(KeyCode::Right);
        h.press(KeyCode::Right);
        h.press(KeyCode::Right);
        h.press(KeyCode::Right);
        assert_eq!(h.state.edit_cursor, 3);
        h.press(KeyCode::Backspace);
        assert_eq!(h.state.edit_text(), "HX");
        h.press(KeyCode::Esc);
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
        assert_eq!(wb.sheets[0].get(0, 0).value, Value::Text("hello".to_string()));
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
        assert_eq!(h.state.edit_text(), "XXXorig");
        let quit = h.press_with_mods(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert!(!quit, "Ctrl-C in Insert must not quit");
        assert_eq!(h.state.mode, Mode::Normal);
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (0, 0));
        assert_eq!(h.state.cell_display(0, 0), "orig");
        // dirty 未標（取消不落格）。
        assert!(h.state.dirty.is_empty());
    }

    #[test]
    fn insert_marks_dirty_and_esc_stays_enter_down_tab_right() {
        let mut h = Harness::new(80, 20);
        h.press(KeyCode::Char('i'));
        type_str(&mut h, "v");
        h.press(KeyCode::Esc);
        assert_eq!(h.state.mode, Mode::Normal);
        assert_eq!((h.state.cursor_row, h.state.cursor_col), (0, 0));
        // #15 增量重算後 dirty 已清（落格即算，非公式無需重算）。
        assert!(h.state.dirty.is_empty());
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
        // Seam 2 經 harness：公式落格即算、改源格連動、dirty 清空。
        let mut h = Harness::new(80, 20);
        put_cell(&mut h, 0, 0, "1");
        put_cell(&mut h, 0, 1, "=A1+1");
        let n = h.state.recalc();
        assert!(n >= 1, "must eval at least B1, got {n}");
        assert_eq!(h.state.cell_display(0, 1), "2");
        // 改 A1=10（`a` 文尾進，緩衝 "1" + "0" = "10"）。
        h.state.cursor_row = 0;
        h.state.cursor_col = 0;
        h.press(KeyCode::Char('a'));
        h.press(KeyCode::Char('0'));
        h.press(KeyCode::Esc);
        assert!(h.state.dirty.is_empty(), "recalc must drain dirty");
        assert_eq!(h.state.cell_display(0, 1), "11");
        h.render();
        let text = h.buffer_text();
        assert!(text.contains("11"), "grid must show recalced 11:\n{text}");
    }

    #[test]
    fn harness_incremental_does_not_degrade_to_full() {
        // 50 無關公式 + 2 格鏈：改鏈頭只算閉包（計數可觀測不退化全量）。
        use crate::model::{Address, Cell};
        let mut h = Harness::new(80, 20);
        for i in 0..50 {
            h.state.workbook.sheets[0]
                .set(i, 5, Cell::from_input(&format!("={}+1", i + 1000)))
                .expect("in-bounds");
        }
        put_cell(&mut h, 0, 0, "1");
        put_cell(&mut h, 1, 0, "=A1+1");
        put_cell(&mut h, 2, 0, "=A2+1");
        let full = h.state.recalc();
        assert!(full >= 52, "full must cover all, got {full}");
        // 改 A1=10：經 mark + recalc 只算 A2/A3 鏈。
        h.state.workbook.sheets[0]
            .set(0, 0, Cell::from_input("10"))
            .expect("in-bounds");
        h.state.mark_dirty(Address::new(0, 0, 0));
        let inc = h.state.recalc();
        assert_eq!(h.state.cell_display(2, 0), "12");
        assert!(
            inc <= 2,
            "incremental must be <=2 (A2/A3), got {inc} (full {full})"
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
        assert_eq!(h.state.edit_cursor, 2);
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
    fn insert_shows_mode_and_edit_buffer_in_backend() {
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
        assert_eq!(h.state.edit_text(), "q");
        h.press(KeyCode::Esc);
        let quit2 = h.press(KeyCode::Char('q'));
        assert!(quit2, "q in Normal quits (skeleton `:q` 前)");
        let mut h2 = Harness::new(80, 20);
        let quit3 = h2.press_with_mods(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert!(quit3);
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
        // 貼後仍 Normal 無錨點，剪貼簿保留可連貼。
        assert_eq!(h.state.anchor, None);
        assert!(h.state.clipboard.is_some());
        h.render();
        let text = h.buffer_text();
        assert!(text.contains("1"), "pasted value must render:\n{text}");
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
        h.state
            .mark_dirty(crate::model::Address::new(0, 0, 1));
        let n = h.state.recalc();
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
        assert!(text.contains("Nums"), "buffer must show sheet Nums:\n{text}");
        assert!(text.contains("[1/2]") || text.contains("2/2") || text.contains("Nums!"),
            "buffer must show sheet position:\n{text}");
        // `gT` 上一表回首表。
        h.press(KeyCode::Char('g'));
        h.press(KeyCode::Char('T'));
        assert_eq!(h.state.sheet, 0);
        h.render();
        let text2 = h.buffer_text();
        assert!(text2.contains("Sheet1"), "buffer must show Sheet1:\n{text2}");
        assert!(text2.contains("20"), "grid must show cross value 20:\n{text2}");
    }

    #[test]
    fn gt_gT_wrap_and_vim_off_and_visual_exit() {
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
        assert!(h.state.status_message.as_deref().is_some_and(|s| s.contains("非法")));
        assert_eq!(h.state.workbook.sheet_count(), 2);
        h.state.add_sheet("A:B");
        assert!(h.state.status_message.as_deref().is_some_and(|s| s.contains("非法")));
        h.state.add_sheet("data");
        assert!(h.state.status_message.as_deref().is_some_and(|s| s.contains("非法")));
        h.state.rename_sheet(0, "");
        assert!(h.state.status_message.as_deref().is_some_and(|s| s.contains("非法")));
        assert_eq!(h.state.workbook.sheets[0].name, "Sheet1");
        h.state.rename_sheet(0, "x/y");
        assert!(h.state.status_message.as_deref().is_some_and(|s| s.contains("非法")));
        h.state.rename_sheet(0, "DATA");
        assert!(h.state.status_message.as_deref().is_some_and(|s| s.contains("非法")));
        // 越界切表報錯不切。
        h.state.switch_to_sheet(9);
        assert_eq!(h.state.sheet, 1);
        assert!(h.state.status_message.as_deref().is_some_and(|s| s.contains("不存在")));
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
        assert!(h
            .state
            .status_message
            .as_deref()
            .is_some_and(|s| s.contains("超過上限") || s.contains("32")));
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
        h2.state
            .mark_dirty(crate::model::Address::new(0, 0, 1));
        h2.state.recalc();
        assert_eq!(h2.state.cell_display(0, 1), "5");
        h2.state.delete_sheet(1);
        assert_eq!(h2.state.workbook.sheet_count(), 1);
        assert_eq!(h2.state.sheet, 0);
        assert_eq!(h2.state.cell_display(0, 1), "#REF!");
        h2.render();
        let text = h2.buffer_text();
        assert!(text.contains("#REF!"), "deleted ref must render #REF!:\n{text}");
        // 末表不可刪。
        h2.state.delete_sheet(0);
        assert_eq!(h2.state.workbook.sheet_count(), 1);
        assert!(h2
            .state
            .status_message
            .as_deref()
            .is_some_and(|s| s.contains("最後") || s.contains("不可")));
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
        assert!(h.state.status_message.as_deref().is_some_and(|s| !s.is_empty()));
        h.render();
    }
}
