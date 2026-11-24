# 寫出管線：另存接上存檔接縫

Status: accepted（2026-11-24 定案；由 `/grill-with-docs` 的兩輪問答收斂；對
2026-11-23 架構檢視候選 3「Print recovery 另存 through the 存檔 seam」的回答；
spec 見 #205。修訂 ADR-0042 §2、§4、§6 與其非範圍。）

## 背景

`:w` 的寫出序列與清除政策，在 ADR-0042 已經收成一段：`SavePlan::execute`
（`src/save.rs:220`）依序寫檔 → 清新目標的暫存檔 → `record_write` → 清舊目標的
暫存檔，清除失敗不翻轉結果（ADR-0042 §2）。復原另存是第二條寫出：
`io::apply_recovery` 的 `SaveAs`（`src/io.rs:840`）寫檔 → 刪來源暫存檔 → `app`
安裝新文件（`src/app.rs:5192`）→ 用 `clear_autosave_at` 清目標的暫存檔。兩份序列、
三種清除政策：

| 路徑 | 清除者 | 失敗時 |
|---|---|---|
| `:w` 新目標 | `execute` | 狀態列加註＋log |
| `:w` 舊目標 | `execute` | 只 log |
| 另存目標 | `app` | 只 log，狀態列不加註 |
| 另存來源（原始主檔的暫存檔） | `io` | 整次另存失敗（檔案已寫出） |

`io::apply_recovery` 的另一個變體 `Discard` 早已是死碼：`d` 丟棄走的是 `app` 的
`apply_admitted_now`，io 的分支只剩 `#[allow(dead_code)]` 與介面測試。

架構檢視候選 3 的三個支點，對照 HEAD 只剩一個成立：

- **「settle（自動暫存時鐘、清除、狀態）搬進接縫」**：清除已在寫出序列裡；時鐘在
  `install_document`（`src/app.rs:4209`）已有一份（另存成功＝換文件）；文案自
  ADR-0052 起歸 `status`；時鐘與工作階段記憶屬 `app`（ADR-0040 §1、ADR-0042 §6）。
- **「九個清除點收成一個」**：九處只有三處是寫出後清除（`execute` 的兩次＋另存的
  目標），其餘六處是文件生命週期（undo／redo 回到乾淨、`:q`、`:q!`、強制換文件、
  丟棄）。寫出耦合的清除其實是四處、三種政策，見上表。
- **「`Saved` 帶它已經知道的路徑」**：`Saved.target` 已經有；`app` 唯一仍在推導的
  是 log 行裡的暫存檔路徑（`src/app.rs:156` 呼叫 `io::autosave_path_for`）。

另存不能直接做成 `SavePlan` 的變體：

- 它寫的是暫存檔載入的活頁簿，不是目前的 `Document`；
- 目標由輸入列給定，沒有 `SaveRequest` 的解析，也沒有內容世代；
- 沒有揭露序列（ADR-0042 的非範圍當初正是這樣排除它）；
- 硬走 `prepare` 會讓 CSV 另存多出第二段揭露，而揭露文案是「再 :w 確認」——在
  modal 裡按 Enter 不是 `:w`。

真正要修的是：寫出的順序與清除政策只能有一份，另存是它的第二個 adapter，不是
第三份抄寫。

## Decisions

### 1. 寫出值是接縫的第二個 adapter

`save.rs` 新增 `WriteJob`，擁有一次寫出的目標、writer、舊目標與 resolved convention：

- `WriteJob::for_path(target, previous_target, sheet, convention, encoding)
  -> Result<WriteJob, SaveRefusal>`：ADR-0042 §4 的第 2–3 步整段搬進來——格式拒絕
  （`NotSaveTarget`）→ `++enc` 適用拒絕（`EncodingNotApplicableCsv`）→ 把編碼折進
  convention → 建 `Writer`。
- `write(&self, workbook: &Workbook) -> Result<Written, IoError>`：
  `io::save_workbook_with` → 清新目標的暫存檔（失敗成事實）。主檔失敗即 `Err`，
  不發生任何清除。
- `finish(self, written: Written) -> Saved`：舊目標不同才清它的暫存檔（失敗成事實）。
- `Written { target, convention, autosave_clear_failed: Option<(PathBuf, String)> }`。

