//! 填色（#200）：`:bg` 指令、內容保存、渲染與 xlsx 往返。
//!
//! 只斷言外部行為：腳本化按鍵 → 格填色／值、狀態列、模式、選取、undo 與
//! 存讀結果。`:bg` 的規格解析由本檔的命令斷言釘住；自動前景亮度在
//! `src/ui.rs` 的單元測試，`styles_changed` 在 `src/commit.rs`。

use crossterm::event::KeyCode;

use crate::model::{Cell, Fill, Value};
use crate::test_support::{
    Harness, cell_bg, cell_fg, cell_modifier, compact, screen_cell, select_rect, tmp_path, type_cmd,
};
use crate::vim::Mode;

/// `:bg` 的預設黃色（與 `AppState::FILL_COLORS` 對齊：#FFEB9C）。
const YELLOW: u32 = 0xFFEB9C;
/// `:bg` 的預設紅色（#FFC7CE）。
const RED: u32 = 0xFFC7CE;

// ---- `:bg` 指令（#200） ----

#[test]
fn bg_fills_the_cursor_cell_and_enters_history() {
    // US1、US9、US10：Normal 的 `:bg yellow` 塗游標格、進 undo、弄髒文件。
    let mut h = Harness::new(80, 20);
    h.state.place_cursor(1, 1);
    assert!(!h.state.is_dirty());

    type_cmd(&mut h, "bg yellow");

    assert_eq!(h.state.cell_fill(1, 1), Some(Fill::from_rgb(YELLOW)));
    assert_eq!(h.state.status(), Some("已填色 B2"));
    assert!(h.state.is_dirty(), "a fill is file content: :q must block");
    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(h.state.last_undo_label(), Some("填色"));
    assert!(
        !type_cmd(&mut h, "q"),
        "an unsaved fill must keep :q from quitting"
    );
    assert_eq!(
        h.state.status(),
        Some("未存檔變更，先 :w 存檔或 :wq 存檔離開")
    );

    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.cell_fill(1, 1), None, "u restores the fill");
    assert!(!h.state.is_dirty(), "undo back to the baseline is clean");
    h.press_with_mods(KeyCode::Char('r'), crossterm::event::KeyModifiers::CONTROL);
    assert_eq!(
        h.state.cell_fill(1, 1),
        Some(Fill::from_rgb(YELLOW)),
        "Ctrl-R reapplies the fill"
    );
}

#[test]
fn bg_accepts_case_insensitive_names_hex_with_or_without_hash() {
    // US2、US4：色名大小寫不拘、`#RRGGBB` 可省 `#`。
    let mut h = Harness::new(80, 20);
    type_cmd(&mut h, "bg #FFC7CE");
    assert_eq!(h.state.cell_fill(0, 0), Some(Fill::from_rgb(RED)));
    type_cmd(&mut h, "bg ffc7ce");
    assert_eq!(h.state.cell_fill(0, 0), Some(Fill::from_rgb(RED)));
    type_cmd(&mut h, "bg GrEeN");
    assert_eq!(
        h.state.cell_fill(0, 0),
        Some(Fill::from_rgb(0xC6EFCE)),
        "names are case-insensitive"
    );
}

#[test]
fn bg_every_colour_name_lands_the_documented_rgb() {
    // #204：原本釘在 `AppState::parse_colour_spec` 的色名表改由命令層釘住——
    // 七個色名的逐字 RGB 是使用者看到的結果，不是私有 helper 的形狀。
    let names = [
        ("red", 0xFFC7CE),
        ("orange", 0xFCE4D6),
        ("yellow", 0xFFEB9C),
        ("green", 0xC6EFCE),
        ("blue", 0xBDD7EE),
        ("purple", 0xD9D2E9),
        ("gray", 0xD9D9D9),
    ];
    let mut h = Harness::new(80, 20);
    for (name, rgb) in names {
        type_cmd(&mut h, &format!("bg {name}"));
        assert_eq!(h.state.cell_fill(0, 0), Some(Fill::from_rgb(rgb)), "{name}");
    }
}

