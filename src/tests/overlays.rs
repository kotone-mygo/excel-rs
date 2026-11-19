//! 按鍵一覽與公式速查覆蓋。
//!
//! #131 從 `src/tests.rs` 依區域拆出；行為與介面不變。

use crossterm::event::{KeyCode, KeyModifiers};

use crate::test_support::*;
use crate::vim::Mode;

// ---- 按鍵一覽覆蓋（?） ----

#[test]
fn help_overlay_opens_in_normal_with_header_and_nav_entries() {
    // #21：Normal 下 `?` 開啟一覽，畫面含三欄標頭與 hjkl/gg/G。
    let mut h = Harness::new(80, 20);
    assert!(!h.state.help_visible());
    h.press(KeyCode::Char('?'));
    assert!(h.state.help_visible(), "Normal ? must open help overlay");
    h.render();
    let text = h.buffer_text();
    let compact: String = text.chars().filter(|c| *c != ' ').collect();
    for want in ["按鍵", "動作", "說明"] {
        assert!(
            compact.contains(want),
            "help must show header {want}:\n{text}"
        );
    }
    assert!(text.contains("hjkl"), "help must list hjkl:\n{text}");
    assert!(text.contains("gg"), "help must list gg:\n{text}");
    assert!(text.contains('G'), "help must list G:\n{text}");
    assert!(
        text.contains('|'),
        "help must render three-col separator |:\n{text}"
    );
    // 全螢幕覆蓋：底層狀態列標記被遮住。
    assert!(
        !text.contains("[N]") && !text.contains("[V]"),
        "help must cover grid status line:\n{text}"
    );
}

#[test]
fn help_overlay_documents_explicit_encoding_on_the_e_entry() {
    // #138／#140：`?` 一覽的 `:e [路徑]` 條目 key 保持穩定（CODING_STANDARDS
    // Help directory），desc 要說得出 CSV 可用 `++enc=編碼`。
    let mut h = Harness::new(200, 80);
    h.press(KeyCode::Char('?'));
    assert!(h.state.help_visible());
    h.render();
    let text = h.buffer_text();
    let entry = text
        .lines()
        .find(|line| compact(line).contains(":e[路徑]"))
        .unwrap_or_else(|| panic!("help overlay must list the :e entry:\n{text}"));
    assert!(
        compact(entry).contains("++enc=編碼"),
        "the :e entry must mention ++enc= for CSV:\n{entry}"
    );
    assert!(
        compact(entry).contains(":e!強制"),
        "the :e entry must keep the :e! forcing hint:\n{entry}"
    );
}

#[test]
fn help_overlay_close_clears_first_frame_without_remnants() {
    // #74：關閉說明覆蓋後的第一幀須與主迴圈同策全量重繪；舊 harness 只在
    // 覆蓋可見時清除，關閉後首幀會留下說明文字（diff 只覆寫有畫到的格）。
    // A2 放寬字元：正常畫面的寬字元尾格會被 diff 跳過，若未清除覆蓋前的
    // 緩衝，尾格會留下說明列的「導」字（寬字元殘影）。
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 1, 0, "你");
    h.press(KeyCode::Char('?'));
    assert!(h.state.help_visible());
    h.render();
    let open = h.buffer_text();
    assert!(
        compact(&open).contains(&compact(crate::vim::HELP_TITLE)),
        "help overlay must render its title while open:\n{open}"
    );

    h.press(KeyCode::Esc);
    assert!(!h.state.help_visible());
    h.render();
    let text = h.buffer_text();
    let compact_text = compact(&text);

    // 獨立基準：同尺寸、同狀態的乾淨 harness 首幀；殘影會使兩者不同。
    let mut baseline = Harness::new(80, 20);
    put_text(&mut baseline, 1, 0, "你");
    baseline.render();
    assert_eq!(
        text,
        baseline.buffer_text(),
        "first frame after closing help must be fully repainted:\n{text}"
    );
    for remnant in [crate::vim::HELP_TITLE, crate::vim::VIM_REQUIRED] {
        assert!(
            !compact_text.contains(&compact(remnant)),
            "first frame after closing help must not keep {remnant:?}:\n{text}"
        );
    }
    assert!(
        !text.contains("hjkl"),
        "first frame after closing help must not keep help entries:\n{text}"
    );
    // 舊 harness 的寬字元尾格殘影：A2「你」的下一格會留著說明列的「導」。
    assert!(
        !text.contains('導'),
        "wide-character trailing cell must not retain help text:\n{text}"
    );
    assert!(
        text.contains("[N]"),
        "restored frame must show the status line:\n{text}"
    );
}

#[test]
fn help_overlay_opens_in_visual_and_closes_back_to_cursor_without_quit() {
    // #21：Visual 下 `?` 也能開啟；Esc/?/q 皆關閉且回到原游標，q 不離開主迴圈。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('l'));
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(h.state.cursor(), (1, 1));
    let anchor = h.state.selection().anchor;
    assert_eq!(anchor, Some((0, 0)));

    h.press(KeyCode::Char('?'));
    assert!(h.state.help_visible(), "Visual ? must open help");
    assert_eq!(h.state.cursor(), (1, 1));

    h.press(KeyCode::Esc);
    assert!(!h.state.help_visible(), "Esc must close help");
    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(h.state.cursor(), (1, 1));
    assert_eq!(h.state.selection().anchor, anchor);

    h.press(KeyCode::Char('?'));
    assert!(h.state.help_visible());
    h.press(KeyCode::Char('?'));
    assert!(!h.state.help_visible(), "? must close help");
    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(h.state.cursor(), (1, 1));
    assert_eq!(h.state.selection().anchor, anchor);

    h.press(KeyCode::Char('?'));
    assert!(h.state.help_visible());
    let quit = h.press(KeyCode::Char('q'));
    assert!(!quit, "q closing help must not quit main loop");
    assert!(!h.state.help_visible(), "q must close help");
    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(h.state.cursor(), (1, 1));
    assert_eq!(h.state.selection().anchor, anchor);

    // Normal 下 q 關閉同樣不離開，且游標原位。
    h.press(KeyCode::Esc);
    assert_eq!(h.state.mode(), Mode::Normal);
    h.place_cursor(4, 2);
    h.press(KeyCode::Char('?'));
    assert!(h.state.help_visible());
    let quit2 = h.press(KeyCode::Char('q'));
    assert!(!quit2, "q closing help in Normal must not quit");
    assert!(!h.state.help_visible());
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor(), (4, 2));
}

