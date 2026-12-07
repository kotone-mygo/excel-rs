//! 文件（`Document`）的行為：六個安裝者收成一條安裝路徑（#184）與兩種存檔
//! 揭露的作用域（#185）。只經 [`Harness`] 送命令與按鍵，斷言可觀察的狀態與
//! 磁碟結果，不碰私有欄位或 helper。
//!
//! 兩種作用域：來源的事實（重建會丟掉讀取器沒帶進來的東西）每份文件只揭露
//! 一次；內容的事實（CSV 只寫作用中工作表、公式變值、不保留合併）以
//! `content_revision` 為鍵，內容一變就重新揭露。

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crossterm::event::KeyCode;

use crate::encoding::{FileEncoding, LineEnding, WriteConvention};
use crate::model::{Cell as ModelCell, MergeRect, Workbook};
use crate::test_support::{
    Harness, TempDir, compact, edit_commit, instant, put_text, select_rect, set_mtime, type_cmd,
    type_cmd_warns_source_disclosure, type_str,
};

// ---- 存檔揭露（#185） ----

/// 只有公式會丟的 CSV 揭露（逐字釘住使用者看到的句子）。
const CSV_FORMULAS: &str = "CSV 只寫值，公式會變成值。再 :w 確認";

/// 公式與合併都會丟的 CSV 揭露（逐字）。
const CSV_FORMULAS_MERGES: &str = "CSV 只寫值，公式會變成值；不保留合併。再 :w 確認";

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
fn csv_loss_is_disclosed_again_after_a_merge_only_edit() {
    // #185：合併是檔案內容（`commit::file_content`）但不進 `stale_diff`；
    // 只在空白格上合併時，提交接縫的「只改版面」分支也必須換內容世代，
    // 否則合併後的 `:w` 會靜默寫出從未被揭露的合併損失。
    let dir = TempDir::new("document-csv-merge");
    let mut h = Harness::new(200, 24);
    edit_commit(&mut h, 0, 0, "=1+1");
    let out = dir.join("book.csv");

    // 第一次：只揭露、不寫。
    assert!(!type_cmd(&mut h, &format!("w {}", out.display())));
    assert_eq!(h.state.status(), Some(CSV_FORMULAS));
    assert!(!out.exists(), "the disclosure must not write the CSV");

    // 只在空白格 B2:C3 上做視覺合併：沒有任何格值改變，但檔案內容變了。
    select_rect(&mut h, 1, 1, 2, 2);
    h.press(KeyCode::Char('M'));
    assert_eq!(
        h.state.workbook_snapshot().sheets[0].merges(),
        &[MergeRect::new(1, 1, 2, 2)],
        "setup: the merge must be the only file-content change"
    );

    assert!(!type_cmd(&mut h, &format!("w {}", out.display())));
    assert_eq!(
        h.state.status(),
        Some(CSV_FORMULAS_MERGES),
        "a merge-only edit must be disclosed again"
    );
    assert!(
        !out.exists(),
        "the re-disclosure must not write the merged content"
    );

    // 再下一次才寫出。
    assert!(!type_cmd(&mut h, &format!("w {}", out.display())));
    assert_eq!(h.state.status(), Some(saved(&out).as_str()));
    assert_eq!(std::fs::read(&out).expect("read csv"), b"2\n");
}

