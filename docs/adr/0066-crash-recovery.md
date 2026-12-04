# 當機還原：待決、三選與另存輸入收進 `recovery`

Status: accepted（2026-12-04 定案；由 `/grill-with-docs` 三輪問答收斂，ADR 先
落地、實作另 commit。不改行為。渲染驗收：`./scripts/check_pty.sh` 全套一字不改
而過。）

## 背景

2026-12-04 的架構檢視候選 5：第四個輸入模式住在 orchestrator 裡。

`AppState.recovery` 是 `Option<RecoveryPending>`。`RecoveryPending` 帶著那次
開啟的計畫（`Admitted`、`EncodingChoice`、`Forced`）、`io::RecoveryInfo`、
上一次失敗的錯誤行與另存輸入（`Option<RecoverySaveAs>`）；七個 handler、型別、
五個 `is_some()` 守衛、進場分支與每幀投影都住在 `app.rs`（`survey.py lines`：
生產 5,633）。端到端是 `src/tests/recovery.rs`（1,308 行、34 個測試），全部要
真實 temp dir 與 `TestBackend`；沒有任何測試能直接建一個待決 state。

三條「必須同時成立」的事實只靠註解與呼叫順序：

- 只有 `Char('r')`／`Char('d')`／`Char('s')` 是選擇，有 Ctrl 或 Alt 的鍵不選，
  其餘一律吞掉；另存列開著時 r／d／s 是文字，只靠 `handle_recovery_key` 的
  早退保證。
- 錯誤行在下一次嘗試前清除——五處各自 `error = None`（r、d、s、Esc、Enter）。
- 另存列開著時，五個 `is_some()` 守衛（含 `render_frame` 的清除策略）與
  `draw_to` 的每幀投影都還要記得 modal 在。

`overlay.is_open()` 與 `recovery.is_some()` 的互斥也只靠建構順序：recovery 由
`apply_admitted` 設定，overlay 只由 `handle_key` 在守衛之後開啟；若兩者同時
成立，`ui::draw` 的 overlay 早退會把 modal 蓋掉。

ADR-0064 把四個模式收進 `input`，並在 Considered Options 明寫「把當機還原
modal 收進來：延後（候選 5）……等 #5 自己的 ADR」。ADR-0062／0063／0064／0065
是同一種「一份事實換一個擁有者」；這張是它的下一張。

## Decisions

### 1. `recovery` 是當機還原待決的唯一擁有者

新增 `src/recovery.rs`。它擁有：待決的事實（那次開啟的 `Admitted`、
`EncodingChoice`、`io::RecoveryInfo`、`Forced`）、現在是哪個 phase、另存輸入的
文字與游標、上一次嘗試的錯誤行，以及每一次轉移（選擇、進入另存、確認、取消、
失敗）。

不擁有：進場判定（同路徑不查與 `io::check_recovery`，`app`）；三條效果序列
——載主檔／暫存檔、`WriteJob` 寫出、`install_document`、清暫存檔（`app`）；
狀態列與 log 文案（`app`／`status`）；modal 排版（`ui`）；`RecoveryInfo` 的
產生（`io`）；`input` 的四個模式。

依賴：`recovery → {admission, encoding, input, io, vim}`；不得 import `app`、
`ui`、`commit`、`save`、`document`、`load`、`status`，以
`recovery_has_no_forbidden_sibling_dependency` 的 `include_str!` 守門。它不是
leaf：`io` 提供事實型別與另存預填的命名，所以守門禁的是「排序列的模組」與
「把關方向」，不禁 `io` 本身。

### 2. 兩個型別：`Pending` 與 `Phase`

```rust
pub(crate) struct Pending {
    facts: Facts,
    phase: Phase,
    error: Option<String>,
}

pub(crate) struct Facts {
    pub(crate) admitted: Admitted,
    pub(crate) encoding: EncodingChoice,
    pub(crate) info: crate::io::RecoveryInfo,
    pub(crate) forced: crate::admission::Forced,
}

enum Phase {
    Choosing,
    Saving(SaveAs),
}

pub(crate) struct SaveAs {
    pub(crate) text: Vec<char>,
    pub(crate) cursor: usize,
}
```

- `Forced` 從 `app` 搬到 `admission`（准入事實，與 `Intent` 同住）；否則模組要
  import `app`，成 `recovery → app` 環。
- `Saving` 期間畫面照畫三選（它們只是變成文字），所以 phase 描述的是「現在吃
  什麼鍵」，不是「還剩哪些選擇」。
- `error` 在頂層：一次嘗試一個錯誤行，兩個 phase 共用；視圖仍把它畫在輸入列
  之後（今天的位置）。
- `SaveAs` 的形狀沿用（`Vec<char>` 與字元游標），編輯借
  `input::apply_text_edit`（自由函式，ADR-0064 §Consequences 明說另存輸入列與
  命令列共用它）。
- 詞彙：`Pending` 就是 glossary 的〈還原待決〉；`Phase` 是實作詞，不進
  glossary。

