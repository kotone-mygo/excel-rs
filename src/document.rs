//! 文件：一份文件的識別（活頁簿、作用中工作表、存檔目標、寫出慣例、基準與
//! 兩種存檔揭露）。
//!
//! `Document` 是「一份文件」的唯一擁有者，欄位全部私有：`app` 只能經
//! [`Document::install`] 建構、經 [`Document::record_write`] 認領一次成功
//! 的寫出；其餘存取都是唯讀查詢或活頁簿內容的借出。識別欄位（基準、存檔
//! 目標、寫出慣例）沒有 setter；揭露只能經
//! [`Document::take_source_disclosure`]／[`Document::claim_content_disclosure`]
//! 消耗或認領，成功寫出後由 [`Document::record_write`] 結算。所以「換文件
//! 忘了換基準」是編譯錯誤，不是安靜的漂移。
//!
//! 揭露只存事實、不存句子（文案由 `status` 組）：[`SourceDisclosure`] 屬於
//! 文件（每份文件一次，版本由安裝時的事實定案），內容的揭露屬於內容
//! （以 `content_revision` 為鍵，內容一變就重新計算；同一份內容只說一次）。
//!
//! 這個模組不做 I/O，也不依賴 `load`／`io`／`ui` 或讀取器的型別：`Install`
//! 只收扁平事實。跨層只許 `app` 呼叫 `document`；`document` 只依賴 `model`、
//! `commit` 與 `encoding`。

use std::path::{Path, PathBuf};

use crate::commit;
use crate::encoding::WriteConvention;
use crate::model::Workbook;

/// 來源的事實（#185、#200、#201）：這次載入的來源能力決定重建會丟掉什麼。
///
/// 版本在安裝時由載入端依來源能力（合併與樣式）與這次讀取是否失敗定案
/// （正常讀到、讀不到、部分失敗），**不**從存檔目標推導。每份文件至多揭露
/// 一次，顯示即消耗。四個版本對應四句文案（ADR-0041 §3、ADR-0048 §5、
/// ADR-0049 §4）。
#[allow(clippy::enum_variant_names)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SourceDisclosure {
    /// xlsx 家族讀得到合併與樣式：值、公式、合併、填色與字色都保留。
    KeepMergesAndStyles,
    /// 讀得到合併與樣式，但這次有表合併讀取失敗：目前文件中的合併保留，
    /// 失敗張表的來源合併不會（#190）。張數留在開檔狀態列。
    PartialSourceMerges,
    /// 來源讀得到合併但沒有樣式 API（xls）：值、公式與合併保留，來源填色
    /// 與字色不保留（#200、#201）。
    KeepMergesDropStyles,
    /// 來源兩者都讀不到（xlsb／ods）：來源的合併、填色與字色都不保留。
    DropSourceMergesAndStyles,
}

/// 一次成功寫出的種類（#185）：認領時只兌現對應的那一種揭露。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WriteKind {
    /// xlsx 家族寫出：不動寫出慣例，清掉來源的事實。
    Xlsx,
    /// CSV 寫出：更新寫出慣例，並把內容的事實結算到剛寫出的內容世代。
    Csv {
        /// 這次寫出的內容世代。
        revision: u64,
    },
}

