//! 活頁簿 / 工作表 / 位址 / 儲存格 / 公式 / 值 / 範圍 / 選取 / 視窗。
//!
//! 架構約束：`model` 不依賴任何兄弟 module（`formula` / `io` / `ui` /
//! `vim` / `config` / `app` / `structural`）。本檔只許用 `std`。

use std::collections::HashMap;
use std::fmt;

/// 位址空間（ADR-0024）：每表列數，等於 Excel grid 的 1,048,576 列。
pub const MAX_ROWS: usize = 1_048_576;
/// 位址空間（ADR-0024）：每表欄數，等於 Excel grid 的 16,384 欄（末欄 XFD）。
pub const MAX_COLS: usize = 16_384;
/// 每簿至多 32 個工作表。
pub const MAX_SHEETS: usize = 32;
/// 全簿合併區域的面積上限（格數，#168／ADR-0038）：建立超過拒絕，載入超過
/// 不套用；存檔替每個覆蓋格寫 blank，所以上限同時是 writer 的記憶體護欄。
pub const MAX_MERGED_AREA: usize = 100_000;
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
    pub fn to_a1(self) -> String {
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
#[derive(Debug, Clone, Default, PartialEq)]
pub enum Value {
    /// 空格。
    #[default]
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

/// 填色：儲存格的背景顏色（`0xRRGGBB`；#200、ADR-0048）。
///
/// 填色是檔案內容：寫進 xlsx、重開還在、進 undo、影響未存檔變更；可以只存在
/// 於沒有值的格子上。型別與 [`crate::fill`]（填滿：以種子推數列）是不同
/// 概念，文件用語固定為「填色」與「填滿」。來源讀到的填色一律轉成明確
/// RGB（不保留主題色連結）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Fill(u32);

impl Fill {
    /// 由 `0xRRGGBB` 建立填色；高位多餘位遮掉。
    pub const fn from_rgb(rgb: u32) -> Self {
        Self(rgb & 0x00FF_FFFF)
    }

    /// `0xRRGGBB`。
    pub const fn rgb(self) -> u32 {
        self.0
    }
}

impl fmt::Display for Fill {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{:06X}", self.0)
    }
}

/// 字色：儲存格的文字顏色（`0xRRGGBB`；#201、ADR-0049）。
///
/// 字色是檔案內容：寫進 xlsx、重開還在、進 undo、影響未存檔變更；可以只存在
/// 於沒有值的格子上。`None` 表示回到自動前景（有填色時依亮度選黑或白），
/// 不是「沒有樣式」。與 [`Fill`] 平行但不同型別：#200 的填色是背景，這是
/// 文字本身。來源讀到的字色一律轉成明確 RGB（不保留主題色連結）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FontColour(u32);

impl FontColour {
    /// 由 `0xRRGGBB` 建立字色；高位多餘位遮掉。
    pub const fn from_rgb(rgb: u32) -> Self {
        Self(rgb & 0x00FF_FFFF)
    }

    /// `0xRRGGBB`。
    pub const fn rgb(self) -> u32 {
        self.0
    }
}

impl fmt::Display for FontColour {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{:06X}", self.0)
    }
}

/// 水平對齊：一格文字在該格（合併時整個區域）寬度內的左右位置（ADR-0060）。
///
/// `CellStyle::alignment` 的 `None` 表示未設定：畫面靠左，但在檔案裡與明設
/// [`Align::Left`] 不同——Excel 的預設是 general（文字靠左、數字靠右），明設
/// `left` 會讓數字也靠左（ADR-0060 §2）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Align {
    /// 靠左：`horizontal="left"`。
    Left,
    /// 置中：`horizontal="center"`。
    Center,
    /// 靠右：`horizontal="right"`。
    Right,
}

impl Align {
    /// 狀態訊息與測試用的說法。
    pub fn label(self) -> &'static str {
        match self {
            Self::Left => "靠左",
            Self::Center => "置中",
            Self::Right => "靠右",
        }
    }
}

/// 儲存格的樣式：填色、字色與水平對齊，三者都是檔案內容
/// （ADR-0048、ADR-0049、ADR-0060）。
///
/// 樣式維度收在同一個型別裡，`Cell` 只有一欄（ADR-0060 §1）；`is_default` 是
/// 「這一格沒有樣式」的唯一判定，`Worksheet::set` 據此刪鍵、
/// `commit::styles_changed` 據此比對。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct CellStyle {
    /// 填色；`None` 表示沒有填色。
    pub fill: Option<Fill>,
    /// 字色；`None` 表示自動前景。
    pub font_colour: Option<FontColour>,
    /// 水平對齊；`None` 表示未設定（畫面靠左，檔案不寫 `horizontal`）。
    pub alignment: Option<Align>,
}

impl CellStyle {
    /// 每個樣式維度都是預設值（沒有填色、沒有字色、沒有對齊）。
    pub fn is_default(&self) -> bool {
        self.fill.is_none() && self.font_colour.is_none() && self.alignment.is_none()
    }
}

/// 儲存格：公式原文（可空）+ 快取值 + 樣式。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Cell {
    /// 公式原文：`None` 為空；`Some` 以 `=` 起頭者為公式。
    pub formula: Option<Formula>,
    /// 快取值。
    pub value: Value,
    /// 填色、字色與水平對齊。屬檔案內容（ADR-0048、ADR-0049、ADR-0060）。
    pub style: CellStyle,
}

impl Cell {
    /// 是否為公式格。
    pub fn is_formula(&self) -> bool {
        self.formula
            .as_ref()
            .is_some_and(|s| Formula::is_formula_str(s.as_str()))
    }

    /// 是否有公式或值；只有填色的格不算（CSV 只寫值、詞跳只停在有文字的
    /// 格上）。
    pub fn has_formula_or_value(&self) -> bool {
        self.formula.is_some() || self.value != Value::Empty
    }

    /// 是否等於 [`Cell::default()`]：公式、值與樣式都是預設值。
    ///
    /// [`Worksheet::set`] 用這個判定刪鍵；只有填色或只有字色的格因此是合法的
    /// 非預設格（#200、#201）。
    pub fn is_default(&self) -> bool {
        !self.has_formula_or_value() && self.style.is_default()
    }

    /// double 保證的有效位數；鍵入字面值超過此數才提示精度損失（ADR-0018）。
    const PRECISION_HINT_DIGITS: usize = 15;

    /// 文字格：公式原文為空，值為原樣字串（不 `trim`、不再分類）。
    fn text(s: &str) -> Self {
        Self {
            formula: None,
            value: Value::Text(s.to_string()),
            style: CellStyle {
                fill: None,
                font_colour: None,
                alignment: None,
            },
        }
    }

    /// 由使用者輸入字串建儲存格（#13 資料型別）。
    ///
    /// - `'` 起頭 → 文字逃生口（#88）：去掉前綴，其餘整串不 `trim`、不再分類，
    ///   存成字串；`'` 之後為空 → 空儲存格。先於以下所有分類判定。
    /// - 空白（`trim` 後空）→ 空儲存格（寫入時刪除）。
    /// - `=` 起頭 → 公式格（原文存 `trim` 後字串，值空，重算由提交接縫負責）。
    /// - 含 LF → 字串（#49 格內換行；不因 `trim` 分類吃掉尾端換行）。
    /// - `TRUE`/`FALSE`（大小寫無關）→ 布林。
    /// - 有限 `f64`（拒 `NaN`/`inf` 系）→ 數字。
    /// - `YYYY-MM-DD` 有效日期 → 日期（無時區）。
    /// - 其餘 → 字串（保留原文，不 `trim`）。
    pub fn from_input(s: &str) -> Self {
        if let Some(escaped) = s.strip_prefix('\'') {
            if escaped.is_empty() {
                return Self::default();
            }
            return Self::text(escaped);
        }
        let trimmed = s.trim();
        if trimmed.is_empty() {
            return Self::default();
        }
        if Formula::is_formula_str(trimmed) {
            return Self {
                formula: Some(Formula::new(trimmed.to_string())),
                value: Value::Empty,
                style: CellStyle {
                    fill: None,
                    font_colour: None,
                    alignment: None,
                },
            };
        }
        if s.contains('\n') {
            return Self::text(s);
        }
        if trimmed.eq_ignore_ascii_case("true") {
            return Self {
                formula: None,
                value: Value::Bool(true),
                style: CellStyle {
                    fill: None,
                    font_colour: None,
                    alignment: None,
                },
            };
        }
        if trimmed.eq_ignore_ascii_case("false") {
            return Self {
                formula: None,
                value: Value::Bool(false),
                style: CellStyle {
                    fill: None,
                    font_colour: None,
                    alignment: None,
                },
            };
        }
        let lower = trimmed.to_ascii_lowercase();
        if !matches!(
            lower.as_str(),
            "nan" | "inf" | "+inf" | "-inf" | "infinity" | "+infinity" | "-infinity"
        ) && let Ok(n) = trimmed.parse::<f64>()
            && n.is_finite()
        {
            return Self {
                formula: None,
                value: Value::Number(n),
                style: CellStyle {
                    fill: None,
                    font_colour: None,
                    alignment: None,
                },
            };
        }
        if is_valid_date(trimmed) {
            return Self {
                formula: None,
                value: Value::Date(trimmed.to_string()),
                style: CellStyle {
                    fill: None,
                    font_colour: None,
                    alignment: None,
                },
            };
        }
        Self::text(s)
    }

    /// 由檔案欄位建儲存格（ADR-0026 欄位分類）：跑鍵入分類，只有三道守門退回
    /// 文字——多餘前導零、超過 15 位有效數字、`=` 起頭；`'` 在欄位裡是資料。
    ///
    /// 與 [`Self::from_input`] 的差別是明文規則，不是巧合：欄位沒有預覽也沒有
    /// 文字逃生口，所以 `'` 不剝前綴、`=` 不建公式格，退回時存未 `trim` 原文。
    pub fn from_field(s: &str) -> Self {
        let trimmed = s.trim();
        // 欄位的 `'` 不是文字逃生口；`=` 起頭是資料（CSV injection）。
        if s.starts_with('\'') || Formula::is_formula_str(trimmed) {
            return Self::text(s);
        }
        let cell = Self::from_input(s);
        if cell.loses_precision(s)
            || (matches!(cell.value, Value::Number(_)) && Self::has_redundant_leading_zero(trimmed))
        {
            return Self::text(s);
        }
        cell
    }

    /// 數值欄位的整數部分有多餘前導零（`00123`、`00.5`、`-007`、`00`）。`0`、
    /// `0.5`、`0e5`、`.5` 不是；前導零是識別碼的一部分，毀掉沒有逃生口
    /// （ADR-0026）。補零年份的日期是日期，不是數值，不經這道守門。
    fn has_redundant_leading_zero(literal: &str) -> bool {
        let mantissa = Self::literal_mantissa(literal);
        let integer = mantissa.split('.').next().unwrap_or(mantissa);
        integer.len() >= 2 && integer.starts_with('0')
    }

    /// 去正負號、取指數之前的尾數；呼叫端負責 `trim`。
    fn literal_mantissa(literal: &str) -> &str {
        let literal = literal
            .strip_prefix('+')
            .or_else(|| literal.strip_prefix('-'))
            .unwrap_or(literal);
        match literal.find(['e', 'E']) {
            Some(exponent) => &literal[..exponent],
            None => literal,
        }
    }

    /// 鍵入字面值是否會失去精度：數字值且有效位數超過 15（ADR-0018）。
    ///
    /// 判準是有效位數，不是字串比對——`00123`、`1.50`、`1e5` 只是換寫法，
    /// 不提示；非數字格（文字逃生口、公式、布林、日期）一律不提示。`typed`
    /// 是編輯器原文，偵測時自行 `trim`；訊息端保留原文。
    pub(crate) fn loses_precision(&self, typed: &str) -> bool {
        matches!(self.value, Value::Number(_))
            && Self::significant_digits(typed) > Self::PRECISION_HINT_DIGITS
    }

    /// 字面值的有效位數：trim → 去正負號 → 取指數尾數 → 去小數點 → 去前導零
    /// → 去小數部分尾端零。整數尾端零仍算位數（`1000000000000000` 是 16 位）。
    fn significant_digits(input: &str) -> usize {
        let mantissa = Self::literal_mantissa(input.trim());
        let mut digits = Vec::new();
        let mut fraction_len = 0usize;
        let mut after_point = false;
        for byte in mantissa.bytes() {
            match byte {
                b'.' => after_point = true,
                b'0'..=b'9' => {
                    digits.push(byte);
                    if after_point {
                        fraction_len += 1;
                    }
                }
                _ => {}
            }
        }
        let start = digits
            .iter()
            .position(|byte| *byte != b'0')
            .unwrap_or(digits.len());
        let mut end = digits.len();
        // 只把小數部分的尾端零當格式；整數尾端零仍是位數。
        while end > start && digits[end - 1] == b'0' && digits.len() - end < fraction_len {
            end -= 1;
        }
        end - start
    }

    /// 公式與值是否與另一格相同（忽略填色）：編輯初始文字的自我一致檢查用。
    fn same_formula_and_value(&self, other: &Self) -> bool {
        self.formula == other.formula && self.value == other.value
    }

    /// 進入 Insert 時的編輯初始文字：公式格用公式原文，其餘用值的顯示形式。
    ///
    /// 非公式格若原樣帶入再提交會改變型別或內容（文字型數字、`TRUE`、
    /// 日期、`=A1` 等），前置 `'` 文字逃生口（#89）。判定是自我一致檢查，不列
    /// 白名單：原樣重建與原格不同、加引號重建與原格完全相同才補。
    pub fn editable_text(&self) -> String {
        if let Some(f) = &self.formula {
            return f.to_string();
        }
        let plain = self.value.to_string();
        if self.same_formula_and_value(&Self::from_input(&plain)) {
            return plain;
        }
        let quoted = format!("'{plain}");
        if self.same_formula_and_value(&Self::from_input(&quoted)) {
            return quoted;
        }
        plain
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
    if !(1..=12).contains(&month) || day < 1 {
        return false;
    }
    let leap = (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400);
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    day <= max_day
}

/// `date` 起算 `days` 天（可負）後的日期；起點不合法或結果超出
/// 0000-01-01..=9999-12-31 回 `None`（#194、ADR-0043 §4）。
///
/// 曆法手寫、只用 `std`：`model` 不得新增外部 crate，`time` 只服務 UI 時戳。
pub fn date_add_days(date: &str, days: i64) -> Option<String> {
    let start = civil_days(date)?;
    civil_date(start.checked_add(days)?)
}

/// `to − from` 的曆法天數差（#194）；任一日期不合法回 `None`。
pub fn date_diff_days(from: &str, to: &str) -> Option<i64> {
    civil_days(to)?.checked_sub(civil_days(from)?)
}

/// `YYYY-MM-DD` 距 1970-01-01 的天數（Howard Hinnant 的 civil-from-days 反算）；
/// 不合法回 `None`。
fn civil_days(date: &str) -> Option<i64> {
    if !is_valid_date(date) {
        return None;
    }
    let year: i64 = date[0..4].parse().ok()?;
    let month: i64 = date[5..7].parse().ok()?;
    let day: i64 = date[8..10].parse().ok()?;
    // 三月起算的年：閏日落在年末，月份位移因此不必特判。
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

/// 1970-01-01 起算的天數轉回 `YYYY-MM-DD`；超出 0000..=9999 回 `None`。
fn civil_date(days: i64) -> Option<String> {
    let z = days.checked_add(719_468)?;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    let year = y + i64::from(month <= 2);
    if !(0..=9999).contains(&year) {
        return None;
    }
    let text = format!("{year:04}-{month:02}-{day:02}");
    // 使用者可見的合法性仍只有一個答案：`is_valid_date`。
    is_valid_date(&text).then_some(text)
}

/// 凍結窗格（#198）：以固定列數／欄數把工作表分成凍結段與可捲動區。
///
/// 每張工作表各自記住，屬檢視狀態：不進檔案內容、不影響未存檔變更，但隨
/// `Worksheet` 進 undo 快照。分割線是「固定列數／欄數」，結構操作不移動它。
/// `rows == 0` 或 `cols == 0` 表示該軸沒有分割線。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FrozenPanes {
    /// 分割線以上的列數。
    rows: usize,
    /// 分割線以左的欄數。
    cols: usize,
}

impl FrozenPanes {
    /// 不凍結。
    pub const NONE: Self = Self { rows: 0, cols: 0 };

    /// 以列數、欄數建立（不驗證；寫入走 [`Worksheet::set_frozen`]）。
    pub fn new(rows: usize, cols: usize) -> Self {
        Self { rows, cols }
    }

    /// 凍結列數。
    pub fn rows(self) -> usize {
        self.rows
    }

    /// 凍結欄數。
    pub fn cols(self) -> usize {
        self.cols
    }

