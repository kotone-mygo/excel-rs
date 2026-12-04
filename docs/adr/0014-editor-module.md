# 編輯器：編輯狀態的單一擁有者

Status: accepted（ADR-0058（2026-11-25）改寫本文的「paint 契約」：`Paint`／
`PaintLine`／`CursorCell` 由 `Pane`／`PaneCursor` 取代（窗格寬＋窗格高，不再帶
截斷頭），水平捲動窗與 `⏎` 佔位退場；擁有權、生命週期、鍵套用與 `EditRow` 的
其餘契約不變。ADR-0064（2026-12-04）把 `Option<Editor>` 的宿主由 `AppState`
換成 `input::Input` 的 `Insert` variant；編輯器本身的契約不變。）

Insert 模式編輯一格時，同一件事由兩個模組各描述一半。`AppState` 持有編輯緩衝的字元、文字游標與目標欄；渲染層持有硬行切分、行首行尾、垂直移動與格內水平捲動窗。`AppState` 每個 Insert 鍵要回頭呼叫 `ui` 的游標函式，渲染層每一幀又要從原始字元重新切硬行。同一份「編輯到哪裡」的推導一邊一半，只能靠註解保證一致。

代價是具體的：`ui` 有 11 個公開的 `edit_*`（其中 3 個直接回傳 ratatui 型別）與 3 個私有 helper，`app` 每個 Insert 鍵呼叫 4 個渲染層游標函式；渲染層每幀把同一份緩衝掃 4–5 次，還配置一次整格字串。生命週期靠四處重置儀式維持（進入、確認 no-op、確認落格、取消），「緩衝只在 Insert 模式有效」只是欄位上的註解，型別不保證。測試因此只能跑完整 harness 或直接讀 `AppState` 欄位（約 30 處，其中 2 處直接賦值鋪排編輯狀態）；編輯游標的幾何規則沒有不碰終端的接縫。

使用者今天看到的行為是對的；風險在每次調整 Insert 語意時浮現：必須在兩個模組各改一次，而漏改不會有編譯錯誤。

本 ADR 把編輯緩衝升成一個模組：`src/editor.rs` 的編輯器（Editor）。它擁有緩衝字元、文字游標、目標欄、硬行推導與游標算術、格內水平與垂直捲動窗、Insert 鍵套用，以及編輯工作階段（`begin`／確認取得文字／取消丟棄）。主迴圈只做三件事：`begin` 給初始文字與插入點、`apply` 把一個 Insert 鍵交給編輯器、收到確認或取消才落格或丟棄；落格仍走提交接縫（ADR-0013）。渲染層向編輯器要一份 paint 結果與一份 `EditRow`，兩者都只讀。使用者可見行為完全不變。

## Decisions

