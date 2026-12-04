//! 輸入狀態：目前是哪個模式、每個模式攜帶的資料，以及每一次模式轉移。
//!
//! `app` 只能經方法讀寫；模式的不變式由 variant 保證——`Insert` 必有編輯器、
//! `Visual` 必有錨點、範圍編輯必在 `Insert`、命令列緩衝必在 `CmdLine`。本模組
//! 不呼叫提交接縫、不碰格游標、活頁簿、狀態訊息或覆蓋層，也不擁有 `follow`、
//! 數字前綴、搜尋查詢、剪貼簿與重複暫存器（ADR-0064）。

use crate::editor::{AnchorSide, ApplyOutcome, Editor, PaneLayout, RejectReason};
use crate::model::MergeRect;
use crate::vim::{CmdlineAction, InsertAction, Mode};

/// 範圍編輯矩形（#109、ADR-0023）：正規化選取邊界，方向屬編輯器。
///
/// 只在 `Insert` 的 `range` 期間存在；不進 undo 快照（與模式、選取 anchor
/// 同組的既有規則）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RangeBlock {
    /// 矩形最上列。
    pub(crate) top: usize,
    /// 矩形最左欄。
    pub(crate) left: usize,
    /// 矩形最下列。
    pub(crate) bottom: usize,
    /// 矩形最右欄。
    pub(crate) right: usize,
}

impl RangeBlock {
    /// 由正規化邊界建立。
    pub(crate) fn new(top: usize, left: usize, bottom: usize, right: usize) -> Self {
        Self {
            top,
            left,
            bottom,
            right,
        }
    }

    /// 矩形列數。
    pub(crate) fn rows(&self) -> usize {
        self.bottom - self.top + 1
    }

    /// 矩形欄數。
    pub(crate) fn cols(&self) -> usize {
        self.right - self.left + 1
    }
}

/// 待落格的一次編輯（確認路徑讀它，落格成功後才 `finish_edit`）。
///
/// 事實由 `app` 在提交接縫前讀走；`Input` 在成功前保持原狀，失敗時可原樣
/// 重試（ADR-0014 的兩段式確認）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PendingEdit {
    /// 單格 Insert：整段緩衝文字。
    Single {
        /// 最終文字（含錨定內容，若有的話）。
        text: String,
    },
    /// 範圍編輯：矩形、整區共用的插入段與插入側。
    Range {
        /// 目標矩形。
        block: RangeBlock,
        /// 插入段（每格共用）。
        inserted: String,
        /// 插入段落在錨定內容之前（`i`）或之後（`a`）。
        insert_before: bool,
    },
}

/// 命令列／搜尋輸入的種類（兩者共用緩衝與按鍵語義，只有進入方式與執行不同）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CmdKind {
    /// `:`。
    Command,
    /// `/`。
    Search,
}

impl CmdKind {
    /// 這個輸入種類對應的模式標籤。
    fn mode(self) -> Mode {
        match self {
            Self::Command => Mode::CommandLine,
            Self::Search => Mode::Search,
        }
    }
}

/// 目前模式與它攜帶的資料。
enum State {
    /// 一般模式，沒有輸入資料。
    Normal,
    /// 插入模式：編輯器，選擇性的範圍編輯，以及貼上工作階段。
    Insert(Insert),
    /// 可視模式：原始選取的錨點。
    Visual(Visual),
    /// 命令列／搜尋輸入。
    CmdLine(CmdLine),
}

/// Insert 的資料。
struct Insert {
    /// 編輯器（Insert 必有，所以不是 `Option`）。
    editor: Editor,
    /// 範圍編輯（多格選取進入時才有）；帶著原始錨點供取消回到 Visual。
    range: Option<RangeInsert>,
    /// 終端機貼上工作階段尚有未確認內容（`Esc` 取消用，#38）。
    paste: bool,
}

/// 範圍編輯的 Insert 資料。
struct RangeInsert {
    /// 目標矩形。
    block: RangeBlock,
    /// 進入範圍編輯前的原始選取錨點（取消時原樣交回 Visual）。
    anchor: (usize, usize),
}

