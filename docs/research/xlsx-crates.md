# 研究：xlsx 檔案格式 crates（Rust）

- 研究日期：2026-10-08
- 對應票：`#3「研究 xlsx 檔案格式 crates」`
- Map：`#1「[Wayfinder Map] Rust TUI 試算表 App（Excel MVP）+ 可開關 Vim 操控」`
- 方法：只認 primary sources（crates.io API、docs.rs、GitHub 源碼/README、官方 spec）。每個 claim 下方附來源連結。

## TL;DR（推薦）

- **讀：`calamine`；寫：`rust_xlsxwriter`。讀寫拆成兩個 crate。**
- 只有當 MVP 需要「打開既有檔 → 改幾個格 → 存回同一檔且保留原樣式/公式」時，才改用 **`umya-spreadsheet`**（讀寫一體，但有效能與 API 文件成本）。
- **`excelize` 系不出現在推薦組合**：Go 版 `qax-os/excelize` 很活躍但不是 Rust crate；Rust 版 `excelize 0.0.1`（2024-06-22 單一版本，repo 連結已失效）不可用於生產。
- 版本 pin（精確版，見 §版本 pin 建議）：`calamine = "=0.36.1"`、`rust_xlsxwriter = "=0.99.1"`；備選 `umya-spreadsheet = "=3.1.0"`。

## 候選一覽

| crate | 版本（調查時最新） | 讀 | 寫 | 授權 | 維護狀態（調查時） |
|---|---|---|---|---|---|
| `calamine` | 0.36.1（2026-07-27） | ✅ | ❌（唯讀，官方明說） | MIT | 活躍：push 2026-09-02，★2.4k，open issues 54 |
| `rust_xlsxwriter` | 0.99.1（2026-09-14） | ❌（只寫新檔，不能改既有檔） | ✅ | MIT OR Apache-2.0 | 活躍：push 2026-10-01，open issues 僅 4 |
| `umya-spreadsheet` | 3.1.0（2026-08-17） | ✅（xlsx/xlsm，另有 lazy_read） | ✅（xlsx/xlsm、csv，支援密碼寫入） | MIT | 活躍但 issue 積壓：push 2026-10-05，open issues 78 |
| `excelize`（Rust，`xuri/exelize-rs`） | 0.0.1（2024-06-22，僅此一版） | 號稱讀寫 | 號稱讀寫 | BSD-3-Clause | **實質停滯**：2 年以上無新版，repo 連結已 404，總下載僅 ~2k |

各欄位的來源見下面各節。

## 1. calamine（讀）

