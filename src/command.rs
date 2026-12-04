//! 冒號命令（〈冒號命令〉）：拼法、參數語法、值詞彙與 usage 的唯一擁有者
//! （ADR-0065）。
//!
//! [`parse`] 把一整行換成 [`Request`] 或 [`CommandError`]；`app` 只執行 request，
//! 不切詞也不解析參數。活頁簿事實（工作表序號存不存在）與樣式套用留在 `app`。
//!
//! 本模組在 `app` 之下：可 import `encoding`／`format`／`model`，不得 import
//! `app`／`ui`（`command_has_no_sibling_dependency`）。

use std::path::Path;

use crate::encoding::{EncodingChoice, FileEncoding};
use crate::format::Format;
use crate::model::{Align, Fill, FontColour};

/// `:w`／`:wq` 的用法列（#166）：`++enc=` 只作用於 CSV 寫出，路徑可省略。
const WRITE_USAGE: &str = "用法：:w [++enc=<編碼>] [路徑]";

/// `:e`／`:e!` 的用法列（#138）：`++enc=` 只能放在路徑前面。
const OPEN_USAGE: &str = "用法：:e [++enc=<編碼>] <路徑>";

/// `:freeze` 的用法列：裸命令在游標凍結，`off` 取消。
const FREEZE_USAGE: &str = "用法：:freeze | :freeze off";

/// `:merge` 的用法列（無參數）。
const MERGE_USAGE: &str = "用法：:merge（無參數）";

/// `:unmerge` 的用法列（無參數）。
const UNMERGE_USAGE: &str = "用法：:unmerge（無參數）";

/// `:fill` 的用法列（無參數）。
const FILL_USAGE: &str = "用法：:fill（無參數）";

/// `:help` 的用法列（無參數；`:help <關鍵字>` 留給未來）。
const HELP_USAGE: &str = "用法：:help";

/// `:set` 的用法列：三個開關各 on／off。
const SET_USAGE: &str = "用法：:set vim on|off | :set mouse on|off | :set case on|off";

/// `:sheetnew` 的用法列：名稱必填。
const SHEETNEW_USAGE: &str = "用法：:sheetnew <名稱>";

/// `:sheetrename` 的用法列：1 基索引加名稱。
const SHEETRENAME_USAGE: &str = "用法：:sheetrename <索引> <名稱>";

/// `:sheetdelete` 的用法列：恰一個 1 基索引。
const SHEETDELETE_USAGE: &str = "用法：:sheetdelete <索引>";

/// `:sheetmove` 的用法列：兩個 1 基位置。
const SHEETMOVE_USAGE: &str = "用法：:sheetmove <起點> <終點>";

/// `:sheets` 的用法列（無參數）。
const SHEETS_USAGE: &str = "用法：:sheets（無參數）";

/// `:mark` 的用法列：恰一個小寫字母。
const MARK_USAGE: &str = "用法：:mark <a-z>";

/// `:delmark` 的用法列：恰一個小寫字母。
const DELMARK_USAGE: &str = "用法：:delmark <a-z>";

/// `:marks` 的用法列（無參數）。
const MARKS_USAGE: &str = "用法：:marks（無參數）";

/// `:g=` 的用法列（無參數）。
const AUTOFIT_USAGE: &str = "用法：:g=（無參數）";

/// 命令列的動詞（`:` 後面第一個字，含 `!` 與 `g=` 這類拼法）。
///
/// 拼法與意圖分開：這裡只有 26 個無 payload 的拼法，參數由
/// [`ColonCommand::request`] 換成 [`Request`]。`app` 只看 [`Request`]；這個型別
/// 留給模組本身與一覽覆蓋測試（`ALL`＋`spelling`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ColonCommand {
    /// `:w [++enc=…] [路徑]`
    Write,
    /// `:wq [++enc=…] [路徑]`
    WriteQuit,
    /// `:e [++enc=…] <路徑>`
    Open,
    /// `:e! [++enc=…] <路徑>`
    OpenForce,
    /// `:new [路徑]`
    New,
    /// `:new! [路徑]`
    NewForce,
    /// `:q`
    Quit,
    /// `:q!`
    QuitForce,
    /// `:bg <色名|#RRGGBB|none>`
    Background,
    /// `:fg <色名|#RRGGBB|none>`
    Foreground,
    /// `:align <left|center|right|none>`
    Align,
    /// `:freeze [off]`
    Freeze,
    /// `:merge`
    Merge,
    /// `:unmerge`
    Unmerge,
    /// `:fill`
    FillSeries,
    /// `:help`
    Help,
    /// `:set <名稱> on|off`
    Set,
    /// `:sheetnew <名稱>`
    SheetNew,
    /// `:sheetrename <索引> <名稱>`
    SheetRename,
    /// `:sheetdelete <索引>`
    SheetDelete,
    /// `:sheetmove <起點> <終點>`
    SheetMove,
    /// `:sheets`
    Sheets,
    /// `:mark <a-z>`
    Mark,
    /// `:delmark <a-z>`
    Delmark,
    /// `:marks`
    Marks,
    /// `:g=`
    Autofit,
}

