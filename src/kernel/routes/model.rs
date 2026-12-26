//! 路由配置与规则：`adaptive_routing` 的读写、模型全集、离线视图。
//!
//! 纯逻辑，零 egui —— 页面只拿结果渲染，不自己解析 YAML。

use crate::kernel::config_io::{ConfigIo, Target};
use crate::kernel::gateway::{RouteView, Snapshot};
use serde_yaml::Value;

use super::yaml::{dr_str, put, str_list};

/// config.yaml 里与路由相关的可编辑项。
#[derive(Clone, Debug, Default)]
pub struct RouteCfg {
    pub strategy: String,
    pub fail_threshold: i64,
    pub cooldown_seconds: i64,
    pub auto_discover: bool,
    pub scoring_enabled: bool,
    pub min_reliability: f64,
    pub w_rel: f64,
    pub w_spd: f64,
    pub w_int: f64,
    pub adaptive_enabled: bool,
    pub allow_paid: bool,
    pub candidate_limit: i64,
    pub learning_window_days: i64,
    pub fallback: Vec<String>,
    pub error: Option<String>,
}

impl RouteCfg {
    pub fn load(io: &ConfigIo) -> Self {
        let mut c = Self::default();
        let v = match io.read_value(Target::Config) {
            Ok(v) => v,
            Err(e) => {
                c.error = Some(e);
                return c;
            }
        };
        let r = &v["routing"];
        c.strategy = dr_str(&r["strategy"], "least_rate");
        c.fail_threshold = r["fail_threshold"].as_i64().unwrap_or(3);
        c.cooldown_seconds = r["cooldown_seconds"].as_i64().unwrap_or(600);
        c.auto_discover = r["auto_discover"].as_bool().unwrap_or(true);
        let sc = &r["scoring"];
        c.scoring_enabled = sc["enabled"].as_bool().unwrap_or(true);
        c.min_reliability = sc["min_reliability"].as_f64().unwrap_or(0.0);
        c.w_rel = sc["weight_reliability"].as_f64().unwrap_or(50.0);
        c.w_spd = sc["weight_speed"].as_f64().unwrap_or(25.0);
        c.w_int = sc["weight_intelligence"].as_f64().unwrap_or(25.0);
        let a = &v["adaptive_routing"];
        c.adaptive_enabled = a["enabled"].as_bool().unwrap_or(false);
        c.allow_paid = a["allow_paid"].as_bool().unwrap_or(false);
        c.candidate_limit = a["candidate_limit"].as_i64().unwrap_or(20);
        c.learning_window_days = a["learning_window_days"].as_i64().unwrap_or(7);
        c.fallback = str_list(&v["fallback"]);
        c
    }

    /// 只写有变化的字段；返回写入项数。没变化就不落盘。
    pub fn save(&self, io: &ConfigIo, orig: &RouteCfg) -> Result<usize, String> {
        let mut n = 0usize;
        if self.strategy != orig.strategy {
            n += put(io, &["routing", "strategy"], &Value::String(self.strategy.clone()))?;
        }
        if self.fail_threshold != orig.fail_threshold {
            n += put(io, &["routing", "fail_threshold"], &Value::Number(self.fail_threshold.into()))?;
        }
        if self.cooldown_seconds != orig.cooldown_seconds {
            n += put(io, &["routing", "cooldown_seconds"], &Value::Number(self.cooldown_seconds.into()))?;
        }
        if self.auto_discover != orig.auto_discover {
            n += put(io, &["routing", "auto_discover"], &Value::Bool(self.auto_discover))?;
        }
        if self.scoring_enabled != orig.scoring_enabled {
            n += put(io, &["routing", "scoring", "enabled"], &Value::Bool(self.scoring_enabled))?;
        }
        if self.min_reliability != orig.min_reliability {
            n += put(io, &["routing", "scoring", "min_reliability"], &Value::Number(self.min_reliability.into()))?;
        }
        if self.w_rel != orig.w_rel {
            n += put(io, &["routing", "scoring", "weight_reliability"], &Value::Number(self.w_rel.into()))?;
        }
        if self.w_spd != orig.w_spd {
            n += put(io, &["routing", "scoring", "weight_speed"], &Value::Number(self.w_spd.into()))?;
        }
        if self.w_int != orig.w_int {
            n += put(io, &["routing", "scoring", "weight_intelligence"], &Value::Number(self.w_int.into()))?;
        }
        if self.adaptive_enabled != orig.adaptive_enabled {
            n += put(io, &["adaptive_routing", "enabled"], &Value::Bool(self.adaptive_enabled))?;
        }
        if self.allow_paid != orig.allow_paid {
            n += put(io, &["adaptive_routing", "allow_paid"], &Value::Bool(self.allow_paid))?;
        }
        if self.candidate_limit != orig.candidate_limit {
            n += put(io, &["adaptive_routing", "candidate_limit"], &Value::Number(self.candidate_limit.into()))?;
        }
        if self.learning_window_days != orig.learning_window_days {
            n += put(io, &["adaptive_routing", "learning_window_days"], &Value::Number(self.learning_window_days.into()))?;
        }
        if self.fallback != orig.fallback {
            let seq: Value = Value::Sequence(
                self.fallback.iter().map(|s| Value::String(s.clone())).collect(),
            );
            n += put(io, &["fallback"], &seq)?;
        }
        Ok(n)
    }
}