#[test]
fn help_overlay_toggle_is_readonly() {
    // #21：一覽唯讀，不改活頁簿、工作表、游標、錨點與未存檔狀態。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "v");
    // 以真實編輯弄髒（A2），不用手寫旗標；A1 保留給下方內容斷言。
    h.place_cursor(1, h.state.cursor().1);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "dirty");
    h.press(KeyCode::Esc);
    assert!(h.state.is_dirty(), "setup edit must dirty");
    h.place_cursor(2, 3);
    let wb = h.state.workbook_snapshot();
    let sheet = h.state.active_sheet();
    let anchor = h.state.selection().anchor;
    let undo_len = h.state.undo_depth();

    h.press(KeyCode::Char('?'));
    assert!(h.state.help_visible());
    // 一覽內移動鍵不動游標（其餘鍵忽略）。
    h.press(KeyCode::Char('l'));
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.cursor(), (2, 3));
    h.render();
    let text = h.buffer_text();
    assert!(
        text.contains("hjkl"),
        "help must render while open:\n{text}"
    );

    h.press(KeyCode::Esc);
    assert!(!h.state.help_visible());
    assert_eq!(
        h.state.workbook_snapshot(),
        wb,
        "help must not mutate workbook"
    );
    assert_eq!(h.state.active_sheet(), sheet, "help must not switch sheet");
    assert_eq!(h.state.cursor(), (2, 3));
    assert_eq!(h.state.selection().anchor, anchor);
    assert!(h.state.is_dirty(), "help must not clear dirty flag");
    assert_eq!(h.state.undo_depth(), undo_len);
    assert_eq!(h.state.cell_text(0, 0), "v");

    // 乾淨態開關不誤設髒。
    let mut h2 = Harness::new(80, 20);
    assert!(!h2.state.is_dirty());
    h2.press(KeyCode::Char('?'));
    assert!(h2.state.help_visible());
    h2.press(KeyCode::Char('q'));
    assert!(!h2.state.help_visible());
    assert!(!h2.state.is_dirty(), "help must not dirty a clean buffer");
}

#[test]
fn help_overlay_shows_six_groups_combos_and_vim_markers() {
    // #22 主切面：一覽呈現六群全量條目，含組合鍵與 Vim 標註。
    // 高終端機容納全量（捲動為 #23，小高度截斷屬預期）。
    // 目錄現有 87 條＋6 群＋2 行標頭＝95 行（#167 review 把 M／:merge／
    // :unmerge 併成一列；#194 再加 `f` 填滿；#195 書籤再加 5 條；#197 的
    // `s` 清空並編輯再加一條）。120×98 的可視高度 95 行剛好容納全量；矮窗
    // 捲動仍由 #23 承擔。
    let mut h = Harness::new(120, 100);
    h.press(KeyCode::Char('?'));
    assert!(h.state.help_visible());
    h.render();
    let text = h.buffer_text();
    let compact: String = text.chars().filter(|c| *c != ' ').collect();
    // 三欄標頭（沿 #21 手法，去空白後比對寬字元）。
    for want in ["按鍵", "動作", "說明"] {
        assert!(
            compact.contains(want),
            "help must show header {want}:\n{text}"
        );
    }
    // 六群標題全量。
    for g in [
        "Normal 導覽",
        "Visual 與剪貼結構",
        "Insert",
        "命令列與搜尋輸入",
        "全域",
        "命令區",
    ] {
        let nospace: String = g.chars().filter(|c| *c != ' ').collect();
        assert!(
            text.contains(g) || compact.contains(nospace.as_str()),
            "help must show group {g}:\n{text}"
        );
    }
    // 組合鍵兩鍵序列。
    for k in ["gg", "gt", "ri", "ro", "rd", "ci", "co", "cd"] {
        assert!(text.contains(k), "help must list combo {k}:\n{text}");
    }
    // Vim 標註代表字串（兩種皆須出現；寬字元佔 2 欄，去空白後比對）。
    assert!(
        text.contains("需 Vim") || compact.contains("需Vim"),
        "help must mark 需 Vim 開啟:\n{text}"
    );
    assert!(
        compact.contains("開關無關"),
        "help must mark 開關無關:\n{text}"
    );
    // 命令區代表條目。
    for k in [":w", ":q", ":wq", "set vim", "/"] {
        assert!(text.contains(k), "help command zone must list {k}:\n{text}");
    }
    assert!(
        text.contains('|'),
        "help must render col separator |:\n{text}"
    );
}

#[test]
fn help_overlay_scrolls_with_jk_arrows_and_clamps() {
    // #23：小高度下 j/k/↑/↓ 改變可見條目，頂底超界夾取不 panic。
    let mut h = Harness::new(80, 10);
    h.press(KeyCode::Char('?'));
    assert!(h.state.help_visible());
    h.render();
    let top_text = h.buffer_text();
    // 同偏移重繪必須穩定（除錯用：若此斷言失敗，渲染層有殘留）。
    h.render();
    assert_eq!(top_text, h.buffer_text(), "double render must be stable");
    assert!(top_text.contains("hjkl"), "top must show hjkl:\n{top_text}");
    // j 下滾一列，畫面必變。
    h.press(KeyCode::Char('j'));
    h.render();
    let scrolled = h.buffer_text();
    assert_ne!(top_text, scrolled, "j must change visible help entries");
    // k 回頂。
    h.press(KeyCode::Char('k'));
    h.render();
    assert_eq!(top_text, h.buffer_text(), "k must scroll back to top");
    // 方向鍵同理。
    h.press(KeyCode::Down);
    h.render();
    assert_ne!(top_text, h.buffer_text(), "Down must scroll");
    h.press(KeyCode::Up);
    h.render();
    assert_eq!(top_text, h.buffer_text(), "Up must scroll back");
    // 頂部超界夾取不 panic，仍停頂。
    for _ in 0..10 {
        h.press(KeyCode::Char('k'));
        h.press(KeyCode::Up);
    }
    h.render();
    assert_eq!(top_text, h.buffer_text(), "top clamp must stay");
    // 底部超界夾取不 panic，到底顯示命令區。
    for _ in 0..200 {
        h.press(KeyCode::Char('j'));
    }
    h.render();
    let bottom = h.buffer_text();
    assert!(
        compact(&bottom).contains("上個命中"),
        "bottom must show the last help entry:\n{bottom}"
    );
    h.press(KeyCode::Char('j'));
    h.press(KeyCode::Down);
    h.render();
    assert_eq!(bottom, h.buffer_text(), "bottom clamp must stay");
}

#[test]
fn help_overlay_half_page_and_resize_reclamps() {
    // #23：半頁鍵翻半頁，縮放視窗後重夾取不 panic。
    let mut h = Harness::new(80, 12);
    h.press(KeyCode::Char('?'));
    h.render();
    let top = h.buffer_text();
    h.press_with_mods(KeyCode::Char('d'), KeyModifiers::CONTROL);
    h.render();
    let half = h.buffer_text();
    assert_ne!(top, half, "Ctrl-D must half-page scroll");
    h.press_with_mods(KeyCode::Char('u'), KeyModifiers::CONTROL);
    h.render();
    assert_eq!(top, h.buffer_text(), "Ctrl-U must scroll back");
    // 到底後放大：重夾取不 panic，畫面仍合法。
    for _ in 0..200 {
        h.press(KeyCode::Char('j'));
    }
    h.render();
    assert!(compact(&h.buffer_text()).contains("上個命中"));
    h.resize(80, 30);
    h.render();
    let enlarged = h.buffer_text();
    assert!(
        enlarged.contains('|'),
        "enlarged help must render:\n{enlarged}"
    );
    // 再縮小：仍可捲且不 panic。
    h.resize(80, 10);
    h.render();
    let shrunk = h.buffer_text();
    assert!(shrunk.contains('|'), "shrunk help must render:\n{shrunk}");
    for _ in 0..5 {
        h.press(KeyCode::Char('k'));
    }
    h.render();
}

