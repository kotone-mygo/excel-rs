//! 當機還原：開檔檢查、modal、取回、丟棄、另存與換文件清理（#154、#155）。
//!
//! 只走 `Harness` 的按鍵／畫面／狀態列與真實 temp dir；mtime 用
//! `std::fs::File::set_times` 鋪排，不 sleep。

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crossterm::event::KeyCode;

use crate::model::{Cell as ModelCell, Value, Workbook};
use crate::test_support::*;

/// 以 Big5 寫一個 `.csv` fixture（#156）：測試輸入在測試時生成，不提交二進位檔。
fn write_big5_csv(dir: &TempDir, name: &str, text: &str) -> PathBuf {
    let (bytes, _, unmappable) = encoding_rs::BIG5.encode(text);
    assert!(!unmappable, "fixture text must be encodable in Big5");
    let path = dir.join(name);
    std::fs::write(&path, &bytes[..]).expect("write big5 csv fixture");
    path
}

/// 主檔 fixture：A1 為 `text`。
fn main_fixture(dir: &TempDir, name: &str, text: &str) -> PathBuf {
    let path = dir.join(name);
    let mut wb = Workbook::new();
    wb.sheets[0]
        .set(0, 0, ModelCell::from_input(text))
        .expect("in-bounds cell");
    crate::io::save_workbook(&wb, &path).expect("write main fixture");
    path
}

/// 該主檔的暫存檔 fixture：A1 為 `text`，回傳暫存檔路徑。
fn autosave_fixture(main: &Path, text: &str) -> PathBuf {
    let mut wb = Workbook::new();
    wb.sheets[0]
        .set(0, 0, ModelCell::from_input(text))
        .expect("in-bounds cell");
    crate::io::save_autosave(&wb, main).expect("write autosave fixture")
}

/// 主檔與「較新」的暫存檔：暫存檔晚 1 秒。
fn crashed_pair(dir: &TempDir, main_text: &str, auto_text: &str) -> (PathBuf, PathBuf) {
    let main = main_fixture(dir, "report.xlsx", main_text);
    let auto = autosave_fixture(&main, auto_text);
    set_mtime(&main, instant(1_000_000));
    set_mtime(&auto, instant(1_000_001));
    (main, auto)
}

/// 主檔還不存在（新檔的存檔目標）＋暫存檔。
fn missing_main_with_autosave(dir: &TempDir, name: &str) -> (PathBuf, PathBuf) {
    let main = dir.join(name);
    let auto = autosave_fixture(&main, "recovered");
    set_mtime(&auto, instant(1_000_001));
    (main, auto)
}

// ---- 開檔檢查與 modal（#154） ----

#[test]
fn colon_e_with_a_newer_autosave_shows_the_modal_before_loading_the_main_file() {
    let dir = TempDir::new("recovery-e-modal");
    let (main, auto) = crashed_pair(&dir, "saved", "recovered");
    let mut h = Harness::new(120, 20);

    assert!(!type_cmd(&mut h, &format!("e {}", main.display())));
    h.render();
    let screen = compact(&h.buffer_text());

    assert!(screen.contains("當機還原"), "modal title missing: {screen}");
    assert!(
        screen.contains(&main.display().to_string()),
        "the main path must be on the modal: {screen}"
    );
    assert!(screen.contains("較舊"), "main relation missing: {screen}");
    assert!(
        screen.contains(&auto.display().to_string()),
        "the autosave path must be on the modal: {screen}"
    );
    assert!(
        screen.contains("暫存時間"),
        "autosave time missing: {screen}"
    );
    assert!(
        screen.contains("[r]取回"),
        "the only choice missing: {screen}"
    );
    // 主檔尚未載入、目前文件未換：仍是啟動的空白簿。
    assert_eq!(h.state.save_target(), None);
    assert_eq!(h.state.cell_text(0, 0), "");
    assert_eq!(h.state.status(), None);
    assert!(auto.exists(), "the check must never delete the autosave");
}

#[test]
fn colon_new_with_an_autosave_shows_the_modal() {
    let dir = TempDir::new("recovery-new-modal");
    let (target, _auto) = missing_main_with_autosave(&dir, "fresh.xlsx");
    let mut h = Harness::new(120, 20);

    assert!(!type_cmd(&mut h, &format!("new {}", target.display())));
    h.render();
    let screen = compact(&h.buffer_text());

    assert!(screen.contains("當機還原"), "modal title missing: {screen}");
    assert!(
        screen.contains("不存在"),
        "a missing main file must read as 不存在: {screen}"
    );
    assert_eq!(
        h.state.save_target(),
        None,
        "the new document must not be applied"
    );
    assert_eq!(h.state.cell_text(0, 0), "");
}