- **模組與依賴**：新增 `src/editor.rs`，`pub struct Editor`。位階在渲染層之下、`model`／`vim`／共用文字模組之上；依賴方向固定為 `app → ui → editor → {model, vim, text}`。`editor` 不得提及 `crate::app` 或 `crate::ui`，以鏡像 `model_has_no_sibling_dependency` 的測試釘住；渲染層仍不得依賴 `app`。編輯器因此拿不到格位址、視窗或提交。
- **型別與狀態**：`AppState` 持有 `Option<Editor>`：Insert 模式即 `Some`，其餘模式即 `None`；「正在編輯」由型別表示，不存在「Normal 但緩衝有效」。唯一建構子是 `Editor::begin(text: &str, at_end: bool) -> Editor`，`at_end` 決定文字游標在文首或文尾。存取子 `Editor::text(&self) -> String`、`Editor::buffer(&self) -> &[char]`、`Editor::cursor(&self) -> usize` 供測試與（過渡期的）渲染層使用；繪製切換後（#71）生產路徑只剩 `text()`，`buffer`／`cursor` 轉為測試專用並以 `#[cfg(test)]` 收斂，不留無人使用的公開方法。欄位 `buffer`、`cursor`、`goal_col` 先維持 crate 可見，與現行風格一致；私有化與測試表面改造屬候選 #6，不在本 ADR。
- **擁有範圍**：編輯器擁有緩衝字元、文字游標（字元索引）、目標欄（黏性目標顯示欄）、硬行推導、游標導覽（`Home`／`End`／`Up`／`Down`）、格內水平與垂直捲動窗、Insert 鍵套用（`apply`）、插入 primitive（`insert`），以及工作階段生命週期（`begin`／確認取得文字／取消即丟棄）。目標欄規則釘住不變：第一次垂直移動記下當前顯示欄，後續垂直移動保留並在短行夾到行尾；打字、`Backspace`、`Delete`、`Left`、`Right`、`Home`、`End`、`begin`、確認與取消都清除。`Home`／`End` 清除目標欄維持現況；改成保留是另一個語意決策，不在本 ADR。
- **不擁有**：編輯器不知道格位址、活頁簿、模式、狀態訊息、提交、陳舊或未存檔變更。文字游標不是格游標：編輯器的游標只在緩衝內移動，永不移動選取或格游標。模式切換、狀態訊息、提交接縫的呼叫與錯誤處理都留在 `app`。
- **生命週期**：進入 Insert 時 `app` 讀取格的 `Cell::editable_text()`，以 `Editor::begin(text, at_end)` 建立編輯器。確認時 `app` 以 `Editor::text()` 讀取文字並判斷 no-op；no-op（內容未變或同公式原文）仍在接縫前返回，只結束工作階段、切回 Normal（ADR-0013）。其餘在提交閉包內先 `set` 落格，成功後才丟棄編輯器並切回 Normal；落格失敗時閉包在丟棄前返回，編輯器與 Insert 模式原狀保留（順序寫進程式碼註解：先落格、成功才丟棄）。取消是直接丟棄整個 `Option<Editor>`。不以 `commit` 或 `discard` 命名任何方法，避免與 ADR-0013 的提交混淆；也不提供消耗式的 `finish(self) -> String`——確認必須在進入接縫前讀到文字（no-op 判定在接縫前），卻只能在落格成功後結束工作階段，消耗式收尾因此只會多出一條「先取文字、失敗再還原編輯器」的路徑，而那是本 ADR 明確要避免的狀態縫。
- **鍵套用**：所有 Insert 鍵只有一個入口 `Editor::apply(&mut self, action: crate::vim::InsertAction) -> ApplyOutcome`。回傳四態：`Edited`（已編輯，留在 Insert）、`Rejected(RejectReason)`（拒絕，附型別化原因）、`Confirm(ConfirmMove)`（確認，`ConfirmMove::{Stay, Down, Right}`）、`Cancel`（取消）。`app` 只把 `ConfirmMove` 翻成格游標位移（`Stay` 不動、`Down` 下移、`Right` 右移）、把拒絕原因翻成既有狀態訊息，並自行執行模式切換、提交接縫與錯誤狀態。貼上不經 `apply`，直接走插入 primitive。
- **插入 primitive 與格內換行**：打字、貼上與 `Ctrl+J` 的所有插入都走唯一入口 `Editor::insert(&mut self, ch: char) -> Result<(), RejectReason>`。只有插入 `\n` 時檢查緩衝的 `trim_start().starts_with('=')`：成立則回傳 `RejectReason::FormulaLineBreak`，其 `message(&self) -> &'static str` 回傳既有的「公式不支援格內換行」，且不插入任何字元。判定、訊息與今日完全相同；拒絕是型別化結果，不是狀態字串。其他插入一律清除目標欄。
- **paint 契約**：`Editor::paint(&self, width: usize, height: usize) -> Paint`，`width` 是格的可見顯示寬、`height` 是本次要畫的編輯列高。`Paint { pub head: String, pub lines: Vec<PaintLine> }`：`head` 是溢出顯示計算用的截斷頭，`lines` 是可見硬行。`PaintLine { pub text: String, pub cursor: Option<CursorCell> }`；`CursorCell::{Char(usize), Break}`。`Char(i)` 是該行 `PaintLine::text` 的字元索引，`Char(text.chars().count())` 表示游標在該行最後一字之後（渲染層畫反白空格）；`Break` 表示游標停在硬換行上，渲染層畫反白 `⏎`，編輯器已為它保留 1 格顯示寬度，渲染層斷言該字形顯示寬為 1。paint 不回傳任何 ratatui 型別。水平捲動窗不是狀態：它是游標位置與寬高的純函數；只有游標所在硬行捲動，其餘硬行自欄首截斷。
- **`EditRow` 契約**：`Editor::edit_row(&self, col: usize) -> EditRow`，`EditRow { pub col: usize, pub lines: Vec<String> }`：欄索引加上完整硬行，不含捲動窗與游標。owned、每次查詢現算、不快取。viewport 的 `derive` 與 `row_display_height` 改收 `Option<&EditRow>`，推導仍是純函數，契約與 ADR-0011 相同；原本的 `EditScope` 與渲染層的編輯專用量測函式刪除。每幀的緩衝查詢因此只剩兩次：viewport 量列高一次、`draw` 畫編輯格一次（`paint`）。
- **渲染層**：渲染輸入由「原始字元＋文字游標」換成「可選的編輯器參照」；`draw` 只在該列是編輯列時呼叫一次 `paint(width, height)`，不再有 `mode == Insert && buffer.is_some()` 的雙重條件，也不再有編輯專用的字元幾何。`⏎`、反白游標、截斷與垂直窗都只依 paint 的結果繪製。渲染層仍不得依賴 `app`；過渡期它可暫時以編輯器的 crate 可見存取子讀緩衝，繪製切換留給下一張票。
- **共用文字 primitive**：`display_width`、`char_display_width`、`split_at_display_width` 下沉到 `src/text.rs`（crate 可見），成為全倉唯一的顯示寬定義；editor、viewport、溢出顯示與自動適寬共用同一份，任一層不得留第二份。實作維持框架的寬度量測（`ratatui::text::Span::raw(..).width()`），不新增 `unicode-width` 依賴：搬移前後逐位元相同，沒有第二種寬度語意。`src/text.rs` 原本已持有行尾正規化，只多收這三個純函數。
- **與既有 ADR 的關係**：ADR-0009 的多行編輯語意（硬行、`⏎`、目標欄、格內捲動、`Ctrl+J` 拒絕、尾端硬換行）完全不變，只是擁有者由 `app`／渲染層換成編輯器。ADR-0011 的 `EditScope` 由 `EditRow` 取代，`derive`／`row_display_height` 的純推導契約不變。ADR-0013 的提交接縫仍擁有落格、陳舊、重算與未存檔；編輯器不呼叫提交、不知道 `Commit`。
- **非範圍**：命令列／搜尋輸入的狀態機只看得到下沉後的文字 primitive，擁有權不動；編輯器狀態不進 undo 快照；多行公式、逐格 wrap、Normal／Visual 對多行格的特殊操作與效能快取不在本 ADR。

