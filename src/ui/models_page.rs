//! 模型概览按网关目录中的精确模型 ID 归组；渠道明细保留现有逐部署放行和诊断。
//!
//! 数据源：
//! - `/admin/models/available` —— 模型清单（真实数据）
//! - `/admin/routing/strategy` —— 评分快照，按 `(provider, model)` 左连接；查不到显示「—」
//!
//! 表格：宽度铺满 100%（列宽按可用宽度同比缩放，永不横向溢出）、行数覆盖全部数据
//! （虚拟滚动只影响渲染量，不是截断）、点表头按列排序、提供方下拉可空（空 = 全部）。

use crate::kernel::i18n;
use crate::gateway::{ModelView, StrategyEntryView, StrategyView};
use crate::keys_page::{control_card, control_heading, ctl_text, graphite_page};
use crate::strategy_page::strategy_label;
use crate::theme::*;
use crate::widgets::*;
use egui::{
    Align, Color32, CornerRadius, Frame, Label, Layout, Margin, RichText, Sense, Stroke, Ui,
};
use egui_extras::Column;

const ROW_H: f32 = 34.0;

/// 排序键
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum SortKey {
    #[default]
    Score,
    Model,
    Provider,
    Status,
    Ctx,
    /// 能力列：不可排序，仅作列身份标识（表头 `sortable: false`）
    Caps,
    /// 序号列：跟随当前筛选/排序结果动态编号，不可排序
    Idx,
    /// 启用列：开关，不可排序，仅作列身份标识
    On,
    /// 自动路由列：开关，不可排序，仅作列身份标识
    Auto,
    Errors,
    Keys,
    /// 近 7 天请求成功率（`/admin/metadata/usage?days=7` 的 `total_success / total_requests`）
    SuccessRate,
    /// 生成速度 tok/s（/admin/models/families 的 generation_tokens_per_second）
    TokS,
}

/// 页面动作：由 main.rs 负责发请求
pub enum ModelsAction {
    None,
    Refresh,
    /// 启用/停用：provider, model
    Toggle(String, String, bool),
    /// 自动路由参与/排除：provider, model
    ToggleAuto(String, String, bool),
}

pub struct ModelsUi {
    pub search: String,
    pub filter: usize, // 0 全部 1 已启用 2 降级 3 异常 4 已停用
    /// 提供方筛选；None = 全部（下拉允许留空）
    pub provider: Option<String>,
    pub sort: SortKey,
    pub sort_asc: bool,
    /// 详情弹窗：模型 + 该行的评分（评分可能缺）
    pub detail: Option<(ModelView, Option<StrategyEntryView>)>,
    deployments_view: bool,
    inspected_id: Option<String>,
    auto_file_confirmation: Option<(String, String, bool)>,
}

impl Default for ModelsUi {
    fn default() -> Self {
        Self {
            search: String::new(),
            filter: 1,
            provider: None,
            sort: SortKey::default(),
            sort_asc: false,
            detail: None,
            deployments_view: true,
            inspected_id: None,
            auto_file_confirmation: None,
        }
    }
}

impl ModelsUi {
    pub(crate) fn clear_auto_confirmation(&mut self) { self.auto_file_confirmation = None; }
    /// Explicit Radar navigation always opens the selected provider's operational deployment list.
    pub(crate) fn focus_provider_deployments(&mut self, name: String) {
        self.provider = Some(name.clone());
        self.search = name;
        self.filter = 0;
        self.deployments_view = true;
        self.inspected_id = None;
        self.detail = None;
        self.auto_file_confirmation = None;
    }
    /// 点表头：同列切升降序，异列默认升序（评分列默认降序）
    fn toggle_sort(&mut self, key: SortKey) {
        self.sort_asc = if self.sort == key {
            !self.sort_asc
        } else {
            key != SortKey::Score
        };
        self.sort = key;
    }

    fn matches(&self, m: &ModelView) -> bool {
        if let Some(p) = &self.provider {
            if &m.provider != p {
                return false;
            }
        }
        match self.filter {
            // Enabled/disabled filters require explicit runtime evidence.
            // Unknown rows remain in All; health is a separate property.
            1 => m.reported_enabled == Some(true),
            2 => health_of(m) == Health::Flaky,
            3 => health_of(m) == Health::Abnormal,
            4 => m.reported_enabled == Some(false),
            _ => true,
        }
    }

    fn text_match(&self, m: &ModelView) -> bool {
        let q = self.search.trim().to_lowercase();
        if q.is_empty() {
            return true;
        }
        m.model.to_lowercase().contains(&q) || m.provider.to_lowercase().contains(&q)
    }
}

/// 渠道状态标签（`/admin/status` 的 `provider_status` / `computed_status`）。
///
/// 注意：match 的**输入**是原始英文状态串（`healthy` 等），不是翻译后的文案；
/// 返回值才走 `t()`。禁止反过来写成 `match i18n::t("健康")` —— 英文模式下
/// 那样永远匹配不上，渠道状态会全部显示成「未知」。
fn provider_status_label(s: &str) -> &'static str {
    match s {
        "healthy" => i18n::t("健康"),
        "degraded" => i18n::t("降级"),
        "exhausted" => i18n::t("额度耗尽"),
        "unavailable" => i18n::t("不可用"),
        "disabled" => i18n::t("已停用"),
        _ => i18n::t("未知"),
    }
}

/// 分段筛选按钮的计数：`[全部, 已启用, 正常, 异常, 已停用]`。
///
/// 分母必须与表格同源（提供方下拉 + 关键词），否则数字会互相矛盾：
/// 「已启用」按全量算得 42，而表格只显示当前渠道的 12 行，用户点「已启用」
/// 得到 0 条，看起来像筛选坏了。五个数在同一行里必须能对得上。
fn filter_counts(mui: &ModelsUi, models: &[ModelView]) -> [usize; 5] {
    let mut c = [0usize; 5];
    for m in models {
        if let Some(p) = &mui.provider {
            if &m.provider != p {
                continue;
            }
        }
        if !mui.text_match(m) {
            continue;
        }
        c[0] += 1;
        if m.reported_enabled == Some(true) {
            c[1] += 1;
        }
        let health = health_of(m);
        // c[2] 是「降级」档（partial），不是「正常」—— 见 matches 里的说明。
        if health == Health::Flaky {
            c[2] += 1;
        }
        if health == Health::Abnormal {
            c[3] += 1;
        }
        if m.reported_enabled == Some(false) {
            c[4] += 1;
        }
    }
    c
}

/// 按 (provider, model) 精确匹配评分条目；评分榜条数很少，线性扫描足够便宜
fn find_score<'a>(
    strategy: Option<&'a StrategyView>,
    m: &ModelView,
) -> Option<&'a StrategyEntryView> {
    strategy.and_then(|s| {
        s.entries
            .iter()
            .find(|e| e.provider == m.provider && e.model == m.model)
    })
}

/// 拼出 `config.yaml` 的完整路径（用于在页面上明示写的是哪份配置）。
fn config_path_of(dir: &str) -> String {
    std::path::Path::new(dir)
        .join("config.yaml")
        .to_string_lossy()
        .into_owned()
}

/// 该模型是否被排除在自动路由之外。
///
/// 名单里 `model` 与 `provider/model` 两种写法都算命中（网关侧
/// `collect_candidates` 的过滤逻辑一致），否则用户在 config.yaml 里手写
/// 裸模型名时，控制台开关会显示成「开」，与实际行为相反。
fn excluded(exclude: &[String], provider: &str, model: &str) -> bool {
    let full = format!("{provider}/{model}");
    exclude.iter().any(|e| e == model || e == &full)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AutoRowState { Disabled, Unknown, GlobalExcluded, ProviderExcluded, Included }

// Core's flat exclusion strings can match both a bare ID and a composite.
pub(crate) fn auto_entry_unambiguous(rows: &[ModelView], provider: &str, model: &str) -> bool {
    let entry = format!("{provider}/{model}");
    let mut selected = 0;
    for row in rows {
        if row.provider == provider && row.model == model { selected += 1; }
        else if row.model == entry || format!("{}/{}", row.provider, row.model) == entry {
            return false;
        }
    }
    selected == 1
}

/// A real deployment toggle requires exactly one nonblank runtime identity
/// and an explicit boolean, including when invoked outside the table.
pub(crate) fn runtime_toggle_state(rows: &[ModelView], provider: &str, model: &str) -> Option<bool> {
    if provider.trim().is_empty() || model.trim().is_empty() { return None; }
    let mut matching = rows.iter().filter(|r| r.provider == provider && r.model == model);
    let row = matching.next()?;
    if matching.next().is_some() { return None; }
    row.reported_enabled
}

fn auto_row_state(enabled: Option<bool>, exclude: Option<&[String]>, provider: &str, model: &str) -> AutoRowState {
    match enabled {
        None => return AutoRowState::Unknown,
        Some(false) => return AutoRowState::Disabled,
        Some(true) => {}
    }
    let Some(exclude) = exclude else { return AutoRowState::Unknown; };
    if exclude.iter().any(|e| e == model) { AutoRowState::GlobalExcluded }
    else if excluded(exclude, provider, model) { AutoRowState::ProviderExcluded }
    else { AutoRowState::Included }
}


fn pct(v: f64, total: f64) -> String {
    if total <= 0.0 {
        "0%".to_string()
    } else {
        format!("{:.0}%", (v / total) * 100.0)
    }
}

fn score_color(s: f64) -> Color32 {
    if s >= 0.5 {
        GREEN
    } else if s >= 0.2 {
        AMBER
    } else {
        RED
    }
}

/// Summary scope is all returned deployment rows, independent of the active
/// filter; the catalog counts exact model IDs separately.
#[derive(Default)]
struct DeploymentSummary {
    total: usize, enabled: usize, disabled: usize, unknown: usize,
    healthy: usize, untested: usize, flaky: usize, abnormal: usize,
    error_known: Option<u64>, error_unknown: usize,
}
fn deployment_summary(models: &[ModelView]) -> DeploymentSummary {
    let mut s=DeploymentSummary { total:models.len(), error_known:Some(0), ..Default::default() };
    for m in models {
        match m.reported_enabled {
            Some(true)=>s.enabled+=1, Some(false)=>s.disabled+=1, None=>s.unknown+=1,
        }
        match health_of(m) {
            Health::Normal=>s.healthy+=1,Health::Untested=>s.untested+=1,
            Health::Flaky=>s.flaky+=1,Health::Abnormal=>s.abnormal+=1,_=>(),
        }
        match m.reported_error_total {
            Some(n)=>s.error_known=s.error_known.and_then(|sum|sum.checked_add(n)),
            None=>s.error_unknown+=1,
        }
    }
    s
}
fn deployment_wide_columns(width:f32)->bool { width>=1160.0 }

/// A catalog group is not a routing alias, and has no global enable switch.
/// Keep the existing per-provider editor reachable from this read-only summary.
#[allow(clippy::too_many_arguments)]
pub fn show(
    ui: &mut Ui,
    models: &[ModelView],
    enabled: Option<&[String]>,
    exclude: Option<&[String]>,
    exclude_error: Option<&str>,
    auto_actions_ready: bool,
    runtime_actions_ready: bool,
    strategy: Option<&StrategyView>,
    loading: bool,
    toggle_busy: bool,
    err: Option<&str>,
    cfg_dir: &str,
    mui: &mut ModelsUi,
) -> ModelsAction {
    graphite_page(ui, |ui| {
        if mui.deployments_view {
            let catalog_button = if runtime_actions_ready && !loading && err.is_none() && !models.is_empty() {
                let summary=deployment_summary(models);
                let count=models.iter().filter(|m| !m.model.is_empty() && !m.provider.is_empty())
                    .map(|m|m.model.as_str()).collect::<std::collections::BTreeSet<_>>().len();
                format!("{} · {count} IDs · {} {}",ctl_text("展开完整目录","Open full catalog"),
                    ctl_text("已停用部署","Disabled deployments"),summary.disabled)
            } else {ctl_text("展开完整目录","Open full catalog").to_owned()};
            show_deployments(ui,models,enabled,exclude,exclude_error,auto_actions_ready,
                runtime_actions_ready,strategy,loading,toggle_busy,err,cfg_dir,mui,&catalog_button)
        } else {show_catalog(ui,models,loading,err,mui)}
    })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CatalogHealth {
    Ready,
    NotReady,
    Unknown,
}

fn catalog_health(row: &ModelView) -> CatalogHealth {
    // "unhealthy" reports the last provider discovery probe, not model key availability.
    // A retained model may still have usable keys; use the model's own catalog counts.
    if row.reported_enabled.is_none() { return CatalogHealth::Unknown; }
    if row.reported_enabled == Some(false) || matches!(row.provider_status.as_str(),
        "disabled" | "cooldown" | "exhausted" | "unavailable") {
        return CatalogHealth::NotReady;
    }
    match row.overall_status.as_str() {
        "available" | "partial" if row.available_keys > 0 => CatalogHealth::Ready,
        "disabled" | "unavailable" | "cooldown" => CatalogHealth::NotReady,
        _ => CatalogHealth::Unknown,
    }
}

type ModelCatalog<'a> =
    std::collections::BTreeMap<&'a str, std::collections::BTreeMap<&'a str, CatalogHealth>>;

fn model_catalog<'a>(models: &'a [ModelView], query: &str, stale: bool) -> ModelCatalog<'a> {
    let mut groups = ModelCatalog::new();
    for m in models {
        if m.model.is_empty() || m.provider.is_empty() || (!query.is_empty()
            && !m.model.to_lowercase().contains(query) && !m.provider.to_lowercase().contains(query)) {
            continue;
        }
        let health = if stale { CatalogHealth::Unknown } else { catalog_health(m) };
        groups.entry(m.model.as_str()).or_default().entry(m.provider.as_str())
            .and_modify(|known| { if *known != health { *known = CatalogHealth::Unknown; } })
            .or_insert(health);
    }
    groups
}

