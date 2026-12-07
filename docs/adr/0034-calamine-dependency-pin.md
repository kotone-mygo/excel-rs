# calamine 依賴：pin master 到 0.39.0，換取舊格式公式可信

Status: accepted（決策 #151；實作 #160；退出條件 #161 已於 0.40.0 完成）

> **2026-12-07 更新（#161）：pin 已結束，calamine 換回 crates.io `0.40`。**
> 0.39.0（2026-11-29）確實包含 #776／#779，但它的 cfb 0.16 讀不進 SheetJS
> 產生的 xls（`Malformed FAT`），本 repo 3 個 fixture 的測試直接失敗；0.40.0
> （2026-12-07）的 cfb 0.17 修掉，所以直接跳 0.40，不經 0.39。下列「量測」與
> pin 的理由保留為當時的判斷；現況見 Decisions 第一條與 Consequences。

`calamine` 是唯一讀取 xls／xlsb／ods 的依賴，釘在 0.36.1。0.36.1 有三個已修但
未升的缺陷：≥AA 欄公式參照重建錯（上游 #699，0.37.0）、截斷 `PtgExp` 讓 xls
reader **panic**（#707，0.37.0）、ODS 錯誤格以空字串抵達（#739，只有 0.38.0）。
#146 的研究確認 0.38.0 的使用面 API 不變、870＋15 測試全綠、MSRV 不變，建議升級；
但它把「測試全綠」當成公式可信的證據。#151 的量測推翻這一點：0.38.0 在公式參照
上只修好 xls 同表範圍，其餘錯法不是邊角，而且既有測試看不到。

## 量測：0.38.0 不是公式可信的版本

上游 `v0.38.0`（`a4dba3b`）、`57011cf6`（master）與本 repo 的 0.36.1 三方對照，
外加把 fixture 塞進本 repo 的 loader＋`recalc` 端到端：

| 參照形狀 | 0.36.1 | 0.38.0 | master | 求值影響 |
|---|---|---|---|---|
| 同表格 `A1`／全絕對 `$A$1` | 對 | 對 | 對 | 無 |
| 混合 `$A1`／`A$1` | `$` 錯軸 | 同 | 對 | 當下求值不變；複製／插入位移與存回原文錯 |
| xls 同表範圍 `SUM(A1:B2)` | 欄位垃圾（`-0.0`／`#REF`） | **對** | 對 | 0.38 真正修好的唯一一類 |
| xlsb 同表範圍 | 靜默 `-0.0` | `#REF!` | 對 | 仍壞；從靜默變大聲 |
| xls 跨表格（欄≠A） | `Sheet2!E$2` | 同 | `Sheet2!B2` | **靜默讀錯格** |
| xls 3D 範圍 `SUM(Sheet2!A1:B2)` | 錯表＋錯格 | 同 | 對 | **靜默讀錯表** |
| xlsb 跨表（相對／混合） | 壞欄 | `#REF!` | 對 | 仍壞 |

「測試全綠」失真的兩個原因：

- 既有 fixtures 唯一的跨表參照是 `Sheet2!A1`，正好是 xls `colu << 2` bug 唯一沒
  踩中的欄；`xlsb/issues.xlsb` 的 `=A1>A2` 也只覆蓋同表格（0.36.1 的 transposed
  mapping 把它誤讀成 `>=`，見 Consequences）。
- parser 只在求值檢查位址空間（`resolve_cell`／`resolve_range`），`$BTRM$1` 這類
  越界參照 parse 得過，`dropped_formulas` 永遠是 0，錯公式不會被載入摘要攔下。

上游 #776（xlsb）與 #779（xls）在 2026-11-05 merge、**未發布**；`v0.38.0..57011cf6`
只有 4 個 commit（兩個修正、一個 xlsx clippy 搬家、一個 docs），crate version 仍是
0.38.0。master 在 16 條 xls／14 條 xlsb 上游公式形狀全對，套進本 repo 的 loader
與 `recalc` 後值也等於快取值。0.39.0 到 2026-11-12 沒有發布時間。

## Decisions

- **0.40.0 換回 crates.io（#161，2026-12-07）。** `calamine = "0.40"`，刪掉 git
  dep 與 pin 註解；`Cargo.lock` 只剩 registry source，`cargo tree -i calamine`
  只有一個版本。0.39.0 不是可交付的目標：cfb 0.16 讓 SheetJS 產生的 xls fixture
  （`types.xls`、`sheets33.xls` 與以它改寫的 zero-sheet fixture）全部讀不進來。
  MSRV 隨 cfb 由 1.88 升到 1.89；`publish = false` 不動（ADR-0035）。