## 行為變更

空清單。這是重構，不是改版：按鍵綁定、文字游標與目標欄語意、`⏎` 的顯示、貼上分段、確認／取消鍵義、狀態訊息文字、畫面與狀態列都與今日完全相同。任何可見差異都是 bug，不是順手改進。

## Considered Options

- **只把純函式搬出渲染層**：拒絕。狀態、緩衝、游標、目標欄與生命週期仍留在 `AppState`，`app` 每個 Insert 鍵仍回頭呼叫模組的游標函式；編輯語意仍分居兩邊，只是把渲染層的函式換個檔案放。沒有單一擁有者，四處重置儀式與「Normal 但緩衝有效」的縫仍在。
- **只讓編輯器擁有資料，游標幾何留在渲染層**：拒絕。這是今日分裂的另一半：資料與規則分居兩邊，渲染層每幀仍自行重建硬行與捲動窗，`app` 仍得為每個鍵呼叫兩邊。擁有者必須同時擁有狀態與推導，不變式才能收在一個地方。
- **編輯器一併擁有 `Cell` 語意與 no-op 判定**：拒絕。`Cell::from_input` 的內容分類（公式／文字／空）與「內容是否變了」是提交接縫前的政策，屬 `app` 與 ADR-0013 的職責；編輯器若一併判定，就得知道目標格的舊值、活頁簿內容與 undo 規則，把文字編輯器變成內容擁有者。編輯器只需要知道一條與內容相關的插入規則：「`=` 起頭拒絕格內換行」，這是插入的反對條件，不是 no-op 判定。
- **`paint` 直接回傳 ratatui 型別**：拒絕。編輯器會反向依賴渲染框架，單元測試得先建 ratatui 型別、失去不碰終端的接縫；`⏎` 字形與反白是渲染層的呈現決定，不應由編輯器的查詢結果綁定。中性 `Paint` 讓測試只斷言文字、游標語意與頭段。
- **把硬行或 `EditRow` 快取起來**：拒絕。快取需要失效路徑（每次編輯、游標移動、寬高改變），而編輯中的緩衝只有幾百字元；現算已把每幀掃描降到 2 次，引入快取只換來一個新的不一致來源。效能快取是另一個決策。
- **現在就把 `Editor` 欄位私有化**：拒絕（延後）。這會連帶改寫約 30 處 harness 斷言與 2 處直接賦值，屬候選 #6 的「測試面即呼叫面」；本 ADR 只把狀態收進型別，欄位暫維持 crate 可見。

