# 提交回報：接縫擁有重算後的那一行

Status: accepted（2026-11-24 定案；由 `/grill-with-docs` 的兩輪問答收斂；對
2026-11-23 架構檢視候選 4「One owner for the after-commit phase」的回答。
同日落地，未開票；落地的事實見 §修訂。`Report::Single` 的 `skipped` 尾註由
ADR-0067 修訂，見 §後續。）

## 背景

提交接縫（ADR-0013）在重算後有兩件事要對外說：命令自己的狀態，以及重算揭露
（#157）。今天這兩件事、加上落格錯誤，被三個入口各自決定：

- `commit_reporting`（`src/app.rs:2785`）在尾端自己組並寫一次狀態列
  （2844–2857），把揭露文案放進 `CommitOutcome::disclosure`（690）帶出去；
- `commit_cell`（3490）在落格後重讀那一格，錯誤時用 `status::landed_error`
  （`src/status.rs:404`）寫第二行（3530–3538），再把揭露接在後面；
- `apply_range_edit`（3593）在落格後逐格重讀整區，自己算「N 格公式不支援／
  N 格公式錯誤、N 格精度損失」，組出「已套用 N 格（…）」（3663–3680），
  再把揭露接上（3682–3686）——**整行蓋掉接縫剛寫的那一行**。

因此 `status::with_disclosure`（440）恰好三個呼叫點，而接縫寫的那一行每次都被
呼叫端重寫：範圍那條一定蓋掉，單格在落格錯誤時蓋掉；`self_reported`（呼叫端
「這些格我自己回報」的清單）同時餵揭露的排除集與落格的掃描，卻是兩個參數。
檢視另漏掉兩個入口：`fill_selection`（`src/app.rs:2365`）與 `paste_area`（2305）
透過 `commit` 寫格，落格錯誤完全不報——它們不是「規則的第二個答案」，是規則
根本沒被問到。

「落格錯誤」與「重算揭露」不是同一件事：前者是這次提交寫進去的格在重算後的
值，後者是由前後差分得出、而且**排除**呼叫端已回報的格（`GLOSSARY.md` 的
〈重算揭露〉）。兩者的句子不同是事實不同，不是重複。

範圍編輯的 `!committed.pushed` 早退（3630–3632）在 `n > 0` 時不可達：
`range_edit_changes` 已濾掉 no-op，活頁簿必變，`push_history`（2916）遂必回
`true`。

事實推導搬不進 `commit.rs`：`commit_has_no_sibling_dependency`（`src/commit.rs:614`）
禁止 `crate::formula`，而揭露的判定要 `formula::unsupported_names`／
`unsupported_cause`。ADR-0013 §模組因此不動。

`CommitOutcome` 沒有測試讀者；ADR-0013 §回傳值本來就寫「命令回傳 `Commit`」。

## Decisions

### 1. 一個入口，`Report` 必填

```rust
enum Report {
    None,
    Single(Address),
    Range { cells: Vec<Address>, precision: usize },
}
```

`fn commit<F>(&mut self, label: impl Into<String>, report: Report, command: F) -> Commit`

- `commit_reporting` 併入 `commit`；`CommitOutcome` 刪除，回傳恢復 `Commit`
  （ADR-0013 §回傳值）。
- 16 個既有 `commit` 呼叫點傳 `Report::None`。「這個提交不回報它寫的格」從預設
  變成明寫的選擇：`fill`／`paste` 的漏報因此在 review 時看得見（§6）。
- `self_reported` 參數併進 `Report`：`Report` 帶的格同時是揭露的排除集與落格
  掃描的範圍，一份清單、一個意思。

### 2. 接縫是唯一的寫者

順序：命令 → 差分 → 重算 → 揭露偵測（`reveal.log()`）→ 組線 → 入歷史 →
寫狀態列與落格 log。組線規則：

| `Report` | base | 揭露 | 沒有可報的事 |
|---|---|---|---|
| `None` | 閉包設的狀態（可能沒有） | `；` 接上 | 不寫，保留原狀態 |
| `Single` | 落格錯誤 → `status::landed_error`；否則無 | 有 base 時 `；` 接上，否則自成一行 | 不寫（成功的單格編輯不出聲） |
| `Range` | `status::range_applied(n, …)` | `；` 接上 | 一定有一行（`n > 0` 保證有變化） |