/// Visual 的資料。
struct Visual {
    /// 原始選取的錨點。
    anchor: (usize, usize),
}

/// 命令列／搜尋輸入的資料。
struct CmdLine {
    /// 輸入種類。
    kind: CmdKind,
    /// 緩衝。
    buffer: Vec<char>,
    /// 文字游標（字元索引 `0..=len`）。
    cursor: usize,
    /// 進入前若在 Visual：已擴張的選取矩形（`:merge`／`:unmerge` 用，僅 `:`）。
    bounds: Option<MergeRect>,
}

/// 一次輸入工作階段：模式、該模式的資料與全部轉移的唯一擁有者。
pub(crate) struct Input {
    /// 目前狀態；`app` 只能經方法讀寫。
    state: State,
}

impl Default for Input {
    /// 空白狀態：一般模式、沒有輸入資料。
    fn default() -> Self {
        Self {
            state: State::Normal,
        }
    }
}

impl Input {
    /// 目前模式（無 payload 的標籤）。
    pub(crate) fn mode(&self) -> Mode {
        match &self.state {
            State::Normal => Mode::Normal,
            State::Insert(_) => Mode::Insert,
            State::Visual(_) => Mode::Visual,
            State::CmdLine(cmd) => cmd.kind.mode(),
        }
    }

    /// 編輯器（渲染與測試的唯讀參照；只有 Insert 有）。
    pub(crate) fn editor(&self) -> Option<&Editor> {
        match &self.state {
            State::Insert(insert) => Some(&insert.editor),
            _ => None,
        }
    }

    /// 範圍編輯矩形（只有範圍編輯的 Insert 有）。
    pub(crate) fn range(&self) -> Option<RangeBlock> {
        match &self.state {
            State::Insert(insert) => insert.range.as_ref().map(|range| range.block),
            _ => None,
        }
    }

    /// 原始選取的錨點（Visual，或範圍編輯期間保留的選取）。
    pub(crate) fn anchor(&self) -> Option<(usize, usize)> {
        match &self.state {
            State::Visual(visual) => Some(visual.anchor),
            State::Insert(insert) => insert.range.as_ref().map(|range| range.anchor),
            State::Normal | State::CmdLine(_) => None,
        }
    }

    /// 是否在 Visual（variant 即事實，不再看錨點）。
    pub(crate) fn is_visual(&self) -> bool {
        matches!(self.state, State::Visual(_))
    }

    /// 貼上工作階段尚有未確認內容。
    pub(crate) fn paste_pending(&self) -> bool {
        matches!(&self.state, State::Insert(insert) if insert.paste)
    }

    /// 命令列／搜尋緩衝（只有 `CmdLine` 有）。
    pub(crate) fn cmd_buffer(&self) -> Option<&[char]> {
        match &self.state {
            State::CmdLine(cmd) => Some(cmd.buffer.as_slice()),
            _ => None,
        }
    }

    /// 命令列／搜尋文字游標（非 `CmdLine` 回 0）。
    pub(crate) fn cmd_cursor(&self) -> usize {
        match &self.state {
            State::CmdLine(cmd) => cmd.cursor,
            _ => 0,
        }
    }

    /// 命令列／搜尋緩衝文字（非 `CmdLine` 回空字串）。
    pub(crate) fn cmd_text(&self) -> String {
        match &self.state {
            State::CmdLine(cmd) => cmd.buffer.iter().collect(),
            _ => String::new(),
        }
    }

    /// 取走進入命令列前的選取矩形（`exec_command` 開頭消費；只 `:` 有）。
    pub(crate) fn take_cmd_bounds(&mut self) -> Option<MergeRect> {
        match &mut self.state {
            State::CmdLine(cmd) => cmd.bounds.take(),
            _ => None,
        }
    }

    /// 進入單格 Insert；`text` 是目標格的可編輯文字，`at_end` 決定游標位置。
    ///
    /// `i`／`a`／`s` 共用：`s` 傳空字串。任何來源狀態都收斂成新的 Insert，
    /// 貼上旗標與範圍編輯一併清掉。
    pub(crate) fn enter_insert(&mut self, text: &str, at_end: bool) {
        self.state = State::Insert(Insert {
            editor: Editor::begin(text, at_end),
            range: None,
            paste: false,
        });
    }

