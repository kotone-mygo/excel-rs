# 儲存格水平對齊：檔案內容、方向性溢出、對齊格以格寬編輯

Status: accepted（2026-11-26 定案，同日實作完成；2026-11-27 依 Excel 對照修訂
§10 的靠右編輯窗格。由 `/grill-with-docs` 的三輪問答收斂。ADR-0049 §1 把 `CellStyle` 的收攏條件定在「第三個樣式維度」，
本 ADR 兌現它；ADR-0003 的單向溢出、ADR-0008 的位置忠實、ADR-0038 §6 的合併
邊界、ADR-0046 §5 的凍結邊界、ADR-0058 §2／§11 的編輯窗格與目標欄、ADR-0059 的
借欄續格字色，都在這裡延伸。）

## 背景

`model::Cell` 有四欄（`formula`／`value`／`fill`／`font_colour`，`src/model.rs:237`），
程式有兩個樣式維度，而**文字的左右位置完全沒有資料**：`ui::cell_text`
（`src/ui.rs:324`）只回字串，grid 是 ratatui `Table`，每欄一個 `CellWidget`
（`src/ui.rs:745`），沒有任何水平空白。因此連數字都靠左，沒有 Excel 的 general
（文字靠左、數字靠右）。`README.md` 的已知限制完全沒提對齊，這會是第一個。

（ADR-0063（2026-12-04））`ui::cell_text` 已搬到 `text::cell_text`；上文的
`src/ui.rs` 行號是當時的引用。

三個先例互相拉扯：

- **填色（ADR-0048）與字色（ADR-0049）是檔案內容**，掛在 `Cell` 上，所以
  `commit::file_content` 的投影、未存檔比對、undo 快照、剪貼簿、`:fill` 種子與
  合併搬運全部自動成立；只有 `commit::styles_changed`（`src/commit.rs:111`）與
  `stale_diff` 是顯式的例外。
- **ADR-0049 §1 把 `CellStyle` 延後到第三個樣式維度**，並量了當時的成本（102 處
  `Cell {` 字面、100 處 `fill:`、71 處 `.fill` 存取；今日是 98 處字面、約 60 處
  存取）。ADR-0049 與 ADR-0059 的〈非範圍〉都明列「對齊」。對齊就是那個第三個
  維度。
- **溢出（ADR-0003）是單向的**：一列由左往右掃（`spill_row_display`，
  `src/ui/row.rs:327`），`Spill`（`src/ui/row.rs:391`）只帶著「還沒畫出去的尾巴」
  往前走，每格只能承接左方來源的尾段；來源在視窗左側外時由 `prefix`
  （`src/ui/row.rs:228`）維持位置忠實（ADR-0008）。合併區域是結構邊界
  （`src/ui/row.rs:323`，ADR-0038 §6），凍結分割線是硬邊界（ADR-0046 §5）。
- **編輯窗格（ADR-0058）是一塊螢幕矩形**：左緣固定是編輯欄左緣，`W` 關閉時右緣
  是可見右緣；它只知道窗格寬（顯示欄數）與窗格高，不知道格的對齊，排版完全
  左起。

讀寫兩端今天都已具備，只差接線：

- **讀**：pin 住的 calamine `57011cf` 的 `Style.alignment: Option<Alignment>`，
  `horizontal` 是 `HorizontalAlignment { General, Left, Center, CenterContinuous,
  Right, Justify, Distributed, Fill }`。填色／字色的第二趟掃描
  （`xlsx::apply_styles`，`src/xlsx.rs:166`）本來就帶著它；`StyleRange` 只收
  style id > 0 的格，所以「只有對齊」的格也在掃描範圍內，不必第三趟。
- **寫**：`rust_xlsxwriter` 0.99.1 的 `Format::set_align(FormatAlign::{Left,
  Center, Right})` 會寫出 `<alignment horizontal="…">` 並在 xf 上標
  `applyAlignment`，與填色、字色、numFmt、wrap 共用同一個 `Format`
  （`io::xlsx_format`，`src/io.rs:596`）。

