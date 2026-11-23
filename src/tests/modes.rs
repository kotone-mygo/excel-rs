//! Visual／剪貼簿、視覺貼上填滿、vim 切換與 :set。
//!
//! #131 從 `src/tests.rs` 依區域拆出；行為與介面不變。

use crossterm::event::{KeyCode, KeyModifiers};

use crate::config::Config;
use crate::model::MAX_ROWS;

use crate::test_support::*;
use crate::ui::OverlayKind;
use crate::vim::Mode;

// ---- :set vim／mouse ----

#[test]
fn colon_set_vim_switches_with_status_and_rejects_bad_arg() {
    let mut h = Harness::new(80, 20);
    assert!(h.state.vim_enabled());
    assert!(!type_cmd(&mut h, "set vim off"));
    assert!(!h.state.vim_enabled());
    assert_eq!(h.state.mode(), Mode::Normal);
    assert!(h.state.status().is_some_and(|s| s.contains('關')));
    // 關閉後 `:` 仍可進（重開逃生口）。
    assert!(!type_cmd(&mut h, "set vim on"));
    assert!(h.state.vim_enabled());
    // 壞參數：報錯不切。
    assert!(!type_cmd(&mut h, "set vim foo"));
    assert!(h.state.status().is_some_and(|s| s.contains("用法")));
    assert!(h.state.vim_enabled());
    // 未知命令：報錯回 Normal。
    assert!(!type_cmd(&mut h, "zzz"));
    assert!(h.state.status().is_some_and(|s| s.contains("未知")));
    assert_eq!(h.state.mode(), Mode::Normal);
}

#[test]
fn mouse_defaults_on_and_colon_set_toggles_named_query() {
    // #104：滑鼠預設開啟；`:set mouse on|off` 改具名查詢並在狀態列明示。
    let mut h = Harness::new(80, 20);
    assert!(h.state.mouse_enabled(), "mouse must default on");
    assert!(!type_cmd(&mut h, "set mouse off"));
    assert!(!h.state.mouse_enabled());
    assert_eq!(h.state.mode(), Mode::Normal);
    assert!(
        h.state.status().is_some_and(|s| s.contains('關')),
        "status must show mouse off, got: {:?}",
        h.state.status()
    );
    assert!(!type_cmd(&mut h, "set mouse on"));
    assert!(h.state.mouse_enabled());
    assert!(
        h.state.status().is_some_and(|s| s.contains('開')),
        "status must show mouse on, got: {:?}",
        h.state.status()
    );
}

#[test]
fn colon_set_usage_error_names_vim_and_mouse() {
    // #104：`:set` 用法錯誤同時列出兩種設定，不靜默接受未知子命令。
    let mut h = Harness::new(80, 20);
    assert!(!type_cmd(&mut h, "set mouse foo"));
    let msg = h.state.status().unwrap_or_default().to_string();
    assert!(
        msg.contains("vim") && msg.contains("mouse"),
        ":set usage must name vim and mouse, got: {msg}"
    );
    assert_eq!(h.state.mode(), Mode::Normal);
    // 壞參數不改狀態。
    assert!(h.state.mouse_enabled());
    assert!(h.state.vim_enabled());
}

#[test]
fn colon_help_mentions_mouse_setting() {
    // #104／#199：`:help` 開的一覽列出 `:set mouse`，且 `:set vim` 不消失。
    let mut h = Harness::help_overlay();
    assert!(!type_cmd(&mut h, "help"));
    assert_eq!(h.state.overlay().kind(), Some(OverlayKind::Help));
    assert_eq!(h.state.status(), None);
    h.render();
    let text = compact(&h.buffer_text());
    for want in [":setmouse", ":setvim", "滑鼠開關", "Vim開關"] {
        assert!(
            text.contains(want),
            ":help must mention {want}:\n{}",
            h.buffer_text()
        );
    }
}
#[test]
fn appstate_new_respects_disabled_mouse_config() {
    // #104：`[mouse] enabled = false` 讓啟動就沒有擷取（具名查詢可觀察）。
    let config = Config {
        mouse: crate::config::MouseConfig { enabled: false },
        ..Config::default()
    };
    let mut h = Harness::with_config(80, 20, &config);
    assert!(
        !h.state.mouse_enabled(),
        "config disabled mouse must start off"
    );
    // 其餘設定不受影響，執行中仍可 `:set mouse on` 交回來。
    assert!(h.state.vim_enabled());
    assert!(!type_cmd(&mut h, "set mouse on"));
    assert!(h.state.mouse_enabled());
}