/// 一条模型路由规则（`adaptive_routing.model_routing` 的一个键）。
///
/// 键 = 模型匹配（`前缀*` / `*后缀` / 精确 id / `渠道/*`），
/// 值 = 偏好组 + 偏好渠道的组合。命中后偏好候选整体前移，
/// 未命中的模型仍走纯 auto 兜底。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RouteRule {
    pub key: String,
    pub groups: Vec<String>,
    pub providers: Vec<String>,
}

pub fn load_rules(io: &ConfigIo) -> Vec<RouteRule> {
    let Ok(v) = io.read_value(Target::Config) else {
        return Vec::new();
    };
    let Some(m) = v["adaptive_routing"]["model_routing"].as_mapping() else {
        return Vec::new();
    };
    let mut out: Vec<RouteRule> = m
        .iter()
        .filter_map(|(k, val)| {
            let key = k.as_str()?.to_string();
            Some(RouteRule {
                key,
                groups: str_list(&val["preferred_groups"]),
                providers: str_list(&val["preferred_providers"]),
            })
        })
        .collect();
    out.sort_by(|a, b| a.key.cmp(&b.key));
    out
}

/// 保存规则：删掉被移除的、改掉有变化的。返回写入项数。
pub fn save_rules(io: &ConfigIo, cur: &[RouteRule], orig: &[RouteRule]) -> Result<usize, String> {
    let mut n = 0usize;
    for r in orig {
        if !cur.iter().any(|c| c.key == r.key) {
            io.remove_block(
                Target::Config,
                &["adaptive_routing", "model_routing", &r.key],
            )?;
            n += 1;
        }
    }
    for r in cur {
        let old = orig.iter().find(|o| o.key == r.key);
        if old.map(|o| o.groups.as_slice()) != Some(r.groups.as_slice()) {
            let seq: Value = Value::Sequence(
                r.groups.iter().map(|g| Value::String(g.clone())).collect(),
            );
            n += put(
                io,
                &["adaptive_routing", "model_routing", &r.key, "preferred_groups"],
                &seq,
            )?;
        }
        if old.map(|o| o.providers.as_slice()) != Some(r.providers.as_slice()) {
            let seq: Value = Value::Sequence(
                r.providers
                    .iter()
                    .map(|p| Value::String(p.clone()))
                    .collect(),
            );
            n += put(
                io,
                &[
                    "adaptive_routing",
                    "model_routing",
                    &r.key,
                    "preferred_providers",
                ],
                &seq,
            )?;
        }
    }
    Ok(n)
}

/// 每张卡自己那个 enabled 键的真值 —— 与写入器严格同一条路径，一点不差：
///   auto → adaptive_routing.enabled
///   agent → adaptive_routing.agent_profiles.<名>.enabled（缺省 true）
///   provider → providers.<名>.enabled（缺省 true，与 Core ProviderConfig 一致）
/// 这里**不叠加总闸**：开关只管自己那条路径，叠加后的「生效值」由网关快照给，
/// 两者不一致时卡片上标「待生效」，不偷偷合并语义。
fn provider_enabled(row: &Value) -> Option<bool> {
    if !row.is_mapping() { return None; }
    match row.get("enabled") { None => Some(true), Some(value) => value.as_bool() }
}

