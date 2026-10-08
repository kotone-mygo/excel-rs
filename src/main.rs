// PROTOTYPE — throwaway. Answers: 「grid 長什麼樣子 / Vim 操作什麼感覺」.
// Scope: 唯讀 grid 渲染 + 移動 + 簡單 Insert 編輯 + toggle 示意.
// Out: 公式重算、xlsx 落盤、/ 搜尋、y/d/p 實作（僅 stub 訊息）.
use crossterm::event::{self, Event, KeyCode, KeyModifiers};
use ratatui::{
    layout::{Constraint, Direction, Layout},
    style::{Color, Modifier, Style},
    widgets::{Block, Borders, Cell, Paragraph, Row, Table, TableState},
    Terminal,
};
use std::io;

const ROWS: usize = 30;
const COLS: usize = 12;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Mode {
    Normal,
    Insert,
    Visual,
    CmdLine,
}

struct App {
    grid: Vec<Vec<String>>,
    row: usize,
    col: usize,
    top: usize,
    left: usize,
    mode: Mode,
    vim: bool,
    anchor: (usize, usize),
    edit: String,
    cmd: String,
    msg: String,
}

impl App {
    fn new() -> Self {
        let mut grid = vec![vec![String::new(); COLS]; ROWS];
        for r in 0..ROWS {
            for c in 0..COLS {
                grid[r][c] = format!("R{}C{}", r + 1, col_name(c));
            }
        }
        grid[1][1] = "Hello".into();
        grid[2][3] = "123".into();
        Self {
            grid,
            row: 0,
            col: 0,
            top: 0,
            left: 0,
            mode: Mode::Normal,
            vim: true,
            anchor: (0, 0),
            edit: String::new(),
            cmd: String::new(),
            msg: "hjkl 移動 i 編輯 v 選取 : 命令 Ctrl-Alt-O 切 Vim".into(),
        }
    }

    fn addr(&self) -> String {
        format!("{}{}", col_name(self.col), self.row + 1)
    }

    fn move_to(&mut self, r: isize, c: isize) {
        self.row = (self.row as isize + r).clamp(0, ROWS as isize - 1) as usize;
        self.col = (self.col as isize + c).clamp(0, COLS as isize - 1) as usize;
        self.keep_visible();
    }

    fn keep_visible(&mut self) {
        // 假設可見 15 列 x 6 欄；真實 viewport 由渲染算，這裡只保證游標不丟失。
        if self.row < self.top {
            self.top = self.row;
        }
        if self.row >= self.top + 15 {
            self.top = self.row - 14;
        }
        if self.col < self.left {
            self.left = self.col;
        }
        if self.col >= self.left + 6 {
            self.left = self.col - 5;
        }
    }

    fn in_visual(&self, r: usize, c: usize) -> bool {
        if self.mode != Mode::Visual {
            return false;
        }
        let (r1, r2) = (self.anchor.0.min(self.row), self.anchor.0.max(self.row));
        let (c1, c2) = (self.anchor.1.min(self.col), self.anchor.1.max(self.col));
        r >= r1 && r <= r2 && c >= c1 && c <= c2
    }

    fn exec_cmd(&mut self) -> bool {
        let c = self.cmd.trim().to_string();
        self.cmd.clear();
        self.mode = Mode::Normal;
        match c.as_str() {
            "w" => self.msg = format!("{} 已存（假存，原型不落盤）", self.addr()),
            "q" => return true,
            "wq" => {
                self.msg = "已存（假存）並離開".into();
                return true;
            }
            "set vim off" => {
                self.vim = false;
                self.msg = "Vim 關閉：方向鍵+Enter 模式".into();
            }
            "set vim on" => {
                self.vim = true;
                self.msg = "Vim 開啟".into();
            }
            "help" => self.msg = "命令：w q wq set vim on|off help".into(),
            _ => self.msg = format!("未知命令：{c}"),
        }
        false
    }