impl ColonCommand {
    /// 每個拼法一次，順序即一覽 `命令區` 的閱讀順序（覆蓋測試遍歷它）。
    #[cfg(test)]
    pub(crate) const ALL: &'static [Self] = &[
        Self::Write,
        Self::Open,
        Self::OpenForce,
        Self::New,
        Self::NewForce,
        Self::Quit,
        Self::QuitForce,
        Self::WriteQuit,
        Self::SheetNew,
        Self::SheetRename,
        Self::SheetDelete,
        Self::SheetMove,
        Self::Sheets,
        Self::Mark,
        Self::Delmark,
        Self::Marks,
        Self::Freeze,
        Self::Background,
        Self::Foreground,
        Self::Align,
        Self::Set,
        Self::Help,
        Self::Merge,
        Self::Unmerge,
        Self::FillSeries,
        Self::Autofit,
    ];

    /// 命令列的第一個字 → 動詞；`None` 由 [`parse`] 報「未知命令」。
    pub(crate) fn parse(head: &str) -> Option<Self> {
        Some(match head {
            "w" => Self::Write,
            "wq" => Self::WriteQuit,
            "e" => Self::Open,
            "e!" => Self::OpenForce,
            "new" => Self::New,
            "new!" => Self::NewForce,
            "q" => Self::Quit,
            "q!" => Self::QuitForce,
            "bg" => Self::Background,
            "fg" => Self::Foreground,
            "align" => Self::Align,
            "freeze" => Self::Freeze,
            "merge" => Self::Merge,
            "unmerge" => Self::Unmerge,
            "fill" => Self::FillSeries,
            "help" => Self::Help,
            "set" => Self::Set,
            "sheetnew" => Self::SheetNew,
            "sheetrename" => Self::SheetRename,
            "sheetdelete" => Self::SheetDelete,
            "sheetmove" => Self::SheetMove,
            "sheets" => Self::Sheets,
            "mark" => Self::Mark,
            "delmark" => Self::Delmark,
            "marks" => Self::Marks,
            "g=" => Self::Autofit,
            _ => return None,
        })
    }

    /// 這個拼法在一覽裡被提到的字串（命令本身，不含參數）。
    ///
    /// 一覽只在少數列上佔一個 `key`（`:merge`／`:unmerge`／`:fill`／`:g=`
    /// 併在對應按鍵的 `desc` 裡），所以覆蓋測試比對的是整份目錄的文字，
    /// 不是只看 `key`：契約是「使用者在一覽裡看得到這個命令」。
    #[cfg(test)]
    pub(crate) fn spelling(self) -> &'static str {
        match self {
            Self::Write => ":w",
            Self::WriteQuit => ":wq",
            Self::Open => ":e",
            Self::OpenForce => ":e!",
            Self::New => ":new",
            Self::NewForce => ":new!",
            Self::Quit => ":q",
            Self::QuitForce => ":q!",
            Self::Background => ":bg",
            Self::Foreground => ":fg",
            Self::Align => ":align",
            Self::Freeze => ":freeze",
            Self::Merge => ":merge",
            Self::Unmerge => ":unmerge",
            Self::FillSeries => ":fill",
            Self::Help => ":help",
            Self::Set => ":set",
            Self::SheetNew => ":sheetnew",
            Self::SheetRename => ":sheetrename",
            Self::SheetDelete => ":sheetdelete",
            Self::SheetMove => ":sheetmove",
            Self::Sheets => ":sheets",
            Self::Mark => ":mark",
            Self::Delmark => ":delmark",
            Self::Marks => ":marks",
            Self::Autofit => ":g=",
        }
    }

    /// 這個拼法的用法列。`:new`／`:q`／`:bg`／`:fg`／`:align` 沒有用法錯誤
    /// （空白是合法輸入），回空字串；[`CommandError::Usage`] 只由有參數的 arm
    /// 產生。
    fn usage(self) -> &'static str {
        match self {
            Self::Write | Self::WriteQuit => WRITE_USAGE,
            Self::Open | Self::OpenForce => OPEN_USAGE,
            Self::Freeze => FREEZE_USAGE,
            Self::Merge => MERGE_USAGE,
            Self::Unmerge => UNMERGE_USAGE,
            Self::FillSeries => FILL_USAGE,
            Self::Help => HELP_USAGE,
            Self::Set => SET_USAGE,
            Self::SheetNew => SHEETNEW_USAGE,
            Self::SheetRename => SHEETRENAME_USAGE,
            Self::SheetDelete => SHEETDELETE_USAGE,
            Self::SheetMove => SHEETMOVE_USAGE,
            Self::Sheets => SHEETS_USAGE,
            Self::Mark => MARK_USAGE,
            Self::Delmark => DELMARK_USAGE,
            Self::Marks => MARKS_USAGE,
            Self::Autofit => AUTOFIT_USAGE,
            Self::New
            | Self::NewForce
            | Self::Quit
            | Self::QuitForce
            | Self::Background
            | Self::Foreground
            | Self::Align => "",
        }
    }

    /// 這個拼法的用法錯誤。
    fn usage_error(self) -> CommandError {
        CommandError::Usage {
            usage: self.usage(),
        }
    }

    /// 沒有參數的拼法：多餘的 `rest` 是用法錯誤。
    fn no_args(self, rest: &str) -> Result<(), CommandError> {
        if rest.is_empty() {
            Ok(())
        } else {
            Err(self.usage_error())
        }
    }

    /// 拼法加參數 → 意圖；參數不合語法回 [`CommandError`]。
    fn request(self, rest: &str) -> Result<Request<'_>, CommandError> {
        match self {
            Self::Write | Self::WriteQuit => {
                let (encoding, path) = parse_enc_prefix(rest, WRITE_USAGE)?;
                Ok(Request::Write {
                    target: non_empty(path),
                    encoding,
                    quit: self == Self::WriteQuit,
                })
            }
            Self::Open | Self::OpenForce => {
                let (encoding, path) = parse_enc_prefix(rest, self.usage())?;
                if path.is_empty() {
                    return Err(self.usage_error());
                }
                // 只有明確指定編碼時才檢查副檔名；非 CSV 不默默忽略選項。
                if encoding.is_some() && !Format::is_csv(Path::new(path)) {
                    return Err(CommandError::EncodingNotCsv);
                }
                Ok(Request::Open {
                    path,
                    encoding: encoding.map_or(EncodingChoice::Auto, EncodingChoice::Explicit),
                    forced: self == Self::OpenForce,
                })
            }
            Self::New | Self::NewForce => Ok(Request::New {
                path: non_empty(rest),
                forced: self == Self::NewForce,
            }),
            Self::Quit | Self::QuitForce => Ok(Request::Quit {
                force: self == Self::QuitForce,
            }),
            Self::Background => Ok(Request::Background {
                spec: non_empty(rest),
            }),
            Self::Foreground => Ok(Request::Foreground {
                spec: non_empty(rest),
            }),
            Self::Align => Ok(Request::Align {
                spec: non_empty(rest),
            }),
            Self::Freeze => match rest {
                "" => Ok(Request::Freeze { off: false }),
                "off" => Ok(Request::Freeze { off: true }),
                _ => Err(self.usage_error()),
            },
            Self::Merge => self.no_args(rest).map(|()| Request::Merge),
            Self::Unmerge => self.no_args(rest).map(|()| Request::Unmerge),
            Self::FillSeries => self.no_args(rest).map(|()| Request::FillSeries),
            Self::Help => self.no_args(rest).map(|()| Request::Help),
            Self::Set => match rest.split_whitespace().collect::<Vec<_>>().as_slice() {
                ["vim", "on"] => Ok(Request::Set {
                    setting: Setting::Vim,
                    on: true,
                }),
                ["vim", "off"] => Ok(Request::Set {
                    setting: Setting::Vim,
                    on: false,
                }),
                ["mouse", "on"] => Ok(Request::Set {
                    setting: Setting::Mouse,
                    on: true,
                }),
                ["mouse", "off"] => Ok(Request::Set {
                    setting: Setting::Mouse,
                    on: false,
                }),
                ["case", "on"] => Ok(Request::Set {
                    setting: Setting::Case,
                    on: true,
                }),
                ["case", "off"] => Ok(Request::Set {
                    setting: Setting::Case,
                    on: false,
                }),
                _ => Err(self.usage_error()),
            },
            Self::SheetNew => {
                let name = rest.trim();
                if name.is_empty() {
                    return Err(self.usage_error());
                }
                Ok(Request::SheetNew { name })
            }
            Self::SheetRename => {
                let Some((token, name)) = rest.split_once(char::is_whitespace) else {
                    return Err(self.usage_error());
                };
                let name = name.trim();
                if name.is_empty() {
                    return Err(self.usage_error());
                }
                Ok(Request::SheetRename {
                    index: parse_ordinal(token)?,
                    name,
                })
            }
            Self::SheetDelete => {
                let [index] = ordinals::<1>(rest, self.usage())?;
                Ok(Request::SheetDelete { index })
            }
            Self::SheetMove => {
                let [from, to] = ordinals::<2>(rest, self.usage())?;
                Ok(Request::SheetMove { from, to })
            }
            Self::Sheets => self.no_args(rest).map(|()| Request::Sheets),
            Self::Mark => {
                let Some(letter) = parse_mark_letter(rest) else {
                    return Err(self.usage_error());
                };
                Ok(Request::Mark { letter })
            }
            Self::Delmark => {
                let Some(letter) = parse_mark_letter(rest) else {
                    return Err(self.usage_error());
                };
                Ok(Request::Delmark { letter })
            }
            Self::Marks => self.no_args(rest).map(|()| Request::Marks),
            Self::Autofit => self.no_args(rest).map(|()| Request::Autofit),
        }
    }
}

