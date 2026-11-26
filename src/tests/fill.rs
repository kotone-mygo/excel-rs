//! 填滿（#194）：Visual `f` 與 `:fill` 的行為測試。
//!
//! 只斷言外部行為：腳本化按鍵 → 格值／公式、狀態列、模式、選取、undo 深度與
//! 標籤。規劃細節（種子矩陣、步長、曆法）在 `src/fill.rs` 與 `src/model.rs`
//! 的純函式測試裡。

use crossterm::event::KeyCode;

use crate::model::{Cell, CellStyle, Value};
use crate::test_support::{
    Harness, compact, left_click, left_drag, left_up, put_cell, screen_cell, select_rect, type_cmd,
};
use crate::ui::OverlayKind;
use crate::vim::Mode;

// ---- 填滿：數字、日期與公式數列（#194） ----

#[test]
fn visual_f_fills_a_number_series_down_in_one_commit() {
    // US1、US18、US20：A1=1、A2=2，框 A1:A10 按 `f` 得到 3..10；整次一筆
    // 提交、一次 `u` 全還原，成功後退 Visual、格游標不動。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "1");
    put_cell(&mut h, 1, 0, "2");
    select_rect(&mut h, 0, 0, 9, 0);

    h.press(KeyCode::Char('f'));

    for row in 2..10 {
        assert_eq!(
            h.state.cell_text(row, 0),
            (row + 1).to_string(),
            "row {} must continue the series",
            row + 1
        );
    }
    assert_eq!(
        h.state.mode(),
        Mode::Normal,
        "a successful fill leaves Visual"
    );
    assert_eq!(h.state.selection().anchor, None);
    assert_eq!(
        h.state.cursor(),
        (9, 0),
        "fill must not move the cell cursor"
    );
    assert_eq!(h.state.status(), Some("已填滿 8 格"));
    assert_eq!(h.state.undo_depth(), 1, "the whole fill is one commit");
    assert_eq!(h.state.last_undo_label(), Some("填滿 8 格"));
    h.render();
    assert!(
        compact(&h.buffer_text()).contains(&compact("已填滿 8 格")),
        "status line must show the fill count:\n{}",
        h.buffer_text()
    );

    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.cell_text(0, 0), "1", "seeds survive undo");
    assert_eq!(h.state.cell_text(1, 0), "2", "seeds survive undo");
    for row in 2..10 {
        assert_eq!(
            h.state.cell_text(row, 0),
            "",
            "one undo must revert the whole fill (row {row})"
        );
    }
}

#[test]
fn single_number_seed_copies_and_single_date_seed_advances() {
    // US2、US3：單一數字＝複製；單一日期＝隔天。
    let mut numbers = Harness::new(80, 20);
    put_cell(&mut numbers, 0, 0, "1");
    select_rect(&mut numbers, 0, 0, 4, 0);
    numbers.press(KeyCode::Char('f'));
    for row in 0..5 {
        assert_eq!(numbers.state.cell_text(row, 0), "1");
    }
    assert_eq!(numbers.state.status(), Some("已填滿 4 格"));

    let mut dates = Harness::new(80, 20);
    put_cell(&mut dates, 0, 0, "2026-11-18");
    select_rect(&mut dates, 0, 0, 2, 0);
    dates.press(KeyCode::Char('f'));
    assert_eq!(dates.state.value(1, 0), Value::Date("2026-11-19".into()));
    assert_eq!(dates.state.value(2, 0), Value::Date("2026-11-20".into()));
    assert_eq!(dates.state.status(), Some("已填滿 2 格"));
}

#[test]
fn date_seeds_step_by_the_day_difference() {
    // US4：11-18、11-20 往下填得到每兩天。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "2026-11-18");
    put_cell(&mut h, 1, 0, "2026-11-20");
    select_rect(&mut h, 0, 0, 4, 0);

    h.press(KeyCode::Char('f'));

    assert_eq!(h.state.value(2, 0), Value::Date("2026-11-22".into()));
    assert_eq!(h.state.value(3, 0), Value::Date("2026-11-24".into()));
    assert_eq!(h.state.value(4, 0), Value::Date("2026-11-26".into()));
}

#[test]
fn single_row_selection_fills_right() {
    // US6：A1=1、B1=2 框 A1:J1 按 `f` 得到 C1 起 3..10（向右）。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "1");
    put_cell(&mut h, 0, 1, "2");
    select_rect(&mut h, 0, 0, 0, 9);

    h.press(KeyCode::Char('f'));

    for col in 2..10 {
        assert_eq!(
            h.state.cell_text(0, col),
            (col + 1).to_string(),
            "column {} must continue the series",
            col + 1
        );
    }
    assert_eq!(h.state.cursor(), (0, 9), "cursor stays on the action cell");
    assert_eq!(h.state.status(), Some("已填滿 8 格"));
}

