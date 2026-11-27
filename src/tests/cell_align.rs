//! 水平對齊（ADR-0060）：`:align` 指令、檔案內容、方向性溢出、xlsx 往返、
//! CSV 揭露與編輯窗格。
//!
//! 只斷言外部行為：腳本化按鍵 → 格對齊、狀態列、模式、選取、undo 與存讀結果。
//! 排版的切片規則由 `src/ui/row.rs` 的單元測試釘住，xlsx 的抽取器在
//! `src/xlsx.rs`，`FormatKey` 的快取在 `src/io.rs`。

use crossterm::event::KeyCode;

use crate::model::{Align, Cell};
use crate::test_support::{Harness, put_text, select_rect, tmp_path, type_cmd};
use crate::vim::Mode;

// ---- `:align` 指令（ADR-0060） ----

#[test]
fn align_centers_the_cursor_cell_and_enters_history() {
    // Normal 的 `:align center` 設游標格、進 undo、弄髒文件。
    let mut h = Harness::new(80, 20);
    h.state.place_cursor(1, 1);
    assert!(!h.state.is_dirty());

    type_cmd(&mut h, "align center");

    assert_eq!(h.state.cell_alignment(1, 1), Some(Align::Center));
    assert_eq!(h.state.status(), Some("已置中 B2"));
    assert!(
        h.state.is_dirty(),
        "alignment is file content: :q must block"
    );
    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(h.state.last_undo_label(), Some("對齊"));

    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.cell_alignment(1, 1), None, "u restores the cell");
    assert!(!h.state.is_dirty(), "undo back to the baseline is clean");
    h.press_with_mods(KeyCode::Char('r'), crossterm::event::KeyModifiers::CONTROL);
    assert_eq!(
        h.state.cell_alignment(1, 1),
        Some(Align::Center),
        "Ctrl-R reapplies the alignment"
    );
}

#[test]
fn align_accepts_every_value_case_insensitively() {
    // left／center／right 大小寫不拘；`none` 清除。
    let mut h = Harness::new(80, 20);
    for (spec, expected, status) in [
        ("left", Align::Left, "已靠左 A1"),
        ("CENTER", Align::Center, "已置中 A1"),
        ("Right", Align::Right, "已靠右 A1"),
    ] {
        type_cmd(&mut h, &format!("align {spec}"));
        assert_eq!(h.state.cell_alignment(0, 0), Some(expected), "{spec}");
        assert_eq!(h.state.status(), Some(status), "{spec}");
    }
    type_cmd(&mut h, "align NONE");
    assert_eq!(h.state.cell_alignment(0, 0), None);
    assert_eq!(h.state.status(), Some("已清除對齊 A1"));
}

#[test]
fn align_left_is_stored_rather_than_cleared() {
    // ADR-0060 §2：未設定與明設靠左在畫面上相同、在檔案裡不同，所以
    // `:align left` 必須留下 `Some(Left)`，`:align none` 才是清除。
    let mut h = Harness::new(80, 20);
    type_cmd(&mut h, "align left");
    assert_eq!(h.state.cell_alignment(0, 0), Some(Align::Left));
    assert!(!type_cmd(&mut h, "align"));
    assert_eq!(h.state.status(), Some("A1：靠左"));
}

#[test]
fn align_rejects_an_unknown_value_without_touching_anything() {
    // 未知值不提交、不入歷史，訊息逐字。
    let mut h = Harness::new(80, 20);
    select_rect(&mut h, 0, 0, 1, 1);
    type_cmd(&mut h, "align right");
    let depth = h.state.undo_depth();
    let before: Vec<_> = (0..2)
        .flat_map(|row| (0..2).map(move |col| (row, col)))
        .map(|(row, col)| h.state.cell_alignment(row, col))
        .collect();

    assert!(!type_cmd(&mut h, "align middle"));

    assert_eq!(h.state.status(), Some("未知對齊：middle"));
    assert_eq!(h.state.undo_depth(), depth, "a failure records no history");
    let after: Vec<_> = (0..2)
        .flat_map(|row| (0..2).map(move |col| (row, col)))
        .map(|(row, col)| h.state.cell_alignment(row, col))
        .collect();
    assert_eq!(after, before, "a failure must not touch any cell");
}

