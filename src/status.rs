//! 狀態列文案：狀態訊息（envelope、多則事實的順序、句子、預算）的唯一擁有者
//! （ADR-0052）。
//!
//! 純文字模組：收事實、回句子（`String` 或 `&'static str`），不碰 `&mut self`、log、
//! 時鐘與檔案系統，
//! 測試因此不需要暫存目錄。`app` 保留 sink（`set_status`／`report_error`／
//! `set_skipped_status` 與 log 副作用）與 `status()` 查詢；列首
//! `[mode][vim:on] sheet!A1 [i/n]` 仍由 `ui::draw_main` 組，`ui` 不認識本模組。
//!
//! 這裡只收「有事實來源、需要順序與預算、或多處重複」的文案；`&mut self` 方法與閉包裡
//! 的 inline 一句話（`已撤回`、`已複製 N 格`、`自動暫存失敗：<原因>`）留在呼叫點。
//! 存檔／另存的 ack 因為共用同一個清除失敗加註且帶著 `save` 的事實，自 #205 起也
//! 住在這裡。依賴方向：
//! `status → {admission, document, encoding, fill, format, formula, load,
//! model, save}`；`app → status`；本模組不依 `app`／`ui`／`io`（三條守門測試
//! 釘住）。

use std::path::Path;

use crate::admission::Refusal;
use crate::document::SourceDisclosure;
use crate::encoding::{EncodingOrigin, EncodingOutcome, FileEncoding};
use crate::fill::FillRefusal;
use crate::format::{Format, READ_ONLY_SAVE_HINT, SAVE_TARGET_REASON};
use crate::formula;
use crate::load::LoadSummary;
use crate::model::{
    Cell as ModelCell, CellError, FrozenPanes, MAX_COLS, MAX_ROWS, MergeApplied, MergeRect,
};
use crate::save::{Loss, SaveRefusal};

/// 來源的存檔揭露（重建版；#165、#169、#174、#200、#201）：xlsx 家族讀得到
/// 合併與樣式，重建保留它們；第一次 `:w`／`:wq` 只顯示這句，不寫檔、不離開，
/// 第二次才執行。文案要放進 100 欄狀態列（ADR-0036）。
pub(crate) const SAVE_KEEP_MERGES_AND_STYLES: &str =
    "存檔保留值、公式、合併、填色、字色與對齊；其餘樣式不留。再 :w 確認";

/// 來源的存檔揭露（重建版）的第二句（#190、#201）：reader 讀得到合併與樣式，
/// 但這次有表合併讀取失敗；部分來源合併不保留，其餘損失照列。張數留在開檔
/// 狀態列，文案要放進 100 欄狀態列（ADR-0036）。
pub(crate) const SAVE_PARTIAL_MERGES: &str =
    "存檔保留值、填色、字色與對齊，部分合併與其他樣式不保留。再 :w 確認";

/// 來源的存檔揭露（重建版）的第三句（#200、#201）：xls 讀得到合併但沒有樣式
/// API；來源填色與字色不保留，其餘重建損失照列。
pub(crate) const SAVE_KEEP_MERGES_NO_STYLES: &str =
    "存檔保留值、公式與合併；不保留填色、字色、對齊等樣式。再 :w 確認";

/// 來源的存檔揭露（重建版）的第四句（#169、#200、#201）：來源（xlsb／ods）
/// 的合併與樣式都不會被保留，其餘重建損失照列。
pub(crate) const SAVE_DROP_MERGES_AND_STYLES: &str =
    "存檔不保留合併、填色、字色與對齊；其他樣式也不保留。再 :w 確認";

/// 來源存檔揭露的句子（#169、#174、#190、#200、#201）：事實留在
/// [`SourceDisclosure`]，句子住在這裡。
pub(crate) fn source_disclosure(disclosure: SourceDisclosure) -> &'static str {
    match disclosure {
        SourceDisclosure::KeepMergesAndStyles => SAVE_KEEP_MERGES_AND_STYLES,
        SourceDisclosure::PartialSourceMerges => SAVE_PARTIAL_MERGES,
        SourceDisclosure::KeepMergesDropStyles => SAVE_KEEP_MERGES_NO_STYLES,
        SourceDisclosure::DropSourceMergesAndStyles => SAVE_DROP_MERGES_AND_STYLES,
    }
}

