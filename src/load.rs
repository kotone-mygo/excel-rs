//! 讀取接縫（ADR-0029）：來源合約、Workbook 組裝政策、讀取錯誤與共用 helper。
//!
//! 這個模組不認識任何格式，也不認識分派器（`io`）：格式模組依賴這裡的合約與
//! helper，`io` 只負責「路徑 → 哪個格式」、檔首嗅探與寫入／復原。
//! [`assemble`] 是空簿兜底、`MAX_SHEETS`、單表容忍與摘要合併的唯一實作；
//! 格式模組只提供 [`Source`] 的表名與一次一張表的 Cells（#130）。

use std::io::BufReader;
use std::path::Path;

use calamine::{CellErrorType, Data, DataRef};
use thiserror::Error;

use crate::encoding::{EncodingOutcome, WriteConvention};
use crate::model::{
    Cell, CellError, CellStyle, Formula, MAX_MERGED_AREA, MAX_SHEETS, MergeApplyCounts, MergeRect,
    Value, Workbook, Worksheet,
};

/// 讀取領域錯誤（#91、#124–#128）。
///
/// `Display` 只給使用者看的一級原因；calamine／CSV 的細節留在 payload 供
/// 呼叫端寫 log（`log_detail`）。
#[derive(Debug, Error)]
pub(crate) enum LoadError {
    /// 讀取失敗（開檔、容器嗅探、工作表數上限等）。
    #[error("讀取失敗：{0}")]
    Read(String),
    /// 單表讀取失敗：`assemble` 留一張同名的空表，不讓單表損壞升級成整檔
    /// 錯誤（ADR-0025）。這是來源與組裝之間的訊號，沒有使用者可見的 payload。
    #[error("工作表讀取失敗")]
    Sheet,
    /// 解析失敗（損壞或非活頁簿）：Display 只給使用者可見的通用字串，
    /// calamine 細節留在 payload 供呼叫端寫 log（#91、#125）。
    #[error("不是有效的活頁簿")]
    Parse(String),
    /// 讀取器回報密碼保護（#125）：Display 只給一級原因，讀取器細節留在
    /// payload 供呼叫端寫 log。
    #[error("檔案有密碼保護，無法開啟")]
    Password(String),
    /// CSV 欄位不是指定（或預設 UTF-8）編碼的文字（#98、#138）：Display 只
    /// 說「不是 <編碼> 文字」，byte offset 與細節留在 payload 供呼叫端寫
    /// log（ADR-0029 的分工）。
    #[error("不是 {label} 文字")]
    CsvDecode {
        /// canonical 編碼標籤（`UTF-8`、`big5`）。
        label: &'static str,
        /// byte offset 等細節，只進 log。
        detail: String,
    },
    /// CSV 樣本 UTF-8 解不開、六個候選編碼全部淘汰（#141）：無法判定編碼；
    /// 評分摘要留在 payload 供呼叫端寫 log（ADR-0029 的分工）。
    #[error("無法辨識編碼（請用 --encoding 指定）")]
    CsvEncodingUnidentified(String),
    /// 檔首是 UTF-16 BOM（#142）：不支援 UTF-16，不嘗試解碼；BOM 與讀取器
    /// 細節留在 payload 供呼叫端寫 log（ADR-0029 的分工）。
    #[error("不支援 UTF-16（請另存 UTF-8 CSV）")]
    CsvUtf16(String),
    /// 檔首樣本含 NUL 位元組（#142）：不是 CSV；NUL 位置等細節留在 payload
    /// 供呼叫端寫 log。
    #[error("內容不是 CSV（含 NUL 位元組）")]
    CsvNul(String),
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
    /// 底層細節（供 `app::apply_admitted` 寫 log）；`Display` 只給使用者看。
    pub(crate) fn log_detail(&self) -> Option<&str> {
        match self {
            Self::Parse(detail)
            | Self::Password(detail)
            | Self::CsvDecode { detail, .. }
            | Self::CsvEncodingUnidentified(detail)
            | Self::CsvUtf16(detail)
            | Self::CsvNul(detail)
            | Self::Mismatch { detail, .. } => Some(detail),
            Self::Read(_) | Self::Sheet => None,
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

/// calamine 的合併矩形（0-based inclusive）→ 模型矩形（#168、#174）。
///
/// xlsx 與 xls 的 merge API 都回 `Dimensions`；換算只有這一份，格式模組不
/// 各自複製座標轉換。
pub(crate) fn dimensions_to_merges(
    dimensions: impl IntoIterator<Item = calamine::Dimensions>,
) -> Vec<MergeRect> {
    dimensions
        .into_iter()
        .map(|dimension| {
            MergeRect::new(
                dimension.start.0 as usize,
                dimension.start.1 as usize,
                dimension.end.0 as usize,
                dimension.end.1 as usize,
            )
        })
        .collect()
}

/// 合併載入摘要（#174）：讀不到與降級套用的分類計數。
///
/// 這些計數從不讓單表或整檔失敗：來源讀不到的合併整表丟棄、套用時無效／
/// 重疊／超限的區域逐筆跳過，值都照常載入。`app` 只用這裡的總和組狀態列。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct MergeSummary {
    /// calamine 的合併讀取失敗（XML 錯誤或 panic）而整表沒有合併的次數；
    /// 每張表最多一次。
    pub(crate) read_failures: usize,
    /// 套用時的分類計數（與 [`MergeApplyCounts`] 同一組欄位，不再複製）。
    pub(crate) applies: MergeApplyCounts,
}

impl MergeSummary {
    /// 把一張表的合併摘要併進整份活頁簿的摘要。
    fn merge(&mut self, other: Self) {
        self.read_failures += other.read_failures;
        self.applies.add(other.applies);
    }

    /// 把一次套用的分類計數加進摘要（`assemble` 是唯一呼叫端）。
    fn absorb(&mut self, counts: MergeApplyCounts) {
        self.applies.add(counts);
    }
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
/// `status` 的開檔句只看這個型別；#126–#128 的 reader 用
/// [`load_formula_cell`] 填 `dropped_formulas`，不必各自回傳旗標。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct LoadSummary {
    /// CSV 載入上限造成的截斷。
    pub(crate) truncation: CsvTruncation,
    /// 空字串、無法正規化或解析失敗，因而沒進模型的公式格數。
    pub(crate) dropped_formulas: usize,
    /// 合併讀取與降級套用的分類計數（#174）。
    pub(crate) merges: MergeSummary,
    /// 樣式（填色與字色）讀取與掃描上限的分類計數（#200、#201）。
    pub(crate) styles: StyleSummary,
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
            style: CellStyle {
                fill: None,
                font_colour: None,
                alignment: None,
            },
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
            style: CellStyle {
                fill: None,
                font_colour: None,
                alignment: None,
            },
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
            style: CellStyle {
                fill: None,
                font_colour: None,
                alignment: None,
            },
        }
    } else {
        summary.dropped_formulas += 1;
        Cell {
            formula: None,
            value,
            style: CellStyle {
                fill: None,
                font_colour: None,
                alignment: None,
            },
        }
    }
}

