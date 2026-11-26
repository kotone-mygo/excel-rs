//! Vim 模式與按鍵轉命令（骨架：hjkl + 方向鍵移動）。
//!
//! 中文輸入只在 Insert 交給 IME，其他模式一律英文鍵義（見 #13）。

use crossterm::event::{KeyCode, KeyModifiers};

use crate::prefix::{CountUse, PendingKey};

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
    /// `G` 到底（最後使用列，空表首列）。
    GoBottom,
    /// `0` 行首（首欄）。
    RowStart,
    /// `$` 行末（最後使用欄，空表 A 欄）。
    RowEnd,
    /// `w` 下個詞首（同列下個非空連段起點，無則最後使用欄）。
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
    /// `s` 清空並編輯：以空編輯緩衝進入 Insert（#197；僅 Normal）。
    ClearAndEdit,
    /// Visual 下 `i`：對選取整區做文首插入（#109；模式差異只在翻譯層）。
    RangeInsertHead,
    /// Visual 下 `a`：對選取整區做文尾插入（#109）。
    RangeInsertTail,
    /// `v` 進入 Visual（#14，錨點為當前格）。
    EnterVisual,
    /// Visual 下 `v`/`V`/`q` 退出選取（#56；`EnterVisual` 仍為進入）。
    ExitVisual,
    /// `y` 複製（#14；Visual 為範圍，Normal 為單格）。
    Yank,
    /// `d` 剪下（#14；來源清空，Normal 為單格）。
    Cut,
    /// `p` 貼上（#14；Normal 對齊游標、Visual 貼滿選取；公式逐塊偏移，#101）。
    Paste,
    /// Visual 下 `f`：以選取前端一或兩格為種子填滿其餘格（#194、ADR-0043）。
    FillSelection,
    /// Visual 下 `M`：合併選取（#170；模式差異只在翻譯層）。
    MergeSelection,
    /// Normal 下 `M`：取消游標所在合併（#170）。
    UnmergeAtCursor,
    /// 首個 `r`（等 `i`/`o`/`d` 成列插入/刪除，#14）。
    FirstR,
    /// 首個 `c`（等 `i`/`o`/`d` 成欄插入/刪除，#14）。
    FirstC,
    /// 首個 `m`（等 `{a-z}` 記下書籤，#195）。
    FirstM,
    /// 首個 `'`（等 `{a-z}` 跳到書籤，#195；與 [`Self::FirstBacktick`] 同義）。
    FirstQuote,
    /// 首個反引號（等 `{a-z}` 跳到書籤，#195；與 [`Self::FirstQuote`] 同義）。
    FirstBacktick,
    /// `>` 加寬游標欄（#14）。
    WidenCol,
    /// `<` 收窄游標欄（#14）。
    NarrowCol,
    /// `+` 加高游標列（#14）。
    TallerRow,
    /// `-` 降低游標列（#14）。
    ShorterRow,
    /// `W` 全域自動換行開關（#34；純檢視，不入復原棧不動髒旗）。
    ToggleWrap,
    /// `:` 進入命令列（#18；vim 開關無關，關閉後的重開逃生口）。
    EnterCommand,
    /// `/` 進入搜尋（#18；需 vim 開啟）。
    EnterSearch,
    /// `n` 下個搜尋命中（#18；需 vim 開啟）。
    SearchNext,
    /// `N` 上個搜尋命中（#18；需 vim 開啟）。
    SearchPrev,
    /// `Alt+C` 切換搜尋大小寫敏感（#122；僅 Normal，需 vim 開啟）。
    ToggleSearchCase,
    /// `Ctrl-Alt-O` 切換 Vim 開關（#18；vim 開關無關）。
    ToggleVim,
    /// `u` 復原（#19；vim 開關無關，Visual 先退選取）。
    Undo,
    /// `Ctrl-R` 重做（#19；vim 開關無關）。
    Redo,
    /// `.` 重播上次變更（#86；僅 Normal，需 vim 開啟）。
    RepeatLast,
}

impl NormalAction {
    /// 這個動作怎麼處理待定數字（#134）：分派在執行前 resolve 一次。
    ///
    /// match 不得有 `_` arm：新增動作時必須回答 count 用途。
    pub fn count_use(self) -> CountUse {
        match self {
            Self::Move(..) | Self::WordNext | Self::WordPrev => CountUse::Times,
            Self::GoBottom => CountUse::Absolute,
            Self::FirstG
            | Self::FirstR
            | Self::FirstC
            | Self::FirstM
            | Self::FirstQuote
            | Self::FirstBacktick => CountUse::Pending,
            Self::RowStart
            | Self::RowEnd
            | Self::HalfUp
            | Self::HalfDown
            | Self::EnterInsertHead
            | Self::EnterInsertTail
            | Self::ClearAndEdit
            | Self::RangeInsertHead
            | Self::RangeInsertTail
            | Self::EnterVisual
            | Self::ExitVisual
            | Self::Yank
            | Self::Cut
            | Self::Paste
            | Self::FillSelection
            | Self::MergeSelection
            | Self::UnmergeAtCursor
            | Self::WidenCol
            | Self::NarrowCol
            | Self::TallerRow
            | Self::ShorterRow
            | Self::ToggleWrap
            | Self::EnterCommand
            | Self::EnterSearch
            | Self::SearchNext
            | Self::SearchPrev
            | Self::ToggleSearchCase
            | Self::ToggleVim
            | Self::Undo
            | Self::Redo
            | Self::RepeatLast => CountUse::Discard,
        }
    }
}

/// 前綴第二鍵命令（`g`/`r`/`c`；#43、#134）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecondKeyAction {
    /// `gg` 到頂（有數字則到第 N 列；保留數字前綴）。
    GoTop,
    /// `gt` 下一張工作表（切表前丟棄數字前綴）。
    NextSheet,
    /// `gT` 上一張工作表（切表前丟棄數字前綴）。
    PrevSheet,
    /// `g=` 自動適寬（數字前綴只執行一次）。
    AutoFit,
    /// `ri` 在游標列前插一列。
    InsertRowBefore,
    /// `ro` 在游標列後插一列。
    InsertRowAfter,
    /// `rd` 刪游標列。
    DeleteRow,
    /// `ci` 在游標欄左插一欄。
    InsertColBefore,
    /// `co` 在游標欄右插一欄。
    InsertColAfter,
    /// `cd` 刪游標欄。
    DeleteCol,
    /// `m{a-z}` 記下游標格的書籤（字母已由翻譯層驗證為 a–z，#195）。
    SetMark(char),
    /// `'{a-z}`／`` `{a-z} `` 跳回書籤（兩鍵同義；字母已驗證，#195）。
    JumpMark(char),
}