/// 一行冒號命令解析後的意圖（22 個）。
///
/// 拼法（`:w`／`:wq`、`:e`／`:e!`、`:new`／`:new!`、`:q`／`:q!`）合併成同一個
/// variant 加旗標；`app` 的 `match` 因此一個 arm 對一個意圖，沒有 `_`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Request<'a> {
    /// `:w`／`:wq`：路徑可省略（寫回目前存檔目標）。
    Write {
        /// 這次的存檔目標；`None` 是文件自己的。
        target: Option<&'a str>,
        /// `++enc=` 明確指定的編碼（只對 CSV 生效，由存檔政策判定）。
        encoding: Option<FileEncoding>,
        /// `:wq`：寫出成功才離開。
        quit: bool,
    },
    /// `:e`／`:e!`：路徑必填。
    Open {
        /// 要開啟的路徑。
        path: &'a str,
        /// `++enc=` 的編碼選擇。
        encoding: EncodingChoice,
        /// `:e!`：不看未存檔變更。
        forced: bool,
    },
    /// `:new`／`:new!`：路徑可省略（未命名空白簿）。
    New {
        /// 新文件的存檔目標；`None` 是未命名。
        path: Option<&'a str>,
        /// `:new!`：不看未存檔變更。
        forced: bool,
    },
    /// `:q`／`:q!`：多餘的參數照舊忽略（ADR-0065 §未涵蓋）。
    Quit {
        /// `:q!`：不看未存檔變更。
        force: bool,
    },
    /// `:bg`：`None` 只報告游標格的填色。
    Background {
        /// 色名／`#RRGGBB`／`none`；由樣式維度解析。
        spec: Option<&'a str>,
    },
    /// `:fg`：`None` 只報告游標格的字色。
    Foreground {
        /// 色名／`#RRGGBB`／`none`；由樣式維度解析。
        spec: Option<&'a str>,
    },
    /// `:align`：`None` 只報告游標格的對齊。
    Align {
        /// `left`／`center`／`right`／`none`；由樣式維度解析。
        spec: Option<&'a str>,
    },
    /// `:freeze`／`:freeze off`。
    Freeze {
        /// `true` 是取消凍結。
        off: bool,
    },
    /// `:merge`。
    Merge,
    /// `:unmerge`。
    Unmerge,
    /// `:fill`。
    FillSeries,
    /// `:help`（與 `?` 共用一覽）。
    Help,
    /// `:set <名稱> on|off`。
    Set {
        /// 哪一個開關。
        setting: Setting,
        /// `on` 是 `true`。
        on: bool,
    },
    /// `:sheetnew <名稱>`：名稱可含空白。
    SheetNew {
        /// 新工作表名。
        name: &'a str,
    },
    /// `:sheetrename <索引> <名稱>`：索引是 1 基。
    SheetRename {
        /// 1 基索引；存在性由 `app` 檢查。
        index: usize,
        /// 新名稱（可含空白）。
        name: &'a str,
    },
    /// `:sheetdelete <索引>`。
    SheetDelete {
        /// 1 基索引；存在性由 `app` 檢查。
        index: usize,
    },
    /// `:sheetmove <起點> <終點>`：終點是移動後位置。
    SheetMove {
        /// 1 基起點。
        from: usize,
        /// 1 基終點。
        to: usize,
    },
    /// `:sheets`。
    Sheets,
    /// `:mark <a-z>`。
    Mark {
        /// 書籤字母。
        letter: char,
    },
    /// `:delmark <a-z>`。
    Delmark {
        /// 書籤字母。
        letter: char,
    },
    /// `:marks`。
    Marks,
    /// `:g=`（使用範圍內每一欄）。
    Autofit,
}

