//! 單一 `AppState` 主迴圈雛形：crossterm 事件 → `vim` 轉命令 → 提交接縫
//! （前快照 → 命令 → 重算 → 後快照）→ 每幀全量重繪視窗。
//!
//! 跨層只許 `app` 調度；`model` 不依賴兄弟；`commit` 只依賴 `model`；
//! `document` 位在 `app` 之下，只依賴 `model`／`commit`／`encoding`，擁有
//! 文件的識別且不做 I/O（`app → document`；不依賴 `load`／`io`／`ui`）；
//! 識別只由 `Install`／`Document::install` 建立、由 `Document::record_write`
//! 認領，沒有其他 setter；`editor` 位在 `ui` 之下（`app → ui → editor`），
//! 不回頭依 `app`／`ui`。

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crossterm::event::{KeyCode, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

use crate::admission::{self, Admitted, Intent, Refusal};
use crate::commit::{self, Commit};
use crate::config::Config;
use crate::document::{Document, Install, SourceDisclosure};
use crate::editor::{AnchorSide, ApplyOutcome, ConfirmMove, Editor, compose};
use crate::encoding::{
    EncodingChoice, EncodingOrigin, EncodingOutcome, FileEncoding, WriteConvention,
};
use crate::fill::{self, FillRefusal};
use crate::formula;
use crate::marks::{MarkTarget, Marks};
#[cfg(test)]
use crate::model::Selection;
use crate::model::{
    Address, Cell as ModelCell, CellError, Clipboard, DEFAULT_COL_WIDTH, Fill, FontColour, Formula,
    FrozenPanes, MAX_COLS, MAX_ROWS, MIN_COL_WIDTH, MergeApplied, MergeRect, Value, Workbook,
    Worksheet, col_name,
};
use crate::prefix::{CountUse, NumericPrefix, PendingKey};
use crate::save::{Loss, Prepared, SaveDisclosure, SavePlan, SaveRefusal, SaveRequest, Saved};
use crate::selection::SelectionFootprint;
use crate::structural::{self, Axis, StructuralChange, StructuralKind, StructuralShift};
use crate::vim::{
    CmdlineAction, ColonCommand, Mode, NormalAction, SecondKeyAction, translate_commandline,
    translate_insert, translate_normal, translate_second_key,
};

/// Undo 深度（沿 spec：100 步環形丟棄）。
pub const UNDO_DEPTH: usize = 100;

/// 滾輪一次的垂直步長（顯示行；ADR-0022）。
const WHEEL_STEP_LINES: usize = 3;

/// 覆蓋層滾輪步長（內容行；#107）：垂直滾輪一次捲 3 行，沿用各覆蓋
/// [`AppState::scroll_help`]／[`AppState::scroll_cheat_sheet`] 的上下限夾取。
const OVERLAY_WHEEL_STEP: isize = 3;

/// Esc 清除命中高亮的狀態訊息（#202；查詢保留，走訪仍可用）。
const HIT_DISMISSED: &str = "已清除命中高亮（查詢保留，n/N 可走訪）";

/// 來源的存檔揭露（重建版；#165、#169、#174、#200、#201）：xlsx 家族讀得到
/// 合併與樣式，重建保留它們；第一次 `:w`／`:wq` 只顯示這句，不寫檔、不離開，
/// 第二次才執行。文案要放進 100 欄狀態列（ADR-0036）。
pub(crate) const SAVE_KEEP_MERGES_AND_STYLES: &str =
    "存檔保留值、公式、合併、填色與字色；其他樣式不保留。再 :w 確認";

/// 來源的存檔揭露（重建版）的第二句（#190、#201）：reader 讀得到合併與樣式，
/// 但這次有表合併讀取失敗；部分來源合併不保留，其餘損失照列。張數留在開檔
/// 狀態列，文案要放進 100 欄狀態列（ADR-0036）。
pub(crate) const SAVE_PARTIAL_MERGES: &str =
    "存檔保留值、填色與字色，部分合併不保留；其他樣式不保留。再 :w 確認";

/// 來源的存檔揭露（重建版）的第三句（#200、#201）：xls 讀得到合併但沒有樣式
/// API；來源填色與字色不保留，其餘重建損失照列。
pub(crate) const SAVE_KEEP_MERGES_NO_STYLES: &str =
    "存檔保留值、公式與合併；不保留來源填色、字色與其他樣式。再 :w 確認";

/// 來源的存檔揭露（重建版）的第四句（#169、#200、#201）：來源（xlsb／ods）
/// 的合併與樣式都不會被保留，其餘重建損失照列。
pub(crate) const SAVE_DROP_MERGES_AND_STYLES: &str =
    "存檔不保留來源的合併、填色與字色；其他樣式也不保留。再 :w 確認";

/// 來源的存檔揭露（重建版）的文案（#169、#174、#190、#200、#201）：事實留在
/// [`SourceDisclosure`]，句子留在畫面層。
fn source_disclosure_message(disclosure: SourceDisclosure) -> &'static str {
    match disclosure {
        SourceDisclosure::KeepMergesAndStyles => SAVE_KEEP_MERGES_AND_STYLES,
        SourceDisclosure::PartialSourceMerges => SAVE_PARTIAL_MERGES,
        SourceDisclosure::KeepMergesDropStyles => SAVE_KEEP_MERGES_NO_STYLES,
        SourceDisclosure::DropSourceMergesAndStyles => SAVE_DROP_MERGES_AND_STYLES,
    }
}

/// 這次從檔案載入的文件，第一次 `:w` 要不要揭露來源的重建損失、揭露哪一
/// 版（#165、#169、#190、#200）。
///
/// CSV 沒有樣式可丟，不提示；其餘格式（含未知副檔名照 OOXML 嘗試）一律
/// 提示，因為重建會丟掉讀取器沒帶進來的東西。版本由來源能力
/// （[`MergeSupport`]、[`crate::load::StyleSupport`]）與這次載入的合併讀取
/// 失敗決定，不從副檔名或存檔目標推導。
fn source_disclosure_for(path: &Path, loaded: &crate::load::Loaded) -> Option<SourceDisclosure> {
    use crate::load::{MergeSupport, StyleSupport};
    if crate::format::Format::is_csv(path) {
        return None;
    }
    Some(match (loaded.merge_support, loaded.style_support) {
        (MergeSupport::Reads, StyleSupport::Reads) if loaded.merge_read_failures() == 0 => {
            SourceDisclosure::KeepMergesAndStyles
        }
        (MergeSupport::Reads, StyleSupport::Reads) => SourceDisclosure::PartialSourceMerges,
        (MergeSupport::Reads, StyleSupport::Unavailable) => SourceDisclosure::KeepMergesDropStyles,
        // 兩者都讀不到（xlsb／ods）。今天的組合裡沒有「有填色、無合併」的
        // 來源；若出現，誠實揭露兩者都不保留是安全的預設。
        (MergeSupport::Unavailable, _) => SourceDisclosure::DropSourceMergesAndStyles,
    })
}

/// 當機復原的來源存檔揭露（重建版；#154、#169、#190）：取回的內容存回主檔
/// 同樣會重建。復原讀的是本程式 writer 寫出的 xlsx autosave，`<mergeCell>`
/// ref 合法，合併一定進得了取回的活頁簿；所以固定用「保留合併」版，即使主檔
/// 格式原本不讀合併。autosave 的合併區塊若被外部破壞，載入仍會成功（值在、
/// 合併丟）而固定版會過度承諾——那是 ADR-0041 §4 的非範圍（復原不推導揭露）。
/// CSV 沒有樣式可丟，不提示。
fn recovery_source_disclosure(path: &Path) -> Option<SourceDisclosure> {
    (!crate::format::Format::is_csv(path)).then_some(SourceDisclosure::KeepMergesAndStyles)
}

/// CSV 的內容存檔揭露文案（#166、#192、#200、#201）：事實由 [`Loss`] 帶進
/// 來，句子留在畫面層。
///
/// 只有作用中工作表會寫出；公式會變成值，其他工作表不會存，合併、填色與字色
/// 不承載。以組合式產生：先選開頭（公式／多表有無），再把失去的項目依序組成
/// 清單（其餘 N 張、公式、合併、填色、字色），套上「。再 :w 確認」。
///
/// 樣式子句是 `填色與字色`（兩者都有）／`填色`／`字色`；只有單一維度時既有
/// 16 句的形狀不變。兩者都有時，三個最擠的形狀要壓（D 拿掉「的值」、G 改成
/// 同一個清單、H 拿掉「公式」），全部句子 ≤70 欄（ADR-0049 §7）。
fn csv_loss_message(loss: Loss) -> Option<String> {
    let Loss {
        formulas,
        other_sheets,
        merged,
        fills,
        font_colours,
    } = loss;
    let style_words: &[&str] = match (fills > 0, font_colours > 0) {
        (false, false) => return csv_loss_without_styles(formulas, other_sheets, merged),
        (true, false) => &["填色"],
        (false, true) => &["字色"],
        (true, true) => &["填色", "字色"],
    };
    let style = join_items(style_words);
    let has_formulas = formulas > 0;
    let has_other_sheets = other_sheets > 0;
    let both = fills > 0 && font_colours > 0;
    let sentence = if !has_other_sheets {
        // 沒有多表：開頭只分「有公式」與否；失去的項目是合併（可選）＋樣式。
        let items = if merged {
            with_merge_of(style_words)
        } else {
            style_words.to_vec()
        };
        if has_formulas {
            format!(
                "CSV 只寫值，公式會變成值；不保留{}。再 :w 確認",
                join_items(&items)
            )
        } else {
            format!("CSV 不保留{}。再 :w 確認", join_items(&items))
        }
    } else if !both {
        // 單一維度：既有 16 句的形狀不變（公式在「其餘 N 張」後面用「與」）。
        match (has_formulas, merged) {
            (false, false) => format!(
                "CSV 只寫作用中工作表，其餘 {other_sheets} 張不存；不保留{style}。再 :w 確認"
            ),
            (true, false) => format!(
                "CSV 只寫作用中工作表的值，其餘 {} 張、公式與{style}不存。再 :w 確認",
                other_sheets
            ),
            (false, true) => format!(
                "CSV 只寫作用中工作表，其餘 {} 張不存；不保留{}。再 :w 確認",
                other_sheets,
                join_items(&with_merge_of(style_words))
            ),
            (true, true) => format!(
                "CSV 只寫作用中工作表的值；其餘 {} 張、公式、{}不存。再 :w 確認",
                other_sheets,
                join_items(&with_merge_of(style_words))
            ),
        }
    } else {
        // 兩者都有：最擠的三個形狀壓縮（D／G／H，ADR-0049 §7）。
        match (has_formulas, merged) {
            (false, false) => format!(
                "CSV 只寫作用中工作表，其餘 {} 張不存；不保留{style}。再 :w 確認",
                other_sheets
            ),
            (true, false) => format!(
                "CSV 只寫作用中工作表；其餘 {} 張、公式、{style}不存。再 :w 確認",
                other_sheets
            ),
            (false, true) => format!(
                "CSV 只寫作用中工作表；其餘 {} 張、合併、{style}不存。再 :w 確認",
                other_sheets
            ),
            (true, true) => format!(
                "CSV 只寫作用中工作表的值；其餘 {} 張、合併、{style}不存。再 :w 確認",
                other_sheets
            ),
        }
    };
    Some(sentence)
}

/// 沒有填色也沒有字色時的八句（#166、#192；逐字不變）。
fn csv_loss_without_styles(formulas: usize, other_sheets: usize, merged: bool) -> Option<String> {
    match (formulas > 0, other_sheets > 0, merged) {
        (false, false, false) => None,
        (true, false, false) => Some("CSV 只寫值，公式會變成值。再 :w 確認".to_string()),
        (false, true, false) => Some(format!(
            "CSV 只寫作用中工作表，其餘 {other_sheets} 張不存。再 :w 確認"
        )),
        (true, true, false) => Some(format!(
            "CSV 只寫作用中工作表，其餘 {other_sheets} 張不存；只寫值，公式會變成值。再 :w 確認"
        )),
        (false, false, true) => Some("CSV 不保留合併。再 :w 確認".to_string()),
        (true, false, true) => Some("CSV 只寫值，公式會變成值；不保留合併。再 :w 確認".to_string()),
        (false, true, true) => Some(format!(
            "CSV 只寫作用中工作表，其餘 {other_sheets} 張不存；不保留合併。再 :w 確認"
        )),
        (true, true, true) => Some(format!(
            "CSV 只寫作用中工作表的值；其餘 {other_sheets} 張、公式與合併不存。再 :w 確認"
        )),
    }
}

/// 合併（若有）加上樣式字詞的失去項目清單，順序固定為合併、填色、字色。
fn with_merge_of<'a>(style_words: &[&'a str]) -> Vec<&'a str> {
    std::iter::once("合併")
        .chain(style_words.iter().copied())
        .collect()
}

/// 把項目依序接成中文清單：兩項用「與」，三項以上用「、」再接「與」。
fn join_items(items: &[&str]) -> String {
    match items {
        [] => String::new(),
        [only] => (*only).to_string(),
        [first, rest @ ..] => {
            let mut out = (*first).to_string();
            for item in &rest[..rest.len() - 1] {
                out.push('、');
                out.push_str(item);
            }
            out.push('與');
            out.push_str(rest.last().expect("rest is not empty"));
            out
        }
    }
}

/// 這次揭露要顯示的一句（#192）：來源（xlsx）的三句或 CSV 的八句。
fn save_disclosure_message(disclosure: SaveDisclosure) -> Option<String> {
    match disclosure {
        SaveDisclosure::Source(source) => Some(source_disclosure_message(source).to_string()),
        SaveDisclosure::Content(loss) => csv_loss_message(loss),
    }
}

/// `:w` 的用法列（#166）：`++enc=` 只作用於 CSV 寫出，路徑可省略。
const WRITE_USAGE: &str = "用法：:w [++enc=<編碼>] [路徑]";

/// 沒有存檔目標時 `:w` 的共用訊息（[`save_refusal_message`] 與命令列）。
const NO_SAVE_TARGET: &str = "未指定檔名，用 :w <路徑> 存檔";

/// 存檔拒絕的句子（#192）：三句逐字沿用既有文案，畫面層組句。
fn save_refusal_message(refusal: SaveRefusal) -> String {
    match refusal {
        SaveRefusal::NoTarget => NO_SAVE_TARGET.to_string(),
        SaveRefusal::NotSaveTarget(path) => {
            format!("{}：{}", crate::format::SAVE_TARGET_REASON, path.display())
        }
        SaveRefusal::EncodingNotApplicableCsv => "編碼只適用於 CSV 檔".to_string(),
    }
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
    usage: &str,
) -> Result<(Option<FileEncoding>, &'a str), String> {
    if !rest.starts_with("++") {
        return Ok((None, rest));
    }
    let (option, path) = match rest.split_once(char::is_whitespace) {
        Some((option, path)) => (option, path.trim_start()),
        None => (rest, ""),
    };
    let Some(name) = option.strip_prefix("++enc=") else {
        return Err(usage.to_string());
    };
    if name.is_empty() {
        return Err(usage.to_string());
    }
    let Some(encoding) = FileEncoding::parse(name) else {
        return Err(format!("不支援的編碼：{name}"));
    };
    if path.starts_with("++") {
        // 重複的 `++enc`（或第二個 `++` 選項）：一次命令只有一個編碼。
        return Err(usage.to_string());
    }
    Ok((Some(encoding), path))
}

/// 解析 `:w`／`:wq` 的引數：`[++enc=<名稱>] [路徑]`（#166）；路徑可省略。
///
/// 編碼是否適用於目標（只限 CSV）由 [`SavePlan::prepare`] 判定。
fn parse_write_args(rest: &str) -> Result<(Option<FileEncoding>, Option<&str>), String> {
    let (encoding, path) = parse_enc_prefix(rest, WRITE_USAGE)?;
    Ok((encoding, (!path.is_empty()).then_some(path)))
}

/// `exec_save` 的結果（#192）：`:wq` 只在 `Wrote` 離開。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SaveEdge {
    /// 寫出成功（`record_write` 已發生）。
    Wrote,
    /// 只顯示揭露，這次不寫。
    Warned,
    /// 被拒或寫入失敗：兩者都沒有寫出。
    Refused,
}

/// 暫存檔清除失敗的 log 行（#153）：`clear_autosave_at` 與存檔結算共用。
fn log_autosave_clear_failure(path: &Path, reason: &str) {
    append_log_line(&format!(
        "WARN 暫存檔清除失敗：{}：{reason}",
        crate::io::autosave_path_for(path).display()
    ));
}

/// 快照：command pattern 前後快照（活頁簿 + 作用中工作表 + 游標）。
///
/// 模式、選取 anchor、內部剪貼簿、自動換行與視窗不在快照裡（ADR-0013）。
/// 未存檔變更也不是快照欄位：它由檔案內容與上次存檔比對得出。
#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    /// 活頁簿全量（稀疏，100 步內可接受）。
    pub workbook: Workbook,
    /// 作用中工作表。
    pub sheet: usize,
    /// 游標列。
    pub cursor_row: usize,
    /// 游標欄。
    pub cursor_col: usize,
}

/// Undo 條目：command pattern 前後快照 + 標籤（#19）。
#[derive(Debug, Clone)]
pub struct UndoEntry {
    /// 操作標籤（狀態列可見，如 `編輯 A1`）。
    pub label: String,
    /// 操作前快照。
    pub before: Snapshot,
    /// 操作後快照。
    pub after: Snapshot,
}

/// 日誌檔路徑：`~/.local/share/excel-rs/excel-rs.log`
///（`XDG_DATA_HOME` 有設則用之）。
pub fn log_path() -> PathBuf {
    if let Ok(xdg) = std::env::var("XDG_DATA_HOME")
        && !xdg.trim().is_empty()
    {
        return PathBuf::from(xdg).join("excel-rs").join("excel-rs.log");
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
    PathBuf::from(home)
        .join(".local")
        .join("share")
        .join("excel-rs")
        .join("excel-rs.log")
}

/// 附加一行日誌（最佳努力，永不 panic；供錯誤可見性）。
pub fn append_log_line(line: &str) {
    let path = log_path();
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        use std::io::Write as _;
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let _ = writeln!(f, "[{ts}] {line}");
    }
}

/// 垂直滾輪的覆蓋層捲動增量（一次 ±[`OVERLAY_WHEEL_STEP`] 行）；
/// 橫向滾輪與其他事件回 `None`。
fn vertical_wheel_delta(kind: MouseEventKind) -> Option<isize> {
    match kind {
        MouseEventKind::ScrollDown => Some(OVERLAY_WHEEL_STEP),
        MouseEventKind::ScrollUp => Some(-OVERLAY_WHEEL_STEP),
        _ => None,
    }
}

/// 任一方向滾輪事件（含終端機原生水平回報；Insert 中全部無效）。
fn is_wheel(kind: MouseEventKind) -> bool {
    matches!(
        kind,
        MouseEventKind::ScrollUp
            | MouseEventKind::ScrollDown
            | MouseEventKind::ScrollLeft
            | MouseEventKind::ScrollRight
    )
}

/// 貼上時可插入輸入緩衝的一般字元：所有控制字元（C0、C1、DEL）除外（#40、#38）；
/// Insert 的 `\t`／`\n` 在正規化時已先保留為分段鍵義。
fn is_paste_char(ch: char) -> bool {
    !ch.is_control()
}

/// 貼上文字的換行正規化與控制字元過濾（#41）：`\r\n` 與孤立 `\r` 一律視為
/// 一次換行；`\t`／`\n` 保留為分段鍵義，其餘控制字元（C0、C1、DEL）丟棄。
fn normalize_paste(text: &str) -> String {
    crate::text::normalize_line_endings(text)
        .chars()
        .filter(|ch| matches!(ch, '\t' | '\n') || is_paste_char(*ch))
        .collect()
}

/// 覆蓋捲動偏移一步（`delta` 正下負上）：正值夾取到 `max`，負值飽和到 0。
///
/// 兩個全螢幕覆蓋（按鍵綁定一覽與公式速查）共用同一套加減與夾取，
/// 但各自擁有可見旗標、偏移與鍵位契約（ADR-0016）。
fn stepped_offset(offset: usize, delta: isize, max: usize) -> usize {
    if delta >= 0 {
        offset.saturating_add(delta as usize).min(max)
    } else {
        offset.saturating_sub(delta.unsigned_abs())
    }
}

/// 覆蓋半頁步長（可見行數的一半，至少 1；兩個覆蓋共用）。
fn half_page_step(visible: usize) -> isize {
    (visible.max(1) / 2).max(1) as isize
}

/// 開啟成功訊息（#124、#138）：`已開啟 <路徑>` 加一組提示。
///
/// 提示依序為檔案編碼（只在不是 UTF-8 時；明確指定 `big5` 或自動偵測
/// `自動偵測 big5`）、CSV 截斷、未載入公式數、唯讀存檔提示，全部收在同一
/// 組括號並以 `；` 分隔；沒有提示時（xlsx、UTF-8 CSV）與舊訊息相同。上限
/// 文字取自模型常數，避免狀態列與實際載入上限漂移。
fn opened_status(
    path: &Path,
    summary: &crate::load::LoadSummary,
    encoding: Option<EncodingOutcome>,
) -> String {
    let mut notices: Vec<String> = Vec::new();
    if let Some(outcome) = encoding
        && outcome.encoding != FileEncoding::Utf8
    {
        let label = outcome.encoding.label();
        notices.push(match outcome.origin {
            EncodingOrigin::Detected => format!("自動偵測 {label}"),
            EncodingOrigin::Explicit => label.to_string(),
        });
    }
    let truncation = summary.truncation;
    match (truncation.rows, truncation.cols) {
        (true, true) => notices.push(format!("僅載入前 {MAX_ROWS} 列、{MAX_COLS} 欄")),
        (true, false) => notices.push(format!("僅載入前 {MAX_ROWS} 列")),
        (false, true) => notices.push(format!("僅載入前 {MAX_COLS} 欄")),
        (false, false) => {}
    }
    if summary.dropped_formulas > 0 {
        notices.push(format!("部分公式未載入 {} 格", summary.dropped_formulas));
    }
    if crate::format::Format::is_read_only(path) {
        notices.push(crate::format::READ_ONLY_SAVE_HINT.to_string());
    }
    // #174：合併降級只在真的發生時追加；沒有合併問題時既有提示與順序逐字
    // 不變。讀取失敗依表、其餘依區域筆數，覆蓋值以格數計。
    let merges = summary.merges;
    if merges.read_failures > 0 {
        notices.push(format!("合併讀取失敗 {} 張表", merges.read_failures));
    }
    let applies = merges.applies;
    if applies.invalid > 0 {
        notices.push(format!("無效合併 {} 筆", applies.invalid));
    }
    if applies.overlap > 0 {
        notices.push(format!("重疊合併 {} 筆", applies.overlap));
    }
    if applies.oversized > 0 {
        notices.push(format!("合併面積超過上限 {} 筆", applies.oversized));
    }
    if applies.over_total > 0 {
        notices.push(format!(
            "合併總面積超過上限，略過 {} 筆",
            applies.over_total
        ));
    }
    if applies.covered_values > 0 {
        notices.push(format!("合併覆蓋格值丟棄 {} 格", applies.covered_values));
    }
    // #200／#201：樣式（填色與字色）降級只在真的發生時追加；沒有樣式問題
    // 時既有提示與順序逐字不變。
    let styles = summary.styles;
    if styles.read_failures > 0 {
        notices.push(format!("樣式讀取失敗 {} 張表", styles.read_failures));
    }
    if styles.scan_skipped > 0 {
        notices.push(format!("樣式範圍過大，略過 {} 張表", styles.scan_skipped));
    }
    if notices.is_empty() {
        format!("已開啟 {}", path.display())
    } else {
        format!("已開啟 {}（{}）", path.display(), notices.join("；"))
    }
}

/// 取回後的狀態列（#154）：內容來自暫存檔、尚未存回主檔；唯讀來源附存檔指引。
fn recovered_status(path: &Path) -> String {
    if crate::format::Format::is_read_only(path) {
        format!(
            "已取回（未存檔） {}（來源唯讀，用 :w <新路徑>.xlsx 存檔）",
            path.display()
        )
    } else {
        format!("已取回（未存檔） {}", path.display())
    }
}

/// 狀態列的拒絕措辭（#135）：沿用 #91／#92 的句子，路徑位置各自不同。
///
/// 准入理由不重複被准入的路徑（`MissingParent` 只帶它指名的父目錄）；哪一句
/// 要放路徑、路徑放在前面或中間，是狀態列這個邊緣的決定（啟動訊息自己有
/// 一份 `excel-rs: 開啟失敗：…`）。
fn refusal_status(path: &Path, refusal: &Refusal) -> String {
    match refusal {
        Refusal::InvalidName => format!("無效的檔名：{}", path.display()),
        Refusal::MissingFile => format!("檔案不存在：{}", path.display()),
        Refusal::Directory => format!("開啟失敗：{}：是目錄", path.display()),
        Refusal::NotAFile => format!("開啟失敗：{}：不是檔案", path.display()),
        Refusal::NotSaveTarget => {
            format!("{}：{}", crate::format::SAVE_TARGET_REASON, path.display())
        }
        Refusal::AlreadyExists => format!("檔案已存在：{}（用 :e 開啟）", path.display()),
        // 理由本身就帶父目錄；沿用准入的 Display，避免同一句寫兩次。
        Refusal::MissingParent(_) => refusal.to_string(),
    }
}

/// `:e` 的用法列（#138）：`++enc=` 只能放在路徑前面。
const OPEN_USAGE: &str = "用法：:e [++enc=<編碼>] <路徑>";

/// 解析 `:e` 的引數：`[++enc=<名稱>] <路徑>`（#138）；路徑必填。
///
/// `++` 選項的語法由 [`parse_enc_prefix`] 共用；缺路徑是用法錯誤，非 CSV
/// 路徑不默默忽略編碼（存在與否都先看副檔名）。
fn parse_open_args(rest: &str) -> Result<(EncodingChoice, &str), String> {
    let (encoding, path) = parse_enc_prefix(rest, OPEN_USAGE)?;
    if path.is_empty() {
        return Err(OPEN_USAGE.to_string());
    }
    // 只有明確指定編碼時才檢查副檔名；非 CSV 不默默忽略選項。
    if encoding.is_some() && !crate::format::Format::is_csv(Path::new(path)) {
        return Err("編碼只適用於 CSV 檔".to_string());
    }
    Ok((
        encoding.map_or(EncodingChoice::Auto, EncodingChoice::Explicit),
        path,
    ))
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

/// 書籤目標的顯示字樣 `{工作表}!{A1}`（文案屬 `app`；#195）。
fn mark_label(target: &MarkTarget) -> String {
    format!(
        "{}!{}",
        target.sheet_name,
        Address::new(0, target.row, target.col).to_a1()
    )
}

/// 列／欄插入的相對側（`ri`/`ro`、`ci`/`co`；ADR-0017）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    /// 游標前／上（`ri`/`ci`）。
    Before,
    /// 游標後／下（`ro`/`co`）。
    After,
}

/// 編輯重播的上下文（`.` 以整格文字重播；ADR-0017）。
#[derive(Debug, Clone, PartialEq, Eq)]
struct EditRepeat {
    /// 上次落格的最終編輯緩衝。
    text: String,
    /// 上次確認鍵的列移動。
    drow: isize,
    /// 上次確認鍵的欄移動。
    dcol: isize,
    /// 來源列（公式位移用）。
    row: usize,
    /// 來源欄（公式位移用）。
    col: usize,
}

/// 可重播的變更（`.`；ADR-0017）。
///
/// 只記命令與重播所需的上下文，不記座標效果：重播一律在當前游標位置
/// 重新求值（位置語意）。記錄點在命令本身（剪下、編輯落格）或按鍵層
/// （列／欄插入側、`g=` 欄數）；只有真的推入復原紀錄的變更才更新暫存器
/// （無效命令與 no-op 不覆寫）。
#[derive(Debug, Clone, PartialEq, Eq)]
enum Repeat {
    /// 剪下；`rows`/`cols` 為上次選取尺寸，重播以當前格為左上（越界夾取）。
    Cut { rows: usize, cols: usize },
    /// 貼上；`region_rows`/`region_cols` 為上次的貼上區域尺寸（Normal 記
    /// 剪貼簿尺寸、Visual 記選取尺寸），重播時重新解讀成當前格起算的目標
    /// 區域，並以當前剪貼簿與同一條逐軸規則重新求值。
    Paste {
        region_rows: usize,
        region_cols: usize,
    },
    /// 合併；`rows`/`cols` 為上次選取尺寸，重播以當前格為左上（越界夾取）。
    Merge { rows: usize, cols: usize },
    /// 取消合併；重播以當前格為左上的同一尺寸（Normal 單格即 1x1）。
    Unmerge { rows: usize, cols: usize },
    /// 加寬游標欄。
    WidenCol,
    /// 收窄游標欄。
    NarrowCol,
    /// 加高游標列。
    TallerRow,
    /// 降低游標列。
    ShorterRow,
    /// 自動適寬；`cols` 為上次記錄的目標欄數（合併擴張前；Normal 為 1、
    /// Visual 為選取寬）。
    Autofit { cols: usize },
    /// 在游標列前／後插入一列。
    InsertRow { side: Side },
    /// 刪除游標列。
    DeleteRow,
    /// 在游標欄前／後插入一欄。
    InsertCol { side: Side },
    /// 刪除游標欄。
    DeleteCol,
    /// 編輯落格：記最終文字、確認鍵移動與來源位址（公式位移用）。
    Edit(EditRepeat),
    /// 填色：記原始色彩規格（色名／hex／`none`），重播時重新解析並套到
    /// 目前的選取（ADR-0017「重播命令，不重播效果」；#200）。
    Fill { spec: String },
    /// 字色：記原始色彩規格，重播時重新解析並套到目前的選取（#201）。
    Font { spec: String },
    /// 範圍編輯：矩形尺寸、插入段與插入側（`Before`＝`i`、`After`＝`a`）。
    ///
    /// 重播以當前格為左上、尺寸夾到表內，並以同一條逐格規則重新求值
    /// （ADR-0017「重播命令，不重播效果」）。
    RangeEdit {
        /// 上次範圍的列數。
        rows: usize,
        /// 上次範圍的欄數。
        cols: usize,
        /// 上次的插入段（整區共用）。
        text: String,
        /// 插入段落在每格錨定內容的哪一側。
        side: Side,
    },
}

/// `:bg`／`:fg` 共用的樣式維度（#200、#201）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StyleKind {
    /// 填色（背景）。
    Fill,
    /// 字色（文字本身）。
    Font,
}

impl StyleKind {
    /// 狀態列與 commit 標籤用的名詞。
    fn noun(self) -> &'static str {
        match self {
            Self::Fill => "填色",
            Self::Font => "字色",
        }
    }

    /// 解析這個維度的顏色規格；`None` 代表清除。
    fn parse(self, spec: &str) -> Result<Option<u32>, String> {
        match self {
            Self::Fill => AppState::parse_fill_spec(spec).map(|fill| fill.map(Fill::rgb)),
            Self::Font => AppState::parse_font_spec(spec).map(|colour| colour.map(FontColour::rgb)),
        }
    }

    /// 這個格有沒有這個維度的明設值。
    fn has(self, cell: &ModelCell) -> bool {
        match self {
            Self::Fill => cell.fill.is_some(),
            Self::Font => cell.font_colour.is_some(),
        }
    }

    /// 把解析後的值寫進格；`None` 清除這個維度。
    fn apply(self, cell: &mut ModelCell, rgb: Option<u32>) {
        match self {
            Self::Fill => cell.fill = rgb.map(Fill::from_rgb),
            Self::Font => cell.font_colour = rgb.map(FontColour::from_rgb),
        }
    }

    /// 設定成功的狀態列文字。
    fn set_status(self, a1: &str) -> String {
        match self {
            Self::Fill => format!("已填色 {a1}"),
            Self::Font => format!("已設字色 {a1}"),
        }
    }

    /// 清除成功的狀態列文字。
    fn cleared_status(self, a1: &str) -> String {
        format!("已清除{} {a1}", self.noun())
    }

    /// 裸命令的報告：明設值（`#RRGGBB`）或未設定時的說法。
    fn describe(self, cell: &ModelCell) -> String {
        match self {
            Self::Fill => match cell.fill {
                Some(fill) => fill.to_string(),
                None => "無填色".to_string(),
            },
            Self::Font => match cell.font_colour {
                Some(colour) => colour.to_string(),
                None => "自動".to_string(),
            },
        }
    }

    /// 成功命令要記下的重播（no-op 也記）。
    fn repeat(self, spec: &str) -> Repeat {
        match self {
            Self::Fill => Repeat::Fill {
                spec: spec.to_string(),
            },
            Self::Font => Repeat::Font {
                spec: spec.to_string(),
            },
        }
    }
}

/// 一次貼上的目標區域（#101、ADR-0021）：左上、區域尺寸與逐軸塊數。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PasteRegion {
    /// 區域左上列（Visual 為選取左上、Normal 為格游標）。
    top: usize,
    /// 區域左上欄。
    left: usize,
    /// 區域列數（Visual 為選取列數、Normal 為剪貼簿列數）；重播記這組。
    rows: usize,
    /// 區域欄數。
    cols: usize,
    /// 沿列軸重複的塊數（每塊即剪貼簿尺寸）。
    blocks_down: usize,
    /// 沿欄軸重複的塊數。
    blocks_across: usize,
}

/// 範圍編輯矩形（#109、ADR-0023）：正規化選取邊界，方向屬編輯器。
///
/// 只在 `mode == Insert` 期間為 `Some`；不進 undo 快照（與模式、選取 anchor
/// 同組的既有規則）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RangeBlock {
    /// 矩形最上列。
    top: usize,
    /// 矩形最左欄。
    left: usize,
    /// 矩形最下列。
    bottom: usize,
    /// 矩形最右欄。
    right: usize,
}

impl RangeBlock {
    /// 矩形列數。
    fn rows(&self) -> usize {
        self.bottom - self.top + 1
    }

    /// 矩形欄數。
    fn cols(&self) -> usize {
        self.right - self.left + 1
    }
}

/// 合併成功的狀態文字（#170）：只有真的清除內容才附加格數。
fn merge_status(applied: MergeApplied) -> String {
    if applied.cleared == 0 {
        format!("合併 {}", applied.rect.to_a1())
    } else {
        format!(
            "合併 {}；清除 {} 格內容",
            applied.rect.to_a1(),
            applied.cleared
        )
    }
}

/// 凍結成功的狀態文字（#198）：只列非零的軸，`FrozenPanes::NONE` 不會走到。
fn frozen_status(frozen: FrozenPanes) -> String {
    match (frozen.rows(), frozen.cols()) {
        (0, cols) => format!("凍結 {cols} 欄"),
        (rows, 0) => format!("凍結 {rows} 列"),
        (rows, cols) => format!("凍結 {rows} 列、{cols} 欄"),
    }
}

/// 取消合併的狀態文字（#170）：多個區域以 `、` 串接。
fn unmerge_status(removed: &[MergeRect]) -> String {
    let ranges: Vec<String> = removed.iter().map(|merge| merge.to_a1()).collect();
    format!("取消合併 {}", ranges.join("、"))
}

