//! 搜尋與大小寫敏感。
//!
//! #131 從 `src/tests.rs` 依區域拆出；行為與介面不變。

use crossterm::event::{KeyCode, KeyModifiers};

use crate::test_support::*;

use super::open::write_open_fixture;
use crate::vim::Mode;

// ---- 搜尋（/、n） ----

#[test]
fn slash_search_jumps_and_n_n_walk_with_wrap() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "apple");
    put_cell(&mut h, 0, 1, "banana");
    put_cell(&mut h, 0, 2, "apple pie");
    put_cell(&mut h, 1, 0, "cherry");
    put_cell(&mut h, 1, 1, "apple");
    h.place_cursor(0, 1); // 從 B1 往後找，首命中應為 C1。
    type_search(&mut h, "apple");
    assert_eq!(h.state.cursor(), (0, 2));
    assert!(h.state.status().is_some_and(|s| s.contains("2/3")));
    // `n` 前走：B2 → 繞回 A1。
    h.press(KeyCode::Char('n'));
    assert_eq!(h.state.cursor(), (1, 1));
    h.press(KeyCode::Char('n'));
    assert_eq!(h.state.cursor(), (0, 0));
    // `N` 後走：B2。
    h.press(KeyCode::Char('N'));
    assert_eq!(h.state.cursor(), (1, 1));
    h.render();
    let text = h.buffer_text();
    assert!(text.contains("B2"), "status must follow to B2:\n{text}");
}

#[test]
fn search_miss_hints_without_jumping_and_n_without_query_hints() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "apple");
    // 無命中：提示不跳。
    type_search(&mut h, "zzz");
    assert_eq!(h.state.cursor(), (0, 0));
    assert!(h.state.status().is_some_and(|s| s.contains("無命中")));
    // 無查詢 `n`：提示不跳。
    let mut h2 = Harness::new(80, 20);
    h2.press(KeyCode::Char('n'));
    assert_eq!(h2.state.cursor(), (0, 0));
    assert!(h2.state.status().is_some_and(|s| s.contains("無搜尋")));
    // vim 關閉：`/` 與 `n` 皆無動作。
    h2.state.set_vim(false);
    h2.press(KeyCode::Char('/'));
    assert_eq!(h2.state.mode(), Mode::Normal);
    h2.press(KeyCode::Char('N'));
    assert_eq!(h2.state.cursor(), (0, 0));
}

#[test]
fn search_esc_cancels_and_keeps_prior_cursor() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 2, 2, "target");
    h.press(KeyCode::Char('/'));
    assert_eq!(h.state.mode(), Mode::Search);
    for ch in "targ".chars() {
        h.press(KeyCode::Char(ch));
    }
    h.press(KeyCode::Esc);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor(), (0, 0));
    assert!(h.state.search_query().is_none());
}

#[test]
fn cmdline_and_search_input_render_with_prefix() {
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char(':'));
    h.press(KeyCode::Char('w'));
    assert_eq!(h.state.mode(), Mode::CommandLine);
    h.render();
    let text = h.buffer_text();
    assert!(text.contains(":w"), "status must show :w input:\n{text}");
    h.press(KeyCode::Esc);
    h.press(KeyCode::Char('/'));
    h.press(KeyCode::Char('a'));
    assert_eq!(h.state.mode(), Mode::Search);
    h.render();
    let text2 = h.buffer_text();
    assert!(text2.contains("/a"), "status must show /a input:\n{text2}");
    h.press(KeyCode::Esc);
}

// ---- 搜尋大小寫（#122） ----

#[test]
fn search_is_case_insensitive_by_default() {
    let mut h = Harness::new(80, 20);
    put_case_fixture(&mut h);
    // 預設不敏感：小寫查詢命中三格，首命中為游標所在的 A1。
    type_search(&mut h, "apple");
    assert_eq!(h.state.cursor(), (0, 0));
    assert!(h.state.status().is_some_and(|s| s.contains("1/3")));
    // 走訪：A2 → A3。
    h.press(KeyCode::Char('n'));
    assert_eq!(h.state.cursor(), (1, 0));
    // 大寫查詢也命中小寫顯示（預設兩邊同摺）。
    let mut upper = Harness::new(80, 20);
    put_cell(&mut upper, 0, 0, "apple");
    type_search(&mut upper, "Apple");
    assert_eq!(upper.state.cursor(), (0, 0));
    assert_eq!(upper.state.status(), Some("搜尋「Apple」(aa) 1/1"));
}

#[test]
fn alt_c_in_search_input_flips_indicator_and_enter_uses_new_mode() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "Apple");
    put_cell(&mut h, 1, 0, "apple");
    // 進入搜尋輸入即顯示不敏感指示 `[aa]`。
    h.press(KeyCode::Char('/'));
    type_str(&mut h, "apple");
    h.render();
    let text = h.buffer_text();
    assert!(
        text.contains("[aa]"),
        "search input must show [aa]:\n{text}"
    );
    assert_eq!(h.state.mode(), Mode::Search);
    // Alt+C 只翻旗標：指示變 `[Aa]`，輸入緩衝與游標不動。
    h.press_with_mods(KeyCode::Char('c'), KeyModifiers::ALT);
    h.render();
    let text = h.buffer_text();
    assert!(text.contains("[Aa]"), "Alt+C must show [Aa]:\n{text}");
    assert!(
        !text.contains("[aa]"),
        "old indicator must be gone:\n{text}"
    );
    assert_eq!(h.state.mode(), Mode::Search);
    assert_eq!(h.state.cmdline_text(), "apple");
    assert_eq!(h.state.cursor(), (0, 0));
    // 再按翻回 `[aa]`。
    h.press_with_mods(KeyCode::Char('c'), KeyModifiers::ALT);
    h.render();
    assert!(h.buffer_text().contains("[aa]"));
    assert_eq!(h.state.cmdline_text(), "apple");
    // 翻回敏感後 Enter 才以新模式執行：只有小寫 apple 命中。
    h.press_with_mods(KeyCode::Char('c'), KeyModifiers::ALT);
    h.press(KeyCode::Enter);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor(), (1, 0));
    assert!(h.state.case_sensitive());
    assert_eq!(h.state.status(), Some("搜尋「apple」(Aa) 1/1"));
    // 命令列內 Alt+C 忽略（不翻旗標、不插字）。
    let mut c = Harness::new(80, 20);
    c.press(KeyCode::Char(':'));
    c.press_with_mods(KeyCode::Char('c'), KeyModifiers::ALT);
    assert!(!c.state.case_sensitive());
    assert_eq!(c.state.cmdline_text(), "");
    assert_eq!(c.state.mode(), Mode::CommandLine);
    // 搜尋輸入但 vim 關閉：Alt+C 忽略（切換鍵與 `/` 同一道門）。
    let mut off = Harness::new(80, 20);
    off.press(KeyCode::Char('/'));
    off.state.set_vim(false);
    off.press_with_mods(KeyCode::Char('c'), KeyModifiers::ALT);
    assert!(!off.state.case_sensitive());
    assert_eq!(off.state.mode(), Mode::Search);
}

