//! Vim 模式與按鍵轉命令（骨架：hjkl + 方向鍵移動）。
//!
//! 中文輸入只在 Insert 交給 IME，其他模式一律英文鍵義（見 #13）。

use crossterm::event::{KeyCode, KeyModifiers};

/// 編輯模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    /// 一般模式。
    #[default]
    Normal,
    /// 插入模式（後續票）。
    Insert,
    /// 可視模式（後續票）。
    Visual,
    /// 命令列（`:`，#18）。
    CommandLine,
    /// 搜尋輸入（`/`，#18）。
    Search,
}

impl Mode {
    /// 狀態列短標。
    pub fn short(&self) -> &'static str {
        match self {
            Self::Normal => "N",
            Self::Insert => "I",
            Self::Visual => "V",
            Self::CommandLine => ":",
            Self::Search => "/",
        }
    }

    /// 是否為命令列 / 搜尋輸入（`:`/`/` 共用緩衝與按鍵語義）。
    pub fn is_cmd_input(&self) -> bool {
        matches!(self, Self::CommandLine | Self::Search)
    }
}

/// Normal 模式導覽命令（#12：grid 渲染與 Normal 導覽；#14：Visual/剪貼/列欄）。
///
/// `vim_enabled == false` 時僅方向鍵有效；其餘一律 `None`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NormalAction {
    /// 相對移動 `(drow, dcol)`（`hjkl` + 方向鍵）。
    Move(isize, isize),
    /// 首個 `g`（等第二個 `g` 成 `gg` 到頂）。
    FirstG,
    /// `G` 到底（末列）。
    GoBottom,
    /// `0` 行首（首欄）。
    RowStart,
    /// `$` 行末（末欄）。
    RowEnd,
    /// `w` 下個詞首（同列下個非空連段起點，無則行末）。
    WordNext,
    /// `b` 上個詞首（同列上個非空連段起點，無則行首）。
    WordPrev,
    /// `Ctrl-U` 上半頁。
    HalfUp,
    /// `Ctrl-D` 下半頁。
    HalfDown,
    /// `i` 文首進入 Insert（#13）。
    EnterInsertHead,
    /// `a` 文尾進入 Insert（#13）。
    EnterInsertTail,
    /// `v` 進入 Visual（#14，錨點為當前格）。
    EnterVisual,
    /// `y` 複製（#14；Visual 為範圍，Normal 為單格）。
    Yank,
    /// `d` 剪下（#14；來源清空，Normal 為單格）。
    Cut,
    /// `p` 貼上（#14；左上對齊游標，公式偏移）。
    Paste,
    /// 首個 `r`（等 `i`/`o`/`d` 成列插入/刪除，#14）。
    FirstR,
    /// 首個 `c`（等 `i`/`o`/`d` 成欄插入/刪除，#14）。
    FirstC,
    /// `>` 加寬游標欄（#14）。
    WidenCol,
    /// `<` 收窄游標欄（#14）。
    NarrowCol,
    /// `+` 加高游標列（#14）。
    TallerRow,
    /// `-` 降低游標列（#14）。
    ShorterRow,
    /// `:` 進入命令列（#18；vim 開關無關，關閉後的重開逃生口）。
    EnterCommand,
    /// `/` 進入搜尋（#18；需 vim 開啟）。
    EnterSearch,
    /// `n` 下個搜尋命中（#18；需 vim 開啟）。
    SearchNext,
    /// `N` 上個搜尋命中（#18；需 vim 開啟）。
    SearchPrev,
    /// `Ctrl-Alt-O` 切換 Vim 開關（#18；vim 開關無關）。
    ToggleVim,
    /// `u` 復原（#19；vim 開關無關，Visual 先退選取）。
    Undo,
    /// `Ctrl-R` 重做（#19；vim 開關無關）。
    Redo,
}

/// Insert 模式編輯命令（#13）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InsertAction {
    /// 輸入一字。
    Type(char),
    /// 文字游標左移。
    MoveLeft,
    /// 文字游標右移。
    MoveRight,
    /// 刪游標前一字。
    Backspace,
    /// 刪游標處一字。
    Delete,
    /// `Esc` 確認停留。
    ConfirmStay,
    /// `Enter` 確認下移。
    ConfirmDown,
    /// `Tab` 確認右移。
    ConfirmRight,
    /// `Ctrl-C` 取消還原。
    Cancel,
}

