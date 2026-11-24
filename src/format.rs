//! 副檔名分派與唯讀邊界（#124、#166）：一處回答「這個路徑是什麼格式、預期
//! 什麼容器、由哪個讀取器讀、能不能當存檔目標」（ADR-0055）。`io` 的讀取與
//! 寫出分派、`app` 的存檔與新檔守衛、`cli` 的啟動解析與說明文字都只讀這裡。

use std::path::Path;

/// 檔首可辨識的容器（#124；#125 用來對照副檔名的預期）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Container {
    /// ZIP 套件：OOXML 家族與 ODS 都是。
    Zip,
    /// OLE 複合檔：`.xls` 家族。
    Ole,
    /// 其他（文字）；CSV 的預期容器。
    Text,
}

/// 檔首的 ZIP magic。
const ZIP_MAGIC: &[u8] = b"PK\x03\x04";
/// 檔首的 OLE 複合檔 magic（xls）。
const OLE_MAGIC: &[u8] = &[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];

impl Container {
    /// 檔首判斷需要的 byte 數（ZIP 4、OLE 8；#125）。
    pub(crate) const HEAD_LEN: usize = 8;

    /// 由檔首 bytes 判斷容器：不是已知的二進位 magic 就是 `Text`。
    ///
    /// 只有 ZIP 與 OLE 兩個 magic 可辨；其餘內容（含其他二進位檔）一律
    /// 視為文字，交由各 reader 自己判斷。
    pub(crate) fn from_head(head: &[u8]) -> Self {
        if head.starts_with(ZIP_MAGIC) {
            Self::Zip
        } else if head.starts_with(OLE_MAGIC) {
            Self::Ole
        } else {
            Self::Text
        }
    }

    /// 二進位容器的 log 標籤（CSV 不符訊息用）；`Text` 沒有。
    pub(crate) fn log_label(self) -> Option<&'static str> {
        match self {
            Self::Zip => Some("ZIP（PK\\x03\\x04）"),
            Self::Ole => Some("OLE（D0 CF 11 E0 A1 B1 1A E1）"),
            Self::Text => None,
        }
    }
}

/// 副檔名決定的格式（#124）：每個支援格式一個變體，families 以 match 表示。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Format {
    /// `.xlsx`（存檔格式之一）。
    Xlsx,
    /// `.xlsm`：OOXML 巨集活頁簿，讀取時不執行巨集。
    Xlsm,
    /// `.xltx`：OOXML 範本。
    Xltx,
    /// `.xltm`：OOXML 巨集範本。
    Xltm,
    /// `.xlam`：OOXML 增益集。
    Xlam,
    /// `.xls`：BIFF 活頁簿。
    Xls,
    /// `.xlt`：BIFF 範本。
    Xlt,
    /// `.xla`：BIFF 增益集。
    Xla,
    /// `.xlsb`：二進位活頁簿。
    Xlsb,
    /// `.ods`：OpenDocument 試算表。
    Ods,
    /// `.csv`：逗號分隔文字（存檔格式之一）。
    Csv,
    /// 其他或不帶副檔名：當 OOXML 試（#123 US7）。
    Unknown,
}

/// 讀取器（ADR-0055）：這個格式由哪一個 source 讀；值只是標籤。
///
/// `Format → Reader` 是格式知識；開檔、`load::Source` 的建構與 `CsvLimits`
/// 留在 `io`。多個格式可以共用一個讀取器：xlsx 家族（含未知副檔名的 OOXML
/// 嘗試）共用 [`Reader::Xlsx`]，xls 家族共用 [`Reader::Xls`]。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reader {
    /// 自寫 CSV reader（`csv::CsvSource`）。
    Csv,
    /// xlsx 串流 reader（`xlsx::XlsxSource`）；xlsx 家族與未知副檔名。
    Xlsx,
    /// calamine `Xls` reader（`xls::XlsSource`）；xls 家族。
    Xls,
    /// calamine `Xlsb` reader（`xlsb::XlsbSource`）。
    Xlsb,
    /// calamine `Ods` reader（`ods::OdsSource`）。
    Ods,
}

