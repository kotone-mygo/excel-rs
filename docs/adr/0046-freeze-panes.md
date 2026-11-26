# 凍結窗格：每表檢視狀態、游標分割與 2×2 畫面

Status: accepted（2026-11-19 定案；由 `/grill-with-docs` 的三輪問答收斂；
spec 與實作見 #198。）

## 背景

長表往下捲時表頭不見，寬表往右捲時識別欄不見。現有只有 `W`（自動換行）與
欄寬，沒有固定列／欄的手段。

可用的兩個先例互相拉扯。欄寬、列高存在 `Worksheet`、進 `Snapshot`（可 undo），
但被 `commit::file_content` 與 `stale_diff` 排除、不影響未存檔變更
（`file_content_ignores_view_state`）；書籤存在 `AppState`、不進 undo、不寫檔。
檔案面：Excel 把凍結寫在 sheet 的 `sheetViews/pane`，是檔案內容；本專案 pin 的
calamine（`57011cf`）沒有任何 pane／sheetView API，rust_xlsxwriter 0.99.1 則有
`set_freeze_panes`——寫得出去，讀不回來。

畫面面：現行假設單一連續矩形——一個 ratatui `Table`、一個 `hit_test`、溢位前綴
緊貼可見欄左緣（ADR-0008）。凍結會把可見列與可見欄各自切成兩段。

## Decisions

### 1. 語意與入口：Excel 式凍結窗格，游標為分割點

- 一個分割點；`:freeze` 把游標上方列與左方欄固定，游標成為可捲動區左上角；
  `:freeze off` 清除。兩軸可獨立（游標在 B1 只凍結欄，在 A3 只凍結列）。
- 游標在 A1 時拒絕並提示——那等於沒凍結。
- 只做命令列，不新增按鍵、不加 config；`:freeze <列數> <欄數>` 與 `<位址>`
  形式不做，之後是純加法。`:help` 狀態列與 `?` 按鍵綁定一覽都列出
  `:freeze`／`:freeze off`。
- Normal／Visual 都可執行，以作用格為準；不動選取。

### 2. 儲存與生命週期：`Worksheet` 的檢視狀態，可 undo，不進檔案

- 存 `Worksheet`（與 `col_widths`／`row_heights` 同層），每張工作表各自記住；
  切表各自生效。
- 因此進 `Snapshot`：`:freeze` 是一次提交，`u`／`Ctrl-R` 會還原。
- `commit::file_content` 與 `stale_diff` 明確排除，不影響未存檔變更、`:q` 不擋。
- `install_document` 換整份 `Workbook` 即清除；結構操作保留凍結，分割線是
  「固定列數／欄數」，不隨內容移動，套用時夾取。
- 不存 `AppState`：那邊不進 undo（與欄寬列高不一致），且 per-sheet 生命週期
  （切表、換文件、undo）要手寫。

### 3. 不寫也不讀 xlsx 的 pane

- Excel 的凍結看不到，本程式的凍結不落檔；README 已知限制寫明。
- 寫進檔案是單向的：calamine 讀不到，要自己解 `sheetViews`；而且凍結一旦是
  檔案內容，就要進未存檔比對與存檔揭露，並與 #164「隱藏列／欄」的同一爭議
  綁在一起。留給未來另起決策。

### 4. 畫面：2×2、兩條分割線、分段預算

- 凍結列不隨垂直捲動、但跟著水平捲動；凍結欄不隨水平捲動、但跟著垂直捲動；
  交角兩軸都不動（Excel 行為）。
- 兩條分割線各占一列／一欄（`─`、`│`、`┼`），計入可見區預算。
- 可見列＝`0..frozen_rows` ∪ `top..`，可見欄＝`0..frozen_cols` ∪ `left..`；
  仍是單一 `Table` 的欄列串接，2×2 是它的自然結果，不需要四套渲染器。
