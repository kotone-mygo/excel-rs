//! 存檔計畫（#192、ADR-0042）與寫出值（#205、ADR-0053）：一次寫出的判定、
//! 寫出與清理。
//!
//! 判定與寫出分成兩段，順序是型別上的不變量而不是註解：
//!
//! - [`SavePlan::prepare`] 解析目標、交給 [`WriteJob::for_path`] 判拒絕與建
//!   writer、決定揭露，回 [`Prepared`]。拒絕在任何揭露被消耗之前；
//!   `Prepared::Disclosed` 不帶可執行的計畫，`Ready` 只能由下一次 `prepare`
//!   產生。
//! - [`WriteJob::write`] 寫檔 → 清該目標的暫存檔；[`WriteJob::finish`] 清舊
//!   目標的暫存檔。主檔失敗即 `Err`，兩次清除都不發生；清除失敗只回報事實。
//! - [`SavePlan::execute`] 把兩者接上結算：`write` → `record_write` → `finish`。
//!   復原另存是同一對方法的第二個 adapter（`:w` 是第一個），以「安裝新文件」
//!   代替記錄寫出。
//!
//! 文案、狀態列、自動暫存時鐘與 `:wq` 的離開判定留在 `app`：這裡只回事實
//! （[`SaveRefusal`]、[`SaveDisclosure`]、[`Saved`]）。`io` 的 writer 是值
//! （[`crate::io::Writer`]），非存檔格式由 writer 自己拒絕。
//!
//! 依賴方向：`app → save → io`／`document`；`document` 不 import 這裡或
//! `io`，只依賴 `model`／`commit`／`encoding`（ADR-0040 §3）。

use std::path::{Path, PathBuf};

use crate::document::{Document, SourceDisclosure, WriteKind};
use crate::encoding::{FileEncoding, WriteConvention};
use crate::format::Format;
use crate::io::{self, IoError, Writer};
use crate::model::Workbook;

/// 一次 `:w`／`:wq` 的請求（#192）：目標省略時寫回文件的存檔目標；
/// `encoding` 是 `:w ++enc=` 的覆寫，只作用於 CSV。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SaveRequest {
    /// 這次要寫的路徑；`None` 代表文件的存檔目標。
    pub(crate) target: Option<PathBuf>,
    /// `++enc=` 的編碼覆寫（只適用於 CSV）。
    pub(crate) encoding: Option<FileEncoding>,
}

/// 存檔被拒的原因（#192）：句子由 `status` 組，逐字沿用既有文案。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SaveRefusal {
    /// 請求與文件都沒有存檔目標。
    NoTarget,
    /// 目標不是存檔格式（`.xlsx`／`.csv`）。
    NotSaveTarget(PathBuf),
    /// `++enc=` 用在非 CSV 目標。
    EncodingNotApplicableCsv,
}

/// `prepare` 的結果（#192）：拒絕、揭露、可執行的計畫三選一。
///
/// `Disclosed` 刻意不帶 [`SavePlan`]：兩次 `:w` 之間內容可以變，第二次是
/// 一次新的判定，不能沿用上一次的計畫。
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Prepared {
    /// 這次不寫，顯示拒絕原因。
    Refused(SaveRefusal),
    /// 這次只揭露、不寫；下一次 `prepare` 才是 `Ready`。
    Disclosed(SaveDisclosure),
    /// 唯一可執行的計畫。
    Ready(SavePlan),
}

/// 這次存檔要先顯示的揭露（#192）：來源的重建損失（xlsx）或內容的損失
/// （CSV）。兩者互不消耗。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SaveDisclosure {
    /// 來源的事實（三句重建文案）。
    Source(SourceDisclosure),
    /// CSV 寫出會丟掉的內容（八句文案由 `status` 依事實組）。
    Content(Loss),
}

/// CSV 寫出會丟掉的事實（#192、#200、#201、ADR-0060）：只有作用中工作表會
/// 寫出，公式變成值，合併、填色、字色與水平對齊不承載。保留計數而不是句
/// 子——文案與 100 欄預算留在 `app`（ADR-0042 §5、ADR-0037、ADR-0048、
/// ADR-0049）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Loss {
    /// 作用中工作表的公式格數。
    pub(crate) formulas: usize,
    /// 作用中工作表以外的工作表數。
    pub(crate) other_sheets: usize,
    /// 作用中工作表是否有合併。
    pub(crate) merged: bool,
    /// 作用中工作表有填色的格數（含沒有值的格）。
    pub(crate) fills: usize,
    /// 作用中工作表有明設字色的格數（含沒有值的格）。
    pub(crate) font_colours: usize,
    /// 作用中工作表有明設對齊的格數（含沒有值的格）。
    pub(crate) alignments: usize,
}

impl Loss {
    /// 從活頁簿與作用中工作表索引算出這次 CSV 寫出會丟掉什麼。
    pub(crate) fn of(workbook: &Workbook, active_sheet: usize) -> Self {
        let sheet = workbook.sheets.get(active_sheet);
        let formulas = sheet.map_or(0, |sheet| {
            sheet
                .iter_cells()
                .filter(|(_, cell)| cell.is_formula())
                .count()
        });
        let other_sheets = workbook.sheets.len().saturating_sub(1);
        let merged = sheet.is_some_and(|sheet| !sheet.merges().is_empty());
        let fills = sheet.map_or(0, |sheet| {
            sheet
                .iter_cells()
                .filter(|(_, cell)| cell.style.fill.is_some())
                .count()
        });
        let font_colours = sheet.map_or(0, |sheet| {
            sheet
                .iter_cells()
                .filter(|(_, cell)| cell.style.font_colour.is_some())
                .count()
        });
        let alignments = sheet.map_or(0, |sheet| {
            sheet
                .iter_cells()
                .filter(|(_, cell)| cell.style.alignment.is_some())
                .count()
        });
        Self {
            formulas,
            other_sheets,
            merged,
            fills,
            font_colours,
            alignments,
        }
    }

