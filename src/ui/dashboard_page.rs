//! 仪表盘：网关概要 / 健康快照 / 用量指标 / 活跃度热力图 / 模型分布
//! 真实数据：/admin/status（Snapshot）+ /admin/metadata/usage（汇总 · 模型 · 生命周期）

use crate::kernel::i18n;
use crate::gateway::{CircuitView, DashboardRange, DayView, HeatRange, HourView, RtkView, Snapshot, UsageView};
use crate::theme::{self, graphite as g, *};
use crate::widgets::{self, fmt_num, fmt_tokens, fmt_uptime, status_dot};
use egui::{
    Align, Color32, CornerRadius, Frame, Label, Layout, Margin, Pos2, Rect, RichText, Sense,
    Stroke, Ui, Vec2,
};

/// 空日格（无数据）
const EMPTY: Color32 = Color32::from_rgb(0xEE, 0xF0, 0xF2);
const GRAPHITE_ALERT: Color32 = Color32::from_rgb(0x26, 0x17, 0x1D);
const GRAPHITE_ALERT_BORDER: Color32 = Color32::from_rgb(0x5E, 0x31, 0x3E);
const GRAPHITE_BAR: Color32 = Color32::from_rgb(0x39, 0x69, 0x82);

// Keep the shared light widgets unchanged. These dashboard surfaces follow
// the real Settings preference instead of introducing a second dashboard.
fn graphite(ui: &Ui) -> bool {
    theme::prefers_graphite(ui.ctx())
}

fn ink(ui: &Ui, light: Color32) -> Color32 {
    if !graphite(ui) { return light; }
    match light {
        TEXT => g::TEXT,
        TEXT_MUTED | GRAY => g::TEXT_MUTED,
        BORDER => g::BORDER,
        PRIMARY | BLUE => g::PRIMARY,
        GREEN => g::GREEN,
        AMBER => g::AMBER,
        RED => g::RED,
        other => other,
    }
}

fn page(ui: &mut Ui, render: impl FnOnce(&mut Ui)) {
    if !graphite(ui) { return widgets::page(ui, render); }
    Frame::new().fill(g::BG).show(ui, |ui| {
        g::scope(ui, |ui| widgets::page(ui, render));
    });
}

fn card(ui: &mut Ui, render: impl FnOnce(&mut Ui)) {
    if !graphite(ui) { return widgets::card(ui, render); }
    Frame::new()
        .fill(g::CARD)
        .stroke(Stroke::new(1.0, g::BORDER))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(16, 12))
        .show(ui, render);
}

fn section_card(ui: &mut Ui, render: impl FnOnce(&mut Ui)) {
    card(ui, |ui| { ui.set_width(ui.available_width()); render(ui); });
}

fn muted(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).small().color(ink(ui, TEXT_MUTED)));
}

fn section_title(ui: &mut Ui, title: &str, hint: &str) {
    if !graphite(ui) { return widgets::section_title(ui, title, hint); }
    ui.label(RichText::new(title).size(15.0).strong().color(g::TEXT));
    if !hint.is_empty() { muted(ui, hint); }
}

fn page_header(ui: &mut Ui, title: &str, render: impl FnOnce(&mut Ui)) {
    if !graphite(ui) { return widgets::page_header(ui, title, "", render); }
    ui.horizontal(|ui| {
        ui.label(RichText::new(title).size(23.0).strong().color(g::TEXT));
        ui.with_layout(Layout::right_to_left(Align::Center), render);
    });
    ui.add_space(4.0);
}

fn refresh_button(ui: &mut Ui, label: &str) -> egui::Response {
    if !graphite(ui) { return widgets::primary_button(ui, label); }
    ui.add(egui::Button::new(RichText::new(label).color(g::TEXT))
        .fill(g::SECONDARY)
        .stroke(Stroke::new(1.0, g::BORDER))
        .corner_radius(CornerRadius::same(7)))
}

fn segmented(ui: &mut Ui, labels: &[&str], active: usize) -> usize {
    if !graphite(ui) { return widgets::segmented(ui, labels, active); }
    let mut selected = active;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        for (index, label) in labels.iter().enumerate() {
            let current = index == active;
            let control = egui::Button::new(RichText::new(*label).size(12.0)
                    .color(if current { g::ON_ACCENT } else { g::TEXT_MUTED }))
                .fill(if current { g::PRIMARY } else { g::CARD })
                .stroke(Stroke::new(1.0, if current { g::PRIMARY } else { g::BORDER }))
                .min_size(Vec2::new(44.0, 28.0))
                .corner_radius(CornerRadius::same(7));
            if ui.add(control).clicked() { selected = index; }
        }
    });
    selected
}

fn stat_card(ui: &mut Ui, width: f32, label: &str, value: &str, sub: &str, color: Color32) {
    if !graphite(ui) { return widgets::stat_card(ui, width, label, value, sub, color); }
    card(ui, |ui| {
        ui.set_width((width - 34.0).max(40.0));
        ui.label(RichText::new(label).size(12.5).color(g::TEXT_MUTED));
        ui.add_space(3.0);
        ui.add(Label::new(RichText::new(value).monospace().size(28.0).strong()
            .color(ink(ui, color))).truncate()).on_hover_text(value);
        if sub.is_empty() { ui.add_space(13.0); } else { muted(ui, sub); }
    });
}

fn stat_grid(ui: &mut Ui, stats: &[(&str, String, String, Color32)]) {
    if !graphite(ui) { return widgets::stat_grid(ui, stats); }
    let columns = if ui.available_width() >= 850.0 { 4 }
        else if ui.available_width() >= 360.0 { 2 } else { 1 };
    for row in stats.chunks(columns) {
        ui.columns(columns, |panels| {
            for (index, (label, value, sub, color)) in row.iter().enumerate() {
                let width = panels[index].available_width();
                stat_card(&mut panels[index], width, label, value, sub, *color);
            }
        });
        ui.add_space(9.0);
    }
}

fn metric_strip(ui: &mut Ui, width: f32, ratio: f32, color: Color32) {
    if !graphite(ui) {
        widgets::metric_strip(ui, width, ratio, color);
        return;
    }
    let (box_rect, _) = ui.allocate_exact_size(Vec2::new(width.max(1.0), 10.0), Sense::hover());
    let track = Rect::from_center_size(box_rect.center(), Vec2::new(box_rect.width(), 4.0));
    ui.painter().rect_filled(track, 2.0, g::RAISED);
    let value_width = track.width() * ratio.clamp(0.0, 1.0);
    if value_width > 0.0 {
        ui.painter().rect_filled(Rect::from_min_size(track.min, Vec2::new(value_width, 4.0)), 2.0, ink(ui, color));
    }
}

