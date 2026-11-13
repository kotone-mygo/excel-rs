# CSV 檔案編碼：明確指定、UTF-8 失敗後的偵測與防呆

Status: accepted（設計定案；實作見 #137；修訂 ADR-0020 的「只讀 UTF-8／不做 Big5 自動退回」）

Excel 的 CSV 不是一種編碼：繁中版「CSV（逗號分隔）」是 Big5（CP950）、簡中是
GBK（CP936）、日文是 Shift_JIS（CP932）、韓文是 EUC-KR（CP949）、西歐是
Windows-1252。ADR-0020 只讀 UTF-8，錯誤訊息請使用者另存「CSV UTF-8」；理由寫
得很清楚：**Big5 解碼幾乎不會失敗，猜錯是靜默亂碼，比明確錯誤更難救**。但那只
回答了「要不要自動退回」，沒有回答「使用者要怎麼正確地開」。沒有指定編碼的入口，
使用者連正確解讀都做不到；而把選擇權交給使用者之後，才有空間在「沒有指定」時
做一次可揭露、可覆寫的判定。

本 ADR 把**檔案編碼**定為 CSV 開啟的讀取參數：**明確指定優先**；沒有指定時先試
UTF-8，**解不開才**做編碼偵測，結果在狀態列揭露為「自動偵測」；解不開就是硬錯誤，
不做有損替換。編碼不是文件狀態、不進檔案、不影響存檔。這是對 ADR-0020 的刻意
修訂，不是補充。

三個環境事實決定了實作形狀：

- `encoding_rs` 0.8.42 已由 calamine／quick-xml／codepage 帶進 `Cargo.lock`、
  原始碼也在 registry 快取；升成直接依賴是 `Cargo.toml` +1 行、零新套件。要用
  `cargo add --offline`（或釘 `=0.8.42`）：沒加 `--offline` 會解析到快取沒有的
  0.8.44，之後下載不進來。
- `~/.cargo` 是唯讀掛載（網路通、但無法寫入快取），**裝不了** `chardetng` 等
  偵測 crate；偵測只能自己寫。
- 8-bit CJK 編碼的 trail byte 不會撞到 ASCII 的 `,`／`"`／CR／LF，所以可以在
  「按位元組切列／欄」之後逐欄解碼；UTF-16 不行（換行 byte 落在 code unit 內），
  要先解碼再剖析，因此不在本輪。

## Decisions

- **編碼是讀取參數**：新增 `src/encoding.rs` 的 `FileEncoding`（`Utf8`、`Big5`、
  `Gbk`、`Gb18030`、`ShiftJis`、`EucKr`、`Windows1252`）與
  `EncodingChoice::{Auto, Explicit(FileEncoding)}`。它不進 `admission`（`Intent`／
  `Admitted`／`Refusal` 維持 path-only，CODING_STANDARDS），不是文件狀態、不寫進
  檔案內容、不影響另存 xlsx；`Loaded` 帶 `encoding: Option<EncodingOutcome>`（`EncodingOutcome`
  ＝實際使用的 `encoding` ＋ `origin`：`Explicit` 或 `Detected`）只是讓狀態列說得出
  「這次怎麼解的」。

- **支援清單與名稱**：canonical label 為 `utf-8`、`big5`、`gbk`、`gb18030`、
  `shift_jis`、`euc-kr`、`windows-1252`；別名 `cp950`／`ms950` → `big5`、
  `gb2312`／`cp936` → `gbk`、`sjis`／`cp932`／`windows-31j`／`ms932` →
  `shift_jis`、`cp949`／`ksc5601` → `euc-kr`、`cp1252`／`latin1`／`iso-8859-1` →
  `windows-1252`。名稱不分大小寫，`-` 與 `_` 互通；狀態列與錯誤訊息一律顯示
  canonical label（輸入 `cp950` 顯示 `big5`），讓重現指令只有一種寫法。`latin1`
  依 WHATWG 對應 windows-1252，不是真正 ISO-8859-1 的 0x80–0x9F 控制字元。

- **入口與優先序**：啟動 `excel-rs --encoding <名稱> <檔案>`（也接受
  `--encoding=<名稱>`），選項只與單一 `.csv` 位置參數同用；app 內
  `:e [++enc=<名稱>] <路徑>`（`:e!` 同）。明確 `utf-8` 關閉偵測，是要求嚴格 UTF-8
  的逃生口。**BOM 優先於明確指定**：UTF-8 BOM → 一律 UTF-8 並剝除；UTF-16 BOM →
  一律「不支援 UTF-16」。明確指定只對沒有 BOM 的檔生效；此時不另加提示，因為
  結果正確，BOM 是檔案的宣告。`--encoding` 用在非 CSV、缺值、重複、沒有檔案或
  未知名稱都是用法錯誤（exit 2）；`:new`／`:w` 不吃 `++enc=`。

