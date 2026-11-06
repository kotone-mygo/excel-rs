//! 路徑語義（#90）：開啟與新檔共用的「有效檔名」與「缺父目錄」判定。
//!
//! 路徑原樣使用：以行程 cwd 解析、不展開 `~`、不做 glob、不檢查副檔名。
//! ADR-0020／#124 的唯一例外：副檔名（不分大小寫）用於選讀取器與存檔白名單
//! （只有 `.xlsx` 能存），不是路徑驗證。
//! `file_name()` 為空（`/`、`..`）或結尾是主分隔符（`dir/`）視為無效；
//! 裸檔名的空父目錄視為 cwd。目錄不當檔案開啟。

use std::path::Path;

/// 路徑是否帶可用的檔名（`/`、`..`、`dir/` 皆無）。
///
/// `Path::file_name()` 會忽略結尾分隔符（`dir/` 仍回 `dir`），所以另外檢查
/// 原始字串結尾；`MAIN_SEPARATOR` 與平台的原生分隔符一致。
pub(crate) fn has_file_name(path: &Path) -> bool {
    path.file_name().is_some()
        && !path
            .as_os_str()
            .to_string_lossy()
            .ends_with(std::path::MAIN_SEPARATOR)
}

/// 缺父目錄：parent 非空且不是目錄時回傳它。
///
/// 裸檔名的 parent 是空路徑，代表 cwd，不算缺；回傳 `None` 讓呼叫端把路徑
/// 當成可用的存檔目標。
pub(crate) fn missing_parent(path: &Path) -> Option<&Path> {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty() && !parent.is_dir())
}
