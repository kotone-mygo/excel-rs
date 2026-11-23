//! 終端機貼上與分段確認。
//!
//! #131 從 `src/tests.rs` 依區域拆出；行為與介面不變。

use crossterm::event::{KeyCode, KeyModifiers};

use crate::editor::Editor;
use crate::model::Workbook;

use crate::test_support::*;
use crate::ui::OverlayKind;
use crate::vim::Mode;

// ---- 終端機貼上與分段確認 ----

#[test]
fn paste_single_line_lands_fully_and_enter_confirms() {
    // #40：3000 字單行一次完整進緩衝；Enter 逐字元落格（不截斷）。
    use crate::model::Value;
    let mut h = Harness::new(80, 20);
    let text = format!("{}ZTAIL", "A".repeat(2995));
    assert_eq!(text.chars().count(), 3000);
    h.press(KeyCode::Char('i'));
    h.paste(&text);
    assert_eq!(h.state.mode(), Mode::Insert, "paste must not change mode");
    assert_eq!(editing(&h.state).text(), text, "paste must land in full");
    assert_eq!(
        editing(&h.state).cursor(),
        3000,
        "cursor must advance to the end"
    );
    assert_eq!(h.state.undo_depth(), 0, "buffer edit must not push undo");
    h.press(KeyCode::Enter);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor(), (1, 0));
    assert_eq!(
        h.state.value(0, 0),
        Value::Text(text),
        "confirmed cell must match paste char-for-char"
    );
    assert_eq!(h.state.undo_depth(), 1, "one confirm = one undo entry");
}

#[test]
fn paste_inserts_from_current_text_cursor_mid_buffer() {
    // #40：文字游標不在文尾時自文字游標處插入，文字游標推進到插入內容之後。
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 0, "Hi");
    h.press(KeyCode::Char('i'));
    h.press(KeyCode::Right); // 文字游標在 H 與 i 之間。
    h.paste("XY");
    assert_eq!(editing(&h.state).text(), "HXYi");
    assert_eq!(editing(&h.state).cursor(), 3);
    h.press(KeyCode::Enter);
    assert_eq!(h.state.cell_text(0, 0), "HXYi");
}

#[test]
fn paste_drops_control_chars_and_keeps_cjk_emoji_whole() {
    // #40：ESC／BS／BEL／DEL 不入緩衝；CJK 與 emoji 以字元完整保留。
    //（定位點／換行的分段鍵義由 #41 測試覆蓋。）
    use crate::model::Value;
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('i'));
    h.paste("公\x1b\x08\x07\x7f文😀");
    assert_eq!(
        h.state.mode(),
        Mode::Insert,
        "paste must never confirm/cancel"
    );
    assert_eq!(editing(&h.state).text(), "公文😀");
    assert_eq!(editing(&h.state).cursor(), 3);
    assert_eq!(editing(&h.state).buffer(), vec!['公', '文', '😀']);
    h.press(KeyCode::Enter);
    assert_eq!(h.state.value(0, 0), Value::Text("公文😀".to_string()));
}

#[test]
fn paste_drops_c1_controls_in_insert_and_cmdline() {
    // #38：C1（U+0080–U+009F）與 DEL 同屬控制字元，Insert 與命令列緩衝
    // 都不得收；一般字元照常保留。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('i'));
    h.paste("a\u{85}b\u{9b}c");
    assert_eq!(editing(&h.state).text(), "abc");
    h.press(KeyCode::Esc);
    h.press(KeyCode::Char(':'));
    h.paste("a\u{85}b\u{9b}c");
    assert_eq!(h.state.cmdline_text(), "abc");
}

#[test]
fn paste_formula_prefix_matches_typing_on_confirm() {
    // #40：`=` 開頭貼上照既有輸入規則成為公式，與逐字打字結果一致。
    use crate::model::Value;
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('i'));
    h.paste("=1+2");
    h.press(KeyCode::Enter);
    let mut typed = Harness::new(80, 20);
    typed.press(KeyCode::Char('i'));
    type_str(&mut typed, "=1+2");
    typed.press(KeyCode::Enter);
    assert_eq!(
        h.state.cell(0, 0),
        typed.state.cell(0, 0),
        "pasted formula must equal typed formula"
    );
    assert_eq!(h.state.value(0, 0), Value::Number(3.0));
}

