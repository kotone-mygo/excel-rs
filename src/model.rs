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
        col = col
            .checked_mul(26)?
            .checked_add((b - b'A') as usize + 1)?;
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
    /// 空儲存格。
    pub fn empty() -> Self {
        Self::default()
    }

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
}

impl Worksheet {
    /// 建立工作表。
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            cells: HashMap::new(),
        }
    }

    /// 讀格（空位回空儲存格）。
    pub fn get(&self, row: usize, col: usize) -> Cell {
        self.cells.get(&(row, col)).cloned().unwrap_or_default()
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
}

/// 範圍：由對角兩格決定的矩形格集合。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Range {
    /// 起點位址。
    pub start: Address,
    /// 終點位址。
    pub end: Address,
}

impl Range {
    /// 建立範圍（保留原始對角順序；用 [`Range::normalized`] 取正規化區間）。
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
}

/// 領域錯誤（邊界 `thiserror` 風格，此處手寫以避開外部依賴）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelError {
    /// 超出 grid 上限。
    OutOfBounds { row: usize, col: usize },
    /// 超出工作表上限。
    TooManySheets,
    /// 非法表名。
    BadSheetName(String),
}

impl fmt::Display for ModelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OutOfBounds { row, col } => write!(f, "位址超出範圍：列 {row} 欄 {col}"),
            Self::TooManySheets => write!(f, "工作表超過上限 {MAX_SHEETS}"),
            Self::BadSheetName(n) => write!(f, "非法工作表名：{n}"),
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
        assert_eq!(Cell::default().editable_text(), "");
    }
}
