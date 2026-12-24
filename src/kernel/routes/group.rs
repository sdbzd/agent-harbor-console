//! 路由组 / Agent 分组：`routing_groups` 与 `agent_profiles` 的读写。
//!
//! 纯逻辑，零 egui —— 分组弹窗、启停、离线视图都从这里取数据。

use crate::kernel::config_io::{ConfigIo, Target};
use crate::kernel::gateway::{GroupProvView, RouteGroupView};
use crate::kernel::i18n;
use serde_yaml::Value;

use super::yaml::{dr_str, put, split_csv, str_list};

/// `adaptive_routing.routing_groups` 下的一个分组。
///
/// `providers` = 渠道成员；`models` = 模型成员（支持 `前缀*` / `*后缀` / 精确 id）。
/// `models_text` 是 UI 编辑用的逗号分隔文本。
#[derive(Clone, Debug, Default)]
pub struct RouteGroup {
    pub name: String,
    pub enabled: bool,
    pub providers: Vec<String>,
    pub models: Vec<String>,
    pub models_text: String,
    /// 组级覆盖：None = 跟随全局（config.yaml 里就没这个键）。后端 2026-11-05 加。
    pub allow_paid: Option<bool>,
    pub candidate_limit: Option<usize>,
}

/// 分组有两类，都是「一行一个组、行内直接启停、点编辑改这一个组」：
/// `Routing` = `adaptive_routing.routing_groups`（渠道/模型成员组）
/// `Agent`  = `adaptive_routing.agent_profiles`（coding_agent / hermes 等自动生成的组）
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum GroupKind {
    Routing,
    Agent,
}

impl GroupKind {
    pub fn label(self) -> &'static str {
        match self {
            GroupKind::Routing => i18n::t("路由组"),
            GroupKind::Agent => i18n::t("Agent 分组"),
        }
    }

    /// 该组在 config.yaml 里的父路径
    pub fn path(self) -> &'static [&'static str] {
        match self {
            GroupKind::Routing => &["adaptive_routing", "routing_groups"],
            GroupKind::Agent => &["adaptive_routing", "agent_profiles"],
        }
    }
}

/// 单个组的编辑草稿。`orig = None` 表示新建。
/// 两类组共用一个草稿：`providers`/`models_text` 只用于路由组，
/// `auto_model`/`tasks_text`/`groups` 只用于 Agent 分组。
pub struct GroupEdit {
    pub kind: GroupKind,
    pub orig: Option<String>,
    pub name: String,
    pub enabled: bool,
    pub providers: Vec<String>,
    pub models_text: String,
    pub auto_model: String,
    pub tasks_text: String,
    pub groups: Vec<String>,
    /// 组级覆盖草稿（仅路由组有意义）。None = 继承全局。
    pub allow_paid: Option<bool>,
    pub candidate_limit: Option<usize>,
    pub error: Option<String>,
}

impl GroupEdit {
    pub fn new(kind: GroupKind) -> Self {
        Self {
            kind,
            orig: None,
            name: String::new(),
            enabled: true,
            providers: Vec::new(),
            models_text: String::new(),
            auto_model: String::new(),
            tasks_text: String::new(),
            groups: Vec::new(),
            allow_paid: None,
            candidate_limit: None,
            error: None,
        }
    }

    pub fn of_group(g: &RouteGroup) -> Self {
        Self {
            kind: GroupKind::Routing,
            orig: Some(g.name.clone()),
            name: g.name.clone(),
            enabled: g.enabled,
            providers: g.providers.clone(),
            models_text: g.models_text.clone(),
            allow_paid: g.allow_paid,
            candidate_limit: g.candidate_limit,
            auto_model: String::new(),
            tasks_text: String::new(),
            groups: Vec::new(),
            error: None,
        }
    }

    pub fn of_agent(a: &AgentGroup) -> Self {
        Self {
            kind: GroupKind::Agent,
            orig: Some(a.name.clone()),
            name: a.name.clone(),
            enabled: a.enabled,
            providers: Vec::new(),
            models_text: String::new(),
            auto_model: a.auto_model.clone(),
            tasks_text: a.tasks_text.clone(),
            groups: a.groups.clone(),
            allow_paid: None,
            candidate_limit: None,
            error: None,
        }
    }
}

/// 分组列表弹窗的状态：只做「列表 + 行内启停 + 逐组编辑」，不再一次改全部。
pub struct GroupMgr {
    pub groups: Vec<RouteGroup>,
    pub agents: Vec<AgentGroup>,
    /// Some = 正在编辑/新建某一个组
    pub edit: Option<Box<GroupEdit>>,
    /// Some = 待确认删除的 (类型, 组名)
    pub confirm: Option<(GroupKind, String)>,
    pub error: Option<String>,
    /// 累计的状态栏消息，关窗时一次性回报
    pub note: Option<String>,
}

