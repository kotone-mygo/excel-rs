//! Insert 輸入、多行編輯、公式重算、精度提示與文字前綴。
//!
//! #131 從 `src/tests.rs` 依區域拆出；行為與介面不變。

use crossterm::event::{KeyCode, KeyModifiers};

use crate::test_support::*;
use crate::vim::Mode;

// ---- 插入模式：進入、確認與編輯器生命週期 ----

#[test]
fn i_enters_at_head_a_at_tail() {
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 0, "Hi");
    // `i` 文首。
    h.press(KeyCode::Char('i'));
    assert_eq!(h.state.mode(), Mode::Insert);
    assert_eq!(editing(&h.state).cursor(), 0);
    assert_eq!(editing(&h.state).text(), "Hi");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.mode(), Mode::Normal);
    // `a` 文尾。
    h.press(KeyCode::Char('a'));
    assert_eq!(h.state.mode(), Mode::Insert);
    assert_eq!(editing(&h.state).cursor(), 2);
    assert_eq!(editing(&h.state).text(), "Hi");
    h.press(KeyCode::Esc);
}

#[test]
fn insert_arrows_move_text_cursor_and_typing_inserts() {
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 0, "Hi");
    h.press(KeyCode::Char('i'));
    assert_eq!(editing(&h.state).cursor(), 0);
    h.press(KeyCode::Right);
    assert_eq!(editing(&h.state).cursor(), 1);
    h.press(KeyCode::Char('X'));
    assert_eq!(editing(&h.state).text(), "HXi");
    h.press(KeyCode::Left);
    h.press(KeyCode::Left);
    assert_eq!(editing(&h.state).cursor(), 0);
    // 左界夾取不 panic。
    h.press(KeyCode::Left);
    assert_eq!(editing(&h.state).cursor(), 0);
    h.press(KeyCode::Backspace);
    assert_eq!(editing(&h.state).text(), "HXi");
    // 右界夾取。
    h.press(KeyCode::Right);
    h.press(KeyCode::Right);
    h.press(KeyCode::Right);
    h.press(KeyCode::Right);
    assert_eq!(editing(&h.state).cursor(), 3);
    h.press(KeyCode::Backspace);
    assert_eq!(editing(&h.state).text(), "HX");
    h.press(KeyCode::Esc);
}

#[test]
fn ctrl_j_inserts_newline_and_confirm_keeps_it() {
    use crate::model::Value;
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "alpha");
    h.press_with_mods(KeyCode::Char('j'), KeyModifiers::CONTROL);
    type_str(&mut h, "beta");
    assert_eq!(editing(&h.state).text(), "alpha\nbeta");
    assert_eq!(editing(&h.state).cursor(), 10);
    assert_eq!(h.state.mode(), Mode::Insert);
    h.render();
    // 編輯中 W 關也成長為 2 行（存量 1）。
    assert_eq!(h.state.display_height(), Some(2));
    let editing = h.buffer_text();
    let lines: Vec<&str> = editing.lines().collect();
    let a = lines
        .iter()
        .position(|l| l.contains("alpha"))
        .expect("editing must show first hard line");
    let b = lines
        .iter()
        .position(|l| l.contains("beta"))
        .expect("editing must show second hard line");
    assert_ne!(a, b, "hard lines must render separately:\n{editing}");

    h.press(KeyCode::Esc);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.value(0, 0), Value::Text("alpha\nbeta".to_string()));
    assert!(h.state.is_dirty());
    assert!(!h.state.wrap_enabled());
    // 顯示列高不寫回存量。
    assert_eq!(h.state.row_height(0), 1);
    h.render();
    let after = h.buffer_text();
    let lines: Vec<&str> = after.lines().collect();
    let a = lines
        .iter()
        .position(|l| l.contains("alpha"))
        .expect("confirmed must show first hard line");
    let b = lines
        .iter()
        .position(|l| l.contains("beta"))
        .expect("confirmed must show second hard line");
    assert_ne!(
        a, b,
        "confirmed hard lines must render separately:\n{after}"
    );
    assert_eq!(h.state.display_height(), Some(2));
    // 狀態列雙值：`+`→2、`-`→存量 1，顯示列高仍為 2（按鍵路徑，非私有 helper）。
    h.press(KeyCode::Char('+'));
    h.press(KeyCode::Char('-'));
    assert_eq!(h.state.status(), Some("列高 1（顯示 2）"));

    // 存量列高是地板：按 `+` 加高後不壓縮（1→4）。
    for _ in 0..3 {
        h.press(KeyCode::Char('+'));
    }
    h.render();
    assert_eq!(h.state.display_height(), Some(4));
}

#[test]
fn hard_break_row_wraps_without_w_flag_and_does_not_spill() {
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 0, "0123456789ABCDEF\nsecond");
    h.stage_col_width(0, 10);
    assert!(!h.state.wrap_enabled());
    h.render();
    let text = h.buffer_text();
    let lines: Vec<&str> = text.lines().collect();
    let head = lines
        .iter()
        .position(|l| l.contains("0123456789"))
        .unwrap_or_else(|| panic!("head must render:\n{text}"));
    let tail = lines
        .iter()
        .position(|l| l.contains("ABCDEF"))
        .unwrap_or_else(|| panic!("wrapped tail must render:\n{text}"));
    let second = lines
        .iter()
        .position(|l| l.contains("second"))
        .unwrap_or_else(|| panic!("hard-line tail must render:\n{text}"));
    assert_ne!(head, tail, "W off hard-break row must wrap:\n{text}");
    assert_ne!(head, second, "hard lines must render separately:\n{text}");
    assert!(
        !lines[head].contains("ABCDEF"),
        "hard-break row must not spill into the right column:\n{text}"
    );
    assert_eq!(h.state.display_height(), Some(3));
}

