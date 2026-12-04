# 冒號命令：拼法、參數與 usage 收進 `command`

Status: accepted（2026-12-04 定案；由 `/grill-with-docs` 兩輪問答收斂，ADR 先
落地、實作另 commit。不改行為。渲染驗收：`./scripts/check_pty.sh` 全套一字不改
而過。）

## 背景

2026-12-04 的架構檢視候選 4：命令的語言分成三塊，每一塊各自回答同一件事。

- `vim::ColonCommand` 是 26 個無 payload 的拼法，`ColonCommand::parse` 只比對
  第一個 token；它不知道參數，也不產生錯誤句子。
- `AppState::exec_command` 是一個 22 臂的 match：它自己 `trim`、自己切詞、自己
  報「未知命令」，再為每個命令手寫參數檢查與政策（dirty、存檔、重複記錄、
  狀態列）。
- 參數語法有自己的具名 parser（`parse_enc_prefix`、`parse_write_args`、
  `parse_open_args`、`parse_mark_letter`、`sheet_ordinal_arg`、`sheet_ordinals`）
  與樣式維度的四個值 parser，外加 `:set`、`:freeze`、`:sheetnew`、
  `:sheetrename` 與各「無參數」命令的臨時閘。

錯誤有三種通道：free parser 回 `Err(String)`；`sheet_ordinal_arg` 與
`sheet_ordinals` 自己 `report_error`；arm 與 helper 也自己 `report_error`。
usage 文案因此有兩個家：`WRITE_USAGE`／`OPEN_USAGE` 常數，以及十餘處內嵌在
arm 與 helper 的字面。

直接測語法的只有 `every_colon_command_is_documented`：它靠 `#[cfg(test)]` 的
`ALL` 與 `help_needle` 把 enum 綁到 `vim::help_entries()`。六個 parser 沒有直接
測試；行為面由 `src/tests/cmdline.rs`（1,701 行；`survey.py lines`）與另外二十
多個測試檔以鍵盤、檔案與畫布驅動。想確認 `:w`／`:e` 的語法，得同時讀兩個模組
與那些端到端測試。

ADR-0062／0063 是同一種「一份事實換一個擁有者」；ADR-0064 把命令列的緩衝與
模式收進 `input`，語法本身仍是散的。候選 3 落地後缺口更清楚：`input` 擁有
「在哪裡打」，`command` 要擁有「打的是什麼」。

## Decisions

### 1. `command` 是冒號命令語言的唯一擁有者

新增 `src/command.rs`。它擁有：整行正規化與切詞、26 個拼法、每個拼法的參數
語法、值詞彙（色名表、對齊字、`:set` 名稱；編碼名稱的別名表屬 `encoding`，
這裡只呼叫 `FileEncoding::parse`）、usage 字串與錯誤事實。

不擁有：命令列緩衝與模式（`input`，ADR-0064）；執行、政策與副作用——dirty
檢查、存檔政策、重複記錄、狀態列、log、recovery 啟動、autosave 清理（`app`）；
說明目錄文案（`vim::help_entries`，ADR-0047）；工作表序號的「存在性」與樣式
套用（`app`）。

依賴：`command → {encoding, format, model}`；不得 import `app`／`ui`，以
`command_has_no_sibling_dependency` 的 `include_str!` 守門（照
`input_has_no_sibling_dependency`）。

### 2. 兩個型別：拼法與意圖

`ColonCommand` 是拼法表（26 個無 payload 的 variant）；`Request` 是意圖
（22 個帶資料的 variant）：`:w`／`:wq` 都是 `Write { quit }`、`:e`／`:e!` 都是
`Open { forced }`、`:new`／`:new!` 都是 `New { forced }`、`:q`／`:q!` 都是
`Quit { force }`，其餘一對一。`ColonCommand::request(rest)` 是一個 26 臂的窮盡
match，把拼法與參數換成 `Request` 或 `CommandError`。

對外只有一個解析入口：

```rust
pub(crate) fn parse(line: &str) -> Result<Option<Request<'_>>, CommandError>;
```

`Ok(None)` 是空白行（今天也是靜默 no-op）。payload 借位（`&str` 指向命令列的
`String`），不配置。

為什麼不是單一帶 payload 的 enum：`ALL` 與 `spelling()` 需要無 payload 的
variant 才能列舉；單一 enum 會讓「每個命令都在一覽裡」的清單退回手寫字串表，
正是今天 `ALL` 的弱點。`spelling()` 是窮盡 match（今天 `help_needle` 的位置），
新增拼法漏填編不過。

### 3. 參數規則照舊，連不一致一起凍結

切詞、路徑可含空白、`++enc=` 前綴、`:bg`／`:fg`／`:align` 裸命令只報告、
`:freeze off`、`:set` 的三組開關、`:mark` 的單一字母，全部逐字沿用。三處今天
就不一致的行為原樣保留、記在〈未涵蓋〉：