// ---- 視覺模式與剪貼簿（y／d／p） ----

#[test]
fn visual_enter_expand_and_esc_resets() {
    use crate::vim::Mode;
    let mut h = Harness::new(80, 20);
    assert_eq!(h.state.mode(), Mode::Normal);
    h.press(KeyCode::Char('v'));
    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(h.state.selection().anchor, Some((0, 0)));
    h.press(KeyCode::Char('l'));
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.cursor(), (1, 1));
    assert_eq!(h.state.selection_footprint().bounds(), (0, 0, 1, 1));
    assert_eq!(h.state.selection().normalized_bounds(), (0, 0, 1, 1));
    h.render();
    let text = h.buffer_text();
    assert!(text.contains("[V]"), "must show Visual:\n{text}");
    assert!(
        text.contains("A1:B2"),
        "status must show range A1:B2, got:\n{text}"
    );
    // Esc 回 Normal 且錨點清除。
    h.press(KeyCode::Esc);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.selection().anchor, None);
    assert_eq!(h.state.selection_footprint().bounds(), (1, 1, 1, 1));
}

#[test]
fn second_v_in_visual_exits_selection() {
    // #55：Visual 下再按 v 退出選取：模式回 Normal、錨點清除。
    let mut h = Harness::new(80, 20);
    assert!(!h.press(KeyCode::Char('v')));
    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(h.state.selection().anchor, Some((0, 0)));
    assert!(!h.press(KeyCode::Char('v')), "second v must not leave app");
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.selection().anchor, None);
}

#[test]
fn visual_q_exits_selection_without_leaving_app() {
    // #55：Visual 下 q 只退出選取並回報不離開；後續 j 單步（無殘留前綴）。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('l'));
    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(h.state.selection().anchor, Some((0, 0)));
    assert!(!h.press(KeyCode::Char('q')), "visual q must not leave app");
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.selection().anchor, None);
    assert_eq!(h.state.cursor_a1(), "B1");
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.cursor_a1(), "B2");
    assert_eq!(h.state.selection_footprint().bounds(), (1, 1, 1, 1));
}

#[test]
fn visual_ctrl_c_exits_selection_without_leaving_app() {
    // #55：Visual 下 Ctrl-C 退出選取且不離開。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('l'));
    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(h.state.selection().anchor, Some((0, 0)));
    let leave = h.press_with_mods(KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert!(!leave, "visual Ctrl-C must not leave app");
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.selection().anchor, None);
    assert_eq!(h.state.cursor_a1(), "B1");
}

#[test]
fn yank_paste_block_shifts_values_and_formula_refs() {
    // harness：框選→複製→貼上，值與公式參照偏移正確（#14 主驗收）。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "1");
    put_cell(&mut h, 0, 1, "=A1");
    put_cell(&mut h, 1, 0, "2");
    put_cell(&mut h, 1, 1, "=A2");
    // v 框 A1:B2。
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('l'));
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.selection_footprint().bounds(), (0, 0, 1, 1));
    h.press(KeyCode::Char('y'));
    // 複製後復位 Normal 無殘留。
    assert_eq!(h.state.mode(), crate::vim::Mode::Normal);
    assert_eq!(h.state.selection().anchor, None);
    assert!(h.state.clipboard().is_some());
    // 移到 C3 貼上（delta +2,+2）。
    h.place_cursor(2, 2);
    h.press(KeyCode::Char('p'));
    assert_eq!(h.state.cell_text(2, 2), "1");
    assert_eq!(h.state.cell_text(3, 2), "2");
    // 公式偏移：C3 格為 =C3？驗原文（B1(=A1)→D2(=C2)? 算 delta）。
    // 來源左上 A1(0,0) → 貼上左上 C3(2,2)，delta (2,2)：
    // B1(=A1)→D3(=C3)，B2(=A2)→D4(=C4)。
    assert_eq!(h.state.formula_text(2, 3).unwrap(), "=C3");
    assert_eq!(h.state.formula_text(3, 3).unwrap(), "=C4");
    // 貼上的公式由提交接縫的差分種子重算（不再有格旗標）。
    assert_eq!(h.state.cell_text(2, 3), "1");
    assert_eq!(h.state.cell_text(3, 3), "2");
    // 貼後仍 Normal 無錨點，剪貼簿保留可連貼。
    assert_eq!(h.state.selection().anchor, None);
    assert!(h.state.clipboard().is_some());
    h.render();
    let text = h.buffer_text();
    assert!(text.contains("1"), "pasted value must render:\n{text}");
}