#[test]
fn ctrl_j_ignored_in_formula_buffer() {
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "=1+1");
    h.press_with_mods(KeyCode::Char('j'), KeyModifiers::CONTROL);
    assert_eq!(editing(&h.state).text(), "=1+1");
    assert_eq!(h.state.status(), Some("公式不支援格內換行"));
    assert_eq!(h.state.mode(), Mode::Insert);
    // 一般 Enter 仍確認下移。
    h.press(KeyCode::Enter);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor().0, 1);
    assert!(h.state.formula_text(0, 0).is_some());
}

#[test]
fn insert_owns_an_editor_and_every_exit_drops_it() {
    let mut h = Harness::new(80, 20);
    // 非 Insert 模式一律沒有編輯器。
    assert!(h.state.editor().is_none(), "Normal must not own an editor");
    h.press(KeyCode::Char('v'));
    assert_eq!(h.state.mode(), Mode::Visual);
    assert!(h.state.editor().is_none(), "Visual must not own an editor");
    h.press(KeyCode::Esc);
    h.press(KeyCode::Char(':'));
    assert_eq!(h.state.mode(), Mode::CommandLine);
    assert!(
        h.state.editor().is_none(),
        "CommandLine must not own an editor"
    );
    h.press(KeyCode::Esc);
    h.press(KeyCode::Char('/'));
    assert_eq!(h.state.mode(), Mode::Search);
    assert!(h.state.editor().is_none(), "Search must not own an editor");
    h.press(KeyCode::Esc);

    // 每個進入路徑都建立編輯器，每個結束路徑都丟棄。
    h.press(KeyCode::Char('i'));
    assert_eq!(h.state.mode(), Mode::Insert);
    assert!(h.state.editor().is_some(), "Insert must own an editor");
    h.press(KeyCode::Esc); // 確認停留。
    assert_eq!(h.state.mode(), Mode::Normal);
    assert!(h.state.editor().is_none(), "Esc must drop the editor");

    h.press(KeyCode::Char('a'));
    assert!(h.state.editor().is_some());
    h.press(KeyCode::Enter); // 確認下移。
    assert!(h.state.editor().is_none(), "Enter must drop the editor");

    h.press(KeyCode::Char('i'));
    assert!(h.state.editor().is_some());
    h.press(KeyCode::Tab); // 確認右移。
    assert!(h.state.editor().is_none(), "Tab must drop the editor");

    h.press(KeyCode::Char('i'));
    assert!(h.state.editor().is_some());
    h.press_with_mods(KeyCode::Char('c'), KeyModifiers::CONTROL); // 取消。
    assert!(h.state.editor().is_none(), "Ctrl-C must drop the editor");

    // 貼上未確認的 `Esc` 取消整段。
    h.press(KeyCode::Char('i'));
    h.paste("x");
    assert!(h.state.editor().is_some());
    h.press(KeyCode::Esc);
    assert!(h.state.editor().is_none(), "paste Esc must drop the editor");

    // 尾端分隔符結束於 Normal；續段仍在 Insert。
    h.press(KeyCode::Char('i'));
    h.paste("x\n");
    assert_eq!(h.state.mode(), Mode::Normal);
    assert!(h.state.editor().is_none(), "trailing separator ends Normal");
    h.press(KeyCode::Char('i'));
    h.paste("x\ny");
    assert_eq!(h.state.mode(), Mode::Insert);
    assert!(h.state.editor().is_some(), "continued paste stays Insert");
    h.press(KeyCode::Esc);

    // vim 關閉時 Enter 進入 Insert 也建立編輯器。
    let mut off = Harness::new(80, 20);
    off.state.set_vim(false);
    off.press(KeyCode::Enter);
    assert_eq!(off.state.mode(), Mode::Insert);
    assert!(off.state.editor().is_some());
    off.press(KeyCode::Esc);
    assert!(off.state.editor().is_none());
}

// ---- 插入模式：多行、換行鍵與確認移動 ----

#[test]
fn insert_up_down_home_end_and_join_lines() {
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 0, "ab\ncde\nf");
    h.press(KeyCode::Char('i'));
    h.press(KeyCode::End);
    assert_eq!(editing(&h.state).cursor(), 2);
    h.press(KeyCode::Down);
    assert_eq!(
        editing(&h.state).cursor(),
        5,
        "goal col 2 on cde -> index 5"
    );
    h.press(KeyCode::Down);
    assert_eq!(
        editing(&h.state).cursor(),
        8,
        "short last line clamps to end"
    );
    h.press(KeyCode::Up);
    assert_eq!(editing(&h.state).cursor(), 5);
    h.press(KeyCode::Home);
    assert_eq!(editing(&h.state).cursor(), 3);
    h.press(KeyCode::End);
    assert_eq!(
        editing(&h.state).cursor(),
        6,
        "End lands on the hard newline"
    );

    // 行首 Backspace 刪 `\n` 合併。
    h.press(KeyCode::Home);
    h.press(KeyCode::Backspace);
    assert_eq!(editing(&h.state).text(), "abcde\nf");
    assert_eq!(editing(&h.state).cursor(), 2);
    // 行尾 Delete 刪 `\n` 合併。
    h.press(KeyCode::End);
    assert_eq!(editing(&h.state).cursor(), 5);
    h.press(KeyCode::Delete);
    assert_eq!(editing(&h.state).text(), "abcdef");
    assert_eq!(editing(&h.state).cursor(), 5);

    // Ctrl-C 取消：還原原格。
    h.press_with_mods(KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(
        h.state.value(0, 0),
        crate::model::Value::Text("ab\ncde\nf".to_string())
    );
}

