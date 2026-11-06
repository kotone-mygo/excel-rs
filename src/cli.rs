//! 命令列啟動參數（#93）。
//!
//! 分兩層： [`parse_args`] 只讀 argv（純函式，不碰檔案系統）；[`resolve_startup`]
//! 依路徑語義（有效檔名、存在、唯讀格式、父目錄）決定「開啟」或「新檔＋存檔
//! 目標」，是唯一會碰檔案系統的啟動解析。`main` 在進入終端機模式前完成兩層與
//! 初始文件套用。

use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};

/// 解析 argv 後的啟動請求（尚未碰檔案系統）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Invocation {
    /// 無位置參數：空白新簿。
    New,
    /// 位置參數：既有檔或新檔目標，由 [`resolve_startup`] 判定。
    File(PathBuf),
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
    /// 新檔，路徑即存檔目標（磁碟不建立檔案）。
    NewAt(PathBuf),
    /// 開啟既有檔。
    Open(PathBuf),
    /// 印用法並以 0 結束，不載 config、不進 TUI。
    Help,
    /// 印版本並以 0 結束，不載 config、不進 TUI。
    Version,
}

/// 用法錯誤（`main` 印 stderr 並以 2 結束）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UsageError {
    /// 以 `-` 起頭但不認識的旗標。
    UnknownFlag(String),
    /// 第二個位置參數。
    TooManyArguments,
}

impl fmt::Display for UsageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownFlag(flag) => writeln!(f, "未知的旗標：{flag}")?,
            Self::TooManyArguments => writeln!(f, "位置參數過多")?,
        }
        write!(f, "用法：excel-rs [檔案]\n使用 -h 或 --help 查看說明。")
    }
}

/// 解析 argv（不含程式名）。
///
/// 純函式：0 或 1 個位置參數；`-h`／`--help`、`-V`／`--version` 為旗標；
/// 其餘以 `-` 起頭的參數與第二個位置參數都是用法錯誤。help 優先於 version。
pub fn parse_args<I, S>(args: I) -> Result<Invocation, UsageError>
where
    I: IntoIterator<Item = S>,
    S: Into<OsString>,
{
    let mut help = false;
    let mut version = false;
    let mut file: Option<PathBuf> = None;
    for arg in args {
        let arg = arg.into();
        match arg.to_str() {
            Some("-h" | "--help") => help = true,
            Some("-V" | "--version") => version = true,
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
    Ok(if help {
        Invocation::Help
    } else if version {
        Invocation::Version
    } else {
        match file {
            Some(path) => Invocation::File(path),
            None => Invocation::New,
        }
    })
}

/// 依檔案系統把啟動請求解析成可執行的 [`Startup`]（`#93`；會碰檔案系統）。
///
/// 位置參數有有效檔名且存在→[`Startup::Open`]；不存在且不是 `.xlsx` 存檔
/// 目標→[`StartupError`]（不能當新檔的存檔目標）；其餘不存在者父目錄存在才
/// [`Startup::NewAt`]，否則 [`StartupError`]。無效檔名一律錯誤；空父目錄
/// （裸檔名）視為 cwd。
pub fn resolve_startup(invocation: Invocation) -> Result<Startup, StartupError> {
    match invocation {
        Invocation::New => Ok(Startup::New),
        Invocation::Help => Ok(Startup::Help),
        Invocation::Version => Ok(Startup::Version),
        Invocation::File(path) => resolve_file(path),
    }
}

/// 位置參數的路徑解析：有效檔名且存在→開啟；不存在且不是 `.xlsx`→錯誤；
/// 其餘不存在者父目錄存在才是新檔目標。
///
/// 路徑級錯誤（無效檔名、非 xlsx 的缺檔、缺父目錄）在這裡先擋，不進 app；
/// 因此 [`StartupError::from_app_error`] 只會看到 app 的「開啟失敗」。
fn resolve_file(path: PathBuf) -> Result<Startup, StartupError> {
    if !crate::path::has_file_name(&path) {
        return Err(StartupError::new(path, "無效的檔名".to_string()));
    }
    if path.exists() {
        return Ok(Startup::Open(path));
    }
    // 存檔目標只認 `.xlsx`（#124）：其他格式只能開啟，缺檔時不能變成
    // 「新檔＋存檔目標」；在進 app 前就擋，啟動訊息中的路徑只出現一次。
    if !crate::format::Format::is_save_target(&path) {
        return Err(StartupError::new(
            path,
            crate::format::SAVE_TARGET_REASON.to_string(),
        ));
    }
    if let Some(parent) = crate::path::missing_parent(&path) {
        let reason = format!("目錄不存在：{}", parent.display());
        return Err(StartupError::new(path, reason));
    }
    Ok(Startup::NewAt(path))
}

/// 啟動失敗（`main` 印 stderr 並以 1 結束）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartupError {
    path: PathBuf,
    reason: String,
}

impl StartupError {
    fn new(path: PathBuf, reason: String) -> Self {
        Self { path, reason }
    }

    /// 包裝 app 操作（`open_path`／`new_document`）的狀態列錯誤字串。
    ///
    /// 路徑級錯誤（無效檔名、缺檔、缺父目錄）已由 [`resolve_file`] 先擋，
    /// 正常啟動只會走到 app 的「開啟失敗：<路徑>：<原因>」；沿用它已帶的
    /// 路徑、只取原因，讓 [`Display`] 的啟動前綴是訊息裡唯一一次路徑。
    /// 非此形狀的錯誤（例如 resolve 後的檔案競態）由 [`Display`] 補前綴。
    pub fn from_app_error(path: &Path, error: String) -> Self {
        let prefix = format!("開啟失敗：{}：", path.display());
        let reason = match error.strip_prefix(&prefix) {
            Some(reason) => reason.to_string(),
            None => error,
        };
        Self::new(path.to_path_buf(), reason)
    }
}

impl fmt::Display for StartupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "excel-rs: 開啟失敗：{}：{}",
            self.path.display(),
            self.reason
        )
    }
}