#[test]
fn bare_align_reports_the_cursor_alignment() {
    // 裸命令只報告游標格，不提交、不入歷史。
    let mut h = Harness::new(80, 20);
    h.state.place_cursor(1, 1);
    assert!(!type_cmd(&mut h, "align"));
    assert_eq!(h.state.status(), Some("B2：未設定"));
    assert_eq!(h.state.undo_depth(), 0);

    type_cmd(&mut h, "align right");
    assert!(!type_cmd(&mut h, "align"));
    assert_eq!(h.state.status(), Some("B2：靠右"));
    assert_eq!(h.state.undo_depth(), 1, "the report is not a commit");
}

#[test]
fn align_in_visual_applies_the_rectangle_and_leaves_visual() {
    // Visual 的 `:align` 套用整個選取矩形，成功後退 Visual、游標不動。
    let mut h = Harness::new(80, 20);
    select_rect(&mut h, 1, 1, 2, 2);

    type_cmd(&mut h, "align center");

    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.selection().anchor, None);
    assert_eq!(h.state.cursor(), (2, 2), "align must not move the cursor");
    assert_eq!(h.state.status(), Some("已置中 B2:C3"));
    for row in 1..=2 {
        for col in 1..=2 {
            assert_eq!(h.state.cell_alignment(row, col), Some(Align::Center));
        }
    }
}

#[test]
fn dot_repeats_align_on_the_current_selection() {
    // `.` 重播上一次 `:align`（命令重播，不是效果重播）。
    let mut h = Harness::new(80, 20);
    h.state.place_cursor(0, 0);
    type_cmd(&mut h, "align right");
    h.state.place_cursor(2, 0);
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.cell_alignment(2, 0), Some(Align::Right));
    assert_eq!(h.state.status(), Some("已靠右 A3"));
}

#[test]
fn a_noop_align_still_becomes_the_replay_command() {
    // 成功即記 Repeat::Align，即使目標已是同值；否則 `.` 會重播更早的另一個
    // 動作（這裡先 `>` 加寬欄，再用 no-op 對齊蓋掉它）。
    let mut h = Harness::new(80, 20);
    h.state.place_cursor(0, 0);
    type_cmd(&mut h, "align center");
    h.press(KeyCode::Char('>'));
    let width = h.state.col_width(0);
    // A1 已是置中：再設一次是同值 no-op。
    type_cmd(&mut h, "align center");
    assert_eq!(h.state.col_width(0), width, "the no-op changes no cell");

    h.state.place_cursor(1, 1);
    h.press(KeyCode::Char('.'));
    assert_eq!(
        h.state.cell_alignment(1, 1),
        Some(Align::Center),
        ". must replay :align center, not the earlier column widen"
    );
    assert_eq!(
        h.state.col_width(0),
        width,
        "the widen must not be replayed"
    );
}

#[test]
fn align_on_a_covered_cell_sets_the_merge_anchor() {
    // 覆蓋格沒有自己的內容：游標停在覆蓋格時套到該合併區域的錨點。
    let mut h = Harness::new(80, 20);
    h.state.stage_cell(0, 0, Cell::from_input("title"));
    select_rect(&mut h, 0, 0, 1, 1);
    type_cmd(&mut h, "merge");
    h.state.place_cursor(0, 1); // B2 是 A1:B2 的覆蓋格

    type_cmd(&mut h, "align right");

    assert_eq!(
        h.state.cell_alignment(0, 0),
        Some(Align::Right),
        "the anchor gets the alignment"
    );
    assert_eq!(
        h.state.cell_alignment(1, 1),
        None,
        "the covered cell itself stays unset"
    );
    assert_eq!(h.state.status(), Some("已靠右 A1:B2"));
}

