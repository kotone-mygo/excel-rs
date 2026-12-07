//! 多格式開啟、開檔失敗分級、:e／:new、CSV 欄位分類與 ODS。
//!
//! #131 從 `src/tests.rs` 依區域拆出；行為與介面不變。

use crossterm::event::KeyCode;
use std::path::PathBuf;

use crate::load::Loaded;
use crate::model::{Cell as ModelCell, MAX_COLS, MAX_ROWS, Workbook};

use crate::test_support::*;
use crate::ui::OverlayKind;
use crate::vim::Mode;

// ---- 檔案與命令輔助 ----

/// 以 `io::save_workbook` 寫一份 xlsx，再改名成要開啟的副檔名。
///
/// #192：writer 只寫存檔格式（`.xlsx`／`.csv`），但唯讀格式的 fixture
/// （`.xlsm`／`.xltx`）內容仍是 xlsx；先寫成 `.xlsx` 再改名。
fn save_fixture_as(workbook: &Workbook, path: &std::path::Path) {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("fixture");
    let staged = tmp_path(&format!("{name}.xlsx"));
    crate::io::save_workbook(workbook, &staged).expect("write xlsx fixture");
    std::fs::rename(&staged, path).expect("rename the fixture");
}

/// 以 `io::save_workbook` 產開檔 fixture：兩張表、文字值與公式原文。
pub(super) fn write_open_fixture(name: &str) -> std::path::PathBuf {
    let mut wb = Workbook::new();
    wb.sheets[0]
        .set(0, 0, ModelCell::from_input("hello"))
        .unwrap();
    wb.sheets[0].set(1, 0, ModelCell::from_input("21")).unwrap();
    wb.sheets[0]
        .set(1, 1, ModelCell::from_input("=A2*2"))
        .unwrap();
    wb.add_sheet("Other").unwrap();
    wb.sheets[1]
        .set(0, 0, ModelCell::from_input("second"))
        .unwrap();
    let mut seed = crate::formula::all_formula_seed(&wb);
    crate::formula::recalc(&mut wb, &mut seed);
    let path = tmp_path(name);
    save_fixture_as(&wb, &path);
    path
}

/// 非 xlsx 的開啟訊息（#124）：`已開啟 <路徑>` 加唯讀存檔提示。
fn read_only_status(path: &std::path::Path) -> String {
    format!(
        "已開啟 {}（{}）",
        path.display(),
        crate::format::READ_ONLY_SAVE_HINT
    )
}

/// CSV 的開啟訊息（#166）：CSV 是存檔格式，沒有唯讀提示。
fn open_status(path: &std::path::Path) -> String {
    format!("已開啟 {}", path.display())
}

// ---- 多格式開啟（#124） ----

#[test]
fn colon_e_status_assembles_open_notices_in_order() {
    // #124（app seam）：提示只有一組括號、以 `；` 分隔，未載入公式在唯讀
    // 提示之前；xlsx 不加提示。直接呼叫 `status::opened` 是測試私有 helper
    // （CODING_STANDARDS「never promote a private helper for a test」），
    // 這裡改由 `:e` 驅動，只斷言使用者看得到的狀態列。
    use crate::format::READ_ONLY_SAVE_HINT;
    let writable = write_open_fixture("plain.xlsx");
    let mut h = Harness::new(200, 20);

    assert!(!type_cmd(&mut h, &format!("e {}", writable.display())));
    assert_eq!(
        h.state.status(),
        Some(format!("已開啟 {}", writable.display()).as_str())
    );

    let ods = committed_fixture("ods/issues.ods");
    assert!(!type_cmd(&mut h, &format!("e {}", ods.display())));
    assert_eq!(
        h.state.status(),
        Some(
            format!(
                "已開啟 {}（部分公式未載入 1 格；{READ_ONLY_SAVE_HINT}）",
                ods.display()
            )
            .as_str()
        )
    );
    let _ = std::fs::remove_file(&writable);
}

#[test]
fn colon_e_marks_read_only_formats_but_not_xlsx() {
    // #124（app seam）：非 .xlsx 開啟後狀態列帶唯讀存檔提示；.xlsx 沒有。
    let read_only = write_open_fixture("family.xlsm");
    let writable = write_open_fixture("plain.xlsx");
    let mut h = Harness::new(200, 20);

    assert!(!type_cmd(&mut h, &format!("e {}", read_only.display())));
    assert_eq!(
        h.state.status(),
        Some(read_only_status(&read_only).as_str())
    );
    h.render();
    assert!(
        h.status_rows()[0].contains(crate::format::READ_ONLY_SAVE_HINT),
        "status row must show the read-only hint, got: {}",
        h.status_rows()[0]
    );

    assert!(!type_cmd(&mut h, &format!("e {}", writable.display())));
    assert_eq!(
        h.state.status(),
        Some(format!("已開啟 {}", writable.display()).as_str())
    );
    h.render();
    assert!(
        !h.status_rows()[0].contains("唯讀格式"),
        "xlsx must not show the read-only hint, got: {}",
        h.status_rows()[0]
    );
    let _ = std::fs::remove_file(&read_only);
    let _ = std::fs::remove_file(&writable);
}

// ---- xls 讀取（#126） ----

#[test]
fn colon_e_opens_xls_with_values_formulas_and_read_only_notice() {
    // #126（app seam）：`.xls` 開啟後值與公式進模型；狀態列顯示唯讀提示，
    // 公式列顯示 `=A1*2` 原文。
    use crate::model::Value;
    let path = committed_fixture("xls/formulas.xls");
    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));

    assert_eq!(h.state.status(), Some(read_only_status(&path).as_str()));
    assert_eq!(h.state.sheet_count(), 2);
    assert_eq!(h.state.sheet_name(0), Some("Sheet1"));
    assert_eq!(h.state.sheet_name(1), Some("Sheet2"));
    assert_eq!(h.state.value(0, 0), Value::Number(10.0));
    h.place_cursor(1, 0);
    assert_eq!(h.state.formula_text(1, 0), Some("=A1*2".to_string()));
    assert_eq!(h.state.value(1, 0), Value::Number(20.0));
    h.render();
    assert_eq!(
        h.status_rows()[1],
        "=A1*2",
        "the formula line must show the BIFF formula with its = prefix"
    );
    assert!(
        h.status_rows()[0].contains(crate::format::READ_ONLY_SAVE_HINT),
        "status row must show the read-only hint, got: {}",
        h.status_rows()[0]
    );
}

#[test]
fn colon_e_xls_edit_recalcs_dependent_formulas() {
    // #126 驗收：開啟後改 A1，依賴它的 BIFF 公式經提交接縫重算；跨表
    // `Sheet2!A1` 參照也正確。
    use crate::model::Value;
    let path = committed_fixture("xls/formulas.xls");
    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));

    edit_commit(&mut h, 0, 0, "5");
    assert_eq!(h.state.value(0, 0), Value::Number(5.0));
    assert_eq!(h.state.value(1, 0), Value::Number(10.0), "A2 = A1*2");
    assert_eq!(
        h.state.value(2, 0),
        Value::Number(110.0),
        "A3 = 2*Sheet2!A1 must not change"
    );
    assert_eq!(
        h.state.value(3, 0),
        Value::Number(60.0),
        "A4 = A1+Sheet2!A1 must use the edited A1"
    );
    assert_eq!(h.state.formula_text(1, 0), Some("=A1*2".to_string()));
}

#[test]
fn colon_e_xls_unparseable_formula_reports_a_partial_load() {
    // #126 驗收：解析不了的非空公式不進模型、該格退回值，狀態列在唯讀
    // 提示旁顯示「部分公式未載入 1 格」。
    use crate::model::Value;
    let path = corrupt_xls_formula_fixture("unparseable.xls");
    let mut h = Harness::new(240, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));

    assert_eq!(
        h.state.status(),
        Some(
            format!(
                "已開啟 {}（部分公式未載入 1 格；{}）",
                path.display(),
                crate::format::READ_ONLY_SAVE_HINT
            )
            .as_str()
        )
    );
    h.place_cursor(1, 0);
    assert_eq!(h.state.formula_text(1, 0), None);
    assert_eq!(h.state.value(1, 0), Value::Number(20.0));
    assert_eq!(h.state.formula_text(2, 0), Some("=2*Sheet2!A1".to_string()));
    let _ = std::fs::remove_file(&path);
}

// ---- xls 合併（#174） ----

/// 產生含 A1:B1 合併與 C1 值的 xlsx，再由 `patch` 改寫 sheet1.xml（#174
/// 的降級 fixture；不提交額外二進位檔）。
fn patched_merge_fixture(name: &str, patch: impl FnOnce(String) -> String) -> PathBuf {
    use crate::model::MergeRect;
    let mut workbook = Workbook::new();
    workbook.sheets[0]
        .set(0, 0, ModelCell::from_input("title"))
        .expect("A1");
    workbook.sheets[0]
        .set(0, 2, ModelCell::from_input("other"))
        .expect("C1");
    workbook.sheets[0].apply_load_merges([MergeRect::new(0, 0, 0, 1)]);
    let path = tmp_path(name);
    save_fixture_as(&workbook, &path);
    let xml = sheet_xml(&path);
    rewrite_xlsx_part(&path, "xl/worksheets/sheet1.xml", &patch(xml));
    path
}

