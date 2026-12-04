# 列顯示文字由單一模組組裝

Status: accepted（實作見 #132。ADR-0058（2026-11-25）修訂「輸出契約」：編輯列
不再以 `Paint::head` 參與逐欄組字與溢出，改由〈編輯窗格〉切片覆蓋；`RowDisplay`
與 `draw` 的分工、其餘輸出契約不變。ADR-0059（2026-11-26）再修訂〈輸出契約〉：
回傳 `Vec<RowCell>` 並帶續格的來源欄，推翻「不傳 provenance」；同日實作。）

`ui::draw` 原本用約 200 行把一列的顯示文字「組」出來：離屏前綴掃描（ADR-0008）、`spill_row_display` 的溢出切片（ADR-0003）、折行截斷、編輯格 paint 頭、作用中阻擋與範圍編輯預覽。唯一可測的純函式只收到呼叫端已經組好的 `texts`／`widths`／`actives`；真正難的組合（#47 左緣溢出、#49 編輯頭、#118 掃描上界）只有 whole-screen 斷言覆蓋，`draw` 的組裝細節沒有任何單元測試面。

`draw` 裡還有一段 31 行的「借欄續格沿用來源樣式」回溯。它多欄溢出時在上一個空格就 `break`，結構上追不到來源；單欄溢出的唯一成功路徑複製到的必為 `Style::default()`（非作用中格的樣式恆為預設）。刪掉整段跑全套 787＋11 綠——它是死碼。

本 ADR 把「哪一格顯示什麼字」收成 `src/ui/row.rs` 的 `RowDisplay`：`draw` 每幀建一次，逐列取回每個可見欄的最終文字，只留樣式、表格與模式覆蓋（游標 paint 渲染、範圍編輯預覽）。視窗、欄寬預算、可見行預算、顯示列高與折行文字仍由 `viewport::derive` 每幀推導（ADR-0011），`Slice` 型別與語意不變。使用者可見行為完全不變。

## Decisions

