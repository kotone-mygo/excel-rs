# xlsx 讀寫拆分

Status: accepted

xlsx 讀寫拆不同 crate：讀用 calamine（唯讀，值 + 公式字串，不讀樣式），寫用 rust_xlsxwriter（只寫新檔，完整樣式，公式不求值）；公式求值由自研引擎負責。MVP 明確不支援樣式往返、原地存回等 8 項（見研究筆記）。

## Considered Options

- **umya-spreadsheet**：可往返編輯舊檔，僅當需要此能力時備選，MVP 不用。
- **excelize 系**：Rust 版單一 0.0.1 且上游 repo 已 404，排除。
