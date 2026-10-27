# 格內換行改綁 Ctrl+J：移除 Alt+Enter、維持 Shift+Enter 不支援

Status: accepted

ADR-0009 以 `Alt+Enter` 作為 Insert 的格內換行鍵，理由是傳統終端可將它編碼為 `ESC CR`，由 crossterm 解為 Enter+ALT。實際使用後，`Alt+Enter` 在 Windows Terminal、WezTerm 等終端預設被攔截為全螢幕切換，應用端收不到。本次改綁 `Ctrl+J`：raw mode 下它是 LF（`0x0A`），與 Enter 的 CR（`0x0D`）不同，傳統終端可區分，且不需 kitty 鍵盤協定或終端設定。`Alt+Enter` 完全移除；`Shift+Enter` 維持不支援（傳統終端下與 Enter 同碼，會維持確認下移）。

## Decisions

- **按鍵**：Insert 內 `Ctrl+J`（`ALT` 不可）插入 `\n`；`Ctrl+Alt+J` 不認。`Alt+Enter`／`Alt+Shift+Enter` 忽略（不換行、也不確認）。`Shift+Enter`、`Ctrl+Enter` 維持確認下移；`Ctrl+Alt+Enter` 維持不認。命令列／搜尋的 `Enter` 仍要求無 `Ctrl/Alt` 才執行，`Shift+Enter` 在命令列等同執行。Normal/Visual 忽略，Vim 開關無關。
- **不啟用 kitty 鍵盤協定**：`Shift+Enter` 原本需要 `DISAMBIGUATE_ESCAPE_CODES`；本決策不採用，因此不新增 `PushKeyboardEnhancementFlags`／`PopKeyboardEnhancementFlags`，也不改 `TerminalModes`。WezTerm、tmux 等不需額外設定。
- **公式**：維持 ADR-0009：緩衝 trim 後以 `=` 起頭時忽略 `Ctrl+J`，狀態列提示「公式不支援格內換行」；不擴充公式剖析器。
- **按鍵綁定一覽**：Insert 的 `Alt+Enter` 條目改為 `Ctrl-J`；`Shift+Enter` 不列入（不是換行綁定）。
- **術語**：`GLOSSARY.md` 的格內換行改為由 Insert 的 `Ctrl+J` 產生。
- **相容性**：不保留 `Alt+Enter` 別名。它在多數現代終端於應用收到前就被攔截，保留只會讓按鍵綁定一覽與實際可用鍵不一致。

## Considered Options

- **維持 `Alt+Enter`**：拒絕。Windows Terminal、WezTerm 等預設攔截為全螢幕，應用端收不到；這正是本次要解決的衝突。
- **`Shift+Enter` + kitty 鍵盤協定**：拒絕。傳統終端下與 Enter 同碼，會靜默變成確認下移；需 kitty／WezTerm（`enable_kitty_keyboard=true`）／Windows Terminal 1.25+／tmux `extended-keys` 等終端配合；不支援的終端沒有可靠後備。使用者選擇不依賴終端設定。
- **`Ctrl+Enter`**：拒絕。同樣需要 kitty 鍵盤協定才能與 Enter 區分；傳統終端不可靠。
- **`Ctrl+J`**：採用。LF 控制碼在 raw mode 下與 CR 不同；crossterm 原始碼（Issue #371）明確建議用 `Ctrl+J`；vim 的 `i_CTRL-J` 也是換行；不需 kitty 鍵盤協定、終端或多工器設定。
- **保留 `Alt+Enter` 作為隱性 alias**：拒絕。對被攔截的終端毫無幫助，還會讓文件與實際可用鍵不一致。
- **按鍵可配置（`[keys]`）**：本輪不做。目前沒有 keymap 基礎設施；`Ctrl+J` 已可在目標終端使用，等出現第三種需求再處理。

## Consequences

- ADR-0009 的按鍵段落由本 ADR 修訂；其餘多行編輯、硬換行顯示、LF 表示、貼上語義不變。
- ADR-0006 的「`Alt+Enter` 是唯一手動格內換行」由本 ADR 再修訂為 `Ctrl+J`；貼上仍不產生格內換行。
- 既有 `Alt+Enter` 使用者需改按 `Ctrl+J`；`Alt+Enter` 在 Insert 變成無作用。
- `Shift+Enter` 永遠不會插入格內換行；在不支援修飾鍵區分的終端，它與 `Enter` 同為確認下移。
- 文件與測試：`GLOSSARY.md`、按鍵綁定一覽、`vim.rs`／`app.rs` 測試同步；不需要 WezTerm／tmux 設定。
- 驗證限制：單元測試驗證 `Ctrl+'j'` 的動作映射；實際位元組解碼由 crossterm 負責，沒有 PTY 整合測試。
