//! 視窗幾何：可見行／欄預算、左錨定、顯示列高、高度感知原點與游標列可見性。
//!
//! 屬顯示層；`app` 的視窗預算與 [`crate::ui::draw`] 共用同一份規則，
//! 依賴方向不變（只依 `model`）。

use crate::model::{MAX_COLS, Worksheet};

use super::{
    CELL_W, GRID_OVERHEAD_W, cell_text, edit_line_count, hard_line_slices, split_at_display_width,
};

/// 欄距：可見欄預算（[`col_draw_cost`]）與表格排版（`Table::column_spacing`）共用。
pub const COLUMN_SPACING: u16 = 1;

/// 編輯中格的緩衝覆蓋：欄位 + 目前編輯緩衝。
#[derive(Debug, Clone, Copy)]
pub struct EditScope<'a> {
    /// 編輯格欄索引。
    pub col: usize,
    /// 編輯緩衝（字元列）。
    pub buffer: &'a [char],
}

/// 由可用高度推可見行數（扣邊框/表頭/狀態列）。
pub fn visible_lines(area_height: u16) -> usize {
    (area_height.saturating_sub(3) as usize).max(1)
}

/// 由可用寬度推可見欄數（固定預設寬回退；實際排版以寬度預算為準）。
pub fn visible_cols(area_width: u16) -> usize {
    ((area_width.saturating_sub(GRID_OVERHEAD_W) / (CELL_W + COLUMN_SPACING)) as usize).max(1)
}

/// 每欄實際佔寬：欄寬 + [`COLUMN_SPACING`]（`Table::column_spacing`）。
pub fn col_draw_cost(width: u16) -> u16 {
    width.saturating_add(COLUMN_SPACING)
}

/// 由 grid 寬 + 左欄 + 各欄實際欄寬推可視欄數（寬度預算制）。
///
/// 從 `left` 起累加 `col_width(c)+COLUMN_SPACING`，`5 + 2 + Σ(w+spacing) ≤ grid_width`
/// 為止；至少 1 欄（再寬也保證游標欄本身可見），上界到 `MAX_COLS`。
pub fn visible_cols_for_sheet(grid_width: u16, left: usize, sheet: &Worksheet) -> usize {
    if left >= MAX_COLS {
        return 1;
    }
    let mut used: u16 = GRID_OVERHEAD_W;
    let mut count: usize = 0;
    for c in left..MAX_COLS {
        let cost = col_draw_cost(sheet.col_width(c));
        if used.saturating_add(cost) <= grid_width {
            used = used.saturating_add(cost);
            count += 1;
        } else {
            break;
        }
    }
    count.max(1)
}

/// 左錨定 + 游標整欄可見：由現 `left` 推新 `left`（寬度預算制）。
///
/// - `cursor_col < left` → 直接跳到 `cursor_col`。
/// - `cursor_col` 在 `[left, left+count(left))` 外 → `left` 右移直到游標整欄可見。
/// - 收窄/加寬未擠掉游標時 `left` 不動，右側由 `visible_cols_for_sheet` 動態補欄/擠欄。
pub fn viewport_left_for_sheet(
    grid_width: u16,
    cursor_col: usize,
    current_left: usize,
    sheet: &Worksheet,
) -> usize {
    let mut left = current_left.min(cursor_col.max(0));
    if cursor_col < left {
        return cursor_col;
    }
    // 右緣超出：右移 left 直到游標落入預算窗內（`count>=1` 保證終止）。
    for _ in 0..MAX_COLS {
        let cnt = visible_cols_for_sheet(grid_width, left, sheet);
        if cursor_col < left.saturating_add(cnt) {
            break;
        }
        if left >= cursor_col {
            break;
        }
        left = left.saturating_add(1);
    }
    left.min(cursor_col.max(0).min(MAX_COLS.saturating_sub(1)))
}

/// 視窗原點（保證游標可見；固定寬回退，未知 grid 寬或無工作表時使用）。
pub fn viewport_origin(
    cursor_row: usize,
    cursor_col: usize,
    viewport_top: usize,
    viewport_left: usize,
    vis_lines: usize,
    vis_cols: usize,
) -> (usize, usize) {
    let mut top = viewport_top;
    let mut left = viewport_left;
    if cursor_row < top {
        top = cursor_row;
    }
    if cursor_row >= top + vis_lines {
        top = cursor_row + 1 - vis_lines;
    }
    if cursor_col < left {
        left = cursor_col;
    }
    if cursor_col >= left + vis_cols {
        left = cursor_col + 1 - vis_cols;
    }
    (top, left)
}