#[test]
fn paste_renders_full_buffer_without_extra_key() {
    // #40：貼上後第一次 render 即反映緩衝（超長時格內捲動顯示文字游標附近）。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('i'));
    h.paste("hello paste");
    h.render();
    let text = h.buffer_text();
    assert!(
        text.contains("hello paste"),
        "first frame must show buffer:\n{text}"
    );
    assert!(text.contains("[I]"), "must still show Insert mode:\n{text}");

    let mut long = Harness::new(80, 20);
    long.press(KeyCode::Char('i'));
    let long_text = format!("{}ZTAILZ", "A".repeat(2994));
    long.paste(&long_text);
    long.render();
    let text = long.buffer_text();
    assert!(
        text.contains("ZTAILZ"),
        "first frame must show tail near text cursor:\n{text}"
    );
}

#[test]
fn paste_cmdline_and_search_insert_without_executing() {
    // #40：命令列／搜尋只插入一般字元、控制字元忽略，貼上永不代按 Enter。
    let mut h = Harness::new(80, 20);
    // `:q!` 貼上只進緩衝：不執行、不離開、模式不變。
    h.press(KeyCode::Char(':'));
    h.paste("q!\r\n");
    assert_eq!(h.state.mode(), Mode::CommandLine);
    assert_eq!(h.state.cmdline_text(), "q!");
    assert_eq!(h.state.cmdline_cursor(), 2);
    h.render();
    assert!(
        h.buffer_text().contains(":q!"),
        "input line must render pasted buffer:\n{}",
        h.buffer_text()
    );
    h.press(KeyCode::Esc);
    assert_eq!(h.state.mode(), Mode::Normal);
    // 裸 `:q` 亦不執行（不離開）。
    h.press(KeyCode::Char(':'));
    h.paste("q");
    assert_eq!(h.state.mode(), Mode::CommandLine);
    assert_eq!(h.state.cmdline_text(), "q");
    h.press(KeyCode::Esc);
    // 文字游標不在文尾：自 `cmd_cursor` 插入。
    h.press(KeyCode::Char(':'));
    h.press(KeyCode::Char('w'));
    h.press(KeyCode::Left);
    h.paste("XY");
    assert_eq!(h.state.cmdline_text(), "XYw");
    assert_eq!(h.state.cmdline_cursor(), 2);
    h.press(KeyCode::Esc);
    // 控制字元全部忽略。
    h.press(KeyCode::Char(':'));
    h.paste("a\x1b\x08\x07\x7f\t\n\rb");
    assert_eq!(h.state.cmdline_text(), "ab");
    assert_eq!(h.state.cmdline_cursor(), 2);
    h.press(KeyCode::Esc);
    // `/q` 貼上（含 `\r`）：不執行搜尋、格游標不動、無查詢。
    put_cell(&mut h, 1, 1, "q");
    h.place_cursor(0, 0);
    h.press(KeyCode::Char('/'));
    h.paste("q\r");
    assert_eq!(h.state.mode(), Mode::Search);
    assert_eq!(h.state.cmdline_text(), "q");
    assert_eq!(h.state.cursor(), (0, 0));
    assert!(
        h.state.search_query().is_none(),
        "paste must not run search"
    );
    h.press(KeyCode::Esc);
}

/// #41 分段貼上表驅動案例；期望格內容為 `cell_text` 所見（公式為求值
/// 結果），未列出的格不驗。
struct PasteSegCase {
    name: &'static str,
    setup: fn(&mut Harness),
    text: &'static str,
    cells: &'static [((usize, usize), &'static str)],
    cursor: (usize, usize),
    mode: Mode,
    buffer: &'static str,
}

/// 表驅動案例預設前置：自 A1 以空緩衝進 Insert。
fn insert_at_a1(h: &mut Harness) {
    h.press(KeyCode::Char('i'));
}

