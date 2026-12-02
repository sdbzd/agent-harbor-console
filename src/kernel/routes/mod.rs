//! 路由域逻辑：配置、规则、分组、离线视图。
//!
//! 纯逻辑，零 egui。页面（`ui/routes_page.rs`）只负责渲染，
//! YAML 的读写一律走这里 —— 这样「点开关写哪个文件」只有一个答案。
//!
//! 门禁：`grep -rn "egui" src/kernel/routes/` 必须为空。

pub mod group;
pub mod model;
pub mod yaml;

pub use group::*;
pub use model::*;

// 取值小工具是 pub(crate) 的，用 pub(crate) use 再导出给页面。
pub(crate) use yaml::*;

use crate::kernel::config_io::ConfigIo;

/// 弹窗草稿：`orig` 是打开时的快照，用来只写改动过的字段。
pub struct CfgDraft {
    pub orig: RouteCfg,
    pub cur: RouteCfg,
    pub fallback_text: String,
    /// 规则列表（`adaptive_routing.model_routing`）
    pub rules: Vec<RouteRule>,
    pub rules_orig: Vec<RouteRule>,
    /// 新建规则：匹配键 + 已选的组/渠道
    pub new_key: String,
    pub new_groups: Vec<String>,
    pub new_providers: Vec<String>,
    /// 可选的组名（来自 `routing_groups`），供规则里勾选
    pub group_names: Vec<String>,
    pub error: Option<String>,
}

impl CfgDraft {
    /// 建草稿。**必须传 `io`**：`ConfigIo::default()` 固定指向线上目录，
    /// 裸目录启动（副本试点击）时会读到线上规则，草稿一保存就写回线上。
    pub fn new(c: RouteCfg, io: &ConfigIo) -> Self {
        let rules = load_rules(io);
        let group_names = load_groups(io).into_iter().map(|g| g.name).collect();
        Self {
            fallback_text: c.fallback.join(", "),
            orig: c.clone(),
            cur: c,
            rules_orig: rules.clone(),
            rules,
            new_key: String::new(),
            new_groups: Vec::new(),
            new_providers: Vec::new(),
            group_names,
            error: None,
        }
    }

    /// 落盘：先写 routing 段，再写规则段。返回改动项总数。
    pub fn save(&self, io: &ConfigIo) -> Result<usize, String> {
        let mut n = self.cur.save(io, &self.orig)?;
        n += save_rules(io, &self.rules, &self.rules_orig)?;
        Ok(n)
    }
}

// 测试从 `ui/routes_page.rs` 搬过来：被测的是域逻辑，不是页面。
#[cfg(test)]
mod tests;
