//! 按鍵一覽與公式速查覆蓋。
//!
//! #131 從 `src/tests.rs` 依區域拆出；行為與介面不變。

use crossterm::event::{KeyCode, KeyModifiers};

use crate::test_support::*;
use crate::ui::OverlayKind;
use crate::vim::Mode;

// ---- 按鍵一覽覆蓋（?） ----

/// 一覽畫面列的框內文字（去左右邊框與空白；群間空行斷言用）。
fn row_inner(h: &Harness, y: u16) -> String {
    screen_row(h, y)
        .trim_start_matches('│')
        .trim_end_matches('│')
        .trim()
        .to_string()
}

/// 一覽內容列中，同時含 `key` 與 `action` 的畫面列（找不到即失敗）。
fn help_entry_row(h: &Harness, key: &str, action: &str) -> u16 {
    (0..h.terminal.backend().buffer().area.height)
        .find(|&y| {
            let row = screen_row(h, y);
            row.contains(key) && row.contains(action)
        })
        .unwrap_or_else(|| {
            panic!(
                "help row {key}／{action} must be on screen:\n{}",
                h.buffer_text()
            )
        })
}

#[test]
fn help_overlay_opens_in_normal_with_legend_groups_and_vim_badge() {
    // #199 主切面：80×24 開一覽，框標題、固定圖例、第一群與右緣 `V` 徽章
    // 全部看得見；沒有舊四欄標頭，寬度足夠時 `h/l` 不作用。
    let mut h = Harness::new(80, 24);
    assert_ne!(h.state.overlay().kind(), Some(OverlayKind::Help));
    h.press(KeyCode::Char('?'));
    assert!(
        h.state.overlay().kind() == Some(OverlayKind::Help),
        "Normal ? must open the overlay"
    );
    h.render();
    let text = h.buffer_text();
    let compact_text = compact(&text);
    // 框標題（畫在邊框上，不是內容列）。
    assert!(
        compact_text.contains(&compact(crate::vim::HELP_TITLE)),
        "help must render its frame title:\n{text}"
    );
    // 固定圖例：存檔規則＋自動暫存＋徽章說明。
    for want in [
        crate::format::SAVE_TARGET_REASON,
        "自動暫存每 60 秒",
        "V＝需 Vim，空白＝開關無關",
    ] {
        assert!(
            compact_text.contains(&compact(want)),
            "help legend must carry {want}:\n{text}"
        );
    }
    // 第一群與它的條目。
    assert!(
        compact_text.contains(&compact("▍ Normal 導覽")),
        "help must label the first group:\n{text}"
    );
    for key in ["hjkl", "gg", "G"] {
        assert!(text.contains(key), "help must list {key}:\n{text}");
    }
    // 舊四欄標頭與 ASCII 分隔符都不見了。
    assert!(
        !compact_text.contains("按鍵動作說明"),
        "the old column header must be gone:\n{text}"
    );
    assert!(
        !text.contains('|'),
        "help must not draw ASCII column separators:\n{text}"
    );
    // 群間空一行：Normal 條目之後、Visual 群標題之前。
    let visual_y = (0..24)
        .find(|&y| row_inner(&h, y).contains("Visual 與剪貼結構"))
        .expect("Visual group header must be on screen");
    assert!(
        row_inner(&h, visual_y - 1).is_empty(),
        "groups must be separated by one blank row:\n{text}"
    );
    // `V` 徽章在說明欄之後；80 欄時 Normal 的說明欄被夾到右緣，徽章仍
    // 可見：hjkl 需 Vim，方向鍵開關無關。
    let hjkl_y = help_entry_row(&h, "hjkl", "移動");
    assert_eq!(badge_at(&h, hjkl_y), 'V', "hjkl must carry the V badge");
    let arrow_y = help_entry_row(&h, "方向鍵", "移動");
    assert_eq!(
        badge_at(&h, arrow_y),
        ' ',
        "arrow keys are switch-independent"
    );
    // 同一群的動作與說明逐欄對齊。
    let gg_y = help_entry_row(&h, "gg", "到頂");
    let action_x = text_x(&h, hjkl_y, "移動").expect("hjkl action");
    assert_eq!(
        text_x(&h, gg_y, "到頂"),
        Some(action_x),
        "actions must align"
    );
    let desc_x = text_x(&h, hjkl_y, "左下上右一格").expect("hjkl description");
    assert_eq!(
        text_x(&h, gg_y, "首列保持欄"),
        Some(desc_x),
        "descriptions must align"
    );
    // 80×24：Normal 藏 4 欄、Visual 藏 8 欄；`l` 只捲說明欄，動作欄不動。
    assert_eq!(h.state.overlay().h_offset(), 0);
    assert_eq!(
        h.state.overlay().geometry().max_h_offset,
        8,
        "80×24 hides the longest tails"
    );
    let before = h.buffer_text();
    h.press(KeyCode::Char('l'));
    h.render();
    assert_eq!(h.state.overlay().h_offset(), 1);
    assert_ne!(
        before,
        h.buffer_text(),
        "l must scroll the description column"
    );
    assert_eq!(
        text_x(&h, hjkl_y, "移動"),
        Some(action_x),
        "the action column must not move with l"
    );
}
#[test]
fn help_overlay_documents_explicit_encoding_on_w_and_wq_entries() {
    // #138／#140／#199：`:e`、`:w`、`:wq` 都說得出 `++enc=編碼`；`:e` 的
    // key 保持穩定（CODING_STANDARDS Help directory）。
    let entries = crate::vim::help_entries();
    for key in [":e [路徑]", ":w [路徑]", ":wq [路徑]"] {
        let entry = entries
            .iter()
            .find(|entry| entry.key == key)
            .unwrap_or_else(|| panic!("directory must list {key}"));
        assert!(
            entry.desc.contains("++enc=編碼"),
            "{key} must mention ++enc= for CSV: {:?}",
            entry.desc
        );
    }
    let e = entries
        .iter()
        .find(|entry| entry.key == ":e [路徑]")
        .unwrap();
    assert!(
        e.desc.contains(":e! 強制"),
        "the :e! forcing hint must stay"
    );

    let mut h = Harness::help_overlay();
    h.press(KeyCode::Char('?'));
    h.render();
    let text = compact(&h.buffer_text());
    for key in [":e[路徑]", ":w[路徑]", ":wq[路徑]"] {
        assert!(
            text.contains(key),
            "help overlay must list {key}:\n{}",
            h.buffer_text()
        );
    }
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
    assert_eq!(h.state.overlay().kind(), Some(OverlayKind::Help));
    h.render();
    let open = h.buffer_text();
    assert!(
        compact(&open).contains(&compact(crate::vim::HELP_TITLE)),
        "help overlay must render its title while open:\n{open}"
    );

    h.press(KeyCode::Esc);
    assert_ne!(h.state.overlay().kind(), Some(OverlayKind::Help));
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
    assert!(
        !compact_text.contains(&compact(crate::vim::HELP_TITLE)),
        "first frame after closing help must not keep the title:\n{text}"
    );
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
    assert!(
        h.state.overlay().kind() == Some(OverlayKind::Help),
        "Visual ? must open help"
    );
    assert_eq!(h.state.cursor(), (1, 1));

    h.press(KeyCode::Esc);
    assert!(
        h.state.overlay().kind() != Some(OverlayKind::Help),
        "Esc must close help"
    );
    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(h.state.cursor(), (1, 1));
    assert_eq!(h.state.selection().anchor, anchor);

    h.press(KeyCode::Char('?'));
    assert_eq!(h.state.overlay().kind(), Some(OverlayKind::Help));
    h.press(KeyCode::Char('?'));
    assert!(
        h.state.overlay().kind() != Some(OverlayKind::Help),
        "? must close help"
    );
    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(h.state.cursor(), (1, 1));
    assert_eq!(h.state.selection().anchor, anchor);

    h.press(KeyCode::Char('?'));
    assert_eq!(h.state.overlay().kind(), Some(OverlayKind::Help));
    let quit = h.press(KeyCode::Char('q'));
    assert!(!quit, "q closing help must not quit main loop");
    assert!(
        h.state.overlay().kind() != Some(OverlayKind::Help),
        "q must close help"
    );
    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(h.state.cursor(), (1, 1));
    assert_eq!(h.state.selection().anchor, anchor);

    // Normal 下 q 關閉同樣不離開，且游標原位。
    h.press(KeyCode::Esc);
    assert_eq!(h.state.mode(), Mode::Normal);
    h.place_cursor(4, 2);
    h.press(KeyCode::Char('?'));
    assert_eq!(h.state.overlay().kind(), Some(OverlayKind::Help));
    let quit2 = h.press(KeyCode::Char('q'));
    assert!(!quit2, "q closing help in Normal must not quit");
    assert_ne!(h.state.overlay().kind(), Some(OverlayKind::Help));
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
    assert_eq!(h.state.overlay().kind(), Some(OverlayKind::Help));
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
    assert_ne!(h.state.overlay().kind(), Some(OverlayKind::Help));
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
    assert_eq!(h2.state.overlay().kind(), Some(OverlayKind::Help));
    h2.press(KeyCode::Char('q'));
    assert_ne!(h2.state.overlay().kind(), Some(OverlayKind::Help));
    assert!(!h2.state.is_dirty(), "help must not dirty a clean buffer");
}