/// 套用單一分段貼上案例並驗外部可觀察結果；緩衝單行不變量一律驗。
fn assert_paste_seg_case(case: &PasteSegCase) {
    let mut h = Harness::new(80, 20);
    (case.setup)(&mut h);
    h.paste(case.text);
    for ((row, col), want) in case.cells {
        assert_eq!(
            h.state.cell_text(*row, *col),
            *want,
            "{}: cell ({row},{col})",
            case.name
        );
    }
    assert_eq!(h.state.cursor(), case.cursor, "{}: 格游標", case.name);
    assert_eq!(h.state.mode(), case.mode, "{}: 模式", case.name);
    match h.state.editor() {
        Some(editor) => {
            assert_eq!(editor.text(), case.buffer, "{}: 編輯緩衝", case.name);
            assert!(
                editor.buffer().iter().all(|c| *c != '\n' && *c != '\t'),
                "{}: 緩衝必須維持單行: {:?}",
                case.name,
                editor.buffer()
            );
        }
        None => {
            assert_eq!(
                case.mode,
                Mode::Normal,
                "{}: 無編輯器必為 Normal",
                case.name
            );
            assert_eq!(case.buffer, "", "{}: 無編輯器即無緩衝", case.name);
        }
    }
}

#[test]
fn paste_segmentation_table_lands_tab_and_newline_cells() {
    // #41：定位點換欄、換行下移一列並回到貼上起始欄；`\r\n`／孤立 `\r`
    // 正規化為一次換列；空段只移動不寫入；尾端分隔符回 Normal。
    let cases: [PasteSegCase; 16] = [
        PasteSegCase {
            name: "多行逐列",
            setup: insert_at_a1,
            text: "a\nb\nc",
            cells: &[((0, 0), "a"), ((1, 0), "b")],
            cursor: (2, 0),
            mode: Mode::Insert,
            buffer: "c",
        },
        PasteSegCase {
            name: "定位點換欄接換列",
            setup: insert_at_a1,
            text: "a\tb\nc",
            cells: &[((0, 0), "a"), ((0, 1), "b")],
            cursor: (1, 0),
            mode: Mode::Insert,
            buffer: "c",
        },
        PasteSegCase {
            name: "定位點換行混合兩列",
            setup: insert_at_a1,
            text: "a\tb\nc\td",
            cells: &[((0, 0), "a"), ((0, 1), "b"), ((1, 0), "c")],
            cursor: (1, 1),
            mode: Mode::Insert,
            buffer: "d",
        },
        PasteSegCase {
            name: "自 B1 起換行回起始欄",
            setup: |h| {
                h.place_cursor(h.state.cursor().0, 1);
                h.press(KeyCode::Char('i'));
            },
            text: "a\tb\nc",
            cells: &[((0, 1), "a"), ((0, 2), "b")],
            cursor: (1, 1),
            mode: Mode::Insert,
            buffer: "c",
        },
        PasteSegCase {
            name: "CRLF 視為一次換列",
            setup: insert_at_a1,
            text: "a\r\nb",
            cells: &[((0, 0), "a")],
            cursor: (1, 0),
            mode: Mode::Insert,
            buffer: "b",
        },
        PasteSegCase {
            name: "孤立 CR 視為一次換列",
            setup: insert_at_a1,
            text: "a\rb",
            cells: &[((0, 0), "a")],
            cursor: (1, 0),
            mode: Mode::Insert,
            buffer: "b",
        },
        PasteSegCase {
            name: "連續 CR 各為一次換列",
            setup: |h| {
                put_text(h, 1, 0, "keep");
                h.press(KeyCode::Char('i'));
            },
            text: "a\r\r\nb",
            cells: &[((0, 0), "a"), ((1, 0), "keep")],
            cursor: (2, 0),
            mode: Mode::Insert,
            buffer: "b",
        },
        PasteSegCase {
            name: "空段跳列不寫入既有值",
            setup: |h| {
                put_text(h, 1, 0, "keep");
                h.press(KeyCode::Char('i'));
            },
            text: "a\n\nb",
            cells: &[((0, 0), "a"), ((1, 0), "keep")],
            cursor: (2, 0),
            mode: Mode::Insert,
            buffer: "b",
        },
        PasteSegCase {
            name: "空段跳欄不寫入既有值",
            setup: |h| {
                put_text(h, 0, 1, "keep");
                h.press(KeyCode::Char('i'));
            },
            text: "a\t\tb",
            cells: &[((0, 0), "a"), ((0, 1), "keep")],
            cursor: (0, 2),
            mode: Mode::Insert,
            buffer: "b",
        },
        PasteSegCase {
            name: "尾端換行回 Normal",
            setup: insert_at_a1,
            text: "a\n",
            cells: &[((0, 0), "a")],
            cursor: (1, 0),
            mode: Mode::Normal,
            buffer: "",
        },
        PasteSegCase {
            name: "連續尾端分隔符回 Normal",
            setup: insert_at_a1,
            text: "a\n\n",
            cells: &[((0, 0), "a")],
            cursor: (2, 0),
            mode: Mode::Normal,
            buffer: "",
        },
        PasteSegCase {
            name: "尾端換行後控制字元不算內容",
            setup: insert_at_a1,
            text: "a\n\x1b\x08\x7f",
            cells: &[((0, 0), "a")],
            cursor: (1, 0),
            mode: Mode::Normal,
            buffer: "",
        },
        PasteSegCase {
            name: "前導分隔符空緩衝只移動",
            setup: insert_at_a1,
            text: "\nb",
            cells: &[],
            cursor: (1, 0),
            mode: Mode::Insert,
            buffer: "b",
        },
        PasteSegCase {
            name: "前導分隔符先確認既有格文字",
            setup: |h| {
                put_text(h, 0, 0, "x");
                h.press(KeyCode::Char('i'));
            },
            text: "\nb",
            cells: &[((0, 0), "x")],
            cursor: (1, 0),
            mode: Mode::Insert,
            buffer: "b",
        },
        PasteSegCase {
            name: "首段自文字游標插入",
            setup: |h| {
                put_text(h, 0, 0, "hello");
                h.press(KeyCode::Char('i'));
                h.press(KeyCode::Right);
                h.press(KeyCode::Right);
            },
            text: "XY\nZ",
            cells: &[((0, 0), "heXYllo")],
            cursor: (1, 0),
            mode: Mode::Insert,
            buffer: "Z",
        },
        PasteSegCase {
            name: "控制字元忽略且 CJK 完整",
            setup: insert_at_a1,
            text: "公\t文😀\n好",
            cells: &[((0, 0), "公"), ((0, 1), "文😀")],
            cursor: (1, 0),
            mode: Mode::Insert,
            buffer: "好",
        },
    ];
    for case in &cases {
        assert_paste_seg_case(case);
    }
}

