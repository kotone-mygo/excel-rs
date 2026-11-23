//! 數字前綴。
//!
//! #131 從 `src/tests.rs` 依區域拆出；行為與介面不變。

use crossterm::event::{KeyCode, KeyModifiers};

use crate::test_support::*;
use crate::ui::OverlayKind;
use crate::vim::Mode;

// ---- 數字前綴 ----

#[test]
fn numeric_prefix_repeats_relative_moves() {
    // #29：30j 下移 30、10k 上移 10、5h/5l 左右 5。
    let mut h = Harness::new(80, 20);
    press_digits(&mut h, "30");
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.cursor_a1(), "A31");
    press_digits(&mut h, "10");
    h.press(KeyCode::Char('k'));
    assert_eq!(h.state.cursor_a1(), "A21");
    press_digits(&mut h, "5");
    h.press(KeyCode::Char('l'));
    assert_eq!(h.state.cursor_a1(), "F21");
    press_digits(&mut h, "5");
    h.press(KeyCode::Char('h'));
    assert_eq!(h.state.cursor_a1(), "A21");
}

#[test]
fn numeric_prefix_applies_to_arrow_keys_and_clamps() {
    // #29：方向鍵同等生效，越界夾取不 panic。
    let mut h = Harness::new(80, 20);
    press_digits(&mut h, "10");
    h.press(KeyCode::Down);
    assert_eq!(h.state.cursor_a1(), "A11");
    press_digits(&mut h, "5");
    h.press(KeyCode::Right);
    assert_eq!(h.state.cursor_a1(), "F11");
    press_digits(&mut h, "5");
    h.press(KeyCode::Left);
    assert_eq!(h.state.cursor_a1(), "A11");
    press_digits(&mut h, "10");
    h.press(KeyCode::Up);
    assert_eq!(h.state.cursor_a1(), "A1");
    // 超大數字夾取到底不 panic。
    press_digits(&mut h, "9999999");
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.cursor_a1(), "A1048576");
    h.render();
    press_digits(&mut h, "9999999");
    h.press(KeyCode::Char('k'));
    assert_eq!(h.state.cursor_a1(), "A1");
}

#[test]
fn bare_zero_goes_row_start_and_leading_zeros_are_decimal() {
    // #29：裸 0 仍為行首；30j 的 0 為數字；007j 等同 7。
    // #114：`$` 先到最後使用欄 D。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 3, "end");
    h.press(KeyCode::Char('$'));
    assert_eq!(h.state.cursor_a1(), "D1");
    h.press(KeyCode::Char('0'));
    assert_eq!(h.state.cursor_a1(), "A1");
    press_digits(&mut h, "007");
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.cursor_a1(), "A8");
    press_digits(&mut h, "30");
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.cursor_a1(), "A38");
}

#[test]
fn visual_prefix_expands_selection_keeping_anchor() {
    // #29：Visual 下 30j 錨點不動、格游標移動 30 來擴展選取。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('v'));
    press_digits(&mut h, "30");
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.cursor_a1(), "A31");
    assert_eq!(h.state.selection_footprint().bounds(), (0, 0, 30, 0));
    h.render();
    let text = h.buffer_text();
    assert!(
        text.contains("Sheet1!A1:A31"),
        "status must show expanded selection:\n{text}"
    );
}

#[test]
fn pending_digits_show_in_status_until_executed_or_escaped() {
    // #29：待定數字狀態列可見，執行或 Esc 後消失；Esc 不留殘留。
    let mut h = Harness::new(80, 20);
    press_digits(&mut h, "29");
    h.render();
    assert!(
        status_text(&h).contains("29"),
        "status must show pending 29:\n{}",
        h.buffer_text()
    );
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.cursor_a1(), "A30");
    h.render();
    assert!(
        !status_text(&h).contains("29"),
        "pending must clear after exec:\n{}",
        h.buffer_text()
    );
    // Esc 路徑：清除且不留殘留（下個 j 只走一格）。
    press_digits(&mut h, "29");
    h.press(KeyCode::Esc);
    h.render();
    assert!(
        !status_text(&h).contains("29"),
        "pending must clear after Esc:\n{}",
        h.buffer_text()
    );
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.cursor_a1(), "A31");
}