#[test]
fn ctrl_j_newline_survives_tab_and_enter_confirms() {
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "one");
    h.press_with_mods(KeyCode::Char('j'), KeyModifiers::CONTROL);
    type_str(&mut h, "two");
    // Tab 確認右移，換行保留。
    h.press(KeyCode::Tab);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor(), (0, 1));
    assert_eq!(
        h.state.value(0, 0),
        crate::model::Value::Text("one\ntwo".to_string())
    );
    // Enter 確認下移，換行保留。
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "x");
    h.press_with_mods(KeyCode::Char('j'), KeyModifiers::CONTROL);
    type_str(&mut h, "y");
    h.press(KeyCode::Enter);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor(), (1, 1));
    assert_eq!(
        h.state.value(0, 1),
        crate::model::Value::Text("x\ny".to_string())
    );
}

#[test]
fn alt_enter_is_ignored_after_rebind() {
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "alpha");
    h.press_with_mods(KeyCode::Enter, KeyModifiers::ALT);
    assert_eq!(editing(&h.state).text(), "alpha");
    assert_eq!(editing(&h.state).cursor(), 5);
    assert_eq!(h.state.mode(), Mode::Insert);
}

#[test]
fn shift_enter_confirms_down_not_newline() {
    use crate::model::Value;
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "alpha");
    h.press_with_mods(KeyCode::Enter, KeyModifiers::SHIFT);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.value(0, 0), Value::Text("alpha".to_string()));
    assert_eq!(h.state.cursor(), (1, 0));
}

#[test]
fn multiline_edit_scrolls_vertically_when_vis_capped() {
    let mut h = Harness::new(80, 10);
    let long = (0..10)
        .map(|i| format!("line{i}"))
        .collect::<Vec<_>>()
        .join("\n");
    put_text(&mut h, 0, 0, &long);
    h.press(KeyCode::Char('i'));
    h.press(KeyCode::End);
    for _ in 0..9 {
        h.press(KeyCode::Down);
    }
    h.render();
    let vis = h.state.viewport().lines;
    assert!(vis < 10, "test needs a capped height, vis={vis}");
    assert_eq!(h.state.display_height(), Some(vis));
    let text = h.buffer_text();
    assert!(
        text.contains("line9"),
        "cursor hard line must stay visible:\n{text}"
    );
    assert!(
        !text.contains("line0"),
        "window must scroll past the first hard line:\n{text}"
    );
}

#[test]
fn autofit_uses_longest_hard_line() {
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 0, "abc\ndefgh");
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('='));
    assert_eq!(h.state.col_width(0), 5);
}

#[test]
fn insert_confirm_lands_value_and_moves_per_key() {
    use crate::model::Value;
    // Enter 確認下移。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "hello");
    h.press(KeyCode::Enter);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor(), (1, 0));
    assert_eq!(h.state.value(0, 0), Value::Text("hello".to_string()));
    assert_eq!(h.state.cell_text(0, 0), "hello");
    // Tab 確認右移。
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "X");
    // 緩衝已有 hello，i 從文首進入故為 Xhello。
    h.press(KeyCode::Tab);
    assert_eq!(h.state.cursor(), (0, 1));
    assert_eq!(h.state.cell_text(0, 0), "Xhello");
    // Esc 確認停留。
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "Z");
    let (r, c) = h.state.cursor();
    h.press(KeyCode::Esc);
    assert_eq!(h.state.cursor(), (r, c));
    assert_eq!(h.state.mode(), Mode::Normal);
}

#[test]
fn four_types_end_to_end_display_and_memory() {
    use crate::model::Value;
    let mut h = Harness::new(80, 20);
    // string。
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "hello");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.value(0, 0), Value::Text("hello".to_string()));
    assert_eq!(h.state.cell_text(0, 0), "hello");
    // number。
    h.place_cursor(1, h.state.cursor().1);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "42");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.value(1, 0), Value::Number(42.0));
    assert_eq!(h.state.cell_text(1, 0), "42");
    // bool。
    h.place_cursor(2, h.state.cursor().1);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "TRUE");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.value(2, 0), Value::Bool(true));
    assert_eq!(h.state.cell_text(2, 0), "TRUE");
    // date。
    h.place_cursor(3, h.state.cursor().1);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "2024-01-02");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.value(3, 0), Value::Date("2024-01-02".to_string()));
    assert_eq!(h.state.cell_text(3, 0), "2024-01-02");
    // 重開仍在：以記憶體態為準（clone 後一致）。
    let wb = h.state.workbook_snapshot();
    assert_eq!(
        wb.sheets[0].get(0, 0).value,
        Value::Text("hello".to_string())
    );
    assert_eq!(wb.sheets[0].get(1, 0).value, Value::Number(42.0));
    // 渲染含四值 + Insert 標。
    h.place_cursor(0, h.state.cursor().1);
    h.render();
    let text = h.buffer_text();
    assert!(text.contains("hello"), "must show text:\n{text}");
    assert!(text.contains("42"), "must show number:\n{text}");
    assert!(text.contains("TRUE"), "must show bool:\n{text}");
    assert!(text.contains("2024-01-02"), "must show date:\n{text}");
}

#[test]
fn ctrl_c_cancels_and_restores_original() {
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 0, "orig");
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "XXX");
    assert_eq!(editing(&h.state).text(), "XXXorig");
    let quit = h.press_with_mods(KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert!(!quit, "Ctrl-C in Insert must not quit");
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor(), (0, 0));
    assert_eq!(h.state.cell_text(0, 0), "orig");
    // 取消不落格：不標未存檔。
    assert!(!h.state.is_dirty(), "cancel must not mark unsaved");
}

#[test]
fn insert_lands_value_and_esc_stays_enter_down_tab_right() {
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "v");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor(), (0, 0));
    // 落格是真變更：未存檔由檔案內容比對得出。
    assert!(h.state.is_dirty(), "edit must mark unsaved");
    assert_eq!(h.state.cell_text(0, 0), "v");
    // Enter 下移。
    h.press(KeyCode::Char('i'));
    h.press(KeyCode::Enter);
    assert_eq!(h.state.cursor(), (1, 0));
    // Tab 右移。
    h.press(KeyCode::Char('i'));
    h.press(KeyCode::Tab);
    assert_eq!(h.state.cursor(), (1, 1));
}