fn fetch_freshness<T>(ui: &mut Ui, data: &crate::gateway::Fetcher<T>) {
    if !graphite(ui) { return widgets::fetch_freshness(ui, data); }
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

pub fn show(
    ui: &mut Ui,
    snap: &Snapshot,
    usage: Option<&UsageView>,
    history: &crate::gateway::UsageHistory,
    loading: bool,
    usage_err: Option<&str>,
    usage_loaded_at: Option<std::time::Instant>,
    err: Option<&str>,
    circuits: Option<&Vec<CircuitView>>,
    range: &mut DashboardRange,
    heat: &mut HeatRange,
    rtk: Option<&RtkView>,
) -> (bool, bool, bool) {
    let mut refresh = false;
    let mut range_changed = false;
    let mut heat_changed = false;
    // Preserve the shared page's floating scrollbar; keep only the selected
    // usage scope and actionable gateway state above the fold.
    page(ui, |ui| {
        page_header(ui, i18n::t("仪表盘"), |ui| {
            if refresh_button(ui, i18n::t("刷新")).clicked() { refresh = true; }
            if loading { muted(ui, i18n::t("加载中…")); }
        });
        if let Some(e) = err {
            err_banner(ui, e);
            ui.add_space(8.0);
        }
        if let Some(alert) = breaker_alert(circuits) {
            breaker_alert_card(ui, &alert);
            ui.add_space(8.0);
        }
        range_changed = range_bar(ui, range);
        ui.add_space(8.0);
        let usage = usage.filter(|view| view.range == *range);
        if let Some(e) = usage_err {
            ui.colored_label(ink(ui, AMBER), i18n::t("读取失败")).on_hover_text(i18n::tf("用量读取失败：{}", &[&e]));
        }
        if loading && usage.is_none() {
            muted(ui, i18n::t("正在读取所选范围…"));
        } else {
            metric_grid(ui, usage);
        }
        if ui.available_width() >= 930.0 {
            let width = ui.available_width() - ui.spacing().item_spacing.x;
            ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(Vec2::new(width * 0.58, 0.0), Layout::top_down(Align::Min), |ui| {
                    usage_overview(ui, *range, usage, history, usage_loaded_at);
                });
                ui.allocate_ui_with_layout(Vec2::new(width * 0.42, 0.0), Layout::top_down(Align::Min), |ui| {
                    channel_overview(ui, snap);
                });
            });
        } else {
            usage_overview(ui, *range, usage, history, usage_loaded_at);
            ui.add_space(8.0);
            channel_overview(ui, snap);
        }
        ui.add_space(8.0);
        model_distribution(ui, usage);
        ui.add_space(10.0);
        ui.collapsing(i18n::t("资源与服务状态"), |ui| {
            gateway_summary(ui, snap);
            resource_details(ui, snap, rtk);
        });
        ui.collapsing(i18n::t("活跃度"), |ui| {
            section_title(ui, i18n::t("近365天活跃统计"), "");
            activity_metrics(ui, history.year.value.as_deref());
            fetch_freshness(ui, &history.year);
            heat_changed = activity_card(ui, history, heat);
        });
    });
    (refresh, range_changed, heat_changed)
}

// Native-only screenshot cases render the actual production card functions, not imitations.
#[cfg(all(windows, feature = "fixture-frame-export"))]
pub(crate) fn fixture_day(ui: &mut Ui) {
    let history = crate::gateway::UsageHistory::new(crate::kernel::repaint::repaint_fn(|| {}));
    let usage = UsageView { range: DashboardRange::Day,
        summary: crate::gateway::UsageSummary {
            requests: 123_456, success: 111_234, errors: 12_222, total_tokens: 303_456_789,
            reported_tokens: 300_000_000, estimated_tokens: 3_456_789,
            ..Default::default()
        }, ..Default::default()
    };
    usage_overview(ui, DashboardRange::Day, Some(&usage), &history, None);
}

#[cfg(all(windows, feature = "fixture-frame-export"))]
fn synthetic_snapshot() -> Snapshot {
    Snapshot { ok: true, version: "fixture".into(), total_requests: 303_000_000,
        providers: vec![crate::gateway::ProviderView {
            name: "synthetic-long-channel-with-explicit-provider-identity".into(),
            computed_status: "healthy".into(), status: "healthy".into(),
            available_keys: 3, total_keys: 4, models_count: 123, ..Default::default()
        }], ..Default::default()
    }
}

#[cfg(all(windows, feature = "fixture-frame-export"))]
pub(crate) fn fixture_health(ui: &mut Ui) {
    let snap = synthetic_snapshot();
    let rtk = RtkView { enabled: true, attempted: 403_000_000, replaced: 100_000_000,
        unchanged_or_failed: 303_000_000, saved_chars: 1_303_000_000, elapsed_ms: 1500,
        requests: 83_000_000 };
    resource_details(ui, &snap, Some(&rtk));
}

#[cfg(all(windows, feature = "fixture-frame-export"))]
pub(crate) fn fixture_labels(ui: &mut Ui) {
    let snap = synthetic_snapshot();
    let usage = UsageView { models: vec![crate::gateway::ModelUsage {
        model_id: "synthetic/very-long-reasoning-model-name-extended-example:fixture-only".into(),
        provider: snap.providers[0].name.clone(), total_tokens: 303_456_789,
        requests: 123_456, ..Default::default()
    }], ..Default::default() };
    channel_overview(ui, &snap);
    ui.add_space(8.0);
    model_distribution(ui, Some(&usage));
}

// ── ③ 统计范围 ───────────────────────────────────────────────────────

/// Four summary scopes; activity heatmap has its own selector.
fn range_bar(ui: &mut Ui, range: &mut DashboardRange) -> bool {
    const ORDER: [DashboardRange; 4] = [
        DashboardRange::Day, DashboardRange::Week, DashboardRange::Month, DashboardRange::Year,
    ];
    let current = ORDER.iter().position(|item| *item == *range).unwrap_or_default();
    let labels = ORDER.map(DashboardRange::label);
    let next = segmented(ui, &labels, current);
    if next != current {
        *range = ORDER[next];
        true
    } else {
        false
    }
}

// A recorded total can include legacy usage without source attribution. Do not
// invent a source or turn missing data into zero, and do not draw shares of an
// inconsistent total. Today's API validates the presence of the three counters.
#[derive(Debug, PartialEq, Eq)]
enum TokenComposition {
    Unavailable,
    Valid { unclassified: u64 },
    Inconsistent,
}
fn token_composition(total: Option<u64>, reported: Option<u64>, estimated: Option<u64>) -> TokenComposition {
    match (total, reported, estimated) {
        (Some(total), Some(reported), Some(estimated)) => {
            match reported.checked_add(estimated).and_then(|classified| total.checked_sub(classified)) {
                Some(unclassified) => TokenComposition::Valid { unclassified },
                None => TokenComposition::Inconsistent,
            }
        }
        _ => TokenComposition::Unavailable,
    }
}

fn unclassified_source_label(zh: bool) -> &'static str {
    if zh { "来源未分类" } else { "Source unclassified" }
}
fn composition_anomaly_label(zh: bool) -> &'static str {
    if zh { "用量构成不一致，无法显示占比。" }
    else { "Usage breakdown is inconsistent; shares unavailable." }
}

fn usage_overview(
    ui: &mut Ui,
    range: DashboardRange,
    usage: Option<&UsageView>,
    history: &crate::gateway::UsageHistory,
    usage_loaded_at: Option<std::time::Instant>,
) {
    section_card(ui, |ui| {
        ui.set_min_height(190.0);
        if range == DashboardRange::Day {
            section_title(ui, i18n::t("今日 Token 构成"), i18n::t("今日按网关本地日期统计。"));
            if let Some(view) = usage {
                // Today is a local-date summary, distinct from the rolling hourly view.
                let s = &view.summary;
                let composition = token_composition(Some(s.total_tokens), Some(s.reported_tokens), Some(s.estimated_tokens));
                let mut entries = vec![
                    (i18n::t("上游实报"), s.reported_tokens, BLUE),
                    (i18n::t("本地估算"), s.estimated_tokens, GRAY),
                ];
                if let TokenComposition::Valid { unclassified } = &composition {
                    if *unclassified != 0 {
                        entries.push((unclassified_source_label(i18n::is_zh()), *unclassified, AMBER));
                    }
                }
                let shares_valid = matches!(composition, TokenComposition::Valid { .. });
                for (label, n, color) in entries {
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(label);
                        ui.label(RichText::new(fmt_num(n)).monospace().strong());
                    });
                    if shares_valid {
                        let width = ui.available_width();
                        metric_strip(ui, width, n as f32 / s.total_tokens.max(1) as f32, color);
                    }
                }
                if !shares_valid {
                    ui.label(RichText::new(composition_anomaly_label(i18n::is_zh())).small().color(ink(ui, RED)));
                }
                if let Some(at) = usage_loaded_at {
                    muted(ui, &i18n::tf("上次成功读取：{} 秒前", &[&at.elapsed().as_secs()]));
                }
            } else {
                muted(ui, i18n::t("暂无用量记录"));
            }
        } else {
            let days = match range {
                DashboardRange::Week => 7,
                DashboardRange::Month => 30,
                DashboardRange::Year => 365,
                DashboardRange::Day => 1,
            };
            section_title(ui, i18n::t("逐日 Token"), range.label());
            fetch_freshness(ui, &history.year);
            let buckets = history.year.value.as_deref().unwrap_or(&[]);
            if buckets.is_empty() {
                muted(ui, i18n::t("暂无用量记录"));
            } else {
                draw_daily_tokens(ui, crate::gateway::last_days(buckets, days));
            }
            ui.label(RichText::new("?").color(ink(ui, TEXT_MUTED)))
                .on_hover_text(i18n::t("兼容窗口：网关旧汇总可能包含额外一个边界日。"));
        }
    });
}