impl SecondKeyAction {
    /// 第二鍵怎麼處理待定數字（#134）：只有 `gg` 是絕對位置。
    pub fn count_use(self) -> CountUse {
        match self {
            Self::GoTop => CountUse::Absolute,
            Self::NextSheet
            | Self::PrevSheet
            | Self::AutoFit
            | Self::InsertRowBefore
            | Self::InsertRowAfter
            | Self::DeleteRow
            | Self::InsertColBefore
            | Self::InsertColAfter
            | Self::DeleteCol
            | Self::SetMark(_)
            | Self::JumpMark(_) => CountUse::Discard,
        }
    }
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
    /// 文字游標上移一畫面行（#49；ADR-0058 §11 起以窗格行為單位）。
    MoveUp,
    /// 文字游標下移一畫面行（#49；ADR-0058 §11 起以窗格行為單位）。
    MoveDown,
    /// 文字游標到硬行行首（#49）。
    Home,
    /// 文字游標到硬行行尾（#49）。
    End,
    /// 刪游標前一字。
    Backspace,
    /// 刪游標處一字。
    Delete,
    /// `Ctrl+J` 插入格內換行（#49、ADR-0010）。
    Newline,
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
/// - `Esc`：無修飾亦認（`vim` 開關無關）。
/// - `Ctrl+J`：插入格內換行（LF，ADR-0010）。
/// - `Enter`：`ALT` → 忽略（ADR-0010）；其餘 → 確認下移。
/// - `Tab`/`Left`/`Right`/`Up`/`Down`/`Home`/`End`：需無 `CONTROL`/`ALT`
///   （`SHIFT` 可）。
/// - `Char('c'/'C') + CONTROL`（不可混 `ALT`）：取消。
/// - 其餘 `Char`：需無 `CONTROL`/`ALT`（`SHIFT` 可）才視為輸入。
pub fn translate_insert(code: KeyCode, mods: KeyModifiers) -> Option<InsertAction> {
    let ctrl = mods.contains(KeyModifiers::CONTROL);
    let alt = mods.contains(KeyModifiers::ALT);
    let plain = !ctrl && !alt;
    match code {
        KeyCode::Esc => Some(InsertAction::ConfirmStay),
        KeyCode::Enter if ctrl && alt => None,
        // ADR-0010：Alt+Enter 已移除；即使終端送得到也不換行、不確認。
        KeyCode::Enter if alt => None,
        KeyCode::Enter => Some(InsertAction::ConfirmDown),
        KeyCode::Tab if plain => Some(InsertAction::ConfirmRight),
        KeyCode::Left if plain => Some(InsertAction::MoveLeft),
        KeyCode::Right if plain => Some(InsertAction::MoveRight),
        KeyCode::Up if plain => Some(InsertAction::MoveUp),
        KeyCode::Down if plain => Some(InsertAction::MoveDown),
        KeyCode::Home if plain => Some(InsertAction::Home),
        KeyCode::End if plain => Some(InsertAction::End),
        KeyCode::Backspace if plain => Some(InsertAction::Backspace),
        KeyCode::Delete if plain => Some(InsertAction::Delete),
        // ADR-0010：Ctrl+J 是 LF（0x0A），raw mode 下與 Enter 的 CR（0x0D）不同。
        KeyCode::Char(ch) if ctrl && !alt && (ch == 'j' || ch == 'J') => {
            Some(InsertAction::Newline)
        }
        KeyCode::Char(ch) if ctrl && !alt && (ch == 'c' || ch == 'C') => Some(InsertAction::Cancel),
        KeyCode::Char(ch) if plain => Some(InsertAction::Type(ch)),
        _ => None,
    }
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
    /// `Alt+C` 切換搜尋大小寫敏感（#122；僅搜尋輸入）。
    ToggleCase,
}

/// 將命令列 / 搜尋輸入按鍵譯為編輯命令（`None` = 忽略）。
///
/// - `Esc`：無修飾亦認取消（`vim` 開關無關）。
/// - `Enter`：需無 `CONTROL`/`ALT` 才執行（#49：修飾鍵不誤送）。
/// - `Backspace` / `Left` / `Right`：需無 `CONTROL`/`ALT`。
/// - `Char('c'/'C') + CONTROL`（不可混 `ALT`）：取消。
/// - `Char('c'/'C') + ALT`（不可混 `CONTROL`）：切換搜尋大小寫（#122）。
/// - 其餘 `Char`：需無 `CONTROL`/`ALT` 才視為輸入（含中文 queries）。
/// - `Up`/`Down` 等：`None`。
pub fn translate_commandline(code: KeyCode, mods: KeyModifiers) -> Option<CmdlineAction> {
    let ctrl = mods.contains(KeyModifiers::CONTROL);
    let alt = mods.contains(KeyModifiers::ALT);
    match code {
        KeyCode::Esc => return Some(CmdlineAction::Cancel),
        KeyCode::Enter => {
            if !ctrl && !alt {
                return Some(CmdlineAction::Confirm);
            }
            return None;
        }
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
        if alt && !ctrl && (ch == 'c' || ch == 'C') {
            return Some(CmdlineAction::ToggleCase);
        }
        if ctrl || alt {
            return None;
        }
        return Some(CmdlineAction::Type(ch));
    }
    None
}

/// 將前綴第二鍵譯為命令（`None` = 不是這個前綴的第二鍵）。
///
/// `g`/`r`/`c` 都拒絕 Ctrl/Alt（`gT` 的大寫可帶 SHIFT）；miss 由呼叫端
/// 清前綴後落回一般分派（#134）。
pub fn translate_second_key(
    key: PendingKey,
    code: KeyCode,
    mods: KeyModifiers,
) -> Option<SecondKeyAction> {
    if mods.contains(KeyModifiers::CONTROL) || mods.contains(KeyModifiers::ALT) {
        return None;
    }
    match key {
        PendingKey::G => match code {
            KeyCode::Char('g') => Some(SecondKeyAction::GoTop),
            KeyCode::Char('t') => Some(SecondKeyAction::NextSheet),
            KeyCode::Char('T') => Some(SecondKeyAction::PrevSheet),
            KeyCode::Char('=') => Some(SecondKeyAction::AutoFit),
            _ => None,
        },
        PendingKey::R => match code {
            KeyCode::Char('i') | KeyCode::Char('I') => Some(SecondKeyAction::InsertRowBefore),
            KeyCode::Char('o') | KeyCode::Char('O') => Some(SecondKeyAction::InsertRowAfter),
            KeyCode::Char('d') | KeyCode::Char('D') => Some(SecondKeyAction::DeleteRow),
            _ => None,
        },
        PendingKey::C => match code {
            KeyCode::Char('i') | KeyCode::Char('I') => Some(SecondKeyAction::InsertColBefore),
            KeyCode::Char('o') | KeyCode::Char('O') => Some(SecondKeyAction::InsertColAfter),
            KeyCode::Char('d') | KeyCode::Char('D') => Some(SecondKeyAction::DeleteCol),
            _ => None,
        },
        // 書籤只吃小寫 a–z；其餘走 miss 路徑（由分派層提示字母範圍，#195）。
        PendingKey::M => match code {
            KeyCode::Char(ch) if ch.is_ascii_lowercase() => Some(SecondKeyAction::SetMark(ch)),
            _ => None,
        },
        PendingKey::Jump => match code {
            KeyCode::Char(ch) if ch.is_ascii_lowercase() => Some(SecondKeyAction::JumpMark(ch)),
            _ => None,
        },
    }
}

/// 將 Normal 按鍵譯為導覽命令（`None` = 非導覽鍵，交後續票處理）。
///
/// - 方向鍵：`vim_enabled` 無關皆可移動。
/// - `:` 進命令列與 `Ctrl-Alt-O` 切換開關：`vim_enabled` 無關
///   （關閉後的重開逃生口）。
/// - `u` 復原與 `Ctrl-R` 重做（#19）：`vim_enabled` 無關，保證永遠可回。
/// - `hjkl` / `g` / `G` / `0` / `$` / `w` / `b` / `i` / `a` / `s` / `v` / `y`
///   / `d` / `p` / `r` / `c` / `m` / `'` / `` ` `` / `>` / `<` / `+` / `-` /
///   `/` / `n` / `N` / `.`（`s` 與 `.` 僅 Normal）：需 `vim_enabled` 且無
///   `CONTROL`/`ALT`。
/// - `Ctrl-U` / `Ctrl-D`：需 `vim_enabled`（`CONTROL` 修飾；`ALT` 不可混）。
/// - Visual 裸 `q` 退出選取：`vim_enabled` 無關（逃生口，映射於閘門前）。
/// - 非 Normal/Visual 模式：一律 `None`。
///
/// 註：本函數擁有 Normal/Visual 的模式差異（#56）：Visual 下 `v`/`V` 與裸
/// `q` 譯為 [`NormalAction::ExitVisual`]，`i`/`a` 譯為
/// [`NormalAction::RangeInsertHead`]／[`NormalAction::RangeInsertTail`]；Normal
/// 下 `v`/`V` 仍為 [`NormalAction::EnterVisual`]、`i`/`a` 仍為
/// [`NormalAction::EnterInsertHead`]／[`NormalAction::EnterInsertTail`]，`s` 為
/// [`NormalAction::ClearAndEdit`]（Visual 不綁，#197）。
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
        // Visual 裸 `q` 退出選取（逃生口與 `:`/`u` 同類，先於 vim 閘門；#56）。
        if mode == Mode::Visual && !ctrl && !alt && matches!(code, KeyCode::Char('q')) {
            return Some(NormalAction::ExitVisual);
        }
    }
    if !vim_enabled {
        return None;
    }
    let ctrl = mods.contains(KeyModifiers::CONTROL);
    let alt = mods.contains(KeyModifiers::ALT);
    // Alt-C 搜尋大小寫切換（#122）：只在 Normal；Visual、Insert 忽略。
    if mode == Mode::Normal
        && alt
        && !ctrl
        && matches!(code, KeyCode::Char('c') | KeyCode::Char('C'))
    {
        return Some(NormalAction::ToggleSearchCase);
    }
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
        KeyCode::Char('W') => Some(NormalAction::ToggleWrap),
        KeyCode::Char('b') => Some(NormalAction::WordPrev),
        KeyCode::Char('i') => Some(if mode == Mode::Visual {
            NormalAction::RangeInsertHead
        } else {
            NormalAction::EnterInsertHead
        }),
        KeyCode::Char('a') => Some(if mode == Mode::Visual {
            NormalAction::RangeInsertTail
        } else {
            NormalAction::EnterInsertTail
        }),
        // `s` 清空並編輯（#197）：只綁 Normal；Visual 已有範圍編輯與剪下。
        KeyCode::Char('s') if mode == Mode::Normal => Some(NormalAction::ClearAndEdit),
        KeyCode::Char('v') | KeyCode::Char('V') => Some(if mode == Mode::Visual {
            NormalAction::ExitVisual
        } else {
            NormalAction::EnterVisual
        }),
        KeyCode::Char('y') | KeyCode::Char('Y') => Some(NormalAction::Yank),
        KeyCode::Char('d') | KeyCode::Char('D') => Some(NormalAction::Cut),
        KeyCode::Char('p') | KeyCode::Char('P') => Some(NormalAction::Paste),
        // `f` 只在 Visual：以選取前端推數列（#194）；Normal 保留未綁定。
        KeyCode::Char('f') if mode == Mode::Visual => Some(NormalAction::FillSelection),
        // `M`：Visual 合併選取、Normal 取消所在合併（#170）；count 丟棄。
        KeyCode::Char('M') => Some(if mode == Mode::Visual {
            NormalAction::MergeSelection
        } else {
            NormalAction::UnmergeAtCursor
        }),
        KeyCode::Char('r') => Some(NormalAction::FirstR),
        KeyCode::Char('c') => Some(NormalAction::FirstC),
        // 書籤（#195）：`m` 記、`'` 與反引號同義跳；第二鍵在第二鍵區塊驗證。
        KeyCode::Char('m') => Some(NormalAction::FirstM),
        KeyCode::Char('\'') => Some(NormalAction::FirstQuote),
        KeyCode::Char('`') => Some(NormalAction::FirstBacktick),
        KeyCode::Char('>') => Some(NormalAction::WidenCol),
        KeyCode::Char('<') => Some(NormalAction::NarrowCol),
        KeyCode::Char('+') => Some(NormalAction::TallerRow),
        KeyCode::Char('-') => Some(NormalAction::ShorterRow),
        KeyCode::Char('/') => Some(NormalAction::EnterSearch),
        KeyCode::Char('n') => Some(NormalAction::SearchNext),
        KeyCode::Char('N') => Some(NormalAction::SearchPrev),
        // `.` 只在 Normal 重播（Visual 下忽略；#86、ADR-0017）。
        KeyCode::Char('.') if mode == Mode::Normal => Some(NormalAction::RepeatLast),
        _ => None,
    }
}