fn catalog_discovery_failures<'a>(models: &'a [ModelView], model: &str, stale: bool) -> std::collections::BTreeSet<&'a str> {
    models.iter()
        .filter(|m| !stale && m.model == model && m.provider_status == "unhealthy")
        .map(|m| m.provider.as_str())
        .collect()
}

fn catalog_summary(providers: &std::collections::BTreeMap<&str, CatalogHealth>) -> (usize, usize) {
    let available = providers.values().filter(|&&s| s == CatalogHealth::Ready).count();
    let unknown = providers.values().filter(|&&s| s == CatalogHealth::Unknown).count();
    (available, unknown)
}

// Catalog evidence only; no inference about runtime dispatch readiness.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CatalogCoverage {
    All,
    Some,
    NoneReady,
    Unknown,
}

fn catalog_coverage(ready: usize, unknown: usize, total: usize) -> CatalogCoverage {
    if total == 0 || (ready == 0 && unknown > 0) {
        CatalogCoverage::Unknown
    } else if ready == total {
        CatalogCoverage::All
    } else if ready > 0 {
        CatalogCoverage::Some
    } else {
        CatalogCoverage::NoneReady
    }
}

fn catalog_coverage_label(coverage: CatalogCoverage) -> &'static str {
    match coverage {
        CatalogCoverage::All => ctl_text("全部", "All"),
        CatalogCoverage::Some => ctl_text("部分", "Partial"),
        CatalogCoverage::NoneReady => ctl_text("无可用", "None"),
        CatalogCoverage::Unknown => ctl_text("未知", "Unknown"),
    }
}

const CATALOG_HEADER_H: f32 = 28.0;
const CATALOG_ROW_H: f32 = 33.0;

// A scroll child can have infinite available_height. Measure its visible
// clip and preceding content instead. Reserve the selected details card;
// a short window retains outer scrolling rather than hiding controls.
fn catalog_body_limit(viewport: f32, preceding: f32, inspected: bool) -> f32 {
    let inspection = if inspected { 224.0 } else { 0.0 };
    (viewport - preceding - CATALOG_HEADER_H - 32.0 - inspection).max(120.0)
}

fn catalog_status_text(status: CatalogHealth) -> &'static str {
    match status {
        CatalogHealth::Ready => ctl_text("目录可用", "Catalog available"),
        CatalogHealth::NotReady => ctl_text("目录不可用", "Catalog unavailable"),
        CatalogHealth::Unknown => i18n::t("未知"),
    }
}

fn show_catalog(ui: &mut Ui, models: &[ModelView], loading: bool, err: Option<&str>, mui: &mut ModelsUi) -> ModelsAction {
    let palette = crate::theme::graphite::palette(ui.ctx());
    let mut action = ModelsAction::None;
    page_v(ui, egui::containers::scroll_area::ScrollBarVisibility::AlwaysVisible, |ui| {
        let viewport = ui.clip_rect().height();
        let page_top = ui.cursor().top();
        control_heading(ui, ctl_text("模型管理", "Model management"), "", |ui| {
            if ui.add_enabled(!loading, egui::Button::new(i18n::t("刷新"))).clicked() { action = ModelsAction::Refresh; }
            if ui.button(ctl_text("收起目录 · 返回渠道放行", "Close catalog · deployments & allowlist")).clicked() { mui.deployments_view = true; }
            if loading { ui.spinner(); }
        });
        if let Some(e) = err {
            ui.colored_label(palette.amber, ctl_text("数据未刷新，目录可用性未知", "Refresh failed; current catalog availability is unknown."))
                .on_hover_text(e);
        }
        control_card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.add_sized([ui.available_width().min(260.0), 29.0],
                    egui::TextEdit::singleline(&mut mui.search).hint_text(i18n::t("筛选模型名或提供方…")));
                ui.label(RichText::new(ctl_text("按精确模型 ID 归组，不代表路由顺序", "Exact model ID groups, not dispatch order."))
                    .small().color(palette.text_muted));
            });
        });
        ui.add_space(8.0);
        let groups = model_catalog(models, &mui.search.trim().to_lowercase(), err.is_some());
        if groups.is_empty() {
            let label = if loading { i18n::t("加载中…") }
                else if err.is_some() { ctl_text("没有可核实的模型目录", "No verified model catalog.") }
                else { i18n::t("没有匹配的模型") };
            ui.label(RichText::new(label).color(palette.text_muted));
            return;
        }
        let rows = groups.iter().collect::<Vec<_>>();
        let wide = ui.available_width() >= 580.0;
        let cols = if wide {
            vec![Column::remainder(), Column::initial(108.0), Column::initial(180.0)]
        } else {
            vec![Column::remainder(), Column::initial(128.0)]
        };
        // A filtered-out selection does not render the inspection card.
        let has_inspection = mui.inspected_id.as_deref().is_some_and(|id| groups.contains_key(id));
        control_card(ui, |ui| {
            let preceding = (ui.cursor().top() - page_top).max(0.0);
            let max_h = catalog_body_limit(viewport, preceding, has_inspection);
            let table = compact_data_table(ui, "model_catalog_groups", &cols, CATALOG_ROW_H, rows.len(), max_h)
                .sense(Sense::click());
            let table = table.header(CATALOG_HEADER_H, |mut header| {
                header.col(|ui| { ui.label(RichText::new(ctl_text("模型 ID", "Model ID")).small().color(palette.text_muted)); });
                if wide {
                    header.col(|ui| { ui.label(RichText::new(ctl_text("目录渠道", "Catalog providers")).small().color(palette.text_muted)); });
                }
                header.col(|ui| { ui.label(RichText::new(ctl_text("目录可用", "Catalog available")).small().color(palette.text_muted)); });
            });
            table.body(|body| {
                body.rows(CATALOG_ROW_H, rows.len(), |mut row| {
                    let (id, providers) = rows[row.index()];
                    let selected = mui.inspected_id.as_deref() == Some(*id);
                    let (ready, unknown) = catalog_summary(providers);
                    row.col(|ui| {
                        ui.add(Label::new(RichText::new(*id).monospace()
                            .color(if selected { palette.primary } else { palette.text })).truncate()).on_hover_text(*id);
                    });
                    if wide {
                        row.col(|ui| { ui.label(RichText::new(providers.len().to_string()).monospace().color(palette.text)); });
                    }
                    row.col(|ui| {
                        let total = providers.len();
                        let coverage = catalog_coverage(ready, unknown, total);
                        let value = if unknown == total { "—".into() } else { format!("{ready}/{total}") };
                        let status = catalog_coverage_label(coverage);
                        let color = match coverage {
                            CatalogCoverage::All => palette.green,
                            CatalogCoverage::Some => palette.amber,
                            CatalogCoverage::NoneReady | CatalogCoverage::Unknown => palette.text_muted,
                        };
                        let detail = if i18n::is_zh() {
                            format!("已知可用 {ready} · 已知不可用 {} · 未知 {unknown}", total - ready - unknown)
                        } else {
                            format!("Known available {ready} · known unavailable {} · unknown {unknown}", total - ready - unknown)
                        };
                        let help = format!("{detail}\n{}",
                            ctl_text("表示目录状态，不保证实际派发", "Catalog status does not guarantee dispatch."));
                        ui.add(Label::new(RichText::new(format!("{value} · {status}")).monospace().color(color)).truncate())
                            .on_hover_text(help);
                    });
                    if row.response().clicked() {
                        mui.inspected_id = if selected { None } else { Some((*id).to_string()) };
                    }
                });
            });
        });
        if let Some(id) = mui.inspected_id.clone() {
            if let Some(routes) = groups.get(id.as_str()) {
                let discovery_failed = catalog_discovery_failures(models, &id, err.is_some());
                ui.add_space(8.0);
                control_card(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(&id).monospace().strong().color(palette.text));
                        if ui.button(ctl_text("管理这些渠道", "Manage matching deployments")).clicked() {
                            mui.search = id.clone();
                            mui.provider = None;
                            mui.filter = 0;
                            mui.deployments_view = true;
                        }
                    });
                    ui.label(RichText::new(ctl_text("回退顺序看策略，实际命中看请求轨迹", "See Strategy for fallback order and Trace for actual dispatches."))
                        .small().color(palette.text_muted));
                    egui::ScrollArea::vertical().id_salt("catalog-providers").max_height(118.0).show(ui, |ui| {
                        for (&p, &status) in routes {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(p);
                                let color = if status == CatalogHealth::Ready { palette.green } else { palette.text_muted };
                                ui.label(RichText::new(catalog_status_text(status)).small().color(color));
                                if discovery_failed.contains(p) {
                                    ui.label(RichText::new(ctl_text("目录探测异常", "Discovery probe failed")).small().color(palette.amber));
                                }
                            });
                        }
                    });
                });
            }
        }
    });
    action
}

#[cfg(test)]
mod model_catalog_tests {
    use super::*;

    #[test]
    fn keeps_exact_ids_and_separates_cooldown_from_a_ready_catalog_provider() {
        let id = "vendor/model:free";
        let records = [
            ModelView { model: id.into(), provider: "a".into(), enabled: true, reported_enabled: Some(true),
                overall_status: "available".into(), available_keys: 1, ..Default::default() },
            ModelView { model: id.into(), provider: "b".into(), enabled: true, reported_enabled: Some(true),
                overall_status: "available".into(), provider_status: "cooldown".into(),
                available_keys: 1, ..Default::default() },
            ModelView { model: "vendor/model".into(), provider: "a".into(), enabled: true, reported_enabled: Some(true),
                overall_status: "available".into(), ..Default::default() },
        ];
        let groups = model_catalog(&records, "", false);
        assert_eq!(groups.len(), 2);
        assert_eq!(catalog_summary(&groups[id]), (1, 0));
        assert_eq!(groups[id]["b"], CatalogHealth::NotReady);
        assert_eq!(catalog_summary(&groups["vendor/model"]), (0, 1));
        assert_eq!(catalog_summary(&model_catalog(&records, "", true)[id]), (0, 2));
    }

    #[test]
    fn discovery_probe_failure_does_not_override_model_catalog_availability() {
        let retained = ModelView { model: "m".into(), provider: "p".into(), enabled: true, reported_enabled: Some(true),
            supported_keys: 1, available_keys: 1, overall_status: "available".into(),
            provider_status: "unhealthy".into(), ..Default::default() };
        assert_eq!(catalog_health(&retained), CatalogHealth::Ready);
        assert!(matches!(health_of(&retained), Health::Normal));
        let records = [retained.clone()];
        assert_eq!(model_catalog(&records, "", false)["m"]["p"], CatalogHealth::Ready);
        assert!(catalog_discovery_failures(&records, "m", false).contains("p"));
        assert!(catalog_discovery_failures(&records, "other", false).is_empty());
        assert!(catalog_discovery_failures(&records, "m", true).is_empty());
        assert_eq!(model_catalog(&records, "", true)["m"]["p"], CatalogHealth::Unknown);
        let unavailable = ModelView { available_keys: 0, overall_status: "unavailable".into(), ..retained.clone() };
        assert_eq!(catalog_health(&unavailable), CatalogHealth::NotReady);
        let disabled = ModelView { enabled: false, reported_enabled: Some(false), ..retained.clone() };
        assert_eq!(catalog_health(&disabled), CatalogHealth::NotReady);
        let unknown = ModelView { overall_status: "unknown".into(), ..retained.clone() };
        assert_eq!(catalog_health(&unknown), CatalogHealth::Unknown);
        let contradictory = ModelView { available_keys: 0, ..retained.clone() };
        assert_eq!(catalog_health(&contradictory), CatalogHealth::Unknown);
        for status in ["disabled", "cooldown", "exhausted", "unavailable"] {
            let blocked = ModelView { provider_status: status.into(), ..retained.clone() };
            assert_eq!(catalog_health(&blocked), CatalogHealth::NotReady);
        }
    }