    /// 完全沒有損失：CSV 可以直接寫、不揭露。
    pub(crate) fn is_lossless(self) -> bool {
        self.formulas == 0
            && self.other_sheets == 0
            && !self.merged
            && self.fills == 0
            && self.font_colours == 0
            && self.alignments == 0
    }
}

/// 一次寫出（#205、ADR-0053 §1）：目標、writer、這次實際使用的慣例與舊目標。
///
/// 建構規則就是 ADR-0042 §4 的第 2–3 步：格式拒絕 → `++enc` 適用拒絕 → 把
/// 編碼折進慣例 → 建 writer。[`SavePlan::execute`] 與復原另存是它的兩個
/// adapter，差別只在結算：記錄寫出，或安裝一份新文件。
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct WriteJob {
    /// 這次寫出的路徑。
    target: PathBuf,
    /// 依值分派的 writer（CSV 帶工作表與慣例）。
    writer: Writer,
    /// 這次實際使用的寫出慣例（CSV 已折過 `++enc`）。
    convention: WriteConvention,
    /// 寫出前的存檔目標；不同才清它的暫存檔。
    previous_target: Option<PathBuf>,
}

impl WriteJob {
    /// 由目標與參數建一次寫出（#205、ADR-0042 §4）。
    ///
    /// `sheet` 與 `convention` 是呼叫端給的來源事實（`:w` 取文件的作用中工作
    /// 表與慣例，另存取預設）；`encoding` 只在 CSV 目標上折進慣例。格式拒絕
    /// 先於 `++enc` 適用拒絕，結果由呼叫端顯示。
    pub(crate) fn for_path(
        target: PathBuf,
        previous_target: Option<PathBuf>,
        sheet: usize,
        convention: WriteConvention,
        encoding: Option<FileEncoding>,
    ) -> Result<Self, SaveRefusal> {
        if !Format::is_save_target(&target) {
            return Err(SaveRefusal::NotSaveTarget(target));
        }
        let is_csv = Format::is_csv(&target);
        if encoding.is_some() && !is_csv {
            return Err(SaveRefusal::EncodingNotApplicableCsv);
        }
        let convention = match encoding {
            Some(encoding) => convention.with_encoding(encoding),
            None => convention,
        };
        let writer = if is_csv {
            Writer::Csv { sheet, convention }
        } else {
            Writer::Xlsx
        };
        Ok(Self {
            target,
            writer,
            convention,
            previous_target,
        })
    }

    /// 寫出主檔並清新目標的暫存檔（#205、ADR-0042 §2）。
    ///
    /// 主檔失敗即 `Err`：不發生任何清除（安全網留給下一次成功存檔）。主檔
    /// 成功後才清這個目標的暫存檔；清不掉仍算寫出成功，只回報事實。
    pub(crate) fn write(&self, workbook: &Workbook) -> Result<Written, IoError> {
        io::save_workbook_with(workbook, &self.target, self.writer)?;
        let autosave_clear_failed = clear_autosave_fact(&self.target);
        Ok(Written {
            target: self.target.clone(),
            convention: self.convention,
            autosave_clear_failed,
        })
    }

    /// 收尾：舊目標不同才清它的暫存檔（#205、ADR-0042 §2）。
    ///
    /// 舊目標的清除失敗只回報事實（呼叫端寫 log），不翻轉已完成的寫出。
    pub(crate) fn finish(self, written: Written) -> Saved {
        let previous_cleanup_failed = self
            .previous_target
            .filter(|old| old != &written.target)
            .and_then(|old| clear_autosave_fact(&old));
        Saved {
            target: written.target,
            autosave_clear_failed: written.autosave_clear_failed,
            previous_cleanup_failed,
        }
    }

    /// 這次寫出的是不是 CSV（揭露屬於哪一種的事實查詢）。
    fn writes_csv(&self) -> bool {
        matches!(self.writer, Writer::Csv { .. })
    }

    /// 這次寫出要結算的種類（`Document::record_write` 的 [`WriteKind`]）。
    fn kind(&self, revision: u64) -> WriteKind {
        if self.writes_csv() {
            WriteKind::Csv { revision }
        } else {
            WriteKind::Xlsx
        }
    }
}

/// 清一條目標的暫存檔（缺檔視成功）：失敗回（暫存檔路徑，原因）。
///
/// 兩個 adapter 的寫出順序共用這一塊：先清新目標，舊目標不同才再清舊目標
/// （ADR-0042 §2、ADR-0053 §1）。
fn clear_autosave_fact(target: &Path) -> Option<(PathBuf, String)> {
    let autosave = io::autosave_path_for(target);
    match io::clear_autosave_at(&autosave) {
        Ok(()) => None,
        Err(err) => Some((autosave, err.to_string())),
    }
}