#[test]
fn digits_do_not_accumulate_when_vim_off() {
    // #29：Vim 關閉不累積；方向鍵仍單步。
    let mut h = Harness::new(80, 20);
    h.state.set_vim(false);
    press_digits(&mut h, "30");
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.cursor_a1(), "A1");
    h.render();
    assert!(
        !status_text(&h).contains("30"),
        "vim off must not show pending:\n{}",
        h.buffer_text()
    );
    h.press(KeyCode::Down);
    assert_eq!(h.state.cursor_a1(), "A2");
}

#[test]
fn digits_type_literally_in_insert_cmdline_and_search() {
    // #29：Insert 與命令列/搜尋輸入的數字為輸入字元。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('i'));
    press_digits(&mut h, "30");
    h.render();
    assert!(
        h.buffer_text().contains("30"),
        "insert must type digits:\n{}",
        h.buffer_text()
    );
    h.press(KeyCode::Esc);
    assert_eq!(h.state.cursor_a1(), "A1");
    // 命令列。
    h.press(KeyCode::Char(':'));
    press_digits(&mut h, "30");
    h.render();
    assert!(
        h.buffer_text().contains(":30"),
        "cmdline must type digits:\n{}",
        h.buffer_text()
    );
    h.press(KeyCode::Esc);
    assert_eq!(h.state.cursor_a1(), "A1");
    // 搜尋輸入。
    h.press(KeyCode::Char('/'));
    press_digits(&mut h, "30");
    h.render();
    assert!(
        h.buffer_text().contains("/30"),
        "search must type digits:\n{}",
        h.buffer_text()
    );
    h.press(KeyCode::Esc);
    assert_eq!(h.state.cursor_a1(), "A1");
}

#[test]
fn digits_inert_in_help_overlay_and_jk_still_scroll() {
    // #29：一覽內數字不累積且 j/k 仍為捲動；關閉後無殘留。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('?'));
    assert_eq!(h.state.overlay().kind(), Some(OverlayKind::Help));
    press_digits(&mut h, "30");
    h.press(KeyCode::Char('j'));
    h.press(KeyCode::Char('k'));
    assert_eq!(h.state.overlay().kind(), Some(OverlayKind::Help));
    assert_eq!(h.state.cursor_a1(), "A1");
    h.press(KeyCode::Esc);
    assert_ne!(h.state.overlay().kind(), Some(OverlayKind::Help));
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.cursor_a1(), "A2");
}

#[test]
fn absolute_g_jumps_to_1based_row_keeping_col() {
    // #30：`290G` 到第 290 列且欄不變；`1G` 等同首列；
    // `99999G` 夾取到末列不 panic。
    // #114：裸 `G` 到最後使用列——空表回退第 1 列。
    let mut h = Harness::new(80, 20);
    for _ in 0..4 {
        h.press(KeyCode::Char('l'));
    }
    assert_eq!(h.state.cursor_a1(), "E1");
    press_digits(&mut h, "290");
    h.press(KeyCode::Char('G'));
    assert_eq!(h.state.cursor_a1(), "E290");
    h.render();
    assert!(
        h.buffer_text().contains("E290"),
        "status must show E290:\n{}",
        h.buffer_text()
    );
    press_digits(&mut h, "1");
    h.press(KeyCode::Char('G'));
    assert_eq!(h.state.cursor_a1(), "E1");
    h.press(KeyCode::Char('G'));
    assert_eq!(h.state.cursor_a1(), "E1");
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('g'));
    assert_eq!(h.state.cursor_a1(), "E1");
    press_digits(&mut h, "9999999");
    h.press(KeyCode::Char('G'));
    assert_eq!(h.state.cursor_a1(), "E1048576");
}

#[test]
fn absolute_gg_jumps_to_1based_row_both_prefix_orders_and_zero_g() {
    // #30：`10gg` 到第 10 列且欄不變；`29gg` 與 `g29g` 皆到第 29 列；
    // `0G` 為先行首再到底（`0` 不起累）。
    // #114：裸 `G` 的「到底」是最後使用列，故先放一格遠端內容。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 100, 2, "end");
    for _ in 0..4 {
        h.press(KeyCode::Char('l'));
    }
    assert_eq!(h.state.cursor_a1(), "E1");
    press_digits(&mut h, "10");
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('g'));
    assert_eq!(h.state.cursor_a1(), "E10");
    h.render();
    assert!(
        h.buffer_text().contains("E10"),
        "status must show E10:\n{}",
        h.buffer_text()
    );
    // 數字在前：`29gg`。
    press_digits(&mut h, "29");
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('g'));
    assert_eq!(h.state.cursor_a1(), "E29");
    // `g` 在前：`g29g`（數字與 `g` 等待共存）。
    h.press(KeyCode::Char('g'));
    press_digits(&mut h, "29");
    h.press(KeyCode::Char('g'));
    assert_eq!(h.state.cursor_a1(), "E29");
    // `0G`：先行首（欄歸 0）再到底（最後使用列 100）。
    h.press(KeyCode::Char('0'));
    assert_eq!(h.state.cursor_a1(), "A29");
    h.press(KeyCode::Char('G'));
    assert_eq!(h.state.cursor_a1(), "A101");
}

