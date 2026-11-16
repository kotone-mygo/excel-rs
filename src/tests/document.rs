//! 文件（`Document`）的存檔揭露行為（#185）：只經 [`Harness`] 送命令與按鍵，
//! 斷言可觀察的狀態與磁碟結果，不碰私有欄位或 helper。
//!
//! 兩種作用域：來源的事實（重建會丟掉讀取器沒帶進來的東西）每份文件只揭露
//! 一次；內容的事實（CSV 只寫作用中工作表、公式變值、不保留合併）以
//! `(內容世代, 作用中工作表)` 為鍵，內容或工作表一變就重新揭露。

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crossterm::event::KeyCode;

use crate::model::{Cell as ModelCell, Workbook};
use crate::test_support::{Harness, TempDir, edit_commit, type_cmd, type_cmd_warns_rebuild};

/// 只有公式會丟的 CSV 揭露（逐字釘住使用者看到的句子）。
const CSV_FORMULAS: &str = "CSV 只寫值，公式會變成值。再 :w 確認";

/// 兩張表、作用中表有公式時的 CSV 揭露（逐字）。
const CSV_SHEETS_FORMULAS: &str =
    "CSV 只寫作用中工作表，其餘 1 張不存；只寫值，公式會變成值。再 :w 確認";

/// `已存檔 <路徑>`（存檔成功的逐字狀態列）。
fn saved(path: &Path) -> String {
    format!("已存檔 {}", path.display())
}

/// 寫一份單表、A1 為指定格的 xlsx fixture。
fn write_xlsx(dir: &TempDir, name: &str, cell: ModelCell) -> PathBuf {
    let mut workbook = Workbook::new();
    workbook.sheets[0]
        .set(0, 0, cell)
        .expect("fixture cell is in bounds");
    let path = dir.join(name);
    crate::io::save_workbook(&workbook, &path).expect("write xlsx fixture");
    path
}

#[test]
fn csv_loss_is_disclosed_again_after_the_content_changes() {
    // #185（a）：舊 bug 是「警告過一次」的旗標不隨內容重算——`:w` 警告後改
    // 內容，第二次 `:w` 直接寫出從未揭露的損失。
    let dir = TempDir::new("document-csv-revision");
    let mut h = Harness::new(200, 24);
    edit_commit(&mut h, 0, 0, "=1+1");
    let out = dir.join("book.csv");

    // 第一次：只揭露、不寫。
    assert!(!type_cmd(&mut h, &format!("w {}", out.display())));
    assert_eq!(h.state.status(), Some(CSV_FORMULAS));
    assert!(!out.exists(), "the disclosure must not write the CSV");

    // 內容變了（還沒寫過）：舊揭露不代表這份內容，必須重新揭露且不寫。
    edit_commit(&mut h, 0, 0, "=2+2");
    assert!(h.state.is_dirty());
    assert!(!type_cmd(&mut h, &format!("w {}", out.display())));
    assert_eq!(
        h.state.status(),
        Some(CSV_FORMULAS),
        "changed content must be disclosed again"
    );
    assert!(
        !out.exists(),
        "the re-disclosure must not write the changed content"
    );

    // 再下一次才寫出新的內容。
    assert!(!type_cmd(&mut h, &format!("w {}", out.display())));
    assert_eq!(h.state.status(), Some(saved(&out).as_str()));
    assert_eq!(std::fs::read(&out).expect("read csv"), b"4\n");
}

#[test]
fn csv_loss_is_disclosed_again_after_the_active_sheet_changes() {
    // 工作表切換不換內容世代，但損失是對「將被寫出的那張表」算的；鍵只含
    // 世代就會靜默寫出一張從未被揭露損失的表。
    let dir = TempDir::new("document-csv-sheet");
    let mut h = Harness::new(200, 24);
    edit_commit(&mut h, 0, 0, "=1+1");
    assert!(!type_cmd(&mut h, "sheetnew Extra"));
    assert_eq!(h.state.active_sheet(), 1);
    edit_commit(&mut h, 0, 0, "=2+2");
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('t'));
    assert_eq!(h.state.active_sheet(), 0);

    let first = dir.join("first.csv");
    assert!(!type_cmd(&mut h, &format!("w {}", first.display())));
    assert_eq!(h.state.status(), Some(CSV_SHEETS_FORMULAS));

    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('t'));
    assert_eq!(h.state.active_sheet(), 1);
    let second = dir.join("second.csv");
    assert!(!type_cmd(&mut h, &format!("w {}", second.display())));
    assert_eq!(
        h.state.status(),
        Some(CSV_SHEETS_FORMULAS),
        "the new sheet's loss must not be silently written"
    );
    assert!(!second.exists(), "the disclosure must not write the CSV");
    assert!(!type_cmd(&mut h, &format!("w {}", second.display())));
    assert_eq!(h.state.status(), Some(saved(&second).as_str()));
    assert_eq!(std::fs::read(&second).expect("read csv"), b"4\n");
}

