# excel-rs

Terminal spreadsheet with Vim-style control — a single binary that opens workbooks and writes xlsx.

終端機 TUI 試算表：Vim 風格操作、單一 binary；可開啟 11 種試算表格式，只有 `.xlsx` 能存回。

## 安裝

### 方式一：下載 Release 附件（Linux x86_64，WSL 適用）

`v0.1.0` 之後的版本會在 GitHub Release 附上
`excel-rs-v<版本>-x86_64-unknown-linux-gnu.tar.gz` 與 `SHA256SUMS`：

```sh
sha256sum -c SHA256SUMS
tar -xzf excel-rs-v0.1.0-x86_64-unknown-linux-gnu.tar.gz
install -m 755 excel-rs-v0.1.0-x86_64-unknown-linux-gnu/excel-rs ~/.local/bin/
```

> **Windows 原生版未驗證**：目前只在 WSL（Linux）驗證過；Windows 請直接使用 WSL 裡的 Linux 版。

### 方式二：從原始碼建置

需求：Rust 1.88 以上（edition 2024）。

```sh
git clone https://github.com/kotone-mygo/excel-rs.git
cd excel-rs
./scripts/cargo.sh build --release
./target/release/excel-rs
```

- 第一次建置需要網路：calamine 目前是 git pin（見 ADR-0034），會從 GitHub 抓指定 revision。
  之後 `./scripts/cargo.sh build --release --locked` 可重現同一份相依。
- `./scripts/cargo.sh` 只是 `scripts/env.sh` ＋ `cargo`：當 `CARGO_HOME` 或 `CARGO_TARGET_DIR`
  不可寫時，它會自動退回 repo 內的 `.cargo-home/` 與 `target/`。
- 團隊成員若有 repo 權限，也可以用 `cargo install --git https://github.com/kotone-mygo/excel-rs --locked`
  直接裝到 `~/.cargo/bin`。