#[test]
fn help_overlay_scroll_is_readonly_and_returns_cursor() {
    // #23：捲動不改簿/游標/選取，關閉後原位返回。
    let mut h = Harness::new(80, 10);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "x");
    h.press(KeyCode::Esc);
    assert!(h.state.is_dirty(), "setup edit must dirty");
    h.place_cursor(3, 2);
    let wb = h.state.workbook_snapshot();
    let sheet = h.state.active_sheet();
    h.press(KeyCode::Char('?'));
    assert!(h.state.help_visible());
    h.press(KeyCode::Char('j'));
    h.press_with_mods(KeyCode::Char('d'), KeyModifiers::CONTROL);
    h.press(KeyCode::Down);
    h.render();
    assert_eq!(h.state.cursor(), (3, 2));
    assert_eq!(h.state.workbook_snapshot(), wb);
    assert_eq!(h.state.active_sheet(), sheet);
    assert!(h.state.is_dirty());
    assert_eq!(h.state.mode(), Mode::Normal);
    h.press(KeyCode::Esc);
    assert!(!h.state.help_visible());
    assert_eq!(h.state.cursor(), (3, 2));
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.workbook_snapshot(), wb);
    assert!(h.state.is_dirty());
    // 重開由頂開始（偏移歸零）。
    h.press(KeyCode::Char('?'));
    assert!(h.state.help_visible());
    assert_eq!(h.state.help_scroll(), 0);
    h.render();
    assert!(h.buffer_text().contains("hjkl"));
    h.press(KeyCode::Esc);

    // Visual 下捲動仍保留錨點，關閉後原位返回。
    let mut v = Harness::new(80, 10);
    v.press(KeyCode::Char('v'));
    v.press(KeyCode::Char('l'));
    assert_eq!(v.state.mode(), Mode::Visual);
    let anchor = v.state.selection().anchor;
    let cursor = v.state.cursor();
    v.press(KeyCode::Char('?'));
    assert!(v.state.help_visible());
    v.press(KeyCode::Char('j'));
    v.press(KeyCode::Down);
    v.render();
    assert_eq!(v.state.cursor(), cursor);
    assert_eq!(v.state.selection().anchor, anchor);
    v.press(KeyCode::Esc);
    assert!(!v.state.help_visible());
    assert_eq!(v.state.mode(), Mode::Visual);
    assert_eq!(v.state.cursor(), cursor);
    assert_eq!(v.state.selection().anchor, anchor);
}

#[test]
fn help_mode_semantics_insert_cmdline_question_is_text() {
    // #24：Insert / 命令列 / 搜尋輸入內按 `?` 只輸入文字，不開一覽。
    let mut h = Harness::new(80, 20);
    // Insert 內 `?` 為輸入問號。
    h.press(KeyCode::Char('i'));
    assert_eq!(h.state.mode(), Mode::Insert);
    h.press(KeyCode::Char('?'));
    assert!(
        !h.state.help_visible(),
        "Insert ? must not open help overlay"
    );
    assert_eq!(h.state.mode(), Mode::Insert);
    assert_eq!(editing(&h.state).text(), "?");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cell_text(0, 0), "?");

    // 命令列內 `?` 為輸入問號（`:w?` 不受干擾）。
    let mut c = Harness::new(80, 20);
    c.press(KeyCode::Char(':'));
    assert_eq!(c.state.mode(), Mode::CommandLine);
    c.press(KeyCode::Char('?'));
    assert!(
        !c.state.help_visible(),
        "CommandLine ? must not open help overlay"
    );
    assert_eq!(c.state.mode(), Mode::CommandLine);
    assert_eq!(c.state.cmdline_text(), "?");
    c.press(KeyCode::Esc);
    assert_eq!(c.state.mode(), Mode::Normal);
    assert!(!c.state.help_visible());

    // 搜尋輸入內 `?` 為輸入問號。
    let mut s = Harness::new(80, 20);
    s.press(KeyCode::Char('/'));
    assert_eq!(s.state.mode(), Mode::Search);
    s.press(KeyCode::Char('?'));
    assert!(
        !s.state.help_visible(),
        "Search ? must not open help overlay"
    );
    assert_eq!(s.state.mode(), Mode::Search);
    assert_eq!(s.state.cmdline_text(), "?");
    s.press(KeyCode::Esc);
    assert_eq!(s.state.mode(), Mode::Normal);
    assert!(!s.state.help_visible());
}

#[test]
fn help_opens_with_vim_off_and_marks_vim() {
    // #24：Vim 關閉時 Normal / Visual 按 `?` 仍可開啟，且 Vim 標註正確。
    // #26：對齊後表格總顯示寬約九十格，80 欄窄窗右側截斷為已知取捨；
    // 標註可見性改以容納全寬的視窗斷言（窄窗不斷言另見 #27）。
    let mut h = Harness::new(100, 20);
    h.state.set_vim(false);
    assert!(!h.state.vim_enabled());
    assert_eq!(h.state.mode(), Mode::Normal);
    h.press(KeyCode::Char('?'));
    assert!(h.state.help_visible(), "vim off Normal ? must open help");
    h.render();
    let text = h.buffer_text();
    let compact: String = text.chars().filter(|c| *c != ' ').collect();
    assert!(text.contains("hjkl"), "help must list hjkl:\n{text}");
    assert!(
        text.contains("需 Vim") || compact.contains("需Vim"),
        "help must mark 需 Vim 開啟:\n{text}"
    );
    assert!(
        compact.contains("開關無關"),
        "help must mark 開關無關:\n{text}"
    );
    h.press(KeyCode::Esc);
    assert!(!h.state.help_visible());
    assert_eq!(h.state.mode(), Mode::Normal);
    assert!(!h.state.vim_enabled());

    // 可達路徑：Visual 中 Ctrl-Alt-O 關 Vim（退回 Normal）後 `?` 仍可開啟。
    let mut r = Harness::new(80, 20);
    r.press(KeyCode::Char('v'));
    assert_eq!(r.state.mode(), Mode::Visual);
    r.press_with_mods(
        KeyCode::Char('o'),
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    );
    assert!(!r.state.vim_enabled());
    assert_eq!(r.state.mode(), Mode::Normal);
    r.press(KeyCode::Char('?'));
    assert!(
        r.state.help_visible(),
        "after vim toggle off, ? must still open help"
    );
    r.press(KeyCode::Esc);
    assert!(!r.state.help_visible());

    // Vim 關閉 + Visual 不可達：`set_vim(false)` 會退出 Visual，且 Vim 關閉後
    // `v` 不再進 Visual。此狀態沒有使用者路徑，依 #76 約定不鋪排、不新增 hook；
    // Vim-off 的標註已由上方 Normal 路徑的全寬視窗斷言釘住。
}