#[test]
fn colon_e_discloses_merge_load_degradation_in_order() {
    // #174：無效（單格）、重疊、單筆過大、總量超過與覆蓋值都只降級，值照
    // 常載入；狀態列依固定順序逐類揭露。出界的 ref（`XFE1`）另成一條測試：
    // calamine 0.39 起在解析階段就讓整表合併讀取失敗（#161），不再留給這裡
    // 逐筆分類。
    let path = patched_merge_fixture("degraded-merges.xlsx", |xml| {
        let extra = concat!(
            r#"<mergeCell ref="C1:C1"/>"#,
            r#"<mergeCell ref="B1:C1"/>"#,
            r#"<mergeCell ref="D2:CZ1001"/>"#,
            r#"<mergeCell ref="A2001:CV3000"/>"#,
        );
        let xml = xml.replace("</mergeCells>", &format!("{extra}</mergeCells>"));
        assert!(
            xml.contains("</mergeCells>"),
            "the merge block must exist to patch"
        );
        // 模擬覆蓋格有值（writer 不會寫）：B1 在 A1:B1 內，套用後應被清掉。
        let xml = xml.replacen(
            r#"<c r="A1""#,
            r#"<c r="B1" t="inlineStr"><is><t>covered</t></is></c><c r="A1""#,
            1,
        );
        assert!(xml.contains(r#"<c r="B1""#), "the covered cell must exist");
        xml
    });
    let mut h = Harness::new(240, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));
    let expected = format!(
        "已開啟 {}（無效合併 1 筆；重疊合併 1 筆；合併面積超過上限 1 筆；合併總面積超過上限，略過 1 筆；合併覆蓋格值丟棄 1 格）",
        path.display()
    );
    assert_eq!(h.state.status(), Some(expected.as_str()));
    h.render();
    assert!(
        h.buffer_text().contains("title"),
        "the valid merge and the sheet values still load"
    );
    use crate::model::Value;
    assert_eq!(h.state.value(0, 2), Value::Text("other".to_string()));
    assert_eq!(
        h.state.sheet_count(),
        1,
        "the sheet is not replaced with an empty one"
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn colon_e_discloses_an_out_of_bounds_merge_as_a_read_failure() {
    // #161：calamine 0.39 起把超出欄上限的 merge ref 當整張表的解析錯誤
    // （上游 #696），發生在本機逐筆分類之前：該表合併全丟、計一次讀取失敗，
    // 值照常載入並在狀態列揭露。
    let path = patched_merge_fixture("out-of-grid-merge.xlsx", |xml| {
        assert!(xml.contains("</mergeCells>"), "the merge block must exist");
        xml.replace(
            "</mergeCells>",
            r#"<mergeCell ref="D1:XFE1"/></mergeCells>"#,
        )
    });
    let mut h = Harness::new(240, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));
    let expected = format!("已開啟 {}（合併讀取失敗 1 張表）", path.display());
    assert_eq!(h.state.status(), Some(expected.as_str()));
    h.render();
    assert!(
        h.buffer_text().contains("title"),
        "the sheet values still load"
    );
    use crate::model::Value;
    assert_eq!(h.state.value(0, 0), Value::Text("title".to_string()));
    assert_eq!(h.state.value(0, 2), Value::Text("other".to_string()));
    assert_eq!(
        h.state.merged_count(),
        0,
        "the whole sheet's merges are dropped"
    );
    assert_eq!(
        h.state.sheet_count(),
        1,
        "the sheet is not replaced with an empty one"
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn colon_e_discloses_a_merge_read_failure_after_the_existing_notices() {
    // #174：壞 merge XML 只丟該表的合併並計一次讀取失敗；既有唯讀提示保持
    // 在前，值仍載入、檔案照常開啟。
    let path = patched_merge_fixture("bad-merge-status.xltx", |xml| {
        assert!(xml.contains("</mergeCells>"), "the merge block must exist");
        xml.replace("</mergeCells>", "")
    });
    let mut h = Harness::new(240, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));
    let expected = format!(
        "已開啟 {}（{}；合併讀取失敗 1 張表）",
        path.display(),
        crate::format::READ_ONLY_SAVE_HINT
    );
    assert_eq!(h.state.status(), Some(expected.as_str()));
    use crate::model::Value;
    assert_eq!(h.state.value(0, 0), Value::Text("title".to_string()));
    assert_eq!(h.state.value(0, 2), Value::Text("other".to_string()));
    let _ = std::fs::remove_file(&path);
}

#[test]
fn colon_e_opens_xls_merges_and_saves_them_like_xlsx() {
    // #174：BIFF 的合併（A1:B1、A2:A4、B2:D4）讀進模型後，顯示、游標吸附
    // 與 `:w out.xlsx` 的存回都與 xlsx 相同。期待值是 fixture 的輸入
    // （tests/fixtures/README.md 的 xls 段）。
    let path = committed_fixture("xls/merge_cells.xls");
    let mut h = Harness::new(120, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));
    assert_eq!(h.state.status(), Some(read_only_status(&path).as_str()));

    h.render();
    let screen = h.buffer_text();
    assert_eq!(
        screen.matches("Row Merge").count(),
        1,
        "the A1:B1 anchor value appears once:\n{screen}"
    );
    assert!(
        screen.contains("Not Merged"),
        "C1 is not merged and keeps its value:\n{screen}"
    );
    let (x, y) = screen_cell(&h, "B", "1");
    assert_eq!(
        h.terminal.backend().buffer()[(x, y)].symbol(),
        " ",
        "B1 is a covered cell"
    );

    // 游標只能停在錨點：`G` 落到使用範圍最後一列的 A4（A2:A4 的覆蓋格），
    // 吸附回 A2 並顯示完整範圍。
    h.press(KeyCode::Char('G'));
    assert_eq!(h.state.cursor(), (1, 0));
    h.render();
    let status = status_text(&h);
    assert!(
        status.contains("Sheet1!A2:A4"),
        "Normal status must show the whole xls merged range:\n{status}"
    );

    let out = tmp_path("xls-merges-roundtrip.xlsx");
    // #165／#169／#174／#200：xls 讀得到合併但讀不到填色，來源存檔揭露用
    // 「合併保留、來源填色不保留」版。
    type_cmd_warns_source_disclosure_without_styles(&mut h, &format!("w {}", out.display()));
    assert!(!out.exists(), "the warning must not write the target");
    assert!(!type_cmd(&mut h, &format!("w {}", out.display())));
    assert_eq!(
        h.state.status(),
        Some(format!("已存檔 {}", out.display()).as_str())
    );

    let xml = sheet_xml(&out);
    for range in ["A1:B1", "A2:A4", "B2:D4"] {
        assert!(
            xml.contains(&format!(r#"<mergeCell ref="{range}"/>"#)),
            "the saved xlsx must keep {range}:\n{xml}"
        );
    }
    let reopened = crate::io::load_workbook(&out).expect("saved xlsx must reopen");
    assert_eq!(
        reopened,
        h.state.workbook_snapshot(),
        "the xls merges, anchor values and other cells must survive :w"
    );
    let _ = std::fs::remove_file(&out);
}

#[test]
fn colon_w_saves_xls_as_xlsx_and_reopens_identically() {
    // #126 驗收：開 `.xls` 後 `:w out.xlsx` 成功、另存後再開值與可解析公式
    // 一致；`:w out.xls` 被既有存檔守衛拒絕且不建檔。
    let path = committed_fixture("xls/formulas.xls");
    let original = crate::io::load_workbook(&path).expect("fixture must load");
    let out = tmp_path("xls-roundtrip.xlsx");
    let rejected = tmp_path("xls-rejected.xls");
    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));

    // #166：存檔目標先驗，被拒的 `.xls` 不得消耗 #165 的來源存檔揭露。
    assert!(!type_cmd(&mut h, &format!("w {}", rejected.display())));
    assert_eq!(
        h.state.status(),
        Some(
            format!(
                "{}：{}",
                crate::format::SAVE_TARGET_REASON,
                rejected.display()
            )
            .as_str()
        )
    );
    assert!(
        h.state.source_disclosure_pending(),
        "a rejected target must not consume the warning"
    );
    assert_eq!(h.state.save_target(), Some(path.as_path()));
    assert!(
        !rejected.exists(),
        "a rejected .xls target must not be written"
    );

    // #165、#174、#200：第一次寫真正的 `.xlsx` 只提示重建（xls 合併保留、
    // 來源填色不保留），第二次才寫。
    type_cmd_warns_source_disclosure_without_styles(&mut h, &format!("w {}", out.display()));
    assert!(!out.exists(), "the warning must not write the target");
    assert!(!type_cmd(&mut h, &format!("w {}", out.display())));
    assert_eq!(
        h.state.status(),
        Some(format!("已存檔 {}", out.display()).as_str())
    );
    assert!(!h.state.is_dirty());

    let reopened = crate::io::load_workbook(&out).expect("saved xlsx must reopen");
    assert_eq!(
        reopened, original,
        "values, formulas and sheet order must survive the xls -> xlsx save"
    );
    let _ = std::fs::remove_file(&out);
}

// ---- 開檔失敗分級（#125） ----

#[test]
fn open_failures_are_classified_and_keep_the_document() {
    // #125（app seam）：容器不符、密碼保護與通用損壞各自一級訊息；每一種
    // 失敗都不換目前文件、不動存檔目標與未存檔狀態，狀態列不含讀取器原文。
    let ole_as_xlsx = tmp_path("ole-named.xlsx");
    std::fs::write(&ole_as_xlsx, b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1rest")
        .expect("write OLE fixture");
    let text_as_xlsx = tmp_path("text-named.xlsx");
    std::fs::write(&text_as_xlsx, "this is not an xlsx").expect("write text fixture");
    let unknown = tmp_path("mystery.dat");
    std::fs::write(&unknown, b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1rest")
        .expect("write unknown-extension fixture");
    let password = committed_fixture("errors/password_protected.xlsx");

    let cases = [
        (
            ole_as_xlsx.clone(),
            format!(
                "開啟失敗：{}：內容不是 xlsx（副檔名與內容不符？）",
                ole_as_xlsx.display()
            ),
        ),
        (
            text_as_xlsx.clone(),
            format!("開啟失敗：{}：不是有效的活頁簿", text_as_xlsx.display()),
        ),
        (
            unknown.clone(),
            format!("開啟失敗：{}：不是有效的活頁簿", unknown.display()),
        ),
        (
            password.clone(),
            format!("開啟失敗：{}：檔案有密碼保護，無法開啟", password.display()),
        ),
    ];

    let mut h = Harness::new(120, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "keep me");
    h.press(KeyCode::Esc);
    assert!(h.state.is_dirty(), "setup: the open document must be dirty");
    let before = h.state.workbook_snapshot();
    for (path, want) in cases {
        assert!(!type_cmd(&mut h, &format!("e! {}", path.display())));
        assert_eq!(
            h.state.status(),
            Some(want.as_str()),
            "{} must surface only the classified reason",
            path.display()
        );
        assert_eq!(
            h.state.workbook_snapshot(),
            before,
            "{} must keep the current document",
            path.display()
        );
        assert_eq!(
            h.state.save_target(),
            None,
            "{} must keep the save target",
            path.display()
        );
        assert!(
            h.state.is_dirty(),
            "{} must keep the unsaved state",
            path.display()
        );
    }
    let _ = std::fs::remove_file(&ole_as_xlsx);
    let _ = std::fs::remove_file(&text_as_xlsx);
    let _ = std::fs::remove_file(&unknown);
}

// ---- xlsb 開啟（#127） ----

#[test]
fn colon_e_opens_xlsb_and_saves_the_document_as_xlsx() {
    // #127 app seam：xlsb 開得起來、狀態列帶未載入公式與唯讀提示；
    // `:w out.xlsx` 寫出的內容等於目前活頁簿；`:w out.xlsb` 在寫檔前被拒，
    // 來源檔與存檔目標都不變。
    use crate::model::Value;
    let path = committed_fixture("xlsb/formula_values.xlsb");
    let bytes_before = std::fs::read(&path).expect("read xlsb fixture");
    let mut h = Harness::new(200, 20);

    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));
    // #159：`User(_xlfn.CONCAT,…)` 現在解析得過、保留原文，沒有「部分公式
    // 未載入」提示；唯讀存檔提示照舊。
    let expected = format!(
        "已開啟 {}（{}）",
        path.display(),
        crate::format::READ_ONLY_SAVE_HINT
    );
    assert_eq!(h.state.status(), Some(expected.as_str()));
    assert_eq!(h.state.value(0, 0), Value::Number(3.0));
    assert_eq!(h.state.formula_text(0, 0), Some("=1+2".to_string()));
    h.render();
    assert!(
        h.status_rows()[0].contains(crate::format::READ_ONLY_SAVE_HINT),
        "status row must show the read-only hint, got: {}",
        h.status_rows()[0]
    );

    let rejected = tmp_path("from-xlsb.xlsb");
    // #166：存檔目標先驗，被拒的 `.xlsb` 不得消耗 #165 的來源存檔揭露。
    assert!(!type_cmd(&mut h, &format!("w {}", rejected.display())));
    assert_eq!(
        h.state.status(),
        Some(
            format!(
                "{}：{}",
                crate::format::SAVE_TARGET_REASON,
                rejected.display()
            )
            .as_str()
        )
    );
    assert!(
        h.state.source_disclosure_pending(),
        "a rejected target must not consume the warning"
    );
    assert_eq!(
        h.state.save_target(),
        Some(path.as_path()),
        "a rejected save must keep the xlsb save target"
    );
    assert!(!rejected.exists(), "a rejected target must not be written");

    let out = tmp_path("from-xlsb.xlsx");
    // #165、#200：第一次寫 `.xlsx` 只提示重建（xlsb 的合併與填色都不保留），
    // 第二次才寫。
    type_cmd_warns_source_disclosure_without_merges(&mut h, &format!("w {}", out.display()));
    assert!(!out.exists(), "the warning must not write the target");
    assert!(!type_cmd(&mut h, &format!("w {}", out.display())));
    assert_eq!(
        h.state.status(),
        Some(format!("已存檔 {}", out.display()).as_str())
    );
    let Loaded { workbook: back, .. } = crate::io::load_workbook_with_summary(&out)
        .expect("the saved xlsx must reopen through the dispatcher");
    assert_eq!(
        back,
        h.state.workbook_snapshot(),
        "saving as xlsx must keep values and formula text"
    );
    assert_eq!(
        std::fs::read(&path).expect("reread xlsb fixture"),
        bytes_before,
        "opening and saving must never modify the read-only source"
    );
    let _ = std::fs::remove_file(&out);
}

// ---- CSV 開啟（#95） ----

#[test]
fn colon_e_opens_csv_and_resets_document() {
    // #96（Seam 1）：`:e data.csv` 換成檔案內容；工作表名＝檔名去副檔名；
    // 狀態列 `已開啟 <路徑>`、標題列 basename、游標回 A1、歷史清空、乾淨；
    // 剪貼簿與搜尋字串保留；開檔不只讀不寫。
    let path = write_csv_fixture("data.csv", "name,qty\napple,42\n");
    let bytes_before = std::fs::read(&path).expect("read csv fixture bytes");
    let mut h = Harness::new(200, 20);
    // 非文件狀態：剪貼簿與搜尋字串換文件後必須保留。
    put_text(&mut h, 0, 0, "clip me");
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('y'));
    assert!(h.state.clipboard().is_some(), "setup must fill clipboard");
    put_text(&mut h, 2, 0, "needle");
    h.place_cursor(2, 0);
    h.press(KeyCode::Char('/'));
    type_str(&mut h, "needle");
    h.press(KeyCode::Enter);
    assert_eq!(h.state.search_query(), Some("needle"));
    let baseline = save_baseline(&mut h);
    // 留下可觀察的舊歷史：redo 一筆、游標不在 A1、viewport 非預設。
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "temp");
    h.press(KeyCode::Esc);
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.redo_depth(), 1, "setup must leave one redo entry");
    h.place_cursor(3, 2);
    h.stage_viewport_anchor(2, 1);

    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.save_target(), Some(path.as_path()));
    assert!(!h.state.is_dirty(), ":e must recompute the clean baseline");
    assert_eq!(h.state.undo_depth(), 0);
    assert_eq!(h.state.redo_depth(), 0);
    assert_eq!(h.state.cursor(), (0, 0), "cursor must return to A1");
    assert_eq!(h.state.active_sheet(), 0);
    assert_eq!(h.state.sheet_name(0), Some("data"));
    let viewport = h.state.viewport();
    assert_eq!((viewport.top, viewport.left), (0, 0), "viewport must reset");
    assert_eq!(
        h.state.value(0, 0),
        crate::model::Value::Text("name".to_string())
    );
    assert_eq!(
        h.state.value(1, 1),
        crate::model::Value::Number(42.0),
        "a numeric field must be a number under field classification"
    );
    let opened_status = open_status(&path);
    assert_eq!(h.state.status(), Some(opened_status.as_str()));
    assert_eq!(
        std::fs::read(&path).expect("read csv after open"),
        bytes_before,
        ":e must not write to disk"
    );
    assert!(h.state.clipboard().is_some(), "clipboard must survive open");
    assert_eq!(
        h.state.search_query(),
        Some("needle"),
        "search query must survive open"
    );
    // 標題列顯示 basename、狀態列沒有未存檔標記。
    h.render();
    let title = "excel-rs — data.csv";
    assert!(
        compact(&h.buffer_text()).contains(&compact(title)),
        "title must show the opened file name:\n{}",
        h.buffer_text()
    );
    let status_row = &h.status_rows()[0];
    assert!(
        status_row.contains(&opened_status),
        "status must report the opened path, got: {status_row}"
    );
    assert!(
        !status_row.contains("[+]"),
        "clean document must not show [+]: {status_row}"
    );
    cleanup_csv_fixture(&path);
    let _ = std::fs::remove_file(&baseline);
}

#[test]
fn colon_e_opens_empty_single_row_and_uppercase_csv() {
    // #96（Seam 1）：空檔案與只有一列的 CSV 也能開啟；`.CSV` 大寫等價。
    use crate::model::Value;
    let empty = write_csv_fixture("empty.csv", "");
    let single = write_csv_fixture("single.csv", "only");
    let upper = write_csv_fixture("UPPER.CSV", "a,b");
    let mut h = Harness::new(120, 20);

    assert!(!type_cmd(&mut h, &format!("e {}", empty.display())));
    assert_eq!(h.state.sheet_name(0), Some("empty"));
    assert_eq!(h.state.cell(0, 0), crate::model::Cell::default());
    assert!(!h.state.is_dirty());
    assert_eq!(h.state.status(), Some(open_status(&empty).as_str()));

    assert!(!type_cmd(&mut h, &format!("e {}", single.display())));
    assert_eq!(h.state.value(0, 0), Value::Text("only".to_string()));

    assert!(!type_cmd(&mut h, &format!("e {}", upper.display())));
    assert_eq!(h.state.sheet_name(0), Some("UPPER"));
    assert_eq!(h.state.value(0, 0), Value::Text("a".to_string()));
    assert_eq!(h.state.value(0, 1), Value::Text("b".to_string()));
    cleanup_csv_fixture(&empty);
    cleanup_csv_fixture(&single);
    cleanup_csv_fixture(&upper);
}

#[test]
fn colon_e_csv_truncated_rows_report_excel_grid_limit() {
    // #117：第 1,048,577 列才截斷；狀態列顯示新上限，第 1,048,577 列不進
    // 活頁簿。空列以 `\n` 串接，不逐列 format!（省記憶體也省時間）。
    use crate::model::Value;
    let mut content = "\n".repeat(MAX_ROWS - 1);
    content.push_str("last\noverflow\n");
    let path = write_csv_fixture("rows.csv", &content);
    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));
    let expected = format!("已開啟 {}（僅載入前 1048576 列）", path.display(),);
    assert_eq!(h.state.status(), Some(expected.as_str()));
    assert!(
        !h.state.status().unwrap().contains("[+]"),
        "truncation status must not look like an unsaved marker"
    );
    assert_eq!(
        h.state.value(MAX_ROWS - 1, 0),
        Value::Text("last".to_string()),
        "the 1,048,576th row must be loaded"
    );
    assert_eq!(
        h.state.value(MAX_ROWS, 0),
        Value::Empty,
        "the 1,048,577th row must not be loaded"
    );
    h.render();
    assert!(
        h.status_rows()[0].contains("僅載入前 1048576 列"),
        "status row must show the row limit, got: {}",
        h.status_rows()[0]
    );
    cleanup_csv_fixture(&path);
}

#[test]
fn colon_e_csv_truncated_columns_report_excel_grid_limit() {
    // #117：第 16,385 欄只載入前 16,384 欄；狀態列明示欄截斷，第 16,385 欄
    // 不進活頁簿，超出上限的內容仍被吃掉、下一列位置正確。
    use crate::model::Value;
    let wide: Vec<String> = (0..=MAX_COLS).map(|c| format!("c{c}")).collect();
    let content = format!("{}\nafter\n", wide.join(","));
    let path = write_csv_fixture("wide.csv", &content);
    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));
    let expected = format!("已開啟 {}（僅載入前 16384 欄）", path.display(),);
    assert_eq!(h.state.status(), Some(expected.as_str()));
    assert!(!h.state.status().unwrap().contains("[+]"));
    assert_eq!(
        h.state.value(0, MAX_COLS - 1),
        Value::Text(format!("c{}", MAX_COLS - 1))
    );
    assert_eq!(
        h.state.value(0, MAX_COLS),
        Value::Empty,
        "the 16,385th column must not be loaded"
    );
    assert_eq!(h.state.value(1, 0), Value::Text("after".to_string()));
    h.render();
    assert!(
        h.status_rows()[0].contains("僅載入前 16384 欄"),
        "status row must show the column limit, got: {}",
        h.status_rows()[0]
    );
    cleanup_csv_fixture(&path);
}

#[test]
fn colon_e_csv_truncated_rows_and_columns_report_both_limits() {
    // #117：列與欄同時超過上限時訊息同時列出兩者。
    use crate::model::Value;
    let wide: Vec<String> = (0..=MAX_COLS).map(|c| format!("c{c}")).collect();
    let mut content = format!("{}\n", wide.join(","));
    content.push_str(&"\n".repeat(MAX_ROWS - 2));
    content.push_str("last\noverflow\n");
    let path = write_csv_fixture("both.csv", &content);
    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));
    let expected = format!("已開啟 {}（僅載入前 1048576 列、16384 欄）", path.display(),);
    assert_eq!(h.state.status(), Some(expected.as_str()));
    assert_eq!(
        h.state.value(0, MAX_COLS - 1),
        Value::Text(format!("c{}", MAX_COLS - 1))
    );
    assert_eq!(h.state.value(0, MAX_COLS), Value::Empty);
    assert_eq!(
        h.state.value(MAX_ROWS - 1, 0),
        Value::Text("last".to_string())
    );
    assert_eq!(
        h.state.value(MAX_ROWS, 0),
        Value::Empty,
        "the 1,048,577th row must not be loaded"
    );
    h.render();
    assert!(
        h.status_rows()[0].contains("僅載入前 1048576 列、16384 欄"),
        "status row must show both limits, got: {}",
        h.status_rows()[0]
    );
    cleanup_csv_fixture(&path);
}

#[test]
fn colon_e_csv_exact_limits_keep_status_unchanged() {
    // #117：剛好 1,048,576 列／16,384 欄不算截斷，狀態列與 #96 相同。
    let mut rows = "\n".repeat(MAX_ROWS - 1);
    rows.push_str("last\n");
    let row_path = write_csv_fixture("exact-rows.csv", &rows);
    let wide: Vec<String> = (0..MAX_COLS).map(|c| format!("c{c}")).collect();
    let col_path = write_csv_fixture("exact-cols.csv", wide.join(","));
    let mut h = Harness::new(200, 20);

    assert!(!type_cmd(&mut h, &format!("e {}", row_path.display())));
    assert_eq!(
        h.state.status(),
        Some(open_status(&row_path).as_str()),
        "exactly 1,048,576 rows must not be reported as truncated"
    );
    assert_eq!(
        h.state.value(MAX_ROWS - 1, 0),
        crate::model::Value::Text("last".to_string())
    );

    assert!(!type_cmd(&mut h, &format!("e {}", col_path.display())));
    assert_eq!(
        h.state.status(),
        Some(open_status(&col_path).as_str()),
        "exactly 16,384 columns must not be reported as truncated"
    );
    cleanup_csv_fixture(&row_path);
    cleanup_csv_fixture(&col_path);
}

