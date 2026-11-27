# excel-rs

Terminal spreadsheet with Vim-style control — a single binary that opens workbooks and writes xlsx and csv.

終端機 TUI 試算表：Vim 風格操作、單一 binary；可開啟 11 種支援格式，`.xlsx` 與 `.csv` 能存回。

## 安裝

### 方式一：下載 Release 附件（Linux x86_64，WSL 適用）

`v0.1.0` 之後的版本會在 GitHub Release 附上
`excel-rs-v<版本>-x86_64-unknown-linux-gnu.tar.gz` 與 `SHA256SUMS`：

```sh
sha256sum -c SHA256SUMS
tar -xzf excel-rs-v0.1.0-x86_64-unknown-linux-gnu.tar.gz
install -m 755 excel-rs-v0.1.0-x86_64-unknown-linux-gnu/excel-rs ~/.local/bin/
```

### 方式二：從原始碼建置

需求：Rust 1.88 以上（edition 2024）。

```sh
git clone https://github.com/kotone-mygo/excel-rs.git
cd excel-rs
./scripts/cargo.sh build --release
./target/release/excel-rs
```

- 第一次建置需要網路：calamine 目前是 git pin（見 ADR-0034），會從 GitHub 抓指定 revision。
  之後 `./scripts/cargo.sh build --release --locked` 可重現同一份相依；相依已在快取時可再加
  `--offline` 離線重建。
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
| `i` / `a` / `s`（Vim 關閉時 `Enter`） | 進入編輯：文首／文尾／清空 |
| `Esc` / `Ctrl-C` | `Esc` 結束編輯並保留內容；`Ctrl-C` 取消輸入，Normal 下離開程式 |
| `:w` | 存檔；`:w <檔名>.xlsx`／`:w <檔名>.csv` 另存 |
| `:e <檔名>` / `:new` | 換檔案／換空白簿（未存檔會擋，`!` 強制） |
| `:q` / `:q!` / `:wq` | 離開／不存檔離開／存檔離開 |
| `:bg <色名\|#RRGGBB\|none>` | 把選取（或游標格）塗上填色／清除；裸 `:bg` 查游標格填色 |
| `:fg <色名\|#RRGGBB\|none>` | 把選取（或游標格）設上字色／回自動；裸 `:fg` 查游標格字色 |
| `:align <left\|center\|right\|none>` | 把選取（或游標格）設上水平對齊／回預設；裸 `:align` 查游標格對齊 |
| `/` 然後 `n` / `N`；`Esc` | 搜尋，下一個／上一個命中；`Esc` 清除命中高亮（查詢保留，`n`／`N` 仍可走訪） |
| `u` / `Ctrl-R` | 復原／重做 |
| `?` 或 `:help` | **完整按鍵表**（八群）；`q` 或 `Esc` 關閉 |
| `F1` | 公式速查（支援的函數與錯誤說明） |

`?` 與 `:help` 開同一個完整按鍵表，README 不重複；窄窗用 `h`／`l` 橫向查看被截斷的說明，`gg`／`G` 跳首尾。

## 支援格式

可開啟 11 種副檔名，副檔名分派見 ADR-0028：

```
.xlsx .xlsm .xltx .xltm .xlam .xls .xlt .xla .xlsb .ods .csv
```

- **`.xlsx` 與 `.csv` 能存回**；其餘九種格式唯讀，`:w` 會被拒絕（「只有 .xlsx 與 .csv 能存」）。
  開檔時只有唯讀格式會提示「唯讀格式，存檔請用 :w <檔名>.xlsx」。
- **CSV 寫回只寫作用中工作表的值**：公式寫當下算出的值（不是公式原文）、錯誤值寫顯示文字、
  日期寫 `YYYY-MM-DD`、布林寫 `TRUE`／`FALSE`。寫出時沿用來源檔的編碼、BOM 與換行
  （新檔是 UTF-8 無 BOM、LF）；`:w ++enc=<編碼> [路徑]` 可指定編碼（只作用於 CSV）。
  有公式、多張工作表、合併區域、填色、字色或對齊時，第一次 `:w` 會先警告；完整限制見下方〈已知限制〉。

> **xlsx 存檔會重建檔案**：只保留工作表名與順序、每格公式原文、值、填色、字色與水平對齊，以及 xlsx／xls 來源的合併儲存格（該表合併讀取失敗時不保留，存檔前會另行警告）；其他樣式、圖表等不保留。第一次 `:w` 會提示；完整清單見下方〈已知限制〉。

