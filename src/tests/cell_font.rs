//! 字色（#201）：`:fg` 指令、內容保存、渲染與 xlsx 往返。
//!
//! 只斷言外部行為：腳本化按鍵 → 格字色／值、狀態列、模式、選取、undo 與
//! 存讀結果。`:fg` 的規格解析由本檔的命令斷言釘住；自動前景亮度在
//! `src/ui.rs` 的單元測試，`styles_changed` 在 `src/commit.rs`。

use crossterm::event::KeyCode;

use crate::model::{Cell, FontColour, Value};
use crate::test_support::{
    Harness, cell_bg, cell_fg, cell_modifier, compact, put_text, screen_cell, select_rect,
    styled_cell, tmp_path, type_cmd,
};
use crate::vim::Mode;

/// `:fg` 的預設紅色（與 `AppState::FONT_COLORS` 對齊：#C00000）。
const RED: u32 = 0xC00000;
/// `:fg` 的預設綠色（#548235）。
const GREEN: u32 = 0x548235;
/// `:fg` 的預設藍色（#0070C0）：續格自己的字色，用來證明它不參與。
const BLUE: u32 = 0x0070C0;
/// 深藍填色（自動前景會選白）。
const DARK_BLUE: u32 = 0x1F3864;
/// 淺黃填色（自動前景會選黑）。
const LIGHT_YELLOW: u32 = 0xFFEB9C;

/// 溢出測試用的長字串：預設欄寬 12，A 欄放前 12 字、B 欄接後 12 字。
const LONG: &str = "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ";

/// 只有字色的文字格（ADR-0059 的溢出鋪排；不經 `:fg` 指令）。
fn font_text(text: &str, rgb: u32) -> Cell {
    styled_cell(text, None, Some(rgb))
}

/// 空白但只有字色的格（ADR-0049 §4：格式先行的空格）。
fn font_only(rgb: u32) -> Cell {
    styled_cell("", None, Some(rgb))
}

/// 空白但只有填色的格：續格的底色，不是文字。
fn fill_only(rgb: u32) -> Cell {
    styled_cell("", Some(rgb), None)
}

// ---- `:fg` 指令（#201） ----

#[test]
fn fg_sets_the_cursor_cell_and_enters_history() {
    // US9、US10：Normal 的 `:fg red` 設游標格字色、進 undo、弄髒文件。
    let mut h = Harness::new(80, 20);
    h.state.place_cursor(1, 1);
    assert!(!h.state.is_dirty());

    type_cmd(&mut h, "fg red");

    assert_eq!(
        h.state.cell_font_colour(1, 1),
        Some(FontColour::from_rgb(RED))
    );
    assert_eq!(h.state.status(), Some("已設字色 B2"));
    assert!(h.state.is_dirty(), "a font colour is file content");
    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(h.state.last_undo_label(), Some("字色"));
    assert_eq!(h.state.cell_fill(1, 1), None, "no fill was set");

    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.cell_font_colour(1, 1), None);
    assert!(!h.state.is_dirty(), "undo back to the baseline is clean");
    h.press_with_mods(KeyCode::Char('r'), crossterm::event::KeyModifiers::CONTROL);
    assert_eq!(
        h.state.cell_font_colour(1, 1),
        Some(FontColour::from_rgb(RED)),
        "Ctrl-R reapplies the font colour"
    );
}

#[test]
fn fg_accepts_case_insensitive_names_hex_with_or_without_hash() {
    // 色名大小寫不拘、`#RRGGBB` 可省 `#`、色名表是深色版。
    let mut h = Harness::new(80, 20);
    type_cmd(&mut h, "fg #C00000");
    assert_eq!(
        h.state.cell_font_colour(0, 0),
        Some(FontColour::from_rgb(RED))
    );
    type_cmd(&mut h, "fg c00000");
    assert_eq!(
        h.state.cell_font_colour(0, 0),
        Some(FontColour::from_rgb(RED))
    );
    type_cmd(&mut h, "fg GrEeN");
    assert_eq!(
        h.state.cell_font_colour(0, 0),
        Some(FontColour::from_rgb(GREEN)),
        "names are case-insensitive"
    );
    type_cmd(&mut h, "fg black");
    assert_eq!(
        h.state.cell_font_colour(0, 0),
        Some(FontColour::from_rgb(0)),
        "black is a font-colour name"
    );
}

#[test]
fn fg_every_colour_name_lands_the_documented_rgb() {
    // #204：原本釘在 `AppState::parse_colour_spec` 的色名表改由命令層釘住——
    // 九個色名的逐字 RGB 是使用者看到的結果，不是私有 helper 的形狀。
    let names = [
        ("red", 0xC00000),
        ("orange", 0xC55A11),
        ("yellow", 0x9C6500),
        ("green", 0x548235),
        ("blue", 0x0070C0),
        ("purple", 0x7030A0),
        ("gray", 0x595959),
        ("black", 0x000000),
        ("white", 0xFFFFFF),
    ];
    let mut h = Harness::new(80, 20);
    for (name, rgb) in names {
        type_cmd(&mut h, &format!("fg {name}"));
        assert_eq!(
            h.state.cell_font_colour(0, 0),
            Some(FontColour::from_rgb(rgb)),
            "{name}"
        );
    }
}