/// 可執行的存檔計畫（#192）：一次寫出與內容世代。
///
/// 只由 [`SavePlan::prepare`] 的 `Ready` 產生；[`SavePlan::execute`] 消耗它，
/// 所以同一個判定不會被執行兩次。
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct SavePlan {
    /// 這次的寫出值。
    job: WriteJob,
    /// 這次寫出的內容世代（CSV 的揭露結算用）。
    revision: u64,
}

/// 主檔已寫出的事實（#205）：目標、這次的慣例與新目標暫存檔的清除失敗。
///
/// 這是 [`WriteJob::write`] 的產物：寫出已成功，只剩結算（記錄寫出或安裝新
/// 文件）與清理舊目標。
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Written {
    /// 剛寫出的路徑。
    pub(crate) target: PathBuf,
    /// 這次實際使用的寫出慣例（結算時交給 `Document::record_write`）。
    pub(crate) convention: WriteConvention,
    /// 新目標的暫存檔清除失敗（暫存檔路徑＋原因）；仍算寫出成功。
    pub(crate) autosave_clear_failed: Option<(PathBuf, String)>,
}

/// 一次成功寫出的結算事實（#192、#205）：目標與兩個暫存檔清除失敗。
///
/// 兩個失敗事實的路徑都是**暫存檔本身**（不是原檔），`app` 因此不必再推導
/// log 行的路徑（ADR-0053 §3）。狀態列與 log 行由 `app` 組。
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Saved {
    /// 剛寫出的路徑（文件已換過去）。
    pub(crate) target: PathBuf,
    /// 新目標的暫存檔清除失敗（路徑＋原因）；仍算存檔成功，只加註。
    pub(crate) autosave_clear_failed: Option<(PathBuf, String)>,
    /// 舊目標的暫存檔清除失敗（路徑＋原因）；只寫 log。
    pub(crate) previous_cleanup_failed: Option<(PathBuf, String)>,
}

impl Saved {
    /// 兩個暫存檔清除失敗的事實（暫存檔路徑＋原因）：`:w` 與另存都寫 log。
    pub(crate) fn clear_failures(&self) -> impl Iterator<Item = &(PathBuf, String)> {
        self.previous_cleanup_failed
            .iter()
            .chain(self.autosave_clear_failed.iter())
    }

    /// 任一暫存檔清不掉（另存的加註用；`:w` 的加註只看新目標）。
    pub(crate) fn any_clear_failed(&self) -> bool {
        self.autosave_clear_failed.is_some() || self.previous_cleanup_failed.is_some()
    }
}

impl SavePlan {
    /// 判定這次 `:w`（#192、ADR-0042 §4）。
    ///
    /// 順序就是不變量：解析目標 → [`WriteJob::for_path`]（格式拒絕 → `++enc`
    /// 適用拒絕 → 建 writer）→ 揭露。被拒的目標因此不會消耗任何揭露。CSV
    /// 無損時仍然記下內容世代（`claim` 在計算之前），與今天相同：內容一變
    /// 才重新計算。
    pub(crate) fn prepare(
        document: &mut Document,
        request: SaveRequest,
        content_revision: u64,
    ) -> Prepared {
        let Some(target) = request
            .target
            .or_else(|| document.save_target().map(Path::to_path_buf))
        else {
            return Prepared::Refused(SaveRefusal::NoTarget);
        };
        let job = match WriteJob::for_path(
            target,
            document.save_target().map(Path::to_path_buf),
            document.sheet(),
            document.write_convention(),
            request.encoding,
        ) {
            Ok(job) => job,
            Err(refusal) => return Prepared::Refused(refusal),
        };
        if job.writes_csv() {
            // 先認領世代再算損失：無損的存檔也記下這次的內容。
            if document.claim_content_disclosure(content_revision) {
                let loss = Loss::of(document.workbook(), document.sheet());
                if !loss.is_lossless() {
                    return Prepared::Disclosed(SaveDisclosure::Content(loss));
                }
            }
        } else if let Some(disclosure) = document.take_source_disclosure() {
            return Prepared::Disclosed(SaveDisclosure::Source(disclosure));
        }
        Prepared::Ready(Self {
            job,
            revision: content_revision,
        })
    }

