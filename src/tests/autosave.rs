//! 自動暫存：production tick、清理時機與失敗可見性（#153）。
//!
//! 只走 `Harness`／按鍵、狀態列與真實 temp dir；時間由 `Harness::autosave_tick`
//! 注入，不 sleep 60 秒。磁碟斷言用真實檔案，結束由 [`TempDir`] 清理。

use std::time::{Duration, SystemTime};

use crossterm::event::KeyCode;

use crate::model::{Value, Workbook};
use crate::test_support::*;
use crate::vim::Mode;

/// 以使用者路徑提交一格文字（Insert → 文字 → Esc）。
fn commit_text(h: &mut Harness, row: usize, col: usize, text: &str) {
    h.place_cursor(row, col);
    h.press(KeyCode::Char('i'));
    type_str(h, text);
    h.press(KeyCode::Esc);
}

// ---- 自動暫存寫入與節奏（#153） ----

#[test]
fn dirty_due_tick_writes_committed_content_to_the_autosave() {
    // 有存檔目標的 dirty 文件：60 秒到期 tick 寫出同目錄暫存檔，內容一致。
    let dir = TempDir::new("tick-write");
    let path = dir.join("report.xlsx");
    let auto = dir.join(".report.autosave.xlsx");
    let mut h = Harness::new(120, 20);
    h.stage_file_path(path.clone());
    commit_text(&mut h, 0, 0, "hello");
    assert!(h.state.is_dirty());

    h.autosave_tick(SystemTime::now());
    assert!(!auto.exists(), "a tick before 60s must not write");

    h.autosave_tick(SystemTime::now() + Duration::from_secs(61));
    assert!(auto.exists(), "a due dirty tick must write the autosave");
    assert!(
        !path.exists(),
        "autosave must never create or replace the save target"
    );
    let back = crate::io::load_workbook(&auto).expect("autosave must be readable xlsx");
    assert_eq!(
        back.sheets[0].get(0, 0).value,
        Value::Text("hello".to_string())
    );
    h.render();
    let status_row = h.status_rows().remove(0);
    assert!(
        status_row.contains("[+]"),
        "autosave must not clear the unsaved marker: {status_row}"
    );
}

#[test]
fn read_only_format_target_is_still_protected_by_an_xlsx_autosave() {
    // CSV／xls／xlsb／ods 也是「有存檔目標的文件」；暫存檔一律 xlsx。
    let dir = TempDir::new("tick-csv");
    let csv = dir.join("data.csv");
    std::fs::write(&csv, "a,b\n1,2\n").expect("write csv fixture");
    let auto = dir.join(".data.autosave.xlsx");
    let mut h = Harness::new(120, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", csv.display())));
    commit_text(&mut h, 2, 0, "edit");

    h.autosave_tick(SystemTime::now() + Duration::from_secs(61));

    assert!(auto.exists(), "a CSV document is still protected");
    let back = crate::io::load_workbook(&auto).expect("autosave must be readable xlsx");
    assert_eq!(
        back.sheets[0].get(2, 0).value,
        Value::Text("edit".to_string())
    );
}

#[test]
fn clean_due_tick_writes_nothing_and_counts_as_passed() {
    // 乾淨的到期 tick 不寫也算過了；之後再有未存檔變更也不補寫，等下一個 60 秒。
    let dir = TempDir::new("tick-clean");
    let path = dir.join("report.xlsx");
    let auto = dir.join(".report.autosave.xlsx");
    let mut h = Harness::new(120, 20);
    h.stage_file_path(path);
    assert!(!type_cmd(&mut h, "w"));
    assert!(!h.state.is_dirty());

    let due = SystemTime::now() + Duration::from_secs(61);
    h.autosave_tick(due);
    assert!(!auto.exists(), "a clean due tick must not write");

    commit_text(&mut h, 0, 0, "later");
    h.autosave_tick(due + Duration::from_secs(1));
    assert!(!auto.exists(), "no catch-up write on a not-due tick");
    h.autosave_tick(due + Duration::from_secs(60));
    assert!(auto.exists(), "the next due tick writes once");
}

#[test]
fn insert_buffer_never_reaches_the_autosave() {
    // 只寫已提交的活頁簿內容；Insert 編輯緩衝不進暫存檔。
    let dir = TempDir::new("tick-insert");
    let path = dir.join("report.xlsx");
    let auto = dir.join(".report.autosave.xlsx");
    let mut h = Harness::new(120, 20);
    h.stage_file_path(path);
    commit_text(&mut h, 0, 0, "committed");
    h.place_cursor(0, 1);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "draft");
    assert_eq!(h.state.mode(), Mode::Insert);

    h.autosave_tick(SystemTime::now() + Duration::from_secs(61));

    let back = crate::io::load_workbook(&auto).expect("autosave must be readable xlsx");
    assert_eq!(
        back.sheets[0].get(0, 0).value,
        Value::Text("committed".to_string())
    );
    assert_eq!(
        back.sheets[0].get(0, 1).value,
        Value::Empty,
        "the Insert buffer must not reach the autosave"
    );
}

