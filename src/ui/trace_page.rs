//! Recent request attempts, channel distribution and current routing diagnostics.
//! The gateway reports recorded attempts, not definitive end-to-end request completion.
//! Reuse egui_extras tables and egui widgets; no custom animation or fake time spans.
use crate::{kernel::i18n, theme, widgets};
use egui::{Color32, RichText, Ui};
use egui_extras::Column;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use self::observation_skin as skin;

pub const TRACE_LIMIT: usize = 50;

#[derive(Deserialize, Clone, Default)]
pub struct AttemptNode {
    pub attempt_index: i64,
    pub provider: String,
    pub model: String,
    #[serde(default)]
    pub key_id: String,
    pub success: bool,
    pub error_category: Option<String>,
    pub http_status: Option<i64>,
    pub error_message: Option<String>,
    #[serde(default)]
    pub fallback: Option<bool>,
    #[serde(default)]
    pub dispatched: Option<bool>,
    #[serde(default)]
    pub created_at: i64,
}

#[derive(Deserialize, Clone, Default)]
pub struct RequestTrace {
    pub request_id: String,
    pub success: bool,
    pub attempts: Vec<AttemptNode>,
}

#[derive(Default)]
pub struct TraceState {
    pub traces: Vec<RequestTrace>,
    pub total: usize,
    pub expanded: Option<String>,
    /// Only one selected request survives rolling sample eviction.
    selected_cache: Option<RequestTrace>,
    pub loading: bool,
    pub err: Option<String>,
    pub initialized: bool,
    pub last_poll: Option<std::time::Instant>,
    pub last_success: Option<std::time::Instant>,
    pub paused: bool,
    pub tab: usize,
    pub filter: usize,
    pub search: String,
    pub provider: Option<String>,
    pub key: Option<String>,
    pub failed_attempts_only: bool,
    pub diag_model: String,
    pub diag: Option<serde_json::Value>,
    pub diag_loading: bool,
    pub diag_err: Option<String>,
}

impl TraceState {
    pub fn apply_traces(&mut self, traces: Vec<RequestTrace>, total: usize) {
        if !self.initialized {
            self.expanded = traces.first().map(|t| t.request_id.clone());
            self.initialized = !traces.is_empty();
        }
        self.traces = traces;
        self.total = total;
        self.last_success = Some(std::time::Instant::now());
        self.err = None;
        self.remember_selection();
    }

    fn clear_filters(&mut self) {
        self.filter = 0;
        self.provider = None;
        self.key = None;
        self.failed_attempts_only = false;
        self.search.clear();
    }

    fn apply_scope(&mut self, scope: TrafficScope) {
        self.clear_filters();
        self.provider = Some(scope.provider);
        self.key = scope.key;
        self.failed_attempts_only = scope.failed_only;
        self.tab = 0;
        // A topology aggregate identifies a scope, not an exact request.
        // Do not carry unrelated pinned evidence into its filtered list or
        // auto-select the first unfiltered row from a delayed sample.
        self.expanded = None;
        self.selected_cache = None;
        self.initialized = true;
    }

    fn remember_selection(&mut self) {
        let Some(id) = self.expanded.as_deref() else {
            self.selected_cache = None;
            return;
        };
        if let Some(t) = self.traces.iter().find(|t| t.request_id == id) {
            self.selected_cache = Some(t.clone());
        } else if self.selected_cache.as_ref().is_some_and(|t| t.request_id != id) {
            self.selected_cache = None;
        }
    }

    fn selected_detail(&self, id: Option<&str>) -> Option<&RequestTrace> {
        let id = id?;
        self.traces.iter().find(|t| t.request_id == id)
            .or_else(|| self.selected_cache.as_ref().filter(|t| t.request_id == id))
    }
}