impl Format {
    /// CSV 的格式標籤（#125）：既有「內容不是 CSV」訊息用大寫。
    pub(crate) const CSV_LABEL: &'static str = "CSV";

    /// 由路徑副檔名判定格式（ASCII 大小寫無關）。
    pub(crate) fn from_path(path: &Path) -> Self {
        let Some(extension) = path.extension().and_then(|extension| extension.to_str()) else {
            return Self::Unknown;
        };
        if extension.eq_ignore_ascii_case("xlsx") {
            Self::Xlsx
        } else if extension.eq_ignore_ascii_case("xlsm") {
            Self::Xlsm
        } else if extension.eq_ignore_ascii_case("xltx") {
            Self::Xltx
        } else if extension.eq_ignore_ascii_case("xltm") {
            Self::Xltm
        } else if extension.eq_ignore_ascii_case("xlam") {
            Self::Xlam
        } else if extension.eq_ignore_ascii_case("xls") {
            Self::Xls
        } else if extension.eq_ignore_ascii_case("xlt") {
            Self::Xlt
        } else if extension.eq_ignore_ascii_case("xla") {
            Self::Xla
        } else if extension.eq_ignore_ascii_case("xlsb") {
            Self::Xlsb
        } else if extension.eq_ignore_ascii_case("ods") {
            Self::Ods
        } else if extension.eq_ignore_ascii_case("csv") {
            Self::Csv
        } else {
            Self::Unknown
        }
    }

    /// 這個格式預期的檔首容器；未知副檔名沒有預期（當 OOXML 試）。
    pub(crate) fn expected_container(self) -> Option<Container> {
        match self {
            Self::Xlsx
            | Self::Xlsm
            | Self::Xltx
            | Self::Xltm
            | Self::Xlam
            | Self::Xlsb
            | Self::Ods => Some(Container::Zip),
            Self::Xls | Self::Xlt | Self::Xla => Some(Container::Ole),
            Self::Csv => Some(Container::Text),
            Self::Unknown => None,
        }
    }

    /// 使用者可見的格式標籤（#125）：mismatch 訊息說「內容不是 <標籤>」。
    ///
    /// 標籤取自副檔名；CSV 沿用既有訊息的大寫。未知副檔名沒有可宣稱的
    /// 格式（也沒有預期容器），回 `None`。
    pub(crate) fn label(self) -> Option<&'static str> {
        match self {
            Self::Xlsx => Some("xlsx"),
            Self::Xlsm => Some("xlsm"),
            Self::Xltx => Some("xltx"),
            Self::Xltm => Some("xltm"),
            Self::Xlam => Some("xlam"),
            Self::Xls => Some("xls"),
            Self::Xlt => Some("xlt"),
            Self::Xla => Some("xla"),
            Self::Xlsb => Some("xlsb"),
            Self::Ods => Some("ods"),
            Self::Csv => Some(Self::CSV_LABEL),
            Self::Unknown => None,
        }
    }

    /// 這個格式由哪個讀取器讀（ADR-0055）：12 個變體 → 5 個讀取器，沒有 `_`。
    ///
    /// 這是「誰會讀它」的唯一答案；`io` 只負責開檔、嗅探與 mismatch 升級。
    /// 家族分組與 [`Self::expected_container`] 刻意不同：`Xlsb`／`Ods` 的
    /// 容器是 ZIP，但用的是自己的讀取器。
    pub(crate) fn reader(self) -> Reader {
        match self {
            Self::Xlsx | Self::Xlsm | Self::Xltx | Self::Xltm | Self::Xlam | Self::Unknown => {
                Reader::Xlsx
            }
            Self::Xls | Self::Xlt | Self::Xla => Reader::Xls,
            Self::Xlsb => Reader::Xlsb,
            Self::Ods => Reader::Ods,
            Self::Csv => Reader::Csv,
        }
    }

    /// 存檔目標能不能寫：`.xlsx` 與 `.csv`（不分大小寫；#166）。
    ///
    /// 有 writer 的格式才是存檔目標，writer 由副檔名在 `io` 分派；
    /// `:w`／`:new`／啟動缺檔共用這一條。
    pub(crate) fn is_save_target(path: &Path) -> bool {
        matches!(Self::from_path(path), Self::Xlsx | Self::Csv)
    }

    /// 唯讀格式：不是存檔目標就是唯讀；只有開啟提示會用（存檔守衛用
    /// [`Self::is_save_target`]）。
    pub(crate) fn is_read_only(path: &Path) -> bool {
        !Self::is_save_target(path)
    }

    /// 是不是 CSV（副檔名）：編碼選項、寫出慣例與存檔揭露共用的唯一判準。
    pub(crate) fn is_csv(path: &Path) -> bool {
        Self::from_path(path) == Self::Csv
    }
}

