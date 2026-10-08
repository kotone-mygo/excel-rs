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
    /// 命令列（後續票）。
    CommandLine,
}

impl Mode {
    /// 狀態列短標。
    pub fn short(&self) -> &'static str {
        match self {
            Self::Normal => "N",
            Self::Insert => "I",
            Self::Visual => "V",
            Self::CommandLine => ":",
        }
    }
}

/// 將按鍵譯為移動（`None` = 非移動鍵，交後續票處理）。
///
/// - `vim_enabled == true`：`hjkl` + 方向鍵皆可移動。
/// - `vim_enabled == false`：僅方向鍵可移動（無 modal）。
pub fn translate_move(
    mode: Mode,
    vim_enabled: bool,
    code: KeyCode,
    _mods: KeyModifiers,
) -> Option<(isize, isize)> {
    if mode != Mode::Normal {
        return None;
    }
    match code {
        KeyCode::Left => Some((0, -1)),
        KeyCode::Right => Some((0, 1)),
        KeyCode::Up => Some((-1, 0)),
        KeyCode::Down => Some((1, 0)),
        KeyCode::Char('h') if vim_enabled => Some((0, -1)),
        KeyCode::Char('l') if vim_enabled => Some((0, 1)),
        KeyCode::Char('k') if vim_enabled => Some((-1, 0)),
        KeyCode::Char('j') if vim_enabled => Some((1, 0)),
        _ => None,
    }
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
}