- 跟隨分軸：游標在可捲動列才推 `top`、在可捲動欄才推 `left`；origin 是
  可捲動區原點，下界是凍結數。`Ctrl-U`／`Ctrl-D` 步長用可捲動列數。
- 空間不足時凍結優先：可捲動區保證至少 1 列／1 欄，凍結段從尾端裁切；游標若
  落在被裁處，狀態列仍顯示位址（與「捲動時游標可離開畫面」一致）。

### 5. 溢位與命中：只在段內

- 文字不跨垂直分割線：凍結欄右緣截斷；可捲動段的前綴只往左掃到凍結欄之後，
  不借用凍結格。ADR-0008 的位置忠實規則只在同一段內成立。
- `hit_test` 的欄段與列段各自映射；分割線格不接受命中，拖曳時夾到最近格。
- 滑鼠滾輪在任何位置都只捲可捲動區；點凍結區選取該格。
- 游標可進凍結區並照常編輯——凍結只鎖捲動，不是鎖定。

### 6. 合併：跨線拒絕

- `:freeze` 前檢查是否有合併跨線（`rect.top < rows <= rect.bottom` 或
  `rect.left < cols <= rect.right`），有則拒絕並指出區域。
- 已凍結時 `:merge` 若新區域會跨線也拒絕。理由與「結構操作不可切開合併」
  相同：內容只存在錨點，切開後另一段是無意義的空白。

## Considered Options

- **把 pane 寫進 xlsx**：與 Excel 互通，但讀不回來（calamine 無 API），
  造成「Excel 看得到、excel-rs 重開讀不到」的單向不對稱；且要納入檔案內容、
  未存檔比對與存檔揭露。否決。
- **存 `AppState`**：不進 undo，省一點 `Snapshot`，但 per-sheet 狀態與重置
  全要手寫，且與欄寬列高的先例不一致。否決。
- **分割窗格（兩區獨立捲動）**：是另一個功能，需要兩份 origin、兩套跟隨與
  兩個游標；不是凍結的延伸。非範圍。

## Consequences

- `commit` 的排除清單與 `file_content_ignores_view_state` 要加凍結案例；
  `Snapshot` 隨 `Workbook` 稍微變大。
- `ui::viewport::derive` 的輸出要能表達兩段；`draw`、`hit_test`、滑鼠與既有
  幾何測試都會跟著改。無凍結時行為必須不變。
- `ui::row` 的前綴／溢位改成逐段計算；ADR-0008 不需改，但只在段內成立。
- 使用者可見的不對稱：Excel 設的凍結看不到，這裡設的存不回。

## 非範圍

分割窗格、多分割點、拖曳分割線、`:freeze <列數> <欄數>`、凍結帶樣式自訂、
狀態列凍結標記、隱藏列／欄。

## 驗收（2026-11-19 實作完成）

- `./scripts/check.sh` 全綠（1356 + 15 tests；`cargo clippy --all-targets -D warnings`）；
  無凍結時既有幾何與畫面測試不改語義。
- PTY rendered-screen case `scripts/pty_cases/freeze_panes.py`（27 checks：
  分割線字元、捲動後凍結列欄不動、溢位在垂直分割線截斷、`W` 換行列高、
  `:freeze off`、`?` 一覽列出兩個凍結命令），收尾以
  `./scripts/pty_accept.py scripts/pty_cases/freeze_panes.py` 跑。
- 行為測試 `src/tests/freeze.rs`（30）；幾何分段與命中在 `src/ui/viewport.rs`，
  分段溢位在 `src/ui/row.rs`，模型與提交接縫在 `src/model.rs`、`src/commit.rs`。
- 行為清單見 #198 的 Testing Decisions 與 `.scratch/198-freeze/CHECKLIST.md`。
- 2026-11-26：分割線續行修訂後，PTY case 為 30 checks、`src/tests/freeze.rs` 為
  33 個測試；同日凍結段高度預算修訂後為 32 checks、40 個測試（見兩節修訂）。

## 修訂（分割線續行，2026-11-26）

