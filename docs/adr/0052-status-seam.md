# 狀態訊息接縫：狀態列文案收進 `status`

Status: accepted（2026-11-24 定案；由 `/grill-with-docs` 的三輪問答收斂；spec 與
實作見 #204。修訂 ADR-0040 §4、ADR-0042 §5、ADR-0043 §8：「文案留在邊緣」的邊緣
從 `app` 換成 `status`，原則（判定層回事實）不變；ADR-0015 的唯一內部 seam 恢復。）

## 背景

狀態列上「回報其他模組事實」的句子全部住在 `app` 的私有自由函式裡：開檔摘要
（12 則提示的順序）、准入與存檔拒絕、CSV 損失的 32 種組合、填滿拒絕、合併／
凍結／取消合併、落格錯誤、重算揭露。因為它們是私有的，要釘住句子只能再開一個
`#[cfg(test)] mod messages`（`src/app.rs:6181`，7 個測試）——而 ADR-0015 的不變式
是「`app` 只保留一個最小的內部 seam 模組，且不得再新增測試」。這是 893fab5 起就
存在的違規，沒有 ADR 修訂記錄。

三條 ADR（0040 §4、0042 §5、0043 §8）把文案留在「邊緣」，理由是判定層回事實、
不回句子；今天那個邊緣是 6,510 行的 orchestrator。架構檢視曾提議把文案搬進事實
型別，本 ADR 否決：

- `load` 不得依賴 `format`（`load_has_no_format_dependency`）；`opened` 的唯讀
  提示與 `recovered` 的改寫指引都要 `format::is_read_only` 與
  `READ_ONLY_SAVE_HINT`，搬進 `load` 就直接破線。
- `admission::Refusal` 刻意不帶路徑（`MissingParent` 只帶父目錄），句子需要外部
  上下文，`Refusal::sentence()` 得吃額外參數。
- ADR-0042 §5 拒絕 `Disclosed(String)` 的理由正是「判定層測試黏文案」；把句子放回
  `save.rs` 只是把同一個問題換位置。

正確的讀法是「事實歸 domain、文案歸畫面層」——本次把畫面層從 `app` 換成一個
模組，不是把文案下放。

數量修正（檢視的 553 行是高估）：`app.rs` 79–1090 的自由函式 34 個，狀態文案約
330 行（含 doc）；另外 **80+ 句是 `&mut self` 方法與閉包裡的 inline 一句話**
（`已撤回`、`已複製 N 格`、undo／structural／search／save／cmdline），它們沒有
別人的事實、沒有順序與預算問題，留在呼叫點。

## Decisions

### 1. 模組與介面（`src/status.rs`）

自由函式、`pub(crate)`、無狀態。名稱去掉舊的 `_status`／`_message` 後綴：

| 函式 | 來源（`src/app.rs`） | 收的事實 |
|---|---|---|
| `opened(path, &load::LoadSummary, Option<EncodingOutcome>)` | `opened_status` 451–518 | `load`／`encoding`／`format`／`model` |
| `recovered(path)` | `recovered_status` 521–530 | `format` |
| `admission_refusal(path, &admission::Refusal)` | `refusal_status` 537–550 | `admission`／`format` |
| `save_refusal(save::SaveRefusal)` | `save_refusal_message` 272–280 | `save` |
| `source_disclosure(document::SourceDisclosure) -> &'static str` | `source_disclosure_message` 79–86 | `document` |
| `csv_loss(save::Loss) -> Option<String>` | `csv_loss_message` 132–208 | `save` |
| `fill_refusal(fill::FillRefusal) -> &'static str` | `fill_refusal_message` 838–849 | `fill` |
| `merge(model::MergeApplied)` | `merge_status` 810–820 | `model` |
| `frozen(model::FrozenPanes)` | `frozen_status` 823–829 | `model` |
| `unmerge(&[model::MergeRect])` | `unmerge_status` 832–835 | `model` |
| `landed_error(&model::CellError, &model::ModelCell)` | `landed_error_message` 1081–1090 | `model`／`formula` |
| `unsupported_reveal(usize, &[String])` | `UnsupportedReveal::message` 1012–1018 | 見 §3 |
| `name_list(&[String])` | `name_list` 1051–1065 | — |
| `with_disclosure(base, &str)` | `with_disclosure` 1046–1049 | — |
| `merge_clip_note(bool) -> &'static str` | `merge_clip_note` 865–872 | — |

