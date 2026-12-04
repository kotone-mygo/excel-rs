//! `excel-rs` 單一 binary 入口。

mod admission;
mod app;
mod cli;
mod command;
mod commit;
mod config;
mod csv;
mod document;
mod editor;
mod encoding;
mod fill;
mod format;
mod formula;
mod input;
mod io;
mod load;
mod marks;
mod model;
mod ods;
mod overlay;
mod path;
mod prefix;
mod recovery;
mod save;
mod selection;
mod status;
mod structural;
#[cfg(test)]
mod test_support;
#[cfg(test)]
mod tests;
mod text;
mod ui;
mod vim;
mod xls;
mod xlsb;
mod xlsx;

use std::io as std_io;
use std::process::ExitCode;
use std::time::{Duration, SystemTime};

use crossterm::event::{self, Event};
use ratatui::{Terminal, backend::CrosstermBackend};

use crate::admission::Forced;
use crate::app::AppState;

/// 終端機模式生命週期（raw／替代螢幕／bracketed paste／滑鼠擷取）。
///
/// 正常路徑由 `main` 顯式呼叫 [`TerminalModes::leave`] 並回傳清理錯誤；
/// `Drop` 只是啟動失敗與 panic／unwind 的安全網，不殘留 `?2004h`／滑鼠模式
/// （#40、#38、#104）。
struct TerminalModes {
    raw: bool,
    alt: bool,
    paste: bool,
    mouse: bool,
}

impl TerminalModes {
    /// 依序進入 raw → 替代螢幕 → bracketed paste → 滑鼠擷取；中途失敗亦自動
    /// 還原已進者。
    ///
    /// 滑鼠擷取是選配：`capture_mouse` 為 `false`（config 關閉）時不送擷取
    /// 序列；終端機不支援時不中止啟動，回傳 `(modes, Some(error))` 讓呼叫端
    /// 在狀態列留一則警告、鍵盤照常可用（#104）。
    fn enter(capture_mouse: bool) -> std_io::Result<(Self, Option<std_io::Error>)> {
        let mut modes = Self {
            raw: false,
            alt: false,
            paste: false,
            mouse: false,
        };
        crossterm::terminal::enable_raw_mode()?;
        modes.raw = true;
        crossterm::execute!(std_io::stdout(), crossterm::terminal::EnterAlternateScreen)?;
        modes.alt = true;
        crossterm::execute!(std_io::stdout(), crossterm::event::EnableBracketedPaste)?;
        modes.paste = true;
        let mouse_failure = if capture_mouse {
            modes.enable_mouse().err()
        } else {
            None
        };
        Ok((modes, mouse_failure))
    }

    /// 關閉滑鼠擷取後再依既有順序（paste → raw → 替代螢幕）還原其餘模式：
    /// 滑鼠最先關，終端機原生選取才能最早交還使用者（#104）。
    ///
    /// 嘗試每一步、記住第一個錯誤，旗標一律清除後回傳該錯誤（冪等：顯式離開
    /// 後 `Drop` 不再重送）。
    fn leave(&mut self) -> std_io::Result<()> {
        let mut first_err: Option<std_io::Error> = None;
        if let Err(e) = self.disable_mouse() {
            first_err.get_or_insert(e);
        }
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

    /// 開啟滑鼠擷取（冪等；失敗時維持關閉並回傳錯誤）。
    fn enable_mouse(&mut self) -> std_io::Result<()> {
        if self.mouse {
            return Ok(());
        }
        crossterm::execute!(std_io::stdout(), crossterm::event::EnableMouseCapture)?;
        self.mouse = true;
        Ok(())
    }

    /// 關閉滑鼠擷取（冪等；嘗試後一律清旗標，`Drop` 不重送）。
    fn disable_mouse(&mut self) -> std_io::Result<()> {
        if !self.mouse {
            return Ok(());
        }
        self.mouse = false;
        crossterm::execute!(std_io::stdout(), crossterm::event::DisableMouseCapture)
    }

    /// 終端機目前是否處於滑鼠擷取（與 `AppState` 的期望值對帳用）。
    fn mouse_captured(&self) -> bool {
        self.mouse
    }
}

impl Drop for TerminalModes {
    fn drop(&mut self) {
        let _ = self.leave();
    }
}

fn main() -> ExitCode {
    let invocation = match cli::parse_args(std::env::args_os().skip(1)) {
        Ok(invocation) => invocation,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::from(2);
        }
    };
    // Help／Version 在 `run` 內直接返回，不載 config、不碰終端機。
    let startup = match cli::resolve_startup(invocation) {
        Ok(startup) => startup,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::from(1);
        }
    };
    run(startup)
}