## Consequences

- 刪除：`ui::viewport::EditScope`、`src/ui.rs` 的編輯專用幾何與量測（`edit_line_scrolled`、`edit_lines_scrolled`、`edit_scroll_window`、`edit_line_count`、`edit_hard_lines`、`edit_cursor_line`、`edit_line_start`、`edit_line_end`、`edit_cursor_col`、`edit_cursor_at_col`、`edit_move_vertical`、`edit_vertical_window`、`hard_line_ranges`）、`AppState::{edit_buffer, edit_cursor, edit_goal_col, edit_text, edit_scope}`、四處重置儀式（進入、確認 no-op、確認落格、取消）與 `enter_insert_blank` 的手動清除、`RenderState::{edit_buffer, edit_cursor}`。舊入口不得與新入口並存。`hard_line_ranges` 的硬行切分移入 `editor` 作私有 helper，只是不得留在 `ui`。
- `edit_line` 不刪：命令列／搜尋的狀態列仍以 `edit_line(cmd_buffer, cmd_cursor)` 繪製，其狀態機與緩衝擁有權不在本 ADR 範圍；它與編輯器的 paint 無關。
- 每幀緩衝掃描由 4–5 次降到 2 次：viewport 的 `EditRow` 一次、繪製的 `paint` 一次；不再為量測與折行逐行重建字串，`paint` 只為截斷頭拼一次整格字串。
- 測試：約 30 處直讀 `AppState` 編輯欄位改讀編輯器存取子，2 處直接賦值改用 `Editor::begin`（並把模式設為 Insert，維持 Insert ⇔ `Some`）；渲染層的游標幾何測試搬進 editor 並保留斷言；paint 以中性資料斷言；既有的 app harness 全套保留為 parity 契約，另有測試釘住進入／確認／取消的 Insert ⇔ `Some`。editor 單元測試不需要終端或活頁簿。
- 依賴方向由測試釘住：`editor` 不得 import `app`／`ui`，渲染層仍不得依賴 `app`；編輯器因此不能反向取得格位址或提交。
- 寬度只有一份：`text.rs` 的 `display_width`／`char_display_width`／`split_at_display_width`；不新增 `unicode-width`，搬移前後量測完全相同。
- ADR-0009 的顯示與編輯語意不變；ADR-0011 的 `EditScope` 由 `EditRow` 取代；ADR-0013 的提交接縫仍是落格、陳舊、重算與未存檔的唯一擁有者。
- `Option<Editor>` 讓「Insert ⇔ `Some`」由建構與丟棄路徑保證；Normal 模式不再可能有殘留緩衝。欄位私有化與測試表面改造留待候選 #6。
- `Home`／`End` 是否保留目標欄仍維持現況（清除）；要改成保留是另一個語意決策，不在本 ADR。

## 後續（ADR-0064）

2026-12-04：`Option<Editor>` 的宿主由 `AppState` 換成 `input::Input` 的
`Insert` variant。「Insert ⇔ `Some`」改由 variant 的建構與丟棄保證，三處
`debug_assert!` 退場；擁有範圍、`apply` 的四態、兩段式確認（接縫前讀文字、
成功後丟棄）與其餘契約不變，「編輯器不知道模式」仍然成立。上方原決策保留為
歷史記錄。
