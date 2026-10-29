# 結構調整是一個活頁簿操作

Status: accepted（陳舊標記與重算由 ADR-0013 修訂）

> 「陳舊與重算」段落已由 ADR-0013 修訂：結構調整不再標陳舊、不再呼叫重算，兩者由提交接縫擁有；模組、參照語法、位移、`#REF!` 形式、游標與改名語意不變。

「刪除第 3 列」目前被解讀兩次：`Worksheet::delete_row` 搬格、搬列高，並用 `adjust_formula_for_delete_row` 改寫該表公式；`AppState::delete_row_at` 再以 `remap_dirty_for_delete_row` 重映射自己的位址集，兩者各自實作同一條位移規則。跨表因此是漏洞：B 表公式指著 A 表時，A 表的列移動既不改寫參照也不標 dirty，B 表留著舊快取值；`rename_sheet` 卻會把全簿標 dirty，不對稱由此可見。改寫器另外產出 `S!#REF!`（語法不接受表前綴錯誤原子，重算成 `#VALUE!`）與 `#REF!:A4`（範圍逐端點映射的壞產物）；`LOG10(A5)` 這類「函式名＋數字」也會被當成位址改寫成 `LOG11`。

本 ADR 把結構調整收進一個接縫：`src/structural.rs` 位於 `model` 與 `formula` 之上，一次操作同時搬格、改寫全簿參照並回報位移（陳舊標記與重算已由 ADR-0013 移至提交接縫）。`model` 只留資料與搬移 primitive，`formula` 以同一套語法提供參照站點。

## Decisions

- **模組與依賴**：`src/structural.rs` 可依賴 `model` 與 `formula`，不可依賴 `app`／`ui`／`vim`／`io`；以測試釘住（鏡像 `model` 的 `model_has_no_sibling_dependency`）。`model` 仍不依賴 `formula`，也不讀寫公式文字。
- **操作**：列／欄的插入、刪除與工作表改名走同一接縫。輸入是 `&mut Workbook` 與操作本身，回傳 `StructuralShift`（`map_row`／`map_col`）或 `RenameOutcome`；錯誤沿用 `ModelError`。插入的最後一列佔用預檢維持原語意，失敗時不留下任何改動。
- **參照語法**：`formula` 的 chumsky 語法回報參照站點（整段 byte span、表前綴 span、`$` 旗標、起訖座標）；改寫以原文字串拼接，站點以外的位元組（空白、大小寫、引號、括號、`$`）原樣保留。不引入 AST 印表機，也不保留手寫 lexer。
- **位移語意**：範圍視為單位。插入 `at` 列時 `s' = s + (at <= s)`、`e' = e + (at <= e)`；刪除時整段消失（`s == e == at`）轉單一 `#REF!`，否則 `s' = s - (at < s)`、`e' = e - (at <= e)`。`$` 不阻擋結構位移；跨表以表名解析（大小寫無關、含引號）；解析不到的表前綴原樣保留；越界一律 `#REF!`。
- **`#REF!` 形式**：被刪的參照替換成裸 `#REF!`（丟掉表前綴，與 Excel 一致），整段範圍消失也只收成一個 `#REF!`；不擴充語法去接受 `S!#REF!`。貼上越界同樣是裸 `#REF!`。
- **陳舊與重算**：由 ADR-0013 的提交接縫擁有。`structural` 不標陳舊、不呼叫 `formula::recalc`，只搬格、改寫參照、回傳位移；陳舊由提交前後快照的差分得出，重算由接縫發起一次，呼叫端拿到的活頁簿快取值一致。
- **游標**：`StructuralShift::map_row`／`map_col` 就是參照的同一條映射；`app` 以 `unwrap_or(原值)` 套用到格游標與錨點，不再保有第三份位移規則。
- **貼上**：`paste_clipboard` 只落格；公式的相對位移由 `app` 以 `formula::shift_refs` 先套用到剪貼簿內容。
- **改名**：`Workbook` 只驗證與改名；`structural::rename_sheet` 改寫全簿前綴並回傳改名結果，不標陳舊、不重算（ADR-0013）。大小寫僅差異不改寫（求值大小寫無關）；工作表名稱改變本身在提交差分中構成全簿陳舊。
- **語法外公式**：解析失敗者原樣保留、原文不改寫；`structural` 回報 `skipped` 計數，`app` 於 `>0` 時在狀態列提示並寫 log。整欄／整列參照與陣列語法的文法擴充另案。
- **範圍外**：`remove_sheet` 的參照改寫（Excel 會改寫成 `#REF!`）與數字前綴套用到列／欄操作不在本 ADR。位址陳舊集與三支 remap 由 ADR-0013 的提交接縫刪除，`move_sheet` 不再需要 dirty remap。

## Considered Options

- **AST + 印表機**：拒絕。AST 丟掉 `$`，得先擴充型別再寫印表機；整條公式會被正規化（空白、大小寫、引號、括號），使用者看得到，也會寫回 xlsx。
- **修手寫 lexer**：拒絕。兩套語法仍在，且已證實會把 `LOG10` 改壞。
- **解析失敗時退回掃描**：拒絕。同一套 `cell(:cell)?` 語法掃描仍會把 `LOG10` 當位址（`LOG11`），比不改寫更糟。
- **保留 `paste_clipboard` 的公式位移**：拒絕。`model` 不得依賴 `formula`，否則等於在 `model` 內再放一份語法知識。
- **只標精確的 dirty 閉包**：拒絕。`recalc` 每次本來就重建全簿依賴圖，全標不多花解析成本；改名已是先例。（本項的前提由 ADR-0013 取代：結構調整不再標陳舊，陳舊由提交差分得出。）
- **把 `remove_sheet` 一起收**：拒絕（延後）。它與位移規則無關，且要先決定「刪表後參照文字是否改寫成 `#REF!`」的產品行為。

## Consequences

- 兩支手寫參照 lexer 與四個 `remap_dirty_for_*` 刪除；`model` 不再含公式文字處理，`paste_clipboard` 的契約改變（測試搬遷）。
- 結構調整後公式原文只有參照段落改變；`$`、空白、大小寫、引號維持原樣。
- 語法外公式（`SUMIF(A:A,...)`、陣列常數、外部簿參照、交集）不再改寫參照，改以 `skipped` 回報；這類公式在 app 內原本即為 `#VALUE!`。
- 跨表公式在來源表結構變動後會正確改寫，並由提交接縫重算；`rename_sheet` 在支援子集上的行為不變。
- 每次結構操作的成本是一次提交的全簿公式重算（由 ADR-0013 的接縫發起）；`AppState` 不再有位址陳舊集或手寫未存檔旗標。
- 測試以 parser 為 oracle：改寫後重新解析的座標必須等於映射結果。
