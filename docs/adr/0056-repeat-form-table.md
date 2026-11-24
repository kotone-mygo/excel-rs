# 重複形式：一張動作表、一條記錄規則

Status: accepted（2026-11-24 定案；由 `/grill-with-docs` 的八題問答收斂；對
2026-11-23 架構檢視候選 6「Make 重播 part of the command」的回答。同日落地，
未開票；落地的事實見 §後記。修訂 ADR-0017 的「記錄點」與 §Consequences 第一條，
重播語意不變。）

## 背景

`.` 重播的對象是 `app::Repeat`（`src/app.rs:342-396`，17 個變體）。今天它由
三張互不相識的表拼起來：形式在每個記錄點手寫，記錄點散在 21 處——19 次
`AppState::remember`（`src/app.rs:1535`）加 2 次 `remember_repeat`
（`src/app.rs:2171`、`2195`）：

- `dispatch_normal_action`（`src/app.rs:4784`）6 個 arm 手記（合併、取消合併、
  加寬／收窄欄、加高／降低列）；
- `apply_second_key`（`src/app.rs:4879`）7 個 arm 手記（`g=`、`ri`／`ro`／`rd`、
  `ci`／`co`／`cd`）；
- `:merge`／`:unmerge`（`src/app.rs:2227`、`2241`）各一次；
- `cut`／`paste`（`src/app.rs:1885`、`2341`）命令本體自己記（尺寸只有它知道）；
- `confirm_edit`／`confirm_range_edit`（`src/app.rs:3572`、`3742`）落格後記；
- `exec_style`（`src/app.rs:2114`）兩次 `remember_repeat`（no-op 也記，
  ADR-0048／0049），重播時靠 `record: bool` 關掉。

架構檢視寫「13 個 arm 加兩個自記命令與第二個 helper」；13 只算到按鍵層，實際
記錄事件是 21。

漏記是靜默的：新命令忘了記錄，編譯過、48 條 `.` 測試也過（測試全走鍵盤→
畫面／查詢，沒有人讀 `Repeat`），`.` 只會重播上一個命令。同一個 repo 對
「動作要不要吃 count」已經解過一次：`count_use` 是動作表的一筆答案，match
沒有 `_` arm，新動作不回答就編不過（#134；`.scratch/134-prefix` 明說窮舉靠
編譯器、沒有額外測試）。重複缺的正是這一層。

三個事實決定答案不能照檢視的字面（把重複塞進同一個 `Command` 值）：

1. **重複是命令的屬性，不是效果函式的屬性。** `widen_col`／`narrow_col` 共用
   `adjust_col_width`（`src/app.rs:2591`）；`g=`／`:g=`／重播共用
   `autofit_columns`／`apply_autofit_widths`（`src/app.rs:2622`、`2718`）。
   `>` 與 `<` 的效果函式相同、形式不同；`g=` 記而 `:g=` 不記
   （`src/tests/layout.rs:1432`）。
2. **形式只能在執行前算，不能在效果裡補。** 重播記的是「要求的尺寸」：貼上記
   `size.unwrap_or((clip.rows, clip.cols))`（目標尺寸，不是驗證後的區域）；剪下
   記剪貼簿尺寸（選取正好是一整塊合併時收成 1×1）；`g=` 記擴張前的欄數。這些
   都由 `&AppState` 的純查詢得到，不需要執行命令。
3. **重播不重新記錄**（ADR-0017；`range_edit_repeat_clamps_to_grid_edge`、
   `dot_replays_recorded_region_with_current_clipboard` 釘住）。記錄因此只能
   發生在入口，不能塞進命令本體或提交接縫。

`NormalAction`（`src/vim.rs:47`）是 `Copy` 的鍵義，翻譯層純、不累積狀態
（`.scratch/28-numeric-prefix/exploration.md`）；`Repeat` 的 payload 卻是動態
的：整格編輯文字（`EditRepeat`）、色碼字串、選取尺寸。兩者合併會把編輯器與
選取拉進翻譯層。

命名也到了要收的地步：三個「Repeat」——`prefix::CountUse::Repeat`（走 N 次）、
`vim::NormalAction::Repeat`（`.` 鍵）、`app::Repeat`（重播的對象）；以及
`Repeat::Fill`（填色）與 `NormalAction::FillSelection`／`:fill`（填滿）撞名，
而 `GLOSSARY.md` 的〈填色〉〈填滿〉本來就是兩件事。

ADR-0052 與 ADR-0054 兩次把候選 6 列進非範圍；候選 4（提交回報，ADR-0054）與
5（reader 表，ADR-0055）已落地，`commit` 的形狀剛定下來。

