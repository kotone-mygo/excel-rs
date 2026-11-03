//! CSV 讀取器（#96、ADR-0020）：吃 `BufRead`、回傳列與欄位文字。
//!
//! 只做剖析：不碰磁碟、不做型別判定、不決定工作表名。那些是 `io` 的
//! 檔案→活頁簿映射。方言政策由 ADR-0020 擁有，這裡是唯一實作。
//!
//! 寬容規則：`"` 只在欄位開頭才是引號、中段 `"` 是字面、引號內 `""` 還原
//! 一個 `"`；未閉合引號吃到 EOF 不報錯；引號內 CRLF／CR 正規化成 LF；
//! LF／CRLF／單獨 CR 都是列分隔。UTF-8 逐欄位驗證，錯誤帶 byte offset。
//! 檔首是 ZIP／OLE magic 時直接回報「內容不是 CSV」（#98），不剖析二進位內容。

use std::io::BufRead;

/// 檔首 ZIP magic（xlsx 等）：內容不是 CSV（#98）。
const ZIP_MAGIC: &[u8] = b"PK\x03\x04";
/// 檔首 OLE magic（xls 等）：內容不是 CSV（#98）。
const OLE_MAGIC: &[u8] = &[0xD0, 0xCF, 0x11, 0xE0];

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

/// 讀取 CSV 全部列；每列是欄位原文（不 `trim`）。
pub(crate) fn read_rows<R: BufRead>(mut input: R) -> Result<Vec<Vec<String>>, CsvError> {
    let mut bytes = Vec::new();
    input.read_to_end(&mut bytes).map_err(CsvError::Io)?;
    // 檔首是二進位格式就別當 CSV 剖析（ADR-0020）：先於 BOM 剝除判定。
    if let Some(magic) = binary_magic(&bytes) {
        return Err(CsvError::NotCsv { magic });
    }
    // 檔首 BOM 不是資料（ADR-0020）。
    let (bytes, base) = match bytes.strip_prefix(b"\xEF\xBB\xBF") {
        Some(rest) => (rest, 3),
        None => (bytes.as_slice(), 0),
    };
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut fields: Vec<String> = Vec::new();
    let mut field: Vec<u8> = Vec::new();
    let mut field_start = base;
    let mut row_started = false;
    let mut in_quotes = false;
    let mut i = 0;
    while i < bytes.len() {
        let byte = bytes[i];
        if in_quotes {
            match byte {
                b'"' => {
                    if bytes.get(i + 1) == Some(&b'"') {
                        field.push(b'"');
                        i += 2;
                    } else {
                        in_quotes = false;
                        i += 1;
                    }
                }
                b'\r' => {
                    field.push(b'\n');
                    i += if bytes.get(i + 1) == Some(&b'\n') {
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
            b'"' if field.is_empty() => {
                in_quotes = true;
                row_started = true;
                i += 1;
            }
            b',' => {
                fields.push(take_field(&mut field, field_start)?);
                row_started = true;
                i += 1;
                field_start = base + i;
            }
            b'\r' | b'\n' => {
                fields.push(take_field(&mut field, field_start)?);
                rows.push(std::mem::take(&mut fields));
                row_started = false;
                i += if byte == b'\r' && bytes.get(i + 1) == Some(&b'\n') {
                    2
                } else {
                    1
                };
                field_start = base + i;
            }
            _ => {
                field.push(byte);
                row_started = true;
                i += 1;
            }
        }
    }
    if row_started {
        fields.push(take_field(&mut field, field_start)?);
        rows.push(fields);
    }
    Ok(rows)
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
