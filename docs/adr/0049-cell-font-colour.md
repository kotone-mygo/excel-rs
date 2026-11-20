# 儲存格字色：檔案內容、xlsx 的明確字色、提示不抹掉它

Status: accepted（2026-11-20 定案；由 `/grill-with-docs` 的三輪問答收斂；
spec 見 #201；同日實作完成。）

## 背景

填色（#200、ADR-0048）落地後，`model::Cell` 有 `formula`／`value`／`fill` 三欄，整個
程式仍然只有一個樣式維度。ADR-0048 的非範圍明寫「字色」是下一個沿同一接縫長出來的
維度；使用者要標記「已完成」「待確認」時，除了整格背景，還需要只改文字顏色。

讀寫兩端都已經有現成的接縫：

- 讀入：pin 住的 calamine `57011cf`（0.38.0）的 `Style` 有 `font: Option<Font>`，
  `Font` 有 `color: Option<Color>`；`worksheet_style` 在 `read_styles` 已經解析
  `<fonts>` 與每個 xf 的 `fontId`，填色用的那一趟掃描就帶著字型顏色，不需要第三趟。
- 寫出：`rust_xlsxwriter` 0.99.1 的 `Format::set_font_color` 與填色、numFmt、wrap 可
  以放在同一個 `Format`。

不對稱也已經存在：填色只有 xlsx 讀得到，寫出一律是明確 RGB；字色沿同一條路走。

## Decisions

### 1. 字色是檔案內容，掛在 `Cell` 上；`CellStyle` 延後

`Cell` 加第四欄 `font_colour: Option<FontColour>`；`FontColour` 是 `0xRRGGBB` 的新
newtype，`from_rgb`／`rgb()`／`Display` 與 `Fill` 平行。`Cell` 是檔案內容的最小單位，
因此 `commit::file_content` 的投影、未存檔比對、undo 快照與剪貼簿全部自動成立。

**這次不收成 `CellStyle`。** ADR-0048 說「未來要加字色，沿同一接縫長出 `CellStyle`」，
那是方向不是承諾；現在只有兩個維度，`CellStyle` 是替第三個維度付的保費。實測
`Cell {` 字面 102 處、`fill:` 100 處、`.fill` 存取 71 處（11 個檔案）：扁平欄位只動
字面，分組要同時搬 71 處存取，換來的只是分組本身。`CellStyle` 延後到第三個樣式維度，
到時 71 處搬運才有回本。

代價與填色相同：`Cell::is_default` 納入字色、`Worksheet::set` 的「等於預設就刪鍵」要
跟著改、`stale_diff` 要補「只改字色」的判定。

### 2. 只做字色，詞彙叫「字色」

`FontColour`，不是通用 `CellStyle`，也不是「前景色」。專案裡的「前景」已經是渲染層的
**自動前景**：有填色時依亮度自動選黑或白，只在渲染時算，不是值、不是檔案內容。字色是
使用者選的、存進檔案的那一個。`GLOSSARY.md` 的〈字色（Font colour）〉`_Avoid_` 收
「文字顏色、前景色、字體顏色、樣式」；〈自動前景〉改成「沒有明設字色時才算」。

色名表與填色分開：`red`／`orange`／`yellow`／`green`／`blue`／`purple`／`gray` 名字
沿用，但數值是深到白底讀得清楚的另一組；另加 `black`／`white`。`#RRGGBB` 永遠可用，
`none` 是回到自動，不是色名。

### 3. 入口只有 `:fg`，套用選取矩形，`.` 可重播

`:fg <色名|#RRGGBB|none>`；Normal 套游標格，Visual 套選取矩形；交集合併區整區算、
只上錨點，覆蓋格略過。裸 `:fg` 只報告：有明設報 `{addr}：{#RRGGBB}`，未設定報
`{addr}：自動`。清除走稀疏格，成本與有字色的格數成正比。

不加 normal／visual 按鍵，也不做調色盤浮層：`f` 已是填滿，再開鍵要決定前綴與 count，
那是另一個 spec。成功後記 `Repeat::Font { spec }`，`.` 重播到目前的選取；no-op 也記
重播（ADR-0017：重播命令，不重播效果）。

### 4. 讀 xlsx 的明確字色，包含空白格；其餘來源讀不到

只收「與預設不同」的字色。`StyleRange` 的 bbox 內沒有 style 的格落到 palette[0]
（xf 0），而 xf 0 的字型通常是 `Some(theme 1 → 黑)`；照「有顏色就收」會讓整個 bbox
變成明設黑色，存回還改寫檔案。規則：取 `Xlsx::styles()` 的 xf 0 字型顏色當預設，
每格解析後（theme／indexed 已解析、tint 已套、alpha 丟掉，只比 RGB）與預設相同就
視為未設定；xf 0 沒有字型或沒有 `color` 時預設是「無」，任何 `Some` 都不同。