/// `:set` 的三個開關。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Setting {
    /// `:set vim on|off`。
    Vim,
    /// `:set mouse on|off`。
    Mouse,
    /// `:set case on|off`。
    Case,
}

/// 冒號命令的語法錯誤；[`CommandError::message`] 是狀態列今天的句子。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CommandError {
    /// 第一個字不是任何拼法；`line` 是整行（含參數）。
    Unknown {
        /// 使用者輸入的整行（已 `trim`）。
        line: String,
    },
    /// 參數不合語法（句子即該命令的用法列）。
    Usage {
        /// 用法列，含「用法：」前綴。
        usage: &'static str,
    },
    /// 工作表序號不是數字（存在與否由 `app` 判定）。
    NotANumber {
        /// 使用者輸入的 token。
        token: String,
    },
    /// `++enc=` 的名稱不是支援的編碼。
    UnknownEncoding {
        /// 使用者輸入的編碼名稱。
        name: String,
    },
    /// `:e ++enc=…` 的目標不是 CSV。
    EncodingNotCsv,
    /// 顏色不是六位十六進位，也不是色名。
    BadColour,
    /// 色名不在該維度的色表裡。
    UnknownColour {
        /// 使用者輸入的規格。
        spec: String,
    },
    /// 對齊字不是 `left`／`center`／`right`／`none`。
    UnknownAlign {
        /// 使用者輸入的規格。
        spec: String,
    },
}

