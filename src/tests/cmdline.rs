//! 命令列輸入、:w／:q、存檔邊界、:help 文字與錯誤回報。
//!
//! #131 從 `src/tests.rs` 依區域拆出；行為與介面不變。

use crossterm::event::KeyCode;

use crate::load::Loaded;
use crate::model::{Cell as ModelCell, MAX_COLS, MAX_ROWS};

use crate::test_support::*;
use crate::vim::Mode;

// ---- 存檔邊界（#124） ----

#[test]
fn colon_w_saves_csv_targets_and_refuses_non_save_targets() {
    // #166（Seam 1）：CSV 是存檔格式；`:w`／`:wq` 寫回作用中工作表的值，
    // `.xls`／`.txt`／無副檔名仍在寫檔前拒絕，活頁簿與存檔目標不變。
    use crate::model::Value;
    let csv = write_csv_fixture("data.csv", "a,b\n1,2\n");
    let bytes_before = std::fs::read(&csv).expect("read csv fixture");
    let dir = csv.parent().expect("fixture has a dir").to_path_buf();
    let out_csv = dir.join("out.csv");
    let out_xlsx = dir.join("out.xlsx");
    let msg = crate::format::SAVE_TARGET_REASON;

    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", csv.display())));
    assert_eq!(h.state.save_target(), Some(csv.as_path()));

    // 無參數 `:w`：寫回 CSV；沒有公式或多表，無損存檔不揭露。
    assert!(!type_cmd(&mut h, "w"));
    assert_eq!(
        h.state.status(),
        Some(format!("已存檔 {}", csv.display()).as_str())
    );
    assert_eq!(
        std::fs::read(&csv).expect("read csv after save"),
        bytes_before,
        "an unchanged CSV must round-trip byte for byte"
    );
    assert!(!h.state.is_dirty());

    // `:w out.csv`：另存成功、存檔目標換過去，內容是作用中工作表。
    assert!(!type_cmd(&mut h, &format!("w {}", out_csv.display())));
    assert_eq!(
        h.state.status(),
        Some(format!("已存檔 {}", out_csv.display()).as_str())
    );
    assert_eq!(h.state.save_target(), Some(out_csv.as_path()));
    assert_eq!(
        std::fs::read(&out_csv).expect("read saved csv"),
        b"a,b\n1,2\n"
    );

    // 非存檔格式：拒絕、訊息帶路徑、存檔目標與磁碟都不動。
    for target in [
        dir.join("out.xls"),
        dir.join("out.txt"),
        dir.join("no-extension"),
    ] {
        let expected = format!("{}：{}", msg, target.display());
        assert!(
            !type_cmd(&mut h, &format!("w {}", target.display())),
            "{}",
            target.display()
        );
        assert_eq!(
            h.state.status(),
            Some(expected.as_str()),
            "{}",
            target.display()
        );
        assert_eq!(
            h.state.save_target(),
            Some(out_csv.as_path()),
            "rejected save-as must not move the save target: {}",
            target.display()
        );
        assert!(
            !target.exists(),
            "rejected save-as must not create a file: {}",
            target.display()
        );
    }

    // `:wq <非存檔>` 同樣拒絕，不離開。
    let rejected = dir.join("out.xls");
    assert!(!type_cmd(&mut h, &format!("wq {}", rejected.display())));
    assert_eq!(
        h.state.status(),
        Some(format!("{}：{}", msg, rejected.display()).as_str())
    );
    assert_eq!(h.state.save_target(), Some(out_csv.as_path()));

    // `:w <x>.xlsx`：仍可另存；成功後 `:w` 走新目標。
    assert!(!type_cmd(&mut h, &format!("w {}", out_xlsx.display())));
    assert_eq!(
        h.state.status(),
        Some(format!("已存檔 {}", out_xlsx.display()).as_str())
    );
    assert_eq!(h.state.save_target(), Some(out_xlsx.as_path()));
    assert!(!h.state.is_dirty());
    let back = crate::io::load_workbook(&out_xlsx).expect("saved xlsx must load");
    assert_eq!(back.sheets[0].name, "data");
    assert_eq!(back.sheets[0].get(0, 0).value, Value::Text("a".to_string()));
    assert_eq!(back.sheets[0].get(1, 1).value, Value::Number(2.0));
    assert!(!type_cmd(&mut h, "w"));
    assert_eq!(
        h.state.status(),
        Some(format!("已存檔 {}", out_xlsx.display()).as_str())
    );

    // 未命名的空白簿也能直接另存 CSV（新檔用預設寫出慣例）。
    let mut fresh = Harness::new(80, 20);
    fresh.press(KeyCode::Char('i'));
    type_str(&mut fresh, "draft");
    fresh.press(KeyCode::Esc);
    let fresh_csv = dir.join("draft.csv");
    assert!(!type_cmd(&mut fresh, &format!("w {}", fresh_csv.display())));
    assert_eq!(fresh.state.save_target(), Some(fresh_csv.as_path()));
    assert_eq!(std::fs::read(&fresh_csv).expect("read new csv"), b"draft\n");
    cleanup_csv_fixture(&csv);
}

#[test]
fn colon_new_admits_csv_targets_and_rejects_non_save_targets() {
    // #166（Seam 1）：`:new data.csv` 放行（空白簿、存檔目標就是它）；
    // `.xls`／`.txt`／無副檔名仍拒；已存在的 csv 是「檔案已存在」。
    let existing_csv = write_csv_fixture("taken.csv", "a\n");
    let dir = existing_csv
        .parent()
        .expect("fixture has a dir")
        .to_path_buf();
    let new_csv = dir.join("new.csv");
    let new_xlsx = dir.join("new.xlsx");
    let mut h = Harness::new(120, 20);
    put_cell(&mut h, 0, 0, "keep");

    // CSV 新檔：空白簿、存檔目標＝路徑、不建檔。
    assert!(!type_cmd(&mut h, &format!("new {}", new_csv.display())));
    assert_eq!(
        h.state.status(),
        Some(format!("新檔：{}", new_csv.display()).as_str())
    );
    assert_eq!(h.state.save_target(), Some(new_csv.as_path()));
    assert_eq!(h.state.workbook_snapshot(), crate::model::Workbook::new());
    assert!(!new_csv.exists(), ":new must not write the file");

    // 非存檔格式：文件、存檔目標都不變，`:new!` 也不能繞過。
    let before = h.state.workbook_snapshot();
    for target in [dir.join("data.xls"), dir.join("data.txt"), dir.join("data")] {
        let msg = format!(
            "{}：{}",
            crate::format::SAVE_TARGET_REASON,
            target.display()
        );
        assert!(
            !type_cmd(&mut h, &format!("new {}", target.display())),
            "{}",
            target.display()
        );
        assert_eq!(h.state.status(), Some(msg.as_str()), "{}", target.display());
        assert_eq!(
            h.state.workbook_snapshot(),
            before,
            "document must not change: {}",
            target.display()
        );
        assert_eq!(
            h.state.save_target(),
            Some(new_csv.as_path()),
            "save target must not change: {}",
            target.display()
        );
        assert!(
            !target.exists(),
            "rejected :new must not write a file: {}",
            target.display()
        );

        // `:new!` 不能繞過存檔目標守衛。
        assert!(!type_cmd(&mut h, &format!("new! {}", target.display())));
        assert_eq!(h.state.status(), Some(msg.as_str()));
        assert_eq!(h.state.workbook_snapshot(), before);
    }

    // 已存在的存檔格式也給「檔案已存在」，不是存檔目標訊息。
    let msg_existing = format!("檔案已存在：{}（用 :e 開啟）", existing_csv.display());
    assert!(!type_cmd(
        &mut h,
        &format!("new {}", existing_csv.display())
    ));
    assert_eq!(h.state.status(), Some(msg_existing.as_str()));
    assert_eq!(h.state.workbook_snapshot(), before);

    // `.xlsx` 新檔不受影響。
    assert!(!type_cmd(&mut h, &format!("new {}", new_xlsx.display())));
    assert_eq!(h.state.save_target(), Some(new_xlsx.as_path()));
    assert_eq!(
        h.state.status(),
        Some(format!("新檔：{}", new_xlsx.display()).as_str())
    );
    assert!(!new_xlsx.exists(), ":new must not write the file");
    cleanup_csv_fixture(&existing_csv);
}