#[test]
fn help_overlay_shows_eight_groups_in_order_with_combos_and_vim_badges() {
    // #199／#202 主切面之二：八群全量、群序、組合鍵、右緣 `V` 徽章與群間
    // 空行；harness 高度由目錄推導，整份一覽都在畫面上。
    let mut h = Harness::help_overlay();
    h.press(KeyCode::Char('?'));
    assert_eq!(h.state.overlay().kind(), Some(OverlayKind::Help));
    h.render();
    let text = h.buffer_text();
    let compact_text = compact(&text);
    let mut last = None;
    for group in crate::vim::HELP_GROUPS {
        let needle = compact(&format!("▍ {group}"));
        let at = compact_text
            .find(&needle)
            .unwrap_or_else(|| panic!("help must show group {group}:\n{text}"));
        if let Some(previous) = last {
            assert!(
                at > previous,
                "groups must follow HELP_GROUPS order:\n{text}"
            );
        }
        last = Some(at);
    }
    // 群間空行數恰為群數減一，且不連續。
    let height = h.terminal.backend().buffer().area.height;
    let blanks: Vec<u16> = (2..height)
        .filter(|&y| row_inner(&h, y).is_empty())
        .collect();
    assert_eq!(
        blanks.len(),
        crate::vim::HELP_GROUPS.len() - 1,
        "one blank row between eight groups:\n{text}"
    );
    assert!(
        blanks.windows(2).all(|pair| pair[1] - pair[0] > 1),
        "group separators must be single rows:\n{text}"
    );
    // 組合鍵。
    for key in ["gg", "gt", "ri", "ro", "rd", "ci", "co", "cd"] {
        assert!(text.contains(key), "help must list combo {key}:\n{text}");
    }
    // 命令區代表條目與最後的當機還原群（全量可見、沒有截斷）。
    for want in [":w [路徑]", ":help", "set vim", "/", "recovered.xlsx"] {
        assert!(
            compact_text.contains(&compact(want)),
            "help must list {want}:\n{text}"
        );
    }
    assert!(
        !compact_text.contains('…'),
        "80/120-column windows must not truncate:\n{text}"
    );
    // 徽章：命令區的 `Alt+C` 需 Vim；`:help` 開關無關。
    let alt_c_y = help_entry_row(&h, "Alt+C", "大小寫切換");
    let badge_x = last_symbol_x(&h, alt_c_y, "V").expect("Alt+C must carry the V badge");
    let help_y = help_entry_row(&h, ":help", "按鍵一覽");
    assert_eq!(
        symbol_at(&h, badge_x, help_y),
        " ",
        "switch-independent rows leave the badge column blank"
    );
}
#[test]
fn help_overlay_scrolls_with_jk_arrows_and_clamps() {
    // #23：小高度下 j/k/↑/↓ 改變可見條目，頂底超界夾取不 panic；圖例與
    // footer 不隨捲動移動（#199）。
    let mut h = Harness::new(80, 10);
    h.press(KeyCode::Char('?'));
    assert_eq!(h.state.overlay().kind(), Some(OverlayKind::Help));
    h.render();
    let top_text = h.buffer_text();
    let legend_y = (0..10)
        .find(|&y| screen_row(&h, y).contains("自動暫存"))
        .expect("fixed legend must render");
    // 同偏移重繪必須穩定。
    h.render();
    assert_eq!(top_text, h.buffer_text(), "double render must be stable");
    assert!(top_text.contains("hjkl"), "top must show hjkl:\n{top_text}");
    // j 下滾一列，畫面必變；圖例不動。
    h.press(KeyCode::Char('j'));
    h.render();
    let scrolled = h.buffer_text();
    assert_ne!(top_text, scrolled, "j must change visible help entries");
    assert!(
        screen_row(&h, legend_y).contains("自動暫存"),
        "the fixed legend must not scroll"
    );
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
    // 底部超界夾取不 panic，到底顯示當機還原群的最後一條。
    for _ in 0..200 {
        h.press(KeyCode::Char('j'));
    }
    h.render();
    let bottom = h.buffer_text();
    assert!(
        compact(&bottom).contains("recovered.xlsx"),
        "bottom must show the last help entry:\n{bottom}"
    );
    h.press(KeyCode::Char('j'));
    h.press(KeyCode::Down);
    h.render();
    assert_eq!(bottom, h.buffer_text(), "bottom clamp must stay");
}
#[test]
fn help_overlay_half_page_and_resize_reclamps() {
    // #23：半頁鍵翻半頁，縮放視窗後重夾取不 panic；#199 的圖例預算也跟著
    // 重算。
    let mut h = Harness::new(80, 12);
    h.press(KeyCode::Char('?'));
    h.render();
    let top = h.buffer_text();
    // 80×12：內容 8 列 → 半頁 4 列。
    let step = help_content_rows(12, 80) / 2;
    assert_eq!(step, 4);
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
    assert!(compact(&h.buffer_text()).contains("recovered.xlsx"));
    h.resize(80, 30);
    h.render();
    let enlarged = h.buffer_text();
    assert!(
        compact(&enlarged).contains("當機還原（提示時）"),
        "enlarged help must render:\n{enlarged}"
    );
    // 再縮小：仍可捲且不 panic。
    h.resize(80, 10);
    h.render();
    let shrunk = h.buffer_text();
    assert!(
        compact(&shrunk).contains("滾輪捲動"),
        "shrunk help must keep its fixed footer:\n{shrunk}"
    );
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
    assert_eq!(h.state.overlay().kind(), Some(OverlayKind::Help));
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
    assert_ne!(h.state.overlay().kind(), Some(OverlayKind::Help));
    assert_eq!(h.state.cursor(), (3, 2));
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.workbook_snapshot(), wb);
    assert!(h.state.is_dirty());
    // 重開由頂開始（偏移歸零）。
    h.press(KeyCode::Char('?'));
    assert_eq!(h.state.overlay().kind(), Some(OverlayKind::Help));
    assert_eq!(h.state.overlay().scroll(), 0);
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
    assert_eq!(v.state.overlay().kind(), Some(OverlayKind::Help));
    v.press(KeyCode::Char('j'));
    v.press(KeyCode::Down);
    v.render();
    assert_eq!(v.state.cursor(), cursor);
    assert_eq!(v.state.selection().anchor, anchor);
    v.press(KeyCode::Esc);
    assert_ne!(v.state.overlay().kind(), Some(OverlayKind::Help));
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
        h.state.overlay().kind() != Some(OverlayKind::Help),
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
        c.state.overlay().kind() != Some(OverlayKind::Help),
        "CommandLine ? must not open help overlay"
    );
    assert_eq!(c.state.mode(), Mode::CommandLine);
    assert_eq!(c.state.cmdline_text(), "?");
    c.press(KeyCode::Esc);
    assert_eq!(c.state.mode(), Mode::Normal);
    assert_ne!(c.state.overlay().kind(), Some(OverlayKind::Help));

    // 搜尋輸入內 `?` 為輸入問號。
    let mut s = Harness::new(80, 20);
    s.press(KeyCode::Char('/'));
    assert_eq!(s.state.mode(), Mode::Search);
    s.press(KeyCode::Char('?'));
    assert!(
        s.state.overlay().kind() != Some(OverlayKind::Help),
        "Search ? must not open help overlay"
    );
    assert_eq!(s.state.mode(), Mode::Search);
    assert_eq!(s.state.cmdline_text(), "?");
    s.press(KeyCode::Esc);
    assert_eq!(s.state.mode(), Mode::Normal);
    assert_ne!(s.state.overlay().kind(), Some(OverlayKind::Help));
}