#[test]
fn colon_w_saves_csv_open_workbook_with_sanitized_sheet_name() {
    // #96（Seam 1）：工作表名淨化與截斷後，存成 xlsx 不因表名失敗。
    let long_stem = "工作表".repeat(11);
    let csv = write_csv_fixture(&format!("{long_stem}.csv"), "x\n");
    let dir = csv.parent().expect("fixture has a dir").to_path_buf();
    let out = dir.join("out.xlsx");
    let expected_name = format!("{}工", "工作表".repeat(10));
    let mut h = Harness::new(120, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", csv.display())));
    assert_eq!(h.state.sheet_name(0), Some(expected_name.as_str()));
    assert!(!type_cmd(&mut h, &format!("w {}", out.display())));
    assert_eq!(
        h.state.status(),
        Some(format!("已存檔 {}", out.display()).as_str())
    );
    let back = crate::io::load_workbook(&out).expect("saved xlsx must load");
    assert_eq!(
        back.sheets[0].name, expected_name,
        "sanitized sheet name must survive xlsx save"
    );
    cleanup_csv_fixture(&csv);
}

#[test]
fn colon_e_bang_forces_csv_open_when_dirty() {
    // #96（Seam 1）：`:e` 在未存檔時仍擋下並保留文件；`:e!` 可強制換成 CSV。
    let path = write_csv_fixture("force.csv", "v\n1\n");
    let mut h = Harness::new(120, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "draft");
    h.press(KeyCode::Esc);
    assert!(h.state.is_dirty());
    let before = h.state.workbook_snapshot();

    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));
    assert!(
        h.state
            .status()
            .is_some_and(|status| status.contains("未存檔變更")),
        "dirty guard must fire, got: {:?}",
        h.state.status()
    );
    assert_eq!(h.state.workbook_snapshot(), before);
    assert_eq!(h.state.save_target(), None);
    assert!(h.state.is_dirty());

    assert!(!type_cmd(&mut h, &format!("e! {}", path.display())));
    assert_eq!(h.state.save_target(), Some(path.as_path()));
    assert!(!h.state.is_dirty());
    assert_eq!(h.state.cursor(), (0, 0));
    assert_eq!(h.state.undo_depth(), 0);
    assert_eq!(h.state.redo_depth(), 0);
    assert_eq!(h.state.status(), Some(open_status(&path).as_str()));
    cleanup_csv_fixture(&path);
}

#[test]
fn colon_e_reports_non_utf8_csv_and_keeps_document() {
    // #98（Seam 1）：非 UTF-8 的 `.csv` 只給一級訊息，byte offset 不上狀態列；
    // 目前文件、存檔目標與未存檔狀態都不變。
    let path = write_csv_fixture("bad-encoding.csv", b"ok,\xff\n");
    let target = tmp_path("before-non-utf8.xlsx");
    let mut h = Harness::new(120, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "keep");
    h.press(KeyCode::Esc);
    h.stage_save_target(target.clone());
    let before = h.state.workbook_snapshot();
    assert!(h.state.is_dirty(), "setup must leave unsaved changes");

    assert!(!type_cmd(&mut h, &format!("e! {}", path.display())));
    assert_eq!(h.state.mode(), Mode::Normal);
    let want = format!("開啟失敗：{}：不是 UTF-8 文字", path.display());
    assert_eq!(h.state.status(), Some(want.as_str()));
    assert!(
        !h.state.status().unwrap_or_default().contains("byte"),
        "byte offset must stay out of the status bar"
    );
    assert_eq!(
        h.state.workbook_snapshot(),
        before,
        "failed open must keep the current document"
    );
    assert_eq!(
        h.state.save_target(),
        Some(target.as_path()),
        "failed open must keep the save target"
    );
    assert!(
        h.state.is_dirty(),
        "failed open must keep the unsaved state"
    );
    cleanup_csv_fixture(&path);
}

#[test]
fn colon_e_reports_binary_csv_and_keeps_document() {
    // #98（Seam 1）：檔首是 ZIP／OLE magic 的 `.csv` 顯示「內容不是 CSV」；
    // 目前文件、存檔目標與未存檔狀態都不變。
    let zip = write_csv_fixture("zip-disguised.csv", b"PK\x03\x04rest");
    let ole = write_csv_fixture("ole-disguised.csv", b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1rest");
    let target = tmp_path("before-binary.xlsx");
    let mut h = Harness::new(120, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "keep");
    h.press(KeyCode::Esc);
    h.stage_save_target(target.clone());
    let before = h.state.workbook_snapshot();
    assert!(h.state.is_dirty(), "setup must leave unsaved changes");

    for path in [&zip, &ole] {
        assert!(!type_cmd(&mut h, &format!("e! {}", path.display())));
        assert_eq!(h.state.mode(), Mode::Normal);
        let want = format!(
            "開啟失敗：{}：內容不是 CSV（副檔名與內容不符？）",
            path.display()
        );
        assert_eq!(h.state.status(), Some(want.as_str()));
        assert_eq!(
            h.state.workbook_snapshot(),
            before,
            "failed open must keep the current document"
        );
        assert_eq!(
            h.state.save_target(),
            Some(target.as_path()),
            "failed open must keep the save target"
        );
        assert!(
            h.state.is_dirty(),
            "failed open must keep the unsaved state"
        );
    }
    cleanup_csv_fixture(&zip);
    cleanup_csv_fixture(&ole);
}

#[test]
fn colon_w_failed_write_keeps_save_target() {
    // #96：`:w <路徑>` 只有寫出成功才更新存檔目標（ADR-0020）；失敗時
    // 目標與未存檔狀態都不動。
    let previous = save_baseline(&mut Harness::new(80, 20));
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "draft");
    h.press(KeyCode::Esc);
    assert!(h.state.is_dirty());
    h.stage_save_target(previous.clone());
    let missing = previous
        .parent()
        .expect("baseline has a dir")
        .join("no-such-dir")
        .join("x.xlsx");
    assert!(!type_cmd(&mut h, &format!("w {}", missing.display())));
    assert!(
        h.state
            .status()
            .is_some_and(|status| status.contains("寫入失敗")),
        "failed write must surface, got: {:?}",
        h.state.status()
    );
    assert_eq!(
        h.state.save_target(),
        Some(previous.as_path()),
        "failed write must not move the save target"
    );
    assert!(h.state.is_dirty(), "failed write must stay dirty");
    let _ = std::fs::remove_file(&previous);
}

// ---- CSV 欄位分類（#121） ----

#[test]
fn colon_e_csv_types_by_value_and_quoted_newline_render() {
    // #121（ADR-0026）：欄位分類值優先，拼法不阻擋型別；`=` 不會變公式格；
    // 前導零仍是文字；引號內 CRLF 正規化成 LF 並在 grid 上顯示為多行。
    use crate::model::Value;
    let path = write_csv_fixture(
        "types.csv",
        "6.00,00123,1.50,true,=SUM(A1:A3),2024-01-02,TRUE,42\n\
         note,\"line1\r\nline2\"\n",
    );
    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));
    assert_eq!(h.state.value(0, 0), Value::Number(6.0));
    assert_eq!(
        h.state.cell_text(0, 0),
        "6",
        "6.00 must render as 6, not its original spelling"
    );
    assert_eq!(h.state.value(0, 1), Value::Text("00123".to_string()));
    assert_eq!(h.state.value(0, 2), Value::Number(1.5));
    assert_eq!(h.state.value(0, 3), Value::Bool(true));
    assert_eq!(
        h.state.cell_text(0, 3),
        "TRUE",
        "a CSV `true` field must render as TRUE"
    );
    assert_eq!(h.state.value(0, 4), Value::Text("=SUM(A1:A3)".to_string()));
    assert_eq!(
        h.state.formula_text(0, 4),
        None,
        "CSV must never produce a formula cell"
    );
    assert_eq!(h.state.value(0, 5), Value::Date("2024-01-02".to_string()));
    assert_eq!(h.state.value(0, 6), Value::Bool(true));
    assert_eq!(h.state.value(0, 7), Value::Number(42.0));
    assert_eq!(h.state.value(1, 1), Value::Text("line1\nline2".to_string()));

    // A1 is a real number now: an inserted formula over it computes 12.
    h.place_cursor(2, 1);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "=A1*2");
    h.press(KeyCode::Enter);
    assert_eq!(h.state.value(2, 1), Value::Number(12.0));
    assert_eq!(h.state.cell_text(2, 1), "12");

    h.render();
    let text = h.buffer_text();
    let line1 = text
        .lines()
        .position(|line| line.contains("line1"))
        .expect("grid must show the first quoted line");
    let line2 = text
        .lines()
        .position(|line| line.contains("line2"))
        .expect("grid must show the second quoted line");
    assert_ne!(line1, line2, "in-cell LF must render as multiple lines");
    cleanup_csv_fixture(&path);
}

#[test]
fn colon_e_csv_w_saves_classified_types_as_xlsx_cells() {
    // #121 驗收：`:w out.xlsx` 之後 6.00 是數值格、00123 是字串格（zip 檢查）。
    let csv = write_csv_fixture("save-types.csv", "6.00,00123\n");
    let out = csv.parent().expect("fixture has a dir").join("out.xlsx");
    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", csv.display())));
    assert!(!type_cmd(&mut h, &format!("w {}", out.display())));
    assert_eq!(
        h.state.status(),
        Some(format!("已存檔 {}", out.display()).as_str())
    );

    let xml = sheet_xml(&out);
    let a1 = cell_xml(&xml, "A1");
    assert!(
        a1.contains("<v>6</v>") && !a1.contains("t=\"s\""),
        "6.00 must be written as a numeric cell; got: {a1}"
    );
    let b1 = cell_xml(&xml, "B1");
    assert!(
        b1.contains("t=\"s\""),
        "00123 must be written as a string cell; got: {b1}"
    );
    let shared = xlsx_part(&out, "xl/sharedStrings.xml");
    assert!(
        shared.contains("00123"),
        "the string cell must keep the leading zero; got: {shared}"
    );
    cleanup_csv_fixture(&csv);
}

// ---- CSV 編碼（#138） ----

/// 以 `encoding_rs` 的 Big5 編碼器由 UTF-8 原文產生 fixture 位元組（#138）：
/// 測試輸入在測試時生成，不提交二進位檔。
fn big5_bytes(text: &str) -> Vec<u8> {
    encoded_bytes(encoding_rs::BIG5, text)
}

/// 寫一個 Big5 編碼的 `.csv` fixture（原文轉碼後落檔）。
fn write_big5_csv(name: &str, text: &str) -> PathBuf {
    write_encoded_csv(name, encoding_rs::BIG5, text)
}

#[test]
fn colon_e_explicit_big5_decodes_grid_and_reports_canonical_label() {
    // #138：`:e ++enc=big5` 以 Big5 解碼；grid 顯示中文，狀態列說
    // `big5`（canonical；輸入的別名不進訊息）。
    let path = write_big5_csv("big5.csv", "姓名,城市\n小明,台北\n");
    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(
        &mut h,
        &format!("e ++enc=big5 {}", path.display())
    ));
    assert_eq!(
        h.state.value(0, 0),
        crate::model::Value::Text("姓名".to_string())
    );
    assert_eq!(
        h.state.value(1, 0),
        crate::model::Value::Text("小明".to_string())
    );
    assert_eq!(
        h.state.value(1, 1),
        crate::model::Value::Text("台北".to_string())
    );
    assert_eq!(
        h.state.status(),
        Some(format!("已開啟 {}（big5）", path.display(),).as_str())
    );
    h.render();
    let text = h.buffer_text();
    assert!(
        compact(&text).contains("小明"),
        "grid must show decoded Big5 CJK:\n{text}"
    );
    assert!(
        text.contains("big5"),
        "status must show the canonical label:\n{text}"
    );
    cleanup_csv_fixture(&path);
}

#[test]
fn colon_e_big5_aliases_open_and_display_canonical_label() {
    // #138：`cp950`／`ms950` 是 `big5` 的別名；大小寫無關。狀態列一律顯示
    // canonical `big5`，輸入的別名不進訊息。
    use crate::model::Value;
    let path = write_big5_csv("aliases.csv", "名稱,數量\n蘋果,3\n");
    for alias in ["cp950", "ms950", "MS950", "BIG5"] {
        let mut h = Harness::new(160, 20);
        assert!(!type_cmd(
            &mut h,
            &format!("e ++enc={alias} {}", path.display())
        ));
        assert_eq!(
            h.state.value(1, 0),
            Value::Text("蘋果".to_string()),
            "`{alias}` must decode the Big5 fixture"
        );
        let expected = format!("已開啟 {}（big5）", path.display(),);
        assert_eq!(h.state.status(), Some(expected.as_str()), "alias: {alias}");
    }
    cleanup_csv_fixture(&path);
}

#[test]
fn colon_e_encoding_respects_unsaved_guard_and_bang_replaces_it() {
    // #138：`:e ++enc=big5` 受未存檔守衛（文件、存檔目標、髒狀態不變）；
    // `:e! ++enc=big5` 才強制換檔。
    use crate::model::Value;
    let path = write_big5_csv("guard.csv", "甲,乙\n");
    let target = tmp_path("encoding-guard.xlsx");
    let mut h = Harness::new(160, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "keep");
    h.press(KeyCode::Esc);
    h.stage_save_target(target.clone());
    let before = h.state.workbook_snapshot();
    assert!(h.state.is_dirty(), "setup must leave unsaved changes");

    assert!(!type_cmd(
        &mut h,
        &format!("e ++enc=big5 {}", path.display())
    ));
    assert_eq!(
        h.state.status(),
        Some("未存檔變更，先 :w 存檔或 :e! 強制開啟")
    );
    assert_eq!(
        h.state.workbook_snapshot(),
        before,
        "guarded :e must keep the current document"
    );
    assert_eq!(h.state.save_target(), Some(target.as_path()));
    assert!(h.state.is_dirty());

    assert!(!type_cmd(
        &mut h,
        &format!("e! ++enc=big5 {}", path.display())
    ));
    assert_eq!(h.state.save_target(), Some(path.as_path()));
    assert!(!h.state.is_dirty(), ":e! must recompute the clean baseline");
    assert_eq!(h.state.value(0, 0), Value::Text("甲".to_string()));
    cleanup_csv_fixture(&path);
}

#[test]
fn colon_e_explicit_utf8_is_strict_and_has_no_encoding_notice() {
    // #138：明確 `utf-8` 就是嚴格 UTF-8，關閉自動偵測；
    // 成功開啟不加編碼通知，非法位元組報 `不是 UTF-8 文字`。
    use crate::model::Value;
    let good = write_csv_fixture("strict-utf8.csv", "姓名\n小明\n");
    let bad = write_csv_fixture("bad-utf8.csv", b"ok,\xff\n");
    let mut h = Harness::new(160, 20);

    assert!(!type_cmd(
        &mut h,
        &format!("e ++enc=utf-8 {}", good.display())
    ));
    assert_eq!(h.state.value(1, 0), Value::Text("小明".to_string()));
    assert_eq!(h.state.status(), Some(open_status(&good).as_str()));

    assert!(!type_cmd(
        &mut h,
        &format!("e! ++enc=utf-8 {}", bad.display())
    ));
    assert_eq!(
        h.state.status(),
        Some(format!("開啟失敗：{}：不是 UTF-8 文字", bad.display()).as_str())
    );
    assert_eq!(
        h.state.save_target(),
        Some(good.as_path()),
        "a failed strict UTF-8 open must keep the current document"
    );
    cleanup_csv_fixture(&good);
    cleanup_csv_fixture(&bad);
}

#[test]
fn colon_e_big5_decode_failure_keeps_document_and_save_target() {
    // #138：指定 big5 但欄位含非法 Big5 位元組 → 硬錯誤；狀態列只說
    // `不是 big5 文字`，文件與存檔目標不變。byte offset 只在 log（由
    // `src/tests/cmdline.rs` 的日誌測試釘住）。
    let mut content = big5_bytes("ok,");
    content.push(0xFF);
    content.push(b'\n');
    let path = write_csv_fixture("bad-big5.csv", &content);
    let target = tmp_path("big5-failure-target.xlsx");
    let mut h = Harness::new(160, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "keep");
    h.press(KeyCode::Esc);
    h.stage_save_target(target.clone());
    let before = h.state.workbook_snapshot();

    assert!(!type_cmd(
        &mut h,
        &format!("e! ++enc=big5 {}", path.display())
    ));
    let status = h.state.status().unwrap_or_default().to_string();
    assert_eq!(
        status,
        format!("開啟失敗：{}：不是 big5 文字", path.display())
    );
    assert!(
        !status.contains("byte"),
        "byte offset must stay out of the status bar: {status}"
    );
    assert_eq!(
        h.state.workbook_snapshot(),
        before,
        "failed Big5 decode must keep the current document"
    );
    assert_eq!(
        h.state.save_target(),
        Some(target.as_path()),
        "failed Big5 decode must keep the save target"
    );
    assert!(
        h.state.is_dirty(),
        "failed open must not touch unsaved state"
    );
    cleanup_csv_fixture(&path);
}

