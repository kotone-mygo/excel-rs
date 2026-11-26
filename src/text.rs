//! 共用文字 primitive：換行正規化與顯示寬量測。
//!
//! 顯示寬只有這一份定義：editor、viewport、溢出顯示與自動適寬都經由
//! `display_width`（字串）、`char_display_width`（單字元）與
//! `split_at_display_width`（依寬切字）量同一種寬度。
//!
//! 實作刻意沿用渲染框架的寬度（`ratatui::text::Span::raw(..).width()`），
//! 不引入 `unicode-width`：量測與畫面同源，且不新增依賴。

use crate::model::Align;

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