#[test]
fn colon_w_writes_a_non_formula_error_cell_as_the_documented_text() {
    // #129／US14 已接受的限制（ADR-0028 Consequences）：rust_xlsxwriter 沒有
    // 公開的錯誤格 API，非公式的 `Value::Error` 另存時寫成顯示文字；公式
    // 錯誤仍以 `t="e"` 往返。這裡釘住現況，未来改變必須是刻意的決策。
    use crate::model::{CellError, Value};
    let path = committed_fixture("xls/types.xls");
    let out = tmp_path("non-formula-error.xlsx");
    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));
    assert_eq!(
        h.state.value(3, 1),
        Value::Error(CellError::Div0),
        "the fixture's B4 must be a non-formula error cell"
    );
    // #165、#169、#174：從讀得到合併的 xls 載入的文件第一次 `:w` 只提示
    // 重建（合併保留版），第二次才寫。
    type_cmd_warns_source_disclosure(&mut h, &format!("w {}", out.display()));
    assert!(!out.exists(), "the warning must not write the target");
    assert!(!type_cmd(&mut h, &format!("w {}", out.display())));
    assert!(out.exists(), "the second :w must write the target");

    let Loaded { workbook: back, .. } = crate::io::load_workbook_with_summary(&out)
        .expect("the saved xlsx must reopen through the dispatcher");
    assert_eq!(
        back.sheets[0].get(3, 1).value,
        Value::Text("#DIV/0!".to_string()),
        "a non-formula error must be written as its display text"
    );
    assert_eq!(
        back.sheets[0].get(3, 1).formula,
        None,
        "the written cell must stay a plain text cell, not a formula"
    );
    let xml = sheet_xml(&out);
    let cell = cell_xml(&xml, "B4");
    assert!(
        cell.contains("t=\"s\"") && !cell.contains("<f>") && !cell.contains("t=\"e\""),
        "the documented form is a shared-string cell, got: {cell}"
    );
    let _ = std::fs::remove_file(&out);
}

// ---- 來源的存檔揭露（重建版；#165） ----

/// 寫一份含合併（A1:C1）與錨點值的 xlsx，供來源存檔揭露（重建版）的來源能力測試開檔。
fn write_merged_xlsx(dir: &TempDir, name: &str) -> std::path::PathBuf {
    use crate::model::MergeRect;
    let mut workbook = crate::model::Workbook::new();
    workbook.sheets[0].apply_load_merges([MergeRect::new(0, 0, 0, 2)]);
    workbook.sheets[0]
        .set(0, 0, ModelCell::from_input("title"))
        .expect("in-bounds cell");
    let path = dir.join(name);
    crate::io::save_workbook(&workbook, &path).expect("write merged xlsx fixture");
    path
}

/// 寫一份可開啟的 xlsx（A1 = `original`），供來源存檔揭露（重建版）測試開檔。
fn write_open_xlsx(dir: &TempDir, name: &str) -> std::path::PathBuf {
    let mut workbook = crate::model::Workbook::new();
    workbook.sheets[0]
        .set(0, 0, ModelCell::from_input("original"))
        .expect("in-bounds cell");
    let path = dir.join(name);
    crate::io::save_workbook(&workbook, &path).expect("write xlsx fixture");
    path
}

#[test]
fn first_colon_w_warns_and_second_w_writes_after_file_open() {
    let dir = TempDir::new("rebuild-w-xlsx");
    let path = write_open_xlsx(&dir, "book.xlsx");
    let bytes_before = std::fs::read(&path).expect("read fixture");
    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));
    edit_commit(&mut h, 0, 0, "edited");
    assert!(h.state.is_dirty());

    // 第一次 `:w`：只揭露，不寫檔、不離開、不動存檔目標與髒狀態。
    // 這裡刻意用逐字文案（不用共用常數）釘住使用者看到的句子。
    assert!(!type_cmd(&mut h, "w"));
    assert_eq!(
        h.state.status(),
        Some("存檔保留值、公式與合併；樣式、圖表、隱藏工作表不保留。再 :w 確認")
    );
    assert_eq!(
        std::fs::read(&path).expect("reread fixture"),
        bytes_before,
        "the warning must not rewrite the file"
    );
    assert!(
        h.state.is_dirty(),
        "the warning must not touch the baseline"
    );
    assert_eq!(h.state.save_target(), Some(path.as_path()));
    h.render();
    assert!(
        compact(&h.status_rows()[0]).contains("存檔保留值、公式與合併"),
        "the warning must reach the status row: {}",
        h.status_rows()[0]
    );

    // 第二次同一個指令才真的寫。
    assert!(!type_cmd(&mut h, "w"));
    assert_eq!(
        h.state.status(),
        Some(format!("已存檔 {}", path.display()).as_str())
    );
    assert!(!h.state.is_dirty());
    let back = crate::io::load_workbook(&path).expect("the saved file must reopen");
    assert_eq!(back.sheets[0].get(0, 0).value.to_string(), "edited");
}

#[test]
fn first_colon_wq_warns_without_quitting_then_second_wq_saves_and_quits() {
    let dir = TempDir::new("rebuild-wq-xlsx");
    let path = write_open_xlsx(&dir, "book.xlsx");
    let bytes_before = std::fs::read(&path).expect("read fixture");
    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));
    edit_commit(&mut h, 0, 0, "edited");

    type_cmd_warns_source_disclosure(&mut h, "wq");
    assert_eq!(
        std::fs::read(&path).expect("reread fixture"),
        bytes_before,
        "the first :wq must not write"
    );
    assert!(h.state.is_dirty(), "the first :wq must keep the document");

    assert!(type_cmd(&mut h, "wq"), "the second :wq must quit");
    assert!(!h.state.is_dirty());
    let back = crate::io::load_workbook(&path).expect("the saved file must reopen");
    assert_eq!(back.sheets[0].get(0, 0).value.to_string(), "edited");
}

#[test]
fn colon_wq_on_a_csv_loss_disclosure_warns_without_quitting_then_saves_and_quits() {
    // #192：`:wq` 只在 `Wrote` 離開。CSV 的內容揭露是 `Warned`——只顯示、
    // 不寫也不離開；第二次 `:wq` 才寫出並離開。
    let dir = TempDir::new("csv-wq-disclosure");
    let out = dir.join("out.csv");
    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(&mut h, &format!("new {}", out.display())));
    edit_commit(&mut h, 0, 0, "=1+1");
    assert!(h.state.is_dirty());

    assert!(
        !type_cmd(&mut h, "wq"),
        "the first :wq only discloses and must not quit"
    );
    assert_eq!(
        h.state.status(),
        Some("CSV 只寫值，公式會變成值。再 :w 確認")
    );
    assert!(!out.exists(), "the disclosure must not write the CSV");
    assert!(h.state.is_dirty(), "the disclosure must keep the document");

    assert!(type_cmd(&mut h, "wq"), "the second :wq must save and quit");
    assert_eq!(
        h.state.status(),
        Some(format!("已存檔 {}", out.display()).as_str())
    );
    assert!(!h.state.is_dirty());
    assert_eq!(std::fs::read(&out).expect("read the saved csv"), b"2\n");
}

#[test]
fn colon_w_with_a_new_target_warns_once_then_writes() {
    let dir = TempDir::new("rebuild-saveas");
    let path = write_open_xlsx(&dir, "book.xlsx");
    let out = dir.join("out.xlsx");
    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));
    edit_commit(&mut h, 0, 0, "edited");

    type_cmd_warns_source_disclosure(&mut h, &format!("w {}", out.display()));
    assert!(!out.exists(), "the warning must not create the new target");
    assert_eq!(
        h.state.save_target(),
        Some(path.as_path()),
        "the warning must not move the save target"
    );

    assert!(!type_cmd(&mut h, &format!("w {}", out.display())));
    assert_eq!(
        h.state.status(),
        Some(format!("已存檔 {}", out.display()).as_str())
    );
    assert!(out.exists(), "the second command must write the new target");
    assert_eq!(h.state.save_target(), Some(out.as_path()));
}

#[test]
fn document_swap_resets_the_source_disclosure() {
    let dir = TempDir::new("rebuild-reset");
    let first = write_open_xlsx(&dir, "first.xlsx");
    let second = write_open_xlsx(&dir, "second.xlsx");
    let mut h = Harness::new(200, 20);

    // `:e` 換文件：每個從檔案載入的文件各提示一次。
    assert!(!type_cmd(&mut h, &format!("e {}", first.display())));
    assert!(h.state.source_disclosure_pending());
    type_cmd_warns_source_disclosure(&mut h, "w");
    assert!(!type_cmd(&mut h, &format!("e {}", second.display())));
    assert!(h.state.source_disclosure_pending());
    type_cmd_warns_source_disclosure(&mut h, "w");

    // `:e!` 同路徑重載也重新取得揭露（強制換文件走同一個載入接縫）。
    assert!(!type_cmd(&mut h, &format!("e! {}", second.display())));
    assert!(h.state.source_disclosure_pending());
    type_cmd_warns_source_disclosure(&mut h, "w");

    // `:new` 空白簿：換文件後不提示，`:w` 直接寫。
    assert!(!type_cmd(&mut h, "new"));
    assert!(!h.state.source_disclosure_pending());
    let fresh = dir.join("fresh.xlsx");
    assert!(!type_cmd(&mut h, &format!("w {}", fresh.display())));
    assert_eq!(
        h.state.status(),
        Some(format!("已存檔 {}", fresh.display()).as_str())
    );
    assert!(fresh.exists());
}