#[test]
fn paste_unparseable_formula_keeps_text_and_warns_skipped() {
    // 語法外公式貼上後原文不變，並與結構調整共用 skipped 警示。
    let mut h = Harness::new(120, 20);
    put_cell(&mut h, 0, 0, "=SUMIF(A:A,A1,B:B)");
    h.press(KeyCode::Char('y'));
    h.place_cursor(2, 1);
    h.press(KeyCode::Char('p'));
    assert_eq!(
        h.state.formula_text(2, 1).expect("pasted formula"),
        "=SUMIF(A:A,A1,B:B)",
        "語法外公式原文不得被手寫 lexer 改寫"
    );
    let msg = h.state.status().unwrap_or_default().to_string();
    assert!(
        msg.contains("已貼上 1 格") && msg.contains("1 條公式無法解析"),
        "狀態列須帶 skipped 尾註，實得 {msg}"
    );
    h.render();
    let text = h.buffer_text();
    assert!(
        compact(&text).contains(&compact(&msg)),
        "狀態列渲染須看見尾註:\n{text}"
    );
}

#[test]
fn paste_reference_out_of_grid_becomes_bare_ref() {
    // 從 B1 貼到 A1（delta 0,-1）：=A1 的左移越界成裸 #REF!。
    let mut h = Harness::new(120, 20);
    put_cell(&mut h, 0, 1, "=A1");
    h.place_cursor(h.state.cursor().0, 1);
    h.press(KeyCode::Char('y'));
    h.place_cursor(h.state.cursor().0, 0);
    h.press(KeyCode::Char('p'));
    assert_eq!(
        h.state.formula_text(0, 0).expect("pasted formula"),
        "=#REF!",
        "越界參照須成裸 #REF!，不得留下表前綴"
    );
    assert_eq!(h.state.cell_text(0, 0), "#REF!");
    let msg = h.state.status().unwrap_or_default().to_string();
    assert!(
        msg.contains("已貼上 1 格") && !msg.contains("無法解析"),
        "合法公式不該警告，實得 {msg}"
    );
}

#[test]
fn paste_recalcs_dependent_formula_from_diff() {
    // 既有公式指著貼上目標：陳舊由差分得出，重算閉包帶上依賴公式。
    let mut h = Harness::new(120, 20);
    put_cell(&mut h, 4, 0, "=C3+10");
    h.recalc_for_test();
    assert_eq!(h.state.cell_text(4, 0), "10");
    put_cell(&mut h, 0, 0, "1");
    h.state.yank();
    h.place_cursor(2, 2);
    let pasted = h.state.paste();
    assert_eq!(h.state.cell_text(2, 2), "1");
    assert_eq!(h.state.cell_text(4, 0), "11", "被貼上位址的依賴公式須重算");
    assert!(pasted.pushed, "貼上非空內容是真變更");
    assert!(
        pasted.evaluated >= 1,
        "差分種子須觸發依賴公式重算，實得 {}",
        pasted.evaluated
    );
}

#[test]
fn cut_clears_source_and_paste_keeps_clipboard() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "x");
    put_cell(&mut h, 0, 1, "y");
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('l'));
    h.press(KeyCode::Char('d'));
    // 來源清空。
    assert_eq!(h.state.cell_text(0, 0), "");
    assert_eq!(h.state.cell_text(0, 1), "");
    assert_eq!(h.state.mode(), crate::vim::Mode::Normal);
    assert_eq!(h.state.selection().anchor, None);
    // 貼到次列。
    h.place_cursor(1, 0);
    h.press(KeyCode::Char('p'));
    assert_eq!(h.state.cell_text(1, 0), "x");
    assert_eq!(h.state.cell_text(1, 1), "y");
}