#[test]
fn visual_absolute_jump_keeps_anchor_and_expands() {
    // #30：Visual 下 `290G` 錨點不動、格游標到目標列來擴展選取；
    // `10gg` 亦同（錨點不動只動格游標）。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('v'));
    press_digits(&mut h, "290");
    h.press(KeyCode::Char('G'));
    assert_eq!(h.state.cursor_a1(), "A290");
    assert_eq!(h.state.selection_footprint().bounds(), (0, 0, 289, 0));
    h.render();
    let text = h.buffer_text();
    assert!(
        text.contains("Sheet1!A1:A290"),
        "status must show expanded selection:\n{text}"
    );
    // `gg` 絕對亦擴展：退選後重進，錨點在新位不動。
    h.press(KeyCode::Char('v'));
    assert_eq!(h.state.selection_footprint().bounds(), (289, 0, 289, 0));
    h.press(KeyCode::Char('v'));
    press_digits(&mut h, "10");
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('g'));
    assert_eq!(h.state.cursor_a1(), "A10");
    assert_eq!(h.state.selection_footprint().bounds(), (9, 0, 289, 0));
}

fn seed_word_row(h: &mut Harness) {
    // 列 0：A1/C1/E1/G1/I1/K1 六個單格詞（偶數欄），供 5w/5b 連跳。
    for col in [0, 2, 4, 6, 8, 10] {
        put_text(h, 0, col, "x");
    }
}

#[test]
fn word_prefix_repeats_forward_and_backward() {
    // #31：5w 連跳 5 個下個詞首、5b 連跳 5 個上個詞首；無數字視為 1。
    let mut h = Harness::new(80, 20);
    seed_word_row(&mut h);
    assert_eq!(h.state.cursor_a1(), "A1");
    press_digits(&mut h, "5");
    h.press(KeyCode::Char('w'));
    assert_eq!(h.state.cursor_a1(), "K1");
    press_digits(&mut h, "5");
    h.press(KeyCode::Char('b'));
    assert_eq!(h.state.cursor_a1(), "A1");
    // 無數字視為 1：裸 w 走一詞、裸 b 走一詞。
    h.press(KeyCode::Char('w'));
    assert_eq!(h.state.cursor_a1(), "C1");
    h.press(KeyCode::Char('b'));
    assert_eq!(h.state.cursor_a1(), "A1");
}

#[test]
fn word_prefix_stops_at_row_edge_without_changing_row() {
    // #31：同列撞行末或行首即停，不 panic 不換列。
    let mut h = Harness::new(80, 20);
    seed_word_row(&mut h);
    // 撞最後使用欄：K1 之後已無詞首，5w 應停在最後使用欄 K1 且列不變。
    h.place_cursor(0, 10);
    press_digits(&mut h, "5");
    h.press(KeyCode::Char('w'));
    assert_eq!(h.state.cursor_a1(), "K1");
    assert_eq!(h.state.cursor().0, 0);
    // 撞行首：A1 之上已無詞首，5b 應停在行首 A1 且列不變。
    h.place_cursor(0, 0);
    press_digits(&mut h, "5");
    h.press(KeyCode::Char('b'));
    assert_eq!(h.state.cursor_a1(), "A1");
    assert_eq!(h.state.cursor().0, 0);
    // 超大數字飽和不 panic：有使用範圍的空列上 99999w 夾到最後使用欄、
    // 99999b 夾到行首，列不變（#114）。
    let mut e = Harness::new(80, 20);
    seed_word_row(&mut e);
    e.place_cursor(1, 0);
    press_digits(&mut e, "99999");
    e.press(KeyCode::Char('w'));
    assert_eq!(e.state.cursor(), (1, 10));
    press_digits(&mut e, "99999");
    e.press(KeyCode::Char('b'));
    assert_eq!(e.state.cursor(), (1, 0));
}

