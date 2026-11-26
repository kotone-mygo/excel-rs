//! 換行顯示、列高與自動適寬。
//!
//! #131 從 `src/tests.rs` 依區域拆出；行為與介面不變。

use crossterm::event::{KeyCode, KeyModifiers};

use crate::prefix::PendingKey;

use crate::test_support::*;
use crate::ui::OverlayKind;
use crate::vim::Mode;

// ---- 換行顯示切換 ----

#[test]
fn wrap_toggle_flips_flag_in_normal_with_status_and_stable_cursor() {
    // #34：Normal 下 `W` 翻轉全域換行旗標，狀態列明示開/關，格游標不動。
    let mut h = Harness::new(80, 20);
    assert!(h.state.vim_enabled(), "vim must default on");
    assert!(!h.state.wrap_enabled(), "wrap must default off");
    h.press(KeyCode::Char('l'));
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.cursor(), (1, 1));

    h.press(KeyCode::Char('W'));
    assert!(h.state.wrap_enabled(), "W must flip wrap on");
    assert_eq!(h.state.cursor(), (1, 1));
    assert_eq!(h.state.mode(), Mode::Normal);
    let msg = h.state.status().unwrap_or_default().to_string();
    assert!(
        msg.contains("開啟"),
        "status must show wrap open, got: {msg}"
    );
    h.render();
    let text = h.buffer_text();
    assert!(
        compact(&text).contains(&compact(&msg)),
        "status line must show wrap open:\n{text}"
    );

    h.press(KeyCode::Char('W'));
    assert!(!h.state.wrap_enabled(), "second W must flip wrap off");
    assert_eq!(h.state.cursor(), (1, 1));
    let msg2 = h.state.status().unwrap_or_default().to_string();
    assert!(
        msg2.contains("關閉"),
        "status must show wrap close, got: {msg2}"
    );
}

#[test]
fn wrap_toggle_in_visual_keeps_selection_and_mode() {
    // #34：Visual 下 `W` 只切換旗標，不退出且選取範圍保留。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('l'));
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.mode(), Mode::Visual);
    let anchor = h.state.selection().anchor;
    assert_eq!(anchor, Some((0, 0)));
    assert_eq!(h.state.cursor(), (1, 1));

    h.press(KeyCode::Char('W'));
    assert!(h.state.wrap_enabled(), "Visual W must flip wrap on");
    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(h.state.selection().anchor, anchor);
    assert_eq!(h.state.cursor(), (1, 1));
    assert_eq!(h.state.selection_footprint().bounds(), (0, 0, 1, 1));
    let msg = h.state.status().unwrap_or_default().to_string();
    assert!(msg.contains("開啟"), "status must show wrap open: {msg}");
}

#[test]
fn wrap_toggle_with_numeric_prefix_toggles_once_and_discards() {
    // #34：`2W` 只切換一次並丟棄數字（後續 `j` 走單步）。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('2'));
    assert_eq!(h.state.pending_count(), Some(2));
    h.press(KeyCode::Char('W'));
    assert!(h.state.wrap_enabled(), "2W must toggle once");
    assert_eq!(h.state.pending_count(), None, "2W must discard count");
    h.press(KeyCode::Char('j'));
    assert_eq!(
        h.state.cursor(),
        (1, 0),
        "count must not leak into next motion"
    );
}

#[test]
fn wrap_toggle_ignored_when_vim_off_without_error() {
    // #34：Vim 關閉時 `W` 無反應無報錯；狀態列維持 `set_vim` 自己的訊息。
    let mut h = Harness::new(80, 20);
    h.state.set_vim(false);
    let status_before = h.state.status().map(str::to_string);
    h.press(KeyCode::Char('W'));
    assert!(!h.state.wrap_enabled(), "vim-off W must not flip wrap");
    assert_eq!(h.state.cursor(), (0, 0));
    assert_eq!(
        h.state.status(),
        status_before.as_deref(),
        "vim-off W must not change the status line"
    );
    assert!(!h.state.is_dirty());
    assert_eq!(h.state.undo_depth(), 0);
}

#[test]
fn wrap_toggle_never_touches_undo_or_dirty() {
    // #34：切換不入復原棧且不動未存檔旗標。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('W'));
    h.press(KeyCode::Char('W'));
    assert!(!h.state.wrap_enabled());
    assert!(h.state.undo_depth() == 0, "wrap must not push undo");
    assert!(h.state.redo_depth() == 0, "wrap must not touch redo");
    assert!(!h.state.is_dirty(), "wrap must not set dirty flag");
}

#[test]
fn help_overlay_lists_wrap_toggle_with_vim_badge() {
    // #34／#199：一覽含 `W` 條目，右緣 `V` 徽章表示需 Vim 開啟。
    let mut h = Harness::new(100, 80);
    h.press(KeyCode::Char('?'));
    assert_eq!(h.state.overlay().kind(), Some(OverlayKind::Help));
    h.render();
    let text = h.buffer_text();
    assert!(text.contains('W'), "help must list the W entry:\n{text}");
    assert!(
        compact(&text).contains("全域折行顯示開關"),
        "help W entry must describe wrap toggle:\n{text}"
    );
    let w_y = (0..80)
        .find(|&y| {
            let row = screen_row(&h, y);
            row.contains('W') && compact(&row).contains("全域折行顯示開關")
        })
        .unwrap_or_else(|| panic!("help must have a W wrap line:\n{text}"));
    // 徽章欄在 Visual 群的說明欄之後；同群每一列共用同一欄。
    let g_y = (0..80)
        .find(|&y| {
            let row = screen_row(&h, y);
            row.contains("g=") && compact(&row).contains("自動適寬")
        })
        .expect("Visual group lists g=");
    let badge_x = last_symbol_x(&h, g_y, "V").expect("g= must carry the V badge");
    assert_eq!(
        last_symbol_x(&h, w_y, "V"),
        Some(badge_x),
        "the W row must share the group's aligned badge column"
    );
}
// ---- 換行顯示與列高 ----

#[test]
fn wrap_on_long_text_wraps_in_col_and_right_empty_blank() {
    // 開啟時超寬文字按欄寬折行，右方空欄保持空白（不再向右借欄）。
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 0, "hello world long text");
    h.render();
    let off = h.buffer_text();
    let off_line = off
        .lines()
        .find(|l| l.contains("hello world"))
        .expect("off must show head");
    assert!(
        off_line.contains("long text"),
        "off must spill tail to right-empty on same line:\n{off}"
    );

    h.press(KeyCode::Char('W'));
    assert!(h.state.wrap_enabled());
    h.render();
    let on = h.buffer_text();
    assert!(on.contains("hello world"), "wrap on must show head:\n{on}");
    assert!(on.contains("long text"), "wrap on must show tail:\n{on}");
    let lines: Vec<&str> = on.lines().collect();
    let head_idx = lines
        .iter()
        .position(|l| l.contains("hello world"))
        .expect("wrap head line");
    let tail_idx = lines
        .iter()
        .position(|l| l.contains("long text"))
        .expect("wrap tail line");
    assert_ne!(
        head_idx, tail_idx,
        "wrap head and tail must be different lines:\n{on}"
    );
    assert!(
        !lines[head_idx].contains("long text"),
        "wrap on must keep right-empty blank on head line:\n{on}"
    );
}

#[test]
fn wrap_on_with_blocker_left_still_fully_wraps() {
    // 右鄰有值時左鄰仍完整折行顯示（阻擋格不再截斷左鄰）。
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 0, "hello world long text");
    put_text(&mut h, 0, 1, "X");
    h.render();
    let off = h.buffer_text();
    assert!(off.contains("hello world"), "off must show head:\n{off}");
    assert!(off.contains('X'), "off must show blocker:\n{off}");
    assert!(
        !off.contains("long text"),
        "off with blocker must truncate tail:\n{off}"
    );

    h.press(KeyCode::Char('W'));
    h.render();
    let on = h.buffer_text();
    assert!(on.contains("hello world"), "wrap must show head:\n{on}");
    assert!(
        on.contains("long text"),
        "wrap with blocker must still show full tail:\n{on}"
    );
    assert!(on.contains('X'), "wrap must keep blocker value:\n{on}");
    let lines: Vec<&str> = on.lines().collect();
    let head_idx = lines
        .iter()
        .position(|l| l.contains("hello world"))
        .expect("head");
    let tail_idx = lines
        .iter()
        .position(|l| l.contains("long text"))
        .expect("tail");
    assert_ne!(
        head_idx, tail_idx,
        "wrap tail must be on next visual line:\n{on}"
    );
}