/// 填滿的拒絕文案（#194、ADR-0043 §8）：規劃回型別化拒絕，句子留在 `app`。
fn fill_refusal_message(refusal: FillRefusal) -> &'static str {
    match refusal {
        FillRefusal::NotSingleAxis => "選取要一欄或一列",
        FillRefusal::NoTarget => "沒有可填的格",
        FillRefusal::NoSeed => "選取開頭沒有種子",
        FillRefusal::MixedSeeds => "種子型別不同，無法推數列",
        FillRefusal::UnsupportedSeed => "只支援數字、日期與公式；要複製請用 y／p",
        FillRefusal::MergedRange => "填滿範圍含合併區域；先取消合併",
        FillRefusal::DateOutOfRange => "填滿超出日期範圍",
        FillRefusal::NumberOutOfRange => "填滿超出數值範圍",
    }
}

/// 單軸塊數：區域 >= 剪貼簿時須整除，較小時只貼一塊、擴張到剪貼簿尺寸。
///
/// 零長剪貼簿不可貼（呼叫端已擋掉空剪貼簿），回 `None` 避免除以零。
fn axis_blocks(region: usize, clip: usize) -> Option<usize> {
    if clip == 0 {
        return None;
    }
    if region >= clip {
        region.is_multiple_of(clip).then_some(region / clip)
    } else {
        Some(1)
    }
}

/// 剪貼簿狀態列尾註（#172）：剪貼簿只搬值，合併結構不跟著走。
fn merge_clip_note(intersects_merge: bool) -> &'static str {
    if intersects_merge {
        "（不含合併）"
    } else {
        ""
    }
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
    fn from_bang(bang: bool) -> Self {
        if bang { Self::Yes } else { Self::No }
    }
}

/// 當機還原待決（#154）：一次被攔下的開啟意圖，等使用者決定暫存檔怎麼處理。
///
/// `admitted` 與 `encoding` 是那次開啟的原始計畫（#155 的丟棄／另存會用到）；
/// `info` 是 [`crate::io::check_recovery`] 的結果；取回失敗的原因放 `error`，
/// 下一次選擇時清除。
struct RecoveryPending {
    /// 准入後的開啟計畫（`r` 取回時只拿路徑；#155 的丟棄用它載主檔）。
    admitted: Admitted,
    /// 那次開啟的 CSV 編碼（#154 取回時用來讀主檔基準）。
    encoding: EncodingChoice,
    /// 暫存檔路徑、暫存時間與主檔關係。
    info: crate::io::RecoveryInfo,
    /// 上一次選擇的失敗原因（modal 錯誤行）。
    error: Option<String>,
    /// 這次換文件是否為強制（`:e!`／`:new!`）；成功後才清舊文件的暫存檔（#155）。
    forced: Forced,
    /// `s` 之後的另存輸入列；`Some` 期間 modal 只編輯路徑（#155）。
    save_as: Option<RecoverySaveAs>,
}

/// 另存輸入列（#155）：路徑文字與文字游標，編輯語義沿用命令列。
struct RecoverySaveAs {
    /// 目前輸入的路徑（字元）。
    text: Vec<char>,
    /// 文字游標（字元索引 `0..=len`）。
    cursor: usize,
}

/// 狀態列最多列出的未支援名字數（#157、#158）。
const UNSUPPORTED_NAMES_SHOWN: usize = 3;

/// 一次重算揭露的單格（#157）：新變成 `#NAME?` 的公式格與它原文裡的
/// 未支援名字（書寫順序、去重）。
struct RevealCell {
    /// 格位址。
    addr: Address,
    /// 該格公式原文的未支援名字。
    names: Vec<String>,
}

/// 提交接縫的一次重算揭露（#157、ADR-0033）。
///
/// 只由提交前後快照的差集推導，不改 [`crate::formula::recalc`] 的簽名：
/// 值由非 `#NAME?` 變成 `#NAME?` **且**公式原文含未支援名字才計。第二個
/// 條件是判準：`#NAME?` 也來自檔案錯誤格、`=#NAME?` 字面量與參照透傳
/// （`=A1` 而 A1 是 `#NAME?`），只看錯誤值會誤報成白名單問題。
///
/// 放在 app 而非 `commit`：文案與狀態列屬 app 層，且 `commit` 被
/// `commit_has_no_sibling_dependency` 釘成只依賴 `model`。
struct UnsupportedReveal {
    /// 逐格結果，依 `(表, 列, 欄)` 排序。
    cells: Vec<RevealCell>,
    /// 跨格去重的名字，保留書寫順序（狀態列最多列 3 個）。
    names: Vec<String>,
}

impl UnsupportedReveal {
    /// 由提交前後活頁簿推導；沒有可揭露的格回 `None`。
    ///
    /// `reported_by_caller` 是呼叫端自己會回報錯誤的格（單格編輯／範圍
    /// 編輯）；那些格不重複計數。
    fn detect(before: &Workbook, after: &Workbook, reported_by_caller: &[Address]) -> Option<Self> {
        let mut cells = Vec::new();
        for (sheet, after_sheet) in after.sheets.iter().enumerate() {
            // 表可能剛改名：先以表名配對；改名不改索引，名字配不到才退回同
            // 索引。重排由表名配對，配不到時視為新表、對照值為空。
            let before_sheet = before
                .sheets
                .iter()
                .find(|candidate| candidate.name == after_sheet.name)
                .or_else(|| before.sheets.get(sheet));
            let mut flips: Vec<((usize, usize), &ModelCell)> = after_sheet
                .iter_cells()
                .filter(|(_, cell)| matches!(&cell.value, Value::Error(CellError::Name)))
                .collect();
            // `iter_cells` 是稀疏映射順序；揭露順序要可重現。
            flips.sort_unstable_by_key(|(position, _)| *position);
            for ((row, col), cell) in flips {
                let addr = Address::new(sheet, row, col);
                if reported_by_caller.contains(&addr) {
                    continue;
                }
                let Some(formula) = &cell.formula else {
                    continue;
                };
                let names = formula::unsupported_names(formula.as_str());
                if names.is_empty() {
                    continue;
                }
                // 本來就是 `#NAME?` 的公式格不計。只認本來就有公式的格：無
                // 公式的檔案錯誤格不是同一格的身分，結構位移可能把公式搬到
                // 它的座標上，那確實是新的 `#NAME?`。
                let already_named = before_sheet.is_some_and(|ws| {
                    let old = ws.get(row, col);
                    old.formula.is_some() && matches!(&old.value, Value::Error(CellError::Name))
                });
                if already_named {
                    continue;
                }
                cells.push(RevealCell { addr, names });
            }
        }
        if cells.is_empty() {
            return None;
        }
        let mut names: Vec<String> = Vec::new();
        for cell in &cells {
            for name in &cell.names {
                push_unique_name(&mut names, name);
            }
        }
        Some(Self { cells, names })
    }

    /// 狀態列一行：`N 格公式不支援（A、B、C 等），顯示 #NAME?`。
    ///
    /// 名字去重、保留書寫順序、最多 [`UNSUPPORTED_NAMES_SHOWN`] 個；更多
    /// 以「等」收尾。
    fn message(&self) -> String {
        format!(
            "{} 格公式不支援（{}），顯示 #NAME?",
            self.cells.len(),
            name_list(&self.names)
        )
    }

    /// 逐格寫日誌（沿用 [`append_log_line`] 的 `WARN` 一行格式）。
    fn log(&self, workbook: &Workbook) {
        for cell in &self.cells {
            let sheet = workbook
                .sheets
                .get(cell.addr.sheet)
                .map(|ws| ws.name.as_str())
                .unwrap_or_default();
            append_log_line(&format!(
                "WARN 重算 {sheet}!{}：公式不支援 {}，顯示 #NAME?",
                cell.addr.to_a1(),
                cell.names.join("、")
            ));
        }
    }
}

/// 一次提交的結果：可觀測統計與本輪揭露文案。
#[derive(Default)]
struct CommitOutcome {
    /// 提交統計（對外仍然是 [`Commit`]）。
    commit: Commit,
    /// 本輪揭露的狀態列文案；沒有可揭露的格為 `None`。
    disclosure: Option<String>,
}

/// 把重算揭露接在同一行狀態的後面（命令狀態或呼叫端訊息在前）。
fn with_disclosure(base: impl Into<String>, disclosure: &str) -> String {
    format!("{}；{disclosure}", base.into())
}

/// 名字清單：`、` 分隔、最多 [`UNSUPPORTED_NAMES_SHOWN`] 個；更多以「等」
/// 收尾（#157、#158）。
fn name_list(names: &[String]) -> String {
    let listed = names
        .iter()
        .take(UNSUPPORTED_NAMES_SHOWN)
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join("、");
    if names.len() > UNSUPPORTED_NAMES_SHOWN {
        format!("{listed} 等")
    } else {
        listed
    }
}

/// 依書寫順序收集名字，大小寫無關去重（#157、#158）。
fn push_unique_name(names: &mut Vec<String>, name: &str) {
    if !names.iter().any(|seen| seen.eq_ignore_ascii_case(name)) {
        names.push(name.to_string());
    }
}

/// 落格的錯誤文案（#158）：`#NAME?` 且原文含未支援名字時，指名是未支援
/// 名字的問題、值在本機算不出來、存檔後由 Excel 重算；其餘錯誤沿用泛用
/// 的一行。
///
/// 判準與公式列、重算揭露共用 [`formula::unsupported_cause`]；`#NAME?`
/// 也可能來自檔案錯誤格、錯誤字面量或參照透傳，那時維持 `公式錯誤 #NAME?`。
/// 值本身不變，這裡只負責說明。
fn landed_error_message(error: &CellError, cell: &ModelCell) -> String {
    if matches!(error, CellError::Name)
        && let Some(cause) = cell.formula.as_ref().and_then(|formula| {
            formula::unsupported_cause(formula.as_str(), Some(UNSUPPORTED_NAMES_SHOWN))
        })
    {
        return format!("{cause}：本機顯示 #NAME?；存檔後由 Excel 重算（F1 清單）");
    }
    format!("公式錯誤 {error}")
}

/// 命中快取的失效鍵（#162）：查詢、大小寫、作用中工作表與內容世代。
#[derive(PartialEq, Eq)]
struct SearchHitKey {
    /// 已提交的查詢字串。
    query: String,
    /// 比對是否大小寫敏感。
    case_sensitive: bool,
    /// 作用中工作表索引。
    sheet: usize,
    /// 活頁簿內容世代（見 [`AppState::content_revision`]）。
    content_revision: u64,
}

/// 搜尋命中快取（#162）：每幀只讀已算好的命中序列，不重掃已用格。
///
/// `hits` 維持列主序（[`AppState::search_matches`] 已排序），`n`／`N`
/// 走訪、命中統計與畫面底色共用同一份。失效鍵由 [`SearchHitKey`] 決定；
/// 空快取（`key == None`）表示沒有已提交查詢。
#[derive(Default)]
struct SearchHitCache {
    /// 目前快取對應的失效鍵；`None` 表示尚無有效快取。
    key: Option<SearchHitKey>,
    /// 命中格（列主序）。
    hits: Vec<(usize, usize)>,
}

/// 單一應用狀態（簿 + 選取 + 模式 + undo 棧 + 未存檔快取）。
pub struct AppState {
    /// 文件：活頁簿、作用中工作表、存檔目標、寫出慣例、基準與髒快取。
    ///
    /// 識別欄位全部私有，只能經 [`Document`] 的方法改；`AppState` 只持有它。
    document: Document,
    /// 游標列。
    cursor_row: usize,
    /// 游標欄。
    cursor_col: usize,
    /// 模式。
    mode: Mode,
    /// Vim 開關。
    vim_enabled: bool,
    /// 滑鼠擷取期望狀態（config 初始、`:set mouse on|off` 改；`main` 每次
    /// 讀事件前與終端機現況對帳，#104）。
    mouse_enabled: bool,
    /// 全域自動換行旗標（#34 純檢視：預設關，不寫檔不入復原棧）。
    wrap_enabled: bool,
    /// 狀態列訊息（含 config 警告）。
    status_message: Option<String>,
    /// 跨幀保留的視窗（每幀由 [`crate::ui::viewport::derive`] 推導一次，ADR-0011）。
    viewport: crate::ui::viewport::Viewport,
    /// 是否跟隨格游標（滾輪設 `false`；任何鍵或左鍵按下恢復 `true`，ADR-0022）。
    /// 純檢視狀態，不進檔案內容、不影響未存檔變更。
    follow: bool,
    /// 上一幀的命中幾何（每幀由同一份切片產出，供下一個滑鼠事件使用，#104）。
    mouse_geometry: crate::ui::viewport::HitGeometry,
    /// Undo 棧（前後快照，至多 [`UNDO_DEPTH`] 步，環形丟棄最早）。
    undo_stack: Vec<UndoEntry>,
    /// Redo 棧（undo 後可重做；新操作清空）。
    redo_stack: Vec<UndoEntry>,
    /// 數字前綴（`1-9` 累積）與 `g`／`r`／`c`／`m`／`'` 第二鍵等待
    /// （#29、#43、#195）。
    prefix: NumericPrefix,
    /// 書籤（#195）：檢視狀態，不進快照、不寫檔；換文件清空。
    marks: Marks,
    /// Visual 錨點（`mode == Visual` 時 `Some`，#14）。
    anchor: Option<(usize, usize)>,
    /// 進命令列前若在 Visual：已擴張的選取矩形（`:merge`／`:unmerge` 用；
    /// 進命令列仍照既有契約退出 Visual，#170）。
    cmdline_bounds: Option<MergeRect>,
    /// 內部剪貼簿（`y`/`d` 存，`p` 取，#14）。
    clipboard: Option<Clipboard>,
    /// 重複暫存器（`.` 重播上次變更；只記命令與重播上下文，ADR-0017）。
    repeat: Option<Repeat>,
    /// Insert 編輯工作階段（`mode == Insert` 時 `Some`，其餘 `None`）。
    editor: Option<Editor>,
    /// 範圍編輯矩形（`Some` ⇒ `mode == Insert`；方向屬編輯器，#109）。
    range_edit: Option<RangeBlock>,
    /// 貼上工作階段尚有未確認內容（終端機貼上插入一般字元時設；確認、取消
    /// 或手動進入 Insert 時清。供 `Esc` 在貼上後取消，#38）。
    paste_unconfirmed: bool,
    /// 上次自動暫存到期判定的時間（session／換文件／`:w` 成功起算，#153）。
    last_autosave_tick: SystemTime,
    /// 上次已報告的自動暫存失敗原因（同原因不重複洗版；成功後清）。
    autosave_failure_reason: Option<String>,
    /// 未命名文件的自動暫存提示是否已顯示過（每份文件一次）。
    autosave_unnamed_prompted: bool,
    /// 命令列 / 搜尋輸入緩衝（`mode == CommandLine|Search` 時有效）。
    cmd_buffer: Vec<char>,
    /// 命令列 / 搜尋文字游標（字元索引 `0..=len`）。
    cmd_cursor: usize,
    /// 上次搜尋字串（`n`/`N` 走訪依據；命中集合由 [`SearchHitCache`] 快取）。
    search_query: Option<String>,
    /// 命中高亮是否可見（#202 檢視狀態：Esc 清除，會跳轉的搜尋動作恢復）。
    search_highlight: bool,
    /// 已提交查詢的命中快取（#162；失效鍵見 [`SearchHitKey`]）。
    search_cache: SearchHitCache,
    /// 命中快取重算次數（#162 測試查詢：釘住「不每幀掃已用格」）。
    #[cfg(test)]
    search_scans: std::cell::Cell<usize>,
    /// 活頁簿內容世代（#162）：提交、undo／redo、換文件與測試鋪排遞增；
    /// 讓命中快取不必每幀掃描已用格。
    content_revision: u64,
    /// 搜尋比對大小寫敏感（預設不敏感；session 狀態，`Alt+C`／`:set case` 切換，#122）。
    case_sensitive: bool,
    /// 按鍵綁定一覽是否可見（`?` 開關，#21 全螢幕唯讀覆蓋）。
    help_visible: bool,
    /// 按鍵綁定一覽捲動偏移（行數，#23 矮視窗 `j/k/↑/↓` 逐列、半頁翻頁）。
    help_scroll: usize,
    /// 一覽文字視窗水平偏移（顯示欄，#199 窄窗 `h/l`；上限隨終端寬變動）。
    help_h_offset: usize,
    /// 一覽 `g` 待續（下一個 `g` 到頂；#199）。
    help_g_pending: bool,
    /// 一覽上次已知的內容可見行數（半頁步長與夾取依據，`draw_to` 更新；
    /// 已扣上下邊框、固定圖例與 footer，#23／#107／#199）。
    help_vis_lines: usize,
    /// 一覽上次已知的框內寬（水平偏移上限依據，`draw_to` 更新；#199）。
    help_vis_cols: usize,
    /// 開啟一覽前的模式（僅 `Normal`/`Visual`，關閉後原位返回）。
    help_return_mode: Mode,
    /// 開啟一覽前的游標（關閉後原位返回；一覽內不改游標）。
    help_return_cursor: (usize, usize),
    /// 開啟一覽前的選取錨點（`Visual` 保留，關閉後還原）。
    help_return_anchor: Option<(usize, usize)>,
    /// 公式速查是否可見（`F1` 開關，#85 獨立全螢幕唯讀覆蓋）。
    cheat_sheet_visible: bool,
    /// 公式速查捲動偏移（行數，#85）。
    cheat_sheet_scroll: usize,
    /// 公式速查上次已知的內容可見行數（半頁步長與夾取依據，`draw_to`
    /// 更新；已扣上下邊框與固定 footer，#85／#107）。
    cheat_sheet_vis_lines: usize,
    /// 書籤清單是否可見（`:marks` 開關；#195 全螢幕覆蓋、#196 可導覽）。
    marks_visible: bool,
    /// 書籤清單游標：字母序第 N 個已設定書籤；空清單 `None`（#196）。
    ///
    /// 每次開啟重置到第一個，關閉即消失；移動由按鍵推導，不持久化。
    marks_cursor: Option<usize>,
    /// 書籤清單捲動偏移（行數，#195）。#196 起不再由按鍵直接改：唯一寫入
    /// 點是游標移動後的 reveal（游標保持可見的最小偏移）。
    marks_scroll: usize,
    /// 書籤清單上次已知的內容可見行數（半頁步長與夾取依據，`draw_to`
    /// 更新；已扣上下邊框、固定 footer 與預覽列，#195／#196）。
    marks_vis_lines: usize,
    /// 當機還原待決（`Some` 期間 modal 吃掉輸入、暫停自動暫存；#154）。
    recovery: Option<RecoveryPending>,
}

impl AppState {
    /// 由設定建立（含可選警告訊息）。
    pub fn new(config: &Config, status_message: Option<String>) -> Self {
        if let Some(ref w) = status_message {
            append_log_line(&format!("WARN {w}"));
        }
        // 啟動先安裝空白文件；`main` 在進終端機前套用命令列初始文件（#90），
        // 所以這裡的基準就是這本空白活頁簿的檔案內容。建構子欄位裡的
        // `Document::install(Install::blank(None))` 只是讓狀態齊全的佔位安裝；
        // 真正的初次安裝是下面那一行 `install_document`，與其餘五條路徑共用
        // 同一個安裝者——啟動不是第七條沒人記得的入口。兩次空白安裝不可觀察。
        let mut state = Self {
            document: Document::install(Install::blank(None)),
            cursor_row: 0,
            cursor_col: 0,
            mode: Mode::Normal,
            vim_enabled: config.vim.enabled,
            mouse_enabled: config.mouse.enabled,
            wrap_enabled: false,
            status_message,
            viewport: crate::ui::viewport::Viewport::default(),
            follow: true,
            mouse_geometry: crate::ui::viewport::HitGeometry::default(),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            prefix: NumericPrefix::default(),
            marks: Marks::default(),
            anchor: None,
            cmdline_bounds: None,
            clipboard: None,
            repeat: None,
            editor: None,
            range_edit: None,
            paste_unconfirmed: false,
            last_autosave_tick: SystemTime::now(),
            autosave_failure_reason: None,
            autosave_unnamed_prompted: false,
            cmd_buffer: Vec::new(),
            cmd_cursor: 0,
            search_query: None,
            search_highlight: false,
            search_cache: SearchHitCache::default(),
            #[cfg(test)]
            search_scans: std::cell::Cell::new(0),
            content_revision: 0,
            case_sensitive: false,
            help_visible: false,
            help_scroll: 0,
            help_h_offset: 0,
            help_g_pending: false,
            help_vis_lines: crate::ui::help_content_lines(20, crate::ui::overlay_inner_width(80)),
            help_vis_cols: crate::ui::overlay_inner_width(80),
            help_return_mode: Mode::Normal,
            help_return_cursor: (0, 0),
            help_return_anchor: None,
            cheat_sheet_visible: false,
            cheat_sheet_scroll: 0,
            cheat_sheet_vis_lines: crate::ui::overlay_visible_lines(20),
            marks_visible: false,
            marks_cursor: None,
            marks_scroll: 0,
            marks_vis_lines: crate::ui::overlay_visible_lines(20),
            recovery: None,
        };
        state.install_document(Install::blank(None), Forced::No);
        state
    }

    /// 無警告的便捷建立（測試 harness 用）。
    #[cfg(test)]
    pub fn with_defaults() -> Self {
        Self::new(&Config::default(), None)
    }

    /// 目前檔案內容是否與上次存檔（或開啟）不同。
    ///
    /// 唯一公開查詢；狀態列 `[+]` 與 `:q` 都讀 [`Document`] 的快取答案。
    pub fn is_dirty(&self) -> bool {
        self.document.is_dirty()
    }

    /// 目前活頁簿（文件擁有；多數畫面層程式碼只讀）。
    fn workbook(&self) -> &Workbook {
        self.document.workbook()
    }

    /// 作用中工作表索引（文件維持 `sheet < sheets.len()`）。
    fn sheet(&self) -> usize {
        self.document.sheet()
    }

    /// 位址空間的列數（Excel grid；ADR-0024）。
    pub fn row_count(&self) -> usize {
        MAX_ROWS
    }

    /// 位址空間的欄數（Excel grid；ADR-0024）。
    pub fn col_count(&self) -> usize {
        MAX_COLS
    }

    /// 格游標 `(row, col)`（測試查詢）。
    #[cfg(test)]
    pub fn cursor(&self) -> (usize, usize) {
        (self.cursor_row, self.cursor_col)
    }

    /// 目前模式（測試查詢）。
    #[cfg(test)]
    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// 作用中工作表索引（測試查詢）。
    #[cfg(test)]
    pub fn active_sheet(&self) -> usize {
        self.sheet()
    }

    /// 工作表數量（測試查詢）。
    #[cfg(test)]
    pub fn sheet_count(&self) -> usize {
        self.document.sheet_count()
    }

    /// 指定索引的工作表名稱（測試查詢；越界回 `None`）。
    #[cfg(test)]
    pub fn sheet_name(&self, index: usize) -> Option<&str> {
        self.workbook()
            .sheets
            .get(index)
            .map(|sheet| sheet.name.as_str())
    }

    /// 待定數字前綴（測試查詢；`1-9` 累積的數字）。
    #[cfg(test)]
    pub fn pending_count(&self) -> Option<usize> {
        self.prefix.count()
    }

    /// 待定 `g`／`r`／`c` 前綴（測試查詢；一次至多一個）。
    #[cfg(test)]
    pub fn pending_key(&self) -> Option<PendingKey> {
        self.prefix.key()
    }

    /// 情境 hook：把格游標放到指定格（測試專用；只夾取，無其他副作用）。
    #[cfg(test)]
    pub fn place_cursor(&mut self, row: usize, col: usize) {
        self.cursor_row = row.min(MAX_ROWS - 1);
        self.cursor_col = col.min(MAX_COLS - 1);
    }

    /// 情境 hook：設定跨幀視窗錨點（測試專用；只寫 top/left，保留 lines/cols）。
    #[cfg(test)]
    pub fn stage_viewport_anchor(&mut self, top: usize, left: usize) {
        self.viewport.top = top;
        self.viewport.left = left;
    }

    /// 情境 hook：不經按鍵直接進入 Insert（測試專用；驗證 Insert 入口的
    /// 跟隨不變式，#133）。
    #[cfg(test)]
    pub fn stage_insert(&mut self, at_end: bool) {
        self.enter_insert(at_end);
    }

    /// 情境 hook：設定存檔目標（測試專用；不落盤、不改未存檔基準）。
    #[cfg(test)]
    pub fn stage_save_target(&mut self, path: impl Into<PathBuf>) {
        self.document.stage_save_target(path.into());
    }

    /// 游標 `A1` 字串（測試斷言用）。
    #[cfg(test)]
    pub fn cursor_a1(&self) -> String {
        Address::new(self.sheet(), self.cursor_row, self.cursor_col).to_a1()
    }

    /// 狀態列訊息（測試查詢；畫面優先規則下的預渲染斷言）。
    #[cfg(test)]
    pub fn status(&self) -> Option<&str> {
        self.status_message.as_deref()
    }

    /// 復原堆疊深度（測試查詢）。
    #[cfg(test)]
    pub fn undo_depth(&self) -> usize {
        self.undo_stack.len()
    }

    /// 重做堆疊深度（測試查詢）。
    #[cfg(test)]
    pub fn redo_depth(&self) -> usize {
        self.redo_stack.len()
    }

    /// 最後一筆復原操作標籤（測試查詢）。
    #[cfg(test)]
    pub fn last_undo_label(&self) -> Option<&str> {
        self.undo_stack.last().map(|entry| entry.label.as_str())
    }

    /// 游標列的顯示列高（測試查詢；非內容驅動回 `None`）。
    #[cfg(test)]
    pub fn display_height(&self) -> Option<usize> {
        self.display_height_for_row(self.cursor_row)
    }

    /// 說明覆蓋是否可見（測試查詢）。
    #[cfg(test)]
    pub fn help_visible(&self) -> bool {
        self.help_visible
    }

    /// 命中高亮是否可見（測試查詢；#202）。
    #[cfg(test)]
    pub fn search_highlight_visible(&self) -> bool {
        self.search_highlight
    }

    /// 說明覆蓋捲動偏移（測試查詢）。
    #[cfg(test)]
    pub fn help_scroll(&self) -> usize {
        self.help_scroll
    }

    /// 說明覆蓋最大合法捲動偏移（測試查詢；與夾取共用同一個私有推導）。
    #[cfg(test)]
    pub fn help_scroll_limit(&self) -> usize {
        self.help_max_scroll()
    }

    /// 說明覆蓋文字視窗水平偏移（測試查詢；#199）。
    #[cfg(test)]
    pub fn help_h_offset(&self) -> usize {
        self.help_h_offset
    }

    /// 說明覆蓋水平偏移上限（測試查詢；與夾取共用同一個私有推導；#199）。
    #[cfg(test)]
    pub fn help_h_limit(&self) -> usize {
        self.help_max_h_offset()
    }

    /// 公式速查捲動偏移（測試查詢）。
    #[cfg(test)]
    pub fn cheat_sheet_scroll(&self) -> usize {
        self.cheat_sheet_scroll
    }

    /// 書籤清單是否可見（測試查詢；#195）。
    #[cfg(test)]
    pub fn marks_visible(&self) -> bool {
        self.marks_visible
    }

    /// 書籤清單游標（測試查詢；字母序索引，空清單 `None`；#196）。
    #[cfg(test)]
    pub fn marks_cursor(&self) -> Option<usize> {
        self.marks_cursor
    }

    /// 書籤清單捲動偏移（測試查詢；#195）。
    #[cfg(test)]
    pub fn marks_scroll(&self) -> usize {
        self.marks_scroll
    }

    /// 跨幀視窗錨點（測試查詢）。
    #[cfg(test)]
    pub fn viewport(&self) -> crate::ui::viewport::Viewport {
        self.viewport
    }

    /// Insert 編輯工作階段（測試查詢；非 Insert 回 `None`）。
    #[cfg(test)]
    pub fn editor(&self) -> Option<&Editor> {
        self.editor.as_ref()
    }

    /// 命令列／搜尋緩衝文字（測試查詢）。
    #[cfg(test)]
    pub fn cmdline_text(&self) -> String {
        self.cmd_buffer.iter().collect()
    }

    /// 命令列／搜尋文字游標（測試查詢）。
    #[cfg(test)]
    pub fn cmdline_cursor(&self) -> usize {
        self.cmd_cursor
    }

    /// 內部剪貼簿（測試查詢）。
    #[cfg(test)]
    pub fn clipboard(&self) -> Option<&Clipboard> {
        self.clipboard.as_ref()
    }

    /// 存檔目標（測試查詢；尚未指定回 `None`）。
    #[cfg(test)]
    pub fn save_target(&self) -> Option<&std::path::Path> {
        self.document.save_target()
    }

    /// 文件的寫出慣例（測試查詢；CSV 有意義）。
    #[cfg(test)]
    pub fn write_convention(&self) -> WriteConvention {
        self.document.write_convention()
    }

    /// 來源的存檔揭露（重建版）是否待顯示（測試查詢；#165、#169）。
    #[cfg(test)]
    pub fn source_disclosure_pending(&self) -> bool {
        self.document.source_disclosure_pending()
    }

    /// Vim 開關（測試查詢）。
    #[cfg(test)]
    pub fn vim_enabled(&self) -> bool {
        self.vim_enabled
    }

    /// 滑鼠擷取期望狀態（`main` 每次讀事件前的對帳依據，也是具名查詢）。
    pub fn mouse_enabled(&self) -> bool {
        self.mouse_enabled
    }

    /// 全域自動換行旗標（測試查詢）。
    #[cfg(test)]
    pub fn wrap_enabled(&self) -> bool {
        self.wrap_enabled
    }

    /// 上次搜尋字串（測試查詢）。
    #[cfg(test)]
    pub fn search_query(&self) -> Option<&str> {
        self.search_query.as_deref()
    }

    /// 搜尋大小寫敏感（測試查詢；預設不敏感）。
    #[cfg(test)]
    pub fn case_sensitive(&self) -> bool {
        self.case_sensitive
    }

    /// 活頁簿複本（測試查詢；只用於整體不變式的前後比較）。
    #[cfg(test)]
    pub fn workbook_snapshot(&self) -> Workbook {
        self.workbook().clone()
    }

    /// 作用中工作表的格（測試查詢；空位回空儲存格，同 [`crate::model::Worksheet::get`]）。
    #[cfg(test)]
    pub fn cell(&self, row: usize, col: usize) -> ModelCell {
        self.workbook().sheets[self.sheet()].get(row, col)
    }

    /// 指定工作表的格（測試查詢；越界工作表回 `None`）。
    #[cfg(test)]
    pub fn cell_in(&self, sheet: usize, row: usize, col: usize) -> Option<ModelCell> {
        self.workbook().sheets.get(sheet).map(|ws| ws.get(row, col))
    }

    /// 作用中工作表格的顯示文字（測試查詢；與渲染層共用 [`crate::ui::cell_text`]）。
    #[cfg(test)]
    pub fn cell_text(&self, row: usize, col: usize) -> String {
        crate::ui::cell_text(&self.cell(row, col))
    }

    /// 作用中工作表格的公式原文（測試查詢；非公式格回 `None`）。
    #[cfg(test)]
    pub fn formula_text(&self, row: usize, col: usize) -> Option<String> {
        self.cell(row, col)
            .formula
            .map(|formula| formula.as_str().to_string())
    }

    /// 作用中工作表格的值（測試查詢）。
    #[cfg(test)]
    pub fn value(&self, row: usize, col: usize) -> crate::model::Value {
        self.cell(row, col).value
    }

    /// 指定工作表格的值（測試查詢；越界工作表回 `None`）。
    #[cfg(test)]
    pub fn value_in(&self, sheet: usize, row: usize, col: usize) -> Option<crate::model::Value> {
        self.cell_in(sheet, row, col).map(|cell| cell.value)
    }

    /// 作用中工作表格的填色（測試查詢；沒有填色回 `None`）。
    #[cfg(test)]
    pub fn cell_fill(&self, row: usize, col: usize) -> Option<crate::model::Fill> {
        self.cell(row, col).fill
    }

    /// 作用中工作表格的字色（測試查詢；未設定回 `None`）。
    #[cfg(test)]
    pub fn cell_font_colour(&self, row: usize, col: usize) -> Option<crate::model::FontColour> {
        self.cell(row, col).font_colour
    }

    /// 作用中工作表欄寬（測試查詢）。
    #[cfg(test)]
    pub fn col_width(&self, col: usize) -> u16 {
        self.workbook().sheets[self.sheet()].col_width(col)
    }

    /// 指定工作表欄寬（測試查詢；越界工作表回 `None`）。
    #[cfg(test)]
    pub fn col_width_in(&self, sheet: usize, col: usize) -> Option<u16> {
        self.workbook()
            .sheets
            .get(sheet)
            .map(|ws| ws.col_width(col))
    }

    /// 作用中工作表列高（測試查詢）。
    #[cfg(test)]
    pub fn row_height(&self, row: usize) -> u16 {
        self.workbook().sheets[self.sheet()].row_height(row)
    }

    /// 作用中工作表的凍結窗格（測試查詢；列數、欄數）。
    #[cfg(test)]
    pub fn frozen(&self) -> (usize, usize) {
        let frozen = self.workbook().sheets[self.sheet()].frozen();
        (frozen.rows(), frozen.cols())
    }

    /// 作用中工作表的合併區域數（測試查詢）。
    #[cfg(test)]
    pub fn merged_count(&self) -> usize {
        self.workbook().sheets[self.sheet()].merges().len()
    }

    /// 情境 hook：把原始 [`crate::model::Cell`] 寫到作用中工作表的指定格。
    ///
    /// 保留呼叫端給的原始值：白空格、空字串與數字樣字串不得經
    /// [`crate::model::Cell::from_input`] 改寫。越界忽略（fixture 只在界內用）。
    #[cfg(test)]
    pub fn stage_cell(&mut self, row: usize, col: usize, cell: ModelCell) {
        let sheet = self.sheet();
        let _ = self.document.workbook_mut().sheets[sheet].set(row, col, cell);
        // #162：測試鋪排也算內容變更，避免先搜尋後鋪排留下過期命中。
        self.mark_content_changed();
    }

    /// 情境 hook：把原始格寫到指定工作表（多表 fixture；越界忽略）。
    #[cfg(test)]
    pub fn stage_cell_in(&mut self, sheet: usize, row: usize, col: usize, cell: ModelCell) {
        if let Some(ws) = self.document.workbook_mut().sheets.get_mut(sheet) {
            let _ = ws.set(row, col, cell);
            self.mark_content_changed();
        }
    }

    /// 情境 hook：設定作用中工作表欄寬（與命令同一套夾取規則）。
    #[cfg(test)]
    pub fn stage_col_width(&mut self, col: usize, width: u16) {
        let sheet = self.sheet();
        let _ = self.document.workbook_mut().sheets[sheet].set_col_width(col, width);
    }

    /// 情境 hook：設定指定工作表欄寬（多表 fixture；越界忽略）。
    #[cfg(test)]
    pub fn stage_col_width_in(&mut self, sheet: usize, col: usize, width: u16) {
        if let Some(ws) = self.document.workbook_mut().sheets.get_mut(sheet) {
            let _ = ws.set_col_width(col, width);
        }
    }

