# Unix 輸入事件源：crossterm `use-dev-tty` 等級觸發

Status: accepted

`excel-rs` 在 unix 以 crossterm 的 `use-dev-tty` feature 作為輸入事件源；`Cargo.toml`
以 `[target.'cfg(unix)'.dependencies]` 宣告，其他目標維持 crossterm 預設的 mio 事件源。
app 層不動：`main::run_loop` 仍是 `event::read()`，`Event::Paste` 仍整段交給
`AppState::handle_paste`（見 ADR-0006）。

背景：crossterm 0.29 的 mio 事件源以 `EPOLLET` 邊緣觸發註冊 tty，每次 `read()` 上限
`TTY_BUFFER_SIZE = 1_024`，且解析出一個事件就返回。核心佇列剩下的位元組在邊緣觸發下
不再產生 readiness 事件，要等新位元組才再通知——一次寫入超過 ~1 KiB 的非 bracketed
輸入（tmux `send-keys`、`xdotool type`、腳本／pty 注入、不支援 `?2004` 的終端機）因此
先處理約 1 KiB 就停住，之後每個新位元組只解鎖下一段 ~1 KiB，Enter 與後續按鍵都排在
佇列之後。資料不丟，但畫面與輸入凍結。上游 master（2026-10-20 查證）仍走同一條 mio
路徑；該路徑的錯誤分支對非 `WouldBlock`／`Interrupted` 的讀取錯誤也不 break，可能
busy spin。

決策：`use-dev-tty` 改走 `src/event/source/unix/tty.rs` 的 `poll(2)`。`poll` 是等級
觸發：資料未讀完會再次回報 `POLLIN`，`try_read` 因而能連續 drain，不必等新位元組。
crossterm 0.29 的兩個事件源共用 `tty_fd()`：stdin 是 tty 時讀 stdin，否則開
`/dev/tty`；本 feature 不改變這個選擇。本 app 本來就要求 TTY（raw mode、替代螢幕），
正常終端行為不變；stdin 被刻意重導向但仍有 controlling terminal 的情境不在支援範圍。

## Considered Options

- **上游 PR（mio 讀到 `WouldBlock` 為止，或預設改用 `use-dev-tty`）**：正解，但時程不受控。本 repo 先以 feature 繞過，上游修好後移除。
- **`[patch.crates-io]` fork／vendor 修 mio**：可同時修 busy spin，但維護負擔最高，且上游即將修改該路徑。拒絕。
- **自建輸入層**：把終端機解析與平台差異搬進 app，成本與風險最高。拒絕。
- **不處理**：tmux、腳本、舊終端機的非 bracketed 大量輸入會持續凍結。拒絕。

## Consequences

- 驗證（80×24 pty 探針，一次性工具不入 repo）：一次寫入 3000 B，修前只輸出 26,061 B 就靜止、補 1 位元組再解鎖 25,600 B；修後 75,461 B、0.77 s 內 drain 完，閒置 1 s 讀到 0 B、CPU 0 tick，補 1 位元組只產生 25 B（單鍵重繪），無 busy spin。
- 3000×a + Enter + `:w` 單次寫入：修前完全不存檔（佇列卡住），修後 0.77 s 內存檔、A1 長度 3000 逐字元相符；分開寫入時 2.05 s 完成，修前 7.54 s 且無法正常離開。
- `Event::Paste`（3000 字）、SIGWINCH 放大／縮小、tmux `send-keys` 的存檔內容皆正常；`?2004h`／`?2004l` 仍對稱。
- 非 unix 目標不受影響：`cargo tree --target x86_64-pc-windows-gnu -e features -i crossterm` 無 `use-dev-tty`，`cargo check --target x86_64-pc-windows-gnu` 通過。
- 依賴：unix 多 `filedescriptor`（lock 既有套件，僅新增 crossterm → filedescriptor 邊）；mio 事件源不再編入。
- 移除條件：crossterm 上游把 mio 來源改成讀到 `WouldBlock` 為止、或讓 `use-dev-tty` 成為預設後，刪掉 `Cargo.toml` 的 target 區塊回到預設路徑；`Cargo.toml` 註解同步記載。
- 非範圍：`Event::Paste` 的貼上語義（ADR-0006）、終端機自身的輸入分塊、大緩衝的渲染成本。mio 錯誤分支的 busy spin 隨換路徑消失，無需另票。