    #[test]
    fn duplicate_conflicting_provider_rows_stay_unknown_without_double_counting() {
        let known = ModelView { model: "m".into(), provider: "p".into(), enabled: true, reported_enabled: Some(true),
            overall_status: "available".into(), available_keys: 1, ..Default::default() };
        let other = ModelView { overall_status: "unavailable".into(), ..known.clone() };
        let records = [known, other];
        let groups = model_catalog(&records, "m", false);
        assert_eq!(groups["m"].len(), 1);
        assert_eq!(catalog_summary(&groups["m"]), (0, 1));
    }
    #[test]
    fn coverage_distinguishes_complete_partial_unavailable_and_unknown() {
        assert_eq!(catalog_coverage(2, 0, 2), CatalogCoverage::All);
        assert_eq!(catalog_coverage(1, 0, 2), CatalogCoverage::Some);
        assert_eq!(catalog_coverage(1, 1, 2), CatalogCoverage::Some);
        assert_eq!(catalog_coverage(0, 1, 2), CatalogCoverage::Unknown);
        assert_eq!(catalog_coverage(0, 2, 2), CatalogCoverage::Unknown);
        assert_eq!(catalog_coverage(0, 0, 2), CatalogCoverage::NoneReady);
        assert_eq!(catalog_coverage(0, 0, 0), CatalogCoverage::Unknown);
        for status in [CatalogCoverage::All, CatalogCoverage::Some, CatalogCoverage::NoneReady, CatalogCoverage::Unknown] {
            assert!(!catalog_coverage_label(status).is_empty());
        }
    }

    #[test]
    fn model_catalog_body_limit_uses_viewport_and_reserves_inspection() {
        assert_eq!(catalog_body_limit(1100.0, 140.0, false), 900.0);
        assert_eq!(catalog_body_limit(1100.0, 140.0, true), 676.0);
        assert_eq!(catalog_body_limit(700.0, 140.0, false), 500.0);
        assert_eq!(catalog_body_limit(280.0, 140.0, true), 120.0);
    }

    #[test]
    fn model_catalog_sparse_rows_keep_inspection_close_and_dense_height_bounded() {
        use crate::ui::dashboard_page::compact_layout_test_support as layout;
        for dark in [false, true] {
            for width in [1600.0, 500.0] {
                for count in [0usize, 1, 4, 120] {
                    let ctx = egui::Context::default();
                    crate::theme::apply_light(&ctx);
                    crate::theme::set_graphite(&ctx, dark);
                    let rows = (0..count).map(|n| ModelView {
                        model: format!("test-model-{n:03}"), provider: "test".into(),
                        enabled: true, reported_enabled: Some(true), overall_status: "available".into(),
                        available_keys: 1, supported_keys: 1, ..Default::default()
                    }).collect::<Vec<_>>();
                    let mut mui = ModelsUi::default();
                    if count == 4 { mui.inspected_id = Some("test-model-003".into()); }
                    let render = |mui: &mut ModelsUi| ctx.run_ui(egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 1200.0))),
                        ..Default::default()
                    }, |ui| { let _ = show_catalog(ui, &rows, false, None, mui); });
                    let _ = render(&mut mui);
                    let frame = render(&mut mui);
                    if count == 0 {
                        layout::text(&frame.shapes, i18n::t("没有匹配的模型"));
                    } else {
                        let panel = layout::card(&frame.shapes, "test-model-000", dark);
                        let max_h = if count <= 4 { 28.0 + count as f32 * 42.0 + 40.0 } else { 1200.0 };
                        assert!(panel.height() <= max_h, "catalog retains blank table space: {panel:?}, count={count}, width={width}, dark={dark}");
                        if count == 120 {
                            // Reject Test.18's old 540pt fixed dense body cap.
                            assert!(panel.height() > 700.0, "dense catalog failed to use room: {panel:?}");
                        }
                        if count <= 4 {
                            let last = layout::text_in(&frame.shapes, &format!("test-model-{:03}", count-1), Some(panel));
                            assert!(panel.bottom()-last.bottom() <= 55.0, "sparse catalog bottom has blank band");
                        }
                        if count == 4 {
                            let action = layout::text(&frame.shapes, ctl_text("管理这些渠道", "Manage matching deployments"));
                            assert!(action.top() >= panel.bottom()-1.0 && action.top()-panel.bottom() < 100.0,
                                "selected model controls stranded below sparse catalog");
                            assert_eq!(mui.inspected_id.as_deref(), Some("test-model-003"));
                        }
                    }
                }
            }
        }
    }

}

// The deployment renderer now opts into the same Graphite surface as the
// catalog. Resolve its local scope; never style another legacy page.
fn model_ink(ui:&Ui,color:Color32)->Color32 {
    if !crate::theme::graphite::is_graphite_ui(ui) { return color; }
    let p=crate::theme::graphite::palette_for_ui(ui);
    match color { TEXT=>p.text,TEXT_MUTED|GRAY=>p.text_muted,CARD=>p.card,
        BORDER=>p.border,SECONDARY=>p.secondary,BLUE|PRIMARY=>p.primary,
        GREEN=>p.green,AMBER=>p.amber,RED=>p.red,_=>color }
}
fn model_kv(ui:&mut Ui,label:&str,value:&str) {
    ui.horizontal(|ui| {
        ui.add_sized([96.0,18.0],Label::new(RichText::new(label).small().color(model_ink(ui,TEXT_MUTED))).truncate());
        ui.label(RichText::new(value).small());
    });
}
fn model_muted(ui:&mut Ui,text:&str) {
    ui.label(RichText::new(text).small().color(model_ink(ui,TEXT_MUTED)));
}
fn model_status_text(ui:&mut Ui,text:&str,color:Color32) {
    let ink=model_ink(ui,color);
    status_text(ui,text,ink);
}
fn model_card(ui:&mut Ui,compact:bool,add:impl FnOnce(&mut Ui)) {
    let p=crate::theme::graphite::palette_for_ui(ui);
    Frame::new().fill(p.card).stroke(Stroke::new(1.0,p.border))
        .corner_radius(CornerRadius::same(crate::theme::CARD_RADIUS))
        .inner_margin(if compact {Margin::symmetric(crate::theme::CARD_PADDING_LADDER[1],4)}
            else {Margin::same(crate::theme::CARD_PADDING_LADDER[1])})
        .show(ui,|ui| {ui.set_width(ui.available_width());add(ui);});
}
fn model_filter_controls(ui:&mut Ui,mui:&mut ModelsUi,providers:&[String],compact:bool) {
    ui.add_sized([if compact{145.0}else{240.0},if compact{24.0}else{30.0}],
        egui::TextEdit::singleline(&mut mui.search).hint_text(i18n::t("筛选模型名或提供方…")));
    crate::widgets::surface::select_opt(ui,"model_provider_filter",if compact{115.0}else{168.0},
        &mut mui.provider,providers,i18n::t("全部提供方"));
}
fn model_filter_buttons(ui:&mut Ui,mui:&mut ModelsUi,labels:&[&str]) {
    let p=crate::theme::graphite::palette_for_ui(ui);
    for (idx,label) in labels.iter().enumerate() {
        let selected=idx==mui.filter;
        let button=egui::Button::new(RichText::new(*label).small()
            .color(if selected {p.on_accent}else{p.text_muted}))
            .fill(if selected {p.primary}else{p.card})
            .stroke(if selected{Stroke::NONE}else{Stroke::new(1.0,p.border)})
            .corner_radius(CornerRadius::same(7));
        if ui.add(button).clicked() {mui.filter=idx;}
    }
}
fn model_filter_bar(ui:&mut Ui,mui:&mut ModelsUi,providers:&[String],labels:&[&str],count:&str,compact:bool) {
    // Keep the count in a separate measured lane from segmented buttons.
    // A wrapped label at the end of the same row can paint into a preceding
    // segment (real C60 Windows paint regression). Neither lane nests an
    // RTL/remaining-width child; long translations can wrap independently.
    ui.horizontal_wrapped(|ui| {
        if compact {ui.spacing_mut().item_spacing.x=5.0;}
        model_filter_controls(ui,mui,providers,compact);
        model_muted(ui,count);
    });
    ui.horizontal_wrapped(|ui| {
        if compact {ui.spacing_mut().item_spacing.x=5.0;}
        model_filter_buttons(ui,mui,labels);
    });
}

/// Unknown or ambiguous identities show a passive dash, never a fake switch.
fn runtime_model_toggle(ui: &mut Ui, state: Option<bool>, ready: bool) -> Option<bool> {
    let Some(on) = state else {
        ui.label(RichText::new("—").color(model_ink(ui,TEXT_MUTED))).on_hover_text(ctl_text(
            "模型启用状态或身份未确认，请刷新后重试",
            "Model allowlist state or identity is unverified. Refresh and retry."));
        return None;
    };
    let response = confirmed_switch_sized(ui, on, 34.0, 20.0, ready)
        .on_hover_text(i18n::t("启用 / 停用该模型（写入该渠道的放行名单）"));
    (ready && response.changed()).then_some(!on)
}

// The outer scroll area's available width can follow its widest child
// rather than the actual content viewport. Bind the table to the clipped
// page lane (and keep a small safety inset for the scroll clip expansion).
fn deployment_table_lane(ui:&Ui)->f32 {
    (ui.clip_rect().intersect(ui.ctx().content_rect()).right()-ui.cursor().left()-4.0).max(1.0)
}