- `:q foo` 直接離開（`:q` 不看參數）；
- `:new ++enc=x` 把 `++enc=x` 當路徑（`:new` 沒有編碼選項）；
- `:e` 的 `++enc` 在非 CSV 是語法錯誤，`:w` 交給存檔政策報同一句話。

### 4. usage 只住 `command`；錯誤是一種型別

`CommandError` 有八個具名變體（`Unknown`、`Usage`、`NotANumber`、
`UnknownEncoding`、`EncodingNotCsv`、`BadColour`、`UnknownColour`、
`UnknownAlign`），`message()` 產生今天逐字相同的句子。`app` 只做
`report_error(err.message())`，不再有兩種通道。

「工作表 N 不存在」不是語法錯誤（那是活頁簿事實）：語法給 `usize`，`app` 檢查
`1..=sheet_count` 並報同一句話。

`編碼只適用於 CSV 檔` 與 `status::save_refusal` 的存檔版逐字相同；這輪不合併
（`command` 不 import `status`），記為已知重複。

### 5. 值詞彙進 `command`，`StyleDimension` 留一行委派

`FILL_COLORS`、`FONT_COLORS` 與四個樣式值 parser 搬進 `command`；
`StyleDimension::parse` 保留為一行委派（`command::parse_fill_spec(..)` 加上
`Fill::rgb` 轉換）。`exec_dimension` 是泛型，抽掉 `parse` 只會多一張對照表；
語法與色表在 `command`，`app` 只做型別轉換。`exec_dimension` 的錯誤型別由
`String` 改 `CommandError`。

### 6. `exec_command` 只剩序言與派送

序言留在 `app`：`take_cmd_bounds`／`finish_cmd` 是輸入工作階段的事實，且必須在
「未知命令」時也發生。之後一次 `command::parse`，再 `match` 22 個 `Request`（無
`_` arm）。每個 arm 只呼叫既有 helper（`exec_save`、`admit_and_apply`、
`run_style_command`、`exec_freeze`、`exec_merge`、`exec_unmerge`、`exec_fill`、
`exec_set`、`exec_sheet_rename`／`delete`／`move`、`exec_delmark`、`add_sheet`、
`set_mark`、`open_overlay`、`autofit_used_range`）；
政策與 `record` 呼叫原樣留 `app`（ADR-0056 §3 的記錄點不變）。

`run_style_command` 改收 `Option<&str>`：`None` 是裸命令（報告），`Some` 是帶規格
（套用），與今天同一個分派。

### 7. 說明目錄不動

`vim::help_entries()` 的 102 條、命令區 28 列與 `help_total_lines()` 都不動
（ADR-0047 §5：文案仍全取自目錄）。`every_colon_command_is_documented` 留在
`vim`，只改 import 與 `help_needle()`→`spelling()`；`ALL` 與 `spelling()` 都是
`#[cfg(test)]`，住在 parser 旁邊。`ALL` 漏項仍是靜默的（與今天相同）；
`spelling()` 的窮盡 match 至少保證每個拼法有名字。

### 8. 測試面

`command` 的模組測試是表驅動：26 個拼法各自換成一個 `Request`、拼法與
`spelling()` 的往返、參數的正規化與切詞、空白行、未知命令、每個帶參數命令的
usage 逐字、編碼前綴、序號 token 數、四個值 parser、八個錯誤的 `message()`，
以及依賴守門。既有行為測試的斷言不改：`src/tests/cmdline.rs` 與另外二十多個檔
是 parity 契約；只有 `cell_fill.rs`／`cell_font.rs` 的兩行註解改指
`command::*_COLORS`，另加一條序號優先序測試（見〈行為變更〉）。

## 行為變更

一處例外：**雙重錯誤輸入的訊息優先序**。序號的「不是數字」（語法）現在先於
「不存在」（活頁簿事實）：三張表時 `:sheetmove 9 x` 從 `工作表 9 不存在` 變成
`工作表編號必須是數字：x`；一張表時 `:sheetdelete 2 extra` 從 `工作表 2 不存在`
變成用法列。舊版在掃描 token 時逐個驗存在性，新版先答完語法（§4）再輪到事實。
`src/tests/structure.rs::syntax_errors_precede_sheet_existence_checks` 釘住新
次序；要恢復舊次序就得讓 `app` 解析序號 token，與 §4 的切分衝突。

其餘無差異：按鍵、畫面、狀態列、log、說明、檔案格式都不變；任何其他可見差異
都是 bug。驗收：`./scripts/check.sh` 綠，`./scripts/check_pty.sh` 全套一字不改
而過。

## Considered Options