/// 不是存檔格式的路徑不能當存檔目標的使用者原因（#124、#166）。
///
/// `app`（`:w`、`:new`）、`cli`（啟動缺檔）與 `-h`／`:help` 共用同一句；
/// 需要路徑的呼叫端自己接上。
pub(crate) const SAVE_TARGET_REASON: &str = "只有 .xlsx 與 .csv 能存";

/// 唯讀格式開啟後的存檔指引（#124）：狀態列提示與測試共用同一句。
pub(crate) const READ_ONLY_SAVE_HINT: &str = "唯讀格式，存檔請用 :w <檔名>.xlsx";

#[cfg(test)]
mod tests {
    use super::*;

    fn format(path: &str) -> Format {
        Format::from_path(Path::new(path))
    }

    #[test]
    fn extension_mapping_is_complete_and_case_insensitive() {
        // #124：每個支援副檔名一個格式；`.XLSM` 與 `.xlsm` 等價；其他或
        // 沒有副檔名是 Unknown。
        let cases = [
            ("book.xlsx", Format::Xlsx),
            ("BOOK.XLSX", Format::Xlsx),
            ("book.xlsm", Format::Xlsm),
            ("book.XlsM", Format::Xlsm),
            ("book.xltx", Format::Xltx),
            ("book.xltm", Format::Xltm),
            ("book.xlam", Format::Xlam),
            ("book.xls", Format::Xls),
            ("book.XLT", Format::Xlt),
            ("book.xla", Format::Xla),
            ("book.xlsb", Format::Xlsb),
            ("book.ods", Format::Ods),
            ("book.csv", Format::Csv),
            ("book.CSV", Format::Csv),
            ("book.dat", Format::Unknown),
            ("book.txt", Format::Unknown),
            ("book.", Format::Unknown),
            ("book", Format::Unknown),
            ("dir/book", Format::Unknown),
        ];
        for (path, want) in cases {
            assert_eq!(format(path), want, "{path}");
        }
    }

    #[test]
    fn expected_container_follows_the_extension() {
        // #124：OOXML 家族、xlsb、ods 是 ZIP；xls 家族是 OLE；csv 是文字；
        // 未知副檔名沒有預期。
        for path in ["a.xlsx", "a.xlsm", "a.xltx", "a.xltm", "a.xlam", "a.xlsb"] {
            assert_eq!(
                format(path).expected_container(),
                Some(Container::Zip),
                "{path}"
            );
        }
        assert_eq!(format("a.ods").expected_container(), Some(Container::Zip));
        for path in ["a.xls", "a.xlt", "a.xla"] {
            assert_eq!(
                format(path).expected_container(),
                Some(Container::Ole),
                "{path}"
            );
        }
        assert_eq!(format("a.csv").expected_container(), Some(Container::Text));
        assert_eq!(format("a.dat").expected_container(), None);
        assert_eq!(format("a").expected_container(), None);
    }

    #[test]
    fn reader_follows_the_extension() {
        // ADR-0055：xlsx 家族共用 xlsx reader（未知副檔名也當 OOXML 試）；
        // xls 家族、xlsb、ods 與 csv 各一個。這張表漏一列就編不過，
        // 測試釘住的是每一列的內容。
        for path in [
            "a.xlsx", "a.xlsm", "a.xltx", "a.xltm", "a.xlam", "a.dat", "a",
        ] {
            assert_eq!(format(path).reader(), Reader::Xlsx, "{path}");
        }
        for path in ["a.xls", "a.XLT", "a.xla"] {
            assert_eq!(format(path).reader(), Reader::Xls, "{path}");
        }
        assert_eq!(format("a.xlsb").reader(), Reader::Xlsb);
        assert_eq!(format("a.ods").reader(), Reader::Ods);
        assert_eq!(format("a.csv").reader(), Reader::Csv);
        assert_eq!(format("A.CSV").reader(), Reader::Csv);
    }

