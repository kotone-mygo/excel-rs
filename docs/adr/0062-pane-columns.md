# 編輯窗格欄軸：一份事實，編輯器只收折行寬

Status: accepted（2026-12-04 定案、同日實作；由 `/grill-with-docs` 的三輪問答
收斂。補註 ADR-0058 §9／§11 與 ADR-0060 §10 的措辭，不改行為。渲染驗收沿用
`scripts/pty_cases/edit_pane.py` 與 `scripts/pty_cases/cell_align.py`。）

## 背景

編輯窗格（ADR-0058）的欄軸事實今天有三份拷貝：

- `viewport::pane_columns` 推導七個欄位：覆蓋槽位、各槽寬、窗格寬、編輯格槽位、
  對齊、游標借欄（`gutter`）與 `reserve`。
- `ui::PaneGeometry` 重述其中六個，`ui::pane_geometry` 再把 gutter 塞回
  `cols`／`widths`；`ui::draw_main` 另手組一個 `PaneLayout`，沒走
  `PaneColumns::layout`。全 repo 只有 `app::AppState::editor_pane_layout` 走
  `layout()`。
- `editor::PaneLayout::room` 與 `narrowed` 把 `reserve` 重新推成「少一欄」：
  `pane_columns` 說「右側借不到同一段的欄」，編輯器說「那代表 width - 1」。

ADR-0058 §9 說窗格幾何只有一份定義、§11 說寬由呼叫端給，ADR-0060 §10 說
「段尾保留一欄」是一條規則；程式把「一份」拆成三份。2026-11-27 的靠右修正
（`cc738ec`）必須同時改 `ui.rs` 與 `viewport.rs`，就是這個摩擦。

## Decisions

### 1. `viewport::pane_columns` 回答欄軸的全部事實

`PaneColumns` 收成四個事實加一個起點：

```rust
pub struct PaneColumns {
    /// 窗格覆蓋的第一個可見欄槽位（含借來畫游標的鄰欄）。
    pub first: usize,
    /// 覆蓋的每個槽位寬，左到右；最後一項可能是借來畫游標的鄰欄。
    pub widths: Vec<u16>,
    /// 文字折行用的窗格折行寬：覆蓋寬扣掉保留的一欄（至少 1），不含游標借欄。
    pub wrap_width: usize,
    /// 編輯格（合併時整個區域）自己佔的槽位：窗格再寬，這幾欄也一定被蓋掉。
    pub cell: Range<usize>,
    /// 這一格的水平對齊（ADR-0060 §10）。
    pub align: Option<Align>,
}
```

- **游標借欄併進 `first`／`widths`**：畫家與 `PaneSlices` 拿到的是「蓋哪些槽、
  各多寬」，不再自己 `cols.end += 1`、`widths.push`。
- **保留游標欄的旗標退場**：它唯一的用途是扣 `wrap_width`，扣減發生在產生它的
  地方。規則仍是 ADR-0060 §10：`align` 是置中／靠右、且段內沒有右鄰欄可借時，
  `wrap_width = 覆蓋寬 - 1`（覆蓋寬為 1 時仍是 1）。
- **`cols: Range` 收成 `first`**：`cols.end` 沒有讀者，界是 `widths.len()`。
- **`width` 改名 `wrap_width`**：沒有游標借欄時它就是 `widths` 的總和，有保留的
  一欄再少一欄（覆蓋寬為 1 時仍是 1）；借來的鄰欄不算進去。共用 `width` 會讓人
  以為 `sum(widths)` 恆等於折行寬。

`PaneColumns::layout` 仍在，回 `PaneLayout { width: wrap_width, align }`；
`ui` 與 `app` 都走它，沒有一個呼叫端自己組。

### 2. `editor` 只收折行寬與對齊

`editor::PaneLayout` 縮成：

```rust
pub struct PaneLayout {
    /// 折行用的窗格折行寬（reserve 已扣；至少 1）。
    pub width: usize,
    /// 這一格的水平對齊；`None` 是未設定（靠左）。
    pub align: Option<Align>,
}
```

- `room()` 退場：編輯器不再知道「保留游標欄」這件事，只把給定的寬折行。
- `narrowed()` 改名 `aligned()`：它原本兼作「滿行游標留不留本行」的旗標
  （`pane_layout` 的 `aligned` 參數），那個判斷只看對齊、與縮減無關。