`Single`／`Range` 的 base 由接縫決定，閉包在這兩個模式不設狀態（今天的兩處都
不設；新入口不得兩邊都寫）。單格落格錯誤經 `report_error`（狀態列＋`ERROR`
log），範圍逐格寫 `WARN`；揭露的 `WARN` 一律先寫——與今天的 log 順序相同。

### 3. 文案凍結

兩句逐字不變：

- 單格：`status::landed_error` → `不支援的函數 VLOOKUP：本機顯示 #NAME?；
  存檔後由 Excel 重算（F1 清單）`（#158）。
- 範圍：`已套用 N 格（N 格公式不支援：names）`／`（N 格公式錯誤、N 格精度損失）`
  （#109、#157）。

只把範圍那句從 `app` 內聯搬進 `status`：

`status::range_applied(n: usize, errors: usize, unsupported: Option<&[String]>, precision: usize) -> String`

`unsupported = Some(names)` 表示錯誤格全是未支援名字（名字去重、`status::name_list`
收三個＋等），`None` 且 `errors > 0` 用泛用統計；`precision > 0` 追加精度損失；
沒有 note 就是 `已套用 N 格`。句子與信封歸 `status`、事實推導與 sink 歸 `app`
（ADR-0052）。

### 4. 事實推導留在 `app`

`UnsupportedReveal`（型別、`detect`、`log`）與 `push_unique_name` 不動；範圍的
落格掃描與單格共用同一段：讀回報格在重算後的值、分類錯誤、收集名字。不搬進
`commit.rs`（`commit_has_no_sibling_dependency` 禁 `formula`），不新開模組
（ADR-0015 的單一內部 seam）。

### 5. 沒有提交就沒有那一行

no-op 不是提交，三處留在呼叫端：`confirm_range_edit` 的 `已套用 0 格`
（3717–3719）、重播路徑的安靜（3174）、`commit_cell` 的 no-op 早退。接縫只保證
「一次提交、一則回報」。`apply_range_edit` 的 `!pushed` 早退移除。

### 6. `fill`／`paste` 明寫 `Report::None`

本輪行為凍結：填滿／貼上仍不摘要落格錯誤。要不要跟進是 UX 決定（母句不同、
沒有精度損失概念），另案；接縫落地後是每個入口改一行的事。

### 7. 文件

- 本 ADR；ADR-0013 §回傳值加後續註記（`CommitOutcome` 退役）。
- `CODING_STANDARDS.md` §Status messages 加一條：提交回報的順序與寫入由接縫
  決定，呼叫端不自己 append 揭露。
- `GLOSSARY.md` 加〈提交回報〉〈落格錯誤〉，並與〈重算揭露〉互指。

## Considered Options

- **接縫只回傳事實，呼叫端自己組句**：拒絕。留著「接縫寫的行會被蓋掉」與
  「append 揭露」的規則在三個地方；`with_disclosure` 仍三個呼叫點。
- **最小版：把範圍統計抽成 helper 兩處共用**：拒絕。修了重複、沒修順序與寫者，
  下一個入口照樣自己 append。
- **`Report` 由變更格數推導**（1 格＝單格）：拒絕。1×1 範圍編輯今天是
  「已套用 1 格」，推導會讓它變安靜；`n == 1` 的範圍編輯同理。mode 是約定，
  不是從 `n` 推得出的事實。
- **文案收斂成一句**：拒絕。兩句是兩個事實（落格錯誤 vs 重算揭露），而且單格句
  是 #158 的驗收詞、有 100 欄整句測試；改文案是另一張票。
- **`fill`／`paste` 這一輪就跟進回報**：拒絕。新母句與新文案，需要自己的驗收；
  接縫落地後改一行即可。
- **把推導搬進 `commit.rs`**：拒絕。要 `formula`，與
  `commit_has_no_sibling_dependency` 和 ADR-0013 §模組牴觸。
- **接縫也管 no-op 的 `已套用 0 格`**：拒絕。沒有提交就沒有提交回報；硬塞只多
  一個測不到提交語意的分支。
- **log 方言統一**（單格不再 `ERROR`、或範圍改成一次 `ERROR`）：拒絕。log 是
  使用者可見的契約，統一會丟座標或丟等級，屬行為變更；本輪連**順序**一起凍結。

## Consequences

- `app` 淨減約 60–80 行：範圍統計（3663–3680，約 54 行）、單格落格（3530–3538）、
  接縫的揭露尾註（2844–2857）收成接縫裡的一段共用掃描。
