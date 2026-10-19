//! `excel-rs` 單一 binary 入口。

mod app;
mod config;
mod formula;
mod io;
mod model;
mod ui;
mod vim;

use std::io as std_io;

use crossterm::event::{self, Event};
use ratatui::{Terminal, backend::CrosstermBackend};

use crate::app::AppState;

/// 終端機模式生命週期（raw／替代螢幕／bracketed paste）。
///
/// `Drop` 為安全網：任何 `?` 錯誤返回或 unwind 都依啟用相反序還原，
/// 不殘留 `?2004h`（#40）。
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

    /// 依啟用相反序最佳努力還原（冪等：顯式離開後 `Drop` 不再重送）。
    fn leave(&mut self) {
        if self.paste {
            let _ = crossterm::execute!(std_io::stdout(), crossterm::event::DisableBracketedPaste);
            self.paste = false;
        }
        if self.raw {
            let _ = crossterm::terminal::disable_raw_mode();
            self.raw = false;
        }
        if self.alt {
            let _ =
                crossterm::execute!(std_io::stdout(), crossterm::terminal::LeaveAlternateScreen);
            self.alt = false;
        }
    }
}

impl Drop for TerminalModes {
    fn drop(&mut self) {
        self.leave();
    }
}

fn main() -> anyhow::Result<()> {
    let (cfg, warning) = config::load();
    let mut state = AppState::new(&cfg, warning);

    let mut modes = TerminalModes::enter()?;
    let backend = CrosstermBackend::new(std_io::stdout());
    let mut term = Terminal::new(backend)?;

    let res = run_loop(&mut term, &mut state);

    // 顯式還原（順序確定、在 `res?` 前）；`Drop` 為 panic 路徑安全網。
    modes.leave();

    res?;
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
