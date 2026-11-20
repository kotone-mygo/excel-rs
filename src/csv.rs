//! CSV 讀取器與來源（#96、#97、ADR-0020、#130）：吃 `BufRead`、回傳列與
//! 欄位文字；[`CsvSource`] 是讀取接縫的一個來源，負責開檔、欄位分類、工作表
//! 名與截斷摘要。它同時判出來源檔的寫出慣例（編碼、BOM、換行；#166），
//! 交給文件在 `:w` 時沿用。
//!
//! 方言政策由 ADR-0020 擁有，這裡是唯一實作。組裝政策（空簿兜底、
//! `MAX_SHEETS`、單表容忍、摘要合併）不在這裡，由 [`crate::load::assemble`]
//! 獨家負責。
//!
//! 寬容規則：`"` 只在欄位開頭才是引號、中段 `"` 是字面、引號內 `""` 還原
//! 一個 `"`；未閉合引號吃到 EOF 不報錯；引號內 CRLF／CR 正規化成 LF；
//! LF／CRLF／單獨 CR 都是列分隔。逐欄位以這次開啟的[檔案編碼]嚴格解碼
//! （#138、ADR-0032），解不開即硬錯誤、不做有損替換，錯誤帶近似 byte
//! offset（只進 log）。檔首是 ZIP／OLE magic 時直接回報「內容不是 CSV」
//! （#98），不剖析二進位內容。
//!
//! 檔首防呆（#142、ADR-0032）：讀檔首最多 1 MiB 的樣本，依序判定 ZIP／OLE
//! magic（既有）、UTF-16 BOM（不支援，不嘗試解碼）、UTF-8 BOM（剝除並一律
//! 定為 UTF-8，優先於明確指定）、NUL 位元組（不是 CSV）；樣本讀完接回剖析器
//! 續讀，不整檔進記憶體、不重開檔。
//!
//! 未指定編碼時（#141）：同一份樣本嚴格解 UTF-8，0 個錯誤序列就是 UTF-8、
//! 1–2 個維持 UTF-8 錯誤、3 個以上才交給 [`crate::encoding::detect`] 評分；
//! 六個候選全部淘汰才是「無法辨識編碼」。明確指定（含 `utf-8`）跳過偵測。
//! 樣本可能只是檔案的 prefix（>1 MiB）：只有這種切口可以容許尾端不完整的
//! 多位元組序列；樣本就是整檔時，EOF 的殘缺照嚴格解碼與錯誤序列計數。
//!
//! [檔案編碼]: crate::encoding::FileEncoding
//!
//! 上限（#97、#116）：列／欄上限由呼叫端傳入，剖析器不讀模型常數；逐列
//! 讀入，不把整檔放進記憶體。讀到第 `rows + 1` 列即停並回報列截斷，第
//! `cols + 1` 欄之後仍逐欄位驗證 UTF-8、內容丟棄並回報欄截斷。剛好 `rows`
//! 列／`cols` 欄不算截斷（尾端換行不是新列；尾端逗號才是新欄）。

use std::io::{BufRead, BufReader, Cursor, Read};
use std::path::Path;

use crate::encoding::{
    self, EncodingChoice, EncodingOutcome, FileEncoding, LineEnding, WriteConvention,
};
use crate::format::{Container, Format as FileFormat};
use crate::load::{
    CsvTruncation, LoadError, LoadSummary, MergeSupport, SheetLoad, Source, StyleSupport,
};
use crate::model::{Cell, Worksheet};

/// CSV 剖析上限（#116）：由呼叫端傳入，讓 production 與測試各自決定規模。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CsvLimits {
    /// 最多收下的列數。
    pub(crate) rows: usize,
    /// 每列最多收下的欄位數；超出者仍驗證 UTF-8 後丟棄。
    pub(crate) cols: usize,
}