/// 該列可見欄是否含格內換行；編輯中格以緩衝取代模型內容（#49）。
pub fn row_has_hard_break(
    sheet: &Worksheet,
    row: usize,
    left: usize,
    cols: usize,
    edit: Option<EditScope<'_>>,
) -> bool {
    let end = (left + cols).min(MAX_COLS);
    (left..end).any(|c| {
        if let Some(edit) = edit
            && c == edit.col
        {
            return edit.buffer.contains(&'\n');
        }
        cell_text(&sheet.get(row, c)).contains('\n')
    })
}

/// 單列顯示列高（與渲染層同算法；含編輯緩衝覆蓋，#49）。
///
/// 量測欄區間為 `left..left+cols`（可視欄預算）；供視窗原點與狀態列共用，
/// 上限由 [`wrap_display_height`] 保證「游標列整列可見」恆可達成（存量列高除外）。
///
/// - `W` 開啟：`min(各欄折行/硬行數最大值, vis_lines)`（存量列高不參與，沿用 ADR-0004）。
/// - `W` 關閉且含格內換行：`min(max(存量列高, 行數), vis_lines)`；存量列高是地板，不壓縮。
/// - `W` 關閉的編輯列：只看編輯緩衝硬行數（`max(存量列高, 硬行數)`），
///   不因同列鄰格折行而再增高；鄰格在列高內截斷。
/// - 其餘：存量列高（即使超過 `vis_lines`，沿用 ADR-0005 的置頂裁剪降級）。
/// - `W` 開啟的編輯列：沿用全列內容高度（含鄰格折行）。
pub fn row_display_height(
    sheet: &Worksheet,
    row: usize,
    left: usize,
    cols: usize,
    wrap_enabled: bool,
    vis_lines: usize,
    edit: Option<EditScope<'_>>,
) -> usize {
    let stored = sheet.row_height(row) as usize;
    let has_hard = row_has_hard_break(sheet, row, left, cols, edit);
    if !wrap_enabled && !has_hard {
        return stored;
    }
    if !wrap_enabled && let Some(edit) = edit {
        return wrap_display_height(stored.max(edit_line_count(edit.buffer)), vis_lines);
    }
    let end = (left + cols).min(MAX_COLS);
    let mut needed = if wrap_enabled { 1 } else { stored };
    for c in left..end {
        if let Some(edit) = edit
            && c == edit.col
        {
            needed = needed.max(edit_line_count(edit.buffer));
            continue;
        }
        let text = cell_text(&sheet.get(row, c));
        let width = sheet.col_width(c) as usize;
        needed = needed.max(wrap_cell_text(&text, width).len());
    }
    wrap_display_height(needed, vis_lines)
}

/// 視窗原點（列）：高度感知，保證游標列整列可見（ADR-0005）。
///
/// - 游標列在原點之上：原點上移到游標列（置頂）。
/// - 目前原點已讓游標列全可見：原點不動（不震盪）。
/// - 否則最小捲動：取仍塞得下的最小原點，保留最多上方脈絡；
///   全列高 1 時逐格等於舊 `cursor_row + 1 - vis_lines`。
/// - 游標列自身超過可見行數（存量列高 > 可用行數）：置頂後裁剪（best effort）。
///
/// `height_at` 為顯示列高來源（見 [`row_display_height`]），與渲染層同序。
pub fn viewport_origin_height_aware(
    cursor_row: usize,
    viewport_top: usize,
    vis_lines: usize,
    height_at: impl Fn(usize) -> usize,
) -> usize {
    let vis = vis_lines.max(1);
    if cursor_row < viewport_top {
        return cursor_row;
    }
    // 矮視窗 + 高存量列：任何原點都塞不下游標列，只能置頂裁剪。
    if height_at(cursor_row) > vis {
        return cursor_row;
    }
    let fits = |top: usize| -> bool {
        let mut acc = 0usize;
        for r in top..=cursor_row {
            acc += height_at(r);
            if acc > vis {
                return false;
            }
        }
        true
    };
    if fits(viewport_top) {
        return viewport_top;
    }
    // 由游標列往上擴，取仍塞得下的最小原點。
    let mut top = cursor_row;
    let mut acc = height_at(cursor_row);
    while top > 0 {
        let above = height_at(top - 1);
        if acc + above > vis {
            break;
        }
        acc += above;
        top -= 1;
    }
    top
}