#[test]
fn formula_seeds_copy_shift_and_alternate() {
    // US7、US8、US9：兩條不同結構的公式照順序輪流並依位置位移；單一公式
    // 種子（第二格空）＝複製＋位移。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 1, "10");
    put_cell(&mut h, 0, 2, "20");
    put_cell(&mut h, 0, 0, "=B1");
    put_cell(&mut h, 1, 0, "=C1");
    select_rect(&mut h, 0, 0, 4, 0);

    h.press(KeyCode::Char('f'));

    assert_eq!(h.state.formula_text(0, 0).as_deref(), Some("=B1"));
    assert_eq!(h.state.formula_text(1, 0).as_deref(), Some("=C1"));
    assert_eq!(h.state.formula_text(2, 0).as_deref(), Some("=B3"));
    assert_eq!(h.state.formula_text(3, 0).as_deref(), Some("=C3"));
    assert_eq!(h.state.formula_text(4, 0).as_deref(), Some("=B5"));
    assert_eq!(h.state.status(), Some("已填滿 3 格"));

    let mut single = Harness::new(80, 20);
    put_cell(&mut single, 0, 1, "5");
    put_cell(&mut single, 0, 0, "=B1");
    select_rect(&mut single, 0, 0, 2, 0);
    single.press(KeyCode::Char('f'));
    assert_eq!(single.state.formula_text(1, 0).as_deref(), Some("=B2"));
    assert_eq!(single.state.formula_text(2, 0).as_deref(), Some("=B3"));
    assert_eq!(single.state.status(), Some("已填滿 2 格"));
}

// ---- 填滿：拒絕與保留 Visual（#194） ----

#[test]
fn text_seed_is_refused_and_visual_is_kept() {
    // US10、US21：文字種子拒絕、提示改用 y／p，保留 Visual 供調整。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "abc");
    select_rect(&mut h, 0, 0, 2, 0);

    h.press(KeyCode::Char('f'));

    assert_eq!(
        h.state.status(),
        Some("只支援數字、日期與公式；要複製請用 y／p")
    );
    assert_eq!(h.state.mode(), Mode::Visual, "a refusal keeps Visual");
    assert_eq!(
        h.state.selection().anchor,
        Some((0, 0)),
        "a refusal keeps the selection anchor"
    );
    assert_eq!(h.state.cell_text(1, 0), "", "a refusal writes nothing");
    assert_eq!(h.state.undo_depth(), 0, "a refusal records no history");
}

#[test]
fn mixed_seed_types_are_refused() {
    // US11：兩格種子型別不同時拒絕，不猜要以哪一格為準。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "1");
    put_cell(&mut h, 1, 0, "2026-11-18");
    select_rect(&mut h, 0, 0, 3, 0);

    h.press(KeyCode::Char('f'));

    assert_eq!(h.state.status(), Some("種子型別不同，無法推數列"));
    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(h.state.undo_depth(), 0);
}

#[test]
fn two_dimensional_selection_is_refused() {
    // US12：二維選取被拒絕並說明選取要一欄或一列。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "1");
    select_rect(&mut h, 0, 0, 1, 1);

    h.press(KeyCode::Char('f'));

    assert_eq!(h.state.status(), Some("選取要一欄或一列"));
    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(h.state.undo_depth(), 0);
}

#[test]
fn merged_selection_is_refused() {
    // US13：選取碰到合併區域時拒絕並提示先取消合併。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "1");
    select_rect(&mut h, 0, 0, 1, 0);
    h.press(KeyCode::Char('M'));
    assert_eq!(h.state.undo_depth(), 1, "the merge is the setup commit");

    select_rect(&mut h, 0, 0, 3, 0);
    h.press(KeyCode::Char('f'));

    assert_eq!(h.state.status(), Some("填滿範圍含合併區域；先取消合併"));
    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(h.state.undo_depth(), 1, "the refusal adds no history");

    // 垂直於軸的合併：選取 A1:A5 但 A1:C1 已合併，足跡擴張成 A1:C5；提示
    // 仍應是「先取消合併」，而不是叫使用者把單欄選取改成一欄。
    let mut across = Harness::new(80, 20);
    put_cell(&mut across, 0, 0, "1");
    select_rect(&mut across, 0, 0, 0, 2);
    across.press(KeyCode::Char('M'));
    select_rect(&mut across, 0, 0, 4, 0);
    across.press(KeyCode::Char('f'));
    assert_eq!(
        across.state.status(),
        Some("填滿範圍含合併區域；先取消合併")
    );
    assert_eq!(across.state.mode(), Mode::Visual);
    assert_eq!(across.state.undo_depth(), 1);
}