/// 將 Insert 按鍵譯為編輯命令（`None` = 忽略）。
///
/// - `Esc`/`Enter`：無修飾亦認（`vim` 開關無關）。
/// - `Tab`/`Left`/`Right`：需無 `CONTROL`/`ALT`（`SHIFT` 可，`←→` 只移文字游標）。
/// - `Char('c'/'C') + CONTROL`（不可混 `ALT`）：取消。
/// - 其餘 `Char`：需無 `CONTROL`/`ALT`（`SHIFT` 可）才視為輸入。
/// - `Up`/`Down` 等：`None`（Insert 內不移格，只 `←→` 移文字游標）。
pub fn translate_insert(code: KeyCode, mods: KeyModifiers) -> Option<InsertAction> {
    let ctrl = mods.contains(KeyModifiers::CONTROL);
    let alt = mods.contains(KeyModifiers::ALT);
    match code {
        KeyCode::Esc => return Some(InsertAction::ConfirmStay),
        KeyCode::Enter => return Some(InsertAction::ConfirmDown),
        KeyCode::Tab => {
            if !ctrl && !alt {
                return Some(InsertAction::ConfirmRight);
            }
            return None;
        }
        KeyCode::Left => {
            if !ctrl && !alt {
                return Some(InsertAction::MoveLeft);
            }
            return None;
        }
        KeyCode::Right => {
            if !ctrl && !alt {
                return Some(InsertAction::MoveRight);
            }
            return None;
        }
        KeyCode::Backspace => {
            if !ctrl && !alt {
                return Some(InsertAction::Backspace);
            }
            return None;
        }
        KeyCode::Delete => {
            if !ctrl && !alt {
                return Some(InsertAction::Delete);
            }
            return None;
        }
        _ => {}
    }
    if let KeyCode::Char(ch) = code {
        if ctrl && !alt && (ch == 'c' || ch == 'C') {
            return Some(InsertAction::Cancel);
        }
        if ctrl || alt {
            return None;
        }
        return Some(InsertAction::Type(ch));
    }
    None
}

/// 命令列 / 搜尋輸入編輯命令（#18）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CmdlineAction {
    /// 輸入一字（含中文，英文鍵義僅管控制鍵）。
    Type(char),
    /// 刪游標前一字。
    Backspace,
    /// 文字游標左移。
    MoveLeft,
    /// 文字游標右移。
    MoveRight,
    /// `Enter` 執行。
    Confirm,
    /// `Esc` / `Ctrl-C` 取消。
    Cancel,
}

/// 將命令列 / 搜尋輸入按鍵譯為編輯命令（`None` = 忽略）。
///
/// - `Esc`：無修飾亦認取消（`vim` 開關無關）。
/// - `Enter`：執行。
/// - `Backspace` / `Left` / `Right`：需無 `CONTROL`/`ALT`。
/// - `Char('c'/'C') + CONTROL`（不可混 `ALT`）：取消。
/// - 其餘 `Char`：需無 `CONTROL`/`ALT` 才視為輸入（含中文 queries）。
/// - `Up`/`Down` 等：`None`。
pub fn translate_commandline(code: KeyCode, mods: KeyModifiers) -> Option<CmdlineAction> {
    let ctrl = mods.contains(KeyModifiers::CONTROL);
    let alt = mods.contains(KeyModifiers::ALT);
    match code {
        KeyCode::Esc => return Some(CmdlineAction::Cancel),
        KeyCode::Enter => return Some(CmdlineAction::Confirm),
        KeyCode::Backspace => {
            if !ctrl && !alt {
                return Some(CmdlineAction::Backspace);
            }
            return None;
        }
        KeyCode::Left => {
            if !ctrl && !alt {
                return Some(CmdlineAction::MoveLeft);
            }
            return None;
        }
        KeyCode::Right => {
            if !ctrl && !alt {
                return Some(CmdlineAction::MoveRight);
            }
            return None;
        }
        _ => {}
    }
    if let KeyCode::Char(ch) = code {
        if ctrl && !alt && (ch == 'c' || ch == 'C') {
            return Some(CmdlineAction::Cancel);
        }
        if ctrl || alt {
            return None;
        }
        return Some(CmdlineAction::Type(ch));
    }
    None
}

