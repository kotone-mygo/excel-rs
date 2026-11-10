# 視窗於幀邊界由單一模組推導

Status: accepted（`EditScope` 由編輯器的 `EditRow` 取代，ADR-0014）

> `EditScope` 已由編輯器的 `EditRow` 取代（ADR-0014）：viewport 的 `derive`／`row_display_height` 改收 `Option<&EditRow>`，推導契約不變；編輯格的捲動窗也改由編輯器擁有。其餘視窗推導、時機與不變式不變。
>
> 部分由 ADR-0022 修訂：`derive` 多收 `follow`；自由捲動時不追逐游標，跟隨時契約不變。

視窗目前由兩處推導。`AppState` 快取 `viewport_top`、`viewport_left`、`vis_cols`、`vis_lines`、`last_grid_width`、`last_grid_height`，移動、編輯、結構與切表命令共 29 處 `keep_visible`，每次都重跑一次寬度預算與顯示列高；`ui::draw` 再自行重算可見欄數、以 `top.min(cursor_row)`／`left.min(cursor_col)` 夾取原點，並逐列重新量測顯示列高與折行文字。兩者只能靠註解保證一致：對同一個事實給出不同答案時，編譯器不會發現。

六個快取欄位中，`last_grid_height` 沒有讀取者，`vis_cols` 只供首幀前回退使用，`last_grid_width` 只是該回退的開關；`AppState::visible_lines`／`visible_cols` 與 `ui::vis_from_area` 沒有呼叫者。ADR-0005 的「格游標所在列整列可見」也只在渲染層以 `debug_assert` 檢查，而 `row_display_height` 每列每幀被求值 2–3 次。

本 ADR 把推導收進 `src/ui/viewport.rs`，改為每幀一次：同一份結果供移動預算、狀態列與繪製使用，`draw` 不再重算或夾取。

## Decisions

- **模組**：`src/ui/viewport.rs` 屬顯示層，擁有視窗原點（列與欄）、可見欄預算、可見行預算、顯示列高規則與當幀的列切片。`ui` 仍只依 `model`／`vim`／共用 `text` 與編輯器（ADR-0014），`app` 呼叫 `ui::viewport`，依賴方向不變。可見欄預算與表格排版共用同一欄距常數：預算以欄寬＋欄距計，表格以同一欄距排版。
- **型別**：`Viewport { top, left, lines, cols }` 是跨幀保留的視窗與捲動錨點；`Slice { viewport, rows }` 是當幀結果；`RowLayout { height, wrapped }` 帶顯示列高，折行列另帶各可見欄已折行的文字；`EditRow` 是編輯中格的量測輸入（ADR-0014 取代原 `EditScope`）。
- **時機**：`draw_to` 每幀推導一次，輸入為格游標、前一個 `Viewport`（最小位移的滯後）、grid 寬高、`W` 與 `Option<&EditRow>`；結果的 `viewport` 存回 `AppState`，`Slice` 交給 `draw`。
- **繪製**：`draw` 只畫切片：不重算可見欄數、不夾取原點、不重量列高或折行；列起點即切片原點，欄終點為 `left + cols`。
- **移動**：命令不再同步視窗；Ctrl-D/U 的步長讀已存視窗的 `lines`（仍為可用行數／2 個邏輯列），`列高` 狀態以單列顯示列高查詢反映剛寫入的存量列高。
- **不變式**：ADR-0005 的「格游標所在列整列可見」（含存量列高超過可用行數的置頂降級）與欄可見性，在推導處以 `debug_assert` 檢查；`derive` 的性質測試涵蓋同一契約。

## Considered Options