pub fn file_enabled(io: &ConfigIo) -> std::collections::HashMap<(String, String), bool> {
    let v = io.read_value(Target::Config).unwrap_or(Value::Null);
    file_enabled_from_value(&v)
}

pub(crate) fn file_enabled_from_value(v: &Value) -> std::collections::HashMap<(String, String), bool> {
    let ar = &v["adaptive_routing"];
    let mut out: std::collections::HashMap<(String, String), bool> =
        std::collections::HashMap::new();
    out.insert(
        ("auto".into(), "auto".into()),
        ar["enabled"].as_bool().unwrap_or(false),
    );
    if let Some(m) = ar["agent_profiles"].as_mapping() {
        for (k, pv) in m {
            if let Some(k) = k.as_str() {
                out.insert(
                    ("agent".into(), k.to_string()),
                    pv["enabled"].as_bool().unwrap_or(true),
                );
            }
        }
    }
    if let Some(m) = v["providers"].as_mapping() {
        for (k, pv) in m {
            if let Some(k) = k.as_str() {
                if let Some(on) = provider_enabled(pv) {
                    out.insert(("provider".into(),k.to_string()),on);
                }
            }
        }
    }
    out
}

// ── 离线兜底：没有网关也能显示 ──────────────────────────────────────
//
// /admin/routing/routes 与 /admin/routing-groups 只有网关在跑才有。
// 但这两张表的内容**本来就是 config.yaml 决定的**，所以直接按同一套规则
// 从文件算一遍：网关在跑时用网关给的（含运行时闸门），没在跑时用这个。
// 判据不写在 UI 里猜，来源在页面上标出来。

const RESERVED_PREFIXES: &[&str] = &[
    "v1",
    "auto",
    "agents",
    "provider-groups",
    "admin",
    "health",
    "status",
    "metrics",
];

/// config.yaml 里声明的全部渠道名（含 disabled 的 —— 离线时这是唯一真值）
pub fn provider_names(io: &ConfigIo) -> Vec<String> {
    let v = io.read_value(Target::Config).unwrap_or(Value::Null);
    provider_names_from_value(&v)
}

pub(crate) fn provider_names_from_value(v: &Value) -> Vec<String> {
    let mut out: Vec<String> = match v["providers"].as_mapping() {
        Some(m) => m
            .iter()
            .filter_map(|(k, _)| k.as_str().map(str::to_string))
            .collect(),
        None => Vec::new(),
    };
    out.sort_by(|a, b| a.to_lowercase().cmp(&b.to_lowercase()));
    out
}

