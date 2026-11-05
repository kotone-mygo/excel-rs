//! CSV 讀取器（#96、#97、ADR-0020）：吃 `BufRead`、回傳列與欄位文字。
//!
//! 只做剖析：不碰磁碟、不做型別判定、不決定工作表名。那些是 `io` 的
//! 檔案→活頁簿映射。方言政策由 ADR-0020 擁有，這裡是唯一實作。
//!
//! 寬容規則：`"` 只在欄位開頭才是引號、中段 `"` 是字面、引號內 `""` 還原
//! 一個 `"`；未閉合引號吃到 EOF 不報錯；引號內 CRLF／CR 正規化成 LF；
//! LF／CRLF／單獨 CR 都是列分隔。UTF-8 逐欄位驗證，錯誤帶 byte offset。
//! 檔首是 ZIP／OLE magic 時直接回報「內容不是 CSV」（#98），不剖析二進位內容。
//!
//! 上限（#97、#116）：列／欄上限由呼叫端傳入，剖析器不讀模型常數；逐列
//! 讀入，不把整檔放進記憶體。讀到第 `rows + 1` 列即停並回報列截斷，第
//! `cols + 1` 欄之後仍逐欄位驗證 UTF-8、內容丟棄並回報欄截斷。剛好 `rows`
//! 列／`cols` 欄不算截斷（尾端換行不是新列；尾端逗號才是新欄）。

use std::io::BufRead;

/// 檔首 ZIP magic（xlsx 等）：內容不是 CSV（#98）。
const ZIP_MAGIC: &[u8] = b"PK\x03\x04";
/// 檔首 OLE magic（xls 等）：內容不是 CSV（#98）。
const OLE_MAGIC: &[u8] = &[0xD0, 0xCF, 0x11, 0xE0];

/// CSV 剖析上限（#116）：由呼叫端傳入，讓 production 與測試各自決定規模。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CsvLimits {
    /// 最多收下的列數。
    pub(crate) rows: usize,
    /// 每列最多收下的欄位數；超出者仍驗證 UTF-8 後丟棄。
    pub(crate) cols: usize,
}

