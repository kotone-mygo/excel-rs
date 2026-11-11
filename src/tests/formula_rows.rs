//! 公式列與公式提示列。
//!
//! #131 從 `src/tests.rs` 依區域拆出；行為與介面不變。

use crossterm::event::KeyCode;

use crate::test_support::*;
use crate::vim::Mode;

/// #159：16 個函數的提示列（80 欄容量線的壓縮版；測試獨立於實作）。
const FUNCTION_COUNT_HINT: &str = "支援的函數：共 16 個，F1 看清單";
/// 上式經 `compact()`（畫面列去空白）的形式。
const COMPACT_FUNCTION_COUNT: &str = "支援的函數共16個，F1看清單";

// ---- 公式列顯示 ----

#[test]
fn formula_line_shows_cursor_cell_formula_verbatim() {
    // #83：Normal 時狀態區第 2 列是游標格的公式原文（`$`、表前綴、空白照原文）；
    // 第 1 列格式不變，第 3 列留白給 #84。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "= Sheet1!$A$1 + $B$2");
    h.render();
    let rows = h.status_rows();
    assert_eq!(
        rows[1],
        "= Sheet1!$A$1 + $B$2",
        "formula line must show the raw formula:\n{}",
        h.buffer_text()
    );
    assert_eq!(
        rows[0], "[N][vim:on] Sheet1!A1 [1/1]",
        "status row 1 must stay byte-identical"
    );
    assert_eq!(rows[2], "", "hint line stays blank until #84");
}

#[test]
fn formula_line_blank_for_non_formula_cell() {
    // #83：非公式格留空——把值畫上公式列會讓值假裝成公式；游標移過去時
    // 前一個公式格的原文不再留在第 2 列。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "=1+1");
    put_text(&mut h, 0, 1, "hello");
    h.render();
    assert_eq!(h.status_rows()[1], "=1+1", "A1 shows A1's formula");
    h.press(KeyCode::Char('l'));
    h.render();
    assert_eq!(
        h.status_rows()[1],
        "",
        "non-formula cell must leave the formula line blank:\n{}",
        h.buffer_text()
    );
}

#[test]
fn formula_line_blank_in_insert_and_returns_after_cancel() {
    // #83：Insert ⇔ 編輯器 Some；即使游標格有公式，公式列也留空。取消後
    // 回到 Normal 原位顯示同一份原文，格內容不因唯讀呈現而變動。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "=SUM($A$1:B2)");
    h.press(KeyCode::Char('i'));
    assert_eq!(h.state.mode(), Mode::Insert);
    assert_eq!(editing(&h.state).text(), "=SUM($A$1:B2)");
    h.render();
    assert_eq!(
        h.status_rows()[1],
        "",
        "Insert must leave the formula line blank:\n{}",
        h.buffer_text()
    );
    h.press(KeyCode::Esc);
    h.render();
    let rows = h.status_rows();
    assert_eq!(rows[1], "=SUM($A$1:B2)", "cancel restores the formula line");
    assert!(
        rows[0].starts_with("[N]"),
        "cancel returns to Normal:\n{}",
        h.buffer_text()
    );
    assert_eq!(
        h.state.formula_text(0, 0).as_deref(),
        Some("=SUM($A$1:B2)"),
        "read-only formula line must not touch cell content"
    );
}

#[test]
fn formula_line_blank_in_cmdline_and_search_input() {
    // #83：命令列／搜尋輸入時公式列空白（輸入列只佔第 1 列）。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "=A1+1");
    h.press(KeyCode::Char(':'));
    h.render();
    assert_eq!(
        h.status_rows()[1],
        "",
        "cmdline input must blank the formula line:\n{}",
        h.buffer_text()
    );
    h.press(KeyCode::Esc);
    h.press(KeyCode::Char('/'));
    h.render();
    assert_eq!(
        h.status_rows()[1],
        "",
        "search input must blank the formula line:\n{}",
        h.buffer_text()
    );
}