### 3. 介面：命令進、事實出

```rust
pub(crate) fn new(facts: Facts) -> Self;
pub(crate) fn key(&mut self, code: KeyCode, mods: KeyModifiers) -> Option<Decision>;
pub(crate) fn facts(&self) -> &Facts;
pub(crate) fn save_as(&self) -> Option<&SaveAs>;
pub(crate) fn error(&self) -> Option<&str>;
pub(crate) fn fail(&mut self, reason: String);

pub(crate) enum Decision {
    Recover,
    Discard,
    SaveAs(PathBuf),
}
```

- 吞鍵政策進模組：只認無 Ctrl／Alt 的 r／d／s；`Saving` 期間走
  `translate_commandline`（Enter → 確認、Esc → 回 `Choosing` 並丟預填與錯誤
  行），r／d／s 是文字；其餘鍵吞掉，不離開主迴圈、不改模式。
- 每一次嘗試（r、d、s、Enter、Esc）經同一個進入點先清錯誤行；純編輯不清，
  與今天相同。
- `s` 的預填在按鍵當下用 `io::recovered_path_for` 算（維持「每次 `s` 重新
  預填」）；`io` 只提供事實與命名，模組不排序列。
- 確認的文字 `trim` 後成 `PathBuf`；空字串照今天交給 `WriteJob` 拒絕，模組不
  先驗。
- `app` 收到 `Decision` 後自己複製事實、跑效果；成功後 `self.recovery = None`，
  失敗呼叫 `fail(reason)`——原因句子由 `app` 組、log 由 `app` 寫。

### 4. `app` 保留效果、進場與守衛

- 三條序列逐字不動：`r` 載暫存＋主檔基準＋`Install::recovered`；`d`
  `apply_admitted_now` 成功後才 `clear_target_autosave`；`s` `WriteJob::for_path`
  → 載暫存 → `write` → `install_document` → `finish`。
- `recovery_source_disclosure`、`clear_target_autosave`、狀態列字串、`ERROR`
  log 行與 `install_document` 的 `Forced::Yes` 清理都留 `app`。
- 進場判定留 `apply_admitted`：`same_target` 是文件事實、`check_recovery` 是
  io 事實，都不是 modal 狀態；模組從「已決定要提示」開始。
- 五個守衛仍讀 `self.recovery.is_some()`；`draw_to` 仍每幀投影一次。

### 5. `ui` 仍只排版

`RecoveryView`／`RecoverySaveAsView` 留在 `ui`，`app` 每幀把 `Pending` 投影成
它；`ui` 不 import `recovery`（照 `ui_has_no_overlay_dependency` 的前例）。
`format_autosave_time` 仍在 `ui`。

### 6. 測試面

`recovery.rs` 的 inline 測試蓋轉移與不變式，不需要終端或檔案：r／d／s 的
`Decision`、Ctrl／Alt 不選、未知鍵吞掉、`Saving` 期間 r／d／s 是文字、
Enter → `SaveAs(PathBuf)`（含 `trim`）、Esc 回 `Choosing` 並丟預填與錯誤行、
每次嘗試先清錯誤行、失敗保留錯誤行與文字、緩衝的字元／Backspace／左右、預填
命名（用不存在的路徑即可，`recovered_path_for` 的探測回 false）、`fail` 之後
三選仍可用。

`src/tests/recovery.rs` 的 34 個測試一字不改：沒有任何測試提到
`RecoveryPending`／`RecoverySaveAs` 或私有欄位，純搬移不會讓它們編譯失敗，它
們是 parity 契約。`src/tests/document.rs` 的六條安裝入口、`io` 的六個
`check_recovery_*` 與 `ui` 的 formatter 測試都不動。

### 7. 互斥前提

`overlay.is_open()` 與 `recovery.is_some()` 由建構順序互斥（recovery 只由
`apply_admitted` 設定，overlay 只由 `handle_key` 在 recovery 守衛之後開啟）；
若兩者同時成立，`ui::draw` 的 overlay 早退會把 modal 蓋掉。這不是模組能保證的
事，寫在這裡而不是測試裡。

## 行為變更

無。這是重構：按鍵、畫面、狀態列、log、檔案格式都不變；任何可見差異都是
bug。驗收：`./scripts/check.sh` 綠，`./scripts/check_pty.sh` 全套一字不改而過
（`autosave_crash_recovery.py`、`autosave_corrupt_main.py`、
`autosave_csv_recovery.py`）。

## Considered Options

- **收進 `input::Input` 當第五個 mode**：拒絕。payload 是准入與檔案事實，
  `input → {admission, encoding, io}` 會破 ADR-0064 §7 的
  `app → input → {editor, vim, model}` 與守門測試；而且 modal 的鍵路由要 io
  與安裝接縫，本來就得回 `app`，集中優先序只省一行的守衛。