/// CSV 讀取失敗：底層讀取錯誤、欄位不是指定編碼的文字、檔首是二進位
/// magic／UTF-16 BOM，或樣本含 NUL 位元組。
#[derive(Debug)]
pub(crate) enum CsvError {
    /// 底層讀取失敗。
    Io(std::io::Error),
    /// 欄位解不開；`encoding` 是這次用的編碼，`offset` 是檔案中的近似 byte
    /// 位置（只進 log）。
    Decode {
        /// 這次解碼失敗的編碼。
        encoding: FileEncoding,
        /// 失敗欄位的起始 byte 位置（UTF-8 是 `valid_up_to` 的近似值）。
        offset: usize,
    },
    /// 檔首是 ZIP／OLE magic，其實不是 CSV；`magic` 是 log 用的標籤。
    NotCsv { magic: &'static str },
    /// 檔首是 UTF-16 BOM（#142）：不支援，不嘗試解碼；`detail` 是 log 用的
    /// BOM 說明。
    Utf16 { detail: &'static str },
    /// 樣本含 NUL 位元組（#142）：不是 CSV；`offset` 是第一個 NUL 的位置，
    /// 只進 log。
    Nul { offset: usize },
    /// 樣本 UTF-8 錯誤 ≥3 個、六個候選編碼全部淘汰（#141）：無法辨識編碼；
    /// `detail` 是 log 用的評分摘要。
    Unidentified { detail: String },
}

/// 檔首防呆與偵測樣本上限：最多 1 MiB 或 EOF（#142、#141、ADR-0032）。
const SAMPLE_LIMIT: usize = 1024 * 1024;

/// UTF-8 BOM（#142）：檔案宣告自己是 UTF-8，優先於明確指定。
const UTF8_BOM: &[u8] = b"\xEF\xBB\xBF";

/// 讀取檔首樣本供防呆判斷（#142）：最多 [`SAMPLE_LIMIT`] 或 EOF。
///
/// 回傳 `(sample, truncated)`：`truncated` 代表樣本只是檔案的 prefix（讀滿
/// 上限後輸入還有資料），不是整檔。呼叫端用它決定可不可以容許尾端不完整
/// 的多位元組序列；讀完由呼叫端把樣本接回剖析器
/// （`Cursor::new(sample).chain(input)`）續讀，這裡不重開檔，也不把整檔放進
/// 記憶體。
fn read_sample<R: BufRead>(input: &mut R) -> Result<(Vec<u8>, bool), CsvError> {
    let mut sample = Vec::new();
    (&mut *input)
        .take(SAMPLE_LIMIT as u64)
        .read_to_end(&mut sample)
        .map_err(CsvError::Io)?;
    // 讀滿上限才可能還有後續；`fill_buf` 只看下一個 byte 是否已在緩衝，不會
    // 消耗它，之後的剖析仍從同一個 `input` 續讀。
    let truncated =
        sample.len() == SAMPLE_LIMIT && !input.fill_buf().map_err(CsvError::Io)?.is_empty();
    Ok((sample, truncated))
}

/// 檔首樣本的分類（#142）：防呆判定與 BOM 的處理方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SampleKind {
    /// 檔首是 ZIP／OLE magic：不是 CSV（既有，#98）。
    NotCsv {
        /// log 用的容器標籤。
        magic: &'static str,
    },
    /// UTF-16 BOM：不支援，不嘗試解碼。
    Utf16 {
        /// log 用的 BOM 說明。
        detail: &'static str,
    },
    /// UTF-8 BOM：剝除並一律以 UTF-8 解碼（優先於明確指定）。
    Utf8Bom,
    /// 樣本含 NUL 位元組：不是 CSV。
    Nul {
        /// 第一個 NUL 的 byte 位置（只進 log）。
        offset: usize,
    },
    /// 沒有 BOM 也沒有 NUL：照這次的編碼選擇。
    Plain,
}

/// 檢查檔首樣本（#142）：ZIP／OLE → UTF-16 BOM → UTF-8 BOM → NUL。
///
/// 純函式，只看 bytes；#141 的偵測接在 [`SampleKind::Plain`] 之後，評分的
/// 是同一份樣本。
fn classify_sample(sample: &[u8]) -> SampleKind {
    if let Some(magic) = Container::from_head(sample).log_label() {
        return SampleKind::NotCsv { magic };
    }
    if sample.starts_with(b"\xFF\xFE") {
        return SampleKind::Utf16 {
            detail: "檔首是 UTF-16LE BOM（FF FE），不嘗試解碼",
        };
    }
    if sample.starts_with(b"\xFE\xFF") {
        return SampleKind::Utf16 {
            detail: "檔首是 UTF-16BE BOM（FE FF），不嘗試解碼",
        };
    }
    let bom_len = if sample.starts_with(UTF8_BOM) {
        UTF8_BOM.len()
    } else {
        0
    };
    // NUL 判定在 BOM 剝除之後：BOM 本身不含 0x00，順序不影響答案。含 NUL
    // 的檔案是二進位（或沒有 BOM 的 UTF-16），不是 CSV。
    if let Some(offset) = sample[bom_len..].iter().position(|&b| b == 0) {
        return SampleKind::Nul {
            offset: bom_len + offset,
        };
    }
    if bom_len > 0 {
        SampleKind::Utf8Bom
    } else {
        SampleKind::Plain
    }
}

/// 剖析結果：已剖析的列、截斷旗標，與這次用的編碼。
pub(crate) struct CsvRows {
    /// 已剖析的列；每列是欄位原文（不 `trim`），列數不超過 `limits.rows`、
    /// 每列欄數不超過 `limits.cols`。
    pub(crate) rows: Vec<Vec<String>>,
    /// 檔案還有第 `limits.rows + 1` 列，資料已被截斷。
    pub(crate) rows_truncated: bool,
    /// 某列還有第 `limits.cols + 1` 欄，資料已被截斷。
    pub(crate) cols_truncated: bool,
    /// 這次把位元組讀成文字用的編碼（#138）。
    pub(crate) encoding: FileEncoding,
    /// 檔首是否帶 UTF-8 BOM（#166）：寫回時沿用。
    pub(crate) bom: bool,
    /// 來源檔的換行（#166）：第一個引號外的列分隔；寫回時沿用。
    pub(crate) line_ending: LineEnding,
}

/// 逐列讀取 CSV：回傳已剖析的列與兩個截斷旗標；上限由呼叫端傳入。
///
/// 先讀檔首樣本（[`read_sample`]，最多 1 MiB 或 EOF）做防呆判定
/// （[`classify_sample`]）：ZIP／OLE magic、UTF-16 BOM、UTF-8 BOM、NUL
/// 都在這裡處理（#142）；樣本接著接回剖析器，不會把整檔放進記憶體、也不
/// 重開檔。樣本只是檔案 prefix 時，只有樣本尾端的不完整序列可以是取樣切口；
/// 檔案小於上限、在 EOF 真的殘缺的多位元組序列照嚴格解碼失敗。
///
/// `choice` 是這次開啟的編碼選擇（#138）：`Auto` 先嚴格解 UTF-8，0 個錯誤
/// 序列就是 UTF-8、1–2 個維持 UTF-8 錯誤、≥3 個才偵測（#141）；`Explicit`
/// 一律跳過偵測、以指定編碼逐欄嚴格解碼。解不開是硬錯誤，不做 `�` 有損
/// 替換。UTF-8 BOM 是檔案的宣告，優先於明確指定（#142）。
pub(crate) fn read_rows<R: BufRead>(
    mut input: R,
    limits: CsvLimits,
    choice: EncodingChoice,
) -> Result<CsvRows, CsvError> {
    // 檔首樣本（#142）：容器 magic、BOM 與 NUL 都看同一份，最多 1 MiB 或
    // EOF；看完把樣本接回剖析器續讀，不整檔進記憶體、不重開檔。#141 的
    // 偵測也用這一份樣本，不另外讀檔。
    let (mut sample, truncated) = read_sample(&mut input)?;
    let bom_len = match classify_sample(&sample) {
        SampleKind::NotCsv { magic } => return Err(CsvError::NotCsv { magic }),
        SampleKind::Utf16 { detail } => return Err(CsvError::Utf16 { detail }),
        SampleKind::Nul { offset } => return Err(CsvError::Nul { offset }),
        SampleKind::Utf8Bom => UTF8_BOM.len(),
        SampleKind::Plain => 0,
    };
    if bom_len > 0 {
        sample.drain(..bom_len);
    }
    // BOM 是檔案宣告：UTF-8 BOM 一律 UTF-8，優先於 `:e ++enc=`；明確指定
    // 一律跳過偵測（含明確 `utf-8`：嚴格解碼、不回退）。
    let encoding = if bom_len > 0 {
        FileEncoding::Utf8
    } else {
        match choice {
            EncodingChoice::Explicit(encoding) => encoding,
            EncodingChoice::Auto => resolve_auto_encoding(&sample, truncated)?,
        }
    };
    let mut input = BufReader::new(Cursor::new(sample).chain(input));
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut fields: Vec<String> = Vec::new();
    let mut field: Vec<u8> = Vec::new();
    let mut field_start = 0usize;
    let mut at_field_start = true;
    let mut row_started = false;
    let mut in_quotes = false;
    let mut rows_truncated = false;
    let mut cols_truncated = false;
    // #166：寫出慣例的換行取第一個引號外的列分隔；引號內的 CR／LF 是欄位
    // 內容，不是檔案的列分隔。單獨 CR 沒有 LF 可辨，寫回時正規化成 LF。
    let mut line_ending: Option<LineEnding> = None;

    // 每次只讀一列（含換行）進 `line`；引號內換行是欄位內容，狀態跨列延續。
    let mut line: Vec<u8> = Vec::new();
    let mut offset = 0usize;

    'lines: loop {
        line.clear();
        let n = input.read_until(b'\n', &mut line).map_err(CsvError::Io)?;
        if n == 0 && line.is_empty() {
            break;
        }
        let mut i = 0usize;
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
                        encoding,
                    )?;
                    at_field_start = true;
                    row_started = true;
                    i += 1;
                    field_start = offset + i;
                }
                b'\r' | b'\n' => {
                    line_ending.get_or_insert(
                        if byte == b'\r' && line.get(i + 1) == Some(&b'\n') {
                            LineEnding::CrLf
                        } else {
                            LineEnding::Lf
                        },
                    );
                    push_field(
                        &mut fields,
                        &mut field,
                        field_start,
                        limits.cols,
                        &mut cols_truncated,
                        encoding,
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
            encoding,
        )?;
        rows.push(fields);
    }
    Ok(CsvRows {
        rows,
        rows_truncated,
        cols_truncated,
        encoding,
        bom: bom_len > 0,
        line_ending: line_ending.unwrap_or_default(),
    })
}