/// CSV 讀取失敗：底層讀取錯誤、欄位不是 UTF-8，或檔首是二進位 magic。
#[derive(Debug)]
pub(crate) enum CsvError {
    /// 底層讀取失敗。
    Io(std::io::Error),
    /// 欄位不是 UTF-8；`offset` 是檔案中的 byte 位置。
    Utf8 { offset: usize },
    /// 檔首是 ZIP／OLE magic，其實不是 CSV；`magic` 是 log 用的標籤。
    NotCsv { magic: &'static str },
}

/// 剖析結果：已剖析的列與截斷旗標。
pub(crate) struct CsvRows {
    /// 已剖析的列；每列是欄位原文（不 `trim`），列數不超過 `limits.rows`、
    /// 每列欄數不超過 `limits.cols`。
    pub(crate) rows: Vec<Vec<String>>,
    /// 檔案還有第 `limits.rows + 1` 列，資料已被截斷。
    pub(crate) rows_truncated: bool,
    /// 某列還有第 `limits.cols + 1` 欄，資料已被截斷。
    pub(crate) cols_truncated: bool,
}

/// 逐列讀取 CSV：回傳已剖析的列與兩個截斷旗標；上限由呼叫端傳入。
///
/// 檔首 4 個原始 byte 先驗 ZIP／OLE magic（#98，先於 BOM 剝除），之後才
/// 逐列讀入；不會把整檔放進記憶體。
pub(crate) fn read_rows<R: BufRead>(mut input: R, limits: CsvLimits) -> Result<CsvRows, CsvError> {
    // 只看檔首 4 個原始 byte：二進位格式不進 CSV 剖析（ADR-0020）。
    let mut prefix = [0u8; 4];
    let mut prefix_len = 0;
    while prefix_len < prefix.len() {
        match input.read(&mut prefix[prefix_len..]) {
            Ok(0) => break,
            Ok(n) => prefix_len += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(CsvError::Io(e)),
        }
    }
    let prefix = &prefix[..prefix_len];
    if let Some(magic) = binary_magic(prefix) {
        return Err(CsvError::NotCsv { magic });
    }
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut fields: Vec<String> = Vec::new();
    let mut field: Vec<u8> = Vec::new();
    let mut field_start = 0usize;
    let mut at_field_start = true;
    let mut row_started = false;
    let mut in_quotes = false;
    let mut rows_truncated = false;
    let mut cols_truncated = false;

    // 每次只讀一列（含換行）進 `line`；引號內換行是欄位內容，狀態跨列延續。
    let mut line: Vec<u8> = Vec::new();
    let mut offset = 0usize;
    let mut first_line = true;

    'lines: loop {
        line.clear();
        if first_line {
            // 探測 magic 用的前 4 個 byte 屬於第一列，接回來一起剖析。
            line.extend_from_slice(prefix);
        }
        let n = input.read_until(b'\n', &mut line).map_err(CsvError::Io)?;
        if n == 0 && line.is_empty() {
            break;
        }
        let mut i = 0usize;
        if first_line {
            first_line = false;
            // 檔首 BOM 不是資料（ADR-0020）。
            if line.starts_with(b"\xEF\xBB\xBF") {
                i = 3;
                field_start = 3;
            }
        }
        while i < line.len() {
            // 第 `limits.rows + 1` 列的第一個 byte 出現即停；尾端換行只收掉
            // 第 `limits.rows` 列。
            if !row_started && rows.len() == limits.rows {
                rows_truncated = true;
                break 'lines;
            }
            let byte = line[i];
            // 所有欄位都先累積；超過 `limits.cols` 的由 `push_field` 驗證後丟棄。
            if in_quotes {
                match byte {
                    b'"' => {
                        if line.get(i + 1) == Some(&b'"') {
                            field.push(b'"');
                            i += 2;
                        } else {
                            in_quotes = false;
                            i += 1;
                        }
                    }
                    b'\r' => {
                        field.push(b'\n');
                        i += if line.get(i + 1) == Some(&b'\n') {
                            2
                        } else {
                            1
                        };
                    }
                    _ => {
                        field.push(byte);
                        i += 1;
                    }
                }
                continue;
            }
            match byte {
                b'"' if at_field_start => {
                    in_quotes = true;
                    at_field_start = false;
                    row_started = true;
                    i += 1;
                }
                b',' => {
                    push_field(
                        &mut fields,
                        &mut field,
                        field_start,
                        limits.cols,
                        &mut cols_truncated,
                    )?;
                    at_field_start = true;
                    row_started = true;
                    i += 1;
                    field_start = offset + i;
                }
                b'\r' | b'\n' => {
                    push_field(
                        &mut fields,
                        &mut field,
                        field_start,
                        limits.cols,
                        &mut cols_truncated,
                    )?;
                    rows.push(std::mem::take(&mut fields));
                    at_field_start = true;
                    row_started = false;
                    i += if byte == b'\r' && line.get(i + 1) == Some(&b'\n') {
                        2
                    } else {
                        1
                    };
                    field_start = offset + i;
                }
                _ => {
                    field.push(byte);
                    at_field_start = false;
                    row_started = true;
                    i += 1;
                }
            }
        }
        offset += line.len();
    }
    if row_started {
        push_field(
            &mut fields,
            &mut field,
            field_start,
            limits.cols,
            &mut cols_truncated,
        )?;
        rows.push(fields);
    }
    Ok(CsvRows {
        rows,
        rows_truncated,
        cols_truncated,
    })
}

/// 收下一個欄位；已滿 `col_limit` 時仍驗證 UTF-8 後丟棄並記下欄截斷
/// （後續欄位仍被消耗）。
fn push_field(
    fields: &mut Vec<String>,
    field: &mut Vec<u8>,
    field_start: usize,
    col_limit: usize,
    cols_truncated: &mut bool,
) -> Result<(), CsvError> {
    if fields.len() < col_limit {
        fields.push(take_field(field, field_start)?);
    } else {
        // 超限欄位不進活頁簿，但仍是檔案內容：UTF-8 驗證不能跳過，否則
        // 只出現在欄上限之後的編碼錯誤會靜默開起來。
        take_field(field, field_start)?;
        *cols_truncated = true;
    }
    Ok(())
}

/// 檔首是 ZIP（`PK\x03\x04`）或 OLE（`\xD0\xCF\x11\xE0`）就回傳 log 標籤。
fn binary_magic(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(ZIP_MAGIC) {
        Some("ZIP（PK\\x03\\x04）")
    } else if bytes.starts_with(OLE_MAGIC) {
        Some("OLE（D0 CF 11 E0）")
    } else {
        None
    }
}

/// 取出欄位文字並清空緩衝；非 UTF-8 回帶來源 offset 的錯誤。
///
/// 引號與 `""` 會讓解碼後的索引與來源差幾個 byte，offset 以欄位起點加
/// `valid_up_to` 估算（僅供 log 定位）。
fn take_field(field: &mut Vec<u8>, field_start: usize) -> Result<String, CsvError> {
    let text = match std::str::from_utf8(field) {
        Ok(text) => text.to_string(),
        Err(e) => {
            return Err(CsvError::Utf8 {
                offset: field_start + e.valid_up_to(),
            });
        }
    };
    field.clear();
    Ok(text)
}
