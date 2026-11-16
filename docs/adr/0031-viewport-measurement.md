# 顯示列高由單一視窗量測查詢提供

Status: accepted（實作見 #136）

顯示層的單列量測有兩支公開函式，都只是把私有 `measure_row` 的七個參數原樣轉手：`display_height` 回 `usize`、`row_display_height` 回 `Option<usize>`（`src/ui/viewport.rs:411–440`）。兩支都要求呼叫端自己準備 `left`／`cols`／`lines`，而「可見欄預算」與「可見行預算」的夾取因此散在三處：`app::display_height_for_row` 傳 `.max(1)` 並自己挑表、組預算（`src/app.rs:1743–1761`），`scrolled_top` 再夾一次同一份預算（`src/ui/viewport.rs:455–458`），`derive` 又從 grid 寬高自行推導。同一份預算三個地方各自回答，兩支函式各自解釋回傳值；`None` 代表「非內容驅動」的語意只活在註解與呼叫端的 `if let` 裡。

介面沒有說出它已經知道的事：`measure_row` 早已算出「這一列是不是內容驅動」與「顯示列高是多少」，公開面卻把它拆成兩種回傳型別，再由呼叫端猜。狀態列的「列高 N（顯示 M）」與滾輪步長其實是同一個問題的兩個面向。

本 ADR 把單列量測收成一支 viewport-aware 查詢 `viewport::row_height`：收已推導的 `Viewport`、擁有預算夾取、回傳 `RowHeight::{Stored, Display}`；`scrolled_top` 成為它的第二個消費者，不再自行重夾。`derive` 仍是每幀唯一入口與折行文字的唯一輸出者，直接呼叫私有 `measure_row`。使用者可見行為完全不變。

## Decisions

- **介面**：自由函式 `row_height(sheet, viewport, row, wrap_enabled, edit)`，`Viewport` 按值（四個 `usize` 的 `Copy`）。回傳 `RowHeight`：`Stored(usize)` 為 W 關且無格內換行的存量列高，`Display(usize)` 為 W 開或含格內換行的顯示列高；`height()` 回兩者之一的列高，`display_height()` 只在 `Display` 回 `Some`。列舉讓「哪一種列高」進入型別，取代舊 `Option` 的隱含語意。
- **預算夾取**：私有 `clamped(viewport) -> (left, cols, lines)` 把 `left` 夾到 `MAX_COLS - 1`、`cols` 與 `lines` 各至少 1；`row_height` 與 `scrolled_top` 共用。`top` 不進 helper——`scrolled_top` 的 `viewport.top.min(MAX_ROWS - 1)` 與量測預算無關。`derive` 不經過 `clamped`：它的預算由 grid 寬高推導（`visible_cols_for_sheet`／`visible_lines`），夾已存值是另一條路徑，繞進去會把兩條推導路徑混在一起。
- **派生路徑**：`derive` 的九個輸入、每列記憶化、`MeasuredRow` 與折行文字生產、跟隨不變式的 `debug_assert` 全部不動；它繼續直接呼叫 `measure_row`，不經 `row_height`（經由查詢會丟掉 `wrapped`，且同一幀對同一列量兩次）。
- **呼叫端**：`app::display_height_for_row` 只剩一次 `row_height(…)`，不再傳 `left`／`cols`／`lines`，也不再 `.max(1)`；`app::scroll_viewport_rows` 以傳值呼叫 `scrolled_top`。狀態列查詢仍發生在按鍵後、畫幀前，沿用已存的 `Viewport`（ADR-0011）。
- **凍結**：`Slice`／`RowLayout`／`Viewport` 欄位不變；`visible_lines`／`visible_cols_for_sheet`／`painted_end` 仍為推導內部；`hit_test`、UI 繪製與 `ui::row` 不動。任何使用者可見差異都是 bug。
- **測試面**：10 個 `row_display_height` 斷言改為 `row_height(…).display_height()`，5 個 `scrolled_top` 測試改傳值呼叫，leaf name 全部不變；刪除只轉手的 `measured_height` 測試 helper；新增三條（夾取、`Stored`／`Display` 契約、`scrolled_top` 不再自行夾取）。

## 行為變更

空清單。這是重構：按鍵、畫面、狀態列格式與 xlsx 形狀都不變。對 `derive` 產出的有效 `Viewport`，`clamped` 是恆等變換；手造的非法值（`cols = 0`、`lines = 0`、`left >= MAX_COLS`）從「恰好也能跑」變成有定義且由測試釘住的行為。狀態列的雙值條件、查詢時機與格式逐位相同。

