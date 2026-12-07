# 無法解析的公式：保留原文與揭露收在一個入口

Status: accepted（2026-12-07 定案；由 `/grill-with-docs` 四輪問答收斂，ADR 先
審、實作另 commit（順序見〈後記〉）。行為變更一處：`.` 重播的編輯原文無法解析
時，狀態列多一則尾註。渲染驗收：
`scripts/pty_cases/repeat_unparsable_formula.py`。）

## 背景

2026-12-04 的架構檢視候選 6：無法解析的公式，退路被外送到四個呼叫端。

`formula::shift_refs` 回 `Option<String>`，`None` 表文法解析不了；它的 doc 把
政策寫在註解裡——「呼叫端保留原文並計數」。四個呼叫端各自複述：

- **貼上**：`app::paste_area` 逐塊逐格 `else { skipped += 1; continue; }`。
- **填滿**：`fill::plan` 的 `Series::Formula` 分支
  `None => { skipped += 1; Cell::from_input(text) }`。
- **結構調整**：`structural::rewrite_formulas` 不位移，改表名前綴，但自己再過
  一次 `reference_sites` 的 gate 並計數。
- **重播**：`app::repeat_edit` 的 `unwrap_or_else(|| edit.text.clone())`——
  沒有計數、沒有尾註。

尾註文案早在一個地方：`app::set_skipped_status` 組「（N 條公式無法解析，未改
寫）」並寫 `WARN` log。重複的因此不是文句，是「保留原文＋計數」這個決定本身。

### 重播不是無聲，是只說一半

檢視報告說 `.` 「silently keeps the old formula」。查下去不是——三件事連在一
起：

- `reference_sites` 與求值器的 `parse` 共用 `parse_with_sink`：語法與接受度是
  同一支 parser。所以「文法解析不了」與「求值器解析不了」是同一個集合，不是
  兩個。
- `recalc` 對解析失敗記 `CellError::Value`，格值是 `#VALUE!`。
- `Report::Single` 對錯誤值一律走 `status::landed_error`：狀態列「公式錯誤
  #VALUE!」＋ `ERROR` log。

所以四條路徑各自只說一半：貼上／填滿／結構調整說「保留、未改寫」，卻不說那些
格是 `#VALUE!`；重播說「公式錯誤」，卻不說原文被保留、參照沒跟著動。

哪一半比較貴：`=SUMIF(A:A,A1,B:B)` 在 Excel 是合法公式；原文未位移的結果存檔
後由 Excel 重算，會算出錯的值。本機的 `#VALUE!` 只說明我們看不懂。尾註要講的
是這件事。

ADR-0017 只寫「解析失敗原樣保留」，沒說重播要不要揭露——檢視報告指名的 ADR
gap 就是這個。

## Decisions

### 1. 一道 gate、一個結果型別

```rust
pub struct Rewrite {
    /// 要落格的文字：改寫結果，或無法解析時照回的原文。
    pub text: String,
    /// 文法無法解析；`text` 是原文。
    pub unparsable: bool,
}

pub fn rewrite_refs(
    formula: &str,
    rewrite: impl Fn(&str, &[ReferenceSite]) -> String,
) -> Rewrite;

pub fn shift_refs(formula: &str, drow: isize, dcol: isize) -> Rewrite;
```

- `rewrite_refs` 是唯一讀 `reference_sites` 的地方；不可解析時不呼叫 closure，
  直接回原文並標 `unparsable`。
- `shift_refs` 是它的位移 adapter，名字保留——ADR-0012、ADR-0017、ADR-0021、
  ADR-0043 與 `docs/agents/module-map.md` 都引用這個符號；回傳型別由
  `Option<String>` 換成 `Rewrite`。
- 零位移仍先過 gate：無法解析的公式即使位移量是 0 也算一次（今天的語意）。
- `structural::rewrite_formulas` 改用 `rewrite_refs`。「掃到但看不懂」與「位
  移不了」是同一條規則的兩個操作，不是兩條規則。

### 2. `.` 的揭露走提交回報

```rust
enum Report {
    None,
    Single { addr: Address, skipped: usize },
    Range { cells: Vec<Address>, precision: usize },
}
```

- `commit_cell` 多收一個 `skipped`；Insert（`confirm_edit`）傳 0，行為不變。
- `write_report` 的 `Single` 分支：基句照舊由落格值決定（`landed_error`），
  `skipped > 0` 時接上尾註；沒有落格錯誤時尾註自成一句（今天不可能：無法解析
  ⇒ `#VALUE!`）。
- 尾註不另寫 log：落格錯誤已經寫了 `ERROR`，尾註是同一件事的另一半。
- 尾註片語抽成 `status::skipped_note(n)`，`set_skipped_status` 與接縫共用，片
  語只有一份。

### 3. 文案與範圍

- 重播那行：`公式錯誤 #VALUE!（1 條公式無法解析，未改寫）`。
- 貼上／填滿／結構調整的文案一字不改（ADR-0012／0021／0043 已定）。
- 「無法解析」的定義不變：仍是 `reference_sites` 回 `None`，整欄 `A:A`、3-D
  與結構化參照都在內。這輪不擴文法。
- 落格錯誤以外的既有揭露（`#REF!`、`UnsupportedReveal`）不動。

## 行為變更

一處：`.` 重播的編輯原文若無法解析，狀態列由「公式錯誤 #VALUE!」變成「公式錯
誤 #VALUE!（1 條公式無法解析，未改寫）」；log 不變（`ERROR` 已由落格錯誤寫
出，尾註不加 `WARN`）。其餘三條路徑的文案、log 與格內容不變。

