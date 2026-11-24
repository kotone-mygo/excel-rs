//! 磁碟邊界（#17、#130）：副檔名分派、檔首嗅探、寫入與 autosave 當機還原。
//!
//! 約束：`io` 全權擁有磁碟；`model` 不碰檔案。讀取的組裝政策與錯誤分類在
//! [`crate::load`]：每個格式只提供一個 source（表名＋單表 Cells），
//! `assemble` 負責空簿兜底、`MAX_SHEETS`、單表容忍與摘要合併（ADR-0029）。
//!
//! - 讀：依副檔名分派（#124、ADR-0028）；CSV、xls 家族、xlsb、ods 與 xlsx
//!   各有一個 source，未知副檔名照舊當 OOXML 試。分派前讀檔首判容器只是
//!   reader 失敗後的備援選擇器，不是硬閘門（#125）。
//! - 寫：`io::Writer` 是值（#192、ADR-0042）。`.xlsx` 用 rust_xlsxwriter 全新
//!   寫出（值 + 公式 + 合併 + 基本樣式，Excel 可開，不原地存回）；公式結果
//!   帶自研引擎快取值，Excel 開啟重算。`.csv` 寫指定的工作表值，並沿用
//!   文件的寫出慣例（編碼、BOM、換行）。非存檔格式由 writer 自己拒絕。
//! - autosave：每 60 秒到 `.<name>.autosave.xlsx`；正常存檔後刪除。
//! - 當機還原：開啟時暫存檔不比主檔舊即三選（取回／丟棄／另存）。
//! - umya 不引入（備選，ADR-0002）。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use rust_xlsxwriter::{
    Color, ExcelDateTime, Format, Formula as XlsxFormula, Workbook as XlsxWorkbook,
};

use crate::csv::CsvLimits;
use crate::encoding::{EncodingChoice, WriteConvention};
use crate::format::{Container, Format as FileFormat};
use crate::load::{LoadError, Loaded, assemble};
use crate::model::{
    Address, Formula, MAX_COLS, MAX_MERGED_AREA, MAX_ROWS, Value, Workbook, Worksheet,
};
use thiserror::Error;

/// autosave 間隔（沿 spec：60 秒）。
pub const AUTOSAVE_INTERVAL_SECS: u64 = 60;

/// 寫入與檔案清理的 I/O 錯誤。
///
/// 活頁簿讀取的錯誤在 [`crate::load::LoadError`]；這裡只留寫入與 recovery 的
/// 檔案操作（#130）。
#[derive(Debug, Error)]
pub enum IoError {
    /// 讀取／刪除檔案失敗（僅 recovery 的檔案清理使用）。
    #[error("讀取失敗：{0}")]
    Read(String),
    /// 寫入失敗。
    #[error("寫入失敗：{0}")]
    Write(String),
    /// CSV 寫出時來源編碼表示不了某格的字元（#166）：整次寫出拒絕，磁碟上
    /// 的檔案不變。`address` 是 A1 位址，`encoding` 是 canonical 標籤。
    #[error("{encoding} 無法表示 {address} 的字元")]
    CsvUnencodable {
        /// canonical 編碼標籤（`big5`）。
        encoding: &'static str,
        /// 第一個表示不了的儲存格（A1）。
        address: String,
    },
    /// 目標不是存檔格式（#192）：writer 自己守門，任何呼叫端都不可能把活頁簿
    /// 寫成 `.txt`。顯示 `SAVE_TARGET_REASON` 與路徑，與 `:w` 的拒絕同一句。
    #[error("{}：{}", crate::format::SAVE_TARGET_REASON, .0.display())]
    NotSaveTarget(PathBuf),
}

/// 存檔 writer 的選擇（#192、ADR-0042 §3）：值決定寫哪一種檔案，路徑只守住
/// 存檔格式。CSV 寫哪一張工作表與用什麼慣例也是值的一部分，呼叫端不必再讓
/// `io` 猜（舊的 `SaveOptions`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Writer {
    /// 全簿 xlsx。
    Xlsx,
    /// 作用中工作表的值；其餘工作表、公式與合併不寫（#166、ADR-0038）。
    Csv {
        /// 寫哪一張工作表；越界（含空簿）明確寫空檔，不退回第一張。
        sheet: usize,
        /// 編碼、BOM 與換行。
        convention: WriteConvention,
    },
}