- **偵測只在 UTF-8 失敗後**：`csv::read_rows` 在檔首嗅探之後依序處理——ZIP／OLE
  magic → mismatch（既有）；UTF-16 BOM → `CsvUtf16`；UTF-8 BOM → UTF-8；樣本含
  NUL → `CsvNul`；明確指定 → 用該編碼；Auto → 對樣本嚴格解 UTF-8：0 個錯誤序列
  → UTF-8；**1–2 個錯誤序列 → 報 UTF-8 錯誤、不偵測**（只壞一兩個 byte 的是壞掉
  的 UTF-8，不該被別的編碼接手）；≥3 個 → 偵測。樣本上限 1 MiB 或 EOF，讀完以
  `Cursor(sample).chain(reader)` 續剖析；不整檔進記憶體、不重開檔。偵測選定後，
  樣本之後的位元組若仍解不開，錯誤說的是**選定的**編碼（`不是 big5 文字`），
  byte offset 只進 log。

- **偵測是評分、不是固定順序**：六個候選逐一嚴格解碼；malformed、C0 控制字元
  （TAB／CR／LF 除外）、C1 控制字元、PUA 比例過高者淘汰。分數＝候選腳本的常用字
  命中率（內嵌繁中、簡中、假名、韓文音節的小型字表，總量約 1–2 KiB，是手選資料
  集）－ PUA 比例加權；`windows-1252` 另要求「ASCII 為主」（非 ASCII 位元組佔比低）
  並扣符號比例。最高分當選；同分依 `big5` → `gbk` → `gb18030` → `shift_jis` →
  `euc-kr` → `windows-1252`（`gbk` 先於 `gb18030`，2-byte 檔顯示 `gbk`）。合理性
  下限以混淆 fixture 校準；全部淘汰 → `CsvEncodingUnidentified`。**不做信心門檻
  拒絕**：取最高分並揭露，選錯由使用者覆寫；門檻無法誠實校準，而揭露＋覆寫已把
  「猜錯」變成可見、可逆。這保留了 ADR-0020 真正在意的「不要靜默」。

- **解碼接縫**：`csv::take_field` 改收 `FileEncoding`；UTF-8 走
  `std::str::from_utf8`，其餘走
  `Encoding::decode_without_bom_handling_and_without_replacement`。錯誤 offset 沿用
  既有的近似規則、只進 log（ADR-0029 的 Display／payload 分工）；狀態列不出現
  「byte」。UTF-16 不支援：它的換行 byte 落在 code unit 內，需要先解碼再剖析，
  是另一個模組形狀，另開票；本輪用 BOM／NUL 明確拒絕，不讓 UTF-16LE 的 ASCII
  內容（恰好是合法 UTF-8）被開成一堆 NUL 格子。

- **錯誤分級**：`LoadError::CsvNotUtf8` 改為 `CsvDecode { label, detail }`
  （Display `不是 {label} 文字`）；新增 `CsvEncodingUnidentified`（`無法辨識編碼
  （請用 --encoding 指定）`）、`CsvUtf16`（`不支援 UTF-16（請另存 UTF-8 CSV）`）、
  `CsvNul`（`內容不是 CSV（含 NUL 位元組）`）。一律硬錯誤，不提供有損替換或
  `--lossy`；壞資料若被另存 xlsx 會無聲擴散。

- **狀態列**：`opened_status` 讀 `EncodingOutcome.origin` 決定前綴（`Explicit` → label、
  `Detected` → `自動偵測 label`），在編碼 ≠ UTF-8 時把通知放在**第一位**——明確指定
  `已開啟 data.csv（big5；唯讀格式，存檔請用 :w <檔名>.xlsx）`，自動偵測
  `已開啟 data.csv（自動偵測 big5；唯讀格式，…）`；其後才是截斷、未載入公式、
  唯讀。UTF-8（含明確 `utf-8`）不加通知，既有 UTF-8 CSV 訊息逐字不變。編碼不
  記憶、不進標題列、不隨文件保存；下一次開啟重新決定。