#[test]
fn fg_none_clears_a_visual_selection() {
    // US5：`:fg none` 清除選取內的字色；成功後退 Visual。
    let mut h = Harness::new(80, 20);
    select_rect(&mut h, 0, 0, 1, 2);
    type_cmd(&mut h, "fg green");
    assert_eq!(h.state.status(), Some("已設字色 A1:C2"));
    for row in 0..=1 {
        for col in 0..=2 {
            assert_eq!(
                h.state.cell_font_colour(row, col),
                Some(FontColour::from_rgb(GREEN)),
                "({row},{col}) must be coloured"
            );
        }
    }
    assert_eq!(
        h.state.undo_depth(),
        1,
        "one commit for the whole rectangle"
    );

    select_rect(&mut h, 0, 0, 1, 2);
    type_cmd(&mut h, "fg none");
    assert_eq!(h.state.status(), Some("已清除字色 A1:C2"));
    for row in 0..=1 {
        for col in 0..=2 {
            assert_eq!(h.state.cell_font_colour(row, col), None, "({row},{col})");
        }
    }
}

#[test]
fn fg_failure_leaves_the_workbook_and_history_untouched() {
    // 未知顏色、格式錯與目標全為覆蓋格都不提交；訊息逐字。
    let mut h = Harness::new(80, 20);
    select_rect(&mut h, 0, 0, 1, 1);
    type_cmd(&mut h, "fg red");
    let depth = h.state.undo_depth();
    let colours: Vec<_> = (0..2)
        .flat_map(|row| (0..2).map(move |col| (row, col)))
        .map(|(row, col)| h.state.cell_font_colour(row, col))
        .collect();

    assert!(!type_cmd(&mut h, "fg chartreuse"));
    assert_eq!(h.state.status(), Some("未知顏色：chartreuse"));
    assert!(!type_cmd(&mut h, "fg #12345"));
    assert_eq!(h.state.status(), Some("顏色要 #RRGGBB"));
    assert!(!type_cmd(&mut h, "fg #1234567"));
    assert_eq!(h.state.status(), Some("顏色要 #RRGGBB"));

    assert_eq!(h.state.undo_depth(), depth, "a failure pushes no history");
    for (index, (row, col)) in (0..2)
        .flat_map(|row| (0..2).map(move |col| (row, col)))
        .enumerate()
    {
        assert_eq!(
            h.state.cell_font_colour(row, col),
            colours[index],
            "({row},{col}) must not change"
        );
    }
}

#[test]
fn fg_skips_covered_cells_and_applies_to_the_merge_anchor() {
    // 合併區域只由錨點上色；游標在覆蓋格時套到錨點；全覆蓋目標報錯。
    let mut h = Harness::new(80, 20);
    h.state.stage_cell(0, 0, Cell::from_input("title"));
    select_rect(&mut h, 0, 0, 1, 1);
    type_cmd(&mut h, "merge");
    h.state.place_cursor(0, 1); // B2 是 A1:B2 的覆蓋格（情境 hook）

    type_cmd(&mut h, "fg blue");

    assert_eq!(
        h.state.cell_font_colour(0, 0),
        Some(FontColour::from_rgb(0x0070C0)),
        "the cursor's merge anchor gets the colour"
    );
    assert_eq!(
        h.state.cell_font_colour(1, 1),
        None,
        "the covered cell itself stays without a colour"
    );
    assert_eq!(h.state.status(), Some("已設字色 A1:B2"));

    // 對覆蓋格按 `:fg red`：足跡併入整區，落點仍是錨點。
    h.state.place_cursor(1, 0);
    type_cmd(&mut h, "fg red");
    assert_eq!(
        h.state.cell_font_colour(0, 0),
        Some(FontColour::from_rgb(RED))
    );
    assert_eq!(h.state.status(), Some("已設字色 A1:B2"));
}

#[test]
fn clearing_a_merge_without_a_font_colour_is_a_successful_noop() {
    // ADR-0049 §2：清除且沒有字色可清 → 成功、不提交、不入歷史，仍記重播。
    // 合併區的足跡含錨點，但錨點沒有字色，所以清除是 no-op 而不是「目標
    // 都是覆蓋格」的錯誤。
    let mut h = Harness::new(80, 20);
    h.state.stage_cell(0, 0, Cell::from_input("title"));
    select_rect(&mut h, 0, 0, 0, 1);
    type_cmd(&mut h, "merge");
    let depth = h.state.undo_depth();

    h.state.place_cursor(0, 1); // 覆蓋格
    type_cmd(&mut h, "fg none");
    assert_eq!(h.state.status(), Some("已清除字色 A1:B1"));
    assert_eq!(
        h.state.undo_depth(),
        depth,
        "the clear no-op pushes no history"
    );

    // 重播仍是這個清除命令：先設色再 `:fg none`，`.` 重播清除。
    h.state.place_cursor(0, 0);
    type_cmd(&mut h, "fg red");
    type_cmd(&mut h, "fg none");
    h.state.place_cursor(0, 1);
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.cell_font_colour(0, 0), None);
    assert_eq!(h.state.status(), Some("已清除字色 A1:B1"));
}

#[test]
fn bare_fg_reports_explicit_and_automatic_colours() {
    // 裸 `:fg` 只報告游標格：有明設報 `#RRGGBB`、未設定報「自動」。
    let mut h = Harness::new(80, 20);
    h.state.place_cursor(0, 0);
    type_cmd(&mut h, "fg");
    assert_eq!(h.state.status(), Some("A1：自動"));

    type_cmd(&mut h, "fg red");
    type_cmd(&mut h, "fg");
    assert_eq!(h.state.status(), Some("A1：#C00000"));

    // 合併區報錨點的字色。
    h.state.stage_cell(2, 0, Cell::from_input("title"));
    h.state.place_cursor(2, 0);
    type_cmd(&mut h, "fg green");
    select_rect(&mut h, 2, 0, 3, 1);
    type_cmd(&mut h, "merge");
    h.state.place_cursor(3, 1);
    type_cmd(&mut h, "fg");
    assert_eq!(h.state.status(), Some("B4：#548235"));
}