    /// 以空緩衝續進 Insert（貼上分段用；不載入目標格文字，保留貼上旗標，#41）。
    pub(crate) fn enter_insert_blank(&mut self) {
        let paste = self.paste_pending();
        self.state = State::Insert(Insert {
            editor: Editor::begin("", false),
            range: None,
            paste,
        });
    }

    /// 進入範圍編輯（Visual 的 `i`／`a`）：帶錨定內容的編輯器、矩形與原始錨點。
    pub(crate) fn enter_range_insert(
        &mut self,
        block: RangeBlock,
        anchor: (usize, usize),
        text: &str,
        at_end: bool,
    ) {
        // `i`：插入段在前、錨定內容在後（After）；`a`：錨定內容在前（Before）。
        let anchor_at = if at_end {
            AnchorSide::Before
        } else {
            AnchorSide::After
        };
        let anchor_len = text.chars().count();
        self.state = State::Insert(Insert {
            editor: Editor::begin_anchored(text, anchor_at, anchor_len),
            range: Some(RangeInsert { block, anchor }),
            paste: false,
        });
    }

    /// 進入 Visual（錨點為當前格）。
    pub(crate) fn enter_visual(&mut self, anchor: (usize, usize)) {
        self.state = State::Visual(Visual { anchor });
    }

    /// 退出 Visual 回 Normal；不在 Visual 時不作用（冪等，`app::exit_visual` 可無條件呼叫）。
    pub(crate) fn leave_visual(&mut self) {
        if self.is_visual() {
            self.state = State::Normal;
        }
    }

    /// 結束任何輸入工作階段，回 Normal（undo／redo 的防禦收尾）。
    pub(crate) fn reset_to_normal(&mut self) {
        self.state = State::Normal;
    }

    /// 結構平移後把錨點映到新座標（Visual 或範圍編輯的原始選取）。
    pub(crate) fn remap_anchor(
        &mut self,
        map_row: impl Fn(usize) -> usize,
        map_col: impl Fn(usize) -> usize,
    ) {
        match &mut self.state {
            State::Visual(visual) => {
                visual.anchor = (map_row(visual.anchor.0), map_col(visual.anchor.1));
            }
            State::Insert(insert) => {
                if let Some(range) = &mut insert.range {
                    range.anchor = (map_row(range.anchor.0), map_col(range.anchor.1));
                }
            }
            State::Normal | State::CmdLine(_) => {}
        }
    }

    /// 把一個 Insert 鍵轉給編輯器（非 Insert 回 `None`）。
    pub(crate) fn apply_insert(
        &mut self,
        action: InsertAction,
        layout: PaneLayout,
    ) -> Option<ApplyOutcome> {
        match &mut self.state {
            State::Insert(insert) => Some(insert.editor.apply(action, layout)),
            _ => None,
        }
    }

    /// 把一個字元插進編輯緩衝（貼上與 `Ctrl+J` 共用；非 Insert 回 `None`）。
    pub(crate) fn insert_char(&mut self, ch: char) -> Option<Result<(), RejectReason>> {
        match &mut self.state {
            State::Insert(insert) => Some(insert.editor.insert(ch)),
            _ => None,
        }
    }

    /// 標記剛剛插入的一般字元來自終端機貼上（裸 `Esc` 取消的依據，#38）。
    pub(crate) fn note_pasted_char(&mut self) {
        if let State::Insert(insert) = &mut self.state {
            insert.paste = true;
        }
    }

    /// 清除貼上工作階段（確認開始時先清；失敗保留編輯器的既有語意）。
    pub(crate) fn clear_paste(&mut self) {
        if let State::Insert(insert) = &mut self.state {
            insert.paste = false;
        }
    }