#[test]
fn bg_none_clears_a_visual_selection() {
    // US3：`:bg none` 清除選取內的填色；成功後退 Visual。
    let mut h = Harness::new(80, 20);
    select_rect(&mut h, 0, 0, 1, 2);
    type_cmd(&mut h, "bg green");
    assert_eq!(h.state.status(), Some("已填色 A1:C2"));
    for row in 0..=1 {
        for col in 0..=2 {
            assert_eq!(
                h.state.cell_fill(row, col),
                Some(Fill::from_rgb(0xC6EFCE)),
                "({row},{col}) must be filled"
            );
        }
    }
    assert_eq!(
        h.state.undo_depth(),
        1,
        "one commit for the whole rectangle"
    );

    select_rect(&mut h, 0, 0, 1, 2);
    type_cmd(&mut h, "bg none");
    assert_eq!(h.state.status(), Some("已清除填色 A1:C2"));
    for row in 0..=1 {
        for col in 0..=2 {
            assert_eq!(h.state.cell_fill(row, col), None, "({row},{col}) cleared");
        }
    }
}

#[test]
fn bg_failure_leaves_the_workbook_history_and_selection_untouched() {
    // US1 的失敗面：未知顏色與格式錯都不提交；訊息逐字。
    let mut h = Harness::new(80, 20);
    select_rect(&mut h, 0, 0, 1, 1);
    type_cmd(&mut h, "bg yellow");
    let depth = h.state.undo_depth();
    let fills: Vec<_> = (0..2)
        .flat_map(|row| (0..2).map(move |col| (row, col)))
        .map(|(row, col)| h.state.cell_fill(row, col))
        .collect();

    assert!(!type_cmd(&mut h, "bg chartreuse"));
    assert_eq!(h.state.status(), Some("未知顏色：chartreuse"));
    assert!(!type_cmd(&mut h, "bg #12345"));
    assert_eq!(h.state.status(), Some("顏色要 #RRGGBB"));

    assert_eq!(h.state.undo_depth(), depth, "a failure records no history");
    let after: Vec<_> = (0..2)
        .flat_map(|row| (0..2).map(move |col| (row, col)))
        .map(|(row, col)| h.state.cell_fill(row, col))
        .collect();
    assert_eq!(after, fills, "a failure must not touch any fill");
}

#[test]
fn bare_bg_reports_the_cursor_fill_without_changing_anything() {
    // US5：裸 `:bg` 只報告游標格的填色，不提交、不入歷史。
    let mut h = Harness::new(80, 20);
    h.state.place_cursor(1, 1);
    assert!(!type_cmd(&mut h, "bg"));
    assert_eq!(h.state.status(), Some("B2：無填色"));
    assert_eq!(h.state.undo_depth(), 0);

    type_cmd(&mut h, "bg #FFC7CE");
    assert!(!type_cmd(&mut h, "bg"));
    assert_eq!(h.state.status(), Some("B2：#FFC7CE"));
    assert_eq!(h.state.undo_depth(), 1, "the report is not a commit");
}

#[test]
fn bg_in_visual_fills_the_rectangle_and_leaves_visual() {
    // US1：Visual 的 `:bg` 套用整個選取矩形，成功後退 Visual、游標不動。
    let mut h = Harness::new(80, 20);
    select_rect(&mut h, 1, 1, 2, 2);
    type_cmd(&mut h, "bg blue");
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.selection().anchor, None);
    assert_eq!(h.state.cursor(), (2, 2), "fill must not move the cursor");
    assert_eq!(h.state.status(), Some("已填色 B2:C3"));
    for row in 1..=2 {
        for col in 1..=2 {
            assert_eq!(h.state.cell_fill(row, col), Some(Fill::from_rgb(0xBDD7EE)));
        }
    }
}

#[test]
fn dot_repeats_bg_on_the_current_selection() {
    // US14：`.` 重播上一次 `:bg`（命令重播，不是效果重播）。
    let mut h = Harness::new(80, 20);
    h.state.place_cursor(0, 0);
    type_cmd(&mut h, "bg red");
    h.state.place_cursor(2, 0);
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.cell_fill(2, 0), Some(Fill::from_rgb(RED)));
    assert_eq!(h.state.status(), Some("已填色 A3"));

    // `.` 只在 Normal 綁定（大會 `s` 與 `.` 僅 Normal）；重播落在目前的
    // 游標格，不重新框選。
    h.state.place_cursor(4, 1);
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.cell_fill(4, 1), Some(Fill::from_rgb(RED)));
    assert_eq!(h.state.status(), Some("已填色 B5"));
}