fn draw_daily_tokens(ui: &mut Ui, days: &[DayView]) {
    let count = days.len();
    let tokens = |row: &DayView| row.prompt_tokens.saturating_add(row.completion_tokens);
    let peak = days.iter().map(tokens).max().unwrap_or(0).max(1);
    let width = ui.available_width();
    if width < 52.0 { return; }
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 124.0), Sense::hover());
    let p = ui.painter_at(rect);
    let area = Rect::from_min_max(rect.left_top() + Vec2::new(0.0, 8.0), rect.right_bottom() - Vec2::new(0.0, 20.0));
    let unit = area.width() / count.max(1) as f32;
    p.hline(area.left()..=area.right(), area.bottom(), Stroke::new(1.0, ink(ui, BORDER)));
    for (index, day) in days.iter().enumerate() {
        let left = area.left() + index as f32 * unit;
        let hit = Rect::from_min_size(Pos2::new(left, area.top()), Vec2::new(unit, area.height()));
        let t = tokens(day);
        let response = ui.interact(hit, ui.id().with(("dashboard_token_day", index)), Sense::hover());
        let bar_height = (t as f64 / peak as f64 * (area.height() - 3.0) as f64) as f32;
        let w = (unit * 0.78).max(0.4);
        if bar_height > 0.0 {
            p.rect_filled(
                Rect::from_min_size(Pos2::new(left, area.bottom() - bar_height), Vec2::new(w, bar_height)),
                1.0, if response.hovered() { ink(ui, PRIMARY) }
                    else if graphite(ui) { GRAPHITE_BAR } else { BLUE.gamma_multiply(0.66) },
            );
        }
        response.on_hover_text(format!("{} · {} Token", day.date, fmt_num(t)));
    }
    let font = egui::FontId::monospace(10.0);
    if let Some(first) = days.first() {
        p.text(Pos2::new(rect.left(), rect.bottom() - 3.0), egui::Align2::LEFT_BOTTOM,
            first.date.get(5..).unwrap_or(&first.date), font.clone(), ink(ui, TEXT_MUTED));
    }
    if count > 1 {
        let last = &days[count - 1];
        p.text(Pos2::new(rect.right(), rect.bottom() - 3.0), egui::Align2::RIGHT_BOTTOM,
            last.date.get(5..).unwrap_or(&last.date), font, ink(ui, TEXT_MUTED));
    }
}

fn channel_overview(ui: &mut Ui, snap: &Snapshot) {
    section_card(ui, |ui| {
        ui.set_min_height(190.0);
        section_title(ui, i18n::t("渠道健康"), "");
        if !snap.ok {
            muted(ui, i18n::t("当前网关状态未确认"));
            return;
        }
        if snap.providers.is_empty() {
            muted(ui, i18n::t("暂无渠道"));
            return;
        }
        let rank = |status: &str| match status {
            "unhealthy" => 0,
            "exhausted" => 1,
            "degraded" => 2,
            "unknown" => 3,
            "disabled" => 4,
            "healthy" => 5,
            _ => 3,
        };
        let mut providers: Vec<_> = snap.providers.iter().collect();
        providers.sort_by(|a, b| rank(&a.computed_status).cmp(&rank(&b.computed_status))
            .then_with(|| a.name.cmp(&b.name)));
        for provider in providers.iter().take(5) {
            let (status, color) = provider_status_meta(&provider.computed_status);
            let color = ink(ui, color);
            ui.horizontal_wrapped(|ui| {
                status_dot(ui, color);
                ui.add(Label::new(RichText::new(&provider.name).strong()).truncate()).on_hover_text(&provider.name);
                ui.colored_label(color, status);
            });
            ui.add_space(2.0);
        }
        if providers.len() > 5 {
            muted(ui, &i18n::tf("显示 {} / {} 条", &[&5, &providers.len()]));
        }
    });
}

// ── RTK 压缩累计统计（harbor 0.3.0 起 /admin/keys → rtk_totals）────────

// This is a ratio of replaced attempts, not characters or tokens saved.
fn rtk_effective_attempt_ratio(attempted: u64, replaced: u64) -> String {
    if attempted > 0 && replaced <= attempted {
        format!("{:.1}%", replaced as f64 / attempted as f64 * 100.0)
    } else {
        "—".to_string()
    }
}

// Compact status and RTK occupy one row only when there is room for
// their labels and the RTK cards' exact numeric values.
fn resource_details(ui: &mut Ui, snap: &Snapshot, rtk: Option<&RtkView>) {
    if rtk.is_some() && ui.available_width() >= 1160.0 {
        ui.columns(2, |panels| {
            health_snapshot(&mut panels[0],snap);
            rtk_card(&mut panels[1],rtk);
        });
    } else {
        health_snapshot(ui,snap);
        if rtk.is_some() {
            ui.add_space(8.0);
            rtk_card(ui,rtk);
        }
    }
}

/// 与 web 管理台「RTK 压缩累计统计」卡同源同义：尝试/有效/失败/节省字符/总耗时。
/// 旧网关（0.2.0）没有该端点 → `rtk=None` 不画卡，不出现假空态。
fn rtk_card(ui: &mut Ui, rtk: Option<&RtkView>) {
    let Some(r) = rtk else { return }; // 旧网关：无此数据，直接不渲染
    let rate = rtk_effective_attempt_ratio(r.attempted, r.replaced);
    let cards = [
        (
            i18n::t("压缩尝试"),
            fmt_num(r.attempted),
            i18n::tf("有效 {} 次", &[&fmt_num(r.replaced)]),
            BLUE,
        ),
        (
            i18n::t("未变化/失败"),
            fmt_num(r.unchanged_or_failed),
            i18n::t("输出没变短或超时").to_string(),
            GRAY,
        ),
        (
            i18n::t("节省字符"),
            fmt_num(r.saved_chars),
            i18n::tf("有效尝试比例 {} · 字符非 token", &[&rate]),
            GREEN,
        ),
        (
            i18n::t("总耗时"),
            format!("{:.1}s", r.elapsed_ms as f64 / 1000.0),
            i18n::tf("{} 个请求参与", &[&fmt_num(r.requests)]),
            TEXT,
        ),
    ];
    card(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(i18n::t("RTK 压缩累计统计")).size(14.0).strong());
            ui.add_space(8.0);
            let st = if r.enabled { i18n::t("已启用") } else { i18n::t("未启用") };
            ui.label(
                RichText::new(st)
                    .small()
                    .color(ink(ui, if r.enabled { GREEN } else { TEXT_MUTED })),
            );
        });
        ui.add_space(8.0);
        // RTK counters can be hundreds of millions/billions. Reserve a
        // wider per-card minimum than ordinary short KPI grids and reflow
        // naturally instead of shrinking numeric fonts or hiding digits.
        let cols=if ui.available_width()>=1080.0 {4} else if ui.available_width()>=540.0 {2}else{1};
        for row in cards.chunks(cols) {
            ui.columns(cols,|panels| {
                for (panel,(label,value,sub,color)) in panels.iter_mut().zip(row) {
                    let width=panel.available_width();
                    stat_card(panel,width,label,value,sub,*color);
                }
            });
            ui.add_space(6.0);
        }
    });
}

