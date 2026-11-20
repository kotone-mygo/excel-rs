# 儲存格填色：檔案內容、只讀 xlsx 的純色、提示不抹掉填色

Status: accepted（2026-11-20 定案；由 `/grill-with-docs` 的六輪問答收斂；
spec 見 #200。）

## 背景

`model::Cell` 只有公式與值（`src/model.rs:182`），整個程式沒有任何樣式維度；
`README.md` §已知限制明說 xlsx 重建「樣式、圖表等不保留」。使用者要標記「已
處理」「待確認」時只能改文字。

三個先例互相拉扯：

- 欄寬、列高、凍結窗格存在 `Worksheet`、進 `Snapshot`，但被 `file_content`
  排除、不影響未存檔變更——**檢視狀態**。
- 合併區域是檔案內容、不進 `stale_diff`，因此另有一個 `merges_changed`
  判定（`src/commit.rs:104`）。
- 揭露機制（ADR-0041／0042）用「讀取器宣告能力、文件記事實、畫面層組句」，
  來源能力不從副檔名推導。

讀寫兩端不對稱：寫出是 `rust_xlsxwriter` 0.99.1，填色寫得出去；讀入是 pin 住的
calamine `57011cf`，`Xlsx::worksheet_style` 讀得到填色但**只有 xlsx**，而且是
每張表的第二趟完整掃描（`xlsx/mod.rs:2777`）。

## Decisions

### 1. 填色是檔案內容，掛在 `Cell` 上

`Cell` 加 `fill: Option<Fill>`（`Fill` 包 RGB，std-only）。`Cell` 是檔案內容
的最小單位，因此 `commit::file_content` 的投影、未存檔比對、undo 快照與剪貼簿
全部自動成立。代價：數十處 `Cell { … }` 字面要補欄位、`Worksheet::set` 的
「等於預設就刪鍵」要改成三欄皆預設、`stale_diff` 要補 `fills_changed`。

旁掛 map（`Worksheet::fills`）不必動字面，但 cut、paste、填滿與四個結構操作
要在六處各自搬一次，漏一處沒有任何既有測試會抓到。

### 2. 只做整格顏色，詞彙叫「填色」

`Fill`，不是通用 `CellStyle`。未來要加字色，沿同一接縫長出 `CellStyle` 即可；
現在先給一個精確、單一的名詞。型別 `model::Fill`（欄位 `Cell::fill`）與
`src/fill.rs`／`:fill`（填滿：以種子推數列）是不同概念；文件用語固定為「填色」
與「填滿」，不混用，`GLOSSARY.md` 的兩條 `_Avoid_` 互相點名。

### 3. 入口只有 `:bg`，套用選取矩形，`.` 可重播

`:bg <色名|#RRGGBB|none>`；Normal 套用游標格，Visual 套用選取矩形；覆蓋格
跳過、游標在覆蓋格時套到錨點。不新增按鍵（好按的鍵已被佔用，加鍵要另外決定
前綴與 count），但 `:bg` 成功後記 `Repeat::Fill { spec }`，`.` 重播到目前的
選取——逐列標記是這個功能的主要用法，沒有重播會逼出一個 normal-mode 鍵。

### 4. 讀 xlsx 的純色填滿，包含空白格；其餘來源讀不到

只收 `FillPattern::Solid`（取 `get_color()`，且不得直接讀 `background_color`：
純色的 `bgColor indexed="64"` 會解析成黑色）。圖樣／漸層／`gray125` 一律當
無填色：圖樣近似等於替使用者發明一個顏色，而存回 xlsx 時又會寫成 solid——檔案
外觀被我們改掉。

空白但有填色的格在值流裡不存在，只能用 `StyleRange::cells()` 掃 bbox；因此每張
表設 100 萬格的掃描上限，超過就停止並揭露「填色範圍過大，略過 N 張表」。讀取
失敗（沒有 styles 的怪檔、XML 壞掉）不讓開檔失敗：值照常、該表無填色、揭露
「填色讀取失敗 N 張表」，與合併的降級同構。

### 5. 寫出：自己的填色一定寫，來源的填色只來自 xlsx

每個相異填色一個 `rust_xlsxwriter::Format`；日期要同一個 Format 帶 `yyyy-mm-dd`、
自動換行要在同一個 Format 上，因為新的 `Format::new()` 會丟掉 numFmt。空值但
有填色的格要 `write_blank`；合併區域的填色放在 `merge_range` 的 Format（只設
background，讓它正規化成 solid＋fgColor）。

