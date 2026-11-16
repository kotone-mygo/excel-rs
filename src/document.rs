//! 文件：一份文件的識別（活頁簿、作用中工作表、存檔目標、寫出慣例與基準）。
//!
//! `Document` 是「一份文件」的唯一擁有者，欄位全部私有：`app` 只能經
//! [`Document::install`] 建構、經 [`Document::record_write`] 認領一次成功
//! 的寫出，其餘存取都是唯讀查詢或活頁簿內容的借出。識別欄位（基準、存檔
//! 目標、寫出慣例）沒有 setter，所以「換文件忘了換基準」是編譯錯誤，不是
//! 安靜的漂移。
//!
//! 這個模組不做 I/O，也不依賴 `load`／`io`／`ui` 或讀取器的型別：`Install`
//! 只收扁平事實。跨層只許 `app` 呼叫 `document`；`document` 只依賴 `model`、
//! `commit` 與 `encoding`。

use std::path::{Path, PathBuf};

use crate::commit;
use crate::encoding::WriteConvention;
use crate::model::Workbook;

/// 一份文件的識別：活頁簿、作用中工作表、存檔目標、寫出慣例、上次寫出時的
/// 檔案內容（未存檔比對的基準）與由比對推導的髒快取。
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
    saved_content: commit::FileContent,
    /// 目前檔案內容是否與基準不同（快取；唯一查詢是 [`Document::is_dirty`]）。
    unsaved: bool,
}

/// 安裝一份文件的扁平事實。
///
/// 四個具名建構子對應四條進入文件的路徑；呼叫端只描述事實（活頁簿、目標、
/// 慣例、基準），預設值留在建構子裡：未給基準時是活頁簿自身的投影，未給
/// 慣例時是 UTF-8／無 BOM／LF。`Document::install` 是唯一建構子。
pub(crate) enum Install {
    /// 開啟既有檔案：基準是活頁簿自身的投影。
    Opened {
        /// 載入的活頁簿。
        workbook: Workbook,
        /// 存檔目標（開啟的路徑）。
        path: PathBuf,
        /// 來源的寫出慣例。
        convention: WriteConvention,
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
    },
    /// 當機還原另存：基準是剛寫出的活頁簿投影。
    ///
    /// #183 的六個安裝者仍走相容接縫（另存走 `Recovered` 語意）；
    /// #184 把另存接上這個入口。
    #[allow(dead_code)]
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
    /// 開啟既有檔案；基準由活頁簿投影得出。
    pub(crate) fn opened(workbook: Workbook, path: PathBuf, convention: WriteConvention) -> Self {
        Self::Opened {
            workbook,
            path,
            convention,
        }
    }

    /// 空白新檔；未命名時 `path` 為 `None`。
    pub(crate) fn blank(path: Option<PathBuf>) -> Self {
        Self::Blank { path }
    }

    /// 當機還原取回；基準與慣例由呼叫端描述。
    pub(crate) fn recovered(
        workbook: Workbook,
        baseline: commit::FileContent,
        convention: WriteConvention,
        path: PathBuf,
    ) -> Self {
        Self::Recovered {
            workbook,
            baseline,
            convention,
            path,
        }
    }

    /// 當機還原另存；基準是剛寫出的檔案內容。
    #[allow(dead_code)]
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
        let (workbook, save_target, write_convention, saved_content) = match install {
            Install::Opened {
                workbook,
                path,
                convention,
            } => {
                let baseline = commit::file_content(&workbook);
                (workbook, Some(path), convention, baseline)
            }
            Install::Blank { path } => {
                let workbook = Workbook::new();
                let baseline = commit::file_content(&workbook);
                (workbook, path, WriteConvention::default(), baseline)
            }
            Install::Recovered {
                workbook,
                baseline,
                convention,
                path,
            }
            | Install::SavedAs {
                workbook,
                baseline,
                convention,
                path,
            } => (workbook, Some(path), convention, baseline),
        };
        let mut document = Self {
            workbook,
            sheet: 0,
            save_target,
            write_convention,
            saved_content,
            unsaved: false,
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

    /// 目前檔案內容是否與基準不同（快取答案；畫面與 `:q` 都讀這個）。
    pub(crate) fn is_dirty(&self) -> bool {
        self.unsaved
    }

    /// 以目前活頁簿重新投影並更新髒快取。
    ///
    /// 只由提交接縫的兩個分支與本模組的安裝／替換／寫出認領呼叫；其他地
    /// 方讀 [`Document::is_dirty`] 的快取答案。
    pub(crate) fn refresh_dirty(&mut self) {
        self.unsaved = commit::file_content(&self.workbook) != self.saved_content;
    }

    /// 寫出成功後的唯一認領：更新基準、存檔目標與寫出慣例。
    ///
    /// 寫出前的拒絕與揭露序列不在這裡（那是存檔計畫）；失敗時呼叫端不呼
    /// 叫，所以基準與目標只在成功後才移動。`convention` 是這次寫出的慣例：
    /// xlsx 的寫出忽略慣例，呼叫端傳入目前慣例，因此等於不變。
    pub(crate) fn record_write(&mut self, target: &Path, convention: WriteConvention) {
        self.saved_content = commit::file_content(&self.workbook);
        self.save_target = Some(target.to_path_buf());
        self.write_convention = convention;
        self.refresh_dirty();
    }

    /// 情境 hook：只設定存檔目標（測試專用；不落盤、不改基準與髒狀態）。
    #[cfg(test)]
    pub(crate) fn stage_save_target(&mut self, path: PathBuf) {
        self.save_target = Some(path);
    }
}