私有 helper `csv_loss_without_styles`（211–230）、`with_merge_of`（233）、
`join_items`（240）跟著搬。常數搬：`SAVE_KEEP_MERGES_AND_STYLES`、
`SAVE_PARTIAL_MERGES`、`SAVE_KEEP_MERGES_NO_STYLES`、
`SAVE_DROP_MERGES_AND_STYLES`（58–75）、`NO_SAVE_TARGET`（269）、
`UNSUPPORTED_NAMES_SHOWN`（923）。

依賴方向：`status → {admission, document, encoding, fill, format, formula, load,
model, save}`；`app → status`；`status` **不**依 `app`、`ui`、`io`、`text`。`ui`
不認識 `status`。

### 2. 搬什麼、留什麼

搬的判準（三者之一）：**帶別的模組的事實型別**、**需要 envelope／多則順序／寬度
規則**、**在多處重複**。留在呼叫點：

- 80+ 句 inline 一句話（`已撤回`、`已複製 N 格`、`已填滿 N 格；改寫 M 格`、存檔／
  自動暫存的 ack、命令列與 `:q` 的拒絕句）。
- `StyleKind::{noun, set_status, cleared_status, describe}`（692–749）：一句話，
  而且 `noun` 同時供 commit 標籤使用，搬走等於讓歷史標籤依賴文案模組。
- `HIT_DISMISSED`（53）、`WRITE_USAGE`（266）、`OPEN_USAGE`（553）：一句話與
  引數用法，沒有別人的事實。
- `mark_label`（587–593）：書籤清單的列也用同一份格式（2023），它是顯示格式不是
  狀態句子。
- `push_unique_name`（1068）：`UnsupportedReveal::detect` 的事實推導。
- `hit_status`／`case_status`／`row_height_status`：讀 `&self` 狀態或 `ui` 的
  `case_marker`，不是純函式。
- `source_disclosure_for`（95）、`recovery_source_disclosure`（118）：判定哪一種
  揭露，不是句子。

### 3. `UnsupportedReveal` 的切法

型別與 `detect`／`log` 留 `app`（`detect` 吃 `Workbook` 與 `Address`，而且提交後
的揭露擁有者是候選 4 的領地）。只搬文字：

- `status::unsupported_reveal(cells: usize, names: &[String]) -> String`；
- `name_list` 與 `UNSUPPORTED_NAMES_SHOWN`（「最多 3 個＋等」）進 `status`，因為那
  是寬度規則；`name_list` 的另一個呼叫點（範圍編輯摘要，4055）改成呼叫 `status`；
- `formula::unsupported_cause` 仍收 `Option<usize>` 上限，`status` 傳自己的常數。

### 4. 預算：測試釘住，不做 runtime 截斷

現況：`100` 是終端寬，不是句子預算；前綴樣本 `[NORMAL][vim:on] Sheet1!A1 [1/1]  `
是 34 欄。ADR-0049 §7 的實際規則是「34＋句子 ≤ 100」，所以來源揭露句上限 66（目前
62／66／66／62）；CSV 損失句上限 70，**70＋34＝104，已經超出 4 欄**（沒有 pty
案例在 100 欄下斷言它，所以潛伏至今）。`src/tests/unsupported.rs:513/532` 的
100／80 是渲染測試（整句可見、截斷不 panic），不是文案預算。

決策：