#[test]
fn wrap_cjk_long_text_wraps_whole_char() {
    // 中文不斷裂：欄寬 12 內按顯示寬折行，寬字不切半。
    // 記憶體終端寬字佔兩格（後續格為空白），斷言前先去空白。
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 0, "中文測試長文本內容");
    h.press(KeyCode::Char('W'));
    h.render();
    let text = h.buffer_text();
    let lines: Vec<&str> = text.lines().collect();
    let head_idx = lines
        .iter()
        .position(|l| compact(l).contains("中文測試長文"))
        .unwrap_or_else(|| panic!("wrap must show CJK head line:\n{text}"));
    let tail_idx = lines
        .iter()
        .position(|l| compact(l).contains("本內容"))
        .unwrap_or_else(|| panic!("wrap must show CJK tail line:\n{text}"));
    assert_ne!(
        head_idx, tail_idx,
        "CJK head and tail must be different lines:\n{text}"
    );
    assert!(
        !compact(lines[head_idx]).contains("本內容"),
        "CJK head line must not leak tail:\n{text}"
    );
}

#[test]
fn wrap_all_types_wrap_with_same_rule() {
    // 全型別同一折行規則：文字/數字/日期/布林/公式結果/錯誤值皆欄內折行。
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 0, "hello world long text");
    put_cell(&mut h, 1, 1, "987654321098765");
    put_cell(&mut h, 2, 2, "2024-01-02");
    put_cell(&mut h, 3, 3, "FALSE");
    put_cell(&mut h, 4, 4, "=\"ABCDE12345\"&\"FGHIJ67890\"");
    put_cell(&mut h, 5, 5, "=1/0");
    h.stage_col_width(2, 5);
    h.stage_col_width(3, 4);
    h.stage_col_width(5, 4);
    h.recalc_for_test();
    assert_eq!(h.state.cell_text(4, 4), "ABCDE12345FGHIJ67890");
    assert_eq!(h.state.cell_text(5, 5), "#DIV/0!");

    h.press(KeyCode::Char('W'));
    h.render();
    let text = h.buffer_text();
    let lines: Vec<&str> = text.lines().collect();
    // 每型別頭尾落在不同視覺列（折行而非溢出/截斷）。
    for (head, tail) in [
        ("hello world ", "long text"),
        ("987654321098", "765"),
        ("2024-", "01-02"),
        ("ABCDE12345FG", "HIJ67890"),
        ("#DIV", "/0!"),
    ] {
        let hi = lines
            .iter()
            .position(|l| l.contains(head))
            .unwrap_or_else(|| panic!("wrap must show {head}:\n{text}"));
        // 尾片取最後一次出現（數字頭 `987654321098` 內含尾片 `765`）。
        let ti = lines
            .iter()
            .rposition(|l| l.contains(tail))
            .unwrap_or_else(|| panic!("wrap must show {tail}:\n{text}"));
        assert_ne!(hi, ti, "wrap {head}/{tail} must split lines:\n{text}");
    }
    // 布林 FALSE 佔兩列（FALS/E），以列標間距斷言高度。
    let b0 = lines
        .iter()
        .position(|l| l.contains("│4 "))
        .unwrap_or_else(|| panic!("must show row4 marker:\n{text}"));
    let b1 = lines
        .iter()
        .position(|l| l.contains("│5 "))
        .unwrap_or_else(|| panic!("must show row5 marker:\n{text}"));
    assert!(lines[b0].contains("FALS"), "bool head must wrap:\n{text}");
    assert_eq!(b1, b0 + 2, "bool FALSE must occupy 2 lines:\n{text}");
    assert!(
        lines[b0 + 1].contains('E'),
        "bool tail must render on next line:\n{text}"
    );
}

#[test]
fn wrap_editing_cell_wraps_at_the_cell_width_and_confirm_returns_to_wrap() {
    // W 開：編輯顯示依格寬折行、列高撐到折行數（ADR-0058 §2、§5），不再是
    // 單行水平捲動窗；確認後回到同一份折行顯示。
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 0, "hello world long text");
    h.press(KeyCode::Char('W'));
    h.render();
    let text = h.buffer_text();
    let lines: Vec<&str> = text.lines().collect();
    let w0 = lines
        .iter()
        .position(|l| l.contains("│1 "))
        .unwrap_or_else(|| panic!("must show row1:\n{text}"));
    let w1 = lines
        .iter()
        .position(|l| l.contains("│2 "))
        .unwrap_or_else(|| panic!("must show row2:\n{text}"));
    assert_eq!(w1, w0 + 2, "wrapped row must occupy 2 lines:\n{text}");

    // 文尾進入編輯並加字：格寬 12 折行，游標所在條可見。
    h.press(KeyCode::Char('a'));
    assert_eq!(h.state.mode(), crate::vim::Mode::Insert);
    type_str(&mut h, "0123456789");
    h.render();
    let editing = h.buffer_text();
    let elines: Vec<&str> = editing.lines().collect();
    let e0 = elines
        .iter()
        .position(|l| l.contains("│1 "))
        .unwrap_or_else(|| panic!("editing must show row1:\n{editing}"));
    let e1 = elines
        .iter()
        .position(|l| l.contains("│2 "))
        .unwrap_or_else(|| panic!("editing must show row2:\n{editing}"));
    assert_eq!(
        e0 + 3,
        e1,
        "editing row must grow to the wrapped height:\n{editing}"
    );
    assert!(
        editing.contains("hello world"),
        "the buffer head stays visible (no horizontal window):\n{editing}"
    );
    assert!(
        editing.contains("3456789"),
        "the buffer tail stays visible:\n{editing}"
    );

    // 確認後回到折行顯示（31 字佔 3 列）。
    h.press(KeyCode::Esc);
    assert_eq!(h.state.mode(), crate::vim::Mode::Normal);
    assert_eq!(h.state.cell_text(0, 0), "hello world long text0123456789");
    h.render();
    let done = h.buffer_text();
    let dlines: Vec<&str> = done.lines().collect();
    let d0 = dlines
        .iter()
        .position(|l| l.contains("│1 "))
        .unwrap_or_else(|| panic!("confirmed must show row1:\n{done}"));
    let d1 = dlines
        .iter()
        .position(|l| l.contains("│2 "))
        .unwrap_or_else(|| panic!("confirmed must show row2:\n{done}"));
    assert_eq!(d1, d0 + 3, "confirmed long text must wrap 3 lines:\n{done}");
    assert!(done.contains("3456789"), "must show wrap tail:\n{done}");
}
#[test]
fn wrap_short_window_cap_shrinks_with_vis_lines() {
    // 上限跟著可見行數縮小：同內容高視窗看全，矮視窗截斷。
    let content = "ABCDEFGHIJ1234567890abcdefghij";
    let mut tall = Harness::new(80, 20);
    put_text(&mut tall, 0, 0, content);
    tall.press(KeyCode::Char('W'));
    tall.render();
    let tall_text = tall.buffer_text();
    assert!(
        tall_text.contains("efghij"),
        "tall window must show full 3 lines:\n{tall_text}"
    );

    let mut short = Harness::new(80, 8);
    put_text(&mut short, 0, 0, content);
    short.press(KeyCode::Char('W'));
    short.render();
    let short_text = short.buffer_text();
    assert!(
        short_text.contains("ABCDEFGHIJ12"),
        "short window must show line1:\n{short_text}"
    );
    assert!(
        short_text.contains("34567890abcd"),
        "short window must show line2:\n{short_text}"
    );
    assert!(
        !short_text.contains("efghij"),
        "short window cap must truncate line3:\n{short_text}"
    );
}

#[test]
fn wrap_manual_row_height_overridden_but_stored_with_dual_status() {
    // 手動列高存量保留而顯示被覆蓋，狀態列揭露兩值；關閉後恢復存量。
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 0, "hello world long text");
    h.render();
    h.press(KeyCode::Char('W'));
    assert!(h.state.wrap_enabled());

    h.press(KeyCode::Char('+'));
    h.press(KeyCode::Char('+'));
    assert_eq!(h.state.row_height(0), 3);
    let msg = h.state.status().unwrap_or_default().to_string();
    assert!(
        msg.contains("列高 3"),
        "status must show stored height, got: {msg}"
    );
    assert!(
        msg.contains("顯示 2"),
        "status must show wrap display height, got: {msg}"
    );

    // 顯示層覆蓋為折行高度（2），而非存量（3）。
    h.render();
    let text = h.buffer_text();
    let lines: Vec<&str> = text.lines().collect();
    let r0 = lines
        .iter()
        .position(|l| l.contains("│1 "))
        .unwrap_or_else(|| panic!("must show row1:\n{text}"));
    let r1 = lines
        .iter()
        .position(|l| l.contains("│2 "))
        .unwrap_or_else(|| panic!("must show row2:\n{text}"));
    assert_eq!(r1, r0 + 2, "wrap on must override stored height:\n{text}");

    // 較矮路徑亦揭露兩值。
    h.press(KeyCode::Char('-'));
    assert_eq!(h.state.row_height(0), 2);
    let msg2 = h.state.status().unwrap_or_default().to_string();
    assert!(
        msg2.contains("列高 2") && msg2.contains("顯示 2"),
        "shorter must show both values, got: {msg2}"
    );
    h.press(KeyCode::Char('+'));
    assert_eq!(h.state.row_height(0), 3);

    // 關閉後恢復存量高度。
    h.press(KeyCode::Char('W'));
    assert!(!h.state.wrap_enabled());
    h.render();
    let off = h.buffer_text();
    let olines: Vec<&str> = off.lines().collect();
    let o0 = olines
        .iter()
        .position(|l| l.contains("│1 "))
        .unwrap_or_else(|| panic!("off must show row1:\n{off}"));
    let o1 = olines
        .iter()
        .position(|l| l.contains("│2 "))
        .unwrap_or_else(|| panic!("off must show row2:\n{off}"));
    assert_eq!(o1, o0 + 3, "wrap off must restore stored height:\n{off}");

    // 關閉後調整列高回到單值文案。
    h.press(KeyCode::Char('+'));
    let msg3 = h.state.status().unwrap_or_default().to_string();
    assert_eq!(
        msg3, "列高 4",
        "wrap off must keep single value, got: {msg3}"
    );
}