- **只把兩份實作收進同一模組，維持每次移動同步**：拒絕。同一幀仍有兩次推導，正是本 ADR 要消除的漂移來源；每次按鍵也仍付一次完整推導。
- **只在 `draw` 推導，不保留原點**：拒絕。ADR-0005 的「目前原點已滿足就不動」需要前一個原點作輸入；只從格游標重算會在高列上跳動、丟失上方脈絡。
- **單一型別含列切片並整份存入 `AppState`**：拒絕。折行文字只對當幀有意義，跨幀保存會留下過期內容，且 `handle_key` 用不到。
- **維持現況，以註解約束兩份推導**：拒絕。一致性無法由編譯器檢查，不變式也只在有畫幀時檢查。

## Consequences

- 29 處 `keep_visible` 移除，命令不再同步視窗；視窗預算最多落後一個事件，主迴圈每次讀鍵前必先畫幀。
- 命令改讀已存預算：`Ctrl-D/U` 以 `viewport.lines` 為步長（仍為可用行數／2 個邏輯列）；`列高` 狀態以模組的單列顯示列高查詢搭配已存 `left`／`cols`／`lines` 與剛寫入的存量列高，按鍵後、畫幀前的查詢因此沿用上一幀預算。
- `toggle_wrap` 不需再顯式同步；下一幀推導自然套用新旗標。
- 首幀前回退（以預設 8 欄計的 `viewport_origin`、均勻欄寬假設）刪除；首幀前視窗為預設 `{ top: 0, left: 0, lines: 20, cols: 8 }`，正式路徑在第一次按鍵前必先畫幀。
- `last_grid_width`／`last_grid_height`、`vis_cols` 快取、`vis_from_area`、`AppState::visible_lines`／`visible_cols` 包裝與 `viewport_budget` 刪除；`AppState` 的六個視窗欄位收斂為單一 `viewport` 值。此欄位現已私有（本票當時暫為 crate 可見，供測試以賦值鋪排錨點）；私有化與測試表面改造由 ADR-0015 完成，測試改以具名查詢觀察、以情境 hook 鋪排。
- 折行結果在推導時計算一次並交給繪製；同一可見列不再於推導與繪製間重複量測（折行列一次，非折行列保留硬換行判定與繪製文字各一次）。
- 測試：以賦值鋪排視窗原點的測試改寫入 `viewport` 錨點；在按鍵後、畫幀前斷言視窗的測試須先 `render()`；首幀前 `last_grid_width == 0` 的斷言移除，雙值列高狀態行為不變；`assert_cursor_row_visible` 輔助由推導處檢查取代。
- ADR-0003、0004、0005、0008、0009 的顯示語意不變：溢出借欄、折行上限、高度感知原點、左緣溢出與硬換行列高沿用同一批規則；溢出組合與樣式仍屬渲染層，編輯格捲動窗改由編輯器擁有（ADR-0014）。
- ADR-0005 的不變式檢查位置由渲染層改到推導處；該 ADR 的 Consequences 相應修訂。

## 後續（#132／ADR-0030）

2026-11-09：列顯示文字的組裝（離屏前綴、溢出切片、折行截斷、編輯格截斷頭）從
`ui::draw` 移到 `src/ui/row.rs` 的 `RowDisplay`。推導契約不變：`derive` 仍是
視窗、欄寬預算、可見行預算、顯示列高與折行文字的唯一入口，`Slice`／`RowLayout`
型別與語意不動；`draw` 改成向 `ui::row` 要每列文字，不再自行組字，但仍不重算
視窗、列高或折行。原決策保留為歷史記錄。

## 後續（#136／ADR-0031）

2026-11-10：單列量測的公開介面收斂為 `viewport::row_height`（回
`RowHeight::{Stored, Display}`），可見欄／可見行／欄原點的預算夾取集中到私有
`clamped`；`scrolled_top` 改為它的消費者，不再自行重夾。推導契約不變：`derive`
仍每幀推導一次，仍是視窗、欄寬預算、可見行預算、顯示列高與折行文字的唯一入口，
且直接呼叫私有 `measure_row`，不經新查詢。原決策保留為歷史記錄。