- **coordinator（模組擁有效果序列，`app` 以 `Effects` 供裝）**：拒絕。模組是
  `AppState` 的欄位，效果要 `&mut self`；序列住在模組就得 `take` 再裝回，或塞
  一個 trait 物件。repo 的接縫是 enum 與函式表（`command::Request`、
  `PendingEdit`），沒有 trait-object 先例。
- **只搬 `save_as`／`error`（phase bag）**：拒絕。五處「先清錯誤行」與
  `save_as.is_some()` 的路由不動，換到的只是私有的欄位。
- **`Decision` 帶事實**：拒絕。失敗時事實要放回，等於兩份狀態；getter 複製的
  路徑今天就在複製。
- **模組吃 `&mut AppState`**：拒絕。成環，且 `Option<Pending>` 的借用讓「模組
  還在自己身體裡」不成立。
- **進場判定收進模組**：拒絕。`same_target` 是文件事實、`check_recovery` 是
  io 事實，收進去要讓模組認識 `document`。
- **抽共用 `text_edit` leaf**：延後。方向正確（命令列與另存列是同一份字元緩衝
  事實），但與這次的擁有權無關，且剛落地的 `input` 要再動一次；另開候選。
- **`ui` 直接 import `recovery`**：拒絕。`ui` 不 import `overlay`，modal 的文
  案由 `app` 一次投影，這個不對稱沒有理由。

## Consequences

- 新增 `src/recovery.rs`（生產約 150–250 行，測試另計）；`app.rs` 的生產行下降
  約 110–130 行——搬走的是狀態機，三條效果序列、守衛與每幀投影原樣留著
  （`survey.py lines`：今日 5,633）。
- 刪除：`app` 的 `RecoveryPending`／`RecoverySaveAs`、`handle_recovery_key` 的
  match、`begin_save_as`、`handle_save_as_key`、`fail_recovery` 的狀態部分、
  五處 `error = None`；`Forced` 從 `app` 搬到 `admission`。
- 不變：`io::{check_recovery, RecoveryInfo, recovered_path_for, clear_autosave}`、
  `ui::{RecoveryView, draw_recovery, format_autosave_time}`、`WriteJob` 的順序、
  狀態列與 log 字串、`install_document` 的六條入口、`document.rs` 的安裝契約。
- 新成本：第四個選擇＝`Decision` variant、`key` 的一個分支與 `app` 的一條
  效果；守門測試一條。
- 文件：`GLOSSARY.md` 新增〈還原待決〉；`docs/agents/module-map.md` 新增
  `recovery.rs` 一列、依賴邊、守門名與「新增一個還原選擇」的登記處；
  `CODING_STANDARDS.md` 新增當機還原一節。
- ADR-0064 的排除條文留尾節註記；ADR-0019 的還原段落不改（行為沒有變）、
  ADR-0051「recovery 不是覆蓋」與 ADR-0053 的 `WriteJob` 順序都不變。
- 不在範圍：`Mode` 的位置（ADR-0064 §6）、`text_edit` 的抽取、`overlay`／
  `input`／`command` 的介面。

## 未涵蓋

- 命令列與另存列共用的字元緩衝（`text_edit` leaf／`Buffer`）另開候選。
- `Mode` 的家（leaf `mode.rs`）仍是 ADR-0064 §6 的延後項。
- ADR-0029 的 `apply_recovery`／`RecoveryError` 文字已被 ADR-0053 的程式取代，
  文字殘留另案清理。
- 進場判定（同路徑不查）仍是 `app` 的事實。
- 另存輸入列沒有貼上（modal 期間貼上一律吞掉，
  `the_modal_swallows_keys_mouse_and_paste_and_pauses_the_timer` 釘住）；這輪
  仍是凍結行為。

## 後記（落地，2026-12-04）

- 新增 `src/recovery.rs`（`survey.py lines`：prod 184、test 168）：`Pending`、
  `Facts`、`Phase`、`SaveAs`、`Decision`、六個公開方法與 10 條模組測試（轉移、
  吞鍵、錯誤行、預填命名、依賴守門）。
- `app.rs` prod 5,633 → 5,511（−122）；`admission.rs` 136 → 156（`Forced`
  搬入）。刪 `RecoveryPending`／`RecoverySaveAs`、`app::Forced`、
  `begin_save_as`、`handle_save_as_key` 與五處 `error = None`；
  `confirm_save_as` 改收模組 trim 過的 `PathBuf`。
- 模組落在〈Consequences〉估計的下半（prod 184，估計 150–250）：吞鍵、預填與
  錯誤行合計十幾行；搬走的是欄位與轉移，效果與投影原樣留在 `app`。
- 測試：`src/tests/recovery.rs` 34 條一字不改；`document.rs` 的六條安裝入口、
  `io` 的 `check_recovery_*`、`ui` 的 formatter 都不動。`./scripts/check.sh`
  綠（1,671 條測試、71 條 scripts 自測）；`./scripts/check_pty.sh` 全套
  32 個案例、678 個檢查一字不改而過。