#[test]
fn forced_new_to_a_path_with_an_autosave_keeps_the_current_document() {
    let dir = TempDir::new("recovery-new-bang-modal");
    let current = main_fixture(&dir, "current.xlsx", "current");
    let (target, _auto) = missing_main_with_autosave(&dir, "fresh.xlsx");
    let mut h = Harness::new(120, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", current.display())));
    edit_commit(&mut h, 1, 0, "edit");
    assert!(h.state.is_dirty());

    assert!(!type_cmd(&mut h, &format!("new! {}", target.display())));
    h.render();

    assert!(compact(&h.buffer_text()).contains("當機還原"));
    assert_eq!(h.state.save_target(), Some(current.as_path()));
    assert_eq!(h.state.cell_text(0, 0), "current");
    assert_eq!(h.state.cell_text(1, 0), "edit");
    assert!(h.state.is_dirty(), "the current document must stay dirty");
}

#[test]
fn forced_open_with_a_newer_autosave_keeps_the_current_document() {
    let dir = TempDir::new("recovery-e-bang-modal");
    let current = main_fixture(&dir, "current.xlsx", "current");
    let (target, _auto) = crashed_pair(&dir, "saved", "recovered");
    let mut h = Harness::new(120, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", current.display())));
    edit_commit(&mut h, 1, 0, "edit");
    assert!(h.state.is_dirty());

    assert!(!type_cmd(&mut h, &format!("e! {}", target.display())));
    h.render();

    assert!(compact(&h.buffer_text()).contains("當機還原"));
    assert_eq!(h.state.save_target(), Some(current.as_path()));
    assert_eq!(h.state.cell_text(0, 0), "current");
    assert!(h.state.is_dirty());
}

#[test]
fn older_autosave_or_no_autosave_opens_normally_without_the_modal() {
    let dir = TempDir::new("recovery-no-prompt");
    let (main, auto) = crashed_pair(&dir, "saved", "recovered");
    // 主檔比暫存檔新：不提示，載入主檔。
    set_mtime(&main, instant(1_000_002));
    let mut h = Harness::new(120, 20);

    assert!(!type_cmd(&mut h, &format!("e {}", main.display())));
    h.render();
    let screen = compact(&h.buffer_text());
    assert!(!screen.contains("當機還原"), "no modal expected: {screen}");
    assert_eq!(h.state.cell_text(0, 0), "saved");
    assert_eq!(h.state.save_target(), Some(main.as_path()));
    let expected = format!("已開啟 {}", main.display());
    assert_eq!(h.state.status(), Some(expected.as_str()));
    assert!(auto.exists(), "the check must not delete an older autosave");

    // 沒有暫存檔：行為與今日相同。
    let plain = main_fixture(&dir, "plain.xlsx", "plain");
    set_mtime(&plain, instant(1_000_000));
    assert!(!type_cmd(&mut h, &format!("e {}", plain.display())));
    h.render();
    assert!(!compact(&h.buffer_text()).contains("當機還原"));
    assert_eq!(h.state.cell_text(0, 0), "plain");
}

#[test]
fn equal_mtimes_still_prompt_with_the_same_time_state() {
    let dir = TempDir::new("recovery-equal");
    let (main, auto) = crashed_pair(&dir, "saved", "recovered");
    set_mtime(&main, instant(1_000_001));
    set_mtime(&auto, instant(1_000_001));
    let mut h = Harness::new(120, 20);

    assert!(!type_cmd(&mut h, &format!("e {}", main.display())));
    h.render();
    let screen = compact(&h.buffer_text());

    assert!(
        screen.contains("當機還原"),
        "equal mtimes must prompt: {screen}"
    );
    assert!(
        screen.contains("時間相同"),
        "relation wording missing: {screen}"
    );
    assert_eq!(
        h.state.cell_text(0, 0),
        "",
        "the main file must not be loaded"
    );
}

#[test]
fn colon_e_bang_on_the_current_save_target_skips_the_check() {
    let dir = TempDir::new("recovery-same-path");
    let main = main_fixture(&dir, "report.xlsx", "saved");
    let mut h = Harness::new(120, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", main.display())));

    // 開著同一路徑時出現較新的暫存檔：`!` 重載是既有語義，不進 modal。
    let auto = autosave_fixture(&main, "recovered");
    set_mtime(&main, instant(1_000_001));
    set_mtime(&auto, instant(1_000_002));

    assert!(!type_cmd(&mut h, &format!("e! {}", main.display())));
    h.render();

    assert!(
        !compact(&h.buffer_text()).contains("當機還原"),
        "same-path :e! must not prompt"
    );
    assert_eq!(h.state.cell_text(0, 0), "saved");
    let expected = format!("已開啟 {}", main.display());
    assert_eq!(h.state.status(), Some(expected.as_str()));
}

// ---- 取回（#154） ----

#[test]
fn r_recovers_the_autosave_into_an_unsaved_document_and_colon_w_clears_it() {
    let dir = TempDir::new("recovery-recover");
    let (main, auto) = crashed_pair(&dir, "saved", "recovered");
    // 夠寬讓狀態列的 `[+]` 不被長 temp 路徑截掉（狀態列是一行）。
    let mut h = Harness::new(240, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", main.display())));
    h.render();
    assert!(compact(&h.buffer_text()).contains("當機還原"));

    assert!(!h.press(KeyCode::Char('r')));
    h.render();
    let screen = compact(&h.buffer_text());
    assert!(
        !screen.contains("當機還原"),
        "the modal must close: {screen}"
    );
    assert_eq!(h.state.cell_text(0, 0), "recovered");
    assert_eq!(h.state.save_target(), Some(main.as_path()));
    let expected = format!("已取回（未存檔） {}", main.display());
    assert_eq!(h.state.status(), Some(expected.as_str()));
    assert!(h.state.is_dirty(), "a recovered document is unsaved");
    assert_eq!(h.state.undo_depth(), 0, "recovery must not enter undo");
    assert!(auto.exists(), "the autosave must survive until :w");
    assert!(
        h.status_rows()[0].contains("[+]"),
        "the [ + ] marker must light"
    );

    // `:q` 被擋：還有未存檔的取回內容。
    assert!(!type_cmd(&mut h, "q"));
    assert!(h.state.is_dirty());
    let blocked = h.state.status().expect("blocked :q sets a status");
    assert!(
        blocked.contains("未存檔變更"),
        "unexpected status: {blocked}"
    );
    assert!(auto.exists(), "a blocked :q must keep the autosave");

    // #165：取回的內容存回主檔同樣會重建，第一次 `:w` 只揭露、不寫。
    let bytes_before = std::fs::read(&main).expect("read main fixture");
    type_cmd_warns_source_disclosure(&mut h, "w");
    assert_eq!(
        std::fs::read(&main).expect("reread main fixture"),
        bytes_before,
        "the warning must not rewrite the main file"
    );
    assert!(auto.exists(), "the warning must keep the autosave");

    // 第二次 `:w` 成功：主檔寫成、暫存檔清掉、`[+]` 消失。
    assert!(!type_cmd(&mut h, "w"));
    assert!(!auto.exists(), ":w must clear the autosave");
    assert_eq!(h.state.cell_text(0, 0), "recovered");
    assert!(!h.state.is_dirty(), ":w updates the baseline");
    h.render();
    assert!(!h.status_rows()[0].contains("[+]"));
    let saved = format!("已存檔 {}", main.display());
    assert_eq!(h.state.status(), Some(saved.as_str()));
}

#[test]
fn recovered_document_warns_with_the_keep_merges_wording() {
    // #169 / D6：復原讀的是 xlsx autosave（合併一定在），即使主檔是讀不到
    // 合併的 xls，來源存檔揭露（重建版）仍說合併保留。
    const KEEP: &str = "存檔保留值、公式、合併、填色、字色與對齊；其他樣式不保留。再 :w 確認";
    let dir = TempDir::new("recovery-keep-merges");
    let main = dir.join("legacy.xls");
    std::fs::copy(committed_fixture("xls/date_1904.xls"), &main).expect("copy xls fixture");
    let auto = autosave_fixture(&main, "recovered");
    set_mtime(&main, instant(1_000_000));
    set_mtime(&auto, instant(1_000_001));
    let mut h = Harness::new(240, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", main.display())));
    h.render();
    assert!(
        compact(&h.buffer_text()).contains("當機還原"),
        "the autosave must offer recovery"
    );
    assert!(!h.press(KeyCode::Char('r')));
    let out = dir.join("recovered.xlsx");
    assert!(!type_cmd(&mut h, &format!("w {}", out.display())));
    assert_eq!(h.state.status(), Some(KEEP));
    assert!(!out.exists(), "the warning must not write");
}

#[test]
fn recover_restarts_the_autosave_timer_from_the_resolution() {
    let dir = TempDir::new("recovery-timer-restart");
    let (main, auto) = crashed_pair(&dir, "saved", "recovered");
    let mut h = Harness::new(120, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", main.display())));
    assert!(!h.press(KeyCode::Char('r')));
    assert!(h.state.is_dirty());
    let before = std::fs::metadata(&auto)
        .expect("autosave metadata")
        .modified()
        .expect("autosave mtime");

    h.autosave_tick(SystemTime::now() + Duration::from_secs(30));

    let after = std::fs::metadata(&auto)
        .expect("autosave metadata after an early tick")
        .modified()
        .expect("autosave mtime");
    assert_eq!(after, before, "the timer restarts at the resolution time");
}

#[test]
fn a_bad_autosave_keeps_the_modal_with_the_reason_and_allows_a_retry() {
    let dir = TempDir::new("recovery-bad-autosave");
    let main = main_fixture(&dir, "report.xlsx", "saved");
    let auto = dir.join(".report.autosave.xlsx");
    std::fs::write(&auto, b"not an xlsx").expect("write corrupt autosave fixture");
    set_mtime(&main, instant(1_000_000));
    set_mtime(&auto, instant(1_000_001));
    let mut h = Harness::new(160, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", main.display())));

    assert!(!h.press(KeyCode::Char('r')));
    h.render();
    let screen = compact(&h.buffer_text());

    assert!(
        screen.contains("暫存檔讀取失敗："),
        "the failure reason must be shown: {screen}"
    );
    assert!(
        screen.contains("當機還原"),
        "must stay in the modal: {screen}"
    );
    assert_eq!(h.state.save_target(), None, "no document swap on failure");
    assert_eq!(h.state.cell_text(0, 0), "");
    assert!(
        auto.exists(),
        "a failed recover must not delete the autosave"
    );
    assert_eq!(
        std::fs::read(&auto).expect("read corrupt autosave"),
        b"not an xlsx",
        "a failed recover must not rewrite the autosave"
    );

    // 換成好的暫存檔後可重試；成功即離開 modal。
    autosave_fixture(&main, "recovered");
    assert!(!h.press(KeyCode::Char('r')));
    h.render();
    assert!(!compact(&h.buffer_text()).contains("當機還原"));
    assert_eq!(h.state.cell_text(0, 0), "recovered");
}

#[test]
fn recover_uses_a_blank_baseline_when_the_main_file_cannot_be_loaded() {
    let dir = TempDir::new("recovery-bad-main");
    let main = dir.join("report.xlsx");
    std::fs::write(&main, b"not an xlsx").expect("write corrupt main fixture");
    let auto = autosave_fixture(&main, "recovered");
    set_mtime(&main, instant(1_000_000));
    set_mtime(&auto, instant(1_000_001));
    let mut h = Harness::new(120, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", main.display())));
    h.render();
    assert!(compact(&h.buffer_text()).contains("當機還原"));

    assert!(!h.press(KeyCode::Char('r')));
    h.render();

    assert!(!compact(&h.buffer_text()).contains("當機還原"));
    assert_eq!(h.state.cell_text(0, 0), "recovered");
    assert!(
        h.state.is_dirty(),
        "the blank baseline differs, so the recovered document is unsaved"
    );
    assert!(auto.exists());
}

#[test]
fn recover_from_a_read_only_source_shows_the_save_as_hint() {
    // #154、#166：取回唯讀格式的來源仍指引另存 xlsx；CSV 不是唯讀格式，
    // 取回後直接寫回原檔。
    let dir = TempDir::new("recovery-read-only");
    let fixture = committed_fixture("xls/types.xls");
    let main = dir.join("types.xls");
    std::fs::copy(&fixture, &main).expect("copy the read-only fixture");
    let auto = autosave_fixture(&main, "recovered");
    set_mtime(&main, instant(1_000_000));
    set_mtime(&auto, instant(1_000_001));
    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", main.display())));
    h.render();
    assert!(compact(&h.buffer_text()).contains("當機還原"));

    assert!(!h.press(KeyCode::Char('r')));
    h.render();

    let expected = format!(
        "已取回（未存檔） {}（來源唯讀，用 :w <新路徑>.xlsx 存檔）",
        main.display()
    );
    assert_eq!(h.state.status(), Some(expected.as_str()));
    assert!(
        h.status_rows()[0].contains(":w <新路徑>.xlsx"),
        "the read-only hint must reach the screen: {}",
        h.status_rows()[0]
    );
    assert!(h.state.is_dirty());
    assert_eq!(h.state.save_target(), Some(main.as_path()));
    assert!(
        main.exists(),
        "recovery must not write the read-only main file"
    );
}

#[test]
fn the_modal_swallows_keys_mouse_and_paste_and_pauses_the_timer() {
    let dir = TempDir::new("recovery-input");
    let current = main_fixture(&dir, "current.xlsx", "current");
    let (target, _auto) = crashed_pair(&dir, "saved", "recovered");
    let current_auto = dir.join(".current.autosave.xlsx");
    let mut h = Harness::new(120, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", current.display())));
    edit_commit(&mut h, 1, 0, "edit");
    assert!(h.state.is_dirty());
    assert!(!type_cmd(&mut h, &format!("e! {}", target.display())));
    h.render();
    assert!(compact(&h.buffer_text()).contains("當機還原"));

    // 只認 `r`：`:q`、`?`、F1、`/`、Esc、Ctrl-C 全部被吃掉且不離開。
    for code in [
        KeyCode::Char('?'),
        KeyCode::F(1),
        KeyCode::Char('/'),
        KeyCode::Esc,
        KeyCode::Char('q'),
        KeyCode::Enter,
    ] {
        assert!(!h.press(code), "the modal must not exit on {code:?}");
    }
    assert!(
        !h.press_with_mods(KeyCode::Char('c'), crossterm::event::KeyModifiers::CONTROL),
        "Ctrl-C must not exit the modal"
    );
    assert!(!h.press(KeyCode::Char(':')));
    type_str(&mut h, "q");
    assert!(!h.press(KeyCode::Enter));
    assert_eq!(
        h.state.mode(),
        crate::vim::Mode::Normal,
        "no key may change the mode while the modal is open"
    );
    h.paste("injected");
    let cursor_before = h.state.cursor();
    left_click(&mut h, 10, 3);
    h.mouse(crossterm::event::MouseEventKind::ScrollDown, 10, 3);
    assert_eq!(h.state.cursor(), cursor_before, "mouse must be ignored");
    assert_eq!(h.state.cell_text(1, 0), "edit", "paste must be ignored");

    // 計時器暫停：目前文件 dirty 也不得寫自己的暫存檔。
    h.autosave_tick(SystemTime::now() + Duration::from_secs(61));
    assert!(
        !current_auto.exists(),
        "the autosave timer must pause while the modal is open"
    );

    h.render();
    let screen = compact(&h.buffer_text());
    assert!(screen.contains("當機還原"), "the modal must stay: {screen}");
    assert!(
        !screen.contains("點擊移動"),
        "no overlay may open: {screen}"
    );
    assert_eq!(h.state.save_target(), Some(current.as_path()));
    assert_eq!(h.state.cell_text(0, 0), "current");
    assert!(h.state.is_dirty());
}

// ---- 丟棄（#155） ----

#[test]
fn d_discards_the_autosave_and_opens_the_main_file() {
    let dir = TempDir::new("recovery-discard");
    let (main, auto) = crashed_pair(&dir, "saved", "recovered");
    let mut h = Harness::new(160, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", main.display())));
    h.render();
    let screen = compact(&h.buffer_text());
    assert!(
        screen.contains("[d]丟棄"),
        "the discard choice must be on the modal: {screen}"
    );

    assert!(!h.press(KeyCode::Char('d')));
    h.render();
    let screen = compact(&h.buffer_text());

    assert!(
        !screen.contains("當機還原"),
        "a successful discard closes the modal: {screen}"
    );
    assert_eq!(h.state.cell_text(0, 0), "saved");
    assert_eq!(h.state.save_target(), Some(main.as_path()));
    let expected = format!("已開啟 {}", main.display());
    assert_eq!(h.state.status(), Some(expected.as_str()));
    assert!(
        !h.state.is_dirty(),
        "the just-loaded main file is the baseline"
    );
    assert_eq!(h.state.undo_depth(), 0, "discard must not enter undo");
    assert!(!auto.exists(), "a successful discard deletes the autosave");
}

#[test]
fn d_loads_a_non_utf8_csv_with_the_pending_explicit_encoding() {
    // #156：`++enc=` 跟著 pending 走；丟棄時用它載主檔，grid 才是解碼後文字。
    // Fixture 只有一個 Big5 字（2 個 UTF-8 錯誤序列），Auto 依 #141 的規則
    // 不會猜成 Big5，所以這條路徑非 explicit 不可。
    let dir = TempDir::new("recovery-discard-encoding");
    let csv = write_big5_csv(&dir, "data.csv", "name\n明\n");
    let auto = autosave_fixture(&csv, "recovered");
    set_mtime(&csv, instant(1_000_000));
    set_mtime(&auto, instant(1_000_001));
    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(
        &mut h,
        &format!("e ++enc=big5 {}", csv.display())
    ));
    h.render();
    assert!(compact(&h.buffer_text()).contains("當機還原"));

    assert!(!h.press(KeyCode::Char('d')));
    h.render();

    assert!(!compact(&h.buffer_text()).contains("當機還原"));
    assert_eq!(
        h.state.cell_text(1, 0),
        "明",
        "discard must decode the CSV with the pending encoding"
    );
    assert_eq!(h.state.save_target(), Some(csv.as_path()));
    let expected = format!("已開啟 {}（big5）", csv.display());
    assert_eq!(h.state.status(), Some(expected.as_str()));
    assert!(!h.state.is_dirty(), "the loaded main file is the baseline");
    assert!(
        !auto.exists(),
        "a successful encoding-aware discard deletes the autosave"
    );
}

#[test]
fn d_on_a_missing_main_file_builds_a_blank_document() {
    // `Admitted::New`：主檔還不存在（新檔的存檔目標），丟棄後得到空白簿。
    let dir = TempDir::new("recovery-discard-new");
    let (target, auto) = missing_main_with_autosave(&dir, "fresh.xlsx");
    let mut h = Harness::new(160, 20);
    assert!(!type_cmd(&mut h, &format!("new {}", target.display())));
    h.render();
    assert!(compact(&h.buffer_text()).contains("當機還原"));

    assert!(!h.press(KeyCode::Char('d')));
    h.render();

    assert!(!compact(&h.buffer_text()).contains("當機還原"));
    assert_eq!(h.state.save_target(), Some(target.as_path()));
    assert_eq!(h.state.cell_text(0, 0), "");
    let expected = format!("新檔：{}", target.display());
    assert_eq!(h.state.status(), Some(expected.as_str()));
    assert!(!h.state.is_dirty());
    assert!(!auto.exists(), "discard deletes the new target's autosave");
}

#[test]
fn a_bad_main_file_keeps_the_modal_and_the_autosave_and_other_choices_work() {
    let dir = TempDir::new("recovery-discard-bad-main");
    let main = dir.join("report.xlsx");
    std::fs::write(&main, b"not an xlsx").expect("write corrupt main fixture");
    let auto = autosave_fixture(&main, "recovered");
    set_mtime(&main, instant(1_000_000));
    set_mtime(&auto, instant(1_000_001));
    let mut h = Harness::new(240, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", main.display())));
    h.render();
    assert!(compact(&h.buffer_text()).contains("當機還原"));

    assert!(!h.press(KeyCode::Char('d')));
    h.render();
    let screen = compact(&h.buffer_text());

    assert!(
        screen.contains("當機還原"),
        "a failed discard stays in the modal: {screen}"
    );
    let expected = format!("開啟失敗：{}：", main.display());
    assert!(
        screen.contains(&expected),
        "the load failure reason must be shown: {screen}"
    );
    assert_eq!(h.state.save_target(), None, "no document swap on failure");
    assert_eq!(h.state.cell_text(0, 0), "");
    assert!(auto.exists(), "a failed discard must keep the autosave");

    // 主檔修好後可以改選丟棄；錯誤行由下一次選擇清除。
    main_fixture(&dir, "report.xlsx", "saved");
    assert!(!h.press(KeyCode::Char('d')));
    h.render();
    assert!(!compact(&h.buffer_text()).contains("當機還原"));
    assert_eq!(h.state.cell_text(0, 0), "saved");
    assert!(!auto.exists());
}

#[test]
fn discard_failure_keeps_recover_available() {
    // 主檔壞掉時丟棄失敗，但仍可取回暫存檔（三選互不阻塞）。
    let dir = TempDir::new("recovery-discard-then-recover");
    let main = dir.join("report.xlsx");
    std::fs::write(&main, b"not an xlsx").expect("write corrupt main fixture");
    let auto = autosave_fixture(&main, "recovered");
    set_mtime(&main, instant(1_000_000));
    set_mtime(&auto, instant(1_000_001));
    let mut h = Harness::new(160, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", main.display())));
    assert!(!h.press(KeyCode::Char('d')));
    h.render();
    assert!(compact(&h.buffer_text()).contains("當機還原"));

    assert!(!h.press(KeyCode::Char('r')));
    h.render();

    assert!(!compact(&h.buffer_text()).contains("當機還原"));
    assert_eq!(h.state.cell_text(0, 0), "recovered");
    assert_eq!(h.state.save_target(), Some(main.as_path()));
    assert!(h.state.is_dirty(), "the blank baseline makes it unsaved");
    assert!(auto.exists(), "recover keeps the autosave until :w");
}

// ---- 換文件清理（#155） ----

#[test]
fn colon_e_bang_on_the_current_save_target_discards_its_autosave() {
    // 同路徑 `:e!` 是明示丟棄：重載主檔並刪該路徑的暫存檔，不進 modal。
    let dir = TempDir::new("recovery-same-path-cleanup");
    let main = main_fixture(&dir, "report.xlsx", "saved");
    let mut h = Harness::new(160, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", main.display())));
    edit_commit(&mut h, 1, 0, "edit");
    assert!(h.state.is_dirty());
    let auto = autosave_fixture(&main, "recovered");
    set_mtime(&main, instant(1_000_000));
    set_mtime(&auto, instant(1_000_001));

    assert!(!type_cmd(&mut h, &format!("e! {}", main.display())));
    h.render();

    assert!(
        !compact(&h.buffer_text()).contains("當機還原"),
        "same-path :e! must not prompt"
    );
    assert_eq!(h.state.cell_text(0, 0), "saved");
    assert_eq!(
        h.state.cell_text(1, 0),
        "",
        "same-path :e! discards the in-memory edit"
    );
    assert!(!h.state.is_dirty());
    let expected = format!("已開啟 {}", main.display());
    assert_eq!(h.state.status(), Some(expected.as_str()));
    assert!(!auto.exists(), "same-path :e! deletes that path's autosave");
}

#[test]
fn forced_swap_keeps_the_old_autosave_until_the_new_recovery_succeeds() {
    let dir = TempDir::new("recovery-swap-cleanup");
    let current = main_fixture(&dir, "current.xlsx", "current");
    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", current.display())));
    edit_commit(&mut h, 1, 0, "edit");
    h.autosave_tick(SystemTime::now() + Duration::from_secs(61));
    let current_auto = dir.join(".current.autosave.xlsx");
    assert!(
        current_auto.exists(),
        "seed the current document's autosave"
    );

    // 目標路徑有較新的暫存檔，但它是壞的：取回失敗必須留在原文件。
    let target = main_fixture(&dir, "report.xlsx", "saved");
    let target_auto = dir.join(".report.autosave.xlsx");
    std::fs::write(&target_auto, b"not an xlsx").expect("write corrupt autosave");
    set_mtime(&target, instant(1_000_000));
    set_mtime(&target_auto, instant(1_000_001));

    assert!(!type_cmd(&mut h, &format!("e! {}", target.display())));
    h.render();
    assert!(compact(&h.buffer_text()).contains("當機還原"));

    assert!(!h.press(KeyCode::Char('r')));
    h.render();
    assert!(
        compact(&h.buffer_text()).contains("當機還原"),
        "a failed recover keeps the modal"
    );
    assert_eq!(
        h.state.save_target(),
        Some(current.as_path()),
        "a failed swap keeps the old document"
    );
    assert_eq!(h.state.cell_text(0, 0), "current");
    assert_eq!(h.state.cell_text(1, 0), "edit");
    assert!(
        current_auto.exists(),
        "a failed swap must leave the old document's autosave untouched"
    );

    // 修好新路徑的暫存檔後取回成功：舊文件的暫存檔才消失。
    autosave_fixture(&target, "recovered");
    assert!(!h.press(KeyCode::Char('r')));
    h.render();

    assert!(!compact(&h.buffer_text()).contains("當機還原"));
    assert_eq!(h.state.cell_text(0, 0), "recovered");
    assert_eq!(h.state.save_target(), Some(target.as_path()));
    assert!(
        !current_auto.exists(),
        "a successful forced swap deletes the old document's autosave"
    );
    assert!(
        target_auto.exists(),
        "recover keeps the recovered path's autosave until :w"
    );

    // 救援不入 undo、不進 `.` 重播：換文件接縫已清掉 repeat。
    h.press(KeyCode::Char('.'));
    assert_eq!(
        h.state.status(),
        Some("無可重複的動作"),
        "recovery must clear the dot-repeat register"
    );
    assert_eq!(h.state.cell_text(0, 0), "recovered");
}

#[test]
fn forced_new_to_a_recovered_path_cleans_the_old_documents_autosave() {
    let dir = TempDir::new("recovery-new-swap-cleanup");
    let current = main_fixture(&dir, "current.xlsx", "current");
    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", current.display())));
    edit_commit(&mut h, 1, 0, "edit");
    h.autosave_tick(SystemTime::now() + Duration::from_secs(61));
    let current_auto = dir.join(".current.autosave.xlsx");
    assert!(current_auto.exists());

    let (target, target_auto) = missing_main_with_autosave(&dir, "fresh.xlsx");
    assert!(!type_cmd(&mut h, &format!("new! {}", target.display())));
    h.render();
    assert!(compact(&h.buffer_text()).contains("當機還原"));
    assert!(
        current_auto.exists(),
        "the old autosave survives until success"
    );

    assert!(!h.press(KeyCode::Char('d')));
    h.render();

    assert!(!compact(&h.buffer_text()).contains("當機還原"));
    assert_eq!(h.state.save_target(), Some(target.as_path()));
    assert_eq!(h.state.cell_text(0, 0), "");
    let expected = format!("新檔：{}", target.display());
    assert_eq!(h.state.status(), Some(expected.as_str()));
    assert!(
        !target_auto.exists(),
        "discard deletes the target's autosave"
    );
    assert!(
        !current_auto.exists(),
        "a successful forced swap deletes the old document's autosave"
    );

    // 丟棄同樣走換文件接縫：不進 undo、不進 `.` 重播。
    h.press(KeyCode::Char('.'));
    assert_eq!(
        h.state.status(),
        Some("無可重複的動作"),
        "discard must clear the dot-repeat register"
    );
}

#[test]
fn bare_forced_new_cleans_the_old_documents_autosave() {
    let dir = TempDir::new("recovery-new-untitled-cleanup");
    let current = main_fixture(&dir, "current.xlsx", "current");
    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", current.display())));
    edit_commit(&mut h, 1, 0, "edit");
    h.autosave_tick(SystemTime::now() + Duration::from_secs(61));
    let current_auto = dir.join(".current.autosave.xlsx");
    assert!(current_auto.exists());

    assert!(!type_cmd(&mut h, "new!"));
    h.render();

    assert_eq!(h.state.status(), Some("新檔：未命名"));
    assert_eq!(h.state.save_target(), None);
    assert_eq!(h.state.cell_text(0, 0), "");
    assert!(
        !current_auto.exists(),
        "a successful :new! discard cleans the old document's autosave"
    );
}

// ---- 另存（#155） ----

/// 清空另存輸入列的預填文字（Backspace 在游標 0 時是 no-op）。
fn clear_save_as_input(h: &mut Harness, prefilled: &str) {
    for _ in 0..prefilled.chars().count() {
        h.press(KeyCode::Backspace);
    }
}

#[test]
fn s_prefills_a_free_path_and_enter_saves_a_clean_document() {
    let dir = TempDir::new("recovery-save-as");
    let (main, auto) = crashed_pair(&dir, "saved", "recovered");
    let new_path = dir.join("report.recovered.xlsx");
    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", main.display())));
    h.render();
    assert!(compact(&h.buffer_text()).contains("當機還原"));

    assert!(!h.press(KeyCode::Char('s')));
    h.render();
    let screen = compact(&h.buffer_text());

    assert!(
        screen.contains("另存為"),
        "the input row must appear under the modal: {screen}"
    );
    assert!(
        screen.contains(&new_path.display().to_string()),
        "the input row must be prefilled with <stem>.recovered.xlsx: {screen}"
    );
    assert!(
        screen.contains("[s]另存"),
        "the save-as choice must be on the modal: {screen}"
    );
    assert!(
        screen.contains("請選擇r／d／s"),
        "the prompt must offer all three choices: {screen}"
    );
    assert!(
        !new_path.exists(),
        "showing the prefill must not create the file"
    );

    assert!(!h.press(KeyCode::Enter));
    h.render();
    let screen = compact(&h.buffer_text());

    assert!(
        !screen.contains("當機還原"),
        "a successful save-as closes the modal: {screen}"
    );
    assert!(new_path.exists(), "Enter writes the recovered workbook");
    assert_eq!(h.state.save_target(), Some(new_path.as_path()));
    let saved = crate::io::load_workbook(&new_path).expect("saved workbook must be readable");
    assert_eq!(
        saved.sheets[0].get(0, 0).value,
        Value::Text("recovered".to_string())
    );
    assert_eq!(h.state.cell_text(0, 0), "recovered");
    assert!(
        !h.state.is_dirty(),
        "the just-written content is the clean baseline"
    );
    assert_eq!(h.state.undo_depth(), 0, "save-as must not enter undo");
    assert!(!auto.exists(), "save-as deletes the autosave");
    let expected = format!("已另存 {}", new_path.display());
    assert_eq!(h.state.status(), Some(expected.as_str()));
    assert!(
        !h.status_rows()[0].contains("[+]"),
        "the unsaved marker must be gone: {}",
        h.status_rows()[0]
    );

    // 主檔不動：另存不是存回原檔。
    let main_back = crate::io::load_workbook(&main).expect("main must stay readable");
    assert_eq!(
        main_back.sheets[0].get(0, 0).value,
        Value::Text("saved".to_string()),
        "save-as must not touch the main file"
    );
}

#[test]
fn s_default_path_skips_existing_recovered_names() {
    let dir = TempDir::new("recovery-save-as-free-slot");
    let (main, _auto) = crashed_pair(&dir, "saved", "recovered");
    std::fs::write(dir.join("report.recovered.xlsx"), b"taken").expect("occupy base slot");
    std::fs::write(dir.join("report.recovered-1.xlsx"), b"taken").expect("occupy -1 slot");
    let free = dir.join("report.recovered-2.xlsx");
    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", main.display())));

    assert!(!h.press(KeyCode::Char('s')));
    h.render();
    let screen = compact(&h.buffer_text());

    assert!(
        screen.contains(&free.display().to_string()),
        "the prefill must be the first free slot (report.recovered-2.xlsx): {screen}"
    );

    assert!(!h.press(KeyCode::Enter));
    assert!(free.exists());
    assert_eq!(h.state.save_target(), Some(free.as_path()));
    assert_eq!(
        std::fs::read(dir.join("report.recovered.xlsx")).expect("base slot intact"),
        b"taken",
        "the default prefill never overwrites"
    );
}

#[test]
fn a_manually_typed_existing_path_may_be_overwritten() {
    let dir = TempDir::new("recovery-save-as-overwrite");
    let (main, auto) = crashed_pair(&dir, "saved", "recovered");
    let chosen = dir.join("chosen.xlsx");
    let mut old = Workbook::new();
    old.sheets[0]
        .set(0, 0, ModelCell::from_input("old"))
        .expect("in-bounds cell");
    crate::io::save_workbook(&old, &chosen).expect("write existing target");
    let chosen_auto = autosave_fixture(&chosen, "stale");
    assert!(chosen_auto.exists(), "seed the target's own autosave");
    let prefill = format!("{}.recovered.xlsx", dir.join("report").display());
    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", main.display())));
    assert!(!h.press(KeyCode::Char('s')));
    clear_save_as_input(&mut h, &prefill);
    type_str(&mut h, &chosen.display().to_string());

    assert!(!h.press(KeyCode::Enter));
    h.render();

    assert!(!compact(&h.buffer_text()).contains("當機還原"));
    let back = crate::io::load_workbook(&chosen).expect("overwritten target must be readable");
    assert_eq!(
        back.sheets[0].get(0, 0).value,
        Value::Text("recovered".to_string()),
        "an explicitly typed existing path may be overwritten"
    );
    assert_eq!(h.state.save_target(), Some(chosen.as_path()));
    assert!(!auto.exists());
    assert!(
        !chosen_auto.exists(),
        "save-as clears the new target's own autosave like :w"
    );
}

#[test]
fn save_as_failure_keeps_the_input_row_and_keeps_the_text() {
    let dir = TempDir::new("recovery-save-as-failure");
    let (main, auto) = crashed_pair(&dir, "saved", "recovered");
    let bad = dir.join("bad.xls");
    let fixed = dir.join("bad.xlsx");
    let prefill = format!("{}.recovered.xlsx", dir.join("report").display());
    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", main.display())));
    assert!(!h.press(KeyCode::Char('s')));
    clear_save_as_input(&mut h, &prefill);
    type_str(&mut h, &bad.display().to_string());

    assert!(!h.press(KeyCode::Enter));
    h.render();
    let screen = compact(&h.buffer_text());

    assert!(
        screen.contains("當機還原"),
        "a failed save-as stays in the modal: {screen}"
    );
    assert!(
        screen.contains("另存失敗：") && screen.contains("只有.xlsx與.csv能存"),
        "the failure reason must be shown: {screen}"
    );
    assert!(
        screen.contains(&bad.display().to_string()),
        "the typed text must be kept for a retry: {screen}"
    );
    assert_eq!(h.state.save_target(), None, "no document swap on failure");
    assert!(
        auto.exists(),
        "a failed save-as must not delete the autosave"
    );
    assert!(!bad.exists(), "a rejected save target must not be created");

    // 改路徑重試：錯誤行在這次選擇時清除，成功後關閉 modal。
    h.press(KeyCode::Backspace);
    h.press(KeyCode::Backspace);
    h.press(KeyCode::Backspace);
    type_str(&mut h, "xlsx");
    assert!(!h.press(KeyCode::Enter));
    h.render();
    let screen = compact(&h.buffer_text());

    assert!(
        !screen.contains("當機還原"),
        "a fixed retry closes the modal: {screen}"
    );
    assert!(fixed.exists(), "the retry writes the xlsx");
    assert_eq!(h.state.save_target(), Some(fixed.as_path()));
    assert!(!auto.exists());
}

#[cfg(unix)]
#[test]
fn a_stuck_source_autosave_lands_the_save_as_with_a_note() {
    // #205／ADR-0053 §2：來源（原始主檔）的暫存檔清不掉是「成功＋加註」。
    // 目標檔已經寫出、內容安全；報失敗只會讓使用者重試同一個寫出。唯讀目錄
    // 讓刪除失敗，載入只需要讀，所以另存照樣寫得出來。
    use std::os::unix::fs::PermissionsExt;
    let log = LogSandbox::new();
    let source = TempDir::new("recovery-save-as-stuck-source");
    let (main, auto) = crashed_pair(&source, "saved", "recovered");
    let target_dir = TempDir::new("recovery-save-as-stuck-source-target");
    let target = target_dir.join("report.recovered.xlsx");
    let prefill = format!("{}.recovered.xlsx", source.join("report").display());
    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", main.display())));
    assert!(!h.press(KeyCode::Char('s')));
    clear_save_as_input(&mut h, &prefill);
    type_str(&mut h, &target.display().to_string());
    let mut perms = std::fs::metadata(source.path())
        .expect("source dir metadata")
        .permissions();
    perms.set_mode(0o555);
    std::fs::set_permissions(source.path(), perms).expect("make the source dir read-only");

    assert!(!h.press(KeyCode::Enter));
    h.render();
    let screen = compact(&h.buffer_text());

    assert!(
        !screen.contains("當機還原"),
        "a stuck source autosave still closes the modal: {screen}"
    );
    assert!(target.exists(), "the target must be written");
    let saved = crate::io::load_workbook(&target).expect("the target must be readable");
    assert_eq!(
        saved.sheets[0].get(0, 0).value,
        Value::Text("recovered".to_string())
    );
    assert_eq!(h.state.save_target(), Some(target.as_path()));
    assert!(
        !h.state.is_dirty(),
        "the write still lands a clean baseline"
    );
    assert_eq!(
        h.state.status(),
        Some(format!("已另存 {}（暫存檔清除失敗）", target.display()).as_str()),
        "a stuck source autosave is a note, not a failure"
    );
    assert!(auto.exists(), "the stuck autosave stays where it was");
    let log_text = log.text();
    assert!(
        log_text.contains("暫存檔清除失敗") && log_text.contains(&auto.display().to_string()),
        "the log line must name the autosave: {log_text}"
    );
}

#[test]
fn escape_returns_to_the_modal_without_writing() {
    let dir = TempDir::new("recovery-save-as-escape");
    let (main, auto) = crashed_pair(&dir, "saved", "recovered");
    let new_path = dir.join("report.recovered.xlsx");
    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", main.display())));
    assert!(!h.press(KeyCode::Char('s')));
    h.render();
    assert!(compact(&h.buffer_text()).contains("另存為"));

    assert!(!h.press(KeyCode::Esc));
    h.render();
    let screen = compact(&h.buffer_text());

    assert!(
        !screen.contains("另存為"),
        "Esc closes the input row: {screen}"
    );
    assert!(
        screen.contains("當機還原") && screen.contains("[r]取回"),
        "Esc returns to the modal: {screen}"
    );
    assert!(!new_path.exists(), "Esc must not write a file");
    assert_eq!(h.state.save_target(), None);
    assert!(auto.exists());

    // 回 modal 後仍可取回。
    assert!(!h.press(KeyCode::Char('r')));
    h.render();
    assert!(!compact(&h.buffer_text()).contains("當機還原"));
    assert_eq!(h.state.cell_text(0, 0), "recovered");
}

#[test]
fn the_autosave_timer_stays_paused_while_the_save_as_row_is_open() {
    // 目前文件 dirty；換到有較新暫存的路徑後開輸入列，計時器仍不得寫舊文件。
    let dir = TempDir::new("recovery-save-as-timer");
    let current = main_fixture(&dir, "current.xlsx", "current");
    let (target, _target_auto) = crashed_pair(&dir, "saved", "recovered");
    let current_auto = dir.join(".current.autosave.xlsx");
    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", current.display())));
    edit_commit(&mut h, 1, 0, "edit");
    assert!(h.state.is_dirty());
    assert!(!type_cmd(&mut h, &format!("e! {}", target.display())));
    h.render();
    assert!(compact(&h.buffer_text()).contains("當機還原"));

    assert!(!h.press(KeyCode::Char('s')));
    h.render();
    assert!(compact(&h.buffer_text()).contains("另存為"));
    h.autosave_tick(SystemTime::now() + Duration::from_secs(61));

    assert!(
        !current_auto.exists(),
        "the timer must stay paused while the input row is open"
    );
    assert_eq!(h.state.save_target(), Some(current.as_path()));
    assert!(h.state.is_dirty());
}

// ---- 舊暫存（#155） ----

#[test]
fn a_newer_main_file_keeps_the_older_autosave_without_a_prompt() {
    let dir = TempDir::new("recovery-older-autosave");
    let (main, auto) = crashed_pair(&dir, "saved", "recovered");
    // 主檔比暫存檔新：不提示、不刪（孤兒／過期暫存檔沒有清理機制）。
    set_mtime(&main, instant(1_000_002));
    let mut h = Harness::new(160, 20);

    assert!(!type_cmd(&mut h, &format!("e {}", main.display())));
    h.render();

    assert!(
        !compact(&h.buffer_text()).contains("當機還原"),
        "an older autosave must not prompt"
    );
    assert_eq!(h.state.cell_text(0, 0), "saved");
    assert_eq!(h.state.save_target(), Some(main.as_path()));
    let expected = format!("已開啟 {}", main.display());
    assert_eq!(h.state.status(), Some(expected.as_str()));
    assert!(
        auto.exists(),
        "an autosave older than the main file must not be deleted"
    );
}

#[test]
fn a_retry_replaces_the_previous_error_line() {
    // 壞主檔 + 壞暫存檔：丟棄失敗顯示開啟失敗，取回失敗只留暫存檔讀取失敗。
    let dir = TempDir::new("recovery-error-clear");
    let main = dir.join("report.xlsx");
    std::fs::write(&main, b"not an xlsx").expect("write corrupt main fixture");
    let auto = dir.join(".report.autosave.xlsx");
    std::fs::write(&auto, b"not an xlsx").expect("write corrupt autosave fixture");
    set_mtime(&main, instant(1_000_000));
    set_mtime(&auto, instant(1_000_001));
    let mut h = Harness::new(240, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", main.display())));
    h.render();

    assert!(
        !h.press(KeyCode::Char('d')),
        "a failure must not exit the TUI"
    );
    h.render();
    let screen = compact(&h.buffer_text());
    assert!(
        screen.contains("開啟失敗："),
        "the discard failure reason is missing: {screen}"
    );
    assert!(screen.contains("當機還原"));

    assert!(
        !h.press(KeyCode::Char('r')),
        "a failure must not exit the TUI"
    );
    h.render();
    let screen = compact(&h.buffer_text());
    assert!(
        screen.contains("暫存檔讀取失敗："),
        "the recover failure reason is missing: {screen}"
    );
    assert!(
        !screen.contains("開啟失敗："),
        "the previous choice's error line must be cleared: {screen}"
    );
    assert!(screen.contains("當機還原"), "failures never exit the modal");
    assert_eq!(h.state.save_target(), None, "failures swap no document");
    assert!(
        main.exists() && auto.exists(),
        "failures delete neither the main file nor the autosave"
    );
}

#[test]
fn forced_open_to_a_plain_path_cleans_the_old_documents_autosave() {
    // 沒有新路徑的 recovery、直接換文件的 `:e!`：成功後清舊文件的暫存檔。
    let dir = TempDir::new("recovery-direct-swap-cleanup");
    let current = main_fixture(&dir, "current.xlsx", "current");
    let other = main_fixture(&dir, "other.xlsx", "other");
    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", current.display())));
    edit_commit(&mut h, 1, 0, "edit");
    h.autosave_tick(SystemTime::now() + Duration::from_secs(61));
    let current_auto = dir.join(".current.autosave.xlsx");
    assert!(
        current_auto.exists(),
        "seed the current document's autosave"
    );

    assert!(!type_cmd(&mut h, &format!("e! {}", other.display())));
    h.render();

    assert!(!compact(&h.buffer_text()).contains("當機還原"));
    assert_eq!(h.state.cell_text(0, 0), "other");
    assert_eq!(h.state.save_target(), Some(other.as_path()));
    assert!(!h.state.is_dirty());
    assert!(
        !current_auto.exists(),
        "a direct forced swap deletes the old document's autosave"
    );
}

#[test]
fn recovered_csv_keeps_an_xlsx_autosave_and_w_saves_back_to_the_csv() {
    // #166 驗收：CSV 文件的 autosave 仍是 `.<檔名>.autosave.xlsx`；取回後
    // `:w` 沿用來源編碼寫回 `.csv`。
    let dir = TempDir::new("recovery-csv-save-back");
    let csv = write_big5_csv(&dir, "data.csv", "姓名\n小明\n");
    let auto = autosave_fixture(&csv, "recovered");
    assert_eq!(
        auto.file_name().and_then(|name| name.to_str()),
        Some(".data.autosave.xlsx"),
        "autosave stays xlsx even for a CSV document"
    );
    set_mtime(&csv, instant(1_000_000));
    set_mtime(&auto, instant(1_000_001));
    let mut h = Harness::new(200, 20);
    assert!(!type_cmd(
        &mut h,
        &format!("e ++enc=big5 {}", csv.display())
    ));
    h.render();
    assert!(compact(&h.buffer_text()).contains("當機還原"));

    assert!(!h.press(KeyCode::Char('r')));
    assert_eq!(h.state.cell_text(0, 0), "recovered");
    assert!(h.state.is_dirty());

    edit_commit(&mut h, 0, 0, "台北");
    assert!(!type_cmd(&mut h, "w"));
    assert_eq!(
        h.state.status(),
        Some(format!("已存檔 {}", csv.display()).as_str())
    );
    assert_eq!(
        std::fs::read(&csv).expect("read saved csv"),
        encoding_rs::BIG5.encode("台北\n").0.into_owned(),
        ":w after recovery must write the CSV with the source encoding"
    );
    assert!(!auto.exists(), "a successful :w clears the autosave");
}
