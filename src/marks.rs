//! 書籤（具名 mark）：一個字母對應的單一格位址（#195、ADR-0044）。
//!
//! 書籤是檢視狀態：不寫檔、不進 undo 快照，換文件由外層清空。目標記
//! **表名**而不是索引，換序不影響；改名與刪表由外層在成功後呼叫
//! [`Marks::rename_sheet`]／[`Marks::drop_sheet`]。本模組只依賴 `std`；
//! 結構位移要套哪條座標規則留在外層（與游標、錨點同一處）。

/// 一個書籤的目標：工作表名與 0-based 列／欄。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MarkTarget {
    /// 工作表名（表名唯一，足以當身分；換序不影響）。
    pub(crate) sheet_name: String,
    /// 列（0-based）。
    pub(crate) row: usize,
    /// 欄（0-based）。
    pub(crate) col: usize,
}

/// 26 個字母槽（`a..z` 對 `0..26`）；同一格可以有多個字母。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Marks {
    /// 字母槽；`None` 表示該字母未設定。
    slots: [Option<MarkTarget>; 26],
}

impl Marks {
    /// 字母 → 槽索引；非小寫 `a`–`z` 回 `None`。
    fn index(letter: char) -> Option<usize> {
        letter
            .is_ascii_lowercase()
            .then(|| (letter as u8 - b'a') as usize)
    }

    /// 設定一個書籤並回傳是否覆寫了原本的目標；非法字母忽略。
    pub(crate) fn set(&mut self, letter: char, target: MarkTarget) -> bool {
        let Some(index) = Self::index(letter) else {
            return false;
        };
        self.slots[index].replace(target).is_some()
    }

    /// 取一個書籤；未設定或非法字母回 `None`。
    pub(crate) fn get(&self, letter: char) -> Option<&MarkTarget> {
        Self::index(letter).and_then(|index| self.slots[index].as_ref())
    }

    /// 移除一個書籤並回傳是否真的移除；未設定或非法字母回 `false`。
    pub(crate) fn clear(&mut self, letter: char) -> bool {
        let Some(index) = Self::index(letter) else {
            return false;
        };
        self.slots[index].take().is_some()
    }

    /// 指定格上的字母（依字母序串接；沒有則空字串）。
    pub(crate) fn letters_at(&self, sheet: &str, row: usize, col: usize) -> String {
        self.iter()
            .filter(|(_, target)| {
                target.sheet_name == sheet && target.row == row && target.col == col
            })
            .map(|(letter, _)| letter)
            .collect()
    }

    /// 工作表改名：只改目標表名為 `old` 的書籤。
    pub(crate) fn rename_sheet(&mut self, old: &str, new: &str) {
        for target in self.slots.iter_mut().flatten() {
            if target.sheet_name == old {
                target.sheet_name = new.to_string();
            }
        }
    }

    /// 刪除工作表：目標在該表上的書籤一併消失。
    pub(crate) fn drop_sheet(&mut self, name: &str) {
        for slot in &mut self.slots {
            if slot
                .as_ref()
                .is_some_and(|target| target.sheet_name == name)
            {
                *slot = None;
            }
        }
    }

    /// 對目標在 `sheet` 上的書籤套用座標映射；`None` 表示目標消失。
    ///
    /// 其他工作表的書籤不動。位移規則由呼叫端給（與游標、錨點同一套）。
    pub(crate) fn map_sheet_targets<F>(&mut self, sheet: &str, mut map: F)
    where
        F: FnMut(usize, usize) -> Option<(usize, usize)>,
    {
        for slot in &mut self.slots {
            let Some(target) = slot.take() else {
                continue;
            };
            if target.sheet_name != sheet {
                *slot = Some(target);
                continue;
            }
            *slot = map(target.row, target.col).map(|(row, col)| MarkTarget {
                sheet_name: target.sheet_name,
                row,
                col,
            });
        }
    }

    /// 已設定的書籤，依字母序。
    pub(crate) fn iter(&self) -> impl Iterator<Item = (char, &MarkTarget)> {
        self.slots.iter().enumerate().filter_map(|(index, slot)| {
            slot.as_ref()
                .map(|target| ((b'a' + index as u8) as char, target))
        })
    }

    /// 已設定的書籤數（字母序清單的列數）。
    pub(crate) fn len(&self) -> usize {
        self.slots.iter().flatten().count()
    }

    /// 是否沒有任何書籤（空清單只有一行提示、沒有游標）。
    pub(crate) fn is_empty(&self) -> bool {
        self.slots.iter().all(Option::is_none)
    }