    /// 是否兩軸都沒有分割線。
    pub fn is_empty(self) -> bool {
        self.rows == 0 && self.cols == 0
    }
}

/// 合併區域：一個矩形（四邊皆含、0-based）。
///
/// **錨點格**是左上格，也是唯一持有內容的格；其餘**覆蓋格**恆為空。
/// 區域屬檔案內容（`commit::file_content`），不屬檢視狀態（ADR-0038）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MergeRect {
    /// 最上列。
    pub top: usize,
    /// 最左欄。
    pub left: usize,
    /// 最下列。
    pub bottom: usize,
    /// 最右欄。
    pub right: usize,
}

impl MergeRect {
    /// 建立矩形（不正規化；`top <= bottom`、`left <= right` 由 [`Self::is_valid`] 檢查）。
    pub fn new(top: usize, left: usize, bottom: usize, right: usize) -> Self {
        Self {
            top,
            left,
            bottom,
            right,
        }
    }

    /// 面積（格數；反向矩形回 0 以上但不具語義）。
    pub fn area(&self) -> usize {
        let rows = self.bottom.saturating_sub(self.top).saturating_add(1);
        let cols = self.right.saturating_sub(self.left).saturating_add(1);
        rows.saturating_mul(cols)
    }

    /// 錨點格 `(row, col)`：內容只存在這裡。
    pub fn anchor(&self) -> (usize, usize) {
        (self.top, self.left)
    }

    /// 是否含該格（四邊皆含）。
    pub fn contains(&self, row: usize, col: usize) -> bool {
        row >= self.top && row <= self.bottom && col >= self.left && col <= self.right
    }

    /// 兩矩形是否相交（含邊界接觸）。
    pub fn intersects(&self, other: &Self) -> bool {
        self.top <= other.bottom
            && other.top <= self.bottom
            && self.left <= other.right
            && other.left <= self.right
    }

    /// 是否與 `left..=right` 的欄區間相交（不看列；欄集合擴張與約束共用）。
    pub(crate) fn intersects_columns(&self, left: usize, right: usize) -> bool {
        self.left <= right && left <= self.right
    }

    /// 是否跨過凍結分割線（#198）：分割線是「固定列數／欄數」，在上方／左方
    /// 有內容、下方／右方也有內容即跨線。
    ///
    /// 凍結數為 0 的軸沒有分割線，永不跨線。合併區域不得跨線，否則內容只
    /// 存在錨點、另一段會是無意義的空白（ADR-0046 §6）。
    pub fn crosses_freeze(&self, frozen: FrozenPanes) -> bool {
        let rows = frozen.rows();
        let cols = frozen.cols();
        let crosses_rows = rows > 0 && self.top < rows && rows <= self.bottom;
        let crosses_cols = cols > 0 && self.left < cols && cols <= self.right;
        crosses_rows || crosses_cols
    }

    /// 兩矩形的聯集 bounding box（擴張吸收與選取擴張共用）。
    pub fn union(self, other: Self) -> Self {
        Self {
            top: self.top.min(other.top),
            left: self.left.min(other.left),
            bottom: self.bottom.max(other.bottom),
            right: self.right.max(other.right),
        }
    }

    /// 清單中第一個含該格的合併區域（清單不重疊）。
    ///
    /// `merges` 可先經本列的 `merges_in_row` 篩選；`contains` 仍會檢查列，
    /// 讓呼叫端不必自行比對四邊。
    pub fn covering(merges: &[Self], row: usize, col: usize) -> Option<Self> {
        merges
            .iter()
            .copied()
            .find(|merge| merge.contains(row, col))
    }

    /// 是否是模型可接受的合併區域：落在 grid 內、方向正確、面積大於 1。
    ///
    /// 重疊不在此檢查（需要既有的區域清單），由
    /// [`Worksheet::apply_load_merges_within`] 與之後的建立路徑統一擋下。
    pub fn is_valid(&self) -> bool {
        self.top <= self.bottom
            && self.left <= self.right
            && self.bottom < MAX_ROWS
            && self.right < MAX_COLS
            && self.area() > 1
    }

    /// `A1:C1` 形式的範圍字串（不含表名；狀態列與錯誤訊息共用）。
    pub fn to_a1(self) -> String {
        format!(
            "{}:{}",
            Address::new(0, self.top, self.left).to_a1(),
            Address::new(0, self.bottom, self.right).to_a1()
        )
    }
}

/// 一次清空覆蓋格的結果：移除的格數與其中真正有值的格數（#200）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct ClearedCovered {
    /// 移除的稀疏格數（含只有填色的格）。
    cells: usize,
    /// 其中有公式或值的格數；載入摘要的「值丟棄」只算這些。
    values: usize,
}

/// 一次合併套用的分類計數（#174）：每一筆被跳過的原因，加上清掉的覆蓋值。
///
/// 載入路徑把這個結構嵌入 [`crate::load::MergeSummary`]；格式模組與 `app`
/// 不各自重算分類。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct MergeApplyCounts {
    /// 不在 grid 內、方向反向或面積不大於 1 的區域。
    pub(crate) invalid: usize,
    /// 與已套用區域重疊而保留先出現者的區域。
    pub(crate) overlap: usize,
    /// 幾何合法但單筆面積超過 [`MAX_MERGED_AREA`] 的區域。
    pub(crate) oversized: usize,
    /// 單筆合法但超過全簿剩餘面積預算的區域。
    pub(crate) over_total: usize,
    /// 套用成功的區域所清掉的覆蓋格值數。
    pub(crate) covered_values: usize,
}

impl MergeApplyCounts {
    /// 把另一批計數加進自己（`assemble` 的摘要彙總用）。
    pub(crate) fn add(&mut self, other: Self) {
        self.invalid += other.invalid;
        self.overlap += other.overlap;
        self.oversized += other.oversized;
        self.over_total += other.over_total;
        self.covered_values += other.covered_values;
    }
}

/// 一次成功建立合併的結果（#170）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MergeApplied {
    /// 建立後的合併區域（已擴張吸收；錨點是 `rect.anchor()`）。
    pub(crate) rect: MergeRect,
    /// 被清除的非錨點非空格數（狀態列揭露用）。
    pub(crate) cleared: usize,
}

/// 合併區域的結構軸：`model` 不得依賴 `structural`，因此自成一組。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MergeAxis {
    /// 列軸（`top..=bottom`）。
    Row,
    /// 欄軸（`left..=right`）。
    Col,
}

impl MergeAxis {
    /// 區域在這個軸上的跨度（含兩端）。
    fn span(self, merge: &MergeRect) -> (usize, usize) {
        match self {
            Self::Row => (merge.top, merge.bottom),
            Self::Col => (merge.left, merge.right),
        }
    }

    /// 這個軸的最後一個索引。
    fn last_index(self) -> usize {
        match self {
            Self::Row => MAX_ROWS - 1,
            Self::Col => MAX_COLS - 1,
        }
    }

    /// 整區同向平移（呼叫端已保證結果留在 grid 內）。
    fn shift(self, merge: &mut MergeRect, delta: isize) {
        let shifted = |value: usize| {
            value
                .checked_add_signed(delta)
                .expect("a pre-checked merge shift stays in the grid")
        };
        match self {
            Self::Row => {
                merge.top = shifted(merge.top);
                merge.bottom = shifted(merge.bottom);
            }
            Self::Col => {
                merge.left = shifted(merge.left);
                merge.right = shifted(merge.right);
            }
        }
    }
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
    /// 凍結窗格（檢視狀態，不是檔案內容）。
    frozen: FrozenPanes,
    /// 合併區域（不重疊、已排序；錨點唯一持有內容，ADR-0038）。
    merges: Vec<MergeRect>,
}

impl Worksheet {
    /// 建立工作表。
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            cells: HashMap::new(),
            col_widths: HashMap::new(),
            row_heights: HashMap::new(),
            frozen: FrozenPanes::NONE,
            merges: Vec::new(),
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

    /// 矩形內的已用格（`top..=bottom`、`left..=right`，四邊皆含）。
    ///
    /// 只走訪稀疏格，成本與已用格數成正比，不隨矩形面積展開（ADR-0024）；
    /// 順序沿用 [`Worksheet::iter_cells`] 的稀疏映射順序，需要排序的呼叫端
    /// 自行排序。界線由呼叫端保證有序（本函式不正規化）。
    pub(crate) fn cells_in(
        &self,
        top: usize,
        left: usize,
        bottom: usize,
        right: usize,
    ) -> impl Iterator<Item = ((usize, usize), &Cell)> {
        self.cells.iter().filter_map(move |(&(row, col), cell)| {
            (row >= top && row <= bottom && col >= left && col <= right)
                .then_some(((row, col), cell))
        })
    }

    /// 使用範圍 `(top, left, bottom, right)`：有值、有公式或有填色的儲存格與
    /// 每個合併區域（含空錨點）的最小涵蓋矩形；欄寬、列高、游標與選取都不
    /// 算，空表回 `None`。
    ///
    /// 由稀疏格與合併清單推導、不另存欄位，內容增刪（含 undo／redo）即時
    /// 反映。合併區域要算，`G`／`$` 才到得了區域右下角（ADR-0038 §1）。
    pub(crate) fn used_range(&self) -> Option<(usize, usize, usize, usize)> {
        let cell_keys = self.cells.keys();
        let mut range: Option<(usize, usize, usize, usize)> = None;
        let mut include = |(top, left, bottom, right): (usize, usize, usize, usize)| {
            range = Some(match range {
                Some(current) => (
                    current.0.min(top),
                    current.1.min(left),
                    current.2.max(bottom),
                    current.3.max(right),
                ),
                None => (top, left, bottom, right),
            });
        };
        for &(row, col) in cell_keys {
            include((row, col, row, col));
        }
        for merge in &self.merges {
            include((merge.top, merge.left, merge.bottom, merge.right));
        }
        range
    }

    /// 合併區域清單，依 `(top, left, bottom, right)` 排序（穩定）。
    ///
    /// 排序是儲存不變量：`apply_load_merges_within` 與 `merge_selection` 都在寫入後
    /// 排序，所以 `file_content` 的穩定排序與 undo 快照相等性可以直接沿用。
    pub fn merges(&self) -> &[MergeRect] {
        &self.merges
    }

    /// 含該格的合併區域（沒有回 `None`）。
    pub fn merge_at(&self, row: usize, col: usize) -> Option<MergeRect> {
        // 已按 top 排序：top 超過查詢列就不可能再命中。
        self.merges
            .iter()
            .take_while(|merge| merge.top <= row)
            .copied()
            .find(|merge| merge.contains(row, col))
    }

    /// 反覆把與 `bounds` 相交的合併區域併入，直到不再擴張（固定點）。
    ///
    /// 選取擴張（#171）與建立合併的擴張吸收（#170）共用同一條規則；只回傳
    ///  bounding box，不改動模型。
    pub(crate) fn expand_to_merges(&self, bounds: MergeRect) -> MergeRect {
        let mut rect = bounds;
        loop {
            let mut expanded = rect;
            for merge in &self.merges {
                if merge.intersects(&rect) {
                    expanded = expanded.union(*merge);
                }
            }
            if expanded == rect {
                return rect;
            }
            rect = expanded;
        }
    }

    /// 把連續欄範圍 `left..=right` 擴張到與它相交的每個合併區域所涵蓋的每一欄。
    ///
    /// 以欄為界、與列無關；範圍本身連續，所以擴張結果也連續。先把所有合併
    /// 的欄區間併成互不相交的區塊，再取與目標範圍相交區塊的聯集——這才是
    /// 固定點：某個區塊可能只有透過另一個區塊才連上目標。目標範圍已涵蓋
    /// 所有相交合併的每一欄時原樣返回（`:g=` 因此不必排序）。
    pub(crate) fn expand_columns_to_merges(&self, left: usize, right: usize) -> (usize, usize) {
        let needs_expansion = self.merges.iter().any(|merge| {
            merge.intersects_columns(left, right) && (merge.left < left || merge.right > right)
        });
        if !needs_expansion {
            return (left, right);
        }
        let mut spans: Vec<(usize, usize)> = self
            .merges
            .iter()
            .map(|merge| (merge.left, merge.right))
            .collect();
        spans.sort_unstable();
        let mut blocks: Vec<(usize, usize)> = Vec::new();
        for (span_left, span_right) in spans {
            match blocks.last_mut() {
                Some(block) if span_left <= block.1 => block.1 = block.1.max(span_right),
                _ => blocks.push((span_left, span_right)),
            }
        }
        let (mut left, mut right) = (left, right);
        for (block_left, block_right) in blocks {
            if block_left > right {
                break;
            }
            if block_right >= left {
                left = left.min(block_left);
                right = right.max(block_right);
            }
        }
        (left, right)
    }

    /// 該格是否為合併區域的覆蓋格（不是錨點）。
    pub fn is_covered(&self, row: usize, col: usize) -> bool {
        self.merge_at(row, col)
            .is_some_and(|merge| merge.anchor() != (row, col))
    }

    /// 矩形內的第一個覆蓋格（四邊皆含；沒有回 `None`）。
    ///
    /// 只走合併清單，成本與區域數成正比，不隨矩形面積展開（#119 的同一
    /// 原則）；呼叫端保證 `top <= bottom`、`left <= right`。交集只有一格且
    /// 正好是錨點時不算覆蓋格，所以 1×1 貼到錨點可以成功（#172）。
    pub fn first_covered_cell_in(
        &self,
        top: usize,
        left: usize,
        bottom: usize,
        right: usize,
    ) -> Option<(usize, usize)> {
        let bounds = MergeRect::new(top, left, bottom, right);
        self.merges
            .iter()
            .take_while(|merge| merge.top <= bottom)
            .find_map(|merge| {
                if !merge.intersects(&bounds) {
                    return None;
                }
                let (ir, ic) = (merge.top.max(top), merge.left.max(left));
                let (ib, iright) = (merge.bottom.min(bottom), merge.right.min(right));
                // 交集左上角不是錨點就是覆蓋格；恰為錨點且交集更大時，右方
                // 或下方的相鄰交集格必是覆蓋格。
                if (ir, ic) != merge.anchor() {
                    return Some((ir, ic));
                }
                if iright > ic {
                    return Some((ir, ic + 1));
                }
                (ib > ir).then_some((ir + 1, ic))
            })
    }