`SavePlan` 改成 `{ job: WriteJob, revision: u64 }`；`prepare` 只留目標解析、`for_path`、
揭露與內容世代。`execute(document)` = `write` → `document.record_write` → `finish`，
`record_write` 仍夾在兩次清除之間（ADR-0042 §2 的不變量不變）。另存是第二個 adapter：
`write` → `install_document(Install::saved_as)` → `finish`。差別只在「結算」是
`record_write` 還是安裝一份新文件；這是 adapter 的內容，不是接縫的特例。
`WriteKind` 仍由 `save` 從 `Writer` 映射（`document` 不 import `io`，ADR-0040 §2）。

### 2. 清除失敗只有一種政策：寫成功就是成功

四處寫出耦合的清除都走 `write`／`finish`，失敗只回報事實：

- `:w`：新目標失敗上狀態列＋log，舊目標失敗只 log（#153、ADR-0042 §2，不變）。
- 另存：來源與目標的失敗都寫 log；狀態列在任一失敗時加註
  `（暫存檔清除失敗）`。來源那個尤其要看得到——原始主檔沒被動過，留著的暫存檔會
  讓下次開主檔再問一次還原；但目標檔已經寫出，所以這是加註，不是失敗。

狀態列的取捨留在呼叫端（ADR-0052）：`save` 只回事實。

### 3. `Saved` 帶暫存檔路徑

`autosave_clear_failed` 與 `previous_cleanup_failed` 都改成
`Option<(PathBuf, String)>`，路徑是**暫存檔本身**。`io` 拆出
`clear_autosave_at(&autosave)`（`clear_autosave` 的實作），`save` 用它與
`io::autosave_path_for` 記錄事實；`app` 的 log 行不再重推。

### 4. 另存的 adapter 順序

1. `WriteJob::for_path(target, Some(original), 0, WriteConvention::default(), None)`；
   拒絕 → `另存失敗：<status::save_refusal>`，留在輸入列。
2. `io::load_workbook(&autosave)`（失敗 → `另存失敗：<LoadError>`；不寫任何檔）。
3. `job.write(&workbook)`（失敗 → `另存失敗：<IoError>`；不換文件、不刪檔）。
4. `install_document(Install::saved_as(workbook, baseline, written.convention, target))`。
5. `job.finish(written)` → 狀態列 `已另存 <路徑>`，必要時加註。

與今天的差別只有順序：目標的暫存檔從「安裝後」提前到「寫檔後」（與 `:w` 相同）；
來源的暫存檔從 `io` 內部「寫檔後立刻」延到「安裝後」。兩者都只在寫出成功之後。

### 5. 另存新文件的寫出慣例一律預設

`Install::saved_as` 的 convention 一律 `WriteConvention::default()`。今天的「非 CSV
沿用目前文件的慣例」是把一份無關文件的識別帶進新文件（ADR-0040），而另存是新檔案，
pending 階段又還沒載入主檔，沒有可靠的來源慣例。CSV 目標本來就是預設；xlsx 目標的
慣例只在之後 `:w <csv>` 才看得出來。

### 6. `io::apply_recovery`／`RecoveryChoice`／`RecoveryError` 退休

- `Recover` 就是 `load_workbook(&autosave)`，`app` 直接呼叫；
- `Discard` 已是死碼（真正在用的是 `apply_admitted_now`）；
- `SaveAs` 隨 §1、§4 消失。

「還原三選」留在 UI／詞彙層（GLOSSARY〈還原三選〉〈另存〉），不再有 io 型別；
`io` 的復原面只剩 `check_recovery`、暫存檔路徑與檔案函式。

### 7. 行為凍結與刻意的變更

凍結：另存的預填、`-1`／`-2` 空位、手動指定的既有路徑可覆寫、Esc 回 modal、失敗
留在輸入列並保留文字、成功後 `已另存` 與乾淨基準、modal 期間暫停自動暫存、
`:wq` 只在 `Wrote` 離開、揭露的兩段式與文案、`:w` 的狀態列其餘文字。

刻意變更只有兩處：

- 來源暫存檔清不掉：從「整次另存失敗」變成「成功＋加註」（§2）。
- 另存新文件的寫出慣例：一律預設（§5）。

## Considered Options

- **另存做成 `SavePlan` 變體，`prepare`／`execute` 吃非 `Document` 的來源**（檢視
  原案）：拒絕。沒有目標解析、揭露與內容世代；CSV 另存會在 modal 內多一段
  「再 :w 確認」；plan 對另存沒有決策可承载，只剩一個殼。