#[test]
fn autosave_success_only_logs_and_keeps_the_status_line() {
    // 成功只寫 log INFO，不動狀態列。
    let dir = TempDir::new("tick-silent");
    let path = dir.join("report.xlsx");
    let auto = dir.join(".report.autosave.xlsx");
    let mut h = Harness::new(120, 20);
    h.stage_file_path(path);
    commit_text(&mut h, 0, 0, "hello");
    assert!(!type_cmd(&mut h, "set case on"));
    let before = h.state.status().expect("case status").to_string();

    h.autosave_tick(SystemTime::now() + Duration::from_secs(61));

    assert!(auto.exists());
    assert_eq!(h.state.status(), Some(before.as_str()));
}

#[test]
fn unnamed_dirty_document_prompts_once_and_save_makes_it_protected() {
    // 未命名文件第一次「該存而未存」提示一次；`:w <路徑>` 後下一次到期
    // tick 起受保護。
    let dir = TempDir::new("tick-unnamed");
    let path = dir.join("later.xlsx");
    let auto = dir.join(".later.autosave.xlsx");
    let mut h = Harness::new(160, 20);
    commit_text(&mut h, 0, 0, "draft");
    let due = SystemTime::now() + Duration::from_secs(61);

    h.autosave_tick(due);
    assert_eq!(
        h.state.status(),
        Some("未命名：不自動暫存（先用 :w 指定檔名）")
    );
    // 同一個文件的下一個到期 tick 不重複提示（先換成別的狀態列訊息）。
    assert!(!type_cmd(&mut h, "set case on"));
    let other = h.state.status().expect("case status").to_string();
    h.autosave_tick(due + Duration::from_secs(60));
    assert_eq!(h.state.status(), Some(other.as_str()));

    // `:w <路徑>`：文件有了存檔目標，之後的到期 tick 開始寫。
    assert!(!type_cmd(&mut h, &format!("w {}", path.display())));
    commit_text(&mut h, 1, 0, "more");
    h.autosave_tick(due + Duration::from_secs(121));
    assert!(
        auto.exists(),
        "a saved (named) document must be protected from the next tick"
    );
}

#[test]
fn document_swap_restarts_the_autosave_timer() {
    // 換文件從當下重新計時：舊文件的最後 tick 不再算數。
    let dir = TempDir::new("tick-swap");
    let path = dir.join("other.xlsx");
    let auto = dir.join(".other.autosave.xlsx");
    let mut wb = Workbook::new();
    wb.sheets[0]
        .set(0, 0, crate::model::Cell::from_input("old"))
        .expect("in-bounds cell");
    crate::io::save_workbook(&wb, &path).expect("write open fixture");
    let mut h = Harness::new(120, 20);
    let due = SystemTime::now() + Duration::from_secs(61);
    h.autosave_tick(due);
    assert!(!auto.exists());

    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));
    commit_text(&mut h, 0, 1, "edit");
    // 舊基準下只過 30 秒；換文件重置後已過 90 秒，因此必寫。
    h.autosave_tick(due + Duration::from_secs(30));

    assert!(auto.exists(), "the swapped document restarts the timer");
}

#[test]
fn colon_w_success_resets_the_autosave_timer() {
    // `:w` 成功從當下重新計時：下一個 due tick 以存檔時間起算。
    let dir = TempDir::new("tick-save-reset");
    let path = dir.join("report.xlsx");
    let auto = dir.join(".report.autosave.xlsx");
    let mut h = Harness::new(120, 20);
    h.stage_file_path(path);
    let due = SystemTime::now() + Duration::from_secs(61);
    h.autosave_tick(due);
    assert!(!auto.exists());

    commit_text(&mut h, 0, 0, "first");
    assert!(!type_cmd(&mut h, "w"));
    assert!(!h.state.is_dirty());
    commit_text(&mut h, 0, 1, "second");
    // 舊基準下只過 30 秒；存檔重置後已過 90 秒，因此必寫。
    h.autosave_tick(due + Duration::from_secs(30));

    assert!(auto.exists(), "a successful :w restarts the timer");
}

