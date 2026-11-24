# 格式讀取器表：`Format::reader` 收下「哪個格式用哪個讀取器」

Status: accepted（2026-11-24 定案；由 `/grill-with-docs` 的兩輪問答收斂；對
2026-11-23 架構檢視候選 5「Put the reader table under the compiler」的回答。
同日落地，未開票；落地的事實見 §後記。）

## 背景

`Format`（`src/format.rs:53-78`）有 12 個變體，`expected_container`（`src/format.rs:117-130`）
與 `label`（`src/format.rs:136-151`）兩個 match 已經窮盡。新增第 13 個格式，這兩張
表會讓它編不過——缺的那一列正好是「用哪個讀取器」：`io::load_non_csv`
（`src/io.rs:156-175`）只寫了 5 個變體，其餘 6 個（`Xlsx`、`Xlsm`、`Xltx`、`Xltm`、
`Xlam`、`Unknown`；`Csv` 在 `src/io.rs:133` 已先被前置）落進 `_` → `XlsxSource`。
第 13 個格式因此編得過，並在執行時被當成 xlsx 讀。

這是同一個問題的第二個答案住錯地方：`format` 回答「這個路徑是什麼格式、預期什麼
容器、使用者可見標籤」，`io` 回答「怎麼開、怎麼嗅探、失敗怎麼升級」；「哪些副檔名
共用哪個讀取器」是第一個問題，卻只存在於第二個檔案。

### 為什麼照字面把表搬進 `format`

檢視的解法是「move the format → `Source` selection beside `Format` as an exhaustive
match」。照字面做，`format.rs` 得建構 `CsvSource`／`XlsxSource`：

- `format.rs` 今天是葉模組，除 `std` 外沒有任何 crate 內依賴；`csv.rs:41` 反過來
  import `crate::format`。在 `format.rs` 建構 `CsvSource` 會形成 `format ↔ csv`
  的模組循環。
- `CsvSource::open` 需要 `EncodingChoice` 與 `CsvLimits`。把開檔、編碼與模型上限
  拉進 `format`，就把它變成第二個磁碟邊界，與 ADR-0029 的分工（組裝政策與 I/O
  不在格式模組）相反。

### 為什麼只把 `io` 的 `_` 攤開不夠

攤成 12 臂確實關掉洞，但 `load_non_csv` 在 CSV 早退之後才跑，攤開就需要
`Format::Csv => unreachable!()`——用執行期斷言換掉編譯期守衛。而且「哪 6 個副檔名
共用 xlsx 讀取器」仍留在 `io`，與 `format` 已有的家族分組分居兩檔；兩者的分組
刻意不同（容器：`Xlsb`／`Ods` 也是 ZIP；讀取器：不是）。

## Decisions

### 1. `Reader`：一個 5 值的標籤，住 `src/format.rs`

| `Reader` | 格式 | 開檔的 source |
|---|---|---|
| `Csv` | `Csv` | `csv::CsvSource::open(path, limits, encoding)` |
| `Xlsx` | `Xlsx` `Xlsm` `Xltx` `Xltm` `Xlam` `Unknown` | `xlsx::XlsxSource::open(path)` |
| `Xls` | `Xls` `Xlt` `Xla` | `xls::XlsSource::open(path)` |
| `Xlsb` | `Xlsb` | `xlsb::XlsbSource::open(path)` |
| `Ods` | `Ods` | `ods::OdsSource::open(path)` |

`pub(crate) enum Reader`，`Debug + Clone + Copy + PartialEq + Eq`；`impl Format` 加
`pub(crate) fn reader(self) -> Reader`，是 12 列的窮盡 match，沒有 `_`。`Xlsx` 這個
名字沿用 glossary〈舊格式〉已在用的「xlsx 家族」，也對上 `XlsxSource`。

`Reader` 只是標籤：開檔、`EncodingChoice`、`CsvLimits`、`load::Source` 的建構都
留在 `io`。它不帶參數——`io::Writer` 會帶 `sheet`／`convention`，因為它是建構值；
`Reader` 是「哪一個」的答案，不是開檔的參數包，而 `CsvLimits` 本來就是呼叫端的
政策，帶一半參數比不帶更混淆。

`Format → Reader` 是格式知識，`Reader` 開出來的是 `load::Source` 的實例；這句
分界寫進 enum 的 doc 註解。這些是架構語彙，不進 `GLOSSARY.md`（ADR-0015）。
`format.rs` 仍然只依賴 `std`。

### 2. `io` 的分派：一個五臂 match，沒有 `unreachable!`

```rust
let reader = format.reader();
let contradicted = if reader == Reader::Csv {
    None
} else {
    contradictory_container(path, format)?
};
let loaded = match reader {
    Reader::Csv => { /* CsvSource::open(path, limits, encoding) */ }
    Reader::Xlsx => { /* XlsxSource::open(path) */ }
    Reader::Xls => { /* XlsSource::open(path) */ }
    Reader::Xlsb => { /* XlsbSource::open(path) */ }
    Reader::Ods => { /* OdsSource::open(path) */ }
};
loaded.map_err(|error| escalate_container_mismatch(error, format, contradicted))
```

- CSV 仍不在分派前嗅探：`contradicted` 對 CSV 是 `None`，二進位防呆留在
  `csv::read_rows`（ADR-0029 不變）。
- `escalate_container_mismatch` 包住整個 match；對 CSV 是 no-op（`contradicted`
  是 `None` 時原樣回傳），不必為 CSV 開第二條錯誤路徑。
- `io::load_non_csv` 消失：CSV 的早退併進同一個 match，五個讀取器平排。

## 行為變更