- **單一帶 payload 的 `Request`（22 個 variant）**：拒絕。少一個型別，但「每個
  命令都在一覽裡」的清單要另寫一份手維護的字串表；今天 `ALL` 漏項是靜默的，
  這個弱點會擴大。
- **fn-pointer 派送表**：拒絕。丟掉 `match` 無 `_` arm 的編譯器強度
  （ADR-0055／0056 一貫的立場），也讓「新命令要回答什麼」從型別退成慣例。
- **把命令列緩衝與模式一起收進 `command`**：拒絕。ADR-0064 剛把緩衝放進
  `input`；`input` 不得 import `app`，重複擁有權只會讓兩邊維護同一份狀態。
- **只搬檢視點名的六個 parser（值詞彙留 `app`）**：拒絕。`:bg`／`:fg`／`:align`
  的值錯誤仍由 `app` 報，兩個報錯路徑只是換一批。
- **文案交給 `status.rs`**：拒絕。usage 是語法自己的事實；`status` 要組句就得
  抄一份動詞對照表，等於把語法分兩處。
- **說明目錄由 `command` 產生**：拒絕。ADR-0047 把目錄定為文案真相源，且行為
  凍結要求說明逐字不變；把 28 列搬過去換不到新的保證。
- **`parse(head, rest)` 由 `app` 切詞**：拒絕。切詞與「未知命令」是語法的
  一部分。
- **空白行回 `Err`**：拒絕。靜默是今天的行為，錯誤通道不該為非錯誤開洞。

## Consequences

- 新增 `src/command.rs`；`app.rs` 與 `vim.rs` 的生產行下降（`survey.py lines`
  量測：`app.rs` 5,886、`vim.rs` 1,511）。
- 新命令的成本：`ColonCommand` variant、`parse`（拼字→variant）、`spelling`、
  `request` arm、`Request` variant、`exec_command` arm、usage（有參數時）與一覽
  一列；前四項編譯器會要，usage 與目錄由測試要。與今天相比少一次手寫 parser，
  多一個 `Request` 變體與 dispatch arm，總編輯點數持平；換到的是語法可測與
  單一錯誤通道。
- `app` 刪除：六個具名 parser、四個樣式值 parser、兩個色表、兩個 usage 常數與
  十餘處內嵌字面、三處臨時閘與 `exec_command` 的切詞。`vim` 刪除
  `ColonCommand`、`ALL`、`help_needle`。
- 文件：`GLOSSARY.md` 新增〈冒號命令〉；`docs/agents/module-map.md` 新增
  `command.rs` 一列與依賴邊，並把「A `:` command」的起點改成 `command`（今天
  指到 `vim::CmdlineAction` 是錯的）；`CODING_STANDARDS.md` 新增 § Colon
  commands。
- ADR-0017／0056 的重複記錄點、ADR-0019 的開啟、ADR-0047 的目錄、ADR-0060 的
  對齊語意都不改。

## 未涵蓋

- 三處已知不一致的修正（`:q` 的多餘參數、`:new ++enc=`、`:e`／`:w` 的 CSV
  檢查位置）。
- `編碼只適用於 CSV 檔` 兩個字面合一。
- 序號訊息優先序的舊次序（見〈行為變更〉）：要恢復得讓 `app` 解析 token，與
  §4 的切分衝突。
- Ex 範圍語法（`:` 前的數字，例如 `:1,5d`）。
- `ALL` 的手維護弱點（與今天相同）。

## 後記（落地，2026-12-04）

- 新增 `src/command.rs`（`survey.py lines`：prod 766、test 369）：26 個拼法、
  22 個意圖、8 個錯誤變體、`Setting` 與四個值 parser。
- `app.rs` prod 5,886 → 5,633；`vim.rs` prod 1,511 → 1,341。`exec_command`
  只剩序言與 22 臂派送；六個具名 parser、四個樣式值 parser、兩個色表與十餘處
  usage 字面刪除；`StyleDimension::parse` 是 `command::parse_*_spec` 的一行
  委派。
- 生產行數淨增約 350：`survey.py lines` 把 doc 註解算進生產行，而
  `command.rs` 的每個拼法、意圖與 payload 都帶說明；少掉的是 `app`／`vim` 裡
  的 parser 與散落字面。
- 測試：`command` 的 12 條模組測試（表驅動）＋`structure.rs` 的
  `syntax_errors_precede_sheet_existence_checks`；既有 bin 與 CLI 測試全綠，
  `every_colon_command_is_documented` 只改 import 與 `help_needle()`→
  `spelling()`；`cell_fill.rs`／`cell_font.rs` 各改一行註解的常數名稱。
- `./scripts/check.sh` 綠（fmt、clippy `-D warnings`、全部測試、scripts 自測）；
  `./scripts/check_pty.sh` 全套一字不改而過。
