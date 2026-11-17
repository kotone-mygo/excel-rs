# 來源能力：讀取器宣告合併能力，存檔揭露跟著載入事實

Status: accepted（2026-11-17 定案；由 `/grill-with-docs` 對 2026-11-16 架構檢視
候選 03 的三輪問答收斂；spec 見 #189、實作見 #190。修訂 ADR-0029 的來源合約與
ADR-0038 §4 的揭露版本來源。）

## 背景

`Format::reads_merges`（`src/format.rs`）用副檔名宣告「這個來源讀不讀得到合併」，
唯一生產碼呼叫者是 `app::source_disclosure_for`，它決定第一次 `:w` 的重建揭露
版本。另一方面，reader 在 `read_sheet` 裡真的去讀合併：xlsx 用 `catch_unwind`
接住 XML 錯誤與 calamine 的 panic，xls 接住 `Err`，兩者都把「這張表讀不到合併」
記進 `LoadSummary.merges.read_failures`；開檔狀態列會說「合併讀取失敗 N 張表」。

兩份答案沒有接起來，於是揭露會說謊：合併 XML 壞掉的 xlsx 載入成功、狀態列已經
說了讀取失敗，但第一次 `:w` 仍顯示「存檔保留值、公式與合併…」，重開後那個檔案
的合併不見了——正是警告剛剛承諾會保留的東西。這條路徑可達
（`malformed_merge_xml_keeps_values_and_counts_a_read_failure`、
`reversed_xlsx_merge_ref_is_a_read_failure_not_a_crash` 兩個測試就造得出來），
卻沒有任何測試把 `read_failures` 與存檔揭露放在一起。

型別上，「空合併清單」其實只有兩態：`Vec::new()` ＋ `read_failures == 0`（沒有
合併，或 reader 不讀）與 `Vec::new()` ＋ `read_failures > 0`（xlsx／xls 讀失敗）。
「reader 不讀」只存在於那張副檔名表，不在任何執行期值裡。

對維護者，`Format::reads_merges` 是分派決策的第二份抄本：xls 在 #169 是「不保留」，
#174 接上合併讀取後才在 `format.rs` 手動翻成「保留」，編譯器不會提醒抄本過期。
能力宣告應該長在實作它的 reader 旁邊。

## Decisions

### 1. 能力由讀取器宣告

- `load::MergeSupport { Reads, Unavailable }` 定義在 `Source` 旁邊；格式模組已經
  依賴 `load`，不反向。
- `Source::merge_support(&self) -> MergeSupport` 是**必填**方法：新 reader 必須
  回答，不能靠預設值把洞留著。
- xlsx、xls → `Reads`；xlsb、ods、csv → `Unavailable`。CSV 的 `Unavailable` 是
  「沒有合併概念」，不是「可能丟了合併」；「CSV 開檔不顯示重建揭露」是比合併更大
  的政策，仍由 `Format::is_csv` 判定。
- 刪除 `Format::reads_merges` 與它的真值表測試；副檔名仍負責分派、存檔目標、
  編碼與 CSV 判定。

### 2. 能力隨載入結果出來，失敗計數留在摘要

- `Loaded` 新增 `merge_support`；`LoadSummary.merges.read_failures` 不動，
  `assemble` 在空表名與正常分支都填入能力。app 只透過
  `Loaded::merge_read_failures()` 讀失敗張數，不直接拆摘要。
- 兩者是不同種類的事實：能力是 reader 的靜態性質，`read_failures` 是這次載入的
  結果。放進同一個物件要動 `SheetLoad`、`MergeSummary`、`opened_status` 的形狀，
  換不到第二個真相的消除。
- `Loaded` 不帶 `SourceDisclosure`：`load` 不得依賴 `io`／格式
  （`load_has_no_format_dependency`），也不持有存檔概念；揭露的推導留在 `app`，
  `Document` 只存事實（ADR-0040）。

### 3. 存檔揭露三段，版本仍在載入時定案

`source_disclosure_for(path, &loaded)`：

- CSV → `None`（政策不變）。
- `Unavailable` → `DropSourceMerges`，文案逐字不變。
- `Reads` ＋ `read_failures == 0` → `KeepMerges`，文案逐字不變。
- `Reads` ＋ `read_failures > 0` → `PartialSourceMerges`，新句：
  「存檔不保留部分來源合併；樣式、圖表、隱藏工作表不保留。再 :w 確認」
  （64 欄；與既有兩句同預算，張數留在開檔狀態列）。

狀態列不是只有訊息：模式、座標、表序的前綴與 ` [+]` 佔掉約 33 欄，訊息上限約
67 欄。帶張數的版本（「存檔保留目前文件中的合併；N 張表的合併讀取失敗，不保留。
樣式、圖表、隱藏工作表不保留。再 :w 確認」）是 96 欄，100×24 的真實終端會裁掉
「再 :w 確認」——`scripts/pty_cases/save_disclosure_degraded.py` 在實作時證實。
因此第三句不帶張數，改用「部分」表達；張數已在開檔狀態列的「合併讀取失敗 N 張
表」。

邊界：**驗證／面積／上限的丟棄不翻版**。無效、重疊、單筆或全簿面積超限、覆蓋值
丟棄是載入時的分類計數，狀態列已逐項揭露；把它們併進揭露會讓「reader 沒把合併
帶進來」與「檔案內容不合法」變成同一句話，且讓絕大多數檔案失去「保留合併」的
承諾。要做的話應另開一個「來源合併未載入 N 筆」的揭露決策。