#[test]
fn formula_line_follows_visual_cursor_cell() {
    // #83：Visual 下公式列跟著游標格變（錨點不動）。
    let mut h = Harness::new(80, 20);
    put_cell(&mut h, 0, 0, "=1+1");
    put_cell(&mut h, 0, 1, "=2+2");
    h.press(KeyCode::Char('v'));
    h.render();
    assert_eq!(
        h.status_rows()[1],
        "=1+1",
        "Visual at A1 shows A1's formula"
    );
    h.press(KeyCode::Char('l'));
    h.render();
    let rows = h.status_rows();
    assert_eq!(
        rows[1],
        "=2+2",
        "formula line must follow the Visual cursor cell:\n{}",
        h.buffer_text()
    );
    assert!(
        rows[0].contains("A1:B1"),
        "row 1 still shows the Visual range:\n{}",
        h.buffer_text()
    );
}

#[test]
fn formula_line_truncates_at_80_and_60_columns_without_wrapping() {
    // #83：窄窗只截斷單行、不換行、不 panic；80／60 欄皆取前 N 個顯示欄，
    // 尾端不得溢到第 3 列。
    let formula = "=SUM(Sheet1!$A$1:$A$9,Sheet1!$B$2:$B$9,Sheet1!$C$4:$C$9,\
                   Sheet1!$D$5:$D$9,Sheet1!$E$6:$E$9,ZZTAIL)";
    for width in [80u16, 60u16] {
        let mut h = Harness::new(width, 20);
        put_cell(&mut h, 0, 0, formula);
        h.render();
        let rows = h.status_rows();
        assert_eq!(
            rows[1],
            &formula[..width as usize],
            "{width}-column formula line must truncate to the first {width} columns:\n{}",
            h.buffer_text()
        );
        assert_eq!(
            rows[2],
            "",
            "{width}-column formula line must not wrap into the hint row:\n{}",
            h.buffer_text()
        );
        assert!(
            !rows[1].contains("ZZTAIL"),
            "{width}-column formula line must not spill:\n{}",
            h.buffer_text()
        );
    }
}

#[test]
fn error_cell_formula_line_shows_plain_reason_for_each_code() {
    // #82：游標在錯誤格上時，狀態區第 2 列以白話原因取代公式原文。五種
    // 錯誤都由使用者可打出的公式產生（Insert 輸入，不是直接鋪錯誤值）。
    // 每個代碼各用一個新 harness：首幀從空白渲染，避開寬字元跨幀殘影。
    let mut reasons = Vec::new();
    for (formula, code, detail, lists_supported) in [
        // 錯誤字面量（不是未支援名字）：`#NAME?` 走通用說明，狀態列仍是
        // 泛用的「公式錯誤」（#158 的未支援函數文案另有一支）。
        ("=#NAME?", "#NAME?", "不支援的名稱", true),
        ("=1+", "#VALUE!", "語法", false),
        ("=1/0", "#DIV/0!", "除數", false),
        ("=Missing!A1", "#REF!", "參照", false),
        ("=A1", "#CIRC!", "循環", false),
    ] {
        let mut h = Harness::new(120, 20);
        edit_commit(&mut h, 0, 0, formula);
        h.render();
        let rows = h.status_rows();
        // 寬字元在 buffer 佔 2 格（延續格為空白）；CJK 原因壓掉空白再比對。
        let row2 = compact(&rows[1]);
        assert_eq!(
            compact(&rows[0]),
            format!("[N][vim:on]Sheet1!A1[1/1]公式錯誤{code}[+]"),
            "row 1 must keep the existing status format for {formula}:\n{}",
            h.buffer_text()
        );
        assert!(
            rows[1].starts_with(code),
            "row 2 must lead with {code} for {formula}, got {:?}\n{}",
            rows[1],
            h.buffer_text()
        );
        assert!(
            row2.contains(detail),
            "row 2 must explain {code} with {detail:?}, got {:?}\n{}",
            rows[1],
            h.buffer_text()
        );
        assert_ne!(
            rows[1], formula,
            "error cell must not show the raw formula on row 2"
        );
        if lists_supported {
            assert!(
                row2.contains(COMPACT_FUNCTION_COUNT),
                "row 2 must give the supported count, got {:?}\n{}",
                rows[1],
                h.buffer_text()
            );
        }
        assert_eq!(
            rows[2],
            "",
            "hint row stays blank until #84:\n{}",
            h.buffer_text()
        );
        reasons.push(row2);
    }
    reasons.sort();
    reasons.dedup();
    assert_eq!(
        reasons.len(),
        5,
        "each error code needs its own reason, got {reasons:?}"
    );
}

