# 顯示文字：投影與量測收進 `text`

Status: accepted（2026-12-04 定案、同日實作；由 `/grill-with-docs` 的兩輪問答
收斂。補註 ADR-0030／ADR-0060 的依賴方向與符號，不改行為。渲染驗收見
`scripts/pty_cases/help_overlay.py`、`scripts/pty_cases/search_case.py`、
`scripts/pty_cases/marks_list.py`。）

## 背景

〈顯示文字〉是 glossary 的領域詞：由值（或公式原文）推導、供畫面與其他讀者
使用，不是值本身。今天它的投影與量測都住在 painter：

- `ui::cell_text`：`Cell` → 字串（公式 → 快取值；`Some` 但不以 `=` 起頭的
  formula → 原文；其餘 → 值）。九行，卻是搜尋、自動適寬與書籤預覽共用的事實；
  這三個非渲染的讀者因此要 `use crate::ui`。
- `ui::hard_line_slices`：以 `\n` 切硬行（保留尾端空行）。`ui::viewport` 的
  `wrap_cell_text` 用它切，再交 `text::wrap_line` 折；一個折行語意跨兩層。
- `ui::autofit_width`：最長硬行的 `display_width`。量寬的 primitive 早在
  `text`，只有「取哪一條」留在 painter。
- `ui::truncate_to_display_width`：私有；三個呼叫點（說明圖例、工作表名、
  書籤預覽的附加列）都是覆蓋／清單的整行文字，不是格投影。

`text` 今天已是「顯示寬只有這一份定義」的 leaf：`editor`、`viewport`、
`ui::row`、`formula`、`status` 等都靠它，且它已 import `model::Align`；module-map
對它的描述是 "The one definition of display width"。顯示文字的投影與量測反而
沒有家，`ui::cell_text` 的 doc 只能寫「渲染層擁有」。

`CODING_STANDARDS.md` 把現狀寫成規則（「keep `super::cell_text` as the one
mapper」），所以「擁有者是誰」一直沒有被問。2026-12-04 的架構檢視候選 2 指出
這條摩擦；ADR-0062 是同一種「一份事實換一個擁有者」的前例。

## Decisions

### 1. `text` 是〈顯示文字〉的唯一擁有者

搬進 `src/text.rs`：

```rust
pub(crate) fn cell_text(cell: &Cell) -> String;
pub(crate) fn hard_lines(text: &str) -> Vec<&str>;
pub(crate) fn autofit_width(text: &str) -> usize;
pub(crate) fn truncate_to_display_width(text: &str, max_width: usize) -> String;
```

- `hard_line_slices` 更名 `hard_lines`：模組裡已有 `wrap_line`，`slice` 這個字
  不承載語意；保留尾端空行的切分行為不變。
- `ui` 不再有 `cell_text`、`hard_line_slices`、`autofit_width`；不做 re-export。
  `ui::row`、`ui::viewport`、`app` 改讀 `crate::text`（`app` 的呼叫點是全限定
  路徑）。
- 函式名沿用 `cell_text`：`AppState::cell_text`（`cfg(test)` 的測試查詢）與
  `src/tests/*` 的斷言都用這個名字；改名只換招牌。
- `ui` 仍然只畫；投影與量測不進 `ui`。

### 2. 依賴方向

`text → model`（`Align` 之外新增 `Cell`；值只經 `Display` 讀，公式判定用
`Cell::is_formula`）；`ui`、`viewport`、`editor`、`app` → `text`。`text` 仍是
leaf：
不 import `ui`、`app`；`model` 不 import `text`。

`app` 仍 import `ui::OverlayKind`（幀協定）。消失的是「為一個文字事實 import
painter」那條邊，不是整個 `app → ui`。

### 3. 投影的三種情況不變；其他投影不是它的重複

`cell_text` 的行為逐字保留：

1. `Cell::is_formula()` 為真 → `value.to_string()`（快取值）。
2. `formula` 是 `Some` 但 `is_formula()` 為假 → 原文。既有讀取器不會產生這種
   `Cell`；今天只有直接構造的 `Cell`（測試與防禦路徑）到得了。本輪不改這條
   分支。
3. 其餘 → `value.to_string()`。

刻意不同的投影留在原處，ADR 在此記明它們不是重複：

- `Cell::editable_text`：Insert 的初始文字（公式原文；必要時補 `'` 逃生口）。
- `AppState::formula_line_text`：公式列（公式原文，或錯誤原因）。
- `mark_preview` 的公式分支：`"{raw} → {value}"`（書籤預覽兩者都要）。
- 範圍編輯預覽：待確認的原始文字＋插入段，單列截斷。

`Value` 的 `Display` 仍是檔案／CSV 的值表示；投影只是用它取「值」那一面。

### 4. 截斷是文字 primitive，不是格投影的一部分

`truncate_to_display_width` 一起搬，但定位是「任何一行顯示文字依寬截斷、以
`…` 收尾」的 primitive：它只依賴 `display_width` 與 `split_at_display_width`，
服務說明圖例、工作表名與書籤預覽列。`ui` 保留呼叫端的組字（標籤、提示字），
不保留第二份實作。review 把它寫成顯示文字的一部分；本 ADR 依實際呼叫點改成
primitive。