/// 一份文件的識別：活頁簿、作用中工作表、存檔目標、寫出慣例、上次寫出時的
/// 檔案內容（未存檔比對的基準）、由比對推導的髒快取與兩種存檔揭露。
///
/// `sheet` 跟著活頁簿走：它是活頁簿集合的索引，索引與集合分屬兩個型別就沒
/// 有人維持 `sheet < sheets.len()`。髒快取保留是因為畫面每幀都讀
/// [`Document::is_dirty`]；重算投影只發生在安裝、整本替換與寫出認領。
pub(crate) struct Document {
    /// 活頁簿。
    workbook: Workbook,
    /// 作用中工作表索引（恆 `0..sheet_count()`，空簿為 0）。
    sheet: usize,
    /// 存檔目標（`None` 表示尚未指定）。
    save_target: Option<PathBuf>,
    /// 文件的寫出慣例（CSV 有意義；新檔是 UTF-8／無 BOM／LF）。
    write_convention: WriteConvention,
    /// 上次開啟或上次成功寫出的檔案內容（未存檔比對基準）。
    baseline: commit::FileContent,
    /// 目前檔案內容是否與基準不同（快取；唯一查詢是 [`Document::is_dirty`]）。
    unsaved: bool,
    /// 來源的事實（#185）：每份文件一次，顯示即消耗。
    source_disclosure: Option<SourceDisclosure>,
    /// 內容的事實（#185）：已揭露的內容世代；成功寫出後結算到剛寫出的世代。
    ///
    /// 結算不是清除：同一份內容換 csv 目標不再揭露（US4），內容一變才因
    /// 世代不同而重新計算。
    content_disclosure: Option<u64>,
}

/// 安裝一份文件的扁平事實。
///
/// 四個具名建構子對應四條進入文件的路徑；呼叫端只描述事實（活頁簿、目標、
/// 慣例、基準、來源的揭露），預設值留在建構子裡：未給基準時是活頁簿自身的
/// 投影，未給慣例時是 UTF-8／無 BOM／LF。`Document::install` 是唯一建構子。
pub(crate) enum Install {
    /// 開啟既有檔案：基準是活頁簿自身的投影。
    Opened {
        /// 載入的活頁簿。
        workbook: Workbook,
        /// 存檔目標（開啟的路徑）。
        path: PathBuf,
        /// 來源的寫出慣例。
        convention: WriteConvention,
        /// 來源的事實（版本由載入定案；CSV 為 `None`）。
        notice: Option<SourceDisclosure>,
    },
    /// 空白新檔：基準是空白活頁簿的投影，慣例是預設值。
    Blank {
        /// 存檔目標；未命名新檔為 `None`。
        path: Option<PathBuf>,
    },
    /// 當機還原取回：基準可不同於活頁簿（主檔內容）。
    Recovered {
        /// 取回的活頁簿。
        workbook: Workbook,
        /// 未存檔基準（主檔的檔案內容）。
        baseline: commit::FileContent,
        /// 主檔的寫出慣例。
        convention: WriteConvention,
        /// 存檔目標（原路徑）。
        path: PathBuf,
        /// 來源的事實（復原讀 xlsx autosave，固定「保留合併」）。
        notice: Option<SourceDisclosure>,
    },
    /// 當機還原另存：基準是剛寫出的活頁簿投影。
    ///
    /// 另存是新寫出的文件，沒有來源的揭露；寫出慣例一律是
    /// `WriteConvention::default()`（ADR-0053 §5）——`pending` 階段還沒載入
    /// 主檔，從一份無關的目前文件繼承慣例是隱藏的耦合。
    SavedAs {
        /// 寫出的活頁簿。
        workbook: Workbook,
        /// 剛寫出的檔案內容。
        baseline: commit::FileContent,
        /// 這次寫出使用的慣例。
        convention: WriteConvention,
        /// 另存目標。
        path: PathBuf,
    },
}

impl Install {
    /// 開啟既有檔案；基準由活頁簿投影得出，來源的事實由載入端描述。
    pub(crate) fn opened(
        workbook: Workbook,
        path: PathBuf,
        convention: WriteConvention,
        notice: Option<SourceDisclosure>,
    ) -> Self {
        Self::Opened {
            workbook,
            path,
            convention,
            notice,
        }
    }

    /// 空白新檔；未命名時 `path` 為 `None`。
    pub(crate) fn blank(path: Option<PathBuf>) -> Self {
        Self::Blank { path }
    }

