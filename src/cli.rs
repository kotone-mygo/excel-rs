//! 命令列啟動參數（#93）。
//!
//! 分兩層： [`parse_args`] 只讀 argv（純函式，不碰檔案系統）；[`resolve_startup`]
//! 把位置參數交給 [`crate::admission::admit_startup`]，再把結果映射成
//! [`Startup`] 或 [`StartupError`] 的啟動措辭。`main` 在進入終端機模式前完成
//! 兩層與初始文件套用。

use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};

use crate::admission::{self, Admitted, Refusal};
use crate::encoding::{EncodingChoice, FileEncoding};
use crate::load::LoadError;

/// 解析 argv 後的啟動請求（尚未碰檔案系統）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Invocation {
    /// 無位置參數：空白新簿。
    New,
    /// 位置參數與這次 CSV 開啟的編碼選擇，由 [`resolve_startup`] 判定。
    File(PathBuf, EncodingChoice),
    /// `-h`／`--help`。
    Help,
    /// `-V`／`--version`。
    Version,
}

/// 解析完成的啟動意圖（`main` 直接執行）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Startup {
    /// 空白新簿（現狀）。
    New,
    /// 已准入的計畫與開啟它時要用的編碼選擇。
    Admitted(StartupDocument),
    /// 印用法並以 0 結束，不載 config、不進 TUI。
    Help,
    /// 印版本並以 0 結束，不載 config、不進 TUI。
    Version,
}

/// 啟動時要套用的文件：准入計畫與 CSV 編碼選擇。
///
/// `Admitted::New` 不讀檔，`encoding` 對它不適用（建構時一律 `Auto`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartupDocument {
    /// 已准入的開啟／新檔計畫。
    pub(crate) plan: Admitted,
    /// 這次 CSV 開啟的編碼選擇。
    pub(crate) encoding: EncodingChoice,
}

/// 用法錯誤（`main` 印 stderr 並以 2 結束）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UsageError {
    /// 以 `-` 起頭但不認識的旗標。
    UnknownFlag(String),
    /// 第二個位置參數。
    TooManyArguments,
    /// `--encoding` 後面沒有名稱（含空白的 `--encoding=`）。
    MissingEncodingValue,
    /// `--encoding` 指定了兩次以上。
    DuplicateEncoding,
    /// 指定了 `--encoding` 卻沒有位置參數。
    MissingEncodingFile,
    /// 指定了 `--encoding` 但位置參數不是 `.csv`（副檔名不分大小寫）。
    EncodingOnlyForCsv,
    /// `--encoding` 的名稱不是 ADR-0032 支援的編碼或別名。
    UnsupportedEncoding(String),
}

impl fmt::Display for UsageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownFlag(flag) => writeln!(f, "未知的旗標：{flag}")?,
            Self::TooManyArguments => writeln!(f, "位置參數過多")?,
            Self::MissingEncodingValue => writeln!(f, "--encoding 缺少值")?,
            Self::DuplicateEncoding => writeln!(f, "--encoding 只能指定一次")?,
            Self::MissingEncodingFile => writeln!(f, "--encoding 需要一個 .csv 位置參數")?,
            Self::EncodingOnlyForCsv => writeln!(f, "--encoding 只適用於 .csv 檔")?,
            Self::UnsupportedEncoding(name) => writeln!(f, "不支援的編碼：{name}")?,
        }
        write!(
            f,
            "用法：excel-rs [--encoding <編碼>] [檔案]\n使用 -h 或 --help 查看說明。"
        )
    }
}

/// 解析 `--encoding` 的名稱（空字串視同缺值）。
fn parse_encoding_name(name: &str) -> Result<FileEncoding, UsageError> {
    if name.is_empty() {
        return Err(UsageError::MissingEncodingValue);
    }
    FileEncoding::parse(name).ok_or_else(|| UsageError::UnsupportedEncoding(name.to_string()))
}

