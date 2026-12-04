# 輸入狀態：模式與其資料收進 `input`

Status: accepted（2026-12-04 定案；由 `/grill-with-docs` 的兩輪問答收斂，ADR 先
落地、實作另 commit。修訂 ADR-0014 的 `Option<Editor>` 擁有者、ADR-0015 的
`Session` 延後與 ADR-0051 的開啟前快照條文；不改行為。渲染驗收：
`./scripts/check_pty.sh` 全套一字不改而過。）

## 背景

2026-12-04 的架構檢視候選 3：一個輸入狀態機散在各自可空的欄位裡。

`AppState` 有 35 個私有欄位（`survey.py fields`），其中八個是輸入狀態：
`mode`、`editor`、`range_edit`、`anchor`、`paste_unconfirmed`、`cmd_buffer`、
`cmd_cursor`、`cmdline_bounds`。`app.rs` 的 6,060 生產行（`survey.py lines`）
裡，`mode` 有 22 處賦值：18 處直接賦值、4 處在提交閉包裡。

三條「必須同時成立」的事實只靠欄位註解與三個 `debug_assert!`：

- Insert ⇔ 有編輯器（三處斷言，其餘靠建構與丟棄路徑的紀律）。
- Visual ⇒ 有錨點；但錨點在範圍編輯期間仍然存活（取消要回到 Visual），所以
  那不是單純的「模式攜帶什麼」。
- 範圍編輯 ⇒ Insert、命令列緩衝 ⇒ CommandLine／Search、`cmdline_bounds` ⇒
  只有從 Visual 進命令列時才有值；三者都沒有斷言。

teardown 不對稱是同一個缺陷的證據：`install_document` 清六個（五個欄位加
`mode`）、`cancel_edit` 清兩個、`restore` 只設 `mode`——而 `restore` 之所以
安全，是因為 Insert 與命令列進不了 undo／redo，沒有任何測試或斷言寫下這個
前提。`Mode` 有五個變體，整個 crate 卻只有兩個 `match` 讀它，其餘四十餘處是
相等比較；`Mode` 住在 `vim`，但 Vim 關閉時模式照樣存在（vim-off 的 `Enter`
進 Insert）。

這不是行為錯誤：使用者看到的路徑都經過既有入口，狀態是對的。摩擦在每次
調整 Insert 或命令列語意時浮現——要記住哪些欄位一起清、哪兩個模式共用緩衝、
錨點什麼時候可以留；漏掉一項不會有編譯錯誤。ADR-0062／0063 是同一種
「一份事實換一個擁有者」的前例。

## Decisions

### 1. `input` 是輸入狀態的唯一擁有者

新增 `src/input.rs`，`pub(crate) struct Input`；`AppState` 的八個欄位換成
`input: Input`。`Input` 擁有：目前是哪個模式、該模式攜帶的資料，以及每一次
模式轉移（進入、確認、取消、退選取、換文件重設）。每個模式的不變式由型別
保證，不再有欄位註解。

不擁有：格游標、選取（由游標與錨點推導）、`follow`、數字前綴、視窗、搜尋
查詢與高亮、剪貼簿、重複暫存器、書籤、狀態訊息、當機還原 modal、覆蓋層、
活頁簿與文件。模式不是檔案內容，也不進 undo 快照（ADR-0013）。

### 2. 一個模式一個 variant，payload 跟著模式走

```rust
pub(crate) struct Input { state: State }

enum State {
    Normal,
    Insert(Insert),
    Visual(Visual),
    CmdLine(CmdLine),
}

struct Insert {
    editor: Editor,
    range: Option<RangeInsert>,
    paste: bool,
}
struct RangeInsert { block: RangeBlock, anchor: (usize, usize) }
struct Visual { anchor: (usize, usize) }
struct CmdLine {
    kind: CmdKind,
    buffer: Vec<char>,
    cursor: usize,
    bounds: Option<MergeRect>,
}
enum CmdKind { Command, Search }
```

- `state` 私有：`app` 不能 match 它、也不能整個替換，只能經方法。
- `Mode` 仍是無 payload 的標籤，`Input::mode()` 投影出它。
- `CommandLine` 與 `Search` 共用一個 variant：兩者的緩衝、游標與按鍵語義相同
  （`Mode::is_cmd_input`），差別只在 `CmdKind` 與執行路徑。
- `RangeBlock` 從 `app` 搬進 `input`（`pub(crate)` 欄位與 `rows`／`cols`）；
  它是範圍編輯的資料，不是 `app` 的型別。
- 範圍編輯的 `Insert` 帶著原始錨點：取消要原樣回到 `Visual`，而 `RangeBlock`
  是合併擴張後的足跡，重建不回原始選取。
- `is_visual()` 從「模式是 Visual 且錨點存在」變成「variant 是 Visual」；
  `Insert ⇔ 有編輯器`、`range ⇒ Insert`、`緩衝 ⇒ CmdLine` 都由建構子保證。
  三個 `debug_assert!` 與五條欄位註解刪除。