#[test]
fn visual_word_prefix_keeps_anchor_and_expands() {
    // #31：Visual 下 5w/5b 錨點不動、格游標跟進擴展選取。
    let mut h = Harness::new(80, 20);
    seed_word_row(&mut h);
    h.press(KeyCode::Char('v'));
    press_digits(&mut h, "5");
    h.press(KeyCode::Char('w'));
    assert_eq!(h.state.cursor_a1(), "K1");
    assert_eq!(h.state.selection_footprint().bounds(), (0, 0, 0, 10));
    h.render();
    assert!(
        h.buffer_text().contains("Sheet1!A1:K1"),
        "status must show expanded selection:\n{}",
        h.buffer_text()
    );
    // 同錨點下 5b 縮回行首，錨點仍在原位。
    press_digits(&mut h, "5");
    h.press(KeyCode::Char('b'));
    assert_eq!(h.state.cursor_a1(), "A1");
    assert_eq!(h.state.selection_footprint().bounds(), (0, 0, 0, 0));
}

// ── #32 收尾：捨棄語義與生命週期（只斷言外部行為） ──

#[test]
fn nonrepeatable_gt_discards_prefix_and_switches_once() {
    // #32：`2gt` 捨棄 2 只切下一張工作表（+1 而非 +2）。
    let mut h = Harness::new(80, 20);
    h.state.add_sheet("B");
    h.state.add_sheet("C");
    h.state.switch_to_sheet(0);
    h.render();
    assert!(
        h.buffer_text().contains("Sheet1!A1"),
        "must start at Sheet1:\n{}",
        h.buffer_text()
    );
    press_digits(&mut h, "2");
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('t'));
    assert_eq!(h.state.cursor_a1(), "A1");
    h.render();
    let text = h.buffer_text();
    assert!(
        text.contains("B!A1"),
        "2gt must land on B (single step), got:\n{text}"
    );
    assert!(
        text.contains("[2/3]") || text.contains("2/3"),
        "status must show sheet 2/3, got:\n{text}"
    );
    // 後續 j 只走一格（待定已丟棄不污染）。
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.cursor_a1(), "A2");
}

#[test]
fn nonrepeatable_y_d_p_i_discard_prefix_and_leave_no_residue() {
    // #32：`3y`/`3d`/`3p`/`3i` 捨棄數字只執行本鍵，後續移動只走一格。
    // 3y：複製單格後 j 只走一格。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "solo");
    press_digits(&mut h, "3");
    h.press(KeyCode::Char('y'));
    assert_eq!(h.state.cursor_a1(), "A1");
    h.render();
    assert!(
        compact(&h.buffer_text()).contains("已複製"),
        "3y must copy once:\n{}",
        h.buffer_text()
    );
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.cursor_a1(), "A2");
    // 3d：剪下單格後 j 只走一格。
    let mut d = Harness::new(80, 20);
    put_cell(&mut d, 0, 0, "x");
    press_digits(&mut d, "3");
    d.press(KeyCode::Char('d'));
    assert_eq!(d.state.cursor_a1(), "A1");
    d.render();
    assert!(
        compact(&d.buffer_text()).contains("已剪下"),
        "3d must cut once:\n{}",
        d.buffer_text()
    );
    d.press(KeyCode::Char('j'));
    assert_eq!(d.state.cursor_a1(), "A2");
    // 3p：先 yank 填剪貼簿，移到次列後 3p 只貼一次，後續 j 只走一格。
    let mut p = Harness::new(80, 20);
    put_cell(&mut p, 0, 0, "solo");
    p.press(KeyCode::Char('y'));
    p.place_cursor(2, p.state.cursor().1);
    press_digits(&mut p, "3");
    p.press(KeyCode::Char('p'));
    assert_eq!(p.state.cursor_a1(), "A3");
    p.render();
    assert!(
        compact(&p.buffer_text()).contains("已貼上"),
        "3p must paste once:\n{}",
        p.buffer_text()
    );
    p.press(KeyCode::Char('j'));
    assert_eq!(p.state.cursor_a1(), "A4");
    // 3i：進入 Insert（本鍵一次），取消後 j 只走一格。
    let mut ins = Harness::new(80, 20);
    press_digits(&mut ins, "3");
    ins.press(KeyCode::Char('i'));
    ins.render();
    assert!(
        ins.buffer_text().contains("[I]"),
        "3i must enter Insert once:\n{}",
        ins.buffer_text()
    );
    ins.press(KeyCode::Esc);
    assert_eq!(ins.state.cursor_a1(), "A1");
    ins.press(KeyCode::Char('j'));
    assert_eq!(ins.state.cursor_a1(), "A2");
}