#[test]
fn single_cell_yank_cut_paste_without_visual() {
    // Normal 下 y/d/p 對單格生效。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "solo");
    h.press(KeyCode::Char('y'));
    assert!(h.state.clipboard().is_some());
    h.place_cursor(h.state.cursor().0, 2);
    h.press(KeyCode::Char('p'));
    assert_eq!(h.state.cell_text(0, 2), "solo");
    // d 剪下單格。
    h.place_cursor(0, 2);
    h.press(KeyCode::Char('d'));
    assert_eq!(h.state.cell_text(0, 2), "");
    h.place_cursor(h.state.cursor().0, 3);
    h.press(KeyCode::Char('p'));
    assert_eq!(h.state.cell_text(0, 3), "solo");
}

#[test]
fn whole_column_yank_to_last_row_copies_with_full_geometry() {
    // #119：v + 1048576G 選整欄到最後一列，y 完成並回報完整選取尺寸；
    // 剪貼簿只存已用格（稀疏結構由 model 單元測試釘住）。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "top");
    put_cell(&mut h, 700_000, 0, "middle");
    put_cell(&mut h, MAX_ROWS - 1, 0, "bottom");
    put_cell(&mut h, 1, 1, "neighbour");
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('v'));
    press_digits(&mut h, "1048576");
    h.press(KeyCode::Char('G'));
    assert_eq!(
        h.state.selection_footprint().bounds(),
        (0, 0, MAX_ROWS - 1, 0)
    );

    h.press(KeyCode::Char('y'));

    assert_eq!(h.state.status(), Some("已複製 1048576x1"));
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.selection().anchor, None);
    let clip = h.state.clipboard().expect("y must fill the clipboard");
    assert_eq!(
        (clip.rows, clip.cols),
        (MAX_ROWS, 1),
        "copy geometry is the whole selection, not just the used rows"
    );
    assert_eq!(h.state.undo_depth(), 0, "yank records no history");
    assert_eq!(h.state.cell_text(1, 1), "neighbour", "yank writes nothing");
}

#[test]
fn whole_column_cut_clears_only_used_cells_to_last_row() {
    // #119：整欄 d 只清矩形內的已用格，矩形外不動；剪貼簿保留完整幾何，
    // 狀態與 undo 標籤回報完整選取尺寸。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "top");
    put_cell(&mut h, 700_000, 0, "middle");
    put_cell(&mut h, MAX_ROWS - 1, 0, "bottom");
    put_cell(&mut h, 0, 1, "keep-top");
    put_cell(&mut h, MAX_ROWS - 1, 1, "keep-bottom");
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('v'));
    press_digits(&mut h, "1048576");
    h.press(KeyCode::Char('G'));
    assert_eq!(
        h.state.selection_footprint().bounds(),
        (0, 0, MAX_ROWS - 1, 0)
    );

    h.press(KeyCode::Char('d'));

    assert_eq!(h.state.status(), Some("已剪下 1048576x1"));
    assert_eq!(h.state.last_undo_label(), Some("剪下 1048576x1"));
    assert_eq!(h.state.undo_depth(), 1, "the whole cut is one commit");
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.selection().anchor, None);
    assert_eq!(h.state.cell_text(0, 0), "", "used cell at the top cleared");
    assert_eq!(h.state.cell_text(700_000, 0), "", "used cell cleared");
    assert_eq!(
        h.state.cell_text(MAX_ROWS - 1, 0),
        "",
        "used cell at the last row cleared"
    );
    assert_eq!(
        h.state.cell_text(0, 1),
        "keep-top",
        "cells outside the cut rectangle stay"
    );
    assert_eq!(
        h.state.cell_text(MAX_ROWS - 1, 1),
        "keep-bottom",
        "cells outside the cut rectangle stay at the last row"
    );
    let clip = h.state.clipboard().expect("cut must fill the clipboard");
    assert_eq!(
        (clip.rows, clip.cols),
        (MAX_ROWS, 1),
        "cut geometry is the whole selection"
    );
    h.render();
    assert!(
        compact(&h.buffer_text()).contains(&compact("已剪下 1048576x1")),
        "status line must show the cut completion:\n{}",
        h.buffer_text()
    );
}

// ---- 視覺貼上填滿選取（#100） ----