impl GroupMgr {
    pub fn load(io: &ConfigIo) -> Self {
        let mut s = Self {
            groups: Vec::new(),
            agents: Vec::new(),
            edit: None,
            confirm: None,
            error: None,
            note: None,
        };
        s.reload(io);
        s
    }

    /// 写入后重新从磁盘读，列表显示的就是文件真值
    pub fn reload(&mut self, io: &ConfigIo) {
        self.groups = load_groups(io);
        self.agents = load_agent_groups(io);
    }

    pub fn say(&mut self, msg: impl Into<String>) {
        self.note = Some(msg.into());
    }
}

/// 保存「一个」组：新建 / 改名 / 改成员都走这里。返回写入项数。
pub fn save_group(io: &ConfigIo, e: &GroupEdit) -> Result<usize, String> {
    let name = e.name.trim().to_string();
    if name.is_empty() {
        return Err(i18n::t("组名不能为空").into());
    }
    match e.kind {
        GroupKind::Routing => {
            let models = split_csv(&e.models_text);
            let cur = RouteGroup {
                name: name.clone(),
                enabled: e.enabled,
                providers: e.providers.clone(),
                models_text: e.models_text.clone(),
                models,
                allow_paid: e.allow_paid,
                candidate_limit: e.candidate_limit,
            };
            // 改名时把旧块一起删掉：orig 用磁盘上的真实内容，保证只写变化项
            let orig: Vec<RouteGroup> = match &e.orig {
                Some(o) => {
                    let mut v: Vec<RouteGroup> =
                        load_groups(io).into_iter().filter(|g| g.name == *o).collect();
                    if !v.is_empty() {
                        v[0].name = o.clone();
                    }
                    v
                }
                None => Vec::new(),
            };
            if let Some(o) = &e.orig {
                if *o != name {
                    let gone = vec![RouteGroup {
                        name: o.clone(),
                        ..Default::default()
                    }];
                    save_groups(io, &[], &gone)?;
                }
            }
            save_groups(io, &[cur], &orig)
        }
        GroupKind::Agent => {
            let tasks = split_csv(&e.tasks_text);
            let cur = AgentGroup {
                name: name.clone(),
                enabled: e.enabled,
                auto_model: e.auto_model.trim().to_string(),
                tasks_text: e.tasks_text.clone(),
                tasks,
                groups: e.groups.clone(),
            };
            let orig: Vec<AgentGroup> = match &e.orig {
                Some(o) => load_agent_groups(io)
                    .into_iter()
                    .filter(|a| a.name == *o)
                    .collect(),
                None => Vec::new(),
            };
            if let Some(o) = &e.orig {
                if *o != name {
                    save_agent_groups(io, &[], &[AgentGroup {
                        name: o.clone(),
                        ..Default::default()
                    }])?;
                }
            }
            save_agent_groups(io, &[cur], &orig)
        }
    }
}

/// 只改一个组的启停，不碰其它字段。
pub fn toggle_group(io: &ConfigIo, kind: GroupKind, name: &str, on: bool) -> Result<(), String> {
    let mut path: Vec<&str> = kind.path().to_vec();
    path.push(name);
    path.push("enabled");
    io.set_path(Target::Config, &path, &Value::Bool(on))
}

/// 删除一个组。
pub fn delete_group(io: &ConfigIo, kind: GroupKind, name: &str) -> Result<(), String> {
    let mut path: Vec<&str> = kind.path().to_vec();
    path.push(name);
    io.remove_block(Target::Config, &path)
}