    /// 當機還原取回；基準、慣例與來源的事實由呼叫端描述。
    pub(crate) fn recovered(
        workbook: Workbook,
        baseline: commit::FileContent,
        convention: WriteConvention,
        path: PathBuf,
        notice: Option<SourceDisclosure>,
    ) -> Self {
        Self::Recovered {
            workbook,
            baseline,
            convention,
            path,
            notice,
        }
    }

    /// 當機還原另存；基準是剛寫出的檔案內容。
    ///
    /// `convention` 帶著這次寫出實際使用的慣例，而它一律是
    /// `WriteConvention::default()`（ADR-0053 §5）。
    pub(crate) fn saved_as(
        workbook: Workbook,
        baseline: commit::FileContent,
        convention: WriteConvention,
        path: PathBuf,
    ) -> Self {
        Self::SavedAs {
            workbook,
            baseline,
            convention,
            path,
        }
    }
}

impl Document {
    /// 安裝一份文件：把事實展開成完整狀態，並以基準重算髒快取。
    ///
    /// 這是唯一的建構子；作用中工作表一律從第 0 張起（換文件回到第一張）。
    pub(crate) fn install(install: Install) -> Self {
        let (workbook, save_target, write_convention, baseline, notice) = match install {
            Install::Opened {
                workbook,
                path,
                convention,
                notice,
            } => {
                let baseline = commit::file_content(&workbook);
                (workbook, Some(path), convention, baseline, notice)
            }
            Install::Blank { path } => {
                let workbook = Workbook::new();
                let baseline = commit::file_content(&workbook);
                (workbook, path, WriteConvention::default(), baseline, None)
            }
            Install::Recovered {
                workbook,
                baseline,
                convention,
                path,
                notice,
            } => (workbook, Some(path), convention, baseline, notice),
            Install::SavedAs {
                workbook,
                baseline,
                convention,
                path,
            } => (workbook, Some(path), convention, baseline, None),
        };
        let mut document = Self {
            workbook,
            sheet: 0,
            save_target,
            write_convention,
            baseline,
            unsaved: false,
            source_disclosure: notice,
            content_disclosure: None,
        };
        document.refresh_dirty();
        document
    }

    /// 活頁簿唯讀借出（畫面層與寫出共用）。
    pub(crate) fn workbook(&self) -> &Workbook {
        &self.workbook
    }

    /// 活頁簿可變借出（畫面層大量就地編輯）。
    ///
    /// 借出期間不能同時呼叫 [`Document::sheet`]；需要索引時先讀成區域變數。
    /// 新增／刪除／重排工作表後，呼叫端必須以 [`Document::select_sheet`] 或
    /// [`Document::clamp_sheet`] 維持索引合法。
    pub(crate) fn workbook_mut(&mut self) -> &mut Workbook {
        &mut self.workbook
    }

    /// 整本活頁簿替換（undo／redo 與失敗回滾的唯一入口）。
    ///
    /// 內部刷新髒快取與作用中工作表的夾取，呼叫端不必記得「換簿之後要刷新」。
    pub(crate) fn replace_workbook(&mut self, workbook: Workbook) {
        self.workbook = workbook;
        self.clamp_sheet();
        self.refresh_dirty();
    }

    /// 作用中工作表索引。
    pub(crate) fn sheet(&self) -> usize {
        self.sheet
    }

    /// 工作表數量。
    pub(crate) fn sheet_count(&self) -> usize {
        self.workbook.sheet_count()
    }

    /// 選取作用中工作表；呼叫端先驗證範圍（沿用各命令既有的錯誤訊息）。
    pub(crate) fn select_sheet(&mut self, index: usize) {
        debug_assert!(
            index < self.sheet_count(),
            "active sheet index must stay in bounds"
        );
        self.sheet = index;
    }

    /// 刪表或還原後把作用中工作表夾回合法範圍（空簿兜底 0）。
    pub(crate) fn clamp_sheet(&mut self) {
        let count = self.sheet_count();
        self.sheet = if count == 0 {
            0
        } else {
            self.sheet.min(count - 1)
        };
    }