空白但字色非預設的格要用第二趟 bbox 迴圈建出只有字色的 `Cell`；與填色共用
1,000,000 格上限、同一趟掃描與降級路徑。讀取失敗（沒有 styles 的怪檔、XML 壞掉）不讓
開檔失敗：值照常、該表沒有字色、揭露「樣式讀取失敗 N 張表」。超過上限揭露「樣式範圍
過大，略過 N 張表」。

只有 xlsx 讀得到；xls／xlsb／ods／CSV 讀不到，來源揭露的「其他樣式不保留」涵蓋它。
主題色與索引色一律轉明確 RGB，失去 theme 連結（與填色相同），README 要寫。

**不渲染活頁簿的預設字色。** 預設色的格用終端預設前景，只有非預設的逐格畫。後果是
深色主題、白字預設的檔案，一般文字會用終端預設色；這是已知限制，不是這次要解的問題。

同一趟掃描同時回答填色與字色，能力名字要跟著改：`load::FillSupport` → `StyleSupport`、
`FillSummary` → `StyleSummary`、`Loaded.fill_support` → `style_support`、
`LoadSummary.fills` → `styles`、`Source::fill_support` → `style_support`；
`SourceDisclosure` 的四個變體改成 `KeepMergesAndStyles`、`KeepMergesDropStyles`、
`DropSourceMergesAndStyles`（`PartialSourceMerges` 不變）。留著 `FillSupport` 會讓
「同一個能力回答兩個維度」變成一句謊。

### 5. 寫出：自己的字色一定寫，來源的只來自 xlsx

`io::FormatKey` 加 `font_colour: Option<u32>`；`xlsx_format` 在既有的填色／日期／wrap
之外呼叫 `Format::set_font_color(Color::RGB(rgb))`。日期要同一個 `Format` 帶
`yyyy-mm-dd`、自動換行要在同一個 `Format` 上，因為新的 `Format::new()` 會丟掉 numFmt。
空值但有字色的格要 `write_blank`；合併區域的格式用錨點的填色與字色（`merge_range` 會
把格式套到區域內每一格）。

CSV 不寫字色；`Loss` 加 `font_colours`，`Loss::of` 在作用中工作表逐格計數（含空白），
`is_lossless` 要求填色與字色都是 0。只有字色的格仍由 `has_formula_or_value` 擋在 CSV
的列與欄之外，不產生幽靈逗號。自動暫存走同一個 writer，字色自動進暫存檔。

### 6. 字色是底層，提示不得抹掉它

沒有明設字色的格子視覺完全不變：有填色用自動前景，沒有填色用終端預設。有字色的格子
`fg` 固定是字色，蓋過自動前景；即使與填色對比不足也不自動改、不警告——使用者選的顏色
就是他看到的顏色。

**有樣式（填色或字色）的格子，提示不佔用底色／前景**：游標 `REVERSED + BOLD`、選取
`BOLD + UNDERLINED`、搜尋命中 `UNDERLINED + BOLD`。沒有樣式的格子維持現況（游標藍底、
選取黃底黑字、命中綠底白字）。這一條是填色 ADR §6 的延伸：提示不得抹掉檔案內容的
顏色；只有字色的格子若照舊用黃底黑字／綠底白字，字色一選取就被蓋掉。

Insert 的編輯格是例外：保留填色底與字色（非游標字元），游標塊仍是白底黑字；格層提示
不套上去。為此要把格子的 fg 傳進 `paint_text`（或等價的繼承），游標塊自己的 fg 優先。
範圍編輯預覽的 `DarkGray` 是暫時的編輯提示，維持現狀。

合併區域用錨點的填色與字色；覆蓋格沒有內容。24-bit 終端機才看得到原色，降級由繪製層
處理。

### 7. 揭露：`Loss` 加計數，CSV 句子改成組合式

`Loss` 從四個計數變五個（加 `font_colours`），不是變體 enum：判定層測試要能斷言計數，
不必黏文案（ADR-0042 §5）。CSV 揭露原本手寫 16 句，字色再加一維會變 32 句；改成
「先選開頭、再把失去的項目組成清單、套上『。再 :w 確認』」的組合式產生器，32 句逐字
釘住。

樣式子句是 `填色與字色`／`填色`／`字色`。只有單一維度時既有 16 句的形狀不變；兩者
都有時，三個最擠的形狀要壓：多表＋公式拿掉「的值」、多表＋合併改成同一個清單、全部
拿掉「公式」（開頭的「的值」已表達公式變值）。最大 70 欄，和今天最寬的句子相同，
不製造新的最壞情況；另加每句 ≤70 欄的寬度測試。

