//! 活頁簿 / 工作表 / 位址 / 儲存格 / 公式 / 值 / 範圍 / 選取 / 視窗。
//!
//! 架構約束：`model` 不依賴任何兄弟 module（`formula` / `io` / `ui` /
//! `vim` / `config` / `app`）。本檔只許用 `std`。

use std::collections::HashMap;
use std::fmt;

/// Grid 上限（沿 spec）：每表至多 10,000 列 × 256 欄。
pub const MAX_ROWS: usize = 10_000;
/// Grid 上限：欄數。
pub const MAX_COLS: usize = 256;
/// 每簿至多 32 個工作表。
pub const MAX_SHEETS: usize = 32;
/// 預設欄寬（字元數）。
pub const DEFAULT_COL_WIDTH: u16 = 12;
/// 欄寬下限。
pub const MIN_COL_WIDTH: u16 = 4;
/// 欄寬無上限（#ADR-0003 溢出顯示：只留 `MIN`，上界交給視窗裁剪）。
/// 預設列高（終端列數）。
pub const DEFAULT_ROW_HEIGHT: u16 = 1;
/// 列高下限。
pub const MIN_ROW_HEIGHT: u16 = 1;
/// 列高上限。
pub const MAX_ROW_HEIGHT: u16 = 8;

/// 位址：一格在簿中的唯一位置（表、列、欄，0-based）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Address {
    /// 工作表索引（0-based）。
    pub sheet: usize,
    /// 列（0-based）。
    pub row: usize,
    /// 欄（0-based）。
    pub col: usize,
}

impl Address {
    /// 建立位址。
    pub fn new(sheet: usize, row: usize, col: usize) -> Self {
        Self { sheet, row, col }
    }

    /// `A1` 字串（不含表名），如 `B2`。
    pub fn to_a1(&self) -> String {
        format!("{}{}", col_name(self.col), self.row + 1)
    }
}

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.to_a1())
    }
}

/// 欄索引 → 欄名（0 → `A`，25 → `Z`，26 → `AA`）。
pub fn col_name(mut col: usize) -> String {
    let mut s = String::new();
    loop {
        s.insert(0, (b'A' + (col % 26) as u8) as char);
        if col < 26 {
            break;
        }
        col = col / 26 - 1;
    }
    s
}

/// 欄名 → 欄索引（`A` → 0）。失敗回 `None`。
pub fn col_index(name: &str) -> Option<usize> {
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_uppercase()) {
        return None;
    }
    let mut col: usize = 0;
    for b in name.bytes() {
        col = col.checked_mul(26)?.checked_add((b - b'A') as usize + 1)?;
    }
    col.checked_sub(1)
}

/// 儲存格錯誤值（值的一種）。
#[derive(Debug, Clone, PartialEq)]
pub enum CellError {
    /// 除零 `#DIV/0!`。
    Div0,
    /// 循環參照 `#CIRC!`。
    Circ,
    /// 未知名 `#NAME?`。
    Name,
    /// 型別錯誤 `#VALUE!`。
    Value,
    /// 無效參照 `#REF!`。
    Ref,
}

impl fmt::Display for CellError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            Self::Div0 => "#DIV/0!",
            Self::Circ => "#CIRC!",
            Self::Name => "#NAME?",
            Self::Value => "#VALUE!",
            Self::Ref => "#REF!",
        };
        write!(f, "{s}")
    }
}

/// 值：一格求值後的結果；錯誤值是值的一種。
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// 空格。
    Empty,
    /// 字串。
    Text(String),
    /// 數字。
    Number(f64),
    /// 布林。
    Bool(bool),
    /// 日期（`YYYY-MM-DD`，無時區）。
    Date(String),
    /// 錯誤值。
    Error(CellError),
}

impl Default for Value {
    fn default() -> Self {
        Self::Empty
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => write!(f, ""),
            Self::Text(s) | Self::Date(s) => write!(f, "{s}"),
            Self::Number(n) => write!(f, "{n}"),
            Self::Bool(b) => write!(f, "{}", if *b { "TRUE" } else { "FALSE" }),
            Self::Error(e) => write!(f, "{e}"),
        }
    }
}

/// 公式：以 `=` 起頭、描述如何算出值的計算式。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Formula(pub String);

impl Formula {
    /// 建立公式原文。
    pub fn new(raw: impl Into<String>) -> Self {
        Self(raw.into())
    }

    /// 原文。
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// 是否為公式（以 `=` 起頭）。
    pub fn is_formula_str(s: &str) -> bool {
        s.starts_with('=')
    }
}

impl From<String> for Formula {
    fn from(s: String) -> Self {
        Self(s)
    }
}

impl From<&str> for Formula {
    fn from(s: &str) -> Self {
        Self(s.to_string())
    }
}

impl fmt::Display for Formula {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// 儲存格：公式原文（可空）+ 快取值 + dirty 旗。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Cell {
    /// 公式原文：`None` 為空；`Some` 以 `=` 起頭者為公式。
    pub formula: Option<Formula>,
    /// 快取值。
    pub value: Value,
    /// 是否待重算。
    pub dirty: bool,
}

impl Cell {
    /// 是否為公式格。
    pub fn is_formula(&self) -> bool {
        self.formula
            .as_ref()
            .is_some_and(|s| Formula::is_formula_str(s.as_str()))
    }

    /// 由使用者輸入字串建儲存格（#13 資料型別）。
    ///
    /// - 空白（`trim` 後空）→ 空儲存格（寫入時刪除）。
    /// - `=` 起頭 → 公式格（原文存 `trim` 後字串，值空，`dirty` 待 #15 重算）。
    /// - 含 LF → 字串（#49 格內換行；不因 `trim` 分類吃掉尾端換行）。
    /// - `TRUE`/`FALSE`（大小寫無關）→ 布林。
    /// - 有限 `f64`（拒 `NaN`/`inf` 系）→ 數字。
    /// - `YYYY-MM-DD` 有效日期 → 日期（無時區）。
    /// - 其餘 → 字串（保留原文，不 `trim`）。
    pub fn from_input(s: &str) -> Self {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            return Self::default();
        }
        if Formula::is_formula_str(trimmed) {
            return Self {
                formula: Some(Formula::new(trimmed.to_string())),
                value: Value::Empty,
                dirty: true,
            };
        }
        if s.contains('\n') {
            return Self {
                formula: None,
                value: Value::Text(s.to_string()),
                dirty: false,
            };
        }
        if trimmed.eq_ignore_ascii_case("true") {
            return Self {
                formula: None,
                value: Value::Bool(true),
                dirty: false,
            };
        }
        if trimmed.eq_ignore_ascii_case("false") {
            return Self {
                formula: None,
                value: Value::Bool(false),
                dirty: false,
            };
        }
        let lower = trimmed.to_ascii_lowercase();
        if !matches!(
            lower.as_str(),
            "nan" | "inf" | "+inf" | "-inf" | "infinity" | "+infinity" | "-infinity"
        ) {
            if let Ok(n) = trimmed.parse::<f64>() {
                if n.is_finite() {
                    return Self {
                        formula: None,
                        value: Value::Number(n),
                        dirty: false,
                    };
                }
            }
        }
        if is_valid_date(trimmed) {
            return Self {
                formula: None,
                value: Value::Date(trimmed.to_string()),
                dirty: false,
            };
        }
        Self {
            formula: None,
            value: Value::Text(s.to_string()),
            dirty: false,
        }
    }

    /// 進入 Insert 時的編輯初始文字：公式格用公式原文，其餘用值的顯示形式。
    pub fn editable_text(&self) -> String {
        if let Some(f) = &self.formula {
            return f.to_string();
        }
        self.value.to_string()
    }
}