#[test]
fn help_opens_with_vim_off_and_marks_vim() {
    // #24／#199：Vim 關閉時 Normal / Visual 按 `?` 仍可開啟；徽章圖例仍
    // 說明 `V`，需 Vim 的條目照常帶徽章。
    let mut h = Harness::new(100, 24);
    h.state.set_vim(false);
    assert!(!h.state.vim_enabled());
    assert_eq!(h.state.mode(), Mode::Normal);
    h.press(KeyCode::Char('?'));
    assert!(
        h.state.overlay().kind() == Some(OverlayKind::Help),
        "vim off Normal ? must open help"
    );
    h.render();
    let text = h.buffer_text();
    let compact_text = compact(&text);
    assert!(text.contains("hjkl"), "help must list hjkl:\n{text}");
    assert!(
        compact_text.contains(&compact("V＝需 Vim，空白＝開關無關")),
        "help must keep the badge legend:\n{text}"
    );
    let hjkl_y = help_entry_row(&h, "hjkl", "移動");
    let badge_x = last_symbol_x(&h, hjkl_y, "V").expect("hjkl must carry the V badge");
    let arrow_y = help_entry_row(&h, "方向鍵", "移動");
    assert_eq!(
        symbol_at(&h, badge_x, arrow_y),
        " ",
        "switch-independent rows leave the badge column blank"
    );
    h.press(KeyCode::Esc);
    assert_ne!(h.state.overlay().kind(), Some(OverlayKind::Help));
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
        r.state.overlay().kind() == Some(OverlayKind::Help),
        "after vim toggle off, ? must still open help"
    );
    r.press(KeyCode::Esc);
    assert_ne!(r.state.overlay().kind(), Some(OverlayKind::Help));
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
    assert_eq!(h.state.overlay().kind(), Some(OverlayKind::Help));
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
    assert_ne!(h.state.overlay().kind(), Some(OverlayKind::Help));
    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(h.state.selection().anchor, anchor);
    assert_eq!(h.state.cursor(), cursor);

    // `?` 關閉同樣保留。
    h.press(KeyCode::Char('?'));
    assert_eq!(h.state.overlay().kind(), Some(OverlayKind::Help));
    h.press(KeyCode::Char('?'));
    assert_ne!(h.state.overlay().kind(), Some(OverlayKind::Help));
    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(h.state.selection().anchor, anchor);
    assert_eq!(h.state.cursor(), cursor);

    // `q` 關閉不離開主迴圈，同樣保留。
    h.press(KeyCode::Char('?'));
    assert_eq!(h.state.overlay().kind(), Some(OverlayKind::Help));
    let quit = h.press(KeyCode::Char('q'));
    assert!(!quit, "q closing help must not quit main loop");
    assert_ne!(h.state.overlay().kind(), Some(OverlayKind::Help));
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
fn colon_help_opens_the_same_overlay_without_a_status_message() {
    // #199：`:help` 是 `?` 的別名，開同一個全螢幕一覽、不產生狀態列訊息；
    // 帶參數是用法錯誤，`:help <關鍵字>` 留給未來。
    let mut h = Harness::new(80, 24);
    h.place_cursor(3, 2);
    assert!(!type_cmd(&mut h, "help"));
    assert!(
        h.state.overlay().kind() == Some(OverlayKind::Help),
        ":help must open the overlay"
    );
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.status(), None, ":help must not write a status line");
    h.render();
    let text = h.buffer_text();
    assert!(
        compact(&text).contains(&compact(crate::vim::HELP_TITLE)),
        "the ? overlay and :help must be the same screen:\n{text}"
    );
    // Esc 回原游標／模式，且沒有殘留訊息。
    h.press(KeyCode::Esc);
    assert_ne!(h.state.overlay().kind(), Some(OverlayKind::Help));
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor(), (3, 2));
    assert_eq!(h.state.status(), None);
    // 參數是用法錯誤：不開覆蓋、狀態列報用法。
    assert!(!type_cmd(&mut h, "help x"));
    assert_ne!(h.state.overlay().kind(), Some(OverlayKind::Help));
    assert_eq!(h.state.status(), Some("用法：:help"));
    // Vim 關閉時仍可開（逃生口語義）。
    h.state.set_vim(false);
    assert!(!type_cmd(&mut h, "help"));
    assert!(
        h.state.overlay().kind() == Some(OverlayKind::Help),
        ":help must work with vim off"
    );
    h.press(KeyCode::Esc);
    assert_ne!(h.state.overlay().kind(), Some(OverlayKind::Help));
}
#[test]
fn help_overlay_freezes_key_and_action_columns_while_the_description_scrolls() {
    // #199 follow-up：`h/l` 只捲動說明欄；按鍵欄、動作欄、群標題與徽章欄
    // 都不動，徽章固定在該群說明欄之後（70 欄時說明欄被夾到右緣）。
    let mut h = Harness::new(70, 24);
    h.press(KeyCode::Char('?'));
    h.render();
    assert_eq!(h.state.overlay().geometry().max_h_offset, 18);
    // g= 列在 Visual 群：往下捲到它，尾端的「Vim」被藏在說明欄之外。
    for _ in 0..12 {
        h.press(KeyCode::Char('j'));
    }
    h.render();
    let y = help_entry_row(&h, "g=", "自動適寬");
    let action_x = text_x(&h, y, "自動適寬").expect("g= action");
    let before = screen_row(&h, y);
    assert!(
        before.starts_with("│  g="),
        "the key column must stay at the left edge: {before:?}"
    );
    assert!(before.contains('…'), "narrow window must mark truncation");
    assert!(
        !before.contains("Vim"),
        "the tail must be hidden: {before:?}"
    );
    assert_eq!(badge_at(&h, y), 'V', "the badge must stay aligned");
    // l 到底：尾端出現，按鍵欄、動作欄與徽章都不動。
    for _ in 0..18 {
        h.press(KeyCode::Char('l'));
    }
    assert_eq!(h.state.overlay().h_offset(), 18);
    h.render();
    let after = screen_row(&h, y);
    assert!(
        after.starts_with("│  g="),
        "the key column must not move horizontally: {after:?}"
    );
    assert!(
        after.contains("不須 Vim"),
        "the hidden tail must appear after l: {after:?}"
    );
    assert_eq!(
        text_x(&h, y, "自動適寬"),
        Some(action_x),
        "the action column must not move with l"
    );
    assert_eq!(badge_at(&h, y), 'V', "the badge must not move with l");
    // 群標題不隨水平偏移移動。
    let group_y = (0..24)
        .find(|&y| row_inner(&h, y).contains("Visual 與剪貼結構"))
        .expect("Visual group header must stay on screen");
    assert!(row_inner(&h, group_y).starts_with('▍'));
}