#[test]
fn visual_paste_fills_selection_from_single_cell_clipboard() {
    // #101：Visual 的 `p` 以正規化選取為貼上區域。1x1 剪貼簿填滿 3x2 選取，
    // 游標刻意停在右下角；貼上從選取左上開始，整次填滿一筆提交後退選取。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "x");
    h.press(KeyCode::Char('y'));
    h.place_cursor(2, 3);
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('l'));
    h.press(KeyCode::Char('j'));
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.selection_footprint().bounds(), (2, 3, 4, 4));
    assert_eq!(
        h.state.cursor(),
        (4, 4),
        "action cell is the bottom-right corner"
    );

    h.press(KeyCode::Char('p'));

    for row in 2..=4 {
        for col in 3..=4 {
            assert_eq!(
                h.state.cell_text(row, col),
                "x",
                "cell ({row},{col}) must be filled"
            );
        }
    }
    assert_eq!(
        h.state.mode(),
        Mode::Normal,
        "successful paste leaves Visual"
    );
    assert_eq!(h.state.selection().anchor, None);
    assert_eq!(
        h.state.cursor(),
        (4, 4),
        "paste must not move the cell cursor"
    );
    assert_eq!(h.state.status(), Some("已貼上 6 格"));
    assert_eq!(h.state.undo_depth(), 1, "the whole fill is one commit");
    assert_eq!(h.state.last_undo_label(), Some("貼上 6 格"));
    h.render();
    assert!(
        compact(&h.buffer_text()).contains(&compact("已貼上 6 格")),
        "status line must show the fill count:\n{}",
        h.buffer_text()
    );

    // 一次 `u` 還原整次填滿（不是六筆）。
    h.press(KeyCode::Char('u'));
    for row in 2..=4 {
        for col in 3..=4 {
            assert_eq!(
                h.state.cell_text(row, col),
                "",
                "one undo must revert the whole fill at ({row},{col})"
            );
        }
    }
}

#[test]
fn visual_paste_same_size_stays_inside_selection() {
    // #101 尺寸表：同尺寸 2x2 貼進 2x2 選取只寫那四格，選取外的格不動。
    let mut h = Harness::new(80, 20);
    clipboard_2x2(&mut h);
    put_cell(&mut h, 5, 5, "keep");
    put_cell(&mut h, 6, 4, "keep");
    put_cell(&mut h, 6, 5, "keep");
    select_rect(&mut h, 4, 3, 5, 4);

    h.press(KeyCode::Char('p'));

    assert_eq!(h.state.cell_text(4, 3), "1");
    assert_eq!(h.state.cell_text(4, 4), "1");
    assert_eq!(h.state.cell_text(5, 3), "2");
    assert_eq!(h.state.cell_text(5, 4), "2");
    assert_eq!(h.state.formula_text(4, 4).unwrap(), "=D5");
    assert_eq!(h.state.formula_text(5, 4).unwrap(), "=D6");
    for (row, col) in [(4, 2), (4, 5), (3, 3), (6, 3)] {
        assert_eq!(
            h.state.cell_text(row, col),
            "",
            "selection outside ({row},{col}) must stay untouched"
        );
    }
    for (row, col) in [(5, 5), (6, 4), (6, 5)] {
        assert_eq!(
            h.state.cell_text(row, col),
            "keep",
            "pre-existing cell outside the selection ({row},{col}) must not change"
        );
    }
    assert_eq!(h.state.status(), Some("已貼上 4 格"));
    assert_eq!(h.state.last_undo_label(), Some("貼上 4 格"));
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(
        h.state.cursor(),
        (5, 4),
        "cell cursor stays on the action cell"
    );
}

