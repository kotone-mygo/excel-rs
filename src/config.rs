//! TOML config 寬容載入（`[vim] enabled`、`[mouse] enabled`，多餘鍵忽略）。
//!
//! - 缺檔：全預設啟動，無警告。
//! - 壞檔（讀失敗 / 解析失敗）：預設啟動 + 警告字串（由 `app` 顯示於 status bar）。
//! - 多餘鍵：忽略。

use std::path::{Path, PathBuf};

use serde::Deserialize;

/// Vim 開關設定。
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct VimConfig {
    /// Vim 操控是否啟用，預設 `true`。
    #[serde(default = "default_vim_enabled")]
    pub enabled: bool,
}

fn default_vim_enabled() -> bool {
    true
}

impl Default for VimConfig {
    fn default() -> Self {
        Self { enabled: true }
    }
}

/// 滑鼠擷取設定（#104）。
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct MouseConfig {
    /// 啟動時是否擷取滑鼠，預設 `true`。
    #[serde(default = "default_mouse_enabled")]
    pub enabled: bool,
}

fn default_mouse_enabled() -> bool {
    true
}

impl Default for MouseConfig {
    fn default() -> Self {
        Self { enabled: true }
    }
}

/// 全域設定（`[vim]`、`[mouse]`）。
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
pub struct Config {
    /// Vim 設定；缺段落時用預設。
    #[serde(default)]
    pub vim: VimConfig,
    /// 滑鼠擷取設定；缺段落時用預設（開啟）。
    #[serde(default)]
    pub mouse: MouseConfig,
}

/// 預設 config 路徑：`$XDG_CONFIG_HOME/excel-rs/config.toml`，
/// 未設則 `$HOME/.config/excel-rs/config.toml`。
pub fn default_path() -> PathBuf {
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        if !xdg.is_empty() {
            return PathBuf::from(xdg).join("excel-rs").join("config.toml");
        }
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
    PathBuf::from(home)
        .join(".config")
        .join("excel-rs")
        .join("config.toml")
}

/// 寬容解析 TOML 字串：成功回傳 `(config, None)`；
/// 失敗回傳 `(Config::default(), Some(warning))`。多餘鍵一律忽略。
pub fn parse_tolerant(contents: &str) -> (Config, Option<String>) {
    match toml::from_str::<Config>(contents) {
        Ok(cfg) => (cfg, None),
        Err(e) => (
            Config::default(),
            Some(format!("config 解析失敗，已用預設啟動：{e}")),
        ),
    }
}

/// 由指定路徑寬容載入：缺檔回 `(default, None)`；
/// 讀取/解析失敗回 `(default, Some(warning))`。
pub fn load_from_path(path: &Path) -> (Config, Option<String>) {
    match std::fs::read_to_string(path) {
        Ok(contents) => parse_tolerant(&contents),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Config::default(), None),
        Err(e) => (
            Config::default(),
            Some(format!("config 讀取失敗，已用預設啟動：{e}")),
        ),
    }
}

/// 由預設路徑寬容載入（啟動入口）。
pub fn load() -> (Config, Option<String>) {
    load_from_path(&default_path())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn missing_file_uses_defaults_without_warning() {
        let dir = std::env::temp_dir().join(format!(
            "excel-rs-cfg-missing-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path = dir.join("no-such-config.toml");
        let (cfg, warning) = load_from_path(&path);
        assert_eq!(cfg, Config::default());
        assert!(cfg.vim.enabled);
        assert!(warning.is_none());
    }

    #[test]
    fn bad_toml_falls_back_to_defaults_with_warning() {
        let (cfg, warning) = parse_tolerant("[[[ not valid toml");
        assert_eq!(cfg, Config::default());
        let w = warning.expect("bad config must produce a warning");
        assert!(
            w.contains("預設"),
            "warning should mention fallback, got: {w}"
        );
    }

    #[test]
    fn extra_keys_are_ignored() {
        let (cfg, warning) = parse_tolerant(
            r#"
[vim]
enabled = false

[unknown_section]
foo = 1

[another]
bar = "x"
"#,
        );
        assert!(
            warning.is_none(),
            "extra keys must not warn, got: {warning:?}"
        );
        assert!(!cfg.vim.enabled);
    }

    #[test]
    fn extra_keys_inside_vim_are_ignored() {
        let (cfg, warning) = parse_tolerant(
            r#"
[vim]
enabled = false
typo_key = true
future_opt = 42
"#,
        );
        assert!(
            warning.is_none(),
            "extra keys must not warn, got: {warning:?}"
        );
        assert!(!cfg.vim.enabled);
    }

    #[test]
    fn empty_file_uses_defaults() {
        let (cfg, warning) = parse_tolerant("");
        assert!(warning.is_none());
        assert_eq!(cfg, Config::default());
    }

    #[test]
    fn vim_disabled_is_respected() {
        let (cfg, _) = parse_tolerant("[vim]\nenabled = false\n");
        assert!(!cfg.vim.enabled);
        let (cfg2, _) = parse_tolerant("[vim]\nenabled = true\n");
        assert!(cfg2.vim.enabled);
    }

    #[test]
    fn mouse_defaults_to_enabled_when_section_missing() {
        let (cfg, warning) = parse_tolerant("[vim]\nenabled = true\n");
        assert!(warning.is_none());
        assert!(cfg.mouse.enabled, "mouse must default on");
        assert!(Config::default().mouse.enabled);
    }

    #[test]
    fn mouse_disabled_is_respected() {
        let (cfg, warning) = parse_tolerant("[mouse]\nenabled = false\n");
        assert!(warning.is_none(), "mouse config must not warn: {warning:?}");
        assert!(!cfg.mouse.enabled);
        let (cfg2, _) = parse_tolerant("[mouse]\nenabled = true\n");
        assert!(cfg2.mouse.enabled);
    }

    #[test]
    fn extra_keys_inside_mouse_are_ignored() {
        let (cfg, warning) = parse_tolerant("[mouse]\nenabled = false\nfuture_opt = 1\n");
        assert!(
            warning.is_none(),
            "extra keys must not warn, got: {warning:?}"
        );
        assert!(!cfg.mouse.enabled);
    }

    #[test]
    fn bad_file_on_disk_falls_back_with_warning() {
        let mut p = std::env::temp_dir();
        p.push(format!(
            "excel-rs-bad-{}.toml",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        {
            let mut f = std::fs::File::create(&p).unwrap();
            writeln!(f, "[[[ broken").unwrap();
        }
        let (cfg, warning) = load_from_path(&p);
        assert_eq!(cfg, Config::default());
        assert!(warning.is_some());
        let _ = std::fs::remove_file(&p);
    }
}