#[test]
fn nonrepeatable_misc_keys_discard_prefix_single_step() {
    // #32：結構、寬高、搜尋走訪、半頁、行首行末、復原重做遇到前綴一律捨棄只走一次。
    // 3> 加寬一次後 j 單步。
    let mut h = Harness::new(80, 20);
    press_digits(&mut h, "3");
    h.press(KeyCode::Char('>'));
    h.render();
    assert!(
        compact(&h.buffer_text()).contains("欄寬"),
        "3> must widen once:\n{}",
        h.buffer_text()
    );
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.cursor_a1(), "A2");
    // 3+ 加高一次後 j 單步。
    press_digits(&mut h, "3");
    h.press(KeyCode::Char('+'));
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.cursor_a1(), "A3");
    // 3$ 行末一次（欄到最後使用欄 C），後續 0 回行首。
    put_cell(&mut h, 2, 2, "x");
    press_digits(&mut h, "3");
    h.press(KeyCode::Char('$'));
    assert_eq!(h.state.cursor_a1(), "C3");
    h.press(KeyCode::Char('0'));
    assert_eq!(h.state.cursor_a1(), "A3");
    // 3 Ctrl-D 半頁只走半頁一次（非 3 倍），後續 j 單步。
    let mut pg = Harness::new(80, 20);
    pg.render();
    let half = (pg.state.viewport().lines.max(1) / 2).max(1);
    press_digits(&mut pg, "3");
    pg.press_with_mods(KeyCode::Char('d'), KeyModifiers::CONTROL);
    assert_eq!(pg.state.cursor_a1(), format!("A{}", half + 1));
    pg.press(KeyCode::Char('j'));
    assert_eq!(pg.state.cursor_a1(), format!("A{}", half + 2));
    // 3n 搜尋走訪只走一步（無查詢提示一次），後續 j 單步。
    let mut s = Harness::new(80, 20);
    put_cell(&mut s, 0, 2, "hit");
    s.press(KeyCode::Char('/'));
    for ch in "hit".chars() {
        s.press(KeyCode::Char(ch));
    }
    s.press(KeyCode::Enter);
    assert_eq!(s.state.cursor_a1(), "C1");
    s.place_cursor(0, 0);
    press_digits(&mut s, "3");
    s.press(KeyCode::Char('n'));
    assert_eq!(s.state.cursor_a1(), "C1");
    s.render();
    assert!(
        s.buffer_text().contains("C1"),
        "3n must step once to C1:\n{}",
        s.buffer_text()
    );
    // 3u 復原報錯一次（空棧）後 j 單步。
    let mut u = Harness::new(80, 20);
    press_digits(&mut u, "3");
    u.press(KeyCode::Char('u'));
    u.render();
    assert!(
        compact(&u.buffer_text()).contains("無可復原"),
        "3u must report once:\n{}",
        u.buffer_text()
    );
    u.press(KeyCode::Char('j'));
    assert_eq!(u.state.cursor_a1(), "A2");
}

#[test]
fn pending_cleared_on_help_toggle_insert_cmdline() {
    // #32：開啟一覽、切換 Vim 開關、進入 Insert 與命令列時待定丟棄。
    // 29 + ? 開關後 j 單步。
    let mut h = Harness::new(80, 20);
    press_digits(&mut h, "29");
    h.press(KeyCode::Char('?'));
    assert_eq!(h.state.overlay().kind(), Some(OverlayKind::Help));
    h.press(KeyCode::Esc);
    assert_ne!(h.state.overlay().kind(), Some(OverlayKind::Help));
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.cursor_a1(), "A2");
    // 29 + 切換開關（關再開）後 j 單步。
    let mut v = Harness::new(80, 20);
    press_digits(&mut v, "29");
    v.press_with_mods(
        KeyCode::Char('o'),
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    );
    v.press_with_mods(
        KeyCode::Char('o'),
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    );
    v.render();
    assert!(
        v.buffer_text().contains("vim:on"),
        "must be back on:\n{}",
        v.buffer_text()
    );
    v.press(KeyCode::Char('j'));
    assert_eq!(v.state.cursor_a1(), "A2");
    // 29 + i 進 Insert 再取消後 j 單步。
    let mut ins = Harness::new(80, 20);
    press_digits(&mut ins, "29");
    ins.press(KeyCode::Char('i'));
    ins.press(KeyCode::Esc);
    ins.press(KeyCode::Char('j'));
    assert_eq!(ins.state.cursor_a1(), "A2");
    // 29 + : 進命令列再取消後 j 單步。
    let mut c = Harness::new(80, 20);
    press_digits(&mut c, "29");
    c.press(KeyCode::Char(':'));
    c.press(KeyCode::Esc);
    c.press(KeyCode::Char('j'));
    assert_eq!(c.state.cursor_a1(), "A2");
    // 29 + / 進搜尋再取消後 j 單步。
    let mut se = Harness::new(80, 20);
    press_digits(&mut se, "29");
    se.press(KeyCode::Char('/'));
    se.press(KeyCode::Esc);
    se.press(KeyCode::Char('j'));
    assert_eq!(se.state.cursor_a1(), "A2");
}