#[cfg(unix)]
#[test]
fn autosave_failure_is_reported_once_per_reason_and_never_blocks_quit() {
    // 唯讀目錄：狀態列一次 `自動暫存失敗：<原因>`；同原因不重複洗版，
    // 原因改變才再報；不動 `[+]`／基準、不擋 `:q!`、`.tmp` 不殘留。
    use std::os::unix::fs::PermissionsExt;
    let dir = TempDir::new("tick-failure");
    let path = dir.join("book.xlsx");
    let auto = dir.join(".book.autosave.xlsx");
    let tmp = dir.join(".book.autosave.xlsx.tmp");
    let mut h = Harness::new(200, 20);
    h.stage_file_path(path);
    commit_text(&mut h, 0, 0, "draft");
    let mut perms = std::fs::metadata(dir.path())
        .expect("dir metadata")
        .permissions();
    perms.set_mode(0o555);
    std::fs::set_permissions(dir.path(), perms).expect("make dir read-only");
    let due = SystemTime::now() + Duration::from_secs(61);

    h.autosave_tick(due);

    let first = h.state.status().expect("failure status").to_string();
    assert!(
        first.starts_with("自動暫存失敗："),
        "unexpected status: {first}"
    );
    assert!(
        h.state.is_dirty(),
        "a failed autosave must not touch the baseline"
    );
    assert!(
        !auto.exists(),
        "a failed autosave must not leave a half file"
    );
    assert!(!tmp.exists(), "a failed autosave must remove `.tmp`");
    h.render();
    let failure_row = h.status_rows().remove(0);
    assert!(
        failure_row.contains("[+]"),
        "failure must not clear the unsaved marker: {failure_row}"
    );

    // 同原因不重複報告：先蓋上別的狀態列訊息，下一個到期 tick 不得洗掉。
    assert!(!type_cmd(&mut h, "set case on"));
    let other = h.state.status().expect("case status").to_string();
    h.autosave_tick(due + Duration::from_secs(60));
    assert_eq!(h.state.status(), Some(other.as_str()));

    // 原因改變才重新報告：換到父目錄不存在的目標。
    h.stage_file_path(dir.join("no-such-dir").join("book.xlsx"));
    h.autosave_tick(due + Duration::from_secs(120));
    let second = h.state.status().expect("second failure status").to_string();
    assert!(
        second.starts_with("自動暫存失敗："),
        "a changed reason must report again: {second}"
    );
    assert_ne!(second, first, "the reason changed");
    assert!(h.state.is_dirty(), "failure must never change the baseline");

    // 失敗不改變 `:q` 的既有守門（dirty 仍擋），也不擋 `:q!`（明示丟棄）。
    assert!(!type_cmd(&mut h, "q"));
    assert!(
        h.state
            .status()
            .is_some_and(|status| status.contains("未存檔變更")),
        "the dirty quit guard must stay unchanged after an autosave failure"
    );
    assert!(type_cmd(&mut h, "q!"));
}

#[cfg(unix)]
#[test]
fn autosave_success_rearms_same_reason_reporting() {
    // 成功後清掉失敗原因：同一種原因再次失敗要重新報告。
    use std::os::unix::fs::PermissionsExt;
    let dir = TempDir::new("tick-rearm");
    let path = dir.join("book.xlsx");
    let auto = dir.join(".book.autosave.xlsx");
    let mut h = Harness::new(200, 20);
    h.stage_file_path(path);
    commit_text(&mut h, 0, 0, "draft");
    let set_mode = |mode: u32| {
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(mode))
            .expect("set dir permissions");
    };
    set_mode(0o555);
    let due = SystemTime::now() + Duration::from_secs(61);
    h.autosave_tick(due);
    let first = h.state.status().expect("first failure").to_string();
    assert!(first.starts_with("自動暫存失敗："));

    // 修好權限：下一個到期 tick 成功寫出，只寫 log、不動狀態列。
    set_mode(0o755);
    h.autosave_tick(due + Duration::from_secs(60));
    assert!(auto.exists(), "the retry after a failure must write");
    assert_eq!(
        h.state.status(),
        Some(first.as_str()),
        "success must not touch the status line"
    );

    // 同一種原因再次失敗：成功已重新武裝，必須再報告一次。
    assert!(!type_cmd(&mut h, "set case on"));
    set_mode(0o555);
    h.autosave_tick(due + Duration::from_secs(120));
    assert_eq!(
        h.state.status(),
        Some(first.as_str()),
        "a success must re-arm reporting of the same reason"
    );
}

// ---- 自動暫存清理（#153） ----