版本仍在載入時定案（ADR-0038 §4）：`:w <新路徑>` 不換版本，被拒絕的目標不消耗
揭露，寫出成功才清。

### 4. 復原路徑不改

- `recovery_source_disclosure` 維持固定 `KeepMerges`；`apply_recovery` 仍回
  `Workbook`，不流出摘要。
- 理由改寫：復原讀的是本程式 writer 寫出的 autosave，`<mergeCell>` ref 合法，
  合併一定進得了取回的活頁簿。「xlsx 讀得到」不是理由——那正是這次要修掉的
  假設。
- 被接受的殘餘風險：autosave 的合併區塊若被外部破壞，xlsx reader 仍會成功載入
  值（`read_failures` 只進摘要），`apply_recovery` 拿不到摘要，固定「保留合併」
  版就會過度承諾。復原不推導揭露是這次的非範圍；`apply_recovery` 回 `Loaded`
  時再一起修。

### 5. 文件與詞彙

- `GLOSSARY.md` 新增 **來源能力**；**存檔揭露** 補上「版本由來源能力與這次載入的
  結果決定」。
- README 的 blockquote、〈已知限制〉的 xlsx 與 xlsb／ods 兩條加 caveat；
  `docs/release.md` 的來源揭露驗收加一個壞 `<mergeCells>` 的步驟。
- 新增 rendered-screen 案例 `scripts/pty_cases/save_disclosure_degraded.py`；
  ADR-0038 與 ADR-0029 各加修訂／後續段。

## Considered Options

- **只修行為**（保留 `reads_merges`，把 `read_failures` 加進判斷）：拒絕。症狀
  修好了，但能力宣告仍留在分派層，下一個格式或下一個能力仍要記得改第二個地方；
  正是 #174 已經踩過一次的形狀。
- **per-sheet `MergeRead { rects, outcome }`，把 `read_failures` 搬出摘要**：拒絕。
  `Unavailable` 是格式層事實，per-sheet 型別會每張表重複講；`assemble` 的空表名
  分支沒有表可問，最後仍需要 source 層能力，變成兩套。
- **`Loaded` 直接帶 `SourceDisclosure`**：拒絕。把存檔政策塞進讀取接縫，且 `load`
  得知道 CSV 的不揭露規則，踩依賴 pin。
- **驗證／上限丟棄也翻版**：拒絕（本次）。見 §3 的邊界；要納入應是另一個揭露
  決策，因為它的計數種類與文案都不同。
- **第三句帶張數**：拒絕（寬度）。「存檔保留目前文件中的合併；N 張表的合併讀取
  失敗，不保留。樣式、圖表、隱藏工作表不保留。再 :w 確認」是 96 欄，加上狀態列
  前綴與 ` [+]` 共 125 欄，100×24 的真實終端會裁掉「再 :w 確認」（PTY 已證實）。
  張數已在開檔狀態列，改用「部分」表達，句子回到 64 欄。
- **部分失敗沿用 Drop 版**：拒絕。對「畫面上有合併、存檔也會保留」的文件是反向
  的不精確。
- **復原一起修**：延後。要改 `apply_recovery` 的回傳型別與 `recovery.rs` 測試；
  本程式寫出的 autosave 讓這條路徑不可達。
- **不寫 ADR**：拒絕。這是新的來源合約 ＋ 使用者可見文案 ＋ 真實取捨（行為修補
  vs 能力進接縫）。

## Consequences

- `Source` 合約多一個必填方法：第六個來源（含測試 `FakeSource`）必須回答；新格式
  忘了宣告會編譯失敗。
- `Loaded` 多一欄；`io::load_workbook` 仍丟掉摘要，但揭露在 open 路徑即時推導，
  不需要保留。
- 新文案 64 欄，與既有兩句同預算（狀態列前綴 29 欄 ＋ 訊息 64 ＋ ` [+]` 4 ＝ 97）。
- `format.rs` 的真值表測試刪除；能力改由各來源的 wiring 測試與整合測試釘住。
- 不影響：`Document`／`Install` 的形狀、狀態列六種合併降級文案、`:w` 的消耗順序、
  CSV 揭露、復原行為、畫面幾何。
- 測試面：`FakeSource` 的能力傳播（兩個 `assemble` 分支）、五個來源的能力宣告、
  壞 merge XML 的整合與 PTY。
- ADR-0029 的「來源合約」與 ADR-0038 §4 的「版本來源」各加一段修訂；原決策其餘
  部分不變。

## 非範圍

- 驗證／面積／上限丟棄納入存檔揭露。
- 當機復原的揭露推導（`apply_recovery` 回 `Loaded`）。
- 其他來源能力（寫出支援、公式支援等）的整併。
- 存檔計畫候選（架構檢視第 4 名）：`:w` 的目標驗證、拒絕路徑與 warn-then-write
  序列整併。
- 既有狀態列文案與 `:w` 消耗規則的變更。

## 驗收

- `./scripts/check.sh` 綠。
- `./scripts/pty_accept.py --size 100x24 scripts/pty_cases/save_disclosure_degraded.py`
  過。
- 手動：開壞掉 `<mergeCells>` 的 xlsx → 狀態列「合併讀取失敗 1 張表」→ 第一次
  `:w` 顯示第三句、不寫檔 → 第二次寫出 → 重開有值無合併。正常 xlsx／xls 與
  xlsb／ods 的文案逐字不變。
- README、`docs/release.md`、`GLOSSARY.md`、ADR-0029／0038 的註記同步。
