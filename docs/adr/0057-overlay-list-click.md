# 清單覆蓋的點擊選列與啟動

Status: accepted（2026-11-25 定案；由 `/grill-with-docs` 的三輪問答收斂；
同日實作落地，未開票。收窄 ADR-0045 與 ADR-0051 的「覆蓋點擊選列」非範圍：
列點擊由本 ADR 落地，雙擊跳轉與 hover 仍未做。落地的事實見 §後記。）

## 背景

〈書籤清單〉（`:marks`）與〈工作表清單〉（`:sheets`）已有清單游標（ADR-0045
§1、ADR-0051 修訂）：`j`／`k`、半頁、`Ctrl-D`／`U` 與垂直滾輪（一次 3 列）
都能移動它，`Enter` 先關清單再跳回或切表。滑鼠卻只到得了滾輪：覆蓋開著時
`AppState::handle_mouse`（`src/app.rs`）只轉發垂直滾輪然後 `return`，點擊、
拖曳、放開與移動事件一律丟掉。

ADR-0045 當時拒絕覆蓋點擊選列與雙擊跳轉，理由是「覆蓋沒有列命中幾何，會把
範圍擴成一套覆蓋滑鼠模型」；ADR-0051 沿用該非範圍。本 ADR 補上那個幾何，並
把互動定成兩段：**左鍵點列移動清單游標；點到已在游標上的那一列＝`Enter`**。

沒有採用計時式「雙擊」：主迴圈是阻塞式 `event::read`、沒有 timer（ADR-0022），
雙擊要新增「上次點擊的時間與位置」狀態，還要再定一套「哪一次算第二下」的
規則；ADR-0022 的另一個既定取捨是「不記左鍵是否按著」。本 ADR 的啟動因此是
**狀態**觸發（游標已在那一列），不是時間觸發。

## Decisions

### 1. 手勢：只有左鍵按下

- 只有 `MouseEventKind::Down(MouseButton::Left)` 動作。`Up(Left)`、`Drag`、
  `Moved`、右／中鍵在清單中仍不作用。
- 不做雙擊計時，也不記「按下的是哪一列」：與 ADR-0022 的零滑鼠狀態一致。代
  價是按下即動作，來不及按住拖開取消。
- 優先序照 `handle_mouse` 現有的接縫：`mouse_enabled()`（`:set mouse off` 仍
  全部忽略）→ 當機還原 modal（仍全部忽略）→ 覆蓋（清單點擊在此）→ 命令列／
  搜尋 → Insert → grid。
- 任何 `Down(Left)` 仍在早退之前把 `follow` 設回 `true`（ADR-0022）：清單中的
  點擊因此和清單中的按鍵一樣恢復跟隨，不新增例外。
- 滾輪不動：清單的垂直滾輪仍移動清單游標（一次 3 列）。

### 2. 適用範圍：只有清單類

- 〈書籤清單〉與〈工作表清單〉。判準是「有清單游標」（`Spec::list_cursor`
  且清單非空），與 `Enter` 可用與否是同一個條件。
- 〈按鍵綁定一覽〉與〈公式速查〉沒有游標，點擊維持不作用（滾輪照舊捲動）。
- hover（`Moved` 跟著移動游標）、清單內拖曳、清單內右／中鍵都不在本次。

### 3. 命中：畫出來的內容列，框內整列

- 命中區是框內內容區的矩形：左界 `inner.x`、寬 `inner.width`（左右邊框不
  算），上界 `inner.y + 表頭列數`，高＝**實際畫出來的內容列數**。
- 點到第 i 個可見列 → 內容索引 `scroll + i`（清單可以捲動，所以不是「第 i 個
  項目」），且必須 `< content_len`。
- 標題、上／下邊框、左右邊框欄、footer、書籤清單的預覽列、以及清單末項以下
  到 footer 之間的空白，一律忽略：不關閉、不動游標、不改捲動。
