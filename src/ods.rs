//! ODS 讀取（#128）：calamine 的 dense `Range` ＋ 公式正規化。
//!
//! 這是讀取接縫的一個 source（#130）：只提供表名與一次一張表的 Cells；空簿
//! 兜底、`MAX_SHEETS`、單表容忍與摘要合併由 [`crate::load::assemble`] 獨家
//! 負責。
//!
//! - 值：`worksheet_range` 的相對座標加上 range `start()` 換成絕對位址，
//!   再寫進稀疏 [`Worksheet`]；日期沿用既有 ISO 前 10 碼規則（時間丟棄）。
//! - 公式：`worksheet_formula` 是另一個 range（`start()` 與值 range 各自
//!   獨立），先經 [`normalize_ods_formula`] 把 ODF 方言翻成 A1 語法，再交給
//!   [`crate::load::load_formula_cell`] 這道唯一守門；解析不了的公式退回
//!   只有值並計入 [`LoadSummary::dropped_formulas`]。
//! - ODS 在 `Ods::new` 就整本解析 content.xml，單表損壞會讓整個開檔失敗
//!   （M4）；逐表 `unwrap_or_default` 仍保留，但實務上只涵蓋找不到表的 API
//!   錯誤。

use std::io::BufReader;
use std::path::Path;

use calamine::{Data, Ods, Range, Reader};

use crate::load::{
    LoadError, LoadSummary, MergeSupport, SheetLoad, Source, StyleSupport, data_to_value,
    load_formula_cell, open_reader,
};
use crate::model::{Cell, CellStyle, Worksheet};

/// `.ods` 的來源：已開啟、整本解析完的 ODS reader。
pub(crate) struct OdsSource {
    ods: Ods<BufReader<std::fs::File>>,
}

impl OdsSource {
    /// 開檔並建立來源。
    ///
    /// 密碼錯誤經共用的 [`open_reader`] 升成一級原因（#125）；其餘
    /// 讀取失敗是 [`LoadError::Parse`]，「副檔名與內容不符」由 `io` 的分派層
    /// 依檔首容器升級，這裡不重複判。calamine 的 `Debug` 詳細一律留在 payload
    /// 供判讀與 log。
    pub(crate) fn open(path: &Path) -> Result<Self, LoadError> {
        let ods = open_reader(path, calamine::open_workbook_from_rs, |e| {
            matches!(e, calamine::OdsError::Password)
        })?;
        Ok(Self { ods })
    }
}

impl Source for OdsSource {
    /// 合併：ods 沒有合併 API（ADR-0038 §2、ADR-0041）。
    fn merge_support(&self) -> MergeSupport {
        MergeSupport::Unavailable
    }

    /// 填色：ods 沒有樣式 API（#200）。
    fn style_support(&self) -> StyleSupport {
        StyleSupport::Unavailable
    }

    fn sheet_names(&mut self) -> Vec<String> {
        self.ods.sheet_names()
    }

    fn read_sheet(&mut self, name: &str) -> Result<SheetLoad, LoadError> {
        let mut summary = LoadSummary::default();
        let mut ws = Worksheet::new(name);
        let values: Range<Data> = self.ods.worksheet_range(name).unwrap_or_default();
        let start = values.start().unwrap_or((0, 0));
        for (row, col, data) in values.used_cells() {
            let _ = ws.set(
                start.0 as usize + row,
                start.1 as usize + col,
                Cell {
                    formula: None,
                    value: data_to_value(data),
                    style: CellStyle {
                        fill: None,
                        font_colour: None,
                        alignment: None,
                    },
                },
            );
        }
        // 公式 range 的 `start()` 與值 range 各自獨立（SheetJS 的 fixture
        // 就不同），不可沿用值的 offset。
        let formulas: Range<String> = self.ods.worksheet_formula(name).unwrap_or_default();
        let formula_start = formulas.start().unwrap_or((0, 0));
        for (row, col, raw) in formulas.used_cells() {
            let (row, col) = (
                formula_start.0 as usize + row,
                formula_start.1 as usize + col,
            );
            let value = ws.get(row, col).value;
            let cell =
                load_formula_cell(value, Some(raw), Some(normalize_ods_formula), &mut summary);
            let _ = ws.set(row, col, cell);
        }
        Ok(SheetLoad {
            worksheet: ws,
            summary,
            // ods 沒有合併 API（ADR-0038 §2）：維持不讀。
            merges: Vec::new(),
        })
    }
}