/// Deterministic initial widths, based on real rendered header/provider text
/// and bounded metric/control columns. The model-name column owns all spare
/// lane width; the final Key column never swallows the unused viewport.
/// Columns remain resizable through the existing data_table_v wrapper.
fn deployment_column_widths(ui:&Ui,cols:&[(&'static str,Option<SortKey>,bool)],
    rows:&[(&ModelView,Option<&StrategyEntryView>)],lane:f32,wide:bool,auto_dash_only:bool,score_dash_only:bool)->Vec<f32> {
    let palette=crate::theme::graphite::palette_for_ui(ui);
    let measured=|text:&str,size:f32|ui.painter().layout_no_wrap(text.to_owned(),
        egui::FontId::proportional(size),palette.text).size().x;
    const GAP:f32=8.0; // data_table_v sets native inter-column spacing to 8.
    let body=(lane-GAP*cols.len().saturating_sub(1) as f32).max(1.0);
    let mut widths=Vec::with_capacity(cols.len());
    let mut model_idx=0;
    for (idx,(label,key,_)) in cols.iter().enumerate() {
        let header=measured(&format!("{label} ↓"),11.5)+8.0;
        let target=match key {
            Some(SortKey::Model)=>{model_idx=idx;0.0}
            Some(SortKey::Idx)=>header.clamp(36.0,52.0),
            Some(SortKey::On)=>header.clamp(42.0,64.0),
            Some(SortKey::Auto) if auto_dash_only=>header.max(36.0),
            Some(SortKey::Auto)=>{
                let action=[ctl_text("未排除","Included entry"),ctl_text("已排除","Excluded entry"),
                    ctl_text("全局排除","Global exclusion"),ctl_text("待核实","Unverified")]
                    .iter().map(|s|measured(s,11.5)+18.0).fold(header,f32::max);
                action.clamp(60.0,if wide{116.0}else{110.0})
            }
            Some(SortKey::Provider)=>{
                let names=rows.iter().map(|(m,_)|measured(&m.provider,11.5)+12.0).fold(header,f32::max);
                names.clamp(70.0,if wide{132.0}else{95.0})
            }
            Some(SortKey::Status)=>header.max(if wide{76.0}else{62.0}),
            Some(SortKey::Ctx)=>header.max(72.0),
            Some(SortKey::Caps)=>header.max(126.0),
            Some(SortKey::Score) if score_dash_only=>header.max(36.0),
            Some(SortKey::Score)=>header.max(68.0),
            Some(SortKey::SuccessRate)=>header.max(if wide{108.0}else{98.0}),
            Some(SortKey::TokS)=>header.max(76.0),
            Some(SortKey::Errors)=>header.max(112.0),
            Some(SortKey::Keys)=>header.max(60.0),
            None=>header.max(36.0),
        };
        widths.push(target);
    }
    // Keep the model lane readable on the short window; shrink the metric
    // targets toward their minimum only when the measured lane is smaller.
    let model_min=if wide{260.0}else{175.0};
    let other_sum=widths.iter().sum::<f32>();
    let other_floor=36.0*cols.len().saturating_sub(1) as f32;
    if other_sum>body-model_min && other_sum>other_floor {
        let factor=((body-model_min-other_floor)/(other_sum-other_floor)).clamp(0.0,1.0);
        for (idx,w) in widths.iter_mut().enumerate() {
            if idx!=model_idx {*w=36.0+(*w-36.0)*factor;}
        }
    }
    widths[model_idx]=(body-widths.iter().sum::<f32>()).max(36.0);
    widths
}

/// Existing per-provider deployment editor; action signatures are unchanged.
#[allow(clippy::too_many_arguments)]
fn show_deployments(
    ui: &mut Ui,
    models: &[ModelView],
    enabled: Option<&[String]>,
    exclude: Option<&[String]>,
    exclude_error: Option<&str>,
    auto_actions_ready: bool,
    runtime_actions_ready: bool,
    strategy: Option<&StrategyView>,
    loading: bool,
    toggle_busy: bool,
    err: Option<&str>,
    // 控制台实际读写的那份 `config.yaml` 所在目录（「自动」列写的就是它）。
    // 显示出来是为了让用户一眼确认「写的是哪份配置」—— 部署目录和仓库目录
    // 不是一回事，写错文件时 UI 上完全看不出来（开关照画、点完就回弹）。
    cfg_dir: &str,
    mui: &mut ModelsUi,
    catalog_button: &str,
) -> ModelsAction {
    let mut action = ModelsAction::None;

    // ── 提供方下拉候选（全量模型，不受筛选影响）──
    let providers: Vec<String> = models.iter().map(|m| m.provider.as_str())
        .collect::<std::collections::BTreeSet<_>>().into_iter().map(str::to_owned).collect();
    // 选中的提供方已不存在时回落到「全部」，避免空表
    if let Some(p) = &mui.provider {
        if !providers.contains(p) {
            mui.provider = None;
        }
    }

    // ── 可见行 + 评分左连接 ──
    // Build the score index once per render instead of scanning the ranking for every model.
    let mut scores = std::collections::HashMap::new();
    if let Some(strategy) = strategy {
        for entry in &strategy.entries {
            scores.entry((entry.provider.as_str(), entry.model.as_str())).or_insert(entry);
        }
    }
    let query = mui.search.trim().to_lowercase();
    let mut rows: Vec<(&ModelView, Option<&StrategyEntryView>)> = models
        .iter()
        .filter(|m| mui.matches(m) && (query.is_empty()
            || m.model.to_lowercase().contains(&query)
            || m.provider.to_lowercase().contains(&query)))
        .map(|m| (m, scores.get(&(m.provider.as_str(), m.model.as_str())).copied()))
        .collect();

    // ── 排序（稳定排序，同值保持原顺序）──
    rows.sort_by(|a, b| {
        // Unknown data sorts last in both directions, never as a synthetic zero.
        let missing = match mui.sort {
            SortKey::SuccessRate => Some((a.0.requests_7d == 0, b.0.requests_7d == 0)),
            SortKey::TokS => Some((a.0.tok_s.is_none(), b.0.tok_s.is_none())),
            SortKey::Score => Some((a.1.is_none(), b.1.is_none())),
            SortKey::On => Some((a.0.reported_enabled.is_none(), b.0.reported_enabled.is_none())),
            SortKey::Errors => Some((a.0.reported_error_total.is_none(), b.0.reported_error_total.is_none())),
            _ => None,
        };
        if let Some((a_missing, b_missing)) = missing {
            if a_missing != b_missing { return a_missing.cmp(&b_missing); }
        }
        let ord = match mui.sort {
            SortKey::Model => a.0.model.cmp(&b.0.model),
            SortKey::Provider => {
                a.0.provider
                    .cmp(&b.0.provider)
                    .then_with(|| a.0.model.cmp(&b.0.model))
            }
            SortKey::Status => {
                // 按健康度排序：同健康列口径（停用 / 待测 / 正常 / 降级 / 异常），
                // 与 `health_of` 共用同一套判定（见 `health_rank`）。
                health_rank(&a.0).cmp(&health_rank(&b.0))
            }
            SortKey::Ctx => {
                a.0.context_window
                    .unwrap_or(0)
                    .cmp(&b.0.context_window.unwrap_or(0))
            }
            // 序号列的排序语义 = 自然顺序（模型名，与 fetch_models 的默认序一致）：
            // 序号本身是排序结果的行号，直接按行号排会循环。
            SortKey::Idx => a
                .0
                .model
                .to_lowercase()
                .cmp(&b.0.model.to_lowercase())
                .then_with(|| a.0.provider.cmp(&b.0.provider)),
            // 启用列：false < true（升序=已启用的排后面；点表头切升降）
            SortKey::On => a.0.reported_enabled.cmp(&b.0.reported_enabled),
            // 自动路由列：参与 /auto = 已启用 且 未排除
            SortKey::Auto => {
                let auto = |m: &ModelView| match m.reported_enabled {
                    Some(false) => Some(false),
                    Some(true) => exclude.map(|list| !excluded(list, &m.provider, &m.model)),
                    None => None,
                };
                let auto_a = auto(a.0);
                let auto_b = auto(b.0);
                auto_a.cmp(&auto_b)
            }
            // 能力列：支持的能力数（工具+视觉+推理）
            SortKey::Caps => {
                let n = |m: &ModelView| {
                    u8::from(m.supports_tools)
                        + u8::from(m.supports_vision)
                        + u8::from(m.supports_reasoning)
                };
                n(a.0).cmp(&n(b.0))
            }
            SortKey::Errors => a.0.error_total.cmp(&b.0.error_total),
            SortKey::Keys => a.0.available_keys.cmp(&b.0.available_keys),
            SortKey::SuccessRate => {
                // 没数据（requests_7d == 0）排到最下面，不能当成 0% 参与排序。
                let ra = if a.0.requests_7d > 0 {
                    Some(a.0.success_rate)
                } else {
                    None
                };
                let rb = if b.0.requests_7d > 0 {
                    Some(b.0.success_rate)
                } else {
                    None
                };
                ra.unwrap_or(-1.0)
                    .partial_cmp(&rb.unwrap_or(-1.0))
                    .unwrap_or(std::cmp::Ordering::Equal)
            }
            SortKey::TokS => {
                // 没样本的排最下面（同成功率列口径：没数据 ≠ 0 速度）。
                a.0.tok_s
                    .unwrap_or(-1.0)
                    .partial_cmp(&b.0.tok_s.unwrap_or(-1.0))
                    .unwrap_or(std::cmp::Ordering::Equal)
            }
            SortKey::Score => {
                a.1.map(|e| e.score)
                    .unwrap_or(-1.0)
                    .partial_cmp(&b.1.map(|e| e.score).unwrap_or(-1.0))
                    .unwrap_or(std::cmp::Ordering::Equal)
            }
        };
        if mui.sort_asc {
            ord
        } else {
            ord.reverse()
        }
    });

    // 启用闸：/v1/models 是「放行名单」的对外投影（空 = 什么都没放行）。
    // 放行闸总数（全局）：`/v1/models` 是「放行名单」的对外投影，空 = 什么都没放行。
    // 注意这是**全局**值，不能用于统计卡 —— 统计卡的分母必须与表格同源（已过滤）。
    let gate_enabled = enabled.map(|v| v.len());

    // 【准确显示 · 勿回退】2026-11-16 起健康度改用网关 `overall_status`（见 `health_of`）。
    // 它的取值是 `available` / `partial` / `unavailable` / `disabled`：
    //   `partial` = provider 下还有 key 不可用（限流/冷却/401 停用），但至少一个可用；
    //   `unavailable` = 全部 key 不可用。
    // 统计卡必须与 `health_of` 同源，否则卡片数和表格列对不上。
    let summary=deployment_summary(models);
    // An absent initial/stale-empty sample is not a confirmed zero count.
    let unavailable_summary=models.is_empty() && (!runtime_actions_ready || loading || err.is_some());
    let count_text=|n:usize|if unavailable_summary {"—".into()}else{fmt_num(n as u64)};
    let error_text=match summary.error_known {
        _ if unavailable_summary || (summary.total>0 && summary.error_unknown==summary.total) => "—".into(),
        Some(n) if summary.error_unknown>0 => format!("{} + ?",fmt_num(n)),
        Some(n)=>fmt_num(n),
        None=>"—".into(),
    };
    let compact=ui.ctx().viewport_rect().height()<700.0;
    let n_prov: usize = {
        let mut v: Vec<&str> = rows.iter().map(|r| r.0.provider.as_str()).collect();
        v.sort_unstable();
        v.dedup();
        v.len()
    };

    // 页面滚动条也隐藏（用户 2026-11-26：模型页右侧不要任何滚动条；滚轮滚动仍可用）
    page_v(
        ui,
        egui::containers::scroll_area::ScrollBarVisibility::AlwaysHidden,
        |ui| {
        if compact {
            ui.spacing_mut().item_spacing.y=2.0;
            ui.spacing_mut().interact_size.y=22.0;
            ui.spacing_mut().button_padding.y=2.0;
        }
        let p=crate::theme::graphite::palette_for_ui(ui);
        let mut header_actions=|ui:&mut Ui| {
            if ui.button(i18n::t("刷新")).clicked() {
                action = ModelsAction::Refresh;
            }
            if ui.button(catalog_button).clicked() {
                mui.deployments_view=false;mui.detail=None;mui.auto_file_confirmation=None;
            }
            if loading {
                ui.label(RichText::new(i18n::t("加载中…")).small().color(model_ink(ui,TEXT_MUTED)));
            }
        };
        if compact {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(i18n::t("模型")).size(19.0).strong().color(p.text));
                model_muted(ui,ctl_text("网关返回的部署 · 启停与 Auto","Returned deployments · allowlist & Auto"));
                header_actions(ui);
            });
        } else {
            page_header_with(ui,i18n::t("模型"),
                i18n::t("全部提供方的模型清单：可用性、评分、密钥与错误统计（数据源 /admin/models/available）"),
                22.0,p.text,p.text_muted,header_actions);
        }
        if toggle_busy {
            ui.horizontal(|ui| {
                ui.spinner();
                model_muted(ui, i18n::t("正在确认模型放行状态…"));
            });
        }
        if gate_enabled.is_none() {
            model_muted(ui, i18n::t("尚未取得全局模型放行清单"));
        }
        if !runtime_actions_ready && !loading {
            model_muted(ui, ctl_text("运行态目录未确认或已过期，启停暂不可操作，请刷新。",
                "Runtime catalog unverified or stale. Refresh before changing allowlist status."));
        }
        ui.add_space(if compact{1.0}else{12.0});

        // ── 统计卡：`ui.columns` 等宽分栏，宽度交给 egui 算，不手算像素 ──
        // 【准确显示 · 勿回退】这里**不能**把逐行的 `available_keys` 求和。
        // 同一 provider 下每个模型行都会重复带一份该渠道的密钥数，
        // 606 个模型 × 3 把可用 key 会算出「3,037 把」这种荒谬值（实测就是这个数）。
        // 真实密钥数在「密钥」页，按 provider 去重后统计。
        // Keep the management table above the fold: a compact, wrapping summary.
        let stats = [
            (ctl_text("返回部署","Returned deployments"), count_text(summary.total), TEXT),
            (i18n::t("已启用"), count_text(summary.enabled), BLUE),
            (ctl_text("启用未知", "Allowlist unknown"), count_text(summary.unknown), TEXT_MUTED),
            (i18n::t("健康"), count_text(summary.healthy), GREEN),
            (i18n::t("待测"), count_text(summary.untested), if summary.untested>0 { AMBER } else { TEXT_MUTED }),
            (i18n::t("降级"), count_text(summary.flaky), if summary.flaky>0 { AMBER } else { TEXT_MUTED }),
            (i18n::t("异常"), count_text(summary.abnormal), if summary.abnormal>0 { RED } else { TEXT_MUTED }),
            (i18n::t("错误总数"), error_text, if summary.error_known.is_some_and(|n|n>0) { RED } else { TEXT_MUTED }),
        ];
        model_card(ui,compact, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = if compact {8.0}else{16.0};
                for (label, value, color) in stats {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(label).small().color(model_ink(ui,TEXT_MUTED)));
                        let response=ui.label(RichText::new(value).size(if compact{15.0}else{19.0}).strong().color(model_ink(ui,color)));
                        if label==i18n::t("错误总数") {
                            response.on_hover_text(ctl_text("已返回部署的错误计数；+ ? 表示部分缺失，— 表示未知或超出范围。",
                                "Returned deployment errors; + ? means partial evidence, — means unknown or out of range."));
                        }
                    });
                }
                if !runtime_actions_ready && !unavailable_summary {
                    model_muted(ui,ctl_text("上次快照，仅供参考","Retained snapshot · reference only"));
                }
            });
        });
        ui.add_space(if compact{1.0}else{12.0});

        // File state is valid only for the explicitly matched local target.
        if let Some(exclude) = exclude {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(i18n::tf("自动列写入：{}", &[&config_path_of(cfg_dir)]))
                    .size(10.5).color(model_ink(ui,TEXT_MUTED)));
                ui.label(RichText::new(i18n::tf("· 排除名单 {} 条", &[&exclude.len()]))
                    .size(10.5).color(model_ink(ui,TEXT_MUTED)));
                model_muted(ui, ctl_text("本地文件条目，待网关热加载", "Local file entry; awaiting gateway reload"));
            });
        } else {
            ui.label(RichText::new(ctl_text(
                "Auto 配置未确认：请使用 Console 启动并管理的本机 Core，匹配本地配置后刷新。",
                "Auto configuration unverified: start and manage the matching local Core with Console, then refresh.",
            )).color(model_ink(ui,AMBER))).on_hover_text(exclude_error.unwrap_or(""));
        }
        ui.add_space(if compact{1.0}else{8.0});

        if let Some((provider, model, expected_excluded)) = mui.auto_file_confirmation.clone() {
            let entry = format!("{provider}/{model}");
            let eligible = auto_actions_ready && !loading && !toggle_busy && err.is_none()
                && auto_entry_unambiguous(models, &provider, &model)
                && models.iter().any(|row| row.provider == provider && row.model == model &&
                    matches!(auto_row_state(row.reported_enabled, exclude, &provider, &model),
                        AutoRowState::ProviderExcluded | AutoRowState::Included))
                && exclude.is_some_and(|list| list.iter().any(|e| e == &entry) == expected_excluded);
            ui.label(ctl_text("确认本地文件条目修改（不是网关即时状态）", "Confirm local file entry edit (not immediate runtime state)"));
            ui.monospace(&entry);
            ui.label(ctl_text("Core 的平面名单按裸模型名或渠道/模型匹配，当前未显示或未来发现的模型也可能命中该条目。",
                "Core matches bare IDs or provider/model strings; hidden or future models can also match this entry."));
            ui.horizontal_wrapped(|ui| {
                let verb = if expected_excluded { ctl_text("确认移除此文件条目", "Confirm remove file entry") }
                    else { ctl_text("确认添加此文件条目", "Confirm add file entry") };
                if ui.add_enabled(eligible, egui::Button::new(verb)).clicked() {
                    action = ModelsAction::ToggleAuto(provider, model, expected_excluded);
                    mui.auto_file_confirmation = None;
                }
                if ui.button(ctl_text("取消", "Cancel")).clicked() { mui.auto_file_confirmation = None; }
            });
        }

        // ── 放行闸状态提示：0 个模型放行 = 网关什么都不服务，如实说明 ──
        if gate_enabled == Some(0) {
            Frame::new()
                    .fill(if crate::theme::graphite::is_graphite_ui(ui){p.card}else{Color32::from_rgb(0xFF,0xFB,0xEB)})
                    .stroke(Stroke::new(1.0,if crate::theme::graphite::is_graphite_ui(ui){p.amber}else{Color32::from_rgb(0xF5,0xD9,0x8C)}))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.label(
                            RichText::new(
                                i18n::t(
                                    "当前没有模型被放行（fail-closed）：/v1/models 为空，所有请求都会被 403。\
                                     点开任一开关即把该模型写入它所属渠道的放行名单，网关立即生效。",
                                ),
                            )
                            .size(11.5)
                            .color(if crate::theme::graphite::is_graphite_ui(ui){p.amber}else{Color32::from_rgb(0x8A,0x6D,0x1F)}),
                        );
                    });
            ui.add_space(10.0);
        }

        // ── 评分策略摘要（只读；调整入口在「策略」页，单一控制点）──
        if let Some(s) = strategy {
            let strategy_summary=|ui:&mut Ui| {
            Frame::new()
                    .fill(p.card)
                    .stroke(Stroke::new(1.0_f32, p.border))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(14))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(i18n::t("评分策略")).strong().color(p.text));
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(strategy_label(&s.strategy_effective))
                                    .size(13.0)
                                    .strong(),
                            );
                            if !s.enabled {
                                badge_color(
                                    ui,
                                    i18n::t("评分未启用"),
                                    p.secondary,p.amber,
                                );
                            }
                            if s.strategy_config != s.strategy_effective {
                                badge_color(
                                    ui,
                                    &i18n::tf("config 缺省：{}", &[&strategy_label(&s.strategy_config)]),
                                    p.secondary,
                                    p.text_muted,
                                );
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                model_muted(ui, i18n::t("调整请到「策略」页"));
                            });
                        });
                        ui.add_space(3.0);
                        let total = (s.weight_reliability + s.weight_speed
                            + s.weight_intelligence)
                            .max(1e-9);
                        model_muted(
                            ui,
                            &i18n::tf(
                                "权重 稳定 {} · 速度 {} · 智能 {} ｜ 门槛 {} ｜ 惩罚尺度 {} ｜ 评分快照 {} 条",
                                &[
                                    &pct(s.weight_reliability, total),
                                    &pct(s.weight_speed, total),
                                    &pct(s.weight_intelligence, total),
                                    &format!("{:.2}", s.min_reliability),
                                    &format!("{:.0}", s.penalty_scale),
                                    &s.entries.len(),
                                ],
                            ),
                        );
                    });
            };
            if compact { ui.collapsing(i18n::t("评分策略"),strategy_summary); }
            else { strategy_summary(ui); }
            ui.add_space(if compact{1.0}else{12.0});
        }

        // ── 筛选 + 搜索 + 提供方下拉 ──
        // 五个分段按钮都带计数，分母与表格同源（见 filter_counts）。
        let fc = filter_counts(mui, &models);
        let labels = [
            i18n::tf("全部 {}", &[&fc[0]]),
            i18n::tf("已启用 {}", &[&fc[1]]),
            i18n::tf("降级 {}", &[&fc[2]]),
            i18n::tf("异常 {}", &[&fc[3]]),
            i18n::tf("已停用 {}", &[&fc[4]]),
        ];
        let refs: Vec<&str> = labels.iter().map(|s| s.as_str()).collect();
        let count=i18n::tf("{} 个提供方 · 显示 {} / {} 条", &[&n_prov,&rows.len(),&models.len()]);
        model_card(ui,compact, |ui| model_filter_bar(ui,mui,&providers,&refs,&count,compact));
        ui.add_space(if compact{1.0}else{8.0});

        if let Some(e) = err {
            Frame::new()
                .fill(if crate::theme::graphite::is_graphite_ui(ui){p.card}else{Color32::from_rgb(0xFD,0xF0,0xEE)})
                .stroke(Stroke::new(1.0,if crate::theme::graphite::is_graphite_ui(ui){p.red}else{Color32::from_rgb(0xF0,0xC8,0xC2)}))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::symmetric(12, 6))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(i18n::tf("模型数据加载失败：{}", &[&e]))
                            .small()
                            .color(model_ink(ui,RED)),
                    );
                });
            ui.add_space(if compact{1.0}else{8.0});
        }

        if rows.is_empty() {
            crate::widgets::surface::empty_state(
                ui,
                i18n::t("没有匹配的模型"),
                i18n::t("换个关键词，或把筛选 / 提供方切回「全部」"),
            );
            return;
        }

        // ── 列：egui_extras::TableBuilder —— 列宽按内容自动量，首列吃剩余宽度 ──
        // 代码里不写死像素：Column::auto() 按内容量，Column::remainder() 吃满剩余。
        let table_lane=deployment_table_lane(ui);
        ui.set_width(table_lane);
        let wide_columns=deployment_wide_columns(table_lane);
        let has_ctx = wide_columns && rows.iter().any(|r| r.0.context_window.unwrap_or(0)>0);
        let has_caps = wide_columns && rows.iter()
            .any(|r|r.0.supports_tools||r.0.supports_vision||r.0.supports_reasoning);
        // Keep the default score column available even with no ranking sample;
        // missing scores stay a passive dash and sort last.
        let has_score=true;

        // 每项 (标签, 排序键, 是否可排序)
        // 用户 2026-11-26 要求：每一列都可排序（升/降），不再有纯展示列。
        let mut cols: Vec<(&'static str, Option<SortKey>, bool)> = vec![
            // 序号列：按当前筛选/排序后的行序动态编号；排序语义 = 自然顺序（模型名）
            (i18n::t("序号"), Some(SortKey::Idx), true),
            // 启用列：真实开关（POST /admin/providers/{p}/models/{m}/toggle）；按启停排序
            (i18n::t("启用"), Some(SortKey::On), true),
            // 自动路由列：减法开关，写 config.yaml 的 adaptive_routing.exclude_models；按参与 /auto 排序
            (i18n::t("自动"), Some(SortKey::Auto), true),
            (i18n::t("模型"), Some(SortKey::Model), true),
            (i18n::t("提供方"), Some(SortKey::Provider), true),
            (i18n::t("健康"), Some(SortKey::Status), true),
        ];
        if has_ctx {
            cols.push((i18n::t("上下文"), Some(SortKey::Ctx), true));
        }
        if has_caps {
            // 能力列：按支持的能力数排序（工具+视觉+推理）
            cols.push((i18n::t("能力"), Some(SortKey::Caps), true));
        }
        if has_score {
            cols.push((i18n::t("综合分"), Some(SortKey::Score), true));
        }
        // 成功率列：近 7 天请求级成功率（`total_success / total_requests`）。
        // 和「综合分」是两回事 —— 综合分是 0–1 的加权评分（含 speed/headroom），
        // 成功率是纯请求成败比。用户 2026-11-12 要求「A+B」时加的 A 列。
        cols.push((i18n::t("成功率"), Some(SortKey::SuccessRate), true));
        // 生成速度列：tok/s，来自 /admin/models/families 的 generation_tokens_per_second。
        // 样本 <5 时淡显，None 显示「—」。
        if wide_columns {
            cols.push((i18n::t("tok/s"), Some(SortKey::TokS), true));
            cols.push((i18n::t("错误码"), Some(SortKey::Errors), true));
        }
        cols.push((i18n::t("密钥"), Some(SortKey::Keys), true));

        let keys: Vec<Option<SortKey>> = cols.iter().map(|c| c.1).collect();
        let sort_idx = keys.iter().position(|k| *k == Some(mui.sort));
        let sort_asc = mui.sort_asc;
        let header_h = if compact {24.0} else {ui.spacing().interact_size.y + 8.0};

        // Claim the real content lane and assign every initial column width.
        // Measure labels and provider text, preserve user resizing, and put
        // the model name in the spare space instead of the last Key column.
        // Keep both columns and their sort entries even when every cell
        // is a passive dash. Reclaim only unused action/value width, never
        // the space for a known exclusion, ambiguous label or actual action.
        let auto_dash_only=rows.iter().all(|(m,_)| matches!(
            auto_row_state(m.reported_enabled,exclude,&m.provider,&m.model),
            AutoRowState::Disabled|AutoRowState::Unknown));
        let score_dash_only=rows.iter().all(|(_,sc)|sc.is_none());
        let measured_widths=deployment_column_widths(ui,&cols,&rows,table_lane,wide_columns,
            auto_dash_only,score_dash_only);
        let cols_w=measured_widths.iter().map(|&w|Column::initial(w)).collect::<Vec<_>>();

        // 表格高度吃满页面剩余空间，滚动条由 TableBuilder 自己提供（不放 f32::INFINITY，
        // 否则表格不滚动、页面滚动条又已隐藏 → 整页没有滚动条）。
        // 用户 2026-11-26 要求：模型页隐藏表格滚动条（滚轮滚动仍可用）。
        let visible_bottom=ui.clip_rect().intersect(ui.ctx().content_rect()).bottom();
        let max_h=(visible_bottom-ui.cursor().top()-header_h-8.0).max(90.0);
        // Recompute measured widths when evidence changes so a previously
        // narrow passive column cannot clip an action after refresh.
        let table_id=format!("models_table_full_lane_v2_{}_{}",auto_dash_only,score_dash_only);
        let table = crate::widgets::data_table_v(
            ui,
            &table_id,
            &cols_w,
            max_h,
            egui::containers::scroll_area::ScrollBarVisibility::AlwaysHidden,
        )
        .sense(Sense::click());

        let mut sort_clicked: Option<SortKey> = None;
        let table = table.header(header_h, |mut header| {
            for (i, (label, key, sortable)) in cols.iter().enumerate() {
                let arrow = match sort_idx {
                    Some(s) if s == i => {
                        if sort_asc {
                            " ↑"
                        } else {
                            " ↓"
                        }
                    }
                    _ => "",
                };
                let text = RichText::new(format!("{label}{arrow}")).size(11.5).color(if sort_idx==Some(i){p.text}else{p.text_muted});
                let (_, resp) = header.col(|ui| {
                    let r = ui.max_rect();
                    ui.painter()
                        .hline(r.x_range(), r.bottom() - 0.5, Stroke::new(1.0_f32, p.border));
                    ui.label(text);
                });
                if *sortable && resp.clicked() {
                    sort_clicked = *key;
                }
            }
        });

        table.body(|body| {
            body.rows(if compact{24.0}else{ROW_H}, rows.len(), |mut row| {
                let i = row.index();
                let (m, sc) = rows[i];
                for k in keys.iter() {
                    row.col(|ui| match k {
                        Some(SortKey::Idx) => {
                            // 动态序号：跟随当前筛选 + 排序后的行号（1 起）
                            ui.label(
                                RichText::new(format!("{}", i + 1))
                                    .size(11.0)
                                    .color(model_ink(ui,TEXT_MUTED)),
                            );
                        }
                        Some(SortKey::On) => {
                            // 真实开关：写 /admin/providers/{p}/models/{m}/toggle
                            // 开关状态 = 该渠道放行名单里有没有这个模型（m.enabled 由
                            // /admin/models/available 按 provider_gates 计算，渠道级精确）。
                            let state = runtime_toggle_state(models, &m.provider, &m.model);
                            if let Some(on) = runtime_model_toggle(ui, state,
                                runtime_actions_ready && !toggle_busy && !loading && err.is_none()) {
                                action = ModelsAction::Toggle(m.provider.clone(), m.model.clone(), on);
                            }
                        }
                        Some(SortKey::Auto) => {
                            // 自动路由开关：开 = 参与 /auto；关 = 写进 exclude_models。
                            // 语义是「启用 且 未排除」：模型没被放行时它根本进不了
                            // 候选池，所以画成「——」而不是一个灰色开关 —— 灰开关会让
                            // 用户以为「点了没反应」，用户就是这么报的。
                            // 未放行的模型不写 exclude_models（写进去也没意义）。
                            let on_now = match auto_row_state(m.reported_enabled, exclude, &m.provider, &m.model) {
                                AutoRowState::Disabled => {
                                    ui.add(Label::new(RichText::new("——").size(11.0).color(model_ink(ui,TEXT_MUTED))).truncate())
                                        .on_hover_text(i18n::t("该模型未放行，不在 /auto 候选池里 —— 先在「启用」列打开"));
                                    return;
                                }
                                AutoRowState::Unknown => {
                                    ui.label(RichText::new("—").color(model_ink(ui,TEXT_MUTED)))
                                        .on_hover_text(ctl_text("模型启用状态或 Auto 配置未确认", "Model allowlist state or Auto configuration unverified"));
                                    return;
                                }
                                AutoRowState::GlobalExcluded => {
                                    ui.label(RichText::new(ctl_text("全局排除", "Global exclusion")).color(model_ink(ui,AMBER)))
                                        .on_hover_text(ctl_text(
                                            "裸模型名排除适用于所有渠道，不能从单个渠道开关恢复。",
                                            "A bare model exclusion applies to every provider; a row cannot restore it.",
                                        ));
                                    return;
                                }
                                AutoRowState::ProviderExcluded => false,
                                AutoRowState::Included => true,
                            };
                            if !auto_actions_ready || !auto_entry_unambiguous(models, &m.provider, &m.model) {
                                ui.label(RichText::new(ctl_text("待核实", "Unverified")).color(model_ink(ui,TEXT_MUTED)))
                                    .on_hover_text(ctl_text("完整目录未确认、过期或条目存在歧义，请刷新；歧义条目不可修改。",
                                        "Catalog unverified, stale, or ambiguous. Refresh; ambiguous entries cannot be edited."));
                                return;
                            }
                            let caption = if on_now { ctl_text("未排除", "Included entry") }
                                else { ctl_text("已排除", "Excluded entry") };
                            if ui.add_enabled(!toggle_busy && !loading && err.is_none(), egui::Button::new(caption))
                                .on_hover_text(ctl_text("选择精确本地文件条目，确认后修改。", "Select exact local file entry; edit only after confirmation.")).clicked()
                            {
                                mui.auto_file_confirmation = Some((m.provider.clone(), m.model.clone(), !on_now));
                            }
                        }
                        Some(SortKey::Model) => {
                            ui.add(
                                Label::new(RichText::new(&m.model).size(12.5).color(model_ink(ui,TEXT)))
                                    .truncate(),
                            ).on_hover_text(&m.model);
                        }
                        Some(SortKey::Provider) => {
                            if wide_columns {crate::widgets::surface::badge(ui,&m.provider,crate::widgets::surface::Tone::Neutral);} else {
                                ui.add(Label::new(RichText::new(&m.provider).small().color(model_ink(ui,TEXT_MUTED))).truncate())
                                    .on_hover_text(&m.provider);
                            }
                        },
                        Some(SortKey::Status) => {
                            // 健康列读网关 `overall_status`（2026-11-16 起，
                            // 见 `health_of`）。7 天成功率只作为「成功率」列展示。
                            let (t, c) = health_status(m);
                            ui.label(RichText::new(t).size(11.5).color(model_ink(ui,c)));
                        }
                        Some(SortKey::Ctx) => model_muted(ui, &fmt_tokens(m.context_window)),
                        Some(SortKey::Caps) => {
                            ui.horizontal(|ui| {
                                cap(ui, i18n::t("工具"), m.supports_tools);
                                cap(ui, i18n::t("视觉"), m.supports_vision);
                                cap(ui, i18n::t("推理"), m.supports_reasoning);
                            });
                        }
                        Some(SortKey::Score) => match sc {
                            Some(e) => {
                                model_status_text(ui, &format!("{:.3}", e.score), score_color(e.score))
                            }
                            None => model_muted(ui, "—"),
                        },
                        Some(SortKey::SuccessRate) => {
                            // 没请求过 → 「—」，不能显示 0.0%（没数据 ≠ 全失败）。
                            if m.requests_7d == 0 {
                                model_muted(ui, "—");
                            } else {
                                let pct = m.success_rate * 100.0;
                                let color = if pct >= 99.0 {
                                    GREEN
                                } else if pct >= 90.0 {
                                    AMBER
                                } else {
                                    RED
                                };
                                model_status_text(
                                    ui,
                                    &format!("{:.1}%  ({})", pct, m.requests_7d),
                                    color,
                                );
                            }
                        }
                        Some(SortKey::Errors) => {
                            if m.reported_error_total.is_none() {
                                model_muted(ui, "—");
                            } else if m.error_detail.is_empty() {
                                model_muted(ui,"0");
                            } else {
                                let txt = m
                                    .error_detail
                                    .iter()
                                    .take(3)
                                    .map(|(code, n)| format!("{code}×{n}"))
                                    .collect::<Vec<_>>()
                                    .join("  ");
                                ui.label(RichText::new(txt).size(11.5).color(model_ink(ui,TEXT_MUTED)));
                            }
                        }
                        Some(SortKey::TokS) => {
                            // 生成速度 tok/s：真实请求累计（completion_tokens×1000/total_latency_ms）。
                            // 样本 <5 视为统计未成熟 → 淡显；无样本显示「—」（没数据 ≠ 慢）。
                            match m.tok_s {
                                None => model_muted(ui, "—"),
                                Some(t) => {
                                    let immature =
                                        m.perf_samples.map(|n| n < 5).unwrap_or(true);
                                    let label = if t >= 100.0 {
                                        format!("{:.0}", t)
                                    } else {
                                        format!("{t:.1}")
                                    };
                                    ui.label(
                                        RichText::new(label)
                                            .size(11.5)
                                            .color(model_ink(ui,if immature { TEXT_MUTED } else { TEXT })),
                                    )
                                    .on_hover_text(i18n::tf(
                                        "生成速度 {} tok/s（{} 个样本{}）",
                                        &[
                                            &format!("{:.1}", t),
                                            &m.perf_samples.unwrap_or(0).to_string(),
                                            &if immature { "，样本少仅供参考" } else { "" },
                                        ],
                                    ));
                                }
                            }
                        }
                        Some(SortKey::Keys) => {
                            ui.label(
                                RichText::new(format!("{}/{}", m.available_keys, m.supported_keys))
                                    .size(11.5)
                                    .color(model_ink(ui,if m.available_keys>0{TEXT}else{TEXT_MUTED})),
                            );
                        }
                        None => {}
                    });
                }
                if row.response().clicked() {
                    mui.detail = Some((m.clone(), sc.cloned()));
                }
            });
        });

        if let Some(k) = sort_clicked {
            mui.toggle_sort(k);
        }
    });

    // 详情弹窗
    if let Some((m, sc)) = mui.detail.clone() {
        if show_detail(ui, &m, sc.as_ref()) {
            mui.detail = None;
        }
    }
    action
}