/// 未指定編碼時的 UTF-8 前置判斷（#141、ADR-0032）：對樣本嚴格解 UTF-8 並
/// 數錯誤序列。
///
/// - 0 個 → UTF-8，不呼叫偵測、不加通知。
/// - 1–2 個 → 維持既有 UTF-8 錯誤、不猜（只壞一兩個 byte 的是壞掉的 UTF-8）。
/// - ≥3 個 → 偵測；六個候選全部淘汰 → `無法辨識編碼`。
///
/// 樣本尾端的不完整序列只有樣本真是檔案 prefix 時才由
/// [`encoding::utf8_errors`] 視為取樣切口、不計入；EOF 的真殘缺照常計數。
fn resolve_auto_encoding(sample: &[u8], truncated: bool) -> Result<FileEncoding, CsvError> {
    let (errors, first_offset) = encoding::utf8_errors(sample, truncated);
    if errors == 0 {
        return Ok(FileEncoding::Utf8);
    }
    if errors <= 2 {
        return Err(CsvError::Decode {
            encoding: FileEncoding::Utf8,
            offset: first_offset,
        });
    }
    encoding::detect(sample, truncated).ok_or_else(|| CsvError::Unidentified {
        detail: format!("樣本有 {errors} 個 UTF-8 錯誤序列；六個候選全部淘汰"),
    })
}