## Decisions

### 1. 水平對齊是檔案內容，掛在 `Cell` 上；`CellStyle` 這次收

`Cell` 加一維 `alignment: Option<Align>`，`Align` 是 `Left`／`Center`／`Right`
的三值 enum（`Copy + Eq + Hash`；格上以 `Option` 表達「未設定」）。`Cell` 仍是
檔案內容的最小單位，因此未存檔比對、undo、剪貼簿、`:fill` 種子與合併搬運自動
成立。

**三個樣式維度這次收成 `CellStyle { fill, font_colour, alignment }`，`Cell` 只留
一欄 `style`。** ADR-0049 §1 的延後理由（「只有兩個維度，`CellStyle` 是替第三個
維度付的保費」）到此失效；再延後一次等於改寫自己剛立下的條件。收的順序是
**先一個純重構 commit**（無行為改變，靠既有 1,400+ 測試釘住），再加 `alignment`
那一維——兩個 commit 不混，因為前者可被既有測試完整驗證，後者才是新行為。

收斂的接縫：`Cell::is_default`（`src/model.rs:266`）、`Worksheet::set` 的「等於
預設就刪鍵」（`src/model.rs:1220`）、`commit::styles_changed`（`src/commit.rs:111`）、
`io::has_style`（`src/io.rs:628`）、`io::FormatKey`（`src/io.rs:578`）、
`ui::region_style`（`src/ui.rs:100`）回傳的 tuple、`xlsx::apply_styles` 的兩圈
守衛。順帶的好處：`io::xlsx_format` 今天已經收五個位置參數（`fill`、
`font_colour`、`date`、`wrap`），改成收 `&CellStyle` 之後呼叫點反而變短，
八個寫出呼叫點不必再加第六個裸參數。

代價與填色、字色相同：`Cell` 字面與存取點要搬一次；使用範圍
（`Worksheet::used_range`，`src/model.rs:868`）會被只有對齊的格撐大，CSV 輸出
必須略過它們。

### 2. 只有水平三值；未設定與明設靠左是兩個狀態

`Left`／`Center`／`Right` 之外什麼都不做，而**「未設定」與「明設靠左」在檔案
內容裡是不同狀態**：畫面上兩者都靠左，但 Excel 的預設是 general（文字靠左、
**數字靠右**），明設 `left` 會讓數字也靠左。若把 `left` 併進未設定，讀入別人
「整欄明設靠左」的檔案再存回，那些數字在 Excel 會變回靠右——等於我們改寫了
檔案外觀，與 ADR-0048 §4 拒絕把圖樣填色近似成整色的理由同一個。

因此 `:align left` 記 `Some(Left)` 並寫出明確的 `horizontal="left"`；清成 `None` 的只有
`:align none`。與字色不同，**讀入不需要 xf 0 的預設值比對**：缺
`<alignment>` 或 `horizontal="general"` 一律落 `None`，其餘三個值直接收下（字色
要比 xf 0 是因為 xf 0 的 theme 黑色會讓整個 bbox 變成明設黑）。

不支援的 Excel 水平值（`justify`／`distributed`／`fill`／`centerContinuous`）
一律當未設定，存回就不見了；由既有的來源揭露「其他樣式不保留」涵蓋，不新增
句子。需求說的「靠左是預設」在畫面層面成立：未設定與明設靠左都靠左，而且
**數字不套用 Excel 的 general 靠右**。

### 3. 入口只有 `:align`，套用選取足跡，`.` 可重播

`:align <left|center|right|none>`；Normal 套游標格，Visual 套選取足跡
（`AppState::selection_footprint`，`src/app.rs:1746`；`:` 從 Visual 進入時用
`cmdline_bounds` 快照的矩形）。合併區域只上錨點、覆蓋格略過；整塊都是覆蓋格時
是錯誤「對齊目標都是合併覆蓋格」，與 `:bg`／`:fg` 同構。清除走稀疏格（只掃真的
有對齊值的格），成本與有對齊的格數成正比。