#[test]
fn colon_w_clears_the_autosave_and_keeps_the_document_clean() {
    let dir = TempDir::new("cleanup-w");
    let path = dir.join("book.xlsx");
    let auto = dir.join(".book.autosave.xlsx");
    let mut h = Harness::new(120, 20);
    h.stage_file_path(path);
    commit_text(&mut h, 0, 0, "v1");
    h.autosave_tick(SystemTime::now() + Duration::from_secs(61));
    assert!(auto.exists(), "seed autosave through the tick");

    assert!(!type_cmd(&mut h, "w"));

    assert!(!auto.exists(), ":w must clear its target's autosave");
    assert!(!h.state.is_dirty());
}

#[test]
fn colon_w_as_new_path_clears_the_old_targets_autosave() {
    let dir = TempDir::new("cleanup-w-new");
    let old = dir.join("old.xlsx");
    let new = dir.join("new.xlsx");
    let old_auto = dir.join(".old.autosave.xlsx");
    let mut h = Harness::new(200, 20);
    h.stage_file_path(old);
    commit_text(&mut h, 0, 0, "v1");
    h.autosave_tick(SystemTime::now() + Duration::from_secs(61));
    assert!(old_auto.exists(), "seed the old target's autosave");

    assert!(!type_cmd(&mut h, &format!("w {}", new.display())));

    assert!(new.exists());
    assert_eq!(h.state.file_path(), Some(new.as_path()));
    assert!(
        !old_auto.exists(),
        "changing the save target clears the old target's autosave"
    );
    assert!(!h.state.is_dirty());
}

#[test]
fn old_target_cleanup_failure_does_not_turn_save_into_failure() {
    // 舊目標的暫存檔刪不掉：只寫 log，存檔仍是逐字成功。
    let dir = TempDir::new("cleanup-old-stuck");
    let old = dir.join("old.xlsx");
    let new = dir.join("new.xlsx");
    let old_auto = dir.join(".old.autosave.xlsx");
    std::fs::create_dir_all(&old_auto).expect("occupy old autosave path");
    std::fs::write(old_auto.join("blocker"), b"x").expect("seed blocker");
    let mut h = Harness::new(200, 20);
    h.stage_file_path(old);
    commit_text(&mut h, 0, 0, "v1");

    assert!(!type_cmd(&mut h, &format!("w {}", new.display())));

    assert_eq!(
        h.state.status(),
        Some(format!("已存檔 {}", new.display()).as_str()),
        "an undeletable old autosave must not annotate the save"
    );
    assert!(!h.state.is_dirty());
    assert!(old_auto.is_dir(), "the stuck autosave path is untouched");
}

#[test]
fn undo_returning_to_the_baseline_clears_the_autosave() {
    let dir = TempDir::new("cleanup-undo");
    let path = dir.join("book.xlsx");
    let auto = dir.join(".book.autosave.xlsx");
    let mut h = Harness::new(120, 20);
    h.stage_file_path(path);
    commit_text(&mut h, 0, 0, "one");
    h.autosave_tick(SystemTime::now() + Duration::from_secs(61));
    assert!(auto.exists(), "seed autosave through the tick");

    h.press(KeyCode::Char('u'));

    assert!(!h.state.is_dirty(), "undo back to the baseline is clean");
    assert!(
        !auto.exists(),
        "undo back to the baseline clears the autosave"
    );
    h.render();
    let status_row = h.status_rows().remove(0);
    assert!(
        !status_row.contains("[+]"),
        "the unsaved marker must be gone: {status_row}"
    );
}

#[test]
fn redo_returning_to_the_baseline_clears_the_autosave() {
    let dir = TempDir::new("cleanup-redo");
    let path = dir.join("book.xlsx");
    let auto = dir.join(".book.autosave.xlsx");
    let mut h = Harness::new(120, 20);
    h.stage_file_path(path);
    commit_text(&mut h, 0, 0, "one");
    commit_text(&mut h, 1, 0, "two");
    assert!(!type_cmd(&mut h, "w"), "baseline is one+two");
    // 退到基準之前（dirty）：先寫一份暫存檔，再 redo 回基準。
    h.press(KeyCode::Char('u'));
    h.press(KeyCode::Char('u'));
    assert!(h.state.is_dirty());
    h.autosave_tick(SystemTime::now() + Duration::from_secs(61));
    assert!(auto.exists(), "seed autosave through the tick");

    h.press_with_mods(KeyCode::Char('r'), crossterm::event::KeyModifiers::CONTROL);
    assert!(
        h.state.is_dirty(),
        "the first redo is still below the baseline"
    );
    assert!(
        auto.exists(),
        "a dirty intermediate state keeps the autosave"
    );
    h.press_with_mods(KeyCode::Char('r'), crossterm::event::KeyModifiers::CONTROL);

    assert!(!h.state.is_dirty(), "redo lands on the saved baseline");
    assert!(
        !auto.exists(),
        "redo back to the baseline clears the autosave"
    );
}