#[test]
fn dot_repeats_fg_on_the_current_selection() {
    // `.` 重播上一次 `:fg`，落在目前的游標格；Visual 重播套用目前選取。
    let mut h = Harness::new(80, 20);
    h.state.place_cursor(0, 0);
    type_cmd(&mut h, "fg red");
    h.state.place_cursor(2, 0);
    h.press(KeyCode::Char('.'));
    assert_eq!(
        h.state.cell_font_colour(2, 0),
        Some(FontColour::from_rgb(RED))
    );
    assert_eq!(h.state.status(), Some("已設字色 A3"));

    // 游標在合併區域的覆蓋格：`. ` 以目前足跡（整區錨點）重播。
    h.state.stage_cell(4, 0, Cell::from_input("title"));
    select_rect(&mut h, 4, 0, 5, 1);
    type_cmd(&mut h, "merge");
    type_cmd(&mut h, "fg red");
    h.state.place_cursor(5, 1);
    h.press(KeyCode::Char('.'));
    assert_eq!(
        h.state.cell_font_colour(4, 0),
        Some(FontColour::from_rgb(RED)),
        "the replay targets the merged anchor"
    );
    assert_eq!(h.state.cell_font_colour(5, 1), None);
    assert_eq!(h.state.status(), Some("已設字色 A5:B6"));
}

#[test]
fn a_noop_fg_still_becomes_the_replay_command() {
    // 成功即記 Repeat::FontColour，即使目標已是同色；no-op 不推歷史。
    let mut h = Harness::new(80, 20);
    h.state.place_cursor(0, 0);
    type_cmd(&mut h, "fg red");
    h.press(KeyCode::Char('>'));
    let width = h.state.col_width(0);
    type_cmd(&mut h, "fg red");
    assert_eq!(h.state.col_width(0), width, "the no-op changes no cell");

    h.state.place_cursor(1, 1);
    h.press(KeyCode::Char('.'));
    assert_eq!(
        h.state.cell_font_colour(1, 1),
        Some(FontColour::from_rgb(RED)),
        ". must replay :fg red, not the earlier column widen"
    );
    assert_eq!(h.state.col_width(0), width);
}

#[test]
fn clearing_without_font_colour_is_a_successful_noop_that_replays() {
    // 沒有字色可清：成功、不提交、不入歷史，仍記重播。
    let mut h = Harness::new(80, 20);
    h.state.place_cursor(0, 0);
    type_cmd(&mut h, "fg none");
    assert_eq!(h.state.status(), Some("已清除字色 A1"));
    assert_eq!(h.state.undo_depth(), 0, "a clear no-op pushes no history");
    assert!(!h.state.is_dirty());

    // 仍然可重播：先設紅，再在其他格 `.`，得到「清除」而不是紅。
    type_cmd(&mut h, "fg red");
    h.state.place_cursor(1, 1);
    type_cmd(&mut h, "fg none");
    h.state.place_cursor(2, 2);
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.cell_font_colour(2, 2), None);
    assert_eq!(h.state.status(), Some("已清除字色 C3"));
}

#[test]
fn dot_reports_no_repeatable_action_without_a_previous_command() {
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.status(), Some("無可重複的動作"));
}

// ---- 字色是檔案內容：值的編輯不留失（#201） ----

#[test]
fn font_colour_survives_clear_and_edit_and_new_values() {
    // 先在一欄設字色再輸入，輸入後顏色還在。
    let mut h = Harness::new(80, 20);
    h.state.stage_cell(0, 0, Cell::from_input("old"));
    h.state.place_cursor(0, 0);
    type_cmd(&mut h, "fg red");

    h.press(KeyCode::Char('s'));
    assert_eq!(h.state.mode(), Mode::Insert);
    h.press(KeyCode::Enter);
    assert_eq!(h.state.value(0, 0), Value::Empty, "s clears the content");
    assert_eq!(
        h.state.cell_font_colour(0, 0),
        Some(FontColour::from_rgb(RED)),
        "clearing content must keep the font colour"
    );

    h.state.place_cursor(0, 0);
    h.press(KeyCode::Char('s'));
    for ch in "new".chars() {
        h.press(KeyCode::Char(ch));
    }
    h.press(KeyCode::Enter);
    assert_eq!(h.state.value(0, 0), Value::Text("new".to_string()));
    assert_eq!(
        h.state.cell_font_colour(0, 0),
        Some(FontColour::from_rgb(RED)),
        "typing a new value must keep the font colour"
    );
}

#[test]
fn range_edit_keeps_each_target_font_colour() {
    let mut h = Harness::new(80, 20);
    h.state.stage_cell(0, 0, Cell::from_input("a"));
    h.state.stage_cell(0, 1, Cell::from_input("b"));
    h.state.place_cursor(0, 0);
    type_cmd(&mut h, "fg red");
    h.state.place_cursor(0, 1);
    type_cmd(&mut h, "fg green");

    select_rect(&mut h, 0, 0, 0, 1);
    h.press(KeyCode::Char('i'));
    h.press(KeyCode::Char('X'));
    h.press(KeyCode::Enter);

    assert_eq!(h.state.value(0, 0), Value::Text("Xa".to_string()));
    assert_eq!(h.state.value(0, 1), Value::Text("Xb".to_string()));
    assert_eq!(
        h.state.cell_font_colour(0, 0),
        Some(FontColour::from_rgb(RED))
    );
    assert_eq!(
        h.state.cell_font_colour(0, 1),
        Some(FontColour::from_rgb(GREEN))
    );
}