#[test]
fn a_noop_bg_still_becomes_the_replay_command() {
    // #200：`:bg` 成功即記 Repeat::FillColour，即使目標已是同色；否則 `.` 會重播
    // 更早的另一個動作（這裡先 `>` 加寬欄，再用 no-op 填色蓋掉它）。
    let mut h = Harness::new(80, 20);
    h.state.place_cursor(0, 0);
    type_cmd(&mut h, "bg red");
    h.press(KeyCode::Char('>'));
    let width = h.state.col_width(0);
    // 目標是同一個 A1：再塗一次是同色 no-op。
    type_cmd(&mut h, "bg red");
    assert_eq!(
        h.state.col_width(0),
        width,
        "the no-op fill changes no cell"
    );

    h.state.place_cursor(1, 1);
    h.press(KeyCode::Char('.'));
    assert_eq!(
        h.state.cell_fill(1, 1),
        Some(Fill::from_rgb(RED)),
        ". must replay :bg red, not the earlier column widen"
    );
    assert_eq!(
        h.state.col_width(0),
        width,
        "the widen must not be replayed"
    );
}

#[test]
fn bg_with_the_cursor_on_a_covered_cell_fills_the_anchor() {
    // #200：覆蓋格跳過；游標停在覆蓋格時套到該合併區域的錨點。
    let mut h = Harness::new(80, 20);
    h.state.stage_cell(0, 0, Cell::from_input("title"));
    select_rect(&mut h, 0, 0, 1, 1);
    type_cmd(&mut h, "merge");
    h.state.place_cursor(0, 1); // B2 是 A1:B2 的覆蓋格（情境 hook）

    type_cmd(&mut h, "bg blue");

    assert_eq!(
        h.state.cell_fill(0, 0),
        Some(Fill::from_rgb(0xBDD7EE)),
        "the cursor's merge anchor gets the fill"
    );
    assert_eq!(
        h.state.cell_fill(1, 1),
        None,
        "the covered cell itself stays without a fill"
    );
    assert_eq!(h.state.status(), Some("已填色 A1:B2"));
}

#[test]
fn dot_reports_no_repeatable_action_without_a_previous_bg() {
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.status(), Some("無可重複的動作"));
}

// ---- 填色是檔案內容：值的編輯不留失（#200） ----

#[test]
fn fill_survives_clear_and_edit_and_new_values() {
    // US12：`s` 清空內容後填色還在；輸入新值後填色還在。
    let mut h = Harness::new(80, 20);
    h.state.stage_cell(0, 0, Cell::from_input("old"));
    h.state.place_cursor(0, 0);
    type_cmd(&mut h, "bg yellow");

    h.press(KeyCode::Char('s'));
    assert_eq!(h.state.mode(), Mode::Insert);
    h.press(KeyCode::Enter);
    assert_eq!(h.state.value(0, 0), Value::Empty, "s clears the content");
    assert_eq!(
        h.state.cell_fill(0, 0),
        Some(Fill::from_rgb(YELLOW)),
        "clearing content must keep the fill"
    );

    h.state.place_cursor(0, 0);
    h.press(KeyCode::Char('s'));
    for ch in "new".chars() {
        h.press(KeyCode::Char(ch));
    }
    h.press(KeyCode::Enter);
    assert_eq!(h.state.value(0, 0), Value::Text("new".to_string()));
    assert_eq!(
        h.state.cell_fill(0, 0),
        Some(Fill::from_rgb(YELLOW)),
        "typing a new value must keep the fill"
    );
}