#[test]
fn error_cell_formula_line_names_a_bare_identifier_and_counts_supported_functions() {
    // #81 review：`=FOO` 的裸名要出現在第 2 列，並附支援的函數數量（#159 起
    // 完整列舉放不下 80 欄，改成「共 16 個，F1 看清單」）；用使用者可達的
    // Insert 編輯 + Enter，不直接鋪錯誤值。#158 起指名為「名稱」，落格狀態列
    // 也換掉泛用的「公式錯誤」。
    let mut h = Harness::new(120, 20);
    edit_commit(&mut h, 0, 0, "=FOO");
    h.render();
    let rows = h.status_rows();
    let reason = compact(&rows[1]);
    assert!(
        reason.contains(&compact("不支援的名稱 FOO")),
        "bare identifier must be named as a 名稱 on row 2, got {:?}\n{}",
        rows[1],
        h.buffer_text()
    );
    assert!(
        !reason.contains("不支援的函數"),
        "an unidentified name is a 名稱, not a 函數, got {:?}\n{}",
        rows[1],
        h.buffer_text()
    );
    assert!(
        reason.contains(COMPACT_FUNCTION_COUNT),
        "row 2 must list all supported functions, got {:?}\n{}",
        rows[1],
        h.buffer_text()
    );
    let status = compact(&rows[0]);
    assert!(
        status.contains(&compact("不支援的名稱 FOO")),
        "status must name the unsupported name, got {:?}\n{}",
        rows[0],
        h.buffer_text()
    );
    assert!(
        !status.contains("不支援的函數"),
        "status must not call a bare name a 函數, got {:?}\n{}",
        rows[0],
        h.buffer_text()
    );
    assert!(
        !status.contains("公式錯誤"),
        "the whitelist message replaces the generic 公式錯誤, got {:?}\n{}",
        rows[0],
        h.buffer_text()
    );
}

#[test]
fn name_error_formula_line_and_status_name_an_unsupported_call() {
    // #158：`#NAME?` 的落格文案分流——函數呼叫指名「不支援的函數」，狀態列
    // 同時換掉泛用的「公式錯誤」。`=SUMIF(B1:B2)` 是被覆寫的舊期望；
    // `TEXTJOIN` 是 #159 之後仍未支援的函數（CONCATENATE 已進表）。
    for (row, col, formula, name) in [
        (0, 0, "=SUMIF(B1:B2)", "SUMIF"),
        // 落在 B1，`A1` 才不會是自我參照（先判 `#CIRC!`）。
        (0, 1, "=TEXTJOIN(\"-\",TRUE,A1)", "TEXTJOIN"),
    ] {
        let mut h = Harness::new(120, 20);
        edit_commit(&mut h, row, col, formula);
        h.render();
        let rows = h.status_rows();
        let reason = compact(&rows[1]);
        assert!(
            reason.contains(&compact(&format!("不支援的函數 {name}"))),
            "{formula}: a call must be named as a 函數, got {:?}\n{}",
            rows[1],
            h.buffer_text()
        );
        assert!(
            !reason.contains("不支援的名稱"),
            "{formula}: a call is not a 名稱, got {:?}\n{}",
            rows[1],
            h.buffer_text()
        );
        let status = compact(&rows[0]);
        assert!(
            status.contains(&compact(&format!("不支援的函數 {name}"))),
            "{formula}: status must name the unsupported function, got {:?}\n{}",
            rows[0],
            h.buffer_text()
        );
        assert!(
            status.contains("F1"),
            "{formula}: status must point at the F1 list, got {:?}\n{}",
            rows[0],
            h.buffer_text()
        );
        assert!(
            !status.contains("公式錯誤"),
            "{formula}: the whitelist message replaces the generic 公式錯誤, got {:?}\n{}",
            rows[0],
            h.buffer_text()
        );
    }
}

