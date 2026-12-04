//! 文件准入（#135）：路徑＋意圖 → 可執行的計畫，或結構化的拒絕理由。
//!
//! 開啟與新檔共用這一份判定；`cli` 與 `app` 只負責把 [`Refusal`] 換成自己
//! 邊緣的措辭（啟動是 `excel-rs: 開啟失敗：<路徑>：<理由>`，狀態列是
//! `:e`／`:new` 沿用的那幾句）。拒絕理由不重複被准入的路徑；`MissingParent`
//! 只帶它指名的父目錄，因為理由本身就要說出那個目錄。
//!
//! 規則依意圖分開：`Intent::Open` 只問「這個路徑能不能讀」，不看副檔名；
//! `Intent::New` 只問「它能不能當存檔目標」，存檔格式白名單（xlsx 與 csv）、
//! 不存在與父目錄都在那裡。啟動只決定意圖（存在→Open、缺檔→New），再交給
//! 同一份判定。
//!
//! 行為由 ADR-0019（開啟／新檔與缺檔的不對稱）、ADR-0028（副檔名分派）與
//! ADR-0037（xlsx 與 csv 能存）釘住；本模組不改變任何使用者可見字串。

use std::fmt;
use std::path::{Path, PathBuf};

/// 使用者要對這個路徑做的事。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Intent {
    /// 開啟既有的檔案（`:e`、啟動的既有檔）。
    Open,
    /// 以這個路徑當新檔的存檔目標（`:new <路徑>`、啟動的缺檔）。
    New,
}

/// 准入的結果：呼叫端據此換文件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Admitted {
    /// 既有、可讀的普通檔。
    Open(PathBuf),
    /// 不存在、可當存檔目標的路徑；父目錄存在。
    New(PathBuf),
}

/// 換文件是否為強制變體（`:e!`／`:new!`，#155）。
///
/// 強制換文件等於明示丟棄：成功後才清被換掉那份文件的暫存檔；一般
/// `:e`／`:new` 不動任何暫存檔。用兩個變體而非 `bool`，呼叫端就不會出現
/// `apply_admitted(plan, encoding, false)` 這種讀不出語義的布林。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Forced {
    /// `:e!`／`:new!`（強制換文件）。
    Yes,
    /// 一般 `:e`／`:new`。
    No,
}

impl Forced {
    /// 由命令的 `!` 變體判定。
    pub(crate) fn from_bang(bang: bool) -> Self {
        if bang { Self::Yes } else { Self::No }
    }
}

impl Admitted {
    /// 計畫要處理的路徑（換文件與錯誤訊息都用它）。
    pub(crate) fn path(&self) -> &Path {
        match self {
            Self::Open(path) | Self::New(path) => path,
        }
    }
}

/// 拒絕理由；不重複被准入的路徑（`MissingParent` 只帶它指名的父目錄），
/// `Display` 就是啟動訊息裡「：」後面的那一段。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// 沒有可用的檔名（`/`、`..`、`dir/`、空字串）。
    InvalidName,
    /// Open 指到不存在的路徑。
    MissingFile,
    /// 存在但是目錄。
    Directory,
    /// 存在但不是普通檔（FIFO、裝置等）。
    NotAFile,
    /// 不是存檔格式（`.xlsx`／`.csv`），不能當存檔目標（ADR-0028、ADR-0037）。
    NotSaveTarget,
    /// New 的目標已經存在。
    AlreadyExists,
    /// 父目錄不存在（或不是目錄）。
    MissingParent(PathBuf),
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidName => f.write_str("無效的檔名"),
            Self::MissingFile => f.write_str("檔案不存在"),
            Self::Directory => f.write_str("是目錄"),
            Self::NotAFile => f.write_str("不是檔案"),
            Self::NotSaveTarget => f.write_str(crate::format::SAVE_TARGET_REASON),
            Self::AlreadyExists => f.write_str("檔案已存在（用 :e 開啟）"),
            Self::MissingParent(parent) => write!(f, "目錄不存在：{}", parent.display()),
        }
    }
}

/// 依 `intent` 判定 `path` 能不能成為文件。
pub(crate) fn admit(path: &Path, intent: Intent) -> Result<Admitted, Refusal> {
    if !crate::path::has_file_name(path) {
        return Err(Refusal::InvalidName);
    }
    match intent {
        Intent::Open => admit_open(path),
        Intent::New => admit_new(path),
    }
}