#[test]
fn blank_new_documents_and_csv_do_not_warn_on_save() {
    let dir = TempDir::new("rebuild-no-warn");
    // 未命名空白簿：`:w <路徑>` 直接寫。
    let mut h = Harness::new(200, 20);
    edit_commit(&mut h, 0, 0, "draft");
    let plain = dir.join("plain.xlsx");
    assert!(!h.state.source_disclosure_pending());
    assert!(!type_cmd(&mut h, &format!("w {}", plain.display())));
    assert_eq!(
        h.state.status(),
        Some(format!("已存檔 {}", plain.display()).as_str())
    );
    assert!(plain.exists());

    // `:new <路徑>`：空白簿雖有存檔目標，也不是從檔案載入，不揭露。
    let new_path = dir.join("new.xlsx");
    let mut n = Harness::new(120, 20);
    assert!(!type_cmd(&mut n, &format!("new {}", new_path.display())));
    assert!(!n.state.source_disclosure_pending());
    assert!(!type_cmd(&mut n, "w"));
    assert_eq!(
        n.state.status(),
        Some(format!("已存檔 {}", new_path.display()).as_str())
    );
    assert!(new_path.exists());

    // CSV：沒有樣式可丟，`:w <xlsx>` 直接寫。
    let csv = write_csv_fixture("rebuild.csv", "a,b\n1,2\n");
    let out = csv.parent().expect("fixture dir").join("out.xlsx");
    let mut c = Harness::new(200, 20);
    assert!(!type_cmd(&mut c, &format!("e {}", csv.display())));
    assert!(!c.state.source_disclosure_pending());
    assert!(!type_cmd(&mut c, &format!("w {}", out.display())));
    assert_eq!(
        c.state.status(),
        Some(format!("已存檔 {}", out.display()).as_str())
    );
    assert!(out.exists());
    cleanup_csv_fixture(&csv);
}

#[test]
fn source_disclosure_wording_follows_the_source_capability() {
    // #169、#174：來源存檔揭露（重建版）依來源能力分版，不依存檔目標。xlsx 家族（含未知
    // 副檔名照 OOXML 讀）與 xls 家族讀得到合併，說值、公式與合併保留；
    // xlsb／ods 沒有 merge API，說來源的合併不保留。
    const KEEP: &str = "存檔保留值、公式與合併；樣式、圖表、隱藏工作表不保留。再 :w 確認";
    const DROP: &str = "存檔不保留來源的合併；樣式、圖表、隱藏工作表也不保留。再 :w 確認";
    let dir = TempDir::new("rebuild-wording");
    let cases: [(&str, std::path::PathBuf, &str); 4] = [
        ("xlsx", write_merged_xlsx(&dir, "merged.xlsx"), KEEP),
        ("xls", committed_fixture("xls/merge_cells.xls"), KEEP),
        ("xlsb", committed_fixture("xlsb/sparse.xlsb"), DROP),
        ("ods", committed_fixture("ods/date.ods"), DROP),
    ];
    for (label, source, wording) in cases {
        let mut h = Harness::new(240, 20);
        assert!(
            !type_cmd(&mut h, &format!("e {}", source.display())),
            "{label}: the source must open"
        );
        let out = dir.join(&format!("{label}-out.xlsx"));
        assert!(
            !type_cmd(&mut h, &format!("w {}", out.display())),
            "{label}"
        );
        assert_eq!(h.state.status(), Some(wording), "{label} source wording");
        assert!(!out.exists(), "{label}: the warning must not write");
    }
}

#[test]
fn a_merge_read_failure_switches_the_save_disclosure_to_the_partial_wording() {
    // #190：xlsx 讀得到合併，但這次有表讀取失敗 → 揭露不能說「保留合併」，
    // 也不能說「不保留來源的合併」；用第三句，張數留在開檔狀態列。值仍照常
    // 載入。
    const PARTIAL: &str = "存檔不保留部分來源合併；樣式、圖表、隱藏工作表不保留。再 :w 確認";
    let dir = TempDir::new("rebuild-partial-wording");
    let path = write_merged_xlsx(&dir, "bad-merge.xlsx");
    let xml = crate::test_support::sheet_xml(&path);
    assert!(xml.contains("<mergeCells"), "fixture must carry a merge");
    crate::test_support::rewrite_xlsx_part(
        &path,
        "xl/worksheets/sheet1.xml",
        &xml.replace("</mergeCells>", ""),
    );

    let mut h = Harness::new(240, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));
    let opened = h.state.status().expect("opening sets a status");
    assert!(
        opened.contains("合併讀取失敗 1 張表"),
        "opening must disclose the merge read failure: {opened}"
    );

    let out = dir.join("out.xlsx");
    assert!(!type_cmd(&mut h, &format!("w {}", out.display())));
    assert_eq!(
        h.state.status(),
        Some(PARTIAL),
        "the warning must follow what the load actually did"
    );
    assert!(!out.exists(), "the warning must not write");

    assert!(!type_cmd(&mut h, &format!("w {}", out.display())));
    assert_eq!(
        h.state.status(),
        Some(format!("已存檔 {}", out.display()).as_str()),
        "the second :w must write"
    );
    assert!(!h.state.source_disclosure_pending());
    let rebuilt = crate::io::load_workbook(&out).expect("the rebuilt file reloads");
    assert!(
        rebuilt.sheets[0].merges().is_empty(),
        "the failed merge must not be invented"
    );
    assert_eq!(
        rebuilt.sheets[0].get(0, 0).value,
        crate::model::Value::Text("title".to_string()),
        "the anchor value must survive the rebuild"
    );
}

#[test]
fn save_as_keeps_the_source_capability_disclosure_variant() {
    // #169、#174：版本在載入時定案；`:w <新路徑>` 不重新從目標推導。xlsb
    // 來源先存 CSV（無損、不消耗來源存檔揭露）再存 `.xlsx`，仍是「來源合併不
    // 保留」版——xls 在 #174 之後已是保留版，不再適用這個案例。
    const DROP: &str = "存檔不保留來源的合併；樣式、圖表、隱藏工作表也不保留。再 :w 確認";
    let dir = TempDir::new("rebuild-source-variant");
    let source = committed_fixture("xlsb/sparse.xlsb");
    let mut h = Harness::new(240, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", source.display())));
    let csv = dir.join("first.csv");
    assert!(!type_cmd(&mut h, &format!("w {}", csv.display())));
    assert_eq!(
        h.state.status(),
        Some(format!("已存檔 {}", csv.display()).as_str()),
        "a lossless CSV save must not warn"
    );
    assert!(
        h.state.source_disclosure_pending(),
        "a CSV save must not consume the xlsx rebuild warning"
    );
    let out = dir.join("second.xlsx");
    assert!(!type_cmd(&mut h, &format!("w {}", out.display())));
    assert_eq!(
        h.state.status(),
        Some(DROP),
        "the wording must follow the source, not the new .xlsx target"
    );
    assert!(!out.exists(), "the warning must not write");
}

#[test]
fn source_disclosure_is_not_written_to_the_log() {
    let log = LogSandbox::new();
    let dir = TempDir::new("rebuild-log");
    let path = write_open_xlsx(&dir, "book.xlsx");
    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));

    type_cmd_warns_source_disclosure(&mut h, "w");
    assert_eq!(
        log.lines_with(crate::app::SAVE_REBUILD_WARNING),
        0,
        "the warning is not an error and must not enter the log:\n{}",
        log.text()
    );
}

// ---- 說明文字（#129） ----

#[test]
fn colon_help_says_xlsx_and_csv_can_be_saved() {
    // #129、#166（Seam 2）：`:help` 是一行狀態列，開頭是省略的格式清單與
    // 共用的存檔規則；100 欄的狀態列前段就看得到兩者（完整清單在 `-h`）。
    const PREFIX: &str = "xlsx/…/csv";
    let message_prefix = format!("{PREFIX}；{}", crate::format::SAVE_TARGET_REASON);
    let status_prefix = format!("[N][vim:on] Sheet1!A1 [1/1]  {message_prefix}");
    assert!(
        crate::text::display_width(&status_prefix) <= 100,
        "the format list and save rule must fit a 100-column status line, got width {}",
        crate::text::display_width(&status_prefix)
    );

    let mut h = Harness::new(100, 30);
    assert!(!type_cmd(&mut h, "help"));
    let msg = h.state.status().unwrap_or_default().to_string();
    assert!(
        msg.starts_with(&message_prefix),
        ":help must start with the format list and the save rule, got: {msg}"
    );
    for extension in ["xlsx", "csv"] {
        assert!(
            msg.contains(extension),
            ":help must name the {extension} extension, got: {msg}"
        );
    }
    assert!(
        msg.contains(crate::format::SAVE_TARGET_REASON),
        ":help must carry the shared save-target reason, got: {msg}"
    );
    assert!(!msg.contains('\n'), ":help must stay a single status line");
    assert!(
        !msg.contains("不可寫回"),
        ":help must drop the CSV-only note, got: {msg}"
    );
    h.render();
    let rendered = &h.status_rows()[0];
    assert!(
        rendered.contains(crate::format::SAVE_TARGET_REASON),
        ":help must render the save-target rule in 100 columns, got: {rendered}"
    );
}

// ---- 說明文字：CSV 編碼（#140） ----

#[test]
fn colon_help_mentions_the_encoding_option() {
    // #140：`:help` 的 :e 條目顯示 `++enc=`；完整編碼清單留在 -h（狀態列
    // 只有一行、會被截斷，測試只釘住這一段）。
    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(&mut h, "help"));
    let msg = h.state.status().unwrap_or_default().to_string();
    assert!(
        msg.contains(":e [++enc=編碼] [路徑]"),
        ":help must show the ++enc= form, got: {msg}"
    );
    assert!(
        !msg.contains(":e [路徑]"),
        ":help must replace the old :e form, got: {msg}"
    );
}