/// 收下一個欄位；已滿 `col_limit` 時仍驗證解碼後丟棄並記下欄截斷
/// （後續欄位仍被消耗）。
fn push_field(
    fields: &mut Vec<String>,
    field: &mut Vec<u8>,
    field_start: usize,
    col_limit: usize,
    cols_truncated: &mut bool,
    encoding: FileEncoding,
) -> Result<(), CsvError> {
    if fields.len() < col_limit {
        fields.push(take_field(field, field_start, encoding)?);
    } else {
        // 超限欄位不進活頁簿，但仍是檔案內容：解碼驗證不能跳過，否則
        // 只出現在欄上限之後的編碼錯誤會靜默開起來（#95、#138）。
        take_field(field, field_start, encoding)?;
        *cols_truncated = true;
    }
    Ok(())
}

/// 取出欄位文字並清空緩衝；解不開回帶來源 offset 的錯誤。
///
/// UTF-8 走 `std::str::from_utf8` 取得精確的 `valid_up_to`；其餘編碼走
/// `encoding_rs` 的嚴格解碼（沒有有損替換），失敗位置只能近似成欄位起點。
/// 引號與 `""` 會讓解碼後的索引與來源差幾個 byte，offset 僅供 log 定位。
fn take_field(
    field: &mut Vec<u8>,
    field_start: usize,
    encoding: FileEncoding,
) -> Result<String, CsvError> {
    let text = match encoding {
        FileEncoding::Utf8 => match std::str::from_utf8(field) {
            Ok(text) => text.to_string(),
            Err(e) => {
                return Err(CsvError::Decode {
                    encoding,
                    offset: field_start + e.valid_up_to(),
                });
            }
        },
        _ => {
            let Some(text) = encoding
                .encoding()
                .decode_without_bom_handling_and_without_replacement(field)
            else {
                return Err(CsvError::Decode {
                    encoding,
                    offset: field_start,
                });
            };
            text.into_owned()
        }
    };
    field.clear();
    Ok(text)
}