pub enum TraceAction {
    None,
    Poll,
    Diagnose(String),
    ViewLogs(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    SingleSuccess,
    Recovered,
    NoSuccess,
    Unknown,
}

fn dispatched(node: &AttemptNode) -> bool {
    // Core assigns positive dispatch IDs. Negative and zero rows are admission
    // bookkeeping, not upstream calls. Older cores may omit dispatched.
    node.attempt_index > 0
        && node.dispatched.unwrap_or_else(|| !matches!(
            node.error_category.as_deref(), Some("no_available_key" | "circuit_open")
        ))
}

fn dispatch_count(tr: &RequestTrace) -> usize {
    tr.attempts.iter().filter(|a| dispatched(a)).count()
}

fn outcome(tr: &RequestTrace) -> Outcome {
    let count = dispatch_count(tr);
    if count == 0 { return Outcome::Unknown; }
    if !tr.success || !tr.attempts.iter().any(|a| dispatched(a) && a.success) { return Outcome::NoSuccess; }
    if count == 1 { Outcome::SingleSuccess } else { Outcome::Recovered }
}

fn outcome_label(o: Outcome) -> (&'static str, Color32) {
    match o {
        Outcome::SingleSuccess => (i18n::t("单次成功"), theme::GREEN),
        Outcome::Recovered => (i18n::t("多次尝试有成功"), theme::AMBER),
        Outcome::NoSuccess => (i18n::t("尚无成功记录"), theme::RED),
        Outcome::Unknown => (i18n::t("未知"), theme::TEXT_MUTED),
    }
}

fn ordered(tr: &RequestTrace) -> Vec<&AttemptNode> {
    let mut nodes: Vec<_> = tr.attempts.iter().collect();
    nodes.sort_by_key(|a| (a.created_at, a.attempt_index));
    nodes
}

fn observed_fallback(tr: &RequestTrace) -> bool {
    tr.attempts.iter().any(|a| dispatched(a) && a.fallback == Some(true))
}

fn fmt_time(ts: i64) -> String {
    if ts <= 0 { return "—".into(); }
    chrono::DateTime::from_timestamp(ts, 0)
        .map(|d| d.with_timezone(&chrono::Local).format("%H:%M:%S").to_string())
        .unwrap_or_else(|| "—".into())
}

/// Request outcome is a request-group filter. Channel, key, failure and text
/// filters must refer to the same attempt (except request ID, which is group-wide).
fn matches(tr: &RequestTrace, filter: usize, provider: Option<&str>, key: Option<&str>, failed_only: bool, query: &str) -> bool {
    let o = outcome(tr);
    let status = match filter {
        1 => o == Outcome::SingleSuccess,
        2 => o == Outcome::Recovered,
        3 => o == Outcome::NoSuccess,
        4 => observed_fallback(tr),
        5 => o == Outcome::Unknown,
        _ => true,
    };
    if !status { return false; }
    let group_match = query.is_empty() || tr.request_id.to_lowercase().contains(query);
    if provider.is_none() && key.is_none() && !failed_only && group_match { return true; }
    tr.attempts.iter().any(|a| {
        provider.is_none_or(|p| a.provider == p)
            && key.is_none_or(|k| a.key_id == k)
            && (!failed_only || (dispatched(a) && !a.success))
            && (group_match
                || [&a.provider, &a.model, &a.key_id].iter().any(|s| s.to_lowercase().contains(query))
                || a.error_category.as_ref().is_some_and(|s| s.to_lowercase().contains(query))
                || a.error_message.as_ref().is_some_and(|s| s.to_lowercase().contains(query))
                || a.http_status.is_some_and(|code| code.to_string() == query || format!("http {code}") == query))
    })
}

struct TrafficScope {
    provider: String,
    key: Option<String>,
    failed_only: bool,
}

pub fn show(ui: &mut Ui, st: &mut TraceState) -> TraceAction {
    let mut action = TraceAction::None;
    widgets::page_frame(ui).show(ui, |ui| {
        skin::page_header(ui, i18n::t("请求轨迹"),
            i18n::t("近期已记录尝试 · 不等同于最终请求状态"), |ui| {
            if skin::outline_button_enabled(ui, i18n::t("刷新"), !st.loading && st.tab != 2).clicked() {
                action = TraceAction::Poll;
            }
            if skin::outline_button(ui, if st.paused { i18n::t("继续") } else { i18n::t("暂停") }).clicked() {
                st.paused = !st.paused;
                if !st.paused && !st.loading && st.tab != 2 { action = TraceAction::Poll; }
            }
        });
        ui.horizontal_wrapped(|ui| {
            st.tab = skin::segmented(ui, &[i18n::t("请求追踪"), i18n::t("流量拓扑"), i18n::t("路由诊断")], st.tab);
            if st.loading { ui.spinner(); }
            if st.paused { skin::muted(ui, i18n::t("已暂停")); }
            if st.tab != 2 {
                // Backend total is the number of returned groups, not the database-wide count.
                skin::muted(ui, &i18n::tf("已载入 {} 条轨迹（最多 {} 条；非全量历史）", &[&st.traces.len(), &TRACE_LIMIT]));
            }
            if let Some(t) = st.last_success {
                skin::muted(ui, &i18n::tf("上次成功读取：{} 秒前", &[&t.elapsed().as_secs()]));
            }
        });
        if let Some(e) = &st.err {
            ui.collapsing(i18n::t("轨迹读取失败，保留最后数据"), |ui| {
                ui.colored_label(skin::color(ui, theme::RED), e);
            });
        }
        ui.add_space(8.0);
        match st.tab {
            1 => {
                let scope = egui::ScrollArea::vertical().id_salt("trace_traffic")
                    .show(ui, |ui| traffic(ui, &st.traces)).inner;
                if let Some(scope) = scope { st.apply_scope(scope); }
            }
            2 => {
                egui::ScrollArea::vertical().id_salt("trace_diagnostics").show(ui, |ui| {
                    skin::section_card(ui, |ui| {
                        skin::section_title(ui, i18n::t("当前路由诊断"), i18n::t("按当前配置重新判定，不是历史请求的决策快照"));
                        ui.horizontal_wrapped(|ui| {
                            ui.add_sized([240.0, 28.0], egui::TextEdit::singleline(&mut st.diag_model)
                                .hint_text(i18n::t("模型名(诊断链路)")));
                            if skin::outline_button_enabled(ui, i18n::t("诊断链路"), !st.diag_loading && !st.diag_model.trim().is_empty()).clicked() {
                                action = TraceAction::Diagnose(st.diag_model.trim().to_string());
                            }
                        });
                    });
                    draw_diagnostics(ui, st);
                });
            }
            _ => {
                summary(ui, &st.traces);
                let providers: Vec<String> = st.traces.iter().flat_map(|t| t.attempts.iter().map(|a| a.provider.clone()))
                    .collect::<BTreeSet<_>>().into_iter().collect();
                skin::section_card(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.add_sized([230.0, 28.0], egui::TextEdit::singleline(&mut st.search)
                            .hint_text(i18n::t("搜索请求ID、模型、渠道、Key或错误")));
                        let previous = st.provider.clone();
                        provider_filter(ui, &mut st.provider, &providers);
                        if st.provider != previous { st.key = None; }
                        if let Some(key) = &st.key {
                            ui.label(RichText::new(format!("Key {key}")).monospace().small());
                        }
                        ui.checkbox(&mut st.failed_attempts_only, i18n::t("含匹配的失败尝试"));
                        if skin::outline_button(ui, i18n::t("清除筛选")).clicked() { st.clear_filters(); }
                    });
                    ui.horizontal_wrapped(|ui| {
                        st.filter = skin::segmented(ui, &[i18n::t("全部"), i18n::t("单次成功"), i18n::t("多次尝试有成功"), i18n::t("尚无成功记录"), i18n::t("兜底"), i18n::t("未知")], st.filter);
                    });
                });

                let query = st.search.trim().to_lowercase();
                let rows: Vec<_> = st.traces.iter().filter(|r| matches(r, st.filter, st.provider.as_deref(), st.key.as_deref(), st.failed_attempts_only, &query)).collect();
                let mut selected = st.expanded.clone();
                // Keep the user's selection even when the recent sample or filter excludes it.
                skin::muted(ui, &i18n::tf("显示 {} / {} 条", &[&rows.len(), &st.traces.len()]));
                let h = (ui.available_height() - 12.0).max(160.0);
                let width = ui.available_width();
                let mut detail_action = TraceAction::None;
                if width >= 1160.0 {
                    ui.columns(3, |cols| {
                        request_table(&mut cols[0], &rows, &mut selected, h);
                        egui::ScrollArea::vertical().id_salt("trace_sequence").max_height(h).show(&mut cols[1], |ui| {
                            if let Some(tr) = st.selected_detail(selected.as_deref()) {
                                skin::section_card(ui, |ui| draw_attempt_graph(ui, &ordered(tr)));
                            } else {
                                skin::muted(ui, i18n::t("当前请求不在筛选结果中，请选择请求查看详情"));
                            }
                        });
                        egui::ScrollArea::vertical().id_salt("trace_evidence").max_height(h).show(&mut cols[2], |ui| {
                            detail_action = selected_evidence(ui, st, selected.as_deref(), &rows, false);
                        });
                    });
                } else if width >= 760.0 {
                    ui.columns(2, |cols| {
                        request_table(&mut cols[0], &rows, &mut selected, h);
                        egui::ScrollArea::vertical().id_salt("trace_detail").max_height(h).show(&mut cols[1], |ui| {
                            detail_action = selected_evidence(ui, st, selected.as_deref(), &rows, true);
                        });
                    });
                } else {
                    request_table(ui, &rows, &mut selected, (h * 0.44).max(120.0));
                    egui::ScrollArea::vertical().id_salt("trace_detail_narrow").max_height((h * 0.52).max(120.0)).show(ui, |ui| {
                        detail_action = selected_evidence(ui, st, selected.as_deref(), &rows, true);
                    });
                }
                if st.expanded != selected {
                    st.expanded = selected;
                    st.remember_selection();
                }
                match detail_action {
                    TraceAction::Diagnose(m) => {
                        st.diag_model = m.clone();
                        st.tab = 2;
                        action = TraceAction::Diagnose(m);
                    }
                    TraceAction::ViewLogs(id) => action = TraceAction::ViewLogs(id),
                    _ => {}
                }
            }
        }
    });
    action
}

fn provider_filter(ui: &mut Ui, provider: &mut Option<String>, options: &[String]) {
    let all = i18n::t("全部渠道");
    if !skin::dark(ui) {
        widgets::select_opt(ui, "trace_provider", 120.0, provider, options, all);
        return;
    }
    let current = provider.as_deref().unwrap_or(all);
    egui::ComboBox::from_id_salt("trace_provider").width(120.0)
        .selected_text(RichText::new(current).size(12.5))
        .show_ui(ui, |ui| {
            ui.selectable_value(provider, None, all);
            for option in options { ui.selectable_value(provider, Some(option.clone()), option); }
        });
}