#[test]
fn visual_paste_repeats_blocks_with_per_block_formula_shift() {
    // #101：2x2 剪貼簿貼進 4x4 選取＝四塊；每塊公式依「塊左上 − 來源左上」
    // 各自位移，不是共用同一個位移量。
    let mut h = Harness::new(80, 20);
    clipboard_2x2(&mut h);
    select_rect(&mut h, 4, 3, 7, 6);

    h.press(KeyCode::Char('p'));

    assert_eq!(h.state.formula_text(4, 4).unwrap(), "=D5", "block (4,3)");
    assert_eq!(h.state.formula_text(4, 6).unwrap(), "=F5", "block (4,5)");
    assert_eq!(h.state.formula_text(6, 4).unwrap(), "=D7", "block (6,3)");
    assert_eq!(h.state.formula_text(6, 6).unwrap(), "=F7", "block (6,5)");
    for (row, col) in [(4, 4), (4, 6), (6, 4), (6, 6)] {
        assert_eq!(
            h.state.cell_text(row, col),
            "1",
            "relative formula ({row},{col}) must evaluate against its own block"
        );
    }
    for (row, col) in [(4, 3), (4, 5), (6, 3), (6, 5)] {
        assert_eq!(h.state.cell_text(row, col), "1", "each block starts with 1");
    }
    assert_eq!(h.state.status(), Some("已貼上 16 格"));
    assert_eq!(h.state.undo_depth(), 1, "four blocks are one commit");
    assert_eq!(h.state.last_undo_label(), Some("貼上 16 格"));
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor(), (7, 6));
}

#[test]
fn visual_paste_expands_smaller_axis_and_repeats_other() {
    // #101：2x2 剪貼簿貼進 1x4 選取＝列擴張、欄重複，寫出 2x4（兩軸獨立）。
    let mut h = Harness::new(80, 20);
    clipboard_2x2(&mut h);
    select_rect(&mut h, 4, 3, 4, 6);

    h.press(KeyCode::Char('p'));

    assert_eq!(h.state.cell_text(4, 3), "1");
    assert_eq!(h.state.cell_text(4, 4), "1");
    assert_eq!(h.state.cell_text(4, 5), "1");
    assert_eq!(h.state.cell_text(4, 6), "1");
    assert_eq!(h.state.cell_text(5, 3), "2");
    assert_eq!(h.state.cell_text(5, 4), "2");
    assert_eq!(h.state.cell_text(5, 5), "2");
    assert_eq!(h.state.cell_text(5, 6), "2");
    assert_eq!(
        h.state.formula_text(4, 4).unwrap(),
        "=D5",
        "expanded row block"
    );
    assert_eq!(
        h.state.formula_text(4, 6).unwrap(),
        "=F5",
        "repeated column block"
    );
    assert_eq!(
        h.state.cell_text(6, 3),
        "",
        "expansion stops at the clip height"
    );
    assert_eq!(h.state.status(), Some("已貼上 8 格"));
    assert_eq!(h.state.last_undo_label(), Some("貼上 8 格"));
    assert_eq!(h.state.cursor(), (4, 6));
}

#[test]
fn visual_paste_single_cell_selection_expands_whole_block() {
    // #101：1x1 選取貼 2x2 → 整塊貼出（今天的「點一格再貼」不變）。
    let mut h = Harness::new(80, 20);
    clipboard_2x2(&mut h);
    select_rect(&mut h, 4, 3, 4, 3);

    h.press(KeyCode::Char('p'));

    assert_eq!(h.state.cell_text(4, 3), "1");
    assert_eq!(h.state.cell_text(4, 4), "1");
    assert_eq!(h.state.cell_text(5, 3), "2");
    assert_eq!(h.state.cell_text(5, 4), "2");
    assert_eq!(h.state.status(), Some("已貼上 4 格"));
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(
        h.state.cursor(),
        (4, 3),
        "single-cell selection keeps the cursor"
    );
}

#[test]
fn visual_paste_size_mismatch_keeps_visual_and_writes_nothing() {
    // #101：選取較大但不成倍數 → 不寫入、不入歷史、不動未存檔，保留 Visual。
    // #100 review：從乾淨文件起算（未存檔 false、undo 深度 0），才能抓出假的
    // dirty 標記；活頁簿快照前後相等釘住「什麼都沒寫」。
    let mut h = Harness::new(80, 20);
    clipboard_2x2(&mut h);
    assert_eq!(h.state.undo_depth(), 0);
    assert!(
        !h.state.is_dirty(),
        "fixture must start on a clean document"
    );
    select_rect(&mut h, 4, 3, 6, 4);
    let before = h.state.workbook_snapshot();

    h.press(KeyCode::Char('p'));

    assert_eq!(h.state.status(), Some("選取 3x2 與剪貼簿 2x2 不成倍數"));
    assert_eq!(h.state.mode(), Mode::Visual, "size error must keep Visual");
    assert_eq!(h.state.selection().anchor, Some((4, 3)));
    assert_eq!(h.state.selection_footprint().bounds(), (4, 3, 6, 4));
    assert_eq!(h.state.cursor(), (6, 4), "cursor must not move");
    assert_eq!(h.state.undo_depth(), 0, "failed paste pushes no history");
    assert_eq!(h.state.last_undo_label(), None);
    assert!(
        !h.state.is_dirty(),
        "failed paste must not mark the document dirty"
    );
    assert_eq!(
        h.state.workbook_snapshot(),
        before,
        "failed paste must leave the whole workbook untouched"
    );
    assert_eq!(h.state.cell_text(4, 3), "", "failed paste writes nothing");
    assert_eq!(h.state.cell_text(5, 4), "");
    assert_eq!(h.state.cell_text(6, 4), "");
}

