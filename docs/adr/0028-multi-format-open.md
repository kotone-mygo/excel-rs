# 多格式開啟：副檔名分派、唯讀邊界與公式政策

Status: accepted（實作見 #124–#128；#129 收尾；實作位置與測試接縫由 ADR-0029 修訂；
分派表的住處由 ADR-0055 修訂，2026-11-24）

在 #123 之前，只有 `.csv` 是例外：其餘副檔名一律丟給 xlsx reader。使用者的
活頁簿很少剛好是 `.xlsx`——同事寄來的 `.xls`、財務用 Excel 存的 `.xlsb`、
LibreOffice 或 Google Sheets 匯出的 `.ods`、含巨集的 `.xlsm`——打開只得到
「不是有效的 xlsx」，只能先離開 TUI、用外部工具轉檔。存檔規則也沒有線：
`.txt`、`.dat` 可以寫出 xlsx 位元組，`.csv` 卻被擋。

這個 spec 把三件事收斂成一條可預測的規則：**副檔名決定 reader**、**只有
`.xlsx` 是存檔目標**、**公式先正規化再過 parser，進不了模型的退回只有值並
計數**。CSV 從「唯一例外」變成「自寫 reader 的普通格式」；未知副檔名維持
「當 OOXML 試」，不引入內容嗅探。

## Decisions

- **副檔名 → reader（不分大小寫）**：`Format::from_path` 以
  `eq_ignore_ascii_case` 判副檔名，`io::load_workbook_with_summary` 依此
  分派。`.xltx`／`.xltm` 不在 calamine 的自動對照表，但內容是合法 OOXML
  套件，我們的對照表直接收它們。

  | 副檔名 | reader | 實作 |
  |---|---|---|
  | `.xlsx` `.xlsm` `.xltx` `.xltm` `.xlam` | 既有 xlsx 串流 reader（ADR-0025） | `io::load_xlsx_workbook` |
  | `.xls` `.xlt` `.xla` | calamine `Xls` dense range ＋ formula range | `xls::load_xls_workbook` |
  | `.xlsb` | calamine `Xlsb` 兩趟串流 cells reader | `xlsb::load_xlsb_workbook` |
  | `.ods` | calamine `Ods` dense range ＋ formula range，公式正規化 | `ods::load_ods_workbook` |
  | `.csv` | 自寫 CSV reader（ADR-0020／ADR-0026） | `io::load_csv_workbook` |
  | 其他／無副檔名 | 當 OOXML 試（既有行為） | `io::load_xlsx_workbook` |

  分派前先讀檔首 8 bytes 判容器（ZIP／OLE／文字）：與副檔名預期矛盾只是
  reader 失敗後的備援選擇器，不是硬閘門；reader 回密碼保護時一律說密碼，
  其餘失敗才升成「副檔名與內容不符」（#125）。未知副檔名沒有預期容器，不
  比對、直接當 OOXML 試；內容不是活頁簿就報通用錯誤（US7、US8）。

- **唯讀邊界只有一條**：`Format::is_save_target(path)` 只認 `.xlsx`（不分
  大小寫）；`app::save_to`（`:w`／`:wq`）、`app::new_document`（`:new`）、
  `cli::resolve_file`（啟動位置參數）與說明文字全部共用它。使用者原因只有
  一個常數 `SAVE_TARGET_REASON`＝`只有 .xlsx 能存`。讀取成功後存檔目標仍是
  原路徑（標題列、`已開啟 <path>` 照實顯示），但寫出必須另給 `.xlsx`；
  只有寫出成功才更新存檔目標（ADR-0020）。`Format::is_read_only` 只保留給
  開啟提示，不是存檔權限。行為變更：`.txt`／`.dat`／無副檔名不再是合法存檔
  目標；`:new data.xls` 與啟動時缺檔的 `data.xls`／`notes.txt` 在寫檔前就
  拒絕（US12、US23–US26）。

- **開啟提示**：`已開啟 <path>`；唯讀格式追加
  `（唯讀格式，存檔請用 :w <檔名>.xlsx）`。CSV 截斷、`部分公式未載入 N 格`
  與唯讀提示收在同一組括號、以 `；` 分隔，由 `app::opened_status` 一處組裝。
  CSV 因此也多一段唯讀提示——這是刻意的行為變更（US11、US28）。