#[test]
fn align_none_with_nothing_to_clear_commits_nothing() {
    // 清除走稀疏格：沒有可清的格仍然是成功，但不入歷史；`.` 仍可重播。
    let mut h = Harness::new(80, 20);
    type_cmd(&mut h, "align none");
    assert_eq!(h.state.status(), Some("已清除對齊 A1"));
    assert_eq!(h.state.undo_depth(), 0);
    assert!(!h.state.is_dirty(), "clearing nothing changes nothing");
}

// ---- 對齊是檔案內容：搬運與編輯 ----

#[test]
fn value_edits_keep_the_alignment() {
    // 對齊掛在樣式上：改值不走樣式，`i` 重打與範圍編輯都保留它。
    let mut h = Harness::new(80, 20);
    h.state.stage_cell(0, 0, Cell::from_input("old"));
    h.state.place_cursor(0, 0);
    type_cmd(&mut h, "align center");
    h.press(KeyCode::Char('i'));
    h.press(KeyCode::Char('!'));
    h.press(KeyCode::Esc);
    assert_eq!(h.state.cell_alignment(0, 0), Some(Align::Center));
    assert_eq!(
        h.state.value(0, 0),
        crate::model::Value::Text("!old".into())
    );
}

#[test]
fn structural_inserts_move_the_alignment_and_new_cells_are_unaligned() {
    // 插列把對齊跟著格搬走；插進來的新列沒有對齊。
    let mut h = Harness::new(80, 20);
    h.state.stage_cell(0, 0, Cell::from_input("a"));
    h.state.place_cursor(0, 0);
    type_cmd(&mut h, "align right");

    h.press(KeyCode::Char('r'));
    h.press(KeyCode::Char('i'));

    assert_eq!(h.state.cell_alignment(1, 0), Some(Align::Right));
    assert_eq!(
        h.state.cell_alignment(0, 0),
        None,
        "the new row is unaligned"
    );
}

#[test]
fn clearing_content_keeps_the_alignment() {
    // `s` 清內容、留樣式（與填色、字色相同的搬運規則）。
    let mut h = Harness::new(80, 20);
    h.state.stage_cell(0, 0, Cell::from_input("x"));
    h.state.place_cursor(0, 0);
    type_cmd(&mut h, "align center");

    h.press(KeyCode::Char('s'));
    h.press(KeyCode::Enter);

    assert_eq!(h.state.value(0, 0), crate::model::Value::Empty);
    assert_eq!(h.state.cell_alignment(0, 0), Some(Align::Center));
}

// ---- 存讀往返：xlsx 寫出與讀入 ----