#[test]
fn source_disclosure_does_not_reappear_after_the_content_changes() {
    // #185（b）：來源的事實屬於文件、每份文件一次；改內容不是新的載入。
    let dir = TempDir::new("document-source-once");
    let path = write_xlsx(&dir, "book.xlsx", ModelCell::from_input("original"));
    let mut h = Harness::new(200, 24);
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));
    assert!(h.state.source_disclosure_pending());

    type_cmd_warns_source_disclosure(&mut h, "w");
    assert!(!h.state.source_disclosure_pending());
    assert!(!type_cmd(&mut h, "w"));
    assert_eq!(h.state.status(), Some(saved(&path).as_str()));

    edit_commit(&mut h, 1, 0, "=1+1");
    assert!(!type_cmd(&mut h, "w"));
    assert_eq!(
        h.state.status(),
        Some(saved(&path).as_str()),
        "a content change must not re-raise the source disclosure"
    );
    assert!(!h.state.source_disclosure_pending());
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
        "a refused target must not consume the source disclosure"
    );

    // 內容事實照樣在第一次 csv 目標時揭露（拒絕沒有先記下任何鍵）。
    let out = dir.join("out.csv");
    assert!(!type_cmd(&mut h, &format!("w {}", out.display())));
    assert_eq!(h.state.status(), Some(CSV_FORMULAS));
    assert!(!out.exists());
    assert!(
        h.state.source_disclosure_pending(),
        "the CSV disclosure must not consume the source one"
    );

    // 已經揭露的內容也不因再一次被拒而消失。
    assert!(!type_cmd(&mut h, &format!("w {}", refused.display())));
    assert!(h.state.source_disclosure_pending());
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
    h.stage_save_target(old.clone());
    edit_commit(&mut h, 0, 0, "draft");
    h.autosave_tick(SystemTime::now() + Duration::from_secs(61));
    assert!(old_autosave.exists(), "seed the old target's autosave");

    assert!(!type_cmd(&mut h, &format!("w {}", new.display())));

    assert_eq!(h.state.status(), Some(saved(&new).as_str()));
    assert!(new.exists());
    assert_eq!(h.state.save_target(), Some(new.as_path()));
    assert!(
        !old_autosave.exists(),
        "changing the save target clears the old target's autosave"
    );
    assert!(!h.state.is_dirty());
}

#[test]
fn a_failed_write_leaves_the_old_targets_autosave_intact() {
    // #185（f）：失敗的 `:w <新目標>` 不換存檔目標，也不清舊目標的暫存檔。
    let dir = TempDir::new("document-failed-old-autosave");
    let old = dir.join("old.xlsx");
    let old_autosave = dir.join(".old.autosave.xlsx");
    let broken = dir.join("missing").join("new.xlsx");
    let mut h = Harness::new(160, 24);
    h.stage_save_target(old.clone());
    edit_commit(&mut h, 0, 0, "draft");
    h.autosave_tick(SystemTime::now() + Duration::from_secs(61));
    assert!(old_autosave.exists(), "seed the old target's autosave");

    assert!(!type_cmd(&mut h, &format!("w {}", broken.display())));
    assert!(
        h.state
            .status()
            .is_some_and(|status| status.contains("寫入失敗")),
        "the failed write must surface, got: {:?}",
        h.state.status()
    );
    assert_eq!(
        h.state.save_target(),
        Some(old.as_path()),
        "a failed write must not move the save target"
    );
    assert!(
        h.state.is_dirty(),
        "a failed write must not move the baseline"
    );
    assert!(
        old_autosave.exists(),
        "a failed write must not clear the old target's autosave"
    );
}

#[test]
fn a_failed_write_leaves_the_baseline_target_and_source_disclosure_untouched() {
    // #185（f）：寫出失敗不認領基準、目標或任何揭露；後續 `:w` 行為不變。
    let dir = TempDir::new("document-failed-write");
    let source = write_xlsx(&dir, "source.xlsx", ModelCell::from_input("original"));
    let broken = dir.join("missing").join("out.csv");
    let mut h = Harness::new(200, 24);
    assert!(!type_cmd(&mut h, &format!("e {}", source.display())));
    assert!(h.state.source_disclosure_pending());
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
        h.state.save_target(),
        Some(source.as_path()),
        "a failed write must not move the save target"
    );
    assert!(
        h.state.is_dirty(),
        "a failed write must not move the baseline"
    );
    assert!(
        h.state.source_disclosure_pending(),
        "a failed write must not consume the source disclosure"
    );

    // 後續行為不變：無損 csv 直接寫，來源事實仍待第一次 xlsx 存檔。
    let csv = dir.join("out.csv");
    assert!(!type_cmd(&mut h, &format!("w {}", csv.display())));
    assert_eq!(h.state.status(), Some(saved(&csv).as_str()));
    assert!(csv.exists());
    assert!(h.state.source_disclosure_pending());
    let xlsx = dir.join("out.xlsx");
    type_cmd_warns_source_disclosure(&mut h, &format!("w {}", xlsx.display()));
    assert!(
        !xlsx.exists(),
        "the source disclosure must still warn first"
    );
    assert!(!type_cmd(&mut h, &format!("w {}", xlsx.display())));
    assert_eq!(h.state.status(), Some(saved(&xlsx).as_str()));
    assert!(!h.state.source_disclosure_pending());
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
        h.state.save_target(),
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

