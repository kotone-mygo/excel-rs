//! Crate-root behavior tests: scripted keys/paste → `AppState` → screen/queries.
//!
//! #75：`Harness` 與行為測試住在 `app` 之外，讓 #76–#78 的欄位私有化由編譯器
//! 守門。`app` 只留一個內部 seam（整快照與失敗回滾）。

use crossterm::event::{KeyCode, KeyModifiers};

use crate::editor::Editor;
use crate::model::{MAX_COLS, MAX_ROWS, Workbook};
use crate::test_support::*;
use crate::vim::Mode;

mod navigation;

mod mouse;

mod layout;

mod input;

mod open;

mod cmdline;

mod modes;

mod structure;

mod search;

mod history;

mod overlays;

mod spill;

mod formula_rows;

mod prefix;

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
        help_visible: h.state.help_visible(),
        help_scroll: h.state.help_scroll(),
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

// ---- 範圍編輯（#109）：Visual `i`／`a` 逐格插入、整區一筆提交。 ----

/// 3x2 混合內容 fixture：文字／公式／空格／數字各一，另兩格空白。
///
/// 選取左上 `(0,0)` 到右下 `(2,1)`，作用格停在右下角。
fn stage_range_edit_mixed(h: &mut Harness) {
    put_cell(h, 0, 0, "alpha");
    put_cell(h, 0, 1, "=1+1");
    put_cell(h, 1, 1, "42");
    put_cell(h, 2, 0, "tail");
    select_rect(h, 0, 0, 2, 1);
}

#[test]
fn range_edit_i_prefixes_every_cell_and_commits_once() {
    use crate::model::Value;
    let mut h = Harness::new(80, 20);
    stage_range_edit_mixed(&mut h);

    h.press(KeyCode::Char('i'));
    assert_eq!(h.state.mode(), Mode::Insert);
    assert_eq!(h.state.status(), Some("範圍編輯 3x2"));
    assert_eq!(
        h.state.selected_bounds(),
        (0, 0, 2, 1),
        "the Visual rectangle must survive into the edit session"
    );
    h.render();
    assert!(
        compact(&h.buffer_text()).contains(&compact("範圍編輯 3x2")),
        "entry status must show the region size:\n{}",
        h.buffer_text()
    );
    assert!(
        h.buffer_text().contains("Sheet1!A1:B3"),
        "range edit must keep the Visual rectangle highlighted:\n{}",
        h.buffer_text()
    );

    type_str(&mut h, "x");
    h.press(KeyCode::Enter);

    // 六格都是插入段＋錨定內容；公式格變成文字（同一套輸入分類規則）。
    assert_eq!(h.state.cell_text(0, 0), "xalpha");
    assert_eq!(h.state.cell_text(0, 1), "x=1+1");
    assert_eq!(h.state.cell(0, 1).formula, None);
    assert_eq!(h.state.value(0, 1), Value::Text("x=1+1".to_string()));
    assert_eq!(h.state.cell_text(1, 0), "x");
    assert_eq!(h.state.cell_text(1, 1), "x42");
    assert_eq!(h.state.cell_text(2, 0), "xtail");
    assert_eq!(h.state.cell_text(2, 1), "x");
    // 整區一筆提交、一筆 undo，標籤與狀態都看得到。
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.selection().anchor, None, "confirm must exit Visual");
    assert_eq!(h.state.cursor(), (3, 1), "Enter moves down from the anchor");
    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(h.state.last_undo_label(), Some("範圍編輯 3x2"));
    assert_eq!(h.state.status(), Some("已套用 6 格"));
    h.render();
    assert!(
        compact(&h.status_rows()[0]).contains(&compact("已套用 6 格")),
        "status line must show the applied count:\n{}",
        h.buffer_text()
    );

    // 一次 `u` 還原整區。
    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.cell_text(0, 0), "alpha");
    assert_eq!(
        h.state.cell(0, 1).formula.as_ref().map(|f| f.as_str()),
        Some("=1+1")
    );
    assert_eq!(h.state.cell_text(1, 0), "");
    assert_eq!(h.state.cell_text(1, 1), "42");
    assert_eq!(h.state.cell_text(2, 0), "tail");
}

#[test]
fn range_edit_a_appends_every_cell_and_footnotes_formula_errors() {
    use crate::model::Value;
    let mut h = Harness::new(80, 20);
    stage_range_edit_mixed(&mut h);

    h.press(KeyCode::Char('a'));
    assert_eq!(h.state.mode(), Mode::Insert);
    assert_eq!(h.state.status(), Some("範圍編輯 3x2"));
    type_str(&mut h, "x");
    h.press(KeyCode::Enter);

    assert_eq!(h.state.cell_text(0, 0), "alphax");
    // 公式格尾端接字變成解析失敗的公式，錯誤在狀態列以格數尾註。
    assert_eq!(
        h.state.cell(0, 1).formula.as_ref().map(|f| f.as_str()),
        Some("=1+1x")
    );
    assert!(
        matches!(h.state.value(0, 1), Value::Error(_)),
        "appended formula must evaluate to an error value"
    );
    assert_eq!(h.state.cell_text(1, 0), "x");
    assert_eq!(h.state.cell_text(1, 1), "42x");
    assert_eq!(h.state.cell_text(2, 0), "tailx");
    assert_eq!(h.state.cell_text(2, 1), "x");
    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(h.state.last_undo_label(), Some("範圍編輯 3x2"));
    assert_eq!(h.state.status(), Some("已套用 6 格（1 格公式錯誤）"));
    h.render();
    assert!(
        compact(&h.status_rows()[0]).contains(&compact("已套用 6 格（1 格公式錯誤）")),
        "status must footnote the formula error count:\n{}",
        h.buffer_text()
    );
}