// ---- 說明文字：自動暫存與還原三選（#156） ----

#[test]
fn colon_help_explains_autosave_and_the_three_recovery_choices() {
    // #156：`:help` 要說明自動暫存存在，以及當機還原的取回／丟棄／另存。
    let mut h = Harness::new(240, 20);
    assert!(!type_cmd(&mut h, "help"));
    let msg = h.state.status().unwrap_or_default().to_string();
    assert!(
        msg.contains("自動暫存"),
        ":help must name autosave, got: {msg}"
    );
    assert!(
        msg.contains("暫存檔"),
        ":help must name the autosave file, got: {msg}"
    );
    assert!(
        msg.contains("當機還原"),
        ":help must name crash recovery, got: {msg}"
    );
    assert!(
        msg.contains("不比主檔舊"),
        ":help must state the autosave-not-older rule, got: {msg}"
    );
    for want in ["r 取回", "d 丟棄", "s 另存"] {
        assert!(
            msg.contains(want),
            ":help must describe the recovery choice {want}, got: {msg}"
        );
    }
}

// ---- 命令列輸入與 :w／:q ----

#[test]
fn colon_esc_cancels_and_backspace_edits_buffer() {
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char(':'));
    h.press(KeyCode::Char('q'));
    assert_eq!(h.state.cmdline_text(), "q");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cmdline_text(), "");
    // Backspace 刪字：`wq` 刪成 `w`，執行後存檔不斷手（不離開）。
    let path = tmp_path("cancel.xlsx");
    h.stage_save_target(path.clone());
    assert_eq!(
        h.state.save_target(),
        Some(path.as_path()),
        "staged save target must be observable"
    );
    h.press(KeyCode::Char(':'));
    for ch in ['w', 'q'] {
        h.press(KeyCode::Char(ch));
    }
    h.press(KeyCode::Backspace);
    assert_eq!(h.state.cmdline_text(), "w");
    let quit = h.press(KeyCode::Enter);
    assert!(!quit);
    assert!(path.exists(), ":w must save even after backspace edit");
    let _ = std::fs::remove_file(&path);
}

#[test]
fn colon_w_saves_and_q_guards_dirty_wq_quits() {
    // Seam 1 + Seam 3：`:w` 落盤可用 Excel 開（讀回驗值），`:q` dirty 擋。
    let mut h = Harness::new(80, 20);
    // 無檔名 `:w` 報錯不存。
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "hello");
    h.press(KeyCode::Esc);
    assert!(h.state.is_dirty());
    assert!(!type_cmd(&mut h, "w"));
    assert!(h.state.status().is_some_and(|s| s.contains("檔名")));
    assert!(h.state.is_dirty(), "failed save must stay dirty");
    // `:w <path>` 落盤，讀回值一致（Excel 可開 = calamine 可讀）。
    let path = tmp_path("save.xlsx");
    let arg = format!("w {}", path.display());
    assert!(!type_cmd(&mut h, &arg));
    assert!(!h.state.is_dirty());
    assert!(h.state.status().is_some_and(|s| s.contains("已存檔")));
    let back = crate::io::load_workbook(&path).expect("saved file must load");
    assert_eq!(
        back.sheets[0].get(0, 0).value.to_string(),
        "hello",
        "roundtrip value must match"
    );
    // 乾淨 `:q` 離開。
    assert!(type_cmd(&mut h, "q"));
    // 再改一格：`:q` 拒絕並提示，不離開。
    let mut h2 = Harness::new(80, 20);
    h2.stage_save_target(path.clone());
    h2.press(KeyCode::Char('i'));
    type_str(&mut h2, "v2");
    h2.press(KeyCode::Esc);
    assert!(!type_cmd(&mut h2, "q"));
    assert_eq!(h2.state.mode(), Mode::Normal);
    assert!(h2.state.status().is_some_and(|s| s.contains(":w")));
    // `:wq` 存檔離開，落盤為新值。
    assert!(type_cmd(&mut h2, "wq"));
    let back2 = crate::io::load_workbook(&path).expect("wq must save");
    assert_eq!(back2.sheets[0].get(0, 0).value.to_string(), "v2");
    let _ = std::fs::remove_file(&path);
}