/// `YYYY-MM-DD` 有效日期（無時區，含閏年日數檢查）。
pub fn is_valid_date(s: &str) -> bool {
    if s.len() != 10 {
        return false;
    }
    let b = s.as_bytes();
    if b[4] != b'-' || b[7] != b'-' {
        return false;
    }
    for (i, c) in s.chars().enumerate() {
        if i == 4 || i == 7 {
            continue;
        }
        if !c.is_ascii_digit() {
            return false;
        }
    }
    let year: u32 = match s[0..4].parse() {
        Ok(y) => y,
        Err(_) => return false,
    };
    let month: u32 = match s[5..7].parse() {
        Ok(m) => m,
        Err(_) => return false,
    };
    let day: u32 = match s[8..10].parse() {
        Ok(d) => d,
        Err(_) => return false,
    };
    if month < 1 || month > 12 || day < 1 {
        return false;
    }
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    day <= max_day
}

/// 工作表：一張 grid（稀疏存放）。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Worksheet {
    /// 表名。
    pub name: String,
    /// 稀疏儲存格 `(row, col) -> Cell`。
    cells: HashMap<(usize, usize), Cell>,
    /// 欄寬覆寫（缺省為 [`DEFAULT_COL_WIDTH`]）。
    col_widths: HashMap<usize, u16>,
    /// 列高覆寫（缺省為 [`DEFAULT_ROW_HEIGHT`]）。
    row_heights: HashMap<usize, u16>,
}

