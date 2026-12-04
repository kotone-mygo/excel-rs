# 覆蓋模組：一個協定、三份規格

Status: accepted（2026-11-23 定案；由 `/grill-with-docs` 的三輪問答收斂；
spec 與實作見 #203。ADR-0064（2026-12-04）修訂 §1 的「開啟前快照」條文：
覆蓋層不再快照模式、格游標或選取錨點，見附錄 C。）

## 背景

三個全螢幕覆蓋 —— 按鍵綁定一覽、公式速查、書籤清單 —— 共用 `ui::draw_overlay`
的框與 footer，但各自的狀態、捲動數學、夾取與按鍵各寫一份在 `app`：

- `AppState` 的 16 個覆蓋欄位（一覽 9、速查 3、清單 4）彼此零共用。三個
  `*_visible` 旗標讓「同時開兩個」在型別上合法，只靠守衛讓它不會發生；
  `handle_paste`、`handle_mouse`、`render_frame` 五處各自重新推導「現在開的
  是哪一個」。
- 31 個函式、415 行（`src/app.rs:2073–2487`）：開／關、快照還原、捲動、
  半頁、首尾、水平平移、清單游標與 reveal、activate、夾取。
- 三段按鍵分支 82＋48＋48＝178 行，而且三份語法不同（附錄 A）：一覽不看
  Shift、速查只吃無修飾小寫、清單吃 `Q/J/K` 與 `Ctrl+Shift+D/U` 但不吃
  `h/l`。
- `draw_to` 每幀回寫 22 行（`6466–6487`），把可見行數與上限寫回狀態、按鍵
  再讀回來 —— 繪製與輸入之間有一條回饋邊。
- 這 16 個欄位的 9 個觀察查詢散在 `AppState` 上。

ADR-0047 §5 為按鍵綁定一覽指定了今天的機制，它的非範圍把 `gg/G`／`h/l` 留給
另外兩個覆蓋 —— 正是這份複製。摩擦點不是三份程式碼太像，是共用的形狀沒有
擁有者，parity 的問題永遠沒有地方問。

## Decisions

### 1. 一個覆蓋模組擁有整個協定

`AppState` 的 16 個欄位換成一個 `overlay: Overlay`。模組擁有：

- `Option<OverlayKind>` 的開啟狀態（取代三個 `*_visible`）。
- 開啟前的互動狀態快照（模式、格游標、選取錨點），關閉時還原。
- 開啟語義：已開著任一覆蓋時 `open` 回 `false`，永不替換。
- 垂直／半頁／首尾、水平平移、清單游標與 reveal、`Activate`。
- 每次開啟的重置：偏移歸零、`g` 待續清掉、清單游標落到第一個。

三個覆蓋成為「覆蓋規格」資料，不是 trait、也不是三個 impl（`Spec` 的欄位：
`open_in: fn(Mode) -> bool`、`keys: &'static [Row]`、`h_limit: fn(usize) ->
usize`、`header_rows: fn(usize) -> usize`；三個常數實例與模組同檔）。內容
行數不進 `Spec`：清單的長度是活的，由呼叫端在 `layout` 時傳入。

開啟判定收成 `fn(Mode) -> bool`，是因為單一開啟不變式吃掉了另一半：速查原本
要的 `!help_visible` 不再需要，剩 `!mode.is_cmd_input()`；一覽是 Normal／
Visual；清單恆真。快照還原對三條開啟路徑都安全：`exec_command` 先回 Normal
（`src/app.rs:5267`），速查在 Insert 開、關閉也只回 Insert。

### 2. 規格是資料、量測是一步

- 每幀一次 `overlay.layout(area, content_len)`，把 `Geometry { visible,
  inner_width, max_scroll, max_h_offset, reserved }` 存進模組；夾取 —— 含
  縮放後的重新夾取 —— 只發生在這一處。之後的按鍵與繪製都唯讀。
- 這是 ADR-0011／ADR-0031 對 viewport 用過的同一形狀：每幀推導一次、存回、
  繪製只上色。這次重構要拔掉的那條回饋邊就是缺這一步。
- `reserved` 由 `cursor.is_some()` 推導（只有書籤清單有清單游標，也就只有它
  需要 footer 上方的預覽列）。
- `help_vis_lines`、`help_vis_cols`、`cheat_sheet_vis_lines`、
  `marks_vis_lines` 四個欄位消失。