#[test]
fn range_edit_keeps_each_target_fill() {
    // Visual `i`／`a` 逐格重建內容，填色跟著各自的目標格留下。
    let mut h = Harness::new(80, 20);
    h.state.stage_cell(0, 0, Cell::from_input("a"));
    h.state.stage_cell(0, 1, Cell::from_input("b"));
    h.state.place_cursor(0, 0);
    type_cmd(&mut h, "bg yellow");
    h.state.place_cursor(0, 1);
    type_cmd(&mut h, "bg green");

    select_rect(&mut h, 0, 0, 0, 1);
    h.press(KeyCode::Char('i'));
    h.press(KeyCode::Char('X'));
    h.press(KeyCode::Enter);

    assert_eq!(h.state.value(0, 0), Value::Text("Xa".to_string()));
    assert_eq!(h.state.value(0, 1), Value::Text("Xb".to_string()));
    assert_eq!(h.state.cell_fill(0, 0), Some(Fill::from_rgb(YELLOW)));
    assert_eq!(h.state.cell_fill(0, 1), Some(Fill::from_rgb(0xC6EFCE)));
}

#[test]
fn yank_and_paste_carry_the_fill_and_paste_overwrites_the_target() {
    // US11：`y`／`p` 帶填色；貼上區內「來源沒有的格」清掉目標填色。
    let mut h = Harness::new(80, 20);
    h.state.stage_cell(0, 0, Cell::from_input("marked"));
    h.state.place_cursor(0, 0);
    type_cmd(&mut h, "bg red");

    h.press(KeyCode::Char('y'));
    h.state.place_cursor(2, 1);
    h.press(KeyCode::Char('p'));
    assert_eq!(h.state.value(2, 1), Value::Text("marked".to_string()));
    assert_eq!(h.state.cell_fill(2, 1), Some(Fill::from_rgb(RED)));

    // 目標原本有填色、來源是空剪貼簿格：貼上清掉目標填色（與清值一致）。
    h.state.place_cursor(4, 0);
    type_cmd(&mut h, "bg green");
    h.state.place_cursor(0, 3);
    h.press(KeyCode::Char('y'));
    h.state.place_cursor(4, 0);
    h.press(KeyCode::Char('p'));
    assert_eq!(
        h.state.cell_fill(4, 0),
        None,
        "pasting a blank source cell clears the target fill"
    );
}

#[test]
fn fill_series_inherits_the_seed_fill() {
    // US13：`:fill` 產生的格繼承種子填色（單一種子即整條同色）。
    let mut h = Harness::new(80, 20);
    h.state.stage_cell(0, 0, Cell::from_input("1"));
    h.state.stage_cell(1, 0, Cell::from_input("2"));
    h.state.place_cursor(0, 0);
    type_cmd(&mut h, "bg yellow");

    select_rect(&mut h, 0, 0, 5, 0);
    h.press(KeyCode::Char('f'));
    for row in 2..=5 {
        assert_eq!(
            h.state.cell_fill(row, 0),
            Some(Fill::from_rgb(YELLOW)),
            "generated row {} must inherit the seed fill",
            row + 1
        );
    }
}

#[test]
fn structural_changes_move_fills_and_insert_blank_rows() {
    // 插列／刪列把填色帶著走；新列無填色。
    let mut h = Harness::new(80, 20);
    h.state.place_cursor(1, 0);
    type_cmd(&mut h, "bg yellow");

    h.press(KeyCode::Char('r'));
    h.press(KeyCode::Char('i'));
    assert_eq!(h.state.cell_fill(2, 0), Some(Fill::from_rgb(YELLOW)));
    assert_eq!(h.state.cell_fill(1, 0), None, "the inserted row is blank");

    // 刪掉另一列：填色跟著格移到上一列。
    h.state.place_cursor(0, 0);
    h.press(KeyCode::Char('r'));
    h.press(KeyCode::Char('d'));
    assert_eq!(
        h.state.cell_fill(1, 0),
        Some(Fill::from_rgb(YELLOW)),
        "deleting rows carries the fill along"
    );
}