/// 依啟動意圖建立狀態；准入計畫必須在 [`TerminalModes::enter`] 前套用完畢。
fn run(startup: cli::Startup) -> ExitCode {
    let initial = match startup {
        cli::Startup::Help => {
            print!("{}", cli::HELP);
            return ExitCode::SUCCESS;
        }
        cli::Startup::Version => {
            println!("excel-rs {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        cli::Startup::New => None,
        cli::Startup::Admitted(document) => Some(document),
    };

    let (cfg, warning) = config::load();
    let mut state = AppState::new(&cfg, warning);
    if let Err(err) = apply_initial_document(&mut state, initial) {
        eprintln!("{err}");
        return ExitCode::from(1);
    }

    match run_terminal(&mut state) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            // 沿 `anyhow::Result` 的預設輸出格式（終端機內錯誤）。
            eprintln!("Error: {err:?}");
            ExitCode::from(1)
        }
    }
}

/// 套用已准入的初始文件；讀取失敗轉成啟動訊息（不進 TUI）。
///
/// 文件的 `encoding` 是 `--encoding` 的 CSV 編碼選擇（#140）；沒有位置參數
/// 時為 `None`，行為與 `:e ++enc=` 相同。
fn apply_initial_document(
    state: &mut AppState,
    initial: Option<cli::StartupDocument>,
) -> Result<(), cli::StartupError> {
    let Some(document) = initial else {
        return Ok(());
    };
    let path = document.plan.path().to_path_buf();
    state
        .apply_admitted(document.plan, document.encoding, Forced::No)
        .map_err(|err| cli::StartupError::load_failed(&path, err))
}

/// 進入終端機模式、跑主迴圈，並在回傳前顯式還原（錯誤路徑亦同）。
fn run_terminal(state: &mut AppState) -> anyhow::Result<()> {
    let (mut modes, mouse_failure) = TerminalModes::enter(state.mouse_enabled())?;
    if let Some(err) = mouse_failure {
        // #104：擷取失敗不中止啟動，狀態列一則警告、鍵盤照常可用。
        state.warn_mouse_capture_failed(&err.to_string());
    }
    let backend = CrosstermBackend::new(std_io::stdout());
    let mut term = Terminal::new(backend)?;

    let res = run_loop(&mut term, state, &mut modes);

    // 顯式還原（順序確定、在回傳前）；`Drop` 為啟動失敗與 panic 路徑安全網。
    // 主迴圈錯誤優先於清理錯誤，但清理仍會嘗試每一步。
    let leave = modes.leave();
    res.and(leave)?;
    Ok(())
}

fn run_loop(
    term: &mut Terminal<CrosstermBackend<std_io::Stdout>>,
    state: &mut AppState,
    modes: &mut TerminalModes,
) -> std_io::Result<()> {
    // #23：一覽為全螢幕 CJK 覆蓋，捲動時增量 diff 易殘留，切換與捲動幀強制全量重繪。
    // 清除策略、`was_overlay` 更新與繪製都只在 `AppState::render_frame`（#74）。
    let mut was_overlay = false;
    loop {
        // #153：每一輪都以 `now` 呼叫一次 production tick，放在畫幀前，
        // 狀態列訊息才能在同一幀看見；它是自動暫存的唯一入口。
        state.autosave_tick(SystemTime::now());
        state.render_frame(term, &mut was_overlay)?;
        // #104：讀事件前把終端機擷取對帳到 `AppState` 的期望值，`:set mouse off`
        // 因此在下一輪就生效（最多晚一個事件）；切換失敗不中止主迴圈。
        if state.mouse_enabled() != modes.mouse_captured() {
            if state.mouse_enabled() {
                let _ = modes.enable_mouse();
            } else {
                let _ = modes.disable_mouse();
            }
        }
        // #153：阻塞讀取改成上限 1 秒的 poll；沒有事件也回到迴圈頂端 tick，
        // 連續輸入不會餓死自動暫存。其餘事件語意不變（#40、#104）。
        if !event::poll(Duration::from_secs(1))? {
            continue;
        }
        // #40：貼上為獨立事件（`Event::Paste`），整段交給 `handle_paste`；
        // 按鍵行為不變。#104：滑鼠事件同樣只轉發，語意由 `AppState` 擁有。
        match event::read()? {
            Event::Key(k) => {
                if state.handle_key(k.code, k.modifiers) {
                    break;
                }
            }
            Event::Paste(text) => state.handle_paste(&text),
            Event::Mouse(m) => state.handle_mouse(m),
            _ => {}
        }
    }
    Ok(())
}