裸 `:align` 只報告游標格（合併時報錨點）：`B2：置中`／`B2：未設定`——與 `:bg`／
`:fg` 同一個 `Address::to_a1` 形狀，不帶工作表前綴。
設定成功：「已置中 B2」「已靠右 B2」「已靠左 B2」（範圍用 `A1:C2`）；清除成功：
「已清除對齊 B2」；未知值：「未知對齊：<spec>」。狀態訊息一次一則，取捨仍由
提交接縫決定（ADR-0054）。

成功後記 `Repeat::Align { spec }`，`.` 重播到目前的選取；no-op（目標已是同值）
也記，ADR-0056「重播命令，不重播效果」不變。不新增 normal／visual 按鍵——與
填色、字色一致：好按的鍵已被佔用，開鍵要另外決定前綴與 count。

命令接縫：`StyleKind`（`src/app.rs:519`）整套是顏色形狀的
（`parse → Result<Option<u32>>`、`apply(&mut Cell, Option<u32>)`），對齊的值不是
`u32`，塞進去只能編碼成數字。**把 `exec_style`（`src/app.rs:2310`）的骨架抽成
一條共用接縫**——足跡、目標展開、全覆蓋格錯誤、空目標 no-op、提交、重播——三個
維度只各給「解析規格、寫進格、有無值、描述、文案」。不平行寫一份 `exec_align`：
目標展開與空目標的語意會有三份會漂移的定義。

### 4. 讀 xlsx 的明確對齊，包含空白格；其餘來源讀不到

`xlsx::apply_styles` 的兩圈各加一個 `align_at`：值格圈（`range.get`）與空白格
bbox 圈（`range.cells`）都要，否則「先格式化再輸入」的用法與 Excel 的空白對齊格
會掉。空白但有對齊的格要建出只有對齊的 `Cell`。與填色、字色共用同一趟掃描、
同一個 `FILL_SCAN_LIMIT`（每張表 100 萬格，`src/xlsx.rs:35`）與同一條降級路徑
（讀取失敗／範圍過大），不新增計數，也不新增揭露句子。

`Alignment` 還有 `vertical`／`wrap_text`／`indent`／`text_rotation`／
`shrink_to_fit`；**只讀 `horizontal`**。特別是 `wrap_text` 不讀：自動換行是本
專案的檢視狀態，不是檔案內容，兩者在 OOXML 裡相鄰但語意不同。

只有 xlsx 讀得到；`xls`／`xlsb`／`ods`／CSV 讀不到。`load::StyleSupport`
（`src/load.rs:414`）不必改名或新增變體——它本來就回答「樣式」，對齊是第三個
維度；來源揭露的四句只在措辭上加「對齊」（§9）。

### 5. 寫出：自己的對齊一定寫，來源的只來自 xlsx

`io::FormatKey`（`src/io.rs:578`）加 `align: Option<Align>`（`Copy + Eq + Hash`
已經成立），`xlsx_format` 在既有的填色、字色、日期、wrap 之外呼叫
`Format::set_align`；同一個 `Format` 帶得動，`Format::new()` 會丟掉 numFmt 的
限制不變。`io::has_style`（`src/io.rs:628`）**必須**加對齊，否則只有對齊的格
會被靜默丟掉；空值但有對齊的格要走 `write_blank`；合併區域的格式用錨點的值
（`merge_range` 會把格式套到整個區域），與填色、字色相同。

CSV 不寫對齊（§9）。自動暫存走同一個 writer，對齊自動進暫存檔。

### 6. 排版：可用寬是格（合併時整個區域）寬，逐行對齊，餘數放右

對齊的可用寬 W 是這一格的欄寬（合併時是區域各欄欄寬和，即
`merge_usable_width`，`src/ui/viewport.rs:1180`），以顯示欄計（全形字算 2）。
`None`／`Left` 的文字從左緣起排；`Center` 的左側空白是 `(W − 文字寬) / 2`
（向下取整），`Right` 是 `W − 文字寬`。寬度差是奇數時，多出來那一欄在**右邊**
（文字最多比正中央左偏半欄）。文字比 W 寬時空白夾到 0，交給 §7 的溢出。