/// 將 Normal 按鍵譯為導覽命令（`None` = 非導覽鍵，交後續票處理）。
///
/// - 方向鍵：`vim_enabled` 無關皆可移動。
/// - `:` 進命令列與 `Ctrl-Alt-O` 切換開關：`vim_enabled` 無關
///   （關閉後的重開逃生口）。
/// - `u` 復原與 `Ctrl-R` 重做（#19）：`vim_enabled` 無關，保證永遠可回。
/// - `hjkl` / `g` / `G` / `0` / `$` / `w` / `b` / `i` / `a` / `v` / `y` / `d` / `p`
///   / `r` / `c` / `>` / `<` / `+` / `-` / `/` / `n` / `N`：需 `vim_enabled`
///   且無 `CONTROL`/`ALT`。
/// - `Ctrl-U` / `Ctrl-D`：需 `vim_enabled`（`CONTROL` 修飾；`ALT` 不可混）。
/// - 非 Normal/Visual 模式：一律 `None`（Visual 由 `app` 借用 Normal 映射，見註）。
///
/// 註：Visual 展開沿用同一映射（`app` 以 `Mode::Normal` 重呼叫本函數，
/// `v` 視為退出、`i`/`a` 在 Visual 忽略），故本函數接受 Normal 與 Visual。
pub fn translate_normal(
    mode: Mode,
    vim_enabled: bool,
    code: KeyCode,
    mods: KeyModifiers,
) -> Option<NormalAction> {
    if mode != Mode::Normal && mode != Mode::Visual {
        return None;
    }
    // 方向鍵：vim 開關無關（無 modal 模式仍可用）。
    match code {
        KeyCode::Left => return Some(NormalAction::Move(0, -1)),
        KeyCode::Right => return Some(NormalAction::Move(0, 1)),
        KeyCode::Up => return Some(NormalAction::Move(-1, 0)),
        KeyCode::Down => return Some(NormalAction::Move(1, 0)),
        _ => {}
    }
    // `:` 進命令列：vim 開關無關（關閉後的重開逃生口）。
    // `Ctrl-Alt-O` 切換開關：vim 開關無關。
    // `u` 復原 / `Ctrl-R` 重做（#19）：vim 開關無關，保證永遠可回。
    {
        let ctrl = mods.contains(KeyModifiers::CONTROL);
        let alt = mods.contains(KeyModifiers::ALT);
        if ctrl && alt {
            match code {
                KeyCode::Char('o') | KeyCode::Char('O') => {
                    return Some(NormalAction::ToggleVim);
                }
                _ => return None,
            }
        }
        if !ctrl && !alt && matches!(code, KeyCode::Char(':')) {
            return Some(NormalAction::EnterCommand);
        }
        if !ctrl && !alt && matches!(code, KeyCode::Char('u') | KeyCode::Char('U')) {
            return Some(NormalAction::Undo);
        }
        if ctrl && !alt && matches!(code, KeyCode::Char('r') | KeyCode::Char('R')) {
            return Some(NormalAction::Redo);
        }
    }
    if !vim_enabled {
        return None;
    }
    let ctrl = mods.contains(KeyModifiers::CONTROL);
    let alt = mods.contains(KeyModifiers::ALT);
    // Ctrl-U / Ctrl-D 半頁（只認 CONTROL，不可混 ALT）。
    if ctrl && !alt {
        match code {
            KeyCode::Char('u') | KeyCode::Char('U') => return Some(NormalAction::HalfUp),
            KeyCode::Char('d') | KeyCode::Char('D') => return Some(NormalAction::HalfDown),
            _ => {}
        }
    }
    // 其餘 vim 鍵：不可帶 CONTROL / ALT（避免誤觸）。
    if ctrl || alt {
        return None;
    }
    match code {
        KeyCode::Char('h') => Some(NormalAction::Move(0, -1)),
        KeyCode::Char('l') => Some(NormalAction::Move(0, 1)),
        KeyCode::Char('k') => Some(NormalAction::Move(-1, 0)),
        KeyCode::Char('j') => Some(NormalAction::Move(1, 0)),
        KeyCode::Char('g') => Some(NormalAction::FirstG),
        KeyCode::Char('G') => Some(NormalAction::GoBottom),
        KeyCode::Char('0') => Some(NormalAction::RowStart),
        KeyCode::Char('$') => Some(NormalAction::RowEnd),
        KeyCode::Char('w') => Some(NormalAction::WordNext),
        KeyCode::Char('b') => Some(NormalAction::WordPrev),
        KeyCode::Char('i') => Some(NormalAction::EnterInsertHead),
        KeyCode::Char('a') => Some(NormalAction::EnterInsertTail),
        KeyCode::Char('v') | KeyCode::Char('V') => Some(NormalAction::EnterVisual),
        KeyCode::Char('y') | KeyCode::Char('Y') => Some(NormalAction::Yank),
        KeyCode::Char('d') | KeyCode::Char('D') => Some(NormalAction::Cut),
        KeyCode::Char('p') | KeyCode::Char('P') => Some(NormalAction::Paste),
        KeyCode::Char('r') => Some(NormalAction::FirstR),
        KeyCode::Char('c') => Some(NormalAction::FirstC),
        KeyCode::Char('>') => Some(NormalAction::WidenCol),
        KeyCode::Char('<') => Some(NormalAction::NarrowCol),
        KeyCode::Char('+') => Some(NormalAction::TallerRow),
        KeyCode::Char('-') => Some(NormalAction::ShorterRow),
        KeyCode::Char('/') => Some(NormalAction::EnterSearch),
        KeyCode::Char('n') => Some(NormalAction::SearchNext),
        KeyCode::Char('N') => Some(NormalAction::SearchPrev),
        _ => None,
    }
}

