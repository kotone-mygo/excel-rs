# 文件：一份文件的識別收進 `Document`

Status: accepted（2026-11-16 定案；由 `/grill-with-docs` 的十四題設計問答收斂；
架構檢視 `target/architecture-review-20261116-140222.html` 第一候選；實作見
#182（子票 #183–#186）。取代 ADR-0013「日後抽換」與 ADR-0019「仍不抽 `Document`」的延後段。）

## 背景

ADR-0013 把 `Document` 延後：「等未接線的工作表命令或 autosave 真的需要一個
獨立擁有者時再抽」。ADR-0019 的 #152 段真的去對過這個條件，結論是「autosave
需要讀文件狀態、寫暫存檔，不需要擁有文件」。所以延後條件不是尚未成立，而是**被
檢驗過並判定不成立**——它量的是「誰需要擁有權」，而實際的摩擦是「誰重複了規則」。

今天的數字（2026-11-16）：

- 12 個與當前文件相關的欄位（`workbook`、`sheet`、`file_path`、`save_rebuild_warning`、
  `csv_save_warning_pending`、`write_convention`、`saved_content`、`unsaved`、
  `last_autosave_tick`、`autosave_failure_reason`、`autosave_unnamed_prompted`、
  `recovery`）；其中 8 個搬進 `Document`，自動暫存三欄與 `recovery` 留下。
- 換文件接縫 `replace_document_with_baseline`（`src/app.rs:3991–4029`）有 24 個
  語句、重設 25 個欄位；接縫之外另有 30 行直接寫同批欄位。
- 六個安裝者：五個 `replace_document*` 呼叫點（`src/app.rs:4105`、`4113`、
  `4124`、`4895`、`5038`）＋ `AppState::new` 的內建字面值（`969–1027`）。
- 「寫出成功後才清暫存檔」重複在七個政策點、九個呼叫，其中六個呼叫是同一條
  「`forced` 才清被丟棄文件」的規則。
- 兩個一次性揭露由九行直接寫入散在六個方法（設定 `4107`、`4260`、`4903`；
  清除 `3891`、`3893`、`4002`、`4005`、`4384`、`4385`）。`:q!` 那兩行是死碼：
  `handle_key` 回 `true` 之後 `src/main.rs:267` 直接 `break`，行程就結束了，它只
  被測試看得到。
- 消耗順序只靠三段註解撐著，而其中一段（`src/app.rs:3887–3890`「只在各自的目標
  寫成功後消耗」）對 xlsx 不是事實：`.take()` 在 `4263` 就消耗了，比寫出早一步。

架構檢視的兩處說法順帶修正，記在這裡免得下一個人再查一次：#152 段**有**回頭
看延後條件（ADR-0019 #152）；把「驗證四次」理解成同一條路徑的次數也是錯的——
真正落盤的 `:w` 驗兩次（`4338`、`3865`），只顯示警告的那次驗一次。

## Decisions

### 1. `Document` 擁有什麼

- **擁有**：活頁簿、作用中工作表、存檔目標、寫出慣例、未存檔基準（`FileContent`）
  與由它推導的髒快取，以及兩種存檔揭露。
- **不擁有**：自動暫存三欄、`RecoveryPending`、任何工作階段或 UI 狀態（模式、
  游標、選取、視窗、undo／redo、編輯器、剪貼簿、搜尋）。
- 理由：`last_autosave_tick: SystemTime` 是時鐘，`autosave_*` 是「這份文件提示過／
  失敗過」的工作階段記憶——搬進去等於讓文件懂 I/O 排程。`RecoveryPending` 存在於
  文件之前：第一幀就要畫 modal，那時還沒有文件。`sheet` 之所以進來，是因為它是
  `workbook.sheets` 的索引，索引與集合分屬兩個型別就沒有人維持
  `sheet < sheets.len()`（今天的 `4010` 只是手動維持）。
- 這條切線讓 glossary 的**文件**從「活頁簿＋存檔目標」長成「活頁簿、存檔目標、
  寫出慣例，以及上次寫出時的檔案內容」。

### 2. 兩個接縫，一個新入口

- `Document::install` 是唯一建構子（欄位私有、沒有其他可改識別的入口）。
- `AppState::install_document(install, forced)` 是唯一安裝者：換上新的 `Document`，
  重設屬於舊文件的工作階段狀態，並在 `forced` 時清掉被丟棄文件的暫存檔。六個
  安裝者（含 `AppState::new`）都走它。
- 那六個「`forced` 才清被丟棄文件」的呼叫因此收成 `install_document` 一處。另外
  兩條規則各自只留一個呼叫點：覆蓋掉的目標（丟棄與另存，`4935`／`5046`）與存檔後
  的舊目標（`3904`）。
- `Install` 是私有列舉加四個具名建構子：`opened(workbook, path, convention, notice)`、
  `blank(path)`、`recovered(workbook, baseline, convention, path, notice)`、
  `saved_as(workbook, baseline, convention, path)`。呼叫端只描述事實，不填選項
  欄位；「基準預設是活頁簿自身的投影、寫出慣例預設是 UTF-8／無 BOM／LF」留在
  建構子裡。