#[test]
fn range_edit_footnotes_precision_loss_after_formula_errors() {
    // 同一段插入段：數字格變成 16 位有效數字（精度損失）、公式格解析失敗。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "123456789012345");
    put_cell(&mut h, 0, 1, "=SUM(");
    select_rect(&mut h, 0, 0, 0, 1);

    h.press(KeyCode::Char('a'));
    type_str(&mut h, "0");
    h.press(KeyCode::Enter);

    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(
        h.state.status(),
        Some("已套用 2 格（1 格公式錯誤、1 格精度損失）")
    );
    h.render();
    assert!(
        compact(&h.status_rows()[0])
            .contains(&compact("已套用 2 格（1 格公式錯誤、1 格精度損失）")),
        "status must footnote errors before precision:\n{}",
        h.buffer_text()
    );
}

#[test]
fn range_edit_cancel_writes_nothing_and_keeps_selection() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "a");
    put_cell(&mut h, 1, 1, "b");
    select_rect(&mut h, 0, 0, 1, 1);
    let before_cells = [(0, 0, "a"), (0, 1, ""), (1, 0, ""), (1, 1, "b")];

    h.press(KeyCode::Char('i'));
    type_str(&mut h, "Z");
    h.press_with_mods(KeyCode::Char('c'), KeyModifiers::CONTROL);

    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(h.state.selected_bounds(), (0, 0, 1, 1));
    assert_eq!(h.state.selection().anchor, Some((0, 0)));
    assert_eq!(h.state.cursor(), (1, 1));
    assert!(h.state.editor().is_none());
    for (row, col, want) in before_cells {
        assert_eq!(
            h.state.cell_text(row, col),
            want,
            "cancel must not write ({row},{col})"
        );
    }
    assert_eq!(h.state.undo_depth(), 0);
    // 取消後不得留下進入時的範圍訊息（回 Visual，選取保留）。
    assert_eq!(h.state.status(), None, "cancel must clear the entry status");
    h.render();
    assert!(
        !h.buffer_text().contains("範圍編輯"),
        "cancel must not leave the stale entry status:\n{}",
        h.buffer_text()
    );

    // 選取保留，可直接 `a` 重來。
    h.press(KeyCode::Char('a'));
    type_str(&mut h, "Q");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.cell_text(0, 0), "aQ");
    assert_eq!(h.state.cell_text(1, 1), "bQ");
    assert_eq!(h.state.undo_depth(), 1);
}

#[test]
fn single_cell_insert_cancel_keeps_existing_status() {
    // 只有範圍編輯的取消清狀態；單格 Insert 的取消不碰先前訊息。
    let mut h = Harness::new(80, 20);
    h.press(KeyCode::Char('/'));
    type_str(&mut h, "zzz");
    h.press(KeyCode::Enter);
    assert_eq!(h.state.status(), Some("無命中：zzz"));

    h.press(KeyCode::Char('i'));
    type_str(&mut h, "X");
    h.press_with_mods(KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert!(h.state.editor().is_none());
    assert_eq!(
        h.state.status(),
        Some("無命中：zzz"),
        "single-cell cancel must not clear the status"
    );
}

#[test]
fn range_edit_empty_confirm_is_noop_but_still_exits() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "a");
    put_cell(&mut h, 1, 1, "b");
    select_rect(&mut h, 0, 0, 1, 1);
    let workbook = h.state.workbook_snapshot();

    h.press(KeyCode::Char('i'));
    h.press(KeyCode::Enter);

    assert_eq!(h.state.workbook_snapshot(), workbook);
    assert_eq!(h.state.undo_depth(), 0);
    assert_eq!(h.state.last_undo_label(), None);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.selection().anchor, None);
    assert_eq!(h.state.cursor(), (2, 1), "Enter still applies its move");
    assert_eq!(
        h.state.status(),
        Some("已套用 0 格"),
        "an empty confirm must report zero applied cells"
    );
    h.render();
    assert!(
        compact(&h.status_rows()[0]).contains(&compact("已套用 0 格")),
        "status line must report zero applied cells:\n{}",
        h.buffer_text()
    );
    assert!(
        !h.buffer_text().contains("範圍編輯"),
        "the entry status must not survive a no-op confirm:\n{}",
        h.buffer_text()
    );
}