- **pin master `57011cf6`，直到 0.39.0 發布（已被上一條取代，保留為歷史）。**
  `Cargo.toml` 用直接 git dependency 釘住 `rev`，**不用** `[patch.crates-io]`
  ——patch 被刪掉時會靜默退回 0.38.0，而那正是最不想要的失敗模式。註解寫明它等於
  0.38.0＋#776／#779、audit 範圍是 `v0.38.0..57011cf6` 的 4 個 commit、以及退出
  條件；不追 master HEAD。退出條件由 #161 追蹤（0.39.0 發布→移除 git
  dep→bump→重跑 checks）。

- **舊格式公式留，不降級。** xls／xlsb 的公式照收，維持 ADR-0028 的 US16–US18，
  不採「0.39 前只讀值＋部分公式未載入 N 格」。理由：載入降級會刪掉使用者的公式、
  轉存 xlsx 時永久失去、狀態列提示會被下一個按鍵蓋掉；ADR-0033 才對同類問題選了
  「保留＋揭露」，同一 repo 不該對舊格式用相反的標準。

- **不新增開檔提示。** pin master 之後 #776／#779 的錯法消失，剩下的舊格式公式
  限制是 pre-existing：xls 的定義名稱不展開（公式保留名稱原文、重算 `#NAME?`）。
  這沒有可偵測的 per-file 訊號，開檔警告只會對每個舊檔響；ADR-0033 已用「開檔
  警告是雜訊」拒絕過一次。使用者可見的限制走文件，位置由 #150 決定。0.39 起
  shared formula 已展開（見 Consequences），原本要給 #150 的那條文案作廢。pin
  本身是維護者資訊，只記在 ADR 與 `Cargo.toml` 註解。

- **ODS 錯誤格維持文字（已被 0.40 取代）。** 0.40.0 的上游 `ods: read error
  cells as error values` 讓 `calcext:value-type="error"` 以 `Data::Error`
  抵達，模型收 `Value::Error`；未知錯誤字面值（例如 fixture 的 `cached`）落回
  `#VALUE!`。

  0.38 時代的取捨保留為歷史：當時 calamine 回 `Data::String("#DIV/0!")`，
  `calcext:value-type="error"` 在 public API 之前就被丟掉，要到 `Value::Error`
  只能比對已知錯誤字串。不還原：型別在上游已消失、存檔時非公式錯誤值本來就寫成
  文字（ADR-0028）、字串比對會誤判真的文字且要面對在地化，而收益只在「開檔到該
  格被重算」之間。ADR-0028 已把 ODS 沒有錯誤型別記成上游缺口；#128 的「錯誤映射」
  驗收項以同一理由結案，不新增 `Data::Error` 的替代品。

- **CARGO_HOME 不可寫時 fallback。** 本環境的 `~/.cargo` 在唯讀掛載上，`CARGO_HOME`
  未設、cache 只有 0.36.1；升任何版本後 `./scripts/check.sh`（pre-commit hook 也
  是它）會在 fetch 階段死。`scripts/env.sh` 偵測 effective `CARGO_HOME`
  （`${CARGO_HOME:-$HOME/.cargo}`）不可寫時改指 `$root/.cargo-home`、建目錄、印一
  行 stderr；`.gitignore` 加 `.cargo-home/`，AGENTS.md 的 Checks 記一筆。位置選
  `$root/.cargo-home` 而不是 `target/cargo-home`：`cargo clean` 不該把 registry
  快取整包帶走。CI 的 `HOME` 可寫，行為不變。

- **越界參照的 parse 行為不改。** `=XFE1`、`$BTRM$1` 解析成功、求值得到 `#REF!`，
  `#REF!` 就是「無效參照」的錯誤值，語義正確。改成 parse 失敗會讓載入路徑丟掉整條
  公式，卻與打字路徑不一致——`Cell::from_input` 不 parse、只存原文。若未來要把
  無效參照變成可見，必須同時處理輸入與載入兩條路徑，那是獨立的一張票。

- **實作範圍**見 #160：依賴與 lock、`scripts/env.sh`、5 個 fixtures（3 個取自
  v0.38.0、2 個取自 master）、5 個測試（AA 欄、截斷 `PtgExp`、ODS 錯誤文字、xls／
  xlsb 的 16＋14 條 formula_references）、fixtures README 與 ADR 過期敘述。

## Considered Options

- **0.38.0 ＋ known issue**：拒絕。known issue 的內容會是「xls 跨表公式會算錯、
  xlsb 範圍公式會變 `#REF!`」，這是多表活頁簿的常態而不是邊角；使用者無法辨識
  哪個檔案踩到，而且錯的公式原文會被寫進另存的 xlsx——轉存正是舊格式的主要用途。
- **留在 0.36.1**：拒絕。xlsb 範圍今天就是靜默 `-0.0`，xls 範圍錯，截斷 `PtgExp`
  會 panic；三個版本裡最糟。