#[test]
fn help_visual_selection_return_is_preserved_and_documented() {
    // #24：Visual 下開關一覽的選取返回語義確定（保留）且有測試鎖定，
    // 並在一覽說明中寫明（`選取保留`）。
    // 高終端機容納全量（沿 #22 手法，小高度截斷屬預期，捲動見 #23）。
    let mut h = Harness::new(100, 80);
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('l'));
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.mode(), Mode::Visual);
    let anchor = h.state.selection().anchor;
    assert_eq!(anchor, Some((0, 0)));
    let cursor = h.state.cursor();
    assert_eq!(cursor, (1, 1));

    h.press(KeyCode::Char('?'));
    assert!(h.state.help_visible());
    // 開啟期間錨點與游標不動。
    assert_eq!(h.state.selection().anchor, anchor);
    assert_eq!(h.state.cursor(), cursor);
    h.render();
    let text = h.buffer_text();
    let compact: String = text.chars().filter(|c| *c != ' ').collect();
    assert!(
        compact.contains("選取保留"),
        "help must document selection preservation:\n{text}"
    );

    // Esc 關閉：模式/錨點/游標原位返回。
    h.press(KeyCode::Esc);
    assert!(!h.state.help_visible());
    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(h.state.selection().anchor, anchor);
    assert_eq!(h.state.cursor(), cursor);

    // `?` 關閉同樣保留。
    h.press(KeyCode::Char('?'));
    assert!(h.state.help_visible());
    h.press(KeyCode::Char('?'));
    assert!(!h.state.help_visible());
    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(h.state.selection().anchor, anchor);
    assert_eq!(h.state.cursor(), cursor);

    // `q` 關閉不離開主迴圈，同樣保留。
    h.press(KeyCode::Char('?'));
    assert!(h.state.help_visible());
    let quit = h.press(KeyCode::Char('q'));
    assert!(!quit, "q closing help must not quit main loop");
    assert!(!h.state.help_visible());
    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(h.state.selection().anchor, anchor);
    assert_eq!(h.state.cursor(), cursor);

    // 返回後選取範圍顯示回到狀態列。
    h.render();
    let back = h.buffer_text();
    assert!(
        back.contains("A1:B2"),
        "status must show restored range A1:B2:\n{back}"
    );
}

#[test]
fn colon_help_keeps_commands_and_points_to_overlay() {
    // #24：`:help` 仍含原命令字串並新增 `?` 指引；一覽含命令區。
    let mut h = Harness::new(80, 20);
    assert!(!type_cmd(&mut h, "help"));
    assert_eq!(h.state.mode(), Mode::Normal);
    let msg = h.state.status().unwrap_or_default().to_string();
    for want in [":w", ":e", ":q", ":wq", ":help", "set vim", "/"] {
        assert!(msg.contains(want), "help must mention {want}, got: {msg}");
    }
    assert!(
        msg.contains('?'),
        "help must point to ? overlay, got: {msg}"
    );
    let compact: String = msg.chars().filter(|c| *c != ' ').collect();
    assert!(
        compact.contains("按鍵綁定"),
        "help must name 按鍵綁定一覽, got: {msg}"
    );
    assert!(
        msg.contains(crate::format::SAVE_TARGET_REASON),
        "help must carry the save-target rule, got: {msg}"
    );
    h.render();
    let text = h.buffer_text();
    let compact: String = text.chars().filter(|c| *c != ' ').collect();
    // #129：格式清單放在訊息開頭，80 欄的狀態列就看得到前段；
    // 完整命令清單、存檔規則與 `?` 指引已在 `state.status()` 斷言。
    assert!(
        compact.contains("xlsx/…/csv"),
        "help must render the format list in the status bar:\n{text}"
    );

    // 一覽命令區列出存檔離開與開關設定（含搜尋走訪 n/N，沿 #20 故事 14）。
    // #167 review 目錄為 80 條（88 行）；#194 再加一條、#195 書籤五條、
    // #197 的 `s` 一條、#198 的凍結兩條，共 97 行；100×100 才能容納全量
    // （可見 97 行）。
    let mut o = Harness::new(100, 100);
    o.press(KeyCode::Char('?'));
    assert!(o.state.help_visible());
    o.render();
    let otext = o.buffer_text();
    for want in [":w", ":e", ":q", ":wq", "set vim", "/"] {
        assert!(
            otext.contains(want),
            "help overlay command zone must list {want}:\n{otext}"
        );
    }
    // 開檔條目以動作名斷言，避免只靠 `:e` 子字串。
    let ocompact: String = otext.chars().filter(|c| *c != ' ').collect();
    assert!(
        ocompact.contains("開啟檔案"),
        "help overlay command zone must list :e open action:\n{otext}"
    );
    // 搜尋走訪 n/N 以動作名斷言（單字母含则太弱，易誤過）。
    let ocompact: String = otext.chars().filter(|c| *c != ' ').collect();
    for want in ["下個命中", "上個命中"] {
        assert!(
            ocompact.contains(want),
            "help overlay command zone must list {want}:\n{otext}"
        );
    }
}

#[test]
fn help_overlay_columns_align_by_display_width() {
    // #26：六群全表共用欄寬，四欄左對齊右補空格，分隔符同顯示欄。
    // 以 buffer 格線（即顯示欄）量測分隔符 `|` 的 x 位置，全表一致。
    // #80 新增四個工作表命令、#170 再增三條；#194 的 `f` 後 89 行，
    // #195 書籤再加五條、#197 的 `s` 一條、#198 凍結兩條（97 行），拉高
    // 終端機容納全量。
    let mut h = Harness::new(120, 100);
    h.press(KeyCode::Char('?'));
    assert!(h.state.help_visible());
    h.render();
    let text = h.buffer_text();
    // 雙重繪穩定（沿 #23 手法）。
    h.render();
    assert_eq!(text, h.buffer_text(), "help double render must be stable");
    let sep_rows: Vec<Vec<u16>> = h.pipe_columns();
    for (y, xs) in sep_rows.iter().enumerate() {
        assert_eq!(xs.len(), 3, "each content row has 3 separators (y={y})");
    }
    // 內容列：標頭 1 + 全部條目（群標題與一覽標題為獨立行，不含 `|`）。
    assert_eq!(
        sep_rows.len(),
        1 + crate::vim::help_entries().len(),
        "header + entries must each render one |-row:\n{text}"
    );
    for row in &sep_rows[1..] {
        assert_eq!(
            row, &sep_rows[0],
            "separator display columns must align:\n{text}"
        );
    }
    // 標頭文字正對其直欄（去空白後仍含四欄名，沿既有手法）。
    let compact: String = compact(&text);
    for want in ["按鍵", "動作", "說明", "Vim"] {
        assert!(compact.contains(want), "header must name {want}:\n{text}");
    }
}