#[test]
fn help_overlay_horizontal_scroll_clamps_and_wide_windows_do_not_scroll() {
    // #199：窄窗 `h/l`（←/→、H/L 同義）夾在 0..=上限；寬窗上限 0，
    // `l` 不作用；偏移只動文字視窗。
    let mut h = Harness::new(70, 24);
    h.press(KeyCode::Char('?'));
    h.render();
    assert_eq!(h.state.overlay().geometry().max_h_offset, 18);
    // 12 次 j 讓 g= 列可見。
    for _ in 0..12 {
        h.press(KeyCode::Char('j'));
    }
    h.render();
    let y = help_entry_row(&h, "g=", "自動適寬");
    let top = h.buffer_text();
    // l 一次一欄；夾取。
    h.press(KeyCode::Char('l'));
    assert_eq!(h.state.overlay().h_offset(), 1);
    h.render();
    assert_ne!(top, h.buffer_text(), "l must move the text window");
    for _ in 0..50 {
        h.press(KeyCode::Char('l'));
    }
    assert_eq!(
        h.state.overlay().h_offset(),
        18,
        "l must clamp at the limit"
    );
    h.press(KeyCode::Char('l'));
    assert_eq!(h.state.overlay().h_offset(), 18);
    // h 回推；箭頭與 H/L 同義。
    h.press(KeyCode::Char('h'));
    assert_eq!(h.state.overlay().h_offset(), 17);
    h.press(KeyCode::Right);
    assert_eq!(h.state.overlay().h_offset(), 18);
    h.press(KeyCode::Left);
    assert_eq!(h.state.overlay().h_offset(), 17);
    h.press(KeyCode::Char('L'));
    assert_eq!(h.state.overlay().h_offset(), 18);
    h.press(KeyCode::Char('H'));
    assert_eq!(h.state.overlay().h_offset(), 17);
    for _ in 0..20 {
        h.press(KeyCode::Char('h'));
    }
    assert_eq!(h.state.overlay().h_offset(), 0);
    h.render();
    assert_eq!(
        top,
        h.buffer_text(),
        "h back to the left edge restores the screen"
    );
    assert!(
        !screen_row(&h, y).contains("Vim"),
        "the tail must be hidden again at offset zero"
    );

    // 寬窗：全部放得下，`l` 不作用。
    let mut wide = Harness::new(100, 30);
    wide.press(KeyCode::Char('?'));
    wide.render();
    assert_eq!(wide.state.overlay().geometry().max_h_offset, 0);
    let before = wide.buffer_text();
    wide.press(KeyCode::Char('l'));
    wide.press(KeyCode::Right);
    wide.render();
    assert_eq!(wide.state.overlay().h_offset(), 0);
    assert_eq!(
        before,
        wide.buffer_text(),
        "wide window must ignore horizontal scrolling"
    );
    // 100×30 的群序與內容仍正確。
    let text = compact(&wide.buffer_text());
    assert!(text.contains(&compact("▍ Normal 導覽")));
    assert!(!text.contains(&compact("按鍵動作說明")));
}
#[test]
fn help_overlay_short_scroll_clamps_stable_and_returns_cursor() {
    // #27／#199：矮窗下仍可捲到頂到底並夾取，重繪穩定，resize 重夾取合法；
    // 一覽唯讀，關閉後游標與選取不變。
    let mut h = Harness::new(80, 10);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "x");
    h.press(KeyCode::Esc);
    assert!(h.state.is_dirty(), "setup edit must dirty");
    h.place_cursor(3, 2);
    let wb = h.state.workbook_snapshot();
    let sheet = h.state.active_sheet();
    h.press(KeyCode::Char('?'));
    assert_eq!(h.state.overlay().kind(), Some(OverlayKind::Help));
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
        compact(&bottom).contains("recovered.xlsx"),
        "short bottom must show the last help entry:\n{bottom}"
    );
    h.render();
    assert_eq!(bottom, h.buffer_text(), "short bottom stable");
    for _ in 0..5 {
        h.press(KeyCode::Char('j'));
    }
    h.render();
    assert_eq!(bottom, h.buffer_text(), "bottom clamp must stay");
    let max = h.state.overlay().geometry().max_scroll;
    assert!(
        h.state.overlay().scroll() <= max,
        "scroll must be within max {max}"
    );
    h.resize(80, 30);
    h.render();
    let max2 = h.state.overlay().geometry().max_scroll;
    assert!(h.state.overlay().scroll() <= max2);
    assert!(
        compact(&h.buffer_text()).contains("滾輪捲動"),
        "help must keep its fixed footer after resize"
    );
    h.resize(80, 10);
    h.render();
    let max3 = h.state.overlay().geometry().max_scroll;
    assert!(h.state.overlay().scroll() <= max3);
    assert_eq!(h.state.cursor(), (3, 2));
    assert_eq!(h.state.workbook_snapshot(), wb);
    assert_eq!(h.state.active_sheet(), sheet);
    assert!(h.state.is_dirty());
    h.press(KeyCode::Esc);
    assert_ne!(h.state.overlay().kind(), Some(OverlayKind::Help));
    assert_eq!(h.state.cursor(), (3, 2));
    h.press(KeyCode::Char('?'));
    assert_eq!(h.state.overlay().scroll(), 0);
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
#[test]
fn help_overlay_narrowest_window_keeps_the_frame_and_does_not_panic() {
    // #199：極窄窗（文字視窗被夾成 0 欄）仍畫邊框與 footer、不 panic；
    // `h/l` 永遠在 `0..=上限` 內。
    for width in [12u16, 18, 20, 21, 23, 30] {
        let mut h = Harness::new(width, 12);
        h.press(KeyCode::Char('?'));
        h.render();
        assert!(
            h.state.overlay().kind() == Some(OverlayKind::Help),
            "{width}: overlay must open"
        );
        let text = h.buffer_text();
        assert!(
            text.contains('┌') && text.contains('└'),
            "{width}: frame must render:\n{text}"
        );
        assert!(
            compact(&text).contains("點擊"),
            "{width}: footer must render:\n{text}"
        );
        assert!(h.state.overlay().h_offset() <= h.state.overlay().geometry().max_h_offset);
        // 逐欄右移並重繪：一覽內每個群的文字視窗寬度不同，偏移會落在
        // 寬字元中間或 1 欄視窗（#199 review 回歸鎖，曾在此 panic）。
        for _ in 0..3 {
            h.press(KeyCode::Char('l'));
            assert!(h.state.overlay().h_offset() <= h.state.overlay().geometry().max_h_offset);
            h.render();
        }
        h.press(KeyCode::Char('h'));
        h.press(KeyCode::Esc);
        assert_ne!(h.state.overlay().kind(), Some(OverlayKind::Help));
    }
}