/// 設定 `--encoding` 的值：重複指定先於缺值，再解析名稱。
///
/// 兩個語法（`--encoding <名稱>` 與 `--encoding=<名稱>`）共用同一個檢查與
/// 解析；訊息與錯誤順序不變。
fn set_encoding(slot: &mut Option<FileEncoding>, value: Option<String>) -> Result<(), UsageError> {
    if slot.is_some() {
        return Err(UsageError::DuplicateEncoding);
    }
    let Some(value) = value else {
        return Err(UsageError::MissingEncodingValue);
    };
    *slot = Some(parse_encoding_name(&value)?);
    Ok(())
}

/// 解析 argv（不含程式名）。
///
/// 0 或 1 個位置參數；`-h`／`--help`、`-V`／`--version` 為旗標；
/// `--encoding <名稱>` 或 `--encoding=<名稱>` 只能與單一 `.csv` 位置參數同用
/// （#140）。其餘以 `-` 起頭的參數、重複的 `--encoding`、第二個位置參數與
/// 未知的編碼名稱都是用法錯誤。help 優先於 version。
pub fn parse_args<I, S>(args: I) -> Result<Invocation, UsageError>
where
    I: IntoIterator<Item = S>,
    S: Into<OsString>,
{
    let mut help = false;
    let mut version = false;
    let mut file: Option<PathBuf> = None;
    let mut encoding: Option<FileEncoding> = None;
    let mut args = args.into_iter().map(Into::into);
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("-h" | "--help") => help = true,
            Some("-V" | "--version") => version = true,
            Some("--encoding") => {
                set_encoding(
                    &mut encoding,
                    args.next()
                        .map(|value| value.to_string_lossy().into_owned()),
                )?;
            }
            Some(text) if text.starts_with("--encoding=") => {
                set_encoding(&mut encoding, Some(text["--encoding=".len()..].to_string()))?;
            }
            _ if arg.to_string_lossy().starts_with('-') => {
                return Err(UsageError::UnknownFlag(arg.to_string_lossy().into_owned()));
            }
            _ => {
                if file.is_some() {
                    return Err(UsageError::TooManyArguments);
                }
                file = Some(PathBuf::from(arg));
            }
        }
    }
    if help {
        Ok(Invocation::Help)
    } else if version {
        Ok(Invocation::Version)
    } else if let Some(encoding) = encoding {
        // 編碼只影響 CSV；沒有檔案或副檔名不是 CSV 都是用法錯誤，先於
        // 任何檔案系統動作（不建檔、不讀檔）。
        let Some(path) = file else {
            return Err(UsageError::MissingEncodingFile);
        };
        if crate::format::Format::from_path(&path) != crate::format::Format::Csv {
            return Err(UsageError::EncodingOnlyForCsv);
        }
        Ok(Invocation::File(path, EncodingChoice::Explicit(encoding)))
    } else {
        match file {
            Some(path) => Ok(Invocation::File(path, EncodingChoice::Auto)),
            None => Ok(Invocation::New),
        }
    }
}

/// 依檔案系統把啟動請求解析成可執行的 [`Startup`]（`#93`；會碰檔案系統）。
///
/// 位置參數交給 [`crate::admission::admit_startup`]：存在就開啟、缺檔就當新檔
/// 的存檔目標（ADR-0019）；拒絕理由在這裡換成啟動措辭，訊息中的路徑只出現
/// 一次。
pub fn resolve_startup(invocation: Invocation) -> Result<Startup, StartupError> {
    match invocation {
        Invocation::New => Ok(Startup::New),
        Invocation::Help => Ok(Startup::Help),
        Invocation::Version => Ok(Startup::Version),
        Invocation::File(path, encoding) => match admission::admit_startup(&path) {
            Ok(admitted) => Ok(Startup::Admitted(StartupDocument {
                plan: admitted,
                encoding,
            })),
            Err(refusal) => Err(StartupError::new(StartupCause::Refused(refusal), path)),
        },
    }
}

/// 啟動失敗（`main` 印 stderr 並以 1 結束）。
#[derive(Debug)]
pub struct StartupError {
    path: PathBuf,
    cause: StartupCause,
}