impl Worksheet {
    /// 建立工作表。
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            cells: HashMap::new(),
            col_widths: HashMap::new(),
            row_heights: HashMap::new(),
        }
    }

    /// 讀格（空位回空儲存格）。
    pub fn get(&self, row: usize, col: usize) -> Cell {
        self.cells.get(&(row, col)).cloned().unwrap_or_default()
    }

    /// 稀疏格遍歷（供公式引擎建依賴圖；`((row, col), &Cell)`）。
    pub fn iter_cells(&self) -> impl Iterator<Item = ((usize, usize), &Cell)> {
        self.cells.iter().map(|(k, v)| (*k, v))
    }

    /// 寫格（含邊界檢查，超限回 `Err`）。
    pub fn set(&mut self, row: usize, col: usize, cell: Cell) -> Result<(), ModelError> {
        if row >= MAX_ROWS || col >= MAX_COLS {
            return Err(ModelError::OutOfBounds { row, col });
        }
        if cell == Cell::default() {
            self.cells.remove(&(row, col));
        } else {
            self.cells.insert((row, col), cell);
        }
        Ok(())
    }

    /// 欄寬（缺省 [`DEFAULT_COL_WIDTH`]）。
    pub fn col_width(&self, col: usize) -> u16 {
        self.col_widths
            .get(&col)
            .copied()
            .unwrap_or(DEFAULT_COL_WIDTH)
    }

    /// 列高（缺省 [`DEFAULT_ROW_HEIGHT`]）。
    pub fn row_height(&self, row: usize) -> u16 {
        self.row_heights
            .get(&row)
            .copied()
            .unwrap_or(DEFAULT_ROW_HEIGHT)
    }

    /// 設欄寬（下限夾取至 [`MIN_COL_WIDTH`]，無上限，超界欄回 `Err`）。
    pub fn set_col_width(&mut self, col: usize, width: u16) -> Result<(), ModelError> {
        if col >= MAX_COLS {
            return Err(ModelError::OutOfBounds { row: 0, col });
        }
        let w = width.max(MIN_COL_WIDTH);
        if w == DEFAULT_COL_WIDTH {
            self.col_widths.remove(&col);
        } else {
            self.col_widths.insert(col, w);
        }
        Ok(())
    }

    /// 設列高（含夾取，超界列回 `Err`）。
    pub fn set_row_height(&mut self, row: usize, height: u16) -> Result<(), ModelError> {
        if row >= MAX_ROWS {
            return Err(ModelError::OutOfBounds { row, col: 0 });
        }
        let h = height.clamp(MIN_ROW_HEIGHT, MAX_ROW_HEIGHT);
        if h == DEFAULT_ROW_HEIGHT {
            self.row_heights.remove(&row);
        } else {
            self.row_heights.insert(row, h);
        }
        Ok(())
    }

    /// 調欄寬（`delta` 可負，下限夾取，無上限，超界欄回 `Err`，回傳新寬）。
    pub fn adjust_col_width(&mut self, col: usize, delta: isize) -> Result<u16, ModelError> {
        if col >= MAX_COLS {
            return Err(ModelError::OutOfBounds { row: 0, col });
        }
        let cur = self.col_width(col) as isize;
        let next = (cur + delta).clamp(MIN_COL_WIDTH as isize, u16::MAX as isize) as u16;
        let _ = self.set_col_width(col, next);
        Ok(next)
    }

    /// 調列高（回傳新高）。
    pub fn adjust_row_height(&mut self, row: usize, delta: isize) -> Result<u16, ModelError> {
        if row >= MAX_ROWS {
            return Err(ModelError::OutOfBounds { row, col: 0 });
        }
        let cur = self.row_height(row) as isize;
        let next = (cur + delta).clamp(MIN_ROW_HEIGHT as isize, MAX_ROW_HEIGHT as isize) as u16;
        let _ = self.set_row_height(row, next);
        Ok(next)
    }

    /// 在 `at` 列前插入一列（`at` 上既有列下移；末列有格則拒絕防丟失）。
    pub fn insert_row(&mut self, at: usize) -> Result<(), ModelError> {
        if at >= MAX_ROWS {
            return Err(ModelError::OutOfBounds { row: at, col: 0 });
        }
        if self
            .cells
            .keys()
            .any(|(r, _)| *r == MAX_ROWS - 1 && *r >= at)
        {
            return Err(ModelError::OutOfBounds {
                row: MAX_ROWS - 1,
                col: 0,
            });
        }
        let mut moved: Vec<((usize, usize), Cell)> = Vec::new();
        for ((r, c), cell) in self.cells.iter() {
            if *r >= at {
                moved.push(((*r, *c), cell.clone()));
            }
        }
        for ((r, c), _) in moved.clone() {
            self.cells.remove(&(r, c));
        }
        for ((r, c), cell) in moved {
            // 已預檢不超界。
            self.cells.insert((r + 1, c), cell);
        }
        // 列高跟著下移（末列高度丟棄，化妝性不報錯）。
        let mut h_moved: Vec<(usize, u16)> = Vec::new();
        for (r, h) in self.row_heights.iter() {
            if *r >= at {
                h_moved.push((*r, *h));
            }
        }
        for (r, _) in &h_moved {
            self.row_heights.remove(r);
        }
        for (r, h) in h_moved {
            if r + 1 < MAX_ROWS {
                // 預設值不存，保持稀疏。
                if h != DEFAULT_ROW_HEIGHT {
                    self.row_heights.insert(r + 1, h);
                }
            }
        }
        self.adjust_formulas_for_insert_row(at);
        self.mark_all_formulas_dirty();
        Ok(())
    }

    /// 刪除 `at` 列（下方位址上移連貫；公式同表參照跟著調）。
    pub fn delete_row(&mut self, at: usize) -> Result<(), ModelError> {
        if at >= MAX_ROWS {
            return Err(ModelError::OutOfBounds { row: at, col: 0 });
        }
        let mut moved: Vec<((usize, usize), Cell)> = Vec::new();
        let mut to_remove: Vec<(usize, usize)> = Vec::new();
        for ((r, c), cell) in self.cells.iter() {
            if *r == at {
                to_remove.push((*r, *c));
            } else if *r > at {
                moved.push(((*r, *c), cell.clone()));
            }
        }
        for k in to_remove {
            self.cells.remove(&k);
        }
        for ((r, c), _) in moved.clone() {
            self.cells.remove(&(r, c));
        }
        for ((r, c), cell) in moved {
            self.cells.insert((r - 1, c), cell);
        }
        self.row_heights.remove(&at);
        let mut h_moved: Vec<(usize, u16)> = Vec::new();
        for (r, h) in self.row_heights.iter() {
            if *r > at {
                h_moved.push((*r, *h));
            }
        }
        for (r, _) in &h_moved {
            self.row_heights.remove(r);
        }
        for (r, h) in h_moved {
            if h != DEFAULT_ROW_HEIGHT {
                self.row_heights.insert(r - 1, h);
            }
        }
        self.adjust_formulas_for_delete_row(at);
        self.mark_all_formulas_dirty();
        Ok(())
    }

    /// 在 `at` 欄前插入一欄。
    pub fn insert_col(&mut self, at: usize) -> Result<(), ModelError> {
        if at >= MAX_COLS {
            return Err(ModelError::OutOfBounds { row: 0, col: at });
        }
        if self
            .cells
            .keys()
            .any(|(_, c)| *c == MAX_COLS - 1 && *c >= at)
        {
            return Err(ModelError::OutOfBounds {
                row: 0,
                col: MAX_COLS - 1,
            });
        }
        let mut moved: Vec<((usize, usize), Cell)> = Vec::new();
        for ((r, c), cell) in self.cells.iter() {
            if *c >= at {
                moved.push(((*r, *c), cell.clone()));
            }
        }
        for ((r, c), _) in moved.clone() {
            self.cells.remove(&(r, c));
        }
        for ((r, c), cell) in moved {
            self.cells.insert((r, c + 1), cell);
        }
        let mut w_moved: Vec<(usize, u16)> = Vec::new();
        for (c, w) in self.col_widths.iter() {
            if *c >= at {
                w_moved.push((*c, *w));
            }
        }
        for (c, _) in &w_moved {
            self.col_widths.remove(c);
        }
        for (c, w) in w_moved {
            if c + 1 < MAX_COLS && w != DEFAULT_COL_WIDTH {
                self.col_widths.insert(c + 1, w);
            }
        }
        self.adjust_formulas_for_insert_col(at);
        self.mark_all_formulas_dirty();
        Ok(())
    }

    /// 刪除 `at` 欄。
    pub fn delete_col(&mut self, at: usize) -> Result<(), ModelError> {
        if at >= MAX_COLS {
            return Err(ModelError::OutOfBounds { row: 0, col: at });
        }
        let mut moved: Vec<((usize, usize), Cell)> = Vec::new();
        let mut to_remove: Vec<(usize, usize)> = Vec::new();
        for ((r, c), cell) in self.cells.iter() {
            if *c == at {
                to_remove.push((*r, *c));
            } else if *c > at {
                moved.push(((*r, *c), cell.clone()));
            }
        }
        for k in to_remove {
            self.cells.remove(&k);
        }
        for ((r, c), _) in moved.clone() {
            self.cells.remove(&(r, c));
        }
        for ((r, c), cell) in moved {
            self.cells.insert((r, c - 1), cell);
        }
        self.col_widths.remove(&at);
        let mut w_moved: Vec<(usize, u16)> = Vec::new();
        for (c, w) in self.col_widths.iter() {
            if *c > at {
                w_moved.push((*c, *w));
            }
        }
        for (c, _) in &w_moved {
            self.col_widths.remove(c);
        }
        for (c, w) in w_moved {
            if w != DEFAULT_COL_WIDTH {
                self.col_widths.insert(c - 1, w);
            }
        }
        self.adjust_formulas_for_delete_col(at);
        self.mark_all_formulas_dirty();
        Ok(())
    }

    /// 複製矩形（含空位，`top..=bottom`，`left..=right`）。
    pub fn copy_range(&self, top: usize, left: usize, bottom: usize, right: usize) -> Clipboard {
        let (t, b) = (top.min(bottom), top.max(bottom));
        let (l, r) = (left.min(right), left.max(right));
        let mut cells: Vec<Vec<Cell>> = Vec::new();
        for row in t..=b {
            let mut line: Vec<Cell> = Vec::new();
            for col in l..=r {
                line.push(self.get(row, col));
            }
            cells.push(line);
        }
        Clipboard {
            src_row: t,
            src_col: l,
            rows: b - t + 1,
            cols: r - l + 1,
            cells,
        }
    }

    /// 清空矩形（剪下後來源清空用）。
    pub fn clear_range(&mut self, top: usize, left: usize, bottom: usize, right: usize) {
        let (t, b) = (top.min(bottom), top.max(bottom));
        let (l, r) = (left.min(right), left.max(right));
        for row in t..=b {
            for col in l..=r {
                let _ = self.set(row, col, Cell::default());
            }
        }
    }

    /// 貼上剪貼簿（左上對齊 `dst`；公式依 Excel 規則偏移；超界格跳過）。
    ///
    /// 回傳實際落格 `(row, col)` 供 `app` 標 dirty。
    pub fn paste_clipboard(
        &mut self,
        dst_row: usize,
        dst_col: usize,
        clip: &Clipboard,
    ) -> Result<Vec<(usize, usize)>, ModelError> {
        if dst_row >= MAX_ROWS || dst_col >= MAX_COLS {
            return Err(ModelError::OutOfBounds {
                row: dst_row,
                col: dst_col,
            });
        }
        if clip.is_empty() {
            return Ok(Vec::new());
        }
        let drow = dst_row as isize - clip.src_row as isize;
        let dcol = dst_col as isize - clip.src_col as isize;
        let mut pasted: Vec<(usize, usize)> = Vec::new();
        for r in 0..clip.rows {
            for c in 0..clip.cols {
                let tr = dst_row + r;
                let tc = dst_col + c;
                if tr >= MAX_ROWS || tc >= MAX_COLS {
                    continue;
                }
                let mut cell = clip.cells[r][c].clone();
                if let Some(f) = &cell.formula {
                    if Formula::is_formula_str(f.as_str()) {
                        let shifted = shift_formula(f.as_str(), drow, dcol);
                        cell.formula = Some(Formula::new(shifted));
                        cell.value = Value::Empty;
                        cell.dirty = true;
                    }
                }
                let _ = self.set(tr, tc, cell);
                pasted.push((tr, tc));
            }
        }
        Ok(pasted)
    }

    fn mark_all_formulas_dirty(&mut self) {
        for cell in self.cells.values_mut() {
            if cell.is_formula() {
                cell.dirty = true;
            }
        }
    }

    fn adjust_formulas_for_insert_row(&mut self, at: usize) {
        let own = self.name.clone();
        for cell in self.cells.values_mut() {
            if let Some(f) = &cell.formula {
                if Formula::is_formula_str(f.as_str()) {
                    let next = adjust_formula_for_insert_row(f.as_str(), at, &own);
                    cell.formula = Some(Formula::new(next));
                }
            }
        }
    }

    fn adjust_formulas_for_delete_row(&mut self, at: usize) {
        let own = self.name.clone();
        for cell in self.cells.values_mut() {
            if let Some(f) = &cell.formula {
                if Formula::is_formula_str(f.as_str()) {
                    let next = adjust_formula_for_delete_row(f.as_str(), at, &own);
                    cell.formula = Some(Formula::new(next));
                }
            }
        }
    }

    fn adjust_formulas_for_insert_col(&mut self, at: usize) {
        let own = self.name.clone();
        for cell in self.cells.values_mut() {
            if let Some(f) = &cell.formula {
                if Formula::is_formula_str(f.as_str()) {
                    let next = adjust_formula_for_insert_col(f.as_str(), at, &own);
                    cell.formula = Some(Formula::new(next));
                }
            }
        }
    }

    fn adjust_formulas_for_delete_col(&mut self, at: usize) {
        let own = self.name.clone();
        for cell in self.cells.values_mut() {
            if let Some(f) = &cell.formula {
                if Formula::is_formula_str(f.as_str()) {
                    let next = adjust_formula_for_delete_col(f.as_str(), at, &own);
                    cell.formula = Some(Formula::new(next));
                }
            }
        }
    }
}

/// 活頁簿：一個檔案對應的一組工作表。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Workbook {
    /// 工作表（至多 [`MAX_SHEETS`]）。
    pub sheets: Vec<Worksheet>,
}