#[test]
fn help_overlay_gg_and_g_jump_to_top_and_bottom() {
    // #199：`gg` 到頂、`G` 到底；`g` 待續只在下一鍵是 `g` 時到頂，其餘鍵
    // 清待續後照常處理；數字前綴在一覽內仍不累積。
    let mut h = Harness::new(80, 24);
    h.press(KeyCode::Char('?'));
    h.render();
    assert_eq!(h.state.overlay().scroll(), 0);
    h.press(KeyCode::Char('G'));
    h.render();
    assert_eq!(
        h.state.overlay().scroll(),
        h.state.overlay().geometry().max_scroll
    );
    let bottom = h.buffer_text();
    assert!(
        compact(&bottom).contains("recovered.xlsx"),
        "G must land on the last entry:\n{bottom}"
    );
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('g'));
    h.render();
    assert_eq!(h.state.overlay().scroll(), 0);
    assert!(
        h.buffer_text().contains("hjkl"),
        "gg must return to the first entry"
    );
    // `g` 後按 `j` 仍只捲一列（待續清掉、照常處理）。
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.overlay().scroll(), 1);
    // `g` 後按 `q` 關閉（待續清掉、q 照常關閉）。
    h.press(KeyCode::Char('g'));
    assert!(
        !h.press(KeyCode::Char('q')),
        "q must not quit the main loop"
    );
    assert_ne!(h.state.overlay().kind(), Some(OverlayKind::Help));
    // 數字前綴無效：`3` 被吞掉，`j` 只捲一列。
    h.press(KeyCode::Char('?'));
    h.render();
    h.press(KeyCode::Char('3'));
    h.press(KeyCode::Char('j'));
    assert_eq!(
        h.state.overlay().scroll(),
        1,
        "digits must not prefix scrolling"
    );
    h.press(KeyCode::Esc);
}