/// 將按鍵譯為移動（`None` = 非移動鍵，交後續票處理）。
///
/// - `vim_enabled == true`：`hjkl` + 方向鍵皆可移動。
/// - `vim_enabled == false`：僅方向鍵可移動（無 modal）。
///
/// 註：#12 起以 [`translate_normal`] 為真相源；本函數保留作相容墊片。
pub fn translate_move(
    mode: Mode,
    vim_enabled: bool,
    code: KeyCode,
    mods: KeyModifiers,
) -> Option<(isize, isize)> {
    match translate_normal(mode, vim_enabled, code, mods) {
        Some(NormalAction::Move(dr, dc)) => Some((dr, dc)),
        _ => None,
    }
}

/// 按鍵綁定一覽條目（#20 真相源方向：集中定義，渲染層只排版）。
///
/// 用語統一為 `Keybinding（按鍵綁定）`（見 GLOSSARY）。
/// 轉譯語義仍以 `translate_*` 為準，本目錄只擁有顯示文案。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeybindingEntry {
    /// 分群（如 `Normal 導覽`；#22 補齊六群）。
    pub group: &'static str,
    /// 按鍵標籤（如 `hjkl`、`gg`、`Ctrl-D`；組合鍵以序列呈現）。
    pub key: &'static str,
    /// 動作（如 `移動`、`到頂`）。
    pub action: &'static str,
    /// 說明（如 `左下上右一格`）。
    pub desc: &'static str,
    /// 是否需要 Vim 開啟（`false` 表示開關無關，如方向鍵）。
    pub needs_vim: bool,
}