/// 啟動失敗的原因：准入拒絕，或套用計畫時的讀取失敗。
#[derive(Debug)]
enum StartupCause {
    Refused(Refusal),
    Load(LoadError),
}

impl StartupError {
    fn new(cause: StartupCause, path: PathBuf) -> Self {
        Self { path, cause }
    }

    /// 套用已准入計畫時的讀取失敗（`app::apply_admitted`）。
    pub(crate) fn load_failed(path: &Path, error: LoadError) -> Self {
        Self::new(StartupCause::Load(error), path.to_path_buf())
    }
}

impl fmt::Display for StartupCause {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(refusal) => refusal.fmt(f),
            Self::Load(error) => error.fmt(f),
        }
    }
}

impl fmt::Display for StartupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "excel-rs: 開啟失敗：{}：{}",
            self.path.display(),
            self.cause
        )
    }
}

/// CLI 用法文字（`-h`／`--help`；stdout、exit 0）。
pub const HELP: &str = "\
excel-rs — 終端機試算表（Vim 風格操控）

用法：excel-rs [--encoding <編碼>] [檔案]

引數：
  <檔案>  開啟既有的檔案，或建立以該路徑為存檔目標的新檔（父目錄須存在）。

支援格式：.xlsx .xlsm .xltx .xltm .xlam .xls .xlt .xla .xlsb .ods .csv
  以上皆可開啟；只有 .xlsx 能存，其他格式為唯讀，存檔請用 :w <檔名>.xlsx

選項：
  --encoding <編碼>  CSV 檔案的編碼（--encoding=<編碼> 同義）；只適用於單一
                     .csv 位置參數。名稱不分大小寫，- 與 _ 互通：
                     utf-8、big5（cp950）、gbk（gb2312）、gb18030、
                     shift_jis（sjis）、euc-kr（cp949）、windows-1252（cp1252）
                     其他別名：ms950、cp936、cp932、windows-31j、ms932、
                     ksc5601、latin1、iso-8859-1
  -h, --help         顯示此說明
  -V, --version      顯示版本