- **說明文字**：`-h` 新增 `--encoding` 與編碼清單（canonical＋常用別名）；
  `:help` 把 `:e [路徑]` 改成 `:e [++enc=編碼] [路徑]`，完整清單留在 `-h`
  （`:help` 是一行狀態列，只截斷、不換行；測試只釘住開頭）。

- **測試與文件**：沿用既有接縫，不新增：`Harness`（主要；`:e ++enc=`、自動偵測
  與六種編碼的混淆矩陣、通知順序、防呆、用法錯誤）、CLI 程序邊界
  （`--encoding` 的用法錯誤、exit code、`-h`）、PTY 驗收（啟動與 `:e ++enc=` 的
  實機畫面）。不為偵測評分另立模組內單元測試：它的契約是狀態列與 grid 的結果，
  由 Harness 釘住；既有 CSV 單元測試只做簽名維護（預設 Auto）。Fixture 用
  `encoding_rs` 的 encoder 由 UTF-8 原文在測試時產生（必要時用位元組字面），
  不提交二進位檔、CI 不裝工具。`CODING_STANDARDS.md` 實作時新增「CSV encoding」
  一節：偵測只在 `encoding`、`csv` 不評分、選擇不進 admission、BOM 優先。
  `GLOSSARY.md` 的 **檔案編碼**、**編碼偵測** 與 **CSV 檔**（「不保證自述編碼」）
  由本 ADR 定稿。

## 行為變更

- 非 UTF-8 的 CSV 從「一律錯誤」變成「明確指定可開；沒指定時 UTF-8 失敗才偵測、
  開得起來並揭露」。
- 只壞 1–2 個序列的 UTF-8 檔維持「不是 UTF-8 文字」錯誤，與今日相同；其餘 UTF-8
  CSV 的訊息、狀態列、唯讀規則逐字不變。
- `-h` 的用法行變成 `excel-rs [--encoding <編碼>] [檔案]`，並新增編碼清單；
  `:help` 的 `:e` 條目多了 `++enc=`。`UsageError` 的用法行同步。
- 未指定編碼且檔案不是 UTF-8 時，**開啟結果**可能從「錯誤」變成「成功但揭露
  『自動偵測 X』」；這是本 ADR 的主要使用者可見差異。
- 明確指定但檔案有 UTF-8 BOM 時，指定被 BOM 覆蓋（開成 UTF-8、不提示）；明確
  指定但檔案有 UTF-16 BOM 時得到 `不支援 UTF-16`。

## Considered Options

- **只做明確指定、不做偵測**（ADR-0020 的延伸）：拒絕。沒有旗標的啟動仍然失敗，
  使用者要的「開得起來」只完成一半；偵測是預設路徑，明確指定則是它的覆寫。
- **UTF-8 失敗就直接退回 Big5**：拒絕，理由同 ADR-0020——固定退路會把 GBK／SJIS
  檔解成看似合理的亂碼。改成評分＋揭露，錯判至少可見、可逆。
- **用 `chardetng` 等偵測 crate**：拒絕（環境不可行）。registry 唯讀、裝不了；
  即使裝得了，也會為了一個小樣本的統計新增依賴。
- **對所有檔案都先偵測（連合法 UTF-8 也算候選）**：拒絕。合法 UTF-8 已經讀得
  正確，再讓統計模型有機會把它改判成別的編碼，只會製造無謂的風險；偵測只在
  UTF-8 失敗後才啟動。
- **把整檔讀完再偵測（或失敗後重讀）**：拒絕。與 CSV 的串流與上限政策衝突；
  1 MiB 樣本已足夠，之後才出現的非 UTF-8 位元組以明確錯誤收場，不會靜默。
- **有效性＋固定優先序（不評分）**：拒絕。Big5／GBK／EUC-KR 的位元組範圍大量
  重疊，GBK 檔在 Big5 下常常也是「有效」；沒有字頻就會把「像中文的亂碼」當成
  中文。
- **有損解碼（`�` 替換）或 `--lossy`**：拒絕。本應用可以把資料另存 xlsx，壞資料
  會跟著擴散；錯誤 offset 進 log 已足夠定位。
- **本輪支援 UTF-16**：拒絕。要先解碼再剖析，連帶影響 BOM、錯誤 offset 與記憶體
  上限；需求主要是 8-bit CJK，BOM／NUL 的明確拒絕已避免最糟的靜默亂碼。
- **編碼做成 `config.toml` 預設、`:set encoding` 或文件狀態**：拒絕。它是單次
  開啟的參數；隱含的預設會製造「我忘了自己設過」的誤解碼，記憶則讓下一次開啟
  沿用舊選擇。需要時再另開票。