#[test]
fn empty_first_cell_is_refused_as_a_missing_seed() {
    // US14：首格為空時拒絕，即使第二格有內容。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 1, 0, "2");
    select_rect(&mut h, 0, 0, 3, 0);

    h.press(KeyCode::Char('f'));

    assert_eq!(h.state.status(), Some("選取開頭沒有種子"));
    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(h.state.undo_depth(), 0);
}

#[test]
fn a_selection_without_targets_is_refused() {
    // US15：1 格、或兩格都被種子佔滿 → 沒有可填的格。
    let mut single = Harness::new(80, 20);
    put_cell(&mut single, 0, 0, "1");
    single.press(KeyCode::Char('v'));
    single.press(KeyCode::Char('f'));
    assert_eq!(single.state.status(), Some("沒有可填的格"));
    assert_eq!(single.state.mode(), Mode::Visual);

    let mut pair = Harness::new(80, 20);
    put_cell(&mut pair, 0, 0, "1");
    put_cell(&mut pair, 1, 0, "2");
    select_rect(&mut pair, 0, 0, 1, 0);
    pair.press(KeyCode::Char('f'));
    assert_eq!(pair.state.status(), Some("沒有可填的格"));
    assert_eq!(pair.state.undo_depth(), 0);
}

#[test]
fn date_overflow_refuses_the_whole_fill() {
    // US16：日期算到可表示範圍外時整區拒絕，不留部分結果。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "9999-12-31");
    select_rect(&mut h, 0, 0, 2, 0);

    h.press(KeyCode::Char('f'));

    assert_eq!(h.state.status(), Some("填滿超出日期範圍"));
    assert_eq!(h.state.cell_text(1, 0), "");
    assert_eq!(h.state.cell_text(2, 0), "");
    assert_eq!(h.state.undo_depth(), 0);
    assert_eq!(h.state.mode(), Mode::Visual);
}

#[test]
fn number_overflow_refuses_the_whole_fill() {
    let mut h = Harness::new(80, 20);
    h.stage_cell(
        0,
        0,
        Cell {
            formula: None,
            value: Value::Number(f64::INFINITY),
            style: CellStyle {
                fill: None,
                font_colour: None,
                alignment: None,
            },
        },
    );
    select_rect(&mut h, 0, 0, 2, 0);

    h.press(KeyCode::Char('f'));

    assert_eq!(h.state.status(), Some("填滿超出數值範圍"));
    assert_eq!(h.state.cell_text(1, 0), "");
    assert_eq!(h.state.undo_depth(), 0);
}

// ---- 填滿：覆寫揭露、公式退路與入口（#194） ----

#[test]
fn rewritten_targets_are_disclosed_but_seeds_are_not() {
    // US17：目標格原有內容時狀態列揭露「改寫 M 格」；種子不算。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "1");
    put_cell(&mut h, 1, 0, "2");
    put_cell(&mut h, 2, 0, "old");
    put_cell(&mut h, 3, 0, "=C9");
    select_rect(&mut h, 0, 0, 4, 0);

    h.press(KeyCode::Char('f'));

    assert_eq!(h.state.cell_text(2, 0), "3");
    assert_eq!(h.state.cell_text(3, 0), "4");
    assert_eq!(h.state.cell_text(4, 0), "5");
    assert_eq!(h.state.status(), Some("已填滿 3 格；改寫 2 格"));
    assert_eq!(h.state.last_undo_label(), Some("填滿 3 格"));
}

#[test]
fn unparsable_formulas_keep_their_text_and_are_reported() {
    // US19：無法解析的公式保留原文，狀態列追加與貼上相同的尾巴。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "=SUMIF(A:A,A1,B:B)");
    select_rect(&mut h, 0, 0, 2, 0);

    h.press(KeyCode::Char('f'));

    assert_eq!(
        h.state.status(),
        Some("已填滿 2 格（2 條公式無法解析，未改寫）")
    );
    assert_eq!(
        h.state.formula_text(1, 0).as_deref(),
        Some("=SUMIF(A:A,A1,B:B)")
    );
    assert_eq!(
        h.state.formula_text(2, 0).as_deref(),
        Some("=SUMIF(A:A,A1,B:B)")
    );
}

#[test]
fn colon_fill_uses_the_visual_bounds_and_refuses_in_normal() {
    // US23、US24：`:fill` 在 Normal 被拒絕；Visual 的選取在按 `:` 當下記住。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "1");
    put_cell(&mut h, 1, 0, "2");

    assert!(!type_cmd(&mut h, "fill"));
    assert_eq!(h.state.status(), Some("填滿需要選取"));
    assert_eq!(h.state.undo_depth(), 0);

    select_rect(&mut h, 0, 0, 3, 0);
    assert!(!type_cmd(&mut h, "fill"));

    assert_eq!(h.state.cell_text(2, 0), "3");
    assert_eq!(h.state.cell_text(3, 0), "4");
    assert_eq!(h.state.status(), Some("已填滿 2 格"));
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.undo_depth(), 1);
}