impl CommandError {
    /// 狀態列句子（與 ADR-0065 之前的字面逐字相同）。
    pub(crate) fn message(&self) -> String {
        match self {
            Self::Unknown { line } => format!("未知命令：{line}"),
            Self::Usage { usage } => (*usage).to_string(),
            Self::NotANumber { token } => format!("工作表編號必須是數字：{token}"),
            Self::UnknownEncoding { name } => format!("不支援的編碼：{name}"),
            Self::EncodingNotCsv => "編碼只適用於 CSV 檔".to_string(),
            Self::BadColour => "顏色要 #RRGGBB".to_string(),
            Self::UnknownColour { spec } => format!("未知顏色：{spec}"),
            Self::UnknownAlign { spec } => format!("未知對齊：{spec}"),
        }
    }
}

/// 解析一行冒號命令（不含開頭的 `:`）。
///
/// `Ok(None)` 是空白行（靜默 no-op）；`Ok(Some(..))` 交給 `app` 執行；
/// `Err(..)` 只有狀態列訊息，沒有副作用。
pub(crate) fn parse(line: &str) -> Result<Option<Request<'_>>, CommandError> {
    let line = line.trim();
    if line.is_empty() {
        return Ok(None);
    }
    let (head, rest) = match line.split_once(char::is_whitespace) {
        Some((head, rest)) => (head, rest.trim()),
        None => (line, ""),
    };
    let Some(command) = ColonCommand::parse(head) else {
        return Err(CommandError::Unknown {
            line: line.to_string(),
        });
    };
    command.request(rest).map(Some)
}

/// `rest` 非空時的參數（路徑、名稱、樣式規格）。
fn non_empty(rest: &str) -> Option<&str> {
    (!rest.is_empty()).then_some(rest)
}

/// `++enc=<名稱>` 選項前綴的共用解析（#138、#166）：沒有 `++` 時回
/// `(None, 整段)`；否則回 `(Some(encoding), 選項後的路徑原文)`。
///
/// 路徑可以含空白（沿用既有行為），所以只有在 `++` 開頭時才把第一個空白前
/// 的 token 當選項。缺名稱、`++` 開頭但不是 `++enc=`、重複的 `++` 選項都用
/// 呼叫端的用法列；未知編碼有獨立的訊息。路徑必填與否、編碼是否適用，
/// 留在各自的命令（`:e`／`:w`）判定。
fn parse_enc_prefix<'a>(
    rest: &'a str,
    usage: &'static str,
) -> Result<(Option<FileEncoding>, &'a str), CommandError> {
    if !rest.starts_with("++") {
        return Ok((None, rest));
    }
    let (option, path) = match rest.split_once(char::is_whitespace) {
        Some((option, path)) => (option, path.trim_start()),
        None => (rest, ""),
    };
    let Some(name) = option.strip_prefix("++enc=") else {
        return Err(CommandError::Usage { usage });
    };
    if name.is_empty() {
        return Err(CommandError::Usage { usage });
    }
    let Some(encoding) = FileEncoding::parse(name) else {
        return Err(CommandError::UnknownEncoding {
            name: name.to_string(),
        });
    };
    if path.starts_with("++") {
        // 重複的 `++enc`（或第二個 `++` 選項）：一次命令只有一個編碼。
        return Err(CommandError::Usage { usage });
    }
    Ok((Some(encoding), path))
}

/// 解析書籤命令的單一字母引數（`:mark`／`:delmark`；#195）。
///
/// 參數必須是恰好一個小寫 `a`–`z`（前後空白寬容）；其餘回 `None`，由呼叫端
/// 報用法。不做 `:mark a Sheet2!C5`（指定位址是獨立功能，ADR-0044 §6）。
fn parse_mark_letter(rest: &str) -> Option<char> {
    let mut chars = rest.trim().chars();
    match (chars.next(), chars.next()) {
        (Some(letter), None) if letter.is_ascii_lowercase() => Some(letter),
        _ => None,
    }
}

/// 一個 1 基工作表序號 token；不是數字是語法錯誤。
fn parse_ordinal(token: &str) -> Result<usize, CommandError> {
    token
        .parse::<usize>()
        .map_err(|_| CommandError::NotANumber {
            token: token.to_string(),
        })
}

/// 取出恰好 `N` 個 1 基工作表索引；數量不符或任一不是數字即報錯。
///
/// 存在性（`1..=sheet_count`）不是語法：`app` 拿到索引後自己檢查並報
/// 「工作表 N 不存在」。
fn ordinals<const N: usize>(rest: &str, usage: &'static str) -> Result<[usize; N], CommandError> {
    let mut tokens = rest.split_whitespace();
    let mut ordinals = [0usize; N];
    for slot in &mut ordinals {
        let Some(token) = tokens.next() else {
            return Err(CommandError::Usage { usage });
        };
        *slot = parse_ordinal(token)?;
    }
    if tokens.next().is_some() {
        return Err(CommandError::Usage { usage });
    }
    Ok(ordinals)
}