fn summary(ui: &mut Ui, traces: &[RequestTrace]) {
    let stats = [
        (i18n::t("样本请求"), traces.len(), theme::BLUE),
        (i18n::t("单次成功"), traces.iter().filter(|r| outcome(r) == Outcome::SingleSuccess).count(), theme::GREEN),
        (i18n::t("多次尝试有成功"), traces.iter().filter(|r| outcome(r) == Outcome::Recovered).count(), theme::AMBER),
        (i18n::t("尚无成功记录"), traces.iter().filter(|r| outcome(r) == Outcome::NoSuccess).count(), theme::RED),
    ];
    // A single compact summary surface; the request list and attempt chain
    // remain the primary workspace. Preserve exact sample/outcome counts.
    let cols = if ui.available_width() >= 600.0 { 4 } else { 2 };
    egui::Frame::new()
        .fill(skin::color(ui, theme::CARD))
        .stroke(egui::Stroke::new(1.0, skin::color(ui, theme::BORDER)))
        .corner_radius(6.0).inner_margin(egui::Margin::same(6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            for row in stats.chunks(cols) {
                ui.columns(cols, |columns| {
                    for (col, (label, value, color)) in columns.iter_mut().zip(row) {
                        skin::muted(col, label);
                        col.label(RichText::new(value.to_string()).size(18.0).monospace().strong().color(skin::color(col, *color)));
                    }
                });
            }
        });
    let unknown = traces.iter().filter(|r| outcome(r) == Outcome::Unknown).count();
    if unknown > 0 { skin::muted(ui, &i18n::tf("{} 条请求结果未知", &[&unknown])); }
    ui.add_space(6.0);
}

fn request_table(ui: &mut Ui, rows: &[&RequestTrace], selected: &mut Option<String>, height: f32) {
    skin::section_title(ui, i18n::t("请求记录"), "");
    let w = ui.available_width();
    widgets::data_table(ui, "trace_request_list", &[Column::initial(w * 0.56), Column::initial(96.0), Column::remainder()], height - 42.0)
        .header(28.0, |mut h| {
            for title in [i18n::t("请求 / 首次观测模型"), i18n::t("上游派发"), i18n::t("结果")] {
                h.col(|ui| { ui.label(RichText::new(title).strong()); });
            }
        })
        .body(|body| body.rows(54.0, rows.len(), |mut row| {
            let tr = rows[row.index()];
            let nodes = ordered(tr);
            let model = nodes.first().map(|n| n.model.as_str()).unwrap_or("—");
            let last = nodes.last().map(|n| fmt_time(n.created_at)).unwrap_or_else(|| "—".into());
            row.col(|ui| {
                ui.vertical(|ui| {
                    let id = widgets::short(tr.request_id.strip_prefix("req-").unwrap_or(&tr.request_id), 12);
                    if skin::selection_label(ui, selected.as_deref() == Some(tr.request_id.as_str()), format!("{id} · {last}"))
                        .on_hover_text(&tr.request_id).clicked() { *selected = Some(tr.request_id.clone()); }
                    ui.add(egui::Label::new(RichText::new(model).small().color(skin::color(ui, theme::TEXT_MUTED))).truncate()).on_hover_text(model);
                });
            });
            row.col(|ui| { ui.label(dispatch_count(tr).to_string()); });
            row.col(|ui| {
                let (label, color) = outcome_label(outcome(tr));
                ui.vertical(|ui| {
                    ui.label(RichText::new(label).small().color(skin::color(ui, color)));
                    if observed_fallback(tr) { ui.label(RichText::new(i18n::t("兜底")).small().color(skin::color(ui, theme::AMBER))); }
                });
            });
        }));
    if rows.is_empty() { skin::muted(ui, i18n::t("没有匹配的请求记录")); }
}

// This is dispatch sequence, not a time axis. Negative attempt indices are
// admission records on the Gateway; do not draw them as outgoing requests.
fn dispatch_path<'a>(nodes: &[&'a AttemptNode]) -> Vec<&'a AttemptNode> {
    let mut path: Vec<_> = nodes.iter().copied().filter(|n| dispatched(n)).collect();
    path.sort_by_key(|n| n.attempt_index);
    path
}

fn draw_attempt_graph(ui: &mut Ui, nodes: &[&AttemptNode]) {
    skin::section_title(ui, i18n::t("尝试顺序"),
        i18n::t("仅显示实际派发，按尝试序号连接，不代表耗时"));
    let path = dispatch_path(nodes);
    if path.is_empty() {
        skin::muted(ui, i18n::t("暂无已派发节点；其余记录见下方"));
        return;
    }
    let mut previous = None;
    for n in path {
        let color = if n.success { theme::GREEN } else { theme::RED };
        let row = ui.horizontal(|ui| {
            ui.allocate_space(egui::vec2(18.0, 22.0));
            ui.vertical(|ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(format!("#{}", n.attempt_index)).monospace());
                    ui.label(RichText::new(&n.provider).strong());
                    ui.colored_label(skin::color(ui, color), if n.success { i18n::t("成功") } else { i18n::t("失败") });
                    if n.fallback == Some(true) { ui.colored_label(skin::color(ui, theme::AMBER), i18n::t("兜底")); }
                });
                ui.add(egui::Label::new(RichText::new(&n.model).small().color(skin::color(ui, theme::TEXT_MUTED)))
                    .truncate()).on_hover_text(&n.model);
            });
        });
        let center = row.response.rect.left_top() + egui::vec2(9.0, 11.0);
        if let Some(p) = previous {
            let cap = egui::vec2(0.0, 4.5);
            ui.painter().line_segment([p + cap, center - cap], egui::Stroke::new(1.5, skin::color(ui, theme::TEXT_MUTED)));
        }
        ui.painter().circle_filled(center, 4.5, skin::color(ui, color));
        previous = Some(center);
    }
}

fn selected_evidence(
    ui: &mut Ui,
    st: &TraceState,
    id: Option<&str>,
    rows: &[&RequestTrace],
    show_sequence: bool,
) -> TraceAction {
    let Some(tr) = st.selected_detail(id) else {
        skin::muted(ui, i18n::t("当前请求不在筛选结果中，请选择请求查看详情"));
        return TraceAction::None;
    };
    if !rows.iter().any(|r| r.request_id == tr.request_id) {
        skin::muted(ui, i18n::t("固定请求：不在当前筛选或最新样本中"));
    }
    detail(ui, tr, st.diag_loading, show_sequence)
}

