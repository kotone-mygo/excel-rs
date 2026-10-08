# 研究：公式引擎做法（自研 vs 現成 crate）

- Issue: #4（Wayfinder research 票，map #1）
- 日期：2026-10-08；分支：`research/formula-engine`（throwaway，不 merge）
- 方法：只認 primary sources（crates.io API、docs.rs、GitHub 源碼、ECMA / Microsoft spec 頁）。每條 claim 附來源連結。

## 推薦路線（一句話）

**MVP 自研公式引擎：parser 用 chumsky（Pratt）或手寫 recursive descent，依賴圖 + 增量重算自己做（petgraph `toposort` 做排序兼循環偵測）；把 formualizer 當語義對照 oracle，不當 runtime 依賴。**

理由見 §3–§4。

## 1. 候選路線總覽

| 路線 | 代表 | 狀態（查證日 2026-10-08） | 來源 |
|---|---|---|---|
| A. 自研 parser + 自研求值 | chumsky 0.13.0（MIT）做 Pratt 解析；petgraph 0.8.3 做依賴圖 | chumsky 穩定版 0.13.0（2026-05-06 發布），內建 `pratt` feature 與錯誤恢復 | [crates.io API](https://crates.io/api/v1/crates/chumsky)、[docs.rs chumsky](https://docs.rs/chumsky/latest/chumsky/) |
| A2. 自研 parser 替代 | nom 8.0.0（零拷貝 parser combinator，累計 7.7 億下載） | 現行大版 8.0.0（2025-01-26） | [crates.io API](https://crates.io/api/v1/crates/nom) |
| B. 現成公式引擎 | formualizer 0.11.1（ workspace 內含 formualizer-parse 3.2.0 / formualizer-eval 0.11.1 / formualizer-common 3.2.0）| MIT OR Apache-2.0，edition 2024，活躍（2026-10-07 仍在 push），自稱 400+ 函數、支援 LET/LAMBDA/dynamic arrays | [GitHub PSU3D0/formualizer](https://github.com/psu3d0/formualizer)（191 stars / 39 forks，查證日）、[README](https://raw.githubusercontent.com/PSU3D0/formualizer/main/README.md)、[workspace Cargo.toml](https://raw.githubusercontent.com/PSU3D0/formualizer/main/Cargo.toml) |
| B2. 其他現成（僅 survey，不推薦） | `xlformula_engine` 0.1.18（2023-05-16 後無更新，38k 下載，停滯）；`visi-core` 0.2.19（repo 僅 2 stars）；`formcalc` 0.1.0；`formula-lang` 0.1.1 | 皆太小或停滯，無完整依賴追蹤 + 增量重算證據 | [crates.io 搜尋](https://crates.io/search?q=spreadsheet%20formula)、[visi repo](https://github.com/albert-yu/visi) |

## 2. 路線 B 深挖：formualizer 能做什麼、代價是什麼

能做（皆有源碼為證）：

- **Parser 是手寫的**：`formualizer-parse` 依賴只有 `once_cell`、`smallvec`（+ 可選 serde），沒有用 nom/chumsky/pest——Excel 方言太多，手寫反而好控制。證據：[formualizer-parse Cargo.toml](https://raw.githubusercontent.com/PSU3D0/formualizer/main/crates/formualizer-parse/Cargo.toml)。其 `parser.rs` 約 119KB、`tokenizer.rs` 約 89KB——這就是「手寫完整 Excel parser」的量級成本，MVP 若抄此路線必須砍 scope（見 §5）。
- **公開入口完整**（`parse` / `parse_with_dialect` / volatility classifier / `BatchParser` 等），方言（dialect）與易變函數標記是一等概念。證據：[docs/parser-divergences.md](https://raw.githubusercontent.com/PSU3D0/formualizer/main/docs/parser-divergences.md)。
- **Eval 是 Arrow-backed 引擎**，自帶「dependency graph and incremental recalculation」（crate 描述原話）。依賴：`arrow 59`、`rayon`、`dashmap`、`bumpalo` 等重量級。證據：[formualizer-eval Cargo.toml](https://raw.githubusercontent.com/PSU3D0/formualizer/main/crates/formualizer-eval/Cargo.toml)。
- **增量重算設計**：依賴按 region 追蹤（改一個輸入只碰讀到它的格子）、dirty 集合是按 vertex id 的 bitmap（`FormulaDirtyState`）、range 依賴有 `interval_tree.rs`、拓撲/排程/SCC 收斂（`engine/topo/`、`engine/graph/`、`convergence.rs`，循環採 `CyclePolicy::Iterate` + SCC 成員收斂測試）。證據：[README "Why it's fast"](https://raw.githubusercontent.com/PSU3D0/formualizer/main/README.md)、[formula_dirty.rs](https://raw.githubusercontent.com/PSU3D0/formualizer/main/crates/formualizer-eval/src/engine/graph/formula_dirty.rs)、[convergence.rs](https://raw.githubusercontent.com/PSU3D0/formualizer/main/crates/formualizer-eval/src/engine/convergence.rs)、[engine/ 目錄](https://github.com/psu3d0/formualizer/tree/main/crates/formualizer-eval/src/engine)。
- **錯誤值**：13 種，`ExcelErrorKind` Display 即 Excel 顯示字串：`#NULL! #REF! #NAME? #VALUE! #DIV/0! #N/A #NUM! #ERROR! #N/IMPL! #SPILL! #CALC! #CIRC! #CANCELLED!`。前 7 個是經典款，後面是 dynamic array 世代新增。證據：[formualizer-common/src/error.rs](https://raw.githubusercontent.com/PSU3D0/formualizer/main/crates/formualizer-common/src/error.rs)。另有相容性 corpus（含 `cycles` 類）與 invariant locale 契約（小數點只認 `.`，千分位不接受）。證據：[docs/compatibility.md](https://raw.githubusercontent.com/PSU3D0/formualizer/main/docs/compatibility.md)。
- **Rust 嵌入 API**：以 Workbook 為單位（`CalamineAdapter::open_path` → `Workbook::from_reader` → `set_value` → `evaluate_all` → `get_value`），為批次算整本而設計。證據：[README Rust 段](https://raw.githubusercontent.com/PSU3D0/formualizer/main/README.md)。

代價 / 不採用為 runtime 依賴的理由：

1. **與 TUI 互動模型的 impedance mismatch**：API 是整本載入→批次求值；我們的 App 是逐格編輯、游標移動即時重算、Vim modal 下的增量回饋。用它等於把 cell 模型包兩層。
2. **依賴重量**：Arrow + rayon + dashmap + bumpalo…只為 MVP 的萬格規模殺雞用牛刀。只取 `formualizer-parse`（依賴極輕）是可能的，但那就只剩 parser 可借，求值器照樣自研，收益減半。
3. **版本與 API 穩定度**：0.10→0.11 整顆引擎重寫（README 自述 "0.10 is a new engine under the same API"），parse 子 crate 版號已到 3.2.0 而主 crate 0.11.1——快速演進期，鎖版會欠債、不鎖會被 breaking change 追著跑。
4. **定位差異**：它是為 AI agent 批次改 `.xlsx` + recalc 而生（Recalc CLI、MCP tooling），不是為互動式 TUI 而生。證據：同上 README。

結論：**formualizer 定位為「語義 oracle + 相容性測試對照」，不進 `Cargo.toml`**。它的錯誤字串、error precedence、locale 契約、cycles corpus 分類可直接抄進我們的 spec/test。

## 3. 路線 A 深挖：自研的可行零件（皆有現成 primary source）

- **Parser**：chumsky 0.13.0 第一選擇——MIT 授權，文件 100%覆蓋，`pratt` feature 專門做運算式優先序，錯誤恢復開箱即用（游標停在寫一半的公式上時特別有用），`no_std` 可用。效能自述 JSON benchmark 與手寫 parser 同級（作者自陳單一 benchmark，勿過度解讀）。證據：[docs.rs chumsky crate 首頁（Features / Pratt / Error recovery / Performance 章節）](https://docs.rs/chumsky/latest/chumsky/)。替代：nom 8.0.0（byte-oriented、zero-copy；chumsky dev-dependency 甚至拿 nom 7/8 當比較基準，同頁 Dependencies 為證）。若公式方言需求極簡，手寫 recursive descent + Pratt 也可（formualizer 就是這樣做的，見 §2）。
- **依賴圖 + 拓撲排序 + 循環偵測**：`petgraph::algo::toposort`，簽名即語義——有環回傳 `Err(Cycle)`（自環亦算），時間 O(V+E)、輔助空間 O(V)。等於排序與循環偵測一次解決。證據：[docs.rs petgraph 0.8.3 `toposort`](https://docs.rs/petgraph/latest/petgraph/algo/fn.toposort.html)（含 Complexity 章節）。（petgraph 累計 5.4 億下載，見 [crates.io API](https://crates.io/api/v1/crates/petgraph)。）
- **語法語義的權威 spec**：OOXML 公式以 ECMA-376 Part 1 "Fundamentals And Markup Language Reference" 為準；舊 `.xls` 二進位公式結構以 [MS-XLS] 為準（兩份都是 Microsoft/ECMA 官方文件）。證據：[ECMA-376 出版頁](https://www.ecma-international.org/publications-and-standards/standards/ecma-376/)、[[MS-XLS] spec 頁](https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-xls/)。MVP 不必全讀，parser 方言 divergence 逐條記（學 formualizer 開 `parser-divergences.md` 同款文件）。

## 4. 依賴圖與增量重算設計要點（給後續開工票）

1. **解析即抽依賴**：AST 建好後 walk 一遍收集 cell/range 參照（含跨表 `Sheet!A1`、絕對 `$A$1`），每個公式格 = 圖的一個 vertex，邊指向 precedent。參照實作：[formualizer engine/graph/range_deps.rs、formula_analysis.rs](https://github.com/psu3d0/formualizer/tree/main/crates/formualizer-eval/src/engine/graph)。
2. **Range 邊**：MVP 網格小（萬格級），可把 range 展開成 cell 邊；規模再大才需要 interval tree / region 節點（formualizer 用 [interval_tree.rs](https://github.com/psu3d0/formualizer/tree/main/crates/formualizer-eval/src/engine) 做這件事）。
3. **重算 = toposort**：`petgraph::algo::toposort` 給出求值序；`Err(Cycle)` 即循環參照，當場把環上格子標錯（見第 6 點）。全量重算與增量重算共用同一排序函數。
4. **增量 = dirty 閉包**：編輯一格 → 標 dirty → 沿 dependent 邊 BFS 傳播 → 只對 dirty 子圖 toposort 求值。資料結構抄 `FormulaDirtyState` 的 bitmap-by-vertex-id 思路（TUI 主執行緒內甚至可用 `HashSet`/`BitVec` 簡化，省掉 dashmap）。
5. **Volatile 函數**：`NOW/TODAY/RAND/RANDBETWEEN` 等每輪強制 dirty（formualizer 把 volatility 做成 parser 層標記，見 §2 divergences 文件——抄這個位置）。
6. **循環**：MVP 不做迭代收斂（formualizer 的 `CyclePolicy::Iterate` + SCC 收斂測試是重型機械）；偵測到環 → 環上格子顯示 `#CIRC!` 並在狀態列提示。錯誤字串沿用 formualizer 的 13 種枚舉，MVP 先實作經典 7 種 + `#REF!` 傳播（刪行列/貼上越界即 `#REF!`）。
7. **錯誤傳播**：任一 precedent 是錯誤 → 依 error precedence 向上传（formualizer 連 fast path 都保證與逐格語義 bit-for-bit 一致，含 "error precedence"——見 README "Exact results" 段）。MVP 規則：先求 precedents，有錯直接傳第一個錯，不再算本體。
8. **求值併發**：MVP 單執行緒即可（萬格 toposort 是微秒級）；rayon 留到十萬格以上再說。

## 5. MVP 語法子集建議

- **字面量**：數字（`.` 小數，不收千分位——抄 formualizer locale 契約）、`"text"`、TRUE/FALSE、7 種經典錯誤字面量。
- **參照**：`A1`、`$A$1`（混合 `$A1`/`A$1` 也順手支援）、`A1:B2`、跨表 `Sheet1!A1`。不做：structured ref、table、3D 參照、dynamic array spill。
- **運算子**：`+ - * / % ^`、`&`（字串連接）、比較 `= <> < > <= >=`、括號、單元 `-`/`+`、後綴 `%`。優先序照 Excel（`^` > 單元負號 > `* /` > `+ -` > `&` > 比較）——chumsky `pratt` feature 直接表達。
- **函數（10 個）**：`SUM AVERAGE MIN MAX COUNT COUNTA IF AND OR NOT`。選擇邏輯：聚合 6 個覆蓋加總/平均/極值/計數（含文字格的 COUNTA），邏輯 4 個撐住 IF 條件式；日期/文字/VLOOKUP 全砍，下一輪再加 `ROUND ABS VALUE TEXT`。
- **語義細節**：除零 → `#DIV/0!`；未知名 → `#NAME?`；型別硬轉失敗 → `#VALUE!`；空參照 → `#REF!`；IF 惰性求值（只算走到的分支，分支內錯誤不傳出）；聚合函數忽略文字/空值但傳播 precedent 錯誤（與 §4.7 一致）。
- **對照測試**：每個函數挑 3–5 個 Excel 邊界 case，用 formualizer（`cargo install formualizer-cli` 或 Python 包）的輸出當 expected 快照——把它當 oracle，不當依賴。

## 6. 後續票建議（供 map 拆 ticket）

1. 公式 AST + chumsky Pratt parser（含 `$`/跨表/range）+ divergence 文件。
2. 依賴圖 + petgraph toposort + dirty 增量重算 + `#CIRC!`。
3. 10 函數求值器 + 錯誤傳播 + oracle 快照測試。
4. TUI 公式列互動（編輯中即時 parse 錯誤底線、參照高亮——chumsky span 資訊可直接用）。

---
*註：websearch 工具在本 session 故障（cancelled），以上 crate 元數據改走 crates.io API + GitHub API + docs.rs 明文頁取得，均為第一手來源。*
