# 測試面即呼叫面：私有欄位、具名查詢與共用畫幀

Status: accepted（#203：說明覆蓋的 `help_visible()`／`help_scroll()`／
`help_scroll_limit()` 三個觀察查詢由 ADR-0051 §4 的單一 `overlay()` 存取器
取代；其餘查詢清單不變。ADR-0064（2026-12-04）只重開輸入狀態那一半的
`Session` 延後；`Document` 的拒絕不變。）

`AppState` 現在有 31 個欄位，其中 29 個是 `pub`。真正在讀這些欄位的不是產品程式：`ui` 只讀 `RenderState`，`main` 只碰三個方法與一個旗標；212 個 app 測試卻直接穿過欄位斷言（1,700+ 處），其中 216 處以賦值鋪排狀態（188 處是游標列／欄）。表示因此被測試釘死：只要改動游標、歷史、視窗、編輯器或命令列的內部形狀，就要跟著改上千處斷言；改不完的地方就留下兩套做法。

更嚴重的是，測試鋪出使用者到不了的狀態，真正的迴圈反而沒被釘住。測試可以直接寫 `viewport.left`、`file_path`、`workbook` 的格；`Harness::render` 與 `run_loop` 的畫幀策略也已經漂移：主迴圈在 `help_visible || was_help` 時清除畫面，harness 只在 `help_visible` 時清除，兩邊註解都宣稱同一個策略。關閉說明覆蓋後的第一幀在測試裡永遠不會被清除，正式路徑會。死碼也靠測試維持：四個未接線的工作表命令（新增、改名、刪除、移動）沒有產品入口，卻有 42 次測試呼叫，靠 `#[allow(dead_code)]` 沉默地留著。

還有一個語言層面的事實：Rust 的隱私只在模組子樹內讓步。行為測試放在 `app` 同檔的 `#[cfg(test)]` 子模組，就永遠讀得到私有欄位；所以「把欄位改成私有」本身不會改變測試面，只會讓 `ui`／`main` 更乾淨。本 ADR 因此同時處理位置與可見性：`Harness` 與行為測試搬出 `app`，`AppState` 的欄位全部私有，對外只留命令、畫面與一組具名觀察查詢。編譯器成為接縫的守門人，而不是註解。

這個決策沒有行為變更：按鍵、畫面、狀態列格式與 xlsx 形狀都不動。它是維護者的重構，讓 #50–#71 建立的四個接縫（視窗、結構、提交、編輯器）在下次改動時不會又從測試面長回去。

## Decisions

- **語彙**：測試面（test surface）＝測試使用的介面：送進按鍵／貼上，讀出畫面、狀態列、`Commit` 與具名查詢。呼叫面（caller surface）＝產品呼叫端使用的介面：`main` 只用 `AppState::new`、`handle_key`、`handle_paste`、`render_frame` 與公開查詢。觀察查詢（observation query）＝以事實命名的唯讀查詢，只回傳值或唯讀參照。情境 hook（scenario hook）＝`AppState` 上 `#[cfg(test)]` 的測試專用方法，以情境命名、集中一處，經 `Harness` 的一行委派露出；`Harness` 是 `app` 的兄弟模組，讀不到私有欄位，所以 hook 本體只能住在 `AppState`，不能只寫在 `Harness`。鋪排（staging）＝在送按鍵前把狀態帶到測試起點。本 ADR 的目標是讓測試面收斂到呼叫面：測試不再有穿過欄位的特權。這些是架構語彙，不進 `GLOSSARY.md`；後者收的是領域語彙。
- **位置與可見性**：`AppState` 的欄位全部私有；型別本身維持 crate 可見。命令維持 crate 可見；觀察查詢通常是測試專用的 crate 可見方法，`is_dirty()` 是既有的 production 查詢。`Harness` 與行為測試住在 `app` 之外的 crate 根 `#[cfg(test)]` 模組（`main` 是 crate 根，模組由 `main.rs` 宣告）；`app` 只保留一個最小的內部 `#[cfg(test)]` seam 模組。`main` 只透過 `AppState::new`、`handle_key`、`handle_paste`、`render_frame` 與公開查詢互動。
- **為何是搬位置**：Rust 的隱私以模組子樹為界；`app::tests` 是 `app` 的子孫，永遠讀得到私有欄位。把行為測試放到 `app` 的兄弟模組，欄位私有才是編譯期規則，而不是註解。`Harness` 的 API（`press`、`paste`、`render`、`resize`、`buffer_text`、`pipe_columns`）不變。
- **觀察查詢**：以事實命名，回傳唯讀值或唯讀參照；不得回傳可變參照，也不得提供一個鏡像 31 個欄位的 `observe()` struct——那是換名字，不是接縫。畫面看不到的事實與畫幀前的斷言用查詢；已經在斷言畫面的測試則優先讀狀態列／grid（見「畫面優先」）。必要集合：
  - 游標與選取：`cursor()`、`cursor_a1()`、`selection()`、`selected_bounds()`。
  - 模式與輸入：`mode()`、`vim_enabled()`、`wrap_enabled()`、`pending_count()`、`pending_key()`。
  - 活頁簿：`cell()`（作用中工作表）、`cell_text()`、`formula_text()`、`value()`、`col_width()`、`row_height()`、`sheet_count()`、`sheet_name()`、`active_sheet()`；`_in` 變體（`cell_in()`、`value_in()`、`col_width_in()`）供非作用中工作表的事實（多表 fixture 與跨表斷言）。
  - 歷史與檔案：`is_dirty()`（既有 production 查詢）、`undo_depth()`、`redo_depth()`、`last_undo_label()`、`file_path()`。
  - 畫面相關：`status()`、`viewport()`、`display_height()`、`help_visible()`、`help_scroll()`、`help_scroll_limit()`、`editor()`、`cmdline_text()`、`cmdline_cursor()`、`clipboard()`、`search_query()`。
  - 整體不變式：`workbook_snapshot()`（回傳活頁簿複本供前後比較）。