#[test]
fn colon_w_saves_an_extreme_bounding_box_without_a_reopen_warning() {
    // #113：A1+XFD1048576 的簿存檔成功；狀態列只有 `已存檔 <path>`，舊的
    // 「重新開啟可能耗盡記憶體」警告已隨串流 reader 移除（ADR-0025）。
    let mut h = Harness::new(80, 24);
    h.stage_cell(0, 0, ModelCell::from_input("near"));
    h.stage_cell(MAX_ROWS - 1, MAX_COLS - 1, ModelCell::from_input("far"));
    let path = tmp_path("extreme-bounding-box.xlsx");
    assert!(!type_cmd(&mut h, &format!("w {}", path.display())));
    assert!(path.exists(), "the extreme bounding box must save");
    assert!(
        !h.state.is_dirty(),
        "a successful save must update the baseline"
    );
    let expected = format!("已存檔 {}", path.display());
    assert_eq!(h.state.status(), Some(expected.as_str()));
    h.render();
    let rows = h.status_rows();
    assert!(
        rows[0].starts_with("[N][vim:on] Sheet1!A1 [1/1]  已存檔"),
        "other status fields must stay unchanged:\n{}",
        rows[0]
    );
    assert!(
        !rows[0].contains("[+]"),
        "saved document must not show the unsaved marker:\n{}",
        rows[0]
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn colon_w_keeps_the_exact_existing_status() {
    // 一般活頁簿存檔：狀態訊息逐字只有 `已存檔 <path>`。
    let mut h = Harness::new(200, 20);
    h.stage_cell(0, 0, ModelCell::from_input("near"));
    h.stage_cell(2, 2, ModelCell::from_input("=1+1"));
    let path = tmp_path("ordinary-save.xlsx");
    assert!(!type_cmd(&mut h, &format!("w {}", path.display())));
    let expected = format!("已存檔 {}", path.display());
    assert_eq!(h.state.status(), Some(expected.as_str()));
    h.render();
    let rows = h.status_rows();
    assert!(
        rows[0].starts_with("[N][vim:on] Sheet1!A1 [1/1]  "),
        "other status fields must stay unchanged:\n{}",
        rows[0]
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn colon_w_failed_save_keeps_the_error_status() {
    // 寫入失敗：錯誤照常顯示，工作簿不變。
    let mut h = Harness::new(200, 20);
    h.stage_cell(0, 0, ModelCell::from_input("near"));
    let path = tmp_path("no-such-dir").join("failed.xlsx");
    assert!(!type_cmd(&mut h, &format!("w {}", path.display())));
    let msg = h.state.status().expect("failed save must set status");
    assert!(
        msg.contains("寫入失敗"),
        "failed save must surface the error: {msg}"
    );
    assert_eq!(
        h.state.cell_text(0, 0),
        "near",
        "failed save must leave the workbook unchanged"
    );
    h.render();
    let rows = h.status_rows();
    assert!(
        rows[0].contains("寫入失敗"),
        "failure must render in the status row:\n{}",
        rows[0]
    );
}

#[test]
fn colon_help_lists_commands_in_status() {
    let mut h = Harness::new(80, 20);
    assert!(!type_cmd(&mut h, "help"));
    assert_eq!(h.state.mode(), Mode::Normal);
    let msg = h.state.status().unwrap_or_default().to_string();
    for want in [":w", ":e", ":q", ":wq", ":help", "set vim", "/", ":g="] {
        assert!(msg.contains(want), "help must mention {want}, got: {msg}");
    }
    assert!(
        msg.contains("使用範圍自動適寬"),
        "help must describe :g= scope, got: {msg}"
    );
    h.render();
    let text = h.buffer_text();
    let compact: String = text.chars().filter(|c| *c != ' ').collect();
    // #129：狀態列只截斷、不換行；80 欄看得到開頭的格式清單前段，
    // 完整命令清單已在 `state.status()` 斷言。
    assert!(
        compact.contains("xlsx/…/csv"),
        "help must render the format list in the status bar:\n{text}"
    );
}

// ---- 錯誤回報（狀態列與日誌） ----

#[test]
fn user_errors_surface_in_status_and_log() {
    // 錯誤一律 status bar 一行 + log 檔：壞公式、IO 失敗、命名違規。
    // 日誌沙箱持有專屬 `XDG_DATA_HOME`，並與其他讀日誌的測試互斥。
    let log = LogSandbox::new();
    let dir = log.dir().to_path_buf();
    let log_p = log.path();
    // 壞公式：`=1/0` 落格即 status + log。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "=1/0");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.cell_text(0, 0), "#DIV/0!");
    let msg = h.state.status().unwrap_or_default().to_string();
    assert!(
        msg.contains("公式錯誤") && msg.contains("#DIV/0!"),
        "bad formula must surface, got: {msg}"
    );
    h.render();
    let text = h.buffer_text();
    assert!(text.contains("#DIV/0!"), "grid must show #DIV/0!:\n{text}");
    // IO 失敗：`:w` 無檔名報錯。
    assert!(!type_cmd(&mut h, "w"));
    let msg2 = h.state.status().unwrap_or_default().to_string();
    assert!(
        msg2.contains("檔名"),
        "io failure must surface, got: {msg2}"
    );
    // IO 失敗：`:w` 到不可寫路徑亦報錯（失敗命令走狀態列，不呼叫私有 helper）。
    h.stage_save_target(dir.join("no-such-dir").join("x.xlsx"));
    assert!(!type_cmd(&mut h, "w"));
    let msg_io = h.state.status().unwrap_or_default();
    assert!(
        msg_io.contains("寫入失敗"),
        "io failure must surface, got: {msg_io}"
    );
    // 命名違規：空名/禁字元。
    h.state.add_sheet("");
    let msg3 = h.state.status().unwrap_or_default().to_string();
    assert!(msg3.contains("非法"), "bad name must surface, got: {msg3}");
    h.state.add_sheet("a/b");
    let msg4 = h.state.status().unwrap_or_default().to_string();
    assert!(msg4.contains("非法"), "bad name must surface, got: {msg4}");
    // 開檔解析失敗：狀態列只給一級訊息，calamine 細節只進 log（#91）。
    let corrupt = dir.join("corrupt.xlsx");
    std::fs::write(&corrupt, "this is not an xlsx").unwrap();
    let mut h_open = Harness::new(80, 20);
    assert!(!type_cmd(&mut h_open, &format!("e! {}", corrupt.display())));
    assert_eq!(
        h_open.state.status(),
        Some(format!("開啟失敗：{}：不是有效的活頁簿", corrupt.display()).as_str()),
        "parse failure must surface only the friendly message"
    );
    // log 檔含三類錯誤各一行以上。
    let log_text = std::fs::read_to_string(&log_p).unwrap_or_default();
    assert!(
        log_text.contains("#DIV/0!"),
        "log must contain bad formula, got:\n{log_text}"
    );
    assert!(
        log_text.contains("檔名") || log_text.contains("失敗"),
        "log must contain io failure, got:\n{log_text}"
    );
    assert!(
        log_text.contains("非法"),
        "log must contain bad name, got:\n{log_text}"
    );
    assert!(
        log_text.lines().any(|line| line.contains("開啟失敗")
            && !line.contains("不是有效的活頁簿")
            && !line.ends_with('：')),
        "log must keep the backend detail for parse failures, got:\n{log_text}"
    );
    // #98：CSV 讀取失敗的友善訊息只上狀態列；底層細節（byte offset／magic）
    // 只進 log。
    let bad_encoding = dir.join("bad-encoding.csv");
    std::fs::write(&bad_encoding, b"ok,\xff\n").unwrap();
    let mut h_encoding = Harness::new(80, 20);
    assert!(!type_cmd(
        &mut h_encoding,
        &format!("e! {}", bad_encoding.display())
    ));
    assert_eq!(
        h_encoding.state.status(),
        Some(format!("開啟失敗：{}：不是 UTF-8 文字", bad_encoding.display()).as_str()),
        "csv encoding failure must surface only the friendly message"
    );
    let disguised = dir.join("disguised.csv");
    std::fs::write(&disguised, b"PK\x03\x04rest").unwrap();
    let mut h_disguised = Harness::new(80, 20);
    assert!(!type_cmd(
        &mut h_disguised,
        &format!("e! {}", disguised.display())
    ));
    assert_eq!(
        h_disguised.state.status(),
        Some(
            format!(
                "開啟失敗：{}：內容不是 CSV（副檔名與內容不符？）",
                disguised.display()
            )
            .as_str()
        ),
        "binary csv failure must surface only the friendly message"
    );
    // #138：明確指定 big5 但含非法 Big5 位元組——狀態列說 `不是 big5 文字`，
    // 近似 byte offset 只進 log。
    let bad_big5 = dir.join("bad-big5.csv");
    std::fs::write(&bad_big5, b"ok,\xff\n").unwrap();
    let mut h_big5 = Harness::new(80, 20);
    assert!(!type_cmd(
        &mut h_big5,
        &format!("e! ++enc=big5 {}", bad_big5.display())
    ));
    assert_eq!(
        h_big5.state.status(),
        Some(format!("開啟失敗：{}：不是 big5 文字", bad_big5.display()).as_str()),
        "a Big5 decode failure must name the selected encoding"
    );
    // #141：UTF-8 解不開且六個候選全部淘汰——狀態列只說「無法辨識編碼」，
    // 評分摘要（UTF-8 錯誤序列數）只進 log。
    let unidentified = dir.join("unidentified.csv");
    let (greek, _, unmappable) =
        encoding_rs::ISO_8859_7.encode("Πελάτης,Πόλη,Ποσό\nΓιώργος,Αθήνα,12500\n");
    assert!(!unmappable, "Greek fixture must be ISO-8859-7 encodable");
    std::fs::write(&unidentified, &greek).unwrap();
    let mut h_unidentified = Harness::new(80, 20);
    assert!(!type_cmd(
        &mut h_unidentified,
        &format!("e! {}", unidentified.display())
    ));
    assert_eq!(
        h_unidentified.state.status(),
        Some(
            format!(
                "開啟失敗：{}：無法辨識編碼（請用 --encoding 指定）",
                unidentified.display()
            )
            .as_str()
        ),
        "an unidentified encoding must surface only the friendly message"
    );
    // #142：UTF-16 BOM 與 NUL 的細節（BOM 種類、NUL 位置）只進 log；狀態列
    // 只有一級訊息，且不出現「byte」。
    let utf16_bom = dir.join("utf16-bom.csv");
    std::fs::write(&utf16_bom, b"\xFF\xFEh\x00i\x00\n\x00").unwrap();
    let mut h_utf16 = Harness::new(80, 20);
    assert!(!type_cmd(
        &mut h_utf16,
        &format!("e! {}", utf16_bom.display())
    ));
    assert_eq!(
        h_utf16.state.status(),
        Some(
            format!(
                "開啟失敗：{}：不支援 UTF-16（請另存 UTF-8 CSV）",
                utf16_bom.display()
            )
            .as_str()
        ),
        "a UTF-16 BOM failure must surface only the friendly message"
    );
    let nul_csv = dir.join("nul.csv");
    std::fs::write(&nul_csv, b"a,b\nc,\x00\n").unwrap();
    let mut h_nul = Harness::new(80, 20);
    assert!(!type_cmd(&mut h_nul, &format!("e! {}", nul_csv.display())));
    assert_eq!(
        h_nul.state.status(),
        Some(
            format!(
                "開啟失敗：{}：內容不是 CSV（含 NUL 位元組）",
                nul_csv.display()
            )
            .as_str()
        ),
        "a NUL failure must surface only the friendly message"
    );
    let log_text = std::fs::read_to_string(&log_p).unwrap_or_default();
    let bad_encoding_text = bad_encoding.display().to_string();
    let disguised_text = disguised.display().to_string();
    let bad_big5_text = bad_big5.display().to_string();
    let utf16_bom_text = utf16_bom.display().to_string();
    let nul_text = nul_csv.display().to_string();
    let unidentified_text = unidentified.display().to_string();
    assert!(
        log_text.lines().any(|line| line.contains("開啟失敗")
            && line.contains(&utf16_bom_text)
            && line.contains("UTF-16LE BOM")
            && !line.contains("不支援 UTF-16")),
        "log must keep the UTF-16 BOM detail, got:\n{log_text}"
    );
    assert!(
        log_text.lines().any(|line| line.contains("開啟失敗")
            && line.contains(&nul_text)
            && line.contains("byte 6")
            && !line.contains("內容不是 CSV")),
        "log must keep the NUL offset, got:\n{log_text}"
    );
    assert!(
        log_text.lines().any(|line| line.contains("開啟失敗")
            && line.contains(&bad_encoding_text)
            && line.contains("byte 3")
            && !line.contains("僅支援")),
        "log must keep the csv byte offset, got:\n{log_text}"
    );
    assert!(
        log_text.lines().any(|line| line.contains("開啟失敗")
            && line.contains(&bad_big5_text)
            && line.contains("不是 big5 文字（byte 3）")),
        "log must keep the Big5 byte offset, got:\n{log_text}"
    );
    assert!(
        log_text.lines().any(|line| line.contains("開啟失敗")
            && line.contains(&disguised_text)
            && line.contains("ZIP")),
        "log must keep the csv magic detail, got:\n{log_text}"
    );
    assert!(
        log_text.lines().any(|line| line.contains("開啟失敗")
            && line.contains(&unidentified_text)
            && line.contains("UTF-8 錯誤序列")
            && !line.contains("無法辨識編碼")),
        "log must keep the detection summary, got:\n{log_text}"
    );
    // #125：密碼保護是一級訊息；讀取器細節（`Password`）只進 log。
    let password = committed_fixture("errors/password_protected.xlsx");
    let mut h_password = Harness::new(80, 20);
    assert!(!type_cmd(
        &mut h_password,
        &format!("e! {}", password.display())
    ));
    assert_eq!(
        h_password.state.status(),
        Some(format!("開啟失敗：{}：檔案有密碼保護，無法開啟", password.display()).as_str()),
        "password failure must surface only the friendly message"
    );
    let log_text = std::fs::read_to_string(&log_p).unwrap_or_default();
    let password_text = password.display().to_string();
    assert!(
        log_text.lines().any(|line| line.contains("開啟失敗")
            && line.contains(&password_text)
            && line.contains("Password")
            && !line.contains("檔案有密碼保護")),
        "log must keep the password detail, got:\n{log_text}"
    );
    // #125：mismatch 的檔首 magic 與通用失敗的 reader 原文都只進 log。
    let ole_named_xlsx = dir.join("ole-named.xlsx");
    std::fs::write(&ole_named_xlsx, b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1rest").unwrap();
    let mut h_ole = Harness::new(80, 20);
    assert!(!type_cmd(
        &mut h_ole,
        &format!("e! {}", ole_named_xlsx.display())
    ));
    assert_eq!(
        h_ole.state.status(),
        Some(
            format!(
                "開啟失敗：{}：內容不是 xlsx（副檔名與內容不符？）",
                ole_named_xlsx.display()
            )
            .as_str()
        ),
        "container mismatch must surface only the friendly message"
    );
    let text_named_xlsx = dir.join("text-named.xlsx");
    std::fs::write(&text_named_xlsx, "not a workbook").unwrap();
    let mut h_text = Harness::new(80, 20);
    assert!(!type_cmd(
        &mut h_text,
        &format!("e! {}", text_named_xlsx.display())
    ));
    assert_eq!(
        h_text.state.status(),
        Some(format!("開啟失敗：{}：不是有效的活頁簿", text_named_xlsx.display()).as_str()),
        "a text head must not be treated as a container mismatch"
    );
    let log_text = std::fs::read_to_string(&log_p).unwrap_or_default();
    let ole_named_text = ole_named_xlsx.display().to_string();
    let text_named_text = text_named_xlsx.display().to_string();
    assert!(
        log_text.lines().any(|line| line.contains("開啟失敗")
            && line.contains(&ole_named_text)
            && line.contains("OLE")
            && line.contains("Zip")
            && !line.contains("副檔名與內容不符")),
        "log must keep the mismatch head and reader detail, got:\n{log_text}"
    );
    assert!(
        log_text.lines().any(|line| line.contains("開啟失敗")
            && line.contains(&text_named_text)
            && !line.contains("不是有效的活頁簿")
            && !line.ends_with('：')),
        "log must keep the generic reader detail, got:\n{log_text}"
    );
    // 狀態列渲染含錯誤（一行）。
    h.render();
    let rendered = h.buffer_text();
    let compact: String = rendered.chars().filter(|c| *c != ' ').collect();
    assert!(
        compact.contains("非法"),
        "status bar must render error:\n{rendered}"
    );
    // 結構調整 skipped：狀態列尾註 + log 一行。
    put_cell(&mut h, 0, 1, "=SUMIF(A:A,A1,B:B)");
    h.state.insert_row_at(0);
    let msg_skip = h.state.status().unwrap_or_default().to_string();
    assert!(
        msg_skip.contains("未改寫") && msg_skip.contains('1'),
        "skipped 須上狀態列，實得 {msg_skip}"
    );
    let log_text = std::fs::read_to_string(&log_p).unwrap_or_default();
    assert!(
        log_text.contains("WARN") && log_text.contains("1 條公式無法解析"),
        "skipped 須寫 log，got:\n{log_text}"
    );
}

// ---- CSV 寫回（#166） ----

#[test]
fn colon_w_writes_csv_values_and_reopens_with_the_same_types() {
    // #166 驗收（Seam 1）：讀 data.csv → 改 → `:w` 覆寫原檔；數字／日期／
    // 布林／文字重開後值一致；狀態列 `已存檔 <path>`。
    use crate::model::Value;
    let path = write_csv_fixture("values.csv", "text,42\ntrue,2024-01-02\n");
    let mut h = Harness::new(200, 24);
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));
    assert_eq!(
        h.state.value(0, 1),
        Value::Number(42.0),
        "setup: numbers classify on open"
    );

    edit_commit(&mut h, 0, 0, "changed");
    assert!(!type_cmd(&mut h, "w"));
    assert_eq!(
        h.state.status(),
        Some(format!("已存檔 {}", path.display()).as_str())
    );
    assert_eq!(
        std::fs::read(&path).expect("read saved csv"),
        b"changed,42\nTRUE,2024-01-02\n"
    );

    let back = crate::io::load_workbook(&path).expect("saved csv must reopen");
    assert_eq!(
        back.sheets[0].get(0, 0).value,
        Value::Text("changed".to_string())
    );
    assert_eq!(back.sheets[0].get(0, 1).value, Value::Number(42.0));
    assert_eq!(back.sheets[0].get(1, 0).value, Value::Bool(true));
    assert_eq!(
        back.sheets[0].get(1, 1).value,
        Value::Date("2024-01-02".to_string())
    );
    cleanup_csv_fixture(&path);
}

#[test]
fn colon_w_csv_keeps_the_source_encoding_bom_and_line_endings() {
    // #166 驗收（Seam 1）：寫出慣例沿用來源檔——Big5＋CRLF 寫回仍是 Big5、
    // 仍是 CRLF、仍帶原本的 BOM 狀態；UTF-8 無 BOM 不會長出 BOM。
    let big5_text = "姓名,備註\r\n小明,ok\r\n";
    let big5 = encoding_rs::BIG5.encode(big5_text).0.into_owned();
    let path = write_csv_fixture("big5.csv", &big5);
    let mut h = Harness::new(200, 24);
    assert!(!type_cmd(
        &mut h,
        &format!("e ++enc=big5 {}", path.display())
    ));
    edit_commit(&mut h, 1, 1, "台北");
    assert!(!type_cmd(&mut h, "w"));
    assert_eq!(
        std::fs::read(&path).expect("read saved big5 csv"),
        encoding_rs::BIG5
            .encode("姓名,備註\r\n小明,台北\r\n")
            .0
            .into_owned()
    );
    cleanup_csv_fixture(&path);

    let utf8 = write_csv_fixture("utf8.csv", b"a,b\n1,2\n");
    let mut h = Harness::new(200, 24);
    assert!(!type_cmd(&mut h, &format!("e {}", utf8.display())));
    edit_commit(&mut h, 0, 0, "x");
    assert!(!type_cmd(&mut h, "w"));
    assert_eq!(
        std::fs::read(&utf8).expect("read saved utf8 csv"),
        b"x,b\n1,2\n",
        "a BOM-less source must not grow a BOM"
    );
    cleanup_csv_fixture(&utf8);
}

#[test]
fn colon_w_encoding_override_is_csv_only_and_becomes_the_document_encoding() {
    // #166 驗收（Seam 1）：`:w ++enc=` 省略路徑時寫回目前存檔目標；來源
    // 編碼表示不了某字元時拒絕並指出編碼與格位址、磁碟不變；成功後成為
    // 文件的編碼；用在 `.xlsx` 目標時拒絕。
    let path = write_csv_fixture("override.csv", "name\nok\n");
    let before = std::fs::read(&path).expect("read csv before");
    let mut h = Harness::new(200, 24);
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));

    edit_commit(&mut h, 0, 0, "😀");
    assert!(!type_cmd(&mut h, "w ++enc=big5"));
    assert_eq!(h.state.status(), Some("big5 無法表示 A1 的字元"));
    assert_eq!(
        std::fs::read(&path).expect("read csv after refusal"),
        before,
        "a refused encoding must leave the file untouched"
    );
    assert_eq!(h.state.save_target(), Some(path.as_path()));

    assert!(!type_cmd(&mut h, "w ++enc=utf-8"));
    assert_eq!(
        h.state.status(),
        Some(format!("已存檔 {}", path.display()).as_str())
    );
    assert_eq!(
        std::fs::read(&path).expect("read utf-8 csv"),
        "😀\nok\n".as_bytes()
    );

    // 成功後編碼成為文件的；下一次無參數 `:w` 沿用 big5。
    edit_commit(&mut h, 0, 0, "高雄");
    assert!(!type_cmd(&mut h, "w ++enc=big5"));
    edit_commit(&mut h, 0, 0, "台北");
    assert!(!type_cmd(&mut h, "w"));
    let bytes = std::fs::read(&path).expect("read big5 csv");
    assert_eq!(
        encoding_rs::BIG5
            .decode_without_bom_handling_and_without_replacement(&bytes)
            .expect("the document must keep big5"),
        "台北\nok\n"
    );

    // `.xlsx` 目標：`++enc` 不適用，拒絕且不寫檔。
    let out = path.parent().expect("fixture dir").join("out.xlsx");
    assert!(!type_cmd(
        &mut h,
        &format!("w ++enc=big5 {}", out.display())
    ));
    assert_eq!(h.state.status(), Some("編碼只適用於 CSV 檔"));
    assert!(!out.exists(), "an xlsx target must not be written");
    // 未知編碼與缺名稱都是用法錯誤。
    assert!(!type_cmd(&mut h, "w ++enc=koi8-r"));
    assert_eq!(h.state.status(), Some("不支援的編碼：koi8-r"));
    assert!(!type_cmd(&mut h, "w ++enc="));
    assert_eq!(h.state.status(), Some("用法：:w [++enc=<編碼>] [路徑]"));
    cleanup_csv_fixture(&path);
}

#[test]
fn colon_w_csv_warns_only_when_the_write_loses_formulas_or_sheets() {
    // #166 驗收（Seam 1）：CSV 損失揭露只在這次寫出真的會丟東西時出現（公式或
    // 多表），先揭露、再 `:w` 才寫；目標被拒不得消耗揭露。
    let dir = TempDir::new("csv-warning");
    let out = dir.join("plain.csv");
    let mut h = Harness::new(200, 24);
    put_cell(&mut h, 0, 0, "plain");
    assert!(!type_cmd(&mut h, &format!("w {}", out.display())));
    assert_eq!(
        h.state.status(),
        Some(format!("已存檔 {}", out.display()).as_str()),
        "a lossless CSV save must not warn"
    );
    assert_eq!(std::fs::read(&out).expect("read plain csv"), b"plain\n");

    // 公式：值取代公式；第一次只揭露、不寫。
    edit_commit(&mut h, 1, 0, "=1+1");
    let formula_out = dir.join("formula.csv");
    assert!(!type_cmd(&mut h, &format!("w {}", formula_out.display())));
    assert_eq!(
        h.state.status(),
        Some("CSV 只寫值，公式會變成值。再 :w 確認")
    );
    assert!(!formula_out.exists(), "the warning must not write");
    assert!(!type_cmd(&mut h, &format!("w {}", formula_out.display())));
    assert_eq!(
        h.state.status(),
        Some(format!("已存檔 {}", formula_out.display()).as_str())
    );
    let bytes = std::fs::read(&formula_out).expect("read formula csv");
    assert_eq!(
        bytes, b"plain\n2\n",
        "the formula writes its computed value"
    );
    assert!(
        !String::from_utf8_lossy(&bytes).contains('='),
        "CSV never writes formula text"
    );

    // 多表：只寫作用中工作表；組合揭露用同一句。
    assert!(!type_cmd(&mut h, "sheetnew Extra"));
    assert_eq!(h.state.active_sheet(), 1);
    let sheets_out = dir.join("sheets.csv");
    assert!(!type_cmd(&mut h, &format!("w {}", sheets_out.display())));
    assert_eq!(
        h.state.status(),
        Some("CSV 只寫作用中工作表，其餘 1 張不存。再 :w 確認")
    );
    assert!(!sheets_out.exists());
    assert!(!type_cmd(&mut h, &format!("w {}", sheets_out.display())));
    assert_eq!(std::fs::read(&sheets_out).expect("read sheets csv"), b"");

    // 兩者同時：組合句；被拒的目標不消耗揭露。
    edit_commit(&mut h, 0, 0, "=2+2");
    let both_out = dir.join("both.csv");
    let rejected = dir.join("refused.txt");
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
    assert!(!type_cmd(&mut h, &format!("w {}", both_out.display())));
    assert_eq!(
        h.state.status(),
        Some("CSV 只寫作用中工作表，其餘 1 張不存；只寫值，公式會變成值。再 :w 確認")
    );
    assert!(!both_out.exists());
    assert!(!type_cmd(&mut h, &format!("w {}", both_out.display())));
    assert_eq!(std::fs::read(&both_out).expect("read both csv"), b"4\n");
}

// ---- CSV 合併損失類別（#169） ----

/// 以 rust_xlsxwriter 產生 CSV 損失揭露分類 fixture（不依賴本功能的 writer）。
///
/// 每張表一個 `(merge, formula)`：`merge` 是 A1:C1 合併、`formula` 是 A2
/// 公式；其餘放一格文字。第一張表是作用中工作表。
fn write_csv_disclosure_fixture(
    dir: &TempDir,
    name: &str,
    sheets: &[(bool, bool)],
) -> std::path::PathBuf {
    use rust_xlsxwriter::{Format, Formula as XlsxFormula, Workbook as XlsxWorkbook};
    let path = dir.join(name);
    let mut wb = XlsxWorkbook::new();
    for (index, &(merge, formula)) in sheets.iter().enumerate() {
        let ws = wb.add_worksheet();
        ws.set_name(format!("Sheet{}", index + 1))
            .expect("sheet name");
        if formula {
            ws.write_formula(1, 0, XlsxFormula::new("=1+1").set_result("2"))
                .expect("fixture formula");
        } else {
            ws.write_string(1, 0, "plain").expect("fixture cell");
        }
        if merge {
            ws.merge_range(0, 0, 0, 2, "title", &Format::new())
                .expect("fixture merge");
        }
    }
    wb.save(&path).expect("save csv-warning fixture");
    path
}

#[test]
fn colon_w_csv_warns_about_merges_only_on_the_active_sheet() {
    // #169 / US50–51：CSV 不承載合併；只有作用中工作表有合併時才多「不保留
    // 合併」，且與公式／多表依實際損失組合。沒有合併時字串與 #166 逐字相同。
    const MERGE_ONLY: &str = "CSV 不保留合併。再 :w 確認";
    const MERGE_FORMULA: &str = "CSV 只寫值，公式會變成值；不保留合併。再 :w 確認";
    const ALL_THREE: &str = "CSV 只寫作用中工作表的值；其餘 1 張、公式與合併不存。再 :w 確認";
    const SHEETS_ONLY: &str = "CSV 只寫作用中工作表，其餘 1 張不存。再 :w 確認";
    const FORMULA_SHEETS: &str =
        "CSV 只寫作用中工作表，其餘 1 張不存；只寫值，公式會變成值。再 :w 確認";
    const SHEETS_MERGE: &str = "CSV 只寫作用中工作表，其餘 1 張不存；不保留合併。再 :w 確認";
    let dir = TempDir::new("csv-merge-warning");

    // 單表、只有合併。
    let merge_only = write_csv_disclosure_fixture(&dir, "merge-only.xlsx", &[(true, false)]);
    let mut h = Harness::new(240, 24);
    assert!(!type_cmd(&mut h, &format!("e {}", merge_only.display())));
    let out = dir.join("merge-only.csv");
    assert!(!type_cmd(&mut h, &format!("w {}", out.display())));
    assert_eq!(h.state.status(), Some(MERGE_ONLY));
    assert!(!out.exists(), "the merge warning must not write");
    assert!(!type_cmd(&mut h, &format!("w {}", out.display())));
    assert_eq!(
        h.state.status(),
        Some(format!("已存檔 {}", out.display()).as_str())
    );

    // 單表、合併＋公式。
    let merge_formula = write_csv_disclosure_fixture(&dir, "merge-formula.xlsx", &[(true, true)]);
    let mut h = Harness::new(240, 24);
    assert!(!type_cmd(&mut h, &format!("e {}", merge_formula.display())));
    let out = dir.join("merge-formula.csv");
    assert!(!type_cmd(&mut h, &format!("w {}", out.display())));
    assert_eq!(h.state.status(), Some(MERGE_FORMULA));
    assert!(!type_cmd(&mut h, &format!("w {}", out.display())));

    // 兩表、作用中＝合併＋公式：三類別。
    let all = write_csv_disclosure_fixture(&dir, "merge-all.xlsx", &[(true, true), (false, false)]);
    let mut h = Harness::new(240, 24);
    assert!(!type_cmd(&mut h, &format!("e {}", all.display())));
    let out = dir.join("all-three.csv");
    assert!(!type_cmd(&mut h, &format!("w {}", out.display())));
    assert_eq!(h.state.status(), Some(ALL_THREE));
    assert!(!type_cmd(&mut h, &format!("w {}", out.display())));

    // 切到沒有合併的另一張表：只剩多表類別，字串與 #166 相同。工作表
    // 切換不換內容世代（#182 的取捨），所以改一格內容讓揭露重新計算。
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('t'));
    assert_eq!(h.state.active_sheet(), 1);
    edit_commit(&mut h, 2, 0, "note");
    let out = dir.join("other-sheet.csv");
    assert!(!type_cmd(&mut h, &format!("w {}", out.display())));
    assert_eq!(h.state.status(), Some(SHEETS_ONLY));
    assert!(!type_cmd(&mut h, &format!("w {}", out.display())));

    // 在沒有合併的表加公式：公式＋多表（無合併）。
    edit_commit(&mut h, 0, 0, "=2+2");
    let out = dir.join("formula-sheets.csv");
    assert!(!type_cmd(&mut h, &format!("w {}", out.display())));
    assert_eq!(h.state.status(), Some(FORMULA_SHEETS));
    assert!(!type_cmd(&mut h, &format!("w {}", out.display())));

    // 回到有合併的第一張表、把公式改成文字：多表＋合併（無公式）。
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('t'));
    assert_eq!(h.state.active_sheet(), 0);
    edit_commit(&mut h, 1, 0, "plain");
    let out = dir.join("sheets-merge.csv");
    assert!(!type_cmd(&mut h, &format!("w {}", out.display())));
    assert_eq!(h.state.status(), Some(SHEETS_MERGE));
    assert!(!type_cmd(&mut h, &format!("w {}", out.display())));
}