#[test]
fn wrap_row_height_status_dual_before_first_render() {
    // 尚未渲染時開啟換行後調列高，仍須以預設視窗預算揭露雙值。
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 0, "hello world long text");
    h.press(KeyCode::Char('W'));
    assert!(h.state.wrap_enabled());
    h.press(KeyCode::Char('+'));
    let msg = h.state.status().unwrap_or_default().to_string();
    assert!(
        msg.contains("列高 2"),
        "pre-render must show stored height, got: {msg}"
    );
    assert!(
        msg.contains("顯示 2"),
        "pre-render wrap on must show display height, got: {msg}"
    );
}

#[test]
fn wrap_cursor_row_fully_visible_for_tall_row() {
    // 游標列保證整列可見（ADR-0005）：高列不再被底部裁剪，置頂是必然結果（#37）。
    let mut h = Harness::new(80, 8);
    put_text(&mut h, 3, 0, "hello world long text");
    h.press(KeyCode::Char('W'));
    h.render();

    // 游標登上高列：整列（兩折行）可見，自動置頂。
    h.press(KeyCode::Char('j'));
    h.press(KeyCode::Char('j'));
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.cursor(), (3, 0));
    h.render();
    let on_tall = h.buffer_text();
    assert!(
        on_tall.contains("hello world") && on_tall.contains("long text"),
        "cursor row must be fully visible (pinned, not clipped):\n{on_tall}"
    );
    assert_eq!(h.state.viewport().top, 3);

    // 下移一列：游標列讓位，高列整列退出畫面。
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.cursor(), (4, 0));
    h.render();
    let below = h.buffer_text();
    assert_eq!(h.state.viewport().top, 4);
    assert!(
        !below.contains("hello world"),
        "tall row above must yield to the cursor row:\n{below}"
    );

    // 上移回來：高列回到置頂且看全。
    h.press(KeyCode::Char('k'));
    assert_eq!(h.state.cursor(), (3, 0));
    h.render();
    let back = h.buffer_text();
    assert!(
        back.contains("hello world") && back.contains("long text"),
        "cursor on tall row must stay full:\n{back}"
    );
}

#[test]
fn wrap_cursor_row_stays_visible_when_row_fills_viewport() {
    // #37 回報情境：80×8 終端（可用行數 2）下 A1 折行被截斷後吃滿畫面，
    // 按 `j` 到 A2 時畫面必須跟著走（舊行為：狀態列 a1 → a2，畫面不動）。
    let mut h = Harness::new(80, 8);
    put_text(&mut h, 0, 0, "hello world long text extra words");
    put_text(&mut h, 1, 0, "MARKA2");
    h.press(KeyCode::Char('W'));
    h.render();
    h.press(KeyCode::Char('j'));
    h.render();
    assert_eq!(h.state.cursor(), (1, 0));
    let text = h.buffer_text();
    assert!(
        text.contains("MARKA2"),
        "cursor row A2 must be visible with wrap on:\n{text}"
    );
    assert_eq!(h.state.viewport().top, 1);
}

#[test]
fn manual_row_height_cursor_row_stays_visible() {
    // 同一根因（#14 手動列高，換行關閉）：高列同樣不得擠掉游標列（#37）。
    let mut h = Harness::new(80, 8);
    put_text(&mut h, 0, 0, "TOP0");
    put_text(&mut h, 1, 0, "MARKA2");
    h.press(KeyCode::Char('+'));
    h.render();
    assert_eq!(h.state.row_height(0), 2);
    h.press(KeyCode::Char('j'));
    h.render();
    let text = h.buffer_text();
    assert!(
        text.contains("MARKA2"),
        "cursor row A2 must be visible with manual row height:\n{text}"
    );
    assert_eq!(h.state.viewport().top, 1);
}

#[test]
fn tall_row_keeps_cursor_visible_through_motions() {
    // 動線與檢視操作共用同一個高度感知原點（#37）。
    let mut h = Harness::new(80, 10);
    put_text(&mut h, 0, 0, "hello world long text extra words");
    put_text(&mut h, 1, 0, "MARKA2");
    put_text(&mut h, 8, 0, "MARKA9");
    h.press(KeyCode::Char('W'));
    h.render();

    // 絕對跳躍（1-based）到第 9 列：游標列可見（高列遠在上方）。
    h.press(KeyCode::Char('9'));
    h.press(KeyCode::Char('G'));
    h.render();
    assert_eq!(h.state.cursor().0, 8);
    assert!(
        h.buffer_text().contains("MARKA9"),
        "absolute jump must keep cursor row visible:\n{}",
        h.buffer_text()
    );

    // `G` 到最後使用列（第 9 列）：游標列可見。
    h.press(KeyCode::Char('G'));
    h.render();
    assert_eq!(h.state.cursor().0, 8);
    assert!(
        h.buffer_text().contains("MARKA9"),
        "G must keep cursor row visible:\n{}",
        h.buffer_text()
    );

    // `gg` 回頂：游標列即高列，整列可見。
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('g'));
    h.render();
    assert_eq!(h.state.cursor().0, 0);

    // `Ctrl-D`/`Ctrl-U` 半頁：步長維持邏輯列，游標列仍可見。
    h.press_with_mods(KeyCode::Char('d'), KeyModifiers::CONTROL);
    h.press_with_mods(KeyCode::Char('d'), KeyModifiers::CONTROL);
    h.render();
    h.press_with_mods(KeyCode::Char('u'), KeyModifiers::CONTROL);
    h.render();

    // 矮視窗縮放：可用行數縮小，游標列仍可見。
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('j'));
    h.render();
    h.resize(80, 8);
    h.render();
    assert!(
        h.buffer_text().contains("MARKA2"),
        "resize must keep cursor row visible:\n{}",
        h.buffer_text()
    );

    // `W` 開關（純檢視）：關閉與再開啟都不擠掉游標列。
    h.press(KeyCode::Char('W'));
    h.render();
    h.press(KeyCode::Char('W'));
    h.render();
    assert!(
        h.buffer_text().contains("MARKA2"),
        "wrap toggle must keep cursor row visible:\n{}",
        h.buffer_text()
    );
}

#[test]
fn oversized_manual_row_height_pins_cursor_row_to_top() {
    // 存量列高 > 可用行數：整列可見不可達，退為置頂裁剪（best effort，#37）。
    let mut h = Harness::new(80, 8);
    for _ in 0..7 {
        h.press(KeyCode::Char('+'));
    }
    h.render();
    assert_eq!(h.state.row_height(0), 8);
    assert_eq!(h.state.viewport().top, 0);

    // 下移一列：游標列（一般列）完整可見，高列讓位。
    put_text(&mut h, 1, 0, "MARKA2");
    h.press(KeyCode::Char('j'));
    h.render();
    assert_eq!(h.state.viewport().top, 1);
    assert!(
        h.buffer_text().contains("MARKA2"),
        "cursor row must be visible below oversized row:\n{}",
        h.buffer_text()
    );

    // 1 行視窗（終端高 4）退化：不 panic，游標列仍可見。
    h.resize(80, 4);
    h.render();
    assert_eq!(h.state.viewport().lines, 1);
}

