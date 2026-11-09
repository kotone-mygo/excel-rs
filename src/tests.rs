//! Crate-root behavior tests: scripted keys/paste → `AppState` → screen/queries.
//!
//! #75：`Harness` 與行為測試住在 `app` 之外，讓 #76–#78 的欄位私有化由編譯器
//! 守門。`app` 只留一個內部 seam（整快照與失敗回滾）。

mod navigation;

mod mouse;

mod layout;

mod input;

mod open;

mod cmdline;

mod modes;

mod structure;

mod search;

mod history;

mod overlays;

mod spill;

mod formula_rows;

mod prefix;

mod paste;

mod range_edit;
