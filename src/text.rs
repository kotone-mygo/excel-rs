//! 共用文字正規化（磁碟邊界與終端機貼上共用）。

/// 將 CRLF 與孤立 CR 正規化為 LF；保留其他字元。
pub fn normalize_line_endings(s: &str) -> String {
    if !s.contains('\r') {
        return s.to_string();
    }
    s.replace("\r\n", "\n").replace('\r', "\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_crlf_and_cr_to_lf() {
        assert_eq!(normalize_line_endings("a\r\nb\rc\n"), "a\nb\nc\n");
        assert_eq!(normalize_line_endings("plain"), "plain");
        assert_eq!(normalize_line_endings(""), "");
    }
}