#[test]
fn paste_segmentation_final_segment_stays_insert_until_enter() {
    // #41／US2、US3、US27：貼上停在最後一格的 Insert，Enter 才落格並下移；
    // 狀態列即時反映模態與位址（無需補按鍵）。
    use crate::model::Value;
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('i'));
    h.paste("a\nb\nc");
    assert_eq!(h.state.mode(), Mode::Insert);
    assert_eq!(h.state.cursor_a1(), "A3");
    assert_eq!(editing(&h.state).text(), "c");
    assert_eq!(h.state.undo_depth(), 2, "前兩段各確認一筆");
    h.render();
    let text = h.buffer_text();
    assert!(text.contains("[I]"), "狀態列須顯示 Insert:\n{text}");
    assert!(text.contains("Sheet1!A3"), "狀態列須顯示 A3:\n{text}");
    h.press(KeyCode::Enter);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor_a1(), "A4");
    assert_eq!(
        h.state.value(2, 0),
        Value::Text("c".to_string()),
        "Enter 確認最後一段"
    );
    assert_eq!(h.state.undo_depth(), 3, "Enter 確認亦一筆");
}

#[test]
fn paste_segmentation_trailing_separator_ends_normal_without_empty_insert() {
    // #41／US9：尾端分隔符確認後回 Normal；後續鍵走 Normal 移動，不留空 Insert。
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 1, 0, "kept");
    h.press(KeyCode::Char('i'));
    h.paste("a\n");
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor_a1(), "A2");
    assert!(
        h.state.editor().is_none(),
        "尾端分隔符後不得留下編輯工作階段"
    );
    assert_eq!(h.state.cell_text(0, 0), "a");
    assert_eq!(h.state.cell_text(1, 0), "kept", "跳過的格不寫入");
    h.press(KeyCode::Char('j'));
    assert_eq!(h.state.cursor_a1(), "A3", "j 必須是 Normal 移動");
    assert_eq!(h.state.cell_text(1, 0), "kept");
    assert_eq!(h.state.undo_depth(), 1);
}