/// ODS `table:formula` 原文 → 模型 A1 公式（含 `=`）。
///
/// 只做語法翻譯（#123 Out of Scope 的最小 ODF 子集）：去 `of:` 命名空間、
/// 改寫 `[...]` 參照、`;`／`|` 換 `,`。`None` 只代表 ODF 參照語法本身壞掉
/// （例如缺 `.` 或方括號沒關），解析成功與否一律交給
/// [`load_formula_cell`] 的 `parse` 守門——正規化不在這裡重複判準。
fn normalize_ods_formula(raw: &str) -> Option<String> {
    let body = strip_formula_namespace(raw);
    let text = if body.starts_with('=') {
        body.to_string()
    } else {
        format!("={body}")
    };
    rewrite_references(&text)
}

/// 去掉公式原文的命名空間前綴（`of:=` → 空；其餘 `xxx:=` 同理）。
fn strip_formula_namespace(raw: &str) -> &str {
    let Some(pos) = raw.find(":=") else {
        return raw;
    };
    let prefix = &raw[..pos];
    if !prefix.is_empty()
        && prefix
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        &raw[pos + 2..]
    } else {
        raw
    }
}

/// 把 ODF `[...]` 參照與 `;`／`|` 分隔符改寫成模型語法。
///
/// 字串常值內的 `;`、`|`、`[...]` 原樣保留（`""` 是字串內的跳脫引號）。
fn rewrite_references(text: &str) -> Option<String> {
    let mut out = String::with_capacity(text.len());
    let mut iter = text.char_indices().peekable();
    let mut in_string = false;
    while let Some((i, ch)) = iter.next() {
        if ch == '"' {
            out.push(ch);
            if in_string && text[i + 1..].starts_with('"') {
                out.push('"');
                iter.next();
            } else {
                in_string = !in_string;
            }
            continue;
        }
        if !in_string && ch == '[' {
            let rest = &text[i + 1..];
            let end = rest.find(']')?;
            out.push_str(&rewrite_reference(&rest[..end])?);
            let close = i + 1 + end;
            while let Some(&(j, _)) = iter.peek() {
                iter.next();
                if j == close {
                    break;
                }
            }
            continue;
        }
        if !in_string && (ch == ';' || ch == '|') {
            out.push(',');
        } else {
            out.push(ch);
        }
    }
    Some(out)
}

/// 改寫單一 `[...]`：`[.A1]` → `A1`、`[.A1:.B2]` → `A1:B2`、
/// `[表.A1]` → `'表'!A1`。範圍兩端各自可有表定位子。
fn rewrite_reference(inner: &str) -> Option<String> {
    let mut parts = inner.split(':');
    let first = rewrite_endpoint(parts.next()?)?;
    let mut out = String::new();
    push_endpoint(&mut out, &first);
    if let Some(second) = parts.next() {
        let second = rewrite_endpoint(second)?;
        out.push(':');
        push_endpoint(&mut out, &second);
    }
    if parts.next().is_some() {
        return None;
    }
    Some(out)
}

/// ODF 參照的一端：`(表定位子, A1 參照)`；空定位子是同一張表。
fn rewrite_endpoint(raw: &str) -> Option<(Option<String>, String)> {
    let dot = raw.rfind('.')?;
    let (locator, reference) = (&raw[..dot], &raw[dot + 1..]);
    if reference.is_empty() {
        return None;
    }
    let locator = locator.strip_prefix('$').unwrap_or(locator);
    let sheet = if locator.is_empty() {
        None
    } else if locator.len() >= 2 && locator.starts_with('\'') && locator.ends_with('\'') {
        Some(locator[1..locator.len() - 1].replace("''", "'"))
    } else {
        Some(locator.to_string())
    };
    Some((sheet, reference.to_string()))
}