#[test]
fn source_disclosures_are_quoted_where_verified() {
    // 驗收要找的句子必須逐字出現在真的會用它的人面前：手動項目在 runbook，
    // pty 項目在各自的 case 常數。換文案時兩邊一起改，驗收才不會去找一段
    // 永遠不會出現的字（#200／#201）。
    let runbook = include_str!("../../docs/release.md");
    let save_case = include_str!("../../scripts/pty_cases/save_disclosure.py");
    let degraded_case = include_str!("../../scripts/pty_cases/save_disclosure_degraded.py");
    let checks = [
        (
            "docs/release.md",
            runbook,
            crate::status::SAVE_KEEP_MERGES_NO_STYLES,
        ),
        (
            "docs/release.md",
            runbook,
            crate::status::SAVE_DROP_MERGES_AND_STYLES,
        ),
        (
            "save_disclosure.py",
            save_case,
            crate::status::SAVE_KEEP_MERGES_AND_STYLES,
        ),
        (
            "save_disclosure_degraded.py",
            degraded_case,
            crate::status::SAVE_PARTIAL_MERGES,
        ),
    ];
    for (label, text, sentence) in checks {
        assert!(text.contains(sentence), "{label} must quote {sentence:?}");
    }
}

// ---- 六個安裝者（#184） ----

/// 空白簿的 A1 放指定格：安裝事實的預期值，獨立於讀取器的輸出。
fn sheet_with(text: &str) -> Workbook {
    let mut workbook = Workbook::new();
    workbook.sheets[0]
        .set(0, 0, ModelCell::from_input(text))
        .expect("fixture cell is in bounds");
    workbook
}

/// 六條入口共用的 fixture：同一份目錄、同一批檔案。
struct InstallFixtures {
    /// 目錄本身（`Drop` 時清掉所有 fixture）。
    _dir: TempDir,
    /// `:e <xlsx>` 的既有檔（A1 `opened`）。
    opened: PathBuf,
    /// `:new <path>` 的存檔目標（不存在）。
    new_path: PathBuf,
    /// 當機還原的主檔（A1 `saved`，暫存檔較新）。
    recovered_main: PathBuf,
    /// 另存 Enter 的目標（不存在）。
    save_as: PathBuf,
    /// 五條換文件入口前那份文件的存檔目標（非強制換文件不得動它的暫存檔）。
    previous: PathBuf,
    /// 上一份文件的暫存檔路徑。
    previous_autosave: PathBuf,
}

impl InstallFixtures {
    fn new() -> Self {
        let dir = TempDir::new("document-installs");
        let opened = dir.join("opened.xlsx");
        crate::io::save_workbook(&sheet_with("opened"), &opened).expect("write opened fixture");
        let recovered_main = dir.join("report.xlsx");
        crate::io::save_workbook(&sheet_with("saved"), &recovered_main)
            .expect("write recovery main fixture");
        let auto = crate::io::save_autosave(&sheet_with("recovered"), &recovered_main)
            .expect("write recovery autosave fixture");
        // 暫存檔比主檔新：`:e` 才進得了當機還原 modal。
        set_mtime(&recovered_main, instant(1_000_000));
        set_mtime(&auto, instant(1_000_001));
        let previous = dir.join("previous.xlsx");
        let previous_autosave = crate::io::autosave_path_for(&previous);
        Self {
            new_path: dir.join("draft.xlsx"),
            save_as: dir.join("moved.xlsx"),
            opened,
            recovered_main,
            previous,
            previous_autosave,
            _dir: dir,
        }
    }
}

/// 一條入口的安裝事實（`Install`）在畫面上可觀察的結果。
struct Installed {
    /// 安裝後的活頁簿內容。
    workbook: Workbook,
    /// 安裝後的存檔目標。
    path: Option<PathBuf>,
    /// 安裝後的寫出慣例（六條入口目前都隱含預設值）。
    convention: WriteConvention,
    /// 安裝後的未存檔狀態。
    dirty: bool,
    /// 安裝後是否還有來源事實待揭露。
    disclosure: bool,
    /// 入口設定的狀態列（啟動沒有）。
    status: Option<String>,
    /// 這條入口換掉了一份文件，所以剪貼簿／搜尋／開關應存活；啟動是建構，
    /// 沒有換文件可言。
    preserved_session: bool,
}