## Considered Options

- **維持 `Option<String>`，只把三段 `match` 抽成 app 內小函式**：拒絕。政策仍
  散在呼叫端，「重播漏掉」正是它會再犯的錯；`Option` 也讓「保留」在每個呼叫
  端各寫一次。
- **`&mut usize` 出參，helper 自己累加**（檢視報告「carries the count」的字面
  版）：拒絕。repo 的慣例是回傳結果物件（`FillPlan`、`RenameOutcome`、
  `StructuralShift`）；可變出參讓計數在呼叫端看起來像順手加一，反而更容易漏。
- **`.` 保持沉默，只在 ADR 記「重播不報」**：拒絕。存檔後 Excel 用未位移的參
  照算出錯值，這是唯一真正的資料風險，而 `.` 是最常用的鍵。
- **`.` 在 commit 之後自己寫狀態**（照 `confirm_edit` 的「精度損失」先例）：
  拒絕。它會蓋掉落格錯誤那一行，還要重建接縫已有的基句；正是這個候選要收掉
  的東西。
- **尾註用 `；` 揭露接法**：拒絕。三條路徑的尾註是括號形式，同一句話不該有兩
  種標點。
- **擴文法（整欄 `A:A`、3-D、結構化參照）**：延後。那是另一個功能，會改三條
  已上線路徑的行為與 ADR-0021／0043 的驗收；`SUMIF(A:A,…)` 這類合法公式讀起
  來像「檔案壞了」的措辭問題另案。
- **新模組 `formula_move.rs`**：拒絕。它只會 import `formula` 自己；gate、
  `splice_refs` 與 `Rewrite` 都是語法的事，`formula.rs` 就是它的家。

## Consequences

- 檔案：`src/formula.rs`（`Rewrite`、`rewrite_refs`、`shift_refs` 的回傳型
  別）、`src/app.rs`（`Report`、`write_report`、`commit_cell`、`paste_area`、
  `repeat_edit`）、`src/fill.rs`、`src/structural.rs`、`src/status.rs`
  （`skipped_note`）。
- 介面：`shift_refs` 的呼叫端由 `Some`／`None` 改讀 `.text` 與
  `.unparsable`；`formula.rs` 的單元測試改斷言形狀（行為不變）。
- 不變：四條路徑「保留原文」的政策與格內容；三條多格路徑的文案與 log；
  `splice_refs`、`reference_sites`、`SiteRewrite` 與結構調整的分支。
- 測試：`formula.rs` 的位移測試改回傳型別並補「不可解析不呼叫 closure」；
  `src/tests/history.rs` 新增重播不可解析公式的一條；`modes.rs`（貼上）、
  `fill.rs`（填滿）、`cmdline.rs`（改名）三條一字不改，作為「行為沒變」的證
  明。
- 文件：`docs/agents/module-map.md` 的 `formula.rs` 一列在落地時補
  `rewrite_refs`／`Rewrite`；GLOSSARY 不加詞——「無法解析」是錯誤條件，不是
  領域語言。
- 新成本：`Report::Single` 多一個欄位與一則尾註；`.` 成功時唯一的狀態就是這
  則尾註。

## 驗收

- `./scripts/check.sh` 綠。
- `./scripts/pty_accept.py scripts/pty_cases/repeat_unparsable_formula.py`：
  `i` 打 `=SUMIF(A:A,A1,B:B)`、Enter、`.`，狀態列整行含尾註。
- `./scripts/check_pty.sh` 全套通過（既有案例一字不改）。

## 未涵蓋

- 整欄／3-D／結構化參照的文法：這一輪不擴。
- 「無法解析」對合法 Excel 公式的措辭（`SUMIF(A:A,…)` 讀起來像檔案壞了）。
- 貼上／填滿／結構調整不報落格 `#VALUE!` 的那一半。
- 重播的尾註不進 log；要不要 `WARN` 另案。

## 後記（落地，2026-12-07）

- 實作兩個 commit：`5e63bc5` 把退路收成 `Rewrite`／`rewrite_refs`（四條路
  徑，無行為變化），`6d339c4` 讓重播接上尾註（`Report::Single.skipped`、
  `status::skipped_note`、pty case）。`shift_refs` 保留原名，只換回傳型別。
- 審查後修了一處真偏離：尾註原本跟著 `report_error` 進了 `ERROR` log；現在
  接縫用 `report_with` 分成兩句，狀態列有尾註、log 沒有（§3 的「log 不變」因
  此成立）。
- Status 行原本寫「ADR 先落地」；`scripts/pty_cases_test.py` 要求 ADR 引用的
  case 檔先存在，所以 docs commit 排在實作之後。內容是實作前審過的版本，決策
  未改。
- 測試：`./scripts/check.sh` 綠（1,674 條測試、71 條 scripts 自測）；
  `./scripts/pty_accept.py scripts/pty_cases/repeat_unparsable_formula.py` 5
  個檢查通過；`modes.rs`（貼上）、`fill.rs`（填滿）、`cmdline.rs`（改名）三
  條一字不改。
- 行數（`survey.py lines`）：`app.rs` 生產 5,543、`formula.rs` 生產 2,412。
- 文件：`docs/agents/module-map.md` 的 `formula.rs` 與 `status.rs` 兩列補
  `rewrite_refs`／`Rewrite` 與 `skipped_note`／`with_skipped_note`；GLOSSARY
  未動。ADR-0054 的 Status 行加註，並補 §後續（`Report::Single` 的形狀）。