#[test]
fn yank_and_paste_carry_the_font_colour_and_paste_overwrites_the_target() {
    let mut h = Harness::new(80, 20);
    h.state.stage_cell(0, 0, Cell::from_input("marked"));
    h.state.place_cursor(0, 0);
    type_cmd(&mut h, "fg red");

    h.press(KeyCode::Char('y'));
    h.state.place_cursor(2, 1);
    h.press(KeyCode::Char('p'));
    assert_eq!(h.state.value(2, 1), Value::Text("marked".to_string()));
    assert_eq!(
        h.state.cell_font_colour(2, 1),
        Some(FontColour::from_rgb(RED))
    );

    // 目標原本有字色、來源是空剪貼簿格：貼上清掉目標字色。
    h.state.place_cursor(4, 0);
    type_cmd(&mut h, "fg green");
    h.state.place_cursor(0, 3);
    h.press(KeyCode::Char('y'));
    h.state.place_cursor(4, 0);
    h.press(KeyCode::Char('p'));
    assert_eq!(
        h.state.cell_font_colour(4, 0),
        None,
        "pasting a blank source cell clears the target font colour"
    );
}

#[test]
fn cut_and_paste_carry_the_font_colour() {
    // `d` 剪下的剪貼簿帶字色；貼上到新位置後字色跟著走。
    let mut h = Harness::new(80, 20);
    h.state.stage_cell(0, 0, Cell::from_input("cut"));
    h.state.place_cursor(0, 0);
    type_cmd(&mut h, "fg red");

    h.press(KeyCode::Char('d'));
    assert_eq!(
        h.state.cell_font_colour(0, 0),
        None,
        "cut clears the source"
    );
    h.state.place_cursor(3, 2);
    h.press(KeyCode::Char('p'));
    assert_eq!(h.state.value(3, 2), Value::Text("cut".to_string()));
    assert_eq!(
        h.state.cell_font_colour(3, 2),
        Some(FontColour::from_rgb(RED)),
        "the clipboard carries the font colour"
    );
}

#[test]
fn fill_series_inherits_the_seed_font_colour() {
    // `:fill` 產生的格繼承種子字色。
    let mut h = Harness::new(80, 20);
    h.state.stage_cell(0, 0, Cell::from_input("1"));
    h.state.stage_cell(1, 0, Cell::from_input("2"));
    h.state.place_cursor(0, 0);
    type_cmd(&mut h, "fg red");

    select_rect(&mut h, 0, 0, 5, 0);
    h.press(KeyCode::Char('f'));
    for row in 2..=5 {
        assert_eq!(
            h.state.cell_font_colour(row, 0),
            Some(FontColour::from_rgb(RED)),
            "generated row {} must inherit the seed font colour",
            row + 1
        );
    }
}

#[test]
fn structural_changes_move_font_colours_and_insert_blank_rows() {
    let mut h = Harness::new(80, 20);
    h.state.place_cursor(1, 0);
    type_cmd(&mut h, "fg red");

    h.press(KeyCode::Char('r'));
    h.press(KeyCode::Char('i'));
    assert_eq!(
        h.state.cell_font_colour(2, 0),
        Some(FontColour::from_rgb(RED))
    );
    assert_eq!(
        h.state.cell_font_colour(1, 0),
        None,
        "the inserted row is blank"
    );

    h.state.place_cursor(0, 0);
    h.press(KeyCode::Char('r'));
    h.press(KeyCode::Char('d'));
    assert_eq!(
        h.state.cell_font_colour(1, 0),
        Some(FontColour::from_rgb(RED)),
        "deleting rows carries the colour along"
    );
}

#[test]
fn structural_changes_move_font_colours_and_insert_blank_columns() {
    let mut h = Harness::new(80, 20);
    h.state.place_cursor(0, 1);
    type_cmd(&mut h, "fg blue");

    h.press(KeyCode::Char('c'));
    h.press(KeyCode::Char('i'));
    assert_eq!(
        h.state.cell_font_colour(0, 2),
        Some(FontColour::from_rgb(0x0070C0)),
        "inserting a column carries the colour right"
    );
    assert_eq!(
        h.state.cell_font_colour(0, 1),
        None,
        "the inserted column is blank"
    );
}

#[test]
fn merge_keeps_the_anchor_font_colour_and_unmerge_leaves_it() {
    let mut h = Harness::new(80, 20);
    h.state.stage_cell(0, 0, Cell::from_input("title"));
    h.state.place_cursor(0, 0);
    type_cmd(&mut h, "fg red");
    type_cmd(&mut h, "bg yellow");
    select_rect(&mut h, 0, 0, 0, 2);
    type_cmd(&mut h, "merge");

    assert_eq!(
        h.state.cell_font_colour(0, 0),
        Some(FontColour::from_rgb(RED))
    );
    assert_eq!(
        h.state.cell_font_colour(0, 1),
        None,
        "covered colours are dropped"
    );

    type_cmd(&mut h, "unmerge");
    assert_eq!(
        h.state.cell_font_colour(0, 0),
        Some(FontColour::from_rgb(RED))
    );
    assert_eq!(h.state.cell_font_colour(0, 1), None);
}

#[test]
fn a_font_only_blank_cell_extends_the_used_range() {
    // 存檔後重開，只有字色、沒有值的空白格還在（使用範圍包含它）。
    let mut h = Harness::new(80, 20);
    h.state.place_cursor(3, 4);
    type_cmd(&mut h, "fg red");
    assert_eq!(
        h.state.workbook_snapshot().sheets[0].used_range(),
        Some((3, 4, 3, 4))
    );
}

// ---- 渲染：字色是底層、提示不抹掉它（#201） ----