#[test]
fn help_overlay_narrow_truncates_without_panic_and_wide_shows_all_columns() {
    // #27：對齊後總顯示寬約九十格，窄窗右截斷不 panic，寬窗四欄全見。
    // 水平不換行不新增捲動，依賴 ratatui 既有截斷。
    let mut narrow = Harness::new(80, 20);
    narrow.press(KeyCode::Char('?'));
    assert!(narrow.state.help_visible());
    narrow.render();
    let ntop = narrow.buffer_text();
    narrow.render();
    assert_eq!(ntop, narrow.buffer_text(), "narrow double render stable");
    assert!(ntop.contains("hjkl"), "narrow must keep left cols:\n{ntop}");
    assert!(ntop.contains('|'), "narrow must keep separators:\n{ntop}");
    // 右截斷：Vim 標註欄在窄窗頂部不可見（寬窗對照見下）。
    let ncompact: String = compact(&ntop);
    assert!(
        !ncompact.contains("開關無關"),
        "narrow must truncate right Vim column:\n{ntop}"
    );
    // 窄窗仍可捲到底（描述欄可見即算可用），不 panic。
    for _ in 0..200 {
        narrow.press(KeyCode::Char('j'));
    }
    narrow.render();
    let nbottom = narrow.buffer_text();
    assert!(
        nbottom.contains(":wq"),
        "narrow bottom must show :wq:\n{nbottom}"
    );
    narrow.render();
    assert_eq!(nbottom, narrow.buffer_text(), "narrow bottom stable");

    // 寬窗：四欄完整可見。
    // #167 review：目錄 88 行（#194 後 89 行、#195 後 94 行、#197 後 95 行、
    // #198 後 97 行），矮窗看不到命令區後段；拉高終端機容納全量。
    let mut wide = Harness::new(120, 100);
    wide.press(KeyCode::Char('?'));
    assert!(wide.state.help_visible());
    wide.render();
    let wtext = wide.buffer_text();
    wide.render();
    assert_eq!(wtext, wide.buffer_text(), "wide double render stable");
    let wcompact: String = compact(&wtext);
    for want in ["按鍵", "動作", "說明", "Vim"] {
        assert!(
            wcompact.contains(want),
            "wide must show header {want}:\n{wtext}"
        );
    }
    assert!(
        wcompact.contains("開關無關"),
        "wide must show Vim markers:\n{wtext}"
    );
    assert!(wtext.contains(":wq"), "wide must show :wq:\n{wtext}");

    // 截斷對照：窄窗每內容列分隔符少於寬窗（不 hardcode 欄寬）。
    let npipes: Vec<usize> = narrow.pipe_columns().iter().map(|r| r.len()).collect();
    let wpipes: Vec<usize> = wide.pipe_columns().iter().map(|r| r.len()).collect();
    assert!(!npipes.is_empty() && !wpipes.is_empty());
    assert!(
        npipes.iter().all(|&n| n < wpipes[0]),
        "narrow rows must show fewer separators than wide:\n{ntop}"
    );
}

#[test]
fn help_overlay_short_scroll_clamps_stable_and_returns_cursor() {
    // #27：矮窗下對齊表仍可捲到頂到底並夾取，重繪穩定，resize 重夾取合法；
    // 一覽唯讀，關閉後游標與選取不變（既有 return 語義）。
    let mut h = Harness::new(80, 10);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "x");
    h.press(KeyCode::Esc);
    assert!(h.state.is_dirty(), "setup edit must dirty");
    h.place_cursor(3, 2);
    let wb = h.state.workbook_snapshot();
    let sheet = h.state.active_sheet();
    h.press(KeyCode::Char('?'));
    assert!(h.state.help_visible());
    h.render();
    let top = h.buffer_text();
    h.render();
    assert_eq!(top, h.buffer_text(), "short top double render stable");
    h.press(KeyCode::Char('j'));
    h.render();
    assert_ne!(top, h.buffer_text(), "j must scroll in short window");
    h.press(KeyCode::Char('k'));
    h.render();
    assert_eq!(top, h.buffer_text(), "k must return to top");
    for _ in 0..10 {
        h.press(KeyCode::Char('k'));
    }
    h.render();
    assert_eq!(top, h.buffer_text(), "top clamp must stay");
    for _ in 0..200 {
        h.press(KeyCode::Char('j'));
    }
    h.render();
    let bottom = h.buffer_text();
    assert!(
        compact(&bottom).contains("上個命中"),
        "short bottom must show the last help entry:\n{bottom}"
    );
    h.render();
    assert_eq!(bottom, h.buffer_text(), "short bottom stable");
    for _ in 0..5 {
        h.press(KeyCode::Char('j'));
    }
    h.render();
    assert_eq!(bottom, h.buffer_text(), "bottom clamp must stay");
    let max = h.state.help_scroll_limit();
    assert!(
        h.state.help_scroll() <= max,
        "scroll must be within max {max}"
    );
    h.resize(80, 30);
    h.render();
    let max2 = h.state.help_scroll_limit();
    assert!(h.state.help_scroll() <= max2);
    assert!(h.buffer_text().contains('|'));
    h.resize(80, 10);
    h.render();
    let max3 = h.state.help_scroll_limit();
    assert!(h.state.help_scroll() <= max3);
    assert!(h.buffer_text().contains('|'));
    assert_eq!(h.state.cursor(), (3, 2));
    assert_eq!(h.state.workbook_snapshot(), wb);
    assert_eq!(h.state.active_sheet(), sheet);
    assert!(h.state.is_dirty());
    h.press(KeyCode::Esc);
    assert!(!h.state.help_visible());
    assert_eq!(h.state.cursor(), (3, 2));
    h.press(KeyCode::Char('?'));
    assert_eq!(h.state.help_scroll(), 0);
    h.render();
    assert!(h.buffer_text().contains("hjkl"));
    h.press(KeyCode::Esc);

    // Visual 錨點保留（關閉後原選取）。
    let mut v = Harness::new(80, 10);
    v.press(KeyCode::Char('v'));
    v.press(KeyCode::Char('l'));
    let cursor = v.state.cursor();
    let anchor = v.state.selection().anchor;
    v.press(KeyCode::Char('?'));
    v.press(KeyCode::Char('j'));
    v.render();
    assert_eq!(v.state.cursor(), cursor);
    assert_eq!(v.state.selection().anchor, anchor);
    v.press(KeyCode::Esc);
    assert_eq!(v.state.mode(), Mode::Visual);
    assert_eq!(v.state.cursor(), cursor);
    assert_eq!(v.state.selection().anchor, anchor);
}