- **公式政策**：非 xlsx 的公式先正規化再交給 `io::load_formula_cell` 這道
  唯一守門。xls／xlsb 的 calamine 原文是不帶 `=` 的 A1 語法，補 `=` 後
  parse；ODS 先做最小 ODF 正規化：去 `of:` 命名空間前綴、`[.A1]`→`A1`、
  `[.A1:.B2]`→`A1:B2`、`[表.A1]`→`'表'!A1`、`;`／`|`→`,`（字串常值內的
  字元不動）。空公式或正規化失敗 → 只有值；parse 失敗 → 只有值並把
  `summary.dropped_formulas` 加一，狀態列揭露 `部分公式未載入 N 格`；parse
  成功才建 `Cell { formula: Some(..), value }`，快取值照留。模型不變式是
  「有 `Formula` 就能算」，但目前守門只驗 parse，未知函數的漏洞見
  Consequences（US16–US18）。開檔不重算，重算只發生在提交接縫；xls／xlsb
  的 shared formula 自 calamine 0.39 起會展開成逐格原文（#161），本專案仍不
  自行補做（US19）——0.36.1 時代「錨點保留真公式、被填滿的依賴格是值」已不
  適用。

- **錯誤分級三級**：密碼保護 → `檔案有密碼保護，無法開啟`；檔首容器與副檔名
  預期不符 → `內容不是 <格式>（副檔名與內容不符？）`；其餘 → 通用
  `不是有效的活頁簿`。calamine 細節只進 log，不上狀態列（沿用 ADR-0019／
  ADR-0020）。加密的 OOXML 本身就是 OLE 容器，所以 reader 先跑、密碼優先，
  才不會把每個加密檔誤報成副檔名不符（US9、US10）。

- **記憶體取捨（dense 格式）**：xlsb 是效能契約——兩趟 `next_cell`／
  `next_formula` 串流、以絕對位址 join，xlsb 路徑不呼叫 `worksheet_range`，
  記憶體與已用格數成正比；稀疏 fixture（bounding box 10,000×702、只有三格）
  證明不會配置中間矩形（US29）。xls 與 ods 沒有串流 API：BIFF 封頂
  65,536×256，dense `Range` 最壞約 0.5–1 GB 峰值；ODS 受 calamine 的
  100,000,000 格上限保護，最壞約 3 GB。這兩個成本接受並揭露，**不新增預檢
  守門**；畸形檔可以用極小內容觸發，因為成本看 bounding box、不看內容
  （US30）。

- **測試接縫沿用三個，不新增**：(1) `io` 模組的 loader 單元測試——分派
  （含大小寫、未知副檔名 fallback）、值與日期映射、公式正規化與丟棄、錯誤
  分級、表序／`MAX_SHEETS`／單表容忍；(2) `Harness` 行為測試——開啟 fixture
  後的 grid／公式欄／狀態列、`:w` 非 `.xlsx` 被拒、另存 xlsx 後未存檔變更
  清除、`:new` 與換文件語義；(3) `tests/cli.rs` 程序邊界——缺檔的非 xlsx
  以非零結束、stderr 說明、不進 TUI。fixture 是測試輸入：二進位檔提交在
  `tests/fixtures/`，xlsx 照舊測試時用寫入器現做，ODS 邊界用 dev-dependency
  `zip` 合成；CI 不裝 Node／npm／任何產生器，來源、指令、版本與 sha256 記在
  `tests/fixtures/README.md`。xlsb 的串流形狀以 code review 與 fixture 行為
  確認，不做 RSS 量測。改動終端繪製的驗收另見「實機驗證」。

- **說明文字**：`-h`（`cli::HELP`）與 `:help` 都列出全部 11 個副檔名
  （`xlsx/xlsm/xltx/xltm/xlam/xls/xlt/xla/xlsb/ods/csv`）並說
  「只有 .xlsx 能存」。`:help` 是一行狀態列（只截斷、不換行），所以清單
  以緊湊形式放在訊息開頭：`xlsx/…/csv；只有 .xlsx 能存 | …`，100 欄終端
  的前段就看得到清單與存檔規則，完整說明仍住 `-h`（US27）。README 目前
  沒有使用說明，沒有另一份要同步的文字。

## Considered Options

- **用內容嗅探選 reader**：拒絕。同一份檔案會因內容不同而有不同解讀，錯判
  是靜默的；副檔名是一條可預測的規則（ADR-0020 已拒絕過一次）。未知副檔名
  的「當 OOXML 試」是既有相容行為，不是嗅探。