fn detail(ui: &mut Ui, tr: &RequestTrace, diag_loading: bool, show_sequence: bool) -> TraceAction {
    let mut action = TraceAction::None;
    let nodes = ordered(tr);
    let (label, color) = outcome_label(outcome(tr));
    skin::section_card(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            skin::section_title(ui, i18n::t("请求详情"), "");
            ui.label(RichText::new(label).strong().color(skin::color(ui, color)));
        });
        ui.label(RichText::new(&tr.request_id).monospace().small()).on_hover_text(&tr.request_id);
        ui.horizontal_wrapped(|ui| {
            if skin::outline_button(ui, i18n::t("复制请求ID")).clicked() {
                ui.ctx().copy_text(tr.request_id.clone());
            }
            if skin::outline_button_enabled(ui, i18n::t("关联日志"), !tr.request_id.is_empty()).clicked() {
                action = TraceAction::ViewLogs(tr.request_id.clone());
            }
            if skin::outline_button_enabled(ui, i18n::t("诊断首次观测模型"), !diag_loading && nodes.first().is_some_and(|n| !n.model.is_empty())).clicked() {
                if let Some(first) = nodes.first() {
                    action = TraceAction::Diagnose(first.model.clone());
                }
            }
        });
        let counts = count_detail_attempts(&nodes);
        ui.horizontal_wrapped(|ui| {
            ui.label(i18n::tf("{} 次派发", &[&counts.total()]));
            ui.colored_label(skin::color(ui, theme::GREEN), i18n::tf("{} 成功", &[&counts.success]));
            ui.colored_label(skin::color(ui, theme::RED), i18n::tf("{} 失败", &[&counts.failed]));
            if counts.skipped > 0 {
                skin::muted(ui, &i18n::tf("{} 条未派发", &[&counts.skipped]));
            }
        });
        skin::muted(ui, i18n::t("按记账时间排列；同秒按尝试序号。未记录精确耗时。"));
        if let Some(first) = nodes.first() {
            skin::kv(ui, i18n::t("首次观测模型"), &first.model);
        }
        if let Some(last) = nodes.iter().rev().find(|n| dispatched(n) && n.success) {
            skin::kv(ui, i18n::t("最近成功尝试的模型"), &last.model);
        }
    });
    ui.add_space(6.0);
    if show_sequence {
        skin::section_card(ui, |ui| draw_attempt_graph(ui, &nodes));
        ui.add_space(6.0);
    }
    skin::section_card(ui, |ui| {
        skin::section_title(ui, i18n::t("尝试记录"), "");
        for (index, n) in nodes.iter().enumerate() {
            if index > 0 { skin::divider(ui); }
            ui.push_id(index, |ui| {
                let sent = dispatched(n);
                let (label, c) = match (sent, n.success) {
                    (false, _) => ("未派发", theme::TEXT_MUTED),
                    (true, true) => ("成功", theme::GREEN),
                    (true, false) => ("失败", theme::RED),
                };
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(format!("#{} · {}", n.attempt_index, fmt_time(n.created_at))).monospace().color(skin::color(ui, theme::TEXT_MUTED)));
                    ui.label(RichText::new(i18n::t(label)).strong().color(skin::color(ui, c)));
                    if sent {
                        if n.fallback == Some(true) { ui.label(RichText::new(i18n::t("兜底")).color(skin::color(ui, theme::AMBER))); }
                        if n.fallback.is_none() { skin::muted(ui, i18n::t("兜底状态未知")); }
                    }
                    if let Some(code) = n.http_status { ui.label(format!("HTTP {code}")); }
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(&n.provider).strong());
                    ui.label(&n.model);
                });
                ui.horizontal_wrapped(|ui| {
                    if !n.key_id.is_empty() {
                        ui.label(RichText::new(format!("Key {}", n.key_id)).monospace().small().color(skin::color(ui, theme::TEXT_MUTED)));
                    }
                    if let Some(category) = &n.error_category { ui.colored_label(skin::color(ui, c), category); }
                });
                if let Some(message) = n.error_message.as_ref().filter(|m| !m.is_empty()) {
                    ui.collapsing(i18n::t("错误详情"), |ui| { ui.label(message); });
                }
            });
        }
    });
    action
}

#[derive(Default)]
struct TrafficCount { success: usize, failed: usize, fallback: usize, fallback_unknown: usize, skipped: usize }

impl TrafficCount {
    fn total(&self) -> usize { self.success + self.failed }
    fn add(&mut self, n: &AttemptNode) {
        if !dispatched(n) { self.skipped += 1; return; }
        if n.success { self.success += 1; } else { self.failed += 1; }
        match n.fallback {
            Some(true) => self.fallback += 1,
            None => self.fallback_unknown += 1,
            Some(false) => {}
        }
    }
}

fn count_detail_attempts(nodes: &[&AttemptNode]) -> TrafficCount {
    let mut counts = TrafficCount::default();
    for n in nodes {
        counts.add(n);
    }
    counts
}

fn aggregate(traces: &[RequestTrace]) -> BTreeMap<String, (TrafficCount, BTreeMap<String, TrafficCount>)> {
    let mut groups: BTreeMap<String, (TrafficCount, BTreeMap<String, TrafficCount>)> = BTreeMap::new();
    for n in traces.iter().flat_map(|t| &t.attempts) {
        let (count, keys) = groups.entry(n.provider.clone()).or_default();
        count.add(n);
        keys.entry(n.key_id.clone()).or_default().add(n);
    }
    groups
}

fn traffic(ui: &mut Ui, traces: &[RequestTrace]) -> Option<TrafficScope> {
    let mut scope = None;
    let groups = aggregate(traces);
    let total = groups.values().map(|(n, _)| n.total()).sum::<usize>();
    let skipped = groups.values().map(|(n, _)| n.skipped).sum::<usize>();
    skin::section_card(ui, |ui| {
        skin::section_title(ui, i18n::t("流量拓扑"), i18n::t("请求 → Harbor → 渠道 → Key；区分上游派发与未派发，非瞬时在途流量"));
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(i18n::tf("{} 条样本请求", &[&traces.len()])).strong());
            ui.label("→ Harbor →");
            ui.label(RichText::new(i18n::tf("{} 次上游派发", &[&total])).color(skin::color(ui, theme::BLUE)).strong());
            ui.label(i18n::tf("{} 条未派发", &[&skipped]));
        });
        skin::divider(ui);
        let mut sorted: Vec<_> = groups.iter().collect();
        sorted.sort_by(|a,b| b.1.0.total().cmp(&a.1.0.total()).then(a.0.cmp(b.0)));
        for (provider, (count, keys)) in sorted {
            ui.push_id(provider, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if ui.link(RichText::new(provider).strong()).on_hover_text(i18n::t("查看此渠道的请求")).clicked() {
                        scope = Some(TrafficScope { provider: provider.clone(), key: None, failed_only: false });
                    }
                    ui.label(RichText::new(i18n::tf("{} 成功", &[&count.success])).color(skin::color(ui, theme::GREEN)));
                    if count.failed > 0 {
                        if ui.link(RichText::new(i18n::tf("{} 失败", &[&count.failed])).color(skin::color(ui, theme::RED))).clicked() {
                            scope = Some(TrafficScope { provider: provider.clone(), key: None, failed_only: true });
                        }
                    } else { skin::muted(ui, &i18n::tf("{} 失败", &[&count.failed])); }
                    ui.label(i18n::tf("{} 次兜底", &[&count.fallback]));
                    if count.skipped > 0 { skin::muted(ui, &i18n::tf("{} 条未派发", &[&count.skipped])); }
                    if count.fallback_unknown > 0 {
                        skin::muted(ui, &i18n::tf("{} 次兜底状态未知", &[&count.fallback_unknown]));
                    }
                });
                let fraction = count.total() as f32 / total.max(1) as f32;
                let strip_width = ui.available_width();
                skin::metric_strip(ui, strip_width, fraction, theme::BLUE)
                    .on_hover_text(format!("{}/{} · {:.1}%", count.total(), total, fraction * 100.0));
                ui.collapsing(i18n::t("Key 分布"), |ui| {
                    for (key, k) in keys {
                        ui.horizontal_wrapped(|ui| {
                            if key.is_empty() {
                                skin::muted(ui, i18n::t("Key 未知"));
                            } else if ui.link(RichText::new(key).monospace()).on_hover_text(i18n::t("查看此 Key 的请求")).clicked() {
                                scope = Some(TrafficScope { provider: provider.clone(), key: Some(key.clone()), failed_only: false });
                            }
                            ui.label(i18n::tf("{} 次上游派发", &[&k.total()]));
                            if k.skipped > 0 { skin::muted(ui, &i18n::tf("{} 条未派发", &[&k.skipped])); }
                            if k.failed > 0 && !key.is_empty() {
                                if ui.link(RichText::new(i18n::tf("{} 失败", &[&k.failed])).color(skin::color(ui, theme::RED))).clicked() {
                                    scope = Some(TrafficScope { provider: provider.clone(), key: Some(key.clone()), failed_only: true });
                                }
                            } else {
                                ui.label(i18n::tf("{} 失败", &[&k.failed]));
                            }
                        });
                    }
                });
                ui.add_space(6.0);
            });
        }
        if total == 0 && skipped == 0 { skin::muted(ui, i18n::t("暂无请求记录")); }
    });
    scope
}

