//! 顯示文字與共用文字 primitive：投影、硬行、顯示寬量測、折行與截斷。
//!
//! 〈顯示文字〉由值（或公式原文）推導，供畫面、搜尋、自動適寬、溢出量測與
//! 書籤預覽讀取；[`cell_text`] 是格文字的投影，`editable_text`、公式列與預覽
//! 是別的事實（ADR-0063 §3）。
//!
//! 顯示寬只有這一份定義：editor、viewport、溢出顯示與自動適寬都經由
//! `display_width`（字串）、`char_display_width`（單字元）與
//! `split_at_display_width`（依寬切字）量同一種寬度。
//!
//! 實作刻意沿用渲染框架的寬度（`ratatui::text::Span::raw(..).width()`），
//! 不引入 `unicode-width`：量測與畫面同源，且不新增依賴。

use crate::model::{Align, Cell};

/// 儲存格顯示文字（ADR-0063）：公式取快取值；`Some` 但不以 `=` 起頭的
/// formula 取原文；其餘取值的顯示形式。
///
/// `model` 只存公式原文 + 值；投影是顯示層的事，但搜尋、自動適寬與書籤預覽
/// 也讀它，所以擁有者是 `text` 而不是 painter。
pub(crate) fn cell_text(cell: &Cell) -> String {
    if cell.is_formula() {
        return cell.value.to_string();
    }
    if let Some(f) = &cell.formula {
        return f.to_string();
    }
    cell.value.to_string()
}

/// 對齊的左側空白（顯示欄）：負位移（文字比可用寬還寬）夾到 0——那是
/// 溢出側的裁切（ADR-0060 §6）。
pub fn align_pad(width: usize, used: usize, alignment: Option<Align>) -> usize {
    align_offset(width, used, alignment).max(0) as usize
}

/// 一條已折行的行依對齊補左側空白；空白是顯示事實，不進緩衝、不進檔案。
pub fn align_line(line: &str, width: usize, alignment: Option<Align>) -> String {
    let pad = align_pad(width, display_width(line), alignment);
    if pad == 0 {
        line.to_string()
    } else {
        format!("{}{line}", " ".repeat(pad))
    }
}

/// 將 CRLF 與孤立 CR 正規化為 LF；保留其他字元。
pub fn normalize_line_endings(s: &str) -> String {
    if !s.contains('\r') {
        return s.to_string();
    }
    s.replace("\r\n", "\n").replace('\r', "\n")
}

/// 字串顯示寬度（ASCII 1 格，CJK 2 格；與畫面所用框架量測一致）。
pub(crate) fn display_width(s: &str) -> usize {
    ratatui::text::Span::raw(s).width()
}

/// 字串版硬行切分（保留尾端空行），供折行與自動適寬共用。
pub(crate) fn hard_lines(text: &str) -> Vec<&str> {
    text.split('\n').collect()
}

/// 自動適寬量測（#49）：含格內換行時取最長硬行的顯示寬。
pub(crate) fn autofit_width(text: &str) -> usize {
    hard_lines(text)
        .into_iter()
        .map(display_width)
        .max()
        .unwrap_or(0)
}

/// 單字元顯示寬度（供溢出切片，避免切半寬字）。
pub(crate) fn char_display_width(c: char) -> usize {
    ratatui::text::Span::raw(c.to_string()).width()
}

/// 依顯示寬切分：`head` 放得下 `max_width`，`tail` 為剩餘；寬字放不下則整字歸 `tail`。
pub(crate) fn split_at_display_width(s: &str, max_width: usize) -> (String, String) {
    let mut head = String::new();
    let mut used = 0usize;
    let mut tail_start: Option<usize> = None;
    for (idx, c) in s.char_indices() {
        let cw = char_display_width(c);
        if used + cw <= max_width {
            head.push(c);
            used += cw;
        } else {
            tail_start = Some(idx);
            break;
        }
    }
    match tail_start {
        Some(i) => (head, s[i..].to_string()),
        None => (head, String::new()),
    }
}

/// 依顯示寬截斷並以 `…` 收尾（#196 預覽列用；寬字元不拆）。
///
/// 通用文字 primitive，不是格投影的一部分（ADR-0063 §4）；`max_width` 為 0
/// 或放不下 `…` 時回空字串，呼叫端只會得到不多於 `max_width` 的顯示寬。
pub(crate) fn truncate_to_display_width(text: &str, max_width: usize) -> String {
    if display_width(text) <= max_width {
        return text.to_string();
    }
    let ellipsis = "…";
    let ellipsis_width = display_width(ellipsis);
    if max_width < ellipsis_width {
        return String::new();
    }
    let (head, _) = split_at_display_width(text, max_width - ellipsis_width);
    format!("{head}{ellipsis}")
}

/// 一條硬行依顯示寬折成多條字串；寬字不切半、寬 0 原樣一條。
///
/// `wrap_cell_text`（`ui::viewport`）與編輯窗格（`editor`）共用這一條：折行的
/// 語意只能有一份（ADR-0058）。
pub fn wrap_line(text: &str, width: usize) -> Vec<String> {
    if text.is_empty() {
        return vec![String::new()];
    }
    if width == 0 {
        return vec![text.to_string()];
    }
    let mut lines = Vec::new();
    let mut rest = text.to_string();
    while !rest.is_empty() {
        let (head, tail) = split_at_display_width(&rest, width);
        if head.is_empty() {
            // 行首放不下寬字：整字成行，保證進展。
            let ch = rest.chars().next().expect("non-empty rest has a char");
            let len = ch.len_utf8();
            lines.push(rest[..len].to_string());
            rest = rest[len..].to_string();
        } else {
            lines.push(head);
            rest = tail;
        }
    }
    lines
}