impl Workbook {
    /// 含一張預設工作表的新活頁簿。
    pub fn new() -> Self {
        Self {
            sheets: vec![Worksheet::new("Sheet1")],
        }
    }

    /// 工作表數量。
    pub fn sheet_count(&self) -> usize {
        self.sheets.len()
    }

    /// 表名 → 索引（大小寫無關；失配回 `None`）。
    #[allow(dead_code)]
    pub fn sheet_index(&self, name: &str) -> Option<usize> {
        let lower = name.to_lowercase();
        self.sheets
            .iter()
            .position(|s| s.name.to_lowercase() == lower)
    }

    /// 新增工作表（名須合法且大小寫無關唯一；超 [`MAX_SHEETS`] 拒絕）。
    ///
    /// 回傳新表索引（尾端追加）。
    #[allow(dead_code)]
    pub fn add_sheet(&mut self, name: impl Into<String>) -> Result<usize, ModelError> {
        if self.sheets.len() >= MAX_SHEETS {
            return Err(ModelError::TooManySheets);
        }
        let name = name.into();
        validate_sheet_name(&name)?;
        if self.sheet_index(&name).is_some() {
            return Err(ModelError::BadSheetName(name));
        }
        self.sheets.push(Worksheet::new(name));
        Ok(self.sheets.len() - 1)
    }

    /// 工作表改名（Excel 規則；跨表公式前綴跟著改，全表公式標 dirty）。
    #[allow(dead_code)]
    pub fn rename_sheet(
        &mut self,
        index: usize,
        new_name: impl Into<String>,
    ) -> Result<(), ModelError> {
        if index >= self.sheets.len() {
            return Err(ModelError::OutOfBounds { row: index, col: 0 });
        }
        let new_name = new_name.into();
        validate_sheet_name(&new_name)?;
        let lower = new_name.to_lowercase();
        if self
            .sheets
            .iter()
            .enumerate()
            .any(|(i, s)| i != index && s.name.to_lowercase() == lower)
        {
            return Err(ModelError::BadSheetName(new_name));
        }
        let old = self.sheets[index].name.clone();
        if old == new_name {
            return Ok(());
        }
        // 大小寫僅差異：只換名，不改公式（求值大小寫無關），仍標 dirty。
        if old.to_lowercase() == lower {
            self.sheets[index].name = new_name;
            for ws in &mut self.sheets {
                ws.mark_all_formulas_dirty();
            }
            return Ok(());
        }
        for ws in &mut self.sheets {
            // 同模組可直存稀疏格。
            let keys: Vec<(usize, usize)> = ws.cells.keys().cloned().collect();
            for k in keys {
                if let Some(cell) = ws.cells.get(&k)
                    && let Some(f) = &cell.formula
                    && Formula::is_formula_str(f.as_str())
                {
                    let next = rename_sheet_in_formula(f.as_str(), &old, &new_name);
                    if next != *f.as_str()
                        && let Some(c) = ws.cells.get_mut(&k)
                    {
                        c.formula = Some(Formula::new(next));
                    }
                }
            }
        }
        self.sheets[index].name = new_name;
        for ws in &mut self.sheets {
            ws.mark_all_formulas_dirty();
        }
        Ok(())
    }

    /// 刪除工作表（末表不可刪；殘留公式待求值轉 `#REF!`，此處僅標 dirty）。
    #[allow(dead_code)]
    pub fn remove_sheet(&mut self, index: usize) -> Result<(), ModelError> {
        if index >= self.sheets.len() {
            return Err(ModelError::OutOfBounds { row: index, col: 0 });
        }
        if self.sheets.len() <= 1 {
            return Err(ModelError::LastSheet);
        }
        self.sheets.remove(index);
        for ws in &mut self.sheets {
            ws.mark_all_formulas_dirty();
        }
        Ok(())
    }

    /// 工作表重排（`from` 移到 `to`；公式以表名參照故不改串，僅調序）。
    #[allow(dead_code)]
    pub fn move_sheet(&mut self, from: usize, to: usize) -> Result<(), ModelError> {
        let len = self.sheets.len();
        if from >= len {
            return Err(ModelError::OutOfBounds { row: from, col: 0 });
        }
        if to >= len {
            return Err(ModelError::OutOfBounds { row: to, col: 0 });
        }
        if from == to {
            return Ok(());
        }
        let ws = self.sheets.remove(from);
        self.sheets.insert(to, ws);
        Ok(())
    }
}

/// 範圍：由對角兩格決定的矩形格集合。
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Range {
    /// 起點位址。
    pub start: Address,
    /// 終點位址。
    pub end: Address,
}

#[allow(dead_code)]
impl Range {
    /// 建立範圍（保留原始對角順序；用 [`Range::normalized`] 取正規化範圍）。
    pub fn new(a: Address, b: Address) -> Self {
        Self { start: a, end: b }
    }

    /// 正規化後 `(min_row, min_col, max_row, max_col)`。
    pub fn normalized(&self) -> (usize, usize, usize, usize) {
        (
            self.start.row.min(self.end.row),
            self.start.col.min(self.end.col),
            self.start.row.max(self.end.row),
            self.start.col.max(self.end.col),
        )
    }
}

/// 選取：使用者當前作用中的格或範圍。
///
/// 骨架先立形狀（`AppState` 目前以游標直存，後續票切換至此型別）。
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Selection {
    /// 所在工作表。
    pub sheet: usize,
    /// 游標列。
    pub row: usize,
    /// 游標欄。
    pub col: usize,
    /// Visual 錨點（`None` 為單格選取）。
    pub anchor: Option<(usize, usize)>,
}

#[allow(dead_code)]
impl Selection {
    /// 單格選取。
    pub fn cell(sheet: usize, row: usize, col: usize) -> Self {
        Self {
            sheet,
            row,
            col,
            anchor: None,
        }
    }

    /// 是否為 Visual 矩形選取。
    pub fn is_visual(&self) -> bool {
        self.anchor.is_some()
    }

    /// 當前範圍（錨點缺省為單格）。
    pub fn range(&self) -> Range {
        match self.anchor {
            Some((ar, ac)) => Range::new(
                Address::new(self.sheet, ar, ac),
                Address::new(self.sheet, self.row, self.col),
            ),
            None => Range::new(
                Address::new(self.sheet, self.row, self.col),
                Address::new(self.sheet, self.row, self.col),
            ),
        }
    }

    /// 正規化範圍。
    pub fn normalized_bounds(&self) -> (usize, usize, usize, usize) {
        self.range().normalized()
    }
}

/// 內部剪貼簿：矩形值 + 公式原文 + 來源左上（供參照偏移）。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Clipboard {
    /// 來源左上列。
    pub src_row: usize,
    /// 來源左上欄。
    pub src_col: usize,
    /// 列數。
    pub rows: usize,
    /// 欄數。
    pub cols: usize,
    /// 列主序格（含空位）。
    pub cells: Vec<Vec<Cell>>,
}

impl Clipboard {
    /// 是否為空（無內容不可貼）。
    pub fn is_empty(&self) -> bool {
        self.rows == 0 || self.cols == 0 || self.cells.is_empty()
    }
}

/// 欄字母（大小寫無關）→ 索引，失敗回 `None`。
fn col_letters_to_index(letters: &str) -> Option<usize> {
    if letters.is_empty() || !letters.bytes().all(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    let upper = letters.to_ascii_uppercase();
    col_index(&upper)
}

/// 表名是否合法（Excel 規則：非空、禁 `[]:*?/\`）。
#[allow(dead_code)]
pub fn validate_sheet_name(name: &str) -> Result<(), ModelError> {
    if name.is_empty() {
        return Err(ModelError::BadSheetName(name.to_string()));
    }
    if name
        .chars()
        .any(|c| matches!(c, '[' | ']' | ':' | '*' | '?' | '/' | '\\'))
    {
        return Err(ModelError::BadSheetName(name.to_string()));
    }
    Ok(())
}

/// 表名格式化為公式前綴（含 `!`；含空格/特殊字時加單引號，`'` 跳脫為 `''`）。
#[allow(dead_code)]
fn format_sheet_prefix(name: &str) -> String {
    let simple = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '.');
    if simple {
        format!("{name}!")
    } else {
        format!("'{}'!", name.replace('\'', "''"))
    }
}