來源揭露四句都加字色，其中「部分合併」那句為預算拿掉「來源」；開檔降級改成
「樣式讀取失敗」「樣式範圍過大」。這裡的「樣式」指 xlsx 的 style 表，不是把功能叫
樣式；glossary 的 `_Avoid_` 禁止的是後者。明列版「填色與字色讀取失敗」是 78 欄，
100 欄終端會裁掉。

### 8. 搬運照填色，`stale_diff` 合成一個樣式判定

剪貼簿（`y`／`p`／`d`／`x`）帶字色；貼上區來源沒有的格寫預設值（清掉目標字色）；
`:fill` 數列繼承種子字色；合併只留錨點字色、覆蓋格丟棄；插列／插欄的新格無字色；
`s` 清內容保留字色；值編輯與範圍編輯保留 `old.font_colour`；undo／快照自動。

`commit::stale_diff` 的 `fills_changed` 改成 `styles_changed`，一次比填色與字色；
只改字色也要讓內容修訂版號前進。`merges_changed` 不變。

## Considered Options

- **當檢視狀態**（像凍結窗格）：不寫檔、重開消失。拒——標記的價值就是跟著檔案走。
- **現在收成 `CellStyle`**：兌現 ADR-0048 的遠景。拒——只有兩個維度，71 處 `.fill`
  搬運換不到行為；等第三個維度再收。
- **`Fill` 與 `FontColour` 共用同一個型別**：省一個 newtype。拒——型別上分不出填色與
  字色，`cell.fill = Some(FontColour)` 會編得過。
- **匯入「有顏色就收」**：不看預設 xf。拒——xf 0 的 theme 1 黑色會讓整個 bbox 變成
  明設黑色，存回改寫檔案外觀。
- **完全不讀來源字色**：diff 最小，但與填色不對稱，開檔看不到別人的字色。拒。
- **只匯入有值的格**：成本最低，但先格式化再輸入的用法與 xlsx 的空白字色格會掉。拒。
- **提示維持現狀**（選取黃底黑字、命中綠底白字）：最省，但未填色格的字色一選取就被
  蓋掉，等於功能不可見。拒。
- **手寫 32 句 CSV 揭露**：逐字可控，但分支與測試翻倍、寬度容易爆。拒——用組合式
  產生器加寬度上限。
- **字色只給有值的格**：避開看不見的狀態，但 Excel 的預先格式化與讀入的樣式格會掉。
  拒。
- **通用樣式層／粗體／斜體／數字格式**：YAGNI，接縫留著。拒。

## Consequences

- `Cell` 從三欄變四欄：102 處字面要補 `font_colour: None`；71 處 `.fill` 不動。
- `CellStyle` 延後到第三個樣式維度；到時 71 處搬運才值得。
- 使用範圍會被只有字色的格撐大；CSV 輸出必須略過它們。
- `FillSupport`／`FillSummary`／`SourceDisclosure` 改名會動到 load、document、save、
  app、測試與 module-map；這是把「能力同時回答兩個維度」說清楚的代價。
- 揭露多一個計數、32 句逐字與一個寬度測試；既有逐字測試要改。
- 每張表多一次字色欄位抽取，但仍是同一趟掃描；大檔不因字色多一趟。
- 不對稱要寫進 README：xls／xlsb／ods 的字色讀不到；主題色存回會變成明確 RGB；
  只有 24-bit 終端機看得到原色；不渲染活頁簿預設字色。
- 沒有字色的畫面與既有測試語義不變（本決策的最大不變量）；只有字色的格子是新的
  狀態，選取／命中的裝飾與未填色格不同。

## 非範圍

粗體／斜體／底線／字型／字級／框線／對齊／數字格式／條件格式、通用樣式層與
`CellStyle`、主題色／索引色連結、xls／xlsb／ods 的字色讀取、CSV 的字色寫出、活頁簿
預設字色的渲染、normal／visual 按鍵與 `:set` 調色盤、格式刷與只貼格式、`:fg` 的範圍
參數、透明度與漸層。完整清單見 #201 §Out of Scope。

## 驗收（設計 session，2026-11-20）

- 三輪 `/grill-with-docs` 問答收斂；`GLOSSARY.md` 已加〈字色〉並更新〈檔案內容〉、
  〈使用範圍〉、〈儲存格〉、〈存檔揭露〉、〈來源能力〉、〈自動前景〉。
- spec 見 #201（設計定案；同日實作完成）。
- 實作驗收（2026-11-20）：`./scripts/check.sh` 全綠、PTY
  `./scripts/pty_accept.py scripts/pty_cases/cell_font.py` 通過、README、
  `CODING_STANDARDS.md` 與 `docs/agents/module-map.md` 同步。