/// 對齊的起點位移（顯示欄；ADR-0060 §6）：未設定／靠左是 0，置中是
/// `(寬 − 用掉) / 2`（向下取整），靠右是 `寬 − 用掉`。文字比寬度寬時回負值
/// ——那是溢出側的裁切，由呼叫端處理。差額的奇數那一欄放右邊。
pub fn align_offset(width: usize, used: usize, alignment: Option<Align>) -> isize {
    match alignment {
        Some(Align::Center) => (width as isize - used as isize) / 2,
        Some(Align::Right) => width as isize - used as isize,
        Some(Align::Left) | None => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{CellError, Formula, Value};

    #[test]
    fn text_has_no_render_or_app_dependency() {
        // ADR-0063 §2：`text` 是 leaf；`ui`／`app` 不得反向出現在它裡面。
        let src = include_str!("text.rs");
        for module in ["ui", "app"] {
            let forbidden = format!("crate::{module}");
            assert!(
                !src.contains(&forbidden),
                "text.rs must not depend on {forbidden}"
            );
        }
    }

    fn cell(formula: Option<&str>, value: Value) -> Cell {
        Cell {
            formula: formula.map(Formula::new),
            value,
            style: crate::model::CellStyle::default(),
        }
    }

    #[test]
    fn a_formula_cell_shows_its_cached_value() {
        assert_eq!(cell_text(&cell(Some("=1+1"), Value::Number(2.0))), "2");
    }

    #[test]
    fn a_stored_non_formula_text_shows_itself() {
        // `Some` 就是公式格，但顯示只認 `=` 起頭者；直接構造的格（防禦路徑）
        // 顯示原文。
        assert_eq!(cell_text(&cell(Some("A1"), Value::Number(1.0))), "A1");
    }

    #[test]
    fn an_error_value_shows_its_code() {
        assert_eq!(
            cell_text(&cell(None, Value::Error(CellError::Div0))),
            "#DIV/0!"
        );
    }

    #[test]
    fn an_empty_cell_shows_an_empty_string() {
        assert_eq!(cell_text(&Cell::default()), "");
    }

    #[test]
    fn truncate_to_display_width_marks_truncation_with_an_ellipsis() {
        assert_eq!(truncate_to_display_width("abc", 5), "abc");
        assert_eq!(truncate_to_display_width("abcdef", 5), "abcd…");
        assert_eq!(truncate_to_display_width("中中中", 5), "中中…");
        assert_eq!(
            truncate_to_display_width("中", 1),
            "…",
            "never split a wide char"
        );
        assert_eq!(truncate_to_display_width("abc", 0), "");
    }

    #[test]
    fn autofit_width_uses_longest_hard_line() {
        assert_eq!(autofit_width("abc\ndefgh"), 5);
        assert_eq!(autofit_width("中\nab"), 2);
        assert_eq!(autofit_width("abc"), 3);
        assert_eq!(autofit_width(""), 0);
    }

    #[test]
    fn align_offset_puts_the_odd_column_on_the_right() {
        // ADR-0060 §6：差額的奇數那一欄放右邊；文字比寬度寬時回負值（換成
        // 左側溢出的位移）。位移以顯示欄計，與字串內容無關。
        assert_eq!(align_offset(10, 3, None), 0);
        assert_eq!(align_offset(10, 3, Some(Align::Left)), 0);
        assert_eq!(align_offset(10, 3, Some(Align::Center)), 3);
        assert_eq!(align_offset(10, 3, Some(Align::Right)), 7);
        assert_eq!(align_offset(4, 8, Some(Align::Center)), -2);
        assert_eq!(align_offset(4, 8, Some(Align::Right)), -4);
    }

    #[test]
    fn normalizes_crlf_and_cr_to_lf() {
        assert_eq!(normalize_line_endings("a\r\nb\rc\n"), "a\nb\nc\n");
        assert_eq!(normalize_line_endings("plain"), "plain");
        assert_eq!(normalize_line_endings(""), "");
    }

    #[test]
    fn display_width_counts_ascii_and_cjk() {
        assert_eq!(display_width(""), 0);
        assert_eq!(display_width("abc"), 3);
        assert_eq!(display_width("中文"), 4);
        assert_eq!(display_width("a中"), 3);
    }

    #[test]
    fn char_display_width_counts_one_for_ascii_and_two_for_cjk() {
        assert_eq!(char_display_width('A'), 1);
        assert_eq!(char_display_width('中'), 2);
    }

    #[test]
    fn split_at_display_width_keeps_wide_chars_whole() {
        // 由既有溢出案例搬來的切點：ASCII 剛好 12 格。
        let (head, tail) = split_at_display_width("hello world long text", 12);
        assert_eq!(head, "hello world ");
        assert_eq!(tail, "long text");
        let (head, tail) = split_at_display_width("abcdefghijklmno", 12);
        assert_eq!(head, "abcdefghijkl");
        assert_eq!(tail, "mno");
        // CJK 不切半：5 格放得下 中(2)+文(2)+A(1)，下一個字整字歸尾。
        let (head, tail) = split_at_display_width("中文ABC", 5);
        assert_eq!(head, "中文A");
        assert_eq!(tail, "BC");
        // 寬字放不下則 head 為空、整字留在 tail（呼叫端據此整字換行）。
        let (head, tail) = split_at_display_width("中", 1);
        assert_eq!(head, "");
        assert_eq!(tail, "中");
        // 剛好放滿與空字串都沒有剩餘。
        let (head, tail) = split_at_display_width("abc", 3);
        assert_eq!(head, "abc");
        assert_eq!(tail, "");
        let (head, tail) = split_at_display_width("", 5);
        assert_eq!(head, "");
        assert_eq!(tail, "");
    }
}