#[test]
fn alt_c_search_input_cancel_keeps_mode_and_n_uses_it() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "Apple");
    put_cell(&mut h, 1, 0, "apple");
    type_search(&mut h, "apple");
    assert_eq!(h.state.cursor(), (0, 0));
    assert!(!h.state.case_sensitive());
    // 輸入內切到敏感後 Esc：只翻旗標，模式保留。
    h.press(KeyCode::Char('/'));
    h.press_with_mods(KeyCode::Char('c'), KeyModifiers::ALT);
    h.press(KeyCode::Esc);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert!(h.state.case_sensitive(), "Esc must keep the toggled mode");
    // `n` 立刻用新（敏感）模式走訪：只剩 A2。
    h.press(KeyCode::Char('n'));
    assert_eq!(h.state.cursor(), (1, 0));
    assert_eq!(h.state.status(), Some("搜尋「apple」(Aa) 1/1"));
}

#[test]
fn search_case_indicator_hidden_in_narrow_window_without_squeezing_input() {
    // 24 欄：1 前綴 + 20 字 + 尾游標格 = 22 欄，加 1 間隔與 4 欄指示放不下。
    let mut h = Harness::new(24, 20);
    h.press(KeyCode::Char('/'));
    type_str(&mut h, "abcdefghijklmnopqrst");
    h.render();
    let text = h.buffer_text();
    assert!(
        !text.contains("[aa]"),
        "narrow search input must omit [aa]:\n{text}"
    );
    assert!(
        text.contains("/abcdefghijklmnopqrst"),
        "input text must stay visible:\n{text}"
    );
}

#[test]
fn normal_alt_c_refinds_with_committed_query_and_reports_new_mode() {
    let mut h = Harness::new(80, 20);
    put_case_fixture(&mut h);
    type_search(&mut h, "APPLE");
    assert_eq!(h.state.cursor(), (0, 0));
    assert_eq!(h.state.status(), Some("搜尋「APPLE」(aa) 1/3"));
    // 游標移到 A3 後切敏感：唯一命中 A2 在游標之前，繞回第一命中。
    h.place_cursor(2, 0);
    h.press_with_mods(KeyCode::Char('c'), KeyModifiers::ALT);
    assert_eq!(h.state.cursor(), (1, 0));
    assert!(h.state.case_sensitive());
    assert_eq!(h.state.status(), Some("搜尋「APPLE」(Aa) 1/1"));
}

#[test]
fn normal_alt_c_without_hits_keeps_cursor_and_without_query_shows_mode() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "Apple");
    type_search(&mut h, "apple");
    h.place_cursor(0, 1);
    // 敏感模式無命中：游標不動、提示不變。
    h.press_with_mods(KeyCode::Char('c'), KeyModifiers::ALT);
    assert_eq!(h.state.cursor(), (0, 1));
    assert_eq!(h.state.status(), Some("無命中：apple"));
    // 無已提交查詢：只顯示模式，不移動游標。
    let mut h2 = Harness::new(80, 20);
    h2.place_cursor(2, 3);
    h2.press_with_mods(KeyCode::Char('c'), KeyModifiers::ALT);
    assert!(h2.state.case_sensitive());
    assert_eq!(h2.state.cursor(), (2, 3));
    assert_eq!(h2.state.status(), Some("大小寫敏感：開"));
    // Visual 忽略；vim 關閉忽略。
    h2.press(KeyCode::Char('v'));
    h2.press_with_mods(KeyCode::Char('c'), KeyModifiers::ALT);
    assert!(h2.state.case_sensitive(), "Visual Alt+C must be ignored");
    assert_eq!(h2.state.mode(), Mode::Visual);
    h2.press(KeyCode::Esc);
    h2.state.set_vim(false);
    h2.press_with_mods(KeyCode::Char('c'), KeyModifiers::ALT);
    assert!(h2.state.case_sensitive(), "vim-off Alt+C must be ignored");
}

#[test]
fn n_and_n_after_toggle_use_new_mode_with_wrap() {
    let mut h = Harness::new(80, 20);
    put_case_fixture(&mut h);
    type_search(&mut h, "APPLE");
    // Normal 切敏感：唯一命中 A2，第一命中 ≥ 游標（A1）即 A2。
    h.press_with_mods(KeyCode::Char('c'), KeyModifiers::ALT);
    assert_eq!(h.state.cursor(), (1, 0));
    assert_eq!(h.state.status(), Some("搜尋「APPLE」(Aa) 1/1"));
    // 單一命中：n／N 都繞回自己。
    h.press(KeyCode::Char('n'));
    assert_eq!(h.state.cursor(), (1, 0));
    assert_eq!(h.state.status(), Some("搜尋「APPLE」(Aa) 1/1"));
    h.press(KeyCode::Char('N'));
    assert_eq!(h.state.cursor(), (1, 0));
    // 切回不敏感：三命中，游標 A2 是第二命中。
    h.press_with_mods(KeyCode::Char('c'), KeyModifiers::ALT);
    assert_eq!(h.state.cursor(), (1, 0));
    assert_eq!(h.state.status(), Some("搜尋「APPLE」(aa) 2/3"));
    // n 到 A3、再 n 繞回 A1；N 從 A1 繞回 A3。
    h.press(KeyCode::Char('n'));
    assert_eq!(h.state.cursor(), (2, 0));
    h.press(KeyCode::Char('n'));
    assert_eq!(h.state.cursor(), (0, 0));
    assert_eq!(h.state.status(), Some("搜尋「APPLE」(aa) 1/3"));
    h.press(KeyCode::Char('N'));
    assert_eq!(h.state.cursor(), (2, 0));
    assert_eq!(h.state.status(), Some("搜尋「APPLE」(aa) 3/3"));
}

