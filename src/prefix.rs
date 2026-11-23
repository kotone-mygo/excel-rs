//! 數字前綴：`1-9` 累積的計數與 `g`／`r`／`c`／`m`／`'` 第二鍵等待
//! （#29、#43、#54、#195）。
//!
//! 前綴只屬於輸入層：`handle_key` 累積、第二鍵區塊消耗、狀態列顯示；
//! 命令本身不讀寫這裡的狀態（#134）。

/// 待定的第二鍵前綴（`g`／`r`／`c`／`m`／`'`；一次至多一個）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PendingKey {
    /// `g` 前綴等待（`gg` 到頂）。
    G,
    /// `r` 前綴等待（`ri`／`ro`／`rd` 列操作）。
    R,
    /// `c` 前綴等待（`ci`／`co`／`cd` 欄操作）。
    C,
    /// `m` 前綴等待（`m{a-z}` 記下書籤，#195）。
    M,
    /// `'`／`` ` `` 前綴等待（`'{a-z}`／`` `{a-z} `` 跳到書籤；兩鍵同義，#195）。
    Jump,
}

/// 一個動作對待定數字的用途（#134）。
///
/// 宣告在 `NormalAction::count_use`／`SecondKeyAction::count_use` 旁，由
/// 分派與第二鍵區塊各 [`NumericPrefix::resolve`] 一次。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CountUse {
    /// 重複執行 N 次（無數字時 1 次）。
    Repeat,
    /// 當成 1-based 絕對位置（無數字時走到邊）。
    Absolute,
    /// 保留給第二鍵（`g`／`r`／`c`／`m`／`'`）。
    Pending,
    /// 丟棄。
    Discard,
}

/// 數字前綴狀態：待定數字與待定第二鍵。
///
/// `key` 是 `Option` 而非三個 bool，讓「一次至多一個前綴」由型別成立；
/// 數字與 key 可以並存（`g29g` 的兩種順序都合法）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NumericPrefix {
    /// 待定數字（`None` 表示沒有前綴）。
    count: Option<usize>,
    /// 待定的第二鍵。
    key: Option<PendingKey>,
}

impl NumericPrefix {
    /// 累積一個數字；回傳是否吃掉了這個鍵。
    ///
    /// 裸 `0` 不是數字（回 `false`，讓呼叫端執行行首）；`1-9` 起累、之後
    /// `0-9` 附加，十進位且飽和不溢位（`007j` 等於 7）。
    pub fn push_digit(&mut self, ch: char) -> bool {
        if !ch.is_ascii_digit() {
            return false;
        }
        let d = (ch as u8 - b'0') as usize;
        if d == 0 && self.count.is_none() {
            return false;
        }
        let cur = self.count.unwrap_or(0);
        self.count = Some(cur.saturating_mul(10).saturating_add(d));
        true
    }

    /// 記下待定的第二鍵。
    pub fn arm(&mut self, key: PendingKey) {
        self.key = Some(key);
    }

    /// 待定的第二鍵（測試查詢與第二鍵區塊入口）。
    pub fn key(&self) -> Option<PendingKey> {
        self.key
    }

    /// 取出待定的第二鍵（第二鍵命中時消耗）。
    pub fn take_key(&mut self) -> Option<PendingKey> {
        self.key.take()
    }

    /// 依用途消費待定數字（唯一消費點）。
    ///
    /// `Repeat` 帶預設 1、`Absolute` 原樣、`Pending` 保留、`Discard` 丟棄。
    pub fn resolve(&mut self, usage: CountUse) -> Option<usize> {
        match usage {
            CountUse::Repeat => Some(self.count.take().unwrap_or(1)),
            CountUse::Absolute => self.count.take(),
            CountUse::Pending => None,
            CountUse::Discard => {
                self.count.take();
                None
            }
        }
    }

    /// 待定數字（測試查詢）。
    #[cfg(test)]
    pub fn count(&self) -> Option<usize> {
        self.count
    }

    /// 是否有任何待定前綴（數字或第二鍵）；Esc 分派要先問這一題。
    pub fn has_pending(&self) -> bool {
        self.count.is_some() || self.key.is_some()
    }