#[test]
fn source_disclosure_does_not_reappear_after_the_content_changes() {
    // #185（b）：來源的事實屬於文件、每份文件一次；改內容不是新的載入。
    let dir = TempDir::new("document-source-once");
    let path = write_xlsx(&dir, "book.xlsx", ModelCell::from_input("original"));
    let mut h = Harness::new(200, 24);
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));
    assert!(h.state.save_rebuild_warning_pending());

    type_cmd_warns_rebuild(&mut h, "w");
    assert!(!h.state.save_rebuild_warning_pending());
    assert!(!type_cmd(&mut h, "w"));
    assert_eq!(h.state.status(), Some(saved(&path).as_str()));

    edit_commit(&mut h, 1, 0, "=1+1");
    assert!(!type_cmd(&mut h, "w"));
    assert_eq!(
        h.state.status(),
        Some(saved(&path).as_str()),
        "a content change must not re-raise the source disclosure"
    );
    assert!(!h.state.save_rebuild_warning_pending());
}

#[test]
fn same_content_with_a_different_csv_target_is_disclosed_once() {
    // #185（c）：同一份內容換 csv 目標不再重複揭露（ADR 拒絕逐路徑記錄）。
    let dir = TempDir::new("document-csv-target");
    let mut h = Harness::new(200, 24);
    edit_commit(&mut h, 0, 0, "=1+1");
    let first = dir.join("first.csv");
    let second = dir.join("second.csv");

    assert!(!type_cmd(&mut h, &format!("w {}", first.display())));
    assert_eq!(h.state.status(), Some(CSV_FORMULAS));
    assert!(!first.exists());

    assert!(!type_cmd(&mut h, &format!("w {}", second.display())));
    assert_eq!(
        h.state.status(),
        Some(saved(&second).as_str()),
        "the same content must not be disclosed twice for another target"
    );
    assert!(second.exists(), "the second target is written");
    assert!(!first.exists(), "the warned target is not written");
}

#[test]
fn same_content_written_repeatedly_is_disclosed_once() {
    // #185（d）：寫出成功把揭露結算到剛寫出的內容鍵，不是清成 None——第三
    // 次 `:w` 同一份內容必須安靜寫出。
    let dir = TempDir::new("document-csv-settle");
    let mut h = Harness::new(200, 24);
    edit_commit(&mut h, 0, 0, "=1+1");
    let out = dir.join("book.csv");

    assert!(!type_cmd(&mut h, &format!("w {}", out.display())));
    assert_eq!(h.state.status(), Some(CSV_FORMULAS));
    assert!(!type_cmd(&mut h, &format!("w {}", out.display())));
    assert_eq!(h.state.status(), Some(saved(&out).as_str()));

    assert!(!type_cmd(&mut h, &format!("w {}", out.display())));
    assert_eq!(
        h.state.status(),
        Some(saved(&out).as_str()),
        "a third :w on unchanged content must stay silent"
    );
    assert!(out.exists());
}

#[test]
fn a_refused_save_target_consumes_neither_disclosure() {
    // #185（e）：目標在揭露之前就被拒，不消耗來源事實或內容事實。
    let dir = TempDir::new("document-refused");
    let source = write_xlsx(&dir, "source.xlsx", ModelCell::from_input("=1+1"));
    let mut h = Harness::new(200, 24);
    assert!(!type_cmd(&mut h, &format!("e {}", source.display())));
    assert!(h.state.save_rebuild_warning_pending());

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
        h.state.save_rebuild_warning_pending(),
        "a refused target must not consume the source disclosure"
    );

    // 內容事實照樣在第一次 csv 目標時揭露（拒絕沒有先記下任何鍵）。
    let out = dir.join("out.csv");
    assert!(!type_cmd(&mut h, &format!("w {}", out.display())));
    assert_eq!(h.state.status(), Some(CSV_FORMULAS));
    assert!(!out.exists());
    assert!(
        h.state.save_rebuild_warning_pending(),
        "the CSV disclosure must not consume the source one"
    );

    // 已經揭露的內容也不因再一次被拒而消失。
    assert!(!type_cmd(&mut h, &format!("w {}", refused.display())));
    assert!(h.state.save_rebuild_warning_pending());
    assert!(!type_cmd(&mut h, &format!("w {}", out.display())));
    assert_eq!(h.state.status(), Some(saved(&out).as_str()));
    assert!(out.exists());
}