#[test]
fn colon_e_encoding_usage_errors_do_not_open_or_touch_document() {
    // #138：未知名稱、非 CSV（存在與否）、缺路徑、未知／重複 `++` 選項都只
    // 寫狀態列，不開檔、不動目前文件與存檔目標。
    let csv = write_big5_csv("usage.csv", "甲\n");
    let dir = csv.parent().expect("fixture has a dir").to_path_buf();
    let notes = dir.join("notes.txt");
    std::fs::write(&notes, "not a csv").expect("write non-csv fixture");
    let missing_notes = dir.join("missing.txt");
    let usage = "用法：:e [++enc=<編碼>] <路徑>".to_string();
    let mut h = Harness::new(200, 20);
    let before = h.state.workbook_snapshot();
    for (cmd, want) in [
        (
            format!("e ++enc=koi8-r {}", csv.display()),
            "不支援的編碼：koi8-r".to_string(),
        ),
        (
            format!("e ++enc=big5 {}", notes.display()),
            "編碼只適用於 CSV 檔".to_string(),
        ),
        (
            format!("e ++enc=big5 {}", missing_notes.display()),
            "編碼只適用於 CSV 檔".to_string(),
        ),
        ("e ++enc=big5".to_string(), usage.clone()),
        (format!("e ++foo=bar {}", csv.display()), usage.clone()),
        (
            format!("e ++enc=big5 ++enc=cp950 {}", csv.display()),
            usage.clone(),
        ),
    ] {
        assert!(!type_cmd(&mut h, &cmd));
        assert_eq!(h.state.status(), Some(want.as_str()), "command: {cmd}");
        assert_eq!(
            h.state.workbook_snapshot(),
            before,
            "usage error must not touch the document: {cmd}"
        );
        assert_eq!(
            h.state.save_target(),
            None,
            "usage error must not set a save target: {cmd}"
        );
    }
    cleanup_csv_fixture(&csv);
}

#[test]
fn colon_e_big5_notice_precedes_truncation_and_decodes_past_column_limit() {
    // #138：編碼通知排在截斷之前；第 16,385 欄（超過上限）仍以指定的
    // Big5 解碼驗證後丟棄——若沿用 UTF-8 驗證會開檔失敗。
    use crate::model::Value;
    let mut fields: Vec<String> = (0..MAX_COLS).map(|c| format!("c{c}")).collect();
    fields[0] = "起始".to_string();
    fields.push("末尾".to_string());
    let path = write_big5_csv("wide-big5.csv", &format!("{}\n", fields.join(",")));
    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(
        &mut h,
        &format!("e ++enc=big5 {}", path.display())
    ));
    let expected = format!(
        "已開啟 {}（big5；僅載入前 {} 欄）",
        path.display(),
        MAX_COLS,
    );
    assert_eq!(h.state.status(), Some(expected.as_str()));
    assert_eq!(h.state.value(0, 0), Value::Text("起始".to_string()));
    assert_eq!(
        h.state.value(0, MAX_COLS - 1),
        Value::Text(format!("c{}", MAX_COLS - 1))
    );
    assert_eq!(
        h.state.value(0, MAX_COLS),
        Value::Empty,
        "the 16,385th column must not enter the workbook"
    );
    cleanup_csv_fixture(&path);
}

#[test]
fn csv_utf8_still_validates_bytes_past_the_column_limit() {
    // #138 回歸、#141：明確 `utf-8` 關閉樣本偵測，逐欄嚴格解碼的路徑仍要
    // 驗證欄上限之後的位元組，不因超限而靜默跳過（Big5 位元組在此是非法
    // UTF-8）。Auto 的樣本位元組由 #141 的 UTF-8 安全閥與偵測先處理。
    let mut content = vec!["a".to_string(); MAX_COLS].join(",").into_bytes();
    content.push(b',');
    content.extend_from_slice(&big5_bytes("末尾"));
    content.push(b'\n');
    let path = write_csv_fixture("wide-invalid-utf8.csv", &content);
    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(
        &mut h,
        &format!("e ++enc=utf-8 {}", path.display())
    ));
    assert_eq!(
        h.state.status(),
        Some(format!("開啟失敗：{}：不是 UTF-8 文字", path.display()).as_str())
    );
    cleanup_csv_fixture(&path);
}

// ---- CSV 編碼：六種編碼（#139） ----

/// 以指定的 `encoding_rs` 編碼器由 UTF-8 原文產生 fixture 位元組（#139）：
/// 測試輸入在測試時生成，不提交二進位檔。
fn encoded_bytes(encoding: &'static encoding_rs::Encoding, text: &str) -> Vec<u8> {
    let (bytes, _, unmappable) = encoding.encode(text);
    assert!(
        !unmappable,
        "fixture text must be encodable in {}: {text}",
        encoding.name()
    );
    bytes.into_owned()
}

/// 寫一個指定編碼的 `.csv` fixture（原文轉碼後落檔）。
fn write_encoded_csv(name: &str, encoding: &'static encoding_rs::Encoding, text: &str) -> PathBuf {
    write_csv_fixture(name, encoded_bytes(encoding, text))
}

#[test]
fn colon_e_explicit_gbk_decodes_grid_and_reports_canonical_label() {
    // #139：`:e ++enc=gbk` 以 GBK 解碼簡中欄位；grid 顯示原文，狀態列說
    // canonical `gbk`。
    use crate::model::Value;
    let path = write_encoded_csv("gbk.csv", encoding_rs::GBK, "名称,城市\n张三,北京\n");
    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(
        &mut h,
        &format!("e ++enc=gbk {}", path.display())
    ));
    assert_eq!(h.state.value(0, 0), Value::Text("名称".to_string()));
    assert_eq!(h.state.value(1, 0), Value::Text("张三".to_string()));
    assert_eq!(h.state.value(1, 1), Value::Text("北京".to_string()));
    assert_eq!(
        h.state.status(),
        Some(format!("已開啟 {}（gbk）", path.display(),).as_str())
    );
    h.render();
    assert!(
        compact(&h.buffer_text()).contains("张三"),
        "grid must show decoded GBK text:\n{}",
        h.buffer_text()
    );
    cleanup_csv_fixture(&path);
}

#[test]
fn colon_e_explicit_gb18030_decodes_four_byte_sequence() {
    // #139：GB18030 fixture 含一個 4-byte 序列（U+20000；GBK 涵蓋不到）。
    // 4-byte 位元組是 GB18030 的固定序列（`95 32 82 36`），以位元組字面
    // 併入 fixture；測試只斷言 `++enc=gb18030` 解碼後的 grid 與狀態列，
    // 不斷言 `encoding_rs` 的映射。4-byte 序列也不能被當成欄位分隔。
    use crate::model::Value;
    let mut content = encoded_bytes(encoding_rs::GB18030, "扩展\n");
    content.extend_from_slice(b"\x95\x32\x82\x36");
    content.push(b'\n');

    let path = write_csv_fixture("gb18030.csv", &content);
    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(
        &mut h,
        &format!("e ++enc=gb18030 {}", path.display())
    ));
    assert_eq!(h.state.value(0, 0), Value::Text("扩展".to_string()));
    assert_eq!(
        h.state.cell_text(1, 0),
        "𠀀",
        "the grid must show the decoded 4-byte character"
    );
    assert_eq!(
        h.state.value(1, 1),
        Value::Empty,
        "the 4-byte sequence must not split into extra fields"
    );
    assert_eq!(
        h.state.status(),
        Some(format!("已開啟 {}（gb18030）", path.display(),).as_str())
    );
    cleanup_csv_fixture(&path);
}

#[test]
fn colon_e_explicit_shift_jis_decodes_grid_and_reports_canonical_label() {
    // #139：`:e ++enc=shift_jis` 以 Shift_JIS 解碼日文欄位；狀態列說
    // canonical `shift_jis`。
    use crate::model::Value;
    let path = write_encoded_csv(
        "shift_jis.csv",
        encoding_rs::SHIFT_JIS,
        "名前,都市\n太郎,東京\n",
    );
    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(
        &mut h,
        &format!("e ++enc=shift_jis {}", path.display())
    ));
    assert_eq!(h.state.value(0, 0), Value::Text("名前".to_string()));
    assert_eq!(h.state.value(1, 0), Value::Text("太郎".to_string()));
    assert_eq!(h.state.value(1, 1), Value::Text("東京".to_string()));
    assert_eq!(
        h.state.status(),
        Some(format!("已開啟 {}（shift_jis）", path.display(),).as_str())
    );
    h.render();
    assert!(
        compact(&h.buffer_text()).contains("太郎"),
        "grid must show decoded Shift_JIS text:\n{}",
        h.buffer_text()
    );
    cleanup_csv_fixture(&path);
}

#[test]
fn colon_e_explicit_euc_kr_decodes_grid_and_reports_canonical_label() {
    // #139：`:e ++enc=euc-kr` 以 EUC-KR 解碼韓文欄位；狀態列說 canonical
    // `euc-kr`。
    use crate::model::Value;
    let path = write_encoded_csv("euc-kr.csv", encoding_rs::EUC_KR, "이름,도시\n민수,서울\n");
    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(
        &mut h,
        &format!("e ++enc=euc-kr {}", path.display())
    ));
    assert_eq!(h.state.value(0, 0), Value::Text("이름".to_string()));
    assert_eq!(h.state.value(1, 0), Value::Text("민수".to_string()));
    assert_eq!(h.state.value(1, 1), Value::Text("서울".to_string()));
    assert_eq!(
        h.state.status(),
        Some(format!("已開啟 {}（euc-kr）", path.display(),).as_str())
    );
    h.render();
    assert!(
        compact(&h.buffer_text()).contains("민수"),
        "grid must show decoded EUC-KR text:\n{}",
        h.buffer_text()
    );
    cleanup_csv_fixture(&path);
}

#[test]
fn colon_e_explicit_windows_1252_decodes_grid_and_reports_canonical_label() {
    // #139：`:e ++enc=windows-1252` 解碼西歐腔調字；狀態列說 canonical
    // `windows-1252`。
    use crate::model::Value;
    let path = write_encoded_csv(
        "windows-1252.csv",
        encoding_rs::WINDOWS_1252,
        "prénom,ville\nrémy,zürich\n",
    );
    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(
        &mut h,
        &format!("e ++enc=windows-1252 {}", path.display())
    ));
    assert_eq!(h.state.value(0, 0), Value::Text("prénom".to_string()));
    assert_eq!(h.state.value(1, 0), Value::Text("rémy".to_string()));
    assert_eq!(h.state.value(1, 1), Value::Text("zürich".to_string()));
    assert_eq!(
        h.state.status(),
        Some(format!("已開啟 {}（windows-1252）", path.display(),).as_str())
    );
    h.render();
    assert!(
        compact(&h.buffer_text()).contains("rémy"),
        "grid must show decoded Windows-1252 text:\n{}",
        h.buffer_text()
    );
    cleanup_csv_fixture(&path);
}

#[test]
fn colon_e_latin1_alias_uses_the_windows_1252_mapping() {
    // #139：`latin1` 依 WHATWG 對應 windows-1252，不是真正的 ISO-8859-1：
    // 0x80 解成 `€`（U+20AC），不是 C1 控制字元。`€` 以位元組字面放進
    // fixture；測試只斷言 grid 與狀態列，不斷言 `encoding_rs` 的映射。
    use crate::model::Value;
    let mut content = b"symbole\n".to_vec();
    content.push(0x80);
    content.push(b'\n');
    let path = write_csv_fixture("latin1.csv", &content);
    let mut h = Harness::new(160, 20);
    assert!(!type_cmd(
        &mut h,
        &format!("e ++enc=latin1 {}", path.display())
    ));
    assert_eq!(h.state.value(1, 0), Value::Text("€".to_string()));
    assert_eq!(
        h.state.status(),
        Some(format!("已開啟 {}（windows-1252）", path.display(),).as_str())
    );
    h.render();
    assert!(
        compact(&h.buffer_text()).contains("€"),
        "grid must show the decoded euro sign:\n{}",
        h.buffer_text()
    );
    cleanup_csv_fixture(&path);
}

#[test]
fn colon_e_new_encoding_aliases_open_and_display_canonical_label() {
    // #139：別名都能開檔；狀態列一律顯示 canonical label，大小寫無關、
    // `-` 與 `_` 互通。
    use crate::model::Value;
    let cases: [(&str, &'static encoding_rs::Encoding, &str, &str, &str); 18] = [
        ("gb2312", encoding_rs::GBK, "名称\n张三\n", "张三", "gbk"),
        ("cp936", encoding_rs::GBK, "名称\n张三\n", "张三", "gbk"),
        ("CP936", encoding_rs::GBK, "名称\n张三\n", "张三", "gbk"),
        (
            "sjis",
            encoding_rs::SHIFT_JIS,
            "名前\n太郎\n",
            "太郎",
            "shift_jis",
        ),
        (
            "cp932",
            encoding_rs::SHIFT_JIS,
            "名前\n太郎\n",
            "太郎",
            "shift_jis",
        ),
        (
            "windows-31j",
            encoding_rs::SHIFT_JIS,
            "名前\n太郎\n",
            "太郎",
            "shift_jis",
        ),
        (
            "ms932",
            encoding_rs::SHIFT_JIS,
            "名前\n太郎\n",
            "太郎",
            "shift_jis",
        ),
        (
            "Windows-31J",
            encoding_rs::SHIFT_JIS,
            "名前\n太郎\n",
            "太郎",
            "shift_jis",
        ),
        (
            "shift-jis",
            encoding_rs::SHIFT_JIS,
            "名前\n太郎\n",
            "太郎",
            "shift_jis",
        ),
        (
            "cp949",
            encoding_rs::EUC_KR,
            "이름\n민수\n",
            "민수",
            "euc-kr",
        ),
        (
            "ksc5601",
            encoding_rs::EUC_KR,
            "이름\n민수\n",
            "민수",
            "euc-kr",
        ),
        (
            "KSC5601",
            encoding_rs::EUC_KR,
            "이름\n민수\n",
            "민수",
            "euc-kr",
        ),
        (
            "euc_kr",
            encoding_rs::EUC_KR,
            "이름\n민수\n",
            "민수",
            "euc-kr",
        ),
        (
            "cp1252",
            encoding_rs::WINDOWS_1252,
            "prénom\nrémy\n",
            "rémy",
            "windows-1252",
        ),
        (
            "latin1",
            encoding_rs::WINDOWS_1252,
            "prénom\nrémy\n",
            "rémy",
            "windows-1252",
        ),
        (
            "iso-8859-1",
            encoding_rs::WINDOWS_1252,
            "prénom\nrémy\n",
            "rémy",
            "windows-1252",
        ),
        (
            "ISO-8859-1",
            encoding_rs::WINDOWS_1252,
            "prénom\nrémy\n",
            "rémy",
            "windows-1252",
        ),
        (
            "windows_1252",
            encoding_rs::WINDOWS_1252,
            "prénom\nrémy\n",
            "rémy",
            "windows-1252",
        ),
    ];
    for (alias, encoder, text, first_field, label) in cases {
        let path = write_encoded_csv(&format!("{alias}.csv"), encoder, text);
        let mut h = Harness::new(160, 20);
        assert!(
            !type_cmd(&mut h, &format!("e ++enc={alias} {}", path.display())),
            "alias `{alias}` must open"
        );
        assert_eq!(
            h.state.value(1, 0),
            Value::Text(first_field.to_string()),
            "alias `{alias}` must decode with the target encoding"
        );
        let expected = format!("已開啟 {}（{label}）", path.display(),);
        assert_eq!(h.state.status(), Some(expected.as_str()), "alias: {alias}");
        cleanup_csv_fixture(&path);
    }
}

// ---- CSV 編碼：UTF-8 失敗後的自動偵測（#141） ----

/// 1 MiB 樣本上限，與 `csv::SAMPLE_LIMIT` 同步：測試要跨越 production 的
/// 取樣邊界建 fixture，但不為此提高 production 的可見度。
const SAMPLE_LIMIT: usize = 1024 * 1024;

/// Big5 自動偵測 fixture 的原文（表格／欄名／地址樣本）。
const BIG5_AUTO_TEXT: &str = "姓名,電話,地址,金額,日期,備註\n\
陳怡君,02-2345-6789,台北市中山區南京東路三段100號,12500,2024-01-02,已付款\n\
林志明,04-2233-4455,台中市西屯區台灣大道二段99號,8800,2024-01-03,待確認\n";

#[test]
fn auto_detects_big5_and_reports_the_auto_label() {
    // #141：不指定編碼開 Big5 CSV；UTF-8 解不開後偵測到 big5，grid 是正確
    // 中文，狀態列揭露 `自動偵測 big5`。
    use crate::model::Value;
    let path = write_encoded_csv("big5-auto.csv", encoding_rs::BIG5, BIG5_AUTO_TEXT);
    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));
    assert_eq!(h.state.value(0, 0), Value::Text("姓名".to_string()));
    assert_eq!(
        h.state.value(1, 0),
        Value::Text("陳怡君".to_string()),
        "the grid must show decoded Big5 text, not mojibake"
    );
    assert_eq!(
        h.state.value(1, 2),
        Value::Text("台北市中山區南京東路三段100號".to_string())
    );
    let expected = format!("已開啟 {}（自動偵測 big5）", path.display(),);
    assert_eq!(h.state.status(), Some(expected.as_str()));
    h.render();
    assert!(
        compact(&h.buffer_text()).contains("陳怡君"),
        "grid must show detected Big5 CJK:\n{}",
        h.buffer_text()
    );
    cleanup_csv_fixture(&path);
}