/// 表前綴（含 `!`）是否指向 `own` 表（無前綴視為同表，由呼叫端先分流）。
fn sheet_prefix_matches(prefix_with_bang: &str, own: &str) -> bool {
    let inner = prefix_with_bang
        .strip_suffix('!')
        .unwrap_or(prefix_with_bang);
    let unquoted = if inner.len() >= 2 && inner.starts_with('\'') && inner.ends_with('\'') {
        // `'O''Brien'` → `O'Brien`（`''` 為跳脫）。
        inner[1..inner.len() - 1].replace("''", "'")
    } else {
        inner.to_string()
    };
    unquoted.to_lowercase() == own.to_lowercase()
}

/// 公式中指向 `old` 表的顯式前綴改寫為 `new` 表（大小寫無關，含引號形式）。
///
/// - 跳過 `"..."` 字串字面量（含 `""` 跳脫）。
/// - 無前綴參照不動（與公式同表，改名後仍同表）。
/// - 顯式前綴大小寫無關命中 `old` 才改寫為 [`format_sheet_prefix`] 形式；
///   欄列原文（含 `$` 與大小寫）原樣保留。
/// - 前後邊界不合（長名一部分）則不視為參照，原樣保留。
#[allow(dead_code)]
pub fn rename_sheet_in_formula(formula: &str, old: &str, new: &str) -> String {
    let new_prefix = format_sheet_prefix(new);
    let chars: Vec<char> = formula.chars().collect();
    let mut out = String::new();
    let mut i = 0usize;
    while i < chars.len() {
        let c = chars[i];
        if c == '"' {
            out.push(c);
            i += 1;
            while i < chars.len() {
                let cc = chars[i];
                out.push(cc);
                i += 1;
                if cc == '"' {
                    if i < chars.len() && chars[i] == '"' {
                        out.push('"');
                        i += 1;
                        continue;
                    }
                    break;
                }
            }
            continue;
        }
        match try_rewrite_one_sheet_prefix(&chars, i, old, &new_prefix) {
            Some((consumed, replacement)) => {
                out.push_str(&replacement);
                i += consumed;
            }
            None => {
                out.push(c);
                i += 1;
            }
        }
    }
    out
}

/// 在 `start` 處試解析單一參照並改寫表前綴；成功回 `(消耗字元數, 替換字串)`。
///
/// - 非參照（前後邊界不合、欄列缺失）回 `None`。
/// - 參照必回 `Some`：命中 `old` 則換 `new_prefix`，否則原樣保留。
#[allow(dead_code)]
fn try_rewrite_one_sheet_prefix(
    chars: &[char],
    start: usize,
    old: &str,
    new_prefix: &str,
) -> Option<(usize, String)> {
    if start > 0 {
        let p = chars[start - 1];
        if p.is_ascii_alphanumeric() || p == '_' || p == '.' || p == '$' {
            return None;
        }
    }
    let mut pos = start;
    let mut sheet: Option<String> = None;
    if pos < chars.len() && chars[pos] == '\'' {
        let mut j = pos + 1;
        let mut closed: Option<usize> = None;
        while j < chars.len() {
            if chars[j] == '\'' {
                if j + 1 < chars.len() && chars[j + 1] == '\'' {
                    j += 2;
                    continue;
                } else {
                    closed = Some(j);
                    break;
                }
            }
            j += 1;
        }
        let end_quote = closed?;
        if end_quote + 1 >= chars.len() || chars[end_quote + 1] != '!' {
            return None;
        }
        let s: String = chars[pos..=end_quote + 1].iter().collect();
        sheet = Some(s);
        pos = end_quote + 2;
    } else {
        let mut k = pos;
        while k < chars.len()
            && (chars[k].is_ascii_alphanumeric() || chars[k] == '_' || chars[k] == '.')
        {
            k += 1;
        }
        if k > pos && k < chars.len() && chars[k] == '!' {
            let s: String = chars[pos..=k].iter().collect();
            sheet = Some(s);
            pos = k + 1;
        }
    }
    let a1_start = pos;
    if pos < chars.len() && chars[pos] == '$' {
        pos += 1;
    }
    let col_start = pos;
    while pos < chars.len() && chars[pos].is_ascii_alphabetic() {
        pos += 1;
    }
    if col_start == pos {
        return None;
    }
    if pos < chars.len() && chars[pos] == '$' {
        pos += 1;
    }
    let row_start = pos;
    while pos < chars.len() && chars[pos].is_ascii_digit() {
        pos += 1;
    }
    if row_start == pos {
        return None;
    }
    if pos < chars.len() {
        let n = chars[pos];
        if n.is_ascii_alphanumeric() || n == '_' || n == '.' || n == '$' {
            return None;
        }
    }
    let col_letters: String = chars[col_start..pos.min(chars.len())].iter().collect();
    // 欄字母有效性不足則非參照（與 `try_map_one_ref` 一致放行檢查）。
    let _ = col_letters;
    let end = pos;
    let original: String = chars[start..end].iter().collect();
    match sheet {
        Some(p) if sheet_prefix_matches(&p, old) => {
            let a1_part: String = chars[a1_start..end].iter().collect();
            Some((end - start, format!("{new_prefix}{a1_part}")))
        }
        _ => Some((end - start, original)),
    }
}

/// 對公式中每個 A1 參照呼叫 `f` 並重組字串。
///
/// - 跳過 `"..."` 字串字面量（含 `""` 跳脫）。
/// - `f` 收 `(sheet_prefix（含 `!`，無則 `None`), col_abs, col, row_abs, row)`，
///   回 `Some((new_col, new_row))` 為新位址，`None` 為 `#REF!`。
/// - 前後邊界不合（長名一部分）則不視為參照，原樣保留。
fn map_formula_refs(
    formula: &str,
    f: &mut dyn FnMut(Option<String>, bool, usize, bool, usize) -> Option<(usize, usize)>,
) -> String {
    let chars: Vec<char> = formula.chars().collect();
    let mut out = String::new();
    let mut i = 0usize;
    while i < chars.len() {
        let c = chars[i];
        if c == '"' {
            out.push(c);
            i += 1;
            while i < chars.len() {
                let cc = chars[i];
                out.push(cc);
                i += 1;
                if cc == '"' {
                    if i < chars.len() && chars[i] == '"' {
                        out.push('"');
                        i += 1;
                        continue;
                    }
                    break;
                }
            }
            continue;
        }
        match try_map_one_ref(&chars, i, f) {
            Some((consumed, replacement)) => {
                out.push_str(&replacement);
                i += consumed;
            }
            None => {
                out.push(c);
                i += 1;
            }
        }
    }
    out
}

