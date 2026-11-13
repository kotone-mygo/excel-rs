//! 程序邊界測試（#93）：以 `CARGO_BIN_EXE_excel-rs` 驗證結束碼與 stderr／stdout。
//!
//! 只跑不會進 TUI 的啟動路徑；成功啟動的路徑由 `src/cli.rs` 的純函式單測
//! 覆蓋。每次 spawn 都有逾時，避免行為退化時卡住整個測試套件。

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// 子程序的一次執行結果。
struct ProcessOutput {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

/// 執行 `excel-rs` 並等它結束（逾時視為失敗，避免誤入 TUI 卡死）。
fn run<I, S>(args: I) -> ProcessOutput
where
    I: IntoIterator<Item = S>,
    S: Into<OsString>,
{
    let args: Vec<OsString> = args.into_iter().map(Into::into).collect();
    let dir = unique_temp_dir("run");
    let stdout_path = dir.join("stdout");
    let stderr_path = dir.join("stderr");
    let stdout = std::fs::File::create(&stdout_path).expect("create stdout capture");
    let stderr = std::fs::File::create(&stderr_path).expect("create stderr capture");
    let mut child = Command::new(env!("CARGO_BIN_EXE_excel-rs"))
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::from(stdout))
        .stderr(Stdio::from(stderr))
        .spawn()
        .expect("spawn excel-rs");
    let deadline = Instant::now() + Duration::from_secs(10);
    let status = loop {
        if let Some(status) = child.try_wait().expect("wait for excel-rs") {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("excel-rs {args:?} did not exit within 10s (did it enter the TUI?)");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let stdout = std::fs::read_to_string(&stdout_path).unwrap_or_default();
    let stderr = std::fs::read_to_string(&stderr_path).unwrap_or_default();
    let _ = std::fs::remove_dir_all(&dir);
    ProcessOutput {
        code: status.code(),
        stdout,
        stderr,
    }
}

fn unique_temp_dir(label: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("excel-rs-cli-{label}-{nanos}"));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn help_flags_exit_zero_and_point_to_help() {
    for flag in ["--help", "-h"] {
        let out = run([flag]);
        assert_eq!(out.code, Some(0), "{flag} stderr: {}", out.stderr);
        // #140：用法行多了 `[--encoding <編碼>]`；既有格式清單與存檔規則不變。
        assert!(
            out.stdout
                .contains("用法：excel-rs [--encoding <編碼>] [檔案]"),
            "{flag} stdout: {}",
            out.stdout
        );
        assert!(
            out.stdout.contains(":help"),
            "{flag} stdout: {}",
            out.stdout
        );
        assert!(
            out.stdout.contains(".xlsx"),
            "{flag} stdout must mention .xlsx: {}",
            out.stdout
        );
        assert!(
            out.stdout.contains("只有 .xlsx 與 .csv 能存"),
            "{flag} stdout must explain xlsx and csv can be saved: {}",
            out.stdout
        );
        // #129：`-h` 是完整格式清單的家；全部支援副檔名都要出現。
        for extension in [
            "xlsx", "xlsm", "xltx", "xltm", "xlam", "xls", "xlt", "xla", "xlsb", "ods", "csv",
        ] {
            assert!(
                out.stdout.contains(&format!(".{extension}")),
                "{flag} stdout must list .{extension}: {}",
                out.stdout
            );
        }
        // #140：七個 canonical 編碼名稱與常用別名逐字列出（全形括號）。
        for name in [
            "utf-8",
            "big5（cp950）",
            "gbk（gb2312）",
            "gb18030",
            "shift_jis（sjis）",
            "euc-kr（cp949）",
            "windows-1252（cp1252）",
        ] {
            assert!(
                out.stdout.contains(name),
                "{flag} stdout must list encoding {name}: {}",
                out.stdout
            );
        }
    }
}

#[test]
fn encoding_usage_errors_exit_two_before_the_tui() {
    // #140：缺值、重複、沒有位置參數、位置參數不是 .csv、未知名稱都在
    // 進 TUI 前以 exit 2 結束；stderr 帶說明與同步的用法行，不建立檔案。
    let dir = unique_temp_dir("encoding-usage");
    let csv = dir.join("data.csv");
    let xlsx = dir.join("book.xlsx");
    let txt = dir.join("notes.txt");
    let cases: Vec<(Vec<OsString>, &str)> = vec![
        (vec![OsString::from("--encoding")], "--encoding 缺少值"),
        (
            vec![OsString::from("--encoding="), csv.clone().into_os_string()],
            "--encoding 缺少值",
        ),
        (
            vec![OsString::from("--encoding"), OsString::from("big5")],
            "--encoding 需要一個 .csv 位置參數",
        ),
        (
            vec![
                OsString::from("--encoding"),
                OsString::from("big5"),
                xlsx.clone().into_os_string(),
            ],
            "--encoding 只適用於 .csv 檔",
        ),
        (
            vec![
                OsString::from("--encoding"),
                OsString::from("big5"),
                txt.clone().into_os_string(),
            ],
            "--encoding 只適用於 .csv 檔",
        ),
        (
            vec![
                OsString::from("--encoding"),
                OsString::from("big5"),
                OsString::from("--encoding=cp950"),
                csv.clone().into_os_string(),
            ],
            "--encoding 只能指定一次",
        ),
        (
            vec![
                OsString::from("--encoding"),
                OsString::from("koi8-r"),
                csv.clone().into_os_string(),
            ],
            "不支援的編碼：koi8-r",
        ),
    ];
    for (args, wanted) in cases {
        let out = run(args.clone());
        assert_eq!(
            out.code,
            Some(2),
            "{args:?} must be a usage error; stderr: {}",
            out.stderr
        );
        assert!(
            out.stderr.contains(wanted),
            "{args:?} stderr must explain {wanted}: {}",
            out.stderr
        );
        assert!(
            out.stderr
                .contains("用法：excel-rs [--encoding <編碼>] [檔案]"),
            "{args:?} stderr must use the shared usage line: {}",
            out.stderr
        );
        assert!(
            !out.stderr.contains("開啟失敗"),
            "{args:?} is a usage error, not an open failure: {}",
            out.stderr
        );
    }
    for path in [&csv, &xlsx, &txt] {
        assert!(!path.exists(), "usage errors must not create {path:?}");
    }
    std::fs::remove_dir_all(&dir).expect("clean temp dir");
}

#[test]
fn encoding_with_missing_csv_reaches_admission_instead_of_the_save_rule() {
    // #140、#166：`--encoding` 搭配缺檔的 .csv 是合法的存檔目標，啟動失敗
    // 只來自父目錄不存在（不是用法錯誤，也不是「不能存」）；不建立檔案。
    let dir = unique_temp_dir("encoding-missing-csv");
    let parent = dir.join("nope");
    let path = parent.join("missing.csv");
    let out = run([
        OsString::from("--encoding"),
        OsString::from("big5"),
        path.clone().into_os_string(),
    ]);
    assert_eq!(out.code, Some(1), "stderr: {}", out.stderr);
    assert_eq!(
        out.stderr.trim_end(),
        format!(
            "excel-rs: 開啟失敗：{}：目錄不存在：{}",
            path.display(),
            parent.display()
        ),
        "stderr: {}",
        out.stderr
    );
    assert!(
        !out.stderr.contains("只有 .xlsx"),
        "a missing .csv must pass the save-target check: {}",
        out.stderr
    );
    assert!(!path.exists(), "startup must not create the CSV");
    std::fs::remove_dir_all(&dir).expect("clean temp dir");
}

#[test]
fn encoding_flag_reaches_the_csv_decoder_at_startup() {
    // #140：成功的啟動把 `--encoding` 傳到初始文件，結果與 `:e ++enc=`
    // 相同。這裡用解不開的 CSV 留在程序邊界上驗證選擇真的到了解碼器：
    // 沒有旗標是 `不是 UTF-8 文字`，指定 big5 後是 `不是 big5 文字`。
    let dir = unique_temp_dir("encoding-decode");
    let path = dir.join("data.csv");
    std::fs::write(&path, b"ok,\xff\n").expect("write invalid Big5 fixture");

    let auto = run([path.as_os_str()]);
    assert_eq!(auto.code, Some(1), "stderr: {}", auto.stderr);
    assert!(
        auto.stderr.contains("不是 UTF-8 文字"),
        "auto must stay strict UTF-8: {}",
        auto.stderr
    );

    let big5 = run([
        OsString::from("--encoding"),
        OsString::from("big5"),
        path.clone().into_os_string(),
    ]);
    assert_eq!(big5.code, Some(1), "stderr: {}", big5.stderr);
    assert!(
        big5.stderr
            .contains(&format!("開啟失敗：{}：不是 big5 文字", path.display())),
        "the explicit choice must reach the CSV decoder: {}",
        big5.stderr
    );
    assert!(
        !big5.stderr.contains("byte"),
        "byte offset must stay out of stderr: {}",
        big5.stderr
    );

    let utf8 = run([
        OsString::from("--encoding=utf-8"),
        path.clone().into_os_string(),
    ]);
    assert_eq!(utf8.code, Some(1), "stderr: {}", utf8.stderr);
    assert!(
        utf8.stderr.contains("不是 UTF-8 文字"),
        "explicit utf-8 must stay strict UTF-8: {}",
        utf8.stderr
    );

    // `--encoding=<名稱>` 走同一條接線：等號形式也把 big5 帶到解碼器。
    let big5_equals = run([
        OsString::from("--encoding=big5"),
        path.clone().into_os_string(),
    ]);
    assert_eq!(big5_equals.code, Some(1), "stderr: {}", big5_equals.stderr);
    assert!(
        big5_equals
            .stderr
            .contains(&format!("開啟失敗：{}：不是 big5 文字", path.display())),
        "the equals form must reach the CSV decoder: {}",
        big5_equals.stderr
    );
    std::fs::remove_dir_all(&dir).expect("clean temp dir");
}

#[test]
fn missing_non_save_targets_exit_one_before_the_tui_with_the_path_once() {
    // #124、#166：只有 .xlsx 與 .csv 能當存檔目標；缺檔的 .xls／.txt／無
    // 副檔名在啟動就拒絕（run 的 10 秒逾時釘住不進 TUI）。
    let dir = unique_temp_dir("missing-non-save-target");
    for name in ["missing.xls", "missing.txt", "plain"] {
        let path = dir.join(name);
        let out = run([path.as_os_str()]);
        assert_eq!(out.code, Some(1), "{name} stderr: {}", out.stderr);
        let expected = format!(
            "excel-rs: 開啟失敗：{}：只有 .xlsx 與 .csv 能存",
            path.display()
        );
        assert_eq!(out.stderr.trim_end(), expected, "{name}");
        assert_eq!(
            occurrences(&out.stderr, &path.display().to_string()),
            1,
            "{name}: path must appear once: {}",
            out.stderr
        );
        assert!(!path.exists(), "startup must not create {name}");
    }
    std::fs::remove_dir_all(&dir).expect("clean temp dir");
}

#[test]
fn version_flags_exit_zero_with_package_version() {
    for flag in ["--version", "-V"] {
        let out = run([flag]);
        assert_eq!(out.code, Some(0), "{flag} stderr: {}", out.stderr);
        assert!(
            out.stdout.contains(env!("CARGO_PKG_VERSION")),
            "{flag} stdout: {}",
            out.stdout
        );
        assert!(
            out.stdout.contains("excel-rs"),
            "{flag} stdout: {}",
            out.stdout
        );
    }
}

#[test]
fn unknown_flag_is_a_usage_error() {
    let out = run(["--definitely-not-a-flag"]);
    assert_eq!(out.code, Some(2), "stderr: {}", out.stderr);
    assert!(out.stderr.contains("用法"), "stderr: {}", out.stderr);
}

#[test]
fn second_positional_argument_is_a_usage_error() {
    let out = run(["one.xlsx", "two.xlsx"]);
    assert_eq!(out.code, Some(2), "stderr: {}", out.stderr);
    assert!(out.stderr.contains("用法"), "stderr: {}", out.stderr);
}

#[test]
fn corrupt_workbook_exits_one_with_open_failure() {
    let dir = unique_temp_dir("corrupt");
    let path = dir.join("broken.xlsx");
    std::fs::write(&path, b"this is not an xlsx").expect("write corrupt fixture");
    let out = run([path.as_os_str()]);
    assert_eq!(out.code, Some(1), "stderr: {}", out.stderr);
    assert!(out.stderr.contains("開啟失敗"), "stderr: {}", out.stderr);
    std::fs::remove_dir_all(&dir).expect("clean temp dir");
}

#[test]
fn non_utf8_csv_exits_one_with_friendly_message() {
    let dir = unique_temp_dir("non-utf8-csv");
    let path = dir.join("data.csv");
    std::fs::write(&path, b"ok,\xff\n").expect("write non-UTF-8 csv fixture");
    let out = run([path.as_os_str()]);
    assert_eq!(out.code, Some(1), "stderr: {}", out.stderr);
    assert!(
        out.stderr
            .contains(&format!("開啟失敗：{}：不是 UTF-8 文字", path.display())),
        "stderr: {}",
        out.stderr
    );
    assert!(
        !out.stderr.contains("byte"),
        "byte offset must stay out of stderr: {}",
        out.stderr
    );
    std::fs::remove_dir_all(&dir).expect("clean temp dir");
}

#[test]
fn zip_disguised_csv_exits_one_with_not_csv_message() {
    let dir = unique_temp_dir("zip-disguised-csv");
    let path = dir.join("disguised.csv");
    std::fs::write(&path, b"PK\x03\x04rest").expect("write ZIP-disguised csv fixture");
    let out = run([path.as_os_str()]);
    assert_eq!(out.code, Some(1), "stderr: {}", out.stderr);
    assert!(
        out.stderr.contains(&format!(
            "開啟失敗：{}：內容不是 CSV（副檔名與內容不符？）",
            path.display()
        )),
        "stderr: {}",
        out.stderr
    );
    assert!(
        !out.stderr.contains("不是有效的活頁簿"),
        "stderr: {}",
        out.stderr
    );
    std::fs::remove_dir_all(&dir).expect("clean temp dir");
}

#[test]
fn missing_parent_directory_exits_one() {
    let dir = unique_temp_dir("missing-parent");
    let path = dir.join("no-such-dir").join("book.xlsx");
    let out = run([path.as_os_str()]);
    assert_eq!(out.code, Some(1), "stderr: {}", out.stderr);
    assert!(out.stderr.contains("開啟失敗"), "stderr: {}", out.stderr);
    assert!(!path.exists(), "startup must not create the target");
    std::fs::remove_dir_all(&dir).expect("clean temp dir");
}

/// stderr 中 `needle` 出現的次數（釘住啟動訊息不重複路徑）。
fn occurrences(haystack: &str, needle: &str) -> usize {
    haystack.matches(needle).count()
}

#[test]
fn invalid_startup_paths_exit_one_with_the_path_once() {
    // #90 review：`..`、`dir/`、空字串都沒有可用檔名；不得被當成
    // Open／NewAt。exit 1，stderr 有一級訊息，且路徑只出現一次。
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let missing_dir = format!("excel-rs-cli-missing-{nanos}/");
    let cases: [(&str, Option<&str>); 3] = [
        ("..", Some("..")),
        (missing_dir.as_str(), Some(missing_dir.as_str())),
        ("", None),
    ];
    for (arg, shown) in cases {
        let out = run([arg]);
        assert_eq!(out.code, Some(1), "{arg:?} stderr: {}", out.stderr);
        assert!(
            out.stderr.contains("開啟失敗"),
            "{arg:?} stderr: {}",
            out.stderr
        );
        assert!(
            out.stderr.contains("無效的檔名"),
            "{arg:?} stderr: {}",
            out.stderr
        );
        if let Some(shown) = shown {
            assert_eq!(
                occurrences(&out.stderr, shown),
                1,
                "{arg:?} path must appear once: {}",
                out.stderr
            );
        }
    }
}

#[test]
fn directory_startup_exits_one_with_the_path_once() {
    // #90 review：目錄由 app 的「開啟失敗：<路徑>：是目錄」回報；啟動
    // 前綴與 app 前綴共用同一個路徑，不重複。
    let dir = unique_temp_dir("startup-directory");
    let out = run([dir.as_os_str()]);
    assert_eq!(out.code, Some(1), "stderr: {}", out.stderr);
    assert!(out.stderr.contains("開啟失敗"), "stderr: {}", out.stderr);
    assert!(out.stderr.contains("是目錄"), "stderr: {}", out.stderr);
    assert_eq!(
        occurrences(&out.stderr, &dir.display().to_string()),
        1,
        "path must appear once: {}",
        out.stderr
    );
    std::fs::remove_dir_all(&dir).expect("clean temp dir");
}

#[cfg(unix)]
#[test]
fn non_regular_startup_file_exits_one_with_the_path_once() {
    // #135：存在的特殊檔（裝置、FIFO）不是可開啟的文件；啟動走 NotAFile。
    let out = run(["/dev/null"]);
    assert_eq!(out.code, Some(1), "stderr: {}", out.stderr);
    assert!(out.stderr.contains("開啟失敗"), "stderr: {}", out.stderr);
    assert!(out.stderr.contains("不是檔案"), "stderr: {}", out.stderr);
    assert_eq!(
        occurrences(&out.stderr, "/dev/null"),
        1,
        "path must appear once: {}",
        out.stderr
    );
}