#[test]
fn wrap_height_capped_by_vis_lines_truncates_without_ellipsis() {
    // 顯示高度 = min(needed, vis_lines)；超長硬截斷無省略號。
    let mut h = Harness::new(60, 8);
    put_text(&mut h, 0, 0, "ABCDEFGHIJ1234567890abcdefghij");
    h.press(KeyCode::Char('W'));
    h.render();
    let text = h.buffer_text();
    assert!(text.contains("ABCDEFGHIJ12"), "must show line1:\n{text}");
    assert!(text.contains("34567890abcd"), "must show line2:\n{text}");
    assert!(
        !text.contains("efghij"),
        "must truncate line3 beyond vis_lines:\n{text}"
    );
    assert!(
        !text.contains('…'),
        "overlong must hard truncate without ellipsis:\n{text}"
    );
}

#[test]
fn wrap_short_exact_and_empty_stay_single_line() {
    // 短文、剛好整欄、空顯示皆只佔一行。
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 0, "hi");
    put_text(&mut h, 1, 0, "123456789012");
    put_text(&mut h, 3, 0, "after");
    h.press(KeyCode::Char('W'));
    h.render();
    let text = h.buffer_text();
    assert!(text.contains("hi"), "must show short:\n{text}");
    assert!(
        text.contains("123456789012"),
        "must show exact-fit:\n{text}"
    );
    assert!(
        text.contains("after"),
        "must show marker after empty:\n{text}"
    );
    let lines: Vec<&str> = text.lines().collect();
    let idx1 = lines.iter().position(|l| l.contains("│1 ")).expect("row1");
    let idx2 = lines.iter().position(|l| l.contains("│2 ")).expect("row2");
    let idx3 = lines.iter().position(|l| l.contains("│3 ")).expect("row3");
    let idx4 = lines.iter().position(|l| l.contains("│4 ")).expect("row4");
    assert_eq!(idx2, idx1 + 1, "short must stay 1 line:\n{text}");
    assert_eq!(idx3, idx2 + 1, "exact-fit must stay 1 line:\n{text}");
    assert_eq!(idx4, idx3 + 1, "empty must stay 1 line:\n{text}");
}

#[test]
fn wrap_off_returns_to_spillover() {
    // 關閉時完整回到溢出顯示。
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 0, "hello world long text");
    h.press(KeyCode::Char('W'));
    h.render();
    let on = h.buffer_text();
    let head_line = on
        .lines()
        .find(|l| l.contains("hello world"))
        .expect("wrap head");
    assert!(
        !head_line.contains("long text"),
        "wrap on must separate tail:\n{on}"
    );

    h.press(KeyCode::Char('W'));
    assert!(!h.state.wrap_enabled());
    h.render();
    let off = h.buffer_text();
    let line = off
        .lines()
        .find(|l| l.contains("hello world"))
        .expect("off head");
    assert!(
        line.contains("long text"),
        "close must return to spillover:\n{off}"
    );
}

// ---- 自動適寬（g=） ----

#[test]
fn autofit_normal_g_equals_fits_cursor_column_and_reports_width() {
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 0, "hello");
    put_text(&mut h, 500, 0, "abcdefghij");
    h.place_cursor(0, 0);
    let saved = save_baseline(&mut h);
    press_autofit(&mut h);
    assert_eq!(h.state.col_width(0), 10);
    assert_eq!(h.state.status(), Some("自動適寬 A → 10"));
    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(
        h.state
            .last_undo_label()
            .expect("setup pushes exactly one undo entry"),
        "自動適寬 A → 10"
    );
    assert_eq!(h.state.cursor(), (0, 0));
    assert!(!h.state.is_dirty());
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_ne!(h.state.pending_key(), Some(PendingKey::G));
    assert_eq!(h.state.pending_count(), None);
    h.render();
    assert!(
        compact(&status_text(&h)).contains("自動適寬A→10"),
        "status bar must report result:\n{}",
        status_text(&h)
    );
    let _ = std::fs::remove_file(&saved);
}

#[test]
fn autofit_measures_formula_results_and_value_display_strings() {
    use crate::model::{Cell, CellError, CellStyle, Value};

    let mut h = Harness::new(100, 20);
    h.stage_cell(
        0,
        0,
        Cell {
            formula: Some("=1".into()),
            value: Value::Number(123456.0),
            style: CellStyle {
                fill: None,
                font_colour: None,
                alignment: None,
            },
        },
    );
    put_cell(&mut h, 0, 1, "2024-01-02");
    put_cell(&mut h, 0, 2, "12345");
    put_cell(&mut h, 0, 3, "TRUE");
    h.stage_cell(
        0,
        4,
        Cell {
            formula: None,
            value: Value::Error(CellError::Div0),
            style: CellStyle {
                fill: None,
                font_colour: None,
                alignment: None,
            },
        },
    );

    // 公式原文 `=1` 寬 2，但顯示結果 `123456` 寬 6 才是量測依據。
    for (col, width, name) in [
        (0, 6, "A"),
        (1, 10, "B"),
        (2, 5, "C"),
        (3, 4, "D"),
        (4, 7, "E"),
    ] {
        h.place_cursor(h.state.cursor().0, col);
        press_autofit(&mut h);
        assert_eq!(
            h.state.col_width(col),
            width,
            "{name} width must use display text"
        );
        assert_eq!(
            h.state.status(),
            Some(format!("自動適寬 {name} → {width}").as_str())
        );
    }
}

#[test]
fn autofit_uses_cjk_width_and_counts_spaces() {
    let mut h = Harness::new(100, 20);
    put_text(&mut h, 0, 0, "日本語");
    put_text(&mut h, 0, 1, "   ");
    put_text(&mut h, 0, 2, "  abc  ");

    for (col, width, name) in [(0, 6, "A"), (1, 4, "B"), (2, 7, "C")] {
        h.place_cursor(h.state.cursor().0, col);
        press_autofit(&mut h);
        assert_eq!(
            h.state.col_width(col),
            width,
            "{name} width must use display width"
        );
        assert_eq!(
            h.state.status(),
            Some(format!("自動適寬 {name} → {width}").as_str())
        );
    }
}

#[test]
fn autofit_empty_and_long_columns_are_exact_and_idempotent() {
    let mut h = Harness::new(100, 20);
    put_text(&mut h, 0, 0, &"x".repeat(300));
    h.stage_col_width(1, 20);
    put_text(&mut h, 0, 2, "");

    // 超長不封頂，只受欄寬型別上限約束。
    h.place_cursor(h.state.cursor().0, 0);
    press_autofit(&mut h);
    assert_eq!(h.state.col_width(0), 300);
    assert_eq!(h.state.status(), Some("自動適寬 A → 300"));
    // 已適寬再按：狀態明示未變且不入 undo。
    press_autofit(&mut h);
    assert_eq!(h.state.col_width(0), 300);
    assert_eq!(h.state.status(), Some("欄寬未變"));
    assert_eq!(h.state.undo_depth(), 1, "no-op must not push undo");

    // 完全沒有顯示文字的欄回預設 12（含空顯示文字格）。
    h.place_cursor(h.state.cursor().0, 1);
    press_autofit(&mut h);
    assert_eq!(h.state.col_width(1), 12);
    assert_eq!(h.state.status(), Some("自動適寬 B → 12"));
    h.place_cursor(h.state.cursor().0, 2);
    press_autofit(&mut h);
    assert_eq!(h.state.col_width(2), 12);
    assert_eq!(h.state.status(), Some("欄寬未變"));
    assert_eq!(h.state.undo_depth(), 2);
}

#[test]
fn autofit_sparse_worksheet_is_noop_then_resets_preset_width() {
    // 稀疏表：遠端有格，游標欄完全沒有顯示文字，仍不得 panic。
    let mut h = Harness::new(100, 20);
    put_text(&mut h, 40, 5, "x");
    h.place_cursor(h.state.cursor().0, 0);
    press_autofit(&mut h);
    assert_eq!(h.state.col_width(0), 12);
    assert_eq!(h.state.status(), Some("欄寬未變"));
    assert_eq!(h.state.undo_depth(), 0, "no-op must not push undo");

    // 已有非預設寬時，空欄 g= 應重設回 12 並留下一筆 undo。
    h.stage_col_width(0, 20);
    press_autofit(&mut h);
    assert_eq!(h.state.col_width(0), 12);
    assert_eq!(h.state.status(), Some("自動適寬 A → 12"));
    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(
        h.state
            .last_undo_label()
            .expect("setup pushes exactly one undo entry"),
        "自動適寬 A → 12"
    );
}