#[test]
fn range_edit_empty_confirm_does_not_overwrite_repeat() {
    // 先建立一筆可重播的編輯，再做一次空範圍確認：重播暫存器不得被覆寫。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 2, 2, "seed");
    h.place_cursor(2, 2);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "R");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.cell_text(2, 2), "Rseed");

    put_cell(&mut h, 0, 0, "a");
    put_cell(&mut h, 1, 1, "b");
    select_rect(&mut h, 0, 0, 1, 1);
    h.press(KeyCode::Char('a'));
    h.press(KeyCode::Enter);
    assert_eq!(h.state.undo_depth(), 1, "empty confirm must not push");

    // `.` 仍重播先前的單格編輯（C3 的整格結果），不是空的範圍編輯。
    h.place_cursor(4, 0);
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.cell_text(4, 0), "Rseed");
    assert_eq!(h.state.undo_depth(), 2);
}

#[test]
fn visual_single_cell_a_matches_normal_append() {
    let mut baseline = Harness::new(80, 20);
    put_cell(&mut baseline, 0, 0, "Hi");
    baseline.press(KeyCode::Char('a'));
    type_str(&mut baseline, "X");
    baseline.press(KeyCode::Esc);

    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "Hi");
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('a'));
    assert_eq!(h.state.mode(), Mode::Insert);
    type_str(&mut h, "X");
    h.press(KeyCode::Esc);

    assert_eq!(h.state.cell_text(0, 0), "HiX");
    assert_eq!(h.state.cell(0, 0), baseline.state.cell(0, 0));
    assert_eq!(h.state.cursor(), baseline.state.cursor());
    assert_eq!(h.state.undo_depth(), baseline.state.undo_depth());
    assert_eq!(h.state.last_undo_label(), baseline.state.last_undo_label());
    assert_eq!(h.state.selection().anchor, None, "no residual selection");
}

#[test]
fn visual_single_cell_i_matches_normal_insert() {
    use crate::model::Value;
    let mut baseline = Harness::new(80, 20);
    put_cell(&mut baseline, 0, 0, "Hi");
    baseline.press(KeyCode::Char('i'));
    type_str(&mut baseline, "X");
    baseline.press(KeyCode::Enter);

    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "Hi");
    h.press(KeyCode::Char('v'));
    h.press(KeyCode::Char('i'));
    assert_eq!(h.state.mode(), Mode::Insert);
    type_str(&mut h, "X");
    h.press(KeyCode::Enter);

    assert_eq!(h.state.cell_text(0, 0), "XHi");
    assert_eq!(h.state.cell(0, 0), baseline.state.cell(0, 0));
    assert_eq!(h.state.value(0, 0), Value::Text("XHi".to_string()));
    assert_eq!(h.state.cursor(), baseline.state.cursor());
    assert_eq!(h.state.undo_depth(), baseline.state.undo_depth());
    assert_eq!(h.state.last_undo_label(), baseline.state.last_undo_label());
    assert_eq!(h.state.selection().anchor, None, "no residual selection");
}

#[test]
fn range_edit_anchored_content_survives_navigation() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "B");
    put_cell(&mut h, 0, 1, "C");
    select_rect(&mut h, 0, 0, 0, 1);

    h.press(KeyCode::Char('i'));
    type_str(&mut h, "X");
    // Delete／Left／Home／Backspace 都不能跨進錨定內容。
    h.press(KeyCode::Delete);
    h.press(KeyCode::Left);
    h.press(KeyCode::Home);
    h.press(KeyCode::Backspace);
    h.press(KeyCode::Esc);

    assert_eq!(h.state.cell_text(0, 0), "XB");
    assert_eq!(h.state.cell_text(0, 1), "XC");
    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(h.state.status(), Some("已套用 2 格"));
}

#[test]
fn range_edit_esc_confirms_stay_and_tab_confirms_right() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "a");
    put_cell(&mut h, 0, 1, "b");
    select_rect(&mut h, 0, 0, 0, 1);

    h.press(KeyCode::Char('i'));
    type_str(&mut h, "X");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor(), (0, 1), "Esc confirms and stays");
    assert_eq!(h.state.cell_text(0, 0), "Xa");
    assert_eq!(h.state.cell_text(0, 1), "Xb");
    assert_eq!(h.state.undo_depth(), 1);

    // Tab：確認整區後右移一格。
    put_cell(&mut h, 2, 0, "c");
    put_cell(&mut h, 2, 1, "d");
    select_rect(&mut h, 2, 0, 2, 1);
    h.press(KeyCode::Char('a'));
    type_str(&mut h, "Y");
    h.press(KeyCode::Tab);
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor(), (2, 2), "Tab confirms and moves right");
    assert_eq!(h.state.cell_text(2, 0), "cY");
    assert_eq!(h.state.cell_text(2, 1), "dY");
    assert_eq!(h.state.undo_depth(), 2);
}