- CSV 開啟後是一張工作表的活頁簿；分隔符固定逗號。引號只在欄位開頭才有意義
  （中段的 `"` 視為字面、`""` 還原成一個 `"`），引號內的換行屬於欄位內容。
- 沒有的副檔名會當成 OOXML 嘗試。

## 自動暫存與當機還原

- 有存檔目標且未存檔的文件，每 **60 秒**在檔案旁寫一份 `.<原名>.autosave.xlsx`
  （例：`report.xlsx` → `.report.autosave.xlsx`）；寫入是原子的（先寫 `.tmp` 再改名）。
  CSV 文件也一樣：暫存檔一律是 xlsx（CSV 存不了公式）。
- 開檔時若發現它的暫存檔不比主檔舊（mtime 相同也算；主檔不存在同樣算），
  會進入當機還原的提示，三個選擇：
  - `r`：取回暫存檔的內容（之後用 `:w` 存回主檔）
  - `d`：丟棄暫存檔
  - `s`：另存新檔，預填 `<原名>.recovered.xlsx`（已存在則 `-1`、`-2`…）
- `:w` 成功或正常離開時會清掉暫存檔；當機留下的暫存檔就是下次開檔的救援來源。
- 自動暫存與存檔都是 **同步** 寫入：大檔案會停頓（見已知限制）。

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