// ---- 公式編輯重算與 harness 增量 ----

#[test]
fn formula_edit_recalcs_and_shows_values_in_harness() {
    // Seam 2 經 harness：公式落格即算、改源格連動（差分種子觸發閉包）。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "1");
    put_cell(&mut h, 0, 1, "=A1+1");
    let n = h.recalc_for_test();
    assert!(n >= 1, "must eval at least B1, got {n}");
    assert_eq!(h.state.cell_text(0, 1), "2");
    // 改 A1=10（`a` 文尾進，緩衝 "1" + "0" = "10"）。
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('a'));
    h.press(KeyCode::Char('0'));
    h.press(KeyCode::Esc);
    assert_eq!(h.state.cell_text(0, 1), "11");
    h.render();
    let text = h.buffer_text();
    assert!(text.contains("11"), "grid must show recalced 11:\n{text}");
}

#[test]
fn harness_incremental_does_not_degrade_to_full() {
    // 50 無關公式 + 2 格鏈：改鏈頭只算閉包（計數可觀測不退化全量）。
    use crate::model::Cell;
    let mut h = Harness::new(80, 20);
    for i in 0..50 {
        h.stage_cell(i, 5, Cell::from_input(&format!("={}+1", i + 1000)));
    }
    put_cell(&mut h, 0, 0, "1");
    put_cell(&mut h, 1, 0, "=A1+1");
    put_cell(&mut h, 2, 0, "=A2+1");
    let full = h.recalc_for_test();
    assert!(full >= 52, "full must cover all, got {full}");
    // 改 A1=10 經提交接縫：差分只種 A1，重算閉包只有 A2/A3 鏈。
    let inc = edit_commit(&mut h, 0, 0, "10");
    assert_eq!(h.state.cell_text(2, 0), "12");
    assert!(
        inc.evaluated <= 2,
        "incremental must be <=2 (A2/A3), got {} (full {full})",
        inc.evaluated
    );
}

#[test]
fn vim_off_enter_edits_and_esc_confirms_ctrl_c_cancels() {
    let mut h = Harness::new(80, 20);
    h.state.set_vim(false);
    put_text(&mut h, 0, 0, "AB");
    // vim 關閉時 i/a 不進 Insert。
    h.press(KeyCode::Char('i'));
    assert_eq!(h.state.mode(), Mode::Normal);
    h.press(KeyCode::Char('a'));
    assert_eq!(h.state.mode(), Mode::Normal);
    // Enter 文尾進入。
    h.press(KeyCode::Enter);
    assert_eq!(h.state.mode(), Mode::Insert);
    assert_eq!(editing(&h.state).cursor(), 2);
    h.press(KeyCode::Char('Z'));
    h.press(KeyCode::Esc);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cell_text(0, 0), "ABZ");
    // Ctrl-C 取消。
    h.press(KeyCode::Enter);
    type_str(&mut h, "Q");
    h.press_with_mods(KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert_eq!(h.state.cell_text(0, 0), "ABZ");
}

#[test]
fn insert_shows_mode_and_editor_in_backend() {
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 0, "Hi");
    h.press(KeyCode::Char('a'));
    h.press(KeyCode::Char('!'));
    h.render();
    let text = h.buffer_text();
    assert!(text.contains("[I]"), "must show Insert mode:\n{text}");
    assert!(text.contains("Hi!"), "must show edit buffer:\n{text}");
}

#[test]
fn insert_q_types_not_quit_and_normal_ctrl_c_quits() {
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('i'));
    let quit = h.press(KeyCode::Char('q'));
    assert!(!quit);
    assert_eq!(editing(&h.state).text(), "q");
    h.press(KeyCode::Esc);
    // #18 起 Normal 下 `q` 不再離開（改走 `:q`，dirty 則擋）。
    let quit2 = h.press(KeyCode::Char('q'));
    assert!(!quit2, "plain q must not quit after #18");
    let mut h2 = Harness::new(80, 20);
    let quit3 = h2.press_with_mods(KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert!(quit3);
}

// ---- 數字精度提示 ----

#[test]
fn typed_long_number_warns_precision_loss_with_stored_and_original() {
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "12345678901234567");
    h.press(KeyCode::Enter);
    assert_eq!(h.state.cell_text(0, 0), "12345678901234568");
    assert_eq!(
        h.state.status(),
        Some("精度損失：已存 12345678901234568（原 12345678901234567）")
    );
}

#[test]
fn precision_hint_uses_raw_editor_buffer_as_original() {
    // #87：「原」側是編輯器原文，不 trim；前後空白照原樣留在訊息裡。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, " 12345678901234567 ");
    h.press(KeyCode::Enter);
    assert_eq!(
        h.state.status(),
        Some("精度損失：已存 12345678901234568（原  12345678901234567 ）")
    );
}

#[test]
fn short_or_reformatted_numbers_do_not_warn_precision_loss() {
    // 有效位數判定不是字串比對：換寫法（前導零、小數尾端零、指數）不提示。
    let literals = [
        "123456789012345",
        "00123",
        "1.50",
        "1e5",
        "-0.5",
        "0.000123",
        "000123",
        "1.20",
        "1.5000000000000000",
        "1.234567890123400",
    ];
    let mut h = Harness::new(80, 20);
    for (row, literal) in literals.iter().enumerate() {
        h.place_cursor(row, 0);
        h.press(KeyCode::Char('i'));
        type_str(&mut h, literal);
        h.press(KeyCode::Enter);
        assert_eq!(h.state.status(), None, "{literal} must not warn");
    }
}