/// 啟動的位置參數：存在就開，缺檔就當新檔目標（ADR-0019）。
pub(crate) fn admit_startup(path: &Path) -> Result<Admitted, Refusal> {
    let intent = if path.exists() {
        Intent::Open
    } else {
        Intent::New
    };
    admit(path, intent)
}

fn admit_open(path: &Path) -> Result<Admitted, Refusal> {
    if !path.exists() {
        return Err(Refusal::MissingFile);
    }
    if path.is_dir() {
        return Err(Refusal::Directory);
    }
    if !path.is_file() {
        return Err(Refusal::NotAFile);
    }
    Ok(Admitted::Open(path.to_path_buf()))
}

fn admit_new(path: &Path) -> Result<Admitted, Refusal> {
    admit_new_target(path)?;
    Ok(Admitted::New(path.to_path_buf()))
}

/// 新檔的存檔目標（#124、#166／ADR-0028、ADR-0037）：只認 `.xlsx` 與 `.csv`，
/// 不能已存在，父目錄要在。
///
/// 存檔目標排在最前面：已存在的非存檔格式拿到的仍是存檔目標訊息，不是
/// 「檔案已存在」（`src/tests/cmdline.rs` 釘住的順序）。
fn admit_new_target(path: &Path) -> Result<(), Refusal> {
    if !crate::format::Format::is_save_target(path) {
        return Err(Refusal::NotSaveTarget);
    }
    if path.exists() {
        return Err(Refusal::AlreadyExists);
    }
    if let Some(parent) = crate::path::missing_parent(path) {
        return Err(Refusal::MissingParent(parent.to_path_buf()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unique_temp_path(label: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("excel-rs-admission-{label}-{nanos}"))
    }

    fn fixture(label: &str) -> PathBuf {
        let dir = unique_temp_path(label);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn open_intent_admits_any_existing_regular_file() {
        let dir = fixture("open");
        let xlsx = dir.join("book.xlsx");
        std::fs::write(&xlsx, b"x").unwrap();
        let csv = dir.join("data.csv");
        std::fs::write(&csv, b"a,b\n").unwrap();
        let subdir = dir.join("sub");
        std::fs::create_dir(&subdir).unwrap();

        assert_eq!(admit(&xlsx, Intent::Open), Ok(Admitted::Open(xlsx.clone())));
        // Open 不驗副檔名：既有檔一律交給讀取器（ADR-0019／ADR-0028）。
        assert_eq!(
            admit(&csv, Intent::Open),
            Ok(Admitted::Open(csv.clone())),
            "Open must not consult the extension"
        );
        assert_eq!(admit(&subdir, Intent::Open), Err(Refusal::Directory));
        assert_eq!(
            admit(&dir.join("missing.xlsx"), Intent::Open),
            Err(Refusal::MissingFile)
        );
        #[cfg(unix)]
        assert_eq!(
            admit(Path::new("/dev/null"), Intent::Open),
            Err(Refusal::NotAFile)
        );

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn new_intent_requires_a_missing_save_target_in_an_existing_parent() {
        let dir = fixture("new");
        let target = dir.join("draft.xlsx");
        assert_eq!(
            admit(&target, Intent::New),
            Ok(Admitted::New(target.clone()))
        );
        assert!(!target.exists(), "admission must not create the target");
        // #166：CSV 也是存檔格式，缺檔時可當新檔目標。
        let csv_target = dir.join("draft.csv");
        assert_eq!(
            admit(&csv_target, Intent::New),
            Ok(Admitted::New(csv_target.clone()))
        );
        assert!(!csv_target.exists(), "admission must not create the target");

        // 已存在的非存檔格式：存檔目標先於存在（`:new` 的既有順序）。
        let text = dir.join("notes.txt");
        std::fs::write(&text, b"notes\n").unwrap();
        assert_eq!(admit(&text, Intent::New), Err(Refusal::NotSaveTarget));

        // 已存在的存檔格式與同名目錄都是「已存在」，不是「是目錄」。
        let existing = dir.join("book.xlsx");
        std::fs::write(&existing, b"x").unwrap();
        assert_eq!(admit(&existing, Intent::New), Err(Refusal::AlreadyExists));
        let existing_csv = dir.join("taken.csv");
        std::fs::write(&existing_csv, b"a,b\n").unwrap();
        assert_eq!(
            admit(&existing_csv, Intent::New),
            Err(Refusal::AlreadyExists)
        );
        let directory_target = dir.join("dir.xlsx");
        std::fs::create_dir(&directory_target).unwrap();
        assert_eq!(
            admit(&directory_target, Intent::New),
            Err(Refusal::AlreadyExists)
        );

        let missing_parent = dir.join("nope").join("draft.xlsx");
        assert_eq!(
            admit(&missing_parent, Intent::New),
            Err(Refusal::MissingParent(dir.join("nope")))
        );
        assert_eq!(
            admit(&dir.join("notes"), Intent::New),
            Err(Refusal::NotSaveTarget)
        );

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn startup_opens_what_exists_and_plans_new_only_for_save_targets() {
        let dir = fixture("startup");
        let csv = dir.join("data.csv");
        std::fs::write(&csv, b"a,b\n").unwrap();
        assert_eq!(admit_startup(&csv), Ok(Admitted::Open(csv.clone())));

        let target = dir.join("book.xlsx");
        assert_eq!(admit_startup(&target), Ok(Admitted::New(target.clone())));
        // #166：缺檔的 .csv 也是新檔存檔目標。
        let csv_target = dir.join("draft.csv");
        assert_eq!(
            admit_startup(&csv_target),
            Ok(Admitted::New(csv_target.clone()))
        );

        let non_save_target = dir.join("data.txt");
        assert_eq!(admit_startup(&non_save_target), Err(Refusal::NotSaveTarget));

        let subdir = dir.join("sub");
        std::fs::create_dir(&subdir).unwrap();
        assert_eq!(admit_startup(&subdir), Err(Refusal::Directory));
        #[cfg(unix)]
        assert_eq!(
            admit_startup(Path::new("/dev/null")),
            Err(Refusal::NotAFile)
        );

        let missing_parent = dir.join("nope").join("book.xlsx");
        assert_eq!(
            admit_startup(&missing_parent),
            Err(Refusal::MissingParent(dir.join("nope")))
        );

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_same_path_plans_differently_per_intent() {
        // 入口映射：`:e` 走 Open、`:new` 走 New；同一條路徑在兩個意圖下答案不同。
        let dir = fixture("intent");
        let existing = dir.join("book.xlsx");
        std::fs::write(&existing, b"x").unwrap();
        assert_eq!(
            admit(&existing, Intent::Open),
            Ok(Admitted::Open(existing.clone()))
        );
        assert_eq!(admit(&existing, Intent::New), Err(Refusal::AlreadyExists));

        let missing = dir.join("new.xlsx");
        assert_eq!(admit(&missing, Intent::Open), Err(Refusal::MissingFile));
        assert_eq!(
            admit(&missing, Intent::New),
            Ok(Admitted::New(missing.clone()))
        );

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn invalid_names_are_refused_for_every_intent() {
        for name in ["", "/", "..", "dir/"] {
            let path = Path::new(name);
            assert_eq!(
                admit(path, Intent::Open),
                Err(Refusal::InvalidName),
                "{name:?}"
            );
            assert_eq!(
                admit(path, Intent::New),
                Err(Refusal::InvalidName),
                "{name:?}"
            );
            assert_eq!(admit_startup(path), Err(Refusal::InvalidName), "{name:?}");
        }
    }

    #[test]
    fn refusal_display_is_the_startup_reason_without_the_target_path() {
        let cases = [
            (Refusal::InvalidName, "無效的檔名"),
            (Refusal::MissingFile, "檔案不存在"),
            (Refusal::Directory, "是目錄"),
            (Refusal::NotAFile, "不是檔案"),
            (Refusal::NotSaveTarget, crate::format::SAVE_TARGET_REASON),
            (Refusal::AlreadyExists, "檔案已存在（用 :e 開啟）"),
        ];
        for (refusal, reason) in cases {
            assert_eq!(refusal.to_string(), reason, "{refusal:?}");
        }
        assert_eq!(
            Refusal::MissingParent(PathBuf::from("nope")).to_string(),
            "目錄不存在：nope"
        );
    }
}
