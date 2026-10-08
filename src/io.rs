//! 磁碟邊界（MVP 骨架 stub，完整 xlsx 讀寫見 #17）。
//!
//! 約束：`io` 全權擁有磁碟；`model` 不碰檔案。

use std::path::Path;

use crate::model::Workbook;
use thiserror::Error;

/// IO 領域錯誤。
#[derive(Debug, Error)]
pub enum IoError {
    /// 讀取失敗。
    #[error("讀取失敗：{0}")]
    Read(String),
    /// 寫入失敗。
    #[error("寫入失敗：{0}")]
    Write(String),
    /// 骨架尚未實作。
    #[error("xlsx 讀寫尚未實作")]
    NotImplemented,
}

/// 讀取 xlsx（骨架 stub）。
pub fn load_workbook(_path: &Path) -> Result<Workbook, IoError> {
    Err(IoError::NotImplemented)
}

/// 全量寫出新 xlsx（骨架 stub）。
pub fn save_workbook(_workbook: &Workbook, _path: &Path) -> Result<(), IoError> {
    Err(IoError::NotImplemented)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stubs_report_not_implemented() {
        let dir = std::env::temp_dir();
        assert!(load_workbook(&dir.join("nope.xlsx")).is_err());
    }
}