- **畫面優先**：當測試已經在斷言繪製後的畫面，優先以狀態列／grid 的 `buffer_text()` 斷言畫面已呈現的事實：位址、模式、選取範圍、`[+]`、待定數字、狀態訊息、可見格、說明覆蓋。畫幀前的鋪排／前後比較，以及畫面看不到的內部事實，改用具名查詢。查詢清單刻意保留位址、模式、選取、狀態等畫面事實，因為許多測試在畫幀前後斷言同一個事實，重點不在渲染；這不是「所有測試都只讀畫面」的規則。理由：狀態列是使用者真正讀的介面，測試若本來就在斷言畫面，順便釘住渲染比讀欄位更接近使用者契約。
- **鋪排**：先用按鍵與既有命令（`h.press`／`h.paste`、`set_vim`、`toggle_wrap`）；到不了的狀態才用 harness 露出的具名情境 hook：`place_cursor`、`stage_cell`、`stage_col_width`、`stage_viewport_anchor`、`stage_file_path`、`recalc_for_test`。hook 是測試專用、以情境命名、集中在一處；不得新增公開欄位，也不得為了測試把私有 helper 升成公開 API。
- **畫幀接縫**：`AppState::render_frame` 收 `&mut Terminal<B>`（generic over backend）與 `&mut was_help`，負責「`was_help || help_visible` → clear → 更新 `was_help` → draw」。`run_loop` 與 `Harness::render` 都呼叫它，`main` 不再直接讀 `help_visible`。清除策略若抽成純函式，另以單元測試釘住；至少有一個 harness 測試釘住「關閉說明覆蓋後的第一幀不含說明文字」。
- **唯一內部 seam**：只有一個測試（整快照 no-op 比較 `snapshot`／`push_history`，加上無法由公開命令表達的失敗命令回滾 `commit`）留在 `app` 的最小內部 `#[cfg(test)]` seam 模組；其餘 8 處私有 helper 呼叫（`report_error`、`display_height_for_row`、`row_height_status`、`autofit_cols`）改寫成公開命令、狀態列或查詢。內部 seam 模組不得再新增其他測試。
- **工作表命令**：`add_sheet`、`rename_sheet`、`delete_sheet`、`move_sheet` 保留 `#[allow(dead_code)]` 與既有測試；接線另開產品票（#80），這次不刪、不改行為。它們是已測試的提交／結構行為，等產品入口出現再收掉 `allow`。
- **遷移**：採 expand–contract：先把 harness 與行為測試搬出去，欄位暫為 crate 可見；再依事實叢集加查詢、遷移斷言、逐叢集私有化欄位：游標／模式／選取／工作表／待定；活頁簿／格／尺寸；歷史／狀態／說明／視窗／編輯器／命令列／剪貼簿／檔案路徑。最後一張票把剩餘欄位私有化、刪掉被查詢取代的測試存取器、做全庫審計。每個 ticket 各自綠燈。
- **接縫與不變**：不新增 production 接縫；測試只有三個接縫——`Harness`（按鍵 → 畫面／查詢）、既有 `ui`／viewport／editor／model 單元測試（推導與渲染）、`render_frame` 的清除時機測試。沒有行為變更、沒有新依賴；不變更渲染、按鍵、狀態列格式、xlsx 形狀；`run_loop` 的事件讀取不變，只共用畫幀步驟。