#[test]
fn autofit_undo_restores_width_without_moving_cursor_or_flags() {
    let mut h = Harness::new(100, 20);
    put_text(&mut h, 0, 0, "abcdef");
    h.place_cursor(5, 0);
    h.state.toggle_wrap();
    let saved = save_baseline(&mut h);
    press_autofit(&mut h);
    assert_eq!(h.state.col_width(0), 6);
    assert_eq!(h.state.cursor(), (5, 0));
    assert!(h.state.wrap_enabled(), "auto-fit must not change wrap");
    assert!(!h.state.is_dirty(), "auto-fit must not set dirty");
    assert_eq!(h.state.undo_depth(), 1);

    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.col_width(0), 12);
    assert_eq!(h.state.cursor(), (5, 0));
    assert!(h.state.wrap_enabled());
    assert!(!h.state.is_dirty());
    let _ = std::fs::remove_file(&saved);

    // 已存檔旗標為真時維持為真（不因適寬被清除）。
    let mut dirty = Harness::new(100, 20);
    put_text(&mut dirty, 0, 0, "abcdef");
    // 以真實編輯弄髒，不用手寫旗標。
    dirty.press(KeyCode::Char('i'));
    type_str(&mut dirty, "x");
    dirty.press(KeyCode::Esc);
    assert!(dirty.state.is_dirty(), "setup edit must dirty");
    press_autofit(&mut dirty);
    assert!(dirty.state.is_dirty(), "auto-fit must keep unsaved state");
}

#[test]
fn autofit_discards_numeric_prefix_and_ignores_modified_second_key() {
    let mut h = Harness::new(100, 20);
    put_text(&mut h, 0, 0, "abcdefghij");
    press_digits(&mut h, "3");
    assert_eq!(h.state.pending_count(), Some(3));
    press_autofit(&mut h);
    assert_eq!(h.state.col_width(0), 10);
    assert_eq!(h.state.pending_count(), None);
    assert_ne!(h.state.pending_key(), Some(PendingKey::G));
    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(h.state.status(), Some("自動適寬 A → 10"));

    // Ctrl/Alt 修飾的第二鍵不觸發，且裸 `=` 也不綁定。
    let mut modified = Harness::new(100, 20);
    put_text(&mut modified, 0, 0, "abcdefghij");
    modified.press(KeyCode::Char('g'));
    modified.press_with_mods(KeyCode::Char('='), KeyModifiers::CONTROL);
    modified.press(KeyCode::Char('g'));
    modified.press_with_mods(KeyCode::Char('='), KeyModifiers::ALT);
    modified.press(KeyCode::Char('='));
    assert_eq!(modified.state.col_width(0), 12);
    assert_ne!(modified.state.pending_key(), Some(PendingKey::G));
    assert_eq!(modified.state.undo_depth(), 0);
    assert_eq!(modified.state.status(), None);
}

#[test]
fn autofit_is_ignored_in_input_modes_and_when_vim_off() {
    let mut insert = Harness::new(100, 20);
    insert.press(KeyCode::Char('i'));
    insert.press(KeyCode::Char('='));
    assert_eq!(insert.state.mode(), Mode::Insert);
    assert_eq!(editing(&insert.state).text(), "=");
    assert_eq!(insert.state.col_width(0), 12);
    assert_eq!(insert.state.undo_depth(), 0);

    let mut cmd = Harness::new(100, 20);
    cmd.press(KeyCode::Char(':'));
    cmd.press(KeyCode::Char('='));
    assert_eq!(cmd.state.mode(), Mode::CommandLine);
    assert_eq!(cmd.state.cmdline_text(), "=");
    assert_eq!(cmd.state.col_width(0), 12);
    assert_eq!(cmd.state.undo_depth(), 0);

    let mut search = Harness::new(100, 20);
    search.press(KeyCode::Char('/'));
    search.press(KeyCode::Char('='));
    assert_eq!(search.state.mode(), Mode::Search);
    assert_eq!(search.state.cmdline_text(), "=");
    assert_eq!(search.state.col_width(0), 12);
    assert_eq!(search.state.undo_depth(), 0);

    let mut off = Harness::new(100, 20);
    put_text(&mut off, 0, 0, "abcdefghij");
    off.state.set_vim(false);
    let status_before = off.state.status().map(str::to_string);
    press_autofit(&mut off);
    assert_eq!(off.state.col_width(0), 12);
    assert_ne!(off.state.pending_key(), Some(PendingKey::G));
    assert_eq!(off.state.undo_depth(), 0);
    assert_eq!(
        off.state.status(),
        status_before.as_deref(),
        "ignored autofit must not change the status line"
    );
}

#[test]
fn autofit_normal_changes_only_active_sheet() {
    let mut h = Harness::new(100, 20);
    h.state.add_sheet("Data");
    h.stage_col_width_in(1, 0, 20);
    put_text(&mut h, 0, 0, "abcdefghij");
    h.state.switch_to_sheet(0);
    put_text(&mut h, 0, 0, "ab");
    put_text(&mut h, 0, 1, "abcdef");
    h.place_cursor(0, 0);
    let undo_before = h.state.undo_depth();

    press_autofit(&mut h);

    assert_eq!(h.state.active_sheet(), 0);
    assert_eq!(h.state.col_width(0), 4);
    assert_eq!(
        h.state.col_width(1),
        12,
        "normal g= must not fit neighboring columns"
    );
    assert_eq!(
        h.state.col_width_in(1, 0),
        Some(20),
        "inactive sheet must keep its width"
    );
    assert_eq!(h.state.status(), Some("自動適寬 A → 4"));
    assert_eq!(
        h.state.undo_depth(),
        undo_before + 1,
        "g= must add exactly one undo entry"
    );
}

#[test]
fn autofit_visual_fits_every_selected_column_in_one_undo() {
    let mut h = Harness::new(100, 20);
    put_text(&mut h, 0, 1, "b");
    put_text(&mut h, 0, 2, "cc");
    put_text(&mut h, 0, 3, "ddddddd");
    h.place_cursor(0, 1);
    let saved = save_baseline(&mut h);
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('l'));
    h.press(KeyCode::Char('l'));
    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(h.state.selection_footprint().bounds(), (0, 1, 0, 3));

    press_autofit(&mut h);

    // B、C、D 皆依各自整欄顯示文字適寬（短字取 MIN_COL_WIDTH）。
    assert_eq!(h.state.col_width(1), 4);
    assert_eq!(h.state.col_width(2), 4);
    assert_eq!(h.state.col_width(3), 7);
    assert_eq!(h.state.status(), Some("自動適寬 3 欄"));
    assert_eq!(h.state.undo_depth(), 1, "multi-column fit is one undo");
    assert_eq!(
        h.state
            .last_undo_label()
            .expect("setup pushes exactly one undo entry"),
        "自動適寬 3 欄"
    );
    assert_eq!(h.state.cursor(), (0, 3));
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.selection().anchor, None);
    assert_ne!(h.state.pending_key(), Some(PendingKey::G));
    assert!(!h.state.is_dirty());

    h.render();
    assert!(
        compact(&status_text(&h)).contains("自動適寬3欄"),
        "status bar must report changed column count:\n{}",
        status_text(&h)
    );

    // 一次 undo 還原所有受影響欄寬。
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.col_width(1), 12);
    assert_eq!(h.state.col_width(2), 12);
    assert_eq!(h.state.col_width(3), 12);
    assert_eq!(h.state.cursor(), (0, 3));
    assert!(!h.state.is_dirty());
    let _ = std::fs::remove_file(&saved);
}

#[test]
fn autofit_visual_measures_long_cells_outside_selected_rows() {
    let mut h = Harness::new(100, 20);
    put_text(&mut h, 0, 1, "b");
    put_text(&mut h, 0, 2, "cc");
    put_text(&mut h, 0, 3, "d");
    // 選取僅在第 0 列，但量測涵蓋整欄所有列。
    put_text(&mut h, 40, 1, "abcdefgh");
    put_text(&mut h, 200, 2, "0123456789");
    h.place_cursor(h.state.cursor().0, 1);
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('l'));
    h.press(KeyCode::Char('l'));
    assert_eq!(h.state.selection_footprint().bounds(), (0, 1, 0, 3));

    press_autofit(&mut h);

    assert_eq!(h.state.col_width(1), 8);
    assert_eq!(h.state.col_width(2), 10);
    assert_eq!(h.state.col_width(3), 4);
    assert_eq!(h.state.status(), Some("自動適寬 3 欄"));
    assert_eq!(h.state.undo_depth(), 1);
}

#[test]
fn autofit_visual_uses_single_column_status_when_only_one_changes() {
    let mut h = Harness::new(100, 20);
    put_text(&mut h, 0, 1, "b");
    put_text(&mut h, 0, 2, "cccccccc");
    put_text(&mut h, 0, 3, "d");
    // B、D 已適寬；選取三欄但只有 C 實際變動。
    h.stage_col_width(1, 4);
    h.stage_col_width(3, 4);
    h.place_cursor(h.state.cursor().0, 1);
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('l'));
    h.press(KeyCode::Char('l'));

    press_autofit(&mut h);

    assert_eq!(h.state.col_width(2), 8);
    assert_eq!(h.state.status(), Some("自動適寬 C → 8"));
    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(
        h.state
            .last_undo_label()
            .expect("setup pushes exactly one undo entry"),
        "自動適寬 C → 8"
    );
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.col_width(1), 4);
    assert_eq!(h.state.col_width(2), 12);
    assert_eq!(h.state.col_width(3), 4);
}

