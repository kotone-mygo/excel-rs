# 讀取接縫：Workbook 組裝政策與格式來源分離

Status: accepted（實作見 #130；來源合約於 #190 擴充，見 ADR-0041；格式→讀取器的
表格住處由 ADR-0055 修訂，2026-11-24）

`io` 同時是磁碟邊界與讀取分派器，而 Workbook 的組裝政策散在四處：xlsx、xls、xlsb、ods 各自做「表名單為空→`Workbook::new()`」「`> MAX_SHEETS` 拒絕」「單表讀取失敗留空表」「`LoadSummary` 累加」。xls、xlsb、ods 反過來 import `io::{IoError, LoadSummary, open_reader, load_formula_cell}`，而 `io` 又在讀取時呼叫它們：adapter 依賴呼叫它的分派器。xlsx 與 CSV 的 loader 更直接住在 `src/io.rs` 裡。

代價是可見的：同一個政策有四份實作，`xls.rs` 的模組註解甚至寫著「政策沿用 xlsx loader」卻只能自己再寫一次；新增一個格式要重新回答同一組問題。刪除測試也失敗：刪掉任一個 loader，其餘三個仍各自帶著那份政策；刪掉一個 loader 的 cap 檢查，那個格式的不變式就無聲消失。真正的 seam 存在（五條 reader 路徑），但沒有介面。

本 ADR 把「Workbook 組裝」升成一個模組：`src/load.rs` 擁有來源合約、四項組裝政策、摘要合併、讀取錯誤分類與共用的讀取 helper。格式模組只提供「表名與一次一張表的 Cells」；它們依賴 `load` 的合約，不再依賴分派器。副檔名分派、檔首嗅探與 mismatch 升級留在 `io`，因為那是「這個檔案是什麼」的知識，不是組裝政策。使用者可見行為完全不變。

## Decisions