/// 游標列可見不變式：整列全可見；存量列高超過可用行數時退為置頂裁剪。
///
/// `heights_from_top` 為自 `top` 起算的顯示列高序列（與渲染層同序）；
/// 游標列不在序列內、或序列不足以覆蓋游標列即不成立。
pub fn cursor_row_visible(
    top: usize,
    cursor_row: usize,
    heights_from_top: &[usize],
    vis_lines: usize,
) -> bool {
    let vis = vis_lines.max(1);
    let Some(off) = cursor_row.checked_sub(top) else {
        return false;
    };
    let Some(&height) = heights_from_top.get(off) else {
        return false;
    };
    let above: usize = heights_from_top[..off].iter().sum();
    if height > vis {
        return above == 0;
    }
    above + height <= vis
}

/// 由整幅 `Frame` 面積推可見行欄數（含垂直切分，扣狀態列）。
///
/// 與 [`crate::ui::draw`] 內切分一致：全高扣 3 列狀態列後為 grid 高，再扣
/// 表頭/邊框 3 列得 `vis_lines`；全寬扣行首欄 7 列後按欄寬得 `vis_cols`。
/// `app` 於每幀先以此同步 `vis_*` 與視窗原點，保證縮放終端機後
/// 可見範圍跟著變（原型已驗證做法）。
#[allow(dead_code)]
pub fn vis_from_area(area: ratatui::layout::Rect) -> (usize, usize) {
    let (grid, _) = super::split_areas(area);
    (visible_lines(grid.height), visible_cols(grid.width))
}