/// GBK 自動偵測 fixture 的原文（表格／欄名／地址樣本）。
const GBK_AUTO_TEXT: &str = "姓名,电话,地址,金额,日期,备注\n\
张伟,010-1234-5678,北京市朝阳区建国路88号,12500,2024-01-02,已付款\n\
王芳,021-8765-4321,上海市浦东新区世纪大道100号,8800,2024-01-03,待确认\n";

/// Shift_JIS 自動偵測 fixture 的原文（表格／欄名／地址樣本）。
const SJIS_AUTO_TEXT: &str = "氏名,電話番号,住所,金額,日付,備考\n\
山田太郎,03-1234-5678,東京都千代田区丸の内1-1,12500,2024-01-02,支払済み\n\
佐藤花子,06-2345-6789,大阪府大阪市北区梅田2-2,8800,2024-01-03,確認中\n";

/// EUC-KR（CP949）自動偵測 fixture 的原文（表格／欄名／地址樣本）。
const EUCKR_AUTO_TEXT: &str = "이름,전화번호,주소,금액,날짜,비고\n\
김민준,02-1234-5678,서울특별시 강남구 테헤란로 123,12500,2024-01-02,결제 완료\n\
이서연,031-234-5678,경기도 성남시 분당구 판교역로 45,8800,2024-01-03,확인 중\n";

/// Windows-1252 法文 fixture 的原文（表格／欄名／地址樣本）。
const CP1252_AUTO_TEXT: &str = "Nom,Prénom,Téléphone,Adresse,Montant,Date,Remarque\n\
Dupont,Élodie,01 23 45 67 89,12 rue de l'Église,12500,2024-01-02,Réglé\n\
Lefèvre,François,02 34 56 78 90,45 avenue de la République,8800,2024-01-03,À confirmer\n";

#[test]
fn auto_detects_gbk_shift_jis_euc_kr_and_windows_1252() {
    // #141：四種非 UTF-8 的 CSV 不指定編碼也能開；grid 文字正確，狀態列揭露
    // canonical 的 `自動偵測 <label>`。
    use crate::model::Value;
    struct Case {
        name: &'static str,
        encoder: &'static encoding_rs::Encoding,
        text: &'static str,
        label: &'static str,
        first: &'static str,
        first_col: usize,
        address: &'static str,
        address_col: usize,
    }
    let cases = [
        Case {
            name: "gbk-auto.csv",
            encoder: encoding_rs::GBK,
            text: GBK_AUTO_TEXT,
            label: "gbk",
            first: "张伟",
            first_col: 0,
            address: "北京市朝阳区建国路88号",
            address_col: 2,
        },
        Case {
            name: "sjis-auto.csv",
            encoder: encoding_rs::SHIFT_JIS,
            text: SJIS_AUTO_TEXT,
            label: "shift_jis",
            first: "山田太郎",
            first_col: 0,
            address: "東京都千代田区丸の内1-1",
            address_col: 2,
        },
        Case {
            name: "euckr-auto.csv",
            encoder: encoding_rs::EUC_KR,
            text: EUCKR_AUTO_TEXT,
            label: "euc-kr",
            first: "김민준",
            first_col: 0,
            address: "서울특별시 강남구 테헤란로 123",
            address_col: 2,
        },
        Case {
            name: "cp1252-auto.csv",
            encoder: encoding_rs::WINDOWS_1252,
            text: CP1252_AUTO_TEXT,
            label: "windows-1252",
            first: "Élodie",
            first_col: 1,
            address: "12 rue de l'Église",
            address_col: 3,
        },
    ];
    for case in cases {
        let path = write_encoded_csv(case.name, case.encoder, case.text);
        let mut h = Harness::new(240, 20);
        assert!(
            !type_cmd(&mut h, &format!("e {}", path.display())),
            "{} must open without --encoding",
            case.name
        );
        assert_eq!(
            h.state.value(1, case.first_col),
            Value::Text(case.first.to_string()),
            "{} grid must show decoded text",
            case.name
        );
        assert_eq!(
            h.state.value(1, case.address_col),
            Value::Text(case.address.to_string()),
            "{} grid must keep the whole field",
            case.name
        );
        let expected = format!("已開啟 {}（自動偵測 {}）", path.display(), case.label,);
        assert_eq!(h.state.status(), Some(expected.as_str()), "{}", case.name);
        cleanup_csv_fixture(&path);
    }
}

#[test]
fn explicit_encoding_reopens_every_auto_fixture_with_its_canonical_label() {
    // #141 AC6：自動偵測的同一批 fixture（Big5／GBK／Shift_JIS／EUC-KR／
    // Windows-1252）都能用 `++enc=<canonical>` 明確覆寫；grid 文字正確、
    // 狀態列是 canonical label、沒有「自動偵測」。
    use crate::model::Value;
    struct Case {
        name: &'static str,
        encoder: &'static encoding_rs::Encoding,
        text: &'static str,
        label: &'static str,
        first: &'static str,
        first_col: usize,
        address: &'static str,
        address_col: usize,
    }
    let cases = [
        Case {
            name: "big5-explicit.csv",
            encoder: encoding_rs::BIG5,
            text: BIG5_AUTO_TEXT,
            label: "big5",
            first: "陳怡君",
            first_col: 0,
            address: "台北市中山區南京東路三段100號",
            address_col: 2,
        },
        Case {
            name: "gbk-explicit.csv",
            encoder: encoding_rs::GBK,
            text: GBK_AUTO_TEXT,
            label: "gbk",
            first: "张伟",
            first_col: 0,
            address: "北京市朝阳区建国路88号",
            address_col: 2,
        },
        Case {
            name: "sjis-explicit.csv",
            encoder: encoding_rs::SHIFT_JIS,
            text: SJIS_AUTO_TEXT,
            label: "shift_jis",
            first: "山田太郎",
            first_col: 0,
            address: "東京都千代田区丸の内1-1",
            address_col: 2,
        },
        Case {
            name: "euckr-explicit.csv",
            encoder: encoding_rs::EUC_KR,
            text: EUCKR_AUTO_TEXT,
            label: "euc-kr",
            first: "김민준",
            first_col: 0,
            address: "서울특별시 강남구 테헤란로 123",
            address_col: 2,
        },
        Case {
            name: "cp1252-explicit.csv",
            encoder: encoding_rs::WINDOWS_1252,
            text: CP1252_AUTO_TEXT,
            label: "windows-1252",
            first: "Élodie",
            first_col: 1,
            address: "12 rue de l'Église",
            address_col: 3,
        },
    ];
    for case in cases {
        let path = write_encoded_csv(case.name, case.encoder, case.text);
        let mut h = Harness::new(240, 20);
        assert!(
            !type_cmd(
                &mut h,
                &format!("e ++enc={} {}", case.label, path.display())
            ),
            "{} must open with ++enc={}",
            case.name,
            case.label
        );
        assert_eq!(
            h.state.value(1, case.first_col),
            Value::Text(case.first.to_string()),
            "{} grid must show decoded text",
            case.name
        );
        assert_eq!(
            h.state.value(1, case.address_col),
            Value::Text(case.address.to_string()),
            "{} grid must keep the whole field",
            case.name
        );
        let expected = format!("已開啟 {}（{}）", path.display(), case.label,);
        assert_eq!(h.state.status(), Some(expected.as_str()), "{}", case.name);
        assert!(
            !h.state.status().unwrap_or_default().contains("自動偵測"),
            "{} must not be reported as detected",
            case.name
        );
        cleanup_csv_fixture(&path);
    }
}

#[test]
fn auto_detects_french_cp1252_and_never_a_cjk_encoding() {
    // #141：法文 cp1252 檔在偵測中必須是 windows-1252，不能被讀成任一 CJK
    // 編碼（那些候選在嚴格解碼就 malformed，或低於合理性下限）。
    use crate::model::Value;
    let path = write_encoded_csv(
        "french-auto.csv",
        encoding_rs::WINDOWS_1252,
        CP1252_AUTO_TEXT,
    );
    let mut h = Harness::new(240, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));
    assert_eq!(
        h.state.value(1, 1),
        Value::Text("Élodie".to_string()),
        "French accents must decode"
    );
    assert_eq!(
        h.state.value(2, 3),
        Value::Text("45 avenue de la République".to_string())
    );
    let status = h.state.status().unwrap_or_default().to_string();
    let expected = format!("已開啟 {}（自動偵測 windows-1252）", path.display(),);
    assert_eq!(status, expected);
    for cjk in ["big5", "gbk", "gb18030", "shift_jis", "euc-kr"] {
        assert!(
            !status.contains(cjk),
            "French cp1252 must not be detected as {cjk}: {status}"
        );
    }
    h.render();
    assert!(
        compact(&h.buffer_text()).contains("Élodie"),
        "grid must show decoded French text:\n{}",
        h.buffer_text()
    );
    cleanup_csv_fixture(&path);
}

#[test]
fn auto_utf8_and_ascii_open_without_detection_notice() {
    // #141：合法 UTF-8（含純 ASCII）根本不進偵測；既有 UTF-8 CSV 的開啟
    // 訊息逐字不變，沒有 `自動偵測` 通知。
    use crate::model::Value;
    let ascii = write_csv_fixture(
        "ascii-auto.csv",
        "Name,Amount,Date,Note\nAlice,12500,2024-01-02,Paid\nBob,8800,2024-01-03,Pending\n",
    );
    let utf8 = write_csv_fixture("utf8-auto.csv", "姓名,金額\n王小明,12500\n");
    let mut h = Harness::new(200, 20);
    for path in [&ascii, &utf8] {
        assert!(!type_cmd(&mut h, &format!("e {}", path.display())));
        assert_eq!(
            h.state.status(),
            Some(open_status(path).as_str()),
            "UTF-8/ASCII must keep the existing opened message"
        );
        assert!(!h.state.status().unwrap_or_default().contains("自動偵測"));
    }
    assert_eq!(h.state.value(1, 0), Value::Text("王小明".to_string()));
    cleanup_csv_fixture(&ascii);
    cleanup_csv_fixture(&utf8);
}

#[test]
fn auto_reports_utf8_error_for_one_or_two_bad_bytes_without_detecting() {
    // #141：樣本只有 1–2 個 UTF-8 錯誤序列時是壞掉的 UTF-8，不猜成其他
    // 編碼；維持 `不是 UTF-8 文字`、目前文件不變。
    let text = "姓名,金額,備註\n王小明,12500,已付款\n";
    for (count, name) in [(1usize, "utf8-one-bad.csv"), (2, "utf8-two-bad.csv")] {
        let mut bytes = text.as_bytes().to_vec();
        let mut replaced = 0;
        for byte in &mut bytes {
            if *byte == b',' && replaced < count {
                *byte = 0xFF;
                replaced += 1;
            }
        }
        assert_eq!(replaced, count, "setup must corrupt {count} bytes");
        let path = write_csv_fixture(name, &bytes);
        let mut h = Harness::new(160, 20);
        assert!(!type_cmd(&mut h, &format!("e {}", path.display())));
        let status = h.state.status().unwrap_or_default().to_string();
        assert_eq!(
            status,
            format!("開啟失敗：{}：不是 UTF-8 文字", path.display()),
            "{count} bad UTF-8 byte(s) must not be guessed"
        );
        assert!(!status.contains("自動偵測"));
        assert_eq!(h.state.save_target(), None, "a failed open must not open");
        cleanup_csv_fixture(&path);
    }
}

#[test]
fn auto_reports_unidentified_encoding_and_keeps_document() {
    // #141：希臘／泰文 legacy bytes 讓六個候選全部淘汰（不是純 random
    // binary，可讀、可重現）；狀態列只說 `無法辨識編碼（請用 --encoding
    // 指定）`，目前文件、存檔目標與未存檔狀態都不變。
    let greek = write_encoded_csv(
        "greek.csv",
        encoding_rs::ISO_8859_7,
        "Πελάτης,Πόλη,Ποσό,Ημερομηνία,Σχόλιο\n\
Γιώργος Παπαδόπουλος,Αθήνα,12500,2024-01-02,Πληρωμένο\n",
    );
    let thai = write_encoded_csv(
        "thai.csv",
        encoding_rs::WINDOWS_874,
        "ชื่อ,เมือง,จำนวน,วันที่,หมายเหตุ\n\
สมชาย,กรุงเทพ,12500,2024-01-02,ชำระแล้ว\n",
    );
    let target = tmp_path("before-unidentified.xlsx");
    let mut h = Harness::new(200, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "keep");
    h.press(KeyCode::Esc);
    h.stage_save_target(target.clone());
    let before = h.state.workbook_snapshot();
    assert!(h.state.is_dirty(), "setup must leave unsaved changes");

    for path in [&greek, &thai] {
        assert!(!type_cmd(&mut h, &format!("e! {}", path.display())));
        let status = h.state.status().unwrap_or_default().to_string();
        assert_eq!(
            status,
            format!(
                "開啟失敗：{}：無法辨識編碼（請用 --encoding 指定）",
                path.display()
            )
        );
        assert!(
            !status.contains("byte"),
            "details stay in the log: {status}"
        );
        assert_eq!(
            h.state.workbook_snapshot(),
            before,
            "an unidentified open must keep the current document"
        );
        assert_eq!(
            h.state.save_target(),
            Some(target.as_path()),
            "an unidentified open must keep the save target"
        );
        assert!(h.state.is_dirty(), "unsaved state must survive");
    }
    cleanup_csv_fixture(&greek);
    cleanup_csv_fixture(&thai);
}

#[test]
fn explicit_encoding_overrides_detection_and_explicit_utf8_stays_strict() {
    // #141：偵測只是預設；`:e ++enc=` 是覆寫，狀態列顯示 canonical 標籤、
    // 沒有「自動偵測」。明確 `utf-8` 關閉偵測、嚴格解碼，不回退。
    use crate::model::Value;
    let path = write_encoded_csv("override.csv", encoding_rs::BIG5, BIG5_AUTO_TEXT);
    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));
    assert!(
        h.state
            .status()
            .unwrap_or_default()
            .contains("自動偵測 big5"),
        "setup must detect big5"
    );

    // GBK decoder 解得開 Big5 bytes（含 PUA）：真正的「覆寫偵測結果」。
    assert!(!type_cmd(
        &mut h,
        &format!("e ++enc=gbk {}", path.display())
    ));
    assert_eq!(
        h.state.status(),
        Some(format!("已開啟 {}（gbk）", path.display(),).as_str())
    );
    assert!(
        !h.state.status().unwrap_or_default().contains("自動偵測"),
        "explicit encoding must not be reported as detected"
    );

    // `cp950` 是別名：狀態列顯示 canonical `big5`，grid 正確。
    assert!(!type_cmd(
        &mut h,
        &format!("e ++enc=cp950 {}", path.display())
    ));
    assert_eq!(
        h.state.status(),
        Some(format!("已開啟 {}（big5）", path.display(),).as_str())
    );
    assert_eq!(h.state.value(1, 0), Value::Text("陳怡君".to_string()));

    // 明確 utf-8：嚴格解碼、不偵測、不回退；失敗不動目前文件。
    assert!(!type_cmd(
        &mut h,
        &format!("e! ++enc=utf-8 {}", path.display())
    ));
    assert_eq!(
        h.state.status(),
        Some(format!("開啟失敗：{}：不是 UTF-8 文字", path.display()).as_str())
    );
    assert_eq!(h.state.save_target(), Some(path.as_path()));
    assert_eq!(h.state.value(1, 0), Value::Text("陳怡君".to_string()));
    cleanup_csv_fixture(&path);
}

#[test]
fn auto_detects_gb18030_four_byte_text_as_gbk_and_keeps_text() {
    // #141：GB18030 的 4-byte 檔在 Auto 下顯示 `自動偵測 gbk`——GBK decoder
    // 與 GB18030 相同、永遠同分，tie-break 讓 gbk 贏（ADR-0032 的固定順序）。
    // fixture 主體由 GBK encoder 產生，4-byte 序列（U+20BB7＝`95 34 B2 35`）
    // 以位元組字面併入；測試只斷言 grid 文字與狀態列，不斷言 encoder 映射。
    // 文字仍正確；`++enc=gb18030` 才是 gb18030 標籤（#139 已釘住）。
    use crate::model::Value;
    let mut bytes = encoded_bytes(encoding_rs::GBK, "姓名,备注\n张伟,资料");
    bytes.extend_from_slice(b"\x95\x34\xB2\x35");
    bytes.push(b'\n');
    let path = write_csv_fixture("gb18030-auto.csv", &bytes);
    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));
    assert_eq!(
        h.state.value(1, 1),
        Value::Text("资料𠮷".to_string()),
        "the 4-byte character must decode correctly"
    );
    let status = h.state.status().unwrap_or_default().to_string();
    assert_eq!(
        status,
        format!("已開啟 {}（自動偵測 gbk）", path.display(),)
    );
    assert!(
        !status.contains("自動偵測 gb18030"),
        "tie-break keeps the gbk label: {status}"
    );
    cleanup_csv_fixture(&path);
}