/// CSV 的讀取來源（#130）：開檔時剖析一次，並建好唯一一張表。
///
/// 型別判定由 [`Cell::from_field`] 負責（ADR-0026）；工作表名是檔名去副檔名
/// （ADR-0020）。`limits` 由呼叫端傳入（#116）：production 傳模型上限，邊界
/// 測試注入小上限。
pub(crate) struct CsvSource {
    name: String,
    /// 唯一一張表；`read_sheet` 取走一次。
    sheet: Option<Worksheet>,
    truncation: CsvTruncation,
    /// 這次開啟用的編碼與來源（#138）；`Source::encoding` 讀它。
    encoding: Option<EncodingOutcome>,
    /// 這次開啟判定的寫出慣例（#166）：`Source::write_convention` 讀它。
    convention: WriteConvention,
}

impl CsvSource {
    /// 剖析 CSV 並建立來源；錯誤分級與 ADR-0028 相同。
    pub(crate) fn open(
        path: &Path,
        limits: CsvLimits,
        choice: EncodingChoice,
    ) -> Result<Self, LoadError> {
        let file = std::fs::File::open(path).map_err(|e| LoadError::Read(e.to_string()))?;
        let parsed = read_rows(BufReader::new(file), limits, choice).map_err(|e| match e {
            CsvError::Io(e) => LoadError::Read(e.to_string()),
            // 友善訊息分級（#98、#138）：狀態列只說「不是 <編碼> 文字」，
            // byte offset 留在 payload 進 log。
            CsvError::Decode { encoding, offset } => LoadError::CsvDecode {
                label: encoding.error_label(),
                detail: format!("不是 {} 文字（byte {offset}）", encoding.error_label()),
            },
            // 檔首是 ZIP／OLE magic（#98、#125）：與副檔名預期不符，走共用的
            // mismatch 分級；magic 類型留在 payload 進 log。
            CsvError::NotCsv { magic } => LoadError::Mismatch {
                format: FileFormat::CSV_LABEL,
                detail: format!("檔首是 {magic}，不是 CSV 文字"),
            },
            // 檔首是 UTF-16 BOM（#142）：明確拒絕，不嘗試解碼；BOM 說明
            // 留在 payload 進 log。
            CsvError::Utf16 { detail } => LoadError::CsvUtf16(detail.to_string()),
            // 樣本含 NUL 位元組（#142）：不是 CSV；位置留在 payload 進 log。
            CsvError::Nul { offset } => {
                LoadError::CsvNul(format!("樣本含 NUL 位元組（byte {offset}）"))
            }
            // UTF-8 失敗後六個候選全部淘汰（#141）：無法辨識編碼；評分摘要
            // 留在 payload 進 log。
            CsvError::Unidentified { detail } => LoadError::CsvEncodingUnidentified(detail),
        })?;
        let name = csv_sheet_name(path);
        let mut ws = Worksheet::new(name.clone());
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
        Ok(Self {
            name,
            sheet: Some(ws),
            truncation,
            encoding: Some(EncodingOutcome {
                encoding: parsed.encoding,
                origin: choice.origin(),
            }),
            convention: WriteConvention {
                encoding: parsed.encoding,
                bom: parsed.bom,
                eol: parsed.line_ending,
            },
        })
    }
}

impl Source for CsvSource {
    /// 合併：CSV 沒有合併概念（ADR-0041）。
    fn merge_support(&self) -> MergeSupport {
        MergeSupport::Unavailable
    }

    /// 填色：CSV 沒有填色概念（#200）。
    fn style_support(&self) -> StyleSupport {
        StyleSupport::Unavailable
    }

    fn sheet_names(&mut self) -> Vec<String> {
        vec![self.name.clone()]
    }

    fn encoding(&self) -> Option<EncodingOutcome> {
        self.encoding
    }

    fn write_convention(&self) -> Option<WriteConvention> {
        Some(self.convention)
    }