- `document` 不依賴 `load`：`Install` 收的是扁平事實，不是 `load::Loaded`。否則
  ADR-0029 的來源合約一改（見候選「來源能力」），`Document` 會跟著被拖下水。

### 3. 寫出的認領，不是寫出

- `Document::record_write(target, convention, kind)` 收「寫出成功之後」的一次性
  認領：更新基準與存檔目標、CSV 時把這次的寫出慣例變成文件的慣例、把內容的
  揭露結算到剛寫出的內容世代。結算不是「清掉已兌現的揭露」：同一份內容換
  另一個 csv 目標或再寫一次都保持安靜（US4）。
- 寫出前的拒絕與揭露序列**不在這裡**：那是架構檢視的下一個候選「存檔計畫」
  （目標＋慣例＋作用中工作表＋損失 → 拒絕或一次有序的寫出）。`Document::save`
  不做 I/O，否則「存檔計畫可以在沒有暫存目錄的情況下測試」這個唯一優勢就沒了。
- （2026-11-17 修訂）那個候選已經落地：拒絕與揭露序列住在 `save::SavePlan`
  （ADR-0042）。`prepare` 判拒絕與揭露，`execute` 寫出、`record_write`、清暫存檔；
  `Document` 仍不做 I/O，本節其餘不變。

### 4. 揭露有兩種，作用域不同

- **來源的事實**（重建會丟掉讀取器沒帶進來的東西）屬於文件：每份文件揭露一次，
  版本由載入定案，不從存檔目標推導（ADR-0037／#169 的既有決定）。
- **內容的事實**（CSV 只寫作用中工作表、公式變值、不保留合併）屬於內容：以
  `content_revision` 為鍵，內容一變就重新計算。只改合併也算內容變了：合併是
  檔案內容卻不在陳舊集裡，提交接縫的空差分分支另外比對一次合併。工作表切換
  不換內容世代，所以不重新揭露（#182 接受的殘留）。今天的
  `csv_save_warning_pending` 是一個旗標，`:w a.csv` 只警告不寫之後再改內容，
  第二次 `:w` 會直接寫出從未被揭露的損失——這是一個會說謊的揭露。
- 寫出成功後把已揭露的世代**結算**到剛寫出的世代，不是清成「未揭露」：同一份
  內容換任何 csv 目標、或第三個 `:w` 都保持安靜（US4）。
- **文案留在邊緣**：狀態列那幾句（100 欄內、八種 CSV 組合）由 app／ui 產生，
  `Document` 只存事實。
  （2026-11-24 修訂：那幾句現在住在 `src/status.rs`，見 #204／ADR-0052。本節的
  原則不變——判定層回事實、不回句子；「邊緣」由 `app` 換成 `status`。）
- 順帶清掉兩件事：`src/app.rs:3887–3890` 的註解改成實際行為；`:q!` 的兩行死碼與
  只看得到它的測試斷言刪除。

### 5. 存取面：護欄擋識別，不擋格子

- `workbook()` 與 `workbook_mut()` 都給：`AppState` 有 193 個 production 方法，
  大量直接讀寫活頁簿，只給 `&Workbook` 等於要重寫全部。
- 識別欄位（基準、存檔目標、寫出慣例）沒有 setter，只由 `install` 與
  `record_write` 改。揭露同樣沒有 setter：顯示時經
  `take_source_disclosure`／`claim_content_disclosure` 消耗或認領，成功寫出後
  由 `record_write` 結算，沒有第三條改動揭露的路徑（顯示期的消耗是必要的）。
- 整本替換走 `Document::replace_workbook(workbook)`，內部刷新髒快取；undo／redo／
  失敗回滾（`src/app.rs:2750–2762`）用它，而不是 `*workbook_mut() = …` 加一句
  「別忘了刷新」。
- `is_dirty()` 在 `Document` 上；`refresh_dirty()` 對外只剩 commit 接縫的兩個
  呼叫點（`src/app.rs:2674`、`2695`）。`is_dirty()` 每幀被讀（`5477`），所以保留
  髒快取，不改成每幀重算投影。
- 「活頁簿只由 install 換」今天就不成立（undo 早就整本換），也無害：換簿是很大的
  編輯，識別不變、`is_dirty()` 仍由比對得出。

### 6. 為什麼是型別，不是接縫

Rust 的私有欄位只在**模組**邊界成立。`Document` 若定義在 `src/app.rs`，同一個
檔案的其餘 5,500 行照樣能寫 `self.document.workbook = …`，護欄是假的。放進
`src/document.rs` 之後，`AppState` 只能透過方法改識別——這是抽型別唯一買得到、
而「收成三個私有方法」買不到的東西。

## Considered Options

- **不抽，只在 `AppState` 上收成 `install`／`save`／`autosave` 三個私有方法**：
  拒絕。欄位還在同一個 impl 裡，下一個存檔功能照樣寫得出一行 `self.workbook = …`；
  重複會再長回來，只是長得更整齊。