/// CSV 的內容存檔揭露文案（#166、#192、#200、#201）：事實由 [`Loss`] 帶進
/// 來，句子在這裡。
///
/// 只有作用中工作表會寫出；公式會變成值，其他工作表不會存，合併、填色、字色
/// 與水平對齊不承載。以組合式產生：先選開頭（公式／多表有無），再把失去的項
/// 目依序組成清單（其餘 N 張、公式、合併、填色、字色、對齊），套上
/// 「。再 :w 確認」。
///
/// 樣式子句是 `填色`／`字色`／`對齊` 的組合（`join_items` 接成
/// `填色與字色`、`填色、字色與對齊`）；只有單一維度時既有 16 句的形狀不變。
/// 兩個以上維度時，三個最擠的形狀要壓（D 拿掉「的值」、G 改成同一個清單、
/// H 拿掉「公式」），全部句子 ≤70 欄（ADR-0049 §7、ADR-0060 §9）。
///
/// 三個維度都在時再加一條：多表那四句的「作用中工作表」換成「本表」——多出來
/// 的「、字色與對齊」六欄會把最擠的形狀推過 70 欄（ADR-0060 §9）。
pub(crate) fn csv_loss(loss: Loss) -> Option<String> {
    let Loss {
        formulas,
        other_sheets,
        merged,
        fills,
        font_colours,
        alignments,
    } = loss;
    let mut style_words: Vec<&str> = Vec::new();
    if fills > 0 {
        style_words.push("填色");
    }
    if font_colours > 0 {
        style_words.push("字色");
    }
    if alignments > 0 {
        style_words.push("對齊");
    }
    if style_words.is_empty() {
        return csv_loss_without_styles(formulas, other_sheets, merged);
    }
    let style = join_items(&style_words);
    let has_formulas = formulas > 0;
    let has_other_sheets = other_sheets > 0;
    let multi = style_words.len() > 1;
    let sentence = if !has_other_sheets {
        // 沒有多表：開頭只分「有公式」與否；失去的項目是合併（可選）＋樣式。
        let items = if merged {
            with_merge_of(&style_words)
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
    } else if !multi {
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
                join_items(&with_merge_of(&style_words))
            ),
            (true, true) => format!(
                "CSV 只寫作用中工作表的值；其餘 {} 張、公式、{}不存。再 :w 確認",
                other_sheets,
                join_items(&with_merge_of(&style_words))
            ),
        }
    } else {
        // 兩個以上：最擠的三個形狀壓縮（D／G／H，ADR-0049 §7）；三個維度都在
        // 時把「作用中工作表」換成「本表」，壓回 70 欄（ADR-0060 §9）。
        let sheet_word = if style_words.len() > 2 {
            "本表"
        } else {
            "作用中工作表"
        };
        match (has_formulas, merged) {
            (false, false) => format!(
                "CSV 只寫{sheet_word}，其餘 {} 張不存；不保留{style}。再 :w 確認",
                other_sheets
            ),
            (true, false) => format!(
                "CSV 只寫{sheet_word}；其餘 {} 張、公式、{style}不存。再 :w 確認",
                other_sheets
            ),
            (false, true) => format!(
                "CSV 只寫{sheet_word}；其餘 {} 張、合併、{style}不存。再 :w 確認",
                other_sheets
            ),
            (true, true) => format!(
                "CSV 只寫{sheet_word}的值；其餘 {} 張、合併、{style}不存。再 :w 確認",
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

/// 沒有存檔目標時 `:w` 的共用訊息（[`save_refusal`] 與命令列）。
const NO_SAVE_TARGET: &str = "未指定檔名，用 :w <路徑> 存檔";

/// 存檔拒絕的句子（#192）：三句逐字沿用既有文案。
pub(crate) fn save_refusal(refusal: SaveRefusal) -> String {
    match refusal {
        SaveRefusal::NoTarget => NO_SAVE_TARGET.to_string(),
        SaveRefusal::NotSaveTarget(path) => {
            format!("{}：{}", SAVE_TARGET_REASON, path.display())
        }
        SaveRefusal::EncodingNotApplicableCsv => "編碼只適用於 CSV 檔".to_string(),
    }
}

/// 存檔成功的狀態列（#192、#205）：`已存檔 <路徑>`；新目標的暫存檔清不掉
/// 時加註 `（暫存檔清除失敗）`，仍算成功（#153、ADR-0053 §2）。
pub(crate) fn saved(target: &Path, clear_failed: bool) -> String {
    with_autosave_clear_note("已存檔", target, clear_failed)
}

/// 另存成功的狀態列（#155、#205）：`已另存 <路徑>`；來源或目標的暫存檔
/// 任一清不掉時加註（ADR-0053 §2）——來源那個也要看得見，留著會讓下次開
/// 主檔再問一次還原，但目標檔已經寫出，所以是加註不是失敗。
pub(crate) fn saved_as(target: &Path, clear_failed: bool) -> String {
    with_autosave_clear_note("已另存", target, clear_failed)
}

/// 寫出成功的兩句共用形狀：動詞、路徑與可選的清除失敗加註。
fn with_autosave_clear_note(verb: &str, target: &Path, clear_failed: bool) -> String {
    if clear_failed {
        format!("{verb} {}（暫存檔清除失敗）", target.display())
    } else {
        format!("{verb} {}", target.display())
    }
}

/// 准入拒絕的措辭（#135）：沿用 #91／#92 的句子，路徑位置各自不同。
///
/// 准入理由不重複被准入的路徑（`MissingParent` 只帶它指名的父目錄）；哪一句
/// 要放路徑、路徑放在前面或中間，是狀態列這個邊緣的決定（啟動訊息自己有
/// 一份 `excel-rs: 開啟失敗：…`）。
pub(crate) fn admission_refusal(path: &Path, refusal: &Refusal) -> String {
    match refusal {
        Refusal::InvalidName => format!("無效的檔名：{}", path.display()),
        Refusal::MissingFile => format!("檔案不存在：{}", path.display()),
        Refusal::Directory => format!("開啟失敗：{}：是目錄", path.display()),
        Refusal::NotAFile => format!("開啟失敗：{}：不是檔案", path.display()),
        Refusal::NotSaveTarget => {
            format!("{}：{}", SAVE_TARGET_REASON, path.display())
        }
        Refusal::AlreadyExists => format!("檔案已存在：{}（用 :e 開啟）", path.display()),
        // 理由本身就帶父目錄；沿用准入的 Display，避免同一句寫兩次。
        Refusal::MissingParent(_) => refusal.to_string(),
    }
}

/// 開啟成功訊息（#124、#138）：`已開啟 <路徑>` 加一組提示。
///
/// 提示依序為檔案編碼（只在不是 UTF-8 時；明確指定 `big5` 或自動偵測
/// `自動偵測 big5`）、CSV 截斷、未載入公式數、唯讀存檔提示，全部收在同一
/// 組括號並以 `；` 分隔；沒有提示時（xlsx、UTF-8 CSV）與舊訊息相同。上限
/// 文字取自模型常數，避免狀態列與實際載入上限漂移。
pub(crate) fn opened(
    path: &Path,
    summary: &LoadSummary,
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
    if Format::is_read_only(path) {
        notices.push(READ_ONLY_SAVE_HINT.to_string());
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
pub(crate) fn recovered(path: &Path) -> String {
    if Format::is_read_only(path) {
        format!(
            "已取回（未存檔） {}（來源唯讀，用 :w <新路徑>.xlsx 存檔）",
            path.display()
        )
    } else {
        format!("已取回（未存檔） {}", path.display())
    }
}

/// 填滿的拒絕文案（#194、ADR-0043 §8）：規劃回型別化拒絕，句子住在這裡。
pub(crate) fn fill_refusal(refusal: FillRefusal) -> &'static str {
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

/// 合併成功的狀態文字（#170）：只有真的清除內容才附加格數。
pub(crate) fn merge(applied: MergeApplied) -> String {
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
pub(crate) fn frozen(frozen: FrozenPanes) -> String {
    match (frozen.rows(), frozen.cols()) {
        (0, cols) => format!("凍結 {cols} 欄"),
        (rows, 0) => format!("凍結 {rows} 列"),
        (rows, cols) => format!("凍結 {rows} 列、{cols} 欄"),
    }
}

/// 取消合併的狀態文字（#170）：多個區域以 `、` 串接。
pub(crate) fn unmerge(removed: &[MergeRect]) -> String {
    let ranges: Vec<String> = removed.iter().map(|merge| merge.to_a1()).collect();
    format!("取消合併 {}", ranges.join("、"))
}

/// 剪貼簿狀態列尾註（#172）：剪貼簿只搬值，合併結構不跟著走。
pub(crate) fn merge_clip_note(intersects_merge: bool) -> &'static str {
    if intersects_merge {
        "（不含合併）"
    } else {
        ""
    }
}

/// 狀態列最多列出的未支援名字數（#157、#158）。
const UNSUPPORTED_NAMES_SHOWN: usize = 3;

/// 落格的錯誤文案（#158）：`#NAME?` 且原文含未支援名字時，指名是未支援
/// 名字的問題、值在本機算不出來、存檔後由 Excel 重算；其餘錯誤沿用泛用
/// 的一行。
///
/// 判準與公式列、重算揭露共用 [`formula::unsupported_cause`]；`#NAME?`
/// 也可能來自檔案錯誤格、錯誤字面量或參照透傳，那時維持 `公式錯誤 #NAME?`。
/// 值本身不變，這裡只負責說明。
pub(crate) fn landed_error(error: &CellError, cell: &ModelCell) -> String {
    if matches!(error, CellError::Name)
        && let Some(cause) = cell.formula.as_ref().and_then(|formula| {
            formula::unsupported_cause(formula.as_str(), Some(UNSUPPORTED_NAMES_SHOWN))
        })
    {
        return format!("{cause}：本機顯示 #NAME?；存檔後由 Excel 重算（F1 清單）");
    }
    format!("公式錯誤 {error}")
}

/// 重算揭露的狀態列一行：`N 格公式不支援（A、B、C 等），顯示 #NAME?`。
///
/// 名字去重、保留書寫順序、最多 [`UNSUPPORTED_NAMES_SHOWN`] 個；更多以
/// 「等」收尾（#157、#158）。
pub(crate) fn unsupported_reveal(cells: usize, names: &[String]) -> String {
    format!("{cells} 格公式不支援（{}），顯示 #NAME?", name_list(names))
}

/// 名字清單：`、` 分隔、最多 [`UNSUPPORTED_NAMES_SHOWN`] 個；更多以「等」
/// 收尾（#157、#158）。
pub(crate) fn name_list(names: &[String]) -> String {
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

/// 把重算揭露接在同一行狀態的後面（命令狀態或呼叫端訊息在前）。
pub(crate) fn with_disclosure(base: &str, disclosure: &str) -> String {
    format!("{base}；{disclosure}")
}

/// 無法解析公式的尾註：貼上、填滿、結構調整與重播共用同一個片語
/// （ADR-0067）。重播把它接在落格錯誤之後，其餘三條接在命令自己的狀態之後。
pub(crate) fn skipped_note(skipped: usize) -> String {
    format!("（{skipped} 條公式無法解析，未改寫）")
}

/// 把無法解析公式的尾註接在基句之後；`skipped == 0` 時原樣回傳。
///
/// 基句與尾註的先後是狀態句的一部分，所以由本模組決定（ADR-0067 §2）。
pub(crate) fn with_skipped_note(base: &str, skipped: usize) -> String {
    if skipped == 0 {
        return base.to_string();
    }
    format!("{base}{}", skipped_note(skipped))
}

/// 範圍編輯的狀態列一句（#109、#157）：`已套用 N 格（錯誤、精度損失）`。
///
/// `n` 是實際改變的格數；`errors` 是落格錯誤的格數；`unsupported` 在錯誤格
/// **全部**是未支援名字時給出名字清單（去重、保留書寫順序），否則錯誤用泛用
/// 統計；`precision` 是精度損失的格數。沒有任何 note 時不加括號。
pub(crate) fn range_applied(
    n: usize,
    errors: usize,
    unsupported: Option<&[String]>,
    precision: usize,
) -> String {
    let mut notes = Vec::new();
    if errors > 0 {
        match unsupported {
            Some(names) => notes.push(format!("{errors} 格公式不支援：{}", name_list(names))),
            None => notes.push(format!("{errors} 格公式錯誤")),
        }
    }
    if precision > 0 {
        notes.push(format!("{precision} 格精度損失"));
    }
    if notes.is_empty() {
        format!("已套用 {n} 格")
    } else {
        format!("已套用 {n} 格（{}）", notes.join("、"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::load::{CsvTruncation, MergeSummary, StyleSummary};
    use crate::model::MergeApplyCounts;

    fn loss(formulas: usize, other_sheets: usize, merged: bool, fills: usize) -> Loss {
        Loss {
            formulas,
            other_sheets,
            merged,
            fills,
            font_colours: 0,
            alignments: 0,
        }
    }

    fn font_loss(formulas: usize, other_sheets: usize, merged: bool, font_colours: usize) -> Loss {
        Loss {
            formulas,
            other_sheets,
            merged,
            fills: 0,
            font_colours,
            alignments: 0,
        }
    }

    fn both_loss(formulas: usize, other_sheets: usize, merged: bool) -> Loss {
        Loss {
            formulas,
            other_sheets,
            merged,
            fills: 1,
            font_colours: 1,
            alignments: 0,
        }
    }

    fn all_style_loss(formulas: usize, other_sheets: usize, merged: bool) -> Loss {
        Loss {
            formulas,
            other_sheets,
            merged,
            fills: 1,
            font_colours: 1,
            alignments: 1,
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
                csv_loss(loss(formulas, sheets, merged, 0)).as_deref(),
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
                csv_loss(loss(formulas, sheets, merged, 3)).as_deref(),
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
                csv_loss(font_loss(formulas, sheets, merged, 3)).as_deref(),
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
                csv_loss(both_loss(formulas, sheets, merged)).as_deref(),
                Some(want),
                "{formulas}/{sheets}/{merged}"
            );
        }
    }

    #[test]
    fn all_three_styles_use_the_compact_multi_sheet_sentences() {
        // ADR-0060 §9：三個維度都在時，多表那四句用「本表」壓回 70 欄；沒有
        // 多表時句子不受影響。
        let cases = [
            (0, 0, false, "CSV 不保留填色、字色與對齊。再 :w 確認"),
            (
                1,
                0,
                false,
                "CSV 只寫值，公式會變成值；不保留填色、字色與對齊。再 :w 確認",
            ),
            (
                0,
                1,
                false,
                "CSV 只寫本表，其餘 1 張不存；不保留填色、字色與對齊。再 :w 確認",
            ),
            (
                1,
                1,
                false,
                "CSV 只寫本表；其餘 1 張、公式、填色、字色與對齊不存。再 :w 確認",
            ),
            (0, 0, true, "CSV 不保留合併、填色、字色與對齊。再 :w 確認"),
            (
                1,
                0,
                true,
                "CSV 只寫值，公式會變成值；不保留合併、填色、字色與對齊。再 :w 確認",
            ),
            (
                0,
                1,
                true,
                "CSV 只寫本表；其餘 1 張、合併、填色、字色與對齊不存。再 :w 確認",
            ),
            (
                1,
                1,
                true,
                "CSV 只寫本表的值；其餘 1 張、合併、填色、字色與對齊不存。再 :w 確認",
            ),
        ];
        for (formulas, sheets, merged, want) in cases {
            assert_eq!(
                csv_loss(all_style_loss(formulas, sheets, merged)).as_deref(),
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
                        all_style_loss(formulas, sheets, merged),
                    ];
                    for state in states {
                        shapes += 1;
                        if let Some(message) = csv_loss(state) {
                            sentences += 1;
                            let width = crate::text::display_width(&message);
                            assert!(width <= 70, "{width} columns: {message}");
                            widest = widest.max(width);
                        }
                    }
                }
            }
        }
        assert_eq!(shapes, 40, "5 style states x 8 content shapes");
        assert_eq!(
            sentences, 39,
            "the lossless no-style shape is the one shape without a sentence"
        );
        assert_eq!(widest, 70, "the widest sentence stays at 70 columns");
    }

    #[test]
    fn opened_discloses_style_degradation_after_the_merge_notices() {
        // #200／#201：樣式讀取失敗與掃描略過都是開檔狀態列的降級提示，逐字。
        let mut summary = LoadSummary::default();
        summary.styles.read_failures = 2;
        summary.styles.scan_skipped = 1;
        assert_eq!(
            opened(Path::new("book.xlsx"), &summary, None),
            "已開啟 book.xlsx（樣式讀取失敗 2 張表；樣式範圍過大，略過 1 張表）"
        );
    }

    /// 開檔句中括號內的固定提示（不含使用者路徑）：預算量的是文案，不是
    /// fixture 的檔名長度（ADR-0052 §4）。
    fn open_notice(path: &str, summary: &LoadSummary, encoding: Option<EncodingOutcome>) -> String {
        let sentence = opened(Path::new(path), summary, encoding);
        let (_, rest) = sentence.split_once('（').expect("the sample adds a notice");
        rest.strip_suffix('）')
            .expect("the notice group closes")
            .to_string()
    }

    #[test]
    fn fixed_sentences_never_grow_past_their_recorded_width() {
        // ADR-0049 §7、ADR-0052 §4：34 欄前綴之外，狀態句子的寬度預算第一次
        // 有名字。上限＝今日實測最寬（數字代入模型上限的最壞情況），只能往下
        // 不能放寬；使用者資料（路徑、表名、查詢、函數名、合併清單長度）不
        // 進表，量它只會量到 fixture。
        let mut cases: Vec<(String, String, usize)> = Vec::new();

        for (name, disclosure, limit) in [
            ("source keep", SourceDisclosure::KeepMergesAndStyles, 66),
            (
                "source partial merges",
                SourceDisclosure::PartialSourceMerges,
                66,
            ),
            (
                "source drop styles",
                SourceDisclosure::KeepMergesDropStyles,
                64,
            ),
            (
                "source drop both",
                SourceDisclosure::DropSourceMergesAndStyles,
                62,
            ),
        ] {
            cases.push((
                name.to_string(),
                source_disclosure(disclosure).to_string(),
                limit,
            ));
        }

        for (name, origin, limit) in [
            ("open encoding detected", EncodingOrigin::Detected, 21),
            ("open encoding explicit", EncodingOrigin::Explicit, 12),
        ] {
            let encoding = EncodingOutcome {
                encoding: FileEncoding::Windows1252,
                origin,
            };
            cases.push((
                name.to_string(),
                open_notice("book.csv", &LoadSummary::default(), Some(encoding)),
                limit,
            ));
        }
        for (name, rows, cols, limit) in [
            ("open truncation rows and cols", true, true, 29),
            ("open truncation rows", true, false, 19),
            ("open truncation cols", false, true, 17),
        ] {
            let summary = LoadSummary {
                truncation: CsvTruncation { rows, cols },
                ..LoadSummary::default()
            };
            cases.push((
                name.to_string(),
                open_notice("book.csv", &summary, None),
                limit,
            ));
        }
        let summary = LoadSummary {
            dropped_formulas: MAX_ROWS,
            ..LoadSummary::default()
        };
        cases.push((
            "open dropped formulas".to_string(),
            open_notice("book.xlsx", &summary, None),
            25,
        ));
        cases.push((
            "open read-only hint".to_string(),
            open_notice("book.ods", &LoadSummary::default(), None),
            33,
        ));
        for (name, merges, limit) in [
            (
                "open merge read failures",
                MergeSummary {
                    read_failures: MAX_ROWS,
                    ..MergeSummary::default()
                },
                25,
            ),
            (
                "open invalid merges",
                MergeSummary {
                    applies: MergeApplyCounts {
                        invalid: MAX_ROWS,
                        ..MergeApplyCounts::default()
                    },
                    ..MergeSummary::default()
                },
                19,
            ),
            (
                "open overlapping merges",
                MergeSummary {
                    applies: MergeApplyCounts {
                        overlap: MAX_ROWS,
                        ..MergeApplyCounts::default()
                    },
                    ..MergeSummary::default()
                },
                19,
            ),
            (
                "open oversized merges",
                MergeSummary {
                    applies: MergeApplyCounts {
                        oversized: MAX_ROWS,
                        ..MergeApplyCounts::default()
                    },
                    ..MergeSummary::default()
                },
                27,
            ),
            (
                "open merge area budget",
                MergeSummary {
                    applies: MergeApplyCounts {
                        over_total: MAX_ROWS,
                        ..MergeApplyCounts::default()
                    },
                    ..MergeSummary::default()
                },
                35,
            ),
            (
                "open covered values",
                MergeSummary {
                    applies: MergeApplyCounts {
                        covered_values: MAX_ROWS,
                        ..MergeApplyCounts::default()
                    },
                    ..MergeSummary::default()
                },
                27,
            ),
        ] {
            let summary = LoadSummary {
                merges,
                ..LoadSummary::default()
            };
            cases.push((
                name.to_string(),
                open_notice("book.xlsx", &summary, None),
                limit,
            ));
        }
        for (name, styles, limit) in [
            (
                "open style read failures",
                StyleSummary {
                    read_failures: MAX_ROWS,
                    ..StyleSummary::default()
                },
                25,
            ),
            (
                "open style scan skipped",
                StyleSummary {
                    scan_skipped: MAX_ROWS,
                    ..StyleSummary::default()
                },
                31,
            ),
        ] {
            let summary = LoadSummary {
                styles,
                ..LoadSummary::default()
            };
            cases.push((
                name.to_string(),
                open_notice("book.xlsx", &summary, None),
                limit,
            ));
        }

        let full = MergeRect::new(0, 0, MAX_ROWS - 1, MAX_COLS - 1);
        for (name, applied, limit) in [
            (
                "merge plain",
                MergeApplied {
                    rect: full,
                    cleared: 0,
                },
                18,
            ),
            (
                "merge clears contents",
                MergeApplied {
                    rect: full,
                    cleared: MAX_ROWS,
                },
                39,
            ),
        ] {
            cases.push((name.to_string(), merge(applied), limit));
        }
        for (name, panes, limit) in [
            (
                "frozen rows and cols",
                FrozenPanes::new(MAX_ROWS, MAX_COLS),
                25,
            ),
            ("frozen rows", FrozenPanes::new(MAX_ROWS, 0), 15),
            ("frozen cols", FrozenPanes::new(0, MAX_COLS), 13),
        ] {
            cases.push((name.to_string(), frozen(panes), limit));
        }

        for (refusal, name, limit) in [
            (FillRefusal::NotSingleAxis, "fill not single axis", 16),
            (FillRefusal::NoTarget, "fill no target", 12),
            (FillRefusal::NoSeed, "fill no seed", 16),
            (FillRefusal::MixedSeeds, "fill mixed seeds", 24),
            (FillRefusal::UnsupportedSeed, "fill unsupported seed", 39),
            (FillRefusal::MergedRange, "fill merged range", 30),
            (FillRefusal::DateOutOfRange, "fill date range", 16),
            (FillRefusal::NumberOutOfRange, "fill number range", 16),
        ] {
            cases.push((name.to_string(), fill_refusal(refusal).to_string(), limit));
        }

        cases.push((
            "save refusal: no target".to_string(),
            save_refusal(SaveRefusal::NoTarget),
            29,
        ));
        // ADR-0054 §3：範圍編輯的「已套用」有兩個固定形狀；名字清單是使用者
        // 資料，不進表。
        cases.push((
            "range applied".to_string(),
            range_applied(MAX_ROWS, 0, None, 0),
            17,
        ));
        cases.push((
            "range applied errors and precision".to_string(),
            range_applied(MAX_ROWS, MAX_ROWS, None, MAX_ROWS),
            59,
        ));

        // 無法解析公式的尾註（ADR-0067）：接在基句後面，數字取模型上界。
        cases.push((
            "skipped formula note".to_string(),
            skipped_note(MAX_ROWS),
            34,
        ));

        let mut widest = 0;
        for (name, sentence, limit) in &cases {
            let width = crate::text::display_width(sentence);
            assert!(
                width <= *limit,
                "{name}: {width} > {limit} columns: {sentence}"
            );
            widest = widest.max(width);
        }
        assert_eq!(
            cases.len(),
            36,
            "every fixed sentence shape is in the table"
        );
        assert_eq!(widest, 66, "the widest fixed sentence stays at 66 columns");
    }

    #[test]
    fn range_applied_summarizes_errors_and_precision() {
        // #109／#157：範圍編輯的「已套用」只有這一句；錯誤統計與精度損失
        // 依序接在括號裡，兩者都沒有時不加括號。
        assert_eq!(range_applied(6, 0, None, 0), "已套用 6 格");
        assert_eq!(range_applied(2, 1, None, 0), "已套用 2 格（1 格公式錯誤）");
        assert_eq!(range_applied(2, 0, None, 1), "已套用 2 格（1 格精度損失）");
        assert_eq!(
            range_applied(2, 1, None, 1),
            "已套用 2 格（1 格公式錯誤、1 格精度損失）"
        );
    }

    #[test]
    fn range_applied_names_unsupported_functions_and_caps_the_list() {
        // #157：錯誤格全是未支援名字時改詞，名字沿用 `name_list` 的
        // 「最多 3 個＋等」規則。
        let one = ["VLOOKUP".to_string()];
        assert_eq!(
            range_applied(2, 2, Some(&one), 0),
            "已套用 2 格（2 格公式不支援：VLOOKUP）"
        );
        let many: Vec<String> = ["SUMIF", "VLOOKUP", "TEXTJOIN", "IFNA"]
            .into_iter()
            .map(str::to_string)
            .collect();
        assert_eq!(
            range_applied(4, 4, Some(&many), 0),
            "已套用 4 格（4 格公式不支援：SUMIF、VLOOKUP、TEXTJOIN 等）"
        );
    }

    #[test]
    fn save_acks_add_the_clear_note_only_when_a_clear_failed() {
        // #205：`已存檔`／`已另存` 的形狀逐字沿用，加註只在暫存檔清不掉時
        // 出現；路徑是使用者資料，所以不進寬度表。
        let path = Path::new("book.xlsx");
        assert_eq!(saved(path, false), "已存檔 book.xlsx");
        assert_eq!(saved(path, true), "已存檔 book.xlsx（暫存檔清除失敗）");
        assert_eq!(saved_as(path, false), "已另存 book.xlsx");
        assert_eq!(saved_as(path, true), "已另存 book.xlsx（暫存檔清除失敗）");
    }

    #[test]
    fn status_has_no_app_dependency() {
        // ADR-0052 §1：本模組在 orchestrator 之下，不回頭依賴它；文案的
        // sink（狀態列欄位、log、`&mut self`）留在呼叫端。
        let src = include_str!("status.rs");
        let forbidden = format!("crate::{}", "app");
        assert!(
            !src.contains(&forbidden),
            "status.rs must not depend on the orchestrator module"
        );
    }

    #[test]
    fn status_has_no_ui_dependency() {
        // ADR-0052 §1：列首與畫面屬 `ui`，本模組只回 `String`（列首仍由
        // `ui::draw_main` 組）。
        let src = include_str!("status.rs");
        for forbidden in [
            format!("crate::{}", "ui"),
            concat!("rat", "atui").to_string(),
        ] {
            assert!(
                !src.contains(&forbidden),
                "status.rs must not depend on {forbidden:?}"
            );
        }
    }

    #[test]
    fn status_has_no_side_effects() {
        // ADR-0052 §1：純文字模組——沒有 log、時鐘、檔案系統或行程環境，
        // 所以句子層的測試不需要暫存目錄。
        let src = include_str!("status.rs");
        for forbidden in ["fs", "time", "process", "env", "io"] {
            let needle = format!("std::{}", forbidden);
            assert!(
                !src.contains(&needle),
                "status.rs must not use {needle:?} (no side effects)"
            );
        }
        // 標準 I/O 之外，磁碟模組本身也不得進來：`status` 只收事實。
        let io = format!("crate::{}", "io");
        assert!(
            !src.contains(&io),
            "status.rs must not depend on the io module"
        );
    }

    #[test]
    fn skipped_note_names_the_count_and_the_policy() {
        // 貼上、填滿、結構調整與重播共用同一個片語（ADR-0067）。
        assert_eq!(skipped_note(1), "（1 條公式無法解析，未改寫）");
        assert_eq!(skipped_note(3), "（3 條公式無法解析，未改寫）");
        assert_eq!(with_skipped_note("已貼上 3 格", 0), "已貼上 3 格");
        assert_eq!(
            with_skipped_note("已貼上 3 格", 2),
            "已貼上 3 格（2 條公式無法解析，未改寫）"
        );
    }
}