    /// 情境 hook：全量餵公式種子後驅動引擎（略過提交接縫）。
    ///
    /// 引擎只吃呼叫端給的種子，因此這裡顯式餵每個公式格（全量語義）；
    /// 回傳求值格數，供公式引擎測試比對增量。
    #[cfg(test)]
    pub fn recalc_for_test(&mut self) -> usize {
        let mut seed = formula::all_formula_seed(self.workbook());
        let evaluated = formula::recalc(self.document.workbook_mut(), &mut seed).evaluated;
        // #162：公式值變了，顯示文字與命中集合都要重算。
        self.mark_content_changed();
        evaluated
    }

    /// 該格是否為空（`w`/`b` 詞跳的空白定義：沒有公式也沒有值）。
    ///
    /// 只有填色的格沒有文字可停，算空（#200）。
    fn is_empty_cell(&self, row: usize, col: usize) -> bool {
        !self.workbook().sheets[self.sheet()]
            .get(row, col)
            .has_formula_or_value()
    }

    /// 最後使用列（空表回第 1 列）。
    ///
    /// 由稀疏格推導、不另存；欄寬、列高、游標與選取都不算（ADR-0024）。
    fn last_used_row(&self) -> usize {
        self.workbook().sheets[self.sheet()]
            .used_range()
            .map_or(0, |(_, _, bottom, _)| bottom)
    }

    /// 最後使用欄（空表回 A 欄）。
    ///
    /// 由稀疏格推導、不另存；欄寬、列高、游標與選取都不算（ADR-0024）。
    fn last_used_col(&self) -> usize {
        self.workbook().sheets[self.sheet()]
            .used_range()
            .map_or(0, |(_, _, _, right)| right)
    }

    /// 游標所在的合併區域（沒有回 `None`；查詢只認錨點語意）。
    fn merge_at_cursor(&self) -> Option<MergeRect> {
        self.workbook()
            .sheets
            .get(self.sheet())?
            .merge_at(self.cursor_row, self.cursor_col)
    }

    /// 合併吸附：覆蓋格回所在區域的錨點，其餘原值（ADR-0038 §5）。
    ///
    /// 游標只能停在錨點；呼叫端不必各自查合併，絕對落點一律經
    /// [`AppState::move_cursor_to`]。
    fn snap_position(&self, row: usize, col: usize) -> (usize, usize) {
        match self
            .workbook()
            .sheets
            .get(self.sheet())
            .and_then(|sheet| sheet.merge_at(row, col))
        {
            Some(merge) => merge.anchor(),
            None => (row, col),
        }
    }

    /// 把目前的格游標吸附到所在區域的錨點（覆蓋格才動；錨點不動）。
    fn snap_cursor_to_anchor(&mut self) {
        (self.cursor_row, self.cursor_col) = self.snap_position(self.cursor_row, self.cursor_col);
    }

    /// 移動游標（含夾取；視窗由下一幀推導跟隨）。
    ///
    /// 一步是「一個區域感知的位置」（ADR-0038 §5）：從合併錨點往右／下時整區
    /// 算一步、直接跳出區域；其餘落點交給 [`AppState::move_cursor_to`] 吸附，
    /// 從區域右／下側往左／上會落到錨點。方向只由 delta 決定，數字前綴在
    /// [`AppState::move_cursor_repeat`] 逐步呼叫本函式。
    pub fn move_cursor(&mut self, drow: isize, dcol: isize) {
        let (rows, cols) = (self.row_count(), self.col_count());
        let mut r = (self.cursor_row as isize + drow).clamp(0, rows as isize - 1) as usize;
        let mut c = (self.cursor_col as isize + dcol).clamp(0, cols as isize - 1) as usize;
        // 只有「從錨點出發且仍落在本區內」才需要跳過；其他落點由吸附處理。
        let anchor_merge = self
            .merge_at_cursor()
            .filter(|merge| merge.anchor() == (self.cursor_row, self.cursor_col));
        if let Some(merge) = anchor_merge {
            if dcol > 0 && c > self.cursor_col && c <= merge.right {
                c = (merge.right + 1).min(cols - 1);
            }
            if drow > 0 && r > self.cursor_row && r <= merge.bottom {
                r = (merge.bottom + 1).min(rows - 1);
            }
        }
        self.move_cursor_to(r, c);
    }

    /// 絕對移動格游標（點擊、跳躍等生產路徑的收斂點）：夾取於列／欄上限後
    /// 吸附到合併錨點；前綴由輸入接縫清（#134）。
    ///
    /// 與相對移動同語意（丟棄數字前綴、不進歷史）；視窗由下一幀推導跟隨。
    /// `selection_footprint` 仍看得到完整區域，游標本身只停錨點。
    pub fn move_cursor_to(&mut self, row: usize, col: usize) {
        let row = row.min(self.row_count().saturating_sub(1));
        let col = col.min(self.col_count().saturating_sub(1));
        (self.cursor_row, self.cursor_col) = self.snap_position(row, col);
    }

    /// `gg` 到頂（保持欄不變；落點是覆蓋格時吸附錨點）。
    pub fn go_top(&mut self) {
        self.move_cursor_to(0, self.cursor_col);
    }

    /// `G` 到底（保持欄不變；目標是最後使用列，空表回第 1 列，#114；
    /// 落點是覆蓋格時吸附錨點）。
    pub fn go_bottom(&mut self) {
        self.move_cursor_to(self.last_used_row(), self.cursor_col);
    }

    /// `0` 行首（落點是覆蓋格時吸附錨點）。
    pub fn row_start(&mut self) {
        self.move_cursor_to(self.cursor_row, 0);
    }

    /// `$` 行末（目標是最後使用欄，空表回 A 欄，#114；落點是覆蓋格時吸附錨點）。
    pub fn row_end(&mut self) {
        self.move_cursor_to(self.cursor_row, self.last_used_col());
    }

    /// `w` 下個詞首：同列向右找下個非空連段起點；無則夾到最後使用欄。
    ///
    /// 詞定義：連續非空格為一詞（空格 = 空儲存格）。行末邊界是使用範圍的
    /// 右緣，不是位址空間末欄（#114）；空表回 A 欄。
    pub fn word_forward(&mut self) {
        let last = self.last_used_col();
        self.word_forward_bounded(last);
    }

    /// `w` 的單步本體（行末 `last` 由呼叫端給定）。
    ///
    /// 單鍵 [`AppState::word_forward`] 先查一次最後使用欄；`N+w` 逐階重用
    /// 同一個 `last`，因此步數再多也不會每步重掃已用格（#114 的「大數字
    /// 前綴不隨欄數平方成長」）。
    fn word_forward_bounded(&mut self, last: usize) {
        let row = self.cursor_row;
        let cur = self.cursor_col;
        let mut target = last;
        for c in (cur + 1)..=last {
            if !self.is_empty_cell(row, c) && (c == 0 || self.is_empty_cell(row, c - 1)) {
                target = c;
                break;
            }
        }
        self.move_cursor_to(row, target);
    }

    /// `b` 上個詞首：同列向左找上個非空連段起點；無則行首夾取。
    ///
    /// 已在詞首則跳向上個詞首；在詞中則回本詞詞首；在空白則跳向上個詞首。
    pub fn word_backward(&mut self) {
        let row = self.cursor_row;
        let cur = self.cursor_col;
        let cur_is_word_start =
            !self.is_empty_cell(row, cur) && (cur == 0 || self.is_empty_cell(row, cur - 1));
        let start_search = if cur_is_word_start {
            cur.saturating_sub(1)
        } else {
            cur
        };
        let mut target = 0;
        let mut found = false;
        for c in (0..=start_search).rev() {
            if !self.is_empty_cell(row, c) && (c == 0 || self.is_empty_cell(row, c - 1)) {
                target = c;
                found = true;
                break;
            }
            if c == 0 {
                break;
            }
        }
        // 在詞中（非詞首的非空格）但迴圈未命中時，`found` 已涵蓋本詞詞首；
        // 全空列則維持行首。
        if !found {
            target = 0;
        }
        self.move_cursor_to(row, target);
    }

    /// 詞跳重複共用迴圈（`N+w`/`N+b` 同形：夾取步數、撞邊即停）。
    ///
    /// 直接迴圈單步語義，不改單步行為；步數與前進邊界都夾在使用範圍的
    /// 欄寬（空表為 1 步），故超大數字亦飽和不 panic、不在空列掃過整個
    /// 位址空間；到行首/行末即停不換列；錨點由單步保留（Visual 下即
    /// 擴展選取）。使用範圍右緣只查一次，`w` 逐階走有界單步，不重掃已用格。
    fn repeat_word_motion(&mut self, n: usize, forward: bool) {
        let last = self.last_used_col();
        let steps = n.max(1).min(last + 1);
        for _ in 0..steps {
            if forward {
                self.word_forward_bounded(last);
                if self.cursor_col >= last {
                    break;
                }
            } else {
                self.word_backward();
                if self.cursor_col == 0 {
                    break;
                }
            }
        }
    }

    /// `N+w` 連跑 N 次下個詞首（同列撞行末即停；#31）。
    ///
    /// 單步（無前綴）走 [`AppState::word_forward`] 的單鍵入口；多步才進
    /// 快取使用範圍的共用迴圈。
    fn word_forward_repeat(&mut self, n: usize) {
        if n <= 1 {
            self.word_forward();
        } else {
            self.repeat_word_motion(n, true);
        }
    }

    /// `N+b` 連跑 N 次上個詞首（同列撞行首即停；#31）。
    fn word_backward_repeat(&mut self, n: usize) {
        self.repeat_word_motion(n, false);
    }

    /// `Ctrl-D` 下半頁（步長為已存視窗 `lines/2` 個邏輯列，至少 1 格）。
    ///
    /// 半頁是列跳躍而非逐步移動：落點是覆蓋格時吸附錨點（#171）。
    pub fn half_page_down(&mut self) {
        let step = (self.viewport.lines.max(1) / 2).max(1) as isize;
        let r = ((self.cursor_row as isize + step).min(self.row_count() as isize - 1)) as usize;
        self.move_cursor_to(r, self.cursor_col);
    }

    /// `Ctrl-U` 上半頁（步長同 `Ctrl-D`；落點是覆蓋格時吸附錨點）。
    pub fn half_page_up(&mut self) {
        let step = (self.viewport.lines.max(1) / 2).max(1) as isize;
        let r = (self.cursor_row as isize - step).max(0) as usize;
        self.move_cursor_to(r, self.cursor_col);
    }

    /// 記下可重播的變更（`.`；ADR-0017）。
    ///
    /// 只有真的推入復原紀錄才算一次變更：無效命令、no-op 與只動游標的
    /// 路徑不覆寫既有暫存器（Vim 的 no-op 也不更新 dot register）。
    fn remember(&mut self, repeat: Repeat, commit: Commit) {
        if commit.pushed {
            self.repeat = Some(repeat);
        }
    }

    /// 絕對列跳轉（`G`/`gg` 共用：有數字到第 N 列 1-based，無則到邊）。
    ///
    /// 無數字時 `G` 到最後使用列、`gg` 到第 1 列（#114）；有數字是位置型
    /// 跳轉，仍夾於位址空間。保持欄不變，Visual 下錨點不動即擴展選取。
    /// `count` 由 [`NumericPrefix::resolve`] 消費後傳入（#134）。
    fn go_absolute(&mut self, to_bottom: bool, count: Option<usize>) {
        match count {
            Some(n) => self.go_to_row_1based(n),
            None => {
                if to_bottom {
                    self.go_bottom();
                } else {
                    self.go_top();
                }
            }
        }
    }

    /// 相對移動重複走 N 步（數字前綴消費；越界夾取，錨點不動）。
    ///
    /// 每一步都走 [`AppState::move_cursor`] 的區域感知語意：整區算一步，所以
    /// `3l` 從錨點是 D→E→F（不是 A1+3）；步數先夾於列欄上限，撞邊即停，
    /// 永不溢位不 panic。Visual 下錨點保留即擴展選取。
    fn move_cursor_repeat(&mut self, drow: isize, dcol: isize, n: usize) {
        let steps = n.min(self.row_count().max(self.col_count()));
        for _ in 0..steps {
            let before = (self.cursor_row, self.cursor_col);
            self.move_cursor(drow, dcol);
            if (self.cursor_row, self.cursor_col) == before {
                break;
            }
        }
    }

    /// 以 1-based 列號跳到指定列（保持欄不變，越界夾取；#30 絕對跳轉）。
    ///
    /// 與 `go_top`/`go_bottom` 同形：只動格游標列（視窗由下一幀推導）；
    /// Visual 下錨點不動即擴展選取。
    fn go_to_row_1based(&mut self, n: usize) {
        let row = n.saturating_sub(1).min(self.row_count().saturating_sub(1));
        self.move_cursor_to(row, self.cursor_col);
    }

    /// 當前選取（Visual 有錨點，否則單格；測試斷言用）。
    #[cfg(test)]
    pub fn selection(&self) -> Selection {
        Selection {
            sheet: self.sheet(),
            row: self.cursor_row,
            col: self.cursor_col,
            anchor: self.anchor,
        }
    }

    /// 選取足跡：原始選取經合併區域擴張後的矩形（#187）。
    ///
    /// 這是「選取解析成什麼」的唯一入口：畫面、狀態列與每個以選取為目標的
    /// 指令都讀它。原始範圍先正規化，再反覆併入所有與它相交的合併區域，
    /// 直到不再擴張（ADR-0038 §5）：游標與錨點都只停錨點，但矩形仍可能切
    /// 過區域——例如選取只碰到某區的錨點格，或一次擴張的邊界框角落才碰到
    /// 下一個區域。因此足跡永遠由完整區域組成（#171）。
    pub fn selection_footprint(&self) -> SelectionFootprint {
        let raw = SelectionFootprint::raw(self.anchor, (self.cursor_row, self.cursor_col));
        match self.workbook().sheets.get(self.sheet()) {
            Some(sheet) => raw.expand(sheet),
            None => raw,
        }
    }

    /// 進入 Visual（錨點為當前格）。
    pub fn enter_visual(&mut self) {
        self.anchor = Some((self.cursor_row, self.cursor_col));
        self.mode = Mode::Visual;
    }

    /// 退出 Visual 回 Normal（錨點復位，無殘留）。
    pub fn exit_visual(&mut self) {
        self.anchor = None;
        if self.mode == Mode::Visual {
            self.mode = Mode::Normal;
        }
    }

    /// 是否為 Visual。
    pub fn is_visual(&self) -> bool {
        self.mode == Mode::Visual && self.anchor.is_some()
    }

    /// 是否可顯示按鍵綁定一覽（僅 `Normal`/`Visual`）。
    fn can_show_help(&self) -> bool {
        matches!(self.mode, Mode::Normal | Mode::Visual)
    }

    /// 開啟按鍵綁定一覽（#21 全螢幕唯讀覆蓋）。
    ///
    /// 僅 `Normal`/`Visual` 可開（Vim 開關無關）；記住返回前模式、
    /// 游標與錨點，清空 `g`/`r`/`c` 待定前綴；不改活頁簿、工作表、
    /// 游標、錨點與未存檔旗標。#23：捲動偏移歸零由頂開始。
    pub fn open_help(&mut self) {
        if self.help_visible {
            return;
        }
        if !self.can_show_help() {
            return;
        }
        self.help_return_mode = self.mode;
        self.help_return_cursor = (self.cursor_row, self.cursor_col);
        self.help_return_anchor = self.anchor;
        self.help_scroll = 0;
        self.help_h_offset = 0;
        self.help_g_pending = false;
        self.clamp_help_scroll();
        self.clamp_help_h_offset();
        self.help_visible = true;
    }

    /// 關閉按鍵綁定一覽並回到原游標與原模式（`Esc`/`?`/`q` 共用）。
    ///
    /// 唯讀還原：游標與錨點寫回開啟前快照（期間本就不改，兜底），
    /// 不改活頁簿、工作表與未存檔旗標，永不離開主迴圈。
    pub fn close_help(&mut self) {
        if !self.help_visible {
            return;
        }
        self.help_visible = false;
        self.help_g_pending = false;
        self.cursor_row = self.help_return_cursor.0;
        self.cursor_col = self.help_return_cursor.1;
        self.anchor = self.help_return_anchor;
        self.mode = self.help_return_mode;
    }

    /// 一覽最大捲動偏移（總行 - 可見，飽和 0，#23）。
    fn help_max_scroll(&self) -> usize {
        crate::ui::help_max_scroll(self.help_vis_lines.max(1))
    }

    /// 一覽偏移夾取於合法範圍（縮放後重夾取，永不 panic，#23）。
    fn clamp_help_scroll(&mut self) {
        let max = self.help_max_scroll();
        if self.help_scroll > max {
            self.help_scroll = max;
        }
    }

    /// 一覽逐列捲動（`delta` 正下負上，夾取不 panic；不改簿/游標/選取，#23）。
    pub fn scroll_help(&mut self, delta: isize) {
        let max = self.help_max_scroll();
        self.help_scroll = stepped_offset(self.help_scroll, delta, max);
    }

    /// 一覽半頁捲動（步長 `可見/2` 至少 1，`dir` 正下負上，#23）。
    pub fn scroll_help_half(&mut self, dir: isize) {
        self.scroll_help(half_page_step(self.help_vis_lines) * dir.signum());
    }

    /// 一覽垂直跳到頂端或底端（`gg`／`G`；#199；夾取不 panic）。
    pub fn scroll_help_edge(&mut self, bottom: bool) {
        self.help_scroll = if bottom { self.help_max_scroll() } else { 0 };
    }

    /// 一覽文字視窗水平捲動（`delta` 正右負左，夾在 `0..=上限`；#199）。
    ///
    /// 上限 0（全部內容放得下）時偏移不變，`h/l` 因此不作用。
    pub fn scroll_help_h(&mut self, delta: isize) {
        let max = self.help_max_h_offset();
        self.help_h_offset = stepped_offset(self.help_h_offset, delta, max);
    }

    /// 一覽水平偏移上限（依上次畫幀的框內寬推導；#199）。
    fn help_max_h_offset(&self) -> usize {
        crate::ui::help_max_h_offset(self.help_vis_cols)
    }

    /// 一覽水平偏移夾取於合法範圍（縮放後重夾取，永不 panic；#199）。
    fn clamp_help_h_offset(&mut self) {
        let max = self.help_max_h_offset();
        if self.help_h_offset > max {
            self.help_h_offset = max;
        }
    }

    /// 是否可開公式速查：Normal／Visual／Insert 皆可；`?` 一覽開著或
    /// 命令列／搜尋輸入時不可（#85）。
    fn can_open_cheat_sheet(&self) -> bool {
        !self.help_visible && !self.mode.is_cmd_input()
    }

    /// 開啟公式速查（#85 全螢幕唯讀覆蓋）。
    ///
    /// 只動自己的可見旗標與捲動偏移：模式、游標、錨點與編輯器原樣，
    /// 關閉後結構性返回；捲動由頂開始。與 [`open_help`] 一致，開覆蓋
    /// 的呼叫端先清待定（`3` 位數與 `g`/`r`/`c` 前綴都不得穿過覆蓋，#134）。
    pub fn open_cheat_sheet(&mut self) {
        if self.cheat_sheet_visible || !self.can_open_cheat_sheet() {
            return;
        }
        self.cheat_sheet_scroll = 0;
        self.clamp_cheat_sheet_scroll();
        self.cheat_sheet_visible = true;
    }

    /// 關閉公式速查（`Esc`／`q`／`F1` 共用）：只清可見旗標；模式、游標、
    /// 錨點與編輯器不動，Insert 開的仍留在 Insert。
    pub fn close_cheat_sheet(&mut self) {
        self.cheat_sheet_visible = false;
    }

    /// 公式速查最大捲動偏移（總行 - 可見，飽和 0，#85）。
    fn cheat_sheet_max_scroll(&self) -> usize {
        crate::ui::overlay_max_scroll(
            formula::cheat_sheet_lines().len(),
            self.cheat_sheet_vis_lines.max(1),
        )
    }

    /// 公式速查偏移夾取於合法範圍（縮放後重夾取，永不 panic，#85）。
    fn clamp_cheat_sheet_scroll(&mut self) {
        let max = self.cheat_sheet_max_scroll();
        if self.cheat_sheet_scroll > max {
            self.cheat_sheet_scroll = max;
        }
    }

    /// 公式速查逐列捲動（`delta` 正下負上，夾取不 panic；不改簿/游標/選取）。
    pub fn scroll_cheat_sheet(&mut self, delta: isize) {
        let max = self.cheat_sheet_max_scroll();
        self.cheat_sheet_scroll = stepped_offset(self.cheat_sheet_scroll, delta, max);
    }

    /// 公式速查半頁捲動（步長 `可見/2` 至少 1，`dir` 正下負上）。
    pub fn scroll_cheat_sheet_half(&mut self, dir: isize) {
        self.scroll_cheat_sheet(half_page_step(self.cheat_sheet_vis_lines) * dir.signum());
    }

    /// 公式速查開著時的按鍵（#85）：只認關閉鍵（`Esc`／`q`／`F1`）與捲動鍵
    /// （`j`／`k`／方向鍵／`Ctrl-D`／`Ctrl-U`／`PageDown`／`PageUp`）；其餘
    /// （含貼上）一律忽略，不離開、不改模式／游標／錨點／編輯器。
    ///
    /// #81 review：spec 只列小寫輸入，`Q`／`J`／`K` 與帶 Shift 的 `Ctrl-D/U`
    /// 不認（`?` 一覽的大小寫語義是它自己的契約，不套用到速查）。
    fn handle_cheat_sheet_key(&mut self, code: KeyCode, mods: KeyModifiers) {
        let ctrl = mods.contains(KeyModifiers::CONTROL);
        let alt = mods.contains(KeyModifiers::ALT);
        let shift = mods.contains(KeyModifiers::SHIFT);
        let no_ctrl_alt = !ctrl && !alt;
        let plain = no_ctrl_alt && !shift;
        if plain && matches!(code, KeyCode::Esc | KeyCode::F(1)) {
            self.close_cheat_sheet();
            return;
        }
        if plain && matches!(code, KeyCode::Char('q')) {
            self.close_cheat_sheet();
            return;
        }
        // 逐列捲動（Vim 開關無關；只認小寫）。
        if plain && matches!(code, KeyCode::Char('j')) {
            self.scroll_cheat_sheet(1);
            return;
        }
        if plain && matches!(code, KeyCode::Char('k')) {
            self.scroll_cheat_sheet(-1);
            return;
        }
        if no_ctrl_alt && matches!(code, KeyCode::Down) {
            self.scroll_cheat_sheet(1);
            return;
        }
        if no_ctrl_alt && matches!(code, KeyCode::Up) {
            self.scroll_cheat_sheet(-1);
            return;
        }
        // 半頁翻頁（`Ctrl-D/U` 與 `PageDown/PageUp`；只認 Ctrl+小寫）。
        if ctrl && !alt && !shift && matches!(code, KeyCode::Char('d')) {
            self.scroll_cheat_sheet_half(1);
            return;
        }
        if ctrl && !alt && !shift && matches!(code, KeyCode::Char('u')) {
            self.scroll_cheat_sheet_half(-1);
            return;
        }
        if no_ctrl_alt && matches!(code, KeyCode::PageDown) {
            self.scroll_cheat_sheet_half(1);
            return;
        }
        if no_ctrl_alt && matches!(code, KeyCode::PageUp) {
            self.scroll_cheat_sheet_half(-1);
        }
    }

    /// 開啟書籤清單覆蓋（`:marks`；#195 全螢幕覆蓋、#196 可導覽）。
    ///
    /// 每次開啟都落在字母序第一個書籤、視窗由頂開始；空清單沒有游標。
    pub fn open_marks(&mut self) {
        if self.marks_visible {
            return;
        }
        self.marks_cursor = (!self.marks.is_empty()).then_some(0);
        self.marks_scroll = 0;
        self.marks_visible = true;
        self.clamp_marks_scroll();
    }

    /// 關閉書籤清單覆蓋（`Esc`／`q`／`Enter` 共用）：游標與捲動都消失，
    /// 模式與格游標不動（#195／#196）。
    pub fn close_marks(&mut self) {
        self.marks_visible = false;
        self.marks_cursor = None;
        self.marks_scroll = 0;
    }

    /// 書籤清單內容（依字母序 `a  Sheet2!C5`；空清單一行 `沒有書籤`；#195）。
    ///
    /// 清單列只回答「在哪」（ADR-0044 §7）；格顯示文字由
    /// [`Self::marks_preview_text`] 提供給清單游標所指的那一列（ADR-0045）。
    /// `app` 擁有 `Sheet!A1` 文案，`ui` 只排版與上色。
    fn marks_lines(&self) -> Vec<String> {
        let lines: Vec<String> = self
            .marks
            .iter()
            .map(|(letter, target)| format!("{letter}  {}", mark_label(target)))
            .collect();
        if lines.is_empty() {
            vec!["沒有書籤".to_string()]
        } else {
            lines
        }
    }

    /// 狀態列位址尾的書籤指示（`◆a`／`◆ab`；沒有則空字串；#195）。
    ///
    /// 只比對目前游標格；字母依字母序，同一格可多個。
    fn marks_here(&self) -> String {
        let Some(sheet) = self.workbook().sheets.get(self.sheet()) else {
            return String::new();
        };
        let letters = self
            .marks
            .letters_at(&sheet.name, self.cursor_row, self.cursor_col);
        if letters.is_empty() {
            String::new()
        } else {
            format!("◆{letters}")
        }
    }

    /// 書籤清單游標所指書籤的預覽文字（不含 `預覽：` 標籤；#196）。
    ///
    /// 每幀由活頁簿現況推導、不快取：一般格顯示值、公式格附原文、空值寫
    /// `（空白）`、錯誤與布林照值原樣；合併覆蓋格解析錨點；目標表不存在
    /// 回防禦文字（跳轉路徑另行清除該書籤）。`ui` 只標籤、換行與截斷。
    fn marks_preview_text(&self) -> Option<String> {
        let index = self.marks_cursor?;
        let (_, target) = self.marks.nth(index)?;
        Some(self.mark_preview(target))
    }

    /// 單一書籤目標的預覽文字（[`Self::marks_preview_text`] 的規則實作）。
    fn mark_preview(&self, target: &MarkTarget) -> String {
        let Some(index) = self.workbook().sheet_index(&target.sheet_name) else {
            return "（工作表不存在）".to_string();
        };
        let sheet = &self.workbook().sheets[index];
        // 合併覆蓋格顯示錨點文字，與 `move_cursor_to` 跳轉時的吸附一致。
        let (row, col) = sheet
            .merge_at(target.row, target.col)
            .map(|merge| merge.anchor())
            .unwrap_or((target.row, target.col));
        let cell = sheet.get(row, col);
        if cell.is_formula() {
            let raw = cell
                .formula
                .as_ref()
                .map(|formula| formula.as_str())
                .unwrap_or_default();
            let value = cell.value.to_string();
            let value = if value.is_empty() {
                "（空白）".to_string()
            } else {
                value
            };
            format!("{raw} → {value}")
        } else {
            // 一般格的顯示文字只有一個定義：與 grid 共用 [`crate::ui::cell_text`]。
            let text = crate::ui::cell_text(&cell);
            if text.is_empty() {
                "（空白）".to_string()
            } else {
                text
            }
        }
    }

    /// 書籤清單最大捲動偏移（總行 - 可見，飽和 0；#195）。
    fn marks_max_scroll(&self) -> usize {
        crate::ui::overlay_max_scroll(self.marks_lines().len(), self.marks_vis_lines.max(1))
    }

    /// 書籤清單偏移夾取於合法範圍（縮放後重夾取，永不 panic；#195）。
    fn clamp_marks_scroll(&mut self) {
        let max = self.marks_max_scroll();
        if self.marks_scroll > max {
            self.marks_scroll = max;
        }
    }

    /// 移動書籤清單游標（`delta` 正下負上，兩端夾取不繞回；#196）。
    ///
    /// 這是清單唯一的前後移動入口：按鍵、半頁與滾輪都走這裡；捲動偏移只由
    /// 移動後的 reveal 推導，不另外操作。空清單沒有游標，原樣返回。
    pub fn move_marks_cursor(&mut self, delta: isize) {
        let Some(cursor) = self.marks_cursor else {
            return;
        };
        let last = self.marks.len().saturating_sub(1);
        self.marks_cursor = Some(stepped_offset(cursor, delta, last));
        self.reveal_marks_cursor();
    }

    /// 書籤清單半頁移動（步長 `可見/2` 至少 1，`dir` 正下負上；#196）。
    pub fn move_marks_cursor_half(&mut self, dir: isize) {
        self.move_marks_cursor(half_page_step(self.marks_vis_lines) * dir.signum());
    }

    /// 把捲動偏移收到「游標保持可見」的最小值（游標之上或之下才動；#196）。
    fn reveal_marks_cursor(&mut self) {
        let Some(cursor) = self.marks_cursor else {
            return;
        };
        let visible = self.marks_vis_lines.max(1);
        if cursor < self.marks_scroll {
            self.marks_scroll = cursor;
        } else if cursor >= self.marks_scroll.saturating_add(visible) {
            self.marks_scroll = cursor + 1 - visible;
        }
        self.clamp_marks_scroll();
    }

    /// `Enter`：先關清單再跳回游標所指書籤（#196）。
    ///
    /// 先關是必要的：跨表的「工作表 X」與未設定書籤的錯誤都寫進狀態列，
    /// 覆蓋開著時整個狀態列被蓋掉。空清單不跳、不關、不報錯；跳轉完全重用
    /// `'{a-z}` 的語義（不提交、不進 undo、不影響未存檔）。
    fn activate_marks(&mut self) {
        let Some(cursor) = self.marks_cursor else {
            return;
        };
        // 游標應永遠指向存在的書籤（清單開著時書籤不會變）；真的不一致時
        // 收掉清單，不留下沒有預覽的卡住覆蓋。
        let Some((letter, _)) = self.marks.nth(cursor) else {
            self.close_marks();
            return;
        };
        self.close_marks();
        self.jump_to_mark(letter);
    }

    /// 書籤清單開著時的按鍵（#195）：只認關閉鍵（`Esc`／`q`）、跳轉鍵
    /// （`Enter`）與移動鍵（`j`／`k`／方向鍵／`Ctrl-D`／`Ctrl-U`／
    /// `PageDown`／`PageUp`），其餘一律忽略，不離開、不改游標／模式／選取。
    fn handle_marks_key(&mut self, code: KeyCode, mods: KeyModifiers) {
        let ctrl = mods.contains(KeyModifiers::CONTROL);
        let alt = mods.contains(KeyModifiers::ALT);
        let no_ctrl_alt = !ctrl && !alt;
        if no_ctrl_alt && matches!(code, KeyCode::Esc) {
            self.close_marks();
            return;
        }
        if no_ctrl_alt && matches!(code, KeyCode::Char('q') | KeyCode::Char('Q')) {
            self.close_marks();
            return;
        }
        if no_ctrl_alt && matches!(code, KeyCode::Enter) {
            self.activate_marks();
            return;
        }
        if no_ctrl_alt && matches!(code, KeyCode::Char('j') | KeyCode::Char('J')) {
            self.move_marks_cursor(1);
            return;
        }
        if no_ctrl_alt && matches!(code, KeyCode::Char('k') | KeyCode::Char('K')) {
            self.move_marks_cursor(-1);
            return;
        }
        if no_ctrl_alt && matches!(code, KeyCode::Down) {
            self.move_marks_cursor(1);
            return;
        }
        if no_ctrl_alt && matches!(code, KeyCode::Up) {
            self.move_marks_cursor(-1);
            return;
        }
        if ctrl && !alt && matches!(code, KeyCode::Char('d') | KeyCode::Char('D')) {
            self.move_marks_cursor_half(1);
            return;
        }
        if ctrl && !alt && matches!(code, KeyCode::Char('u') | KeyCode::Char('U')) {
            self.move_marks_cursor_half(-1);
            return;
        }
        if no_ctrl_alt && matches!(code, KeyCode::PageDown) {
            self.move_marks_cursor_half(1);
            return;
        }
        if no_ctrl_alt && matches!(code, KeyCode::PageUp) {
            self.move_marks_cursor_half(-1);
        }
    }

    /// 切換 Vim 開關（`Ctrl-Alt-O` / `:set vim on|off` 共用）。
    ///
    /// 關閉時若在 Visual 則退回 Normal（無 modal 不留選取）。
    pub fn toggle_vim(&mut self) {
        self.set_vim(!self.vim_enabled);
    }

    /// 設定 Vim 開關（冪等；狀態列明示開/關）。
    pub fn set_vim(&mut self, enabled: bool) {
        self.vim_enabled = enabled;
        if !enabled && self.mode == Mode::Visual {
            self.exit_visual();
        }
        self.set_status(
            if enabled {
                "Vim 已開啟"
            } else {
                "Vim 已關閉"
            }
            .to_string(),
        );
    }

    /// 設定滑鼠擷取期望狀態（冪等；狀態列明示開／關）。
    ///
    /// 只改期望值，終端機實際擷取由 `main` 在下一輪讀事件前對帳（#104）。
    pub fn set_mouse(&mut self, enabled: bool) {
        self.mouse_enabled = enabled;
        self.set_status(
            if enabled {
                "滑鼠已開啟"
            } else {
                "滑鼠已關閉"
            }
            .to_string(),
        );
    }

    /// 啟動時終端機滑鼠擷取失敗：照常運作，狀態列留一則警告（`main` 呼叫，#104）。
    pub fn warn_mouse_capture_failed(&mut self, detail: &str) {
        append_log_line(&format!("WARN 滑鼠擷取失敗：{detail}"));
        self.set_status(format!("滑鼠擷取失敗，鍵盤仍可用：{detail}"));
    }

    /// 切換全域自動換行（`W`，#34 骨架：只翻旗標加狀態列訊息）。
    ///
    /// 不動活頁簿、工作表、格游標、選取錨點與未存檔旗標，不入復原棧；
    /// 清空 `g/r/c` 與數字待定（渲染仍走溢出顯示，本張只以狀態列驗證）。
    pub fn toggle_wrap(&mut self) {
        self.wrap_enabled = !self.wrap_enabled;
        self.set_status(
            if self.wrap_enabled {
                "自動換行已開啟"
            } else {
                "自動換行已關閉"
            }
            .to_string(),
        );
    }

    /// 依選取範圍取剪貼簿（#172）：選取正好是一個合併區域時只帶錨點 1×1，
    /// 讓之後的 Normal 貼上只放標題，而不是標題加一整排空白；其餘照選取
    /// 矩形複製，覆蓋格在模型不變量下本來就是空的。
    ///
    /// 回傳剪貼簿與「選取碰到合併」旗標；後者只供狀態列的「不含合併」尾註
    /// （剪貼簿本身不含任何合併資料）。
    fn copy_bounds(
        &self,
        top: usize,
        left: usize,
        bottom: usize,
        right: usize,
    ) -> (Clipboard, bool) {
        let sheet = &self.workbook().sheets[self.sheet()];
        let bounds = MergeRect::new(top, left, bottom, right);
        let intersects = sheet.merges().iter().any(|merge| merge.intersects(&bounds));
        let (top, left, bottom, right) = match sheet.merges().iter().find(|merge| **merge == bounds)
        {
            Some(merge) => (merge.top, merge.left, merge.top, merge.left),
            None => (top, left, bottom, right),
        };
        (sheet.copy_range(top, left, bottom, right), intersects)
    }