#[test]
fn explicit_font_colour_overrides_the_automatic_foreground() {
    // 有填色的格子另設字色時，看到的就是選的顏色。
    let mut h = Harness::new(80, 20);
    h.state.stage_cell(0, 0, Cell::from_input("light"));
    h.state.stage_cell(1, 0, Cell::from_input("dark"));
    h.state.place_cursor(0, 0);
    type_cmd(&mut h, "bg #FFEB9C");
    type_cmd(&mut h, "fg red");
    h.state.place_cursor(1, 0);
    type_cmd(&mut h, "bg #000000");
    type_cmd(&mut h, "fg white");
    h.state.place_cursor(5, 3);
    h.render();

    let light = screen_cell(&h, "A", "1");
    assert_eq!(
        cell_bg(&h, light.0, light.1),
        ratatui::style::Color::Rgb(255, 235, 156)
    );
    assert_eq!(
        cell_fg(&h, light.0, light.1),
        ratatui::style::Color::Rgb(192, 0, 0),
        "the explicit colour wins over the auto black"
    );

    let dark = screen_cell(&h, "A", "2");
    assert_eq!(
        cell_bg(&h, dark.0, dark.1),
        ratatui::style::Color::Rgb(0, 0, 0)
    );
    assert_eq!(
        cell_fg(&h, dark.0, dark.1),
        ratatui::style::Color::Rgb(255, 255, 255)
    );
}

#[test]
fn cursor_selection_and_hit_keep_an_explicit_font_colour() {
    // 游標、選取與搜尋命中都以屬性提示，不抹掉字色或填色。
    let mut h = Harness::new(80, 20);
    h.state.stage_cell(1, 1, Cell::from_input("needle"));
    h.state.place_cursor(1, 1);
    type_cmd(&mut h, "fg red");
    h.render();

    let at = screen_cell(&h, "B", "2");
    assert_eq!(
        cell_fg(&h, at.0, at.1),
        ratatui::style::Color::Rgb(192, 0, 0),
        "the cursor cell keeps the font colour"
    );
    assert_eq!(
        cell_bg(&h, at.0, at.1),
        ratatui::style::Color::Reset,
        "the cursor must not paint a background over a font-only cell"
    );
    assert!(
        cell_modifier(&h, at.0, at.1)
            == ratatui::style::Modifier::REVERSED | ratatui::style::Modifier::BOLD,
        "the font-coloured cursor is marked with REVERSED + BOLD"
    );

    h.state.stage_cell(2, 1, Cell::from_input("other"));
    h.state.place_cursor(2, 1);
    type_cmd(&mut h, "fg red");

    // 選取 B2:B3：非游標格 B2 用 BOLD + UNDERLINED，字色仍是明設色。
    select_rect(&mut h, 1, 1, 2, 1);
    h.render();
    let selected = screen_cell(&h, "B", "2");
    assert_eq!(
        cell_fg(&h, selected.0, selected.1),
        ratatui::style::Color::Rgb(192, 0, 0),
        "the selected cell keeps the font colour"
    );
    assert_eq!(
        cell_bg(&h, selected.0, selected.1),
        ratatui::style::Color::Reset,
        "the selection must not paint a background over a font-only cell"
    );
    assert!(
        cell_modifier(&h, selected.0, selected.1)
            == ratatui::style::Modifier::BOLD | ratatui::style::Modifier::UNDERLINED
    );

    // 搜尋命中：UNDERLINED + BOLD，字色仍是明設色。
    h.press(KeyCode::Esc);
    h.state.place_cursor(5, 5);
    h.press(KeyCode::Char('/'));
    for ch in "needle".chars() {
        h.press(KeyCode::Char(ch));
    }
    h.press(KeyCode::Enter);
    h.state.place_cursor(5, 5);
    h.render();
    let hit = screen_cell(&h, "B", "2");
    assert_eq!(
        cell_fg(&h, hit.0, hit.1),
        ratatui::style::Color::Rgb(192, 0, 0)
    );
    assert!(
        cell_modifier(&h, hit.0, hit.1)
            == ratatui::style::Modifier::UNDERLINED | ratatui::style::Modifier::BOLD
    );
}

#[test]
fn insert_editor_shows_the_font_colour_and_a_white_cursor_block() {
    // Insert 編輯格：非游標字元顯示字色，游標塊仍是白底黑字。
    let mut h = Harness::new(80, 20);
    h.state.stage_cell(0, 0, Cell::from_input("abc"));
    h.state.place_cursor(0, 0);
    type_cmd(&mut h, "fg red");

    h.press(KeyCode::Char('i'));
    h.render();
    let (x, y) = screen_cell(&h, "A", "1");
    assert_eq!(
        cell_bg(&h, x, y),
        ratatui::style::Color::White,
        "the editor draws its text cursor as a white block"
    );
    assert_eq!(
        cell_fg(&h, x, y),
        ratatui::style::Color::Black,
        "the cursor block keeps its own foreground"
    );
    assert_eq!(
        cell_modifier(&h, x, y),
        ratatui::style::Modifier::empty(),
        "the text cursor carries no cell-level hint"
    );
    assert_eq!(
        cell_fg(&h, x + 1, y),
        ratatui::style::Color::Rgb(192, 0, 0),
        "text after the cursor keeps the font colour"
    );
}

#[test]
fn merged_region_draws_the_anchor_font_colour_across_the_area() {
    let mut h = Harness::new(80, 20);
    h.state.stage_cell(0, 0, Cell::from_input("title"));
    h.state.place_cursor(0, 0);
    type_cmd(&mut h, "fg green");
    select_rect(&mut h, 0, 0, 0, 2);
    type_cmd(&mut h, "merge");
    h.state.place_cursor(4, 4);
    h.render();

    for col in ["A", "B", "C"] {
        let at = screen_cell(&h, col, "1");
        assert_eq!(
            cell_fg(&h, at.0, at.1),
            ratatui::style::Color::Rgb(84, 130, 53),
            "column {col} of the merged region must use the anchor colour"
        );
    }
}