// ---- 公式速查覆蓋（F1） ----

#[test]
fn cheat_sheet_opens_and_closes_in_normal_visual_and_insert() {
    // #85：`F1` 在 Normal／Visual／Insert 都能開；`Esc`／`q`／`F1` 關閉後
    // 回到原模式，游標／錨點／編輯緩衝與文字游標原樣（開關只動覆蓋自己的
    // 可見旗標與捲動偏移）。
    let mut h = Harness::new(80, 20);
    h.place_cursor(3, 2);
    h.press(KeyCode::F(1));
    h.render();
    let open = h.buffer_text();
    assert!(
        compact(&open).contains(&compact("新手入口")),
        "Normal F1 must open the formula cheat sheet:\n{open}"
    );
    assert!(
        !open.contains("[N]"),
        "cheat sheet is a full-screen overlay over the status line:\n{open}"
    );
    h.press(KeyCode::Esc);
    h.render();
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor(), (3, 2));
    assert!(
        !compact(&h.buffer_text()).contains(&compact("新手入口")),
        "Esc must close the cheat sheet:\n{}",
        h.buffer_text()
    );
    assert!(h.buffer_text().contains("[N]"));
    // `q` 與 `F1` 同樣關閉且不離開主迴圈。
    h.press(KeyCode::F(1));
    assert!(
        !h.press(KeyCode::Char('q')),
        "q closing cheat sheet must not quit"
    );
    assert_eq!(h.state.mode(), Mode::Normal);
    h.press(KeyCode::F(1));
    assert!(
        !h.press(KeyCode::F(1)),
        "F1 closing cheat sheet must not quit"
    );
    assert_eq!(h.state.mode(), Mode::Normal);
    h.render();
    assert!(!compact(&h.buffer_text()).contains(&compact("新手入口")));

    // Visual：關閉後回到 Visual，游標與錨點保留。
    let mut v = Harness::new(80, 20);
    v.press(KeyCode::Char('v'));
    v.press(KeyCode::Char('l'));
    v.press(KeyCode::Char('j'));
    assert_eq!(v.state.mode(), Mode::Visual);
    let cursor = v.state.cursor();
    let anchor = v.state.selection().anchor;
    v.press(KeyCode::F(1));
    v.render();
    assert!(compact(&v.buffer_text()).contains(&compact("新手入口")));
    v.press(KeyCode::Char('q'));
    assert_eq!(v.state.mode(), Mode::Visual);
    assert_eq!(v.state.cursor(), cursor);
    assert_eq!(v.state.selection().anchor, anchor);
    v.render();
    assert!(!compact(&v.buffer_text()).contains(&compact("新手入口")));
    v.press(KeyCode::F(1));
    v.press(KeyCode::F(1));
    assert_eq!(v.state.mode(), Mode::Visual);
    assert_eq!(v.state.cursor(), cursor);
    assert_eq!(v.state.selection().anchor, anchor);

    // Insert：`F1` 不把按鍵打進緩衝；`Esc` 只關覆蓋、不取消編輯。
    let mut ins = Harness::new(80, 20);
    ins.press(KeyCode::Char('i'));
    type_str(&mut ins, "=SUM(");
    ins.press(KeyCode::Left);
    let text_before = editing(&ins.state).text();
    let cursor_before = editing(&ins.state).cursor();
    ins.press(KeyCode::F(1));
    ins.render();
    assert!(compact(&ins.buffer_text()).contains(&compact("新手入口")));
    assert_eq!(editing(&ins.state).text(), text_before);
    assert_eq!(editing(&ins.state).cursor(), cursor_before);
    ins.press(KeyCode::Esc);
    assert_eq!(
        ins.state.mode(),
        Mode::Insert,
        "Esc must not cancel the edit"
    );
    assert_eq!(editing(&ins.state).text(), text_before);
    assert_eq!(editing(&ins.state).cursor(), cursor_before);
    ins.render();
    assert!(!compact(&ins.buffer_text()).contains(&compact("新手入口")));
    // `q`／`F1` 關閉同樣不落字。
    for closer in [KeyCode::Char('q'), KeyCode::F(1)] {
        ins.press(KeyCode::F(1));
        assert_eq!(editing(&ins.state).text(), text_before);
        ins.press(closer);
        assert_eq!(ins.state.mode(), Mode::Insert);
        assert_eq!(editing(&ins.state).text(), text_before);
        assert_eq!(editing(&ins.state).cursor(), cursor_before);
    }
    // 覆蓋關閉後編輯照常：`Esc` 取消、回 Normal。
    ins.press(KeyCode::Esc);
    assert_eq!(ins.state.mode(), Mode::Normal);
}

#[test]
fn cheat_sheet_scrolls_with_keys_and_clamps_at_ends() {
    // #85：j/k/方向鍵逐列、Ctrl-D/U 與 PageDown/PageUp 半頁；頂底夾取、
    // 重繪穩定、resize 後重夾取不 panic。
    let mut h = Harness::new(80, 10);
    h.press(KeyCode::F(1));
    h.render();
    let top = h.buffer_text();
    h.render();
    assert_eq!(top, h.buffer_text(), "double render must be stable");
    assert!(
        compact(&top).contains(&compact("新手入口")),
        "top must show the beginner line:\n{top}"
    );
    h.press(KeyCode::Char('j'));
    h.render();
    assert_ne!(top, h.buffer_text(), "j must scroll one line");
    h.press(KeyCode::Char('k'));
    h.render();
    assert_eq!(top, h.buffer_text(), "k must scroll back");
    h.press(KeyCode::Down);
    h.render();
    assert_ne!(top, h.buffer_text(), "Down must scroll one line");
    h.press(KeyCode::Up);
    h.render();
    assert_eq!(top, h.buffer_text(), "Up must scroll back");
    h.press_with_mods(KeyCode::Char('d'), KeyModifiers::CONTROL);
    h.render();
    assert_ne!(top, h.buffer_text(), "Ctrl-D must half-page scroll");
    h.press_with_mods(KeyCode::Char('u'), KeyModifiers::CONTROL);
    h.render();
    assert_eq!(top, h.buffer_text(), "Ctrl-U must scroll back");
    h.press(KeyCode::PageDown);
    h.render();
    assert_ne!(top, h.buffer_text(), "PageDown must half-page scroll");
    h.press(KeyCode::PageUp);
    h.render();
    assert_eq!(top, h.buffer_text(), "PageUp must scroll back");
    // 頂部夾取：再往上一律停在頂。
    for _ in 0..50 {
        h.press(KeyCode::Char('k'));
        h.press(KeyCode::Up);
    }
    h.render();
    assert_eq!(top, h.buffer_text(), "top clamp must stay");
    // 底部夾取：捲到最後一行（最後一個錯誤代碼）後再往下仍穩定。
    for _ in 0..500 {
        h.press(KeyCode::Char('j'));
    }
    h.render();
    let bottom = h.buffer_text();
    let bottom_compact = compact(&bottom);
    assert!(
        bottom_compact.contains("#REF!")
            && bottom_compact.contains(&compact("參照的儲存格或工作表已不存在。")),
        "bottom must show the last error line:\n{bottom}"
    );
    h.render();
    assert_eq!(
        bottom,
        h.buffer_text(),
        "bottom double render must be stable"
    );
    h.press(KeyCode::Char('j'));
    h.press(KeyCode::Down);
    h.render();
    assert_eq!(bottom, h.buffer_text(), "bottom clamp must stay");
    // 放大後重夾取（不 panic），再縮小重夾取。
    h.resize(80, 30);
    h.render();
    assert!(
        compact(&h.buffer_text()).contains(&compact("參照語法")),
        "enlarged cheat sheet must render:\n{}",
        h.buffer_text()
    );
    h.resize(80, 10);
    h.render();
    assert!(
        compact(&h.buffer_text()).contains(&compact("參照語法")),
        "shrunk cheat sheet must reclamp and render:\n{}",
        h.buffer_text()
    );
    h.press(KeyCode::Char('k'));
    h.render();
    assert_ne!(bottom, h.buffer_text(), "k must still scroll after resize");
}