- **`calamine::open_workbook_auto`**：拒絕。它按內容選 reader，回傳統一的
  `calamine::Error`，不認識 `.xltx`／`.xltm`／`.xlam`，也沒有 CSV；而且我們
  的密碼／容器不符分級需要「副檔名預期」這個資訊，自動分派給不了。
- **自寫 zip／XML 的 ODS reader**：拒絕。要重做命名空間、重複格、日期／
  時間語意與公式方言，等於第二個 calamine；`zip` 目前只是 dev-dependency，
  也不該為了 ODS 變成執行期依賴。
- **展開 xls／xlsb 的 shared formula**：拒絕。calamine 0.36.1 忽略 `PtgExp`
  且沒有公開錨點與共享範圍，要展開就得自己解 BIFF token stream；本輪如實
  呈現「錨點有公式、依賴格是值」，並把限制寫進文件。
- **把 xls／ods 改成串流**：拒絕。calamine 對這兩種只有 dense `Range`；
  自寫 reader 是獨立的大票（且要重做日期、布林、錯誤與公式 token），本輪
  選擇接受 dense 最壞成本並揭露。
- **開檔前做記憶體預檢或上限守門**：拒絕。沒有不解析就能可靠判斷
  bounding box 的方法；預檢等於把極端檔擋掉而不是讀懂，ADR-0025 對 xlsx
  已經拒絕過同一條路。真的咬人再另開守門票。
- **維持只有 xlsx 能開**：拒絕。這就是 #123 要解決的問題；`.xls`／`.xlsb`／
  `.ods` 使用者只能先離開 TUI 轉檔。

## Consequences

- 實測 calamine 0.36.1 的四個限制，這一輪選擇繞開或揭露，不是假裝沒有：
  - xls／xlsb 公式中 ≥ Z 欄的參照會被重建錯（`AA1` 變成 `UTM1`），是靜默
    的資料錯誤；上游 0.37.0 修（PR #699）。
  - 截斷的 `PtgExp` 會讓 xls reader **panic**（不是 `Err`），現有錯誤分級
    攔不住；上游 0.37.0 修（PR #707）。
  - ODS 錯誤格以空字串抵達，calamine 0.36.1 根本不產生 `Data::Error`；
    0.38.0 起改回顯示文字（PR #739）。因此 ODS 沒有錯誤型別可映射，這是
    上游缺口不是本 loader 的遺漏。
  - `Xls` 與 `Ods` 在 `new()` 就整本解析，所以逐表容忍（單表損壞留空表、
    開檔不失敗）只涵蓋 xlsx／xlsb；xls／ods 的單表損壞會讓整個開檔失敗。
- **升級 calamine 是具名的 follow-up，不是遺漏**：0.37 修掉欄位 Z 與
  `PtgExp` panic，0.38 再修 ODS 錯誤格。本環境的 cargo registry 是唯讀
  掛載，只有 0.36.1 的原始碼快取，0.37／0.38 無法下載，所以這一輪不能
  升級；registry 可寫後應另開票升級並補上對應 fixture（例如上游的
  `ptgexp-truncated-operand.xls`）。
- 可解析但引擎未支援的函數（`CONCATENATE`、`ISERROR`、`User(...)`）會進
  模型，求值時得到 `#NAME?`；目前守門是 parse-only，與 xlsx 路徑相同。
  「有 Formula 就一定能算」的完整白名單是後續票，本輪只保證可解析。
- 非公式的 `Value::Error` 存檔時寫成顯示文字（rust_xlsxwriter 沒有錯誤格
  API），所以轉存後那個格的型別是文字；公式錯誤則以 `t="e"` 寫出、可往返。
  US14 的「錯誤值維持型別」只在公式格成立。
- 記憶體風險明列：xls 最壞 65,536×256 格、約 0.5–1 GB 峰值；ods 最壞
  100,000,000 格、約 3 GB。成本看 bounding box，畸形檔可用極小內容觸發；
  本輪接受、揭露、不擋，xlsb 則永遠走串流。若真的咬人，下一步是守門票而
  不是默默改回 dense。
- 行為變更：`.txt`／`.dat`／無副檔名不再是存檔目標；CSV 開啟訊息多一段
  唯讀提示；未知副檔名仍當 OOXML 試（US7 不回歸）。
- 巨集不執行：`.xlsm`／`.xltm`／`.xlam` 只讀 OOXML 內容，不執行 VBA。
- 隱藏工作表照舊載入（calamine 的 `sheet_names` 含隱藏表）；autosave 於 #152
  接線後仍是 xlsx，不受來源格式影響（US33、US34）。
