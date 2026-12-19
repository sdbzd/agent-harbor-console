//! 控制台本地设置：语言、上次停留页面。
//!
//! 存在 `%APPDATA%\fag-console\settings.json`，与预设 / 对话历史同目录。
//! 只写本地，**不碰网关配置** —— 语言是控制台自己的偏好。

use crate::kernel::i18n::Lang;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Serialize, Deserialize, Default, Clone)]
pub struct Settings {
    /// "zh" / "en"
    #[serde(default)]
    pub lang: String,
    /// F4（2026-11-18 用户要求）：后端服务目录覆盖——用户在「后端服务」
    /// 卡片指定网关程序所在目录（如 G:\ai\FreeModels\fag-release），
    /// 空则跟随控制台启动目录推断。
    #[serde(default)]
    pub svc_dir: Option<String>,
    /// 轮询间隔（秒）。原为纯内存态（重启恢复默认 3s），2026-12-02 起
    /// 用户要求「改了就生效、重启不丢」，落盘到 settings.json。
    #[serde(default)]
    pub poll_secs: Option<u64>,
    /// 密钥页视图模式：false=分组（默认）/ true=列表表格。
    /// 用户 2026-12-02 要求两种模式自由切换，偏好记住。
    #[serde(default)]
    pub keys_list_mode: Option<bool>,
    /// Console appearance; missing or unfamiliar values retain the legacy light style.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub appearance: Option<String>,
}

impl Settings {
    pub fn graphite(&self) -> bool {
        matches!(self.appearance.as_deref(), Some("graphite" | "dark"))
    }

    pub fn lang(&self) -> Lang {
        Lang::parse(&self.lang).unwrap_or(Lang::Zh)
    }
}

/// 设置文件路径：`%APPDATA%\fag-console\settings.json`
///
/// 注意：`APPDATA` 在部分 shell / 服务里是**空串**，`var_os` 会返回 `Some("")`，
/// 直接 `PathBuf::from("")` 会让设置文件落到当前工作目录下（换个目录启动就丢）。
/// 所以空值一律当缺失，再退回 `%USERPROFILE%\AppData\Roaming`。
pub fn path() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .filter(|v| !v.is_empty())
                .map(|v| PathBuf::from(v).join("AppData").join("Roaming"))
        });
    if let Some(base) = base {
        let dir = base.join("fag-console");
        if std::fs::create_dir_all(&dir).is_ok() {
            return dir.join("settings.json");
        }
    }
    // 兜底：exe 所在目录。用 current_dir 的话，从不同目录启动会读到不同文件，
    // 语言偏好就"莫名其妙又变回中文"。
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."))
        .join("fag-console-settings.json")
}

/// 读取；文件不存在或损坏时返回默认值（默认中文），不 panic。
pub fn load() -> Settings {
    let p = path();
    let Ok(raw) = std::fs::read_to_string(&p) else {
        return Settings::default();
    };
    // 用户可能用记事本 / PowerShell 保存，带 UTF-8 BOM；serde_json 会直接报错，
    // 这里先剥掉，否则一改语言就静默退回中文。
    let raw = raw.trim_start_matches('\u{feff}');
    serde_json::from_str(raw).unwrap_or_default()
}

/// 原子写：先写 `.tmp` 再 rename。
pub fn save(s: &Settings) -> std::io::Result<()> {
    let p = path();
    let tmp = p.with_extension("json.tmp");
    let raw = serde_json::to_string_pretty(s).map_err(std::io::Error::other)?;
    std::fs::write(&tmp, raw)?;
    std::fs::rename(&tmp, &p)
}

pub fn load_lang() -> Lang {
    load().lang()
}

/// 只改语言，其余字段保留。
pub fn save_lang(l: Lang) -> std::io::Result<()> {
    let mut s = load();
    s.lang = l.as_str().to_string();
    save(&s)
}

/// 只改后端服务目录（F4），其余字段保留；None/空串 = 跟随启动目录推断。
pub fn save_svc_dir(dir: Option<String>) -> std::io::Result<()> {
    let mut s = load();
    s.svc_dir = dir.filter(|d| !d.trim().is_empty());
    save(&s)
}

/// 只改轮询间隔（秒），其余字段保留。重启后 `load().poll_secs` 会读到它。
pub fn save_poll_secs(v: u64) -> std::io::Result<()> {
    let mut s = load();
    s.poll_secs = Some(v.max(1));
    save(&s)
}

/// 只改密钥页视图模式偏好（分组=false / 列表=true），其余字段保留。
pub fn save_keys_list_mode(v: bool) -> std::io::Result<()> {
    let mut s = load();
    s.keys_list_mode = Some(v);
    save(&s)
}

pub fn save_graphite(enabled: bool) -> std::io::Result<()> {
    let mut s = load();
    s.appearance = Some(if enabled { "graphite" } else { "light" }.into());
    save(&s)
}

#[cfg(test)]
#[test]
fn appearance_keeps_legacy_default_and_round_trips_both_choices() {
    for (raw, expected) in [
        (r#"{ "lang": "zh", "poll_secs": 3 }"#, false),
        (r#"{ "appearance": "light" }"#, false),
        (r#"{ "appearance": "graphite" }"#, true),
        (r#"{ "appearance": "dark" }"#, true),
        (r#"{ "appearance": "unrecognized" }"#, false),
    ] {
        let original: Settings = serde_json::from_str(raw).unwrap();
        let reopened: Settings = serde_json::from_str(&serde_json::to_string(&original).unwrap()).unwrap();
        assert_eq!(reopened.graphite(), expected);
        assert_eq!(reopened.poll_secs, original.poll_secs);
        assert_eq!(reopened.lang, original.lang);
    }
}