    /// `y` 複製：範圍（Visual）或單格（Normal）進內部剪貼簿，後復位為 Normal。
    ///
    /// 合併區域只複製錨點值（ADR-0038 §5）：選取正好是一個區域時剪貼簿是
    /// 錨點 1×1，其餘是完整矩形、覆蓋格為空；狀態列註明不含合併結構（#172）。
    pub fn yank(&mut self) {
        let (t, l, b, r) = self.selection_footprint().bounds();
        let (clip, intersects_merge) = self.copy_bounds(t, l, b, r);
        let (rows, cols) = (clip.rows, clip.cols);
        self.clipboard = Some(clip);
        self.set_status(format!(
            "已複製 {rows}x{cols}{}",
            merge_clip_note(intersects_merge)
        ));
        // 複製後復位（錨點/模式無殘留，游標停留作用格）。
        self.exit_visual();
        self.mode = Mode::Normal;
    }

    /// `d` 剪下：複製後清空來源，後復位；成功才更新重複暫存器。
    ///
    /// 合併區域的錨點被清空、區域本身保留（ADR-0038 §5）；剪貼簿幾何與
    /// [`AppState::yank`] 相同，重播也以同一組尺寸清同一塊（#172）。
    pub fn cut(&mut self) -> Commit {
        let (t, l, b, r) = self.selection_footprint().bounds();
        let (clip, intersects_merge) = self.copy_bounds(t, l, b, r);
        let (rows, cols) = (clip.rows, clip.cols);
        let committed = self.cut_with(t, l, b, r, clip, intersects_merge);
        self.remember(Repeat::Cut { rows, cols }, committed);
        committed
    }

    /// 剪下指定範圍（游標不動；Visual 收尾共用）。
    ///
    /// 重播剪下（[`AppState::repeat_cut`]）也走這裡：範圍由當前格與上次
    /// 選取尺寸算出，游標停在左上，不經 Visual 錨點。
    fn cut_range(&mut self, t: usize, l: usize, b: usize, r: usize) -> Commit {
        let (clip, intersects_merge) = self.copy_bounds(t, l, b, r);
        self.cut_with(t, l, b, r, clip, intersects_merge)
    }

    /// 剪下的提交本體：清空矩形（合併只清錨點、區域保留），成功才換剪貼簿。
    fn cut_with(
        &mut self,
        t: usize,
        l: usize,
        b: usize,
        r: usize,
        clip: Clipboard,
        intersects_merge: bool,
    ) -> Commit {
        let (rows, cols) = (clip.rows, clip.cols);
        let sheet = self.sheet();
        let committed = self.commit(format!("剪下 {rows}x{cols}"), move |state| {
            state.document.workbook_mut().sheets[sheet].clear_range(t, l, b, r);
            state.set_status(format!(
                "已剪下 {rows}x{cols}{}",
                merge_clip_note(intersects_merge)
            ));
            state.exit_visual();
            state.mode = Mode::Normal;
            Ok(())
        });
        // 空剪下是 no-op：不覆寫剪貼簿（no-op 不應有副作用；#86 review）。
        if committed.pushed {
            self.clipboard = Some(clip);
        }
        committed
    }

    /// 合併選取（Visual `M`／`:merge` 共用；#170）。
    ///
    /// 選取矩形先由 model 擴張吸收所有相交區域，再驗證單格／同一區（no-op）、
    /// 全簿面積上限，通過才清覆蓋格並加入。成功時游標落在新錨點、退出
    /// Visual，狀態列揭露範圍與清除格數；失敗（含超過上限）由提交接縫還原
    /// 並報錯，不寫入、不入歷史（ADR-0038 §3）。
    fn merge_bounds(&mut self, bounds: (usize, usize, usize, usize)) -> Commit {
        let rect = MergeRect::new(bounds.0, bounds.1, bounds.2, bounds.3);
        self.commit("合併", move |state| {
            let sheet = state.sheet();
            match state.document.workbook_mut().merge_selection(sheet, rect) {
                Ok(Some(applied)) => {
                    (state.cursor_row, state.cursor_col) = applied.rect.anchor();
                    state.exit_visual();
                    state.set_status(merge_status(applied));
                    Ok(())
                }
                // 單格或已是同一區域：no-op，不寫狀態、不推歷史。
                Ok(None) => Ok(()),
                Err(error) => Err(error.to_string()),
            }
        })
    }

    /// 取消合併（Normal `M`／`:unmerge` 與 Visual `:unmerge` 共用；#170）。
    ///
    /// 單格用所在區域、矩形用所有相交區域；只移除區域，錨點內容保留。成功
    /// 時游標落在第一個被移除區域的錨點並退出 Visual。沒有區域時不寫入、
    /// 不入歷史，只揭露沒有合併。
    fn unmerge_bounds(&mut self, bounds: (usize, usize, usize, usize)) -> Commit {
        let rect = MergeRect::new(bounds.0, bounds.1, bounds.2, bounds.3);
        self.commit("取消合併", move |state| {
            let sheet = state.sheet();
            let removed = match state.document.workbook_mut().sheets.get_mut(sheet) {
                Some(worksheet) if rect.top == rect.bottom && rect.left == rect.right => worksheet
                    .unmerge_at(rect.top, rect.left)
                    .into_iter()
                    .collect::<Vec<_>>(),
                Some(worksheet) => worksheet.unmerge_intersecting(rect),
                None => Vec::new(),
            };
            if removed.is_empty() {
                let message = if rect.top == rect.bottom && rect.left == rect.right {
                    "此格沒有合併"
                } else {
                    "此範圍沒有合併"
                };
                state.set_status(message.to_string());
                return Ok(());
            }
            (state.cursor_row, state.cursor_col) = removed[0].anchor();
            state.exit_visual();
            state.set_status(unmerge_status(&removed));
            Ok(())
        })
    }

    /// `:freeze`／`:freeze off`（#198）：以格游標為分割點凍結列與欄。
    ///
    /// 分割點取吸附後的游標（覆蓋格回錨點；不動選取、不需要新按鍵）。游標在
    /// A1 時拒絕——那等於沒凍結；分割線會切開既有合併區域時也拒絕並指出該
    /// 區域。凍結是每張工作表各自的檢視狀態：一次提交、可 `u` 還原、不進
    /// 檔案內容。
    fn exec_freeze(&mut self, rest: &str) {
        let sheet = self.sheet();
        match rest {
            "" => {
                let (rows, cols) = self.snap_position(self.cursor_row, self.cursor_col);
                if rows == 0 && cols == 0 {
                    self.report_error("游標在 A1 時不能凍結".to_string());
                    return;
                }
                let frozen = FrozenPanes::new(rows, cols);
                let message = frozen_status(frozen);
                // 跨線合併由 `model` 拒絕（[`crate::model::ModelError::FreezeCut`]），
                // 提交接縫還原快照並把區域顯示在狀態列。
                self.commit("凍結窗格", move |state| {
                    state.document.workbook_mut().sheets[sheet]
                        .set_frozen(frozen)
                        .map_err(|error| error.to_string())?;
                    state.set_status(message);
                    Ok(())
                });
            }
            "off" => {
                self.commit("取消凍結", move |state| {
                    state.document.workbook_mut().sheets[sheet]
                        .set_frozen(FrozenPanes::NONE)
                        .map_err(|error| error.to_string())?;
                    state.set_status("已取消凍結".to_string());
                    Ok(())
                });
            }
            _ => self.report_error("用法：:freeze | :freeze off".to_string()),
        }
    }