#[test]
fn xlsx_and_csv_disclosures_do_not_display_or_consume_each_other() {
    // #169 / US52：CSV 目標不顯示也不消耗 xlsx 來源存檔揭露；xlsx 目標不顯示
    // 也不消耗 CSV 的「再 :w 確認」。
    const KEEP: &str = "存檔保留值、公式與合併；樣式、圖表、隱藏工作表不保留。再 :w 確認";
    const CSV_ALL: &str = "CSV 只寫作用中工作表的值；其餘 1 張、公式與合併不存。再 :w 確認";
    let dir = TempDir::new("warning-non-interference");
    let source = write_csv_disclosure_fixture(&dir, "all.xlsx", &[(true, true), (false, false)]);
    let mut h = Harness::new(240, 24);
    assert!(!type_cmd(&mut h, &format!("e {}", source.display())));
    assert!(h.state.source_disclosure_pending());

    // CSV 目標：只顯示 CSV 損失揭露，不動 xlsx 來源存檔揭露。
    let csv = dir.join("out.csv");
    assert!(!type_cmd(&mut h, &format!("w {}", csv.display())));
    assert_eq!(h.state.status(), Some(CSV_ALL));
    assert!(
        h.state.source_disclosure_pending(),
        "the CSV warning must not consume the xlsx rebuild warning"
    );

    // xlsx 目標：只顯示來源存檔揭露，不顯示 CSV 損失揭露、也不消耗它的確認。
    let xlsx = dir.join("out.xlsx");
    assert!(!type_cmd(&mut h, &format!("w {}", xlsx.display())));
    assert_eq!(h.state.status(), Some(KEEP));
    assert!(!xlsx.exists());
    assert!(!type_cmd(&mut h, &format!("w {}", xlsx.display())));
    assert_eq!(
        h.state.status(),
        Some(format!("已存檔 {}", xlsx.display()).as_str())
    );

    // 回到 CSV：先前顯示過的確認還在，直接寫、不再揭露。
    assert!(!type_cmd(&mut h, &format!("w {}", csv.display())));
    assert_eq!(
        h.state.status(),
        Some(format!("已存檔 {}", csv.display()).as_str())
    );
    assert!(csv.exists());
}

