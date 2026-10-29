//! `excel-rs` 單一 binary 入口。

mod app;
mod commit;
mod config;
mod editor;
mod formula;
mod io;
mod model;
mod structural;
mod text;
mod ui;
mod vim;

use std::io as std_io;

use crossterm::event::{self, Event};
use ratatui::{Terminal, backend::CrosstermBackend};

use crate::app::AppState;

/// 終端機模式生命週期（raw／替代螢幕／bracketed paste）。
///
/// 正常路徑由 `main` 顯式呼叫 [`TerminalModes::leave`] 並回傳清理錯誤；
/// `Drop` 只是啟動失敗與 panic／unwind 的安全網，不殘留 `?2004h`（#40、#38）。
struct TerminalModes {
    raw: bool,
    alt: bool,
    paste: bool,
}

impl TerminalModes {
    /// 依序進入 raw → 替代螢幕 → bracketed paste；中途失敗亦自動還原已進者。
    fn enter() -> std_io::Result<Self> {
        let mut modes = Self {
            raw: false,
            alt: false,
            paste: false,
        };
        crossterm::terminal::enable_raw_mode()?;
        modes.raw = true;
        crossterm::execute!(std_io::stdout(), crossterm::terminal::EnterAlternateScreen)?;
        modes.alt = true;
        crossterm::execute!(std_io::stdout(), crossterm::event::EnableBracketedPaste)?;
        modes.paste = true;
        Ok(modes)
    }

    /// 依啟用相反序還原；嘗試每一步、記住第一個錯誤，旗標一律清除後回傳
    /// 該錯誤（冪等：顯式離開後 `Drop` 不再重送）。
    fn leave(&mut self) -> std_io::Result<()> {
        let mut first_err: Option<std_io::Error> = None;
        if self.paste {
            if let Err(e) =
                crossterm::execute!(std_io::stdout(), crossterm::event::DisableBracketedPaste)
            {
                first_err.get_or_insert(e);
            }
            self.paste = false;
        }
        if self.raw {
            if let Err(e) = crossterm::terminal::disable_raw_mode() {
                first_err.get_or_insert(e);
            }
            self.raw = false;
        }
        if self.alt {
            if let Err(e) =
                crossterm::execute!(std_io::stdout(), crossterm::terminal::LeaveAlternateScreen)
            {
                first_err.get_or_insert(e);
            }
            self.alt = false;
        }
        match first_err {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }
}

impl Drop for TerminalModes {
    fn drop(&mut self) {
        let _ = self.leave();
    }
}

fn main() -> anyhow::Result<()> {
    let (cfg, warning) = config::load();
    let mut state = AppState::new(&cfg, warning);

    let mut modes = TerminalModes::enter()?;
    let backend = CrosstermBackend::new(std_io::stdout());
    let mut term = Terminal::new(backend)?;

    let res = run_loop(&mut term, &mut state);

    // 顯式還原（順序確定、在回傳前）；`Drop` 為啟動失敗與 panic 路徑安全網。
    // 主迴圈錯誤優先於清理錯誤，但清理仍會嘗試每一步。
    let leave = modes.leave();
    res.and(leave)?;
    Ok(())
}

fn run_loop(
    term: &mut Terminal<CrosstermBackend<std_io::Stdout>>,
    state: &mut AppState,
) -> std_io::Result<()> {
    // #23：一覽為全螢幕 CJK 覆蓋，捲動時增量 diff 易殘留，切換與捲動幀強制全量重繪。
    let mut was_help = false;
    loop {
        if state.help_visible || was_help {
            term.clear()?;
        }
        was_help = state.help_visible;
        term.draw(|f| state.draw_to(f))?;
        // #40：貼上為獨立事件（`Event::Paste`），整段交給 `handle_paste`；
        // 按鍵行為不變。
        match event::read()? {
            Event::Key(k) => {
                if state.handle_key(k.code, k.modifiers) {
                    break;
                }
            }
            Event::Paste(text) => state.handle_paste(&text),
            _ => {}
        }
    }
    Ok(())
}