#[test]
fn auto_detection_tolerates_a_sample_cut_inside_a_big5_character() {
    // #141：1 MiB 樣本上限可能切在多 byte 字元中間；樣本只是檔案的
    // prefix，切口不是檔案的錯誤，偵測要容許尾端 1–3 bytes 的不完整序列，
    // 正常大檔不能變「無法辨識」。
    use crate::model::Value;
    let body = encoded_bytes(
        encoding_rs::BIG5,
        &"姓名,備註\n".repeat(SAMPLE_LIMIT / 10 + 64),
    );
    let mut fixture = None;
    for pad in 0..=64 {
        let mut bytes = vec![b'a'; pad];
        bytes.push(b',');
        bytes.extend_from_slice(&body);
        if bytes.len() <= SAMPLE_LIMIT {
            continue;
        }
        // 前置條件的獨立證據：未修剪的樣本尾端真的切在字元中間。
        if encoding_rs::BIG5
            .decode_without_bom_handling_and_without_replacement(&bytes[..SAMPLE_LIMIT])
            .is_none()
        {
            fixture = Some(bytes);
            break;
        }
    }
    let bytes = fixture.expect("some padding must cut the 1 MiB sample inside a Big5 character");
    assert!(bytes.len() > SAMPLE_LIMIT);
    let path = write_csv_fixture("big5-cut.csv", &bytes);
    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));
    assert_eq!(
        h.state.status(),
        Some(format!("已開啟 {}（自動偵測 big5）", path.display(),).as_str())
    );
    assert_eq!(
        h.state.value(0, 1),
        Value::Text("姓名".to_string()),
        "the character after the cut must still decode"
    );
    assert_eq!(h.state.value(1, 0), Value::Text("姓名".to_string()));
    cleanup_csv_fixture(&path);
}

#[test]
fn eof_truncated_multibyte_tail_is_not_treated_as_a_sample_cut() {
    // #141／ADR-0032：尾端 trim 只保護 >1 MiB 的取樣切口。檔案小於上限、
    // 在 EOF 真的殘缺時必須嚴格解碼：Big5 主體後接半個字元（0xE5 是 Big5
    // lead byte，也是未完成的 UTF-8 3-byte 序列）→ 六個候選都無法嚴格解開，
    // 狀態列是「無法辨識編碼」，不是「已開啟（自動偵測 X）」。
    let mut bytes = encoded_bytes(encoding_rs::BIG5, BIG5_AUTO_TEXT);
    bytes.extend_from_slice(b"\n\xE5");
    assert!(
        bytes.len() < SAMPLE_LIMIT,
        "fixture must stay under the sample limit"
    );
    let path = write_csv_fixture("big5-eof-cut.csv", &bytes);
    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));
    let status = h.state.status().unwrap_or_default().to_string();
    assert_eq!(
        status,
        format!(
            "開啟失敗：{}：無法辨識編碼（請用 --encoding 指定）",
            path.display()
        ),
        "a real EOF truncation must not be trimmed for detection"
    );
    assert!(
        !status.contains("已開啟") && !status.contains("自動偵測"),
        "a truncated tail must not open as a clean detection: {status}"
    );
    assert_eq!(
        h.state.save_target(),
        None,
        "a truncated tail must not open the file"
    );
    cleanup_csv_fixture(&path);
}

#[test]
fn detected_encoding_errors_after_the_sample_name_the_selected_encoding() {
    // #141：偵測只看開頭 1 MiB；樣本之後才出現的非法位元組以「選定的編碼」
    // 收場（不是 UTF-8、也不是無法辨識），byte 細節不上狀態列。
    let body = encoded_bytes(
        encoding_rs::BIG5,
        &"姓名,備註\n".repeat(SAMPLE_LIMIT / 10 + 64),
    );
    let mut bytes = body;
    bytes.extend_from_slice(b"bad,\xFF\n");
    assert!(bytes.len() > SAMPLE_LIMIT);
    let path = write_csv_fixture("big5-late-bad.csv", &bytes);
    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));
    let status = h.state.status().unwrap_or_default().to_string();
    assert_eq!(
        status,
        format!("開啟失敗：{}：不是 big5 文字", path.display())
    );
    assert!(
        !status.contains("byte"),
        "details stay in the log: {status}"
    );
    assert_eq!(h.state.save_target(), None, "a failed open must not open");
    cleanup_csv_fixture(&path);
}

// ---- CSV 檔首防呆（#142） ----

/// UTF-16LE 的 ASCII 內容：每個 ASCII byte 後跟一個 NUL，恰好是合法 UTF-8；
/// 沒有 BOM 時只能靠 NUL 防呆擋下（#142）。
fn utf16le_ascii_bytes(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

#[test]
fn colon_e_reports_utf16_bom_and_keeps_document() {
    // #142：UTF-16 BOM 一律「不支援 UTF-16」，不嘗試解碼；目前文件、存檔
    // 目標與未存檔狀態都不變。
    let le = write_csv_fixture("utf16le.csv", b"\xFF\xFEh\x00i\x00\n\x00");
    let be = write_csv_fixture("utf16be.csv", b"\xFE\xFF\x00h\x00i\x00\n");
    let target = tmp_path("before-utf16.xlsx");
    let mut h = Harness::new(160, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "keep");
    h.press(KeyCode::Esc);
    h.stage_save_target(target.clone());
    let before = h.state.workbook_snapshot();
    assert!(h.state.is_dirty(), "setup must leave unsaved changes");

    for path in [&le, &be] {
        assert!(!type_cmd(&mut h, &format!("e! {}", path.display())));
        assert_eq!(
            h.state.status(),
            Some(
                format!(
                    "開啟失敗：{}：不支援 UTF-16（請另存 UTF-8 CSV）",
                    path.display()
                )
                .as_str()
            )
        );
        assert_eq!(
            h.state.workbook_snapshot(),
            before,
            "a UTF-16 BOM open failure must keep the current document"
        );
        assert_eq!(
            h.state.save_target(),
            Some(target.as_path()),
            "a UTF-16 BOM open failure must keep the save target"
        );
        assert!(
            h.state.is_dirty(),
            "a UTF-16 BOM open failure must keep the unsaved state"
        );
    }
    cleanup_csv_fixture(&le);
    cleanup_csv_fixture(&be);
}

#[test]
fn colon_e_rejects_nul_bytes_as_not_csv() {
    // #142：樣本含 NUL 一律「內容不是 CSV」。沒有 BOM 的 UTF-16LE ASCII 恰好
    // 是合法 UTF-8，只能靠這道防呆擋下；樣本掃描不看列邊界，所以第一個
    // 換行之後的 NUL 也要抓到。
    let no_bom = write_csv_fixture("utf16le-ascii.csv", utf16le_ascii_bytes("hello\n"));
    let in_first_row = write_csv_fixture("nul-in-row.csv", b"a\x00,b\nc,d\n");
    let after_newline = write_csv_fixture("nul-after-newline.csv", b"a,b\nc,\x00\n");
    let mut h = Harness::new(160, 20);
    for path in [&no_bom, &in_first_row, &after_newline] {
        assert!(!type_cmd(&mut h, &format!("e! {}", path.display())));
        assert_eq!(
            h.state.status(),
            Some(
                format!(
                    "開啟失敗：{}：內容不是 CSV（含 NUL 位元組）",
                    path.display()
                )
                .as_str()
            )
        );
        assert_eq!(
            h.state.save_target(),
            None,
            "a NUL failure must not open the file"
        );
    }
    cleanup_csv_fixture(&no_bom);
    cleanup_csv_fixture(&in_first_row);
    cleanup_csv_fixture(&after_newline);
}

#[test]
fn utf8_bom_wins_over_explicit_encoding_and_adds_no_notice() {
    // #142：UTF-8 BOM 是檔案宣告，優先於 `++enc=big5`：內容仍以 UTF-8 解碼，
    // 狀態列不加編碼通知（結果正確，BOM 是檔案的宣告）。
    use crate::model::Value;
    let path = write_csv_fixture(
        "bom-explicit-big5.csv",
        "\u{FEFF}姓名,城市\n小明,台北\n".as_bytes(),
    );
    let mut h = Harness::new(160, 20);
    assert!(!type_cmd(
        &mut h,
        &format!("e ++enc=big5 {}", path.display())
    ));
    assert_eq!(h.state.value(0, 0), Value::Text("姓名".to_string()));
    assert_eq!(h.state.value(1, 0), Value::Text("小明".to_string()));
    assert_eq!(h.state.value(1, 1), Value::Text("台北".to_string()));
    assert_eq!(
        h.state.status(),
        Some(open_status(&path).as_str()),
        "a UTF-8 BOM open must not add an encoding notice"
    );
    h.render();
    let text = h.buffer_text();
    assert!(
        compact(&text).contains("台北"),
        "grid must show UTF-8 text decoded despite ++enc=big5:\n{text}"
    );
    cleanup_csv_fixture(&path);
}

#[test]
fn utf8_bom_still_requires_utf8_content_even_when_big5_is_requested() {
    // #142：BOM 宣告 UTF-8；內容其實是 Big5 位元組時不落回指定編碼，而是
    // 「不是 UTF-8 文字」。
    let mut content = Vec::from("\u{FEFF}".as_bytes());
    content.extend_from_slice(&big5_bytes("姓名,城市\n小明,台北\n"));
    let path = write_csv_fixture("bom-bad-utf8.csv", &content);
    let mut h = Harness::new(160, 20);
    assert!(!type_cmd(
        &mut h,
        &format!("e! ++enc=big5 {}", path.display())
    ));
    assert_eq!(
        h.state.status(),
        Some(format!("開啟失敗：{}：不是 UTF-8 文字", path.display()).as_str())
    );
    assert_eq!(
        h.state.save_target(),
        None,
        "a failed BOM-declared UTF-8 open must not open the file"
    );
    cleanup_csv_fixture(&path);
}

#[test]
fn nul_guard_precedes_an_explicit_encoding_decode_error() {
    // #142：NUL 先於解碼錯誤——即使指定 big5，樣本含 NUL 就是「內容不是
    // CSV」，不是「不是 big5 文字」。
    let mut content = big5_bytes("ok,");
    content.push(0);
    content.push(0xFF);
    content.push(b'\n');
    let path = write_csv_fixture("nul-big5.csv", &content);
    let mut h = Harness::new(160, 20);
    assert!(!type_cmd(
        &mut h,
        &format!("e! ++enc=big5 {}", path.display())
    ));
    let status = h.state.status().unwrap_or_default().to_string();
    assert_eq!(
        status,
        format!(
            "開啟失敗：{}：內容不是 CSV（含 NUL 位元組）",
            path.display()
        )
    );
    assert!(
        !status.contains("byte"),
        "NUL detail must stay out of the status bar: {status}"
    );
    cleanup_csv_fixture(&path);
}

// ---- CSV 編碼：收尾核對（#143） ----

#[test]
fn big5_decoded_fields_keep_number_and_date_classification() {
    // #137 story 31（#121 分類）：編碼只換掉「位元組→文字」這一步；Big5
    // 解碼後的欄位照常分類——`42` 是數字、`2024-01-02` 是日期。
    use crate::model::Value;
    let path = write_big5_csv(
        "classified-big5.csv",
        "品名,數量,日期\n蘋果,42,2024-01-02\n",
    );
    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(
        &mut h,
        &format!("e ++enc=big5 {}", path.display())
    ));
    assert_eq!(h.state.value(1, 0), Value::Text("蘋果".to_string()));
    assert_eq!(
        h.state.value(1, 1),
        Value::Number(42.0),
        "a Big5 field must still classify as a number"
    );
    assert_eq!(h.state.cell_text(1, 1), "42");
    assert_eq!(
        h.state.value(1, 2),
        Value::Date("2024-01-02".to_string()),
        "a Big5 field must still classify as a date"
    );
    h.render();
    let text = h.buffer_text();
    assert!(
        compact(&text).contains("蘋果"),
        "grid must show the decoded Big5 text:\n{text}"
    );
    cleanup_csv_fixture(&path);
}

#[test]
fn big5_fields_keep_rfc4180_commas_and_escaped_quotes() {
    // #137 story 32：#121 的方言規則與編碼無關；Big5 欄位內的逗號、`""`
    // 照 RFC 4180 處理，不因多位元組字元而變欄位邊界。
    use crate::model::Value;
    let path = write_big5_csv("rfc4180-big5.csv", "\"甲,乙\",\"丙\"\"丁\"\n\"戊,己\",辛\n");
    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(
        &mut h,
        &format!("e ++enc=big5 {}", path.display())
    ));
    assert_eq!(h.state.value(0, 0), Value::Text("甲,乙".to_string()));
    assert_eq!(
        h.state.value(0, 1),
        Value::Text("丙\"丁".to_string()),
        "`\"\"` inside a Big5 field must decode to one quote"
    );
    assert_eq!(
        h.state.value(0, 2),
        Value::Empty,
        "a quoted comma must not split the field"
    );
    assert_eq!(h.state.value(1, 0), Value::Text("戊,己".to_string()));
    assert_eq!(h.state.value(1, 1), Value::Text("辛".to_string()));
    assert_eq!(
        h.state.value(1, 2),
        Value::Empty,
        "two fields stay two columns"
    );
    h.render();
    let text = compact(&h.buffer_text());
    assert!(
        text.contains("甲,乙"),
        "grid must show the quoted comma, not split it:\n{text}"
    );
    assert!(
        text.contains("丙\"丁"),
        "grid must show the escaped quote:\n{text}"
    );
    cleanup_csv_fixture(&path);
}

#[test]
fn big5_workbook_saves_as_xlsx_independently_of_the_source_encoding() {
    // #137 story 26：編碼只影響讀取；`:w out.xlsx` 之後重新載入的值與
    // 解碼結果一致，且同一份內容從 Big5 或 UTF-8 讀進來存出的活頁簿相同
    // （不比較 xlsx 內部位元組）。
    use crate::model::Value;
    let text = "姓名,金額,日期\n小明,12500,2024-01-02\n";
    let big5 = write_big5_csv("save.csv", text);
    let utf8 = write_csv_fixture("save.csv", text);
    let big5_out = big5.parent().expect("fixture dir").join("out.xlsx");
    let utf8_out = utf8.parent().expect("fixture dir").join("out.xlsx");
    let mut h = Harness::new(200, 20);

    assert!(!type_cmd(
        &mut h,
        &format!("e ++enc=big5 {}", big5.display())
    ));
    assert!(!type_cmd(&mut h, &format!("w {}", big5_out.display())));
    assert_eq!(
        h.state.status(),
        Some(format!("已存檔 {}", big5_out.display()).as_str())
    );
    let saved = crate::io::load_workbook(&big5_out).expect("saved xlsx must reload");
    let ws = &saved.sheets[0];
    assert_eq!(ws.get(0, 0).value, Value::Text("姓名".to_string()));
    assert_eq!(ws.get(1, 0).value, Value::Text("小明".to_string()));
    assert_eq!(ws.get(1, 1).value, Value::Number(12500.0));
    assert_eq!(ws.get(1, 2).value, Value::Date("2024-01-02".to_string()));

    assert!(!type_cmd(&mut h, &format!("e {}", utf8.display())));
    assert!(!type_cmd(&mut h, &format!("w {}", utf8_out.display())));
    let saved_utf8 = crate::io::load_workbook(&utf8_out).expect("saved xlsx must reload");
    assert_eq!(
        saved, saved_utf8,
        "the saved workbook must not depend on the source encoding"
    );
    cleanup_csv_fixture(&big5);
    cleanup_csv_fixture(&utf8);
}

#[test]
fn csv_sheet_name_comes_from_the_filename_not_the_encoding() {
    // #137 story 35：工作表名＝檔名去副檔名；同一個 basename 的 Big5 與
    // UTF-8 檔都得到同一個表名，解碼用的編碼不參與命名。
    use crate::model::Value;
    let text = "姓名,城市\n小明,台北\n";
    let big5 = write_big5_csv("報表.csv", text);
    let utf8 = write_csv_fixture("報表.csv", text);
    let mut h = Harness::new(160, 20);

    assert!(!type_cmd(
        &mut h,
        &format!("e ++enc=big5 {}", big5.display())
    ));
    assert_eq!(h.state.sheet_name(0), Some("報表"));
    assert_eq!(h.state.value(1, 1), Value::Text("台北".to_string()));

    assert!(!type_cmd(&mut h, &format!("e {}", utf8.display())));
    assert_eq!(
        h.state.sheet_name(0),
        Some("報表"),
        "the sheet name must come from the file name, not the codec"
    );
    assert_eq!(h.state.value(1, 1), Value::Text("台北".to_string()));
    cleanup_csv_fixture(&big5);
    cleanup_csv_fixture(&utf8);
}