#[test]
fn status_line_reports_font_command_through_the_screen() {
    let mut h = Harness::new(80, 20);
    select_rect(&mut h, 0, 0, 1, 2);
    type_cmd(&mut h, "fg red");
    h.render();
    assert!(compact(&h.buffer_text()).contains(&compact("已設字色 A1:C2")));
}

// ---- 溢出續格的字色（ADR-0059） ----

#[test]
fn spill_continuation_takes_the_source_font_colour() {
    // 實驗 1：A1 明設紅字，續段是 A1 的文字，所以 B1 也是紅字。
    let mut h = Harness::new(100, 20);
    h.state.stage_cell(0, 0, font_text(LONG, RED));
    h.state.place_cursor(5, 5);
    h.render();
    let (x, y) = screen_cell(&h, "B", "1");
    assert_eq!(
        cell_fg(&h, x, y),
        ratatui::style::Color::Rgb(192, 0, 0),
        "the continuation carries the source's font colour"
    );
    let head = screen_cell(&h, "A", "1");
    assert_eq!(
        cell_fg(&h, head.0, head.1),
        ratatui::style::Color::Rgb(192, 0, 0),
        "the head keeps the same colour"
    );
}

#[test]
fn spill_continuation_prefers_the_source_over_the_borrowed_cells_colour() {
    // 實驗 1：來源與續格都有明設字色時，來源贏。
    let mut h = Harness::new(100, 20);
    h.state.stage_cell(0, 0, font_text(LONG, RED));
    h.state.stage_cell(0, 1, font_only(BLUE));
    h.state.place_cursor(5, 5);
    h.render();
    let (x, y) = screen_cell(&h, "B", "1");
    assert_eq!(
        cell_fg(&h, x, y),
        ratatui::style::Color::Rgb(192, 0, 0),
        "the source's explicit colour beats the borrowed cell's explicit colour"
    );
}

#[test]
fn spill_continuation_ignores_the_borrowed_cells_own_font_colour() {
    // 實驗 2：來源沒有明設字色，續格自己的藍字不會出現。
    let mut h = Harness::new(100, 20);
    put_text(&mut h, 0, 0, LONG);
    h.state.stage_cell(0, 1, font_only(BLUE));
    h.state.place_cursor(5, 5);
    h.render();
    let (x, y) = screen_cell(&h, "B", "1");
    assert_eq!(
        cell_fg(&h, x, y),
        ratatui::style::Color::Reset,
        "the borrowed cell's own font colour never colours someone else's text"
    );
}

#[test]
fn spill_continuation_keeps_the_borrowed_cells_fill() {
    // 實驗 1、3：填色不外溢；續段是來源字色，壓在續格自己的底色上。
    let mut h = Harness::new(100, 20);
    h.state.stage_cell(0, 0, font_text(LONG, RED));
    h.state.stage_cell(0, 1, fill_only(LIGHT_YELLOW));
    h.state.place_cursor(5, 5);
    h.render();
    let (x, y) = screen_cell(&h, "B", "1");
    assert_eq!(
        cell_fg(&h, x, y),
        ratatui::style::Color::Rgb(192, 0, 0),
        "the source's font colour wins over the borrowed cell's fill"
    );
    assert_eq!(
        cell_bg(&h, x, y),
        ratatui::style::Color::Rgb(255, 235, 156),
        "the borrowed cell keeps its own fill"
    );
}

#[test]
fn spill_continuation_without_an_explicit_colour_uses_the_borrowed_fill() {
    // ADR-0059 §2、§3：來源沒有明設字色時，自動前景依「字形壓著的底色」算。
    // 續格填深藍 → 白字（Excel 會沿用來源的預設黑；這是唯一的刻意分歧）。
    let mut h = Harness::new(100, 20);
    put_text(&mut h, 0, 0, LONG);
    h.state.stage_cell(0, 1, fill_only(DARK_BLUE));
    h.state.place_cursor(5, 5);
    h.render();
    let (x, y) = screen_cell(&h, "B", "1");
    assert_eq!(
        cell_fg(&h, x, y),
        ratatui::style::Color::White,
        "auto foreground follows the background the glyphs sit on"
    );
    assert_eq!(
        cell_bg(&h, x, y),
        ratatui::style::Color::Rgb(31, 56, 100),
        "the borrowed cell keeps its own fill"
    );
}

#[test]
fn auto_foreground_boundary_stays_between_a_filled_source_and_its_continuation() {
    // 實驗 5 的 excel-rs 版本：來源填深藍、沒有明設字色 → 前段自動白；續段
    // 沒有填色可依，回到終端預設（ADR-0059 的已知邊界）。
    let mut h = Harness::new(100, 20);
    h.state
        .stage_cell(0, 0, styled_cell(LONG, Some(DARK_BLUE), None));
    h.state.place_cursor(5, 5);
    h.render();
    let head = screen_cell(&h, "A", "1");
    assert_eq!(
        cell_fg(&h, head.0, head.1),
        ratatui::style::Color::White,
        "the head uses the auto foreground of its own fill"
    );
    let (x, y) = screen_cell(&h, "B", "1");
    assert_eq!(
        cell_fg(&h, x, y),
        ratatui::style::Color::Reset,
        "the continuation falls back to the terminal default"
    );
}

#[test]
fn cursor_source_spills_only_its_font_colour() {
    // 來源是游標：續格拿字色，不拿藍底與粗體（ADR-0003、ADR-0059 §4）。
    let mut h = Harness::new(100, 20);
    h.state.stage_cell(0, 0, font_text(LONG, RED));
    h.state.place_cursor(0, 0);
    h.render();
    let (x, y) = screen_cell(&h, "B", "1");
    assert_eq!(cell_fg(&h, x, y), ratatui::style::Color::Rgb(192, 0, 0));
    assert_eq!(
        cell_bg(&h, x, y),
        ratatui::style::Color::Reset,
        "the cursor's blue background never spills"
    );
    assert_eq!(
        cell_modifier(&h, x, y),
        ratatui::style::Modifier::empty(),
        "the cursor's bold never spills"
    );
}