#[test]
fn value_error_formula_line_keeps_the_f1_pointer() {
    // #81 review：`#VALUE!` 的 F1 指路只屬於公式列；速查內的同一句不得有它
    // （速查開著時按 F1 會關掉速查）。
    let mut h = Harness::new(120, 20);
    edit_commit(&mut h, 0, 0, "=1+");
    h.render();
    assert!(
        h.status_rows()[1].contains("按 F1 開公式速查看語法"),
        "the formula line keeps the pointer to the cheat sheet:\n{}",
        h.buffer_text()
    );
}

#[test]
fn formula_line_returns_to_raw_formula_after_leaving_error_cell() {
    // #82：錯誤格第 2 列是原因；移到正常公式格回到原文。
    let mut h = Harness::new(120, 20);
    edit_commit(&mut h, 0, 0, "=1/0");
    h.render();
    assert!(
        h.status_rows()[1].starts_with("#DIV/0!"),
        "error cell must show its reason on row 2:\n{}",
        h.buffer_text()
    );
    edit_commit(&mut h, 0, 1, "=SUM(1,2)");
    h.render();
    assert_eq!(
        h.status_rows()[1],
        "=SUM(1,2)",
        "normal formula cell must show the raw formula again:\n{}",
        h.buffer_text()
    );
    h.press(KeyCode::Char('h'));
    h.render();
    assert!(
        h.status_rows()[1].starts_with("#DIV/0!"),
        "error reason must come back with the cursor:\n{}",
        h.buffer_text()
    );
}

// ---- 提示列（函式簽名與參照語法） ----

#[test]
fn hint_line_counts_the_table_functions_after_equals_in_insert() {
    // #84 → #159：Insert 輸入 `=` 後，狀態區第 3 列是函數清單段。16 個函數
    // 的完整列舉寬 124 欄，超過 80 欄預算，因此只給「共 16 個，F1 看清單」；
    // 完整清單由 F1 速查自動產生，提示列不是第二份手寫清單。
    let mut h = Harness::new(120, 20);
    h.press(KeyCode::Char('i'));
    h.press(KeyCode::Char('='));
    h.render();
    let rows = h.status_rows();
    assert_eq!(
        rows[0],
        "[I][vim:on] Sheet1!A1 [1/1]",
        "status row 1 must stay byte-identical:\n{}",
        h.buffer_text()
    );
    assert_eq!(
        rows[1],
        "",
        "Insert leaves the formula line blank (#83):\n{}",
        h.buffer_text()
    );
    assert_eq!(
        compact(&rows[2]),
        compact(FUNCTION_COUNT_HINT),
        "the hint line must use the count form, got {:?}\n{}",
        rows[2],
        h.buffer_text()
    );
    assert!(
        crate::text::display_width(&rows[2]) <= 80,
        "the hint line must fit 80 columns, got {:?}",
        rows[2]
    );
}

#[test]
fn hint_line_shows_the_open_functions_signature_and_summary() {
    // #84：游標落在 `SUM(` 的引數範圍內 → 第 3 列是該函數的簽名與一句說明，
    // 兩者都取自函數表。
    let mut h = Harness::new(120, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "=SUM(");
    h.render();
    let spec = crate::formula::function("SUM").expect("SUM must be in the table");
    let hint = compact(&h.status_rows()[2]);
    assert!(
        hint.contains(spec.signature),
        "the hint line must show SUM's signature {:?}, got {:?}\n{}",
        spec.signature,
        h.status_rows()[2],
        h.buffer_text()
    );
    assert!(
        hint.contains(spec.summary),
        "the hint line must show SUM's summary {:?}, got {:?}\n{}",
        spec.summary,
        h.status_rows()[2],
        h.buffer_text()
    );
}