自動換行開啟時**每一條折行各自在自己那一行內對齊**，折行寬仍是格寬（合併時
區域寬），與今日 `viewport::wrap_cell_text` 的寬度相同；多列合併的跨列顯示只
影響垂直分配，不動。自動適寬（`g=`、`ui::autofit_width`）仍只看文字寬度，不因
對齊改變——欄寬需求是「字要多寬」，不是「字擺在哪」。

（ADR-0063（2026-12-04））`ui::autofit_width` 已搬到 `text::autofit_width`。

**機制：對齊以「切片前的左側空白」表達，不用 ratatui 的 `Text::alignment`。**
`ratatui::widgets::Cell` 沒有 alignment（只有 content／style／column_span）；
content 裡的 `Line`／`Text` 帶 alignment 只在「一個 widget ＝一個 Rect」時正確，
而這條程式的合併區域與溢出 run 是**逐欄切片**（`ui::row` 的 `spill_row_display`、
`viewport` 的 `column_slices`），每欄各一個 Rect——用 `Text::alignment` 會變成
「同一串字每一欄各自置中」。空白因此在切片之前就進到字串裡，
`text::display_width` 與 `text::split_at_display_width` 仍是唯一的寬度真相。

這條規則同時是「把整格補成滿寬」的解毒劑：溢出的判斷是逐欄字串的 `is_empty()`
（`src/ui/row.rs:340`），空白只加在**來源的 run** 上，不是每格補滿；補滿會讓
整列的溢出全部消失，還會把 `reach` 與切片邊界一起弄壞。

### 7. 溢出：run 依對齊方向延伸，撞到就裁不推

一列文字的排版改成**先算 run、再逐欄切片**。每條 run 有來源格、對齊、可用寬 W
與文字。`Left`／`None` 的 run 往右延伸（今日規則完全不變）；`Right` 的 run 以格
的右緣為錨往左延伸；`Center` 的 run 以格中央為錨兩側各自延伸。延伸只借用
〈空顯示〉的鄰格，**障礙判定鏡射今日**：

- 目標的顯示文字非空即阻擋；
- 合併區域是結構邊界：一般格的 run 不得進入合併區域，錨點的 run 不得離開自己的
  區域（區域邊界是裁切邊，`src/ui/row.rs:323`）；
- 空的游標格與選取格仍阻擋（`active`，`src/ui/row.rs:340`）；唯一例外是合併
  錨點可流進自己的覆蓋格——整個區域是一個繪製單位，提示不能把錨點文字提前
  裁在區域左欄；
- 凍結分割線兩軸都是硬邊界（ADR-0046 §5），第 0 欄是左牆。

**被擋住時是裁、不是推**：錨在對齊位置的那一側被裁掉，可見的是字尾（靠右）或
中段（置中兩側都被擋），不加省略號，與今日的硬截斷一致。兩條 run 搶同一格空欄
時，**來源絕對欄號小的贏**；仲裁因此與視窗原點無關，捲動不會改變誰拿到那一欄。
run 在**絕對欄號**上規劃（掃描界線用使用範圍、游標與選取，不是視窗），視窗只在
最後裁一刀。

**位置忠實對兩個方向都成立（ADR-0008 的鏡射）**：來源在視窗左側外時，可見的是
字中段（今日 `prefix` 的規則，`spill_off_left_shows_middle_slice_not_head`）；
靠右或置中的 run 讓來源捲到視窗**右**側外時，可見的是字首段——右側要有一次
有界的反向掃描，上界用 `used_range()` 的右界（今天算出來卻在 `src/ui/row.rs:85`
丟掉）。同一套規劃也吸收 `prefix` 的角色：`prefix` 只是「來源在視窗左側外」的
特例，不必再維護第二套前綴。

`hit_test`（`src/ui/viewport.rs:363`）不變：指標在哪一欄就選那一欄，不追來源格。
列高不變：溢出列仍是單列（`height == 1`、`wrapped == None`）。剪貼簿與命中
不受影響。