    /// returns true = quit
    fn key(&mut self, code: KeyCode, mods: KeyModifiers) -> bool {
        if code == KeyCode::Char('o')
            && mods.contains(KeyModifiers::CONTROL)
            && mods.contains(KeyModifiers::ALT)
        {
            self.vim = !self.vim;
            self.mode = Mode::Normal;
            self.msg = format!("Vim {}", if self.vim { "開啟" } else { "關閉" });
            return false;
        }
        if !self.vim {
            match code {
                KeyCode::Up => self.move_to(-1, 0),
                KeyCode::Down => self.move_to(1, 0),
                KeyCode::Left => self.move_to(0, -1),
                KeyCode::Right => self.move_to(0, 1),
                KeyCode::Enter => {
                    self.mode = Mode::Insert;
                    self.edit = self.grid[self.row][self.col].clone();
                }
                KeyCode::Esc => self.msg = "Vim 關閉中：無 modal".into(),
                _ => {}
            }
            return false;
        }
        match self.mode {
            Mode::Normal => match code {
                KeyCode::Char('h') | KeyCode::Left => self.move_to(0, -1),
                KeyCode::Char('j') | KeyCode::Down => self.move_to(1, 0),
                KeyCode::Char('k') | KeyCode::Up => self.move_to(-1, 0),
                KeyCode::Char('l') | KeyCode::Right => self.move_to(0, 1),
                KeyCode::Char('G') => {
                    self.row = ROWS - 1;
                    self.keep_visible();
                }
                KeyCode::Char('g') => {
                    self.row = 0;
                    self.top = 0;
                } // 原型簡化：單 g 即 gg
                KeyCode::Char('0') => {
                    self.col = 0;
                    self.left = 0;
                }
                KeyCode::Char('$') => {
                    self.col = COLS - 1;
                    self.keep_visible();
                }
                KeyCode::Char('i') | KeyCode::Char('a') => {
                    self.mode = Mode::Insert;
                    self.edit = self.grid[self.row][self.col].clone();
                }
                KeyCode::Char('v') => {
                    self.mode = Mode::Visual;
                    self.anchor = (self.row, self.col);
                }
                KeyCode::Char(':') => {
                    self.mode = Mode::CmdLine;
                    self.cmd.clear();
                }
                KeyCode::Char('y') | KeyCode::Char('d') | KeyCode::Char('p') => {
                    self.msg = "y/d/p 原型未實作（範圍外）".into()
                }
                KeyCode::Char('u') => self.msg = "undo 原型未實作（範圍外）".into(),
                _ => {}
            },
            Mode::Visual => match code {
                KeyCode::Char('h') | KeyCode::Left => self.move_to(0, -1),
                KeyCode::Char('j') | KeyCode::Down => self.move_to(1, 0),
                KeyCode::Char('k') | KeyCode::Up => self.move_to(-1, 0),
                KeyCode::Char('l') | KeyCode::Right => self.move_to(0, 1),
                KeyCode::Char('y') => {
                    self.mode = Mode::Normal;
                    self.msg = "已複製（假複製，內部剪貼簿範圍外）".into();
                }
                KeyCode::Char('d') => {
                    self.mode = Mode::Normal;
                    self.msg = "剪下原型未實作（範圍外）".into();
                }
                KeyCode::Esc => {
                    self.mode = Mode::Normal;
                    self.msg = "回 Normal".into();
                }
                _ => {}
            },
            Mode::Insert => match code {
                KeyCode::Esc => {
                    self.grid[self.row][self.col] = self.edit.clone();
                    self.mode = Mode::Normal;
                    self.msg = format!("{} 確認", self.addr());
                }
                KeyCode::Enter => {
                    self.grid[self.row][self.col] = self.edit.clone();
                    self.mode = Mode::Normal;
                    self.move_to(1, 0);
                }
                KeyCode::Tab => {
                    self.grid[self.row][self.col] = self.edit.clone();
                    self.mode = Mode::Normal;
                    self.move_to(0, 1);
                }
                KeyCode::Char(ch) => self.edit.push(ch),
                KeyCode::Backspace => {
                    self.edit.pop();
                }
                _ => {}
            },
            Mode::CmdLine => match code {
                KeyCode::Enter => {
                    if self.exec_cmd() {
                        return true;
                    }
                }
                KeyCode::Esc => {
                    self.mode = Mode::Normal;
                    self.cmd.clear();
                }
                KeyCode::Char(ch) => self.cmd.push(ch),
                KeyCode::Backspace => {
                    self.cmd.pop();
                }
                _ => {}
            },
        }
        false
    }
}