- 純幾何函式（`overlay_rows`、`overlay_visible_lines`、`overlay_content_lines`、
  `overlay_max_scroll`、`help_max_h_offset`、`help_legend_rows`）留在 `ui`：
  它們是 `app` 與 `ui` 已經共用的同一份推導，模組只是唯一呼叫者。
- `Geometry::default()` 是可見 1 列、上限全 0。正式路徑不可能在第一次
  `layout` 前讀事件（`run_loop` 先畫再讀，`src/main.rs:253–254`）。

### 3. 按鍵在模組內處理、逐列凍結

- 三段分支塌成一次呼叫：覆蓋開著時 `overlay.handle_key(code, mods)` 吃下
  所有鍵，回傳 `Option<Activate>`。未命中的鍵照舊吞掉、覆蓋不關、`g` 待續
  清掉。
- `Activate` 由模組先關閉自己再回傳字母，`app` 才 `jump_to_mark` —— 保住
  ADR-0045 §5「先關再跳」的順序（跨表訊息不被覆蓋蓋住）。
- 滾輪走同一個動作詞彙（`Line(±3)`，見 ADR-0045 §2）：有清單游標的移動
  游標，其餘捲動；`scroll_open_overlay` 的三分支一併收掉。
- 三套按鍵語法**逐列凍結**（附錄 A），包含一覽的越寬鬆行為（附錄 B）。
  這個重構不改行為；統一 Shift 語義是獨立 ticket。

### 4. 放置與繪製交界

- 新模組 `src/overlay.rs`：狀態、`Spec`、三個實例、`Geometry`、按鍵、夾取、
  快照、`Activate`。依賴：`app → {overlay, ui}`、`overlay → {ui, vim}`；
  `ui` 不認識 overlay。列排版的純函式留在 `ui`，模組單向取用。
- `RenderState` 的 11 個覆蓋欄位（三個 `*_visible`、`help_scroll`、
  `help_h_offset`、`cheat_sheet_scroll`、`cheat_sheet_lines`、`marks_scroll`、
  `marks_cursor`、`marks_lines`、`marks_preview`）收成一個 `overlay:
  Option<OverlayRender>`（kind、lines、scroll、h_offset、cursor、preview）。
- `ui::draw` 仍按 kind 呼叫 `draw_help`／`draw_cheat_sheet`／`draw_marks`，
  內容組裝不動 —— ADR-0047 §5「渲染層只排版、文案取自
  `vim::help_entries`」不受影響。
- 9 個 `#[cfg(test)]` 覆蓋查詢塌成 1 個 `overlay()` 存取器；模組自己的查詢
  留在模組。ADR-0015 不重開：螢幕斷言照舊是契約，模組層測試是模組自己的
  介面測試。

## Considered Options

- **只抽框架**（模組擁有框、可見行數、footer、垂直夾取；游標、水平平移、
  首尾與三份 handler 留 `app`）：415 行只掉一半，清單的 reveal 與一覽的
  `g` 待續各再手寫一份，三個旗標與五處推導都留著。否決。
- **拆成「一覽」與「清單」兩個模組**：分歧最大的軸不是一覽 vs 清單，是
  「哪些能力存在」—— 一覽有水平平移與首尾、清單有游標與 `Activate`、速查
  兩者皆無。兩個模組會把開／關、快照、幾何、按鍵再複製一份。否決。
- **trait 三個 impl**：三個實作沒有多型需求，只換來一層 `dyn` 與三個空
  impl。否決。
- **惰性量測**（存 `area`／`content_len`，每次操作現算上限）：縮放後的夾取散回
  每個操作，違反「clamp-after-resize 只有一處」。否決。（2026-11-25：ADR-0057
  為列命中在 `Geometry` 存內容區矩形，仍在 `layout` 只量測一次，不屬此項。）
- **模組只給對照表、dispatch 留 `app`**：「未命中的鍵吞掉且覆蓋不關」的
  契約留在三個地方。否決。
- **把 `overlay_*` 幾何搬進模組、`ui` 從模組取用**：`ui` 與 `overlay`
  互相依賴，而且 `ui` 會同時擁有狀態與輸入處理。否決。
- **開啟時替換**（先關再開）：沒有需求支撐，卻讓快照與全量重繪多一條
  路徑。否決。
