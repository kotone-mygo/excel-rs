# 存檔計畫：判定與寫出的接縫

Status: accepted（2026-11-17 定案；由 `/grill-with-docs` 對 2026-11-16 架構檢視
候選 04 的三輪、十七題問答收斂；spec 見 #191、實作見 #192。修訂 ADR-0040 §3
「寫出前的拒絕與揭露序列不在這裡」與 ADR-0037 的組合位置；兩者的政策都不變。）

## 背景

`:w` 的「這次能不能寫、要不要先揭露、寫完結算什麼」散在四個地方，而且同一條路徑
對同一個目標給出好幾次答案：

- `exec_command` 的 `:w` 分支先解析 `[++enc=] [路徑]`、跑 `save_target_error`
  （`src/app.rs:154`）、再跑 `take_save_disclosure`（`src/app.rs:4224`），最後才
  `save()` 或 `save_to()`。
- `save_to`（`src/app.rs:3853`）把同一個目標再驗一次，才組 `SaveOptions` 進
  `io::save_workbook_and_clear_autosave`（`src/io.rs:591`），回來後
  `document.record_write`（`src/document.rs:349`）、重設自動暫存節奏、清舊目標
  暫存檔、寫狀態列。
- writer 不守存檔格式：`io::save_workbook_with`（`src/io.rs:255`）只問
  `is_csv(path)`，其餘一律 `save_xlsx`；crate 內公開的 `io::save_workbook` 今天
  真的可以把活頁簿寫進 `notes.txt`。
- 「這次會不會丟東西」與「丟東西的八句文案」綁在同一個函式
  （`csv_loss_disclosure`，`src/app.rs:114`）。

兩個後果：

- **順序靠註解**：「被拒的存檔不得吃揭露」只在 `exec_command` 先驗再揭露時成立。
  `AppState::save()`（`src/app.rs:3836`）直接進 `save_to`、**跳過**揭露——今天只有
  一個生產呼叫與三個測試呼叫，但它是個現成的旁路。
- **同一件事多份答案**：「這個目標是不是 CSV」在 `:w` 一條路上被推四次（驗證、
  `save_to`、`take_save_disclosure`、`io` 分派），外加 `record_write` 的
  `WriteKind`。

架構檢視的兩處說法順帶修正，記在這裡免得下一個人再查一次。①「驗證四次」不是
同一條路徑的次數：`:w` 落盤驗兩次（`src/app.rs:4309`、`3854`），`:new`／啟動缺檔
與復原另存各一次（`src/admission.rs:125`、`src/app.rs:4980`）；ADR-0040 已記過
同一件事。②「CSV 損失為警告算一次、為位元組再算一次」不成立：`csv_bytes` 不判斷
損失，唯一算損失的是 `csv_loss_disclosure`；真正的糾結是那個函式把判定與文案綁在
一起、而且住在 app。

## Decisions

### 1. 判定與寫出分成兩段，都在 `src/save.rs`

- `SaveRequest { target: Option<PathBuf>, encoding: Option<FileEncoding> }`；`None`
  代表文件的存檔目標，沒有就是 `NoTarget`。內容世代（`AppState::content_revision`）
  是 `prepare` 的參數，不是 request 的語意。
- `SavePlan::prepare(&mut Document, SaveRequest, content_revision) -> Prepared`：
  - `Prepared::Refused(SaveRefusal)`：`NoTarget`、`NotSaveTarget(PathBuf)`、
    `EncodingNotApplicableCsv`。句子由 app 組。
  - `Prepared::Disclosed(SaveDisclosure)`：`Source(SourceDisclosure)`（xlsx 目標，
    三句）或 `Content(Loss)`（csv 目標，八句）。**不帶可執行的計畫。**
  - `Prepared::Ready(SavePlan)`：目標、writer、內容世代、舊目標。
- `Disclosed` 不帶計畫，是因為兩次 `:w` 之間內容可以變；帶回舊計畫等於讓第二次
  跳過重新判定。今天的使用者語意就是「再 :w 是一次新的判定」。

### 2. `execute` 擁有寫出、結算與清理

- 順序：`io::save_workbook_with` → `io::clear_autosave(target)` →
  `document.record_write` → 舊目標不同才 `io::clear_autosave(old)`。
- 主檔失敗即 `Err`，後面三步都不發生（與今天相同）。
- 清除失敗不翻轉結果：`Saved { target, autosave_clear_failed: Option<String>,
  previous_cleanup_failed: Option<(PathBuf, String)> }`；新目標的失敗上狀態列＋
  log，舊目標的失敗只寫 log（#153 的既有語意）。