fn cap(ui: &mut Ui, label: &str, on: bool) {
    let (fg, bg) = if on {
        (GREEN, Color32::from_rgb(0xEC, 0xF8, 0xF0))
    } else {
        (GRAY, SECONDARY)
    };
    let p=crate::theme::graphite::palette_for_ui(ui);
    let dark=crate::theme::graphite::is_graphite_ui(ui);
    let ink=model_ink(ui,fg);
    badge_color(ui,label,if dark{p.secondary}else{bg},ink);
}

fn model_status(s: &str) -> (&'static str, Color32) {
    match s {
        "available" => (i18n::t("已放行"), GREEN),
        "degraded" => (i18n::t("降级"), AMBER),
        "unavailable" => (i18n::t("不可用"), RED),
        "disabled" => (i18n::t("已停用"), GRAY),
        _ => (i18n::t("未知"), GRAY),
    }
}

/// 模型健康度。**判断必须用枚举，禁止比较翻译后的字符串** ——
/// 英文模式下 `i18n::t("正常")` 返回 `"Healthy"`，`== "正常"` 会永远为假，
/// 筛选计数与统计会静默错位。显示文案只走 `health_label()`。
///
/// 【2026-11-16 更正】上面旧注释说「`overall_status` 只有 `disabled` / `available`
/// 两值」是**错的** —— 网关 `compute_overall_status()`（src/api/admin/mod.rs:70）
/// 实际返回四个值：`disabled` / `available` / `partial` / `unavailable`。
/// 其中 `partial` = `available_keys < supported_keys`，`unavailable` = `available_keys == 0`。
/// 它由 watcher 的 `available_keys` 刷新驱动，所以**能自动恢复**，这正是用户要的。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Health {
    Disabled,
    Unknown,
    Untested,
    Normal,
    Flaky,
    Abnormal,
}