> **`cargo install excel-rs` 目前不可用**：尚未上架 crates.io（等上游 calamine 0.39.0 釋出後移除 git pin，
> 見 [#161](https://github.com/kotone-mygo/excel-rs/issues/161)）。

## 啟動

```sh
excel-rs                          # 空白新簿
excel-rs book.xlsx                # 開啟；檔案不存在時視為新檔（父目錄須存在）
excel-rs --encoding big5 data.csv # 指定 CSV 編碼
excel-rs -h                       # 用法
excel-rs -V                       # 版本
```

- 位置參數只有 **0 或 1 個**；第二個位置參數、未知旗標都是用法錯誤（exit 2）。
- `--encoding` 只適用於單一 `.csv` 位置參數；`--encoding=<名稱>` 同義，名稱不分大小寫、`-` 與 `_` 互通。
  可用：`utf-8`、`big5`（`cp950`）、`gbk`（`gb2312`）、`gb18030`、`shift_jis`（`sjis`）、
  `euc-kr`（`cp949`）、`windows-1252`（`cp1252`），以及 `ms950`、`cp936`、`cp932`、`windows-31j`、
  `ms932`、`ksc5601`、`latin1`、`iso-8859-1`。
- 開檔時也可以指定編碼：`:e ++enc=big5 data.csv`（選項必須放在路徑前面）。
- 只需要終端機；滑鼠擷取預設開啟，可在 config 關閉（見下）。

## 第一個五分鐘

| 按鍵 | 動作 |
|---|---|
| `hjkl` 或方向鍵 | 移動一格 |
| `i` / `a`（Vim 關閉時 `Enter`） | 進入編輯：文首／文尾 |
| `Esc` / `Ctrl-C` | 回 Normal（丟棄目前輸入） |
| `:w` | 存檔；`:w <檔名>.xlsx` 另存 |
| `:e <檔名>` / `:new` | 換檔案／換空白簿（未存檔會擋，`!` 強制） |
| `:q` / `:q!` / `:wq` | 離開／不存檔離開／存檔離開 |
| `/` 然後 `n` / `N` | 搜尋，下一個／上一個命中 |
| `u` / `Ctrl-R` | 復原／重做 |
| `?` | **完整按鍵表**（六群）；`q` 或 `Esc` 關閉 |
| `F1` | 公式速查（支援的函數與錯誤說明） |

`?` 是唯一的完整按鍵表，README 不重複；`:help` 只在狀態列提示命令語法。

## 支援格式

可開啟 11 種副檔名，副檔名分派見 ADR-0028：

```
.xlsx .xlsm .xltx .xltm .xlam .xls .xlt .xla .xlsb .ods .csv
```

- **只有 `.xlsx` 能存回**；其餘格式唯讀，`:w` 會被拒絕並提示改存 `.xlsx`。
- CSV 開啟後是一張工作表的活頁簿，本身是唯讀的；分隔符固定逗號。引號只在欄位開頭才有意義
  （中段的 `"` 視為字面、`""` 還原成一個 `"`），引號內的換行屬於欄位內容。
- 沒有的副檔名會當成 OOXML 嘗試。

## 自動暫存與當機還原

- 有存檔目標且未存檔的文件，每 **60 秒**在檔案旁寫一份 `.<原名>.autosave.xlsx`
  （例：`report.xlsx` → `.report.autosave.xlsx`）；寫入是原子的（先寫 `.tmp` 再改名）。
- 開檔時若發現比主檔新的暫存檔，會跳出還原視窗，三個選擇：
  - `r`：取回暫存內容（之後用 `:w` 存回主檔）
  - `d`：丟棄暫存檔
  - `s`：另存新檔，預填 `<原名>.recovered.xlsx`（已存在則 `-1`、`-2`…）
- `:w` 成功或正常離開時會清掉暫存檔；當機留下的暫存檔就是下次開檔的救援來源。
- 暫存與主檔存檔是 **同步** 寫入：大檔案會停頓（見已知限制）。

## 設定

設定檔路徑：`$XDG_CONFIG_HOME/excel-rs/config.toml`，未設定 `XDG_CONFIG_HOME` 時是
`~/.config/excel-rs/config.toml`。檔案不存在就全用預設；解析失敗會在狀態列警告並以預設啟動。

```toml
[vim]
enabled = true   # Vim 風格按鍵（可用 Ctrl-Alt-O 或 :set vim on/off 切換）

[mouse]
enabled = true   # 滑鼠點選與滾輪；終端機不支援時只警告，鍵盤照常
```

log 檔：`$XDG_DATA_HOME/excel-rs/excel-rs.log`（否則 `~/.local/share/excel-rs/excel-rs.log`），
內容是錯誤與公式提示，不會自動輪替。

## 已知限制

- **只有 `.xlsx` 能存**；xls／xlsb／ods／csv 等 10 種格式唯讀。
- **公式只內建 16 個函數**：SUM、AVERAGE、MIN、MAX、COUNT、COUNTA、IF、AND、OR、NOT、ABS、
  ROUND、LEN、CONCATENATE、ISERROR、IFERROR。其餘函數保留原文、重算顯示 `#NAME?`，
  存檔時要求開啟端全量重算（ADR-0033）。
- **xls／xlsb 的共享公式不展開**：錨格保留公式原文，被填滿的格子只剩值（ADR-0028）。
- xls 的定義名會被翻成絕對位址；ODS 的錯誤格讀成文字。
- **密碼保護的檔案明確拒絕開啟**。
- 自動暫存是同步寫入：約 100 萬格會停頓 0.6 秒、256 萬格約 1.2 秒；同一檔案開多個實例時最後寫入者贏。
- **未命名文件不自動暫存**（沒有存檔目標就沒有檔案身分）。
- xls／ods 讀取器整本解析，超大檔案的記憶體尖峰沒有預檢（ADR-0028）。
- 數值以 f64 儲存，超過 15 位有效數字會有精度提示（ADR-0018）。
- CSV 不支援 UTF-16；含 NUL 的檔案會拒絕。
- **Windows 原生版未驗證**，請用 WSL。

## 開發

```sh
./scripts/check.sh     # cargo fmt --check + clippy -D warnings + test（pre-commit 與 CI 同一條）
./scripts/cargo.sh run # 或 ./scripts/cargo.sh build/test/clippy
```

- pre-commit 掛鉤：`git config core.hooksPath .githooks`（新 clone 若沒掛上就沒有 fmt／clippy 保護）。
- MSRV 1.88、edition 2024；`Cargo.lock` 有進版控。
- 決策記錄在 `docs/adr/`，領域詞彙在 `GLOSSARY.md`，開發慣例在 `AGENTS.md` 與 `CODING_STANDARDS.md`。
- 發佈流程：推 `v*` tag 會跑 `.github/workflows/release.yml`，先檢查版本與測試，再產出
  Linux x86_64 的 tar.gz 與 `SHA256SUMS`，建立 **draft** Release 供人工檢查後發佈。

## 授權

MIT，見 [LICENSE](LICENSE)。