- 不讓 app 編排的理由：`record_write` 必須夾在兩次清除之間，任何一個呼叫端漏掉
  就會造出「檔案存了但基準沒動」的狀態；`Ready` 只能由 `prepare` 產生，`execute`
  是唯一出口。

（2026-11-24 修訂：ADR-0053 把「寫檔 → 清新目標 → 清舊目標」抽成 `WriteJob`，
`execute` 與復原另存是它的兩個 adapter；`record_write` 仍在兩次清除之間，另存以
「安裝新文件」代替 `record_write`。`Saved` 的兩個失敗事實改帶暫存檔路徑。）

### 3. writer 是值，`io` 自己守存檔格式

- `io::Writer { Xlsx, Csv { sheet, convention } }` 定義在 `io`：依賴方向只有
  `save → io`，`io` 不 import `save`（Rust 編得過互相 import，但那是反的）。
- `io::save_workbook_with(workbook, path, writer)` 依值分派；`SaveOptions` 刪除。
- 非存檔格式回型別化拒絕（顯示 `SAVE_TARGET_REASON` ＋路徑）；`save_workbook`
  保留，改成由路徑建 writer（CSV 用 sheet 0、預設慣例）並拒絕非存檔格式。
- writer 的 `sheet` 不再 `or_else(first)`：`Document::sheet()` 保證索引合法
  （刪表 clamp、`select_sheet` 先驗；空簿 0 表明確寫空檔）。後備會把 bug 變成
  安靜的錯輸出，而它今天唯一可能觸發的情形本來就走 `None` 分支。
- `Document::record_write` 簽名不變：`WriteKind` 由 `save` 從 `Writer` 映射，
  `document` 不 import `io`（ADR-0040 §2 的依賴規則）。

### 4. `prepare` 的順序就是不變量

1. 解析目標（`None` → 文件目標；沒有 → `NoTarget`）。
2. 格式拒絕先於 `++enc` 適用拒絕（沿用 `save_target_error` 的順序）。
3. 建 `Writer`（`++enc` 折進 `Writer::Csv.convention`，BOM 與換行不動）。
4. 揭露：xlsx → `take_source_disclosure()`；csv → `claim_content_disclosure(revision)`
   之後才算 `Loss`。
5. 以上都沒攔下 → `Ready`。

「被拒不吃揭露」因此是 prepare 內部的第 2 步先於第 4 步，不是呼叫端要記得的順序。
CSV 沒有損失時仍然記下世代（今天的行為）：claim 發生在計算之前，內容一變才重新
計算。

（2026-11-24 修訂：ADR-0053 把第 2–3 步搬進 `WriteJob::for_path`；順序不變，另存
也走同一個建構規則。`prepare` 只留目標解析、揭露與內容世代。）

### 5. 文案留在邊緣

- `SaveRefusal`、`Loss`、`SourceDisclosure` 都是事實；三句重建文案與八句 CSV 文案
  住在 `status::source_disclosure`／`status::csv_loss`；`SaveDisclosure` 的
  envelope（`save_disclosure_message`）留在 `app`。狀態列、後綴與 log 行同樣留在
  呼叫端。（2026-11-24 修訂：本段原文是「文案留在 `app`」；#204／ADR-0052 之後
  句子歸 `status`，`save` 仍只回事實，`app` 仍負責 sink、後綴與 log。）
- `Loss` 保留計數（`formulas`／`other_sheets`／`merged`），不是八變體 enum：八句的
  順序與壓縮是 100 欄預算問題（ADR-0037），不是判定問題；計數也讓判定層測試能
  斷言 `formulas == 2`，不必黏文案。

### 6. 入口收斂

- 刪除：`AppState::save`（一個生產呼叫＋三個測試呼叫）、`AppState::save_to`、
  `save_target_error`、`take_save_disclosure`、`io::SaveOptions`、
  `io::SaveOutcome`、`io::save_workbook_and_clear_autosave`（三個測試搬遷）。
- `:w`／`:wq` 邊緣只剩 `exec_save(request) -> SaveEdge { Wrote, Warned, Refused }`；
  `:wq` 只在 `Wrote` 離開。
- 自動暫存時鐘、`autosave_failure_reason`、`autosave_unnamed_prompted` 的重設留在
  app，且只在 `Wrote` 後（ADR-0040 §1：時鐘與工作階段記憶不是文件識別）。