#[test]
fn cheat_sheet_screen_shows_functions_references_operators_and_error_codes() {
    // 100×60 容納全部內容：函數表、參照語法、運算子優先序、5 個錯誤代碼。
    // #159 起有 16 個函數，內容變長，矮窗改用捲動測試覆蓋；16 個簽名與說明
    // 由公式模組的單元測試逐項釘住。
    let mut h = Harness::new(100, 60);
    h.press(KeyCode::F(1));
    h.render();
    let text = h.buffer_text();
    let c = compact(&text);
    for want in [
        "新手入口：i 進編輯、= 起頭即公式、Enter 確認。",
        "函數（16 個，名稱大小寫無關）：",
        "SUM(數值…)",
        "AVERAGE(數值…)",
        "IF(條件, 成立值, [不成立值])",
        "參照語法：",
        "A1:B2",
        "$A$1",
        "Sheet1!A1",
        "'My Sheet'!A1",
        "運算子優先序（高到低）：",
        "%",
        "^",
        "&",
        "比較",
        "錯誤代碼（5 個）：",
        "#DIV/0!",
        "除數為 0，不能相除。",
        "#CIRC!",
        "循環參照到自己",
        "#NAME?",
        "不支援的名稱",
        "#VALUE!",
        "語法或型別錯誤",
        "#REF!",
        "參照的儲存格或工作表已不存在。",
    ] {
        assert!(
            c.contains(&compact(want)),
            "cheat sheet must show {want:?}:\n{text}"
        );
    }
    assert!(
        !text.contains("[N]"),
        "cheat sheet must cover the status line:\n{text}"
    );
    assert!(
        !text.contains("按 F1"),
        "inside the cheat sheet F1 closes it, so no error copy may point there:\n{text}"
    );
}

#[test]
fn cheat_sheet_ignores_other_keys_and_paste() {
    // #85：開著時只認關閉與捲動鍵；其餘按鍵（含 `?`、`i`、`x`）與貼上
    // 一律忽略，不改模式／游標／活頁簿，也不離開。
    let mut h = Harness::new(80, 20);
    h.place_cursor(2, 3);
    h.press(KeyCode::F(1));
    h.render();
    let open = h.buffer_text();
    for code in [
        KeyCode::Char('i'),
        KeyCode::Char('x'),
        KeyCode::Char('?'),
        KeyCode::Char('l'),
        KeyCode::Char('v'),
        KeyCode::Char('u'),
        KeyCode::Char('G'),
        KeyCode::Enter,
    ] {
        h.press(code);
    }
    h.paste("abc");
    h.render();
    assert_eq!(
        open,
        h.buffer_text(),
        "ignored keys and paste must not change the cheat sheet"
    );
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor(), (2, 3));
    assert!(
        !h.state.help_visible(),
        "? must not open the keybinding directory over the cheat sheet"
    );
    assert!(!h.state.is_dirty());
    h.press(KeyCode::Esc);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor(), (2, 3));

    // Insert 開的速查同樣忽略貼上：緩衝與文字游標不動。
    let mut ins = Harness::new(80, 20);
    ins.press(KeyCode::Char('i'));
    type_str(&mut ins, "ab");
    let text = editing(&ins.state).text();
    let cursor = editing(&ins.state).cursor();
    ins.press(KeyCode::F(1));
    ins.paste("XY");
    assert_eq!(editing(&ins.state).text(), text);
    assert_eq!(editing(&ins.state).cursor(), cursor);
    ins.press(KeyCode::Esc);
    assert_eq!(ins.state.mode(), Mode::Insert);
}

#[test]
fn cheat_sheet_80x10_close_clears_first_frame_without_remnants() {
    // #85：80×10 矮窗不 panic；關閉覆蓋後首幀全量重繪，不留速查文字與
    // 寬字元尾格殘影（`render_frame` 的 `was_overlay` 涵蓋兩個覆蓋）。
    let mut h = Harness::new(80, 10);
    put_text(&mut h, 1, 0, "你");
    h.press(KeyCode::F(1));
    h.render();
    let open = h.buffer_text();
    assert!(
        compact(&open).contains(&compact("新手入口")),
        "80x10 must render the cheat sheet:\n{open}"
    );
    assert!(
        compact(&open).contains(&compact("公式速查")),
        "block title must name 公式速查:\n{open}"
    );
    // 矮窗捲到底不 panic。
    for _ in 0..100 {
        h.press(KeyCode::Char('j'));
    }
    h.render();
    assert!(
        compact(&h.buffer_text()).contains("#REF!"),
        "80x10 scroll must reach the last error code:\n{}",
        h.buffer_text()
    );
    h.press(KeyCode::Esc);
    h.render();
    let text = h.buffer_text();

    // 獨立基準：同尺寸、同狀態的乾淨 harness 首幀；殘影會使兩者不同。
    let mut baseline = Harness::new(80, 10);
    put_text(&mut baseline, 1, 0, "你");
    baseline.render();
    assert_eq!(
        text,
        baseline.buffer_text(),
        "first frame after closing the cheat sheet must be fully repainted:\n{text}"
    );
    let c = compact(&text);
    for remnant in ["公式速查", "新手入口", "AVERAGE", "錯誤代碼"] {
        assert!(
            !c.contains(&compact(remnant)),
            "first frame after closing must not keep {remnant:?}:\n{text}"
        );
    }
    assert!(
        text.contains("[N]"),
        "restored frame must show the status line:\n{text}"
    );
}

