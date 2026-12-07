# 發佈通路：private、Linux-only、不上 crates.io

Status: accepted（實作見 #148；2026-12-07 由 ADR-0068 修訂可見性：repo 於第一次 publish 時改為 public，`publish = false`、Linux-only 與 draft 流程不變）

#148 問的是「可發佈的產物與安裝體驗是什麼」。這個 repo 的事實前提讓答案跟一般 Rust
專案不同：repo 是 private、沒有任何 tag，`publish = false` 讓 `cargo publish`
根本不可能（#161 換回 crates.io 0.40.0 後，git pin 已不再是理由）。於是「可發佈」
不是「上架給世界」，而是「某個 commit 被標上版本號，產物能被自己與團隊重現安裝」。

## Decisions

- **維持 private，明確關閉 crates.io（`publish = false`）。** 上架等於公開原始碼，
  且不可逆（crates.io 的版本不能刪）；在沒有外部讀者的前提下，上架的收益是零。
  `publish = false` 是防止一次手滑的欄位；git pin 已隨 #161 移除，這個欄位現在
  是唯一的防線。
- **首發 `v0.1.0`，tag 對齊 `Cargo.toml`。** 0.x 期間 breaking 走 minor（0.1→0.2），
  於 release notes 標示；不維護 `CHANGELOG.md`。理由：release notes 由 GitHub 以 commit
  自動生成，加三行人工摘要就夠；手工維護的 changelog 在 0.x 只會變成第二份會過期的
  真相。
- **只出 `x86_64-unknown-linux-gnu`。** 「宣稱＝跑過」：作者只在 WSL 執行過，Windows
  原生沒有驗證，就不出 Windows binary。多平台的價值在有人真的用；沒驗過的 binary
  比沒有 binary 更糟——使用者會下載、會踩雷，而我們不會知道。
- **tag push 才觸發，先過版本守門與 `./scripts/check.sh`。** 現有 `ci.yml` 只跑 main
  push 與 PR，tag 不觸發它；因此 release workflow 必須自己擋「標到紅 commit」與
  「忘記 bump 版本」兩種錯。版本守門比對 tag（去 `v`）與 `Cargo.toml`，不一致即失敗。
- **產物是帶 checksum 的封裝，不是裸 binary。** `excel-rs-v<ver>-x86_64-unknown-linux-gnu.tar.gz`
  內含 binary、`README.md`、`LICENSE`，另附 `SHA256SUMS`。target triple 進檔名讓
  下載方不會拿錯；checksum 讓「下載到的就是我們建的」可被驗證。
- **Release 一律先 draft。** 人工確認附件與 notes 後才 publish；draft 對有 push 權限的
  協作者可見，正好是驗證需要的可見度。
- **`workflow_dispatch` 提供無 Release 的 dry-run。** 第一次推 tag 之前就要能驗證產物；
  dry-run 只留 workflow artifact。這讓「tag 是唯一觸發」不至於變成「錯了才發現」。
- **安裝說明寫兩條路：Release 附件、原始碼建置。** 並明寫 `cargo install excel-rs`
  不可用（等 #161）；`cargo install --git …--locked` 只當有 repo 權限者的一行備註。
- **README 是 zh-TW，開頭一行英文 tagline。** 讀者是團隊與未來的自己，不是外部訪客；
  英文 tagline 成本近零，公開那天不用重寫。
- **按鍵不抄進 README。** `src/vim.rs` 的 `KeybindingEntry`／`help_entries()`（六群、
  約 85 條）是唯一真相源，`?` 直接渲染它；README 只列「第一個五分鐘」的十個鍵，其餘
  指回 `?`。已知限制只寫行為級、每條一行，技術上限留在 ADR。
- **補上 MIT `LICENSE`（`Copyright (c) 2026 kotone-mygo`）。** manifest 早已宣告 MIT，
  但檔案不存在；發 binary 給團隊需要可轉散的授權文字。

## 不採用

- **上 crates.io**：`publish = false` 讓它現在做不到；做了等於公開原始碼，與 private 的決定衝突，
  而且不可逆。
- **三平台 build matrix**：只有 Linux 被驗過；沒驗過的產物是負債。
- **Windows binary 標「未驗證」**：標籤不會阻止下載，只會轉移責任。
- **維護 `CHANGELOG.md`**：與 GitHub 自動 notes 重複，且 0.x 變動頻繁時必然過期。
- **README 抄完整按鍵表**：第二個真相源，改 `:help` 時不會有人記得同步。
- **tag push 直接 published**：少了人工看 checksum 與附件的機會。
- **`--version` 塞 git hash**：版本與 tag 已由 workflow 守門，第二個版本標記只會增加歧義。

## Consequences

- 手動 `cargo publish` 會被 `publish = false` 擋下；真要上架得先改這份 ADR 並
  拿掉這個欄位。
- `main` 的 CI 不變；tag push 多一條 release workflow，跑 fmt／clippy／test 與 `--locked`
  建置。
- 每次加平台或改通路，都是這份 ADR 的修訂，且必須先有「在那個平台真的跑過」的證據。
- README 的已知限制清單是 #150 的輸出之一；本 ADR 只決定「放哪裡、寫多深」。
- 乾淨環境首次建置需要網路（crates.io registry）；這是 `--locked` 也解不掉的成本。
- 發佈後的維護節奏（版本、triage）不在本 ADR，屬 #150。

## 非範圍

公開 repo、crates.io 上架、Windows／macOS 產物、跨平台 CI matrix、程式碼簽章與公證、
SBOM、容器映像、CHANGELOG 檔、效能基準、發佈門檻與 known issues 定稿（#150）。

## 後續

- #150 發佈門檻與 known issues：決策見
  [ADR-0036](0036-release-gate-and-known-limitations.md)；首發 gate 是
  「已揭露的破壞性行為」而非零 known issues，存檔警告由 #165 實作。
- #161 calamine 移除 master pin（已完成，0.40.0）；「要不要上 crates.io」仍是新
  問題，private 的決定不變。