#[test]
fn merge_keeps_the_anchor_fill_and_unmerge_leaves_it() {
    // US17：合併後整區顯示錨點的填色；被覆蓋格的填色丟棄。
    let mut h = Harness::new(80, 20);
    h.state.stage_cell(0, 0, Cell::from_input("title"));
    h.state.place_cursor(0, 0);
    type_cmd(&mut h, "bg red");
    select_rect(&mut h, 0, 0, 0, 2);
    type_cmd(&mut h, "merge");

    assert_eq!(h.state.cell_fill(0, 0), Some(Fill::from_rgb(RED)));
    assert_eq!(h.state.cell_fill(0, 1), None, "covered fills are dropped");

    type_cmd(&mut h, "unmerge");
    assert_eq!(h.state.cell_fill(0, 0), Some(Fill::from_rgb(RED)));
    assert_eq!(h.state.cell_fill(0, 1), None);
}

// ---- 渲染：填色是底層、游標與選取不抹掉它（#200） ----

#[test]
fn filled_cells_show_their_color_and_an_auto_foreground() {
    // US15、US16：淺色底自動黑字、深色底自動白字。
    let mut h = Harness::new(80, 20);
    h.state.stage_cell(0, 0, Cell::from_input("light"));
    h.state.stage_cell(1, 0, Cell::from_input("dark"));
    h.state.place_cursor(0, 0);
    type_cmd(&mut h, "bg #FFEB9C");
    h.state.place_cursor(1, 0);
    type_cmd(&mut h, "bg #000000");
    h.state.place_cursor(5, 3);
    h.render();

    let light = screen_cell(&h, "A", "1");
    assert_eq!(
        cell_bg(&h, light.0, light.1),
        ratatui::style::Color::Rgb(255, 235, 156)
    );
    assert_eq!(cell_fg(&h, light.0, light.1), ratatui::style::Color::Black);

    let dark = screen_cell(&h, "A", "2");
    assert_eq!(
        cell_bg(&h, dark.0, dark.1),
        ratatui::style::Color::Rgb(0, 0, 0)
    );
    assert_eq!(cell_fg(&h, dark.0, dark.1), ratatui::style::Color::White);
}

#[test]
fn cursor_and_selection_keep_the_fill_background() {
    // US15：游標停在有填色的格上時填色不變（以屬性提示）；選取同理。
    let mut h = Harness::new(80, 20);
    h.state.stage_cell(1, 1, Cell::from_input("x"));
    h.state.place_cursor(1, 1);
    type_cmd(&mut h, "bg yellow");
    h.render();

    let at = screen_cell(&h, "B", "2");
    assert_eq!(
        cell_bg(&h, at.0, at.1),
        ratatui::style::Color::Rgb(255, 235, 156),
        "the cursor must not paint over the fill"
    );
    assert!(
        cell_modifier(&h, at.0, at.1)
            == ratatui::style::Modifier::REVERSED | ratatui::style::Modifier::BOLD,
        "the filled cursor cell is marked with REVERSED + BOLD"
    );

    // 選取另一格有填色的格：選取也不抹掉填色。
    h.state.stage_cell(2, 1, Cell::from_input("y"));
    h.state.place_cursor(2, 1);
    type_cmd(&mut h, "bg yellow");
    select_rect(&mut h, 1, 1, 2, 1);
    h.render();
    // 選取區裡的非游標格（B2）：BOLD + UNDERLINED，仍然是填色。
    let selected = screen_cell(&h, "B", "2");
    assert_eq!(
        cell_bg(&h, selected.0, selected.1),
        ratatui::style::Color::Rgb(255, 235, 156),
        "selection must not paint over the fill"
    );
    assert!(
        cell_modifier(&h, selected.0, selected.1)
            == ratatui::style::Modifier::BOLD | ratatui::style::Modifier::UNDERLINED,
        "the filled selected cell is marked with BOLD + UNDERLINED"
    );
    // 選取區的游標格（B3）：游標提示優先，仍是 REVERSED + BOLD。
    let cursor = screen_cell(&h, "B", "3");
    assert_eq!(
        cell_bg(&h, cursor.0, cursor.1),
        ratatui::style::Color::Rgb(255, 235, 156)
    );
    assert!(
        cell_modifier(&h, cursor.0, cursor.1)
            == ratatui::style::Modifier::REVERSED | ratatui::style::Modifier::BOLD,
        "the cursor keeps its hint inside a selection"
    );
}