// ── ① 网关概要 ───────────────────────────────────────────────────────

fn gateway_summary(ui: &mut Ui, snap: &Snapshot) {
    let healthy = snap.healthy_count();
    let strategy = if snap.routing_strategy.is_empty() {
        "—".to_string()
    } else {
        snap.routing_strategy.clone()
    };
    let cards = [
        (
            i18n::t("供应商"),
            snap.providers.len().to_string(),
            i18n::tf("{} 健康", &[&healthy]),
            BLUE,
        ),
        (
            i18n::t("模型"),
            fmt_num(snap.model_total()),
            i18n::t("全部渠道").to_string(),
            TEXT,
        ),
        (
            i18n::t("密钥"),
            fmt_num(snap.key_total()),
            i18n::tf("{} 可用", &[&fmt_num(snap.key_available())]),
            GREEN,
        ),
        (i18n::t("路由策略"), strategy, i18n::t("运行中").to_string(), AMBER),
    ];
    // 等宽卡片用 `ui.columns`：列宽由 egui 算（含间距），不手写
    // `(available_width - 36) / 4` 这类算式，也不留行尾多余间距。
    stat_grid(ui, &cards);
}

// ── ② 健康快照 ───────────────────────────────────────────────────────

fn health_snapshot(ui: &mut Ui, snap: &Snapshot) {
    let mut n = [0usize; 6];
    for p in &snap.providers {
        match p.computed_status.as_str() {
            "healthy" => n[0] += 1,
            "degraded" => n[1] += 1,
            "exhausted" => n[2] += 1,
            "unhealthy" => n[3] += 1,
            "disabled" => n[4] += 1,
            _ => n[5] += 1,
        }
    }
    let items = [
        (i18n::t("健康"), n[0], GREEN),
        (i18n::t("降级"), n[1], AMBER),
        (i18n::t("耗尽"), n[2], RED),
        (i18n::t("异常"), n[3], RED),
        (i18n::t("禁用"), n[4], GRAY),
        (i18n::t("未知"), n[5], GRAY),
    ];
    let total: usize = n.iter().sum();

    card(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(i18n::t("健康快照")).size(14.0).strong());
            ui.add_space(8.0);
                // 【准确显示】`/admin/status` 的 `total_requests` 是进程内
                // `AtomicU64`（`src/main.rs` 启动时归零），**不是**累计用量。
                // 旧文案写「请求 28 次」，而下方用量卡显示「请求数 2,999 次」，
                // 同一个词两个数，用户会以为统计坏了。必须写成「本次运行」。
                muted(
                    ui,
                    &i18n::tf("v{} · 运行 {} · 本次运行 {} 次请求", &[&snap.version, &fmt_uptime(snap.uptime_seconds), &fmt_num(snap.total_requests)]),
                );
        });
        ui.add_space(8.0);

        // 状态条：按供应商数比例分配
        let height = if graphite(ui) { 4.0 } else { 8.0 };
        let (rect, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::hover());
        if total > 0 {
            let mut x = rect.left();
            for (_, c, color) in items {
                if c == 0 {
                    continue;
                }
                let w = rect.width() * c as f32 / total as f32;
                ui.painter().rect_filled(
                    Rect::from_min_size(Pos2::new(x, rect.top()), Vec2::new(w, rect.height())),
                    0.0,
                    ink(ui, color),
                );
                x += w;
            }
        } else {
            ui.painter().rect_filled(rect, 0.0, ink(ui, BORDER));
        }

        ui.add_space(9.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 18.0;
            for (label, c, color) in items {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 5.0;
                    status_dot(ui, ink(ui, color));
                    ui.label(RichText::new(format!("{label} {c}")).small().color(ink(ui, TEXT)));
                });
            }
        });
    });
}

// ── ③ 用量指标 ───────────────────────────────────────────────────────

fn metric_grid(ui: &mut Ui, usage: Option<&UsageView>) {
    let Some(u) = usage else {
        card(ui, |ui| {
            muted(
                ui,
                i18n::t("暂无用量数据（网关未启动或 /admin/metadata/usage 无响应）"),
            )
        });
        return;
    };
    let s = &u.summary;
    let rate = if s.requests > 0 {
        format!("{:.1}%", s.success as f64 / s.requests as f64 * 100.0)
    } else {
        "—".to_string()
    };
    let cards = [
        (i18n::t("总 Token"), fmt_tokens(Some(s.total_tokens)), i18n::t("已记录合计").into(), TEXT),
        (i18n::t("请求数"), fmt_num(s.requests), i18n::tf("{} 次成功", &[&fmt_num(s.success)]), BLUE),
        (i18n::t("错误"), fmt_num(s.errors), i18n::t("次").into(), if s.errors > 0 { RED } else { TEXT }),
        (i18n::t("成功率"), rate, String::new(), TEXT),
    ];
    stat_grid(ui, &cards);

}

fn activity_metrics(ui: &mut Ui, days: Option<&[DayView]>) {
    let activity = days.map(|days| {
        let (cur, longest) = streak(days);
        (days.iter().filter(|d| d.requests > 0).count(), cur, longest)
    });
    let display = |n: Option<usize>| n.map(|n| fmt_num(n as u64)).unwrap_or_else(|| "—".into());
    stat_grid(ui, &[
        (i18n::t("活跃天数"), display(activity.map(|v| v.0)), i18n::t("近365天").to_string(), TEXT),
        (i18n::t("当前连续"), display(activity.map(|v| v.1)), i18n::t("近365天").to_string(), AMBER),
        (i18n::t("最长连续"), display(activity.map(|v| v.2)), i18n::t("近365天").to_string(), GREEN),
    ]);
}

/// 返回（当前连续天数, 最长连续天数）
fn streak(days: &[DayView]) -> (usize, usize) {
    let mut cur = 0usize;
    for d in days.iter().rev() {
        if d.requests > 0 {
            cur += 1;
        } else {
            break;
        }
    }
    let mut longest = 0usize;
    let mut run = 0usize;
    for d in days {
        if d.requests > 0 {
            run += 1;
            longest = longest.max(run);
        } else {
            run = 0;
        }
    }
    (cur, longest)
}

// ── ④ 活跃度热力图 ───────────────────────────────────────────────────

/// 活跃度卡片。返回热力图档位是否被切换。
///
/// 热力图档位（年 / 月 / 7日 / 日）是**独立**的，不受顶部「统计范围」影响。
fn activity_card(ui: &mut Ui, history: &crate::gateway::UsageHistory, heat: &mut HeatRange) -> bool {
    let mut changed = false;
    card(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(i18n::t("活跃度")).size(14.0).strong());
            let idx = segmented(ui, &HeatRange::labels(), heat.index());
            if idx != heat.index() {
                *heat = HeatRange::from_index(idx);
                changed = true;
            }
        });
        let caption = match *heat {
            HeatRange::Day => i18n::t("近 24 小时 · 每格一小时 · 颜色越深请求越多"),
            HeatRange::Week => i18n::t("近 7 天 · 每格一天 · 颜色越深请求越多"),
            HeatRange::Month => i18n::t("近 30 天 · 每格一天 · 颜色越深请求越多"),
            HeatRange::Year => i18n::t("近 365 天"),
        };
        muted(ui, caption);
        match *heat {
            HeatRange::Day => fetch_freshness(ui, &history.hours),
            HeatRange::Week => fetch_freshness(ui, &history.week),
            _ => fetch_freshness(ui, &history.year),
        }
        let cells = match *heat {
            HeatRange::Day => history.hours.value.as_deref().unwrap_or(&[]).iter()
                .map(|h| (h.hour.get(5..16).unwrap_or(&h.hour).to_string(), h.requests)).collect::<Vec<_>>(),
            mode => {
                let days = if mode == HeatRange::Week {
                    history.week.value.as_deref().unwrap_or(&[])
                } else {
                    history.year.value.as_deref().unwrap_or(&[])
                };
                let days = if mode == HeatRange::Month { crate::gateway::last_days(days, 30) } else { days };
                days.iter().map(|d| (d.date.clone(), d.requests)).collect()
            }
        };
        if cells.is_empty() {
            muted(ui, i18n::t("暂无活跃数据"));
            if *heat == HeatRange::Day {
                draw_hourly_tokens(ui, history.hours.value.as_deref().unwrap_or(&[]));
            }
            return;
        }
        ui.add_space(8.0);
        heatmap(ui, &cells);
        ui.add_space(8.0);
        heat_legend(ui);
        if *heat == HeatRange::Day {
            draw_hourly_tokens(ui, history.hours.value.as_deref().unwrap_or(&[]));
        }
    });
    changed
}