## Decisions

### 1. 每個動作回答「它的重複形式」

`impl NormalAction` 與 `impl SecondKeyAction` 各加一個方法：

```rust
fn repeat_form(&self, state: &AppState) -> Option<Repeat>
```

兩者都是窮盡 match、沒有 `_` arm，強度與 `count_use` 相同（impl 住 `app`，
見 §4）。dispatch 在執行前算一次（`let form = action.and_then(|a|
a.repeat_form(self));`），執行時把落地的 [`Commit`] 收進一個區域變數（不提交
的路徑不動它），尾端一次交給 §2 的規則。

`None` 是明確答案，不是沒答：`NormalAction::Repeat`（`.`）回 `None`（重播
不記）；進入 Insert 的五個動作回 `None`（變更在確認時才落地，§3）；填滿
（`FillSelection`）回 `None`（ADR-0043：`.` 只在 Normal，填滿需要 Visual）；
移動、模式、`y`、undo／redo、`W`、切表、跳書籤都回 `None`。

17 個形式的 payload 都由狀態查詢得到（`Edit`／`RangeEdit` 在確認時組、
`FillColour`／`FontColour` 來自命令列參數）：

| 形式 | 來源 |
|---|---|
| `Cut { rows, cols }` | 選取足跡；正好是一整塊合併時 1×1（`copy_bounds` 收成錨點；實作時比對合併矩形即可，不要為算形式再複製一次儲存格） |
| `Paste { region_rows, region_cols }` | Normal 是剪貼簿尺寸、Visual 是選取尺寸（不是驗證後的區域） |
| `Merge { rows, cols }`／`Unmerge { rows, cols }` | 選取足跡（擴張吸收前；ADR-0038） |
| `WidenCol`／`NarrowCol`／`TallerRow`／`ShorterRow` | 無 payload |
| `Autofit { cols }` | `autofit_target_bounds` 的擴張前欄數 |
| `InsertRow { side }`／`InsertCol { side }` | 第二鍵的側 |
| `DeleteRow`／`DeleteCol` | 無 payload |
| `Edit(..)`／`RangeEdit { .. }` | 確認路徑自己組（§3）：編輯器最終文字、來源位址、確認鍵移動、插入側 |
| `FillColour { spec }`／`FontColour { spec }` | 命令列參數（§6 正名） |

### 2. 一條記錄規則

```rust
fn record(&mut self, repeat: Option<Repeat>, commit: Commit) {
    let Some(repeat) = repeat else { return };
    if commit.pushed || repeat.records_when_noop() {
        self.repeat = Some(repeat);
    }
}
```

`Repeat::records_when_noop` 是窮盡 match、沒有 `_` arm；只有 `FillColour`／
`FontColour` 回 `true`（ADR-0048／0049 的「no-op 也記」）。`remember` 與
`remember_repeat` 刪除；`exec_style` 的 `record: bool` 刪除。

既有邊界原樣保留：`record` 只看 `Commit`，分不出「成功但沒變」與「失敗」，
所以失敗的樣式命令今天也會記錄（`remember_repeat` 不看 `commit` 的結果）——
本輪凍結。要分出失敗事實得讓接縫回報失敗，屬另一張票。

### 3. 記錄點收成七個

| 入口 | 形式來源 |
|---|---|
| `dispatch_normal_action` 尾端 | `NormalAction::repeat_form` |
| `apply_second_key` 尾端 | `SecondKeyAction::repeat_form` |
| `exec_merge`／`exec_unmerge` | 選取／游標矩形（命令自己組） |
| `exec_command` 的 `:bg`／`:fg` | `StyleKind::repeat`；`exec_style` 回 `Option<Commit>`（`None`＝沒嘗試，空提交＝成功 no-op 也照記） |
| `confirm_edit`／`confirm_range_edit` | `Edit`／`RangeEdit`（命令自己組） |

`cut`／`paste` 不再自己記錄：它們的形式在 §1 的表。重播的 17 個 arm
（`repeat_last`，`src/app.rs:3111`）沒有一個呼叫 `record`，所以「重播不重新
記錄」由結構保證，不再靠旗標。

### 4. `Repeat` 留在 `NormalAction` 旁邊

`Repeat` 不折進 `NormalAction`：型別仍住 `app.rs`、仍 `Clone + PartialEq`，
`NormalAction` 維持 `Copy`，翻譯層維持純。`repeat_form` 的 impl 寫在 `app` 是
刻意的——它要 `&AppState`，而 `vim.rs` 不依賴 `app`。