### 8. 對齊不觸發「有樣式」的提示例外

ADR-0048／0049 §6 讓有填色或字色的格改用 `REVERSED + BOLD`／`BOLD +
UNDERLINED`／`UNDERLINED + BOLD` 當游標、選取與命中提示，因為底色／前景會被
提示抹掉。對齊不佔用顏色，沒有東西會被抹掉：這三種提示的既有規則與測試完全
不動，`ui::draw` 的 `styled = fill.is_some() || font.is_some()`（`src/ui.rs:658`）
不加對齊。

### 9. 揭露：`Loss` 加計數，來源與 CSV 的句子加「對齊」

`save::Loss`（`src/save.rs:80`）加第六個計數 `alignments`；`Loss::of` 在作用中
工作表逐格計數（含空白格），`Loss::is_lossless`（`src/save.rs:127`）要求它為 0。
CSV 揭露的組合式句子（`status::csv_loss`，`src/status.rs:75`）多一項「對齊」，
沿用既有的子句組合器與 ≤70 欄的寬度測試。

四句來源揭露（`src/status.rs:35-54`）今天逐字寫「填色與字色」，要改成也列對齊
（`填色、字色與對齊` 等）；`source_disclosure_for`（`src/app.rs:61`）的判定不
變，`StyleSupport` 不新增變體。

來源揭露的既有上限是 66 欄（34 欄前綴＋句子剛好放進 100 欄，`[+]` 未存檔指示
接在後面），不能放寬到 70：實作在 66 欄內重切句子——兩句把兩個「不保留」子句
併成一個，兩句拿掉「來源」。逐字結果：

- `存檔保留值、公式、合併、填色、字色與對齊；其餘樣式不留。再 :w 確認`（66）
- `存檔保留值、填色、字色與對齊，部分合併與其他樣式不保留。再 :w 確認`（66）
- `存檔保留值、公式與合併；不保留填色、字色、對齊等樣式。再 :w 確認`（64）
- `存檔不保留合併、填色、字色與對齊；其他樣式也不保留。再 :w 確認`（62）

CSV 揭露在三個維度都有時，多表那四句把「作用中工作表」換成「本表」——多出來的
`、字色與對齊` 六欄會把最擠的形狀推過 70 欄；單一與兩個維度的句子逐字不變。

只有對齊的格不產生幽靈逗號：CSV 的列與欄範圍仍由 `has_formula_or_value`
（`src/model.rs:258`）決定，與填色、字色相同。

### 10. 編輯窗格：靠右以右緣為錨往左鋪，其餘維持 ADR-0058
（2026-11-27 修訂）

**靠右（`Right`，`W` 關）**：編輯窗格是從**同一段可見左緣**到**該格（合併時整個
區域）右緣**的矩形；文字依這個寬度折行、每一行靠右，續行往下列蓋；只有文字真的
排到的欄被蓋掉，編輯格自己的欄永遠被取代（ADR-0058 §2）。這是 Excel 的編輯
狀態：2026-11-27 的對照截圖裡，K1 設靠右後輸入 60 個字，編輯中文字從列左緣一路
鋪到 K 的右緣、剩下的折到下一列並貼齊 K 的右緣；送出後才變成往左溢出的單行
（§7）。原本「對齊格縮到格寬」的推論被這組截圖否證——它會把 60 個字折成五條窄
行塞進 K。

`Center` 暫時**仍以格寬排版**、逐行置中：Excel 的置中編輯狀態沒有取樣到，留給
下一次對照再定。`None`／`Left` 與 `W` 開啟、範圍編輯維持 ADR-0058 §2。

空白必須與游標位置一起算，才不會把游標畫到鄰欄（`PaneSlices` 用「游標字元的
顯示前綴寬」決定游標落在哪一欄，`src/ui/pane.rs:32`），也不會讓移過去的欄落到
窗格覆蓋範圍（`reach`）之外而露出模型原文——那不是少字，是疊字。窗格往左鋪時
`reach` 只從文字真的碰到的地方算起；編輯格自己的欄另由 `PaneColumns::cell` 保證
被蓋掉（空緩衝也一樣）。