#[cfg(test)]
mod trace_tests {
    use super::*;

    #[test]
    fn trace_sample_summary_is_compact_and_retains_all_counts() {
        use crate::dashboard_page::compact_layout_test_support as layout;
        let traces = vec![RequestTrace::default(); 17];
        for dark in [false, true] {
            let ctx = egui::Context::default();
            theme::apply_light(&ctx);
            theme::set_graphite(&ctx, dark);
            let output = ctx.run_ui(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0,560.0))),
                ..Default::default()
            }, |ui| {
                summary(ui, &traces);
                ui.label("fixture-after-summary");
            });
            let first = layout::text(&output.shapes, i18n::t("样本请求"));
            for label in ["单次成功","多次尝试有成功","尚无成功记录"] {
                let row = layout::text(&output.shapes, i18n::t(label));
                assert!((row.top()-first.top()).abs() < 4.0, "summary is not a single strip");
            }
            layout::text(&output.shapes,"17");
            let next=layout::text(&output.shapes,"fixture-after-summary");
            assert!(next.top()-first.top() < 86.0, "summary consumes request workspace");
        }
    }

    #[test]
    fn graph_draws_real_dispatches_in_sequence() {
        let tr: RequestTrace = serde_json::from_value(serde_json::json!({
            "request_id": "req-test", "success": true,
            "attempts": [
                {"attempt_index": 2, "provider": "backup", "model": "m", "success": true,
                 "fallback": true, "dispatched": true, "created_at": 12},
                {"attempt_index": -2, "provider": "negative-index", "model": "m", "success": false,
                 "dispatched": true, "created_at": 12},
                {"attempt_index": 3, "provider": "skipped-explicitly", "model": "m",
                 "success": false, "dispatched": false},
                {"attempt_index": 4, "provider": "legacy-skip", "model": "m",
                 "success": false, "error_category": "no_available_key"},
                {"attempt_index": 1, "provider": "primary", "model": "m", "success": false,
                 "http_status": 429, "created_at": 15}
            ]
        })).unwrap();
        let nodes = ordered(&tr);
        let path = dispatch_path(&nodes);
        assert_eq!(path.iter().map(|n| n.provider.as_str()).collect::<Vec<_>>(),
            ["primary", "backup"]);
        assert!(!path[0].success && path[1].success && path[1].fallback == Some(true));
        assert!(dispatch_path(&[]).is_empty());

        let ctx = egui::Context::default();
        for width in [360.0, 850.0] {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO, egui::vec2(width, 640.0))), ..Default::default() };
            let output = ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show_inside(ui, |ui| draw_attempt_graph(ui, &nodes));
            });
            let mut markers = Vec::new();
            let mut links = Vec::new();
            for clipped in &output.shapes {
                match &clipped.shape {
                    egui::Shape::Circle(s) if s.radius == 4.5 => markers.push((s.center, s.fill)),
                    egui::Shape::LineSegment { points, stroke } if stroke.width == 1.5 => links.push(*points),
                    _ => (),
                }
            }
            assert_eq!(markers.len(),2);
            assert_eq!(markers[0].1,theme::RED);
            assert_eq!(markers[1].1,theme::GREEN);
            assert!(markers[0].0.y < markers[1].0.y);
            let cap = egui::vec2(0.0, 4.5);
            assert_eq!(links, [[markers[0].0 + cap, markers[1].0 - cap]]);
        }
    }
    #[test]
    fn admission_records_do_not_inflate_success_or_fallback() {
        let mut tr: RequestTrace = serde_json::from_str(r#"{"request_id":"realistic","success":true,"attempts":[
            {"attempt_index":-1,"provider":"skipped","model":"m","success":false,"error_category":"no_available_key","fallback":true},
            {"attempt_index":0,"provider":"legacy-admission","model":"m","success":false,"error_category":"circuit_open"},
            {"attempt_index":2,"provider":"explicit-skip","model":"m","success":false,"dispatched":false},
            {"attempt_index":1,"provider":"winner","model":"m","success":true}
        ]}"#).unwrap();
        assert_eq!(dispatch_count(&tr), 1);
        assert_eq!(dispatch_path(&ordered(&tr)).len(), 1);
        assert_eq!(outcome(&tr), Outcome::SingleSuccess);
        assert!(!observed_fallback(&tr));
        assert_eq!(ordered(&tr).len(), 4);
        let counts = count_detail_attempts(&ordered(&tr));
        assert_eq!((counts.total(), counts.success, counts.failed, counts.skipped), (1, 1, 0, 3));

        tr.attempts.pop();
        tr.success = false;
        assert_eq!(dispatch_count(&tr), 0);
        assert_eq!(outcome(&tr), Outcome::Unknown);
        let counts = count_detail_attempts(&ordered(&tr));
        assert_eq!((counts.total(), counts.success, counts.failed, counts.skipped), (0, 0, 0, 3));
    }

    #[test]
    fn traffic_counts_skips_separately_and_filters_only_dispatched_failures() {
        let trace: RequestTrace = serde_json::from_str(r#"{"request_id":"fixture","success":true,"attempts":[
            {"attempt_index":-1,"provider":"a","key_id":"k","model":"m","success":false,"fallback":true},
            {"attempt_index":0,"provider":"b","model":"m","success":false},
            {"attempt_index":1,"provider":"a","key_id":"k","model":"m","success":true},
            {"attempt_index":2,"provider":"c","model":"m","success":false,"dispatched":true,"fallback":true}
        ]}"#).unwrap();
        assert!(!matches(&trace, 0, Some("a"), Some("k"), true, ""));
        assert!(matches(&trace, 0, Some("c"), None, true, ""));
        let groups = aggregate(&[trace]);
        assert_eq!((groups["a"].0.total(), groups["a"].0.failed, groups["a"].0.fallback, groups["a"].1["k"].skipped), (1,0,0,1));
        assert_eq!((groups["b"].0.total(), groups["b"].0.skipped), (0,1));
        assert_eq!((groups["c"].0.failed, groups["c"].0.fallback), (1,1));
    }
    #[test]
    fn explicit_fallback_and_observed_outcome() {
        let mut tr = RequestTrace { success: true, attempts: vec![AttemptNode { attempt_index: 1, model: "same".into(), fallback: Some(true), success: true, ..Default::default() }], ..Default::default() };
        assert!(observed_fallback(&tr));
        assert_eq!(outcome(&tr), Outcome::SingleSuccess);
        tr.attempts.push(AttemptNode { attempt_index: 2, model: "other".into(), fallback: Some(false), ..Default::default() });
        assert_eq!(outcome(&tr), Outcome::Recovered);
        assert!(matches(&tr, 4, None, None, false, "same"));
        assert_eq!(aggregate(&[tr]).values().map(|(n, _)| n.total()).sum::<usize>(), 2);
    }
    #[test]
    fn scoped_filters_match_the_same_attempt_in_recovered_requests() {
        let tr = RequestTrace { request_id: "req-1".into(), success: true, attempts: vec![
            AttemptNode { attempt_index: 1, provider: "p1".into(), key_id: "k1".into(), http_status: Some(429), error_message: Some("rate limit".into()), ..Default::default() },
            AttemptNode { attempt_index: 2, provider: "p2".into(), key_id: "k2".into(), success: true, ..Default::default() },
        ] };
        assert!(matches(&tr, 0, Some("p1"), Some("k1"), true, "http 429"));
        assert!(matches(&tr, 2, Some("p1"), Some("k1"), true, "rate limit"));
        assert!(!matches(&tr, 0, Some("p2"), Some("k2"), true, ""));
        assert!(!matches(&tr, 0, Some("p1"), Some("k2"), false, ""));
        assert!(!matches(&tr, 0, Some("p2"), None, false, "429"));
        assert!(matches(&tr, 0, Some("p1"), None, true, "req-1"));
        assert!(matches(&RequestTrace::default(), 5, None, None, false, ""));
    }

    #[test]
    fn aggregate_scope_waits_for_explicit_request_even_after_rolling_receipts() {
        let mut st = TraceState::default();
        let other = RequestTrace { request_id: "req-other".into(), success: true, attempts: vec![
            AttemptNode { attempt_index: 1, provider: "other".into(), key_id: "k0".into(), success: true,
                dispatched: Some(true), ..Default::default() },
        ] };
        let scoped = RequestTrace { request_id: "req-scoped".into(), attempts: vec![
            AttemptNode { attempt_index: 1, provider: "chosen".into(), key_id: "k1".into(), success: false,
                dispatched: Some(true), ..Default::default() },
        ], ..Default::default() };
        // Ordinary entry still defaults to the first observed request.
        st.apply_traces(vec![other.clone(), scoped.clone()], 2);
        assert_eq!(st.expanded.as_deref(), Some("req-other"));
        assert_eq!(st.selected_cache.as_ref().unwrap().request_id, "req-other");

        st.tab = 1;
        st.apply_scope(TrafficScope { provider: "chosen".into(), key: Some("k1".into()), failed_only: true });
        assert_eq!(st.tab, 0);
        assert_eq!(st.provider.as_deref(), Some("chosen"));
        assert_eq!(st.key.as_deref(), Some("k1"));
        assert!(st.failed_attempts_only);
        assert!(st.expanded.is_none());
        assert!(st.selected_cache.is_none());
        assert!(st.selected_detail(st.expanded.as_deref()).is_none());
        assert!(!matches(&other, st.filter, st.provider.as_deref(), st.key.as_deref(), st.failed_attempts_only, ""));
        assert!(matches(&scoped, st.filter, st.provider.as_deref(), st.key.as_deref(), st.failed_attempts_only, ""));

        // An older rolling receipt may exclude the scoped row entirely.
        st.apply_traces(vec![other.clone()], 1);
        assert!(st.expanded.is_none());
        assert!(st.selected_cache.is_none());
        assert_eq!(st.provider.as_deref(), Some("chosen"));
        st.apply_traces(vec![scoped.clone()], 1);
        assert!(st.expanded.is_none()); // No implicit single-request claim.

        // A real user selection remains pinned across rolling eviction and
        // ordinary filter clearing exactly as before.
        st.expanded = Some("req-scoped".into());
        st.remember_selection();
        st.apply_traces(vec![other], 1);
        assert_eq!(st.selected_detail(st.expanded.as_deref()).unwrap().request_id, "req-scoped");
        st.clear_filters();
        assert_eq!(st.expanded.as_deref(), Some("req-scoped"));

        // A repeated/empty aggregate jump is new list intent, not a request.
        st.apply_scope(TrafficScope { provider: "chosen".into(), key: None, failed_only: false });
        st.apply_traces(Vec::new(), 0);
        assert!(st.selected_detail(st.expanded.as_deref()).is_none());
        st.apply_traces(vec![scoped], 1);
        assert!(st.expanded.is_none());
        assert_eq!(st.provider.as_deref(), Some("chosen"));
        assert!(st.key.is_none());
    }

    #[test]
    fn selected_request_survives_sample_rotation_and_updates_when_seen_again() {
        let mut st = TraceState::default();
        let mut t = RequestTrace { request_id: "one".into(), ..Default::default() };
        st.apply_traces(vec![t.clone()], 1);
        st.apply_traces(vec![RequestTrace { request_id: "two".into(), ..Default::default() }], 1);
        assert_eq!(st.expanded.as_deref(), Some("one"));
        assert_eq!(st.selected_detail(Some("one")).unwrap().request_id, "one");
        t.success = true;
        st.apply_traces(vec![t], 1);
        assert!(st.selected_detail(Some("one")).unwrap().success);
        assert_eq!(st.traces.len(), 1);
    }

    #[test]
    fn old_gateway_missing_fallback_is_unknown() {
        let node: AttemptNode = serde_json::from_str(r#"{"attempt_index":1,"provider":"p","model":"m","success":false}"#).unwrap();
        assert_eq!(node.fallback, None);
        assert_eq!(outcome(&RequestTrace { attempts: vec![node], ..Default::default() }), Outcome::NoSuccess);
        assert_eq!(outcome(&RequestTrace::default()), Outcome::Unknown);
    }
}