#[test]
fn range_edit_terminal_paste_stays_in_the_session() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "a");
    put_cell(&mut h, 0, 1, "b");
    select_rect(&mut h, 0, 0, 0, 1);

    h.press(KeyCode::Char('i'));
    h.paste("a\nb");
    h.render();

    // 整段只進插入段：不分段落格、不提交、格游標不動，仍留在 Insert。
    assert_eq!(h.state.mode(), Mode::Insert);
    assert_eq!(
        h.state.cursor(),
        (0, 1),
        "paste must not move the cell cursor"
    );
    assert_eq!(h.state.undo_depth(), 0, "paste must not commit a cell");
    assert_eq!(h.state.cell_text(0, 0), "a", "no cell was written by paste");
    assert_eq!(h.state.cell_text(0, 1), "b");
    // 畫面：矩形內看到「貼上的插入段＋錨定內容」，換行顯示成 `⏎`。
    let row = screen_row(&h, screen_cell(&h, "A", "1").1);
    assert!(
        row.contains("a⏎ba"),
        "the preview must show the pasted insert text:\n{row}"
    );
    assert!(
        h.buffer_text().contains("[I]"),
        "paste must keep the Insert session:\n{}",
        h.buffer_text()
    );
}

#[test]
fn range_edit_is_unavailable_with_vim_disabled() {
    // Vim 關閉時 Visual 只能由滑鼠拖曳建立（#105）；`i`／`a` 必須沒有動作。
    let mut h = Harness::new(80, 20);
    h.state.set_vim(false);
    put_cell(&mut h, 0, 0, "a");
    put_cell(&mut h, 1, 1, "b");
    h.render();
    let (x0, y0) = screen_cell(&h, "A", "1");
    let (x1, y1) = screen_cell(&h, "B", "2");
    left_click(&mut h, x0, y0);
    left_drag(&mut h, x1, y1);
    assert_eq!(h.state.mode(), Mode::Visual);
    let bounds = h.state.selected_bounds();
    let anchor = h.state.selection().anchor;

    h.press(KeyCode::Char('i'));
    h.press(KeyCode::Char('a'));

    assert_eq!(h.state.mode(), Mode::Visual);
    assert_eq!(h.state.selected_bounds(), bounds);
    assert_eq!(h.state.selection().anchor, anchor);
    assert!(h.state.editor().is_none());
    assert_eq!(h.state.undo_depth(), 0);
    assert_eq!(h.state.cell_text(0, 0), "a");
    assert_eq!(h.state.cell_text(1, 1), "b");
}

#[test]
fn range_edit_mouse_click_confirms_region_then_moves() {
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "a");
    put_cell(&mut h, 0, 1, "b");
    select_rect(&mut h, 0, 0, 0, 1);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "X");
    h.render();

    let (x, y) = screen_cell(&h, "D", "4");
    left_click(&mut h, x, y);

    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor(), (3, 3), "click moves after the commit");
    assert_eq!(h.state.selection().anchor, None);
    assert_eq!(h.state.cell_text(0, 0), "Xa");
    assert_eq!(h.state.cell_text(0, 1), "Xb");
    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(h.state.last_undo_label(), Some("範圍編輯 1x2"));
}

#[test]
fn range_edit_undo_redo_roundtrip() {
    let mut h = Harness::new(80, 20);
    stage_range_edit_mixed(&mut h);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "x");
    h.press(KeyCode::Enter);
    assert_eq!(h.state.undo_depth(), 1);

    h.press(KeyCode::Char('u'));
    assert_eq!(h.state.cell_text(0, 0), "alpha");
    assert_eq!(
        h.state.cell(0, 1).formula.as_ref().map(|f| f.as_str()),
        Some("=1+1")
    );
    assert_eq!(h.state.cell_text(2, 1), "");
    assert_eq!(h.state.redo_depth(), 1);

    h.press_with_mods(KeyCode::Char('r'), KeyModifiers::CONTROL);
    assert_eq!(h.state.cell_text(0, 0), "xalpha");
    assert_eq!(h.state.cell_text(0, 1), "x=1+1");
    assert_eq!(h.state.cell_text(2, 1), "x");
    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(h.state.redo_depth(), 0);
}

// ---- 範圍編輯重播（#111）：`.` 在當前格重播同尺寸的範圍編輯。 ----

