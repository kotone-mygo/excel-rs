//! Crate-root behavior tests: scripted keys/paste → `AppState` → screen/queries.
//!
//! #75：`Harness` 與行為測試住在 `app` 之外，讓 #76–#78 的欄位私有化由編譯器
//! 守門。`app` 只留一個內部 seam（整快照與失敗回滾）。

use std::path::PathBuf;

use crossterm::event::{KeyCode, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

use ratatui::{Terminal, backend::TestBackend};

use crate::app::{AppState, PendingKey};
use crate::commit::Commit;
use crate::config::Config;
use crate::editor::Editor;
use crate::io::committed_fixture;
use crate::load::Loaded;
use crate::model::{Cell as ModelCell, MAX_COLS, MAX_ROWS, Workbook};
use crate::vim::Mode;

// ---- 測試 harness（腳本化按鍵 → AppState → TestBackend） ----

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

    /// 情境 hook：設定存檔目標（不落盤、不改未存檔基準）。
    pub fn stage_file_path(&mut self, path: impl Into<PathBuf>) {
        self.state.stage_file_path(path);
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

/// 測試輔助：Insert 模式必擁有編輯器。
fn editing(state: &AppState) -> &Editor {
    state.editor().expect("Insert must own an editor")
}

/// 去空白後比對（寬字元斷言共用，沿既有手法，#26）。
fn compact(s: &str) -> String {
    s.chars().filter(|c| *c != ' ').collect()
}

/// 畫面第 `y` 列的顯示文字（跳過寬字元尾格；`status_rows` 與 `screen_row` 共用）。
fn row_text(buf: &ratatui::buffer::Buffer, y: u16) -> String {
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
fn screen_row(h: &Harness, y: u16) -> String {
    row_text(h.terminal.backend().buffer(), y)
}

/// 情境 hook：只改視窗左錨點，保留 `top` 與 `lines`/`cols`（同直接寫 `viewport.left`）。
fn stage_viewport_left(h: &mut Harness, left: usize) {
    let top = h.state.viewport().top;
    h.stage_viewport_anchor(top, left);
}

// ---- 游標移動與邊界 ----

#[test]
fn hjkl_moves_cursor_and_renders_in_test_backend() {
    // Seam 1 demo：腳本化按鍵 → AppState → TestBackend 斷言。
    let mut h = Harness::new(80, 20);
    assert_eq!(h.state.cursor(), (0, 0));

    h.press(KeyCode::Char('l'));
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.cursor(), (1, 1));
    assert_eq!(h.state.cursor_a1(), "B2");

    h.press(KeyCode::Char('k'));
    h.press(KeyCode::Char('h'));
    assert_eq!(h.state.cursor(), (0, 0));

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
    assert_eq!(h.state.cursor(), (0, 0));
}

// ---- 畫面查詢輔助 ----

/// 由畫面推點擊點（#104：不重用命中公式）：欄名在表頭列 `y=1`，列號在
/// 左側 `x=1..=5`；回傳兩者交叉的格內左上角座標。列號可取多位數（`14`）。
fn screen_cell(h: &Harness, column_name: &str, row_label: &str) -> (u16, u16) {
    let buf = h.terminal.backend().buffer();
    let area = buf.area;
    // 固定 80×20：grid 佔上 17 列，表格欄名列是第一列內緣（y=1）。
    let header_y = 1;
    let col_x = (0..area.width)
        .find(|&x| buf[(x, header_y)].symbol() == column_name)
        .unwrap_or_else(|| panic!("column {column_name} must be on screen"));
    let row_y = (2..area.height)
        .find(|&y| {
            let label: String = (1..=5u16).map(|x| buf[(x, y)].symbol()).collect();
            label.trim() == row_label
        })
        .unwrap_or_else(|| panic!("row {row_label} must be on screen"));
    (col_x, row_y)
}

/// 畫面某格的背景色（#105：選取矩形與狀態列範圍一致的緩衝區斷言）。
fn cell_bg(h: &Harness, column: u16, row: u16) -> ratatui::style::Color {
    h.terminal.backend().buffer()[(column, row)].bg
}

/// 畫面某格的前景、背景與修飾（#110：預覽暗色、選取底色保留的斷言）。
fn cell_style(
    h: &Harness,
    column: u16,
    row: u16,
) -> (
    ratatui::style::Color,
    ratatui::style::Color,
    ratatui::style::Modifier,
) {
    let cell = &h.terminal.backend().buffer()[(column, row)];
    (cell.fg, cell.bg, cell.modifier)
}

// ---- 滑鼠：點擊、滾輪與跟隨（#103） ----

/// 左鍵按下（#104 點擊的唯一事件形狀）。
fn left_click(h: &mut Harness, column: u16, row: u16) {
    h.mouse(MouseEventKind::Down(MouseButton::Left), column, row);
}

/// 左鍵按住拖曳（#105：按下後的第一個 Drag 才進 Visual）。
fn left_drag(h: &mut Harness, column: u16, row: u16) {
    h.mouse(MouseEventKind::Drag(MouseButton::Left), column, row);
}

/// 左鍵放開（#105：Visual 中單格選取回 Normal，其餘留在 Visual）；座標即
/// 指標放開的位置，必須命中資料格才會收合。
fn left_up(h: &mut Harness, column: u16, row: u16) {
    h.mouse(MouseEventKind::Up(MouseButton::Left), column, row);
}

#[test]
fn mouse_click_moves_cell_cursor_and_status_to_hit_cell() {
    // #104：點擊可見格 → 格游標與狀態列位址都落在該格；座標由畫面推導。
    let mut h = Harness::new(80, 20);
    h.render();
    let (x, y) = screen_cell(&h, "C", "5");
    left_click(&mut h, x, y);
    assert_eq!(h.state.cursor(), (4, 2));
    assert_eq!(h.state.mode(), Mode::Normal);
    assert!(!h.state.is_dirty(), "click must not change file content");

    h.render();
    let text = h.buffer_text();
    assert!(text.contains("C5"), "status must show C5:\n{text}");

    // 同一份畫面再推 A1，點回左上。
    let (x, y) = screen_cell(&h, "A", "1");
    left_click(&mut h, x, y);
    assert_eq!(h.state.cursor(), (0, 0));
    h.render();
    assert!(h.buffer_text().contains("A1"), "status must show A1");
}

#[test]
fn mouse_click_reaches_blank_cell_outside_used_range() {
    // #104／US12：已用範圍外的空白格也可點，座標由畫面列號／欄名交叉推導。
    let mut h = Harness::new(80, 20);
    h.render();
    let (x, y) = screen_cell(&h, "D", "9");
    left_click(&mut h, x, y);
    assert_eq!(h.state.cursor(), (8, 3));
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cell_text(8, 3), "");
}

#[test]
fn mouse_click_ignores_header_border_status_and_blank_right_area() {
    // #104：欄名列、列號欄、邊框、狀態列與最後一欄右側空白都不改變狀態。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('j'));
    h.press(KeyCode::Char('l'));
    h.render();
    // 固定 80×20 版面硬編的忽略區（表頭 y=1、資料 y=2..15、下邊框 y=16、
    // 狀態列 y=17..；最後一欄右側空白 x=71..=78）。
    for (x, y) in [
        (8, 1),  // 欄名列
        (3, 4),  // 列號欄
        (0, 4),  // 左邊框
        (79, 4), // 右邊框
        (8, 0),  // 上邊框
        (8, 16), // 下邊框
        (8, 18), // 狀態列
        (75, 4), // 最後一欄右側空白
    ] {
        left_click(&mut h, x, y);
        assert_eq!(h.state.cursor(), (1, 1), "({x},{y}) must not move");
        assert_eq!(h.state.mode(), Mode::Normal);
    }
    assert_eq!(h.state.undo_depth(), 0, "ignored clicks must not record");
}

#[test]
fn mouse_moved_buttons_and_release_change_nothing() {
    // #104：`Moved`、右／中鍵與非 Visual 的放開不改變可觀察狀態；Drag 的
    // 選取行為由 #105 的測試釘住，滾輪改動視窗由 #106 的測試釘住。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('j'));
    h.render();
    let status = h.state.status().map(str::to_string);
    for kind in [
        MouseEventKind::Moved,
        MouseEventKind::Down(MouseButton::Right),
        MouseEventKind::Down(MouseButton::Middle),
        MouseEventKind::Up(MouseButton::Left),
    ] {
        h.mouse(kind, 33, 6); // C5
        assert_eq!(h.state.cursor(), (1, 0), "{kind:?} must not move");
        assert_eq!(
            h.state.mode(),
            Mode::Normal,
            "{kind:?} must not change mode"
        );
        assert_eq!(
            h.state.status().map(str::to_string),
            status,
            "{kind:?} must not change status"
        );
        assert_eq!(h.state.selection().anchor, None, "{kind:?} must not select");
    }
}

#[test]
fn mouse_wheel_scrolls_view_without_moving_cursor_or_status() {
    // #106／US13、US14：滾輪動視窗、不動格游標；狀態列與公式列仍顯示游標格。
    let mut h = Harness::new(80, 20);
    for row in 0..20 {
        put_text(&mut h, row, 0, &format!("R{row:02}"));
    }
    put_cell(&mut h, 1, 0, "=2+2");
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.cursor(), (1, 0));
    let dirty = h.state.is_dirty();
    h.render();
    let before = h.buffer_text();
    let status_before = h.status_rows();
    assert!(
        before.contains("R00") && before.contains("R13"),
        "first frame must paint rows 1-14:\n{before}"
    );
    assert_eq!(status_before[1], "=2+2", "A2 formula on the formula line");

    // 預設列高 1：3 顯示行 = 3 列。
    h.mouse(MouseEventKind::ScrollDown, 10, 5);
    assert_eq!(h.state.cursor(), (1, 0), "wheel must not move the cursor");
    assert_eq!(h.state.viewport().top, 3, "default row height steps 3 rows");
    assert_eq!(h.state.viewport().left, 0);
    assert_eq!(h.state.undo_depth(), 0, "wheel must not record history");
    assert_eq!(
        h.state.is_dirty(),
        dirty,
        "wheel must not change unsaved state"
    );
    h.render();
    let after = h.buffer_text();
    assert!(
        !after.contains("R00"),
        "row 1 must scroll off the screen:\n{after}"
    );
    assert!(
        after.contains("R03") && after.contains("R14"),
        "scrolled frame must paint rows 4-17:\n{after}"
    );
    let status_after = h.status_rows();
    assert_eq!(
        status_after[0], status_before[0],
        "status address must not change with the view"
    );
    assert!(
        status_after[0].contains("A2"),
        "status still shows the off-screen cursor cell:\n{}",
        status_after[0]
    );
    assert_eq!(
        status_after[1], "=2+2",
        "formula line still shows the off-screen cursor cell"
    );

    // 向上捲回同一批列。
    h.mouse(MouseEventKind::ScrollUp, 10, 5);
    assert_eq!(h.state.cursor(), (1, 0));
    assert_eq!(h.state.viewport().top, 0);
    h.render();
    assert!(
        h.buffer_text().contains("R00"),
        "scrolling back must paint row 1 again"
    );
    assert_eq!(h.status_rows(), status_before);
}

#[test]
fn mouse_wheel_step_rounds_up_to_whole_rows() {
    // #106：3 顯示行向上取整到整列；列高 2..=8 都至少前進 1 列，
    // 高度 3 以上的單列吃掉整個步長，高度 2 需要第二列補滿。
    for height in 2..=8u16 {
        let mut h = Harness::new(80, 20);
        for _ in 1..height {
            h.press(KeyCode::Char('+'));
        }
        assert_eq!(h.state.row_height(0), height);
        h.render();
        h.mouse(MouseEventKind::ScrollDown, 10, 5);
        let step = if height >= 3 { 1 } else { 2 };
        assert_eq!(
            h.state.viewport().top,
            step,
            "3 display lines with row height {height}"
        );
        h.render();
        h.mouse(MouseEventKind::ScrollUp, 10, 5);
        assert_eq!(
            h.state.viewport().top,
            0,
            "the up step mirrors the down step at row height {height}"
        );
    }

    // 兩列各高 2：3 顯示行跨兩列（2+2），取整到兩列之後。
    let mut w = Harness::new(80, 20);
    w.press(KeyCode::Char('+'));
    w.press(KeyCode::Char('j'));
    w.press(KeyCode::Char('+'));
    w.press(KeyCode::Char('g'));
    w.press(KeyCode::Char('g'));
    assert_eq!((w.state.row_height(0), w.state.row_height(1)), (2, 2));
    w.render();
    w.mouse(MouseEventKind::ScrollDown, 10, 5);
    assert_eq!(w.state.viewport().top, 2, "2+2 display lines take two rows");
    w.render();
    w.mouse(MouseEventKind::ScrollUp, 10, 5);
    assert_eq!(
        w.state.viewport().top,
        0,
        "the up step mirrors the down step"
    );
}

#[test]
fn any_key_restores_follow_and_cursor_row_visibility() {
    // #106／US15：捲動後按任何鍵（含不移動游標的鍵）把視窗拉回游標。
    let mut h = Harness::new(80, 20);
    for row in 0..20 {
        put_text(&mut h, row, 0, &format!("R{row:02}"));
    }
    h.render();
    h.mouse(MouseEventKind::ScrollDown, 10, 5);
    h.mouse(MouseEventKind::ScrollDown, 10, 5);
    assert_eq!(h.state.viewport().top, 6);
    h.render();
    assert!(
        !h.buffer_text().contains("R00"),
        "cursor row must be off screen after free scrolling"
    );
    // `q` 在 Normal 是 no-op（#18）；仍屬任何鍵盤輸入。
    h.press(KeyCode::Char('q'));
    assert_eq!(
        h.state.cursor(),
        (0, 0),
        "no-op key must not move the cursor"
    );
    h.render();
    assert_eq!(
        h.state.viewport().top,
        0,
        "follow must pull the view back to the cursor"
    );
    let text = h.buffer_text();
    assert!(
        text.contains("R00"),
        "cursor row must be visible again:\n{text}"
    );
    assert!(h.status_rows()[0].contains("A1"));
}

#[test]
fn native_horizontal_wheel_scrolls_one_column() {
    // #106／US30：原生水平滾輪一次一欄，游標與狀態列不動；不做 Shift 映射。
    let mut h = Harness::new(80, 20);
    for col in 0..10 {
        put_text(&mut h, 0, col, &format!("C{col:02}"));
    }
    h.render();
    h.mouse(MouseEventKind::ScrollRight, 10, 5);
    assert_eq!(h.state.viewport().left, 1);
    assert_eq!(
        h.state.cursor(),
        (0, 0),
        "horizontal wheel must not move the cursor"
    );
    h.render();
    let text = h.buffer_text();
    assert!(!text.contains("C00"), "column A must scroll off:\n{text}");
    assert!(
        text.contains("C01"),
        "column B must be the first painted data column:\n{text}"
    );
    assert!(
        h.status_rows()[0].contains("A1"),
        "status still shows the cursor cell"
    );

    h.mouse(MouseEventKind::ScrollLeft, 10, 5);
    assert_eq!(h.state.viewport().left, 0);
    // 左緣夾取：再往左仍停在欄 A。
    h.mouse(MouseEventKind::ScrollLeft, 10, 5);
    assert_eq!(h.state.viewport().left, 0);
}

#[test]
fn wheel_is_a_noop_in_insert_and_cmdline_but_scrolls_overlays() {
    // #106／US17、US18：模態輸入中滾輪不改變任何可觀察狀態；#107：兩個
    // 覆蓋層開啟時滾輪改捲覆蓋內容，不動底下的 grid，也不關閉覆蓋。
    let mut h = Harness::new(80, 20);
    for row in 0..20 {
        put_text(&mut h, row, 0, &format!("R{row:02}"));
    }

    h.press(KeyCode::Char('i'));
    h.render();
    for kind in [MouseEventKind::ScrollDown, MouseEventKind::ScrollRight] {
        h.mouse(kind, 10, 5);
    }
    assert_eq!(
        (h.state.viewport().top, h.state.viewport().left),
        (0, 0),
        "Insert: wheel must not scroll"
    );
    assert_eq!(h.state.cursor(), (0, 0));
    assert_eq!(h.state.mode(), Mode::Insert);
    h.press(KeyCode::Esc);

    for open in [KeyCode::Char(':'), KeyCode::Char('/')] {
        h.press(open);
        h.render();
        let mode = h.state.mode();
        assert!(mode.is_cmd_input(), "{mode:?} must be an input mode");
        h.mouse(MouseEventKind::ScrollDown, 10, 5);
        assert_eq!(h.state.viewport().top, 0, "{mode:?}: wheel must be a no-op");
        assert_eq!(h.state.mode(), mode);
        assert_eq!(h.state.cmdline_text(), "");
        h.press(KeyCode::Esc);
    }

    // 說明覆蓋：垂直滾輪捲動覆蓋內容（#107），底下的 grid 不動。
    h.press(KeyCode::Char('?'));
    assert!(h.state.help_visible());
    h.render();
    h.mouse(MouseEventKind::ScrollDown, 10, 5);
    assert!(h.state.help_visible());
    assert_eq!(h.state.help_scroll(), 3);
    assert_eq!(h.state.viewport().top, 0);
    h.press(KeyCode::Esc);

    // 公式速查覆蓋同樣捲自己的內容。
    h.press(KeyCode::F(1));
    h.render();
    h.mouse(MouseEventKind::ScrollDown, 10, 5);
    assert!(
        compact(&h.buffer_text()).contains("公式"),
        "cheat sheet must stay open"
    );
    assert_eq!(h.state.cheat_sheet_scroll(), 3);
    assert_eq!(h.state.viewport().top, 0);
}

#[test]
fn help_overlay_wheel_scrolls_three_lines_and_clamps() {
    // #107／US19：一覽開啟時滾輪一次 3 行，沿用既有捲動的上下限夾取；
    // 底層 grid 視窗不動。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('?'));
    assert!(h.state.help_visible());
    h.render();
    let top = h.buffer_text();

    h.mouse(MouseEventKind::ScrollDown, 10, 5);
    assert_eq!(h.state.help_scroll(), 3, "wheel down must scroll 3 lines");
    h.render();
    assert_ne!(top, h.buffer_text(), "wheel down must change the overlay");
    assert_eq!(
        h.state.viewport().top,
        0,
        "overlay wheel must not scroll the grid"
    );

    h.mouse(MouseEventKind::ScrollUp, 10, 5);
    assert_eq!(
        h.state.help_scroll(),
        0,
        "wheel up must scroll 3 lines back"
    );
    h.render();
    assert_eq!(
        top,
        h.buffer_text(),
        "wheel back to the top must restore the screen"
    );
    assert!(!h.state.is_dirty(), "wheel over help must stay read-only");
    assert_eq!(h.state.undo_depth(), 0, "wheel must not push undo");

    // 頂端夾取：再往上仍停在 0。
    h.mouse(MouseEventKind::ScrollUp, 10, 5);
    assert_eq!(h.state.help_scroll(), 0);
    // 底端夾取：一路往下停在最大偏移，重繪穩定。
    for _ in 0..300 {
        h.mouse(MouseEventKind::ScrollDown, 10, 5);
    }
    assert_eq!(h.state.help_scroll(), h.state.help_scroll_limit());
    h.render();
    let bottom = h.buffer_text();
    h.mouse(MouseEventKind::ScrollDown, 10, 5);
    assert_eq!(h.state.help_scroll(), h.state.help_scroll_limit());
    h.render();
    assert_eq!(bottom, h.buffer_text(), "bottom clamp must stay stable");
    assert!(h.state.help_visible(), "wheel must not close the overlay");
}

#[test]
fn cheat_sheet_wheel_scrolls_three_lines_and_clamps() {
    // #107：公式速查的滾輪語義與一覽相同（一次 3 行、上下限夾取），
    // 底層 grid 視窗不動。
    let mut h = Harness::new(80, 10);
    h.press(KeyCode::F(1));
    h.render();
    let top = h.buffer_text();

    h.mouse(MouseEventKind::ScrollDown, 10, 5);
    assert_eq!(
        h.state.cheat_sheet_scroll(),
        3,
        "wheel down must scroll 3 lines"
    );
    h.render();
    assert_ne!(top, h.buffer_text(), "wheel down must change the overlay");
    assert_eq!(
        h.state.viewport().top,
        0,
        "overlay wheel must not scroll the grid"
    );

    h.mouse(MouseEventKind::ScrollUp, 10, 5);
    assert_eq!(h.state.cheat_sheet_scroll(), 0);
    h.render();
    assert_eq!(
        top,
        h.buffer_text(),
        "wheel back to the top must restore the screen"
    );

    // 頂端與底端夾取：多滾不越界，重繪穩定。
    h.mouse(MouseEventKind::ScrollUp, 10, 5);
    assert_eq!(h.state.cheat_sheet_scroll(), 0);
    for _ in 0..300 {
        h.mouse(MouseEventKind::ScrollDown, 10, 5);
    }
    let bottom_scroll = h.state.cheat_sheet_scroll();
    assert!(bottom_scroll > 0, "cheat sheet must have scrolled");
    h.render();
    let bottom = h.buffer_text();
    h.mouse(MouseEventKind::ScrollDown, 10, 5);
    assert_eq!(h.state.cheat_sheet_scroll(), bottom_scroll);
    h.render();
    assert_eq!(bottom, h.buffer_text(), "bottom clamp must stay stable");
    assert!(
        compact(&bottom).contains("#REF!"),
        "bottom must show the last error line:\n{bottom}"
    );
}

#[test]
fn overlay_jk_and_wheel_share_one_offset() {
    // #107：j/k 與滾輪改同一個偏移，交錯使用後位置一致，畫面也一致。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('?'));
    h.render();
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.help_scroll(), 1, "j scrolls one line");
    h.mouse(MouseEventKind::ScrollDown, 10, 5);
    assert_eq!(h.state.help_scroll(), 4, "wheel adds three lines");
    h.press(KeyCode::Char('k'));
    assert_eq!(h.state.help_scroll(), 3, "k scrolls one line back");
    h.mouse(MouseEventKind::ScrollUp, 10, 5);
    assert_eq!(h.state.help_scroll(), 0, "wheel subtracts three lines");
    // 相同偏移（3 行）由鍵盤與滾輪各自到達，畫面必須一致。
    for _ in 0..3 {
        h.press(KeyCode::Char('j'));
    }
    h.render();
    let keyboard_screen = h.buffer_text();
    h.mouse(MouseEventKind::ScrollUp, 10, 5);
    assert_eq!(h.state.help_scroll(), 0);
    h.mouse(MouseEventKind::ScrollDown, 10, 5);
    assert_eq!(h.state.help_scroll(), 3);
    h.render();
    assert_eq!(
        keyboard_screen,
        h.buffer_text(),
        "same offset must render the same help screen"
    );
    h.press(KeyCode::Esc);

    // 公式速查共用同一套偏移。
    let mut c = Harness::new(80, 12);
    c.press(KeyCode::F(1));
    c.render();
    c.mouse(MouseEventKind::ScrollDown, 10, 5);
    c.press(KeyCode::Char('j'));
    assert_eq!(c.state.cheat_sheet_scroll(), 4);
    c.mouse(MouseEventKind::ScrollUp, 10, 5);
    c.press(KeyCode::Char('k'));
    assert_eq!(c.state.cheat_sheet_scroll(), 0);
    assert!(
        compact(&c.buffer_text()).contains("新手入口"),
        "top offset must restore the first cheat sheet line"
    );
}

#[test]
fn overlay_clicks_change_nothing() {
    // #107／US20：覆蓋層中的點擊、拖曳與其他滑鼠事件都不改變可見性、
    // 捲動位置、游標或模式。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('l'));
    let cursor = h.state.cursor();
    let anchor = h.state.selection().anchor;
    h.press(KeyCode::Char('?'));
    h.render();
    h.mouse(MouseEventKind::ScrollDown, 10, 5);
    h.mouse(MouseEventKind::ScrollDown, 10, 5);
    h.render();
    let before = h.buffer_text();
    let scroll = h.state.help_scroll();

    left_click(&mut h, 10, 5);
    left_drag(&mut h, 15, 6);
    left_up(&mut h, 15, 6);
    h.mouse(MouseEventKind::Down(MouseButton::Right), 10, 5);
    h.mouse(MouseEventKind::Down(MouseButton::Middle), 10, 5);
    h.mouse(MouseEventKind::Moved, 20, 8);
    h.mouse(MouseEventKind::ScrollLeft, 10, 5);
    h.mouse(MouseEventKind::ScrollRight, 10, 5);
    assert!(h.state.help_visible(), "click must not close help");
    assert_eq!(h.state.help_scroll(), scroll, "click must not scroll");
    assert_eq!(h.state.cursor(), cursor, "click must not move the cursor");
    assert_eq!(h.state.mode(), Mode::Visual, "click must not change mode");
    assert_eq!(h.state.selection().anchor, anchor);
    h.render();
    assert_eq!(before, h.buffer_text(), "screen must not change");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.mode(), Mode::Visual, "Esc returns to Visual");

    // 公式速查在 Insert 中：點擊不提交、不移動、不關閉也不捲動；滾輪
    // 依優先序捲動覆蓋內容（覆蓋優先於 Insert）。
    let mut c = Harness::new(80, 20);
    c.press(KeyCode::Char('i'));
    type_str(&mut c, "=SUM(");
    let text = editing(&c.state).text();
    let cursor = c.state.cursor();
    c.press(KeyCode::F(1));
    c.render();
    c.mouse(MouseEventKind::ScrollDown, 10, 5);
    let scroll = c.state.cheat_sheet_scroll();
    assert_eq!(scroll, 3, "wheel must scroll the cheat sheet over Insert");
    c.render();
    let before = c.buffer_text();
    left_click(&mut c, 10, 5);
    left_drag(&mut c, 15, 6);
    left_up(&mut c, 15, 6);
    assert_eq!(c.state.mode(), Mode::Insert);
    assert_eq!(editing(&c.state).text(), text);
    assert_eq!(c.state.cursor(), cursor);
    assert_eq!(c.state.cheat_sheet_scroll(), scroll);
    c.render();
    assert_eq!(before, c.buffer_text(), "screen must not change");
}

#[test]
fn overlay_footer_is_fixed_on_last_inner_row_for_both_overlays() {
    // #107：footer 固定在框內最後一列、兩覆蓋共用同一行文字、不隨內容捲動，
    // 也不會重複出現在內容列；80×20 的內寬 78 足以完整顯示 76 欄，不得截斷。
    let footer = crate::ui::OVERLAY_FOOTER;
    assert_eq!(
        crate::text::display_width(footer),
        76,
        "footer must stay 76 display columns"
    );
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('?'));
    h.render();
    let footer_y = 18; // 80×20：最後一列內緣（上下邊框各佔 1 列）。
    let top_footer = screen_row(&h, footer_y);
    assert!(
        top_footer.contains(footer),
        "help footer must render whole on the last inner row (no truncation):\n{top_footer}"
    );
    let top = h.buffer_text();
    h.mouse(MouseEventKind::ScrollDown, 10, 5);
    h.render();
    assert_ne!(top, h.buffer_text(), "help content must scroll");
    assert_eq!(
        screen_row(&h, footer_y),
        top_footer,
        "footer must not scroll with the content"
    );
    for y in 1..footer_y {
        assert!(
            !screen_row(&h, y).contains(footer),
            "footer text must not repeat in content row {y}"
        );
    }
    h.press(KeyCode::Esc);

    let mut c = Harness::new(80, 20);
    c.press(KeyCode::F(1));
    c.render();
    let cheat_footer = screen_row(&c, footer_y);
    assert!(
        cheat_footer.contains(footer),
        "cheat sheet footer must render whole on the last inner row:\n{cheat_footer}"
    );
    assert_eq!(
        cheat_footer, top_footer,
        "both overlays must share the same footer line"
    );
    c.mouse(MouseEventKind::ScrollDown, 10, 5);
    c.render();
    assert_eq!(
        screen_row(&c, footer_y),
        top_footer,
        "cheat sheet footer must not scroll either"
    );
}

#[test]
fn overlay_visible_budget_and_limit_match_rendered_content_rows() {
    // #107：可見內容列 = 高 - 3（上下邊框 + footer），捲動上限同步扣掉
    // footer；預算以畫面量到的內容列為獨立基準，不重算實作公式。
    for height in [8u16, 10, 20, 40] {
        let mut h = Harness::new(80, height);
        h.press(KeyCode::Char('?'));
        h.render();
        let footer_y = (0..height)
            .find(|&y| screen_row(&h, y).contains(crate::ui::OVERLAY_FOOTER))
            .unwrap_or_else(|| panic!("footer must render at height {height}"));
        assert_eq!(
            footer_y,
            height - 2,
            "footer must occupy the last inner row at height {height}"
        );
        let content_rows = usize::from(footer_y - 1);
        assert_eq!(
            content_rows,
            usize::from(height) - 3,
            "content rows must subtract both borders and the footer"
        );
        assert_eq!(
            h.state.help_scroll_limit(),
            crate::ui::help_total_lines() - content_rows,
            "scroll limit must use the footer-reduced budget at height {height}"
        );
    }

    // 公式速查共用同一預算：高 8 只有 5 列內容，滾到底時最後一行可見且
    // 再多滾不再改變；上限即「內容總行 - 5」。
    let mut c = Harness::new(80, 8);
    c.press(KeyCode::F(1));
    c.render();
    let content_rows = 5usize; // 畫面上 footer 之上、上邊框之下的列數。
    for _ in 0..300 {
        c.mouse(MouseEventKind::ScrollDown, 10, 3);
    }
    assert_eq!(
        c.state.cheat_sheet_scroll(),
        crate::formula::cheat_sheet_lines().len() - content_rows,
        "cheat sheet limit must subtract the footer row"
    );
    c.render();
    assert!(
        compact(&c.buffer_text()).contains("#REF!"),
        "bottom must show the last error line with only five content rows:\n{}",
        c.buffer_text()
    );
    let bottom = c.buffer_text();
    c.mouse(MouseEventKind::ScrollDown, 10, 3);
    assert_eq!(
        c.state.cheat_sheet_scroll(),
        crate::formula::cheat_sheet_lines().len() - content_rows
    );
    c.render();
    assert_eq!(bottom, c.buffer_text(), "bottom clamp must stay stable");

    // 半頁步長也吃同一份預算：80×10 內容 7 列 → Ctrl-D 捲 3 列（不是舊的
    // 8/2＝4）。兩個覆蓋共用 `draw_to` 更新的可見行數。
    let mut half = Harness::new(80, 10);
    half.press(KeyCode::Char('?'));
    half.render();
    half.press_with_mods(KeyCode::Char('d'), KeyModifiers::CONTROL);
    assert_eq!(
        half.state.help_scroll(),
        3,
        "help half-page step must use footer-reduced content rows"
    );
    let mut cheat_half = Harness::new(80, 10);
    cheat_half.press(KeyCode::F(1));
    cheat_half.render();
    cheat_half.press_with_mods(KeyCode::Char('d'), KeyModifiers::CONTROL);
    assert_eq!(
        cheat_half.state.cheat_sheet_scroll(),
        3,
        "cheat sheet half-page step must use footer-reduced content rows"
    );
}

#[test]
fn overlay_short_windows_keep_border_content_and_footer() {
    // #107：80×8／120×8 這類矮視窗仍畫出邊框、至少一列內容與 footer，
    // 內容捲動後也不破版；80×20 對照。
    fn assert_chrome(h: &Harness, width: u16, height: u16, overlay: &str) {
        let top = screen_row(h, 0);
        let bottom = screen_row(h, height - 1);
        assert!(
            top.starts_with('┌') && top.contains('┐'),
            "{overlay} {width}×{height}: top border missing:\n{top}"
        );
        assert!(
            bottom.starts_with('└') && bottom.contains('┘'),
            "{overlay} {width}×{height}: bottom border missing:\n{bottom}"
        );
        assert!(
            screen_row(h, height - 2).contains(crate::ui::OVERLAY_FOOTER),
            "{overlay} {width}×{height}: footer missing or truncated on last inner row"
        );
        if height > 3 {
            assert!(
                !screen_row(h, 1).trim().is_empty(),
                "{overlay} {width}×{height}: at least one content row must render"
            );
        }
    }

    for (width, height) in [(80u16, 8u16), (120, 8), (80, 20)] {
        let mut help = Harness::new(width, height);
        help.press(KeyCode::Char('?'));
        help.render();
        assert_chrome(&help, width, height, "help");
        help.press(KeyCode::Char('j'));
        help.render();
        assert_chrome(&help, width, height, "help scrolled");
        help.press(KeyCode::Esc);

        let mut cheat = Harness::new(width, height);
        cheat.press(KeyCode::F(1));
        cheat.render();
        assert_chrome(&cheat, width, height, "cheat");
        cheat.mouse(MouseEventKind::ScrollDown, 10, 3);
        cheat.render();
        assert_chrome(&cheat, width, height, "cheat scrolled");
    }
}

#[test]
fn click_after_free_scroll_lands_on_pointer_cell() {
    // #106／US16：捲動後的點擊以捲動幀的幾何命中，游標落在指標下的格。
    let mut h = Harness::new(80, 20);
    for row in 0..20 {
        put_text(&mut h, row, 0, &format!("R{row:02}"));
    }
    h.render();
    h.mouse(MouseEventKind::ScrollDown, 10, 5);
    h.mouse(MouseEventKind::ScrollDown, 10, 5);
    h.render();
    assert_eq!(h.state.viewport().top, 6);
    // 固定 80×20 版面：資料列 y=2、欄 B 的資料 x=20；列 9 在捲動後仍可見。
    let (x, y) = screen_cell(&h, "B", "9");
    left_click(&mut h, x, y);
    assert_eq!(h.state.cursor(), (8, 1), "click must land on B9");
    h.render();
    let text = h.buffer_text();
    assert!(
        h.status_rows()[0].contains("B9"),
        "status must show the clicked cell:\n{text}"
    );
}

#[test]
fn click_after_horizontal_scroll_lands_on_pointer_cell() {
    // #104 AC「水平捲動後」／#103「水平捲動後命中」：原生右捲兩次後，由畫面
    // 的欄名與列號交叉推導點擊點，不重用命中公式；左捲回原點後同樣可點。
    let mut h = Harness::new(80, 20);
    for col in 0..8 {
        put_text(&mut h, 4, col, &format!("V{col}"));
    }
    h.render();
    h.mouse(MouseEventKind::ScrollRight, 10, 5);
    h.mouse(MouseEventKind::ScrollRight, 10, 5);
    assert_eq!(
        h.state.viewport().left,
        2,
        "two native right-wheel events scroll two columns"
    );
    h.render();
    let text = h.buffer_text();
    assert!(
        !text.contains("VA") && !text.contains("VB"),
        "columns A/B must be off screen:\n{text}"
    );

    let (x, y) = screen_cell(&h, "D", "5");
    left_click(&mut h, x, y);
    assert_eq!(
        h.state.cursor(),
        (4, 3),
        "click must land on D5 in the scrolled viewport"
    );
    h.render();
    assert!(
        h.status_rows()[0].contains("D5"),
        "status must show the clicked address:\n{}",
        h.status_rows()[0]
    );

    // 左捲兩次回到 A 起點，再用同一套畫面推導點 B2。
    h.mouse(MouseEventKind::ScrollLeft, 10, 5);
    h.mouse(MouseEventKind::ScrollLeft, 10, 5);
    assert_eq!(h.state.viewport().left, 0);
    h.render();
    let (x, y) = screen_cell(&h, "B", "2");
    left_click(&mut h, x, y);
    assert_eq!(h.state.cursor(), (1, 1), "click after scrolling back left");
    h.render();
    assert!(
        h.status_rows()[0].contains("B2"),
        "status must show B2 after scrolling back:\n{}",
        h.status_rows()[0]
    );
}

#[test]
fn left_press_restores_follow_before_overlay_and_cmdline_early_returns() {
    // #106／spec「任何 Down(Left) 都把 follow 設回 true」：覆蓋層與命令列即使
    // 忽略點擊，也必須恢復跟隨。兩者用既有命令開啟（按鍵本身就會恢復跟隨，
    // 蓋掉 free-scroll 原點），再驗證下一幀把視窗拉回游標。
    fn stage_scrolled_rows() -> Harness {
        let mut h = Harness::new(80, 20);
        for row in 0..20 {
            put_text(&mut h, row, 0, &format!("R{row:02}"));
        }
        h.render();
        h.mouse(MouseEventKind::ScrollDown, 10, 5);
        h.mouse(MouseEventKind::ScrollDown, 10, 5);
        assert_eq!(h.state.viewport().top, 6);
        h
    }

    let mut help = stage_scrolled_rows();
    help.state.open_help();
    help.render();
    assert_eq!(
        help.state.viewport().top,
        6,
        "opening help by command keeps the free-scroll origin"
    );
    left_click(&mut help, 10, 5);
    assert!(help.state.help_visible(), "overlay click stays ignored");
    help.render();
    assert_eq!(
        help.state.viewport().top,
        0,
        "ignored left press in help must still restore follow"
    );

    let mut cmdline = stage_scrolled_rows();
    cmdline.state.enter_command();
    cmdline.render();
    assert_eq!(cmdline.state.viewport().top, 6);
    left_click(&mut cmdline, 10, 5);
    assert!(cmdline.state.mode().is_cmd_input());
    cmdline.render();
    assert_eq!(
        cmdline.state.viewport().top,
        0,
        "ignored left press in the command line must still restore follow"
    );
}

#[test]
fn click_on_ignored_area_after_free_scroll_restores_follow() {
    // #106：任何左鍵按下都恢復跟隨，即使它落在欄名列上而被忽略、不移動游標。
    let mut h = Harness::new(80, 20);
    for row in 0..20 {
        put_text(&mut h, row, 0, &format!("R{row:02}"));
    }
    h.render();
    h.mouse(MouseEventKind::ScrollDown, 10, 5);
    h.render();
    assert_eq!(h.state.viewport().top, 3);
    left_click(&mut h, 33, 1); // 欄名列：不命中任何格
    assert_eq!(h.state.cursor(), (0, 0), "header click must not move");
    h.render();
    assert_eq!(
        h.state.viewport().top,
        0,
        "down on an ignored area must still restore follow"
    );
    assert!(h.buffer_text().contains("R00"));
}

#[test]
fn click_after_free_scroll_restores_follow_for_tall_rows() {
    // #106：點擊先恢復跟隨，下一幀把只露出一部分的高游標列整列拉進畫面。
    let mut h = Harness::new(80, 20);
    for _ in 0..7 {
        h.press(KeyCode::Char('+'));
    }
    h.press(KeyCode::Char('j'));
    for _ in 0..7 {
        h.press(KeyCode::Char('+'));
    }
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('g'));
    h.render();
    assert_eq!(h.state.cursor(), (0, 0));
    assert_eq!(h.state.viewport().top, 0);
    // 頂端滾輪把跟隨關掉（原點已夾在 0）。
    h.mouse(MouseEventKind::ScrollUp, 10, 5);
    h.render();
    assert_eq!(h.state.viewport().top, 0);
    // 80×20：可用 14 顯示行；列 1 高 8、列 2 高 8，row 2 只露出 6 行。
    // 點它露出的最後一行 y=15（資料自 y=2 起算），x=7 是第一資料欄。
    left_click(&mut h, 7, 15);
    assert_eq!(
        h.state.cursor(),
        (1, 0),
        "click must map to the partially visible row"
    );
    h.render();
    assert_eq!(
        h.state.viewport().top,
        1,
        "follow must pull the tall cursor row fully into view"
    );
    assert!(h.status_rows()[0].contains("A2"));
}

#[test]
fn mouse_click_in_insert_commits_value_then_moves() {
    // #104／US21：Insert 中點別格先走一般提交保留已輸入內容，再絕對移格。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "hello");
    assert_eq!(h.state.mode(), Mode::Insert);
    h.render();

    let (x, y) = screen_cell(&h, "B", "2");
    left_click(&mut h, x, y);
    assert_eq!(h.state.mode(), Mode::Normal, "click must finish editing");
    assert_eq!(h.state.cursor(), (1, 1));
    assert_eq!(h.state.cell_text(0, 0), "hello", "typed value must survive");
    assert!(h.state.is_dirty());

    h.render();
    let text = h.buffer_text();
    assert!(
        text.contains("hello"),
        "committed value must render:\n{text}"
    );
    assert!(text.contains("B2"), "status must show B2:\n{text}");
}

#[test]
fn mouse_click_on_same_cell_in_insert_keeps_editing() {
    // #104／US22：Insert 中點同一格是 no-op，不提交、不結束編輯。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "x");
    h.render();
    let (x, y) = screen_cell(&h, "A", "1");
    left_click(&mut h, x, y);
    assert_eq!(h.state.mode(), Mode::Insert);
    assert_eq!(h.state.cursor(), (0, 0));
    assert_eq!(editing(&h.state).text(), "x");
    assert!(!h.state.is_dirty(), "same-cell click must not commit");
}

#[test]
fn mouse_click_in_visual_collapses_selection_and_moves() {
    // #104／US7：Visual 中點擊收合選取回 Normal，並把游標移到命中格。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('l'));
    h.press(KeyCode::Char('j'));
    assert!(h.state.is_visual());
    h.render();

    let (x, y) = screen_cell(&h, "C", "3");
    left_click(&mut h, x, y);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor(), (2, 2));
    assert_eq!(h.state.selection().anchor, None);
    h.render();
    assert!(h.buffer_text().contains("C3"));
}

#[test]
fn mouse_click_is_ignored_by_overlays_and_command_input() {
    // #104：覆蓋層與命令列中的點擊依既有優先序被忽略（不移動、不關閉）。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('?'));
    assert!(h.state.help_visible());
    h.render();
    left_click(&mut h, 33, 6);
    assert!(h.state.help_visible(), "help must stay open");
    assert_eq!(h.state.cursor(), (0, 0));
    h.press(KeyCode::Esc);

    h.press(KeyCode::F(1));
    h.render();
    assert!(
        compact(&h.buffer_text()).contains("公式"),
        "cheat sheet must be open"
    );
    left_click(&mut h, 33, 6);
    assert_eq!(h.state.cursor(), (0, 0));
    assert!(
        compact(&h.buffer_text()).contains("公式"),
        "cheat sheet click must be ignored, not close it"
    );
    h.press(KeyCode::Esc);

    h.press(KeyCode::Char(':'));
    assert_eq!(h.state.mode(), Mode::CommandLine);
    h.render();
    left_click(&mut h, 33, 6);
    assert_eq!(h.state.mode(), Mode::CommandLine);
    assert_eq!(h.state.cursor(), (0, 0));
    h.press(KeyCode::Esc);

    h.press(KeyCode::Char('/'));
    assert_eq!(h.state.mode(), Mode::Search);
    h.render();
    left_click(&mut h, 33, 6);
    assert_eq!(h.state.mode(), Mode::Search);
    assert_eq!(h.state.cursor(), (0, 0));
}

#[test]
fn mouse_click_on_spilled_text_selects_column_under_pointer() {
    // #104／US31：溢出顯示的文字以指標所在欄為準，不追回來源格。
    let mut h = Harness::new(80, 20);
    h.stage_cell(0, 0, ModelCell::from_input("abcdefghijklmnopqrstuvwxyz"));
    h.render();
    let text = h.buffer_text();
    assert!(
        compact(&text).contains("abcdefghijklmnopqrstuvwxyz"),
        "long value must spill across columns:\n{text}"
    );
    // x=22 落在 B 欄（x=20..31）的溢出文字上。
    left_click(&mut h, 22, 2);
    assert_eq!(h.state.cursor(), (0, 1), "must select B1, not source A1");
}

#[test]
fn mouse_click_discards_pending_numeric_prefix() {
    // #104：點擊是絕對移動，與既有移動命令一致丟棄數字前綴。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('3'));
    assert_eq!(h.state.pending_count(), Some(3));
    h.render();
    let (x, y) = screen_cell(&h, "B", "2");
    left_click(&mut h, x, y);
    assert_eq!(h.state.cursor(), (1, 1));
    assert_eq!(h.state.pending_count(), None);
    // 後續 `j` 走一步，不吞先前的 3。
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.cursor(), (2, 1));
}

#[test]
fn mouse_events_are_ignored_when_mouse_disabled() {
    // #104／#105：`:set mouse off` 與 `[mouse] enabled = false` 都讓事件被忽略。
    let mut h = Harness::new(80, 20);
    h.render();
    assert!(!type_cmd(&mut h, "set mouse off"));
    left_click(&mut h, 33, 6);
    left_drag(&mut h, 33, 6);
    left_up(&mut h, 33, 6);
    assert_eq!(h.state.cursor(), (0, 0));
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.selection().anchor, None);
    h.mouse(MouseEventKind::ScrollDown, 10, 5);
    h.mouse(MouseEventKind::ScrollRight, 10, 5);
    assert_eq!(
        (h.state.viewport().top, h.state.viewport().left),
        (0, 0),
        "wheel must be ignored while capture is off"
    );

    let config = Config {
        mouse: crate::config::MouseConfig { enabled: false },
        ..Config::default()
    };
    let mut c = Harness::with_config(80, 20, &config);
    c.render();
    left_click(&mut c, 33, 6);
    left_drag(&mut c, 33, 6);
    assert_eq!(c.state.cursor(), (0, 0));
    assert_eq!(c.state.mode(), Mode::Normal);
    c.mouse(MouseEventKind::ScrollDown, 10, 5);
    assert_eq!(
        (c.state.viewport().top, c.state.viewport().left),
        (0, 0),
        "config-disabled capture must ignore the wheel too"
    );
    // `:set mouse on` 交回後同一個事件形狀立即生效（下一輪主迴圈對帳）。
    assert!(!type_cmd(&mut c, "set mouse on"));
    c.render();
    left_click(&mut c, 33, 6);
    assert_eq!(c.state.cursor(), (4, 2));
}

#[test]
fn mouse_events_do_not_enter_dot_replay_or_overwrite_repeat() {
    // #104：滑鼠不進 `.` 重播、不寫 `Repeat`；先前的編輯仍可重播。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "hi");
    h.press(KeyCode::Enter); // 提交 A1 並下移到 A2；Repeat 記住這次編輯
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cell_text(0, 0), "hi");

    h.render();
    h.mouse(MouseEventKind::Moved, 33, 6);
    let (x, y) = screen_cell(&h, "B", "3");
    left_click(&mut h, x, y);
    assert_eq!(h.state.cursor(), (2, 1));

    // `.` 仍重播剛才的編輯（若點擊污染 Repeat 就不會落到 B3）。
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.cell_text(2, 1), "hi", "dot must replay the edit");
    assert_eq!(h.state.cursor(), (3, 1), "edit's confirm move must apply");
}

#[test]
fn mouse_capture_failure_warns_and_keeps_keyboard_usable() {
    // #104：擷取失敗不中止啟動；狀態列留一則警告，鍵盤照常可用。終端機
    // 序列沒有注入點（見 spec Testing Decisions），此處走 `main` 的
    // production 通報接縫，經 `Harness` 的一行委派。
    let mut h = Harness::new(80, 20);
    h.warn_mouse_capture_failed("unsupported");
    let msg = h.state.status().unwrap_or_default().to_string();
    assert!(
        msg.contains("滑鼠擷取失敗") && msg.contains("unsupported"),
        "status must warn about capture failure, got: {msg}"
    );
    assert_eq!(
        msg.matches("滑鼠擷取失敗").count(),
        1,
        "exactly one warning status must exist"
    );
    // 警告後 app 仍可用：按 `l` 把格游標移到 B1。
    h.press(KeyCode::Char('l'));
    assert_eq!(h.state.cursor(), (0, 1), "keyboard must stay usable");
    h.render();
    let status = h.status_rows()[0].clone();
    assert_eq!(
        status.matches("滑鼠擷取失敗").count(),
        1,
        "warning must render exactly once in the status bar:\n{status}"
    );
}

#[test]
fn mouse_click_works_with_vim_disabled() {
    // #104／US29：滑鼠不依賴 Vim 開關，關閉時點擊行為相同。
    let mut h = Harness::new(80, 20);
    h.state.set_vim(false);
    h.render();
    let (x, y) = screen_cell(&h, "B", "3");
    left_click(&mut h, x, y);
    assert_eq!(h.state.cursor(), (2, 1));
    assert_eq!(h.state.mode(), Mode::Normal);
}

#[test]
fn mouse_click_lands_correctly_with_tall_rows_and_wrapped_text() {
    // #104：命中 y 累加顯示列高，不假設一邏輯列一顯示行。
    let mut h = Harness::new(80, 20);
    for _ in 0..6 {
        h.press(KeyCode::Char('+'));
    }
    assert_eq!(h.state.row_height(0), 7);
    h.render();
    // 列 0 佔 y=2..=8，列 1 自 y=9 起；座標由畫面列號推導。
    let (x, y) = screen_cell(&h, "B", "2");
    left_click(&mut h, x, y);
    assert_eq!(h.state.cursor(), (1, 1));

    // 折行：W 開啟後長文把列 0 撐成兩行，列 1 自 y=4 起。
    let mut w = Harness::new(80, 20);
    w.stage_cell(0, 0, ModelCell::from_input("hello world long text"));
    w.press(KeyCode::Char('W'));
    w.render();
    let (x, y) = screen_cell(&w, "B", "2");
    left_click(&mut w, x, y);
    assert_eq!(w.state.cursor(), (1, 1));
}

#[test]
fn mouse_click_lands_correctly_in_clipped_last_column() {
    // #104：最後一欄被右邊框裁切時，欄內 x 仍命中該欄；邊框本身忽略。
    let mut h = Harness::new(80, 20);
    h.stage_col_width(0, 75);
    h.render();
    left_click(&mut h, 60, 3);
    assert_eq!(h.state.cursor(), (1, 0));
    left_click(&mut h, 79, 3);
    assert_eq!(h.state.cursor(), (1, 0), "right border must be ignored");
}

// ---- 滑鼠：拖曳選取（#103） ----

#[test]
fn mouse_drag_selects_range_live_and_stays_visual_after_release() {
    // #105／US3：按住拖曳即時更新 Visual 選取，放開後仍留在 Visual，
    // `y` 以該選取為目標；拖曳不影響未存檔狀態、不進復原棧。
    let mut h = Harness::new(80, 20);
    h.render();
    let (ax, ay) = screen_cell(&h, "A", "1");
    left_click(&mut h, ax, ay);
    assert_eq!(h.state.cursor(), (0, 0));
    assert_eq!(h.state.mode(), Mode::Normal);

    // 每次跨格都即時更新：A1→B1→B2→C3。
    let (bx, by) = screen_cell(&h, "B", "1");
    left_drag(&mut h, bx, by);
    assert_eq!(h.state.mode(), Mode::Visual, "first drag enters Visual");
    assert_eq!(h.state.selected_bounds(), (0, 0, 0, 1));
    assert_eq!(
        h.state.selection().anchor,
        Some((0, 0)),
        "press cell anchors"
    );

    let (bx, by) = screen_cell(&h, "B", "2");
    left_drag(&mut h, bx, by);
    h.render();
    assert!(
        h.buffer_text().contains("A1:B2"),
        "drag must update live:\n{}",
        h.buffer_text()
    );

    let (cx, cy) = screen_cell(&h, "C", "3");
    left_drag(&mut h, cx, cy);
    assert_eq!(h.state.selected_bounds(), (0, 0, 2, 2));
    h.render();
    let text = h.buffer_text();
    assert!(text.contains("[V]"), "drag must stay Visual:\n{text}");
    assert!(text.contains("A1:C3"), "status must show range:\n{text}");
    assert!(!h.state.is_dirty(), "drag must not change file content");
    assert_eq!(h.state.undo_depth(), 0, "drag must not record undo");

    // 放開後仍在 Visual，選取不變；`y` 以該選取為目標。
    left_up(&mut h, cx, cy);
    assert_eq!(h.state.mode(), Mode::Visual, "release keeps the range");
    assert_eq!(h.state.selected_bounds(), (0, 0, 2, 2));
    h.press(KeyCode::Char('y'));
    let clip = h.state.clipboard().expect("y must copy the dragged range");
    assert_eq!((clip.rows, clip.cols), (3, 3));
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.undo_depth(), 0, "yank must not record undo");
}

#[test]
fn mouse_drag_reverse_produces_same_normalized_rectangle() {
    // #105／US4：右下往左上拖與左上往右下拖得到同一個矩形；畫面選取與
    // 狀態列範圍一致（選取格黃底、游標格藍底、範圍外無底色）。
    let mut forward = Harness::new(80, 20);
    forward.render();
    let (ax, ay) = screen_cell(&forward, "A", "1");
    let (cx, cy) = screen_cell(&forward, "C", "3");
    let (bx, by) = screen_cell(&forward, "B", "2");
    let (ex, ey) = screen_cell(&forward, "E", "5");
    left_click(&mut forward, ax, ay);
    left_drag(&mut forward, cx, cy);
    left_up(&mut forward, cx, cy);

    let mut reverse = Harness::new(80, 20);
    reverse.render();
    let (rax, ray) = screen_cell(&reverse, "A", "1");
    let (rcx, rcy) = screen_cell(&reverse, "C", "3");
    left_click(&mut reverse, rcx, rcy);
    left_drag(&mut reverse, rax, ray);
    left_up(&mut reverse, rax, ray);

    assert_eq!(reverse.state.mode(), Mode::Visual);
    assert_eq!(reverse.state.cursor(), (0, 0), "drag cell is the cursor");
    assert_eq!(
        reverse.state.selection().anchor,
        Some((2, 2)),
        "press cell is the anchor"
    );
    assert_eq!(reverse.state.selected_bounds(), (0, 0, 2, 2));
    assert_eq!(
        forward.state.selected_bounds(),
        reverse.state.selected_bounds()
    );

    forward.render();
    reverse.render();
    for h in [&forward, &reverse] {
        let text = h.buffer_text();
        assert!(text.contains("A1:C3"), "status must show A1:C3:\n{text}");
        // 畫面選取與狀態列一致：矩形內 B2 是選取底色，矩形外 E5 無底色。
        assert_eq!(
            cell_bg(h, bx, by),
            ratatui::style::Color::Yellow,
            "selected cell must be highlighted"
        );
        assert_ne!(
            cell_bg(h, ex, ey),
            ratatui::style::Color::Yellow,
            "cell outside the range must stay unselected"
        );
    }
}

#[test]
fn mouse_drag_outside_grid_clamps_to_nearest_visible_cell() {
    // #105／US9：拖出 grid 邊界夾到最近合法可見格，不 panic。
    let mut h = Harness::new(80, 20);
    h.render();
    let (bx, by) = screen_cell(&h, "B", "2");
    left_click(&mut h, bx, by);
    // 固定 80×20：14 列資料（最後一列 y=15）、5 欄可見（最後一欄 E），
    // 狀態列 y=17..19 與超界值都夾到 E14。
    left_drag(&mut h, 79, 18);
    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(h.state.selected_bounds(), (1, 1, 13, 4));
    left_drag(&mut h, 65535, 65535);
    assert_eq!(
        h.state.selected_bounds(),
        (1, 1, 13, 4),
        "out-of-range coordinates clamp, not panic"
    );
    left_up(&mut h, 65535, 65535);
    assert_eq!(h.state.mode(), Mode::Visual, "range > 1 cell stays Visual");
    h.render();
    assert!(
        h.buffer_text().contains("B2:E14"),
        "status must show clamped range:\n{}",
        h.buffer_text()
    );

    // 另一側：拖到左上角外夾到 A1。
    let mut up = Harness::new(80, 20);
    up.render();
    let (bx, by) = screen_cell(&up, "B", "2");
    left_click(&mut up, bx, by);
    left_drag(&mut up, 0, 0);
    assert_eq!(up.state.selected_bounds(), (0, 0, 1, 1));
    assert_eq!(up.state.mode(), Mode::Visual);
}

#[test]
fn mouse_drag_back_to_pressed_cell_exits_visual_on_release() {
    // #105：拖出去再拖回按下格，正規化選取只有一格；放開回 Normal，
    // 不留下單格選取。
    let mut h = Harness::new(80, 20);
    h.render();
    let (ax, ay) = screen_cell(&h, "A", "1");
    let (bx, by) = screen_cell(&h, "B", "2");
    left_click(&mut h, ax, ay);
    left_drag(&mut h, bx, by);
    assert_eq!(h.state.mode(), Mode::Visual);
    left_drag(&mut h, ax, ay);
    assert_eq!(h.state.selected_bounds(), (0, 0, 0, 0));

    left_up(&mut h, ax, ay);
    assert_eq!(h.state.mode(), Mode::Normal, "one-cell release collapses");
    assert_eq!(h.state.selection().anchor, None);
    h.render();
    let text = h.buffer_text();
    assert!(text.contains("[N]"), "must be back to Normal:\n{text}");
    assert!(!text.contains("A1:A1"), "no single-cell range:\n{text}");
}

#[test]
fn mouse_click_without_drag_ends_normal_without_selection() {
    // #105／US6：只有按下與放開（同格、沒有 Drag）留在 Normal，選取不存在。
    let mut h = Harness::new(80, 20);
    h.render();
    let (x, y) = screen_cell(&h, "B", "3");
    left_click(&mut h, x, y);
    left_up(&mut h, x, y);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor(), (2, 1));
    assert_eq!(h.state.selection().anchor, None);
    let (t, l, b, r) = h.state.selected_bounds();
    assert_eq!((t, l, b, r), (2, 1, 2, 1));
    h.render();
    let text = h.buffer_text();
    assert!(text.contains("[N]"), "click must stay Normal:\n{text}");
    assert!(!text.contains("B3:B3"), "no single-cell range:\n{text}");
    assert_eq!(h.state.undo_depth(), 0);
}

#[test]
fn mouse_release_on_header_or_border_does_not_collapse_visual() {
    // #104：標頭／邊框／狀態列上的按下與放開都不得改變可觀察狀態；放開
    // 即使屬於被忽略的點擊對，也不能收合鍵盤建立的單格 Visual。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('v'));
    assert_eq!(h.state.mode(), Mode::Visual);
    let anchor = h.state.selection().anchor;
    let bounds = h.state.selected_bounds();
    h.render();

    for (x, y) in [(33, 1), (0, 3), (79, 3), (10, 18)] {
        left_click(&mut h, x, y);
        left_up(&mut h, x, y);
        assert_eq!(h.state.mode(), Mode::Visual, "({x},{y}) must keep Visual");
        assert_eq!(h.state.selection().anchor, anchor, "({x},{y}) anchor");
        assert_eq!(h.state.selected_bounds(), bounds, "({x},{y}) selection");
    }

    // 對照：放開在資料格上仍會收合單格選取。
    let (x, y) = screen_cell(&h, "A", "1");
    left_up(&mut h, x, y);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.selection().anchor, None);
}

#[test]
fn mouse_redrag_in_visual_replaces_selection_anchored_at_new_press() {
    // #105／US8：#104 的按下先收合舊選取，Drag 再以新的按下格為錨點，
    // 所以 Visual 中重新拖一段會換成新選取。
    let mut h = Harness::new(80, 20);
    h.render();
    let (ax, ay) = screen_cell(&h, "A", "1");
    let (bx, by) = screen_cell(&h, "B", "2");
    left_click(&mut h, ax, ay);
    left_drag(&mut h, bx, by);
    left_up(&mut h, bx, by);
    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(h.state.selected_bounds(), (0, 0, 1, 1));

    let (cx, cy) = screen_cell(&h, "C", "3");
    let (dx, dy) = screen_cell(&h, "D", "4");
    left_click(&mut h, cx, cy);
    assert_eq!(
        h.state.mode(),
        Mode::Normal,
        "new press collapses the range"
    );
    assert_eq!(h.state.selection().anchor, None);
    left_drag(&mut h, dx, dy);
    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(
        h.state.selection().anchor,
        Some((2, 2)),
        "new press cell anchors"
    );
    assert_eq!(h.state.selected_bounds(), (2, 2, 3, 3));
    left_up(&mut h, dx, dy);
    assert_eq!(h.state.mode(), Mode::Visual);
    h.render();
    let text = h.buffer_text();
    assert!(text.contains("C3:D4"), "new range:\n{text}");
    assert!(!text.contains("A1:B2"), "old range must be gone:\n{text}");
}

#[test]
fn mouse_drag_does_not_touch_undo_dot_replay_or_dirty() {
    // #105：拖曳與放開不進復原棧、不改 `.` 重播內容、不影響未存檔變更。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "hi");
    h.press(KeyCode::Enter); // 提交 A1 並下移；Repeat 記住這次編輯
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cell_text(0, 0), "hi");
    assert_eq!(h.state.undo_depth(), 1);
    assert!(h.state.is_dirty());

    h.render();
    let (ax, ay) = screen_cell(&h, "A", "1");
    let (cx, cy) = screen_cell(&h, "C", "3");
    left_click(&mut h, ax, ay);
    left_drag(&mut h, cx, cy);
    left_up(&mut h, cx, cy);
    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(h.state.undo_depth(), 1, "drag must not push undo");
    assert!(h.state.is_dirty(), "drag must not change unsaved state");

    // `.` 仍重播剛才的編輯：Esc 離開 Visual 後在拖曳終點 C3 重播。
    h.press(KeyCode::Esc);
    assert_eq!(h.state.mode(), Mode::Normal);
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.cell_text(2, 2), "hi", "dot must replay the edit");
    assert_eq!(h.state.cursor(), (3, 2), "edit's confirm move must apply");
}

#[test]
fn mouse_drag_release_lets_d_cut_the_selected_range() {
    // #105／US5：放開後仍在 Visual，`d` 以拖曳出的範圍為目標。
    let mut h = Harness::new(80, 20);
    h.stage_cell(0, 0, ModelCell::from_input("x"));
    h.render();
    let (ax, ay) = screen_cell(&h, "A", "1");
    let (cx, cy) = screen_cell(&h, "C", "3");
    left_click(&mut h, ax, ay);
    left_drag(&mut h, cx, cy);
    left_up(&mut h, cx, cy);
    assert_eq!(h.state.mode(), Mode::Visual);

    h.press(KeyCode::Char('d'));
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cell_text(0, 0), "", "cut must clear the range");
    assert_eq!(h.state.undo_depth(), 1, "cut is the only undo push");
    let clip = h.state.clipboard().expect("cut must fill clipboard");
    assert_eq!((clip.rows, clip.cols), (3, 3));
}

#[test]
fn mouse_drag_discards_pending_numeric_prefix() {
    // #105：Drag 走既有相對移動路徑，數字前綴照既有規則丟棄、不套用。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('3'));
    assert_eq!(h.state.pending_count(), Some(3));
    h.render();
    let (bx, by) = screen_cell(&h, "B", "2");
    left_drag(&mut h, bx, by);
    assert_eq!(h.state.pending_count(), None, "drag must discard the count");
    assert_eq!(h.state.cursor(), (1, 1), "drag moves one cell, not three");
    assert_eq!(h.state.mode(), Mode::Visual);
}

#[test]
fn mouse_drag_in_insert_keeps_editing() {
    // #105：Insert 的滑鼠語意只有點擊；拖曳／放開不切換模式（ADR-0014）。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "x");
    h.render();
    let (bx, by) = screen_cell(&h, "B", "2");
    left_drag(&mut h, bx, by);
    left_up(&mut h, bx, by);
    assert_eq!(h.state.mode(), Mode::Insert);
    assert_eq!(h.state.cursor(), (0, 0));
    assert_eq!(h.state.selection().anchor, None);
    assert_eq!(editing(&h.state).text(), "x");
    assert!(!h.state.is_dirty(), "drag must not commit");
}

#[test]
fn mouse_drag_works_with_vim_disabled() {
    // #105／US29：關閉 Vim 時拖曳建立相同的選取；沒拖的點擊仍回 Normal。
    let mut h = Harness::new(80, 20);
    h.state.set_vim(false);
    h.render();
    let (ax, ay) = screen_cell(&h, "A", "1");
    let (cx, cy) = screen_cell(&h, "C", "3");
    left_click(&mut h, ax, ay);
    left_drag(&mut h, cx, cy);
    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(h.state.selected_bounds(), (0, 0, 2, 2));
    h.render();
    assert!(h.buffer_text().contains("A1:C3"));
    left_up(&mut h, cx, cy);
    assert_eq!(h.state.mode(), Mode::Visual, "release keeps the range");

    let (bx, by) = screen_cell(&h, "B", "2");
    left_click(&mut h, bx, by);
    left_up(&mut h, bx, by);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.selection().anchor, None);
}

// ---- 換行顯示切換 ----

#[test]
fn wrap_toggle_flips_flag_in_normal_with_status_and_stable_cursor() {
    // #34：Normal 下 `W` 翻轉全域換行旗標，狀態列明示開/關，格游標不動。
    let mut h = Harness::new(80, 20);
    assert!(h.state.vim_enabled(), "vim must default on");
    assert!(!h.state.wrap_enabled(), "wrap must default off");
    h.press(KeyCode::Char('l'));
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.cursor(), (1, 1));

    h.press(KeyCode::Char('W'));
    assert!(h.state.wrap_enabled(), "W must flip wrap on");
    assert_eq!(h.state.cursor(), (1, 1));
    assert_eq!(h.state.mode(), Mode::Normal);
    let msg = h.state.status().unwrap_or_default().to_string();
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
    assert!(!h.state.wrap_enabled(), "second W must flip wrap off");
    assert_eq!(h.state.cursor(), (1, 1));
    let msg2 = h.state.status().unwrap_or_default().to_string();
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
    assert_eq!(h.state.mode(), Mode::Visual);
    let anchor = h.state.selection().anchor;
    assert_eq!(anchor, Some((0, 0)));
    assert_eq!(h.state.cursor(), (1, 1));

    h.press(KeyCode::Char('W'));
    assert!(h.state.wrap_enabled(), "Visual W must flip wrap on");
    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(h.state.selection().anchor, anchor);
    assert_eq!(h.state.cursor(), (1, 1));
    assert_eq!(h.state.selected_bounds(), (0, 0, 1, 1));
    let msg = h.state.status().unwrap_or_default().to_string();
    assert!(msg.contains("開啟"), "status must show wrap open: {msg}");
}

#[test]
fn wrap_toggle_with_numeric_prefix_toggles_once_and_discards() {
    // #34：`2W` 只切換一次並丟棄數字（後續 `j` 走單步）。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('2'));
    assert_eq!(h.state.pending_count(), Some(2));
    h.press(KeyCode::Char('W'));
    assert!(h.state.wrap_enabled(), "2W must toggle once");
    assert_eq!(h.state.pending_count(), None, "2W must discard count");
    h.press(KeyCode::Char('j'));
    assert_eq!(
        h.state.cursor(),
        (1, 0),
        "count must not leak into next motion"
    );
}

#[test]
fn wrap_toggle_ignored_when_vim_off_without_error() {
    // #34：Vim 關閉時 `W` 無反應無報錯；狀態列維持 `set_vim` 自己的訊息。
    let mut h = Harness::new(80, 20);
    h.state.set_vim(false);
    let status_before = h.state.status().map(str::to_string);
    h.press(KeyCode::Char('W'));
    assert!(!h.state.wrap_enabled(), "vim-off W must not flip wrap");
    assert_eq!(h.state.cursor(), (0, 0));
    assert_eq!(
        h.state.status(),
        status_before.as_deref(),
        "vim-off W must not change the status line"
    );
    assert!(!h.state.is_dirty());
    assert_eq!(h.state.undo_depth(), 0);
}

#[test]
fn wrap_toggle_never_touches_undo_or_dirty() {
    // #34：切換不入復原棧且不動未存檔旗標。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('W'));
    h.press(KeyCode::Char('W'));
    assert!(!h.state.wrap_enabled());
    assert!(h.state.undo_depth() == 0, "wrap must not push undo");
    assert!(h.state.redo_depth() == 0, "wrap must not touch redo");
    assert!(!h.state.is_dirty(), "wrap must not set dirty flag");
}

#[test]
fn help_overlay_lists_wrap_toggle_with_vim_marker() {
    // #34：一覽含 `W` 條目並標註需 Vim 開啟。
    let mut h = Harness::new(100, 80);
    h.press(KeyCode::Char('?'));
    assert!(h.state.help_visible());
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

// ---- gg／G／0／$ 跳躍 ----

#[test]
fn gg_goes_to_first_row_keeping_col() {
    let mut h = Harness::new(80, 20);
    h.place_cursor(50, 3);
    h.press(KeyCode::Char('g'));
    // 單 g 只 pend，不跳（原型已驗證做法）。
    assert_eq!(h.state.cursor().0, 50);
    assert_eq!(h.state.pending_key(), Some(PendingKey::G));
    h.press(KeyCode::Char('g'));
    assert_eq!(h.state.cursor(), (0, 3));
    assert_eq!(h.state.cursor_a1(), "D1");
    assert_ne!(h.state.pending_key(), Some(PendingKey::G));
}

#[test]
fn single_g_cleared_by_other_key() {
    let mut h = Harness::new(80, 20);
    h.place_cursor(10, h.state.cursor().1);
    h.press(KeyCode::Char('g'));
    assert_eq!(h.state.pending_key(), Some(PendingKey::G));
    h.press(KeyCode::Char('j'));
    assert_ne!(h.state.pending_key(), Some(PendingKey::G));
    assert_eq!(h.state.cursor().0, 11);
}

#[test]
fn big_g_goes_to_last_used_row_keeping_col() {
    // #114：最後內容在 0-based 列 4,999 → `G` 到第 5,000 列，欄不變。
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 4_999, 2, "x");
    h.place_cursor(0, 2);
    h.press(KeyCode::Char('G'));
    assert_eq!(h.state.cursor(), (4_999, 2));
    assert_eq!(h.state.cursor_a1(), "C5000");
}

#[test]
fn zero_and_dollar_follow_used_range_row_ends() {
    // #114：`$` 到最後使用欄 AB，列不變；`0` 回行首。
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 3, 27, "x");
    h.place_cursor(3, 0);
    h.press(KeyCode::Char('$'));
    assert_eq!(h.state.cursor(), (3, 27));
    assert_eq!(h.state.cursor_a1(), "AB4");
    h.press(KeyCode::Char('0'));
    assert_eq!(h.state.cursor(), (3, 0));
    assert_eq!(h.state.cursor_a1(), "A4");
}

#[test]
fn vim_off_ignores_extended_motions() {
    let mut h = Harness::new(80, 20);
    h.state.set_vim(false);
    h.place_cursor(5, 5);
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
    assert_eq!(h.state.cursor(), (5, 5));
    // 方向鍵仍可用（無 modal 保證）。
    h.press(KeyCode::Right);
    assert_eq!(h.state.cursor(), (5, 6));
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
    assert_eq!(h.state.cursor(), (0, 0));
    // 右下超界夾取：位置型操作（數字前綴方向鍵、半頁）走到位址空間邊界，
    // 再走不超界。找內容的 `$`／`G` 已改以使用範圍為界（#114），不在此列。
    press_digits(&mut h, "9999999");
    h.press(KeyCode::Char('j'));
    press_digits(&mut h, "9999999");
    h.press(KeyCode::Char('l'));
    assert_eq!(h.state.cursor(), (MAX_ROWS - 1, MAX_COLS - 1));
    h.press(KeyCode::Char('l'));
    h.press(KeyCode::Char('j'));
    h.press_with_mods(KeyCode::Char('d'), KeyModifiers::CONTROL);
    assert_eq!(h.state.cursor(), (MAX_ROWS - 1, MAX_COLS - 1));
    // 超界 `0`/`gg` 回界內亦不 panic。
    h.press(KeyCode::Char('0'));
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('g'));
    assert_eq!(h.state.cursor().0, 0);
}

// ---- Excel 全格位址空間（#117） ----

#[test]
fn cursor_and_scroll_clamp_to_the_excel_grid_edge() {
    // #117：絕對移動（點擊等命令路徑）與自由捲動都夾在新的位址空間邊界。
    let mut h = Harness::new(80, 20);
    h.state.move_cursor_to(usize::MAX, usize::MAX);
    assert_eq!(
        h.state.cursor(),
        (MAX_ROWS - 1, MAX_COLS - 1),
        "absolute move must clamp to XFD1048576"
    );

    h.place_cursor(0, 0);
    h.stage_viewport_anchor(0, MAX_COLS - 2);
    h.mouse(MouseEventKind::ScrollRight, 10, 5);
    assert_eq!(h.state.viewport().left, MAX_COLS - 1);
    h.mouse(MouseEventKind::ScrollRight, 10, 5);
    assert_eq!(
        h.state.viewport().left,
        MAX_COLS - 1,
        "horizontal scroll must stop at the last column"
    );

    h.stage_viewport_anchor(MAX_ROWS - 2, 0);
    h.mouse(MouseEventKind::ScrollDown, 10, 5);
    assert_eq!(
        h.state.viewport().top,
        MAX_ROWS - 1,
        "vertical scroll must stop at the last row"
    );
    h.mouse(MouseEventKind::ScrollDown, 10, 5);
    assert_eq!(h.state.viewport().top, MAX_ROWS - 1);
}

#[test]
fn remote_corner_edit_saves_and_reopens_at_xfd1048576() {
    // #117：在最末格用鍵盤編輯，狀態列顯示完整位址，存檔後讀回同一格。
    let mut h = Harness::new(80, 20);
    h.place_cursor(MAX_ROWS - 1, MAX_COLS - 1);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "corner");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.cell_text(MAX_ROWS - 1, MAX_COLS - 1), "corner");
    h.render();
    let text = compact(&h.buffer_text());
    assert!(
        text.contains("XFD1048576"),
        "status must show XFD1048576:\n{text}"
    );

    let path = tmp_xlsx("xfd-edit.xlsx");
    assert!(!type_cmd(&mut h, &format!("w {}", path.display())));
    let back = crate::io::load_workbook(&path).expect("saved workbook must load");
    assert_eq!(
        back.sheets[0].get(MAX_ROWS - 1, MAX_COLS - 1).value,
        crate::model::Value::Text("corner".to_string()),
        "the edited last cell must round-trip through save/open"
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn g_and_dollar_follow_remote_used_content() {
    // #117：使用範圍導覽在遠端內容上仍正確（不是舊上限、也不是位址空間邊界）。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 100_000, 300, "remote");
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('G'));
    assert_eq!(
        h.state.cursor(),
        (100_000, 0),
        "G must target the last used row"
    );
    h.press(KeyCode::Char('$'));
    assert_eq!(
        h.state.cursor(),
        (100_000, 300),
        "$ must target the last used column"
    );
    assert_eq!(h.state.cursor_a1(), "KO100001");
}

#[test]
fn visual_paste_at_xfd1048576_keeps_only_the_corner() {
    // #117：貼上夾取同時看列與欄；在最後一格只有左上角那一格落得進去。
    let mut h = Harness::new(80, 20);
    clipboard_2x2(&mut h);
    h.place_cursor(MAX_ROWS - 1, MAX_COLS - 1);
    h.press(KeyCode::Char('v')); // 1x1 selection at the last cell
    h.press(KeyCode::Char('p'));

    assert_eq!(h.state.cell_text(MAX_ROWS - 1, MAX_COLS - 1), "1");
    assert_eq!(
        h.state.status(),
        Some("已貼上 1 格"),
        "only the corner cell lands"
    );
    assert_eq!(h.state.last_undo_label(), Some("貼上 1 格"));
    assert_eq!(h.state.undo_depth(), 1);
}

#[test]
fn formula_range_spans_the_whole_grid() {
    // #117：grid 內最大範圍有效；#115 的稀疏求值讓它不逐座標展開。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "5");
    h.place_cursor(0, 1);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "=SUM(A1:A1048576)");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.cell_text(0, 1), "5");

    h.place_cursor(0, 2);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "=A1048577");
    h.press(KeyCode::Esc);
    assert_eq!(
        h.state.cell_text(0, 2),
        "#REF!",
        "one row past the grid must stay #REF!"
    );
}

// ---- 使用範圍導覽（#114） ----

#[test]
fn empty_sheet_g_and_dollar_fall_back_to_first_row_and_a() {
    // 空表的使用範圍不存在：`G` 回第 1 列、`$` 回 A 欄，皆不 underflow。
    let mut h = Harness::new(80, 20);
    h.place_cursor(5, 3);
    h.press(KeyCode::Char('G'));
    assert_eq!(
        h.state.cursor(),
        (0, 3),
        "G must fall back to row 1 and keep the column"
    );
    h.press(KeyCode::Char('$'));
    assert_eq!(
        h.state.cursor(),
        (0, 0),
        "$ must fall back to column A and keep the row"
    );
    // `w` 的行末同一個「最後使用欄」邊界，空表回退 A 欄。
    h.press(KeyCode::Char('w'));
    assert_eq!(h.state.cursor(), (0, 0));
}

#[test]
fn formula_cell_counts_as_content_but_view_state_does_not() {
    // 使用範圍只認有值或有公式的格；欄寬、列高不算。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('>'));
    h.press(KeyCode::Char('+'));
    h.press(KeyCode::Char('G'));
    h.press(KeyCode::Char('$'));
    assert_eq!(
        h.state.cursor(),
        (0, 0),
        "column width and row height are not content"
    );

    // 公式格（快取值仍是空）算內容：`G`／`$` 指向它。
    put_cell(&mut h, 6, 4, "=1+1");
    h.press(KeyCode::Char('G'));
    assert_eq!(h.state.cursor().0, 6, "formula-only row is used");
    h.press(KeyCode::Char('$'));
    assert_eq!(h.state.cursor(), (6, 4), "formula-only column is used");
}

#[test]
fn used_range_follows_delete_and_undo_redo() {
    // 刪掉最遠的內容後 `G`／`$` 指向新的最後內容；undo／redo 即時反映。
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 1, 1, "near");
    put_text(&mut h, 10, 5, "far");
    h.place_cursor(10, 5);
    h.press(KeyCode::Char('G'));
    assert_eq!(h.state.cursor(), (10, 5));
    h.press(KeyCode::Char('$'));
    assert_eq!(h.state.cursor(), (10, 5));

    h.press(KeyCode::Char('d')); // 剪下最遠的格。
    assert_eq!(h.state.cell_text(10, 5), "");
    h.press(KeyCode::Char('G'));
    assert_eq!(h.state.cursor().0, 1, "G follows the new last used row");
    h.press(KeyCode::Char('$'));
    assert_eq!(h.state.cursor().1, 1, "$ follows the new last used column");

    h.press(KeyCode::Char('u'));
    h.press(KeyCode::Char('G'));
    assert_eq!(h.state.cursor().0, 10, "undo restores the used range");
    h.press(KeyCode::Char('$'));
    assert_eq!(h.state.cursor().1, 5, "undo restores the last used column");

    h.press_with_mods(KeyCode::Char('r'), KeyModifiers::CONTROL);
    h.press(KeyCode::Char('G'));
    assert_eq!(h.state.cursor().0, 1, "redo shrinks the used range again");
    h.press(KeyCode::Char('$'));
    assert_eq!(h.state.cursor().1, 1, "redo shrinks the last used column");
}

#[test]
fn status_line_does_not_gain_used_range_field() {
    // 狀態列不新增使用範圍顯示：遠端內容存在時格式與只有 A1 內容時相同。
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 10, 3, "x");
    h.render();
    assert_eq!(
        h.status_rows()[0],
        "[N][vim:on] Sheet1!A1 [1/1]",
        "status row must stay byte-identical"
    );
}

fn put_text(h: &mut Harness, row: usize, col: usize, s: &str) {
    use crate::model::{Cell, Value};
    h.stage_cell(
        row,
        col,
        Cell {
            formula: None,
            value: Value::Text(s.to_string()),
        },
    );
}

// ---- 換行顯示與列高 ----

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
    assert!(h.state.wrap_enabled());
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
    h.stage_col_width(2, 5);
    h.stage_col_width(3, 4);
    h.stage_col_width(5, 4);
    h.recalc_for_test();
    assert_eq!(h.state.cell_text(4, 4), "ABCDE12345FGHIJ67890");
    assert_eq!(h.state.cell_text(5, 5), "#DIV/0!");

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
    assert_eq!(h.state.mode(), crate::vim::Mode::Insert);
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
    assert_eq!(h.state.mode(), crate::vim::Mode::Normal);
    assert_eq!(h.state.cell_text(0, 0), "hello world long text0123456789");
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
    assert!(h.state.wrap_enabled());

    h.press(KeyCode::Char('+'));
    h.press(KeyCode::Char('+'));
    assert_eq!(h.state.row_height(0), 3);
    let msg = h.state.status().unwrap_or_default().to_string();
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
    assert_eq!(h.state.row_height(0), 2);
    let msg2 = h.state.status().unwrap_or_default().to_string();
    assert!(
        msg2.contains("列高 2") && msg2.contains("顯示 2"),
        "shorter must show both values, got: {msg2}"
    );
    h.press(KeyCode::Char('+'));
    assert_eq!(h.state.row_height(0), 3);

    // 關閉後恢復存量高度。
    h.press(KeyCode::Char('W'));
    assert!(!h.state.wrap_enabled());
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
    let msg3 = h.state.status().unwrap_or_default().to_string();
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
    assert!(h.state.wrap_enabled());
    h.press(KeyCode::Char('+'));
    let msg = h.state.status().unwrap_or_default().to_string();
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
    assert_eq!(h.state.cursor(), (3, 0));
    h.render();
    let on_tall = h.buffer_text();
    assert!(
        on_tall.contains("hello world") && on_tall.contains("long text"),
        "cursor row must be fully visible (pinned, not clipped):\n{on_tall}"
    );
    assert_eq!(h.state.viewport().top, 3);

    // 下移一列：游標列讓位，高列整列退出畫面。
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.cursor(), (4, 0));
    h.render();
    let below = h.buffer_text();
    assert_eq!(h.state.viewport().top, 4);
    assert!(
        !below.contains("hello world"),
        "tall row above must yield to the cursor row:\n{below}"
    );

    // 上移回來：高列回到置頂且看全。
    h.press(KeyCode::Char('k'));
    assert_eq!(h.state.cursor(), (3, 0));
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
    assert_eq!(h.state.cursor(), (1, 0));
    let text = h.buffer_text();
    assert!(
        text.contains("MARKA2"),
        "cursor row A2 must be visible with wrap on:\n{text}"
    );
    assert_eq!(h.state.viewport().top, 1);
}

#[test]
fn manual_row_height_cursor_row_stays_visible() {
    // 同一根因（#14 手動列高，換行關閉）：高列同樣不得擠掉游標列（#37）。
    let mut h = Harness::new(80, 8);
    put_text(&mut h, 0, 0, "TOP0");
    put_text(&mut h, 1, 0, "MARKA2");
    h.press(KeyCode::Char('+'));
    h.render();
    assert_eq!(h.state.row_height(0), 2);
    h.press(KeyCode::Char('j'));
    h.render();
    let text = h.buffer_text();
    assert!(
        text.contains("MARKA2"),
        "cursor row A2 must be visible with manual row height:\n{text}"
    );
    assert_eq!(h.state.viewport().top, 1);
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
    assert_eq!(h.state.cursor().0, 8);
    assert!(
        h.buffer_text().contains("MARKA9"),
        "absolute jump must keep cursor row visible:\n{}",
        h.buffer_text()
    );

    // `G` 到最後使用列（第 9 列）：游標列可見。
    h.press(KeyCode::Char('G'));
    h.render();
    assert_eq!(h.state.cursor().0, 8);
    assert!(
        h.buffer_text().contains("MARKA9"),
        "G must keep cursor row visible:\n{}",
        h.buffer_text()
    );

    // `gg` 回頂：游標列即高列，整列可見。
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('g'));
    h.render();
    assert_eq!(h.state.cursor().0, 0);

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
    assert_eq!(h.state.row_height(0), 8);
    assert_eq!(h.state.viewport().top, 0);

    // 下移一列：游標列（一般列）完整可見，高列讓位。
    put_text(&mut h, 1, 0, "MARKA2");
    h.press(KeyCode::Char('j'));
    h.render();
    assert_eq!(h.state.viewport().top, 1);
    assert!(
        h.buffer_text().contains("MARKA2"),
        "cursor row must be visible below oversized row:\n{}",
        h.buffer_text()
    );

    // 1 行視窗（終端高 4）退化：不 panic，游標列仍可見。
    h.resize(80, 4);
    h.render();
    assert_eq!(h.state.viewport().lines, 1);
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
    assert!(!h.state.wrap_enabled());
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

// ---- 單字移動（w／b） ----

#[test]
fn w_jumps_to_next_word_start_on_same_row() {
    let mut h = Harness::new(80, 20);
    // 列 0：A1=字、B1=空、C1D1=連段、E1=空、F1=字。
    put_text(&mut h, 0, 0, "a");
    put_text(&mut h, 0, 2, "c");
    put_text(&mut h, 0, 3, "d");
    put_text(&mut h, 0, 5, "f");
    assert_eq!(h.state.cursor(), (0, 0));
    h.press(KeyCode::Char('w'));
    assert_eq!(
        h.state.cursor().1,
        2,
        "w from word start jumps to next word"
    );
    h.press(KeyCode::Char('w'));
    assert_eq!(h.state.cursor().1, 5);
    // 已無下個詞 → 夾到最後使用欄 F（#114）。
    h.press(KeyCode::Char('w'));
    assert_eq!(h.state.cursor().1, 5);
}

#[test]
fn b_jumps_to_prev_word_start_on_same_row() {
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 0, "a");
    put_text(&mut h, 0, 2, "c");
    put_text(&mut h, 0, 3, "d");
    put_text(&mut h, 0, 5, "f");
    h.place_cursor(h.state.cursor().0, 5);
    h.press(KeyCode::Char('b'));
    assert_eq!(h.state.cursor().1, 2);
    h.press(KeyCode::Char('b'));
    assert_eq!(h.state.cursor().1, 0);
    // 已在首詞詞首 → 行首夾取。
    h.press(KeyCode::Char('b'));
    assert_eq!(h.state.cursor().1, 0);
}

#[test]
fn w_b_inside_word_and_on_blank_behave_like_vim() {
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 2, "c");
    put_text(&mut h, 0, 3, "d");
    put_text(&mut h, 0, 4, "e");
    // 在詞中（D1）按 b 回本詞詞首 C1。
    h.place_cursor(h.state.cursor().0, 3);
    h.press(KeyCode::Char('b'));
    assert_eq!(h.state.cursor().1, 2);
    // 在空白（B1）按 w 到下個詞首 C1。
    h.place_cursor(h.state.cursor().0, 1);
    h.press(KeyCode::Char('w'));
    assert_eq!(h.state.cursor().1, 2);
    // 在空白（B1）按 b 到上個詞首 → 無上個詞則行首。
    h.place_cursor(h.state.cursor().0, 1);
    h.press(KeyCode::Char('b'));
    assert_eq!(h.state.cursor().1, 0);
}

#[test]
fn w_b_on_empty_row_clamp_to_last_used_col_and_row_start() {
    // #114：空列的水平邊界跟著使用範圍——`w` 夾到最後使用欄 H，
    // `b` 仍夾到行首 A（行首語義不變）。
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 5, 7, "x");
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('w'));
    assert_eq!(h.state.cursor(), (0, 7), "w clamps to the last used column");
    h.press(KeyCode::Char('b'));
    assert_eq!(h.state.cursor(), (0, 0), "b clamps to the row start");
}

// ---- 半頁捲動與視窗跟隨 ----

#[test]
fn ctrl_d_u_move_half_page_by_visible_lines() {
    let mut h = Harness::new(80, 20);
    h.render();
    let vis = h.state.viewport().lines;
    assert!(vis >= 2, "need at least 2 visible rows, got {vis}");
    let half = (vis / 2).max(1);
    h.press_with_mods(KeyCode::Char('d'), KeyModifiers::CONTROL);
    assert_eq!(h.state.cursor().0, half);
    h.press_with_mods(KeyCode::Char('d'), KeyModifiers::CONTROL);
    assert_eq!(h.state.cursor().0, half * 2);
    h.press_with_mods(KeyCode::Char('u'), KeyModifiers::CONTROL);
    assert_eq!(h.state.cursor().0, half);
    // 頂部夾取不 panic。
    h.press_with_mods(KeyCode::Char('u'), KeyModifiers::CONTROL);
    h.press_with_mods(KeyCode::Char('u'), KeyModifiers::CONTROL);
    assert_eq!(h.state.cursor().0, 0);
}

#[test]
fn viewport_follows_cursor_and_status_shows_address() {
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 200, 0, "END");
    h.render();
    assert_eq!((h.state.viewport().top, h.state.viewport().left), (0, 0));
    // 跳到最後使用列：視窗原點跟著走，狀態列位址一致。
    h.press(KeyCode::Char('G'));
    h.render();
    assert!(h.state.viewport().top > 0, "viewport must follow to bottom");
    assert_eq!(h.state.viewport().top + h.state.viewport().lines, 201);
    let text = h.buffer_text();
    assert!(
        text.contains("A201"),
        "status must show the last used row, got:\n{text}"
    );
    // 回頂：視窗回到原點。
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('g'));
    h.render();
    assert_eq!(h.state.viewport().top, 0);
    let text2 = h.buffer_text();
    assert!(text2.contains("A1"));
}

#[test]
fn resize_adapts_visible_range() {
    let mut h = Harness::new(80, 20);
    h.render();
    let (small_rows, small_cols) = (h.state.viewport().lines, h.state.viewport().cols);
    h.resize(120, 30);
    h.render();
    let (big_rows, big_cols) = (h.state.viewport().lines, h.state.viewport().cols);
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
    h.place_cursor(1, 1);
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
    let mut h = Harness::with_status(80, 20, "config 解析失敗，已用預設啟動");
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

// ---- 插入模式：進入、確認與編輯器生命週期 ----

#[test]
fn i_enters_at_head_a_at_tail() {
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 0, "Hi");
    // `i` 文首。
    h.press(KeyCode::Char('i'));
    assert_eq!(h.state.mode(), Mode::Insert);
    assert_eq!(editing(&h.state).cursor(), 0);
    assert_eq!(editing(&h.state).text(), "Hi");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.mode(), Mode::Normal);
    // `a` 文尾。
    h.press(KeyCode::Char('a'));
    assert_eq!(h.state.mode(), Mode::Insert);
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
    assert_eq!(h.state.mode(), Mode::Insert);
    h.render();
    // 編輯中 W 關也成長為 2 行（存量 1）。
    assert_eq!(h.state.display_height(), Some(2));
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
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.value(0, 0), Value::Text("alpha\nbeta".to_string()));
    assert!(h.state.is_dirty());
    assert!(!h.state.wrap_enabled());
    // 顯示列高不寫回存量。
    assert_eq!(h.state.row_height(0), 1);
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
    assert_eq!(h.state.display_height(), Some(2));
    // 狀態列雙值：`+`→2、`-`→存量 1，顯示列高仍為 2（按鍵路徑，非私有 helper）。
    h.press(KeyCode::Char('+'));
    h.press(KeyCode::Char('-'));
    assert_eq!(h.state.status(), Some("列高 1（顯示 2）"));

    // 存量列高是地板：按 `+` 加高後不壓縮（1→4）。
    for _ in 0..3 {
        h.press(KeyCode::Char('+'));
    }
    h.render();
    assert_eq!(h.state.display_height(), Some(4));
}

#[test]
fn hard_break_row_wraps_without_w_flag_and_does_not_spill() {
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 0, "0123456789ABCDEF\nsecond");
    h.stage_col_width(0, 10);
    assert!(!h.state.wrap_enabled());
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
    assert_eq!(h.state.display_height(), Some(3));
}

#[test]
fn ctrl_j_ignored_in_formula_buffer() {
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "=1+1");
    h.press_with_mods(KeyCode::Char('j'), KeyModifiers::CONTROL);
    assert_eq!(editing(&h.state).text(), "=1+1");
    assert_eq!(h.state.status(), Some("公式不支援格內換行"));
    assert_eq!(h.state.mode(), Mode::Insert);
    // 一般 Enter 仍確認下移。
    h.press(KeyCode::Enter);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor().0, 1);
    assert!(h.state.formula_text(0, 0).is_some());
}

#[test]
fn insert_owns_an_editor_and_every_exit_drops_it() {
    let mut h = Harness::new(80, 20);
    // 非 Insert 模式一律沒有編輯器。
    assert!(h.state.editor().is_none(), "Normal must not own an editor");
    h.press(KeyCode::Char('v'));
    assert_eq!(h.state.mode(), Mode::Visual);
    assert!(h.state.editor().is_none(), "Visual must not own an editor");
    h.press(KeyCode::Esc);
    h.press(KeyCode::Char(':'));
    assert_eq!(h.state.mode(), Mode::CommandLine);
    assert!(
        h.state.editor().is_none(),
        "CommandLine must not own an editor"
    );
    h.press(KeyCode::Esc);
    h.press(KeyCode::Char('/'));
    assert_eq!(h.state.mode(), Mode::Search);
    assert!(h.state.editor().is_none(), "Search must not own an editor");
    h.press(KeyCode::Esc);

    // 每個進入路徑都建立編輯器，每個結束路徑都丟棄。
    h.press(KeyCode::Char('i'));
    assert_eq!(h.state.mode(), Mode::Insert);
    assert!(h.state.editor().is_some(), "Insert must own an editor");
    h.press(KeyCode::Esc); // 確認停留。
    assert_eq!(h.state.mode(), Mode::Normal);
    assert!(h.state.editor().is_none(), "Esc must drop the editor");

    h.press(KeyCode::Char('a'));
    assert!(h.state.editor().is_some());
    h.press(KeyCode::Enter); // 確認下移。
    assert!(h.state.editor().is_none(), "Enter must drop the editor");

    h.press(KeyCode::Char('i'));
    assert!(h.state.editor().is_some());
    h.press(KeyCode::Tab); // 確認右移。
    assert!(h.state.editor().is_none(), "Tab must drop the editor");

    h.press(KeyCode::Char('i'));
    assert!(h.state.editor().is_some());
    h.press_with_mods(KeyCode::Char('c'), KeyModifiers::CONTROL); // 取消。
    assert!(h.state.editor().is_none(), "Ctrl-C must drop the editor");

    // 貼上未確認的 `Esc` 取消整段。
    h.press(KeyCode::Char('i'));
    h.paste("x");
    assert!(h.state.editor().is_some());
    h.press(KeyCode::Esc);
    assert!(h.state.editor().is_none(), "paste Esc must drop the editor");

    // 尾端分隔符結束於 Normal；續段仍在 Insert。
    h.press(KeyCode::Char('i'));
    h.paste("x\n");
    assert_eq!(h.state.mode(), Mode::Normal);
    assert!(h.state.editor().is_none(), "trailing separator ends Normal");
    h.press(KeyCode::Char('i'));
    h.paste("x\ny");
    assert_eq!(h.state.mode(), Mode::Insert);
    assert!(h.state.editor().is_some(), "continued paste stays Insert");
    h.press(KeyCode::Esc);

    // vim 關閉時 Enter 進入 Insert 也建立編輯器。
    let mut off = Harness::new(80, 20);
    off.state.set_vim(false);
    off.press(KeyCode::Enter);
    assert_eq!(off.state.mode(), Mode::Insert);
    assert!(off.state.editor().is_some());
    off.press(KeyCode::Esc);
    assert!(off.state.editor().is_none());
}

// ---- 插入模式：多行、換行鍵與確認移動 ----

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
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(
        h.state.value(0, 0),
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
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor(), (0, 1));
    assert_eq!(
        h.state.value(0, 0),
        crate::model::Value::Text("one\ntwo".to_string())
    );
    // Enter 確認下移，換行保留。
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "x");
    h.press_with_mods(KeyCode::Char('j'), KeyModifiers::CONTROL);
    type_str(&mut h, "y");
    h.press(KeyCode::Enter);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor(), (1, 1));
    assert_eq!(
        h.state.value(0, 1),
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
    assert_eq!(h.state.mode(), Mode::Insert);
}

#[test]
fn shift_enter_confirms_down_not_newline() {
    use crate::model::Value;
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "alpha");
    h.press_with_mods(KeyCode::Enter, KeyModifiers::SHIFT);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.value(0, 0), Value::Text("alpha".to_string()));
    assert_eq!(h.state.cursor(), (1, 0));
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
    let vis = h.state.viewport().lines;
    assert!(vis < 10, "test needs a capped height, vis={vis}");
    assert_eq!(h.state.display_height(), Some(vis));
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
    assert_eq!(h.state.col_width(0), 5);
}

#[test]
fn insert_confirm_lands_value_and_moves_per_key() {
    use crate::model::Value;
    // Enter 確認下移。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "hello");
    h.press(KeyCode::Enter);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor(), (1, 0));
    assert_eq!(h.state.value(0, 0), Value::Text("hello".to_string()));
    assert_eq!(h.state.cell_text(0, 0), "hello");
    // Tab 確認右移。
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "X");
    // 緩衝已有 hello，i 從文首進入故為 Xhello。
    h.press(KeyCode::Tab);
    assert_eq!(h.state.cursor(), (0, 1));
    assert_eq!(h.state.cell_text(0, 0), "Xhello");
    // Esc 確認停留。
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "Z");
    let (r, c) = h.state.cursor();
    h.press(KeyCode::Esc);
    assert_eq!(h.state.cursor(), (r, c));
    assert_eq!(h.state.mode(), Mode::Normal);
}

#[test]
fn four_types_end_to_end_display_and_memory() {
    use crate::model::Value;
    let mut h = Harness::new(80, 20);
    // string。
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "hello");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.value(0, 0), Value::Text("hello".to_string()));
    assert_eq!(h.state.cell_text(0, 0), "hello");
    // number。
    h.place_cursor(1, h.state.cursor().1);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "42");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.value(1, 0), Value::Number(42.0));
    assert_eq!(h.state.cell_text(1, 0), "42");
    // bool。
    h.place_cursor(2, h.state.cursor().1);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "TRUE");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.value(2, 0), Value::Bool(true));
    assert_eq!(h.state.cell_text(2, 0), "TRUE");
    // date。
    h.place_cursor(3, h.state.cursor().1);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "2024-01-02");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.value(3, 0), Value::Date("2024-01-02".to_string()));
    assert_eq!(h.state.cell_text(3, 0), "2024-01-02");
    // 重開仍在：以記憶體態為準（clone 後一致）。
    let wb = h.state.workbook_snapshot();
    assert_eq!(
        wb.sheets[0].get(0, 0).value,
        Value::Text("hello".to_string())
    );
    assert_eq!(wb.sheets[0].get(1, 0).value, Value::Number(42.0));
    // 渲染含四值 + Insert 標。
    h.place_cursor(0, h.state.cursor().1);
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
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor(), (0, 0));
    assert_eq!(h.state.cell_text(0, 0), "orig");
    // 取消不落格：不標未存檔。
    assert!(!h.state.is_dirty(), "cancel must not mark unsaved");
}

#[test]
fn insert_lands_value_and_esc_stays_enter_down_tab_right() {
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "v");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor(), (0, 0));
    // 落格是真變更：未存檔由檔案內容比對得出。
    assert!(h.state.is_dirty(), "edit must mark unsaved");
    assert_eq!(h.state.cell_text(0, 0), "v");
    // Enter 下移。
    h.press(KeyCode::Char('i'));
    h.press(KeyCode::Enter);
    assert_eq!(h.state.cursor(), (1, 0));
    // Tab 右移。
    h.press(KeyCode::Char('i'));
    h.press(KeyCode::Tab);
    assert_eq!(h.state.cursor(), (1, 1));
}

// ---- 公式編輯重算與 harness 增量 ----

#[test]
fn formula_edit_recalcs_and_shows_values_in_harness() {
    // Seam 2 經 harness：公式落格即算、改源格連動（差分種子觸發閉包）。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "1");
    put_cell(&mut h, 0, 1, "=A1+1");
    let n = h.recalc_for_test();
    assert!(n >= 1, "must eval at least B1, got {n}");
    assert_eq!(h.state.cell_text(0, 1), "2");
    // 改 A1=10（`a` 文尾進，緩衝 "1" + "0" = "10"）。
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('a'));
    h.press(KeyCode::Char('0'));
    h.press(KeyCode::Esc);
    assert_eq!(h.state.cell_text(0, 1), "11");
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
        h.stage_cell(i, 5, Cell::from_input(&format!("={}+1", i + 1000)));
    }
    put_cell(&mut h, 0, 0, "1");
    put_cell(&mut h, 1, 0, "=A1+1");
    put_cell(&mut h, 2, 0, "=A2+1");
    let full = h.recalc_for_test();
    assert!(full >= 52, "full must cover all, got {full}");
    // 改 A1=10 經提交接縫：差分只種 A1，重算閉包只有 A2/A3 鏈。
    let inc = edit_commit(&mut h, 0, 0, "10");
    assert_eq!(h.state.cell_text(2, 0), "12");
    assert!(
        inc.evaluated <= 2,
        "incremental must be <=2 (A2/A3), got {} (full {full})",
        inc.evaluated
    );
}

#[test]
fn vim_off_enter_edits_and_esc_confirms_ctrl_c_cancels() {
    let mut h = Harness::new(80, 20);
    h.state.set_vim(false);
    put_text(&mut h, 0, 0, "AB");
    // vim 關閉時 i/a 不進 Insert。
    h.press(KeyCode::Char('i'));
    assert_eq!(h.state.mode(), Mode::Normal);
    h.press(KeyCode::Char('a'));
    assert_eq!(h.state.mode(), Mode::Normal);
    // Enter 文尾進入。
    h.press(KeyCode::Enter);
    assert_eq!(h.state.mode(), Mode::Insert);
    assert_eq!(editing(&h.state).cursor(), 2);
    h.press(KeyCode::Char('Z'));
    h.press(KeyCode::Esc);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cell_text(0, 0), "ABZ");
    // Ctrl-C 取消。
    h.press(KeyCode::Enter);
    type_str(&mut h, "Q");
    h.press_with_mods(KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert_eq!(h.state.cell_text(0, 0), "ABZ");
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

// ---- 檔案與命令輔助 ----

fn type_cmd(h: &mut Harness, s: &str) -> bool {
    // 前導 `:` 進命令列，逐字輸入，`Enter` 執行；回傳是否離開。
    h.press(KeyCode::Char(':'));
    assert_eq!(h.state.mode(), Mode::CommandLine);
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
    h.stage_file_path(path.clone());
    h.state.save().expect("baseline save");
    assert!(!h.state.is_dirty(), "baseline must be clean");
    path
}

/// 以 `io::save_workbook` 產開檔 fixture：兩張表、文字值與公式原文。
fn write_open_fixture(name: &str) -> std::path::PathBuf {
    let mut wb = Workbook::new();
    wb.sheets[0]
        .set(0, 0, ModelCell::from_input("hello"))
        .unwrap();
    wb.sheets[0].set(1, 0, ModelCell::from_input("21")).unwrap();
    wb.sheets[0]
        .set(1, 1, ModelCell::from_input("=A2*2"))
        .unwrap();
    wb.add_sheet("Other").unwrap();
    wb.sheets[1]
        .set(0, 0, ModelCell::from_input("second"))
        .unwrap();
    let mut seed = crate::formula::all_formula_seed(&wb);
    crate::formula::recalc(&mut wb, &mut seed);
    let path = tmp_xlsx(name);
    crate::io::save_workbook(&wb, &path).expect("write open fixture");
    path
}

/// 寫一個 `.csv` fixture 到專屬 temp 目錄：檔名可控（供工作表名斷言）。
fn write_csv_fixture(name: &str, content: impl AsRef<[u8]>) -> std::path::PathBuf {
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
fn cleanup_csv_fixture(path: &std::path::Path) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// 非 xlsx 的開啟訊息（#124）：`已開啟 <路徑>` 加唯讀存檔提示。
fn read_only_status(path: &std::path::Path) -> String {
    format!(
        "已開啟 {}（{}）",
        path.display(),
        crate::format::READ_ONLY_SAVE_HINT
    )
}

/// xlsx zip 內某個 part 的文字（`:w` 型別驗收用）。
fn xlsx_part(path: &std::path::Path, name: &str) -> String {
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

/// sheet1.xml 內某一格的完整 `<c ...>...</c>` 元素。
fn xlsx_cell<'a>(xml: &'a str, reference: &str) -> &'a str {
    let open = format!(r#"<c r="{reference}""#);
    let start = xml
        .find(&open)
        .unwrap_or_else(|| panic!("cell {reference} missing; got: {xml}"));
    let end = xml[start..].find("</c>").expect("cell element closes") + 4;
    &xml[start..start + end]
}

// ---- 多格式開啟（#124） ----

#[test]
fn colon_e_status_assembles_open_notices_in_order() {
    // #124（app seam）：提示只有一組括號、以 `；` 分隔，未載入公式在唯讀
    // 提示之前；xlsx 不加提示。直接呼叫 `opened_status` 是測試私有 helper
    // （CODING_STANDARDS「never promote a private helper for a test」），
    // 這裡改由 `:e` 驅動，只斷言使用者看得到的狀態列。
    use crate::format::READ_ONLY_SAVE_HINT;
    let writable = write_open_fixture("plain.xlsx");
    let mut h = Harness::new(200, 20);

    assert!(!type_cmd(&mut h, &format!("e {}", writable.display())));
    assert_eq!(
        h.state.status(),
        Some(format!("已開啟 {}", writable.display()).as_str())
    );

    let ods = committed_fixture("ods/issues.ods");
    assert!(!type_cmd(&mut h, &format!("e {}", ods.display())));
    assert_eq!(
        h.state.status(),
        Some(
            format!(
                "已開啟 {}（部分公式未載入 1 格；{READ_ONLY_SAVE_HINT}）",
                ods.display()
            )
            .as_str()
        )
    );
    let _ = std::fs::remove_file(&writable);
}

#[test]
fn colon_e_marks_read_only_formats_but_not_xlsx() {
    // #124（app seam）：非 .xlsx 開啟後狀態列帶唯讀存檔提示；.xlsx 沒有。
    let read_only = write_open_fixture("family.xlsm");
    let writable = write_open_fixture("plain.xlsx");
    let mut h = Harness::new(200, 20);

    assert!(!type_cmd(&mut h, &format!("e {}", read_only.display())));
    assert_eq!(
        h.state.status(),
        Some(read_only_status(&read_only).as_str())
    );
    h.render();
    assert!(
        h.status_rows()[0].contains(crate::format::READ_ONLY_SAVE_HINT),
        "status row must show the read-only hint, got: {}",
        h.status_rows()[0]
    );

    assert!(!type_cmd(&mut h, &format!("e {}", writable.display())));
    assert_eq!(
        h.state.status(),
        Some(format!("已開啟 {}", writable.display()).as_str())
    );
    h.render();
    assert!(
        !h.status_rows()[0].contains("唯讀格式"),
        "xlsx must not show the read-only hint, got: {}",
        h.status_rows()[0]
    );
    let _ = std::fs::remove_file(&read_only);
    let _ = std::fs::remove_file(&writable);
}

// ---- xls 讀取（#126） ----

#[test]
fn colon_e_opens_xls_with_values_formulas_and_read_only_notice() {
    // #126（app seam）：`.xls` 開啟後值與公式進模型；狀態列顯示唯讀提示，
    // 公式列顯示 `=A1*2` 原文。
    use crate::model::Value;
    let path = committed_fixture("xls/formulas.xls");
    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));

    assert_eq!(h.state.status(), Some(read_only_status(&path).as_str()));
    assert_eq!(h.state.sheet_count(), 2);
    assert_eq!(h.state.sheet_name(0), Some("Sheet1"));
    assert_eq!(h.state.sheet_name(1), Some("Sheet2"));
    assert_eq!(h.state.value(0, 0), Value::Number(10.0));
    h.place_cursor(1, 0);
    assert_eq!(h.state.formula_text(1, 0), Some("=A1*2".to_string()));
    assert_eq!(h.state.value(1, 0), Value::Number(20.0));
    h.render();
    assert_eq!(
        h.status_rows()[1],
        "=A1*2",
        "the formula line must show the BIFF formula with its = prefix"
    );
    assert!(
        h.status_rows()[0].contains(crate::format::READ_ONLY_SAVE_HINT),
        "status row must show the read-only hint, got: {}",
        h.status_rows()[0]
    );
}

#[test]
fn colon_e_xls_edit_recalcs_dependent_formulas() {
    // #126 驗收：開啟後改 A1，依賴它的 BIFF 公式經提交接縫重算；跨表
    // `Sheet2!A1` 參照也正確。
    use crate::model::Value;
    let path = committed_fixture("xls/formulas.xls");
    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));

    edit_commit(&mut h, 0, 0, "5");
    assert_eq!(h.state.value(0, 0), Value::Number(5.0));
    assert_eq!(h.state.value(1, 0), Value::Number(10.0), "A2 = A1*2");
    assert_eq!(
        h.state.value(2, 0),
        Value::Number(110.0),
        "A3 = 2*Sheet2!A1 must not change"
    );
    assert_eq!(
        h.state.value(3, 0),
        Value::Number(60.0),
        "A4 = A1+Sheet2!A1 must use the edited A1"
    );
    assert_eq!(h.state.formula_text(1, 0), Some("=A1*2".to_string()));
}

/// 把 `formulas.xls` 第一條公式（A2 `A1*2`）的 token 首 byte 換成未定義
/// 的 Ptg（0xFF），calamine 會回 `Unrecognised formula ...` 佔位字串。
fn corrupt_xls_formula_fixture(dst: &std::path::Path) {
    const TOKENS: &[u8] = &[0x44, 0x00, 0x00, 0x00, 0xC0, 0x1E, 0x02, 0x00, 0x05];
    let mut bytes = std::fs::read(committed_fixture("xls/formulas.xls")).expect("read fixture");
    let at = bytes
        .windows(TOKENS.len())
        .position(|window| window == TOKENS)
        .expect("A1*2 token stream must exist in the fixture");
    bytes[at] = 0xFF;
    std::fs::write(dst, bytes).expect("write corrupt formula fixture");
}

#[test]
fn colon_e_xls_unparseable_formula_reports_a_partial_load() {
    // #126 驗收：解析不了的非空公式不進模型、該格退回值，狀態列在唯讀
    // 提示旁顯示「部分公式未載入 1 格」。
    use crate::model::Value;
    let path = tmp_xlsx("unparseable.xls");
    corrupt_xls_formula_fixture(&path);
    let mut h = Harness::new(240, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));

    assert_eq!(
        h.state.status(),
        Some(
            format!(
                "已開啟 {}（部分公式未載入 1 格；{}）",
                path.display(),
                crate::format::READ_ONLY_SAVE_HINT
            )
            .as_str()
        )
    );
    h.place_cursor(1, 0);
    assert_eq!(h.state.formula_text(1, 0), None);
    assert_eq!(h.state.value(1, 0), Value::Number(20.0));
    assert_eq!(h.state.formula_text(2, 0), Some("=2*Sheet2!A1".to_string()));
    let _ = std::fs::remove_file(&path);
}

#[test]
fn colon_w_saves_xls_as_xlsx_and_reopens_identically() {
    // #126 驗收：開 `.xls` 後 `:w out.xlsx` 成功、另存後再開值與可解析公式
    // 一致；`:w out.xls` 被既有存檔守衛拒絕且不建檔。
    let path = committed_fixture("xls/formulas.xls");
    let original = crate::io::load_workbook(&path).expect("fixture must load");
    let out = tmp_xlsx("xls-roundtrip.xlsx");
    let rejected = tmp_xlsx("xls-rejected.xls");
    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));

    assert!(!type_cmd(&mut h, &format!("w {}", rejected.display())));
    assert_eq!(h.state.status(), Some(crate::format::SAVE_TARGET_REASON));
    assert_eq!(h.state.file_path(), Some(path.as_path()));
    assert!(
        !rejected.exists(),
        "a rejected .xls target must not be written"
    );

    assert!(!type_cmd(&mut h, &format!("w {}", out.display())));
    assert_eq!(
        h.state.status(),
        Some(format!("已存檔 {}", out.display()).as_str())
    );
    assert!(!h.state.is_dirty());

    let reopened = crate::io::load_workbook(&out).expect("saved xlsx must reopen");
    assert_eq!(
        reopened, original,
        "values, formulas and sheet order must survive the xls -> xlsx save"
    );
    let _ = std::fs::remove_file(&out);
}

// ---- 開檔失敗分級（#125） ----

#[test]
fn open_failures_are_classified_and_keep_the_document() {
    // #125（app seam）：容器不符、密碼保護與通用損壞各自一級訊息；每一種
    // 失敗都不換目前文件、不動存檔目標與未存檔狀態，狀態列不含讀取器原文。
    let ole_as_xlsx = tmp_xlsx("ole-named.xlsx");
    std::fs::write(&ole_as_xlsx, b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1rest")
        .expect("write OLE fixture");
    let text_as_xlsx = tmp_xlsx("text-named.xlsx");
    std::fs::write(&text_as_xlsx, "this is not an xlsx").expect("write text fixture");
    let unknown = tmp_xlsx("mystery.dat");
    std::fs::write(&unknown, b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1rest")
        .expect("write unknown-extension fixture");
    let password = committed_fixture("errors/password_protected.xlsx");

    let cases = [
        (
            ole_as_xlsx.clone(),
            format!(
                "開啟失敗：{}：內容不是 xlsx（副檔名與內容不符？）",
                ole_as_xlsx.display()
            ),
        ),
        (
            text_as_xlsx.clone(),
            format!("開啟失敗：{}：不是有效的活頁簿", text_as_xlsx.display()),
        ),
        (
            unknown.clone(),
            format!("開啟失敗：{}：不是有效的活頁簿", unknown.display()),
        ),
        (
            password.clone(),
            format!("開啟失敗：{}：檔案有密碼保護，無法開啟", password.display()),
        ),
    ];

    let mut h = Harness::new(120, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "keep me");
    h.press(KeyCode::Esc);
    assert!(h.state.is_dirty(), "setup: the open document must be dirty");
    let before = h.state.workbook_snapshot();
    for (path, want) in cases {
        assert!(!type_cmd(&mut h, &format!("e! {}", path.display())));
        assert_eq!(
            h.state.status(),
            Some(want.as_str()),
            "{} must surface only the classified reason",
            path.display()
        );
        assert_eq!(
            h.state.workbook_snapshot(),
            before,
            "{} must keep the current document",
            path.display()
        );
        assert_eq!(
            h.state.file_path(),
            None,
            "{} must keep the save target",
            path.display()
        );
        assert!(
            h.state.is_dirty(),
            "{} must keep the unsaved state",
            path.display()
        );
    }
    let _ = std::fs::remove_file(&ole_as_xlsx);
    let _ = std::fs::remove_file(&text_as_xlsx);
    let _ = std::fs::remove_file(&unknown);
}

// ---- xlsb 開啟（#127） ----

#[test]
fn colon_e_opens_xlsb_and_saves_the_document_as_xlsx() {
    // #127 app seam：xlsb 開得起來、狀態列帶未載入公式與唯讀提示；
    // `:w out.xlsx` 寫出的內容等於目前活頁簿；`:w out.xlsb` 在寫檔前被拒，
    // 來源檔與存檔目標都不變。
    use crate::model::Value;
    let path = committed_fixture("xlsb/formula_values.xlsb");
    let bytes_before = std::fs::read(&path).expect("read xlsb fixture");
    let mut h = Harness::new(200, 20);

    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));
    let expected = format!(
        "已開啟 {}（部分公式未載入 1 格；{}）",
        path.display(),
        crate::format::READ_ONLY_SAVE_HINT
    );
    assert_eq!(h.state.status(), Some(expected.as_str()));
    assert_eq!(h.state.value(0, 0), Value::Number(3.0));
    assert_eq!(h.state.formula_text(0, 0), Some("=1+2".to_string()));
    h.render();
    assert!(
        h.status_rows()[0].contains(crate::format::READ_ONLY_SAVE_HINT),
        "status row must show the read-only hint, got: {}",
        h.status_rows()[0]
    );

    let rejected = tmp_xlsx("from-xlsb.xlsb");
    assert!(!type_cmd(&mut h, &format!("w {}", rejected.display())));
    assert_eq!(h.state.status(), Some(crate::format::SAVE_TARGET_REASON));
    assert_eq!(
        h.state.file_path(),
        Some(path.as_path()),
        "a rejected save must keep the xlsb save target"
    );
    assert!(!rejected.exists(), "a rejected target must not be written");

    let out = tmp_xlsx("from-xlsb.xlsx");
    assert!(!type_cmd(&mut h, &format!("w {}", out.display())));
    assert_eq!(
        h.state.status(),
        Some(format!("已存檔 {}", out.display()).as_str())
    );
    let Loaded { workbook: back, .. } = crate::io::load_workbook_with_summary(&out)
        .expect("the saved xlsx must reopen through the dispatcher");
    assert_eq!(
        back,
        h.state.workbook_snapshot(),
        "saving as xlsx must keep values and formula text"
    );
    assert_eq!(
        std::fs::read(&path).expect("reread xlsb fixture"),
        bytes_before,
        "opening and saving must never modify the read-only source"
    );
    let _ = std::fs::remove_file(&out);
}

// ---- CSV 唯讀開啟（#95） ----

#[test]
fn colon_e_opens_csv_and_resets_document() {
    // #96（Seam 1）：`:e data.csv` 換成檔案內容；工作表名＝檔名去副檔名；
    // 狀態列 `已開啟 <路徑>`、標題列 basename、游標回 A1、歷史清空、乾淨；
    // 剪貼簿與搜尋字串保留；開檔不只讀不寫。
    let path = write_csv_fixture("data.csv", "name,qty\napple,42\n");
    let bytes_before = std::fs::read(&path).expect("read csv fixture bytes");
    let mut h = Harness::new(200, 20);
    // 非文件狀態：剪貼簿與搜尋字串換文件後必須保留。
    put_text(&mut h, 0, 0, "clip me");
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('y'));
    assert!(h.state.clipboard().is_some(), "setup must fill clipboard");
    put_text(&mut h, 2, 0, "needle");
    h.place_cursor(2, 0);
    h.press(KeyCode::Char('/'));
    type_str(&mut h, "needle");
    h.press(KeyCode::Enter);
    assert_eq!(h.state.search_query(), Some("needle"));
    let baseline = save_baseline(&mut h);
    // 留下可觀察的舊歷史：redo 一筆、游標不在 A1、viewport 非預設。
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "temp");
    h.press(KeyCode::Esc);
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.redo_depth(), 1, "setup must leave one redo entry");
    h.place_cursor(3, 2);
    h.stage_viewport_anchor(2, 1);

    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.file_path(), Some(path.as_path()));
    assert!(!h.state.is_dirty(), ":e must recompute the clean baseline");
    assert_eq!(h.state.undo_depth(), 0);
    assert_eq!(h.state.redo_depth(), 0);
    assert_eq!(h.state.cursor(), (0, 0), "cursor must return to A1");
    assert_eq!(h.state.active_sheet(), 0);
    assert_eq!(h.state.sheet_name(0), Some("data"));
    let viewport = h.state.viewport();
    assert_eq!((viewport.top, viewport.left), (0, 0), "viewport must reset");
    assert_eq!(
        h.state.value(0, 0),
        crate::model::Value::Text("name".to_string())
    );
    assert_eq!(
        h.state.value(1, 1),
        crate::model::Value::Number(42.0),
        "a numeric field must be a number under field classification"
    );
    let opened_status = read_only_status(&path);
    assert_eq!(h.state.status(), Some(opened_status.as_str()));
    assert_eq!(
        std::fs::read(&path).expect("read csv after open"),
        bytes_before,
        ":e must not write to disk"
    );
    assert!(h.state.clipboard().is_some(), "clipboard must survive open");
    assert_eq!(
        h.state.search_query(),
        Some("needle"),
        "search query must survive open"
    );
    // 標題列顯示 basename、狀態列沒有未存檔標記。
    h.render();
    let title = "excel-rs — data.csv";
    assert!(
        compact(&h.buffer_text()).contains(&compact(title)),
        "title must show the opened file name:\n{}",
        h.buffer_text()
    );
    let status_row = &h.status_rows()[0];
    assert!(
        status_row.contains(&opened_status),
        "status must report the opened path, got: {status_row}"
    );
    assert!(
        !status_row.contains("[+]"),
        "clean document must not show [+]: {status_row}"
    );
    cleanup_csv_fixture(&path);
    let _ = std::fs::remove_file(&baseline);
}

#[test]
fn colon_e_opens_empty_single_row_and_uppercase_csv() {
    // #96（Seam 1）：空檔案與只有一列的 CSV 也能開啟；`.CSV` 大寫等價。
    use crate::model::Value;
    let empty = write_csv_fixture("empty.csv", "");
    let single = write_csv_fixture("single.csv", "only");
    let upper = write_csv_fixture("UPPER.CSV", "a,b");
    let mut h = Harness::new(120, 20);

    assert!(!type_cmd(&mut h, &format!("e {}", empty.display())));
    assert_eq!(h.state.sheet_name(0), Some("empty"));
    assert_eq!(h.state.cell(0, 0), crate::model::Cell::default());
    assert!(!h.state.is_dirty());
    assert_eq!(h.state.status(), Some(read_only_status(&empty).as_str()));

    assert!(!type_cmd(&mut h, &format!("e {}", single.display())));
    assert_eq!(h.state.value(0, 0), Value::Text("only".to_string()));

    assert!(!type_cmd(&mut h, &format!("e {}", upper.display())));
    assert_eq!(h.state.sheet_name(0), Some("UPPER"));
    assert_eq!(h.state.value(0, 0), Value::Text("a".to_string()));
    assert_eq!(h.state.value(0, 1), Value::Text("b".to_string()));
    cleanup_csv_fixture(&empty);
    cleanup_csv_fixture(&single);
    cleanup_csv_fixture(&upper);
}

#[test]
fn colon_e_csv_truncated_rows_report_excel_grid_limit() {
    // #117：第 1,048,577 列才截斷；狀態列顯示新上限，第 1,048,577 列不進
    // 活頁簿。空列以 `\n` 串接，不逐列 format!（省記憶體也省時間）。
    use crate::model::Value;
    let mut content = "\n".repeat(MAX_ROWS - 1);
    content.push_str("last\noverflow\n");
    let path = write_csv_fixture("rows.csv", &content);
    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));
    let expected = format!(
        "已開啟 {}（僅載入前 1048576 列；{}）",
        path.display(),
        crate::format::READ_ONLY_SAVE_HINT
    );
    assert_eq!(h.state.status(), Some(expected.as_str()));
    assert!(
        !h.state.status().unwrap().contains("[+]"),
        "truncation status must not look like an unsaved marker"
    );
    assert_eq!(
        h.state.value(MAX_ROWS - 1, 0),
        Value::Text("last".to_string()),
        "the 1,048,576th row must be loaded"
    );
    assert_eq!(
        h.state.value(MAX_ROWS, 0),
        Value::Empty,
        "the 1,048,577th row must not be loaded"
    );
    h.render();
    assert!(
        h.status_rows()[0].contains("僅載入前 1048576 列"),
        "status row must show the row limit, got: {}",
        h.status_rows()[0]
    );
    cleanup_csv_fixture(&path);
}

#[test]
fn colon_e_csv_truncated_columns_report_excel_grid_limit() {
    // #117：第 16,385 欄只載入前 16,384 欄；狀態列明示欄截斷，第 16,385 欄
    // 不進活頁簿，超出上限的內容仍被吃掉、下一列位置正確。
    use crate::model::Value;
    let wide: Vec<String> = (0..=MAX_COLS).map(|c| format!("c{c}")).collect();
    let content = format!("{}\nafter\n", wide.join(","));
    let path = write_csv_fixture("wide.csv", &content);
    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));
    let expected = format!(
        "已開啟 {}（僅載入前 16384 欄；{}）",
        path.display(),
        crate::format::READ_ONLY_SAVE_HINT
    );
    assert_eq!(h.state.status(), Some(expected.as_str()));
    assert!(!h.state.status().unwrap().contains("[+]"));
    assert_eq!(
        h.state.value(0, MAX_COLS - 1),
        Value::Text(format!("c{}", MAX_COLS - 1))
    );
    assert_eq!(
        h.state.value(0, MAX_COLS),
        Value::Empty,
        "the 16,385th column must not be loaded"
    );
    assert_eq!(h.state.value(1, 0), Value::Text("after".to_string()));
    h.render();
    assert!(
        h.status_rows()[0].contains("僅載入前 16384 欄"),
        "status row must show the column limit, got: {}",
        h.status_rows()[0]
    );
    cleanup_csv_fixture(&path);
}

#[test]
fn colon_e_csv_truncated_rows_and_columns_report_both_limits() {
    // #117：列與欄同時超過上限時訊息同時列出兩者。
    use crate::model::Value;
    let wide: Vec<String> = (0..=MAX_COLS).map(|c| format!("c{c}")).collect();
    let mut content = format!("{}\n", wide.join(","));
    content.push_str(&"\n".repeat(MAX_ROWS - 2));
    content.push_str("last\noverflow\n");
    let path = write_csv_fixture("both.csv", &content);
    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));
    let expected = format!(
        "已開啟 {}（僅載入前 1048576 列、16384 欄；{}）",
        path.display(),
        crate::format::READ_ONLY_SAVE_HINT
    );
    assert_eq!(h.state.status(), Some(expected.as_str()));
    assert_eq!(
        h.state.value(0, MAX_COLS - 1),
        Value::Text(format!("c{}", MAX_COLS - 1))
    );
    assert_eq!(h.state.value(0, MAX_COLS), Value::Empty);
    assert_eq!(
        h.state.value(MAX_ROWS - 1, 0),
        Value::Text("last".to_string())
    );
    assert_eq!(
        h.state.value(MAX_ROWS, 0),
        Value::Empty,
        "the 1,048,577th row must not be loaded"
    );
    h.render();
    assert!(
        h.status_rows()[0].contains("僅載入前 1048576 列、16384 欄"),
        "status row must show both limits, got: {}",
        h.status_rows()[0]
    );
    cleanup_csv_fixture(&path);
}

#[test]
fn colon_e_csv_exact_limits_keep_status_unchanged() {
    // #117：剛好 1,048,576 列／16,384 欄不算截斷，狀態列與 #96 相同。
    let mut rows = "\n".repeat(MAX_ROWS - 1);
    rows.push_str("last\n");
    let row_path = write_csv_fixture("exact-rows.csv", &rows);
    let wide: Vec<String> = (0..MAX_COLS).map(|c| format!("c{c}")).collect();
    let col_path = write_csv_fixture("exact-cols.csv", wide.join(","));
    let mut h = Harness::new(200, 20);

    assert!(!type_cmd(&mut h, &format!("e {}", row_path.display())));
    assert_eq!(
        h.state.status(),
        Some(read_only_status(&row_path).as_str()),
        "exactly 1,048,576 rows must not be reported as truncated"
    );
    assert_eq!(
        h.state.value(MAX_ROWS - 1, 0),
        crate::model::Value::Text("last".to_string())
    );

    assert!(!type_cmd(&mut h, &format!("e {}", col_path.display())));
    assert_eq!(
        h.state.status(),
        Some(read_only_status(&col_path).as_str()),
        "exactly 16,384 columns must not be reported as truncated"
    );
    cleanup_csv_fixture(&row_path);
    cleanup_csv_fixture(&col_path);
}

#[test]
fn colon_w_saves_csv_open_workbook_with_sanitized_sheet_name() {
    // #96（Seam 1）：工作表名淨化與截斷後，存成 xlsx 不因表名失敗。
    let long_stem = "工作表".repeat(11);
    let csv = write_csv_fixture(&format!("{long_stem}.csv"), "x\n");
    let dir = csv.parent().expect("fixture has a dir").to_path_buf();
    let out = dir.join("out.xlsx");
    let expected_name = format!("{}工", "工作表".repeat(10));
    let mut h = Harness::new(120, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", csv.display())));
    assert_eq!(h.state.sheet_name(0), Some(expected_name.as_str()));
    assert!(!type_cmd(&mut h, &format!("w {}", out.display())));
    assert_eq!(
        h.state.status(),
        Some(format!("已存檔 {}", out.display()).as_str())
    );
    let back = crate::io::load_workbook(&out).expect("saved xlsx must load");
    assert_eq!(
        back.sheets[0].name, expected_name,
        "sanitized sheet name must survive xlsx save"
    );
    cleanup_csv_fixture(&csv);
}

#[test]
fn colon_e_bang_forces_csv_open_when_dirty() {
    // #96（Seam 1）：`:e` 在未存檔時仍擋下並保留文件；`:e!` 可強制換成 CSV。
    let path = write_csv_fixture("force.csv", "v\n1\n");
    let mut h = Harness::new(120, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "draft");
    h.press(KeyCode::Esc);
    assert!(h.state.is_dirty());
    let before = h.state.workbook_snapshot();

    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));
    assert!(
        h.state
            .status()
            .is_some_and(|status| status.contains("未存檔變更")),
        "dirty guard must fire, got: {:?}",
        h.state.status()
    );
    assert_eq!(h.state.workbook_snapshot(), before);
    assert_eq!(h.state.file_path(), None);
    assert!(h.state.is_dirty());

    assert!(!type_cmd(&mut h, &format!("e! {}", path.display())));
    assert_eq!(h.state.file_path(), Some(path.as_path()));
    assert!(!h.state.is_dirty());
    assert_eq!(h.state.cursor(), (0, 0));
    assert_eq!(h.state.undo_depth(), 0);
    assert_eq!(h.state.redo_depth(), 0);
    assert_eq!(h.state.status(), Some(read_only_status(&path).as_str()));
    cleanup_csv_fixture(&path);
}

#[test]
fn colon_e_reports_non_utf8_csv_and_keeps_document() {
    // #98（Seam 1）：非 UTF-8 的 `.csv` 只給一級訊息，byte offset 不上狀態列；
    // 目前文件、存檔目標與未存檔狀態都不變。
    let path = write_csv_fixture("bad-encoding.csv", b"ok,\xff\n");
    let target = tmp_xlsx("before-non-utf8.xlsx");
    let mut h = Harness::new(120, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "keep");
    h.press(KeyCode::Esc);
    h.stage_file_path(target.clone());
    let before = h.state.workbook_snapshot();
    assert!(h.state.is_dirty(), "setup must leave unsaved changes");

    assert!(!type_cmd(&mut h, &format!("e! {}", path.display())));
    assert_eq!(h.state.mode(), Mode::Normal);
    let want = format!(
        "開啟失敗：{}：不是 UTF-8 文字（僅支援 UTF-8 CSV）",
        path.display()
    );
    assert_eq!(h.state.status(), Some(want.as_str()));
    assert!(
        !h.state.status().unwrap_or_default().contains("byte"),
        "byte offset must stay out of the status bar"
    );
    assert_eq!(
        h.state.workbook_snapshot(),
        before,
        "failed open must keep the current document"
    );
    assert_eq!(
        h.state.file_path(),
        Some(target.as_path()),
        "failed open must keep the save target"
    );
    assert!(
        h.state.is_dirty(),
        "failed open must keep the unsaved state"
    );
    cleanup_csv_fixture(&path);
}

#[test]
fn colon_e_reports_binary_csv_and_keeps_document() {
    // #98（Seam 1）：檔首是 ZIP／OLE magic 的 `.csv` 顯示「內容不是 CSV」；
    // 目前文件、存檔目標與未存檔狀態都不變。
    let zip = write_csv_fixture("zip-disguised.csv", b"PK\x03\x04rest");
    let ole = write_csv_fixture("ole-disguised.csv", b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1rest");
    let target = tmp_xlsx("before-binary.xlsx");
    let mut h = Harness::new(120, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "keep");
    h.press(KeyCode::Esc);
    h.stage_file_path(target.clone());
    let before = h.state.workbook_snapshot();
    assert!(h.state.is_dirty(), "setup must leave unsaved changes");

    for path in [&zip, &ole] {
        assert!(!type_cmd(&mut h, &format!("e! {}", path.display())));
        assert_eq!(h.state.mode(), Mode::Normal);
        let want = format!(
            "開啟失敗：{}：內容不是 CSV（副檔名與內容不符？）",
            path.display()
        );
        assert_eq!(h.state.status(), Some(want.as_str()));
        assert_eq!(
            h.state.workbook_snapshot(),
            before,
            "failed open must keep the current document"
        );
        assert_eq!(
            h.state.file_path(),
            Some(target.as_path()),
            "failed open must keep the save target"
        );
        assert!(
            h.state.is_dirty(),
            "failed open must keep the unsaved state"
        );
    }
    cleanup_csv_fixture(&zip);
    cleanup_csv_fixture(&ole);
}

#[test]
fn colon_w_failed_write_keeps_save_target() {
    // #96：`:w <路徑>` 只有寫出成功才更新存檔目標（ADR-0020）；失敗時
    // 目標與未存檔狀態都不動。
    let previous = save_baseline(&mut Harness::new(80, 20));
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "draft");
    h.press(KeyCode::Esc);
    assert!(h.state.is_dirty());
    h.stage_file_path(previous.clone());
    let missing = previous
        .parent()
        .expect("baseline has a dir")
        .join("no-such-dir")
        .join("x.xlsx");
    assert!(!type_cmd(&mut h, &format!("w {}", missing.display())));
    assert!(
        h.state
            .status()
            .is_some_and(|status| status.contains("寫入失敗")),
        "failed write must surface, got: {:?}",
        h.state.status()
    );
    assert_eq!(
        h.state.file_path(),
        Some(previous.as_path()),
        "failed write must not move the save target"
    );
    assert!(h.state.is_dirty(), "failed write must stay dirty");
    let _ = std::fs::remove_file(&previous);
}

// ---- 存檔邊界（#124） ----

#[test]
fn colon_w_refuses_non_xlsx_targets_and_saves_xlsx_as_new_target() {
    // #124（Seam 1）：存檔目標只認 .xlsx。`:w`／`:wq` 對非 .xlsx 目標在寫檔
    // 前拒絕，活頁簿與存檔目標不變；`:w out.xlsx` 另存成功。
    use crate::model::Value;
    let csv = write_csv_fixture("data.csv", "a,b\n1,2\n");
    let bytes_before = std::fs::read(&csv).expect("read csv fixture");
    let dir = csv.parent().expect("fixture has a dir").to_path_buf();
    let out_xlsx = dir.join("out.xlsx");
    let msg = crate::format::SAVE_TARGET_REASON;

    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", csv.display())));
    assert_eq!(h.state.file_path(), Some(csv.as_path()));

    // 無參數 `:w`：目標是 CSV → 不寫檔。
    assert!(!type_cmd(&mut h, "w"));
    assert_eq!(h.state.status(), Some(msg));
    assert_eq!(
        h.state.file_path(),
        Some(csv.as_path()),
        "rejected save must keep the CSV save target"
    );
    assert_eq!(
        std::fs::read(&csv).expect("read csv after rejected save"),
        bytes_before,
        "rejected save must not write the CSV file"
    );
    assert!(!h.state.is_dirty());

    // 任何文件 `:w <非 xlsx>`：拒絕，且不得先換存檔目標才失敗。
    for target in [
        dir.join("out.csv"),
        dir.join("out.xls"),
        dir.join("out.txt"),
        dir.join("no-extension"),
    ] {
        assert!(
            !type_cmd(&mut h, &format!("w {}", target.display())),
            "{}",
            target.display()
        );
        assert_eq!(h.state.status(), Some(msg), "{}", target.display());
        assert_eq!(
            h.state.file_path(),
            Some(csv.as_path()),
            "rejected save-as must not move the save target: {}",
            target.display()
        );
        assert!(
            !target.exists(),
            "rejected save-as must not create a file: {}",
            target.display()
        );
    }

    // `:wq <非 xlsx>` 同樣拒絕，不離開。
    let out_csv = dir.join("out.csv");
    assert!(!type_cmd(&mut h, &format!("wq {}", out_csv.display())));
    assert_eq!(h.state.status(), Some(msg));
    assert_eq!(h.state.file_path(), Some(csv.as_path()));
    assert!(!out_csv.exists());
    // 無參數 `:wq` 在 CSV 文件上也不寫檔、不離開。
    assert!(!type_cmd(&mut h, "wq"));
    assert_eq!(h.state.status(), Some(msg));
    assert_eq!(h.state.file_path(), Some(csv.as_path()));

    // `:w <x>.xlsx`：寫出成功才更新存檔目標與未存檔基準。
    assert!(!type_cmd(&mut h, &format!("w {}", out_xlsx.display())));
    assert_eq!(
        h.state.status(),
        Some(format!("已存檔 {}", out_xlsx.display()).as_str())
    );
    assert_eq!(h.state.file_path(), Some(out_xlsx.as_path()));
    assert!(!h.state.is_dirty());
    let back = crate::io::load_workbook(&out_xlsx).expect("saved xlsx must load");
    assert_eq!(back.sheets[0].name, "data");
    assert_eq!(back.sheets[0].get(0, 0).value, Value::Text("a".to_string()));
    assert_eq!(back.sheets[0].get(1, 1).value, Value::Number(2.0));
    // 存檔後 `:w` 走新目標，不再被守衛擋。
    assert!(!type_cmd(&mut h, "w"));
    assert_eq!(
        h.state.status(),
        Some(format!("已存檔 {}", out_xlsx.display()).as_str())
    );

    // 存檔目標不是 xlsx 的文件，`:w <非 xlsx>` 同樣被拒且目標不變。
    let mut fresh = Harness::new(80, 20);
    let previous = dir.join("previous.xlsx");
    fresh.stage_file_path(previous.clone());
    fresh.press(KeyCode::Char('i'));
    type_str(&mut fresh, "draft");
    fresh.press(KeyCode::Esc);
    assert!(fresh.state.is_dirty());
    for target in [&out_csv, &dir.join("draft.xls")] {
        assert!(!type_cmd(&mut fresh, &format!("w {}", target.display())));
        assert_eq!(fresh.state.status(), Some(msg));
        assert_eq!(
            fresh.state.file_path(),
            Some(previous.as_path()),
            "rejected save-as must not move a non-CSV target either"
        );
        assert!(fresh.state.is_dirty(), "rejected save must stay dirty");
    }
    cleanup_csv_fixture(&csv);
}

#[test]
fn colon_new_rejects_non_xlsx_target_and_keeps_document() {
    // #124（Seam 1）：只有 .xlsx 能當新檔的存檔目標；文件、存檔目標不變，
    // `:new!` 也不能繞過。
    let existing_csv = write_csv_fixture("taken.csv", "a\n");
    let dir = existing_csv
        .parent()
        .expect("fixture has a dir")
        .to_path_buf();
    let new_xlsx = dir.join("new.xlsx");
    let mut h = Harness::new(120, 20);
    put_cell(&mut h, 0, 0, "keep");
    let before = h.state.workbook_snapshot();

    for target in [
        dir.join("new.csv"),
        dir.join("data.xls"),
        dir.join("data.txt"),
        dir.join("data"),
    ] {
        let msg = format!(
            "{}：{}",
            crate::format::SAVE_TARGET_REASON,
            target.display()
        );
        assert!(
            !type_cmd(&mut h, &format!("new {}", target.display())),
            "{}",
            target.display()
        );
        assert_eq!(h.state.status(), Some(msg.as_str()), "{}", target.display());
        assert_eq!(
            h.state.workbook_snapshot(),
            before,
            "document must not change: {}",
            target.display()
        );
        assert_eq!(
            h.state.file_path(),
            None,
            "save target must not change: {}",
            target.display()
        );
        assert!(
            !target.exists(),
            "rejected :new must not write a file: {}",
            target.display()
        );

        // `:new!` 不能繞過存檔目標守衛。
        assert!(!type_cmd(&mut h, &format!("new! {}", target.display())));
        assert_eq!(h.state.status(), Some(msg.as_str()));
        assert_eq!(h.state.workbook_snapshot(), before);
    }

    // 已存在的非 xlsx 也給存檔目標訊息，不先報「檔案已存在」。
    let msg_existing = format!(
        "{}：{}",
        crate::format::SAVE_TARGET_REASON,
        existing_csv.display()
    );
    assert!(!type_cmd(
        &mut h,
        &format!("new {}", existing_csv.display())
    ));
    assert_eq!(h.state.status(), Some(msg_existing.as_str()));
    assert_eq!(h.state.workbook_snapshot(), before);

    // `.xlsx` 新檔不受影響。
    assert!(!type_cmd(&mut h, &format!("new {}", new_xlsx.display())));
    assert_eq!(h.state.file_path(), Some(new_xlsx.as_path()));
    assert_eq!(
        h.state.status(),
        Some(format!("新檔：{}", new_xlsx.display()).as_str())
    );
    assert!(!new_xlsx.exists(), ":new must not write the file");
    cleanup_csv_fixture(&existing_csv);
}

#[test]
fn colon_w_writes_a_non_formula_error_cell_as_the_documented_text() {
    // #129／US14 已接受的限制（ADR-0028 Consequences）：rust_xlsxwriter 沒有
    // 公開的錯誤格 API，非公式的 `Value::Error` 另存時寫成顯示文字；公式
    // 錯誤仍以 `t="e"` 往返。這裡釘住現況，未来改變必須是刻意的決策。
    use crate::model::{CellError, Value};
    let path = committed_fixture("xls/types.xls");
    let out = tmp_xlsx("non-formula-error.xlsx");
    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));
    assert_eq!(
        h.state.value(3, 1),
        Value::Error(CellError::Div0),
        "the fixture's B4 must be a non-formula error cell"
    );
    assert!(!type_cmd(&mut h, &format!("w {}", out.display())));

    let Loaded { workbook: back, .. } = crate::io::load_workbook_with_summary(&out)
        .expect("the saved xlsx must reopen through the dispatcher");
    assert_eq!(
        back.sheets[0].get(3, 1).value,
        Value::Text("#DIV/0!".to_string()),
        "a non-formula error must be written as its display text"
    );
    assert_eq!(
        back.sheets[0].get(3, 1).formula,
        None,
        "the written cell must stay a plain text cell, not a formula"
    );
    let xml = xlsx_part(&out, "xl/worksheets/sheet1.xml");
    let cell = xlsx_cell(&xml, "B4");
    assert!(
        cell.contains("t=\"s\"") && !cell.contains("<f>") && !cell.contains("t=\"e\""),
        "the documented form is a shared-string cell, got: {cell}"
    );
    let _ = std::fs::remove_file(&out);
}

// ---- 說明文字（#129） ----

#[test]
fn colon_help_says_only_xlsx_can_be_saved() {
    // #129（Seam 2）：`:help` 是一行狀態列，開頭先列出全部 11 個副檔名，再
    // 接共用的存檔規則；100 欄的狀態列前段就看得到兩者（完整命令清單在
    // `state.status()` 斷言）。
    const EXTENSIONS: [&str; 11] = [
        "xlsx", "xlsm", "xltx", "xltm", "xlam", "xls", "xlt", "xla", "xlsb", "ods", "csv",
    ];
    const LIST: &str = "xlsx/xlsm/xltx/xltm/xlam/xls/xlt/xla/xlsb/ods/csv";
    let message_prefix = format!("{LIST}；{}", crate::format::SAVE_TARGET_REASON);
    let status_prefix = format!("[N][vim:on] Sheet1!A1 [1/1]  {message_prefix}");
    assert!(
        crate::text::display_width(&status_prefix) <= 100,
        "the format list and save rule must fit a 100-column status line, got width {}",
        crate::text::display_width(&status_prefix)
    );

    let mut h = Harness::new(100, 30);
    assert!(!type_cmd(&mut h, "help"));
    let msg = h.state.status().unwrap_or_default().to_string();
    assert!(
        msg.starts_with(&message_prefix),
        ":help must start with the extension list and the save rule, got: {msg}"
    );
    for extension in EXTENSIONS {
        assert!(
            msg.contains(extension),
            ":help must list the {extension} extension, got: {msg}"
        );
    }
    assert!(
        msg.contains(crate::format::SAVE_TARGET_REASON),
        ":help must carry the shared save-target reason, got: {msg}"
    );
    assert!(!msg.contains('\n'), ":help must stay a single status line");
    assert!(
        !msg.contains("不可寫回"),
        ":help must drop the CSV-only note, got: {msg}"
    );
    h.render();
    let rendered = &h.status_rows()[0];
    for extension in EXTENSIONS {
        assert!(
            rendered.contains(extension),
            ":help must render the {extension} extension in 100 columns, got: {rendered}"
        );
    }
    assert!(
        rendered.contains(crate::format::SAVE_TARGET_REASON),
        ":help must render the save-target rule in 100 columns, got: {rendered}"
    );
}

// ---- CSV 欄位分類（#121） ----

#[test]
fn colon_e_csv_types_by_value_and_quoted_newline_render() {
    // #121（ADR-0026）：欄位分類值優先，拼法不阻擋型別；`=` 不會變公式格；
    // 前導零仍是文字；引號內 CRLF 正規化成 LF 並在 grid 上顯示為多行。
    use crate::model::Value;
    let path = write_csv_fixture(
        "types.csv",
        "6.00,00123,1.50,true,=SUM(A1:A3),2024-01-02,TRUE,42\n\
         note,\"line1\r\nline2\"\n",
    );
    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));
    assert_eq!(h.state.value(0, 0), Value::Number(6.0));
    assert_eq!(
        h.state.cell_text(0, 0),
        "6",
        "6.00 must render as 6, not its original spelling"
    );
    assert_eq!(h.state.value(0, 1), Value::Text("00123".to_string()));
    assert_eq!(h.state.value(0, 2), Value::Number(1.5));
    assert_eq!(h.state.value(0, 3), Value::Bool(true));
    assert_eq!(
        h.state.cell_text(0, 3),
        "TRUE",
        "a CSV `true` field must render as TRUE"
    );
    assert_eq!(h.state.value(0, 4), Value::Text("=SUM(A1:A3)".to_string()));
    assert_eq!(
        h.state.formula_text(0, 4),
        None,
        "CSV must never produce a formula cell"
    );
    assert_eq!(h.state.value(0, 5), Value::Date("2024-01-02".to_string()));
    assert_eq!(h.state.value(0, 6), Value::Bool(true));
    assert_eq!(h.state.value(0, 7), Value::Number(42.0));
    assert_eq!(h.state.value(1, 1), Value::Text("line1\nline2".to_string()));

    // A1 is a real number now: an inserted formula over it computes 12.
    h.place_cursor(2, 1);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "=A1*2");
    h.press(KeyCode::Enter);
    assert_eq!(h.state.value(2, 1), Value::Number(12.0));
    assert_eq!(h.state.cell_text(2, 1), "12");

    h.render();
    let text = h.buffer_text();
    let line1 = text
        .lines()
        .position(|line| line.contains("line1"))
        .expect("grid must show the first quoted line");
    let line2 = text
        .lines()
        .position(|line| line.contains("line2"))
        .expect("grid must show the second quoted line");
    assert_ne!(line1, line2, "in-cell LF must render as multiple lines");
    cleanup_csv_fixture(&path);
}

#[test]
fn colon_e_csv_w_saves_classified_types_as_xlsx_cells() {
    // #121 驗收：`:w out.xlsx` 之後 6.00 是數值格、00123 是字串格（zip 檢查）。
    let csv = write_csv_fixture("save-types.csv", "6.00,00123\n");
    let out = csv.parent().expect("fixture has a dir").join("out.xlsx");
    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", csv.display())));
    assert!(!type_cmd(&mut h, &format!("w {}", out.display())));
    assert_eq!(
        h.state.status(),
        Some(format!("已存檔 {}", out.display()).as_str())
    );

    let xml = xlsx_part(&out, "xl/worksheets/sheet1.xml");
    let a1 = xlsx_cell(&xml, "A1");
    assert!(
        a1.contains("<v>6</v>") && !a1.contains("t=\"s\""),
        "6.00 must be written as a numeric cell; got: {a1}"
    );
    let b1 = xlsx_cell(&xml, "B1");
    assert!(
        b1.contains("t=\"s\""),
        "00123 must be written as a string cell; got: {b1}"
    );
    let shared = xlsx_part(&out, "xl/sharedStrings.xml");
    assert!(
        shared.contains("00123"),
        "the string cell must keep the leading zero; got: {shared}"
    );
    cleanup_csv_fixture(&csv);
}

// ---- :e 開啟既有活頁簿與標題列（#90） ----

#[test]
fn colon_e_opens_existing_xlsx_and_resets_document() {
    // #91：`:e <路徑>` 換成檔案內容，游標回 A1、歷史清空、乾淨、只讀。
    // 檔名含空格（路徑原樣使用，不切分）。
    let path = write_open_fixture("open with space.xlsx");
    let expected = crate::io::load_workbook(&path).expect("fixture must load");
    let bytes_before = std::fs::read(&path).expect("read fixture bytes");
    let mut h = Harness::new(80, 20);
    // 先留下可觀察的舊狀態：redo 一筆、游標不在 A1。
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "old");
    h.press(KeyCode::Esc);
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.undo_depth(), 0);
    assert_eq!(h.state.redo_depth(), 1, "setup must leave one redo entry");
    assert!(!h.state.is_dirty(), "undo back to baseline must be clean");
    h.place_cursor(3, 2);

    let arg = format!("e {}", path.display());
    assert!(!type_cmd(&mut h, &arg));
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(
        h.state.workbook_snapshot(),
        expected,
        ":e must replace the workbook with the file content"
    );
    assert_eq!(h.state.file_path(), Some(path.as_path()));
    assert!(!h.state.is_dirty(), ":e must recompute the clean baseline");
    assert_eq!(h.state.cursor(), (0, 0), "cursor must return to A1");
    assert_eq!(h.state.active_sheet(), 0, "must activate the first sheet");
    assert_eq!(h.state.undo_depth(), 0);
    assert_eq!(h.state.redo_depth(), 0);
    let opened_status = format!("已開啟 {}", path.display());
    assert_eq!(
        h.state.status(),
        Some(opened_status.as_str()),
        "status must report the opened path"
    );
    // 值與公式原文（檔案內容）逐項可見。
    assert_eq!(
        h.state.value(0, 0),
        crate::model::Value::Text("hello".to_string())
    );
    assert_eq!(
        h.state.formula_text(1, 1),
        Some("=A2*2".to_string()),
        "formula text must survive the round trip"
    );
    assert_eq!(h.state.sheet_name(1), Some("Other"));
    // 開檔只讀不寫：檔案位元組不變。
    assert_eq!(
        std::fs::read(&path).expect("read fixture after open"),
        bytes_before,
        ":e must not write to disk"
    );
    // 畫面：標題列顯示檔名 basename，狀態列沒有未存檔標記。
    h.render();
    let status_row = &h.status_rows()[0];
    assert!(
        !status_row.contains("[+]"),
        "clean document must not show [+]:\n{status_row}"
    );
    let basename = path
        .file_name()
        .expect("fixture has a basename")
        .to_string_lossy()
        .into_owned();
    let title = format!("excel-rs — {basename}");
    assert!(
        compact(&h.buffer_text()).contains(&compact(&title)),
        "title must show the opened file name:\n{}",
        h.buffer_text()
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn colon_e_guards_dirty_and_bang_forces_keeping_non_document_state() {
    // #91：髒時 `:e` 擋下不動文件；`:e!` 換檔、變乾淨，且剪貼簿／搜尋／
    // vim／自動換行等非文件狀態保留。舊編輯階段狀態（repeat）不重播。
    let path = write_open_fixture("force.xlsx");
    let expected = crate::io::load_workbook(&path).expect("fixture must load");
    let mut h = Harness::new(200, 20);
    // 剪貼簿與搜尋字串：換文件後必須保留。
    put_text(&mut h, 5, 0, "clip me");
    h.place_cursor(5, 0);
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('y'));
    assert!(h.state.clipboard().is_some(), "setup must fill clipboard");
    type_cmd(&mut h, "sheetnew Sheet2");
    put_text(&mut h, 4, 0, "draft");
    h.press(KeyCode::Char('/'));
    type_str(&mut h, "draft");
    h.press(KeyCode::Enter);
    assert_eq!(h.state.search_query(), Some("draft"));
    assert_eq!(h.state.cursor(), (4, 0), "setup search must hit the cell");
    // 自動換行開關保留。
    h.press(KeyCode::Char('W'));
    assert!(h.state.wrap_enabled(), "setup must enable wrap");
    // 髒文件：歷史、非 A1 游標、viewport 錨點都在。
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "draft");
    h.press(KeyCode::Esc);
    assert!(h.state.is_dirty());
    assert!(h.state.undo_depth() > 0);
    h.place_cursor(2, 1);
    h.stage_viewport_anchor(3, 2);
    assert!(!type_cmd(&mut h, "set vim off"));
    assert!(!h.state.vim_enabled());
    let before = h.state.workbook_snapshot();
    let sheet_before = h.state.active_sheet();

    // 髒且無 `!`：擋下並顯示守衛訊息，文件與存檔目標不變。
    let arg = format!("e {}", path.display());
    assert!(!type_cmd(&mut h, &arg));
    let status = h.state.status().unwrap_or_default();
    assert!(
        status.contains("未存檔變更，先 :w 存檔或 :e! 強制開啟"),
        "dirty guard message must match the ticket, got: {status}"
    );
    assert_eq!(h.state.workbook_snapshot(), before);
    assert!(h.state.is_dirty());
    assert_eq!(h.state.active_sheet(), sheet_before);
    assert_eq!(h.state.cursor(), (2, 1));
    assert_eq!(
        h.state.file_path(),
        None,
        "guard must not touch save target"
    );

    // `:e!` 強制換檔。
    assert!(!type_cmd(&mut h, &format!("e! {}", path.display())));
    assert_eq!(h.state.workbook_snapshot(), expected);
    assert_eq!(h.state.file_path(), Some(path.as_path()));
    assert!(
        !h.state.is_dirty(),
        "forced open must recompute the clean baseline"
    );
    assert_eq!(h.state.cursor(), (0, 0));
    assert_eq!(h.state.active_sheet(), 0);
    assert_eq!(h.state.undo_depth(), 0);
    assert_eq!(h.state.redo_depth(), 0);
    let viewport = h.state.viewport();
    assert_eq!((viewport.top, viewport.left), (0, 0), "viewport resets");
    assert!(h.state.clipboard().is_some(), "clipboard survives open");
    assert_eq!(
        h.state.search_query(),
        Some("draft"),
        "search survives open"
    );
    assert!(h.state.wrap_enabled(), "wrap toggle survives open");
    assert!(!h.state.vim_enabled(), "vim toggle survives open");
    h.render();
    let status_row = &h.status_rows()[0];
    assert!(
        status_row.contains(&format!("已開啟 {}", path.display())),
        "status must report the opened path, got: {status_row}"
    );
    assert!(
        !status_row.contains("[+]"),
        "clean document has no [+]: {status_row}"
    );
    // 舊編輯不可經 `.` 重播到新文件（repeat 已由換文件清空）。
    h.press(KeyCode::Char('.'));
    assert_eq!(
        h.state.workbook_snapshot(),
        expected,
        "repeat register must be cleared by open"
    );
    assert!(!h.state.is_dirty());
    let _ = std::fs::remove_file(&path);
}

#[test]
fn colon_e_reports_primary_errors_and_keeps_document() {
    // #91：四類開檔錯誤都是一級訊息，且不動文件、存檔目標與髒狀態。
    let missing = tmp_xlsx("missing.xlsx");
    let _ = std::fs::remove_file(&missing);
    assert!(!missing.exists(), "setup: missing path must not exist");
    let corrupt = tmp_xlsx("corrupt.xlsx");
    std::fs::write(&corrupt, "this is not an xlsx").expect("write corrupt fixture");
    let dir = std::env::temp_dir();
    let dir_slash = format!("{}/", dir.display());

    let mut h = Harness::new(120, 20);
    let before = h.state.workbook_snapshot();
    let cases = [
        (
            format!("e {}", missing.display()),
            format!("檔案不存在：{}", missing.display()),
        ),
        (
            format!("e {}", dir.display()),
            format!("開啟失敗：{}：是目錄", dir.display()),
        ),
        ("e /".to_string(), "無效的檔名：/".to_string()),
        ("e ..".to_string(), "無效的檔名：..".to_string()),
        (format!("e {dir_slash}"), format!("無效的檔名：{dir_slash}")),
        (
            format!("e {}", corrupt.display()),
            format!("開啟失敗：{}：不是有效的活頁簿", corrupt.display()),
        ),
    ];
    for (cmd, want) in cases {
        assert!(!type_cmd(&mut h, &cmd), "{cmd} must not quit");
        assert_eq!(h.state.mode(), Mode::Normal);
        assert_eq!(
            h.state.status(),
            Some(want.as_str()),
            "primary message for {cmd} must not leak backend detail"
        );
        assert_eq!(
            h.state.workbook_snapshot(),
            before,
            "{cmd} must keep the current document"
        );
        assert_eq!(h.state.file_path(), None, "{cmd} must keep save target");
        assert!(!h.state.is_dirty(), "{cmd} must keep unsaved state");
    }
    // `:e` 不帶路徑＝用法錯誤，同樣不動文件。
    assert!(!type_cmd(&mut h, "e"));
    assert_eq!(h.state.status(), Some("用法：:e <路徑>"));
    assert_eq!(h.state.workbook_snapshot(), before);
    assert_eq!(h.state.file_path(), None);
    let _ = std::fs::remove_file(&corrupt);
}

#[cfg(unix)]
#[test]
fn colon_e_rejects_non_regular_files() {
    // #90 review：FIFO／裝置檔存在但不是普通檔，不能交給讀取器；
    // 一級訊息「不是檔案」，目前文件、存檔目標與髒狀態都不動。
    let device = std::path::Path::new("/dev/null");
    assert!(device.exists(), "fixture /dev/null must exist");
    assert!(!device.is_file(), "fixture /dev/null must not be a file");
    let mut h = Harness::new(120, 20);
    let before = h.state.workbook_snapshot();
    assert!(!type_cmd(&mut h, "e /dev/null"));
    assert_eq!(h.state.status(), Some("開啟失敗：/dev/null：不是檔案"));
    assert_eq!(h.state.workbook_snapshot(), before);
    assert_eq!(h.state.file_path(), None);
    assert!(!h.state.is_dirty());
}

#[test]
fn title_shows_file_basename_or_unnamed() {
    // #91：標題列 `excel-rs — <檔名 basename>`；沒有存檔目標顯示「未命名」。
    let mut h = Harness::new(120, 20);
    h.render();
    let text = h.buffer_text();
    let flat = compact(&text);
    assert!(
        flat.contains("excel-rs—未命名"),
        "untitled document must say 未命名:\n{text}"
    );
    // 有存檔目標：basename 而非完整路徑。
    let path = write_open_fixture("title-demo.xlsx");
    let basename = path
        .file_name()
        .expect("fixture has a basename")
        .to_string_lossy()
        .into_owned();
    h.stage_file_path(path.clone());
    h.render();
    let text = h.buffer_text();
    let flat = compact(&text);
    assert!(
        flat.contains(&compact(&format!("excel-rs — {basename}"))),
        "title must show the basename:\n{text}"
    );
    assert!(
        !flat.contains(&compact(&format!("excel-rs — {}", path.display()))),
        "title must not show the full path:\n{text}"
    );
    assert!(
        !flat.contains("未命名"),
        "titled document is not 未命名:\n{text}"
    );
    let _ = std::fs::remove_file(&path);
}

// ---- :new 建立新文件（#90） ----

#[test]
fn colon_new_replaces_clean_document_with_untitled_blank_workbook() {
    // #92：`:new` 把目前文件換成空白新簿（一張 Sheet1、沒有存檔目標、
    // 標題「未命名」）；不寫也不刪磁碟檔案。
    let path = write_open_fixture("new-before.xlsx");
    let bytes_before = std::fs::read(&path).expect("read fixture bytes");
    let mut h = Harness::new(120, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));
    assert_eq!(h.state.file_path(), Some(path.as_path()));
    h.place_cursor(2, 1);

    assert!(!type_cmd(&mut h, "new"));
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(
        h.state.workbook_snapshot(),
        Workbook::new(),
        ":new must replace the workbook with a blank one"
    );
    assert_eq!(h.state.sheet_count(), 1);
    assert_eq!(h.state.sheet_name(0), Some("Sheet1"));
    assert_eq!(h.state.file_path(), None, ":new must drop the save target");
    assert!(!h.state.is_dirty());
    assert_eq!(h.state.cursor(), (0, 0), "cursor must return to A1");
    assert_eq!(h.state.status(), Some("新檔：未命名"));
    assert_eq!(
        std::fs::read(&path).expect("fixture after new"),
        bytes_before,
        ":new must not touch the disk"
    );
    h.render();
    let text = h.buffer_text();
    let flat = compact(&text);
    assert!(
        flat.contains("excel-rs—未命名"),
        "title must be 未命名 after :new:\n{text}"
    );
    let status_row = &h.status_rows()[0];
    assert!(
        status_row.contains("新檔：未命名"),
        "status must report the untitled new document, got: {status_row}"
    );
    assert!(
        !status_row.contains("[+]"),
        "fresh new document has no [+]: {status_row}"
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn colon_new_with_path_sets_save_target_and_writes_only_on_w() {
    // #92：`:new <路徑>` 只設存檔目標、不在磁碟建立檔案；第一次 `:w`
    // 才落盤。不 `:w` 就 `:q` 不留檔；路徑取整段 rest，可含空格。
    let path = tmp_xlsx("new draft.xlsx");
    let _ = std::fs::remove_file(&path);
    assert!(!path.exists(), "setup: target must not exist");
    assert!(
        path.to_string_lossy().contains(' '),
        "setup: path must contain a space"
    );
    let mut h = Harness::new(120, 20);
    assert!(!type_cmd(&mut h, &format!("new {}", path.display())));
    assert_eq!(h.state.file_path(), Some(path.as_path()));
    assert!(
        !path.exists(),
        ":new must not create the save target on disk"
    );
    assert_eq!(h.state.workbook_snapshot(), Workbook::new());
    assert!(!h.state.is_dirty());
    let want = format!("新檔：{}", path.display());
    assert_eq!(h.state.status(), Some(want.as_str()));
    let basename = path
        .file_name()
        .expect("target has a basename")
        .to_string_lossy()
        .into_owned();
    h.render();
    let text = h.buffer_text();
    assert!(
        compact(&text).contains(&compact(&format!("excel-rs — {basename}"))),
        "title must show the new file name:\n{text}"
    );
    let status_row = &h.status_rows()[0];
    assert!(
        status_row.contains(&want),
        "status must report the new save target, got: {status_row}"
    );

    // 第一次 `:w` 才落盤，寫入的是空白簿。
    assert!(!type_cmd(&mut h, "w"));
    assert!(path.exists(), ":w must write the new document");
    assert_eq!(
        crate::io::load_workbook(&path).expect("load saved new document"),
        Workbook::new()
    );
    let saved = format!("已存檔 {}", path.display());
    assert_eq!(h.state.status(), Some(saved.as_str()));
    let _ = std::fs::remove_file(&path);

    // 不 `:w` 就 `:q`：離開且磁碟不留檔。
    let unwritten = tmp_xlsx("new-quit-without-write.xlsx");
    let _ = std::fs::remove_file(&unwritten);
    let mut q = Harness::new(120, 20);
    assert!(!type_cmd(&mut q, &format!("new {}", unwritten.display())));
    assert!(
        type_cmd(&mut q, "q"),
        ":q on a clean new document must quit"
    );
    assert!(
        !unwritten.exists(),
        ":q without :w must not leave a file behind"
    );
}

#[test]
fn colon_new_with_bare_filename_targets_cwd_without_creating_file() {
    // #92：裸檔名的空父目錄視為 cwd；路徑原樣使用，不寫磁碟。
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let name = format!("excel-rs-new-{nanos}.xlsx");
    let relative = PathBuf::from(&name);
    assert!(!relative.exists(), "setup: relative target must not exist");
    let mut h = Harness::new(120, 20);
    assert!(!type_cmd(&mut h, &format!("new {name}")));
    assert_eq!(h.state.file_path(), Some(relative.as_path()));
    assert!(
        !relative.exists(),
        ":new with a bare filename must not create the file"
    );
    let want = format!("新檔：{name}");
    assert_eq!(h.state.status(), Some(want.as_str()));
    h.render();
    let text = h.buffer_text();
    assert!(
        compact(&text).contains(&compact(&format!("excel-rs — {name}"))),
        "title must show the relative file name:\n{text}"
    );
}

#[test]
fn colon_new_reports_primary_errors_and_keeps_document() {
    // #90 review：無效檔名（`/`、`..`、結尾分隔符）、目標已存在或父目錄
    // 不存在 → 一級訊息，文件、存檔目標與未存檔狀態都不動。
    let fixture = write_open_fixture("new-errors.xlsx");
    let expected = crate::io::load_workbook(&fixture).expect("fixture must load");
    let mut h = Harness::new(120, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", fixture.display())));
    assert_eq!(h.state.workbook_snapshot(), expected);
    h.place_cursor(3, 2);
    let before = h.state.workbook_snapshot();
    let existing = tmp_xlsx("new-existing-target.xlsx");
    std::fs::write(&existing, b"placeholder").expect("write existing fixture");
    let existing_dir = tmp_xlsx("new-existing-dir.xlsx");
    std::fs::create_dir_all(&existing_dir).expect("create existing directory fixture");
    let missing_dir = std::env::temp_dir().join(format!(
        "excel-rs-new-{}-missing",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let missing_target = missing_dir.join("book.xlsx");
    let missing_dir_slash = format!("{}/", missing_dir.display());
    assert!(!missing_dir.exists(), "setup: parent must be missing");
    let cases = [
        ("new /".to_string(), "無效的檔名：/".to_string()),
        ("new ..".to_string(), "無效的檔名：..".to_string()),
        (
            format!("new {missing_dir_slash}"),
            format!("無效的檔名：{missing_dir_slash}"),
        ),
        (
            format!("new {}", existing.display()),
            format!("檔案已存在：{}（用 :e 開啟）", existing.display()),
        ),
        // 既有目錄（沒有結尾分隔符、檔名帶 .xlsx）仍走「檔案已存在」，
        // 不是「無效檔名」。
        (
            format!("new {}", existing_dir.display()),
            format!("檔案已存在：{}（用 :e 開啟）", existing_dir.display()),
        ),
        (
            format!("new {}", missing_target.display()),
            format!("目錄不存在：{}", missing_dir.display()),
        ),
    ];
    for (cmd, want) in cases {
        assert!(!type_cmd(&mut h, &cmd), "{cmd} must not quit");
        assert_eq!(h.state.mode(), Mode::Normal);
        assert_eq!(
            h.state.status(),
            Some(want.as_str()),
            "primary message for {cmd}"
        );
        assert_eq!(
            h.state.workbook_snapshot(),
            before,
            "{cmd} must keep the current document"
        );
        assert_eq!(
            h.state.file_path(),
            Some(fixture.as_path()),
            "{cmd} must keep the save target"
        );
        assert!(!h.state.is_dirty(), "{cmd} must keep unsaved state");
        assert_eq!(h.state.cursor(), (3, 2), "{cmd} must keep the cursor");
        assert_eq!(h.state.undo_depth(), 0, "{cmd} must not record history");
    }
    assert!(
        !missing_dir.exists(),
        ":new must not create the missing parent directory"
    );
    assert_eq!(
        std::fs::read(&existing).expect("existing target bytes"),
        b"placeholder",
        ":new must not overwrite an existing target"
    );
    let _ = std::fs::remove_file(&existing);
    let _ = std::fs::remove_dir_all(&existing_dir);
    let _ = std::fs::remove_file(&fixture);
}

#[test]
fn colon_new_guards_dirty_and_bang_replaces_keeping_session_state() {
    // #92：髒且無 `!` 擋下、文件不動；`:new!` 強制換成空白未命名簿，
    // 清 undo／redo、回 A1，保留剪貼簿與搜尋字串。
    let mut h = Harness::new(200, 20);
    // 剪貼簿與搜尋字串：換文件後必須保留。
    put_text(&mut h, 5, 0, "clip me");
    h.place_cursor(5, 0);
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('y'));
    assert!(h.state.clipboard().is_some(), "setup must fill clipboard");
    type_cmd(&mut h, "sheetnew Sheet2");
    put_text(&mut h, 4, 0, "draft");
    h.press(KeyCode::Char('/'));
    type_str(&mut h, "draft");
    h.press(KeyCode::Enter);
    assert_eq!(h.state.search_query(), Some("draft"));
    assert_eq!(h.state.cursor(), (4, 0), "setup search must hit the cell");
    h.press(KeyCode::Char('W'));
    assert!(h.state.wrap_enabled(), "setup must enable wrap");

    // 兩次提交後存檔，再 undo 一步：undo／redo 都非 0，且未存檔。
    edit_commit(&mut h, 0, 0, "one");
    edit_commit(&mut h, 0, 1, "two");
    save_baseline(&mut h);
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.undo_depth(), 2);
    assert_eq!(h.state.redo_depth(), 1);
    assert!(h.state.is_dirty());
    assert!(!type_cmd(&mut h, "set vim off"));
    assert!(!h.state.vim_enabled());
    h.place_cursor(2, 1);
    h.stage_viewport_anchor(3, 2);
    let before = h.state.workbook_snapshot();
    let sheet_before = h.state.active_sheet();
    let path_before = h.state.file_path().map(|p| p.to_path_buf());

    // 髒且無 `!`：擋下並顯示守衛訊息，文件與存檔目標不變。
    assert!(!type_cmd(&mut h, "new"));
    assert_eq!(
        h.state.status(),
        Some("未存檔變更，先 :w 存檔或 :new! 強制")
    );
    assert_eq!(h.state.workbook_snapshot(), before);
    assert!(h.state.is_dirty());
    assert_eq!(h.state.active_sheet(), sheet_before);
    assert_eq!(h.state.cursor(), (2, 1));
    assert_eq!(h.state.file_path(), path_before.as_deref());
    assert_eq!(h.state.undo_depth(), 2);
    assert_eq!(h.state.redo_depth(), 1);

    // `:new!` 強制換檔。
    assert!(!type_cmd(&mut h, "new!"));
    assert_eq!(h.state.workbook_snapshot(), Workbook::new());
    assert_eq!(h.state.sheet_count(), 1);
    assert_eq!(h.state.sheet_name(0), Some("Sheet1"));
    assert_eq!(h.state.file_path(), None);
    assert!(!h.state.is_dirty(), "forced new must be clean");
    assert_eq!(h.state.cursor(), (0, 0), "cursor must return to A1");
    assert_eq!(h.state.active_sheet(), 0, "must activate the first sheet");
    assert_eq!(h.state.undo_depth(), 0);
    assert_eq!(h.state.redo_depth(), 0);
    let viewport = h.state.viewport();
    assert_eq!((viewport.top, viewport.left), (0, 0), "viewport resets");
    assert!(h.state.clipboard().is_some(), "clipboard survives :new!");
    assert_eq!(
        h.state.search_query(),
        Some("draft"),
        "search survives :new!"
    );
    assert!(h.state.wrap_enabled(), "wrap toggle survives :new!");
    assert!(!h.state.vim_enabled(), "vim toggle survives :new!");
    h.render();
    let status_row = &h.status_rows()[0];
    assert!(
        status_row.contains("新檔：未命名"),
        "status must report the new document, got: {status_row}"
    );
    assert!(
        !status_row.contains("[+]"),
        "forced new document has no [+]: {status_row}"
    );
    let text = h.buffer_text();
    assert!(
        compact(&text).contains("excel-rs—未命名"),
        "title must be 未命名 after :new!:\n{text}"
    );

    // `:new! <路徑>` 一樣強制換檔並設存檔目標，但不寫磁碟。
    assert!(!type_cmd(&mut h, "set vim on"));
    edit_commit(&mut h, 0, 0, "dirty again");
    assert!(h.state.is_dirty());
    let target = tmp_xlsx("forced-new-target.xlsx");
    let _ = std::fs::remove_file(&target);
    assert!(!type_cmd(&mut h, &format!("new! {}", target.display())));
    assert_eq!(h.state.file_path(), Some(target.as_path()));
    let want = format!("新檔：{}", target.display());
    assert_eq!(h.state.status(), Some(want.as_str()));
    assert!(!h.state.is_dirty());
    assert!(
        !target.exists(),
        ":new! with a path must not write the file"
    );
    let _ = std::fs::remove_file(&target);
}

#[test]
fn colon_new_appears_in_help_and_overlay() {
    // #92：`:help` 字串與 `?` 一覽的命令區都列出 `:new`。
    let mut h = Harness::new(120, 90);
    assert!(!type_cmd(&mut h, "help"));
    let msg = h.state.status().unwrap_or_default().to_string();
    assert!(msg.contains(":new"), ":help must mention :new, got: {msg}");
    h.press(KeyCode::Char('?'));
    assert!(h.state.help_visible());
    h.render();
    let text = h.buffer_text();
    let flat = compact(&text);
    for want in [":new [路徑]", "建立新檔", ":new!"] {
        assert!(
            flat.contains(&compact(want)),
            "help overlay must list {want}:\n{text}"
        );
    }
}

/// 在指定格以 Insert 緩衝輸入並確認，回傳該次提交統計。
///
/// 走使用者路徑：游標鋪排 → `i` 載入目標格 → Home + Delete 清空既有可編輯
/// 文字 → 貼上輸入 → 確認。回傳 `confirm_edit` 的 [`Commit`]，統計語義不變。
fn edit_commit(h: &mut Harness, row: usize, col: usize, text: &str) -> Commit {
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

// ---- :set vim／mouse ----

#[test]
fn colon_set_vim_switches_with_status_and_rejects_bad_arg() {
    let mut h = Harness::new(80, 20);
    assert!(h.state.vim_enabled());
    assert!(!type_cmd(&mut h, "set vim off"));
    assert!(!h.state.vim_enabled());
    assert_eq!(h.state.mode(), Mode::Normal);
    assert!(h.state.status().is_some_and(|s| s.contains('關')));
    // 關閉後 `:` 仍可進（重開逃生口）。
    assert!(!type_cmd(&mut h, "set vim on"));
    assert!(h.state.vim_enabled());
    // 壞參數：報錯不切。
    assert!(!type_cmd(&mut h, "set vim foo"));
    assert!(h.state.status().is_some_and(|s| s.contains("用法")));
    assert!(h.state.vim_enabled());
    // 未知命令：報錯回 Normal。
    assert!(!type_cmd(&mut h, "zzz"));
    assert!(h.state.status().is_some_and(|s| s.contains("未知")));
    assert_eq!(h.state.mode(), Mode::Normal);
}

#[test]
fn mouse_defaults_on_and_colon_set_toggles_named_query() {
    // #104：滑鼠預設開啟；`:set mouse on|off` 改具名查詢並在狀態列明示。
    let mut h = Harness::new(80, 20);
    assert!(h.state.mouse_enabled(), "mouse must default on");
    assert!(!type_cmd(&mut h, "set mouse off"));
    assert!(!h.state.mouse_enabled());
    assert_eq!(h.state.mode(), Mode::Normal);
    assert!(
        h.state.status().is_some_and(|s| s.contains('關')),
        "status must show mouse off, got: {:?}",
        h.state.status()
    );
    assert!(!type_cmd(&mut h, "set mouse on"));
    assert!(h.state.mouse_enabled());
    assert!(
        h.state.status().is_some_and(|s| s.contains('開')),
        "status must show mouse on, got: {:?}",
        h.state.status()
    );
}

#[test]
fn colon_set_usage_error_names_vim_and_mouse() {
    // #104：`:set` 用法錯誤同時列出兩種設定，不靜默接受未知子命令。
    let mut h = Harness::new(80, 20);
    assert!(!type_cmd(&mut h, "set mouse foo"));
    let msg = h.state.status().unwrap_or_default().to_string();
    assert!(
        msg.contains("vim") && msg.contains("mouse"),
        ":set usage must name vim and mouse, got: {msg}"
    );
    assert_eq!(h.state.mode(), Mode::Normal);
    // 壞參數不改狀態。
    assert!(h.state.mouse_enabled());
    assert!(h.state.vim_enabled());
}

#[test]
fn colon_help_mentions_mouse_setting() {
    // #104：`:help` 文字補上 `:set mouse`，且既有 `:set vim` 不消失。
    let mut h = Harness::new(80, 20);
    assert!(!type_cmd(&mut h, "help"));
    let msg = h.state.status().unwrap_or_default().to_string();
    for want in [":set mouse", ":set vim", ":set"] {
        assert!(msg.contains(want), ":help must mention {want}, got: {msg}");
    }
}

#[test]
fn appstate_new_respects_disabled_mouse_config() {
    // #104：`[mouse] enabled = false` 讓啟動就沒有擷取（具名查詢可觀察）。
    let config = Config {
        mouse: crate::config::MouseConfig { enabled: false },
        ..Config::default()
    };
    let mut h = Harness::with_config(80, 20, &config);
    assert!(
        !h.state.mouse_enabled(),
        "config disabled mouse must start off"
    );
    // 其餘設定不受影響，執行中仍可 `:set mouse on` 交回來。
    assert!(h.state.vim_enabled());
    assert!(!type_cmd(&mut h, "set mouse on"));
    assert!(h.state.mouse_enabled());
}

// ---- 命令列輸入與 :w／:q ----

#[test]
fn colon_esc_cancels_and_backspace_edits_buffer() {
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char(':'));
    h.press(KeyCode::Char('q'));
    assert_eq!(h.state.cmdline_text(), "q");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cmdline_text(), "");
    // Backspace 刪字：`wq` 刪成 `w`，執行後存檔不斷手（不離開）。
    let path = tmp_xlsx("cancel.xlsx");
    h.stage_file_path(path.clone());
    assert_eq!(
        h.state.file_path(),
        Some(path.as_path()),
        "staged save target must be observable"
    );
    h.press(KeyCode::Char(':'));
    for ch in ['w', 'q'] {
        h.press(KeyCode::Char(ch));
    }
    h.press(KeyCode::Backspace);
    assert_eq!(h.state.cmdline_text(), "w");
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
    assert!(h.state.status().is_some_and(|s| s.contains("檔名")));
    assert!(h.state.is_dirty(), "failed save must stay dirty");
    // `:w <path>` 落盤，讀回值一致（Excel 可開 = calamine 可讀）。
    let path = tmp_xlsx("save.xlsx");
    let arg = format!("w {}", path.display());
    assert!(!type_cmd(&mut h, &arg));
    assert!(!h.state.is_dirty());
    assert!(h.state.status().is_some_and(|s| s.contains("已存檔")));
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
    h2.stage_file_path(path.clone());
    h2.press(KeyCode::Char('i'));
    type_str(&mut h2, "v2");
    h2.press(KeyCode::Esc);
    assert!(!type_cmd(&mut h2, "q"));
    assert_eq!(h2.state.mode(), Mode::Normal);
    assert!(h2.state.status().is_some_and(|s| s.contains(":w")));
    // `:wq` 存檔離開，落盤為新值。
    assert!(type_cmd(&mut h2, "wq"));
    let back2 = crate::io::load_workbook(&path).expect("wq must save");
    assert_eq!(back2.sheets[0].get(0, 0).value.to_string(), "v2");
    let _ = std::fs::remove_file(&path);
}

#[test]
fn colon_w_saves_an_extreme_bounding_box_without_a_reopen_warning() {
    // #113：A1+XFD1048576 的簿存檔成功；狀態列只有 `已存檔 <path>`，舊的
    // 「重新開啟可能耗盡記憶體」警告已隨串流 reader 移除（ADR-0025）。
    let mut h = Harness::new(80, 24);
    h.stage_cell(0, 0, ModelCell::from_input("near"));
    h.stage_cell(MAX_ROWS - 1, MAX_COLS - 1, ModelCell::from_input("far"));
    let path = tmp_xlsx("extreme-bounding-box.xlsx");
    assert!(!type_cmd(&mut h, &format!("w {}", path.display())));
    assert!(path.exists(), "the extreme bounding box must save");
    assert!(
        !h.state.is_dirty(),
        "a successful save must update the baseline"
    );
    let expected = format!("已存檔 {}", path.display());
    assert_eq!(h.state.status(), Some(expected.as_str()));
    h.render();
    let rows = h.status_rows();
    assert!(
        rows[0].starts_with("[N][vim:on] Sheet1!A1 [1/1]  已存檔"),
        "other status fields must stay unchanged:\n{}",
        rows[0]
    );
    assert!(
        !rows[0].contains("[+]"),
        "saved document must not show the unsaved marker:\n{}",
        rows[0]
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn colon_w_keeps_the_exact_existing_status() {
    // 一般活頁簿存檔：狀態訊息逐字只有 `已存檔 <path>`。
    let mut h = Harness::new(200, 20);
    h.stage_cell(0, 0, ModelCell::from_input("near"));
    h.stage_cell(2, 2, ModelCell::from_input("=1+1"));
    let path = tmp_xlsx("ordinary-save.xlsx");
    assert!(!type_cmd(&mut h, &format!("w {}", path.display())));
    let expected = format!("已存檔 {}", path.display());
    assert_eq!(h.state.status(), Some(expected.as_str()));
    h.render();
    let rows = h.status_rows();
    assert!(
        rows[0].starts_with("[N][vim:on] Sheet1!A1 [1/1]  "),
        "other status fields must stay unchanged:\n{}",
        rows[0]
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn colon_w_failed_save_keeps_the_error_status() {
    // 寫入失敗：錯誤照常顯示，工作簿不變。
    let mut h = Harness::new(200, 20);
    h.stage_cell(0, 0, ModelCell::from_input("near"));
    let path = tmp_xlsx("no-such-dir").join("failed.xlsx");
    assert!(!type_cmd(&mut h, &format!("w {}", path.display())));
    let msg = h.state.status().expect("failed save must set status");
    assert!(
        msg.contains("寫入失敗"),
        "failed save must surface the error: {msg}"
    );
    assert_eq!(
        h.state.cell_text(0, 0),
        "near",
        "failed save must leave the workbook unchanged"
    );
    h.render();
    let rows = h.status_rows();
    assert!(
        rows[0].contains("寫入失敗"),
        "failure must render in the status row:\n{}",
        rows[0]
    );
}

#[test]
fn colon_help_lists_commands_in_status() {
    let mut h = Harness::new(80, 20);
    assert!(!type_cmd(&mut h, "help"));
    assert_eq!(h.state.mode(), Mode::Normal);
    let msg = h.state.status().unwrap_or_default().to_string();
    for want in [":w", ":e", ":q", ":wq", ":help", "set vim", "/"] {
        assert!(msg.contains(want), "help must mention {want}, got: {msg}");
    }
    h.render();
    let text = h.buffer_text();
    let compact: String = text.chars().filter(|c| *c != ' ').collect();
    // #129：狀態列只截斷、不換行；80 欄看得到開頭的格式清單前段，
    // 完整命令清單已在 `state.status()` 斷言。
    assert!(
        compact.contains("xlsx/xlsm/xltx"),
        "help must render the format list in the status bar:\n{text}"
    );
}

// ---- 工作表命令（:sheetnew 等） ----

#[test]
fn colon_sheetnew_adds_named_sheet_and_undoes() {
    // 工作表生命週期走產品入口：命令列輸入，不再只有方法呼叫。
    let mut h = Harness::new(80, 20);
    assert_eq!(h.state.sheet_count(), 1);
    assert!(!type_cmd(&mut h, "sheetnew Data"));
    assert_eq!(h.state.sheet_count(), 2);
    assert_eq!(h.state.sheet_name(1), Some("Data"));
    assert_eq!(h.state.active_sheet(), 1);
    assert_eq!(h.state.status(), Some("工作表 Data"));
    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(h.state.last_undo_label(), Some("新增工作表 Data"));
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.sheet_count(), 1);
    assert_eq!(h.state.sheet_name(0), Some("Sheet1"));
    assert_eq!(h.state.active_sheet(), 0);
}

#[test]
fn colon_sheetnew_takes_rest_of_line_as_name_with_spaces() {
    let mut h = Harness::new(80, 20);
    assert!(!type_cmd(&mut h, "sheetnew   My Sheet  "));
    assert_eq!(h.state.sheet_name(1), Some("My Sheet"));
    assert_eq!(h.state.active_sheet(), 1);
}

#[test]
fn colon_sheetnew_rejects_bad_names_usage_and_overflow_without_mutation() {
    let mut h = Harness::new(80, 20);
    assert!(!type_cmd(&mut h, "sheetnew"));
    assert!(
        h.state
            .status()
            .is_some_and(|s| s.contains("用法：:sheetnew"))
    );
    assert_eq!((h.state.sheet_count(), h.state.undo_depth()), (1, 0));
    assert_eq!(h.state.active_sheet(), 0);
    assert!(!h.state.is_dirty());

    assert!(!type_cmd(&mut h, "sheetnew A:B"));
    assert!(h.state.status().is_some_and(|s| s.contains("非法工作表名")));
    assert_eq!(h.state.sheet_count(), 1);
    assert_eq!(h.state.undo_depth(), 0);
    assert_eq!(h.state.active_sheet(), 0);

    assert!(!type_cmd(&mut h, "sheetnew Data"));
    assert_eq!(h.state.undo_depth(), 1);
    let dirty = h.state.is_dirty();
    assert!(dirty);
    assert!(!type_cmd(&mut h, "sheetnew data"));
    assert!(h.state.status().is_some_and(|s| s.contains("非法工作表名")));
    assert_eq!(h.state.sheet_count(), 2);
    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(h.state.active_sheet(), 1);
    assert_eq!(h.state.is_dirty(), dirty);

    // 補到上限後再新增一張：拒絕且不入棧。
    for i in 3..=crate::model::MAX_SHEETS {
        assert!(!type_cmd(&mut h, &format!("sheetnew S{i}")));
        assert_eq!(h.state.sheet_count(), i);
    }
    let before = h.state.undo_depth();
    assert!(!type_cmd(&mut h, "sheetnew Overflow"));
    assert!(h.state.status().is_some_and(|s| s.contains("超過上限")));
    assert_eq!(h.state.sheet_count(), crate::model::MAX_SHEETS);
    assert_eq!(h.state.undo_depth(), before);
    assert_eq!(h.state.active_sheet(), crate::model::MAX_SHEETS - 1);
}

#[test]
fn colon_sheetrename_uses_one_based_index_and_rewrites_prefixes() {
    let mut h = Harness::new(80, 20);
    assert!(!type_cmd(&mut h, "sheetnew Data"));
    h.stage_cell_in(1, 0, 0, ModelCell::from_input("5"));
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('T'));
    assert_eq!(h.state.active_sheet(), 0);
    put_cell(&mut h, 0, 1, "=Data!A1");
    h.recalc_for_test();
    assert_eq!(h.state.cell_text(0, 1), "5");
    let before = h.state.undo_depth();
    assert!(!type_cmd(&mut h, "sheetrename 2 Nums"));
    assert_eq!(h.state.sheet_name(1), Some("Nums"));
    assert_eq!(h.state.active_sheet(), 0);
    assert_eq!(h.state.formula_text(0, 1), Some("=Nums!A1".to_string()));
    assert_eq!(h.state.cell_text(0, 1), "5");
    assert_eq!(h.state.status(), Some("工作表 Nums"));
    assert_eq!(h.state.undo_depth(), before + 1);
    assert_eq!(h.state.last_undo_label(), Some("改名工作表 Nums"));
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.sheet_name(1), Some("Data"));
    assert_eq!(h.state.formula_text(0, 1), Some("=Data!A1".to_string()));
    assert_eq!(h.state.cell_text(0, 1), "5");
    let depth = h.state.undo_depth();
    assert!(!type_cmd(&mut h, "sheetrename 2 Data"));
    assert_eq!(h.state.sheet_name(1), Some("Data"));
    assert_eq!(h.state.status(), Some("工作表 Data"));
    assert_eq!(
        h.state.undo_depth(),
        depth,
        "same-name rename must not push"
    );
}

#[test]
fn colon_sheetrename_reports_unparseable_formula_kept() {
    let mut h = Harness::new(120, 20);
    assert!(!type_cmd(&mut h, "sheetnew Data"));
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('T'));
    put_cell(&mut h, 0, 0, "=SUMIF(A:A,A1,B:B)");
    assert!(!type_cmd(&mut h, "sheetrename 2 Nums"));
    let msg = h.state.status().unwrap_or_default().to_string();
    assert!(
        msg.contains("工作表 Nums") && msg.contains("未改寫"),
        "status must keep the skipped-formula note, got: {msg}"
    );
    assert_eq!(
        h.state.formula_text(0, 0),
        Some("=SUMIF(A:A,A1,B:B)".to_string())
    );
}

#[test]
fn colon_sheetrename_rejects_usage_bad_index_and_bad_names_without_mutation() {
    let mut h = Harness::new(80, 20);
    assert!(!type_cmd(&mut h, "sheetnew Data"));
    let before = h.state.undo_depth();
    let dirty = h.state.is_dirty();
    assert!(dirty);
    for (cmd, want) in [
        ("sheetrename", "用法：:sheetrename"),
        ("sheetrename 2", "用法：:sheetrename"),
        ("sheetrename x Nums", "必須是數字"),
        ("sheetrename 0 Nums", "工作表 0 不存在"),
        ("sheetrename 9 Nums", "工作表 9 不存在"),
        ("sheetrename 2 A:B", "非法工作表名"),
        ("sheetrename 2 Sheet1", "非法工作表名"),
    ] {
        assert!(!type_cmd(&mut h, cmd));
        let msg = h.state.status().unwrap_or_default().to_string();
        assert!(msg.contains(want), "{cmd} must report {want}, got: {msg}");
        assert_eq!(h.state.sheet_count(), 2);
        assert_eq!(h.state.sheet_name(1), Some("Data"));
        assert_eq!(h.state.active_sheet(), 1);
        assert_eq!(h.state.undo_depth(), before);
        assert_eq!(h.state.is_dirty(), dirty);
    }
}

#[test]
fn colon_sheetdelete_uses_one_based_index_and_undoes() {
    let mut h = Harness::new(80, 20);
    assert!(!type_cmd(&mut h, "sheetnew B"));
    assert!(!type_cmd(&mut h, "sheetnew C"));
    assert_eq!(h.state.active_sheet(), 2);
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('T'));
    assert_eq!(h.state.active_sheet(), 1);
    let before = h.state.undo_depth();
    assert!(!type_cmd(&mut h, "sheetdelete 1"));
    assert_eq!(h.state.sheet_count(), 2);
    assert_eq!(h.state.sheet_name(0), Some("B"));
    assert_eq!(h.state.sheet_name(1), Some("C"));
    assert_eq!(h.state.active_sheet(), 0);
    assert_eq!(h.state.undo_depth(), before + 1);
    assert_eq!(h.state.last_undo_label(), Some("刪除工作表 1"));
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.sheet_count(), 3);
    assert_eq!(h.state.sheet_name(0), Some("Sheet1"));
    assert_eq!(h.state.active_sheet(), 1);
}

#[test]
fn colon_sheetdelete_cross_sheet_ref_becomes_ref_error_and_undo_restores() {
    let mut h = Harness::new(80, 20);
    assert!(!type_cmd(&mut h, "sheetnew Data"));
    h.stage_cell_in(1, 0, 0, ModelCell::from_input("5"));
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('T'));
    put_cell(&mut h, 0, 1, "=Data!A1");
    h.recalc_for_test();
    assert_eq!(h.state.cell_text(0, 1), "5");
    assert!(!type_cmd(&mut h, "sheetdelete 2"));
    assert_eq!(h.state.sheet_count(), 1);
    assert_eq!(h.state.active_sheet(), 0);
    assert_eq!(h.state.cell_text(0, 1), "#REF!");
    assert_eq!(h.state.undo_depth(), 2);
    assert_eq!(h.state.last_undo_label(), Some("刪除工作表 2"));
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.sheet_count(), 2);
    assert_eq!(h.state.sheet_name(1), Some("Data"));
    assert_eq!(h.state.active_sheet(), 0);
    assert_eq!(h.state.cell_text(0, 1), "5");
    assert_eq!(h.state.formula_text(0, 1), Some("=Data!A1".to_string()));
}

#[test]
fn colon_sheetdelete_active_middle_slides_in_and_undoes() {
    let mut h = Harness::new(80, 20);
    assert!(!type_cmd(&mut h, "sheetnew B"));
    assert!(!type_cmd(&mut h, "sheetnew C"));
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('T'));
    assert_eq!(h.state.active_sheet(), 1);
    assert!(!type_cmd(&mut h, "sheetdelete 2"));
    assert_eq!(h.state.sheet_count(), 2);
    assert_eq!(h.state.sheet_name(0), Some("Sheet1"));
    assert_eq!(h.state.sheet_name(1), Some("C"));
    assert_eq!(
        h.state.active_sheet(),
        1,
        "next sheet must slide into the same index"
    );
    assert_eq!(h.state.last_undo_label(), Some("刪除工作表 2"));
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.sheet_name(1), Some("B"));
    assert_eq!(h.state.active_sheet(), 1);
}

#[test]
fn colon_sheetdelete_active_last_clamps_and_undoes() {
    let mut h = Harness::new(80, 20);
    assert!(!type_cmd(&mut h, "sheetnew Data"));
    assert_eq!(h.state.active_sheet(), 1);
    assert!(!type_cmd(&mut h, "sheetdelete 2"));
    assert_eq!(h.state.sheet_count(), 1);
    assert_eq!(h.state.active_sheet(), 0);
    assert_eq!(h.state.last_undo_label(), Some("刪除工作表 2"));
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.sheet_count(), 2);
    assert_eq!(h.state.sheet_name(1), Some("Data"));
    assert_eq!(h.state.active_sheet(), 1);
}

#[test]
fn colon_sheetdelete_rejects_last_sheet_and_bad_arguments_without_mutation() {
    let mut h = Harness::new(80, 20);
    assert!(!type_cmd(&mut h, "sheetdelete 1"));
    assert!(
        h.state
            .status()
            .is_some_and(|s| s.contains("不可刪除最後一個工作表"))
    );
    assert_eq!(h.state.sheet_count(), 1);
    assert_eq!(h.state.undo_depth(), 0);
    assert!(!h.state.is_dirty());

    for (cmd, want) in [
        ("sheetdelete", "用法：:sheetdelete"),
        ("sheetdelete 0", "工作表 0 不存在"),
        ("sheetdelete 2", "工作表 2 不存在"),
        ("sheetdelete x", "必須是數字"),
        ("sheetdelete 1 extra", "用法：:sheetdelete"),
    ] {
        assert!(!type_cmd(&mut h, cmd));
        let msg = h.state.status().unwrap_or_default().to_string();
        assert!(msg.contains(want), "{cmd} must report {want}, got: {msg}");
        assert_eq!(h.state.sheet_count(), 1);
        assert_eq!(h.state.undo_depth(), 0);
        assert_eq!(h.state.active_sheet(), 0);
        assert!(!h.state.is_dirty());
    }

    assert!(!type_cmd(&mut h, "sheetnew B"));
    assert!(!type_cmd(&mut h, "sheetnew C"));
    let before = h.state.undo_depth();
    assert!(!type_cmd(&mut h, "sheetdelete 4"));
    assert!(
        h.state
            .status()
            .is_some_and(|s| s.contains("工作表 4 不存在"))
    );
    assert_eq!(h.state.sheet_count(), 3);
    assert_eq!(h.state.undo_depth(), before);
    assert_eq!(h.state.active_sheet(), 2);
}

#[test]
fn colon_sheetmove_uses_one_based_positions_and_carries_active() {
    let mut h = Harness::new(80, 20);
    assert!(!type_cmd(&mut h, "sheetnew B"));
    assert!(!type_cmd(&mut h, "sheetnew C"));
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('T'));
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('T'));
    assert_eq!(h.state.active_sheet(), 0);
    let before = h.state.undo_depth();
    assert!(!type_cmd(&mut h, "sheetmove 1 3"));
    assert_eq!(h.state.sheet_name(0), Some("B"));
    assert_eq!(h.state.sheet_name(1), Some("C"));
    assert_eq!(h.state.sheet_name(2), Some("Sheet1"));
    assert_eq!(h.state.active_sheet(), 2);
    assert_eq!(h.state.status(), Some("工作表 1->3"));
    assert_eq!(h.state.undo_depth(), before + 1);
    assert_eq!(h.state.last_undo_label(), Some("移動工作表 1->3"));
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.sheet_name(0), Some("Sheet1"));
    assert_eq!(h.state.sheet_name(1), Some("B"));
    assert_eq!(h.state.sheet_name(2), Some("C"));
    assert_eq!(h.state.active_sheet(), 0);
}

#[test]
fn colon_sheetmove_noop_and_bad_arguments_leave_history_unchanged() {
    let mut h = Harness::new(80, 20);
    assert!(!type_cmd(&mut h, "sheetnew B"));
    assert!(!type_cmd(&mut h, "sheetnew C"));
    let before = h.state.undo_depth();
    let dirty = h.state.is_dirty();
    assert!(!type_cmd(&mut h, "sheetmove 2 2"));
    assert_eq!(h.state.undo_depth(), before);
    assert_eq!(h.state.sheet_name(0), Some("Sheet1"));
    assert_eq!(h.state.sheet_name(1), Some("B"));
    assert_eq!(h.state.sheet_name(2), Some("C"));
    assert_eq!(h.state.is_dirty(), dirty);

    for (cmd, want) in [
        ("sheetmove", "用法：:sheetmove"),
        ("sheetmove 1", "用法：:sheetmove"),
        ("sheetmove 1 2 extra", "用法：:sheetmove"),
        ("sheetmove x 1", "必須是數字"),
        ("sheetmove 1 x", "必須是數字"),
        ("sheetmove 0 1", "工作表 0 不存在"),
        ("sheetmove 1 4", "工作表 4 不存在"),
    ] {
        assert!(!type_cmd(&mut h, cmd));
        let msg = h.state.status().unwrap_or_default().to_string();
        assert!(msg.contains(want), "{cmd} must report {want}, got: {msg}");
        assert_eq!(h.state.sheet_count(), 3);
        assert_eq!(h.state.sheet_name(0), Some("Sheet1"));
        assert_eq!(h.state.sheet_name(1), Some("B"));
        assert_eq!(h.state.sheet_name(2), Some("C"));
        assert_eq!(h.state.active_sheet(), 2);
        assert_eq!(h.state.undo_depth(), before);
        assert_eq!(h.state.is_dirty(), dirty);
    }
}

#[test]
fn colon_sheet_commands_appear_in_help_overlay_and_status() {
    // 高終端機容納全量條目（#91 新增 :e 後再高一行，避免捲動裁切）。
    let mut h = Harness::new(120, 90);
    assert!(!type_cmd(&mut h, "help"));
    let msg = h.state.status().unwrap_or_default().to_string();
    for want in [":sheetnew", ":sheetrename", ":sheetdelete", ":sheetmove"] {
        assert!(msg.contains(want), ":help must mention {want}, got: {msg}");
    }
    h.press(KeyCode::Char('?'));
    assert!(h.state.help_visible());
    h.render();
    let text = compact(&h.buffer_text());
    for want in [":sheetnew", ":sheetrename", ":sheetdelete", ":sheetmove"] {
        assert!(
            text.contains(&compact(want)),
            "overlay must list {want}:\n{text}"
        );
    }
    for want in ["<名稱>", "<索引>", "<起點>", "<終點>"] {
        assert!(
            text.contains(want),
            "overlay must show argument syntax {want}:\n{text}"
        );
    }
}

fn put_cell(h: &mut Harness, row: usize, col: usize, s: &str) {
    use crate::model::Cell;
    h.stage_cell(row, col, Cell::from_input(s));
}

/// 情境腳本：游標放到 `top,left`，`v` 後以 `hjkl` 擴張到 `bottom,right`。
///
/// 作用格停在選取右下角（`bottom,right`），用來釘住「貼上以正規化選取左上
/// 起算，而不是作用格」。
fn select_rect(h: &mut Harness, top: usize, left: usize, bottom: usize, right: usize) {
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
fn clipboard_2x2(h: &mut Harness) {
    put_cell(h, 0, 0, "1");
    put_cell(h, 0, 1, "=A1");
    put_cell(h, 1, 0, "2");
    put_cell(h, 1, 1, "=A2");
    select_rect(h, 0, 0, 1, 1);
    h.press(KeyCode::Char('y'));
}

// ---- 視覺模式與剪貼簿（y／d／p） ----

#[test]
fn visual_enter_expand_and_esc_resets() {
    use crate::vim::Mode;
    let mut h = Harness::new(80, 20);
    assert_eq!(h.state.mode(), Mode::Normal);
    h.press(KeyCode::Char('v'));
    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(h.state.selection().anchor, Some((0, 0)));
    h.press(KeyCode::Char('l'));
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.cursor(), (1, 1));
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
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.selection().anchor, None);
    assert_eq!(h.state.selected_bounds(), (1, 1, 1, 1));
}

#[test]
fn second_v_in_visual_exits_selection() {
    // #55：Visual 下再按 v 退出選取：模式回 Normal、錨點清除。
    let mut h = Harness::new(80, 20);
    assert!(!h.press(KeyCode::Char('v')));
    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(h.state.selection().anchor, Some((0, 0)));
    assert!(!h.press(KeyCode::Char('v')), "second v must not leave app");
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.selection().anchor, None);
}

#[test]
fn visual_q_exits_selection_without_leaving_app() {
    // #55：Visual 下 q 只退出選取並回報不離開；後續 j 單步（無殘留前綴）。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('l'));
    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(h.state.selection().anchor, Some((0, 0)));
    assert!(!h.press(KeyCode::Char('q')), "visual q must not leave app");
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.selection().anchor, None);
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
    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(h.state.selection().anchor, Some((0, 0)));
    let leave = h.press_with_mods(KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert!(!leave, "visual Ctrl-C must not leave app");
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.selection().anchor, None);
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
    assert_eq!(h.state.mode(), crate::vim::Mode::Normal);
    assert_eq!(h.state.selection().anchor, None);
    assert!(h.state.clipboard().is_some());
    // 移到 C3 貼上（delta +2,+2）。
    h.place_cursor(2, 2);
    h.press(KeyCode::Char('p'));
    assert_eq!(h.state.cell_text(2, 2), "1");
    assert_eq!(h.state.cell_text(3, 2), "2");
    // 公式偏移：C3 格為 =C3？驗原文（B1(=A1)→D2(=C2)? 算 delta）。
    // 來源左上 A1(0,0) → 貼上左上 C3(2,2)，delta (2,2)：
    // B1(=A1)→D3(=C3)，B2(=A2)→D4(=C4)。
    assert_eq!(h.state.formula_text(2, 3).unwrap(), "=C3");
    assert_eq!(h.state.formula_text(3, 3).unwrap(), "=C4");
    // 貼上的公式由提交接縫的差分種子重算（不再有格旗標）。
    assert_eq!(h.state.cell_text(2, 3), "1");
    assert_eq!(h.state.cell_text(3, 3), "2");
    // 貼後仍 Normal 無錨點，剪貼簿保留可連貼。
    assert_eq!(h.state.selection().anchor, None);
    assert!(h.state.clipboard().is_some());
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
    h.place_cursor(2, 1);
    h.press(KeyCode::Char('p'));
    assert_eq!(
        h.state.formula_text(2, 1).expect("pasted formula"),
        "=SUMIF(A:A,A1,B:B)",
        "語法外公式原文不得被手寫 lexer 改寫"
    );
    let msg = h.state.status().unwrap_or_default().to_string();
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
    h.place_cursor(h.state.cursor().0, 1);
    h.press(KeyCode::Char('y'));
    h.place_cursor(h.state.cursor().0, 0);
    h.press(KeyCode::Char('p'));
    assert_eq!(
        h.state.formula_text(0, 0).expect("pasted formula"),
        "=#REF!",
        "越界參照須成裸 #REF!，不得留下表前綴"
    );
    assert_eq!(h.state.cell_text(0, 0), "#REF!");
    let msg = h.state.status().unwrap_or_default().to_string();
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
    h.recalc_for_test();
    assert_eq!(h.state.cell_text(4, 0), "10");
    put_cell(&mut h, 0, 0, "1");
    h.state.yank();
    h.place_cursor(2, 2);
    let pasted = h.state.paste();
    assert_eq!(h.state.cell_text(2, 2), "1");
    assert_eq!(h.state.cell_text(4, 0), "11", "被貼上位址的依賴公式須重算");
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
    assert_eq!(h.state.cell_text(0, 0), "");
    assert_eq!(h.state.cell_text(0, 1), "");
    assert_eq!(h.state.mode(), crate::vim::Mode::Normal);
    assert_eq!(h.state.selection().anchor, None);
    // 貼到次列。
    h.place_cursor(1, 0);
    h.press(KeyCode::Char('p'));
    assert_eq!(h.state.cell_text(1, 0), "x");
    assert_eq!(h.state.cell_text(1, 1), "y");
}

#[test]
fn single_cell_yank_cut_paste_without_visual() {
    // Normal 下 y/d/p 對單格生效。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "solo");
    h.press(KeyCode::Char('y'));
    assert!(h.state.clipboard().is_some());
    h.place_cursor(h.state.cursor().0, 2);
    h.press(KeyCode::Char('p'));
    assert_eq!(h.state.cell_text(0, 2), "solo");
    // d 剪下單格。
    h.place_cursor(0, 2);
    h.press(KeyCode::Char('d'));
    assert_eq!(h.state.cell_text(0, 2), "");
    h.place_cursor(h.state.cursor().0, 3);
    h.press(KeyCode::Char('p'));
    assert_eq!(h.state.cell_text(0, 3), "solo");
}

#[test]
fn whole_column_yank_to_last_row_copies_with_full_geometry() {
    // #119：v + 1048576G 選整欄到最後一列，y 完成並回報完整選取尺寸；
    // 剪貼簿只存已用格（稀疏結構由 model 單元測試釘住）。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "top");
    put_cell(&mut h, 700_000, 0, "middle");
    put_cell(&mut h, MAX_ROWS - 1, 0, "bottom");
    put_cell(&mut h, 1, 1, "neighbour");
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('v'));
    press_digits(&mut h, "1048576");
    h.press(KeyCode::Char('G'));
    assert_eq!(h.state.selected_bounds(), (0, 0, MAX_ROWS - 1, 0));

    h.press(KeyCode::Char('y'));

    assert_eq!(h.state.status(), Some("已複製 1048576x1"));
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.selection().anchor, None);
    let clip = h.state.clipboard().expect("y must fill the clipboard");
    assert_eq!(
        (clip.rows, clip.cols),
        (MAX_ROWS, 1),
        "copy geometry is the whole selection, not just the used rows"
    );
    assert_eq!(h.state.undo_depth(), 0, "yank records no history");
    assert_eq!(h.state.cell_text(1, 1), "neighbour", "yank writes nothing");
}

#[test]
fn whole_column_cut_clears_only_used_cells_to_last_row() {
    // #119：整欄 d 只清矩形內的已用格，矩形外不動；剪貼簿保留完整幾何，
    // 狀態與 undo 標籤回報完整選取尺寸。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "top");
    put_cell(&mut h, 700_000, 0, "middle");
    put_cell(&mut h, MAX_ROWS - 1, 0, "bottom");
    put_cell(&mut h, 0, 1, "keep-top");
    put_cell(&mut h, MAX_ROWS - 1, 1, "keep-bottom");
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('v'));
    press_digits(&mut h, "1048576");
    h.press(KeyCode::Char('G'));
    assert_eq!(h.state.selected_bounds(), (0, 0, MAX_ROWS - 1, 0));

    h.press(KeyCode::Char('d'));

    assert_eq!(h.state.status(), Some("已剪下 1048576x1"));
    assert_eq!(h.state.last_undo_label(), Some("剪下 1048576x1"));
    assert_eq!(h.state.undo_depth(), 1, "the whole cut is one commit");
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.selection().anchor, None);
    assert_eq!(h.state.cell_text(0, 0), "", "used cell at the top cleared");
    assert_eq!(h.state.cell_text(700_000, 0), "", "used cell cleared");
    assert_eq!(
        h.state.cell_text(MAX_ROWS - 1, 0),
        "",
        "used cell at the last row cleared"
    );
    assert_eq!(
        h.state.cell_text(0, 1),
        "keep-top",
        "cells outside the cut rectangle stay"
    );
    assert_eq!(
        h.state.cell_text(MAX_ROWS - 1, 1),
        "keep-bottom",
        "cells outside the cut rectangle stay at the last row"
    );
    let clip = h.state.clipboard().expect("cut must fill the clipboard");
    assert_eq!(
        (clip.rows, clip.cols),
        (MAX_ROWS, 1),
        "cut geometry is the whole selection"
    );
    h.render();
    assert!(
        compact(&h.buffer_text()).contains(&compact("已剪下 1048576x1")),
        "status line must show the cut completion:\n{}",
        h.buffer_text()
    );
}

// ---- 視覺貼上填滿選取（#100） ----

#[test]
fn visual_paste_fills_selection_from_single_cell_clipboard() {
    // #101：Visual 的 `p` 以正規化選取為貼上區域。1x1 剪貼簿填滿 3x2 選取，
    // 游標刻意停在右下角；貼上從選取左上開始，整次填滿一筆提交後退選取。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "x");
    h.press(KeyCode::Char('y'));
    h.place_cursor(2, 3);
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('l'));
    h.press(KeyCode::Char('j'));
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.selected_bounds(), (2, 3, 4, 4));
    assert_eq!(
        h.state.cursor(),
        (4, 4),
        "action cell is the bottom-right corner"
    );

    h.press(KeyCode::Char('p'));

    for row in 2..=4 {
        for col in 3..=4 {
            assert_eq!(
                h.state.cell_text(row, col),
                "x",
                "cell ({row},{col}) must be filled"
            );
        }
    }
    assert_eq!(
        h.state.mode(),
        Mode::Normal,
        "successful paste leaves Visual"
    );
    assert_eq!(h.state.selection().anchor, None);
    assert_eq!(
        h.state.cursor(),
        (4, 4),
        "paste must not move the cell cursor"
    );
    assert_eq!(h.state.status(), Some("已貼上 6 格"));
    assert_eq!(h.state.undo_depth(), 1, "the whole fill is one commit");
    assert_eq!(h.state.last_undo_label(), Some("貼上 6 格"));
    h.render();
    assert!(
        compact(&h.buffer_text()).contains(&compact("已貼上 6 格")),
        "status line must show the fill count:\n{}",
        h.buffer_text()
    );

    // 一次 `u` 還原整次填滿（不是六筆）。
    h.press(KeyCode::Char('u'));
    for row in 2..=4 {
        for col in 3..=4 {
            assert_eq!(
                h.state.cell_text(row, col),
                "",
                "one undo must revert the whole fill at ({row},{col})"
            );
        }
    }
}

#[test]
fn visual_paste_same_size_stays_inside_selection() {
    // #101 尺寸表：同尺寸 2x2 貼進 2x2 選取只寫那四格，選取外的格不動。
    let mut h = Harness::new(80, 20);
    clipboard_2x2(&mut h);
    put_cell(&mut h, 5, 5, "keep");
    put_cell(&mut h, 6, 4, "keep");
    put_cell(&mut h, 6, 5, "keep");
    select_rect(&mut h, 4, 3, 5, 4);

    h.press(KeyCode::Char('p'));

    assert_eq!(h.state.cell_text(4, 3), "1");
    assert_eq!(h.state.cell_text(4, 4), "1");
    assert_eq!(h.state.cell_text(5, 3), "2");
    assert_eq!(h.state.cell_text(5, 4), "2");
    assert_eq!(h.state.formula_text(4, 4).unwrap(), "=D5");
    assert_eq!(h.state.formula_text(5, 4).unwrap(), "=D6");
    for (row, col) in [(4, 2), (4, 5), (3, 3), (6, 3)] {
        assert_eq!(
            h.state.cell_text(row, col),
            "",
            "selection outside ({row},{col}) must stay untouched"
        );
    }
    for (row, col) in [(5, 5), (6, 4), (6, 5)] {
        assert_eq!(
            h.state.cell_text(row, col),
            "keep",
            "pre-existing cell outside the selection ({row},{col}) must not change"
        );
    }
    assert_eq!(h.state.status(), Some("已貼上 4 格"));
    assert_eq!(h.state.last_undo_label(), Some("貼上 4 格"));
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(
        h.state.cursor(),
        (5, 4),
        "cell cursor stays on the action cell"
    );
}

#[test]
fn visual_paste_repeats_blocks_with_per_block_formula_shift() {
    // #101：2x2 剪貼簿貼進 4x4 選取＝四塊；每塊公式依「塊左上 − 來源左上」
    // 各自位移，不是共用同一個位移量。
    let mut h = Harness::new(80, 20);
    clipboard_2x2(&mut h);
    select_rect(&mut h, 4, 3, 7, 6);

    h.press(KeyCode::Char('p'));

    assert_eq!(h.state.formula_text(4, 4).unwrap(), "=D5", "block (4,3)");
    assert_eq!(h.state.formula_text(4, 6).unwrap(), "=F5", "block (4,5)");
    assert_eq!(h.state.formula_text(6, 4).unwrap(), "=D7", "block (6,3)");
    assert_eq!(h.state.formula_text(6, 6).unwrap(), "=F7", "block (6,5)");
    for (row, col) in [(4, 4), (4, 6), (6, 4), (6, 6)] {
        assert_eq!(
            h.state.cell_text(row, col),
            "1",
            "relative formula ({row},{col}) must evaluate against its own block"
        );
    }
    for (row, col) in [(4, 3), (4, 5), (6, 3), (6, 5)] {
        assert_eq!(h.state.cell_text(row, col), "1", "each block starts with 1");
    }
    assert_eq!(h.state.status(), Some("已貼上 16 格"));
    assert_eq!(h.state.undo_depth(), 1, "four blocks are one commit");
    assert_eq!(h.state.last_undo_label(), Some("貼上 16 格"));
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor(), (7, 6));
}

#[test]
fn visual_paste_expands_smaller_axis_and_repeats_other() {
    // #101：2x2 剪貼簿貼進 1x4 選取＝列擴張、欄重複，寫出 2x4（兩軸獨立）。
    let mut h = Harness::new(80, 20);
    clipboard_2x2(&mut h);
    select_rect(&mut h, 4, 3, 4, 6);

    h.press(KeyCode::Char('p'));

    assert_eq!(h.state.cell_text(4, 3), "1");
    assert_eq!(h.state.cell_text(4, 4), "1");
    assert_eq!(h.state.cell_text(4, 5), "1");
    assert_eq!(h.state.cell_text(4, 6), "1");
    assert_eq!(h.state.cell_text(5, 3), "2");
    assert_eq!(h.state.cell_text(5, 4), "2");
    assert_eq!(h.state.cell_text(5, 5), "2");
    assert_eq!(h.state.cell_text(5, 6), "2");
    assert_eq!(
        h.state.formula_text(4, 4).unwrap(),
        "=D5",
        "expanded row block"
    );
    assert_eq!(
        h.state.formula_text(4, 6).unwrap(),
        "=F5",
        "repeated column block"
    );
    assert_eq!(
        h.state.cell_text(6, 3),
        "",
        "expansion stops at the clip height"
    );
    assert_eq!(h.state.status(), Some("已貼上 8 格"));
    assert_eq!(h.state.last_undo_label(), Some("貼上 8 格"));
    assert_eq!(h.state.cursor(), (4, 6));
}

#[test]
fn visual_paste_single_cell_selection_expands_whole_block() {
    // #101：1x1 選取貼 2x2 → 整塊貼出（今天的「點一格再貼」不變）。
    let mut h = Harness::new(80, 20);
    clipboard_2x2(&mut h);
    select_rect(&mut h, 4, 3, 4, 3);

    h.press(KeyCode::Char('p'));

    assert_eq!(h.state.cell_text(4, 3), "1");
    assert_eq!(h.state.cell_text(4, 4), "1");
    assert_eq!(h.state.cell_text(5, 3), "2");
    assert_eq!(h.state.cell_text(5, 4), "2");
    assert_eq!(h.state.status(), Some("已貼上 4 格"));
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(
        h.state.cursor(),
        (4, 3),
        "single-cell selection keeps the cursor"
    );
}

#[test]
fn visual_paste_size_mismatch_keeps_visual_and_writes_nothing() {
    // #101：選取較大但不成倍數 → 不寫入、不入歷史、不動未存檔，保留 Visual。
    // #100 review：從乾淨文件起算（未存檔 false、undo 深度 0），才能抓出假的
    // dirty 標記；活頁簿快照前後相等釘住「什麼都沒寫」。
    let mut h = Harness::new(80, 20);
    clipboard_2x2(&mut h);
    assert_eq!(h.state.undo_depth(), 0);
    assert!(
        !h.state.is_dirty(),
        "fixture must start on a clean document"
    );
    select_rect(&mut h, 4, 3, 6, 4);
    let before = h.state.workbook_snapshot();

    h.press(KeyCode::Char('p'));

    assert_eq!(h.state.status(), Some("選取 3x2 與剪貼簿 2x2 不成倍數"));
    assert_eq!(h.state.mode(), Mode::Visual, "size error must keep Visual");
    assert_eq!(h.state.selection().anchor, Some((4, 3)));
    assert_eq!(h.state.selected_bounds(), (4, 3, 6, 4));
    assert_eq!(h.state.cursor(), (6, 4), "cursor must not move");
    assert_eq!(h.state.undo_depth(), 0, "failed paste pushes no history");
    assert_eq!(h.state.last_undo_label(), None);
    assert!(
        !h.state.is_dirty(),
        "failed paste must not mark the document dirty"
    );
    assert_eq!(
        h.state.workbook_snapshot(),
        before,
        "failed paste must leave the whole workbook untouched"
    );
    assert_eq!(h.state.cell_text(4, 3), "", "failed paste writes nothing");
    assert_eq!(h.state.cell_text(5, 4), "");
    assert_eq!(h.state.cell_text(6, 4), "");
}

#[test]
fn visual_paste_empty_clipboard_cells_overwrite_targets() {
    // #101：剪貼簿的空格照樣覆蓋目標並計入 N（沒有 Skip Blanks）。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "x");
    select_rect(&mut h, 0, 0, 0, 1);
    h.press(KeyCode::Char('y'));
    put_cell(&mut h, 4, 3, "old1");
    put_cell(&mut h, 4, 4, "old2");
    select_rect(&mut h, 4, 3, 4, 4);

    h.press(KeyCode::Char('p'));

    assert_eq!(h.state.cell_text(4, 3), "x");
    assert_eq!(
        h.state.cell_text(4, 4),
        "",
        "empty clipboard cell must clear the target"
    );
    assert_eq!(h.state.status(), Some("已貼上 2 格"));
    assert_eq!(h.state.last_undo_label(), Some("貼上 2 格"));
}

#[test]
fn visual_paste_at_grid_edge_counts_only_landed_cells() {
    // #101：貼到 grid 邊界時超界格跳過，狀態 N 只算實際落格。
    let mut h = Harness::new(80, 20);
    clipboard_2x2(&mut h);
    h.place_cursor(MAX_ROWS - 1, 0);
    h.press(KeyCode::Char('v')); // 1x1 selection at the last row

    h.press(KeyCode::Char('p'));

    assert_eq!(h.state.cell_text(MAX_ROWS - 1, 0), "1");
    assert_eq!(h.state.cell_text(MAX_ROWS - 1, 1), "1");
    assert_eq!(
        h.state.status(),
        Some("已貼上 2 格"),
        "only the clipped-in cells count"
    );
    assert_eq!(h.state.last_undo_label(), Some("貼上 2 格"));
    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(h.state.mode(), Mode::Normal);
}

#[test]
fn visual_paste_identical_target_is_not_history() {
    // #101：目標內容已是同樣內容時填滿不進歷史（no-op 不污染 undo）。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "same");
    h.press(KeyCode::Char('y'));
    h.press(KeyCode::Char('v'));

    h.press(KeyCode::Char('p'));

    assert_eq!(h.state.cell_text(0, 0), "same");
    assert_eq!(
        h.state.undo_depth(),
        0,
        "identical content must not push history"
    );
    assert_eq!(h.state.last_undo_label(), None);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.status(), Some("已貼上 1 格"));
    assert!(!h.state.is_dirty());
}

#[test]
fn visual_fill_from_single_formula_shifts_each_cell() {
    // #101：1x1 剪貼簿的公式填滿選取時逐格位移；`$` 分量不動。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 1, 1, "=A1");
    h.place_cursor(1, 1);
    h.press(KeyCode::Char('y'));
    select_rect(&mut h, 2, 3, 4, 4);

    h.press(KeyCode::Char('p'));

    for (row, col, want) in [
        (2, 3, "=C2"),
        (2, 4, "=D2"),
        (3, 3, "=C3"),
        (3, 4, "=D3"),
        (4, 3, "=C4"),
        (4, 4, "=D4"),
    ] {
        assert_eq!(
            h.state.formula_text(row, col).unwrap(),
            want,
            "formula at ({row},{col}) must shift by its own block offset"
        );
    }
    assert_eq!(h.state.status(), Some("已貼上 6 格"));

    // 絕對公式：填滿時每格原文維持 =$A$1。
    put_cell(&mut h, 1, 1, "=$A$1");
    h.place_cursor(1, 1);
    h.press(KeyCode::Char('y'));
    select_rect(&mut h, 2, 3, 3, 4);
    h.press(KeyCode::Char('p'));
    for row in 2..=3 {
        for col in 3..=4 {
            assert_eq!(h.state.formula_text(row, col).unwrap(), "=$A$1");
        }
    }
    assert_eq!(h.state.status(), Some("已貼上 4 格"));
}

#[test]
fn visual_paste_with_empty_clipboard_exits_visual() {
    // #101：空剪貼簿維持既有提示，成功收尾之外的例外是退選取回 Normal。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('l'));

    h.press(KeyCode::Char('p'));

    assert_eq!(h.state.status(), Some("剪貼簿為空"));
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.selection().anchor, None);
    assert_eq!(h.state.cursor(), (0, 1));
    assert_eq!(h.state.undo_depth(), 0);
}

// ---- 插入／刪除列與欄 ----

#[test]
fn row_insert_delete_keeps_addresses_coherent() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "R1");
    put_cell(&mut h, 1, 0, "R2");
    put_cell(&mut h, 2, 0, "=A1");
    // `ri` 在第 2 列前插入（游標先到 (1,0)）。
    h.place_cursor(1, h.state.cursor().1);
    h.press(KeyCode::Char('r'));
    assert_eq!(h.state.pending_key(), Some(PendingKey::R));
    h.press(KeyCode::Char('i'));
    assert_ne!(h.state.pending_key(), Some(PendingKey::R));
    assert_eq!(h.state.cell_text(0, 0), "R1");
    assert_eq!(h.state.cell_text(1, 0), "");
    assert_eq!(h.state.cell_text(2, 0), "R2");
    // 公式 =A1 在插入後應為 =A1？原 (2,0)=A1 參照 (0,0)，插入點 1 在參照後？
    // 原 A3(=A1)：參照列 0 < 插入點 1 不移，格本身 2→3，故 (3,0) 仍 =A1。
    assert_eq!(h.state.formula_text(3, 0).unwrap(), "=A1");
    // `rd` 刪剛插入的空列，位址回連貫。
    h.place_cursor(1, h.state.cursor().1);
    h.press(KeyCode::Char('r'));
    h.press(KeyCode::Char('d'));
    assert_eq!(h.state.cell_text(1, 0), "R2");
    assert_eq!(h.state.mode(), crate::vim::Mode::Normal);
    assert_eq!(h.state.selection().anchor, None);
}

#[test]
fn col_insert_delete_and_resize_via_keys() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "C1");
    put_cell(&mut h, 0, 1, "C2");
    // `ci` 在第 2 欄前插入。
    h.place_cursor(h.state.cursor().0, 1);
    h.press(KeyCode::Char('c'));
    assert_eq!(h.state.pending_key(), Some(PendingKey::C));
    h.press(KeyCode::Char('i'));
    assert_eq!(h.state.cell_text(0, 0), "C1");
    assert_eq!(h.state.cell_text(0, 1), "");
    assert_eq!(h.state.cell_text(0, 2), "C2");
    // `cd` 刪空欄回連貫。
    h.place_cursor(h.state.cursor().0, 1);
    h.press(KeyCode::Char('c'));
    h.press(KeyCode::Char('d'));
    assert_eq!(h.state.cell_text(0, 1), "C2");
    // 調寬高：`>`/`<`/`+`/`-`。
    let w0 = h.state.col_width(1);
    h.place_cursor(h.state.cursor().0, 1);
    h.press(KeyCode::Char('>'));
    assert_eq!(h.state.col_width(1), w0 + 1);
    h.press(KeyCode::Char('<'));
    assert_eq!(h.state.col_width(1), w0);
    let h0 = h.state.row_height(0);
    h.place_cursor(0, h.state.cursor().1);
    h.press(KeyCode::Char('+'));
    assert_eq!(h.state.row_height(0), h0 + 1);
    h.press(KeyCode::Char('-'));
    assert_eq!(h.state.row_height(0), h0);
    // 連續操作無殘留。
    assert_eq!(h.state.mode(), crate::vim::Mode::Normal);
    assert_eq!(h.state.selection().anchor, None);
    assert_eq!(h.state.pending_key(), None);
}

/// 依序按 `g`、`=` 觸發自動適寬（#43）。
fn press_autofit(h: &mut Harness) {
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('='));
}

// ---- 自動適寬（g=） ----

#[test]
fn autofit_normal_g_equals_fits_cursor_column_and_reports_width() {
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 0, "hello");
    put_text(&mut h, 500, 0, "abcdefghij");
    h.place_cursor(0, 0);
    let saved = save_baseline(&mut h);
    press_autofit(&mut h);
    assert_eq!(h.state.col_width(0), 10);
    assert_eq!(h.state.status(), Some("自動適寬 A → 10"));
    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(
        h.state
            .last_undo_label()
            .expect("setup pushes exactly one undo entry"),
        "自動適寬 A → 10"
    );
    assert_eq!(h.state.cursor(), (0, 0));
    assert!(!h.state.is_dirty());
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_ne!(h.state.pending_key(), Some(PendingKey::G));
    assert_eq!(h.state.pending_count(), None);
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
    h.stage_cell(
        0,
        0,
        Cell {
            formula: Some("=1".into()),
            value: Value::Number(123456.0),
        },
    );
    put_cell(&mut h, 0, 1, "2024-01-02");
    put_cell(&mut h, 0, 2, "12345");
    put_cell(&mut h, 0, 3, "TRUE");
    h.stage_cell(
        0,
        4,
        Cell {
            formula: None,
            value: Value::Error(CellError::Div0),
        },
    );

    // 公式原文 `=1` 寬 2，但顯示結果 `123456` 寬 6 才是量測依據。
    for (col, width, name) in [
        (0, 6, "A"),
        (1, 10, "B"),
        (2, 5, "C"),
        (3, 4, "D"),
        (4, 7, "E"),
    ] {
        h.place_cursor(h.state.cursor().0, col);
        press_autofit(&mut h);
        assert_eq!(
            h.state.col_width(col),
            width,
            "{name} width must use display text"
        );
        assert_eq!(
            h.state.status(),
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
        h.place_cursor(h.state.cursor().0, col);
        press_autofit(&mut h);
        assert_eq!(
            h.state.col_width(col),
            width,
            "{name} width must use display width"
        );
        assert_eq!(
            h.state.status(),
            Some(format!("自動適寬 {name} → {width}").as_str())
        );
    }
}

#[test]
fn autofit_empty_and_long_columns_are_exact_and_idempotent() {
    let mut h = Harness::new(100, 20);
    put_text(&mut h, 0, 0, &"x".repeat(300));
    h.stage_col_width(1, 20);
    put_text(&mut h, 0, 2, "");

    // 超長不封頂，只受欄寬型別上限約束。
    h.place_cursor(h.state.cursor().0, 0);
    press_autofit(&mut h);
    assert_eq!(h.state.col_width(0), 300);
    assert_eq!(h.state.status(), Some("自動適寬 A → 300"));
    // 已適寬再按：狀態明示未變且不入 undo。
    press_autofit(&mut h);
    assert_eq!(h.state.col_width(0), 300);
    assert_eq!(h.state.status(), Some("欄寬未變"));
    assert_eq!(h.state.undo_depth(), 1, "no-op must not push undo");

    // 完全沒有顯示文字的欄回預設 12（含空顯示文字格）。
    h.place_cursor(h.state.cursor().0, 1);
    press_autofit(&mut h);
    assert_eq!(h.state.col_width(1), 12);
    assert_eq!(h.state.status(), Some("自動適寬 B → 12"));
    h.place_cursor(h.state.cursor().0, 2);
    press_autofit(&mut h);
    assert_eq!(h.state.col_width(2), 12);
    assert_eq!(h.state.status(), Some("欄寬未變"));
    assert_eq!(h.state.undo_depth(), 2);
}

#[test]
fn autofit_sparse_worksheet_is_noop_then_resets_preset_width() {
    // 稀疏表：遠端有格，游標欄完全沒有顯示文字，仍不得 panic。
    let mut h = Harness::new(100, 20);
    put_text(&mut h, 40, 5, "x");
    h.place_cursor(h.state.cursor().0, 0);
    press_autofit(&mut h);
    assert_eq!(h.state.col_width(0), 12);
    assert_eq!(h.state.status(), Some("欄寬未變"));
    assert_eq!(h.state.undo_depth(), 0, "no-op must not push undo");

    // 已有非預設寬時，空欄 g= 應重設回 12 並留下一筆 undo。
    h.stage_col_width(0, 20);
    press_autofit(&mut h);
    assert_eq!(h.state.col_width(0), 12);
    assert_eq!(h.state.status(), Some("自動適寬 A → 12"));
    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(
        h.state
            .last_undo_label()
            .expect("setup pushes exactly one undo entry"),
        "自動適寬 A → 12"
    );
}

#[test]
fn autofit_undo_restores_width_without_moving_cursor_or_flags() {
    let mut h = Harness::new(100, 20);
    put_text(&mut h, 0, 0, "abcdef");
    h.place_cursor(5, 0);
    h.state.toggle_wrap();
    let saved = save_baseline(&mut h);
    press_autofit(&mut h);
    assert_eq!(h.state.col_width(0), 6);
    assert_eq!(h.state.cursor(), (5, 0));
    assert!(h.state.wrap_enabled(), "auto-fit must not change wrap");
    assert!(!h.state.is_dirty(), "auto-fit must not set dirty");
    assert_eq!(h.state.undo_depth(), 1);

    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.col_width(0), 12);
    assert_eq!(h.state.cursor(), (5, 0));
    assert!(h.state.wrap_enabled());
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
    assert_eq!(h.state.pending_count(), Some(3));
    press_autofit(&mut h);
    assert_eq!(h.state.col_width(0), 10);
    assert_eq!(h.state.pending_count(), None);
    assert_ne!(h.state.pending_key(), Some(PendingKey::G));
    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(h.state.status(), Some("自動適寬 A → 10"));

    // Ctrl/Alt 修飾的第二鍵不觸發，且裸 `=` 也不綁定。
    let mut modified = Harness::new(100, 20);
    put_text(&mut modified, 0, 0, "abcdefghij");
    modified.press(KeyCode::Char('g'));
    modified.press_with_mods(KeyCode::Char('='), KeyModifiers::CONTROL);
    modified.press(KeyCode::Char('g'));
    modified.press_with_mods(KeyCode::Char('='), KeyModifiers::ALT);
    modified.press(KeyCode::Char('='));
    assert_eq!(modified.state.col_width(0), 12);
    assert_ne!(modified.state.pending_key(), Some(PendingKey::G));
    assert_eq!(modified.state.undo_depth(), 0);
    assert_eq!(modified.state.status(), None);
}

#[test]
fn autofit_is_ignored_in_input_modes_and_when_vim_off() {
    let mut insert = Harness::new(100, 20);
    insert.press(KeyCode::Char('i'));
    insert.press(KeyCode::Char('='));
    assert_eq!(insert.state.mode(), Mode::Insert);
    assert_eq!(editing(&insert.state).text(), "=");
    assert_eq!(insert.state.col_width(0), 12);
    assert_eq!(insert.state.undo_depth(), 0);

    let mut cmd = Harness::new(100, 20);
    cmd.press(KeyCode::Char(':'));
    cmd.press(KeyCode::Char('='));
    assert_eq!(cmd.state.mode(), Mode::CommandLine);
    assert_eq!(cmd.state.cmdline_text(), "=");
    assert_eq!(cmd.state.col_width(0), 12);
    assert_eq!(cmd.state.undo_depth(), 0);

    let mut search = Harness::new(100, 20);
    search.press(KeyCode::Char('/'));
    search.press(KeyCode::Char('='));
    assert_eq!(search.state.mode(), Mode::Search);
    assert_eq!(search.state.cmdline_text(), "=");
    assert_eq!(search.state.col_width(0), 12);
    assert_eq!(search.state.undo_depth(), 0);

    let mut off = Harness::new(100, 20);
    put_text(&mut off, 0, 0, "abcdefghij");
    off.state.set_vim(false);
    let status_before = off.state.status().map(str::to_string);
    press_autofit(&mut off);
    assert_eq!(off.state.col_width(0), 12);
    assert_ne!(off.state.pending_key(), Some(PendingKey::G));
    assert_eq!(off.state.undo_depth(), 0);
    assert_eq!(
        off.state.status(),
        status_before.as_deref(),
        "ignored autofit must not change the status line"
    );
}

#[test]
fn autofit_normal_changes_only_active_sheet() {
    let mut h = Harness::new(100, 20);
    h.state.add_sheet("Data");
    h.stage_col_width_in(1, 0, 20);
    put_text(&mut h, 0, 0, "abcdefghij");
    h.state.switch_to_sheet(0);
    put_text(&mut h, 0, 0, "ab");
    put_text(&mut h, 0, 1, "abcdef");
    h.place_cursor(0, 0);
    let undo_before = h.state.undo_depth();

    press_autofit(&mut h);

    assert_eq!(h.state.active_sheet(), 0);
    assert_eq!(h.state.col_width(0), 4);
    assert_eq!(
        h.state.col_width(1),
        12,
        "normal g= must not fit neighboring columns"
    );
    assert_eq!(
        h.state.col_width_in(1, 0),
        Some(20),
        "inactive sheet must keep its width"
    );
    assert_eq!(h.state.status(), Some("自動適寬 A → 4"));
    assert_eq!(
        h.state.undo_depth(),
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
    h.place_cursor(0, 1);
    let saved = save_baseline(&mut h);
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('l'));
    h.press(KeyCode::Char('l'));
    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(h.state.selected_bounds(), (0, 1, 0, 3));

    press_autofit(&mut h);

    // B、C、D 皆依各自整欄顯示文字適寬（短字取 MIN_COL_WIDTH）。
    assert_eq!(h.state.col_width(1), 4);
    assert_eq!(h.state.col_width(2), 4);
    assert_eq!(h.state.col_width(3), 7);
    assert_eq!(h.state.status(), Some("自動適寬 3 欄"));
    assert_eq!(h.state.undo_depth(), 1, "multi-column fit is one undo");
    assert_eq!(
        h.state
            .last_undo_label()
            .expect("setup pushes exactly one undo entry"),
        "自動適寬 3 欄"
    );
    assert_eq!(h.state.cursor(), (0, 3));
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.selection().anchor, None);
    assert_ne!(h.state.pending_key(), Some(PendingKey::G));
    assert!(!h.state.is_dirty());

    h.render();
    assert!(
        compact(&status_text(&h)).contains("自動適寬3欄"),
        "status bar must report changed column count:\n{}",
        status_text(&h)
    );

    // 一次 undo 還原所有受影響欄寬。
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.col_width(1), 12);
    assert_eq!(h.state.col_width(2), 12);
    assert_eq!(h.state.col_width(3), 12);
    assert_eq!(h.state.cursor(), (0, 3));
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
    h.place_cursor(h.state.cursor().0, 1);
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('l'));
    h.press(KeyCode::Char('l'));
    assert_eq!(h.state.selected_bounds(), (0, 1, 0, 3));

    press_autofit(&mut h);

    assert_eq!(h.state.col_width(1), 8);
    assert_eq!(h.state.col_width(2), 10);
    assert_eq!(h.state.col_width(3), 4);
    assert_eq!(h.state.status(), Some("自動適寬 3 欄"));
    assert_eq!(h.state.undo_depth(), 1);
}

#[test]
fn autofit_visual_uses_single_column_status_when_only_one_changes() {
    let mut h = Harness::new(100, 20);
    put_text(&mut h, 0, 1, "b");
    put_text(&mut h, 0, 2, "cccccccc");
    put_text(&mut h, 0, 3, "d");
    // B、D 已適寬；選取三欄但只有 C 實際變動。
    h.stage_col_width(1, 4);
    h.stage_col_width(3, 4);
    h.place_cursor(h.state.cursor().0, 1);
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('l'));
    h.press(KeyCode::Char('l'));

    press_autofit(&mut h);

    assert_eq!(h.state.col_width(2), 8);
    assert_eq!(h.state.status(), Some("自動適寬 C → 8"));
    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(
        h.state
            .last_undo_label()
            .expect("setup pushes exactly one undo entry"),
        "自動適寬 C → 8"
    );
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.col_width(1), 4);
    assert_eq!(h.state.col_width(2), 12);
    assert_eq!(h.state.col_width(3), 4);
}

#[test]
fn autofit_visual_exits_and_only_active_sheet_changes() {
    // Visual 無變更仍退出並清錨點。
    let mut visual_noop = Harness::new(100, 20);
    put_text(&mut visual_noop, 0, 0, "123456789012");
    visual_noop.press(KeyCode::Char('v'));
    press_autofit(&mut visual_noop);
    assert_eq!(visual_noop.state.col_width(0), 12);
    assert_eq!(visual_noop.state.status(), Some("欄寬未變"));
    assert_eq!(visual_noop.state.mode(), Mode::Normal);
    assert_eq!(visual_noop.state.selection().anchor, None);
    assert_eq!(visual_noop.state.undo_depth(), 0);

    // 只量測／只改作用中工作表。
    let mut sheets = Harness::new(100, 20);
    sheets.state.add_sheet("Data");
    put_text(&mut sheets, 0, 1, "abcdefghij");
    put_text(&mut sheets, 0, 2, "123456789012345");
    sheets.state.switch_to_sheet(0);
    put_text(&mut sheets, 0, 1, "b");
    put_text(&mut sheets, 0, 2, "cc");
    put_text(&mut sheets, 0, 3, "dddddd");
    sheets.place_cursor(sheets.state.cursor().0, 1);
    sheets.press(KeyCode::Char('v'));
    sheets.press(KeyCode::Char('l'));
    sheets.press(KeyCode::Char('l'));
    press_autofit(&mut sheets);
    assert_eq!(sheets.state.active_sheet(), 0);
    assert_eq!(sheets.state.col_width(1), 4);
    assert_eq!(sheets.state.col_width(2), 4);
    assert_eq!(sheets.state.col_width(3), 6);
    for col in 1..=3 {
        assert_eq!(
            sheets.state.col_width_in(1, col),
            Some(12),
            "inactive sheet column {col} must keep its width"
        );
    }
    assert_eq!(sheets.state.cell_text(0, 2), "cc");
}

#[test]
fn autofit_keeps_cursor_visible_after_large_width_increase() {
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 30, &"y".repeat(200));
    h.place_cursor(0, 30);
    h.render();
    press_autofit(&mut h);
    assert_eq!(h.state.col_width(30), 200);
    // 視窗在下一幀推導：先 render 再斷言 autofit 後的游標欄可見。
    h.render();
    assert!(
        h.state.cursor().1 >= h.state.viewport().left
            && h.state.cursor().1 < h.state.viewport().left + h.state.viewport().cols.max(1),
        "cursor column must stay visible: left={} cols={}",
        h.state.viewport().left,
        h.state.viewport().cols
    );
}

#[test]
fn help_overlay_lists_autofit_with_cursor_or_selection_description() {
    let mut h = Harness::new(120, 80);
    h.press(KeyCode::Char('?'));
    assert!(h.state.help_visible());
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

// ---- 多表操作與模式殘留 ----

#[test]
fn multiple_ops_leave_no_anchor_or_mode_residue() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "a");
    // v→y→移→p→d→p 連續。
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('y'));
    assert_eq!(h.state.selection().anchor, None);
    h.press(KeyCode::Char('l'));
    h.press(KeyCode::Char('p'));
    assert_eq!(h.state.selection().anchor, None);
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('l'));
    h.press(KeyCode::Char('d'));
    assert_eq!(h.state.selection().anchor, None);
    h.press(KeyCode::Char('p'));
    assert_eq!(h.state.mode(), crate::vim::Mode::Normal);
    assert_eq!(h.state.selection().anchor, None);
    assert_eq!(h.state.pending_key(), None);
    // r 前綴被他鍵取消不殘留。
    h.press(KeyCode::Char('r'));
    assert_eq!(h.state.pending_key(), Some(PendingKey::R));
    h.press(KeyCode::Char('j'));
    assert_ne!(h.state.pending_key(), Some(PendingKey::R));
    assert_eq!(h.state.cursor().0, 1);
}

#[test]
fn row_col_insert_below_right_via_ro_co() {
    // `ro` 下插、`co` 右插（與 `ri`/`ci` 對稱，補驗收）。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "R1");
    put_cell(&mut h, 1, 0, "R2");
    h.place_cursor(0, h.state.cursor().1);
    h.press(KeyCode::Char('r'));
    h.press(KeyCode::Char('o'));
    assert_eq!(h.state.cell_text(0, 0), "R1");
    assert_eq!(h.state.cell_text(1, 0), "");
    assert_eq!(h.state.cell_text(2, 0), "R2");
    put_cell(&mut h, 0, 0, "C1");
    // 清表重測欄：回到單列情境。
    let mut h2 = Harness::new(80, 20);
    put_cell(&mut h2, 0, 0, "C1");
    put_cell(&mut h2, 0, 1, "C2");
    h2.place_cursor(h2.state.cursor().0, 0);
    h2.press(KeyCode::Char('c'));
    h2.press(KeyCode::Char('o'));
    assert_eq!(h2.state.cell_text(0, 0), "C1");
    assert_eq!(h2.state.cell_text(0, 1), "");
    assert_eq!(h2.state.cell_text(0, 2), "C2");
    assert_eq!(h2.state.mode(), crate::vim::Mode::Normal);
    assert_eq!(h2.state.selection().anchor, None);
}

#[test]
fn visual_motions_beyond_hjkl_expand_and_vim_off_blocks_visual() {
    // Visual 下 gg/G/0/$ 亦展開（hjkl 外）。
    let mut h = Harness::new(80, 20);
    h.place_cursor(5, 5);
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('g'));
    assert_eq!(h.state.cursor(), (0, 5));
    assert_eq!(h.state.selected_bounds(), (0, 5, 5, 5));
    h.press(KeyCode::Esc);
    // vim 關閉時 v 不進 Visual。
    h.state.set_vim(false);
    h.press(KeyCode::Char('v'));
    assert_eq!(h.state.mode(), crate::vim::Mode::Normal);
    assert_eq!(h.state.selection().anchor, None);
}

#[test]
fn sheets_e2e_create_rename_switch_cross_formula() {
    // #16 主驗收：建表→改名→切表→跨表公式求值端到端。
    use crate::model::Cell;
    let mut h = Harness::new(80, 20);
    assert_eq!(h.state.sheet_count(), 1);
    // 建表 Data 並切過去。
    h.state.add_sheet("Data");
    assert_eq!(h.state.sheet_count(), 2);
    assert_eq!(h.state.active_sheet(), 1);
    h.stage_cell_in(1, 0, 0, Cell::from_input("10"));
    // 改名 Data→Nums（跨表前綴跟著改）。
    h.state.rename_sheet(1, "Nums");
    assert_eq!(h.state.sheet_name(1), Some("Nums"));
    // 切回首表，跨表公式求值。
    h.state.switch_to_sheet(0);
    assert_eq!(h.state.active_sheet(), 0);
    h.stage_cell(0, 1, Cell::from_input("=Nums!A1*2"));
    let n = h.recalc_for_test();
    assert!(n >= 1, "cross-sheet must eval, got {n}");
    assert_eq!(h.state.cell_text(0, 1), "20");
    // `gt` 下一表（含切表狀態可見）。
    h.press(KeyCode::Char('g'));
    assert_eq!(h.state.pending_key(), Some(PendingKey::G));
    h.press(KeyCode::Char('t'));
    assert_eq!(h.state.active_sheet(), 1);
    assert_ne!(h.state.pending_key(), Some(PendingKey::G));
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
    assert_eq!(h.state.active_sheet(), 0);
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
    assert_eq!(h.state.sheet_count(), 3);
    h.state.switch_to_sheet(2);
    // 末表 `gt` 環繞到首表。
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('t'));
    assert_eq!(h.state.active_sheet(), 0);
    // 首表 `gT` 環繞到末表。
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('T'));
    assert_eq!(h.state.active_sheet(), 2);
    // Visual 中切表退 Visual 回 Normal。
    h.press(KeyCode::Char('v'));
    assert_eq!(h.state.mode(), crate::vim::Mode::Visual);
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('t'));
    assert_eq!(h.state.active_sheet(), 0);
    assert_eq!(h.state.mode(), crate::vim::Mode::Normal);
    assert_eq!(h.state.selection().anchor, None);
    // vim 關閉時 `g` 不進前綴，`gt` 不切表。
    h.state.set_vim(false);
    h.state.switch_to_sheet(0);
    h.press(KeyCode::Char('g'));
    assert_ne!(h.state.pending_key(), Some(PendingKey::G));
    h.press(KeyCode::Char('t'));
    assert_eq!(h.state.active_sheet(), 0);
}

// ---- 工作表限制與移動 ----

#[test]
fn sheet_name_violations_report_via_status() {
    let mut h = Harness::new(80, 20);
    h.state.add_sheet("Data");
    // 空名 / 禁字元 / 重名大小寫不同皆拒絕並報錯。
    h.state.add_sheet("");
    assert!(h.state.status().is_some_and(|s| s.contains("非法")));
    assert_eq!(h.state.sheet_count(), 2);
    h.state.add_sheet("A:B");
    assert!(h.state.status().is_some_and(|s| s.contains("非法")));
    h.state.add_sheet("data");
    assert!(h.state.status().is_some_and(|s| s.contains("非法")));
    h.state.rename_sheet(0, "");
    assert!(h.state.status().is_some_and(|s| s.contains("非法")));
    assert_eq!(h.state.sheet_name(0), Some("Sheet1"));
    h.state.rename_sheet(0, "x/y");
    assert!(h.state.status().is_some_and(|s| s.contains("非法")));
    h.state.rename_sheet(0, "DATA");
    assert!(h.state.status().is_some_and(|s| s.contains("非法")));
    // 越界切表報錯不切。
    h.state.switch_to_sheet(9);
    assert_eq!(h.state.active_sheet(), 1);
    assert!(h.state.status().is_some_and(|s| s.contains("不存在")));
}

#[test]
fn sheet_limit_and_delete_ref_to_error_without_panic() {
    use crate::model::{Cell, MAX_SHEETS};
    let mut h = Harness::new(80, 20);
    for i in 2..=MAX_SHEETS {
        h.state.add_sheet(format!("S{i}"));
    }
    assert_eq!(h.state.sheet_count(), MAX_SHEETS);
    h.state.add_sheet("Overflow");
    assert!(
        h.state
            .status()
            .is_some_and(|s| s.contains("超過上限") || s.contains("32"))
    );
    assert_eq!(h.state.sheet_count(), MAX_SHEETS);
    // 跨表參照後刪表轉 `#REF!` 不 panic（含重繪）。
    let mut h2 = Harness::new(80, 20);
    h2.state.add_sheet("Data");
    h2.stage_cell_in(1, 0, 0, Cell::from_input("5"));
    h2.state.switch_to_sheet(0);
    h2.stage_cell(0, 1, Cell::from_input("=Data!A1"));
    h2.recalc_for_test();
    assert_eq!(h2.state.cell_text(0, 1), "5");
    h2.state.delete_sheet(1);
    assert_eq!(h2.state.sheet_count(), 1);
    assert_eq!(h2.state.active_sheet(), 0);
    assert_eq!(h2.state.cell_text(0, 1), "#REF!");
    h2.render();
    let text = h2.buffer_text();
    assert!(
        text.contains("#REF!"),
        "deleted ref must render #REF!:\n{text}"
    );
    // 末表不可刪。
    h2.state.delete_sheet(0);
    assert_eq!(h2.state.sheet_count(), 1);
    assert!(
        h2.state
            .status()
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
    h.stage_cell_in(0, 0, 0, Cell::from_input("a"));
    h.stage_cell_in(1, 0, 0, Cell::from_input("b"));
    h.stage_cell_in(2, 0, 0, Cell::from_input("c"));
    h.state.switch_to_sheet(0);
    h.state.move_sheet(0, 2);
    assert_eq!(h.state.sheet_name(0), Some("B"));
    assert_eq!(h.state.sheet_name(1), Some("C"));
    assert_eq!(h.state.sheet_name(2), Some("Sheet1"));
    // 作用中跟著被搬的表走（0→2）。
    assert_eq!(h.state.active_sheet(), 2);
    assert_eq!(
        h.state.value_in(2, 0, 0).expect("moved cell").to_string(),
        "a"
    );
    // 越界重排報錯。
    h.state.move_sheet(0, 9);
    assert!(h.state.status().is_some_and(|s| !s.is_empty()));
    h.render();
}

// ---- vim 切換 ----

#[test]
fn ctrl_alt_o_toggles_vim_and_flips_key_semantics_with_fallback() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let both = KeyModifiers::CONTROL | KeyModifiers::ALT;
    let mut h = Harness::new(80, 20);
    assert!(h.state.vim_enabled());

    // vim 開：hjkl 動，Enter 無 modal 動作。
    h.press(KeyCode::Char('l'));
    assert_eq!(h.state.cursor(), (0, 1));
    h.press(KeyCode::Enter);
    assert_eq!(h.state.mode(), crate::vim::Mode::Normal);

    // Ctrl-Alt-O 關閉（不離開主迴圈）。
    let quit = h.press_with_mods(KeyCode::Char('o'), both);
    assert!(!quit);
    assert!(!h.state.vim_enabled());
    assert!(h.state.status().is_some_and(|s| s.contains('關')));
    h.render();
    let off_text = h.buffer_text();
    assert!(
        off_text.contains("vim:off"),
        "status must show vim:off:\n{off_text}"
    );

    // 關閉後整組翻轉：vim 鍵一律無動作。
    let (r, c) = h.state.cursor();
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
    assert_eq!(h.state.cursor(), (r, c));
    assert_eq!(h.state.mode(), crate::vim::Mode::Normal);

    // fallback 路徑：方向鍵仍動、Enter 進編輯、Esc 確認停留。
    h.press(KeyCode::Right);
    assert_eq!(h.state.cursor(), (r, c + 1));
    h.press(KeyCode::Enter);
    assert_eq!(h.state.mode(), crate::vim::Mode::Insert);
    h.press(KeyCode::Esc);
    assert_eq!(h.state.mode(), crate::vim::Mode::Normal);
    assert_eq!(h.state.cursor(), (r, c + 1));

    // Ctrl-Alt-O 重開：語義翻回。
    h.press_with_mods(KeyCode::Char('o'), both);
    assert!(h.state.vim_enabled());
    assert!(h.state.status().is_some_and(|s| s.contains('開')));
    h.press(KeyCode::Char('h'));
    assert_eq!(h.state.cursor(), (r, c));
    h.render();
    let on_text = h.buffer_text();
    assert!(
        on_text.contains("vim:on"),
        "status must show vim:on:\n{on_text}"
    );
    // Visual 中關閉：退回 Normal 無殘留（無 modal 保證）。
    h.press(KeyCode::Char('v'));
    assert_eq!(h.state.mode(), crate::vim::Mode::Visual);
    h.press_with_mods(KeyCode::Char('o'), both);
    assert!(!h.state.vim_enabled());
    assert_eq!(h.state.mode(), crate::vim::Mode::Normal);
    assert_eq!(h.state.selection().anchor, None);
}

fn type_search(h: &mut Harness, s: &str) {
    // 前導 `/` 進搜尋，逐字輸入，`Enter` 執行。
    h.press(KeyCode::Char('/'));
    assert_eq!(h.state.mode(), Mode::Search);
    for ch in s.chars() {
        h.press(KeyCode::Char(ch));
    }
    h.press(KeyCode::Enter);
    assert_eq!(h.state.mode(), Mode::Normal);
}

/// 大小寫 fixture：A1=`Apple`、A2=`APPLE`、A3=`apple`（#122）。
fn put_case_fixture(h: &mut Harness) {
    put_cell(h, 0, 0, "Apple");
    put_cell(h, 1, 0, "APPLE");
    put_cell(h, 2, 0, "apple");
}

// ---- 搜尋（/、n） ----

#[test]
fn slash_search_jumps_and_n_n_walk_with_wrap() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "apple");
    put_cell(&mut h, 0, 1, "banana");
    put_cell(&mut h, 0, 2, "apple pie");
    put_cell(&mut h, 1, 0, "cherry");
    put_cell(&mut h, 1, 1, "apple");
    h.place_cursor(0, 1); // 從 B1 往後找，首命中應為 C1。
    type_search(&mut h, "apple");
    assert_eq!(h.state.cursor(), (0, 2));
    assert!(h.state.status().is_some_and(|s| s.contains("2/3")));
    // `n` 前走：B2 → 繞回 A1。
    h.press(KeyCode::Char('n'));
    assert_eq!(h.state.cursor(), (1, 1));
    h.press(KeyCode::Char('n'));
    assert_eq!(h.state.cursor(), (0, 0));
    // `N` 後走：B2。
    h.press(KeyCode::Char('N'));
    assert_eq!(h.state.cursor(), (1, 1));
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
    assert_eq!(h.state.cursor(), (0, 0));
    assert!(h.state.status().is_some_and(|s| s.contains("無命中")));
    // 無查詢 `n`：提示不跳。
    let mut h2 = Harness::new(80, 20);
    h2.press(KeyCode::Char('n'));
    assert_eq!(h2.state.cursor(), (0, 0));
    assert!(h2.state.status().is_some_and(|s| s.contains("無搜尋")));
    // vim 關閉：`/` 與 `n` 皆無動作。
    h2.state.set_vim(false);
    h2.press(KeyCode::Char('/'));
    assert_eq!(h2.state.mode(), Mode::Normal);
    h2.press(KeyCode::Char('N'));
    assert_eq!(h2.state.cursor(), (0, 0));
}

#[test]
fn search_esc_cancels_and_keeps_prior_cursor() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 2, 2, "target");
    h.press(KeyCode::Char('/'));
    assert_eq!(h.state.mode(), Mode::Search);
    for ch in "targ".chars() {
        h.press(KeyCode::Char(ch));
    }
    h.press(KeyCode::Esc);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor(), (0, 0));
    assert!(h.state.search_query().is_none());
}

#[test]
fn cmdline_and_search_input_render_with_prefix() {
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char(':'));
    h.press(KeyCode::Char('w'));
    assert_eq!(h.state.mode(), Mode::CommandLine);
    h.render();
    let text = h.buffer_text();
    assert!(text.contains(":w"), "status must show :w input:\n{text}");
    h.press(KeyCode::Esc);
    h.press(KeyCode::Char('/'));
    h.press(KeyCode::Char('a'));
    assert_eq!(h.state.mode(), Mode::Search);
    h.render();
    let text2 = h.buffer_text();
    assert!(text2.contains("/a"), "status must show /a input:\n{text2}");
    h.press(KeyCode::Esc);
}

// ---- 搜尋大小寫（#122） ----

#[test]
fn search_is_case_insensitive_by_default() {
    let mut h = Harness::new(80, 20);
    put_case_fixture(&mut h);
    // 預設不敏感：小寫查詢命中三格，首命中為游標所在的 A1。
    type_search(&mut h, "apple");
    assert_eq!(h.state.cursor(), (0, 0));
    assert!(h.state.status().is_some_and(|s| s.contains("1/3")));
    // 走訪：A2 → A3。
    h.press(KeyCode::Char('n'));
    assert_eq!(h.state.cursor(), (1, 0));
    // 大寫查詢也命中小寫顯示（預設兩邊同摺）。
    let mut upper = Harness::new(80, 20);
    put_cell(&mut upper, 0, 0, "apple");
    type_search(&mut upper, "Apple");
    assert_eq!(upper.state.cursor(), (0, 0));
    assert_eq!(upper.state.status(), Some("搜尋「Apple」(aa) 1/1"));
}

#[test]
fn alt_c_in_search_input_flips_indicator_and_enter_uses_new_mode() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "Apple");
    put_cell(&mut h, 1, 0, "apple");
    // 進入搜尋輸入即顯示不敏感指示 `[aa]`。
    h.press(KeyCode::Char('/'));
    type_str(&mut h, "apple");
    h.render();
    let text = h.buffer_text();
    assert!(
        text.contains("[aa]"),
        "search input must show [aa]:\n{text}"
    );
    assert_eq!(h.state.mode(), Mode::Search);
    // Alt+C 只翻旗標：指示變 `[Aa]`，輸入緩衝與游標不動。
    h.press_with_mods(KeyCode::Char('c'), KeyModifiers::ALT);
    h.render();
    let text = h.buffer_text();
    assert!(text.contains("[Aa]"), "Alt+C must show [Aa]:\n{text}");
    assert!(
        !text.contains("[aa]"),
        "old indicator must be gone:\n{text}"
    );
    assert_eq!(h.state.mode(), Mode::Search);
    assert_eq!(h.state.cmdline_text(), "apple");
    assert_eq!(h.state.cursor(), (0, 0));
    // 再按翻回 `[aa]`。
    h.press_with_mods(KeyCode::Char('c'), KeyModifiers::ALT);
    h.render();
    assert!(h.buffer_text().contains("[aa]"));
    assert_eq!(h.state.cmdline_text(), "apple");
    // 翻回敏感後 Enter 才以新模式執行：只有小寫 apple 命中。
    h.press_with_mods(KeyCode::Char('c'), KeyModifiers::ALT);
    h.press(KeyCode::Enter);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor(), (1, 0));
    assert!(h.state.case_sensitive());
    assert_eq!(h.state.status(), Some("搜尋「apple」(Aa) 1/1"));
    // 命令列內 Alt+C 忽略（不翻旗標、不插字）。
    let mut c = Harness::new(80, 20);
    c.press(KeyCode::Char(':'));
    c.press_with_mods(KeyCode::Char('c'), KeyModifiers::ALT);
    assert!(!c.state.case_sensitive());
    assert_eq!(c.state.cmdline_text(), "");
    assert_eq!(c.state.mode(), Mode::CommandLine);
    // 搜尋輸入但 vim 關閉：Alt+C 忽略（切換鍵與 `/` 同一道門）。
    let mut off = Harness::new(80, 20);
    off.press(KeyCode::Char('/'));
    off.state.set_vim(false);
    off.press_with_mods(KeyCode::Char('c'), KeyModifiers::ALT);
    assert!(!off.state.case_sensitive());
    assert_eq!(off.state.mode(), Mode::Search);
}

#[test]
fn alt_c_search_input_cancel_keeps_mode_and_n_uses_it() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "Apple");
    put_cell(&mut h, 1, 0, "apple");
    type_search(&mut h, "apple");
    assert_eq!(h.state.cursor(), (0, 0));
    assert!(!h.state.case_sensitive());
    // 輸入內切到敏感後 Esc：只翻旗標，模式保留。
    h.press(KeyCode::Char('/'));
    h.press_with_mods(KeyCode::Char('c'), KeyModifiers::ALT);
    h.press(KeyCode::Esc);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert!(h.state.case_sensitive(), "Esc must keep the toggled mode");
    // `n` 立刻用新（敏感）模式走訪：只剩 A2。
    h.press(KeyCode::Char('n'));
    assert_eq!(h.state.cursor(), (1, 0));
    assert_eq!(h.state.status(), Some("搜尋「apple」(Aa) 1/1"));
}

#[test]
fn search_case_indicator_hidden_in_narrow_window_without_squeezing_input() {
    // 24 欄：1 前綴 + 20 字 + 尾游標格 = 22 欄，加 1 間隔與 4 欄指示放不下。
    let mut h = Harness::new(24, 20);
    h.press(KeyCode::Char('/'));
    type_str(&mut h, "abcdefghijklmnopqrst");
    h.render();
    let text = h.buffer_text();
    assert!(
        !text.contains("[aa]"),
        "narrow search input must omit [aa]:\n{text}"
    );
    assert!(
        text.contains("/abcdefghijklmnopqrst"),
        "input text must stay visible:\n{text}"
    );
}

#[test]
fn normal_alt_c_refinds_with_committed_query_and_reports_new_mode() {
    let mut h = Harness::new(80, 20);
    put_case_fixture(&mut h);
    type_search(&mut h, "APPLE");
    assert_eq!(h.state.cursor(), (0, 0));
    assert_eq!(h.state.status(), Some("搜尋「APPLE」(aa) 1/3"));
    // 游標移到 A3 後切敏感：唯一命中 A2 在游標之前，繞回第一命中。
    h.place_cursor(2, 0);
    h.press_with_mods(KeyCode::Char('c'), KeyModifiers::ALT);
    assert_eq!(h.state.cursor(), (1, 0));
    assert!(h.state.case_sensitive());
    assert_eq!(h.state.status(), Some("搜尋「APPLE」(Aa) 1/1"));
}

#[test]
fn normal_alt_c_without_hits_keeps_cursor_and_without_query_shows_mode() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "Apple");
    type_search(&mut h, "apple");
    h.place_cursor(0, 1);
    // 敏感模式無命中：游標不動、提示不變。
    h.press_with_mods(KeyCode::Char('c'), KeyModifiers::ALT);
    assert_eq!(h.state.cursor(), (0, 1));
    assert_eq!(h.state.status(), Some("無命中：apple"));
    // 無已提交查詢：只顯示模式，不移動游標。
    let mut h2 = Harness::new(80, 20);
    h2.place_cursor(2, 3);
    h2.press_with_mods(KeyCode::Char('c'), KeyModifiers::ALT);
    assert!(h2.state.case_sensitive());
    assert_eq!(h2.state.cursor(), (2, 3));
    assert_eq!(h2.state.status(), Some("大小寫敏感：開"));
    // Visual 忽略；vim 關閉忽略。
    h2.press(KeyCode::Char('v'));
    h2.press_with_mods(KeyCode::Char('c'), KeyModifiers::ALT);
    assert!(h2.state.case_sensitive(), "Visual Alt+C must be ignored");
    assert_eq!(h2.state.mode(), Mode::Visual);
    h2.press(KeyCode::Esc);
    h2.state.set_vim(false);
    h2.press_with_mods(KeyCode::Char('c'), KeyModifiers::ALT);
    assert!(h2.state.case_sensitive(), "vim-off Alt+C must be ignored");
}

#[test]
fn n_and_n_after_toggle_use_new_mode_with_wrap() {
    let mut h = Harness::new(80, 20);
    put_case_fixture(&mut h);
    type_search(&mut h, "APPLE");
    // Normal 切敏感：唯一命中 A2，第一命中 ≥ 游標（A1）即 A2。
    h.press_with_mods(KeyCode::Char('c'), KeyModifiers::ALT);
    assert_eq!(h.state.cursor(), (1, 0));
    assert_eq!(h.state.status(), Some("搜尋「APPLE」(Aa) 1/1"));
    // 單一命中：n／N 都繞回自己。
    h.press(KeyCode::Char('n'));
    assert_eq!(h.state.cursor(), (1, 0));
    assert_eq!(h.state.status(), Some("搜尋「APPLE」(Aa) 1/1"));
    h.press(KeyCode::Char('N'));
    assert_eq!(h.state.cursor(), (1, 0));
    // 切回不敏感：三命中，游標 A2 是第二命中。
    h.press_with_mods(KeyCode::Char('c'), KeyModifiers::ALT);
    assert_eq!(h.state.cursor(), (1, 0));
    assert_eq!(h.state.status(), Some("搜尋「APPLE」(aa) 2/3"));
    // n 到 A3、再 n 繞回 A1；N 從 A1 繞回 A3。
    h.press(KeyCode::Char('n'));
    assert_eq!(h.state.cursor(), (2, 0));
    h.press(KeyCode::Char('n'));
    assert_eq!(h.state.cursor(), (0, 0));
    assert_eq!(h.state.status(), Some("搜尋「APPLE」(aa) 1/3"));
    h.press(KeyCode::Char('N'));
    assert_eq!(h.state.cursor(), (2, 0));
    assert_eq!(h.state.status(), Some("搜尋「APPLE」(aa) 3/3"));
}

#[test]
fn set_case_sets_mode_without_refinding_or_moving_cursor() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "Apple");
    type_search(&mut h, "apple");
    assert_eq!(h.state.cursor(), (0, 0));
    h.place_cursor(3, 2);
    // `:set case on` 只設定：游標不動、不重算重跳。
    assert!(!type_cmd(&mut h, "set case on"));
    assert!(h.state.case_sensitive());
    assert_eq!(h.state.cursor(), (3, 2));
    assert_eq!(h.state.status(), Some("大小寫敏感：開"));
    // 之後 `n` 才用新模式：敏感查詢在本表無命中。
    h.press(KeyCode::Char('n'));
    assert_eq!(h.state.cursor(), (3, 2));
    assert_eq!(h.state.status(), Some("無命中：apple"));
    // off 回預設並顯示關。
    assert!(!type_cmd(&mut h, "set case off"));
    assert!(!h.state.case_sensitive());
    assert_eq!(h.state.cursor(), (3, 2));
    assert_eq!(h.state.status(), Some("大小寫敏感：關"));
    // 非法參數走 usage 錯誤，狀態不變。
    for cmd in ["set case maybe", "set case"] {
        assert!(!type_cmd(&mut h, cmd));
        assert!(!h.state.case_sensitive(), "{cmd} must not change the mode");
        assert!(
            h.state.status().is_some_and(|s| s.contains("用法：:set")),
            "{cmd} must report usage, got: {:?}",
            h.state.status()
        );
    }
}

#[test]
fn colon_help_mentions_case_setting() {
    let mut h = Harness::new(80, 20);
    assert!(!type_cmd(&mut h, "help"));
    let msg = h.state.status().unwrap_or_default().to_string();
    for want in [":set case on|off", "Alt+C"] {
        assert!(msg.contains(want), ":help must mention {want}, got: {msg}");
    }
}

#[test]
fn search_case_mode_survives_document_switch_and_undo_without_side_effects() {
    let path = write_open_fixture("case-session.xlsx");
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "Apple");
    // setup 直接改簿不更新未存檔快取；存一次基準讓「切換不弄髒」可觀察。
    let baseline = save_baseline(&mut h);
    let undo_before = h.state.undo_depth();
    // 切到敏感：不入復原棧、不弄髒。
    h.press_with_mods(KeyCode::Char('c'), KeyModifiers::ALT);
    assert!(h.state.case_sensitive());
    assert_eq!(h.state.undo_depth(), undo_before);
    assert_eq!(h.state.redo_depth(), 0);
    assert!(!h.state.is_dirty(), "case toggle must not dirty");
    assert_eq!(h.state.status(), Some("大小寫敏感：開"));
    // 搜尋、走訪、undo／redo 都不改模式。
    type_search(&mut h, "apple"); // 敏感：A1 的 Apple 不命中
    assert!(h.state.case_sensitive());
    h.press(KeyCode::Char('n'));
    h.press(KeyCode::Char('u'));
    h.press_with_mods(KeyCode::Char('r'), KeyModifiers::CONTROL);
    assert!(h.state.case_sensitive(), "history must not touch the mode");
    assert!(!h.state.is_dirty());
    // `:new` 換空白文件：模式保留、不弄髒。
    assert!(!type_cmd(&mut h, "new"));
    assert!(h.state.case_sensitive(), ":new must keep the mode");
    assert!(!h.state.is_dirty());
    // `:e` 換檔：模式保留。
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));
    assert!(h.state.case_sensitive(), ":e must keep the mode");
    assert!(!h.state.is_dirty());
    assert_eq!(h.state.undo_depth(), 0);
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(&baseline);
}

#[test]
fn case_insensitive_search_follows_unicode_lowercase_boundaries() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "Äpfel");
    put_cell(&mut h, 1, 0, "straße");
    put_cell(&mut h, 2, 0, "İstanbul");
    put_cell(&mut h, 3, 0, "TRUE");
    put_cell(&mut h, 4, 0, "=Missing!A1");
    h.recalc_for_test();
    // Ä／ä 互通：小寫查詢命中大寫顯示。
    type_search(&mut h, "äpfel");
    assert_eq!(h.state.cursor(), (0, 0));
    // ß 與 SS 不互通（非完整 case folding）。
    type_search(&mut h, "strasse");
    assert_eq!(h.state.status(), Some("無命中：strasse"));
    // İ 依 Unicode 預設摺成 i + 組合點，不是土耳其語的無點 ı；裸 i 不命中。
    type_search(&mut h, "istanbul");
    assert_eq!(h.state.status(), Some("無命中：istanbul"));
    // 布林 TRUE 與錯誤碼 #REF! 可被小寫查詢命中。
    type_search(&mut h, "true");
    assert_eq!(h.state.cursor(), (3, 0));
    type_search(&mut h, "#ref!");
    assert_eq!(h.state.cursor(), (4, 0));
}

#[test]
fn help_overlay_lists_alt_c_and_fits_120x90() {
    // #122：目錄 78→79 條、86→87 行，120×90 的可視高度（扣邊框與 footer）
    // 剛好容納全量；兩者任一膨脹都要先處理一覽預算（ADR-0027）。
    assert_eq!(
        crate::vim::help_entries().len(),
        79,
        "directory must have 79 entries"
    );
    assert_eq!(
        crate::ui::help_total_lines(),
        87,
        "2 headers + 6 groups + 79 entries"
    );
    assert_eq!(
        crate::ui::overlay_visible_lines(90),
        crate::ui::help_total_lines(),
        "120x90 must fit every help line"
    );
    let alt_c: Vec<_> = crate::vim::help_entries()
        .iter()
        .filter(|entry| entry.key == "Alt+C")
        .collect();
    assert_eq!(
        alt_c.len(),
        1,
        "directory must have exactly one Alt+C entry"
    );
    assert_eq!(alt_c[0].group, "命令區");
    assert_eq!(alt_c[0].action, "大小寫切換");
    assert_eq!(alt_c[0].desc, "搜尋比對大小寫敏感開關");
    assert!(alt_c[0].needs_vim, "Alt+C needs Vim enabled");
    let mut h = Harness::new(120, 90);
    h.press(KeyCode::Char('?'));
    h.render();
    let text = h.buffer_text();
    let c = compact(&text);
    assert!(c.contains("Alt+C"), "help overlay must list Alt+C:\n{text}");
    assert!(
        c.contains(&compact("大小寫切換")),
        "help overlay must name the toggle:\n{text}"
    );
    assert!(
        c.contains(&compact("搜尋比對大小寫敏感開關")),
        "help overlay must describe the switch:\n{text}"
    );
}

// ---- 未存檔標記與復原／重做 ----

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
    h.stage_file_path(path.clone());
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
    assert!(h.state.undo_depth() == 0);
    assert!(h.state.redo_depth() == 0);
    // 編輯 A1=hello（`i` 文首進，`Esc` 確認停留）。
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "hello");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.cell_text(0, 0), "hello");
    assert_eq!(h.state.undo_depth(), 1);
    assert!(h.state.redo_depth() == 0);
    // `u` 復原：值還原為空。
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.cell_text(0, 0), "");
    assert!(h.state.undo_depth() == 0);
    assert_eq!(h.state.redo_depth(), 1);
    assert!(h.state.status().is_some_and(|s| s.contains("復原")));
    h.render();
    let undo_text = h.buffer_text();
    let undo_compact: String = undo_text.chars().filter(|c| *c != ' ').collect();
    assert!(
        undo_compact.contains("復原"),
        "status must show undo:\n{undo_text}"
    );
    // `Ctrl-R` 重做：值回來。
    h.press_with_mods(KeyCode::Char('r'), KeyModifiers::CONTROL);
    assert_eq!(h.state.cell_text(0, 0), "hello");
    assert_eq!(h.state.undo_depth(), 1);
    assert!(h.state.redo_depth() == 0);
    assert!(h.state.status().is_some_and(|s| s.contains("重做")));
    // 新操作清空 redo：undo 後再編輯，redo 棧清空。
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.redo_depth(), 1);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "new");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.cell_text(0, 0), "new");
    assert!(h.state.redo_depth() == 0, "new op must clear redo");
    // 空棧 undo/redo 報錯可見（不 panic）。
    let mut h2 = Harness::new(80, 20);
    h2.press(KeyCode::Char('u'));
    assert!(h2.state.status().is_some_and(|s| s.contains("無可復原")));
    h2.press_with_mods(KeyCode::Char('r'), KeyModifiers::CONTROL);
    assert!(h2.state.status().is_some_and(|s| s.contains("無可重做")));
}

#[test]
fn typing_mid_input_does_not_push_until_confirm() {
    // 輸入中途不入棧：Insert 內打字不推，取消不留步，確認才一步。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('i'));
    assert_eq!(h.state.mode(), Mode::Insert);
    type_str(&mut h, "AB");
    assert!(h.state.undo_depth() == 0, "typing must not push");
    // Insert 內 `u` 為輸入字非復原。
    h.press(KeyCode::Char('u'));
    assert_eq!(editing(&h.state).text(), "ABu");
    assert!(h.state.undo_depth() == 0);
    // Ctrl-C 取消：原文保留且不入棧。
    h.press_with_mods(KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cell_text(0, 0), "");
    assert!(h.state.undo_depth() == 0, "cancel must not push");
    assert!(!h.state.is_dirty(), "cancel must not mark unsaved");
    // 確認才一步：兩次確認兩步。
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "x");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.undo_depth(), 1);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "y");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.cell_text(0, 0), "yx");
    assert_eq!(h.state.undo_depth(), 2);
    // no-op 確認不入棧（同值再確認）。
    h.press(KeyCode::Char('i'));
    h.press(KeyCode::Esc);
    assert_eq!(h.state.undo_depth(), 2, "no-op must not push");
}

#[test]
fn confirm_unchanged_formula_still_moves_without_history() {
    // 未改公式原文的確認是 no-op，但游標移動照舊（與非公式同值確認一致）。
    let mut h = Harness::new(80, 20);
    let first = edit_commit(&mut h, 0, 0, "=1+1");
    assert!(first.pushed);
    assert_eq!(h.state.cell_text(0, 0), "2");
    let undo_before = h.state.undo_depth();
    let dirty_before = h.state.is_dirty();

    for (drow, dcol, want_row, want_col) in [(1, 0, 1, 0), (0, 1, 0, 1)] {
        h.place_cursor(0, 0);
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
            h.state.cursor(),
            (want_row, want_col),
            "confirm direction must still apply"
        );
        assert_eq!(h.state.undo_depth(), undo_before);
        assert_eq!(h.state.is_dirty(), dirty_before);
    }

    // 非公式同值確認走 early no-op，也要照樣移動。
    edit_commit(&mut h, 2, 0, "keep");
    let undo_before = h.state.undo_depth();
    let dirty_before = h.state.is_dirty();
    h.place_cursor(2, 0);
    h.state.enter_insert(true);
    let committed = h.state.confirm_edit(1, 0);
    assert!(!committed.pushed);
    assert_eq!(h.state.cursor(), (3, 0));
    assert_eq!(h.state.undo_depth(), undo_before);
    assert_eq!(h.state.is_dirty(), dirty_before);
}

#[test]
fn undo_ring_drops_oldest_beyond_100() {
    // 100 步環形：105 步後最早丟棄，undo 100 步回到第 5 步態。
    let mut h = Harness::new(80, 20);
    for i in 0..105 {
        edit_commit(&mut h, 0, 0, &format!("v{i}"));
    }
    assert_eq!(h.state.undo_depth(), crate::app::UNDO_DEPTH);
    assert_eq!(h.state.cell_text(0, 0), "v104");
    // undo 100 步：回到 v4（前 5 步已丟棄，v0..v4 不可回）。
    for _ in 0..100 {
        h.state.undo();
    }
    assert_eq!(h.state.cell_text(0, 0), "v4");
    assert!(h.state.undo_depth() == 0);
    assert_eq!(h.state.redo_depth(), 100);
    // 再 undo 報錯（已到底）。
    h.state.undo();
    assert!(h.state.status().is_some_and(|s| s.contains("無可復原")));
    // redo 100 步回到 v104。
    for _ in 0..100 {
        h.state.redo();
    }
    assert_eq!(h.state.cell_text(0, 0), "v104");
}

// ---- 結構性操作與復原 ----

#[test]
fn structural_and_formula_undo_keep_addresses_coherent() {
    // 結構操作（增刪列欄/表）與公式變更皆可 undo 不錯位。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "1");
    put_cell(&mut h, 0, 1, "=A1+1");
    h.recalc_for_test();
    assert_eq!(h.state.cell_text(0, 1), "2");
    // setup 直接寫簿與 recalc，不入棧；公式變更即為第一步，無須清歷史。
    // 公式源變更：A1 1→10，B1 2→11。
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('a'));
    h.press(KeyCode::Char('0'));
    h.press(KeyCode::Esc);
    assert_eq!(h.state.cell_text(0, 0), "10");
    assert_eq!(h.state.cell_text(0, 1), "11");
    // undo：兩格同回，不錯位。
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.cell_text(0, 0), "1");
    assert_eq!(h.state.cell_text(0, 1), "2");
    h.press_with_mods(KeyCode::Char('r'), KeyModifiers::CONTROL);
    assert_eq!(h.state.cell_text(0, 1), "11");
    // 列插入 undo：上方插入使公式跟著移，undo 不錯位回來。
    // `ri` 在第 1 列前插入（游標先到 (0,0)）。
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('r'));
    h.press(KeyCode::Char('i'));
    // 插入後：舊 A1(10)→A2，舊 B1(=A1+1)→B2(=A2+1)=11。
    assert_eq!(h.state.cell_text(0, 0), "");
    assert_eq!(h.state.cell_text(1, 0), "10");
    assert_eq!(h.state.cell_text(1, 1), "11");
    assert_eq!(h.state.formula_text(1, 1).unwrap(), "=A2+1");
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.cell_text(0, 0), "10");
    assert_eq!(h.state.cell_text(0, 1), "11");
    assert_eq!(h.state.formula_text(0, 1).unwrap(), "=A1+1");
    // 欄刪除 undo。
    h.place_cursor(h.state.cursor().0, 1);
    h.press(KeyCode::Char('c'));
    h.press(KeyCode::Char('d'));
    assert_eq!(h.state.cell_text(0, 1), "");
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.cell_text(0, 1), "11");
    // 加表 undo：表數回來。
    let n0 = h.state.sheet_count();
    h.state.add_sheet("Tmp");
    assert_eq!(h.state.sheet_count(), n0 + 1);
    h.state.undo();
    assert_eq!(h.state.sheet_count(), n0);
    h.state.redo();
    assert_eq!(h.state.sheet_count(), n0 + 1);
    // 改名 undo：名與跨表公式同回。
    h.stage_cell_in(0, 2, 0, crate::model::Cell::from_input("=Tmp!A1"));
    h.recalc_for_test();
    // 改名提交疊在既有歷史之上；undo 取最新一筆（LIFO），無須清歷史。
    h.state.rename_sheet(n0, "Renamed");
    assert_eq!(h.state.sheet_name(n0), Some("Renamed"));
    assert_eq!(
        h.state
            .cell_in(0, 2, 0)
            .expect("sheet A3 exists")
            .formula
            .unwrap()
            .as_str(),
        "=Renamed!A1"
    );
    h.state.undo();
    assert_eq!(h.state.sheet_name(n0), Some("Tmp"));
    assert_eq!(
        h.state
            .cell_in(0, 2, 0)
            .expect("sheet A3 exists")
            .formula
            .unwrap()
            .as_str(),
        "=Tmp!A1",
        "undo 須把名稱與改寫後的跨表前綴一起還原"
    );
    // 刪表 undo：表與值同回。
    h.state.delete_sheet(n0);
    assert_eq!(h.state.sheet_count(), n0);
    h.state.undo();
    assert_eq!(h.state.sheet_count(), n0 + 1);
    assert_eq!(h.state.sheet_name(n0), Some("Tmp"));
    // 剪下/貼上 undo。
    h.state.switch_to_sheet(0);
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('d'));
    assert_eq!(h.state.cell_text(0, 0), "");
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.cell_text(0, 0), "10");
}

// ---- 錯誤回報（狀態列與日誌） ----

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
    let log_p = crate::app::log_path();
    // 壞公式：`=1/0` 落格即 status + log。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "=1/0");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.cell_text(0, 0), "#DIV/0!");
    let msg = h.state.status().unwrap_or_default().to_string();
    assert!(
        msg.contains("公式錯誤") && msg.contains("#DIV/0!"),
        "bad formula must surface, got: {msg}"
    );
    h.render();
    let text = h.buffer_text();
    assert!(text.contains("#DIV/0!"), "grid must show #DIV/0!:\n{text}");
    // IO 失敗：`:w` 無檔名報錯。
    assert!(!type_cmd(&mut h, "w"));
    let msg2 = h.state.status().unwrap_or_default().to_string();
    assert!(
        msg2.contains("檔名"),
        "io failure must surface, got: {msg2}"
    );
    // IO 失敗：`:w` 到不可寫路徑亦報錯（失敗命令走狀態列，不呼叫私有 helper）。
    h.stage_file_path(dir.join("no-such-dir").join("x.xlsx"));
    assert!(!type_cmd(&mut h, "w"));
    let msg_io = h.state.status().unwrap_or_default();
    assert!(
        msg_io.contains("寫入失敗"),
        "io failure must surface, got: {msg_io}"
    );
    // 命名違規：空名/禁字元。
    h.state.add_sheet("");
    let msg3 = h.state.status().unwrap_or_default().to_string();
    assert!(msg3.contains("非法"), "bad name must surface, got: {msg3}");
    h.state.add_sheet("a/b");
    let msg4 = h.state.status().unwrap_or_default().to_string();
    assert!(msg4.contains("非法"), "bad name must surface, got: {msg4}");
    // 開檔解析失敗：狀態列只給一級訊息，calamine 細節只進 log（#91）。
    let corrupt = dir.join("corrupt.xlsx");
    std::fs::write(&corrupt, "this is not an xlsx").unwrap();
    let mut h_open = Harness::new(80, 20);
    assert!(!type_cmd(&mut h_open, &format!("e! {}", corrupt.display())));
    assert_eq!(
        h_open.state.status(),
        Some(format!("開啟失敗：{}：不是有效的活頁簿", corrupt.display()).as_str()),
        "parse failure must surface only the friendly message"
    );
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
    assert!(
        log_text.lines().any(|line| line.contains("開啟失敗")
            && !line.contains("不是有效的活頁簿")
            && !line.ends_with('：')),
        "log must keep the backend detail for parse failures, got:\n{log_text}"
    );
    // #98：CSV 讀取失敗的友善訊息只上狀態列；底層細節（byte offset／magic）
    // 只進 log。
    let bad_encoding = dir.join("bad-encoding.csv");
    std::fs::write(&bad_encoding, b"ok,\xff\n").unwrap();
    let mut h_encoding = Harness::new(80, 20);
    assert!(!type_cmd(
        &mut h_encoding,
        &format!("e! {}", bad_encoding.display())
    ));
    assert_eq!(
        h_encoding.state.status(),
        Some(
            format!(
                "開啟失敗：{}：不是 UTF-8 文字（僅支援 UTF-8 CSV）",
                bad_encoding.display()
            )
            .as_str()
        ),
        "csv encoding failure must surface only the friendly message"
    );
    let disguised = dir.join("disguised.csv");
    std::fs::write(&disguised, b"PK\x03\x04rest").unwrap();
    let mut h_disguised = Harness::new(80, 20);
    assert!(!type_cmd(
        &mut h_disguised,
        &format!("e! {}", disguised.display())
    ));
    assert_eq!(
        h_disguised.state.status(),
        Some(
            format!(
                "開啟失敗：{}：內容不是 CSV（副檔名與內容不符？）",
                disguised.display()
            )
            .as_str()
        ),
        "binary csv failure must surface only the friendly message"
    );
    let log_text = std::fs::read_to_string(&log_p).unwrap_or_default();
    let bad_encoding_text = bad_encoding.display().to_string();
    let disguised_text = disguised.display().to_string();
    assert!(
        log_text.lines().any(|line| line.contains("開啟失敗")
            && line.contains(&bad_encoding_text)
            && line.contains("byte 3")
            && !line.contains("僅支援")),
        "log must keep the csv byte offset, got:\n{log_text}"
    );
    assert!(
        log_text.lines().any(|line| line.contains("開啟失敗")
            && line.contains(&disguised_text)
            && line.contains("ZIP")),
        "log must keep the csv magic detail, got:\n{log_text}"
    );
    // #125：密碼保護是一級訊息；讀取器細節（`Password`）只進 log。
    let password = committed_fixture("errors/password_protected.xlsx");
    let mut h_password = Harness::new(80, 20);
    assert!(!type_cmd(
        &mut h_password,
        &format!("e! {}", password.display())
    ));
    assert_eq!(
        h_password.state.status(),
        Some(format!("開啟失敗：{}：檔案有密碼保護，無法開啟", password.display()).as_str()),
        "password failure must surface only the friendly message"
    );
    let log_text = std::fs::read_to_string(&log_p).unwrap_or_default();
    let password_text = password.display().to_string();
    assert!(
        log_text.lines().any(|line| line.contains("開啟失敗")
            && line.contains(&password_text)
            && line.contains("Password")
            && !line.contains("檔案有密碼保護")),
        "log must keep the password detail, got:\n{log_text}"
    );
    // #125：mismatch 的檔首 magic 與通用失敗的 reader 原文都只進 log。
    let ole_named_xlsx = dir.join("ole-named.xlsx");
    std::fs::write(&ole_named_xlsx, b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1rest").unwrap();
    let mut h_ole = Harness::new(80, 20);
    assert!(!type_cmd(
        &mut h_ole,
        &format!("e! {}", ole_named_xlsx.display())
    ));
    assert_eq!(
        h_ole.state.status(),
        Some(
            format!(
                "開啟失敗：{}：內容不是 xlsx（副檔名與內容不符？）",
                ole_named_xlsx.display()
            )
            .as_str()
        ),
        "container mismatch must surface only the friendly message"
    );
    let text_named_xlsx = dir.join("text-named.xlsx");
    std::fs::write(&text_named_xlsx, "not a workbook").unwrap();
    let mut h_text = Harness::new(80, 20);
    assert!(!type_cmd(
        &mut h_text,
        &format!("e! {}", text_named_xlsx.display())
    ));
    assert_eq!(
        h_text.state.status(),
        Some(format!("開啟失敗：{}：不是有效的活頁簿", text_named_xlsx.display()).as_str()),
        "a text head must not be treated as a container mismatch"
    );
    let log_text = std::fs::read_to_string(&log_p).unwrap_or_default();
    let ole_named_text = ole_named_xlsx.display().to_string();
    let text_named_text = text_named_xlsx.display().to_string();
    assert!(
        log_text.lines().any(|line| line.contains("開啟失敗")
            && line.contains(&ole_named_text)
            && line.contains("OLE")
            && line.contains("Zip")
            && !line.contains("副檔名與內容不符")),
        "log must keep the mismatch head and reader detail, got:\n{log_text}"
    );
    assert!(
        log_text.lines().any(|line| line.contains("開啟失敗")
            && line.contains(&text_named_text)
            && !line.contains("不是有效的活頁簿")
            && !line.ends_with('：')),
        "log must keep the generic reader detail, got:\n{log_text}"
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
    let msg_skip = h.state.status().unwrap_or_default().to_string();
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

// ---- 按鍵一覽覆蓋（?） ----

#[test]
fn help_overlay_opens_in_normal_with_header_and_nav_entries() {
    // #21：Normal 下 `?` 開啟一覽，畫面含三欄標頭與 hjkl/gg/G。
    let mut h = Harness::new(80, 20);
    assert!(!h.state.help_visible());
    h.press(KeyCode::Char('?'));
    assert!(h.state.help_visible(), "Normal ? must open help overlay");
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
    assert!(h.state.help_visible());
    h.render();
    let open = h.buffer_text();
    assert!(
        compact(&open).contains(&compact(crate::vim::HELP_TITLE)),
        "help overlay must render its title while open:\n{open}"
    );

    h.press(KeyCode::Esc);
    assert!(!h.state.help_visible());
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
    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(h.state.cursor(), (1, 1));
    let anchor = h.state.selection().anchor;
    assert_eq!(anchor, Some((0, 0)));

    h.press(KeyCode::Char('?'));
    assert!(h.state.help_visible(), "Visual ? must open help");
    assert_eq!(h.state.cursor(), (1, 1));

    h.press(KeyCode::Esc);
    assert!(!h.state.help_visible(), "Esc must close help");
    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(h.state.cursor(), (1, 1));
    assert_eq!(h.state.selection().anchor, anchor);

    h.press(KeyCode::Char('?'));
    assert!(h.state.help_visible());
    h.press(KeyCode::Char('?'));
    assert!(!h.state.help_visible(), "? must close help");
    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(h.state.cursor(), (1, 1));
    assert_eq!(h.state.selection().anchor, anchor);

    h.press(KeyCode::Char('?'));
    assert!(h.state.help_visible());
    let quit = h.press(KeyCode::Char('q'));
    assert!(!quit, "q closing help must not quit main loop");
    assert!(!h.state.help_visible(), "q must close help");
    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(h.state.cursor(), (1, 1));
    assert_eq!(h.state.selection().anchor, anchor);

    // Normal 下 q 關閉同樣不離開，且游標原位。
    h.press(KeyCode::Esc);
    assert_eq!(h.state.mode(), Mode::Normal);
    h.place_cursor(4, 2);
    h.press(KeyCode::Char('?'));
    assert!(h.state.help_visible());
    let quit2 = h.press(KeyCode::Char('q'));
    assert!(!quit2, "q closing help in Normal must not quit");
    assert!(!h.state.help_visible());
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor(), (4, 2));
}

#[test]
fn help_overlay_toggle_is_readonly() {
    // #21：一覽唯讀，不改活頁簿、工作表、游標、錨點與未存檔狀態。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "v");
    // 以真實編輯弄髒（A2），不用手寫旗標；A1 保留給下方內容斷言。
    h.place_cursor(1, h.state.cursor().1);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "dirty");
    h.press(KeyCode::Esc);
    assert!(h.state.is_dirty(), "setup edit must dirty");
    h.place_cursor(2, 3);
    let wb = h.state.workbook_snapshot();
    let sheet = h.state.active_sheet();
    let anchor = h.state.selection().anchor;
    let undo_len = h.state.undo_depth();

    h.press(KeyCode::Char('?'));
    assert!(h.state.help_visible());
    // 一覽內移動鍵不動游標（其餘鍵忽略）。
    h.press(KeyCode::Char('l'));
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.cursor(), (2, 3));
    h.render();
    let text = h.buffer_text();
    assert!(
        text.contains("hjkl"),
        "help must render while open:\n{text}"
    );

    h.press(KeyCode::Esc);
    assert!(!h.state.help_visible());
    assert_eq!(
        h.state.workbook_snapshot(),
        wb,
        "help must not mutate workbook"
    );
    assert_eq!(h.state.active_sheet(), sheet, "help must not switch sheet");
    assert_eq!(h.state.cursor(), (2, 3));
    assert_eq!(h.state.selection().anchor, anchor);
    assert!(h.state.is_dirty(), "help must not clear dirty flag");
    assert_eq!(h.state.undo_depth(), undo_len);
    assert_eq!(h.state.cell_text(0, 0), "v");

    // 乾淨態開關不誤設髒。
    let mut h2 = Harness::new(80, 20);
    assert!(!h2.state.is_dirty());
    h2.press(KeyCode::Char('?'));
    assert!(h2.state.help_visible());
    h2.press(KeyCode::Char('q'));
    assert!(!h2.state.help_visible());
    assert!(!h2.state.is_dirty(), "help must not dirty a clean buffer");
}

#[test]
fn help_overlay_shows_six_groups_combos_and_vim_markers() {
    // #22 主切面：一覽呈現六群全量條目，含組合鍵與 Vim 標註。
    // 高終端機容納全量（捲動為 #23，小高度截斷屬預期）。
    // 目錄現有 79 條＋6 群＋2 行標頭＝87 行；120×90 是 ADR-0016 的行數預算基準。
    let mut h = Harness::new(120, 90);
    h.press(KeyCode::Char('?'));
    assert!(h.state.help_visible());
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
    assert!(h.state.help_visible());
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
    assert!(
        compact(&bottom).contains("上個命中"),
        "bottom must show the last help entry:\n{bottom}"
    );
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
    assert!(compact(&h.buffer_text()).contains("上個命中"));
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
    h.place_cursor(3, 2);
    let wb = h.state.workbook_snapshot();
    let sheet = h.state.active_sheet();
    h.press(KeyCode::Char('?'));
    assert!(h.state.help_visible());
    h.press(KeyCode::Char('j'));
    h.press_with_mods(KeyCode::Char('d'), KeyModifiers::CONTROL);
    h.press(KeyCode::Down);
    h.render();
    assert_eq!(h.state.cursor(), (3, 2));
    assert_eq!(h.state.workbook_snapshot(), wb);
    assert_eq!(h.state.active_sheet(), sheet);
    assert!(h.state.is_dirty());
    assert_eq!(h.state.mode(), Mode::Normal);
    h.press(KeyCode::Esc);
    assert!(!h.state.help_visible());
    assert_eq!(h.state.cursor(), (3, 2));
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.workbook_snapshot(), wb);
    assert!(h.state.is_dirty());
    // 重開由頂開始（偏移歸零）。
    h.press(KeyCode::Char('?'));
    assert!(h.state.help_visible());
    assert_eq!(h.state.help_scroll(), 0);
    h.render();
    assert!(h.buffer_text().contains("hjkl"));
    h.press(KeyCode::Esc);

    // Visual 下捲動仍保留錨點，關閉後原位返回。
    let mut v = Harness::new(80, 10);
    v.press(KeyCode::Char('v'));
    v.press(KeyCode::Char('l'));
    assert_eq!(v.state.mode(), Mode::Visual);
    let anchor = v.state.selection().anchor;
    let cursor = v.state.cursor();
    v.press(KeyCode::Char('?'));
    assert!(v.state.help_visible());
    v.press(KeyCode::Char('j'));
    v.press(KeyCode::Down);
    v.render();
    assert_eq!(v.state.cursor(), cursor);
    assert_eq!(v.state.selection().anchor, anchor);
    v.press(KeyCode::Esc);
    assert!(!v.state.help_visible());
    assert_eq!(v.state.mode(), Mode::Visual);
    assert_eq!(v.state.cursor(), cursor);
    assert_eq!(v.state.selection().anchor, anchor);
}

#[test]
fn help_mode_semantics_insert_cmdline_question_is_text() {
    // #24：Insert / 命令列 / 搜尋輸入內按 `?` 只輸入文字，不開一覽。
    let mut h = Harness::new(80, 20);
    // Insert 內 `?` 為輸入問號。
    h.press(KeyCode::Char('i'));
    assert_eq!(h.state.mode(), Mode::Insert);
    h.press(KeyCode::Char('?'));
    assert!(
        !h.state.help_visible(),
        "Insert ? must not open help overlay"
    );
    assert_eq!(h.state.mode(), Mode::Insert);
    assert_eq!(editing(&h.state).text(), "?");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cell_text(0, 0), "?");

    // 命令列內 `?` 為輸入問號（`:w?` 不受干擾）。
    let mut c = Harness::new(80, 20);
    c.press(KeyCode::Char(':'));
    assert_eq!(c.state.mode(), Mode::CommandLine);
    c.press(KeyCode::Char('?'));
    assert!(
        !c.state.help_visible(),
        "CommandLine ? must not open help overlay"
    );
    assert_eq!(c.state.mode(), Mode::CommandLine);
    assert_eq!(c.state.cmdline_text(), "?");
    c.press(KeyCode::Esc);
    assert_eq!(c.state.mode(), Mode::Normal);
    assert!(!c.state.help_visible());

    // 搜尋輸入內 `?` 為輸入問號。
    let mut s = Harness::new(80, 20);
    s.press(KeyCode::Char('/'));
    assert_eq!(s.state.mode(), Mode::Search);
    s.press(KeyCode::Char('?'));
    assert!(
        !s.state.help_visible(),
        "Search ? must not open help overlay"
    );
    assert_eq!(s.state.mode(), Mode::Search);
    assert_eq!(s.state.cmdline_text(), "?");
    s.press(KeyCode::Esc);
    assert_eq!(s.state.mode(), Mode::Normal);
    assert!(!s.state.help_visible());
}

#[test]
fn help_opens_with_vim_off_and_marks_vim() {
    // #24：Vim 關閉時 Normal / Visual 按 `?` 仍可開啟，且 Vim 標註正確。
    // #26：對齊後表格總顯示寬約九十格，80 欄窄窗右側截斷為已知取捨；
    // 標註可見性改以容納全寬的視窗斷言（窄窗不斷言另見 #27）。
    let mut h = Harness::new(100, 20);
    h.state.set_vim(false);
    assert!(!h.state.vim_enabled());
    assert_eq!(h.state.mode(), Mode::Normal);
    h.press(KeyCode::Char('?'));
    assert!(h.state.help_visible(), "vim off Normal ? must open help");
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
    assert!(!h.state.help_visible());
    assert_eq!(h.state.mode(), Mode::Normal);
    assert!(!h.state.vim_enabled());

    // 可達路徑：Visual 中 Ctrl-Alt-O 關 Vim（退回 Normal）後 `?` 仍可開啟。
    let mut r = Harness::new(80, 20);
    r.press(KeyCode::Char('v'));
    assert_eq!(r.state.mode(), Mode::Visual);
    r.press_with_mods(
        KeyCode::Char('o'),
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    );
    assert!(!r.state.vim_enabled());
    assert_eq!(r.state.mode(), Mode::Normal);
    r.press(KeyCode::Char('?'));
    assert!(
        r.state.help_visible(),
        "after vim toggle off, ? must still open help"
    );
    r.press(KeyCode::Esc);
    assert!(!r.state.help_visible());

    // Vim 關閉 + Visual 不可達：`set_vim(false)` 會退出 Visual，且 Vim 關閉後
    // `v` 不再進 Visual。此狀態沒有使用者路徑，依 #76 約定不鋪排、不新增 hook；
    // Vim-off 的標註已由上方 Normal 路徑的全寬視窗斷言釘住。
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
    assert_eq!(h.state.mode(), Mode::Visual);
    let anchor = h.state.selection().anchor;
    assert_eq!(anchor, Some((0, 0)));
    let cursor = h.state.cursor();
    assert_eq!(cursor, (1, 1));

    h.press(KeyCode::Char('?'));
    assert!(h.state.help_visible());
    // 開啟期間錨點與游標不動。
    assert_eq!(h.state.selection().anchor, anchor);
    assert_eq!(h.state.cursor(), cursor);
    h.render();
    let text = h.buffer_text();
    let compact: String = text.chars().filter(|c| *c != ' ').collect();
    assert!(
        compact.contains("選取保留"),
        "help must document selection preservation:\n{text}"
    );

    // Esc 關閉：模式/錨點/游標原位返回。
    h.press(KeyCode::Esc);
    assert!(!h.state.help_visible());
    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(h.state.selection().anchor, anchor);
    assert_eq!(h.state.cursor(), cursor);

    // `?` 關閉同樣保留。
    h.press(KeyCode::Char('?'));
    assert!(h.state.help_visible());
    h.press(KeyCode::Char('?'));
    assert!(!h.state.help_visible());
    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(h.state.selection().anchor, anchor);
    assert_eq!(h.state.cursor(), cursor);

    // `q` 關閉不離開主迴圈，同樣保留。
    h.press(KeyCode::Char('?'));
    assert!(h.state.help_visible());
    let quit = h.press(KeyCode::Char('q'));
    assert!(!quit, "q closing help must not quit main loop");
    assert!(!h.state.help_visible());
    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(h.state.selection().anchor, anchor);
    assert_eq!(h.state.cursor(), cursor);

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
    assert_eq!(h.state.mode(), Mode::Normal);
    let msg = h.state.status().unwrap_or_default().to_string();
    for want in [":w", ":e", ":q", ":wq", ":help", "set vim", "/"] {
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
    assert!(
        msg.contains(crate::format::SAVE_TARGET_REASON),
        "help must carry the save-target rule, got: {msg}"
    );
    h.render();
    let text = h.buffer_text();
    let compact: String = text.chars().filter(|c| *c != ' ').collect();
    // #129：格式清單放在訊息開頭，80 欄的狀態列就看得到前段；
    // 完整命令清單、存檔規則與 `?` 指引已在 `state.status()` 斷言。
    assert!(
        compact.contains("xlsx/xlsm/xltx"),
        "help must render the format list in the status bar:\n{text}"
    );

    // 一覽命令區列出存檔離開與開關設定（含搜尋走訪 n/N，沿 #20 故事 14）。
    let mut o = Harness::new(100, 90);
    o.press(KeyCode::Char('?'));
    assert!(o.state.help_visible());
    o.render();
    let otext = o.buffer_text();
    for want in [":w", ":e", ":q", ":wq", "set vim", "/"] {
        assert!(
            otext.contains(want),
            "help overlay command zone must list {want}:\n{otext}"
        );
    }
    // 開檔條目以動作名斷言，避免只靠 `:e` 子字串。
    let ocompact: String = otext.chars().filter(|c| *c != ' ').collect();
    assert!(
        ocompact.contains("開啟檔案"),
        "help overlay command zone must list :e open action:\n{otext}"
    );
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
    // #80 新增四個工作表命令後總行數超過 80，拉高終端機容納全量。
    let mut h = Harness::new(120, 90);
    h.press(KeyCode::Char('?'));
    assert!(h.state.help_visible());
    h.render();
    let text = h.buffer_text();
    // 雙重繪穩定（沿 #23 手法）。
    h.render();
    assert_eq!(text, h.buffer_text(), "help double render must be stable");
    let sep_rows: Vec<Vec<u16>> = h.pipe_columns();
    for (y, xs) in sep_rows.iter().enumerate() {
        assert_eq!(xs.len(), 3, "each content row has 3 separators (y={y})");
    }
    // 內容列：標頭 1 + 全部條目（群標題與一覽標題為獨立行，不含 `|`）。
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
    assert!(narrow.state.help_visible());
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
    assert!(wide.state.help_visible());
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
    h.place_cursor(3, 2);
    let wb = h.state.workbook_snapshot();
    let sheet = h.state.active_sheet();
    h.press(KeyCode::Char('?'));
    assert!(h.state.help_visible());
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
        compact(&bottom).contains("上個命中"),
        "short bottom must show the last help entry:\n{bottom}"
    );
    h.render();
    assert_eq!(bottom, h.buffer_text(), "short bottom stable");
    for _ in 0..5 {
        h.press(KeyCode::Char('j'));
    }
    h.render();
    assert_eq!(bottom, h.buffer_text(), "bottom clamp must stay");
    let max = h.state.help_scroll_limit();
    assert!(
        h.state.help_scroll() <= max,
        "scroll must be within max {max}"
    );
    h.resize(80, 30);
    h.render();
    let max2 = h.state.help_scroll_limit();
    assert!(h.state.help_scroll() <= max2);
    assert!(h.buffer_text().contains('|'));
    h.resize(80, 10);
    h.render();
    let max3 = h.state.help_scroll_limit();
    assert!(h.state.help_scroll() <= max3);
    assert!(h.buffer_text().contains('|'));
    assert_eq!(h.state.cursor(), (3, 2));
    assert_eq!(h.state.workbook_snapshot(), wb);
    assert_eq!(h.state.active_sheet(), sheet);
    assert!(h.state.is_dirty());
    h.press(KeyCode::Esc);
    assert!(!h.state.help_visible());
    assert_eq!(h.state.cursor(), (3, 2));
    h.press(KeyCode::Char('?'));
    assert_eq!(h.state.help_scroll(), 0);
    h.render();
    assert!(h.buffer_text().contains("hjkl"));
    h.press(KeyCode::Esc);

    // Visual 錨點保留（關閉後原選取）。
    let mut v = Harness::new(80, 10);
    v.press(KeyCode::Char('v'));
    v.press(KeyCode::Char('l'));
    let cursor = v.state.cursor();
    let anchor = v.state.selection().anchor;
    v.press(KeyCode::Char('?'));
    v.press(KeyCode::Char('j'));
    v.render();
    assert_eq!(v.state.cursor(), cursor);
    assert_eq!(v.state.selection().anchor, anchor);
    v.press(KeyCode::Esc);
    assert_eq!(v.state.mode(), Mode::Visual);
    assert_eq!(v.state.cursor(), cursor);
    assert_eq!(v.state.selection().anchor, anchor);
}

// ---- 公式速查覆蓋（F1） ----

#[test]
fn cheat_sheet_opens_and_closes_in_normal_visual_and_insert() {
    // #85：`F1` 在 Normal／Visual／Insert 都能開；`Esc`／`q`／`F1` 關閉後
    // 回到原模式，游標／錨點／編輯緩衝與文字游標原樣（開關只動覆蓋自己的
    // 可見旗標與捲動偏移）。
    let mut h = Harness::new(80, 20);
    h.place_cursor(3, 2);
    h.press(KeyCode::F(1));
    h.render();
    let open = h.buffer_text();
    assert!(
        compact(&open).contains(&compact("新手入口")),
        "Normal F1 must open the formula cheat sheet:\n{open}"
    );
    assert!(
        !open.contains("[N]"),
        "cheat sheet is a full-screen overlay over the status line:\n{open}"
    );
    h.press(KeyCode::Esc);
    h.render();
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor(), (3, 2));
    assert!(
        !compact(&h.buffer_text()).contains(&compact("新手入口")),
        "Esc must close the cheat sheet:\n{}",
        h.buffer_text()
    );
    assert!(h.buffer_text().contains("[N]"));
    // `q` 與 `F1` 同樣關閉且不離開主迴圈。
    h.press(KeyCode::F(1));
    assert!(
        !h.press(KeyCode::Char('q')),
        "q closing cheat sheet must not quit"
    );
    assert_eq!(h.state.mode(), Mode::Normal);
    h.press(KeyCode::F(1));
    assert!(
        !h.press(KeyCode::F(1)),
        "F1 closing cheat sheet must not quit"
    );
    assert_eq!(h.state.mode(), Mode::Normal);
    h.render();
    assert!(!compact(&h.buffer_text()).contains(&compact("新手入口")));

    // Visual：關閉後回到 Visual，游標與錨點保留。
    let mut v = Harness::new(80, 20);
    v.press(KeyCode::Char('v'));
    v.press(KeyCode::Char('l'));
    v.press(KeyCode::Char('j'));
    assert_eq!(v.state.mode(), Mode::Visual);
    let cursor = v.state.cursor();
    let anchor = v.state.selection().anchor;
    v.press(KeyCode::F(1));
    v.render();
    assert!(compact(&v.buffer_text()).contains(&compact("新手入口")));
    v.press(KeyCode::Char('q'));
    assert_eq!(v.state.mode(), Mode::Visual);
    assert_eq!(v.state.cursor(), cursor);
    assert_eq!(v.state.selection().anchor, anchor);
    v.render();
    assert!(!compact(&v.buffer_text()).contains(&compact("新手入口")));
    v.press(KeyCode::F(1));
    v.press(KeyCode::F(1));
    assert_eq!(v.state.mode(), Mode::Visual);
    assert_eq!(v.state.cursor(), cursor);
    assert_eq!(v.state.selection().anchor, anchor);

    // Insert：`F1` 不把按鍵打進緩衝；`Esc` 只關覆蓋、不取消編輯。
    let mut ins = Harness::new(80, 20);
    ins.press(KeyCode::Char('i'));
    type_str(&mut ins, "=SUM(");
    ins.press(KeyCode::Left);
    let text_before = editing(&ins.state).text();
    let cursor_before = editing(&ins.state).cursor();
    ins.press(KeyCode::F(1));
    ins.render();
    assert!(compact(&ins.buffer_text()).contains(&compact("新手入口")));
    assert_eq!(editing(&ins.state).text(), text_before);
    assert_eq!(editing(&ins.state).cursor(), cursor_before);
    ins.press(KeyCode::Esc);
    assert_eq!(
        ins.state.mode(),
        Mode::Insert,
        "Esc must not cancel the edit"
    );
    assert_eq!(editing(&ins.state).text(), text_before);
    assert_eq!(editing(&ins.state).cursor(), cursor_before);
    ins.render();
    assert!(!compact(&ins.buffer_text()).contains(&compact("新手入口")));
    // `q`／`F1` 關閉同樣不落字。
    for closer in [KeyCode::Char('q'), KeyCode::F(1)] {
        ins.press(KeyCode::F(1));
        assert_eq!(editing(&ins.state).text(), text_before);
        ins.press(closer);
        assert_eq!(ins.state.mode(), Mode::Insert);
        assert_eq!(editing(&ins.state).text(), text_before);
        assert_eq!(editing(&ins.state).cursor(), cursor_before);
    }
    // 覆蓋關閉後編輯照常：`Esc` 取消、回 Normal。
    ins.press(KeyCode::Esc);
    assert_eq!(ins.state.mode(), Mode::Normal);
}

#[test]
fn cheat_sheet_scrolls_with_keys_and_clamps_at_ends() {
    // #85：j/k/方向鍵逐列、Ctrl-D/U 與 PageDown/PageUp 半頁；頂底夾取、
    // 重繪穩定、resize 後重夾取不 panic。
    let mut h = Harness::new(80, 10);
    h.press(KeyCode::F(1));
    h.render();
    let top = h.buffer_text();
    h.render();
    assert_eq!(top, h.buffer_text(), "double render must be stable");
    assert!(
        compact(&top).contains(&compact("新手入口")),
        "top must show the beginner line:\n{top}"
    );
    h.press(KeyCode::Char('j'));
    h.render();
    assert_ne!(top, h.buffer_text(), "j must scroll one line");
    h.press(KeyCode::Char('k'));
    h.render();
    assert_eq!(top, h.buffer_text(), "k must scroll back");
    h.press(KeyCode::Down);
    h.render();
    assert_ne!(top, h.buffer_text(), "Down must scroll one line");
    h.press(KeyCode::Up);
    h.render();
    assert_eq!(top, h.buffer_text(), "Up must scroll back");
    h.press_with_mods(KeyCode::Char('d'), KeyModifiers::CONTROL);
    h.render();
    assert_ne!(top, h.buffer_text(), "Ctrl-D must half-page scroll");
    h.press_with_mods(KeyCode::Char('u'), KeyModifiers::CONTROL);
    h.render();
    assert_eq!(top, h.buffer_text(), "Ctrl-U must scroll back");
    h.press(KeyCode::PageDown);
    h.render();
    assert_ne!(top, h.buffer_text(), "PageDown must half-page scroll");
    h.press(KeyCode::PageUp);
    h.render();
    assert_eq!(top, h.buffer_text(), "PageUp must scroll back");
    // 頂部夾取：再往上一律停在頂。
    for _ in 0..50 {
        h.press(KeyCode::Char('k'));
        h.press(KeyCode::Up);
    }
    h.render();
    assert_eq!(top, h.buffer_text(), "top clamp must stay");
    // 底部夾取：捲到最後一行（最後一個錯誤代碼）後再往下仍穩定。
    for _ in 0..500 {
        h.press(KeyCode::Char('j'));
    }
    h.render();
    let bottom = h.buffer_text();
    let bottom_compact = compact(&bottom);
    assert!(
        bottom_compact.contains("#REF!")
            && bottom_compact.contains(&compact("參照的儲存格或工作表已不存在。")),
        "bottom must show the last error line:\n{bottom}"
    );
    h.render();
    assert_eq!(
        bottom,
        h.buffer_text(),
        "bottom double render must be stable"
    );
    h.press(KeyCode::Char('j'));
    h.press(KeyCode::Down);
    h.render();
    assert_eq!(bottom, h.buffer_text(), "bottom clamp must stay");
    // 放大後重夾取（不 panic），再縮小重夾取。
    h.resize(80, 30);
    h.render();
    assert!(
        compact(&h.buffer_text()).contains(&compact("參照語法")),
        "enlarged cheat sheet must render:\n{}",
        h.buffer_text()
    );
    h.resize(80, 10);
    h.render();
    assert!(
        compact(&h.buffer_text()).contains(&compact("參照語法")),
        "shrunk cheat sheet must reclamp and render:\n{}",
        h.buffer_text()
    );
    h.press(KeyCode::Char('k'));
    h.render();
    assert_ne!(bottom, h.buffer_text(), "k must still scroll after resize");
}

#[test]
fn cheat_sheet_screen_shows_functions_references_operators_and_error_codes() {
    // 100×40 容納全部內容：函數表、參照語法、運算子優先序、5 個錯誤代碼。
    // 10 個函數的簽名與說明由公式模組的單元測試逐項釘住。
    let mut h = Harness::new(100, 40);
    h.press(KeyCode::F(1));
    h.render();
    let text = h.buffer_text();
    let c = compact(&text);
    for want in [
        "新手入口：i 進編輯、= 起頭即公式、Enter 確認。",
        "函數（10 個，名稱大小寫無關）：",
        "SUM(數值…)",
        "AVERAGE(數值…)",
        "IF(條件, 成立值, [不成立值])",
        "參照語法：",
        "A1:B2",
        "$A$1",
        "Sheet1!A1",
        "'My Sheet'!A1",
        "運算子優先序（高到低）：",
        "%",
        "^",
        "&",
        "比較",
        "錯誤代碼（5 個）：",
        "#DIV/0!",
        "除數為 0，不能相除。",
        "#CIRC!",
        "循環參照到自己",
        "#NAME?",
        "不支援的名稱",
        "#VALUE!",
        "語法或型別錯誤",
        "#REF!",
        "參照的儲存格或工作表已不存在。",
    ] {
        assert!(
            c.contains(&compact(want)),
            "cheat sheet must show {want:?}:\n{text}"
        );
    }
    assert!(
        !text.contains("[N]"),
        "cheat sheet must cover the status line:\n{text}"
    );
    assert!(
        !text.contains("按 F1"),
        "inside the cheat sheet F1 closes it, so no error copy may point there:\n{text}"
    );
}

#[test]
fn cheat_sheet_ignores_other_keys_and_paste() {
    // #85：開著時只認關閉與捲動鍵；其餘按鍵（含 `?`、`i`、`x`）與貼上
    // 一律忽略，不改模式／游標／活頁簿，也不離開。
    let mut h = Harness::new(80, 20);
    h.place_cursor(2, 3);
    h.press(KeyCode::F(1));
    h.render();
    let open = h.buffer_text();
    for code in [
        KeyCode::Char('i'),
        KeyCode::Char('x'),
        KeyCode::Char('?'),
        KeyCode::Char('l'),
        KeyCode::Char('v'),
        KeyCode::Char('u'),
        KeyCode::Char('G'),
        KeyCode::Enter,
    ] {
        h.press(code);
    }
    h.paste("abc");
    h.render();
    assert_eq!(
        open,
        h.buffer_text(),
        "ignored keys and paste must not change the cheat sheet"
    );
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor(), (2, 3));
    assert!(
        !h.state.help_visible(),
        "? must not open the keybinding directory over the cheat sheet"
    );
    assert!(!h.state.is_dirty());
    h.press(KeyCode::Esc);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor(), (2, 3));

    // Insert 開的速查同樣忽略貼上：緩衝與文字游標不動。
    let mut ins = Harness::new(80, 20);
    ins.press(KeyCode::Char('i'));
    type_str(&mut ins, "ab");
    let text = editing(&ins.state).text();
    let cursor = editing(&ins.state).cursor();
    ins.press(KeyCode::F(1));
    ins.paste("XY");
    assert_eq!(editing(&ins.state).text(), text);
    assert_eq!(editing(&ins.state).cursor(), cursor);
    ins.press(KeyCode::Esc);
    assert_eq!(ins.state.mode(), Mode::Insert);
}

#[test]
fn cheat_sheet_80x10_close_clears_first_frame_without_remnants() {
    // #85：80×10 矮窗不 panic；關閉覆蓋後首幀全量重繪，不留速查文字與
    // 寬字元尾格殘影（`render_frame` 的 `was_overlay` 涵蓋兩個覆蓋）。
    let mut h = Harness::new(80, 10);
    put_text(&mut h, 1, 0, "你");
    h.press(KeyCode::F(1));
    h.render();
    let open = h.buffer_text();
    assert!(
        compact(&open).contains(&compact("新手入口")),
        "80x10 must render the cheat sheet:\n{open}"
    );
    assert!(
        compact(&open).contains(&compact("公式速查")),
        "block title must name 公式速查:\n{open}"
    );
    // 矮窗捲到底不 panic。
    for _ in 0..100 {
        h.press(KeyCode::Char('j'));
    }
    h.render();
    assert!(
        compact(&h.buffer_text()).contains("#REF!"),
        "80x10 scroll must reach the last error code:\n{}",
        h.buffer_text()
    );
    h.press(KeyCode::Esc);
    h.render();
    let text = h.buffer_text();

    // 獨立基準：同尺寸、同狀態的乾淨 harness 首幀；殘影會使兩者不同。
    let mut baseline = Harness::new(80, 10);
    put_text(&mut baseline, 1, 0, "你");
    baseline.render();
    assert_eq!(
        text,
        baseline.buffer_text(),
        "first frame after closing the cheat sheet must be fully repainted:\n{text}"
    );
    let c = compact(&text);
    for remnant in ["公式速查", "新手入口", "AVERAGE", "錯誤代碼"] {
        assert!(
            !c.contains(&compact(remnant)),
            "first frame after closing must not keep {remnant:?}:\n{text}"
        );
    }
    assert!(
        text.contains("[N]"),
        "restored frame must show the status line:\n{text}"
    );
}

#[test]
fn cheat_sheet_open_discards_pending_count() {
    // #81 review：開速查要清待定數字；否則 `3 F1 Esc j` 會把 3 帶回來移動 3 列。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('3'));
    h.press(KeyCode::F(1));
    h.render();
    assert!(
        compact(&h.buffer_text()).contains(&compact("新手入口")),
        "F1 must open the cheat sheet"
    );
    h.press(KeyCode::Esc);
    h.press(KeyCode::Char('j'));
    assert_eq!(
        h.state.cursor(),
        (1, 0),
        "pending 3 must not survive opening the cheat sheet"
    );
}

#[test]
fn cheat_sheet_open_discards_g_r_c_prefix() {
    // #81 review：`r` 前綴不得穿過速查；回來按 `i` 要進 Insert，不是插入列。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('r'));
    h.press(KeyCode::F(1));
    h.render();
    assert!(
        compact(&h.buffer_text()).contains(&compact("新手入口")),
        "F1 must open the cheat sheet"
    );
    h.press(KeyCode::Esc);
    h.render();
    assert!(
        !compact(&h.buffer_text()).contains(&compact("新手入口")),
        "Esc must close the cheat sheet"
    );
    h.press(KeyCode::Char('i'));
    assert_eq!(
        h.state.mode(),
        Mode::Insert,
        "the r prefix must not survive opening the cheat sheet"
    );
    assert_eq!(h.state.cursor(), (0, 0), "no row may be inserted");
}

#[test]
fn cheat_sheet_only_accepts_the_spec_keys() {
    // #81 review（spec）：開著時只認小寫 `q`/`j`/`k` 與 Ctrl-小寫 `d`/`u`；
    // 大寫與 Shift 修飾一律忽略，不關閉也不捲動。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::F(1));
    h.render();
    let open = h.buffer_text();
    for (code, mods) in [
        (KeyCode::Char('Q'), KeyModifiers::SHIFT),
        (KeyCode::Char('J'), KeyModifiers::SHIFT),
        (KeyCode::Char('K'), KeyModifiers::SHIFT),
        (
            KeyCode::Char('D'),
            KeyModifiers::CONTROL | KeyModifiers::SHIFT,
        ),
    ] {
        assert!(!h.press_with_mods(code, mods), "{code:?} must not quit");
    }
    h.render();
    assert_eq!(
        open,
        h.buffer_text(),
        "uppercase and shift-modified keys must neither close nor scroll the cheat sheet"
    );
    assert!(
        compact(&h.buffer_text()).contains(&compact("公式速查")),
        "the cheat sheet must still be open"
    );
    // 對照：小寫鍵仍有效（`j` 捲動、`q` 關閉）。
    h.press(KeyCode::Char('j'));
    h.render();
    assert_ne!(open, h.buffer_text(), "lowercase j must still scroll");
    h.press(KeyCode::Char('q'));
    h.render();
    assert!(
        !compact(&h.buffer_text()).contains(&compact("新手入口")),
        "lowercase q must still close"
    );
}

#[test]
fn f1_ignored_in_cmdline_search_and_while_help_overlay_visible() {
    // #85：命令列／搜尋輸入時 `F1` 不開（維持既有輸入模式）。`?` 一覽
    // 開著時 `F1` 刻意被忽略：一覽的契約是只認自己的關閉與捲動鍵，其餘
    // 鍵一律忽略；所以 `F1` 既不開速查也不關一覽。這是決策，不是漏接。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char(':'));
    assert_eq!(h.state.mode(), Mode::CommandLine);
    h.press(KeyCode::F(1));
    h.render();
    assert_eq!(h.state.mode(), Mode::CommandLine);
    assert!(!compact(&h.buffer_text()).contains(&compact("新手入口")));
    assert_eq!(h.state.cmdline_text(), "");
    h.press(KeyCode::Esc);

    h.press(KeyCode::Char('/'));
    assert_eq!(h.state.mode(), Mode::Search);
    h.press(KeyCode::F(1));
    h.render();
    assert_eq!(h.state.mode(), Mode::Search);
    assert!(!compact(&h.buffer_text()).contains(&compact("新手入口")));
    h.press(KeyCode::Esc);

    h.press(KeyCode::Char('?'));
    assert!(h.state.help_visible());
    h.press(KeyCode::F(1));
    h.render();
    assert!(h.state.help_visible(), "F1 must not close the ? overlay");
    let text = h.buffer_text();
    assert!(
        compact(&text).contains(&compact(crate::vim::HELP_TITLE)),
        "? overlay must stay on screen:\n{text}"
    );
    assert!(!compact(&text).contains(&compact("新手入口")));
    h.press(KeyCode::Char('?'));
    assert!(!h.state.help_visible());
}

#[test]
fn help_overlay_lists_f1_formula_cheat_sheet_entry() {
    // #85：按鍵綁定一覽的全域群補上恰好一條 `F1` 公式速查條目（文案不
    // 撐開欄寬；總行數與對齊由既有測試自動跟著目錄長度走）。
    let f1: Vec<_> = crate::vim::help_entries()
        .iter()
        .filter(|entry| entry.key == "F1")
        .collect();
    assert_eq!(f1.len(), 1, "directory must have exactly one F1 entry");
    assert_eq!(f1[0].group, "全域");
    assert_eq!(f1[0].action, "公式速查");
    assert!(
        f1[0].desc.contains("公式速查"),
        "F1 desc must name the feature, not just say it is an overlay: {:?}",
        f1[0].desc
    );

    let mut h = Harness::new(120, 90);
    h.press(KeyCode::Char('?'));
    assert!(h.state.help_visible());
    h.render();
    let text = h.buffer_text();
    let c = compact(&text);
    assert!(
        c.contains(&compact("F1 | 公式速查")),
        "help overlay must list the F1 公式速查 entry:\n{text}"
    );
    assert!(
        c.contains(&compact("開關公式速查覆蓋")),
        "F1 entry must describe the formula cheat sheet:\n{text}"
    );
}

#[test]
fn help_overlay_describes_visual_paste_target() {
    // #101：按鍵一覽 `p` 的 desc 與實作同批更新（key 不變）。
    let p: Vec<_> = crate::vim::help_entries()
        .iter()
        .filter(|entry| entry.key == "p")
        .collect();
    assert_eq!(p.len(), 1, "directory must have exactly one p entry");
    assert_eq!(p[0].group, "Visual 與剪貼結構");
    assert_eq!(p[0].action, "貼上");
    assert_eq!(p[0].desc, "Visual 貼滿選取，Normal 對齊游標");

    let mut h = Harness::new(120, 90);
    h.press(KeyCode::Char('?'));
    assert!(h.state.help_visible());
    h.render();
    let text = h.buffer_text();
    assert!(
        compact(&text).contains(&compact("Visual 貼滿選取，Normal 對齊游標")),
        "help overlay must describe the new paste target:\n{text}"
    );
}

// ---- 欄寬推移與溢出顯示 ----

#[test]
fn widen_col_shrinks_visible_count_by_width_budget() {
    // 加寬→同畫面容納欄數變少（寬度預算制，Q1/Q3）。
    let mut h = Harness::new(80, 20);
    h.render();
    let base = h.state.viewport().cols;
    assert!(base >= 3, "need baseline cols, got {base}");
    // 游標欄加寬 40 次（無上限，ADR-0003）：12 + 40 = 52。
    h.place_cursor(h.state.cursor().0, 0);
    for _ in 0..40 {
        h.state.widen_col();
    }
    assert_eq!(h.state.col_width(0), 52);
    h.render();
    let narrowed = h.state.viewport().cols;
    assert!(
        narrowed < base,
        "widen to 52 must shrink visible cols: {base} -> {narrowed}"
    );
    // 游標仍可見（左錨定，Q6）。
    assert_eq!(h.state.viewport().left, 0);
    assert!(h.state.cursor().1 < h.state.viewport().left + narrowed);
}

#[test]
fn narrow_col_fills_right_columns_by_width_budget() {
    // 收窄→右側畫面外新欄補進來（Q2/Q3），非僅最右欄左移。
    let mut h = Harness::new(80, 20);
    h.render();
    let base = h.state.viewport().cols;
    let base_left = h.state.viewport().left;
    h.place_cursor(h.state.cursor().0, 0);
    for _ in 0..20 {
        h.state.narrow_col();
    }
    assert_eq!(h.state.col_width(0), 4);
    h.render();
    let grown = h.state.viewport().cols;
    assert!(
        grown > base,
        "narrow to 4 must grow visible cols: {base} -> {grown}"
    );
    // 左錨定：left 不動，end_col 右移補欄。
    assert_eq!(h.state.viewport().left, base_left);
    assert!(h.state.viewport().left + grown > base_left + base);
}

#[test]
fn spill_empty_right_shows_continuation_in_buffer() {
    // ADR-0003 溢出：A1 超寬 21，B/C 空、D 有值 → B 出現後續。
    let mut h = Harness::new(100, 20);
    put_text(&mut h, 0, 0, "hello world long text");
    put_text(&mut h, 0, 3, "D");
    h.place_cursor(2, 0);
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
    h.place_cursor(2, 0);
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
    h.status_rows().join("\n")
}

// ---- 公式列顯示 ----

#[test]
fn formula_line_shows_cursor_cell_formula_verbatim() {
    // #83：Normal 時狀態區第 2 列是游標格的公式原文（`$`、表前綴、空白照原文）；
    // 第 1 列格式不變，第 3 列留白給 #84。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "= Sheet1!$A$1 + $B$2");
    h.render();
    let rows = h.status_rows();
    assert_eq!(
        rows[1],
        "= Sheet1!$A$1 + $B$2",
        "formula line must show the raw formula:\n{}",
        h.buffer_text()
    );
    assert_eq!(
        rows[0], "[N][vim:on] Sheet1!A1 [1/1]",
        "status row 1 must stay byte-identical"
    );
    assert_eq!(rows[2], "", "hint line stays blank until #84");
}

#[test]
fn formula_line_blank_for_non_formula_cell() {
    // #83：非公式格留空——把值畫上公式列會讓值假裝成公式；游標移過去時
    // 前一個公式格的原文不再留在第 2 列。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "=1+1");
    put_text(&mut h, 0, 1, "hello");
    h.render();
    assert_eq!(h.status_rows()[1], "=1+1", "A1 shows A1's formula");
    h.press(KeyCode::Char('l'));
    h.render();
    assert_eq!(
        h.status_rows()[1],
        "",
        "non-formula cell must leave the formula line blank:\n{}",
        h.buffer_text()
    );
}

#[test]
fn formula_line_blank_in_insert_and_returns_after_cancel() {
    // #83：Insert ⇔ 編輯器 Some；即使游標格有公式，公式列也留空。取消後
    // 回到 Normal 原位顯示同一份原文，格內容不因唯讀呈現而變動。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "=SUM($A$1:B2)");
    h.press(KeyCode::Char('i'));
    assert_eq!(h.state.mode(), Mode::Insert);
    assert_eq!(editing(&h.state).text(), "=SUM($A$1:B2)");
    h.render();
    assert_eq!(
        h.status_rows()[1],
        "",
        "Insert must leave the formula line blank:\n{}",
        h.buffer_text()
    );
    h.press(KeyCode::Esc);
    h.render();
    let rows = h.status_rows();
    assert_eq!(rows[1], "=SUM($A$1:B2)", "cancel restores the formula line");
    assert!(
        rows[0].starts_with("[N]"),
        "cancel returns to Normal:\n{}",
        h.buffer_text()
    );
    assert_eq!(
        h.state.formula_text(0, 0).as_deref(),
        Some("=SUM($A$1:B2)"),
        "read-only formula line must not touch cell content"
    );
}

#[test]
fn formula_line_blank_in_cmdline_and_search_input() {
    // #83：命令列／搜尋輸入時公式列空白（輸入列只佔第 1 列）。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "=A1+1");
    h.press(KeyCode::Char(':'));
    h.render();
    assert_eq!(
        h.status_rows()[1],
        "",
        "cmdline input must blank the formula line:\n{}",
        h.buffer_text()
    );
    h.press(KeyCode::Esc);
    h.press(KeyCode::Char('/'));
    h.render();
    assert_eq!(
        h.status_rows()[1],
        "",
        "search input must blank the formula line:\n{}",
        h.buffer_text()
    );
}

#[test]
fn formula_line_follows_visual_cursor_cell() {
    // #83：Visual 下公式列跟著游標格變（錨點不動）。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "=1+1");
    put_cell(&mut h, 0, 1, "=2+2");
    h.press(KeyCode::Char('v'));
    h.render();
    assert_eq!(
        h.status_rows()[1],
        "=1+1",
        "Visual at A1 shows A1's formula"
    );
    h.press(KeyCode::Char('l'));
    h.render();
    let rows = h.status_rows();
    assert_eq!(
        rows[1],
        "=2+2",
        "formula line must follow the Visual cursor cell:\n{}",
        h.buffer_text()
    );
    assert!(
        rows[0].contains("A1:B1"),
        "row 1 still shows the Visual range:\n{}",
        h.buffer_text()
    );
}

#[test]
fn formula_line_truncates_at_80_and_60_columns_without_wrapping() {
    // #83：窄窗只截斷單行、不換行、不 panic；80／60 欄皆取前 N 個顯示欄，
    // 尾端不得溢到第 3 列。
    let formula = "=SUM(Sheet1!$A$1:$A$9,Sheet1!$B$2:$B$9,Sheet1!$C$4:$C$9,\
                   Sheet1!$D$5:$D$9,Sheet1!$E$6:$E$9,ZZTAIL)";
    for width in [80u16, 60u16] {
        let mut h = Harness::new(width, 20);
        put_cell(&mut h, 0, 0, formula);
        h.render();
        let rows = h.status_rows();
        assert_eq!(
            rows[1],
            &formula[..width as usize],
            "{width}-column formula line must truncate to the first {width} columns:\n{}",
            h.buffer_text()
        );
        assert_eq!(
            rows[2],
            "",
            "{width}-column formula line must not wrap into the hint row:\n{}",
            h.buffer_text()
        );
        assert!(
            !rows[1].contains("ZZTAIL"),
            "{width}-column formula line must not spill:\n{}",
            h.buffer_text()
        );
    }
}

#[test]
fn error_cell_formula_line_shows_plain_reason_for_each_code() {
    // #82：游標在錯誤格上時，狀態區第 2 列以白話原因取代公式原文。五種
    // 錯誤都由使用者可打出的公式產生（Insert 輸入，不是直接鋪錯誤值）。
    // 每個代碼各用一個新 harness：首幀從空白渲染，避開寬字元跨幀殘影。
    const SUPPORTED: &str = "SUM、AVERAGE、MIN、MAX、COUNT、COUNTA、IF、AND、OR、NOT";
    let mut reasons = Vec::new();
    for (formula, code, detail, lists_supported) in [
        ("=SUMIF(B1:B2)", "#NAME?", "SUMIF", true),
        ("=1+", "#VALUE!", "語法", false),
        ("=1/0", "#DIV/0!", "除數", false),
        ("=Missing!A1", "#REF!", "參照", false),
        ("=A1", "#CIRC!", "循環", false),
    ] {
        let mut h = Harness::new(120, 20);
        edit_commit(&mut h, 0, 0, formula);
        h.render();
        let rows = h.status_rows();
        // 寬字元在 buffer 佔 2 格（延續格為空白）；CJK 原因壓掉空白再比對。
        let row2 = compact(&rows[1]);
        assert_eq!(
            compact(&rows[0]),
            format!("[N][vim:on]Sheet1!A1[1/1]公式錯誤{code}[+]"),
            "row 1 must keep the existing status format for {formula}:\n{}",
            h.buffer_text()
        );
        assert!(
            rows[1].starts_with(code),
            "row 2 must lead with {code} for {formula}, got {:?}\n{}",
            rows[1],
            h.buffer_text()
        );
        assert!(
            row2.contains(detail),
            "row 2 must explain {code} with {detail:?}, got {:?}\n{}",
            rows[1],
            h.buffer_text()
        );
        assert_ne!(
            rows[1], formula,
            "error cell must not show the raw formula on row 2"
        );
        if lists_supported {
            assert!(
                row2.contains(SUPPORTED),
                "row 2 must list all supported functions, got {:?}\n{}",
                rows[1],
                h.buffer_text()
            );
        }
        assert_eq!(
            rows[2],
            "",
            "hint row stays blank until #84:\n{}",
            h.buffer_text()
        );
        reasons.push(row2);
    }
    reasons.sort();
    reasons.dedup();
    assert_eq!(
        reasons.len(),
        5,
        "each error code needs its own reason, got {reasons:?}"
    );
}

#[test]
fn error_cell_formula_line_names_a_bare_identifier_and_lists_supported_functions() {
    // #81 review：`=FOO` 的裸名要出現在第 2 列，並附支援清單；用使用者可達的
    // Insert 編輯 + Enter，不直接鋪錯誤值。
    const SUPPORTED: &str = "SUM、AVERAGE、MIN、MAX、COUNT、COUNTA、IF、AND、OR、NOT";
    let mut h = Harness::new(120, 20);
    edit_commit(&mut h, 0, 0, "=FOO");
    h.render();
    let rows = h.status_rows();
    let row2 = compact(&rows[1]);
    assert!(
        row2.contains("FOO"),
        "bare identifier must be named on row 2, got {:?}\n{}",
        rows[1],
        h.buffer_text()
    );
    assert!(
        row2.contains(SUPPORTED),
        "row 2 must list all supported functions, got {:?}\n{}",
        rows[1],
        h.buffer_text()
    );
}

#[test]
fn value_error_formula_line_keeps_the_f1_pointer() {
    // #81 review：`#VALUE!` 的 F1 指路只屬於公式列；速查內的同一句不得有它
    // （速查開著時按 F1 會關掉速查）。
    let mut h = Harness::new(120, 20);
    edit_commit(&mut h, 0, 0, "=1+");
    h.render();
    assert!(
        h.status_rows()[1].contains("按 F1 開公式速查看語法"),
        "the formula line keeps the pointer to the cheat sheet:\n{}",
        h.buffer_text()
    );
}

#[test]
fn formula_line_returns_to_raw_formula_after_leaving_error_cell() {
    // #82：錯誤格第 2 列是原因；移到正常公式格回到原文。
    let mut h = Harness::new(120, 20);
    edit_commit(&mut h, 0, 0, "=1/0");
    h.render();
    assert!(
        h.status_rows()[1].starts_with("#DIV/0!"),
        "error cell must show its reason on row 2:\n{}",
        h.buffer_text()
    );
    edit_commit(&mut h, 0, 1, "=SUM(1,2)");
    h.render();
    assert_eq!(
        h.status_rows()[1],
        "=SUM(1,2)",
        "normal formula cell must show the raw formula again:\n{}",
        h.buffer_text()
    );
    h.press(KeyCode::Char('h'));
    h.render();
    assert!(
        h.status_rows()[1].starts_with("#DIV/0!"),
        "error reason must come back with the cursor:\n{}",
        h.buffer_text()
    );
}

// ---- 提示列（函式簽名與參照語法） ----

#[test]
fn hint_line_lists_every_table_function_after_equals_in_insert() {
    // #84：Insert 輸入 `=` 後，狀態區第 3 列（公式提示列）列出函數表的 10 個
    // 函數與 `F1` 速查指路；清單取自函數表，不是第二份手寫清單。
    let mut h = Harness::new(120, 20);
    h.press(KeyCode::Char('i'));
    h.press(KeyCode::Char('='));
    h.render();
    let rows = h.status_rows();
    assert_eq!(
        rows[0],
        "[I][vim:on] Sheet1!A1 [1/1]",
        "status row 1 must stay byte-identical:\n{}",
        h.buffer_text()
    );
    assert_eq!(
        rows[1],
        "",
        "Insert leaves the formula line blank (#83):\n{}",
        h.buffer_text()
    );
    let hint = compact(&rows[2]);
    for spec in crate::formula::functions() {
        assert!(
            hint.contains(spec.name),
            "the hint line must list {} from the function table, got {:?}\n{}",
            spec.name,
            rows[2],
            h.buffer_text()
        );
    }
    assert!(
        hint.contains("F1速查"),
        "the function list must point at the F1 cheat sheet, got {:?}\n{}",
        rows[2],
        h.buffer_text()
    );
}

#[test]
fn hint_line_shows_the_open_functions_signature_and_summary() {
    // #84：游標落在 `SUM(` 的引數範圍內 → 第 3 列是該函數的簽名與一句說明，
    // 兩者都取自函數表。
    let mut h = Harness::new(120, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "=SUM(");
    h.render();
    let spec = crate::formula::function("SUM").expect("SUM must be in the table");
    let hint = compact(&h.status_rows()[2]);
    assert!(
        hint.contains(spec.signature),
        "the hint line must show SUM's signature {:?}, got {:?}\n{}",
        spec.signature,
        h.status_rows()[2],
        h.buffer_text()
    );
    assert!(
        hint.contains(spec.summary),
        "the hint line must show SUM's summary {:?}, got {:?}\n{}",
        spec.summary,
        h.status_rows()[2],
        h.buffer_text()
    );
}

#[test]
fn hint_line_stops_showing_a_signature_after_the_cursor_leaves_the_call() {
    // #84：三段只看文字游標前。`=SUM(A1)` 游標在引數內是簽名；Home 移到
    // `=` 前變函數清單；End 回到 `)` 後（括號已閉合）變參照摘要；方向鍵
    // 再把游標移回前綴，提示即時跟著變。
    let mut h = Harness::new(120, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "=SUM(A1)");
    h.render();
    let sum = crate::formula::function("SUM").expect("SUM must be in the table");
    assert!(
        !compact(&h.status_rows()[2]).contains(sum.signature),
        "the closing `)` is behind the cursor, so this is not an open call:\n{}",
        h.buffer_text()
    );
    h.press(KeyCode::Left);
    h.render();
    assert!(
        compact(&h.status_rows()[2]).contains(sum.signature),
        "cursor inside the call must show SUM's signature:\n{}",
        h.buffer_text()
    );

    h.press(KeyCode::Home);
    h.render();
    let before_equals = compact(&h.status_rows()[2]);
    assert!(
        !before_equals.contains(sum.signature),
        "cursor before `=` must not show SUM's signature:\n{}",
        h.buffer_text()
    );
    for spec in crate::formula::functions() {
        assert!(
            before_equals.contains(spec.name),
            "cursor before `=` must fall back to the function list, missing {}:\n{}",
            spec.name,
            h.buffer_text()
        );
    }

    h.press(KeyCode::End);
    h.render();
    let after_close = h.status_rows()[2].clone();
    assert!(
        !compact(&after_close).contains(sum.signature),
        "cursor after `)` must not show SUM's signature:\n{}",
        h.buffer_text()
    );
    for fact in [":", "$", "Sheet1!"] {
        assert!(
            after_close.contains(fact),
            "cursor after a closed call must show the reference summary ({fact:?}), got {:?}\n{}",
            after_close,
            h.buffer_text()
        );
    }

    for _ in 0..5 {
        h.press(KeyCode::Left);
    }
    h.render();
    assert!(
        compact(&h.status_rows()[2]).contains("SUM"),
        "moving the text cursor back into the name must show the function list:\n{}",
        h.buffer_text()
    );
    assert!(
        !compact(&h.status_rows()[2]).contains(sum.signature),
        "a name prefix is not an open call:\n{}",
        h.buffer_text()
    );
}

#[test]
fn hint_line_shows_reference_syntax_for_formulas_outside_a_call() {
    // #84：有 `=` 但沒有函數呼叫（`=A1+`）→ 參照語法摘要：範圍、`$`、跨表。
    let mut h = Harness::new(120, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "=A1+");
    h.render();
    let hint = h.status_rows()[2].clone();
    for fact in [":", "$", "Sheet1!"] {
        assert!(
            hint.contains(fact),
            "the reference summary must mention {fact:?}, got {:?}\n{}",
            hint,
            h.buffer_text()
        );
    }
    assert!(
        !compact(&hint).contains("AVERAGE"),
        "a formula outside a call must not show the whole function list:\n{hint}"
    );
}

#[test]
fn hint_line_blanks_outside_formula_editing() {
    // #84：提示只在 Insert＋`=` 起頭的編輯中出現；Normal／Visual、非公式
    // 文字與命令列／搜尋輸入都留白。
    let mut h = Harness::new(120, 20);
    put_cell(&mut h, 0, 0, "=SUM(1)");
    h.render();
    assert_eq!(
        h.status_rows()[2],
        "",
        "Normal must leave the hint line blank:\n{}",
        h.buffer_text()
    );

    h.press(KeyCode::Char('v'));
    h.render();
    assert_eq!(
        h.status_rows()[2],
        "",
        "Visual must leave the hint line blank:\n{}",
        h.buffer_text()
    );
    h.press(KeyCode::Esc);

    h.press(KeyCode::Char('i'));
    type_str(&mut h, "hello");
    h.render();
    assert_eq!(
        h.status_rows()[2],
        "",
        "editing plain text must leave the hint line blank:\n{}",
        h.buffer_text()
    );
    h.press(KeyCode::Esc);

    h.press(KeyCode::Char(':'));
    h.render();
    assert_eq!(
        h.status_rows()[2],
        "",
        "cmdline input must leave the hint line blank:\n{}",
        h.buffer_text()
    );
    h.press(KeyCode::Esc);

    h.press(KeyCode::Char('/'));
    h.render();
    assert_eq!(
        h.status_rows()[2],
        "",
        "search input must leave the hint line blank:\n{}",
        h.buffer_text()
    );
}

#[test]
fn hint_line_appears_for_pasted_formula_text() {
    // #84：貼上走編輯器緩衝，不需額外接線；`=` 起頭的貼上同樣出提示。
    let mut h = Harness::new(120, 20);
    h.press(KeyCode::Char('i'));
    h.paste("=SUM(");
    h.render();
    let sum = crate::formula::function("SUM").expect("SUM must be in the table");
    assert!(
        compact(&h.status_rows()[2]).contains(sum.signature),
        "pasted `=SUM(` must show SUM's signature:\n{}",
        h.buffer_text()
    );

    // 清掉後只貼 `=`：回到函數清單段。
    h.press(KeyCode::Home);
    for _ in 0..5 {
        h.press(KeyCode::Delete);
    }
    h.paste("=");
    h.render();
    let hint = compact(&h.status_rows()[2]);
    for spec in crate::formula::functions() {
        assert!(
            hint.contains(spec.name),
            "pasted `=` must list {}:\n{}",
            spec.name,
            h.buffer_text()
        );
    }
}

#[test]
fn hint_line_blanks_after_enter_and_esc_end_the_edit() {
    // #84：Enter 確認或 Esc 取消後回到 Normal，第 3 列空白。
    for key in [KeyCode::Enter, KeyCode::Esc] {
        let mut h = Harness::new(120, 20);
        h.press(KeyCode::Char('i'));
        type_str(&mut h, "=SUM(1)");
        h.render();
        assert!(
            !h.status_rows()[2].is_empty(),
            "{key:?}: the hint line must be visible while editing:\n{}",
            h.buffer_text()
        );
        h.press(key);
        h.render();
        assert_eq!(h.state.mode(), Mode::Normal, "{key:?} must leave Insert");
        assert_eq!(
            h.status_rows()[2],
            "",
            "{key:?} must blank the hint line:\n{}",
            h.buffer_text()
        );
    }
}

#[test]
fn hint_line_updates_live_while_typing_and_moving_the_text_cursor() {
    // #84：提示隨打字與文字游標移動即時更新（每幀由 `app` 重新推導）。
    let mut h = Harness::new(120, 20);
    h.press(KeyCode::Char('i'));
    h.press(KeyCode::Char('='));
    h.render();
    let list = compact(&h.status_rows()[2]);
    for spec in crate::formula::functions() {
        assert!(
            list.contains(spec.name),
            "typing `=` must list {}:\n{}",
            spec.name,
            h.buffer_text()
        );
    }

    type_str(&mut h, "SU");
    h.render();
    assert_eq!(
        compact(&h.status_rows()[2]),
        list,
        "a function-name prefix stays on the function list:\n{}",
        h.buffer_text()
    );

    type_str(&mut h, "M(");
    h.render();
    let sum = crate::formula::function("SUM").expect("SUM must be in the table");
    assert!(
        compact(&h.status_rows()[2]).contains(sum.signature),
        "typing `SUM(` must switch to SUM's signature:\n{}",
        h.buffer_text()
    );

    h.press(KeyCode::Left);
    h.render();
    assert_eq!(
        compact(&h.status_rows()[2]),
        list,
        "moving the cursor back onto the name prefix must switch back to the list:\n{}",
        h.buffer_text()
    );
}

#[test]
fn hint_line_truncates_at_80_and_60_columns_without_wrapping() {
    // #84：窄窗截斷單行、不換行、不 panic；80 欄放得下整份清單，60 欄只留
    // 前段，尾端的 `F1` 指路不得溢到別處。
    let mut full = Harness::new(120, 20);
    full.press(KeyCode::Char('i'));
    full.press(KeyCode::Char('='));
    full.render();
    let hint = compact(&full.status_rows()[2]);
    assert!(!hint.is_empty(), "the function list must not be blank");

    for width in [80u16, 60u16] {
        let mut h = Harness::new(width, 20);
        h.press(KeyCode::Char('i'));
        h.press(KeyCode::Char('='));
        h.render();
        let rows = h.status_rows();
        let shown = compact(&rows[2]);
        assert!(
            !shown.is_empty(),
            "{width}-column terminal must still show the hint:\n{}",
            h.buffer_text()
        );
        assert!(
            hint.starts_with(&shown),
            "{width}-column hint must be a display-width prefix of the full list, got {:?}\n{}",
            rows[2],
            h.buffer_text()
        );
        if width == 60 {
            assert!(
                shown.len() < hint.len(),
                "60 columns must truncate the list"
            );
            assert!(
                !shown.contains("F1速查"),
                "the F1 pointer must be cut off, not wrapped:\n{}",
                h.buffer_text()
            );
        } else {
            assert_eq!(shown, hint, "80 columns fit the whole function list");
        }
        assert_eq!(
            rows[1], "",
            "{width}-column terminal must leave the formula line blank in Insert"
        );
    }
}

#[test]
fn hint_line_leaves_status_and_formula_rows_unchanged() {
    // #84：提示只在第 3 列；第 1 列格式與第 2 列公式列內容不受影響。
    let mut h = Harness::new(120, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "=SUM(1)");
    h.render();
    let rows = h.status_rows();
    assert_eq!(
        rows[0],
        "[I][vim:on] Sheet1!A1 [1/1]",
        "status row 1 must stay byte-identical:\n{}",
        h.buffer_text()
    );
    assert_eq!(
        rows[1],
        "",
        "Insert leaves the formula line blank (#83):\n{}",
        h.buffer_text()
    );
    assert!(
        !rows[2].is_empty(),
        "the hint line must occupy row 3:\n{}",
        h.buffer_text()
    );

    h.press(KeyCode::Esc);
    h.render();
    let rows = h.status_rows();
    assert!(
        rows[0].starts_with("[N][vim:on] Sheet1!A1 [1/1]"),
        "status row 1 must keep its format:\n{}",
        h.buffer_text()
    );
    assert!(
        rows[0].ends_with("[+]"),
        "the committed formula makes the sheet unsaved:\n{}",
        h.buffer_text()
    );
    assert_eq!(
        rows[1],
        "=SUM(1)",
        "the formula line must show the committed formula again:\n{}",
        h.buffer_text()
    );
    assert_eq!(
        rows[2],
        "",
        "the hint line must clear once editing ends:\n{}",
        h.buffer_text()
    );
}

// ---- 結構性命令（六個） ----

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
        h.place_cursor(1, h.state.cursor().1);
        h.press(KeyCode::Char('r'));
        h.press(KeyCode::Char(key));
        assert_eq!(h.state.status(), Some(status), "r{key}");
        match a_row {
            Some(row) => assert_eq!(h.state.cell_text(row, 0), "A", "r{key} 的 A"),
            None => assert_eq!(h.state.cell_text(1, 0), "", "r{key} 刪除 A"),
        }
        assert_eq!(h.state.cell_text(b_row, 0), "B", "r{key} 的 B");
        assert_eq!(h.state.cursor().0, cursor, "r{key} 的游標");
        assert_eq!(h.state.mode(), Mode::Normal);
        assert!(h.state.is_dirty());
        assert_eq!(h.state.undo_depth(), 1, "r{key} 入棧一步");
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
        h.place_cursor(h.state.cursor().0, 1);
        h.press(KeyCode::Char('c'));
        h.press(KeyCode::Char(key));
        assert_eq!(h.state.status(), Some(status), "c{key}");
        match a_col {
            Some(col) => assert_eq!(h.state.cell_text(0, col), "A", "c{key} 的 A"),
            None => assert_eq!(h.state.cell_text(0, 1), "", "c{key} 刪除 A"),
        }
        assert_eq!(h.state.cell_text(0, b_col), "B", "c{key} 的 B");
        assert_eq!(h.state.cursor().1, cursor, "c{key} 的游標");
        assert_eq!(h.state.mode(), Mode::Normal);
    }
}

#[test]
fn structural_change_recalcs_cross_sheet_value_and_undo_restores() {
    // 跨表快取值：Data 刪列後 Sheet1 的 SUM 範圍收縮並重算。
    let mut h = Harness::new(80, 20);
    h.state.add_sheet("Data");
    h.state.switch_to_sheet(0);
    h.stage_cell_in(1, 0, 0, ModelCell::from_input("7"));
    h.stage_cell_in(1, 1, 0, ModelCell::from_input("20"));
    put_cell(&mut h, 0, 0, "=SUM(Data!A1:A2)");
    h.recalc_for_test();
    assert_eq!(h.state.cell_text(0, 0), "27");

    h.state.switch_to_sheet(1);
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('r'));
    h.press(KeyCode::Char('d'));
    assert_eq!(h.state.status(), Some("已刪除一列"));
    let f = h.state.cell_in(0, 0, 0).expect("sheet A1 exists");
    assert_eq!(f.formula.unwrap().as_str(), "=SUM(Data!A1:A1)");
    assert_eq!(f.value, crate::model::Value::Number(20.0));
    assert_eq!(
        h.state.value_in(1, 0, 0),
        Some(crate::model::Value::Number(20.0))
    );

    // undo：文字、快取值與游標一起回來。
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.active_sheet(), 1);
    assert_eq!(h.state.cursor(), (0, 0));
    let back = h.state.cell_in(0, 0, 0).expect("sheet A1 exists");
    assert_eq!(back.formula.unwrap().as_str(), "=SUM(Data!A1:A2)");
    assert_eq!(back.value, crate::model::Value::Number(27.0));
    assert_eq!(
        h.state.value_in(1, 0, 0),
        Some(crate::model::Value::Number(7.0))
    );
}

#[test]
fn structural_shift_moves_cursor_and_anchor_and_clamps_overflow() {
    let mut h = Harness::new(80, 20);
    // 被搬動的格讓插入成為真變更（空白表插入是 no-op）。
    put_cell(&mut h, 3, 0, "x");
    // 錨點只存在於 Visual；以可達的按鍵鋪排後再叫結構命令。
    // 結構命令一律退出 Visual 並清錨點，因此「映射後的錨點」不可觀察；
    // 這裡釘住游標映射、模式與選取收尾（見 #76 的覆蓋取捨）。
    h.place_cursor(2, 1);
    h.press(KeyCode::Char('v'));
    assert_eq!(h.state.selection().anchor, Some((2, 1)));
    h.place_cursor(3, 1);
    h.state.insert_row_at(2);
    assert_eq!(h.state.cursor(), (4, 1));
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(
        h.state.selection().anchor,
        None,
        "結構命令後退出 Visual，錨點清除"
    );

    // 刪除命中游標：留在原位；Visual 收尾同樣清錨點。
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('v'));
    h.place_cursor(3, 1);
    h.state.delete_row_at(3);
    assert_eq!(h.state.cursor(), (3, 1));
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.selection().anchor, None);

    // 插入導致游標越界：夾取回 grid 末列。
    h.place_cursor(MAX_ROWS - 1, 1);
    h.state.insert_row_at(MAX_ROWS - 1);
    assert_eq!(h.state.cursor().0, MAX_ROWS - 1);

    // Visual 收尾行為不變：退出並清錨點。
    let mut v = Harness::new(80, 20);
    put_cell(&mut v, 1, 0, "x");
    v.press(KeyCode::Char('v'));
    v.press(KeyCode::Char('l'));
    v.press(KeyCode::Char('j'));
    v.press(KeyCode::Char('r'));
    v.press(KeyCode::Char('i'));
    assert_eq!(v.state.mode(), Mode::Normal);
    assert_eq!(v.state.selection().anchor, None);
    assert_eq!(v.state.cursor(), (2, 1));
}

#[test]
fn refused_structural_insert_leaves_workbook_untouched() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, MAX_ROWS - 1, 0, "last");
    put_cell(&mut h, 0, 1, "=A5+1");
    let before = h.state.workbook_snapshot();
    h.place_cursor(0, h.state.cursor().1);
    h.press(KeyCode::Char('r'));
    h.press(KeyCode::Char('i'));
    assert_eq!(
        h.state.workbook_snapshot(),
        before,
        "被拒絕的插入不得改寫或重算"
    );
    assert!(
        h.state.status().is_some_and(|s| s.contains("超出範圍")),
        "狀態列須報超界，實得 {:?}",
        h.state.status()
    );
    assert!(h.state.undo_depth() == 0);

    // 欄鏡射。
    let mut c = Harness::new(80, 20);
    c.stage_cell(0, MAX_COLS - 1, ModelCell::from_input("last"));
    let before = c.state.workbook_snapshot();
    c.press(KeyCode::Char('c'));
    c.press(KeyCode::Char('i'));
    assert_eq!(c.state.workbook_snapshot(), before);
}

#[test]
fn structural_skipped_formula_warns_on_status_and_neighbours_shift() {
    let mut h = Harness::new(120, 20);
    put_cell(&mut h, 0, 0, "=SUMIF(A:A,A1,B:B)");
    put_cell(&mut h, 0, 1, "=A5+1");
    put_cell(&mut h, 4, 0, "1");
    h.place_cursor(2, h.state.cursor().1);
    h.press(KeyCode::Char('r'));
    h.press(KeyCode::Char('i'));
    let msg = h.state.status().unwrap_or_default().to_string();
    assert!(
        msg.contains("已插入一列") && msg.contains('1') && msg.contains("未改寫"),
        "狀態列須帶 skipped 尾註，實得 {msg}"
    );
    assert_eq!(
        h.state.formula_text(0, 0).unwrap(),
        "=SUMIF(A:A,A1,B:B)",
        "語法外公式原文不得改寫"
    );
    assert_eq!(h.state.cell_text(0, 1), "2", "鄰居照常改寫與重算");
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
    assert_eq!(h.state.status(), Some("工作表 Sheet1"));
    h.state.rename_sheet(0, "SHEET1");
    assert!(h.state.is_dirty(), "大小寫改名是真變更");
    assert_eq!(h.state.sheet_name(0), Some("SHEET1"));
    assert_eq!(h.state.status(), Some("工作表 SHEET1"));
}

#[test]
fn rename_skipped_formula_warns_and_neighbour_prefix_rewrites() {
    let mut h = Harness::new(120, 20);
    h.state.add_sheet("Data");
    h.state.switch_to_sheet(0);
    put_cell(&mut h, 0, 0, "=SUMIF(A:A,A1,B:B)");
    put_cell(&mut h, 0, 1, "=Data!A1");
    h.state.rename_sheet(1, "Nums");
    let msg = h.state.status().unwrap_or_default().to_string();
    assert!(
        msg.contains("工作表 Nums") && msg.contains('1') && msg.contains("未改寫"),
        "狀態列須帶 skipped 尾註，實得 {msg}"
    );
    assert_eq!(
        h.state.formula_text(0, 0).unwrap(),
        "=SUMIF(A:A,A1,B:B)",
        "語法外公式原文不得改寫"
    );
    assert_eq!(
        h.state.formula_text(0, 1).unwrap(),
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

// ---- 數字前綴 ----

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
    press_digits(&mut h, "9999999");
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.cursor_a1(), "A1048576");
    h.render();
    press_digits(&mut h, "9999999");
    h.press(KeyCode::Char('k'));
    assert_eq!(h.state.cursor_a1(), "A1");
}

#[test]
fn bare_zero_goes_row_start_and_leading_zeros_are_decimal() {
    // #29：裸 0 仍為行首；30j 的 0 為數字；007j 等同 7。
    // #114：`$` 先到最後使用欄 D。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 3, "end");
    h.press(KeyCode::Char('$'));
    assert_eq!(h.state.cursor_a1(), "D1");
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
    h.state.set_vim(false);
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
    assert!(h.state.help_visible());
    press_digits(&mut h, "30");
    h.press(KeyCode::Char('j'));
    h.press(KeyCode::Char('k'));
    assert!(h.state.help_visible());
    assert_eq!(h.state.cursor_a1(), "A1");
    h.press(KeyCode::Esc);
    assert!(!h.state.help_visible());
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.cursor_a1(), "A2");
}

#[test]
fn absolute_g_jumps_to_1based_row_keeping_col() {
    // #30：`290G` 到第 290 列且欄不變；`1G` 等同首列；
    // `99999G` 夾取到末列不 panic。
    // #114：裸 `G` 到最後使用列——空表回退第 1 列。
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
    assert_eq!(h.state.cursor_a1(), "E1");
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('g'));
    assert_eq!(h.state.cursor_a1(), "E1");
    press_digits(&mut h, "9999999");
    h.press(KeyCode::Char('G'));
    assert_eq!(h.state.cursor_a1(), "E1048576");
}

#[test]
fn absolute_gg_jumps_to_1based_row_both_prefix_orders_and_zero_g() {
    // #30：`10gg` 到第 10 列且欄不變；`29gg` 與 `g29g` 皆到第 29 列；
    // `0G` 為先行首再到底（`0` 不起累）。
    // #114：裸 `G` 的「到底」是最後使用列，故先放一格遠端內容。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 100, 2, "end");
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
    // `0G`：先行首（欄歸 0）再到底（最後使用列 100）。
    h.press(KeyCode::Char('0'));
    assert_eq!(h.state.cursor_a1(), "A29");
    h.press(KeyCode::Char('G'));
    assert_eq!(h.state.cursor_a1(), "A101");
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

fn seed_word_row(h: &mut Harness) {
    // 列 0：A1/C1/E1/G1/I1/K1 六個單格詞（偶數欄），供 5w/5b 連跳。
    for col in [0, 2, 4, 6, 8, 10] {
        put_text(h, 0, col, "x");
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
    // 撞最後使用欄：K1 之後已無詞首，5w 應停在最後使用欄 K1 且列不變。
    h.place_cursor(0, 10);
    press_digits(&mut h, "5");
    h.press(KeyCode::Char('w'));
    assert_eq!(h.state.cursor_a1(), "K1");
    assert_eq!(h.state.cursor().0, 0);
    // 撞行首：A1 之上已無詞首，5b 應停在行首 A1 且列不變。
    h.place_cursor(0, 0);
    press_digits(&mut h, "5");
    h.press(KeyCode::Char('b'));
    assert_eq!(h.state.cursor_a1(), "A1");
    assert_eq!(h.state.cursor().0, 0);
    // 超大數字飽和不 panic：有使用範圍的空列上 99999w 夾到最後使用欄、
    // 99999b 夾到行首，列不變（#114）。
    let mut e = Harness::new(80, 20);
    seed_word_row(&mut e);
    e.place_cursor(1, 0);
    press_digits(&mut e, "99999");
    e.press(KeyCode::Char('w'));
    assert_eq!(e.state.cursor(), (1, 10));
    press_digits(&mut e, "99999");
    e.press(KeyCode::Char('b'));
    assert_eq!(e.state.cursor(), (1, 0));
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
    p.place_cursor(2, p.state.cursor().1);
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
    // 3$ 行末一次（欄到最後使用欄 C），後續 0 回行首。
    put_cell(&mut h, 2, 2, "x");
    press_digits(&mut h, "3");
    h.press(KeyCode::Char('$'));
    assert_eq!(h.state.cursor_a1(), "C3");
    h.press(KeyCode::Char('0'));
    assert_eq!(h.state.cursor_a1(), "A3");
    // 3 Ctrl-D 半頁只走半頁一次（非 3 倍），後續 j 單步。
    let mut pg = Harness::new(80, 20);
    pg.render();
    let half = (pg.state.viewport().lines.max(1) / 2).max(1);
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
    s.place_cursor(0, 0);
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
    assert!(h.state.help_visible());
    h.press(KeyCode::Esc);
    assert!(!h.state.help_visible());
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
fn unmapped_and_visual_range_insert_discard_pending_without_pollution() {
    // #32：無綁定鍵丟棄待定，不污染後續。
    let mut h = Harness::new(80, 20);
    press_digits(&mut h, "3");
    h.press(KeyCode::Char('q'));
    assert_eq!(h.state.cursor_a1(), "A1");
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.cursor_a1(), "A2");
    // Visual 下 3z（無綁定鍵）忽略本鍵但丟棄數字，後續 j 只走一格且選取為單步。
    let mut vv = Harness::new(80, 20);
    vv.press(KeyCode::Char('v'));
    press_digits(&mut vv, "3");
    vv.press(KeyCode::Char('z'));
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
    // #109 改寫：Visual 的 3i 走範圍編輯（單格退化為一般 Insert），
    // 數字前綴同樣丟棄；取消後 j 只走一格。
    let mut vi = Harness::new(80, 20);
    vi.press(KeyCode::Char('v'));
    press_digits(&mut vi, "3");
    vi.press(KeyCode::Char('i'));
    assert_eq!(vi.state.mode(), Mode::Insert);
    assert_eq!(
        vi.state.pending_count(),
        None,
        "range insert discards count"
    );
    vi.press(KeyCode::Esc);
    vi.press(KeyCode::Char('j'));
    assert_eq!(vi.state.cursor_a1(), "A2");
}

#[test]
fn visual_count_then_v_exits_selection_and_discards_count() {
    // #55：Visual 下 `3v` 退出選取並丟棄待定數字，後續 j 只走一格。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('v'));
    press_digits(&mut h, "3");
    h.press(KeyCode::Char('v'));
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.selection().anchor, None);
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
    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(h.state.selection().anchor, Some((0, 0)));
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
    assert!(h.state.help_visible());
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
    assert!(h.state.help_visible());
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
    off.state.set_vim(false);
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

// ---- 終端機貼上與分段確認 ----

#[test]
fn paste_single_line_lands_fully_and_enter_confirms() {
    // #40：3000 字單行一次完整進緩衝；Enter 逐字元落格（不截斷）。
    use crate::model::Value;
    let mut h = Harness::new(80, 20);
    let text = format!("{}ZTAIL", "A".repeat(2995));
    assert_eq!(text.chars().count(), 3000);
    h.press(KeyCode::Char('i'));
    h.paste(&text);
    assert_eq!(h.state.mode(), Mode::Insert, "paste must not change mode");
    assert_eq!(editing(&h.state).text(), text, "paste must land in full");
    assert_eq!(
        editing(&h.state).cursor(),
        3000,
        "cursor must advance to the end"
    );
    assert_eq!(h.state.undo_depth(), 0, "buffer edit must not push undo");
    h.press(KeyCode::Enter);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor(), (1, 0));
    assert_eq!(
        h.state.value(0, 0),
        Value::Text(text),
        "confirmed cell must match paste char-for-char"
    );
    assert_eq!(h.state.undo_depth(), 1, "one confirm = one undo entry");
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
    assert_eq!(h.state.cell_text(0, 0), "HXYi");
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
        h.state.mode(),
        Mode::Insert,
        "paste must never confirm/cancel"
    );
    assert_eq!(editing(&h.state).text(), "公文😀");
    assert_eq!(editing(&h.state).cursor(), 3);
    assert_eq!(editing(&h.state).buffer(), vec!['公', '文', '😀']);
    h.press(KeyCode::Enter);
    assert_eq!(h.state.value(0, 0), Value::Text("公文😀".to_string()));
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
    assert_eq!(h.state.cmdline_text(), "abc");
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
        h.state.cell(0, 0),
        typed.state.cell(0, 0),
        "pasted formula must equal typed formula"
    );
    assert_eq!(h.state.value(0, 0), Value::Number(3.0));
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
    assert_eq!(h.state.mode(), Mode::CommandLine);
    assert_eq!(h.state.cmdline_text(), "q!");
    assert_eq!(h.state.cmdline_cursor(), 2);
    h.render();
    assert!(
        h.buffer_text().contains(":q!"),
        "input line must render pasted buffer:\n{}",
        h.buffer_text()
    );
    h.press(KeyCode::Esc);
    assert_eq!(h.state.mode(), Mode::Normal);
    // 裸 `:q` 亦不執行（不離開）。
    h.press(KeyCode::Char(':'));
    h.paste("q");
    assert_eq!(h.state.mode(), Mode::CommandLine);
    assert_eq!(h.state.cmdline_text(), "q");
    h.press(KeyCode::Esc);
    // 文字游標不在文尾：自 `cmd_cursor` 插入。
    h.press(KeyCode::Char(':'));
    h.press(KeyCode::Char('w'));
    h.press(KeyCode::Left);
    h.paste("XY");
    assert_eq!(h.state.cmdline_text(), "XYw");
    assert_eq!(h.state.cmdline_cursor(), 2);
    h.press(KeyCode::Esc);
    // 控制字元全部忽略。
    h.press(KeyCode::Char(':'));
    h.paste("a\x1b\x08\x07\x7f\t\n\rb");
    assert_eq!(h.state.cmdline_text(), "ab");
    assert_eq!(h.state.cmdline_cursor(), 2);
    h.press(KeyCode::Esc);
    // `/q` 貼上（含 `\r`）：不執行搜尋、格游標不動、無查詢。
    put_cell(&mut h, 1, 1, "q");
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('/'));
    h.paste("q\r");
    assert_eq!(h.state.mode(), Mode::Search);
    assert_eq!(h.state.cmdline_text(), "q");
    assert_eq!(h.state.cursor(), (0, 0));
    assert!(
        h.state.search_query().is_none(),
        "paste must not run search"
    );
    h.press(KeyCode::Esc);
}

/// #41 分段貼上表驅動案例；期望格內容為 `cell_text` 所見（公式為求值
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
            h.state.cell_text(*row, *col),
            *want,
            "{}: cell ({row},{col})",
            case.name
        );
    }
    assert_eq!(h.state.cursor(), case.cursor, "{}: 格游標", case.name);
    assert_eq!(h.state.mode(), case.mode, "{}: 模式", case.name);
    match h.state.editor() {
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
                h.place_cursor(h.state.cursor().0, 1);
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
    assert_eq!(h.state.mode(), Mode::Insert);
    assert_eq!(h.state.cursor_a1(), "A3");
    assert_eq!(editing(&h.state).text(), "c");
    assert_eq!(h.state.undo_depth(), 2, "前兩段各確認一筆");
    h.render();
    let text = h.buffer_text();
    assert!(text.contains("[I]"), "狀態列須顯示 Insert:\n{text}");
    assert!(text.contains("Sheet1!A3"), "狀態列須顯示 A3:\n{text}");
    h.press(KeyCode::Enter);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor_a1(), "A4");
    assert_eq!(
        h.state.value(2, 0),
        Value::Text("c".to_string()),
        "Enter 確認最後一段"
    );
    assert_eq!(h.state.undo_depth(), 3, "Enter 確認亦一筆");
}

#[test]
fn paste_segmentation_trailing_separator_ends_normal_without_empty_insert() {
    // #41／US9：尾端分隔符確認後回 Normal；後續鍵走 Normal 移動，不留空 Insert。
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 1, 0, "kept");
    h.press(KeyCode::Char('i'));
    h.paste("a\n");
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor_a1(), "A2");
    assert!(
        h.state.editor().is_none(),
        "尾端分隔符後不得留下編輯工作階段"
    );
    assert_eq!(h.state.cell_text(0, 0), "a");
    assert_eq!(h.state.cell_text(1, 0), "kept", "跳過的格不寫入");
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.cursor_a1(), "A3", "j 必須是 Normal 移動");
    assert_eq!(h.state.cell_text(1, 0), "kept");
    assert_eq!(h.state.undo_depth(), 1);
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
    assert_eq!(h.state.cell_text(0, 0), "a");
    assert_eq!(h.state.cell_text(1, 0), "mid", "空段不得清空既有值");
    assert_eq!(h.state.undo_depth(), 1, "貼上期間只有 A1 確認");
    assert!(h.state.is_dirty(), "真變更標未存檔");
    assert_eq!(h.state.cursor_a1(), "A3");
    assert_eq!(editing(&h.state).text(), "b");
    h.press(KeyCode::Enter);
    assert_eq!(h.state.undo_depth(), 2, "Enter 確認最後一段一筆");
    assert_eq!(h.state.cell_text(2, 0), "b", "後續段取代目標格既有內容");
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.cell_text(2, 0), "keep", "undo 還原被取代的格");
    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(h.state.redo_depth(), 1);
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.cell_text(0, 0), "", "再 undo 還原 A1");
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
    assert_eq!(h.state.cell_text(0, 0), "a", "no-op 確認原文保留");
    assert_eq!(h.state.undo_depth(), 0, "no-op 不入棧");
    assert!(!h.state.is_dirty(), "no-op 不動未存檔旗標");
    assert_eq!(h.state.cursor_a1(), "A2");
    assert_eq!(editing(&h.state).text(), "b");
    h.press(KeyCode::Enter);
    assert_eq!(h.state.cell_text(1, 0), "b");
    assert_eq!(h.state.undo_depth(), 1, "下一次確認才入棧");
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
    assert_eq!(h.state.cell_text(0, 0), "ABx", "既有編輯先確認落格");
    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(h.state.cursor_a1(), "A2");
    assert_eq!(editing(&h.state).text(), "Z");

    let mut empty = Harness::new(80, 20);
    empty.press(KeyCode::Char('i'));
    empty.paste("\nb");
    assert_eq!(empty.state.cell_text(0, 0), "", "空緩衝只移動不寫入");
    assert_eq!(empty.state.cursor_a1(), "A2");
    assert_eq!(editing(&empty.state).text(), "b");
    assert_eq!(empty.state.undo_depth(), 0, "純移動不入棧");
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
    assert_eq!(h.state.cell_text(0, 0), "", "待確認刪除先落格");
    assert_eq!(h.state.undo_depth(), 1, "刪除確認一筆");
    assert_eq!(h.state.cursor_a1(), "A2");
    assert_eq!(editing(&h.state).text(), "Z");
    h.press(KeyCode::Esc); // 取消未確認的 Z（#38 貼上工作階段）。
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.cell_text(0, 0), "abc", "undo 還原刪除");
    assert_eq!(h.state.undo_depth(), 0);

    // 未動過的緩衝與目標格相同：首段 no-op，不寫入、不入棧。
    let mut untouched = Harness::new(80, 20);
    put_text(&mut untouched, 0, 0, "keep");
    untouched.press(KeyCode::Char('i'));
    untouched.paste("\nZ");
    assert_eq!(untouched.state.cell_text(0, 0), "keep");
    assert_eq!(untouched.state.undo_depth(), 0, "未變更不入棧");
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
    assert_eq!(h.state.undo_depth(), 1, "A1 已確認");
    assert_eq!(editing(&h.state).text(), "b");
    h.press_with_mods(KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cell_text(0, 0), "a", "已確認段落保留");
    assert_eq!(h.state.cell_text(1, 0), "keep", "取消段不落格");
    assert_eq!(h.state.undo_depth(), 1, "取消不動歷史");
    assert_eq!(h.state.redo_depth(), 0);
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
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cell_text(0, 0), "a", "已確認段落保留");
    assert_eq!(h.state.cell_text(1, 0), "keep", "取消段不落格");
    assert_eq!(h.state.undo_depth(), 1, "取消不動歷史");
    assert_eq!(h.state.redo_depth(), 0);
    assert!(h.state.editor().is_none(), "取消丟棄編輯器");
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
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cell_text(0, 0), "orig", "模型不受貼上影響");
    assert!(h.state.editor().is_none(), "取消丟棄編輯器");
    assert_eq!(h.state.undo_depth(), 0, "取消不入歷史");
    assert_eq!(h.state.redo_depth(), 0);
    assert!(!h.state.is_dirty(), "取消不動未存檔旗標");
}

#[test]
fn paste_segmentation_formula_segments_evaluate_like_typing() {
    // #41／US13：每段照既有輸入規則；公式段落格求值、續段保留公式原文。
    use crate::model::Value;
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('i'));
    h.paste("=1+1\n=2+2");
    assert_eq!(h.state.value(0, 0), Value::Number(2.0));
    assert_eq!(h.state.cell_text(0, 0), "2");
    assert_eq!(h.state.cursor_a1(), "A2");
    assert_eq!(editing(&h.state).text(), "=2+2");
    assert_eq!(h.state.undo_depth(), 1);
    h.press(KeyCode::Enter);
    assert_eq!(h.state.value(1, 0), Value::Number(4.0));
    assert_eq!(h.state.cell_text(1, 0), "4");
    assert_eq!(h.state.undo_depth(), 2);
}

#[test]
fn paste_segmentation_control_only_is_noop_mid_edit() {
    // #41：全控制字元（無分隔符）的貼上不動模式、緩衝、文字游標或歷史。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "hi");
    h.press(KeyCode::Left);
    h.paste("\x1b\x08\x07\x7f");
    assert_eq!(h.state.mode(), Mode::Insert);
    assert_eq!(editing(&h.state).text(), "hi");
    assert_eq!(editing(&h.state).cursor(), 1);
    assert_eq!(h.state.undo_depth(), 0);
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
        workbook: h.state.workbook_snapshot(),
        sheet: h.state.active_sheet(),
        cursor: h.state.cursor(),
        anchor: h.state.selection().anchor,
        undo_len: h.state.undo_depth(),
        redo_len: h.state.redo_depth(),
        unsaved: h.state.is_dirty(),
        mode: h.state.mode(),
        pending_count: h.state.pending_count(),
        edit_text: h.state.editor().map(Editor::text).unwrap_or_default(),
        cmd_text: h.state.cmdline_text(),
        help_visible: h.state.help_visible(),
        help_scroll: h.state.help_scroll(),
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
        h.place_cursor(2, 2);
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

// ---- 左側溢出（spill_left_tests） ----

mod spill_left_tests {
    //! #47：溢出來源欄捲出視窗左緣後，可見空欄仍按絕對欄位顯示正確片段。
    use super::*;

    fn row_line(text: &str, row: usize) -> &str {
        let marker = format!("│{} ", row + 1);
        text.lines()
            .find(|line| line.contains(&marker))
            .unwrap_or_else(|| panic!("row {} must render:\n{text}", row + 1))
    }

    /// 畫面文字首次出現處的左上格座標（#118：遠端原點的命中點由畫面反推，
    /// 不重用命中公式；欄名可為多位字母，故不適用 `screen_cell`）。
    fn screen_text_position(h: &Harness, needle: &str) -> (u16, u16) {
        let buf = h.terminal.backend().buffer();
        for y in 0..buf.area.height {
            let row = row_text(buf, y);
            if let Some(byte) = row.find(needle) {
                let x = crate::text::display_width(&row[..byte]) as u16;
                return (x, y);
            }
        }
        panic!("{needle:?} must be on screen:\n{}", h.buffer_text());
    }

    #[test]
    fn spill_off_left_at_left_two_continues_previous_slice() {
        let mut h = Harness::new(100, 20);
        put_text(&mut h, 0, 0, "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ");
        h.place_cursor(2, 2);
        stage_viewport_left(&mut h, 2);
        h.render();
        assert_eq!(h.state.viewport().left, 2);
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
        h.place_cursor(2, 4);
        stage_viewport_left(&mut h, 4);
        h.render();
        assert_eq!(h.state.viewport().left, 4);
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
        h.place_cursor(2, 1);
        stage_viewport_left(&mut h, 1);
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
        h.place_cursor(0, 5); // F blocks.
        stage_viewport_left(&mut h, 2);
        h.render();
        assert_eq!(h.state.viewport().left, 2);
        let text = h.buffer_text();
        let line = row_line(&text, 0);
        for want in ["OPQRSTUVWXYZ", "abcdefghijkl", "mnopqrstuvwx"] {
            assert!(line.contains(want), "C..E must show {want}:\n{text}");
        }
        assert!(
            !line.contains("yz"),
            "F cursor cell must block its own slice:\n{text}"
        );

        h.place_cursor(h.state.cursor().0, 6); // G blocks; F is now empty and gets filled.
        h.render();
        assert_eq!(h.state.viewport().left, 2);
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
        // Visual 是可達的選取鋪排：錨點在 A1，游標在 F1。
        h.place_cursor(0, 0);
        h.press(KeyCode::Char('v'));
        h.place_cursor(0, 5);
        stage_viewport_left(&mut h, 2);
        h.render();
        assert_eq!(h.state.viewport().left, 2);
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
        h.place_cursor(2, 1);
        stage_viewport_left(&mut h, 1);
        h.state.toggle_wrap();
        h.render();
        let wrapped = h.buffer_text();
        assert!(
            !row_line(&wrapped, 0).contains("CDEFGHIJKLMN"),
            "wrap on must not borrow offscreen columns:\n{wrapped}"
        );
        h.state.toggle_wrap();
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
        h.stage_col_width(0, 5);
        h.place_cursor(2, 1);
        stage_viewport_left(&mut h, 1);
        h.render();
        assert_eq!(h.state.viewport().left, 1);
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
        visible.stage_col_width(0, 5);
        visible.place_cursor(2, 0);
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
        short.place_cursor(2, 1);
        stage_viewport_left(&mut short, 1);
        short.render();
        assert!(
            row_line(&short.buffer_text(), 0).contains("ABC"),
            "left=1 should show the tail in offscreen B"
        );

        let mut h = Harness::new(100, 20);
        put_text(&mut h, 0, 0, "0123456789XYABC");
        h.place_cursor(2, 2);
        stage_viewport_left(&mut h, 2);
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
        h.place_cursor(2, 1);
        stage_viewport_left(&mut h, 1);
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
        h.place_cursor(2, 1);
        stage_viewport_left(&mut h, 1);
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
        h.stage_col_width(0, 10);
        h.stage_col_width(1, 4);
        h.stage_col_width(2, 12);
        h.place_cursor(2, 1);
        stage_viewport_left(&mut h, 1);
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
        h.recalc_for_test();
        assert_eq!(
            h.state.cell_text(0, 0),
            "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ"
        );
        h.place_cursor(2, 1);
        stage_viewport_left(&mut h, 1);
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
        h.recalc_for_test();
        assert_eq!(
            h.state.cell_text(0, 1),
            "",
            "empty formula result must be empty display"
        );
        h.place_cursor(2, 2);
        stage_viewport_left(&mut h, 2);
        h.render();
        assert_eq!(h.state.viewport().left, 2);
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
        h.recalc_for_test();
        assert_eq!(h.state.cell_text(0, 0), "1234567890");
        assert_eq!(h.state.cell_text(1, 0), "FALSE");
        assert_eq!(h.state.cell_text(2, 0), "#DIV/0!");
        h.stage_col_width(0, 4);
        h.place_cursor(5, 1);
        stage_viewport_left(&mut h, 1);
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
        h.place_cursor(2, 1);
        stage_viewport_left(&mut h, 1);
        h.render();
        assert_eq!(h.state.viewport().left, 1);
        assert_eq!(h.state.viewport().cols, 7, "test assumes B..H are visible");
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
        h.place_cursor(2, 1);
        stage_viewport_left(&mut h, 1);
        // 第一次 render 執行正常的 viewport sync；之後的 spill 路徑不得再改動狀態。
        h.render();
        assert_eq!(h.state.viewport().left, 1);
        let before = (
            h.state.viewport().left,
            h.state.viewport().top,
            h.state.cursor(),
            h.state.viewport().cols,
        );
        h.render();
        let after = (
            h.state.viewport().left,
            h.state.viewport().top,
            h.state.cursor(),
            h.state.viewport().cols,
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
        h.place_cursor(2, 1);
        stage_viewport_left(&mut h, 1);
        h.render();
        assert!(row_line(&h.buffer_text(), 0).contains("CDEFGHIJKLMN"));

        h.resize(60, 20);
        h.render();
        assert_eq!(h.state.viewport().left, 1);
        let small = h.buffer_text();
        assert!(
            row_line(&small, 0).contains("CDEFGHIJKLMN"),
            "resize must keep absolute slice:\n{small}"
        );
        assert!(
            h.state.viewport().cols < 7,
            "narrow resize must reduce visible columns, got {}",
            h.state.viewport().cols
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
        h.place_cursor(2, 1);
        stage_viewport_left(&mut h, 1);
        h.render();
        assert!(row_line(&h.buffer_text(), 0).contains("CDEFGHIJKLMN"));

        h.state.add_sheet("Data");
        h.place_cursor(2, 1);
        stage_viewport_left(&mut h, 1);
        h.render();
        let other = h.buffer_text();
        assert!(
            !row_line(&other, 0).contains("CDEFGHIJKLMN"),
            "new sheet must not inherit prior spill:\n{other}"
        );

        h.state.switch_to_sheet(0);
        h.place_cursor(2, 1);
        stage_viewport_left(&mut h, 1);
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
        h.place_cursor(0, crate::model::MAX_COLS - 1);
        stage_viewport_left(&mut h, crate::model::MAX_COLS - 1);
        h.render();
        assert_eq!(h.state.cursor().1, crate::model::MAX_COLS - 1);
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
        h.place_cursor(0, 2);
        stage_viewport_left(&mut h, 1);
        h.press(KeyCode::Char('i'));
        type_str(&mut h, "EDITBUFFERLONGTEXT");
        assert_eq!(h.state.mode(), Mode::Insert);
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
        h.place_cursor(2, 1);
        stage_viewport_left(&mut h, 1);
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
        h.place_cursor(2, 1);
        stage_viewport_left(&mut h, 1);
        h.render();
        assert_eq!(
            h.state.viewport().left,
            1,
            "test must scroll source off left"
        );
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

    #[test]
    fn remote_origin_renders_xfd1048576_and_click_hits_drawn_cell() {
        // #118：遠端原點（游標在最後一欄／列附近）切片與欄名正確；命中
        // 幾何與同一幀畫出的格一致。
        let mut h = Harness::new(100, 20);
        let corner = (MAX_ROWS - 1, MAX_COLS - 1);
        let neighbour = (MAX_ROWS - 1, MAX_COLS - 2);
        put_text(&mut h, corner.0, corner.1, "corner");
        put_text(&mut h, neighbour.0, neighbour.1, "nearby");
        h.place_cursor(corner.0, corner.1);
        h.render();
        assert_eq!(
            h.state.viewport().left + h.state.viewport().cols,
            MAX_COLS,
            "viewport must end at XFD"
        );
        let text = h.buffer_text();
        assert!(text.contains("XFD"), "header must name XFD:\n{text}");
        assert!(
            text.contains("1048576"),
            "row numbers must reach 1048576:\n{text}"
        );
        assert!(
            text.contains("XFD1048576"),
            "status must show the remote address:\n{text}"
        );
        assert!(
            text.contains("corner") && text.contains("nearby"),
            "remote cells must render:\n{text}"
        );

        // 點畫面反推的位置：游標落在畫出 nearby 的那一格。
        let (x, y) = screen_text_position(&h, "nearby");
        left_click(&mut h, x, y);
        assert_eq!(h.state.cursor(), neighbour, "click must hit XFC1048576");

        h.render();
        let (x, y) = screen_text_position(&h, "corner");
        left_click(&mut h, x, y);
        assert_eq!(
            h.state.cursor(),
            corner,
            "click must hit the drawn XFD1048576 cell"
        );
    }

    #[test]
    fn remote_origin_spill_off_left_matches_visible_slice() {
        // #118：遠端欄號的離屏前綴仍按絕對欄位顯示正確片段（掃描以使用
        // 範圍為界，不是從第 0 欄走過來）。
        let mut h = Harness::new(100, 20);
        let source_col = MAX_COLS - 8;
        let left = MAX_COLS - 6;
        put_text(
            &mut h,
            0,
            source_col,
            "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ",
        );
        h.place_cursor(2, left);
        stage_viewport_left(&mut h, left);
        h.render();
        assert_eq!(h.state.viewport().left, left, "source must stay off left");
        let text = h.buffer_text();
        assert!(text.contains("XFD"), "header must still name XFD:\n{text}");
        let line = row_line(&text, 0);
        assert!(
            line.contains("OPQRSTUVWXYZ"),
            "visible suffix must follow the absolute column:\n{text}"
        );
        assert!(
            !line.contains("0123456789AB"),
            "spill must not re-paste the source head:\n{text}"
        );
    }
}

// ---- 提交接縫與未存檔基線 ----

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
    assert!(h.state.status().is_some_and(|s| s.contains("未存檔")));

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
    h.place_cursor(2, 3);
    let cut = h.state.cut();
    assert_eq!(cut, Commit::default());
    assert_eq!(h.state.status(), Some("已剪下 1x1"));
    assert!(h.state.undo_depth() == 0, "empty cut must not push");
    assert!(!h.state.is_dirty());
    assert_eq!(h.state.cursor(), (2, 3));

    // 空貼上（剪貼簿只有空格）：同樣 no-op，狀態訊息照舊。
    h.press(KeyCode::Char('y'));
    let paste = h.state.paste();
    assert_eq!(paste, Commit::default());
    assert_eq!(h.state.status(), Some("已貼上 1 格"));
    assert!(h.state.undo_depth() == 0, "empty paste must not push");
    assert!(!h.state.is_dirty());
    assert_eq!(h.state.cursor(), (2, 3));

    // 空剪貼簿：提示不變，回空提交。
    let mut none = Harness::new(80, 20);
    let empty = none.state.paste();
    assert_eq!(empty, Commit::default());
    assert_eq!(none.state.status(), Some("剪貼簿為空"));
    assert!(none.state.undo_depth() == 0);
    assert!(!none.state.is_dirty());

    // 空白表插入：不是一次變更，游標回到命令前。
    let mut blank = Harness::new(80, 20);
    blank.place_cursor(4, 2);
    let insert = blank.state.insert_row_at(4);
    assert_eq!(insert, Commit::default());
    assert_eq!(blank.state.status(), Some("已插入一列"));
    assert!(blank.state.undo_depth() == 0, "blank insert must not push");
    assert!(!blank.state.is_dirty());
    assert_eq!(
        blank.state.cursor(),
        (4, 2),
        "blank insert must restore the pre-commit cursor"
    );

    // 公式表上、插入點在所有內容之後：活頁簿回到原樣，短路成 no-op（不重算）。
    let mut formula = Harness::new(80, 20);
    edit_commit(&mut formula, 0, 0, "1");
    edit_commit(&mut formula, 1, 0, "=A1+1");
    formula.place_cursor(5, 3);
    let undo_before = formula.state.undo_depth();
    let insert = formula.state.insert_row_at(5);
    assert!(!insert.pushed);
    assert_eq!(
        insert.evaluated, 0,
        "no-op must short-circuit on the diff before recalc"
    );
    assert_eq!(
        formula.state.undo_depth(),
        undo_before,
        "structural no-op must not push"
    );
    assert_eq!(
        formula.state.cursor(),
        (5, 3),
        "structural no-op restores the cursor"
    );
    assert_eq!(formula.state.status(), Some("已插入一列"));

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
    let undo_before = h.state.undo_depth();

    // 空剪貼簿貼上：提示不變，不進棧、不動未存檔。
    h.place_cursor(2, 3);
    assert!(h.state.clipboard().is_none());
    let empty_paste = h.state.paste();
    assert_eq!(empty_paste, Commit::default());
    assert_eq!(h.state.status(), Some("剪貼簿為空"));
    assert_eq!(
        h.state.undo_depth(),
        undo_before,
        "empty clipboard paste must not push"
    );
    assert!(
        h.state.is_dirty(),
        "empty clipboard paste must keep unsaved state"
    );

    // 空剪下（空白格）：狀態訊息照舊，不進棧、不動未存檔、不覆寫剪貼簿。
    let cut = h.state.cut();
    assert_eq!(cut, Commit::default());
    assert_eq!(h.state.status(), Some("已剪下 1x1"));
    assert_eq!(h.state.undo_depth(), undo_before, "empty cut must not push");
    assert!(h.state.is_dirty(), "empty cut must keep unsaved state");
    assert!(
        h.state.clipboard().is_none(),
        "empty cut must not replace the clipboard"
    );

    // 剪貼簿仍是空：貼上提示不變，不進棧、不動未存檔。
    let blank_paste = h.state.paste();
    assert_eq!(blank_paste, Commit::default());
    assert_eq!(h.state.status(), Some("剪貼簿為空"));
    assert_eq!(
        h.state.undo_depth(),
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
    assert_eq!(h.state.col_width(0), 13);
    assert!(!h.state.is_dirty(), "column width is view state");
    assert!(
        type_cmd(&mut h, "q"),
        ":q must leave after width-only change"
    );
    assert_eq!(h.state.undo_depth(), 1);
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.col_width(0), 12);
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
    assert_eq!(with_formula.state.cell_text(0, 0), "2");
    assert_eq!(
        with_formula.state.is_dirty(),
        dirty_before,
        "width must not change unsaved state"
    );

    let taller = h.state.taller_row();
    assert!(taller.pushed);
    assert_eq!(taller.evaluated, 0, "row height is view state");
    assert_eq!(taller.circ, 0);
    assert_eq!(h.state.row_height(0), 2);
    assert!(!h.state.is_dirty(), "row height is view state");
    assert!(
        type_cmd(&mut h, "q"),
        ":q must leave after height-only change"
    );
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.row_height(0), 1);
    assert!(!h.state.is_dirty(), "undo of height stays clean");
    let _ = std::fs::remove_file(&saved);
}

#[test]
fn failed_commands_leave_workbook_identical_and_push_nothing() {
    let mut h = Harness::new(80, 20);
    h.state.add_sheet("Data");
    let before = h.state.workbook_snapshot();
    let undo_before = h.state.undo_depth();
    let dirty_before = h.state.is_dirty();

    // 重複表名：model 在改寫前拒絕。
    let duplicate = h.state.rename_sheet(1, "Sheet1");
    assert_eq!(duplicate, Commit::default());
    assert_eq!(
        h.state.workbook_snapshot(),
        before,
        "failed rename must not mutate"
    );
    assert_eq!(
        h.state.undo_depth(),
        undo_before,
        "failed rename must not push"
    );
    assert_eq!(h.state.is_dirty(), dirty_before);
    assert!(h.state.status().is_some_and(|s| s.contains("非法")));

    // 非法表名同樣不動簿、不入棧。
    let invalid = h.state.rename_sheet(1, "");
    assert_eq!(invalid, Commit::default());
    assert_eq!(h.state.workbook_snapshot(), before);

    // 被拒絕的結構插入：活頁簿逐位元相同。
    let mut full = Harness::new(80, 20);
    put_cell(&mut full, MAX_ROWS - 1, 0, "last");
    let saved = save_baseline(&mut full);
    let before = full.state.workbook_snapshot();
    let refused = full.state.insert_row_at(0);
    assert_eq!(refused, Commit::default());
    assert_eq!(full.state.workbook_snapshot(), before);
    assert!(full.state.undo_depth() == 0);
    assert!(!full.state.is_dirty());
    assert!(full.state.status().is_some_and(|s| s.contains("超出範圍")));
    let _ = std::fs::remove_file(&saved);
}

#[test]
fn commit_stats_report_recalc_and_history() {
    let mut h = Harness::new(80, 20);
    let formula = edit_commit(&mut h, 0, 0, "=1+1");
    assert!(formula.pushed);
    assert!(formula.evaluated >= 1, "formula edit must evaluate");
    assert_eq!(formula.circ, 0);
    assert_eq!(h.state.cell_text(0, 0), "2");

    // 循環一對：第二次提交把兩格都標 `#CIRC!`。
    let mut cycle = Harness::new(80, 20);
    let first = edit_commit(&mut cycle, 0, 0, "=B1");
    assert!(first.pushed);
    let second = edit_commit(&mut cycle, 0, 1, "=A1");
    assert!(second.pushed);
    assert!(second.evaluated >= 2, "both cycle cells evaluated");
    assert_eq!(second.circ, 2, "circular pair marks both cells");
    assert_eq!(cycle.state.cell_text(0, 0), "#CIRC!");
    assert_eq!(cycle.state.cell_text(0, 1), "#CIRC!");

    // 結構調整：被搬動的公式仍由提交接縫重算。
    let mut structural = Harness::new(80, 20);
    edit_commit(&mut structural, 1, 0, "=1+1");
    let moved = structural.state.insert_row_at(0);
    assert!(moved.pushed, "moving a formula is a real change");
    assert!(moved.evaluated >= 1, "structural op recalculates once");
    assert_eq!(moved.circ, 0);
    assert_eq!(structural.state.cell_text(2, 0), "2");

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
    assert_eq!(deleted.state.cell_text(0, 0), "2");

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
    assert_eq!(renamed.state.cell_text(0, 0), "2");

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
    h.place_cursor(0, 0);
    let cut = h.state.cut();
    assert!(cut.pushed, "cut of a non-empty cell pushes");
    assert_eq!(h.state.cell_text(0, 0), "");
    h.state.undo();
    assert_eq!(h.state.cell_text(0, 0), "x");

    // 2 paste。
    let mut h = Harness::new(80, 20);
    edit_commit(&mut h, 0, 0, "x");
    h.place_cursor(0, 0);
    h.state.yank();
    h.place_cursor(1, h.state.cursor().1);
    let paste = h.state.paste();
    assert!(paste.pushed, "non-empty paste pushes");
    assert_eq!(h.state.cell_text(1, 0), "x");
    h.state.undo();
    assert_eq!(h.state.cell_text(1, 0), "");

    // 3 insert_row_at：游標停在位移後的位置，redo 也回到那裡。
    let mut h = Harness::new(80, 20);
    edit_commit(&mut h, 1, 0, "x");
    h.place_cursor(1, h.state.cursor().1);
    let insert = h.state.insert_row_at(0);
    assert!(insert.pushed);
    assert_eq!(h.state.cursor(), (2, 0));
    h.state.undo();
    assert_eq!(h.state.cursor(), (1, 0));
    h.state.redo();
    assert_eq!(h.state.cursor(), (2, 0), "redo restores post-shift cursor");
    h.state.undo();
    assert_eq!(h.state.cell_text(1, 0), "x");
    h.state.undo();
    assert_eq!(h.state.cell_text(1, 0), "");

    // 4 delete_row_at。
    let mut h = Harness::new(80, 20);
    edit_commit(&mut h, 1, 0, "x");
    let delete = h.state.delete_row_at(0);
    assert!(delete.pushed);
    assert_eq!(h.state.cell_text(0, 0), "x");
    h.state.undo();
    assert_eq!(h.state.cell_text(1, 0), "x");

    // 5 insert_col_at。
    let mut h = Harness::new(80, 20);
    edit_commit(&mut h, 0, 1, "x");
    let insert = h.state.insert_col_at(0);
    assert!(insert.pushed);
    assert_eq!(h.state.cell_text(0, 2), "x");
    h.state.undo();
    assert_eq!(h.state.cell_text(0, 1), "x");

    // 6 delete_col_at。
    let mut h = Harness::new(80, 20);
    edit_commit(&mut h, 0, 1, "x");
    let delete = h.state.delete_col_at(0);
    assert!(delete.pushed);
    assert_eq!(h.state.cell_text(0, 0), "x");
    h.state.undo();
    assert_eq!(h.state.cell_text(0, 1), "x");

    // 7 widen_col / 8 narrow_col。
    let mut h = Harness::new(80, 20);
    assert!(h.state.widen_col().pushed);
    assert_eq!(h.state.col_width(0), 13);
    h.state.undo();
    assert!(h.state.narrow_col().pushed);
    assert_eq!(h.state.col_width(0), 11);
    h.state.undo();
    assert_eq!(h.state.col_width(0), 12);

    // 9 autofit（`g=` 走公開命令）。
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 0, "abcdef");
    press_autofit(&mut h);
    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(h.state.last_undo_label(), Some("自動適寬 A → 6"));
    assert_eq!(h.state.col_width(0), 6);
    h.state.undo();
    assert_eq!(h.state.col_width(0), 12);

    // 10 taller_row / 11 shorter_row。
    let mut h = Harness::new(80, 20);
    assert!(h.state.taller_row().pushed);
    assert_eq!(h.state.row_height(0), 2);
    h.state.undo();
    h.press(KeyCode::Char('+'));
    h.press(KeyCode::Char('+'));
    assert!(h.state.shorter_row().pushed);
    assert_eq!(h.state.row_height(0), 2);
    h.state.undo();
    assert_eq!(h.state.row_height(0), 3);

    // 12 add_sheet。
    let mut h = Harness::new(80, 20);
    assert!(h.state.add_sheet("Data").pushed);
    assert_eq!(h.state.sheet_count(), 2);
    h.state.undo();
    assert_eq!(h.state.sheet_count(), 1);

    // 13 rename_sheet。
    let mut h = Harness::new(80, 20);
    assert!(h.state.rename_sheet(0, "Renamed").pushed);
    assert_eq!(h.state.sheet_name(0), Some("Renamed"));
    h.state.undo();
    assert_eq!(h.state.sheet_name(0), Some("Sheet1"));

    // 14 delete_sheet。
    let mut h = Harness::new(80, 20);
    h.state.add_sheet("Data");
    assert!(h.state.delete_sheet(1).pushed);
    assert_eq!(h.state.sheet_count(), 1);
    h.state.undo();
    assert_eq!(h.state.sheet_count(), 2);

    // 15 move_sheet。
    let mut h = Harness::new(80, 20);
    h.state.add_sheet("Data");
    assert!(h.state.move_sheet(0, 1).pushed);
    assert_eq!(h.state.sheet_name(0), Some("Data"));
    h.state.undo();
    assert_eq!(h.state.sheet_name(0), Some("Sheet1"));

    // 16 confirm_edit。
    let mut h = Harness::new(80, 20);
    let edit = edit_commit(&mut h, 0, 0, "v");
    assert!(edit.pushed);
    assert_eq!(h.state.cell_text(0, 0), "v");
    h.state.undo();
    assert_eq!(h.state.cell_text(0, 0), "");
}

// ---- .（重播） ----

#[test]
fn dot_repeats_column_width_at_current_column() {
    // #86：`.` 重播加寬，且套用在當前欄（位置語意）；連續 `.` 可再重播。
    let mut h = Harness::new(80, 20);
    let base = h.state.col_width(0);
    h.press(KeyCode::Char('>'));
    assert_eq!(h.state.col_width(0), base + 1);
    h.press(KeyCode::Char('l'));
    h.press(KeyCode::Char('l'));
    let target = h.state.col_width(2);
    h.press(KeyCode::Char('.'));
    assert_eq!(
        h.state.col_width(2),
        target + 1,
        "dot must widen the current column"
    );
    assert_eq!(
        h.state.col_width(0),
        base + 1,
        "original column must not change"
    );
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.col_width(2), target + 2, "dot must repeat again");
    assert_eq!(h.state.undo_depth(), 3);
}

#[test]
fn dot_repeats_visual_cut_shape_at_cursor() {
    // #86：Visual 2x2 剪下後，`.` 以當前格為左上剪同樣 2x2（越界夾取）。
    let mut h = Harness::new(80, 20);
    for (row, col, text) in [
        (0, 0, "a"),
        (0, 1, "b"),
        (1, 0, "c"),
        (1, 1, "d"),
        (3, 3, "j"),
        (4, 3, "e"),
        (4, 4, "f"),
        (4, 5, "i"),
        (5, 3, "g"),
        (5, 4, "h"),
    ] {
        put_cell(&mut h, row, col, text);
    }
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('l'));
    h.press(KeyCode::Char('j'));
    h.press(KeyCode::Char('d'));
    assert_eq!(h.state.cell_text(0, 0), "");
    assert_eq!(h.state.cell_text(1, 1), "");
    h.place_cursor(4, 3);
    h.press(KeyCode::Char('.'));
    for (row, col) in [(4, 3), (4, 4), (5, 3), (5, 4)] {
        assert_eq!(
            h.state.cell_text(row, col),
            "",
            "dot must cut the same 2x2 shape at {row},{col}"
        );
    }
    assert_eq!(h.state.cell_text(3, 3), "j", "outside the shape must stay");
    assert_eq!(h.state.cell_text(4, 5), "i", "outside the shape must stay");
    assert_eq!(h.state.undo_depth(), 2);
}

#[test]
fn dot_repeats_row_delete_positionally() {
    // #86：刪列後下一列上移；`.` 刪的是「新的當前列」。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "a");
    put_cell(&mut h, 1, 0, "b");
    put_cell(&mut h, 2, 0, "c");
    h.press(KeyCode::Char('r'));
    h.press(KeyCode::Char('d'));
    assert_eq!(h.state.cell_text(0, 0), "b");
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.cell_text(0, 0), "c");
    assert_eq!(h.state.undo_depth(), 2);
}

#[test]
fn dot_repeats_edit_text_and_confirm_move() {
    // #86：Insert 落格以整格文字＋確認鍵移動重播（往下填同一欄）。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "x");
    h.press(KeyCode::Enter);
    assert_eq!(h.state.cell_text(0, 0), "x");
    assert_eq!(h.state.cursor(), (1, 0));
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.cell_text(1, 0), "x");
    assert_eq!(h.state.cursor(), (2, 0));
    assert_eq!(h.state.undo_depth(), 2);
}

#[test]
fn dot_repeats_edit_formula_with_shifted_references() {
    // #86：重播編輯時公式依「目標 − 來源」位移（與貼上同一套語意）。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "1");
    put_cell(&mut h, 1, 0, "2");
    h.place_cursor(0, 1);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "=A1*2");
    h.press(KeyCode::Enter);
    assert_eq!(h.state.formula_text(0, 1).as_deref(), Some("=A1*2"));
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.formula_text(1, 1).as_deref(), Some("=A2*2"));
    assert_eq!(h.state.cell_text(1, 1), "4");
}

#[test]
fn dot_without_history_reports_status() {
    // #86：沒有可重播的變更時狀態列報錯、不動游標、不入歷史。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.undo_depth(), 0);
    assert_eq!(h.state.cursor(), (0, 0));
    let status = h.state.status().unwrap_or_default();
    assert!(status.contains("無可重複"), "status must explain: {status}");
}

#[test]
fn dot_ignored_when_vim_off_and_in_visual() {
    // #86：Vim 關閉時無效；Visual 內忽略且不離開 Visual。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('>'));
    let widened = h.state.col_width(0);
    h.state.set_vim(false);
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.col_width(0), widened, "vim-off dot must be inert");

    use crate::vim::Mode;
    let mut v = Harness::new(80, 20);
    v.press(KeyCode::Char('>'));
    let width = v.state.col_width(0);
    v.press(KeyCode::Char('v'));
    v.press(KeyCode::Char('.'));
    assert_eq!(v.state.mode(), Mode::Visual, "dot must not leave Visual");
    assert_eq!(v.state.col_width(0), width, "dot must not repeat in Visual");
}

#[test]
fn dot_discards_numeric_prefix() {
    // #86：變更不吃數字前綴，`2.` 只重播一次並丟棄待定數字。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('>'));
    let width = h.state.col_width(0);
    h.press(KeyCode::Char('2'));
    assert_eq!(h.state.pending_count(), Some(2));
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.pending_count(), None);
    assert_eq!(h.state.col_width(0), width + 1, "2. must repeat once");
}

#[test]
fn dot_noop_command_keeps_previous_register() {
    // #86：無效命令不覆寫暫存器（空格剪下不推歷史，`.` 仍重播加寬）。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('>'));
    let width = h.state.col_width(0);
    h.press(KeyCode::Char('d'));
    assert_eq!(h.state.undo_depth(), 1, "cutting an empty cell is a no-op");
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.col_width(0), width + 1);
    assert_eq!(h.state.undo_depth(), 2);
}

#[test]
fn dot_after_undo_reapplies_as_new_change() {
    // #86：undo 不清暫存器；`.` 把被復原的變更當新變更再套一次。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('>'));
    let widened = h.state.col_width(0);
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.col_width(0), widened - 1);
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.col_width(0), widened);
    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(h.state.redo_depth(), 0, "new change must clear redo");
}

#[test]
fn dot_repeats_visual_autofit_column_span() {
    // #86：Visual `g=` 的欄數會保留，`.` 以當前欄起算同樣欄數。
    let mut h = Harness::new(80, 20);
    let long = "aaaaaaaaaaaaaaaaaaaa"; // 20 顯示欄
    for col in 0..4 {
        put_cell(&mut h, 0, col, long);
    }
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('l'));
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('='));
    assert_eq!(h.state.col_width(0), 20);
    assert_eq!(h.state.col_width(1), 20);
    h.press(KeyCode::Char('l'));
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.col_width(2), 20);
    assert_eq!(h.state.col_width(3), 20);
    assert_eq!(h.state.undo_depth(), 2);
}

#[test]
fn dot_repeats_normal_cut_at_cursor() {
    // #86：Normal 單格剪下記 1x1 形狀，`.` 剪當前格。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "a");
    put_cell(&mut h, 1, 0, "b");
    h.press(KeyCode::Char('d'));
    assert_eq!(h.state.cell_text(0, 0), "");
    h.press(KeyCode::Char('j'));
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.cell_text(1, 0), "");
    assert_eq!(h.state.undo_depth(), 2);
}

#[test]
fn dot_repeats_paste_at_current_cursor() {
    // #86：`p` 重播在當前格；`y` 不更新暫存器（`.` 不會重播複製）。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "a");
    h.press(KeyCode::Char('y'));
    h.press(KeyCode::Char('j'));
    h.press(KeyCode::Char('p'));
    assert_eq!(h.state.cell_text(1, 0), "a");
    h.press(KeyCode::Char('j'));
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.cell_text(2, 0), "a");
    assert_eq!(h.state.undo_depth(), 2);
}

#[test]
fn dot_replays_visual_fill_size_at_current_cell() {
    // #102：Visual 填 2x2 記錄選取尺寸；移動後 `.` 在新位置重播同尺寸，
    // 公式依新位置重新位移，狀態只有命令自己的訊息。
    let mut h = Harness::new(80, 20);
    clipboard_2x2(&mut h);
    select_rect(&mut h, 4, 3, 5, 4);
    h.press(KeyCode::Char('p'));
    assert_eq!(h.state.status(), Some("已貼上 4 格"));
    assert_eq!(h.state.undo_depth(), 1);

    h.place_cursor(8, 6);
    h.press(KeyCode::Char('.'));

    assert_eq!(h.state.cell_text(8, 6), "1");
    assert_eq!(h.state.cell_text(8, 7), "1");
    assert_eq!(h.state.cell_text(9, 6), "2");
    assert_eq!(h.state.cell_text(9, 7), "2");
    assert_eq!(
        h.state.formula_text(8, 7).unwrap(),
        "=G9",
        "replay must shift the block formula to the new position"
    );
    assert_eq!(h.state.formula_text(9, 7).unwrap(), "=G10");
    assert_eq!(h.state.status(), Some("已貼上 4 格"));
    assert_eq!(h.state.last_undo_label(), Some("貼上 4 格"));
    assert_eq!(h.state.undo_depth(), 2);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor(), (8, 6), "replay must not move the cursor");
    assert!(
        !h.state.status().unwrap_or_default().contains("重複"),
        "replay must not add a repeat message"
    );
}

#[test]
fn dot_replay_size_mismatch_writes_nothing_and_keeps_register() {
    // #102：Visual 填 3x3 記選取尺寸；改 2x2 剪貼簿後 `.` 套用同一尺寸規則 →
    // 不寫入、既有尺寸錯誤、留在 Normal，且失敗不覆寫暫存器。
    let mut h = Harness::new(80, 20);
    for row in 0..3 {
        for col in 0..3 {
            put_cell(&mut h, row, col, &format!("v{row}{col}"));
        }
    }
    select_rect(&mut h, 0, 0, 2, 2);
    h.press(KeyCode::Char('y'));
    select_rect(&mut h, 4, 3, 6, 5);
    h.press(KeyCode::Char('p'));
    assert_eq!(h.state.status(), Some("已貼上 9 格"));
    assert_eq!(h.state.undo_depth(), 1);

    clipboard_2x2(&mut h);
    h.place_cursor(8, 7);
    h.press(KeyCode::Char('.'));

    assert_eq!(
        h.state.status(),
        Some("區域 3x3 與剪貼簿 2x2 不成倍數"),
        "Normal replay has no selection, so the error names the recorded 區域"
    );
    assert_eq!(h.state.mode(), Mode::Normal, "replay stays in Normal");
    assert_eq!(h.state.undo_depth(), 1, "failed replay pushes no history");
    assert_eq!(
        h.state.cursor(),
        (8, 7),
        "failed replay must not move the cursor"
    );
    assert_eq!(h.state.cell_text(8, 7), "", "failed replay writes nothing");
    assert_eq!(h.state.cell_text(9, 8), "");
    assert!(
        !h.state.status().unwrap_or_default().contains("重複"),
        "replay must not add a repeat message"
    );

    // 失敗不覆寫暫存器：換回 3x3 剪貼簿後 `.` 仍以記錄的 3x3 重播。
    for row in 0..3 {
        for col in 0..3 {
            put_cell(&mut h, row, 10 + col, &format!("w{row}{col}"));
        }
    }
    select_rect(&mut h, 0, 10, 2, 12);
    h.press(KeyCode::Char('y'));
    h.place_cursor(12, 6);
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.status(), Some("已貼上 9 格"));
    assert_eq!(h.state.cell_text(12, 6), "w00");
    assert_eq!(h.state.cell_text(14, 8), "w22");
    assert_eq!(h.state.undo_depth(), 2);
}

#[test]
fn dot_replays_recorded_region_with_current_clipboard() {
    // #102：Normal 的 p 記剪貼簿尺寸；改 1x1 剪貼簿後 `.` 仍以記錄的 2x2 區域
    // 填滿，且重播不覆寫暫存器（再按一次 `.` 仍是 2x2）。
    let mut h = Harness::new(80, 20);
    clipboard_2x2(&mut h);
    h.place_cursor(4, 3);
    h.press(KeyCode::Char('p'));
    assert_eq!(h.state.status(), Some("已貼上 4 格"));
    assert_eq!(h.state.undo_depth(), 1);

    put_cell(&mut h, 0, 0, "solo");
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('y'));
    assert_eq!(
        h.state.clipboard().map(|c| (c.rows, c.cols)),
        Some((1, 1)),
        "fixture must switch to a 1x1 clipboard"
    );

    h.place_cursor(8, 6);
    h.press(KeyCode::Char('.'));

    for row in 8..=9 {
        for col in 6..=7 {
            assert_eq!(
                h.state.cell_text(row, col),
                "solo",
                "recorded 2x2 region must be filled by the 1x1 clipboard ({row},{col})"
            );
        }
    }
    assert_eq!(h.state.status(), Some("已貼上 4 格"));
    assert_eq!(h.state.last_undo_label(), Some("貼上 4 格"));
    assert_eq!(h.state.undo_depth(), 2);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor(), (8, 6));
    assert!(
        !h.state.status().unwrap_or_default().contains("重複"),
        "replay must not add a repeat message"
    );

    // 重播路徑不重新記錄：第二次 `.` 仍用記錄的 2x2，不會退化成 1x1。
    h.place_cursor(12, 10);
    h.press(KeyCode::Char('.'));
    for row in 12..=13 {
        for col in 10..=11 {
            assert_eq!(h.state.cell_text(row, col), "solo");
        }
    }
    assert_eq!(h.state.undo_depth(), 3);
    assert_eq!(h.state.status(), Some("已貼上 4 格"));
}

#[test]
fn dot_replay_skips_blocks_whose_origin_is_off_grid() {
    // #100 review（硬性）：Normal 貼 2x2 → 改 1x1 剪貼簿 → 在最後一列／欄按 `.`。
    // 記錄區域的後續塊起點落在 grid 外；整塊跳過，不能讓 `paste_clipboard`
    // 擲回（提交接縫會把整次重播回滾）。狀態 / undo 標籤只算實際落格。
    let mut h = Harness::new(80, 20);
    clipboard_2x2(&mut h);
    h.place_cursor(4, 3);
    h.press(KeyCode::Char('p'));
    assert_eq!(h.state.undo_depth(), 1);

    put_cell(&mut h, 0, 0, "solo");
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('y'));
    assert_eq!(
        h.state.clipboard().map(|c| (c.rows, c.cols)),
        Some((1, 1)),
        "fixture must switch to a 1x1 clipboard"
    );

    let edge = (MAX_ROWS - 1, MAX_COLS - 1);
    h.place_cursor(edge.0, edge.1);
    h.press(KeyCode::Char('.'));

    assert_eq!(h.state.cell_text(edge.0, edge.1), "solo");
    assert_eq!(
        h.state.status(),
        Some("已貼上 1 格"),
        "replay must clip at the grid edge instead of failing"
    );
    assert_eq!(h.state.last_undo_label(), Some("貼上 1 格"));
    assert_eq!(h.state.undo_depth(), 2);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor(), edge);
    assert_eq!(
        h.state.clipboard().map(|c| (c.rows, c.cols)),
        Some((1, 1)),
        "clipped replay must leave the clipboard unchanged"
    );

    // 重播成功不覆寫暫存器：換到空曠處再 `.` 仍以記錄的 2x2 區域填滿。
    h.place_cursor(8, 6);
    h.press(KeyCode::Char('.'));
    for row in 8..=9 {
        for col in 6..=7 {
            assert_eq!(
                h.state.cell_text(row, col),
                "solo",
                "recorded 2x2 region must still replay after the clipped replay"
            );
        }
    }
    assert_eq!(h.state.status(), Some("已貼上 4 格"));
    assert_eq!(h.state.undo_depth(), 3);
}

#[test]
fn empty_cut_keeps_clipboard_for_paste() {
    // #86 review：空剪下是 no-op，不覆寫剪貼簿；之後 `p` 仍貼得出先前複製的內容。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "a");
    h.press(KeyCode::Char('y'));
    h.place_cursor(2, 3);
    h.press(KeyCode::Char('d'));
    assert_eq!(h.state.status(), Some("已剪下 1x1"));
    h.press(KeyCode::Char('p'));
    assert_eq!(h.state.cell_text(2, 3), "a");
}

#[test]
fn dot_repeat_shows_only_the_command_status() {
    // #86：重播不額外加「重複」訊息，狀態列仍是命令自己的訊息。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('>'));
    let widened = h.state.col_width(0);
    h.press(KeyCode::Char('.'));
    let status = h.state.status().unwrap_or_default();
    assert_eq!(status, format!("欄寬 {}", widened + 1));
    assert!(
        !status.contains("重複"),
        "no extra repeat message: {status}"
    );
}

#[test]
fn dot_visual_ignored_keeps_register() {
    // #86：Visual 內 `.` 忽略且不清暫存器；離開 Visual 後仍可重播。
    use crate::vim::Mode;
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('>'));
    let widened = h.state.col_width(0);
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.mode(), Mode::Visual);
    h.press(KeyCode::Esc);
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.col_width(0), widened + 1);
}

#[test]
fn dot_repeats_row_insert_below_at_cursor() {
    // #86：`ro` 重播仍在游標列後插入（側別由 Side 記錄）。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "a");
    put_cell(&mut h, 1, 0, "b");
    h.press(KeyCode::Char('r'));
    h.press(KeyCode::Char('o'));
    assert_eq!(h.state.cell_text(0, 0), "a");
    assert_eq!(h.state.cell_text(1, 0), "");
    assert_eq!(h.state.cell_text(2, 0), "b");
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.cell_text(0, 0), "a");
    assert_eq!(h.state.cell_text(1, 0), "");
    assert_eq!(h.state.cell_text(2, 0), "");
    assert_eq!(h.state.cell_text(3, 0), "b");
    assert_eq!(h.state.undo_depth(), 2);
}

// ---- 數字精度提示 ----

#[test]
fn typed_long_number_warns_precision_loss_with_stored_and_original() {
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "12345678901234567");
    h.press(KeyCode::Enter);
    assert_eq!(h.state.cell_text(0, 0), "12345678901234568");
    assert_eq!(
        h.state.status(),
        Some("精度損失：已存 12345678901234568（原 12345678901234567）")
    );
}

#[test]
fn precision_hint_uses_raw_editor_buffer_as_original() {
    // #87：「原」側是編輯器原文，不 trim；前後空白照原樣留在訊息裡。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, " 12345678901234567 ");
    h.press(KeyCode::Enter);
    assert_eq!(
        h.state.status(),
        Some("精度損失：已存 12345678901234568（原  12345678901234567 ）")
    );
}

#[test]
fn short_or_reformatted_numbers_do_not_warn_precision_loss() {
    // 有效位數判定不是字串比對：換寫法（前導零、小數尾端零、指數）不提示。
    let literals = [
        "123456789012345",
        "00123",
        "1.50",
        "1e5",
        "-0.5",
        "0.000123",
        "000123",
        "1.20",
        "1.5000000000000000",
        "1.234567890123400",
    ];
    let mut h = Harness::new(80, 20);
    for (row, literal) in literals.iter().enumerate() {
        h.place_cursor(row, 0);
        h.press(KeyCode::Char('i'));
        type_str(&mut h, literal);
        h.press(KeyCode::Enter);
        assert_eq!(h.state.status(), None, "{literal} must not warn");
    }
}

#[test]
fn sixteen_or_more_effective_digits_warn_with_stored_and_original() {
    // 15 位是 double 保證的界線；16 位起一律提示，即使值可精確表示。
    let cases = [
        ("1000000000000000", "1000000000000000"),
        ("1230000000000000", "1230000000000000"),
        ("-12345678901234567", "-12345678901234568"),
        ("1234567890123456", "1234567890123456"),
        ("12345678901234567", "12345678901234568"),
        ("12345678901234567890", "12345678901234567000"),
        ("99999999999999999", "100000000000000000"),
        ("9007199254740991", "9007199254740991"),
        ("9007199254740992", "9007199254740992"),
        ("9007199254740993", "9007199254740992"),
    ];
    let mut h = Harness::new(80, 20);
    for (row, (literal, stored)) in cases.iter().enumerate() {
        h.place_cursor(row, 0);
        h.press(KeyCode::Char('i'));
        type_str(&mut h, literal);
        h.press(KeyCode::Enter);
        assert_eq!(h.state.cell_text(row, 0), *stored, "{literal} stored text");
        let expected = format!("精度損失：已存 {stored}（原 {literal}）");
        assert_eq!(
            h.state.status(),
            Some(expected.as_str()),
            "{literal} must warn"
        );
    }
}

#[test]
fn bracketed_paste_of_long_number_warns_like_typing() {
    // 貼上進入編輯緩衝後走同一次提交；貼上當下不提示，落格才提示。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('i'));
    h.paste("12345678901234567");
    assert_eq!(h.state.status(), None, "paste alone must not warn");
    h.press(KeyCode::Enter);
    assert_eq!(
        h.state.status(),
        Some("精度損失：已存 12345678901234568（原 12345678901234567）")
    );
    // 尾端換行的貼上在貼上當下就以確認鍵義落格，同樣提示。
    let mut pasted = Harness::new(80, 20);
    pasted.press(KeyCode::Char('i'));
    pasted.paste("12345678901234567\n");
    assert_eq!(
        pasted.state.status(),
        Some("精度損失：已存 12345678901234568（原 12345678901234567）")
    );
    assert_eq!(pasted.state.mode(), Mode::Normal);
}

#[test]
fn noop_confirm_of_long_number_does_not_warn() {
    // 同值再確認不推歷史，也不該冒出精度提示（提示只屬於造成它的提交）。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "12345678901234567");
    h.place_cursor(0, 0);
    h.state.enter_insert(true);
    assert_eq!(editing(&h.state).text(), "12345678901234568");
    let committed = h.state.confirm_edit(0, 0);
    assert!(!committed.pushed, "unchanged number is a no-op");
    assert_eq!(h.state.status(), None);
}

#[test]
fn formula_recalc_undo_redo_and_repeat_do_not_warn_precision_loss() {
    let mut h = Harness::new(80, 20);
    // 公式（含長數字字面值）算出 16 位以上也不提示：輸入是公式不是數字。
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "=12345678901234567*1");
    h.press(KeyCode::Enter);
    assert_eq!(h.state.status(), None, "formula recalc must not warn");

    // 鍵入長數字（提示）→ undo／redo 只報自己的訊息。
    h.place_cursor(2, 0);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "12345678901234567");
    h.press(KeyCode::Enter);
    assert!(h.state.status().unwrap().contains("精度損失"));
    h.state.undo();
    assert_eq!(h.state.status(), Some("已復原 編輯 A3"));
    h.state.redo();
    assert_eq!(h.state.status(), Some("已重做 編輯 A3"));

    // `.` 重播走 commit_cell，不經確認接縫：狀態停在重播前的訊息。
    h.state.undo();
    h.place_cursor(3, 0);
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.cell_text(3, 0), "12345678901234568");
    assert_eq!(h.state.status(), Some("已復原 編輯 A3"));
    assert!(!h.state.status().unwrap().contains("精度損失"));
}

#[test]
fn precision_hint_leaves_cell_display_width_formula_line_and_spill_unchanged() {
    let mut h = Harness::new(120, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "12345678901234567890");
    h.press(KeyCode::Enter);
    assert!(h.state.status().unwrap().contains("精度損失"));
    // 格子顯示仍是四捨五入後的字串，欄寬不變。
    assert_eq!(h.state.cell_text(0, 0), "12345678901234567000");
    assert_eq!(h.state.col_width(0), crate::model::DEFAULT_COL_WIDTH);
    h.render();
    // 資料列（頂列與 header 之後）照常溢出：A 顯示前 12 字，B 接續尾段。
    let data_row = h
        .buffer_text()
        .lines()
        .nth(2)
        .unwrap_or_default()
        .to_string();
    assert!(
        data_row.contains("123456789012") && data_row.contains("34567000"),
        "number must still spill at default width:\n{data_row}"
    );
    let rows = h.status_rows();
    assert!(rows[0].contains("精度損失"), "status line shows hint");
    assert_eq!(rows[1], "", "number cell leaves the formula line empty");
}

// ---- 單引號文字前綴與重新編輯 ----

#[test]
fn lone_single_quote_leaves_empty_cell_and_stays_clean() {
    // #88：單獨一個 `'` 是空儲存格，不是一次未存檔變更。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "'");
    assert_eq!(editing(&h.state).text(), "'");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cell_text(0, 0), "");
    assert_eq!(h.state.value(0, 0), crate::model::Value::Empty);
    assert_eq!(h.state.undo_depth(), 0, "no-op must not enter history");
    assert!(!h.state.is_dirty(), "lone quote must not mark unsaved");
}

#[test]
fn single_quote_prefix_saves_digits_verbatim_as_text() {
    // #88：`'` + 20 位數字 → 去掉前綴、整串文字，20 位一位不少。
    let mut h = Harness::new(100, 20);
    let digits = "12345678901234567890";
    h.press(KeyCode::Char('i'));
    type_str(&mut h, &format!("'{digits}"));
    h.press(KeyCode::Esc);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cell_text(0, 0), digits);
    assert_eq!(
        h.state.value(0, 0),
        crate::model::Value::Text(digits.to_string())
    );
    assert_eq!(
        h.state.formula_text(0, 0),
        None,
        "escape must not become a formula"
    );
    h.render();
    assert!(
        compact(&h.buffer_text()).contains(digits),
        "escaped digits must render in full:\n{}",
        h.buffer_text()
    );
}

#[test]
fn single_quote_prefix_forces_text_before_other_classification() {
    // #88：`'` 先於公式 / 布林 / 日期 / 數字分類；其後內容不 trim、不再分類。
    for (input, want) in [
        ("'=A1", "=A1"),
        ("'TRUE", "TRUE"),
        ("'2024-01-01", "2024-01-01"),
        ("'00123", "00123"),
        ("' 42 ", " 42 "),
    ] {
        let mut h = Harness::new(80, 20);
        h.press(KeyCode::Char('i'));
        type_str(&mut h, input);
        h.press(KeyCode::Esc);
        assert_eq!(
            h.state.cell_text(0, 0),
            want,
            "{input:?} must render verbatim"
        );
        assert_eq!(
            h.state.value(0, 0),
            crate::model::Value::Text(want.to_string()),
            "{input:?} must stay text"
        );
        assert_eq!(
            h.state.formula_text(0, 0),
            None,
            "{input:?} must not become a formula"
        );
    }
}

#[test]
fn unescaped_twenty_digit_number_still_rounds_to_double() {
    // #88：未加 `'` 的 20 位數字行為不變——仍是（四捨五入後的）數字。
    let mut h = Harness::new(100, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "12345678901234567890");
    h.press(KeyCode::Esc);
    assert_eq!(
        h.state.value(0, 0),
        crate::model::Value::Number(12345678901234567890_f64)
    );
    assert_eq!(h.state.cell_text(0, 0), "12345678901234567000");
}

#[test]
fn escaped_number_spills_like_same_length_letters() {
    // #88：文字型長數字照常借右欄溢出，切片位置與同長度字母一致。
    let mut h = Harness::new(100, 20);
    let digits = "12345678901234567890";
    let letters = "ABCDEFGHIJKLMNOPQRST";
    h.press(KeyCode::Char('i'));
    type_str(&mut h, &format!("'{digits}"));
    h.press(KeyCode::Esc);
    put_text(&mut h, 1, 0, letters);
    h.place_cursor(2, 0);
    h.render();
    let text = h.buffer_text();
    let parts = |row: usize| -> Vec<String> {
        let marker = format!("│{} ", row + 1);
        let line = text
            .lines()
            .find(|line| line.contains(&marker))
            .unwrap_or_else(|| panic!("row {} must render:\n{text}", row + 1));
        line.trim_end_matches('│')
            .split_whitespace()
            .skip(1)
            .map(str::to_string)
            .collect()
    };
    let digit_parts = parts(0);
    assert_eq!(
        digit_parts.concat(),
        digits,
        "all digits must display:\n{text}"
    );
    assert_eq!(
        digit_parts
            .iter()
            .map(|part| part.chars().count())
            .collect::<Vec<_>>(),
        parts(1)
            .iter()
            .map(|part| part.chars().count())
            .collect::<Vec<_>>(),
        "digit spill slices must match same-length letters:\n{text}"
    );
}

#[test]
fn autofit_measures_escaped_digits_at_full_text_width() {
    // #88：自動適寬量到文字型長數字的完整顯示寬度。
    let mut h = Harness::new(100, 20);
    let digits = "12345678901234567890";
    h.press(KeyCode::Char('i'));
    type_str(&mut h, &format!("'{digits}"));
    h.press(KeyCode::Esc);
    h.place_cursor(0, 0);
    press_autofit(&mut h);
    assert_eq!(h.state.col_width(0), 20);
    assert_eq!(h.state.status(), Some("自動適寬 A → 20"));
}

#[test]
fn text_number_reedit_prefills_quote_and_enter_keeps_text() {
    // #89：文字型長數字按 Insert 時緩衝自動前置 `'`；直接 Enter 是同值確認，
    // 不變回數字、也不觸發精度提示。
    use crate::model::Value;
    let digits = "12345678901234567890";
    let mut h = Harness::new(100, 20);
    put_text(&mut h, 0, 0, digits);
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('i'));
    assert_eq!(editing(&h.state).text(), format!("'{digits}"));
    h.press(KeyCode::Enter);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.value(0, 0), Value::Text(digits.to_string()));
    assert_eq!(h.state.cell_text(0, 0), digits);
    assert_eq!(h.state.status(), None, "same-cell confirm must not warn");
    assert_eq!(h.state.undo_depth(), 0, "same-cell confirm is a no-op");
}

#[test]
fn reedit_prefills_quote_for_text_that_would_reclassify() {
    // #89：自我一致檢查不列白名單——凡是原樣提交會變型別的文字都補 `'`。
    use crate::model::Value;
    let cases = [
        ("TRUE", "'TRUE"),
        ("2024-01-01", "'2024-01-01"),
        ("=A1", "'=A1"),
        ("00123", "'00123"),
    ];
    let mut h = Harness::new(80, 20);
    for (row, (text, quoted)) in cases.iter().enumerate() {
        put_text(&mut h, row, 0, text);
        h.place_cursor(row, 0);
        h.press(KeyCode::Char('i'));
        assert_eq!(
            editing(&h.state).text(),
            *quoted,
            "{text:?} must prefill quote"
        );
        h.press(KeyCode::Enter);
        assert_eq!(
            h.state.value(row, 0),
            Value::Text((*text).to_string()),
            "{text:?} must stay text"
        );
        assert_eq!(h.state.cell_text(row, 0), *text);
        assert_eq!(
            h.state.formula_text(row, 0),
            None,
            "{text:?} must stay non-formula"
        );
    }
}

#[test]
fn ordinary_text_numbers_dates_bools_and_formulas_reedit_without_quote() {
    // #89：只有「原樣提交會變」的文字才補引號；其他型別與公式原文不動。
    let cases = [
        ("abc", "abc"),
        ("42", "42"),
        ("TRUE", "TRUE"),
        ("2024-01-02", "2024-01-02"),
        ("=1+1", "=1+1"),
    ];
    let mut h = Harness::new(80, 20);
    for (row, (input, want)) in cases.iter().enumerate() {
        put_cell(&mut h, row, 0, input);
        h.place_cursor(row, 0);
        h.press(KeyCode::Char('i'));
        assert_eq!(
            editing(&h.state).text(),
            *want,
            "{input:?} must not gain a quote"
        );
        h.press(KeyCode::Esc);
        assert_eq!(h.state.mode(), Mode::Normal);
    }
}

#[test]
fn deleting_prefilled_quote_commits_number_and_warns_precision_loss() {
    // #89：引號是看得見、可自己拿掉的文字逃生口；拿掉後如常變回數字。
    use crate::model::Value;
    let digits = "12345678901234567890";
    let mut h = Harness::new(100, 20);
    put_text(&mut h, 0, 0, digits);
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('i'));
    h.press(KeyCode::Home);
    h.press(KeyCode::Delete);
    assert_eq!(editing(&h.state).text(), digits);
    h.press(KeyCode::Enter);
    assert_eq!(
        h.state.value(0, 0),
        Value::Number(digits.parse::<f64>().expect("20-digit literal"))
    );
    assert_eq!(h.state.cell_text(0, 0), "12345678901234567000");
    assert_eq!(
        h.state.status(),
        Some("精度損失：已存 12345678901234567000（原 12345678901234567890）")
    );
    assert_eq!(h.state.undo_depth(), 1);
}

#[test]
fn quote_reedit_composes_with_undo_and_dot_repeat() {
    // #89：undo 還原成文字；`.` 重播最近一次提交（含 `'` 語意），結果同型別。
    use crate::model::Value;
    let digits = "12345678901234567890";
    let mut h = Harness::new(100, 20);
    // 以 `'` 鍵入 → 文字；`.` 重播保留引號，目標格同為文字。
    h.press(KeyCode::Char('i'));
    type_str(&mut h, &format!("'{digits}"));
    h.press(KeyCode::Enter);
    assert_eq!(h.state.value(0, 0), Value::Text(digits.to_string()));
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.value(1, 0), Value::Text(digits.to_string()));
    // 重進 A1、拿掉自動補的引號 → 數字，然後 undo 還原成文字。
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('i'));
    assert_eq!(editing(&h.state).text(), format!("'{digits}"));
    h.press(KeyCode::Home);
    h.press(KeyCode::Delete);
    assert_eq!(editing(&h.state).text(), digits);
    h.press(KeyCode::Enter);
    assert!(h.state.status().unwrap().contains("精度損失"));
    h.state.undo();
    assert_eq!(h.state.value(0, 0), Value::Text(digits.to_string()));
    assert_eq!(h.state.cell_text(0, 0), digits);
    // 最近一次提交是把文字改成數字；`.` 在別格重播得到同型別。
    h.place_cursor(2, 0);
    h.press(KeyCode::Char('.'));
    assert_eq!(
        h.state.value(2, 0),
        Value::Number(digits.parse::<f64>().expect("20-digit literal"))
    );
}

// ---- 範圍編輯（#109）：Visual `i`／`a` 逐格插入、整區一筆提交。 ----

/// 3x2 混合內容 fixture：文字／公式／空格／數字各一，另兩格空白。
///
/// 選取左上 `(0,0)` 到右下 `(2,1)`，作用格停在右下角。
fn stage_range_edit_mixed(h: &mut Harness) {
    put_cell(h, 0, 0, "alpha");
    put_cell(h, 0, 1, "=1+1");
    put_cell(h, 1, 1, "42");
    put_cell(h, 2, 0, "tail");
    select_rect(h, 0, 0, 2, 1);
}

#[test]
fn range_edit_i_prefixes_every_cell_and_commits_once() {
    use crate::model::Value;
    let mut h = Harness::new(80, 20);
    stage_range_edit_mixed(&mut h);

    h.press(KeyCode::Char('i'));
    assert_eq!(h.state.mode(), Mode::Insert);
    assert_eq!(h.state.status(), Some("範圍編輯 3x2"));
    assert_eq!(
        h.state.selected_bounds(),
        (0, 0, 2, 1),
        "the Visual rectangle must survive into the edit session"
    );
    h.render();
    assert!(
        compact(&h.buffer_text()).contains(&compact("範圍編輯 3x2")),
        "entry status must show the region size:\n{}",
        h.buffer_text()
    );
    assert!(
        h.buffer_text().contains("Sheet1!A1:B3"),
        "range edit must keep the Visual rectangle highlighted:\n{}",
        h.buffer_text()
    );

    type_str(&mut h, "x");
    h.press(KeyCode::Enter);

    // 六格都是插入段＋錨定內容；公式格變成文字（同一套輸入分類規則）。
    assert_eq!(h.state.cell_text(0, 0), "xalpha");
    assert_eq!(h.state.cell_text(0, 1), "x=1+1");
    assert_eq!(h.state.cell(0, 1).formula, None);
    assert_eq!(h.state.value(0, 1), Value::Text("x=1+1".to_string()));
    assert_eq!(h.state.cell_text(1, 0), "x");
    assert_eq!(h.state.cell_text(1, 1), "x42");
    assert_eq!(h.state.cell_text(2, 0), "xtail");
    assert_eq!(h.state.cell_text(2, 1), "x");
    // 整區一筆提交、一筆 undo，標籤與狀態都看得到。
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.selection().anchor, None, "confirm must exit Visual");
    assert_eq!(h.state.cursor(), (3, 1), "Enter moves down from the anchor");
    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(h.state.last_undo_label(), Some("範圍編輯 3x2"));
    assert_eq!(h.state.status(), Some("已套用 6 格"));
    h.render();
    assert!(
        compact(&h.status_rows()[0]).contains(&compact("已套用 6 格")),
        "status line must show the applied count:\n{}",
        h.buffer_text()
    );

    // 一次 `u` 還原整區。
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.cell_text(0, 0), "alpha");
    assert_eq!(
        h.state.cell(0, 1).formula.as_ref().map(|f| f.as_str()),
        Some("=1+1")
    );
    assert_eq!(h.state.cell_text(1, 0), "");
    assert_eq!(h.state.cell_text(1, 1), "42");
    assert_eq!(h.state.cell_text(2, 0), "tail");
}

#[test]
fn range_edit_a_appends_every_cell_and_footnotes_formula_errors() {
    use crate::model::Value;
    let mut h = Harness::new(80, 20);
    stage_range_edit_mixed(&mut h);

    h.press(KeyCode::Char('a'));
    assert_eq!(h.state.mode(), Mode::Insert);
    assert_eq!(h.state.status(), Some("範圍編輯 3x2"));
    type_str(&mut h, "x");
    h.press(KeyCode::Enter);

    assert_eq!(h.state.cell_text(0, 0), "alphax");
    // 公式格尾端接字變成解析失敗的公式，錯誤在狀態列以格數尾註。
    assert_eq!(
        h.state.cell(0, 1).formula.as_ref().map(|f| f.as_str()),
        Some("=1+1x")
    );
    assert!(
        matches!(h.state.value(0, 1), Value::Error(_)),
        "appended formula must evaluate to an error value"
    );
    assert_eq!(h.state.cell_text(1, 0), "x");
    assert_eq!(h.state.cell_text(1, 1), "42x");
    assert_eq!(h.state.cell_text(2, 0), "tailx");
    assert_eq!(h.state.cell_text(2, 1), "x");
    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(h.state.last_undo_label(), Some("範圍編輯 3x2"));
    assert_eq!(h.state.status(), Some("已套用 6 格（1 格公式錯誤）"));
    h.render();
    assert!(
        compact(&h.status_rows()[0]).contains(&compact("已套用 6 格（1 格公式錯誤）")),
        "status must footnote the formula error count:\n{}",
        h.buffer_text()
    );
}

#[test]
fn range_edit_footnotes_precision_loss_after_formula_errors() {
    // 同一段插入段：數字格變成 16 位有效數字（精度損失）、公式格解析失敗。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "123456789012345");
    put_cell(&mut h, 0, 1, "=SUM(");
    select_rect(&mut h, 0, 0, 0, 1);

    h.press(KeyCode::Char('a'));
    type_str(&mut h, "0");
    h.press(KeyCode::Enter);

    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(
        h.state.status(),
        Some("已套用 2 格（1 格公式錯誤、1 格精度損失）")
    );
    h.render();
    assert!(
        compact(&h.status_rows()[0])
            .contains(&compact("已套用 2 格（1 格公式錯誤、1 格精度損失）")),
        "status must footnote errors before precision:\n{}",
        h.buffer_text()
    );
}

#[test]
fn range_edit_cancel_writes_nothing_and_keeps_selection() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "a");
    put_cell(&mut h, 1, 1, "b");
    select_rect(&mut h, 0, 0, 1, 1);
    let before_cells = [(0, 0, "a"), (0, 1, ""), (1, 0, ""), (1, 1, "b")];

    h.press(KeyCode::Char('i'));
    type_str(&mut h, "Z");
    h.press_with_mods(KeyCode::Char('c'), KeyModifiers::CONTROL);

    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(h.state.selected_bounds(), (0, 0, 1, 1));
    assert_eq!(h.state.selection().anchor, Some((0, 0)));
    assert_eq!(h.state.cursor(), (1, 1));
    assert!(h.state.editor().is_none());
    for (row, col, want) in before_cells {
        assert_eq!(
            h.state.cell_text(row, col),
            want,
            "cancel must not write ({row},{col})"
        );
    }
    assert_eq!(h.state.undo_depth(), 0);
    // 取消後不得留下進入時的範圍訊息（回 Visual，選取保留）。
    assert_eq!(h.state.status(), None, "cancel must clear the entry status");
    h.render();
    assert!(
        !h.buffer_text().contains("範圍編輯"),
        "cancel must not leave the stale entry status:\n{}",
        h.buffer_text()
    );

    // 選取保留，可直接 `a` 重來。
    h.press(KeyCode::Char('a'));
    type_str(&mut h, "Q");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.cell_text(0, 0), "aQ");
    assert_eq!(h.state.cell_text(1, 1), "bQ");
    assert_eq!(h.state.undo_depth(), 1);
}

#[test]
fn single_cell_insert_cancel_keeps_existing_status() {
    // 只有範圍編輯的取消清狀態；單格 Insert 的取消不碰先前訊息。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('/'));
    type_str(&mut h, "zzz");
    h.press(KeyCode::Enter);
    assert_eq!(h.state.status(), Some("無命中：zzz"));

    h.press(KeyCode::Char('i'));
    type_str(&mut h, "X");
    h.press_with_mods(KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert!(h.state.editor().is_none());
    assert_eq!(
        h.state.status(),
        Some("無命中：zzz"),
        "single-cell cancel must not clear the status"
    );
}

#[test]
fn range_edit_empty_confirm_is_noop_but_still_exits() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "a");
    put_cell(&mut h, 1, 1, "b");
    select_rect(&mut h, 0, 0, 1, 1);
    let workbook = h.state.workbook_snapshot();

    h.press(KeyCode::Char('i'));
    h.press(KeyCode::Enter);

    assert_eq!(h.state.workbook_snapshot(), workbook);
    assert_eq!(h.state.undo_depth(), 0);
    assert_eq!(h.state.last_undo_label(), None);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.selection().anchor, None);
    assert_eq!(h.state.cursor(), (2, 1), "Enter still applies its move");
    assert_eq!(
        h.state.status(),
        Some("已套用 0 格"),
        "an empty confirm must report zero applied cells"
    );
    h.render();
    assert!(
        compact(&h.status_rows()[0]).contains(&compact("已套用 0 格")),
        "status line must report zero applied cells:\n{}",
        h.buffer_text()
    );
    assert!(
        !h.buffer_text().contains("範圍編輯"),
        "the entry status must not survive a no-op confirm:\n{}",
        h.buffer_text()
    );
}

#[test]
fn range_edit_empty_confirm_does_not_overwrite_repeat() {
    // 先建立一筆可重播的編輯，再做一次空範圍確認：重播暫存器不得被覆寫。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 2, 2, "seed");
    h.place_cursor(2, 2);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "R");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.cell_text(2, 2), "Rseed");

    put_cell(&mut h, 0, 0, "a");
    put_cell(&mut h, 1, 1, "b");
    select_rect(&mut h, 0, 0, 1, 1);
    h.press(KeyCode::Char('a'));
    h.press(KeyCode::Enter);
    assert_eq!(h.state.undo_depth(), 1, "empty confirm must not push");

    // `.` 仍重播先前的單格編輯（C3 的整格結果），不是空的範圍編輯。
    h.place_cursor(4, 0);
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.cell_text(4, 0), "Rseed");
    assert_eq!(h.state.undo_depth(), 2);
}

#[test]
fn visual_single_cell_a_matches_normal_append() {
    let mut baseline = Harness::new(80, 20);
    put_cell(&mut baseline, 0, 0, "Hi");
    baseline.press(KeyCode::Char('a'));
    type_str(&mut baseline, "X");
    baseline.press(KeyCode::Esc);

    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "Hi");
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('a'));
    assert_eq!(h.state.mode(), Mode::Insert);
    type_str(&mut h, "X");
    h.press(KeyCode::Esc);

    assert_eq!(h.state.cell_text(0, 0), "HiX");
    assert_eq!(h.state.cell(0, 0), baseline.state.cell(0, 0));
    assert_eq!(h.state.cursor(), baseline.state.cursor());
    assert_eq!(h.state.undo_depth(), baseline.state.undo_depth());
    assert_eq!(h.state.last_undo_label(), baseline.state.last_undo_label());
    assert_eq!(h.state.selection().anchor, None, "no residual selection");
}

#[test]
fn visual_single_cell_i_matches_normal_insert() {
    use crate::model::Value;
    let mut baseline = Harness::new(80, 20);
    put_cell(&mut baseline, 0, 0, "Hi");
    baseline.press(KeyCode::Char('i'));
    type_str(&mut baseline, "X");
    baseline.press(KeyCode::Enter);

    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "Hi");
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('i'));
    assert_eq!(h.state.mode(), Mode::Insert);
    type_str(&mut h, "X");
    h.press(KeyCode::Enter);

    assert_eq!(h.state.cell_text(0, 0), "XHi");
    assert_eq!(h.state.cell(0, 0), baseline.state.cell(0, 0));
    assert_eq!(h.state.value(0, 0), Value::Text("XHi".to_string()));
    assert_eq!(h.state.cursor(), baseline.state.cursor());
    assert_eq!(h.state.undo_depth(), baseline.state.undo_depth());
    assert_eq!(h.state.last_undo_label(), baseline.state.last_undo_label());
    assert_eq!(h.state.selection().anchor, None, "no residual selection");
}

#[test]
fn range_edit_anchored_content_survives_navigation() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "B");
    put_cell(&mut h, 0, 1, "C");
    select_rect(&mut h, 0, 0, 0, 1);

    h.press(KeyCode::Char('i'));
    type_str(&mut h, "X");
    // Delete／Left／Home／Backspace 都不能跨進錨定內容。
    h.press(KeyCode::Delete);
    h.press(KeyCode::Left);
    h.press(KeyCode::Home);
    h.press(KeyCode::Backspace);
    h.press(KeyCode::Esc);

    assert_eq!(h.state.cell_text(0, 0), "XB");
    assert_eq!(h.state.cell_text(0, 1), "XC");
    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(h.state.status(), Some("已套用 2 格"));
}

#[test]
fn range_edit_esc_confirms_stay_and_tab_confirms_right() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "a");
    put_cell(&mut h, 0, 1, "b");
    select_rect(&mut h, 0, 0, 0, 1);

    h.press(KeyCode::Char('i'));
    type_str(&mut h, "X");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor(), (0, 1), "Esc confirms and stays");
    assert_eq!(h.state.cell_text(0, 0), "Xa");
    assert_eq!(h.state.cell_text(0, 1), "Xb");
    assert_eq!(h.state.undo_depth(), 1);

    // Tab：確認整區後右移一格。
    put_cell(&mut h, 2, 0, "c");
    put_cell(&mut h, 2, 1, "d");
    select_rect(&mut h, 2, 0, 2, 1);
    h.press(KeyCode::Char('a'));
    type_str(&mut h, "Y");
    h.press(KeyCode::Tab);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor(), (2, 2), "Tab confirms and moves right");
    assert_eq!(h.state.cell_text(2, 0), "cY");
    assert_eq!(h.state.cell_text(2, 1), "dY");
    assert_eq!(h.state.undo_depth(), 2);
}

#[test]
fn range_edit_terminal_paste_stays_in_the_session() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "a");
    put_cell(&mut h, 0, 1, "b");
    select_rect(&mut h, 0, 0, 0, 1);

    h.press(KeyCode::Char('i'));
    h.paste("a\nb");
    h.render();

    // 整段只進插入段：不分段落格、不提交、格游標不動，仍留在 Insert。
    assert_eq!(h.state.mode(), Mode::Insert);
    assert_eq!(
        h.state.cursor(),
        (0, 1),
        "paste must not move the cell cursor"
    );
    assert_eq!(h.state.undo_depth(), 0, "paste must not commit a cell");
    assert_eq!(h.state.cell_text(0, 0), "a", "no cell was written by paste");
    assert_eq!(h.state.cell_text(0, 1), "b");
    // 畫面：矩形內看到「貼上的插入段＋錨定內容」，換行顯示成 `⏎`。
    let row = screen_row(&h, screen_cell(&h, "A", "1").1);
    assert!(
        row.contains("a⏎ba"),
        "the preview must show the pasted insert text:\n{row}"
    );
    assert!(
        h.buffer_text().contains("[I]"),
        "paste must keep the Insert session:\n{}",
        h.buffer_text()
    );
}

#[test]
fn range_edit_is_unavailable_with_vim_disabled() {
    // Vim 關閉時 Visual 只能由滑鼠拖曳建立（#105）；`i`／`a` 必須沒有動作。
    let mut h = Harness::new(80, 20);
    h.state.set_vim(false);
    put_cell(&mut h, 0, 0, "a");
    put_cell(&mut h, 1, 1, "b");
    h.render();
    let (x0, y0) = screen_cell(&h, "A", "1");
    let (x1, y1) = screen_cell(&h, "B", "2");
    left_click(&mut h, x0, y0);
    left_drag(&mut h, x1, y1);
    assert_eq!(h.state.mode(), Mode::Visual);
    let bounds = h.state.selected_bounds();
    let anchor = h.state.selection().anchor;

    h.press(KeyCode::Char('i'));
    h.press(KeyCode::Char('a'));

    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(h.state.selected_bounds(), bounds);
    assert_eq!(h.state.selection().anchor, anchor);
    assert!(h.state.editor().is_none());
    assert_eq!(h.state.undo_depth(), 0);
    assert_eq!(h.state.cell_text(0, 0), "a");
    assert_eq!(h.state.cell_text(1, 1), "b");
}

#[test]
fn range_edit_mouse_click_confirms_region_then_moves() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "a");
    put_cell(&mut h, 0, 1, "b");
    select_rect(&mut h, 0, 0, 0, 1);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "X");
    h.render();

    let (x, y) = screen_cell(&h, "D", "4");
    left_click(&mut h, x, y);

    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor(), (3, 3), "click moves after the commit");
    assert_eq!(h.state.selection().anchor, None);
    assert_eq!(h.state.cell_text(0, 0), "Xa");
    assert_eq!(h.state.cell_text(0, 1), "Xb");
    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(h.state.last_undo_label(), Some("範圍編輯 1x2"));
}

#[test]
fn range_edit_undo_redo_roundtrip() {
    let mut h = Harness::new(80, 20);
    stage_range_edit_mixed(&mut h);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "x");
    h.press(KeyCode::Enter);
    assert_eq!(h.state.undo_depth(), 1);

    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.cell_text(0, 0), "alpha");
    assert_eq!(
        h.state.cell(0, 1).formula.as_ref().map(|f| f.as_str()),
        Some("=1+1")
    );
    assert_eq!(h.state.cell_text(2, 1), "");
    assert_eq!(h.state.redo_depth(), 1);

    h.press_with_mods(KeyCode::Char('r'), KeyModifiers::CONTROL);
    assert_eq!(h.state.cell_text(0, 0), "xalpha");
    assert_eq!(h.state.cell_text(0, 1), "x=1+1");
    assert_eq!(h.state.cell_text(2, 1), "x");
    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(h.state.redo_depth(), 0);
}

// ---- 範圍編輯重播（#111）：`.` 在當前格重播同尺寸的範圍編輯。 ----

#[test]
fn range_edit_repeat_replays_region_size() {
    // 完成一次 3x2 的 `a` 後移到別處按 `.`：以當前格為左上，同尺寸、同插入段、
    // 同插入側重播，整區一筆提交；重播不重新記錄暫存器。
    let mut h = Harness::new(80, 20);
    stage_range_edit_mixed(&mut h);
    h.press(KeyCode::Char('a'));
    type_str(&mut h, "x");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.undo_depth(), 1);

    // 目標區先放文字：`a` 的插入段必須接在每一格尾端（方向被保留）。
    for (row, col, text) in [
        (5, 4, "p"),
        (5, 5, "q"),
        (6, 4, "r"),
        (6, 5, "s"),
        (7, 4, "t"),
        (7, 5, "=1+1"),
    ] {
        put_cell(&mut h, row, col, text);
    }
    h.place_cursor(5, 4);
    h.press(KeyCode::Char('.'));

    assert_eq!(h.state.cell_text(5, 4), "px");
    assert_eq!(h.state.cell_text(5, 5), "qx");
    assert_eq!(h.state.cell_text(6, 4), "rx");
    assert_eq!(h.state.cell_text(6, 5), "sx");
    assert_eq!(h.state.cell_text(7, 4), "tx");
    // 公式格尾端接字變成解析失敗的公式：重播沿用 #109 的公式錯誤尾註。
    assert_eq!(h.state.formula_text(7, 5).as_deref(), Some("=1+1x"));
    assert_eq!(h.state.undo_depth(), 2, "replay is one more undo entry");
    assert_eq!(h.state.last_undo_label(), Some("範圍編輯 3x2"));
    assert_eq!(h.state.status(), Some("已套用 6 格（1 格公式錯誤）"));
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor(), (5, 4), "replay must not move the cursor");

    // 重播不覆寫暫存器：第二次 `.` 仍是同一個 3x2 命令。
    h.place_cursor(10, 2);
    h.press(KeyCode::Char('.'));
    for row in 10..=12 {
        for col in 2..=3 {
            assert_eq!(h.state.cell_text(row, col), "x");
        }
    }
    assert_eq!(h.state.undo_depth(), 3);
    assert_eq!(h.state.last_undo_label(), Some("範圍編輯 3x2"));
}

#[test]
fn range_edit_repeat_clamps_to_grid_edge() {
    // 重播區域碰到表邊界時夾到表內：不報錯、不留部分結果，標籤與狀態用
    // 夾取後的有效尺寸；暫存器仍記原尺寸。
    let mut h = Harness::new(80, 20);
    select_rect(&mut h, 0, 0, 2, 1);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "x");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(h.state.last_undo_label(), Some("範圍編輯 3x2"));

    // 最後兩列、最後一欄：列夾成 2、欄夾成 1。
    let edge_row = MAX_ROWS - 2;
    let edge_col = MAX_COLS - 1;
    h.place_cursor(edge_row, edge_col);
    h.press(KeyCode::Char('.'));

    assert_eq!(h.state.cell_text(edge_row, edge_col), "x");
    assert_eq!(h.state.cell_text(edge_row + 1, edge_col), "x");
    assert_eq!(
        h.state.cell_text(edge_row, edge_col - 1),
        "",
        "cells outside the clamped region must stay untouched"
    );
    assert_eq!(h.state.undo_depth(), 2);
    assert_eq!(h.state.last_undo_label(), Some("範圍編輯 2x1"));
    assert_eq!(h.state.status(), Some("已套用 2 格"));

    // 最後一列、最後一欄：兩個軸都夾成 1x1，仍是一筆提交。
    h.place_cursor(MAX_ROWS - 1, MAX_COLS - 1);
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.cell_text(MAX_ROWS - 1, MAX_COLS - 1), "xx");
    assert_eq!(h.state.undo_depth(), 3);
    assert_eq!(h.state.last_undo_label(), Some("範圍編輯 1x1"));
    assert_eq!(h.state.status(), Some("已套用 1 格"));

    // 重播不覆寫暫存器：離開邊界後 `.` 仍是原本的 3x2。
    h.place_cursor(10, 10);
    h.press(KeyCode::Char('.'));
    for row in 10..=12 {
        for col in 10..=11 {
            assert_eq!(h.state.cell_text(row, col), "x");
        }
    }
    assert_eq!(h.state.undo_depth(), 4);
    assert_eq!(h.state.last_undo_label(), Some("範圍編輯 3x2"));
    assert_eq!(h.state.status(), Some("已套用 6 格"));
    assert_eq!(h.state.cursor(), (10, 10));
}

#[test]
fn range_edit_repeat_noop_keeps_history_and_register() {
    // 插入段是空白：文字格會多出空白（原命令因此被記錄），但數字格與公式格
    // 重新分類後與原字串相同；重播到只有數字／公式的區域即 no-op。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "abc");
    put_cell(&mut h, 1, 0, "42");
    select_rect(&mut h, 0, 0, 1, 0);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, " ");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.cell_text(0, 0), " abc");
    assert_eq!(h.state.cell_text(1, 0), "42");
    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(h.state.last_undo_label(), Some("範圍編輯 2x1"));

    put_cell(&mut h, 5, 5, "42");
    put_cell(&mut h, 6, 5, "=1+1");
    let before = h.state.workbook_snapshot();
    let status_before = h.state.status().map(str::to_string);
    h.place_cursor(5, 5);
    h.press(KeyCode::Char('.'));

    assert_eq!(
        h.state.workbook_snapshot(),
        before,
        "no-op replay must not write any cell"
    );
    assert_eq!(h.state.undo_depth(), 1, "no-op replay pushes no history");
    assert_eq!(
        h.state.status(),
        status_before.as_deref(),
        "no-op replay must stay silent"
    );
    assert_eq!(h.state.last_undo_label(), Some("範圍編輯 2x1"));
    assert_eq!(h.state.cursor(), (5, 5));

    // 暫存器未被覆寫：`.` 到文字格仍以 2x1、插入段空白、前綴重播。
    put_cell(&mut h, 8, 8, "xyz");
    h.place_cursor(8, 8);
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.cell_text(8, 8), " xyz");
    assert_eq!(h.state.cell_text(9, 8), "");
    assert_eq!(h.state.undo_depth(), 2);
    assert_eq!(h.state.last_undo_label(), Some("範圍編輯 2x1"));
    assert_eq!(h.state.status(), Some("已套用 1 格"));
}

// ---- 範圍編輯預覽與說明（#110） ----

#[test]
fn single_cell_insert_and_append_dot_repeat_unchanged() {
    // #111：單格 `i`／`a` 的 `.` 仍重播整格文字與確認鍵移動，不因範圍編輯改變。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "abc");
    h.press(KeyCode::Char('a'));
    type_str(&mut h, "X");
    h.press(KeyCode::Tab);
    assert_eq!(h.state.cell_text(0, 0), "abcX");
    assert_eq!(h.state.cursor(), (0, 1));

    h.press(KeyCode::Char('.'));
    assert_eq!(
        h.state.cell_text(0, 1),
        "abcX",
        "dot must replay the whole final text"
    );
    assert_eq!(h.state.cursor(), (0, 2), "dot applies the confirm move");
    assert_eq!(h.state.undo_depth(), 2);
    assert_eq!(h.state.last_undo_label(), Some("編輯 B1"));

    // `i`：同樣的整格重播（Enter 下移）。
    put_cell(&mut h, 4, 0, "seed");
    h.place_cursor(4, 0);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "P");
    h.press(KeyCode::Enter);
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.cell_text(5, 0), "Pseed");
    assert_eq!(h.state.cursor(), (6, 0));
    assert_eq!(h.state.undo_depth(), 4);
}

#[test]
fn range_edit_help_descriptions_cover_visual_and_keep_keys() {
    // 只改 `desc`：`i`／`a` 的 key 與所在群不變，說明涵蓋 Visual 整區。
    let entries = crate::vim::help_entries();
    let i: Vec<_> = entries.iter().filter(|entry| entry.key == "i").collect();
    let a: Vec<_> = entries.iter().filter(|entry| entry.key == "a").collect();
    assert_eq!(i.len(), 1, "directory must have exactly one i entry");
    assert_eq!(a.len(), 1, "directory must have exactly one a entry");
    assert_eq!(i[0].desc, "文首編輯（Visual 整區）");
    assert_eq!(a[0].desc, "文尾編輯（Visual 整區）");
    assert_eq!(i[0].group, "Insert");
    assert_eq!(a[0].group, "Insert");

    let mut h = Harness::new(120, 90);
    h.press(KeyCode::Char('?'));
    h.render();
    let text = compact(&h.buffer_text());
    for want in ["文首編輯（Visual 整區）", "文尾編輯（Visual 整區）"] {
        assert!(
            text.contains(&compact(want)),
            "help overlay must show {want}:\n{}",
            h.buffer_text()
        );
    }
}

#[test]
fn range_edit_multiline_insert_lands_in_every_cell() {
    use crate::model::Value;
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "a");
    put_cell(&mut h, 0, 1, "b");
    put_cell(&mut h, 1, 0, "c");
    select_rect(&mut h, 0, 0, 1, 1);

    h.press(KeyCode::Char('i'));
    h.render();
    // 作用格的多行緩衝本來就會依 ADR-0009 長高；預覽列（第 1 列）不得被
    // 撐高，所以用第 2 列的起點觀察「預覽不參與版面」。
    let layout_row2 = screen_cell(&h, "A", "2");
    type_str(&mut h, "x");
    h.press_with_mods(KeyCode::Char('j'), KeyModifiers::CONTROL);
    type_str(&mut h, "y");
    assert_eq!(h.state.mode(), Mode::Insert);
    h.render();

    // 預覽是單列：格內換行顯示成既有 `⏎` 佔位，破口之後的插入段仍看得到。
    let row1 = screen_row(&h, screen_cell(&h, "A", "1").1);
    assert!(
        row1.contains("x⏎ya"),
        "A1 preview must show the break placeholder:\n{row1}"
    );
    assert!(
        row1.contains("x⏎yb"),
        "B1 preview must show the text after the break:\n{row1}"
    );
    let row2 = screen_row(&h, screen_cell(&h, "A", "2").1);
    assert!(
        row2.contains("x⏎yc"),
        "A2 preview must show the text after the break:\n{row2}"
    );
    assert_eq!(
        screen_cell(&h, "A", "2"),
        layout_row2,
        "the multiline preview must keep the preview row single-line"
    );

    // 確認：每一格都寫入含格內換行的同一個插入段，值仍是文字。
    h.press(KeyCode::Enter);
    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(h.state.status(), Some("已套用 4 格"));
    for (row, col, want) in [
        (0, 0, "x\nya"),
        (0, 1, "x\nyb"),
        (1, 0, "x\nyc"),
        (1, 1, "x\ny"),
    ] {
        assert_eq!(h.state.cell_text(row, col), want, "cell ({row},{col})");
        assert_eq!(h.state.formula_text(row, col), None);
        assert!(
            matches!(h.state.value(row, col), Value::Text(v) if v.contains('\n')),
            "cell ({row},{col}) must keep the line break in its text value"
        );
    }

    // 佔位先算進顯示寬再截斷：欄寬 5 時看得到 `xxxx⏎`，不會先把換行截掉。
    let mut n = Harness::new(80, 20);
    n.stage_col_width(0, 5);
    put_cell(&mut n, 0, 0, "a");
    put_cell(&mut n, 0, 1, "b");
    select_rect(&mut n, 0, 0, 0, 1);
    n.press(KeyCode::Char('i'));
    type_str(&mut n, "xxxx");
    n.press_with_mods(KeyCode::Char('j'), KeyModifiers::CONTROL);
    type_str(&mut n, "y");
    n.render();
    let row = screen_row(&n, screen_cell(&n, "A", "1").1);
    assert!(
        row.contains("xxxx⏎"),
        "the break placeholder must be measured before truncation:\n{row}"
    );
}

#[test]
fn range_edit_preview_shows_composed_text() {
    use ratatui::style::{Color, Modifier};
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "alpha");
    put_cell(&mut h, 0, 1, "=5*7");
    put_cell(&mut h, 1, 0, "beta");
    put_cell(&mut h, 1, 1, "42");
    put_cell(&mut h, 2, 0, "tail");
    put_cell(&mut h, 2, 1, "0123456789AB");
    h.recalc_for_test();
    select_rect(&mut h, 0, 0, 2, 1);

    h.press(KeyCode::Char('i'));
    type_str(&mut h, "x");
    h.render();

    // 五個非作用格：插入段 + 錨定內容；公式格是組合後的原文，不是值。
    let row1 = screen_row(&h, screen_cell(&h, "A", "1").1);
    assert!(row1.contains("xalpha"), "A1 preview must compose:\n{row1}");
    assert!(
        row1.contains("x=5*7"),
        "formula preview must be the raw composed text:\n{row1}"
    );
    assert!(
        !row1.contains("35"),
        "formula preview must not evaluate:\n{row1}"
    );
    let row2 = screen_row(&h, screen_cell(&h, "A", "2").1);
    assert!(row2.contains("xbeta"), "A2 preview must compose:\n{row2}");
    assert!(row2.contains("x42"), "B2 preview must compose:\n{row2}");
    let row3 = screen_row(&h, screen_cell(&h, "A", "3").1);
    assert!(row3.contains("xtail"), "A3 preview must compose:\n{row3}");
    // 作用格仍是編輯器的 paint：長錨定內容格內捲動、游標反白都照舊。
    assert!(
        row3.contains("x0123456789A"),
        "active cell must keep the editor scroll window:\n{row3}"
    );

    // 預覽格暗色、保留選取底色；作用格不是預覽樣式。
    let (ax, ay) = screen_cell(&h, "A", "1");
    let (fg, bg, modifier) = cell_style(&h, ax, ay);
    assert_eq!(fg, Color::DarkGray, "preview text must be dim");
    assert!(
        modifier.contains(Modifier::ITALIC),
        "preview text must be dim"
    );
    assert_eq!(bg, Color::Yellow, "preview must keep the selection bg");
    let (bx, by) = screen_cell(&h, "B", "3");
    let (active_fg, active_bg, active_modifier) = cell_style(&h, bx, by);
    assert_ne!(
        active_fg,
        Color::DarkGray,
        "active cell keeps the editor paint"
    );
    assert_eq!(active_bg, Color::Blue, "active cell keeps the cursor bg");
    assert!(!active_modifier.contains(Modifier::ITALIC));
    // 游標格（第二個字元）仍是反白。
    assert_eq!(
        cell_style(&h, bx + 1, by).1,
        Color::White,
        "cursor cell must stay reverse-video"
    );

    // 刪字：預覽同步回到「插入段為空」的組合文字（公式格仍是原文）。
    h.press(KeyCode::Backspace);
    h.render();
    let row1 = screen_row(&h, screen_cell(&h, "A", "1").1);
    assert!(
        row1.contains("alpha"),
        "A1 must return to its content:\n{row1}"
    );
    assert!(
        row1.contains("=5*7"),
        "empty insert must preview the raw formula:\n{row1}"
    );
    assert!(
        !row1.contains("35"),
        "preview must stay raw after deleting:\n{row1}"
    );
    assert!(!row1.contains("xalpha"), "preview must be gone:\n{row1}");

    // 再打一次，Ctrl-C 取消：畫面回到確實的內容、選取保留。
    type_str(&mut h, "x");
    h.render();
    h.press_with_mods(KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert_eq!(h.state.mode(), Mode::Visual);
    h.render();
    let row1 = screen_row(&h, screen_cell(&h, "A", "1").1);
    assert!(row1.contains("alpha"), "cancel must restore A1:\n{row1}");
    assert!(
        row1.contains("35"),
        "cancel must restore the formula value:\n{row1}\n{}",
        h.buffer_text()
    );
    assert!(
        !row1.contains("xalpha"),
        "cancel must drop the preview:\n{row1}"
    );
    let (fg, bg, modifier) = cell_style(&h, ax, ay);
    assert_ne!(fg, Color::DarkGray, "cancel must drop the dim style");
    assert!(!modifier.contains(Modifier::ITALIC));
    assert_eq!(bg, Color::Yellow, "cancel must keep the selection");

    // `a`：預覽是錨定內容 + 插入段（方向由編輯器的錨定端決定）。
    h.press(KeyCode::Char('a'));
    type_str(&mut h, "y");
    h.render();
    let row1 = screen_row(&h, screen_cell(&h, "A", "1").1);
    assert!(
        row1.contains("alphay"),
        "`a` preview must append after the content:\n{row1}"
    );
    assert!(
        row1.contains("=5*7y"),
        "`a` preview must append to the raw formula:\n{row1}"
    );
    let row2 = screen_row(&h, screen_cell(&h, "A", "2").1);
    assert!(row2.contains("betay"), "`a` must append to A2:\n{row2}");
    assert!(row2.contains("42y"), "`a` must append to B2:\n{row2}");

    // 作用格的 `⏎` 佔位照一般 Insert；矩形內其他格仍顯示預覽。
    let mut t = Harness::new(80, 20);
    put_cell(&mut t, 0, 0, "ab\ncd");
    put_cell(&mut t, 0, 1, "z");
    t.place_cursor(0, 0);
    t.press(KeyCode::Char('v'));
    t.press(KeyCode::Char('l'));
    t.press(KeyCode::Char('h'));
    t.press(KeyCode::Char('i'));
    t.press(KeyCode::Right);
    t.press(KeyCode::Right);
    t.render();
    let row = screen_row(&t, screen_cell(&t, "A", "1").1);
    assert!(
        row.contains("ab⏎"),
        "active cell must keep the break placeholder:\n{row}"
    );
    assert!(
        row.contains("z"),
        "non-active cell must stay visible:\n{row}"
    );
}

#[test]
fn range_edit_preview_does_not_change_layout() {
    // 長插入段：預覽截斷到欄寬，欄寬、列高與右鄰格既有文字都不動。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "a");
    put_cell(&mut h, 0, 1, "b");
    put_cell(&mut h, 0, 2, "neighbour");
    select_rect(&mut h, 0, 0, 0, 1);
    h.press(KeyCode::Char('i'));
    h.render();
    let before_c = screen_cell(&h, "C", "1");
    let before_d = screen_cell(&h, "D", "1");
    let before_row2 = screen_cell(&h, "A", "2");

    type_str(&mut h, "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ");
    h.render();

    let row = screen_row(&h, screen_cell(&h, "A", "1").1);
    assert!(
        row.contains("0123456789AB"),
        "the preview must be truncated to the column width:\n{row}"
    );
    assert!(
        row.contains("neighbour"),
        "the right neighbour must keep its text:\n{row}"
    );
    assert_eq!(
        screen_cell(&h, "C", "1"),
        before_c,
        "preview must not change the column width"
    );
    assert_eq!(
        screen_cell(&h, "D", "1"),
        before_d,
        "preview must not change the column width"
    );
    assert_eq!(
        screen_cell(&h, "A", "2"),
        before_row2,
        "preview must not change the row height"
    );

    // W 開啟、矩形內的非作用格比作用格長：預覽再多字也不撐高列高。
    let mut w = Harness::new(80, 20);
    let long = "0123456789".repeat(6);
    put_cell(&mut w, 0, 0, &long);
    put_cell(&mut w, 0, 1, "b");
    w.press(KeyCode::Char('W'));
    select_rect(&mut w, 0, 0, 0, 1);
    w.press(KeyCode::Char('i'));
    w.render();
    let before_next = screen_cell(&w, "A", "2").1;
    type_str(&mut w, "x");
    w.render();
    assert_eq!(
        screen_cell(&w, "A", "2").1,
        before_next,
        "wrapped row height must stay derived from real content:\n{}",
        w.buffer_text()
    );
}

// ---- ODS 開啟與公式（#128） ----

#[test]
fn colon_e_ods_resets_cursor_and_history_like_a_new_document() {
    // #123 US31：開啟新格式後游標回第一張表 A1、undo／redo 清空；
    // 與既有的 CSV／xlsx 換文件語義一致。
    let mut h = Harness::new(120, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "draft");
    h.press(KeyCode::Esc);
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.undo_depth(), 0, "setup must leave one redo entry");
    assert_eq!(h.state.redo_depth(), 1);
    h.place_cursor(2, 1);
    h.stage_viewport_anchor(2, 1);

    let path = committed_fixture("ods/formulas.ods");
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));
    assert_eq!(h.state.cursor(), (0, 0), "cursor must return to A1");
    assert_eq!(h.state.active_sheet(), 0);
    assert_eq!(h.state.undo_depth(), 0);
    assert_eq!(h.state.redo_depth(), 0);
    let viewport = h.state.viewport();
    assert_eq!((viewport.top, viewport.left), (0, 0), "viewport must reset");
}

#[test]
fn colon_e_opens_ods_with_a1_formula_in_the_formula_line_and_recalcs() {
    // #128（Seam 2）：ODS 的 `of:=` 方言不進公式欄；開檔後改依賴會重算，
    // 公式欄仍是 A1 語法。
    use crate::model::Value;
    let mut h = Harness::new(120, 20);
    let path = committed_fixture("ods/formulas.ods");
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));
    assert_eq!(h.state.status(), Some(read_only_status(&path).as_str()));
    assert_eq!(h.state.sheet_name(0), Some("Sheet1"));
    assert_eq!(h.state.sheet_name(1), Some("Other"));

    // 公式欄顯示正規化後的 A1 語法（不是 `of:=SUM([.A1:.B2])`）。
    h.place_cursor(0, 2);
    assert_eq!(h.state.formula_text(0, 2), Some("=SUM(A1:B2)".to_string()));
    h.render();
    assert!(
        h.status_rows()[1].contains("=SUM(A1:B2)"),
        "formula line must show A1 syntax, got: {}",
        h.status_rows()[1]
    );
    // 跨表公式也正規化（SheetJS 方言 `Other![.A1]`）。
    assert_eq!(h.state.formula_text(2, 2), Some("=Other!A1+1".to_string()));
    assert_eq!(
        h.state.value(0, 2),
        Value::Number(10.0),
        "the file's cached value loads before any recalc"
    );

    // 改 A1（1 → 10）後 C1 重算：10+3+2+4 = 19。
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('a'));
    h.press(KeyCode::Char('0'));
    h.press(KeyCode::Esc);
    assert_eq!(h.state.value(0, 0), Value::Number(10.0));
    assert_eq!(h.state.value(0, 2), Value::Number(19.0));
    h.place_cursor(0, 2);
    h.render();
    assert!(
        h.buffer_text().contains("19"),
        "the grid must show the recalced formula"
    );
    assert!(
        h.status_rows()[1].contains("=SUM(A1:B2)"),
        "the formula line keeps A1 syntax after recalc"
    );
}

#[test]
fn colon_e_ods_reports_dropped_formulas_in_the_open_notice() {
    // #128：解析不了的 ODS 公式退回只有值，狀態列以既有括號組提示。
    let mut h = Harness::new(200, 20);
    let path = committed_fixture("ods/issues.ods");
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));
    let expected = format!(
        "已開啟 {}（部分公式未載入 1 格；{}）",
        path.display(),
        crate::format::READ_ONLY_SAVE_HINT
    );
    assert_eq!(h.state.status(), Some(expected.as_str()));
    h.render();
    assert!(
        h.status_rows()[0].contains("部分公式未載入 1 格"),
        "status row must expose the dropped formula count, got: {}",
        h.status_rows()[0]
    );
}

#[test]
fn colon_w_from_ods_rejects_ods_target_and_saves_xlsx_with_formulas() {
    // #128（Seam 2）：ODS 只能讀；`:w out.ods` 被拒，`:w out.xlsx` 寫出
    // 正規化後的公式與快取值。
    use crate::model::Value;
    let mut h = Harness::new(200, 20);
    let path = committed_fixture("ods/formulas.ods");
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));

    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("excel-rs-ods-save-{stamp}"));
    std::fs::create_dir_all(&dir).expect("create save dir");
    let out_ods = dir.join("out.ods");
    assert!(!type_cmd(&mut h, &format!("w {}", out_ods.display())));
    assert_eq!(
        h.state.status(),
        Some(crate::format::SAVE_TARGET_REASON),
        "a .ods save target is refused with the shared reason"
    );
    assert!(!out_ods.exists(), "the refused save must not create a file");

    let out_xlsx = dir.join("out.xlsx");
    assert!(!type_cmd(&mut h, &format!("w {}", out_xlsx.display())));
    assert_eq!(
        h.state.status(),
        Some(format!("已存檔 {}", out_xlsx.display()).as_str())
    );
    let back = crate::io::load_workbook(&out_xlsx).expect("saved xlsx must load");
    assert_eq!(back.sheet_count(), 2);
    assert_eq!(back.sheets[0].name, "Sheet1");
    assert_eq!(back.sheets[1].name, "Other");
    assert_eq!(
        back.sheets[0]
            .get(0, 2)
            .formula
            .map(|f| f.as_str().to_string()),
        Some("=SUM(A1:B2)".to_string()),
        "the A1 formula must survive the save"
    );
    assert_eq!(back.sheets[0].get(0, 2).value, Value::Number(10.0));
    assert_eq!(
        back.sheets[0]
            .get(2, 2)
            .formula
            .map(|f| f.as_str().to_string()),
        Some("=Other!A1+1".to_string())
    );
    let _ = std::fs::remove_dir_all(&dir);
}
