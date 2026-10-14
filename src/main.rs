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
use ratatui::{backend::CrosstermBackend, Terminal};

use crate::app::AppState;

fn main() -> anyhow::Result<()> {
    let (cfg, warning) = config::load();
    let mut state = AppState::new(&cfg, warning);

    crossterm::terminal::enable_raw_mode()?;
    let mut stdout = std_io::stdout();
    crossterm::execute!(stdout, crossterm::terminal::EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut term = Terminal::new(backend)?;

    let res = run_loop(&mut term, &mut state);

    crossterm::terminal::disable_raw_mode()?;
    crossterm::execute!(
        term.backend_mut(),
        crossterm::terminal::LeaveAlternateScreen
    )?;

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
        if let Event::Key(k) = event::read()?
            && state.handle_key(k.code, k.modifiers)
        {
            break;
        }
    }
    Ok(())
}
