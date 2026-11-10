//! CSV 檔案編碼（#138、ADR-0032）：支援的編碼、canonical 名稱、別名解析與
//! `encoding_rs` 對照。
//!
//! 編碼是**一次開啟的讀取參數**，不是文件狀態：不寫進檔案、不影響另存、
//! 不隨文件保存。[`EncodingChoice`] 表示這次開啟是未指定（`Auto`）或由
//! `:e ++enc=` 明確指定；[`FileEncoding`] 是實際用來把位元組讀成文字的編碼。
//!
//! 本模組是純函式：不碰磁碟、不依賴 `csv`／`io`／`load`。偵測（#141）也將
//! 只存在這裡，CSV 剖析器不評分（ADR-0032）。
//!
//! #138 開放 UTF-8 與 Big5（別名 `cp950`／`ms950`）；#139 擴到 GBK、GB18030、
//! Shift_JIS、EUC-KR 與 Windows-1252。未指定時的編碼偵測由 #141 接上（在那
//! 之前 `Auto` 就是嚴格 UTF-8）。

/// 使用者可指定、實際用來解碼 CSV 的檔案編碼。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FileEncoding {
    /// UTF-8（canonical `utf-8`）。
    Utf8,
    /// Big5／CP950（canonical `big5`；別名 `cp950`、`ms950`）。
    Big5,
    /// GBK／CP936（canonical `gbk`；別名 `gb2312`、`cp936`）。
    Gbk,
    /// GB18030（canonical `gb18030`；含 GBK 涵蓋不到的 4-byte 序列）。
    Gb18030,
    /// Shift_JIS／CP932（canonical `shift_jis`；別名 `sjis`、`cp932`、
    /// `windows-31j`、`ms932`）。
    ShiftJis,
    /// EUC-KR／CP949（canonical `euc-kr`；別名 `cp949`、`ksc5601`）。
    EucKr,
    /// Windows-1252（canonical `windows-1252`；別名 `cp1252`、`latin1`、
    /// `iso-8859-1`；`latin1` 依 WHATWG 對應 windows-1252）。
    Windows1252,
}

impl FileEncoding {
    /// 使用者可見的 canonical 名稱（狀態列與說明文字）。
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Utf8 => "utf-8",
            Self::Big5 => "big5",
            Self::Gbk => "gbk",
            Self::Gb18030 => "gb18030",
            Self::ShiftJis => "shift_jis",
            Self::EucKr => "euc-kr",
            Self::Windows1252 => "windows-1252",
        }
    }

    /// `不是 {label} 文字` 的標籤：UTF-8 沿用既有的大寫寫法，其餘 canonical。
    pub(crate) fn error_label(self) -> &'static str {
        match self {
            Self::Utf8 => "UTF-8",
            Self::Big5 => "big5",
            Self::Gbk => "gbk",
            Self::Gb18030 => "gb18030",
            Self::ShiftJis => "shift_jis",
            Self::EucKr => "euc-kr",
            Self::Windows1252 => "windows-1252",
        }
    }

    /// 解析名稱：大小寫無關，`-` 與 `_` 互通；只認 canonical 名稱與
    /// ADR-0032 列出的別名。
    pub(crate) fn parse(name: &str) -> Option<Self> {
        let normalized = name.to_ascii_lowercase().replace('-', "_");
        match normalized.as_str() {
            "utf_8" => Some(Self::Utf8),
            "big5" | "cp950" | "ms950" => Some(Self::Big5),
            "gbk" | "gb2312" | "cp936" => Some(Self::Gbk),
            "gb18030" => Some(Self::Gb18030),
            "shift_jis" | "sjis" | "cp932" | "windows_31j" | "ms932" => Some(Self::ShiftJis),
            "euc_kr" | "cp949" | "ksc5601" => Some(Self::EucKr),
            "windows_1252" | "cp1252" | "latin1" | "iso_8859_1" => Some(Self::Windows1252),
            _ => None,
        }
    }

    /// 對應的 `encoding_rs` 編碼（逐欄解碼用）。
    pub(crate) fn encoding(self) -> &'static encoding_rs::Encoding {
        match self {
            Self::Utf8 => encoding_rs::UTF_8,
            Self::Big5 => encoding_rs::BIG5,
            Self::Gbk => encoding_rs::GBK,
            Self::Gb18030 => encoding_rs::GB18030,
            Self::ShiftJis => encoding_rs::SHIFT_JIS,
            Self::EucKr => encoding_rs::EUC_KR,
            Self::Windows1252 => encoding_rs::WINDOWS_1252,
        }
    }
}

/// 一次開啟的編碼選擇。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum EncodingChoice {
    /// 未指定：先試 UTF-8（#141 起在 UTF-8 解不開後偵測）。
    #[default]
    Auto,
    /// `:e ++enc=<名稱>` 明確指定。
    Explicit(FileEncoding),
}

impl EncodingChoice {
    /// 這次解碼實際要用的編碼；`Auto` 在 #141 之前就是嚴格 UTF-8。
    pub(crate) fn resolved(self) -> FileEncoding {
        match self {
            Self::Auto => FileEncoding::Utf8,
            Self::Explicit(encoding) => encoding,
        }
    }

    /// 這次的編碼是自動判定還是使用者明確指定（#141 的狀態列要分辨）。
    pub(crate) fn is_auto(self) -> bool {
        matches!(self, Self::Auto)
    }
}

/// 一次開啟實際使用的編碼與它的來源（明確指定或自動判定）。
///
/// `Loaded` 只帶這個結果給狀態列；不是文件狀態，下一次開啟重新決定。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct EncodingOutcome {
    /// 這次把位元組讀成文字用的編碼。
    pub(crate) encoding: FileEncoding,
    /// true 代表未指定、由程式判定；false 代表 `++enc=` 明確指定。
    pub(crate) auto: bool,
}