/// 【2026-11-16 用户指示 · 勿改回】
/// 健康状态改为「网关当前状态」，不再用 7 天累计成功率。
///
/// 为什么：`overall_status` 由 `/admin/models/available` 实时算
/// （`available_keys` / `supported_keys`），而 `available_keys` 是 watcher
/// 每 `watcher.interval_seconds`（config.yaml 默认 600s）刷新一次 —— 所以
/// key 恢复后状态**自动跟着恢复**，不需要人工干预。
///
/// 旧实现用「7 天累计成功率」当健康度：一次失败要在 7 天后才滚出窗口，
/// 而且 11 个模型自 11-14 起就再没被调用过，成功率被冻在旧值 —— 恒显示「异常」，
/// 用户看到的和真实状态对不上。详见 2026-11-16_控制台异常与key恢复不一致核实.md。
///
/// 7 天成功率仍保留（`success_rate` / `requests_7d`），作为「历史质量」展示，
/// 不参与健康判定。
///
/// 401 失效的 key 由网关侧处理（`unavailable` 自动禁用），控制台不额外处理；
/// 用户明确「等后期更新 key」。
fn health_of(m: &ModelView) -> Health {
    match m.reported_enabled {
        None => return Health::Unknown,
        Some(false) => return Health::Disabled,
        Some(true) => {}
    }
    match m.overall_status.as_str() {
        "unavailable" => Health::Abnormal,
        "partial" => Health::Flaky,
        "available" => Health::Normal,
        // 未知取值（网关以后新增）按「待测」处理，不误报成异常。
        _ => Health::Untested,
    }
}

fn health_label(h: Health) -> &'static str {
    match h {
        Health::Disabled => i18n::t("已停用"),
        Health::Unknown => i18n::t("未知"),
        Health::Untested => i18n::t("待测"),
        Health::Normal => i18n::t("正常"),
        Health::Flaky => i18n::t("降级"),
        Health::Abnormal => i18n::t("异常"),
    }
}

fn health_color(h: Health) -> Color32 {
    match h {
        Health::Disabled | Health::Untested | Health::Unknown => GRAY,
        Health::Normal => GREEN,
        Health::Flaky => AMBER,
        Health::Abnormal => RED,
    }
}

fn health_status(m: &ModelView) -> (&'static str, Color32) {
    let h = health_of(m);
    (health_label(h), health_color(h))
}

/// 健康列的排序档位（与 `health_of` 一一对应，顺序从差到好）。
/// 必须与 `health_of` 共用同一套判定，否则排序和显示会错位。
fn health_rank(m: &ModelView) -> u8 {
    match health_of(m) {
        Health::Disabled => 0,
        Health::Unknown => 1,
        Health::Untested => 1,
        Health::Abnormal => 2,
        Health::Flaky => 3,
        Health::Normal => 4,
    }
}