#[test]
fn paste_segmentation_undo_grain_and_dirty_only_on_change() {
    // #41／US20、US22：每次確認一筆 undo、內容未變不入棧；空段不寫入；
    // 後續段取代目標格既有內容；undo 逐段還原。
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 1, 0, "mid");
    put_text(&mut h, 2, 0, "keep");
    let saved = save_baseline(&mut h);
    h.press(KeyCode::Char('i'));
    h.paste("a\n\nb");
    assert_eq!(h.state.cell_text(0, 0), "a");
    assert_eq!(h.state.cell_text(1, 0), "mid", "空段不得清空既有值");
    assert_eq!(h.state.undo_depth(), 1, "貼上期間只有 A1 確認");
    assert!(h.state.is_dirty(), "真變更標未存檔");
    assert_eq!(h.state.cursor_a1(), "A3");
    assert_eq!(editing(&h.state).text(), "b");
    h.press(KeyCode::Enter);
    assert_eq!(h.state.undo_depth(), 2, "Enter 確認最後一段一筆");
    assert_eq!(h.state.cell_text(2, 0), "b", "後續段取代目標格既有內容");
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.cell_text(2, 0), "keep", "undo 還原被取代的格");
    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(h.state.redo_depth(), 1);
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.cell_text(0, 0), "", "再 undo 還原 A1");
    assert!(!h.state.is_dirty(), "還原到起點清除未存檔旗標");
    let _ = std::fs::remove_file(&saved);
}

#[test]
fn paste_segmentation_noop_confirm_keeps_history_clean() {
    // #41／US22：段落確認內容未變即 no-op——原文保留、不入棧、不動未存檔
    // 旗標；下一次真變更才入棧。
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 0, "a");
    h.press(KeyCode::Char('i'));
    h.press(KeyCode::Delete); // 清成空緩衝，使首段確認與格內容相同。
    h.paste("a\nb");
    assert_eq!(h.state.cell_text(0, 0), "a", "no-op 確認原文保留");
    assert_eq!(h.state.undo_depth(), 0, "no-op 不入棧");
    assert!(!h.state.is_dirty(), "no-op 不動未存檔旗標");
    assert_eq!(h.state.cursor_a1(), "A2");
    assert_eq!(editing(&h.state).text(), "b");
    h.press(KeyCode::Enter);
    assert_eq!(h.state.cell_text(1, 0), "b");
    assert_eq!(h.state.undo_depth(), 1, "下一次確認才入棧");
    assert!(h.state.is_dirty());
}

#[test]
fn paste_segmentation_leading_separator_confirms_pending_edit() {
    // #41／US26：首段前的分隔符先確認既有編輯（先編輯一半再貼上）；
    // 空緩衝則只移動不寫入。
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 0, "x");
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "AB");
    h.paste("\nZ");
    assert_eq!(h.state.cell_text(0, 0), "ABx", "既有編輯先確認落格");
    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(h.state.cursor_a1(), "A2");
    assert_eq!(editing(&h.state).text(), "Z");

    let mut empty = Harness::new(80, 20);
    empty.press(KeyCode::Char('i'));
    empty.paste("\nb");
    assert_eq!(empty.state.cell_text(0, 0), "", "空緩衝只移動不寫入");
    assert_eq!(empty.state.cursor_a1(), "A2");
    assert_eq!(editing(&empty.state).text(), "b");
    assert_eq!(empty.state.undo_depth(), 0, "純移動不入棧");
    assert!(!empty.state.is_dirty());
}

#[test]
fn paste_segmentation_leading_separator_confirms_pending_deletion() {
    // #38／#41：首段未動過的緩衝若與目標格文字不同（此處使用者先刪光），
    // 分隔符先確認這筆待確認的刪除，不讓它被靜默丟棄；續段空緩衝仍只移動
    // 不寫入（US10）。
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 0, "abc");
    h.press(KeyCode::Char('i'));
    h.press(KeyCode::Delete);
    h.press(KeyCode::Delete);
    h.press(KeyCode::Delete);
    assert_eq!(editing(&h.state).text(), "");
    h.paste("\nZ");
    assert_eq!(h.state.cell_text(0, 0), "", "待確認刪除先落格");
    assert_eq!(h.state.undo_depth(), 1, "刪除確認一筆");
    assert_eq!(h.state.cursor_a1(), "A2");
    assert_eq!(editing(&h.state).text(), "Z");
    h.press(KeyCode::Esc); // 取消未確認的 Z（#38 貼上工作階段）。
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.cell_text(0, 0), "abc", "undo 還原刪除");
    assert_eq!(h.state.undo_depth(), 0);

    // 未動過的緩衝與目標格相同：首段 no-op，不寫入、不入棧。
    let mut untouched = Harness::new(80, 20);
    put_text(&mut untouched, 0, 0, "keep");
    untouched.press(KeyCode::Char('i'));
    untouched.paste("\nZ");
    assert_eq!(untouched.state.cell_text(0, 0), "keep");
    assert_eq!(untouched.state.undo_depth(), 0, "未變更不入棧");
    assert_eq!(untouched.state.cursor_a1(), "A2");
    assert_eq!(editing(&untouched.state).text(), "Z");
}

