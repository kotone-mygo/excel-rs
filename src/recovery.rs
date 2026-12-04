//! 當機還原（ADR-0066）：待決、還原三選與另存輸入的狀態機。
//!
//! 本模組只回答「現在吃什麼鍵、下一個決定是什麼」；載檔、寫出、換文件、
//! 狀態列與 log 都是 `app` 的效果，modal 的排版是 `ui`。依賴
//! `admission`／`encoding`／`input`／`io`／`vim`；不得 import
//! `app`／`ui`／`commit`／`save`／`document`／`load`／`status`
//! （`recovery_has_no_forbidden_sibling_dependency`）。

use std::path::PathBuf;

use crossterm::event::{KeyCode, KeyModifiers};

use crate::admission::{Admitted, Forced};
use crate::encoding::EncodingChoice;
use crate::vim::{CmdlineAction, translate_commandline};

/// 當機還原待決（glossary：還原待決）：一次被攔下的開啟，等使用者決定
/// 暫存檔怎麼處理。
pub(crate) struct Pending {
    facts: Facts,
    phase: Phase,
    error: Option<String>,
}

/// 那次開啟的事實：`app` 在進場時給，模組只讀。
pub(crate) struct Facts {
    /// 准入後的開啟計畫（`r` 取回路徑、`d` 載主檔、`s` 的來源都用它）。
    pub(crate) admitted: Admitted,
    /// 那次開啟的 CSV 編碼（`d` 載主檔與 `r` 讀主檔基準都用）。
    pub(crate) encoding: EncodingChoice,
    /// 暫存檔路徑、暫存時間與主檔關係（`io::check_recovery` 的結果）。
    pub(crate) info: crate::io::RecoveryInfo,
    /// 這次換文件是否為強制（`:e!`／`:new!`）。
    pub(crate) forced: Forced,
}

/// 現在吃什麼鍵：三選，或另存輸入列。
enum Phase {
    /// 只認 r／d／s，其餘吞掉。
    Choosing,
    /// 命令列語義的路徑輸入；r／d／s 是文字。
    Saving(SaveAs),
}

/// 另存輸入列：路徑文字與字元游標。
pub(crate) struct SaveAs {
    /// 目前輸入的路徑（字元）。
    pub(crate) text: Vec<char>,
    /// 文字游標（字元索引 `0..=len`）。
    pub(crate) cursor: usize,
}

/// `app` 要執行的效果；事實仍留在 [`Pending::facts`]，模組不搬。
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Decision {
    /// 取回：暫存檔成為目前文件。
    Recover,
    /// 丟棄：載主檔（新檔則建空白簿）成功後才刪暫存檔。
    Discard,
    /// 另存到這個路徑。
    SaveAs(PathBuf),
}

/// 一次按鍵的語意結果；[`Pending::key`] 是唯一套用 phase 與錯誤行的地方。
enum Key {
    /// 吞掉，什麼都不做。
    Ignore,
    /// 交給 `app` 跑的效果。
    Decision(Decision),
    /// 開另存輸入列。
    BeginSaveAs,
    /// 收起另存輸入列，回三選。
    CancelSaveAs,
}

impl Pending {
    /// 由一次已判定要提示的開啟成立。
    pub(crate) fn new(facts: Facts) -> Self {
        Self {
            facts,
            phase: Phase::Choosing,
            error: None,
        }
    }

    /// 那次開啟的事實。
    pub(crate) fn facts(&self) -> &Facts {
        &self.facts
    }

    /// 開著的另存輸入列（`None` 表示三選）。
    pub(crate) fn save_as(&self) -> Option<&SaveAs> {
        match &self.phase {
            Phase::Saving(save_as) => Some(save_as),
            Phase::Choosing => None,
        }
    }

    /// 上一次嘗試的失敗原因（modal 的錯誤行）。
    pub(crate) fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// 效果失敗：記下原因，狀態機留在原地，下一次嘗試再清。
    pub(crate) fn fail(&mut self, reason: String) {
        self.error = Some(reason);
    }

    /// 按一個鍵；`Some` 表示 `app` 要去跑那個效果。
    pub(crate) fn key(&mut self, code: KeyCode, mods: KeyModifiers) -> Option<Decision> {
        let key = match &mut self.phase {
            Phase::Saving(save_as) => save_as_key(save_as, code, mods),
            Phase::Choosing => choosing_key(code, mods),
        };
        match key {
            Key::Ignore => None,
            Key::Decision(decision) => {
                self.clear_error();
                Some(decision)
            }
            Key::BeginSaveAs => {
                self.begin_save_as();
                None
            }
            Key::CancelSaveAs => {
                self.clear_error();
                self.phase = Phase::Choosing;
                None
            }
        }
    }