#[test]
fn a_refused_target_consumes_neither_disclosure() {
    // #169：目標被拒在兩條揭露路徑之前判定，不消耗任何一次揭露。
    const CSV_ALL: &str = "CSV 只寫作用中工作表的值；其餘 1 張、公式與合併不存。再 :w 確認";
    let dir = TempDir::new("warning-refused-target");
    let source = write_csv_disclosure_fixture(&dir, "all.xlsx", &[(true, true), (false, false)]);
    let mut h = Harness::new(240, 24);
    assert!(!type_cmd(&mut h, &format!("e {}", source.display())));
    assert!(h.state.source_disclosure_pending());

    let refused = dir.join("refused.txt");
    assert!(!type_cmd(&mut h, &format!("w {}", refused.display())));
    assert_eq!(
        h.state.status(),
        Some(
            format!(
                "{}：{}",
                crate::format::SAVE_TARGET_REASON,
                refused.display()
            )
            .as_str()
        )
    );
    assert!(!refused.exists());
    assert!(
        h.state.source_disclosure_pending(),
        "a refused target must not consume the rebuild warning"
    );

    // CSV 損失揭露照樣先顯示；顯示後的確認也不因被拒目標而消失。
    let csv = dir.join("out.csv");
    assert!(!type_cmd(&mut h, &format!("w {}", csv.display())));
    assert_eq!(h.state.status(), Some(CSV_ALL));
    assert!(!type_cmd(&mut h, &format!("w {}", refused.display())));
    assert!(!csv.exists(), "the warning must not write the CSV");
    assert!(!type_cmd(&mut h, &format!("w {}", csv.display())));
    assert_eq!(
        h.state.status(),
        Some(format!("已存檔 {}", csv.display()).as_str())
    );
}