#[test]
fn range_edit_repeat_replays_region_size() {
    // 完成一次 3x2 的 `a` 後移到別處按 `.`：以當前格為左上，同尺寸、同插入段、
    // 同插入側重播，整區一筆提交；重播不重新記錄暫存器。
    let mut h = Harness::new(80, 20);
    stage_range_edit_mixed(&mut h);
    h.press(KeyCode::Char('a'));
    type_str(&mut h, "x");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.undo_depth(), 1);

    // 目標區先放文字：`a` 的插入段必須接在每一格尾端（方向被保留）。
    for (row, col, text) in [
        (5, 4, "p"),
        (5, 5, "q"),
        (6, 4, "r"),
        (6, 5, "s"),
        (7, 4, "t"),
        (7, 5, "=1+1"),
    ] {
        put_cell(&mut h, row, col, text);
    }
    h.place_cursor(5, 4);
    h.press(KeyCode::Char('.'));

    assert_eq!(h.state.cell_text(5, 4), "px");
    assert_eq!(h.state.cell_text(5, 5), "qx");
    assert_eq!(h.state.cell_text(6, 4), "rx");
    assert_eq!(h.state.cell_text(6, 5), "sx");
    assert_eq!(h.state.cell_text(7, 4), "tx");
    // 公式格尾端接字變成解析失敗的公式：重播沿用 #109 的公式錯誤尾註。
    assert_eq!(h.state.formula_text(7, 5).as_deref(), Some("=1+1x"));
    assert_eq!(h.state.undo_depth(), 2, "replay is one more undo entry");
    assert_eq!(h.state.last_undo_label(), Some("範圍編輯 3x2"));
    assert_eq!(h.state.status(), Some("已套用 6 格（1 格公式錯誤）"));
    assert_eq!(h.state.mode(), Mode::Normal);
    assert_eq!(h.state.cursor(), (5, 4), "replay must not move the cursor");

    // 重播不覆寫暫存器：第二次 `.` 仍是同一個 3x2 命令。
    h.place_cursor(10, 2);
    h.press(KeyCode::Char('.'));
    for row in 10..=12 {
        for col in 2..=3 {
            assert_eq!(h.state.cell_text(row, col), "x");
        }
    }
    assert_eq!(h.state.undo_depth(), 3);
    assert_eq!(h.state.last_undo_label(), Some("範圍編輯 3x2"));
}

#[test]
fn range_edit_repeat_clamps_to_grid_edge() {
    // 重播區域碰到表邊界時夾到表內：不報錯、不留部分結果，標籤與狀態用
    // 夾取後的有效尺寸；暫存器仍記原尺寸。
    let mut h = Harness::new(80, 20);
    select_rect(&mut h, 0, 0, 2, 1);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "x");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(h.state.last_undo_label(), Some("範圍編輯 3x2"));

    // 最後兩列、最後一欄：列夾成 2、欄夾成 1。
    let edge_row = MAX_ROWS - 2;
    let edge_col = MAX_COLS - 1;
    h.place_cursor(edge_row, edge_col);
    h.press(KeyCode::Char('.'));

    assert_eq!(h.state.cell_text(edge_row, edge_col), "x");
    assert_eq!(h.state.cell_text(edge_row + 1, edge_col), "x");
    assert_eq!(
        h.state.cell_text(edge_row, edge_col - 1),
        "",
        "cells outside the clamped region must stay untouched"
    );
    assert_eq!(h.state.undo_depth(), 2);
    assert_eq!(h.state.last_undo_label(), Some("範圍編輯 2x1"));
    assert_eq!(h.state.status(), Some("已套用 2 格"));

    // 最後一列、最後一欄：兩個軸都夾成 1x1，仍是一筆提交。
    h.place_cursor(MAX_ROWS - 1, MAX_COLS - 1);
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.cell_text(MAX_ROWS - 1, MAX_COLS - 1), "xx");
    assert_eq!(h.state.undo_depth(), 3);
    assert_eq!(h.state.last_undo_label(), Some("範圍編輯 1x1"));
    assert_eq!(h.state.status(), Some("已套用 1 格"));

    // 重播不覆寫暫存器：離開邊界後 `.` 仍是原本的 3x2。
    h.place_cursor(10, 10);
    h.press(KeyCode::Char('.'));
    for row in 10..=12 {
        for col in 10..=11 {
            assert_eq!(h.state.cell_text(row, col), "x");
        }
    }
    assert_eq!(h.state.undo_depth(), 4);
    assert_eq!(h.state.last_undo_label(), Some("範圍編輯 3x2"));
    assert_eq!(h.state.status(), Some("已套用 6 格"));
    assert_eq!(h.state.cursor(), (10, 10));
}