impl LoadSummary {
    /// 把一張表的摘要併進整份活頁簿的摘要。
    ///
    /// 只由 [`assemble`] 在該表讀取成功後呼叫，所以失敗的表不會把部分計數
    /// 洩漏進來。truncation 的兩個旗標是「有沒有截斷」，不是次數，因此用 OR。
    fn merge(&mut self, other: LoadSummary) {
        self.truncation.rows |= other.truncation.rows;
        self.truncation.cols |= other.truncation.cols;
        self.dropped_formulas += other.dropped_formulas;
        self.merges.merge(other.merges);
        self.styles.merge(other.styles);
    }
}

/// 一張表的讀取結果：模型的工作表，加上這張表貢獻的摘要與原始合併矩形。
///
/// 樣式不需要額外欄位：來源已經把填色與字色寫進 `worksheet`，讀取失敗與
/// 掃描略過的計數在 `summary.styles`；能力本身由 `Source::style_support` 在
/// [`assemble`] 一次取用（#200、#201）。
#[derive(Debug)]
pub(crate) struct SheetLoad {
    /// 這張表讀到的 Cells（稀疏）。
    pub(crate) worksheet: Worksheet,
    /// 這張表貢獻的摘要；`assemble` 只在讀取成功時合併。
    pub(crate) summary: LoadSummary,
    /// 來源回報的原始合併矩形（未驗證、未套用；ADR-0029）。`assemble` 是唯一
    /// 的驗證與套用點（[`Worksheet::apply_load_merges_within`]），格式模組不得自己
    /// 套用或清除覆蓋格。xlsb／ods 沒有合併 API，永遠回空清單。
    pub(crate) merges: Vec<MergeRect>,
}