/// 在 `start` 處試解析單一參照並經 `f` 映射；成功回 `(消耗字元數, 替換字串)`。
fn try_map_one_ref(
    chars: &[char],
    start: usize,
    f: &mut dyn FnMut(Option<String>, bool, usize, bool, usize) -> Option<(usize, usize)>,
) -> Option<(usize, String)> {
    // 前邊界：長 token 內部不視為參照。
    if start > 0 {
        let p = chars[start - 1];
        if p.is_ascii_alphanumeric() || p == '_' || p == '.' || p == '$' {
            return None;
        }
    }
    let mut pos = start;
    let mut sheet: Option<String> = None;
    // 表前綴。
    if pos < chars.len() && chars[pos] == '\'' {
        //  quoted：`'...'`（`''` 跳脫）後須接 `!`。
        let mut j = pos + 1;
        let mut closed: Option<usize> = None;
        while j < chars.len() {
            if chars[j] == '\'' {
                if j + 1 < chars.len() && chars[j + 1] == '\'' {
                    j += 2;
                    continue;
                } else {
                    closed = Some(j);
                    break;
                }
            }
            j += 1;
        }
        let end_quote = closed?;
        if end_quote + 1 >= chars.len() || chars[end_quote + 1] != '!' {
            return None;
        }
        let s: String = chars[pos..=end_quote + 1].iter().collect();
        sheet = Some(s);
        pos = end_quote + 2;
    } else {
        // 非引號：向前看 `alnum/_/.` + `!`。
        let mut k = pos;
        while k < chars.len()
            && (chars[k].is_ascii_alphanumeric() || chars[k] == '_' || chars[k] == '.')
        {
            k += 1;
        }
        if k > pos && k < chars.len() && chars[k] == '!' {
            let s: String = chars[pos..=k].iter().collect();
            sheet = Some(s);
            pos = k + 1;
        }
    }
    // `$` + 欄字母 + `$` + 列數字。
    let mut col_abs = false;
    if pos < chars.len() && chars[pos] == '$' {
        col_abs = true;
        pos += 1;
    }
    let col_start = pos;
    while pos < chars.len() && chars[pos].is_ascii_alphabetic() {
        pos += 1;
    }
    if col_start == pos {
        return None;
    }
    let col_letters: String = chars[col_start..pos].iter().collect();
    let mut row_abs = false;
    if pos < chars.len() && chars[pos] == '$' {
        row_abs = true;
        pos += 1;
    }
    let row_start = pos;
    while pos < chars.len() && chars[pos].is_ascii_digit() {
        pos += 1;
    }
    if row_start == pos {
        return None;
    }
    // 後邊界：後接 `alnum/_/./$` 視為長名，不 shift。
    if pos < chars.len() {
        let n = chars[pos];
        if n.is_ascii_alphanumeric() || n == '_' || n == '.' || n == '$' {
            return None;
        }
    }
    let col = col_letters_to_index(&col_letters)?;
    let row_num: usize = chars[row_start..pos]
        .iter()
        .collect::<String>()
        .parse()
        .ok()?;
    if row_num == 0 {
        return None;
    }
    let row = row_num - 1;
    match f(sheet.clone(), col_abs, col, row_abs, row) {
        Some((nc, nr)) => {
            let mut s = String::new();
            if let Some(p) = sheet {
                s.push_str(&p);
            }
            if col_abs {
                s.push('$');
            }
            s.push_str(&col_name(nc));
            if row_abs {
                s.push('$');
            }
            s.push_str(&(nr + 1).to_string());
            Some((pos - start, s))
        }
        None => {
            let mut s = String::new();
            if let Some(p) = sheet {
                s.push_str(&p);
            }
            s.push_str("#REF!");
            Some((pos - start, s))
        }
    }
}

/// 複製貼上參照偏移（Excel 規則：相對分量跟 `delta` 走，絕對 `$` 不動）。
///
/// 超界（`<0` 或 `>=MAX`）轉 `#REF!`（保留表前綴）；字串字面量內不動。
pub fn shift_formula(formula: &str, drow: isize, dcol: isize) -> String {
    if drow == 0 && dcol == 0 {
        return formula.to_string();
    }
    map_formula_refs(formula, &mut |_sheet, col_abs, col, row_abs, row| {
        let nc = if col_abs {
            Some(col as isize)
        } else {
            Some(col as isize + dcol)
        };
        let nr = if row_abs {
            Some(row as isize)
        } else {
            Some(row as isize + drow)
        };
        let (nc, nr) = (nc?, nr?);
        if nc < 0 || nr < 0 || nc >= MAX_COLS as isize || nr >= MAX_ROWS as isize {
            return None;
        }
        Some((nc as usize, nr as usize))
    })
}

/// 列插入公式調整（同表參照無視 `$` 一律跟著移；`at` 列上參照後移）。
pub fn adjust_formula_for_insert_row(formula: &str, at: usize, own_sheet: &str) -> String {
    map_formula_refs(formula, &mut |sheet, _col_abs, col, _row_abs, row| {
        let same = match &sheet {
            None => true,
            Some(p) => sheet_prefix_matches(p, own_sheet),
        };
        if !same {
            return Some((col, row));
        }
        if row >= at {
            if row + 1 >= MAX_ROWS {
                return None;
            }
            Some((col, row + 1))
        } else {
            Some((col, row))
        }
    })
}

/// 列刪除公式調整（命中刪除列轉 `#REF!`，之後前移）。
pub fn adjust_formula_for_delete_row(formula: &str, at: usize, own_sheet: &str) -> String {
    map_formula_refs(formula, &mut |sheet, _col_abs, col, _row_abs, row| {
        let same = match &sheet {
            None => true,
            Some(p) => sheet_prefix_matches(p, own_sheet),
        };
        if !same {
            return Some((col, row));
        }
        if row == at {
            return None;
        }
        if row > at {
            Some((col, row - 1))
        } else {
            Some((col, row))
        }
    })
}

/// 欄插入公式調整。
pub fn adjust_formula_for_insert_col(formula: &str, at: usize, own_sheet: &str) -> String {
    map_formula_refs(formula, &mut |sheet, _col_abs, col, _row_abs, row| {
        let same = match &sheet {
            None => true,
            Some(p) => sheet_prefix_matches(p, own_sheet),
        };
        if !same {
            return Some((col, row));
        }
        if col >= at {
            if col + 1 >= MAX_COLS {
                return None;
            }
            Some((col + 1, row))
        } else {
            Some((col, row))
        }
    })
}

/// 欄刪除公式調整。
pub fn adjust_formula_for_delete_col(formula: &str, at: usize, own_sheet: &str) -> String {
    map_formula_refs(formula, &mut |sheet, _col_abs, col, _row_abs, row| {
        let same = match &sheet {
            None => true,
            Some(p) => sheet_prefix_matches(p, own_sheet),
        };
        if !same {
            return Some((col, row));
        }
        if col == at {
            return None;
        }
        if col > at {
            Some((col - 1, row))
        } else {
            Some((col, row))
        }
    })
}

/// 領域錯誤（邊界 `thiserror` 風格，此處手寫以避開外部依賴）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelError {
    /// 超出 grid 上限。
    OutOfBounds { row: usize, col: usize },
    /// 超出工作表上限。
    #[allow(dead_code)]
    TooManySheets,
    /// 非法表名。
    #[allow(dead_code)]
    BadSheetName(String),
    /// 不可刪除最後一個工作表。
    #[allow(dead_code)]
    LastSheet,
}

impl fmt::Display for ModelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OutOfBounds { row, col } => write!(f, "位址超出範圍：列 {row} 欄 {col}"),
            Self::TooManySheets => write!(f, "工作表超過上限 {MAX_SHEETS}"),
            Self::BadSheetName(n) => write!(f, "非法工作表名：{n}"),
            Self::LastSheet => write!(f, "不可刪除最後一個工作表"),
        }
    }
}