- 命中用的列數是**畫出來的那個**，不是 `Geometry::visible`。後者有 `.max(1)`
  的下限：終端機矮到框內只剩 footer 時，畫面一列內容都沒有，`visible` 仍是
  1。兩者今天已經不同步；本 ADR 讓命中與繪製共用同一個推導。

### 4. 啟動：點到已在游標上的列＝`Enter`

- 點到的列索引等於目前的清單游標 → 走 `activate()`：先 `close()` 再回
  `Outcome::Jump { index, before }`，與 `Enter` 同一條路徑（ADR-0045 §5 的
  「先關後跳」不變）。
- 移動那一列：只設游標，回 `None`；不關閉、不跳、不改捲動（被點的列本來就
  可見）。
- 空清單沒有游標：點任何列都不作用、也不關閉。守門用**有沒有游標**，不是
  `content_len`——`:marks` 沒有書籤時仍有一列「沒有書籤」，第一次 `layout`
  之後 `content_len` 是 1，但游標是 `None`。
- `:sheets` 的初始游標在作用中的表：點那一列＝關閉清單（`app` 的既有規則是
  不重選同一張表、不重報）。與 `Enter` 相同。

### 5. 接縫：覆蓋協定自己回答「這個座標是哪一列」

- `Overlay` 新增 `pub fn handle_click(&mut self, column: u16, row: u16) ->
  Option<Outcome>`，與 `handle_key` 同型：`None` 同時表示「沒命中」與「只移動
  游標」，`Some(Jump)` 表示啟動；`app` 不必分辨。
- `Geometry` 新增 `content: Rect`（螢幕座標，高可以為 0）。它由 `layout` 產生，
  仍是每幀唯一一次量測；夾取仍只在 `clamp()`／`reveal_cursor()` 一處。存這個矩
  形不是 ADR-0051 拒絕的「惰性量測」：它不帶 `area`、事件時也不現算任何上限；
  `layout` 仍只量測一次。
- 新的 `ui::overlay_content_rect(area, header_rows, reserved) -> Rect` 是畫與
  命中共用的唯一推導：`ui::draw_overlay` 用它算內容區，`overlay::layout` 用它
  填 `Geometry::content`。`ui` 仍不依賴 `overlay`；`overlay` 仍不依賴 `app`。
- 不新增 `AppState` 欄位（ADR-0051 的「新增覆蓋不新增欄位」）；也不新增
  `Spec` 欄位：可點擊由「有清單游標」隱含，守門就是 `self.cursor?`。
- `app` 的覆蓋分支改成：垂直滾輪 → `handle_wheel`；`Down(Left)` →
  `handle_click(event.column, event.row)`，回 `Some(Jump)` 就照
  `handle_overlay_key` 的 Jump 分支收尾。

### 6. 說明位置

- `OVERLAY_FOOTER` 不動：它寫的「點擊移動／拖曳選取／滾輪捲動」對清單現在才
  真的成立，且是三個覆蓋共用的一列。
- 兩份清單的框標題不動：`scripts/pty_cases/marks_list.py` 與 `sheets_list.py`
  逐字斷言 `書籤 (j/k 移動，Enter 跳轉)`、`工作表 (j/k 移動，Enter 切換)`。
- 只改按鍵目錄（`src/vim.rs`）兩條 `desc`，`key` 不動：
  - `:marks`：`清單；j/k／點列移動，點游標所在列＝Enter 跳轉`（45 欄）
  - `:sheets`：`清單；j/k／點列移動，點游標所在列＝Enter 切換`（45 欄）
- 文案用「游標所在列」而不是「已選列」：`選取` 在 GLOSSARY 是格／範圍的
  avoiding 詞，清單游標不是選取（CODING_STANDARDS 的 UI 文案規則）。
- 45 欄是為了不動版面：`help_max_h_offset` 被測試釘在 8（80×24）／18（70×24）／
  0（100×30），「命令區」群目前最寬的 `desc` 是 `:e [路徑]` 的 46 欄（可用
  44，溢出 2，不是驅動上限的那群）。新字串 ≤46 欄，這些數字與
  `help_overlay.py` 都不用改。