    #[test]
    fn labels_follow_the_extension_for_mismatch_messages() {
        // #125：mismatch 訊息說「內容不是 <副檔名>」；CSV 沿用既有大寫，
        // 未知副檔名沒有標籤。
        for (path, label) in [
            ("a.xlsx", "xlsx"),
            ("A.XLSM", "xlsm"),
            ("a.xltx", "xltx"),
            ("a.xltm", "xltm"),
            ("a.xlam", "xlam"),
            ("a.xls", "xls"),
            ("a.xlt", "xlt"),
            ("a.xla", "xla"),
            ("a.xlsb", "xlsb"),
            ("a.ods", "ods"),
            ("a.csv", "CSV"),
        ] {
            assert_eq!(format(path).label(), Some(label), "{path}");
        }
        assert_eq!(format("a.dat").label(), None);
        assert_eq!(format("a.txt").label(), None);
        assert_eq!(format("a").label(), None);
    }

    #[test]
    fn only_xlsx_and_csv_are_save_targets() {
        // #124、#166：存檔白名單是 xlsx 與 csv，不分大小寫；其餘（含未知與
        // 無副檔名）都不是存檔目標。
        for path in ["a.xlsx", "A.XLSX", "dir/a.Xlsx", "a.csv", "dir/A.CSV"] {
            assert!(Format::is_save_target(Path::new(path)), "{path}");
        }
        for path in [
            "a.xlsm", "a.xltx", "a.xltm", "a.xlam", "a.xls", "a.xlt", "a.xla", "a.xlsb", "a.ods",
            "a.dat", "a.txt", "a",
        ] {
            assert!(!Format::is_save_target(Path::new(path)), "{path}");
        }
    }

    #[test]
    fn read_only_is_everything_but_the_save_targets() {
        // #124、#166：唯讀判定收斂成「不是存檔目標」，只給開啟提示用；
        // CSV 不再是唯讀格式。
        for path in ["a.xlsm", "a.xls", "a.xlsb", "a.ods", "a.dat", "a"] {
            assert!(Format::is_read_only(Path::new(path)), "{path}");
        }
        for path in ["a.xlsx", "A.XLSX", "a.csv", "A.CSV"] {
            assert!(!Format::is_read_only(Path::new(path)), "{path}");
        }
    }

    #[test]
    fn csv_is_the_only_text_format() {
        // #165：編碼選項與來源存檔揭露（重建版）共用「是不是 CSV」這個判準。
        for path in ["a.csv", "dir/A.CSV"] {
            assert!(Format::is_csv(Path::new(path)), "{path}");
        }
        for path in ["a.xlsx", "a.xls", "a.xlsb", "a.ods", "a.dat", "a"] {
            assert!(!Format::is_csv(Path::new(path)), "{path}");
        }
    }

    #[test]
    fn container_sniff_recognizes_zip_and_ole_heads() {
        // #124：檔首 ZIP／OLE magic 各自歸類，其餘（含不足 magic 長度）是
        // 文字；log 標籤只給二進位容器。
        assert_eq!(Container::from_head(b"PK\x03\x04rest"), Container::Zip);
        assert_eq!(
            Container::from_head(b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1rest"),
            Container::Ole
        );
        assert_eq!(Container::from_head(b"a,b\n"), Container::Text);
        assert_eq!(Container::from_head(b"PK"), Container::Text);
        assert_eq!(Container::from_head(b""), Container::Text);
        assert_eq!(
            Container::from_head(b"\xD0\xCF\x11\xE0rest"),
            Container::Text,
            "an incomplete OLE magic is not an OLE container"
        );
        assert_eq!(Container::Zip.log_label(), Some("ZIP（PK\\x03\\x04）"));
        assert_eq!(
            Container::Ole.log_label(),
            Some("OLE（D0 CF 11 E0 A1 B1 1A E1）")
        );
        assert_eq!(Container::Text.log_label(), None);
    }
}
