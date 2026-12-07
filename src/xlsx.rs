//! xlsx 串流讀取（#113、ADR-0025）：calamine 的 cells reader 逐格串流。
//!
//! 這是讀取接縫的一個 source（#130）：只提供表名與一次一張表的 Cells；空簿
//! 兜底、`MAX_SHEETS`、單表容忍與摘要合併由 [`crate::load::assemble`] 獨家
//! 負責。
//!
//! - 逐表、逐格串流（`XlsxCellReader::next_cell_with_formula`）：開檔記憶體與
//!   已用格數成正比，不隨最遠兩格的 bounding box 面積展開。串流回的是絕對
//!   位址，直接寫進稀疏 [`Worksheet`]，不再加 range offset。
//! - 公式原文：calamine 存無 `=` 頭（如 `A1+1`），此處補 `=` 為模型形式；
//!   空公式字串視為沒有公式（快取值非空仍是值格）。xlsx 是唯一直接建
//!   [`Formula::new`]、不經過 `load_formula_cell` 的來源（ADR-0025、
//!   ADR-0028 的刻意例外）。
//! - 公式格保留檔案內快取值（重算由提交接縫負責）；快取為空也保留公式格。
//! - 空白 `<c>`（無值、無公式）不進模型。
//! - 非 worksheet 的 sheet（chartsheet／dialogsheet）與任何讀不動的表回
//!   `Err`，`assemble` 留一張同名的空表，開檔不失敗（ADR-0025 的容忍政策）。

use std::io::BufReader;
use std::path::Path;

use calamine::{
    Dimensions, FillPattern, HorizontalAlignment, Reader, Style, StyleRange, Xlsx, XlsxError,
};

use crate::load::{
    LoadError, LoadSummary, MergeSupport, SheetLoad, Source, StyleSupport, data_ref_to_value,
    dimensions_to_merges, open_reader,
};
use crate::model::{
    Align, Cell, CellStyle, Fill, FontColour, Formula, MergeRect, Value, Worksheet,
};

/// 每張表掃描「空白但有樣式」的 bbox 格數上限（#200、#201、ADR-0048 §4）。
///
/// 值格用 `StyleRange::get` 的 O(log runs) 查詢；空白格只能用 `cells()`
/// 走整個 bbox，因此設上限：超過就停止掃描、該表已套用的填色與字色保留，
/// 並在開檔狀態列揭露「樣式範圍過大，略過 N 張表」。
const FILL_SCAN_LIMIT: usize = 1_000_000;

/// `.xlsx` 家族的來源：已開啟的串流 cells reader。
pub(crate) struct XlsxSource {
    xl: Xlsx<BufReader<std::fs::File>>,
}

impl XlsxSource {
    /// 開檔並建立來源；密碼與解析錯誤由共用的 [`open_reader`] 分類。
    pub(crate) fn open(path: &Path) -> Result<Self, LoadError> {
        let xl = open_reader(path, calamine::open_workbook_from_rs, |e| {
            matches!(e, XlsxError::Password)
        })?;
        Ok(Self { xl })
    }
}

impl Source for XlsxSource {
    /// 合併：xlsx 有合併 API（ADR-0038 §2、ADR-0041）。
    fn merge_support(&self) -> MergeSupport {
        MergeSupport::Reads
    }

    /// 樣式：xlsx 的樣式 API 讀得到純色填滿與明確字色（#200、#201）。
    fn style_support(&self) -> StyleSupport {
        StyleSupport::Reads
    }

    fn sheet_names(&mut self) -> Vec<String> {
        self.xl.sheet_names()
    }