    /// `:bg` 的七個預設色名與 RGB（#200；語形不變，顏色可調）。
    const FILL_COLORS: [(&'static str, u32); 7] = [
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
    const FONT_COLORS: [(&'static str, u32); 9] = [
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
    /// 回傳 `Ok(None)` 代表清除。色名表由呼叫端提供（`:bg` 與 `:fg` 各自一組）；
    /// 錯誤句子共用，由呼叫端送上狀態列：`#` 起頭或看起來是十六進位但長度
    /// 不對時說格式，其餘一律是未知色名。
    fn parse_colour_spec(spec: &str, palette: &[(&str, u32)]) -> Result<Option<u32>, String> {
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
            return Err("顏色要 #RRGGBB".to_string());
        }
        Err(format!("未知顏色：{spec}"))
    }

    /// 解析 `:bg` 的顏色規格（#200）：色名、`#RRGGBB` 或 `none`。
    fn parse_fill_spec(spec: &str) -> Result<Option<Fill>, String> {
        Self::parse_colour_spec(spec, &Self::FILL_COLORS).map(|rgb| rgb.map(Fill::from_rgb))
    }

    /// 解析 `:fg` 的顏色規格（#201）：色名、`#RRGGBB` 或 `none`。
    fn parse_font_spec(spec: &str) -> Result<Option<FontColour>, String> {
        Self::parse_colour_spec(spec, &Self::FONT_COLORS).map(|rgb| rgb.map(FontColour::from_rgb))
    }

    /// 命令列 `:bg <spec>`：把選取足跡塗上填色，`none` 清除（#200、ADR-0048）。
    ///
    /// 目標是 `bounds`（`:bg`／`:fg` 從 Visual 進入時的命令列快照），沒有快照
    /// 時用 [`AppState::selection_footprint`]：視覺選取或游標格，兩者都已併入
    /// 相交的合併區域。合併的覆蓋格略過，因此合併區域只由錨點上色。`spec`
    /// 為 `None` 時只報告游標格目前的樣式，不改動。`record` 讓 `.` 重播不
    /// 重新記錄（ADR-0017）。
    ///
    /// 失敗（未知顏色、格式錯、目標全為覆蓋格）在提交接縫之前返回：不動
    /// 任何格、不入歷史、不動選取。
    fn exec_bg(&mut self, spec: Option<&str>, bounds: Option<MergeRect>, record: bool) {
        self.exec_style(StyleKind::Fill, spec, bounds, record);
    }

    /// 命令列 `:fg <spec>`：把選取足跡設上字色，`none` 回自動前景（#201）。
    ///
    /// 目標、覆蓋格與失敗規則與 `:bg` 相同；字色規格另有九色色名表。
    fn exec_fg(&mut self, spec: Option<&str>, bounds: Option<MergeRect>, record: bool) {
        self.exec_style(StyleKind::Font, spec, bounds, record);
    }

    /// `:bg`／`:fg` 共用的套用路徑：解析、求目標、提交與重播（#200、#201）。
    fn exec_style(
        &mut self,
        kind: StyleKind,
        spec: Option<&str>,
        bounds: Option<MergeRect>,
        record: bool,
    ) {
        let Some(spec) = spec else {
            self.report_cursor_style(kind);
            return;
        };
        let colour = match kind.parse(spec) {
            Ok(colour) => colour,
            Err(message) => {
                self.report_error(message);
                return;
            }
        };
        let (top, left, bottom, right) = match bounds {
            Some(bounds) => (bounds.top, bounds.left, bounds.bottom, bounds.right),
            None => self.selection_footprint().bounds(),
        };
        let a1 = if top == bottom && left == right {
            Address::new(self.sheet(), top, left).to_a1()
        } else {
            MergeRect::new(top, left, bottom, right).to_a1()
        };
        let targets: Vec<(usize, usize)> = {
            let sheet = &self.workbook().sheets[self.sheet()];
            match colour {
                // 設定要逐格寫入整個矩形；覆蓋格沒有自己的內容，合併區域由
                // 錨點上色。
                Some(_) => (top..=bottom)
                    .flat_map(|row| (left..=right).map(move |col| (row, col)))
                    .filter(|&(row, col)| !sheet.is_covered(row, col))
                    .collect(),
                // 清除只走稀疏格：成本與有樣式的格數成正比，不隨選取面積展開。
                None => sheet
                    .cells_in(top, left, bottom, right)
                    .filter(|((row, col), cell)| kind.has(cell) && !sheet.is_covered(*row, *col))
                    .map(|(position, _)| position)
                    .collect(),
            }
        };
        if targets.is_empty() {
            // 覆蓋格沒有自己的內容。正常路徑的足跡會把相交的合併區域整區併入
            // （含錨點），所以這裡只是防禦性判定：真的整塊都在覆蓋格裡時，
            // 設定沒有目標可上色；清除則本來就是 no-op。ADR-0049 §2：只有
            // 「設定」在目標全為覆蓋格時是錯誤，清除且沒有樣式可清是成功。
            if colour.is_some() {
                self.report_error(format!("{}目標都是合併覆蓋格", kind.noun()));
            } else {
                // 沒有樣式可清：成功但不提交、不入歷史；`.` 仍可重播這個清除
                // 命令。
                self.exit_visual();
                self.mode = Mode::Normal;
                self.set_status(kind.cleared_status(&a1));
                self.remember_repeat(kind.repeat(spec), record);
            }
            return;
        }
        let sheet = self.sheet();
        let status = match colour {
            Some(_) => kind.set_status(&a1),
            None => kind.cleared_status(&a1),
        };
        self.commit(kind.noun(), move |state| {
            for (row, col) in targets {
                let mut cell = state.workbook().sheets[sheet].get(row, col);
                kind.apply(&mut cell, colour);
                state.document.workbook_mut().sheets[sheet]
                    .set(row, col, cell)
                    .map_err(|error| error.to_string())?;
            }
            state.exit_visual();
            state.mode = Mode::Normal;
            state.set_status(status);
            Ok(())
        });
        // #200／#201：成功即記重播，no-op（目標已是同色）也算——否則 `.` 會
        // 重播更早的另一個動作。ADR-0017 的「重播命令，不重播效果」不變。
        self.remember_repeat(kind.repeat(spec), record);
    }

    /// 記下（或跳過）一次成功的樣式重播（#200、#201）。
    ///
    /// 一般的 [`AppState::remember`] 只在推了歷史時記錄；填色與字色的 no-op
    /// 仍是成功命令，spec 要求成功後記重播，所以這裡不看 `commit.pushed`。
    /// `record` 為 `false` 的是 `.` 自己的重播路徑。
    fn remember_repeat(&mut self, repeat: Repeat, record: bool) {
        if record {
            self.repeat = Some(repeat);
        }
    }

    /// 裸 `:bg`／`:fg`：報告游標格目前的樣式（#200、#201）。
    ///
    /// 游標在有樣式的合併區域裡時報錨點的樣式，因為畫面整區顯示的就是錨點
    /// 的樣式。
    fn report_cursor_style(&mut self, kind: StyleKind) {
        let (row, col) = (self.cursor_row, self.cursor_col);
        let cell = {
            let sheet = &self.workbook().sheets[self.sheet()];
            match sheet.merge_at(row, col) {
                Some(merge) => sheet.get(merge.top, merge.left),
                None => sheet.get(row, col),
            }
        };
        let addr = Address::new(self.sheet(), row, col).to_a1();
        self.set_status(format!("{addr}：{}", kind.describe(&cell)));
    }

    /// 命令列 `:merge`：Visual（命令輸入前的選取）才合併；Normal 拒絕（#170）。
    fn exec_merge(&mut self, bounds: Option<MergeRect>) {
        let Some(bounds) = bounds else {
            self.report_error("選取單格不能合併".to_string());
            return;
        };
        let (rows, cols) = (
            bounds.bottom - bounds.top + 1,
            bounds.right - bounds.left + 1,
        );
        let commit = self.merge_bounds((bounds.top, bounds.left, bounds.bottom, bounds.right));
        self.remember(Repeat::Merge { rows, cols }, commit);
    }

    /// 命令列 `:unmerge`：Visual 移除所有相交區域，Normal 移除所在區域（#170）。
    fn exec_unmerge(&mut self, bounds: Option<MergeRect>) {
        let (top, left, bottom, right) = bounds.map_or(
            (
                self.cursor_row,
                self.cursor_col,
                self.cursor_row,
                self.cursor_col,
            ),
            |bounds| (bounds.top, bounds.left, bounds.bottom, bounds.right),
        );
        let (rows, cols) = (bottom - top + 1, right - left + 1);
        let commit = self.unmerge_bounds((top, left, bottom, right));
        self.remember(Repeat::Unmerge { rows, cols }, commit);
    }

    /// 規劃一次貼上（`p`／`P` 與 `.` 共用；ADR-0021）：取一次剪貼簿、依
    /// 逐軸尺寸規則算出目標區域。
    ///
    /// `size` 為目標區域的 `(rows, cols)`：Visual 是正規化選取、`.` 是記錄
    /// 的區域尺寸；`None` 表示 Normal `p`，區域就是剪貼簿本身。該軸區域
    /// `>=` 剪貼簿時必須整除、沿軸重複 `軸長 / 剪貼簿軸長` 塊；較小時只貼
    /// 一塊並擴張到剪貼簿尺寸。兩軸獨立，所以 2x2 剪貼簿貼進 1x4 選取會
    /// 寫出 2x4。回傳區域與唯一的剪貼簿 clone，交給
    /// [`AppState::paste_area`] 執行。
    ///
    /// 空剪貼簿在此提示並退選取；不成倍數在此報錯（保留 Visual）：兩者都在
    /// 提交接縫之前返回，不寫入、不入歷史。
    fn paste_region(
        &mut self,
        top: usize,
        left: usize,
        size: Option<(usize, usize)>,
    ) -> Option<(PasteRegion, Clipboard)> {
        let Some(clip) = self.clipboard.clone().filter(|clip| !clip.is_empty()) else {
            self.report_error("剪貼簿為空".to_string());
            self.exit_visual();
            self.mode = Mode::Normal;
            return None;
        };
        let (rows, cols) = size.unwrap_or((clip.rows, clip.cols));
        let (Some(blocks_down), Some(blocks_across)) =
            (axis_blocks(rows, clip.rows), axis_blocks(cols, clip.cols))
        else {
            // 不整除：提交接縫之前返回，不寫入、不入歷史、不動未存檔；
            // 保留 Visual 讓使用者調整選取（ADR-0021）。
            //
            // 措辭跟著有沒有選取：Visual `p` 有選取矩形，說「選取」；Normal
            // `p` 與 `.` 重播都沒有選取，說「區域」（重播不重新框選）。
            let target = if self.mode == Mode::Visual {
                "選取"
            } else {
                "區域"
            };
            self.report_error(format!(
                "{target} {rows}x{cols} 與剪貼簿 {}x{} 不成倍數",
                clip.rows, clip.cols
            ));
            return None;
        };
        let covered_target = {
            let sheet = &self.workbook().sheets[self.sheet()];
            // 實際貼上矩形是「塊數 × 剪貼簿尺寸」，不是選取本身：選取較小
            // 時沿該軸擴張到整塊（ADR-0021），擴張後才可能碰到覆蓋格。
            let target_rows = blocks_down.saturating_mul(clip.rows);
            let target_cols = blocks_across.saturating_mul(clip.cols);
            // 夾到 grid：覆蓋格必在界內，超界部分不可能含覆蓋格。
            let bottom = top
                .saturating_add(target_rows.saturating_sub(1))
                .min(MAX_ROWS - 1);
            let right = left
                .saturating_add(target_cols.saturating_sub(1))
                .min(MAX_COLS - 1);
            sheet
                .first_covered_cell_in(top, left, bottom, right)
                .is_some()
        };
        if covered_target {
            // 覆蓋格永不寫入：整次貼上在提交接縫之前拒絕，不寫入、不入歷史、
            // 不動剪貼簿；目標正好是錨點格（矩形只有它）時不會走到這裡（#172）。
            self.report_error("目標含合併區域；先取消合併".to_string());
            return None;
        }
        Some((
            PasteRegion {
                top,
                left,
                rows,
                cols,
                blocks_down,
                blocks_across,
            },
            clip,
        ))
    }

    /// `p` 貼上：Normal 以格游標為左上貼整塊剪貼簿；Visual 以正規化選取
    /// 為貼上區域，依逐軸尺寸規則重複或擴張（ADR-0021）。
    ///
    /// 成功推入復原紀錄時，把貼上區域尺寸記進重複暫存器（Normal 記剪貼簿、
    /// Visual 記選取），供 `.` 在當前格重播同一尺寸（ADR-0017）。
    pub fn paste(&mut self) -> Commit {
        // 目標區域：Visual 是正規化選取；Normal 的區域尺寸就是剪貼簿本身。
        let (top, left, size) = match self.mode {
            Mode::Visual => {
                let (t, l, b, r) = self.selection_footprint().bounds();
                (t, l, Some((b - t + 1, r - l + 1)))
            }
            _ => (self.cursor_row, self.cursor_col, None),
        };
        let Some((region, clip)) = self.paste_region(top, left, size) else {
            return Commit::default();
        };
        let committed = self.paste_area(region, clip);
        self.remember(
            Repeat::Paste {
                region_rows: region.rows,
                region_cols: region.cols,
            },
            committed,
        );
        committed
    }

    /// 執行一次貼上（`p`／`P` 與 `.` 共用；ADR-0021）：呼叫端先用
    /// [`AppState::paste_region`] 規劃區域並取好剪貼簿。
    ///
    /// 公式逐塊依「塊左上 − 剪貼簿來源左上」以文法位移（`$` 不動、越界裸
    /// `#REF!`），語法外者原文保留並計入 skipped 警示；整次貼上一筆提交，
    /// 成功才退選取回 Normal。
    fn paste_area(&mut self, region: PasteRegion, clip: Clipboard) -> Commit {
        let clip_rows = clip.rows;
        let clip_cols = clip.cols;
        // 預先算標籤：貼上格數即目標區域夾到 grid 的格數（超界格由 model 跳過）。
        let label_rows = (region.blocks_down * clip_rows).min(MAX_ROWS.saturating_sub(region.top));
        let label_cols =
            (region.blocks_across * clip_cols).min(MAX_COLS.saturating_sub(region.left));
        let label = format!("貼上 {} 格", label_rows * label_cols);
        let sheet = self.sheet();
        self.commit(label, move |state| {
            let mut skipped = 0usize;
            let mut pasted = 0usize;
            for block_row in 0..region.blocks_down {
                for block_col in 0..region.blocks_across {
                    let dr = region.top + block_row * clip_rows;
                    let dc = region.left + block_col * clip_cols;
                    // 起點已在 grid 外的塊整塊跳過：`paste_clipboard` 對越界左上
                    // 回 `Err`，若讓它擲回，提交接縫會把整次貼上（含已貼好的
                    // 前幾塊）回滾（#100 review）。
                    if dr >= MAX_ROWS || dc >= MAX_COLS {
                        continue;
                    }
                    let drow = dr as isize - clip.src_row as isize;
                    let dcol = dc as isize - clip.src_col as isize;
                    // 每塊各自位移：塊內維持與來源相同的相對位移，塊間不可共用。
                    // 剪貼簿只存非空格，逐格走訪成本與已用格成正比（#119）。
                    let mut block = clip.clone();
                    for cell in block.cells_mut() {
                        let Some(cell_formula) = &mut cell.formula else {
                            continue;
                        };
                        // 文法無法解析者保留原文（不局部改寫），與結構調整同一套判定。
                        let Some(shifted) = formula::shift_refs(cell_formula.as_str(), drow, dcol)
                        else {
                            skipped += 1;
                            continue;
                        };
                        *cell_formula = Formula::new(shifted);
                    }
                    match state.document.workbook_mut().sheets[sheet]
                        .paste_clipboard(dr, dc, &block)
                    {
                        Ok(landed) => pasted += landed.len(),
                        Err(e) => return Err(e.to_string()),
                    }
                }
            }
            state.set_skipped_status(&format!("已貼上 {pasted} 格"), skipped);
            // 成功才退選取回 Normal、格游標不動（與 `y`／`d`／`g=` 一致）。
            state.exit_visual();
            Ok(())
        })
    }

    /// Visual `f`／`:fill` 共用（#194、ADR-0043）：規劃、提交、文案。
    ///
    /// 目標格在提交之前全部算好，整次填滿在**一個** `commit` 閉包裡逐格
    /// `set`；任何一格失敗由接縫回滾，不留部分結果，也不自己呼叫重算。
    /// 種子格不重寫；成功才退 Visual、回 Normal，格游標不動。拒絕在提交
    /// 接縫之前返回：狀態列＋log、不寫入、不入歷史，Visual 由呼叫端保留。
    fn fill_selection(&mut self, bounds: (usize, usize, usize, usize)) {
        let sheet = self.sheet();
        let plan = match fill::plan(&self.workbook().sheets[sheet], bounds) {
            Ok(plan) => plan,
            Err(refusal) => {
                self.report_error(fill_refusal_message(refusal).to_string());
                return;
            }
        };
        let n = plan.cells.len();
        let rewritten = plan.rewritten;
        let skipped = plan.skipped;
        self.commit(format!("填滿 {n} 格"), move |state| {
            for (row, col, cell) in plan.cells {
                state.document.workbook_mut().sheets[sheet]
                    .set(row, col, cell)
                    .map_err(|error| error.to_string())?;
            }
            // 成功才寫狀態；種子不算改寫，空的目標格也不算。
            let mut status = format!("已填滿 {n} 格");
            if rewritten > 0 {
                status.push_str(&format!("；改寫 {rewritten} 格"));
            }
            state.set_skipped_status(&status, skipped);
            state.exit_visual();
            Ok(())
        });
    }

    /// 命令列 `:fill`：沿用按 `:` 當下記住的選取；Normal 拒絕（#194）。
    fn exec_fill(&mut self, bounds: Option<MergeRect>) {
        let Some(bounds) = bounds else {
            self.report_error("填滿需要選取".to_string());
            return;
        };
        self.fill_selection((bounds.top, bounds.left, bounds.bottom, bounds.right));
    }

    /// 依接縫回傳的位移映射格游標與錨點（`unwrap_or` 原值後夾取 grid）。
    fn apply_shift(&mut self, shift: &StructuralShift) {
        self.cursor_row = shift
            .map_row(self.cursor_row)
            .unwrap_or(self.cursor_row)
            .min(MAX_ROWS - 1);
        self.cursor_col = shift
            .map_col(self.cursor_col)
            .unwrap_or(self.cursor_col)
            .min(MAX_COLS - 1);
        if let Some((row, col)) = self.anchor {
            self.anchor = Some((
                shift.map_row(row).unwrap_or(row).min(MAX_ROWS - 1),
                shift.map_col(col).unwrap_or(col).min(MAX_COLS - 1),
            ));
        }
        // 結構平移後落點若被既有合併覆蓋，游標仍需停在錨點（#171）。
        self.snap_cursor_to_anchor();
        // 書籤跟著內容平移（#195）：只動 `shift.sheet` 那張表；目標正是
        // 被刪的列／欄就消失（`map_target` 的目標語意），插入撞上界亦消失。
        if let Some(name) = self
            .workbook()
            .sheets
            .get(shift.sheet)
            .map(|sheet| sheet.name.clone())
        {
            self.marks
                .map_sheet_targets(&name, |row, col| shift.map_target(row, col));
        }
    }

    /// 四個列／欄命令的共同路徑：提交接縫、游標／錨點、狀態與 Visual 收尾。
    fn apply_structural(&mut self, change: StructuralChange, label: &str, status: &str) -> Commit {
        self.commit(label, move |state| {
            let outcome = match structural::apply(state.document.workbook_mut(), change) {
                Ok(shift) => {
                    state.apply_shift(&shift);
                    state.set_skipped_status(status, shift.skipped);
                    Ok(())
                }
                Err(e) => Err(e.to_string()),
            };
            // 結構操作後復位 Visual（無殘留），留 Normal（成敗皆同）。
            state.exit_visual();
            outcome
        })
    }

    /// 在 `at` 列前插入一列。
    pub fn insert_row_at(&mut self, at: usize) -> Commit {
        self.apply_structural(
            StructuralChange {
                sheet: self.sheet(),
                axis: Axis::Row,
                at,
                kind: StructuralKind::Insert,
            },
            "插入一列",
            "已插入一列",
        )
    }

    /// 刪除 `at` 列（游標若在刪除列留在原位）。
    pub fn delete_row_at(&mut self, at: usize) -> Commit {
        self.apply_structural(
            StructuralChange {
                sheet: self.sheet(),
                axis: Axis::Row,
                at,
                kind: StructuralKind::Delete,
            },
            "刪除一列",
            "已刪除一列",
        )
    }

    /// 在 `at` 欄前插入一欄。
    pub fn insert_col_at(&mut self, at: usize) -> Commit {
        self.apply_structural(
            StructuralChange {
                sheet: self.sheet(),
                axis: Axis::Col,
                at,
                kind: StructuralKind::Insert,
            },
            "插入一欄",
            "已插入一欄",
        )
    }

    /// 刪除 `at` 欄（游標若在刪除欄留在原位）。
    pub fn delete_col_at(&mut self, at: usize) -> Commit {
        self.apply_structural(
            StructuralChange {
                sheet: self.sheet(),
                axis: Axis::Col,
                at,
                kind: StructuralKind::Delete,
            },
            "刪除一欄",
            "已刪除一欄",
        )
    }

    /// 加寬游標欄。
    pub fn widen_col(&mut self) -> Commit {
        let c = self.cursor_col;
        let width = self.workbook().sheets[self.sheet()]
            .adjusted_col_width(c, 1)
            .unwrap_or_else(|_| self.workbook().sheets[self.sheet()].col_width(c));
        self.adjust_col_width(c, 1, width)
    }

    /// 收窄游標欄。
    pub fn narrow_col(&mut self) -> Commit {
        let c = self.cursor_col;
        let width = self.workbook().sheets[self.sheet()]
            .adjusted_col_width(c, -1)
            .unwrap_or_else(|_| self.workbook().sheets[self.sheet()].col_width(c));
        self.adjust_col_width(c, -1, width)
    }

    /// 欄寬命令共同路徑：提交接縫內調整，標籤為調整後的寬度。
    fn adjust_col_width(&mut self, col: usize, delta: isize, width: u16) -> Commit {
        let sheet = self.sheet();
        self.commit(format!("欄寬 {width}"), move |state| {
            let outcome =
                match state.document.workbook_mut().sheets[sheet].adjust_col_width(col, delta) {
                    Ok(w) => {
                        state.set_status(format!("欄寬 {w}"));
                        Ok(())
                    }
                    Err(e) => Err(e.to_string()),
                };
            state.exit_visual();
            outcome
        })
    }

    /// `g=` 的目標欄範圍（擴張前）：Normal 為游標欄；Visual 為正規化選取涵蓋的
    /// 每一欄。
    ///
    /// 量測見 [`AppState::autofit_widths`]；`.` 重播記這裡的欄數（擴張前），
    /// 在新游標位置重新推導合併擴張（ADR-0038 修訂 #176）。
    fn autofit_target_bounds(&self) -> (usize, usize) {
        if self.is_visual() {
            let (_, left, _, right) = self.selection_footprint().bounds();
            (left, right)
        } else {
            (self.cursor_col, self.cursor_col)
        }
    }

    /// 對指定欄範圍自動適寬（`g=`／`:g=`／重播共用；所有變更合併一筆 undo）。
    fn autofit_columns(&mut self, left: usize, right: usize) -> Commit {
        let (left, widths) =
            Self::autofit_widths(&self.workbook().sheets[self.sheet()], left, right);
        let changed: Vec<(usize, u16)> = widths
            .into_iter()
            .enumerate()
            .filter_map(|(offset, width)| {
                let col = left + offset;
                (self.workbook().sheets[self.sheet()].col_width(col) != width)
                    .then_some((col, width))
            })
            .collect();
        self.apply_autofit_widths(changed)
    }

    /// 量測目標欄範圍的目標寬：每欄基礎寬，再加上只增不減的合併約束。
    ///
    /// 目標範圍先經 [`Worksheet::expand_columns_to_merges`] 擴張到相交合併的
    /// 每一欄（以欄為界、與游標列無關）。基礎量測沿用 `ui::cell_text` +
    /// `ui::autofit_width`（公式取結果、CJK 佔 2 欄、格內換行取最長硬行），
    /// 但只看非合併格：錨點文字只透過合併約束參與，否則同一段文字會先撐寬
    /// 錨點欄、再被分配加寬。空欄回 `DEFAULT_COL_WIDTH`，其餘為
    /// `max(最長顯示寬, MIN_COL_WIDTH)`。
    ///
    /// 合併約束以錨點顯示寬為需求，依 `merges()` 的 `(top, left)` 列主序就地
    /// 累積：區域現有欄寬和不足時，缺口 `D` 平均分攤（每欄 `+D/n`，餘數給最左
    /// `D % n` 欄），總和剛好等於需求；已容得下就完全不動。欄寬以 `u16` 儲存，
    /// 需求超過 `u16::MAX` 時逐欄夾取。回傳擴張後的最左欄與逐欄目標寬（索引 0
    /// 對應回傳的最左欄）。
    fn autofit_widths(sheet: &Worksheet, left: usize, right: usize) -> (usize, Vec<u16>) {
        let (left, right) = sheet.expand_columns_to_merges(left, right);
        let mut max_display_widths = vec![0usize; right - left + 1];
        for ((row, col), cell) in sheet.iter_cells() {
            if col < left || col > right || sheet.merge_at(row, col).is_some() {
                continue;
            }
            let slot = &mut max_display_widths[col - left];
            *slot = (*slot).max(crate::ui::autofit_width(&crate::ui::cell_text(cell)));
        }
        let mut widths: Vec<u16> = max_display_widths
            .into_iter()
            .map(Self::autofit_target_width)
            .collect();
        for merge in sheet.merges() {
            if !merge.intersects_columns(left, right) {
                continue;
            }
            let anchor = sheet.get(merge.top, merge.left);
            let required = crate::ui::autofit_width(&crate::ui::cell_text(&anchor));
            if required == 0 {
                continue;
            }
            let first = merge.left - left;
            let region_widths = &mut widths[first..=merge.right - left];
            let current: usize = region_widths.iter().map(|&width| width as usize).sum();
            if current >= required {
                continue;
            }
            let deficit = required - current;
            let cols = region_widths.len();
            let share = deficit / cols;
            let extra = deficit % cols;
            for (offset, width) in region_widths.iter_mut().enumerate() {
                let bump = share + if offset < extra { 1 } else { 0 };
                *width = u16::try_from(*width as usize + bump).unwrap_or(u16::MAX);
            }
        }
        (left, widths)
    }

    /// 顯示寬 → 欄寬：沒有顯示文字回預設寬，其餘取
    /// `max(顯示寬, MIN_COL_WIDTH)`（`g=`／`:g=` 共用量測政策）。
    fn autofit_target_width(display_width: usize) -> u16 {
        if display_width == 0 {
            DEFAULT_COL_WIDTH
        } else {
            u16::try_from(display_width)
                .unwrap_or(u16::MAX)
                .max(MIN_COL_WIDTH)
        }
    }

    /// `:g=`：使用範圍內每一欄自動適寬（#163）。
    ///
    /// 與按鍵 `g=` 共用 [`AppState::autofit_widths`]：單趟掃描已用格取得每欄
    /// 基礎寬（逐格合併歸屬沿用 `merge_at`），再套用同一條合併約束；不退回
    /// 逐欄掃全部格。空表沒有欄可調，狀態列回「欄寬未變」。
    fn autofit_used_range(&mut self) -> Commit {
        let sheet = self.sheet();
        let Some((_, left, _, right)) = self.workbook().sheets[sheet].used_range() else {
            return self.apply_autofit_widths(Vec::new());
        };
        self.autofit_columns(left, right)
    }

    /// 套用已量好的一組欄寬（`g=`／`:g=`／重播共用；所有變更合併一筆 undo）。
    fn apply_autofit_widths(&mut self, changed: Vec<(usize, u16)>) -> Commit {
        let label = match changed.as_slice() {
            [] => "自動適寬".to_string(),
            [(col, width)] => format!("自動適寬 {} → {width}", col_name(*col)),
            many => format!("自動適寬 {} 欄", many.len()),
        };
        let status = label.clone();
        let sheet = self.sheet();
        self.commit(label, move |state| {
            let outcome = if changed.is_empty() {
                state.set_status("欄寬未變".to_string());
                Ok(())
            } else {
                let mut outcome = Ok(());
                for (col, width) in changed {
                    if let Err(e) =
                        state.document.workbook_mut().sheets[sheet].set_col_width(col, width)
                    {
                        outcome = Err(e.to_string());
                        break;
                    }
                }
                if outcome.is_ok() {
                    state.set_status(status);
                }
                outcome
            };
            state.exit_visual();
            outcome
        })
    }

    /// 加高游標列。
    pub fn taller_row(&mut self) -> Commit {
        let r = self.cursor_row;
        let height = self.workbook().sheets[self.sheet()]
            .adjusted_row_height(r, 1)
            .unwrap_or_else(|_| self.workbook().sheets[self.sheet()].row_height(r));
        self.adjust_row_height(r, 1, height)
    }

    /// 降低游標列。
    pub fn shorter_row(&mut self) -> Commit {
        let r = self.cursor_row;
        let height = self.workbook().sheets[self.sheet()]
            .adjusted_row_height(r, -1)
            .unwrap_or_else(|_| self.workbook().sheets[self.sheet()].row_height(r));
        self.adjust_row_height(r, -1, height)
    }

    /// 列高命令共同路徑：提交接縫內調整，標籤為調整後的高度。
    fn adjust_row_height(&mut self, row: usize, delta: isize, height: u16) -> Commit {
        let sheet = self.sheet();
        self.commit(format!("列高 {height}"), move |state| {
            let outcome =
                match state.document.workbook_mut().sheets[sheet].adjust_row_height(row, delta) {
                    Ok(h) => {
                        let status = state.row_height_status(h);
                        state.set_status(status);
                        Ok(())
                    }
                    Err(e) => Err(e.to_string()),
                };
            state.exit_visual();
            outcome
        })
    }

    /// 列高狀態：內容驅動顯示列高時揭露雙值（`列高 N（顯示 M）`）。
    ///
    /// W 開啟或列含格內換行（含編輯緩衝）一律雙值；其餘單值。
    fn row_height_status(&self, stored: u16) -> String {
        if let Some(display) = self.display_height_for_row(self.cursor_row) {
            return format!("列高 {stored}（顯示 {display}）");
        }
        format!("列高 {stored}")
    }

    /// 編輯器對游標列的量測輸入（欄＋完整硬行，ADR-0014）。
    ///
    /// 只對游標列有意義：`viewport::derive` 也只把這份結果套在該列上。
    fn edit_row(&self) -> Option<crate::editor::EditRow> {
        self.editor
            .as_ref()
            .map(|editor| editor.edit_row(self.cursor_col))
    }

    /// 內容驅動的單列顯示列高（狀態列查詢）；非內容驅動回 `None`。
    ///
    /// 以已存的視窗預算與剛寫入的存量列高查詢，沿用上一幀預算
    /// （按鍵後、畫幀前不重新推導）。
    fn display_height_for_row(&self, row: usize) -> Option<usize> {
        let si = self
            .sheet()
            .min(self.workbook().sheets.len().saturating_sub(1));
        let sheet = self.workbook().sheets.get(si)?;
        // 只有編輯列以編輯器的量測輸入取代模型內容（ADR-0014）。
        let edit_row = if row == self.cursor_row {
            self.edit_row()
        } else {
            None
        };
        crate::ui::viewport::row_height(
            sheet,
            self.viewport,
            row,
            self.wrap_enabled,
            edit_row.as_ref(),
        )
        .display_height()
    }

    /// 提交接縫：所有會進復原棧的命令唯一入口。
    ///
    /// 前快照 → 命令閉包 → 由前後快照差分陳舊集 → 重算一次 → 後快照 →
    /// 差分與游標有變才推歷史 → 更新未存檔快取。空差分（欄寬／列高或真
    /// no-op）不重算；重算後仍以完整快照（活頁簿、工作表、游標）決定是否
    /// 入棧。閉包回傳 `Err` 時還原前快照並在狀態列報錯，回傳空 [`Commit`]：
    /// 命令失敗不得留下部分改動（ADR-0013）。
    fn commit<F>(&mut self, label: impl Into<String>, command: F) -> Commit
    where
        F: FnOnce(&mut AppState) -> Result<(), String>,
    {
        self.commit_reporting(label, &[], command).commit
    }

    /// [`AppState::commit`] 的完整版本：重算後揭露未支援函數造成的 `#NAME?`
    /// （#157）。
    ///
    /// `self_reported` 是呼叫端自己會回報錯誤的格（單格編輯／範圍編輯），
    /// 不重複計入揭露；這是回報責任的分工，不是陳舊集的第二個答案。
    /// 回傳本輪揭露文案，呼叫端之後要覆寫狀態列時可接回同一行。
    fn commit_reporting<F>(
        &mut self,
        label: impl Into<String>,
        self_reported: &[Address],
        command: F,
    ) -> CommitOutcome
    where
        F: FnOnce(&mut AppState) -> Result<(), String>,
    {
        let before = self.snapshot();
        // 命令自己在閉包裡設的狀態（結構調整、貼上…）不能被揭露洗掉。
        let status_before = self.status_message.clone();
        if let Err(error) = command(self) {
            self.restore_workbook_and_cursor(&before);
            self.report_error(error);
            return CommitOutcome::default();
        }
        let stale = commit::stale_diff(&before.workbook, self.workbook());
        // #162：只有顯示文字可能改變的提交才換內容世代；欄寬／列高與
        // no-op 不讓命中快取白掃一次已用格。重算造成的相依格變更也由
        // 非空陳舊集涵蓋。
        if !stale.is_empty() {
            self.mark_content_changed();
        }
        if stale.is_empty() {
            // 空差分且有原始差異＝只差欄寬／列高：檔案內容不含檢視狀態，
            // 所以不重算也不影響未存檔；版面仍可復原。
            if self.workbook() != &before.workbook {
                // 合併與樣式（填色、字色）是檔案內容卻不進陳舊集：只改
                // 它們也要換內容世代，否則 CSV 損失揭露會停在舊內容
                // （#185、#200、#201）。
                if commit::merges_changed(&before.workbook, self.workbook())
                    || commit::styles_changed(&before.workbook, self.workbook())
                {
                    self.mark_content_changed();
                }
                self.document.refresh_dirty();
                let pushed = self.push_history(label, before);
                return CommitOutcome {
                    commit: Commit {
                        evaluated: 0,
                        circ: 0,
                        pushed,
                    },
                    disclosure: None,
                };
            }
            // 活頁簿完全相同＝不是一次變更。結構命令在空白表仍會依位移搬
            // 游標；還原它，游標移動本身不得推歷史。
            self.restore_sheet_and_cursor(&before);
            return CommitOutcome::default();
        }
        let mut seed: HashSet<Address> = stale.seed(self.workbook()).into_iter().collect();
        let stats = crate::formula::recalc(self.document.workbook_mut(), &mut seed);
        // 揭露由前後快照推導（不動 recalc 簽名）；必須在 `push_history`
        // 取走前快照之前完成。
        let reveal = UnsupportedReveal::detect(&before.workbook, self.workbook(), self_reported);
        self.document.refresh_dirty();
        let pushed = self.push_history(label, before);
        let disclosure = reveal.as_ref().map(|reveal| {
            reveal.log(self.workbook());
            let disclosure = reveal.message();
            // 命令已設狀態（例如「已插入一列」「工作表 Data」）時接在後面，
            // 一則訊息講完整次提交，不逐格洗版。
            let command_reported = self.status_message.as_ref() != status_before.as_ref();
            match self.status_message.take() {
                Some(base) if command_reported => {
                    self.set_status(with_disclosure(base, &disclosure));
                }
                _ => self.set_status(disclosure.clone()),
            }
            disclosure
        });
        CommitOutcome {
            commit: Commit {
                evaluated: stats.evaluated,
                circ: stats.circ,
                pushed,
            },
            disclosure,
        }
    }

    /// 目前狀態快照（command pattern 前快照）。
    fn snapshot(&self) -> Snapshot {
        Snapshot {
            workbook: self.workbook().clone(),
            sheet: self.sheet(),
            cursor_row: self.cursor_row,
            cursor_col: self.cursor_col,
        }
    }

    /// 由快照還原（undo/redo 共用；退 Visual；視窗由下一幀推導跟隨）。
    fn restore(&mut self, snap: &Snapshot) {
        self.restore_workbook_and_cursor(snap);
        if self.mode == Mode::Visual {
            self.exit_visual();
        }
        self.mode = Mode::Normal;
    }

    /// 只還原作用中工作表與游標（活頁簿已回到命令前時的 no-op 收尾）。
    fn restore_sheet_and_cursor(&mut self, snap: &Snapshot) {
        self.document.select_sheet(snap.sheet);
        self.cursor_row = snap.cursor_row;
        self.cursor_col = snap.cursor_col;
        self.snap_cursor_to_anchor();
    }

    /// 還原活頁簿／工作表／游標（undo／redo 與命令失敗共用；模式與前綴由
    /// 呼叫端收尾）。
    fn restore_workbook_and_cursor(&mut self, snap: &Snapshot) {
        self.document.replace_workbook(snap.workbook.clone());
        self.document.select_sheet(snap.sheet);
        self.cursor_row = snap.cursor_row;
        self.cursor_col = snap.cursor_col;
        // #162：undo／redo 與失敗回滾都換了內容，舊命中不得沿用。
        self.mark_content_changed();
        // 存檔基準可能在條目記錄後才移動；替換入口已重新比對。
        self.ensure_sheet_valid();
        // 快照可能是在合併變更前後取得的：還原後仍只停錨點（#171）。
        self.snap_cursor_to_anchor();
    }

    /// 推入一筆歷史（取操作後快照為 `after`；清空 redo；100 步環形丟棄最早）。
    ///
    /// 只有整個快照（活頁簿、工作表、游標）都相同才不入棧：差分與游標皆
    /// 沒變才不是一次變更（ADR-0013）。回傳是否真的入棧。
    fn push_history(&mut self, label: impl Into<String>, before: Snapshot) -> bool {
        let after = self.snapshot();
        if before == after {
            return false;
        }
        let entry = UndoEntry {
            label: label.into(),
            before,
            after,
        };
        self.undo_stack.push(entry);
        if self.undo_stack.len() > UNDO_DEPTH {
            self.undo_stack.remove(0);
        }
        self.redo_stack.clear();
        true
    }

    /// 使用者可見錯誤一律狀態列一行 + 寫 log 檔（#19）。
    fn report_error(&mut self, msg: String) {
        self.status_message = Some(msg.clone());
        append_log_line(&format!("ERROR {msg}"));
    }

    /// 一般狀態（成功/提示，不寫 log）。
    fn set_status(&mut self, msg: String) {
        self.status_message = Some(msg);
    }

    /// 成功狀態共用路徑：結構調整、貼上與工作表改名都走這裡；`skipped > 0`
    /// 時在狀態列加尾註並寫 log。
    fn set_skipped_status(&mut self, base: &str, skipped: usize) {
        if skipped == 0 {
            self.set_status(base.to_string());
            return;
        }
        self.set_status(format!("{base}（{skipped} 條公式無法解析，未改寫）"));
        append_log_line(&format!("WARN {base}：{skipped} 條公式無法解析，原文保留"));
    }

    /// 復原一步（`u`；空棧則報錯可見）。
    pub fn undo(&mut self) {
        let entry = match self.undo_stack.pop() {
            Some(e) => e,
            None => {
                self.report_error("無可復原".to_string());
                if self.mode == Mode::Visual {
                    self.exit_visual();
                }
                self.mode = Mode::Normal;
                return;
            }
        };
        let label = entry.label.clone();
        self.restore(&entry.before);
        self.redo_stack.push(entry);
        self.set_status(format!("已復原 {label}"));
        if !self.is_dirty() {
            self.clear_current_autosave();
        }
    }

    /// 重做一步（`Ctrl-R`；空棧則報錯可見）。
    pub fn redo(&mut self) {
        let entry = match self.redo_stack.pop() {
            Some(e) => e,
            None => {
                self.report_error("無可重做".to_string());
                if self.mode == Mode::Visual {
                    self.exit_visual();
                }
                self.mode = Mode::Normal;
                return;
            }
        };
        let label = entry.label.clone();
        self.restore(&entry.after);
        self.undo_stack.push(entry);
        if self.undo_stack.len() > UNDO_DEPTH {
            self.undo_stack.remove(0);
        }
        self.set_status(format!("已重做 {label}"));
        if !self.is_dirty() {
            self.clear_current_autosave();
        }
    }

    /// `.`：在當前位置重播上次變更（#86、ADR-0017）。
    ///
    /// 只重播推入過復原紀錄的變更；無暫存器時狀態列報錯。數字前綴由呼叫端
    /// 丟棄（`N.` 等於 `.`，與本 app 的變更不吃 count 一致）。
    fn repeat_last(&mut self) {
        let Some(repeat) = self.repeat.clone() else {
            self.report_error("無可重複的動作".to_string());
            return;
        };
        match repeat {
            Repeat::Cut { rows, cols } => self.repeat_cut(rows, cols),
            Repeat::Paste {
                region_rows,
                region_cols,
            } => self.repeat_paste(region_rows, region_cols),
            Repeat::Merge { rows, cols } => self.repeat_merge(rows, cols),
            Repeat::Unmerge { rows, cols } => self.repeat_unmerge(rows, cols),
            Repeat::WidenCol => {
                self.widen_col();
            }
            Repeat::NarrowCol => {
                self.narrow_col();
            }
            Repeat::TallerRow => {
                self.taller_row();
            }
            Repeat::ShorterRow => {
                self.shorter_row();
            }
            Repeat::Autofit { cols } => self.repeat_autofit(cols),
            Repeat::InsertRow { side } => {
                self.insert_row_side(side);
            }
            Repeat::DeleteRow => {
                self.delete_row_at(self.cursor_row);
            }
            Repeat::InsertCol { side } => {
                self.insert_col_side(side);
            }
            Repeat::DeleteCol => {
                self.delete_col_at(self.cursor_col);
            }
            Repeat::Edit(edit) => self.repeat_edit(&edit),
            Repeat::Fill { spec } => self.exec_bg(Some(&spec), None, false),
            Repeat::Font { spec } => self.exec_fg(Some(&spec), None, false),
            Repeat::RangeEdit {
                rows,
                cols,
                text,
                side,
            } => self.repeat_range_edit(rows, cols, &text, side),
        }
    }

    /// 在游標列的指定側插入一列（`ri`/`ro` 與重播共用）。
    fn insert_row_side(&mut self, side: Side) -> Commit {
        let at = match side {
            Side::Before => self.cursor_row,
            Side::After => self.cursor_row + 1,
        };
        self.insert_row_at(at)
    }

    /// 在游標欄的指定側插入一欄（`ci`/`co` 與重播共用）。
    fn insert_col_side(&mut self, side: Side) -> Commit {
        let at = match side {
            Side::Before => self.cursor_col,
            Side::After => self.cursor_col + 1,
        };
        self.insert_col_at(at)
    }

    /// 以當前格為左上、上次選取尺寸的重播矩形（越界夾取；ADR-0017）。
    fn repeat_block_bounds(&self, rows: usize, cols: usize) -> (usize, usize, usize, usize) {
        let top = self.cursor_row;
        let left = self.cursor_col;
        (
            top,
            left,
            top.saturating_add(rows.saturating_sub(1)).min(MAX_ROWS - 1),
            left.saturating_add(cols.saturating_sub(1))
                .min(MAX_COLS - 1),
        )
    }

    /// 重播剪下：以當前格為左上套用上次選取尺寸（越界夾取）。
    fn repeat_cut(&mut self, rows: usize, cols: usize) {
        let (top, left, bottom, right) = self.repeat_block_bounds(rows, cols);
        self.cut_range(top, left, bottom, right);
    }

    /// 重播合併：以當前格為左上重新求值（吸收、面積、清除都重算；#170）。
    ///
    /// 已是同一區域或單格時與命令本身一樣是 no-op：不推歷史、暫存器不更新
    /// （[`AppState::repeat_last`] 不重新記錄）。
    fn repeat_merge(&mut self, rows: usize, cols: usize) {
        let bounds = self.repeat_block_bounds(rows, cols);
        let _ = self.merge_bounds(bounds);
    }

    /// 重播取消合併：以當前格為左上、同一尺寸重新求值（#170）。
    fn repeat_unmerge(&mut self, rows: usize, cols: usize) {
        let bounds = self.repeat_block_bounds(rows, cols);
        let _ = self.unmerge_bounds(bounds);
    }

    /// 重播貼上：以當前格為左上、記錄的區域尺寸（`region_rows`／
    /// `region_cols`）與當前剪貼簿，套用同一條逐軸尺寸規則
    /// （[`AppState::paste_region`]）；重播路徑不重新記錄（ADR-0017）。
    fn repeat_paste(&mut self, region_rows: usize, region_cols: usize) {
        let Some((region, clip)) = self.paste_region(
            self.cursor_row,
            self.cursor_col,
            Some((region_rows, region_cols)),
        ) else {
            return;
        };
        self.paste_area(region, clip);
    }

    /// 重播自動適寬：以當前欄起算上次記錄的擴張前欄數（越界夾取），再由
    /// [`AppState::autofit_columns`] 在新位置重新推導合併擴張。
    fn repeat_autofit(&mut self, cols: usize) {
        let start = self.cursor_col;
        let end = start
            .saturating_add(cols.saturating_sub(1))
            .min(MAX_COLS - 1);
        self.autofit_columns(start, end);
    }

    /// 重播編輯：以當前格為目標寫入上次最終文字（公式依位址差位移），並
    /// 套用上次確認鍵的移動（Enter 下移／Tab 右移／Esc 停留；ADR-0017）。
    ///
    /// 目標格已有相同內容時比照 [`AppState::commit_cell`] 的 no-op 路徑：
    /// 不推歷史、仍套用移動（連續 `.` 可跳過已填好的格）。
    fn repeat_edit(&mut self, edit: &EditRepeat) {
        let target_row = self.cursor_row;
        let target_col = self.cursor_col;
        let delta_row = target_row as isize - edit.row as isize;
        let delta_col = target_col as isize - edit.col as isize;
        let base = ModelCell::from_input(&edit.text);
        let trimmed = edit.text.trim();
        let shifted = if base.formula.is_some() {
            formula::shift_refs(trimmed, delta_row, delta_col).unwrap_or_else(|| edit.text.clone())
        } else {
            edit.text.clone()
        };
        let cell = ModelCell::from_input(&shifted);
        self.commit_cell(cell, edit.drow, edit.dcol);
    }

    /// 重播範圍編輯：以當前格為矩形左上、記錄的尺寸與插入段，逐格套用、
    /// 一筆提交（#111、ADR-0023）。
    ///
    /// 區域夾到表內，標籤與狀態用夾取後的有效尺寸；no-op 不提交、不覆寫
    /// 暫存器（ADR-0017「重播命令，不重播效果」）。`.` 只在 Normal 分派，
    /// 重播不移動游標，因此沒有確認路徑的收尾。
    fn repeat_range_edit(&mut self, rows: usize, cols: usize, text: &str, side: Side) {
        let top = self.cursor_row;
        let left = self.cursor_col;
        let rows = rows.min(MAX_ROWS.saturating_sub(top));
        let cols = cols.min(MAX_COLS.saturating_sub(left));
        // 記錄的尺寸必為正（只有真的改變的範圍才會入棧）；夾取後仍可能為 0，
        // 守衛避免空矩形。
        if rows == 0 || cols == 0 {
            return;
        }
        let block = RangeBlock {
            top,
            left,
            bottom: top + rows - 1,
            right: left + cols - 1,
        };
        // 重播 no-op 保持安靜：不補 `已套用 0 格`（`.` 的既有語意）。
        let _ = self.apply_range_edit(block, text, matches!(side, Side::Before), |_| {});
    }

    /// 保證作用中工作表索引有效（刪表後夾取，空簿兜底 0）。
    fn ensure_sheet_valid(&mut self) {
        self.document.clamp_sheet();
    }

    /// 切到指定工作表（越界則狀態列報錯不切）。
    pub fn switch_to_sheet(&mut self, index: usize) {
        let n = self.document.sheet_count();
        if index >= n {
            self.report_error(format!("工作表 {index} 不存在"));
            return;
        }
        self.document.select_sheet(index);
        if self.mode == Mode::Visual {
            self.exit_visual();
        }
        self.mode = Mode::Normal;
        // 換表後同一列欄可能落在新表的合併區域內（#171）。
        self.snap_cursor_to_anchor();
        let name = self.workbook().sheets[self.sheet()].name.clone();
        self.set_status(format!("工作表 {name}"));
    }

    /// `gt` 下一張工作表（含環繞）。
    pub fn next_sheet(&mut self) {
        let n = self.document.sheet_count();
        if n == 0 {
            return;
        }
        let next = (self.sheet() + 1) % n;
        self.switch_to_sheet(next);
    }

    /// `gT` 上一張工作表（含環繞）。
    pub fn prev_sheet(&mut self) {
        let n = self.document.sheet_count();
        if n == 0 {
            return;
        }
        let prev = (self.sheet() + n - 1) % n;
        self.switch_to_sheet(prev);
    }

    /// 記下游標格為書籤 `letter`（`m{a-z}` 與 `:mark` 共用；#195）。
    ///
    /// 只記游標格：Normal／Visual 都不動選取與模式。已設定時覆寫並在狀態列
    /// 明示（US3）。不合法的字母由呼叫端先擋（翻譯層與命令用法）。
    fn set_mark(&mut self, letter: char) {
        let target = MarkTarget {
            sheet_name: self.workbook().sheets[self.sheet()].name.clone(),
            row: self.cursor_row,
            col: self.cursor_col,
        };
        let label = mark_label(&target);
        if self.marks.set(letter, target) {
            self.set_status(format!("覆寫 {letter}：{label}"));
        } else {
            self.set_status(format!("記下 {letter}：{label}"));
        }
    }

    /// 跳到書籤 `letter`（`'{a-z}`／`` `{a-z} `` 共用；#195）。
    ///
    /// 同表只移動游標（Visual 錨點不動＝延伸選取）；跨表先 `switch_to_sheet`
    /// （已退出 Visual、吸附錨點、報「工作表 X」）再落點。目標表已不存在時
    /// 視同未設定並移除該書籤（改名／刪表已維護，這裡是防禦）。
    fn jump_to_mark(&mut self, letter: char) {
        let Some(target) = self.marks.get(letter).cloned() else {
            self.report_error(format!("書籤 {letter} 未設定"));
            return;
        };
        let Some(index) = self.workbook().sheet_index(&target.sheet_name) else {
            self.marks.clear(letter);
            self.report_error(format!("書籤 {letter} 未設定"));
            return;
        };
        if index != self.sheet() {
            self.switch_to_sheet(index);
        }
        self.move_cursor_to(target.row, target.col);
    }

    /// 新增工作表並切過去（名須合法唯一；超限/違規則狀態列報錯）。
    pub fn add_sheet(&mut self, name: impl Into<String>) -> Commit {
        let name_str = name.into();
        let status = format!("工作表 {name_str}");
        self.commit(format!("新增工作表 {name_str}"), move |state| {
            let idx = match state.document.workbook_mut().add_sheet(name_str) {
                Ok(idx) => idx,
                Err(e) => {
                    return Err(e.to_string());
                }
            };
            state.document.select_sheet(idx);
            state.exit_visual();
            state.snap_cursor_to_anchor();
            state.set_status(status);
            Ok(())
        })
    }

    /// 工作表改名（接縫改寫全簿前綴；違規則報錯）。
    ///
    /// 成功後書籤跟著改寫目標表名（#195）：書籤記表名，改名不該讓書籤失效。
    pub fn rename_sheet(&mut self, index: usize, new_name: impl Into<String>) -> Commit {
        let new_str = new_name.into();
        let status = format!("工作表 {new_str}");
        self.commit(format!("改名工作表 {new_str}"), move |state| {
            let old_name = state
                .workbook()
                .sheets
                .get(index)
                .map(|sheet| sheet.name.clone())
                .unwrap_or_default();
            let outcome = match structural::rename_sheet(
                state.document.workbook_mut(),
                index,
                new_str.clone(),
            ) {
                Ok(outcome) => outcome,
                Err(e) => {
                    return Err(e.to_string());
                }
            };
            state.marks.rename_sheet(&old_name, &new_str);
            state.set_skipped_status(&status, outcome.skipped);
            Ok(())
        })
    }

    /// 刪除工作表（末表拒絕；殘留參照重算轉 `#REF!`）。
    ///
    /// 成功後該表上的書籤一併消失（#195）：清單不列死目標。
    pub fn delete_sheet(&mut self, index: usize) -> Commit {
        self.commit(format!("刪除工作表 {}", index + 1), move |state| {
            let removed = state
                .workbook()
                .sheets
                .get(index)
                .map(|sheet| sheet.name.clone());
            if let Err(e) = state.document.workbook_mut().remove_sheet(index) {
                return Err(e.to_string());
            }
            if let Some(name) = removed {
                state.marks.drop_sheet(&name);
            }
            let active = state.sheet();
            let new_active = if active == index {
                // 刪作用中：停在同索引（已滑入下一表）或末表。
                if active >= state.document.sheet_count() {
                    state.document.sheet_count().saturating_sub(1)
                } else {
                    active
                }
            } else if active > index {
                active - 1
            } else {
                active
            };
            state.document.select_sheet(new_active);
            state.snap_cursor_to_anchor();
            state.exit_visual();
            let name = state
                .workbook()
                .sheets
                .get(state.sheet())
                .map(|s| s.name.clone())
                .unwrap_or_default();
            state.set_status(format!("工作表 {name}"));
            Ok(())
        })
    }

    /// 工作表重排（`from` 移到 `to`；作用中工作表跟著移到新索引）。
    pub fn move_sheet(&mut self, from: usize, to: usize) -> Commit {
        self.commit(
            format!("移動工作表 {}->{}", from + 1, to + 1),
            move |state| {
                if let Err(e) = state.document.workbook_mut().move_sheet(from, to) {
                    return Err(e.to_string());
                }
                if from != to {
                    let active = state.sheet();
                    let new_active = if active == from {
                        to
                    } else if from < to && active > from && active <= to {
                        active - 1
                    } else if from > to && active >= to && active < from {
                        active + 1
                    } else {
                        active
                    };
                    state.document.select_sheet(new_active);
                }
                state.ensure_sheet_valid();
                state.snap_cursor_to_anchor();
                state.set_status(format!("工作表 {}->{}", from + 1, to + 1));
                Ok(())
            },
        )
    }

    /// 進入 Insert 的共同收尾：設模式（目標欄由編輯器建立時清除；前綴由輸入接縫清），
    /// 並恢復跟隨：任何入口都保證編輯格在視窗內，不依賴 `handle_key` 的副作用
    /// （#133、ADR-0030）。
    fn start_insert(&mut self) {
        self.mode = Mode::Insert;
        self.follow = true;
    }

    /// 進入 Insert：取當前格可編輯文字為緩衝；`at_end` 決定文首/文尾。
    pub fn enter_insert(&mut self, at_end: bool) {
        let text = self.workbook().sheets[self.sheet()]
            .get(self.cursor_row, self.cursor_col)
            .editable_text();
        self.editor = Some(Editor::begin(&text, at_end));
        self.paste_unconfirmed = false;
        self.start_insert();
    }

    /// `s` 清空並編輯（#197）：以空編輯緩衝進入 Insert。
    ///
    /// 模型在確認前不動；`Esc` 確認停留才提交空內容（一筆 undo），`Enter`／
    /// `Tab` 提交緩衝文字並移動，`Ctrl-C` 取消則原內容保留。貼上專用的
    /// [`Self::enter_insert_blank`] 語義不同，不共用。
    fn enter_insert_cleared(&mut self) {
        self.editor = Some(Editor::begin("", false));
        self.paste_unconfirmed = false;
        self.start_insert();
    }

    /// 進入範圍編輯（Visual 的 `i`／`a`；#109、ADR-0023）。
    ///
    /// 單格選取（`v` 後沒移動）先退選取再走一般 Insert（Q6 退化）；多格則以
    /// 作用格的可編輯文字建立帶錨定區間的編輯器，記下矩形。選取錨點保留，
    /// 矩形在 Insert 期間仍由既有選取樣式高亮；方向由編輯器擁有。
    ///
    /// 矩形不保證每格都可寫：合併的覆蓋格由 [`AppState::range_edit_changes`]
    /// 跳過，進入編輯只讀作用格（錨點）的文字（#172）。
    fn enter_range_insert(&mut self, at_end: bool) {
        let (top, left, bottom, right) = self.selection_footprint().bounds();
        if top == bottom && left == right {
            self.exit_visual();
            self.enter_insert(at_end);
            return;
        }
        let text = self.workbook().sheets[self.sheet()]
            .get(self.cursor_row, self.cursor_col)
            .editable_text();
        let block = RangeBlock {
            top,
            left,
            bottom,
            right,
        };
        // `i`：插入段在前、錨定內容在後（After）；`a`：錨定內容在前（Before）。
        let anchor_at = if at_end {
            AnchorSide::Before
        } else {
            AnchorSide::After
        };
        let anchor_len = text.chars().count();
        self.editor = Some(Editor::begin_anchored(&text, anchor_at, anchor_len));
        self.range_edit = Some(block);
        self.paste_unconfirmed = false;
        self.start_insert();
        self.set_status(format!("範圍編輯 {}x{}", block.rows(), block.cols()));
    }

    /// 確認編輯：提交接縫內落格（陳舊由接縫差分得出），回 Normal 並依參數移格。
    ///
    /// 內容真變才經提交入 undo 棧（空格確認與同公式原文確認等 no-op 不擋
    /// `:q`；輸入中途不入棧，#19）；公式求值為錯誤值則狀態列報錯 + 寫 log。
    /// 落格成功才更新重複暫存器（含終端機貼上的分段落格；ADR-0017）。
    /// 範圍編輯（#109）改走 [`AppState::confirm_range_edit`]，單格路徑不變。
    pub fn confirm_edit(&mut self, drow: isize, dcol: isize) -> Commit {
        self.paste_unconfirmed = false;
        if self.range_edit.is_some() {
            return self.confirm_range_edit(drow, dcol);
        }
        // Insert ⇔ `Some`（ADR-0014）；防禦 fallback 只為讓主迴圈不 panic。
        debug_assert!(self.editor.is_some(), "Insert 模式必擁有編輯器（ADR-0014）");
        let text = self.editor.as_ref().map(Editor::text).unwrap_or_default();
        let cell = ModelCell::from_input(&text);
        let loses_precision = cell.loses_precision(&text);
        let row = self.cursor_row;
        let col = self.cursor_col;
        let committed = self.commit_cell(cell, drow, dcol);
        if committed.pushed {
            if loses_precision {
                let stored = self.workbook().sheets[self.sheet()].get(row, col).value;
                self.set_status(format!("精度損失：已存 {stored}（原 {text}）"));
            }
            self.remember(
                Repeat::Edit(EditRepeat {
                    text,
                    drow,
                    dcol,
                    row,
                    col,
                }),
                committed,
            );
        }
        committed
    }

    /// 落格共用路徑（`confirm_edit` 與重播）：no-op 檢查、提交、確認鍵移動、
    /// Insert 收尾與公式錯誤回報。
    ///
    /// 無變更（同值或同公式原文）不推歷史，但仍清編輯器並套用移動；重播
    /// 路徑本來就在 Normal，收尾為 no-op。失敗時活頁簿不變、編輯器保留。
    fn commit_cell(&mut self, mut cell: ModelCell, drow: isize, dcol: isize) -> Commit {
        let old = self.workbook().sheets[self.sheet()].get(self.cursor_row, self.cursor_col);
        // #200／#201：填色與字色不是編輯器的輸入；重建既有格時帶上原樣式，
        // `s` 清空內容或輸入新值都不會把樣式洗掉。
        cell.fill = old.fill;
        cell.font_colour = old.font_colour;
        let changed = old != cell;
        // 同公式原文＝no-op：接縫保證快取值已是最新，重輸同式不可能改變檔案
        // 內容，因此不重算、不入棧、不標未存檔（ADR-0013）。
        let same_formula = old.formula.is_some() && old.formula == cell.formula;
        // no-op 不入棧（仍需清緩衝回 Normal，游標可按鍵移動）。
        if !changed || same_formula {
            self.mode = Mode::Normal;
            self.editor = None;
            if drow != 0 || dcol != 0 {
                self.move_cursor(drow, dcol);
            }
            return Commit::default();
        }
        let addr = Address::new(self.sheet(), self.cursor_row, self.cursor_col);
        let a1 = addr.to_a1();
        let sheet = self.sheet();
        let row = self.cursor_row;
        let col = self.cursor_col;
        let outcome = self.commit_reporting(format!("編輯 {a1}"), &[addr], move |state| {
            state.document.workbook_mut().sheets[sheet]
                .set(row, col, cell)
                .map_err(|e| e.to_string())?;
            // 先落格、成功才丟棄（失敗時編輯器與 Insert 原狀保留）。
            state.mode = Mode::Normal;
            state.editor = None;
            if drow != 0 || dcol != 0 {
                state.move_cursor(drow, dcol);
            }
            Ok(())
        });
        // 壞公式可見性：錯誤值一律狀態列一行 + log 檔（重算已由接縫完成）。
        // 這格由本路徑自行回報，所以不進接縫的揭露計數；同一輪其它格有
        // 揭露時接在同一行。`#NAME?` 若是未支援名字造成的，文案指名函數與存檔
        // 承諾（#158），其餘錯誤沿用泛用的一行。
        let cur = self.workbook().sheets[addr.sheet].get(addr.row, addr.col);
        if let crate::model::Value::Error(e) = &cur.value {
            let base = landed_error_message(e, &cur);
            let message = match &outcome.disclosure {
                Some(disclosure) => with_disclosure(base, disclosure),
                None => base,
            };
            self.report_error(message);
        }
        outcome.commit
    }

    /// 範圍編輯的逐格結果（確認與重播共用）：真會改變的格與精度損失格數。
    ///
    /// 每格結果＝[`compose`] 把插入段接在該格錨定內容的開頭（`insert_before`）
    /// 或結尾，再交給 [`ModelCell::from_input`] 重新分類，與單格 Insert 同一套
    /// 規則；渲染層的預覽共用同一個合成函式。同值與同公式原文都是 no-op
    /// （快取值由接縫保證最新，比照 [`AppState::commit_cell`]）。
    ///
    /// 合併的覆蓋格跳過（#172）：內容只存在錨點，選取矩形含整區時只對錨點
    /// 插入，預覽與確認因此看到同一組可寫格。
    fn range_edit_changes(
        &self,
        block: RangeBlock,
        inserted: &str,
        insert_before: bool,
    ) -> (Vec<(usize, usize, ModelCell)>, usize) {
        let mut changes = Vec::new();
        let mut precision = 0usize;
        let sheet = &self.workbook().sheets[self.sheet()];
        for row in block.top..=block.bottom {
            for col in block.left..=block.right {
                if sheet.is_covered(row, col) {
                    continue;
                }
                let old = sheet.get(row, col);
                let base = old.editable_text();
                let composed = compose(&base, inserted, insert_before);
                let mut cell = ModelCell::from_input(&composed);
                // #200／#201：範圍編輯只重建內容，填色與字色跟著目標格留下。
                cell.fill = old.fill;
                cell.font_colour = old.font_colour;
                let same_formula = old.formula.is_some() && old.formula == cell.formula;
                if old == cell || same_formula {
                    continue;
                }
                if cell.loses_precision(&composed) {
                    precision += 1;
                }
                changes.push((row, col, cell));
            }
        }
        (changes, precision)
    }

    /// 套用一次範圍編輯（確認與重播共用）：提交前算完整區，再一次提交。
    ///
    /// `block` 是已夾進表內的目標區域；`finish` 在整區落格成功後（或整區
    /// no-op 時）執行，負責確認路徑的清編輯器、退選取與確認鍵移動。no-op
    /// 不提交、不設「已套用」狀態、不記錄重播（重播暫存器由呼叫端決定）。
    /// 成功才依落格後的值統計公式錯誤並設狀態；失敗時接縫回滾，`finish`
    /// 不執行、區域不留下部分結果。回傳（提交結果、實際變更格數）；變更
    /// 格數 0 即 no-op，確認路徑據此補上 `已套用 0 格`。
    fn apply_range_edit(
        &mut self,
        block: RangeBlock,
        inserted: &str,
        insert_before: bool,
        finish: impl FnOnce(&mut AppState),
    ) -> (Commit, usize) {
        let (changes, precision) = self.range_edit_changes(block, inserted, insert_before);
        let n = changes.len();
        let (rows, cols) = (block.rows(), block.cols());

        // no-op：不提交、不記錄，仍執行呼叫端的收尾。
        if n == 0 {
            finish(self);
            return (Commit::default(), 0);
        }

        let addresses: Vec<(usize, usize)> =
            changes.iter().map(|(row, col, _)| (*row, *col)).collect();
        let label = format!("範圍編輯 {rows}x{cols}");
        let sheet = self.sheet();
        // 這些格由下面的逐格錯誤統計自行回報，不重複進揭露計數（#157）。
        let reported: Vec<Address> = addresses
            .iter()
            .map(|(row, col)| Address::new(sheet, *row, *col))
            .collect();
        let outcome = self.commit_reporting(label, &reported, move |state| {
            for (row, col, cell) in &changes {
                state.document.workbook_mut().sheets[sheet]
                    .set(*row, *col, cell.clone())
                    .map_err(|e| e.to_string())?;
            }
            // 先全部落格成功，才執行收尾（失敗時編輯器與矩形保留）。
            finish(state);
            Ok(())
        });
        let committed = outcome.commit;
        if !committed.pushed {
            return (committed, n);
        }
        // 落格後的值才是最終值（重算已由接縫完成）：錯誤逐筆寫 log。
        let mut errors = 0usize;
        // 錯誤格全是未支援名字造成的 `#NAME?` 時，統計改用與揭露同一組詞
        // （#158）；只要有一格是別的錯誤，就維持泛用的公式錯誤統計。
        let mut unsupported_only = true;
        let mut unsupported: Vec<String> = Vec::new();
        for (row, col) in &addresses {
            let cell = self.workbook().sheets[self.sheet()].get(*row, *col);
            let crate::model::Value::Error(e) = &cell.value else {
                continue;
            };
            errors += 1;
            append_log_line(&format!("WARN 範圍編輯 ({row},{col})：公式錯誤 {e}"));
            let names: Vec<String> = if matches!(e, CellError::Name) {
                cell.formula
                    .as_ref()
                    .map(|formula| formula::unsupported_names(formula.as_str()))
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            if names.is_empty() {
                unsupported_only = false;
                continue;
            }
            for name in names {
                push_unique_name(&mut unsupported, &name);
            }
        }
        let mut notes = Vec::new();
        if errors > 0 {
            if unsupported_only {
                notes.push(format!(
                    "{errors} 格公式不支援：{}",
                    name_list(&unsupported)
                ));
            } else {
                notes.push(format!("{errors} 格公式錯誤"));
            }
        }
        if precision > 0 {
            notes.push(format!("{precision} 格精度損失"));
        }
        let status = if notes.is_empty() {
            format!("已套用 {n} 格")
        } else {
            format!("已套用 {n} 格（{}）", notes.join("、"))
        };
        // 相依格的重算揭露接在同一行，不讓「已套用」洗掉它（#157）。
        let status = match &outcome.disclosure {
            Some(disclosure) => with_disclosure(status, disclosure),
            None => status,
        };
        self.set_status(status);
        (committed, n)
    }

    /// 確認範圍編輯：先在提交前算完整區，再一次提交、一筆 undo（#109）。
    ///
    /// `i`／`a` 的差別只在插入段接在該格錨定內容的哪一側；整區結果都與
    /// 錨定內容相同時不提交、不記錄重播，但仍正常退場並套用確認鍵移動。
    /// 落格失敗時活頁簿由接縫回滾，編輯器與矩形保留（與單格一致）。
    fn confirm_range_edit(&mut self, drow: isize, dcol: isize) -> Commit {
        let Some(block) = self.range_edit else {
            return Commit::default();
        };
        let (rows, cols) = (block.rows(), block.cols());
        let Some(editor) = self.editor.as_ref() else {
            return Commit::default();
        };
        let inserted = editor.inserted_text();
        // 編輯器的錨定端 → 插入側：錨定在插入段之後＝ `i`。
        let insert_before = editor.insert_before().unwrap_or(false);
        let (committed, applied) =
            self.apply_range_edit(block, &inserted, insert_before, |state| {
                state.mode = Mode::Normal;
                state.editor = None;
                state.range_edit = None;
                state.anchor = None;
                if drow != 0 || dcol != 0 {
                    state.move_cursor(drow, dcol);
                }
            });
        // 空確認也是確認：狀態列說 0 格，不留在進入時的範圍訊息。
        if applied == 0 {
            self.set_status("已套用 0 格".to_string());
        }
        // 重播記插入側（`Before`＝`i`），與編輯器的錨定端相反。
        let side = if insert_before {
            Side::Before
        } else {
            Side::After
        };
        self.remember(
            Repeat::RangeEdit {
                rows,
                cols,
                text: inserted,
                side,
            },
            committed,
        );
        committed
    }

    /// 取消編輯：丟棄緩衝、原文保留（模型未動）。
    ///
    /// 範圍編輯取消回 Visual 且保留選取（`anchor` 不動）；單格回 Normal 停留。
    /// 矩形一律清掉。
    pub fn cancel_edit(&mut self) {
        self.paste_unconfirmed = false;
        let was_range = self.range_edit.take().is_some();
        self.editor = None;
        self.mode = if was_range {
            Mode::Visual
        } else {
            Mode::Normal
        };
        // 矩形一律清掉；前綴已由輸入接縫清，anchor 不動，選取因此保留。
        if was_range {
            // 進入訊息只屬於工作階段；取消後不留過期的「範圍編輯」。
            self.status_message = None;
        }
    }

    /// Insert 單鍵（永不離開主迴圈；`Ctrl-C` 為取消非離開）。
    fn handle_insert_key(&mut self, code: KeyCode, mods: KeyModifiers) {
        // 貼上工作階段：未確認前裸 `Esc` 取消（#38／US4、US21）；一般 Insert
        // 的 `Esc` 仍走既有按鍵表的確認停留。
        if code == KeyCode::Esc && mods.is_empty() && self.paste_unconfirmed {
            self.cancel_edit();
            return;
        }
        let Some(action) = translate_insert(code, mods) else {
            return;
        };
        // Insert ⇔ `Some`（ADR-0014）；防禦 fallback 只為讓主迴圈不 panic。
        debug_assert!(self.editor.is_some(), "Insert 模式必擁有編輯器（ADR-0014）");
        let Some(editor) = self.editor.as_mut() else {
            return;
        };
        match editor.apply(action) {
            ApplyOutcome::Edited => {}
            ApplyOutcome::Rejected(reason) => self.set_status(reason.message().to_string()),
            ApplyOutcome::Confirm(mv) => {
                let (drow, dcol) = match mv {
                    ConfirmMove::Stay => (0, 0),
                    ConfirmMove::Down => (1, 0),
                    ConfirmMove::Right => (0, 1),
                };
                self.confirm_edit(drow, dcol);
            }
            ApplyOutcome::Cancel => self.cancel_edit(),
        }
    }

    /// 進入命令列 / 搜尋輸入（Visual 先退選取；緩衝清空）。
    fn enter_cmd_input(&mut self, mode: Mode) {
        debug_assert!(mode.is_cmd_input());
        // `:` 從 Visual 進入時記下已擴張的選取（`:merge`／`:unmerge` 需要）；
        // 輸入本身仍照既有契約退出 Visual（#170）。
        self.cmdline_bounds = (mode == Mode::CommandLine && self.mode == Mode::Visual).then(|| {
            let (top, left, bottom, right) = self.selection_footprint().bounds();
            MergeRect::new(top, left, bottom, right)
        });
        if self.mode == Mode::Visual {
            self.exit_visual();
        }
        self.mode = mode;
        self.cmd_buffer.clear();
        self.cmd_cursor = 0;
    }

    /// 進入搜尋輸入（`/`）。
    pub fn enter_search(&mut self) {
        self.enter_cmd_input(Mode::Search);
    }

    /// 當前工作表的值命中（列主序；空查詢回空）。
    ///
    /// 不敏感（預設）時兩邊做 Unicode 小寫再比對（ADR-0027）：不正規化、不套
    /// locale、非完整 case folding。
    fn search_matches(&self, query: &str) -> Vec<(usize, usize)> {
        let mut out = Vec::new();
        if query.is_empty() {
            return out;
        }
        let ws = match self.workbook().sheets.get(self.sheet()) {
            Some(ws) => ws,
            None => return out,
        };
        let needle = if self.case_sensitive {
            query.to_string()
        } else {
            query.to_lowercase()
        };
        for ((row, col), cell) in ws.iter_cells() {
            let text = crate::ui::cell_text(cell);
            let text = if self.case_sensitive {
                text
            } else {
                text.to_lowercase()
            };
            if text.contains(&needle) {
                out.push((row, col));
            }
        }
        out.sort();
        out
    }

    /// 內容世代遞增（#162）：任何可能改變顯示文字的活頁簿變更都走這裡。
    ///
    /// 只擋命中快取，不是檔案內容或復原狀態的一部分；溢位回繞只會多一次
    /// 重算，不會產生錯誤命中。
    fn mark_content_changed(&mut self) {
        self.content_revision = self.content_revision.wrapping_add(1);
    }

    /// 保證命中快取對應目前的查詢、大小寫、作用表與內容世代（#162）。
    ///
    /// 失效鍵任一不符才重掃已用格；每幀繪製只查這組常數比較。
    fn ensure_search_cache(&mut self) {
        let Some(query) = self.search_query.as_deref() else {
            self.search_cache = SearchHitCache::default();
            return;
        };
        let valid = self.search_cache.key.as_ref().is_some_and(|key| {
            key.query == query
                && key.case_sensitive == self.case_sensitive
                && key.sheet == self.sheet()
                && key.content_revision == self.content_revision
        });
        if valid {
            return;
        }
        #[cfg(test)]
        self.search_scans.set(self.search_scans.get() + 1);
        let hits = self.search_matches(query);
        let key = SearchHitKey {
            query: query.to_string(),
            case_sensitive: self.case_sensitive,
            sheet: self.sheet(),
            content_revision: self.content_revision,
        };
        self.search_cache = SearchHitCache {
            key: Some(key),
            hits,
        };
    }

    /// 目前快取的命中序列；呼叫端先跑 [`Self::ensure_search_cache`]。
    fn cached_hits(&self) -> &[(usize, usize)] {
        if self.search_cache.key.is_some() {
            &self.search_cache.hits
        } else {
            &[]
        }
    }

    /// 要畫出來的命中格（#202）：Esc 清除後回空切片，`ui` 不需要知道旗標。
    fn visible_hits(&self) -> &[(usize, usize)] {
        if self.search_highlight {
            self.cached_hits()
        } else {
            &[]
        }
    }

    /// 命中快取重算次數（測試查詢；#162 的「不每幀重掃」契約）。
    #[cfg(test)]
    pub fn search_scan_count(&self) -> usize {
        self.search_scans.get()
    }

    /// 執行搜尋（`Enter`）：首命中跳轉（含游標後繞回），無命中提示不跳。
    fn run_search(&mut self, query: &str) -> bool {
        let q = query.to_string();
        self.cmd_buffer.clear();
        self.cmd_cursor = 0;
        self.mode = Mode::Normal;
        if q.is_empty() {
            // 空查詢沿用原語義：只關輸入列，不動已提交查詢（#162）。
            return false;
        }
        self.search_query = Some(q.clone());
        self.seek_search(&q);
        false
    }

    /// 以查詢重算首命中並跳轉（`Enter` 與 Normal `Alt+C` 共用，#122）。
    ///
    /// 命中：游標（含）之後首個，否則繞回第一；無命中：游標不動並提示。
    fn seek_search(&mut self, q: &str) {
        // #202：會跳轉的搜尋動作恢復命中高亮（Enter／Alt+C 共用）。
        self.search_highlight = true;
        self.ensure_search_cache();
        let target = {
            let hits = self.cached_hits();
            if hits.is_empty() {
                None
            } else {
                let pos = hits
                    .iter()
                    .position(|(r, c)| (*r, *c) >= (self.cursor_row, self.cursor_col))
                    .unwrap_or(0);
                Some((pos, hits.len(), hits[pos]))
            }
        };
        let Some((pos, len, (nr, nc))) = target else {
            self.set_status(format!("無命中：{q}"));
            return;
        };
        self.move_cursor_to(nr, nc);
        let status = self.hit_status(q, pos, len);
        self.set_status(status);
    }

    /// 命中訊息（`搜尋「q」(aa) x/y`；`Enter`、`Alt+C`、`n`／`N` 共用，#122）。
    fn hit_status(&self, q: &str, index: usize, len: usize) -> String {
        format!(
            "搜尋「{q}」({}) {}/{}",
            crate::ui::case_marker(self.case_sensitive),
            index + 1,
            len
        )
    }

    /// 搜尋大小寫模式訊息（`:set case`／無查詢的 `Alt+C`）。
    fn case_status(&self) -> String {
        format!(
            "大小寫敏感：{}",
            if self.case_sensitive { "開" } else { "關" }
        )
    }

    /// `Alt+C` 在 Normal：翻轉大小寫並以已提交查詢立即重算（#122）。
    ///
    /// 無已提交查詢時只顯示模式；有查詢時走與 `Enter` 相同的定位規則。
    fn toggle_search_case(&mut self) {
        self.case_sensitive = !self.case_sensitive;
        match self.search_query.clone() {
            Some(q) => self.seek_search(&q),
            None => {
                let status = self.case_status();
                self.set_status(status);
            }
        }
    }

    /// 設定搜尋大小寫敏感（`:set case on|off`；只設定不重算，#122）。
    fn set_case_sensitive(&mut self, sensitive: bool) {
        self.case_sensitive = sensitive;
        let status = self.case_status();
        self.set_status(status);
    }

    /// `n`/`N` 走訪（`dir = +1/-1`，含繞回；游標不在命中上則就近接續）。
    pub fn search_step(&mut self, dir: isize) {
        if self.mode == Mode::Visual {
            self.exit_visual();
        }
        let q = match &self.search_query {
            Some(q) => q.clone(),
            None => {
                self.set_status("無搜尋，先用 / 搜尋".to_string());
                return;
            }
        };
        // #202：`n`／`N` 是會跳轉的搜尋動作，恢復命中高亮。
        self.search_highlight = true;
        self.ensure_search_cache();
        let step = {
            let hits = self.cached_hits();
            if hits.is_empty() {
                None
            } else {
                let len = hits.len();
                let next = match hits
                    .iter()
                    .position(|(r, c)| (*r, *c) == (self.cursor_row, self.cursor_col))
                {
                    Some(i) => (i as isize + dir).rem_euclid(len as isize) as usize,
                    None => {
                        if dir >= 0 {
                            hits.iter()
                                .position(|(r, c)| (*r, *c) > (self.cursor_row, self.cursor_col))
                                .unwrap_or(0)
                        } else {
                            hits.iter()
                                .rposition(|(r, c)| (*r, *c) < (self.cursor_row, self.cursor_col))
                                .unwrap_or(len - 1)
                        }
                    }
                };
                Some((next, len, hits[next]))
            }
        };
        let Some((next, len, (nr, nc))) = step else {
            self.set_status(format!("無命中：{q}"));
            return;
        };
        self.move_cursor_to(nr, nc);
        let status = self.hit_status(&q, next, len);
        self.set_status(status);
    }

    /// 進入命令列（`:`）。
    pub fn enter_command(&mut self) {
        self.enter_cmd_input(Mode::CommandLine);
    }

    /// 取消命令列 / 搜尋輸入（緩衝丟棄，回 Normal 停留）。
    fn cancel_cmdline(&mut self) {
        self.cmd_buffer.clear();
        self.cmd_cursor = 0;
        self.cmdline_bounds = None;
        self.mode = Mode::Normal;
    }

    /// 刪除目前存檔目標的暫存檔；刪不掉只寫 log，不翻轉已完成的動作（#153）。
    fn clear_current_autosave(&self) {
        if let Some(path) = self.document.save_target() {
            self.clear_autosave_at(path);
        }
    }

    /// 刪除指定目標的暫存檔；缺檔視成功，失敗只寫 log（#153）。
    fn clear_autosave_at(&self, path: &Path) {
        if let Err(err) = crate::io::clear_autosave(path) {
            log_autosave_clear_failure(path, &err.to_string());
        }
    }

    /// `:w`／`:wq` 的唯一存檔邊緣（#192）：請求 → 判定 → 寫出。
    ///
    /// `Wrote` 是唯一「寫出成功」的答案（`:wq` 只在這裡離開）；`Warned` 是
    /// 只揭露；`Refused` 是拒絕或寫入失敗（兩者都沒有寫出）。
    fn exec_save(&mut self, request: SaveRequest) -> SaveEdge {
        match SavePlan::prepare(&mut self.document, request, self.content_revision) {
            Prepared::Refused(refusal) => {
                self.report_error(save_refusal_message(refusal));
                SaveEdge::Refused
            }
            Prepared::Disclosed(disclosure) => {
                // `prepare` 只會在真的會丟東西時回 Content，來源版本一定有句。
                let message = save_disclosure_message(disclosure);
                debug_assert!(message.is_some(), "a disclosure always has a message");
                if let Some(message) = message {
                    self.set_status(message);
                }
                SaveEdge::Warned
            }
            Prepared::Ready(plan) => match plan.execute(&mut self.document) {
                Ok(saved) => {
                    self.settle_save(saved);
                    SaveEdge::Wrote
                }
                Err(err) => {
                    self.report_error(err.to_string());
                    SaveEdge::Refused
                }
            },
        }
    }

    /// `exec_save` 存檔成功的結算（#192）：狀態列與 log 留在畫面層。
    fn settle_save(&mut self, saved: Saved) {
        // 舊目標的清除失敗只寫 log（#153）；新目標的失敗另外加註。
        if let Some((old, reason)) = &saved.previous_cleanup_failed {
            log_autosave_clear_failure(old, reason);
        }
        // `:w` 成功重置自動暫存節奏，並把失敗／未命名提示重新計數。
        self.last_autosave_tick = SystemTime::now();
        self.autosave_failure_reason = None;
        self.autosave_unnamed_prompted = false;
        match &saved.autosave_clear_failed {
            None => self.set_status(format!("已存檔 {}", saved.target.display())),
            Some(reason) => {
                log_autosave_clear_failure(&saved.target, reason);
                self.set_status(format!(
                    "已存檔 {}（暫存檔清除失敗）",
                    saved.target.display()
                ));
            }
        }
    }

    /// 測試用的一次性存檔入口（#192）：production 的 `:w` 只剩 [`Self::exec_save`]。
    ///
    /// `src/tests/document.rs` 的既有 setup 呼叫 `state.save()` 且該檔是「一個
    /// 字都不改」的行為契約，所以這裡保留一個 `#[cfg(test)]` 相容包裝；它不在
    /// release binary 裡，也不是旁路——遇到揭露就再判定一次（等於使用者連按
    /// 兩次 `:w`），仍然經過 `prepare`。
    #[cfg(test)]
    pub(crate) fn save(&mut self) -> Result<(), String> {
        let request = SaveRequest {
            target: None,
            encoding: None,
        };
        for _ in 0..2 {
            match self.exec_save(request.clone()) {
                SaveEdge::Wrote => return Ok(()),
                SaveEdge::Warned => {}
                SaveEdge::Refused => break,
            }
        }
        Err(self
            .status_message
            .clone()
            .unwrap_or_else(|| "存檔被拒".to_string()))
    }

    /// 自動暫存 production tick（#153）。
    ///
    /// `main::run_loop` 每輪以 `SystemTime::now()` 呼叫；這是自動暫存的唯一
    /// 入口。距上次 tick（session／換文件／`:w` 成功）滿 60 秒才檢查一次；
    /// 只有 `is_dirty()` 才寫，且只寫已提交的活頁簿（Insert 編輯緩衝不在此）。
    /// 到期而乾淨也算過了；失敗等下一個到期 tick 再試；不補寫。
    ///
    /// 失敗：狀態列一次 `自動暫存失敗：<原因>`＋log，同原因不重複洗版；
    /// 不動 `[+]`（`is_dirty()` 仍是唯一答案）、不動存檔基準。成功只寫 log。
    /// 未命名文件第一次「該存而未存」提示一次，不寫檔。
    pub(crate) fn autosave_tick(&mut self, now: SystemTime) {
        // #154：當機還原待決期間計時器暫停；解析成功後由換文件接縫重新起算。
        if self.recovery.is_some() {
            return;
        }
        if !crate::io::autosave_due(self.last_autosave_tick, now) {
            return;
        }
        self.last_autosave_tick = now;
        if !self.is_dirty() {
            return;
        }
        let Some(path) = self.document.save_target().map(Path::to_path_buf) else {
            if !self.autosave_unnamed_prompted {
                self.autosave_unnamed_prompted = true;
                self.set_status("未命名：不自動暫存（先用 :w 指定檔名）".to_string());
            }
            return;
        };
        match crate::io::save_autosave(self.workbook(), &path) {
            Ok(autosave) => {
                self.autosave_failure_reason = None;
                append_log_line(&format!("INFO 自動暫存 {}", autosave.display()));
            }
            Err(err) => self.report_autosave_failure(&err.to_string()),
        }
    }

    /// 自動暫存失敗（#153）：每次嘗試都寫 log，狀態列同一原因只報一次。
    ///
    /// 這不是 [`Self::report_error`]：失敗不動 `[+]` 也不動存檔基準，狀態列
    /// 只在原因改變（或成功後再失敗）時重新報告，避免每分鐘洗版。
    fn report_autosave_failure(&mut self, reason: &str) {
        append_log_line(&format!("ERROR 自動暫存失敗：{reason}"));
        if self.autosave_failure_reason.as_deref() != Some(reason) {
            self.autosave_failure_reason = Some(reason.to_string());
            self.set_status(format!("自動暫存失敗：{reason}"));
        }
    }

    /// 唯一的文件安裝者（#184）：換上 `Document`、重設屬於舊文件的工作階段
    /// 狀態，並在 `forced` 時清被丟棄文件的暫存檔。
    ///
    /// 六條進入文件的路徑（啟動、`:e`、`:new <路徑>`、`:new`、當機還原取回、
    /// 當機還原另存）都只描述事實，換文件要重設什麼只有這一處；啟動的空白
    /// 文件是佔位安裝，不另算第七條入口。文件識別
    /// （活頁簿、作用中工作表、存檔目標、寫出慣例、基準、髒快取）與兩種存檔
    /// 揭露全部由 [`Document::install`] 一次換上；這裡只碰工作階段。
    ///
    /// 換文件本身不入復原棧，故清空 undo／redo 與編輯階段狀態。剪貼簿、搜尋
    /// 字串、vim 與自動換行開關不屬於文件，一律保留。
    ///
    /// `forced`（`:e!`／`:new!`）是明示丟棄：只有安裝成功後才清被丟棄文件的
    /// 暫存檔；同路徑 `:e!` 的新舊目標相同，清的就是那條路徑本身。非強制
    /// 安裝不動任何暫存檔。呼叫端必須在載入成功之後才呼叫，失敗時這裡不會
    /// 執行，所以目前文件與暫存檔都原封不動（#155）。
    fn install_document(&mut self, install: Install, forced: Forced) {
        let discarded = self.document.save_target().map(Path::to_path_buf);
        self.document = Document::install(install);
        // #162：換文件是新的內容世代；已提交查詢保留，命中集合重算。
        self.mark_content_changed();
        // 載入一律從 A1 起（文件安裝時作用中工作表已是第 0 張）；A1 不可能
        // 被覆蓋（覆蓋格之上必有左上錨點），仍走吸附入口，讓「游標只停錨點」
        // 只有一個落點實作（#171）。
        self.move_cursor_to(0, 0);
        self.mode = Mode::Normal;
        // 自動暫存從換文件起算；失敗與未命名提示屬於舊文件，一併重設（#153）。
        self.last_autosave_tick = SystemTime::now();
        self.autosave_failure_reason = None;
        self.autosave_unnamed_prompted = false;
        self.undo_stack.clear();
        self.redo_stack.clear();
        // #195：書籤跟著文件存在；換文件即清空。
        self.marks = Marks::default();
        self.editor = None;
        self.range_edit = None;
        self.anchor = None;
        self.cmdline_bounds = None;
        self.repeat = None;
        self.paste_unconfirmed = false;
        self.viewport = crate::ui::viewport::Viewport::default();
        self.mouse_geometry = crate::ui::viewport::HitGeometry::default();
        // 強制換文件＝明示丟棄：安裝成功後才清被丟棄文件的暫存檔；刪不掉
        // 只寫 log（#155）。
        if forced == Forced::Yes
            && let Some(path) = discarded
        {
            self.clear_autosave_at(&path);
        }
    }

    /// 套用已准入的計畫（#135）；載入主檔前先做當機還原檢查（#154）。
    ///
    /// 路徑級檢查（檔名、存在、目錄、存檔目標、父目錄）已由
    /// [`crate::admission`] 完成；這裡先查目標路徑的暫存檔：需要還原就只進
    /// [`RecoveryPending`]，不載主檔、不換文件；否則才交給
    /// [`AppState::apply_admitted_now`]。目標等於目前文件的存檔目標時不查
    /// （同路徑是 `:e!` 的既有語義，不進 modal）。
    ///
    /// `forced` 是這次換文件是否為 `:e!`／`:new!`：強制換文件等於明示丟棄，
    /// 只有 [`Self::install_document`] 在安裝成功後才清被丟棄文件（同路徑
    /// 則是自己）的暫存檔；失敗不動任何檔案（#155）。
    pub(crate) fn apply_admitted(
        &mut self,
        admitted: Admitted,
        encoding: EncodingChoice,
        forced: Forced,
    ) -> Result<(), crate::load::LoadError> {
        let target = admitted.path().to_path_buf();
        let same_target = self.document.save_target() == Some(target.as_path());
        if !same_target && let Some(info) = crate::io::check_recovery(&target) {
            self.recovery = Some(RecoveryPending {
                admitted,
                encoding,
                info,
                error: None,
                forced,
                save_as: None,
            });
            return Ok(());
        }
        if !same_target {
            // 暫存檔存在但不需要還原（主檔較新，或暫存時間讀不到）：不提示、
            // 不刪，只寫 log；孤兒／過期暫存檔沒有清理機制（#155）。
            let autosave = crate::io::autosave_path_for(&target);
            if autosave.exists() {
                append_log_line(&format!("INFO 略過暫存檔：{}", autosave.display()));
            }
        }
        self.apply_admitted_now(admitted, encoding, forced)
    }

    /// 套用已准入的計畫：讀取既有檔或換成新檔；失敗不動目前文件。
    ///
    /// 呼叫端負責當機還原檢查（#154）；`:e!` 同路徑不進 modal，載入主檔後
    /// 也直接走這裡。`forced` 只影響安裝成功後的暫存檔清掃（#155）。`encoding`
    /// 是這次開啟的 CSV 檔案編碼（#138），只有 `Admitted::Open` 會用到。讀取
    /// 器的解析細節寫 log，狀態列只放一級原因。
    fn apply_admitted_now(
        &mut self,
        admitted: Admitted,
        encoding: EncodingChoice,
        forced: Forced,
    ) -> Result<(), crate::load::LoadError> {
        match admitted {
            Admitted::Open(path) => {
                let loaded =
                    crate::io::load_workbook_with_encoding(&path, encoding).inspect_err(|e| {
                        if let Some(detail) = e.log_detail() {
                            append_log_line(&format!(
                                "ERROR 開啟失敗：{}：{detail}",
                                path.display()
                            ));
                        }
                    })?;
                let status = opened_status(&path, &loaded.summary, loaded.encoding);
                let notice = source_disclosure_for(&path, &loaded);
                let convention = loaded.write_convention.unwrap_or_default();
                self.install_document(
                    Install::opened(loaded.workbook, path, convention, notice),
                    forced,
                );
                // #165、#169：揭露版本已由 `notice` 隨文件安裝定案（不從
                // 存檔目標推導）；這裡只負責狀態列。
                self.set_status(status);
            }
            Admitted::New(path) => {
                let status = format!("新檔：{}", path.display());
                self.install_document(Install::blank(Some(path)), forced);
                self.set_status(status);
            }
        }
        Ok(())
    }

    /// 無路徑的 `:new`（#92）：換成未命名空白簿。
    ///
    /// `forced`（`:new!`）成功後清舊文件的暫存檔：強制換文件等於明示丟棄（#155）。
    pub(crate) fn new_untitled(&mut self, forced: Forced) {
        self.install_document(Install::blank(None), forced);
        self.set_status("新檔：未命名".to_string());
    }

    /// 准入後套用（#135）：`:e` 與 `:new` 共用；拒絕與讀取失敗都只寫狀態列。
    ///
    /// `Admitted::New` 不讀檔，套用不會失敗；錯誤只可能來自 `Open` 的讀取。
    /// `encoding` 只隨著 `:e` 的 `++enc=` 進來（`:new` 不適用，傳 `Auto`）。
    /// `forced` 是 `!` 變體：成功後清舊文件的暫存檔（#155）。
    fn admit_and_apply(
        &mut self,
        path: &Path,
        intent: Intent,
        encoding: EncodingChoice,
        forced: Forced,
    ) {
        match admission::admit(path, intent) {
            Ok(admitted) => {
                if let Err(err) = self.apply_admitted(admitted, encoding, forced) {
                    self.report_error(format!("開啟失敗：{}：{err}", path.display()));
                }
            }
            Err(refusal) => self.report_error(refusal_status(path, &refusal)),
        }
    }

    /// `:set` 子命令（`vim on|off`、`mouse on|off`，空白寬容）。
    fn exec_set(&mut self, rest: &str) {
        match rest.split_whitespace().collect::<Vec<_>>().as_slice() {
            ["vim", "on"] => self.set_vim(true),
            ["vim", "off"] => self.set_vim(false),
            ["mouse", "on"] => self.set_mouse(true),
            ["mouse", "off"] => self.set_mouse(false),
            ["case", "on"] => self.set_case_sensitive(true),
            ["case", "off"] => self.set_case_sensitive(false),
            _ => {
                self.report_error(
                    "用法：:set vim on|off | :set mouse on|off | :set case on|off".to_string(),
                );
            }
        }
    }

    /// `:sheetnew <名稱>`：新增工作表並切過去（名可含空格；不支援引號）。
    fn exec_sheet_new(&mut self, rest: &str) {
        let name = rest.trim();
        if name.is_empty() {
            self.report_error("用法：:sheetnew <名稱>".to_string());
            return;
        }
        self.add_sheet(name);
    }

    /// 解析 1 基工作表序號並驗證範圍；錯誤走狀態列，回 `None`。
    fn sheet_ordinal_arg(&mut self, token: &str) -> Option<usize> {
        match token.parse::<usize>() {
            Ok(n) if n >= 1 && n <= self.document.sheet_count() => Some(n),
            Ok(n) => {
                self.report_error(format!("工作表 {n} 不存在"));
                None
            }
            Err(_) => {
                self.report_error(format!("工作表編號必須是數字：{token}"));
                None
            }
        }
    }

    /// 取出恰好 `N` 個 1 基工作表索引；數量不符或任一非法即報錯回 `None`。
    fn sheet_ordinals<const N: usize>(&mut self, rest: &str, usage: &str) -> Option<[usize; N]> {
        let mut tokens = rest.split_whitespace();
        let mut ordinals = [0usize; N];
        for slot in &mut ordinals {
            let Some(token) = tokens.next() else {
                self.report_error(usage.to_string());
                return None;
            };
            *slot = self.sheet_ordinal_arg(token)?;
        }
        if tokens.next().is_some() {
            self.report_error(usage.to_string());
            return None;
        }
        Some(ordinals)
    }

    /// `:sheetrename <索引> <名稱>`：1 基索引；名稱可含空格。
    fn exec_sheet_rename(&mut self, rest: &str) {
        const USAGE: &str = "用法：:sheetrename <索引> <名稱>";
        let Some((token, name)) = rest.split_once(char::is_whitespace) else {
            self.report_error(USAGE.to_string());
            return;
        };
        let name = name.trim();
        if name.is_empty() {
            self.report_error(USAGE.to_string());
            return;
        }
        let Some(index) = self.sheet_ordinal_arg(token) else {
            return;
        };
        self.rename_sheet(index - 1, name);
    }

    /// `:sheetdelete <索引>`：1 基索引；末表由 model 拒絕。
    fn exec_sheet_delete(&mut self, rest: &str) {
        let Some([index]) = self.sheet_ordinals(rest, "用法：:sheetdelete <索引>") else {
            return;
        };
        self.delete_sheet(index - 1);
    }

    /// `:sheetmove <起點> <終點>`：1 基位置；終點為移動後位置。
    fn exec_sheet_move(&mut self, rest: &str) {
        let Some([from, to]) = self.sheet_ordinals(rest, "用法：:sheetmove <起點> <終點>")
        else {
            return;
        };
        self.move_sheet(from - 1, to - 1);
    }

    /// `:mark <a-z>`（#195）：在游標格設定；不經 Vim 開關。
    fn exec_mark(&mut self, rest: &str) {
        match parse_mark_letter(rest) {
            Some(letter) => self.set_mark(letter),
            None => self.report_error("用法：:mark <a-z>".to_string()),
        }
    }

    /// `:delmark <a-z>`（#195）：移除；未設定時報錯，不寫 log 以外狀態。
    fn exec_delmark(&mut self, rest: &str) {
        let Some(letter) = parse_mark_letter(rest) else {
            self.report_error("用法：:delmark <a-z>".to_string());
            return;
        };
        if self.marks.clear(letter) {
            self.set_status(format!("已刪除書籤 {letter}"));
        } else {
            self.report_error(format!("書籤 {letter} 未設定"));
        }
    }

    /// `:marks`（#195）：開唯讀書籤清單；有參數是用法錯誤。
    fn exec_marks(&mut self, rest: &str) {
        if rest.is_empty() {
            self.open_marks();
        } else {
            self.report_error("用法：:marks（無參數）".to_string());
        }
    }

    /// 執行命令列（回傳是否離開主迴圈；執行前一律回 Normal 清緩衝）。
    fn exec_command(&mut self, raw: &str) -> bool {
        let cmd = raw.trim().to_string();
        let cmdline_bounds = self.cmdline_bounds.take();
        self.cmd_buffer.clear();
        self.cmd_cursor = 0;
        self.mode = Mode::Normal;
        if cmd.is_empty() {
            return false;
        }
        let (head, rest) = match cmd.split_once(char::is_whitespace) {
            Some((h, r)) => (h.to_string(), r.trim().to_string()),
            None => (cmd.clone(), String::new()),
        };
        let Some(command) = ColonCommand::parse(&head) else {
            self.report_error(format!("未知命令：{cmd}"));
            return false;
        };
        match command {
            ColonCommand::Open | ColonCommand::OpenForce => {
                match parse_open_args(&rest) {
                    Err(message) => self.report_error(message),
                    Ok((encoding, path)) => {
                        if command == ColonCommand::Open && self.is_dirty() {
                            self.report_error("未存檔變更，先 :w 存檔或 :e! 強制開啟".to_string());
                        } else {
                            self.admit_and_apply(
                                Path::new(path),
                                Intent::Open,
                                encoding,
                                Forced::from_bang(command == ColonCommand::OpenForce),
                            );
                        }
                    }
                }
                false
            }
            ColonCommand::New | ColonCommand::NewForce => {
                if command == ColonCommand::New && self.is_dirty() {
                    self.report_error("未存檔變更，先 :w 存檔或 :new! 強制".to_string());
                } else if rest.is_empty() {
                    self.new_untitled(Forced::from_bang(command == ColonCommand::NewForce));
                } else {
                    self.admit_and_apply(
                        Path::new(&rest),
                        Intent::New,
                        EncodingChoice::Auto,
                        Forced::from_bang(command == ColonCommand::NewForce),
                    );
                }
                false
            }
            ColonCommand::Write | ColonCommand::WriteQuit => {
                // #166：`[++enc=<編碼>] [路徑]`；省略路徑時寫回目前存檔目標。
                let (encoding, path) = match parse_write_args(&rest) {
                    Ok(parsed) => parsed,
                    Err(message) => {
                        self.report_error(message);
                        return false;
                    }
                };
                // #192：判定、揭露、寫出與拒絕全都收在 `exec_save`；`:wq`
                // 只有在真的寫出（`Wrote`）後才離開。
                let edge = self.exec_save(SaveRequest {
                    target: path.map(PathBuf::from),
                    encoding,
                });
                command == ColonCommand::WriteQuit && edge == SaveEdge::Wrote
            }
            ColonCommand::Background | ColonCommand::Foreground => {
                // #200／#201：裸命令只報告游標格樣式；帶參數才提交。`:`
                // 從 Visual 進入時選取已退、矩形記在 `cmdline_bounds`。
                let kind = if command == ColonCommand::Background {
                    StyleKind::Fill
                } else {
                    StyleKind::Font
                };
                if rest.is_empty() {
                    self.exec_style(kind, None, cmdline_bounds, false);
                } else {
                    self.exec_style(kind, Some(&rest), cmdline_bounds, true);
                }
                false
            }
            ColonCommand::Freeze => {
                self.exec_freeze(&rest);
                false
            }
            ColonCommand::Merge | ColonCommand::Unmerge => {
                if rest.is_empty() {
                    if command == ColonCommand::Merge {
                        self.exec_merge(cmdline_bounds);
                    } else {
                        self.exec_unmerge(cmdline_bounds);
                    }
                } else {
                    self.report_error(format!("用法：:{head}（無參數）"));
                }
                false
            }
            ColonCommand::FillSeries => {
                if rest.is_empty() {
                    self.exec_fill(cmdline_bounds);
                } else {
                    self.report_error(format!("用法：:{head}（無參數）"));
                }
                false
            }
            ColonCommand::Quit => {
                if self.is_dirty() {
                    self.report_error("未存檔變更，先 :w 存檔或 :wq 存檔離開".to_string());
                    false
                } else {
                    self.clear_current_autosave();
                    true
                }
            }
            ColonCommand::QuitForce => {
                self.clear_current_autosave();
                true
            }
            // #199：`:help` 是 `?` 的別名，開同一個全螢幕一覽、不產生
            // 狀態列訊息；帶參數一律用法錯誤（`:help <關鍵字>` 留給未來）。
            ColonCommand::Help => {
                if rest.is_empty() {
                    self.open_help();
                } else {
                    self.report_error("用法：:help".to_string());
                }
                false
            }
            ColonCommand::Set => {
                self.exec_set(&rest);
                false
            }
            ColonCommand::SheetNew => {
                self.exec_sheet_new(&rest);
                false
            }
            ColonCommand::SheetRename => {
                self.exec_sheet_rename(&rest);
                false
            }
            ColonCommand::SheetDelete => {
                self.exec_sheet_delete(&rest);
                false
            }
            ColonCommand::SheetMove => {
                self.exec_sheet_move(&rest);
                false
            }
            ColonCommand::Mark => {
                self.exec_mark(&rest);
                false
            }
            ColonCommand::Delmark => {
                self.exec_delmark(&rest);
                false
            }
            ColonCommand::Marks => {
                self.exec_marks(&rest);
                false
            }
            ColonCommand::Autofit => {
                if rest.is_empty() {
                    self.autofit_used_range();
                } else {
                    self.report_error("用法：:g=（無參數）".to_string());
                }
                false
            }
        }
    }

    /// 在命令列／搜尋文字游標處插入一個字元並推進游標。
    fn insert_cmd_char(&mut self, ch: char) {
        self.cmd_buffer.insert(self.cmd_cursor, ch);
        self.cmd_cursor += 1;
    }

    /// 命令列類輸入列共用的文字編輯：字元、Backspace、左右移動。
    ///
    /// `text`／`cursor` 是呼叫端的緩衝與文字游標；回傳 `false` 表示這個動作
    /// 不是純編輯——`Confirm`／`Cancel`／`ToggleCase` 的效果因呼叫端而異，
    /// 留在各自的 handler。
    fn apply_text_edit(text: &mut Vec<char>, cursor: &mut usize, action: &CmdlineAction) -> bool {
        match action {
            CmdlineAction::Type(ch) => {
                text.insert(*cursor, *ch);
                *cursor += 1;
            }
            CmdlineAction::Backspace => {
                if *cursor > 0 {
                    *cursor -= 1;
                    text.remove(*cursor);
                }
            }
            CmdlineAction::MoveLeft => {
                *cursor = cursor.saturating_sub(1);
            }
            CmdlineAction::MoveRight => {
                *cursor = (*cursor + 1).min(text.len());
            }
            CmdlineAction::Confirm | CmdlineAction::Cancel | CmdlineAction::ToggleCase => {
                return false;
            }
        }
        true
    }

    /// 命令列單鍵（`Enter` 執行回傳是否離開，其餘永不離開）。
    fn handle_cmdline_key(&mut self, code: KeyCode, mods: KeyModifiers) -> bool {
        let Some(action) = translate_commandline(code, mods) else {
            return false;
        };
        if Self::apply_text_edit(&mut self.cmd_buffer, &mut self.cmd_cursor, &action) {
            return false;
        }
        match action {
            CmdlineAction::Confirm => {
                let text: String = self.cmd_buffer.iter().collect();
                if self.mode == Mode::Search {
                    return self.run_search(&text);
                }
                return self.exec_command(&text);
            }
            CmdlineAction::Cancel => self.cancel_cmdline(),
            // `Alt+C`（#122）：只有搜尋輸入且 Vim 開啟才翻旗標；命令列忽略。
            // 只翻選項、不重算不移動游標，`Enter` 才以新模式執行。
            CmdlineAction::ToggleCase if self.mode == Mode::Search && self.vim_enabled => {
                self.case_sensitive = !self.case_sensitive;
            }
            // 命令列輸入或 vim 關閉：忽略。
            CmdlineAction::ToggleCase => {}
            // 純編輯動作已由 `apply_text_edit` 消費。
            CmdlineAction::Type(_)
            | CmdlineAction::Backspace
            | CmdlineAction::MoveLeft
            | CmdlineAction::MoveRight => {}
        }
        false
    }

    /// 分派翻譯後的 Normal/Visual 動作（#56：兩模式共用一張表）。
    ///
    /// 不讀 `self.mode`；待定數字先由 [`NormalAction::count_use`] 分類、經
    /// [`NumericPrefix::resolve`] 消費一次，arm 只讀 resolved `count`：
    /// `Move`／`WordNext`／`WordPrev` 重複 N 次、`GoBottom` 走
    /// [`AppState::go_absolute`]、`FirstG`／`FirstR`／`FirstC` 保留，其餘與
    /// 未映射鍵丟棄。
    ///
    /// 可重播的變更在執行後經 [`AppState::remember`] 記錄（只有推入復原紀錄才
    /// 更新）；`.` 由 [`AppState::repeat_last`] 在當前位置重播（ADR-0017）。
    fn dispatch_normal_action(&mut self, action: Option<NormalAction>) {
        let usage = action.map_or(CountUse::Discard, NormalAction::count_use);
        let count = self.prefix.resolve(usage);
        match action {
            Some(NormalAction::Move(dr, dc)) => {
                self.move_cursor_repeat(dr, dc, count.unwrap_or(1));
            }
            Some(NormalAction::FirstG) => self.prefix.arm(PendingKey::G),
            Some(NormalAction::GoBottom) => self.go_absolute(true, count),
            Some(NormalAction::RowStart) => self.row_start(),
            Some(NormalAction::RowEnd) => self.row_end(),
            Some(NormalAction::WordNext) => self.word_forward_repeat(count.unwrap_or(1)),
            Some(NormalAction::WordPrev) => self.word_backward_repeat(count.unwrap_or(1)),
            Some(NormalAction::HalfUp) => self.half_page_up(),
            Some(NormalAction::HalfDown) => self.half_page_down(),
            Some(NormalAction::EnterInsertHead) => self.enter_insert(false),
            Some(NormalAction::EnterInsertTail) => self.enter_insert(true),
            Some(NormalAction::ClearAndEdit) => self.enter_insert_cleared(),
            Some(NormalAction::RangeInsertHead) => self.enter_range_insert(false),
            Some(NormalAction::RangeInsertTail) => self.enter_range_insert(true),
            Some(NormalAction::EnterVisual) => self.enter_visual(),
            Some(NormalAction::ExitVisual) => self.exit_visual(),
            Some(NormalAction::Yank) => self.yank(),
            Some(NormalAction::Cut) => {
                // `cut` 自己記錄選取尺寸（命令本身知道，重播走 `cut_range` 不再記錄）。
                self.cut();
            }
            Some(NormalAction::Paste) => {
                // `paste` 自己記錄貼上區域尺寸（命令本身知道；重播不再記錄）。
                self.paste();
            }
            Some(NormalAction::FillSelection) => {
                // 填滿需要選取，只在 Normal 重播的 `.` 不得記住它（ADR-0017）。
                let (top, left, bottom, right) = self.selection_footprint().bounds();
                self.fill_selection((top, left, bottom, right));
            }
            Some(NormalAction::MergeSelection) => {
                let (top, left, bottom, right) = self.selection_footprint().bounds();
                let commit = self.merge_bounds((top, left, bottom, right));
                self.remember(
                    Repeat::Merge {
                        rows: bottom - top + 1,
                        cols: right - left + 1,
                    },
                    commit,
                );
            }
            Some(NormalAction::UnmergeAtCursor) => {
                let bounds = (
                    self.cursor_row,
                    self.cursor_col,
                    self.cursor_row,
                    self.cursor_col,
                );
                let commit = self.unmerge_bounds(bounds);
                self.remember(Repeat::Unmerge { rows: 1, cols: 1 }, commit);
            }
            Some(NormalAction::FirstR) => self.prefix.arm(PendingKey::R),
            Some(NormalAction::FirstC) => self.prefix.arm(PendingKey::C),
            Some(NormalAction::FirstM) => self.prefix.arm(PendingKey::M),
            Some(NormalAction::FirstQuote) | Some(NormalAction::FirstBacktick) => {
                self.prefix.arm(PendingKey::Jump)
            }
            Some(NormalAction::WidenCol) => {
                let commit = self.widen_col();
                self.remember(Repeat::WidenCol, commit);
            }
            Some(NormalAction::NarrowCol) => {
                let commit = self.narrow_col();
                self.remember(Repeat::NarrowCol, commit);
            }
            Some(NormalAction::TallerRow) => {
                let commit = self.taller_row();
                self.remember(Repeat::TallerRow, commit);
            }
            Some(NormalAction::ShorterRow) => {
                let commit = self.shorter_row();
                self.remember(Repeat::ShorterRow, commit);
            }
            Some(NormalAction::ToggleWrap) => self.toggle_wrap(),
            Some(NormalAction::EnterCommand) => self.enter_command(),
            Some(NormalAction::EnterSearch) => self.enter_search(),
            Some(NormalAction::SearchNext) => self.search_step(1),
            Some(NormalAction::SearchPrev) => self.search_step(-1),
            Some(NormalAction::ToggleSearchCase) => self.toggle_search_case(),
            // 開關已於 `handle_key` 的 Ctrl-Alt-O 預攔，此 arm 僅為窮舉。
            Some(NormalAction::ToggleVim) => {}
            Some(NormalAction::Undo) => self.undo(),
            Some(NormalAction::Redo) => self.redo(),
            Some(NormalAction::Repeat) => self.repeat_last(),
            None => {}
        }
    }

    /// 套用第二鍵命令（`g`／`r`／`c`）：count 已由 [`NumericPrefix::resolve`] 消費。
    fn apply_second_key(&mut self, action: SecondKeyAction, count: Option<usize>) {
        match action {
            SecondKeyAction::GoTop => self.go_absolute(false, count),
            SecondKeyAction::NextSheet => self.next_sheet(),
            SecondKeyAction::PrevSheet => self.prev_sheet(),
            SecondKeyAction::AutoFit => {
                let (left, right) = self.autofit_target_bounds();
                let commit = self.autofit_columns(left, right);
                self.remember(
                    Repeat::Autofit {
                        cols: right - left + 1,
                    },
                    commit,
                );
            }
            SecondKeyAction::InsertRowBefore => {
                let commit = self.insert_row_side(Side::Before);
                self.remember(Repeat::InsertRow { side: Side::Before }, commit);
            }
            SecondKeyAction::InsertRowAfter => {
                let commit = self.insert_row_side(Side::After);
                self.remember(Repeat::InsertRow { side: Side::After }, commit);
            }
            SecondKeyAction::DeleteRow => {
                let commit = self.delete_row_at(self.cursor_row);
                self.remember(Repeat::DeleteRow, commit);
            }
            SecondKeyAction::InsertColBefore => {
                let commit = self.insert_col_side(Side::Before);
                self.remember(Repeat::InsertCol { side: Side::Before }, commit);
            }
            SecondKeyAction::InsertColAfter => {
                let commit = self.insert_col_side(Side::After);
                self.remember(Repeat::InsertCol { side: Side::After }, commit);
            }
            SecondKeyAction::DeleteCol => {
                let commit = self.delete_col_at(self.cursor_col);
                self.remember(Repeat::DeleteCol, commit);
            }
            // 書籤是導覽：不提交、不進 undo、不動未存檔變更（#195、ADR-0044 §4）。
            SecondKeyAction::SetMark(letter) => self.set_mark(letter),
            SecondKeyAction::JumpMark(letter) => self.jump_to_mark(letter),
        }
    }

    /// 處理單鍵；回傳 `true` 表示離開主迴圈（`:q`/`:wq`/`Ctrl-C`，裸 `q` 無動作）。
    pub fn handle_key(&mut self, code: KeyCode, mods: KeyModifiers) -> bool {
        // 任何鍵盤輸入都恢復跟隨（ADR-0022）：下一幀推導把視窗拉回游標，
        // 包括不移動游標、不改變任何狀態的鍵。
        self.follow = true;
        // #154、#155 當機還原 modal：`r`／`d`／`s` 三選（`s` 之後是另存
        // 輸入列）；Esc 與其他鍵（含 Ctrl-C、`:q`、`?`、F1、`/`）一律吞掉，
        // 不離開主迴圈、不改模式。
        if self.recovery.is_some() {
            self.handle_recovery_key(code, mods);
            return false;
        }
        let ctrl = mods.contains(KeyModifiers::CONTROL);
        let alt = mods.contains(KeyModifiers::ALT);
        let no_ctrl_alt = !ctrl && !alt;
        // #195／#196 書籤清單覆蓋（`:marks` 全螢幕）：開著時只認關閉鍵、
        // `Enter` 跳轉與移動鍵，其餘鍵（含 `?`／F1／Ctrl-C 與貼上）一律
        // 忽略，不改游標／模式／選取。
        if self.marks_visible {
            self.handle_marks_key(code, mods);
            return false;
        }
        // #85 公式速查覆蓋（全螢幕唯讀）：開著時（含 Insert）只認關閉鍵
        // `Esc`/`q`/`F1` 與捲動鍵，其餘鍵一律忽略且不離開；Insert 開的
        // `Esc` 只關覆蓋、不取消編輯（模式與編輯器本就不動）。
        if self.cheat_sheet_visible {
            self.handle_cheat_sheet_key(code, mods);
            return false;
        }
        // #85 `F1` 開公式速查：Normal／Visual／Insert 皆可；命令列／搜尋
        // 輸入不開。`?` 一覽開著時 `F1` 刻意忽略：一覽的契約是「只認自己的
        // 關閉與捲動鍵，其餘鍵一律忽略」（見下方分支），不是漏接 `F1`，也
        // 不讓 `F1` 在 `?` 上開速查。
        if no_ctrl_alt && self.can_open_cheat_sheet() && matches!(code, KeyCode::F(1)) {
            self.prefix.clear();
            self.open_cheat_sheet();
            return false;
        }
        // Insert 內按鍵（含 Ctrl-C 取消）一律不離開。
        if self.mode == Mode::Insert {
            self.handle_insert_key(code, mods);
            return false;
        }
        // 命令列 / 搜尋輸入（`Enter` 執行可離開，`Esc`/`Ctrl-C` 取消）。
        if self.mode.is_cmd_input() {
            return self.handle_cmdline_key(code, mods);
        }
        // 按鍵綁定一覽覆蓋（#21 全螢幕唯讀）：開著時 `Esc`/`?`/`q` 關閉
        // 且不離開主迴圈；`j/k/↑/↓` 逐列、`Ctrl-D/U` 與 `PageDown/PageUp`
        // 翻半頁、`gg`/`G` 跳首尾、`h/l`（`←/→`、`H/L` 同義）只橫移文字
        // 視窗（#23／#199，Vim 開關無關），偏移夾取不 panic。其餘鍵（含
        // `Ctrl-C` 與 `F1`）一律忽略，不改簿/表/游標/錨點與未存檔旗標。
        // `F1` 在此被吃掉是刻意維持這份契約（#85）。
        if self.help_visible {
            // #199 `g` 待續（`gg` 到頂）：下一個鍵是 `g` 就到頂；不是 `g`
            // 就清掉待續、照常處理該鍵（`g` 後按 `j` 仍捲一列）。
            let g_pending = std::mem::take(&mut self.help_g_pending);
            if g_pending && no_ctrl_alt && matches!(code, KeyCode::Char('g')) {
                self.scroll_help_edge(false);
                return false;
            }
            if code == KeyCode::Esc && !ctrl && !alt {
                self.close_help();
                return false;
            }
            if no_ctrl_alt && matches!(code, KeyCode::Char('?')) {
                self.close_help();
                return false;
            }
            if no_ctrl_alt && matches!(code, KeyCode::Char('q') | KeyCode::Char('Q')) {
                self.close_help();
                return false;
            }
            // #199 `g` 待續與 `G` 到底。
            if no_ctrl_alt && matches!(code, KeyCode::Char('g')) {
                self.help_g_pending = true;
                return false;
            }
            if no_ctrl_alt && matches!(code, KeyCode::Char('G')) {
                self.scroll_help_edge(true);
                return false;
            }
            // #23 逐列捲動（Vim 開關無關；Shift 大小寫皆認）。
            if no_ctrl_alt && matches!(code, KeyCode::Char('j') | KeyCode::Char('J')) {
                self.scroll_help(1);
                return false;
            }
            if no_ctrl_alt && matches!(code, KeyCode::Char('k') | KeyCode::Char('K')) {
                self.scroll_help(-1);
                return false;
            }
            if !ctrl && !alt && matches!(code, KeyCode::Down) {
                self.scroll_help(1);
                return false;
            }
            if !ctrl && !alt && matches!(code, KeyCode::Up) {
                self.scroll_help(-1);
                return false;
            }
            // #199 橫向捲動（`←/→`、`H/L` 同義；只移文字視窗，按鍵欄凍結）。
            if no_ctrl_alt && matches!(code, KeyCode::Char('h') | KeyCode::Char('H')) {
                self.scroll_help_h(-1);
                return false;
            }
            if no_ctrl_alt && matches!(code, KeyCode::Char('l') | KeyCode::Char('L')) {
                self.scroll_help_h(1);
                return false;
            }
            if !ctrl && !alt && matches!(code, KeyCode::Left) {
                self.scroll_help_h(-1);
                return false;
            }
            if !ctrl && !alt && matches!(code, KeyCode::Right) {
                self.scroll_help_h(1);
                return false;
            }
            // #23 半頁翻頁（Vim 開關無關；`Ctrl-D/U` 為 Normal 半頁同鍵）。
            if ctrl && !alt && matches!(code, KeyCode::Char('d') | KeyCode::Char('D')) {
                self.scroll_help_half(1);
                return false;
            }
            if ctrl && !alt && matches!(code, KeyCode::Char('u') | KeyCode::Char('U')) {
                self.scroll_help_half(-1);
                return false;
            }
            if !ctrl && !alt && matches!(code, KeyCode::PageDown) {
                self.scroll_help_half(1);
                return false;
            }
            if !ctrl && !alt && matches!(code, KeyCode::PageUp) {
                self.scroll_help_half(-1);
                return false;
            }
            return false;
        }
        // `?` 開啟一覽：僅 Normal/Visual，無 Ctrl/Alt 修飾（Shift 可，
        // `?` 本就需 Shift），Vim 開關無關（逃生口語義）。
        if self.can_show_help() && no_ctrl_alt && matches!(code, KeyCode::Char('?')) {
            self.prefix.clear();
            self.open_help();
            return false;
        }
        // Ctrl-C：Normal 離開，Visual 退出選取（避免誤關）。
        if ctrl && !alt && matches!(code, KeyCode::Char('c') | KeyCode::Char('C')) {
            if self.mode == Mode::Visual {
                self.prefix.clear();
                self.exit_visual();
                return false;
            }
            return true;
        }
        // `Ctrl-Alt-O` 切換 Vim 開關（Normal/Visual，開關無關；#18）。
        if (self.mode == Mode::Normal || self.mode == Mode::Visual)
            && let Some(NormalAction::ToggleVim) =
                translate_normal(self.mode, self.vim_enabled, code, mods)
        {
            self.prefix.clear();
            self.toggle_vim();
            return false;
        }
        // Esc：一次一件事（#202）——待定前綴 > Visual 選取 > 命中高亮。
        if code == KeyCode::Esc && !ctrl && !alt {
            let had_prefix = self.prefix.has_pending();
            self.prefix.clear();
            if had_prefix {
                return false;
            }
            if self.mode == Mode::Visual {
                self.exit_visual();
                return false;
            }
            if self.search_query.is_some() && self.search_highlight {
                self.ensure_search_cache();
                self.search_highlight = false;
                if !self.cached_hits().is_empty() {
                    self.set_status(HIT_DISMISSED.to_string());
                }
            }
            return false;
        }
        // 數字前綴累積（#29）：Normal/Visual 且 Vim 開啟、無 Ctrl/Alt 才吃。
        // Insert、命令列/搜尋輸入、一覽覆蓋已於上方早退，故此處不觸及；
        // Vim 關閉不累積。vim 相容：無待定時裸 `0` 為行首（落到底層
        // RowStart），只有 `1-9` 起累，之後 `0-9` 附加（十進位，飽和不溢位）。
        // 本攔截在前綴第二鍵之前且不碰第二鍵，故 `g29g` 兩種順序共存。
        if self.vim_enabled
            && matches!(self.mode, Mode::Normal | Mode::Visual)
            && no_ctrl_alt
            && let KeyCode::Char(ch) = code
            && self.prefix.push_digit(ch)
        {
            return false;
        }
        // 前綴第二鍵（Normal/Visual 共用，錨點保留由各 op 處理）：先由
        // `vim::translate_second_key` 譯出命令，count 分類後 resolve 一次，
        // 再把 resolved count 交給 `apply_second_key`（#134）。
        if let Some(pending) = self.prefix.key() {
            if self.vim_enabled {
                if let Some(action) = translate_second_key(pending, code, mods) {
                    self.prefix.take_key();
                    let count = self.prefix.resolve(action.count_use());
                    self.apply_second_key(action, count);
                    return false;
                }
                // 書籤前綴接非 a–z：提示字母範圍但不吃掉輸入（ADR-0044 §7）：
                // 清前綴後仍讓本鍵走一般分派。數字已在前綴區塊吃掉，不會到這裡。
                if matches!(pending, PendingKey::M | PendingKey::Jump)
                    && !ctrl
                    && !alt
                    && matches!(code, KeyCode::Char(_))
                {
                    self.report_error("書籤字母須為 a–z".to_string());
                }
                // 前綴未命中第二鍵：清掉後繼續解本鍵（本鍵若為 g/r/c 會重進前綴）。
                self.prefix.clear();
            } else {
                self.prefix.clear();
            }
        }
        // Normal/Visual 一次翻譯、一張分派表（模式差異由 `translate_normal`
        // 擁有；分派不讀模式，#56）。
        self.dispatch_normal_action(translate_normal(self.mode, self.vim_enabled, code, mods));
        // vim 關閉時 `Enter` 進編輯（文尾，原型已驗證做法；無修飾 Ctrl/Alt）。
        if !self.vim_enabled
            && self.mode == Mode::Normal
            && code == KeyCode::Enter
            && !mods.contains(KeyModifiers::CONTROL)
            && !mods.contains(KeyModifiers::ALT)
        {
            self.enter_insert(true);
            return false;
        }
        // #18 起 Normal 下裸 `q` 無動作（離開改走 `:q`/`:wq`，`Ctrl-C` 仍可離開）。
        false
    }

    /// 當機還原 modal 的按鍵（#154、#155）：只認 `r`／`d`／`s`，其餘吞掉。
    ///
    /// `s` 之後進入另存輸入列：Enter 確認、Esc 回 modal、其餘按鍵語義沿用
    /// 命令列；錯誤行在下一次選擇時由各選擇方法清除。
    fn handle_recovery_key(&mut self, code: KeyCode, mods: KeyModifiers) {
        if self
            .recovery
            .as_ref()
            .is_some_and(|pending| pending.save_as.is_some())
        {
            self.handle_save_as_key(code, mods);
            return;
        }
        if mods.contains(KeyModifiers::CONTROL) || mods.contains(KeyModifiers::ALT) {
            return;
        }
        match code {
            KeyCode::Char('r') => self.recover_pending(),
            KeyCode::Char('d') => self.discard_pending(),
            KeyCode::Char('s') => self.begin_save_as(),
            _ => {}
        }
    }

    /// 還原選擇失敗（#154、#155）：寫 log、把原因放進 modal 的錯誤行。
    ///
    /// 狀態機留在原地（modal 或另存輸入列），不刪檔、不換文件、不退出；
    /// 下一次選擇由各 handler 先清錯誤行。
    fn fail_recovery(&mut self, reason: String) {
        append_log_line(&format!("ERROR {reason}"));
        if let Some(pending) = self.recovery.as_mut() {
            pending.error = Some(reason);
        }
    }

    /// `r` 取回（#154）：暫存檔成為目前文件，存檔目標＝原路徑，未存檔基準＝
    /// 主檔內容（主檔讀不到用空白簿）。
    ///
    /// 走既有的換文件接縫（清 undo／redo／編輯器／錨點／repeat／貼上未確認／
    /// 視窗，計時器重新起算），救援本身不入 undo 棧、不進 `.` 重播。暫存檔
    /// 保留到下一次 `:w` 成功。失敗留在 modal 顯示原因，不刪檔、不換文件、
    /// 不退出；下一次選擇先清錯誤行，可重試。
    fn recover_pending(&mut self) {
        let Some(pending) = self.recovery.as_ref() else {
            return;
        };
        let original = pending.admitted.path().to_path_buf();
        let autosave = pending.info.autosave.clone();
        let encoding = pending.encoding;
        let forced = pending.forced;
        // 下一次選擇先清上一次的錯誤行；失敗再寫回。
        if let Some(pending) = self.recovery.as_mut() {
            pending.error = None;
        }
        match crate::io::apply_recovery(&original, &autosave, crate::io::RecoveryChoice::Recover) {
            Ok(workbook) => {
                // 未存檔基準＝主檔的檔案內容；主檔讀不起來用空白簿，救援不
                // 因壞主檔失效。`[+]` 仍由基準比較推導，不手寫旗標（ADR-0013）。
                let (baseline, convention) =
                    match crate::io::load_workbook_with_encoding(&original, encoding) {
                        Ok(loaded) => (
                            commit::file_content(&loaded.workbook),
                            loaded.write_convention.unwrap_or_default(),
                        ),
                        Err(_) => (
                            commit::file_content(&Workbook::new()),
                            WriteConvention::default(),
                        ),
                    };
                self.recovery = None;
                let notice = recovery_source_disclosure(&original);
                // #165、#169、#190：取回的內容存回主檔同樣會重建；autosave 是本
                // 程式 writer 寫出的，`<mergeCell>` ref 合法，所以固定用「保留
                // 合併」版。合併區塊若被外部破壞，載入仍會成功但丟掉合併——那是
                // ADR-0041 §4 的非範圍。
                self.install_document(
                    Install::recovered(workbook, baseline, convention, original.clone(), notice),
                    forced,
                );
                self.set_status(recovered_status(&original));
            }
            Err(err) => self.fail_recovery(format!("暫存檔讀取失敗：{err}")),
        }
    }

    /// `d` 丟棄（#155）：先成功載入主檔（`Admitted::New` 則建空白簿），才刪
    /// 暫存檔。
    ///
    /// 走既有的換文件接縫；失敗留在 modal 顯示 `開啟失敗：<路徑>：<原因>`，
    /// 主檔與暫存檔都不動，其他選擇仍可用。成功沿用一般的
    /// `已開啟 <路徑>`／`新檔：<路徑>` 狀態，未存檔基準＝剛載入的主檔內容。
    fn discard_pending(&mut self) {
        let Some(pending) = self.recovery.as_ref() else {
            return;
        };
        let admitted = pending.admitted.clone();
        let encoding = pending.encoding;
        let target = admitted.path().to_path_buf();
        let forced = pending.forced;
        // 下一次選擇先清上一次的錯誤行；失敗再寫回。
        if let Some(pending) = self.recovery.as_mut() {
            pending.error = None;
        }
        // 丟棄與 `:e` 開啟同一個漏斗：安裝成功才清目標的暫存檔（覆蓋掉的
        // 目標）；強制換文件時被丟棄文件的暫存檔由安裝自己清（#155）。
        match self.apply_admitted_now(admitted, encoding, forced) {
            Ok(()) => {
                self.recovery = None;
                // 主檔已載入成功才刪暫存檔；刪不掉只寫 log，不翻轉結果。
                self.clear_autosave_at(&target);
            }
            Err(err) => self.fail_recovery(format!("開啟失敗：{}：{err}", target.display())),
        }
    }

    /// `s` 另存（#155）：在 modal 下方開輸入列，預填同目錄的第一個空位
    /// `<stem>.recovered.xlsx`（已存在則 `-1`、`-2`…），預設永不覆蓋。
    fn begin_save_as(&mut self) {
        let Some(pending) = self.recovery.as_ref() else {
            return;
        };
        let original = pending.admitted.path().to_path_buf();
        let path = crate::io::recovered_path_for(&original);
        let text: Vec<char> = path.to_string_lossy().chars().collect();
        let cursor = text.len();
        // 選 `s` 是新的選擇：清上一次的錯誤行，重新以預填路徑開始。
        if let Some(pending) = self.recovery.as_mut() {
            pending.error = None;
            pending.save_as = Some(RecoverySaveAs { text, cursor });
        }
    }

    /// 另存輸入列的按鍵（#155）：沿用命令列的編輯語義（字元、Backspace、
    /// 左右移動、Enter 確認、Esc／Ctrl-C 回 modal）；其餘鍵吞掉。
    fn handle_save_as_key(&mut self, code: KeyCode, mods: KeyModifiers) {
        let Some(action) = translate_commandline(code, mods) else {
            return;
        };
        let edited = self
            .recovery
            .as_mut()
            .and_then(|pending| pending.save_as.as_mut())
            .is_some_and(|input| {
                Self::apply_text_edit(&mut input.text, &mut input.cursor, &action)
            });
        if edited {
            return;
        }
        match action {
            CmdlineAction::Confirm => self.confirm_save_as(),
            CmdlineAction::Cancel => {
                // Esc 回 modal；預填與錯誤行都丟棄（下一次 `s` 重新預填）。
                if let Some(pending) = self.recovery.as_mut() {
                    pending.save_as = None;
                    pending.error = None;
                }
            }
            // `Alt+C` 只屬於搜尋輸入；另存輸入列沒有大小寫選項。純編輯動作
            // 已由 `apply_text_edit` 消費。
            CmdlineAction::ToggleCase
            | CmdlineAction::Type(_)
            | CmdlineAction::Backspace
            | CmdlineAction::MoveLeft
            | CmdlineAction::MoveRight => {}
        }
    }

    /// Enter 確認另存（#155、#166）：規則同 `:w`（xlsx 與 csv 是存檔格式、
    /// 父目錄由 writer 判定、手動指定的既有路徑可覆蓋）。
    ///
    /// 成功後文件＝新路徑、未存檔基準＝剛寫出的內容（乾淨）、暫存檔已刪、
    /// 狀態列 `已另存 <路徑>`；失敗留在輸入列顯示 `另存失敗：<原因>` 並保留
    /// 文字，不換文件、不刪檔。
    fn confirm_save_as(&mut self) {
        let Some(pending) = self.recovery.as_ref() else {
            return;
        };
        let Some(input) = pending.save_as.as_ref() else {
            return;
        };
        let text: String = input.text.iter().collect();
        let original = pending.admitted.path().to_path_buf();
        let autosave = pending.info.autosave.clone();
        let forced = pending.forced;
        let target = PathBuf::from(text.trim());
        // 這一次選擇（含重試）先清上一次的錯誤行；失敗再寫回。
        if let Some(pending) = self.recovery.as_mut() {
            pending.error = None;
        }
        if !crate::format::Format::is_save_target(&target) {
            self.fail_recovery(format!("另存失敗：{}", crate::format::SAVE_TARGET_REASON));
            return;
        }
        match crate::io::apply_recovery(
            &original,
            &autosave,
            crate::io::RecoveryChoice::SaveAs(target.clone()),
        ) {
            Ok(workbook) => {
                // 剛寫出的內容就是基準：另存後的文件是乾淨的。
                let baseline = commit::file_content(&workbook);
                self.recovery = None;
                // #166：另存 CSV 用預設寫出慣例——pending 階段還沒載入主檔，
                // 沒有可靠的來源慣例可沿用；`r` 取回後才會從主檔取得。非 CSV
                // 沿用目前文件的慣例（安裝前讀，安裝會換掉它）。
                let convention = if crate::format::Format::is_csv(&target) {
                    WriteConvention::default()
                } else {
                    self.document.write_convention()
                };
                self.install_document(
                    Install::saved_as(workbook, baseline, convention, target.clone()),
                    forced,
                );
                // 規則同 `:w <新路徑>`：成功後清該目標自己的暫存檔（剛寫出的
                // 內容才是最新）；被丟棄文件的暫存檔由強制安裝清（#155）。
                self.clear_autosave_at(&target);
                self.set_status(format!("已另存 {}", target.display()));
            }
            Err(err) => self.fail_recovery(format!("另存失敗：{err}")),
        }
    }

    /// 處理終端機貼上（單一事件；#40）：一般字元落當前輸入緩衝、控制字元
    /// 忽略；Normal／Visual／兩個全螢幕覆蓋忽略整段，永不觸發確認或離開主迴圈。
    ///
    /// Insert 內定位點／換行依確認鍵義分段落格（#41）：定位點右移一欄、
    /// 換行下移一列並回到貼上起始欄；空段只移動不寫入，尾端分隔符結束於
    /// Normal；最後一段留在 Insert 待確認。
    pub fn handle_paste(&mut self, text: &str) {
        // #154：當機還原 modal 期間貼上一律吞掉。
        if self.recovery.is_some() {
            return;
        }
        if self.help_visible || self.cheat_sheet_visible || self.marks_visible {
            return;
        }
        if self.mode == Mode::Insert {
            self.paste_into_insert(text);
            return;
        }
        if self.mode.is_cmd_input() {
            for ch in text.chars().filter(|ch| is_paste_char(*ch)) {
                self.insert_cmd_char(ch);
            }
        }
    }

    /// 處理滑鼠事件（單一輸入接縫；`main` 只負責轉發與終端機擷取對帳，#104）。
    ///
    /// 優先序比照 [`AppState::handle_key`]：公式速查 → 命令列／搜尋 → 書籤
    /// 清單 → 按鍵一覽 → Insert → grid。三個覆蓋層開啟時垂直滾輪捲動覆蓋
    /// 內容（一次 [`OVERLAY_WHEEL_STEP`] 行；書籤清單是移動清單游標，其餘
    /// 是捲動偏移），點擊等其他事件一律不作用（不關閉、不移游標、不改捲
    /// 動）；命令列／搜尋輸入與 Insert 中滾輪無效。左鍵按下移動格游標（#104）、拖曳建立 Visual 選取（#105）、
    /// 放開收合單格選取；滾輪自由捲動視窗（#106，含終端機原生水平事件）。
    /// 滑鼠事件永不進 `.` 重播、不寫 `Repeat`、不進復原棧。
    pub fn handle_mouse(&mut self, event: MouseEvent) {
        // `:set mouse off` 後即使終端機仍送事件也一律忽略（US24 的降級）。
        if !self.mouse_enabled() {
            return;
        }
        // 任何左鍵按下都恢復跟隨（ADR-0022），即使事件落在覆蓋層、命令列、
        // 標頭或邊框而被忽略：下一幀推導會把視窗拉回游標。放在早退之前，
        // 讓「任何 Down(Left)」沒有例外。
        if matches!(event.kind, MouseEventKind::Down(MouseButton::Left)) {
            self.follow = true;
        }
        // #154：當機還原 modal 期間滑鼠完全忽略（點擊、拖曳、滾輪都不作用）。
        if self.recovery.is_some() {
            return;
        }
        // 覆蓋層的優先序與 `handle_key` 相同（#107）：垂直滾輪捲動覆蓋內容，
        // 其餘滑鼠事件一律忽略；公式速查優先於命令列／搜尋，再優先於一覽。
        if self.cheat_sheet_visible {
            if let Some(delta) = vertical_wheel_delta(event.kind) {
                self.scroll_open_overlay(delta);
            }
            return;
        }
        // 命令列／搜尋輸入中所有滑鼠事件都不作用（US18）。
        if self.mode.is_cmd_input() {
            return;
        }
        if self.marks_visible {
            if let Some(delta) = vertical_wheel_delta(event.kind) {
                self.scroll_open_overlay(delta);
            }
            return;
        }
        if self.help_visible {
            if let Some(delta) = vertical_wheel_delta(event.kind) {
                self.scroll_open_overlay(delta);
            }
            return;
        }
        // 滾輪在 Insert 不作用（US17）：正在編輯的格不得被捲出畫面。
        if is_wheel(event.kind) && self.mode == Mode::Insert {
            return;
        }
        match event.kind {
            // 滾輪自由捲動視窗（ADR-0022）：游標不動、不進歷史，跟隨關閉。
            MouseEventKind::ScrollDown => {
                self.follow = false;
                self.scroll_viewport_rows(true);
            }
            MouseEventKind::ScrollUp => {
                self.follow = false;
                self.scroll_viewport_rows(false);
            }
            MouseEventKind::ScrollRight => {
                self.follow = false;
                self.scroll_viewport_cols(true);
            }
            MouseEventKind::ScrollLeft => {
                self.follow = false;
                self.scroll_viewport_cols(false);
            }
            MouseEventKind::Down(MouseButton::Left) => {
                // 跟隨已在上方的統一入口恢復；命中仍用上一幀的自由捲動幾何。
                self.mouse_down(event.column, event.row);
            }
            MouseEventKind::Drag(MouseButton::Left) => self.mouse_drag(event.column, event.row),
            MouseEventKind::Up(MouseButton::Left) => self.mouse_up(event.column, event.row),
            // 移動、右／中鍵與其他放開都不作用。
            _ => {}
        }
    }

    /// 把垂直滾輪增量套到目前開啟的覆蓋層（速查 → 書籤清單 → 按鍵一覽）。
    fn scroll_open_overlay(&mut self, delta: isize) {
        if self.cheat_sheet_visible {
            self.scroll_cheat_sheet(delta);
        } else if self.marks_visible {
            self.move_marks_cursor(delta);
        } else if self.help_visible {
            self.scroll_help(delta);
        }
    }

    /// 左鍵按下：Insert 中先提交再移格；其餘模式收合舊選取後絕對移格。
    fn mouse_down(&mut self, column: u16, row: u16) {
        // 命中幾何來自上一幀（主迴圈先畫再讀）；標頭、邊框、空白與超界不命中。
        let Some((row, col)) = crate::ui::viewport::hit_test(&self.mouse_geometry, column, row)
        else {
            return;
        };
        // Insert 點同一格只是維持編輯（不提交、不移動），不結束前綴（#134）。
        if self.mode == Mode::Insert && (row, col) == (self.cursor_row, self.cursor_col) {
            return;
        }
        // 點擊是絕對移動：前綴在此結束（#134；miss 與被忽略的事件不清）。
        self.prefix.clear();
        if self.mode == Mode::Insert {
            // 先走一般提交路徑保留已輸入內容；提交失敗留在 Insert 不移格。
            self.confirm_edit(0, 0);
            if self.mode == Mode::Insert {
                return;
            }
            self.move_cursor_to(row, col);
            return;
        }
        // Visual 中點擊收合選取回 Normal（錨點復位），再絕對移格。
        if self.is_visual() {
            self.exit_visual();
        }
        self.move_cursor_to(row, col);
    }

    /// 左鍵拖曳（#105）：第一筆 Drag 以按下格（`Down` 已把游標移到那裡）為
    /// 錨點進入 Visual，之後只移動；數字前綴照既有規則丟棄、不進歷史。
    /// 出界座標夾到最近的合法可見格（#105／US9）。
    ///
    /// 端點是指標所在的絕對格：拖到合併的覆蓋格時吸附錨點，選取再經
    /// `selection_footprint` 擴張到整區（#171）。不能走相對移動——從錨點往右／
    /// 下拖進自己的區域會觸發整區跳過，反而離開使用者指著的區域。
    fn mouse_drag(&mut self, column: u16, row: u16) {
        // Insert 的滑鼠語意只有點擊（提交／同格忽略）；拖曳不切換模式。
        if self.mode == Mode::Insert {
            return;
        }
        let Some((row, col)) =
            crate::ui::viewport::hit_test_clamped(&self.mouse_geometry, column, row)
        else {
            return;
        };
        self.prefix.clear();
        if !self.is_visual() {
            // 按下格已是游標位置（覆蓋格已吸附錨點），錨點即按下格；已在
            // Visual 則保留原錨點。
            self.enter_visual();
        }
        self.move_cursor_to(row, col);
    }

    /// 左鍵放開（#105）：只有在資料格上放開，Visual 的正規化選取又只有一格
    /// （按下後沒有真的拖曳）時才收合回 Normal；真的拖過範圍則留在 Visual，
    /// 可以接著 `y`／`d`／`p`。
    ///
    /// 放開座標落在標頭、邊框、狀態列或最後一欄右側空白時，代表這個點擊對
    /// 從頭到尾都被忽略，不得收合鍵盤建立的單格 Visual（#104）。非 Visual
    /// 不作用；仍不進 `.` 重播、不寫 `Repeat`、不進復原棧。
    fn mouse_up(&mut self, column: u16, row: u16) {
        if !self.is_visual() {
            return;
        }
        if crate::ui::viewport::hit_test(&self.mouse_geometry, column, row).is_none() {
            return;
        }
        let (top, left, bottom, right) = self.selection_footprint().bounds();
        if top == bottom && left == right {
            self.prefix.clear();
            self.exit_visual();
        }
    }

    /// 滾輪垂直自由捲動（ADR-0022）：列原點計算在顯示層
    /// [`crate::ui::viewport::scrolled_top`]，這裡只傳入 [`WHEEL_STEP_LINES`]
    /// 政策與已存視窗預算。
    fn scroll_viewport_rows(&mut self, down: bool) {
        let Some(sheet) = self.workbook().sheets.get(self.sheet()) else {
            return;
        };
        self.viewport.top = crate::ui::viewport::scrolled_top(
            sheet,
            self.viewport,
            self.wrap_enabled,
            WHEEL_STEP_LINES,
            down,
        );
    }

    /// 滾輪水平自由捲動（ADR-0022）：一次一欄，夾在合法欄範圍。
    ///
    /// 凍結欄是硬下界（#198）：往左捲不會把凍結欄捲走。
    fn scroll_viewport_cols(&mut self, right: bool) {
        let floor = self
            .workbook()
            .sheets
            .get(self.sheet())
            .map_or(0, |sheet| sheet.frozen().cols())
            .min(MAX_COLS - 1);
        let left = self.viewport.left.clamp(floor, MAX_COLS - 1);
        self.viewport.left = if right {
            (left + 1).min(MAX_COLS - 1)
        } else {
            left.saturating_sub(1).max(floor)
        };
    }

    /// Insert 貼上的分段鍵義（#41）：一般字元累積進編輯器緩衝，遇 `\t`／
    /// `\n` 依確認鍵義落格；`\n` 的欄位移回貼上起始欄（Excel 式表格貼上）。
    fn paste_into_insert(&mut self, text: &str) {
        // 範圍編輯：整段只進插入段，換行照 `Ctrl+J` 的拒絕規則；不分段落格、
        // 不動格游標、不設「未確認貼上」（#109、ADR-0023）。
        if self.range_edit.is_some() {
            for ch in normalize_paste(text).chars() {
                let rejection = self
                    .editor
                    .as_mut()
                    .and_then(|editor| editor.insert(ch).err());
                if let Some(reason) = rejection {
                    self.set_status(reason.message().to_string());
                }
            }
            return;
        }
        // Insert ⇔ `Some`（ADR-0014）；防禦 `and_then` 只為讓主迴圈不 panic。
        debug_assert!(self.editor.is_some(), "Insert 模式必擁有編輯器（ADR-0014）");
        let start_col = self.cursor_col;
        let normalized = normalize_paste(text);
        let mut chars = normalized.chars().peekable();
        let mut is_first_segment = true;
        while let Some(ch) = chars.next() {
            match ch {
                '\t' => {
                    self.paste_separator(0, 1, chars.peek().is_some(), is_first_segment);
                    is_first_segment = false;
                }
                '\n' => {
                    let dcol = start_col as isize - self.cursor_col as isize;
                    self.paste_separator(1, dcol, chars.peek().is_some(), is_first_segment);
                    is_first_segment = false;
                }
                _ => {
                    let rejection = self
                        .editor
                        .as_mut()
                        .and_then(|editor| editor.insert(ch).err());
                    if let Some(reason) = rejection {
                        self.set_status(reason.message().to_string());
                    }
                    self.paste_unconfirmed = true;
                }
            }
        }
    }

    /// 貼上遇到分段鍵義：首段若有待確認的使用者編輯（緩衝文字與目標格不同，
    /// 含刪成空緩衝）或緩衝非空，先確認落格；其餘空段只移動不寫入。
    /// `has_following_content` 為真以空緩衝續進 Insert，否則尾端分隔符回 Normal。
    fn paste_separator(
        &mut self,
        drow: isize,
        dcol: isize,
        has_following_content: bool,
        is_first_segment: bool,
    ) {
        let pending_user_edit = is_first_segment && {
            let target = self.workbook().sheets[self.sheet()]
                .get(self.cursor_row, self.cursor_col)
                .editable_text();
            self.editor.as_ref().map(Editor::text).unwrap_or_default() != target
        };
        if self
            .editor
            .as_ref()
            .is_some_and(|editor| !editor.text().is_empty())
            || pending_user_edit
        {
            self.confirm_edit(drow, dcol);
        } else {
            self.move_cursor(drow, dcol);
        }
        if has_following_content {
            self.enter_insert_blank();
        } else {
            self.cancel_edit();
        }
    }

    /// 以空緩衝續進 Insert（貼上分段用；不載入目標格既有文字，#41）。
    fn enter_insert_blank(&mut self) {
        self.editor = Some(Editor::begin("", false));
        self.start_insert();
    }

    /// 公式列文字（#83）：Normal／Visual 時為游標格的公式原文；該格值是
    /// 錯誤值時改顯示白話原因（#82）。其餘模式與非公式格為空。唯讀呈現，
    /// 不經編輯器、不改檔案內容。
    fn formula_line_text(&self) -> String {
        if !matches!(self.mode, Mode::Normal | Mode::Visual) {
            return String::new();
        }
        let cell = self.workbook().sheets[self.sheet()].get(self.cursor_row, self.cursor_col);
        let Some(formula) = cell.formula.as_ref() else {
            return String::new();
        };
        let raw = formula.as_str();
        if matches!(&cell.value, crate::model::Value::Error(_)) {
            // #82：原因由公式原文與值推導；推不出來時退回原文。
            return formula::error_reason(raw, &cell.value).unwrap_or_else(|| raw.to_string());
        }
        raw.to_string()
    }

    /// 公式提示列文字（#84）：Insert 且編輯緩衝（trim 後）以 `=` 起頭時，依
    /// 文字游標前的文字取函數清單／該函數簽名與說明／參照語法摘要；其餘
    /// 模式與非公式文字空白。每幀推導一次，`ui` 只排版與截斷。
    fn hint_line_text(&self) -> String {
        if self.mode != Mode::Insert {
            return String::new();
        }
        let Some(editor) = self.editor.as_ref() else {
            return String::new();
        };
        formula::hint(&editor.text(), &editor.text_before_cursor()).unwrap_or_default()
    }

    /// 繪製到給定 `Frame`：推導一次視窗，存回狀態，再把切片交給 `ui`。
    pub fn draw_to(&mut self, frame: &mut ratatui::Frame) {
        self.ensure_sheet_valid();
        // #162：命中集合每幀只比對失效鍵；查詢、大小寫、作用表或內容世代
        // 變了才重掃已用格。畫面只查視窗內可見格。
        self.ensure_search_cache();
        let area = frame.area();
        // #23／#107／#199：一覽內容可見行數跟著終端高自適應（扣邊框、固定
        // 圖例與 footer），水平偏移上限跟著框內寬；兩者都在這裡重夾取。
        self.help_vis_cols = crate::ui::overlay_inner_width(area.width);
        self.help_vis_lines = crate::ui::help_content_lines(area.height, self.help_vis_cols);
        self.clamp_help_scroll();
        self.clamp_help_h_offset();
        // #85／#107：公式速查可見行數同樣跟著終端高自適應，偏移重夾取不 panic。
        self.cheat_sheet_vis_lines = crate::ui::overlay_visible_lines(area.height);
        self.clamp_cheat_sheet_scroll();
        // #196：預覽與可見列共用同一個 predicate；偏移只由「游標保持可見」
        // 推導，縮放後也在這裡重算。
        let marks_preview = if self.marks_visible {
            self.marks_preview_text()
        } else {
            None
        };
        self.marks_vis_lines =
            crate::ui::overlay_content_lines(area.height, 0, marks_preview.is_some());
        if self.marks_visible {
            self.reveal_marks_cursor();
        }
        self.clamp_marks_scroll();
        let grid_area = crate::ui::grid_area(area);
        let (grid_width, grid_height) = (grid_area.width, grid_area.height);
        let edit_row = self.edit_row();
        let slice = crate::ui::viewport::derive(
            &self.workbook().sheets[self.sheet()],
            self.cursor_row,
            self.cursor_col,
            self.follow,
            self.viewport,
            grid_width,
            grid_height,
            self.wrap_enabled,
            edit_row.as_ref(),
        );
        self.viewport = slice.viewport;
        // #104：命中幾何與繪製同源（同一份切片 + 同一塊 grid 區），存給下一個事件。
        self.mouse_geometry = crate::ui::viewport::HitGeometry::from_slice(
            grid_area,
            &slice,
            &self.workbook().sheets[self.sheet()],
        );
        let cmd_buffer = if self.mode.is_cmd_input() {
            Some(self.cmd_buffer.as_slice())
        } else {
            None
        };
        // #85：速查內容只在可見時由公式模組推導一次（表與錯誤說明的唯一
        // 真相源）；`ui` 只排版與捲動，不認識公式。
        let cheat_sheet_lines: Vec<String> = if self.cheat_sheet_visible {
            formula::cheat_sheet_lines()
        } else {
            Vec::new()
        };
        // #195／#196：書籤清單只在可見時產生（字母序、空清單文案與預覽的
        // 真相源在 `app`；`ui` 只排版、上色與截斷）。
        let marks_lines: Vec<String> = if self.marks_visible {
            self.marks_lines()
        } else {
            Vec::new()
        };
        // #91：標題列只看存檔目標的 basename；無目標＝未命名。
        let file_name = self
            .document
            .save_target()
            .and_then(Path::file_name)
            .map(|name| name.to_string_lossy().into_owned());
        // #154：當機還原 modal 的顯示內容由 `app` 組一次，`ui` 只排版。
        let recovery = self
            .recovery
            .as_ref()
            .map(|pending| crate::ui::RecoveryView {
                main_path: pending.admitted.path().display().to_string(),
                main_state: pending.info.main_state.label(),
                autosave_path: pending.info.autosave.display().to_string(),
                autosave_time: crate::ui::format_autosave_time(pending.info.autosave_time),
                error: pending.error.clone(),
                save_as: pending
                    .save_as
                    .as_ref()
                    .map(|input| crate::ui::RecoverySaveAsView {
                        text: input.text.clone(),
                        cursor: input.cursor,
                    }),
            });
        let rs = crate::ui::RenderState {
            workbook: self.workbook(),
            sheet: self.sheet(),
            cursor_row: self.cursor_row,
            cursor_col: self.cursor_col,
            footprint: self.selection_footprint(),
            mode: self.mode,
            vim_enabled: self.vim_enabled,
            status: self.status_message.as_deref(),
            file_name,
            pending_prefix: self.prefix.display(),
            formula_line: self.formula_line_text(),
            hint_line: self.hint_line_text(),
            slice: &slice,
            editor: self.editor.as_ref(),
            range_edit: self
                .range_edit
                .map(|block| (block.top, block.left, block.bottom, block.right)),
            cmd_buffer,
            cmd_cursor: self.cmd_cursor,
            case_sensitive: self.case_sensitive,
            hits: self.visible_hits(),
            unsaved: self.is_dirty(),
            help_visible: self.help_visible,
            help_scroll: self.help_scroll,
            help_h_offset: self.help_h_offset,
            cheat_sheet_visible: self.cheat_sheet_visible,
            cheat_sheet_scroll: self.cheat_sheet_scroll,
            cheat_sheet_lines: &cheat_sheet_lines,
            marks_visible: self.marks_visible,
            marks_scroll: self.marks_scroll,
            marks_cursor: self.marks_cursor,
            marks_lines: &marks_lines,
            marks_preview: marks_preview.as_deref(),
            marks_here: self.marks_here(),
            recovery,
        };
        crate::ui::draw(frame, &rs);
    }

    /// 畫一幀：清除策略、`was_overlay` 更新與繪製的唯一入口。
    ///
    /// #23／#85：一覽與公式速查都是全螢幕 CJK 覆蓋，捲動與關閉後首幀的
    /// 增量 diff 易殘留寬字元尾格；`was_overlay` 由呼叫端跨幀保存，涵蓋兩個
    /// 覆蓋（上一幀任一可見或本幀任一可見）時先全量清除，再更新
    /// `*was_overlay` 並畫入終端機。
    pub fn render_frame<B: ratatui::backend::Backend>(
        &mut self,
        terminal: &mut ratatui::Terminal<B>,
        was_overlay: &mut bool,
    ) -> Result<(), B::Error> {
        let overlay_visible = self.help_visible
            || self.cheat_sheet_visible
            || self.marks_visible
            || self.recovery.is_some();
        if *was_overlay || overlay_visible {
            terminal.clear()?;
        }
        *was_overlay = overlay_visible;
        terminal.draw(|f| self.draw_to(f))?;
        Ok(())
    }
}

/// #75 唯一的內部 seam：整快照歷史比較與失敗命令的完整回滾。
///
/// 這兩個行為無法用公開命令表達（沒有會在變更後失敗的命令），因此留在
/// `app` 的最小 `#[cfg(test)]` 模組；其餘行為測試已搬到 `crate::tests`。
#[cfg(test)]
mod seam {
    use super::*;

    #[test]
    fn whole_snapshot_history_and_failed_mutation_rollback() {
        // ADR-0013：差分與游標都沒變才不入棧；游標是快照的一部分。
        let mut state = AppState::with_defaults();
        let before = state.snapshot();
        assert!(
            !state.push_history("no-op", before.clone()),
            "identical snapshot must not push"
        );
        assert_eq!(state.undo_depth(), 0);

        let before = state.snapshot();
        state.cursor_col = 2;
        assert!(
            state.push_history("游標", before),
            "a cursor-only change is part of the commit diff"
        );
        assert_eq!(state.undo_depth(), 1);
        assert_eq!(state.undo_stack[0].after.cursor_col, 2);

        // 閉包先改簿再報錯：接縫必須事後回滾，不是只擋預檢失敗。
        let mut state = AppState::with_defaults();
        let before = state.workbook_snapshot();
        let dirty_before = state.is_dirty();

        let failed = state.commit("測試失敗", |state| {
            state.document.workbook_mut().sheets[0]
                .set(0, 0, ModelCell::from_input("mutated"))
                .expect("in-bounds mutation");
            state.cursor_row = 3;
            Err("boom".to_string())
        });

        assert_eq!(failed, Commit::default());
        assert_eq!(
            state.workbook_snapshot(),
            before,
            "workbook must roll back after a post-mutation failure"
        );
        assert_eq!(
            state.undo_depth(),
            0,
            "failed command must not push history"
        );
        assert_eq!(state.redo_depth(), 0, "failed command must not touch redo");
        assert_eq!(state.is_dirty(), dirty_before);
        assert_eq!(
            (state.cursor_row, state.cursor_col),
            (0, 0),
            "failed command must restore the cursor"
        );
        assert!(
            state.status().is_some_and(|s| s.contains("boom")),
            "error must reach the status line, got: {:?}",
            state.status()
        );
    }
}

/// 狀態列句子的純函式測試（#200）。
///
/// `csv_loss_message` 與 `opened_status` 是畫面層的字句組裝，spec 逐字釘住
/// 它們；其中「填色讀取失敗」在 pin 住的 calamine 上走不到（styles.xml 壞掉
/// 是整檔解析失敗），所以用純函式測試釘住句子，而不是為了測試開一個公開接縫
/// 或情境 hook。
#[cfg(test)]
mod messages {
    use super::*;

    fn loss(formulas: usize, other_sheets: usize, merged: bool, fills: usize) -> Loss {
        Loss {
            formulas,
            other_sheets,
            merged,
            fills,
            font_colours: 0,
        }
    }

    fn font_loss(formulas: usize, other_sheets: usize, merged: bool, font_colours: usize) -> Loss {
        Loss {
            formulas,
            other_sheets,
            merged,
            fills: 0,
            font_colours,
        }
    }

    fn both_loss(formulas: usize, other_sheets: usize, merged: bool) -> Loss {
        Loss {
            formulas,
            other_sheets,
            merged,
            fills: 1,
            font_colours: 1,
        }
    }

    #[test]
    fn csv_loss_sentences_without_styles_are_unchanged() {
        // #166／#192：沒有填色也沒有字色時八句逐字不變。
        let cases = [
            ((0, 0, false), None),
            ((1, 0, false), Some("CSV 只寫值，公式會變成值。再 :w 確認")),
            (
                (0, 1, false),
                Some("CSV 只寫作用中工作表，其餘 1 張不存。再 :w 確認"),
            ),
            (
                (1, 1, false),
                Some("CSV 只寫作用中工作表，其餘 1 張不存；只寫值，公式會變成值。再 :w 確認"),
            ),
            ((0, 0, true), Some("CSV 不保留合併。再 :w 確認")),
            (
                (1, 0, true),
                Some("CSV 只寫值，公式會變成值；不保留合併。再 :w 確認"),
            ),
            (
                (0, 1, true),
                Some("CSV 只寫作用中工作表，其餘 1 張不存；不保留合併。再 :w 確認"),
            ),
            (
                (1, 1, true),
                Some("CSV 只寫作用中工作表的值；其餘 1 張、公式與合併不存。再 :w 確認"),
            ),
        ];
        for ((formulas, sheets, merged), want) in cases {
            assert_eq!(
                csv_loss_message(loss(formulas, sheets, merged, 0)).as_deref(),
                want,
                "{formulas}/{sheets}/{merged}"
            );
        }
    }

    #[test]
    fn csv_loss_sentences_with_fills_include_the_fill_loss() {
        // #200：只有填色時八句（既有形狀；在 1 張的形狀不壓縮）。
        let cases = [
            (0, 0, false, "CSV 不保留填色。再 :w 確認"),
            (
                1,
                0,
                false,
                "CSV 只寫值，公式會變成值；不保留填色。再 :w 確認",
            ),
            (
                0,
                1,
                false,
                "CSV 只寫作用中工作表，其餘 1 張不存；不保留填色。再 :w 確認",
            ),
            (
                1,
                1,
                false,
                "CSV 只寫作用中工作表的值，其餘 1 張、公式與填色不存。再 :w 確認",
            ),
            (0, 0, true, "CSV 不保留合併與填色。再 :w 確認"),
            (
                1,
                0,
                true,
                "CSV 只寫值，公式會變成值；不保留合併與填色。再 :w 確認",
            ),
            (
                0,
                1,
                true,
                "CSV 只寫作用中工作表，其餘 1 張不存；不保留合併與填色。再 :w 確認",
            ),
            (
                1,
                1,
                true,
                "CSV 只寫作用中工作表的值；其餘 1 張、公式、合併與填色不存。再 :w 確認",
            ),
        ];
        for (formulas, sheets, merged, want) in cases {
            assert_eq!(
                csv_loss_message(loss(formulas, sheets, merged, 3)).as_deref(),
                Some(want),
                "{formulas}/{sheets}/{merged}"
            );
        }
    }

    #[test]
    fn csv_loss_sentences_with_font_colours_include_the_font_loss() {
        // #201：只有字色時八句，形狀與填色句一致、只換字。
        let cases = [
            (0, 0, false, "CSV 不保留字色。再 :w 確認"),
            (
                1,
                0,
                false,
                "CSV 只寫值，公式會變成值；不保留字色。再 :w 確認",
            ),
            (
                0,
                1,
                false,
                "CSV 只寫作用中工作表，其餘 1 張不存；不保留字色。再 :w 確認",
            ),
            (
                1,
                1,
                false,
                "CSV 只寫作用中工作表的值，其餘 1 張、公式與字色不存。再 :w 確認",
            ),
            (0, 0, true, "CSV 不保留合併與字色。再 :w 確認"),
            (
                1,
                0,
                true,
                "CSV 只寫值，公式會變成值；不保留合併與字色。再 :w 確認",
            ),
            (
                0,
                1,
                true,
                "CSV 只寫作用中工作表，其餘 1 張不存；不保留合併與字色。再 :w 確認",
            ),
            (
                1,
                1,
                true,
                "CSV 只寫作用中工作表的值；其餘 1 張、公式、合併與字色不存。再 :w 確認",
            ),
        ];
        for (formulas, sheets, merged, want) in cases {
            assert_eq!(
                csv_loss_message(font_loss(formulas, sheets, merged, 3)).as_deref(),
                Some(want),
                "{formulas}/{sheets}/{merged}"
            );
        }
    }

    #[test]
    fn csv_loss_sentences_with_both_styles_use_the_combined_phrase() {
        // #201／ADR-0049 §7：填色與字色都在時用「填色與字色」，最擠的
        // D／G／H 三句壓縮；其餘五句自然。
        let cases = [
            (0, 0, false, "CSV 不保留填色與字色。再 :w 確認"),
            (
                1,
                0,
                false,
                "CSV 只寫值，公式會變成值；不保留填色與字色。再 :w 確認",
            ),
            (
                0,
                1,
                false,
                "CSV 只寫作用中工作表，其餘 1 張不存；不保留填色與字色。再 :w 確認",
            ),
            (
                1,
                1,
                false,
                "CSV 只寫作用中工作表；其餘 1 張、公式、填色與字色不存。再 :w 確認",
            ),
            (0, 0, true, "CSV 不保留合併、填色與字色。再 :w 確認"),
            (
                1,
                0,
                true,
                "CSV 只寫值，公式會變成值；不保留合併、填色與字色。再 :w 確認",
            ),
            (
                0,
                1,
                true,
                "CSV 只寫作用中工作表；其餘 1 張、合併、填色與字色不存。再 :w 確認",
            ),
            (
                1,
                1,
                true,
                "CSV 只寫作用中工作表的值；其餘 1 張、合併、填色與字色不存。再 :w 確認",
            ),
        ];
        for (formulas, sheets, merged, want) in cases {
            assert_eq!(
                csv_loss_message(both_loss(formulas, sheets, merged)).as_deref(),
                Some(want),
                "{formulas}/{sheets}/{merged}"
            );
        }
    }

    #[test]
    fn every_csv_loss_sentence_fits_70_columns() {
        // #201／ADR-0049 §7：32 句在 N=99 的最壞情況都不超過 70 欄，且最寬
        // 正好是 70（不製造新的最壞情況）。
        let mut widest = 0;
        let mut shapes = 0;
        let mut sentences = 0;
        for formulas in [0, 1] {
            for sheets in [0, 99] {
                for merged in [false, true] {
                    let states = [
                        loss(formulas, sheets, merged, 0),
                        loss(formulas, sheets, merged, 1),
                        font_loss(formulas, sheets, merged, 1),
                        both_loss(formulas, sheets, merged),
                    ];
                    for state in states {
                        shapes += 1;
                        if let Some(message) = csv_loss_message(state) {
                            sentences += 1;
                            let width = crate::text::display_width(&message);
                            assert!(width <= 70, "{width} columns: {message}");
                            widest = widest.max(width);
                        }
                    }
                }
            }
        }
        assert_eq!(shapes, 32, "4 style states x 8 content shapes");
        assert_eq!(
            sentences, 31,
            "the lossless no-style shape is the one shape without a sentence"
        );
        assert_eq!(widest, 70, "the widest sentence stays at 70 columns");
    }

    #[test]
    fn colour_specs_parse_names_hex_none_and_errors() {
        // #200／#201：色名大小寫不敏感、`#` 可省、`none` 是清除；兩張色名表
        // 分開，`:fg` 的九色是深色版（spec §2 的逐字數值）。
        let expected = [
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
        for (name, rgb) in expected {
            assert_eq!(
                AppState::parse_colour_spec(name, &AppState::FONT_COLORS),
                Ok(Some(rgb)),
                "{name}"
            );
            assert_eq!(
                AppState::parse_colour_spec(&name.to_ascii_uppercase(), &AppState::FONT_COLORS),
                Ok(Some(rgb)),
                "names are case-insensitive: {name}"
            );
        }
        assert_eq!(AppState::FONT_COLORS.len(), expected.len());
        assert_ne!(
            AppState::parse_colour_spec("red", &AppState::FILL_COLORS),
            AppState::parse_colour_spec("red", &AppState::FONT_COLORS),
            "the fill and font name tables are separate"
        );
        assert_eq!(
            AppState::parse_colour_spec("NoNe", &AppState::FONT_COLORS),
            Ok(None)
        );
        assert_eq!(
            AppState::parse_colour_spec("#c00000", &AppState::FONT_COLORS),
            Ok(Some(0xC00000))
        );
        assert_eq!(
            AppState::parse_colour_spec("C00000", &AppState::FONT_COLORS),
            Ok(Some(0xC00000))
        );
        assert_eq!(
            AppState::parse_colour_spec("#12345", &AppState::FONT_COLORS),
            Err("顏色要 #RRGGBB".to_string())
        );
        assert_eq!(
            AppState::parse_colour_spec("chartreuse", &AppState::FONT_COLORS),
            Err("未知顏色：chartreuse".to_string())
        );
    }

    #[test]
    fn opened_status_discloses_style_degradation_after_the_merge_notices() {
        // #200／#201：樣式讀取失敗與掃描略過都是開檔狀態列的降級提示，逐字。
        let mut summary = crate::load::LoadSummary::default();
        summary.styles.read_failures = 2;
        summary.styles.scan_skipped = 1;
        assert_eq!(
            opened_status(Path::new("book.xlsx"), &summary, None),
            "已開啟 book.xlsx（樣式讀取失敗 2 張表；樣式範圍過大，略過 1 張表）"
        );
    }
}