## Considered Options

- **方法掛在 `Viewport` 上（`viewport.row_height(…)`）**：拒絕。呼叫端讀起來短一點，但錨點不擁有量測政策——它還需要 `Worksheet`、`W` 與編輯緩衝，這些都不是 `Viewport` 的一部分；而且模組現有的介面（`derive`、`scrolled_top`、`hit_test`）全是自由函式。
- **回傳公開 struct `{ height, content_driven }`**：拒絕。欄位組合可被構造成非法狀態（例如 `content_driven: false` 卻帶折行高度），呼叫端仍要自己判斷哪個欄位有意義。列舉只有兩個合法狀態，`match` 強迫呼叫端表態。
- **查詢收 `&Slice`，或跨幀保存上一幀的 `Slice`**：拒絕。ADR-0011 已明確拒絕跨幀保存折行文字（會留下過期內容），而狀態列查詢發生在畫幀之前、根本沒有當幀的 `Slice`；`Viewport` 才是跨幀保留的錨點。
- **`derive` 改走新查詢（單一量測入口）**：拒絕。`derive` 需要每個可見欄的折行文字與每列只量一次的記憶化；走 `row_height` 會丟掉 `wrapped` 並在同一幀對同一列量兩次。查詢只服務外部呼叫端。

## Consequences

- `src/ui/viewport.rs` 的公開量測面由兩支函式（7 參數、兩種回傳型別）收斂為一支查詢（5 輸入）＋一個列舉；`display_height` 刪除，`row_display_height` 更名 `row_height`。預算夾取只剩 `clamped` 一處，`app` 不再接觸 `left`／`cols`／`lines`。
- 公開參數由 7 個降為 5 個（`left`／`cols`／`lines` 換成一個 `Viewport`）。審查 card 06 寫「五個輸入離開介面」；以兩支公開函式的 7 參數計，實際是 7→5、淨減 2，本 ADR 以實測數字為準。
- `app::display_height_for_row` 由「挑表、組 `left`／`cols`／`lines`、呼叫」變成「挑表、取編輯輸入、一次查詢」；狀態列行為不變。
- `scrolled_top` 維持收 `Viewport` 按值，改由查詢取得列高；它仍回列原點，捲動語意不變（ADR-0022）。
- ADR-0011 的推導契約不變：`derive` 仍是視窗、欄寬預算、可見行預算、顯示列高與折行文字的唯一入口；本 ADR 只收斂外部量測介面。該 ADR 以「後續」段落指向本 ADR。
- ADR-0004、ADR-0005、ADR-0009 的顯示語意不變：折行上限、高度感知原點與編輯列列高沿用同一批規則，本 ADR 只移動公開介面。
- `CODING_STANDARDS.md` 新增「Viewport measurement（`src/ui/viewport.rs`）」一節：量測只經 `row_height`、夾取只在 `clamped`、`derive` 是折行文字唯一生產者、`RowHeight` 兩變體不可互換、`scrolled_top` 不得反向依賴 `app`。`GLOSSARY.md` 不新增條目：這是架構語彙，不是領域語彙（詞彙表已有「列高」與「顯示列高」；ADR-0030 對 `RowDisplay` 的先例）。
- 測試面：`viewport` 模組 30 個單元測試中，10 個斷言與 5 個滾動測試只改呼叫形狀，leaf name 不變；`measured_height` helper 刪除；新增 3 個單元測試（共 33 個）。既有 824 個 bin 測試（821 passed + 3 ignored）維持綠；新增三條後全套 827（824 passed + 3 ignored），12 個 CLI 測試不變。
- 驗收：行為凍結的重構不改變終端畫面，因此不需要新的 pty rendered-screen case；以 `./scripts/check.sh`（fmt、clippy `-D warnings`、全套測試）作為驗收。

## 修訂（#178，2026-11-16）

- **派生路徑的機制**：`derive` 自 #178 起改經私有的 `MeasurementSession`（每幀
  一份、共用列高記憶與區塊量測計畫），不再自行呼叫 `measure_row`；行為不變，
  Considered Options 拒絕「`derive` 改走 `row_height`」的理由（會丟掉
  `wrapped`、同一幀重複量測）仍然成立。