#[test]
fn set_case_sets_mode_without_refinding_or_moving_cursor() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "Apple");
    type_search(&mut h, "apple");
    assert_eq!(h.state.cursor(), (0, 0));
    h.place_cursor(3, 2);
    // `:set case on` 只設定：游標不動、不重算重跳。
    assert!(!type_cmd(&mut h, "set case on"));
    assert!(h.state.case_sensitive());
    assert_eq!(h.state.cursor(), (3, 2));
    assert_eq!(h.state.status(), Some("大小寫敏感：開"));
    // 之後 `n` 才用新模式：敏感查詢在本表無命中。
    h.press(KeyCode::Char('n'));
    assert_eq!(h.state.cursor(), (3, 2));
    assert_eq!(h.state.status(), Some("無命中：apple"));
    // off 回預設並顯示關。
    assert!(!type_cmd(&mut h, "set case off"));
    assert!(!h.state.case_sensitive());
    assert_eq!(h.state.cursor(), (3, 2));
    assert_eq!(h.state.status(), Some("大小寫敏感：關"));
    // 非法參數走 usage 錯誤，狀態不變。
    for cmd in ["set case maybe", "set case"] {
        assert!(!type_cmd(&mut h, cmd));
        assert!(!h.state.case_sensitive(), "{cmd} must not change the mode");
        assert!(
            h.state.status().is_some_and(|s| s.contains("用法：:set")),
            "{cmd} must report usage, got: {:?}",
            h.state.status()
        );
    }
}

#[test]
fn colon_help_mentions_case_setting() {
    // #122／#199：`:help` 開的一覽列出 `:set case` 與 `Alt+C` 替代鍵。
    let mut h = Harness::new(120, 116);
    assert!(!type_cmd(&mut h, "help"));
    assert!(h.state.help_visible());
    assert_eq!(h.state.status(), None);
    h.render();
    let text = compact(&h.buffer_text());
    for want in [":setcase", "Alt+C", "搜尋大小寫"] {
        assert!(
            text.contains(&compact(want)),
            ":help must mention {want}:\n{}",
            h.buffer_text()
        );
    }
}

#[test]
fn search_case_mode_survives_document_switch_and_undo_without_side_effects() {
    let path = write_open_fixture("case-session.xlsx");
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "Apple");
    // setup 直接改簿不更新未存檔快取；存一次基準讓「切換不弄髒」可觀察。
    let baseline = save_baseline(&mut h);
    let undo_before = h.state.undo_depth();
    // 切到敏感：不入復原棧、不弄髒。
    h.press_with_mods(KeyCode::Char('c'), KeyModifiers::ALT);
    assert!(h.state.case_sensitive());
    assert_eq!(h.state.undo_depth(), undo_before);
    assert_eq!(h.state.redo_depth(), 0);
    assert!(!h.state.is_dirty(), "case toggle must not dirty");
    assert_eq!(h.state.status(), Some("大小寫敏感：開"));
    // 搜尋、走訪、undo／redo 都不改模式。
    type_search(&mut h, "apple"); // 敏感：A1 的 Apple 不命中
    assert!(h.state.case_sensitive());
    h.press(KeyCode::Char('n'));
    h.press(KeyCode::Char('u'));
    h.press_with_mods(KeyCode::Char('r'), KeyModifiers::CONTROL);
    assert!(h.state.case_sensitive(), "history must not touch the mode");
    assert!(!h.state.is_dirty());
    // `:new` 換空白文件：模式保留、不弄髒。
    assert!(!type_cmd(&mut h, "new"));
    assert!(h.state.case_sensitive(), ":new must keep the mode");
    assert!(!h.state.is_dirty());
    // `:e` 換檔：模式保留。
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));
    assert!(h.state.case_sensitive(), ":e must keep the mode");
    assert!(!h.state.is_dirty());
    assert_eq!(h.state.undo_depth(), 0);
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(&baseline);
}

#[test]
fn case_insensitive_search_follows_unicode_lowercase_boundaries() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "Äpfel");
    put_cell(&mut h, 1, 0, "straße");
    put_cell(&mut h, 2, 0, "İstanbul");
    put_cell(&mut h, 3, 0, "TRUE");
    put_cell(&mut h, 4, 0, "=Missing!A1");
    h.recalc_for_test();
    // Ä／ä 互通：小寫查詢命中大寫顯示。
    type_search(&mut h, "äpfel");
    assert_eq!(h.state.cursor(), (0, 0));
    // ß 與 SS 不互通（非完整 case folding）。
    type_search(&mut h, "strasse");
    assert_eq!(h.state.status(), Some("無命中：strasse"));
    // İ 依 Unicode 預設摺成 i + 組合點，不是土耳其語的無點 ı；裸 i 不命中。
    type_search(&mut h, "istanbul");
    assert_eq!(h.state.status(), Some("無命中：istanbul"));
    // 布林 TRUE 與錯誤碼 #REF! 可被小寫查詢命中。
    type_search(&mut h, "true");
    assert_eq!(h.state.cursor(), (3, 0));
    type_search(&mut h, "#ref!");
    assert_eq!(h.state.cursor(), (4, 0));
}