#[test]
fn unmapped_and_visual_range_insert_discard_pending_without_pollution() {
    // #32：無綁定鍵丟棄待定，不污染後續。
    let mut h = Harness::new(80, 20);
    press_digits(&mut h, "3");
    h.press(KeyCode::Char('q'));
    assert_eq!(h.state.cursor_a1(), "A1");
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.cursor_a1(), "A2");
    // Visual 下 3z（無綁定鍵）忽略本鍵但丟棄數字，後續 j 只走一格且選取為單步。
    let mut vv = Harness::new(80, 20);
    vv.press(KeyCode::Char('v'));
    press_digits(&mut vv, "3");
    vv.press(KeyCode::Char('z'));
    assert_eq!(vv.state.cursor_a1(), "A1");
    vv.press(KeyCode::Char('j'));
    assert_eq!(vv.state.cursor_a1(), "A2");
    assert_eq!(vv.state.selection_footprint().bounds(), (0, 0, 1, 0));
    vv.render();
    assert!(
        vv.buffer_text().contains("Sheet1!A1:A2"),
        "visual residue must be single step:\n{}",
        vv.buffer_text()
    );
    // #109 改寫：Visual 的 3i 走範圍編輯（單格退化為一般 Insert），
    // 數字前綴同樣丟棄；取消後 j 只走一格。
    let mut vi = Harness::new(80, 20);
    vi.press(KeyCode::Char('v'));
    press_digits(&mut vi, "3");
    vi.press(KeyCode::Char('i'));
    assert_eq!(vi.state.mode(), Mode::Insert);
    assert_eq!(
        vi.state.pending_count(),
        None,
        "range insert discards count"
    );
    vi.press(KeyCode::Esc);
    vi.press(KeyCode::Char('j'));
    assert_eq!(vi.state.cursor_a1(), "A2");
}

#[test]
fn visual_count_then_v_exits_selection_and_discards_count() {
    // #55：Visual 下 `3v` 退出選取並丟棄待定數字，後續 j 只走一格。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('v'));
    press_digits(&mut h, "3");
    h.press(KeyCode::Char('v'));
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.selection().anchor, None);
    assert_eq!(h.state.cursor_a1(), "A1");
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.cursor_a1(), "A2");
}

#[test]
fn visual_count_then_unmapped_key_discards_count_and_keeps_selection() {
    // #55：Visual 下 `3z` 忽略 z、丟棄待定數字，錨點保留且後續 j 單步。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('v'));
    press_digits(&mut h, "3");
    h.press(KeyCode::Char('z'));
    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(h.state.selection().anchor, Some((0, 0)));
    assert_eq!(h.state.cursor_a1(), "A1");
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.cursor_a1(), "A2");
    assert_eq!(h.state.selection_footprint().bounds(), (0, 0, 1, 0));
}

#[test]
fn help_documents_numeric_prefix_semantics() {
    // #32：一覽載明 N+hjkl、N+G、N+gg、N+w/b。
    let mut h = Harness::new(100, 80);
    h.press(KeyCode::Char('?'));
    assert_eq!(h.state.overlay().kind(), Some(OverlayKind::Help));
    h.render();
    let text = h.buffer_text();
    for want in ["N+hjkl", "N+G", "N+gg", "N+w/b"] {
        assert!(text.contains(want), "help must document {want}:\n{text}");
    }
}