- 定位是「純 Rust 的 Excel/OpenDocument 試算表**讀取**器」。
  - 來源：[crates.io 描述 "An Excel/OpenDocument Spreadsheet reader … in pure Rust"](https://crates.io/crates/calamine)；[docs.rs crate 文件 "pure Rust library to read Excel and OpenDocument Spreadsheet files"](https://docs.rs/calamine/latest/calamine/)；[GitHub About "A pure Rust Excel/OpenDocument SpreadSheets file reader"](https://github.com/tafia/calamine)。
- 支援讀取的格式：`xls`、`xlsx`、`xlsm`、`xlsb`、`xla`、`xlam`、ODS。
  - 來源：[GitHub README "Description" 節](https://github.com/tafia/calamine)；[`Xlsx` 結構體註明 "Xlsx, Xlsm, Xlam"](https://docs.rs/calamine/latest/calamine/)。
- **唯讀，不支援寫檔**（官方 "Unsupported" 節第一條即 "no support for writing excel files, this is a read-only library"）。
  - 來源：[GitHub README "Unsupported" 節](https://github.com/tafia/calamine)。
- 不讀取額外內容：格式（formatting）、Excel 參數、加密元件等不支援；重點放在讀 cell **值**與 **VBA**。
  - 來源：[同上 "Unsupported" 節](https://github.com/tafia/calamine)。
- 公式：可讀公式字串（`worksheet_formula`）與快取值（`Data` / `XlsxCellFormula` 含 cached value + formula text），**不做公式求值**（求值不在其範圍；讀到的是 Excel 存下的快取值）。
  - 來源：[docs.rs `worksheet_formula` 範例 "Now get all formula!"](https://docs.rs/calamine/latest/calamine/)；[`XlsxCellFormula` "containing both cached/literal value and expanded formula text"](https://docs.rs/calamine/latest/calamine/)；[`expand_shared_formula` 僅做 shared-formula 展開](https://docs.rs/calamine/latest/calamine/)。
- 多工作表：支援（`sheet_names`、`worksheet_range("Sheet1")`、`open_workbook_auto` 依副檔名自動判斷）。
  - 來源：[docs.rs 範例](https://docs.rs/calamine/latest/calamine/)。
- 其他讀取能力：VBA project（`vba_project`）、defined names（字串形式）、`picture` feature 可讀圖片原始資料（optional feature，預設關）。
  - 來源：[docs.rs "Examples" 與 "Crate Features"](https://docs.rs/calamine/latest/calamine/)。
- 效能：作者自測 1M 列 × 41 欄（186MB xlsx）讀取約 25.3s（hyperfine，Ryzen 9 5900X），約 1.12M cells/s；同條件比 Go excelize 快 1.75×、ClosedXML 快 7×、openpyxl 快 9.4×。另支援 xlsx/xlsb lazy loading（`with_header_row` 對 xlsx/xlsb 可延遲載入）。
  - 來源：[GitHub README "Performance/Benchmarks"](https://github.com/tafia/calamine)；[docs.rs "Reader: With header row" 段](https://docs.rs/calamine/latest/calamine/)。
- 維護：82 個版本，最新 0.36.1（2026-07-27）；GitHub ★2444、fork 260、open issues 54，最近 push 2026-09-02；owner 含 `tafia`、`jmcnamara`、`Expurple`。
  - 來源：[crates.io API](https://crates.io/api/v1/crates/calamine)；[GitHub API/tafia/calamine](https://api.github.com/repos/tafia/calamine)；[docs.rs Owners/Dependencies 節](https://docs.rs/calamine/latest/calamine/)。
- 授權：MIT。
  - 來源：[docs.rs 頁面標示 MIT](https://docs.rs/calamine/latest/calamine/)；[crates.io license 欄位 MIT](https://crates.io/api/v1/crates/calamine)。
- 依賴（預設）：`zip`、`quick-xml`、`encoding_rs`、`codepage`、`byteorder`、`atoi_simd`、`fast-float2`、`log`、`serde`（chrono 等為 optional）。
  - 來源：[docs.rs Dependencies 節](https://docs.rs/calamine/latest/calamine/)。

## 2. rust_xlsxwriter（寫）

- 定位是「把 Excel 2007+ `.xlsx` **寫出來**的函式庫」，強調效能與與 Excel 產出的一致性（fidelity）。
  - 來源：[docs.rs crate 文件首段](https://docs.rs/rust_xlsxwriter/latest/rust_xlsxwriter/)；[GitHub README 首段](https://github.com/jmcnamara/rust_xlsxwriter)。
- **只能寫新檔，不能讀取或修改既有檔**（"It cannot be used to modify an existing file" / "Write only … not reading or modifying"）。
  - 來源：[docs.rs 首段與 Motivation 節](https://docs.rs/rust_xlsxwriter/latest/rust_xlsxwriter/)；[GitHub README 同段](https://github.com/jmcnamara/rust_xlsxwriter)。
- 多工作表：支援（`Workbook::add_worksheet`，範例寫多型別資料到多表）。
  - 來源：[docs.rs Example](https://docs.rs/rust_xlsxwriter/latest/rust_xlsxwriter/)。
- 樣式：完整 cell formatting（字體/邊框/對齊/數字格式/合併儲存格/rich string/theme）。
  - 來源：[docs.rs "Full cell formatting support" 與 `Format` 文件](https://docs.rs/rust_xlsxwriter/latest/rust_xlsxwriter/)。
- 公式：**寫入公式字串，不計算結果**。預設存 `0` 當公式結果並設全域重算旗標，Excel 開啟時重算；不具重算能力的檢視器只會看到 `0`。可用 `Formula::set_result` / `set_formula_result` 自填快取值；另支援 dynamic array、LAMBDA、`_xlfn.` 前綴等 Excel 365 語義（公式一律用英文函數名＋逗號分隔）。
  - 來源：[docs.rs `Formula` 文件 "Formula Results" 節](https://docs.rs/rust_xlsxwriter/latest/rust_xlsxwriter/struct.Formula.html)；[同頁 Dynamic Array / LAMBDA / future functions 節](https://docs.rs/rust_xlsxwriter/latest/rust_xlsxwriter/struct.Formula.html)。
- 其他寫入能力：圖表、條件格式、資料驗證、註解、textbox/checkbox、sparkline、圖片（PNG/JPEG/GIF/BMP）、autofilter、Table、defined names、巨集支援、serde 序列化、大檔 constant-memory 模式。
  - 來源：[docs.rs 支援清單](https://docs.rs/rust_xlsxwriter/latest/rust_xlsxwriter/)。
- 效能：作者稱接近同門 C 版（libxlsxwriter），Rust 版約為 C 版 1.14× 時間、比 Python XlsxWriter 快 3.81×；另有 `constant_memory`、`zlib`、`zmij` 等加速選項。
  - 來源：[docs.rs Performance 節](https://docs.rs/rust_xlsxwriter/latest/rust_xlsxwriter/)；[Crate Features（`zlib` 快 1.5×、`zmij` 快 ~10%）](https://docs.rs/rust_xlsxwriter/latest/rust_xlsxwriter/)。
- 維護：127 個版本，最新 0.99.1（2026-09-14）；GitHub 最近 push 2026-10-01，open issues 僅 4；作者 John McNamara 同時維護 C/Python/Perl 姐妹庫，bugfix 會互相同步；另有 [Roadmap issue #1](https://github.com/jmcnamara/rust_xlsxwriter/issues/1)。
  - 來源：[crates.io API](https://crates.io/api/v1/crates/rust_xlsxwriter)；[GitHub API/jmcnamara/rust_xlsxwriter](https://api.github.com/repos/jmcnamara/rust_xlsxwriter)；[docs.rs Motivation "A family of libraries"](https://docs.rs/rust_xlsxwriter/latest/rust_xlsxwriter/)。
- 授權：MIT OR Apache-2.0。
  - 來源：[docs.rs 頁面標示](https://docs.rs/rust_xlsxwriter/latest/rust_xlsxwriter/)；[crates.io license 欄位](https://crates.io/api/v1/crates/rust_xlsxwriter)。
- 依賴（預設）：只有 `zip`；其餘（serde/chrono/jiff/polars/ssfmt/tempfile 等）全是 optional features。
  - 來源：[docs.rs Dependencies 與 Crate Features](https://docs.rs/rust_xlsxwriter/latest/rust_xlsxwriter/)。

## 3. umya-spreadsheet（讀寫一體）

- 定位是「純 Rust 讀寫 xlsx」的函式庫。
  - 來源：[crates.io 描述 "read and write xlsx file"](https://crates.io/crates/umya-spreadsheet)；[docs.rs crate 文件 "reading and writing Microsoft Excel (xlsx) files"](https://docs.rs/umya-spreadsheet/latest/umya_spreadsheet/)；[GitHub README "read and write xlsx file"](https://github.com/MathNya/umya-spreadsheet)。
- 讀：`reader::xlsx::read`（xlsx/xlsm）＋ `lazy_read`（延遲載入 worksheet，大檔加速）；寫：`writer::xlsx::write`（xlsx/xlsm）＋ csv 寫出；支援帶密碼寫入（`write_with_password`/`set_password`）。
  - 來源：[GitHub README Support Status 表與 Usage 節](https://github.com/MathNya/umya-spreadsheet)；[docs.rs reader/writer 範例](https://docs.rs/umya-spreadsheet/latest/umya_spreadsheet/)。
- 樣式：讀寫皆支援（cell `style`/`style_mut`，`Style` 結構體；README 支援表列 cell style / columns / rows 為 read+edit）。
  - 來源：[docs.rs `Cell::style/style_mut/set_style` 與 `Style` 文件](https://docs.rs/umya-spreadsheet/latest/umya_spreadsheet/structs/struct.Cell.html)；[GitHub README Support Status 表](https://github.com/MathNya/umya-spreadsheet)。
- 公式：cell 層級保留公式（`formula`/`set_formula`/`is_formula`、shared-formula index、formula result setters），讀寫往返不丟公式字串；**同樣不做公式求值**（result 需自行設或由 Excel 重算）。
  - 來源：[docs.rs `Cell` 方法清單（含 `set_formula_result_number/bool/string/error/blank/default`）](https://docs.rs/umya-spreadsheet/latest/umya_spreadsheet/structs/struct.Cell.html)。
- 多工作表：支援讀/新增/複製（`new_sheet`、clone + `add_sheet`）。
  - 來源：[docs.rs 範例](https://docs.rs/umya-spreadsheet/latest/umya_spreadsheet/)。
- 其他：圖表/圖片/drawing/OLE 讀寫（作者註明 drawings/OLE "Still might be inconvenient"）、列欄插入刪除、超連結、rich text、自動欄寬。
  - 來源：[GitHub README Support Status 表](https://github.com/MathNya/umya-spreadsheet)。
- 效能與成本（相對劣勢，需列為選型理由）：
  - 預設依賴約 20 個（含 `quick-xml`、`zip`、`chrono`、`jiff`、`encoding_rs`、`fancy-regex`、`html5gum`、`aes`/`cbc`/`cfb`/`hmac`/`md-5`/`sha2` 等），遠多於 rust_xlsxwriter（預設僅 `zip`）與 calamine（~9 個）。
    - 來源：[docs.rs Dependencies 節三方對照](https://docs.rs/umya-spreadsheet/latest/umya_spreadsheet/)、[calamine 依賴](https://docs.rs/calamine/latest/calamine/)、[rust_xlsxwriter 依賴](https://docs.rs/rust_xlsxwriter/latest/rust_xlsxwriter/)。
  - API 文件覆蓋率僅 6.76%（對照 calamine 99.71%、rust_xlsxwriter 100%），找 API 主要靠源碼與 README。
    - 來源：[各 docs.rs 頁面 "…% of the crate is documented"](https://docs.rs/umya-spreadsheet/latest/umya_spreadsheet/)。
  - 全量 DOM 式模型（整本 workbook 載入記憶體），大檔需用 `lazy_read` 緩解；open issues 78 件（對照 rust_xlsxwriter 僅 4 件），往返保真度的邊界 case 較多。
    - 來源：[GitHub README lazy reader 說明](https://github.com/MathNya/umya-spreadsheet)；[GitHub API open_issues_count](https://api.github.com/repos/MathNya/umya-spreadsheet)。
- 維護：89 個版本，最新 3.1.0（2026-08-17）；最近 push 2026-10-05；注意 3.0.0 有 breaking changes（2.x → 3.x 需看 migration 頁，API 有 deprecated 改名如 `get_value` → `value`）。
  - 來源：[crates.io API](https://crates.io/api/v1/crates/umya-spreadsheet)；[GitHub API](https://api.github.com/repos/MathNya/umya-spreadsheet)；[GitHub README "Version 3.0.0 … breaking changes"](https://github.com/MathNya/umya-spreadsheet)；[docs.rs `get_value` deprecated 標註](https://docs.rs/umya-spreadsheet/latest/umya_spreadsheet/structs/struct.Cell.html)。
- 授權：MIT。
  - 來源：[docs.rs 頁面標示 MIT](https://docs.rs/umya-spreadsheet/latest/umya_spreadsheet/)；[crates.io license 欄位 MIT](https://crates.io/api/v1/crates/umya-spreadsheet)。
- 下載量級（參考）：總下載 calamine ~14.5M、rust_xlsxwriter ~5.0M、umya ~1.3M（recent 下載亦同順序）。
  - 來源：[crates.io API 三 crate `downloads`/`recent_downloads`](https://crates.io/api/v1/crates/calamine)。

## 4. excelize 系

- Go 版 `qax-os/excelize`：非常活躍（★約 21k，調查日當天仍有 push，open issues 140），BSD-3-Clause，但它是 **Go 函式庫**，本 Rust TUI 專案無法直接依賴（要用就得 FFI/子程序，不值得）。
  - 來源：[GitHub API/qax-os/excelize](https://api.github.com/repos/qax-os/excelize)；[qax-os/excelize](https://github.com/qax-os/excelize)。
- Rust 版 `excelize 0.0.1`：作者同為 xuri，自述為 Rust 讀寫 XLAM/XLSM/XLSX/XLTM/XLTX，但**只有 2024-06-22 的一版**、總下載約 2k，且其 crates.io 登記的 repo 連結（`github.com/xuri/exelize-rs`，注意拼字）**已無法存取（404）**。
  - 來源：[crates.io API（`max_version 0.0.1`、`num_versions 1`、`downloads 2067`、`repository https://github.com/xuri/exelize-rs`）](https://crates.io/api/v1/crates/excelize)；[版本 API（2024-06-22、BSD-3-Clause）](https://crates.io/api/v1/crates/excelize/0.0.1)；[GitHub 該 repo 404](https://github.com/xuri/exelize-rs)。
- 結論：excelize 系**不列入推薦**；若日後其 Rust 版恢復維護再重估。

## 比較矩陣（xlsx 視角）

| 能力 | calamine 0.36.1 | rust_xlsxwriter 0.99.1 | umya-spreadsheet 3.1.0 |
|---|---|---|---|
| 讀 xlsx | ✅（另含 xls/xlsb/ods） | ❌ | ✅（xlsx/xlsm + lazy） |
| 寫 xlsx | ❌ | ✅（僅新檔） | ✅（可改既有檔後存回） |
| 多工作表 | 讀 ✅ | 寫 ✅ | 讀寫 ✅ |
| 樣式讀 | ❌（官方明說不讀 formatting） | —（寫 ✅ 完整） | ✅ |
| 公式讀 | ✅（字串＋快取值，不求值） | — | ✅（字串＋result，不求值） |
| 公式寫 | — | ✅（字串，不求值，存 0＋重算旗標） | ✅ |
| 圖表/圖片 | 圖片僅 raw（picture feature） | ✅ 寫 | 讀寫 ✅（部分不便） |
| 密碼/加密 | ❌（明說不讀加密元件） | VBA/巨集支援（寫巨集），非加密讀 | ✅ 密碼寫入 |
| 效能取向 | 讀最快（作者 bench 第一） | 寫快＋constant_memory | DOM 全載，較重 |
| 文件完整度 | 99.71% | 100% | 6.76% |
| 授權 | MIT | MIT OR Apache-2.0 | MIT |

## 推薦組合

1. **預設組合（推薦）：`calamine`（讀）＋ `rust_xlsxwriter`（寫）。**
   - 理由：兩者都是各自單一職責裡最快/最完整、維護最健康（rust_xlsxwriter open issues 僅 4 件）、授權皆寬鬆且相容（MIT / MIT-or-Apache-2.0）。TUI 試算表 MVP 的資料流（載入值 → 記憶體 grid → 存新檔）正好切在兩者的能力邊界上，不需要往返保真。
   - 代價：**不做「原地編輯存回」**。`rust_xlsxwriter` 不能開舊檔改完存回；存檔一律是「由記憶體模型寫出全新 xlsx」，原檔的樣式/圖表/巨集等不會保留（見 §MVP 不支援清單）。
2. **備選：`umya-spreadsheet` 單一 crate。**
   - 啟用條件：MVP 需求出現「必須保留使用者原檔樣式/公式/多表結構做往返編輯」。它是将來支援「開舊檔改完存回」的唯一純 Rust 選項。
   - 代價：依賴重、文件少、issue 積壓 78 件，大檔行為需用 `lazy_read` 驗證。建議只在 prototype 票實際量測後再決定。
3. **不採用**：Rust `excelize`（停滯＋repo 失效）；Go `excelize`（非 Rust，FFI 成本不合理）；`simple_excel_writer`/`xlsxwriter` 綁定等（功能遠少於 rust_xlsxwriter，且多需 C 依賴——本次未深入，因前三者已覆蓋需求；若需補查可另開票）。

## 版本 pin 建議

```toml
[dependencies]
# 精確 pin；升級一律手動、有變更日誌審查才動
calamine = "=0.36.1"
rust_xlsxwriter = "=0.99.1"
# 備選（啟用 umya 路線時才加入，同樣精確 pin）
# umya-spreadsheet = "=3.1.0"
```

- 用 `=` 精確 pin 而非 `^`／`"0.36"` 的理由：
  - 三者都還在 `0.x`（calamine、rust_xlsxwriter）或剛經歷 breaking 大版（umya 3.0.0 明示 breaking，`get_*` API 整批 deprecated 改名），minor bump 即可 breaking。
    - 來源：[umya README 3.0 breaking 聲明](https://github.com/MathNya/umya-spreadsheet)；[docs.rs deprecated 標註](https://docs.rs/umya-spreadsheet/latest/umya_spreadsheet/structs/struct.Cell.html)。
  - calamine 0.36.1（2026-07-27）、rust_xlsxwriter 0.99.1（2026-09-14）、umya 3.1.0（2026-08-17）皆是調查日（2026-10-08）前一個月內仍有上游活動的版本，夠新且經過一段沉澱。
    - 來源：[crates.io 各版本日期](https://crates.io/api/v1/crates/calamine)；[GitHub push 日期](https://api.github.com/repos/jmcnamara/rust_xlsxwriter)。
- feature 建議：`calamine` 先不開 `chrono`（日期先當浮點＋格式字串處理，等領域模型定義日期語義再開）；`rust_xlsxwriter` 先不開 `constant_memory`（MVP grid 小；大檔匯出需求出現再開）。
  - 來源：[calamine Crate Features](https://docs.rs/calamine/latest/calamine/)；[rust_xlsxwriter Crate Features](https://docs.rs/rust_xlsxwriter/latest/rust_xlsxwriter/)。

## MVP 不支援的 xlsx 特性清單（採用推薦組合時）

以下在推薦組合下**明確不支援**（括號註明是哪一側丟失；切到 umya 路線可部分收回，但邊界 case 仍須逐項驗證）：

1. 原檔樣式往返（字體/填色/邊框/數字格式）：讀側 calamine 不讀 formatting；寫側只能由 App 自己的模型重新指定。——[calamine Unsupported](https://github.com/tafia/calamine)
2. 原地修改存回（保留原檔其餘部分）：rust_xlsxwriter 只能寫新檔。——[rust_xlsxwriter 首段](https://docs.rs/rust_xlsxwriter/latest/rust_xlsxwriter/)
3. 公式求值：三個 crate 都不做計算引擎；讀到的是快取值，寫出的是 `0`＋重算旗標（非 Excel 開啟者如Viewer 會看到 0）。App 若要即時重算需**自建公式引擎**（另開票）。——[Formula Results](https://docs.rs/rust_xlsxwriter/latest/rust_xlsxwriter/struct.Formula.html)
4. 圖表、透視表、Slicer：讀側不讀；寫側僅 rust_xlsxwriter 圖表可新建，透視表無。——[calamine Unsupported](https://github.com/tafia/calamine)；[rust_xlsxwriter 支援清單（無 pivot）](https://docs.rs/rust_xlsxwriter/latest/rust_xlsxwriter/)
5. VBA/巨集往返：讀側 calamine 可讀 VBA 原始碼但 App 不執行；寫側 rust_xlsxwriter 僅「支援巨集」的寫出。一般 xlsx 往返會丟失巨集。
6. 加密/密碼保護檔的讀取：calamine 明說不支援加密元件；umya 僅支援「寫出時設密碼」。——[calamine Unsupported](https://github.com/tafia/calamine)；[umya README 僅有 write_with_password](https://github.com/MathNya/umya-spreadsheet)
7. 條件格式進階、共同編輯、列印排版細節、外部連結自動更新：超出 MVP，不支援（與 map Out of scope 一致）。
8. 舊格式寫出（xls/ods）：推薦組合寫側只有 xlsx；需要 ods 讀可用 calamine，需要 xls 寫則無（umya 寫側亦只有 xlsx/xlsm/csv）。

## 風險與後續驗證（給 prototype 票）

- 用真實 Excel 產的「含公式＋樣式＋中文＋多表」檔走一次 `calamine 讀 → rust_xlsxwriter 寫 → Excel 重開`，確認快取值/重算行為與中文無亂碼（`encoding_rs` 路徑）。
- 若走 umya 路線：量測萬～十萬格載入時間/記憶體（`read` vs `lazy_read`），並逐項確認樣式/公式往返。
- 公式引擎自建與否是最大未知數：本票結論是「io 層不提供求值」，引擎範圍另開票（對應 map "Not yet specified：公式函數清單"）。

## 來源索引（全部 primary）

- crates.io API：[calamine](https://crates.io/api/v1/crates/calamine)、[rust_xlsxwriter](https://crates.io/api/v1/crates/rust_xlsxwriter)、[umya-spreadsheet](https://crates.io/api/v1/crates/umya-spreadsheet)、[excelize](https://crates.io/api/v1/crates/excelize)（版本：[excelize 0.0.1](https://crates.io/api/v1/crates/excelize/0.0.1)）
- docs.rs：[calamine](https://docs.rs/calamine/latest/calamine/)、[rust_xlsxwriter](https://docs.rs/rust_xlsxwriter/latest/rust_xlsxwriter/)（[Formula](https://docs.rs/rust_xlsxwriter/latest/rust_xlsxwriter/struct.Formula.html)）、[umya-spreadsheet](https://docs.rs/umya-spreadsheet/latest/umya_spreadsheet/)（[Cell](https://docs.rs/umya-spreadsheet/latest/umya_spreadsheet/structs/struct.Cell.html)）
- GitHub：[tafia/calamine](https://github.com/tafia/calamine)、[jmcnamara/rust_xlsxwriter](https://github.com/jmcnamara/rust_xlsxwriter)（[roadmap #1](https://github.com/jmcnamara/rust_xlsxwriter/issues/1)）、[MathNya/umya-spreadsheet](https://github.com/MathNya/umya-spreadsheet)、[qax-os/excelize](https://github.com/qax-os/excelize)；失效連結：[xuri/exelize-rs](https://github.com/xuri/exelize-rs)（404）
- 底層spec（格式依據，io 正確性最終以它為準）：[ECMA-376 Office Open XML](https://www.ecma-international.org/publications-and-standards/standards/ecma-376/)（ISO/IEC 29500；crate 層未逐條對 spec，本票僅用其確認 xlsx 為 OOXML zip+xml 容器）

---
*本文件位於 throwaway 分支 `research/xlsx-crates`，依 map 規劃永不 merge，資產以 link 掛在 #3。*