#[test]
fn visual_paste_empty_clipboard_cells_overwrite_targets() {
    // #101：剪貼簿的空格照樣覆蓋目標並計入 N（沒有 Skip Blanks）。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "x");
    select_rect(&mut h, 0, 0, 0, 1);
    h.press(KeyCode::Char('y'));
    put_cell(&mut h, 4, 3, "old1");
    put_cell(&mut h, 4, 4, "old2");
    select_rect(&mut h, 4, 3, 4, 4);

    h.press(KeyCode::Char('p'));

    assert_eq!(h.state.cell_text(4, 3), "x");
    assert_eq!(
        h.state.cell_text(4, 4),
        "",
        "empty clipboard cell must clear the target"
    );
    assert_eq!(h.state.status(), Some("已貼上 2 格"));
    assert_eq!(h.state.last_undo_label(), Some("貼上 2 格"));
}

#[test]
fn visual_paste_at_grid_edge_counts_only_landed_cells() {
    // #101：貼到 grid 邊界時超界格跳過，狀態 N 只算實際落格。
    let mut h = Harness::new(80, 20);
    clipboard_2x2(&mut h);
    h.place_cursor(MAX_ROWS - 1, 0);
    h.press(KeyCode::Char('v')); // 1x1 selection at the last row

    h.press(KeyCode::Char('p'));

    assert_eq!(h.state.cell_text(MAX_ROWS - 1, 0), "1");
    assert_eq!(h.state.cell_text(MAX_ROWS - 1, 1), "1");
    assert_eq!(
        h.state.status(),
        Some("已貼上 2 格"),
        "only the clipped-in cells count"
    );
    assert_eq!(h.state.last_undo_label(), Some("貼上 2 格"));
    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(h.state.mode(), Mode::Normal);
}

#[test]
fn visual_paste_identical_target_is_not_history() {
    // #101：目標內容已是同樣內容時填滿不進歷史（no-op 不污染 undo）。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "same");
    h.press(KeyCode::Char('y'));
    h.press(KeyCode::Char('v'));

    h.press(KeyCode::Char('p'));

    assert_eq!(h.state.cell_text(0, 0), "same");
    assert_eq!(
        h.state.undo_depth(),
        0,
        "identical content must not push history"
    );
    assert_eq!(h.state.last_undo_label(), None);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.status(), Some("已貼上 1 格"));
    assert!(!h.state.is_dirty());
}

#[test]
fn visual_fill_from_single_formula_shifts_each_cell() {
    // #101：1x1 剪貼簿的公式填滿選取時逐格位移；`$` 分量不動。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 1, 1, "=A1");
    h.place_cursor(1, 1);
    h.press(KeyCode::Char('y'));
    select_rect(&mut h, 2, 3, 4, 4);

    h.press(KeyCode::Char('p'));

    for (row, col, want) in [
        (2, 3, "=C2"),
        (2, 4, "=D2"),
        (3, 3, "=C3"),
        (3, 4, "=D3"),
        (4, 3, "=C4"),
        (4, 4, "=D4"),
    ] {
        assert_eq!(
            h.state.formula_text(row, col).unwrap(),
            want,
            "formula at ({row},{col}) must shift by its own block offset"
        );
    }
    assert_eq!(h.state.status(), Some("已貼上 6 格"));

    // 絕對公式：填滿時每格原文維持 =$A$1。
    put_cell(&mut h, 1, 1, "=$A$1");
    h.place_cursor(1, 1);
    h.press(KeyCode::Char('y'));
    select_rect(&mut h, 2, 3, 3, 4);
    h.press(KeyCode::Char('p'));
    for row in 2..=3 {
        for col in 3..=4 {
            assert_eq!(h.state.formula_text(row, col).unwrap(), "=$A$1");
        }
    }
    assert_eq!(h.state.status(), Some("已貼上 4 格"));
}