### 5. `count_use` 仍是自己的答案

不引入檢視草圖的 `Command { action, repeat, count_use }`。count 是鍵的軸
（`NormalAction` 只有 3 個動作吃 count；`:merge`／`:unmerge` 可重播卻沒有
count），合成一列會讓 33 個不變更或不可重播的 arm 重抄同一格 count 分類。
兩題兩答（`count_use` 住 `vim`、`repeat_form` 住 `app`，因為後者要
`&AppState`），不硬湊成一個 struct。

### 6. 正名

- `NormalAction::Repeat` → `RepeatLast`（它是 `.` 鍵，不是重播的對象）。
- `prefix::CountUse::Repeat` → `Times`（走 N 次，與重播無關）。
- `Repeat::Fill`／`Repeat::Font` → `FillColour`／`FontColour`（對上 `GLOSSARY`
  的〈填色〉〈字色〉，也讓 `FillSelection`／`:fill` 的填滿不再撞名）。

型別名 `Repeat` 與欄位 `repeat` 不變（`GLOSSARY` 的〈重複〉）。正名只動程式碼
識別字，不動使用者可見文字，不動 ADR-0048／0049 的決策（它們寫的
`Repeat::Fill`／`Font` 就是改名後的 `FillColour`／`FontColour`）。

### 7. 行為凍結

可重播的命令集合不增不減（17 個形式）；`N.` 仍等於 `.`；`.` 仍只在 Normal、
需 Vim 開啟；Visual 仍忽略；undo／redo 不清暫存器也不記；no-op 與失敗規則
不變（含樣式的例外）；換文件仍清暫存器；41 個 `NormalAction` 的按鍵不變。

## 行為變更

空清單。對外狀態文字、log、undo 標籤、`.` 的可重播集合、no-op 的安靜全部與
今日相同。新增的保證只在建置期：新的 `NormalAction`／`SecondKeyAction` 沒有
`repeat_form` 的一列就編不過；新的 `Repeat` 形式沒有 `records_when_noop` 的一列
也編不過。

## 測試

- 48 條 `.` 測試、66 次按鍵、約 1,470 行：斷言一字不改（只有兩行註解跟著 §6
  正名），它們是行為契約，重排記錄點不該讓任何一條動。
  `all_sixteen_commands_go_through_commit`
  （`src/tests/history.rs:543`）也不改。
- 不新增表驅動測試：窮盡性由無 `_` arm 的編譯器釘住（同 ADR-0055 對
  `Format::reader` 的立場），內容由既有 48 條釘住。樣式的「no-op 也記」由
  `a_noop_bg_still_becomes_the_replay_command`、
  `a_noop_fg_still_becomes_the_replay_command`、
  `clearing_without_font_colour_is_a_successful_noop_that_replays` 釘住。
- 驗收：`./scripts/check.sh` 綠；畫面文字不變，不做 pty。

## Considered Options

- **接縫帶入：`commit(label, report, repeat, f)`**：拒絕。(a) 重播走同一條
  命令→接縫，接縫記錄就等於重播也記，與 ADR-0017 及兩條釘住的測試衝突；要
  守住就得把 `record` 旗標穿過命令，正好是這一輪要刪的東西。(b) 形式是命令的
  屬性：`>`／`<`、`g=`／`:g=` 共用效果函式，形式仍得從按鍵層穿兩層進來。
  (c) 18 個提交點有 7 個不可重播（凍結、工作表四命令、填滿），多數是 `None`，
  規則變成「提交要不要記」而不是「命令可不可重播」。
- **命令回傳 `Landed { commit, repeat }`（`#[must_use]`）**：次佳，拒絕。
  payload 在命令落地處算最省，也保證每個命令回答；但 16 個公開命令簽名與
  `all_sixteen_commands_go_through_commit` 要改，而 `>`／`<`、`g=`／`:g=` 仍得
  在按鍵層組形式，記錄點沒比 §3 少，還要多一個 shuttle 型別。
- **把 payload 折進 `NormalAction`**：拒絕。`NormalAction` 是 `Copy` 的鍵義、
  翻譯層純；payload 有編輯器文字與色碼字串，選取／剪貼簿尺寸也不是按鍵層知道
  的事。`.` 鍵本身不是變更（形式 `None`），折進去會把「鍵」與「變更」混成一個
  enum。
- **一個 `Command { action, repeat, count_use }` 值**：拒絕。理由同 §5：count 與
  repeat 是兩個軸，且形式需要 `&AppState`，翻譯層給不出來。