- **保留今天的名目尺寸預設**（`AppState::new` 的四個 `vis_*` 值）：把歷史
  殘留固化成介面。否決。
- **把螢幕測試下移到模組**：螢幕斷言是行為契約（ADR-0015），下移等於把
  契約換成實作。否決。
- **按覆蓋分三個 commit**（一覽 → 速查 → 清單）：中間狀態會讓
  `Option<Kind>` 與三個旗標並存，`render_frame`／`handle_paste`／
  `handle_mouse` 同時讀兩套，單一開啟不變式反而更難維持。否決。

## Consequences

- `AppState` 少 16 個欄位、31 個函式、415 行；`draw_to` 的 22 行回寫變成
  一次 `layout`；`RenderState` 少 10 個欄位；9 個查詢變 1 個。
- 第四個覆蓋的代價是一份 `Spec`（鍵列與四個鉤子）與一個 `Kind`，不是 16
  個欄位裡的一份。
- 行為凍結：既有 80+ 個測試（`overlays.rs` 36、`marks.rs` 44、`mouse.rs`
  滾輪）只改存取器呼叫點，斷言一字不改。
- 風險一：三套鍵語法逐列凍結容易「順手統一」。附錄 A 是唯一真相源，
  parity 測試把它釘住。
- 風險二：`Geometry` 的預設與第一次 `layout` 之前的路徑。正式路徑不可達，
  測試綠不綠是驗證。
- 風險三：新增兩條單向依賴 `overlay → ui`（取用幾何純函式）與
  `overlay → vim`（取用 `Mode`）。比今天多兩條邊；前者與 `app` 取用
  `ui::viewport` 同理，後者是模組認得模式的必要條件。
- 落地切法（commit／ticket 的切法）由實作者決定；唯一約束是中間狀態不得
  同時存在 `Option<Kind>` 與三個 `*_visible` 旗標。

## 非範圍

- 給公式速查與書籤清單補 `gg/G`、`h/l`（ADR-0047 非範圍的那兩項）。模組
  讓它變成兩列資料，但不在這次落地。
- 統一三套 Shift 語義（附錄 B）。
- 覆蓋的列點擊／hover（ADR-0045 非範圍）、覆蓋內搜尋、數字前綴。（2026-11-25
  修訂：清單的列點擊由 ADR-0057 落地；hover 仍未做。）
- 把一覽的列排版搬出 `ui`、把書籤預覽文字組合搬進模組。
- 主題、config、新 crate、存檔格式。

## 驗收（計畫）

- `./scripts/check.sh` 綠；既有 80+ 個測試斷言不改。
- `./scripts/check_pty.sh`（至少 `help_overlay.py`、`marks_list.py`）：
  畫面不變。
- 新增模組層測試：附錄 A 的 parity 矩陣、單一開啟、縮放重夾取、`Activate`
  先關後跳、`Geometry::default()` 不可捲動。
- 落地清單見 #203。

## 修訂（#203，2026-11-23）

落地後把幾處文字校正成實作（行為不變；決策與否決項不動）：

- **型別的樓層**：§4 的 `OverlayKind`／`OverlayRender` 定義在 `ui.rs`，不在
  `overlay.rs`。`ui` 不依賴 `overlay` 是 §4 第一條，而渲染輸入的型別只有 `ui`
  與 `app` 會具名；放在下層才不會形成 Considered Options 否決的雙向依賴。
  `Overlay` 仍持有 `Option<OverlayKind>`，三份 `Spec` 實例仍在 `overlay.rs`。
- **按鍵的交回值**：§3 寫 `handle_key -> Option<Activate>`，落地是
  `Option<Outcome>`（`Closed(Before)`／`Jump { index, before }`）。開啟前快照
  只有 `app` 能寫回，所以關閉與啟動都把快照一起交回；清單字母由 `app` 用
  `index` 解析（模組不認識書籤）。`Overlay::close` 是模組內唯一的關閉點。
- **開啟的簽名**：§1 寫 `open(kind, mode)`，落地是
  `open(kind, before, list_len)`。快照含格游標與選取錨點（模組拿不到），
  而書籤清單的游標要不要存在取決於項目數（空清單沒有游標，ADR-0045 §1）；
  `list_len` 只在有清單游標的規格用得到，`layout` 每幀仍傳完整內容行數。