#[test]
fn visual_paste_with_empty_clipboard_exits_visual() {
    // #101：空剪貼簿維持既有提示，成功收尾之外的例外是退選取回 Normal。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('l'));

    h.press(KeyCode::Char('p'));

    assert_eq!(h.state.status(), Some("剪貼簿為空"));
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.selection().anchor, None);
    assert_eq!(h.state.cursor(), (0, 1));
    assert_eq!(h.state.undo_depth(), 0);
}

// ---- vim 切換 ----

#[test]
fn ctrl_alt_o_toggles_vim_and_flips_key_semantics_with_fallback() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let both = KeyModifiers::CONTROL | KeyModifiers::ALT;
    let mut h = Harness::new(80, 20);
    assert!(h.state.vim_enabled());

    // vim 開：hjkl 動，Enter 無 modal 動作。
    h.press(KeyCode::Char('l'));
    assert_eq!(h.state.cursor(), (0, 1));
    h.press(KeyCode::Enter);
    assert_eq!(h.state.mode(), crate::vim::Mode::Normal);

    // Ctrl-Alt-O 關閉（不離開主迴圈）。
    let quit = h.press_with_mods(KeyCode::Char('o'), both);
    assert!(!quit);
    assert!(!h.state.vim_enabled());
    assert!(h.state.status().is_some_and(|s| s.contains('關')));
    h.render();
    let off_text = h.buffer_text();
    assert!(
        off_text.contains("vim:off"),
        "status must show vim:off:\n{off_text}"
    );

    // 關閉後整組翻轉：vim 鍵一律無動作。
    let (r, c) = h.state.cursor();
    for code in [
        KeyCode::Char('h'),
        KeyCode::Char('j'),
        KeyCode::Char('k'),
        KeyCode::Char('l'),
        KeyCode::Char('g'),
        KeyCode::Char('G'),
        KeyCode::Char('0'),
        KeyCode::Char('$'),
        KeyCode::Char('w'),
        KeyCode::Char('b'),
        KeyCode::Char('i'),
        KeyCode::Char('a'),
        KeyCode::Char('v'),
        KeyCode::Char('n'),
        KeyCode::Char('/'),
        KeyCode::Char('中'),
    ] {
        h.press(code);
    }
    assert_eq!(h.state.cursor(), (r, c));
    assert_eq!(h.state.mode(), crate::vim::Mode::Normal);

    // fallback 路徑：方向鍵仍動、Enter 進編輯、Esc 確認停留。
    h.press(KeyCode::Right);
    assert_eq!(h.state.cursor(), (r, c + 1));
    h.press(KeyCode::Enter);
    assert_eq!(h.state.mode(), crate::vim::Mode::Insert);
    h.press(KeyCode::Esc);
    assert_eq!(h.state.mode(), crate::vim::Mode::Normal);
    assert_eq!(h.state.cursor(), (r, c + 1));

    // Ctrl-Alt-O 重開：語義翻回。
    h.press_with_mods(KeyCode::Char('o'), both);
    assert!(h.state.vim_enabled());
    assert!(h.state.status().is_some_and(|s| s.contains('開')));
    h.press(KeyCode::Char('h'));
    assert_eq!(h.state.cursor(), (r, c));
    h.render();
    let on_text = h.buffer_text();
    assert!(
        on_text.contains("vim:on"),
        "status must show vim:on:\n{on_text}"
    );
    // Visual 中關閉：退回 Normal 無殘留（無 modal 保證）。
    h.press(KeyCode::Char('v'));
    assert_eq!(h.state.mode(), crate::vim::Mode::Visual);
    h.press_with_mods(KeyCode::Char('o'), both);
    assert!(!h.state.vim_enabled());
    assert_eq!(h.state.mode(), crate::vim::Mode::Normal);
    assert_eq!(h.state.selection().anchor, None);
}