- **模組與依賴**：新增 `src/load.rs`，持有 `Source`、`SheetLoad`、`Loaded`、`assemble`、`LoadSummary`、`CsvTruncation`、`LoadError`、`load_formula_cell`、`data_to_value`、`data_ref_to_value`、`open_reader`、`classify_reader_error`、`too_many_sheets_error`。新增 `src/xlsx.rs`，把 xlsx source 搬出 `io`；CSV source 進 `src/csv.rs`；xls／xlsb／ods 留在原檔改成 source 型別。依賴方向固定為 `io → {load, 各格式 source}`、`各格式 source → load`、`load → {model, formula, text}`；`load` 不得 import `io` 或任何格式模組，以 `load_has_no_format_dependency` 釘住。這個方向只約束生產碼：格式模組的 `#[cfg(test)]` 仍可 import `crate::io` 的 fixture helper、寫入器與分派入口，直到 card 02 的 test-support 整併。xlsx 的串流路徑與直接 `Formula::new` 留在 xlsx source（ADR-0025）。
- **來源合約**：拉式、兩個方法。`fn sheet_names(&mut self) -> Vec<String>`；`fn read_sheet(&mut self, name: &str) -> Result<SheetLoad, LoadError>`，`SheetLoad { worksheet: Worksheet, summary: LoadSummary }`。來源只回一張表，不能回 `Workbook`、不能自己套 cap 或空簿兜底。`assemble(&mut dyn Source)` 依序：表名單空→`Workbook::new()`；`> MAX_SHEETS`→`too_many_sheets_error`；逐表 `read_sheet`，`Err`（單表失敗用 `LoadError::Sheet` 這個無 payload 的訊號）留一張同名的空表、`Ok` 收下該表並把它的 summary merge 進總摘要。摘要合併＝`dropped_formulas` 相加、`truncation` 旗標 OR；容忍的 rollback 因此由型別保證，失敗的表不會洩漏計數。
- **分派與嗅探**：`io::load_workbook_with_summary` 依 `Format::from_path` 建 source、交給 `assemble`；非 CSV 在開 reader 前先做檔首容器比對，失敗後才把 `Parse` 升級成 `Mismatch`（ADR-0028 的規則不變）。CSV 維持不在分派前嗅探，二進位防呆留在 `csv::read_rows`。`io::load_workbook` 保留為回傳 `Workbook` 的薄包裝，供 recovery 與既有測試。（2026-11-24 修訂：格式→讀取器的表搬進 `format::Format::reader`，`io` 仍擁有開檔、嗅探與 mismatch 升級；見 ADR-0055。）
- **錯誤**：`LoadError` 擁有讀取分類（`Read`／`Sheet`／`Parse`／`Password`／`CsvNotUtf8`／`Mismatch` 與 `log_detail`）；`io::IoError` 收斂成寫入與檔案清理（`Write`／`Read`），不再有活頁簿讀取變體。`apply_recovery` 回 `RecoveryError { Load(LoadError), Io(IoError) }`，`Display` 轉內層，既有字串不變；三選行為不變。
- **公式**：非 xlsx 的公式正規化後一律走 `load::load_formula_cell`（空字串、正規化失敗、parse 失敗→只有值並計數）；xlsx 保留串流與直接 `Formula::new`，不經過守門（ADR-0025、ADR-0028）。`SheetLoad` 的 summary 讓 dropped 計數跟著表回傳，失敗的表不計入。
- **CSV**：`CsvSource::open(path, limits)` 在開檔時 parse 並建好唯一一張表（檔名去副檔名、清掉非法字元、截到 31 字），`read_sheet` 交出該表與 truncation；production 的 limits 仍是模型上限，測試可注入小上限。CSV 的空檔仍是一張以檔名命名的表，不是 `Workbook::new()` 的 `Sheet1`（ADR-0020）。
- **測試**：`load.rs` 以 `FakeSource` 釘住四項政策與摘要合併（空表名單、cap、單表 `Err`→空表、`Ok` 才 merge、CSV truncation OR、預設摘要），並收攏 `load_formula_cell` 的守門測試與 value mapping 測試。既有格式 fixture 測試保留為接線測試；直接呼叫私有 CSV loader 的 limit 測試搬進 `csv.rs`。xls／ods 的「單表損壞→整檔失敗」測試保留——那是 dense reader 的誠實結果，不是容忍政策。
- **清理**：刪 xlsx 的第二道 `out.sheets.is_empty()`（表名非空時不可能成立）與 ods 的 `Value::Empty` 跳過（`used_cells()` 已濾掉，`Worksheet::set` 也會刪除預設格）。`load_workbook` 的 `allow(dead_code)` 保留：`apply_recovery` 尚未接線。`data_to_value` 與 `data_ref_to_value` 維持兩份（`Data` 與 `DataRef` 輸入不同）。

## 行為變更

空清單。這是重構：對外字串、log 細節、`LoadSummary` 內容、單表容忍、錯誤分級、開檔成功／失敗的判斷都與今日相同。`Loaded`、`LoadError`、`RecoveryError` 是 crate 內的型別形狀，不是使用者可見差異。任何使用者看得到的差異都是 bug。

## Considered Options

- **closure 版 `assemble(names, read_sheet)`**：拒絕。介面更小、沒有新型別，但沒有具名合約；下一個格式要學的是回呼簽名與「`Err`＝留空表」的口頭 invariant，而不是一個可以實作、可以假造的 trait。五個 adapter 已足以讓這個 seam 是真的。
- **推式 sink（`begin_sheet`／`cell`／`end_sheet`）**：拒絕。容忍需要 per-sheet 緩衝與 rollback；稀疏 `Worksheet` 本來就是串流累加器，推式只多一層儀式，行為不變。
- **把分派與嗅探也搬進 `load`**：拒絕（延後）。會得到單一讀取入口，但要改 app、recovery 與數十處測試呼叫點，且 `io` 的職責要重新定義；ADR-0028 的分派表是已接受的決策，這輪只搬組裝政策。若之後仍值得，另開決策。
- **CSV 暫留分派層**：拒絕。CSV 是分派器裡最明顯的 if 特例，留著就讓下一個文字類格式照抄；它的 source 只是把既有的 eager parse 包成合約。
- **嚴格原樣搬移、不清死碼**：拒絕。死碼會被複製進新 source，之後更難辨認；這兩處的刪除已由現有測試與 `used_cells()`／`Worksheet::set` 的語意證明安全。
- **`data_to_value`／`data_ref_to_value` 合一**：延後。要對 calamine 的 `Data` 與 `DataRef` 加一層抽象，換不到行為或區域性好處；是獨立的整併決策。