ADR-0058 §11 的黏性目標欄**維持「窗格行內的顯示欄」＝畫面欄**：編輯器因此要
認識這一格的對齊（它已經認識窗格寬與窗格高；對齊不屬於格位址、欄寬或畫面），
目標欄以含空白的座標計算，`↑`／`↓` 在多行緩衝裡停在同一條螢幕 x 上，不會隨各行
空白不同而斜著走。

**游標貼在格的右緣那一欄**（靠右的短行、靠右的空緩衝、置中剛好滿行）時，窗格往
右**多借一欄**畫它；文字本身仍貼齊格右緣不位移，那一欄不屬於對齊框，只是游標
專用。借不到時（該格已貼齊所屬段的最右可見欄，或右鄰在凍結分割線另一側），
靠右的行內保留一欄給游標（文字因此比貼右少一欄）。這幾個情境都要有測試：靠右的
空緩衝、剛好滿行、段的最右欄。

（ADR-0062（2026-12-04））本節「行內保留一欄」的縮減由 `viewport::pane_columns`
在算「窗格折行寬」時扣掉；`reserve` 不是交出去的旗標，
`editor::PaneLayout::room` 退場、`narrowed` 改名 `aligned`。

### 11. 搬運照填色／字色，`styles_changed` 一次比整組樣式

剪貼簿（`y`／`p`／`d`／`x`）帶對齊；貼上區內來源沒有的格寫入預設值（因此清掉
目標對齊）；`:fill` 數列繼承種子對齊；合併只留錨點對齊、覆蓋格丟棄；插列／
插欄的新格無對齊；`s` 清內容保留對齊；值編輯與範圍編輯保留 `old.style`；undo
與快照自動成立。

`commit::styles_changed`（`src/commit.rs:111`）收成 `CellStyle` 的比較（一個
欄位），只改對齊也要讓內容修訂版號前進；`stale_diff` 仍只比公式與值，
`merges_changed` 不變。

## Considered Options

- **當檢視狀態**（像自動換行、欄寬）：不寫檔、重開消失。拒——對齊在 Excel 是
  檔案內容，跟著檔案走就是這個功能的全部價值。
- **三態、`left` 就是未設定**：省一個狀態。拒——讀入「整欄明設靠左」的檔案再
  存回，Excel 的數字會變回靠右，等於改寫別人的檔案外觀。
- **把 `justify`／`distributed`／`fill` 近似成 `center`／`right`**：拒——替使用者
  發明對齊，存回又改寫檔案外觀（與 ADR-0048 拒絕圖樣填色的理由相同）。
- **溢出空白夾到 0（靠右的長文字仍往右溢出）**：最小改動、不動 ADR-0059 的借欄
  模型。拒——「靠右」在最需要它的時候（文字比格寬）看起來是「靠左」，功能等於
  自相矛盾。
- **置中／靠右時不溢出、格內截斷**：拒——長內容看不到尾部，比外觀不精確更糟。
- **溢出遇障礙時整串推回來**：拒——不是 Excel 的行為，而且文字會隨鄰格內容
  跳動。
- **只做單向溢出、不對稱的位置忠實**：拒——來源捲出右緣時整塊文字突然出現／
  消失，捲動會閃；位置忠實只在一個方向成立也讓 ADR-0008 自相矛盾。
- **用 ratatui 的 `Text::alignment` 排版**：單格成立，合併區域與跨欄 run 不成立
  （每欄一個 Rect），會變成「同一串字每欄各自置中」。拒。
- **把整格補成滿寬來對齊**：拒——溢出判斷是逐欄 `is_empty()`，補滿會讓整列
  溢出全部消失。
- **編輯窗格維持 ADR-0058 的寬度、只把文字偏移**：最省。拒——右對齊的長字在
  編輯中往右長、確認後往左溢出，確認瞬間跳；ADR-0058 就是為了消滅這種前後不
  一致才存在。