空清單。對外字串、log 細節、`LoadSummary`、錯誤分級、嗅探順序、每一個副檔名走
哪個 reader，全部與今日相同。新增的保證只在建置期：第 13 個格式沒有 `reader()`
的一列就編不過。

## 測試

- `src/format.rs` 新增 `reader_follows_the_extension`：12 列的表驅動測試，比照
  `expected_container_follows_the_extension`。它釘住表的內容；窮盡性本身由編譯器
  釘住。
- `src/tests/open.rs` 的既有 fixture 測試是接線契約，內容不變。
- 不引入編譯失敗測試框架（repo 沒有 trybuild，也不為此新增依賴）：「沒有 `_`」
  就是守衛本身。

## Considered Options

- **A：只把 `io` 的 `_` 攤成 12 臂**：拒絕。洞關了，但 `Csv => unreachable!()`
  用執行期斷言取代編譯期守衛，且「哪些格式共用 xlsx 讀取器」的知識仍留在 `io`，
  檢視期待的「format knowledge in one file」沒有兌現。
- **C（檢視的字面解法）：`format.rs` 直接建構 `Source`**：拒絕。`csv.rs:41` 已
  反向依賴 `format`，會形成模組循環；也會把開檔、`EncodingChoice` 與 `CsvLimits`
  拉進葉模組，讓 `format` 變成第二個磁碟邊界（ADR-0029 的分工）。
- **D：一張 `const` 描述表**（`from_path`／`expected_container`／`label`／
  `reader`／`is_save_target` 收成資料）：這一輪拒絕。blast radius 大（`from_path`
  的 if 鏈、CSV 大寫標籤的特例、既有測試面），也超出檢視「the way
  `expected_container` already is」的形狀；格式數真的長到需要時再另開決策。
- **`Reader::Csv { encoding }`**（仿 `Writer::Csv { sheet, convention }`）：拒絕。
  理由同 §1：`Writer` 是建構值，`Reader` 是標籤。
- **改名 `SourceKind`／`Family`，或把型別放 `load.rs`**：拒絕。`SourceKind` 撞
  `load::Source`；`Family` 與容器家族、〈舊格式〉的「xls／xlsb 家族」撞名（那個
  家族含 xlsb，但 xlsb 是另一個讀取器）；放 `load.rs` 會多一條 `format → load`
  的邊，而 `format` 今天是葉模組。
- **只加測試、保留 `_`**：拒絕。測試釘不住「少一個 match 臂」——沒有臂就沒有
  可測的東西。

## Consequences

- 第 13 個格式的代價變成：`from_path` 一列（編譯器不強制，未知副檔名本來就回
  `Unknown`）、`expected_container` 一列（編譯器）、`label` 一列（編譯器）、
  `reader` 一列（編譯器）；需要新讀取器時再加一個 `Reader` 變體與 `io` 的一臂
  （編譯器）。「新格式靜默讀成 xlsx」在建置期就不可能。
- 刪除：`io::load_non_csv` 與它的 `_` 臂；`io` 的分派從今天 4 臂（最後一臂吞掉
  6 個變體）變成 5 臂、無 `_`。
- 修訂 ADR-0029：Decisions 的「分派與嗅探」子彈與 §Consequences 的「加一列分派」，
  改成「`io` 擁有分派序列，格式→讀取器的表在 `format`」。它的其餘決策（嗅探、
  mismatch 升級、cap 在讀取前、`load` 不依賴 `io`／格式）不變。
- 修訂 ADR-0028 的 Status：分派表的住處由本 ADR 修訂；它的決策（哪個副檔名用
  哪個 reader、唯讀邊界、公式政策）全部不變。
- `io` 變薄一列：`load_non_csv` 消失，`load_workbook_with_encoding` 的一個早退
  變成一個 match 臂。
- 實作時同步更新 `docs/agents/module-map.md:110`「one row in `io`'s dispatcher」
  與 `CODING_STANDARDS.md:89`「`io` owns extension dispatch」：`io` 擁有的是
  分派*序列*（開檔、嗅探、升級），`format` 擁有格式→讀取器的表。

## 非範圍

- **`StyleSummary::scan_skipped`**：xlsx-only 的計數住在共用的 `load::LoadSummary`，
  檢視把它列成候選 5 的效益之一。它要動摘要的形狀、`status.rs` 的句子與其三處
  測試，與「表格窮盡」沒有耦合；另案處理，本 ADR 不動。
- **寫出側的 `Writer` 分派**：`io::Writer` 是值（#192、ADR-0042），由 `save`／
  `io` 的呼叫端選定；沒有 `_` 吞掉格式的問題。
- **`Format::from_path` 的 if 鏈**：維持現狀。未知副檔名回 `Unknown` 是行為
  （#123 US7），不是缺口。

## 後記（落地，2026-11-24）

- `57227fa`：`format::Reader` 五個 unit variant 與十二列的 `Format::reader`；
  `io` 的分派換成五臂 match，`load_non_csv` 與 `_` 刪除；
  `reader_follows_the_extension` 釘住十二列（十四條路徑，含大小寫與未知副檔名）。
- `5eac1a9`：五個 `.and_then(|mut source| assemble(&mut source))` 收成
  `io::assemble_source`；行為不變，錯誤仍經 `escalate_container_mismatch`。
- 文件同步：`docs/agents/module-map.md` 的 `format.rs`／`io.rs` 兩列與
  "A new input format" 列，以及 `CODING_STANDARDS.md` §Load seam 的
  「one row in the `io` dispatcher」。§Consequences 只點到 `CODING_STANDARDS.md:89`；
  同一條規則在 §Load seam 那段還有一份，code review 抓到後一起改。

