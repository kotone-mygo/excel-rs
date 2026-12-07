# 發佈可見性：第一次 publish 時把 repo 轉成 public

Status: accepted（2026-12-07）。修訂 ADR-0035 的「維持 private」與 ADR-0036 的
可見性前提；`publish = false`、Linux-only、draft→驗證→publish、gate 四條與
24 小時回歸都不變。

#148 決定的發佈通路是 private repo：沒有外部讀者，上架 crates.io 等於不可逆地
公開原始碼。第一次發佈現在要讓 repo 外的人下載；binary 是產物，原始碼是代價。
這份 ADR 只回答「可見性什麼時候、用什麼條件改變」，其餘通路決策留在 ADR-0035。

## Decisions

- **第一次 publish 前才轉 public。** cleanup、dry-run、重打 tag、draft 產物上的
  checksum／PTY／人工驗證全部在 private 完成；轉 public 與 publish 是同一個
  動作的兩步，中間不開「公開但還沒發佈」的窗口。轉 public 後 draft 仍不對外
  可見，publish 才可見。
- **歷史不改寫。** 整段 commit 歷史的作者 email 與 private 時期的文件一起公開。
  重寫歷史會換掉所有 SHA、使 tag 與 draft 失效，成本遠大於一個本來就掛在
  GitHub 帳號上的 email；舊 blob 裡的本機絕對路徑留在歷史，但不再出現在
  HEAD。
- **公開前只清公開介面。** `docs/notes/28-numeric-prefix.md` 從 `.scratch/`
  移入，清掉絕對路徑與 session id；`research/calamine-upgrade` 分支刪除（唯一
  的檔案自己說 never-merge，內容含本機路徑與 harness 細節，研究對象 0.36→0.38
  已被 0.40 取代）；其餘 5 個分支保留。`.scratch/` 此後只在 `.gitignore`，
  不再有 tracked 檔。
- **不上 crates.io。** `publish = false` 留著：公開 repo 與上架是兩件事，上架
  是另一個不可逆決定（ADR-0035 的理由不變）。
- **README 維持 zh-TW。** 安裝段只把「private／團隊權限」改成現況，並說「還沒
  上架 crates.io」；語言轉換與英文 quickstart 是另一個 effort。
- **gate 與 24 小時回歸不變。** 公開後 release asset 對所有人可下載；發佈後
  仍用 published asset 回歸 checksum、smoke 與 crash recovery，失敗先停下問
  維護者，再決定刪 release/tag。

## 不採用

- **維持 private、只給協作者。** 第一次發佈的讀者就是 repo 外的人；private
  的 release 對他們不可見，等於沒有發佈。
- **公開的同時上 crates.io。** 兩件事的不可逆程度與維護成本不同；`cargo
  publish` 的版本不能刪，repo 公開至少還能改回 private（fork 除外）。
- **改寫歷史隱藏作者 email 與舊路徑。** 整段歷史、tag 與 draft 都要重做，
  換來的只是歷史裡少一個 email；HEAD 才是使用者會讀的東西。
- **保留 `research/calamine-upgrade` 並 scrub。** 分支歷史一樣含舊路徑；重寫
  一個不 merge 的研究分支不如刪掉，知識已在 ADR-0034 與 issue。
- **翻譯 README 再公開。** 讀者與 issue 語言都是 zh-TW；翻譯是獨立工作。

## Consequences

- 公開後任何人可以 clone、fork、開 issue；triage labels 與節奏不變
  （ADR-0036）。
- 刪掉已 publish 的 release/tag 仍然看得到（下載紀錄、fork 可能留著）；
  runbook §6 的「壞的 asset 不要留」優先於「刪除很顯眼」。
- 公開 repo 的 `.gitignore` 補上本機工具目錄；`.git/info/exclude` 仍由
  `scripts/worktree.sh` 在 worktree 裡忽略 `.agents` symlink，是機器本地的
  例外，不是 shared 規則。
- ADR-0035／0036 保留原文，只加修訂註記；未來改通路要再修訂這份 ADR。

## 非範圍

crates.io 上架、Windows／macOS 產物、README 英文化、既有 ADR 的 `.scratch`
死引用、Action SHA pinning、SECURITY.md 與 issue 模板。

## 後續

- 公開後 24 小時回歸與 triage 照 `docs/release.md`。
- 若未來要上 crates.io，先修訂 ADR-0035 與這份 ADR，再移除 `publish = false`。