#[test]
fn insert_text_cursor_stays_visible_on_a_filled_cell() {
    // 回歸：填色格的游標提示是 REVERSED；Insert 時整個編輯格若帶著它，會把
    // 編輯器自己的白底文字游標反轉成黑底，和反轉後的底色混在一起。
    // 進入編輯後，編輯格只留填色底，文字游標由編輯器的 paint 畫。
    let mut h = Harness::new(80, 20);
    h.state.stage_cell(0, 0, Cell::from_input("abc"));
    h.state.place_cursor(0, 0);
    type_cmd(&mut h, "bg yellow");

    h.press(KeyCode::Char('i'));
    h.render();
    let (x, y) = screen_cell(&h, "A", "1");
    assert_eq!(
        cell_bg(&h, x, y),
        ratatui::style::Color::White,
        "the editor draws its text cursor as a white block"
    );
    assert_eq!(
        cell_modifier(&h, x, y),
        ratatui::style::Modifier::empty(),
        "the text cursor carries no cell-level hint"
    );
    // 游標後方的文字仍在填色上，而且沒有被反轉。
    assert_eq!(
        cell_bg(&h, x + 1, y),
        ratatui::style::Color::Rgb(255, 235, 156),
        "text after the cursor keeps the fill background"
    );
    assert_eq!(
        cell_modifier(&h, x + 1, y),
        ratatui::style::Modifier::empty(),
        "the editing cell carries no cell-level hint"
    );

    // `a`（文尾）同樣看得到白底游標。
    h.press(KeyCode::Esc);
    h.press(KeyCode::Char('a'));
    h.render();
    let (x, y) = screen_cell(&h, "A", "1");
    assert_eq!(
        cell_bg(&h, x + 3, y),
        ratatui::style::Color::White,
        "the end-of-line text cursor is a white block too"
    );
    assert_eq!(
        cell_modifier(&h, x + 3, y),
        ratatui::style::Modifier::empty(),
        "the end-of-line cursor carries no cell-level hint"
    );
}

#[test]
fn search_hit_keeps_the_fill_background() {
    // #162／#200：搜尋命中不得抹掉填色；填色格改用屬性提示。
    let mut h = Harness::new(80, 20);
    h.state.stage_cell(0, 0, Cell::from_input("needle"));
    h.state.place_cursor(0, 0);
    type_cmd(&mut h, "bg yellow");
    h.press(KeyCode::Char('/'));
    for ch in "needle".chars() {
        h.press(KeyCode::Char(ch));
    }
    h.press(KeyCode::Enter);
    h.state.place_cursor(3, 3);
    h.render();

    let at = screen_cell(&h, "A", "1");
    assert_eq!(
        cell_bg(&h, at.0, at.1),
        ratatui::style::Color::Rgb(255, 235, 156),
        "the search hit must not paint over the fill"
    );
    assert_eq!(
        cell_fg(&h, at.0, at.1),
        ratatui::style::Color::Black,
        "the auto foreground stays on a filled hit"
    );
    assert!(
        cell_modifier(&h, at.0, at.1)
            == ratatui::style::Modifier::UNDERLINED | ratatui::style::Modifier::BOLD,
        "the filled hit is marked with UNDERLINED + BOLD"
    );
}

#[test]
fn blank_filled_cells_draw_only_the_background() {
    // US8／渲染：空白但有填色的格只畫填色，沒有文字。
    let mut h = Harness::new(80, 20);
    h.state.place_cursor(0, 1);
    type_cmd(&mut h, "bg blue");
    h.state.place_cursor(5, 5);
    h.render();
    let at = screen_cell(&h, "B", "1");
    assert_eq!(
        cell_bg(&h, at.0, at.1),
        ratatui::style::Color::Rgb(189, 215, 238)
    );
    assert_eq!(
        h.terminal.backend().buffer()[(at.0, at.1)].symbol(),
        " ",
        "a blank filled cell draws no text"
    );
}

