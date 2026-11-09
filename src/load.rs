//! 讀取接縫的共用層：讀取錯誤、calamine → 模型的值映射，以及 reader 開啟與
//! 分類的共用 plumbing。
//!
//! 這個模組不認識任何格式，也不認識分派器（`io`）：格式模組依賴這裡的合約與
//! helper，`io` 只負責「路徑 → 哪個格式」與寫入／復原。組裝政策（空簿兜底、
//! `MAX_SHEETS`、單表容忍、摘要合併）在階段 2 收進來；本檔先承接原本住在
//! `io` 的讀取分類與值映射。

use std::io::BufReader;
use std::path::Path;

use calamine::{CellErrorType, Data, DataRef};
use thiserror::Error;

use crate::model::{Cell, CellError, Formula, MAX_SHEETS, Value};

/// 讀取領域錯誤（#91、#124–#128）。
///
/// `Display` 只給使用者看的一級原因；calamine／CSV 的細節留在 payload 供
/// 呼叫端寫 log（`log_detail`）。
#[derive(Debug, Error)]
pub(crate) enum LoadError {
    /// 讀取失敗（開檔、容器嗅探、工作表數上限等）。
    #[allow(dead_code)]
    #[error("讀取失敗：{0}")]
    Read(String),
    /// 解析失敗（損壞或非活頁簿）：Display 只給使用者可見的通用字串，
    /// calamine 細節留在 payload 供呼叫端寫 log（#91、#125）。
    #[error("不是有效的活頁簿")]
    Parse(String),
    /// 讀取器回報密碼保護（#125）：Display 只給一級原因，讀取器細節留在
    /// payload 供呼叫端寫 log。
    #[error("檔案有密碼保護，無法開啟")]
    Password(String),
    /// CSV 欄位不是 UTF-8（#98）：Display 只給使用者可見的友善字串，
    /// byte offset 留在 payload 供呼叫端寫 log。
    #[error("不是 UTF-8 文字（僅支援 UTF-8 CSV）")]
    CsvNotUtf8(String),
    /// 檔首容器與副檔名預期不符（#125）：Display 只說哪個格式不是，
    /// 檔首 magic 與讀取器細節留在 payload 供呼叫端寫 log。
    #[error("內容不是 {format}（副檔名與內容不符？）")]
    Mismatch {
        /// 副檔名的格式標籤（`Format::label`）。
        format: &'static str,
        /// 檔首 magic 與讀取器細節，只進 log。
        detail: String,
    },
}

impl LoadError {
    /// 底層細節（供 `app::open_path` 寫 log）；`Display` 只給使用者看。
    pub(crate) fn log_detail(&self) -> Option<&str> {
        match self {
            Self::Parse(detail)
            | Self::Password(detail)
            | Self::CsvNotUtf8(detail)
            | Self::Mismatch { detail, .. } => Some(detail),
            Self::Read(_) => None,
        }
    }
}

/// 讀取器的錯誤分類（#125）：密碼保護一級，其餘是通用解析失敗。
///
/// calamine 的四個 reader 各有自己的 `Password` 變體、沒有共同的 wrapper，
/// 所以由呼叫端比對自己的 error enum 後把結果帶進來；#126–#128 的 reader
/// 沿用這裡，不各自複製 `if password`。
pub(crate) fn classify_reader_error(password: bool, detail: String) -> LoadError {
    if password {
        LoadError::Password(detail)
    } else {
        LoadError::Parse(detail)
    }
}

/// 開檔並交給 calamine reader（#126–#128 共用）：`File::open` 的 I/O 錯誤與
/// reader 的密碼分類只有這一份。
///
/// 四個 calamine reader 各有一個 `Password` 變體、沒有共同的 wrapper，
/// 所以由呼叫端以 `is_password` 比對自己的 error enum；`open` 只做
/// `open_workbook_from_rs`。
pub(crate) fn open_reader<T, E, F, P>(path: &Path, open: F, is_password: P) -> Result<T, LoadError>
where
    E: std::fmt::Debug,
    F: FnOnce(BufReader<std::fs::File>) -> Result<T, E>,
    P: FnOnce(&E) -> bool,
{
    let file = std::fs::File::open(path).map_err(|e| LoadError::Read(e.to_string()))?;
    open(BufReader::new(file)).map_err(|e| classify_reader_error(is_password(&e), format!("{e:?}")))
}

/// 工作表數超過模型上限的使用者訊息（#126–#128 共用同一句）。
pub(crate) fn too_many_sheets_error() -> LoadError {
    LoadError::Read(format!("工作表超過上限 {MAX_SHEETS}"))
}

/// calamine `DataRef` → 模型 [`Value`]（樣式丟棄，只留值語義）。
///
/// 串流 API 逐格借用活頁簿的 shared strings（`SharedString`），映射規則與
/// 舊 dense `Data` 路徑逐項相同（ADR-0025）：xlsx 的字串格永遠是文字，不跑
/// CSV 的欄位分類（ADR-0026）。
pub(crate) fn data_ref_to_value(data: &DataRef<'_>) -> Value {
    match data {
        DataRef::Empty => Value::Empty,
        DataRef::Int(i) => int_value(*i),
        DataRef::Float(f) => float_value(*f),
        DataRef::String(s) => text_value(s),
        DataRef::SharedString(s) => text_value(s),
        DataRef::Bool(b) => Value::Bool(*b),
        DataRef::DateTime(dt) => datetime_value(dt),
        DataRef::DateTimeIso(s) => datetime_iso_value(s),
        DataRef::DurationIso(s) => Value::Text(s.clone()),
        DataRef::Error(e) => error_value(e),
    }
}