/// 還原三選的錯誤：讀檔走 [`crate::load::LoadError`]，寫檔／刪檔走
/// [`IoError`]（#130）。`Display` 轉內層，使用者可見字串與拆分前相同。
#[derive(Debug, Error)]
pub enum RecoveryError {
    /// 讀取活頁簿失敗。
    #[error(transparent)]
    Load(#[from] crate::load::LoadError),
    /// 寫入或刪除 autosave／主檔失敗。
    #[error(transparent)]
    Io(#[from] IoError),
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

/// 讀取檔案成工作簿 + 載入摘要（非 CSV 的截斷恆為 false；CSV 的編碼以
/// [`EncodingChoice::Auto`] 決定）。
///
/// `app::apply_admitted` 用 [`load_workbook_with_encoding`] 把這次開啟的
/// 編碼傳進來；復原與既有測試仍走這裡（只關心內容或摘要）。副檔名分派由
/// [`FileFormat`] 決定：CSV、xls 家族、xlsb、ods 與 xlsx 各有 source
/// （ADR-0028、ADR-0029），其餘（含未知副檔名）照舊當 OOXML 試。
pub(crate) fn load_workbook_with_summary(path: &Path) -> Result<Loaded, LoadError> {
    load_workbook_with_encoding(path, EncodingChoice::Auto)
}

/// 讀取檔案成工作簿 + 載入摘要，CSV 依 `encoding` 解碼（#138）。
///
/// 編碼只是讀取參數：不進 `admission`、不是文件狀態、不影響另存 xlsx。
pub(crate) fn load_workbook_with_encoding(
    path: &Path,
    encoding: EncodingChoice,
) -> Result<Loaded, LoadError> {
    let format = FileFormat::from_path(path);
    if format == FileFormat::Csv {
        let mut source = crate::csv::CsvSource::open(
            path,
            CsvLimits {
                rows: MAX_ROWS,
                cols: MAX_COLS,
            },
            encoding,
        )?;
        return assemble(&mut source);
    }
    // #125：交給 reader 前先看檔首容器，但只記下「與副檔名預期矛盾」這個
    // 事實；它是失敗後的備援選擇器，不是硬閘門。加密的 OOXML 本身就是 OLE
    // 容器，必須先讓 reader 有機會回報密碼。
    let contradicted = contradictory_container(path, format)?;
    load_non_csv(format, path)
        .map_err(|error| escalate_container_mismatch(error, format, contradicted))
}

/// 非 CSV 的副檔名 → source，再交給 [`assemble`]。
///
/// 每個格式的 source 只提供表名與 Cells；組裝政策不在這裡，也不在格式模組
/// （#130）。
fn load_non_csv(format: FileFormat, path: &Path) -> Result<Loaded, LoadError> {
    match format {
        FileFormat::Xls | FileFormat::Xlt | FileFormat::Xla => {
            let mut source = crate::xls::XlsSource::open(path)?;
            assemble(&mut source)
        }
        FileFormat::Xlsb => {
            let mut source = crate::xlsb::XlsbSource::open(path)?;
            assemble(&mut source)
        }
        FileFormat::Ods => {
            let mut source = crate::ods::OdsSource::open(path)?;
            assemble(&mut source)
        }
        _ => {
            let mut source = crate::xlsx::XlsxSource::open(path)?;
            assemble(&mut source)
        }
    }
}

/// 檔首 `Container::HEAD_LEN` bytes 判容器（#125）：與 `csv` 的二進位防呆共用同一個
/// [`Container::from_head`] 判讀；這裡是檔案端的入口。
fn sniff_container(path: &Path) -> Result<Container, LoadError> {
    use std::io::Read;

    let mut file = std::fs::File::open(path).map_err(|e| LoadError::Read(e.to_string()))?;
    let mut head = [0u8; Container::HEAD_LEN];
    let mut filled = 0;
    while filled < head.len() {
        match file.read(&mut head[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(LoadError::Read(e.to_string())),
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
fn contradictory_container(
    path: &Path,
    format: FileFormat,
) -> Result<Option<Container>, LoadError> {
    let Some(expected) = format.expected_container() else {
        return Ok(None);
    };
    let actual = sniff_container(path)?;
    Ok((actual != Container::Text && actual != expected).then_some(actual))
}

/// 讀取器失敗後的容器矛盾升級（#125）。
///
/// 只有 [`LoadError::Parse`] 會升級：reader 說「讀不懂」，而檔首又與副檔名
/// 預期不符，才是「內容不是 <格式>」。密碼錯誤永遠優先（加密的 OOXML 是
/// OLE，與 `.xlsx` 的 ZIP 預期矛盾，但那要說「有密碼」，不是「副檔名不符」）。
fn escalate_container_mismatch(
    error: LoadError,
    format: FileFormat,
    contradicted: Option<Container>,
) -> LoadError {
    let LoadError::Parse(detail) = error else {
        return error;
    };
    let (Some(actual), Some(label)) = (contradicted, format.label()) else {
        return LoadError::Parse(detail);
    };
    LoadError::Mismatch {
        format: label,
        detail: format!(
            "檔首是 {}，與副檔名 .{label} 的預期不符；讀取器：{detail}",
            actual
                .log_label()
                .expect("a contradictory container is always binary")
        ),
    }
}

/// 讀取檔案成工作簿：依副檔名分派（ADR-0028）；只回內容，摘要丟棄。
pub fn load_workbook(path: &Path) -> Result<Workbook, LoadError> {
    load_workbook_with_summary(path).map(|loaded| loaded.workbook)
}

/// 存檔（#166、#192）：由路徑建 writer——`.csv` 用第 0 張工作表與預設寫出
/// 慣例，`.xlsx` 寫全簿；非存檔格式拒絕。
pub fn save_workbook(workbook: &Workbook, path: &Path) -> Result<(), IoError> {
    let writer = if FileFormat::is_csv(path) {
        Writer::Csv {
            sheet: 0,
            convention: WriteConvention::default(),
        }
    } else {
        Writer::Xlsx
    };
    save_workbook_with(workbook, path, writer)
}

/// 存檔咽喉（#166、#192）：`:w`、復原另存與測試都經過這裡；xlsx 與 csv 的
/// writer 分派只有這一份，非存檔格式由這裡拒絕。
pub(crate) fn save_workbook_with(
    workbook: &Workbook,
    path: &Path,
    writer: Writer,
) -> Result<(), IoError> {
    if !FileFormat::is_save_target(path) {
        return Err(IoError::NotSaveTarget(path.to_path_buf()));
    }
    match writer {
        Writer::Xlsx => save_xlsx(workbook, path),
        Writer::Csv { sheet, convention } => save_csv(workbook, path, sheet, convention),
    }
}

/// 寫出 CSV（#166、#192）：指定工作表的值，套用 `convention`。
///
/// 先在記憶體組好完整位元組再開檔：來源編碼表示不了某格時整次寫出失敗，
/// 磁碟上的檔案原封不動。索引越界不退回第一張，明確寫出空檔。
fn save_csv(
    workbook: &Workbook,
    path: &Path,
    sheet: usize,
    convention: WriteConvention,
) -> Result<(), IoError> {
    let bytes = csv_bytes(workbook.sheets.get(sheet), convention)?;
    std::fs::write(path, bytes).map_err(|e| IoError::Write(e.to_string()))
}

/// 把一張表的值序列化成 CSV 位元組（#166）。
///
/// - 範圍從 A1 到最後一個已用列／欄：CSV 沒有座標，開頭的空列與空欄必須
///   寫出來，重開時位置才會一致。
/// - 公式格寫當下算出的值；錯誤值寫顯示文字；日期 `YYYY-MM-DD`；布林
///   `TRUE`／`FALSE`；數字用最短往返表示；不套顯示格式。
/// - 欄位含逗號、雙引號或換行時依 RFC 4180 加引號、`""` 還原一個 `"`。
/// - BOM 與換行照 [`WriteConvention`]。
fn csv_bytes(sheet: Option<&Worksheet>, convention: WriteConvention) -> Result<Vec<u8>, IoError> {
    let mut out: Vec<u8> = Vec::new();
    if convention.bom {
        out.extend_from_slice(b"\xEF\xBB\xBF");
    }
    let Some(sheet) = sheet else {
        return Ok(out);
    };
    // 每列自己的最後一欄：稀疏表不必為右側空白付出全域欄數的代價。
    // #200：只有填色的格不是 CSV 內容，不撐開列或欄，也不產生幽靈逗號。
    let mut row_last_col: std::collections::BTreeMap<usize, usize> =
        std::collections::BTreeMap::new();
    for ((row, col), cell) in sheet.iter_cells() {
        if !cell.has_formula_or_value() {
            continue;
        }
        row_last_col
            .entry(row)
            .and_modify(|last| *last = (*last).max(col))
            .or_insert(col);
    }
    let Some((&last_row, _)) = row_last_col.iter().next_back() else {
        return Ok(out);
    };
    for row in 0..=last_row {
        if let Some(last_col) = row_last_col.get(&row).copied() {
            for col in 0..=last_col {
                if col > 0 {
                    out.push(b',');
                }
                let field = csv_field(&sheet.get(row, col).value.to_string());
                encode_field(
                    &mut out,
                    &field,
                    convention.encoding,
                    Address::new(0, row, col),
                )?;
            }
        }
        out.extend_from_slice(convention.eol.as_bytes());
    }
    Ok(out)
}

/// RFC 4180 欄位：含逗號、雙引號或換行才加引號，內部的 `"` 寫成 `""`。
fn csv_field(text: &str) -> String {
    if text.chars().any(|ch| matches!(ch, ',' | '"' | '\r' | '\n')) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text.to_string()
    }
}

/// 把一個欄位文字編碼進 `out`；編不進去就整次拒絕並指出格位址（#166）。
fn encode_field(
    out: &mut Vec<u8>,
    field: &str,
    encoding: crate::encoding::FileEncoding,
    address: Address,
) -> Result<(), IoError> {
    if encoding == crate::encoding::FileEncoding::Utf8 {
        out.extend_from_slice(field.as_bytes());
        return Ok(());
    }
    let (bytes, _, had_unmappables) = encoding.encoding().encode(field);
    if had_unmappables {
        return Err(IoError::CsvUnencodable {
            encoding: encoding.label(),
            address: address.to_a1(),
        });
    }
    out.extend_from_slice(&bytes);
    Ok(())
}

/// 全量寫出新 xlsx（含值 + 公式 + 基本樣式，Excel 可開，不原地存回）。
///
/// - 公式：原文 + 引擎快取值（`set_result`），Excel 開啟重算覆蓋。
/// - 合併（#169）：每張表先 `merge_range` 註冊（空字串＋預設格式＝真正的
///   blank），再逐格覆寫錨點；覆蓋格防禦性跳過。全簿面積超過
///   [`MAX_MERGED_AREA`] 直接拒絕，不嘗試註冊超量 blank。
/// - 基本樣式：日期 `yyyy-mm-dd` 數值格式；其餘無額外樣式。
/// - 空格跳過（稀疏）；非有限數字轉字串（Excel 無 NaN/Inf）。
/// - 空簿（0 表）補一空表，保證 Excel 可開。
fn save_xlsx(workbook: &Workbook, path: &Path) -> Result<(), IoError> {
    // #169 / US53：模型維持全簿 100,000 格上限；writer 再守一次，超過就
    // 直接拒絕，不去註冊 10 萬＋個 blank（防禦性，正常路徑不會走到）。
    let merged_area = workbook.merged_area_total();
    if merged_area > MAX_MERGED_AREA {
        return Err(IoError::Write(format!(
            "合併面積 {merged_area} 格超過上限 {MAX_MERGED_AREA}"
        )));
    }
    let mut xw = XlsxWorkbook::new();
    // #200：每個相異（填色、日期、換行）組合一個 `Format`。新的
    // `Format::new()` 會丟掉 numFmt，所以日期與自動換行必須在同一個 Format
    // 上一起帶；快取讓同色的格共用同一個 style。鍵用 `Option<u32>` 是為了
    // 區分「沒有填色」與黑色 `#000000`。
    let mut formats: HashMap<FormatKey, Format> = HashMap::new();
    // #169：沒有填色的合併 blank 用預設格式（不進 XML，重開就是真正的空
    // 格，ADR-0038 §4）。
    let blank_fmt = Format::new();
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
            // #169：先註冊合併再逐格覆寫錨點。模型保證不重疊／非單格／在
            // grid 內；`merge_range` 仍會防禦性檢查，任何錯誤都映射成寫出
            // 錯誤（`xw.save` 不會執行，磁碟上的檔案不變）。
            //
            // #200／#201：合併區域的填色與字色放在 `merge_range` 的 Format
            // （錨點與覆蓋格都由它上色）；錨點值稍後的寫出會換上自己的日期／
            // 換行格式。
            for merge in sh.merges() {
                let anchor = sh.get(merge.top, merge.left);
                let format = match has_style(&anchor) {
                    true => {
                        xlsx_format(&mut formats, anchor.fill, anchor.font_colour, false, false)
                    }
                    false => &blank_fmt,
                };
                ws.merge_range(
                    merge.top as u32,
                    merge.left as u16,
                    merge.bottom as u32,
                    merge.right as u16,
                    "",
                    format,
                )
                .map_err(|e| IoError::Write(e.to_string()))?;
            }
            for ((row, col), cell) in sh.iter_cells() {
                // 防禦性跳過：模型不變量保證覆蓋格恆空；若有殘留也不得覆寫
                // `merge_range` 寫下的 blank。
                if sh.is_covered(row, col) {
                    continue;
                }
                let (r, c) = (row as u32, col as u16);
                if let Some(f) = &cell.formula
                    && Formula::is_formula_str(f.as_str())
                {
                    let res = value_to_result_string(&cell.value);
                    let xf = XlsxFormula::new(f.as_str()).set_result(res);
                    match has_style(cell) {
                        true => ws.write_formula_with_format(
                            r,
                            c,
                            xf,
                            xlsx_format(&mut formats, cell.fill, cell.font_colour, false, false),
                        ),
                        false => ws.write_formula(r, c, xf),
                    }
                    .map_err(|e| IoError::Write(e.to_string()))?;
                    continue;
                }
                match &cell.value {
                    // #200／#201：空值但有填色或字色的格走 `write_blank`，
                    // 樣式才留得下來。
                    Value::Empty => {
                        if has_style(cell) {
                            ws.write_blank(
                                r,
                                c,
                                xlsx_format(
                                    &mut formats,
                                    cell.fill,
                                    cell.font_colour,
                                    false,
                                    false,
                                ),
                            )
                            .map_err(|e| IoError::Write(e.to_string()))?;
                        }
                    }
                    Value::Text(s) => {
                        // #49：含格內換行的文字格寫 wrap，Excel 開啟即多行顯示。
                        let wrap = s.contains('\n');
                        match has_style(cell) || wrap {
                            true => ws.write_string_with_format(
                                r,
                                c,
                                s.clone(),
                                xlsx_format(&mut formats, cell.fill, cell.font_colour, false, wrap),
                            ),
                            false => ws.write_string(r, c, s.clone()),
                        }
                        .map_err(|e| IoError::Write(e.to_string()))?;
                    }
                    Value::Number(n) => {
                        if n.is_finite() {
                            match has_style(cell) {
                                true => ws.write_number_with_format(
                                    r,
                                    c,
                                    *n,
                                    xlsx_format(
                                        &mut formats,
                                        cell.fill,
                                        cell.font_colour,
                                        false,
                                        false,
                                    ),
                                ),
                                false => ws.write_number(r, c, *n),
                            }
                            .map_err(|e| IoError::Write(e.to_string()))?;
                        } else {
                            write_plain_string(ws, &mut formats, cell, r, c, n.to_string())?;
                        }
                    }
                    Value::Bool(b) => {
                        match has_style(cell) {
                            true => ws.write_boolean_with_format(
                                r,
                                c,
                                *b,
                                xlsx_format(
                                    &mut formats,
                                    cell.fill,
                                    cell.font_colour,
                                    false,
                                    false,
                                ),
                            ),
                            false => ws.write_boolean(r, c, *b),
                        }
                        .map_err(|e| IoError::Write(e.to_string()))?;
                    }
                    Value::Date(s) => {
                        if let Some((y, m, d)) = parse_ymd(s) {
                            match ExcelDateTime::from_ymd(y, m, d) {
                                Ok(dt) => {
                                    ws.write_date_with_format(
                                        r,
                                        c,
                                        &dt,
                                        xlsx_format(
                                            &mut formats,
                                            cell.fill,
                                            cell.font_colour,
                                            true,
                                            false,
                                        ),
                                    )
                                    .map_err(|e| IoError::Write(e.to_string()))?;
                                }
                                Err(_) => {
                                    write_plain_string(ws, &mut formats, cell, r, c, s.clone())?
                                }
                            }
                        } else {
                            write_plain_string(ws, &mut formats, cell, r, c, s.clone())?;
                        }
                    }
                    Value::Error(e) => {
                        // 非公式錯誤無直接寫法，退為顯示字串；
                        // 公式錯誤走上式 `set_result(t="e")`。
                        write_plain_string(ws, &mut formats, cell, r, c, e.to_string())?;
                    }
                }
            }
        }
    }
    xw.save(path).map_err(|e| IoError::Write(e.to_string()))?;
    Ok(())
}

/// 一個 xlsx style 的快取鍵：填色、字色、日期格式與自動換行（#200、#201）。
///
/// `fill`／`font_colour` 用 `Option<u32>` 是為了區分「沒有顏色」與黑色
/// `#000000`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct FormatKey {
    /// `0xRRGGBB`；`None` 表示沒有填色。
    fill: Option<u32>,
    /// `0xRRGGBB`；`None` 表示沒有明設字色。
    font_colour: Option<u32>,
    /// 需要 `yyyy-mm-dd` 的數字格式。
    date: bool,
    /// 需要自動換行。
    wrap: bool,
}

/// 取（或建立）一個 xlsx `Format`：填色、字色、日期格式與自動換行。
///
/// 同組合的格共用同一個 style。填色只寫 background，讓 `rust_xlsxwriter`
/// 正規化 成 solid + fgColor（Excel 的 solid 反轉，不可同時設 foreground 與
/// background；ADR-0048 §5）；字色是 `set_font_color`，兩者互不衝突。日期與
/// 換行必須在同一個 `Format` 上，因為新的 `Format::new()` 會丟掉 numFmt
/// （ADR-0049 §5）。
fn xlsx_format(
    formats: &mut HashMap<FormatKey, Format>,
    fill: Option<crate::model::Fill>,
    font_colour: Option<crate::model::FontColour>,
    date: bool,
    wrap: bool,
) -> &Format {
    let key = FormatKey {
        fill: fill.map(crate::model::Fill::rgb),
        font_colour: font_colour.map(crate::model::FontColour::rgb),
        date,
        wrap,
    };
    formats.entry(key).or_insert_with(|| {
        let mut format = Format::new();
        if let Some(fill) = fill {
            format = format.set_background_color(Color::RGB(fill.rgb()));
        }
        if let Some(font_colour) = font_colour {
            format = format.set_font_color(Color::RGB(font_colour.rgb()));
        }
        if date {
            format = format.set_num_format("yyyy-mm-dd");
        }
        if wrap {
            format = format.set_text_wrap();
        }
        format
    })
}

/// 這格需要 Format 嗎（填色或字色）？沒有樣式的格走無格式的寫法。
fn has_style(cell: &crate::model::Cell) -> bool {
    cell.fill.is_some() || cell.font_colour.is_some()
}

/// 把一段文字寫成字串格；有填色或字色時帶同一個 Format。
fn write_plain_string(
    ws: &mut rust_xlsxwriter::Worksheet,
    formats: &mut HashMap<FormatKey, Format>,
    cell: &crate::model::Cell,
    row: u32,
    col: u16,
    text: String,
) -> Result<(), IoError> {
    match has_style(cell) {
        true => ws.write_string_with_format(
            row,
            col,
            text,
            xlsx_format(formats, cell.fill, cell.font_colour, false, false),
        ),
        false => ws.write_string(row, col, text),
    }
    .map(|_| ())
    .map_err(|e| IoError::Write(e.to_string()))
}

/// 原檔對應 autosave 路徑：同目錄 `.<stem>.autosave.xlsx`。
///
/// - `report.xlsx` → `.report.autosave.xlsx`；無副檔名亦同。
/// - 無檔名（如 `/`）則用 `.workbook.autosave.xlsx`。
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

/// `s` 另存（#155）的預填路徑：同目錄 `<stem>.recovered.xlsx`。
///
/// 預設路徑已存在時依序找 `<stem>.recovered-1.xlsx`、`-2`… 的第一個空位，
/// 預設永不覆蓋；無檔名時沿用 autosave 的 `workbook` 兜底。只算路徑形狀與
/// 存在性，不建立檔案；xlsx 白名單與父目錄規則沿用 `:w`（呼叫端／writer 判）。
pub fn recovered_path_for(original: &Path) -> PathBuf {
    let stem = original
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("workbook");
    let dir = original.parent().filter(|p| !p.as_os_str().is_empty());
    let make = |suffix: &str| {
        let file = format!("{stem}{suffix}");
        match dir {
            Some(parent) => parent.join(file),
            None => PathBuf::from(file),
        }
    };
    let base = make(".recovered.xlsx");
    if !base.exists() {
        return base;
    }
    for n in 1u64.. {
        let candidate = make(&format!(".recovered-{n}.xlsx"));
        if !candidate.exists() {
            return candidate;
        }
    }
    unreachable!("the recovered-name suffix space is unbounded")
}

/// 上次 autosave 是否已逾 60 秒（`now - last >= 60s` 即該存）。
pub fn autosave_due(last: SystemTime, now: SystemTime) -> bool {
    now.duration_since(last)
        .map(|d| d.as_secs() >= AUTOSAVE_INTERVAL_SECS)
        .unwrap_or(true)
}

/// autosave 同目錄的 `.tmp` 路徑（寫完 rename 成最終檔名）。
fn autosave_tmp_path(dst: &Path) -> PathBuf {
    let mut os = dst.as_os_str().to_os_string();
    os.push(".tmp");
    PathBuf::from(os)
}

/// autosave 原子寫出（回傳實際路徑）。
///
/// 先寫同目錄 `.<stem>.autosave.xlsx.tmp`，完成後 rename 覆蓋最終檔名；寫入
/// 失敗清除 `.tmp`，舊暫存檔不動（#153）。
pub fn save_autosave(workbook: &Workbook, original: &Path) -> Result<PathBuf, IoError> {
    let dst = autosave_path_for(original);
    let tmp = autosave_tmp_path(&dst);
    // autosave 永遠是 xlsx（#166）：來源是 CSV 也一樣，CSV 存不了公式。
    if let Err(err) = save_xlsx(workbook, &tmp) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    if let Err(err) = std::fs::rename(&tmp, &dst) {
        let _ = std::fs::remove_file(&tmp);
        return Err(IoError::Write(err.to_string()));
    }
    Ok(dst)
}

/// 正常存檔後刪除 autosave（缺檔視成功，不報錯）。
pub fn clear_autosave(original: &Path) -> Result<(), IoError> {
    clear_autosave_at(&autosave_path_for(original))
}

/// 刪除一條已解析的暫存檔路徑（缺檔視成功，不報錯）。
///
/// 寫出接縫回報的失敗事實要帶**暫存檔本身**的路徑（#205、ADR-0053 §3），
/// 所以清除的單位是那條路徑，不是它對應的原檔。
pub(crate) fn clear_autosave_at(autosave: &Path) -> Result<(), IoError> {
    match std::fs::remove_file(autosave) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(IoError::Write(e.to_string())),
    }
}

/// 主檔相對暫存檔的時間關係：當機還原 modal 的「較舊／不存在／時間相同」。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MainFileState {
    /// 主檔存在且比暫存檔舊；mtime 讀不到也視同較舊（寧可多問一次）。
    Older,
    /// 主檔不存在（含新檔的存檔目標）。
    Missing,
    /// 兩者 mtime 相同（粗粒度 FS 的同秒寫入仍提示）。
    SameTime,
}

impl MainFileState {
    /// modal 上的狀態字（契約：較舊／不存在／時間相同）。
    pub fn label(self) -> &'static str {
        match self {
            Self::Older => "較舊",
            Self::Missing => "不存在",
            Self::SameTime => "時間相同",
        }
    }
}