fn draw_diagnostics(ui: &mut egui::Ui, st: &mut TraceState) {
    egui::Frame::new()
        .fill(skin::color(ui, theme::CARD))
        .stroke(egui::Stroke::new(1.0_f32, skin::color(ui, theme::BORDER)))
        .corner_radius(10.0)
        .inner_margin(egui::Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(i18n::t("链路诊断")).strong().size(13.0));
                if let Some(v) = &st.diag {
                    ui.label(
                        RichText::new(v.get("model").and_then(|x| x.as_str()).unwrap_or(""))
                            .monospace()
                            .color(skin::color(ui, theme::TEXT_MUTED)),
                    );
                }
                if st.diag_loading {
                    ui.label(RichText::new(i18n::t("判定中…")).color(skin::color(ui, theme::TEXT_MUTED)));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button(i18n::t("关闭")).clicked() {
                        st.diag = None;
                        st.diag_err = None;
                    }
                });
            });
            if let Some(e) = &st.diag_err {
                ui.label(RichText::new(e).color(skin::color(ui, theme::RED)));
            }
            let Some(v) = &st.diag else { return };
            ui.add_space(4.0);

            // ① 解析形态
            let res = v.get("resolution");
            let ok = res.and_then(|r| r.get("ok")).and_then(|x| x.as_bool()).unwrap_or(false);
            if ok {
                let prov = res.and_then(|r| r.get("provider")).and_then(|x| x.as_str()).unwrap_or("");
                let sp = res.and_then(|r| r.get("spelling")).and_then(|x| x.as_str()).unwrap_or("");
                ui.label(
                    RichText::new(i18n::tf("解析：渠道 {} · 模型名 {}", &[&prov, &sp]))
                        .size(12.0)
                        .color(skin::color(ui, theme::GREEN)),
                );
            } else {
                let err = res
                    .and_then(|r| r.get("error"))
                    .and_then(|x| x.as_str())
                    .unwrap_or(i18n::t("未解析"));
                ui.label(RichText::new(i18n::tf("解析失败：{}", &[&err])).size(12.0).color(skin::color(ui, theme::RED)));
            }

            // ② 放行开关
            let allow_paid = v.get("allow_paid").and_then(|x| x.as_bool()).unwrap_or(false);
            ui.label(
                RichText::new(if allow_paid {
                    i18n::t("allow_paid = true（收费模型允许进链）")
                } else {
                    i18n::t("allow_paid = false（免费兜底：收费模型不参与）")
                })
                .size(12.0)
                .color(skin::color(ui, if allow_paid { theme::AMBER } else { theme::GREEN })),
            );

            // ③ 进链 / 未进链渠道
            ui.add_space(4.0);
            ui.label(RichText::new(i18n::t("候选渠道判定")).size(12.0).strong());
            if let Some(cands) = v.get("provider_candidates").and_then(|x| x.as_array()) {
                let mut in_chain: Vec<&str> = Vec::new();
                let mut blocked: Vec<(&str, &str)> = Vec::new();
                for c in cands {
                    let p = c.get("provider").and_then(|x| x.as_str()).unwrap_or("");
                    let ic = c.get("in_chain").and_then(|x| x.as_bool()).unwrap_or(false);
                    if ic {
                        in_chain.push(p);
                    } else {
                        let reason = c.get("reason").and_then(|x| x.as_str()).unwrap_or(i18n::t("未放行"));
                        blocked.push((p, reason));
                    }
                }
                ui.label(
                    RichText::new(i18n::tf("进链：{}", &[&if in_chain.is_empty() { i18n::t("（无）").into() } else { in_chain.join(" / ") }]))
                        .size(12.0)
                        .color(skin::color(ui, if in_chain.is_empty() { theme::RED } else { theme::GREEN })),
                );
                for (p, r) in blocked {
                    ui.label(
                        RichText::new(i18n::tf("  · {} 未进链：{}", &[&p, &r]))
                            .size(11.0)
                            .color(skin::color(ui, theme::TEXT_MUTED)),
                    );
                }
            }

            // ④ 兜底规则：配置 vs 实际生效
            ui.add_space(4.0);
            let cfg = str_list(v, "fallback_rules_configured");
            let eff = str_list(v, "fallback_chain_effective");
            ui.label(RichText::new(i18n::t("兜底规则")).size(12.0).strong());
            ui.label(
                RichText::new(i18n::tf("配置：{}", &[&if cfg.is_empty() { i18n::t("（无）").to_string() } else { cfg.join(" → ") }]))
                    .size(11.0)
                    .color(skin::color(ui, theme::TEXT_MUTED)),
            );
            ui.label(
                RichText::new(i18n::tf("实际生效：{}", &[&if eff.is_empty() { i18n::t("（无）").to_string() } else { eff.join(" → ") }]))
                    .size(11.0)
                    .color(skin::color(ui, if cfg == eff { theme::TEXT_MUTED } else { theme::AMBER })),
            );
            if cfg != eff {
                ui.label(
                    RichText::new(i18n::t("※ 配置与生效不一致：有候选被放行闸/渠道过滤，不会绕过白名单"))
                        .size(11.0)
                        .color(skin::color(ui, theme::AMBER)),
                );
            }
        });
}