#[test]
fn arrow_prefix_help_and_behavior_parity() {
    // Review fix 回歸鎖：方向鍵單步開關無關，但 N+ 重複須 Vim 開啟；
    // 一覽文案須同時反映兩者（key 保持 `方向鍵` 穩定）。
    let mut h = Harness::new(100, 80);
    h.press(KeyCode::Char('?'));
    assert_eq!(h.state.overlay().kind(), Some(OverlayKind::Help));
    h.render();
    let text = h.buffer_text();
    assert!(
        compact(&text).contains("方向鍵"),
        "help must keep 方向鍵 key:\n{text}"
    );
    assert!(
        compact(&text).contains("Vim開啟時"),
        "arrow help must clarify prefix needs vim on:\n{text}"
    );
    h.press(KeyCode::Esc);
    // Vim 開啟時 N+方向鍵重複 N 格（與 hjkl 同語義）。
    press_digits(&mut h, "3");
    h.press(KeyCode::Down);
    assert_eq!(h.state.cursor_a1(), "A4");
    // Vim 關閉時方向鍵仍單步，數字不累積。
    let mut off = Harness::new(80, 20);
    off.state.set_vim(false);
    press_digits(&mut off, "3");
    off.press(KeyCode::Down);
    assert_eq!(off.state.cursor_a1(), "A2");
}

#[test]
fn pending_display_vanishes_after_discard_without_status_conflict() {
    // #32：待定顯示執行或清除後消失，與既有狀態訊息不衝突。
    let mut h = Harness::new(80, 20);
    press_digits(&mut h, "3");
    h.render();
    assert!(
        status_text(&h).contains('3'),
        "status must show pending 3:\n{}",
        h.buffer_text()
    );
    // 3y 捨棄後：待定消失，複製訊息仍在。
    h.press(KeyCode::Char('y'));
    h.render();
    let st = status_text(&h);
    assert!(
        compact(&st).contains("已複製"),
        "status must keep copy message:\n{}",
        h.buffer_text()
    );
    assert!(
        !st.contains(" 3 ") && !st.contains(" 3\n"),
        "pending 3 must vanish after discard:\n{}",
        h.buffer_text()
    );
    // 待定 + Esc 清除後消失且 j 單步。
    press_digits(&mut h, "29");
    h.render();
    assert!(status_text(&h).contains("29"));
    h.press(KeyCode::Esc);
    h.render();
    assert!(
        !status_text(&h).contains("29"),
        "pending must vanish after Esc:\n{}",
        h.buffer_text()
    );
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.cursor_a1(), "A2");
}

#[test]
fn g29g_consumes_the_pending_key() {
    // #134：`gg` 之後 pending key 必須消失，否則下一個 `t` 會被當成 `gt`。
    let mut h = Harness::new(80, 20);
    let _ = h.state.add_sheet("S2");
    assert_eq!(h.state.active_sheet(), 1);
    h.press(KeyCode::Char('g'));
    press_digits(&mut h, "29");
    h.press(KeyCode::Char('g'));
    assert_eq!(h.state.cursor_a1(), "A29");
    assert_eq!(h.state.pending_key(), None);
    h.press(KeyCode::Char('t'));
    assert_eq!(h.state.active_sheet(), 1, "consumed g must not pair with t");
}

#[test]
fn visual_prefix_then_escape_and_ctrl_c_discard_the_count() {
    // #134／#202：Visual 的 Esc／Ctrl-C 是輸入接縫，前綴必須結束。Esc 一次
    // 一件事（先清前綴、再退 Visual），Ctrl-C 仍一次做完兩件。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('v'));
    press_digits(&mut h, "3");
    h.press(KeyCode::Esc);
    assert_eq!(
        h.state.mode(),
        Mode::Visual,
        "the first Esc only clears the count"
    );
    assert_eq!(h.state.pending_count(), None);
    h.press(KeyCode::Esc);
    assert_eq!(h.state.mode(), Mode::Normal);
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.cursor_a1(), "A2");

    let mut c = Harness::new(80, 20);
    c.press(KeyCode::Char('v'));
    press_digits(&mut c, "3");
    c.press_with_mods(KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert_eq!(c.state.mode(), Mode::Normal);
    assert_eq!(c.state.pending_count(), None);
    c.press(KeyCode::Char('j'));
    assert_eq!(c.state.cursor_a1(), "A2");
}
