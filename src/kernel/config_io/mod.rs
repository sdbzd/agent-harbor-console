//! 配置文件直读写（config.yaml / keys.yaml）。
//!
//! 三条硬约束：
//! 1. **定点改写**：只替换目标行，其余字节原样保留——`serde_yaml` 往返会抹掉注释。
//! 2. **原子写**：先写 `.tmp` 再 `rename`，中途失败不会留下半截文件。
//! 3. **写前自检**：落盘前重新解析一遍，解析不过直接拒绝。
//!
//! 所有写操作只有一个入口：[`ConfigIo::mutate`]。调用方拿到一个
//! [`Edits`]（渠道块内的可变视图），用 `set_scalar` / `list_add` /
//! `list_remove` / `list_replace` 描述「要改什么」，读文件、定位、备份、
//! 校验、原子替换全部由 `mutate` 处理。不要再为每个操作写一个方法。

use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub mod edits;
pub mod yaml;

pub use edits::*;
pub use yaml::*;

/// 用户环境默认网关目录（设置页可改）。
///
/// 【只在「可执行文件旁边找不到 config.yaml」时兜底】实际部署目录是
/// `G:\ai\FreeModels\fag-release`（控制台和 `free-agent-gateway.exe`、
/// `config.yaml` 同目录），而 `free-agent-gateway` 是**仓库**目录。
/// 两者不是一回事：2026-11-13 用户报「模型页 auto 列开关点不动」，根因就是
/// 控制台写仓库的 `config.yaml`、网关读 `fag-release\config.yaml` ——
/// 写进去的值网关永远看不到，`/admin/config` 也永远是旧值。
/// 所以默认目录必须跟着「可执行文件所在目录」走，见 [`default_config_dir`]。
pub const DEFAULT_GATEWAY_DIR: &str = ".";

/// 控制台实际该读写哪份 `config.yaml`。
///
/// 顺序：
/// 1. 环境变量 `FAG_GATEWAY_DIR`（显式指定，优先级最高）；
/// 2. 可执行文件所在目录（部署形态：与 `free-agent-gateway.exe` 同目录）；
/// 3. [`DEFAULT_GATEWAY_DIR`]（仓库根，开发形态）。
///
/// **不要改成「永远用 DEFAULT_GATEWAY_DIR」**：那会让部署形态的控制台写错文件，
/// 而 UI 上完全看不出来（开关照画、点完就回弹）。
pub fn default_config_dir() -> PathBuf {
    std::env::var("FAG_GATEWAY_DIR").ok()
        .filter(|dir| !dir.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(discover_config_dir)
}

/// Deployment fallback without rereading the ambient override.
/// Call only after the caller has resolved its explicit precedence.
pub(crate) fn discover_config_dir() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        let mut dir = exe.parent().map(Path::to_path_buf);
        // 去掉 target\release\ 之类的构建目录，向上找 config.yaml
        for _ in 0..4 {
            let Some(d) = dir else { break };
            if d.join("config.yaml").is_file() {
                return d;
            }
            dir = d.parent().map(Path::to_path_buf);
        }
    }
    PathBuf::from(DEFAULT_GATEWAY_DIR)
}

/// 保留的备份份数。
const KEEP_BACKUPS: usize = 5;

/// 改哪个文件。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// `config.yaml`：渠道开关、`disabled_keys` 停用名单。
    Config,
    /// `keys.yaml`：渠道的密钥明文。
    Keys,
}

impl Target {
    fn file(self) -> &'static str {
        match self {
            Target::Config => "config.yaml",
            Target::Keys => "keys.yaml",
        }
    }
}

#[derive(Clone, Debug)]
pub struct ConfigIo {
    dir: PathBuf,
}

impl Default for ConfigIo {
    fn default() -> Self {
        Self::new(default_config_dir())
    }
}

/// Only the canonical, direct IPv4 loopback HTTP endpoint is eligible for
/// local-file Auto controls. This is a configuration target check, not proof
/// of the identity of a detached process currently listening on the port.
pub fn auto_file_target_port(base: &str) -> Option<u16> {
    let port = base.trim_end_matches('/').strip_prefix("http://127.0.0.1:")?;
    let parsed = port.parse::<u16>().ok()?;
    (parsed != 0 && parsed.to_string() == port).then_some(parsed)
}