/// 一次開檔的結果（#130）：呼叫端只看這個型別，不再拆 tuple。
#[derive(Debug)]
pub(crate) struct Loaded {
    /// 組裝好的活頁簿。
    pub(crate) workbook: Workbook,
    /// 整份檔案的載入摘要。
    pub(crate) summary: LoadSummary,
    /// 來源的合併讀取能力（ADR-0041）；與 [`LoadSummary`] 的
    /// `merges.read_failures` 一起決定存檔揭露的版本。
    pub(crate) merge_support: MergeSupport,
    /// 來源的樣式讀取能力（#200、#201）；存檔揭露的句子由它與合併能力
    /// （及合併讀取失敗）一起選出，樣式讀取失敗留在開檔狀態列揭露。
    pub(crate) style_support: StyleSupport,
    /// CSV 這次用的檔案編碼與來源（#138）；非文字格式為 `None`。
    pub(crate) encoding: Option<EncodingOutcome>,
    /// 來源檔的寫出慣例（#166；編碼、BOM、換行）；非 CSV 來源為 `None`。
    pub(crate) write_convention: Option<WriteConvention>,
}

/// 來源的合併讀取能力（ADR-0041）：能力屬於 reader，不從副檔名或存檔目標
/// 推導。`assemble` 把它放進 [`Loaded`]，存檔揭露的版本由它與
/// [`MergeSummary::read_failures`] 一起決定。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MergeSupport {
    /// reader 有合併 API；這次讀不讀得到由 [`MergeSummary::read_failures`]
    /// 另外回報。
    Reads,
    /// reader 沒有合併 API（xlsb／ods），或格式本身沒有合併概念（CSV）。
    Unavailable,
}

/// 來源的樣式讀取能力（#200、#201）：填色與字色是兩個維度、同一個能力，
/// 能力屬於 reader，不從副檔名或存檔目標推導。只有 xlsx 讀得到既有的純色
/// 填滿與明確字色。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StyleSupport {
    /// reader 有樣式 API；這次讀不讀得到由 [`StyleSummary`] 另外回報。
    Reads,
    /// reader 沒有樣式 API（xls／xlsb／ods），或格式沒有樣式概念（CSV）。
    Unavailable,
}

/// 樣式載入摘要（#200、#201）：讀取失敗與掃描上限略過的張數。
///
/// 兩者都不讓開檔失敗：值照常載入，該表的填色與字色全無，由開檔狀態列
/// 揭露。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct StyleSummary {
    /// 樣式讀取失敗（XML 壞掉、沒有 styles）而整表沒有樣式的次數；每張表
    /// 最多一次。
    pub(crate) read_failures: usize,
    /// 空白樣式格的掃描超過 bbox 格數上限而停止的張數；每張表最多一次。
    pub(crate) scan_skipped: usize,
}

impl StyleSummary {
    /// 把一張表的樣式摘要併進整份活頁簿的摘要。
    fn merge(&mut self, other: Self) {
        self.read_failures += other.read_failures;
        self.scan_skipped += other.scan_skipped;
    }
}

impl Loaded {
    /// 這次載入的合併讀取失敗張數（#190）；存檔揭露的版本由它與
    /// `merge_support` 一起決定。呼叫端不必深入 `summary`。
    pub(crate) fn merge_read_failures(&self) -> usize {
        self.summary.merges.read_failures
    }
}

/// 格式來源：只提供表名與一次一張表的 Cells。
///
/// 這是讀取接縫的介面（#130）：來源不能自己組 `Workbook`、不能套
/// `MAX_SHEETS`、不能決定空簿兜底；那些政策只存在 [`assemble`]。來源對單表
/// 失敗回 `Err`，`assemble` 會留一張同名的空表（與舊 loader 的容忍政策
/// 相同）。xlsx 是唯一不經過 [`load_formula_cell`] 的來源（ADR-0025）。
pub(crate) trait Source {
    /// 全部表名，順序照檔；`assemble` 在讀任何表之前用它檢查上限。
    fn sheet_names(&mut self) -> Vec<String>;