#[test]
fn paste_segmentation_cancel_cancels_last_segment_without_history() {
    // #41／US21：取消最後一段——已確認段落保留、目標格原文不變、歷史不
    // 污染（undo 不增、redo 乾淨）。Insert 既有按鍵表中 `Esc` 為確認停
    // 留、`Ctrl-C` 才是取消；#41 的「Esc 取消」依既有鍵義以 `Ctrl-C` 對
    // 應（按鍵表不改動）。
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 1, 0, "keep");
    h.press(KeyCode::Char('i'));
    h.paste("a\nb");
    assert_eq!(h.state.undo_depth(), 1, "A1 已確認");
    assert_eq!(editing(&h.state).text(), "b");
    h.press_with_mods(KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cell_text(0, 0), "a", "已確認段落保留");
    assert_eq!(h.state.cell_text(1, 0), "keep", "取消段不落格");
    assert_eq!(h.state.undo_depth(), 1, "取消不動歷史");
    assert_eq!(h.state.redo_depth(), 0);
}

#[test]
fn paste_segmentation_esc_cancels_unconfirmed_last_segment() {
    // #38／US4、US21（#41 複核）：貼上後未確認前按 `Esc` 取消最後一段——
    // 已確認段落保留、目標格原文不變、歷史不污染。按鍵翻譯表不改：一般
    // Insert（無貼上）的 `Esc` 仍是確認停留。
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 1, 0, "keep");
    h.press(KeyCode::Char('i'));
    h.paste("a\nb");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cell_text(0, 0), "a", "已確認段落保留");
    assert_eq!(h.state.cell_text(1, 0), "keep", "取消段不落格");
    assert_eq!(h.state.undo_depth(), 1, "取消不動歷史");
    assert_eq!(h.state.redo_depth(), 0);
    assert!(h.state.editor().is_none(), "取消丟棄編輯器");
    assert_eq!(h.state.cursor_a1(), "A2", "取消停留原位");
}

#[test]
fn paste_esc_cancels_single_line_without_history_or_dirty() {
    // #38／US4、US21：單行貼上後 `Esc` 丟棄整段——模型不動、無 undo／redo、
    // 不動未存檔旗標；一般 Insert（無貼上）的 `Esc` 仍確認落格。
    let mut h = Harness::new(80, 20);
    put_text(&mut h, 0, 0, "orig");
    h.press(KeyCode::Char('i'));
    h.paste("discard");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cell_text(0, 0), "orig", "模型不受貼上影響");
    assert!(h.state.editor().is_none(), "取消丟棄編輯器");
    assert_eq!(h.state.undo_depth(), 0, "取消不入歷史");
    assert_eq!(h.state.redo_depth(), 0);
    assert!(!h.state.is_dirty(), "取消不動未存檔旗標");
}

#[test]
fn paste_segmentation_formula_segments_evaluate_like_typing() {
    // #41／US13：每段照既有輸入規則；公式段落格求值、續段保留公式原文。
    use crate::model::Value;
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('i'));
    h.paste("=1+1\n=2+2");
    assert_eq!(h.state.value(0, 0), Value::Number(2.0));
    assert_eq!(h.state.cell_text(0, 0), "2");
    assert_eq!(h.state.cursor_a1(), "A2");
    assert_eq!(editing(&h.state).text(), "=2+2");
    assert_eq!(h.state.undo_depth(), 1);
    h.press(KeyCode::Enter);
    assert_eq!(h.state.value(1, 0), Value::Number(4.0));
    assert_eq!(h.state.cell_text(1, 0), "4");
    assert_eq!(h.state.undo_depth(), 2);
}