    /// 待落格的事實；非 Insert 回 `None`。只在提交接縫前讀。
    pub(crate) fn pending_edit(&self) -> Option<PendingEdit> {
        let State::Insert(insert) = &self.state else {
            return None;
        };
        Some(match &insert.range {
            None => PendingEdit::Single {
                text: insert.editor.text(),
            },
            Some(range) => PendingEdit::Range {
                block: range.block,
                inserted: insert.editor.inserted_text(),
                insert_before: insert.editor.insert_before().unwrap_or(false),
            },
        })
    }

    /// 落格成功（或 no-op）後結束 Insert 回 Normal；非 Insert 不作用。
    pub(crate) fn finish_edit(&mut self) {
        if matches!(self.state, State::Insert(_)) {
            self.state = State::Normal;
        }
    }

    /// 取消編輯：丟棄緩衝；範圍編輯回 Visual（錨點原樣保留），其餘回 Normal。
    pub(crate) fn cancel_edit(&mut self) {
        let State::Insert(insert) = &self.state else {
            return;
        };
        self.state = match &insert.range {
            Some(range) => State::Visual(Visual {
                anchor: range.anchor,
            }),
            None => State::Normal,
        };
    }

    /// 進入命令列（`:`）；`bounds` 是進入前 Visual 的足跡（非 Visual 為 `None`）。
    pub(crate) fn enter_command(&mut self, bounds: Option<MergeRect>) {
        self.state = State::CmdLine(CmdLine {
            kind: CmdKind::Command,
            buffer: Vec::new(),
            cursor: 0,
            bounds,
        });
    }

    /// 進入搜尋輸入（`/`）；不記選取矩形。
    pub(crate) fn enter_search(&mut self) {
        self.state = State::CmdLine(CmdLine {
            kind: CmdKind::Search,
            buffer: Vec::new(),
            cursor: 0,
            bounds: None,
        });
    }

    /// 命令列類輸入列的純編輯；`Confirm`／`Cancel`／`ToggleCase` 回 `false`
    /// （它們的語意因呼叫端而異，留在 `app`）。
    pub(crate) fn apply_cmdline_edit(&mut self, action: &CmdlineAction) -> bool {
        match &mut self.state {
            State::CmdLine(cmd) => apply_text_edit(&mut cmd.buffer, &mut cmd.cursor, action),
            _ => false,
        }
    }

    /// 在命令列／搜尋文字游標處插入一個字元並推進游標（貼上用）。
    pub(crate) fn insert_cmd_char(&mut self, ch: char) {
        if let State::CmdLine(cmd) = &mut self.state {
            cmd.buffer.insert(cmd.cursor, ch);
            cmd.cursor += 1;
        }
    }

    /// 執行前收起命令列輸入回 Normal（緩衝與矩形隨 variant 丟棄）。
    pub(crate) fn finish_cmd(&mut self) {
        if matches!(self.state, State::CmdLine(_)) {
            self.state = State::Normal;
        }
    }
}