#[test]
fn colon_fill_works_with_vim_off_after_a_mouse_drag() {
    // US23：Vim 關閉時滑鼠拖曳仍進 Visual，`:fill` 是無 Vim 的入口。
    let mut h = Harness::new(80, 20);
    h.state.set_vim(false);
    put_cell(&mut h, 0, 0, "1");
    put_cell(&mut h, 1, 0, "2");
    h.render();
    let (ax, ay) = screen_cell(&h, "A", "1");
    let (cx, cy) = screen_cell(&h, "A", "3");
    left_click(&mut h, ax, ay);
    left_drag(&mut h, cx, cy);
    left_up(&mut h, cx, cy);
    assert_eq!(h.state.mode(), Mode::Visual);

    assert!(!type_cmd(&mut h, "fill"));

    assert_eq!(h.state.cell_text(2, 0), "3");
    assert_eq!(h.state.status(), Some("已填滿 1 格"));
    assert_eq!(h.state.undo_depth(), 1);
}

#[test]
fn colon_fill_with_arguments_reports_usage() {
    // `:fill` 無參數：多打的參數沿用其他無參數命令的用法訊息，不寫入。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "1");
    select_rect(&mut h, 0, 0, 2, 0);

    assert!(!type_cmd(&mut h, "fill down"));

    assert_eq!(h.state.status(), Some("用法：:fill（無參數）"));
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.undo_depth(), 0);
    assert_eq!(
        h.state.cell_text(1, 0),
        "",
        "the usage error writes nothing"
    );
}

#[test]
fn normal_f_is_unbound() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "1");
    put_cell(&mut h, 1, 0, "2");
    h.place_cursor(0, 0);

    h.press(KeyCode::Char('f'));

    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.undo_depth(), 0);
    assert_eq!(h.state.cell_text(1, 0), "2");
}

#[test]
fn dot_does_not_replay_fill_but_replays_the_previous_change() {
    // US22：`.` 仍重播上一個可重播命令，不把填滿當成重播對象。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "x");
    h.press(KeyCode::Char('y'));
    h.press(KeyCode::Char('j'));
    h.press(KeyCode::Char('p'));
    assert_eq!(h.state.cell_text(1, 0), "x");

    put_cell(&mut h, 0, 1, "1");
    put_cell(&mut h, 1, 1, "2");
    select_rect(&mut h, 0, 1, 3, 1);
    h.press(KeyCode::Char('f'));
    assert_eq!(h.state.status(), Some("已填滿 2 格"));

    h.place_cursor(0, 2);
    h.press(KeyCode::Char('.'));

    assert_eq!(
        h.state.cell_text(0, 2),
        "x",
        "dot must replay the earlier paste, not the fill"
    );
    assert_eq!(h.state.status(), Some("已貼上 1 格"));
    assert_eq!(h.state.undo_depth(), 3);
}

#[test]
fn dot_reports_nothing_to_repeat_after_a_first_fill() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "1");
    put_cell(&mut h, 1, 0, "2");
    select_rect(&mut h, 0, 0, 3, 0);
    h.press(KeyCode::Char('f'));

    h.press(KeyCode::Char('.'));

    assert_eq!(
        h.state.status(),
        Some("無可重複的動作"),
        "fill must not become the repeat register"
    );
    assert_eq!(h.state.undo_depth(), 1);
}

#[test]
fn help_lists_fill_and_the_colon_command() {
    // US25／#199：一覽的 Visual 群有 `f`，並以 `:fill` 指引命令列。
    let mut listed = Harness::help_overlay();
    listed.press(KeyCode::Char('?'));
    listed.render();
    let text = compact(&listed.buffer_text());
    assert!(
        text.contains(&compact("填滿")),
        "help must list 填滿:\n{text}"
    );
    assert!(
        text.contains(&compact("由選取前端推數列；:fill 不須 Vim")),
        "help must point at :fill:\n{text}"
    );

    // `:help` 開同一個一覽，不產生狀態列摘要。
    let mut summary = Harness::help_overlay();
    assert!(!type_cmd(&mut summary, "help"));
    assert_eq!(summary.state.overlay().kind(), Some(OverlayKind::Help));
    assert_eq!(summary.state.status(), None);
    summary.render();
    assert!(
        compact(&summary.buffer_text()).contains(&compact("由選取前端推數列；:fill 不須 Vim")),
        ":help must open the same directory"
    );
}