### 7. 實機驗收：tmux 送得到原始 SGR 左鍵

- `scripts/pty_accept.Session` 新增 `click(column, row)`：收 **0 基螢幕座標**
  （與 `MouseEvent` 相同），內部寫成 SGR 的 1 基（`column + 1`、`row + 1`），
  送出完整的 `\x1b[<0;C;RM` 再送 `\x1b[<0;C;Rm`（tmux `send-keys -l`）。
- 座標是 pane 相對、由 `capture-pane` 的文字位置推導；tmux 不做 client→pane
  轉換，`set -g mouse` 與此無關（實測 tmux 3.6、100×24：點 C3 後狀態列由
  `Sheet1!A1` 變成 `Sheet1!C3`）。
- 序列不可拆：單獨送 `\x1b` 會被當成 Escape 鍵；`;` 只能包在同一個 argv。
- 既有兩個案例各加點擊步驟（不開新案例；覆蓋蓋滿整個畫面，所以第 k 個
  清單列就是螢幕第 `1 + k` 列）：
  - `marks_list.py`：點非游標列 → 斷言「預覽：」那一列變成該書籤的顯示文字
    （游標真的移動了），清單仍開著；再點同一列 → 斷言清單關閉、狀態列顯示
    跳到的位址。
  - `sheets_list.py`：沒有預覽列可看，所以用三步證明。點 `Sheet1` 那一列 →
    斷言清單仍開著、狀態列仍空；接著按 `Enter` → 斷言切到 `Sheet1`（點擊真的
    移動了游標）。重開清單後點作用中那一列（一次）→ 斷言只關清單、不重報同
    一張表；再重開、連點 `Data` 兩次 → 斷言第二次才關閉並切表。
  - 第二次點擊本身就反證第一次：若第一次沒移動游標，第二次只會移動而不關
    閉，案例會紅。

## 行為變更

使用者可見的變更只有一項：清單類覆蓋開著時，左鍵點列移動清單游標、點已在
游標上的列等於 `Enter`。一覽、速查、命令列、搜尋、Insert、當機還原、grid 的
滑鼠語意全部不變；畫面（列、反白、footer、標題）沒有一格改變。

## Considered Options

- **計時式雙擊跳轉**（ADR-0045 原本的構想）：拒。主迴圈沒有 timer，要新增
  時間與位置狀態，還要定「多快算雙擊」；狀態式規則零計時、可預測。
- **在 `Up(Left)` 動作**（可按住拖開取消）：拒。要記「按下的那一列」，違反
  ADR-0022 的零滑鼠狀態；放開時的座標也可能已經不是按下的那一列。
- **只看 y 的命中**：拒。左右邊框欄會變成「點到該列」，與「框線不是選項」
  不一致。
- **點空白＝選最後一項／點 footer 或框線＝關閉**：拒。清單的關閉已有 `Esc`／
  `q`／`Q`，點擊不該多一個沒人預期的出口。
- **另開一個覆蓋 hit-geometry 模組**：拒。`Geometry` 已經在算可見列與捲動，
  多一個模組只會多一份排版常數。
- **`Geometry` 只存 `content_top` 與 `content_rows`、在 `overlay` 重算版面**：
  拒。等於把 ADR-0022 反對的第二份排版數學種回來。
- **`Spec` 加 `clickable`**：拒。今天的可點擊性就是「有清單游標」；多一個軸
  就多一個真相，等真的出現「有游標但不可點」的覆蓋再加。
- **hover 移動游標**：拒（本次）。每次 `Moved` 都重畫一幀，ADR-0022 已把它列
  為「接受但不使用」的成本。
- **改 footer 或清單標題**：拒。footer 已是三個覆蓋共用的一列；標題被 pty
  逐字斷言。

## Consequences