    /// `:w` 的寫出、結算與清理（#192、#205、ADR-0042 §2）。
    ///
    /// 寫出與兩次清除都在 [`WriteJob`]，這裡只負責把結算夾進去：
    /// `record_write` 發生在 [`WriteJob::write`] 之後、[`WriteJob::finish`]
    /// 之前，所以檔案存了但基準沒動的狀態不可能被呼叫端造出來。主檔寫入失敗
    /// 回 [`Err`]：基準、存檔目標、慣例、揭露與新舊暫存檔都不動（安全網留給
    /// 下一次成功存檔）。
    pub(crate) fn execute(self, document: &mut Document) -> Result<Saved, IoError> {
        let SavePlan { job, revision } = self;
        let written = job.write(document.workbook())?;
        let kind = job.kind(revision);
        // `record_write` 仍夾在兩次清除之間（ADR-0042 §2）：寫出已發生、新
        // 目標的暫存檔已清，舊目標的清除只在結算之後。
        document.record_write(&written.target, written.convention, kind);
        Ok(job.finish(written))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commit;
    use crate::document::Install;
    use crate::encoding::{LineEnding, WriteConvention};
    use crate::model::{Cell, CellStyle, Formula, MergeRect, Value};
    use crate::test_support::TempDir;

    /// 有公式（2）＋合併（A1:C1）＋第二張表的活頁簿：CSV 的三類損失都有。
    fn workbook_with_losses() -> Workbook {
        let mut workbook = Workbook::new();
        workbook.sheets[0]
            .set(0, 0, Cell::from_input("title"))
            .expect("in-bounds cell");
        for (row, text) in [(1, "=1+1"), (2, "=A2*2")] {
            workbook.sheets[0]
                .set(
                    row,
                    0,
                    Cell {
                        formula: Some(Formula::new(text)),
                        value: Value::Number(2.0),
                        style: CellStyle {
                            fill: None,
                            font_colour: None,
                            alignment: None,
                        },
                    },
                )
                .expect("in-bounds formula cell");
        }
        workbook
            .merge_selection(0, MergeRect::new(0, 0, 0, 2))
            .expect("merge the title");
        workbook.add_sheet("second").expect("add a second sheet");
        workbook
    }

    fn request(target: Option<&Path>, encoding: Option<FileEncoding>) -> SaveRequest {
        SaveRequest {
            target: target.map(Path::to_path_buf),
            encoding,
        }
    }

    /// 開一份帶來源揭露的 xlsx 文件。
    fn xlsx_document(path: &Path, notice: Option<SourceDisclosure>) -> Document {
        Document::install(Install::opened(
            workbook_with_losses(),
            path.to_path_buf(),
            WriteConvention::default(),
            notice,
        ))
    }

    fn csv_document(path: &Path, convention: WriteConvention) -> Document {
        Document::install(Install::opened(
            workbook_with_losses(),
            path.to_path_buf(),
            convention,
            None,
        ))
    }

    fn autosave(path: &Path) -> PathBuf {
        io::autosave_path_for(path)
    }

    fn seed_autosave(path: &Path) {
        let auto = io::save_autosave(&Workbook::default(), path).expect("seed autosave");
        assert_eq!(auto, autosave(path));
        assert!(auto.exists());
    }

    /// 用非空目錄占住暫存檔路徑，讓 `clear_autosave` 必然失敗。
    fn block_autosave(path: &Path) {
        let auto = autosave(path);
        std::fs::create_dir_all(&auto).expect("occupy autosave path");
        std::fs::write(auto.join("blocker"), b"x").expect("seed blocker");
    }

    #[test]
    fn an_xlsx_refusal_does_not_consume_the_source_disclosure() {
        // #192 / ADR-0042 §4：格式拒絕在揭露之前；被打錯的檔名不能吃掉
        // 那一次重建警告。
        let dir = TempDir::new("save-refusal-xlsx");
        let book = dir.join("book.xlsx");
        let mut document = xlsx_document(&book, Some(SourceDisclosure::KeepMergesAndStyles));

        let refused = SavePlan::prepare(
            &mut document,
            request(Some(&dir.join("notes.txt")), None),
            0,
        );
        match refused {
            Prepared::Refused(SaveRefusal::NotSaveTarget(path)) => {
                assert_eq!(path, dir.join("notes.txt"));
            }
            other => panic!("expected a format refusal, got {other:?}"),
        }
        assert!(
            document.source_disclosure_pending(),
            "a refused target must not consume the rebuild warning"
        );

        // 第一次正確的 `:w` 仍然揭露，第二次才 Ready。
        match SavePlan::prepare(&mut document, request(None, None), 0) {
            Prepared::Disclosed(SaveDisclosure::Source(SourceDisclosure::KeepMergesAndStyles)) => {}
            other => panic!("expected the source disclosure, got {other:?}"),
        }
        assert!(matches!(
            SavePlan::prepare(&mut document, request(None, None), 0),
            Prepared::Ready(_)
        ));
    }

    #[test]
    fn a_csv_refusal_does_not_consume_the_content_disclosure() {
        // #192：同一個不變量套在 CSV 的內容揭露上。
        let dir = TempDir::new("save-refusal-csv");
        let out = dir.join("out.csv");
        let mut document = csv_document(&out, WriteConvention::default());

        let refused = SavePlan::prepare(
            &mut document,
            request(Some(&dir.join("notes.txt")), Some(FileEncoding::Big5)),
            3,
        );
        assert_eq!(
            refused,
            Prepared::Refused(SaveRefusal::NotSaveTarget(dir.join("notes.txt"))),
            "the file format is refused before the encoding applicability check"
        );

        let loss = match SavePlan::prepare(&mut document, request(None, None), 3) {
            Prepared::Disclosed(SaveDisclosure::Content(loss)) => loss,
            other => panic!("expected the content disclosure, got {other:?}"),
        };
        assert_eq!(
            loss,
            Loss {
                formulas: 2,
                other_sheets: 1,
                merged: true,
                fills: 0,
                font_colours: 0,
                alignments: 0,
            }
        );
        assert!(
            !document.source_disclosure_pending(),
            "a CSV target never holds a source disclosure"
        );
    }

    #[test]
    fn no_target_is_refused_before_any_disclosure() {
        // #192：`None` 目標 = 文件的存檔目標；兩者都沒有就是 NoTarget，
        // 而且 `++enc` 的適用性不再有機會跑。
        let mut document = Document::install(Install::blank(None));
        let refused = SavePlan::prepare(&mut document, request(None, Some(FileEncoding::Big5)), 0);
        assert_eq!(refused, Prepared::Refused(SaveRefusal::NoTarget));
    }

    #[test]
    fn the_format_refusal_precedes_the_encoding_refusal() {
        // #192 / ADR-0042 §4：沿用 `save_target_error` 的順序——先格式，
        // 再 `++enc` 適用性；兩者都不消耗來源揭露。
        let dir = TempDir::new("save-refusal-order");
        let book = dir.join("book.xlsx");
        let mut document = xlsx_document(&book, Some(SourceDisclosure::PartialSourceMerges));

        let refused = SavePlan::prepare(
            &mut document,
            request(Some(&dir.join("notes.txt")), Some(FileEncoding::Big5)),
            0,
        );
        assert_eq!(
            refused,
            Prepared::Refused(SaveRefusal::NotSaveTarget(dir.join("notes.txt")))
        );
        let refused = SavePlan::prepare(
            &mut document,
            request(Some(&dir.join("out.xlsx")), Some(FileEncoding::Big5)),
            0,
        );
        assert_eq!(
            refused,
            Prepared::Refused(SaveRefusal::EncodingNotApplicableCsv)
        );
        assert!(
            document.source_disclosure_pending(),
            "neither refusal may consume the source disclosure"
        );
    }

    #[test]
    fn for_path_refuses_the_format_before_the_encoding_applicability() {
        // #205／ADR-0042 §4 的第 2–3 步：建構規則先判格式、再判 `++enc` 的
        // 適用性，所以打錯副檔名又帶 `++enc` 時撞到的是格式那句。
        let dir = TempDir::new("write-job-refusal-order");
        let notes = dir.join("notes.txt");
        assert_eq!(
            WriteJob::for_path(
                notes.clone(),
                None,
                0,
                WriteConvention::default(),
                Some(FileEncoding::Big5),
            ),
            Err(SaveRefusal::NotSaveTarget(notes))
        );
        assert_eq!(
            WriteJob::for_path(
                dir.join("out.xlsx"),
                None,
                0,
                WriteConvention::default(),
                Some(FileEncoding::Big5),
            ),
            Err(SaveRefusal::EncodingNotApplicableCsv)
        );
    }

    #[test]
    fn encoding_override_folds_into_the_csv_writer() {
        // #192 / ADR-0042 §4：`++enc` 只換編碼，BOM 與換行不動；它折進
        // `Writer::Csv.convention`，不另外傳。
        let dir = TempDir::new("save-encoding-fold");
        let out = dir.join("out.csv");
        let convention = WriteConvention {
            encoding: FileEncoding::Big5,
            bom: true,
            eol: LineEnding::CrLf,
        };
        let mut document = Document::install(Install::opened(
            plain_workbook(),
            out.clone(),
            convention,
            None,
        ));

        let plan =
            match SavePlan::prepare(&mut document, request(None, Some(FileEncoding::Utf8)), 0) {
                Prepared::Ready(plan) => plan,
                other => panic!("a lossless CSV must be ready, got {other:?}"),
            };
        assert_eq!(plan.job.target, out);
        assert_eq!(
            plan.job.writer,
            Writer::Csv {
                sheet: 0,
                convention: WriteConvention {
                    encoding: FileEncoding::Utf8,
                    bom: true,
                    eol: LineEnding::CrLf,
                },
            }
        );
    }

    #[test]
    fn disclosed_carries_no_plan_and_the_next_prepare_is_ready() {
        // #192 / ADR-0042 §1：`Disclosed` 不帶可執行的計畫；同一代內容的第
        // 二次 `prepare` 才是 Ready，且保留目標、writer 與舊目標。
        let dir = TempDir::new("save-disclosed-then-ready");
        let csv = dir.join("out.csv");
        let mut document = csv_document(&csv, WriteConvention::default());

        assert!(matches!(
            SavePlan::prepare(&mut document, request(None, None), 7),
            Prepared::Disclosed(SaveDisclosure::Content(_))
        ));
        let plan = match SavePlan::prepare(&mut document, request(None, None), 7) {
            Prepared::Ready(plan) => plan,
            other => panic!("the second prepare must be ready, got {other:?}"),
        };
        assert_eq!(plan.job.target, csv);
        assert_eq!(plan.revision, 7);
        assert_eq!(plan.job.previous_target, Some(csv.clone()));
        assert!(matches!(plan.job.writer, Writer::Csv { sheet: 0, .. }));
    }

    #[test]
    fn the_two_disclosures_do_not_consume_each_other() {
        // #192：CSV 目標不消耗 xlsx 的來源揭露；來源揭露也不消耗 CSV 的
        // 內容確認。兩者各自以自己的事實為鍵。
        let dir = TempDir::new("save-disclosures-independent");
        let book = dir.join("book.xlsx");
        let mut document = xlsx_document(&book, Some(SourceDisclosure::KeepMergesAndStyles));
        let csv = dir.join("out.csv");

        assert!(matches!(
            SavePlan::prepare(&mut document, request(Some(&csv), None), 1),
            Prepared::Disclosed(SaveDisclosure::Content(_))
        ));
        assert!(
            document.source_disclosure_pending(),
            "the CSV disclosure must not consume the source disclosure"
        );
        assert!(matches!(
            SavePlan::prepare(&mut document, request(None, None), 1),
            Prepared::Disclosed(SaveDisclosure::Source(
                SourceDisclosure::KeepMergesAndStyles
            ))
        ));
        assert!(
            !document.source_disclosure_pending(),
            "showing the source disclosure consumes it"
        );
        assert!(
            matches!(
                SavePlan::prepare(&mut document, request(Some(&csv), None), 1),
                Prepared::Ready(_)
            ),
            "the content disclosure was already claimed for this revision"
        );
    }

    #[test]
    fn a_changed_revision_recomputes_the_content_disclosure() {
        // #192：claim 以內容世代為鍵；同一代只揭露一次，內容一變（新世代）
        // 就重新揭露。
        let dir = TempDir::new("save-content-revision");
        let mut document = csv_document(&dir.join("out.csv"), WriteConvention::default());
        assert!(matches!(
            SavePlan::prepare(&mut document, request(None, None), 1),
            Prepared::Disclosed(SaveDisclosure::Content(_))
        ));
        assert!(matches!(
            SavePlan::prepare(&mut document, request(None, None), 2),
            Prepared::Disclosed(SaveDisclosure::Content(_))
        ));
        assert!(matches!(
            SavePlan::prepare(&mut document, request(None, None), 2),
            Prepared::Ready(_)
        ));
    }

    #[test]
    fn loss_counts_only_the_active_sheet() {
        // #192 / ADR-0038：CSV 只看作用中工作表；多表本身也是損失，但不
        // 累加其他表的公式或合併。
        let mut workbook = workbook_with_losses();
        workbook.sheets[1]
            .set(
                0,
                0,
                Cell {
                    formula: Some(Formula::new("=9+9")),
                    value: Value::Number(18.0),
                    style: CellStyle {
                        fill: None,
                        font_colour: None,
                        alignment: None,
                    },
                },
            )
            .expect("in-bounds cell on the second sheet");
        let document = Document::install(Install::opened(
            workbook,
            PathBuf::from("book.csv"),
            WriteConvention::default(),
            None,
        ));
        let loss = Loss::of(document.workbook(), 0);
        assert_eq!(
            loss,
            Loss {
                formulas: 2,
                other_sheets: 1,
                merged: true,
                fills: 0,
                font_colours: 0,
                alignments: 0,
            }
        );

        let mut document = document;
        document.select_sheet(1);
        let loss = Loss::of(document.workbook(), document.sheet());
        assert_eq!(
            loss,
            Loss {
                formulas: 1,
                other_sheets: 1,
                merged: false,
                fills: 0,
                font_colours: 0,
                alignments: 0,
            },
            "the second sheet's own facts are counted, the first sheet's are not"
        );

        let mut plain = Workbook::new();
        plain.sheets[0]
            .set(0, 0, Cell::from_input("plain"))
            .expect("in-bounds cell");
        assert!(Loss::of(&plain, 0).is_lossless());

        // 只有填色也是損失（#200）。
        let tinted = Cell {
            style: CellStyle {
                font_colour: None,
                fill: Some(crate::model::Fill::from_rgb(0xFFEB9C)),
                alignment: None,
            },
            ..Cell::default()
        };
        plain.sheets[0].set(5, 5, tinted).expect("in-bounds");
        assert!(!Loss::of(&plain, 0).is_lossless());
    }

    #[test]
    fn loss_counts_fills_on_the_active_sheet_including_blank_cells() {
        // #200：填色是 CSV 會丟的內容；空白有填色的格也算，別的工作表不算。
        let mut workbook = Workbook::new();
        workbook.sheets[0]
            .set(0, 0, Cell::from_input("plain"))
            .expect("in-bounds cell");
        let tinted = Cell {
            style: CellStyle {
                font_colour: None,
                fill: Some(crate::model::Fill::from_rgb(0xC6EFCE)),
                alignment: None,
            },
            ..Cell::default()
        };
        workbook.sheets[0]
            .set(1, 1, tinted.clone())
            .expect("in-bounds blank filled cell");
        assert!(!Loss::of(&workbook, 0).is_lossless());
        assert_eq!(Loss::of(&workbook, 0).fills, 1);

        workbook.add_sheet("Other").expect("add");
        workbook.sheets[1].set(0, 0, tinted).expect("in-bounds");
        assert_eq!(Loss::of(&workbook, 0).fills, 1, "active sheet only");
        assert_eq!(
            Loss::of(&workbook, 1).fills,
            1,
            "the count follows the sheet"
        );
    }

    #[test]
    fn loss_counts_font_colours_separately_on_the_active_sheet() {
        // #201：字色是 CSV 會丟的內容；空白有字色的格也算，與填色分開計數。
        let mut workbook = Workbook::new();
        workbook.sheets[0]
            .set(0, 0, Cell::from_input("plain"))
            .expect("in-bounds cell");
        let coloured = Cell {
            style: CellStyle {
                fill: None,
                font_colour: Some(crate::model::FontColour::from_rgb(0xC00000)),
                alignment: None,
            },
            ..Cell::default()
        };
        workbook.sheets[0]
            .set(1, 1, coloured.clone())
            .expect("in-bounds blank coloured cell");
        assert!(!Loss::of(&workbook, 0).is_lossless());
        assert_eq!(Loss::of(&workbook, 0).fills, 0);
        assert_eq!(Loss::of(&workbook, 0).font_colours, 1);

        workbook.add_sheet("Other").expect("add");
        workbook.sheets[1].set(0, 0, coloured).expect("in-bounds");
        assert_eq!(Loss::of(&workbook, 0).font_colours, 1, "active sheet only");
        assert_eq!(Loss::of(&workbook, 1).font_colours, 1);
    }

    #[test]
    fn write_clears_the_target_before_finish_and_the_old_target_after() {
        // #205／ADR-0053 §1：`write` 清新目標的暫存檔，舊目標是 `finish` 的
        // 事——順序因此在介面上看得見：`write` 之後舊目標的暫存檔還在。
        let dir = TempDir::new("write-job-sequence");
        let old = dir.join("old.xlsx");
        let new = dir.join("new.xlsx");
        seed_autosave(&old);
        seed_autosave(&new);
        let job = WriteJob::for_path(
            new.clone(),
            Some(old.clone()),
            0,
            WriteConvention::default(),
            None,
        )
        .expect("an xlsx target is a save target");

        let written = job
            .write(&plain_workbook())
            .expect("the write must succeed");

        assert!(new.exists(), "the main file must be written");
        assert_eq!(written.target, new);
        assert_eq!(written.convention, WriteConvention::default());
        assert_eq!(written.autosave_clear_failed, None);
        assert!(
            !autosave(&new).exists(),
            "write clears the new target's autosave"
        );
        assert!(
            autosave(&old).exists(),
            "the old target's autosave is finish's job, not write's"
        );

        let saved = job.finish(written);

        assert_eq!(saved.target, new);
        assert_eq!(saved.autosave_clear_failed, None);
        assert_eq!(saved.previous_cleanup_failed, None);
        assert!(
            !autosave(&old).exists(),
            "finish clears the old target's autosave"
        );
    }

    #[test]
    fn write_reports_a_target_clear_failure_as_a_fact_not_an_error() {
        // #205／ADR-0053 §2：主檔寫成、暫存檔清不掉 → `Ok` 加一個事實
        // （暫存檔路徑＋原因）；這是另存「成功＋加註」與 `:w`「加註」的依據。
        let dir = TempDir::new("write-job-clear-failure");
        let target = dir.join("book.xlsx");
        block_autosave(&target);
        let job = WriteJob::for_path(target.clone(), None, 0, WriteConvention::default(), None)
            .expect("an xlsx target is a save target");

        let written = job
            .write(&plain_workbook())
            .expect("the main write succeeds");

        assert!(target.exists(), "the clear failure must not undo the write");
        let (path, reason) = written
            .autosave_clear_failed
            .expect("the clear failure must be reported");
        assert_eq!(path, autosave(&target));
        assert!(reason.contains("寫入失敗"), "unexpected reason: {reason}");
    }

    #[test]
    fn save_clears_autosave_after_a_successful_write() {
        // #192 / ADR-0042 §2：寫檔 → 清新目標暫存檔 → record_write →
        // 清舊目標暫存檔。目標換過去、基準更新、兩個暫存檔都消失。
        let dir = TempDir::new("save-execute-sequence");
        let old = dir.join("old.xlsx");
        let new = dir.join("new.xlsx");
        seed_autosave(&old);
        seed_autosave(&new);
        let mut document = Document::install(Install::opened(
            plain_workbook(),
            old.clone(),
            WriteConvention::default(),
            None,
        ));

        let plan = match SavePlan::prepare(&mut document, request(Some(&new), None), 0) {
            Prepared::Ready(plan) => plan,
            other => panic!("expected a ready plan, got {other:?}"),
        };
        let saved = plan.execute(&mut document).expect("the write must succeed");

        assert_eq!(saved.target, new);
        assert_eq!(saved.autosave_clear_failed, None);
        assert_eq!(saved.previous_cleanup_failed, None);
        assert!(new.exists(), "the main file must be written");
        assert!(
            !autosave(&new).exists(),
            "the new target's autosave must be cleared"
        );
        assert!(
            !autosave(&old).exists(),
            "the old target's autosave must be cleared after the target moved"
        );
        assert_eq!(document.save_target(), Some(new.as_path()));
        assert!(!document.is_dirty(), "record_write must move the baseline");
        assert_eq!(document.sheet(), 0);
    }

    #[test]
    fn failed_main_write_keeps_the_autosave() {
        // #192 / ADR-0042 §2：主檔失敗即 Err；基準、存檔目標、慣例、揭露與
        // 新舊暫存檔都不動。
        let dir = TempDir::new("save-execute-main-failure");
        let old = dir.join("old.xlsx");
        let blocked = dir.join("blocked.xlsx");
        std::fs::create_dir_all(&blocked).expect("occupy the main path");
        seed_autosave(&old);
        seed_autosave(&blocked);
        let convention = WriteConvention {
            encoding: FileEncoding::Big5,
            bom: true,
            eol: LineEnding::CrLf,
        };
        // 復原文件的基準可以不同：先讓它維持未存檔狀態。
        let mut document = Document::install(Install::recovered(
            workbook_with_losses(),
            commit::file_content(&plain_workbook()),
            convention,
            old.clone(),
            None,
        ));
        assert!(document.is_dirty(), "the fixture must start dirty");

        let plan = match SavePlan::prepare(&mut document, request(Some(&blocked), None), 4) {
            Prepared::Ready(plan) => plan,
            other => panic!("expected a ready plan, got {other:?}"),
        };
        let err = plan
            .execute(&mut document)
            .expect_err("the write must fail");
        assert!(
            matches!(err, IoError::Write(_)),
            "unexpected error: {err:?}"
        );

        assert_eq!(document.save_target(), Some(old.as_path()));
        assert!(document.is_dirty(), "a failed write must keep the baseline");
        assert_eq!(document.write_convention(), convention);
        assert!(
            autosave(&old).exists(),
            "the old target's autosave must stay"
        );
        assert!(
            autosave(&blocked).exists(),
            "a failed main write must not clear its own autosave"
        );
    }

    #[test]
    fn save_reports_autosave_clear_failure_as_partial_success() {
        // #192 / #153：主檔寫成但暫存檔清不掉：仍算成功（目標與基準都
        // 動），只回報原因讓 app 加註。
        let dir = TempDir::new("save-execute-clear-failure");
        let old = dir.join("old.xlsx");
        let new = dir.join("new.xlsx");
        block_autosave(&new);
        seed_autosave(&old);
        let mut document = Document::install(Install::opened(
            plain_workbook(),
            old.clone(),
            WriteConvention::default(),
            None,
        ));

        let plan = match SavePlan::prepare(&mut document, request(Some(&new), None), 0) {
            Prepared::Ready(plan) => plan,
            other => panic!("expected a ready plan, got {other:?}"),
        };
        let saved = plan
            .execute(&mut document)
            .expect("the main write succeeds");

        let (autosave_path, reason) = saved
            .autosave_clear_failed
            .expect("the clear failure must be reported");
        assert_eq!(
            autosave_path,
            autosave(&new),
            "the fact carries the autosave path, not the original"
        );
        assert!(reason.contains("寫入失敗"), "unexpected reason: {reason}");
        assert_eq!(saved.previous_cleanup_failed, None);
        assert!(new.exists(), "the main file must still be written");
        assert_eq!(
            document.save_target(),
            Some(new.as_path()),
            "a clear failure must not undo record_write"
        );
        assert!(!document.is_dirty(), "the write still updates the baseline");
        assert!(
            !autosave(&old).exists(),
            "the old target's autosave is still cleared"
        );
    }

    #[test]
    fn writing_to_the_same_target_does_not_clear_it_a_second_time() {
        // #192：舊目標與新目標相同就不清「舊」；同一個暫存檔只嘗試一次，
        // 失敗也只算新目標的清除失敗。
        let dir = TempDir::new("save-execute-same-target");
        let path = dir.join("book.xlsx");
        block_autosave(&path);
        let mut document = Document::install(Install::opened(
            plain_workbook(),
            path.clone(),
            WriteConvention::default(),
            None,
        ));

        let plan = match SavePlan::prepare(&mut document, request(None, None), 0) {
            Prepared::Ready(plan) => plan,
            other => panic!("expected a ready plan, got {other:?}"),
        };
        let saved = plan
            .execute(&mut document)
            .expect("the main write succeeds");

        assert!(saved.autosave_clear_failed.is_some());
        assert_eq!(
            saved.previous_cleanup_failed, None,
            "the target did not change, so there is no old target to clear"
        );
        assert!(path.exists());
    }

    #[test]
    fn a_stuck_old_target_autosave_only_reports_the_path_and_reason() {
        // #192 / #153：舊目標的暫存檔清不掉只寫 log；存檔結果與狀態列不受
        // 影響（`Saved` 只回報路徑與原因）。
        let dir = TempDir::new("save-execute-old-clear-failure");
        let old = dir.join("old.xlsx");
        let new = dir.join("new.xlsx");
        block_autosave(&old);
        let mut document = Document::install(Install::opened(
            plain_workbook(),
            old.clone(),
            WriteConvention::default(),
            None,
        ));

        let plan = match SavePlan::prepare(&mut document, request(Some(&new), None), 0) {
            Prepared::Ready(plan) => plan,
            other => panic!("expected a ready plan, got {other:?}"),
        };
        let saved = plan
            .execute(&mut document)
            .expect("the main write succeeds");

        assert_eq!(saved.autosave_clear_failed, None);
        let (path, reason) = saved
            .previous_cleanup_failed
            .expect("the old cleanup failure must be reported");
        assert_eq!(
            path,
            autosave(&old),
            "the fact carries the autosave path, not the original"
        );
        assert!(reason.contains("寫入失敗"), "unexpected reason: {reason}");
        assert!(!document.is_dirty());
        assert_eq!(document.save_target(), Some(new.as_path()));
    }

    #[test]
    fn a_successful_csv_write_settles_the_claimed_revision() {
        // #192：先揭露、第二次 Ready 寫出；`record_write` 把已揭露的世代
        // 結算到剛寫出的內容，同一代再 `:w` 不再揭露，新世代才重算。
        let dir = TempDir::new("save-execute-csv");
        let csv = dir.join("out.csv");
        let mut document = csv_document(&csv, WriteConvention::default());
        assert!(matches!(
            SavePlan::prepare(&mut document, request(None, None), 11),
            Prepared::Disclosed(SaveDisclosure::Content(_))
        ));
        let plan = match SavePlan::prepare(&mut document, request(None, None), 11) {
            Prepared::Ready(plan) => plan,
            other => panic!("expected a ready plan, got {other:?}"),
        };
        plan.execute(&mut document)
            .expect("the CSV write must succeed");
        assert!(csv.exists());
        assert!(!document.is_dirty());

        assert!(
            matches!(
                SavePlan::prepare(&mut document, request(None, None), 11),
                Prepared::Ready(_)
            ),
            "a settled revision must stay quiet"
        );
        assert!(matches!(
            SavePlan::prepare(&mut document, request(None, None), 12),
            Prepared::Disclosed(SaveDisclosure::Content(_))
        ));
    }

    /// 沒有公式、沒有多表、沒有合併的活頁簿（CSV 無損）。
    fn plain_workbook() -> Workbook {
        let mut workbook = Workbook::new();
        workbook.sheets[0]
            .set(0, 0, Cell::from_input("plain"))
            .expect("in-bounds cell");
        workbook
    }
}