- 說明文字分工：`-h` 與 `:help` 都列 11 個副檔名並說「只有 .xlsx 能存」；
  `:help` 是單行狀態列，清單與規則放訊息開頭（100 欄可見），其餘命令接在
  後面，狀態列只截斷、不換行。
- 詞彙表 **支援格式**、**唯讀格式**、**開啟**、**存檔目標** 與實作一致
  （#124 已改寫，#129 終檢）；本 ADR 是 `docs/adr/` 第一支以多格式開啟為
  主題的決策。
- 測試：三個接縫加上 `scripts/pty_cases/multi_format_open.py` 的實機驗收；
  fixtures 提交、CI 不裝任何產生器。

## 實機驗證

2026-11-06 以 tmux（120×90、`xterm-256color`、`HOME`／`XDG_CONFIG_HOME`／
`XDG_DATA_HOME` 指向臨時目錄）跑 debug build，以位置參數開啟提交的
`tests/fixtures/xls/types.xls`：

- 狀態列：`已開啟 tests/fixtures/xls/types.xls（唯讀格式，存檔請用 :w <檔名>.xlsx）`。
- grid 的 B1 顯示 `42`（fixture 的已知數值）。
- `:w tests/fixtures/xls/types.xls` 被拒，狀態列 `只有 .xlsx 能存`；`:q!`
  可離開。
- 案例：`scripts/pty_cases/multi_format_open.py`
  （`./scripts/pty_accept.py scripts/pty_cases/multi_format_open.py --size 120x90
  --args tests/fixtures/xls/types.xls`；開啟路徑由 `--args` 帶入）。

## 後續（#135）

2026-11-10：#135 之後，共用 `Format::is_save_target` 的入口是 `app::save_to`（`:w`）、
`admission::admit`（`Intent::New`）與 `admission::admit_startup`（啟動缺檔）；
`app::new_document` 與 `cli::resolve_file` 已刪除。白名單決策不變，本段只更新實作名。
原決策保留為歷史記錄。

## 後續（#147）

2026-11-11：#147 撤回本 ADR 的「模型不變式是『有 Formula 就能算』」——載入不再往
「算不出來就不進模型」的方向走，改為保留公式、在重算當下揭露（ADR-0033）。「完整
白名單是後續票」由 ADR-0033 承接為重算揭露、文案與擴充三張票（#157、#158、#159）；
本 ADR 其餘決策（副檔名分派、唯讀邊界、非 xlsx 的 parse 守門、xlsx 的不解析例外）
不變。原決策保留為歷史記錄。

## 後續（#151）

2026-11-12：calamine 升級的決策由 ADR-0034 承接，本 ADR 的三處敘述已過期：

- 「本環境的 cargo registry 是唯讀掛載…0.37／0.38 無法下載，所以這一輪不能
  升級」——預設 `CARGO_HOME` 唯讀屬實，但 `scripts/env.sh` 現在會在不可寫時
  fallback 到 repo 的 `.cargo-home`，0.37／0.38 可取得。
- 「升級 calamine 是具名的 follow-up，不是遺漏」——已升；且因為 0.38.0 未含
  #776／#779，改 pin master `57011cf6` 到 0.39.0（ADR-0034）。0.39.0 的 cfb
  0.16 讀不進 xls，2026-12-07 直接換回 crates.io 0.40.0（#161）。
- 同段「≥ Z 欄」應為「≥ AA 欄」（0.37.0 修）；ODS 錯誤格在 0.40.0 起是
  `Value::Error`（#161）。

原決策保留為歷史記錄；副檔名分派、唯讀邊界、非 xlsx 的 parse 守門與 xlsx 的
不解析例外都不變。fixtures、公式回歸測試與 `CARGO_HOME` fallback 的實作見
#160。

## 後續（ADR-0037）

2026-11-13：本 ADR 的「唯讀邊界只有一條」由 ADR-0037（CSV 寫回，實作 #166）
修訂。存檔判定從「只有 `.xlsx`」改成「有 writer 的格式」（`.xlsx` 與 `.csv`）；
`:w`／`:new`／啟動缺檔都依目標副檔名選 writer，`SAVE_TARGET_REASON` 改成
`只有 .xlsx 與 .csv 能存`，CSV 的開啟提示不再出現唯讀提示。副檔名分派、
非 xlsx 的 parse 守門、其餘九種格式仍唯讀這三件事不變；上文「只有 .xlsx 能存」
與「CSV 因此也多一段唯讀提示」兩處已過期。原決策保留為歷史記錄。