#[test]
fn colon_help_from_visual_returns_normal_because_the_command_line_exits_visual() {
    // #199 的「`:help` 與 `?` 同語義」以覆蓋本身為準；進入命令列時依
    // #170 的既有契約退出 Visual，因此 `:help` 的返回模式是 Normal。
    // 這個測試把兩個入口的差別釘成決策，而不是讓它漂移。
    let mut h = Harness::new(80, 24);
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('l'));
    assert_eq!(h.state.mode(), Mode::Visual);
    let cursor = h.state.cursor();
    assert!(!type_cmd(&mut h, "help"));
    assert_eq!(h.state.overlay().kind(), Some(OverlayKind::Help));
    assert_eq!(
        h.state.mode(),
        Mode::Normal,
        "the command line leaves Visual (#170)"
    );
    h.press(KeyCode::Esc);
    assert_ne!(h.state.overlay().kind(), Some(OverlayKind::Help));
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor(), cursor);
    assert_eq!(
        h.state.selection().anchor,
        None,
        "the command line ended the selection"
    );
}

#[test]
fn help_overlay_reopen_resets_offsets_and_pending_g() {
    // #199：開一覽時垂直／水平偏移與 `g` 待續歸零；關閉清掉 `g` 待續。
    let mut h = Harness::new(70, 24);
    h.press(KeyCode::Char('?'));
    h.render();
    for _ in 0..10 {
        h.press(KeyCode::Char('l'));
    }
    h.press(KeyCode::Char('j'));
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.overlay().h_offset(), 10);
    assert_eq!(h.state.overlay().scroll(), 2);
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Esc);
    // 關閉時 `g` 待續清掉：重開後第一個 `j` 只捲一列。
    h.press(KeyCode::Char('?'));
    assert_eq!(
        h.state.overlay().h_offset(),
        0,
        "reopen resets the horizontal offset"
    );
    assert_eq!(
        h.state.overlay().scroll(),
        0,
        "reopen resets the vertical offset"
    );
    h.render();
    h.press(KeyCode::Char('j'));
    assert_eq!(
        h.state.overlay().scroll(),
        1,
        "a stale g must not survive closing"
    );
    h.press(KeyCode::Esc);
    assert_ne!(h.state.overlay().kind(), Some(OverlayKind::Help));
}