- **模組與依賴**：新增 `src/ui/row.rs`（`ui::row`），持有 `RowDisplay`、私有的 `spill_row_display` 與 `spill_scan_start`。依賴方向固定為 `ui::row → {model, editor::Paint, text, ui::viewport 的切片型別, super::cell_text}`，不依 `app`；`ui::draw` 是唯一呼叫端。`spill_scan_start` 從 `viewport` 搬進來（它只服務這一支掃描），`viewport::painted_end` 改 `pub(super)`，`RowDisplay::cols` 與量測、命中幾何共用同一個可見欄右緣。
- （ADR-0063（2026-12-04））顯示文字的投影搬到 `text`：`ui::row` 改相依 `text::cell_text`，本節其餘依賴方向與輸出契約不變。
- **介面**：`RowDisplay::new(sheet, &Slice, cursor, selection, Option<&Paint>)`、`cols() -> Range<usize>`、`row(offset) -> Vec<String>`。每幀只推導一次的輸入在 `new` 結算：可見欄範圍、使用範圍左緣（#118；只在原點不在最左時求值）與呼叫端給的編輯格 paint。`row(offset)` 以 `viewport.top + offset` 定位，折行列直接取切片文字。
- **範圍**：模組擁有整列——離屏前綴掃描、溢出顯示、折行截斷／`\n` 串接、編輯格截斷頭。`draw` 的列迴圈不再有前綴、溢出呼叫、折行分支或樣式回溯。基準數字：列組裝迴圈 206 → 49 行，`draw` 本體 370 → 223 行。
- **輸出契約**：`Vec<String>`，長度與順序對齊 `cols()`，就是每個可見欄最後要顯示的文字。編輯游標格回傳 `paint.head`（供溢出長度計算，繪製由 `draw` 以 `paint_text` 取代）；離屏前綴也以同一份截斷頭為編輯格來源（#133）。範圍編輯預覽由 `draw` 取代。不回傳來源／樣式 provenance。（ADR-0059 改寫：回傳 `Vec<RowCell>`，帶 `borrowed_from` 來源欄，供字色解析。）
- **死碼刪除**：借欄續格的樣式回溯整段移除，樣式只取「游標／選取／預設」。規則明確化為「借欄續格一律用自身未作用樣式，來源的作用中樣式不外溢」；舊註解聲稱「沿用可見來源格樣式」與實作不符，一併修正。離屏來源由既有 screen test 釘住，可見來源新增一條 screen test。
- **折行**：折行文字仍由 `viewport::measure_row` 在 derive 時算好；模組只做「取前 `height` 行、以 `\n` 串接」。`RowLayout`／`Slice` 不改。折行列由結構保證不帶離屏前綴（`draw` 原本的 `debug_assert` 因此刪除），模組另加「每個可見欄恰有一份折行文字」的 `debug_assert`。
- **paint 時機**：`draw` 每幀在建立 `RowDisplay` 前算一次（它也是 paint 的渲染消費端）；模組不依賴 `Editor`，只拿 `Paint::head` 當編輯格的溢出輸入。與原本「每幀至多一次」相同。
- **凍結**：任何使用者可見差異都是 bug。原本記錄的離屏編輯前綴不一致（前綴讀模型文字而不是編輯緩衝）由 #133 修正：Insert 入口一律恢復 `follow`，可達路徑因此看不到離屏編輯格；前綴對編輯游標格仍防禦性地取 `Paint::head`，直接構造的狀態也不得讓模型文字外溢。
- **測試面**：`spill_row_display` 2 個與 `spill_scan_start` 3 個單元測試搬進 `src/ui/row.rs`（leaf name 不變）。新增 11 個組合單元測試：前綴＋可見合併（實際欄寬）、離屏硬換行停止、非空作用中離屏候選可溢出、可見作用中超寬來源可溢出、空作用中離屏格阻擋、等於欄寬的來源不借欄、編輯 head 取代模型文字、折行截斷、右緣截斷、CJK 跨前綴不切半、`cols` 夾取。新增 1 個 screen test 釘住可見來源的續格樣式。28 個 spill screen tests 與 layout 折行測試原封不動。

## 行為變更

空清單。這是重構：按鍵、畫面、狀態列格式與 xlsx 形狀都不變。刪除的樣式回溯在現行樣式下不產生任何可見值；`used_range()` 在原點為最左時不再求值，但該值原本就沒有消費者；paint 從迴圈內提前到迴圈前，輸入仍是同一幀的切片與游標。任何使用者看得到的差異都是 bug。

## Considered Options

- **把組裝併進 `viewport::derive`，讓 `Slice` 帶組好的格文字**：拒絕。會得到「當幀顯示內容只有一個事實源」與更薄的 `draw`，但 `derive` 要多收選取範圍、編輯器截斷頭與使用範圍，`Slice` 契約變更牽動命中幾何、視窗測試與 ADR-0011；覆蓋畫面（`?`／`F1`）時 derive 仍會白算組裝；`display_height_for_row` 的單列查詢也會跟著付組裝成本。若未來真的需要「slice 即畫面」，再另開決策。
- **只在 `ui.rs` 抽私有 helper（`prefix_for_row`／`row_texts`）**：拒絕。沒有可命名的擁有者與天然測試模組，`ui.rs` 仍是千行繪製器；下一次改顯示語意時，前綴、溢出、折行又會長回同一個函式。
- **保留樣式回溯，或改回傳 provenance**：拒絕。多欄溢出的回溯結構上追不到來源，單欄溢出的結果恆為預設；沒有任何消費者需要來源代號。若未來引入逐格型別樣式，再由那時的規則決定續格是否繼承。（2026-11-26：ADR-0059 帶來那個「逐格型別樣式」——字色；結論是回傳來源欄，`ui::row` 不解析樣式。）
- **模組只管溢出，折行分支留在 `draw`**：拒絕。`draw` 還留一個顯示分支，模組名為「row」卻只管一半，折行的截斷規則也永遠沒有單元測試面。
- **把範圍編輯預覽也搬進模組**：延後。預覽是模式覆蓋、不參與版面（ADR-0023），還要 `compose` 與編輯器錨定；搬進去會把模式狀態與樣式決策一起拖進模組。游標 paint 的 span 渲染同理留在 `draw`。