在 app 內輸入 :help 查看指令摘要；支援格式見本說明。
";

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Invocation, UsageError> {
        parse_args(args.iter().copied().map(OsString::from))
    }

    /// 沒有 `--encoding` 的啟動請求（既有路徑）。
    fn auto(path: PathBuf) -> Invocation {
        Invocation::File(path, EncodingChoice::Auto)
    }

    /// 已准入的啟動文件（計畫＋編碼選擇）。
    fn admitted(plan: Admitted, encoding: EncodingChoice) -> Startup {
        Startup::Admitted(StartupDocument { plan, encoding })
    }

    #[test]
    fn no_arguments_means_new_workbook() {
        assert_eq!(parse(&[]), Ok(Invocation::New));
    }

    #[test]
    fn single_positional_argument_is_a_file() {
        assert_eq!(parse(&["book.xlsx"]), Ok(auto(PathBuf::from("book.xlsx"))));
    }

    #[test]
    fn second_positional_argument_is_a_usage_error() {
        assert_eq!(
            parse(&["a.xlsx", "b.xlsx"]),
            Err(UsageError::TooManyArguments)
        );
    }

    #[test]
    fn help_flags_are_recognized() {
        assert_eq!(parse(&["-h"]), Ok(Invocation::Help));
        assert_eq!(parse(&["--help"]), Ok(Invocation::Help));
    }

    #[test]
    fn version_flags_are_recognized() {
        assert_eq!(parse(&["-V"]), Ok(Invocation::Version));
        assert_eq!(parse(&["--version"]), Ok(Invocation::Version));
    }

    #[test]
    fn unknown_flags_are_usage_errors() {
        assert_eq!(
            parse(&["--bogus"]),
            Err(UsageError::UnknownFlag("--bogus".to_string()))
        );
        assert_eq!(
            parse(&["-x"]),
            Err(UsageError::UnknownFlag("-x".to_string()))
        );
    }

    fn unique_temp_path(label: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("excel-rs-cli-{label}-{nanos}"))
    }

    #[test]
    fn missing_file_in_existing_directory_becomes_new_at() {
        // #124：缺檔的存檔目標只認 .xlsx，副檔名不分大小寫。
        let dir = unique_temp_path("resolve-new");
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["book.xlsx", "BOOK.XLSX"] {
            let path = dir.join(name);
            let resolved = resolve_startup(auto(path.clone())).unwrap();
            assert_eq!(
                resolved,
                admitted(Admitted::New(path), EncodingChoice::Auto),
                "{name}"
            );
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn missing_non_xlsx_targets_are_startup_errors_not_new_targets() {
        // #124：`.csv`／`.xls`／`.txt`／無副檔名都不能當新檔的存檔目標；
        // 啟動解析就擋，訊息中的路徑只出現一次，也不建立檔案。
        let dir = unique_temp_path("resolve-non-xlsx");
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["data.csv", "data.xls", "data.txt", "data"] {
            let path = dir.join(name);
            let err = resolve_startup(auto(path.clone())).unwrap_err();
            assert_eq!(
                err.to_string(),
                format!(
                    "excel-rs: 開啟失敗：{}：{}",
                    path.display(),
                    crate::format::SAVE_TARGET_REASON
                ),
                "{name}"
            );
            assert!(!path.exists(), "resolution must not create {name}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn help_states_the_xlsx_only_save_rule() {
        // #129：`-h` 列齊全部支援副檔名並說只有 .xlsx 能存；`:help` 也把
        // 同一份清單放在狀態列開頭（見 src/tests.rs）。
        assert!(
            HELP.contains(crate::format::SAVE_TARGET_REASON),
            "HELP must carry the shared save-target reason: {HELP}"
        );
        assert!(!HELP.contains("不能寫回"), "HELP: {HELP}");
        for extension in [
            "xlsx", "xlsm", "xltx", "xltm", "xlam", "xls", "xlt", "xla", "xlsb", "ods", "csv",
        ] {
            assert!(
                HELP.contains(&format!(".{extension}")),
                "HELP must list .{extension}: {HELP}"
            );
        }
    }

    #[test]
    fn existing_csv_in_either_case_opens() {
        let dir = unique_temp_path("resolve-csv-open");
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["data.csv", "DATA.CSV"] {
            let path = dir.join(name);
            std::fs::write(&path, "a,b\n").unwrap();
            assert_eq!(
                resolve_startup(auto(path.clone())).unwrap(),
                admitted(Admitted::Open(path), EncodingChoice::Auto),
                "fixture {name}"
            );
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn bare_filename_uses_the_current_directory_as_parent() {
        // 裸檔名（無目錄）的父目錄是 cwd；#124 之後缺檔目標只認 .xlsx。
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = PathBuf::from(format!("excel-rs-cli-bare-{nanos}.xlsx"));
        assert!(!path.exists(), "fixture must not exist");
        let resolved = resolve_startup(auto(path.clone())).unwrap();
        assert_eq!(
            resolved,
            admitted(Admitted::New(path), EncodingChoice::Auto)
        );
    }

    #[test]
    fn missing_parent_directory_is_a_startup_error() {
        let dir = unique_temp_path("resolve-missing");
        let parent = dir.join("no-such-dir");
        let path = parent.join("book.xlsx");
        let err = resolve_startup(auto(path.clone())).unwrap_err();
        let message = err.to_string();
        assert!(message.contains("開啟失敗"), "got: {message}");
        assert!(
            message.contains(&path.display().to_string()),
            "got: {message}"
        );
        assert!(message.contains("目錄不存在"), "got: {message}");
        assert!(!parent.exists(), "fixture parent must not exist");
    }

    #[test]
    fn invalid_file_names_are_startup_errors_with_the_path_once() {
        // #90 review：`/`、`..`、`dir/`、空字串都沒有可用檔名；不得當成
        // 開啟或新檔目標，且啟動訊息只帶一次路徑。
        let missing_dir = unique_temp_path("resolve-invalid");
        let dir_slash = format!("{}/", missing_dir.display());
        let cases = [
            PathBuf::from("/"),
            PathBuf::from(".."),
            PathBuf::from(dir_slash.as_str()),
            PathBuf::from(""),
        ];
        for path in cases {
            let err = resolve_startup(auto(path.clone())).unwrap_err();
            let message = err.to_string();
            assert!(message.contains("開啟失敗"), "got: {message}");
            assert!(message.contains("無效的檔名"), "got: {message}");
            let shown = path.display().to_string();
            if !shown.is_empty() {
                assert_eq!(
                    message.matches(&shown).count(),
                    1,
                    "path must appear once in {message}"
                );
            }
        }
    }

    #[test]
    fn existing_file_opens() {
        let dir = unique_temp_path("resolve-open");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("book.xlsx");
        std::fs::write(&path, b"not read by resolution").unwrap();
        let resolved = resolve_startup(auto(path.clone())).unwrap();
        assert_eq!(
            resolved,
            admitted(Admitted::Open(path), EncodingChoice::Auto)
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn load_failure_keeps_the_open_failure_path_once() {
        let path = PathBuf::from("sub/book.xlsx");
        let err = StartupError::load_failed(&path, LoadError::Read("權限不足".to_string()));
        assert_eq!(
            err.to_string(),
            format!("excel-rs: 開啟失敗：{}：讀取失敗：權限不足", path.display())
        );
    }

    #[test]
    fn refusal_keeps_the_reason_and_the_path_once() {
        let path = PathBuf::from("book.xlsx");
        let err = StartupError::new(StartupCause::Refused(Refusal::NotSaveTarget), path.clone());
        assert_eq!(
            err.to_string(),
            format!(
                "excel-rs: 開啟失敗：{}：{}",
                path.display(),
                crate::format::SAVE_TARGET_REASON
            )
        );
    }

    #[test]
    fn special_invocations_pass_through_resolution() {
        assert_eq!(resolve_startup(Invocation::New).unwrap(), Startup::New);
        assert_eq!(resolve_startup(Invocation::Help).unwrap(), Startup::Help);
        assert_eq!(
            resolve_startup(Invocation::Version).unwrap(),
            Startup::Version
        );
    }

    #[test]
    fn encoding_option_carries_the_choice_with_the_single_csv() {
        // #140：`--encoding <名稱>` 與 `--encoding=<名稱>` 同義；位置參數可
        // 在前或在後，副檔名不分大小寫。
        let explicit = EncodingChoice::Explicit(FileEncoding::Big5);
        assert_eq!(
            parse(&["--encoding", "big5", "data.csv"]),
            Ok(Invocation::File(PathBuf::from("data.csv"), explicit))
        );
        assert_eq!(
            parse(&["data.csv", "--encoding=big5"]),
            Ok(Invocation::File(PathBuf::from("data.csv"), explicit))
        );
        assert_eq!(
            parse(&["--encoding=cp950", "DATA.CSV"]),
            Ok(Invocation::File(
                PathBuf::from("DATA.CSV"),
                EncodingChoice::Explicit(FileEncoding::Big5)
            ))
        );
    }

    #[test]
    fn encoding_option_requires_exactly_one_csv_positional() {
        // #140：沒有位置參數、非 .csv、第二個位置參數都是用法錯誤；只看
        // 副檔名，不看檔案是否存在。
        assert_eq!(
            parse(&["--encoding", "big5"]),
            Err(UsageError::MissingEncodingFile)
        );
        for name in ["book.xlsx", "notes.txt", "plain"] {
            assert_eq!(
                parse(&["--encoding", "big5", name]),
                Err(UsageError::EncodingOnlyForCsv),
                "{name}"
            );
        }
        assert_eq!(
            parse(&["--encoding", "big5", "a.csv", "b.csv"]),
            Err(UsageError::TooManyArguments)
        );
    }

    #[test]
    fn encoding_option_rejects_unknown_names_missing_values_and_repeats() {
        // #140：未知名稱有專屬訊息；缺值與重複指定都是用法錯誤。
        assert_eq!(
            parse(&["--encoding", "koi8-r", "data.csv"]),
            Err(UsageError::UnsupportedEncoding("koi8-r".to_string()))
        );
        assert_eq!(
            parse(&["--encoding"]),
            Err(UsageError::MissingEncodingValue)
        );
        assert_eq!(
            parse(&["--encoding=", "data.csv"]),
            Err(UsageError::MissingEncodingValue)
        );
        assert_eq!(
            parse(&["--encoding", "big5", "--encoding=cp950", "data.csv"]),
            Err(UsageError::DuplicateEncoding)
        );
    }

    #[test]
    fn usage_errors_use_the_encoding_aware_usage_line() {
        // #140：所有用法錯誤共用同一條用法行；未知名稱保留專屬訊息。
        let usage = "用法：excel-rs [--encoding <編碼>] [檔案]\n使用 -h 或 --help 查看說明。";
        for err in [
            UsageError::MissingEncodingValue,
            UsageError::DuplicateEncoding,
            UsageError::MissingEncodingFile,
            UsageError::EncodingOnlyForCsv,
        ] {
            assert!(
                err.to_string().ends_with(usage),
                "{err:?} must end with the shared usage block: {err}"
            );
        }
        let unknown = UsageError::UnsupportedEncoding("koi8-r".to_string()).to_string();
        assert_eq!(unknown, format!("不支援的編碼：koi8-r\n{usage}"));
    }

    #[test]
    fn help_lists_the_encoding_option_and_names() {
        // #140：`-h` 的用法行帶 `[--encoding <編碼>]`，並逐字列出七個
        // canonical 名稱與別名（全形括號）；既有格式清單與存檔規則不變。
        // canonical 清單由 `FileEncoding::ALL` 單一來源驅動，漏改 HELP 時
        // 這裡失敗；別名是使用者可見文案，逐字釘住。
        assert!(
            HELP.contains("用法：excel-rs [--encoding <編碼>] [檔案]"),
            "HELP usage line must offer --encoding: {HELP}"
        );
        for encoding in FileEncoding::ALL {
            assert!(
                HELP.contains(encoding.label()),
                "HELP must list the canonical label {}: {HELP}",
                encoding.label()
            );
        }
        for name in [
            "big5（cp950）",
            "gbk（gb2312）",
            "shift_jis（sjis）",
            "euc-kr（cp949）",
            "windows-1252（cp1252）",
        ] {
            assert!(HELP.contains(name), "HELP must list {name}: {HELP}");
        }
        for alias in [
            "ms950",
            "cp936",
            "cp932",
            "windows-31j",
            "ms932",
            "ksc5601",
            "latin1",
            "iso-8859-1",
        ] {
            assert!(HELP.contains(alias), "HELP must list alias {alias}: {HELP}");
        }
    }

    #[test]
    fn resolve_startup_carries_the_encoding_choice_to_the_admitted_file() {
        // #140：啟動解析把選擇放進 Startup，main 再傳給初始文件；CSV 的
        // 准入維持 path-only。
        let dir = unique_temp_path("resolve-encoding");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("data.csv");
        std::fs::write(&path, b"a,b\n").unwrap();
        assert_eq!(
            resolve_startup(Invocation::File(
                path.clone(),
                EncodingChoice::Explicit(FileEncoding::Big5)
            ))
            .unwrap(),
            admitted(
                Admitted::Open(path.clone()),
                EncodingChoice::Explicit(FileEncoding::Big5)
            )
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn missing_csv_with_encoding_is_still_the_save_target_refusal() {
        // #140：`--encoding` 搭配不存在的 .csv 不是用法錯誤；沿用既有的
        // 存檔目標拒絕（exit 1 在 tests/cli.rs），也不建立檔案。
        let dir = unique_temp_path("resolve-encoding-missing");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("missing.csv");
        let err = resolve_startup(Invocation::File(
            path.clone(),
            EncodingChoice::Explicit(FileEncoding::Big5),
        ))
        .unwrap_err();
        assert_eq!(
            err.to_string(),
            format!(
                "excel-rs: 開啟失敗：{}：{}",
                path.display(),
                crate::format::SAVE_TARGET_REASON
            )
        );
        assert!(!path.exists(), "resolution must not create the CSV");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
