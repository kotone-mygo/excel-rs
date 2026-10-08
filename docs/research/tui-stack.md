# 研究：TUI 技術選型（Ratatui + crossterm 是否為本專案選型）

- Issue：kotone-mygo/excel-rs #2「研究 TUI 技術選型」
- Map：#1「Rust TUI 試算表 App（Excel MVP）+ 可開關 Vim 操控」
- 調查日期（UTC）：2026-10-08
- 方法：只認 primary sources（官方 docs、源碼 Cargo.toml、first-party API、spec）。每個小節末附來源連結。
- 結論先行：**採用 `ratatui 0.30.2` + `crossterm 0.29`（default features），Rust ≥ 1.88、edition 2024。`termwiz` 只列為備選（WezTerm-only 情境），`egui / iced / Tauri` 否決（皆非終端機 TUI，與 map Out of scope 衝突）。**

## 1. 推薦 stack

| 層 | 選型 | 版本（調查日最新） | 來源 |
|----|------|-------------------|------|
| TUI 渲染 | `ratatui` | `0.30.2`（2026-06-19 發布） | [docs.rs ratatui 0.30.2](https://docs.rs/ratatui/latest/ratatui/)、`Cargo.toml` 內 `version = "0.30.2"`（[ratatui/Cargo.toml](https://github.com/ratatui/ratatui/blob/main/ratatui/Cargo.toml)） |
| 終端後端 | `crossterm` | `0.29.0`（ratatui 0.30 預設配對） | [安裝頁明寫 ratatui 0.30.2 uses Crossterm 0.29 by default](https://ratatui.rs/installation/)、`Cargo.toml` 內 `version = "0.29.0"`（[crossterm/Cargo.toml](https://github.com/crossterm-rs/crossterm/blob/master/Cargo.toml)） |
| 備選後端 | `termwiz` | `0.23.3` | [docs.rs termwiz](https://docs.rs/termwiz/latest/termwiz/)（本報告僅建議 WezTerm-only 才考慮，見 §4） |
| 工具鏈 | Rust `≥ 1.88`，`edition = "2024"` | ratatui workspace `edition = "2024"`、`rust-version = "1.88.0"`；crossterm `edition = "2024"`、`rust-version = "1.85.0"` | [ratatui workspace Cargo.toml](https://github.com/ratatui/ratatui/blob/main/Cargo.toml)、[crossterm Cargo.toml](https://github.com/crossterm-rs/crossterm/blob/master/Cargo.toml)、[安裝頁 requires Rust 1.88 or newer](https://ratatui.rs/installation/) |
| 授權 | MIT（ratatui、crossterm 皆 MIT） | crate 頁標示 MIT | [docs.rs ratatui](https://docs.rs/ratatui/latest/ratatui/)（MIT，2026-09-10）、[docs.rs crossterm 0.29.0](https://docs.rs/crossterm/latest/crossterm/event/index.html)（MIT）、[crossterm README License](https://github.com/crossterm-rs/crossterm#license) |

`Cargo.toml` 最小可行依賴（見 §6）即 `ratatui = "0.30"` + `crossterm = "0.29"`，與官方 quickstart 一致（[docs.rs crate docs Quickstart: `cargo add ratatui crossterm`](https://docs.rs/ratatui/latest/ratatui/)）。

## 2. 生態活躍度（第一手數字，調查日現值）

| 專案 | crates.io | GitHub（`gh api repos/...` 現值） |
|------|-----------|----------------------------------|
| ratatui | `newest 0.30.2`，累計下載約 57.8M（`recent_downloads` 約 20.7M），`updated 2026-06-19`；官網自稱 6200+ 反向依賴、22.9k stars、57.7M 下載 | ★ 22,897，fork 798，open issues 202，`pushed 2026-10-07`（昨日仍有 push） |
| crossterm | `newest 0.29.0`，累計下載約 205M，`updated 2025-04-05` | ★ 4,238，fork 439，`pushed 2026-10-07`（昨日仍有 push） |
| termwiz | `newest 0.23.3`，累計下載約 25.6M，`updated 2025-03-20` | 上游為 `wez/wezterm` 單體倉（★ 約 29k，`pushed 2026-10-05`），`termwiz` 只是其子 crate，版本節奏跟 wezterm 走 |
| egui（對照） | `newest 0.36.2`，累計下載約 25.5M，`updated 2026-09-08` | ★ 約 31k，`pushed 2026-10-07`（活躍，但見 §7 否決理由：它是 GUI） |
| iced（對照） | `newest 0.14.0`，累計下載約 2.9M，`updated 2025-12-07` | ★ 約 31.7k，`pushed 2026-10-07`（活躍，但見 §7：它是 GUI，且官方自稱 experimental） |
| Tauri（對照） | `tauri newest 3.0.0-alpha.4`，累計下載約 34.9M，`updated 2026-10-01` | ★ 約 111k，`pushed 2026-10-08`（極活躍，但見 §7：它是 Webview 殼，非 TUI） |
| cursive（對照，其他 terminal UI） | `newest 0.21.1`，累計下載約 2.1M，`updated 2024-08-03` | 生態量級小 ratatui 一個數量級以上，且更新停在 2024-08（調查日已逾兩年無版） |

來源：

- 下載數／版本／更新日：`curl -A ... https://crates.io/api/v1/crates/<name>` 第一手 JSON（ratatui/crossterm/termwiz/termion/egui/iced/tauri/cursive/unicode-width 皆同法取得）；頁面版：[crates.io ratatui](https://crates.io/crates/ratatui)、[crates.io crossterm](https://crates.io/crates/crossterm)。
- 官網自稱數：[ratatui.rs 首頁](https://ratatui.rs/)（6200+ crates、22.9k stars、57.7M downloads；Netflix/OpenAI/xAI/OVH/Oxide/AWS/EA/Vercel/HF/GitButler 採用列名）。
- stars/pushed：`gh api repos/ratatui/ratatui`、`gh api repos/crossterm-rs/crossterm`、`gh api repos/emilk/egui`、`gh api repos/iced-rs/iced`、`gh api repos/tauri-apps/tauri`、`gh api repos/wez/wezterm` 現值；egui 補充：[github.com/emilk/egui About：immediate mode GUI in Rust, runs on web and native](https://github.com/emilk/egui)、[crossterm About：Cross platform terminal library](https://github.com/crossterm-rs/crossterm)。
- ratatui 系出 `tui-rs` fork（2023 起接續開發）：[docs.rs crate docs 首段 Ratatui was forked from tui-rs in 2023](https://docs.rs/ratatui/latest/ratatui/)。`tui-rs` 本體已不再是選項。

判讀：TUI 賽道內 ratatui 是下載量／反向依賴／近期維護三冠（昨日仍有 push、2026-06 發 0.30.2）；crossterm 是其預設後端且同樣昨日有 push。termwiz 量級相近但綁定 wezterm 單體倉。cursive 等其他 terminal UI 在量級與更新頻率上皆明顯落後。

## 3. grid 渲染：為何 Ratatui 對試算表是順風

- **Immediate rendering + intermediate buffers + diff**：每幀重繪全部 widgets，`Terminal::draw` 閉包拿 `Frame`，結束後做 diff、只把變更寫到終端機。這是官方渲染心智模型（[docs.rs Writing Applications](https://docs.rs/ratatui/latest/ratatui/) 引 [Rendering 概念頁](https://ratatui.rs/concepts/rendering/)；另見官網 [Fast & Lightweight：sub-millisecond rendering](https://ratatui.rs/)）。
- **`Table` widget 就是 grid 原語**：`Table::new(rows, widths)`，`Row`/`Cell` 組合，欄寬用 `Constraint`（與 `Layout` 同一約束系），支援 `header/footer/column_spacing/block/style`、`row/column/cell_highlight_style + highlight_symbol`、`TableState` 做 `StatefulWidget` 選取＋自動捲動到可視區（[docs.rs Table](https://docs.rs/ratatui/latest/ratatui/widgets/struct.Table.html)）。
- **`Layout` 約束式切分**：`Layout::vertical/horizontal([Length/Min/Fill/...])` 巢狀切 `Rect`，`render_widget(table, area)` 落點明確；試算表的「欄首列＋行首欄＋主格區＋狀態列」可直接映射為巢狀 Layout（[docs.rs Layout 範例](https://docs.rs/ratatui/latest/ratatui/)、[官網 Dynamic Layouts](https://ratatui.rs/)）。
- **Viewport 語意**：`Fullscreen / Inline / Fixed`，`Terminal::draw` 時按 backend 當前尺寸重算，resize 事件合併／遺失也不會用錯尺寸（[docs.rs Drawing the UI：If the terminal is resized…](https://docs.rs/ratatui/latest/ratatui/)）。
- **0.30 模組化拆分**：`ratatui`（app 入口，推薦）／`ratatui-core`（widget 庫用）／`ratatui-widgets`（內建 widgets）／`ratatui-crossterm|termion|termina|termwiz`（後端）／`ratatui-macros`；app 層只依 `ratatui` 即可（[docs.rs Crate Organization + ARCHITECTURE](https://docs.rs/ratatui/latest/ratatui/)）。
- **no_std 相容**：官網列 Pure Rust Reliability 含 no_std 支援（[ratatui.rs](https://ratatui.rs/)），另有 [Using no_std 概念頁](https://ratatui.rs/concepts/no-std/)。本專案用 std binary，但表示核心無 C 依賴、行為可預測。

試算表映射（一句話）：視窗＝`Table`＋`TableState`（viewport 內只渲染可視 rows；全量資料放 model 層，widget 只吃可視切片——大 grid 的效能關鍵在 model 側索引與避免每格獨立 `Span` 堆疊，此為後續 prototype 票驗證項）。

## 4. 後端比較：crossterm 預設，termwiz 備選，termion/termina 不取

官方立場：四後端 `Crossterm / Termion / Termwiz / Termina` 功能核心一致，但「無特殊理由就選 Crossterm，只因最常用、最好學」（[Backend Comparison 官方流程圖與結論：Choose Crossterm for most tasks](https://ratatui.rs/concepts/backends/comparison/)）。啟用方式為 feature 二選一（[docs.rs Features：crossterm/termion/termina/termwiz](https://docs.rs/ratatui/latest/ratatui/)、[安裝頁各後端 cargo add 指令](https://ratatui.rs/installation/)）。

| 後端 | 平台 | 本專案 verdict | 第一手依據 |
|------|------|---------------|-----------|
| crossterm 0.29 | Linux/Mac/Windows（含 Win7 起，見 Tested Terminals） | **採用（default feature）** | [docs.rs 預設啟用 crossterm，因 Linux/Mac/Windows 皆支援](https://docs.rs/ratatui/latest/ratatui/)；[crossterm README Tested Terminals：Win Console/Terminal、GNOME、Konsole、Kitty、Alacritty、macOS](https://github.com/crossterm-rs/crossterm#tested-terminals)；[安裝頁版本配對](https://ratatui.rs/installation/) |
| termwiz 0.23 | 跨平台（WezTerm 作者同一人維護的子 crate） | 備選：僅 WezTerm-only 部署才考慮 | [官方流程圖 Q1 Is the TUI only for Wezterm users? → Yes → Termwiz](https://ratatui.rs/concepts/backends/comparison/)；[安裝頁 termwiz 啟用指令](https://ratatui.rs/installation/) |
| termion 4.0.6 | **Redox/macOS/Linux（ANSI terminals），無 Windows**（且 ratatui workspace 註明 termion 不進 Windows 預設成員） | 否決：map 要求跨平台含 Windows；且官方流程圖把它排在 crossterm 之後 | [docs.rs termion：Supports Redox, Mac OS X, and Linux](https://docs.rs/termion/latest/termion/)；[ratatui workspace Cargo.toml：ratatui-termion doesn't compile on windows](https://github.com/ratatui/ratatui/blob/main/Cargo.toml) |
| termina 0.3 | 新後端、小眾 | 否決：官方流程圖最後順位，無採用誘因 | [官方流程圖 Q5 → Termina](https://ratatui.rs/concepts/backends/comparison/)；[安裝頁 termina 指令](https://ratatui.rs/installation/) |

注意：`cargo` 可把兩個不相容 crossterm 編進同一 binary，但 event 型別與終端狀態各自獨立——官方要求 app 的直接依賴與 ratatui 所選同 major（[安裝頁 Keep the direct Crossterm dependency on the same major version](https://ratatui.rs/installation/)）。故鎖 `0.29`。

## 5. 鍵盤／滑鼠／寬字元（Vim 操控與中文格的關鍵）

### 5.1 鍵盤（crossterm，Vim modal 的地基）

- 事件模型：`event::read()`（阻塞）／`event::poll(Duration)`（非阻塞，先 poll 再 read 保證不阻塞）；同執行緒只准用 `read/poll` 或 `EventStream` 其中一路；鍵盤事件需開 raw mode（[docs.rs crossterm event 模組](https://docs.rs/crossterm/latest/crossterm/event/index.html)）。
- `KeyEvent { code: KeyCode, modifiers: KeyModifiers, kind: KeyEventKind, state: KeyEventState }`：`kind`（Press/Repeat/Release）在 Unix 需開 `REPORT_EVENT_TYPES` 才有、Windows 恆有；`state` 需開 `DISAMBIGUATE_ESCAPE_CODES` 才有（[docs.rs KeyEvent](https://docs.rs/crossterm/latest/crossterm/event/struct.KeyEvent.html)）。
- `PushKeyboardEnhancementFlags` 開啟 Kitty keyboard protocol：補充分辨 modifier、消除 Esc 歧義（[docs.rs event 模組：Push/PopKeyboardEnhancementFlags + kitty keyboard protocol](https://docs.rs/crossterm/latest/crossterm/event/index.html)）。
- Vim toggle 映射：`KeyCode::Char / Esc / Enter / Backspace / Tab / 上下左右 / Home/End/PageUp/PageDown`＋`KeyModifiers(SHIFT|CONTROL|ALT)`＋`kind == Press` 過濾（避免 Repeat 連發誤觸模式切換）——型別全部來自上述 `KeyEvent` 四元組；跨平台修飾鍵語意以 Kitty enhancement flags 補強。

### 5.2 滑鼠／焦點／貼上

- 預設關閉，需 `EnableMouseCapture / EnableFocusChange / EnableBracketedPaste` 顯式開啟（[docs.rs event：Mouse and Focus Events not enabled by default](https://docs.rs/crossterm/latest/crossterm/event/index.html)）；crossterm README 事件列明 press/release/position/button/drag＋resize＋SHIFT|ALT|CTRL 修飾＋`poll/read`＋`event-stream`（[crossterm README Features→Event](https://github.com/crossterm-rs/crossterm#features)）。
- Ratatui 側開關：[Mouse Capture 概念頁](https://ratatui.rs/concepts/backends/mouse-capture/)、[Alternate Screen](https://ratatui.rs/concepts/backends/alternate-screen/)、[Raw Mode](https://ratatui.rs/concepts/backends/raw-mode/)。MVP 可先不開滑鼠（鍵盤優先），留 `EnableMouseCapture` 作後續票開關。

### 5.3 寬字元／CJK（中文試算表的生死線）

- 寬度標準：`unicode-width 0.2.2` 依 [Unicode Standard Annex #11](http://www.unicode.org/reports/tr11/)（另含 emoji ZWJ／modifier／presentation 序列、CJK `width_cjk` 等規則），`no_std`（[docs.rs unicode-width](https://docs.rs/unicode-width/latest/unicode_width/)）；crates.io 現值 `newest 0.2.2`、累計下載約 854M（`curl crates.io/api/v1/crates/unicode-width`）。
- Ratatui `Buffer/Cell` 以字元寬度排版；`Table` 欄寬 `Constraint::Length` 計的是**列數**，CJK 全形字佔 2 列——欄寬計算必須走 `UnicodeWidthStr::width`（含 `width_cjk` 取捨），否則中文格會錯位。此為後續 prototype 必驗項（中文＋emoji 混排 snapshot）。
- 限制先行揭露：ratatui 官方 snapshot 指南明寫「Asserting with color is not supported as of now」（[Testing with insta snapshots](https://ratatui.rs/recipes/testing/snapshots/) 引 [issue #1402](https://github.com/ratatui/ratatui/issues/1402)）——顏色斷言走 `Buffer` 級比對或 `assert_buffer_lines`，見 §6／§8。

## 6. 測試手段（官方配方，可直接進測試策略票）

1. **`TestBackend` 記憶體後端**：`Terminal::new(TestBackend::new(80, 20))`，`draw` 後 `assert_buffer / assert_buffer_lines / assert_cursor_position / assert_scrollback*`（[docs.rs TestBackend](https://docs.rs/ratatui/latest/ratatui/backend/struct.TestBackend.html)；源碼 `ratatui-core/src/.../backend/test.rs`）。
2. **`insta` snapshot 官方配方**：`cargo install cargo-insta`＋`cargo add insta --dev`，固定終端尺寸（如 80×20），`assert_snapshot!(terminal.backend())`，`cargo insta review` 收斂（[Testing with insta snapshots 全頁](https://ratatui.rs/recipes/testing/snapshots/)；入口 [Testing Apps](https://ratatui.rs/recipes/testing/)）。
3. **分層建議（官方口徑）**：widget 單元測試直接對 `Buffer` 寫，不經 backend；`TestBackend` 留給整幅 UI 的整合測試（[docs.rs TestBackend 注意段](https://docs.rs/ratatui/latest/ratatui/backend/struct.TestBackend.html)）。
4. **E2E（PTY）**：`TestBackend` 不覆蓋 event loop／按鍵處理／終端 setup-teardown／exit code；重要使用者流程用偽終端跑 binary、餵輸入、斷言畫面，官方點名 [`termlens`](https://github.com/vyncint/termlens) 作補充（[同 snapshot 頁末段](https://ratatui.rs/recipes/testing/snapshots/)）。Vim 模式切換的 E2E 即走此層。
5. **dev 依賴**：`insta`（snapshot）、`pretty_assertions`／`rstest`（ratatui 本體 dev 用，見 [docs.rs Dependencies](https://docs.rs/ratatui/latest/ratatui/)）。

## 7. 最小可行依賴表（MVP 起手式）

```toml
[package]
name = "excel-rs"          # greenfield binary crate（map Standing preferences）
edition = "2024"
rust-version = "1.88"      # 對齊 ratatui 0.30.2 MSRV

[dependencies]
ratatui = "0.30.2"         # 預設 features（含 crossterm 後端）；只用一個後端，不要多開
crossterm = "0.29"          # 與 ratatui 同 major；event::read/poll、KeyEvent、滑鼠/貼上開關都走它

[dev-dependencies]
insta = "1"                # 官方 snapshot 配方
```

- 為何這樣鎖：官方安裝頁要求 ratatui 0.30.2 配 crossterm 0.29 且直接依賴同 major（[安裝頁](https://ratatui.rs/installation/)）；ratatui 預設 feature 即 crossterm（[docs.rs Features default](https://docs.rs/ratatui/latest/ratatui/)）；app 層直接依 backend 並用 `crossterm::event`（官方建議 app 用直接依賴比 `ratatui::crossterm` 重匯出更清晰，[同安裝頁](https://ratatui.rs/installation/)）。
- 不預裝：`serde`（主題持久化才開，[docs.rs serde feature](https://docs.rs/ratatui/latest/ratatui/)）、`palette`、`scrolling-regions`、`termina/termion/termwiz` 後端（單後端原則）。

## 8. 否決理由（每個否決回到第一手來源＋map 約束）

| 候選 | 否決理由 |
|------|---------|
| **egui**（0.36.2） | 它是 **GUI**（GPU/視窗），不是終端機 TUI：官方自述 "an easy-to-use immediate mode GUI … runs on both web and native"，demo 需 `wgpu`、Linux 還要裝 gtk/xcb 等系統依賴（[egui README Goals/Demo/Dependencies](https://github.com/emilk/egui)）；整合模型是每幀交 input／收 output mesh／自己畫三角（[egui README Integrations](https://github.com/emilk/egui)），與「終端機 grid＋Cell diff」完全不同賽道。map 已定 Out of scope：GUI 不在此 effort（[map #1](https://github.com/kotone-mygo/excel-rs/issues/1)）。另：egui 非原生外觀、API 仍在 flux（同 README State）。 |
| **iced**（0.14.0） | 同為 **cross-platform GUI**（Elm 啟發，window/widget/wgpu 模型），且官方文件自承 **experimental software**（[docs.rs iced Disclaimer](https://docs.rs/iced/latest/iced/)）；首頁定位 cross-platform GUI（[iced.rs](https://iced.rs/)）。依賴樹（`iced_winit/iced_wgpu/wgpu`，見 [docs.rs Dependencies](https://docs.rs/iced/latest/iced/)）為視窗程式服務，與 TUI 無關＋引入 GPU 工具鏈重量。map Out of scope 同上。 |
| **Tauri**（2.0／crate 3.0.0-alpha.4） | 它是 **OS 原生 web renderer 殼＋任意前端框架**（[tauri.app：By using the OS's native web renderer… 600KB；Bring your existing web stack](https://tauri.app/)），交付物是桌面/行動 App（Linux/macOS/Windows/Android/iOS），不是終端機畫面。需要前端（JS）＋系統 webview，與「純 Rust TUI binary、SSH 可用」背道而馳。map Out of scope 同上。 |
| **cursive** 等其他 terminal UI | 量級與新鮮度落後（見 §2：cursive crate 更新停 2024-08，下載量僅 ratatui 零頭）；ratatui 已是 `tui-rs` 正統後繼（[docs.rs fork 聲明](https://docs.rs/ratatui/latest/ratatui/)），社群 widget／配方（Table、snapshot 測試）皆繞 ratatui 累積。無切換誘因。 |
| **termion / termina 後端** | 見 §4：termion 無 Windows（與跨平台需求衝突）、termina 小眾順位最後。 |
| **termwiz 作預設** | 見 §4：官方只推薦 WezTerm-only 情境；預設選它等於放棄最廣終端相容性與最多範例。列為備選，不進 MVP 依賴表。 |

## 9. 風險與後續票提示（非本票決策，留給 map）

- 大 grid 效能（萬格級渲染／公式重算）官方只給 sub-millisecond 定性句（[ratatui.rs](https://ratatui.rs/)），無本專案形狀的基準——需 prototype 票實測 viewport 切片＋`TableState` 捲動。
- 中文 IME 輸入、系統剪貼簿（OSC52／`bracketed-paste` feature）、CJK 欄寬：crossterm 有 `bracketed-paste`／`osc52` feature flags（[crossterm README Feature Flags](https://github.com/crossterm-rs/crossterm#feature-flags)），但端到端中文輸入需 PTY 實測。
- 顏色 snapshot 不支援（[issue #1402](https://github.com/ratatui/ratatui/issues/1402)）——測試策略票需把顏色斷言改走 `Buffer` 級。

---

### 來源清單（primary only，調查日現值）

- [ratatui.rs 首頁](https://ratatui.rs/)（版本 0.30.2、反向依賴/stars/下載數、no_std、渲染/佈局主張）
- [docs.rs ratatui 0.30.2](https://docs.rs/ratatui/latest/ratatui/)（fork 自 tui-rs、quickstart、crate 組織、features、Table/Layout/TestBackend 語意）
- [安裝頁](https://ratatui.rs/installation/)（Rust 1.88、crossterm 0.29 配對、同 major 要求、各後端指令）
- [Backend Comparison](https://ratatui.rs/concepts/backends/comparison/)（四後端流程圖、Choose Crossterm）
- [docs.rs crossterm event](https://docs.rs/crossterm/latest/crossterm/event/index.html)、[docs.rs KeyEvent](https://docs.rs/crossterm/latest/crossterm/event/struct.KeyEvent.html)（read/poll、mouse/focus 開關、Kitty protocol、KeyEvent 四元組）
- [crossterm README](https://github.com/crossterm-rs/crossterm)（跨平台、Tested Terminals、Event/Feature Flags/Dependency Justification）
- [crossterm Cargo.toml](https://github.com/crossterm-rs/crossterm/blob/master/Cargo.toml)（edition 2024、rust-version 1.85）
- [ratatui workspace Cargo.toml](https://github.com/ratatui/ratatui/blob/main/Cargo.toml)（edition 2024、rust-version 1.88.0、termion 不進 Windows 預設成員）
- [docs.rs Table](https://docs.rs/ratatui/latest/ratatui/widgets/struct.Table.html)、[docs.rs TestBackend](https://docs.rs/ratatui/latest/ratatui/backend/struct.TestBackend.html)
- [Testing Apps](https://ratatui.rs/recipes/testing/)、[Testing with insta snapshots](https://ratatui.rs/recipes/testing/snapshots/)（含 termlens PTY 段、顏色限制、issue #1402）
- [docs.rs termion](https://docs.rs/termion/latest/termion/)（Redox/macOS/Linux only）
- [docs.rs unicode-width](https://docs.rs/unicode-width/latest/unicode_width/)（UAX #11、emoji/CJK 規則、no_std）
- [egui README](https://github.com/emilk/egui)（GUI 定位、wgpu/demo 系統依賴、integrations、State/flux）
- [docs.rs iced](https://docs.rs/iced/latest/iced/)（experimental、GUI、winit/wgpu 依賴）、[iced.rs](https://iced.rs/)（cross-platform GUI）
- [tauri.app](https://tauri.app/)（native web renderer、跨 OS 交付、前端無關）
- crates.io API（`curl -A excel-rs-research/1.0 https://crates.io/api/v1/crates/<ratatui|crossterm|termwiz|termion|egui|iced|tauri|cursive|unicode-width>`）＋ [crates.io ratatui](https://crates.io/crates/ratatui)、[crates.io crossterm](https://crates.io/crates/crossterm)
- `gh api repos/{ratatui/ratatui,crossterm-rs/crossterm,emilk/egui,iced-rs/iced,tauri-apps/tauri,wez/wezterm}`（stars/pushed 現值）