#[test]
fn merged_region_draws_the_anchor_fill_across_the_area() {
    // US17：合併區域整區顯示錨點的填色。
    let mut h = Harness::new(80, 20);
    h.state.stage_cell(0, 0, Cell::from_input("title"));
    h.state.place_cursor(0, 0);
    type_cmd(&mut h, "bg green");
    select_rect(&mut h, 0, 0, 0, 2);
    type_cmd(&mut h, "merge");
    h.state.place_cursor(4, 4);
    h.render();

    for col in ["A", "B", "C"] {
        let at = screen_cell(&h, col, "1");
        assert_eq!(
            cell_bg(&h, at.0, at.1),
            ratatui::style::Color::Rgb(198, 239, 206),
            "column {col} of the merged region must use the anchor fill"
        );
    }
}

#[test]
fn status_line_reports_fill_command_through_the_screen() {
    // US1：狀態列看得到指令結果（畫面優先的接縫）。
    let mut h = Harness::new(80, 20);
    select_rect(&mut h, 0, 0, 1, 2);
    type_cmd(&mut h, "bg yellow");
    h.render();
    assert!(compact(&h.buffer_text()).contains(&compact("已填色 A1:C2")));
}

// ---- 存讀往返：xlsx 寫出與讀入（#200） ----

#[test]
fn xlsx_round_trip_keeps_fills_blank_cells_and_merged_anchors() {
    // US6、US7、US8、US17：填色寫進 xlsx、重開還在；空白有填色的格與合併
    // 區域的錨點都往返。
    let path = tmp_path("cell-fill-roundtrip.xlsx");
    let mut h = Harness::new(80, 20);
    h.state.stage_cell(0, 0, Cell::from_input("1"));
    h.state.place_cursor(0, 0);
    type_cmd(&mut h, "bg #FFC7CE");
    h.state.place_cursor(1, 1);
    type_cmd(&mut h, "bg green");
    h.state.stage_cell(4, 0, Cell::from_input("title"));
    h.state.place_cursor(4, 0);
    type_cmd(&mut h, "bg blue");
    select_rect(&mut h, 4, 0, 4, 2);
    type_cmd(&mut h, "merge");

    assert!(!type_cmd(&mut h, &format!("w {}", path.display())));
    assert!(path.exists(), "the first write must create the file");
    assert!(!h.state.is_dirty());

    let mut back = Harness::new(80, 20);
    assert!(!type_cmd(&mut back, &format!("e {}", path.display())));
    assert_eq!(back.state.cell_fill(0, 0), Some(Fill::from_rgb(RED)));
    assert_eq!(
        back.state.cell_fill(1, 1),
        Some(Fill::from_rgb(0xC6EFCE)),
        "a blank filled cell round-trips"
    );
    assert_eq!(
        back.state.value(1, 1),
        Value::Empty,
        "the blank filled cell stays blank"
    );
    assert_eq!(back.state.cell_fill(4, 0), Some(Fill::from_rgb(0xBDD7EE)));
    assert_eq!(
        back.state.cell_fill(4, 1),
        None,
        "the merged region only stores the anchor fill"
    );

    // 游標留在看得見 A–C 欄的位置，避免水平捲動把比對欄推出畫面。
    back.state.place_cursor(9, 3);
    back.render();
    for col in ["A", "B", "C"] {
        let at = screen_cell(&back, col, "5");
        assert_eq!(
            cell_bg(&back, at.0, at.1),
            ratatui::style::Color::Rgb(189, 215, 238),
            "the reopened merged region must paint the anchor fill in column {col}"
        );
    }
    let _ = std::fs::remove_file(&path);
}

#[test]
fn xlsx_round_trip_keeps_date_and_wrap_content_next_to_the_fill() {
    // US6：日期與自動換行必須和填色一起往返（同一個 xlsx Format）。
    let path = tmp_path("cell-fill-date-wrap.xlsx");
    let mut h = Harness::new(80, 20);
    h.state.stage_cell(0, 0, Cell::from_input("2024-02-29"));
    h.state.place_cursor(0, 0);
    type_cmd(&mut h, "bg yellow");
    h.state.stage_cell(1, 0, Cell::from_input("a\nb"));
    h.state.place_cursor(1, 0);
    type_cmd(&mut h, "bg blue");

    assert!(!type_cmd(&mut h, &format!("w {}", path.display())));
    let mut back = Harness::new(80, 20);
    assert!(!type_cmd(&mut back, &format!("e {}", path.display())));
    assert_eq!(
        back.state.value(0, 0),
        Value::Date("2024-02-29".to_string()),
        "the date number format must survive on the filled format"
    );
    assert_eq!(back.state.cell_fill(0, 0), Some(Fill::from_rgb(YELLOW)));
    assert_eq!(
        back.state.value(1, 0),
        Value::Text("a\nb".to_string()),
        "the in-cell line break must stay text"
    );
    assert_eq!(back.state.cell_fill(1, 0), Some(Fill::from_rgb(0xBDD7EE)));
    let _ = std::fs::remove_file(&path);
}