#[test]
fn range_edit_repeat_noop_keeps_history_and_register() {
    // 插入段是空白：文字格會多出空白（原命令因此被記錄），但數字格與公式格
    // 重新分類後與原字串相同；重播到只有數字／公式的區域即 no-op。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "abc");
    put_cell(&mut h, 1, 0, "42");
    select_rect(&mut h, 0, 0, 1, 0);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, " ");
    h.press(KeyCode::Esc);
    assert_eq!(h.state.cell_text(0, 0), " abc");
    assert_eq!(h.state.cell_text(1, 0), "42");
    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(h.state.last_undo_label(), Some("範圍編輯 2x1"));

    put_cell(&mut h, 5, 5, "42");
    put_cell(&mut h, 6, 5, "=1+1");
    let before = h.state.workbook_snapshot();
    let status_before = h.state.status().map(str::to_string);
    h.place_cursor(5, 5);
    h.press(KeyCode::Char('.'));

    assert_eq!(
        h.state.workbook_snapshot(),
        before,
        "no-op replay must not write any cell"
    );
    assert_eq!(h.state.undo_depth(), 1, "no-op replay pushes no history");
    assert_eq!(
        h.state.status(),
        status_before.as_deref(),
        "no-op replay must stay silent"
    );
    assert_eq!(h.state.last_undo_label(), Some("範圍編輯 2x1"));
    assert_eq!(h.state.cursor(), (5, 5));

    // 暫存器未被覆寫：`.` 到文字格仍以 2x1、插入段空白、前綴重播。
    put_cell(&mut h, 8, 8, "xyz");
    h.place_cursor(8, 8);
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.cell_text(8, 8), " xyz");
    assert_eq!(h.state.cell_text(9, 8), "");
    assert_eq!(h.state.undo_depth(), 2);
    assert_eq!(h.state.last_undo_label(), Some("範圍編輯 2x1"));
    assert_eq!(h.state.status(), Some("已套用 1 格"));
}

// ---- 範圍編輯預覽與說明（#110） ----

#[test]
fn single_cell_insert_and_append_dot_repeat_unchanged() {
    // #111：單格 `i`／`a` 的 `.` 仍重播整格文字與確認鍵移動，不因範圍編輯改變。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "abc");
    h.press(KeyCode::Char('a'));
    type_str(&mut h, "X");
    h.press(KeyCode::Tab);
    assert_eq!(h.state.cell_text(0, 0), "abcX");
    assert_eq!(h.state.cursor(), (0, 1));

    h.press(KeyCode::Char('.'));
    assert_eq!(
        h.state.cell_text(0, 1),
        "abcX",
        "dot must replay the whole final text"
    );
    assert_eq!(h.state.cursor(), (0, 2), "dot applies the confirm move");
    assert_eq!(h.state.undo_depth(), 2);
    assert_eq!(h.state.last_undo_label(), Some("編輯 B1"));

    // `i`：同樣的整格重播（Enter 下移）。
    put_cell(&mut h, 4, 0, "seed");
    h.place_cursor(4, 0);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "P");
    h.press(KeyCode::Enter);
    h.press(KeyCode::Char('.'));
    assert_eq!(h.state.cell_text(5, 0), "Pseed");
    assert_eq!(h.state.cursor(), (6, 0));
    assert_eq!(h.state.undo_depth(), 4);
}

#[test]
fn range_edit_help_descriptions_cover_visual_and_keep_keys() {
    // 只改 `desc`：`i`／`a` 的 key 與所在群不變，說明涵蓋 Visual 整區。
    let entries = crate::vim::help_entries();
    let i: Vec<_> = entries.iter().filter(|entry| entry.key == "i").collect();
    let a: Vec<_> = entries.iter().filter(|entry| entry.key == "a").collect();
    assert_eq!(i.len(), 1, "directory must have exactly one i entry");
    assert_eq!(a.len(), 1, "directory must have exactly one a entry");
    assert_eq!(i[0].desc, "文首編輯（Visual 整區）");
    assert_eq!(a[0].desc, "文尾編輯（Visual 整區）");
    assert_eq!(i[0].group, "Insert");
    assert_eq!(a[0].group, "Insert");

    let mut h = Harness::new(120, 90);
    h.press(KeyCode::Char('?'));
    h.render();
    let text = compact(&h.buffer_text());
    for want in ["文首編輯（Visual 整區）", "文尾編輯（Visual 整區）"] {
        assert!(
            text.contains(&compact(want)),
            "help overlay must show {want}:\n{}",
            h.buffer_text()
        );
    }
}