/// 把一端寫進輸出：有表定位子就先寫表前綴。
fn push_endpoint(out: &mut String, (sheet, reference): &(Option<String>, String)) {
    if let Some(sheet) = sheet {
        out.push_str(&sheet_prefix(sheet));
    }
    out.push_str(reference);
}

/// 表前綴：ASCII 簡單名沿用 `formula::format_sheet_prefix`，其餘（含 CJK）
/// 一律加引號（`[表.A1]` → `'表'!A1`）。
fn sheet_prefix(name: &str) -> String {
    if name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
    {
        crate::formula::format_sheet_prefix(name)
    } else {
        format!("'{}'!", name.replace('\'', "''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::load::{Loaded, MergeSummary};
    use crate::model::{MAX_SHEETS, Value};
    use crate::test_support::committed_fixture;
    use std::path::PathBuf;

    #[test]
    fn ods_reads_no_merges() {
        // #174：ods 沒有 merge API，維持不讀；摘要也沒有任何合併計數。
        let Loaded {
            workbook: wb,
            summary,
            merge_support,
            ..
        } = load_ods(&committed_fixture("ods/date.ods")).expect("date.ods must load");
        assert_eq!(merge_support, MergeSupport::Unavailable);
        assert!(
            wb.sheets.iter().all(|sheet| sheet.merges().is_empty()),
            "ods must not invent merged regions"
        );
        assert_eq!(summary.merges, MergeSummary::default());
    }

    /// 讀一張 ODS：走 `io` 的分派，保留既有測試作為接線契約。
    fn load_ods(path: &Path) -> Result<Loaded, LoadError> {
        crate::io::load_workbook_with_summary(path)
    }

    /// 專屬 temp 路徑（合成 ODS 用；檔名帶時間戳避免平行測試互撞）。
    fn temp_path(name: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("excel-rs-ods-{nanos}-{name}"))
    }

    /// 以 zip 合成最小 `.ods`：mimetype、manifest、content 三個 part。
    ///
    /// `sheets` 是 `(表名, 該表 XML 內容)`；內容必須緊貼（calamine 對格子
    /// 之間的空白 Text 節點會報 `Mismatch`）。
    fn write_ods(path: &Path, sheets: &[(&str, &str)]) {
        use std::io::Write;
        let file = std::fs::File::create(path).expect("create ods");
        let mut writer = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        writer.start_file("mimetype", options).expect("mimetype");
        writer
            .write_all(b"application/vnd.oasis.opendocument.spreadsheet")
            .expect("write mimetype");
        writer
            .start_file("META-INF/manifest.xml", options)
            .expect("manifest");
        writer
            .write_all(
                br#"<?xml version="1.0" encoding="UTF-8"?>
<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0">
<manifest:file-entry manifest:full-path="/" manifest:media-type="application/vnd.oasis.opendocument.spreadsheet"/>
<manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/>
</manifest:manifest>"#,
            )
            .expect("write manifest");
        let mut content = String::from(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:of="urn:oasis:names:tc:opendocument:xmlns:of:1.2" office:version="1.2"><office:body><office:spreadsheet>"#,
        );
        for (name, rows) in sheets {
            content.push_str(&format!(
                r#"<table:table table:name="{name}">{rows}</table:table>"#
            ));
        }
        content.push_str("</office:spreadsheet></office:body></office:document-content>");
        writer
            .start_file("content.xml", options)
            .expect("content.xml");
        writer
            .write_all(content.as_bytes())
            .expect("write content.xml");
        writer.finish().expect("finish ods");
    }

    #[test]
    fn ods_extension_is_case_insensitive() {
        // #123 US6：大小寫混用的非 OOXML 副檔名（`Book.Ods`）與原檔等價。
        let source = committed_fixture("ods/formulas.ods");
        let expected = load_ods(&source).expect("formulas.ods must load");
        let path = temp_path("Book.Ods");
        std::fs::copy(&source, &path).expect("copy mixed-case fixture");
        let Loaded {
            workbook: back,
            summary,
            ..
        } = crate::io::load_workbook_with_summary(&path).expect("Book.Ods must load");
        let _ = std::fs::remove_file(&path);
        assert_eq!(
            back, expected.workbook,
            "Book.Ods must open like the .ods source"
        );
        assert_eq!(summary, expected.summary);
    }

    #[test]
    fn ods_loads_values_dates_and_sheet_order() {
        // #128 Seam 1：值型別（數字／字串／布林／ISO 日期）、多表順序；
        // `issues.ods` 是 LibreOffice 存的 calamine fixture。
        let Loaded { workbook: wb, .. } =
            load_ods(&committed_fixture("ods/issues.ods")).expect("ods must load");
        assert_eq!(wb.sheet_count(), 6);
        let names: Vec<&str> = wb.sheets.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "datatypes",
                "Sheet1",
                "issue2",
                "issue5",
                "issue6",
                "spc_chrs"
            ]
        );

        let datatypes = &wb.sheets[0];
        assert_eq!(datatypes.get(0, 0).value, Value::Number(1.0));
        assert_eq!(datatypes.get(1, 0).value, Value::Number(1.5));
        assert_eq!(datatypes.get(2, 0).value, Value::Text("ab".to_string()));
        assert_eq!(datatypes.get(3, 0).value, Value::Bool(false));
        assert_eq!(datatypes.get(4, 0).value, Value::Text("test".to_string()));
        assert_eq!(
            datatypes.get(5, 0).value,
            Value::Date("2016-10-20".to_string()),
            "an ISO date keeps its first 10 chars"
        );

        // 第二張表從 A1 的下一列開始（range start 不是 (0,0)）：值要落在絕對
        // 位址，不因 offset 位移。
        assert_eq!(wb.sheets[1].get(1, 0).value, Value::Number(0.0));
    }

    #[test]
    fn ods_formulas_are_normalized_to_a1_syntax() {
        // #128 Seam 1：SheetJS 寫的 ODS 方言（`of:=`、`[.A1]`、`[.A1:.B2]`、
        // `[.$A$1]`、跨表 `Other![.A1]`、`|` 分隔）全部翻成模型 A1 語法；
        // 快取值保留。
        let Loaded {
            workbook: wb,
            summary,
            ..
        } = load_ods(&committed_fixture("ods/formulas.ods")).expect("ods must load");
        let sheet = &wb.sheets[0];
        let cases = [
            (0, "=SUM(A1:B2)", Value::Number(10.0)),
            (1, "=A1+B1", Value::Number(4.0)),
            (2, "=Other!A1+1", Value::Number(8.0)),
            (3, "=SUM(A1,B1)", Value::Number(4.0)),
            (4, "=IF(A1>0,A2,B2)", Value::Number(2.0)),
            (5, "=$A$1+$B$2", Value::Number(5.0)),
        ];
        for (row, want_formula, want_value) in cases {
            assert_eq!(
                sheet.get(row, 2).formula.as_ref().map(|f| f.as_str()),
                Some(want_formula),
                "row {} formula",
                row + 1
            );
            assert_eq!(
                sheet.get(row, 2).value,
                want_value,
                "row {} cached value",
                row + 1
            );
        }
        assert_eq!(
            summary.dropped_formulas, 0,
            "every formula in this fixture is computable"
        );
    }

    #[test]
    fn ods_normalizes_standard_odf_references() {
        // #128：LibreOffice／ODF 標準方言——`[.A1:.B2]` 範圍、`[表.A1]` 跨表
        // 加引號、`$` 絕對表、`[Sheet1.A1:.B2]` 只寫一次表定位子、`;` 參數
        // 分隔，以及字串常值內的 `;`／`[...]` 不得被改寫。
        let path = temp_path("odf-standard.ods");
        write_ods(
            &path,
            &[
                (
                    "Data",
                    concat!(
                        r#"<table:table-row><table:table-cell table:formula="of:=SUM([.A1:.B2])" office:value-type="float" office:value="10"/></table:table-row>"#,
                        r#"<table:table-row><table:table-cell table:formula="of:=SUM([.A1];[.B1])" office:value-type="float" office:value="4"/></table:table-row>"#,
                        r#"<table:table-row><table:table-cell table:formula="of:=[表.A1]+1" office:value-type="float" office:value="8"/></table:table-row>"#,
                        r#"<table:table-row><table:table-cell table:formula="of:=[$Sheet1.A1]+1" office:value-type="float" office:value="2"/></table:table-row>"#,
                        r#"<table:table-row><table:table-cell table:formula="of:=SUM([Sheet1.A1:.B2])" office:value-type="float" office:value="6"/></table:table-row>"#,
                        r#"<table:table-row><table:table-cell table:formula="of:=IF([.A1]>0;&quot;a;b&quot;;&quot;c&quot;)" office:value-type="string" office:string-value="a;b"/></table:table-row>"#,
                        r#"<table:table-row><table:table-cell table:formula="of:=IF([.A1]>0;&quot;[.A1]&quot;;&quot;x&quot;)" office:value-type="string" office:string-value="[.A1]"/></table:table-row>"#,
                    ),
                ),
                (
                    "表",
                    r#"<table:table-row><table:table-cell office:value-type="float" office:value="7"/></table:table-row>"#,
                ),
                (
                    "Sheet1",
                    concat!(
                        r#"<table:table-row><table:table-cell office:value-type="float" office:value="1"/></table:table-row>"#,
                        r#"<table:table-row><table:table-cell table:number-columns-repeated="2" office:value-type="float" office:value="0"/><table:table-cell office:value-type="float" office:value="5"/></table:table-row>"#,
                    ),
                ),
            ],
        );
        let Loaded {
            workbook: wb,
            summary,
            ..
        } = load_ods(&path).expect("synthesized ods must load");
        let sheet = &wb.sheets[0];
        let formulas: Vec<Option<String>> = (0..7)
            .map(|row| sheet.get(row, 0).formula.map(|f| f.as_str().to_string()))
            .collect();
        let expected = [
            "=SUM(A1:B2)",
            "=SUM(A1,B1)",
            "='表'!A1+1",
            "=Sheet1!A1+1",
            "=SUM(Sheet1!A1:B2)",
            "=IF(A1>0,\"a;b\",\"c\")",
            "=IF(A1>0,\"[.A1]\",\"x\")",
        ];
        assert_eq!(
            formulas,
            expected.map(|f| Some(f.to_string())),
            "standard ODF references must become A1 syntax"
        );
        assert_eq!(sheet.get(0, 0).value, Value::Number(10.0));
        assert_eq!(sheet.get(5, 0).value, Value::Text("a;b".to_string()));
        assert_eq!(
            summary.dropped_formulas, 0,
            "every synthesized formula is computable"
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn ods_keeps_parseable_formulas_and_drops_unparseable_ones() {
        // #128 Seam 1：`issues.ods`（LibreOffice）的 `CONCATENATE` 可解析
        // （未知函數在求值時才是 #NAME?，與 xlsx 路徑一致）→ 進模型；
        // `$$OneRange` 具名參照解析不了 → 退回只有值並計數。
        let Loaded {
            workbook: wb,
            summary,
            ..
        } = load_ods(&committed_fixture("ods/issues.ods")).expect("ods must load");
        let datatypes = &wb.sheets[0];
        assert_eq!(
            datatypes.get(2, 0).formula.as_ref().map(|f| f.as_str()),
            Some("=CONCATENATE(\"a\",\"b\")")
        );
        assert_eq!(
            datatypes.get(2, 0).value,
            Value::Text("ab".to_string()),
            "a dropped/formula cell keeps its cached value"
        );
        assert_eq!(
            datatypes.get(3, 0).formula.as_ref().map(|f| f.as_str()),
            Some("=A1>A2")
        );
        assert_eq!(datatypes.get(3, 0).value, Value::Bool(false));

        // Sheet1 B1 的具名參照不是 A1 語法：value-only + 計數。
        assert_eq!(wb.sheets[1].get(1, 0).formula, None);
        assert_eq!(wb.sheets[1].get(1, 0).value, Value::Number(0.0));
        assert_eq!(summary.dropped_formulas, 1);

        // 模型不變式：每個留下的 Formula 都解析得動。
        for ws in &wb.sheets {
            for ((row, col), cell) in ws.iter_cells() {
                if let Some(formula) = &cell.formula {
                    assert!(
                        crate::formula::parse(formula.as_str()).is_ok(),
                        "unparseable formula reached the model at ({row},{col}): {formula}"
                    );
                }
            }
        }
    }

    #[test]
    fn ods_cached_error_cells_keep_displayed_text() {
        // #160／ADR-0034：0.38 起 calamine 把 ODS 錯誤格的顯示文字當字串回，
        // `calcext:value-type="error"` 在上游 public API 之前就丟掉。使用者看
        // 到的是文字，所以模型收 `Value::Text`，不假造 `Value::Error`。
        // A3 沒有 `calcext:value-type`，保留空字串；A4 的 string-value 是
        // `cached`，不是 text:p 的 `#DIV/0!`。
        let Loaded {
            workbook: wb,
            summary,
            ..
        } = load_ods(&committed_fixture("ods/cached_error_text.ods"))
            .expect("cached_error_text.ods must load");
        assert_eq!(summary.dropped_formulas, 0);

        let ws = &wb.sheets[0];
        assert_eq!(ws.get(0, 0).value, Value::Text("#DIV/0!".to_string()));
        assert_eq!(ws.get(1, 0).value, Value::Text("#DIV/0!".to_string()));
        assert_eq!(ws.get(2, 0).value, Value::Text(String::new()));
        assert_eq!(ws.get(3, 0).value, Value::Text("cached".to_string()));
        assert_eq!(
            ws.get(0, 0).formula.as_ref().map(|f| f.as_str()),
            Some("=1/0")
        );
    }

    #[test]
    fn ods_loads_32_sheets_and_rejects_33() {
        // #128：`MAX_SHEETS` 與 xlsx 一致——32 張照原順序載入，33 張拒絕
        // 並說明原因（不靜默降級）。
        let empty_sheets: Vec<(String, &str)> =
            (1..=MAX_SHEETS).map(|i| (format!("S{i}"), "")).collect();
        let refs: Vec<(&str, &str)> = empty_sheets
            .iter()
            .map(|(name, rows)| (name.as_str(), *rows))
            .collect();
        let ok_path = temp_path("32-sheets.ods");
        write_ods(&ok_path, &refs);
        let Loaded { workbook: wb, .. } = load_ods(&ok_path).expect("32 sheets must load");
        assert_eq!(wb.sheet_count(), MAX_SHEETS);
        let names: Vec<&str> = wb.sheets.iter().map(|s| s.name.as_str()).collect();
        let expected: Vec<String> = (1..=MAX_SHEETS).map(|i| format!("S{i}")).collect();
        assert_eq!(names, expected);
        let _ = std::fs::remove_file(&ok_path);

        let mut too_many: Vec<(String, &str)> = empty_sheets;
        too_many.push(("S33".to_string(), ""));
        let refs: Vec<(&str, &str)> = too_many
            .iter()
            .map(|(name, rows)| (name.as_str(), *rows))
            .collect();
        let bad_path = temp_path("33-sheets.ods");
        write_ods(&bad_path, &refs);
        let err = load_ods(&bad_path).expect_err("33 sheets must be rejected");
        assert!(
            err.to_string().contains("工作表超過上限 32"),
            "expected the sheet-cap message, got: {err}"
        );
        let _ = std::fs::remove_file(&bad_path);
    }

    #[test]
    fn ods_empty_sheet_stays_empty_while_other_sheets_load() {
        // #128：沒有列的表留成空表，其他表照常載入、開檔不失敗。
        let path = temp_path("empty-sheet.ods");
        write_ods(
            &path,
            &[
                (
                    "Data",
                    r#"<table:table-row><table:table-cell office:value-type="float" office:value="1"/></table:table-row>"#,
                ),
                ("Blank", ""),
                (
                    "More",
                    r#"<table:table-row><table:table-cell office:value-type="float" office:value="2"/></table:table-row>"#,
                ),
            ],
        );
        let Loaded { workbook: wb, .. } =
            load_ods(&path).expect("empty sheet must not fail the open");
        assert_eq!(wb.sheet_count(), 3);
        assert_eq!(
            wb.sheets[1].iter_cells().count(),
            0,
            "a sheet with no rows stays empty"
        );
        assert_eq!(wb.sheets[0].get(0, 0).value, Value::Number(1.0));
        assert_eq!(wb.sheets[2].get(0, 0).value, Value::Number(2.0));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn ods_corrupt_sheet_fails_the_whole_open() {
        // #128／M4：calamine 的 `Ods::new` 整本解析 content.xml，單表損壞
        // 無法降級成空表——這裡釘住誠實行為（整個開檔失敗），不假造容忍。
        let path = temp_path("corrupt-sheet.ods");
        write_ods(
            &path,
            &[
                (
                    "Good",
                    r#"<table:table-row><table:table-cell office:value-type="float" office:value="1"/></table:table-row>"#,
                ),
                (
                    "Broken",
                    r#"<table:table-row><table:table-cell table:number-columns-repeated="x" office:value-type="float" office:value="2"/></table:table-row>"#,
                ),
            ],
        );
        let err = load_ods(&path).expect_err("a corrupt sheet fails Ods::new");
        assert!(!err.to_string().is_empty(), "the open must report an error");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn ods_password_protected_file_reports_the_password_message() {
        // #128／#125 Seam 1：calamine 的 `OdsError::Password` 經共用分類升成
        // 一級原因；狀態列只看到使用者訊息。
        let error =
            crate::io::load_workbook_with_summary(&committed_fixture("ods/password_protected.ods"))
                .expect_err("a password-protected ODS must not load");
        assert!(
            matches!(error, LoadError::Password(_)),
            "expected the password tier, got: {error:?}"
        );
        assert_eq!(error.to_string(), "檔案有密碼保護，無法開啟");
    }

    #[test]
    fn ods_with_an_ole_container_reports_the_mismatch_message() {
        // #128／#125 Seam 1：副檔名說 ods（ZIP），檔首是 OLE → 讀取器失敗後
        // 由分派層升級成「內容不是 ods」。用 loader seam，不自己嗅檔首。
        let path = temp_path("disguised.ods");
        std::fs::write(&path, b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1rest")
            .expect("write OLE-headed .ods");
        let error = crate::io::load_workbook_with_summary(&path)
            .expect_err("an OLE container named .ods must not load");
        match &error {
            LoadError::Mismatch { format, detail } => {
                assert_eq!(*format, "ods");
                assert!(
                    detail.contains("OLE"),
                    "the log detail must keep the container kind: {detail}"
                );
            }
            other => panic!("expected the mismatch tier, got: {other:?}"),
        }
        assert_eq!(error.to_string(), "內容不是 ods（副檔名與內容不符？）");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn ods_dates_drop_the_time_part_and_durations_stay_text() {
        // #128：`date.ods` 的 `DateTimeIso("2021-01-01T10:10:10")` 只留日期
        // （既有 MVP 限制）；`DurationIso` 沿用既有映射成文字。
        let Loaded { workbook: wb, .. } =
            load_ods(&committed_fixture("ods/date.ods")).expect("ods must load");
        let sheet = &wb.sheets[0];
        assert_eq!(sheet.get(0, 0).value, Value::Date("2021-01-01".to_string()));
        assert_eq!(
            sheet.get(1, 0).value,
            Value::Date("2021-01-01".to_string()),
            "a time-of-day ISO stamp keeps only the date"
        );
        assert_eq!(
            sheet.get(2, 0).value,
            Value::Text("PT10H10M10S".to_string())
        );
        assert_eq!(
            sheet.get(3, 0).value,
            Value::Text("PT10H10M10.123456S".to_string())
        );
        assert_eq!(sheet.get(0, 1).value, Value::Number(15.0));
    }
}
