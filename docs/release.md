# 發佈 runbook

適用 `excel-rs` 的 tag-driven Release。決策理由見
[ADR-0035](adr/0035-release-channel.md)（通路）與
[ADR-0036](adr/0036-release-gate-and-known-limitations.md)（門檻）。
每次發佈照這份走；步驟與證據留在 draft Release 或 issue，不進 release notes。

## 0. 版本與 tag

- 版本在 `Cargo.toml`；tag 是 `v<version>`，必須與 manifest 一致（workflow 會擋）。
- 0.x 政策見 ADR-0036：breaking → minor、修復 → patch；不標 pre-release。
- published tag 不移動。只有「release 還是 draft、沒有 published asset」時，
  才允許重打：
  1. 刪 draft Release；
  2. 刪 remote tag（`git push origin :refs/tags/v<version>`）；
  3. 在新 commit 重打 annotated tag；
  4. 重跑 release workflow。
- 每次重打都要在 issue 留言記下原因與舊／新 commit。

## 1. 發佈前檢查

- [ ] `git status` 乾淨；`main` 與 tag 指向同一個 commit。
- [ ] `./scripts/check.sh` 綠（workflow 也會跑；本機先跑一次）。
- [ ] 沒有 open 的發佈阻擋票（目前是 #165；見 ADR-0036 的 gate，關閉後移除這條）。
- [ ] `README.md` 的〈已知限制〉與這版行為一致；新限制已在同一個 PR 加行。
- [ ] `Cargo.toml` 的 `version` 已 bump；`Cargo.lock` 已 commit。
- [ ] release notes 三行摘要已寫好（見 §3）。

## 2. 建置與打包

- tag push 觸發 `.github/workflows/release.yml`；`workflow_dispatch` 是
  dry-run，只留 workflow artifact，不建 Release。
- workflow 先比對 tag 與 `Cargo.toml`，再跑 `./scripts/check.sh`，最後用
  `--locked` 建置。
- 產物：`excel-rs-v<version>-x86_64-unknown-linux-gnu.tar.gz`（binary＋
  README＋LICENSE）與 `SHA256SUMS`。只出 Linux x86_64。
- 第一次推 tag 前先用 `workflow_dispatch` 驗一次產物。

## 3. draft Release

- tag push 會建 **draft**；不要直接 publish。
- 在 auto notes 前面加三行摘要（範例）：
  1. 終端機 TUI 試算表：Vim 操作、單一 binary，可開 11 種格式，只有
     `.xlsx` 能存回。
  2. 公式（16 個函數）、undo/redo、搜尋、自動暫存與當機還原、CSV 編碼偵測。
  3. 已知限制見 README；只提供 Linux x86_64（WSL 驗證）。
- 三行摘要之外要提這版內容揭露的兩個面向：同一份內容只揭露一次（換 csv
  目標或重複 `:w` 都安靜）；內容一變（含只改合併）則會再說一次。其餘行為
  與狀態列文案凍結。
- 確認標題是 `excel-rs <version>`、tag 正確、不是 pre-release。

## 4. 人工驗證（draft asset）

- [ ] 下載 draft 的 tar.gz 與 `SHA256SUMS`；`sha256sum -c SHA256SUMS`。
- [ ] 解開後 `excel-rs --version` 等於 tag；`--help` 的格式清單與 README 一致。
- [ ] 用**解開的 binary**（不是 `target/debug`）跑：

      ./scripts/pty_accept.py --bin <dir>/excel-rs scripts/pty_cases/smoke.py
      ./scripts/pty_accept.py --bin <dir>/excel-rs scripts/pty_cases/autosave_crash_recovery.py
      ./scripts/pty_accept.py --bin <dir>/excel-rs scripts/pty_cases/save_disclosure.py
      ./scripts/pty_accept.py --bin <dir>/excel-rs scripts/pty_cases/save_disclosure_degraded.py
      ./scripts/pty_accept.py --bin <dir>/excel-rs scripts/pty_cases/merged_regions.py

- [ ] 手動：開一個有樣式／合併的 xlsx，第一次 `:w` 看到來源的存檔揭露（重建
      版；文案不再說合併不保留），第二次存檔，重開確認值、公式與合併都在；
      樣式不保留。另存 `.xlsx`。
- [ ] 手動：開一個含折行 `A1:B3` 合併的 xlsx，按 `W`：錨點文字由上方列起
      跨三列分配、用不到的下方列空白；捲到區塊中段看到對應的文字切片；
      `:w` 兩段確認後重開，版面仍一致。
- [ ] 手動：開 xlsb／ods 來源後存成 `.xlsx`，第一次 `:w` 要看到「存檔不保留
      來源的合併…」；xls 來源與 xlsx 一樣說保留合併。
- [ ] 手動：開一個 `<mergeCells>` 壞掉的 xlsx，狀態列要有「合併讀取失敗 1 張表」，
      第一次 `:w` 要看到「存檔不保留部分來源合併…」，第二次才寫出；重開確認值
      還在、合併不在。
- [ ] 手動：開含合併的 xlsx 後另存 `.csv`：第一次 `:w` 要看到含「合併」的
      CSV 損失揭露（單獨合併是「CSV 不保留合併。再 :w 確認」），第二次才
      寫出；來源沒有合併時既有四句逐字不變。
- [ ] 手動：開 `.csv`、以 Visual `M`（或 `:merge`）建立合併後 `:w` 存回
      CSV：第一次同樣要看到「合併」損失揭露，第二次才寫出；重開確認 CSV
      不承載合併。
- [ ] 手動（#185）：CSV 損失揭露跟著內容重算。開一個含公式的 xlsx，
      `:w a.csv` 第一次只出現 CSV 損失揭露、不寫檔；**先不要**按第二次，
      改內容（新增一條公式或一個合併）再 `:w a.csv`，必須再次出現揭露
      （不能直接寫出）。同一份內容改 `:w b.csv` 不得再揭露、直接寫出
      b.csv；確認 a.csv 不存在、b.csv 含剛才的修改。
- [ ] 把結果貼在 release issue 或 draft 的 comment。

## 5. Publish

- [ ] draft 的附件與 notes 都確認過。
- [ ] 按 publish；確認 Release 頁面的 asset URL 與 `SHA256SUMS` 可下載。
- [ ] 在 issue 貼 published URL。

## 6. 發佈後 24 小時

- [ ] 從 **published** Release 重新下載 tar.gz，重跑 §4 的 checksum、smoke、
      crash recovery。
- [ ] 若失敗：private repo、剛發佈，直接刪 release 與 tag，修好後重發；
      不要讓壞的 asset 留著。
- [ ] 結果貼回 issue。

## 7. Triage 節奏

- 每週一次 15 分鐘（例如週一）：新 issue → `needs-triage`，再分
  `needs-info`／`ready-for-agent`／`ready-for-human`／`wontfix`。
- `bug` 兩個工作日內回應；資料損失／crash 一週內出 patch；其他修復累積到
  0.1.x；feature 進下一個 minor 或 #164；不做進 #144。
- 沒有固定發佈日曆；每次發佈都從 §0 重跑。

## 8. 已知限制

- 唯一使用者清單是 `README.md` 的〈已知限制〉；每條一行、行為級、必要時指
  ADR。
- 同一個 PR 新增／移除限制就改 README；修正後刪行，不留「已修」。
- #164 是未排程候選、#144 的 Out of scope 是不做；兩者都不列進 README。
