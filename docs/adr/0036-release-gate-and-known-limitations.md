# 發佈門檻：已知限制可首發，靜默破壞性存檔不行

Status: accepted（決策 #150；實作見 #165）。ADR-0038 修訂「合併往返」的非範圍
與存檔警告敘述；2026-12-07 repo 可見性由 ADR-0068 於第一次 publish 時改為
public，gate 與其餘不變。

#148 決定通路（private、Linux-only、draft Release），#149 決定 B 級延後清單；
#150 要回答的是「v0.1.0 什麼時候可以 publish、哪些缺口必須先修、哪些可以
文件化首發」。決策時 tag `v0.1.0` 已推、draft Release 已建、artifact 的
checksum 與 PTY smoke 都驗過；剩下的問題不是「有沒有已知限制」——0.x 一定
有——而是「哪些限制可以在使用者按下去之前被看見」。

結論：**已知限制可以首發，靜默的破壞性行為不行。** 0.1.0 的 gate 不是零
known issues，而是「已知的破壞性行為在使用的當下與文件中都被揭露」。目前
唯一沒達到這條的是存檔：`save_workbook` 全新寫出，樣式、隱藏狀態、圖表等
都不會寫回，`:w` 卻直接覆寫原檔。這個洞由 #165 的第一次 `:w` 警告補上；
補上之前 0.1.0 不 publish。

（2026-11-13 修訂：合併儲存格已由 ADR-0038 承接為檔案內容——xlsx／xls
來源的合併會保留並寫回，xlsb／ods 來源則在警告中明示不保留；本 ADR 的
gate 四條與「已知限制可首發、靜默破壞不行」的結論不變。）

## Decisions

- **Gate＝四條同時成立，不是零 known issues。** (1) 沒有未揭露的破壞性行為；
  (2) 使用者可見的限制都在 `README.md` 的〈已知限制〉，一條一行、行為級；
  (3) Release artifact 用真正的 tar.gz binary 過 PTY smoke 與 crash recovery；
  (4) release notes 有手寫三行摘要，auto notes 只當附錄。文件化不是「有寫就
  算」：破壞性行為要在動作當下揭露，不能只藏在 README 深處。

- **存檔重建是 0.1.0 唯一的 code gate（#165）。** 從檔案載入的文件（xlsx／
  xls／xlsb／ods）第一次 `:w`／`:wq` 只警告、不寫也不離開，第二次才執行；
  新空白簿與 CSV 不警告。每個文件一次，換文件或 `:q!` 後重設。不做 style
  round-trip：那是 out of scope，0.1.0 只要求不靜默。警告文案要放進 100 欄
  狀態列，且不寫 log（不是錯誤）。

- **用詞與去處分開：已知限制、已知問題、延後、不做。**「已知限制」是我們
  選擇不修、現在就文件化的行為，住 README；「已知問題」是有票、預期修的
  defect；「延後」是 #164 的未排程候選；「不做」是 #144 的 Out of scope。
  README 是唯一的使用者清單，只寫「現在的行為」，不列 #164／#144 的內部
  計畫。同一個 PR 只要新增或移除使用者可見的限制，就同步改 README；release
  checklist 與 review 都檢查這一段。這組詞是流程語彙，不進 `GLOSSARY.md`。

- **版本與 tag：首發 0.1.0，不標 pre-release。** 0.x 本身就是「介面未穩定」
  的訊號；再標 GitHub pre-release 只是多一層標籤。0.x 期間 breaking 走
  minor（0.1→0.2）、修復走 patch（0.1.1）；1.0.0 等有外部使用者與穩定介面
  再說。published tag 不移動；只有「release 還是 draft、沒有 published
  asset」時才允許刪 draft／tag 後重打，且必須在 issue 留下記錄。不維護
  `CHANGELOG.md`（ADR-0035）：release notes 是 GitHub auto notes ＋三行人工
  摘要。