- **讓 `++enc=` 覆寫 BOM**：拒絕。BOM 是檔案的宣告；不讓一個打錯的旗標把整檔
  變成亂碼，是更安全的預設。
- **信心門檻拒絕開檔**：拒絕。門檻無法校準，且會把偵測的便利抵銷；揭露＋覆寫
  已經足夠。
- **狀態列顯示使用者輸入的別名**：拒絕。canonical label 讓重現指令與錯誤訊息
  只有一種寫法；輸入的別名不進訊息。

## Consequences

- ADR-0020 的「只讀 UTF-8」與「Big5 自動退回：拒絕」被本 ADR 修訂；唯讀邊界、
  方言、上限、欄位分類、二進位防呆與其他 CSV 決策不變。ADR-0020 的 Status 與
  「後續」段指向本 ADR。
- 新增 `src/encoding.rs`；`LoadError` 的 CSV 變體重排；`Loaded` 與 `Source` 各多
  一個小介面；`cli`（`--encoding`、用法行）、`app`（`:e ++enc=`、`opened_status`）、
  `io`（帶 `EncodingChoice` 的載入入口）各有一條接線。`admission` 不動。
- 依賴：`encoding_rs` 升直接依賴，零新套件；registry 唯讀讓「用現成偵測器」成為
  不可行，偵測自寫的成本由本 ADR 吸收。
- 風險與限制（已知、接受）：
  - 偵測只看開頭 1 MiB；之後才出現的非 UTF-8 位元組以「不是 UTF-8 文字」收場，
    可用 `--encoding` 重開。
  - 短樣本的 Big5／GBK 可能誤判；狀態列揭露、可覆寫。
  - `encoding_rs` 的 BIG5 是 WHATWG 的 Big5（含 HKSCS），與 Excel CP950 少數字元
    映射不同；`latin1` 對應 windows-1252。
  - UTF-16 不支援（BOM 只給錯誤）；UTF-16LE 的 ASCII 內容不會再被當成 UTF-8 開
    成一堆 NUL，而是明確拒絕。
  - BOM 覆蓋明確指定時不提示；結果正確，但使用者可能納悶旗標為何沒生效。
- 測試面：Harness＋CLI 程序邊界＋PTY 驗收、不新增接縫；fixture 由 encoder 產生，
  不提交二進位檔。偵測分數的數值不測，只測「選中哪個編碼」；評分不另立模組內
  單元測試。
- 後續（另開票，不在本輪）：UTF-16／UTF-32 的實際解碼；`.tsv` 等文字副檔名；
  更強的偵測（樣本策略、字表）；`config.toml` 預設編碼若真的有需求。

## 驗收

實機畫面用既有的 PTY 驗收工具（`docs/agents/spec-workflow.md`
「Rendered-screen acceptance」）；三個案例共用 `csv_encoding_support.py` 的
fixture 與 grid 斷言，都先 `./scripts/cargo.sh build`：

- `scripts/pty_cases/csv_encoding_cli.py`：以 `--encoding big5` 啟動，斷言 grid
  中文與狀態列 canonical `big5`。
  `./scripts/pty_accept.py --size 160x24 scripts/pty_cases/csv_encoding_cli.py`
- `scripts/pty_cases/csv_encoding_cli_eq.py`：同一個 Big5 fixture 以
  `--encoding=big5` 啟動，斷言 grid 中文與狀態列 canonical `big5`。
  `./scripts/pty_accept.py --size 160x24 scripts/pty_cases/csv_encoding_cli_eq.py`
- `scripts/pty_cases/csv_encoding.py`：同一個 Big5 fixture 不指定編碼啟動（斷言
  grid 中文與 `自動偵測 big5`），再以 `:e ++enc=cp950 <csv>` 在 app 內覆寫（斷言
  grid 中文、狀態列 `big5`、沒有「自動偵測」）。
  `./scripts/pty_accept.py --size 160x24 scripts/pty_cases/csv_encoding.py`

## 後續（ADR-0037）

2026-11-13：本 ADR 的「編碼不是文件狀態、不影響存檔」由 ADR-0037（CSV 寫回，
實作 #166）修訂。編碼仍是開啟時的讀取參數，但 CSV 現在會寫回：文件記住開啟時
的編碼（連同 BOM 與換行），`:w` 沿用，`:w ++enc=` 可覆寫；新檔是 UTF-8 無 BOM。
「明確指定優先、UTF-8 解不開才偵測、不做有損替換」這三條不變。原決策保留為
歷史記錄。