#[test]
fn encoding_is_not_remembered_across_opens() {
    // #137 story 27：編碼只屬於一次開啟；換文件不沿用。明確 big5 之後開
    // UTF-8 沒有殘留通知；反向亦然；同一個 Big5 檔再用 Auto 開會重新
    // 偵測（而不是沿用上一個明確選擇）。
    use crate::model::Value;
    let utf8 = write_csv_fixture("not-remembered-utf8.csv", "姓名,城市\n小明,台北\n");
    let big5 = write_encoded_csv("not-remembered-big5.csv", encoding_rs::BIG5, BIG5_AUTO_TEXT);
    let mut h = Harness::new(200, 20);

    assert!(!type_cmd(
        &mut h,
        &format!("e ++enc=big5 {}", big5.display())
    ));
    assert!(
        h.state.status().unwrap_or_default().contains("（big5）"),
        "setup must open explicitly as big5"
    );
    assert!(!type_cmd(&mut h, &format!("e {}", utf8.display())));
    assert_eq!(
        h.state.status(),
        Some(open_status(&utf8).as_str()),
        "the explicit choice must not leak into the next document"
    );
    assert!(!h.state.status().unwrap_or_default().contains("big5"));
    assert!(!h.state.status().unwrap_or_default().contains("自動偵測"));

    // 反向：UTF-8 乾淨開啟 → 明確 big5 → 再開 UTF-8，同樣沒有殘留。
    assert!(!type_cmd(
        &mut h,
        &format!("e ++enc=big5 {}", big5.display())
    ));
    assert_eq!(h.state.value(1, 0), Value::Text("陳怡君".to_string()));
    assert!(!type_cmd(&mut h, &format!("e {}", utf8.display())));
    assert_eq!(
        h.state.status(),
        Some(open_status(&utf8).as_str()),
        "the second document must not inherit big5 either way"
    );

    // Auto 重新判定：同一個 Big5 檔不再帶著上一個明確選擇。
    assert!(!type_cmd(&mut h, &format!("e {}", big5.display())));
    let status = h.state.status().unwrap_or_default().to_string();
    assert!(
        status.contains("自動偵測 big5"),
        "a later Auto open must re-detect, got: {status}"
    );
    assert_eq!(h.state.value(1, 0), Value::Text("陳怡君".to_string()));
    cleanup_csv_fixture(&utf8);
    cleanup_csv_fixture(&big5);
}

// ---- :e 開啟既有活頁簿與標題列（#90） ----

#[test]
fn colon_e_opens_existing_xlsx_and_resets_document() {
    // #91：`:e <路徑>` 換成檔案內容，游標回 A1、歷史清空、乾淨、只讀。
    // 檔名含空格（路徑原樣使用，不切分）。
    let path = write_open_fixture("open with space.xlsx");
    let expected = crate::io::load_workbook(&path).expect("fixture must load");
    let bytes_before = std::fs::read(&path).expect("read fixture bytes");
    let mut h = Harness::new(80, 20);
    // 先留下可觀察的舊狀態：redo 一筆、游標不在 A1。
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "old");
    h.press(KeyCode::Esc);
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.undo_depth(), 0);
    assert_eq!(h.state.redo_depth(), 1, "setup must leave one redo entry");
    assert!(!h.state.is_dirty(), "undo back to baseline must be clean");
    h.place_cursor(3, 2);

    let arg = format!("e {}", path.display());
    assert!(!type_cmd(&mut h, &arg));
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(
        h.state.workbook_snapshot(),
        expected,
        ":e must replace the workbook with the file content"
    );
    assert_eq!(h.state.save_target(), Some(path.as_path()));
    assert!(!h.state.is_dirty(), ":e must recompute the clean baseline");
    assert_eq!(h.state.cursor(), (0, 0), "cursor must return to A1");
    assert_eq!(h.state.active_sheet(), 0, "must activate the first sheet");
    assert_eq!(h.state.undo_depth(), 0);
    assert_eq!(h.state.redo_depth(), 0);
    let opened_status = format!("已開啟 {}", path.display());
    assert_eq!(
        h.state.status(),
        Some(opened_status.as_str()),
        "status must report the opened path"
    );
    // 值與公式原文（檔案內容）逐項可見。
    assert_eq!(
        h.state.value(0, 0),
        crate::model::Value::Text("hello".to_string())
    );
    assert_eq!(
        h.state.formula_text(1, 1),
        Some("=A2*2".to_string()),
        "formula text must survive the round trip"
    );
    assert_eq!(h.state.sheet_name(1), Some("Other"));
    // 開檔只讀不寫：檔案位元組不變。
    assert_eq!(
        std::fs::read(&path).expect("read fixture after open"),
        bytes_before,
        ":e must not write to disk"
    );
    // 畫面：標題列顯示檔名 basename，狀態列沒有未存檔標記。
    h.render();
    let status_row = &h.status_rows()[0];
    assert!(
        !status_row.contains("[+]"),
        "clean document must not show [+]:\n{status_row}"
    );
    let basename = path
        .file_name()
        .expect("fixture has a basename")
        .to_string_lossy()
        .into_owned();
    let title = format!("excel-rs — {basename}");
    assert!(
        compact(&h.buffer_text()).contains(&compact(&title)),
        "title must show the opened file name:\n{}",
        h.buffer_text()
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn colon_e_guards_dirty_and_bang_forces_keeping_non_document_state() {
    // #91：髒時 `:e` 擋下不動文件；`:e!` 換檔、變乾淨，且剪貼簿／搜尋／
    // vim／自動換行等非文件狀態保留。舊編輯階段狀態（repeat）不重播。
    let path = write_open_fixture("force.xlsx");
    let expected = crate::io::load_workbook(&path).expect("fixture must load");
    let mut h = Harness::new(200, 20);
    // 剪貼簿與搜尋字串：換文件後必須保留。
    put_text(&mut h, 5, 0, "clip me");
    h.place_cursor(5, 0);
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('y'));
    assert!(h.state.clipboard().is_some(), "setup must fill clipboard");
    type_cmd(&mut h, "sheetnew Sheet2");
    put_text(&mut h, 4, 0, "draft");
    h.press(KeyCode::Char('/'));
    type_str(&mut h, "draft");
    h.press(KeyCode::Enter);
    assert_eq!(h.state.search_query(), Some("draft"));
    assert_eq!(h.state.cursor(), (4, 0), "setup search must hit the cell");
    // 自動換行開關保留。
    h.press(KeyCode::Char('W'));
    assert!(h.state.wrap_enabled(), "setup must enable wrap");
    // 髒文件：歷史、非 A1 游標、viewport 錨點都在。
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "draft");
    h.press(KeyCode::Esc);
    assert!(h.state.is_dirty());
    assert!(h.state.undo_depth() > 0);
    h.place_cursor(2, 1);
    h.stage_viewport_anchor(3, 2);
    assert!(!type_cmd(&mut h, "set vim off"));
    assert!(!h.state.vim_enabled());
    let before = h.state.workbook_snapshot();
    let sheet_before = h.state.active_sheet();

    // 髒且無 `!`：擋下並顯示守衛訊息，文件與存檔目標不變。
    let arg = format!("e {}", path.display());
    assert!(!type_cmd(&mut h, &arg));
    let status = h.state.status().unwrap_or_default();
    assert!(
        status.contains("未存檔變更，先 :w 存檔或 :e! 強制開啟"),
        "dirty guard message must match the ticket, got: {status}"
    );
    assert_eq!(h.state.workbook_snapshot(), before);
    assert!(h.state.is_dirty());
    assert_eq!(h.state.active_sheet(), sheet_before);
    assert_eq!(h.state.cursor(), (2, 1));
    assert_eq!(
        h.state.save_target(),
        None,
        "guard must not touch save target"
    );

    // `:e!` 強制換檔。
    assert!(!type_cmd(&mut h, &format!("e! {}", path.display())));
    assert_eq!(h.state.workbook_snapshot(), expected);
    assert_eq!(h.state.save_target(), Some(path.as_path()));
    assert!(
        !h.state.is_dirty(),
        "forced open must recompute the clean baseline"
    );
    assert_eq!(h.state.cursor(), (0, 0));
    assert_eq!(h.state.active_sheet(), 0);
    assert_eq!(h.state.undo_depth(), 0);
    assert_eq!(h.state.redo_depth(), 0);
    let viewport = h.state.viewport();
    assert_eq!((viewport.top, viewport.left), (0, 0), "viewport resets");
    assert!(h.state.clipboard().is_some(), "clipboard survives open");
    assert_eq!(
        h.state.search_query(),
        Some("draft"),
        "search survives open"
    );
    assert!(h.state.wrap_enabled(), "wrap toggle survives open");
    assert!(!h.state.vim_enabled(), "vim toggle survives open");
    h.render();
    let status_row = &h.status_rows()[0];
    assert!(
        status_row.contains(&format!("已開啟 {}", path.display())),
        "status must report the opened path, got: {status_row}"
    );
    assert!(
        !status_row.contains("[+]"),
        "clean document has no [+]: {status_row}"
    );
    // 舊編輯不可經 `.` 重播到新文件（repeat 已由換文件清空）。
    h.press(KeyCode::Char('.'));
    assert_eq!(
        h.state.workbook_snapshot(),
        expected,
        "repeat register must be cleared by open"
    );
    assert!(!h.state.is_dirty());
    let _ = std::fs::remove_file(&path);
}

#[test]
fn colon_e_reports_primary_errors_and_keeps_document() {
    // #91：四類開檔錯誤都是一級訊息，且不動文件、存檔目標與髒狀態。
    let missing = tmp_path("missing.xlsx");
    let _ = std::fs::remove_file(&missing);
    assert!(!missing.exists(), "setup: missing path must not exist");
    let corrupt = tmp_path("corrupt.xlsx");
    std::fs::write(&corrupt, "this is not an xlsx").expect("write corrupt fixture");
    let dir = std::env::temp_dir();
    let dir_slash = format!("{}/", dir.display());

    let mut h = Harness::new(120, 20);
    let before = h.state.workbook_snapshot();
    let cases = [
        (
            format!("e {}", missing.display()),
            format!("檔案不存在：{}", missing.display()),
        ),
        (
            format!("e {}", dir.display()),
            format!("開啟失敗：{}：是目錄", dir.display()),
        ),
        ("e /".to_string(), "無效的檔名：/".to_string()),
        ("e ..".to_string(), "無效的檔名：..".to_string()),
        (format!("e {dir_slash}"), format!("無效的檔名：{dir_slash}")),
        (
            format!("e {}", corrupt.display()),
            format!("開啟失敗：{}：不是有效的活頁簿", corrupt.display()),
        ),
    ];
    for (cmd, want) in cases {
        assert!(!type_cmd(&mut h, &cmd), "{cmd} must not quit");
        assert_eq!(h.state.mode(), Mode::Normal);
        assert_eq!(
            h.state.status(),
            Some(want.as_str()),
            "primary message for {cmd} must not leak backend detail"
        );
        assert_eq!(
            h.state.workbook_snapshot(),
            before,
            "{cmd} must keep the current document"
        );
        assert_eq!(h.state.save_target(), None, "{cmd} must keep save target");
        assert!(!h.state.is_dirty(), "{cmd} must keep unsaved state");
    }
    // `:e` 不帶路徑＝用法錯誤，同樣不動文件（#138 的語法多了 `++enc=`）。
    assert!(!type_cmd(&mut h, "e"));
    assert_eq!(h.state.status(), Some("用法：:e [++enc=<編碼>] <路徑>"));
    assert_eq!(h.state.workbook_snapshot(), before);
    assert_eq!(h.state.save_target(), None);
    let _ = std::fs::remove_file(&corrupt);
}

#[cfg(unix)]
#[test]
fn colon_e_rejects_non_regular_files() {
    // #90 review：FIFO／裝置檔存在但不是普通檔，不能交給讀取器；
    // 一級訊息「不是檔案」，目前文件、存檔目標與髒狀態都不動。
    let device = std::path::Path::new("/dev/null");
    assert!(device.exists(), "fixture /dev/null must exist");
    assert!(!device.is_file(), "fixture /dev/null must not be a file");
    let mut h = Harness::new(120, 20);
    let before = h.state.workbook_snapshot();
    assert!(!type_cmd(&mut h, "e /dev/null"));
    assert_eq!(h.state.status(), Some("開啟失敗：/dev/null：不是檔案"));
    assert_eq!(h.state.workbook_snapshot(), before);
    assert_eq!(h.state.save_target(), None);
    assert!(!h.state.is_dirty());
}

#[test]
fn title_shows_file_basename_or_unnamed() {
    // #91：標題列 `excel-rs — <檔名 basename>`；沒有存檔目標顯示「未命名」。
    let mut h = Harness::new(120, 20);
    h.render();
    let text = h.buffer_text();
    let flat = compact(&text);
    assert!(
        flat.contains("excel-rs—未命名"),
        "untitled document must say 未命名:\n{text}"
    );
    // 有存檔目標：basename 而非完整路徑。
    let path = write_open_fixture("title-demo.xlsx");
    let basename = path
        .file_name()
        .expect("fixture has a basename")
        .to_string_lossy()
        .into_owned();
    h.stage_save_target(path.clone());
    h.render();
    let text = h.buffer_text();
    let flat = compact(&text);
    assert!(
        flat.contains(&compact(&format!("excel-rs — {basename}"))),
        "title must show the basename:\n{text}"
    );
    assert!(
        !flat.contains(&compact(&format!("excel-rs — {}", path.display()))),
        "title must not show the full path:\n{text}"
    );
    assert!(
        !flat.contains("未命名"),
        "titled document is not 未命名:\n{text}"
    );
    let _ = std::fs::remove_file(&path);
}

// ---- :new 建立新文件（#90） ----