#[test]
fn help_overlay_resize_reclamps_horizontal_offset() {
    // #199：每幀依框內寬重算上限；70→80 重夾取，80→70 可再展開。
    let mut h = Harness::new(70, 24);
    h.press(KeyCode::Char('?'));
    h.render();
    for _ in 0..20 {
        h.press(KeyCode::Char('l'));
    }
    assert_eq!(h.state.overlay().h_offset(), 18);
    h.resize(80, 24);
    h.render();
    assert_eq!(h.state.overlay().geometry().max_h_offset, 8);
    assert_eq!(
        h.state.overlay().h_offset(),
        8,
        "80 columns must reclamp to their own limit"
    );
    h.resize(70, 24);
    h.render();
    assert_eq!(h.state.overlay().geometry().max_h_offset, 18);
    h.press(KeyCode::Char('l'));
    assert_eq!(h.state.overlay().h_offset(), 9);
    assert!(!h.press(KeyCode::Esc));
    assert_ne!(h.state.overlay().kind(), Some(OverlayKind::Help));
}

#[test]
fn help_overlay_legend_folds_into_two_rows_below_sixty_eight_columns() {
    // #199：圖例 68 欄；內寬 68（70 欄終端）仍一列，更窄折成兩列，且
    // 內容可見列數同步少一列。
    let mut narrow = Harness::new(60, 24);
    narrow.press(KeyCode::Char('?'));
    narrow.render();
    let save_y = (0..24)
        .find(|&y| screen_row(&narrow, y).contains(crate::format::SAVE_TARGET_REASON))
        .expect("save rule legend must render");
    let badge_y = (0..24)
        .find(|&y| screen_row(&narrow, y).contains("空白＝開關無關"))
        .expect("badge legend must render");
    assert_eq!(
        badge_y,
        save_y + 1,
        "narrow windows fold the legend into two rows"
    );
    assert_eq!(
        help_content_rows(24, 60),
        19,
        "two legend rows take one more content row"
    );

    // 內寬 68（70 欄終端）剛好放得下一列圖例，67 欄才折。
    assert_eq!(help_content_rows(24, 70), 20);
    assert_eq!(help_content_rows(24, 69), 19);
}

#[test]
fn help_overlay_harness_shows_every_directory_entry() {
    // `Harness::help_overlay()` 的高度推導自 `help_total_lines()`；這條釘住
    // 「整份目錄都在畫面上」。推導錯了，其他一覽測試只會安靜地少看最後幾列
    // ——#200／#201 就是手改高度改到漏看。
    let mut h = Harness::help_overlay();
    h.press(KeyCode::Char('?'));
    h.render();
    let text = h.buffer_text();
    // 條目列縮排 2；群間空行同樣縮排但框內全空，不算條目。
    let rendered = text
        .lines()
        .filter(|line| line.starts_with("│  "))
        .filter(|line| {
            !line
                .trim_start_matches('│')
                .trim_end_matches('│')
                .trim()
                .is_empty()
        })
        .count();
    assert_eq!(
        rendered,
        crate::vim::help_entries().len(),
        "every entry must be on screen at the harness height"
    );
    assert!(
        compact(&text).contains(&compact("滾輪捲動")),
        "the footer must fit under the last row"
    );
}

#[test]
fn help_overlay_aligns_columns_and_badges_per_group() {
    // #199 follow-up：每群自成一張表——按鍵、動作、說明、徽章四欄對齊；
    // 寬終端下說明欄取該群最寬說明，`V` 徽章緊接在說明欄之後（不再貼齊
    // 畫面右緣），各群的欄寬互不相干。
    let mut h = Harness::help_overlay();
    h.press(KeyCode::Char('?'));
    h.render();
    assert_eq!(
        h.state.overlay().geometry().max_h_offset,
        0,
        "120 columns fit every description"
    );
    let entries = crate::vim::help_entries();
    let group_desc = |group: &str| {
        entries
            .iter()
            .filter(|entry| entry.group == group)
            .map(|entry| crate::text::display_width(entry.desc))
            .max()
            .expect("group has entries")
    };

    // Normal 導覽：hjkl 與 gg 的動作、說明起點相同，徽章同一欄。
    let hjkl_y = help_entry_row(&h, "hjkl", "移動");
    let gg_y = help_entry_row(&h, "gg", "到頂");
    let action_x = text_x(&h, hjkl_y, "移動").expect("hjkl action");
    assert_eq!(
        text_x(&h, gg_y, "到頂"),
        Some(action_x),
        "actions must align"
    );
    let desc_x = text_x(&h, hjkl_y, "左下上右一格").expect("hjkl description");
    assert_eq!(
        text_x(&h, gg_y, "首列保持欄"),
        Some(desc_x),
        "descriptions must align"
    );
    let badge_x = last_symbol_x(&h, hjkl_y, "V").expect("hjkl badge");
    assert_eq!(
        usize::from(badge_x),
        usize::from(desc_x) + group_desc("Normal 導覽") + 1,
        "the badge column must follow the group description column"
    );
    assert_eq!(last_symbol_x(&h, gg_y, "V"), Some(badge_x));
    let arrow_y = help_entry_row(&h, "方向鍵", "移動");
    assert_eq!(symbol_at(&h, badge_x, arrow_y), " ");

    // Visual 群自成一張表：動作欄比 Normal 寬，徽章跟著自己的說明欄。
    let v_y = help_entry_row(&h, "v", "進入/退出 Visual");
    let vis_action_x = text_x(&h, v_y, "進入/退出 Visual").expect("Visual action");
    assert_ne!(
        vis_action_x, action_x,
        "each group sizes its own action column"
    );
    let m_y = help_entry_row(&h, "M", "合併／取消合併");
    assert_eq!(
        text_x(&h, m_y, "合併／取消合併"),
        Some(vis_action_x),
        "Visual actions must align"
    );
    let vis_desc_x = text_x(&h, v_y, "錨點為當前格").expect("Visual description");
    assert_eq!(text_x(&h, m_y, "Visual 合併選取"), Some(vis_desc_x));
    let vis_badge_x = last_symbol_x(&h, v_y, "V").expect("Visual badge");
    assert_eq!(
        usize::from(vis_badge_x),
        usize::from(vis_desc_x) + group_desc("Visual 與剪貼結構") + 1,
        "Visual badges follow the Visual description column"
    );
    assert_eq!(last_symbol_x(&h, m_y, "V"), Some(vis_badge_x));
    assert_ne!(
        vis_badge_x, badge_x,
        "each group keeps its own badge column"
    );
}