    /// 讀一張表。`Err` 代表這張表讀不動，呼叫端不保留半套資料。
    fn read_sheet(&mut self, name: &str) -> Result<SheetLoad, LoadError>;

    /// 這個來源讀不讀得到合併區域（ADR-0041）。
    ///
    /// 必填：新 reader 必須自己回答，不能靠預設值把洞留著。xlsx／xls 讀得到，
    /// xlsb／ods 沒有合併 API，CSV 沒有合併概念。
    fn merge_support(&self) -> MergeSupport;

    /// 這個來源讀不讀得到儲存格樣式（填色與字色，#200、#201）。
    ///
    /// 必填：新 reader 必須自己回答。只有 xlsx 的樣式 API 讀得到純色填滿與
    /// 明確字色，其餘來源一律 `Unavailable`。
    fn style_support(&self) -> StyleSupport;

    /// 這次開啟實際使用的檔案編碼（#138）；容器自帶編碼的格式不適用，
    /// 預設回 `None`。CSV 是唯一會回報的來源。
    fn encoding(&self) -> Option<EncodingOutcome> {
        None
    }

    /// 來源檔的寫出慣例（#166）；容器自帶編碼的格式不適用，預設回 `None`。
    fn write_convention(&self) -> Option<WriteConvention> {
        None
    }
}