#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HourTokenBucket {
    Known { input: u64, output: u64, total: u64 },
    Unknown,
    Inconsistent,
    AmbiguousLocalHour,
}

fn hour_token_buckets(rows: &[HourView]) -> Vec<HourTokenBucket> {
    // Core groups by local wall-clock hour without an offset. Around the
    // repeated DST hour it can emit the aggregate once and then a synthetic
    // zero under the same label. Never interpret either as a separate hour.
    let mut times = std::collections::BTreeMap::new();
    for row in rows { *times.entry(row.hour.as_str()).or_insert(0usize) += 1; }
    rows.iter().map(|row| {
        if times[row.hour.as_str()] != 1 { return HourTokenBucket::AmbiguousLocalHour; }
        match (row.prompt_tokens,row.completion_tokens) {
            (Some(input),Some(output)) => match input.checked_add(output) {
                Some(total) => HourTokenBucket::Known { input,output,total },
                None => HourTokenBucket::Inconsistent,
            },
            _ => HourTokenBucket::Unknown,
        }
    }).collect()
}

fn hourly_tr(zh: &'static str, en: &'static str) -> &'static str {
    if i18n::is_zh() { zh } else { en }
}

fn draw_hourly_tokens(ui: &mut Ui, rows: &[HourView]) {
    ui.separator();
    section_title(ui, hourly_tr("逐小时输入 / 输出 Token","Hourly input / output tokens"),
        hourly_tr("最近 24 个网关本地小时桶（无 UTC 偏移，夏令时边界可能合并）· 账本记录（含估算），非计费凭证",
                  "Latest 24 gateway-local hour buckets (no UTC offsets; DST boundaries may merge) · ledger values (including estimates), not billing evidence"));
    if rows.is_empty() {
        muted(ui,hourly_tr("暂无逐小时数据","No hourly data"));
        return;
    }
    let buckets = hour_token_buckets(rows);
    let first=rows.len().saturating_sub(24);
    let rows=&rows[first..];
    let buckets=&buckets[first..];
    let peak=buckets.iter().filter_map(|b| match b {
        HourTokenBucket::Known { total,.. } => Some(*total), _ => None
    }).max().unwrap_or(0).max(1);
    ui.horizontal_wrapped(|ui| {
        ui.colored_label(ink(ui,BLUE),hourly_tr("■ 输入","■ Input"));
        ui.colored_label(ink(ui,GREEN),hourly_tr("■ 输出","■ Output"));
        muted(ui,hourly_tr("0 = 已记录零 · — = 未知或异常","0 = recorded zero · — = unknown or inconsistent"));
    });
    if buckets.iter().any(|b| *b == HourTokenBucket::AmbiguousLocalHour) {
        muted(ui,hourly_tr("重复本地小时缺少时区偏移，两格均不绘制（可能为夏令时切换）。",
                         "Repeated local hour lacks UTC offset; both buckets omitted (possible DST transition)."));
    }
    if buckets.iter().any(|b| *b == HourTokenBucket::Inconsistent) {
        ui.colored_label(ink(ui,AMBER),hourly_tr("部分小时 Token 构成超出有效范围，未绘制。",
                                             "Some hourly token components exceed the valid range; not plotted."));
    }
    let width=ui.available_width();
    if width < 52.0 { return; }
    let (rect,_) = ui.allocate_exact_size(Vec2::new(width,116.0),Sense::hover());
    let p=ui.painter_at(rect);
    let area=Rect::from_min_max(rect.left_top()+Vec2::new(0.0,8.0),rect.right_bottom()-Vec2::new(0.0,20.0));
    let unit=area.width()/rows.len() as f32;
    p.hline(area.left()..=area.right(),area.bottom(),Stroke::new(1.0,ink(ui,BORDER)));
    let font=egui::FontId::monospace(10.0);
    for (index,(row,bucket)) in rows.iter().zip(buckets).enumerate() {
        let x=area.left()+index as f32*unit;
        let hit=Rect::from_min_size(Pos2::new(x,area.top()),Vec2::new(unit,area.height()));
        let response=ui.interact(hit,ui.id().with(("dashboard_token_hour", index)),Sense::hover());
        let w=(unit*0.75).max(0.4);
        let label=match *bucket {
            HourTokenBucket::Known {input,output,total} => {
                let scale=(area.height()-5.0) as f64/peak as f64;
                let ih=(input as f64*scale) as f32;
                let oh=(output as f64*scale) as f32;
                if ih>0.0 {
                    p.rect_filled(Rect::from_min_size(Pos2::new(x,area.bottom()-ih),Vec2::new(w,ih)),1.0,ink(ui,BLUE));
                }
                if oh>0.0 {
                    p.rect_filled(Rect::from_min_size(Pos2::new(x,area.bottom()-ih-oh),Vec2::new(w,oh)),1.0,ink(ui,GREEN));
                }
                if total==0 {
                    p.text(Pos2::new(x+unit/2.0,area.bottom()-1.0),egui::Align2::CENTER_BOTTOM,
                        "0",font.clone(),ink(ui,TEXT_MUTED));
                }
                format!("{} {} · {} {} · {} {}",hourly_tr("输入","Input"),fmt_num(input),
                    hourly_tr("输出","Output"),fmt_num(output),hourly_tr("合计","Total"),fmt_num(total))
            }
            other => {
                p.text(Pos2::new(x+unit/2.0,area.bottom()-1.0),egui::Align2::CENTER_BOTTOM,
                    "—",font.clone(),ink(ui,TEXT_MUTED));
                let count=|n: Option<u64>| n.map(fmt_num).unwrap_or_else(||"—".into());
                match other {
                    HourTokenBucket::Unknown => format!("{} {} · {} {} · {}",hourly_tr("输入","Input"),count(row.prompt_tokens),
                        hourly_tr("输出","Output"),count(row.completion_tokens),hourly_tr("字段未完整提供","Incomplete fields")),
                    HourTokenBucket::Inconsistent => format!("{} {} · {} {} · {}",hourly_tr("输入","Input"),count(row.prompt_tokens),
                        hourly_tr("输出","Output"),count(row.completion_tokens),hourly_tr("合计溢出","Total overflow")),
                    HourTokenBucket::AmbiguousLocalHour => hourly_tr("重复本地小时，无法区分","Repeated local hour, cannot disambiguate").to_string(),
                    HourTokenBucket::Known { .. } => unreachable!(),
                }
            }
        };
        response.on_hover_text(format!("{} · {}",row.hour,label));
    }
    if let Some(row)=rows.first() {
        p.text(Pos2::new(rect.left(),rect.bottom()-3.0),egui::Align2::LEFT_BOTTOM,
            row.hour.get(5..16).unwrap_or(&row.hour),font.clone(),ink(ui,TEXT_MUTED));
    }
    if rows.len()>1 {
        let row=&rows[rows.len()-1];
        p.text(Pos2::new(rect.right(),rect.bottom()-3.0),egui::Align2::RIGHT_BOTTOM,
            row.hour.get(5..16).unwrap_or(&row.hour),font,ink(ui,TEXT_MUTED));
    }
}