pub fn load_groups(io: &ConfigIo) -> Vec<RouteGroup> {
    let Ok(v) = io.read_value(Target::Config) else { return Vec::new(); };
    load_groups_from_value(&v)
}
pub(crate) fn load_groups_from_value(v: &Value) -> Vec<RouteGroup> {
    let Some(m) = v["adaptive_routing"]["routing_groups"].as_mapping() else {
        return Vec::new();
    };
    let mut out: Vec<RouteGroup> = m
        .iter()
        .filter_map(|(k, val)| {
            let name = k.as_str()?.to_string();
            let models = str_list(&val["models"]);
            Some(RouteGroup {
                name,
                enabled: val["enabled"].as_bool().unwrap_or(true),
                providers: str_list(&val["providers"]),
                models_text: models.join(", "),
                models,
                allow_paid: val["allow_paid"].as_bool(),
                candidate_limit: val["candidate_limit"].as_u64().map(|x| x as usize),
            })
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// 保存分组：删掉被移除的、改掉有变化的、补上新建的。返回写入项数。
pub fn save_groups(io: &ConfigIo, cur: &[RouteGroup], orig: &[RouteGroup]) -> Result<usize, String> {
    let mut n = 0usize;
    for g in orig {
        if !cur.iter().any(|c| c.name == g.name) {
            io.remove_block(
                Target::Config,
                &["adaptive_routing", "routing_groups", &g.name],
            )?;
            n += 1;
        }
    }
    for g in cur {
        let old = orig.iter().find(|o| o.name == g.name);
        if old.map(|o| o.enabled) != Some(g.enabled) {
            n += put(
                io,
                &["adaptive_routing", "routing_groups", &g.name, "enabled"],
                &Value::Bool(g.enabled),
            )?;
        }
        if old.map(|o| o.providers.as_slice()) != Some(g.providers.as_slice()) {
            let seq: Value = Value::Sequence(
                g.providers.iter().map(|p| Value::String(p.clone())).collect(),
            );
            n += put(
                io,
                &["adaptive_routing", "routing_groups", &g.name, "providers"],
                &seq,
            )?;
        }
        let models = split_csv(&g.models_text);
        if old.map(|o| o.models.as_slice()) != Some(models.as_slice()) {
            let seq: Value = Value::Sequence(
                models.iter().map(|m| Value::String(m.clone())).collect(),
            );
            n += put(
                io,
                &["adaptive_routing", "routing_groups", &g.name, "models"],
                &seq,
            )?;
        }
        // 组级覆盖：Some 写值，None 删键回到「继承全局」。只在变化时动手。
        let ap_path = [
            "adaptive_routing",
            "routing_groups",
            g.name.as_str(),
            "allow_paid",
        ];
        if old.map(|o| o.allow_paid) != Some(g.allow_paid) {
            match g.allow_paid {
                Some(b) => n += put(io, &ap_path, &Value::Bool(b))?,
                None => {
                    if old.map(|o| o.allow_paid).unwrap_or(None).is_some() {
                        io.remove_block(Target::Config, &ap_path)?;
                        n += 1;
                    }
                }
            }
        }
        let cl_path = [
            "adaptive_routing",
            "routing_groups",
            g.name.as_str(),
            "candidate_limit",
        ];
        if old.map(|o| o.candidate_limit) != Some(g.candidate_limit) {
            match g.candidate_limit {
                Some(c) => {
                    n += put(io, &cl_path, &Value::Number(serde_yaml::Number::from(c as u64)))?
                }
                None => {
                    if old.map(|o| o.candidate_limit).unwrap_or(None).is_some() {
                        io.remove_block(Target::Config, &cl_path)?;
                        n += 1;
                    }
                }
            }
        }
    }
    Ok(n)
}

// ── Agent 分组（adaptive_routing.agent_profiles）─────────────────────
//
// `coding_agent` / `hermes` / `document_agent` 这些是随配置生成的 agent 分组，
// 每个对外暴露 `/agents/<name>/v1`。以前只能改配置文本，现在可以：
//   · 启停（enabled=false → 该路由 404，且不参与偏好）
//   · 改规则：默认自动模型 / 偏好任务 / 优先路由组
#[derive(Clone, Debug, Default)]
pub struct AgentGroup {
    pub name: String,
    pub enabled: bool,
    pub auto_model: String,
    pub tasks: Vec<String>,
    pub tasks_text: String,
    pub groups: Vec<String>,
}

pub fn load_agent_groups(io: &ConfigIo) -> Vec<AgentGroup> {
    let Ok(v) = io.read_value(Target::Config) else { return Vec::new(); };
    load_agent_groups_from_value(&v)
}
pub(crate) fn load_agent_groups_from_value(v: &Value) -> Vec<AgentGroup> {
    let Some(m) = v["adaptive_routing"]["agent_profiles"].as_mapping() else {
        return Vec::new();
    };
    let mut out: Vec<AgentGroup> = m
        .iter()
        .filter_map(|(k, val)| {
            let name = k.as_str()?.to_string();
            let tasks = str_list(&val["preferred_tasks"]);
            Some(AgentGroup {
                name,
                enabled: val["enabled"].as_bool().unwrap_or(true),
                auto_model: dr_str(&val["default_auto_model"], ""),
                tasks_text: tasks.join(", "),
                tasks,
                groups: str_list(&val["provider_groups"]),
            })
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// 保存 Agent 分组：删掉被移除的、改掉有变化的、补上新建的。返回写入项数。
pub fn save_agent_groups(
    io: &ConfigIo,
    cur: &[AgentGroup],
    orig: &[AgentGroup],
) -> Result<usize, String> {
    let mut n = 0usize;
    for a in orig {
        if !cur.iter().any(|c| c.name == a.name) {
            io.remove_block(
                Target::Config,
                &["adaptive_routing", "agent_profiles", &a.name],
            )?;
            n += 1;
        }
    }
    for a in cur {
        let old = orig.iter().find(|o| o.name == a.name);
        let base = ["adaptive_routing", "agent_profiles", a.name.as_str()];
        let is_new = old.is_none();
        let path = |leaf: &str| -> Vec<String> {
            let mut p: Vec<String> = base.iter().map(|x| x.to_string()).collect();
            p.push(leaf.to_string());
            p
        };
        let tasks = split_csv(&a.tasks_text);

        if is_new || old.map(|o| o.enabled) != Some(a.enabled) {
            let p = path("enabled");
            let r: Vec<&str> = p.iter().map(|s| s.as_str()).collect();
            n += put(io, &r, &Value::Bool(a.enabled))?;
        }
        if is_new || old.map(|o| o.auto_model.as_str()) != Some(a.auto_model.as_str()) {
            let p = path("default_auto_model");
            let r: Vec<&str> = p.iter().map(|s| s.as_str()).collect();
            n += put(io, &r, &Value::String(a.auto_model.clone()))?;
        }
        if is_new || old.map(|o| o.tasks.as_slice()) != Some(tasks.as_slice()) {
            let p = path("preferred_tasks");
            let r: Vec<&str> = p.iter().map(|s| s.as_str()).collect();
            let seq = Value::Sequence(
                tasks.iter().map(|t| Value::String(t.clone())).collect(),
            );
            n += put(io, &r, &seq)?;
        }
        if is_new || old.map(|o| o.groups.as_slice()) != Some(a.groups.as_slice()) {
            let p = path("provider_groups");
            let r: Vec<&str> = p.iter().map(|s| s.as_str()).collect();
            let seq = Value::Sequence(
                a.groups.iter().map(|g| Value::String(g.clone())).collect(),
            );
            n += put(io, &r, &seq)?;
        }
    }
    Ok(n)
}

/// 按网关 `/admin/routing-groups` 的同一规则，从 config.yaml 推导分组表
pub fn file_groups(io: &ConfigIo) -> Vec<RouteGroupView> {
    let v = io.read_value(Target::Config).unwrap_or(Value::Null);
    file_groups_from_value(&v)
}
pub(crate) fn file_groups_from_value(v: &Value) -> Vec<RouteGroupView> {
    let ar = &v["adaptive_routing"];
    let declared: Vec<String> = match v["providers"].as_mapping() {
        Some(m) => m
            .iter()
            .filter_map(|(k, _)| k.as_str().map(str::to_string))
            .collect(),
        None => Vec::new(),
    };
    let mut out = Vec::new();
    if let Some(m) = ar["routing_groups"].as_mapping() {
        let mut names: Vec<String> = m.iter().filter_map(|(k, _)| k.as_str().map(str::to_string)).collect();
        names.sort();
        for name in names {
            let g = &ar["routing_groups"][&name];
            let pnames: Vec<String> = g["providers"]
                .as_sequence()
                .map(|seq| {
                    seq.iter()
                        .filter_map(|p| p.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            let agents: Vec<String> = match ar["agent_profiles"].as_mapping() {
                Some(pm) => pm
                    .iter()
                    .filter(|(_, pf)| {
                        pf["enabled"].as_bool().unwrap_or(true)
                            && pf["provider_groups"]
                                .as_sequence()
                                .map(|seq| seq.iter().any(|x| x.as_str() == Some(name.as_str())))
                                .unwrap_or(false)
                    })
                    .filter_map(|(k, _)| k.as_str().map(str::to_string))
                    .collect(),
                None => Vec::new(),
            };
            out.push(RouteGroupView {
                name: name.clone(),
                route_prefix: format!("/provider-groups/{name}/v1"),
                provider_names: pnames.clone(),
                providers: pnames
                    .iter()
                    .map(|n| GroupProvView {
                        configured: declared.iter().any(|d| d == n),
                        name: n.clone(),
                        ..Default::default()
                    })
                    .collect(),
                agents,
            });
        }
    }
    out
}