- **只修政策漂移、不抽寫出值**：拒絕。序列與政策仍是兩份，下一個寫出點再抄一次。
- **settle（時鐘、清除、狀態）搬進接縫**：拒絕。清除已在寫出序列；時鐘與工作階段
  記憶屬 `app`（ADR-0040 §1、ADR-0042 §6）；句子屬 `status`（ADR-0052）。
- **把九個清除點收成一個**：拒絕。六處是文件生命週期（undo／redo、`:q`、`:q!`、
  強制換文件、丟棄），不是寫出順序；收進去等於讓存檔接縫認識 undo 與 `:q`。
- **讓另存保留硬失敗**：拒絕。目標檔已寫出卻報失敗，重試只是再寫一次同一個檔；
  與 #153 的政策相反。
- **另存 CSV 加揭露**：拒絕（非範圍）。modal 是救援路徑；「再 :w 確認」與兩段
  Enter 都不合。
- **`Saved` 只帶原因、由 `app` 重推路徑**：拒絕（§3，小）。
- **另存非 CSV 沿用目前文件慣例**：拒絕（§5）。
- **保留 `apply_recovery` 當薄包裝**：拒絕。單臂 match 加兩個死變體。

## Consequences

- `save.rs` 新增 `WriteJob`／`Written`；`SavePlan` 改存 `WriteJob`；`execute` 的
  行為不變（`Saved` 的失敗事實改帶路徑）。
- `app`：`exec_save` 介面不變；`settle_save` 的 log 行改收路徑；`confirm_save_as`
  改走 §4；`recover_pending` 改 `load_workbook`。
- `io.rs`：少 `apply_recovery`／`RecoveryChoice`／`RecoveryError` 與四條介面測試；
  多一個私有的 `clear_autosave_at`。
- 只有 §7 的兩處行為變更；其餘畫面與文字凍結。
- 寫出順序與清除政策第一次只有一個擁有者：下一個寫出點（匯出、其他格式）接
  `WriteJob`，不必再抄 `execute`。

## 非範圍

- 其他架構檢視候選（1、2 已落地；4、5、6 未開）。
- 自動暫存生命週期的其他六個清除點（undo／redo、`:q`、`:q!`、強制換文件、丟棄）。
- CSV 另存的揭露：已知不一致（`:w foo.csv` 兩段揭露，另存沒有），另票處理。
- `:w` 的揭露序列、文案與 100 欄預算。
- 新的存檔格式、匯出、`++enc` 以外的選項。
- 效能。

## 驗收（實作票）

- `./scripts/check.sh` 綠。
- `save.rs::tests`：`for_path` 的格式拒絕先於 `++enc` 適用拒絕；`write` → `finish`
  序列；`record_write` 在兩次清除之間；清除失敗的部分成功與 `Saved` 的路徑事實。
- `src/tests/recovery.rs`：六個既有另存案例不改，新增一條來源暫存檔清不掉的加註
  案例。
- `src/tests/document.rs` 不改；`:w` 的既有整句斷言不改。
- `grep -r apply_recovery src` 為零；`io.rs` 不再有 `RecoveryChoice`。
- 不做 pty：畫面沒變（唯一的新文字是清除失敗的加註，與 `:w` 的後綴同形）。

## 修訂（落地，#205，2026-11-24）

三件實作時的事實，設計不變：

- `io::save_workbook` 失去最後一個 production 呼叫端（另存改走寫出值），只剩
  `src/tests/document.rs` 的行為契約在用，因此只編進測試建置。
- `IoError::Read` 隨 `apply_recovery` 的 `Discard` 分支一起刪除（唯一使用者），
  `io` 的 `IoError` 只剩寫出。
- §7 的「刻意變更只有兩處」沒有另外列出兩個文字變化，兩者都是 §2／§3 更具體
  規定的結果：另存的**目標**暫存檔清不掉現在也在狀態列加註（原本只 log；§2
  的「任一失敗加註」），另存的格式拒絕改走 `status::save_refusal`，因此訊息
  帶上路徑（§3 第一步）。

存檔／另存的 ack 搬進 `status`（`saved`／`saved_as`）：兩處共用同一個加註且
帶著 `Saved` 的事實，符合 ADR-0052 §2 的搬遷判準（見其 #205 修訂）。
