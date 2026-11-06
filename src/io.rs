//! 磁碟邊界（#17：calamine 讀 + rust_xlsxwriter 寫 + autosave 復原）。
//!
//! 約束：`io` 全權擁有磁碟；`model` 不碰檔案。
//!
//! - 讀：依副檔名分派（#124）；CSV 走自寫 reader，`.xls` 家族走 calamine
//!   的 BIFF reader（#126），`.xlsb` 走兩趟串流 cells reader（#127），其餘
//!   （含未知副檔名）走 calamine 的 xlsx 串流 reader；值 + 公式字串進模型，
//!   樣式/圖表丟棄。
//! - 寫：rust_xlsxwriter 全新寫出（值 + 公式 + 基本樣式，Excel 可開，
//!   不原地存回）；公式結果帶自研引擎快取值，Excel 開啟重算。
//! - autosave：每 60 秒到 `.<name>.autosave.xlsx`；正常存檔後刪除。
//! - 復原：啟動發現更新 autosave 即三選（復原/丟棄/另存）。
//! - umya 不引入（備選，ADR-0002）。

use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use calamine::{CellErrorType, Data, DataRef, Reader, Xlsx, XlsxError};
use rust_xlsxwriter::{ExcelDateTime, Format, Formula as XlsxFormula, Workbook as XlsxWorkbook};

use crate::csv::CsvLimits;
use crate::format::{Container, Format as FileFormat};
use crate::model::{Cell, CellError, Formula, MAX_COLS, MAX_ROWS, MAX_SHEETS, Value, Workbook};
use thiserror::Error;

/// autosave 間隔（沿 spec：60 秒）。
// Autosave/recovery is scaffolded and test-covered, but no input path wires
// it yet; keep the API and document the gap instead of deleting it.
#[allow(dead_code)]
pub const AUTOSAVE_INTERVAL_SECS: u64 = 60;