#[test]
fn clean_colon_q_clears_the_autosave() {
    let dir = TempDir::new("cleanup-q");
    let path = dir.join("book.xlsx");
    let auto = dir.join(".book.autosave.xlsx");
    let mut h = Harness::new(120, 20);
    h.stage_file_path(path.clone());
    assert!(!type_cmd(&mut h, "w"), "write a clean baseline");
    crate::io::save_autosave(&Workbook::new(), &path).expect("seed autosave");
    assert!(auto.exists());

    assert!(type_cmd(&mut h, "q"));

    assert!(!auto.exists(), "a clean :q clears the autosave");
}

#[test]
fn colon_q_bang_clears_the_autosave() {
    let dir = TempDir::new("cleanup-qbang");
    let path = dir.join("book.xlsx");
    let auto = dir.join(".book.autosave.xlsx");
    let mut h = Harness::new(120, 20);
    h.stage_file_path(path);
    commit_text(&mut h, 0, 0, "draft");
    h.autosave_tick(SystemTime::now() + Duration::from_secs(61));
    assert!(auto.exists(), "seed autosave through the tick");

    assert!(type_cmd(&mut h, "q!"));

    assert!(!auto.exists(), ":q! discards the autosave");
}

#[test]
fn colon_q_still_exits_when_the_autosave_cannot_be_removed() {
    let dir = TempDir::new("cleanup-q-stuck");
    let path = dir.join("book.xlsx");
    let auto = dir.join(".book.autosave.xlsx");
    std::fs::create_dir_all(&auto).expect("occupy autosave path");
    std::fs::write(auto.join("blocker"), b"x").expect("seed blocker");
    let mut h = Harness::new(120, 20);
    h.stage_file_path(path);

    assert!(type_cmd(&mut h, "q"), "deletion failure must only log");

    assert!(auto.is_dir(), "the stuck autosave path is untouched");
}

// ---- 存檔拆步（#153） ----

#[test]
fn colon_w_partial_success_updates_baseline_and_annotates_clear_failure() {
    // 主檔寫成、暫存清除失敗：仍是成功的存檔（更新基準），狀態列加註。
    let dir = TempDir::new("save-partial");
    let path = dir.join("book.xlsx");
    let auto = dir.join(".book.autosave.xlsx");
    // 非空目錄占住暫存路徑：remove_file 必然失敗，主檔寫入不受影響。
    std::fs::create_dir_all(&auto).expect("occupy autosave path");
    std::fs::write(auto.join("blocker"), b"x").expect("seed blocker");
    let mut h = Harness::new(200, 20);
    h.stage_file_path(path.clone());
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "kept");
    h.press(KeyCode::Esc);
    assert!(h.state.is_dirty());

    assert!(!type_cmd(&mut h, "w"));

    assert!(path.exists(), "the main file must be written");
    assert!(
        !h.state.is_dirty(),
        "partial success must still update the baseline"
    );
    let expected = format!("已存檔 {}（暫存檔清除失敗）", path.display());
    assert_eq!(h.state.status(), Some(expected.as_str()));
    h.render();
    let status_row = h.status_rows().remove(0);
    assert!(
        status_row.contains("已存檔"),
        "the save result must reach the screen: {status_row}"
    );
}

#[test]
fn failed_main_write_keeps_the_autosave_and_stays_dirty() {
    // 主檔寫失敗：不清暫存、不動基準、狀態列是既有的寫入錯誤。
    let dir = TempDir::new("save-main-failure");
    let path = dir.join("book.xlsx");
    crate::io::save_autosave(&Workbook::new(), &path).expect("seed autosave");
    let auto = dir.join(".book.autosave.xlsx");
    assert!(auto.exists(), "seed autosave must exist");
    // 主檔路徑被目錄占住：寫主檔必然失敗。
    std::fs::create_dir_all(&path).expect("occupy main path");
    let mut h = Harness::new(200, 20);
    h.stage_file_path(path.clone());
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "draft");
    h.press(KeyCode::Esc);

    assert!(!type_cmd(&mut h, "w"));

    let msg = h.state.status().expect("failed save must set status");
    assert!(msg.contains("寫入失敗"), "unexpected status: {msg}");
    assert!(
        h.state.is_dirty(),
        "failed save must keep the unsaved baseline"
    );
    assert!(
        auto.exists(),
        "a failed main write must keep the autosave safety net"
    );
}
