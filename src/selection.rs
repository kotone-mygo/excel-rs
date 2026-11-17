//! 選取足跡：選取解析成的矩形（#187）。
//!
//! 足跡是「選取解析成什麼」的唯一答案：畫面、狀態列與每個以選取為目標的
//! 指令都讀它。正規化（錨點缺省為單格）在本模組；併入相交合併區域直到
//! 不再擴張的固定點仍留在 [`Worksheet::expand_to_merges`]。型別刻意不重用
//! [`MergeRect`]：合併幾何與選取足跡是兩個概念，混用會讓下一個維護者分不
//! 清「這是區域還是選取」。

use crate::model::{Address, MergeRect, Worksheet};

/// 選取足跡：原始選取經合併區域擴張後的矩形。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SelectionFootprint(MergeRect);

impl SelectionFootprint {
    /// 原始選取：錨點與格游標正規化，錨點缺省為單格；尚未併入合併。
    pub(crate) fn raw(anchor: Option<(usize, usize)>, cursor: (usize, usize)) -> Self {
        let (row, col) = cursor;
        let rect = match anchor {
            Some((ar, ac)) => MergeRect::new(ar.min(row), ac.min(col), ar.max(row), ac.max(col)),
            None => MergeRect::new(row, col, row, col),
        };
        Self(rect)
    }

    /// 併入所有與它相交的合併區域，重複到不再擴張（ADR-0038 §5）。
    pub(crate) fn expand(self, sheet: &Worksheet) -> Self {
        Self(sheet.expand_to_merges(self.0))
    }

    /// 正規化矩形 `(top, left, bottom, right)`。
    pub(crate) fn bounds(self) -> (usize, usize, usize, usize) {
        (self.0.top, self.0.left, self.0.bottom, self.0.right)
    }

    /// 是否含該格（四邊皆含）。
    pub(crate) fn contains(self, row: usize, col: usize) -> bool {
        self.0.contains(row, col)
    }

    /// `A1`（單格）或 `A1:C4`（矩形）形式的位址字串，不含表名。
    pub(crate) fn to_a1(self) -> String {
        if self.0.top == self.0.bottom && self.0.left == self.0.right {
            Address::new(0, self.0.top, self.0.left).to_a1()
        } else {
            self.0.to_a1()
        }
    }
}