- `AppState::save()` 是旁路：它跳過揭露直接寫，並在 `record_write` 裡清掉來源事實。
  留著就是下一個靜默吞揭露的地方。

（2026-11-24 修訂：復原另存自 ADR-0053 起走同一個寫出值，但仍不經 `prepare`／
計畫；`:w` 的入口與 `SaveEdge` 不變。）

### 7. 行為凍結

- 兩段式揭露、被拒不吃揭露、失敗不動基準／目標／揭露、暫存檔清除失敗只加註、
  `:wq` 時機、狀態列文案逐字——全部不變。
- 唯一多出來的拒絕（writer 對非存檔格式）在 UI 上永遠先被 `prepare` 擋掉；使用者
  看不到差別。
- `src/tests/document.rs` 不動；`scripts/pty_cases/save_disclosure.py` 與
  `save_disclosure_degraded.py` 不改。

## Considered Options

- **`Document::save` 吸收整個計畫**：拒絕（重開 ADR-0040 §6）。I/O 進 `Document`，
  判定層測試就要暫存目錄。
- **純判定值，寫出與 `record_write` 留在 app**：拒絕。`record_write` 回到「呼叫端
  要記得」，正是這次要拿掉的東西。
- **維持 io 吃路徑、保留 `SaveOptions`**：拒絕。writer 選擇與格式守衛都還是路徑
  推導，同一件事仍有第二個答案。
- **保留 `save_workbook_and_clear_autosave`**：拒絕。兩個地方在編排「寫與清」，
  而結算必須夾在中間。
- **`Disclosed` 帶回 `SavePlan`，第二次 `:w` 直接寫**：拒絕。內容可能已經變了；
  「再 :w 確認」的語意是重新判定。
- **揭露直接回句子（`Disclosed(String)`）**：拒絕。判定層測試要黏文案，也與
  「文案留在邊緣」（ADR-0040 §4）衝突。
- **`Loss` 改成八變體 enum**：拒絕。等於把 100 欄的壓縮規則編進型別。
- **`Writer` 搬進 `document` 或 `encoding`**：拒絕。換不到東西，還讓識別模組背
  writer 分派的概念。
- **保留 `AppState::save()` 當薄包裝**：拒絕。`Result<(), String>` 表達不了「只
  揭露、沒寫」，留著就是旁路。

## Consequences

- 新增 `src/save.rs`；`src/io.rs`、`src/app.rs`、`src/main.rs`（`mod save`）修改；
  `src/document.rs` 不動。
- `io` 的公開面變成 `save_workbook`（路徑）＋ `save_workbook_with`（值）＋
  `clear_autosave`／`save_autosave`。
- 未來的存檔或匯出功能只學一個介面：`SaveRequest → Prepared → SavePlan::execute`。
- 測試：`src/save.rs::tests` 接手三個 clear-autosave 測試；`src/io.rs` 的
  `SaveOptions` 用法全改；`src/tests/cmdline.rs` 補 `:wq` 時機。

## 非範圍

- 復原「另存」（`io::apply_recovery`）進計畫：它寫完就安裝成新文件，結算走
  `Install::saved_as`，沒有揭露序列。
（2026-11-24 修訂：ADR-0053 讓另存接上 `WriteJob`，仍不進計畫；`io::apply_recovery`
隨之退休。）
- 自動暫存 tick 與其檔案命名（不是存檔）。
- `:new`／啟動缺檔的 admission（`admission::Refusal` 不動）。
- 新的存檔格式、匯出、`++enc` 以外的選項。
- 揭露的內容與文案（ADR-0037／0038 的八句與三句不改）。
- 效能。

## 驗收

- `./scripts/check.sh` 綠（fmt、clippy `-D warnings`、測試）。
- `src/save.rs::tests`：拒絕先於揭露、`++enc` 折疊與拒絕、兩種揭露互不消耗、
  `Disclosed` 之後才 `Ready`、損失事實、execute 序列、主檔失敗不動基準與新舊
  暫存檔、清除失敗仍結算；三個 clear-autosave 測試搬遷後等價。
- `src/io.rs::tests`：`Writer` 分派、非存檔格式拒絕。
- `src/tests/cmdline.rs`：`:wq` 在 `Warned`／`Refused` 不離開、在 `Wrote` 離開。
- `src/tests/document.rs` 不改且全綠（行為契約）。
- `./scripts/pty_accept.py --size 100x24 scripts/pty_cases/save_disclosure.py` 與
  `save_disclosure_degraded.py` 實跑通過。
