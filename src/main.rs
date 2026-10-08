// PROTOTYPE — throwaway. Answers: 「grid 長什麼樣子 / Vim 操作什麼感覺」.
// Scope: 唯讀 grid 渲染 + 移動 + 簡單 Insert 編輯 + toggle 示意.
// Out: 公式重算、xlsx 落盤、/ 搜尋、y/d/p 實作（僅 stub 訊息）.
// rev2: gg 兩鍵、i/a 游標差異、Insert 文字游標、vim-off Enter 修 bug、viewport 自適應。
use crossterm::event::{self, Event, KeyCode, KeyModifiers};
use ratatui::{
    layout::{Constraint, Direction, Layout},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Cell, Paragraph, Row, Table, TableState},
    Terminal,
};
use std::io;

const ROWS: usize = 30;
const COLS: usize = 12;
const CELL_W: u16 = 12;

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
    vis_rows: usize,
    vis_cols: usize,
    mode: Mode,
    vim: bool,
    anchor: (usize, usize),
    pending_g: bool,
    edit: Vec<char>,
    edit_cur: usize,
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
            vis_rows: 15,
            vis_cols: 6,
            mode: Mode::Normal,
            vim: true,
            anchor: (0, 0),
            pending_g: false,
            edit: Vec::new(),
            edit_cur: 0,
            cmd: String::new(),
            msg: "hjkl 移動 i/a 編輯 v 選取 : 命令 Ctrl-Alt-O 切 Vim".into(),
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
        let vr = self.vis_rows.max(1);
        let vc = self.vis_cols.max(1);
        if self.row < self.top {
            self.top = self.row;
        }
        if self.row >= self.top + vr {
            self.top = self.row + 1 - vr;
        }
        if self.col < self.left {
            self.left = self.col;
        }
        if self.col >= self.left + vc {
            self.left = self.col + 1 - vc;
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

    fn enter_insert(&mut self, at_end: bool) {
        self.edit = self.grid[self.row][self.col].chars().collect();
        self.edit_cur = if at_end { self.edit.len() } else { 0 };
        self.mode = Mode::Insert;
    }

    fn confirm_edit(&mut self) {
        self.grid[self.row][self.col] = self.edit.iter().collect();
    }

    /// Insert-mode 文字游標渲染：游標處反白。
    fn edit_line(&self) -> Line<'static> {
        let mut spans = Vec::new();
        let before: String = self.edit[..self.edit_cur].iter().collect();
        if !before.is_empty() {
            spans.push(Span::raw(before));
        }
        if self.edit_cur < self.edit.len() {
            spans.push(Span::styled(
                self.edit[self.edit_cur].to_string(),
                Style::default().bg(Color::White).fg(Color::Black),
            ));
            let after: String = self.edit[self.edit_cur + 1..].iter().collect();
            if !after.is_empty() {
                spans.push(Span::raw(after));
            }
        } else {
            spans.push(Span::styled(
                " ".to_string(),
                Style::default().bg(Color::White),
            ));
        }
        Line::from(spans)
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

    fn key_insert(&mut self, code: KeyCode) {
        match code {
            KeyCode::Esc => {
                self.confirm_edit();
                self.mode = Mode::Normal;
                self.msg = format!("{} 確認", self.addr());
            }
            KeyCode::Enter => {
                self.confirm_edit();
                self.mode = Mode::Normal;
                self.move_to(1, 0);
            }
            KeyCode::Tab => {
                self.confirm_edit();
                self.mode = Mode::Normal;
                self.move_to(0, 1);
            }
            KeyCode::Left => {
                self.edit_cur = self.edit_cur.saturating_sub(1);
            }
            KeyCode::Right => {
                self.edit_cur = (self.edit_cur + 1).min(self.edit.len());
            }
            KeyCode::Char(ch) => {
                self.edit.insert(self.edit_cur, ch);
                self.edit_cur += 1;
            }
            KeyCode::Backspace => {
                if self.edit_cur > 0 {
                    self.edit_cur -= 1;
                    self.edit.remove(self.edit_cur);
                }
            }
            _ => {}
        }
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
        // Insert 按鍵不分 vim 開關（修：vim-off Enter 卡死 bug）。
        if self.mode == Mode::Insert {
            self.key_insert(code);
            return false;
        }
        if !self.vim {
            match code {
                KeyCode::Up => self.move_to(-1, 0),
                KeyCode::Down => self.move_to(1, 0),
                KeyCode::Left => self.move_to(0, -1),
                KeyCode::Right => self.move_to(0, 1),
                KeyCode::Enter => self.enter_insert(true),
                KeyCode::Esc => self.msg = "Vim 關閉中：無 modal".into(),
                _ => {}
            }
            return false;
        }
        match self.mode {
            Mode::Normal => {
                if code != KeyCode::Char('g') {
                    self.pending_g = false;
                }
                match code {
                    KeyCode::Char('h') | KeyCode::Left => self.move_to(0, -1),
                    KeyCode::Char('j') | KeyCode::Down => self.move_to(1, 0),
                    KeyCode::Char('k') | KeyCode::Up => self.move_to(-1, 0),
                    KeyCode::Char('l') | KeyCode::Right => self.move_to(0, 1),
                    KeyCode::Char('G') => {
                        self.row = ROWS - 1;
                        self.keep_visible();
                    }
                    KeyCode::Char('g') => {
                        if self.pending_g {
                            self.pending_g = false;
                            self.row = 0;
                            self.top = 0;
                        } else {
                            self.pending_g = true;
                            self.msg = "g…（再按 g 到頂）".into();
                        }
                    }
                    KeyCode::Char('0') => {
                        self.col = 0;
                        self.left = 0;
                    }
                    KeyCode::Char('$') => {
                        self.col = COLS - 1;
                        self.keep_visible();
                    }
                    KeyCode::Char('i') => self.enter_insert(false),
                    KeyCode::Char('a') => self.enter_insert(true),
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
                }
            }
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
            Mode::Insert => unreachable!("insert handled above"),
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
            // viewport 自適應：扣掉邊框與表頭。
            app.vis_rows = (rows[0].height.saturating_sub(3)) as usize;
            app.vis_cols = (rows[0].width.saturating_sub(7) / (CELL_W + 1)) as usize;
            app.keep_visible();
            let end_r = (app.top + app.vis_rows.max(1)).min(ROWS);
            let end_c = (app.left + app.vis_cols.max(1)).min(COLS);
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
                    let cellw = if app.mode == Mode::Insert && r == app.row && c == app.col {
                        Cell::from(app.edit_line())
                    } else {
                        Cell::from(app.grid[r][c].clone())
                    };
                    cells.push(cellw.style(st));
                }
                trs.push(Row::new(cells));
            }
            let mut widths = vec![Constraint::Length(5)];
            widths.extend((app.left..end_c).map(|_| Constraint::Length(CELL_W)));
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
        assert_eq!(a.grid[0][0], "XYR1CA"); // i 從文首進入，XY 插在前面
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

    #[test]
    fn gg_goes_top_single_g_pends() {
        let mut a = App::new();
        a.row = 10;
        a.key(KeyCode::Char('g'), KeyModifiers::empty());
        assert_eq!(a.row, 10); // 單 g 只 pend，不跳
        assert!(a.pending_g);
        a.key(KeyCode::Char('g'), KeyModifiers::empty());
        assert_eq!(a.row, 0);
    }

    #[test]
    fn i_starts_at_head_a_at_tail() {
        let mut a = App::new(); // [0][0] = "R1CA"
        a.key(KeyCode::Char('i'), KeyModifiers::empty());
        assert_eq!(a.edit_cur, 0);
        a.key(KeyCode::Esc, KeyModifiers::empty());
        a.key(KeyCode::Char('a'), KeyModifiers::empty());
        assert_eq!(a.edit_cur, 4);
    }

    #[test]
    fn vim_off_enter_edits_and_esc_confirms() {
        let mut a = App::new();
        a.vim = false;
        a.key(KeyCode::Enter, KeyModifiers::empty());
        assert_eq!(a.mode, Mode::Insert);
        a.key(KeyCode::Char('Z'), KeyModifiers::empty());
        a.key(KeyCode::Esc, KeyModifiers::empty());
        assert_eq!(a.mode, Mode::Normal);
        assert!(a.grid[0][0].ends_with('Z'));
    }
}