- 16 個 `commit` 呼叫點多一個 `Report::None`；`with_disclosure` 從三個呼叫點收成
  一個（接縫內）。
- 使用者可見行為零變化：文案、log 順序、no-op 的安靜全部凍結；`ui.rs` 與
  `RenderState` 零改動，既有整句斷言一字不改。
- 一次提交第一次只有一個寫者；「哪些命令回報落格錯誤」變成介面上明寫的欄位，
  不再是靠慣例記得的事。

## 非範圍

- `fill`／`paste` 回報落格錯誤（§6）、文案收斂、log 方言統一。
- no-op 的狀態列（`已套用 0 格`、重播的安靜）與 `commit_cell` 的 no-op。
- `commit.rs` 的依賴放寬、抽新的 `report` 模組。
- 架構檢視候選 5（reader 表）、6（重播）。
- runtime 截斷、pty 案例。

## 驗收（落地，2026-11-24）

- `./scripts/check.sh` 綠（fmt、clippy `-D warnings`、1,482 個 bin 測試與
  15 個 CLI 測試、scripts 自測）。
- 既有整句斷言與 `status_text` 子串斷言一字不改；`ui.rs` 零改動，不做 pty。
- `grep -rn CommitOutcome src` 為零；`commit_reporting` 不存在；
  `status::with_disclosure` 在 `app` 只剩一個呼叫點（`write_report`）。
- `Report::None` 在 16 個既有 `commit` 呼叫點（另加 `mod seam` 的 1 個測試
  呼叫）。

## 修訂（落地，2026-11-24）

落地時的事實與更正，設計不變：

- **行數沒有下降**：`app.rs` 淨 +43 行（+269／−226）。範圍統計與單格落格確實
  從呼叫端消失，但接縫長出 `Report`、`write_report`、`report_landed` 三個具名
  構造；§Consequences 的「淨減 60–80 行」是高估。降的是擁有者數量（三個寫者
  → 一個、`with_disclosure` 三個呼叫點 → 一個），不是行數。
- **單格與範圍沒有共用同一個掃描函式**：`Single` 走 `status::landed_error`
  （`formula::unsupported_cause`，要函數／名稱之別與 3 個名字上限），
  `Range` 走 `report_landed`（跨格去重、同時寫逐格 `WARN`）。共用的是判準
  （`formula` 的未支援名字表）與 `push_unique_name`；§4 的「共用同一段」讀成
  共用判準。
- **`status::range_applied` 依 §3 落地**，句子與信封逐字不變；`status.rs::tests`
  補了兩個模組測試（錯誤／精度損失的組合、名字清單的「等」上限）。跨格去重由
  既有的 `a_range_edit_of_only_unsupported_formulas_counts_them_as_unsupported`
  釘住，不是新增測試。寬度表補了兩個無名字形（17、59 欄；名字清單是使用者
  資料，不進表），`cases.len()` 33 → 35。
- **§2 的「唯一的寫者」有一個既有例外**：單格確認在提交成功且精度損失時，
  `confirm_edit` 會再寫一則「精度損失：已存 …（原 …）」。那是確認路徑的提示、
  不是提交回報，仍可能蓋掉接縫寫的揭露行；本輪凍結，未改。§2 讀成「提交回報
  只有一個擁有者」。
- **§2 的步驟順序**實際是「偵測 → `push_history` → `write_report`（先寫揭露
  log，再組線與落格 log）」，與原文的「揭露偵測（`reveal.log()`）→ 組線 →
  入歷史」不符；使用者可見的 log 順序不變。
- `UnsupportedReveal::detect` 的參數 `reported_by_caller` 改為 `excluded`：
  回報者已從呼叫端換成接縫（§1）；`GLOSSARY.md` 的〈重算揭露〉同步改詞。

## 後續（ADR-0067）

2026-12-07：`Report::Single` 由 `Single(Address)` 變成
`Single { addr, skipped }`；`skipped > 0` 時接縫在落格錯誤後接上
`status::skipped_note`（ADR-0067 §2、§3）。§1 的 `Report` 形狀與 §Decisions
表的 `Single` 一列以本節為準；§2 的「唯一的寫者」不變——狀態句由接縫組、由接
縫寫，呼叫端只給一個數字。尾註只上狀態列：`ERROR` log 仍是落格錯誤那一行（落
格錯誤的 log 與狀態列在 `report_with` 分成兩句）。