### 3. 介面：命令進、事實出

`Input` 擁有轉移，但不呼叫提交接縫：

- 查詢：`mode()`、`editor()`（渲染與測試的唯讀參照）、`range()`、`anchor()`、
  `is_visual()`、`paste_pending()`、`cmd_buffer()`、`cmd_cursor()`、
  `cmd_text()`、`take_cmd_bounds()`。
- 進入 Insert：`enter_insert(text, at_end)`（`i`／`a`／`s` 共用，`s` 傳空
  字串）、`enter_insert_blank()`（貼上續段，保留 `paste`）、
  `enter_range_insert(block, anchor, text, at_end)`。
- 編輯：`apply_insert(action, layout) -> Option<ApplyOutcome>` 與
  `insert_char(ch) -> Option<Result<(), RejectReason>>` 轉給編輯器；
  `note_pasted_char()` 標記貼上工作階段。命令列／搜尋的純編輯走
  `apply_cmdline_edit(action) -> bool`，`Confirm`／`Cancel`／`ToggleCase`
  留在 `app`（它們要活頁簿、Vim 開關與搜尋狀態）。
- 結束：`pending_edit() -> Option<PendingEdit>` 交出待落格的事實
  （`Single { text }` 或 `Range { block, inserted, insert_before }`）；`app`
  在提交接縫前讀它、落格成功（或 no-op）後呼叫 `finish_edit()`；失敗時
  編輯器、範圍與錨點原狀保留（貼上旗標與今日一樣在確認開始時清，見
  `clear_paste()`）。這是 ADR-0014 的兩段式確認：確認必須在接縫前讀到文字，
  卻只能在成功後結束工作階段。`cancel_edit()` 丟棄並在範圍編輯時回到
  `Visual { anchor }`；命令列結束是 `finish_cmd()`（執行與取消都收起狀態）。
- 其他：`leave_visual()`（冪等；不在 Visual 時不作用）、`reset_to_normal()`
  （結束任何輸入工作階段；undo／redo、換表與各收尾共用）、`remap_anchor()`
  （結構平移把錨點映到新座標）、
  `Input::default()`（換文件重設）。

`app` 保留：提交接縫、游標移動、`follow`、狀態訊息、重複記錄、文件重設的
其餘欄位。落格失敗時活頁簿回滾，編輯器、範圍與錨點保留，與今日相同。

### 4. 一個 teardown

換文件時 `install_document` 設定 `self.input = Input::default()`；六個換文件
入口仍共用這一個安裝點（ADR-0019）。`cancel_edit`／`finish_cmd`／
`reset_to_normal` 各自只碰自己的 variant，不再有「清哪幾個欄位」的清單。

### 5. 覆蓋層不再快照模式與錨點

`Overlay::Before` 原本存 `{ mode, cursor, anchor }`，關閉時還原。覆蓋開著時
所有輸入都歸覆蓋（鍵盤、滑鼠、貼上，recovery 更早在前面攔下），沒有任何
路徑會改模式、格游標或錨點；還原因此是 no-op。模式與錨點住進 `Input` 之後，
覆蓋層也沒有安全的方式「還原模式」——那需要一個不該存在的任意 setter。

決定：刪 `Before` 與 `restore_overlay`；`Overlay::open(kind, mode, list_len,
initial_cursor)` 只收當下模式做 `Spec::open_in` 閘門，不保存；`Outcome` 保留
`{ Closed, Jump { index } }`，`app` 收到 `Jump` 直接跳。ADR-0051 §1 的快照
條文由本 ADR 修訂。

### 6. `Mode` 留在 `vim`

`Mode` 是標籤詞彙，不是狀態。搬進 `input` 會成環：`input` 持有 `Editor`，
`editor` 用 `vim::InsertAction`，而 `translate_normal` 要 `Mode`，於是
`input → editor → vim → input`。另開 leaf `mode.rs` 才是誠實的家（模式不是
Vim 的概念，Vim 關閉時模式照樣存在），但那是純位置移動，與這次的擁有權無關；
本 ADR 只把它記為後續候選，`vim` 仍是標籤與翻譯的家。

### 7. 依賴方向與測試面

- 依賴：`app → input → {editor, vim, model}`；`ui` 不 import `input`
  （`RenderState` 仍由 `app` 投影）；`input` 不得 import `app`／`ui`，以
  `include_str!` 守門（`input_has_no_sibling_dependency`，照
  `editor_has_no_sibling_dependency`）。
- 測試面：`input.rs` 的單元測試是轉移、不變式與 teardown 的接縫，不需要
  終端或活頁簿；harness 與全套行為測試原樣是 parity 契約。
  `AppState::mode()`／`editor()`／`cmdline_text()`／`cmdline_cursor()`／
  `selection()` 簽名不變、改委派；不新增觀察查詢（`range()` 與
  `paste_pending()` 由模組測試直接釘住）。