    /// 丟棄全部前綴狀態。
    pub fn clear(&mut self) {
        self.count = None;
        self.key = None;
    }

    /// 狀態列的待定數字文字（唯一轉換點）。
    pub fn display(&self) -> Option<String> {
        self.count.map(|n| n.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn push_digit_accumulates_decimal_and_saturates() {
        let mut p = NumericPrefix::default();
        assert!(p.push_digit('3'));
        assert!(p.push_digit('0'));
        assert_eq!(p.count(), Some(30));
        assert!(p.push_digit('7'));
        assert_eq!(p.count(), Some(307));

        let mut max = NumericPrefix::default();
        for ch in "99999999999999999999999".chars() {
            assert!(max.push_digit(ch));
        }
        assert_eq!(max.count(), Some(usize::MAX));
    }

    #[test]
    fn bare_zero_is_not_a_digit_but_appends_after_one() {
        let mut p = NumericPrefix::default();
        assert!(!p.push_digit('0'));
        assert_eq!(p.count(), None);
        assert!(p.push_digit('7'));
        assert!(p.push_digit('0'));
        assert_eq!(p.count(), Some(70));
        assert!(!p.push_digit('x'));
        assert_eq!(p.count(), Some(70));
    }

    #[test]
    fn key_is_at_most_one() {
        let mut p = NumericPrefix::default();
        assert_eq!(p.key(), None);
        p.arm(PendingKey::G);
        assert_eq!(p.key(), Some(PendingKey::G));
        p.arm(PendingKey::C);
        assert_eq!(p.key(), Some(PendingKey::C));
    }

    #[test]
    fn take_key_consumes_only_the_key() {
        let mut p = NumericPrefix::default();
        assert_eq!(p.take_key(), None);
        p.arm(PendingKey::R);
        assert_eq!(p.take_key(), Some(PendingKey::R));
        assert_eq!(p.key(), None);
        // `g29g`：先取 key，count 留給 resolve。
        p.push_digit('2');
        p.arm(PendingKey::G);
        assert_eq!(p.take_key(), Some(PendingKey::G));
        assert_eq!(p.count(), Some(2));
    }

    #[test]
    fn count_and_key_coexist_for_prefixed_gg() {
        let mut p = NumericPrefix::default();
        p.arm(PendingKey::G);
        assert!(p.push_digit('2'));
        assert_eq!(p.key(), Some(PendingKey::G));
        assert_eq!(p.resolve(CountUse::Absolute), Some(2));
    }

    #[test]
    fn resolve_applies_the_declared_count_use() {
        let mut p = NumericPrefix::default();
        assert_eq!(p.resolve(CountUse::Repeat), Some(1));
        p.push_digit('3');
        assert_eq!(p.resolve(CountUse::Repeat), Some(3));
        assert_eq!(p.count(), None);

        p.push_digit('4');
        assert_eq!(p.resolve(CountUse::Absolute), Some(4));
        assert_eq!(p.count(), None);
        assert_eq!(p.resolve(CountUse::Absolute), None);

        p.push_digit('5');
        assert_eq!(p.resolve(CountUse::Pending), None);
        assert_eq!(p.count(), Some(5));

        assert_eq!(p.resolve(CountUse::Discard), None);
        assert_eq!(p.count(), None);
    }

    #[test]
    fn clear_drops_count_and_key() {
        let mut p = NumericPrefix::default();
        assert!(!p.has_pending());
        p.arm(PendingKey::R);
        assert!(p.has_pending(), "a pending second key counts");
        p.clear();
        assert_eq!(p.key(), None);
        assert_eq!(p.count(), None);
        assert!(!p.has_pending());
        p.push_digit('3');
        assert!(p.has_pending(), "a pending count counts");
        p.clear();
        assert!(!p.has_pending());
    }

    #[test]
    fn display_is_the_pending_digits_only() {
        let mut p = NumericPrefix::default();
        assert_eq!(p.display(), None);
        p.arm(PendingKey::C);
        p.push_digit('1');
        p.push_digit('2');
        assert_eq!(p.display(), Some("12".to_string()));
    }
}
