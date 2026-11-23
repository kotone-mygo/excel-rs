# Esc 清除命中高亮：查詢保留，跳轉即恢復

Status: accepted（2026-11-20 定案；spec 見 #202；同日實作完成。）

## 背景

`/` 搜尋提交後，命中格以深綠底白字標示（#162）。填色（#200、ADR-0048）與字色
（#201、ADR-0049）落地後，使用者看到綠底會以為那是 `:bg green` 塗上去的填色，
把搜尋結果誤認成檔案內容的一部分。Vim 的答案是 `:noh`：關掉高亮，但查詢與
`n`／`N` 都還在。本專案這一輪只做 Esc，不開 `:noh` 與常駐設定。

## Decisions

### 1. 高亮是檢視狀態，不是查詢、不是檔案內容

`AppState` 加私有欄位 `search_highlight: bool`，預設 `false`；只決定「命中要
不要上色」。放在 `search_query`／`search_cache` 旁，只讀 getter
`search_highlight_visible()` 留給測試。它不進 `Document`、不進 undo 快照、不進
`commit::file_content`；`install_document` 不清它——查詢本來就跨文件保留，高亮
跟著查詢走。因此 Esc 不算未存檔變更、不寫檔。

### 2. Esc 一次一件事：前綴 > Visual > 高亮

`AppState::handle_key` 的 Esc 區塊先記 `had_prefix`、`prefix.clear()`；有前綴就
return。再處理 Visual（退出選取，既有契約）。兩者都沒有時，才在「有已提交查詢
且高亮開著」時清高亮：

- `ensure_search_cache()` 後把旗標設 `false`；快取非空才顯示
  `已清除命中高亮（查詢保留，n/N 可走訪）`，無命中時安靜關閉（`/zzz` 的
  「無命中」訊息不被覆寫）。
- 覆蓋層（當機還原、書籤清單、速查、`?` 一覽）與命令列／搜尋輸入／Insert 的
  Esc 早退都在這之前，契約不動。
- 前綴與 Visual 同時存在時，前綴先清、留在 Visual；下一個 Esc 才退選取。這是
  「一次一件事」的延伸，既有 #134 測試
  （`visual_prefix_then_escape_and_ctrl_c_discard_the_count`）同步改成兩段式
  （Ctrl-C 仍一次做完兩件）。
- 不因 Vim 開關改變：`/` 需要 Vim，但關掉 Vim 後既有查詢的高亮仍可被 Esc 清掉。

### 3. 恢復點：會跳轉的搜尋動作

- `seek_search`：函式開頭設 `true`（`/…Enter` 與 Normal `Alt+C` 共用）。
- `search_step`：確認有已提交查詢後設 `true`（`n`／`N`）。
- 空查詢 Enter 沿用 #162 契約：只關輸入列，不動查詢、不動旗標。
- `:set case` 只設定、不跳轉，不恢復。換工作表、換文件、提交、undo／redo、
  `mark_content_changed` 都不碰旗標。
- 與 Vim 9.1 實測一致：`:noh` 後 `v:hlsearch` 為 0，`n`／`N` 回到 1。

### 4. 繪製只換切片，不動 `ui`

`draw_to` 傳 `hits: self.visible_hits()`；旗標關閉時回 `&[]`。`ui.rs` 只改
`RenderState::hits`／`is_hit` 的 doc comment；`is_hit` 的查詢、配色、合併整區
上色、寬字元尾格清掃都不動。命中仍是 #162 的深綠底白字；有填色／字色的格仍是
下線＋粗體（ADR-0048 §6、ADR-0049 §6）。游標仍是藍底（那是游標，不是命中）。

`ensure_search_cache` 照常每幀呼叫，隱藏時**不**跳過：掃描次數契約不變
（#162），Esc 只讀快取，溫熱時零掃描；內容或大小寫變了，隱藏期間也在下一幀
重算，`n` 恢復時用的就是新命中集合。

### 5. 說明與詞彙

README 五分鐘表的 `/` 列加 Esc；`?` 一覽的命令區在 `Alt+C` 後加一列
`Esc／清除命中高亮／查詢保留；n/N 可走訪`，全域 Esc 的說明補上
「命中高亮清除」。這一列的 `needs_vim` 是 `false`：spec 原寫 `true`，但 Esc
不依賴 Vim，`true` 會讓目錄的 `V` 徽章說謊
（`esc_dismisses_an_existing_highlight_with_vim_off` 釘住這個事實）。GLOSSARY
新增〈命中高亮〉，並把它列入〈檢視狀態〉。

## Considered Options

- **Esc 連查詢一起清**：最像「取消搜尋」，但使用者的意圖是「我看到了，關掉
  顏色」，不是「我不要再走訪」。拒——查詢保留、`n`／`N` 可用。
- **只有新的 `/` 恢復**：`n`／`N` 是使用者最自然的下一步，恢復點少一個會讓高亮
  在走訪時保持隱形。拒——`seek_search`／`search_step` 都恢復。
- **改命中外觀**（加框線、只畫游標命中、降低對比）：把誤認問題推給配色，仍沒有
  「關掉」的動作，而且改動 #162 已驗收的視覺語言。拒——外觀不動。
- **常駐 `:set hlsearch` 設定**：Vim 的 `hlsearch` 是持久選項；本輪只需要一次
  性收起，常駐設定還要處理啟動、config、文件切換。拒——留給未來。
- **Esc 一次做多件事**（同時清前綴、退選取、清高亮）：一次按鍵多個效果難預期，
  也改掉前綴與 Visual 的既有契約。拒——一次一件事，下一個 Esc 再做下一件。

## Consequences

- 多一個 bool 與三個寫入點（`seek_search`、`search_step`、Esc）；繪製多一層
  切片判斷，`ui` 幾何與快取掃描次數不變。
- Esc 的行為變豐富：沒有前綴／選取時，原本的 no-op 現在可能清高亮並顯示狀態。
  前綴與 Visual 同時存在時也不再一個 Esc 做兩件事（見 §2）。
- 說明目錄多一條（99→100 條、114→115 行），相關斷言同步。
- 高亮不進 undo／不影響未存檔；編輯、undo／redo、換表、一覽往返都維持隱藏。
- 已知限制的 24-bit 句子順便校正：有樣式的格是「游標反白、選取與命中下線加粗」，
  無樣式的格才是藍底／黃底／綠底。

## 非範圍

- `:noh`／`:nohlsearch` 別名與 `:set hlsearch` 常駐設定。
- 改命中配色／加下線／改選取與游標的樣式語言。
- 逐字增量搜尋（incsearch）、搜尋歷史、跨表搜尋。
- 用 Esc 以外的鍵清除；清除動作的 undo／redo。
- 把命中高亮寫進檔案、config 或文件的未存檔變更。

## 驗收

- 行為測試：`src/tests/search.rs` 的〈命中高亮清除（#202）〉。
- 渲染驗收：`./scripts/pty_accept.py scripts/pty_cases/search_highlight.py`
  （`/apple` → 綠底 SGR → Esc → 綠底消失、狀態列 → `n` → 綠底回來）。
- `./scripts/check.sh` 全綠；README、`?` 一覽、GLOSSARY 與本 ADR 同步。