    fn read_sheet(&mut self, name: &str) -> Result<SheetLoad, LoadError> {
        let mut ws = Worksheet::new(name);
        // 舊 dense 路徑對任何單表讀取錯誤都 `unwrap_or_default()`；這裡回
        // `Err`，`assemble` 留空表，不讓一張表讀不動就讓整個檔案開不起來。
        // 非 worksheet（chartsheet／dialogsheet）沒有 sheetData，也走同一個
        // 分支。reader 借 `self.xl`，所以在讀合併前先收掉。
        let default_font;
        {
            let mut reader = match self.xl.worksheet_cells_reader(name) {
                Ok(reader) => reader,
                Err(_) => return Err(LoadError::Sheet),
            };
            // #201／ADR-0049：xf 0 的字型顏色是這張表的預設字色；掃描範圍內
            // 沒有 style 的格落到它，與預設相同的字色不匯入。styles 與 formats
            // 平行，索引 0 即預設 xf。
            default_font = reader
                .styles()
                .first()
                .and_then(|style| font_at(Some(style)));
            loop {
                let cell = match reader.next_cell_with_formula() {
                    Ok(Some(cell)) => cell,
                    Ok(None) => break,
                    // 讀到一半失敗：整張表留空，不保留半套資料。
                    Err(_) => return Err(LoadError::Sheet),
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
                        style: CellStyle::default(),
                    },
                    // 無公式（含空公式字串）且無值：空白 `<c>`，不進模型。
                    _ if value == Value::Empty => continue,
                    _ => Cell {
                        formula: None,
                        value,
                        style: CellStyle::default(),
                    },
                };
                let _ = ws.set(row, col, cell);
            }
        }
        // 格先讀、樣式與合併後讀：合併的套用由 `assemble` 負責（ADR-0029）。
        // 樣式與合併讀不到或壞掉都不讓這張表失敗，值照常回傳並在摘要計數
        // （#174、#200）。
        let mut summary = LoadSummary::default();
        match collect_styles(|| self.xl.worksheet_style(name)) {
            Ok(range) => apply_styles(&mut ws, &range, default_font, &mut summary),
            Err(()) => summary.styles.read_failures += 1,
        }
        let merges = match collect_merges(|| self.xl.merge_cells_by_sheet_name(name)) {
            Ok(merges) => merges,
            Err(()) => {
                summary.merges.read_failures += 1;
                Vec::new()
            }
        };
        Ok(SheetLoad {
            worksheet: ws,
            summary,
            merges,
        })
    }
}

/// 呼叫 calamine 的樣式讀取並把 panic 一併視為「這張表沒有可用樣式」。
///
/// 與合併的降級同構（見 [`collect_merges`]）：樣式在另一趟 sheet 掃描裡
/// 解析，那一趟的錯誤或 panic 不讓這張表失敗——值照常、樣式全無，由呼叫端
/// 計入 `styles.read_failures` 並在開檔狀態列揭露。（styles.xml 本身壞掉時
/// calamine 在開檔就拒絕，那是整檔解析失敗，不走這條降級路徑；缺少 styles
/// part 則解析成空的樣式範圍，不需要降級。）
fn collect_styles(read: impl FnOnce() -> Result<StyleRange, XlsxError>) -> Result<StyleRange, ()> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(read)) {
        Ok(Ok(range)) => Ok(range),
        Ok(Err(_)) | Err(_) => Err(()),
    }
}