/// IO 領域錯誤。
#[derive(Debug, Error)]
pub enum IoError {
    /// 讀取失敗。
    #[allow(dead_code)]
    #[error("讀取失敗：{0}")]
    Read(String),
    /// 寫入失敗。
    #[error("寫入失敗：{0}")]
    Write(String),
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

impl IoError {
    /// 底層細節（供 `app::open_path` 寫 log）；`Display` 只給使用者看。
    pub(crate) fn log_detail(&self) -> Option<&str> {
        match self {
            Self::Parse(detail)
            | Self::Password(detail)
            | Self::CsvNotUtf8(detail)
            | Self::Mismatch { detail, .. } => Some(detail),
            Self::Read(_) | Self::Write(_) => None,
        }
    }
}

/// 讀取器的錯誤分類（#125）：密碼保護一級，其餘是通用解析失敗。
///
/// calamine 的四個 reader 各有自己的 `Password` 變體、沒有共同的 wrapper，
/// 所以由呼叫端比對自己的 error enum 後把結果帶進來；#126–#128 的 reader
/// 沿用這裡，不各自複製 `if password`。
pub(crate) fn classify_reader_error(password: bool, detail: String) -> IoError {
    if password {
        IoError::Password(detail)
    } else {
        IoError::Parse(detail)
    }
}

/// 開檔並交給 calamine reader（#126–#128 共用）：`File::open` 的 I/O 錯誤與
/// reader 的密碼分類只有這一份。
///
/// 四個 calamine reader 各有一個 `Password` 變體、沒有共同的 wrapper，
/// 所以由呼叫端以 `is_password` 比對自己的 error enum；`open` 只做
/// `open_workbook_from_rs`。
pub(crate) fn open_reader<T, E, F, P>(path: &Path, open: F, is_password: P) -> Result<T, IoError>
where
    E: std::fmt::Debug,
    F: FnOnce(BufReader<std::fs::File>) -> Result<T, E>,
    P: FnOnce(&E) -> bool,
{
    let file = std::fs::File::open(path).map_err(|e| IoError::Read(e.to_string()))?;
    open(BufReader::new(file)).map_err(|e| classify_reader_error(is_password(&e), format!("{e:?}")))
}

/// 工作表數超過模型上限的使用者訊息（#126–#128 共用同一句）。
pub(crate) fn too_many_sheets_error() -> IoError {
    IoError::Read(format!("工作表超過上限 {MAX_SHEETS}"))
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

/// 模型 [`Value`] → 公式結果字串（供 `rust_xlsxwriter` 以 `t` 分流）。
///
/// - 數字 → `42`（無 `t`，數值）。
/// - 布林 → `TRUE`/`FALSE`（`t="b"`，寫出轉 `1`/`0`）。
/// - 文字/日期 → 原文（`t="str"`）。
/// - 錯誤 → 顯示串（已知 `#DIV/0!` 等為 `t="e"`；`#CIRC!` 為自研，
///   寫出為 `str`，讀回重算仍得 `#CIRC!`）。
/// - 空 → `0`（與 writer 預設一致，Excel 重算覆蓋）。
fn value_to_result_string(v: &Value) -> String {
    match v {
        Value::Empty => "0".to_string(),
        Value::Number(n) => {
            if n.is_finite() {
                n.to_string()
            } else {
                "#VALUE!".to_string()
            }
        }
        Value::Bool(true) => "TRUE".to_string(),
        Value::Bool(false) => "FALSE".to_string(),
        Value::Text(s) | Value::Date(s) => s.clone(),
        Value::Error(e) => e.to_string(),
    }
}

/// `YYYY-MM-DD` → `(y, m, d)`（`is_valid_date` 已驗證，供寫出）。
fn parse_ymd(s: &str) -> Option<(u16, u8, u8)> {
    if !crate::model::is_valid_date(s) {
        return None;
    }
    let y: u16 = s[0..4].parse().ok()?;
    let m: u8 = s[5..7].parse().ok()?;
    let d: u8 = s[8..10].parse().ok()?;
    Some((y, m, d))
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

/// 讀取檔案成工作簿 + 載入摘要（非 CSV 的截斷恆為 false）。
///
/// `app::open_path` 用這個入口把摘要組成狀態列訊息；復原與既有測試仍走
/// [`load_workbook`]（只關心內容）。副檔名分派由 [`FileFormat`] 決定：
/// CSV、xls 家族、xlsb 與 ODS 各有 reader，其餘（含未知副檔名）照舊當
/// OOXML 試。
pub(crate) fn load_workbook_with_summary(path: &Path) -> Result<(Workbook, LoadSummary), IoError> {
    let format = FileFormat::from_path(path);
    if format == FileFormat::Csv {
        return load_csv_workbook(
            path,
            CsvLimits {
                rows: MAX_ROWS,
                cols: MAX_COLS,
            },
        )
        .map(|(workbook, truncation)| {
            (
                workbook,
                LoadSummary {
                    truncation,
                    dropped_formulas: 0,
                },
            )
        });
    }
    // #125：交給 reader 前先看檔首容器，但只記下「與副檔名預期矛盾」這個
    // 事實；它是失敗後的備援選擇器，不是硬閘門。加密的 OOXML 本身就是 OLE
    // 容器，必須先讓 reader 有機會回報密碼。
    let contradicted = contradictory_container(path, format)?;
    // #126–#128：xls 家族走 BIFF dense＋formula range，xlsb 走兩趟串流
    // cells reader，ods 走 ODS reader；其餘（含未知副檔名）照舊當 OOXML 試。
    let loaded = match format {
        FileFormat::Xlsb => crate::xlsb::load_xlsb_workbook(path),
        FileFormat::Ods => crate::ods::load_ods_workbook(path),
        FileFormat::Xls | FileFormat::Xlt | FileFormat::Xla => crate::xls::load_xls_workbook(path),
        _ => load_xlsx_workbook(path).map(|workbook| (workbook, LoadSummary::default())),
    };
    loaded.map_err(|error| escalate_container_mismatch(error, format, contradicted))
}

/// 檔首 `Container::HEAD_LEN` bytes 判容器（#125）：與 `csv` 的二進位防呆共用同一個
/// [`Container::from_head`] 判讀；這裡是檔案端的入口。
fn sniff_container(path: &Path) -> Result<Container, IoError> {
    use std::io::Read;

    let mut file = std::fs::File::open(path).map_err(|e| IoError::Read(e.to_string()))?;
    let mut head = [0u8; Container::HEAD_LEN];
    let mut filled = 0;
    while filled < head.len() {
        match file.read(&mut head[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(IoError::Read(e.to_string())),
        }
    }
    Ok(Container::from_head(&head[..filled]))
}

/// 檔首與副檔名預期矛盾時回傳實際容器（#125）；否則 `None`。
///
/// 只有可辨識的 ZIP／OLE 與預期不同才算矛盾：`Text` 只是「偵測不到二進位
/// magic」，可能是文字也可能是認不得的二進位，交給 reader 判定（否則純文字
/// 命名成 `.xlsx` 會誤報副檔名與內容不符）。未知副檔名沒有預期，不讀檔首、
/// 也不比對。
fn contradictory_container(path: &Path, format: FileFormat) -> Result<Option<Container>, IoError> {
    let Some(expected) = format.expected_container() else {
        return Ok(None);
    };
    let actual = sniff_container(path)?;
    Ok((actual != Container::Text && actual != expected).then_some(actual))
}

/// 讀取器失敗後的容器矛盾升級（#125）。
///
/// 只有 [`IoError::Parse`] 會升級：reader 說「讀不懂」，而檔首又與副檔名
/// 預期不符，才是「內容不是 <格式>」。密碼錯誤永遠優先（加密的 OOXML 是
/// OLE，與 `.xlsx` 的 ZIP 預期矛盾，但那要說「有密碼」，不是「副檔名不符」）。
fn escalate_container_mismatch(
    error: IoError,
    format: FileFormat,
    contradicted: Option<Container>,
) -> IoError {
    let IoError::Parse(detail) = error else {
        return error;
    };
    let (Some(actual), Some(label)) = (contradicted, format.label()) else {
        return IoError::Parse(detail);
    };
    IoError::Mismatch {
        format: label,
        detail: format!(
            "檔首是 {}，與副檔名 .{label} 的預期不符；讀取器：{detail}",
            actual
                .log_label()
                .expect("a contradictory container is always binary")
        ),
    }
}

/// 讀取檔案成工作簿：依副檔名分派（CSV／xls／xlsx；其餘當 OOXML 試）。
#[allow(dead_code)]
pub fn load_workbook(path: &Path) -> Result<Workbook, IoError> {
    load_workbook_with_summary(path).map(|(workbook, _)| workbook)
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

/// 讀取 CSV 成一張工作簿（ADR-0020）：一張以檔名去副檔名命名的工作表。
///
/// 欄位型別由 [`Cell::from_field`] 判定（ADR-0026）：拼法不阻擋型別，前導零、
/// 超過 15 位有效數字與 `=` 起頭留文字。
///
/// `limits` 由呼叫端傳入（#116）：production 傳模型上限，邊界測試注入小上限。
fn load_csv_workbook(path: &Path, limits: CsvLimits) -> Result<(Workbook, CsvTruncation), IoError> {
    let file = std::fs::File::open(path).map_err(|e| IoError::Read(e.to_string()))?;
    let parsed = crate::csv::read_rows(BufReader::new(file), limits).map_err(|e| match e {
        crate::csv::CsvError::Io(e) => IoError::Read(e.to_string()),
        // 友善訊息分級（#98）：狀態列只看 Display，offset 留在 payload 進 log。
        crate::csv::CsvError::Utf8 { offset } => {
            IoError::CsvNotUtf8(format!("不是 UTF-8 文字（byte {offset}）"))
        }
        // 檔首是 ZIP／OLE magic（#98、#125）：與副檔名預期不符，走共用的
        // mismatch 分級；magic 類型留在 payload 進 log。
        crate::csv::CsvError::NotCsv { magic } => IoError::Mismatch {
            format: FileFormat::CSV_LABEL,
            detail: format!("檔首是 {magic}，不是 CSV 文字"),
        },
    })?;
    let mut ws = crate::model::Worksheet::new(csv_sheet_name(path));
    for (row, fields) in parsed.rows.iter().enumerate() {
        for (col, field) in fields.iter().enumerate() {
            if field.is_empty() {
                continue;
            }
            let _ = ws.set(row, col, Cell::from_field(field));
        }
    }
    let truncation = CsvTruncation {
        rows: parsed.rows_truncated,
        cols: parsed.cols_truncated,
    };
    Ok((Workbook { sheets: vec![ws] }, truncation))
}

/// 工作表名＝檔名去副檔名：`[]:*?/\` 換 `_`、截到 31 個字元（Excel 上限，
/// 以 char 為單位不切半個 CJK 字）；空則 `Sheet1`。
fn csv_sheet_name(path: &Path) -> String {
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("");
    let name: String = stem
        .chars()
        .map(|c| match c {
            '[' | ']' | ':' | '*' | '?' | '/' | '\\' => '_',
            other => other,
        })
        .take(31)
        .collect();
    if name.is_empty() {
        "Sheet1".to_string()
    } else {
        name
    }
}

/// 讀取 xlsx（值 + 公式字串，樣式/圖表丟棄）。
///
/// 逐表、逐格串流（`XlsxCellReader::next_cell_with_formula`，ADR-0025）：開檔
/// 記憶體與已用格數成正比，不隨最遠兩格的 bounding box 面積展開。串流回的
/// 是絕對位址，直接寫進稀疏 [`Worksheet`]，不再加 range offset。
///
/// - 公式原文：calamine 存無 `=` 頭（如 `A1+1`），此處補 `=` 為模型形式；
///   空公式字串視為沒有公式（快取值非空仍是值格）。
/// - 公式格保留檔案內快取值（重算由提交接縫負責）；快取為空也保留公式格。
/// - 空白 `<c>`（無值、無公式）不進模型。
/// - 非 worksheet 的 sheet（chartsheet／dialogsheet）與任何讀不動的表都留成
///   空表，開檔不失敗（沿用舊 dense 路徑的容忍政策）；超 32 表拒絕報錯
///   （不靜默降級）。
fn load_xlsx_workbook(path: &Path) -> Result<Workbook, IoError> {
    let mut xl: Xlsx<BufReader<std::fs::File>> =
        open_reader(path, calamine::open_workbook_from_rs, |e| {
            matches!(e, XlsxError::Password)
        })?;
    let names = xl.sheet_names();
    if names.is_empty() {
        return Ok(Workbook::new());
    }
    if names.len() > MAX_SHEETS {
        return Err(too_many_sheets_error());
    }
    let mut out = Workbook { sheets: Vec::new() };
    for name in names {
        let mut ws = crate::model::Worksheet::new(name.clone());
        // 舊 dense 路徑對任何單表讀取錯誤都 `unwrap_or_default()`；這裡照舊
        // 吞掉、留空表，不讓一張表讀不動就讓整個檔案開不起來。非 worksheet
        // （chartsheet／dialogsheet）沒有 sheetData，也走同一個分支。
        let Ok(mut reader) = xl.worksheet_cells_reader(&name) else {
            out.sheets.push(ws);
            continue;
        };
        let mut read_failed = false;
        loop {
            let cell = match reader.next_cell_with_formula() {
                Ok(Some(cell)) => cell,
                Ok(None) => break,
                Err(_) => {
                    read_failed = true;
                    break;
                }
            };
            let (row, col) = (cell.pos.0 as usize, cell.pos.1 as usize);
            let value = data_ref_to_value(&cell.value);
            let cell = match cell.formula.as_deref() {
                Some(formula) if !formula.is_empty() => Cell {
                    formula: Some(Formula::new(if formula.starts_with('=') {
                        formula.to_string()
                    } else {
                        format!("={formula}")
                    })),
                    value,
                },
                // 無公式（含空公式字串）且無值：空白 `<c>`，不進模型。
                _ if value == Value::Empty => continue,
                _ => Cell {
                    formula: None,
                    value,
                },
            };
            let _ = ws.set(row, col, cell);
        }
        if read_failed {
            // 與舊路徑一致：讀到一半失敗的表整張留空，不保留半套資料。
            ws = crate::model::Worksheet::new(name);
        }
        out.sheets.push(ws);
    }
    if out.sheets.is_empty() {
        return Ok(Workbook::new());
    }
    Ok(out)
}

/// 全量寫出新 xlsx（含值 + 公式 + 基本樣式，Excel 可開，不原地存回）。
///
/// - 公式：原文 + 引擎快取值（`set_result`），Excel 開啟重算覆蓋。
/// - 基本樣式：日期 `yyyy-mm-dd` 數值格式；其餘無額外樣式。
/// - 空格跳過（稀疏）；非有限數字轉字串（Excel 無 NaN/Inf）。
/// - 空簿（0 表）補一空表，保證 Excel 可開。
pub fn save_workbook(workbook: &Workbook, path: &Path) -> Result<(), IoError> {
    let mut xw = XlsxWorkbook::new();
    let date_fmt = Format::new().set_num_format("yyyy-mm-dd");
    // #49：含格內換行的文字格寫 wrap，Excel 開啟即多行顯示。
    let text_wrap_fmt = Format::new().set_text_wrap();
    let sheets: Vec<&crate::model::Worksheet> = if workbook.sheets.is_empty() {
        // 空簿兜底：呼叫端多為 `Workbook::default()`；此處不改入參，
        // 以臨時空表保證產出可開。
        Vec::new()
    } else {
        workbook.sheets.iter().collect()
    };
    if sheets.is_empty() {
        let ws = xw.add_worksheet();
        ws.set_name("Sheet1")
            .map_err(|e| IoError::Write(e.to_string()))?;
    } else {
        for sh in sheets {
            let ws = xw.add_worksheet();
            ws.set_name(&sh.name)
                .map_err(|e| IoError::Write(e.to_string()))?;
            for ((row, col), cell) in sh.iter_cells() {
                let (r, c) = (row as u32, col as u16);
                if let Some(f) = &cell.formula
                    && Formula::is_formula_str(f.as_str())
                {
                    let res = value_to_result_string(&cell.value);
                    let xf = XlsxFormula::new(f.as_str()).set_result(res);
                    ws.write_formula(r, c, xf)
                        .map_err(|e| IoError::Write(e.to_string()))?;
                    continue;
                }
                match &cell.value {
                    Value::Empty => {}
                    Value::Text(s) => {
                        if s.contains('\n') {
                            ws.write_string_with_format(r, c, s.clone(), &text_wrap_fmt)
                                .map_err(|e| IoError::Write(e.to_string()))?;
                        } else {
                            ws.write_string(r, c, s.clone())
                                .map_err(|e| IoError::Write(e.to_string()))?;
                        }
                    }
                    Value::Number(n) => {
                        if n.is_finite() {
                            ws.write_number(r, c, *n)
                                .map_err(|e| IoError::Write(e.to_string()))?;
                        } else {
                            ws.write_string(r, c, n.to_string())
                                .map_err(|e| IoError::Write(e.to_string()))?;
                        }
                    }
                    Value::Bool(b) => {
                        ws.write_boolean(r, c, *b)
                            .map_err(|e| IoError::Write(e.to_string()))?;
                    }
                    Value::Date(s) => {
                        if let Some((y, m, d)) = parse_ymd(s) {
                            match ExcelDateTime::from_ymd(y, m, d) {
                                Ok(dt) => {
                                    ws.write_date_with_format(r, c, &dt, &date_fmt)
                                        .map_err(|e| IoError::Write(e.to_string()))?;
                                }
                                Err(_) => {
                                    ws.write_string(r, c, s.clone())
                                        .map_err(|e| IoError::Write(e.to_string()))?;
                                }
                            }
                        } else {
                            ws.write_string(r, c, s.clone())
                                .map_err(|e| IoError::Write(e.to_string()))?;
                        }
                    }
                    Value::Error(e) => {
                        // 非公式錯誤無直接寫法，退為顯示字串；
                        // 公式錯誤走上式 `set_result(t="e")`。
                        ws.write_string(r, c, e.to_string())
                            .map_err(|e| IoError::Write(e.to_string()))?;
                    }
                }
            }
        }
    }
    xw.save(path).map_err(|e| IoError::Write(e.to_string()))?;
    Ok(())
}

/// 原檔對應 autosave 路徑：同目錄 `.<stem>.autosave.xlsx`。
///
/// - `report.xlsx` → `.report.autosave.xlsx`；無副檔名亦同。
/// - 無檔名（如 `/tmp/`）則用 `.autosave.xlsx`。
pub fn autosave_path_for(original: &Path) -> PathBuf {
    let stem = original
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("workbook");
    let file = format!(".{stem}.autosave.xlsx");
    match original.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.join(file),
        _ => PathBuf::from(file),
    }
}

/// 上次 autosave 是否已逾 60 秒（`now - last >= 60s` 即該存）。
#[allow(dead_code)]
pub fn autosave_due(last: SystemTime, now: SystemTime) -> bool {
    now.duration_since(last)
        .map(|d| d.as_secs() >= AUTOSAVE_INTERVAL_SECS)
        .unwrap_or(true)
}

/// autosave 寫出（回傳實際路徑）。
#[allow(dead_code)]
pub fn save_autosave(workbook: &Workbook, original: &Path) -> Result<PathBuf, IoError> {
    let dst = autosave_path_for(original);
    save_workbook(workbook, &dst)?;
    Ok(dst)
}

/// 正常存檔後刪除 autosave（缺檔視成功，不報錯）。
pub fn clear_autosave(original: &Path) -> Result<(), IoError> {
    let dst = autosave_path_for(original);
    match std::fs::remove_file(&dst) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(IoError::Write(e.to_string())),
    }
}

/// 正常存檔：寫主檔 + 刪 autosave。
pub fn save_workbook_and_clear_autosave(workbook: &Workbook, path: &Path) -> Result<(), IoError> {
    save_workbook(workbook, path)?;
    clear_autosave(path)?;
    Ok(())
}

/// 啟動檢查：autosave 存在且不比主檔舊（或主檔缺）即需三選，回 `Some(autosave)`。
///
/// 用 `>=` 而非 `>`：粗粒度 FS（秒級）下同秒寫入仍需提示，寧可多問一次
/// 也不靜默丟失；正常存檔會刪 autosave，故無誤報。
#[allow(dead_code)]
pub fn check_recovery(original: &Path) -> Option<PathBuf> {
    let auto_p = autosave_path_for(original);
    let auto_meta = std::fs::metadata(&auto_p).ok()?;
    let auto_mtime = auto_meta.modified().ok()?;
    let orig_meta = std::fs::metadata(original).ok();
    match orig_meta {
        None => Some(auto_p),
        Some(m) => match m.modified() {
            Ok(orig_mtime) => {
                if auto_mtime >= orig_mtime {
                    Some(auto_p)
                } else {
                    None
                }
            }
            Err(_) => Some(auto_p),
        },
    }
}

/// 復原三選。
#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecoveryChoice {
    /// 載入 autosave 為當前簿（不動檔案，待下次正常存檔清）。
    Recover,
    /// 刪 autosave，載入主檔。
    Discard,
    /// 載入 autosave 並另存到指定路徑（主檔不動，autosave 刪）。
    SaveAs(PathBuf),
}

/// 執行三選，回載入後活頁簿（檔案副作用見各變體註）。
#[allow(dead_code)]
pub fn apply_recovery(
    original: &Path,
    autosave: &Path,
    choice: RecoveryChoice,
) -> Result<Workbook, IoError> {
    match choice {
        RecoveryChoice::Recover => load_workbook(autosave),
        RecoveryChoice::Discard => {
            match std::fs::remove_file(autosave) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(IoError::Read(e.to_string())),
            }
            load_workbook(original)
        }
        RecoveryChoice::SaveAs(dst) => {
            let wb = load_workbook(autosave)?;
            save_workbook(&wb, &dst)?;
            match std::fs::remove_file(autosave) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(IoError::Write(e.to_string())),
            }
            Ok(wb)
        }
    }
}