#[test]
fn sixteen_or_more_effective_digits_warn_with_stored_and_original() {
    // 15 位是 double 保證的界線；16 位起一律提示，即使值可精確表示。
    let cases = [
        ("1000000000000000", "1000000000000000"),
        ("1230000000000000", "1230000000000000"),
        ("-12345678901234567", "-12345678901234568"),
        ("1234567890123456", "1234567890123456"),
        ("12345678901234567", "12345678901234568"),
        ("12345678901234567890", "12345678901234567000"),
        ("99999999999999999", "100000000000000000"),
        ("9007199254740991", "9007199254740991"),
        ("9007199254740992", "9007199254740992"),
        ("9007199254740993", "9007199254740992"),
    ];
    let mut h = Harness::new(80, 20);
    for (row, (literal, stored)) in cases.iter().enumerate() {
        h.place_cursor(row, 0);
        h.press(KeyCode::Char('i'));
        type_str(&mut h, literal);
        h.press(KeyCode::Enter);
        assert_eq!(h.state.cell_text(row, 0), *stored, "{literal} stored text");
        let expected = format!("精度損失：已存 {stored}（原 {literal}）");
        assert_eq!(
            h.state.status(),
            Some(expected.as_str()),
            "{literal} must warn"
        );
    }
}

#[test]
fn bracketed_paste_of_long_number_warns_like_typing() {
    // 貼上進入編輯緩衝後走同一次提交；貼上當下不提示，落格才提示。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('i'));
    h.paste("12345678901234567");
    assert_eq!(h.state.status(), None, "paste alone must not warn");
    h.press(KeyCode::Enter);
    assert_eq!(
        h.state.status(),
        Some("精度損失：已存 12345678901234568（原 12345678901234567）")
    );
    // 尾端換行的貼上在貼上當下就以確認鍵義落格，同樣提示。
    let mut pasted = Harness::new(80, 20);
    pasted.press(KeyCode::Char('i'));
    pasted.paste("12345678901234567\n");
    assert_eq!(
        pasted.state.status(),
        Some("精度損失：已存 12345678901234568（原 12345678901234567）")
    );
    assert_eq!(pasted.state.mode(), Mode::Normal);
}

#[test]
fn noop_confirm_of_long_number_does_not_warn() {
    // 同值再確認不推歷史，也不該冒出精度提示（提示只屬於造成它的提交）。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "12345678901234567");
    h.place_cursor(0, 0);
    h.state.enter_insert(true);
    assert_eq!(editing(&h.state).text(), "12345678901234568");
    let committed = h.state.confirm_edit(0, 0);
    assert!(!committed.pushed, "unchanged number is a no-op");
    assert_eq!(h.state.status(), None);
}

#[test]
fn formula_recalc_undo_redo_and_repeat_do_not_warn_precision_loss() {
    let mut h = Harness::new(80, 20);
    // 公式（含長數字字面值）算出 16 位以上也不提示：輸入是公式不是數字。
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "=12345678901234567*1");
    h.press(KeyCode::Enter);
    assert_eq!(h.state.status(), None, "formula recalc must not warn");

    // 鍵入長數字（提示）→ undo／redo 只報自己的訊息。
    h.place_cursor(2, 0);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "12345678901234567");
    h.press(KeyCode::Enter);
    assert!(h.state.status().unwrap().contains("精度損失"));
    h.state.undo();
    assert_eq!(h.state.status(), Some("已復原 編輯 A3"));
    h.state.redo();
    assert_eq!(h.state.status(), Some("已重做 編輯 A3"));

    // `.` 重播走 commit_cell，不經確認接縫：狀態停在重播前的訊息。
    h.state.undo();
    h.place_cursor(3, 0);
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.cell_text(3, 0), "12345678901234568");
    assert_eq!(h.state.status(), Some("已復原 編輯 A3"));
    assert!(!h.state.status().unwrap().contains("精度損失"));
}

#[test]
fn precision_hint_leaves_cell_display_width_formula_line_and_spill_unchanged() {
    let mut h = Harness::new(120, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "12345678901234567890");
    h.press(KeyCode::Enter);
    assert!(h.state.status().unwrap().contains("精度損失"));
    // 格子顯示仍是四捨五入後的字串，欄寬不變。
    assert_eq!(h.state.cell_text(0, 0), "12345678901234567000");
    assert_eq!(h.state.col_width(0), crate::model::DEFAULT_COL_WIDTH);
    h.render();
    // 資料列（頂列與 header 之後）照常溢出：A 顯示前 12 字，B 接續尾段。
    let data_row = h
        .buffer_text()
        .lines()
        .nth(2)
        .unwrap_or_default()
        .to_string();
    assert!(
        data_row.contains("123456789012") && data_row.contains("34567000"),
        "number must still spill at default width:\n{data_row}"
    );
    let rows = h.status_rows();
    assert!(rows[0].contains("精度損失"), "status line shows hint");
    assert_eq!(rows[1], "", "number cell leaves the formula line empty");
}

// ---- 單引號文字前綴與重新編輯 ----

#[test]
fn lone_single_quote_leaves_empty_cell_and_stays_clean() {
    // #88：單獨一個 `'` 是空儲存格，不是一次未存檔變更。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "'");
    assert_eq!(editing(&h.state).text(), "'");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cell_text(0, 0), "");
    assert_eq!(h.state.value(0, 0), crate::model::Value::Empty);
    assert_eq!(h.state.undo_depth(), 0, "no-op must not enter history");
    assert!(!h.state.is_dirty(), "lone quote must not mark unsaved");
}

#[test]
fn single_quote_prefix_saves_digits_verbatim_as_text() {
    // #88：`'` + 20 位數字 → 去掉前綴、整串文字，20 位一位不少。
    let mut h = Harness::new(100, 20);
    let digits = "12345678901234567890";
    h.press(KeyCode::Char('i'));
    type_str(&mut h, &format!("'{digits}"));
    h.press(KeyCode::Esc);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cell_text(0, 0), digits);
    assert_eq!(
        h.state.value(0, 0),
        crate::model::Value::Text(digits.to_string())
    );
    assert_eq!(
        h.state.formula_text(0, 0),
        None,
        "escape must not become a formula"
    );
    h.render();
    assert!(
        compact(&h.buffer_text()).contains(digits),
        "escaped digits must render in full:\n{}",
        h.buffer_text()
    );
}