- `plain(width)` 照留（測試與未設定對齊的格共用）；編輯器仍把寬夾在至少 1，
  `plain(0)` 的退化測試不變。

### 3. `ui::PaneGeometry` 只帶列向事實

`PaneGeometry` 改成 `{ columns: PaneColumns, row_start, row_end, height }`；
`draw_main` 的 `PaneLayout` 改由 `geom.columns.layout()` 得到。

### 4. `Option` 與退路不變

`pane_columns` 仍在游標欄不在可見欄時回 `None`，`app::editor_pane_layout` 仍退
`PaneLayout::plain(1)`。那是防禦，不是這次要收的接縫。

### 5. `pane_columns` 的第一組直接測試

`viewport.rs` 的行內 `mod tests`（`derive` 的測試也在那裡）新增八條，不需要畫面：

1. `a_pane_without_alignment_spans_to_the_segment_right_edge`：鋪到 `painted_end`，
   `wrap_width` 等於 `widths` 總和。
2. `a_frozen_pane_stops_at_the_divider`：游標在凍結段時不跨分割線。
3. `wrapping_and_range_edit_narrow_to_the_cell`：W 開與範圍編輯只到格（合併時
   整個區域）的右緣。
4. `a_right_aligned_pane_starts_at_the_segment_left_edge`（ADR-0060 §10）。
5. `a_right_aligned_pane_borrows_the_next_column_width`：`widths` 比覆蓋欄多一
   項（右鄰那欄的寬），`wrap_width` 只算覆蓋欄的總和。
6. `a_right_aligned_pane_without_a_neighbour_wraps_one_narrower`：`reserve` 那條
   規則的釘子——`widths` 沒有多出的鄰欄，`wrap_width` 是總和減一。
7. `a_centred_pane_narrows_to_the_cell`：左緣是游標欄、右緣是格右緣。
8. `a_cursor_outside_the_visible_columns_answers_none`。

端到端仍由
`src/tests/cell_align.rs::edit_pane_reserves_a_column_when_no_neighbour_is_available`
與 pty `cell_align.py` 釘住，不重複。

## Considered Options

- **只統一組裝**（`ui` 改走 `layout()`、`PaneGeometry` 收 `PaneColumns`，
  `reserve` 留在編輯器）：拒絕。三份拷貝少兩份，但 ADR-0060 §10 的縮減仍跨模組：
  producer 說 `reserve`、consumer 說 width - 1。
- **對齊也搬進 `viewport`**：拒絕。`viewport` 得看緩衝文字的行長才知道每行補多少
  空白，等於把 `editor` 的緩衝偷渡過去，接縫方向反了。
- **`width` 留成覆蓋總寬、另加 `wrap_width`**：拒絕。同一個決策兩個名字，
  呼叫端要自己挑。
- **保留 `reserve` 欄位給文件與測試**：拒絕。它已不影響任何消費者的行為，
  留著就是第二個真相。
- **保留 `cols: Range`**：拒絕。`cols.end` 沒有讀者。

## Consequences

- 退場：`PaneColumns::reserve`、`PaneColumns::cols`、`PaneColumns::width`、
  `PaneGeometry` 的六個欄向欄位、`draw_main` 的手組 `PaneLayout`、
  `editor::PaneLayout::room`、`editor::PaneLayout::narrowed`（改名 `aligned`）。
- 不變：`PaneSlices` 的輸入仍是每個槽位的寬（含游標借欄）；`app::editor_pane_layout`
  的呼叫形狀、`Option` 退路、檔案格式、渲染與鍵位。
- 文件：ADR-0058 §9／§11 與 ADR-0060 §10 各加一條日期註記；`GLOSSARY.md` 新增
  〈窗格折行寬〉，〈編輯窗格〉與〈硬行〉改用它。
- 實作時更新 `docs/agents/module-map.md` 的 `ui/viewport.rs` 與 `editor.rs` 條目。

## 行為變更

無。驗收是既有 `cargo test` 全綠，且 `scripts/pty_cases/edit_pane.py`、
`scripts/pty_cases/cell_align.py` 一字不改而過。

## 未涵蓋

- `Center` 的 Excel 編輯狀態仍未取樣（ADR-0060 §10）；這張票不動它。
- review 指出的另一半「可見欄範圍重複」（`ColumnWindows`、`RowDisplay`、
  `HitGeometry`）不在這裡。