- **發佈後：24 小時內用 published asset 回歸，之後每週 triage。** publish
  後重新下載 Release 的 tar.gz、驗 `SHA256SUMS`，用解開的 binary 跑
  `scripts/pty_accept.py` 的 smoke 與 crash recovery，再做一次手動的
  「有樣式／合併的 xlsx → `:w` → 重開」；結果貼回 issue，不進 release
  notes。triage 每週一次（15 分鐘），新 issue 先 `needs-triage`，再分
  `needs-info`／`ready-for-agent`／`ready-for-human`／`wontfix`；`bug` 兩個
  工作日內回應，資料損失／crash 一週內出 patch，feature 進下一個 minor 或
  #164，不做進 #144。沒有固定發佈日曆。

- **操作步驟住 `docs/release.md`，不重複進 ADR。** ADR 只記「為什麼」與
  gate 的四條；runbook 記版本守門、`./scripts/check.sh`、artifact 驗證、
  notes、draft→publish、24 小時回歸與 triage。README「開發」與 `AGENTS.md`
  各一條連結。

## 不採用

- **零 known issues 才發。** 拒絕。已知限制是 0.x 的常態；把「限制」與
  「defect」混在一起會無限期延後，而且不會讓使用者更安全。
- **只改 README、不做存檔警告。** 拒絕。`:w` 是破壞性動作，README 一行字
  在使用者按下去之前看不到；破壞性行為要在動作當下揭露。
- **先做 style round-trip。** 拒絕。樣式／圖表往返是另一個 effort（合併已由
  ADR-0038 承接），與 0.1.0 的「存檔只承諾值與公式」衝突；0.1.0 只要求不
  靜默。
- **等 calamine 0.39.0 再發。** 拒絕。ADR-0034 已把 pin master 當成可接受的
  建置成本，#161 是發佈後的退出條件；0.39.0 沒有 ETA。
- **首發 1.0.0。** 拒絕。還有一堆 out-of-scope 的 Excel 功能，1.0.0 會過度
  承諾。
- **維護 `CHANGELOG.md`。** 拒絕（ADR-0035 已定；GitHub auto notes ＋三行
  人工摘要就夠）。

## Consequences

- 0.1.0 的 draft 與 tag 先留著；#165 落地後刪 draft、刪 tag、在新 commit
  重打 `v0.1.0`，重跑 release workflow。首發版本號不變。
- README 多一個 blockquote 與五條已知限制；使用者第一次 `:w` 會看到警告。
- 存檔警告的 rendered-screen 驗收：`scripts/pty_cases/save_disclosure.py`
  （`./scripts/pty_accept.py --size 100x24 scripts/pty_cases/save_disclosure.py`），
  以有樣式／合併的 xlsx 驗第一次警告、第二次寫出與重開（ADR-0038 後：重開
  要確認合併保留；警告文案不再說合併不保留）。
- `docs/release.md` 成為唯一 runbook；`AGENTS.md` 與 README 各有一條連結。
- #150 關閉後，發佈節奏與 known limitation 政策有單一決策點；#164／#144
  的邊界不變。
- 若未來要做 style round-trip，必須先改這份 ADR 的「非範圍」與 gate 定義，
  不是直接在 ticket 裡加。
- 0.1.0 的 release notes 需要手寫三行；auto notes 只有 Full Changelog，
  不能直接 publish。

## 非範圍

樣式／圖表／隱藏狀態／定義名稱的往返保留（合併往返由 ADR-0038 承接）；
`save_workbook` 格式改寫；autosave 行為；`:w!` 強制命令；crates.io 上架；
Windows／macOS 產物；`CHANGELOG.md`；新 triage label、issue 模板與自動化
triage。

## 後續

- #165 存檔重建警告：實作＋README；落地後重打 `v0.1.0`。
- #161 calamine 0.39.0：移除 master pin（已完成，換回 crates.io 0.40.0）。
- ADR-0038 合併儲存格：合併納入檔案內容與 xlsx 存檔保留；本 ADR 的非範圍與
  警告敘述由它修訂，gate 的四條與結論不變。
- #164 延後清單；#144 map 收尾。