/// 將按鍵譯為移動（`None` = 非移動鍵，交後續票處理）。
///
/// - `vim_enabled == true`：`hjkl` + 方向鍵皆可移動。
/// - `vim_enabled == false`：僅方向鍵可移動（無 modal）。
///
/// 註：#12 起以 [`translate_normal`] 為真相源；本函數保留作測試相容墊片。
#[cfg(test)]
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

/// 命令列的動詞（`:` 後面第一個字，含 `!` 與 `g=` 這類拼法）。
///
/// `AppState::exec_command` 只認這些；`parse` 之外的 head 一律回「未知命令」。
/// 新增動詞要同時回答兩件事，缺一不可：
///
/// - `exec_command` 的 `match` 是窮舉的，沒有 `_` 分支；
/// - `ColonCommand::help_needle` 的 `match` 也是窮舉的，而
///   `every_colon_command_is_documented` 會拿它去比對 `help_entries()`。
///
/// 也就是說「加一個命令」不可能只加在派送那一邊（#198 的 `:freeze`
/// 一覽漏列就是這樣發生的）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ColonCommand {
    /// `:w [++enc=…] [路徑]`
    Write,
    /// `:wq [++enc=…] [路徑]`
    WriteQuit,
    /// `:e [++enc=…] [路徑]`
    Open,
    /// `:e! [++enc=…] [路徑]`
    OpenForce,
    /// `:new [路徑]`
    New,
    /// `:new! [路徑]`
    NewForce,
    /// `:q`
    Quit,
    /// `:q!`
    QuitForce,
    /// `:bg <色名|#RRGGBB|none>`
    Background,
    /// `:fg <色名|#RRGGBB|none>`
    Foreground,
    /// `:align <left|center|right|none>`
    Align,
    /// `:freeze [off]`
    Freeze,
    /// `:merge`
    Merge,
    /// `:unmerge`
    Unmerge,
    /// `:fill`
    FillSeries,
    /// `:help`
    Help,
    /// `:set <名稱> [值]`
    Set,
    /// `:sheetnew`
    SheetNew,
    /// `:sheetrename`
    SheetRename,
    /// `:sheetdelete`
    SheetDelete,
    /// `:sheetmove`
    SheetMove,
    /// `:sheets`
    Sheets,
    /// `:mark <a-z>`
    Mark,
    /// `:delmark <a-z>`
    Delmark,
    /// `:marks`
    Marks,
    /// `:g=`
    Autofit,
}

impl ColonCommand {
    /// 每個命令一次，順序即一覽 `命令區` 的閱讀順序（覆蓋測試遍歷它）。
    #[cfg(test)]
    pub(crate) const ALL: &'static [Self] = &[
        Self::Write,
        Self::Open,
        Self::OpenForce,
        Self::New,
        Self::NewForce,
        Self::Quit,
        Self::QuitForce,
        Self::WriteQuit,
        Self::SheetNew,
        Self::SheetRename,
        Self::SheetDelete,
        Self::SheetMove,
        Self::Sheets,
        Self::Mark,
        Self::Delmark,
        Self::Marks,
        Self::Freeze,
        Self::Background,
        Self::Foreground,
        Self::Align,
        Self::Set,
        Self::Help,
        Self::Merge,
        Self::Unmerge,
        Self::FillSeries,
        Self::Autofit,
    ];

    /// 命令列的第一個字 → 動詞；`None` 由呼叫端報「未知命令」。
    pub(crate) fn parse(head: &str) -> Option<Self> {
        Some(match head {
            "w" => Self::Write,
            "wq" => Self::WriteQuit,
            "e" => Self::Open,
            "e!" => Self::OpenForce,
            "new" => Self::New,
            "new!" => Self::NewForce,
            "q" => Self::Quit,
            "q!" => Self::QuitForce,
            "bg" => Self::Background,
            "fg" => Self::Foreground,
            "align" => Self::Align,
            "freeze" => Self::Freeze,
            "merge" => Self::Merge,
            "unmerge" => Self::Unmerge,
            "fill" => Self::FillSeries,
            "help" => Self::Help,
            "set" => Self::Set,
            "sheetnew" => Self::SheetNew,
            "sheetrename" => Self::SheetRename,
            "sheetdelete" => Self::SheetDelete,
            "sheetmove" => Self::SheetMove,
            "sheets" => Self::Sheets,
            "mark" => Self::Mark,
            "delmark" => Self::Delmark,
            "marks" => Self::Marks,
            "g=" => Self::Autofit,
            _ => return None,
        })
    }

    /// 這個命令在一覽裡被提到的字串（命令本身，不含參數）。
    ///
    /// 一覽只在少數列上佔一個 `key`（`:merge`／`:unmerge`／`:fill`／`:g=`
    /// 併在對應按鍵的 `desc` 裡），所以覆蓋測試比對的是整份目錄的文字，
    /// 不是只看 `key`：契約是「使用者在一覽裡看得到這個命令」。
    #[cfg(test)]
    fn help_needle(self) -> &'static str {
        match self {
            Self::Write => ":w",
            Self::WriteQuit => ":wq",
            Self::Open => ":e",
            Self::OpenForce => ":e!",
            Self::New => ":new",
            Self::NewForce => ":new!",
            Self::Quit => ":q",
            Self::QuitForce => ":q!",
            Self::Background => ":bg",
            Self::Foreground => ":fg",
            Self::Align => ":align",
            Self::Freeze => ":freeze",
            Self::Merge => ":merge",
            Self::Unmerge => ":unmerge",
            Self::FillSeries => ":fill",
            Self::Help => ":help",
            Self::Set => ":set",
            Self::SheetNew => ":sheetnew",
            Self::SheetRename => ":sheetrename",
            Self::SheetDelete => ":sheetdelete",
            Self::SheetMove => ":sheetmove",
            Self::Sheets => ":sheets",
            Self::Mark => ":mark",
            Self::Delmark => ":delmark",
            Self::Marks => ":marks",
            Self::Autofit => ":g=",
        }
    }
}

/// 按鍵綁定一覽框標題（#199：`:help` 與 `?` 共用同一個全螢幕覆蓋）。
///
/// 用語統一為 `Keybinding（按鍵綁定）`（見 GLOSSARY）；`快捷鍵` 僅口語別名。
/// 轉譯語義仍以 `translate_*` 為準，本目錄只擁有顯示文案。
pub const HELP_TITLE: &str = "按鍵綁定一覽（Esc/?/q 關閉；gg/G 首尾）";
/// 八群順序（#199 全量分群；群標題由渲染層加 `▍`）。
pub const HELP_GROUPS: [&str; 8] = [
    "Normal 導覽",
    "Visual 與剪貼結構",
    "Insert",
    "命令列與搜尋輸入",
    "全域",
    "一覽內",
    "命令區",
    "當機還原（提示時）",
];

/// 按鍵綁定一覽條目（#20 真相源方向：集中定義，渲染層只排版）。
///
/// 用語統一為 `Keybinding（按鍵綁定）`（見 GLOSSARY）。
/// 轉譯語義仍以 `translate_*` 為準，本目錄只擁有顯示文案。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeybindingEntry {
    /// 分群（限 [`HELP_GROUPS`] 八群之一）。
    pub group: &'static str,
    /// 按鍵標籤（如 `hjkl`、`gg`、`Ctrl-D`；組合鍵以兩鍵序列呈現）。
    pub key: &'static str,
    /// 動作（如 `移動`、`到頂`）。
    pub action: &'static str,
    /// 說明（如 `左下上右一格`）。
    pub desc: &'static str,
    /// 是否需要 Vim 開啟（`false` 表示開關無關，如方向鍵）。
    pub needs_vim: bool,
}