- `status.rs::tests` 一張 `(句子, 樣本輸入, 上限)` 表，只收**固定文字**的形狀；
  上限＝今日實測最寬、不得放寬。已知：CSV 損失 70（保留 32 組合矩陣與
  `assert_eq!(widest, 70)`）、來源揭露 66、開檔 12 則提示逐則（不量「已開啟
  <路徑>（…）」的合成句）、填滿拒絕 8 句、合併／凍結、`NO_SAVE_TARGET`。
- 使用者資料（路徑、表名、查詢、函數名、合併清單長度）不進表：長度不是設計
  變數，量它只會量到 fixture。固定句裡的數字代入模型上限（`MAX_ROWS`／
  `MAX_COLS`）當最壞情況。
- 不改 runtime 行為：不截斷、不加省略號。CSV 損失句的 4 欄超幅是既有事實，另票
  處理（縮句或接受），不在這次凍結內。

### 5. 測試落點

- `mod messages` 刪除。6 個測試搬進 `status.rs::tests`：4 個樣式損失組合、70 欄
  寬度、`opened_status_discloses_style_degradation_after_the_merge_notices`（改名
  對齊新函式）。
- 第 7 個 `colour_specs_parse_names_hex_none_and_errors` 測的是
  `AppState::parse_colour_spec`（私有，ADR-0015 禁止為了測試升可見度）。它刪除，
  獨有的「9／7 個色名與 RGB」改寫成表驅動的命令測試進 `src/tests/cell_font.rs`／
  `cell_fill.rs`（`:fg <name>`／`:bg <name>` → 格上的 RGB）；大小寫、`#` 可省、
  `none`、兩張表不同（`red`＝0xC00000 vs 0xFFC7CE）已有命令層覆蓋。
- 既有 362 個 `assert_eq!(h.state.status(), …)` 與 55 個 `status_text` 子串斷言
  一字不改，只搬呼叫點。順序敏感的整句（`src/tests/open.rs:90` 等）是這一輪的
  凍結契約。
- 新增三條守門測試（`include_str!("status.rs")` 掃描，沿用
  `overlay_has_no_app_dependency` 的形狀）：`status_has_no_app_dependency`、
  `status_has_no_ui_dependency`（也禁 `ratatui`）、`status_has_no_side_effects`
  （禁 `std::fs`／`std::time`／`std::process`／`std::env`／`std::io`）。

### 6. 文件

- 新增 ADR-0052（本票落檔；內容＝Implementation Decisions）；ADR-0040 §4、
  ADR-0042 §5、ADR-0043 §8 的「文案留在邊緣／由 app 組」改指 `status.rs`，原則
  （判定層回事實）不變；ADR-0015 加後續註記：`mod messages` 是 893fab5 起的第二個
  內部測試模組，本票移除。
- `docs/agents/module-map.md`：加 `status.rs` 一列；§Adding things 的「A
  user-facing sentence」配方由「擁有該事實的模組」改為「`status.rs`（事實型別在
  擁有者）」。
- `CODING_STANDARDS.md`：新增 §Status messages，寫入純度、預算與「一句話留呼叫點」
  的判準。
- `GLOSSARY.md`：〈狀態列〉〈狀態訊息〉（2026-11-23 已加，本票沿用）。

## Considered Options

- **文案跟著事實型別**（`LoadSummary::sentence()`、`Refusal::sentence()`、
  `Disclosed(String)`）：拒絕。`load` 對 `format` 的禁令、`Refusal` 不帶路徑、
  ADR-0042 §5 的三個獨立理由都指向「句子需要事實以外的上下文」。
- **模組也管列首**：拒絕。列首是版面（誰在左、幾格間隔），訊息是文案；把列首拉
  進來等於讓模組認得 `RenderState` 的形狀，換到的是參數鏡像而不是深度。
- **runtime 截斷或加省略號**：拒絕。句子長度是設計變數、由測試釘住；在畫面層截斷
  會讓同一句在不同寬度下說不同的事。
- **把 80+ 句 inline 一句話也搬進來**：拒絕。沒有別人的事實、沒有順序與預算問題，
  搬只是把呼叫端的局部上下文拆成兩處。