    /// 存檔目標。
    pub(crate) fn save_target(&self) -> Option<&Path> {
        self.save_target.as_deref()
    }

    /// 文件目前的寫出慣例。
    pub(crate) fn write_convention(&self) -> WriteConvention {
        self.write_convention
    }

    /// 取出並消耗來源的事實（顯示即消耗：第一次 `:w` 只揭露、不寫）。
    ///
    /// xlsx 家族目標的揭露文案由 `status` 組；`Document` 只回事實。
    pub(crate) fn take_source_disclosure(&mut self) -> Option<SourceDisclosure> {
        self.source_disclosure.take()
    }

    /// 認領這一代內容的 CSV 損失揭露：同一代只揭露一次。
    ///
    /// 回 `true` 表示這是第一次（已記錄、可以顯示）；回 `false` 表示這一代
    /// 已經揭露過，呼叫端不再顯示。寫出成功後由 [`Document::record_write`]
    /// 把已揭露的世代結算到剛寫出的世代——結算不是忘掉，所以同一份內容
    /// 換另一個 csv 目標、或再 `:w` 一次都保持安靜。
    pub(crate) fn claim_content_disclosure(&mut self, revision: u64) -> bool {
        if self.content_disclosure == Some(revision) {
            return false;
        }
        self.content_disclosure = Some(revision);
        true
    }

    /// 來源的存檔揭露（重建版）是否還在等待顯示（測試查詢）。
    #[cfg(test)]
    pub(crate) fn source_disclosure_pending(&self) -> bool {
        self.source_disclosure.is_some()
    }

    /// 目前檔案內容是否與基準不同（快取答案；畫面與 `:q` 都讀這個）。
    pub(crate) fn is_dirty(&self) -> bool {
        self.unsaved
    }

    /// 以目前活頁簿重新投影並更新髒快取。
    ///
    /// 只由提交接縫的兩個分支與本模組的安裝／替換／寫出認領呼叫；其他地
    /// 方讀 [`Document::is_dirty`] 的快取答案。
    pub(crate) fn refresh_dirty(&mut self) {
        self.unsaved = commit::file_content(&self.workbook) != self.baseline;
    }

    /// 寫出成功後的唯一認領：更新基準、存檔目標，並兌現這次寫出的那一種
    /// 揭露。
    ///
    /// 寫出前的拒絕與揭露序列不在這裡（那是存檔計畫）；失敗時呼叫端不呼
    /// 叫，所以基準與目標只在成功後才移動。`convention` 是這次寫出的慣例：
    /// 只有 CSV 會把它變成文件的慣例，xlsx 寫出忽略慣例。`kind` 決定兌現
    /// 哪一種揭露：xlsx 清掉來源的事實（直接 `save()` 不經顯示也需要）；
    /// CSV 把內容的事實結算到剛寫出的內容世代，**不是清成「未揭露」**——
    /// 結算後同一份內容換下一個 csv 目標或再寫一次都不重新揭露。兩種揭露
    /// 互不消耗。
    pub(crate) fn record_write(
        &mut self,
        target: &Path,
        convention: WriteConvention,
        kind: WriteKind,
    ) {
        self.baseline = commit::file_content(&self.workbook);
        self.save_target = Some(target.to_path_buf());
        match kind {
            WriteKind::Xlsx => self.source_disclosure = None,
            WriteKind::Csv { revision } => {
                self.write_convention = convention;
                self.content_disclosure = Some(revision);
            }
        }
        self.refresh_dirty();
    }

    /// 情境 hook：只設定存檔目標（測試專用；不落盤、不改基準與髒狀態）。
    #[cfg(test)]
    pub(crate) fn stage_save_target(&mut self, path: PathBuf) {
        self.save_target = Some(path);
    }
}