#[test]
fn colon_w_csv_from_a_two_sheet_xlsx_writes_only_the_active_sheet_values() {
    // #166 驗收（Seam 1）：xlsx（2 表＋公式）`:w out.csv` 第一次只揭露、
    // 不寫檔；第二次寫作用中工作表的值，輸出只有一表、無公式。
    use crate::model::{Cell, Formula, Value, Workbook};
    let dir = TempDir::new("csv-from-xlsx");
    let source = dir.join("book.xlsx");
    let mut wb = Workbook::new();
    wb.sheets[0].set(0, 0, Cell::from_input("top")).unwrap();
    wb.sheets[0]
        .set(
            0,
            1,
            Cell {
                formula: Some(Formula::new("=1+1")),
                value: Value::Number(2.0),
            },
        )
        .unwrap();
    let second = wb.add_sheet("second").expect("add a second sheet");
    wb.sheets[second]
        .set(0, 0, Cell::from_input("other"))
        .unwrap();
    crate::io::save_workbook(&wb, &source).expect("write the xlsx fixture");

    let mut h = Harness::new(200, 24);
    assert!(!type_cmd(&mut h, &format!("e {}", source.display())));
    assert_eq!(h.state.sheet_count(), 2);
    let out = dir.join("out.csv");
    assert!(!type_cmd(&mut h, &format!("w {}", out.display())));
    assert_eq!(
        h.state.status(),
        Some("CSV 只寫作用中工作表，其餘 1 張不存；只寫值，公式會變成值。再 :w 確認")
    );
    assert!(!out.exists(), "the first :w must not write the CSV");

    assert!(!type_cmd(&mut h, &format!("w {}", out.display())));
    assert_eq!(
        h.state.status(),
        Some(format!("已存檔 {}", out.display()).as_str())
    );
    let bytes = std::fs::read(&out).expect("read the exported CSV");
    assert_eq!(
        bytes, b"top,2\n",
        "only the active sheet's values are written"
    );
    assert!(
        !String::from_utf8_lossy(&bytes).contains('='),
        "the CSV must not carry formula text"
    );

    let back = crate::io::load_workbook(&out).expect("the exported CSV must reopen");
    assert_eq!(back.sheet_count(), 1, "CSV carries exactly one sheet");
    assert_eq!(back.sheets[0].name, "out");
    assert_eq!(
        back.sheets[0].get(0, 0).value,
        Value::Text("top".to_string())
    );
    assert_eq!(back.sheets[0].get(0, 1).value, Value::Number(2.0));
    assert_eq!(back.sheets[0].get(0, 1).formula, None);
}

#[test]
fn csv_save_does_not_consume_an_xlsx_source_disclosure() {
    // #165、#166：CSV 寫出不重建來源，不能吃掉之後 `.xlsx` 存檔的一次性
    // 來源存檔揭露（重建版）。
    use crate::model::{Cell, Workbook};
    let dir = TempDir::new("csv-keeps-rebuild-warning");
    let source = dir.join("book.xlsx");
    let mut wb = Workbook::new();
    wb.sheets[0]
        .set(0, 0, Cell::from_input("value"))
        .expect("in-bounds cell");
    crate::io::save_workbook(&wb, &source).expect("write the xlsx fixture");

    let mut h = Harness::new(160, 24);
    assert!(!type_cmd(&mut h, &format!("e {}", source.display())));
    assert!(h.state.source_disclosure_pending());
    let out_csv = dir.join("out.csv");
    assert!(!type_cmd(&mut h, &format!("w {}", out_csv.display())));
    assert_eq!(
        h.state.status(),
        Some(format!("已存檔 {}", out_csv.display()).as_str())
    );
    assert!(
        h.state.source_disclosure_pending(),
        "a CSV save must leave the xlsx rebuild warning pending"
    );

    let out_xlsx = dir.join("out.xlsx");
    type_cmd_warns_source_disclosure(&mut h, &format!("w {}", out_xlsx.display()));
    assert!(!out_xlsx.exists(), "the rebuild warning must not write");
    assert!(!type_cmd(&mut h, &format!("w {}", out_xlsx.display())));
    assert_eq!(
        h.state.status(),
        Some(format!("已存檔 {}", out_xlsx.display()).as_str())
    );
    assert!(!h.state.source_disclosure_pending());
}

#[test]
fn csv_new_document_saves_with_the_default_convention() {
    // #166：新檔 CSV 用 UTF-8 無 BOM、LF；`:new data.csv` 之後 `:w` 直接寫。
    let dir = TempDir::new("csv-new-default");
    let path = dir.join("data.csv");
    let mut h = Harness::new(160, 24);
    assert!(!type_cmd(&mut h, &format!("new {}", path.display())));
    put_cell(&mut h, 0, 0, "姓名");
    put_cell(&mut h, 1, 0, "小明");
    assert!(!type_cmd(&mut h, "w"));
    let bytes = std::fs::read(&path).expect("read new csv");
    assert_eq!(bytes, "姓名\n小明\n".as_bytes());
    assert!(
        !bytes.starts_with(b"\xEF\xBB\xBF"),
        "a new CSV must not grow a BOM"
    );
}