## 行為變更

空清單。這是重構，不是改版：按鍵、畫面、狀態列格式與 xlsx 形狀都與今日完全相同。`main` 不再直接讀 `help_visible`、測試 harness 改與正式路徑共用清除策略，都是內部接縫的收斂，不是使用者可見行為。任何可見差異都是 bug，不是順手改進。

## Considered Options

- **測試留在 `app`，只把欄位私有**：拒絕。Rust 的隱私以模組子樹為界；`app::tests` 是 `app` 的子孫，永遠讀得到私有欄位。欄位私有只會讓 `ui`／`main` 更乾淨，測試面不變，1,700+ 處欄位斷言與 216 處賦值鋪排全部留著。
- **純畫面（frame-only）測試**：拒絕。有些事實不在畫面上：undo／redo 深度、最後復原標籤、公式原文、視窗錨點、檔案路徑、編輯器緩衝、命令列緩衝、內部剪貼簿、`g`／`r`／`c` 待定旗標。純畫面測試會失去這些覆蓋，或為了可測而把內部細節畫上螢幕；兩者都把測試需求反向塞進產品。本 ADR 保留具名查詢，只在測試已經在斷言畫面時優先走畫面。
- **鏡像全部欄位的 snapshot struct**：拒絕。一個鏡像 31 個欄位的 `observe()`／snapshot struct 只是把欄位換名字：欄位一改，struct 與所有斷言仍要改，測試面沒有縮小。`workbook_snapshot()` 是例外而非範本：它回傳活頁簿複本，只用於整體不變式的前後比較，不鏡像 `AppState`。
- **抽出 `Document` 或 `Session` 型別**：拒絕（延後）。它會把活頁簿、工作表生命週期與檔案基準一起搬離 `AppState`，牽動 #57 剛釘住的結構語意與整批 app harness；ADR-0013 已明確延後。本次只需把測試面收進命令與查詢，不需要換擁有者；等未接線的工作表命令或 autosave 真的需要獨立擁有者時再抽。

## Consequences

