//! 全螢幕覆蓋協定：一次只開一個、開啟前快照、每幀幾何與夾取、每份規格
//! 一張鍵表（兩份清單共用同一張）。
//!
//! 四個覆蓋 —— 按鍵綁定一覽、公式速查、書籤清單、工作表清單 —— 的差異收
//! 在四份 [`Spec`] 資料；狀態、開啟／關閉、捲動、游標、夾取與按鍵處理只有
//! 這一條路徑（ADR-0051）。`ui` 仍只排版：框、列內容與純幾何函式留在 `ui`，
//! 本模組單向取用，`ui` 不依賴本模組。

use crossterm::event::{KeyCode, KeyModifiers};
use ratatui::layout::Rect;

use crate::ui::{self, OverlayKind};
use crate::vim::Mode;

/// 覆蓋層滾輪一次的內容行數（`Line(±3)`；#107、ADR-0045 §2）。
const WHEEL_STEP: isize = 3;

/// 開啟前的互動狀態：關閉時原樣交回 `app` 還原。
///
/// 一覽與清單開著時不動這些欄位；速查在 Insert 開，關閉也只回 Insert。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Before {
    /// 開啟前的模式。
    pub mode: Mode,
    /// 開啟前的格游標 `(row, col)`。
    pub cursor: (usize, usize),
    /// 開啟前的選取錨點（Visual 保留）。
    pub anchor: Option<(usize, usize)>,
}

/// 每幀由 [`Overlay::layout`] 推導一次的幾何：之後按鍵與繪製都唯讀。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Geometry {
    /// 內容可見列數（已扣邊框、固定表頭、footer 與附加列；至少 1）。
    pub visible: usize,
    /// 垂直捲動上限（總行 - 可見，飽和 0）。
    pub max_scroll: usize,
    /// 水平偏移上限（只有一覽非 0；放得下時 0）。
    pub max_h_offset: usize,
    /// footer 上方是否保留一列（清單的規格要預覽、且有清單游標時）。
    pub reserved: bool,
    /// 內容區在畫面上的矩形（左右邊框內、footer 之上；高可以為 0）。
    ///
    /// 命中（[`Overlay::handle_click`]）用它，不是 [`Self::visible`]：
    /// 後者有 1 的下限，矮到只剩 footer 時仍說「可見 1 列」（ADR-0057）。
    pub content: Rect,
}

impl Default for Geometry {
    /// 第一次 [`Overlay::layout`] 之前的預設：可見 1 列、上限全 0，
    /// 因此任何捲動都不作用（正式路徑先畫再讀，見 ADR-0051 §2）。
    fn default() -> Self {
        Self {
            visible: 1,
            max_scroll: 0,
            max_h_offset: 0,
            reserved: false,
            content: Rect::default(),
        }
    }
}

/// 修飾鍵條件（三份語法不同，逐字凍結；ADR-0051 附錄 A／B）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mods {
    /// 只排除 Ctrl／Alt：Shift 一律不看（一覽、清單與速查的方向鍵）。
    Bare,
    /// 完全無修飾：Ctrl／Alt／Shift 都必須不存在（速查的關閉與 `j`／`k`）。
    Plain,
    /// 必帶 Ctrl、不帶 Alt，Shift 不看（一覽與清單的 `Ctrl-D`／`Ctrl-U`）。
    Ctrl,
    /// 必帶 Ctrl、不帶 Alt／Shift（速查的 `Ctrl-D`／`Ctrl-U`）。
    CtrlPlain,
}

impl Mods {
    /// 這個條件是否接受這組修飾鍵。
    fn matches(self, mods: KeyModifiers) -> bool {
        let ctrl = mods.contains(KeyModifiers::CONTROL);
        let alt = mods.contains(KeyModifiers::ALT);
        let shift = mods.contains(KeyModifiers::SHIFT);
        match self {
            Self::Bare => !ctrl && !alt,
            Self::Plain => !ctrl && !alt && !shift,
            Self::Ctrl => ctrl && !alt,
            Self::CtrlPlain => ctrl && !alt && !shift,
        }
    }
}

/// 一個覆蓋鍵能做的事（動作詞彙只有這一套；捲動與游標的差異由狀態決定）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    /// 關閉覆蓋（模式、游標與錨點由開啟前快照還原）。
    Close,
    /// 垂直一步：有清單游標移動游標，否則捲動。
    Line(isize),
    /// 半頁：同上，步長 `可見/2` 至少 1。
    Half(isize),
    /// 到頂（`gg`）。
    Top,
    /// 到底（`G`）。
    Bottom,
    /// 水平平移一欄（只有一覽有）。
    Column(isize),
    /// 清單 `Enter`：先關閉自己，再把列索引交回 `app`。
    Activate,
    /// `g` 待續：下一個 `g` 到頂（只有一覽有）。
    PendingG,
}

/// 一列鍵綁定：修飾條件、鍵與動作（逐列照 ADR-0051 附錄 A）。
pub struct Row {
    mods: Mods,
    key: KeyCode,
    action: Action,
}

impl Row {
    /// 一列（三個覆蓋的鍵表都是這個形狀的常數陣列）。
    const fn new(mods: Mods, key: KeyCode, action: Action) -> Self {
        Self { mods, key, action }
    }
}

/// 一份覆蓋規格：開啟條件、鍵表與兩個版面鉤子。
///
/// 內容行數不進規格：清單長度是活的，由呼叫端在 [`Overlay::layout`] 傳入
/// （ADR-0051 §1）。新增覆蓋＝一份規格＋一個 [`OverlayKind`]＋一個繪製
/// 函式＋它的內容來源（`app` 的 `draw_to`），不新增 `AppState` 欄位。
pub struct Spec {
    /// 這個模式下能不能開（單一開啟由 [`Overlay::open`] 保證）。
    pub open_in: fn(Mode) -> bool,
    /// 鍵表（逐列凍結，不得合併或統一三套修飾語法）。
    pub keys: &'static [Row],
    /// 依框內寬算出的水平偏移上限。
    pub h_limit: fn(usize) -> usize,
    /// 依框內寬算出的框內固定表頭列數。
    pub header_rows: fn(usize) -> usize,
    /// 是否有清單游標（清單類才有；空清單仍然沒有游標）。
    pub list_cursor: bool,
    /// footer 上方是否留一列附加列（只有書籤清單的顯示文字預覽有）。
    ///
    /// 與 [`Self::list_cursor`] 分開：工作表清單有游標，但沒有東西要預覽
    /// （ADR-0051 修訂）。
    pub preview: bool,
}