/// 把來源組裝成 [`Loaded`]：空簿兜底、`MAX_SHEETS`、單表容忍與摘要合併的
/// 唯一實作（#130）。
///
/// 順序是刻意的：先取表名、先拒絕超量，才開始讀任何表（ADR-0025 的 cap
/// 仍在讀取前）。表名為空時回 `Workbook::new()`（一張 `Sheet1`），與舊
/// loader 相同。
pub(crate) fn assemble(source: &mut dyn Source) -> Result<Loaded, LoadError> {
    let merge_support = source.merge_support();
    let style_support = source.style_support();
    let names = source.sheet_names();
    if names.is_empty() {
        return Ok(Loaded {
            workbook: Workbook::new(),
            summary: LoadSummary::default(),
            merge_support,
            style_support,
            encoding: source.encoding(),
            write_convention: source.write_convention(),
        });
    }
    if names.len() > MAX_SHEETS {
        return Err(too_many_sheets_error());
    }
    let mut summary = LoadSummary::default();
    let mut workbook = Workbook {
        sheets: Vec::with_capacity(names.len()),
    };
    for name in names {
        match source.read_sheet(&name) {
            Ok(loaded) => {
                let mut worksheet = loaded.worksheet;
                summary.merge(loaded.summary);
                // 格先載入、合併後套用（套用會清掉覆蓋格；D5）。全簿面積上限
                // 只在這裡算一次：已套用的表加起來之後，這張表還能用多少。
                let available = MAX_MERGED_AREA.saturating_sub(workbook.merged_area_total());
                let counts = worksheet.apply_load_merges_within(loaded.merges, available);
                summary.merges.absorb(counts);
                workbook.sheets.push(worksheet);
            }
            // 與舊 loader 的容忍政策相同：單表讀不動留同名空表，開檔不失敗
            // （ADR-0025）。
            Err(_) => workbook.sheets.push(Worksheet::new(name)),
        }
    }
    Ok(Loaded {
        workbook,
        summary,
        merge_support,
        style_support,
        encoding: source.encoding(),
        write_convention: source.write_convention(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 可設定的假來源：表名、每張表是否失敗、每張表貢獻的摘要、額外格與原始
    /// 合併矩形，以及讀表次數。
    struct FakeSource {
        names: Vec<String>,
        fail: Vec<bool>,
        summaries: Vec<LoadSummary>,
        cells: Vec<Vec<((usize, usize), Cell)>>,
        merges: Vec<Vec<MergeRect>>,
        merge_support: MergeSupport,
        style_support: StyleSupport,
        reads: usize,
    }

    impl FakeSource {
        fn from_names(names: Vec<String>) -> Self {
            let count = names.len();
            Self {
                names,
                fail: vec![false; count],
                summaries: vec![LoadSummary::default(); count],
                cells: vec![Vec::new(); count],
                merges: vec![Vec::new(); count],
                merge_support: MergeSupport::Reads,
                style_support: StyleSupport::Reads,
                reads: 0,
            }
        }
    }

    impl Source for FakeSource {
        fn sheet_names(&mut self) -> Vec<String> {
            self.names.clone()
        }

        fn merge_support(&self) -> MergeSupport {
            self.merge_support
        }

        fn style_support(&self) -> StyleSupport {
            self.style_support
        }

        fn read_sheet(&mut self, name: &str) -> Result<SheetLoad, LoadError> {
            self.reads += 1;
            let index = self
                .names
                .iter()
                .position(|candidate| candidate == name)
                .expect("assemble only asks for names the source reported");
            if self.fail[index] {
                return Err(LoadError::Read(format!("fake sheet failure: {name}")));
            }
            let mut worksheet = Worksheet::new(name);
            worksheet
                .set(0, 0, Cell::from_input(name))
                .expect("the fake sheet's A1 is in bounds");
            for ((row, col), cell) in &self.cells[index] {
                worksheet
                    .set(*row, *col, cell.clone())
                    .expect("fake sheet cells are in bounds");
            }
            Ok(SheetLoad {
                worksheet,
                summary: self.summaries[index],
                merges: self.merges[index].clone(),
            })
        }
    }

    #[test]
    fn assemble_falls_back_to_one_sheet1_when_the_source_has_no_sheets() {
        // 空表名單 → Workbook::new()（一張 Sheet1），不是零張表。
        let mut source = FakeSource::from_names(Vec::new());
        let loaded = assemble(&mut source).expect("an empty source must open");
        assert_eq!(loaded.workbook.sheets.len(), 1);
        assert_eq!(loaded.workbook.sheets[0].name, "Sheet1");
        assert_eq!(loaded.summary, LoadSummary::default());
    }

    #[test]
    fn assemble_reports_the_source_merge_support_in_both_branches() {
        // ADR-0041：能力由來源宣告，assemble 在正常與空表名分支都放進 Loaded。
        let mut source = FakeSource::from_names(vec!["S1".to_string()]);
        source.merge_support = MergeSupport::Unavailable;
        assert_eq!(
            assemble(&mut source).expect("one sheet").merge_support,
            MergeSupport::Unavailable
        );

        let mut empty = FakeSource::from_names(Vec::new());
        empty.merge_support = MergeSupport::Unavailable;
        let loaded = assemble(&mut empty).expect("an empty source must open");
        assert_eq!(loaded.merge_support, MergeSupport::Unavailable);

        let mut readable = FakeSource::from_names(vec!["S1".to_string()]);
        assert_eq!(
            assemble(&mut readable).expect("one sheet").merge_support,
            MergeSupport::Reads,
            "the fake default is Reads"
        );
    }

    #[test]
    fn assemble_reports_the_source_style_support_in_both_branches() {
        // #200／#201：樣式能力由來源宣告，assemble 在正常與空表名分支都放進
        // Loaded。
        let mut source = FakeSource::from_names(vec!["S1".to_string()]);
        source.style_support = StyleSupport::Unavailable;
        assert_eq!(
            assemble(&mut source).expect("one sheet").style_support,
            StyleSupport::Unavailable
        );

        let mut empty = FakeSource::from_names(Vec::new());
        empty.style_support = StyleSupport::Unavailable;
        let loaded = assemble(&mut empty).expect("an empty source must open");
        assert_eq!(loaded.style_support, StyleSupport::Unavailable);

        let mut readable = FakeSource::from_names(vec!["S1".to_string()]);
        assert_eq!(
            assemble(&mut readable).expect("one sheet").style_support,
            StyleSupport::Reads,
            "the fake default is Reads"
        );
    }

    #[test]
    fn assemble_rejects_more_than_max_sheets_before_reading_any_sheet() {
        // cap 在讀任何表之前就拒絕（ADR-0025）：source.reads 必須是 0。
        let names: Vec<String> = (0..=MAX_SHEETS).map(|i| format!("S{i}")).collect();
        let mut source = FakeSource::from_names(names);
        let error = assemble(&mut source).expect_err("33 sheets must be rejected");
        assert_eq!(
            error.to_string(),
            format!("讀取失敗：工作表超過上限 {MAX_SHEETS}")
        );
        assert_eq!(source.reads, 0, "the cap must be checked before reading");
    }

    #[test]
    fn assemble_keeps_a_named_empty_sheet_when_one_sheet_fails() {
        // 單表失敗 → 同名的空表，其他表照常載入，開檔不失敗（ADR-0025）。
        let mut source = FakeSource::from_names(vec!["ok".to_string(), "broken".to_string()]);
        source.fail[1] = true;
        let loaded = assemble(&mut source).expect("a broken sheet must not fail the open");
        let names: Vec<&str> = loaded
            .workbook
            .sheets
            .iter()
            .map(|sheet| sheet.name.as_str())
            .collect();
        assert_eq!(names, ["ok", "broken"]);
        assert_eq!(
            loaded.workbook.sheets[0].get(0, 0).value,
            Value::Text("ok".to_string())
        );
        assert_eq!(loaded.workbook.sheets[1].get(0, 0), Cell::default());
        assert_eq!(loaded.workbook.sheets[1].used_range(), None);
    }

    #[test]
    fn assemble_merges_only_successful_sheet_summaries() {
        // 失敗的表不能洩漏 dropped 計數或 truncation 旗標。
        let mut source = FakeSource::from_names(vec!["ok".to_string(), "broken".to_string()]);
        source.summaries[0] = LoadSummary {
            truncation: CsvTruncation {
                rows: true,
                cols: false,
            },
            dropped_formulas: 2,
            ..LoadSummary::default()
        };
        source.summaries[1] = LoadSummary {
            truncation: CsvTruncation {
                rows: false,
                cols: true,
            },
            dropped_formulas: 5,
            ..LoadSummary::default()
        };
        source.fail[1] = true;
        let loaded = assemble(&mut source).expect("open");
        assert_eq!(loaded.summary.dropped_formulas, 2);
        assert_eq!(
            loaded.summary.truncation,
            CsvTruncation {
                rows: true,
                cols: false
            }
        );
    }

    #[test]
    fn assemble_merges_style_counters_only_from_successful_sheets() {
        // #200／#201：樣式讀取失敗與掃描略過都逐表併入整簿摘要；失敗的表不
        // 洩漏。
        let mut source = FakeSource::from_names(vec![
            "first".to_string(),
            "second".to_string(),
            "broken".to_string(),
        ]);
        source.summaries[0].styles.read_failures = 1;
        source.summaries[1].styles.scan_skipped = 1;
        source.summaries[2].styles.read_failures = 5;
        source.fail[2] = true;
        let loaded = assemble(&mut source).expect("open");
        assert_eq!(
            loaded.summary.styles,
            StyleSummary {
                read_failures: 1,
                scan_skipped: 1,
            }
        );
    }

    #[test]
    fn assemble_ors_truncation_flags_across_sheets() {
        let mut source = FakeSource::from_names(vec!["a".to_string(), "b".to_string()]);
        source.summaries[0] = LoadSummary {
            truncation: CsvTruncation {
                rows: true,
                cols: false,
            },
            dropped_formulas: 1,
            ..LoadSummary::default()
        };
        source.summaries[1] = LoadSummary {
            truncation: CsvTruncation {
                rows: false,
                cols: true,
            },
            dropped_formulas: 2,
            ..LoadSummary::default()
        };
        let loaded = assemble(&mut source).expect("open");
        assert_eq!(loaded.summary.dropped_formulas, 3);
        assert_eq!(
            loaded.summary.truncation,
            CsvTruncation {
                rows: true,
                cols: true
            }
        );
    }

    #[test]
    fn assemble_returns_the_default_summary_for_a_plain_source() {
        // xlsx 型來源：沒有截斷、沒有丟棄公式 → 預設摘要。
        let mut source = FakeSource::from_names(vec!["plain".to_string()]);
        let loaded = assemble(&mut source).expect("open");
        assert_eq!(loaded.summary, LoadSummary::default());
    }

    #[test]
    fn assemble_applies_merges_after_cells_and_clears_covered_values() {
        // #168／ADR-0029：來源只回原始矩形，套用與清除覆蓋格只在 `assemble`。
        let mut source = FakeSource::from_names(vec!["merged".to_string()]);
        source.cells[0] = vec![
            ((0, 1), Cell::from_input("covered")),
            ((0, 2), Cell::from_input("covered")),
        ];
        source.merges[0] = vec![MergeRect::new(0, 0, 0, 2)];
        let loaded = assemble(&mut source).expect("open");
        let sheet = &loaded.workbook.sheets[0];
        assert_eq!(sheet.merges(), &[MergeRect::new(0, 0, 0, 2)]);
        assert_eq!(
            sheet.get(0, 0).value,
            Value::Text("merged".to_string()),
            "the anchor keeps the loaded value"
        );
        assert_eq!(sheet.get(0, 1), Cell::default(), "covered value is cleared");
        assert_eq!(sheet.get(0, 2), Cell::default(), "covered value is cleared");
        assert_eq!(
            loaded.summary.merges.applies.covered_values, 2,
            "the discarded covered values are disclosed in the summary"
        );
    }

    #[test]
    fn assemble_applies_merges_in_file_order_and_drops_invalid_ones() {
        let mut source = FakeSource::from_names(vec!["merged".to_string()]);
        source.cells[0] = vec![((0, 3), Cell::from_input("kept"))];
        source.merges[0] = vec![
            MergeRect::new(0, 0, 0, 2),
            MergeRect::new(0, 2, 0, 3), // 與前者重疊：丟棄，先出現者勝
            MergeRect::new(0, 0, 0, 0), // 單格：丟棄
            MergeRect::new(2, 0, 1, 0), // 反向：丟棄
        ];
        let loaded = assemble(&mut source).expect("open");
        let sheet = &loaded.workbook.sheets[0];
        assert_eq!(
            sheet.merges(),
            &[MergeRect::new(0, 0, 0, 2)],
            "only the first valid region is applied"
        );
        assert_eq!(
            sheet.get(0, 3).value,
            Value::Text("kept".to_string()),
            "a dropped region must not clear its cells"
        );
        assert_eq!(
            loaded.summary.merges.applies.invalid, 2,
            "single-cell and reversed"
        );
        assert_eq!(
            loaded.summary.merges.applies.overlap, 1,
            "the later overlap"
        );
    }

    #[test]
    fn assemble_sums_merge_summaries_and_apply_counts_across_sheets() {
        // #174：每張表的讀取失敗與套用分類都併進整簿摘要；成功表才計入。
        let mut source = FakeSource::from_names(vec![
            "first".to_string(),
            "second".to_string(),
            "broken".to_string(),
        ]);
        source.summaries[0].merges.read_failures = 1;
        source.summaries[1].merges.read_failures = 2;
        source.summaries[2].merges.read_failures = 5;
        source.fail[2] = true;
        source.merges[0] = vec![MergeRect::new(0, 0, 0, 0)];
        source.merges[1] = vec![
            MergeRect::new(0, 0, 0, 1),
            MergeRect::new(0, 1, 0, 2),
            MergeRect::new(1, 0, 1, 2),
        ];
        source.cells[1] = vec![((1, 1), Cell::from_input("covered"))];
        let loaded = assemble(&mut source).expect("open");
        assert_eq!(
            loaded.summary.merges,
            MergeSummary {
                read_failures: 3,
                applies: MergeApplyCounts {
                    invalid: 1,
                    overlap: 1,
                    covered_values: 1,
                    ..MergeApplyCounts::default()
                },
            },
            "read failures and apply counts sum, failed sheets do not leak"
        );
    }

    #[test]
    fn assemble_shares_the_workbook_merge_cap_across_sheets() {
        // #174／ADR-0038：100,000 格是全簿合計。第一張表用掉 90,000 格，
        // 第二張表的 20,000 格不套用，但格子值照常載入。
        let mut source = FakeSource::from_names(vec!["big".to_string(), "more".to_string()]);
        source.merges[0] = vec![MergeRect::new(0, 0, 899, 99)]; // 90,000 cells
        source.merges[1] = vec![MergeRect::new(0, 0, 199, 99)]; // 20,000 cells
        source.cells[1] = vec![((10, 10), Cell::from_input("keep me"))];
        let loaded = assemble(&mut source).expect("open");

        assert_eq!(loaded.summary.merges.applies.over_total, 1);
        assert_eq!(
            loaded.workbook.sheets[0].merges(),
            &[MergeRect::new(0, 0, 899, 99)]
        );
        assert!(
            loaded.workbook.sheets[1].merges().is_empty(),
            "the excess region is skipped, not the whole sheet"
        );
        assert_eq!(
            loaded.workbook.sheets[1].get(10, 10).value,
            Value::Text("keep me".to_string()),
            "a skipped merge must not drop the underlying cell values"
        );
        assert_eq!(
            loaded.workbook.merged_area_total(),
            90_000,
            "the whole-workbook total stays within the shared cap"
        );
    }

    #[test]
    fn assemble_counts_an_oversized_region_without_dropping_its_values() {
        let mut source = FakeSource::from_names(vec!["huge".to_string()]);
        // 1000 × 101 = 101,000 格：幾何合法，但單筆超過全簿 100,000 上限。
        source.merges[0] = vec![MergeRect::new(0, 0, 999, 100)];
        source.cells[0] = vec![((500, 50), Cell::from_input("survives"))];
        let loaded = assemble(&mut source).expect("open");
        assert_eq!(loaded.summary.merges.applies.oversized, 1);
        assert!(loaded.workbook.sheets[0].merges().is_empty());
        assert_eq!(
            loaded.workbook.sheets[0].get(500, 50).value,
            Value::Text("survives".to_string()),
            "an oversized merge is not applied, so its cells are not cleared"
        );
    }

    #[test]
    fn assemble_keeps_no_merges_when_a_sheet_fails() {
        let mut source = FakeSource::from_names(vec!["broken".to_string()]);
        source.merges[0] = vec![MergeRect::new(0, 0, 0, 2)];
        source.fail[0] = true;
        let loaded = assemble(&mut source).expect("open");
        assert!(loaded.workbook.sheets[0].merges().is_empty());
    }

    #[test]
    fn value_mapping_covers_dense_and_streaming_arms() {
        // dense Data（xls／ods）與串流 DataRef（xlsx／xlsb）共用同一組轉換；
        // DataRef 多了 SharedString（ADR-0025）。
        assert_eq!(data_to_value(&Data::Int(3)), Value::Number(3.0));
        assert_eq!(
            data_to_value(&Data::Float(f64::NAN)),
            Value::Text("NaN".to_string())
        );
        assert_eq!(
            data_to_value(&Data::String("a\r\nb".to_string())),
            Value::Text("a\nb".to_string())
        );
        assert_eq!(data_to_value(&Data::Bool(true)), Value::Bool(true));
        assert_eq!(
            data_to_value(&Data::DateTimeIso("2021-01-01T10:00:00".to_string())),
            Value::Date("2021-01-01".to_string())
        );
        assert_eq!(
            data_to_value(&Data::DurationIso("PT1H".to_string())),
            Value::Text("PT1H".to_string())
        );
        assert_eq!(
            data_to_value(&Data::Error(CellErrorType::Div0)),
            Value::Error(CellError::Div0)
        );
        assert_eq!(
            data_ref_to_value(&DataRef::SharedString("x")),
            Value::Text("x".to_string())
        );
        assert_eq!(data_ref_to_value(&DataRef::Float(1.5)), Value::Number(1.5));
        assert_eq!(data_ref_to_value(&DataRef::Empty), Value::Empty);
    }

    #[test]
    fn load_has_no_format_dependency() {
        // 方向：格式模組依賴 load，load 不依賴 io 或任何格式模組（#130）。
        let src = include_str!("load.rs");
        for sibling in ["io", "xls", "xlsb", "ods", "csv", "xlsx"] {
            assert!(
                !src.contains(&format!("crate::{sibling}")),
                "load.rs must not depend on `{sibling}`"
            );
            assert!(
                !src.contains(&format!("super::{sibling}")),
                "load.rs must not depend on `{sibling}`"
            );
        }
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
                value: Value::Number(3.0),
                style: CellStyle {
                    fill: None,
                    font_colour: None,
                    alignment: None
                },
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
                value: Value::Text("cached".to_string()),
                style: CellStyle {
                    fill: None,
                    font_colour: None,
                    alignment: None
                },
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
}