- **完全照 Excel 的「格寬＋水平捲動」編輯框**：拒——推翻 ADR-0058 §4「水平方向
  一律折行、不捲動」，並要重做已退場的 `scroll_window`。
- **游標貼右緣時只在行內保留一欄、不借鄰欄**：保住「窗格不蓋鄰格」這一條，代價
  是每次在行尾按 `←`／`→` 整行文字左右跳一欄。拒（只在借不到時當退路）。
- **把游標推到下一條窗格行**：省事，但靠右的短行也會被推下去，游標的 y 會亂跳。
  拒。
- **黏性目標欄改成文字欄**：語意單純，但置中／靠右的多行緩衝裡游標會斜著走。
  拒——ADR-0058 §11 寫「顯示欄」就是為了避免這件事。
- **第四個扁平欄位、`CellStyle` 再延後一次**：動的檔案最少。拒——ADR-0049 §1
  把第三個維度定成收 `CellStyle` 的時機，再延後等於改寫自己剛立下的條件。
- **平行寫一份 `exec_align`**：風險最小，但足跡展開、全覆蓋格錯誤與空目標 no-op
  會有三份會漂移的定義。拒。
- **把對齊算進「有樣式」的提示例外**：看起來一致。拒——對齊不佔顏色，沒有東西
  會被抹掉，改規則只會讓對齊格的游標失去藍底。
- **新增 normal／visual 按鍵**：拒——與 `:bg`／`:fg` 的入口一致；開鍵要另外決定
  前綴與 count，是另一個 spec。

## Consequences

- `Cell` 從四欄變一欄 `style`（內含三維）：98 處 `Cell { … }` 字面與約 60 處
  存取點搬一次，先一個無行為改變的重構 commit，再加 `alignment`。
- 使用範圍會被只有對齊的格撐大；CSV 輸出與自動適寬必須略過它們
  （`has_formula_or_value` 已擋住 CSV 這一邊）。
- `ui::row` 的溢出從單趟狀態機（`spill_row_display` ＋ `Spill`）改成 run 規劃＋
  切片；`prefix` 的角色被吸收；`spill_scan_end` 與 `used_right` 是新的右側掃描
  界。`spill_off_left_*` 那 24 個螢幕測試行為不變；`ui/row.rs` 的 27 個單元測試
  改走一個「全部靠左」的測試轉接器（`spill_row_display` 只剩測試版），期待不變
  ——它同時證明未設定對齊的列仍走原本的規則。
- 讀取多一個抽取器與兩圈守衛；寫出多一個 `FormatKey` 維度、`has_style`，八個
  寫出呼叫點改收 `&CellStyle`，`FormatKey` 的快取測試（`src/io.rs:1627`）多一種
  組合。
- 揭露多一個計數與子句；四句來源揭露改字（66 欄內重切），既有逐字測試與寬度測試要更新。
- 編輯窗格多兩個輸入（對齊、能不能借欄）與一條「游標貼右緣」的規則；
  `pane_columns` 的分支多一個條件；`Pane`／`PaneCursor` 的語意要補註解
  （`PaneCursor.col` 可能落在空白裡）。
- 命令層多一個 `ColonCommand` 條目，五個機械點（enum、`parse`、`ALL`、
  `help_needle`、help 條目）與兩個寫死的計數（`src/vim.rs:2474` 的 101 條、
  `src/ui.rs:1580` 的 116 行）要同步；`Repeat` 的兩個 exhaustive match
  （`records_when_noop` 與重播）各加一個 arm。
- 效能：run 規劃的掃描受使用範圍、游標與選取限制（ADR-0024／#118 的既有契約）；
  右側反向掃描用同一個 `used_range()` 右界，每幀算一次，最壞情況量級與今日的
  `prefix` 相同。每條折行多一次空白插入，O(可見欄)。