/// 把樣式範圍裡的純色填滿、字色與水平對齊套到已載入的格（#200、#201、ADR-0060）。
///
/// - 值格：逐格用 [`StyleRange::get`]（O(log runs)），不展開 bbox。
/// - 空白格：只有這裡走 [`StyleRange::cells`] 的 bbox 掃描，達
///   [`FILL_SCAN_LIMIT`] 就停止並計一次「掃描略過」；填色與字色共用同一個
///   上限與降級路徑。
/// - 填色只收 `FillPattern::Solid`；取 `get_color()`（foreground 優先）。**不**
///   直接讀 `background_color`：純色的 `bgColor indexed="64"` 會解析成黑色。
///   圖樣、`gray125`、漸層一律視為無填色（ADR-0048 §4）。
/// - 字色與 `default_font`（xf 0）相同時視為未設定，否則整個 bbox 會變成明設
///   預設色、存回還改寫檔案的外觀（ADR-0049 §4）。
fn apply_styles(
    worksheet: &mut Worksheet,
    range: &StyleRange,
    default_font: Option<FontColour>,
    summary: &mut LoadSummary,
) {
    let positions: Vec<(usize, usize)> = worksheet
        .iter_cells()
        .map(|(position, _)| position)
        .collect();
    for (row, col) in positions {
        let style = range.get((row as u32, col as u32));
        let fill = fill_at(style);
        let font_colour = font_colour_at(style, default_font);
        let alignment = align_at(style);
        if fill.is_none() && font_colour.is_none() && alignment.is_none() {
            continue;
        }
        let mut cell = worksheet.get(row, col);
        cell.style.fill = fill;
        cell.style.font_colour = font_colour;
        cell.style.alignment = alignment;
        let _ = worksheet.set(row, col, cell);
    }

    for (index, (row, col, style)) in range.cells().enumerate() {
        if index >= FILL_SCAN_LIMIT {
            summary.styles.scan_skipped += 1;
            return;
        }
        let fill = fill_at(Some(style));
        let font_colour = font_colour_at(Some(style), default_font);
        let alignment = align_at(Some(style));
        if fill.is_none() && font_colour.is_none() && alignment.is_none() {
            continue;
        }
        let (row, col) = (row as usize, col as usize);
        // 值格（含公式格）已由上一段處理，這裡只補空白的樣式格。
        if worksheet.get(row, col).has_formula_or_value() {
            continue;
        }
        let _ = worksheet.set(
            row,
            col,
            Cell {
                style: CellStyle {
                    fill,
                    font_colour,
                    alignment,
                },
                ..Cell::default()
            },
        );
    }
}

/// calamine 的填色 → 模型 [`Fill`]：只認純色，alpha 丟棄（終端機沒有透明度）。
fn fill_at(style: Option<&Style>) -> Option<Fill> {
    let fill = style?.fill.as_ref()?;
    if fill.pattern != FillPattern::Solid {
        return None;
    }
    let color = fill.get_color()?;
    Some(Fill::from_rgb(
        (u32::from(color.red) << 16) | (u32::from(color.green) << 8) | u32::from(color.blue),
    ))
}

/// calamine 的水平對齊 → 模型 [`Align`]（ADR-0060 §2、§4）。
///
/// 只收三個明確值；`General` 一律是未設定，`justify`／`distributed`／`fill`／
/// `centerContinuous` 也不收（存回會失去，由來源揭露的「其他樣式不保留」
/// 涵蓋）。垂直對齊與 `wrap_text` 不讀：後者是本專案的檢視狀態，不是檔案
/// 內容。
fn align_at(style: Option<&Style>) -> Option<Align> {
    match style?.alignment.as_ref()?.horizontal {
        HorizontalAlignment::Left => Some(Align::Left),
        HorizontalAlignment::Center => Some(Align::Center),
        HorizontalAlignment::Right => Some(Align::Right),
        _ => None,
    }
}

/// calamine 的字型顏色 → 模型 [`FontColour`]：theme／indexed／tint 已由
/// calamine 解析成 RGB，alpha 丟棄（終端機沒有透明度）。
fn font_at(style: Option<&Style>) -> Option<FontColour> {
    let color = style?.font.as_ref()?.color?;
    Some(FontColour::from_rgb(
        (u32::from(color.red) << 16) | (u32::from(color.green) << 8) | u32::from(color.blue),
    ))
}

/// 這格的明設字色：與 `default`（xf 0 的字型顏色）相同時視為未設定
/// （ADR-0049 §4）。没有 style 或字型沒有顏色也回 `None`。
fn font_colour_at(style: Option<&Style>, default: Option<FontColour>) -> Option<FontColour> {
    font_at(style).filter(|colour| Some(*colour) != default)
}