/// 模型详情弹窗；返回 true 表示已关闭
fn show_detail(ui: &mut Ui, m: &ModelView, sc: Option<&StrategyEntryView>) -> bool {
    let ctx = ui.ctx().clone();
    let mut close = false;
    let p=crate::theme::graphite::palette(ui.ctx());
    let resp = egui::Modal::new(egui::Id::new("dlg_model"))
        .frame(Frame::new().fill(p.card).stroke(Stroke::new(1.0,p.border)).corner_radius(10.0).inner_margin(18.0))
        .show(&ctx, |ui| crate::theme::graphite::scope(ui,|ui| {
            ui.set_width((ctx.viewport_rect().width() - 56.0).clamp(300.0, 480.0));
            ui.horizontal(|ui| {
                ui.label(RichText::new(i18n::t("模型详情")).size(16.0).strong());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button(i18n::t("关闭")).clicked() {
                        close = true;
                    }
                });
            });
            ui.add_space(6.0);
            egui::ScrollArea::vertical().id_salt("model-detail-body")
                .max_height((ctx.viewport_rect().height()-150.0).max(96.0))
                .auto_shrink([false,true]).show(ui,|ui| {
            ui.add(Label::new(RichText::new(&m.model).size(13.5).strong()).truncate()).on_hover_text(&m.model);
            ui.add_space(6.0);

            model_kv(ui, i18n::t("提供方"), &m.provider);
            // 放行与健康分开显示：放行是开关，健康是真实成功率。
            // 旧实现直接把 `overall_status` / `provider_status` 的英文枚举值打出来
            // （`available / healthy`），用户看不懂，而且「放行」被误读成「健康」。
            model_kv(
                ui,
                i18n::t("放行"),
                &i18n::tf("{}（渠道 {}）", &[&model_status(m.overall_status.as_str()).0, &provider_status_label(&m.provider_status)]),
            );
            let (hs, _) = health_status(m);
            model_kv(
                ui,
                i18n::t("健康"),
                &if m.requests_7d == 0 {
                    i18n::tf("{}（近 7 天无请求）", &[&hs])
                } else {
                    i18n::tf(
                        "{}（近 7 天 {} 次，成功 {}%）",
                        &[&hs, &m.requests_7d, &format!("{:.1}", m.success_rate * 100.0)],
                    )
                },
            );
            model_kv(ui, i18n::t("上下文"), &fmt_tokens(m.context_window));
            model_kv(
                ui,
                i18n::t("可用密钥"),
                &format!("{}/{}", m.available_keys, m.supported_keys),
            );
            model_kv(ui, i18n::t("错误次数"), &m.reported_error_total.map(fmt_num).unwrap_or_else(||"—".into()));
            model_kv(ui, i18n::t("tok/s"), &m.tok_s.map(|t| {
                if let Some(samples)=m.perf_samples {format!("{t:.1} ({samples})")}else{format!("{t:.1}")}
            }).unwrap_or_else(||"—".into()));
            model_kv(
                ui,
                i18n::t("错误码"),
                &if m.error_detail.is_empty() {
                    "—".to_string()
                } else {
                    m.error_detail
                        .iter()
                        .map(|(c, n)| format!("{c}×{n}"))
                        .collect::<Vec<_>>()
                        .join("  ")
                },
            );
            model_kv(ui, i18n::t("启用"), match m.reported_enabled { Some(true) => i18n::t("是"), Some(false) => i18n::t("否"), None => "—" });
            model_kv(
                ui,
                i18n::t("能力"),
                &[
                    (i18n::t("工具"), m.supports_tools),
                    (i18n::t("视觉"), m.supports_vision),
                    (i18n::t("推理"), m.supports_reasoning),
                ]
                .iter()
                .filter(|(_, on)| *on)
                .map(|(n, _)| *n)
                .collect::<Vec<_>>()
                .join(" · "),
            );
            if !m.health_check_model.is_empty() {
                ui.add_space(4.0);
                model_kv(ui, i18n::t("健康检查"), &m.health_check_model);
            }

            // 评分：来自 /admin/routing/strategy，按 (provider, model) 左连接
            ui.add_space(6.0);
            ui.separator();
            ui.add_space(4.0);
            match sc {
                Some(e) => {
                    model_kv(ui, i18n::t("综合分"), &format!("{:.3}", e.score));
                    model_kv(ui, i18n::t("可靠"), &format!("{:.0}%", e.reliability * 100.0));
                    model_kv(ui, i18n::t("速度"), &format!("{:.0}%", e.speed * 100.0));
                    model_kv(ui, i18n::t("智能"), &format!("{:.0}%", e.intelligence * 100.0));
                    model_kv(ui, i18n::t("配额余量"), &format!("{:.0}%", e.headroom * 100.0));
                    model_kv(ui, i18n::t("错误惩罚"), &format!("{:.0}%", e.penalty * 100.0));
                }
                None => model_kv(ui, i18n::t("评分"), i18n::t("—（该渠道尚未进入评分快照）")),
            }

                });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button(i18n::t("复制模型名")).clicked() {
                    ctx.copy_text(m.model.clone());
                }
            });
        }));
    resp.should_close() || close
}

#[cfg(test)]
mod auto_file_row_tests {
    use super::*;

    #[test]
    fn flat_entry_requires_unique_current_catalog_match() {
        let row = |p: &str, m: &str| ModelView { provider:p.into(), model:m.into(), ..Default::default() };
        let match_row = row("p", "vendor/m");
        assert!(auto_entry_unambiguous(&[match_row.clone(), row("q","vendor/m")], "p", "vendor/m"));
        assert!(!auto_entry_unambiguous(&[match_row.clone(), row("q","p/vendor/m")], "p", "vendor/m"));
        assert!(!auto_entry_unambiguous(&[match_row.clone(), row("p/vendor","m")], "p", "vendor/m"));
        assert!(!auto_entry_unambiguous(&[match_row.clone(), match_row], "p", "vendor/m"));
        assert!(!auto_entry_unambiguous(&[], "p", "vendor/m"));
    }