#[test]
fn help_overlay_lists_alt_c_and_scrolls_to_the_last_entry_at_120x90() {
    // #199／#200／#201／#202：八群 100 條、115 行；120×90 扣邊框、圖例與 footer 後
    // 內容可見 86 行，捲動 29 行到底要能看到最後的 `Alt+C` 與清除命中高亮。
    assert_eq!(
        crate::vim::help_entries().len(),
        100,
        "directory must have 100 entries"
    );
    assert_eq!(
        crate::ui::help_total_lines(),
        115,
        "8 groups + 100 entries + 7 blank separators"
    );
    assert_eq!(
        crate::ui::help_content_lines(90, 118),
        86,
        "120x90 shows 86 content lines after the fixed legend"
    );
    assert_eq!(
        crate::ui::help_max_scroll(crate::ui::help_content_lines(90, 118)),
        29,
        "the directory overflows 120x90 by twenty-nine lines"
    );
    let alt_c: Vec<_> = crate::vim::help_entries()
        .iter()
        .filter(|entry| entry.key == "Alt+C")
        .collect();
    assert_eq!(
        alt_c.len(),
        1,
        "directory must have exactly one Alt+C entry"
    );
    assert_eq!(alt_c[0].group, "命令區");
    assert_eq!(alt_c[0].action, "大小寫切換");
    assert_eq!(alt_c[0].desc, "搜尋比對大小寫敏感開關");
    assert!(alt_c[0].needs_vim, "Alt+C needs Vim enabled");
    // #202：命令區在 Alt+C 後多一條 Esc 清除命中高亮。
    let esc: Vec<_> = crate::vim::help_entries()
        .iter()
        .filter(|entry| entry.group == "命令區" && entry.key == "Esc")
        .collect();
    assert_eq!(esc.len(), 1, "directory must have one command Esc entry");
    assert_eq!(esc[0].action, "清除命中高亮");
    assert_eq!(esc[0].desc, "查詢保留；n/N 可走訪");
    assert!(
        !esc[0].needs_vim,
        "Esc dismissal works with Vim off; the V badge must stay blank"
    );
    let mut h = Harness::new(120, 90);
    h.press(KeyCode::Char('?'));
    let bottom = crate::ui::help_max_scroll(crate::ui::help_content_lines(90, 118));
    for _ in 0..bottom {
        h.press(KeyCode::Char('j'));
    }
    h.render();
    let text = h.buffer_text();
    let c = compact(&text);
    assert!(c.contains("Alt+C"), "help overlay must list Alt+C:\n{text}");
    assert!(
        c.contains(&compact("大小寫切換")),
        "help overlay must name the toggle:\n{text}"
    );
    assert!(
        c.contains(&compact("搜尋比對大小寫敏感開關")),
        "help overlay must describe the switch:\n{text}"
    );
    assert!(
        c.contains(&compact("清除命中高亮")),
        "help overlay must list the dismissal:\n{text}"
    );
    assert!(
        c.contains(&compact("查詢保留；n/N 可走訪")),
        "help overlay must describe the dismissal:\n{text}"
    );
}

// ---- 命中高亮（#162） ----

/// #162 命中格配色：深綠底、白字（測試端釘住使用者可見的可讀性）。
const HIT_BG: ratatui::style::Color = ratatui::style::Color::Rgb(0, 95, 0);
const HIT_FG: ratatui::style::Color = ratatui::style::Color::White;

/// 以欄名 + 列號取畫面格背景色（`cell_bg` 收螢幕座標；本區測試都用 A1 記法）。
fn hit_bg(h: &Harness, column: &str, row: &str) -> ratatui::style::Color {
    let (x, y) = screen_cell(h, column, row);
    cell_bg(h, x, y)
}

/// 以欄名 + 列號取畫面格前景色。
fn hit_fg(h: &Harness, column: &str, row: &str) -> ratatui::style::Color {
    let (x, y) = screen_cell(h, column, row);
    cell_fg(h, x, y)
}

/// 寬字元右側尾格的背景色（ratatui 以 reset 表示；#162 尾格不得殘留）。
fn wide_tail_bg(h: &Harness, column: &str, row: &str) -> ratatui::style::Color {
    let (x, y) = screen_cell(h, column, row);
    cell_bg(h, x + 1, y)
}

#[test]
fn search_highlights_visible_hits_without_changing_cursor_or_stats() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "apple");
    put_cell(&mut h, 0, 1, "banana");
    put_cell(&mut h, 1, 0, "apple pie");
    type_search(&mut h, "apple");
    // #162：既有搜尋語義不變（首命中、狀態訊息）之外，其他可見命中上底色。
    assert_eq!(h.state.cursor(), (0, 0));
    assert_eq!(h.state.status(), Some("搜尋「apple」(aa) 1/2"));
    h.render();
    assert_eq!(
        hit_bg(&h, "A", "1"),
        ratatui::style::Color::Blue,
        "cursor keeps the existing blue style"
    );
    assert_eq!(
        hit_bg(&h, "A", "2"),
        HIT_BG,
        "the other hit must be highlighted:\n{}",
        h.buffer_text()
    );
    assert_eq!(
        hit_fg(&h, "A", "2"),
        HIT_FG,
        "hit text must stay readable on the dark background:\n{}",
        h.buffer_text()
    );
    assert_eq!(
        hit_bg(&h, "B", "1"),
        ratatui::style::Color::Reset,
        "a miss must stay unstyled"
    );
    assert_eq!(
        hit_fg(&h, "B", "1"),
        ratatui::style::Color::Reset,
        "a miss must keep the terminal default foreground"
    );
    // n 只移動游標；命中集合不變，底色跟著游標的優先順序換格。
    h.press(KeyCode::Char('n'));
    assert_eq!(h.state.cursor(), (1, 0));
    assert_eq!(h.state.status(), Some("搜尋「apple」(aa) 2/2"));
    h.render();
    assert_eq!(hit_bg(&h, "A", "1"), HIT_BG);
    assert_eq!(hit_bg(&h, "A", "2"), ratatui::style::Color::Blue);
}

#[test]
fn search_highlight_keeps_cjk_and_spill_geometry_intact() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "筆記本");
    put_cell(&mut h, 1, 0, "筆記本abcdefghijklmnop");
    type_search(&mut h, "筆記");
    h.render();
    assert_eq!(
        hit_bg(&h, "A", "1"),
        ratatui::style::Color::Blue,
        "cursor hit keeps the cursor style"
    );
    assert_eq!(
        hit_bg(&h, "A", "2"),
        HIT_BG,
        "CJK + spilling hit must be highlighted"
    );
    assert_eq!(
        hit_bg(&h, "B", "2"),
        ratatui::style::Color::Reset,
        "a borrowed continuation keeps its own inactive style"
    );
    assert_eq!(
        wide_tail_bg(&h, "A", "2"),
        ratatui::style::Color::Reset,
        "a wide-character tail must not carry the hit background"
    );
    let row2 = screen_row(&h, screen_cell(&h, "A", "2").1);
    assert!(
        compact(&row2).contains(&compact("筆記本abcdefghijklmnop")),
        "highlight must not change spill text or width:\n{row2}"
    );
}