/// CLI 用法文字（`-h`／`--help`；stdout、exit 0）。
pub const HELP: &str = "\
excel-rs — 終端機試算表（Vim 風格操控）

用法：excel-rs [檔案]

引數：
  <檔案>  開啟既有的檔案，或建立以該路徑為存檔目標的新檔（父目錄須存在）。

支援格式：.xlsx .xlsm .xltx .xltm .xlam .xls .xlt .xla .xlsb .ods .csv
  以上皆可開啟；只有 .xlsx 能存，其他格式為唯讀，存檔請用 :w <檔名>.xlsx

選項：
  -h, --help     顯示此說明
  -V, --version  顯示版本

在 app 內輸入 :help 查看指令摘要；支援格式見本說明。
";

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Invocation, UsageError> {
        parse_args(args.iter().copied().map(OsString::from))
    }

    #[test]
    fn no_arguments_means_new_workbook() {
        assert_eq!(parse(&[]), Ok(Invocation::New));
    }

    #[test]
    fn single_positional_argument_is_a_file() {
        assert_eq!(
            parse(&["book.xlsx"]),
            Ok(Invocation::File(PathBuf::from("book.xlsx")))
        );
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
            let resolved = resolve_startup(Invocation::File(path.clone()));
            assert_eq!(resolved, Ok(Startup::NewAt(path)), "{name}");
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
            let err = resolve_startup(Invocation::File(path.clone())).unwrap_err();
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
        // #129：`-h` 列齊全部支援副檔名並說只有 .xlsx 能存；`:help` 的
        // 單行狀態列以「支援格式見 -h」指路（見 src/tests.rs）。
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
                resolve_startup(Invocation::File(path.clone())),
                Ok(Startup::Open(path)),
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
        let resolved = resolve_startup(Invocation::File(path.clone()));
        assert_eq!(resolved, Ok(Startup::NewAt(path)));
    }

    #[test]
    fn missing_parent_directory_is_a_startup_error() {
        let dir = unique_temp_path("resolve-missing");
        let parent = dir.join("no-such-dir");
        let path = parent.join("book.xlsx");
        let err = resolve_startup(Invocation::File(path.clone())).unwrap_err();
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
        // Open／NewAt，且啟動訊息只帶一次路徑。
        let missing_dir = unique_temp_path("resolve-invalid");
        let dir_slash = format!("{}/", missing_dir.display());
        let cases = [
            PathBuf::from("/"),
            PathBuf::from(".."),
            PathBuf::from(dir_slash.as_str()),
            PathBuf::from(""),
        ];
        for path in cases {
            let err = resolve_startup(Invocation::File(path.clone())).unwrap_err();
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
        let resolved = resolve_startup(Invocation::File(path.clone()));
        assert_eq!(resolved, Ok(Startup::Open(path)));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn app_error_keeps_the_open_failure_path_once() {
        let path = PathBuf::from("book.xlsx");
        let app_error = format!("開啟失敗：{}：不是有效的活頁簿", path.display());
        let err = StartupError::from_app_error(&path, app_error);
        assert_eq!(
            err.to_string(),
            format!("excel-rs: 開啟失敗：{}：不是有效的活頁簿", path.display())
        );
    }

    #[test]
    fn app_error_without_path_prefix_is_wrapped() {
        // 路徑級錯誤已由 resolve 先擋；非「開啟失敗：<路徑>：」形狀的
        // app 錯誤（少見的競態）由啟動前綴包一次。
        let path = PathBuf::from("sub/book.xlsx");
        let err = StartupError::from_app_error(&path, "讀取失敗：權限不足".to_string());
        assert_eq!(
            err.to_string(),
            format!("excel-rs: 開啟失敗：{}：讀取失敗：權限不足", path.display())
        );
    }

    #[test]
    fn special_invocations_pass_through_resolution() {
        assert_eq!(resolve_startup(Invocation::New), Ok(Startup::New));
        assert_eq!(resolve_startup(Invocation::Help), Ok(Startup::Help));
        assert_eq!(resolve_startup(Invocation::Version), Ok(Startup::Version));
    }
}