## Consequences

- 刪除：`io::{load_csv_workbook, csv_sheet_name, load_xlsx_workbook}` 與四份組裝政策；`io::IoError` 的讀取變體搬進 `LoadError`；xlsx 第二道空檢查；ods 的 `Value::Empty` 跳過。舊入口不得與新入口並存。
- ADR-0028 的實作名稱（`io::load_xlsx_workbook`、`io::load_csv_workbook`、`io::load_formula_cell`）與「`io` 模組的 loader 單元測試」位置由本 ADR 修訂；它的決策（副檔名分派、cap 在讀取前、非 xlsx 公式守門、三級錯誤、唯讀邊界）全部不變。
- 下一個格式的代價是一個 source 型別（`sheet_names`＋`read_sheet`）加一列分派；它拿不到 cap、空簿兜底或摘要合併，也不該拿。（2026-11-24 修訂：那一列現在是 `Format::reader` 的一列，漏了編不過；見 ADR-0055。）
- `io` 變薄：分派、嗅探、mismatch 升級、寫入、autosave、復原；讀取分類與 helper 在 `load`。
- `apply_recovery` 的錯誤型別變成 `RecoveryError`；三選的使用者可見字串不變。
- 測試面：`load` 的政策套件用 `FakeSource`，不需要 fixture；格式的 fixture 測試仍是接線契約。card 02 的測試拆分與 test-support 整併不在本 ADR。
- `load` 的依賴方向由 `load_has_no_format_dependency` 釘住（鏡像 `model_has_no_sibling_dependency`）；只約束生產碼，格式模組的測試 import 例外記在 Decisions。
- `CODING_STANDARDS.md` 新增「Load seam」一節：審查者用「政策只在 `assemble`、新格式是一個 source、非 xlsx 走守門、`load` 不依賴 `io`／格式」這幾條，補上 ADR 與當下 review 之間的落差。

## 後續（#131）

2026-11-09：card 02 的測試拆分與 test-support 整併已完成。格式模組的 `#[cfg(test)]`
改 import `crate::test_support` 的 fixture helper、temp 路徑與 xlsx 內省；Decisions
與 Consequences 的「直到 card 02」例外結束，`load` 的生產碼依賴方向不變。原決策
保留為歷史記錄。

## 後續（#152）

2026-11-11：`apply_recovery` 已接線，不再是 dead code——`Recover` 用於取回、
`SaveAs` 用於另存，兩者都由 `app` 呼叫，對外字串與錯誤型別不變。
`RecoveryChoice::Discard` 是 autosave／recovery 叢集唯一保留的
`#[allow(dead_code)]`：spec #152 的 Testing Decisions 明文要求
`apply_recovery(Discard)` 與「先載後刪」的順序由 `io` 介面測試釘住，而 app 的
丟棄必須走編碼感知的 `apply_admitted_now`（用那次開啟的 `--encoding`／
`++enc=` 載主檔，且 `Admitted::New` 不讀檔），所以該變體只由 `io` 的介面測試
建構。這是刻意的 spec 例外，不是尚未接線的 scaffold；其餘 autosave／recovery
項目已無 allow（`src/model.rs` 的既存 allow 不在本叢集）。

另存還有一個由凍結介面造成的角落：`apply_recovery(SaveAs)` 若已寫出新檔，
卻在刪除暫存檔時失敗，app 會回報 `另存失敗`，實際上檔案已經寫出。這個失敗
可安全重試——手動輸入的既有路徑允許覆蓋，且暫存檔仍在。

## 後續（#190，2026-11-17）

來源合約多一個必填方法 `merge_support()`（`MergeSupport { Reads, Unavailable }`），
由 reader 宣告自己讀不讀得到合併；`assemble` 把它放進 `Loaded`，作為存檔揭露的
事實來源（ADR-0041）。這是「來源只提供表名與 Cells、政策只在 `assemble`」的擴充，
不是反轉：能力是 reader 對自己的宣告，合併的驗證／套用／上限仍只在 `assemble`；
`Format::reads_merges` 的副檔名抄本刪除。`Loaded` 的其餘欄位、摘要合併、錯誤分類
與依賴方向不變。