/// 格子数 > 31 时用 7 行（周一→周日）× 周列，按首日星期对齐；
/// 否则一律 1 行——7 天做成 7×1 竖条会又窄又高，很难看。
fn heatmap(ui: &mut Ui, cells: &[(String, u64)]) {
    use chrono::Datelike;
    let n = cells.len();
    let rows = if n > 31 { 7 } else { 1 };
    let pad = if rows == 7 {
        cells
            .first()
            .and_then(|(d, _)| chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").ok())
            .map(|d| d.weekday().num_days_from_monday() as usize)
            .unwrap_or(0)
    } else {
        0
    };
    let cols = (n + pad).div_ceil(rows);
    let gap = 3.0;
    // 格子保持正方形（不压扁），纵向高度随档位变化——这是用户明确要求的。
    // 2026-11-11 用户明确「都撑满」：不再设 max_cell 上限，格子宽度直接取
    // 可用宽度 / 列数，让年 / 月 / 7日 / 日 四档都铺满整行。
    // 之前按档位封顶 60/32/22 会在日档右侧留 470px 空白，用户否掉了。
    let cell = ((ui.available_width() - gap * (cols as f32 - 1.0)) / cols as f32)
        .max(8.0);
    let w = cell * cols as f32 + gap * (cols as f32 - 1.0);
    let h = cell * rows as f32 + gap * (rows as f32 - 1.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, h), Sense::hover());
    let max = cells.iter().map(|(_, v)| *v).max().unwrap_or(1).max(1);
    let p = ui.painter();
    for i in 0..(cols * rows) {
        let col = i / rows;
        let row = i % rows;
        let di = i as isize - pad as isize;
        if di < 0 || di >= n as isize {
            continue;
        }
        let (label, v) = &cells[di as usize];
        let cr = Rect::from_min_size(
            Pos2::new(
                rect.left() + col as f32 * (cell + gap),
                rect.top() + row as f32 * (cell + gap),
            ),
            Vec2::splat(cell),
        );
        p.rect_filled(cr, 2.0, level_color(*v, max, graphite(ui)));
        ui.interact(cr, ui.id().with(("heat", i)), Sense::hover())
            .on_hover_text(i18n::tf("{} · {} 次请求", &[&label, &v]));
    }
}

/// 4 档绿色（0 为浅灰）
fn level_color(v: u64, max: u64, dark: bool) -> Color32 {
    if v == 0 { return if dark { g::RAISED } else { EMPTY }; }
    let t = v as f64 / max as f64;
    let band = if t < 0.25 {
        0
    } else if t < 0.5 {
        1
    } else if t < 0.75 {
        2
    } else {
        3
    };
    if dark {
        return [
            Color32::from_rgb(0x20, 0x49, 0x3E),
            Color32::from_rgb(0x26, 0x73, 0x58),
            Color32::from_rgb(0x2B, 0x9B, 0x74),
            g::GREEN,
        ][band];
    }
    match band {
        0 => Color32::from_rgb(0xBB, 0xF7, 0xD0),
        1 => Color32::from_rgb(0x86, 0xEF, 0xAC),
        2 => Color32::from_rgb(0x4A, 0xDE, 0x80),
        _ => Color32::from_rgb(0x16, 0xA3, 0x4A),
    }
}

fn heat_legend(ui: &mut Ui) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        muted(ui, i18n::t("少"));
        for v in 0u64..=4 {
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(11.0), Sense::hover());
            ui.painter().rect_filled(rect, 2.0, level_color(v, 4, graphite(ui)));
        }
        muted(ui, i18n::t("多"));
    });
}

// ── ⑤ 模型分布 ───────────────────────────────────────────────────────

/// 模型分布的排序口径。
///
/// 为什么需要「请求数」：多数上游模型不回报 token（`token_reporting_coverage` 常低于 1%），
/// 按 Token 排序时这些模型永远排不上，看起来像「没有数据」。
#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum DistSort {
    #[default]
    Tokens,
    Requests,
}

impl DistSort {
    fn index(self) -> usize {
        match self {
            Self::Tokens => 0,
            Self::Requests => 1,
        }
    }
    fn from_index(i: usize) -> Self {
        if i == 1 {
            Self::Requests
        } else {
            Self::Tokens
        }
    }
}

fn model_distribution(ui: &mut Ui, usage: Option<&UsageView>) {
    let Some(u) = usage else { return };
    if u.models.is_empty() {
        return;
    }
    // 排序口径存 egui 的临时数据里，跨帧保持，不必额外引入 App 状态
    let id = egui::Id::new("dashboard_dist_sort");
    let mut sort = ui
        .ctx()
        .data_mut(|d| d.get_temp::<DistSort>(id))
        .unwrap_or(DistSort::Tokens);

    let mut rows: Vec<&crate::gateway::ModelUsage> = u.models.iter().collect();
    match sort {
        DistSort::Tokens => rows.sort_by(|a, b| b.total_tokens.cmp(&a.total_tokens)),
        DistSort::Requests => rows.sort_by(|a, b| b.requests.cmp(&a.requests)),
    }
    let top: Vec<&crate::gateway::ModelUsage> = rows.into_iter().take(12).collect();
    let val = |m: &crate::gateway::ModelUsage, s: DistSort| match s {
        DistSort::Tokens => m.total_tokens,
        DistSort::Requests => m.requests,
    };
    let max = top.iter().map(|m| val(m, sort)).max().unwrap_or(0).max(1) as f64;

    card(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(i18n::t("模型分布")).size(14.0).strong());
            ui.add_space(8.0);
            let idx = segmented(ui, &["Token", i18n::t("请求数")], sort.index());
            if idx != sort.index() {
                sort = DistSort::from_index(idx);
                ui.ctx().data_mut(|d| d.insert_temp(id, sort));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let unit = match sort {
                    DistSort::Tokens => "Token",
                    DistSort::Requests => i18n::t("请求数"),
                };
                muted(ui, &i18n::tf("Top {} · 按{}降序", &[&top.len(), &unit]));
            });
        });
        ui.add_space(6.0);
        for m in &top {
            let label = match sort {
                DistSort::Tokens => fmt_tokens(Some(m.total_tokens)),
                DistSort::Requests => fmt_num(m.requests),
            };
            dist_row(ui, &m.model_id, &m.provider, val(m, sort), max, &label);
        }
    });
}

/// 模型行：模型名 + 渠道 + 条 + 数值
///
/// 【易错点 · 勿回退】列宽按比例分配，**不写死像素**。
/// 旧实现写死 `[230.0]` / `[120.0]` / `(w - 400.0)` / `[72.0]`，
/// 窗口一窄（1280 下卡片内宽约 1,190）条就只剩 790px，且模型名 230px
/// 截断得厉害；窗口一宽又反过来留大片空白。按比例算才能跟着窗口走。
fn dist_row(ui: &mut Ui, model: &str, provider: &str, value: u64, max: f64, label: &str) {
    let w = ui.available_width();
    // 数值列定宽（按文本量，不按像素猜），其余按比例分
    let ratio = if max > 0.0 { (value as f64 / max) as f32 } else { 0.0 };
    if w < 360.0 {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(model).small()).on_hover_text(model);
            muted(ui, provider);
            ui.label(RichText::new(label).small().color(ink(ui,TEXT_MUTED))).on_hover_text(fmt_num(value));
        });
        metric_strip(ui, w, ratio, BLUE);
        return;
    }
    let val_w = (w * 0.075).clamp(44.0, 96.0);
    let name_w = (w * 0.40).clamp(120.0, 420.0);
    let prov_w = (w * 0.16).clamp(72.0, 200.0);
    let bar_w = (w - name_w - prov_w - val_w - 24.0).max(60.0);
    ui.horizontal(|ui| {
        ui.add_sized(
            [name_w, 18.0],
            Label::new(RichText::new(model).small().color(ink(ui, TEXT))).truncate(),
        ).on_hover_text(model);
        ui.add_sized(
            [prov_w, 18.0],
            Label::new(RichText::new(provider).small().color(ink(ui, TEXT_MUTED))).truncate(),
        ).on_hover_text(provider);
        metric_strip(ui, bar_w, ratio, BLUE);
        ui.add_sized(
            [val_w, 18.0],
            Label::new(RichText::new(label).small().color(ink(ui, TEXT_MUTED))),
        ).on_hover_text(fmt_num(value));
    });
}