/// 折行純函數（#35，Seam：獨立於表格排版；量測一律顯示寬）。
///
/// - 先依 `\n` 切硬行（#49），每個硬行再依欄寬折行；尾端空行保留。
/// - 輸入顯示文字與欄寬（顯示寬），輸出折後行列；右空不承接，阻擋格無義。
/// - 寬字放不下則整字換行（不切半）；空字串回一行空；欄寬 0 退化為各硬行原文。
/// - 超長不截斷（截斷由 [`wrap_display_height`] + 呼叫端切片負責，無省略號）。
pub fn wrap_cell_text(text: &str, col_width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    for hard in hard_line_slices(text) {
        if hard.is_empty() {
            lines.push(String::new());
            continue;
        }
        if col_width == 0 {
            lines.push(hard.to_string());
            continue;
        }
        let mut rest = hard.to_string();
        while !rest.is_empty() {
            let (head, tail) = split_at_display_width(&rest, col_width);
            if head.is_empty() {
                // 行首仍放不下寬字：整字成行保證進展（欄寬 MIN=4 實務不走到）。
                let c = rest.chars().next().expect("non-empty rest has a char");
                let len = c.len_utf8();
                lines.push(rest[..len].to_string());
                rest = rest[len..].to_string();
            } else {
                lines.push(head);
                rest = tail;
            }
        }
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

/// 折行顯示高度（#35，ADR-0004）：`min(needed, vis_lines)`，至少一行。
///
/// - `needed` 為該列折行所需（各欄行數之最大，空列為 1）。
/// - `vis_lines` 為可見行數（`visible_lines` 語義，至少 1）；超長硬截斷無省略號。
pub fn wrap_display_height(needed: usize, vis_lines: usize) -> usize {
    needed.max(1).min(vis_lines.max(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrap_short_exact_ascii_and_empty() {
        // 短文全顯一行。
        assert_eq!(wrap_cell_text("hi", 12), vec!["hi".to_string()]);
        // 剛好整欄只佔一行（12 格）。
        assert_eq!(
            wrap_cell_text("123456789012", 12),
            vec!["123456789012".to_string()]
        );
        // ASCII 長文連續硬折（欄寬 12）。
        assert_eq!(
            wrap_cell_text("hello world long text", 12),
            vec!["hello world ".to_string(), "long text".to_string()]
        );
        // 空顯示維持一行空。
        assert_eq!(wrap_cell_text("", 12), vec!["".to_string()]);
    }

    #[test]
    fn wrap_cjk_no_split_and_height_capped_by_vis_lines() {
        // 寬字不切半：欄寬 5，"中文ABC" 佔 2+2+1=5 剛好，下一字換行。
        assert_eq!(
            wrap_cell_text("中文ABC", 5),
            vec!["中文A".to_string(), "BC".to_string()]
        );
        // 顯示高度 = min(needed, vis_lines)，至少一行；超長硬截斷無省略號。
        assert_eq!(wrap_display_height(1, 14), 1);
        assert_eq!(wrap_display_height(2, 14), 2);
        assert_eq!(wrap_display_height(10, 3), 3);
        assert_eq!(wrap_display_height(0, 5), 1);
        // 截斷無省略號：取前 vis_lines 行即是顯示內容。
        let lines = wrap_cell_text("hello world long text plus more plus more", 12);
        let h = wrap_display_height(lines.len(), 2);
        assert!(!lines[..h].join("\n").contains('…'));
        assert_eq!(h, 2);
    }

    #[test]
    fn origin_height_aware_matches_logical_rule_when_uniform() {
        // 全列高 1：逐格等於舊邏輯（`cursor < top → top=cursor`；`cursor ≥ top+vis → cursor+1-vis`）。
        for cursor in 0..14usize {
            for top in 0..14usize {
                for vis in 1..6usize {
                    let mut want = top;
                    if cursor < want {
                        want = cursor;
                    }
                    if cursor >= want + vis {
                        want = cursor + 1 - vis;
                    }
                    let got = viewport_origin_height_aware(cursor, top, vis, |_| 1);
                    assert_eq!(got, want, "cursor={cursor} top={top} vis={vis}");
                }
            }
        }
    }

    #[test]
    fn origin_height_aware_keeps_cursor_row_fully_visible() {
        // 高度序列（含與 vis 同高、以及超過 vis 的存量列高）。
        let h = |r: usize| [2usize, 1, 3, 1, 5][r.min(4)];
        for vis in 1..8usize {
            for top in 0..5usize {
                for cursor in 0..5usize {
                    let t = viewport_origin_height_aware(cursor, top, vis, h);
                    let heights: Vec<usize> = (t..=cursor).map(h).collect();
                    assert!(
                        cursor_row_visible(t, cursor, &heights, vis),
                        "cursor={cursor} top={top} vis={vis} got={t}"
                    );
                    // 僅在實際捲動時要求最小捲動（原點原本已可見時刻意不動；上移分支為置頂語意）。
                    if t != top && cursor >= top && t > 0 {
                        let sum: usize = (t - 1..=cursor).map(h).sum();
                        assert!(sum > vis, "not minimal: cursor={cursor} vis={vis} t={t}");
                    }
                    // 幂等：以結果為原點再算一次不動（不震盪）。
                    assert_eq!(viewport_origin_height_aware(cursor, t, vis, h), t);
                }
            }
        }
    }

    #[test]
    fn cursor_row_visible_requires_full_row_and_top_for_oversized() {
        assert!(cursor_row_visible(0, 1, &[2, 1], 3));
        assert!(!cursor_row_visible(0, 1, &[2, 1], 2));
        assert!(cursor_row_visible(1, 1, &[1], 2));
        // 存量列高 > 可見行數：只能置頂裁剪。
        assert!(cursor_row_visible(2, 2, &[8], 2));
        assert!(!cursor_row_visible(1, 2, &[1, 8], 2));
        // 游標列不在序列內（原點在游標列之下）即不成立。
        assert!(!cursor_row_visible(3, 2, &[1], 5));
    }

    #[test]
    fn wrap_all_types_share_same_hard_break_rule() {
        // 全型別同一折行規則：以下皆為各型別顯示文字的字元硬折（欄寬內按顯示寬切分）。
        assert_eq!(
            wrap_cell_text("987654321098765", 12),
            vec!["987654321098".to_string(), "765".to_string()]
        );
        assert_eq!(
            wrap_cell_text("2024-01-02", 5),
            vec!["2024-".to_string(), "01-02".to_string()]
        );
        assert_eq!(
            wrap_cell_text("FALSE", 4),
            vec!["FALS".to_string(), "E".to_string()]
        );
        assert_eq!(
            wrap_cell_text("ABCDE12345FGHIJ67890", 12),
            vec!["ABCDE12345FG".to_string(), "HIJ67890".to_string()]
        );
        assert_eq!(
            wrap_cell_text("#DIV/0!", 4),
            vec!["#DIV".to_string(), "/0!".to_string()]
        );
    }

    #[test]
    fn wrap_wide_char_boundary_never_splits() {
        // 放不下的寬字整字換行，不切半。
        assert_eq!(
            wrap_cell_text("AB中", 3),
            vec!["AB".to_string(), "中".to_string()]
        );
        assert_eq!(
            wrap_cell_text("A中文B", 4),
            vec!["A中".to_string(), "文B".to_string()]
        );
        assert_eq!(
            wrap_cell_text("中文測試", 6),
            vec!["中文測".to_string(), "試".to_string()]
        );
        // 欄比寬字窄：整字成行保證進展。
        assert_eq!(wrap_cell_text("中", 1), vec!["中".to_string()]);
        // 高度下限：可見行數退化為 0 仍至少一行。
        assert_eq!(wrap_display_height(5, 0), 1);
    }

    #[test]
    fn wrap_hard_line_breaks_before_width_wrap() {
        // #49：先按 `\n` 硬切，再依欄寬折行；尾端空行保留。
        assert_eq!(
            wrap_cell_text("a\nb", 12),
            vec!["a".to_string(), "b".to_string()]
        );
        assert_eq!(
            wrap_cell_text("a\n", 12),
            vec!["a".to_string(), "".to_string()]
        );
        assert_eq!(
            wrap_cell_text("\n", 12),
            vec!["".to_string(), "".to_string()]
        );
        assert_eq!(
            wrap_cell_text("ab\ncdef", 3),
            vec!["ab".to_string(), "cde".to_string(), "f".to_string()]
        );
        assert_eq!(
            wrap_cell_text("中文\nAB", 4),
            vec!["中文".to_string(), "AB".to_string()]
        );
    }

    #[test]
    fn row_height_grows_for_hard_break_and_edit_buffer() {
        use crate::model::Cell;
        let mut ws = Worksheet::new("S");
        ws.set(0, 0, Cell::from_input("a\nb")).unwrap();
        // W 關：內容行數成長，存量列高是地板。
        assert_eq!(row_display_height(&ws, 0, 0, 8, false, 10, None), 2);
        ws.set_row_height(0, 4).unwrap();
        assert_eq!(row_display_height(&ws, 0, 0, 8, false, 10, None), 4);
        // W 開：忽略存量，取內容高度。
        assert_eq!(row_display_height(&ws, 0, 0, 8, true, 10, None), 2);
        // 超過 vis_lines 封頂。
        ws.set(1, 0, Cell::from_input("1\n2\n3\n4\n5")).unwrap();
        assert_eq!(row_display_height(&ws, 1, 0, 8, false, 3, None), 3);
        // 無硬換行：存量列高原樣返回（即使超過 vis）。
        ws.set(2, 0, Cell::from_input("plain")).unwrap();
        ws.set_row_height(2, 8).unwrap();
        assert_eq!(row_display_height(&ws, 2, 0, 8, false, 3, None), 8);
        // 編輯緩衝：W 關取 max(存量, 硬行數)，W 開取全列內容高度。
        let buf: Vec<char> = "x\ny\nz".chars().collect();
        let edit = EditScope {
            col: 0,
            buffer: &buf,
        };
        assert_eq!(row_display_height(&ws, 3, 0, 8, false, 10, Some(edit)), 3);
        ws.set_row_height(3, 5).unwrap();
        assert_eq!(row_display_height(&ws, 3, 0, 8, false, 10, Some(edit)), 5);
        assert_eq!(row_display_height(&ws, 3, 0, 8, true, 10, Some(edit)), 3);
        // 緩衝取代模型內容：模型無硬換行，緩衝有 → 仍成長。
        assert!(row_has_hard_break(&ws, 3, 0, 8, Some(edit)));
    }

    #[test]
    fn edit_row_height_ignores_neighbor_wrap_when_w_off() {
        use crate::model::Cell;
        let mut ws = Worksheet::new("S");
        ws.set(0, 0, Cell::from_input("plain")).unwrap();
        ws.set(0, 1, Cell::from_input("a\nb\nc\nd\ne\nf")).unwrap();
        let buf: Vec<char> = "x\ny\nz".chars().collect();
        let edit = EditScope {
            col: 0,
            buffer: &buf,
        };
        // 編輯列高只取緩衝硬行數；鄰格折行不把它推到 6。
        assert_eq!(row_display_height(&ws, 0, 0, 8, false, 10, Some(edit)), 3);
        // W 開啟時仍取全列內容高度。
        assert_eq!(row_display_height(&ws, 0, 0, 8, true, 10, Some(edit)), 6);
    }
}