#[test]
fn single_quote_prefix_forces_text_before_other_classification() {
    // #88：`'` 先於公式 / 布林 / 日期 / 數字分類；其後內容不 trim、不再分類。
    for (input, want) in [
        ("'=A1", "=A1"),
        ("'TRUE", "TRUE"),
        ("'2024-01-01", "2024-01-01"),
        ("'00123", "00123"),
        ("' 42 ", " 42 "),
    ] {
        let mut h = Harness::new(80, 20);
        h.press(KeyCode::Char('i'));
        type_str(&mut h, input);
        h.press(KeyCode::Esc);
        assert_eq!(
            h.state.cell_text(0, 0),
            want,
            "{input:?} must render verbatim"
        );
        assert_eq!(
            h.state.value(0, 0),
            crate::model::Value::Text(want.to_string()),
            "{input:?} must stay text"
        );
        assert_eq!(
            h.state.formula_text(0, 0),
            None,
            "{input:?} must not become a formula"
        );
    }
}

#[test]
fn unescaped_twenty_digit_number_still_rounds_to_double() {
    // #88：未加 `'` 的 20 位數字行為不變——仍是（四捨五入後的）數字。
    let mut h = Harness::new(100, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "12345678901234567890");
    h.press(KeyCode::Esc);
    assert_eq!(
        h.state.value(0, 0),
        crate::model::Value::Number(12345678901234567890_f64)
    );
    assert_eq!(h.state.cell_text(0, 0), "12345678901234567000");
}

#[test]
fn escaped_number_spills_like_same_length_letters() {
    // #88：文字型長數字照常借右欄溢出，切片位置與同長度字母一致。
    let mut h = Harness::new(100, 20);
    let digits = "12345678901234567890";
    let letters = "ABCDEFGHIJKLMNOPQRST";
    h.press(KeyCode::Char('i'));
    type_str(&mut h, &format!("'{digits}"));
    h.press(KeyCode::Esc);
    put_text(&mut h, 1, 0, letters);
    h.place_cursor(2, 0);
    h.render();
    let text = h.buffer_text();
    let parts = |row: usize| -> Vec<String> {
        let marker = format!("│{} ", row + 1);
        let line = text
            .lines()
            .find(|line| line.contains(&marker))
            .unwrap_or_else(|| panic!("row {} must render:\n{text}", row + 1));
        line.trim_end_matches('│')
            .split_whitespace()
            .skip(1)
            .map(str::to_string)
            .collect()
    };
    let digit_parts = parts(0);
    assert_eq!(
        digit_parts.concat(),
        digits,
        "all digits must display:\n{text}"
    );
    assert_eq!(
        digit_parts
            .iter()
            .map(|part| part.chars().count())
            .collect::<Vec<_>>(),
        parts(1)
            .iter()
            .map(|part| part.chars().count())
            .collect::<Vec<_>>(),
        "digit spill slices must match same-length letters:\n{text}"
    );
}

#[test]
fn autofit_measures_escaped_digits_at_full_text_width() {
    // #88：自動適寬量到文字型長數字的完整顯示寬度。
    let mut h = Harness::new(100, 20);
    let digits = "12345678901234567890";
    h.press(KeyCode::Char('i'));
    type_str(&mut h, &format!("'{digits}"));
    h.press(KeyCode::Esc);
    h.place_cursor(0, 0);
    press_autofit(&mut h);
    assert_eq!(h.state.col_width(0), 20);
    assert_eq!(h.state.status(), Some("自動適寬 A → 20"));
}

#[test]
fn text_number_reedit_prefills_quote_and_enter_keeps_text() {
    // #89：文字型長數字按 Insert 時緩衝自動前置 `'`；直接 Enter 是同值確認，
    // 不變回數字、也不觸發精度提示。
    use crate::model::Value;
    let digits = "12345678901234567890";
    let mut h = Harness::new(100, 20);
    put_text(&mut h, 0, 0, digits);
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('i'));
    assert_eq!(editing(&h.state).text(), format!("'{digits}"));
    h.press(KeyCode::Enter);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.value(0, 0), Value::Text(digits.to_string()));
    assert_eq!(h.state.cell_text(0, 0), digits);
    assert_eq!(h.state.status(), None, "same-cell confirm must not warn");
    assert_eq!(h.state.undo_depth(), 0, "same-cell confirm is a no-op");
}

#[test]
fn reedit_prefills_quote_for_text_that_would_reclassify() {
    // #89：自我一致檢查不列白名單——凡是原樣提交會變型別的文字都補 `'`。
    use crate::model::Value;
    let cases = [
        ("TRUE", "'TRUE"),
        ("2024-01-01", "'2024-01-01"),
        ("=A1", "'=A1"),
        ("00123", "'00123"),
    ];
    let mut h = Harness::new(80, 20);
    for (row, (text, quoted)) in cases.iter().enumerate() {
        put_text(&mut h, row, 0, text);
        h.place_cursor(row, 0);
        h.press(KeyCode::Char('i'));
        assert_eq!(
            editing(&h.state).text(),
            *quoted,
            "{text:?} must prefill quote"
        );
        h.press(KeyCode::Enter);
        assert_eq!(
            h.state.value(row, 0),
            Value::Text((*text).to_string()),
            "{text:?} must stay text"
        );
        assert_eq!(h.state.cell_text(row, 0), *text);
        assert_eq!(
            h.state.formula_text(row, 0),
            None,
            "{text:?} must stay non-formula"
        );
    }
}

