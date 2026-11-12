# xlsx 串流讀取：開檔記憶體與已用格數成正比

Status: accepted（實作見 #113）

ADR-0024 把位址空間升到 Excel 全格之後，xlsx 讀取仍走 calamine 的 dense
`Range`：`worksheet_range`／`worksheet_formula` 會依非空格的 bounding box 配置
dense buffer（`Range::from_sparse`，`calamine-57011cf6/src/lib.rs:1032-1066`）。成本
與「有幾格有值」無關，而與「最遠兩格的矩形面積」成正比：50,000 × 300 的稀疏檔
是 1,500 萬格（實測峰值約 469 MiB），A1 與 XFD1048576 各一格則是 172 億格，
開檔直接 abort。ADR-0024 只能用存檔警告與文件揭露承擔這個限制。

要修的不是「上限不夠大」，而是「讀取路徑先展開成一塊矩形」。xlsx 本身是稀疏
的：`<sheetData>` 逐列、逐 `<c>` 串流，shared strings 與 styles 另外存在；
calamine 0.36 的 `Xlsx::worksheet_cells_reader`／
`XlsxCellReader::next_cell_with_formula` 正是這個形狀。把每一格直接寫進模型的
稀疏 `Worksheet`，記憶體就只與已用格數（加上 shared strings／styles）成正比，
極端 bounding box 不再有成本。

## Decisions

- **逐表、逐格串流**：`load_xlsx_workbook` 依 `sheet_names()` 逐表建立
  `XlsxCellReader`，迴圈呼叫 `next_cell_with_formula()`；每筆
  `XlsxCellFormula` 的絕對 `pos` 直接交給 `Worksheet::set`，不建立 bounding-box
  dense buffer、不加 range offset、也不做第二趟公式讀取。
- **shared strings 與 styles 留在記憶體**：`Xlsx::new` 仍載入兩者。成本與
  「唯一字串數／數字格式數」成正比，屬內容成本；不為省這塊自寫 XML reader。
- **型別語意不變**：`DataRef` 照舊 `Data` 的規則映射（Int/Float→Number、
  String/SharedString→Text、Bool、DateTime→Date、DateTimeIso 前 10 碼判日期、
  DurationIso→Text、Error、Empty）；日期判定繼續用 calamine 的 styles。xlsx
  字串不跑 `Cell::from_input`／`Cell::from_field`：CSV 的欄位分類（ADR-0026）
  只適用 CSV，`42`、`TRUE`、`=SUM(A1:A2)` 在 xlsx 裡維持文字。
- **公式語意不變**：calamine 回傳的公式原文不帶 `=`，寫進 `Formula` 前補上；
  空公式字串視為沒有公式（快取值非空仍是值格）。公式格保留檔案內快取值，快取
  為空也保留公式格。shared formula 的展開仍由 calamine 依串流順序完成（anchor
  先到先展開）。
- **空白 `<c>` 不進模型**：無值、無公式的格子在舊路徑也被 dense range 過濾；
  串流路徑以同樣規則跳過，不建立空 `Cell`。
- **非 worksheet 與讀不動的表照舊容忍**：chartsheet／dialogsheet 沒有
  `sheetData`，`worksheet_cells_reader` 回 `NotAWorksheet`，該表留成空表、開檔
  不失敗；空工作表（`<sheetData/>`）走同一個變體，結果相同。其他工作表讀取錯誤
  沿用舊 dense 路徑的容忍政策（`unwrap_or_default()`）：整表留空、開檔不失敗，
  不把單表損壞升級成整檔錯誤。
- **>32 表拒絕不變**：`sheet_names()` 仍在讀取前檢查 `MAX_SHEETS`，訊息為
  「工作表超過上限 32」。
- **移除存檔警告**：dense bounding box 不存在後，「重新開啟可能耗盡記憶體」的
  門檻（2,000 萬格）、判斷函式與狀態列組裝一併刪除；存檔成功只顯示
  `已存檔 <path>`。ADR-0024 的「讀檔限制誠實揭露」段落標為已由本 ADR 取代。
- **位址空間不變**：本 ADR 只改讀取路徑的記憶體形狀，不動 ADR-0024 的
  1,048,576 × 16,384 位址空間、使用範圍推導與效能契約。

## Considered Options

- **自寫 zip／XML reader**：拒絕。要重做 shared strings、styles、日期格式、
  shared formula 展開與錯誤語意，超出這張票；calamine 已有串流介面。
- **保留 dense `Range`、開檔前掃 `<dimension>` 擋下大矩形**：拒絕。要新增 XML
  掃描與使用者可見的開檔上限，等於把極端檔擋掉而不是讀懂；ADR-0024 已拒絕過
  一次。
- **`worksheet_range_ref`（`DataRef` 版）**：拒絕。仍是 `Range::from_sparse` 的
  dense buffer，只省下複製字串，不省格數。
- **先收值再收公式的兩趟掃描**：拒絕。dense 路徑的第二趟只是為了拿公式，串流
  API 一次就給值＋公式，記憶體與 I/O 都少一半。

## Consequences

- 開檔記憶體從「最遠兩格 bounding box 面積 × 每格大小」變成「已用格數 ＋
  唯一字串／數字格式」。只有 A1 與 XFD1048576 兩個值的檔可在
  `ulimit -v 524288` 下開啟（release test binary 實測 peak RSS 7,556 KiB），
  兩格都讀得到。
- 50,000 × 300 稀疏檔（3,003 個已用格）開檔 peak RSS 由約 469 MiB 降到
  7,296–11,004 KiB（約 7–11 MiB；先產 fixture、另一 process 單獨開檔量測，
  見 `src/io.rs` 的 `sparse_50k_by_300_workbook_loads_losslessly` doc comment）。
- 存檔成功訊息恢復單一形式 `已存檔 <path>`；ADR-0024 的超大 bounding box 警告
  與其測試一併移除。
- 讀取仍丟棄樣式、圖表、欄寬、列高；寫檔仍走 rust_xlsxwriter。