#[test]
fn autofit_visual_exits_and_only_active_sheet_changes() {
    // Visual 無變更仍退出並清錨點。
    let mut visual_noop = Harness::new(100, 20);
    put_text(&mut visual_noop, 0, 0, "123456789012");
    visual_noop.press(KeyCode::Char('v'));
    press_autofit(&mut visual_noop);
    assert_eq!(visual_noop.state.col_width(0), 12);
    assert_eq!(visual_noop.state.status(), Some("欄寬未變"));
    assert_eq!(visual_noop.state.mode(), Mode::Normal);
    assert_eq!(visual_noop.state.selection().anchor, None);
    assert_eq!(visual_noop.state.undo_depth(), 0);

    // 只量測／只改作用中工作表。
    let mut sheets = Harness::new(100, 20);
    sheets.state.add_sheet("Data");
    put_text(&mut sheets, 0, 1, "abcdefghij");
    put_text(&mut sheets, 0, 2, "123456789012345");
    sheets.state.switch_to_sheet(0);
    put_text(&mut sheets, 0, 1, "b");
    put_text(&mut sheets, 0, 2, "cc");
    put_text(&mut sheets, 0, 3, "dddddd");
    sheets.place_cursor(sheets.state.cursor().0, 1);
    sheets.press(KeyCode::Char('v'));
    sheets.press(KeyCode::Char('l'));
    sheets.press(KeyCode::Char('l'));
    press_autofit(&mut sheets);
    assert_eq!(sheets.state.active_sheet(), 0);
    assert_eq!(sheets.state.col_width(1), 4);
    assert_eq!(sheets.state.col_width(2), 4);
    assert_eq!(sheets.state.col_width(3), 6);
    for col in 1..=3 {
        assert_eq!(
            sheets.state.col_width_in(1, col),
            Some(12),
            "inactive sheet column {col} must keep its width"
        );
    }
    assert_eq!(sheets.state.cell_text(0, 2), "cc");
}

#[test]
fn autofit_keeps_cursor_visible_after_large_width_increase() {
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 30, &"y".repeat(200));
    h.place_cursor(0, 30);
    h.render();
    press_autofit(&mut h);
    assert_eq!(h.state.col_width(30), 200);
    // 視窗在下一幀推導：先 render 再斷言 autofit 後的游標欄可見。
    h.render();
    assert!(
        h.state.cursor().1 >= h.state.viewport().left
            && h.state.cursor().1 < h.state.viewport().left + h.state.viewport().cols.max(1),
        "cursor column must stay visible: left={} cols={}",
        h.state.viewport().left,
        h.state.viewport().cols
    );
}

// ---- 整表自動適寬（#163） ----

#[test]
fn colon_g_equals_fits_used_range_and_merges_one_undo() {
    // #163：`:g=` 掃一次使用範圍，只改範圍涵蓋的欄；所有變更合併一筆 undo。
    let mut h = Harness::new(100, 20);
    put_text(&mut h, 0, 1, "b");
    put_text(&mut h, 0, 2, "cc");
    put_text(&mut h, 0, 3, "ddddddd");
    // 第 4 欄沒有格，仍在 B..F 的使用範圍內，應回預設寬；F 有遠端長格。
    put_text(&mut h, 50, 5, "abcdefghij");
    // 使用範圍外的預設寬欄不得被 `:g=` 重設；範圍內的空欄要重設回預設寬。
    h.stage_col_width(0, 20);
    h.stage_col_width(4, 20);
    h.stage_col_width(6, 20);
    h.place_cursor(0, 2);
    let saved = save_baseline(&mut h);

    assert!(!type_cmd(&mut h, "g="));

    assert_eq!(h.state.col_width(1), 4);
    assert_eq!(h.state.col_width(2), 4);
    assert_eq!(h.state.col_width(3), 7);
    assert_eq!(h.state.col_width(4), 12, "empty column resets to default");
    assert_eq!(h.state.col_width(5), 10, "remote cell widens its column");
    assert_eq!(h.state.col_width(0), 20, "column outside range untouched");
    assert_eq!(h.state.col_width(6), 20, "column outside range untouched");
    assert_eq!(h.state.status(), Some("自動適寬 5 欄"));
    assert_eq!(h.state.undo_depth(), 1, "whole command is one undo");
    assert_eq!(h.state.cursor(), (0, 2), "cursor must not move");
    assert_eq!(h.state.mode(), Mode::Normal);
    assert!(!h.state.is_dirty(), "auto-fit must not set dirty");

    // 一筆 undo 還原全部欄寬（含空欄的原預設寬），redo 重做同一批。
    h.press(KeyCode::Char('u'));
    for col in 1..=3 {
        assert_eq!(h.state.col_width(col), 12, "undo must restore column {col}");
    }
    assert_eq!(h.state.col_width(4), 20, "undo restores the empty column");
    assert_eq!(h.state.col_width(5), 12);
    assert_eq!(h.state.col_width(0), 20);
    assert_eq!(h.state.col_width(6), 20);
    h.press_with_mods(KeyCode::Char('r'), KeyModifiers::CONTROL);
    assert_eq!(h.state.col_width(1), 4);
    assert_eq!(h.state.col_width(3), 7);
    assert_eq!(h.state.col_width(4), 12);
    assert_eq!(h.state.col_width(5), 10);
    assert_eq!(h.state.status(), Some("已重做 自動適寬 5 欄"));
    let _ = std::fs::remove_file(&saved);
}

#[test]
fn colon_g_equals_matches_per_column_autofit() {
    // #163：整表結果必須與逐欄按鍵 `g=` 相同（含公式、CJK 與格內換行）。
    fn stage(h: &mut Harness) {
        use crate::model::{Cell, CellStyle, Value};
        h.stage_cell(
            0,
            1,
            Cell {
                formula: Some("=1".into()),
                value: Value::Number(123456.0),
                style: CellStyle {
                    fill: None,
                    font_colour: None,
                    alignment: None,
                },
            },
        );
        put_text(h, 10, 2, "abcdef");
        put_text(h, 20, 3, "日本語");
        put_text(h, 30, 4, "abc\ndefgh");
        h.stage_col_width(3, 20);
    }

    let mut whole = Harness::new(120, 20);
    let mut per_column = Harness::new(120, 20);
    stage(&mut whole);
    stage(&mut per_column);

    assert!(!type_cmd(&mut whole, "g="));
    for col in 1..=4 {
        per_column.place_cursor(0, col);
        press_autofit(&mut per_column);
    }

    for col in 0..=6 {
        assert_eq!(
            whole.state.col_width(col),
            per_column.state.col_width(col),
            "column {col} must match per-column g="
        );
    }
    assert_eq!(whole.state.status(), Some("自動適寬 4 欄"));
}

#[test]
fn colon_g_equals_from_visual_fits_whole_used_range_not_selection() {
    // #163：從 Visual 進 `:` 後選取已收合，`:g=` 仍以整段使用範圍為準。
    let mut h = Harness::new(100, 20);
    put_text(&mut h, 0, 1, "b");
    put_text(&mut h, 0, 2, "cc");
    put_text(&mut h, 0, 3, "ddddddd");
    put_text(&mut h, 0, 4, "x");
    put_text(&mut h, 3, 5, "abcdefgh");
    h.place_cursor(0, 1);
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('l'));
    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(h.state.selection_footprint().bounds(), (0, 1, 0, 2));

    assert!(!type_cmd(&mut h, "g="));

    assert_eq!(h.state.col_width(1), 4);
    assert_eq!(h.state.col_width(2), 4);
    assert_eq!(h.state.col_width(3), 7, "column right of the old selection");
    assert_eq!(h.state.col_width(4), 4, "column right of the old selection");
    assert_eq!(h.state.col_width(5), 8, "remote row extends the range");
    assert_eq!(h.state.status(), Some("自動適寬 5 欄"));
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.selection().anchor, None);
    assert_eq!(h.state.undo_depth(), 1);
}