/// `check_recovery` 的結果：畫當機還原 modal 所需的全部事實（#154）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryInfo {
    /// 該主檔對應的暫存檔路徑。
    pub autosave: PathBuf,
    /// 暫存檔的 mtime（modal 的「暫存時間」）。
    pub autosave_time: SystemTime,
    /// 主檔相對暫存檔的時間關係。
    pub main_state: MainFileState,
}

/// 開檔檢查：暫存檔存在且不比主檔舊（或主檔缺／mtime 讀不到）即需還原，
/// 回足以畫 modal 的 [`RecoveryInfo`]。
///
/// 判定本身只有這一份：用 `>=` 而非 `>`，粗粒度 FS（秒級）下同秒寫入仍需
/// 提示，寧可多問一次也不靜默丟失；正常存檔會刪 autosave，故無誤報。
pub fn check_recovery(original: &Path) -> Option<RecoveryInfo> {
    let autosave = autosave_path_for(original);
    let autosave_time = std::fs::metadata(&autosave).ok()?.modified().ok()?;
    let main_state = match std::fs::metadata(original) {
        Ok(meta) => match meta.modified() {
            Ok(main_time) if main_time > autosave_time => return None,
            Ok(main_time) if main_time == autosave_time => MainFileState::SameTime,
            // 主檔較舊，或 mtime 讀不到：視同較舊。
            Ok(_) | Err(_) => MainFileState::Older,
        },
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => MainFileState::Missing,
        // metadata 失敗但不是缺檔：mtime 讀不到，視同較舊。
        Err(_) => MainFileState::Older,
    };
    Some(RecoveryInfo {
        autosave,
        autosave_time,
        main_state,
    })
}