/// 讀 repo 內已提交的 fixture（`tests/fixtures/<relative>`）。
///
/// 測試專用；`xls`／`xlsb`／`ods` 與 crate-root 行為測試共用，不各自複製
/// 路徑拼接。
#[cfg(test)]
pub(crate) fn committed_fixture(relative: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(relative)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Cell, Value};

    fn tmp_path(name: &str) -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("excel-rs-io-{nanos}-{name}"))
    }

    /// 在專屬 temp 目錄寫一個 `.csv` fixture：檔名可控（供工作表名斷言）。
    fn write_csv_fixture(name: &str, content: &[u8]) -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("excel-rs-csv-{nanos}"));
        std::fs::create_dir_all(&dir).expect("create csv fixture dir");
        let path = dir.join(name);
        std::fs::write(&path, content).expect("write csv fixture");
        path
    }

    /// 清掉 fixture 的專屬目錄。
    fn cleanup_csv_fixture(path: &Path) {
        if let Some(dir) = path.parent() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    /// xlsx zip 內某個 part 的文字（zip 檢查用）。
    fn xlsx_part(path: &Path, name: &str) -> String {
        use std::io::Read;
        let file = std::fs::File::open(path).expect("open xlsx");
        let mut archive = zip::ZipArchive::new(file).expect("xlsx is a zip");
        let mut xml = String::new();
        archive
            .by_name(name)
            .unwrap_or_else(|_| panic!("{name} exists"))
            .read_to_string(&mut xml)
            .expect("read xlsx part");
        xml
    }

    /// xlsx 內 `xl/worksheets/sheet1.xml` 的文字（zip 檢查用，#117）。
    fn sheet_xml(path: &Path) -> String {
        xlsx_part(path, "xl/worksheets/sheet1.xml")
    }

    /// sheet XML 內某一格的完整 `<c ...>...</c>` 元素。
    fn cell_xml<'a>(xml: &'a str, reference: &str) -> &'a str {
        let open = format!(r#"<c r="{reference}""#);
        let start = xml.find(&open).unwrap_or_else(|| {
            panic!("cell {reference} missing; got: {xml}");
        });
        let end = xml[start..].find("</c>").expect("cell element closes") + 4;
        &xml[start..start + end]
    }

    /// 截斷邊界測試注入的小上限（#116）：3 列 × 2 欄，取代以 production
    /// 位址空間上限建巨型 fixture。
    const TEST_LIMITS: CsvLimits = CsvLimits { rows: 3, cols: 2 };

    #[test]
    fn csv_row_limit_truncates_at_the_limit_and_reports_flag() {
        // #97（Seam 2）、#116（注入小上限）：4 列只載入前 3 列，列截斷旗標
        // 為真；截斷的資料不進活頁簿。
        let content: String = (0..=TEST_LIMITS.rows).map(|i| format!("r{i}\n")).collect();
        let path = write_csv_fixture("rows.csv", content.as_bytes());
        let (wb, truncation) = load_csv_workbook(&path, TEST_LIMITS).expect("csv must load");
        assert!(
            truncation.rows,
            "{} rows must report row truncation",
            TEST_LIMITS.rows + 1
        );
        assert!(!truncation.cols, "a single column is never truncated");
        assert_eq!(
            wb.sheets[0].iter_cells().count(),
            TEST_LIMITS.rows,
            "only the first {} rows may be loaded",
            TEST_LIMITS.rows
        );
        assert_eq!(
            wb.sheets[0].get(TEST_LIMITS.rows - 1, 0).value,
            Value::Text(format!("r{}", TEST_LIMITS.rows - 1)),
            "the last row within the limit must be loaded"
        );
        assert_eq!(
            wb.sheets[0].get(TEST_LIMITS.rows, 0),
            Cell::default(),
            "the row past the limit must not enter the workbook"
        );
        cleanup_csv_fixture(&path);
    }

    #[test]
    fn csv_column_limit_keeps_first_columns_and_still_reads_next_row() {
        // #97（Seam 2）、#116（注入小上限）：3 欄的 CSV 只載入前 2 欄、欄截斷
        // 旗標為真；超出上限的欄位仍要被吃掉，下一列才能落在正確的列號。
        let wide: Vec<String> = (0..=TEST_LIMITS.cols).map(|c| format!("c{c}")).collect();
        let path = write_csv_fixture(
            "wide.csv",
            format!("{}\nafter\n", wide.join(",")).as_bytes(),
        );
        let (wb, truncation) = load_csv_workbook(&path, TEST_LIMITS).expect("csv must load");
        assert!(
            truncation.cols,
            "{} columns must report column truncation",
            TEST_LIMITS.cols + 1
        );
        assert!(!truncation.rows, "two rows are not row truncation");
        assert_eq!(
            wb.sheets[0].iter_cells().count(),
            TEST_LIMITS.cols + 1,
            "only the first {} fields of row 0 may be stored, plus row 1",
            TEST_LIMITS.cols
        );
        assert_eq!(
            wb.sheets[0].get(0, TEST_LIMITS.cols - 1).value,
            Value::Text(format!("c{}", TEST_LIMITS.cols - 1)),
            "the last column within the limit must be loaded"
        );
        assert_eq!(
            wb.sheets[0].get(0, TEST_LIMITS.cols),
            Cell::default(),
            "the column past the limit must not enter the workbook"
        );
        assert_eq!(
            wb.sheets[0].get(1, 0).value,
            Value::Text("after".to_string()),
            "the rest of an over-wide line must still be consumed"
        );
        cleanup_csv_fixture(&path);
    }

    #[test]
    fn csv_both_limits_report_both_flags() {
        // #97（Seam 2）、#116（注入小上限）：列與欄同時超過上限時兩個旗標都
        // 為真；只載入 3 列 × 2 欄。
        let wide: Vec<String> = (0..=TEST_LIMITS.cols).map(|c| format!("c{c}")).collect();
        let mut content = format!("{}\n", wide.join(","));
        for i in 0..TEST_LIMITS.rows {
            content.push_str(&format!("r{i}\n"));
        }
        let path = write_csv_fixture("both.csv", content.as_bytes());
        let (wb, truncation) = load_csv_workbook(&path, TEST_LIMITS).expect("csv must load");
        assert!(truncation.rows && truncation.cols, "both flags must be set");
        assert_eq!(
            wb.sheets[0].iter_cells().count(),
            TEST_LIMITS.cols + TEST_LIMITS.rows - 1,
            "the wide first row plus the next one-field rows"
        );
        assert_eq!(
            wb.sheets[0].get(0, TEST_LIMITS.cols - 1).value,
            Value::Text(format!("c{}", TEST_LIMITS.cols - 1))
        );
        assert_eq!(wb.sheets[0].get(0, TEST_LIMITS.cols), Cell::default());
        assert!(wb.sheets[0].get(TEST_LIMITS.rows - 1, 0).value != Value::Empty);
        assert_eq!(
            wb.sheets[0].get(TEST_LIMITS.rows, 0),
            Cell::default(),
            "the row past the limit must not enter the workbook"
        );
        cleanup_csv_fixture(&path);
    }

    #[test]
    fn csv_exact_limits_are_not_truncated() {
        // #97（Seam 2）、#116（注入小上限）：剛好 3 列／2 欄不算截斷；3 列
        // 結尾的換行只是該列的結束，不是第 4 列。
        let rows: String = (0..TEST_LIMITS.rows).map(|i| format!("r{i}\n")).collect();
        let row_path = write_csv_fixture("exact-rows.csv", rows.as_bytes());
        let (row_wb, row_flags) =
            load_csv_workbook(&row_path, TEST_LIMITS).expect("exact-rows csv must load");
        assert_eq!(row_flags, CsvTruncation::default());
        assert_eq!(row_wb.sheets[0].iter_cells().count(), TEST_LIMITS.rows);
        cleanup_csv_fixture(&row_path);

        let wide: Vec<String> = (0..TEST_LIMITS.cols).map(|c| format!("c{c}")).collect();
        let col_path = write_csv_fixture("exact-cols.csv", wide.join(",").as_bytes());
        let (col_wb, col_flags) =
            load_csv_workbook(&col_path, TEST_LIMITS).expect("exact-cols csv must load");
        assert_eq!(col_flags, CsvTruncation::default());
        assert_eq!(col_wb.sheets[0].iter_cells().count(), TEST_LIMITS.cols);
        assert_eq!(
            col_wb.sheets[0].get(0, TEST_LIMITS.cols - 1).value,
            Value::Text(format!("c{}", TEST_LIMITS.cols - 1))
        );
        cleanup_csv_fixture(&col_path);
    }

    #[test]
    fn csv_trailing_comma_adds_an_empty_field() {
        // #95（Seam 2）、#116（注入小上限）：尾端逗號多一個空欄位；2 欄再加
        // 尾端逗號即為第 3 欄（欄截斷），1 欄加尾端逗號剛好 2 欄（不算截斷）。
        let full: Vec<String> = (0..TEST_LIMITS.cols).map(|c| format!("c{c}")).collect();
        let overflow = write_csv_fixture(
            "trailing-over.csv",
            format!("{},\n", full.join(",")).as_bytes(),
        );
        let (_, truncation) = load_csv_workbook(&overflow, TEST_LIMITS).expect("csv must load");
        assert_eq!(
            truncation,
            CsvTruncation {
                rows: false,
                cols: true
            },
            "a trailing comma after {} fields must add one more (empty) field",
            TEST_LIMITS.cols
        );
        cleanup_csv_fixture(&overflow);

        let exact: Vec<String> = (0..TEST_LIMITS.cols - 1).map(|c| format!("c{c}")).collect();
        let fits = write_csv_fixture(
            "trailing-exact.csv",
            format!("{},\n", exact.join(",")).as_bytes(),
        );
        let (_, truncation) = load_csv_workbook(&fits, TEST_LIMITS).expect("csv must load");
        assert_eq!(
            truncation,
            CsvTruncation::default(),
            "a trailing comma after {} fields is exactly {} fields",
            TEST_LIMITS.cols - 1,
            TEST_LIMITS.cols
        );
        cleanup_csv_fixture(&fits);
    }

    #[test]
    fn csv_open_maps_rows_and_names_sheet_after_file() {
        // #96（Seam 2）：`.csv` 走 CSV 讀取器；工作表名＝檔名去副檔名；
        // 逗號分欄、LF 分列，第一列是普通資料列。
        let path = write_csv_fixture("people.csv", b"name,city\nalice,taipei\n");
        let wb = load_workbook(&path).expect("csv must load");
        assert_eq!(wb.sheet_count(), 1);
        assert_eq!(wb.sheets[0].name, "people");
        assert_eq!(
            wb.sheets[0].get(0, 0).value,
            Value::Text("name".to_string())
        );
        assert_eq!(
            wb.sheets[0].get(0, 1).value,
            Value::Text("city".to_string())
        );
        assert_eq!(
            wb.sheets[0].get(1, 0).value,
            Value::Text("alice".to_string())
        );
        assert_eq!(
            wb.sheets[0].get(1, 1).value,
            Value::Text("taipei".to_string())
        );
        cleanup_csv_fixture(&path);
    }

    #[test]
    fn csv_quotes_follow_rfc4180_without_rejecting_lenient_files() {
        // #96（Seam 2）：`"` 只在欄位開頭才是引號；`""` 還原一個 `"`；
        // 中段 `"` 是字面；未閉合引號吃到 EOF 不報錯；引號內 CRLF → LF。
        let path = write_csv_fixture(
            "quotes.csv",
            b"\"a,b\",x\n\"\"\"\",y\nab\"cd,z\n\"he said \"\"hi\"\"\",w\n\
              q,\"a\r\nb\"\nlast,\"open\nstill",
        );
        let wb = load_workbook(&path).expect("lenient csv must load");
        assert_eq!(wb.sheets[0].get(0, 0).value, Value::Text("a,b".to_string()));
        assert_eq!(wb.sheets[0].get(1, 0).value, Value::Text("\"".to_string()));
        assert_eq!(
            wb.sheets[0].get(2, 0).value,
            Value::Text("ab\"cd".to_string())
        );
        assert_eq!(
            wb.sheets[0].get(3, 0).value,
            Value::Text("he said \"hi\"".to_string())
        );
        assert_eq!(
            wb.sheets[0].get(4, 1).value,
            Value::Text("a\nb".to_string()),
            "quoted CRLF must normalize to LF"
        );
        assert_eq!(
            wb.sheets[0].get(5, 1).value,
            Value::Text("open\nstill".to_string()),
            "unclosed quote must consume to EOF and keep the newline"
        );
        cleanup_csv_fixture(&path);
    }

    #[test]
    fn csv_line_endings_are_equivalent() {
        // #96（Seam 2）：LF／CRLF／單獨 CR 都是列分隔，結果相同。
        let lf = write_csv_fixture("data.csv", b"a,b\n1,2\n");
        let crlf = write_csv_fixture("data.csv", b"a,b\r\n1,2\r\n");
        let cr = write_csv_fixture("data.csv", b"a,b\r1,2\r");
        let expected = load_workbook(&lf).expect("LF csv must load");
        assert_eq!(
            load_workbook(&crlf).expect("CRLF csv must load"),
            expected,
            "CRLF must read the same as LF"
        );
        assert_eq!(
            load_workbook(&cr).expect("lone-CR csv must load"),
            expected,
            "lone CR must read the same as LF"
        );
        for path in [&lf, &crlf, &cr] {
            cleanup_csv_fixture(path);
        }
    }

    #[test]
    fn csv_leading_bom_is_stripped() {
        // #96（Seam 2）：檔首 UTF-8 BOM 不進第一格。
        let path = write_csv_fixture("bom.csv", b"\xEF\xBB\xBFname,age\nalice,1\n");
        let wb = load_workbook(&path).expect("BOM csv must load");
        assert_eq!(
            wb.sheets[0].get(0, 0).value,
            Value::Text("name".to_string())
        );
        assert_eq!(
            wb.sheets[0].get(1, 0).value,
            Value::Text("alice".to_string())
        );
        cleanup_csv_fixture(&path);
    }

    #[test]
    fn csv_row_and_field_boundaries_match_the_file() {
        // #96（Seam 2）：空白行佔列號但不產生儲存格；空欄位不位移後續欄位；
        // 欄位不 `trim`；最後一列沒有換行照收。
        let blank = write_csv_fixture("blank.csv", b"a\n\nb\n");
        let wb = load_workbook(&blank).expect("blank-row csv must load");
        assert_eq!(wb.sheets[0].get(0, 0).value, Value::Text("a".to_string()));
        assert_eq!(
            wb.sheets[0].get(1, 0).value,
            Value::Empty,
            "blank line must stay empty"
        );
        assert_eq!(
            wb.sheets[0].get(2, 0).value,
            Value::Text("b".to_string()),
            "blank line must occupy its row number"
        );
        assert_eq!(
            wb.sheets[0].iter_cells().count(),
            2,
            "blank line must not create cells"
        );
        cleanup_csv_fixture(&blank);

        let no_newline = write_csv_fixture("tail.csv", b"first\nsecond");
        let with_newline = write_csv_fixture("tail.csv", b"first\nsecond\n");
        let tail = load_workbook(&no_newline).expect("unterminated last row must load");
        assert_eq!(
            tail.sheets[0].get(1, 0).value,
            Value::Text("second".to_string()),
            "last row without newline must be kept"
        );
        assert_eq!(
            tail,
            load_workbook(&with_newline).expect("terminated last row must load"),
            "final newline must not change the rows"
        );
        cleanup_csv_fixture(&no_newline);
        cleanup_csv_fixture(&with_newline);

        let raw = write_csv_fixture("raw.csv", b"  spaced  ,,x\n");
        let wb = load_workbook(&raw).expect("raw csv must load");
        assert_eq!(
            wb.sheets[0].get(0, 0).value,
            Value::Text("  spaced  ".to_string()),
            "fields must not be trimmed"
        );
        assert_eq!(wb.sheets[0].get(0, 1).value, Value::Empty);
        assert_eq!(
            wb.sheets[0].get(0, 2).value,
            Value::Text("x".to_string()),
            "empty field must not shift later columns"
        );
        cleanup_csv_fixture(&raw);
    }

    #[test]
    fn csv_fields_classify_by_value_not_by_display() {
        // #121（ADR-0026）：拼法不再阻擋型別；前導零、精度與 `=` 起頭留文字，
        // `'` 是資料。欄位周邊空白不再保留（`"   "` 是空格子）。
        let path = write_csv_fixture(
            "types.csv",
            b"42,-3.5,2024-01-02,TRUE,00123,6.00\n\
              1e5,true,=SUM(A1:A3),10000000000000000000,,\"   \"\n\
              1000000000000000,'123, 42 \n",
        );
        let wb = load_workbook(&path).expect("typed csv must load");
        let ws = &wb.sheets[0];
        assert_eq!(ws.get(0, 0).value, Value::Number(42.0));
        assert_eq!(ws.get(0, 1).value, Value::Number(-3.5));
        assert_eq!(ws.get(0, 2).value, Value::Date("2024-01-02".to_string()));
        assert_eq!(ws.get(0, 3).value, Value::Bool(true));
        assert_eq!(ws.get(0, 4).value, Value::Text("00123".to_string()));
        assert_eq!(
            ws.get(0, 5).value,
            Value::Number(6.0),
            "a spelling difference must not keep 6.00 as text"
        );
        assert_eq!(
            ws.get(0, 5).value.to_string(),
            "6",
            "6.00 must render without the trailing zeros"
        );
        assert_eq!(
            ws.get(1, 0).value,
            Value::Number(100000.0),
            "1e5 is a number, not text"
        );
        assert_eq!(ws.get(1, 1).value, Value::Bool(true));
        assert_eq!(ws.get(1, 2).value, Value::Text("=SUM(A1:A3)".to_string()));
        assert_eq!(
            ws.get(1, 2).formula,
            None,
            "csv must never produce a formula cell"
        );
        assert_eq!(
            ws.get(1, 3).value,
            Value::Text("10000000000000000000".to_string()),
            "more than 15 significant digits must stay text"
        );
        assert_eq!(ws.get(1, 4).value, Value::Empty);
        assert_eq!(
            ws.get(1, 5).value,
            Value::Empty,
            "whitespace-only field must classify to an empty cell"
        );
        assert_eq!(
            ws.get(2, 0).value,
            Value::Text("1000000000000000".to_string()),
            "16 significant digits must stay text"
        );
        assert_eq!(
            ws.get(2, 1).value,
            Value::Text("'123".to_string()),
            "a leading quote is data, not a text escape"
        );
        assert_eq!(
            ws.get(2, 2).value,
            Value::Number(42.0),
            "a field keeps classifying after the trimmed whitespace is dropped"
        );
        cleanup_csv_fixture(&path);
    }

    #[test]
    fn csv_field_types_survive_save_as_xlsx() {
        // #121 驗收：存成 xlsx 後每個欄位都以分類後的型別寫出，不是重新猜字串。
        let path = write_csv_fixture(
            "save-types.csv",
            b"6.00,00123,1.50,true,=SUM(A1:A3),2024-01-02,42\n",
        );
        let wb = load_workbook(&path).expect("typed csv must load");
        let out = tmp_path("field-types.xlsx");
        save_workbook(&wb, &out).expect("save must succeed");
        let xml = sheet_xml(&out);

        let number = cell_xml(&xml, "A1");
        assert!(
            number.contains("<v>6</v>") && !number.contains("t=\"s\""),
            "6.00 must be written as a numeric cell; got: {number}"
        );
        let text = cell_xml(&xml, "B1");
        assert!(
            text.contains("t=\"s\""),
            "00123 must be written as a string cell; got: {text}"
        );
        let shared = xlsx_part(&out, "xl/sharedStrings.xml");
        assert!(
            shared.contains("00123"),
            "the string cell must keep the leading zero; got: {shared}"
        );
        let spelled = cell_xml(&xml, "C1");
        assert!(
            spelled.contains("<v>1.5</v>") && !spelled.contains("t=\"s\""),
            "1.50 must be written as a numeric cell; got: {spelled}"
        );
        let boolean = cell_xml(&xml, "D1");
        assert!(
            boolean.contains("t=\"b\"") && boolean.contains("<v>1</v>"),
            "true must be written as a boolean cell; got: {boolean}"
        );
        let formula_text = cell_xml(&xml, "E1");
        assert!(
            formula_text.contains("t=\"s\"") && !formula_text.contains("<f>"),
            "a `=` field must stay a string cell, never a formula; got: {formula_text}"
        );
        let date = cell_xml(&xml, "F1");
        assert!(
            date.contains("<v>45293</v>") && !date.contains("t=\"s\""),
            "2024-01-02 must be written as a date serial; got: {date}"
        );
        let plain = cell_xml(&xml, "G1");
        assert!(
            plain.contains("<v>42</v>") && !plain.contains("t=\"s\""),
            "42 must be written as a numeric cell; got: {plain}"
        );
        let _ = std::fs::remove_file(&out);
        cleanup_csv_fixture(&path);
    }

    #[test]
    fn csv_sheet_name_sanitizes_illegal_chars_and_truncates_to_31_chars() {
        // #96（Seam 2）：`[]:*?/\` → `_`；超過 31 字截斷以 char 為單位，
        // 落在 CJK 邊界時不切半個字。
        let illegal = write_csv_fixture("a[]b:c*d?e\\f.csv", b"x\n");
        assert_eq!(
            load_workbook(&illegal)
                .expect("illegal-name csv must load")
                .sheets[0]
                .name,
            "a__b_c_d_e_f"
        );
        cleanup_csv_fixture(&illegal);

        let long_stem = "工作表".repeat(11);
        let long = write_csv_fixture(&format!("{long_stem}.csv"), b"x\n");
        let expected = format!("{}工", "工作表".repeat(10));
        assert_eq!(expected.chars().count(), 31);
        let name = load_workbook(&long)
            .expect("long-name csv must load")
            .sheets[0]
            .name
            .clone();
        assert_eq!(name, expected, "sheet name must truncate at 31 chars");
        cleanup_csv_fixture(&long);
    }

    #[test]
    fn csv_extension_is_case_insensitive() {
        // #96（Seam 2）：`.CSV` 等價；引號證據證明走的是 CSV 讀取器。
        let path = write_csv_fixture("DATA.CSV", b"\"a,b\"\n");
        let wb = load_workbook(&path).expect("uppercase .CSV must load");
        assert_eq!(wb.sheets[0].name, "DATA");
        assert_eq!(wb.sheets[0].get(0, 0).value, Value::Text("a,b".to_string()));
        cleanup_csv_fixture(&path);
    }

    #[test]
    fn csv_validates_utf8_per_field() {
        // #96（Seam 2）：合法 UTF-8（含 CJK）逐欄位讀入；非 UTF-8 開不起來。
        // 友善訊息分級屬 #98，這裡只釘住「拒絕」這個檔案邊界行為。
        let cjk = write_csv_fixture("cjk.csv", "姓名,城市\n小明,台北\n".as_bytes());
        let wb = load_workbook(&cjk).expect("UTF-8 CJK csv must load");
        assert_eq!(
            wb.sheets[0].get(1, 0).value,
            Value::Text("小明".to_string())
        );
        assert_eq!(
            wb.sheets[0].get(1, 1).value,
            Value::Text("台北".to_string())
        );
        cleanup_csv_fixture(&cjk);

        let invalid = write_csv_fixture("invalid.csv", b"ok,\xff\n");
        assert!(
            load_workbook(&invalid).is_err(),
            "non-UTF-8 csv must not load"
        );
        cleanup_csv_fixture(&invalid);
    }

    #[test]
    fn csv_non_utf8_error_shows_friendly_message_and_keeps_offset_in_payload() {
        // #98（Seam 2）：狀態列只給「僅支援 UTF-8 CSV」，byte offset 留在
        // payload 供 log；兩者是不同字串。
        let path = write_csv_fixture("invalid.csv", b"ok,\xff\n");
        let err = load_workbook(&path).expect_err("non-UTF-8 csv must not load");
        assert_eq!(err.to_string(), "不是 UTF-8 文字（僅支援 UTF-8 CSV）");
        match err {
            IoError::CsvNotUtf8(detail) => {
                assert_eq!(detail, "不是 UTF-8 文字（byte 3）");
                assert!(
                    !detail.contains("僅支援"),
                    "payload must stay raw detail, not the friendly display"
                );
            }
            other => panic!("expected csv encoding error, got {other:?}"),
        }
        cleanup_csv_fixture(&path);
    }

    #[test]
    fn csv_non_utf8_past_column_limit_is_rejected() {
        // #95 審查（Seam 2）、#116（注入小上限）：欄上限之後仍逐欄位驗證
        // UTF-8；超限欄位的非 UTF-8 必須讓開檔失敗（友善 Display、offset
        // 留在 payload），不是只記欄截斷就開起來。
        let fields: Vec<&str> = vec!["x"; TEST_LIMITS.cols];
        let mut content = fields.join(",").into_bytes();
        content.extend_from_slice(b",\xff\n");
        let invalid_at = content.len() - 2; // `\xff` 的位置（前面全是 ASCII）
        let path = write_csv_fixture("wide-invalid.csv", &content);
        let err = load_csv_workbook(&path, TEST_LIMITS)
            .expect_err("non-UTF-8 past the column limit must fail");
        assert_eq!(err.to_string(), "不是 UTF-8 文字（僅支援 UTF-8 CSV）");
        match err {
            IoError::CsvNotUtf8(detail) => assert_eq!(
                detail,
                format!("不是 UTF-8 文字（byte {invalid_at}）"),
                "payload must carry the source byte offset"
            ),
            other => panic!("expected csv encoding error, got {other:?}"),
        }
        cleanup_csv_fixture(&path);
    }

    #[test]
    fn csv_zip_or_ole_magic_is_not_csv_and_keeps_magic_in_payload() {
        // #98、#125（Seam 2）：改名成 `.csv` 的 xlsx（ZIP）與 xls（OLE）不進
        // CSV 讀取器；Display 只有友善訊息，magic 類型留在 payload 供 log。
        // CSV 與其他格式共用同一個 mismatch 錯誤與 `Container::from_head`。
        for (name, content, label) in [
            ("zip-disguised.csv", b"PK\x03\x04rest".as_slice(), "ZIP"),
            (
                "ole-disguised.csv",
                b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1rest".as_slice(),
                "OLE",
            ),
        ] {
            let path = write_csv_fixture(name, content);
            let err = load_workbook(&path).expect_err("binary csv must not load");
            assert_eq!(err.to_string(), "內容不是 CSV（副檔名與內容不符？）");
            match err {
                IoError::Mismatch { format, detail } => {
                    assert_eq!(format, "CSV");
                    assert!(
                        detail.contains(label),
                        "payload must name the {label} magic, got: {detail}"
                    );
                    assert!(
                        !detail.contains("副檔名"),
                        "payload must stay raw detail, not the friendly display"
                    );
                }
                other => panic!("expected not-csv error, got {other:?}"),
            }
            cleanup_csv_fixture(&path);
        }
    }

    #[test]
    fn csv_empty_file_opens_one_sheet_named_after_file() {
        // #96（Seam 2）：空檔案不是 `Workbook::new()` 的 Sheet1，而是以檔名
        // 命名的一張空表；空資料不是錯誤。
        let path = write_csv_fixture("empty.csv", b"");
        let wb = load_workbook(&path).expect("empty csv must load");
        assert_eq!(wb.sheet_count(), 1);
        assert_eq!(wb.sheets[0].name, "empty");
        assert_eq!(wb.sheets[0].iter_cells().count(), 0);
        cleanup_csv_fixture(&path);
    }

    #[test]
    fn parse_error_display_is_friendly_without_backend_detail() {
        // #91、#125：損壞／非活頁簿內容（含未知副檔名）的 Display 只給通用
        // 一句，calamine 細節留在 payload 供呼叫端寫 log，不上狀態列。
        let path = tmp_path("not-xlsx.txt");
        std::fs::write(&path, "this is not an xlsx").expect("write corrupt fixture");
        let err = load_workbook(&path).expect_err("garbage must not parse");
        assert_eq!(err.to_string(), "不是有效的活頁簿");
        match err {
            IoError::Parse(detail) => {
                assert!(!detail.is_empty(), "calamine detail must be kept for log");
                assert!(
                    !detail.starts_with("不是有效的活頁簿"),
                    "payload must be the raw detail, not the friendly text"
                );
            }
            other => panic!("expected parse error, got {other:?}"),
        }
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn password_protected_xlsx_reports_password_and_keeps_detail_for_log() {
        // #125（Seam 1）：calamine 的 `XlsxError::Password` 升成一級原因；
        // 讀取器細節（`Password`）留在 payload 供 app 寫 log，不上狀態列。
        let path = committed_fixture("errors/password_protected.xlsx");
        let err = load_workbook(&path).expect_err("password-protected xlsx must not load");
        assert_eq!(err.to_string(), "檔案有密碼保護，無法開啟");
        match err {
            IoError::Password(detail) => assert!(
                detail.contains("Password"),
                "payload must keep the reader detail, got: {detail}"
            ),
            other => panic!("expected password error, got {other:?}"),
        }
    }

    #[test]
    fn ole_content_named_xlsx_reports_a_container_mismatch() {
        // #125（Seam 1）：OLE（xls）內容命名成 `.xlsx`，reader 失敗後以
        // 檔首容器與副檔名預期矛盾升級成 mismatch；magic 與讀取器細節
        // 留在 payload 供 log。
        let path = tmp_path("ole-named.xlsx");
        std::fs::write(&path, b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1rest").expect("write OLE fixture");
        let err = load_workbook(&path).expect_err("OLE content must not parse as xlsx");
        assert_eq!(err.to_string(), "內容不是 xlsx（副檔名與內容不符？）");
        match err {
            IoError::Mismatch { format, detail } => {
                assert_eq!(format, "xlsx");
                assert!(
                    detail.contains("OLE"),
                    "payload must name the head container, got: {detail}"
                );
            }
            other => panic!("expected mismatch error, got {other:?}"),
        }
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn plain_text_named_xlsx_reports_the_generic_failure() {
        // #125（Seam 1）：`Text` 只是「偵測不到二進位 magic」，不是容器
        // 矛盾；純文字命名成 `.xlsx` 得到通用訊息，不是「副檔名與內容不符」。
        let path = tmp_path("plain-named.xlsx");
        std::fs::write(&path, "this is not an xlsx").expect("write text fixture");
        let err = load_workbook(&path).expect_err("text must not parse as xlsx");
        assert_eq!(err.to_string(), "不是有效的活頁簿");
        assert!(
            matches!(err, IoError::Parse(_)),
            "text head must not escalate to a mismatch, got {err:?}"
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn unknown_extension_failure_is_generic_without_a_container_compare() {
        // #125（Seam 1）：未知副檔名當 OOXML 試、沒有預期容器；即使檔首是
        // OLE 也不比對，失敗一律通用訊息。
        let path = tmp_path("mystery.dat");
        std::fs::write(&path, b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1rest").expect("write OLE fixture");
        let err = load_workbook(&path).expect_err("OLE content must not parse as xlsx");
        assert_eq!(err.to_string(), "不是有效的活頁簿");
        assert!(
            matches!(err, IoError::Parse(_)),
            "an unknown extension has no container expectation, got {err:?}"
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn roundtrip_values_and_formulas() {
        // Seam 3 主力：寫出→讀回，值 + 公式字串一致（獨立字面量）。
        use crate::model::Workbook;
        let mut wb = Workbook::new();
        wb.sheets[0].set(0, 0, Cell::from_input("hello")).unwrap();
        wb.sheets[0].set(0, 1, Cell::from_input("42")).unwrap();
        wb.sheets[0].set(0, 2, Cell::from_input("TRUE")).unwrap();
        wb.sheets[0]
            .set(0, 3, Cell::from_input("2024-01-02"))
            .unwrap();
        wb.sheets[0].set(1, 0, Cell::from_input("5")).unwrap();
        wb.sheets[0].set(1, 1, Cell::from_input("=A2*2")).unwrap();
        // 先重算，公式快取值確定。
        {
            let mut seed = crate::formula::all_formula_seed(&wb);
            crate::formula::recalc(&mut wb, &mut seed);
        }
        assert_eq!(
            wb.sheets[0].get(1, 1).value,
            Value::Number(10.0),
            "setup must compute B2=10"
        );

        let path = tmp_path("roundtrip.xlsx");
        save_workbook(&wb, &path).expect("save must succeed");
        let back = load_workbook(&path).expect("load must succeed");
        // 公式字串一致。
        assert_eq!(
            back.sheets[0].get(1, 1).formula.map(|c| c.to_string()),
            wb.sheets[0].get(1, 1).formula.map(|c| c.to_string())
        );
        // 值一致（重算後比對，排除快取 0 假象）。
        let mut back = back;
        {
            let mut seed = crate::formula::all_formula_seed(&back);
            crate::formula::recalc(&mut back, &mut seed);
        }
        for (r, c) in [(0, 0), (0, 1), (0, 2), (0, 3), (1, 0), (1, 1)] {
            assert_eq!(
                back.sheets[0].get(r, c).value,
                wb.sheets[0].get(r, c).value,
                "value mismatch at ({r},{c})"
            );
        }
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn load_summary_wraps_csv_truncation_flags() {
        // #124：載入摘要取代裸 tuple 的截斷旗標；CSV 不填
        // dropped_formulas，只有 #126–#128 的 reader 會填。
        let path = write_csv_fixture("summary.csv", b"a,b\n1,2\n");
        let (_, summary) = load_workbook_with_summary(&path).expect("csv must load");
        assert_eq!(summary, LoadSummary::default());
        cleanup_csv_fixture(&path);
    }

    #[test]
    fn load_formula_cell_is_the_single_formula_gate() {
        // #124 共用接縫（#126–#128 使用）：空/缺公式 → 只有值；可解析 →
        // 補 `=` 的公式格；不可解析或正規化失敗 → 只有值並計入摘要。
        let mut summary = LoadSummary::default();

        let value_only = load_formula_cell(Value::Number(3.0), None, None, &mut summary);
        assert_eq!(
            value_only,
            Cell {
                formula: None,
                value: Value::Number(3.0)
            }
        );
        let empty_raw = load_formula_cell(Value::Number(3.0), Some(""), None, &mut summary);
        assert_eq!(empty_raw, value_only);
        assert_eq!(
            summary.dropped_formulas, 0,
            "empty raw is not a dropped formula"
        );

        let parsed = load_formula_cell(Value::Number(3.0), Some("A1+1"), None, &mut summary);
        assert_eq!(
            parsed.formula.as_ref().map(|f| f.as_str()),
            Some("=A1+1"),
            "a raw formula gets the model's = prefix"
        );
        assert_eq!(parsed.value, Value::Number(3.0));
        assert_eq!(summary.dropped_formulas, 0);

        let unparseable = load_formula_cell(
            Value::Text("cached".to_string()),
            Some("NOPE("),
            None,
            &mut summary,
        );
        assert_eq!(
            unparseable,
            Cell {
                formula: None,
                value: Value::Text("cached".to_string())
            },
            "an unparseable formula falls back to the cached value"
        );
        assert_eq!(summary.dropped_formulas, 1);

        fn strip_ods(raw: &str) -> Option<String> {
            let stripped = raw.strip_prefix("of:=").unwrap_or(raw);
            Some(stripped.to_string())
        }
        let normalized = load_formula_cell(
            Value::Number(2.0),
            Some("of:=1+1"),
            Some(strip_ods),
            &mut summary,
        );
        assert_eq!(
            normalized.formula.as_ref().map(|f| f.as_str()),
            Some("=1+1"),
            "the normalizer decides the formula text"
        );
        let normalizer_failed = load_formula_cell(
            Value::Number(2.0),
            Some("of:=1+1"),
            Some(|_| None),
            &mut summary,
        );
        assert_eq!(normalizer_failed.formula, None);
        assert_eq!(
            summary.dropped_formulas, 2,
            "a failed normalization also counts as dropped"
        );
    }

    #[test]
    fn ooxml_family_extensions_open_like_xlsx() {
        // #124：`.xlsm/.xltx/.xltm/.xlam` 走同一條 xlsx 串流 reader，內容與
        // 同檔名的 `.xlsx` 一致；副檔名不分大小寫；未知副檔名照舊當 OOXML 試。
        use crate::model::Workbook;
        let mut wb = Workbook::new();
        wb.sheets[0].set(0, 0, Cell::from_input("hello")).unwrap();
        wb.sheets[0].set(1, 0, Cell::from_input("21")).unwrap();
        wb.sheets[0].set(1, 1, Cell::from_input("=A2*2")).unwrap();
        wb.add_sheet("Other").unwrap();
        wb.sheets[1].set(0, 0, Cell::from_input("second")).unwrap();
        let mut seed = crate::formula::all_formula_seed(&wb);
        crate::formula::recalc(&mut wb, &mut seed);
        let xlsx = tmp_path("family.xlsx");
        save_workbook(&wb, &xlsx).expect("write xlsx fixture");
        let expected = load_workbook(&xlsx).expect("xlsx fixture must load");
        let bytes = std::fs::read(&xlsx).expect("read xlsx fixture bytes");
        for name in [
            "family.xlsm",
            "family.XLSM",
            "family.xltx",
            "family.xltm",
            "family.xlam",
            "family.Xlsx",
            "mystery.dat",
            "no-extension",
        ] {
            let path = tmp_path(name);
            std::fs::write(&path, &bytes).expect("write OOXML copy");
            let back = load_workbook(&path).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(back, expected, "{name} must open like the .xlsx source");
            assert_eq!(back.sheets.len(), 2, "{name}: sheet count");
            let _ = std::fs::remove_file(&path);
        }
        let _ = std::fs::remove_file(&xlsx);
    }

    #[test]
    fn xlsx_writes_and_reopens_the_last_excel_grid_cell() {
        // #117 驗收：在 XFD1048576 有值的檔案寫得出、zip 的 sheet XML 帶該格
        // 位址，且重新開啟後值還在（單一格，calamine 不會展開大矩形）。
        use crate::model::{MAX_COLS, MAX_ROWS, Workbook};
        let (row, col) = (MAX_ROWS - 1, MAX_COLS - 1);
        let mut wb = Workbook::new();
        wb.sheets[0]
            .set(row, col, Cell::from_input("corner"))
            .unwrap();
        let path = tmp_path("last-cell.xlsx");
        save_workbook(&wb, &path).expect("save must succeed");
        let xml = sheet_xml(&path);
        assert!(
            xml.contains(r#"r="XFD1048576""#),
            "sheet XML must contain the XFD1048576 cell reference; got: {xml}"
        );
        let back = load_workbook(&path).expect("load must succeed");
        assert_eq!(
            back.sheets[0].get(row, col).value,
            Value::Text("corner".to_string()),
            "the last Excel-grid cell must survive save + open"
        );
        assert_eq!(back.sheets[0].iter_cells().count(), 1);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn xlsx_keeps_cells_past_the_old_address_cap() {
        // #117 資料遺失迴歸：舊上限 10,000×256 之後的格曾各自被讀／寫略過。
        use crate::model::Workbook;
        for (name, row, col) in [
            ("past-old-row.xlsx", 10_000, 0),
            ("past-old-col.xlsx", 0, 256),
        ] {
            let mut wb = Workbook::new();
            wb.sheets[0]
                .set(row, col, Cell::from_input("kept"))
                .unwrap();
            let path = tmp_path(name);
            save_workbook(&wb, &path).expect("save must succeed");
            let back = load_workbook(&path).expect("load must succeed");
            assert_eq!(
                back.sheets[0].get(row, col).value,
                Value::Text("kept".to_string()),
                "{name}: cell ({row},{col}) must survive save + open"
            );
            assert_eq!(back.sheets[0].iter_cells().count(), 1);
            let _ = std::fs::remove_file(&path);
        }
    }

    #[test]
    fn xlsx_keeps_the_last_row_and_last_column() {
        // #117 驗收：單獨在 0-based 第 1,048,575 列或第 16,383 欄有值的檔案
        // 可載入、存回。兩軸分開存檔，避免 calamine 的 bounding box 展開。
        use crate::model::{MAX_COLS, MAX_ROWS, Workbook};
        for (name, row, col, want_ref) in [
            ("last-row.xlsx", MAX_ROWS - 1, 0, r#"r="A1048576""#),
            ("last-col.xlsx", 0, MAX_COLS - 1, r#"r="XFD1""#),
        ] {
            let mut wb = Workbook::new();
            wb.sheets[0]
                .set(row, col, Cell::from_input("last"))
                .unwrap();
            let path = tmp_path(name);
            save_workbook(&wb, &path).expect("save must succeed");
            let xml = sheet_xml(&path);
            assert!(
                xml.contains(want_ref),
                "{name}: sheet XML must contain {want_ref}; got: {xml}"
            );
            let back = load_workbook(&path).expect("load must succeed");
            assert_eq!(
                back.sheets[0].get(row, col).value,
                Value::Text("last".to_string()),
                "{name}: cell ({row},{col}) must survive save + open"
            );
            assert_eq!(back.sheets[0].iter_cells().count(), 1);
            let _ = std::fs::remove_file(&path);
        }
    }

    #[test]
    fn xlsx_text_is_never_reclassified_by_csv_rules() {
        // #113 characterization：CSV 的欄位分類（ADR-0026）只適用 CSV。
        // xlsx 的字串格即使長得像數字、布林或公式，讀回仍是文字、沒有公式。
        use crate::model::Workbook;
        let texts = ["42", "00123", "1e5", "TRUE", "=SUM(A1:A2)"];
        let mut wb = Workbook::new();
        for (col, text) in texts.iter().enumerate() {
            wb.sheets[0]
                .set(
                    0,
                    col,
                    Cell {
                        formula: None,
                        value: Value::Text((*text).to_string()),
                    },
                )
                .expect("in bounds");
        }
        let path = tmp_path("text-not-retyped.xlsx");
        save_workbook(&wb, &path).expect("save must succeed");
        let back = load_workbook(&path).expect("load must succeed");
        for (col, text) in texts.iter().enumerate() {
            let cell = back.sheets[0].get(0, col);
            assert_eq!(
                cell.value,
                Value::Text((*text).to_string()),
                "{text:?} must stay text after an xlsx round trip"
            );
            assert_eq!(
                cell.formula, None,
                "{text:?} must not become a formula cell"
            );
        }
        assert_eq!(
            back.sheets[0].iter_cells().count(),
            texts.len(),
            "only the text cells may enter the model"
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn xlsx_loads_32_sheets_and_rejects_33() {
        // #113：loader 層釘住工作表上限——32 表可開，33 表報「工作表超過上限
        // 32」而不靜默降級。
        use crate::model::MAX_SHEETS;
        for count in [MAX_SHEETS, MAX_SHEETS + 1] {
            let mut xw = XlsxWorkbook::new();
            for i in 0..count {
                let ws = xw.add_worksheet();
                ws.set_name(format!("S{}", i + 1))
                    .expect("unique sheet name");
                ws.write_string(0, 0, format!("sheet{i}"))
                    .expect("write marker cell");
            }
            let path = tmp_path(&format!("sheets-{count}.xlsx"));
            xw.save(&path).expect("save fixture");
            if count == MAX_SHEETS {
                let wb = load_workbook(&path).expect("32 sheets must load");
                assert_eq!(wb.sheet_count(), MAX_SHEETS);
                assert_eq!(wb.sheets[0].name, "S1");
                assert_eq!(
                    wb.sheets[MAX_SHEETS - 1].name,
                    format!("S{MAX_SHEETS}"),
                    "the last allowed sheet must be kept"
                );
            } else {
                let err = load_workbook(&path).expect_err("33 sheets must be rejected");
                assert!(
                    err.to_string().contains("工作表超過上限 32"),
                    "expected the sheet-cap message, got: {err}"
                );
            }
            let _ = std::fs::remove_file(&path);
        }
    }

    #[test]
    fn xlsx_chartsheet_opens_as_an_empty_sheet() {
        // #113：chartsheet 沒有 sheetData，照現行容忍政策變成空表，開檔不失敗。
        use rust_xlsxwriter::{Chart, ChartType};
        let mut xw = XlsxWorkbook::new();
        let ws = xw.add_worksheet();
        ws.write_number(0, 0, 10.0).expect("write chart data");
        ws.write_number(1, 0, 20.0).expect("write chart data");
        let mut chart = Chart::new(ChartType::Column);
        chart.add_series().set_values("Sheet1!$A$1:$A$2");
        xw.add_chartsheet()
            .insert_chart(0, 0, &chart)
            .expect("insert chart");
        let path = tmp_path("chartsheet.xlsx");
        xw.save(&path).expect("save fixture");
        let wb = load_workbook(&path).expect("chartsheet must not fail the open");
        assert_eq!(
            wb.sheet_count(),
            2,
            "chartsheet must still appear as a sheet"
        );
        assert_eq!(wb.sheets[0].get(0, 0).value, Value::Number(10.0));
        assert_eq!(
            wb.sheets[1].iter_cells().count(),
            0,
            "chartsheet must become an empty sheet"
        );
        let _ = std::fs::remove_file(&path);
    }

    /// 把 xlsx 的 `xl/worksheets/sheet1.xml` 換成指定 XML（#113 手工 fixture）。
    fn rewrite_sheet1_xml(path: &Path, xml: &str) {
        use std::io::{Read, Write};
        let file = std::fs::File::open(path).expect("open xlsx");
        let mut archive = zip::ZipArchive::new(file).expect("xlsx is a zip");
        let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
        for i in 0..archive.len() {
            let mut entry = archive.by_index(i).expect("zip entry");
            let name = entry.name().to_string();
            let mut data = Vec::new();
            entry.read_to_end(&mut data).expect("read zip entry");
            entries.push((name, data));
        }
        drop(archive);
        let file = std::fs::File::create(path).expect("rewrite xlsx");
        let mut writer = zip::ZipWriter::new(file);
        for (name, data) in entries {
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            writer.start_file(&name, options).expect("start zip entry");
            if name == "xl/worksheets/sheet1.xml" {
                writer.write_all(xml.as_bytes()).expect("write sheet XML");
            } else {
                writer.write_all(&data).expect("copy zip entry");
            }
        }
        writer.finish().expect("finish xlsx");
    }

    #[test]
    fn xlsx_blank_and_empty_formula_cells_follow_the_model_rules() {
        // #113：空白 `<c>` 不進模型；空公式字串視為無公式（快取值非空仍是
        // 值格）；公式格即使快取值為空也保留公式與空值。
        let mut xw = XlsxWorkbook::new();
        xw.add_worksheet();
        let path = tmp_path("blank-cells.xlsx");
        xw.save(&path).expect("save fixture");
        rewrite_sheet1_xml(
            &path,
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <dimension ref="A1:E1"/>
  <sheetData>
    <row r="1">
      <c r="A1"/>
      <c r="B1"><f></f></c>
      <c r="C1"><f></f><v>7</v></c>
      <c r="D1"><f>A1+1</f></c>
      <c r="E1"><v>9</v></c>
    </row>
  </sheetData>
</worksheet>
"#,
        );
        let wb = load_workbook(&path).expect("handcrafted sheet must load");
        let ws = &wb.sheets[0];
        assert_eq!(
            ws.get(0, 0),
            Cell::default(),
            "blank <c> must not enter the model"
        );
        assert_eq!(
            ws.get(0, 1),
            Cell::default(),
            "bodyless formula with no cached value must not enter the model"
        );
        assert_eq!(
            ws.get(0, 2),
            Cell {
                formula: None,
                value: Value::Number(7.0)
            },
            "empty formula text must fall back to the cached value"
        );
        assert_eq!(
            ws.get(0, 3),
            Cell {
                formula: Some(Formula::new("=A1+1")),
                value: Value::Empty
            },
            "a formula-only cell must keep the formula and an empty value"
        );
        assert_eq!(
            ws.get(0, 4).value,
            Value::Number(9.0),
            "a plain value cell must be kept"
        );
        assert_eq!(
            ws.iter_cells().count(),
            3,
            "only C1, D1 and E1 may enter the model"
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn xlsx_unreadable_sheet_opens_as_an_empty_sheet() {
        // #113：舊 dense 路徑對單表讀取錯誤 `unwrap_or_default()`；串流路徑
        // 照舊吞掉，該表留空、其他表不受影響，開檔不失敗。
        let mut xw = XlsxWorkbook::new();
        let broken = xw.add_worksheet();
        broken.set_name("Broken").expect("unique sheet name");
        broken.write_string(0, 0, "gone").expect("write marker");
        let ok = xw.add_worksheet();
        ok.set_name("Data").expect("unique sheet name");
        ok.write_string(0, 0, "kept").expect("write marker");
        let path = tmp_path("broken-sheet.xlsx");
        xw.save(&path).expect("save fixture");
        rewrite_sheet1_xml(
            &path,
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData><row r="1"><c r="A1"><v>1</v>"#,
        );
        let wb = load_workbook(&path).expect("a corrupt sheet must not fail the open");
        assert_eq!(wb.sheet_count(), 2);
        assert_eq!(wb.sheets[0].name, "Broken");
        assert_eq!(
            wb.sheets[0].iter_cells().count(),
            0,
            "the unreadable sheet must stay empty"
        );
        assert_eq!(wb.sheets[1].name, "Data");
        assert_eq!(
            wb.sheets[1].get(0, 0).value,
            Value::Text("kept".to_string()),
            "other sheets must stay readable"
        );
        let _ = std::fs::remove_file(&path);
    }

    /// #113 驗收（不進一般 CI）：只有 A1 與 XFD1048576 兩個值的簿，bounding
    /// box 約 172 億格，dense `Range::from_sparse` 會直接 abort。串流 reader
    /// 下開檔記憶體與已用格數成正比，兩格都讀得到。
    ///
    /// 重現（先編譯，再限制虛擬記憶體跑單一測試；`<hash>` 由 `--no-run` 輸出
    /// 或 `target/release/deps/` 取得）：
    ///
    /// ```text
    /// ./scripts/cargo.sh test --release --no-run
    /// (ulimit -v 524288; ./target/release/deps/excel_rs-<hash> --ignored --exact \
    ///     io::tests::xlsx_opens_a1_and_xfd1048576_under_a_memory_cap --nocapture)
    /// ```
    #[test]
    #[ignore = "manual acceptance: A1 + XFD1048576 under a 512 MB virtual-memory cap"]
    fn xlsx_opens_a1_and_xfd1048576_under_a_memory_cap() {
        use crate::model::{MAX_COLS, MAX_ROWS, Workbook};
        let mut wb = Workbook::new();
        wb.sheets[0]
            .set(0, 0, Cell::from_input("near"))
            .expect("A1 in bounds");
        wb.sheets[0]
            .set(MAX_ROWS - 1, MAX_COLS - 1, Cell::from_input("far"))
            .expect("XFD1048576 in bounds");
        let path = tmp_path("extreme-corners.xlsx");
        save_workbook(&wb, &path).expect("save must succeed");
        let back = load_workbook(&path).expect("the extreme rectangle must load");
        assert_eq!(
            back.sheets[0].get(0, 0).value,
            Value::Text("near".to_string()),
            "A1 must survive"
        );
        assert_eq!(
            back.sheets[0].get(MAX_ROWS - 1, MAX_COLS - 1).value,
            Value::Text("far".to_string()),
            "XFD1048576 must survive"
        );
        assert_eq!(
            back.sheets[0].iter_cells().count(),
            2,
            "only the two used cells may enter the model"
        );
        let _ = std::fs::remove_file(&path);
    }

    /// 產生 50k×300 fixture（另一個 process 執行，供下面純開檔量測使用）。
    #[test]
    #[ignore = "manual measurement: prepare the 50,000 x 300 fixture"]
    fn prepare_sparse_50k_fixture() {
        let path = sparse_50k_fixture_path();
        write_sparse_50k_fixture(&path, &sparse_50k_cells());
        assert!(path.exists(), "fixture must exist after preparation");
    }

    /// #113／#117 驗收（不進一般 CI）：50,000 列 × 300 欄的稀疏簿完整載入、
    /// 逐格比對，不新增 timing assertion。fixture 是四角 + 3,000 散格（A1 的
    /// 角與 `v0` 重疊，實際 3,003 個已用格）。
    ///
    /// 量測方法（fixture 先由另一個 process 產生，第二次執行才是純「開檔」）：
    ///
    /// ```text
    /// ./scripts/cargo.sh test --release --no-run
    /// BIN=$(ls target/release/deps/excel_rs-* | grep -v '\.d$' | head -1)
    /// "$BIN" --ignored --exact io::tests::prepare_sparse_50k_fixture
    /// /usr/bin/time -v "$BIN" --ignored --exact io::tests::sparse_50k_by_300_workbook_loads_losslessly
    /// ```
    ///
    /// 實測（2026-11-05，`--release` test binary，`/usr/bin/time -v`）：
    /// - before（dense `Range::from_sparse`，ADR-0024）：wall 0.35 s、
    ///   peak RSS 479,944 KiB（約 469 MiB；dense range 主導，產生＋開檔同一
    ///   process）。
    /// - after（串流 reader，ADR-0025）：wall < 0.01 s、peak RSS 7,296–
    ///   11,004 KiB（約 7–11 MiB；fixture 由前置 process 產生，只量開檔，
    ///   冷啟動首跑較高）。
    #[test]
    #[ignore = "manual acceptance: 50,000 x 300 sparse workbook (streaming open)"]
    fn sparse_50k_by_300_workbook_loads_losslessly() {
        use std::collections::HashMap;
        let path = sparse_50k_fixture_path();
        assert!(
            path.exists(),
            "run `prepare_sparse_50k_fixture` first: {}",
            path.display()
        );
        let cells = sparse_50k_cells();
        let expected: HashMap<(usize, usize), String> = cells.iter().cloned().collect();
        let back = load_workbook(&path).expect("load must succeed");
        let mut seen = 0usize;
        for ((row, col), cell) in back.sheets[0].iter_cells() {
            let want = expected
                .get(&(row, col))
                .unwrap_or_else(|| panic!("unexpected non-empty cell at ({row},{col})"));
            assert_eq!(
                cell.value,
                Value::Text(want.clone()),
                "cell ({row},{col}) must round-trip"
            );
            seen += 1;
        }
        assert_eq!(
            seen,
            expected.len(),
            "every non-empty cell must survive the round trip"
        );
    }

    /// 50k×300 fixture 的決定性內容：四角 + 3,000 個散格（不鋪滿 1,500 萬
    /// 格；A1 與 `v0` 重疊，去重後 3,003 個已用格）。
    fn sparse_50k_cells() -> Vec<((usize, usize), String)> {
        let mut cells = Vec::new();
        for (i, (r, c)) in [(0, 0), (0, 299), (49_999, 0), (49_999, 299)]
            .into_iter()
            .enumerate()
        {
            cells.push(((r, c), format!("corner{i}")));
        }
        for i in 0..3_000usize {
            let row = (i * 37) % 50_000;
            let col = (i * 91) % 300;
            cells.push(((row, col), format!("v{i}")));
        }
        cells
    }

    /// 固定 fixture 路徑：第二個 process 直接開既有檔，才量得到純開檔峰值。
    fn sparse_50k_fixture_path() -> PathBuf {
        std::env::temp_dir().join("excel-rs-sparse-50000x300-v1.xlsx")
    }

    /// 產生 50k×300 fixture。
    fn write_sparse_50k_fixture(path: &Path, cells: &[((usize, usize), String)]) {
        use crate::model::Workbook;
        let mut wb = Workbook::new();
        for ((row, col), text) in cells {
            wb.sheets[0]
                .set(*row, *col, Cell::from_input(text))
                .expect("in bounds");
        }
        save_workbook(&wb, path).expect("save fixture");
    }

    #[test]
    fn load_crlf_string_normalized_to_lf() {
        // #49：真正含 CRLF / 孤立 CR 的 xlsx 文字值讀入後統一為 LF。
        let path = tmp_path("crlf.xlsx");
        let mut xw = XlsxWorkbook::new();
        let ws = xw.add_worksheet();
        ws.write_string(0, 0, "a\r\nb\rc")
            .expect("write CRLF string");
        xw.save(&path).expect("save fixture");
        let back = load_workbook(&path).expect("load workbook");
        assert_eq!(
            back.sheets[0].get(0, 0).value,
            Value::Text("a\nb\nc".to_string())
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn roundtrip_in_cell_newline_text() {
        // #49：含 LF 的文字格寫出後可讀回，格內換行保留。

        use crate::model::Workbook;
        let mut wb = Workbook::new();
        wb.sheets[0].set(0, 0, Cell::from_input("a\nb\n")).unwrap();
        let path = tmp_path("newline.xlsx");
        save_workbook(&wb, &path).expect("save must succeed");
        let back = load_workbook(&path).expect("load must succeed");
        assert_eq!(
            back.sheets[0].get(0, 0).value,
            Value::Text("a\nb\n".to_string()),
            "in-cell LF must survive roundtrip"
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn roundtrip_escaped_numeric_text_stays_text() {
        // #88：`'` 文字逃生口的長數字寫出後讀回仍是文字值，不被重新解讀成浮點數。
        use crate::model::Workbook;
        let mut wb = Workbook::new();
        wb.sheets[0]
            .set(0, 0, Cell::from_input("'12345678901234567890"))
            .unwrap();
        let path = tmp_path("text-escape.xlsx");
        save_workbook(&wb, &path).expect("save must succeed");
        let back = load_workbook(&path).expect("load must succeed");
        assert_eq!(
            back.sheets[0].get(0, 0).value,
            Value::Text("12345678901234567890".to_string()),
            "escaped digits must round-trip as text"
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn save_newline_text_sets_wrap_text() {
        // #49：只有含格內換行的文字格寫入 wrapText 樣式。
        use crate::model::Workbook;
        use std::io::Read;
        let mut wb = Workbook::new();
        wb.sheets[0].set(0, 0, Cell::from_input("a\nb")).unwrap();
        wb.sheets[0].set(0, 1, Cell::from_input("plain")).unwrap();
        let path = tmp_path("wrap.xlsx");
        save_workbook(&wb, &path).expect("save must succeed");
        let file = std::fs::File::open(&path).expect("open xlsx");
        let mut archive = zip::ZipArchive::new(file).expect("xlsx is a zip");
        let mut styles = String::new();
        archive
            .by_name("xl/styles.xml")
            .expect("styles.xml exists")
            .read_to_string(&mut styles)
            .expect("read styles.xml");
        assert_eq!(
            styles.matches("wrapText=\"1\"").count(),
            1,
            "expected exactly one wrapText style; styles.xml: {styles}"
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn autosave_path_and_interval() {
        // Seam 3 autosave：路徑形狀 + 60 秒間隔（獨立字面量）。
        use std::time::{Duration, SystemTime};
        let orig = PathBuf::from("/tmp/report.xlsx");
        assert_eq!(
            autosave_path_for(&orig),
            PathBuf::from("/tmp/.report.autosave.xlsx")
        );
        let orig2 = PathBuf::from("budget.xlsx");
        assert_eq!(
            autosave_path_for(&orig2),
            PathBuf::from(".budget.autosave.xlsx")
        );
        assert_eq!(AUTOSAVE_INTERVAL_SECS, 60);
        let t0 = SystemTime::now();
        assert!(!autosave_due(t0, t0 + Duration::from_secs(59)));
        assert!(autosave_due(t0, t0 + Duration::from_secs(60)));
        assert!(autosave_due(t0, t0 + Duration::from_secs(61)));
    }

    #[test]
    fn autosave_produced_and_cleared_after_normal_save() {
        // Seam 3 autosave：如期產出；正常存檔後刪除。
        use crate::model::Workbook;
        let dir = std::env::temp_dir().join(format!(
            "excel-rs-auto-{}",
            SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let orig = dir.join("book.xlsx");
        let mut wb = Workbook::new();
        wb.sheets[0].set(0, 0, Cell::from_input("v1")).unwrap();
        save_workbook(&wb, &orig).unwrap();
        // autosave 產出。
        let auto_p = save_autosave(&wb, &orig).unwrap();
        assert_eq!(auto_p, autosave_path_for(&orig));
        assert!(auto_p.exists(), "autosave must exist");
        // 正常存檔後刪除。
        save_workbook_and_clear_autosave(&wb, &orig).unwrap();
        assert!(!auto_p.exists(), "autosave must be cleared after save");
        let _ = std::fs::remove_file(&orig);
        let _ = std::fs::remove_dir(&dir);
    }

    #[test]
    fn recovery_three_choices_end_to_end() {
        // Seam 3 復原三選各走一遍端到端。
        use crate::model::Workbook;
        let dir = std::env::temp_dir().join(format!(
            "excel-rs-rec-{}",
            SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        // Recover：autosave 新 → 載入 autosave。
        let orig = dir.join("w.xlsx");
        let mut wb_old = Workbook::new();
        wb_old.sheets[0].set(0, 0, Cell::from_input("old")).unwrap();
        save_workbook(&wb_old, &orig).unwrap();
        // 確保 mtime 差（sleep 10ms，跨 FS 精度）。
        std::thread::sleep(std::time::Duration::from_millis(20));
        let mut wb_new = Workbook::new();
        wb_new.sheets[0].set(0, 0, Cell::from_input("new")).unwrap();
        let auto_p = save_autosave(&wb_new, &orig).unwrap();
        // mtime 保證 autosave 新（若同秒 FS 精度不足，顯式 touch）。
        let _ = auto_p;
        std::thread::sleep(std::time::Duration::from_millis(20));
        // 重寫 autosave 保證新（同內容，更新 mtime）。
        save_autosave(&wb_new, &orig).unwrap();

        let found = check_recovery(&orig).expect("must need recovery");
        assert_eq!(found, autosave_path_for(&orig));
        let rec = apply_recovery(&orig, &found, RecoveryChoice::Recover).unwrap();
        assert_eq!(
            rec.sheets[0].get(0, 0).value,
            Value::Text("new".to_string())
        );
        assert!(found.exists(), "recover keeps autosave until normal save");

        // SaveAs：載 autosave 另存，主檔不動，autosave 刪。
        let alt = dir.join("alt.xlsx");
        let via = apply_recovery(&orig, &found, RecoveryChoice::SaveAs(alt.clone())).unwrap();
        assert_eq!(
            via.sheets[0].get(0, 0).value,
            Value::Text("new".to_string())
        );
        assert!(alt.exists(), "save-as target must exist");
        assert!(!found.exists(), "save-as must clear autosave");
        let main_back = load_workbook(&orig).unwrap();
        assert_eq!(
            main_back.sheets[0].get(0, 0).value,
            Value::Text("old".to_string()),
            "main must stay old after save-as"
        );

        // Discard：刪 autosave，載主檔。
        save_autosave(&wb_new, &orig).unwrap();
        let found2 = check_recovery(&orig).expect("must need recovery again");
        let disc = apply_recovery(&orig, &found2, RecoveryChoice::Discard).unwrap();
        assert_eq!(
            disc.sheets[0].get(0, 0).value,
            Value::Text("old".to_string())
        );
        assert!(!found2.exists(), "discard must delete autosave");
        assert!(check_recovery(&orig).is_none(), "no recovery after discard");

        let _ = std::fs::remove_file(&orig);
        let _ = std::fs::remove_file(&alt);
        let _ = std::fs::remove_dir(&dir);
    }

    #[test]
    fn error_and_multi_sheet_roundtrip() {
        // 錯誤值 + 多表往返（獨立字面量，非重算 expected）。
        use crate::model::{CellError, Workbook};
        let mut wb = Workbook::new();
        wb.sheets[0].set(0, 0, Cell::from_input("=1/0")).unwrap();
        wb.add_sheet("Data").unwrap();
        wb.sheets[1].set(0, 0, Cell::from_input("7")).unwrap();
        wb.sheets[0]
            .set(1, 0, Cell::from_input("=Data!A1*2"))
            .unwrap();
        {
            let mut seed = crate::formula::all_formula_seed(&wb);
            crate::formula::recalc(&mut wb, &mut seed);
        }
        assert_eq!(wb.sheets[0].get(0, 0).value, Value::Error(CellError::Div0));
        assert_eq!(wb.sheets[0].get(1, 0).value, Value::Number(14.0));
        let path = tmp_path("multi.xlsx");
        save_workbook(&wb, &path).unwrap();
        let mut back = load_workbook(&path).unwrap();
        assert_eq!(back.sheet_count(), 2);
        assert_eq!(back.sheets[1].name, "Data");
        {
            let mut seed = crate::formula::all_formula_seed(&back);
            crate::formula::recalc(&mut back, &mut seed);
        }
        assert_eq!(
            back.sheets[0].get(0, 0).value,
            Value::Error(CellError::Div0)
        );
        assert_eq!(back.sheets[0].get(1, 0).value, Value::Number(14.0));
        assert_eq!(
            back.sheets[0].get(1, 0).formula.map(|c| c.to_string()),
            Some("=Data!A1*2".to_string())
        );
        let _ = std::fs::remove_file(&path);
    }
}