#[test]
fn a_successful_write_clears_the_old_targets_autosave() {
    // #185（f）：寫出成功才清舊目標的暫存檔。
    let dir = TempDir::new("document-old-autosave");
    let old = dir.join("old.xlsx");
    let old_autosave = dir.join(".old.autosave.xlsx");
    let new = dir.join("new.xlsx");
    let mut h = Harness::new(160, 24);
    h.stage_file_path(old.clone());
    edit_commit(&mut h, 0, 0, "draft");
    h.autosave_tick(SystemTime::now() + Duration::from_secs(61));
    assert!(old_autosave.exists(), "seed the old target's autosave");

    assert!(!type_cmd(&mut h, &format!("w {}", new.display())));

    assert_eq!(h.state.status(), Some(saved(&new).as_str()));
    assert!(new.exists());
    assert_eq!(h.state.file_path(), Some(new.as_path()));
    assert!(
        !old_autosave.exists(),
        "changing the save target clears the old target's autosave"
    );
    assert!(!h.state.is_dirty());
}

#[test]
fn a_failed_write_leaves_the_baseline_target_and_source_disclosure_untouched() {
    // #185（f）：寫出失敗不認領基準、目標或任何揭露；後續 `:w` 行為不變。
    let dir = TempDir::new("document-failed-write");
    let source = write_xlsx(&dir, "source.xlsx", ModelCell::from_input("original"));
    let broken = dir.join("missing").join("out.csv");
    let mut h = Harness::new(200, 24);
    assert!(!type_cmd(&mut h, &format!("e {}", source.display())));
    assert!(h.state.save_rebuild_warning_pending());
    edit_commit(&mut h, 0, 0, "changed");

    // 損失為零的 csv 目標不揭露，直接嘗試寫出而失敗。
    assert!(!type_cmd(&mut h, &format!("w {}", broken.display())));
    assert!(
        h.state
            .status()
            .is_some_and(|status| status.contains("寫入失敗")),
        "the failed write must surface, got: {:?}",
        h.state.status()
    );
    assert_eq!(
        h.state.file_path(),
        Some(source.as_path()),
        "a failed write must not move the save target"
    );
    assert!(
        h.state.is_dirty(),
        "a failed write must not move the baseline"
    );
    assert!(
        h.state.save_rebuild_warning_pending(),
        "a failed write must not consume the source disclosure"
    );

    // 後續行為不變：無損 csv 直接寫，來源事實仍待第一次 xlsx 存檔。
    let csv = dir.join("out.csv");
    assert!(!type_cmd(&mut h, &format!("w {}", csv.display())));
    assert_eq!(h.state.status(), Some(saved(&csv).as_str()));
    assert!(csv.exists());
    assert!(h.state.save_rebuild_warning_pending());
    let xlsx = dir.join("out.xlsx");
    type_cmd_warns_rebuild(&mut h, &format!("w {}", xlsx.display()));
    assert!(
        !xlsx.exists(),
        "the source disclosure must still warn first"
    );
    assert!(!type_cmd(&mut h, &format!("w {}", xlsx.display())));
    assert_eq!(h.state.status(), Some(saved(&xlsx).as_str()));
    assert!(!h.state.save_rebuild_warning_pending());
}

#[test]
fn a_failed_write_does_not_clear_the_content_disclosure() {
    // #185（f）：寫出失敗不結算、也不清除已揭露的內容鍵；同一份內容換目標
    // 仍直接寫，不重新揭露。
    let dir = TempDir::new("document-failed-write-csv");
    let broken = dir.join("missing").join("broken.csv");
    let good = dir.join("good.csv");
    let mut h = Harness::new(200, 24);
    edit_commit(&mut h, 0, 0, "=1+1");

    // 第一次只揭露；第二次才真的嘗試寫出而失敗。
    assert!(!type_cmd(&mut h, &format!("w {}", broken.display())));
    assert_eq!(h.state.status(), Some(CSV_FORMULAS));
    assert!(!type_cmd(&mut h, &format!("w {}", broken.display())));
    assert!(
        h.state
            .status()
            .is_some_and(|status| status.contains("寫入失敗")),
        "the failed write must surface, got: {:?}",
        h.state.status()
    );
    assert_eq!(
        h.state.file_path(),
        None,
        "a failed first write must not invent a save target"
    );
    assert!(h.state.is_dirty(), "a failed write must stay dirty");

    assert!(!type_cmd(&mut h, &format!("w {}", good.display())));
    assert_eq!(
        h.state.status(),
        Some(saved(&good).as_str()),
        "a failed write must not clear the settled content key"
    );
    assert!(good.exists());
    assert_eq!(std::fs::read(&good).expect("read csv"), b"2\n");
}
