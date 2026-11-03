//! 磁碟邊界（#17：calamine 讀 + rust_xlsxwriter 寫 + autosave 復原）。
//!
//! 約束：`io` 全權擁有磁碟；`model` 不碰檔案。
//!
//! - 讀：calamine 讀 xlsx（值 + 公式字串，樣式/圖表丟棄）。
//! - 寫：rust_xlsxwriter 全新寫出（值 + 公式 + 基本樣式，Excel 可開，
//!   不原地存回）；公式結果帶自研引擎快取值，Excel 開啟重算。
//! - autosave：每 60 秒到 `.<name>.autosave.xlsx`；正常存檔後刪除。
//! - 復原：啟動發現更新 autosave 即三選（復原/丟棄/另存）。
//! - umya 不引入（備選，ADR-0002）。

use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use calamine::{CellErrorType, Data, Reader, Xlsx};
use rust_xlsxwriter::{ExcelDateTime, Format, Formula as XlsxFormula, Workbook as XlsxWorkbook};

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
    /// 解析失敗（損壞或非 xlsx）：Display 只給使用者可見的友善字串，
    /// calamine 細節留在 payload 供呼叫端寫 log（#91）。
    #[error("不是有效的 xlsx")]
    Parse(String),
}

/// calamine `Data` → 模型 [`Value`]（樣式丟棄，只留值語義）。
#[allow(dead_code)]
fn data_to_value(data: &Data) -> Value {
    match data {
        Data::Empty => Value::Empty,
        Data::Int(i) => Value::Number(*i as f64),
        Data::Float(f) => {
            if f.is_finite() {
                Value::Number(*f)
            } else {
                Value::Text(f.to_string())
            }
        }
        Data::String(s) => Value::Text(crate::text::normalize_line_endings(s)),
        Data::Bool(b) => Value::Bool(*b),
        Data::DateTime(dt) => {
            let (y, m, d, _, _, _, _) = dt.to_ymd_hms_milli();
            // MVP 只存日期（`YYYY-MM-DD`，無時區）；時間丟棄。
            let s = format!("{y:04}-{m:02}-{d:02}");
            if crate::model::is_valid_date(&s) {
                Value::Date(s)
            } else {
                Value::Text(s)
            }
        }
        Data::DateTimeIso(s) => {
            // ISO 前綴 `YYYY-MM-DD` 為日期，其餘為字串。
            if s.len() >= 10 {
                let cand = &s[..10];
                if crate::model::is_valid_date(cand) {
                    return Value::Date(cand.to_string());
                }
            }
            Value::Text(s.clone())
        }
        Data::DurationIso(s) => Value::Text(s.clone()),
        Data::Error(e) => Value::Error(match e {
            CellErrorType::Div0 => CellError::Div0,
            CellErrorType::Name => CellError::Name,
            CellErrorType::Ref => CellError::Ref,
            CellErrorType::Value => CellError::Value,
            // 模型僅五種錯誤（Div0/Circ/Name/Value/Ref）；
            // Excel 餘類（NA/Null/Num/GettingData）歸一般值錯。
            _ => CellError::Value,
        }),
    }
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

/// 讀取 xlsx（值 + 公式字串，樣式/圖表丟棄）。
///
/// - 公式原文：calamine 存無 `=` 頭（如 `A1+1`），此處補 `=` 為模型形式。
/// - 公式格保留檔案內快取值（重算由提交接縫負責）。
/// - 超界格（>10k×256）跳過；超 32 表拒絕報錯（不靜默降級）。
#[allow(dead_code)]
pub fn load_workbook(path: &Path) -> Result<Workbook, IoError> {
    let file = std::fs::File::open(path).map_err(|e| IoError::Read(e.to_string()))?;
    let mut xl: Xlsx<BufReader<std::fs::File>> =
        calamine::open_workbook_from_rs(BufReader::new(file))
            .map_err(|e| IoError::Parse(format!("{e:?}")))?;
    let names = xl.sheet_names();
    if names.is_empty() {
        return Ok(Workbook::new());
    }
    if names.len() > MAX_SHEETS {
        return Err(IoError::Read(format!("工作表超過上限 {MAX_SHEETS}")));
    }
    let mut out = Workbook { sheets: Vec::new() };
    for name in names {
        let range = xl.worksheet_range(&name).unwrap_or_default();
        let formulas = xl.worksheet_formula(&name).unwrap_or_default();
        let mut ws = crate::model::Worksheet::new(name.clone());
        // 先收值（`cells()` 為相對座標，需加 `start` 回絕對位址）。
        let mut cached: std::collections::HashMap<(usize, usize), Value> =
            std::collections::HashMap::new();
        let start = range.start().unwrap_or((0, 0));
        let (sr, sc) = (start.0 as usize, start.1 as usize);
        for (rr, cc, data) in range.cells() {
            let (row, col) = (sr + rr, sc + cc);
            if row >= MAX_ROWS || col >= MAX_COLS {
                continue;
            }
            let v = data_to_value(data);
            if v != Value::Empty {
                cached.insert((row, col), v);
            }
        }
        // 公式覆蓋（含檔案內快取）。
        let fstart = formulas.start().unwrap_or((0, 0));
        let (fsr, fsc) = (fstart.0 as usize, fstart.1 as usize);
        for (rr, cc, f) in formulas.cells() {
            let (row, col) = (fsr + rr, fsc + cc);
            if row >= MAX_ROWS || col >= MAX_COLS {
                continue;
            }
            if f.is_empty() {
                continue;
            }
            let raw = if f.starts_with('=') {
                f.clone()
            } else {
                format!("={f}")
            };
            let v = cached.remove(&(row, col)).unwrap_or(Value::Empty);
            let cell = Cell {
                formula: Some(Formula::new(raw)),
                value: v,
            };
            let _ = ws.set(row, col, cell);
        }
        // 餘下非公式值。
        for ((row, col), v) in cached {
            let cell = match v {
                Value::Error(e) => Cell {
                    formula: None,
                    value: Value::Error(e),
                },
                Value::Empty => Cell::default(),
                Value::Text(s) => Cell {
                    formula: None,
                    value: Value::Text(s),
                },
                Value::Number(n) => Cell {
                    formula: None,
                    value: Value::Number(n),
                },
                Value::Bool(b) => Cell {
                    formula: None,
                    value: Value::Bool(b),
                },
                Value::Date(s) => Cell {
                    formula: None,
                    value: Value::Date(s),
                },
            };
            let _ = ws.set(row, col, cell);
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
                if row >= MAX_ROWS || col >= MAX_COLS {
                    continue;
                }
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

    #[test]
    fn parse_error_display_is_friendly_without_backend_detail() {
        // #91：損壞／非 xlsx 的 Display 只給友善字串，calamine 細節留在 payload
        // 供呼叫端寫 log，不上狀態列。
        let path = tmp_path("not-xlsx.txt");
        std::fs::write(&path, "this is not an xlsx").expect("write corrupt fixture");
        let err = load_workbook(&path).expect_err("garbage must not parse");
        assert_eq!(err.to_string(), "不是有效的 xlsx");
        match err {
            IoError::Parse(detail) => {
                assert!(!detail.is_empty(), "calamine detail must be kept for log");
                assert!(
                    !detail.starts_with("不是有效的 xlsx"),
                    "payload must be the raw detail, not the friendly text"
                );
            }
            other => panic!("expected parse error, got {other:?}"),
        }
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