- `AppState` 的 31 個欄位全部私有；行為測試與 `Harness` 搬到 crate 根 `#[cfg(test)]` 模組；`app` 只剩一個內部 seam 測試。編譯器會阻止測試再讀欄位，`pub` 欄位與測試專用存取器不得回流。
- 基線 212 個 app 測試＝211 個行為測試＋1 個 seam 測試；#74 新增 `help_overlay_close_clears_first_frame_without_remnants`，成為 212 個行為＋1 個 seam（213）；#75 把 210 個原行為測試加上 #74 那個（共 211）搬到 `src/tests.rs`，並把 `failed_closure_restores_workbook_after_mutation` 併進單一 app seam 測試 `whole_snapshot_history_and_failed_mutation_rollback`（連同 `push_history_compares_the_whole_snapshot`），`app` 只剩 1 個 seam 測試；最終 212 個 app 層測試（211 個在 `src/tests.rs`＋1 個 seam）、全套 368 個測試。`Harness` API 不變，`put_text`／`put_cell`／`editing`／`engine_recalc` 改成情境 hook 或查詢。
- 行為斷言不是逐字全留：錨點在 Normal 的結構映射斷言（結構命令一律退出 Visual 並清錨點，映射後的錨點不可觀察）與 vim-off＋Visual 的說明分支（`set_vim(false)` 會退出 Visual，Vim 關閉後 `v` 也不再進 Visual）在使用者按鍵下到不了，因此改成可達的等價斷言：游標映射＋退出 Visual／清錨點，以及 vim-off Normal 的標註；其餘行為斷言保留。
- 新增事實的順序固定：先加具名查詢（或確認畫面已能觀察），再加測試；查詢不得回傳可變參照，不得鏡像欄位。測試若本來就在斷言畫面，畫面已呈現的事實走 `buffer_text()`；畫幀前的斷言與畫面看不到的事實用查詢。
- 鋪排只能走按鍵或 harness 露出的情境 hook；hook 本體是 `AppState` 的 `#[cfg(test)]` 方法（`Harness` 讀不到私有欄位），只經 `Harness` 的一行委派使用。測試不能再造出使用者到不了的任意狀態。若真的需要新狀態，必須新增具名 hook，並在 review 中說明為什麼按鍵到不了。
- `render_frame` 成為唯一畫幀步驟：`run_loop` 與 `Harness::render` 共用清除策略，`main` 不再讀 `help_visible`；關閉說明覆蓋後的第一幀由 harness 測試釘住，測試與正式路徑不再漂移。
- 四個工作表命令保留 `#[allow(dead_code)]` 與既有測試，不刪、不改行為、不接線；產品入口另開票（#80）。`allow(dead_code)` 只保留真正規劃中的入口；四個工作表命令仍由既有測試覆蓋，等產品票接線。
- 代價：畫面斷言比欄位斷言更容易因狀態列格式或渲染改動而失敗；這是刻意的，因為那些是使用者可見契約，改了本來就該改測試。相對地，內部表示（棧、視窗、編輯器緩衝）改動不再牽動上千處斷言。
- ADR-0011 的「私有化與測試表面改造留待後續」由本 ADR 完成並改寫為指向 ADR-0015；ADR-0013 的 `Document` 延後仍然有效；ADR-0014 的編輯器欄位一併納入。`GLOSSARY.md` 不新增條目：測試面、呼叫面、觀察查詢與情境 hook 是架構語彙，不是領域語彙。
- `src/tests.rs` 目前是約 7,200 行、211 個測試的單一檔案；依區域拆檔是 spec #72 明列的 out of scope，可在介面不變下另開工作。
- 每個 ticket 各自綠燈；最終反向檢查是 `AppState` 沒有 `pub` 欄位、行為測試沒有欄位存取，唯一例外是 `app` 的內部 seam 模組。

## 後續（#80）

2026-10-30：工作表生命週期命令已接上命令列（`:sheetnew`、`:sheetrename`、`:sheetdelete`、`:sheetmove`，1 基索引、名稱取行尾、無確認提示）。四個 `AppState` 命令、`Workbook::remove_sheet`／`move_sheet`，以及接線路徑上的 `Workbook::sheet_index`／`add_sheet`、`validate_sheet_name` 與 `ModelError` 三個變體，其 `#[allow(dead_code)]` 已一併移除。上方原決策保留為歷史記錄。

## 後續（#90）

2026-11-03：#90 加入 `excel-rs [檔案]`、`:e`／`:new` 後，呼叫面與測試面各擴充一處；上方原決策保留為歷史記錄。

- **呼叫面擴充**：`main` 在 `TerminalModes::enter` 前呼叫 `AppState::new_document`／`open_path` 套用命令列初始文件，仍只透過 `AppState` 的公開方法與公開查詢互動，不碰欄位。這兩個方法是 #90 的產品入口，不是為了測試升成公開 API。
- **測試面新增第四個接縫**：`tests/cli.rs` 的程序邊界，以 `CARGO_BIN_EXE_excel-rs` 只覆蓋不進 TUI 的 CLI 路徑（結束碼與 stderr／stdout）；`src/cli.rs` 的純解析與啟動解析維持單元測試。成功啟動後的文件狀態、標題列與換文件行為仍由 `Harness` 與 app 查詢覆蓋，程序邊界不重複。
- 原文「測試只有三個接縫」（`Harness`、既有 `ui`／viewport／editor／model 單元測試、`render_frame` 清除時機）由本段更新為四個：新增的是 CLI 程序邊界，其餘三個不變。

## 後續（#131）

2026-11-09：`src/tests.rs` 依區域拆成 16 個 `src/tests/<area>.rs`；`Harness`、共用 helper 與 fixture 移到 crate 根 `src/test_support.rs`（`#[cfg(test)]`）。這是 spec #72 明列的 out of scope，依本 ADR「介面不變」的條件另開；測試本體沒有改寫。