/// 命令列類輸入列共用的文字編輯：字元、Backspace、左右移動。
///
/// 當機還原的另存輸入列與命令列共用同一套按鍵語義，因此是自由函式；
/// 回傳 `false` 表示這個動作不是純編輯，效果由呼叫端決定。
pub(crate) fn apply_text_edit(
    text: &mut Vec<char>,
    cursor: &mut usize,
    action: &CmdlineAction,
) -> bool {
    match action {
        CmdlineAction::Type(ch) => {
            text.insert(*cursor, *ch);
            *cursor += 1;
        }
        CmdlineAction::Backspace => {
            if *cursor > 0 {
                *cursor -= 1;
                text.remove(*cursor);
            }
        }
        CmdlineAction::MoveLeft => {
            *cursor = cursor.saturating_sub(1);
        }
        CmdlineAction::MoveRight => {
            *cursor = (*cursor + 1).min(text.len());
        }
        CmdlineAction::Confirm | CmdlineAction::Cancel | CmdlineAction::ToggleCase => {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::{ConfirmMove, PaneLayout};

    /// 一個固定的範圍編輯矩形：列 1..=3、欄 2..=4。
    fn block() -> RangeBlock {
        RangeBlock::new(1, 2, 3, 4)
    }

    #[test]
    fn insert_owns_an_editor_and_finish_returns_to_normal() {
        let mut input = Input::default();
        assert_eq!(input.mode(), Mode::Normal);
        assert!(input.editor().is_none());

        input.enter_insert("abc", true);
        assert_eq!(input.mode(), Mode::Insert);
        assert_eq!(input.editor().unwrap().text(), "abc");

        input.finish_edit();
        assert_eq!(input.mode(), Mode::Normal);
        assert!(input.editor().is_none());
        assert_eq!(input.pending_edit(), None);
    }

    #[test]
    fn cancel_returns_to_normal_without_leaving_a_buffer() {
        let mut input = Input::default();
        input.enter_insert("abc", false);
        input.cancel_edit();
        assert_eq!(input.mode(), Mode::Normal);
        assert!(input.editor().is_none());
    }

    #[test]
    fn visual_owns_its_anchor_and_leaving_drops_it() {
        let mut input = Input::default();
        input.enter_visual((2, 3));
        assert_eq!(input.mode(), Mode::Visual);
        assert!(input.is_visual());
        assert_eq!(input.anchor(), Some((2, 3)));

        input.leave_visual();
        assert_eq!(input.mode(), Mode::Normal);
        assert!(!input.is_visual());
        assert_eq!(input.anchor(), None);
    }

    #[test]
    fn leaving_visual_from_normal_is_a_no_op() {
        let mut input = Input::default();
        input.leave_visual();
        assert_eq!(input.mode(), Mode::Normal);
    }

    #[test]
    fn range_insert_keeps_the_original_anchor_until_cancel() {
        let mut input = Input::default();
        input.enter_visual((5, 6));
        input.enter_range_insert(block(), (5, 6), "base", false);

        assert_eq!(input.mode(), Mode::Insert);
        assert_eq!(input.range(), Some(block()));
        assert_eq!(input.anchor(), Some((5, 6)));

        input.cancel_edit();
        assert_eq!(input.mode(), Mode::Visual);
        assert_eq!(input.anchor(), Some((5, 6)));
        assert_eq!(input.range(), None);
        assert!(input.editor().is_none());
    }

    #[test]
    fn finishing_a_range_edit_drops_the_selection_too() {
        let mut input = Input::default();
        input.enter_visual((5, 6));
        input.enter_range_insert(block(), (5, 6), "base", false);
        input.finish_edit();
        assert_eq!(input.mode(), Mode::Normal);
        assert_eq!(input.range(), None);
        assert_eq!(input.anchor(), None);
    }

    #[test]
    fn pending_edit_carries_the_single_text() {
        let mut input = Input::default();
        input.enter_insert("1+2", true);
        assert_eq!(
            input.pending_edit(),
            Some(PendingEdit::Single {
                text: "1+2".to_string()
            })
        );
    }

    #[test]
    fn pending_edit_carries_the_range_and_insertion_side() {
        let mut input = Input::default();
        input.enter_visual((0, 0));
        // `i`（at_end = false）：插入段在錨定內容之前，進入時還是空的。
        input.enter_range_insert(block(), (0, 0), "base", false);
        assert_eq!(input.insert_char('a'), Some(Ok(())));
        assert_eq!(input.insert_char('b'), Some(Ok(())));

        let Some(PendingEdit::Range {
            block: got,
            inserted,
            insert_before,
        }) = input.pending_edit()
        else {
            panic!("a range edit reports a range");
        };
        assert_eq!(got, block());
        assert_eq!(inserted, "ab");
        assert!(insert_before);
    }

    #[test]
    fn a_rejected_insert_keeps_the_session_intact() {
        let mut input = Input::default();
        input.enter_insert("=1", false);
        assert_eq!(
            input.insert_char('\n'),
            Some(Err(RejectReason::FormulaLineBreak))
        );
        assert_eq!(input.mode(), Mode::Insert);
        assert_eq!(input.editor().unwrap().text(), "=1");
    }

    #[test]
    fn apply_insert_only_answers_while_inserting() {
        let mut input = Input::default();
        assert_eq!(
            input.apply_insert(InsertAction::MoveLeft, PaneLayout::plain(5)),
            None
        );

        input.enter_insert("ab", true);
        assert_eq!(
            input.apply_insert(InsertAction::ConfirmStay, PaneLayout::plain(5)),
            Some(ApplyOutcome::Confirm(ConfirmMove::Stay))
        );
    }

    #[test]
    fn command_line_edits_its_buffer_and_finish_clears_it() {
        let mut input = Input::default();
        let bounds = MergeRect::new(1, 2, 3, 4);
        input.enter_command(Some(bounds));

        assert_eq!(input.mode(), Mode::CommandLine);
        assert!(input.apply_cmdline_edit(&CmdlineAction::Type('w')));
        assert_eq!(input.cmd_text(), "w");
        assert_eq!(input.cmd_cursor(), 1);
        assert_eq!(input.cmd_buffer(), Some(&['w'][..]));
        assert_eq!(input.take_cmd_bounds(), Some(bounds));
        assert_eq!(input.take_cmd_bounds(), None);

        input.finish_cmd();
        assert_eq!(input.mode(), Mode::Normal);
        assert_eq!(input.cmd_text(), "");
        assert_eq!(input.cmd_buffer(), None);
    }

    #[test]
    fn search_shares_the_buffer_but_carries_no_selection_bounds() {
        let mut input = Input::default();
        input.enter_search();
        assert_eq!(input.mode(), Mode::Search);
        assert_eq!(input.take_cmd_bounds(), None);

        input.insert_cmd_char('x');
        assert_eq!(input.cmd_text(), "x");
        input.finish_cmd();
        assert_eq!(input.mode(), Mode::Normal);
    }

    #[test]
    fn leaving_another_mode_drops_its_payload() {
        let mut input = Input::default();
        input.enter_command(None);
        input.insert_cmd_char('q');
        input.enter_insert("", false);
        assert_eq!(input.mode(), Mode::Insert);
        assert_eq!(input.cmd_text(), "");
    }

    #[test]
    fn a_document_reset_drops_every_mode_and_buffer() {
        let mut input = Input::default();
        input.enter_visual((0, 1));
        input.enter_range_insert(block(), (0, 1), "x", true);

        input = Input::default();
        assert_eq!(input.mode(), Mode::Normal);
        assert!(input.editor().is_none());
        assert_eq!(input.range(), None);
        assert_eq!(input.anchor(), None);
        assert_eq!(input.cmd_buffer(), None);
    }

    #[test]
    fn remap_anchor_moves_visual_and_range_selections() {
        let mut input = Input::default();
        input.enter_visual((1, 2));
        input.remap_anchor(|row| row + 10, |col| col + 20);
        assert_eq!(input.anchor(), Some((11, 22)));

        input.enter_range_insert(block(), (11, 22), "x", false);
        input.remap_anchor(|row| row + 1, |col| col + 1);
        assert_eq!(input.anchor(), Some((12, 23)));
    }

    #[test]
    fn paste_pending_tracks_terminal_paste_and_resets_on_manual_insert() {
        let mut input = Input::default();
        assert!(!input.paste_pending());

        input.enter_insert("", false);
        input.note_pasted_char();
        assert!(input.paste_pending());

        input.clear_paste();
        assert!(!input.paste_pending());

        input.note_pasted_char();
        input.enter_insert("", false);
        assert!(!input.paste_pending());
    }

    #[test]
    fn paste_continuation_keeps_the_pending_paste() {
        let mut input = Input::default();
        input.enter_insert("", false);
        input.note_pasted_char();
        input.enter_insert_blank();
        assert_eq!(input.mode(), Mode::Insert);
        assert!(input.paste_pending());
        assert_eq!(input.editor().unwrap().text(), "");
    }

    #[test]
    fn input_has_no_sibling_dependency() {
        let src = include_str!("input.rs");
        for sibling in ["app", "ui"] {
            for prefix in ["crate::", "super::"] {
                assert!(
                    !src.contains(&format!("{prefix}{sibling}")),
                    "input must not depend on {prefix}{sibling}"
                );
            }
            assert!(
                !src.contains(&format!("mod {sibling}")),
                "input must not declare mod {sibling}"
            );
        }
    }
}