#[test]
fn colon_new_replaces_clean_document_with_untitled_blank_workbook() {
    // #92：`:new` 把目前文件換成空白新簿（一張 Sheet1、沒有存檔目標、
    // 標題「未命名」）；不寫也不刪磁碟檔案。
    let path = write_open_fixture("new-before.xlsx");
    let bytes_before = std::fs::read(&path).expect("read fixture bytes");
    let mut h = Harness::new(120, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));
    assert_eq!(h.state.save_target(), Some(path.as_path()));
    h.place_cursor(2, 1);

    assert!(!type_cmd(&mut h, "new"));
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(
        h.state.workbook_snapshot(),
        Workbook::new(),
        ":new must replace the workbook with a blank one"
    );
    assert_eq!(h.state.sheet_count(), 1);
    assert_eq!(h.state.sheet_name(0), Some("Sheet1"));
    assert_eq!(
        h.state.save_target(),
        None,
        ":new must drop the save target"
    );
    assert!(!h.state.is_dirty());
    assert_eq!(h.state.cursor(), (0, 0), "cursor must return to A1");
    assert_eq!(h.state.status(), Some("新檔：未命名"));
    assert_eq!(
        std::fs::read(&path).expect("fixture after new"),
        bytes_before,
        ":new must not touch the disk"
    );
    h.render();
    let text = h.buffer_text();
    let flat = compact(&text);
    assert!(
        flat.contains("excel-rs—未命名"),
        "title must be 未命名 after :new:\n{text}"
    );
    let status_row = &h.status_rows()[0];
    assert!(
        status_row.contains("新檔：未命名"),
        "status must report the untitled new document, got: {status_row}"
    );
    assert!(
        !status_row.contains("[+]"),
        "fresh new document has no [+]: {status_row}"
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn colon_new_with_path_sets_save_target_and_writes_only_on_w() {
    // #92：`:new <路徑>` 只設存檔目標、不在磁碟建立檔案；第一次 `:w`
    // 才落盤。不 `:w` 就 `:q` 不留檔；路徑取整段 rest，可含空格。
    let path = tmp_path("new draft.xlsx");
    let _ = std::fs::remove_file(&path);
    assert!(!path.exists(), "setup: target must not exist");
    assert!(
        path.to_string_lossy().contains(' '),
        "setup: path must contain a space"
    );
    let mut h = Harness::new(120, 20);
    assert!(!type_cmd(&mut h, &format!("new {}", path.display())));
    assert_eq!(h.state.save_target(), Some(path.as_path()));
    assert!(
        !path.exists(),
        ":new must not create the save target on disk"
    );
    assert_eq!(h.state.workbook_snapshot(), Workbook::new());
    assert!(!h.state.is_dirty());
    let want = format!("新檔：{}", path.display());
    assert_eq!(h.state.status(), Some(want.as_str()));
    let basename = path
        .file_name()
        .expect("target has a basename")
        .to_string_lossy()
        .into_owned();
    h.render();
    let text = h.buffer_text();
    assert!(
        compact(&text).contains(&compact(&format!("excel-rs — {basename}"))),
        "title must show the new file name:\n{text}"
    );
    let status_row = &h.status_rows()[0];
    assert!(
        status_row.contains(&want),
        "status must report the new save target, got: {status_row}"
    );

    // 第一次 `:w` 才落盤，寫入的是空白簿。
    assert!(!type_cmd(&mut h, "w"));
    assert!(path.exists(), ":w must write the new document");
    assert_eq!(
        crate::io::load_workbook(&path).expect("load saved new document"),
        Workbook::new()
    );
    let saved = format!("已存檔 {}", path.display());
    assert_eq!(h.state.status(), Some(saved.as_str()));
    let _ = std::fs::remove_file(&path);

    // 不 `:w` 就 `:q`：離開且磁碟不留檔。
    let unwritten = tmp_path("new-quit-without-write.xlsx");
    let _ = std::fs::remove_file(&unwritten);
    let mut q = Harness::new(120, 20);
    assert!(!type_cmd(&mut q, &format!("new {}", unwritten.display())));
    assert!(
        type_cmd(&mut q, "q"),
        ":q on a clean new document must quit"
    );
    assert!(
        !unwritten.exists(),
        ":q without :w must not leave a file behind"
    );
}

#[test]
fn colon_new_with_bare_filename_targets_cwd_without_creating_file() {
    // #92：裸檔名的空父目錄視為 cwd；路徑原樣使用，不寫磁碟。
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let name = format!("excel-rs-new-{nanos}.xlsx");
    let relative = PathBuf::from(&name);
    assert!(!relative.exists(), "setup: relative target must not exist");
    let mut h = Harness::new(120, 20);
    assert!(!type_cmd(&mut h, &format!("new {name}")));
    assert_eq!(h.state.save_target(), Some(relative.as_path()));
    assert!(
        !relative.exists(),
        ":new with a bare filename must not create the file"
    );
    let want = format!("新檔：{name}");
    assert_eq!(h.state.status(), Some(want.as_str()));
    h.render();
    let text = h.buffer_text();
    assert!(
        compact(&text).contains(&compact(&format!("excel-rs — {name}"))),
        "title must show the relative file name:\n{text}"
    );
}

#[test]
fn colon_new_reports_primary_errors_and_keeps_document() {
    // #90 review：無效檔名（`/`、`..`、結尾分隔符）、目標已存在或父目錄
    // 不存在 → 一級訊息，文件、存檔目標與未存檔狀態都不動。
    let fixture = write_open_fixture("new-errors.xlsx");
    let expected = crate::io::load_workbook(&fixture).expect("fixture must load");
    let mut h = Harness::new(120, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", fixture.display())));
    assert_eq!(h.state.workbook_snapshot(), expected);
    h.place_cursor(3, 2);
    let before = h.state.workbook_snapshot();
    let existing = tmp_path("new-existing-target.xlsx");
    std::fs::write(&existing, b"placeholder").expect("write existing fixture");
    let existing_dir = tmp_path("new-existing-dir.xlsx");
    std::fs::create_dir_all(&existing_dir).expect("create existing directory fixture");
    let missing_dir = std::env::temp_dir().join(format!(
        "excel-rs-new-{}-missing",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let missing_target = missing_dir.join("book.xlsx");
    let missing_dir_slash = format!("{}/", missing_dir.display());
    assert!(!missing_dir.exists(), "setup: parent must be missing");
    let cases = [
        ("new /".to_string(), "無效的檔名：/".to_string()),
        ("new ..".to_string(), "無效的檔名：..".to_string()),
        (
            format!("new {missing_dir_slash}"),
            format!("無效的檔名：{missing_dir_slash}"),
        ),
        (
            format!("new {}", existing.display()),
            format!("檔案已存在：{}（用 :e 開啟）", existing.display()),
        ),
        // 既有目錄（沒有結尾分隔符、檔名帶 .xlsx）仍走「檔案已存在」，
        // 不是「無效檔名」。
        (
            format!("new {}", existing_dir.display()),
            format!("檔案已存在：{}（用 :e 開啟）", existing_dir.display()),
        ),
        (
            format!("new {}", missing_target.display()),
            format!("目錄不存在：{}", missing_dir.display()),
        ),
    ];
    for (cmd, want) in cases {
        assert!(!type_cmd(&mut h, &cmd), "{cmd} must not quit");
        assert_eq!(h.state.mode(), Mode::Normal);
        assert_eq!(
            h.state.status(),
            Some(want.as_str()),
            "primary message for {cmd}"
        );
        assert_eq!(
            h.state.workbook_snapshot(),
            before,
            "{cmd} must keep the current document"
        );
        assert_eq!(
            h.state.save_target(),
            Some(fixture.as_path()),
            "{cmd} must keep the save target"
        );
        assert!(!h.state.is_dirty(), "{cmd} must keep unsaved state");
        assert_eq!(h.state.cursor(), (3, 2), "{cmd} must keep the cursor");
        assert_eq!(h.state.undo_depth(), 0, "{cmd} must not record history");
    }
    assert!(
        !missing_dir.exists(),
        ":new must not create the missing parent directory"
    );
    assert_eq!(
        std::fs::read(&existing).expect("existing target bytes"),
        b"placeholder",
        ":new must not overwrite an existing target"
    );
    let _ = std::fs::remove_file(&existing);
    let _ = std::fs::remove_dir_all(&existing_dir);
    let _ = std::fs::remove_file(&fixture);
}

#[test]
fn colon_new_guards_dirty_and_bang_replaces_keeping_session_state() {
    // #92：髒且無 `!` 擋下、文件不動；`:new!` 強制換成空白未命名簿，
    // 清 undo／redo、回 A1，保留剪貼簿與搜尋字串。
    let mut h = Harness::new(200, 20);
    // 剪貼簿與搜尋字串：換文件後必須保留。
    put_text(&mut h, 5, 0, "clip me");
    h.place_cursor(5, 0);
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('y'));
    assert!(h.state.clipboard().is_some(), "setup must fill clipboard");
    type_cmd(&mut h, "sheetnew Sheet2");
    put_text(&mut h, 4, 0, "draft");
    h.press(KeyCode::Char('/'));
    type_str(&mut h, "draft");
    h.press(KeyCode::Enter);
    assert_eq!(h.state.search_query(), Some("draft"));
    assert_eq!(h.state.cursor(), (4, 0), "setup search must hit the cell");
    h.press(KeyCode::Char('W'));
    assert!(h.state.wrap_enabled(), "setup must enable wrap");

    // 兩次提交後存檔，再 undo 一步：undo／redo 都非 0，且未存檔。
    edit_commit(&mut h, 0, 0, "one");
    edit_commit(&mut h, 0, 1, "two");
    save_baseline(&mut h);
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.undo_depth(), 2);
    assert_eq!(h.state.redo_depth(), 1);
    assert!(h.state.is_dirty());
    assert!(!type_cmd(&mut h, "set vim off"));
    assert!(!h.state.vim_enabled());
    h.place_cursor(2, 1);
    h.stage_viewport_anchor(3, 2);
    let before = h.state.workbook_snapshot();
    let sheet_before = h.state.active_sheet();
    let path_before = h.state.save_target().map(|p| p.to_path_buf());

    // 髒且無 `!`：擋下並顯示守衛訊息，文件與存檔目標不變。
    assert!(!type_cmd(&mut h, "new"));
    assert_eq!(
        h.state.status(),
        Some("未存檔變更，先 :w 存檔或 :new! 強制")
    );
    assert_eq!(h.state.workbook_snapshot(), before);
    assert!(h.state.is_dirty());
    assert_eq!(h.state.active_sheet(), sheet_before);
    assert_eq!(h.state.cursor(), (2, 1));
    assert_eq!(h.state.save_target(), path_before.as_deref());
    assert_eq!(h.state.undo_depth(), 2);
    assert_eq!(h.state.redo_depth(), 1);

    // `:new!` 強制換檔。
    assert!(!type_cmd(&mut h, "new!"));
    assert_eq!(h.state.workbook_snapshot(), Workbook::new());
    assert_eq!(h.state.sheet_count(), 1);
    assert_eq!(h.state.sheet_name(0), Some("Sheet1"));
    assert_eq!(h.state.save_target(), None);
    assert!(!h.state.is_dirty(), "forced new must be clean");
    assert_eq!(h.state.cursor(), (0, 0), "cursor must return to A1");
    assert_eq!(h.state.active_sheet(), 0, "must activate the first sheet");
    assert_eq!(h.state.undo_depth(), 0);
    assert_eq!(h.state.redo_depth(), 0);
    let viewport = h.state.viewport();
    assert_eq!((viewport.top, viewport.left), (0, 0), "viewport resets");
    assert!(h.state.clipboard().is_some(), "clipboard survives :new!");
    assert_eq!(
        h.state.search_query(),
        Some("draft"),
        "search survives :new!"
    );
    assert!(h.state.wrap_enabled(), "wrap toggle survives :new!");
    assert!(!h.state.vim_enabled(), "vim toggle survives :new!");
    h.render();
    let status_row = &h.status_rows()[0];
    assert!(
        status_row.contains("新檔：未命名"),
        "status must report the new document, got: {status_row}"
    );
    assert!(
        !status_row.contains("[+]"),
        "forced new document has no [+]: {status_row}"
    );
    let text = h.buffer_text();
    assert!(
        compact(&text).contains("excel-rs—未命名"),
        "title must be 未命名 after :new!:\n{text}"
    );

    // `:new! <路徑>` 一樣強制換檔並設存檔目標，但不寫磁碟。
    assert!(!type_cmd(&mut h, "set vim on"));
    edit_commit(&mut h, 0, 0, "dirty again");
    assert!(h.state.is_dirty());
    let target = tmp_path("forced-new-target.xlsx");
    let _ = std::fs::remove_file(&target);
    assert!(!type_cmd(&mut h, &format!("new! {}", target.display())));
    assert_eq!(h.state.save_target(), Some(target.as_path()));
    let want = format!("新檔：{}", target.display());
    assert_eq!(h.state.status(), Some(want.as_str()));
    assert!(!h.state.is_dirty());
    assert!(
        !target.exists(),
        ":new! with a path must not write the file"
    );
    let _ = std::fs::remove_file(&target);
}

#[test]
fn colon_new_appears_in_help_and_overlay() {
    // #92／#199：`:help` 與 `?` 都開同一份目錄，命令區列出 `:new`。
    let mut h = Harness::help_overlay();
    assert!(!type_cmd(&mut h, "help"));
    assert_eq!(h.state.overlay().kind(), Some(OverlayKind::Help));
    assert_eq!(h.state.status(), None);
    h.render();
    let text = h.buffer_text();
    let flat = compact(&text);
    for want in [":new [路徑]", "建立新檔", ":new!"] {
        assert!(
            flat.contains(&compact(want)),
            "help overlay must list {want}:\n{text}"
        );
    }
}
// ---- ODS 開啟與公式（#128） ----

#[test]
fn colon_e_ods_resets_cursor_and_history_like_a_new_document() {
    // #123 US31：開啟新格式後游標回第一張表 A1、undo／redo 清空；
    // 與既有的 CSV／xlsx 換文件語義一致。
    let mut h = Harness::new(120, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "draft");
    h.press(KeyCode::Esc);
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.undo_depth(), 0, "setup must leave one redo entry");
    assert_eq!(h.state.redo_depth(), 1);
    h.place_cursor(2, 1);
    h.stage_viewport_anchor(2, 1);

    let path = committed_fixture("ods/formulas.ods");
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));
    assert_eq!(h.state.cursor(), (0, 0), "cursor must return to A1");
    assert_eq!(h.state.active_sheet(), 0);
    assert_eq!(h.state.undo_depth(), 0);
    assert_eq!(h.state.redo_depth(), 0);
    let viewport = h.state.viewport();
    assert_eq!((viewport.top, viewport.left), (0, 0), "viewport must reset");
}

#[test]
fn colon_e_opens_ods_with_a1_formula_in_the_formula_line_and_recalcs() {
    // #128（Seam 2）：ODS 的 `of:=` 方言不進公式欄；開檔後改依賴會重算，
    // 公式欄仍是 A1 語法。
    use crate::model::Value;
    let mut h = Harness::new(120, 20);
    let path = committed_fixture("ods/formulas.ods");
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));
    assert_eq!(h.state.status(), Some(read_only_status(&path).as_str()));
    assert_eq!(h.state.sheet_name(0), Some("Sheet1"));
    assert_eq!(h.state.sheet_name(1), Some("Other"));

    // 公式欄顯示正規化後的 A1 語法（不是 `of:=SUM([.A1:.B2])`）。
    h.place_cursor(0, 2);
    assert_eq!(h.state.formula_text(0, 2), Some("=SUM(A1:B2)".to_string()));
    h.render();
    assert!(
        h.status_rows()[1].contains("=SUM(A1:B2)"),
        "formula line must show A1 syntax, got: {}",
        h.status_rows()[1]
    );
    // 跨表公式也正規化（SheetJS 方言 `Other![.A1]`）。
    assert_eq!(h.state.formula_text(2, 2), Some("=Other!A1+1".to_string()));
    assert_eq!(
        h.state.value(0, 2),
        Value::Number(10.0),
        "the file's cached value loads before any recalc"
    );

    // 改 A1（1 → 10）後 C1 重算：10+3+2+4 = 19。
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('a'));
    h.press(KeyCode::Char('0'));
    h.press(KeyCode::Esc);
    assert_eq!(h.state.value(0, 0), Value::Number(10.0));
    assert_eq!(h.state.value(0, 2), Value::Number(19.0));
    h.place_cursor(0, 2);
    h.render();
    assert!(
        h.buffer_text().contains("19"),
        "the grid must show the recalced formula"
    );
    assert!(
        h.status_rows()[1].contains("=SUM(A1:B2)"),
        "the formula line keeps A1 syntax after recalc"
    );
}

#[test]
fn colon_e_ods_reports_dropped_formulas_in_the_open_notice() {
    // #128：解析不了的 ODS 公式退回只有值，狀態列以既有括號組提示。
    let mut h = Harness::new(200, 20);
    let path = committed_fixture("ods/issues.ods");
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));
    let expected = format!(
        "已開啟 {}（部分公式未載入 1 格；{}）",
        path.display(),
        crate::format::READ_ONLY_SAVE_HINT
    );
    assert_eq!(h.state.status(), Some(expected.as_str()));
    h.render();
    assert!(
        h.status_rows()[0].contains("部分公式未載入 1 格"),
        "status row must expose the dropped formula count, got: {}",
        h.status_rows()[0]
    );
}

#[test]
fn colon_w_from_ods_rejects_ods_target_and_saves_xlsx_with_formulas() {
    // #128（Seam 2）：ODS 只能讀；`:w out.ods` 被拒，`:w out.xlsx` 寫出
    // 正規化後的公式與快取值。
    use crate::model::Value;
    let mut h = Harness::new(200, 20);
    let path = committed_fixture("ods/formulas.ods");
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));

    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("excel-rs-ods-save-{stamp}"));
    std::fs::create_dir_all(&dir).expect("create save dir");
    let out_ods = dir.join("out.ods");
    // #166：存檔目標先驗，被拒的 `.ods` 不得消耗 #165 的來源存檔揭露。
    assert!(!type_cmd(&mut h, &format!("w {}", out_ods.display())));
    assert_eq!(
        h.state.status(),
        Some(
            format!(
                "{}：{}",
                crate::format::SAVE_TARGET_REASON,
                out_ods.display()
            )
            .as_str()
        ),
        "a .ods save target is refused with the shared reason"
    );
    assert!(
        h.state.source_disclosure_pending(),
        "a rejected target must not consume the warning"
    );
    assert!(!out_ods.exists(), "the refused save must not create a file");

    let out_xlsx = dir.join("out.xlsx");
    // #165：第一次寫 `.xlsx` 只提示重建，第二次才寫。
    type_cmd_warns_source_disclosure_without_merges(&mut h, &format!("w {}", out_xlsx.display()));
    assert!(!out_xlsx.exists(), "the warning must not write the target");
    assert!(!type_cmd(&mut h, &format!("w {}", out_xlsx.display())));
    assert_eq!(
        h.state.status(),
        Some(format!("已存檔 {}", out_xlsx.display()).as_str())
    );
    let back = crate::io::load_workbook(&out_xlsx).expect("saved xlsx must load");
    assert_eq!(back.sheet_count(), 2);
    assert_eq!(back.sheets[0].name, "Sheet1");
    assert_eq!(back.sheets[1].name, "Other");
    assert_eq!(
        back.sheets[0]
            .get(0, 2)
            .formula
            .map(|f| f.as_str().to_string()),
        Some("=SUM(A1:B2)".to_string()),
        "the A1 formula must survive the save"
    );
    assert_eq!(back.sheets[0].get(0, 2).value, Value::Number(10.0));
    assert_eq!(
        back.sheets[0]
            .get(2, 2)
            .formula
            .map(|f| f.as_str().to_string()),
        Some("=Other!A1+1".to_string())
    );
    let _ = std::fs::remove_dir_all(&dir);
}