/// 按鍵綁定一覽的鍵表（`?`／`:help`；#21／#23／#199）。
///
/// 一覽對 Shift 不設防：垂直、水平與關閉只排除 Ctrl／Alt（ADR-0051
/// 附錄 B，`J`／`K`／`H`／`L`／`G` 本來就靠 Shift 產生）。
const HELP_KEYS: &[Row] = &[
    Row::new(Mods::Bare, KeyCode::Esc, Action::Close),
    Row::new(Mods::Bare, KeyCode::Char('?'), Action::Close),
    Row::new(Mods::Bare, KeyCode::Char('q'), Action::Close),
    Row::new(Mods::Bare, KeyCode::Char('Q'), Action::Close),
    Row::new(Mods::Bare, KeyCode::Char('g'), Action::PendingG),
    Row::new(Mods::Bare, KeyCode::Char('G'), Action::Bottom),
    Row::new(Mods::Bare, KeyCode::Char('j'), Action::Line(1)),
    Row::new(Mods::Bare, KeyCode::Char('J'), Action::Line(1)),
    Row::new(Mods::Bare, KeyCode::Char('k'), Action::Line(-1)),
    Row::new(Mods::Bare, KeyCode::Char('K'), Action::Line(-1)),
    Row::new(Mods::Bare, KeyCode::Down, Action::Line(1)),
    Row::new(Mods::Bare, KeyCode::Up, Action::Line(-1)),
    Row::new(Mods::Bare, KeyCode::Char('h'), Action::Column(-1)),
    Row::new(Mods::Bare, KeyCode::Char('H'), Action::Column(-1)),
    Row::new(Mods::Bare, KeyCode::Left, Action::Column(-1)),
    Row::new(Mods::Bare, KeyCode::Char('l'), Action::Column(1)),
    Row::new(Mods::Bare, KeyCode::Char('L'), Action::Column(1)),
    Row::new(Mods::Bare, KeyCode::Right, Action::Column(1)),
    Row::new(Mods::Ctrl, KeyCode::Char('d'), Action::Half(1)),
    Row::new(Mods::Ctrl, KeyCode::Char('D'), Action::Half(1)),
    Row::new(Mods::Ctrl, KeyCode::Char('u'), Action::Half(-1)),
    Row::new(Mods::Ctrl, KeyCode::Char('U'), Action::Half(-1)),
    Row::new(Mods::Bare, KeyCode::PageDown, Action::Half(1)),
    Row::new(Mods::Bare, KeyCode::PageUp, Action::Half(-1)),
];

/// 公式速查的鍵表（`F1`；#85）。
///
/// 速查只認無修飾的關閉與 `j`／`k`，`Ctrl-D`／`Ctrl-U` 另外排除 Shift：
/// 一覽的大小寫語義是它自己的契約，不套用到速查（#81 review）。
const CHEAT_SHEET_KEYS: &[Row] = &[
    Row::new(Mods::Plain, KeyCode::Esc, Action::Close),
    Row::new(Mods::Plain, KeyCode::F(1), Action::Close),
    Row::new(Mods::Plain, KeyCode::Char('q'), Action::Close),
    Row::new(Mods::Plain, KeyCode::Char('j'), Action::Line(1)),
    Row::new(Mods::Plain, KeyCode::Char('k'), Action::Line(-1)),
    Row::new(Mods::Bare, KeyCode::Down, Action::Line(1)),
    Row::new(Mods::Bare, KeyCode::Up, Action::Line(-1)),
    Row::new(Mods::CtrlPlain, KeyCode::Char('d'), Action::Half(1)),
    Row::new(Mods::CtrlPlain, KeyCode::Char('u'), Action::Half(-1)),
    Row::new(Mods::Bare, KeyCode::PageDown, Action::Half(1)),
    Row::new(Mods::Bare, KeyCode::PageUp, Action::Half(-1)),
];

/// 清單類覆蓋的鍵表（`:marks`／`:sheets`；#195／#196／#206）。
///
/// 只排除 Ctrl／Alt，Shift 不看（`Q`／`J`／`K`、`Ctrl-Shift-D`／`U` 都吃）；
/// 沒有水平與首尾的列（ADR-0051 附錄 A）。兩份規格共用同一張表，差異只有
/// 游標起點與要不要附加列。
const LIST_KEYS: &[Row] = &[
    Row::new(Mods::Bare, KeyCode::Esc, Action::Close),
    Row::new(Mods::Bare, KeyCode::Char('q'), Action::Close),
    Row::new(Mods::Bare, KeyCode::Char('Q'), Action::Close),
    Row::new(Mods::Bare, KeyCode::Enter, Action::Activate),
    Row::new(Mods::Bare, KeyCode::Char('j'), Action::Line(1)),
    Row::new(Mods::Bare, KeyCode::Char('J'), Action::Line(1)),
    Row::new(Mods::Bare, KeyCode::Char('k'), Action::Line(-1)),
    Row::new(Mods::Bare, KeyCode::Char('K'), Action::Line(-1)),
    Row::new(Mods::Bare, KeyCode::Down, Action::Line(1)),
    Row::new(Mods::Bare, KeyCode::Up, Action::Line(-1)),
    Row::new(Mods::Ctrl, KeyCode::Char('d'), Action::Half(1)),
    Row::new(Mods::Ctrl, KeyCode::Char('D'), Action::Half(1)),
    Row::new(Mods::Ctrl, KeyCode::Char('u'), Action::Half(-1)),
    Row::new(Mods::Ctrl, KeyCode::Char('U'), Action::Half(-1)),
    Row::new(Mods::Bare, KeyCode::PageDown, Action::Half(1)),
    Row::new(Mods::Bare, KeyCode::PageUp, Action::Half(-1)),
];

/// 按鍵綁定一覽：Normal／Visual 可開；只有它有圖例表頭與水平平移（#199）。
const HELP: Spec = Spec {
    open_in: |mode| matches!(mode, Mode::Normal | Mode::Visual),
    keys: HELP_KEYS,
    h_limit: crate::ui::help_max_h_offset,
    header_rows: crate::ui::help_legend_rows,
    list_cursor: false,
    preview: false,
};

/// 公式速查：命令列／搜尋輸入以外都能開（含 Insert；#85）。
const CHEAT_SHEET: Spec = Spec {
    open_in: |mode| !mode.is_cmd_input(),
    keys: CHEAT_SHEET_KEYS,
    h_limit: |_| 0,
    header_rows: |_| 0,
    list_cursor: false,
    preview: false,
};