## Consequences

- `src/ui.rs` 由 974 行降到 734 行；列組裝（前綴、合併、溢出、折行、編輯頭）只在 `src/ui/row.rs`。`draw` 不再讀 `used_range()`、不再掃描工作表組前綴、不再重算可見欄右緣。
- 新增 `src/ui/row.rs`（含 16 個單元測試）；`spill_row_display`、`spill_scan_start` 不再是公開 API。`viewport::painted_end` 改 `pub(super)`。
- 測試面：5 個既有單元測試 leaf name 不變，執行路徑移到 `ui::row::tests`；行為測試 leaf name 447 → 448（唯一新增是
  `spill_visible_active_source_borrowed_cell_keeps_default_style`）；全套 790 → 802 個 bin 測試（含 3 ignored）＋ 11 個 CLI 測試。ADR-0015 的測試接縫不變（仍是 `ui`／viewport／editor／model 的單元測試與 `Harness`），沒有新增 production 接縫給測試。
- ADR-0003 的 Consequences 補上「借欄續格一律用自身未作用樣式，來源的作用中樣式不外溢」；本 ADR 只移動擁有者與測試面。
- ADR-0011 的推導契約不變：`derive` 仍是視窗、欄寬預算、可見行預算、顯示列高與折行文字的唯一入口；`draw` 改為「向 `ui::row` 要文字」，不再自行組字。該 ADR 以「後續」段落指向本 ADR。
- 已知邊緣（#133 已補正）：`AppState::start_insert`（`enter_insert`／`enter_insert_blank`／`enter_range_insert` 的共同入口）恢復 `follow`，使「編輯格必可見」成為 Insert 入口的不變式；`RowDisplay` 的離屏前綴與可見欄分支共用 `display_text`，編輯游標格一律取 `Paint::head`，模型原文不得從編輯格溢出。可達路徑（`i`／`a` 等按鍵）原本就因 `handle_key` 恢復跟隨而無使用者可見差異，此後不再依賴該副作用。
- `CODING_STANDARDS.md` 新增「Row display」一節：列文字只在 `RowDisplay` 組、每幀一份 `cols`／`used_left`、`spill_*` 私有、續格不得繼承作用中樣式、`ui::row` 不依賴 `app`。`GLOSSARY.md` 不新增條目：這是架構語彙，不是領域語彙（ADR-0015 的先例）。

## 後續（#133）

2026-11-10：#133 補正上方「凍結」與 Consequences 記錄的離屏編輯前綴邊緣；上方原決策保留為歷史記錄。

- `AppState::start_insert`（`enter_insert`／`enter_insert_blank`／`enter_range_insert` 的共同收尾）恢復 `follow`：編輯格必可見是 Insert 入口的不變式，不再依賴 `handle_key` 先恢復跟隨的副作用。
- `RowDisplay::display_text` 統一可見欄與離屏前綴的編輯格來源：`(row, col) == cursor` 且有 paint 時取 `Paint::head`；`is_active` 不變。前綴因此不會把模型原文餵進溢出計算。
- 測試面：新增 1 個 `ui::row` 單元測試、1 個 spill screen test 與 1 個 mouse screen test（Insert 入口鋪排經新增的 `Harness::stage_insert` 情境 hook；按鍵到不了該狀態，因為任何鍵都先恢復跟隨）。`ui::row` 共 18 個單元測試；全套 806 個 bin 測試（803 passed + 3 ignored）＋ 11 個 CLI 測試。`CODING_STANDARDS.md` 的「Row display」補上編輯格覆寫來源一句。