- §4 的「各占一列／一欄」是預算，不是一個字形：`Table` 的一格只把 `Text` 由上
  往下貼齊，單列的 `│` 在 `W` 折行、格內硬換行或編輯緩衝撐高的列（顯示列高
  > 1）上只填第一條畫面列，續行留白——凍結後在 Insert 按 `Ctrl-J` 就看得見。
- 垂直分割線欄的 `Cell` 內容因此要與該列的顯示列高同長，建在 `ui::draw` 組
  `Row` 的同一處；仍是一張 `Table`。
- 不採 `Table` 之後的覆蓋繪製：那要多一份欄 x／列 y 幾何。
- 非範圍：表頭列與水平分割線列高度為 1，維持單一字形；列號欄仍只畫第一條
  畫面列；水平分割線在欄距處的缺口維持現狀（`column_spacing` 的通用外觀，
  不是分割線的延伸）。

## 修訂（凍結段高度預算，2026-11-26）

狀態：2026-11-26 實作完成。沒有開 issue。

- 回報：B3 凍結、A1 約 40 字、按 `W` 後第 2 列的列號消失；Excel 同樣操作
  不會。視窗可見 44 列，換算凍結段上限 42 行；A1 的顯示列高只有 4–7 行，遠
  低於上限，第 2 列沒有理由消失。
- 診斷：`frozen_rows_budget`（現 `frozen_lines_budget`）把凍結段的顯示行預算
  當成凍結列數（B3 → 2 行），`derive` 從第 1 列起扣；A1 只要折成 2 條續行就
  吃光預算，第 2 列（含列號）整列被跳過。關 `W` 後列高回到 1，第 2 列才回來。
- 這不是 §4 的「空間不足」：§4 只允許在終端太小、可捲動區要留 1 列時裁凍結
  段尾端，不是內容一變高就裁。
- 決定：
  1. 凍結段依每列的**顯示列高**逐列累加；`W` 折行、`Ctrl-J` 格內換行、手動
     列高、合併跨列與編輯緩衝共用同一條規則。
  2. 凍結段上限＝可見行 − 水平分割線 1 行 − 可捲動區保留 1 行；只有累加超過
     上限才從尾端裁切。
  3. 尾端裁切可只畫最後一列的前幾條續行，列號留在第一條；被裁到 0 行的列整
     列不出現，不留幽靈列號。
  4. 凍結段變高時可捲動區相應變矮、分割線下移；`Viewport::lines` 仍是可捲動
     區的行數，`Viewport::frozen_line_budget` 另存凍結段上限。`derive` 用它
     逐列累加，`row_height` 也用它封頂；單列查詢不回推前序列已佔用的額度，
     所以尾端被裁的列，狀態列的顯示值可能大於實際畫出的行數。
  5. 非範圍：嚴格 Excel 的「可捲動區 0 行」模式、幽靈列號、可設定的預算。
- 影響：舊案例 `wrapped_frozen_rows_are_capped_by_the_frozen_pane_height` 已改
  寫成 `wrapped_frozen_row_keeps_the_next_frozen_row_visible`（B3、A1 40 字、
  `W` → 第 2 列列號仍在）；手動列高、格內換行與編輯緩衝各有一個入口測試，
  合併跨列另在 `ui/viewport.rs` 的 `a_merged_frozen_span_uses_the_full_frozen_budget`
  覆蓋。真正的尾端裁切由小視窗案例 `freeze_clips_the_frozen_segment_before_the_scrollable_pane`、
  `a_partially_clipped_frozen_row_keeps_its_number` 與 `ui/viewport.rs` 的 150 字
  案例覆蓋。PTY case 的 `W` 段改檢查 row 2 的三條續行、row 3 與其後的分割線
  （32 checks）。
- 驗收（2026-11-26）：`cargo test freeze` 40、`cargo test viewport` 62；全套
  1551 + 15；`./scripts/check.sh` 全綠；
  `./scripts/pty_accept.py scripts/pty_cases/freeze_panes.py` 32 checks。