#[test]
fn selection_source_spills_only_its_font_colour() {
    // 來源是選取格：續格拿字色，不拿選取底色與屬性提示。
    let mut h = Harness::new(100, 20);
    h.state.stage_cell(0, 0, font_text(LONG, RED));
    select_rect(&mut h, 0, 0, 1, 0);
    h.render();
    let (x, y) = screen_cell(&h, "B", "1");
    assert_eq!(cell_fg(&h, x, y), ratatui::style::Color::Rgb(192, 0, 0));
    assert_eq!(
        cell_bg(&h, x, y),
        ratatui::style::Color::Reset,
        "the selection background never spills"
    );
    assert_eq!(cell_modifier(&h, x, y), ratatui::style::Modifier::empty());
}

#[test]
fn search_hit_source_spills_only_its_font_colour() {
    // 來源是搜尋命中：續格拿字色，不拿命中底色與底線。
    let mut h = Harness::new(100, 20);
    h.state.stage_cell(0, 0, font_text(LONG, RED));
    h.press(KeyCode::Char('/'));
    for ch in "0123".chars() {
        h.press(KeyCode::Char(ch));
    }
    h.press(KeyCode::Enter);
    h.state.place_cursor(5, 5);
    h.render();
    let (x, y) = screen_cell(&h, "B", "1");
    assert_eq!(cell_fg(&h, x, y), ratatui::style::Color::Rgb(192, 0, 0));
    assert_eq!(
        cell_bg(&h, x, y),
        ratatui::style::Color::Reset,
        "the hit background never spills"
    );
    assert_eq!(cell_modifier(&h, x, y), ratatui::style::Modifier::empty());
}

#[test]
fn edit_pane_carries_the_editing_cells_font_colour() {
    // ADR-0059 §6：Insert 編輯格明設紅字 → 窗格畫到被覆蓋的 B1 時仍是紅字，
    // 被覆蓋的格保留自己的填色。
    let mut h = Harness::new(100, 20);
    h.state.stage_cell(0, 0, font_text(LONG, RED));
    h.state.stage_cell(0, 1, fill_only(LIGHT_YELLOW));
    h.state.place_cursor(0, 0);
    h.press(KeyCode::Char('i'));
    h.render();
    let (x, y) = screen_cell(&h, "B", "1");
    assert_eq!(
        cell_fg(&h, x, y),
        ratatui::style::Color::Rgb(192, 0, 0),
        "the pane's continuation keeps the editing cell's font colour"
    );
    assert_eq!(
        cell_bg(&h, x, y),
        ratatui::style::Color::Rgb(255, 235, 156),
        "the covered cell keeps its own fill"
    );
}

#[test]
fn edit_pane_without_an_explicit_colour_keeps_the_covered_cells_style() {
    // ADR-0058 §7 的分工：編輯格沒有明設字色時，窗格沿用被覆蓋格自己的
    // 樣式（ADR-0059 §6 只收窄「有明設字色」的情形）。
    let mut h = Harness::new(100, 20);
    put_text(&mut h, 0, 0, LONG);
    h.state.stage_cell(0, 1, font_only(BLUE));
    h.state.place_cursor(0, 0);
    h.press(KeyCode::Char('i'));
    h.render();
    let (x, y) = screen_cell(&h, "B", "1");
    assert_eq!(
        cell_fg(&h, x, y),
        ratatui::style::Color::Rgb(0, 112, 192),
        "without an explicit editing colour the covered cell keeps its own"
    );
}

#[test]
fn frozen_segment_spill_takes_the_source_font_colour() {
    // 凍結段內的溢出不跨分割線：A1 的續段落在凍結的 B1，字色跟著來源；
    // 可捲動段不承接凍結格的文字。
    let mut h = Harness::new(100, 20);
    h.place_cursor(0, 2);
    type_cmd(&mut h, "freeze");
    h.state.stage_cell(0, 0, font_text(LONG, RED));
    h.state.place_cursor(3, 3);
    h.render();
    let (x, y) = screen_cell(&h, "B", "1");
    assert_eq!(
        cell_fg(&h, x, y),
        ratatui::style::Color::Rgb(192, 0, 0),
        "the frozen segment's continuation carries the source colour"
    );
    let (cx, cy) = screen_cell(&h, "C", "1");
    assert_eq!(
        cell_fg(&h, cx, cy),
        ratatui::style::Color::Reset,
        "the scrollable segment never borrows a frozen cell"
    );
}

// ---- 存讀往返：xlsx 寫出與讀入（#201） ----