#[test]
fn hint_line_stops_showing_a_signature_after_the_cursor_leaves_the_call() {
    // #84：三段只看文字游標前。`=SUM(A1)` 游標在引數內是簽名；Home 移到
    // `=` 前變函數清單；End 回到 `)` 後（括號已閉合）變參照摘要；方向鍵
    // 再把游標移回前綴，提示即時跟著變。
    let mut h = Harness::new(120, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "=SUM(A1)");
    h.render();
    let sum = crate::formula::function("SUM").expect("SUM must be in the table");
    assert!(
        !compact(&h.status_rows()[2]).contains(sum.signature),
        "the closing `)` is behind the cursor, so this is not an open call:\n{}",
        h.buffer_text()
    );
    h.press(KeyCode::Left);
    h.render();
    assert!(
        compact(&h.status_rows()[2]).contains(sum.signature),
        "cursor inside the call must show SUM's signature:\n{}",
        h.buffer_text()
    );

    h.press(KeyCode::Home);
    h.render();
    let before_equals = compact(&h.status_rows()[2]);
    assert!(
        !before_equals.contains(sum.signature),
        "cursor before `=` must not show SUM's signature:\n{}",
        h.buffer_text()
    );
    // TestBackend 的增量 diff 不會重寫被上一幀寬字蓋住的尾格，切換後的整行
    // 可能夾著殘影；這裡只證明已回到清單段，精確字串由新開的 harness 釘住。
    assert!(
        before_equals.contains("支援的函數"),
        "cursor before `=` must fall back to the function list:\n{}",
        h.buffer_text()
    );

    h.press(KeyCode::End);
    h.render();
    let after_close = h.status_rows()[2].clone();
    assert!(
        !compact(&after_close).contains(sum.signature),
        "cursor after `)` must not show SUM's signature:\n{}",
        h.buffer_text()
    );
    for fact in [":", "$", "Sheet1!"] {
        assert!(
            after_close.contains(fact),
            "cursor after a closed call must show the reference summary ({fact:?}), got {:?}\n{}",
            after_close,
            h.buffer_text()
        );
    }

    // 精確字串用新開的 harness 釘住（避開 TestBackend 寬字尾格的增量 diff 殘影）。
    let mut fresh = Harness::new(120, 20);
    fresh.press(KeyCode::Char('i'));
    type_str(&mut fresh, "=SUM(A1)");
    for _ in 0..5 {
        fresh.press(KeyCode::Left);
    }
    fresh.render();
    assert_eq!(
        compact(&fresh.status_rows()[2]),
        compact(FUNCTION_COUNT_HINT),
        "moving the text cursor back into the name must show the function list:\n{}",
        fresh.buffer_text()
    );
    assert!(
        !compact(&fresh.status_rows()[2]).contains(sum.signature),
        "a name prefix is not an open call:\n{}",
        fresh.buffer_text()
    );
}

#[test]
fn hint_line_shows_reference_syntax_for_formulas_outside_a_call() {
    // #84：有 `=` 但沒有函數呼叫（`=A1+`）→ 參照語法摘要：範圍、`$`、跨表。
    let mut h = Harness::new(120, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "=A1+");
    h.render();
    let hint = h.status_rows()[2].clone();
    for fact in [":", "$", "Sheet1!"] {
        assert!(
            hint.contains(fact),
            "the reference summary must mention {fact:?}, got {:?}\n{}",
            hint,
            h.buffer_text()
        );
    }
    assert!(
        !compact(&hint).contains("AVERAGE"),
        "a formula outside a call must not show the whole function list:\n{hint}"
    );
}

#[test]
fn hint_line_blanks_outside_formula_editing() {
    // #84：提示只在 Insert＋`=` 起頭的編輯中出現；Normal／Visual、非公式
    // 文字與命令列／搜尋輸入都留白。
    let mut h = Harness::new(120, 20);
    put_cell(&mut h, 0, 0, "=SUM(1)");
    h.render();
    assert_eq!(
        h.status_rows()[2],
        "",
        "Normal must leave the hint line blank:\n{}",
        h.buffer_text()
    );

    h.press(KeyCode::Char('v'));
    h.render();
    assert_eq!(
        h.status_rows()[2],
        "",
        "Visual must leave the hint line blank:\n{}",
        h.buffer_text()
    );
    h.press(KeyCode::Esc);

    h.press(KeyCode::Char('i'));
    type_str(&mut h, "hello");
    h.render();
    assert_eq!(
        h.status_rows()[2],
        "",
        "editing plain text must leave the hint line blank:\n{}",
        h.buffer_text()
    );
    h.press(KeyCode::Esc);

    h.press(KeyCode::Char(':'));
    h.render();
    assert_eq!(
        h.status_rows()[2],
        "",
        "cmdline input must leave the hint line blank:\n{}",
        h.buffer_text()
    );
    h.press(KeyCode::Esc);

    h.press(KeyCode::Char('/'));
    h.render();
    assert_eq!(
        h.status_rows()[2],
        "",
        "search input must leave the hint line blank:\n{}",
        h.buffer_text()
    );
}