/// 書籤清單：任何模式都能開（`:marks` 執行前一律先回 Normal；#195）。
const MARKS: Spec = Spec {
    open_in: |_| true,
    keys: LIST_KEYS,
    h_limit: |_| 0,
    header_rows: |_| 0,
    list_cursor: true,
    preview: true,
};

/// 工作表清單：任何模式都能開（`:sheets` 執行前一律先回 Normal；#206）。
///
/// 與書籤清單同一張鍵表，但游標由 `open` 的起始索引決定、且沒有附加列。
const SHEETS: Spec = Spec {
    open_in: |_| true,
    keys: LIST_KEYS,
    h_limit: |_| 0,
    header_rows: |_| 0,
    list_cursor: true,
    preview: false,
};

impl OverlayKind {
    /// 這個種類的規格；三個常數實例是本檔唯一的真相源。
    fn spec(self) -> &'static Spec {
        match self {
            Self::Help => &HELP,
            Self::CheatSheet => &CHEAT_SHEET,
            Self::Marks => &MARKS,
            Self::Sheets => &SHEETS,
        }
    }
}

/// 覆蓋按鍵處理完之後 `app` 要收尾的事（見 [`Overlay::handle_key`]）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// 覆蓋已關閉：還原這份開啟前快照。
    Closed(Before),
    /// 清單 `Enter`：覆蓋已關閉；先還原快照、再把第 `index` 列交給 `app`
    /// 解釋（書籤＝跳回字母、工作表＝切換表；ADR-0045 §5 先關後跳）。
    Jump {
        /// 被啟動的內容列索引（清單游標）。
        index: usize,
        /// 開啟前快照。
        before: Before,
    },
}

/// 一次只開一個的全螢幕覆蓋（ADR-0051 §1）。
///
/// 擁有開啟狀態、開啟前快照、捲動與游標、每幀幾何與夾取；`app` 只問
/// 「開著嗎、哪一個、目前偏移多少」。
#[derive(Debug, Default)]
pub struct Overlay {
    /// 目前開著的覆蓋（`None` ＝ 一般畫面）。
    kind: Option<OverlayKind>,
    /// 最近一次 [`Self::layout`] 推導的幾何。
    geometry: Geometry,
    /// 目前內容的行數（清單游標的尾端夾取依據；`open`／`layout` 更新）。
    content_len: usize,
    /// 垂直捲動偏移（清單為視窗偏移，只由 reveal 推導）。
    scroll: usize,
    /// 水平偏移（只有一覽會非 0）。
    h_offset: usize,
    /// 清單游標（清單類才有；空清單 `None`）。
    cursor: Option<usize>,
    /// `g` 待續（只有一覽的鍵表有 `g`；每個鍵都會消費它）。
    pending_g: bool,
    /// 開啟前要還原的互動狀態（開著時必有）。
    before: Option<Before>,
}

impl Overlay {
    /// 目前開著的覆蓋種類；沒有回 `None`。
    pub fn kind(&self) -> Option<OverlayKind> {
        self.kind
    }

    /// 是否有任何覆蓋開著（`handle_paste`／`render_frame` 的早退依據）。
    pub fn is_open(&self) -> bool {
        self.kind.is_some()
    }

    /// 垂直捲動偏移（清單為視窗偏移；已由最近的量測夾取）。
    pub fn scroll(&self) -> usize {
        self.scroll
    }

    /// 水平偏移（只有一覽非 0；已夾取）。
    pub fn h_offset(&self) -> usize {
        self.h_offset
    }

    /// 清單游標（清單類開著時可能有）。
    pub fn cursor(&self) -> Option<usize> {
        self.cursor
    }

    /// 最近一次量測的幾何；第一次 [`Self::layout`] 之前是
    /// [`Geometry::default`]（不可捲動）。
    pub fn geometry(&self) -> Geometry {
        self.geometry
    }

    /// 開啟一個覆蓋：回傳是否真的開了；已開著任何覆蓋時永不替換。
    ///
    /// `before` 是開啟前的互動狀態（模式、格游標、選取錨點），關閉時由
    /// [`Outcome`] 交回 `app` 還原。`list_len` 是清單項目數，只有
    /// [`Spec::list_cursor`] 的規格用得到（其餘覆蓋傳 0）。
    /// `initial_cursor` 是清單游標的起點：`None` 落在第一個（書籤清單），
    /// `Some(index)` 讓清單從指定的那一列開始（工作表清單＝作用中的表），
    /// 越界夾回尾端（ADR-0051 修訂）。成功一律由頂開始、清 `g` 待續、
    /// 幾何回到不可捲動的預設。
    pub fn open(
        &mut self,
        kind: OverlayKind,
        before: Before,
        list_len: usize,
        initial_cursor: Option<usize>,
    ) -> bool {
        if self.kind.is_some() {
            return false;
        }
        let spec = kind.spec();
        if !(spec.open_in)(before.mode) {
            return false;
        }
        self.kind = Some(kind);
        self.before = Some(before);
        self.geometry = Geometry::default();
        // 清單在第一次 `layout` 之前就能移動游標，尾端夾取要先有長度。
        self.content_len = list_len;
        self.scroll = 0;
        self.h_offset = 0;
        self.cursor = if spec.list_cursor && list_len > 0 {
            Some(initial_cursor.unwrap_or(0).min(list_len - 1))
        } else {
            None
        };
        self.pending_g = false;
        true
    }

    /// 每幀一次量測與夾取：縮放後的重新夾取只發生在這裡（ADR-0051 §2）。
    ///
    /// `content_len` 是這一幀的內容行數（一覽
    /// [`crate::ui::help_total_lines`]、速查與清單為各自的 `lines.len()`）。
    /// 可見列數由 [`Spec::header_rows`]（一覽的固定圖例）與 `reserved`
    /// （清單有預覽時 footer 上方留一列）推導；之後按鍵與繪製唯讀。
    /// 沒有覆蓋時不量測。
    pub fn layout(&mut self, area: Rect, content_len: usize) {
        let Some(kind) = self.kind else {
            return;
        };
        let spec = kind.spec();
        let inner_width = ui::overlay_inner_width(area.width);
        // 附加列（footer 上方那一列）是規格資料：有游標不等於有東西要預覽
        // （工作表清單有游標、沒有預覽；ADR-0051 修訂）。
        let reserved = self.cursor.is_some() && spec.preview;
        let header_rows = (spec.header_rows)(inner_width);
        let visible = ui::overlay_content_lines(area.height, header_rows, reserved);
        self.content_len = content_len;
        self.geometry = Geometry {
            visible,
            max_scroll: ui::overlay_max_scroll(content_len, visible),
            max_h_offset: (spec.h_limit)(inner_width),
            reserved,
            content: ui::overlay_content_rect(area, header_rows, reserved),
        };
        self.clamp();
    }