/// 呼叫 calamine 的合併讀取並轉成模型矩形。`Err(())` 代表「這張表沒有可
/// 用的合併」：值已經載入、不讓單表失敗，由呼叫端計入摘要（#168、#174、D2）。
///
/// `catch_unwind` 是上游 panic 的防線：pin 時代 calamine 的 xlsx
/// `get_dimension` 對反向的 `ref="B2:A1"` 會做 `u32` 相減，debug 建置直接
/// panic、release 建置繞回巨大值；0.39 起上游把反向 ref 正規化（#695）。這條
/// 呼叫仍在上游解析階段、應用層有機會驗證之前執行，所以 panic 與 `XlsxError`
/// 一併視為「合併不可用」：值照常載入，該表的合併全部不套用並在載入摘要揭露
/// （#174）。
fn collect_merges(
    read: impl FnOnce() -> Result<Vec<Dimensions>, XlsxError>,
) -> Result<Vec<MergeRect>, ()> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(read)) {
        Ok(Ok(dimensions)) => Ok(dimensions_to_merges(dimensions)),
        Ok(Err(_)) | Err(_) => Err(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::io::save_workbook;
    use crate::load::{LoadSummary, assemble};
    use crate::model::{MergeRect, Workbook};
    use crate::test_support::{rewrite_xlsx_part, sheet_xml};
    fn temp_path(name: &str) -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("excel-rs-xlsx-{nanos}-{name}"))
    }

    #[test]
    fn merge_read_maps_dimensions_and_treats_panics_as_no_merges() {
        // 正常維度：calamine 0-based inclusive → MergeRect。
        let dimensions = Dimensions {
            start: (0, 0),
            end: (1, 2),
        };
        assert_eq!(
            collect_merges(|| Ok(vec![dimensions])),
            Ok(vec![MergeRect::new(0, 0, 1, 2)])
        );
        // XML 錯誤：這張表沒有可用的合併，由呼叫端計數。
        assert_eq!(
            collect_merges(|| Err(XlsxError::XmlEof("mergeCells"))),
            Err(())
        );
        // D2：反向 ref 在 calamine 內 panic（u32 下溢）；不得讓開檔失敗。
        assert_eq!(
            collect_merges(|| panic!("reversed merge ref underflows")),
            Err(())
        );
    }

    #[test]
    fn xlsx_source_reads_solid_fills_including_blank_cells_and_theme_colors() {
        // #200：只收 `FillPattern::Solid` 的 `get_color()`；空白有填色的格
        // 也要進來；主題色已由 calamine 解析成 RGB；圖樣與 gray125 不近似。
        use rust_xlsxwriter::{Color as XColor, Format, FormatPattern, Workbook as XWorkbook};
        let path = temp_path("fills.xlsx");
        {
            let mut wb = XWorkbook::new();
            let ws = wb.add_worksheet();
            ws.set_name("Sheet1").expect("sheet name");
            let solid = Format::new().set_background_color(XColor::RGB(0xFFC7CE));
            let blank_solid = Format::new().set_background_color(XColor::RGB(0xC6EFCE));
            let medium = Format::new()
                .set_pattern(FormatPattern::MediumGray)
                .set_foreground_color(XColor::Red);
            let gray = Format::new().set_pattern(FormatPattern::Gray125);
            let themed = Format::new().set_background_color(XColor::Theme(4, 0));
            ws.write_string_with_format(0, 0, "solid", &solid)
                .expect("solid value cell");
            ws.write_blank(0, 1, &blank_solid)
                .expect("blank filled cell");
            ws.write_string_with_format(0, 2, "pattern", &medium)
                .expect("pattern cell");
            ws.write_string_with_format(0, 3, "gray", &gray)
                .expect("gray125 cell");
            ws.write_string_with_format(0, 4, "theme", &themed)
                .expect("theme cell");
            wb.save(&path).expect("save xlsx fixture");
        }
        let mut source = XlsxSource::open(&path).expect("open xlsx source");
        let loaded = assemble(&mut source).expect("assemble");
        let _ = std::fs::remove_file(&path);

        let sheet = &loaded.workbook.sheets[0];
        assert_eq!(
            sheet.get(0, 0).style.fill,
            Some(Fill::from_rgb(0xFFC7CE)),
            "a solid value cell is read"
        );
        assert_eq!(
            sheet.get(0, 1).style.fill,
            Some(Fill::from_rgb(0xC6EFCE)),
            "a blank filled cell is read"
        );
        assert_eq!(
            sheet.get(0, 1).value,
            Value::Empty,
            "the blank filled cell keeps no value"
        );
        assert_eq!(
            sheet.get(0, 2).style.fill,
            None,
            "pattern fills are not approximated"
        );
        assert_eq!(sheet.get(0, 3).style.fill, None, "gray125 is not a fill");
        assert_eq!(
            sheet.get(0, 4).style.fill,
            Some(Fill::from_rgb(0x4F81BD)),
            "theme colour 4 (accent1) resolves to the default palette RGB"
        );
        assert_eq!(loaded.summary.styles.read_failures, 0);
        assert_eq!(loaded.summary.styles.scan_skipped, 0);
    }

    #[test]
    fn fill_scan_stops_at_the_bbox_limit_and_discloses_the_skip() {
        // #200：空白填色只能用 `cells()` 掃 bbox；兩格相距整個 grid 時，
        // 掃到上限就停止、計數一次，A1（先掃到）的填色仍套用。
        use rust_xlsxwriter::{Color as XColor, Format, Workbook as XWorkbook};
        let path = temp_path("fill-scan-limit.xlsx");
        {
            let mut wb = XWorkbook::new();
            let ws = wb.add_worksheet();
            ws.set_name("Sheet1").expect("sheet name");
            let fmt = Format::new().set_background_color(XColor::RGB(0xBDD7EE));
            ws.write_blank(0, 0, &fmt).expect("first blank filled cell");
            ws.write_blank(
                (crate::model::MAX_ROWS - 1) as u32,
                (crate::model::MAX_COLS - 1) as u16,
                &fmt,
            )
            .expect("last blank filled cell");
            wb.save(&path).expect("save xlsx fixture");
        }
        let mut source = XlsxSource::open(&path).expect("open xlsx source");
        let loaded = assemble(&mut source).expect("a huge style bbox must not fail the open");
        let _ = std::fs::remove_file(&path);

        assert_eq!(
            loaded.workbook.sheets[0].get(0, 0).style.fill,
            Some(Fill::from_rgb(0xBDD7EE)),
            "fills seen before the cap are applied"
        );
        assert_eq!(
            loaded.summary.styles.scan_skipped, 1,
            "the sheet is counted once when the bbox scan stops"
        );
    }

    #[test]
    fn font_scan_shares_the_bbox_limit_and_discloses_the_skip() {
        // #201：空白字色格與填色共用同一個 bbox 上限；掃到上限就停止、計數
        // 一次，A1（先掃到）的字色仍套用。
        use rust_xlsxwriter::{Color as XColor, Format, Workbook as XWorkbook};
        let path = temp_path("font-scan-limit.xlsx");
        {
            let mut wb = XWorkbook::new();
            let ws = wb.add_worksheet();
            ws.set_name("Sheet1").expect("sheet name");
            let fmt = Format::new().set_font_color(XColor::RGB(0xC00000));
            ws.write_blank(0, 0, &fmt)
                .expect("first blank coloured cell");
            ws.write_blank(
                (crate::model::MAX_ROWS - 1) as u32,
                (crate::model::MAX_COLS - 1) as u16,
                &fmt,
            )
            .expect("last blank coloured cell");
            wb.save(&path).expect("save xlsx fixture");
        }
        let mut source = XlsxSource::open(&path).expect("open xlsx source");
        let loaded = assemble(&mut source).expect("a huge style bbox must not fail the open");
        let _ = std::fs::remove_file(&path);

        assert_eq!(
            loaded.workbook.sheets[0].get(0, 0).style.font_colour,
            Some(FontColour::from_rgb(0xC00000)),
            "colours seen before the cap are applied"
        );
        assert_eq!(
            loaded.summary.styles.scan_skipped, 1,
            "the sheet is counted once when the bbox scan stops"
        );
    }

    #[test]
    fn collect_styles_treats_errors_and_panics_as_unavailable() {
        // #200／#201：樣式讀取失敗是「這張表沒有樣式」，不是開檔失敗；呼叫端
        // 計入
        // read_failures 並在開檔狀態列揭露。
        assert!(
            collect_styles(|| Ok(StyleRange::empty())).is_ok(),
            "an empty style range is a successful read"
        );
        assert!(collect_styles(|| Err(XlsxError::XmlEof("styles"))).is_err());
        assert!(
            collect_styles(|| panic!("broken styles must not fail the open")).is_err(),
            "a panic is the same degradation"
        );
    }

    #[test]
    fn xlsx_source_reads_merges_after_cells_and_clears_covered_values() {
        // #168：用 rust_xlsxwriter 生成真實 xlsx（不提交二進位 fixture），走
        // 真路徑 `XlsxSource` + `assemble`。
        let path = temp_path("merges.xlsx");
        {
            let mut wb = rust_xlsxwriter::Workbook::new();
            let ws = wb.add_worksheet();
            ws.set_name("Sheet1").expect("sheet name");
            ws.merge_range(0, 0, 0, 2, "title", &rust_xlsxwriter::Format::new())
                .expect("1xN merge");
            ws.merge_range(2, 0, 3, 1, "tall", &rust_xlsxwriter::Format::new())
                .expect("NxM merge");
            // 覆蓋格有值（罕見的壞檔）：套用合併後要清掉，錨點留著。
            ws.write_string(0, 1, "covered").expect("covered cell");
            ws.write_string(3, 1, "covered").expect("covered cell");
            wb.save(&path).expect("save xlsx fixture");
        }
        let mut source = XlsxSource::open(&path).expect("open xlsx source");
        let loaded = assemble(&mut source).expect("assemble");
        let _ = std::fs::remove_file(&path);

        let sheet = &loaded.workbook.sheets[0];
        assert_eq!(
            sheet.merges(),
            &[MergeRect::new(0, 0, 0, 2), MergeRect::new(2, 0, 3, 1)],
            "both merges are applied in file order"
        );
        assert_eq!(
            sheet.get(0, 0).value,
            Value::Text("title".to_string()),
            "the anchor keeps its value"
        );
        assert_eq!(sheet.get(0, 1), Cell::default(), "covered value cleared");
        assert_eq!(sheet.get(3, 1), Cell::default(), "covered value cleared");
        assert_eq!(
            sheet.get(2, 0).value,
            Value::Text("tall".to_string()),
            "the NxM anchor keeps its value"
        );
        assert_eq!(sheet.used_range(), Some((0, 0, 3, 2)));
    }

    #[test]
    fn malformed_merge_xml_keeps_values_and_counts_a_read_failure() {
        // #174：`<mergeCells>` 壞掉（缺結束標籤）時，cells 已串流完成；合併
        // 整表丟棄、計一次讀取失敗，值仍在、不 panic。
        let path = temp_path("bad-merge-xml.xlsx");
        let mut wb = Workbook::new();
        wb.sheets[0]
            .set(0, 0, Cell::from_input("title"))
            .expect("A1");
        wb.sheets[0]
            .set(0, 2, Cell::from_input("other"))
            .expect("C1");
        wb.sheets[0].apply_load_merges([MergeRect::new(0, 0, 0, 1)]);
        save_workbook(&wb, &path).expect("write xlsx fixture");

        let xml = sheet_xml(&path);
        assert!(xml.contains("<mergeCells"), "fixture must carry a merge");
        rewrite_xlsx_part(
            &path,
            "xl/worksheets/sheet1.xml",
            &xml.replace("</mergeCells>", ""),
        );

        let mut source = XlsxSource::open(&path).expect("open xlsx source");
        let loaded = assemble(&mut source).expect("a bad merge block must not fail the open");
        let _ = std::fs::remove_file(&path);
        assert_eq!(
            loaded.merge_support,
            MergeSupport::Reads,
            "xlsx can read merges even when this sheet's read failed"
        );
        assert_eq!(loaded.summary.merges.read_failures, 1);
        let sheet = &loaded.workbook.sheets[0];
        assert!(sheet.merges().is_empty());
        assert_eq!(
            sheet.get(0, 0).value,
            Value::Text("title".to_string()),
            "the anchor value still loads"
        );
        assert_eq!(
            sheet.get(0, 2).value,
            Value::Text("other".to_string()),
            "the sheet is not replaced with an empty one"
        );
    }

    #[test]
    fn reversed_xlsx_merge_ref_is_normalised_and_applied() {
        // #174／D2 的 guard 換了形狀（#161）：calamine 0.39 起把反向 ref 正規
        // 化成 `A1:B2`，不再在 `get_dimension` 內 u32 下溢 panic。合併照常
        // 套用、不算讀取失敗，正規化後被覆蓋的 A2 值由合併規則清掉；圈外的
        // C3 不受影響。`collect_merges` 的 catch_unwind 仍留給上游未來再 panic
        // 的形狀。
        let path = temp_path("reversed-merge.xlsx");
        let mut wb = Workbook::new();
        wb.sheets[0]
            .set(0, 0, Cell::from_input("title"))
            .expect("A1");
        wb.sheets[0]
            .set(1, 0, Cell::from_input("kept"))
            .expect("A2");
        wb.sheets[0]
            .set(2, 2, Cell::from_input("outside"))
            .expect("C3");
        wb.sheets[0].apply_load_merges([MergeRect::new(0, 0, 0, 1)]);
        save_workbook(&wb, &path).expect("write xlsx fixture");

        let xml = sheet_xml(&path);
        assert!(xml.contains(r#"<mergeCell ref="A1:B1"/>"#), "{xml}");
        rewrite_xlsx_part(
            &path,
            "xl/worksheets/sheet1.xml",
            &xml.replace(r#"<mergeCell ref="A1:B1"/>"#, r#"<mergeCell ref="B2:A1"/>"#),
        );

        let mut source = XlsxSource::open(&path).expect("open xlsx source");
        let loaded = assemble(&mut source).expect("a reversed ref must load");
        let _ = std::fs::remove_file(&path);
        assert_eq!(
            loaded.summary.merges.read_failures, 0,
            "normalising a reversed ref is not a read failure"
        );
        let sheet = &loaded.workbook.sheets[0];
        let merges = sheet.merges();
        assert_eq!(merges.len(), 1, "the reversed ref is kept, not dropped");
        assert_eq!(
            merges[0],
            MergeRect::new(0, 0, 1, 1),
            "`B2:A1` applies as the normalised `A1:B2`"
        );
        assert_eq!(sheet.get(0, 0).value, Value::Text("title".to_string()));
        assert_eq!(
            sheet.get(1, 0).value,
            Value::Empty,
            "A2 is a covered cell now, so its value is cleared"
        );
        assert_eq!(
            sheet.get(2, 2).value,
            Value::Text("outside".to_string()),
            "a value outside the normalised merge still loads"
        );
        assert_eq!(
            loaded.summary.merges.applies.covered_values, 1,
            "the cleared covered value is counted"
        );
    }

    #[test]
    fn xlsx_source_reads_explicit_font_colours_and_skips_the_default() {
        // #201：明設字色進模型（theme 已解析成 RGB）、空白但有字色的格也進、
        // 沒有樣式的預設格不進。
        use rust_xlsxwriter::{Color as XColor, Format, Workbook as XWorkbook};
        let path = temp_path("font-colours.xlsx");
        {
            let mut wb = XWorkbook::new();
            let ws = wb.add_worksheet();
            ws.set_name("Sheet1").expect("sheet name");
            let red = Format::new().set_font_color(XColor::RGB(0xC00000));
            let themed = Format::new().set_font_color(XColor::Theme(4, 0));
            let blank_green = Format::new().set_font_color(XColor::RGB(0x548235));
            ws.write_string_with_format(0, 0, "red", &red)
                .expect("red value cell");
            ws.write_string_with_format(0, 1, "theme", &themed)
                .expect("theme value cell");
            ws.write_blank(0, 2, &blank_green)
                .expect("blank coloured cell");
            ws.write_string(1, 0, "plain").expect("default cell");
            wb.save(&path).expect("save xlsx fixture");
        }
        let mut source = XlsxSource::open(&path).expect("open xlsx source");
        let loaded = assemble(&mut source).expect("assemble");
        let _ = std::fs::remove_file(&path);

        let sheet = &loaded.workbook.sheets[0];
        assert_eq!(
            sheet.get(0, 0).style.font_colour,
            Some(FontColour::from_rgb(0xC00000)),
            "an explicit RGB font colour is read"
        );
        assert_eq!(
            sheet.get(0, 1).style.font_colour,
            Some(FontColour::from_rgb(0x4F81BD)),
            "theme colour 4 (accent1) resolves to the default palette RGB"
        );
        assert_eq!(
            sheet.get(0, 2).style.font_colour,
            Some(FontColour::from_rgb(0x548235)),
            "a blank cell with a font colour is read"
        );
        assert_eq!(sheet.get(0, 2).value, Value::Empty);
        assert_eq!(
            sheet.get(1, 0).style.font_colour,
            None,
            "a cell with no style gets no explicit font colour"
        );
        assert_eq!(loaded.summary.styles.read_failures, 0);
        assert_eq!(loaded.summary.styles.scan_skipped, 0);
    }

    #[test]
    fn indexed_font_colour_resolves_to_rgb() {
        // #201：indexed 色也由 calamine 解析成 RGB；把 writer 預設寫出的
        // `rgb="FFC00000"` 改寫成 `indexed="2"`（預設調色盤的紅色）。
        use rust_xlsxwriter::{Color as XColor, Format, Workbook as XWorkbook};
        let path = temp_path("indexed-font.xlsx");
        {
            let mut wb = XWorkbook::new();
            let ws = wb.add_worksheet();
            ws.set_name("Sheet1").expect("sheet name");
            let red = Format::new().set_font_color(XColor::RGB(0xC00000));
            ws.write_string_with_format(0, 0, "red", &red)
                .expect("coloured cell");
            wb.save(&path).expect("save xlsx fixture");
        }
        let styles = crate::test_support::xlsx_part(&path, "xl/styles.xml");
        assert!(
            styles.contains(r#"rgb="FFC00000""#),
            "the fixture must carry an explicit RGB font colour:\n{styles}"
        );
        crate::test_support::rewrite_xlsx_part(
            &path,
            "xl/styles.xml",
            &styles.replace(r#"rgb="FFC00000""#, r#"indexed="2""#),
        );

        let mut source = XlsxSource::open(&path).expect("open xlsx source");
        let loaded = assemble(&mut source).expect("assemble");
        let _ = std::fs::remove_file(&path);
        assert_eq!(
            loaded.workbook.sheets[0].get(0, 0).style.font_colour,
            Some(FontColour::from_rgb(0xFF0000)),
            "indexed colour 2 resolves to the palette red"
        );
    }

    #[test]
    fn font_colour_equal_to_the_xf0_default_is_not_imported() {
        // #201／ADR-0049 §4：與預設相同的字色視為未設定；沒有字型或沒有
        // `color` 時預設是「無」，任何 Some 都不同。
        let mut style = Style::default();
        let mut font = calamine::Font::default();
        font.color = Some(calamine::Color::rgb(0xC0, 0x00, 0x00));
        style.font = Some(font);
        let red = Some(FontColour::from_rgb(0xC00000));
        assert_eq!(font_colour_at(Some(&style), None), red);
        assert_eq!(
            font_colour_at(Some(&style), red),
            None,
            "the same colour as xf 0 is not imported"
        );
        assert_eq!(font_colour_at(None, red), None);
        let default_style = Style::default();
        assert_eq!(font_colour_at(Some(&default_style), None), None);
        assert_eq!(
            font_colour_at(Some(&default_style), red),
            None,
            "a default style has no font colour"
        );
    }

    #[test]
    fn xlsx_source_returns_the_default_summary() {
        // xlsx 沒有 CSV 截斷，也不丟棄公式 → 預設摘要（#130）。
        let path = temp_path("summary.xlsx");
        let mut wb = Workbook::new();
        wb.sheets[0]
            .set(0, 0, Cell::from_input("1"))
            .expect("A1 is in bounds");
        save_workbook(&wb, &path).expect("write xlsx fixture");
        let mut source = XlsxSource::open(&path).expect("open xlsx source");
        let loaded = assemble(&mut source).expect("assemble");
        let _ = std::fs::remove_file(&path);
        assert_eq!(loaded.summary, LoadSummary::default());
        assert_eq!(
            loaded.workbook.sheets[0].get(0, 0).value,
            Value::Number(1.0)
        );
    }
}