/// 「组可勾选哪些模型」的来源：state.json 的 provider_gates（你维护的放行清单）——
/// 语义正好是「一个渠道被允许发布哪些模型」，与组的 models 成员一致。
/// **只读展示**：写 config.yaml 仍只经 ConfigIo 一条通道，这里不产生任何写入。
/// 读不到（离线且无 state.json）就返回空，弹窗退化成纯文本通配输入，不假装可选。
pub fn model_universe(io: &ConfigIo) -> Vec<String> {
    let p = io.dir().join("state.json");
    let Ok(raw) = std::fs::read_to_string(p) else {
        return Vec::new();
    };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return Vec::new();
    };
    let mut out: Vec<String> = v
        .get("provider_gates")
        .and_then(|g| g.as_object())
        .map(|m| {
            m.values()
                .filter_map(|arr| arr.as_array())
                .flatten()
                .filter_map(|x| x.as_str())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out.dedup();
    out
}

/// 勾选一个模型：on=true 加精确 id（去重），false 删该精确 id。
/// 通配规则（带 `*` 的项）原样保留 —— 勾一个具体模型绝不能把整条通配炸开。
pub fn toggle_model(toks: &mut Vec<String>, id: &str, on: bool) {
    if on {
        if !toks.iter().any(|t| t == id) {
            toks.push(id.to_string());
        }
    } else {
        toks.retain(|t| t != id);
    }
}

/// 在线时优先用网关的渠道列表；离线（snap 为空）退回 config.yaml
pub(crate) fn chip_names(io: &ConfigIo, snap: &Snapshot) -> Vec<String> {
    let mut names: Vec<String> = snap.providers.iter().map(|p| p.name.clone()).collect();
    if names.is_empty() {
        names = provider_names(io);
    }
    names.sort();
    names.dedup();
    names
}

/// 按网关 `routing_routes_summary` 的同一规则，从 config.yaml 推导路由表
pub fn file_routes(io: &ConfigIo) -> Vec<RouteView> {
    let v = io.read_value(Target::Config).unwrap_or(Value::Null);
    file_routes_from_value(&v)
}

pub(crate) fn file_routes_from_value(v: &Value) -> Vec<RouteView> {
    let ar = &v["adaptive_routing"];
    let adaptive_on = ar["enabled"].as_bool().unwrap_or(false);
    let groups = &ar["routing_groups"];
    let all_providers: Vec<String> = match v["providers"].as_mapping() {
        Some(m) => m
            .iter()
            .filter_map(|(k, _)| {
                let name = k.as_str()?;
                if RESERVED_PREFIXES.iter().any(|r| name.eq_ignore_ascii_case(r)) {
                    return None;
                }
                Some(name.to_string())
            })
            .collect(),
        None => Vec::new(),
    };
    let enabled_providers: Vec<String> = match v["providers"].as_mapping() {
        Some(m) => m
            .iter()
            .filter(|(_, pv)| provider_enabled(pv)==Some(true))
            .filter_map(|(k, _)| k.as_str().map(str::to_string))
            .filter(|n| !RESERVED_PREFIXES.iter().any(|r| n.eq_ignore_ascii_case(r)))
            .collect(),
        None => Vec::new(),
    };
    let mut out = vec![RouteView {
        kind: "auto".into(),
        name: "auto".into(),
        route_prefix: "/auto/v1".into(),
        models_route: "/auto/v1/models".into(),
        chat_route: "/auto/v1/chat/completions".into(),
        enabled: adaptive_on,
        reported_enabled: None,
        providers: enabled_providers.clone(),
        agents: Vec::new(),
    }];

    let mut agents: Vec<String> = match ar["agent_profiles"].as_mapping() {
        Some(m) => m
            .iter()
            .filter_map(|(k, _)| k.as_str().map(str::to_string))
            .collect(),
        None => Vec::new(),
    };
    agents.sort();
    for a in agents {
        let pf = &ar["agent_profiles"][&a];
        let prefix = format!("/agents/{a}/v1");
        let gnames = &pf["provider_groups"];
        let providers: Vec<String> = gnames
            .as_sequence()
            .map(|seq| {
                seq.iter()
                    .filter_map(|g| g.as_str())
                    .filter_map(|g| groups.get(g))
                    .map(|gv| gv["providers"].clone())
                    .collect::<Vec<Value>>()
            })
            .map(|vs| {
                vs.iter()
                    .flat_map(|n| n.as_sequence().into_iter().flatten())
                    .filter_map(|p| p.as_str().map(str::to_string))
                    .collect::<std::collections::BTreeSet<_>>()
                    .into_iter()
                    .collect()
            })
            .unwrap_or_default();
        out.push(RouteView {
            kind: "agent".into(),
            name: a.clone(),
            route_prefix: prefix.clone(),
            models_route: format!("{prefix}/models"),
            chat_route: format!("{prefix}/chat/completions"),
            // 网关的 agent_profiles.enabled 缺省为 true（旧配置不带这个键）
            enabled: adaptive_on && pf["enabled"].as_bool().unwrap_or(true),
            reported_enabled: None,
            providers,
            agents: vec![a],
        });
    }

    let mut ps = all_providers;
    ps.sort();
    for p in ps {
        let prefix = format!("/{p}/v1");
        out.push(RouteView {
            kind: "provider".into(),
            name: p.clone(),
            route_prefix: prefix.clone(),
            models_route: format!("{prefix}/models"),
            chat_route: format!("{prefix}/chat/completions"),
            enabled: adaptive_on
                && provider_enabled(&v["providers"][&p])==Some(true),
            reported_enabled: None,
            providers: vec![p],
            agents: Vec::new(),
        });
    }
    out
}