- **抽 `style.rs` 收色名解析**：拒絕（非範圍）。色名表是命令層的字彙，與狀態訊息
  無關；長久落點另票。

## Consequences

- `app` 少約 330 行與 6 個常數；`mod messages` 消失，`app` 回到 ADR-0015 的單一
  內部 seam；句子的預算第一次有單一擁有者；行為逐字不變。
- `status` 是三條守門測試釘住的純文字模組：沒有 log、時鐘、檔案系統，句子層的
  測試不需要暫存目錄。
- `SAVE_*` 四個揭露常數的測試呼叫點由 `crate::app::…` 改為 `crate::status::…`；
  斷言文字不動。
- `save.rs`／`fill.rs`／`document.rs`／`load.rs` 的「文案由 app 組」註解改指
  `status`；判定層仍只回事實。
- CSV 損失句在 100 欄終端仍超出 4 欄（既有事實）；本 ADR 只把上限寫下來，不改
  runtime。

## 非範圍

- 候選 3（復原另存走存檔接縫）、4（提交後階段的單一擁有者）、5（reader 表）、
  6（重播）。
- 80+ 句 inline 一句話、`StyleKind` 的文案方法、`mark_label`。
- runtime 截斷或省略號；CSV 損失句 4 欄超幅的修正。
- 抽 `style.rs`（色名解析的長久落點）。
- pty 案例；`ui.rs`、`RenderState`、`app` 的 sink。

## 驗收

- `./scripts/check.sh` 綠（fmt、clippy `-D warnings`、全部測試、scripts 自測）。
- 文字逐字不變：既有 362 個整句斷言與 55 個 `status_text` 子串斷言不改（搬過來的
  6 個句子測試與色名測試的改寫除外）。
- `app.rs` 內不再有 `opened_status`／`refusal_status`／`csv_loss_message`／
  `save_refusal_message`／`fill_refusal_message`／`merge_status`／`frozen_status`／
  `unmerge_status`／`with_disclosure`／`name_list`／`landed_error_message`／
  `UnsupportedReveal::message`；`grep -n '^mod ' src/app.rs` 只剩 `mod seam`。
- `status.rs::tests` 釘住寬度表與三條守門測試；色名表改由命令層測試釘住。
- 不做 pty：渲染路徑沒動（`ui.rs` 零改動），362 個整句斷言已是契約（ADR-0040 對
  純文字搬遷用過同一條理由）。

## 修訂（#204，2026-11-24）

落地時的三處說明，行為不變：

- §1 的函式表維持 15 個：`SaveDisclosure` → 句子的 envelope
  （`save_disclosure_message`）留在 `app`。它不含句子、沒有順序或預算問題，§7 的
  DoD 也沒列它；`app` 只把兩個 variants 對到 `status` 的兩個入口。
- 寬度表的固定句把數量代入模型上限（`MAX_ROWS`／`MAX_COLS`）量最壞情況；表共 33
  列（開檔的 12 則提示含 encoding 與 truncation 的每個固定形狀），最寬 66 欄
  （CSV 損失句的 70 欄由獨立的 32 組合矩陣釘住）。
- §1 的「`status` 不依 `text`」是 production 的依賴方向；`status.rs::tests` 量寬度時
  呼叫 `crate::text::display_width`（顯示寬度的唯一定義），守門測試依 §5 只釘
  `app`／`ui`／副作用，不釘 `text`。§1 的 `crate::io` 禁令併入
  `status_has_no_side_effects` 的掃描（不新增第四條測試）。

## 修訂（#205，2026-11-24）

存檔／另存的 ack（`已存檔 <路徑>`／`已另存 <路徑>`）自 #205 起帶上
`save::Saved` 的清除失敗事實，而且兩處共用同一個加註（`（暫存檔清除失敗）`），
符合 §2 的判準（帶別的模組的事實＋多處重複），因此搬進 `status`
（`saved`／`saved_as`，共用私有的 envelope）。§2 留給呼叫點的判準不變：
`自動暫存失敗：<原因>` 仍是單處、不帶事實，留在 `app`。