impl std::error::Error for ModelError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn col_names_round_trip() {
        assert_eq!(col_name(0), "A");
        assert_eq!(col_name(25), "Z");
        assert_eq!(col_name(26), "AA");
        assert_eq!(col_name(27), "AB");
        assert_eq!(col_name(255), "IV");
        for c in [0, 1, 25, 26, 51, 52, 255] {
            assert_eq!(col_index(&col_name(c)), Some(c));
        }
        assert_eq!(col_index("a"), None);
        assert_eq!(col_index(""), None);
    }

    #[test]
    fn address_displays_a1() {
        assert_eq!(Address::new(0, 0, 0).to_a1(), "A1");
        assert_eq!(Address::new(0, 1, 1).to_a1(), "B2");
    }

    #[test]
    fn set_out_of_bounds_is_rejected() {
        let mut ws = Worksheet::new("Sheet1");
        let cell = Cell {
            formula: Some("x".into()),
            value: Value::Text("x".into()),
            dirty: false,
        };
        assert!(ws.set(MAX_ROWS, 0, cell.clone()).is_err());
        assert!(ws.set(0, MAX_COLS, cell).is_err());
    }

    #[test]
    fn model_has_no_sibling_dependency() {
        let src = include_str!("model.rs");
        for sibling in ["formula", "io", "ui", "vim", "config", "app"] {
            assert!(
                !src.contains(&format!("crate::{sibling}")),
                "model.rs must not depend on sibling `{sibling}`"
            );
            assert!(
                !src.contains(&format!("super::{sibling}")),
                "model.rs must not depend on sibling `{sibling}`"
            );
            assert!(
                !src.contains(&format!("mod {sibling}")),
                "model.rs must not declare sibling `{sibling}`"
            );
        }
    }

    #[test]
    #[allow(clippy::approx_constant)]
    fn from_input_parses_four_types_and_empty() {
        // string / number / bool / date + empty，獨立字面量斷言。
        assert_eq!(
            Cell::from_input("hello"),
            Cell {
                formula: None,
                value: Value::Text("hello".to_string()),
                dirty: false,
            }
        );
        assert_eq!(
            Cell::from_input("42"),
            Cell {
                formula: None,
                value: Value::Number(42.0),
                dirty: false,
            }
        );
        assert_eq!(
            Cell::from_input("3.14"),
            Cell {
                formula: None,
                value: Value::Number(3.14),
                dirty: false,
            }
        );
        assert_eq!(
            Cell::from_input("TRUE"),
            Cell {
                formula: None,
                value: Value::Bool(true),
                dirty: false,
            }
        );
        assert_eq!(
            Cell::from_input("false"),
            Cell {
                formula: None,
                value: Value::Bool(false),
                dirty: false,
            }
        );
        assert_eq!(
            Cell::from_input("2024-01-02"),
            Cell {
                formula: None,
                value: Value::Date("2024-01-02".to_string()),
                dirty: false,
            }
        );
        assert_eq!(Cell::from_input(""), Cell::default());
        assert_eq!(Cell::from_input("   "), Cell::default());
    }

    #[test]
    fn from_input_rejects_bad_date_and_nan_inf_as_text() {
        // 無效日期與 NaN/inf 視為字串（非日期/數字）。
        assert_eq!(
            Cell::from_input("2023-02-29").value,
            Value::Text("2023-02-29".to_string())
        );
        assert_eq!(
            Cell::from_input("2024-13-01").value,
            Value::Text("2024-13-01".to_string())
        );
        assert_eq!(
            Cell::from_input("NaN").value,
            Value::Text("NaN".to_string())
        );
        assert_eq!(
            Cell::from_input("inf").value,
            Value::Text("inf".to_string())
        );
        // 公式以 = 起頭：存原文 + dirty 待重算（#15 求值）。
        let f = Cell::from_input("=1+1");
        assert_eq!(f.formula, Some(Formula::new("=1+1")));
        assert!(f.dirty);
    }

    #[test]
    fn from_input_keeps_in_cell_line_breaks_as_text() {
        // #49：含 LF 一律文字，尾端換行不被 trim 分類吃掉。
        for s in ["a\nb", "42\n", "TRUE\n", "2024-01-02\n", "\n42"] {
            assert_eq!(
                Cell::from_input(s),
                Cell {
                    formula: None,
                    value: Value::Text(s.to_string()),
                    dirty: false,
                },
                "{s:?} must stay Text with LF"
            );
        }
        // 只有換行/空白仍是空儲存格（trim 後空）。
        assert_eq!(Cell::from_input("\n"), Cell::default());
        assert_eq!(Cell::from_input(" \n "), Cell::default());
        // `=` 起頭仍公式（含前導空白）。
        let f = Cell::from_input("  =1+1");
        assert_eq!(f.formula, Some(Formula::new("=1+1")));
        assert!(f.dirty);
    }

    #[test]
    fn editable_text_prefers_formula_then_display() {
        let mut c = Cell {
            formula: Some(Formula::new("=1+1")),
            value: Value::Number(2.0),
            dirty: false,
        };
        assert_eq!(c.editable_text(), "=1+1");
        c = Cell {
            formula: None,
            value: Value::Number(42.0),
            dirty: false,
        };
        assert_eq!(c.editable_text(), "42");
        c = Cell {
            formula: None,
            value: Value::Bool(true),
            dirty: false,
        };
        assert_eq!(c.editable_text(), "TRUE");
        c = Cell {
            formula: None,
            value: Value::Text("a\nb".to_string()),
            dirty: false,
        };
        assert_eq!(c.editable_text(), "a\nb");
        assert_eq!(Cell::default().editable_text(), "");
    }

    #[test]
    fn shift_formula_respects_absolute_markers() {
        // 相對全移，絕對全留，混合各留其一（獨立字面量）。
        assert_eq!(shift_formula("=A1", 1, 1), "=B2");
        assert_eq!(shift_formula("=$A$1", 1, 1), "=$A$1");
        assert_eq!(shift_formula("=$A1", 1, 1), "=$A2");
        assert_eq!(shift_formula("=A$1", 1, 1), "=B$1");
        assert_eq!(shift_formula("=A1+B2", 0, 1), "=B1+C2");
        assert_eq!(shift_formula("=SUM(A1:B2)", 1, 0), "=SUM(A2:B3)");
    }

    #[test]
    fn shift_formula_skips_strings_and_handles_sheets_and_ref_error() {
        // 字串字面量內不動；跨表相對仍移；超界轉 #REF!。
        assert_eq!(shift_formula("=\"A1\"&A1", 1, 0), "=\"A1\"&A2");
        assert_eq!(shift_formula("=Sheet2!A1", 1, 1), "=Sheet2!B2");
        assert_eq!(shift_formula("='My Sheet'!A1", 1, 0), "='My Sheet'!A2");
        assert_eq!(shift_formula("=$A$1+B$2", 5, 5), "=$A$1+G$2");
        // A1 左移超界 → #REF!（保留表前綴版本亦測）。
        assert_eq!(shift_formula("=A1", 0, -1), "=#REF!");
        assert_eq!(shift_formula("=S!A1", 0, -1), "=S!#REF!");
        // 零位移原樣。
        assert_eq!(shift_formula("=A1+$B$2", 0, 0), "=A1+$B$2");
        // 長名一部分不視為參照。
        assert_eq!(shift_formula("=A1B+A1", 1, 0), "=A1B+A2");
    }

    #[test]
    fn insert_delete_row_shifts_cells_and_formulas() {
        let mut ws = Worksheet::new("Sheet1");
        ws.set(0, 0, Cell::from_input("top")).unwrap();
        ws.set(1, 0, Cell::from_input("=A1")).unwrap();
        ws.insert_row(0).unwrap();
        // 原 A1→A2，原 A2(=A1)→A3(=A2)。
        assert_eq!(ws.get(1, 0).value, Value::Text("top".to_string()));
        assert_eq!(ws.get(2, 0).formula, Some(Formula::new("=A2".to_string())));
        ws.delete_row(0).unwrap();
        assert_eq!(ws.get(0, 0).value, Value::Text("top".to_string()));
        assert_eq!(ws.get(1, 0).formula, Some(Formula::new("=A1".to_string())));
        // 刪命中列轉 #REF!（參照列被刪，公式格本身下移）。
        let mut ws2 = Worksheet::new("Sheet1");
        ws2.set(1, 1, Cell::from_input("=A1")).unwrap();
        ws2.delete_row(0).unwrap();
        assert_eq!(
            ws2.get(0, 1).formula,
            Some(Formula::new("=#REF!".to_string()))
        );
    }

    #[test]
    fn insert_delete_col_shifts_cells_and_widths() {
        let mut ws = Worksheet::new("Sheet1");
        ws.set(0, 0, Cell::from_input("L")).unwrap();
        ws.set(0, 1, Cell::from_input("=A1")).unwrap();
        ws.set_col_width(1, 20).unwrap();
        ws.insert_col(0).unwrap();
        assert_eq!(ws.get(0, 1).value, Value::Text("L".to_string()));
        assert_eq!(ws.get(0, 2).formula, Some(Formula::new("=B1".to_string())));
        assert_eq!(ws.col_width(2), 20);
        ws.delete_col(0).unwrap();
        assert_eq!(ws.get(0, 0).value, Value::Text("L".to_string()));
        assert_eq!(ws.col_width(1), 20);
    }

    #[test]
    fn col_row_sizes_default_clamp_and_oob() {
        let mut ws = Worksheet::new("S");
        assert_eq!(ws.col_width(0), DEFAULT_COL_WIDTH);
        assert_eq!(ws.row_height(0), DEFAULT_ROW_HEIGHT);
        assert_eq!(ws.adjust_col_width(0, 1).unwrap(), DEFAULT_COL_WIDTH + 1);
        assert_eq!(ws.adjust_col_width(0, -100).unwrap(), MIN_COL_WIDTH);
        assert_eq!(ws.adjust_col_width(0, 100).unwrap(), MIN_COL_WIDTH + 100);
        assert_eq!(ws.adjust_row_height(0, 1).unwrap(), DEFAULT_ROW_HEIGHT + 1);
        assert!(ws.set_col_width(MAX_COLS, 10).is_err());
        assert!(ws.set_row_height(MAX_ROWS, 2).is_err());
        assert!(ws.insert_row(MAX_ROWS).is_err());
        assert!(ws.delete_col(MAX_COLS).is_err());
    }

    #[test]
    fn col_width_has_no_upper_bound() {
        let mut ws = Worksheet::new("S");
        ws.set_col_width(0, 100).unwrap();
        assert_eq!(ws.col_width(0), 100);
        // 超長字串情境：200 欄寬亦允許。
        ws.set_col_width(0, 200).unwrap();
        assert_eq!(ws.col_width(0), 200);
    }

    #[test]
    fn copy_paste_shifts_formulas_per_block_delta() {
        let mut ws = Worksheet::new("Sheet1");
        ws.set(0, 0, Cell::from_input("1")).unwrap();
        ws.set(0, 1, Cell::from_input("=A1")).unwrap();
        let clip = ws.copy_range(0, 0, 0, 1);
        assert_eq!((clip.rows, clip.cols), (1, 2));
        let pasted = ws.paste_clipboard(2, 2, &clip).unwrap();
        assert_eq!(pasted.len(), 2);
        assert_eq!(ws.get(2, 2).value, Value::Number(1.0));
        // B1(=A1) 右下 2 格 → D3(=C3)。
        assert_eq!(ws.get(2, 3).formula, Some(Formula::new("=C3".to_string())));
        assert!(ws.get(2, 3).dirty);
    }

    #[test]
    fn selection_range_helpers() {
        let s = Selection::cell(0, 1, 1);
        assert!(!s.is_visual());
        assert_eq!(s.normalized_bounds(), (1, 1, 1, 1));
        let v = Selection {
            sheet: 0,
            row: 2,
            col: 3,
            anchor: Some((0, 1)),
        };
        assert!(v.is_visual());
        assert_eq!(v.normalized_bounds(), (0, 1, 2, 3));
    }

    #[test]
    fn sheet_name_validation_rejects_empty_forbidden_and_duplicates() {
        assert!(validate_sheet_name("Data").is_ok());
        assert!(validate_sheet_name("My Sheet").is_ok());
        assert!(validate_sheet_name("O'Brien").is_ok());
        // 空名拒絕。
        assert_eq!(
            validate_sheet_name(""),
            Err(ModelError::BadSheetName("".to_string()))
        );
        // 禁字元 `[]:*?/\` 皆拒絕。
        for bad in ["A[B", "A]B", "A:B", "A*B", "A?B", "A/B", "A\\B"] {
            assert!(
                validate_sheet_name(bad).is_err(),
                "forbidden name {bad} must be rejected"
            );
        }
        // 大小寫無關唯一（add / rename 皆拒絕）。
        let mut wb = Workbook::new();
        assert!(wb.add_sheet("Data").is_ok());
        assert_eq!(
            wb.add_sheet("data"),
            Err(ModelError::BadSheetName("data".to_string()))
        );
        assert_eq!(
            wb.add_sheet(""),
            Err(ModelError::BadSheetName("".to_string()))
        );
        assert!(wb.add_sheet("A:B").is_err());
        assert!(wb.rename_sheet(0, "DATA").is_err());
        assert!(wb.rename_sheet(0, "").is_err());
        assert!(wb.rename_sheet(0, "x/y").is_err());
    }

    #[test]
    fn add_sheet_enforces_32_limit() {
        let mut wb = Workbook::new();
        for i in 2..=MAX_SHEETS {
            wb.add_sheet(format!("S{i}")).expect("within limit");
        }
        assert_eq!(wb.sheet_count(), MAX_SHEETS);
        assert_eq!(wb.add_sheet("Overflow"), Err(ModelError::TooManySheets));
    }

    #[test]
    fn rename_sheet_rewrites_cross_refs() {
        let mut wb = Workbook::new();
        wb.add_sheet("Data").unwrap();
        // Sheet1!A1=10，Data!A1==Sheet1!A1。
        wb.sheets[0].set(0, 0, Cell::from_input("10")).unwrap();
        wb.sheets[1]
            .set(0, 0, Cell::from_input("=Sheet1!A1"))
            .unwrap();
        wb.rename_sheet(0, "Main").unwrap();
        assert_eq!(wb.sheets[0].name, "Main");
        assert_eq!(
            wb.sheets[1].get(0, 0).formula,
            Some(Formula::new("=Main!A1".to_string()))
        );
        // 大小寫無關命中 + 字串字面量內不動。
        assert_eq!(
            rename_sheet_in_formula("='sheet1'!A1+\"Sheet1!A1\"", "Sheet1", "Main"),
            "=Main!A1+\"Sheet1!A1\""
        );
        assert_eq!(
            rename_sheet_in_formula("=sheet1!A1+B2", "Sheet1", "Main"),
            "=Main!A1+B2"
        );
        // 含空格新名自動加引號。
        assert_eq!(
            rename_sheet_in_formula("=Old!A1", "Old", "My Sheet"),
            "='My Sheet'!A1"
        );
        // 無前綴同表參照不動。
        assert_eq!(
            rename_sheet_in_formula("=A1+B2", "Sheet1", "Main"),
            "=A1+B2"
        );
        // 範圍首前綴改寫後尾端繼承（求值仍歸新表，見 formula 跨表範圍測）。
        assert_eq!(
            rename_sheet_in_formula("=SUM(Data!A1:B2)", "Data", "Nums"),
            "=SUM(Nums!A1:B2)"
        );
        assert_eq!(
            rename_sheet_in_formula("=SUM(Data!A1:Data!B2)", "Data", "Nums"),
            "=SUM(Nums!A1:Nums!B2)"
        );
    }

    #[test]
    fn remove_and_move_sheets_keep_invariants() {
        let mut wb = Workbook::new();
        wb.add_sheet("B").unwrap();
        wb.add_sheet("C").unwrap();
        assert_eq!(wb.sheet_count(), 3);
        // 重排：0→2 後順序 B,C,Sheet1。
        wb.move_sheet(0, 2).unwrap();
        assert_eq!(
            wb.sheets.iter().map(|s| s.name.clone()).collect::<Vec<_>>(),
            vec!["B".to_string(), "C".to_string(), "Sheet1".to_string()]
        );
        assert!(wb.move_sheet(0, 3).is_err());
        // 刪到剩一表後再刪拒絕。
        wb.remove_sheet(0).unwrap();
        wb.remove_sheet(0).unwrap();
        assert_eq!(wb.sheet_count(), 1);
        assert_eq!(wb.remove_sheet(0), Err(ModelError::LastSheet));
        assert!(wb.remove_sheet(5).is_err());
    }
}