    /// 覆蓋開著時處理一個鍵：查 [`Spec::keys`]。
    ///
    /// 未命中的鍵回 `None`（吞掉、覆蓋不關、`g` 待續照樣清掉）；命中的
    /// 關閉鍵先關閉自己再回 [`Outcome::Closed`]，清單 `Enter` 先關閉自己
    /// 再回 [`Outcome::Jump`]。
    pub fn handle_key(&mut self, code: KeyCode, mods: KeyModifiers) -> Option<Outcome> {
        let spec = self.kind?.spec();
        // #199：`g` 待續由每一個鍵消費——下一個鍵是 `g` 就到頂，否則清掉
        // 待續再照常查表（`g` 後按 `j` 仍捲一列）。
        let pending_g = std::mem::take(&mut self.pending_g);
        if pending_g && Mods::Bare.matches(mods) && code == KeyCode::Char('g') {
            return self.act(Action::Top);
        }
        let row = spec
            .keys
            .iter()
            .find(|row| row.key == code && row.mods.matches(mods))?;
        self.act(row.action)
    }

    /// 清單的滑鼠左鍵（ADR-0057）：點列移動游標，點到已在游標上的列
    /// 等於 `Enter`。回傳型別與 [`Self::handle_key`] 相同：`None` ＝沒命中或
    /// 只移動游標，`Some(Outcome::Jump)` ＝啟動（模組已先關閉自己）。
    ///
    /// 命中區是 [`Geometry::content`]（畫出來的內容列、左右邊框內；點框線、
    /// footer、書籤預覽列與末項以下的空白都不作用）；索引＝`scroll` + 可見列
    /// 序。非清單類與空清單沒有游標，一律不作用——守門是游標不是
    /// `content_len`（空清單仍有一列「沒有書籤」）。
    pub fn handle_click(&mut self, column: u16, row: u16) -> Option<Outcome> {
        let cursor = self.cursor?;
        let content = self.geometry.content;
        let right = content.x.saturating_add(content.width);
        let bottom = content.y.saturating_add(content.height);
        if column < content.x || column >= right || row < content.y || row >= bottom {
            return None;
        }
        let index = self.scroll.saturating_add(usize::from(row - content.y));
        if index >= self.content_len {
            return None;
        }
        if index == cursor {
            return self.activate();
        }
        self.set_cursor(index);
        None
    }

    /// 垂直滾輪：一次 [`WHEEL_STEP`] 行，`dir` 正下負上。
    ///
    /// 有清單游標移動游標，否則捲動 —— 與 [`Action::Line`] 同一個動作詞彙
    /// （ADR-0045 §2）。沒有覆蓋時不作用。
    pub fn handle_wheel(&mut self, dir: isize) {
        if self.kind.is_none() {
            return;
        }
        self.move_line(WHEEL_STEP * dir.signum());
    }

    /// 執行動作；只有關閉與啟動要把結果交回 `app`。
    fn act(&mut self, action: Action) -> Option<Outcome> {
        match action {
            Action::Close => self.close().map(Outcome::Closed),
            Action::Line(delta) => {
                self.move_line(delta);
                None
            }
            Action::Half(dir) => {
                self.move_half(dir);
                None
            }
            Action::Top => {
                self.scroll_to_edge(false);
                None
            }
            Action::Bottom => {
                self.scroll_to_edge(true);
                None
            }
            Action::Column(delta) => {
                self.move_column(delta);
                None
            }
            Action::Activate => self.activate(),
            Action::PendingG => {
                self.pending_g = true;
                None
            }
        }
    }

    /// 關閉自己：清開啟狀態、偏移、游標與 `g` 待續，交回開啟前快照。
    ///
    /// 這是唯一的關閉點（鍵表的關閉鍵與清單 `Enter` 都經 [`Self::act`]）。
    fn close(&mut self) -> Option<Before> {
        self.kind = None;
        self.geometry = Geometry::default();
        self.content_len = 0;
        self.scroll = 0;
        self.h_offset = 0;
        self.cursor = None;
        self.pending_g = false;
        self.before.take()
    }

    /// 清單 `Enter`：先關閉自己，再把被啟動的列索引交回 `app`。
    ///
    /// 空清單沒有游標，按 `Enter` 不動作、不關（ADR-0045 §1）。
    fn activate(&mut self) -> Option<Outcome> {
        let index = self.cursor?;
        let before = self.close()?;
        Some(Outcome::Jump { index, before })
    }

    /// 垂直一步：有清單游標移動游標，其餘捲動（唯一游標，ADR-0045 §2）。
    fn move_line(&mut self, delta: isize) {
        if self.cursor.is_some() {
            self.move_cursor(delta);
        } else {
            self.scroll = stepped_offset(self.scroll, delta, self.geometry.max_scroll);
        }
    }

    /// 半頁一步（步長 `可見/2` 至少 1；清單移動游標，其餘捲動）。
    fn move_half(&mut self, dir: isize) {
        self.move_line(half_page_step(self.geometry.visible) * dir.signum());
    }

    /// 水平平移一欄（上限 0 時偏移不動，`h`／`l` 因此不作用）。
    fn move_column(&mut self, delta: isize) {
        self.h_offset = stepped_offset(self.h_offset, delta, self.geometry.max_h_offset);
    }

    /// 首／尾（`gg`／`G`；夾取不 panic）。
    fn scroll_to_edge(&mut self, bottom: bool) {
        self.scroll = if bottom { self.geometry.max_scroll } else { 0 };
    }

    /// 移動清單游標（兩端夾取不繞回）；偏移只由移動後的 reveal 推導。
    fn move_cursor(&mut self, delta: isize) {
        let Some(cursor) = self.cursor else {
            return;
        };
        let last = self.content_len.saturating_sub(1);
        self.cursor = Some(stepped_offset(cursor, delta, last));
        self.clamp();
    }

    /// 把清單游標放到第 `index` 列（兩端夾取；偏移只由 reveal 推導）。
    fn set_cursor(&mut self, index: usize) {
        if self.cursor.is_none() {
            return;
        }
        let last = self.content_len.saturating_sub(1);
        self.cursor = Some(index.min(last));
        self.clamp();
    }