### 5. 介面維持自由函式，不做 `DisplayText` 型別

候選 1 的 `PaneColumns` 是值型別，因為七個欄位互相依賴；這裡只有一個字串，
硬行與寬是便宜推導，各讀者要的面也不同（`RowCell` 要 owned text、autofit 要
最大寬、truncate 要截斷、search 要小寫比對）。型別化會讓多數呼叫端付另一面
的成本，也把 `String` 的所有權藏起來。

### 6. 測試面

- `ui.rs` 的兩條直接測試搬進 `text.rs`：
  `truncate_to_display_width_marks_truncation_with_an_ellipsis`、
  `autofit_width_uses_longest_hard_line`。
- 新增四條 `cell_text` 直接測試：`a_formula_cell_shows_its_cached_value`、
  `a_stored_non_formula_text_shows_itself`、`an_error_value_shows_its_code`、
  `an_empty_cell_shows_an_empty_string`。
- 新增一條 leaf 守則測試 `text_has_no_render_or_app_dependency`：`text.rs` 不得
  出現 `crate::ui`／`crate::app`（ADR-0051 §4 的先例）。
- `ui::viewport`、`ui::row` 既有的折行／溢出／續格測試不動；harness 與
  screen tests 的 `AppState::cell_text` 斷言不動。

### 7. 詞條與文件

- `GLOSSARY.md`：〈顯示文字〉的用途改為「供畫面、搜尋、自動適寬、溢出量測與
  書籤預覽讀取」；〈搜尋〉改為比對〈顯示文字〉；〈Value〉的 avoid 改成「顯示
  文字（那是推導出來的）」。不新增條目——這是架構語彙，不是領域語彙
  （ADR-0015／ADR-0030 的先例）。
- `CODING_STANDARDS.md`：「keep `super::cell_text`」改 `text::cell_text`。
- `docs/agents/module-map.md`：`text.rs` 的 job 與 symbols 補上投影與量測；
  `ui.rs` 的 symbols 移除 `cell_text`、`autofit_width`；Dependency direction 的
  `text → model` 邊補上 `Cell`。
- ADR-0030 的「模組與依賴」加一行日期註記指向本 ADR，不改寫原文；ADR-0060 的
  〈背景〉與自動適寬段落各加一行（`ui::cell_text`／`ui::autofit_width` 已搬到
  `text`）。

## Considered Options

- **新開 `src/display.rs`，`text` 只留 primitive**：拒絕。`wrap_cell_text` 會
  變成硬行切分（display）＋折行（text）兩個模組，正是今天要收掉的接縫。
- **`model::Cell::display_text`**：拒絕。model 擁有顯示，與 ADR-0030 及
  glossary 的〈Value〉相衝；model 只存公式原文與值。
- **只搬 `cell_text`，硬行與自動適寬留在 `ui`**：拒絕。`autofit_width` 是
  「最長硬行」的 fold；留在 painter 就沒有把量測與投影收在一起，`app` 仍為
  一個文字事實 import `ui`。
- **截斷留在 `ui`**：拒絕。它是字串層操作，留著就是 painter 裡的第二個文字
  utility；搬走不需要改任何呼叫端的組字。
- **`DisplayText` 值型別**：拒絕。見 §5。
- **把 `text` 改名 `display_text`**：拒絕（本輪）。`text` 也服務編輯緩衝與
  CSV 的換行正規化，名字仍成立；改名只換招牌，不動接縫。

## Consequences

- `src/ui.rs` 少四個 helper 與兩條測試；`src/text.rs` 多出投影與量測，並新增
  `model::Cell` 的引用（值只經 `Display`，公式判定用 `Cell::is_formula`）。
- `hard_line_slices` 的呼叫點（`autofit_width`、`wrap_cell_text`）改
  `hard_lines`。
- `ui::row` 的 `display_text` 與 `ui::viewport` 的折行／硬換行判定改讀
  `text::cell_text`；行為不變。
- `AppState::cell_text`、`src/tests/*` 與 `test_support` 的斷言不動；只有
  `src/tests/layout.rs` 一行註解同步改 `text::`。
- 文件：本 ADR、GLOSSARY 三處、ADR-0030 與 ADR-0060 的註記、
  `CODING_STANDARDS.md`、`docs/agents/module-map.md`。
- 沒有的：`ui` 的繪製、`RowDisplay` 的列組裝（ADR-0030）、`Value::Display`
  的檔案表示、搜尋的大小寫規則（ADR-0027）、合併與自動適寬的政策（留在
  `app`）。

## 行為變更

無。驗收是既有 `cargo test` 全綠，且 `scripts/pty_cases/help_overlay.py`、
`scripts/pty_cases/search_case.py`、`scripts/pty_cases/marks_list.py` 一字不改
而過。

## 未涵蓋

- `editable_text`、公式列、範圍編輯預覽與書籤預覽的組字（§3）。
- 2026-12-04 架構檢視候選 3 以後的模組（input session、命令列、recovery、
  formula fallback）。