- `Geometry::visible` 與 `Geometry::content` 分工：前者是「一次能移動幾列」
  （有 1 的下限），後者是「畫在哪、畫幾列」（可以 0 高）。命中只看後者。
- `overlay_content_lines` 的 `.max(1)` 不再是命中的依據；`ui` 多一個公開的幾
  何函式，`draw_overlay` 改用它算內容區，推導只有一份。
- `handle_mouse` 的 doc comment 要改寫：現在寫「覆蓋開著時…點擊等其他事件一
  律不作用」，之後是「清單的列點擊移動游標、點游標所在列＝Enter」。
- 既有斷言全部仍然成立：`overlay_clicks_change_nothing` 與
  `mouse_click_is_ignored_by_overlays_and_command_input`（`src/tests/mouse.rs`）
  只碰一覽、速查、命令列與搜尋。兩條名稱比內容泛，收窄與否不影響契約。
- 新增測試：`overlay.rs` 的列映射（捲動偏移、末項、預覽列、0 列內容區、空清
  單）與 `src/tests/mouse.rs` 的清單點擊（移動、啟動、忽略矩陣、
  `:set mouse off`）。
- 實作要動的檔：`src/overlay.rs`、`src/ui.rs`、`src/app.rs`、`src/vim.rs`
  （兩條 `desc`）、`src/tests/mouse.rs`、`scripts/pty_accept.py`、
  `scripts/pty_cases/marks_list.py`、`scripts/pty_cases/sheets_list.py`。
- 不改畫面：列的內容、游標反白、footer、標題都沒有新樣式，所以不新增 pty 案
  例，只擴充既有兩個。
- 依賴方向不變：`overlay → ui`（取用新的矩形函式），`ui` 不依賴 `overlay`，
  `overlay` 不依賴 `app`。

## 非範圍

- hover、清單內拖曳、右／中鍵、滾輪的位置語意（滾輪仍只移動游標）。
- 一覽類（按鍵綁定一覽、公式速查）的點擊捲動或點擊選列。
- 覆蓋內搜尋、數字前綴、清單游標持久化。
- 把命中查詢搬去 `ui`，或把整套滑鼠模型搬進 `overlay`。
- 開票：本次未開，設計與實作同日落地（2026-11-25）。

## 驗收

- `./scripts/check.sh` 綠（fmt、clippy `-D warnings`、1,509 個 bin 測試、
  15 個 CLI 測試、`scripts/*_test.py`）。
- 兩個 pty 案例綠，含新增的點擊步驟：
  `marks_list.py`（22 個檢查）、`sheets_list.py`（24 個檢查）。

## 後記（落地，2026-11-25）

- `ui::overlay_content_rect` 是內容區的唯一推導，`draw_overlay` 與
  `overlay::layout` 都用它；`Geometry::content` 存那個矩形（螢幕座標），
  `draw_to` 不用改簽名。
- `Overlay::handle_click` 與私有的 `set_cursor`；`app` 的覆蓋分支多一個
  `Down(Left)`，並把 `handle_overlay_key` 的 Jump 收尾抽成
  `apply_overlay_outcome`，鍵盤與點擊共用（先關後跳不變）。
- 兩條目錄 `desc` 與 `handle_mouse` 的 doc comment 照 §6／Consequences 改。
- 測試：`ui::tests::overlay_content_rect_is_the_drawn_content_area`、
  `overlay::tests::geometry_carries_the_drawn_content_rect`、三個
  `click_*`（移動＋啟動、忽略矩陣、捲動偏移），以及 `src/tests/mouse.rs`
  的三個清單點擊案例（書籤、工作表、忽略＋`:set mouse off`）。
- pty：`Session.click(column, row)`（0 基、內部轉 1 基 SGR）；兩個既有案例
  各加點擊步驟，沒有開新案例。
- 沒有新依賴、沒有新 `AppState` 欄位、沒有新 `Spec` 欄位、畫面一格未改。