- **`Document` 定義在 `src/app.rs`**：拒絕。同模組私有欄位不是護欄。
- **`Document::save` 吸收「存檔計畫」**：拒絕。寫出前的拒絕與揭露序列要能在沒有
  暫存目錄的情況下測試；把 I/O 塞進 `Document` 會讓那個測試需要檔案。
- **`Install::opened(&load::Loaded, path)`**：拒絕。把 `document` 綁在讀取器的
  輸出型別上，下一個候選（來源能力）換型別就得跨模組改。
- **全收（連自動暫存節奏與 `RecoveryPending`）**：拒絕。時鐘與 modal 待決狀態
  不是文件的識別。
- **揭露依完整路徑記**：拒絕。`:w a.csv` 之後 `:w b.csv` 會再警告一次，是噪音；
  路徑不是損失的來源。
- **`workbook_mut()` 回傳 drop guard 自動刷新髒快取**：拒絕。省兩個呼叫點，代價是
  不能再把 `&mut Workbook` 傳進需要它的函式。
- **`:take()` 式的揭露消耗搬到寫出成功之後**：拒絕。xlsx 的語意是「第一次 `:w`
  只警告、不寫」，消耗發生在揭露時是對的；錯的是註解。

## Consequences

- `AppState` 掉六個欄位與兩個揭露；換文件從「24 語句的手寫清單」變成「
  `install_document` 一次換上 `Document` ＋ 重設工作階段」。
- 刪除：`replace_document_with_baseline`、`replace_document` 與它的 31 行清單、
  `refresh_unsaved`（搬成 `Document` 私有）、`clear_replaced_autosave`、`:q!` 的
  兩行死碼與其測試斷言。`source_disclosure_for` 仍以副檔名判定，生產者要等「來源能力」
  落地才換（`Document` 的持有方式不變）。
- 使用者可見的改變都來自內容鍵：同一份內容（含換 csv 目標或重複 `:w`）只
  揭露一次；內容一變（含只改合併）損失會再說一次。其餘行為凍結，包含狀態列
  文案、`:e!`／`:new!` 的暫存檔清理、當機還原三選。
- 自動暫存三欄仍在 `AppState`，但「換文件起算」只有 `install_document` 一個入口。
- 提交接縫（ADR-0013）不動：它仍然只依賴 `model`，只多了「向 `Document` 拿髒
  狀態」這一步。
- 未來新增存檔功能（例如「另存成 csv」或「匯出」）只需要學一個介面：
  `Document::record_write` 與 `Install` 的四個建構子。

## 非範圍

- 「選取足跡」與「來源能力」兩個候選（同一次架構檢視 #2、#3）。
- 「存檔計畫」候選（#4）：寫出前的拒絕、揭露序列與 writer 驗證（已於 2026-11-17
  落地，見 ADR-0042）。
- 自動暫存的所有權（tick、失敗重報、未命名提示留在 `AppState`）。
- `RecoveryPending` 搬離 `AppState`。
- 效能：每次提交的全簿投影成本不變。

## 驗收

- `./scripts/check.sh` 綠（fmt、clippy `-D warnings`、測試）。
- 六個安裝者 × 狀態表：`src/tests/document.rs` 的
  `every_install_entry_lands_the_same_reset_session_and_install_facts`（同一份
  fixture 從六條路徑進入，基準、存檔目標、慣例、揭露與 sheet／游標都一樣），
  安裝失敗順序由 `a_failed_forced_install_leaves_the_document_and_autosave_untouched`
  釘住。
- 兩個順序測試（同在 `src/tests/document.rs`）：
  `a_refused_save_target_consumes_neither_disclosure`（被拒的存檔不消耗揭露）與
  `a_successful_write_clears_the_old_targets_autosave`（寫出成功才清舊目標的
  暫存檔）；失敗面由
  `a_failed_write_leaves_the_baseline_target_and_source_disclosure_untouched`
  與 `a_failed_write_does_not_clear_the_content_disclosure` 釘住；舊目標
  暫存檔的失敗面由 `a_failed_write_leaves_the_old_targets_autosave_intact`
  釘住。
- 揭露作用域（同在 `src/tests/document.rs`）：
  `csv_loss_is_disclosed_again_after_the_content_changes`、
  `csv_loss_is_disclosed_again_after_a_merge_only_edit`、
  `source_disclosure_does_not_reappear_after_the_content_changes`、
  `same_content_with_a_different_csv_target_is_disclosed_once`、
  `same_content_written_repeatedly_is_disclosed_once`。後者故意釘住「結算不是
  清除」：第三次 `:w` 對同一份內容必須安靜（US4），不是回歸。
- 不需要新的 rendered-screen case：畫面幾何不變，唯一差異是狀態列的時機，
  由 `Harness` 斷言；既有的 pty 案例已改名為
  `scripts/pty_cases/save_disclosure.py` 並實跑通過。
- 命名對齊 glossary：#186 之後程式碼使用**存檔揭露**的字彙
  （`source_disclosure`／`content_disclosure`、`source_disclosure_for`、
  `recovery_source_disclosure`、`csv_loss_disclosure`、`take_save_disclosure`），
  狀態列常數 `SAVE_REBUILD_WARNING*` 與文案逐字不變。
