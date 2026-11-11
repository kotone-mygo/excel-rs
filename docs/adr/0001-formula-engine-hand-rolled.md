# MVP 自研公式引擎

Status: accepted

公式引擎自研：parser 用 chumsky（Pratt + 錯誤恢復）或手寫 recursive descent，依賴圖用 petgraph `toposort`（排序與循環偵測一次解決），增量重算走 dirty 閉包；formualizer 只當語義 oracle，不進依賴。MVP 語法子集：A1/$/range/跨表、優先序照 Excel、10 函數 SUM/AVERAGE/MIN/MAX/COUNT/COUNTA/IF/AND/OR/NOT、循環標 `#CIRC!`。

## Considered Options

- **formualizer**：功能最全但為整本批次求值設計、依賴重（arrow/rayon/dashmap）、處於引擎重寫期，不合 MVP 增量重算需求。

## 後續（#159）

2026-11-11：#159 依 ADR-0033 decision 6 的第一批把支援的函數從 10 個擴到 16 個
（`ABS`、`ROUND`、`LEN`、`CONCATENATE`、`ISERROR`、`IFERROR`）。本 ADR 的
「10 函數」是當時的 MVP 基線，原決策保留為歷史；函數表的單一真相源仍是
`formula::functions()`。生產路徑新增同類純量函數只增加 `FunctionSpec` 條目與
`eval_func` 分派；函數表的固定順序／個數測試需同步。`SUMIF`／`VLOOKUP`
因保真門檻未過而延後（排序見 #159 留言）。