// ── 提示条 ───────────────────────────────────────────────────────────

fn err_banner(ui: &mut Ui, e: &str) {
    Frame::new()
        .fill(if graphite(ui) { GRAPHITE_ALERT } else { Color32::from_rgb(0xFE, 0xF2, 0xF2) })
        .stroke(Stroke::new(1.0, if graphite(ui) { GRAPHITE_ALERT_BORDER } else { Color32::from_rgb(0xFE, 0xCA, 0xCA) }))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.collapsing(i18n::t("网关请求失败"), |ui| {
                ui.label(RichText::new(e).small().color(ink(ui, RED)));
            });
        });
}

// ── 模型级熔断警示（首页直达）────────────────────────────────────────
// 场景：nvidia glm 端点死亡日（2026-11-20），模型级熔断 open、全部流量由
// 兜底规则透明接管，但首页毫无提示——用户「key 全绿却大量走兜底」的困惑
// 由此而来。此处把 open/half_open 熔断顶到仪表盘。
// 键名（provider::model[::key_id]）原样展示，不翻译。

/// 首页警示数据：open 优先、failure_count 降序；全 closed / 无数据 → None。
#[derive(Clone, Debug, PartialEq)]
pub struct BreakerAlert {
    pub open: Vec<(String, u64)>,
    pub half_open: Vec<(String, u64)>,
}

pub fn breaker_alert(circuits: Option<&Vec<CircuitView>>) -> Option<BreakerAlert> {
    let list = circuits?;
    let row = |state: &str| -> Vec<(String, u64)> {
        let mut v: Vec<(String, u64)> = list
            .iter()
            .filter(|c| c.state == state)
            .map(|c| (c.key.clone(), c.failure_count))
            .collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        v
    };
    let (open, half_open) = (row("open"), row("half_open"));
    if open.is_empty() && half_open.is_empty() {
        None
    } else {
        Some(BreakerAlert { open, half_open })
    }
}

/// 警示卡：红=已打开，琥珀=半开探测中；不推测是否已切到兜底。只读展示，
/// 重置/强制操作留在「可靠性」页（单一控制点，不在首页重复）。
fn breaker_alert_card(ui: &mut Ui, alert: &BreakerAlert) {
    Frame::new()
        .fill(if graphite(ui) { GRAPHITE_ALERT } else { Color32::from_rgb(0xFF, 0xF2, 0xF2) })
        .stroke(Stroke::new(1.0, if graphite(ui) { GRAPHITE_ALERT_BORDER } else { Color32::from_rgb(0xFE, 0xCA, 0xCA) }))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(14))
        .show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            status_dot(ui, ink(ui, RED));
            ui.label(
                RichText::new(i18n::t("模型级熔断开启中"))
                    .strong()
                    .color(ink(ui, RED)),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new(i18n::t(
                        "详情与重置见「可靠性」页",
                    ))
                    .small()
                    .color(ink(ui, TEXT_MUTED)),
                );
            });
        });
        ui.add_space(6.0);
        for (key, n) in &alert.open {
            ui.horizontal(|ui| {
                ui.label(RichText::new(i18n::t("已打开")).small().color(ink(ui, RED)));
                ui.label(RichText::new(key).small().strong());
                ui.label(
                    RichText::new(format!("{}{}", i18n::t("连败"), n))
                        .small()
                        .color(ink(ui, RED)),
                );
            });
        }
        for (key, n) in &alert.half_open {
            ui.horizontal(|ui| {
                ui.label(RichText::new(i18n::t("半开探测中")).small().color(ink(ui, AMBER)));
                ui.label(RichText::new(key).small().strong());
                ui.label(
                    RichText::new(format!("{}{}", i18n::t("连败"), n))
                        .small()
                        .color(ink(ui, AMBER)),
                );
            });
        }
    });
}


#[cfg(test)]
pub(crate) mod compact_layout_test_support {
    use super::*;

    pub(crate) fn text(shapes:&[egui::epaint::ClippedShape],label:&str)->Rect {
        text_in(shapes,label,None)
    }

    pub(crate) fn text_in(shapes:&[egui::epaint::ClippedShape],label:&str,panel:Option<Rect>)->Rect {
        fn find(shape:&egui::Shape, clip:Rect,label:&str,panel:Option<Rect>)->Option<Rect> {
            match shape {
                egui::Shape::Text(t) if t.galley.text()==label => {
                    let bounds=t.galley.rect.translate(t.pos.to_vec2());
                    if panel.is_some_and(|p|!p.expand(1.0).contains_rect(bounds)) { return None; }
                    assert!(!t.galley.elided,"elided required text: {label}");
                    assert!(clip.expand(1.0).contains_rect(bounds),"clipped required text: {label}; {bounds:?} vs {clip:?}");
                    Some(bounds)
                }
                egui::Shape::Vec(shapes)=>shapes.iter().find_map(|s|find(s,clip,label,panel)),
                _=>None,
            }
        }
        shapes.iter().find_map(|s|find(&s.shape,s.clip_rect,label,panel)).unwrap_or_else(||panic!("required text missing: {label}"))
    }

    // Inspect the actual painted card frame, not just viewport or title position.
    pub(crate) fn card(shapes:&[egui::epaint::ClippedShape],title:&str,dark:bool)->Rect {
        let title_bounds=text(shapes,title);
        let fill=if dark {g::CARD}else{CARD};
        fn find(shape:&egui::Shape,title:Rect,fill:Color32,best:&mut Option<Rect>) {
            match shape {
                egui::Shape::Rect(r) if r.fill==fill && r.rect.contains_rect(title) => {
                    let area=|rect:Rect|rect.width()*rect.height();
                    if best.is_none_or(|b|area(r.rect)<area(b)) { *best=Some(r.rect); }
                }
                egui::Shape::Vec(shapes)=>{for s in shapes {find(s,title,fill,best);}}
                _=>(),
            }
        }
        let mut best=None;
        for shape in shapes {find(&shape.shape,title_bounds,fill,&mut best);}
        best.unwrap_or_else(||panic!("painted card missing: {title}"))
    }

    pub(crate) fn no_overlap(first:Rect,second:Rect,paired:bool) {
        if paired {
            assert!(first.right()<=second.left()+1.0 && (first.top()-second.top()).abs()<8.0,
                "desktop panels overlap/misalign: {first:?}, {second:?}");
        } else {
            assert!(first.bottom()<=second.top()+1.0 && (first.left()-second.left()).abs()<12.0,
                "stacked panels overlap/misalign: {first:?}, {second:?}");
        }
    }

    pub(crate) fn in_card(panel:Rect,text:Rect) {
        assert!(panel.expand(1.0).contains_rect(text),"text outside own card: {text:?} / {panel:?}");
    }
}

