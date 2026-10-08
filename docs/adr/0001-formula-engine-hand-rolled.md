# MVP 自研公式引擎

Status: accepted

公式引擎自研：parser 用 chumsky（Pratt + 錯誤恢復）或手寫 recursive descent，依賴圖用 petgraph `toposort`（排序與循環偵測一次解決），增量重算走 dirty 閉包；formualizer 只當語義 oracle，不進依賴。MVP 語法子集：A1/$/range/跨表、優先序照 Excel、10 函數 SUM/AVERAGE/MIN/MAX/COUNT/COUNTA/IF/AND/OR/NOT、循環標 `#CIRC!`。

## Considered Options

- **formualizer**：功能最全但為整本批次求值設計、依賴重（arrow/rayon/dashmap）、處於引擎重寫期，不合 MVP 增量重算需求。