/// 集中式按鍵綁定目錄（#199 全量八群真相源；渲染層只排版）。
pub fn help_entries() -> &'static [KeybindingEntry] {
    &[
        KeybindingEntry {
            group: "Normal 導覽",
            key: "hjkl",
            action: "移動",
            desc: "左下上右一格，N+hjkl重複N格",
            needs_vim: true,
        },
        KeybindingEntry {
            group: "Normal 導覽",
            key: "方向鍵",
            action: "移動",
            desc: "上下左右一格，Vim開啟時N+重複N格",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "Normal 導覽",
            key: "gg",
            action: "到頂",
            desc: "首列保持欄，N+gg到第N列1-based",
            needs_vim: true,
        },
        KeybindingEntry {
            group: "Normal 導覽",
            key: "G",
            action: "到底",
            desc: "最後使用列保持欄，N+G到第N列1-based",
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
            desc: "最後使用欄",
            needs_vim: true,
        },
        KeybindingEntry {
            group: "Normal 導覽",
            key: "w",
            action: "下個詞首",
            desc: "同列下個非空起點，無則最後使用欄；N+w/b連跳N詞首",
            needs_vim: true,
        },
        KeybindingEntry {
            group: "Normal 導覽",
            key: "b",
            action: "上個詞首",
            desc: "同列上個非空起點，N+w/b連跳N詞首",
            needs_vim: true,
        },
        KeybindingEntry {
            group: "Normal 導覽",
            key: "m{a-z}",
            action: "記下書籤",
            desc: "記下游標格位址（含工作表）；:mark 不須 Vim",
            needs_vim: true,
        },
        KeybindingEntry {
            group: "Normal 導覽",
            key: "'{a-z}／`{a-z}",
            action: "跳到書籤",
            desc: "兩者同義；:mark／:marks 不須 Vim",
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
        KeybindingEntry {
            group: "Normal 導覽",
            key: "gt",
            action: "下一張工作表",
            desc: "環繞切表",
            needs_vim: true,
        },
        KeybindingEntry {
            group: "Normal 導覽",
            key: "gT",
            action: "上一張工作表",
            desc: "環繞切表",
            needs_vim: true,
        },
        KeybindingEntry {
            group: "Visual 與剪貼結構",
            key: "v",
            action: "進入/退出 Visual",
            desc: "錨點為當前格",
            needs_vim: true,
        },
        KeybindingEntry {
            group: "Visual 與剪貼結構",
            key: "y",
            action: "複製",
            desc: "範圍或單格到剪貼簿",
            needs_vim: true,
        },
        KeybindingEntry {
            group: "Visual 與剪貼結構",
            key: "d",
            action: "剪下",
            desc: "複製後清空來源",
            needs_vim: true,
        },
        KeybindingEntry {
            group: "Visual 與剪貼結構",
            key: "p",
            action: "貼上",
            desc: "Visual 貼滿選取，Normal 對齊游標",
            needs_vim: true,
        },
        KeybindingEntry {
            group: "Visual 與剪貼結構",
            key: "f",
            action: "填滿",
            desc: "由選取前端推數列；:fill 不須 Vim",
            needs_vim: true,
        },
        KeybindingEntry {
            group: "Visual 與剪貼結構",
            key: "M",
            action: "合併／取消合併",
            desc: "Visual 合併選取、取消；:merge／:unmerge 不須Vim",
            needs_vim: true,
        },
        KeybindingEntry {
            group: "Visual 與剪貼結構",
            key: "ri",
            action: "列上插",
            desc: "游標列前插入一列",
            needs_vim: true,
        },
        KeybindingEntry {
            group: "Visual 與剪貼結構",
            key: "ro",
            action: "列下插",
            desc: "游標列後插入一列",
            needs_vim: true,
        },
        KeybindingEntry {
            group: "Visual 與剪貼結構",
            key: "rd",
            action: "刪列",
            desc: "刪除游標列",
            needs_vim: true,
        },
        KeybindingEntry {
            group: "Visual 與剪貼結構",
            key: "ci",
            action: "欄左插",
            desc: "游標欄前插入一欄",
            needs_vim: true,
        },
        KeybindingEntry {
            group: "Visual 與剪貼結構",
            key: "co",
            action: "欄右插",
            desc: "游標欄後插入一欄",
            needs_vim: true,
        },
        KeybindingEntry {
            group: "Visual 與剪貼結構",
            key: "cd",
            action: "刪欄",
            desc: "刪除游標欄",
            needs_vim: true,
        },
        KeybindingEntry {
            group: "Visual 與剪貼結構",
            key: ">",
            action: "加寬",
            desc: "游標欄加寬（合併區域每欄各加一）",
            needs_vim: true,
        },
        KeybindingEntry {
            group: "Visual 與剪貼結構",
            key: "<",
            action: "收窄",
            desc: "游標欄收窄（合併區域每欄各減一）",
            needs_vim: true,
        },
        KeybindingEntry {
            group: "Visual 與剪貼結構",
            key: "g=",
            action: "自動適寬",
            desc: "游標欄／選取欄依顯示文字量（含合併）；:g= 使用範圍、不須 Vim",
            needs_vim: true,
        },
        KeybindingEntry {
            group: "Visual 與剪貼結構",
            key: "+",
            action: "加高",
            desc: "游標列加高",
            needs_vim: true,
        },
        KeybindingEntry {
            group: "Visual 與剪貼結構",
            key: "-",
            action: "降低",
            desc: "游標列降低",
            needs_vim: true,
        },
        KeybindingEntry {
            group: "Visual 與剪貼結構",
            key: "W",
            action: "自動換行開關",
            desc: "全域折行顯示開關",
            needs_vim: true,
        },
        KeybindingEntry {
            group: "Visual 與剪貼結構",
            key: ".",
            action: "重複上次變更",
            desc: "在當前位置重播，移動不更新",
            needs_vim: true,
        },
        KeybindingEntry {
            group: "Insert",
            key: "i",
            action: "進入 Insert",
            desc: "文首編輯（Visual 整區）",
            needs_vim: true,
        },
        KeybindingEntry {
            group: "Insert",
            key: "a",
            action: "進入 Insert",
            desc: "文尾編輯（Visual 整區）",
            needs_vim: true,
        },
        KeybindingEntry {
            group: "Insert",
            key: "s",
            action: "清空並編輯",
            desc: "清空此格後進 Insert；Ctrl-C 保留原內容",
            needs_vim: true,
        },
        KeybindingEntry {
            group: "Insert",
            key: "字元",
            action: "輸入",
            desc: "插入一字",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "Insert",
            key: "←",
            action: "游標左移",
            desc: "文字游標左移",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "Insert",
            key: "→",
            action: "游標右移",
            desc: "文字游標右移",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "Insert",
            key: "↑",
            action: "游標上移",
            desc: "上一畫面行，保留目標欄",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "Insert",
            key: "↓",
            action: "游標下移",
            desc: "下一畫面行，保留目標欄",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "Insert",
            key: "Home",
            action: "行首",
            desc: "所在硬行行首",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "Insert",
            key: "End",
            action: "行尾",
            desc: "所在硬行行尾",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "Insert",
            key: "Backspace",
            action: "刪除前字",
            desc: "刪游標前一字",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "Insert",
            key: "Delete",
            action: "刪除當字",
            desc: "刪游標處一字",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "Insert",
            key: "Esc",
            action: "確認停留",
            desc: "落格停留原位",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "Insert",
            key: "Ctrl-J",
            action: "格內換行",
            desc: "同格插入換行",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "Insert",
            key: "Enter",
            action: "確認下移",
            desc: "落格下移一格",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "Insert",
            key: "Tab",
            action: "確認右移",
            desc: "落格右移一格",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "Insert",
            key: "Ctrl-C",
            action: "取消",
            desc: "丟棄緩衝還原",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "命令列與搜尋輸入",
            key: "字元（含 ?）",
            action: "輸入",
            desc: "插入一字問號即文字",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "命令列與搜尋輸入",
            key: "Backspace",
            action: "刪除前字",
            desc: "刪游標前一字",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "命令列與搜尋輸入",
            key: "←",
            action: "游標左移",
            desc: "文字游標左移",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "命令列與搜尋輸入",
            key: "→",
            action: "游標右移",
            desc: "文字游標右移",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "命令列與搜尋輸入",
            key: "Enter",
            action: "執行",
            desc: "執行命令或搜尋",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "命令列與搜尋輸入",
            key: "Esc",
            action: "取消",
            desc: "丟棄回 Normal",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "命令列與搜尋輸入",
            key: "Ctrl-C",
            action: "取消",
            desc: "丟棄回 Normal",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "全域",
            key: ":",
            action: "進入命令列",
            desc: "輸入命令",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "全域",
            key: "Ctrl-Alt-O",
            action: "切換 Vim 開關",
            desc: "開關切換",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "全域",
            key: "u",
            action: "復原",
            desc: "復原一步",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "全域",
            key: "Ctrl-R",
            action: "重做",
            desc: "重做一步",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "全域",
            key: "?",
            action: "按鍵綁定一覽",
            desc: "開／關覆蓋；同 :help；Visual 選取保留",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "全域",
            key: "F1",
            action: "公式速查",
            desc: "開關公式速查覆蓋",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "全域",
            key: "Esc",
            action: "關閉或退出或清除",
            desc: "一覽關閉 選取保留 Visual退出 前綴清除 命中高亮清除",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "全域",
            key: "q",
            action: "關閉或退出選取",
            desc: "一覽內關閉 選取保留 不離開 Visual退出",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "全域",
            key: "Ctrl-C",
            action: "離開或取消",
            desc: "Normal離開 Visual退出 輸入取消 一覽內忽略",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "全域",
            key: "Enter",
            action: "進入 Insert",
            desc: "Vim關閉時文尾編輯",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "一覽內",
            key: "j／k",
            action: "捲動",
            desc: "上下移一列（↑／↓ 同義）",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "一覽內",
            key: "h／l",
            action: "橫向",
            desc: "左右移一欄（←／→ 同義；僅超寬時作用）",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "一覽內",
            key: "Ctrl-D／U",
            action: "半頁",
            desc: "上下半頁（PgUp／PgDn 同義）",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "一覽內",
            key: "gg／G",
            action: "首尾",
            desc: "跳到頁首／頁尾",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "命令區",
            key: ":w [路徑]",
            action: "存檔",
            desc: "落盤清未存檔旗；++enc=編碼 指定 CSV 編碼",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "命令區",
            key: ":e [路徑]",
            action: "開啟檔案",
            desc: "換文件不寫檔；CSV ++enc=編碼；髒則擋，:e! 強制",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "命令區",
            key: ":new [路徑]",
            action: "建立新檔",
            desc: "換空白簿不寫檔；髒則擋，:new! 強制",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "命令區",
            key: ":q",
            action: "離開",
            desc: "髒則擋",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "命令區",
            key: ":q!",
            action: "強制離開",
            desc: "捨棄未存檔",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "命令區",
            key: ":wq [路徑]",
            action: "存檔離開",
            desc: "存檔後離開；++enc=編碼 同 :w",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "命令區",
            key: ":sheetnew",
            action: "新增工作表",
            desc: "<名稱>；名可含空格",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "命令區",
            key: ":sheetrename",
            action: "工作表改名",
            desc: "<索引> <名稱>；1 基",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "命令區",
            key: ":sheetdelete",
            action: "刪除工作表",
            desc: "<索引>；1 基，末表不可刪",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "命令區",
            key: ":sheetmove",
            action: "移動工作表",
            desc: "<起點> <終點>；1 基",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "命令區",
            key: ":sheets",
            action: "列出工作表",
            desc: "清單；j/k／點列移動，點游標所在列＝Enter 切換",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "命令區",
            key: ":mark <a-z>",
            action: "記下書籤",
            desc: "在游標格設定字母書籤",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "命令區",
            key: ":delmark <a-z>",
            action: "刪除書籤",
            desc: "移除指定字母的書籤",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "命令區",
            key: ":marks",
            action: "書籤清單",
            desc: "清單；j/k／點列移動，點游標所在列＝Enter 跳轉",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "命令區",
            key: ":freeze",
            action: "凍結窗格",
            desc: "游標上方列與左方欄固定，:freeze off 取消",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "命令區",
            key: ":freeze off",
            action: "取消凍結",
            desc: "清除本表凍結",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "命令區",
            key: ":bg",
            action: "填色",
            desc: "色名／#RRGGBB／none；裸 :bg 查游標格",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "命令區",
            key: ":fg",
            action: "字色",
            desc: "色名／#RRGGBB／none；裸 :fg 查游標格",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "命令區",
            key: ":align",
            action: "水平對齊",
            desc: "left／center／right／none；裸 :align 查游標格",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "命令區",
            key: ":set vim",
            action: "Vim 開關",
            desc: "on／off；Ctrl-Alt-O 亦可切換",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "命令區",
            key: ":set mouse",
            action: "滑鼠開關",
            desc: "on／off；關閉後點擊與滾輪失效",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "命令區",
            key: ":set case",
            action: "搜尋大小寫",
            desc: "on／off；Alt+C 亦可切換",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "命令區",
            key: ":help",
            action: "按鍵一覽",
            desc: "同 ?；開覆蓋",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "命令區",
            key: "/",
            action: "搜尋",
            desc: "進入搜尋輸入",
            needs_vim: true,
        },
        KeybindingEntry {
            group: "命令區",
            key: "n",
            action: "下個命中",
            desc: "搜尋走訪",
            needs_vim: true,
        },
        KeybindingEntry {
            group: "命令區",
            key: "N",
            action: "上個命中",
            desc: "搜尋走訪",
            needs_vim: true,
        },
        KeybindingEntry {
            group: "命令區",
            key: "Alt+C",
            action: "大小寫切換",
            desc: "搜尋比對大小寫敏感開關",
            needs_vim: true,
        },
        KeybindingEntry {
            group: "命令區",
            key: "Esc",
            action: "清除命中高亮",
            desc: "查詢保留；n/N 可走訪",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "當機還原（提示時）",
            key: "r",
            action: "取回",
            desc: "提示時：暫存檔內容成為目前文件",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "當機還原（提示時）",
            key: "d",
            action: "丟棄",
            desc: "提示時：開主檔，成功才刪暫存檔",
            needs_vim: false,
        },
        KeybindingEntry {
            group: "當機還原（提示時）",
            key: "s",
            action: "另存",
            desc: "提示時：預填 <原名>.recovered.xlsx",
            needs_vim: false,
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
    fn second_keys_map_per_prefix_and_reject_ctrl_alt() {
        use PendingKey as K;
        use SecondKeyAction as S;
        let m = KeyModifiers::empty();
        assert_eq!(
            translate_second_key(K::G, KeyCode::Char('g'), m),
            Some(S::GoTop)
        );
        assert_eq!(
            translate_second_key(K::G, KeyCode::Char('t'), m),
            Some(S::NextSheet)
        );
        assert_eq!(
            translate_second_key(K::G, KeyCode::Char('T'), m),
            Some(S::PrevSheet)
        );
        assert_eq!(
            translate_second_key(K::G, KeyCode::Char('='), m),
            Some(S::AutoFit)
        );
        // `gT` 的大寫可帶 SHIFT；只擋 Ctrl/Alt。
        assert_eq!(
            translate_second_key(K::G, KeyCode::Char('T'), KeyModifiers::SHIFT),
            Some(S::PrevSheet)
        );
        // r/c 前綴六鍵。
        for (code, want) in [
            (KeyCode::Char('i'), S::InsertRowBefore),
            (KeyCode::Char('o'), S::InsertRowAfter),
            (KeyCode::Char('d'), S::DeleteRow),
        ] {
            assert_eq!(translate_second_key(K::R, code, m), Some(want));
        }
        for (code, want) in [
            (KeyCode::Char('i'), S::InsertColBefore),
            (KeyCode::Char('o'), S::InsertColAfter),
            (KeyCode::Char('d'), S::DeleteCol),
        ] {
            assert_eq!(translate_second_key(K::C, code, m), Some(want));
        }
        // 修飾鍵一律不認。
        for key in [K::G, K::R, K::C] {
            for code in [
                KeyCode::Char('g'),
                KeyCode::Char('t'),
                KeyCode::Char('T'),
                KeyCode::Char('='),
                KeyCode::Char('i'),
                KeyCode::Char('o'),
                KeyCode::Char('d'),
            ] {
                for mods in [
                    KeyModifiers::CONTROL,
                    KeyModifiers::ALT,
                    KeyModifiers::CONTROL | KeyModifiers::ALT,
                ] {
                    assert_eq!(
                        translate_second_key(key, code, mods),
                        None,
                        "{key:?} + {code:?} with {mods:?} must not map"
                    );
                }
            }
        }
        // 書籤第二鍵只認小寫 a–z。
        assert_eq!(
            translate_second_key(K::M, KeyCode::Char('a'), m),
            Some(S::SetMark('a'))
        );
        assert_eq!(
            translate_second_key(K::M, KeyCode::Char('z'), m),
            Some(S::SetMark('z'))
        );
        assert_eq!(
            translate_second_key(K::Jump, KeyCode::Char('a'), m),
            Some(S::JumpMark('a'))
        );
        for key in [K::M, K::Jump] {
            for code in [
                KeyCode::Char('A'),
                KeyCode::Char('Z'),
                KeyCode::Char('3'),
                KeyCode::Esc,
                KeyCode::Enter,
                KeyCode::Left,
            ] {
                assert_eq!(
                    translate_second_key(key, code, m),
                    None,
                    "{key:?} {code:?} must not map"
                );
            }
            assert_eq!(
                translate_second_key(key, KeyCode::Char('a'), KeyModifiers::CONTROL),
                None,
                "{key:?} with CONTROL must not map"
            );
        }
        // 錯前綴或非第二鍵不認。
        for (key, code) in [
            (K::G, KeyCode::Char('x')),
            (K::G, KeyCode::Char('G')),
            (K::R, KeyCode::Char('g')),
            (K::C, KeyCode::Esc),
            (K::C, KeyCode::Enter),
        ] {
            assert_eq!(translate_second_key(key, code, m), None, "{key:?} {code:?}");
        }
    }

    #[test]
    fn capital_w_toggles_wrap_needs_vim_on_and_no_mods() {
        // #34：大寫 `W` 為全域自動換行開關；小寫 `w` 維持詞跳。
        use NormalAction as A;
        let m = KeyModifiers::empty();
        assert_eq!(
            translate_normal(Mode::Normal, true, KeyCode::Char('W'), m),
            Some(A::ToggleWrap)
        );
        assert_eq!(
            translate_normal(Mode::Visual, true, KeyCode::Char('W'), m),
            Some(A::ToggleWrap)
        );
        assert_eq!(
            translate_normal(Mode::Normal, true, KeyCode::Char('w'), m),
            Some(A::WordNext)
        );
        assert_eq!(
            translate_normal(Mode::Normal, false, KeyCode::Char('W'), m),
            None
        );
        assert_eq!(
            translate_normal(
                Mode::Normal,
                true,
                KeyCode::Char('W'),
                KeyModifiers::CONTROL
            ),
            None
        );
    }

    #[test]
    fn capital_m_merges_in_visual_and_unmerges_in_normal() {
        // #170：`M` 依模式譯成合併（Visual）或取消合併（Normal）；需 Vim
        // 開啟、不可帶 CONTROL/ALT，count 丟棄（命令本身不吃前置數字）。
        use NormalAction as A;
        let m = KeyModifiers::empty();
        assert_eq!(
            translate_normal(Mode::Normal, true, KeyCode::Char('M'), m),
            Some(A::UnmergeAtCursor)
        );
        assert_eq!(
            translate_normal(Mode::Visual, true, KeyCode::Char('M'), m),
            Some(A::MergeSelection)
        );
        for mode in [Mode::Normal, Mode::Visual] {
            for mods in [m, KeyModifiers::CONTROL, KeyModifiers::ALT] {
                if mods == m {
                    continue;
                }
                assert_eq!(
                    translate_normal(mode, true, KeyCode::Char('M'), mods),
                    None,
                    "{mode:?} M with {mods:?} must stay unmapped"
                );
            }
            assert_eq!(
                translate_normal(mode, false, KeyCode::Char('M'), m),
                None,
                "{mode:?} M with vim off must not map"
            );
        }
        assert_eq!(
            translate_normal(Mode::Insert, true, KeyCode::Char('M'), m),
            None
        );
        for (action, label) in [
            (A::MergeSelection, "Visual M"),
            (A::UnmergeAtCursor, "Normal M"),
        ] {
            assert_eq!(action.count_use(), CountUse::Discard, "{label}");
        }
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
    fn i_a_enter_insert_in_normal_and_range_insert_in_visual() {
        use NormalAction as A;
        let m = KeyModifiers::empty();
        // Normal：i/a 仍是文首／文尾進入 Insert。
        assert_eq!(
            translate_normal(Mode::Normal, true, KeyCode::Char('i'), m),
            Some(A::EnterInsertHead)
        );
        assert_eq!(
            translate_normal(Mode::Normal, true, KeyCode::Char('a'), m),
            Some(A::EnterInsertTail)
        );
        // Visual：同一對鍵改走範圍編輯（#109，契約見 ADR-0023）。
        assert_eq!(
            translate_normal(Mode::Visual, true, KeyCode::Char('i'), m),
            Some(A::RangeInsertHead)
        );
        assert_eq!(
            translate_normal(Mode::Visual, true, KeyCode::Char('a'), m),
            Some(A::RangeInsertTail)
        );
        // 大寫 I/A 兩種模式都仍不映射（只認小寫）。
        for mode in [Mode::Normal, Mode::Visual] {
            assert_eq!(
                translate_normal(mode, true, KeyCode::Char('I'), m),
                None,
                "{mode:?} I must stay unmapped"
            );
            assert_eq!(
                translate_normal(mode, true, KeyCode::Char('A'), m),
                None,
                "{mode:?} A must stay unmapped"
            );
        }
        // vim 關閉：i/a 不觸發（Enter 另行進編輯）。
        for mode in [Mode::Normal, Mode::Visual] {
            assert_eq!(
                translate_normal(mode, false, KeyCode::Char('i'), m),
                None,
                "{mode:?} i with vim off must be None"
            );
            assert_eq!(
                translate_normal(mode, false, KeyCode::Char('a'), m),
                None,
                "{mode:?} a with vim off must be None"
            );
        }
        // 帶 CONTROL/ALT 不觸發；Insert 不觸發。
        for mode in [Mode::Normal, Mode::Visual] {
            assert_eq!(
                translate_normal(mode, true, KeyCode::Char('i'), KeyModifiers::CONTROL),
                None,
                "{mode:?} Ctrl-i must be None"
            );
            assert_eq!(
                translate_normal(
                    mode,
                    true,
                    KeyCode::Char('a'),
                    KeyModifiers::CONTROL | KeyModifiers::ALT
                ),
                None,
                "{mode:?} Ctrl-Alt-a must be None"
            );
        }
        assert_eq!(
            translate_normal(Mode::Insert, true, KeyCode::Char('i'), m),
            None
        );
        assert_eq!(
            translate_normal(Mode::Insert, true, KeyCode::Char('a'), m),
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
        assert_eq!(translate_insert(KeyCode::Up, m), Some(I::MoveUp));
        assert_eq!(translate_insert(KeyCode::Down, m), Some(I::MoveDown));
        assert_eq!(translate_insert(KeyCode::Home, m), Some(I::Home));
        assert_eq!(translate_insert(KeyCode::End, m), Some(I::End));
        assert_eq!(translate_insert(KeyCode::Backspace, m), Some(I::Backspace));
        assert_eq!(translate_insert(KeyCode::Delete, m), Some(I::Delete));
        assert_eq!(translate_insert(KeyCode::Char('x'), m), Some(I::Type('x')));
        // ADR-0010：Ctrl+J（大小寫皆可）插入格內換行；Ctrl+Alt+J 不認。
        assert_eq!(
            translate_insert(KeyCode::Char('j'), KeyModifiers::CONTROL),
            Some(I::Newline)
        );
        assert_eq!(
            translate_insert(
                KeyCode::Char('J'),
                KeyModifiers::CONTROL | KeyModifiers::SHIFT
            ),
            Some(I::Newline)
        );
        assert_eq!(
            translate_insert(
                KeyCode::Char('j'),
                KeyModifiers::CONTROL | KeyModifiers::ALT
            ),
            None
        );
        // Alt+Enter 已移除：不換行、也不確認。
        assert_eq!(translate_insert(KeyCode::Enter, KeyModifiers::ALT), None);
        assert_eq!(
            translate_insert(KeyCode::Enter, KeyModifiers::ALT | KeyModifiers::SHIFT),
            None
        );
        assert_eq!(
            translate_insert(KeyCode::Enter, KeyModifiers::ALT | KeyModifiers::CONTROL),
            None
        );
        // Shift/Ctrl+Enter 維持確認下移（Shift 在傳統終端與 Enter 同碼）。
        assert_eq!(
            translate_insert(KeyCode::Enter, KeyModifiers::SHIFT),
            Some(I::ConfirmDown)
        );
        assert_eq!(
            translate_insert(KeyCode::Enter, KeyModifiers::CONTROL),
            Some(I::ConfirmDown)
        );
        // Ctrl-C 取消（大小寫皆可），不當輸入。
        assert_eq!(
            translate_insert(KeyCode::Char('c'), KeyModifiers::CONTROL),
            Some(I::Cancel)
        );
        assert_eq!(
            translate_insert(KeyCode::Char('C'), KeyModifiers::CONTROL),
            Some(I::Cancel)
        );
        // 帶 Ctrl 的一般字不輸入；帶 Ctrl/Alt 的方向鍵/行首行尾不動。
        assert_eq!(
            translate_insert(KeyCode::Char('x'), KeyModifiers::CONTROL),
            None
        );
        assert_eq!(translate_insert(KeyCode::Up, KeyModifiers::CONTROL), None);
        assert_eq!(translate_insert(KeyCode::Down, KeyModifiers::ALT), None);
        assert_eq!(translate_insert(KeyCode::Home, KeyModifiers::ALT), None);
        assert_eq!(translate_insert(KeyCode::End, KeyModifiers::CONTROL), None);
        // Ctrl/Alt + ←→ 不移文字游標（與 Normal 無 Ctrl/Alt 規則一致）。
        assert_eq!(translate_insert(KeyCode::Left, KeyModifiers::CONTROL), None);
        assert_eq!(
            translate_insert(KeyCode::Right, KeyModifiers::CONTROL | KeyModifiers::ALT),
            None
        );
    }

    #[test]
    fn normal_visual_translation_needs_vim_on_and_no_ctrl_alt() {
        use NormalAction as A;
        let m = KeyModifiers::empty();
        for (ch, normal, visual) in [
            ('v', A::EnterVisual, A::ExitVisual),
            ('V', A::EnterVisual, A::ExitVisual),
            ('y', A::Yank, A::Yank),
            ('d', A::Cut, A::Cut),
            ('p', A::Paste, A::Paste),
            ('r', A::FirstR, A::FirstR),
            ('c', A::FirstC, A::FirstC),
            ('m', A::FirstM, A::FirstM),
            ('\'', A::FirstQuote, A::FirstQuote),
            ('`', A::FirstBacktick, A::FirstBacktick),
            ('>', A::WidenCol, A::WidenCol),
            ('<', A::NarrowCol, A::NarrowCol),
            ('+', A::TallerRow, A::TallerRow),
            ('-', A::ShorterRow, A::ShorterRow),
            ('W', A::ToggleWrap, A::ToggleWrap),
        ] {
            assert_eq!(
                translate_normal(Mode::Normal, true, KeyCode::Char(ch), m),
                Some(normal),
                "key {ch} must map"
            );
            // Visual 共用同一映射，`v`/`V` 例外譯為退出（#56）。
            assert_eq!(
                translate_normal(Mode::Visual, true, KeyCode::Char(ch), m),
                Some(visual),
                "visual key {ch} must map"
            );
            // vim 關閉一律 None（方向鍵與 Visual 裸 `q` 除外，另測）。
            assert_eq!(
                translate_normal(Mode::Normal, false, KeyCode::Char(ch), m),
                None,
                "vim off key {ch} must be None"
            );
        }
        // 模式差異（#56）：Normal `v`/`V` 進入，Visual `v`/`V` 退出；
        // Visual 下 vim 關閉時 `v`/`V` 不映射（`q` 逃生口不受影響）。
        assert_eq!(
            translate_normal(Mode::Visual, true, KeyCode::Char('V'), m),
            Some(A::ExitVisual)
        );
        assert_eq!(
            translate_normal(Mode::Visual, false, KeyCode::Char('v'), m),
            None
        );
        assert_eq!(
            translate_normal(Mode::Visual, false, KeyCode::Char('V'), m),
            None
        );
        // Visual 裸 `q` 退出選取，vim 開關無關（逃生口，先於 vim 閘門）。
        assert_eq!(
            translate_normal(Mode::Visual, true, KeyCode::Char('q'), m),
            Some(A::ExitVisual)
        );
        assert_eq!(
            translate_normal(Mode::Visual, false, KeyCode::Char('q'), m),
            Some(A::ExitVisual)
        );
        // 大小寫與修飾鍵：只認 Visual 無 Ctrl/Alt 的小寫 `q`；Normal 一律 None。
        for mode in [Mode::Normal, Mode::Visual] {
            assert_eq!(
                translate_normal(mode, true, KeyCode::Char('Q'), m),
                None,
                "{mode:?} Q must be None"
            );
            assert_eq!(
                translate_normal(mode, true, KeyCode::Char('q'), KeyModifiers::CONTROL),
                None,
                "{mode:?} Ctrl-q must be None"
            );
            assert_eq!(
                translate_normal(mode, true, KeyCode::Char('q'), KeyModifiers::ALT),
                None,
                "{mode:?} Alt-q must be None"
            );
            assert_eq!(
                translate_normal(
                    mode,
                    true,
                    KeyCode::Char('q'),
                    KeyModifiers::CONTROL | KeyModifiers::ALT
                ),
                None,
                "{mode:?} Ctrl-Alt-q must be None"
            );
        }
        assert_eq!(
            translate_normal(Mode::Normal, true, KeyCode::Char('q'), m),
            None
        );
        assert_eq!(
            translate_normal(Mode::Normal, false, KeyCode::Char('q'), m),
            None
        );
        // `i`/`a` 依模式映射：Normal 進入 Insert，Visual 進入範圍編輯（#109）。
        assert_eq!(
            translate_normal(Mode::Visual, true, KeyCode::Char('i'), m),
            Some(A::RangeInsertHead)
        );
        assert_eq!(
            translate_normal(Mode::Visual, true, KeyCode::Char('a'), m),
            Some(A::RangeInsertTail)
        );
        assert_eq!(
            translate_normal(Mode::Normal, true, KeyCode::Char('i'), m),
            Some(A::EnterInsertHead)
        );
        assert_eq!(
            translate_normal(Mode::Normal, true, KeyCode::Char('a'), m),
            Some(A::EnterInsertTail)
        );
        // 帶 Ctrl/Alt 的 `v` 不觸發；Insert 模式一律 None。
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
    fn slash_and_n_n_need_vim_on_and_no_ctrl_alt() {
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
        // #49：Enter 收緊為無 Ctrl/Alt；修飾鍵不誤送。
        assert_eq!(
            translate_commandline(KeyCode::Enter, KeyModifiers::ALT),
            None
        );
        // Ctrl+J 不是命令列換行或執行鍵。
        assert_eq!(
            translate_commandline(KeyCode::Char('j'), KeyModifiers::CONTROL),
            None
        );
        // Shift+Enter 在命令列仍等同 Enter（ADR-0010）。
        assert_eq!(
            translate_commandline(KeyCode::Enter, KeyModifiers::SHIFT),
            Some(C::Confirm)
        );
        assert_eq!(
            translate_commandline(KeyCode::Enter, KeyModifiers::CONTROL),
            None
        );
        assert_eq!(
            translate_commandline(KeyCode::Enter, KeyModifiers::ALT | KeyModifiers::CONTROL),
            None
        );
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

    #[test]
    fn alt_c_toggles_search_case_only_in_normal_and_search_input() {
        // #122：Alt+C 需 Vim 開啟；Normal 與搜尋輸入各自譯出切換動作。
        use NormalAction as A;
        let alt = KeyModifiers::ALT;
        assert_eq!(
            translate_normal(Mode::Normal, true, KeyCode::Char('c'), alt),
            Some(A::ToggleSearchCase)
        );
        assert_eq!(
            translate_normal(Mode::Normal, true, KeyCode::Char('C'), alt),
            Some(A::ToggleSearchCase)
        );
        // Visual、vim 關閉、混 Ctrl、Insert 皆不認。
        assert_eq!(
            translate_normal(Mode::Visual, true, KeyCode::Char('c'), alt),
            None
        );
        assert_eq!(
            translate_normal(Mode::Normal, false, KeyCode::Char('c'), alt),
            None
        );
        assert_eq!(
            translate_normal(
                Mode::Normal,
                true,
                KeyCode::Char('c'),
                alt | KeyModifiers::CONTROL
            ),
            None
        );
        assert_eq!(
            translate_normal(Mode::Insert, true, KeyCode::Char('c'), alt),
            None
        );
        // 命令列／搜尋輸入：Alt+C 譯出 ToggleCase（僅搜尋輸入由 app 採用）。
        use CmdlineAction as C;
        assert_eq!(
            translate_commandline(KeyCode::Char('c'), alt),
            Some(C::ToggleCase)
        );
        assert_eq!(
            translate_commandline(KeyCode::Char('C'), alt),
            Some(C::ToggleCase)
        );
        assert_eq!(
            translate_commandline(KeyCode::Char('c'), alt | KeyModifiers::CONTROL),
            None
        );
        // 裸 `c` 仍是輸入字元。
        assert_eq!(
            translate_commandline(KeyCode::Char('c'), KeyModifiers::empty()),
            Some(C::Type('c'))
        );
    }

    #[test]
    fn every_colon_command_is_documented() {
        // #198 的回歸：`:freeze` 進了派送卻沒進一覽。命令的真相源是
        // `ColonCommand`（`exec_command` 的 match 窮舉它，沒有 `_` 分支），
        // 這裡再要求每個命令出現在一覽的文字裡——key 或 desc 都算，因為
        // `:merge`／`:unmerge`／`:fill`／`:g=` 是併在按鍵列的描述裡。
        let mut directory = String::new();
        for entry in help_entries() {
            directory.push_str(entry.key);
            directory.push('\n');
            directory.push_str(entry.desc);
            directory.push('\n');
        }
        // `:w` 不得被 `:wq` 滿足、`:q` 不得被 `:q!` 滿足：needle 後面接的
        // 若是英數字或 `!`，就是另一個命令的名字。
        let mentions = |needle: &str| {
            directory.match_indices(needle).any(|(at, _)| {
                directory[at + needle.len()..]
                    .chars()
                    .next()
                    .is_none_or(|next| !next.is_ascii_alphanumeric() && next != '!')
            })
        };
        for command in ColonCommand::ALL {
            let needle = command.help_needle();
            assert!(
                mentions(needle),
                "help directory must mention {needle} ({command:?})"
            );
        }
        // 反向：一覽裡每個 `:` 條目都要有一個真的命令，抓掉改名後留下的孤兒列。
        for entry in help_entries() {
            let Some(token) = entry.key.strip_prefix(':') else {
                continue;
            };
            let verb: String = token
                .chars()
                .take_while(|ch| ch.is_ascii_alphanumeric() || *ch == '!' || *ch == '=')
                .collect();
            if verb.is_empty() {
                continue; // 純 `:`（進入命令列）不是命令。
            }
            assert!(
                ColonCommand::parse(&verb).is_some(),
                "help row {:?} names no known command",
                entry.key
            );
        }
    }

    #[test]
    fn help_directory_covers_all_variants_and_combos() {
        // #22 次切面：目錄真相源覆蓋測試。遍歷所有 Normal / Insert /
        // 命令列動作變體與組合鍵第二鍵，缺寫即失敗，防目錄與轉譯漂移。
        // 轉譯語義仍以 translate_* 為準，本測試只鎖目錄有對應條目。
        let entries = help_entries();
        let has = |key: &str| entries.iter().any(|e| e.key == key);

        // 八群全量（#199 分群名即真相源；順序由 `HELP_GROUPS` 決定）。
        for g in HELP_GROUPS {
            assert!(
                entries.iter().any(|e| e.group == g),
                "help directory must contain group {g}"
            );
        }
        assert_eq!(
            entries.len(),
            102,
            "#199 目錄共 97 條，#200 加 :bg、#201 加 :fg、#202 加清除命中高亮、\
             #206 加 :sheets、ADR-0060 加 :align"
        );
        let counts: Vec<usize> = HELP_GROUPS
            .iter()
            .map(|g| entries.iter().filter(|e| e.group == *g).count())
            .collect();
        assert_eq!(counts, vec![14, 19, 17, 7, 10, 4, 28, 3]);
        // 「一覽內」與「當機還原（提示時）」的新條目（#199）。
        for k in ["j／k", "h／l", "Ctrl-D／U", "gg／G"] {
            assert!(has(k), "help directory must contain overlay key {k}");
            assert!(
                entries
                    .iter()
                    .find(|e| e.key == k)
                    .is_some_and(|e| e.group == "一覽內" && !e.needs_vim),
                "overlay key {k} belongs to 一覽內 and is switch-independent"
            );
        }
        for k in ["r", "d", "s"] {
            assert!(
                entries
                    .iter()
                    .any(|e| e.group == "當機還原（提示時）" && e.key == k && !e.needs_vim),
                "help directory must contain recovery key {k}"
            );
        }
        // `:set vim on`／`:set vim off` 併成一列（#199）。
        assert!(has(":set vim"), "help directory must merge :set vim forms");
        assert!(!has(":set vim on") && !has(":set vim off"));
        for k in [":set mouse", ":set case", ":help"] {
            assert!(has(k), "help directory must contain command {k}");
        }
        // 組合鍵以兩鍵序列呈現（#22 驗收：gg/gt/ri/ro/rd/ci/co/cd）。
        for k in ["gg", "gt", "g=", "ri", "ro", "rd", "ci", "co", "cd"] {
            assert!(has(k), "help directory must contain combo {k}");
        }
        // 組合鍵第二鍵皆有對應條目（g/t/T/=/i/o/d）。
        for k in ["gg", "gt", "gT", "g=", "ri", "ro", "rd", "ci", "co", "cd"] {
            assert!(has(k), "help directory must cover second-key combo {k}");
        }
        // 書籤鍵與命令（#195）。
        for k in [
            "m{a-z}",
            "'{a-z}／`{a-z}",
            ":mark <a-z>",
            ":delmark <a-z>",
            ":marks",
        ] {
            assert!(has(k), "help directory must cover mark entry {k}");
        }

        // Normal 全變體：窮舉 match，新增變體即編譯失敗，強制補目錄。
        fn normal_covered(a: NormalAction, entries: &[KeybindingEntry]) -> bool {
            let has = |key: &str| entries.iter().any(|e| e.key == key);
            match a {
                NormalAction::Move(_, _) => has("hjkl") && has("方向鍵"),
                NormalAction::FirstG => has("gg") && has("gt") && has("gT") && has("g="),
                NormalAction::GoBottom => has("G"),
                NormalAction::RowStart => has("0"),
                NormalAction::RowEnd => has("$"),
                NormalAction::WordNext => has("w"),
                NormalAction::WordPrev => has("b"),
                NormalAction::HalfUp => has("Ctrl-U"),
                NormalAction::HalfDown => has("Ctrl-D"),
                NormalAction::EnterInsertHead => has("i"),
                NormalAction::EnterInsertTail => has("a"),
                NormalAction::ClearAndEdit => has("s"),
                NormalAction::RangeInsertHead => has("i"),
                NormalAction::RangeInsertTail => has("a"),
                NormalAction::EnterVisual => has("v"),
                NormalAction::ExitVisual => has("q"),
                NormalAction::Yank => has("y"),
                NormalAction::Cut => has("d"),
                NormalAction::Paste => has("p"),
                NormalAction::FillSelection => has("f"),
                NormalAction::MergeSelection | NormalAction::UnmergeAtCursor => has("M"),
                NormalAction::FirstR => has("ri") && has("ro") && has("rd"),
                NormalAction::FirstC => has("ci") && has("co") && has("cd"),
                NormalAction::FirstM => has("m{a-z}"),
                NormalAction::FirstQuote | NormalAction::FirstBacktick => has("'{a-z}／`{a-z}"),
                NormalAction::WidenCol => has(">"),
                NormalAction::NarrowCol => has("<"),
                NormalAction::TallerRow => has("+"),
                NormalAction::ShorterRow => has("-"),
                NormalAction::ToggleWrap => has("W"),
                NormalAction::EnterCommand => has(":"),
                NormalAction::EnterSearch => has("/"),
                NormalAction::SearchNext => has("n"),
                NormalAction::SearchPrev => has("N"),
                NormalAction::ToggleSearchCase => has("Alt+C"),
                NormalAction::ToggleVim => has("Ctrl-Alt-O"),
                NormalAction::Undo => has("u"),
                NormalAction::Redo => has("Ctrl-R"),
                NormalAction::RepeatLast => has("."),
            }
        }
        for a in [
            NormalAction::Move(0, 1),
            NormalAction::FirstG,
            NormalAction::GoBottom,
            NormalAction::RowStart,
            NormalAction::RowEnd,
            NormalAction::WordNext,
            NormalAction::WordPrev,
            NormalAction::HalfUp,
            NormalAction::HalfDown,
            NormalAction::EnterInsertHead,
            NormalAction::EnterInsertTail,
            NormalAction::ClearAndEdit,
            NormalAction::RangeInsertHead,
            NormalAction::RangeInsertTail,
            NormalAction::EnterVisual,
            NormalAction::ExitVisual,
            NormalAction::Yank,
            NormalAction::Cut,
            NormalAction::Paste,
            NormalAction::FillSelection,
            NormalAction::MergeSelection,
            NormalAction::UnmergeAtCursor,
            NormalAction::FirstR,
            NormalAction::FirstC,
            NormalAction::FirstM,
            NormalAction::FirstQuote,
            NormalAction::FirstBacktick,
            NormalAction::WidenCol,
            NormalAction::NarrowCol,
            NormalAction::TallerRow,
            NormalAction::ShorterRow,
            NormalAction::ToggleWrap,
            NormalAction::EnterCommand,
            NormalAction::EnterSearch,
            NormalAction::SearchNext,
            NormalAction::SearchPrev,
            NormalAction::ToggleSearchCase,
            NormalAction::ToggleVim,
            NormalAction::Undo,
            NormalAction::Redo,
            NormalAction::RepeatLast,
        ] {
            assert!(
                normal_covered(a, entries),
                "Normal {a:?} must have help directory entry"
            );
        }

        // Insert 全變體（窮舉，Type 帶字面量代表）。
        fn insert_covered(a: InsertAction, entries: &[KeybindingEntry]) -> bool {
            let has = |key: &str| entries.iter().any(|e| e.key == key);
            match a {
                InsertAction::Type(_) => has("字元"),
                InsertAction::MoveLeft => has("←"),
                InsertAction::MoveRight => has("→"),
                InsertAction::MoveUp => has("↑"),
                InsertAction::MoveDown => has("↓"),
                InsertAction::Home => has("Home"),
                InsertAction::End => has("End"),
                InsertAction::Backspace => has("Backspace"),
                InsertAction::Delete => has("Delete"),
                InsertAction::Newline => has("Ctrl-J"),
                InsertAction::ConfirmStay => has("Esc"),
                InsertAction::ConfirmDown => has("Enter"),
                InsertAction::ConfirmRight => has("Tab"),
                InsertAction::Cancel => has("Ctrl-C"),
            }
        }
        for a in [
            InsertAction::Type('x'),
            InsertAction::MoveLeft,
            InsertAction::MoveRight,
            InsertAction::MoveUp,
            InsertAction::MoveDown,
            InsertAction::Home,
            InsertAction::End,
            InsertAction::Backspace,
            InsertAction::Delete,
            InsertAction::Newline,
            InsertAction::ConfirmStay,
            InsertAction::ConfirmDown,
            InsertAction::ConfirmRight,
            InsertAction::Cancel,
        ] {
            assert!(
                insert_covered(a, entries),
                "Insert {a:?} must have help directory entry"
            );
        }

        // 命令列全變體（窮舉；Cancel 以 Esc 與 Ctrl-C 雙鍵呈現）。
        fn cmdline_covered(a: CmdlineAction, entries: &[KeybindingEntry]) -> bool {
            let has = |key: &str| entries.iter().any(|e| e.key == key);
            match a {
                CmdlineAction::Type(_) => {
                    has("字元") || entries.iter().any(|e| e.key.contains("字元"))
                }
                CmdlineAction::Backspace => has("Backspace"),
                CmdlineAction::MoveLeft => has("←"),
                CmdlineAction::MoveRight => has("→"),
                CmdlineAction::Confirm => has("Enter"),
                CmdlineAction::Cancel => has("Esc") && has("Ctrl-C"),
                CmdlineAction::ToggleCase => has("Alt+C"),
            }
        }
        for a in [
            CmdlineAction::Type('w'),
            CmdlineAction::Backspace,
            CmdlineAction::MoveLeft,
            CmdlineAction::MoveRight,
            CmdlineAction::Confirm,
            CmdlineAction::Cancel,
            CmdlineAction::ToggleCase,
        ] {
            assert!(
                cmdline_covered(a, entries),
                "Cmdline {a:?} must have help directory entry"
            );
        }

        // 每條皆標 Vim 開啟或開關無關（兩種標註皆須出現）；徽章由渲染層
        // 依 `needs_vim` 畫 `V`（#199）。
        assert!(
            entries.iter().any(|e| e.needs_vim),
            "directory must contain 需 Vim 開啟 entries"
        );
        assert!(
            entries.iter().any(|e| !e.needs_vim),
            "directory must contain 開關無關 entries"
        );
    }
}