#[test]
fn cheat_sheet_open_discards_pending_count() {
    // #81 review：開速查要清待定數字；否則 `3 F1 Esc j` 會把 3 帶回來移動 3 列。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('3'));
    h.press(KeyCode::F(1));
    h.render();
    assert!(
        compact(&h.buffer_text()).contains(&compact("新手入口")),
        "F1 must open the cheat sheet"
    );
    h.press(KeyCode::Esc);
    h.press(KeyCode::Char('j'));
    assert_eq!(
        h.state.cursor(),
        (1, 0),
        "pending 3 must not survive opening the cheat sheet"
    );
}

#[test]
fn cheat_sheet_open_discards_g_r_c_prefix() {
    // #81 review：`r` 前綴不得穿過速查；回來按 `i` 要進 Insert，不是插入列。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('r'));
    h.press(KeyCode::F(1));
    h.render();
    assert!(
        compact(&h.buffer_text()).contains(&compact("新手入口")),
        "F1 must open the cheat sheet"
    );
    h.press(KeyCode::Esc);
    h.render();
    assert!(
        !compact(&h.buffer_text()).contains(&compact("新手入口")),
        "Esc must close the cheat sheet"
    );
    h.press(KeyCode::Char('i'));
    assert_eq!(
        h.state.mode(),
        Mode::Insert,
        "the r prefix must not survive opening the cheat sheet"
    );
    assert_eq!(h.state.cursor(), (0, 0), "no row may be inserted");
}

#[test]
fn cheat_sheet_only_accepts_the_spec_keys() {
    // #81 review（spec）：開著時只認小寫 `q`/`j`/`k` 與 Ctrl-小寫 `d`/`u`；
    // 大寫與 Shift 修飾一律忽略，不關閉也不捲動。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::F(1));
    h.render();
    let open = h.buffer_text();
    for (code, mods) in [
        (KeyCode::Char('Q'), KeyModifiers::SHIFT),
        (KeyCode::Char('J'), KeyModifiers::SHIFT),
        (KeyCode::Char('K'), KeyModifiers::SHIFT),
        (
            KeyCode::Char('D'),
            KeyModifiers::CONTROL | KeyModifiers::SHIFT,
        ),
    ] {
        assert!(!h.press_with_mods(code, mods), "{code:?} must not quit");
    }
    h.render();
    assert_eq!(
        open,
        h.buffer_text(),
        "uppercase and shift-modified keys must neither close nor scroll the cheat sheet"
    );
    assert!(
        compact(&h.buffer_text()).contains(&compact("公式速查")),
        "the cheat sheet must still be open"
    );
    // 對照：小寫鍵仍有效（`j` 捲動、`q` 關閉）。
    h.press(KeyCode::Char('j'));
    h.render();
    assert_ne!(open, h.buffer_text(), "lowercase j must still scroll");
    h.press(KeyCode::Char('q'));
    h.render();
    assert!(
        !compact(&h.buffer_text()).contains(&compact("新手入口")),
        "lowercase q must still close"
    );
}

#[test]
fn f1_ignored_in_cmdline_search_and_while_help_overlay_visible() {
    // #85：命令列／搜尋輸入時 `F1` 不開（維持既有輸入模式）。`?` 一覽
    // 開著時 `F1` 刻意被忽略：一覽的契約是只認自己的關閉與捲動鍵，其餘
    // 鍵一律忽略；所以 `F1` 既不開速查也不關一覽。這是決策，不是漏接。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char(':'));
    assert_eq!(h.state.mode(), Mode::CommandLine);
    h.press(KeyCode::F(1));
    h.render();
    assert_eq!(h.state.mode(), Mode::CommandLine);
    assert!(!compact(&h.buffer_text()).contains(&compact("新手入口")));
    assert_eq!(h.state.cmdline_text(), "");
    h.press(KeyCode::Esc);

    h.press(KeyCode::Char('/'));
    assert_eq!(h.state.mode(), Mode::Search);
    h.press(KeyCode::F(1));
    h.render();
    assert_eq!(h.state.mode(), Mode::Search);
    assert!(!compact(&h.buffer_text()).contains(&compact("新手入口")));
    h.press(KeyCode::Esc);

    h.press(KeyCode::Char('?'));
    assert!(h.state.help_visible());
    h.press(KeyCode::F(1));
    h.render();
    assert!(h.state.help_visible(), "F1 must not close the ? overlay");
    let text = h.buffer_text();
    assert!(
        compact(&text).contains(&compact(crate::vim::HELP_TITLE)),
        "? overlay must stay on screen:\n{text}"
    );
    assert!(!compact(&text).contains(&compact("新手入口")));
    h.press(KeyCode::Char('?'));
    assert!(!h.state.help_visible());
}

#[test]
fn help_overlay_lists_f1_formula_cheat_sheet_entry() {
    // #85：按鍵綁定一覽的全域群補上恰好一條 `F1` 公式速查條目（文案不
    // 撐開欄寬；總行數與對齊由既有測試自動跟著目錄長度走）。
    let f1: Vec<_> = crate::vim::help_entries()
        .iter()
        .filter(|entry| entry.key == "F1")
        .collect();
    assert_eq!(f1.len(), 1, "directory must have exactly one F1 entry");
    assert_eq!(f1[0].group, "全域");
    assert_eq!(f1[0].action, "公式速查");
    assert!(
        f1[0].desc.contains("公式速查"),
        "F1 desc must name the feature, not just say it is an overlay: {:?}",
        f1[0].desc
    );

    let mut h = Harness::new(120, 90);
    h.press(KeyCode::Char('?'));
    assert!(h.state.help_visible());
    h.render();
    let text = h.buffer_text();
    let c = compact(&text);
    assert!(
        c.contains(&compact("F1 | 公式速查")),
        "help overlay must list the F1 公式速查 entry:\n{text}"
    );
    assert!(
        c.contains(&compact("開關公式速查覆蓋")),
        "F1 entry must describe the formula cheat sheet:\n{text}"
    );
}

#[test]
fn help_overlay_describes_visual_paste_target() {
    // #101：按鍵一覽 `p` 的 desc 與實作同批更新（key 不變）。
    let p: Vec<_> = crate::vim::help_entries()
        .iter()
        .filter(|entry| entry.key == "p")
        .collect();
    assert_eq!(p.len(), 1, "directory must have exactly one p entry");
    assert_eq!(p[0].group, "Visual 與剪貼結構");
    assert_eq!(p[0].action, "貼上");
    assert_eq!(p[0].desc, "Visual 貼滿選取，Normal 對齊游標");

    let mut h = Harness::new(120, 90);
    h.press(KeyCode::Char('?'));
    assert!(h.state.help_visible());
    h.render();
    let text = h.buffer_text();
    assert!(
        compact(&text).contains(&compact("Visual 貼滿選取，Normal 對齊游標")),
        "help overlay must describe the new paste target:\n{text}"
    );
}