    /// 與該列相交的合併區域（`top <= row <= bottom`），依儲存順序。
    pub(crate) fn merges_in_row(&self, row: usize) -> impl Iterator<Item = MergeRect> + '_ {
        self.merges
            .iter()
            .take_while(move |merge| merge.top <= row)
            .copied()
            .filter(move |merge| row <= merge.bottom)
    }

    /// 這張表的合併面積總和（格數）。
    ///
    /// #169 的存檔上限（經 [`Workbook::merged_area_total`]）與 #170 的建立
    /// 上限會用到。
    pub(crate) fn merged_area(&self) -> usize {
        self.merges.iter().map(MergeRect::area).sum()
    }

    /// 套用讀到的原始合併區域（#168；本檔唯一的驗證／套用入口）。
    ///
    /// 依檔案順序逐個驗證「在 grid 內、`top <= bottom`、`left <= right`、面積
    /// 大於 1、不與已套用區域重疊」，通過才加入；重疊保留先出現者。加入時清
    /// 空該區域的覆蓋格——直接移除稀疏格，不經過 [`Worksheet::set`]（那條路
    /// 徑會拒絕覆蓋格寫入）。
    ///
    /// 這是「一次套用整張表、上限就是全簿上限」的便利入口（測試與之後的建
    /// 立路徑）；讀取路徑用 [`Self::apply_load_merges_within`] 帶入全簿剩餘
    /// 預算。分類計數供 #174 的載入摘要揭露使用。
    #[cfg(test)]
    pub(crate) fn apply_load_merges(
        &mut self,
        raw: impl IntoIterator<Item = MergeRect>,
    ) -> MergeApplyCounts {
        let remaining = MAX_MERGED_AREA.saturating_sub(self.merged_area());
        self.apply_load_merges_within(raw, remaining)
    }

    /// 在指定的全簿剩餘面積預算內套用原始合併區域（#174）。
    ///
    /// `area_budget` 是整份活頁簿還能增加的格數（呼叫端以
    /// [`Workbook::merged_area_total`] 與 [`MAX_MERGED_AREA`] 算出，不重算
    /// 上限）。分類順序固定：無效 → 重疊 → 單筆超過上限 → 超過總預算；被
    /// 跳過的區域不清任何格、不佔預算，後續較小的區域仍可套用。驗證與套用
    /// 只存在這裡：來源只回原始矩形（ADR-0029），建立路徑（#170）重用同一
    /// 組規則與 [`Worksheet::clear_covered_cells`]。
    pub(crate) fn apply_load_merges_within(
        &mut self,
        raw: impl IntoIterator<Item = MergeRect>,
        area_budget: usize,
    ) -> MergeApplyCounts {
        let mut counts = MergeApplyCounts::default();
        let mut remaining = area_budget;
        for merge in raw {
            if !merge.is_valid() {
                counts.invalid += 1;
                continue;
            }
            if self.merges.iter().any(|applied| applied.intersects(&merge)) {
                counts.overlap += 1;
                continue;
            }
            let area = merge.area();
            if area > MAX_MERGED_AREA {
                counts.oversized += 1;
                continue;
            }
            if area > remaining {
                counts.over_total += 1;
                continue;
            }
            counts.covered_values += self.clear_covered_cells(merge).values;
            self.merges.push(merge);
            remaining -= area;
        }
        // 儲存不變量：`merges()` 永遠排序。
        self.merges.sort_unstable();
        counts
    }

    /// 清空該區域的覆蓋格（錨點內容永遠保留）。
    ///
    /// 直接移除稀疏格，不經過 [`Worksheet::set`]（那條路徑會拒絕覆蓋格寫入）；
    /// 只走稀疏格，成本與覆蓋格中的已用格成正比，不隨面積展開（#119）。
    ///
    /// 分開計算「移除了幾格」與「丟棄了幾個值」：#200 之後空值有填色的格也是
    /// 非空格，建立合併時它算被清除的內容，但載入摘要的「覆蓋格值丟棄」不能
    /// 把它算成值。
    fn clear_covered_cells(&mut self, merge: MergeRect) -> ClearedCovered {
        let covered: Vec<(usize, usize)> = self
            .cells
            .keys()
            .filter(|&&(row, col)| merge.contains(row, col) && (row, col) != merge.anchor())
            .copied()
            .collect();
        let values = covered
            .iter()
            .filter(|key| self.cells.get(key).is_some_and(Cell::has_formula_or_value))
            .count();
        for key in &covered {
            self.cells.remove(key);
        }
        ClearedCovered {
            cells: covered.len(),
            values,
        }
    }

    /// 取消包含該格的合併區域，回傳被移除的區域（錨點內容保留；#170）。
    pub(crate) fn unmerge_at(&mut self, row: usize, col: usize) -> Option<MergeRect> {
        let index = self
            .merges
            .iter()
            .position(|merge| merge.contains(row, col))?;
        Some(self.merges.remove(index))
    }

    /// 取消所有與矩形相交的合併區域，回傳被移除的區域（排序、錨點內容保留；#170）。
    pub(crate) fn unmerge_intersecting(&mut self, bounds: MergeRect) -> Vec<MergeRect> {
        let mut removed = Vec::new();
        self.merges.retain(|merge| {
            let keep = !merge.intersects(&bounds);
            if !keep {
                removed.push(*merge);
            }
            keep
        });
        removed
    }

    /// 這張表第一個被結構調整切過的合併區域（#173）。
    ///
    /// 插入線 `at` 只在**嚴格位於**區域跨度內（`start < at <= end`）時切過；
    /// 上緣（`at == start`）是整區平移。刪除線含兩端（`start <= at <= end`，
    /// 因此刪到錨點列／欄也是切過）。插入與刪除都先問這裡，才搬任何格或尺寸。
    fn merge_cut(&self, axis: MergeAxis, insert: bool, at: usize) -> Option<MergeRect> {
        self.merges
            .iter()
            .find(|merge| {
                let (start, end) = axis.span(merge);
                if insert {
                    start < at && at <= end
                } else {
                    start <= at && at <= end
                }
            })
            .copied()
    }

    /// 插入會把某個合併區域推出 grid 時回 `true`。
    ///
    /// 區域已佔到最後一列／欄且插入線在它的上／左緣或更前面時，整區下／右移
    /// 會越界；primitive 必須在搬格前拒絕，維持「區域都在 grid 內」的不變量。
    fn merge_shift_would_leave_grid(&self, axis: MergeAxis, at: usize) -> bool {
        let last = axis.last_index();
        self.merges.iter().any(|merge| {
            let (start, end) = axis.span(merge);
            start >= at && end == last
        })
    }

    /// 結構調整會把某個合併區域推過凍結分割線時，回傳平移後的那個區域。
    ///
    /// 凍結數固定、區域整區平移（[`Self::shift_merges`] 同一條規則），所以
    /// 一次搬移就可能讓原本在同一側的區域跨線。primitive 必須在搬格前拒絕，
    /// 維持「合併不跨分割線」的不變量（ADR-0046 §6）。
    fn merge_shift_crossing_freeze(
        &self,
        axis: MergeAxis,
        insert: bool,
        at: usize,
    ) -> Option<MergeRect> {
        if self.frozen.is_empty() {
            return None;
        }
        self.merges.iter().find_map(|merge| {
            let mut shifted = *merge;
            let (start, _) = axis.span(&shifted);
            let delta = match (insert, start >= at) {
                (true, true) => Some(1),
                (false, true) => (start > at).then_some(-1),
                _ => None,
            };
            if let Some(delta) = delta {
                axis.shift(&mut shifted, delta);
            }
            shifted.crosses_freeze(self.frozen).then_some(shifted)
        })
    }

    /// 依結構調整平移合併區域（#173）：整區同向移動，不切開、不縮放。
    ///
    /// 插入時 `start >= at` 的區域 +1；刪除時 `start > at` 的區域 -1；其餘不
    /// 動。切割已由 primitive 在搬格前拒絕，所以不會有跨在線上的區域；所有
    /// 受影響區域同向平移，排序與不重疊不變量因此保持。
    fn shift_merges(&mut self, axis: MergeAxis, insert: bool, at: usize) {
        for merge in &mut self.merges {
            let (start, _) = axis.span(merge);
            let delta = match (insert, start >= at) {
                (true, true) => Some(1),
                (false, true) => (start > at).then_some(-1),
                _ => None,
            };
            if let Some(delta) = delta {
                axis.shift(merge, delta);
            }
        }
        debug_assert!(
            self.merges.windows(2).all(|pair| pair[0] <= pair[1]),
            "structural shifts keep merges() sorted"
        );
    }

    /// 寫格（含邊界檢查，超限或覆蓋格回 `Err`）。
    pub fn set(&mut self, row: usize, col: usize, cell: Cell) -> Result<(), ModelError> {
        if row >= MAX_ROWS || col >= MAX_COLS {
            return Err(ModelError::OutOfBounds { row, col });
        }
        if self.is_covered(row, col) {
            return Err(ModelError::CoveredCell { row, col });
        }
        if cell.is_default() {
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

    /// 凍結窗格（列數、欄數；每張工作表各自記住，#198）。
    pub fn frozen(&self) -> FrozenPanes {
        self.frozen
    }

    /// 設定凍結窗格（以格游標為分割點；每軸可獨立為 0）。
    ///
    /// 凍結數是固定列數／欄數，不是座標：結構操作不移動分割線。至少留一列／
    /// 一欄在可捲動區，故上限是 [`MAX_ROWS`] - 1／[`MAX_COLS`] - 1；超界回
    /// [`ModelError::OutOfBounds`]（呼叫端傳游標座標，正常不會走到）。既有
    /// 合併區域跨過新分割線時回 [`ModelError::FreezeCut`]（ADR-0046 §6）。
    /// 屬檢視狀態：不進檔案內容、不影響未存檔變更，但進 undo 快照。
    pub fn set_frozen(&mut self, frozen: FrozenPanes) -> Result<(), ModelError> {
        if frozen.rows() >= MAX_ROWS || frozen.cols() >= MAX_COLS {
            return Err(ModelError::OutOfBounds {
                row: frozen.rows(),
                col: frozen.cols(),
            });
        }
        if let Some(merge) = self
            .merges
            .iter()
            .find(|merge| merge.crosses_freeze(frozen))
        {
            return Err(ModelError::FreezeCut(*merge));
        }
        self.frozen = frozen;
        Ok(())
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

    /// 查詢調欄寬後的值（`delta` 可負）：只套用夾取規則、不寫入；超界欄回
    /// `Err`。供命令在建標籤時預覽結果，實際寫入仍走 [`Self::adjust_col_width`]。
    pub fn adjusted_col_width(&self, col: usize, delta: isize) -> Result<u16, ModelError> {
        if col >= MAX_COLS {
            return Err(ModelError::OutOfBounds { row: 0, col });
        }
        let cur = self.col_width(col) as isize;
        Ok((cur + delta).clamp(MIN_COL_WIDTH as isize, u16::MAX as isize) as u16)
    }

    /// 查詢調列高後的值：只套用夾取規則、不寫入；超界列回 `Err`。
    pub fn adjusted_row_height(&self, row: usize, delta: isize) -> Result<u16, ModelError> {
        if row >= MAX_ROWS {
            return Err(ModelError::OutOfBounds { row, col: 0 });
        }
        let cur = self.row_height(row) as isize;
        Ok((cur + delta).clamp(MIN_ROW_HEIGHT as isize, MAX_ROW_HEIGHT as isize) as u16)
    }

    /// 調欄寬（`delta` 可負，下限夾取，無上限，超界欄回 `Err`，回傳新寬）。
    pub fn adjust_col_width(&mut self, col: usize, delta: isize) -> Result<u16, ModelError> {
        let next = self.adjusted_col_width(col, delta)?;
        let _ = self.set_col_width(col, next);
        Ok(next)
    }

    /// 查詢合併區域內每欄各加 `delta` 後的合併欄寬（各欄欄寬之和）：只套用
    /// 夾取規則、不寫入。`merge` 必須是 [`Self::merges`] 裡的區域；本函式只依
    /// 矩形逐欄計算，不回頭查登記。供命令在建標籤時預覽結果，實際寫入仍走
    /// [`Self::adjust_merge_col_width`]。
    pub fn adjusted_merge_col_width(&self, merge: MergeRect, delta: isize) -> usize {
        (merge.left..=merge.right)
            .map(|col| {
                self.adjusted_col_width(col, delta)
                    .unwrap_or_else(|_| self.col_width(col)) as usize
            })
            .sum()
    }

    /// 調合併區域的欄寬：區域內每一欄各加 `delta`、各自下限夾取，回傳新的
    /// 合併欄寬（ADR-0038 修訂，2026-11-24）。
    pub fn adjust_merge_col_width(
        &mut self,
        merge: MergeRect,
        delta: isize,
    ) -> Result<usize, ModelError> {
        let next = self.adjusted_merge_col_width(merge, delta);
        for col in merge.left..=merge.right {
            let _ = self.adjust_col_width(col, delta)?;
        }
        Ok(next)
    }

    /// 調列高（回傳新高）。
    pub fn adjust_row_height(&mut self, row: usize, delta: isize) -> Result<u16, ModelError> {
        let next = self.adjusted_row_height(row, delta)?;
        let _ = self.set_row_height(row, next);
        Ok(next)
    }

    /// 在 `at` 列前插入一列（`at` 上既有列下移；末列有格則拒絕防丟失）。
    ///
    /// 只搬格與列高；參照改寫由 `structural::apply` 負責，重算由提交接縫負責。
    /// 插入線切過合併區域（`top < at <= bottom`）時拒絕，活頁簿不留下任何改動。
    pub fn insert_row(&mut self, at: usize) -> Result<(), ModelError> {
        if at >= MAX_ROWS {
            return Err(ModelError::OutOfBounds { row: at, col: 0 });
        }
        if let Some(merge) = self.merge_cut(MergeAxis::Row, true, at) {
            return Err(ModelError::MergeCut(merge));
        }
        if let Some(merge) = self.merge_shift_crossing_freeze(MergeAxis::Row, true, at) {
            return Err(ModelError::FreezeCut(merge));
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
        if self.merge_shift_would_leave_grid(MergeAxis::Row, at) {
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
        self.shift_merges(MergeAxis::Row, true, at);
        Ok(())
    }

    /// 刪除 `at` 列（下方位址上移連貫；只搬格與列高）。
    ///
    /// 刪除線落在合併區域的列跨度內（`top <= at <= bottom`，含錨點列）時拒絕，
    /// 活頁簿不留下任何改動。
    pub fn delete_row(&mut self, at: usize) -> Result<(), ModelError> {
        if at >= MAX_ROWS {
            return Err(ModelError::OutOfBounds { row: at, col: 0 });
        }
        if let Some(merge) = self.merge_cut(MergeAxis::Row, false, at) {
            return Err(ModelError::MergeCut(merge));
        }
        if let Some(merge) = self.merge_shift_crossing_freeze(MergeAxis::Row, false, at) {
            return Err(ModelError::FreezeCut(merge));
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
        self.shift_merges(MergeAxis::Row, false, at);
        Ok(())
    }

    /// 在 `at` 欄前插入一欄。
    ///
    /// 插入線切過合併區域（`left < at <= right`）時拒絕，活頁簿不留下任何改動。
    pub fn insert_col(&mut self, at: usize) -> Result<(), ModelError> {
        if at >= MAX_COLS {
            return Err(ModelError::OutOfBounds { row: 0, col: at });
        }
        if let Some(merge) = self.merge_cut(MergeAxis::Col, true, at) {
            return Err(ModelError::MergeCut(merge));
        }
        if let Some(merge) = self.merge_shift_crossing_freeze(MergeAxis::Col, true, at) {
            return Err(ModelError::FreezeCut(merge));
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
        if self.merge_shift_would_leave_grid(MergeAxis::Col, at) {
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
        self.shift_merges(MergeAxis::Col, true, at);
        Ok(())
    }

    /// 刪除 `at` 欄。
    ///
    /// 刪除線落在合併區域的欄跨度內（`left <= at <= right`，含錨點欄）時拒絕，
    /// 活頁簿不留下任何改動。
    pub fn delete_col(&mut self, at: usize) -> Result<(), ModelError> {
        if at >= MAX_COLS {
            return Err(ModelError::OutOfBounds { row: 0, col: at });
        }
        if let Some(merge) = self.merge_cut(MergeAxis::Col, false, at) {
            return Err(ModelError::MergeCut(merge));
        }
        if let Some(merge) = self.merge_shift_crossing_freeze(MergeAxis::Col, false, at) {
            return Err(ModelError::FreezeCut(merge));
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
        self.shift_merges(MergeAxis::Col, false, at);
        Ok(())
    }

    /// 複製矩形（只存非空格，`top..=bottom`，`left..=right`）。
    ///
    /// 幾何（`rows`／`cols`）是完整矩形，貼上的尺寸規則照舊；內容只走訪
    /// 已用格，成本與矩形內的已用格成正比，不隨選取面積配置或走訪（#119）。
    pub fn copy_range(&self, top: usize, left: usize, bottom: usize, right: usize) -> Clipboard {
        let (t, b) = (top.min(bottom), top.max(bottom));
        let (l, r) = (left.min(right), left.max(right));
        let mut cells: HashMap<(usize, usize), Cell> = HashMap::new();
        for ((row, col), cell) in self.cells_in(t, l, b, r) {
            cells.insert((row - t, col - l), cell.clone());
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
    ///
    /// 只收集並移除矩形內的已用格，不逐座標走訪選取面積（#119）。
    pub fn clear_range(&mut self, top: usize, left: usize, bottom: usize, right: usize) {
        let (t, b) = (top.min(bottom), top.max(bottom));
        let (l, r) = (left.min(right), left.max(right));
        let used: Vec<(usize, usize)> = self
            .cells_in(t, l, b, r)
            .map(|((row, col), _)| (row, col))
            .collect();
        for key in used {
            self.cells.remove(&key);
        }
    }

    /// 貼上剪貼簿（左上對齊 `dst`；公式原文由 `app` 先用 `formula` 位移；超界格跳過）。
    ///
    /// 只落格與公式格簿記（快取值清空），不讀寫公式文字；重算由提交接縫負責。
    /// 目標矩形含任何覆蓋格時整次拒絕、不落任何格（#172 的模型兜底）——覆蓋格
    /// 永不寫入，`app` 會先以友善訊息擋下，這裡保證沒有別的路徑能繞過。
    /// 回傳實際落格 `(row, col)` 供 `app` 定位。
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
        // 落點矩形先夾到 grid；覆蓋格必在 grid 內，超界部分不含覆蓋格。
        let bottom = dst_row.saturating_add(clip.rows - 1).min(MAX_ROWS - 1);
        let right = dst_col.saturating_add(clip.cols - 1).min(MAX_COLS - 1);
        if let Some((row, col)) = self.first_covered_cell_in(dst_row, dst_col, bottom, right) {
            return Err(ModelError::CoveredCell { row, col });
        }
        let mut pasted: Vec<(usize, usize)> = Vec::new();
        for r in 0..clip.rows {
            for c in 0..clip.cols {
                let tr = dst_row + r;
                let tc = dst_col + c;
                if tr >= MAX_ROWS || tc >= MAX_COLS {
                    continue;
                }
                let mut cell = clip.cells.get(&(r, c)).cloned().unwrap_or_default();
                if cell.formula.is_some() {
                    cell.value = Value::Empty;
                }
                let _ = self.set(tr, tc, cell);
                pasted.push((tr, tc));
            }
        }
        Ok(pasted)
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
    pub fn sheet_index(&self, name: &str) -> Option<usize> {
        let lower = name.to_lowercase();
        self.sheets
            .iter()
            .position(|s| s.name.to_lowercase() == lower)
    }

    /// 新增工作表（名須合法且大小寫無關唯一；超 [`MAX_SHEETS`] 拒絕）。
    ///
    /// 回傳新表索引（尾端追加）。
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

    /// 工作表改名（Excel 規則：名稱合法、大小寫無關唯一；只驗證與設名）。
    ///
    /// 公式前綴改寫屬 `structural` 的職責；重算屬提交接縫的職責。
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
        self.sheets[index].name = new_name;
        Ok(())
    }

    /// 刪除工作表（末表不可刪；殘留公式由提交接縫重算為 `#REF!`）。
    pub fn remove_sheet(&mut self, index: usize) -> Result<(), ModelError> {
        if index >= self.sheets.len() {
            return Err(ModelError::OutOfBounds { row: index, col: 0 });
        }
        if self.sheets.len() <= 1 {
            return Err(ModelError::LastSheet);
        }
        self.sheets.remove(index);
        Ok(())
    }

    /// 工作表重排（`from` 移到 `to`；公式以表名參照故不改串，僅調序）。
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

    /// 全簿合併面積總和（格數）：[`MAX_MERGED_AREA`] 是對這個數字的上限。
    ///
    /// #169 的存檔上限與 #170 的建立上限會用到。
    pub(crate) fn merged_area_total(&self) -> usize {
        self.sheets.iter().map(Worksheet::merged_area).sum()
    }

    /// 建立合併（#170）：驗證、擴張吸收、全簿面積上限、清除覆蓋格都在這裡。
    ///
    /// `bounds` 是已正規化的選取矩形；單格是 no-op（回 `Ok(None)`，不寫入也
    /// 不入歷史），反向或超出 grid 是防禦性拒絕。新區域等於選取與所有相交區
    /// 域的聯集 bounding box（反覆到不動點），保證不重疊；面積上限以「全簿總
    /// 和 − 被吸收面積 + 新面積」判定，超過 [`MAX_MERGED_AREA`] 回
    /// [`ModelError::MergeTooLarge`] 且完全不改動（ADR-0038 §3）。
    ///
    /// 成功時移除被吸收的區域、清空新矩形內所有非錨點的非空格（回傳清除格
    /// 數），再加入新區域並維持排序。錨點保留原內容；覆蓋格清除走私有儲存，
    /// 不經過會拒絕覆蓋格寫入的 [`Worksheet::set`]。
    pub(crate) fn merge_selection(
        &mut self,
        sheet: usize,
        bounds: MergeRect,
    ) -> Result<Option<MergeApplied>, ModelError> {
        if bounds.top > bounds.bottom
            || bounds.left > bounds.right
            || bounds.bottom >= MAX_ROWS
            || bounds.right >= MAX_COLS
        {
            return Err(ModelError::InvalidMerge(bounds));
        }
        if bounds.top == bounds.bottom && bounds.left == bounds.right {
            return Ok(None);
        }
        let Some(worksheet) = self.sheets.get(sheet) else {
            return Err(ModelError::InvalidMerge(bounds));
        };
        // 擴張吸收：選取與所有相交區域的聯集，重複到不再擴張（固定點）。
        let rect = worksheet.expand_to_merges(bounds);
        // 合併不得跨過凍結分割線（#198）：既有區域都在同一側，吸收後仍同側；
        // 新區域本身跨線才拒絕。守門放在 model，直接呼叫也不漏。
        if rect.crosses_freeze(worksheet.frozen()) {
            return Err(ModelError::MergeCrossesFreeze(rect));
        }
        let absorbed: Vec<MergeRect> = worksheet
            .merges()
            .iter()
            .copied()
            .filter(|merge| merge.intersects(&rect))
            .collect();
        // 選取恰好就是一個既有區域（含被完全包住而擴張成同一區）：no-op。
        if absorbed.len() == 1 && absorbed[0] == rect {
            return Ok(None);
        }
        let absorbed_area: usize = absorbed.iter().map(MergeRect::area).sum();
        let total_after = self.merged_area_total() - absorbed_area + rect.area();
        if total_after > MAX_MERGED_AREA {
            return Err(ModelError::MergeTooLarge { area: total_after });
        }
        // 通過所有檢查才動狀態，拒絕路徑不留半套變更。
        let worksheet = self
            .sheets
            .get_mut(sheet)
            .expect("the sheet index was checked above");
        worksheet.merges.retain(|merge| !absorbed.contains(merge));
        let cleared = worksheet.clear_covered_cells(rect).cells;
        worksheet.merges.push(rect);
        worksheet.merges.sort_unstable();
        debug_assert!(
            worksheet
                .merges
                .windows(2)
                .all(|pair| !pair[0].intersects(&pair[1])),
            "authored merges never overlap"
        );
        Ok(Some(MergeApplied { rect, cleared }))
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

/// 內部剪貼簿：矩形幾何 + 非空格 + 來源左上（供參照偏移）。
///
/// `rows`／`cols` 是完整選取矩形，決定貼上的尺寸規則與積木排列；`cells`
/// 只保存非空格（相對來源左上的座標），所以複製大面積空白選取的成本與
/// 已用格成正比（#119）。空格仍佔矩形中的位置：貼上時照樣覆蓋目標。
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
    /// 非空格，鍵為相對來源左上的 `(row, col)`。
    cells: HashMap<(usize, usize), Cell>,
}

impl Clipboard {
    /// 是否為空（無內容不可貼）。
    ///
    /// 複製到的矩形即使全是空格，仍是可貼的剪貼簿：貼上會覆蓋目標
    /// （ADR-0021），所以只有零尺寸才算空。
    pub fn is_empty(&self) -> bool {
        self.rows == 0 || self.cols == 0
    }

    /// 非空格（相對來源左上），供公式位移等逐格改寫路徑使用。
    pub(crate) fn cells_mut(&mut self) -> impl Iterator<Item = &mut Cell> {
        self.cells.values_mut()
    }
}

/// 表名是否合法（Excel 規則：非空、禁 `[]:*?/\`）。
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

/// 領域錯誤（邊界 `thiserror` 風格，此處手寫以避開外部依賴）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelError {
    /// 超出 grid 上限。
    OutOfBounds { row: usize, col: usize },
    /// 超出工作表上限。
    TooManySheets,
    /// 非法表名。
    BadSheetName(String),
    /// 不可刪除最後一個工作表。
    LastSheet,
    /// 寫入合併區域的覆蓋格：內容只存在錨點（ADR-0038 §1、D5）。
    CoveredCell { row: usize, col: usize },
    /// 結構調整會切過合併區域：先取消合併（ADR-0038 §5、#173）。
    MergeCut(MergeRect),
    /// 建立合併的矩形本身無效（反向或超出 grid；單格是 no-op 不是錯誤）。
    InvalidMerge(MergeRect),
    /// 建立合併後的全簿面積會超過 [`MAX_MERGED_AREA`]（#170）。
    MergeTooLarge { area: usize },
    /// 凍結分割線會切開合併區域，或結構調整會把合併區域推過分割線（#198）。
    FreezeCut(MergeRect),
    /// 新合併區域會跨過凍結分割線（#198）。
    MergeCrossesFreeze(MergeRect),
}

impl fmt::Display for ModelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OutOfBounds { row, col } => write!(f, "位址超出範圍：列 {row} 欄 {col}"),
            Self::TooManySheets => write!(f, "工作表超過上限 {MAX_SHEETS}"),
            Self::BadSheetName(n) => write!(f, "非法工作表名：{n}"),
            Self::LastSheet => write!(f, "不可刪除最後一個工作表"),
            Self::CoveredCell { row, col } => write!(
                f,
                "格 {} 屬於合併區域；內容只存在錨點格",
                Address::new(0, *row, *col).to_a1()
            ),
            Self::MergeCut(merge) => {
                write!(f, "合併區域 {} 會被切過；先取消合併", merge.to_a1())
            }
            Self::InvalidMerge(merge) => write!(f, "合併區域 {} 無效", merge.to_a1()),
            Self::MergeTooLarge { area } => {
                write!(f, "合併後總面積 {area} 格超過上限 {MAX_MERGED_AREA} 格")
            }
            Self::FreezeCut(merge) => {
                write!(f, "凍結分割線會切開合併區域 {}", merge.to_a1())
            }
            Self::MergeCrossesFreeze(merge) => {
                write!(f, "合併不能跨過凍結分割線：{}", merge.to_a1())
            }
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
    fn address_space_is_the_excel_grid() {
        // #117／ADR-0024：位址空間 = Excel grid，最後一格是 XFD1048576。
        assert_eq!((MAX_ROWS, MAX_COLS), (1_048_576, 16_384));
        assert_eq!(
            Address::new(0, MAX_ROWS - 1, MAX_COLS - 1).to_a1(),
            "XFD1048576"
        );
        assert_eq!(col_name(MAX_COLS - 1), "XFD");

        let mut ws = Worksheet::new("Sheet1");
        let cell = Cell::from_input("corner");
        ws.set(MAX_ROWS - 1, MAX_COLS - 1, cell.clone())
            .expect("the last cell of the Excel grid must be writable");
        assert_eq!(ws.get(MAX_ROWS - 1, MAX_COLS - 1), cell);
    }

    #[test]
    fn set_out_of_bounds_is_rejected() {
        let mut ws = Worksheet::new("Sheet1");
        let cell = Cell {
            formula: Some("x".into()),
            value: Value::Text("x".into()),
            style: CellStyle {
                fill: None,
                font_colour: None,
                alignment: None,
            },
        };
        // 0-based 第 1,048,576 列／第 16,384 欄起拒絕。
        assert!(ws.set(1_048_576, 0, cell.clone()).is_err());
        assert!(ws.set(0, 16_384, cell.clone()).is_err());
        assert!(ws.set(MAX_ROWS, 0, cell.clone()).is_err());
        assert!(ws.set(0, MAX_COLS, cell).is_err());
    }

    #[test]
    fn used_range_is_absent_on_empty_sheet() {
        let ws = Worksheet::new("Sheet1");
        assert_eq!(ws.used_range(), None);
    }

    #[test]
    fn used_range_bounds_single_value_cell() {
        let mut ws = Worksheet::new("Sheet1");
        ws.set(2, 1, Cell::from_input("x")).unwrap();
        assert_eq!(ws.used_range(), Some((2, 1, 2, 1)));
    }

    #[test]
    fn used_range_covers_formula_only_cell() {
        let mut ws = Worksheet::new("Sheet1");
        ws.set(4, 27, Cell::from_input("=1+1")).unwrap();
        assert_eq!(ws.used_range(), Some((4, 27, 4, 27)));
    }

    #[test]
    fn used_range_ignores_column_width_and_row_height() {
        let mut ws = Worksheet::new("Sheet1");
        ws.set_col_width(200, 20).unwrap();
        ws.set_row_height(300, 5).unwrap();
        assert_eq!(ws.used_range(), None);
    }

    #[test]
    fn frozen_panes_are_counts_bounded_to_leave_a_scrollable_cell() {
        // #198：凍結是固定列數／欄數，每軸可獨立；至少留一列一欄可捲動，
        // 所以上限是 grid 上限 - 1。
        let mut ws = Worksheet::new("S");
        assert_eq!(ws.frozen(), FrozenPanes::NONE, "預設不凍結");

        ws.set_frozen(FrozenPanes::new(2, 3)).unwrap();
        assert_eq!(ws.frozen(), FrozenPanes::new(2, 3));
        ws.set_frozen(FrozenPanes::new(0, 3)).unwrap();
        assert_eq!(ws.frozen(), FrozenPanes::new(0, 3), "只凍結欄");

        assert!(
            ws.set_frozen(FrozenPanes::new(MAX_ROWS, 0)).is_err(),
            "不得吃掉整個可捲動區"
        );
        assert!(ws.set_frozen(FrozenPanes::new(0, MAX_COLS)).is_err());
        ws.set_frozen(FrozenPanes::new(MAX_ROWS - 1, MAX_COLS - 1))
            .unwrap();
        assert_eq!(ws.frozen(), FrozenPanes::new(MAX_ROWS - 1, MAX_COLS - 1));

        ws.set_frozen(FrozenPanes::NONE).unwrap();
        assert!(ws.frozen().is_empty(), "清除");
    }

    #[test]
    fn frozen_panes_survive_structural_changes() {
        // #198：分割線是固定列數／欄數，不隨內容移動；結構操作只搬格與尺寸。
        let mut ws = Worksheet::new("S");
        ws.set(5, 5, Cell::from_input("x")).unwrap();
        ws.set_frozen(FrozenPanes::new(2, 2)).unwrap();
        ws.insert_row(0).unwrap();
        ws.delete_col(0).unwrap();
        ws.insert_col(3).unwrap();
        ws.delete_row(0).unwrap();
        assert_eq!(ws.frozen(), FrozenPanes::new(2, 2));
    }

    #[test]
    fn used_range_shrinks_after_last_cell_cleared() {
        let mut ws = Worksheet::new("Sheet1");
        ws.set(1, 2, Cell::from_input("a")).unwrap();
        ws.set(9, 5, Cell::from_input("b")).unwrap();
        assert_eq!(ws.used_range(), Some((1, 2, 9, 5)));
        ws.set(9, 5, Cell::default()).unwrap();
        assert_eq!(ws.used_range(), Some((1, 2, 1, 2)));
        ws.set(1, 2, Cell::default()).unwrap();
        assert_eq!(ws.used_range(), None);
    }

    #[test]
    fn fill_is_file_content_and_fill_only_cells_are_kept() {
        // #200／ADR-0048：填色是 Cell 上的檔案內容；空值但有填色的格是合法的
        // 非預設格，`set` 不刪鍵，使用範圍也算。
        let fill = Fill::from_rgb(0xFFC7CE);
        assert_eq!(fill.to_string(), "#FFC7CE");
        assert_eq!(fill.rgb(), 0xFFC7CE);

        let mut ws = Worksheet::new("Sheet1");
        let tinted = Cell {
            formula: None,
            value: Value::Empty,
            style: CellStyle {
                fill: Some(fill),
                font_colour: None,
                alignment: None,
            },
        };
        assert!(!tinted.is_default(), "空值有填色不是預設格");
        ws.set(4, 2, tinted.clone()).unwrap();
        assert_eq!(ws.get(4, 2), tinted, "空值有填色必須留在稀疏格裡");
        assert_eq!(ws.used_range(), Some((4, 2, 4, 2)), "填色算使用範圍");

        // 填色是格的一部分：清掉填色（值本來就空）才回到預設並從稀疏格刪除。
        ws.set(4, 2, Cell::default()).unwrap();
        assert_eq!(ws.get(4, 2), Cell::default());
        assert_eq!(ws.used_range(), None, "沒有內容也沒有填色即空表");

        // PartialEq 含填色：同值不同填色是不同格。
        let plain = Cell::from_input("x");
        let mut colored = plain.clone();
        colored.style.fill = Some(fill);
        assert_ne!(plain, colored);
        assert_eq!(Cell::default().style.fill, None);
    }

    #[test]
    fn font_colour_is_file_content_and_font_only_cells_are_kept() {
        // #201／ADR-0049：字色是 Cell 上的檔案內容；空值但有字色的格是合法的
        // 非預設格，`set` 不刪鍵，使用範圍也算；`has_formula_or_value` 仍是
        // CSV／詞跳的安全閥。
        let colour = FontColour::from_rgb(0xC00000);
        assert_eq!(colour.to_string(), "#C00000");
        assert_eq!(colour.rgb(), 0xC00000);
        assert_eq!(
            FontColour::from_rgb(0xFFC0_0000).rgb(),
            0xC00000,
            "high bits are masked"
        );

        let mut ws = Worksheet::new("Sheet1");
        let coloured = Cell {
            formula: None,
            value: Value::Empty,
            style: CellStyle {
                fill: None,
                font_colour: Some(colour),
                alignment: None,
            },
        };
        assert!(!coloured.is_default(), "空值有字色不是預設格");
        assert!(
            !coloured.has_formula_or_value(),
            "只有字色的格在 CSV 眼中仍是空的"
        );
        ws.set(4, 2, coloured.clone()).unwrap();
        assert_eq!(ws.get(4, 2), coloured, "空值有字色必須留在稀疏格裡");
        assert_eq!(ws.used_range(), Some((4, 2, 4, 2)), "字色算使用範圍");

        ws.set(4, 2, Cell::default()).unwrap();
        assert_eq!(ws.get(4, 2), Cell::default());
        assert_eq!(ws.used_range(), None, "沒有內容也沒有字色即空表");

        // PartialEq 含字色：同值不同字色是不同格。
        let plain = Cell::from_input("x");
        let mut tinted = plain.clone();
        tinted.style.font_colour = Some(colour);
        assert_ne!(plain, tinted);
        assert_eq!(Cell::default().style.font_colour, None);
    }

    #[test]
    fn editable_text_ignores_fill_when_round_tripping_content() {
        // #200：有填色的文字型數字帶入 Insert 時仍要得到文字逃生口的原文，
        // 否則一確認就變成數字。填色不是內容，不影響自我一致檢查。
        let mut cell = Cell {
            formula: None,
            value: Value::Text("42".to_string()),
            style: CellStyle {
                fill: Some(Fill::from_rgb(0x00FF00)),
                font_colour: None,
                alignment: None,
            },
        };
        assert_eq!(cell.editable_text(), "'42");
        cell.style.fill = None;
        assert_eq!(cell.editable_text(), "'42", "填色不改變編輯文字");
    }

    #[test]
    fn model_has_no_sibling_dependency() {
        let src = include_str!("model.rs");
        for sibling in ["formula", "io", "ui", "vim", "config", "app", "structural"] {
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
                style: CellStyle {
                    fill: None,
                    font_colour: None,
                    alignment: None
                }
            }
        );
        assert_eq!(
            Cell::from_input("42"),
            Cell {
                formula: None,
                value: Value::Number(42.0),
                style: CellStyle {
                    fill: None,
                    font_colour: None,
                    alignment: None
                }
            }
        );
        assert_eq!(
            Cell::from_input("3.14"),
            Cell {
                formula: None,
                value: Value::Number(3.14),
                style: CellStyle {
                    fill: None,
                    font_colour: None,
                    alignment: None
                }
            }
        );
        assert_eq!(
            Cell::from_input("TRUE"),
            Cell {
                formula: None,
                value: Value::Bool(true),
                style: CellStyle {
                    fill: None,
                    font_colour: None,
                    alignment: None
                }
            }
        );
        assert_eq!(
            Cell::from_input("false"),
            Cell {
                formula: None,
                value: Value::Bool(false),
                style: CellStyle {
                    fill: None,
                    font_colour: None,
                    alignment: None
                }
            }
        );
        assert_eq!(
            Cell::from_input("2024-01-02"),
            Cell {
                formula: None,
                value: Value::Date("2024-01-02".to_string()),
                style: CellStyle {
                    fill: None,
                    font_colour: None,
                    alignment: None
                }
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
        // 公式以 = 起頭：存原文與空快取（重算屬提交接縫）。
        let f = Cell::from_input("=1+1");
        assert_eq!(f.formula, Some(Formula::new("=1+1")));
        assert_eq!(f.value, Value::Empty);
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
                    style: CellStyle {
                        fill: None,
                        font_colour: None,
                        alignment: None
                    }
                },
                "{s:?} must stay Text with LF"
            );
        }
        // 只有換行/空白仍是空儲存格（trim 後空）。
        assert_eq!(Cell::from_input("\n"), Cell::default());
        assert_eq!(Cell::from_input(" \n "), Cell::default());
        // `=` 起頭仍公式（含前導空白），快取空。
        let f = Cell::from_input("  =1+1");
        assert_eq!(f.formula, Some(Formula::new("=1+1")));
        assert_eq!(f.value, Value::Empty);
    }

    #[test]
    fn from_input_quote_prefix_forces_verbatim_text() {
        // #88：`'` 前綴先於公式/布林/數字/日期分類，去掉後整串原樣存成文字。
        for (input, want) in [
            ("'12345678901234567890", "12345678901234567890"),
            ("'=A1", "=A1"),
            ("'TRUE", "TRUE"),
            ("'2024-01-01", "2024-01-01"),
            ("'00123", "00123"),
            ("' 123 ", " 123 "),
            ("'a\nb", "a\nb"),
        ] {
            assert_eq!(
                Cell::from_input(input),
                Cell {
                    formula: None,
                    value: Value::Text(want.to_string()),
                    style: CellStyle {
                        fill: None,
                        font_colour: None,
                        alignment: None
                    }
                },
                "{input:?} must keep the post-quote content as verbatim text"
            );
        }
    }

    #[test]
    fn from_input_lone_quote_is_empty_cell() {
        // #88：`'` 之後為空 → 空儲存格（不是空字串文字值）。
        assert_eq!(Cell::from_input("'"), Cell::default());
    }

    #[test]
    fn from_field_accepts_spellings_without_display_equality() {
        // #121（ADR-0026）：拼法不阻擋型別；只有前導零、精度與公式留文字。
        for (field, want) in [
            ("6.00", Value::Number(6.0)),
            ("1.50", Value::Number(1.5)),
            ("1e5", Value::Number(100000.0)),
            ("+42", Value::Number(42.0)),
            (".5", Value::Number(0.5)),
            ("5.", Value::Number(5.0)),
            (" 42 ", Value::Number(42.0)),
            ("42", Value::Number(42.0)),
            ("true", Value::Bool(true)),
            ("TRUE", Value::Bool(true)),
            ("tRuE", Value::Bool(true)),
            ("false", Value::Bool(false)),
            ("2024-01-02", Value::Date("2024-01-02".to_string())),
            ("2024-01-02 ", Value::Date("2024-01-02".to_string())),
            // 前導零守門只針對數值；補零年份的日期仍是日期。
            ("0001-01-01", Value::Date("0001-01-01".to_string())),
        ] {
            assert_eq!(Cell::from_field(field).value, want, "field {field:?}");
        }
        assert_eq!(Cell::from_field("   "), Cell::default());
        assert_eq!(Cell::from_field(""), Cell::default());
    }

    #[test]
    fn from_field_keeps_redundant_leading_zeros_as_text() {
        // #121（ADR-0026）：整數部分長度 ≥ 2 且以 0 開頭是識別碼，原樣留文字。
        for field in ["00123", "00.5", "-007", "00", "+00123", " 00123 "] {
            assert_eq!(
                Cell::from_field(field),
                Cell {
                    formula: None,
                    value: Value::Text(field.to_string()),
                    style: CellStyle {
                        fill: None,
                        font_colour: None,
                        alignment: None
                    }
                },
                "field {field:?} must stay verbatim text"
            );
        }
        // 只有一個 0 的整數部分不是多餘前導零。
        for (field, want) in [
            ("0", Value::Number(0.0)),
            ("0.5", Value::Number(0.5)),
            ("0e5", Value::Number(0.0)),
            (".5", Value::Number(0.5)),
            ("1e5", Value::Number(100000.0)),
        ] {
            assert_eq!(Cell::from_field(field).value, want, "field {field:?}");
        }
    }

    #[test]
    fn from_field_keeps_more_than_15_significant_digits_as_text() {
        // #121（ADR-0026）：沿用鍵入精度門檻，不另寫一套。
        for field in [
            "12345678901234567890",
            "1000000000000000",
            "10000000000000000000",
        ] {
            assert_eq!(
                Cell::from_field(field),
                Cell {
                    formula: None,
                    value: Value::Text(field.to_string()),
                    style: CellStyle {
                        fill: None,
                        font_colour: None,
                        alignment: None
                    }
                },
                "field {field:?} must stay verbatim text"
            );
        }
    }

    #[test]
    fn from_field_never_creates_formula_cells() {
        // #121（ADR-0026）：`=` 起頭是 CSV injection，永不變公式格、原樣留文字。
        for field in ["=SUM(A1:A3)", " =SUM(A1:A3)"] {
            let cell = Cell::from_field(field);
            assert_eq!(cell.formula, None, "field {field:?} must not be a formula");
            assert_eq!(cell.value, Value::Text(field.to_string()));
        }
    }

    #[test]
    fn from_field_keeps_quote_as_data() {
        // #121（ADR-0026）：`'` 是鍵入語法，CSV 欄位裡是資料，不剝前綴。
        for field in ["'123", "'", "'=A1", "' 123 "] {
            assert_eq!(
                Cell::from_field(field),
                Cell {
                    formula: None,
                    value: Value::Text(field.to_string()),
                    style: CellStyle {
                        fill: None,
                        font_colour: None,
                        alignment: None
                    }
                },
                "field {field:?} must keep its quote"
            );
        }
    }

    #[test]
    fn from_input_still_accepts_typed_leading_zeros() {
        // #121：鍵入分類不受欄位分類影響；手打 `00123` 仍是數字 123。
        assert_eq!(Cell::from_input("00123").value, Value::Number(123.0));
        assert_eq!(Cell::from_input("6.00").value, Value::Number(6.0));
    }

    #[test]
    fn editable_text_prefers_formula_then_display() {
        let mut c = Cell {
            formula: Some(Formula::new("=1+1")),
            value: Value::Number(2.0),
            style: CellStyle {
                fill: None,
                font_colour: None,
                alignment: None,
            },
        };
        assert_eq!(c.editable_text(), "=1+1");
        c = Cell {
            formula: None,
            value: Value::Number(42.0),
            style: CellStyle {
                fill: None,
                font_colour: None,
                alignment: None,
            },
        };
        assert_eq!(c.editable_text(), "42");
        c = Cell {
            formula: None,
            value: Value::Bool(true),
            style: CellStyle {
                fill: None,
                font_colour: None,
                alignment: None,
            },
        };
        assert_eq!(c.editable_text(), "TRUE");
        c = Cell {
            formula: None,
            value: Value::Text("a\nb".to_string()),
            style: CellStyle {
                fill: None,
                font_colour: None,
                alignment: None,
            },
        };
        assert_eq!(c.editable_text(), "a\nb");
        assert_eq!(Cell::default().editable_text(), "");
    }

    #[test]
    fn editable_text_quotes_text_that_would_reclassify() {
        // #89：自我一致檢查——原樣重建會變、加引號重建與原格相同才補；
        // 一般文字原樣就重建得回，不補。
        for (text, want) in [
            ("12345678901234567890", "'12345678901234567890"),
            ("00123", "'00123"),
            ("TRUE", "'TRUE"),
            ("2024-01-01", "'2024-01-01"),
            ("=A1", "'=A1"),
            (" 42 ", "' 42 "),
        ] {
            let cell = Cell {
                formula: None,
                value: Value::Text(text.to_string()),
                style: CellStyle {
                    fill: None,
                    font_colour: None,
                    alignment: None,
                },
            };
            assert_eq!(cell.editable_text(), want, "{text:?}");
        }
        for text in ["abc", "a\nb", "  abc  "] {
            let cell = Cell {
                formula: None,
                value: Value::Text(text.to_string()),
                style: CellStyle {
                    fill: None,
                    font_colour: None,
                    alignment: None,
                },
            };
            assert_eq!(cell.editable_text(), text, "{text:?} must not quote");
        }
    }

    #[test]
    fn insert_delete_row_moves_cells_and_heights() {
        // primitive 只搬格與列高；公式原文不改寫（`structural` 擁有改寫）。
        let mut ws = Worksheet::new("Sheet1");
        ws.set(0, 0, Cell::from_input("top")).unwrap();
        ws.set(1, 0, Cell::from_input("=A1")).unwrap();
        ws.set_row_height(1, 3).unwrap();
        ws.insert_row(0).unwrap();
        assert_eq!(ws.get(1, 0).value, Value::Text("top".to_string()));
        assert_eq!(ws.get(2, 0).formula, Some(Formula::new("=A1".to_string())));
        assert_eq!(ws.row_height(2), 3);
        ws.delete_row(0).unwrap();
        assert_eq!(ws.get(0, 0).value, Value::Text("top".to_string()));
        assert_eq!(ws.get(1, 0).formula, Some(Formula::new("=A1".to_string())));
        assert_eq!(ws.row_height(1), 3);
    }

    #[test]
    fn insert_delete_col_moves_cells_and_widths() {
        let mut ws = Worksheet::new("Sheet1");
        ws.set(0, 0, Cell::from_input("L")).unwrap();
        ws.set(0, 1, Cell::from_input("=A1")).unwrap();
        ws.set_col_width(1, 20).unwrap();
        ws.insert_col(0).unwrap();
        assert_eq!(ws.get(0, 1).value, Value::Text("L".to_string()));
        // 公式原文原樣搬移（改寫由 `structural` 負責）。
        assert_eq!(ws.get(0, 2).formula, Some(Formula::new("=A1".to_string())));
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
    fn adjusted_sizes_query_clamps_without_mutating() {
        let mut ws = Worksheet::new("S");
        // 查詢不寫入：回傳下一次調整後的值，存量維持。
        assert_eq!(ws.adjusted_col_width(0, 1).unwrap(), DEFAULT_COL_WIDTH + 1);
        assert_eq!(ws.col_width(0), DEFAULT_COL_WIDTH);
        assert_eq!(ws.adjusted_col_width(0, -100).unwrap(), MIN_COL_WIDTH);
        assert_eq!(ws.col_width(0), DEFAULT_COL_WIDTH);
        assert!(ws.adjusted_col_width(MAX_COLS, 1).is_err());

        assert_eq!(
            ws.adjusted_row_height(0, 1).unwrap(),
            DEFAULT_ROW_HEIGHT + 1
        );
        assert_eq!(ws.row_height(0), DEFAULT_ROW_HEIGHT);
        assert_eq!(ws.adjusted_row_height(0, 100).unwrap(), MAX_ROW_HEIGHT);
        assert_eq!(ws.adjusted_row_height(0, -100).unwrap(), MIN_ROW_HEIGHT);
        assert!(ws.adjusted_row_height(MAX_ROWS, 1).is_err());

        // 與 adjust 的實際結果一致（既有存量加 delta）。
        ws.set_col_width(2, 8).unwrap();
        assert_eq!(ws.adjusted_col_width(2, 1).unwrap(), 9);
        assert_eq!(ws.col_width(2), 8);
        ws.set_row_height(3, 4).unwrap();
        assert_eq!(ws.adjusted_row_height(3, -1).unwrap(), 3);
        assert_eq!(ws.row_height(3), 4);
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
    fn merged_col_width_steps_every_column_and_clamps_at_the_floor() {
        // ADR-0038 修訂（2026-11-24）：合併區域的欄寬以「每欄各 ±1」分攤，
        // 預覽與實際套用走同一個夾取規則。
        let mut ws = Worksheet::new("S");
        let merge = MergeRect::new(0, 0, 0, 2);
        ws.set_col_width(1, MIN_COL_WIDTH).unwrap();

        // 12 + 4 + 12 = 28；各加一：13 + 5 + 13 = 31。
        assert_eq!(ws.adjusted_merge_col_width(merge, 1), 31);
        assert_eq!(
            ws.col_width(0),
            DEFAULT_COL_WIDTH,
            "the query writes nothing"
        );
        assert_eq!(ws.adjust_merge_col_width(merge, 1).unwrap(), 31);
        assert_eq!(ws.col_width(0), 13);
        assert_eq!(ws.col_width(1), 5);
        assert_eq!(ws.col_width(2), 13);

        // 減一百：每欄各自夾到 4，總寬 12。
        assert_eq!(ws.adjust_merge_col_width(merge, -100).unwrap(), 12);
        assert_eq!(ws.col_width(0), MIN_COL_WIDTH);
        assert_eq!(ws.col_width(1), MIN_COL_WIDTH);
        assert_eq!(ws.col_width(2), MIN_COL_WIDTH);
    }

    #[test]
    fn copy_range_over_huge_rectangle_stores_only_used_cells() {
        // #119：整欄選取到第 1,048,576 列時，剪貼簿幾何仍是完整選取，但只
        // 保存矩形內的非空格（成本與已用格成正比，不隨選取面積配置）。
        let mut ws = Worksheet::new("Sheet1");
        ws.set(0, 0, Cell::from_input("top")).unwrap();
        ws.set(MAX_ROWS - 1, 0, Cell::from_input("bottom")).unwrap();
        ws.set(5, 1, Cell::from_input("outside")).unwrap();

        let clip = ws.copy_range(0, 0, MAX_ROWS - 1, 0);

        assert_eq!((clip.src_row, clip.src_col), (0, 0));
        assert_eq!((clip.rows, clip.cols), (MAX_ROWS, 1));
        assert_eq!(
            clip.cells.len(),
            2,
            "only the two non-empty cells inside the rectangle are stored"
        );
    }

    #[test]
    fn clipboard_of_a_blank_rectangle_is_still_pastable() {
        // #119：稀疏存放不得讓「複製空白矩形」變成空剪貼簿；貼上仍要覆蓋
        // 目標（ADR-0021 的空格覆蓋語義）。
        let ws = Worksheet::new("Sheet1");
        let clip = ws.copy_range(3, 4, 3, 5);

        assert_eq!((clip.rows, clip.cols), (1, 2));
        assert_eq!(clip.cells.len(), 0, "a blank rectangle stores no cells");
        assert!(
            !clip.is_empty(),
            "a copied blank rectangle can still be pasted"
        );
    }

    #[test]
    fn paste_blank_rectangle_still_erases_targets_and_counts_landed_cells() {
        // #119：稀疏剪貼簿保留「空格覆蓋目標」：空白 1x2 貼到有內容的目標
        // 兩格都清空，回傳的落格清單仍包含空格（`已貼上 N 格` 的計數來源）。
        let mut ws = Worksheet::new("Sheet1");
        ws.set(4, 4, Cell::from_input("old1")).unwrap();
        ws.set(4, 5, Cell::from_input("old2")).unwrap();
        let clip = ws.copy_range(0, 0, 0, 1);

        let landed = ws.paste_clipboard(4, 4, &clip).unwrap();

        assert_eq!(landed, vec![(4, 4), (4, 5)]);
        assert_eq!(ws.get(4, 4), Cell::default());
        assert_eq!(ws.get(4, 5), Cell::default());
    }

    #[test]
    fn clear_range_over_huge_rectangle_removes_only_used_cells_inside() {
        // #119：整欄清除只動矩形內的已用格，矩形外的內容不動；不依面積鋪格。
        let mut ws = Worksheet::new("Sheet1");
        ws.set(0, 0, Cell::from_input("top")).unwrap();
        ws.set(700_000, 0, Cell::from_input("middle")).unwrap();
        ws.set(MAX_ROWS - 1, 0, Cell::from_input("bottom")).unwrap();
        ws.set(5, 1, Cell::from_input("outside")).unwrap();

        ws.clear_range(0, 0, MAX_ROWS - 1, 0);

        assert_eq!(ws.get(0, 0), Cell::default());
        assert_eq!(ws.get(700_000, 0), Cell::default());
        assert_eq!(ws.get(MAX_ROWS - 1, 0), Cell::default());
        assert_eq!(
            ws.get(5, 1),
            Cell::from_input("outside"),
            "cells outside the rectangle stay"
        );
        assert_eq!(ws.iter_cells().count(), 1, "only the outside cell remains");
    }

    #[test]
    fn cells_in_visits_only_used_cells_inside_inclusive_bounds() {
        let mut ws = Worksheet::new("Sheet1");
        ws.set(1, 1, Cell::from_input("a")).unwrap();
        ws.set(1, 4, Cell::from_input("b")).unwrap();
        ws.set(3, 3, Cell::from_input("c")).unwrap();
        ws.set(5, 1, Cell::from_input("d")).unwrap();

        let mut inside: Vec<(usize, usize)> = ws
            .cells_in(1, 1, 3, 3)
            .map(|((row, col), _)| (row, col))
            .collect();
        inside.sort_unstable();
        assert_eq!(
            inside,
            vec![(1, 1), (3, 3)],
            "all four edges are inclusive; cells outside the rectangle are skipped"
        );
        assert_eq!(
            ws.cells_in(0, 0, 0, 0).count(),
            0,
            "a blank rectangle yields no cells without walking its area"
        );
    }

    #[test]
    fn paste_clipboard_places_cells_without_rewriting_formulas() {
        // 只落格：公式原文原樣、快取清空（位移與重算由 `app`／接縫負責）。
        let mut ws = Worksheet::new("Sheet1");
        ws.set(0, 0, Cell::from_input("1")).unwrap();
        ws.set(0, 1, Cell::from_input("=A1")).unwrap();
        let clip = ws.copy_range(0, 0, 0, 1);
        let pasted = ws.paste_clipboard(2, 2, &clip).unwrap();
        assert_eq!(pasted, vec![(2, 2), (2, 3)]);
        assert_eq!(ws.get(2, 2).value, Value::Number(1.0));
        let formula_cell = ws.get(2, 3);
        assert_eq!(formula_cell.formula, Some(Formula::new("=A1".to_string())));
        assert_eq!(formula_cell.value, Value::Empty);
    }

    #[test]
    fn paste_clipboard_treats_any_stored_formula_as_formula() {
        // `Some` 就是公式格：model 不檢查原文開頭，也不讀公式文字。
        let mut ws = Worksheet::new("Sheet1");
        ws.set(
            0,
            0,
            Cell {
                formula: Some(Formula::new("A1")),
                value: Value::Number(1.0),
                style: CellStyle {
                    fill: None,
                    font_colour: None,
                    alignment: None,
                },
            },
        )
        .unwrap();
        let clip = ws.copy_range(0, 0, 0, 0);
        ws.paste_clipboard(2, 2, &clip).unwrap();
        let pasted = ws.get(2, 2);
        assert_eq!(pasted.formula, Some(Formula::new("A1")));
        assert_eq!(pasted.value, Value::Empty);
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
    fn rename_sheet_validates_without_touching_formulas() {
        let mut wb = Workbook::new();
        wb.add_sheet("Data").unwrap();
        wb.sheets[1]
            .set(0, 0, Cell::from_input("=Sheet1!A1"))
            .unwrap();
        // 只驗證與設名：公式文字不是 model 的事。
        wb.rename_sheet(0, "Main").unwrap();
        assert_eq!(wb.sheets[0].name, "Main");
        assert_eq!(
            wb.sheets[1].get(0, 0).formula,
            Some(Formula::new("=Sheet1!A1".to_string())),
            "model 不改寫公式文字"
        );
        assert_eq!(
            wb.rename_sheet(1, "main"),
            Err(ModelError::BadSheetName("main".into()))
        );
        assert_eq!(wb.sheets[1].name, "Data");
    }

    // ---- 合併區域（#168） ----

    #[test]
    fn merge_rect_reports_geometry() {
        let rect = MergeRect::new(1, 2, 3, 5);
        assert_eq!(rect.area(), 12, "3 rows by 4 columns");
        assert_eq!(rect.anchor(), (1, 2), "the anchor is the top-left cell");
        assert_eq!(rect.to_a1(), "C2:F4");
        assert!(rect.contains(1, 2));
        assert!(rect.contains(3, 5));
        assert!(!rect.contains(0, 2));
        assert!(!rect.contains(4, 5));
        assert!(!rect.contains(1, 6));

        let a = MergeRect::new(0, 0, 1, 1);
        assert!(a.intersects(&MergeRect::new(1, 1, 2, 2)), "corner contact");
        assert!(!a.intersects(&MergeRect::new(2, 0, 3, 1)), "one row apart");
        assert!(!a.intersects(&MergeRect::new(0, 2, 1, 3)), "one col apart");
        assert!(a.intersects(&a.clone()));
    }

    #[test]
    fn merge_rect_reports_column_overlap() {
        let rect = MergeRect::new(2, 1, 4, 3);
        assert!(rect.intersects_columns(3, 5), "shares column 3");
        assert!(rect.intersects_columns(0, 1), "shares column 1");
        assert!(!rect.intersects_columns(4, 9), "one column right");
        assert!(!rect.intersects_columns(0, 0), "one column left");
    }

    #[test]
    fn expand_columns_to_merges_reaches_a_column_fixed_point() {
        let mut ws = Worksheet::new("s");
        ws.apply_load_merges([
            MergeRect::new(0, 0, 0, 2),
            MergeRect::new(1, 1, 1, 3),
            MergeRect::new(2, 6, 2, 8),
        ]);
        // D 先接上 B:D，再經共用的 B/C 欄接上 A:C。
        assert_eq!(ws.expand_columns_to_merges(3, 3), (0, 3));
        assert_eq!(ws.expand_columns_to_merges(5, 5), (5, 5), "no merge");
        assert_eq!(ws.expand_columns_to_merges(8, 8), (6, 8));
        // 已涵蓋相交合併的每一欄：原樣返回。
        assert_eq!(ws.expand_columns_to_merges(0, 3), (0, 3));
        assert_eq!(ws.expand_columns_to_merges(4, 9), (4, 9));

        // 目標同時被左、右兩個區塊擴張。
        let mut both = Worksheet::new("s");
        both.apply_load_merges([MergeRect::new(0, 4, 1, 5), MergeRect::new(0, 7, 1, 9)]);
        assert_eq!(both.expand_columns_to_merges(5, 7), (4, 9));

        // 相鄰的單欄區域不因邊界接觸而併成一塊：目標只納入真正共欄的區塊。
        let mut adjacent = Worksheet::new("s");
        adjacent.apply_load_merges([
            MergeRect::new(0, 0, 1, 0),
            MergeRect::new(0, 1, 1, 1),
            MergeRect::new(0, 2, 0, 3),
        ]);
        assert_eq!(
            adjacent.expand_columns_to_merges(3, 3),
            (2, 3),
            "adjacent column regions are separate blocks"
        );
    }

    #[test]
    fn merge_rect_validity_is_in_grid_non_single() {
        assert!(MergeRect::new(0, 0, 0, 1).is_valid());
        assert!(MergeRect::new(0, 0, 1, 0).is_valid());
        assert!(
            MergeRect::new(0, 0, MAX_ROWS - 1, MAX_COLS - 1).is_valid(),
            "the whole grid is in bounds"
        );
        assert!(!MergeRect::new(0, 0, 0, 0).is_valid(), "single cell");
        assert!(!MergeRect::new(2, 0, 1, 0).is_valid(), "reversed rows");
        assert!(!MergeRect::new(0, 2, 0, 1).is_valid(), "reversed columns");
        assert!(
            !MergeRect::new(0, MAX_COLS - 1, 0, MAX_COLS).is_valid(),
            "one column past XFD"
        );
        assert!(
            !MergeRect::new(MAX_ROWS - 1, 0, MAX_ROWS, 0).is_valid(),
            "one row past the last row"
        );
    }

    #[test]
    fn applied_merges_answer_queries_and_reject_covered_writes() {
        let mut ws = Worksheet::new("S");
        ws.set(0, 0, Cell::from_input("title")).unwrap();
        assert_eq!(ws.merges(), &[]);

        let rect = MergeRect::new(0, 0, 0, 2);
        ws.apply_load_merges([rect]);
        assert_eq!(ws.merges(), &[rect]);
        assert_eq!(ws.merge_at(0, 1), Some(rect));
        assert_eq!(ws.merge_at(0, 3), None, "outside the region");
        assert_eq!(ws.merge_at(1, 1), None, "one row below the region");
        assert!(ws.is_covered(0, 1), "B1 is covered by the region");
        assert!(!ws.is_covered(0, 0), "the anchor is not covered");
        assert!(!ws.is_covered(0, 3));
        assert_eq!(
            ws.set(0, 1, Cell::from_input("lost")),
            Err(ModelError::CoveredCell { row: 0, col: 1 }),
            "writing a covered cell is rejected"
        );
        assert_eq!(
            ws.set(0, 2, Cell::default()),
            Err(ModelError::CoveredCell { row: 0, col: 2 }),
            "clearing a covered cell is rejected too"
        );
        ws.set(0, 0, Cell::from_input("new")).unwrap();
        assert_eq!(
            ws.get(0, 0).value,
            Value::Text("new".to_string()),
            "the anchor stays writable"
        );
    }

    #[test]
    fn apply_load_merges_clears_covered_cells_and_counts_them() {
        let mut ws = Worksheet::new("S");
        ws.set(0, 0, Cell::from_input("anchor")).unwrap();
        ws.set(0, 1, Cell::from_input("b")).unwrap();
        ws.set(0, 2, Cell::from_input("c")).unwrap();
        ws.set(1, 1, Cell::from_input("outside")).unwrap();

        let counts = ws.apply_load_merges([MergeRect::new(0, 0, 0, 2)]);
        assert_eq!(counts.covered_values, 2, "two covered values are discarded");
        assert_eq!(
            ws.get(0, 0).value,
            Value::Text("anchor".to_string()),
            "the anchor keeps its content"
        );
        assert_eq!(ws.get(0, 1), Cell::default());
        assert_eq!(ws.get(0, 2), Cell::default());
        assert_eq!(
            ws.get(1, 1).value,
            Value::Text("outside".to_string()),
            "cells outside the region are untouched"
        );
    }

    #[test]
    fn apply_load_merges_counts_every_drop_reason() {
        // #174：套用時逐筆分類，不讓任何一種降級靜默。90,000 格先套用，
        // 剩 10,000 格預算；20,000 格區域因此總量超過，2,000 格區域仍可塞進
        // 剩下的預算（跳過超量的一筆，不停止套用）。
        let mut ws = Worksheet::new("S");
        let first = MergeRect::new(0, 0, 899, 99); // 90,000 cells
        let over_total = MergeRect::new(1000, 0, 1199, 99); // 20,000 cells
        let oversized = MergeRect::new(2000, 0, 2999, 100); // 101,000 cells
        let fits = MergeRect::new(1200, 0, 1219, 99); // 2,000 cells
        ws.set(899, 50, Cell::from_input("covered")).unwrap();
        ws.set(1100, 50, Cell::from_input("kept")).unwrap();

        let counts = ws.apply_load_merges([
            first,
            MergeRect::new(0, 0, 0, 0),                   // single cell
            MergeRect::new(1, 1, 0, 1),                   // reversed rows
            MergeRect::new(0, MAX_COLS - 1, 0, MAX_COLS), // out of grid
            MergeRect::new(0, 99, 0, 100),                // 與 first 在 col 99 重疊
            oversized,
            over_total,
            fits,
        ]);

        assert_eq!(counts.invalid, 3, "single cell, reversed and out of grid");
        assert_eq!(counts.overlap, 1, "the later overlapping region is dropped");
        assert_eq!(counts.oversized, 1, "one region above the area cap");
        assert_eq!(counts.over_total, 1, "one region over the remaining budget");
        assert_eq!(counts.covered_values, 1, "one covered value is discarded");
        assert_eq!(
            ws.merges(),
            &[first, fits],
            "file order applies first and keeps trying later smaller regions"
        );
        assert_eq!(ws.merged_area(), 92_000);
        assert_eq!(ws.get(899, 50), Cell::default(), "covered value cleared");
        assert_eq!(
            ws.get(1100, 50).value,
            Value::Text("kept".to_string()),
            "a dropped region must not clear its cells"
        );
    }

    #[test]
    fn covered_fill_only_cells_are_dropped_without_counting_a_value() {
        // #200：空值有填色的覆蓋格隨合併移除（它不屬於錨點），但沒有值可
        // 丟，載入摘要不能報「覆蓋格值丟棄」。
        let mut ws = Worksheet::new("S");
        ws.set(0, 0, Cell::from_input("anchor")).unwrap();
        ws.set(
            0,
            1,
            Cell {
                style: CellStyle {
                    font_colour: None,
                    fill: Some(Fill::from_rgb(0xFFEB9C)),
                    alignment: None,
                },
                ..Cell::default()
            },
        )
        .unwrap();

        let counts = ws.apply_load_merges([MergeRect::new(0, 0, 0, 2)]);
        assert_eq!(counts.covered_values, 0, "no value was under the region");
        assert_eq!(
            ws.get(0, 1),
            Cell::default(),
            "the covered fill-only cell is dropped"
        );
        assert_eq!(
            ws.get(0, 0).value,
            Value::Text("anchor".to_string()),
            "the anchor keeps its content"
        );
    }

    #[test]
    fn apply_load_merges_within_shares_a_workbook_budget() {
        // #174：`assemble` 把全簿剩餘面積當預算傳進來；這張表不能自己重算
        // 上限。3 + 3 格、預算 5：第一筆套用，第二筆總量超過。
        let mut ws = Worksheet::new("S");
        let first = MergeRect::new(0, 0, 0, 2);
        let counts = ws.apply_load_merges_within([first, MergeRect::new(1, 0, 1, 2)], 5);
        assert_eq!(counts.over_total, 1);
        assert_eq!(counts.covered_values, 0);
        assert_eq!(ws.merges(), &[first]);
        assert_eq!(ws.merged_area(), 3);
    }

    #[test]
    fn apply_load_merges_drops_invalid_and_overlapping_in_file_order() {
        let mut ws = Worksheet::new("S");
        let first = MergeRect::new(0, 0, 0, 2);
        let vertical = MergeRect::new(0, 4, 1, 4);
        ws.apply_load_merges([
            first,
            MergeRect::new(0, 2, 0, 3), // overlaps `first` at C1
            MergeRect::new(0, 0, 0, 0), // single cell
            MergeRect::new(1, 1, 0, 1), // reversed rows
            MergeRect::new(0, MAX_COLS - 1, 0, MAX_COLS), // out of grid
            vertical,
        ]);
        assert_eq!(
            ws.merges(),
            &[first, vertical],
            "file order decides overlaps; only valid regions are stored"
        );
        assert!(ws.merge_at(0, 2).is_some(), "the first region keeps C1");
        assert!(ws.merge_at(0, 3).is_none(), "the later region was dropped");
    }

    #[test]
    fn apply_load_merges_keeps_the_storage_sorted() {
        let mut ws = Worksheet::new("S");
        ws.apply_load_merges([
            MergeRect::new(2, 0, 2, 1),
            MergeRect::new(0, 5, 0, 6),
            MergeRect::new(0, 1, 0, 2),
        ]);
        assert_eq!(
            ws.merges(),
            &[
                MergeRect::new(0, 1, 0, 2),
                MergeRect::new(0, 5, 0, 6),
                MergeRect::new(2, 0, 2, 1),
            ],
            "merges() is sorted by (top, left, bottom, right)"
        );
    }

    #[test]
    fn used_range_covers_merge_rectangles_even_with_an_empty_anchor() {
        let mut ws = Worksheet::new("S");
        assert_eq!(ws.used_range(), None);
        ws.apply_load_merges([MergeRect::new(3, 2, 4, 5)]);
        assert_eq!(
            ws.used_range(),
            Some((3, 2, 4, 5)),
            "an empty anchor still contributes the whole rectangle"
        );

        ws.set(9, 0, Cell::from_input("x")).unwrap();
        assert_eq!(
            ws.used_range(),
            Some((3, 0, 9, 5)),
            "cell bounds and merge bounds share one rectangle"
        );

        ws.set(9, 0, Cell::default()).unwrap();
        ws.set_row_height(0, 7).unwrap();
        assert_eq!(
            ws.used_range(),
            Some((3, 2, 4, 5)),
            "widths and heights are not used range"
        );
    }

    #[test]
    fn workbook_merged_area_total_sums_every_sheet() {
        let mut wb = Workbook::new();
        wb.sheets[0].apply_load_merges([MergeRect::new(0, 0, 0, 2)]);
        assert_eq!(wb.sheets[0].merged_area(), 3);
        assert_eq!(wb.merged_area_total(), 3);
        wb.add_sheet("Data").unwrap();
        wb.sheets[1].apply_load_merges([MergeRect::new(1, 1, 2, 2)]);
        assert_eq!(wb.sheets[1].merged_area(), 4);
        assert_eq!(wb.merged_area_total(), 7, "the cap is a whole-workbook sum");
        assert_eq!(
            MAX_MERGED_AREA, 100_000,
            "the cap is 100,000 cells per workbook"
        );
    }

    // ---- 合併建立與取消（#170） ----

    #[test]
    fn merge_selection_absorbs_touching_regions_and_clears_non_anchor_cells() {
        let mut wb = Workbook::new();
        // A1:B1 與 C2:D2 兩個既有區域；B1:C2 的選取把兩者吸收成 A1:D2。
        wb.sheets[0].apply_load_merges([
            MergeRect::new(0, 0, 0, 1),
            MergeRect::new(1, 2, 1, 3),
            MergeRect::new(3, 5, 3, 6),
        ]);
        wb.sheets[0].set(0, 0, Cell::from_input("title")).unwrap();
        wb.sheets[0].set(0, 2, Cell::from_input("c1")).unwrap();
        wb.sheets[0].set(1, 1, Cell::from_input("b2")).unwrap();
        // (1,2) 是 C2:D2 的錨點，仍是可寫格。
        wb.sheets[0]
            .set(1, 2, Cell::from_input("absorbed anchor"))
            .unwrap();

        let applied = wb
            .merge_selection(0, MergeRect::new(0, 1, 1, 2))
            .unwrap()
            .expect("a multi-cell selection merges");

        assert_eq!(applied.rect, MergeRect::new(0, 0, 1, 3));
        assert_eq!(
            applied.cleared, 3,
            "C1、B2 與被吸收區域的 C2 錨點內容都被清除"
        );
        assert_eq!(
            wb.sheets[0].merges(),
            &[MergeRect::new(0, 0, 1, 3), MergeRect::new(3, 5, 3, 6)],
            "absorbed regions are replaced by one sorted region"
        );
        assert_eq!(
            wb.sheets[0].get(0, 0).value,
            Value::Text("title".to_string()),
            "the new anchor keeps its content"
        );
        for (row, col) in [(0, 1), (0, 2), (0, 3), (1, 0), (1, 1), (1, 2), (1, 3)] {
            assert_eq!(
                wb.sheets[0].get(row, col),
                Cell::default(),
                "covered cell ({row},{col}) is empty"
            );
        }
        assert_eq!(wb.merged_area_total(), 8 + 2);
        for pair in wb.sheets[0].merges().windows(2) {
            assert!(
                !pair[0].intersects(&pair[1]),
                "stored regions never overlap"
            );
        }
    }

    #[test]
    fn merge_selection_single_cell_and_identical_region_are_noops() {
        let mut wb = Workbook::new();
        wb.sheets[0].apply_load_merges([MergeRect::new(0, 0, 0, 2)]);
        wb.sheets[0].set(0, 0, Cell::from_input("title")).unwrap();
        let before = wb.clone();

        assert_eq!(
            wb.merge_selection(0, MergeRect::new(0, 0, 0, 0)),
            Ok(None),
            "a single-cell selection is a no-op, not an error"
        );
        assert_eq!(wb, before);
        assert_eq!(
            wb.merge_selection(0, MergeRect::new(0, 0, 0, 2)),
            Ok(None),
            "the identical region is a no-op"
        );
        assert_eq!(wb, before);
        assert_eq!(
            wb.merge_selection(0, MergeRect::new(0, 0, 0, 1)),
            Ok(None),
            "a selection inside the region expands to the identical region"
        );
        assert_eq!(wb, before);
    }

    #[test]
    fn merge_selection_enforces_the_whole_workbook_cap_without_partial_change() {
        let mut wb = Workbook::new();
        wb.add_sheet("Data").unwrap();
        // Sheet1 已有 89,000 格；Data 的 6,000 格被吸收後新增到 10,000 仍在限內。
        wb.merge_selection(0, MergeRect::new(0, 0, 9, 8899))
            .unwrap()
            .expect("89,000 cells fit under the cap");
        wb.sheets[1].apply_load_merges([MergeRect::new(0, 0, 0, 5999)]);
        wb.merge_selection(1, MergeRect::new(0, 5999, 0, 9999))
            .unwrap()
            .expect("absorbed area is subtracted before the cap check");
        assert_eq!(wb.merged_area_total(), 99_000, "89,000 + (10,000 - 6,000)");

        // 剛好打滿 100,000 仍可建立。
        wb.merge_selection(1, MergeRect::new(1, 0, 1, 999))
            .unwrap()
            .expect("the cap is inclusive");
        assert_eq!(wb.merged_area_total(), MAX_MERGED_AREA);

        // 再多 2 格超過：拒絕且整本簿完全不變。
        let before = wb.clone();
        assert_eq!(
            wb.merge_selection(1, MergeRect::new(1, 1000, 1, 1001)),
            Err(ModelError::MergeTooLarge { area: 100_002 })
        );
        assert_eq!(
            wb, before,
            "a rejected over-cap merge leaves no partial change"
        );
    }

    #[test]
    fn merge_selection_rejects_invalid_rectangles_without_change() {
        let mut wb = Workbook::new();
        wb.sheets[0].set(0, 0, Cell::from_input("x")).unwrap();
        let before = wb.clone();
        for bounds in [
            MergeRect::new(1, 0, 0, 0),                   // reversed rows
            MergeRect::new(0, 2, 0, 1),                   // reversed columns
            MergeRect::new(0, MAX_COLS - 1, 0, MAX_COLS), // past XFD
            MergeRect::new(MAX_ROWS - 1, 0, MAX_ROWS, 0), // past the last row
        ] {
            assert_eq!(
                wb.merge_selection(0, bounds),
                Err(ModelError::InvalidMerge(bounds)),
                "{bounds:?}"
            );
            assert_eq!(wb, before, "an invalid rectangle changes nothing");
        }
    }

    #[test]
    fn unmerge_removes_only_the_region_and_keeps_anchor_content() {
        let mut ws = Worksheet::new("S");
        let first = MergeRect::new(0, 0, 0, 1);
        let second = MergeRect::new(0, 3, 1, 4);
        ws.apply_load_merges([first, second]);
        ws.set(0, 0, Cell::from_input("first")).unwrap();
        ws.set(0, 3, Cell::from_input("second")).unwrap();

        assert_eq!(
            ws.unmerge_at(0, 1),
            Some(first),
            "a covered cell resolves to its region"
        );
        assert_eq!(ws.merges(), &[second], "only that region is removed");
        assert_eq!(
            ws.get(0, 0).value,
            Value::Text("first".to_string()),
            "the anchor keeps its content"
        );
        assert_eq!(ws.unmerge_at(0, 1), None, "the region is gone");
        assert_eq!(ws.merges(), &[second], "the other region stays");
    }

    #[test]
    fn unmerge_intersecting_removes_every_touched_region_and_returns_them() {
        let mut ws = Worksheet::new("S");
        let a = MergeRect::new(0, 0, 0, 1);
        let b = MergeRect::new(0, 3, 1, 4);
        let c = MergeRect::new(2, 0, 2, 1);
        ws.apply_load_merges([a, b, c]);
        ws.set(0, 0, Cell::from_input("a")).unwrap();
        ws.set(0, 3, Cell::from_input("b")).unwrap();
        ws.set(2, 0, Cell::from_input("c")).unwrap();

        let removed = ws.unmerge_intersecting(MergeRect::new(0, 1, 1, 3));
        assert_eq!(removed, vec![a, b], "both touched regions, sorted");
        assert_eq!(ws.merges(), &[c], "outside regions stay");
        assert_eq!(ws.get(0, 0).value, Value::Text("a".to_string()));
        assert_eq!(ws.get(0, 3).value, Value::Text("b".to_string()));
        assert!(
            ws.unmerge_intersecting(MergeRect::new(5, 5, 5, 6))
                .is_empty(),
            "a region-free rectangle removes nothing"
        );
        assert_eq!(ws.merges(), &[c]);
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

    // ---- 合併區域的剪貼簿（#172） ----

    #[test]
    fn paste_clipboard_refuses_a_target_with_a_covered_cell_and_writes_nothing() {
        let mut ws = Worksheet::new("S");
        ws.set(0, 0, Cell::from_input("title")).unwrap();
        ws.apply_load_merges([MergeRect::new(0, 0, 0, 2)]);
        ws.set(5, 0, Cell::from_input("a")).unwrap();
        ws.set(5, 1, Cell::from_input("b")).unwrap();
        let two = ws.copy_range(5, 0, 5, 1);
        let before = ws.clone();

        assert_eq!(
            ws.paste_clipboard(0, 0, &two),
            Err(ModelError::CoveredCell { row: 0, col: 1 }),
            "a rectangle over the anchor still contains the covered B1"
        );
        assert_eq!(ws, before, "the whole paste is rejected atomically");

        assert_eq!(
            ws.paste_clipboard(0, 1, &two),
            Err(ModelError::CoveredCell { row: 0, col: 1 }),
            "a target starting on a covered cell is refused too"
        );
        assert_eq!(ws, before, "no partial writes before the refusal");

        let one = ws.copy_range(5, 0, 5, 0);
        assert_eq!(
            ws.paste_clipboard(0, 0, &one).unwrap(),
            vec![(0, 0)],
            "a 1x1 clipboard onto the anchor is allowed"
        );
        assert_eq!(ws.get(0, 0).value, Value::Text("a".to_string()));
        assert_eq!(ws.get(0, 1), Cell::default(), "covered cells stay empty");
        assert_eq!(
            ws.merges(),
            &[MergeRect::new(0, 0, 0, 2)],
            "pasting values never changes the merge structure"
        );
    }

    // ---- 凍結分割線（#198） ----

    #[test]
    fn merge_rects_report_the_split_lines_they_cross() {
        // 合併不得跨分割線；凍結數是線的位置，0 表示該軸沒有線。
        let rect = MergeRect::new(1, 1, 3, 3);
        for (rows, cols) in [(0, 0), (1, 1), (1, 4), (4, 1)] {
            assert!(
                !rect.crosses_freeze(FrozenPanes::new(rows, cols)),
                "rows={rows} cols={cols}"
            );
        }
        for (rows, cols) in [(2, 0), (0, 2), (3, 3), (2, 2)] {
            assert!(
                rect.crosses_freeze(FrozenPanes::new(rows, cols)),
                "rows={rows} cols={cols}"
            );
        }
        // 線貼在區域邊緣不算跨線（整區在上／下、左／右同一側）。
        assert!(!MergeRect::new(0, 0, 1, 1).crosses_freeze(FrozenPanes::new(2, 0)));
        assert!(!MergeRect::new(2, 0, 3, 1).crosses_freeze(FrozenPanes::new(2, 0)));
        assert!(!MergeRect::new(0, 2, 1, 3).crosses_freeze(FrozenPanes::new(0, 2)));
    }

    #[test]
    fn setting_a_freeze_that_cuts_a_merge_is_refused_and_names_the_region() {
        // 凍結在合併區域內部（列 1 落 A1:A3）時拒絕，且不改變凍結狀態。
        let mut ws = Worksheet::new("S");
        ws.set(0, 0, Cell::from_input("anchor")).unwrap();
        ws.apply_load_merges([MergeRect::new(0, 0, 2, 0)]);
        let error = ws.set_frozen(FrozenPanes::new(1, 0)).unwrap_err();
        assert!(
            matches!(&error, ModelError::FreezeCut(merge) if *merge == MergeRect::new(0, 0, 2, 0))
        );
        assert_eq!(error.to_string(), "凍結分割線會切開合併區域 A1:A3");
        assert!(ws.frozen().is_empty(), "refused freeze writes nothing");
    }

    #[test]
    fn merge_selection_cannot_cross_the_split() {
        // #198：`merge_selection` 自己守門；跨線的選取回類型化拒絕且不留區域。
        let mut wb = Workbook::new();
        wb.sheets[0]
            .set_frozen(FrozenPanes::new(2, 2))
            .expect("freeze");
        let error = wb
            .merge_selection(0, MergeRect::new(1, 1, 2, 2))
            .expect_err("crossing selection must be refused");
        assert!(
            matches!(error, ModelError::MergeCrossesFreeze(_)),
            "{error}"
        );
        assert_eq!(error.to_string(), "合併不能跨過凍結分割線：B2:C3");
        assert_eq!(wb.sheets[0].merges(), &[], "refused merge writes nothing");
        // 同一側的合併照常成立。
        wb.merge_selection(0, MergeRect::new(2, 2, 3, 3))
            .expect("same-side merge")
            .expect("non-noop");
        assert_eq!(wb.sheets[0].merges(), &[MergeRect::new(2, 2, 3, 3)]);
    }

    #[test]
    fn structural_shifts_cannot_push_a_merge_across_the_split() {
        // 凍結 2 列、合併 A1:A2 在凍結側；在最上方插一列會把它推到 A2:A3、
        // 跨過分割線，因此拒絕且活頁簿不留任何改動。
        let mut ws = Worksheet::new("S");
        ws.set(0, 0, Cell::from_input("anchor")).unwrap();
        ws.apply_load_merges([MergeRect::new(0, 0, 1, 0)]);
        ws.set_frozen(FrozenPanes::new(2, 0)).unwrap();
        let before = ws.clone();
        let error = ws.insert_row(0).unwrap_err();
        assert!(matches!(error, ModelError::FreezeCut(_)), "{error}");
        assert_eq!(ws, before, "refused shift writes nothing");
        // 插在第 2 列（凍結線之下）不影響線上的區域。
        ws.insert_row(2).unwrap();
    }

    // ---- 合併區域的結構調整（#173） ----

    #[test]
    fn insert_row_through_a_vertical_merge_is_refused_and_names_the_region() {
        let mut ws = Worksheet::new("Sheet1");
        ws.set(0, 0, Cell::from_input("title")).unwrap();
        ws.set(5, 0, Cell::from_input("=A1")).unwrap();
        ws.set_col_width(0, 30).unwrap();
        ws.set_row_height(0, 7).unwrap();
        ws.apply_load_merges([MergeRect::new(0, 0, 2, 0)]);
        let before = ws.clone();

        let err = ws.insert_row(1).unwrap_err();
        assert_eq!(err, ModelError::MergeCut(MergeRect::new(0, 0, 2, 0)));
        assert_eq!(err.to_string(), "合併區域 A1:A3 會被切過；先取消合併");
        assert_eq!(ws, before, "a refused insert changes nothing");
    }

    #[test]
    fn delete_row_cuts_a_vertical_merge_including_the_anchor_row() {
        let merge = MergeRect::new(0, 0, 2, 0); // A1:A3
        for at in [0, 1, 2] {
            let mut ws = Worksheet::new("S");
            ws.set(0, 0, Cell::from_input("title")).unwrap();
            ws.apply_load_merges([merge]);
            let before = ws.clone();
            let err = ws.delete_row(at).unwrap_err();
            assert_eq!(err, ModelError::MergeCut(merge), "delete row {at}");
            assert_eq!(err.to_string(), "合併區域 A1:A3 會被切過；先取消合併");
            assert_eq!(ws, before, "a refused delete at {at} changes nothing");
        }
    }

    #[test]
    fn insert_col_through_a_horizontal_merge_is_refused() {
        let merge = MergeRect::new(0, 0, 0, 2); // A1:C1
        for at in [1, 2] {
            let mut ws = Worksheet::new("S");
            ws.set(0, 0, Cell::from_input("title")).unwrap();
            ws.apply_load_merges([merge]);
            let before = ws.clone();
            let err = ws.insert_col(at).unwrap_err();
            assert_eq!(err, ModelError::MergeCut(merge), "insert col {at}");
            assert_eq!(ws, before, "a refused insert at {at} changes nothing");
        }
    }

    #[test]
    fn delete_col_cuts_a_horizontal_merge_including_the_anchor_column() {
        let merge = MergeRect::new(0, 0, 0, 2); // A1:C1
        for at in [0, 1, 2] {
            let mut ws = Worksheet::new("S");
            ws.set(0, 0, Cell::from_input("title")).unwrap();
            ws.apply_load_merges([merge]);
            let before = ws.clone();
            let err = ws.delete_col(at).unwrap_err();
            assert_eq!(err, ModelError::MergeCut(merge), "delete col {at}");
            assert_eq!(ws, before, "a refused delete at {at} changes nothing");
        }
    }

    #[test]
    fn insert_refuses_only_lines_strictly_inside_a_merge_span() {
        let merge = MergeRect::new(1, 1, 3, 3); // B2:D4
        for at in [2, 3] {
            let mut ws = Worksheet::new("S");
            ws.apply_load_merges([merge]);
            assert_eq!(
                ws.insert_row(at),
                Err(ModelError::MergeCut(merge)),
                "row {at} is strictly inside B2:D4"
            );
        }
        // 上緣（`at == top`）與下緣之後都不是切過：整區平移或不受影響。
        for at in [0, 1, 4, 9] {
            let mut ws = Worksheet::new("S");
            ws.apply_load_merges([merge]);
            assert!(
                ws.insert_row(at).is_ok(),
                "inserting a row at {at} is not a cut"
            );
        }
        for at in [2, 3] {
            let mut ws = Worksheet::new("S");
            ws.apply_load_merges([merge]);
            assert_eq!(
                ws.insert_col(at),
                Err(ModelError::MergeCut(merge)),
                "column {at} is strictly inside B2:D4"
            );
        }
        for at in [0, 1, 4, 9] {
            let mut ws = Worksheet::new("S");
            ws.apply_load_merges([merge]);
            assert!(
                ws.insert_col(at).is_ok(),
                "inserting a column at {at} is not a cut"
            );
        }
    }

    #[test]
    fn single_row_and_single_column_merges_follow_the_axis_rule() {
        // 1×N（單列 A3:D3）：列插入永遠沒有「嚴格在內」的線，刪到該列才是切過。
        let wide = MergeRect::new(2, 0, 2, 3);
        for at in 0..=3 {
            let mut ws = Worksheet::new("S");
            ws.apply_load_merges([wide]);
            assert!(
                ws.insert_row(at).is_ok(),
                "1×N row insert at {at} shifts or leaves the region"
            );
        }
        let mut ws = Worksheet::new("S");
        ws.apply_load_merges([wide]);
        assert_eq!(ws.delete_row(2), Err(ModelError::MergeCut(wide)));
        let mut ws = Worksheet::new("S");
        ws.apply_load_merges([wide]);
        assert!(ws.delete_row(1).is_ok(), "deleting above shifts it");
        let mut ws = Worksheet::new("S");
        ws.apply_load_merges([wide]);
        assert!(ws.delete_row(3).is_ok(), "deleting below leaves it");

        // N×1（單欄 A1:A4，第 C 欄）：欄插入永遠沒有「嚴格在內」的線，刪到該欄
        // 才是切過。
        let tall = MergeRect::new(0, 2, 3, 2);
        for at in 0..=3 {
            let mut ws = Worksheet::new("S");
            ws.apply_load_merges([tall]);
            assert!(
                ws.insert_col(at).is_ok(),
                "N×1 column insert at {at} shifts or leaves the region"
            );
        }
        let mut ws = Worksheet::new("S");
        ws.apply_load_merges([tall]);
        assert_eq!(ws.delete_col(2), Err(ModelError::MergeCut(tall)));
        let mut ws = Worksheet::new("S");
        ws.apply_load_merges([tall]);
        assert!(ws.delete_col(1).is_ok(), "deleting left shifts it");
        let mut ws = Worksheet::new("S");
        ws.apply_load_merges([tall]);
        assert!(ws.delete_col(3).is_ok(), "deleting right leaves it");

        // 另一軸仍會切過：1×N 的欄插入／刪除、N×1 的列插入／刪除。
        let mut ws = Worksheet::new("S");
        ws.apply_load_merges([wide]);
        assert_eq!(ws.insert_col(2), Err(ModelError::MergeCut(wide)));
        let mut ws = Worksheet::new("S");
        ws.apply_load_merges([wide]);
        assert_eq!(ws.delete_col(1), Err(ModelError::MergeCut(wide)));
        let mut ws = Worksheet::new("S");
        ws.apply_load_merges([tall]);
        assert_eq!(ws.insert_row(2), Err(ModelError::MergeCut(tall)));
        let mut ws = Worksheet::new("S");
        ws.apply_load_merges([tall]);
        assert_eq!(ws.delete_row(1), Err(ModelError::MergeCut(tall)));
    }

    #[test]
    fn insert_row_above_a_merge_shifts_the_whole_region_down() {
        let mut ws = Worksheet::new("S");
        ws.set(0, 0, Cell::from_input("title")).unwrap();
        ws.apply_load_merges([MergeRect::new(0, 0, 1, 2)]); // A1:C2
        ws.insert_row(0).unwrap();
        assert_eq!(
            ws.merges(),
            &[MergeRect::new(1, 0, 2, 2)],
            "the whole region shifts; it is never split or resized"
        );
        assert_eq!(ws.get(1, 0).value, Value::Text("title".to_string()));
        assert_eq!(ws.get(0, 0), Cell::default());
        assert_eq!(ws.used_range(), Some((1, 0, 2, 2)));
    }

    #[test]
    fn insert_row_at_the_region_bottom_edge_leaves_it() {
        let merge = MergeRect::new(0, 0, 1, 2); // A1:C2
        let mut ws = Worksheet::new("S");
        ws.set(0, 0, Cell::from_input("title")).unwrap();
        ws.apply_load_merges([merge]);
        ws.insert_row(2).unwrap();
        assert_eq!(
            ws.merges(),
            &[merge],
            "inserting below the region is a no-op"
        );
        assert_eq!(ws.get(0, 0).value, Value::Text("title".to_string()));
        assert_eq!(ws.get(1, 0), Cell::default());
    }

    #[test]
    fn delete_row_above_a_merge_shifts_the_whole_region_up() {
        let mut ws = Worksheet::new("S");
        ws.set(2, 0, Cell::from_input("title")).unwrap();
        ws.apply_load_merges([MergeRect::new(2, 0, 3, 2)]); // A3:C4
        ws.delete_row(0).unwrap();
        assert_eq!(
            ws.merges(),
            &[MergeRect::new(1, 0, 2, 2)],
            "deleting above shifts the whole region"
        );
        assert_eq!(ws.get(1, 0).value, Value::Text("title".to_string()));
        assert_eq!(ws.get(2, 0), Cell::default());
    }

    #[test]
    fn delete_row_below_a_merge_leaves_it() {
        let merge = MergeRect::new(2, 0, 3, 2); // A3:C4
        let mut ws = Worksheet::new("S");
        ws.set(2, 0, Cell::from_input("title")).unwrap();
        ws.apply_load_merges([merge]);
        ws.delete_row(4).unwrap();
        assert_eq!(ws.merges(), &[merge]);
        assert_eq!(ws.get(2, 0).value, Value::Text("title".to_string()));
    }

    #[test]
    fn insert_col_before_a_merge_shifts_the_whole_region_right() {
        let mut ws = Worksheet::new("S");
        ws.set(0, 1, Cell::from_input("title")).unwrap();
        ws.apply_load_merges([MergeRect::new(0, 1, 2, 3)]); // B1:D3
        ws.insert_col(0).unwrap();
        assert_eq!(ws.merges(), &[MergeRect::new(0, 2, 2, 4)]);
        assert_eq!(ws.get(0, 2).value, Value::Text("title".to_string()));
        assert_eq!(ws.get(0, 1), Cell::default());
    }

    #[test]
    fn insert_col_at_the_region_right_edge_leaves_it() {
        let merge = MergeRect::new(0, 1, 2, 3); // B1:D3
        let mut ws = Worksheet::new("S");
        ws.set(0, 1, Cell::from_input("title")).unwrap();
        ws.apply_load_merges([merge]);
        ws.insert_col(4).unwrap();
        assert_eq!(ws.merges(), &[merge]);
        assert_eq!(ws.get(0, 1).value, Value::Text("title".to_string()));
    }

    #[test]
    fn delete_col_before_a_merge_shifts_the_whole_region_left() {
        let mut ws = Worksheet::new("S");
        ws.set(0, 1, Cell::from_input("title")).unwrap();
        ws.apply_load_merges([MergeRect::new(0, 1, 2, 3)]); // B1:D3
        ws.delete_col(0).unwrap();
        assert_eq!(ws.merges(), &[MergeRect::new(0, 0, 2, 2)]);
        assert_eq!(ws.get(0, 0).value, Value::Text("title".to_string()));
    }

    #[test]
    fn delete_col_after_a_merge_leaves_it() {
        let merge = MergeRect::new(0, 1, 2, 3); // B1:D3
        let mut ws = Worksheet::new("S");
        ws.set(0, 1, Cell::from_input("title")).unwrap();
        ws.apply_load_merges([merge]);
        ws.delete_col(4).unwrap();
        assert_eq!(ws.merges(), &[merge]);
        assert_eq!(ws.get(0, 1).value, Value::Text("title".to_string()));
    }

    #[test]
    fn shifting_keeps_the_merge_storage_sorted_and_disjoint() {
        let mut ws = Worksheet::new("S");
        let first = MergeRect::new(0, 0, 0, 1);
        let second = MergeRect::new(3, 0, 4, 1);
        let third = MergeRect::new(6, 2, 6, 3);
        ws.apply_load_merges([third, first, second]);
        ws.insert_row(2).unwrap();
        assert_eq!(
            ws.merges(),
            &[
                first,
                MergeRect::new(4, 0, 5, 1),
                MergeRect::new(7, 2, 7, 3)
            ],
            "regions above the line stay, regions below shift, order holds"
        );
        for pair in ws.merges().windows(2) {
            assert!(!pair[0].intersects(&pair[1]), "regions stay disjoint");
        }

        ws.delete_row(2).unwrap();
        assert_eq!(
            ws.merges(),
            &[first, second, third],
            "the inverse shift restores the coordinates"
        );
    }

    #[test]
    fn single_row_merge_shifts_with_row_inserts_but_never_cuts() {
        let merge = MergeRect::new(2, 0, 2, 3); // A3:D3
        let mut ws = Worksheet::new("S");
        ws.set(2, 0, Cell::from_input("wide")).unwrap();
        ws.apply_load_merges([merge]);
        ws.insert_row(0).unwrap();
        assert_eq!(ws.merges(), &[MergeRect::new(3, 0, 3, 3)]);
        ws.insert_row(4).unwrap(); // bottom edge + 1
        assert_eq!(ws.merges(), &[MergeRect::new(3, 0, 3, 3)]);
    }

    #[test]
    fn inserting_before_a_merge_in_the_last_row_would_overflow_and_is_refused() {
        let merge = MergeRect::new(MAX_ROWS - 2, 0, MAX_ROWS - 1, 1);
        let mut ws = Worksheet::new("S");
        ws.apply_load_merges([merge]);
        let before = ws.clone();
        assert_eq!(
            ws.insert_row(0),
            Err(ModelError::OutOfBounds {
                row: MAX_ROWS - 1,
                col: 0
            }),
            "shifting the region down would leave the grid"
        );
        assert_eq!(ws, before, "the refusal changes nothing");

        let merge = MergeRect::new(0, MAX_COLS - 2, 1, MAX_COLS - 1);
        let mut ws = Worksheet::new("S");
        ws.apply_load_merges([merge]);
        let before = ws.clone();
        assert_eq!(
            ws.insert_col(0),
            Err(ModelError::OutOfBounds {
                row: 0,
                col: MAX_COLS - 1
            }),
            "shifting the region right would leave the grid"
        );
        assert_eq!(ws, before, "the refusal changes nothing");
    }

    #[test]
    fn sheet_lifecycle_keeps_or_drops_merges_with_their_worksheet() {
        let mut wb = Workbook::new();
        wb.add_sheet("Data").unwrap();
        let on_main = MergeRect::new(0, 0, 1, 1);
        let on_data = MergeRect::new(2, 2, 3, 3);
        wb.sheets[0].apply_load_merges([on_main]);
        wb.sheets[1].apply_load_merges([on_data]);

        // 改名只設名，合併留在原表。
        wb.rename_sheet(0, "Main").unwrap();
        assert_eq!(wb.sheets[0].name, "Main");
        assert_eq!(wb.sheets[0].merges(), &[on_main]);

        // 重排搬整張表，合併跟著表走。
        wb.move_sheet(0, 1).unwrap();
        assert_eq!(wb.sheets[0].name, "Data");
        assert_eq!(wb.sheets[0].merges(), &[on_data]);
        assert_eq!(wb.sheets[1].name, "Main");
        assert_eq!(wb.sheets[1].merges(), &[on_main]);

        // 刪表把合併一起帶走，其他表的合併不動。
        wb.remove_sheet(0).unwrap();
        assert_eq!(wb.sheet_count(), 1);
        assert_eq!(wb.sheets[0].name, "Main");
        assert_eq!(wb.sheets[0].merges(), &[on_main]);
        assert_eq!(wb.merged_area_total(), 4);
    }

    #[test]
    fn date_add_days_crosses_months_years_and_leap_days() {
        // 曆法以 0000-01-01..=9999-12-31 為範圍；0000 是閏年（400 的倍數），
        // 與 `is_valid_date` 的判定一致。
        assert_eq!(
            date_add_days("2026-11-18", 0).as_deref(),
            Some("2026-11-18")
        );
        assert_eq!(
            date_add_days("2026-11-18", 1).as_deref(),
            Some("2026-11-19")
        );
        assert_eq!(
            date_add_days("2024-02-28", 1).as_deref(),
            Some("2024-02-29")
        );
        assert_eq!(
            date_add_days("2023-02-28", 1).as_deref(),
            Some("2023-03-01")
        );
        assert_eq!(
            date_add_days("2024-02-29", 1).as_deref(),
            Some("2024-03-01")
        );
        assert_eq!(
            date_add_days("2026-12-31", 1).as_deref(),
            Some("2027-01-01")
        );
        assert_eq!(
            date_add_days("2026-01-01", -1).as_deref(),
            Some("2025-12-31")
        );
        assert_eq!(
            date_add_days("2026-03-01", -1).as_deref(),
            Some("2026-02-28")
        );
        assert_eq!(
            date_add_days("0000-02-28", 1).as_deref(),
            Some("0000-02-29")
        );
        assert_eq!(
            date_add_days("0000-01-01", 366).as_deref(),
            Some("0001-01-01"),
            "year 0000 has 366 days"
        );
        // 超出可表示範圍或起點不合法：整格算不出來。
        assert_eq!(date_add_days("9999-12-31", 1), None);
        assert_eq!(date_add_days("0000-01-01", -1), None);
        assert_eq!(date_add_days("2026-02-30", 1), None);
    }

    #[test]
    fn date_diff_days_is_signed_and_round_trips() {
        assert_eq!(date_diff_days("2026-11-18", "2026-11-20"), Some(2));
        assert_eq!(date_diff_days("2026-11-20", "2026-11-18"), Some(-2));
        assert_eq!(
            date_diff_days("2024-02-28", "2024-03-01"),
            Some(2),
            "the leap day counts as a day"
        );
        assert_eq!(date_diff_days("2025-02-28", "2025-03-01"), Some(1));
        assert_eq!(date_diff_days("2026-12-31", "2027-01-01"), Some(1));
        assert_eq!(date_diff_days("2026-11-18", "2026-11-18"), Some(0));
        assert_eq!(date_diff_days("0000-01-01", "9999-12-31"), Some(3_652_424));
        for (from, to) in [
            ("0000-01-01", "0000-12-31"),
            ("2024-02-29", "2025-02-28"),
            ("9999-01-01", "9999-12-31"),
        ] {
            let days = date_diff_days(from, to).expect("valid dates differ");
            assert_eq!(
                date_add_days(to, -days).as_deref(),
                Some(from),
                "diff then add must round-trip {from}..{to}"
            );
        }
        assert_eq!(date_diff_days("2026-02-30", "2026-03-01"), None);
        assert_eq!(date_diff_days("2026-11-18", "2026-13-01"), None);
    }
}