type InstallEntry = fn(&InstallFixtures) -> (Harness, Installed);

/// 五條換文件入口共同的「換文件前」狀態：剪貼簿、搜尋字串、vim／wrap
/// 開關、非 A1 游標、舊視窗錨點、一筆可丟棄的 redo，以及上一份文件的
/// 暫存檔（非強制換文件不得碰它）。
fn harness_before_install(f: &InstallFixtures) -> Harness {
    let mut h = Harness::new(200, 24);
    put_text(&mut h, 5, 0, "clip me");
    h.place_cursor(5, 0);
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('y'));
    assert!(h.state.clipboard().is_some(), "setup must fill clipboard");
    put_text(&mut h, 4, 0, "draft");
    h.press(KeyCode::Char('/'));
    type_str(&mut h, "draft");
    h.press(KeyCode::Enter);
    assert_eq!(h.state.search_query(), Some("draft"));
    h.press(KeyCode::Char('W'));
    assert!(h.state.wrap_enabled(), "setup must enable wrap");
    // 乾淨的目前文件，但留一筆 redo 與非 A1 游標：換文件必須清掉它們。
    h.stage_save_target(f.previous.clone());
    h.state.save().expect("write the previous document");
    assert!(!h.state.is_dirty());
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "old");
    h.press(KeyCode::Esc);
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.undo_depth(), 0);
    assert_eq!(h.state.redo_depth(), 1);
    assert!(!h.state.is_dirty());
    // undo 會清目前目標的暫存檔，所以鋪排放在 undo 之後：非強制換文件
    // 不得再動它。
    crate::io::save_autosave(&sheet_with("stale"), &f.previous)
        .expect("seed the previous document's autosave");
    assert!(!type_cmd(&mut h, "set vim off"));
    assert!(!h.state.vim_enabled(), "setup must turn vim off");
    h.place_cursor(2, 1);
    h.stage_viewport_anchor(3, 2);
    h
}

/// 1. 啟動：建構子自己安裝空白文件。
fn install_startup(_: &InstallFixtures) -> (Harness, Installed) {
    (
        Harness::new(200, 24),
        Installed {
            workbook: Workbook::new(),
            path: None,
            convention: WriteConvention::default(),
            dirty: false,
            disclosure: false,
            status: None,
            preserved_session: false,
        },
    )
}

/// 2. `:e <xlsx>` 開啟既有檔。
fn install_opened(f: &InstallFixtures) -> (Harness, Installed) {
    let mut h = harness_before_install(f);
    assert!(!type_cmd(&mut h, &format!("e {}", f.opened.display())));
    (
        h,
        Installed {
            workbook: sheet_with("opened"),
            path: Some(f.opened.clone()),
            convention: WriteConvention::default(),
            dirty: false,
            disclosure: true,
            status: Some(format!("已開啟 {}", f.opened.display())),
            preserved_session: true,
        },
    )
}

/// 3. `:new <path>` 建立有存檔目標的空白檔。
fn install_new_with_path(f: &InstallFixtures) -> (Harness, Installed) {
    assert!(!f.new_path.exists(), "setup: the new target must not exist");
    let mut h = harness_before_install(f);
    assert!(!type_cmd(&mut h, &format!("new {}", f.new_path.display())));
    (
        h,
        Installed {
            workbook: Workbook::new(),
            path: Some(f.new_path.clone()),
            convention: WriteConvention::default(),
            dirty: false,
            disclosure: false,
            status: Some(format!("新檔：{}", f.new_path.display())),
            preserved_session: true,
        },
    )
}

/// 4. `:new` 建立未命名空白檔。
fn install_new_untitled(f: &InstallFixtures) -> (Harness, Installed) {
    let mut h = harness_before_install(f);
    assert!(!type_cmd(&mut h, "new"));
    (
        h,
        Installed {
            workbook: Workbook::new(),
            path: None,
            convention: WriteConvention::default(),
            dirty: false,
            disclosure: false,
            status: Some("新檔：未命名".to_string()),
            preserved_session: true,
        },
    )
}