- `insert_owns_an_editor_and_every_exit_drops_it` 保留：它驗的是行為（每個
  出口都回到沒有編輯器的狀態），不是欄位斷言。

## 行為變更

無。這是重構：按鍵、畫面、狀態列、檔案格式都不變；任何可見差異都是 bug。
`./scripts/check_pty.sh` 全套一字不改而過是驗收。

## Considered Options

- **封裝 struct（`mode` 加一堆私有 `Option`），只補轉移方法**：拒絕。編譯器
  仍允許 `Normal` 帶著編輯器；買到的是隱私，不是不變式。
- **只留一個 teardown、不搬狀態**：拒絕。22 個寫入點與三條不對稱的清單還在，
  測試仍要整個 `AppState`；刪掉模組後複雜度立刻長回來。
- **`Mode` 搬進 `input`**：拒絕（見 §6，成環）。**另開 leaf `mode.rs`**：延後；
  方向正確，但與擁有權無關，另開小票。
- **編輯器擁有模式**：拒絕。ADR-0014 明說編輯器不知道模式；Insert 只是它的
  宿主，模式切換仍在上層。
- **覆蓋層存整個 session 的快照**：拒絕。快照是 no-op，還要 `Editor: Clone`
  與「關閉時換狀態」的排序，為零行為付代價。
- **把當機還原 modal 收進來**：延後（候選 5）。它是第四個輸入模式，但沒有
  `Mode` variant、有巢狀輸入與檔案副作用；介面不為它預留變體，等 #5 自己的
  ADR。
- **把數字前綴收進來**：拒絕。`NumericPrefix` 是 Normal／Visual 共用、跨模式
  的待定按鍵累加器，已有自己的模組與兩個接縫（`CODING_STANDARDS.md`
  § Numeric prefix）；它不是模式攜帶的資料。
- **命令列緩衝留在 `app`、只搬模式與編輯器**：拒絕。`CommandLine`／`Search`
  會變成兩個空 variant，緩衝仍靠註解維持；同一個缺陷只是縮小。
- **搜尋查詢、剪貼簿、重複暫存器、`follow` 一起收**：拒絕。它們跨模式存活
  （搜尋查詢在離開 `/` 後仍是 `n` 的依據；剪貼簿跨 Visual／Normal；`follow`
  是檢視狀態），收進來會讓 session 變成第二個 `AppState`。
- **範圍編輯矩形改用 `model::MergeRect`**：拒絕。兩者同形，但 `MergeRect` 是
  合併區域（`crosses_freeze`、`union`、`anchor` 都是合併語意），拿它當範圍
  編輯目標會讓 `PendingEdit::Range { block: MergeRect }` 讀起來像一次合併；
  兩個型別各自的名字比省下四行更有價值。

## Consequences

- 刪除：`AppState` 的八個輸入欄位、三個 `debug_assert!`、五條欄位註解、
  `app` 版的 `RangeBlock` 與 `start_insert`／`enter_insert_blank`／
  `enter_cmd_input`／`insert_cmd_char`／`apply_text_edit`（轉移與純編輯移入
  `input`，`apply_text_edit` 仍供當機還原的另存輸入列共用）、
  `overlay::Before`、`restore_overlay`。
- `AppState` 仍持有 `input: Input`，欄位數由 35 降到 28；`app.rs` 的生產行數
  下降，新模組約 300–400 行（測試另計）。
- `RenderState` 形狀不變；`ui`、`vim`、`editor` 的介面不變；`overlay` 的
  `open`／`Outcome` 改簽名，模組內測試同步。
- 文件：`GLOSSARY.md` 新增〈模式〉；`docs/agents/module-map.md` 新增
  `input.rs` 一列、依賴邊與「新增一個模式」的登記處；`CODING_STANDARDS.md`
  新增輸入狀態一節並改寫 § Overlay 的快照句。
- ADR-0014 的「`AppState` 持有 `Option<Editor>`」、ADR-0015 的 `Session` 延後、
  ADR-0051 §1 的快照條文各留修訂註記。ADR-0013 的「`AppState` 只剩工作階段
  狀態」與 ADR-0040 的「`Document` 不擁有模式／游標／編輯器」仍然成立，不改。
- 不在範圍：`Mode` 的位置（§6）、當機還原 modal（候選 5）、全域輸入優先序
  （`handle_key` 的 11 步鏈與 ADR-0050／0044 的 Esc、前綴排序不動）。

## 後續（ADR-0066）

2026-12-04：當機還原 modal 沒有收進 `input`，而是自己一個 `recovery` 模組
（ADR-0066）。它的待決事實是准入與檔案事實（`Admitted`、`EncodingChoice`、
`io::RecoveryInfo`、`Forced`），收進來會讓 `input` import `admission`／`io`，
破 §7 的 `app → input → {editor, vim, model}`；`Input` 的八個欄位、四個
variant、`apply_text_edit` 與所有轉移不變。上面的「延後（候選 5）……等 #5 自己
的 ADR」由此結案，原決策保留為歷史記錄。