#[test]
fn hit_cache_refills_only_on_key_changes_not_every_frame() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "apple");
    put_cell(&mut h, 1, 0, "apple");
    type_search(&mut h, "apple");
    assert_eq!(h.state.search_scan_count(), 1, "Enter scans once");
    // 重繪、走訪與游標移動只查快取（#162 的效能契約）。
    for _ in 0..5 {
        h.render();
    }
    h.press(KeyCode::Char('n'));
    h.render();
    h.press(KeyCode::Char('j'));
    h.render();
    assert_eq!(
        h.state.search_scan_count(),
        1,
        "redraw and navigation must not rescan used cells"
    );
    // 只改欄寬的提交不動顯示文字，也不算內容世代。
    h.press(KeyCode::Char('>'));
    h.render();
    assert_eq!(
        h.state.search_scan_count(),
        1,
        "view-only commit must keep the hit cache"
    );
    // 編輯、undo、redo、Alt+C、:set case 各讓失效鍵變一次。
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('a'));
    for _ in 0..5 {
        h.press(KeyCode::Backspace);
    }
    type_str(&mut h, "pear");
    h.press(KeyCode::Enter);
    h.render();
    assert_eq!(h.state.search_scan_count(), 2, "content commit rescans");
    h.press(KeyCode::Char('u'));
    h.render();
    assert_eq!(h.state.search_scan_count(), 3, "undo rescans");
    h.press_with_mods(KeyCode::Char('r'), KeyModifiers::CONTROL);
    h.render();
    assert_eq!(h.state.search_scan_count(), 4, "redo rescans");
    h.press_with_mods(KeyCode::Char('c'), KeyModifiers::ALT);
    h.render();
    assert_eq!(h.state.search_scan_count(), 5, "case toggle rescans");
    assert!(!type_cmd(&mut h, "set case off"));
    h.render();
    assert_eq!(h.state.search_scan_count(), 6, ":set case rescans");
}

#[test]
fn edit_and_history_invalidate_stale_hits() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "apple");
    put_cell(&mut h, 1, 0, "banana");
    put_cell(&mut h, 2, 0, "apple");
    type_search(&mut h, "apple");
    h.render();
    assert_eq!(hit_bg(&h, "A", "3"), HIT_BG);
    // 把 A3 改成 pear：提交世代一變，舊命中立刻失效。
    h.place_cursor(2, 0);
    h.press(KeyCode::Char('a'));
    for _ in 0..5 {
        h.press(KeyCode::Backspace);
    }
    type_str(&mut h, "pear");
    h.press(KeyCode::Enter);
    h.render();
    assert_eq!(
        hit_bg(&h, "A", "3"),
        ratatui::style::Color::Reset,
        "edited cell must lose its stale hit:\n{}",
        h.buffer_text()
    );
    assert_eq!(
        hit_bg(&h, "A", "1"),
        HIT_BG,
        "untouched hit must stay highlighted"
    );
    // undo 還原內容 → 命中回來；redo 再改回 → 命中再次消失。
    h.press(KeyCode::Char('u'));
    h.place_cursor(0, 1); // 離開 A3，才能看見 A3 的命中底色。
    h.render();
    assert_eq!(hit_bg(&h, "A", "3"), HIT_BG, "undo must restore the hit");
    h.press_with_mods(KeyCode::Char('r'), KeyModifiers::CONTROL);
    h.render();
    assert_eq!(
        hit_bg(&h, "A", "3"),
        ratatui::style::Color::Reset,
        "redo must invalidate the hit again"
    );
}

#[test]
fn sheet_switch_recomputes_hits_for_the_active_sheet() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "apple");
    assert!(!type_cmd(&mut h, "sheetnew Data"));
    put_cell(&mut h, 1, 1, "apple");
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('T')); // 回 Sheet1（環繞）。
    assert_eq!(h.state.active_sheet(), 0);
    type_search(&mut h, "apple");
    h.render();
    assert_eq!(hit_bg(&h, "A", "1"), ratatui::style::Color::Blue);
    // 切到 Data：Sheet1 的命中不得殘留；Data 的 B2 要重新命中。
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('t'));
    assert_eq!(h.state.active_sheet(), 1);
    h.place_cursor(0, 1); // 離開 A1，讓「有無殘留底色」可觀察。
    h.render();
    assert_eq!(
        hit_bg(&h, "A", "1"),
        ratatui::style::Color::Reset,
        "Sheet1's hit must not leak onto Data:\n{}",
        h.buffer_text()
    );
    assert_eq!(
        hit_bg(&h, "B", "2"),
        HIT_BG,
        "Data's own hit must be highlighted"
    );
    // 切回 Sheet1：命中由作用中工作表重算，而不是沿用或清空。
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('T'));
    h.place_cursor(0, 1);
    h.render();
    assert_eq!(hit_bg(&h, "A", "1"), HIT_BG);
}