    fn read_sheet(&mut self, name: &str) -> Result<SheetLoad, LoadError> {
        debug_assert_eq!(name, self.name);
        // `assemble` 對每個表名只呼叫一次；重複呼叫是內部合約被破壞，
        // 不靜默回一張空表。
        let worksheet = self
            .sheet
            .take()
            .expect("assemble reads each sheet exactly once");
        Ok(SheetLoad {
            worksheet,
            summary: LoadSummary {
                truncation: self.truncation,
                ..LoadSummary::default()
            },
            // CSV 不承載合併（ADR-0038 §4）。
            merges: Vec::new(),
        })
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::load::{LoadError, LoadSummary, Loaded, assemble};
    use crate::model::{Cell, Value};
    use crate::test_support::{cleanup_csv_fixture, write_csv_fixture};
    use std::path::Path;

    /// 截斷邊界測試注入的小上限（#116）：3 列 × 2 欄，取代以 production
    /// 位址空間上限建巨型 fixture。
    const TEST_LIMITS: CsvLimits = CsvLimits { rows: 3, cols: 2 };

    /// 測試端的 source + assemble：注入小上限，回傳活頁簿與摘要。
    fn load_csv(path: &Path, limits: CsvLimits) -> Result<Loaded, LoadError> {
        let mut source = CsvSource::open(path, limits, EncodingChoice::Auto)?;
        assemble(&mut source)
    }

    #[test]
    fn csv_row_limit_truncates_at_the_limit_and_reports_flag() {
        // #97（Seam 2）、#116（注入小上限）：4 列只載入前 3 列，列截斷旗標
        // 為真；截斷的資料不進活頁簿。
        let content: String = (0..=TEST_LIMITS.rows).map(|i| format!("r{i}\n")).collect();
        let path = write_csv_fixture("rows.csv", content.as_bytes());
        let Loaded {
            workbook: wb,
            summary: LoadSummary { truncation, .. },
            merge_support,
            ..
        } = load_csv(&path, TEST_LIMITS).expect("csv must load");
        assert_eq!(merge_support, MergeSupport::Unavailable);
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
        let Loaded {
            workbook: wb,
            summary: LoadSummary { truncation, .. },
            ..
        } = load_csv(&path, TEST_LIMITS).expect("csv must load");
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
        let Loaded {
            workbook: wb,
            summary: LoadSummary { truncation, .. },
            ..
        } = load_csv(&path, TEST_LIMITS).expect("csv must load");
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
        let Loaded {
            workbook: row_wb,
            summary:
                LoadSummary {
                    truncation: row_flags,
                    ..
                },
            ..
        } = load_csv(&row_path, TEST_LIMITS).expect("exact-rows csv must load");
        assert_eq!(row_flags, CsvTruncation::default());
        assert_eq!(row_wb.sheets[0].iter_cells().count(), TEST_LIMITS.rows);
        cleanup_csv_fixture(&row_path);

        let wide: Vec<String> = (0..TEST_LIMITS.cols).map(|c| format!("c{c}")).collect();
        let col_path = write_csv_fixture("exact-cols.csv", wide.join(",").as_bytes());
        let Loaded {
            workbook: col_wb,
            summary:
                LoadSummary {
                    truncation: col_flags,
                    ..
                },
            ..
        } = load_csv(&col_path, TEST_LIMITS).expect("exact-cols csv must load");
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
        let Loaded {
            summary: LoadSummary { truncation, .. },
            ..
        } = load_csv(&overflow, TEST_LIMITS).expect("csv must load");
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
        let Loaded {
            summary: LoadSummary { truncation, .. },
            ..
        } = load_csv(&fits, TEST_LIMITS).expect("csv must load");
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
    fn csv_non_utf8_past_column_limit_is_rejected() {
        // #95 審查（Seam 2）、#116（注入小上限）：欄上限之後仍逐欄位驗證
        // UTF-8；超限欄位的非 UTF-8 必須讓開檔失敗（友善 Display、offset
        // 留在 payload），不是只記欄截斷就開起來。
        let fields: Vec<&str> = vec!["x"; TEST_LIMITS.cols];
        let mut content = fields.join(",").into_bytes();
        content.extend_from_slice(b",\xff\n");
        let invalid_at = content.len() - 2; // `\xff` 的位置（前面全是 ASCII）
        let path = write_csv_fixture("wide-invalid.csv", &content);
        let err =
            load_csv(&path, TEST_LIMITS).expect_err("non-UTF-8 past the column limit must fail");
        assert_eq!(err.to_string(), "不是 UTF-8 文字");
        match err {
            LoadError::CsvDecode { label, detail } => {
                assert_eq!(label, "UTF-8");
                assert_eq!(
                    detail,
                    format!("不是 UTF-8 文字（byte {invalid_at}）"),
                    "payload must carry the source byte offset"
                );
            }
            other => panic!("expected csv encoding error, got {other:?}"),
        }
        cleanup_csv_fixture(&path);
    }
}