- 文件：`README.md` §已知限制要加「只有水平三值、只讀 xlsx、其他對齊值不保留、
  數字不套 Excel 的 general 靠右、編輯中的排版與確認後仍可能差一行」；
  `docs/agents/module-map.md` 的 `ui::row`／`editor`／`ui::pane` 描述要改。
- **沒有對齊的畫面與既有測試語義不變**（本決策的最大不變量）：未設定與明設靠左
  都靠左，`None` 的格走今日的排版與溢出。

## 行為變更（實作後）

1. `:align center`／`:align right` 讓文字（含折行的每一行）在格或合併區域內置中／
   靠右；`:align none` 回到靠左。選取後執行一次套用整個足跡，`.` 重播。
2. 超寬文字依對齊方向溢出：靠右往左借空欄、置中兩側借、靠左照舊往右；撞到障礙
   就從那一側裁掉，不位移、不加省略號。
3. 只有對齊的格也算檔案內容：使用範圍變大、CSV 揭露多一項、xlsx 存回保留明確
   的 `left`／`center`／`right`。
4. Insert 編輯 `right` 的格時，窗格以格的右緣為錨往左鋪到同一段的可見左緣、
   文字依那段寬折行且每行靠右（Excel 的編輯狀態）；`center` 仍以格寬排版。文字
   游標貼在格的右緣時，窗格多借右鄰一欄畫它（借不到時行內留一欄）。
5. 對齊不改變游標、選取、搜尋命中的提示樣式，也不改變列高、欄寬與自動適寬。

## 非範圍

垂直對齊；`justify`／`distributed`／`fill`／`centerContinuous` 的支援或保留；
Excel general 的「數字靠右」預設；水平縮排、文字旋轉、縮小字型填入；CSV 寫出
對齊；normal／visual 按鍵與 `:set` 對齊面板；格式刷與只貼格式；對齊對自動適寬、
列高與跨列顯示的影響（三者都不變）；狀態列與公式列的對齊呈現；`xls`／`xlsb`／
`ods` 的對齊讀取；合併區域內部的部分對齊（只取錨點）；Excel 的水平捲動編輯框。

## 驗收（設計 session，2026-11-26）

- 三輪 `/grill-with-docs` 問答收斂：第一輪 Q1–Q10（檔案內容、值域、入口、幾何、
  CSV、詞彙），第二輪 Q11–Q20（裁剪規則、障礙鏡射、編輯窗格、`CellStyle`、命令
  接縫、揭露、游標貼右緣、目標欄），第三輪 Q18（右側位置忠實）。
- `GLOSSARY.md` 已加〈水平對齊〉與〈溢出側〉，並更新〈檔案內容〉〈使用範圍〉
  〈儲存格〉〈存檔揭露〉〈溢出顯示〉〈阻擋格〉〈借欄續格〉〈自動換行〉〈編輯窗格〉。
- 實作驗收（2026-11-26）：`./scripts/check.sh` 全綠（`cargo fmt --check`、clippy
  `-D warnings`、1,608 個測試、`scripts/*_test.py`）；`CellStyle` 純重構、對齊的
  模型與指令、方向性溢出、對齊的編輯窗格分四個 commit 落地，兩軸 review 的修正
  另成一個 commit。
- 行為測試新檔 `src/tests/cell_align.rs`（32 條：指令、檔案內容、渲染與四向溢
  出、存讀往返、CSV 揭露、編輯窗格），另有 `src/editor.rs` 的窗格對齊與目標欄
  單元測試、`src/ui/row.rs` 的規劃器（含方向、裁切、仲裁、合併邊界）單元測試、
  `src/xlsx.rs`／`src/io.rs`／`src/status.rs` 的抽取器、Format 快取與揭露寬度
  測試。
- PTY rendered-screen case `scripts/pty_cases/cell_align.py`（16 項）：
  `./scripts/pty_accept.py scripts/pty_cases/cell_align.py` 通過。
- `README.md` §已知限制、`docs/agents/module-map.md`（含 `text` → `model` 的新
  依賴邊）與 `CODING_STANDARDS.md` §Row display 同步更新。