/// 5. 當機還原 `r`：取回未存檔內容，存檔目標仍是原路徑。
fn install_recovered(f: &InstallFixtures) -> (Harness, Installed) {
    let mut h = harness_before_install(f);
    assert!(!type_cmd(
        &mut h,
        &format!("e {}", f.recovered_main.display())
    ));
    h.render();
    assert!(
        compact(&h.buffer_text()).contains("當機還原"),
        "setup must reach the recovery modal"
    );
    assert!(!h.press(KeyCode::Char('r')));
    (
        h,
        Installed {
            workbook: sheet_with("recovered"),
            path: Some(f.recovered_main.clone()),
            convention: WriteConvention::default(),
            dirty: true,
            disclosure: true,
            status: Some(format!("已取回（未存檔） {}", f.recovered_main.display())),
            preserved_session: true,
        },
    )
}

/// 6. 當機還原另存 `s` Enter：寫出的內容就是乾淨的基準。
fn install_saved_as(f: &InstallFixtures) -> (Harness, Installed) {
    let mut h = harness_before_install(f);
    assert!(!type_cmd(
        &mut h,
        &format!("e {}", f.recovered_main.display())
    ));
    assert!(!h.press(KeyCode::Char('s')));
    let prefill = crate::io::recovered_path_for(&f.recovered_main);
    for _ in 0..prefill.to_string_lossy().chars().count() {
        h.press(KeyCode::Backspace);
    }
    type_str(&mut h, &f.save_as.display().to_string());
    assert!(!h.press(KeyCode::Enter));
    (
        h,
        Installed {
            workbook: sheet_with("recovered"),
            path: Some(f.save_as.clone()),
            convention: WriteConvention::default(),
            dirty: false,
            disclosure: false,
            status: Some(format!("已另存 {}", f.save_as.display())),
            preserved_session: true,
        },
    )
}

/// 六條入口：同一份 fixture、同一組斷言。
const INSTALL_ENTRIES: [(&str, InstallEntry); 6] = [
    ("startup", install_startup),
    (":e <xlsx>", install_opened),
    (":new <path>", install_new_with_path),
    (":new", install_new_untitled),
    ("recovery r", install_recovered),
    ("recovery s Enter", install_saved_as),
];

#[test]
fn every_install_entry_lands_the_same_reset_session_and_install_facts() {
    let fixtures = InstallFixtures::new();
    for (name, enter) in INSTALL_ENTRIES {
        let (mut h, expected) = enter(&fixtures);
        assert_eq!(
            h.state.workbook_snapshot(),
            expected.workbook,
            "{name}: installed workbook"
        );
        assert_eq!(
            h.state.save_target(),
            expected.path.as_deref(),
            "{name}: save target"
        );
        assert_eq!(
            h.state.write_convention(),
            expected.convention,
            "{name}: write convention"
        );
        assert_eq!(h.state.is_dirty(), expected.dirty, "{name}: dirty cache");
        assert_eq!(
            h.state.source_disclosure_pending(),
            expected.disclosure,
            "{name}: source disclosure"
        );
        assert_eq!(h.state.active_sheet(), 0, "{name}: active sheet");
        assert_eq!(h.state.cursor(), (0, 0), "{name}: cursor");
        assert_eq!(h.state.undo_depth(), 0, "{name}: undo stack");
        assert_eq!(h.state.redo_depth(), 0, "{name}: redo stack");
        assert_eq!(
            h.state.viewport(),
            crate::ui::viewport::Viewport::default(),
            "{name}: viewport resets"
        );
        if expected.preserved_session {
            assert!(h.state.clipboard().is_some(), "{name}: clipboard survives");
            assert_eq!(
                h.state.search_query(),
                Some("draft"),
                "{name}: search query survives"
            );
            assert!(!h.state.vim_enabled(), "{name}: vim toggle survives");
            assert!(h.state.wrap_enabled(), "{name}: wrap toggle survives");
            assert!(
                fixtures.previous_autosave.exists(),
                "{name}: a non-forced install must not touch an autosave file"
            );
        } else {
            assert!(h.state.clipboard().is_none(), "{name}: startup clipboard");
            assert_eq!(h.state.search_query(), None, "{name}: startup search");
            assert!(h.state.vim_enabled(), "{name}: startup vim default");
            assert!(!h.state.wrap_enabled(), "{name}: startup wrap default");
        }
        h.render();
        match &expected.status {
            Some(status) => {
                assert_eq!(h.state.status(), Some(status.as_str()), "{name}: status");
                assert!(
                    h.status_rows()[0].contains(status.as_str()),
                    "{name}: status line, got {:?}",
                    h.status_rows()[0]
                );
            }
            None => assert_eq!(h.state.status(), None, "{name}: status"),
        }
    }
}