fn auto_exclusions_for_target(v: &serde_yaml::Value, port: u16) -> Result<Vec<String>, String> {
    let server = v.get("server").filter(|v| v.is_mapping())
        .ok_or_else(|| "Unverified local server configuration".to_owned())?;
    let bind = match server.get("host") {
        None => "127.0.0.1", // Core's documented source default
        Some(v) => v.as_str().ok_or_else(|| "Invalid local server host".to_owned())?,
    };
    let configured_port = match server.get("port") {
        None => 9000, // Core's source default, only for a successfully parsed mapping
        Some(v) => v.as_u64().and_then(|n| u16::try_from(n).ok()).filter(|n| *n != 0)
            .ok_or_else(|| "Invalid local server port".to_owned())?,
    };
    if !matches!(bind, "127.0.0.1") || configured_port != port {
        return Err("Selected endpoint does not match the local config.yaml server".into());
    }
    let Some(adaptive) = v.get("adaptive_routing") else { return Ok(Vec::new()); };
    if !adaptive.is_mapping() { return Err("Invalid adaptive routing configuration".into()); }
    let Some(list) = adaptive.get("exclude_models") else { return Ok(Vec::new()); };
    list.as_sequence().ok_or_else(|| "Invalid Auto exclusion list".to_owned())?
        .iter().map(|item| item.as_str().map(str::to_owned)
            .ok_or_else(|| "Invalid Auto exclusion entry".to_owned())).collect()
}

impl ConfigIo {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn config_path(&self) -> PathBuf {
        self.dir.join(Target::Config.file())
    }

    pub fn keys_path(&self) -> PathBuf {
        self.dir.join(Target::Keys.file())
    }

    fn path(&self, target: Target) -> PathBuf {
        self.dir.join(target.file())
    }

    // ── 读 ────────────────────────────────────────────────────────────────