/// `:bg` 的七個預設色名與 RGB（#200；語形不變，顏色可調）。
const FILL_COLORS: [(&str, u32); 7] = [
    ("red", 0xFFC7CE),
    ("orange", 0xFCE4D6),
    ("yellow", 0xFFEB9C),
    ("green", 0xC6EFCE),
    ("blue", 0xBDD7EE),
    ("purple", 0xD9D2E9),
    ("gray", 0xD9D9D9),
];

/// `:fg` 的九個預設色名與 RGB（#201、ADR-0049）。與 `:bg` 的粉彩分開：
/// 這一組深到白底讀得清楚；`none` 是清除，不是色名。
const FONT_COLORS: [(&str, u32); 9] = [
    ("red", 0xC00000),
    ("orange", 0xC55A11),
    ("yellow", 0x9C6500),
    ("green", 0x548235),
    ("blue", 0x0070C0),
    ("purple", 0x7030A0),
    ("gray", 0x595959),
    ("black", 0x000000),
    ("white", 0xFFFFFF),
];

/// 解析顏色規格（#200、#201）：色名（大小寫不敏感）、`#RRGGBB`（`#` 可
/// 省、恰六位十六進位）或 `none`。
///
/// 回傳 `Ok(None)` 代表清除。色名表由呼叫端提供（`:bg` 與 `:fg` 各自一組）：
/// `#` 起頭或看起來是十六進位但長度不對時說格式，其餘一律是未知色名。
fn parse_colour_spec(spec: &str, palette: &[(&str, u32)]) -> Result<Option<u32>, CommandError> {
    if spec.eq_ignore_ascii_case("none") {
        return Ok(None);
    }
    if let Some((_, rgb)) = palette
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(spec))
    {
        return Ok(Some(*rgb));
    }
    let hex = spec.strip_prefix('#').unwrap_or(spec);
    let is_hex = !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit());
    if is_hex && hex.len() == 6 {
        let rgb = u32::from_str_radix(hex, 16).expect("the digits were validated");
        return Ok(Some(rgb & 0x00FF_FFFF));
    }
    if spec.starts_with('#') || is_hex {
        return Err(CommandError::BadColour);
    }
    Err(CommandError::UnknownColour {
        spec: spec.to_string(),
    })
}

/// 解析 `:bg` 的顏色規格（#200）：色名、`#RRGGBB` 或 `none`。
pub(crate) fn parse_fill_spec(spec: &str) -> Result<Option<Fill>, CommandError> {
    parse_colour_spec(spec, &FILL_COLORS).map(|rgb| rgb.map(Fill::from_rgb))
}

/// 解析 `:fg` 的顏色規格（#201）：色名、`#RRGGBB` 或 `none`。
pub(crate) fn parse_font_spec(spec: &str) -> Result<Option<FontColour>, CommandError> {
    parse_colour_spec(spec, &FONT_COLORS).map(|rgb| rgb.map(FontColour::from_rgb))
}