#[test]
fn range_edit_multiline_insert_lands_in_every_cell() {
    use crate::model::Value;
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "a");
    put_cell(&mut h, 0, 1, "b");
    put_cell(&mut h, 1, 0, "c");
    select_rect(&mut h, 0, 0, 1, 1);

    h.press(KeyCode::Char('i'));
    h.render();
    // 作用格的多行緩衝本來就會依 ADR-0009 長高；預覽列（第 1 列）不得被
    // 撐高，所以用第 2 列的起點觀察「預覽不參與版面」。
    let layout_row2 = screen_cell(&h, "A", "2");
    type_str(&mut h, "x");
    h.press_with_mods(KeyCode::Char('j'), KeyModifiers::CONTROL);
    type_str(&mut h, "y");
    assert_eq!(h.state.mode(), Mode::Insert);
    h.render();

    // 預覽是單列：格內換行顯示成既有 `⏎` 佔位，破口之後的插入段仍看得到。
    let row1 = screen_row(&h, screen_cell(&h, "A", "1").1);
    assert!(
        row1.contains("x⏎ya"),
        "A1 preview must show the break placeholder:\n{row1}"
    );
    assert!(
        row1.contains("x⏎yb"),
        "B1 preview must show the text after the break:\n{row1}"
    );
    let row2 = screen_row(&h, screen_cell(&h, "A", "2").1);
    assert!(
        row2.contains("x⏎yc"),
        "A2 preview must show the text after the break:\n{row2}"
    );
    assert_eq!(
        screen_cell(&h, "A", "2"),
        layout_row2,
        "the multiline preview must keep the preview row single-line"
    );

    // 確認：每一格都寫入含格內換行的同一個插入段，值仍是文字。
    h.press(KeyCode::Enter);
    assert_eq!(h.state.undo_depth(), 1);
    assert_eq!(h.state.status(), Some("已套用 4 格"));
    for (row, col, want) in [
        (0, 0, "x\nya"),
        (0, 1, "x\nyb"),
        (1, 0, "x\nyc"),
        (1, 1, "x\ny"),
    ] {
        assert_eq!(h.state.cell_text(row, col), want, "cell ({row},{col})");
        assert_eq!(h.state.formula_text(row, col), None);
        assert!(
            matches!(h.state.value(row, col), Value::Text(v) if v.contains('\n')),
            "cell ({row},{col}) must keep the line break in its text value"
        );
    }

    // 佔位先算進顯示寬再截斷：欄寬 5 時看得到 `xxxx⏎`，不會先把換行截掉。
    let mut n = Harness::new(80, 20);
    n.stage_col_width(0, 5);
    put_cell(&mut n, 0, 0, "a");
    put_cell(&mut n, 0, 1, "b");
    select_rect(&mut n, 0, 0, 0, 1);
    n.press(KeyCode::Char('i'));
    type_str(&mut n, "xxxx");
    n.press_with_mods(KeyCode::Char('j'), KeyModifiers::CONTROL);
    type_str(&mut n, "y");
    n.render();
    let row = screen_row(&n, screen_cell(&n, "A", "1").1);
    assert!(
        row.contains("xxxx⏎"),
        "the break placeholder must be measured before truncation:\n{row}"
    );
}

#[test]
fn range_edit_preview_shows_composed_text() {
    use ratatui::style::{Color, Modifier};
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "alpha");
    put_cell(&mut h, 0, 1, "=5*7");
    put_cell(&mut h, 1, 0, "beta");
    put_cell(&mut h, 1, 1, "42");
    put_cell(&mut h, 2, 0, "tail");
    put_cell(&mut h, 2, 1, "0123456789AB");
    h.recalc_for_test();
    select_rect(&mut h, 0, 0, 2, 1);

    h.press(KeyCode::Char('i'));
    type_str(&mut h, "x");
    h.render();

    // 五個非作用格：插入段 + 錨定內容；公式格是組合後的原文，不是值。
    let row1 = screen_row(&h, screen_cell(&h, "A", "1").1);
    assert!(row1.contains("xalpha"), "A1 preview must compose:\n{row1}");
    assert!(
        row1.contains("x=5*7"),
        "formula preview must be the raw composed text:\n{row1}"
    );
    assert!(
        !row1.contains("35"),
        "formula preview must not evaluate:\n{row1}"
    );
    let row2 = screen_row(&h, screen_cell(&h, "A", "2").1);
    assert!(row2.contains("xbeta"), "A2 preview must compose:\n{row2}");
    assert!(row2.contains("x42"), "B2 preview must compose:\n{row2}");
    let row3 = screen_row(&h, screen_cell(&h, "A", "3").1);
    assert!(row3.contains("xtail"), "A3 preview must compose:\n{row3}");
    // 作用格仍是編輯器的 paint：長錨定內容格內捲動、游標反白都照舊。
    assert!(
        row3.contains("x0123456789A"),
        "active cell must keep the editor scroll window:\n{row3}"
    );

    // 預覽格暗色、保留選取底色；作用格不是預覽樣式。
    let (ax, ay) = screen_cell(&h, "A", "1");
    let (fg, bg, modifier) = cell_style(&h, ax, ay);
    assert_eq!(fg, Color::DarkGray, "preview text must be dim");
    assert!(
        modifier.contains(Modifier::ITALIC),
        "preview text must be dim"
    );
    assert_eq!(bg, Color::Yellow, "preview must keep the selection bg");
    let (bx, by) = screen_cell(&h, "B", "3");
    let (active_fg, active_bg, active_modifier) = cell_style(&h, bx, by);
    assert_ne!(
        active_fg,
        Color::DarkGray,
        "active cell keeps the editor paint"
    );
    assert_eq!(active_bg, Color::Blue, "active cell keeps the cursor bg");
    assert!(!active_modifier.contains(Modifier::ITALIC));
    // 游標格（第二個字元）仍是反白。
    assert_eq!(
        cell_style(&h, bx + 1, by).1,
        Color::White,
        "cursor cell must stay reverse-video"
    );

    // 刪字：預覽同步回到「插入段為空」的組合文字（公式格仍是原文）。
    h.press(KeyCode::Backspace);
    h.render();
    let row1 = screen_row(&h, screen_cell(&h, "A", "1").1);
    assert!(
        row1.contains("alpha"),
        "A1 must return to its content:\n{row1}"
    );
    assert!(
        row1.contains("=5*7"),
        "empty insert must preview the raw formula:\n{row1}"
    );
    assert!(
        !row1.contains("35"),
        "preview must stay raw after deleting:\n{row1}"
    );
    assert!(!row1.contains("xalpha"), "preview must be gone:\n{row1}");

    // 再打一次，Ctrl-C 取消：畫面回到確實的內容、選取保留。
    type_str(&mut h, "x");
    h.render();
    h.press_with_mods(KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert_eq!(h.state.mode(), Mode::Visual);
    h.render();
    let row1 = screen_row(&h, screen_cell(&h, "A", "1").1);
    assert!(row1.contains("alpha"), "cancel must restore A1:\n{row1}");
    assert!(
        row1.contains("35"),
        "cancel must restore the formula value:\n{row1}\n{}",
        h.buffer_text()
    );
    assert!(
        !row1.contains("xalpha"),
        "cancel must drop the preview:\n{row1}"
    );
    let (fg, bg, modifier) = cell_style(&h, ax, ay);
    assert_ne!(fg, Color::DarkGray, "cancel must drop the dim style");
    assert!(!modifier.contains(Modifier::ITALIC));
    assert_eq!(bg, Color::Yellow, "cancel must keep the selection");

    // `a`：預覽是錨定內容 + 插入段（方向由編輯器的錨定端決定）。
    h.press(KeyCode::Char('a'));
    type_str(&mut h, "y");
    h.render();
    let row1 = screen_row(&h, screen_cell(&h, "A", "1").1);
    assert!(
        row1.contains("alphay"),
        "`a` preview must append after the content:\n{row1}"
    );
    assert!(
        row1.contains("=5*7y"),
        "`a` preview must append to the raw formula:\n{row1}"
    );
    let row2 = screen_row(&h, screen_cell(&h, "A", "2").1);
    assert!(row2.contains("betay"), "`a` must append to A2:\n{row2}");
    assert!(row2.contains("42y"), "`a` must append to B2:\n{row2}");

    // 作用格的 `⏎` 佔位照一般 Insert；矩形內其他格仍顯示預覽。
    let mut t = Harness::new(80, 20);
    put_cell(&mut t, 0, 0, "ab\ncd");
    put_cell(&mut t, 0, 1, "z");
    t.place_cursor(0, 0);
    t.press(KeyCode::Char('v'));
    t.press(KeyCode::Char('l'));
    t.press(KeyCode::Char('h'));
    t.press(KeyCode::Char('i'));
    t.press(KeyCode::Right);
    t.press(KeyCode::Right);
    t.render();
    let row = screen_row(&t, screen_cell(&t, "A", "1").1);
    assert!(
        row.contains("ab⏎"),
        "active cell must keep the break placeholder:\n{row}"
    );
    assert!(
        row.contains("z"),
        "non-active cell must stay visible:\n{row}"
    );
}