#[test]
fn case_toggle_refreshes_highlights_but_keeps_hit_messages_verbatim() {
    let mut h = Harness::new(80, 20);
    put_case_fixture(&mut h);
    type_search(&mut h, "apple");
    h.render();
    assert_eq!(hit_bg(&h, "A", "1"), ratatui::style::Color::Blue);
    assert_eq!(hit_bg(&h, "A", "2"), HIT_BG);
    assert_eq!(hit_bg(&h, "A", "3"), HIT_BG);
    // Normal `Alt+C`：行為逐字不變（重算、跳 A3、訊息 (Aa) 1/1），畫面只剩 A3。
    h.press_with_mods(KeyCode::Char('c'), KeyModifiers::ALT);
    assert_eq!(h.state.cursor(), (2, 0));
    assert_eq!(h.state.status(), Some("搜尋「apple」(Aa) 1/1"));
    h.render();
    assert_eq!(hit_bg(&h, "A", "1"), ratatui::style::Color::Reset);
    assert_eq!(hit_bg(&h, "A", "2"), ratatui::style::Color::Reset);
    assert_eq!(hit_bg(&h, "A", "3"), ratatui::style::Color::Blue);
    // `:set case off` 只設定（游標不動、訊息不變），下一次繪製才更新高亮。
    assert!(!type_cmd(&mut h, "set case off"));
    assert_eq!(h.state.cursor(), (2, 0));
    assert_eq!(h.state.status(), Some("大小寫敏感：關"));
    h.render();
    assert_eq!(hit_bg(&h, "A", "1"), HIT_BG);
    assert_eq!(hit_bg(&h, "A", "2"), HIT_BG);
    assert_eq!(hit_bg(&h, "A", "3"), ratatui::style::Color::Blue);
}

#[test]
fn search_highlight_survives_overlay_round_trip_without_residue() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "筆記本");
    put_cell(&mut h, 1, 0, "筆記本");
    type_search(&mut h, "筆記");
    h.render();
    assert_eq!(hit_bg(&h, "A", "2"), HIT_BG);
    // 覆蓋層沿用既有清除策略；關閉後命中底色與寬字元文字都要回來。
    h.press(KeyCode::Char('?'));
    h.render();
    h.press(KeyCode::Esc);
    h.render();
    assert_eq!(
        hit_bg(&h, "A", "2"),
        HIT_BG,
        "highlight must return after the overlay closes"
    );
    assert_eq!(
        wide_tail_bg(&h, "A", "2"),
        ratatui::style::Color::Reset,
        "overlay round trip must not leave a styled wide tail"
    );
    let row2 = screen_row(&h, screen_cell(&h, "A", "2").1);
    assert!(
        row2.contains("筆記本"),
        "wide-character text must redraw without residue:\n{row2}"
    );
}

/// #162 手動驗收（不進一般 CI）：10 萬已用格下，搜尋只掃一次；之後的
/// 游標移動與重繪不得重掃命中集合，也不得延遲可感知。
///
/// 量測方式（`--release`，避免 debug 版渲染成本污染數字）：
///
/// ```text
/// ./scripts/cargo.sh test --release --no-run
/// BIN=$(ls target/release/deps/excel_rs-* | grep -v '\.d$' | head -1)
/// "$BIN" --ignored --exact tests::search::hundred_thousand_cells_keep_redraw_cached \
///     --nocapture
/// ```
///
/// 取樣：10 萬已用格 = 400 列 × 250 欄，一半含 `needle`（5 萬命中）；
/// `Enter` 計一次全掃，隨後 100 幀同游標重繪與 100 次 `n` 走訪（每次都已
/// 取快取）各自計時。數字見函式尾端註解（2026-11-12 實測）。
#[test]
#[ignore = "manual measurement: 100k used cells search once, then cached redraws"]
fn hundred_thousand_cells_keep_redraw_cached() {
    use std::time::Instant;

    let mut h = Harness::new(120, 40);
    for row in 0usize..400 {
        for col in 0usize..250 {
            let text = if (row + col).is_multiple_of(2) {
                "needle"
            } else {
                "haystack"
            };
            put_cell(&mut h, row, col, text);
        }
    }
    assert_eq!(h.state.cell_text(399, 249), "needle");
    assert_eq!(h.state.cell_text(399, 248), "haystack");

    let start = Instant::now();
    type_search(&mut h, "needle");
    let search = start.elapsed();

    // 快取有效：同一視窗重繪只畫可見格，不再掃 10 萬格。
    let start = Instant::now();
    for _ in 0..100 {
        h.render();
    }
    let redraw = start.elapsed();

    // `n` 也走已快取的命中序列；每次仍重繪一幀。
    let start = Instant::now();
    for _ in 0..100 {
        h.press(KeyCode::Char('n'));
        h.render();
    }
    let steps = start.elapsed();

    println!(
        "100k used cells: search {search:?}; cached redraw {redraw:?} \
         ({:.3} ms/frame); 100 n+redraw {steps:?} ({:.3} ms/step)",
        redraw.as_secs_f64() * 1000.0 / 100.0,
        steps.as_secs_f64() * 1000.0 / 100.0,
    );
    // 2026-11-12（release，本機）：search 6.9 ms；100 幀 29.9 ms（0.30
    // ms/frame）；100 次 n+redraw 59.0 ms（0.59 ms/step）。搜尋成本只在
    // 查詢／大小寫／工作表／內容世代變更時付一次。
}

fn type_search(h: &mut Harness, s: &str) {
    // 前導 `/` 進搜尋，逐字輸入，`Enter` 執行。
    h.press(KeyCode::Char('/'));
    assert_eq!(h.state.mode(), Mode::Search);
    type_str(h, s);
    h.press(KeyCode::Enter);
    assert_eq!(h.state.mode(), Mode::Normal);
}

/// 大小寫 fixture：A1=`Apple`、A2=`APPLE`、A3=`apple`（#122）。
fn put_case_fixture(h: &mut Harness) {
    put_cell(h, 0, 0, "Apple");
    put_cell(h, 1, 0, "APPLE");
    put_cell(h, 2, 0, "apple");
}

// ---- 命中高亮清除（#202） ----

/// #202 Esc 清除後狀態列文字（查詢保留、走訪仍可用）。
const HIT_DISMISSED: &str = "已清除命中高亮（查詢保留，n/N 可走訪）";