    /// 下一次嘗試先清上一次的錯誤行；純編輯不清。
    fn clear_error(&mut self) {
        self.error = None;
    }

    /// `s`：開另存輸入列，預填同目錄第一個空位（每次 `s` 重新預填）。
    fn begin_save_as(&mut self) {
        let path = crate::io::recovered_path_for(self.facts.admitted.path());
        let text: Vec<char> = path.to_string_lossy().chars().collect();
        let cursor = text.len();
        self.clear_error();
        self.phase = Phase::Saving(SaveAs { text, cursor });
    }
}

/// 三選的按鍵：只認無 Ctrl／Alt 的 r／d／s，其餘吞掉。
fn choosing_key(code: KeyCode, mods: KeyModifiers) -> Key {
    if mods.contains(KeyModifiers::CONTROL) || mods.contains(KeyModifiers::ALT) {
        return Key::Ignore;
    }
    match code {
        KeyCode::Char('r') => Key::Decision(Decision::Recover),
        KeyCode::Char('d') => Key::Decision(Decision::Discard),
        KeyCode::Char('s') => Key::BeginSaveAs,
        _ => Key::Ignore,
    }
}

/// 另存輸入列：命令列語義的編輯，Enter 確認、Esc／Ctrl-C 回三選。
fn save_as_key(save_as: &mut SaveAs, code: KeyCode, mods: KeyModifiers) -> Key {
    let Some(action) = translate_commandline(code, mods) else {
        return Key::Ignore;
    };
    if crate::input::apply_text_edit(&mut save_as.text, &mut save_as.cursor, &action) {
        return Key::Ignore;
    }
    match action {
        CmdlineAction::Confirm => {
            let text: String = save_as.text.iter().collect();
            Key::Decision(Decision::SaveAs(PathBuf::from(text.trim())))
        }
        CmdlineAction::Cancel => Key::CancelSaveAs,
        // 純編輯已由 `apply_text_edit` 消費；`Alt+C`（ToggleCase）只屬於搜尋
        // 輸入，另存列沒有大小寫選項。
        CmdlineAction::ToggleCase
        | CmdlineAction::Type(_)
        | CmdlineAction::Backspace
        | CmdlineAction::MoveLeft
        | CmdlineAction::MoveRight => Key::Ignore,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pending() -> Pending {
        Pending::new(Facts {
            admitted: Admitted::Open(PathBuf::from("/nonexistent/report.xlsx")),
            encoding: EncodingChoice::Auto,
            info: crate::io::RecoveryInfo {
                autosave: PathBuf::from("/nonexistent/.report.autosave.xlsx"),
                autosave_time: std::time::UNIX_EPOCH,
                main_state: crate::io::MainFileState::Older,
            },
            forced: Forced::No,
        })
    }

    fn key(p: &mut Pending, code: KeyCode) -> Option<Decision> {
        p.key(code, KeyModifiers::NONE)
    }

    #[test]
    fn r_and_d_answer_their_choice() {
        assert_eq!(
            key(&mut pending(), KeyCode::Char('r')),
            Some(Decision::Recover)
        );
        assert_eq!(
            key(&mut pending(), KeyCode::Char('d')),
            Some(Decision::Discard)
        );
    }

    #[test]
    fn modified_choice_keys_and_other_keys_are_swallowed() {
        let mut p = pending();
        assert_eq!(p.key(KeyCode::Char('r'), KeyModifiers::CONTROL), None);
        assert_eq!(p.key(KeyCode::Char('d'), KeyModifiers::ALT), None);
        assert_eq!(p.key(KeyCode::Char('s'), KeyModifiers::CONTROL), None);
        assert_eq!(p.key(KeyCode::Char('s'), KeyModifiers::ALT), None);
        assert!(p.save_as().is_none(), "a modified s must not open the row");
        assert_eq!(key(&mut p, KeyCode::Esc), None);
        assert_eq!(key(&mut p, KeyCode::Char('x')), None);
        assert_eq!(key(&mut p, KeyCode::Enter), None);
    }

    #[test]
    fn s_opens_the_save_as_row_with_the_prefilled_free_path() {
        let mut p = pending();
        assert_eq!(key(&mut p, KeyCode::Char('s')), None);
        let save_as = p.save_as().expect("s must open the save-as row");
        let expected: Vec<char> = "/nonexistent/report.recovered.xlsx".chars().collect();
        assert_eq!(save_as.text, expected);
        assert_eq!(save_as.cursor, expected.len());
    }

    #[test]
    fn the_save_as_row_takes_letters_and_arrows_as_text() {
        let mut p = pending();
        key(&mut p, KeyCode::Char('s'));
        let end = p.save_as().expect("saving").cursor;
        for ch in ['r', 'd', 's'] {
            assert_eq!(key(&mut p, KeyCode::Char(ch)), None);
        }
        key(&mut p, KeyCode::Left);
        let save_as = p.save_as().expect("still saving");
        assert!(save_as.text.ends_with(&['x', 'l', 's', 'x', 'r', 'd', 's']));
        assert_eq!(save_as.cursor, end + 2);
        key(&mut p, KeyCode::Right);
        assert_eq!(p.save_as().expect("still saving").cursor, end + 3);
    }

    #[test]
    fn enter_confirms_the_typed_path_after_trimming() {
        let mut p = pending();
        key(&mut p, KeyCode::Char('s'));
        for _ in 0..p.save_as().expect("saving").text.len() {
            key(&mut p, KeyCode::Backspace);
        }
        for ch in "  out/new.xlsx  ".chars() {
            key(&mut p, KeyCode::Char(ch));
        }
        assert_eq!(
            key(&mut p, KeyCode::Enter),
            Some(Decision::SaveAs(PathBuf::from("out/new.xlsx")))
        );
    }

    #[test]
    fn escape_returns_to_the_choices_and_drops_the_row() {
        let mut p = pending();
        key(&mut p, KeyCode::Char('s'));
        assert_eq!(key(&mut p, KeyCode::Esc), None);
        assert!(p.save_as().is_none(), "escape must drop the row");
        assert_eq!(key(&mut p, KeyCode::Char('r')), Some(Decision::Recover));
    }

    #[test]
    fn the_next_attempt_clears_the_previous_error() {
        let mut p = pending();
        p.fail("暫存檔讀取失敗：bad".to_string());
        assert_eq!(key(&mut p, KeyCode::Char('d')), Some(Decision::Discard));
        assert_eq!(p.error(), None, "a new choice must clear the error line");

        p.fail("開啟失敗：bad".to_string());
        key(&mut p, KeyCode::Char('s'));
        assert_eq!(p.error(), None, "opening the row is a new attempt");

        p.fail("另存失敗：bad".to_string());
        assert_eq!(
            key(&mut p, KeyCode::Enter),
            Some(Decision::SaveAs(PathBuf::from(
                "/nonexistent/report.recovered.xlsx"
            )))
        );
        assert_eq!(p.error(), None, "confirming is a new attempt");
    }

    #[test]
    fn a_plain_edit_keeps_the_error_line() {
        let mut p = pending();
        key(&mut p, KeyCode::Char('s'));
        p.fail("另存失敗：bad".to_string());
        key(&mut p, KeyCode::Char('x'));
        assert_eq!(p.error(), Some("另存失敗：bad"), "typing is not an attempt");
    }

    #[test]
    fn a_failure_keeps_the_row_the_text_and_the_choices() {
        let mut p = pending();
        key(&mut p, KeyCode::Char('s'));
        key(&mut p, KeyCode::Backspace);
        let text = p.save_as().expect("saving").text.clone();
        p.fail("另存失敗：bad".to_string());
        assert_eq!(p.save_as().expect("the row survives").text, text);
        assert_eq!(p.error(), Some("另存失敗：bad"));
        assert_eq!(key(&mut p, KeyCode::Esc), None);
        assert!(p.save_as().is_none());
        assert_eq!(p.error(), None, "Esc is a new attempt");
        assert_eq!(key(&mut p, KeyCode::Char('d')), Some(Decision::Discard));
        assert_eq!(key(&mut p, KeyCode::Char('s')), None);
        assert!(
            p.save_as().is_some(),
            "s must reopen the row after a failure"
        );
        assert_eq!(key(&mut p, KeyCode::Char('r')), None);
        assert!(p.save_as().is_some(), "r is text while the row is open");
        key(&mut p, KeyCode::Esc);
        assert_eq!(key(&mut p, KeyCode::Char('r')), Some(Decision::Recover));
    }

    #[test]
    fn recovery_has_no_forbidden_sibling_dependency() {
        let src = include_str!("recovery.rs");
        for sibling in ["app", "ui", "commit", "save", "document", "load", "status"] {
            for prefix in ["crate::", "super::"] {
                assert!(
                    !src.contains(&format!("{prefix}{sibling}")),
                    "recovery must not depend on {prefix}{sibling}"
                );
            }
            assert!(
                !src.contains(&format!("mod {sibling}")),
                "recovery must not declare mod {sibling}"
            );
        }
    }
}