#[test]
fn a_csv_source_convention_is_installed_through_open_and_written_back() {
    // #184 安裝事實：六條入口的預設值之外，`:e` 必須把來源 CSV 的非預設
    // 寫出慣例（UTF-8 BOM＋CRLF）裝進文件；`:w <新目標>` 照它寫出。
    let dir = TempDir::new("document-csv-convention");
    let source = dir.join("source.csv");
    std::fs::write(&source, b"\xEF\xBB\xBFname,note\r\nalpha,ok\r\n")
        .expect("write the csv fixture");
    let mut h = Harness::new(200, 24);
    assert!(!type_cmd(&mut h, &format!("e {}", source.display())));
    let convention = WriteConvention {
        encoding: FileEncoding::Utf8,
        bom: true,
        eol: LineEnding::CrLf,
    };
    assert_eq!(
        h.state.write_convention(),
        convention,
        ":e installs the source CSV's convention"
    );

    edit_commit(&mut h, 1, 1, "changed");
    let out = dir.join("out.csv");
    assert!(!type_cmd(&mut h, &format!("w {}", out.display())));
    assert_eq!(h.state.status(), Some(saved(&out).as_str()));
    assert_eq!(
        h.state.write_convention(),
        convention,
        ":w keeps the installed convention"
    );
    assert_eq!(
        std::fs::read(&out).expect("read the written csv"),
        b"\xEF\xBB\xBFname,note\r\nalpha,changed\r\n",
        "the BOM and CRLF must follow the source"
    );
}

#[test]
fn a_failed_forced_install_leaves_the_document_and_autosave_untouched() {
    let dir = TempDir::new("document-install-failure");
    let current = write_xlsx(&dir, "current.xlsx", ModelCell::from_input("current"));
    let replacement = write_xlsx(
        &dir,
        "replacement.xlsx",
        ModelCell::from_input("replacement"),
    );
    let unparseable = dir.join("unparseable.xlsx");
    std::fs::write(&unparseable, b"not an xlsx").expect("write an unparseable fixture");

    let mut h = Harness::new(200, 24);
    assert!(!type_cmd(&mut h, &format!("e {}", current.display())));
    assert!(h.state.source_disclosure_pending());
    edit_commit(&mut h, 1, 0, "edit");
    h.autosave_tick(SystemTime::now() + Duration::from_secs(61));
    let autosave = crate::io::autosave_path_for(&current);
    assert!(autosave.exists(), "seed the current document's autosave");
    let workbook = h.state.workbook_snapshot();
    let bytes = std::fs::read(&autosave).expect("read autosave");
    let modified = std::fs::metadata(&autosave)
        .expect("autosave metadata")
        .modified()
        .expect("autosave mtime");

    // 存在但解析不了的檔：載入失敗，安裝不得發生。
    assert!(!type_cmd(&mut h, &format!("e! {}", unparseable.display())));
    assert!(
        h.state
            .status()
            .is_some_and(|status| status.contains("開啟失敗")),
        "the load failure must surface, got: {:?}",
        h.state.status()
    );
    assert_eq!(
        h.state.workbook_snapshot(),
        workbook,
        "a failed install must keep the current workbook"
    );
    assert_eq!(
        h.state.save_target(),
        Some(current.as_path()),
        "a failed install must keep the save target"
    );
    assert!(
        h.state.is_dirty(),
        "a failed install must keep the dirty answer"
    );
    assert!(
        h.state.source_disclosure_pending(),
        "a failed install must keep the source disclosure"
    );
    assert_eq!(
        std::fs::read(&autosave).expect("reread autosave"),
        bytes,
        "a failed install must not rewrite the autosave"
    );
    assert_eq!(
        std::fs::metadata(&autosave)
            .expect("autosave metadata again")
            .modified()
            .expect("autosave mtime again"),
        modified,
        "a failed install must not touch the autosave"
    );

    // 強制清掃只在安裝成功之後：成功換檔才清被丟棄文件的暫存檔。
    assert!(!type_cmd(&mut h, &format!("e! {}", replacement.display())));
    assert_eq!(h.state.save_target(), Some(replacement.as_path()));
    assert!(!h.state.is_dirty());
    assert!(
        !autosave.exists(),
        "a successful forced install clears the discarded document's autosave"
    );
}