#[test]
fn esc_clears_search_highlight_but_keeps_query_and_cursor() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "apple");
    put_cell(&mut h, 1, 0, "apple");
    type_search(&mut h, "apple");
    h.render();
    assert_eq!(hit_bg(&h, "A", "2"), HIT_BG, "precondition: hit is painted");

    h.press(KeyCode::Esc);
    assert!(
        !h.state.search_highlight_visible(),
        "Esc must hide the hit highlight"
    );
    assert_eq!(
        h.state.search_query(),
        Some("apple"),
        "dismissal must keep the committed query"
    );
    assert_eq!(h.state.status(), Some(HIT_DISMISSED));

    h.render();
    assert_eq!(
        hit_bg(&h, "A", "2"),
        ratatui::style::Color::Reset,
        "the non-cursor hit must return to the plain background:\n{}",
        h.buffer_text()
    );
    assert_eq!(
        hit_fg(&h, "A", "2"),
        ratatui::style::Color::Reset,
        "the non-cursor hit must return to the default foreground"
    );
    assert_eq!(
        hit_bg(&h, "A", "1"),
        ratatui::style::Color::Blue,
        "the cursor keeps its own blue style"
    );
    assert_eq!(
        hit_bg(&h, "B", "1"),
        ratatui::style::Color::Reset,
        "a miss stays unstyled"
    );
    assert!(
        status_text(&h).contains(HIT_DISMISSED),
        "the status line must explain the dismissal:\n{}",
        h.buffer_text()
    );
}

#[test]
fn n_and_upper_n_bring_the_highlight_back() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "apple");
    put_cell(&mut h, 1, 0, "apple");
    type_search(&mut h, "apple");
    h.press(KeyCode::Esc);
    h.render();
    assert_eq!(hit_bg(&h, "A", "2"), ratatui::style::Color::Reset);

    h.press(KeyCode::Char('n'));
    assert!(
        h.state.search_highlight_visible(),
        "n is a jumping search action and must restore the highlight"
    );
    assert_eq!(h.state.status(), Some("搜尋「apple」(aa) 2/2"));
    h.render();
    assert_eq!(
        hit_bg(&h, "A", "1"),
        HIT_BG,
        "all hits must be painted again:\n{}",
        h.buffer_text()
    );
    assert_eq!(hit_bg(&h, "A", "2"), ratatui::style::Color::Blue);

    h.press(KeyCode::Esc);
    assert!(!h.state.search_highlight_visible());
    h.press(KeyCode::Char('N'));
    assert!(
        h.state.search_highlight_visible(),
        "N is a jumping search action and must restore the highlight"
    );
    assert_eq!(h.state.status(), Some("搜尋「apple」(aa) 1/2"));
}

#[test]
fn new_search_and_alt_c_bring_the_highlight_back() {
    let mut h = Harness::new(80, 20);
    put_case_fixture(&mut h);
    type_search(&mut h, "apple");
    h.press(KeyCode::Esc);
    assert!(!h.state.search_highlight_visible());

    // 新的 `/…Enter` 是會跳轉的搜尋動作。
    type_search(&mut h, "apple");
    assert!(h.state.search_highlight_visible());
    h.render();
    assert_eq!(hit_bg(&h, "A", "2"), HIT_BG);

    // Normal Alt+C 以已提交查詢立即重算，也恢復高亮。
    h.press(KeyCode::Esc);
    assert!(!h.state.search_highlight_visible());
    h.press_with_mods(KeyCode::Char('c'), KeyModifiers::ALT);
    assert!(
        h.state.search_highlight_visible(),
        "Normal Alt+C jumps with the committed query and must restore the highlight"
    );
    assert_eq!(h.state.status(), Some("搜尋「apple」(Aa) 1/1"));
}

#[test]
fn set_case_and_empty_search_do_not_restore_the_highlight() {
    let mut h = Harness::new(80, 20);
    put_case_fixture(&mut h);
    type_search(&mut h, "apple");
    h.press(KeyCode::Esc);
    assert!(!h.state.search_highlight_visible());

    // `:set case` 只設定、不跳轉（#122），因此不恢復高亮。
    assert!(!type_cmd(&mut h, "set case on"));
    assert!(
        !h.state.search_highlight_visible(),
        ":set case only sets the option"
    );
    assert_eq!(h.state.status(), Some("大小寫敏感：開"));

    // 空查詢 Enter 沿用 #162 契約：只關輸入列，不動查詢、不動旗標。
    h.press(KeyCode::Char('/'));
    assert_eq!(h.state.mode(), Mode::Search);
    h.press(KeyCode::Enter);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.search_query(), Some("apple"));
    assert!(!h.state.search_highlight_visible());
    assert_eq!(
        h.state.status(),
        Some("大小寫敏感：開"),
        "an empty search must not overwrite the status line"
    );
}

#[test]
fn pending_prefix_consumes_esc_before_the_highlight() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "apple");
    put_cell(&mut h, 1, 0, "apple");
    type_search(&mut h, "apple");
    h.press(KeyCode::Char('2'));
    assert_eq!(h.state.pending_count(), Some(2));

    h.press(KeyCode::Esc);
    assert_eq!(
        h.state.pending_count(),
        None,
        "the first Esc clears the pending count"
    );
    assert!(
        h.state.search_highlight_visible(),
        "a pending prefix owns the Esc; the highlight stays"
    );
    h.render();
    assert_eq!(hit_bg(&h, "A", "2"), HIT_BG);

    // 下一個 Esc 才清高亮。
    h.press(KeyCode::Esc);
    assert!(!h.state.search_highlight_visible());
    h.render();
    assert_eq!(hit_bg(&h, "A", "2"), ratatui::style::Color::Reset);
}

#[test]
fn visual_selection_consumes_esc_before_the_highlight() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "apple");
    put_cell(&mut h, 1, 0, "apple");
    type_search(&mut h, "apple");
    h.press(KeyCode::Char('v'));
    assert_eq!(h.state.mode(), Mode::Visual);

    h.press(KeyCode::Esc);
    assert_eq!(h.state.mode(), Mode::Normal, "the first Esc leaves Visual");
    assert!(
        h.state.search_highlight_visible(),
        "leaving Visual must not also clear the highlight"
    );
    h.render();
    assert_eq!(hit_bg(&h, "A", "2"), HIT_BG);

    h.press(KeyCode::Esc);
    assert!(!h.state.search_highlight_visible());
}