    #[test]
    fn deployment_table_paints_readable_model_and_far_right_key_lane() {
        use crate::ui::dashboard_page::compact_layout_test_support as layout;
        let models=(0..16).map(|i|ModelView {
            model:format!("fixture-vendor/model-{i:02}"),provider:"fixture-provider".into(),
            reported_enabled:Some(i<12),enabled:i<12,
            overall_status:if i<12{"available"}else{"disabled"}.into(),
            available_keys:4,supported_keys:7,context_window:Some(32000),supports_tools:true,
            ..Default::default()
        }).collect::<Vec<_>>();
        let enabled=models.iter().take(12).map(|m|m.model.clone()).collect::<Vec<_>>();
        for dark in [false,true] {
            for (width,height) in [(900.0,560.0),(1600.0,1000.0)] {
                let ctx=egui::Context::default();
                crate::theme::apply_light(&ctx);
                crate::theme::set_graphite(&ctx,dark);
                let mut mui=ModelsUi::default();
                let mut render=||ctx.run_ui(egui::RawInput {
                    screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(width,height))),
                    ..Default::default()
                },|ui| {
                    let _=show(ui,&models,Some(&enabled),None,None,false,false,None,false,false,None,"",&mut mui);
                });
                let _=render();
                let frame=render();
                let name=layout::text(&frame.shapes,"fixture-vendor/model-00");
                let key=layout::text(&frame.shapes,"4/7");
                let key_header=layout::text(&frame.shapes,i18n::t("密钥"));
                assert!(name.width()>100.0,"model truncated to unreadable width");
                assert!(key_header.left()>width*0.83 && key.left()>width*0.83,
                    "Key column stops well before viewport: {key_header:?} {key:?} / {width}");
                assert!(key.right()<width && name.right()<key.left(),"table column geometry exceeds lane");
                assert!((key.center().y-name.center().y).abs()<16.0,"expected same visible row");
            }
        }
    }

    // Inspect only fully visible, non-elided actual text. Virtualized rows
    // can have paint shapes outside the clip; they do not count as accessible.
    fn deployment_visible_text(shapes:&[egui::epaint::ClippedShape],label:&str)->Option<egui::Rect> {
        fn find(shape:&egui::Shape,clip:egui::Rect,label:&str)->Option<egui::Rect> {
            match shape {
                egui::Shape::Text(t) if t.galley.text()==label && !t.galley.elided => {
                    let r=t.galley.rect.translate(t.pos.to_vec2());
                    clip.expand(0.5).contains_rect(r).then_some(r)
                }
                egui::Shape::Vec(ss)=>ss.iter().find_map(|s|find(s,clip,label)),
                _=>None,
            }
        }
        shapes.iter().find_map(|s|find(&s.shape,s.clip_rect,label))
    }

    #[test]
    fn deployment_compact_density_and_terminal_row_use_real_paint_and_wheel() {
        use egui::{Event,Modifiers,MouseWheelUnit,Pos2,Rect,TouchPhase,Vec2};
        // Same counts as the native enabled-default fixture: 48 explicit
        // enabled, 581 disabled, 49 unknown (not assumed disabled).
        let models=(0..678).map(|i|ModelView {
            model:format!("fixture/model-{i:03}"),provider:format!("fixture-channel-{:02}",i%4),
            reported_enabled:if i<48{Some(true)}else if i<629{Some(false)}else{None},
            enabled:i<48,overall_status:if i<48{"available"}else{"disabled"}.into(),
            available_keys:2,supported_keys:3,context_window:Some(131072),supports_tools:true,
            ..Default::default()
        }).collect::<Vec<_>>();
        let enabled=models.iter().take(48).map(|m|m.model.clone()).collect::<Vec<_>>();
        fn complete_switches(shape:&egui::Shape,clip:egui::Rect)->usize {
            match shape {
                egui::Shape::Rect(r) if (r.rect.width()-34.0).abs()<0.1
                    && (r.rect.height()-20.0).abs()<0.1
                    && r.fill==GREEN && clip.expand(0.5).contains_rect(r.rect)=>1,
                egui::Shape::Vec(ss)=>ss.iter().map(|s|complete_switches(s,clip)).sum(),
                _=>0,
            }
        }
        for dark in [false,true] {
            for (width,height) in [(900.0,560.0),(1600.0,1000.0)] {
                let ctx=egui::Context::default();
                crate::theme::apply_light(&ctx);
                crate::theme::set_graphite(&ctx,dark);
                let mut mui=ModelsUi::default();
                let render=|mui:&mut ModelsUi,events:Vec<Event>|ctx.run_ui(egui::RawInput {
                    screen_rect:Some(Rect::from_min_size(Pos2::ZERO,Vec2::new(width,height))),
                    events,..Default::default()
                },|ui| {
                    // Exact native fixture chrome: top nav + tab + synthetic
                    // banner (104px); bottom status strip (28px).
                    egui::Panel::top("model-nav").exact_size(104.0).show_inside(ui,|_|{});
                    egui::Panel::bottom("model-footer").exact_size(28.0).show_inside(ui,|_|{});
                    let _=show(ui,&models,Some(&enabled),None,None,false,true,None,false,false,None,"",mui);
                });
                let _=render(&mut mui,vec![]);
                let initial=render(&mut mui,vec![]);
                let visible=|frame:&egui::FullOutput,id:&str|deployment_visible_text(&frame.shapes,id);
                let name=visible(&initial,"fixture/model-000").expect("first row missing");
                let second=visible(&initial,"fixture/model-001").expect("second row missing");
                let header=visible(&initial,i18n::t("模型")).expect("model heading missing");
                let key_header=visible(&initial,i18n::t("密钥")).expect("key header missing");
                let names=(0..48).filter(|i|visible(&initial,&format!("fixture/model-{i:03}")).is_some()).count();
                let switches=initial.shapes.iter().map(|s|complete_switches(&s.shape,s.clip_rect)).sum::<usize>();
                // F59.1 native narrow had only 5 complete rows. Count the
                // actual intact 34x20 switch track in addition to its name;
                // a clipped partial next row cannot inflate row density.
                let full=names.min(switches);
                assert!(full>=if width<1000.0{8}else{12},"only {full} complete model rows at {width}x{height}; {names} names / {switches} controls");
                if width<1000.0 {
                    let pitch=second.center().y-name.center().y;
                    assert!((24.0..=28.0).contains(&pitch),"unsafe or oversized row pitch {pitch}");
                }
                assert!(key_header.left()>width*0.83 && key_header.right()<width);
                assert!(name.right()<key_header.left());
                assert!(visible(&initial,"fixture/model-047").is_none(),"fixture must actually require scrolling");
                let wheel=|phase,delta|Event::MouseWheel{
                    unit:MouseWheelUnit::Point,delta,phase,modifiers:Modifiers::NONE
                };
                let _=render(&mut mui,vec![Event::PointerMoved(name.center())]);
                let _=render(&mut mui,vec![wheel(TouchPhase::Start,Vec2::ZERO),
                    wheel(TouchPhase::Move,Vec2::new(0.0,-3000.0))]);
                let _=render(&mut mui,vec![wheel(TouchPhase::End,Vec2::ZERO)]);
                for _ in 0..12 {let _=render(&mut mui,vec![]);}
                let end=render(&mut mui,vec![]);
                let last=visible(&end,"fixture/model-047").expect("last model unreachable by real wheel");
                assert!(last.bottom()<height-28.0 && last.top()>key_header.bottom());
                assert_eq!(visible(&end,i18n::t("模型")),Some(header),"page heading moved with internal table");
                assert_eq!(visible(&end,i18n::t("密钥")),Some(key_header),"sticky column header moved");
                assert_eq!(mui.filter,1,"scroll changed enabled-only selection");
            }
        }
    }

    #[test]
    fn deployment_known_auto_score_remain_visible_after_passive_only_frame() {
        let model=ModelView{
            model:"fixture/actionable-model".into(),provider:"fixture-provider".into(),
            reported_enabled:Some(true),enabled:true,overall_status:"available".into(),
            available_keys:2,supported_keys:3,..Default::default()
        };
        let enabled=vec![model.model.clone()];
        let strategy=StrategyView{enabled:true,entries:vec![StrategyEntryView{
            provider:model.provider.clone(),model:model.model.clone(),score:0.987,..Default::default()
        }],..Default::default()};
        let empty:Vec<String>=Vec::new();
        for dark in [false,true] {
            for (width,height) in [(900.0,560.0),(1600.0,1000.0)] {
                let ctx=egui::Context::default();
                crate::theme::apply_light(&ctx);
                crate::theme::set_graphite(&ctx,dark);
                let mut mui=ModelsUi::default();
                let render=|mui:&mut ModelsUi,known:bool|ctx.run_ui(egui::RawInput {
                    screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(width,height))),
                    ..Default::default()
                },|ui| {
                    let _=show(ui,std::slice::from_ref(&model),Some(&enabled),
                        known.then_some(empty.as_slice()),None,known,true,known.then_some(&strategy),false,false,None,"",mui);
                });
                let _=render(&mut mui,false);
                let passive=render(&mut mui,false);
                assert!(deployment_visible_text(&passive.shapes,i18n::t("自动")).is_some());
                assert!(deployment_visible_text(&passive.shapes,&format!("{} ↓",i18n::t("综合分"))).is_some());
                assert!(deployment_visible_text(&passive.shapes,"—").is_some());
                assert!(deployment_visible_text(&passive.shapes,ctl_text("未排除","Included entry")).is_none());
                let _=render(&mut mui,true);
                let known=render(&mut mui,true);
                assert!(deployment_visible_text(&known.shapes,ctl_text("未排除","Included entry")).is_some(),
                    "refreshed Auto action must fit after passive column");
                assert!(deployment_visible_text(&known.shapes,"0.987").is_some(),
                    "known score must fit after passive column");
                assert!(deployment_visible_text(&known.shapes,"fixture/actionable-model").is_some());
            }
        }
    }

    #[test]
    fn deployment_default_paints_own_theme_and_filter_text_does_not_overlap() {
        use crate::ui::dashboard_page::compact_layout_test_support as layout;
        let rows=(0..12).map(|i| ModelView {
            provider:"sample".into(),model:format!("sample-model-{i:02}"),
            reported_enabled:Some(i<6),enabled:i<6,
            overall_status:if i<6{"available"}else{"disabled"}.into(),
            ..Default::default()
        }).collect::<Vec<_>>();
        let enabled=rows.iter().take(6).map(|m|m.model.clone()).collect::<Vec<_>>();
        for dark in [false,true] {
            for (width,height) in [(900.0,560.0),(1600.0,1000.0)] {
                let ctx=egui::Context::default();
                crate::theme::apply_light(&ctx);
                crate::theme::set_graphite(&ctx,dark);
                let mut mui=ModelsUi::default();
                let mut render=||ctx.run_ui(egui::RawInput {
                    screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(width,height))),
                    ..Default::default()
                },|ui| {
                    let _=show(ui,&rows,Some(&enabled),None,None,false,false,None,false,false,None,"",&mut mui);
                });
                let _=render();
                let frame=render();
                let count=i18n::tf("{} 个提供方 · 显示 {} / {} 条",&[&1usize,&6usize,&12usize]);
                let labels=[i18n::tf("全部 {}",&[&12usize]),i18n::tf("已启用 {}",&[&6usize]),
                    i18n::tf("降级 {}",&[&0usize]),i18n::tf("异常 {}",&[&0usize]),i18n::tf("已停用 {}",&[&6usize])];
                // Inspect actual shapes produced by the default production page.
                let panel=layout::card(&frame.shapes,&count,dark);
                let count_bounds=layout::text(&frame.shapes,&count);
                let rects=labels.iter().map(|label|layout::text_in(&frame.shapes,label,Some(panel))).collect::<Vec<_>>();
                for (i,rect) in rects.iter().enumerate() {
                    layout::in_card(panel,*rect);
                    assert!(!count_bounds.intersects(*rect),"count/filter labels overlap at {width}x{height}: {count_bounds:?} vs {rect:?}");
                    assert!(count_bounds.bottom()<=rect.top()+1.0,"count must precede segment lane: {count_bounds:?} vs {rect:?}");
                    for previous in &rects[..i] { assert!(!rect.intersects(*previous),"filter labels overlap"); }
                }
                let summary_label=ctl_text("返回部署","Returned deployments");
                let _=layout::card(&frame.shapes,summary_label,dark);
            }
        }
    }

    #[test]
    fn models_default_to_explicitly_enabled_deployments_catalog_remains_complete() {
        let row = |id: &str, enabled: Option<bool>| ModelView {
            model: id.into(), provider: "provider".into(),
            reported_enabled: enabled, enabled: enabled == Some(true),
            ..Default::default()
        };
        let rows = [
            row("enabled-model", Some(true)),
            row("disabled-model", Some(false)),
            row("unknown-model", None),
        ];
        let mut ui = ModelsUi::default();
        assert!(ui.deployments_view, "default must be deployment workbench");
        assert_eq!(rows.iter().filter(|m| ui.matches(m)).count(), 1);
        assert!(ui.matches(&rows[0]));
        assert!(!ui.matches(&rows[1]) && !ui.matches(&rows[2]));
        assert_eq!(model_catalog(&rows, "", false).len(), 3, "catalog must not inherit enabled filter");
        ui.filter = 0;
        assert_eq!(rows.iter().filter(|m| ui.matches(m)).count(), 3);
    }

    #[test]
    fn deployment_summary_keeps_unknown_outside_enabled_filter_and_partial_errors() {
        let rows=[
            ModelView{reported_enabled:Some(true),overall_status:"available".into(),reported_error_total:Some(7),..Default::default()},
            ModelView{reported_enabled:Some(false),reported_error_total:Some(0),..Default::default()},
            ModelView{reported_enabled:None,reported_error_total:None,..Default::default()},
        ];
        let ui=ModelsUi::default();
        assert_eq!(rows.iter().filter(|r|ui.matches(r)).count(),1);
        let summary=deployment_summary(&rows);
        assert_eq!((summary.total,summary.enabled,summary.disabled,summary.unknown),(3,1,1,1));
        assert_eq!((summary.error_known,summary.error_unknown),(Some(7),1));
        assert!(deployment_wide_columns(1500.0));
        assert!(!deployment_wide_columns(860.0));
    }

    #[test]
    fn radar_provider_navigation_reopens_deployments_and_clears_old_catalog_state() {
        let mut ui = ModelsUi { deployments_view:false, inspected_id:Some("old-model".into()),
            detail:Some((ModelView::default(),None)), auto_file_confirmation:Some(("old-provider".into(),"old-model".into(),true)), ..Default::default() };
        ui.focus_provider_deployments("target-provider".into());
        assert!(ui.deployments_view);
        assert_eq!(ui.provider.as_deref(),Some("target-provider"));
        assert_eq!(ui.search,"target-provider");
        assert_eq!(ui.filter,0);
        assert!(ui.inspected_id.is_none() && ui.detail.is_none() && ui.auto_file_confirmation.is_none());
        let row=ModelView { provider:"target-provider".into(), reported_enabled:Some(false), ..Default::default() };
        assert!(ui.matches(&row),"explicit provider management includes disabled deployments");
    }

    #[test]
    fn runtime_toggle_requires_unique_reported_identity_and_unknown_is_not_disabled() {
        let row = |on| ModelView { provider:"p".into(), model:"vendor/m:free".into(),
            reported_enabled:on, enabled:on == Some(true), overall_status:"available".into(),
            available_keys:1, ..Default::default() };
        for on in [Some(true), Some(false), None] {
            let m = row(on);
            assert_eq!(runtime_toggle_state(&[m.clone()], &m.provider, &m.model), on);
            assert_eq!(runtime_toggle_state(&[m.clone(), m.clone()], &m.provider, &m.model), None);
            let counts = filter_counts(&ModelsUi::default(), &[m.clone()]);
            assert_eq!(counts[1], usize::from(on == Some(true)));
            assert_eq!(counts[4], usize::from(on == Some(false)));
            if on.is_none() {
                assert!(health_of(&m) == Health::Unknown);
                assert_eq!(catalog_health(&m), CatalogHealth::Unknown);
                assert_eq!(auto_row_state(None, Some(&[]), &m.provider, &m.model), AutoRowState::Unknown);
            }
        }
        assert_eq!(runtime_toggle_state(&[ModelView{provider:" ".into(), model:"m".into(),
            reported_enabled:Some(true), ..Default::default()}], " ", "m"), None);
    }

    #[test]
    fn runtime_unknown_model_toggle_paints_passive_dash_and_no_action() {
        use crate::ui::dashboard_page::compact_layout_test_support as layout;
        for dark in [false, true] {
            let ctx = egui::Context::default();
            crate::theme::apply_light(&ctx);
            crate::theme::set_graphite(&ctx, dark);
            let render = |events| ctx.run_ui(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 560.0))),
                events, ..Default::default()
            }, |ui| {
                assert_eq!(runtime_model_toggle(ui, None, true), None);
            });
            let _ = render(Vec::new());
            let frame = render(Vec::new());
            let hit = layout::text(&frame.shapes, "—");
            let pos = hit.center();
            let _ = render(vec![egui::Event::PointerMoved(pos),
                egui::Event::PointerButton { pos, button:egui::PointerButton::Primary,
                    pressed:true, modifiers:egui::Modifiers::NONE }]);
            let _ = render(vec![egui::Event::PointerButton { pos, button:egui::PointerButton::Primary,
                    pressed:false, modifiers:egui::Modifiers::NONE }]);
        }
    }

    #[test]
    fn runtime_model_toggle_known_states_remain_operable_only_when_ready() {
        for (on, ready) in [(true,true),(false,true),(true,false),(false,false)] {
            let ctx = egui::Context::default();
            crate::theme::apply_light(&ctx);
            let mut pos = egui::Pos2::ZERO;
            let mut render = |events| {
                let mut action = None;
                let _ = ctx.run_ui(egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 560.0))),
                    events, ..Default::default()
                }, |ui| {
                    pos = ui.next_widget_position() + egui::vec2(17.0, 10.0);
                    action = runtime_model_toggle(ui, Some(on), ready);
                });
                (action, pos)
            };
            let (action, _) = render(Vec::new());
            assert_eq!(action, None);
            let (_, pos) = render(Vec::new());
            assert_eq!(render(vec![egui::Event::PointerMoved(pos), egui::Event::PointerButton {
                pos, button:egui::PointerButton::Primary,pressed:true,modifiers:egui::Modifiers::NONE
            }]).0, None);
            assert_eq!(render(vec![egui::Event::PointerButton {
                pos, button:egui::PointerButton::Primary,pressed:false,modifiers:egui::Modifiers::NONE
            }]).0, ready.then_some(!on));
        }
    }

    #[test]
    fn auto_row_distinguishes_unknown_global_and_provider_state() {
        let global = ["vendor/model".to_owned(), "p/vendor/model".to_owned()];
        let provider_only = ["p/vendor/model".to_owned()];
        assert_eq!(auto_row_state(Some(true), None, "p", "vendor/model"), AutoRowState::Unknown);
        assert_eq!(auto_row_state(Some(false), None, "p", "vendor/model"), AutoRowState::Disabled);
        assert_eq!(auto_row_state(Some(true), Some(&global), "p", "vendor/model"), AutoRowState::GlobalExcluded);
        assert_eq!(auto_row_state(Some(true), Some(&global), "q", "vendor/model"), AutoRowState::GlobalExcluded);
        assert_eq!(auto_row_state(Some(true), Some(&provider_only), "p", "vendor/model"), AutoRowState::ProviderExcluded);
        assert_eq!(auto_row_state(Some(true), Some(&provider_only), "q", "vendor/model"), AutoRowState::Included);
        assert_eq!(auto_row_state(Some(true), Some(&[]), "p", "vendor/model"), AutoRowState::Included);
    }
}


#[cfg(all(windows, feature = "fixture-frame-export"))]
pub(crate) fn fixture_catalog_inspection(ui: &mut Ui, models: &[ModelView], inspected: Option<&str>) {
    // A fixed synthetic selection, not a simulated click or live deployment.
    // The real catalog renderer retains its own production theme boundary.
    let mut mui=ModelsUi { deployments_view:false, filter:0, inspected_id:inspected.map(str::to_owned), ..Default::default() };
    let _=show(ui,models,None,None,None,false,false,None,false,false,None,"",&mut mui);
}

#[cfg(all(windows, feature = "fixture-frame-export"))]
pub(crate) fn fixture_enabled_default(ui: &mut Ui, models: &[ModelView]) -> bool {
    // Synthetic fresh catalog/allowlist evidence is passed to the same default
    // product view. This makes the real 48/678 counters visible; no external
    // dispatch exists. Driver suppresses all input, and rejects any returned
    // action instead of executing it. Local Auto write permission stays false.
    let mut state=ModelsUi::default();
    let enabled=models.iter().filter(|m|m.reported_enabled==Some(true)).map(|m|m.model.clone()).collect::<Vec<_>>();
    if enabled.len()!=48 || models.len()!=678 {return false;}
    let action=show(ui,models,Some(&enabled),None,None,false,true,None,false,false,None,"",&mut state);
    matches!(action,ModelsAction::None) && state.deployments_view && state.filter==1
}
