//! 公式（MVP 骨架 stub，完整引擎見 #15）。
//!
//! 本票只立 module 形狀：`is_formula` 判頭 + 解析入口，
//! 求值留待公式引擎票實作。

use crate::model::{Formula, Value};
use thiserror::Error;

/// 公式錯誤。
#[derive(Debug, Error, PartialEq, Eq)]
pub enum FormulaError {
    /// 語法錯誤。
    #[error("公式語法錯誤：{0}")]
    Parse(String),
    /// 骨架尚未實作求值。
    #[error("公式求值尚未實作")]
    NotImplemented,
}

/// 是否為公式（以 `=` 起頭；單一真相源於 `model::Formula`）。
pub fn is_formula(input: &str) -> bool {
    Formula::is_formula_str(input)
}

/// 解析公式字串（骨架：只判頭，不做 AST）。
pub fn parse(input: &str) -> Result<String, FormulaError> {
    if !is_formula(input) {
        return Err(FormulaError::Parse("公式須以 = 起頭".to_string()));
    }
    Ok(input.to_string())
}

/// 求值（骨架：回 `NotImplemented`，#15 實作）。
pub fn evaluate(_formula: &str) -> Result<Value, FormulaError> {
    Err(FormulaError::NotImplemented)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formula_head_is_equals() {
        assert!(is_formula("=1+1"));
        assert!(!is_formula("hello"));
    }
}