/// 解析 `:align` 的規格（ADR-0060）：`left`／`center`／`right`／`none`。
pub(crate) fn parse_align_spec(spec: &str) -> Result<Option<Align>, CommandError> {
    if spec.eq_ignore_ascii_case("none") {
        return Ok(None);
    }
    let align = if spec.eq_ignore_ascii_case("left") {
        Align::Left
    } else if spec.eq_ignore_ascii_case("center") {
        Align::Center
    } else if spec.eq_ignore_ascii_case("right") {
        Align::Right
    } else {
        return Err(CommandError::UnknownAlign {
            spec: spec.to_string(),
        });
    };
    Ok(Some(align))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(line: &str) -> Request<'_> {
        parse(line)
            .unwrap_or_else(|error| panic!("{line:?} must parse: {}", error.message()))
            .unwrap_or_else(|| panic!("{line:?} must not be blank"))
    }

    fn message(line: &str) -> String {
        match parse(line) {
            Err(error) => error.message(),
            other => panic!("{line:?} must be an error, got {other:?}"),
        }
    }

    #[test]
    fn every_spelling_is_a_request() {
        let cases: &[(&str, Request<'_>)] = &[
            (
                "w",
                Request::Write {
                    target: None,
                    encoding: None,
                    quit: false,
                },
            ),
            (
                "w a.csv",
                Request::Write {
                    target: Some("a.csv"),
                    encoding: None,
                    quit: false,
                },
            ),
            (
                "wq b.csv",
                Request::Write {
                    target: Some("b.csv"),
                    encoding: None,
                    quit: true,
                },
            ),
            (
                "e x.csv",
                Request::Open {
                    path: "x.csv",
                    encoding: EncodingChoice::Auto,
                    forced: false,
                },
            ),
            (
                "e! x.csv",
                Request::Open {
                    path: "x.csv",
                    encoding: EncodingChoice::Auto,
                    forced: true,
                },
            ),
            (
                "new",
                Request::New {
                    path: None,
                    forced: false,
                },
            ),
            (
                "new! p.xlsx",
                Request::New {
                    path: Some("p.xlsx"),
                    forced: true,
                },
            ),
            ("q", Request::Quit { force: false }),
            ("q!", Request::Quit { force: true }),
            ("bg", Request::Background { spec: None }),
            ("bg red", Request::Background { spec: Some("red") }),
            ("fg blue", Request::Foreground { spec: Some("blue") }),
            (
                "align right",
                Request::Align {
                    spec: Some("right"),
                },
            ),
            ("freeze", Request::Freeze { off: false }),
            ("freeze off", Request::Freeze { off: true }),
            ("merge", Request::Merge),
            ("unmerge", Request::Unmerge),
            ("fill", Request::FillSeries),
            ("help", Request::Help),
            (
                "set vim on",
                Request::Set {
                    setting: Setting::Vim,
                    on: true,
                },
            ),
            (
                "set mouse off",
                Request::Set {
                    setting: Setting::Mouse,
                    on: false,
                },
            ),
            (
                "set case on",
                Request::Set {
                    setting: Setting::Case,
                    on: true,
                },
            ),
            ("sheetnew Notes", Request::SheetNew { name: "Notes" }),
            (
                "sheetrename 2 Sales",
                Request::SheetRename {
                    index: 2,
                    name: "Sales",
                },
            ),
            ("sheetdelete 1", Request::SheetDelete { index: 1 }),
            ("sheetmove 1 2", Request::SheetMove { from: 1, to: 2 }),
            ("sheets", Request::Sheets),
            ("mark a", Request::Mark { letter: 'a' }),
            ("delmark z", Request::Delmark { letter: 'z' }),
            ("marks", Request::Marks),
            ("g=", Request::Autofit),
        ];
        for (line, expected) in cases {
            assert_eq!(&request(line), expected, "{line:?}");
        }
    }

    #[test]
    fn every_spelling_parses_back_to_itself() {
        // 拼法有兩份表（字串→variant、variant→字串）；這條把兩邊釘在一起，
        // 漏一邊就不只是「一覽少一行」。
        for command in ColonCommand::ALL {
            let head = command.spelling().trim_start_matches(':');
            assert_eq!(ColonCommand::parse(head), Some(*command), "{head:?}");
        }
    }

    #[test]
    fn arguments_are_trimmed_and_split_once() {
        assert_eq!(
            request("  w   a b.csv "),
            Request::Write {
                target: Some("a b.csv"),
                encoding: None,
                quit: false,
            }
        );
        assert_eq!(
            request("\te\tx.csv"),
            Request::Open {
                path: "x.csv",
                encoding: EncodingChoice::Auto,
                forced: false,
            }
        );
        assert_eq!(
            request("sheetnew my sheet"),
            Request::SheetNew { name: "my sheet" }
        );
        assert_eq!(
            request("sheetrename 1 my sheet"),
            Request::SheetRename {
                index: 1,
                name: "my sheet",
            }
        );
        // 沿用既有行為：`++enc=` 只有放在最前面才是選項，其餘整段是路徑。
        assert_eq!(
            request("w x.csv ++enc=big5"),
            Request::Write {
                target: Some("x.csv ++enc=big5"),
                encoding: None,
                quit: false,
            }
        );
    }

    #[test]
    fn blank_lines_are_not_commands() {
        assert_eq!(parse(""), Ok(None));
        assert_eq!(parse("   "), Ok(None));
        assert_eq!(parse("\t\n"), Ok(None));
    }

    #[test]
    fn unknown_verbs_report_the_whole_line() {
        assert_eq!(message("zzz a b"), "未知命令：zzz a b");
        assert_eq!(message("W x"), "未知命令：W x");
        assert_eq!(message("wq!"), "未知命令：wq!");
    }

    #[test]
    fn each_verb_with_arguments_reports_its_usage() {
        let cases: &[(&str, &str)] = &[
            ("e", OPEN_USAGE),
            ("e ++bogus x.csv", OPEN_USAGE),
            ("e ++enc= x.csv", OPEN_USAGE),
            ("e ++enc=big5 ++enc=gbk x.csv", OPEN_USAGE),
            ("w ++bogus", WRITE_USAGE),
            ("freeze on", FREEZE_USAGE),
            ("merge x", MERGE_USAGE),
            ("unmerge x", UNMERGE_USAGE),
            ("fill x", FILL_USAGE),
            ("help x", HELP_USAGE),
            ("set vim", SET_USAGE),
            ("set foo on", SET_USAGE),
            ("sheetnew", SHEETNEW_USAGE),
            ("sheetrename 1", SHEETRENAME_USAGE),
            ("sheetdelete", SHEETDELETE_USAGE),
            ("sheetmove 1", SHEETMOVE_USAGE),
            ("sheets x", SHEETS_USAGE),
            ("mark ab", MARK_USAGE),
            ("delmark A", DELMARK_USAGE),
            ("marks x", MARKS_USAGE),
            ("g= x", AUTOFIT_USAGE),
        ];
        for (line, usage) in cases {
            assert_eq!(&message(line), usage, "{line:?}");
        }
    }

    #[test]
    fn forbidden_arguments_are_usage_errors() {
        for line in [
            "merge x",
            "unmerge x",
            "fill x",
            "help x",
            "sheets x",
            "marks x",
            "g= x",
        ] {
            match parse(line) {
                Err(CommandError::Usage { .. }) => {}
                other => panic!("{line:?} must be a usage error, got {other:?}"),
            }
        }
    }

    #[test]
    fn encoding_prefix_forms() {
        assert_eq!(
            request("e ++enc=big5 x.csv"),
            Request::Open {
                path: "x.csv",
                encoding: EncodingChoice::Explicit(FileEncoding::Big5),
                forced: false,
            }
        );
        assert_eq!(
            request("w ++enc=big5"),
            Request::Write {
                target: None,
                encoding: Some(FileEncoding::Big5),
                quit: false,
            }
        );
        // `:w` 不在語法層檢查 CSV；存檔政策負責（行為不變）。
        assert_eq!(
            request("w ++enc=big5 x.txt"),
            Request::Write {
                target: Some("x.txt"),
                encoding: Some(FileEncoding::Big5),
                quit: false,
            }
        );
        assert_eq!(
            parse("e ++enc=nope x.csv"),
            Err(CommandError::UnknownEncoding {
                name: "nope".to_string(),
            })
        );
        assert_eq!(
            parse("e ++enc=big5 x.txt"),
            Err(CommandError::EncodingNotCsv)
        );
    }

    #[test]
    fn sheet_ordinals_take_exactly_their_tokens() {
        assert_eq!(message("sheetdelete x"), "工作表編號必須是數字：x");
        assert_eq!(
            parse("sheetdelete x"),
            Err(CommandError::NotANumber {
                token: "x".to_string(),
            })
        );
        assert_eq!(
            parse("sheetmove 1 two"),
            Err(CommandError::NotANumber {
                token: "two".to_string(),
            })
        );
        assert_eq!(request("sheetdelete 0"), Request::SheetDelete { index: 0 });
        assert_eq!(message("sheetdelete 1 2"), SHEETDELETE_USAGE);
        assert_eq!(message("sheetmove 1 2 3"), SHEETMOVE_USAGE);
    }

    #[test]
    fn style_specs_accept_none_palette_names_and_hex() {
        assert_eq!(parse_fill_spec("none"), Ok(None));
        assert_eq!(parse_fill_spec("red"), Ok(Some(Fill::from_rgb(0xFFC7CE))));
        assert_eq!(parse_fill_spec("RED"), Ok(Some(Fill::from_rgb(0xFFC7CE))));
        assert_eq!(
            parse_fill_spec("#112233"),
            Ok(Some(Fill::from_rgb(0x112233)))
        );
        assert_eq!(
            parse_fill_spec("112233"),
            Ok(Some(Fill::from_rgb(0x112233)))
        );
        assert_eq!(
            parse_font_spec("black"),
            Ok(Some(FontColour::from_rgb(0x000000)))
        );
        assert_eq!(parse_align_spec("CENTER"), Ok(Some(Align::Center)));
        assert_eq!(parse_align_spec("none"), Ok(None));
    }

    #[test]
    fn value_errors_keep_their_wording() {
        assert_eq!(
            parse_fill_spec("#123").map_err(|error| error.message()),
            Err("顏色要 #RRGGBB".to_string())
        );
        assert_eq!(
            parse_fill_spec("chartreuse").map_err(|error| error.message()),
            Err("未知顏色：chartreuse".to_string())
        );
        assert_eq!(
            parse_align_spec("middle").map_err(|error| error.message()),
            Err("未知對齊：middle".to_string())
        );
        assert_eq!(
            CommandError::UnknownEncoding {
                name: "nope".to_string()
            }
            .message(),
            "不支援的編碼：nope"
        );
        assert_eq!(
            CommandError::EncodingNotCsv.message(),
            "編碼只適用於 CSV 檔"
        );
    }

    #[test]
    fn command_has_no_sibling_dependency() {
        let src = include_str!("command.rs");
        for sibling in ["app", "ui"] {
            for prefix in ["crate::", "super::"] {
                assert!(
                    !src.contains(&format!("{prefix}{sibling}")),
                    "command must not depend on {prefix}{sibling}"
                );
            }
            assert!(
                !src.contains(&format!("mod {sibling}")),
                "command must not declare mod {sibling}"
            );
        }
    }
}