    /// 字母序第 `index` 個已設定書籤（清單游標的解析；越界回 `None`）。
    pub(crate) fn nth(&self, index: usize) -> Option<(char, &MarkTarget)> {
        self.iter().nth(index)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(sheet: &str, row: usize, col: usize) -> MarkTarget {
        MarkTarget {
            sheet_name: sheet.to_string(),
            row,
            col,
        }
    }

    #[test]
    fn set_get_overwrite_and_clear() {
        let mut marks = Marks::default();
        assert_eq!(marks.get('a'), None);
        assert!(!marks.set('a', target("Sheet1", 4, 2)));
        assert_eq!(marks.get('a'), Some(&target("Sheet1", 4, 2)));
        assert!(marks.set('a', target("Data", 0, 0)));
        assert_eq!(marks.get('a'), Some(&target("Data", 0, 0)));
        assert!(marks.clear('a'));
        assert_eq!(marks.get('a'), None);
        assert!(!marks.clear('a'));
    }

    #[test]
    fn letters_at_returns_letters_in_alphabetical_order() {
        let mut marks = Marks::default();
        marks.set('c', target("Sheet1", 1, 1));
        marks.set('a', target("Sheet1", 1, 1));
        marks.set('b', target("Sheet1", 2, 1));
        assert_eq!(marks.letters_at("Sheet1", 1, 1), "ac");
        assert_eq!(marks.letters_at("Sheet1", 2, 1), "b");
        assert_eq!(marks.letters_at("Sheet1", 0, 1), "");
        assert_eq!(marks.letters_at("Sheet1", 1, 2), "");
        assert_eq!(marks.letters_at("Other", 1, 1), "");
    }

    #[test]
    fn iter_is_alphabetical_and_skips_unset_slots() {
        let mut marks = Marks::default();
        marks.set('z', target("Sheet1", 0, 0));
        marks.set('b', target("Sheet2", 3, 4));
        let letters: Vec<char> = marks.iter().map(|(letter, _)| letter).collect();
        assert_eq!(letters, vec!['b', 'z']);
        assert_eq!(
            marks.iter().next().map(|(_, t)| t),
            Some(&target("Sheet2", 3, 4))
        );
        assert_eq!(marks.len(), 2);
        assert!(!marks.is_empty());
        assert_eq!(marks.nth(0).map(|(letter, _)| letter), Some('b'));
        assert_eq!(marks.nth(1).map(|(letter, _)| letter), Some('z'));
        assert_eq!(marks.nth(2), None);
    }

    #[test]
    fn rename_sheet_rewrites_only_matching_targets() {
        let mut marks = Marks::default();
        marks.set('a', target("Sheet1", 0, 0));
        marks.set('b', target("Data", 1, 2));
        marks.rename_sheet("Data", "Nums");
        assert_eq!(marks.get('a'), Some(&target("Sheet1", 0, 0)));
        assert_eq!(marks.get('b'), Some(&target("Nums", 1, 2)));
        marks.rename_sheet("Missing", "Other");
        assert_eq!(marks.get('a'), Some(&target("Sheet1", 0, 0)));
    }

    #[test]
    fn drop_sheet_drops_only_that_sheet() {
        let mut marks = Marks::default();
        marks.set('a', target("Data", 0, 0));
        marks.set('b', target("Sheet1", 0, 0));
        marks.drop_sheet("Data");
        assert_eq!(marks.get('a'), None);
        assert_eq!(marks.get('b'), Some(&target("Sheet1", 0, 0)));
        marks.drop_sheet("Missing");
        assert_eq!(marks.get('b'), Some(&target("Sheet1", 0, 0)));
    }

    #[test]
    fn map_sheet_targets_shifts_drops_and_leaves_other_sheets() {
        let mut marks = Marks::default();
        marks.set('a', target("Data", 5, 2));
        marks.set('b', target("Data", 9, 2));
        marks.set('c', target("Other", 5, 2));
        marks.map_sheet_targets("Data", |row, col| (row < 9).then_some((row + 1, col)));
        assert_eq!(marks.get('a'), Some(&target("Data", 6, 2)));
        assert_eq!(marks.get('b'), None);
        assert_eq!(marks.get('c'), Some(&target("Other", 5, 2)));
    }

    #[test]
    fn invalid_letters_are_ignored() {
        let mut marks = Marks::default();
        for letter in ['A', '1', ' ', 'é'] {
            assert!(!marks.set(letter, target("Sheet1", 0, 0)), "{letter:?}");
            assert_eq!(marks.get(letter), None, "{letter:?}");
            assert!(!marks.clear(letter), "{letter:?}");
        }
        assert_eq!(marks.iter().count(), 0);
        assert_eq!(marks.letters_at("Sheet1", 0, 0), "");
    }

    #[test]
    fn marks_has_no_forbidden_sibling_dependency() {
        // 書籤自己帶表名，只依賴 `std`：不得借用兄弟模組的型別或邏輯。
        let src = include_str!("marks.rs");
        for sibling in [
            "app",
            "model",
            "structural",
            "ui",
            "vim",
            "document",
            "io",
            "save",
            "load",
            "fill",
            "selection",
            "prefix",
            "editor",
            "text",
            "commit",
            "formula",
        ] {
            assert!(
                !src.contains(&format!("crate::{sibling}")),
                "marks.rs must not depend on sibling `{sibling}`"
            );
            assert!(
                !src.contains(&format!("super::{sibling}")),
                "marks.rs must not depend on sibling `{sibling}`"
            );
            assert!(
                !src.contains(&format!("mod {sibling}")),
                "marks.rs must not declare sibling `{sibling}`"
            );
        }
    }
}