    /// 夾取偏移，並讓清單游標保持在可見範圍內（縮放後的重夾取在這裡）。
    fn clamp(&mut self) {
        self.scroll = self.scroll.min(self.geometry.max_scroll);
        self.h_offset = self.h_offset.min(self.geometry.max_h_offset);
        self.reveal_cursor();
    }

    /// 把偏移收到「游標保持可見」的最小值（游標在視窗外才動）。
    fn reveal_cursor(&mut self) {
        let Some(cursor) = self.cursor else {
            return;
        };
        let visible = self.geometry.visible.max(1);
        if cursor < self.scroll {
            self.scroll = cursor;
        } else if cursor >= self.scroll.saturating_add(visible) {
            self.scroll = cursor + 1 - visible;
        }
        self.scroll = self.scroll.min(self.geometry.max_scroll);
    }
}

/// 把 `delta` 套到偏移上並夾在 `0..=max`（負值飽和下界，永不 panic）。
fn stepped_offset(offset: usize, delta: isize, max: usize) -> usize {
    if delta >= 0 {
        offset.saturating_add(delta as usize).min(max)
    } else {
        offset.saturating_sub(delta.unsigned_abs())
    }
}

/// 覆蓋半頁步長（可見列數的一半，至少 1）。
fn half_page_step(visible: usize) -> isize {
    (visible.max(1) / 2).max(1) as isize
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::layout::Rect;

    /// 無修飾的鍵（`KeyModifiers::empty`）。
    const NONE: KeyModifiers = KeyModifiers::empty();
    /// 只有 Shift。
    const SHIFT: KeyModifiers = KeyModifiers::SHIFT;
    /// 只有 Ctrl。
    const CTRL: KeyModifiers = KeyModifiers::CONTROL;
    /// Ctrl＋Shift。
    const CTRL_SHIFT: KeyModifiers = KeyModifiers::CONTROL.union(KeyModifiers::SHIFT);

    /// 開啟前的快照（測試只比對它有沒有原樣回來）。
    fn before(mode: Mode) -> Before {
        Before {
            mode,
            cursor: (3, 2),
            anchor: None,
        }
    }

    /// 開著的覆蓋，內容 `content_len` 行。
    fn opened(kind: OverlayKind, content_len: usize) -> Overlay {
        let mut overlay = Overlay::default();
        assert!(
            overlay.open(kind, before(Mode::Normal), content_len, None),
            "the {kind:?} overlay must open from Normal"
        );
        overlay
    }

    /// 開著且在 80×24 量測過的一覽（捲動上限與水平上限都已就位）。
    fn laid_out_help() -> Overlay {
        let mut overlay = opened(OverlayKind::Help, crate::ui::help_total_lines());
        overlay.layout(Rect::new(0, 0, 80, 24), crate::ui::help_total_lines());
        overlay
    }

    /// 某個鍵在三份規格裡查到的動作；`None` ＝ 吞掉。
    fn action(kind: OverlayKind, code: KeyCode, mods: KeyModifiers) -> Option<Action> {
        kind.spec()
            .keys
            .iter()
            .find(|row| row.key == code && row.mods.matches(mods))
            .map(|row| row.action)
    }

    #[test]
    fn overlay_has_no_app_dependency() {
        // ADR-0051 §4：`overlay` 只依 `ui` 與 `vim`；`app` 在它上面。
        let src = include_str!("overlay.rs");
        let forbidden = format!("crate::{}", "app");
        assert!(
            !src.contains(&forbidden),
            "overlay.rs must not depend on the app module"
        );
    }

    #[test]
    fn key_specs_pin_the_three_modifier_grammars() {
        // ADR-0051 附錄 A 的 parity 矩陣：每份鍵表逐列凍結，差異必須看得見。
        // 每一列是（鍵, 修飾, 一覽, 速查, 清單, 工作表清單）；`None` ＝ 吞掉。
        // 兩份清單共用同一張表，所以後兩欄逐列相同。
        use Action::*;
        const CLOSE: Option<Action> = Some(Close);
        const DOWN: Option<Action> = Some(Line(1));
        const UP: Option<Action> = Some(Line(-1));
        const HALF_DOWN: Option<Action> = Some(Half(1));
        const HALF_UP: Option<Action> = Some(Half(-1));
        const BOTTOM: Option<Action> = Some(Bottom);
        const LEFT: Option<Action> = Some(Column(-1));
        const RIGHT: Option<Action> = Some(Column(1));
        const PEND_G: Option<Action> = Some(PendingG);
        const ACTIVATE: Option<Action> = Some(Activate);
        type Case = (
            KeyCode,
            KeyModifiers,
            Option<Action>,
            Option<Action>,
            Option<Action>,
            Option<Action>,
        );
        let matrix: &[Case] = &[
            // 關閉鍵：一覽與清單不看 Shift，速查要求完全無修飾。
            (KeyCode::Esc, NONE, CLOSE, CLOSE, CLOSE, CLOSE),
            (KeyCode::Esc, SHIFT, CLOSE, None, CLOSE, CLOSE),
            (KeyCode::Esc, CTRL, None, None, None, None),
            (KeyCode::Char('?'), NONE, CLOSE, None, None, None),
            (KeyCode::Char('q'), NONE, CLOSE, CLOSE, CLOSE, CLOSE),
            (KeyCode::Char('Q'), NONE, CLOSE, None, CLOSE, CLOSE),
            (KeyCode::F(1), NONE, None, CLOSE, None, None),
            // 逐列：一覽與清單接受 Shift 大小寫，速查只認小寫。
            (KeyCode::Char('j'), NONE, DOWN, DOWN, DOWN, DOWN),
            (KeyCode::Char('J'), NONE, DOWN, None, DOWN, DOWN),
            (KeyCode::Char('K'), NONE, UP, None, UP, UP),
            (KeyCode::Down, NONE, DOWN, DOWN, DOWN, DOWN),
            (KeyCode::Up, SHIFT, UP, UP, UP, UP),
            // 半頁：速查的 `Ctrl-D`／`Ctrl-U` 另外排除 Shift，其餘不看。
            (
                KeyCode::Char('d'),
                CTRL,
                HALF_DOWN,
                HALF_DOWN,
                HALF_DOWN,
                HALF_DOWN,
            ),
            (
                KeyCode::Char('D'),
                CTRL,
                HALF_DOWN,
                None,
                HALF_DOWN,
                HALF_DOWN,
            ),
            (
                KeyCode::Char('u'),
                CTRL_SHIFT,
                HALF_UP,
                None,
                HALF_UP,
                HALF_UP,
            ),
            (
                KeyCode::PageDown,
                NONE,
                HALF_DOWN,
                HALF_DOWN,
                HALF_DOWN,
                HALF_DOWN,
            ),
            (KeyCode::PageUp, SHIFT, HALF_UP, HALF_UP, HALF_UP, HALF_UP),
            // 首尾與水平只有一覽有。
            (KeyCode::Char('g'), NONE, PEND_G, None, None, None),
            (KeyCode::Char('G'), NONE, BOTTOM, None, None, None),
            (KeyCode::Char('h'), NONE, LEFT, None, None, None),
            (KeyCode::Char('L'), NONE, RIGHT, None, None, None),
            (KeyCode::Left, NONE, LEFT, None, None, None),
            (KeyCode::Right, SHIFT, RIGHT, None, None, None),
            // `Enter` 只在清單有作用。
            (KeyCode::Enter, NONE, None, None, ACTIVATE, ACTIVATE),
            // 其他鍵一律吞掉（Alt 也一樣）。
            (KeyCode::Char('x'), NONE, None, None, None, None),
            (
                KeyCode::Char('j'),
                KeyModifiers::ALT,
                None,
                None,
                None,
                None,
            ),
        ];
        for (code, mods, help, cheat_sheet, marks, sheets) in matrix {
            assert_eq!(
                action(OverlayKind::Help, *code, *mods),
                *help,
                "help key {code:?}+{mods:?}"
            );
            assert_eq!(
                action(OverlayKind::CheatSheet, *code, *mods),
                *cheat_sheet,
                "cheat sheet key {code:?}+{mods:?}"
            );
            assert_eq!(
                action(OverlayKind::Marks, *code, *mods),
                *marks,
                "marks list key {code:?}+{mods:?}"
            );
            assert_eq!(
                action(OverlayKind::Sheets, *code, *mods),
                *sheets,
                "sheet list key {code:?}+{mods:?}"
            );
        }
    }

    #[test]
    fn one_overlay_at_a_time_and_per_spec_open_modes() {
        // 單一開啟：已開著任何覆蓋時 `open` 一律拒絕，永不替換。
        let mut overlay = opened(OverlayKind::Help, crate::ui::help_total_lines());
        for kind in [
            OverlayKind::Help,
            OverlayKind::CheatSheet,
            OverlayKind::Marks,
            OverlayKind::Sheets,
        ] {
            assert!(
                !overlay.open(kind, before(Mode::Normal), 1, None),
                "{kind:?} must not replace the open help overlay"
            );
        }
        assert_eq!(overlay.kind(), Some(OverlayKind::Help));

        // 開啟條件：一覽 Normal／Visual、速查命令列以外、清單恆可。
        let mut fresh = Overlay::default();
        assert!(!fresh.open(OverlayKind::Help, before(Mode::Insert), 0, None));
        assert!(fresh.open(OverlayKind::Help, before(Mode::Visual), 0, None));
        let mut fresh = Overlay::default();
        assert!(!fresh.open(OverlayKind::CheatSheet, before(Mode::CommandLine), 0, None));
        assert!(!fresh.open(OverlayKind::CheatSheet, before(Mode::Search), 0, None));
        assert!(fresh.open(OverlayKind::CheatSheet, before(Mode::Insert), 0, None));
        let mut fresh = Overlay::default();
        assert!(fresh.open(OverlayKind::Marks, before(Mode::Normal), 0, None));
        let mut fresh = Overlay::default();
        assert!(fresh.open(OverlayKind::Sheets, before(Mode::Normal), 0, None));
    }

    #[test]
    fn opening_resets_the_offsets_and_puts_the_list_cursor_on_the_first_mark() {
        let mut overlay = opened(OverlayKind::Marks, 3);
        assert_eq!(overlay.cursor(), Some(0));
        overlay.layout(Rect::new(0, 0, 80, 20), 3);
        overlay.handle_key(KeyCode::Char('j'), NONE);
        assert_eq!(overlay.cursor(), Some(1));

        // 關閉後再開：游標回到第一個、偏移歸零。
        assert!(matches!(
            overlay.handle_key(KeyCode::Esc, NONE),
            Some(Outcome::Closed(_))
        ));
        assert_eq!(overlay.cursor(), None, "closing drops the list cursor");
        assert!(overlay.open(OverlayKind::Marks, before(Mode::Normal), 3, None));
        assert_eq!(overlay.cursor(), Some(0));
        assert_eq!(overlay.scroll(), 0);

        // 空清單沒有游標（`Enter` 不動作、不關）。
        let mut empty = opened(OverlayKind::Marks, 0);
        empty.layout(Rect::new(0, 0, 80, 20), 1);
        assert_eq!(empty.cursor(), None);
        assert_eq!(empty.handle_key(KeyCode::Enter, NONE), None);
        assert!(empty.is_open(), "an empty list stays open");
    }

    #[test]
    fn geometry_defaults_to_one_row_and_no_scrolling() {
        // ADR-0051 §2：第一次 `layout` 之前鍵不會捲動任何東西。
        let mut overlay = opened(OverlayKind::Help, crate::ui::help_total_lines());
        assert_eq!(overlay.geometry(), Geometry::default());
        overlay.handle_key(KeyCode::Char('j'), NONE);
        overlay.handle_key(KeyCode::Char('G'), NONE);
        overlay.handle_key(KeyCode::Char('l'), NONE);
        assert_eq!(overlay.scroll(), 0, "no layout, no scroll");
        assert_eq!(overlay.h_offset(), 0, "no layout, no horizontal shift");
        assert!(overlay.geometry().max_scroll == 0 && overlay.geometry().max_h_offset == 0);
    }

    #[test]
    fn geometry_carries_the_drawn_content_rect() {
        // ADR-0057：內容區矩形與繪製同源（`ui::overlay_content_rect`），
        // 命中用它；`visible` 仍是「一次能移動幾列」的下限。
        let mut marks = opened(OverlayKind::Marks, 20);
        marks.layout(Rect::new(0, 0, 80, 20), 20);
        assert_eq!(
            marks.geometry().content,
            Rect::new(1, 1, 78, 16),
            "80×20 bookmarks: 18 inner rows - footer - preview row"
        );
        let mut sheets = opened(OverlayKind::Sheets, 20);
        sheets.layout(Rect::new(0, 0, 80, 20), 20);
        assert_eq!(
            sheets.geometry().content,
            Rect::new(1, 1, 78, 17),
            "the sheet list has no preview row, so it keeps that row"
        );
        let mut help = opened(OverlayKind::Help, crate::ui::help_total_lines());
        help.layout(Rect::new(0, 0, 80, 24), crate::ui::help_total_lines());
        assert_eq!(
            help.geometry().content,
            Rect::new(1, 2, 78, 20),
            "the legend pushes the content down one row"
        );
        // 矮終端機：畫 0 列，但仍保留「一次能移動 1 列」的下限。
        let mut tiny = opened(OverlayKind::Marks, 20);
        tiny.layout(Rect::new(0, 0, 80, 3), 20);
        assert_eq!(tiny.geometry().content.height, 0, "nothing is drawn");
        assert_eq!(tiny.geometry().visible, 1, "the movement floor stays 1");
    }

    #[test]
    fn click_moves_the_list_cursor_and_clicking_the_cursor_row_activates() {
        // ADR-0057：左鍵點列移動清單游標；點到已在游標上的那一列＝`Enter`
        // （先關自己，再把列索引交回 `app`）。
        let mut marks = opened(OverlayKind::Marks, 20);
        marks.layout(Rect::new(0, 0, 80, 20), 20);
        // 80×20 的內容區起點是 y=1；點第二個可見列 → 索引 1（游標本來在 0）。
        assert_eq!(marks.handle_click(10, 2), None);
        assert_eq!(marks.cursor(), Some(1));
        assert!(marks.is_open(), "moving the cursor keeps the list open");
        // 同一列再點一次：啟動。快照與 `Enter` 完全相同。
        assert_eq!(
            marks.handle_click(10, 2),
            Some(Outcome::Jump {
                index: 1,
                before: before(Mode::Normal),
            })
        );
        assert!(!marks.is_open(), "activation closes the list first");
    }

    #[test]
    fn click_ignores_borders_footer_preview_blank_rows_and_non_lists() {
        // ADR-0057：只有畫出來的內容列能命中；其餘一律不關、不動、不改捲動。
        let mut marks = opened(OverlayKind::Marks, 3);
        marks.layout(Rect::new(0, 0, 80, 20), 3);
        assert_eq!(
            marks.geometry().content,
            Rect::new(1, 1, 78, 16),
            "the ignore matrix below assumes this layout"
        );
        for (column, row) in [
            (10, 0),  // 上邊框（標題列）
            (0, 1),   // 左邊框欄
            (79, 1),  // 右邊框欄
            (10, 18), // footer（固定說明列）
            (10, 17), // 書籤預覽列（附加列）
            (10, 5),  // 末項以下的空白（清單只有 3 列）
        ] {
            assert_eq!(
                marks.handle_click(column, row),
                None,
                "({column},{row}) must not hit a list row"
            );
            assert_eq!(marks.cursor(), Some(0), "({column},{row}) moved the cursor");
            assert!(marks.is_open(), "({column},{row}) closed the list");
        }
        // 矮終端機：畫 0 列時 footer 與內容區起點重疊，命中也必須是 0 命中。
        let mut tiny = opened(OverlayKind::Marks, 3);
        tiny.layout(Rect::new(0, 0, 80, 3), 3);
        assert_eq!(tiny.handle_click(10, 1), None, "the footer is not a row");
        assert!(tiny.is_open());
        // 一覽沒有清單游標。
        let mut help = laid_out_help();
        assert_eq!(help.handle_click(10, 3), None);
        assert!(help.is_open());
        // 空清單沒有游標（即使 `layout` 之後 `content_len` 是 1）。
        let mut empty = opened(OverlayKind::Marks, 0);
        empty.layout(Rect::new(0, 0, 80, 20), 1);
        assert_eq!(empty.handle_click(10, 1), None);
        assert!(empty.is_open(), "an empty list stays open on a click");
    }

    #[test]
    fn click_maps_visible_rows_through_the_scroll_offset() {
        // ADR-0057：第 i 個可見列對應 `scroll + i`，不是第 i 個項目。
        let mut marks = opened(OverlayKind::Marks, 30);
        marks.layout(Rect::new(0, 0, 80, 20), 30);
        for _ in 0..20 {
            marks.handle_key(KeyCode::Char('j'), NONE);
        }
        assert_eq!(marks.cursor(), Some(20));
        assert_eq!(
            marks.scroll(),
            5,
            "visible 16 keeps cursor 20 at the bottom"
        );
        // 捲動後的第一個可見列是索引 5。
        assert_eq!(marks.handle_click(10, 1), None);
        assert_eq!(marks.cursor(), Some(5));
        assert_eq!(marks.scroll(), 5, "the clicked row was already visible");
    }

    #[test]
    fn layout_reclamps_after_a_resize() {
        // 一覽：垂直偏移與水平上限都隨終端尺寸重算、重夾取。
        let total = crate::ui::help_total_lines();
        let mut overlay = opened(OverlayKind::Help, total);
        overlay.layout(Rect::new(0, 0, 80, 24), total);
        assert_eq!(overlay.geometry().max_h_offset, 8, "80×24 hides 8 columns");
        for _ in 0..20 {
            overlay.handle_key(KeyCode::Char('l'), NONE);
        }
        assert_eq!(overlay.h_offset(), 8, "l clamps at the horizontal limit");
        for _ in 0..1000 {
            overlay.handle_key(KeyCode::Char('j'), NONE);
        }
        let visible = overlay.geometry().visible;
        assert_eq!(
            overlay.scroll(),
            total - visible,
            "bottom of the 80×24 window"
        );

        overlay.layout(Rect::new(0, 0, 120, 40), total);
        assert_eq!(overlay.h_offset(), 0, "a wide terminal hides nothing");
        assert_eq!(
            overlay.scroll(),
            total - overlay.geometry().visible,
            "the taller window reclamps the offset it can no longer reach"
        );

        // 清單：reveal 依可見列重新推導，捲動只由游標可見性決定。
        let mut marks = opened(OverlayKind::Marks, 20);
        marks.layout(Rect::new(0, 0, 80, 20), 20);
        for _ in 0..17 {
            marks.handle_key(KeyCode::Char('j'), NONE);
        }
        assert_eq!(marks.cursor(), Some(17));
        assert_eq!(
            marks.scroll(),
            2,
            "visible 16 keeps cursor 17 at the bottom"
        );
        marks.layout(Rect::new(0, 0, 80, 40), 20);
        assert_eq!(marks.cursor(), Some(17));
        assert_eq!(marks.scroll(), 0, "everything fits, so the window returns");
        marks.layout(Rect::new(0, 0, 80, 10), 20);
        assert_eq!(
            marks.scroll(),
            12,
            "a short window reveals the cursor (17 + 1 - 6)"
        );
        assert!(marks.geometry().reserved, "the preview row is reserved");
        assert!(!overlay.geometry().reserved, "help has no preview row");
    }

    #[test]
    fn close_and_activate_hand_the_snapshot_back_after_closing() {
        // `Esc`：先關閉自己，再交回開啟前快照。
        let mut overlay = laid_out_help();
        overlay.handle_key(KeyCode::Char('j'), NONE);
        let outcome = overlay.handle_key(KeyCode::Esc, NONE);
        assert_eq!(
            outcome,
            Some(Outcome::Closed(before(Mode::Normal))),
            "a close returns the snapshot of the open that is ending"
        );
        assert!(!overlay.is_open());

        // `Enter`：模組先關閉自己，再把列索引交回（ADR-0045 §5 先關後跳）。
        let mut marks = opened(OverlayKind::Marks, 3);
        marks.layout(Rect::new(0, 0, 80, 20), 3);
        marks.handle_key(KeyCode::Char('j'), NONE);
        let outcome = marks.handle_key(KeyCode::Enter, NONE);
        assert_eq!(
            outcome,
            Some(Outcome::Jump {
                index: 1,
                before: before(Mode::Normal),
            })
        );
        assert!(!marks.is_open(), "the module closes itself before jumping");
        assert_eq!(marks.cursor(), None, "closing drops the list cursor");
    }

    #[test]
    fn gg_tops_and_any_other_key_clears_the_pending_g() {
        let mut overlay = laid_out_help();
        for _ in 0..5 {
            overlay.handle_key(KeyCode::Char('j'), NONE);
        }
        assert_eq!(overlay.scroll(), 5);
        // `g` 待續：下一個 `g` 到頂。
        overlay.handle_key(KeyCode::Char('g'), NONE);
        assert_eq!(overlay.scroll(), 5, "a lone g does not move");
        overlay.handle_key(KeyCode::Char('g'), NONE);
        assert_eq!(overlay.scroll(), 0, "gg tops");
        // `G` 到底，`g` 之後的非 `g` 鍵清掉待續、照常處理。
        overlay.handle_key(KeyCode::Char('G'), NONE);
        let bottom = overlay.geometry().max_scroll;
        assert_eq!(overlay.scroll(), bottom);
        overlay.handle_key(KeyCode::Char('g'), NONE);
        overlay.handle_key(KeyCode::Char('x'), NONE);
        overlay.handle_key(KeyCode::Char('g'), NONE);
        assert_eq!(
            overlay.scroll(),
            bottom,
            "the swallowed key cleared pending g"
        );
        overlay.handle_key(KeyCode::Char('g'), NONE);
        assert_eq!(overlay.scroll(), 0, "a fresh gg still tops");
    }

    #[test]
    fn a_list_without_a_preview_reserves_no_extra_row() {
        // 工作表清單有清單游標，但沒有東西要預覽（ADR-0051 修訂）：附加列
        // 不能從「有游標」推導，否則 footer 上方會留下一格空白、可見列也
        // 少一列。
        let mut sheets = opened(OverlayKind::Sheets, 3);
        sheets.layout(Rect::new(0, 0, 80, 20), 3);
        assert_eq!(
            sheets.cursor(),
            Some(0),
            "no start index means the first row"
        );
        assert!(!sheets.geometry().reserved, "no preview row is reserved");

        let mut marks = opened(OverlayKind::Marks, 3);
        marks.layout(Rect::new(0, 0, 80, 20), 3);
        assert!(marks.geometry().reserved, "the marks preview row stays");
        assert_eq!(
            sheets.geometry().visible,
            marks.geometry().visible + 1,
            "dropping the preview row gives the content one more line"
        );
    }

    #[test]
    fn the_initial_cursor_is_spec_data_and_clamps() {
        // 工作表清單從作用中那張開始（#206）。
        let mut overlay = Overlay::default();
        assert!(overlay.open(OverlayKind::Sheets, before(Mode::Normal), 3, Some(2)));
        assert_eq!(overlay.cursor(), Some(2));

        // 越界夾回尾端，不 panic。
        let mut overlay = Overlay::default();
        assert!(overlay.open(OverlayKind::Sheets, before(Mode::Normal), 3, Some(99)));
        assert_eq!(overlay.cursor(), Some(2));

        // `None` 仍是第一個（書籤清單的既有行為）。
        let mut overlay = Overlay::default();
        assert!(overlay.open(OverlayKind::Marks, before(Mode::Normal), 3, None));
        assert_eq!(overlay.cursor(), Some(0));

        // 空清單沒有游標；沒有清單游標的規格忽略起點。
        let mut overlay = Overlay::default();
        assert!(overlay.open(OverlayKind::Sheets, before(Mode::Normal), 0, Some(5)));
        assert_eq!(overlay.cursor(), None);
        let mut overlay = Overlay::default();
        assert!(overlay.open(OverlayKind::Help, before(Mode::Normal), 0, Some(5)));
        assert_eq!(overlay.cursor(), None);
    }

    #[test]
    fn wheel_moves_the_cursor_or_scrolls_by_three() {
        let mut help = laid_out_help();
        help.handle_wheel(1);
        assert_eq!(help.scroll(), 3, "wheel down scrolls three lines");
        help.handle_wheel(-1);
        assert_eq!(help.scroll(), 0);

        let mut marks = opened(OverlayKind::Marks, 20);
        marks.layout(Rect::new(0, 0, 80, 20), 20);
        marks.handle_wheel(1);
        assert_eq!(marks.cursor(), Some(3), "the list wheel moves the cursor");
        assert_eq!(marks.scroll(), 0);
        marks.handle_wheel(-1);
        assert_eq!(marks.cursor(), Some(0));

        // 半頁與逐列在清單走游標、在一覽走偏移。
        let mut help = laid_out_help();
        let step = half_page_step(help.geometry().visible);
        help.handle_key(KeyCode::PageDown, NONE);
        assert_eq!(
            help.scroll(),
            step as usize,
            "PgDn is half the visible rows"
        );
        help.handle_key(KeyCode::Char('k'), NONE);
        assert_eq!(help.scroll(), step as usize - 1);
    }
}