#[test]
fn range_edit_preview_does_not_change_layout() {
    // 長插入段：預覽截斷到欄寬，欄寬、列高與右鄰格既有文字都不動。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "a");
    put_cell(&mut h, 0, 1, "b");
    put_cell(&mut h, 0, 2, "neighbour");
    select_rect(&mut h, 0, 0, 0, 1);
    h.press(KeyCode::Char('i'));
    h.render();
    let before_c = screen_cell(&h, "C", "1");
    let before_d = screen_cell(&h, "D", "1");
    let before_row2 = screen_cell(&h, "A", "2");

    type_str(&mut h, "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ");
    h.render();

    let row = screen_row(&h, screen_cell(&h, "A", "1").1);
    assert!(
        row.contains("0123456789AB"),
        "the preview must be truncated to the column width:\n{row}"
    );
    assert!(
        row.contains("neighbour"),
        "the right neighbour must keep its text:\n{row}"
    );
    assert_eq!(
        screen_cell(&h, "C", "1"),
        before_c,
        "preview must not change the column width"
    );
    assert_eq!(
        screen_cell(&h, "D", "1"),
        before_d,
        "preview must not change the column width"
    );
    assert_eq!(
        screen_cell(&h, "A", "2"),
        before_row2,
        "preview must not change the row height"
    );

    // W 開啟、矩形內的非作用格比作用格長：預覽再多字也不撐高列高。
    let mut w = Harness::new(80, 20);
    let long = "0123456789".repeat(6);
    put_cell(&mut w, 0, 0, &long);
    put_cell(&mut w, 0, 1, "b");
    w.press(KeyCode::Char('W'));
    select_rect(&mut w, 0, 0, 0, 1);
    w.press(KeyCode::Char('i'));
    w.render();
    let before_next = screen_cell(&w, "A", "2").1;
    type_str(&mut w, "x");
    w.render();
    assert_eq!(
        screen_cell(&w, "A", "2").1,
        before_next,
        "wrapped row height must stay derived from real content:\n{}",
        w.buffer_text()
    );
}