#[test]
fn xlsx_round_trip_keeps_font_colours_blank_cells_and_merged_anchors() {
    let path = tmp_path("cell-font-roundtrip.xlsx");
    let mut h = Harness::new(80, 20);
    h.state.stage_cell(0, 0, Cell::from_input("1"));
    h.state.place_cursor(0, 0);
    type_cmd(&mut h, "fg red");
    h.state.place_cursor(1, 1);
    type_cmd(&mut h, "fg green");
    h.state.stage_cell(4, 0, Cell::from_input("title"));
    h.state.place_cursor(4, 0);
    type_cmd(&mut h, "fg blue");
    select_rect(&mut h, 4, 0, 4, 2);
    type_cmd(&mut h, "merge");

    assert!(!type_cmd(&mut h, &format!("w {}", path.display())));
    assert!(path.exists(), "the first write must create the file");
    assert!(!h.state.is_dirty());

    let mut back = Harness::new(80, 20);
    assert!(!type_cmd(&mut back, &format!("e {}", path.display())));
    assert_eq!(
        back.state.cell_font_colour(0, 0),
        Some(FontColour::from_rgb(RED))
    );
    assert_eq!(
        back.state.cell_font_colour(1, 1),
        Some(FontColour::from_rgb(GREEN)),
        "a blank coloured cell round-trips"
    );
    assert_eq!(
        back.state.value(1, 1),
        Value::Empty,
        "the blank cell stays blank"
    );
    assert_eq!(
        back.state.cell_font_colour(4, 0),
        Some(FontColour::from_rgb(0x0070C0))
    );
    assert_eq!(
        back.state.cell_font_colour(4, 1),
        None,
        "the merged region only stores the anchor colour"
    );

    back.state.place_cursor(9, 3);
    back.render();
    for col in ["A", "B", "C"] {
        let at = screen_cell(&back, col, "5");
        assert_eq!(
            cell_fg(&back, at.0, at.1),
            ratatui::style::Color::Rgb(0, 112, 192),
            "the reopened merged region must paint the anchor colour in column {col}"
        );
    }
    let _ = std::fs::remove_file(&path);
}

#[test]
fn xlsx_round_trip_keeps_date_and_wrap_content_next_to_the_font_colour() {
    // 日期與自動換行必須和字色一起往返（同一個 xlsx Format）。
    let path = tmp_path("cell-font-date-wrap.xlsx");
    let mut h = Harness::new(80, 20);
    h.state.stage_cell(0, 0, Cell::from_input("2024-02-29"));
    h.state.place_cursor(0, 0);
    type_cmd(&mut h, "fg red");
    h.state.stage_cell(1, 0, Cell::from_input("a\nb"));
    h.state.place_cursor(1, 0);
    type_cmd(&mut h, "fg blue");

    assert!(!type_cmd(&mut h, &format!("w {}", path.display())));
    let mut back = Harness::new(80, 20);
    assert!(!type_cmd(&mut back, &format!("e {}", path.display())));
    assert_eq!(
        back.state.value(0, 0),
        Value::Date("2024-02-29".to_string()),
        "the date number format must survive on the coloured format"
    );
    assert_eq!(
        back.state.cell_font_colour(0, 0),
        Some(FontColour::from_rgb(RED))
    );
    assert_eq!(
        back.state.value(1, 0),
        Value::Text("a\nb".to_string()),
        "the in-cell line break must stay text"
    );
    assert_eq!(
        back.state.cell_font_colour(1, 0),
        Some(FontColour::from_rgb(0x0070C0))
    );
    let _ = std::fs::remove_file(&path);
}

// ---- CSV 揭露：字色會丟（#201） ----

#[test]
fn csv_save_discloses_font_loss_and_keeps_font_only_cells_out_of_the_payload() {
    let path = tmp_path("cell-font-loss.csv");
    let mut h = Harness::new(80, 20);
    h.state.stage_cell(0, 0, Cell::from_input("x"));
    h.state.place_cursor(0, 0);
    type_cmd(&mut h, "fg red");
    h.state.place_cursor(1, 2);
    type_cmd(&mut h, "fg green");

    assert!(!type_cmd(&mut h, &format!("w {}", path.display())));
    assert_eq!(h.state.status(), Some("CSV 不保留字色。再 :w 確認"));
    assert!(!path.exists(), "the disclosure must not write");
    assert!(!type_cmd(&mut h, &format!("w {}", path.display())));
    assert_eq!(
        h.state.status(),
        Some(format!("已存檔 {}", path.display()).as_str())
    );
    assert_eq!(
        std::fs::read(&path).unwrap(),
        b"x\n",
        "the font-only cell must not add a row, column or comma"
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn csv_font_disclosure_compresses_the_crowded_sentence() {
    // 四類損失同時存在時壓縮成一句，仍放得進 100 欄。
    let path = tmp_path("cell-font-loss-all.csv");
    let mut h = Harness::new(120, 20);
    h.state.stage_cell(0, 0, Cell::from_input("=1+1"));
    h.state.place_cursor(0, 0);
    type_cmd(&mut h, "fg red");
    type_cmd(&mut h, "bg yellow");
    select_rect(&mut h, 0, 0, 0, 2);
    type_cmd(&mut h, "merge");
    assert!(!type_cmd(&mut h, "sheetnew Extra"));
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('T'));

    assert!(!type_cmd(&mut h, &format!("w {}", path.display())));
    assert_eq!(
        h.state.status(),
        Some("CSV 只寫作用中工作表的值；其餘 1 張、合併、填色與字色不存。再 :w 確認")
    );
    assert!(!path.exists());
}

#[test]
fn csv_loss_is_disclosed_again_after_a_font_colour_only_change() {
    // 只改字色也算內容變更：CSV 揭露在內容世代前進後重新出現。
    let path = tmp_path("cell-font-loss-change.csv");
    let mut h = Harness::new(120, 20);
    h.state.stage_cell(0, 0, Cell::from_input("x"));
    h.state.place_cursor(0, 0);
    type_cmd(&mut h, "fg red");

    assert!(!type_cmd(&mut h, &format!("w {}", path.display())));
    assert_eq!(h.state.status(), Some("CSV 不保留字色。再 :w 確認"));
    assert!(!type_cmd(&mut h, &format!("w {}", path.display())));
    assert!(!h.state.is_dirty());

    type_cmd(&mut h, "fg green");
    assert!(!type_cmd(&mut h, &format!("w {}", path.display())));
    assert_eq!(
        h.state.status(),
        Some("CSV 不保留字色。再 :w 確認"),
        "a font-only change is a new content generation"
    );
    let _ = std::fs::remove_file(&path);
}