fn str_list(v: &serde_json::Value, key: &str) -> Vec<String> {
    v.get(key)
        .and_then(|x| x.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default()
}

// Shared only by the two observation pages. The rest of the app's legacy
// widgets keep their original palette, including Light mode on these pages.
pub(super) mod observation_skin {
    use crate::{kernel::i18n, theme as legacy_theme, theme::graphite as g, widgets as legacy};
    use egui::{Button, Color32, Frame, Label, Margin, Pos2, Rect, Response,
        RichText, Sense, Stroke, Ui, Vec2};

    pub(crate) fn dark(ui: &Ui) -> bool {
        // A bare egui dark context is not the Console's scoped graphite theme.
        ui.visuals().dark_mode && ui.visuals().panel_fill == g::BG
    }

    pub(crate) fn color(ui: &Ui, original: Color32) -> Color32 {
        if !dark(ui) { return original; }
        match original {
            legacy_theme::CARD => g::CARD,
            legacy_theme::SECONDARY => g::RAISED,
            legacy_theme::BORDER => g::BORDER,
            legacy_theme::TEXT => g::TEXT,
            _ => g::semantic_color(ui.ctx(), original),
        }
    }

    pub(crate) fn card(ui: &mut Ui, body: impl FnOnce(&mut Ui)) {
        if !dark(ui) {
            legacy::card(ui, body);
            return;
        }
        Frame::new().fill(g::CARD).stroke(Stroke::new(1.0, g::BORDER))
            .corner_radius(12.0).inner_margin(Margin::same(14)).show(ui, body);
    }

    pub(crate) fn section_card(ui: &mut Ui, body: impl FnOnce(&mut Ui)) {
        card(ui, |ui| {
            ui.set_width(ui.available_width());
            body(ui);
        });
    }

    pub(crate) fn muted(ui: &mut Ui, text: &str) {
        ui.label(RichText::new(text).small().color(color(ui, legacy_theme::TEXT_MUTED)));
    }

    pub(crate) fn section_title(ui: &mut Ui, title: &str, hint: &str) {
        ui.label(RichText::new(title).size(16.0).strong().color(color(ui, legacy_theme::TEXT)));
        if !hint.is_empty() { muted(ui, hint); }
    }

    pub(crate) fn page_header(ui: &mut Ui, title: &str, subtitle: &str, right: impl FnOnce(&mut Ui)) {
        if !dark(ui) {
            legacy::page_header(ui, title, subtitle, right);
            return;
        }
        legacy::page_header_with(ui, title, subtitle, 22.0, g::TEXT, g::TEXT_MUTED, right);
    }

    pub(crate) fn primary_button(ui: &mut Ui, label: &str) -> Response {
        if !dark(ui) { return legacy::primary_button(ui, label); }
        ui.add(Button::new(RichText::new(label).color(g::ON_ACCENT).strong())
            .fill(g::PRIMARY).min_size(Vec2::new(0.0, 28.0)))
    }

    pub(crate) fn outline_button(ui: &mut Ui, label: &str) -> Response {
        outline_button_enabled(ui, label, true)
    }

    pub(crate) fn outline_button_enabled(ui: &mut Ui, label: &str, enabled: bool) -> Response {
        if !dark(ui) { return legacy::outline_button_enabled(ui, label, enabled); }
        ui.add_enabled(enabled, Button::new(label).min_size(Vec2::new(0.0, 28.0)))
    }

    pub(crate) fn segmented(ui: &mut Ui, options: &[&str], active: usize) -> usize {
        if !dark(ui) { return legacy::segmented(ui, options, active); }
        let mut next = active;
        ui.horizontal_wrapped(|ui| {
            for (i, title) in options.iter().enumerate() {
                let selected = i == active;
                let label = RichText::new(*title).small().color(if selected { g::TEXT } else { g::TEXT_MUTED });
                if ui.add(Button::selectable(selected, label).min_size(Vec2::new(0.0, 26.0))).clicked() {
                    next = i;
                }
            }
        });
        next
    }

    pub(crate) fn selection_label(ui: &mut Ui, selected: bool, label: String) -> Response {
        let label = RichText::new(label);
        let label = if selected {
            // Light selection fill is dark blue; the default light foreground
            // becomes unreadable on it without a dedicated selected label ink.
            label.color(if dark(ui) { g::TEXT } else { Color32::WHITE })
        } else { label };
        ui.selectable_label(selected, label)
    }

    pub(crate) fn divider(ui: &mut Ui) {
        let stroke = color(ui, legacy_theme::BORDER);
        let width = ui.available_width();
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 1.0), Sense::hover());
        ui.painter().rect_filled(rect, 0.0, stroke);
    }

    pub(crate) fn kv(ui: &mut Ui, title: &str, value: &str) {
        ui.horizontal(|ui| {
            ui.add_sized([96.0, 18.0], Label::new(RichText::new(title).small()
                .color(color(ui, legacy_theme::TEXT_MUTED))).truncate());
            ui.label(RichText::new(value).small());
        });
    }

    pub(crate) fn metric_strip(ui: &mut Ui, width: f32, ratio: f32, original: Color32) -> Response {
        if !dark(ui) { return legacy::metric_strip(ui, width, ratio, original); }
        let (slot, response) = ui.allocate_exact_size(Vec2::new(width.max(1.0), 10.0), Sense::hover());
        let track = Rect::from_center_size(slot.center(), Vec2::new(slot.width(), 4.0));
        ui.painter().rect_filled(track, 2.0, g::RAISED);
        let fill = track.width() * ratio.clamp(0.0, 1.0);
        if fill > 0.0 {
            ui.painter().rect_filled(Rect::from_min_size(track.min, Vec2::new(fill, 4.0)), 2.0, color(ui, original));
        }
        response
    }

    pub(crate) fn stat_grid(ui: &mut Ui, cards: &[(&str, String, String, Color32)]) {
        if !dark(ui) { legacy::stat_grid(ui, cards); return; }
        let cols = legacy::stat_columns(ui, cards, egui::FontId::monospace(24.0), 30.0);
        for row in cards.chunks(cols) {
            ui.columns(cols, |columns| {
                for (col, (title, value, sub, ink)) in columns.iter_mut().zip(row) {
                    let width = col.available_width();
                    Frame::new().fill(g::CARD).stroke(Stroke::new(1.0, g::BORDER))
                        .corner_radius(12.0).inner_margin(Margin::symmetric(14, 10))
                        .show(col, |ui| {
                            ui.set_width((width - 30.0).max(40.0));
                            muted(ui, title);
                            ui.label(RichText::new(value).size(24.0).monospace().strong().color(color(ui, *ink)));
                            if sub.is_empty() { ui.add_space(14.0); } else { muted(ui, sub); }
                        });
                }
            });
            ui.add_space(8.0);
        }
    }

    pub(crate) fn fetch_freshness<T>(ui: &mut Ui, data: &crate::gateway::Fetcher<T>) {
        if !dark(ui) { legacy::fetch_freshness(ui, data); return; }
        ui.horizontal_wrapped(|ui| {
            if data.loading { ui.spinner(); }
            if let Some(at) = data.loaded_at {
                muted(ui, &i18n::tf("上次成功读取：{} 秒前", &[&at.elapsed().as_secs()]));
            }
            if let Some(error) = data.err.as_deref() {
                ui.colored_label(g::AMBER, i18n::t("读取失败")).on_hover_text(error);
            }
        });
    }

    pub(crate) fn bar_chart(ui: &mut Ui, items: &[(String, f32, f32)], height: f32, main: Color32, error: Color32) {
        if !dark(ui) { legacy::bar_chart(ui, items, height, main, error); return; }
        if items.is_empty() { muted(ui, i18n::t("暂无数据")); return; }
        let width = ui.available_width();
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height + 17.0), Sense::hover());
        let chart = Rect::from_min_size(rect.min, Vec2::new(width, height));
        let painter = ui.painter_at(rect);
        let peak = items.iter().map(|(_, value, errors)| value.max(*errors)).fold(1.0_f32, f32::max);
        for i in 0..=4 {
            let y = chart.top() + chart.height() * i as f32 / 4.0;
            painter.hline(chart.left()..=chart.right(), y, Stroke::new(1.0, g::BORDER));
        }
        let unit = width / items.len() as f32;
        let columns = (unit * 0.56).clamp(0.5, 35.0);
        let step = (48.0 / unit.max(0.5)).ceil().max(1.0) as usize;
        for (i, (label, value, errors)) in items.iter().enumerate() {
            let x = chart.left() + unit * (i as f32 + 0.5);
            let slot = Rect::from_center_size(Pos2::new(x, chart.center().y), Vec2::new(unit, height));
            ui.interact(slot, ui.id().with(("observation-bucket", i)), Sense::hover())
                .on_hover_text(format!("{label} · {:.0} {} · {:.0} {}", value, i18n::t("请求"), errors, i18n::t("错误")));
            for (v, ink) in [(*value, color(ui, main).gamma_multiply(0.8)), (*errors, color(ui, error))] {
                let h = v / peak * chart.height() * 0.9;
                if h > 0.5 {
                    painter.rect_filled(
                        Rect::from_min_size(Pos2::new(x - columns * 0.5, chart.bottom() - h), Vec2::new(columns, h)),
                        1.0, ink,
                    );
                }
            }
            if i % step == 0 {
                painter.text(Pos2::new(x, chart.bottom() + 3.0), egui::Align2::CENTER_TOP,
                    label, egui::FontId::monospace(10.0), g::TEXT_MUTED);
            }
        }
    }

    pub(crate) fn hbar(ui: &mut Ui, title: &str, value: f32, max: f32, ink: Color32) {
        if !dark(ui) { legacy::hbar(ui, title, value, max, ink); return; }
        let width = ui.available_width();
        ui.horizontal_wrapped(|ui| {
            ui.add_sized([(width * 0.39).clamp(80.0, 140.0), 18.0],
                Label::new(RichText::new(title).small()).truncate()).on_hover_text(title);
            let bar_width = (ui.available_width() - 52.0).max(26.0);
            let _ = metric_strip(ui, bar_width, value / max.max(1.0), ink);
            ui.label(RichText::new(format!("{value:.0}")).small().monospace().color(g::TEXT_MUTED));
        });
    }

    pub(crate) fn badge(ui: &mut Ui, label: &str) {
        if !dark(ui) { legacy::badge(ui, label); return; }
        Frame::new().fill(g::RAISED).corner_radius(5.0).inner_margin(Margin::symmetric(5, 2))
            .show(ui, |ui| muted(ui, label));
    }
}