- **規格欄位**：§1 的 `Spec` 多一個 `list_cursor: bool`。游標的有無是規格
  資料，不是 `open` 裡的 `kind` 特例；第四個清單型覆蓋因此只改資料。
- **幾何**：§2 的 `Geometry` 少了 `inner_width`（只在 `layout` 內用一次，不跨
  幀）；`reserved` 留著（＝`cursor.is_some()`）並由 `draw_to` 讀，決定要不要
  組預覽文字。`draw_marks` 仍以「有沒有預覽文字」觸發附加列——清單開著時
  兩者同值（有游標必有對應書籤），矮視窗的讓位由 `overlay_rows` 同一份推導
  處理。
- **繪製的防禦夾取**：§2 的「之後的按鍵與繪製都唯讀」指不寫回狀態。`ui`
  仍對 `scroll` 與 `h_offset` 各自 `min` 一次再排版（`draw_overlay` 用偏移
  切列，超界會 panic），§2 的「模組只是唯一呼叫者」因此讀作「`app` 只經
  模組取用」；`ui` 的呼叫是防禦，不是第二個量測點。
- **純幾何函式**：`overlay_visible_lines`、`help_content_lines`、
  `help_max_scroll` 三個包裝落地後沒有呼叫者（唯一的量測路徑是
  `overlay_content_lines(height, header_rows, reserved)` 與
  `overlay_max_scroll(total, visible)`），已刪；§2 列的其餘函式照舊留在 `ui`。
- **依賴守門**：`ui_has_no_overlay_dependency` 與
  `overlay_has_no_app_dependency` 兩條測試釘住 §4 的方向。

## 修訂（工作表清單，2026-11-24）

第二個清單型覆蓋（`:sheets`）的設計問答動到協定兩處，上一段「第四個清單型
覆蓋因此只改資料」收窄成「只改資料，外加下面兩個欄位」。

- **`Spec::preview: bool`**：附加列不再從「有清單游標」推導，而是
  `cursor.is_some() && spec.preview`。上一段寫「清單開著時兩者同值（有游標
  必有對應書籤）」——那是書籤清單的性質，不是協定的性質：工作表清單有游標
  而沒有預覽，`draw_to` 照舊讀 `Geometry::reserved` 就會拿它的游標索引去組
  書籤的預覽文字。書籤清單 `true`、工作表清單 `false`。
- **`open(kind, before, list_len, initial_cursor)`**：清單游標的起點是每次
  開啟的輸入，不是 `Spec` 資料（`Spec` 是常數，而作用中的表是執行時的）。
  `None` 維持「落在第一個」（書籤清單的既有行為），`Some(i)` 讓工作表清單
  從作用中那張開始；越界由 `open` 自己夾回尾端，不 panic。
- **共用鍵表**：兩份清單的規格指向同一張 `LIST_KEYS`。這不是把三套修飾
  文法統一（§3 仍然禁止），而是兩份語義相同的 `Bare` 表；改一列就是改兩份
  清單的行為，parity 矩陣逐列釘住兩者。

工作表清單的鍵矩陣沿用附錄 A 的書籤清單那一欄，差異只有游標起點與「沒有
附加列」。它的行為、文案與驗收屬後續 spec，不進本 ADR。

## 附錄 A：三個規格的鍵矩陣

| 鍵 | 按鍵綁定一覽 | 公式速查 | 書籤清單 |
|---|---|---|---|
| `Esc` | 關閉 | 關閉 | 關閉 |
| `?` | 關閉 | —（吞掉） | —（吞掉） |
| `q`／`Q` | 關閉（兩者） | 關閉（僅小寫） | 關閉（兩者） |
| `F1` | —（吞掉） | 關閉 | —（吞掉） |
| `j`／`k` | 下／上 1 列 | 下／上 1 列（僅小寫） | 游標下／上 1 |
| `J`／`K` | 同 `j`／`k` | —（吞掉） | 同 `j`／`k` |
| `↓`／`↑` | 下／上 1 列 | 下／上 1 列 | 游標下／上 1 |
| `Ctrl-D`／`Ctrl-U` | 半頁下／上 | 半頁下／上（僅無 Shift 小寫） | 半頁下／上 |
| `PgDn`／`PgUp` | 半頁下／上 | 半頁下／上 | 游標半頁下／上 |
| `gg` | 到頂 | —（吞掉） | —（吞掉） |
| `G` | 到底 | —（吞掉） | —（吞掉） |
| `h`／`l`、`←`／`→`、`H`／`L` | 水平 1 欄 | —（吞掉） | —（吞掉） |
| `Enter` | —（吞掉） | —（吞掉） | 跳回並關閉（空清單不動作、不關） |
| 其他鍵 | 吞掉、清 `g` 待續 | 吞掉 | 吞掉 |