/// calamine dense `Data` → 模型 [`Value`]（xls／ods 的 dense reader 共用，#128）。
///
/// 與 [`data_ref_to_value`] 逐項相同，只差 dense `Data` 沒有 `SharedString`。
pub(crate) fn data_to_value(data: &Data) -> Value {
    match data {
        Data::Empty => Value::Empty,
        Data::Int(i) => int_value(*i),
        Data::Float(f) => float_value(*f),
        Data::String(s) => text_value(s),
        Data::Bool(b) => Value::Bool(*b),
        Data::DateTime(dt) => datetime_value(dt),
        Data::DateTimeIso(s) => datetime_iso_value(s),
        Data::DurationIso(s) => Value::Text(s.clone()),
        Data::Error(e) => error_value(e),
    }
}

/// 整數格 → 數字（模型的數字一律 `f64`）。
fn int_value(i: i64) -> Value {
    Value::Number(i as f64)
}

/// 浮點格 → 數字；非有限值（Excel 無 NaN/Inf）退為文字。
fn float_value(f: f64) -> Value {
    if f.is_finite() {
        Value::Number(f)
    } else {
        Value::Text(f.to_string())
    }
}

/// 字串格 → 文字（換行正規化；xlsx 不跑 CSV 的欄位分類）。
fn text_value(s: &str) -> Value {
    Value::Text(crate::text::normalize_line_endings(s))
}

/// Excel 日期序列 → 日期（MVP 只存 `YYYY-MM-DD`，時間丟棄）。
fn datetime_value(dt: &calamine::ExcelDateTime) -> Value {
    let (y, m, d, _, _, _, _) = dt.to_ymd_hms_milli();
    let s = format!("{y:04}-{m:02}-{d:02}");
    if crate::model::is_valid_date(&s) {
        Value::Date(s)
    } else {
        Value::Text(s)
    }
}

/// ISO 日期字串 → 日期（前 10 碼 `YYYY-MM-DD`）或原文（ODS／xlsx ISO 格）。
fn datetime_iso_value(s: &str) -> Value {
    if s.len() >= 10 {
        let cand = &s[..10];
        if crate::model::is_valid_date(cand) {
            return Value::Date(cand.to_string());
        }
    }
    Value::Text(s.to_string())
}

/// calamine 錯誤格 → 模型五種錯誤之一。
fn error_value(e: &CellErrorType) -> Value {
    Value::Error(match e {
        CellErrorType::Div0 => CellError::Div0,
        CellErrorType::Name => CellError::Name,
        CellErrorType::Ref => CellError::Ref,
        CellErrorType::Value => CellError::Value,
        // 模型僅五種錯誤（Div0/Circ/Name/Value/Ref）；
        // Excel 餘類（NA/Null/Num/GettingData）歸一般值錯。
        _ => CellError::Value,
    })
}

/// CSV 載入的截斷旗標（#97）：超過載入上限時為 true。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct CsvTruncation {
    /// 檔案還有未載入的列（超過呼叫端的列上限）。
    pub(crate) rows: bool,
    /// 某列還有未載入的欄（超過呼叫端的欄上限）。
    pub(crate) cols: bool,
}

/// 開啟後的載入摘要（#124）：CSV 截斷與未載入的公式格數。
///
/// `app` 的狀態列組裝只看這個型別；#126–#128 的 reader 用
/// [`load_formula_cell`] 填 `dropped_formulas`，不必各自回傳旗標。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct LoadSummary {
    /// CSV 載入上限造成的截斷。
    pub(crate) truncation: CsvTruncation,
    /// 空字串、無法正規化或解析失敗，因而沒進模型的公式格數。
    pub(crate) dropped_formulas: usize,
}

/// 由原始公式文字建公式格：非 xlsx reader 的唯一公式驗證點，也是
/// `dropped_formulas` 的唯一生產者（#124）。
///
/// xlsx 串流路徑（ADR-0025）仍直接建 `Formula::new`、不經過這裡——#123 的
/// 公式驗證範圍刻意只涵蓋非 xlsx（「非 xlsx 的公式先正規化再交給既有
/// parser 驗證」），xlsx 的載入行為不變。
///
/// `raw` 為空或 `None` → 只有值的普通格。非空先經 `normalize`（`None` 代表
/// 原文照收），補上模型要求的 `=` 後交給 [`crate::formula::parse`]；解析成功
/// 才建 [`Formula`]，失敗（或正規化回 `None`）退回只有值並把
/// `summary.dropped_formulas` 加一。#126–#128 的 reader 一律穿過這裡，不各自
/// 驗證公式。
pub(crate) fn load_formula_cell(
    value: Value,
    raw: Option<&str>,
    normalize: Option<fn(&str) -> Option<String>>,
    summary: &mut LoadSummary,
) -> Cell {
    let Some(raw) = raw.filter(|raw| !raw.is_empty()) else {
        return Cell {
            formula: None,
            value,
        };
    };
    let normalized = match normalize {
        Some(normalize) => normalize(raw),
        None => Some(raw.to_string()),
    };
    let Some(text) = normalized else {
        summary.dropped_formulas += 1;
        return Cell {
            formula: None,
            value,
        };
    };
    let formula = if text.starts_with('=') {
        text
    } else {
        format!("={text}")
    };
    if crate::formula::parse(&formula).is_ok() {
        Cell {
            formula: Some(Formula::new(formula)),
            value,
        }
    } else {
        summary.dropped_formulas += 1;
        Cell {
            formula: None,
            value,
        }
    }
}