#[test]
fn esc_without_query_or_hits_is_quiet() {
    // 無查詢：Esc 不動任何狀態訊息。
    let mut clean = Harness::new(80, 20);
    assert_eq!(clean.state.status(), None);
    clean.press(KeyCode::Esc);
    assert_eq!(clean.state.status(), None);
    assert!(!clean.state.search_highlight_visible());

    // 有查詢但無命中（/zzz）：Esc 清旗標但不覆寫「無命中」訊息。
    let mut miss = Harness::new(80, 20);
    put_cell(&mut miss, 0, 0, "apple");
    type_search(&mut miss, "zzz");
    assert_eq!(miss.state.status(), Some("無命中：zzz"));
    miss.press(KeyCode::Esc);
    assert!(!miss.state.search_highlight_visible());
    assert_eq!(
        miss.state.status(),
        Some("無命中：zzz"),
        "a hitless dismissal must not claim it cleared a visible highlight"
    );
}

#[test]
fn hidden_highlight_sticks_across_edit_undo_sheet_switch_and_overlay() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "apple");
    put_cell(&mut h, 1, 0, "apple");
    type_search(&mut h, "apple");
    h.press(KeyCode::Esc);
    assert!(!h.state.search_highlight_visible());

    // 編輯提交：內容世代變了，但高亮維持關著。
    h.place_cursor(1, 0);
    h.press(KeyCode::Char('a'));
    for _ in 0..5 {
        h.press(KeyCode::Backspace);
    }
    type_str(&mut h, "pear");
    h.press(KeyCode::Enter);
    h.render();
    assert!(
        !h.state.search_highlight_visible(),
        "a commit must not resurrect it"
    );
    assert_eq!(hit_bg(&h, "A", "2"), ratatui::style::Color::Reset);

    // undo／redo 也不恢復。
    h.press(KeyCode::Char('u'));
    h.render();
    assert!(
        !h.state.search_highlight_visible(),
        "undo must not resurrect it"
    );
    h.press_with_mods(KeyCode::Char('r'), KeyModifiers::CONTROL);
    h.render();
    assert!(
        !h.state.search_highlight_visible(),
        "redo must not resurrect it"
    );

    // 換工作表、再換回來。
    assert!(!type_cmd(&mut h, "sheetnew Data"));
    assert!(!h.state.search_highlight_visible());
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('T'));
    h.render();
    assert!(
        !h.state.search_highlight_visible(),
        "a sheet switch must keep the dismissal"
    );

    // `?` 一覽往返：關閉後不得自己冒回來。
    h.press(KeyCode::Char('?'));
    h.render();
    h.press(KeyCode::Esc);
    h.render();
    assert!(
        !h.state.search_highlight_visible(),
        "an overlay round trip must keep the dismissal"
    );

    // 只有會跳轉的 `n` 才恢復，且用目前內容重算（A2 已是 pear）。
    h.press(KeyCode::Char('n'));
    assert!(h.state.search_highlight_visible());
    assert_eq!(h.state.status(), Some("搜尋「apple」(aa) 1/1"));
    h.render();
    assert_eq!(hit_bg(&h, "A", "1"), ratatui::style::Color::Blue);
    assert_eq!(hit_bg(&h, "A", "2"), ratatui::style::Color::Reset);
}

#[test]
fn dismissal_is_view_state_without_scans_undo_or_unsaved_changes() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "apple");
    type_search(&mut h, "apple");
    assert_eq!(h.state.search_scan_count(), 1);
    let undo_depth = h.state.undo_depth();
    let unsaved_target = tmp_path("dismiss-view-state.xlsx");
    h.state.stage_save_target(unsaved_target.clone());

    h.press(KeyCode::Esc);
    h.render();
    assert_eq!(
        h.state.search_scan_count(),
        1,
        "Esc only reads the warm hit cache"
    );
    assert_eq!(
        h.state.undo_depth(),
        undo_depth,
        "dismissal is not undoable"
    );
    assert_eq!(h.state.redo_depth(), 0);
    assert!(!h.state.is_dirty(), "dismissal is not an unsaved change");
    assert!(
        !unsaved_target.exists(),
        "dismissal must not write the file"
    );

    // 隱藏時仍照常失效重算：編輯提交讓內容世代前進，下一幀就重掃。
    h.press(KeyCode::Char('a'));
    for _ in 0..5 {
        h.press(KeyCode::Backspace);
    }
    type_str(&mut h, "pear");
    h.press(KeyCode::Enter);
    h.render();
    assert_eq!(
        h.state.search_scan_count(),
        2,
        "the hidden highlight must still follow content revisions"
    );
    assert!(
        !h.state.search_highlight_visible(),
        "the rescan must not make the highlight visible again"
    );
}

#[test]
fn hidden_highlight_survives_document_switch() {
    let path = write_open_fixture("dismiss-document.xlsx");
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "apple");
    put_cell(&mut h, 1, 0, "apple");
    let baseline = save_baseline(&mut h);
    type_search(&mut h, "apple");
    h.press(KeyCode::Esc);
    assert!(!h.state.search_highlight_visible());

    // `:new`：查詢與高亮狀態都跨文件保留（查詢本來就跨文件，#162）。
    assert!(!type_cmd(&mut h, "new"));
    assert_eq!(h.state.search_query(), Some("apple"));
    assert!(!h.state.search_highlight_visible());

    // `:e`：install_document 不清旗標。
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));
    assert_eq!(h.state.search_query(), Some("apple"));
    assert!(!h.state.search_highlight_visible());

    // 新文件有命中時，`n` 才恢復，並用新內容重算。
    put_cell(&mut h, 0, 0, "apple");
    h.press(KeyCode::Char('n'));
    assert!(h.state.search_highlight_visible());
    assert_eq!(h.state.status(), Some("搜尋「apple」(aa) 1/1"));

    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(&baseline);
}

#[test]
fn esc_dismisses_an_existing_highlight_with_vim_off() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "apple");
    put_cell(&mut h, 1, 0, "apple");
    type_search(&mut h, "apple");
    h.press_with_mods(
        KeyCode::Char('o'),
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    );
    assert!(!h.state.vim_enabled());
    assert!(h.state.search_highlight_visible());

    h.press(KeyCode::Esc);
    assert!(
        !h.state.search_highlight_visible(),
        "an existing highlight is dismissable even with Vim off"
    );
    assert_eq!(h.state.search_query(), Some("apple"));
    assert_eq!(h.state.status(), Some(HIT_DISMISSED));
}