- **佈局**：`src/tests.rs` 只留 `//!` 地圖與 `mod <area>;`。16 個區域：`navigation`、`mouse`、`layout`、`input`、`open`、`cmdline`、`modes`、`structure`、`search`、`history`、`overlays`、`spill`、`formula_rows`、`prefix`、`paste`、`range_edit`。`// ---- <名稱> ----` 區塊標記保留，且不跨檔。
- **test_support 契約**：`Harness`、螢幕／輸入／滑鼠 helper、fixture／temp／xlsx 內省（`committed_fixture`、`tmp_path`、`save_baseline`、`write_csv_fixture`／`cleanup_csv_fixture`、`xlsx_part`／`sheet_xml`／`cell_xml`、`corrupt_xls_formula_fixture`）。區塊專屬 helper 留在區塊：`write_open_fixture`（`open` 與 `search` 共用，`pub(super)`）、`cell_bg`→`mouse`、`cell_style`→`range_edit`。`test_support` 不得 import `io`、`format`、`load` 或任何格式模組，由 `test_support_has_no_format_dependency` 釘住；守門同時檢查 grouped（`use crate::{…}`）與 `super`／`self` 路徑。
- **例外關閉**：格式模組的 `#[cfg(test)]` 不再 import `io` 的 fixture helper；`committed_fixture`、`tmp_path`、`xlsx_part`／`sheet_xml`／`cell_xml`、`write_csv_fixture`／`cleanup_csv_fixture` 與 xls corrupt byte-patch 各只有一份。ADR-0029 的「直到 card 02 的 test-support 整併」例外到此結束。
- **不變**：沒有 production 程式碼、行為、按鍵、畫面、狀態列格式或 xlsx 形狀的變更；447 個行為測試的 leaf name 前後 diff 為空（full path 多一層 module 是可接受的），全套 801 個測試（790 bin 含 3 ignored＋11 CLI）。檔內 helper 重複只收斂了字元迴圈（`type_str` 為底，review 後補做）；ad-hoc temp 路徑、`put_text`／`put_cell` 等語意整併仍留待後續。
- **驗證**：每個 commit `./scripts/check.sh` 綠；以 `#[test]` 後的 `fn` 名建 sorted leaf-name 清單逐區比對；最終 `cargo test -- --list` 交叉驗證。

## 後續（#186）

2026-11-16：文件所有者的收尾票把測試面的兩個名稱對齊 glossary——唯讀查詢 `file_path()` 改為 `save_target()`，情境 hook `stage_file_path` 改為 `stage_save_target`；語意（存檔目標的唯讀查詢與不落盤鋪排）不變。上方原決策保留為歷史記錄。

## 後續（#187）

2026-11-17：選取的觀察查詢 `selected_bounds()` 更名為 `selection_footprint()`，回傳
`SelectionFootprint`（`MergeRect` 的 newtype）而不是 `(top, left, bottom, right)`
tuple；`cursor()`／`cursor_a1()`／`selection()` 與其餘觀察查詢不變。改名是為了讓
`GLOSSARY.md` 的 **選取足跡** 有對應的程式名字，語意（原始選取經合併擴張到固定點）
不變。上方原決策保留為歷史記錄。

## 後續（#204）

2026-11-24：`app` 的 `#[cfg(test)] mod messages`（7 個測試，釘住狀態列句子）自
893fab5 起是第二個內部測試模組，違反上方「只保留一個最小內部 seam、不得再新增
測試」的決策，且沒有 ADR 修訂記錄。#204／ADR-0052 把句子搬進 `src/status.rs` 之
後，那 6 個句子測試與新增的寬度表、三條守門測試都住在 `status.rs::tests`；第 7 個
測私有 `AppState::parse_colour_spec` 的色名測試刪除，改寫成 `:fg`／`:bg` 的命令層
表驅動測試。`app` 回到只剩 `mod seam` 的狀態。上方原決策保留為歷史記錄。

## 後續（ADR-0064）

2026-12-04：本文拒絕的「抽出 `Document` 或 `Session` 型別」只被重開一半——輸入
狀態（模式、編輯器、範圍編輯、錨點、貼上旗標、命令列緩衝）改由 `input::Input`
擁有（ADR-0064）。擁有活頁簿、作用中工作表、存檔目標與檔案生命週期的
`Document`／`Session` 仍維持本文的拒絕；`AppState` 的欄位更少，觀察查詢的
名稱與簽名全部不變，測試面契約不變。上方原決策保留為歷史記錄。