#[test]
fn paste_segmentation_control_only_is_noop_mid_edit() {
    // #41：全控制字元（無分隔符）的貼上不動模式、緩衝、文字游標或歷史。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "hi");
    h.press(KeyCode::Left);
    h.paste("\x1b\x08\x07\x7f");
    assert_eq!(h.state.mode(), Mode::Insert);
    assert_eq!(editing(&h.state).text(), "hi");
    assert_eq!(editing(&h.state).cursor(), 1);
    assert_eq!(h.state.undo_depth(), 0);
    assert!(!h.state.is_dirty());
}

#[test]
fn paste_segmentation_render_reflects_mode_and_address() {
    // #41／US27：貼上完成後狀態列的模態與位址即時正確；確認過的格標 dirty。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('i'));
    h.paste("a\tb\nc");
    h.render();
    let st = status_text(&h);
    assert!(st.contains("[I]"), "須顯示 Insert:\n{st}");
    assert!(st.contains("Sheet1!A2"), "須顯示 A2:\n{st}");
    assert!(st.contains("[+]"), "已確認變更須標未存檔:\n{st}");

    let mut done = Harness::new(80, 20);
    done.press(KeyCode::Char('i'));
    done.paste("a\n");
    done.render();
    let st = status_text(&done);
    assert!(st.contains("[N]"), "尾端分隔符後須為 Normal:\n{st}");
    assert!(st.contains("Sheet1!A2"), "須顯示 A2:\n{st}");
}

/// #40 貼上忽略情境的狀態快照（簿、格游標、選取、undo/redo 疊、旗標、模式）。
#[derive(Debug, PartialEq)]
struct PasteInvariant {
    workbook: Workbook,
    sheet: usize,
    cursor: (usize, usize),
    anchor: Option<(usize, usize)>,
    undo_len: usize,
    redo_len: usize,
    unsaved: bool,
    mode: Mode,
    pending_count: Option<usize>,
    edit_text: String,
    cmd_text: String,
    help_visible: bool,
    help_scroll: usize,
}

fn paste_invariant(h: &Harness) -> PasteInvariant {
    PasteInvariant {
        workbook: h.state.workbook_snapshot(),
        sheet: h.state.active_sheet(),
        cursor: h.state.cursor(),
        anchor: h.state.selection().anchor,
        undo_len: h.state.undo_depth(),
        redo_len: h.state.redo_depth(),
        unsaved: h.state.is_dirty(),
        mode: h.state.mode(),
        pending_count: h.state.pending_count(),
        edit_text: h.state.editor().map(Editor::text).unwrap_or_default(),
        cmd_text: h.state.cmdline_text(),
        help_visible: h.state.overlay().kind() == Some(OverlayKind::Help),
        help_scroll: h.state.overlay().scroll(),
    }
}

/// #40 貼上忽略案例：情境名稱與建立該情境的按鍵腳本。
struct PasteSetup {
    name: &'static str,
    setup: fn(&mut Harness),
}

#[test]
fn paste_ignored_in_normal_visual_and_help_overlay() {
    // #40：Normal／Visual／一覽覆蓋中貼上為純忽略——含 undo/redo 深度、
    // 未存檔旗標、選取錨點與格游標全不變；待定前綴亦不動。
    let setups: [PasteSetup; 3] = [
        PasteSetup {
            name: "Normal",
            setup: |_| {},
        },
        PasteSetup {
            name: "Visual",
            setup: |h| {
                h.press(KeyCode::Char('v'));
            },
        },
        PasteSetup {
            name: "一覽",
            setup: |h| {
                h.press(KeyCode::Char('?'));
                h.press(KeyCode::Char('j')); // 捲動一列，貼上不得再動。
            },
        },
    ];
    for setup in setups {
        let mut h = Harness::new(80, 20);
        // 編輯兩格再 undo 一次：undo=1、redo=1、dirty=true、A1 有內容。
        h.press(KeyCode::Char('i'));
        type_str(&mut h, "a");
        h.press(KeyCode::Esc);
        h.press(KeyCode::Char('j'));
        h.press(KeyCode::Char('i'));
        type_str(&mut h, "b");
        h.press(KeyCode::Esc);
        h.press(KeyCode::Char('u'));
        h.place_cursor(2, 2);
        (setup.setup)(&mut h);
        let before = paste_invariant(&h);
        h.paste("?vq:\x1b\r\n貼");
        assert_eq!(
            paste_invariant(&h),
            before,
            "{}: paste must be a pure no-op",
            setup.name
        );
    }
}