#[test]
fn ordinary_text_numbers_dates_bools_and_formulas_reedit_without_quote() {
    // #89：只有「原樣提交會變」的文字才補引號；其他型別與公式原文不動。
    let cases = [
        ("abc", "abc"),
        ("42", "42"),
        ("TRUE", "TRUE"),
        ("2024-01-02", "2024-01-02"),
        ("=1+1", "=1+1"),
    ];
    let mut h = Harness::new(80, 20);
    for (row, (input, want)) in cases.iter().enumerate() {
        put_cell(&mut h, row, 0, input);
        h.place_cursor(row, 0);
        h.press(KeyCode::Char('i'));
        assert_eq!(
            editing(&h.state).text(),
            *want,
            "{input:?} must not gain a quote"
        );
        h.press(KeyCode::Esc);
        assert_eq!(h.state.mode(), Mode::Normal);
    }
}

#[test]
fn deleting_prefilled_quote_commits_number_and_warns_precision_loss() {
    // #89：引號是看得見、可自己拿掉的文字逃生口；拿掉後如常變回數字。
    use crate::model::Value;
    let digits = "12345678901234567890";
    let mut h = Harness::new(100, 20);
    put_text(&mut h, 0, 0, digits);
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('i'));
    h.press(KeyCode::Home);
    h.press(KeyCode::Delete);
    assert_eq!(editing(&h.state).text(), digits);
    h.press(KeyCode::Enter);
    assert_eq!(
        h.state.value(0, 0),
        Value::Number(digits.parse::<f64>().expect("20-digit literal"))
    );
    assert_eq!(h.state.cell_text(0, 0), "12345678901234567000");
    assert_eq!(
        h.state.status(),
        Some("精度損失：已存 12345678901234567000（原 12345678901234567890）")
    );
    assert_eq!(h.state.undo_depth(), 1);
}

#[test]
fn quote_reedit_composes_with_undo_and_dot_repeat() {
    // #89：undo 還原成文字；`.` 重播最近一次提交（含 `'` 語意），結果同型別。
    use crate::model::Value;
    let digits = "12345678901234567890";
    let mut h = Harness::new(100, 20);
    // 以 `'` 鍵入 → 文字；`.` 重播保留引號，目標格同為文字。
    h.press(KeyCode::Char('i'));
    type_str(&mut h, &format!("'{digits}"));
    h.press(KeyCode::Enter);
    assert_eq!(h.state.value(0, 0), Value::Text(digits.to_string()));
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.value(1, 0), Value::Text(digits.to_string()));
    // 重進 A1、拿掉自動補的引號 → 數字，然後 undo 還原成文字。
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('i'));
    assert_eq!(editing(&h.state).text(), format!("'{digits}"));
    h.press(KeyCode::Home);
    h.press(KeyCode::Delete);
    assert_eq!(editing(&h.state).text(), digits);
    h.press(KeyCode::Enter);
    assert!(h.state.status().unwrap().contains("精度損失"));
    h.state.undo();
    assert_eq!(h.state.value(0, 0), Value::Text(digits.to_string()));
    assert_eq!(h.state.cell_text(0, 0), digits);
    // 最近一次提交是把文字改成數字；`.` 在別格重播得到同型別。
    h.place_cursor(2, 0);
    h.press(KeyCode::Char('.'));
    assert_eq!(
        h.state.value(2, 0),
        Value::Number(digits.parse::<f64>().expect("20-digit literal"))
    );
}

// ---- 清空並編輯：`s`（#197） ----

#[test]
fn s_clears_the_cell_and_esc_commits_one_undo() {
    use crate::model::Value;
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 0, "Title");
    h.press(KeyCode::Char('s'));
    assert_eq!(h.state.mode(), Mode::Insert, "`s` must start Insert");
    assert_eq!(editing(&h.state).text(), "", "the buffer starts empty");
    assert_eq!(editing(&h.state).cursor(), 0);
    // 畫面先呈現為清空：模型的 "Title" 在確認前就不再畫在格線。
    h.render();
    assert!(
        !h.buffer_text().contains("Title"),
        "the grid must look cleared while the empty buffer is open:\n{}",
        h.buffer_text()
    );
    h.press(KeyCode::Esc);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor(), (0, 0), "Esc stays");
    assert_eq!(h.state.value(0, 0), Value::Empty);
    assert_eq!(h.state.cell_text(0, 0), "");
    assert_eq!(h.state.undo_depth(), 1, "one commit, one undo");
    assert_eq!(h.state.status(), None, "a successful commit sets no status");
    h.render();
    assert!(
        !h.buffer_text().contains("Title"),
        "the confirmed clear stays off the grid:\n{}",
        h.buffer_text()
    );
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.cell_text(0, 0), "Title");
    h.render();
    assert!(
        h.buffer_text().contains("Title"),
        "undo brings the text back to the grid:\n{}",
        h.buffer_text()
    );
}

#[test]
fn s_clears_a_formula_and_recalcs_dependents() {
    use crate::model::Value;
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "1");
    put_cell(&mut h, 0, 1, "=A1+1");
    h.recalc_for_test();
    assert_eq!(h.state.cell_text(0, 1), "2");

    h.place_cursor(0, 0);
    h.press(KeyCode::Char('s'));
    assert_eq!(editing(&h.state).text(), "", "the formula is not loaded");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.cell(0, 0).formula, None, "the formula is gone");
    assert_eq!(h.state.value(0, 0), Value::Empty);
    assert_eq!(
        h.state.cell_text(0, 1),
        "1",
        "the dependent cell recalculates (blank A1 = 0)"
    );
    assert_eq!(h.state.undo_depth(), 1, "clearing the formula is one undo");

    h.state.undo();
    assert_eq!(h.state.cell_text(0, 0), "1");
    assert_eq!(h.state.cell_text(0, 1), "2", "undo restores the recalc");
}