#[test]
fn hint_line_appears_for_pasted_formula_text() {
    // #84：貼上走編輯器緩衝，不需額外接線；`=` 起頭的貼上同樣出提示。
    let mut h = Harness::new(120, 20);
    h.press(KeyCode::Char('i'));
    h.paste("=SUM(");
    h.render();
    let sum = crate::formula::function("SUM").expect("SUM must be in the table");
    assert!(
        compact(&h.status_rows()[2]).contains(sum.signature),
        "pasted `=SUM(` must show SUM's signature:\n{}",
        h.buffer_text()
    );

    // 清掉後只貼 `=`：回到函數清單段。
    h.press(KeyCode::Home);
    for _ in 0..5 {
        h.press(KeyCode::Delete);
    }
    h.paste("=");
    h.render();
    // TestBackend 寬字尾格的增量 diff 會留下殘影；精確字串由新 harness 釘住。
    assert!(
        compact(&h.status_rows()[2]).contains("支援的函數"),
        "pasted `=` must show the function list:\n{}",
        h.buffer_text()
    );
    let mut fresh = Harness::new(120, 20);
    fresh.press(KeyCode::Char('i'));
    fresh.paste("=");
    fresh.render();
    assert_eq!(
        compact(&fresh.status_rows()[2]),
        compact(FUNCTION_COUNT_HINT),
        "pasted `=` must show the count form:\n{}",
        fresh.buffer_text()
    );
}

#[test]
fn hint_line_blanks_after_enter_and_esc_end_the_edit() {
    // #84：Enter 確認或 Esc 取消後回到 Normal，第 3 列空白。
    for key in [KeyCode::Enter, KeyCode::Esc] {
        let mut h = Harness::new(120, 20);
        h.press(KeyCode::Char('i'));
        type_str(&mut h, "=SUM(1)");
        h.render();
        assert!(
            !h.status_rows()[2].is_empty(),
            "{key:?}: the hint line must be visible while editing:\n{}",
            h.buffer_text()
        );
        h.press(key);
        h.render();
        assert_eq!(h.state.mode(), Mode::Normal, "{key:?} must leave Insert");
        assert_eq!(
            h.status_rows()[2],
            "",
            "{key:?} must blank the hint line:\n{}",
            h.buffer_text()
        );
    }
}

#[test]
fn hint_line_updates_live_while_typing_and_moving_the_text_cursor() {
    // #84：提示隨打字與文字游標移動即時更新（每幀由 `app` 重新推導）。
    let mut h = Harness::new(120, 20);
    h.press(KeyCode::Char('i'));
    h.press(KeyCode::Char('='));
    h.render();
    let list = compact(&h.status_rows()[2]);
    assert_eq!(
        list,
        compact(FUNCTION_COUNT_HINT),
        "typing `=` must show the count form:\n{}",
        h.buffer_text()
    );

    type_str(&mut h, "SU");
    h.render();
    assert_eq!(
        compact(&h.status_rows()[2]),
        list,
        "a function-name prefix stays on the function list:\n{}",
        h.buffer_text()
    );

    type_str(&mut h, "M(");
    h.render();
    let sum = crate::formula::function("SUM").expect("SUM must be in the table");
    assert!(
        compact(&h.status_rows()[2]).contains(sum.signature),
        "typing `SUM(` must switch to SUM's signature:\n{}",
        h.buffer_text()
    );

    // 精確字串用新開的 harness 釘住（避開 TestBackend 寬字尾格的增量 diff 殘影）。
    let mut fresh = Harness::new(120, 20);
    fresh.press(KeyCode::Char('i'));
    type_str(&mut fresh, "=SUM(");
    fresh.press(KeyCode::Left);
    fresh.render();
    assert_eq!(
        compact(&fresh.status_rows()[2]),
        list,
        "moving the cursor back onto the name prefix must switch back to the list:\n{}",
        fresh.buffer_text()
    );
}