- **只有 `.xlsx` 與 `.csv` 能存**；xls／xlsb／ods 等 9 種格式唯讀。
- **xlsx 存檔是全新寫出**：只保留工作表名與順序、每格公式原文、值、填色、字色與水平對齊，以及 xlsx／xls 來源的合併儲存格（該表合併讀取失敗時不保留，存檔前會另行警告）；日期的數字格式與自動換行跟著樣式一起寫，其他樣式（粗體、斜體、框線等）、數字格式、隱藏列欄／工作表、作用中工作表、圖表、樞紐、註解、條件格式、定義名稱都不保留。第一次 `:w` 會提示。
- **xlsb／ods 的合併不會讀取**：這兩種來源的合併區域不顯示、存回 xlsx 會遺失；xlsx／xls 來源會保留（該表合併讀取失敗時除外）。CSV 沒有合併，存成 CSV 會失去合併（會先警告）。
- **合併區域全簿合計上限 100,000 格**：超過上限的既有合併載入時不套用（格子照常載入），新建超過會被拒絕；整欄合併（1,048,576 格）因此不支援。
- **合併讀取降級會揭露**：合併 XML 壞掉，或區域無效、反向、單格、出界、重疊、單筆／全簿面積超過上限時，開檔不失敗——值照常載入、該合併不套用，狀態列以「合併讀取失敗 N 張表」「無效合併 N 筆」「重疊合併 N 筆」「合併面積超過上限 N 筆」「合併總面積超過上限，略過 N 筆」「合併覆蓋格值丟棄 N 格」揭露。重疊保留檔案順序中先出現的區域；被跳過的合併不會清掉其格子值。
- **合併區域不可被結構操作切開**：插入／刪除列欄若穿過合併區域會拒絕；先取消合併再改。
- **填色只讀 xlsx 來源的純色填滿**：圖樣（含 `gray125`）與漸層不讀，不近似成一個顏色；空白但有填色的格也會讀入。
- **字色只讀 xlsx 的明確字色**：xls／xlsb／ods 讀不到字色，存回 xlsx 會遺失（xlsx 存檔前的揭露會明說）；CSV 不寫字色，只有字色的格不會撐開 CSV 的列或欄。與 xlsx 預設字色相同的顏色視為未設定，不匯入。
- **填色與字色寫出時一律轉成明確 RGB**：不保留來源的主題色／索引色連結；同一個顏色在 Excel 裡不再是「主題色」。
- **對齊只做水平三值、只讀 xlsx**：靠左／置中／靠右存回明確的 `horizontal`，xls／xlsb／ods 讀不到對齊；Excel 的 justify／distributed／fill／centerContinuous 讀成未設定，存回會失去（xlsx 存檔前的揭露會明說）。未設定與明設靠左在畫面上相同、在檔案裡不同。數字不套用 Excel general 的「數字靠右」預設，一律靠左。CSV 不寫對齊，只有對齊的格不會撐開 CSV 的列或欄。
- **對齊的溢出往對齊那一側走**：靠右的長文字往左借空欄、置中兩側借，撞到有內容的鄰格就從那一側裁掉、不位移；來源捲出視窗右緣時仍會顯示可見的字首段。
- **Insert 時的編輯窗格**：靠右的格以格的右緣為錨、往左鋪到同一段的可見左緣，文字依那段寬度折行且每行靠右（與 Excel 的編輯狀態一致）；置中的格與範圍編輯仍以格寬排版；未設定與明設靠左維持原本的窗格。游標貼在格的右緣時借用右鄰一欄，借不到（格在段尾）時行內保留一欄，文字因此比確認後少一欄；編輯中的折行與確認後也可能差一行。
- **開檔多一趟掃描**：xlsx 來源每張表多一次 sheet XML 掃描讀樣式，大檔開檔較慢；空白樣式格的 bbox 掃描每表上限 1,000,000 格，超過就停止並在狀態列揭露「樣式範圍過大，略過 N 張表」。樣式讀取失敗則揭露「樣式讀取失敗 N 張表」，值照常載入。
- **填色與字色要 24-bit 色終端機才看得出原色**：不支援的終端機由繪製層降級配色；有填色或字色的格以游標反白、選取與搜尋命中下線加粗提示，不蓋掉填色或字色；無樣式的格仍是游標藍底、選取黃底黑字、命中綠底白字。
- **不渲染活頁簿的預設字色**：只有逐格明設的字色會畫出來，其餘用終端預設前景；深色主題、白字預設的檔案，一般文字會用終端預設色。
- **剪貼簿不搬合併結構**：`y`／`d` 只搬值，`d` 清值但保留合併；貼上目標含覆蓋格會拒絕。
- **填滿只支援單欄向下與單列向右**：以選取前端的一或兩格為種子，只填數字、日期與公式（文字、布林請用 `y`／`p` 複製）；反向、二維、文字尾數與等比未支援，選取碰到合併或日期超出可表示範圍時整區拒絕。
- **CSV 寫回只留值**：公式變成值、錯誤值變成顯示文字、多表只寫作用中工作表、工作表名重開後變成檔名；填色、字色與水平對齊不寫。看起來像數字或布林的字串（例如文字 `42`）重開後會分類成數字／布林，欄位周邊空白會被 trim；這些是 CSV 沒有型別與結構的結果。
- **新檔 CSV 是 UTF-8 無 BOM**：繁中 Excel 直接雙擊可能亂碼；逃生口是 `:w ++enc=big5` 或改用 Excel 的匯入。Big5 遇到無法表示的字元時 `:w` 會拒絕並指出編碼與格位址（可 `:w ++enc=utf-8` 另存）。
- **欄寬與列高是檢視狀態**，永不寫入檔案；重新開啟回到預設。
- **凍結窗格（`:freeze`／`:freeze off`）是檢視狀態**：每張工作表各自記住、可 `u` 還原，但不讀寫 Excel 的凍結窗格（檔案裡設定的看不到，這裡設定的也存不回），重開檔案消失；分割線會切開合併區域時 `:freeze` 拒絕，已凍結時 `:merge` 也不能造出跨線的區域。
- **書籤（`m{a-z}`／`:mark`）是檢視狀態**：不寫入檔案，重開檔案消失，`:e`／`:new` 換文件時清空；它不影響未存檔變更，也不進 undo。結構操作（插列／刪列、刪表等）被 undo 後，內容回捲了但書籤不會跟著回捲：可能停在偏移的位置，或已被刪除而不回來。
- **xls／ods 一次解析整本**：單表損壞會讓整個開檔失敗；檔案宣告的範圍很大時，最壞 xls 約 0.5–1 GB、ods 約 3 GB 記憶體。
- **非公式錯誤值存回 xlsx 會變成文字**（公式錯誤可往返）；存回 CSV 時所有錯誤值都是文字。
- **巨集不執行**：`.xlsm`／`.xltm`／`.xlam` 只讀內容，不跑 VBA。
- **公式只內建 16 個函數**；其餘函數保留原文、重算顯示 `#NAME?`，
  存檔時要求開啟端全量重算（ADR-0033）。完整清單按 `F1`（公式速查）。
- **xls／xlsb 的共用公式（shared formula）不展開**：錨點格保留公式原文，
  其餘被填滿的格只有值（ADR-0028）。
- xls 的定義名會被翻成絕對位址；ODS 的錯誤格讀成文字。
- **密碼保護的檔案明確拒絕開啟**。
- 自動暫存與存檔都是同步寫入，大檔案會停頓；同一檔案開多個實例時最後寫入者贏。
- **未命名文件不自動暫存**（沒有存檔目標就沒有檔案身分）。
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
- 發佈 runbook（版本守門、artifact 驗證、draft→publish、24 小時回歸）：[docs/release.md](docs/release.md)。

## 授權

MIT，見 [LICENSE](LICENSE)。