#[test]
fn s_typing_lands_text_and_enter_or_tab_moves() {
    use crate::model::Value;
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 0, "old");
    h.press(KeyCode::Char('s'));
    type_str(&mut h, "new");
    h.press(KeyCode::Enter);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor(), (1, 0), "Enter confirms down");
    assert_eq!(h.state.value(0, 0), Value::Text("new".to_string()));
    assert_eq!(h.state.undo_depth(), 1);

    h.place_cursor(0, 2);
    put_text(&mut h, 0, 2, "old");
    h.press(KeyCode::Char('s'));
    type_str(&mut h, "x");
    h.press(KeyCode::Tab);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor(), (0, 3), "Tab confirms right");
    assert_eq!(h.state.value(0, 2), Value::Text("x".to_string()));
    assert_eq!(h.state.undo_depth(), 2);
}

#[test]
fn s_ctrl_c_keeps_the_original_without_history() {
    use crate::model::Value;
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 0, "orig");
    let dirty = h.state.is_dirty();
    h.press(KeyCode::Char('s'));
    type_str(&mut h, "discarded");
    let quit = h.press_with_mods(KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert!(!quit, "Ctrl-C in Insert must not quit");
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor(), (0, 0), "cancel stays");
    assert_eq!(h.state.value(0, 0), Value::Text("orig".to_string()));
    assert_eq!(h.state.undo_depth(), 0, "cancel pushes no history");
    assert_eq!(
        h.state.is_dirty(),
        dirty,
        "cancel leaves unsaved state alone"
    );
}

#[test]
fn s_clears_only_the_merged_anchor_and_keeps_the_region() {
    use crate::model::{MergeRect, Value};
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 0, "Title");
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('l'));
    h.press(KeyCode::Char('l'));
    h.press(KeyCode::Char('M'));
    let region = MergeRect::new(0, 0, 0, 2);
    assert_eq!(
        h.state.workbook_snapshot().sheets[0].merges(),
        &[region],
        "setup must merge A1:C1"
    );
    assert_eq!(h.state.cursor(), (0, 0), "the cursor sits on the anchor");
    let merged_undo = h.state.undo_depth();

    h.press(KeyCode::Char('s'));
    assert_eq!(
        editing(&h.state).text(),
        "",
        "`s` starts from an empty buffer"
    );
    h.press(KeyCode::Esc);
    assert_eq!(h.state.value(0, 0), Value::Empty, "the anchor is cleared");
    assert_eq!(
        h.state.workbook_snapshot().sheets[0].merges(),
        &[region],
        "clearing the anchor keeps the merged region"
    );
    assert_eq!(
        h.state.undo_depth(),
        merged_undo + 1,
        "the clear is a single extra undo"
    );

    h.state.undo();
    assert_eq!(h.state.cell_text(0, 0), "Title");
    assert_eq!(
        h.state.workbook_snapshot().sheets[0].merges(),
        &[region],
        "undo restores the anchor value only"
    );
}

#[test]
fn count_prefix_is_discarded_by_s() {
    use crate::model::Value;
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 0, "old");
    h.press(KeyCode::Char('3'));
    assert_eq!(h.state.pending_count(), Some(3));
    h.press(KeyCode::Char('s'));
    assert_eq!(h.state.pending_count(), None, "`s` consumes the count");
    assert_eq!(h.state.mode(), Mode::Insert);
    type_str(&mut h, "x");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.value(0, 0), Value::Text("x".to_string()));
    assert_eq!(h.state.undo_depth(), 1, "`3s` edits once, not three times");
    assert_eq!(h.state.cursor(), (0, 0));
}

#[test]
fn s_is_unbound_in_visual_and_with_vim_off() {
    use crate::model::Value;
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 0, "old");
    h.press(KeyCode::Char('v'));
    assert_eq!(h.state.mode(), Mode::Visual);
    h.press(KeyCode::Char('s'));
    assert_eq!(h.state.mode(), Mode::Visual, "Visual keeps `s` unbound");
    assert_eq!(h.state.selection().anchor, Some((0, 0)));
    assert_eq!(h.state.value(0, 0), Value::Text("old".to_string()));
    h.press(KeyCode::Esc);
    assert_eq!(h.state.mode(), Mode::Normal);

    assert!(!type_cmd(&mut h, "set vim off"));
    assert!(!h.state.vim_enabled());
    h.press(KeyCode::Char('s'));
    assert_eq!(h.state.mode(), Mode::Normal, "Vim off leaves `s` unbound");
    assert_eq!(h.state.value(0, 0), Value::Text("old".to_string()));
    assert_eq!(h.state.undo_depth(), 0);
}

#[test]
fn s_on_an_empty_cell_and_esc_is_a_noop() {
    use crate::model::Value;
    let mut h = Harness::new(80, 20);
    assert_eq!(h.state.value(0, 0), Value::Empty);
    h.press(KeyCode::Char('s'));
    assert_eq!(h.state.mode(), Mode::Insert);
    h.press(KeyCode::Esc);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.value(0, 0), Value::Empty);
    assert_eq!(
        h.state.undo_depth(),
        0,
        "an unchanged cell pushes no history"
    );
    assert!(!h.state.is_dirty(), "a no-op leaves the document clean");
    assert_eq!(h.state.status(), None);
}

#[test]
fn help_directory_lists_clear_and_edit_after_i_and_a() {
    let entries = crate::vim::help_entries();
    let insert: Vec<_> = entries
        .iter()
        .filter(|entry| entry.group == "Insert")
        .collect();
    let keys: Vec<&str> = insert.iter().map(|entry| entry.key).collect();
    let s = insert
        .iter()
        .find(|entry| entry.key == "s")
        .expect("the Insert group must list `s`");
    assert_eq!(s.action, "清空並編輯");
    assert_eq!(s.desc, "清空此格後進 Insert；Ctrl-C 保留原內容");
    assert!(s.needs_vim, "`s` needs Vim enabled");
    let i = keys.iter().position(|key| *key == "i").expect("`i` entry");
    let a = keys.iter().position(|key| *key == "a").expect("`a` entry");
    let s_at = keys.iter().position(|key| *key == "s").expect("`s` entry");
    assert!(i < a && a < s_at, "`s` follows `a` in the Insert group");
}