#[test]
fn xlsx_round_trip_keeps_alignments_blank_cells_and_merged_anchors() {
    // 三個值、空白對齊格與合併錨點都往返；明設靠左也寫 `horizontal="left"`。
    use crate::test_support::xlsx_part;
    let path = tmp_path("cell-align-roundtrip.xlsx");
    let mut h = Harness::new(80, 20);
    h.state.stage_cell(0, 0, Cell::from_input("centre"));
    h.state.place_cursor(0, 0);
    type_cmd(&mut h, "align center");
    h.state.place_cursor(1, 1);
    type_cmd(&mut h, "align right");
    h.state.stage_cell(2, 2, Cell::from_input("left"));
    h.state.place_cursor(2, 2);
    type_cmd(&mut h, "align left");
    h.state.stage_cell(4, 0, Cell::from_input("title"));
    h.state.place_cursor(4, 0);
    select_rect(&mut h, 4, 0, 4, 2);
    type_cmd(&mut h, "merge");
    type_cmd(&mut h, "align right");

    assert!(!type_cmd(&mut h, &format!("w {}", path.display())));
    // `<alignment>` 住在 styles.xml，sheet XML 只看得到 xf 的 `s=`。
    let styles = xlsx_part(&path, "xl/styles.xml");
    for needle in [
        r#"horizontal="center""#,
        r#"horizontal="right""#,
        r#"horizontal="left""#,
    ] {
        assert!(
            styles.contains(needle),
            "the writer must emit {needle}: {styles}"
        );
    }

    let mut back = Harness::new(80, 20);
    assert!(!type_cmd(&mut back, &format!("e {}", path.display())));
    assert_eq!(back.state.cell_alignment(0, 0), Some(Align::Center));
    assert_eq!(
        back.state.cell_alignment(1, 1),
        Some(Align::Right),
        "a blank aligned cell round-trips"
    );
    assert_eq!(back.state.value(1, 1), crate::model::Value::Empty);
    assert_eq!(
        back.state.cell_alignment(2, 2),
        Some(Align::Left),
        "an explicit left survives as its own state"
    );
    assert_eq!(back.state.cell_alignment(4, 0), Some(Align::Right));
    assert_eq!(
        back.state.cell_alignment(4, 1),
        None,
        "the merged region only stores the anchor alignment"
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn xlsx_read_treats_general_and_unsupported_values_as_unset() {
    // general 缺省與 justify 都不是模型的值：讀成未設定，開檔不失敗。
    use rust_xlsxwriter::{Format, FormatAlign, Workbook as XWorkbook};
    let path = tmp_path("cell-align-unsupported.xlsx");
    {
        let mut wb = XWorkbook::new();
        let ws = wb.add_worksheet();
        ws.set_name("Sheet1").expect("sheet name");
        ws.write_string(0, 0, "general").expect("plain cell");
        let justify = Format::new().set_align(FormatAlign::Justify);
        ws.write_string_with_format(1, 0, "justify", &justify)
            .expect("justified cell");
        // wrapText 是 OOXML 的 alignment，但它是本專案的檢視狀態，不是檔案內容。
        let wrapped = Format::new().set_text_wrap();
        ws.write_string_with_format(2, 0, "wrapped", &wrapped)
            .expect("wrapped cell");
        wb.save(&path).expect("save fixture");
    }
    let mut h = Harness::new(80, 20);
    assert!(!type_cmd(&mut h, &format!("e {}", path.display())));
    assert_eq!(h.state.cell_alignment(0, 0), None, "general is unset");
    assert_eq!(h.state.cell_alignment(1, 0), None, "justify is unsupported");
    assert_eq!(
        h.state.cell_alignment(2, 0),
        None,
        "wrap_text is not alignment"
    );
    let _ = std::fs::remove_file(&path);
}

// ---- CSV 揭露：對齊會丟 ----

#[test]
fn csv_save_discloses_alignment_loss_and_keeps_alignment_only_cells_out_of_the_payload() {
    // 只有對齊的格不是 CSV 內容：不撐開列或欄、不產生幽靈逗號；揭露列出對齊。
    use crate::test_support::tmp_path as path_of;
    let path = path_of("cell-align-loss.csv");
    let mut h = Harness::new(80, 20);
    h.state.stage_cell(0, 0, Cell::from_input("x"));
    h.state.place_cursor(0, 0);
    type_cmd(&mut h, "align center");
    h.state.place_cursor(2, 3);
    type_cmd(&mut h, "align right");

    assert!(!type_cmd(&mut h, &format!("w {}", path.display())));
    assert_eq!(
        h.state.status(),
        Some("CSV 不保留對齊。再 :w 確認"),
        "the disclosure must name the alignment loss"
    );
    assert!(!path.exists(), "the disclosure must not write");
    assert!(!type_cmd(&mut h, &format!("w {}", path.display())));
    assert_eq!(
        std::fs::read(&path).unwrap(),
        b"x\n",
        "the alignment-only cell must not add a row, column or comma"
    );
    let _ = std::fs::remove_file(&path);
}

// ---- 渲染：對齊與方向性溢出 ----

#[test]
fn wrap_on_centers_and_right_aligns_each_line_in_the_column() {
    // ADR-0060 §6：自動換行時每一條折行各自在格寬內對齊。
    use crate::test_support::{screen_cell, text_x};
    let mut h = Harness::new(80, 20);
    h.state.stage_cell(0, 0, Cell::from_input("abcde"));
    h.press(KeyCode::Char('W')); // 自動換行
    h.state.place_cursor(0, 0);
    h.render();
    let (_, y) = screen_cell(&h, "A", "1");
    let left = text_x(&h, y, "abcde").expect("the text is on screen");

    type_cmd(&mut h, "align center");
    h.render();
    assert_eq!(
        text_x(&h, y, "abcde"),
        Some(left + 3),
        "5 columns centred in a 12-wide column start 3 columns in"
    );

    type_cmd(&mut h, "align right");
    h.render();
    assert_eq!(
        text_x(&h, y, "abcde"),
        Some(left + 7),
        "right-aligned text is flush with the column's right edge"
    );

    type_cmd(&mut h, "align left");
    h.render();
    assert_eq!(text_x(&h, y, "abcde"), Some(left), "left stays flush left");
}

#[test]
fn wrap_on_centers_a_merged_anchor_across_the_region_width() {
    // 合併區域的可用寬是各欄之和：置中要跨整個區域，不是只在錨點欄。
    use crate::test_support::{screen_cell, text_x};
    let mut h = Harness::new(100, 20);
    h.state.stage_cell(0, 0, Cell::from_input("abc"));
    h.press(KeyCode::Char('W'));
    select_rect(&mut h, 0, 0, 0, 2);
    type_cmd(&mut h, "merge");
    h.render();
    let (_, y) = screen_cell(&h, "A", "1");
    let left = text_x(&h, y, "abc").expect("the anchor text is on screen");

    type_cmd(&mut h, "align center");
    h.render();
    // 36 欄寬的區域放 3 欄的字：置中位移 (36−3)/2 = 16（向下取整）；位移
    // 落在 B 欄，畫面上再多跨過 A、B 之間那一欄字距（COLUMN_SPACING，不承載
    // 字形），所以是 +17。
    assert_eq!(
        text_x(&h, y, "abc"),
        Some(left + 17),
        "the merged anchor centres across A1:C1"
    );
}
#[test]
fn right_aligned_text_spills_left_and_stays_flush_right() {
    // ADR-0060 §7：靠右的 run 以格的右緣為錨往左延伸；B 空，字首落在 B 的右側。
    use crate::test_support::{screen_cell, text_x};
    let mut h = Harness::new(120, 20);
    put_text(&mut h, 0, 2, "0123456789ABCDEF");
    h.state.place_cursor(0, 2);
    type_cmd(&mut h, "align right");
    h.state.place_cursor(5, 0);
    h.render();
    let (bx, y) = screen_cell(&h, "B", "1");
    let (cx, _) = screen_cell(&h, "C", "1");
    assert_eq!(
        text_x(&h, y, "0123"),
        Some(bx + 8),
        "the 4-character head sits flush against C in the borrowed B column"
    );
    assert_eq!(
        text_x(&h, y, "456789ABCDEF"),
        Some(cx),
        "the rest fills C up to its right edge"
    );
}

#[test]
fn centered_text_spills_both_ways() {
    // 置中以格的中央為錨，兩側各自延伸（ADR-0060 §7）。
    use crate::test_support::{screen_cell, text_x};
    let mut h = Harness::new(120, 20);
    put_text(&mut h, 0, 2, "0123456789ABCDEF");
    h.state.place_cursor(0, 2);
    type_cmd(&mut h, "align center");
    h.state.place_cursor(5, 0);
    h.render();
    let (bx, y) = screen_cell(&h, "B", "1");
    let (cx, _) = screen_cell(&h, "C", "1");
    let (dx, _) = screen_cell(&h, "D", "1");
    assert_eq!(text_x(&h, y, "01"), Some(bx + 10), "two columns spill left");
    assert_eq!(
        text_x(&h, y, "23456789ABCD"),
        Some(cx),
        "the middle fills C"
    );
    assert_eq!(text_x(&h, y, "EF"), Some(dx), "the tail spills right");
}

#[test]
fn a_blocked_side_clips_the_head_without_shifting_the_text() {
    // 撞到障礙只裁那一側：B 有值 → 字首消失，尾段仍貼齊 C 的右緣。
    let mut h = Harness::new(120, 20);
    put_text(&mut h, 0, 2, "0123456789ABCDEF");
    put_text(&mut h, 0, 1, "X");
    h.state.place_cursor(0, 2);
    type_cmd(&mut h, "align right");
    h.state.place_cursor(5, 0);
    h.render();
    let text = h.buffer_text();
    assert!(
        text.contains("456789ABCDEF"),
        "the tail must stay visible:\n{text}"
    );
    assert!(
        !text.contains("0123"),
        "the clipped head must not be shifted back into view:\n{text}"
    );
}

#[test]
fn a_center_aligned_text_blocked_on_both_sides_shows_its_middle() {
    // 兩側都被擋：只顯示中段（兩頭都裁），不加省略號。
    let mut h = Harness::new(120, 20);
    put_text(&mut h, 0, 2, "0123456789ABCDEF");
    put_text(&mut h, 0, 1, "L");
    put_text(&mut h, 0, 3, "R");
    h.state.place_cursor(0, 2);
    type_cmd(&mut h, "align center");
    h.state.place_cursor(5, 0);
    h.render();
    let text = h.buffer_text();
    assert!(
        text.contains("23456789ABCD"),
        "C shows the text's middle:\n{text}"
    );
}

#[test]
fn an_empty_active_neighbour_blocks_a_leftward_spill() {
    // 空的游標格仍阻擋溢出：靠右的 run 不能穿過它。
    let mut h = Harness::new(120, 20);
    put_text(&mut h, 0, 2, "0123456789ABCDEF");
    h.state.place_cursor(0, 2);
    type_cmd(&mut h, "align right");
    h.state.place_cursor(0, 1); // B 是空的游標格
    h.render();
    let text = h.buffer_text();
    assert!(text.contains("456789ABCDEF"), "the tail stays:\n{text}");
    assert!(
        !text.contains("0123"),
        "B's activity clips the head:\n{text}"
    );
}

#[test]
fn a_left_spilling_source_off_the_right_edge_still_shows_its_head() {
    // ADR-0060 §7 的鏡射：來源在視窗右側外時，可見的是字首段（位置忠實）。
    let mut h = Harness::new(40, 20);
    put_text(
        &mut h,
        0,
        4,
        "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwx",
    );
    h.state.place_cursor(0, 4);
    type_cmd(&mut h, "align right");
    // 游標要離開這條 run 的路徑：空的游標格會阻擋溢出。
    h.state.place_cursor(2, 0);
    h.render();
    let text = h.buffer_text();
    assert!(
        text.contains("0123456789AB"),
        "the run's head must reach the visible columns:\n{text}"
    );
    assert!(
        !text.contains("hijklmnopqrstuvwx"),
        "the tail is off screen and must not be shifted in:\n{text}"
    );
}

#[test]
fn the_leftmost_source_wins_when_two_runs_compete_for_a_column() {
    // ADR-0060 §7 的仲裁：B 同時被 A 的右伸與 C 的左伸需要，來源欄號小的贏。
    let mut h = Harness::new(120, 20);
    put_text(&mut h, 0, 0, "0123456789abcdefghij");
    put_text(&mut h, 0, 2, "KLMNOPQRSTuvwxyz0123");
    h.state.place_cursor(0, 0);
    type_cmd(&mut h, "align left");
    h.state.place_cursor(0, 2);
    type_cmd(&mut h, "align right");
    h.state.place_cursor(5, 0);
    h.render();
    let text = h.buffer_text();
    assert!(
        text.contains("cdefghij"),
        "A's rightward run keeps the borrowed B column:\n{text}"
    );
    assert!(
        text.contains("STuvwxyz0123"),
        "C's leftward run is clipped at B:\n{text}"
    );
}

#[test]
fn a_right_aligned_merged_anchor_stays_inside_its_region() {
    // 錨點的 run 不得離開自己的區域：靠右貼齊區域右緣，靠左撞區域左緣就裁。
    use crate::test_support::{screen_cell, text_x};
    let mut h = Harness::new(120, 20);
    put_text(&mut h, 0, 0, "abc");
    select_rect(&mut h, 0, 0, 0, 2);
    type_cmd(&mut h, "merge");
    type_cmd(&mut h, "align right");
    h.state.place_cursor(5, 0);
    h.render();
    let (cx, y) = screen_cell(&h, "C", "1");
    assert_eq!(
        text_x(&h, y, "abc"),
        Some(cx + 9),
        "the anchor's text ends at the region's right edge"
    );
}

#[test]
fn edit_pane_aligns_the_buffer_and_puts_the_caret_at_the_cell_edge() {
    // ADR-0060 §10：靠右的格在 Insert 時窗格縮到格寬、文字靠右；游標貼在
    // 格的右緣那一欄時，窗格借右鄰一欄畫它。
    use crate::test_support::screen_cell;
    use ratatui::style::Color;
    let mut h = Harness::new(120, 20);
    put_text(&mut h, 0, 2, "abc");
    h.state.place_cursor(0, 2);
    type_cmd(&mut h, "align right");
    h.press(KeyCode::Char('i'));
    // `i` 從緩衝開頭起編：先跳到行尾，游標才會貼在格的右緣。
    h.press(KeyCode::End);
    h.render();
    let (cx, y) = screen_cell(&h, "C", "1");
    let (dx, _) = screen_cell(&h, "D", "1");
    let buf = h.terminal.backend().buffer();
    assert_eq!(
        buf[(cx + 9, y)].symbol(),
        "a",
        "the buffer text is flush right in C:\n{}",
        h.buffer_text()
    );
    assert_eq!(
        buf[(dx, y)].bg,
        Color::White,
        "the caret borrows the neighbour column at the cell's right edge:\n{}",
        h.buffer_text()
    );
    h.press(KeyCode::Esc);
}

#[test]
fn edit_pane_reserves_a_column_when_no_neighbour_is_available() {
    // 段尾借不到右鄰時，靠右的行保留一欄：游標仍在格內（ADR-0060 §10）。
    use crate::test_support::screen_cell;
    use ratatui::style::Color;
    let mut h = Harness::new(40, 20);
    put_text(&mut h, 0, 2, "abc");
    h.state.place_cursor(0, 2);
    type_cmd(&mut h, "align right");
    h.press(KeyCode::Char('i'));
    h.press(KeyCode::End);
    h.render();
    let (cx, y) = screen_cell(&h, "C", "1");
    let buf = h.terminal.backend().buffer();
    assert_eq!(
        buf[(cx + 11, y)].bg,
        Color::White,
        "the caret stays inside the cell when no column can be borrowed:\n{}",
        h.buffer_text()
    );
    h.press(KeyCode::Esc);
}

#[test]
fn fill_series_inherit_the_seed_alignment() {
    // ADR-0060 §11：`:fill` 產生的格繼承種子的整組樣式。
    let mut h = Harness::new(80, 20);
    h.state.stage_cell(0, 0, Cell::from_input("1"));
    h.state.place_cursor(0, 0);
    type_cmd(&mut h, "align center");
    select_rect(&mut h, 0, 0, 3, 0);

    type_cmd(&mut h, "fill");

    for row in 1..=3 {
        assert_eq!(
            h.state.cell_alignment(row, 0),
            Some(Align::Center),
            "row {row} inherits the seed's alignment"
        );
    }
}

#[test]
fn clipboard_copies_the_alignment() {
    // ADR-0060 §11：剪貼簿存整個 Cell，貼上帶走對齊。
    let mut h = Harness::new(80, 20);
    h.state.stage_cell(0, 0, Cell::from_input("x"));
    h.state.place_cursor(0, 0);
    type_cmd(&mut h, "align right");

    h.press(KeyCode::Char('y'));
    h.press(KeyCode::Char('y'));
    h.state.place_cursor(2, 1);
    h.press(KeyCode::Char('p'));

    assert_eq!(h.state.cell_alignment(2, 1), Some(Align::Right));
    assert_eq!(h.state.value(2, 1), crate::model::Value::Text("x".into()));
}

#[test]
fn a_fitting_aligned_text_does_not_borrow_a_neighbour() {
    // 文字比格窄時位移是欄內空白：B 仍空著，字留在 C 內（ADR-0060 §7）。
    use crate::test_support::{screen_cell, screen_row, text_x};
    let mut h = Harness::new(120, 20);
    put_text(&mut h, 0, 2, "abc");
    h.state.place_cursor(0, 2);
    type_cmd(&mut h, "align right");
    h.state.place_cursor(5, 0);
    h.render();
    let (bx, y) = screen_cell(&h, "B", "1");
    let (cx, _) = screen_cell(&h, "C", "1");
    let row = screen_row(&h, y);
    let b_slice: String = row.chars().skip(bx as usize).take(12).collect();
    assert_eq!(b_slice.trim(), "", "B must stay empty:\n{row}");
    assert_eq!(
        text_x(&h, y, "abc"),
        Some(cx + 9),
        "the text stays flush right inside C:\n{row}"
    );
}

#[test]
fn edit_pane_keeps_the_wide_layout_for_an_explicit_left() {
    // ADR-0060 §10：明設靠左與未設定共用舊版窗格（不縮到格寬），長文字在
    // 編輯中往右鋪到可見右緣。
    use crate::test_support::screen_cell;
    let mut h = Harness::new(120, 20);
    put_text(&mut h, 0, 2, "abcdefghijklmnopqrst");
    h.state.place_cursor(0, 2);
    type_cmd(&mut h, "align left");
    h.press(KeyCode::Char('i'));
    h.press(KeyCode::End);
    h.render();
    let (dx, y) = screen_cell(&h, "D", "1");
    let buf = h.terminal.backend().buffer();
    assert_eq!(
        buf[(dx, y)].symbol(),
        "m",
        "the wide pane reaches D, not a cell-width wrap:\n{}",
        h.buffer_text()
    );
    h.press(KeyCode::Esc);
}

#[test]
fn edit_pane_for_a_right_aligned_cell_extends_left_and_wraps() {
    // 2026-11-27 修訂（Excel 對照）：靠右格的編輯窗格以格的右緣為錨、往左鋪到
    // 同一段的可見左緣，文字依那段寬折行、每行靠右；編輯中看得到全部字。
    use crate::test_support::{row_text, screen_cell};
    let mut h = Harness::new(60, 20);
    let long = "f".repeat(60);
    put_text(&mut h, 0, 2, &long);
    h.state.place_cursor(0, 2);
    type_cmd(&mut h, "align right");
    h.press(KeyCode::Char('i'));
    h.press(KeyCode::End);
    h.render();
    let buf = h.terminal.backend().buffer();
    let total: usize = (0..buf.area.height)
        .map(|y| row_text(buf, y).matches('f').count())
        .sum();
    assert_eq!(
        total,
        60,
        "every character is visible while editing:\n{}",
        h.buffer_text()
    );
    let (cx, y1) = screen_cell(&h, "C", "1");
    let row1 = row_text(buf, y1);
    let leftmost = row1
        .find('f')
        .map(|byte| crate::text::display_width(&row1[..byte]) as u16);
    assert!(
        leftmost.is_some_and(|x| x < cx),
        "the first wrapped line reaches left of the cell:\n{row1}"
    );
    let y2 = y1 + 1;
    let last_f = (0..buf.area.width)
        .rev()
        .find(|&x| buf[(x, y2)].symbol() == "f")
        .unwrap_or_else(|| panic!("the continuation must render:\n{}", h.buffer_text()));
    assert_eq!(
        last_f,
        cx + 11,
        "the continuation is flush with the cell's right edge:\n{}",
        h.buffer_text()
    );
    h.press(KeyCode::Esc);
}