修飾鍵文法（三份不同，逐字保留）：

- **按鍵綁定一覽**：垂直、水平與關閉只排除 Ctrl／Alt，Shift 一律不看
  （`Shift+Esc`、`J/K/H/L/G`、`Ctrl+Shift+D/U` 都吃）。`g` 待續由每一個鍵
  消費：下一個鍵是 `g` 就到頂，否則清掉待續再照常處理該鍵。
- **公式速查**：`Esc`／`F1`／`q`／`j`／`k` 要求無任何修飾；方向鍵與
  `PgUp`／`PgDn` 只排除 Ctrl／Alt；`Ctrl-D`／`Ctrl-U` 另外排除 Shift。
- **書籤清單**：只排除 Ctrl／Alt，Shift 不看（所以 `Q`／`J`／`K`、
  `Ctrl+Shift+D/U` 都吃）；沒有水平與首尾的列。

## 附錄 B：一覽的越寬鬆行為（已知）

一覽對 Shift 不設防：`Esc`、方向鍵、`PageUp`／`PageDown` 與 `Ctrl-D`／
`Ctrl-U` 的條件都只排除 Ctrl／Alt，所以 `Shift+Esc`、`Shift+↑/↓`、
`Ctrl+Shift+D/U` 在終端機裡都會作用；`J`／`K`／`H`／`L`／`G` 本來就以
Shift 產生，也一併接受。後者已被測試用到
（`help_overlay_freezes_key_and_action_columns_while_the_description_scrolls`
送 `L`／`H`、`help_overlay_gg_and_g_jump_to_top_and_bottom` 送 `G`）；
帶 SHIFT 修飾的 `Esc`、方向鍵與 `Ctrl-D`／`Ctrl-U` 由模組的 parity 矩陣逐列
釘住（#203：`key_specs_pin_the_three_modifier_grammars`）。

這是 `?` 一覽自己的契約，不是設計意圖。附錄 A 必須把它照抄進「修飾鍵文法」
那一條（不是「漏了檢查」）；修正屬獨立 ticket，屆時該條文法收緊，parity
矩陣會出現可見的差異。

## 附錄 C：被取代／修訂的 §

- **ADR-0047 §5**：`AppState` 新增 `help_h_offset` 等欄位、`draw_to` 每幀
  重算並夾取 —— 由 §2 取代。同段的「`app` 與 `ui` 共用同一個純函式推導」
  保留：純函式仍在 `ui`，模組是唯一呼叫者。
- **ADR-0047 非範圍**：「公式速查與書籤清單的 `gg/G`／`h/l`」—— 仍然是
  非範圍，但缺口從「模組沒有這個能力」變成「那兩份規格沒有那兩列」。
- **ADR-0045 §1**：「游標屬 `AppState`」—— 清單游標改由模組持有。
- **ADR-0045 §2**：「視窗偏移仍由 `AppState` 持有」—— 改由模組持有；
  「唯一寫入點是移動後的 reveal」升級成模組的不變式。
- **ADR-0045 §7**：「清單游標、預覽組合留在 `AppState`」—— 游標移入模組；
  預覽文字組合（`mark_preview`）仍留在 `app`。
- **§1 的「開啟前的互動狀態快照（模式、格游標、選取錨點），關閉時還原」**
  —— 整項退場（ADR-0064）。覆蓋開著時沒有任何路徑會改模式、格游標或錨點
  （鍵盤、滑鼠與貼上都歸覆蓋，當機還原更早攔下），還原是 no-op；模式與錨點
  改由 `input::Input` 擁有後，覆蓋層也沒有安全的方式「還原模式」。`Before`、
  `restore_overlay` 與 `Outcome` 的 `before` 欄位刪除；`open` 只收當下模式做
  `Spec::open_in` 閘門，`Outcome` 只留 `Closed` 與 `Jump { index }`。