    /// 渠道 → 启用状态。缺 `enabled` 视为启用。
    pub fn read_enabled(&self) -> Result<HashMap<String, bool>, String> {
        let text = self.read(&self.config_path())?;
        let doc: serde_yaml::Value =
            serde_yaml::from_str(&text).map_err(|e| format!("config.yaml 解析失败：{e}"))?;
        let mut out = HashMap::new();
        if let Some(providers) = doc.get("providers").and_then(|v| v.as_mapping()) {
            for (name, cfg) in providers {
                let Some(name) = name.as_str() else { continue };
                let enabled = cfg.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true);
                out.insert(name.to_string(), enabled);
            }
        }
        Ok(out)
    }

    /// 渠道 → 明文密钥列表（keys.yaml）。
    pub fn read_keys(&self) -> Result<HashMap<String, Vec<String>>, String> {
        let text = self.read(&self.keys_path())?;
        let doc: serde_yaml::Value =
            serde_yaml::from_str(&text).map_err(|e| format!("keys.yaml 解析失败：{e}"))?;
        let mut out = HashMap::new();
        if let Some(providers) = doc.get("providers").and_then(|v| v.as_mapping()) {
            for (name, cfg) in providers {
                let Some(name) = name.as_str() else { continue };
                let list = cfg.get("api_keys").and_then(|v| v.as_sequence());
                let list = list
                    .map(|seq| {
                        seq.iter()
                            .filter_map(|v| v.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default();
                out.insert(name.to_string(), list);
            }
        }
        Ok(out)
    }

    /// 渠道 → 停用指纹（config.yaml 的 `disabled_keys`）。
    pub fn read_disabled_keys(&self) -> Result<HashMap<String, Vec<String>>, String> {
        let text = self.read(&self.config_path())?;
        let doc: serde_yaml::Value =
            serde_yaml::from_str(&text).map_err(|e| format!("config.yaml 解析失败：{e}"))?;
        let mut out = HashMap::new();
        if let Some(providers) = doc.get("providers").and_then(|v| v.as_mapping()) {
            for (name, cfg) in providers {
                let Some(name) = name.as_str() else { continue };
                let list = cfg.get("disabled_keys").and_then(|v| v.as_sequence());
                let list = list
                    .map(|seq| {
                        seq.iter()
                            .filter_map(|v| v.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default();
                out.insert(name.to_string(), list);
            }
        }
        Ok(out)
    }

    /// 按指纹找明文。找不到说明 UI 状态过期了。
    pub fn find_value(&self, provider: &str, key_id: &str) -> Result<String, String> {
        let keys = self.read_keys()?;
        keys.get(provider)
            .ok_or_else(|| format!("keys.yaml 里没有渠道 {provider}"))?
            .iter()
            .find(|v| key_fingerprint(v) == key_id)
            .cloned()
            .ok_or_else(|| format!("渠道 {provider} 里找不到指纹 {key_id}（可能已被删除）"))
    }

    // ── 写：唯一入口 ──────────────────────────────────────────────────────

    /// 配置文件变更的唯一入口。
    ///
    /// 读文件 → 定位 `providers.<provider>` 块 → 把 [`Edits`] 交给调用方定点改
    /// → 写前自检 → 备份 → 原子替换。没有实际改动时直接返回，不落盘、不产生备份。
    ///
    /// 用法：
    /// ```ignore
    /// io.mutate(Target::Config, "alpha", |e| e.set_scalar("enabled", "false"))?;
    /// io.mutate(Target::Keys, "alpha", |e| e.list_add("api_keys", "sk-xxx"))?;
    /// ```
    pub fn mutate<F>(&self, target: Target, provider: &str, apply: F) -> Result<(), String>
    where
        F: FnOnce(&mut Edits<'_>) -> Result<(), String>,
    {
        let path = self.path(target);
        let text = self.read(&path)?;
        let original = split_lines(&text);
        let mut lines = original.clone();
        let (start, end) = provider_block(&lines, provider)
            .ok_or_else(|| format!("{} 里没有渠道 `{provider}`", target.file()))?;
        {
            let mut edits = Edits {
                lines: &mut lines,
                provider,
                start,
                end,
                append: false,
            };
            apply(&mut edits)?;
        }
        if lines == original {
            return Ok(());
        }
        self.commit(&path, &join_lines(&lines, text.ends_with('\n')))
    }

    /// Edit only explicitly allowed connection/control scalars in one file.
    /// Prove the parsed entire document differs only at the requested fields
    /// before using the existing single-file atomic writer. No multi-file commit
    /// or same-user filesystem race guarantee is claimed.
    pub(crate) fn edit_provider_fields(&self, target: Target, provider: &str, fields: &[(&str, &str)]) -> Result<(), String> {
        if fields.is_empty() || fields.iter().any(|(k,_)| *k != "base_url" && !(target == Target::Config && *k == "type")) {
            return Err("Unsupported provider edit".into());
        }
        let path = self.path(target);
        let original = self.read(&path)?;
        let mut expected: serde_yaml::Value = serde_yaml::from_str(&original).map_err(|_|"Invalid provider document")?;
        let row = expected.get_mut("providers").and_then(|v|v.get_mut(provider))
            .and_then(|v|v.as_mapping_mut()).ok_or("Missing provider identity")?;
        let mut lines = split_lines(&original);
        let (start,end)=provider_block(&lines,provider).ok_or("Missing provider block")?;
        let mut edits=Edits { lines:&mut lines, provider,start,end,append:false };
        for (field,value) in fields {
            row.insert(serde_yaml::Value::String((*field).into()),serde_yaml::Value::String((*value).into()));
            edits.set_scalar(field,&yaml_scalar(value))?;
        }
        let rendered=join_lines(&lines,original.ends_with('\n'));
        let parsed: serde_yaml::Value=serde_yaml::from_str(&rendered).map_err(|_|"Invalid edited document")?;
        if parsed!=expected { return Err("Provider edit would affect unrelated fields".into()); }
        if lines==split_lines(&original) { return Ok(()); }
        if self.read(&path)?!=original { return Err("Provider document changed".into()); }
        self.commit(&path,&rendered)?;
        if self.read_value(target)?!=expected { return Err("Provider edit readback unconfirmed".into()); }
        Ok(())
    }

    /// 渠道块不存在时新建，存在时就地编辑。语义与 [`Self::mutate`] 相同，
    /// 只是多一步「块不存在就补一个 `  <name>:` 头」。
    ///
    /// 用于「添加自定义 provider」：`config.yaml` 与 `keys.yaml` 都要先有块，
    /// 再往里写字段。新块内的字段按调用顺序追加，不按锚点重排。
    pub fn ensure_provider<F>(&self, target: Target, name: &str, apply: F) -> Result<(), String>
    where
        F: FnOnce(&mut Edits<'_>) -> Result<(), String>,
    {
        let path = self.path(target);
        let text = self.read(&path)?;
        let mut lines = split_lines(&text);
        match provider_block(&lines, name) {
            Some((start, end)) => {
                let mut edits = Edits {
                    lines: &mut lines,
                    provider: name,
                    start,
                    end,
                    append: false,
                };
                apply(&mut edits)?;
            }
            None => {
                let at = match providers_section_tail(&lines) {
                    Some(at) => at,
                    None => {
                        // 文件里没有 `providers:` 段：补一个再插块。
                        if !lines.last().is_some_and(|l| l.trim().is_empty()) {
                            lines.push(String::new());
                        }
                        lines.push("providers:".to_string());
                        lines.len()
                    }
                };
                lines.insert(at, format!("  {name}:"));
                let mut edits = Edits {
                    lines: &mut lines,
                    provider: name,
                    start: at,
                    end: at + 1,
                    append: true,
                };
                apply(&mut edits)?;
            }
        }
        self.commit(&path, &join_lines(&lines, text.ends_with('\n')))
    }

    /// 删除整个渠道块（不存在时视为成功）。用于新建失败时的回滚。
    pub fn remove_provider(&self, target: Target, name: &str) -> Result<(), String> {
        let path = self.path(target);
        let text = self.read(&path)?;
        let mut lines = split_lines(&text);
        let Some((start, end)) = provider_block(&lines, name) else {
            return Ok(());
        };
        lines.drain(start..end);
        self.commit(&path, &join_lines(&lines, text.ends_with('\n')))
    }

    // ── 通用路径写入（provider 之外的所有配置段） ──────────────────────────

    /// 读整份文件解析成 YAML 值，供页面读任意配置段（路由、分组、自适应）。
    pub fn read_value(&self, target: Target) -> Result<serde_yaml::Value, String> {
        let path = self.path(target);
        let text = self.read(&path)?;
        serde_yaml::from_str(&text)
            .map_err(|e| format!("{} 解析失败：{e}", path.display()))
    }

    /// 按路径定点写标量或列表。
    ///
    /// `path` 是键路径，如 `["routing", "fail_threshold"]`、
    /// `["adaptive_routing", "routing_groups", "free", "enabled"]`。
    /// 父段缺失时逐级补建；已有行只替换该行，不重排、不抹注释。
    /// 这是 [`Self::mutate`] 之外唯一的结构化写入口——新增配置项不要另写方法。
    pub fn set_path(
        &self,
        target: Target,
        path: &[&str],
        value: &serde_yaml::Value,
    ) -> Result<(), String> {
        if path.is_empty() {
            return Err("路径为空".into());
        }
        let rendered = serde_yaml::to_string(value)
            .map_err(|e| format!("序列化失败：{e}"))?
            .trim_end_matches('\n')
            .to_string();
        let file = self.path(target);
        let text = self.read(&file)?;
        let original = split_lines(&text);
        let mut lines = original.clone();
        let changed = if matches!(value, serde_yaml::Value::Sequence(_)) {
            set_list(&mut lines, path, &rendered)?
        } else {
            set_scalar(&mut lines, path, &rendered)?
        };
        if !changed {
            return Ok(());
        }
        self.commit(&file, &join_lines(&lines, text.ends_with('\n')))
    }

    /// 切换「自动路由」排除名单（`adaptive_routing.exclude_models`）。
    ///
    /// 条目一律写 `provider/model`：同一个模型名可能挂在多个渠道上
    /// （如 nvidia 与 openrouter 都有 glm-5.3-flash），只写裸模型名会把
    /// 另一个渠道一起排除。网关侧 `collect_candidates` 同时接受两种写法。
    ///
    /// 返回 `true` = 本次把它排除（开关从开变关），`false` = 重新纳入。
    pub fn toggle_auto_exclude(&self, base: &str, provider: &str, model: &str, expected_excluded: bool) -> Result<bool, String> {
        if provider.is_empty() || model.is_empty() {
            return Err("Invalid Auto model identity".into());
        }
        let entry = format!("{provider}/{model}");
        let port = auto_file_target_port(base)
            .ok_or_else(|| "Auto editing requires the direct local HTTP endpoint".to_owned())?;
        let file = self.config_path();
        let original = self.read(&file).map_err(|_| "Unable to read local config.yaml")?;
        let v: serde_yaml::Value = serde_yaml::from_str(&original).map_err(|_| "Invalid local config.yaml")?;
        let mut cur = auto_exclusions_for_target(&v, port)?;
        // A bare model name excludes that model across all providers. A row
        // toggle cannot safely restore it for only one provider.
        if cur.iter().any(|e| e == model) {
            return Err("Global model exclusion: per-provider restore is unavailable".into());
        }
        let was_excluded = cur.iter().any(|e| e == &entry);
        if was_excluded != expected_excluded {
            return Err("Local exclusion changed; refresh and confirm again".into());
        }
        if was_excluded {
            cur.retain(|e| e != &entry);
        } else {
            cur.push(entry);
        }
        let seq = serde_yaml::Value::Sequence(
            cur.into_iter().map(serde_yaml::Value::String).collect(),
        );
        // Apply the existing targeted list editor to the same validated snapshot.
        let rendered = serde_yaml::to_string(&seq).map_err(|_| "Unable to encode Auto exclusions")?;
        let mut lines = split_lines(&original);
        if set_list(&mut lines, &["adaptive_routing", "exclude_models"], rendered.trim_end_matches('\n'))
            .map_err(|_| "Unable to edit Auto exclusions")?
        {
            if self.read(&file).ok().as_ref() != Some(&original) {
                return Err("Local config changed during Auto edit; refresh and retry".into());
            }
            self.commit(&file, &join_lines(&lines, original.ends_with('\n')))
                .map_err(|_| "Unable to save Auto exclusion list")?;
        }
        Ok(!was_excluded)
    }

    /// Read the selected local file only after verifying the endpoint and
    /// declared server binding from the same successfully parsed config.
    /// Do not expose parse messages which can contain configuration values.
    pub fn read_exclude_models_for_target(&self, base: &str) -> Result<Vec<String>, String> {
        let port = auto_file_target_port(base)
            .ok_or_else(|| "Auto editing requires the direct local HTTP endpoint".to_owned())?;
        let v = self.read_value(Target::Config)
            .map_err(|_| "Unable to read local config.yaml".to_owned())?;
        auto_exclusions_for_target(&v, port)
    }

    /// 删除路径指向的整块（分组、渠道等）。不存在视为成功。
    pub fn remove_block(&self, target: Target, path: &[&str]) -> Result<(), String> {
        if path.is_empty() {
            return Err("路径为空".into());
        }
        let file = self.path(target);
        let text = self.read(&file)?;
        let mut lines = split_lines(&text);
        let Some((start, end)) = path_block(&lines, path) else {
            return Ok(());
        };
        // 同缩进的列表项（`fallback:` 后 `- x`）也算这一块
        let mut end = end;
        while end < lines.len() && !lines[end].trim().is_empty() && child_line(&lines, end, 2 * path.len()) {
            end += 1;
        }
        lines.drain(start..end);
        self.commit(&file, &join_lines(&lines, text.ends_with('\n')))
    }

    // ── 底层 ──────────────────────────────────────────────────────────────

    fn read(&self, path: &Path) -> Result<String, String> {
        std::fs::read_to_string(path).map_err(|e| format!("读 {} 失败：{e}", path.display()))
    }

    /// 写前自检 → 备份 → 原子替换。
    ///
    /// 原文件用 CRLF 行尾时，写回也保持 CRLF——`split_lines` 用 `lines()` 会剥掉
    /// `\r`，`join_lines` 按 `\n` 拼，不还原的话「改一行、整份文件行尾被拍平」，
    /// `diff` 看起来是全文重写，违反「定点改写」。
    fn commit(&self, path: &Path, text: &str) -> Result<(), String> {
        serde_yaml::from_str::<serde_yaml::Value>(text)
            .map_err(|e| format!("拒绝写入：改完的 YAML 解析不过（{e}）"))?;
        let text = if self.crlf(path) {
            text.replace('\n', "\r\n")
        } else {
            text.to_string()
        };
        self.backup(path);
        let tmp = path.with_extension("yaml.tmp");
        std::fs::write(&tmp, &text).map_err(|e| format!("写临时文件失败：{e}"))?;
        std::fs::rename(&tmp, path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("替换 {} 失败：{e}", path.display())
        })
    }

    /// 原文件是否 CRLF 行尾（读字节，不读文本——`read_to_string` 会把 `\r\n` 留成 `\r\n`）。
    fn crlf(&self, path: &Path) -> bool {
        std::fs::read(path)
            .map(|b| b.windows(2).any(|w| w == b"\r\n"))
            .unwrap_or(false)
    }

    /// 轮转备份：`<name>.yaml.bak-YYYYMMDD_HHMMSS`，只留最近 [`KEEP_BACKUPS`] 份。
    fn backup(&self, path: &Path) {
        let Ok(text) = std::fs::read_to_string(path) else {
            return;
        };
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let bak = self.dir.join(format!("{name}.bak-{stamp}"));
        let _ = std::fs::write(&bak, text);

        let mut olds: Vec<PathBuf> = std::fs::read_dir(&self.dir)
            .map(|rd| {
                rd.filter_map(Result::ok)
                    .map(|e| e.path())
                    .filter(|p| {
                        p.file_name()
                            .and_then(|n| n.to_str())
                            .is_some_and(|n| n.starts_with(&format!("{name}.bak-")))
                    })
                    .collect()
            })
            .unwrap_or_default();
        olds.sort();
        while olds.len() > KEEP_BACKUPS {
            if let Some(old) = olds.first() {
                let _ = std::fs::remove_file(old);
            }
            olds.remove(0);
        }
    }
}

#[cfg(test)]
mod tests;