- **只加表驅動測試、記錄點不動**：拒絕。測試釘不住「少一個記錄呼叫」——沒有
  呼叫就沒有可測的東西（ADR-0055 對 `_` 臂用過同一個理由）。
- **重播也更新暫存器**（讓接縫記錄、刪掉「重播不記」）：拒絕（本輪）。payload
  是結果推導的，重播夾取後再記會讓 `.` 的尺寸漂移；兩條測試與 ADR-0017 的
  語意要一起改；Vim 的 redo buffer 也不被 `.` 改寫。

## Consequences

- 新命令的成本：可重播者加一個 `Repeat` variant、一個 `repeat_form` arm、一個
  `repeat_last` arm（三處編譯器都會要）；不可重播的變更仍要在 `repeat_form`
  答 `None`（編譯器會要）。「忘記記錄」從靜默變成編譯錯誤，與 `count_use`
  同一個強度。
- 21 個記錄事件收成 7 個 `record` 呼叫；`remember`、`remember_repeat`、
  `exec_style` 的 `record: bool` 刪除；`Repeat::records_when_noop` 成為樣式
  例外唯一的住處。
- `repeat_last` 的 17 臂不變；重播不記錄由結構保證。
- 正名讓三個「Repeat」與兩個「Fill」在程式碼裡分開；`count_use` 的文件列舉
  （`CODING_STANDARDS.md` §Numeric prefix 的 `Repeat`）已改成 `Times`。
- 文件：本 ADR；ADR-0017 的 Status 加註「記錄點由 ADR-0056 修訂」；ADR-0048／
  0049 不改（只換識別字）。`docs/agents/module-map.md` 的「A normal-mode
  command」與「A `:` command」兩列、`CODING_STANDARDS.md` §Numeric prefix 的
  count 規則旁，都已同步。`GLOSSARY.md` 不動：〈重複〉已定義，正名只是讓
  〈重複〉已定義，正名只是讓識別字對上〈填色〉〈字色〉。
- 落地：同日完成，未開票；§後記記錄落地的事實。

## 非範圍

- `N.` 重播 N 次（ADR-0017 已拒絕；等變更本身支援 count）。
- 新的可重播命令（填滿、工作表操作、凍結）與「重播更新暫存器」。
- 把 `Repeat` 搬出 `app.rs`、抽 `change.rs`。
- 候選 1（覆蓋模組）、2（狀態接縫）、3（復原另存）。
- 開票，以及 `./scripts/check.sh` 以外的驗收（pty 等）。

## 後記（落地，2026-11-24）

- `8ee99c7`：`Repeat::records_when_noop`、`NormalAction::repeat_form` 與
  `SecondKeyAction::repeat_form`（兩者無 `_` arm）、`AppState::record`；dispatch
  與第二鍵改成「先算形式、執行後記錄」，13 個 arm 的 `remember` 刪除；`cut`／
  `paste` 不再自記，`:merge`／`:unmerge`、兩條確認路徑與 `:bg`／`:fg` 改走
  `record`；`remember`／`remember_repeat`／`exec_style` 的 `record: bool` 刪除。
- 正名：`NormalAction::RepeatLast`、`CountUse::Times`、`Repeat::FillColour`／
  `FontColour`；`Repeat` 型別仍住 `app.rs`，`NormalAction` 仍 `Copy`。
- 實作修正（設計不變）：`exec_style` 回 `Option<Commit>` 而不是 `Commit`——入口
  要分得出「沒嘗試」（裸命令、解析失敗、目標全為覆蓋格）與「嘗試了但 no-op」；
  前者不記、後者記，§3 的列因此寫成 `exec_command` 的 `:bg`／`:fg`。
- 後續整理（`445da97`）：`clip_rect` 讓 `copy_bounds` 與 `cut_form_size` 共用合
  併收斂規則；dispatch／第二鍵的 `Commit` 累加器與 §1 的寫法對齊；重複的
  `apply_second_key` doc 行移除。
- 測試：48 條 `.`（含兩條「重播不重新記錄」與三條樣式 no-op）斷言不改、全綠
  （只有兩行註解跟著正名）；`./scripts/check.sh` 綠（1,483 個 bin 測試、15 個
  CLI 測試、scripts 自測）；畫面文字不變，未跑 pty。
- 文件同步：`docs/agents/module-map.md` 的兩列、`CODING_STANDARDS.md`
  §Numeric prefix（`Times` 與新規則）；ADR-0017 的 Status 加註「記錄點由本 ADR
  修訂」。