#[test]
fn help_overlay_truncates_only_the_description_column_at_eighty_columns() {
    // #199 follow-up：80×24 下按鍵、動作與說明欄起點固定；Normal／Visual
    // 的最長說明各藏 4／8 欄，以 `…` 收尾；`h/l` 只捲說明欄，動作欄與
    // 徽章欄留在原欄。
    let mut h = Harness::new(80, 24);
    h.press(KeyCode::Char('?'));
    h.render();
    assert_eq!(h.state.overlay().geometry().max_h_offset, 8);
    let w_y = help_entry_row(&h, "w", "下個詞首");
    let action_x = text_x(&h, w_y, "下個詞首").expect("w action");
    let badge_x = last_symbol_x(&h, w_y, "V").expect("w badge");
    let row = screen_row(&h, w_y);
    assert!(
        row.contains('…'),
        "the w description must truncate at 80 columns: {row:?}"
    );
    assert!(!row.contains("N詞首"), "the w tail must be hidden: {row:?}");
    for _ in 0..4 {
        h.press(KeyCode::Char('l'));
    }
    h.render();
    assert_eq!(h.state.overlay().h_offset(), 4);
    let row = screen_row(&h, w_y);
    assert!(row.contains("N詞首"), "l must reveal the w tail: {row:?}");
    assert_eq!(
        text_x(&h, w_y, "下個詞首"),
        Some(action_x),
        "the action column must not move with l"
    );
    assert_eq!(
        last_symbol_x(&h, w_y, "V"),
        Some(badge_x),
        "the badge column must not move with l"
    );

    // Visual 的 g= 說明藏 8 欄：捲到它並補滿。
    h.press(KeyCode::Esc);
    h.press(KeyCode::Char('?'));
    h.render();
    for _ in 0..12 {
        h.press(KeyCode::Char('j'));
    }
    h.render();
    let g_y = help_entry_row(&h, "g=", "自動適寬");
    assert!(
        screen_row(&h, g_y).contains('…'),
        "the g= description must truncate at 80 columns"
    );
    for _ in 0..8 {
        h.press(KeyCode::Char('l'));
    }
    h.render();
    assert_eq!(h.state.overlay().h_offset(), 8);
    assert!(
        screen_row(&h, g_y).contains("不須 Vim"),
        "l must reveal the g= tail: {g_row:?}",
        g_row = screen_row(&h, g_y)
    );
    assert_eq!(badge_at(&h, g_y), 'V', "Visual badge stays visible");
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
        h.state.overlay().kind() != Some(OverlayKind::Help),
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
    assert_eq!(h.state.overlay().kind(), Some(OverlayKind::Help));
    h.press(KeyCode::F(1));
    h.render();
    assert!(
        h.state.overlay().kind() == Some(OverlayKind::Help),
        "F1 must not close the ? overlay"
    );
    let text = h.buffer_text();
    assert!(
        compact(&text).contains(&compact(crate::vim::HELP_TITLE)),
        "? overlay must stay on screen:\n{text}"
    );
    assert!(!compact(&text).contains(&compact("新手入口")));
    h.press(KeyCode::Char('?'));
    assert_ne!(h.state.overlay().kind(), Some(OverlayKind::Help));
}

#[test]
fn help_overlay_lists_f1_formula_cheat_sheet_entry() {
    // #85：#199 的一覽在全域群保留恰好一條 `F1` 公式速查條目。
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

    let mut h = Harness::help_overlay();
    h.press(KeyCode::Char('?'));
    assert_eq!(h.state.overlay().kind(), Some(OverlayKind::Help));
    h.render();
    let text = h.buffer_text();
    let c = compact(&text);
    assert!(
        c.contains(&compact("F1 公式速查")),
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
    assert_eq!(h.state.overlay().kind(), Some(OverlayKind::Help));
    h.render();
    let text = h.buffer_text();
    assert!(
        compact(&text).contains(&compact("Visual 貼滿選取，Normal 對齊游標")),
        "help overlay must describe the new paste target:\n{text}"
    );
}