#[test]
fn colon_g_equals_empty_and_already_fitted_ranges_report_unchanged() {
    // #163：空表沒有使用範圍；已適寬的範圍重跑不得入 undo。
    let mut empty = Harness::new(100, 20);
    empty.stage_col_width(0, 20);
    assert!(!type_cmd(&mut empty, "g="));
    assert_eq!(empty.state.status(), Some("欄寬未變"));
    assert_eq!(empty.state.undo_depth(), 0);
    assert_eq!(
        empty.state.col_width(0),
        20,
        "an empty sheet has no used-range columns to touch"
    );

    let mut fitted = Harness::new(100, 20);
    put_text(&mut fitted, 0, 0, "123456789012");
    put_text(&mut fitted, 0, 1, "abcd");
    fitted.stage_col_width(1, 4);
    assert!(!type_cmd(&mut fitted, "g="));
    assert_eq!(fitted.state.status(), Some("欄寬未變"));
    assert_eq!(fitted.state.undo_depth(), 0);
    assert_eq!(fitted.state.col_width(0), 12);
    assert_eq!(fitted.state.col_width(1), 4);

    // 單欄使用範圍：只調那一欄，狀態沿用單欄格式，範圍外預設寬不動。
    let mut single = Harness::new(100, 20);
    put_text(&mut single, 7, 3, "abcdef");
    single.stage_col_width(2, 20);
    single.stage_col_width(4, 20);
    assert!(!type_cmd(&mut single, "g="));
    assert_eq!(single.state.col_width(3), 6);
    assert_eq!(single.state.col_width(2), 20);
    assert_eq!(single.state.col_width(4), 20);
    assert_eq!(single.state.status(), Some("自動適寬 D → 6"));
    assert_eq!(single.state.undo_depth(), 1);
    single.press(KeyCode::Char('u'));
    assert_eq!(single.state.col_width(3), 12);
}

#[test]
fn colon_g_equals_measures_formula_results_newlines_and_cjk() {
    // #163 量測與按鍵 `g=` 共用 `ui::cell_text`／`ui::autofit_width`。
    use crate::model::{Cell, CellStyle, Value};

    let mut h = Harness::new(100, 20);
    h.stage_cell(
        0,
        0,
        Cell {
            formula: Some("=1".into()),
            value: Value::Number(123456.0),
            style: CellStyle {
                fill: None,
                font_colour: None,
                alignment: None,
            },
        },
    );
    put_text(&mut h, 0, 1, "abc\ndefgh");
    put_text(&mut h, 0, 2, "日本語");
    put_text(&mut h, 0, 3, "   ");

    assert!(!type_cmd(&mut h, "g="));

    assert_eq!(h.state.col_width(0), 6, "formula measured by result");
    assert_eq!(h.state.col_width(1), 5, "longest hard line");
    assert_eq!(h.state.col_width(2), 6, "CJK takes two columns");
    assert_eq!(h.state.col_width(3), 4, "spaces count, MIN_COL_WIDTH caps");
    assert_eq!(h.state.status(), Some("自動適寬 4 欄"));
}

#[test]
fn colon_g_equals_rejects_arguments_with_usage() {
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 0, "abcdefghij");
    assert!(!type_cmd(&mut h, "g= 1"));
    let status = h.state.status().unwrap_or_default();
    assert!(
        status.contains("用法：:g="),
        "arguments must return usage, got: {status}"
    );
    assert_eq!(h.state.col_width(0), 12);
    assert_eq!(h.state.undo_depth(), 0);
}

#[test]
fn colon_g_equals_leaves_key_autofit_and_dot_replay_unchanged() {
    // #163：`:g=` 不是 `.` 的重播目標；按鍵 `g=` 的單欄語意保持不變。
    let mut h = Harness::new(100, 20);
    put_text(&mut h, 0, 0, "x");
    h.place_cursor(0, 0);
    press_autofit(&mut h);
    assert_eq!(h.state.col_width(0), 4);
    assert_eq!(h.state.undo_depth(), 1);

    put_text(&mut h, 0, 1, "cc");
    put_text(&mut h, 0, 2, "ddddddd");
    assert!(!type_cmd(&mut h, "g="));
    assert_eq!(h.state.col_width(2), 7);
    assert_eq!(h.state.undo_depth(), 2);

    // 把 C 欄設回寬值、B 欄放長字：`.` 仍記按鍵的 1 欄，只改游標所在的 B 欄。
    h.stage_col_width(2, 20);
    put_text(&mut h, 1, 1, "abcdefgh");
    h.place_cursor(1, 1);
    h.press(KeyCode::Char('.'));
    assert_eq!(
        h.state.col_width(1),
        8,
        "dot repeats the key's one-column fit"
    );
    assert_eq!(
        h.state.col_width(2),
        20,
        "dot must not replay the whole used range"
    );
    assert_eq!(h.state.status(), Some("自動適寬 B → 8"));
    assert_eq!(h.state.undo_depth(), 3);
}

#[test]
fn help_overlay_lists_autofit_with_cursor_or_selection_description() {
    let mut h = Harness::new(120, 80);
    h.press(KeyCode::Char('?'));
    assert_eq!(h.state.overlay().kind(), Some(OverlayKind::Help));
    h.render();
    let text = h.buffer_text();
    let line = text
        .lines()
        .find(|l| {
            let c = compact(l);
            c.contains("g=") && c.contains("自動適寬")
        })
        .unwrap_or_else(|| panic!("help must list g= auto-fit:\n{text}"));
    let line = compact(line);
    assert!(
        line.contains(&compact("游標欄／選取欄依顯示文字量（含合併）")),
        "g= description must cover cursor column, selection and merged regions:\n{text}"
    );
    assert!(
        line.contains(&compact(":g= 使用範圍、不須 Vim")),
        "g= must name the :g= range form:\n{text}"
    );
    assert!(
        line.contains('V'),
        "g= must be marked Vim-required by the right-edge badge:\n{text}"
    );
}

// ---- 整表自動適寬量測（#163） ----

/// #163 手動驗收（不進一般 CI）：10 萬已用格、16k 欄稀疏表的 `:g=` 單趟量測。
///
/// 量測方式（`--release`，避免 debug 版的複製／差分成本污染數字）：
///
/// ```text
/// ./scripts/cargo.sh test --release --bin excel-rs -- --ignored --exact \
///     tests::layout::colon_g_equals_hundred_thousand_sparse_cells_stay_interactive \
///     --nocapture
/// ```
///
/// 取樣：10 萬已用格鋪滿 16,384 欄（每欄 6～7 格），計一次 `:g=` 的彙總＋
/// 提交（快照、差分與一筆 undo）。逐欄掃全部格的 O(欄×格) 版本會量測
/// 1.6e9 次、遠超互動預算；新路徑是 O(已用格＋欄數)。數字見函式尾端註解。
#[test]
#[ignore = "manual measurement: :g= over 100k used cells across 16k columns"]
fn colon_g_equals_hundred_thousand_sparse_cells_stay_interactive() {
    use std::time::{Duration, Instant};

    use crate::model::MAX_COLS;

    let mut h = Harness::new(120, 40);
    const CELLS: usize = 100_000;
    for i in 0..CELLS {
        put_text(&mut h, i / MAX_COLS, i % MAX_COLS, "abcdefghij");
    }
    assert_eq!(h.state.cell_text(6, 496), "abcdefghij");

    let start = Instant::now();
    assert!(!type_cmd(&mut h, "g="));
    let elapsed = start.elapsed();

    assert_eq!(h.state.col_width(0), 10);
    assert_eq!(h.state.col_width(MAX_COLS / 2), 10);
    assert_eq!(h.state.col_width(MAX_COLS - 1), 10);
    assert_eq!(h.state.status(), Some("自動適寬 16384 欄"));
    println!("100k used cells / {MAX_COLS} cols: :g= {elapsed:?}");
    assert!(
        elapsed < Duration::from_millis(500),
        ":g= must finish within an interactive budget, took {elapsed:?}"
    );
    // 2026-11-12（release，本機）：三次取樣 76.4／77.9／86.7 ms；另兩次
    // 77.0／83.6 ms。含提交接縫的兩次快照、差分與一筆 undo。
}

// ---- 合併區域參與自動適寬（#176） ----

/// 目標欄目前寬（作用中工作表）。
fn widths(h: &Harness, cols: std::ops::RangeInclusive<usize>) -> Vec<u16> {
    cols.map(|col| h.state.col_width(col)).collect()
}

/// 以使用者路徑建立合併（Visual 選取 + `M`）；游標落回錨點。
fn merge_region(h: &mut Harness, top: usize, left: usize, bottom: usize, right: usize) {
    select_rect(h, top, left, bottom, right);
    h.press(KeyCode::Char('M'));
    assert_eq!(
        h.state.mode(),
        Mode::Normal,
        "M must merge and leave Visual"
    );
}