fn col_name(mut c: usize) -> String {
    let mut s = String::new();
    loop {
        s.insert(0, (b'A' + (c % 26) as u8) as char);
        if c < 26 {
            break;
        }
        c = c / 26 - 1;
    }
    s
}

fn main() -> io::Result<()> {
    crossterm::terminal::enable_raw_mode()?;
    let mut stdout = io::stdout();
    crossterm::execute!(stdout, crossterm::terminal::EnterAlternateScreen)?;
    let backend = ratatui::backend::CrosstermBackend::new(stdout);
    let mut term = Terminal::new(backend)?;
    let mut app = App::new();

    loop {
        term.draw(|f| {
            let area = f.area();
            let rows = Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Min(3), Constraint::Length(3)])
                .split(area);
            let end_r = (app.top + 15).min(ROWS);
            let end_c = (app.left + 6).min(COLS);
            let mut header = vec![Cell::from("")];
            for c in app.left..end_c {
                header.push(Cell::from(col_name(c)));
            }
            let mut trs: Vec<Row> = vec![Row::new(header)];
            for r in app.top..end_r {
                let mut cells = vec![Cell::from((r + 1).to_string())];
                for c in app.left..end_c {
                    let mut st = Style::default();
                    if r == app.row && c == app.col {
                        st = st.bg(Color::Blue).add_modifier(Modifier::BOLD);
                    } else if app.in_visual(r, c) {
                        st = st.bg(Color::DarkGray);
                    }
                    let text = if app.mode == Mode::Insert && r == app.row && c == app.col {
                        app.edit.clone()
                    } else {
                        app.grid[r][c].clone()
                    };
                    cells.push(Cell::from(text).style(st));
                }
                trs.push(Row::new(cells));
            }
            let widths: Vec<Constraint> =
                std::iter::once(Constraint::Length(5))
                    .chain((0..6).map(|_| Constraint::Length(12)))
                    .collect();
            let mut state = TableState::default();
            f.render_stateful_widget(
                Table::new(trs, widths)
                    .block(Block::default().borders(Borders::ALL).title("excel-rs 原型")),
                rows[0],
                &mut state,
            );
            let status = match app.mode {
                Mode::CmdLine => format!(":{}", app.cmd),
                _ => format!(
                    "[{}][vim:{}] {}  {}",
                    match app.mode {
                        Mode::Normal => "N",
                        Mode::Insert => "I",
                        Mode::Visual => "V",
                        Mode::CmdLine => ":",
                    },
                    if app.vim { "on" } else { "off" },
                    app.addr(),
                    app.msg
                ),
            };
            f.render_widget(Paragraph::new(status), rows[1]);
        })?;
        if let Event::Key(k) = event::read()? {
            if app.key(k.code, k.modifiers) {
                break;
            }
        }
    }
    crossterm::terminal::disable_raw_mode()?;
    crossterm::execute!(
        term.backend_mut(),
        crossterm::terminal::LeaveAlternateScreen
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn move_clamps_at_edges() {
        let mut a = App::new();
        a.move_to(-5, -5);
        assert_eq!((a.row, a.col), (0, 0));
        a.move_to(999, 999);
        assert_eq!((a.row, a.col), (ROWS - 1, COLS - 1));
    }

    #[test]
    fn insert_enter_confirms_and_moves_down() {
        let mut a = App::new();
        a.key(KeyCode::Char('i'), KeyModifiers::empty());
        assert_eq!(a.mode, Mode::Insert);
        for ch in ['X', 'Y'] {
            a.key(KeyCode::Char(ch), KeyModifiers::empty());
        }
        a.key(KeyCode::Enter, KeyModifiers::empty());
        assert_eq!(a.grid[0][0], "R1CA".to_string() + "XY");
        assert_eq!((a.row, a.col), (1, 0));
    }

    #[test]
    fn toggle_flips_vim() {
        let mut a = App::new();
        assert!(a.vim);
        a.key(
            KeyCode::Char('o'),
            KeyModifiers::CONTROL | KeyModifiers::ALT,
        );
        assert!(!a.vim);
    }
}