#[test]
fn opening_a_huge_fill_range_discloses_the_skipped_scan() {
    // US21：填色範圍過大只降級並揭露，開檔不失敗、值照常。
    use rust_xlsxwriter::{Color as XColor, Format, Workbook as XWorkbook};
    let path = tmp_path("cell-fill-scan.xlsx");
    {
        let mut wb = XWorkbook::new();
        let ws = wb.add_worksheet();
        ws.set_name("Sheet1").expect("sheet name");
        let fmt = Format::new().set_background_color(XColor::RGB(0xBDD7EE));
        ws.write_blank(0, 0, &fmt).expect("first blank filled cell");
        ws.write_blank(
            (crate::model::MAX_ROWS - 1) as u32,
            (crate::model::MAX_COLS - 1) as u16,
            &fmt,
        )
        .expect("last blank filled cell");
        wb.save(&path).expect("save fixture");
    }
    let mut h = Harness::new(120, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));
    let status = h.state.status().expect("opening sets a status");
    assert!(
        status.contains("樣式範圍過大，略過 1 張表"),
        "the degradation must be disclosed: {status}"
    );
    assert_eq!(
        h.state.cell_fill(0, 0),
        Some(Fill::from_rgb(0xBDD7EE)),
        "fills seen before the cap still load"
    );
    let _ = std::fs::remove_file(&path);
}

// ---- CSV 揭露：填色會丟（#200） ----

#[test]
fn csv_save_discloses_fill_loss_and_keeps_fill_only_cells_out_of_the_payload() {
    // US20：存成 CSV 時提醒填色會丟；只有填色的格不撐開列或欄。
    let path = tmp_path("cell-fill-loss.csv");
    let mut h = Harness::new(80, 20);
    h.state.stage_cell(0, 0, Cell::from_input("x"));
    h.state.place_cursor(0, 0);
    type_cmd(&mut h, "bg yellow");
    h.state.place_cursor(1, 2);
    type_cmd(&mut h, "bg green");

    assert!(!type_cmd(&mut h, &format!("w {}", path.display())));
    assert_eq!(h.state.status(), Some("CSV 不保留填色。再 :w 確認"));
    assert!(!path.exists(), "the disclosure must not write");
    assert!(!type_cmd(&mut h, &format!("w {}", path.display())));
    assert_eq!(
        h.state.status(),
        Some(format!("已存檔 {}", path.display()).as_str())
    );
    assert_eq!(
        std::fs::read(&path).unwrap(),
        b"x\n",
        "the fill-only cell must not add a row, column or comma"
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn csv_fill_disclosure_compresses_the_crowded_sentence() {
    // US20＋spec §5：四類損失同時存在時壓縮成一句，仍放得進 100 欄。
    let path = tmp_path("cell-fill-loss-all.csv");
    let mut h = Harness::new(120, 20);
    h.state.stage_cell(0, 0, Cell::from_input("=1+1"));
    h.state.place_cursor(0, 0);
    type_cmd(&mut h, "bg yellow");
    select_rect(&mut h, 0, 0, 0, 2);
    type_cmd(&mut h, "merge");
    assert!(!type_cmd(&mut h, "sheetnew Extra"));
    // 回到第一張表：CSV 損失只看作用中工作表。
    h.press(KeyCode::Char('g'));
    h.press(KeyCode::Char('T'));

    assert!(!type_cmd(&mut h, &format!("w {}", path.display())));
    assert_eq!(
        h.state.status(),
        Some("CSV 只寫作用中工作表的值；其餘 1 張、公式、合併與填色不存。再 :w 確認")
    );
    assert!(!path.exists());
}