#[test]
fn autofit_normal_merge_anchor_expands_to_every_column_and_grows_to_fit() {
    // A1:C1 的標題寬 40、三欄基礎寬 12/12/12；缺口 4 平均分攤，餘數給最左欄。
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 0, &"T".repeat(40));
    merge_region(&mut h, 0, 0, 0, 2);
    let after_merge = h.state.undo_depth();

    // 以欄為界、與游標列無關：游標在合併外的 B2，仍作用 A:C。
    h.place_cursor(1, 1);
    press_autofit(&mut h);
    assert_eq!(widths(&h, 0..=2), [14, 13, 13]);
    assert_eq!(h.state.status(), Some("自動適寬 3 欄"));
    assert_eq!(h.state.undo_depth(), after_merge + 1);

    // 第二次先回落基礎寬、再由同一條約束長回：欄寬未變、不入 undo。
    press_autofit(&mut h);
    assert_eq!(widths(&h, 0..=2), [14, 13, 13]);
    assert_eq!(h.state.status(), Some("欄寬未變"));
    assert_eq!(h.state.undo_depth(), after_merge + 1);
}

#[test]
fn autofit_normal_single_column_merge_sizes_the_column_from_the_anchor() {
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 0, &"v".repeat(20));
    merge_region(&mut h, 0, 0, 2, 0);

    h.place_cursor(0, 0);
    press_autofit(&mut h);
    assert_eq!(h.state.col_width(0), 20);
    assert_eq!(h.state.status(), Some("自動適寬 A → 20"));
    assert_eq!(h.state.col_width(1), crate::model::DEFAULT_COL_WIDTH);
}

#[test]
fn autofit_visual_expands_through_a_merge_to_unselected_columns() {
    let mut h = Harness::new(120, 20);
    put_text(&mut h, 0, 1, &"W".repeat(60));
    merge_region(&mut h, 0, 1, 0, 3); // B1:D1

    // 在合併外的列選 A:B：欄是量測邊界，列無關。
    select_rect(&mut h, 1, 0, 1, 1);
    assert_eq!(h.state.selection_footprint().bounds(), (1, 0, 1, 1));
    press_autofit(&mut h);

    // 目標擴張到 A:D；B:D 吸收缺口 60-36=24（每欄 +8），A 保持預設寬。
    assert_eq!(widths(&h, 0..=3), [12, 20, 20, 20]);
    assert_eq!(h.state.status(), Some("自動適寬 3 欄"));
}

#[test]
fn autofit_merge_constraint_never_touches_a_region_that_fits() {
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 0, "abc");
    put_text(&mut h, 1, 0, "abcdef");
    put_text(&mut h, 1, 1, "12");
    merge_region(&mut h, 0, 0, 0, 2);

    // 基礎寬已是 6/4/12，區域和 22 遠大於錨點寬 3：約束不得增減任何一欄。
    h.stage_col_width(0, 6);
    h.stage_col_width(1, 4);
    h.stage_col_width(2, 12);
    let undo = h.state.undo_depth();
    h.place_cursor(1, 1);
    press_autofit(&mut h);
    assert_eq!(widths(&h, 0..=2), [6, 4, 12]);
    assert_eq!(h.state.status(), Some("欄寬未變"));
    assert_eq!(h.state.undo_depth(), undo);
}

#[test]
fn autofit_merge_with_an_empty_anchor_changes_nothing() {
    let mut h = Harness::new(80, 20);
    merge_region(&mut h, 0, 0, 0, 2);
    let undo = h.state.undo_depth();

    h.place_cursor(0, 0);
    press_autofit(&mut h);
    assert_eq!(widths(&h, 0..=2), [12, 12, 12]);
    assert_eq!(h.state.status(), Some("欄寬未變"));
    assert_eq!(h.state.undo_depth(), undo);
}

#[test]
fn autofit_shared_merge_columns_are_processed_in_row_major_order() {
    let mut h = Harness::new(120, 20);
    put_text(&mut h, 0, 0, &"a".repeat(40));
    merge_region(&mut h, 0, 0, 0, 2); // A1:C1
    put_text(&mut h, 1, 2, &"b".repeat(50));
    merge_region(&mut h, 1, 2, 1, 4); // C2:E2

    h.place_cursor(0, 0);
    press_autofit(&mut h);

    // 目標 A 經共用欄 C 擴張到 A:E；列主序先 A1:C1（14/13/13）再 C2:E2
    // （C 再 +5、D/E 各 +4），就地累積。
    assert_eq!(widths(&h, 0..=4), [14, 13, 18, 16, 16]);
    assert_eq!(h.state.status(), Some("自動適寬 5 欄"));
    assert!(
        widths(&h, 0..=2).iter().sum::<u16>() >= 40,
        "the first region must fit its anchor"
    );
    assert!(
        widths(&h, 2..=4).iter().sum::<u16>() >= 50,
        "the second region must fit its anchor"
    );
}

#[test]
fn autofit_expansion_follows_merges_to_the_left() {
    // 目標 D1 先碰到 B2:D2，擴張後才碰到共用的 B/C 欄上的 A1:C1：固定點是
    // A:D。單趟掃描若跳過「當時在左側」的 A:C，不但是錯的目標，還會讓
    // 約束階段對 A:C 算出負的索引。
    let mut h = Harness::new(120, 20);
    put_text(&mut h, 0, 0, "a");
    merge_region(&mut h, 0, 0, 0, 2); // A1:C1
    put_text(&mut h, 1, 1, &"W".repeat(60));
    merge_region(&mut h, 1, 1, 1, 3); // B2:D2

    h.place_cursor(0, 3);
    press_autofit(&mut h);
    assert_eq!(widths(&h, 0..=3), [12, 20, 20, 20]);
    assert_eq!(h.state.status(), Some("自動適寬 3 欄"));
}

#[test]
fn colon_g_equals_applies_merge_constraints_across_the_used_range() {
    let mut h = Harness::new(120, 20);
    put_text(&mut h, 0, 0, &"a".repeat(40));
    merge_region(&mut h, 0, 0, 0, 2); // A1:C1
    put_text(&mut h, 1, 3, "xyz"); // D2 extends the used range

    assert!(!type_cmd(&mut h, "g="));
    assert_eq!(widths(&h, 0..=3), [14, 13, 13, 4]);
    assert_eq!(h.state.status(), Some("自動適寬 4 欄"));
}

#[test]
fn autofit_dot_records_the_pre_expansion_column_count() {
    let mut h = Harness::new(120, 20);
    put_text(&mut h, 0, 0, &"a".repeat(30));
    merge_region(&mut h, 0, 0, 0, 1); // A1:B1 fits to 15/15
    put_text(&mut h, 4, 3, "d");
    put_text(&mut h, 4, 4, &"e".repeat(20));

    h.place_cursor(0, 0);
    press_autofit(&mut h);
    assert_eq!(widths(&h, 0..=1), [15, 15]);
    assert_eq!(h.state.status(), Some("自動適寬 2 欄"));

    // `.` 記的是擴張前的 1 欄：在 D5 只調 D，E 不跟著被吃進來。
    h.place_cursor(4, 3);
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.col_width(3), 4);
    assert_eq!(h.state.col_width(4), crate::model::DEFAULT_COL_WIDTH);
    assert_eq!(h.state.status(), Some("自動適寬 D → 4"));
    assert_eq!(widths(&h, 0..=1), [15, 15], "the old span is not replayed");
}

#[test]
fn autofit_dot_rederives_merge_expansion_at_the_new_cursor() {
    let mut h = Harness::new(120, 20);
    put_text(&mut h, 0, 0, &"a".repeat(30));
    merge_region(&mut h, 0, 0, 0, 1); // A1:B1
    put_text(&mut h, 3, 2, &"b".repeat(30));
    merge_region(&mut h, 3, 2, 3, 3); // C4:D4

    h.place_cursor(0, 0);
    press_autofit(&mut h);
    assert_eq!(widths(&h, 0..=1), [15, 15]);
    assert_eq!(widths(&h, 2..=3), [12, 12], "outside the target");

    // 在新游標 C4 重新推導擴張（C:D），不是重播 A:B 的舊欄數。
    h.place_cursor(3, 2);
    h.press(KeyCode::Char('.'));
    assert_eq!(widths(&h, 0..=1), [15, 15], "the old region is untouched");
    assert_eq!(widths(&h, 2..=3), [15, 15]);
    assert_eq!(h.state.status(), Some("自動適寬 2 欄"));
}

#[test]
fn autofit_merge_widths_undo_as_one_clean_commit() {
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 0, &"a".repeat(40));
    merge_region(&mut h, 0, 0, 0, 2);
    let saved = save_baseline(&mut h);
    let undo = h.state.undo_depth();

    h.place_cursor(0, 0);
    press_autofit(&mut h);
    assert_eq!(widths(&h, 0..=2), [14, 13, 13]);
    assert_eq!(h.state.undo_depth(), undo + 1, "one undo entry");
    assert!(!h.state.is_dirty(), "column widths are view state");

    h.press(KeyCode::Char('u'));
    assert_eq!(widths(&h, 0..=2), [12, 12, 12]);
    assert!(!h.state.is_dirty());
    let _ = std::fs::remove_file(&saved);
}