#[test]
fn hint_line_fits_80_and_60_columns_and_truncates_at_20_without_wrapping() {
    // #84 → #159：壓縮後的清單是 31 欄，80／60 欄都放得下整行；20 欄才截斷，
    // 截斷的是單行、不換行、不 panic，`F1` 指路不得溢到別處。
    let mut full = Harness::new(120, 20);
    full.press(KeyCode::Char('i'));
    full.press(KeyCode::Char('='));
    full.render();
    let hint = compact(&full.status_rows()[2]);
    assert!(!hint.is_empty(), "the function list must not be blank");

    for width in [80u16, 60u16] {
        let mut h = Harness::new(width, 20);
        h.press(KeyCode::Char('i'));
        h.press(KeyCode::Char('='));
        h.render();
        let rows = h.status_rows();
        assert_eq!(
            compact(&rows[2]),
            hint,
            "{width}-column terminal must fit the whole count line, got {:?}\n{}",
            rows[2],
            h.buffer_text()
        );
        assert_eq!(
            rows[1], "",
            "{width}-column terminal must leave the formula line blank in Insert"
        );
    }

    let mut narrow = Harness::new(20, 20);
    narrow.press(KeyCode::Char('i'));
    narrow.press(KeyCode::Char('='));
    narrow.render();
    let rows = narrow.status_rows();
    let shown = compact(&rows[2]);
    assert!(
        !shown.is_empty(),
        "20-column terminal must still show the hint:\n{}",
        narrow.buffer_text()
    );
    assert!(
        hint.starts_with(&shown),
        "20-column hint must be a display-width prefix, got {:?}\n{}",
        rows[2],
        narrow.buffer_text()
    );
    assert!(
        shown.len() < hint.len(),
        "20 columns must truncate the count line"
    );
    assert!(
        !shown.contains("F1"),
        "the F1 pointer must be cut off, not wrapped:\n{}",
        narrow.buffer_text()
    );
    assert_eq!(
        rows[1], "",
        "20-column terminal must leave the formula line blank in Insert"
    );
}

#[test]
fn hint_line_leaves_status_and_formula_rows_unchanged() {
    // #84：提示只在第 3 列；第 1 列格式與第 2 列公式列內容不受影響。
    let mut h = Harness::new(120, 20);
    h.press(KeyCode::Char('i'));
    type_str(&mut h, "=SUM(1)");
    h.render();
    let rows = h.status_rows();
    assert_eq!(
        rows[0],
        "[I][vim:on] Sheet1!A1 [1/1]",
        "status row 1 must stay byte-identical:\n{}",
        h.buffer_text()
    );
    assert_eq!(
        rows[1],
        "",
        "Insert leaves the formula line blank (#83):\n{}",
        h.buffer_text()
    );
    assert!(
        !rows[2].is_empty(),
        "the hint line must occupy row 3:\n{}",
        h.buffer_text()
    );

    h.press(KeyCode::Esc);
    h.render();
    let rows = h.status_rows();
    assert!(
        rows[0].starts_with("[N][vim:on] Sheet1!A1 [1/1]"),
        "status row 1 must keep its format:\n{}",
        h.buffer_text()
    );
    assert!(
        rows[0].ends_with("[+]"),
        "the committed formula makes the sheet unsaved:\n{}",
        h.buffer_text()
    );
    assert_eq!(
        rows[1],
        "=SUM(1)",
        "the formula line must show the committed formula again:\n{}",
        h.buffer_text()
    );
    assert_eq!(
        rows[2],
        "",
        "the hint line must clear once editing ends:\n{}",
        h.buffer_text()
    );
}