CSV 不寫填色，`Loss` 加 `fills` 計數，揭露併進同一句。自動暫存走同一 writer，
填色自動進暫存檔。

### 6. 填色是底層，提示不得抹掉它，前景由亮度決定

沒有填色的格子視覺完全不變。有填色的格子：`bg` 固定是填色，`fg` 依相對亮度
（> 0.5 用黑，否則白）自動選；游標改 `REVERSED + BOLD`、選取改
`BOLD + UNDERLINED`、搜尋命中改 `UNDERLINED + BOLD`。否則 `:bg` 一執行完就被
選取高亮蓋掉，使用者等於看不到回饋。Insert 的編輯格是例外：文字游標由編輯器
畫成白底方塊，編輯格只留填色底、不套格層提示——`REVERSED` 會把白底方塊與反轉
後的底色一起變成黑底，游標就看不見了。

### 7. 填色只由 `:bg` 設定與解除

`y`／`p` 帶填色（剪貼簿存 `Cell`）；貼上區內「來源沒有的格」寫入預設值，因此
目標填色被覆蓋（與現在清值一致）；`:fill` 產生的格子繼承種子填色；`d`／剪下
連填色一起消失；`s` 清空內容後填色還在；插列／插欄的新格無填色；合併後整區用
錨點填色，被覆蓋格的填色丟棄。

## Considered Options

- **當檢視狀態**（像凍結）：不寫檔、重開消失。拒——標記的價值就是跟著檔案走。
- **旁掛 `Worksheet::fills`**：不動 88 個字面。拒——六處搬運會失同步。
- **只匯入有值的格**：成本最低，但塗在空白列上的填色會整個消失。拒。
- **圖樣填色近似成整片前景色**：拒——會發明顏色，存回又改寫檔案外觀。
- **不讀來源填色**：改由揭露說明「來源樣式不保留」。問題是需求就是「可調整」，
  而讀取今天零依賴成本（calamine 已 pin、無 feature flag）。未採用。
- **維持現行覆蓋順序**（游標藍底 > 選取黃底 > 搜尋 > 填色）：最省、不動既有
  視覺測試。拒——設定後的回饋被選取蓋掉，等於功能不可見。
- **通用 `CellStyle`**：拒——YAGNI，接縫留著即可。

## Consequences

- `Cell` 從兩欄變三欄：數十處字面、`Snapshot` 與 undo 稍微變大。
- `文件` 的未存檔比對要補「只改填色」的案例；`stale_diff` 之外新增
  `fills_changed`（比照 `merges_changed`）。
- 使用範圍會被只有填色的格撐大；CSV 輸出必須略過它們，不能產生幽靈逗號。
- 來源揭露從三句變四句、CSV 揭露多一種事實；既有逐字測試要改。
- 每張表多一趟 sheet XML 掃描；大檔開檔變慢，README 要寫。
- 不對稱要寫進 README：xls／xlsb／ods 的填色讀不到；匯入的主題色存回會變成
  明確 RGB（失去 theme 連結）；只有 24-bit 終端機看得到原色。
- 沒有填色的畫面與既有測試語義不變（本決策的最大不變量）。

## 非範圍

字色／粗體／框線／數字格式／條件格式、圖樣與漸層、xls／xlsb／ods 的填色讀取、
normal-mode 按鍵與 `:set` 調色盤、格式刷與只貼格式、`:bg` 的範圍參數、通用樣式
層。完整清單見 #200 §Out of Scope。

## 驗收（2026-11-20）

- `./scripts/check.sh` 全綠（fmt ＋ clippy `-D warnings` ＋ 1,427 個測試；
  沒有填色的既有視覺與幾何測試不改語義，只有逐字揭露文案與一覽計數更新）。
- 行為測試在 `src/tests/cell_fill.rs`（與 `:fill` 同名會撞），覆蓋指令、提交、
  值編輯、範圍編輯、結構、合併、CSV 揭露、存讀往返、匯入、掃描上限與渲染；
  匯入與寫出的 format 組合另有 `src/xlsx.rs`、`src/io.rs` 的測試。
- PTY rendered-screen case `scripts/pty_cases/cell_fill.py`：填色以 SGR 背景
  畫出、游標只加 `REVERSED` 不蓋填色、狀態列訊息與清除。
  `./scripts/pty_accept.py scripts/pty_cases/cell_fill.py` 13/13 通過。
- README §已知限制與 `GLOSSARY.md`、`docs/agents/module-map.md` 同步更新。