/// 最小按鍵綁定目錄（#21：Normal 導覽子集；#22 補齊全量分群）。
pub fn help_entries() -> &'static [KeybindingEntry] {
    &[
        KeybindingEntry {
            group: "Normal 導覽",
            key: "hjkl",
            action: "移動",
            desc: "左下上右一格",
            needs_vim: true,
        },
        KeybindingEntry {
            group: "Normal 導覽",
            key: "方向鍵",
            action: "移動",
            desc: "上下左右一格",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "Normal 導覽",
            key: "gg",
            action: "到頂",
            desc: "首列保持欄",
            needs_vim: true,
        },
        KeybindingEntry {
            group: "Normal 導覽",
            key: "G",
            action: "到底",
            desc: "末列保持欄",
            needs_vim: true,
        },
        KeybindingEntry {
            group: "Normal 導覽",
            key: "0",
            action: "行首",
            desc: "首欄",
            needs_vim: true,
        },
        KeybindingEntry {
            group: "Normal 導覽",
            key: "$",
            action: "行末",
            desc: "末欄",
            needs_vim: true,
        },
        KeybindingEntry {
            group: "Normal 導覽",
            key: "w",
            action: "下個詞首",
            desc: "同列下個非空起點",
            needs_vim: true,
        },
        KeybindingEntry {
            group: "Normal 導覽",
            key: "b",
            action: "上個詞首",
            desc: "同列上個非空起點",
            needs_vim: true,
        },
        KeybindingEntry {
            group: "Normal 導覽",
            key: "Ctrl-U",
            action: "上半頁",
            desc: "上移半屏",
            needs_vim: true,
        },
        KeybindingEntry {
            group: "Normal 導覽",
            key: "Ctrl-D",
            action: "下半頁",
            desc: "下移半屏",
            needs_vim: true,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hjkl_move_in_normal_with_vim_on() {
        let m = KeyModifiers::empty();
        assert_eq!(
            translate_move(Mode::Normal, true, KeyCode::Char('h'), m),
            Some((0, -1))
        );
        assert_eq!(
            translate_move(Mode::Normal, true, KeyCode::Char('j'), m),
            Some((1, 0))
        );
        assert_eq!(
            translate_move(Mode::Normal, true, KeyCode::Char('k'), m),
            Some((-1, 0))
        );
        assert_eq!(
            translate_move(Mode::Normal, true, KeyCode::Char('l'), m),
            Some((0, 1))
        );
    }

    #[test]
    fn hjkl_ignored_when_vim_off_arrows_still_work() {
        let m = KeyModifiers::empty();
        assert_eq!(
            translate_move(Mode::Normal, false, KeyCode::Char('h'), m),
            None
        );
        assert_eq!(
            translate_move(Mode::Normal, false, KeyCode::Left, m),
            Some((0, -1))
        );
    }

    #[test]
    fn normal_extended_motions_need_vim_on_and_no_ctrl_alt() {
        use NormalAction as A;
        let m = KeyModifiers::empty();
        assert_eq!(
            translate_normal(Mode::Normal, true, KeyCode::Char('g'), m),
            Some(A::FirstG)
        );
        assert_eq!(
            translate_normal(Mode::Normal, true, KeyCode::Char('G'), m),
            Some(A::GoBottom)
        );
        assert_eq!(
            translate_normal(Mode::Normal, true, KeyCode::Char('0'), m),
            Some(A::RowStart)
        );
        assert_eq!(
            translate_normal(Mode::Normal, true, KeyCode::Char('$'), m),
            Some(A::RowEnd)
        );
        assert_eq!(
            translate_normal(Mode::Normal, true, KeyCode::Char('w'), m),
            Some(A::WordNext)
        );
        assert_eq!(
            translate_normal(Mode::Normal, true, KeyCode::Char('b'), m),
            Some(A::WordPrev)
        );
        // vim 關閉：全部 None。
        for code in [
            KeyCode::Char('g'),
            KeyCode::Char('G'),
            KeyCode::Char('0'),
            KeyCode::Char('$'),
            KeyCode::Char('w'),
            KeyCode::Char('b'),
        ] {
            assert_eq!(translate_normal(Mode::Normal, false, code, m), None);
        }
        // 帶 CONTROL/ALT 的 vim 鍵不觸發（避免誤觸）。
        let ctrl = KeyModifiers::CONTROL;
        assert_eq!(
            translate_normal(Mode::Normal, true, KeyCode::Char('g'), ctrl),
            None
        );
        // 非 Normal 不觸發。
        assert_eq!(
            translate_normal(Mode::Insert, true, KeyCode::Char('w'), m),
            None
        );
    }

    #[test]
    fn ctrl_u_d_are_halfpage_only_with_ctrl_and_vim_on() {
        use NormalAction as A;
        let ctrl = KeyModifiers::CONTROL;
        let m = KeyModifiers::empty();
        assert_eq!(
            translate_normal(Mode::Normal, true, KeyCode::Char('u'), ctrl),
            Some(A::HalfUp)
        );
        assert_eq!(
            translate_normal(Mode::Normal, true, KeyCode::Char('d'), ctrl),
            Some(A::HalfDown)
        );
        // 無 CONTROL 的 u 是復原（#19），非半頁；d 則為剪下（#14）。
        assert_eq!(
            translate_normal(Mode::Normal, true, KeyCode::Char('u'), m),
            Some(A::Undo)
        );
        assert_eq!(
            translate_normal(Mode::Normal, true, KeyCode::Char('d'), m),
            Some(A::Cut)
        );
        // vim 關閉：Ctrl-U 半頁不觸發，但 `u` 復原仍可用（#19 永遠可回）。
        assert_eq!(
            translate_normal(Mode::Normal, false, KeyCode::Char('u'), m),
            Some(A::Undo)
        );
        // vim 關閉或混 ALT 皆不觸發。
        assert_eq!(
            translate_normal(Mode::Normal, false, KeyCode::Char('u'), ctrl),
            None
        );
        assert_eq!(
            translate_normal(
                Mode::Normal,
                true,
                KeyCode::Char('u'),
                KeyModifiers::CONTROL | KeyModifiers::ALT
            ),
            None
        );
    }

    #[test]
    fn i_a_enter_insert_head_tail_only_with_vim_on() {
        use NormalAction as A;
        let m = KeyModifiers::empty();
        assert_eq!(
            translate_normal(Mode::Normal, true, KeyCode::Char('i'), m),
            Some(A::EnterInsertHead)
        );
        assert_eq!(
            translate_normal(Mode::Normal, true, KeyCode::Char('a'), m),
            Some(A::EnterInsertTail)
        );
        // vim 關閉：i/a 不觸發（Enter 另行進編輯）。
        assert_eq!(
            translate_normal(Mode::Normal, false, KeyCode::Char('i'), m),
            None
        );
        assert_eq!(
            translate_normal(Mode::Normal, false, KeyCode::Char('a'), m),
            None
        );
        // 帶 CONTROL/ALT 不觸發；非 Normal 不觸發。
        assert_eq!(
            translate_normal(
                Mode::Normal,
                true,
                KeyCode::Char('i'),
                KeyModifiers::CONTROL
            ),
            None
        );
        assert_eq!(
            translate_normal(Mode::Insert, true, KeyCode::Char('i'), m),
            None
        );
    }

    #[test]
    fn insert_keys_map_to_edit_actions() {
        use InsertAction as I;
        let m = KeyModifiers::empty();
        assert_eq!(translate_insert(KeyCode::Esc, m), Some(I::ConfirmStay));
        assert_eq!(translate_insert(KeyCode::Enter, m), Some(I::ConfirmDown));
        assert_eq!(translate_insert(KeyCode::Tab, m), Some(I::ConfirmRight));
        assert_eq!(translate_insert(KeyCode::Left, m), Some(I::MoveLeft));
        assert_eq!(translate_insert(KeyCode::Right, m), Some(I::MoveRight));
        assert_eq!(translate_insert(KeyCode::Backspace, m), Some(I::Backspace));
        assert_eq!(translate_insert(KeyCode::Delete, m), Some(I::Delete));
        assert_eq!(translate_insert(KeyCode::Char('x'), m), Some(I::Type('x')));
        // Ctrl-C 取消（大小寫皆可），不當輸入。
        assert_eq!(
            translate_insert(KeyCode::Char('c'), KeyModifiers::CONTROL),
            Some(I::Cancel)
        );
        assert_eq!(
            translate_insert(KeyCode::Char('C'), KeyModifiers::CONTROL),
            Some(I::Cancel)
        );
        // 帶 Ctrl 的一般字不輸入；Up/Down 在 Insert 忽略。
        assert_eq!(
            translate_insert(KeyCode::Char('x'), KeyModifiers::CONTROL),
            None
        );
        assert_eq!(translate_insert(KeyCode::Up, m), None);
        assert_eq!(translate_insert(KeyCode::Down, m), None);
        // Ctrl/Alt + ←→ 不移文字游標（與 Normal 無 Ctrl/Alt 規則一致）。
        assert_eq!(translate_insert(KeyCode::Left, KeyModifiers::CONTROL), None);
        assert_eq!(
            translate_insert(KeyCode::Right, KeyModifiers::CONTROL | KeyModifiers::ALT),
            None
        );
    }

    #[test]
    fn visual_clipboard_struct_keys_need_vim_on_and_no_ctrl_alt() {
        use NormalAction as A;
        let m = KeyModifiers::empty();
        for (ch, expect) in [
            ('v', A::EnterVisual),
            ('y', A::Yank),
            ('d', A::Cut),
            ('p', A::Paste),
            ('r', A::FirstR),
            ('c', A::FirstC),
            ('>', A::WidenCol),
            ('<', A::NarrowCol),
            ('+', A::TallerRow),
            ('-', A::ShorterRow),
        ] {
            assert_eq!(
                translate_normal(Mode::Normal, true, KeyCode::Char(ch), m),
                Some(expect),
                "key {ch} must map"
            );
            // Visual 借用同一映射（展開用）。
            assert_eq!(
                translate_normal(Mode::Visual, true, KeyCode::Char(ch), m),
                Some(expect),
                "visual key {ch} must map"
            );
            // vim 關閉一律 None（方向鍵除外，另測）。
            assert_eq!(
                translate_normal(Mode::Normal, false, KeyCode::Char(ch), m),
                None,
                "vim off key {ch} must be None"
            );
        }
        // 大小寫：v/y/p 皆認；帶 Ctrl/Alt 不觸發。
        assert_eq!(
            translate_normal(Mode::Normal, true, KeyCode::Char('V'), m),
            Some(A::EnterVisual)
        );
        assert_eq!(
            translate_normal(
                Mode::Normal,
                true,
                KeyCode::Char('v'),
                KeyModifiers::CONTROL
            ),
            None
        );
        assert_eq!(
            translate_normal(Mode::Insert, true, KeyCode::Char('v'), m),
            None
        );
    }

    #[test]
    fn colon_enters_command_even_with_vim_off() {
        use NormalAction as A;
        let m = KeyModifiers::empty();
        // `:` 不分開關皆可進命令列（關閉後的重開逃生口）。
        assert_eq!(
            translate_normal(Mode::Normal, true, KeyCode::Char(':'), m),
            Some(A::EnterCommand)
        );
        assert_eq!(
            translate_normal(Mode::Normal, false, KeyCode::Char(':'), m),
            Some(A::EnterCommand)
        );
        // Visual 亦可（借用同一映射）。
        assert_eq!(
            translate_normal(Mode::Visual, true, KeyCode::Char(':'), m),
            Some(A::EnterCommand)
        );
        // 帶 Ctrl/Alt 不觸發；Insert 不觸發。
        assert_eq!(
            translate_normal(
                Mode::Normal,
                true,
                KeyCode::Char(':'),
                KeyModifiers::CONTROL
            ),
            None
        );
        assert_eq!(
            translate_normal(Mode::Insert, true, KeyCode::Char(':'), m),
            None
        );
    }

    #[test]
    fn slash_and_n_N_need_vim_on_and_no_ctrl_alt() {
        use NormalAction as A;
        let m = KeyModifiers::empty();
        assert_eq!(
            translate_normal(Mode::Normal, true, KeyCode::Char('/'), m),
            Some(A::EnterSearch)
        );
        assert_eq!(
            translate_normal(Mode::Normal, true, KeyCode::Char('n'), m),
            Some(A::SearchNext)
        );
        assert_eq!(
            translate_normal(Mode::Normal, true, KeyCode::Char('N'), m),
            Some(A::SearchPrev)
        );
        // vim 關閉一律 None（開關翻轉含搜尋鍵）。
        for code in [KeyCode::Char('/'), KeyCode::Char('n'), KeyCode::Char('N')] {
            assert_eq!(translate_normal(Mode::Normal, false, code, m), None);
        }
        // 帶 Ctrl/Alt 不觸發；Insert 不觸發。
        assert_eq!(
            translate_normal(
                Mode::Normal,
                true,
                KeyCode::Char('n'),
                KeyModifiers::CONTROL
            ),
            None
        );
        assert_eq!(
            translate_normal(Mode::Insert, true, KeyCode::Char('/'), m),
            None
        );
    }

    #[test]
    fn ctrl_alt_o_toggles_regardless_of_vim_switch() {
        use NormalAction as A;
        let both = KeyModifiers::CONTROL | KeyModifiers::ALT;
        // 開/關皆可切（含大寫 O，Shift 視為大小寫不敏感）。
        assert_eq!(
            translate_normal(Mode::Normal, true, KeyCode::Char('o'), both),
            Some(A::ToggleVim)
        );
        assert_eq!(
            translate_normal(Mode::Normal, false, KeyCode::Char('o'), both),
            Some(A::ToggleVim)
        );
        assert_eq!(
            translate_normal(Mode::Normal, false, KeyCode::Char('O'), both),
            Some(A::ToggleVim)
        );
        assert_eq!(
            translate_normal(Mode::Visual, true, KeyCode::Char('o'), both),
            Some(A::ToggleVim)
        );
        // 缺其一不觸發；Insert 不觸發。
        assert_eq!(
            translate_normal(
                Mode::Normal,
                true,
                KeyCode::Char('o'),
                KeyModifiers::CONTROL
            ),
            None
        );
        assert_eq!(
            translate_normal(Mode::Normal, true, KeyCode::Char('o'), KeyModifiers::ALT),
            None
        );
        assert_eq!(
            translate_normal(Mode::Insert, true, KeyCode::Char('o'), both),
            None
        );
    }

    #[test]
    fn undo_redo_available_regardless_of_vim_switch() {
        use NormalAction as A;
        let m = KeyModifiers::empty();
        let ctrl = KeyModifiers::CONTROL;
        // `u` 復原：開/關皆可（含大寫 U，Visual 亦可）。
        assert_eq!(
            translate_normal(Mode::Normal, true, KeyCode::Char('u'), m),
            Some(A::Undo)
        );
        assert_eq!(
            translate_normal(Mode::Normal, false, KeyCode::Char('u'), m),
            Some(A::Undo)
        );
        assert_eq!(
            translate_normal(Mode::Normal, false, KeyCode::Char('U'), m),
            Some(A::Undo)
        );
        assert_eq!(
            translate_normal(Mode::Visual, true, KeyCode::Char('u'), m),
            Some(A::Undo)
        );
        // `Ctrl-R` 重做：開/關皆可（含大寫 R）。
        assert_eq!(
            translate_normal(Mode::Normal, true, KeyCode::Char('r'), ctrl),
            Some(A::Redo)
        );
        assert_eq!(
            translate_normal(Mode::Normal, false, KeyCode::Char('r'), ctrl),
            Some(A::Redo)
        );
        assert_eq!(
            translate_normal(Mode::Normal, true, KeyCode::Char('R'), ctrl),
            Some(A::Redo)
        );
        assert_eq!(
            translate_normal(Mode::Visual, true, KeyCode::Char('r'), ctrl),
            Some(A::Redo)
        );
        // 混 ALT 不觸發；Insert 不觸發；裸 `r` 仍為欄前綴（需 vim 開）。
        assert_eq!(
            translate_normal(
                Mode::Normal,
                true,
                KeyCode::Char('r'),
                KeyModifiers::CONTROL | KeyModifiers::ALT
            ),
            None
        );
        assert_eq!(
            translate_normal(Mode::Insert, true, KeyCode::Char('u'), m),
            None
        );
        assert_eq!(
            translate_normal(Mode::Normal, true, KeyCode::Char('r'), m),
            Some(A::FirstR)
        );
    }

    #[test]
    fn cjk_ignored_in_normal_but_typed_in_insert_and_cmdline() {
        let m = KeyModifiers::empty();
        // 非 Insert 一律英文鍵義：中文在 Normal 無映射。
        assert_eq!(
            translate_normal(Mode::Normal, true, KeyCode::Char('中'), m),
            None
        );
        assert_eq!(
            translate_normal(Mode::Visual, true, KeyCode::Char('中'), m),
            None
        );
        // 中文只在 Insert（與命令列輸入）交給輸入。
        assert_eq!(
            translate_insert(KeyCode::Char('中'), m),
            Some(InsertAction::Type('中'))
        );
        assert_eq!(
            translate_commandline(KeyCode::Char('中'), m),
            Some(CmdlineAction::Type('中'))
        );
    }

    #[test]
    fn cmdline_keys_map_to_cmd_actions() {
        use CmdlineAction as C;
        let m = KeyModifiers::empty();
        assert_eq!(translate_commandline(KeyCode::Enter, m), Some(C::Confirm));
        assert_eq!(translate_commandline(KeyCode::Esc, m), Some(C::Cancel));
        assert_eq!(
            translate_commandline(KeyCode::Backspace, m),
            Some(C::Backspace)
        );
        assert_eq!(translate_commandline(KeyCode::Left, m), Some(C::MoveLeft));
        assert_eq!(translate_commandline(KeyCode::Right, m), Some(C::MoveRight));
        assert_eq!(
            translate_commandline(KeyCode::Char('w'), m),
            Some(C::Type('w'))
        );
        // Ctrl-C 取消（大小寫皆可），不當輸入。
        assert_eq!(
            translate_commandline(KeyCode::Char('c'), KeyModifiers::CONTROL),
            Some(C::Cancel)
        );
        // 帶 Ctrl 的一般字不輸入；Up/Down 忽略。
        assert_eq!(
            translate_commandline(KeyCode::Char('w'), KeyModifiers::CONTROL),
            None
        );
        assert_eq!(translate_commandline(KeyCode::Up, m), None);
        assert_eq!(translate_commandline(KeyCode::Down, m), None);
    }
}