/// 還原三選。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecoveryChoice {
    /// 載入 autosave 為當前簿（不動檔案，待下次正常存檔清）。
    Recover,
    /// 載入主檔成功後刪 autosave；主檔讀失敗則不刪（#155）。
    ///
    /// `app` 的 `d` 走 `apply_admitted_now`（保留那次開啟的編碼，且
    /// `Admitted::New` 不讀主檔），所以這個變體只由本模組的介面測試建構；
    /// binary crate 的一般建置仍需要 allow。
    #[allow(dead_code)]
    Discard,
    /// 載入 autosave 並另存到指定路徑（主檔不動，autosave 刪；#155）。
    SaveAs(PathBuf),
}

/// 執行三選，回載入後活頁簿（檔案副作用見各變體註）。
pub fn apply_recovery(
    original: &Path,
    autosave: &Path,
    choice: RecoveryChoice,
) -> Result<Workbook, RecoveryError> {
    match choice {
        RecoveryChoice::Recover => Ok(load_workbook(autosave)?),
        RecoveryChoice::Discard => {
            // #155：先成功載入主檔，才刪暫存檔；主檔讀失敗時暫存檔（安全網）
            // 必須原封不動。順序由呼叫端保證，這裡也照同一順序做。
            let workbook = load_workbook(original)?;
            match std::fs::remove_file(autosave) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(IoError::Read(e.to_string()).into()),
            }
            Ok(workbook)
        }
        RecoveryChoice::SaveAs(dst) => {
            let wb = load_workbook(autosave)?;
            save_workbook(&wb, &dst)?;
            match std::fs::remove_file(autosave) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(IoError::Write(e.to_string()).into()),
            }
            Ok(wb)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::encoding::{FileEncoding, LineEnding};
    use crate::load::{LoadSummary, Loaded};
    use crate::model::{Cell, CellError, Fill, FontColour, MAX_MERGED_AREA, MergeRect, Value};
    use crate::test_support::{
        TempDir, cell_xml, cleanup_csv_fixture, committed_fixture, instant, set_mtime, sheet_xml,
        tmp_path, write_csv_fixture, xlsx_part,
    };

    /// autosave 原子替換的 `.tmp` 同目錄路徑（測試獨立推導，不呼叫私有 helper）。
    fn autosave_tmp_path(auto: &Path) -> PathBuf {
        let mut os = auto.as_os_str().to_os_string();
        os.push(".tmp");
        PathBuf::from(os)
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
        // #98（Seam 2）：狀態列只給「不是 UTF-8 文字」，byte offset 留在
        // payload 供 log；兩者是不同字串。
        let path = write_csv_fixture("invalid.csv", b"ok,\xff\n");
        let err = load_workbook(&path).expect_err("non-UTF-8 csv must not load");
        assert_eq!(err.to_string(), "不是 UTF-8 文字");
        match err {
            LoadError::CsvDecode { label, detail } => {
                assert_eq!(label, "UTF-8");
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
                LoadError::Mismatch { format, detail } => {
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
    fn csv_write_quotes_rfc4180_fields_and_writes_values() {
        // #166（Seam 2）：CSV writer 寫值不寫公式；逗號、雙引號與換行依
        // RFC 4180 加引號；數字、布林、日期、錯誤各有顯示字。
        let mut wb = Workbook::new();
        let sh = &mut wb.sheets[0];
        sh.set(0, 0, Cell::from_input("plain")).unwrap();
        sh.set(0, 1, Cell::from_input("has,comma")).unwrap();
        sh.set(0, 2, Cell::from_input("has \"quote\"")).unwrap();
        sh.set(
            0,
            3,
            Cell {
                formula: None,
                value: Value::Text("line\nbreak".to_string()),
                fill: None,
                font_colour: None,
            },
        )
        .unwrap();
        sh.set(1, 0, Cell::from_input("42.5")).unwrap();
        sh.set(1, 1, Cell::from_input("true")).unwrap();
        sh.set(1, 2, Cell::from_input("2024-01-02")).unwrap();
        sh.set(
            1,
            3,
            Cell {
                formula: None,
                value: Value::Error(CellError::Div0),
                fill: None,
                font_colour: None,
            },
        )
        .unwrap();
        sh.set(
            2,
            0,
            Cell {
                formula: Some(Formula::new("=1+7")),
                value: Value::Number(8.0),
                fill: None,
                font_colour: None,
            },
        )
        .unwrap();

        let out = tmp_path("writer-quotes.csv");
        save_workbook(&wb, &out).expect("csv save must succeed");
        let expected = concat!(
            "plain,\"has,comma\",\"has \"\"quote\"\"\",\"line\nbreak\"\n",
            "42.5,TRUE,2024-01-02,#DIV/0!\n",
            "8\n"
        );
        assert_eq!(
            String::from_utf8(std::fs::read(&out).unwrap()).expect("utf-8 output"),
            expected
        );
        let _ = std::fs::remove_file(&out);
    }

    #[test]
    fn csv_write_follows_the_source_encoding_eol_and_bom() {
        // #166（Seam 2）：寫出慣例沿用來源檔——Big5＋CRLF 寫回仍是 Big5、
        // 仍是 CRLF；UTF-8 無 BOM 不會長出 BOM。
        let big5 = encoding_rs::BIG5
            .encode("姓名,備註\r\n小明,ok\r\n")
            .0
            .into_owned();
        let big5_path = write_csv_fixture("source-big5.csv", &big5);
        let loaded = load_workbook_with_summary(&big5_path).expect("big5 csv must load");
        let convention = loaded
            .write_convention
            .expect("csv source has a convention");
        assert_eq!(convention.encoding, FileEncoding::Big5);
        assert!(!convention.bom);
        assert_eq!(convention.eol, LineEnding::CrLf);
        let out = tmp_path("writer-big5.csv");
        save_workbook_with(
            &loaded.workbook,
            &out,
            Writer::Csv {
                sheet: 0,
                convention,
            },
        )
        .expect("big5 csv save must succeed");
        assert_eq!(
            std::fs::read(&out).unwrap(),
            big5,
            "Big5 + CRLF must round-trip byte for byte"
        );
        let _ = std::fs::remove_file(&out);
        cleanup_csv_fixture(&big5_path);

        let utf8_path = write_csv_fixture("source-utf8.csv", b"a,b\n1,2\n");
        let loaded = load_workbook_with_summary(&utf8_path).expect("utf-8 csv must load");
        let convention = loaded
            .write_convention
            .expect("csv source has a convention");
        assert!(!convention.bom, "a BOM-less source must stay BOM-less");
        let out = tmp_path("writer-utf8.csv");
        save_workbook_with(
            &loaded.workbook,
            &out,
            Writer::Csv {
                sheet: 0,
                convention,
            },
        )
        .expect("utf-8 csv save must succeed");
        assert_eq!(std::fs::read(&out).unwrap(), b"a,b\n1,2\n");
        let _ = std::fs::remove_file(&out);
        cleanup_csv_fixture(&utf8_path);
    }

    #[test]
    fn csv_write_preserves_bom_and_eol_when_the_encoding_is_overridden() {
        // #166（Seam 2）：`:w ++enc=` 只換編碼；BOM 與換行不動。
        let source = write_csv_fixture(
            "source-bom.csv",
            "\u{FEFF}姓名,備註\r\n小明,ok\r\n".as_bytes(),
        );
        let loaded = load_workbook_with_summary(&source).expect("bom csv must load");
        let convention = loaded
            .write_convention
            .expect("csv source has a convention");
        assert!(convention.bom);
        assert_eq!(convention.eol, LineEnding::CrLf);
        let out = tmp_path("writer-bom-big5.csv");
        save_workbook_with(
            &loaded.workbook,
            &out,
            Writer::Csv {
                sheet: 0,
                convention: convention.with_encoding(FileEncoding::Big5),
            },
        )
        .expect("csv save with an encoding override must succeed");
        let payload = encoding_rs::BIG5.encode("姓名,備註\r\n小明,ok\r\n").0;
        let mut expected = b"\xEF\xBB\xBF".to_vec();
        expected.extend_from_slice(&payload);
        assert_eq!(
            std::fs::read(&out).unwrap(),
            expected,
            "the override must change the payload to Big5 and keep BOM + CRLF"
        );
        let _ = std::fs::remove_file(&out);
        cleanup_csv_fixture(&source);
    }

    #[test]
    fn csv_write_refuses_unrepresentable_text_without_touching_the_file() {
        // #166（Seam 2）：來源編碼表示不了某字元時整次拒絕，狀態列用的
        // Display 指出編碼與格位址；磁碟上的檔案不變。
        let target = write_csv_fixture("existing.csv", b"old\n");
        let mut wb = Workbook::new();
        wb.sheets[0].set(0, 0, Cell::from_input("ok")).unwrap();
        wb.sheets[0].set(0, 1, Cell::from_input("😀")).unwrap();
        let convention = WriteConvention {
            encoding: FileEncoding::Big5,
            bom: false,
            eol: LineEnding::CrLf,
        };
        let err = save_workbook_with(
            &wb,
            &target,
            Writer::Csv {
                sheet: 0,
                convention,
            },
        )
        .expect_err("big5 cannot represent an emoji");
        assert_eq!(err.to_string(), "big5 無法表示 B1 的字元");
        match err {
            IoError::CsvUnencodable { encoding, address } => {
                assert_eq!(encoding, "big5");
                assert_eq!(address, "B1");
            }
            other => panic!("expected an unencodable error, got {other:?}"),
        }
        assert_eq!(
            std::fs::read(&target).unwrap(),
            b"old\n",
            "a refused write must leave the file untouched"
        );
        cleanup_csv_fixture(&target);
    }

    #[test]
    fn csv_write_serializes_only_the_active_sheet() {
        // #166（Seam 2）：CSV 只有一張表；writer 寫 options 指的那一張。
        let mut wb = Workbook::new();
        wb.sheets[0].name = "first".to_string();
        wb.sheets[0].set(0, 0, Cell::from_input("one")).unwrap();
        let second = wb.add_sheet("second").expect("add a sheet");
        let second = &mut wb.sheets[second];
        second.set(0, 0, Cell::from_input("two")).unwrap();

        let out = tmp_path("writer-active.csv");
        save_workbook_with(
            &wb,
            &out,
            Writer::Csv {
                sheet: 1,
                convention: WriteConvention::default(),
            },
        )
        .expect("csv save must succeed");
        assert_eq!(std::fs::read(&out).unwrap(), b"two\n");
        let _ = std::fs::remove_file(&out);
    }

    // ---- writer 值與存檔格式守衛（#192） ----

    #[test]
    fn writer_value_selects_the_writer() {
        // #192 / ADR-0042 §3：writer 是值，路徑只守住存檔格式；同一份簿依值
        // 寫成 xlsx 或 CSV。
        let mut wb = Workbook::new();
        wb.sheets[0]
            .set(0, 0, Cell::from_input("value"))
            .expect("in-bounds cell");

        let xlsx = tmp_path("writer-choice.xlsx");
        save_workbook_with(&wb, &xlsx, Writer::Xlsx).expect("xlsx writer must write");
        assert_eq!(load_workbook(&xlsx).expect("xlsx reopens").sheet_count(), 1);
        let _ = std::fs::remove_file(&xlsx);

        let csv = tmp_path("writer-choice.csv");
        save_workbook_with(
            &wb,
            &csv,
            Writer::Csv {
                sheet: 0,
                convention: WriteConvention::default(),
            },
        )
        .expect("csv writer must write");
        assert_eq!(std::fs::read(&csv).unwrap(), b"value\n");
        let _ = std::fs::remove_file(&csv);
    }

    #[test]
    fn writer_refuses_a_non_save_target_without_touching_disk() {
        // #192：writer 自己守存檔格式——任何呼叫端都不可能把活頁簿寫成
        // `.txt`；拒絕帶 `SAVE_TARGET_REASON` 與路徑。
        let wb = Workbook::new();
        let target = tmp_path("refused-target.txt");
        let err = save_workbook_with(&wb, &target, Writer::Xlsx)
            .expect_err("a non-save target must be refused");
        assert_eq!(
            err.to_string(),
            format!(
                "{}：{}",
                crate::format::SAVE_TARGET_REASON,
                target.display()
            )
        );
        assert!(
            matches!(err, IoError::NotSaveTarget(ref path) if path == &target),
            "the refusal must be typed: {err:?}"
        );
        assert!(!target.exists(), "a refused write must not create the file");
    }

    #[test]
    fn save_workbook_refuses_a_non_save_target_instead_of_writing_xlsx() {
        // #192：crate 內公開的 `save_workbook` 由路徑建 writer，也拒絕
        // 非存檔格式（今天會把活頁簿寫進 `.txt`）。
        let wb = Workbook::new();
        let target = tmp_path("save-workbook-refused.txt");
        let err = save_workbook(&wb, &target).expect_err("a non-save target must be refused");
        assert!(
            matches!(err, IoError::NotSaveTarget(_)),
            "unexpected: {err:?}"
        );
        assert!(!target.exists());
    }

    #[test]
    fn csv_omits_fill_only_cells_from_rows_and_columns() {
        // #200：只有填色的格不是 CSV 內容，不能撐開列、欄或產生幽靈逗號。
        use crate::model::Fill;
        let mut wb = Workbook::new();
        wb.sheets[0]
            .set(0, 0, Cell::from_input("x"))
            .expect("in-bounds");
        let blank = Cell {
            fill: Some(Fill::from_rgb(0xFFEB9C)),
            ..Cell::default()
        };
        wb.sheets[0]
            .set(1, 2, blank)
            .expect("in-bounds blank filled cell");
        let out = tmp_path("fill-only.csv");
        save_workbook_with(
            &wb,
            &out,
            Writer::Csv {
                sheet: 0,
                convention: WriteConvention::default(),
            },
        )
        .expect("the CSV write must succeed");
        assert_eq!(
            std::fs::read(&out).unwrap(),
            b"x\n",
            "the fill-only cell must not add a row or columns"
        );
        let _ = std::fs::remove_file(&out);
    }

    #[test]
    fn xlsx_writer_puts_fill_date_and_wrap_on_the_same_format() {
        // #200／ADR-0048 §5：日期與自動換行必須和填色在同一個 Format 上，
        // 否則新的 Format 會丟掉 numFmt／wrap；空值有填色走 write_blank。
        use crate::model::Fill;
        use crate::test_support::{sheet_xml, xlsx_part};

        let mut wb = Workbook::new();
        let date_cell = Cell {
            fill: Some(Fill::from_rgb(0xFFC7CE)),
            ..Cell::from_input("2024-02-29")
        };
        wb.sheets[0].set(0, 0, date_cell).expect("in-bounds");
        let wrap_cell = Cell {
            fill: Some(Fill::from_rgb(0xBDD7EE)),
            ..Cell::from_input("a\nb")
        };
        wb.sheets[0].set(1, 0, wrap_cell).expect("in-bounds");
        let blank = Cell {
            fill: Some(Fill::from_rgb(0xC6EFCE)),
            ..Cell::default()
        };
        wb.sheets[0].set(2, 0, blank).expect("in-bounds");

        let out = tmp_path("fill-styles.xlsx");
        save_workbook(&wb, &out).expect("the xlsx write must succeed");
        let styles = xlsx_part(&out, "xl/styles.xml");
        assert!(
            xf_has_fill_and(&styles, "wrapText=\"1\""),
            "fill and wrapText must share a Format:\n{styles}"
        );
        assert!(
            xf_has_fill_and(&styles, "applyNumberFormat=\"1\""),
            "fill and the date numFmt must share a Format:\n{styles}"
        );
        let sheet = sheet_xml(&out);
        assert!(
            sheet.contains(r#"<c r="A3" s=""#),
            "the blank filled cell must be written with a style: {sheet}"
        );

        // 經真實讀取器回來：日期仍是日期、換行原文仍在、填色都在。
        let back = load_workbook(&out).expect("the saved file must reopen");
        assert_eq!(
            back.sheets[0].get(0, 0).value,
            Value::Date("2024-02-29".into())
        );
        assert_eq!(
            back.sheets[0].get(0, 0).fill,
            Some(Fill::from_rgb(0xFFC7CE))
        );
        assert_eq!(back.sheets[0].get(1, 0).value, Value::Text("a\nb".into()));
        assert_eq!(
            back.sheets[0].get(1, 0).fill,
            Some(Fill::from_rgb(0xBDD7EE))
        );
        assert_eq!(back.sheets[0].get(2, 0).value, Value::Empty);
        assert_eq!(
            back.sheets[0].get(2, 0).fill,
            Some(Fill::from_rgb(0xC6EFCE))
        );
        let _ = std::fs::remove_file(&out);
    }

    /// `<cellXfs>` 內是否有一個 xf 同時帶非零 fillId 與 `needle`。
    fn xf_has_fill_and(styles: &str, needle: &str) -> bool {
        let Some(xfs) = styles.split("<cellXfs").nth(1) else {
            return false;
        };
        xfs.split("</xf>").any(|chunk| {
            let has_fill = chunk
                .split("fillId=\"")
                .skip(1)
                .any(|rest| rest.split('"').next().is_some_and(|id| id != "0"));
            has_fill && chunk.contains(needle)
        })
    }

    #[test]
    fn xlsx_format_cache_distinguishes_fill_font_date_and_wrap() {
        // #201：填色、字色、日期與換行是四個獨立維度；同組合共用一個 Format，
        // 不同組合不得共用（`Format::new()` 會丟掉 numFmt）。
        let mut formats = HashMap::new();
        let red = FontColour::from_rgb(0xC00000);
        let blue = FontColour::from_rgb(0x0070C0);
        let plain = xlsx_format(&mut formats, None, None, false, false) as *const Format;
        let plain_again = xlsx_format(&mut formats, None, None, false, false) as *const Format;
        assert!(
            std::ptr::eq(plain, plain_again),
            "the same key reuses a Format"
        );
        for (fill, font, date, wrap) in [
            (None, Some(red), false, false),
            (None, Some(blue), false, false),
            (Some(Fill::from_rgb(0xFFC7CE)), None, false, false),
            (None, None, true, false),
            (None, None, false, true),
        ] {
            let other = xlsx_format(&mut formats, fill, font, date, wrap) as *const Format;
            assert!(
                !std::ptr::eq(plain, other),
                "a different fill/font/date/wrap key gets a different Format"
            );
        }
        let red_date = xlsx_format(&mut formats, None, Some(red), true, false) as *const Format;
        let red_date_again =
            xlsx_format(&mut formats, None, Some(red), true, false) as *const Format;
        assert!(std::ptr::eq(red_date, red_date_again));
        assert_eq!(formats.len(), 7);
    }

    #[test]
    fn autosave_carries_cell_fills_and_font_colours() {
        // #200／#201：自動暫存走同一個 xlsx writer，填色與字色自動落進暫存檔。
        use crate::model::{Fill, FontColour};
        let mut wb = Workbook::new();
        wb.sheets[0]
            .set(
                0,
                0,
                Cell {
                    fill: Some(Fill::from_rgb(0xFFC7CE)),
                    ..Cell::from_input("x")
                },
            )
            .expect("in-bounds");
        wb.sheets[0]
            .set(
                1,
                0,
                Cell {
                    font_colour: Some(FontColour::from_rgb(0xC00000)),
                    ..Cell::from_input("y")
                },
            )
            .expect("in-bounds");
        let original = tmp_path("autosave-fill.xlsx");
        let saved = save_autosave(&wb, &original).expect("autosave must write");
        let back = load_workbook(&saved).expect("the autosave must reopen");
        assert_eq!(
            back.sheets[0].get(0, 0).fill,
            Some(Fill::from_rgb(0xFFC7CE))
        );
        assert_eq!(
            back.sheets[0].get(1, 0).font_colour,
            Some(FontColour::from_rgb(0xC00000))
        );
        let _ = std::fs::remove_file(&saved);
        let _ = std::fs::remove_file(&original);
    }

    #[test]
    fn csv_writer_with_an_out_of_range_sheet_writes_an_empty_file() {
        // #192：writer 不再 `or_else(first)` 猜後備表；空簿寫出空檔（只有
        // BOM 與換行），索引錯誤不會安靜地寫錯一張表。
        let wb = Workbook::default();
        let out = tmp_path("empty-book.csv");
        save_workbook_with(
            &wb,
            &out,
            Writer::Csv {
                sheet: 0,
                convention: WriteConvention::default(),
            },
        )
        .expect("an empty workbook must still write");
        assert_eq!(std::fs::read(&out).unwrap(), b"");
        let _ = std::fs::remove_file(&out);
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
            LoadError::Parse(detail) => {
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
            LoadError::Password(detail) => assert!(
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
            LoadError::Mismatch { format, detail } => {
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
            matches!(err, LoadError::Parse(_)),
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
            matches!(err, LoadError::Parse(_)),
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
        let Loaded { summary, .. } = load_workbook_with_summary(&path).expect("csv must load");
        assert_eq!(summary, LoadSummary::default());
        cleanup_csv_fixture(&path);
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
                        fill: None,
                        font_colour: None,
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
                value: Value::Number(7.0),
                fill: None,
                font_colour: None,
            },
            "empty formula text must fall back to the cached value"
        );
        assert_eq!(
            ws.get(0, 3),
            Cell {
                formula: Some(Formula::new("=A1+1")),
                value: Value::Empty,
                fill: None,
                font_colour: None,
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

    // ---- 合併區域寫出（#169） ----

    /// 單表活頁簿：合併走模型唯一的套用點（`apply_load_merges`）。
    fn merged_workbook(merges: &[MergeRect]) -> Workbook {
        let mut wb = Workbook::new();
        wb.sheets[0].apply_load_merges(merges.iter().copied());
        wb
    }

    #[test]
    fn saved_merge_writes_merge_cells_and_the_anchor_value() {
        // #169：`:w` 寫出的 xlsx 帶 `<mergeCells>`，重開後合併與錨點值都還在。
        let mut wb = merged_workbook(&[MergeRect::new(0, 0, 0, 2)]);
        wb.sheets[0]
            .set(0, 0, Cell::from_input("title"))
            .expect("anchor in bounds");
        let path = tmp_path("merge-shape.xlsx");
        save_workbook(&wb, &path).expect("save must succeed");

        let xml = sheet_xml(&path);
        assert!(
            xml.contains(r#"<mergeCells count="1"><mergeCell ref="A1:C1"/></mergeCells>"#),
            "the saved sheet must carry the merged range: {xml}"
        );
        let back = load_workbook(&path).expect("the saved xlsx must reopen");
        assert_eq!(back.sheets[0].merges(), &[MergeRect::new(0, 0, 0, 2)]);
        assert_eq!(
            back.sheets[0].get(0, 0).value,
            Value::Text("title".to_string())
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn empty_merge_anchor_saves_as_a_blank_cell() {
        // #169 / US47：空錨點寫成真正的空白格（預設格式的 blank 不進 XML），
        // 重開是空值，不是空字串文字格。
        let wb = merged_workbook(&[MergeRect::new(1, 1, 1, 3)]);
        let path = tmp_path("merge-empty-anchor.xlsx");
        save_workbook(&wb, &path).expect("save must succeed");

        let xml = sheet_xml(&path);
        assert!(
            !xml.contains(r#"<c r="B2""#),
            "an empty anchor must not become a cell: {xml}"
        );
        assert!(
            xml.contains(r#"<mergeCell ref="B2:D2"/>"#),
            "the merge itself must still be written: {xml}"
        );
        let back = load_workbook(&path).expect("the saved xlsx must reopen");
        assert_eq!(back.sheets[0].merges(), &[MergeRect::new(1, 1, 1, 3)]);
        assert_eq!(
            back.sheets[0].get(1, 1).value,
            Value::Empty,
            "the empty anchor must reload empty, not as an empty string"
        );
        assert_eq!(back.sheets[0].get(1, 1).formula, None);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn merged_anchors_round_trip_every_anchor_type() {
        // #169：文字（含格內換行＋wrap）、數字、布林、日期、帶快取結果的
        // 公式與非公式錯誤轉文字，都能在合併錨點上往返。
        use crate::model::Formula;
        let mut wb = merged_workbook(&[
            MergeRect::new(0, 0, 0, 1),
            MergeRect::new(1, 0, 1, 1),
            MergeRect::new(2, 0, 2, 1),
            MergeRect::new(3, 0, 3, 1),
            MergeRect::new(4, 0, 4, 1),
            MergeRect::new(5, 0, 5, 1),
            MergeRect::new(6, 0, 6, 1),
        ]);
        let cells = [
            Cell::from_input("plain"),
            Cell::from_input("line1\nline2"),
            Cell::from_input("42.5"),
            Cell::from_input("TRUE"),
            Cell::from_input("2024-01-02"),
            Cell {
                formula: Some(Formula::new("=42+0.5")),
                value: Value::Number(42.5),
                fill: None,
                font_colour: None,
            },
            Cell {
                formula: None,
                value: Value::Error(CellError::Div0),
                fill: None,
                font_colour: None,
            },
        ];
        for (row, cell) in cells.into_iter().enumerate() {
            wb.sheets[0]
                .set(row, 0, cell)
                .expect("the anchor must be writable");
        }
        let path = tmp_path("merge-anchor-types.xlsx");
        save_workbook(&wb, &path).expect("save must succeed");

        let styles = xlsx_part(&path, "xl/styles.xml");
        assert!(
            styles.contains("wrapText=\"1\""),
            "the newline anchor must carry wrapText: {styles}"
        );
        let back = load_workbook(&path).expect("the saved xlsx must reopen");
        assert_eq!(back.sheets[0].merges().len(), 7);
        let expected = [
            Value::Text("plain".to_string()),
            Value::Text("line1\nline2".to_string()),
            Value::Number(42.5),
            Value::Bool(true),
            Value::Date("2024-01-02".to_string()),
            Value::Number(42.5),
            Value::Text("#DIV/0!".to_string()),
        ];
        for (row, want) in expected.into_iter().enumerate() {
            assert_eq!(
                back.sheets[0].get(row, 0).value,
                want,
                "anchor type row {row} must round-trip"
            );
        }
        assert_eq!(
            back.sheets[0]
                .get(5, 0)
                .formula
                .map(|formula| formula.to_string()),
            Some("=42+0.5".to_string()),
            "the formula text must survive"
        );
        assert_eq!(
            back.sheets[0].get(6, 0).formula,
            None,
            "a non-formula error must reload as text"
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn merged_area_cap_is_enforced_before_writing() {
        // #169 / US53：全簿 100,000 格是模型上限；writer 防禦性再擋一次，
        // 超過就不嘗試註冊 10 萬＋個 blank。100,000 = 10 列 × 10,000 欄；
        // 超過的情境由兩張表合計（99,999 + 2）造出。
        let at_cap = merged_workbook(&[MergeRect::new(0, 0, 9, 9_999)]);
        assert_eq!(at_cap.merged_area_total(), MAX_MERGED_AREA);
        let path = tmp_path("merge-at-cap.xlsx");
        save_workbook(&at_cap, &path).expect("a workbook exactly at the cap must write");
        let back = load_workbook(&path).expect("the at-cap file must reopen");
        assert_eq!(back.sheets[0].merges(), at_cap.sheets[0].merges());
        let _ = std::fs::remove_file(&path);

        let over = {
            // 兩張表各自在單表套用上限內，全簿合計超過：writer 的防禦性
            // 全簿檢查仍要擋下（正式路徑由 `assemble` 的剩餘預算與 #170 的
            // 建立上限保證到不了這裡）。
            let mut wb = Workbook::new();
            wb.sheets[0].apply_load_merges([MergeRect::new(0, 0, 8, 11_110)]); // 99,999
            wb.add_sheet("Other").expect("second sheet");
            wb.sheets[1].apply_load_merges([MergeRect::new(0, 0, 0, 1)]); // 2
            wb
        };
        assert_eq!(over.merged_area_total(), MAX_MERGED_AREA + 1);
        let path = tmp_path("merge-over-cap.xlsx");
        let err = save_workbook(&over, &path).expect_err("an over-cap workbook must not write");
        assert!(
            matches!(err, IoError::Write(_)),
            "an over-cap workbook must fail with IoError::Write, got {err:?}"
        );
        assert!(!path.exists(), "an over-cap write must not touch the disk");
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
        let mut wb = Workbook::new();
        wb.sheets[0].set(0, 0, Cell::from_input("a\nb")).unwrap();
        wb.sheets[0].set(0, 1, Cell::from_input("plain")).unwrap();
        let path = tmp_path("wrap.xlsx");
        save_workbook(&wb, &path).expect("save must succeed");
        let styles = xlsx_part(&path, "xl/styles.xml");
        assert_eq!(
            styles.matches("wrapText=\"1\"").count(),
            1,
            "expected exactly one wrapText style; styles.xml: {styles}"
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn saved_workbook_requests_full_recalculation_on_load() {
        // ADR-0033：存檔承諾「我們寫出的檔案一律要求開啟端全量重算」由
        // rust_xlsxwriter 無條件寫出的 `fullCalcOnLoad="1"` 承擔。以測試釘住，
        // 防依賴升級默默拿掉旗標（或把旗標搬到別的元素），讓 `#NAME?` 快取值
        // 變成檔案的真相。
        let mut wb = Workbook::new();
        wb.sheets[0]
            .set(0, 0, Cell::from_input("=CONCATENATE(1,2)"))
            .expect("in-bounds formula");
        let path = tmp_path("full-calc.xlsx");
        save_workbook(&wb, &path).expect("save must succeed");
        let workbook_xml = xlsx_part(&path, "xl/workbook.xml");
        let calc_pr = workbook_xml
            .split_once("<calcPr")
            .and_then(|(_, rest)| rest.split_once("/>"))
            .map(|(attributes, _)| attributes)
            .expect("xl/workbook.xml must contain a self-closing <calcPr .../> element");
        assert!(
            calc_pr.contains("fullCalcOnLoad=\"1\""),
            "the <calcPr> element must request a full recalc on load: <calcPr{calc_pr}/>"
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn autosave_path_and_interval() {
        // Seam 3 autosave：路徑形狀（含無副檔名／無檔名）＋ 60 秒邊界。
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
        let no_ext = PathBuf::from("budget");
        assert_eq!(
            autosave_path_for(&no_ext),
            PathBuf::from(".budget.autosave.xlsx")
        );
        let no_name = PathBuf::from("/");
        assert_eq!(
            autosave_path_for(&no_name),
            PathBuf::from(".workbook.autosave.xlsx")
        );
        assert_eq!(AUTOSAVE_INTERVAL_SECS, 60);
        let t0 = SystemTime::now();
        assert!(!autosave_due(t0, t0 + Duration::from_secs(59)));
        assert!(autosave_due(t0, t0 + Duration::from_secs(60)));
        assert!(autosave_due(t0, t0 + Duration::from_secs(61)));
    }

    #[test]
    fn autosave_write_replaces_atomically_without_leaving_temp() {
        // 原子替換：先寫同目錄 `.tmp` 再 rename；舊 `.tmp` 不得殘留。
        let dir = TempDir::new("autosave-atomic");
        let orig = dir.join("report.xlsx");
        let auto = autosave_path_for(&orig);
        let tmp = autosave_tmp_path(&auto);
        std::fs::write(&auto, b"old").expect("seed old autosave");
        std::fs::write(&tmp, b"stale").expect("seed stale temp");
        let mut wb = Workbook::new();
        wb.sheets[0]
            .set(0, 0, Cell::from_input("new"))
            .expect("in-bounds cell");

        let returned = save_autosave(&wb, &orig).expect("autosave");

        assert_eq!(returned, auto);
        assert!(!tmp.exists(), "the `.tmp` file must be renamed away");
        let back = load_workbook(&auto).expect("autosave must be a readable xlsx");
        assert_eq!(
            back.sheets[0].get(0, 0).value,
            Value::Text("new".to_string())
        );
    }

    #[test]
    fn autosave_keeps_merged_ranges_and_anchor_values() {
        // #169 / US48：autosave 走同一條 `save_xlsx`，合併與錨點值一起保留。
        let dir = TempDir::new("autosave-merges");
        let orig = dir.join("report.xlsx");
        let mut wb = merged_workbook(&[MergeRect::new(0, 0, 1, 2)]);
        wb.sheets[0]
            .set(0, 0, Cell::from_input("kept"))
            .expect("anchor in bounds");
        let auto = save_autosave(&wb, &orig).expect("autosave");

        let xml = sheet_xml(&auto);
        assert!(
            xml.contains(r#"<mergeCell ref="A1:C2"/>"#),
            "the autosave must carry the merged range: {xml}"
        );
        let back = load_workbook(&auto).expect("the autosave must reopen");
        assert_eq!(back.sheets[0].merges(), &[MergeRect::new(0, 0, 1, 2)]);
        assert_eq!(
            back.sheets[0].get(0, 0).value,
            Value::Text("kept".to_string())
        );
    }

    #[cfg(unix)]
    #[test]
    fn autosave_write_failure_keeps_previous_file_and_removes_temp() {
        // 唯讀目錄：寫入失敗、舊暫存不動、`.tmp` 不殘留；權限還原後才斷言。
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new("autosave-readonly");
        let orig = dir.join("report.xlsx");
        let mut old = Workbook::new();
        old.sheets[0]
            .set(0, 0, Cell::from_input("old"))
            .expect("in-bounds cell");
        save_autosave(&old, &orig).expect("seed autosave");
        let auto = autosave_path_for(&orig);
        let before = std::fs::read(&auto).expect("read seeded autosave");
        let tmp = autosave_tmp_path(&auto);

        let mut perms = std::fs::metadata(dir.path())
            .expect("dir metadata")
            .permissions();
        perms.set_mode(0o555);
        std::fs::set_permissions(dir.path(), perms).expect("make dir read-only");
        let mut new = Workbook::new();
        new.sheets[0]
            .set(0, 0, Cell::from_input("new"))
            .expect("in-bounds cell");
        let result = save_autosave(&new, &orig);
        let mut perms = std::fs::metadata(dir.path())
            .expect("dir metadata")
            .permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(dir.path(), perms).expect("restore dir permissions");

        assert!(result.is_err(), "read-only directory must fail the write");
        assert_eq!(
            std::fs::read(&auto).expect("read previous autosave"),
            before,
            "a failed write must leave the previous autosave untouched"
        );
        assert!(!tmp.exists(), "a failed write must not leave `.tmp` behind");
    }

    #[test]
    fn autosave_rename_failure_removes_temp_and_keeps_the_destination() {
        // rename 失敗（目的地被非空目錄占住）：`.tmp` 清掉、目的地不動。
        let dir = TempDir::new("autosave-rename-failure");
        let orig = dir.join("report.xlsx");
        let auto = autosave_path_for(&orig);
        let tmp = autosave_tmp_path(&auto);
        std::fs::create_dir_all(&auto).expect("occupy autosave path");
        std::fs::write(auto.join("blocker"), b"x").expect("seed blocker");
        let mut wb = Workbook::new();
        wb.sheets[0]
            .set(0, 0, Cell::from_input("new"))
            .expect("in-bounds cell");

        let err = save_autosave(&wb, &orig).expect_err("rename must fail");

        assert!(
            matches!(err, IoError::Write(_)),
            "unexpected error: {err:?}"
        );
        assert!(auto.is_dir(), "the destination must stay untouched");
        assert!(
            !tmp.exists(),
            "a failed rename must not leave `.tmp` behind"
        );
    }

    /// 主檔＋暫存檔一組，mtime 分別為 `main_secs` 與 `auto_secs`。
    fn aged_pair(dir: &TempDir, main_secs: u64, auto_secs: u64) -> (PathBuf, PathBuf) {
        let orig = dir.join("report.xlsx");
        let mut main = Workbook::new();
        main.sheets[0]
            .set(0, 0, Cell::from_input("main"))
            .expect("in-bounds cell");
        save_workbook(&main, &orig).expect("write main fixture");
        let mut auto_wb = Workbook::new();
        auto_wb.sheets[0]
            .set(0, 0, Cell::from_input("auto"))
            .expect("in-bounds cell");
        let auto = save_autosave(&auto_wb, &orig).expect("seed autosave");
        set_mtime(&orig, instant(main_secs));
        set_mtime(&auto, instant(auto_secs));
        (orig, auto)
    }

    #[test]
    fn check_recovery_reports_a_newer_autosave_as_older_main() {
        // 暫存檔比主檔新：需要還原；回傳的 mtime 與路徑足夠畫 modal。
        let dir = TempDir::new("check-recovery-newer");
        let (orig, auto) = aged_pair(&dir, 1_000_000, 1_000_001);

        let found = check_recovery(&orig).expect("a newer autosave must prompt");

        assert_eq!(found.autosave, auto);
        assert_eq!(found.autosave_time, instant(1_000_001));
        assert_eq!(found.main_state, MainFileState::Older);
    }

    #[test]
    fn check_recovery_prompts_on_equal_mtimes_as_same_time() {
        // `>=`：同秒寫入（粗粒度 FS）仍提示，狀態「時間相同」。
        let dir = TempDir::new("check-recovery-equal");
        let (orig, _auto) = aged_pair(&dir, 1_000_001, 1_000_001);

        let found = check_recovery(&orig).expect("equal mtimes must still prompt");

        assert_eq!(found.main_state, MainFileState::SameTime);
    }

    #[test]
    fn check_recovery_ignores_a_main_file_that_is_newer() {
        // 主檔比暫存檔新：不提示，不刪任何檔（清理不在檢查裡）。
        let dir = TempDir::new("check-recovery-older-auto");
        let (orig, auto) = aged_pair(&dir, 1_000_002, 1_000_001);

        assert!(check_recovery(&orig).is_none());
        assert!(orig.exists(), "the check must not touch the main file");
        assert!(auto.exists(), "the check must not touch the autosave");
    }

    #[test]
    fn check_recovery_ignores_a_missing_autosave() {
        let dir = TempDir::new("check-recovery-no-autosave");
        let orig = dir.join("report.xlsx");
        let mut main = Workbook::new();
        main.sheets[0]
            .set(0, 0, Cell::from_input("main"))
            .expect("in-bounds cell");
        save_workbook(&main, &orig).expect("write main fixture");

        assert!(check_recovery(&orig).is_none());
    }

    #[test]
    fn check_recovery_reports_a_missing_main_file() {
        // 主檔還不存在（新檔的存檔目標）＋暫存檔：仍要提示。
        let dir = TempDir::new("check-recovery-missing-main");
        let orig = dir.join("new.xlsx");
        let auto = save_autosave(&Workbook::new(), &orig).expect("seed autosave");
        set_mtime(&auto, instant(1_000_001));

        let found = check_recovery(&orig).expect("a missing main file must prompt");

        assert_eq!(found.autosave, auto);
        assert_eq!(found.main_state, MainFileState::Missing);
    }

    #[cfg(unix)]
    #[test]
    fn check_recovery_treats_an_unreadable_main_mtime_as_older() {
        // 主檔 metadata 讀不到（自我參照 symlink 的 ELOOP）：視同較舊、仍提示。
        use std::os::unix::fs::symlink;
        let dir = TempDir::new("check-recovery-unreadable-main");
        let orig = dir.join("report.xlsx");
        save_autosave(&Workbook::new(), &orig).expect("seed autosave");
        symlink("report.xlsx", &orig).expect("create self-referential symlink");

        let found = check_recovery(&orig).expect("an unreadable main mtime must prompt");

        assert_eq!(found.main_state, MainFileState::Older);
    }

    #[test]
    fn recovery_three_choices_end_to_end() {
        // Seam 3 還原三選各走一遍端到端；mtime 用 set_times 鋪排，不 sleep。
        use crate::model::Workbook;
        let dir = TempDir::new("recovery-three-choices");
        let orig = dir.join("w.xlsx");
        let mut wb_old = Workbook::new();
        wb_old.sheets[0].set(0, 0, Cell::from_input("old")).unwrap();
        save_workbook(&wb_old, &orig).unwrap();
        let mut wb_new = Workbook::new();
        wb_new.sheets[0].set(0, 0, Cell::from_input("new")).unwrap();
        let auto_p = save_autosave(&wb_new, &orig).unwrap();
        set_mtime(&orig, instant(1_000_001));
        set_mtime(&auto_p, instant(1_000_002));

        // Recover：autosave 新 → 載入 autosave。
        let found = check_recovery(&orig).expect("must need recovery");
        assert_eq!(found.autosave, autosave_path_for(&orig));
        let rec = apply_recovery(&orig, &found.autosave, RecoveryChoice::Recover).unwrap();
        assert_eq!(
            rec.sheets[0].get(0, 0).value,
            Value::Text("new".to_string())
        );
        assert!(
            found.autosave.exists(),
            "recover keeps autosave until normal save"
        );

        // SaveAs：載 autosave 另存，主檔不動，autosave 刪。
        let alt = dir.join("alt.xlsx");
        let via =
            apply_recovery(&orig, &found.autosave, RecoveryChoice::SaveAs(alt.clone())).unwrap();
        assert_eq!(
            via.sheets[0].get(0, 0).value,
            Value::Text("new".to_string())
        );
        assert!(alt.exists(), "save-as target must exist");
        assert!(!found.autosave.exists(), "save-as must clear autosave");
        let main_back = load_workbook(&orig).unwrap();
        assert_eq!(
            main_back.sheets[0].get(0, 0).value,
            Value::Text("old".to_string()),
            "main must stay old after save-as"
        );

        // Discard：刪 autosave，載主檔。
        let auto_p = save_autosave(&wb_new, &orig).unwrap();
        set_mtime(&orig, instant(1_000_001));
        set_mtime(&auto_p, instant(1_000_003));
        let found2 = check_recovery(&orig).expect("must need recovery again");
        let disc = apply_recovery(&orig, &found2.autosave, RecoveryChoice::Discard).unwrap();
        assert_eq!(
            disc.sheets[0].get(0, 0).value,
            Value::Text("old".to_string())
        );
        assert!(!found2.autosave.exists(), "discard must delete autosave");
        assert!(check_recovery(&orig).is_none(), "no recovery after discard");
    }

    #[test]
    fn discard_keeps_the_autosave_when_the_main_file_cannot_be_loaded() {
        // #155：丟棄是「先成功載入主檔才刪暫存檔」；主檔壞掉時暫存檔必須還在。
        use crate::model::Workbook;
        let dir = TempDir::new("discard-load-failure");
        let orig = dir.join("report.xlsx");
        std::fs::write(&orig, b"not an xlsx").expect("write corrupt main fixture");
        let auto = save_autosave(&Workbook::new(), &orig).expect("seed autosave");
        let before = std::fs::read(&auto).expect("read seeded autosave");

        let err = apply_recovery(&orig, &auto, RecoveryChoice::Discard)
            .expect_err("a corrupt main file must fail the discard");

        assert!(
            matches!(err, RecoveryError::Load(_)),
            "the load failure must surface as a load error, got: {err:?}"
        );
        assert!(auto.exists(), "a failed discard must keep the autosave");
        assert_eq!(
            std::fs::read(&auto).expect("read autosave after failure"),
            before,
            "a failed discard must not rewrite the autosave"
        );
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