#[cfg(test)]
mod hourly_token_tests {
    use super::*;
    fn hour(hour: &str, prompt_tokens: Option<u64>, completion_tokens: Option<u64>) -> HourView {
        HourView { hour:hour.into(), requests:1, errors:0, prompt_tokens, completion_tokens }
    }
    #[test]
    fn resource_details_pair_on_desktop_and_stack_narrow_in_both_themes() {
        use super::compact_layout_test_support as layout;
        let snap=Snapshot {version:"fixture".into(),total_requests:303_000_000,
            providers:vec![crate::gateway::ProviderView {name:"provider-with-a-long-production-channel-identity".into(),computed_status:"healthy".into(),..Default::default()}],
            ..Default::default()};
        let rtk=RtkView {enabled:true,attempted:403_000_000,replaced:100_000_000,
            unchanged_or_failed:303_000_000,saved_chars:1_303_000_000,elapsed_ms:1500,requests:83_000_000};
        for dark in [false,true] {
            for (width,paired) in [(1600.0,true),(1280.0,true),(900.0,false),(500.0,false)] {
                let ctx=egui::Context::default();
                theme::apply_light(&ctx);
                theme::set_graphite(&ctx,dark);
                let frame=ctx.run_ui(egui::RawInput {screen_rect:Some(Rect::from_min_size(Pos2::ZERO,Vec2::new(width,1200.0))),..Default::default()},|ui| {
                    g::scope(ui,|ui|resource_details(ui,&snap,Some(&rtk)));
                });
                let health=layout::card(&frame.shapes,i18n::t("健康快照"),dark);
                let compression=layout::card(&frame.shapes,i18n::t("RTK 压缩累计统计"),dark);
                layout::no_overlap(health,compression,paired);
                for label in ["403,000,000","303,000,000","1,303,000,000","1.5s"] {
                    layout::in_card(compression,layout::text(&frame.shapes,label));
                }
            }
        }
    }

    #[test]
    fn long_channel_and_model_labels_keep_status_and_token_value_visible() {
        use super::compact_layout_test_support as layout;
        let provider="very-long-production-channel-with-an-explicit-provider-identity";
        let model="organization/very-long-reasoning-model-name-extended-production-variant";
        let snap=Snapshot {ok:true,providers:vec![crate::gateway::ProviderView {name:provider.into(),
            computed_status:"healthy".into(),..Default::default()}],..Default::default()};
        let usage=UsageView {models:vec![crate::gateway::ModelUsage {model_id:model.into(),provider:provider.into(),
            total_tokens:303_456_789,requests:123_456,..Default::default()}],..Default::default()};
        for dark in [false,true] {
            for width in [1600.0,900.0] {
                let ctx=egui::Context::default();
                theme::apply_light(&ctx);
                theme::set_graphite(&ctx,dark);
                let frame=ctx.run_ui(egui::RawInput {screen_rect:Some(Rect::from_min_size(Pos2::ZERO,Vec2::new(width,800.0))),..Default::default()},|ui| {
                    g::scope(ui,|ui|{
                        channel_overview(ui,&snap);
                        ui.add_space(8.0);
                        model_distribution(ui,Some(&usage));
                    });
                });
                let channels=layout::card(&frame.shapes,i18n::t("渠道健康"),dark);
                let models=layout::card(&frame.shapes,i18n::t("模型分布"),dark);
                layout::no_overlap(channels,models,false);
                let (status,_)=provider_status_meta("healthy");
                layout::text_in(&frame.shapes,status,Some(channels));
                layout::text_in(&frame.shapes,&fmt_tokens(Some(303_456_789)),Some(models));
                assert_eq!(usage.models[0].model_id,model);
                assert_eq!(usage.models[0].provider,provider);
            }
        }
    }

    #[test]
    fn rtk_ratio_is_replaced_attempts_not_character_savings() {
        assert_eq!(rtk_effective_attempt_ratio(10, 4), "40.0%");
        assert_eq!(rtk_effective_attempt_ratio(10, 0), "0.0%");
        assert_eq!(rtk_effective_attempt_ratio(0, 0), "—");
        assert_eq!(rtk_effective_attempt_ratio(1, 2), "—");
    }
    #[test]
    fn hourly_chart_distinguishes_measured_zero_unknown_overflow_and_repeated_hour() {
        let rows = [
            hour("2026-11-01 00:00:00",Some(0),Some(0)),
            hour("2026-11-01 01:00:00",Some(80),Some(10)),
            hour("2026-11-01 01:00:00",Some(0),Some(0)),
            hour("2026-11-01 02:00:00",Some(100),Some(3)),
            hour("2026-11-01 03:00:00",Some(2),None),
            hour("2026-11-01 04:00:00",Some(u64::MAX),Some(1)),
        ];
        assert_eq!(hour_token_buckets(&rows), [
            HourTokenBucket::Known { input:0,output:0,total:0 },
            HourTokenBucket::AmbiguousLocalHour,
            HourTokenBucket::AmbiguousLocalHour,
            HourTokenBucket::Known { input:100,output:3,total:103 },
            HourTokenBucket::Unknown,
            HourTokenBucket::Inconsistent,
        ]);
        assert!(hour_token_buckets(&[]).is_empty());
    }
}

#[cfg(test)]
mod token_composition_tests {
    use super::*;

    #[test]
    fn usage_source_composition_preserves_legacy_residual_and_measured_zero() {
        let v = |total, reported, estimated| token_composition(Some(total), Some(reported), Some(estimated));
        // Same amounts as Core's mixed-source daily ledger fixture.
        assert_eq!(v(138, 80, 50), TokenComposition::Valid { unclassified: 8 });
        assert_eq!(v(8, 0, 0), TokenComposition::Valid { unclassified: 8 });
        assert_eq!(v(130, 80, 50), TokenComposition::Valid { unclassified: 0 });
        assert_eq!(v(0, 0, 0), TokenComposition::Valid { unclassified: 0 });
        assert_eq!(v(1, 2, 0), TokenComposition::Inconsistent);
        assert_eq!(v(u64::MAX, u64::MAX, 1), TokenComposition::Inconsistent);
        assert_eq!(token_composition(None, Some(0), Some(0)), TokenComposition::Unavailable);
        assert_eq!(token_composition(Some(8), None, Some(0)), TokenComposition::Unavailable);
        assert_eq!(token_composition(Some(8), Some(0), None), TokenComposition::Unavailable);
    }

    #[test]
    fn usage_composition_notice_labels_both_languages() {
        assert_eq!(unclassified_source_label(true), "来源未分类");
        assert_eq!(unclassified_source_label(false), "Source unclassified");
        assert_eq!(composition_anomaly_label(true), "用量构成不一致，无法显示占比。");
        assert_eq!(composition_anomaly_label(false), "Usage breakdown is inconsistent; shares unavailable.");
    }
}

#[cfg(test)]
mod breaker_alert_tests {
    use super::*;

    fn cv(key: &str, state: &str, n: u64) -> CircuitView {
        CircuitView { key: key.into(), state: state.into(), failure_count: n }
    }

    #[test]
    fn none_when_no_data_or_all_closed() {
        assert_eq!(breaker_alert(None), None);
        assert_eq!(breaker_alert(Some(&vec![])), None);
        let all_closed = vec![cv("a::m", "closed", 2), cv("b::m", "closed", 0)];
        assert_eq!(breaker_alert(Some(&all_closed)), None);
    }

    #[test]
    fn collects_open_sorted_by_failures_desc() {
        let list = vec![
            cv("low::m", "open", 3),
            cv("hi::m", "open", 9),
            cv("mid::m", "closed", 1),
        ];
        let a = breaker_alert(Some(&list)).unwrap();
        assert_eq!(a.open, vec![("hi::m".into(), 9), ("low::m".into(), 3)]);
        assert!(a.half_open.is_empty());
    }

    #[test]
    fn collects_half_open_and_keeps_both_buckets() {
        let list = vec![
            cv("probe::m", "half_open", 4),
            cv("dead::m", "open", 7),
        ];
        let a = breaker_alert(Some(&list)).unwrap();
        assert_eq!(a.open, vec![("dead::m".into(), 7)]);
        assert_eq!(a.half_open, vec![("probe::m".into(), 4)]);
    }
}