- **0.38.0 ＋ 依形狀丟公式**（xls 含 `!`、xlsb 含 `!` 或 `:` 的公式不載入）：
  拒絕。會丟掉大量合法公式（尤其 xls 同表範圍在 0.38 已正確）、`$` 位移仍錯，
  還多一層 per-format 猜測；比 pin master 更難解釋。
- **等 0.39.0 再升**：拒絕。0.39.0 沒有 ETA，而 0.36.1 的 panic 與範圍錯是現在
  式；等待等於把已知錯誤留在 MVP。
- **`cargo vendor` 或自行 backport**：拒絕。vendor 實測 284 MB／237 個目錄；
  自行 patch 維護成本比釘一個 rev 高，且失去上游 CI 的覆蓋。
- **`[patch.crates-io]`**：拒絕。patch 失效時會靜默退回 0.38.0；直接 git dep 的
  失敗模式是編譯錯誤，比較安全。
- **ODS 錯誤字串還原**：拒絕（見 Decisions）。
- **開檔提示舊格式公式是 best-effort**：拒絕（見 Decisions）。
- **parse 時拒絕越界參照**：這次不做（見 Decisions）。

## Consequences

- **行為變更**（升級帶來，非本決策另加）：ODS 錯誤格從空白變成 `Value::Error`
  （0.40）；xlsb 有日期格式的整數 RK 格從 `Data::Int` 變成 `Data::DateTime`
  （映射成 `Value::Date`）；xlsx 非法布林從「讀成 true」變成該表留空；截斷
  `PtgExp` 不再 panic 而是 per-cell `Err`（該格退回值並計入
  `dropped_formulas`）；畸形 CFB／xlsb 記錄從 panic 變成 `Err`。
- **依賴圖**：calamine 回到 crates.io（0.40.0，lock 釘版）；`cfb` 0.17、
  `quick-xml` 0.42、calamine 的 `zip` 9.5.1 在 graph，repo 自己的
  dev-dependency `zip` 8 並存。不必再抓 GitHub 的 git source；離線建置只靠
  `CARGO_HOME` 的 registry 快取。MSRV 1.89（cfb 的要求）。
- **shared formula 已展開（0.39 起）**：xls／xlsb 被填滿的格現在都有逐格公式原文
  （上游 0.39 的 #788／#712 replay）。用上游 Excel-authored fixture 手動量測
  （未進測試）：xls 1602 條、xlsb 604 條公式，`dropped_formulas = 0`。README 的
  舊限制已移除，ADR-0028 US19 的敘述同步更新。
- **xlsb 的比較運算子回到正確符號（0.39 起）**：fixture 的 token 是 PtgGt（`0x0D`，
  MS-XLSB 的 `>`），0.36.1 的 transposed mapping 把它讀成 `>=`；測試期望已改成
  `=A1>A2`，fixture 不動。
- **殘留限制**（都不是本次新增）：xls 的定義名稱不展開——公式保留名稱原文、
  重算 `#NAME?`。上游的 formula 文字向來保留名稱（0.36.1 與 0.40 的 PtgName
  都輸出名稱；上游 `test_xls_formula` 對 `issues.xls` 期望 `B1+OneRange`），
  README 舊的「翻成絕對位址」與實際不符。其餘：越界參照 parse 後求值成
  `#REF!`；非公式錯誤值存檔變文字（ADR-0028）；可解析但未支援的函數在重算時
  揭露（ADR-0033）。
- **測試面**：既有 16 個 xls／xlsb／ods fixtures 在 0.36.1、0.38.0、master 三版
  輸出完全相同，不能當作公式正確性的證據；新增的 `formula_references` 斷言才是。
  fixtures README 的「≥Z 不要斷言」警告要刪，因為它描述的是 0.36.1 的行為。
- **詞彙表**：新增「舊格式」（xls／xlsb 家族）與「共用公式」，與 ADR-0028 的
  「支援格式／唯讀格式」並列；「公式」「參照」不變。
- **#150**：shared formula 的 known issue 已不需要（0.39 起展開）；calamine pin 與
  退出條件不進使用者文件。
- **可逆性**：換回 crates.io 是一個 commit（`Cargo.toml`＋lock），沒有資料或介面
  遷移；#161 已完成。

## 非範圍

shared formula 的自行展開（0.39 起上游已展開，本專案不補做）；輸入時的參照驗證
（`Cell::from_input` 仍不 parse）；越界參照的可見化；`src/xls.rs` 的
`worksheet_formula(...).unwrap_or_default()` 靜默丟公式（失敗時不知道丟了幾條，
需要新摘要欄位或整表失敗，等實際案例再開票）；xls／ods 串流化與單表容忍
（ADR-0028 既有）。

## 後續

- #160 calamine pin master：fixtures、公式回歸測試與 CARGO_HOME（已完成）
- #161 calamine 移除 master pin：換回 crates.io 0.40.0（已完成）
- #150 「發佈門檻與 known issues」：收定義名稱文案與位置
