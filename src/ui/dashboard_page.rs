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

fn dashboard_scroll(ui: &mut Ui, render: impl FnOnce(&mut Ui)) {
    if !short_surface(ui) { return widgets::page(ui,render); }
    // Same page frame and floating-scroll policy, visibly discoverable on
    // a short monitoring window without making the entire layout wider.
    widgets::page_frame(ui).show(ui,|ui| {
        let mut scroll=crate::theme::readable_floating_scroll();
        scroll.floating_width=5.0;
        scroll.floating_allocated_width=3.0;
        ui.style_mut().spacing.scroll=scroll;
        egui::ScrollArea::vertical().auto_shrink([false,false])
            .scroll_bar_visibility(egui::containers::scroll_area::ScrollBarVisibility::AlwaysVisible)
            .show(ui,render);
    });
}

fn page(ui: &mut Ui, render: impl FnOnce(&mut Ui)) {
    if !graphite(ui) { return dashboard_scroll(ui, render); }
    Frame::new().fill(g::BG).show(ui, |ui| {
        g::scope(ui, |ui| dashboard_scroll(ui,render));
    });
}

// Use the visible clip, not available_height (unbounded inside the page
// scroll area). The regular desktop layout and palette remain unchanged.
fn short_surface(ui: &Ui) -> bool {
    ui.ctx().viewport_rect().height() <= 640.0
}

fn card(ui: &mut Ui, render: impl FnOnce(&mut Ui)) {
    // Explicit one-shot panel height set only by the reference dashboard row.
    // The real renderer still determines content height if it needs more room.
    let min_id=egui::Id::new("dashboard_reference_panel_height");
    let min_h=ui.ctx().data_mut(|d| {
        let h=d.get_temp::<f32>(min_id).unwrap_or(0.0);
        d.insert_temp(min_id,0.0_f32);
        h
    });
    if min_h>0.0 {
        // The enclosing reference lane already owns the exact card rectangle.
        // Adding a Frame minimum after laying out contents inflated the row.
        render(ui);
        return;
    }
    if short_surface(ui) {
        Frame::new()
            .fill(if graphite(ui) {g::CARD} else {CARD})
            .stroke(Stroke::new(1.0, ink(ui, BORDER)))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::symmetric(12, 7))
            .show(ui, render);
        return;
    }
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

/// Human duration: 37193s -> 10.3h, 21814ms -> 21.8s; small values keep ms/s.
fn fmt_duration_ms(ms:u64)->String{
    if ms>=3_600_000 {format!("{:.1}h",ms as f64/3_600_000.0)}
    else if ms>=60_000 {format!("{:.1}m",ms as f64/60_000.0)}
    else if ms>=1_000 {format!("{:.1}s",ms as f64/1_000.0)}
    else {format!("{ms}ms")}
}

fn section_title(ui: &mut Ui, title: &str, hint: &str) {
    if short_surface(ui) {
        ui.label(RichText::new(title).size(14.0).strong().color(ink(ui, TEXT)));
        if !hint.is_empty() { muted(ui, hint); }
        return;
    }
    if !graphite(ui) { return widgets::section_title(ui, title, hint); }
    ui.label(RichText::new(title).size(15.0).strong().color(g::TEXT));
    if !hint.is_empty() { muted(ui, hint); }
}

fn page_header(ui: &mut Ui, title: &str, render: impl FnOnce(&mut Ui)) {
    widgets::page_header_with(ui, title, "", 20.0, ink(ui, TEXT), ink(ui, TEXT_MUTED), render);
    ui.add_space(2.0);
}

fn refresh_button(ui: &mut Ui, label: &str) -> egui::Response {
    // Black/white Primary in both themes (never blue).
    let dark=graphite(ui);
    ui.add(egui::Button::new(RichText::new(label).color(if dark {g::CARD}else{Color32::WHITE}).strong())
        .fill(if dark {g::TEXT}else{Color32::from_gray(32)})
        .stroke(Stroke::new(1.0, if dark {g::TEXT}else{Color32::from_gray(32)}))
        .corner_radius(CornerRadius::same(7)))
}

fn segmented(ui: &mut Ui, labels: &[&str], active: usize) -> usize {
    let dark=graphite(ui);
    let primary=if dark {g::TEXT}else{Color32::from_gray(32)};
    let on_primary=if dark {g::CARD}else{Color32::WHITE};
    let mut selected = active;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        for (index, label) in labels.iter().enumerate() {
            let current = index == active;
            let control = egui::Button::new(RichText::new(*label).size(12.0)
                    .color(if current { on_primary } else { ink(ui,TEXT_MUTED) }))
                .fill(if current { primary } else if dark {g::CARD}else{CARD})
                .stroke(Stroke::new(1.0, if current { primary } else { ink(ui,BORDER) }))
                .min_size(Vec2::new(44.0, 28.0))
                .corner_radius(CornerRadius::same(7));
            if ui.add(control).clicked() { selected = index; }
        }
    });
    selected
}

fn metric_strip(ui: &mut Ui, width: f32, ratio: f32, color: Color32) {
    let short = short_surface(ui);
    if !graphite(ui) && !short {
        widgets::metric_strip(ui, width, ratio, color);
        return;
    }
    let height = if short { 8.0 } else { 10.0 };
    let (box_rect, _) = ui.allocate_exact_size(Vec2::new(width.max(1.0), height), Sense::hover());
    let track = Rect::from_center_size(box_rect.center(), Vec2::new(box_rect.width(), 4.0));
    ui.painter().rect_filled(track, 2.0, if graphite(ui) {g::RAISED} else {SECONDARY});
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

#[derive(Clone,Copy,PartialEq,Eq)]
enum DashboardJump { Models, Channels, Activity, Resources }

fn dashboard_jump_menu(ui:&mut Ui, current:Option<&UsageView>, has_resources:bool, target:&mut Option<DashboardJump>) {
    let has_channels=current.is_some_and(|view|!view.models.is_empty());
    ui.menu_button(hourly_tr("图表定位 ↓","Jump to ↓"),|ui| {
        for (section,title,enabled) in [
            (DashboardJump::Models,hourly_tr("模型排行 / Top12","Model rankings / Top12"),true),
            (DashboardJump::Channels,hourly_tr("渠道用量 Top 3","Channel usage Top 3"),has_channels),
            (DashboardJump::Activity,hourly_tr("活跃度 / 热力图","Activity / heatmap"),true),
            (DashboardJump::Resources,hourly_tr("资源","Resources"),has_resources),
        ] {
            if ui.add_enabled(enabled,egui::Button::new(title)).clicked() {
                *target=Some(section);
                ui.close();
            }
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
    show_with_live(ui, snap, usage, history, loading, usage_err, usage_loaded_at,
        err, circuits, range, heat, rtk, None)
}

pub(crate) fn show_with_live(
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
    live: Option<crate::ui::live_flow_page::LivePreview>,
) -> (bool, bool, bool) {
    let mut refresh = false;
    let mut range_changed = false;
    let mut heat_changed = false;
    // Preserve the shared page's floating scrollbar; keep only the selected
    // usage scope and actionable gateway state above the fold.
    page(ui, |ui| {
        let short = short_surface(ui);
        let mut jump=None;
        // Wide resources already live in the KPI/RTK strip, not a foldout.
        let wide_resources=ui.available_width()>=1160.0;
        let has_resources=!wide_resources||snap.ok||rtk.is_some();
        let inline_period = (short && ui.available_width() >= 700.0) || ui.available_width() >= 1160.0;
        if inline_period {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(i18n::t("仪表盘")).size(if short {17.0} else {20.0}).strong().color(ink(ui,TEXT)));
                ui.add_space(4.0);
                range_changed = range_bar(ui, range, true);
                if !short {
                    // Gateway connection state lives in the top bar only;
                    // do not duplicate it beside the dashboard title.
                    if !snap.ok {ui.colored_label(ink(ui,TEXT_MUTED),hourly_tr("状态未确认","State unavailable"));}
                    if snap.ok {
                        let affected=snap.providers.iter().filter(|p|matches!(p.computed_status.as_str(),"unhealthy"|"exhausted"|"degraded")).count();
                        muted(ui,&format!("{} {}",hourly_tr("待处理","Attention"),affected));
                    }
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if refresh_button(ui, i18n::t("刷新")).clicked() { refresh = true; }
                    if short { dashboard_jump_menu(ui,usage.filter(|view|view.range==*range),has_resources,&mut jump); }
                    if loading { muted(ui, i18n::t("加载中…")); }
                });
            });
        } else {
            page_header(ui, i18n::t("仪表盘"), |ui| {
                if refresh_button(ui, i18n::t("刷新")).clicked() { refresh = true; }
                if short { dashboard_jump_menu(ui,usage.filter(|view|view.range==*range),has_resources,&mut jump); }
                if loading { muted(ui, i18n::t("加载中…")); }
            });
        }
        if let Some(e) = err {
            err_banner(ui, e);
            ui.add_space(8.0);
        }
        let alert=breaker_alert(circuits);
        if !inline_period { range_changed = range_bar(ui, range, false); }
        ui.add_space(if short {2.0} else {8.0});
        let usage = usage.filter(|view| view.range == *range);
        if let Some(e) = usage_err {
            ui.colored_label(ink(ui, AMBER), i18n::t("读取失败")).on_hover_text(i18n::tf("用量读取失败：{}", &[&e]));
        }
        let resource_anchor=Rect::from_min_size(ui.next_widget_position(),Vec2::new(1.0,24.0));
        if loading && usage.is_none() {
            muted(ui, i18n::t("正在读取所选范围…"));
        } else if ui.available_width()>=760.0 && (snap.ok || usage.is_some()) {
            let mut stats=Vec::new();
            if let Some(view)=usage { stats.extend(usage_cards(view)); }
            if snap.ok { stats.extend(gateway_cards(snap)); }
            if ui.available_width()>=1160.0 || short { reference_kpis(ui,usage,snap,history,*range); }
            else { dashboard_kpi_band(ui,&stats); }
        } else {
            metric_grid(ui, usage);
        }
        if ui.available_width()>=760.0 && snap.ok && usage.is_none() && loading {
            if ui.available_width()>=1160.0 || short { reference_kpis(ui,None,snap,history,*range); }
            else { dashboard_kpi_band(ui,&gateway_cards(snap)); }
        }
        let (changed,target) = dashboard_blocks(ui, snap, *range, usage, history,
            usage_loaded_at, rtk, heat, live,jump,alert.as_ref());
        heat_changed=changed;
        // Resolve only after all nested list/heatmap scroll areas have
        // completed, so the target is consumed by the outer page scroll.
        let target=target.or_else(|| (jump==Some(DashboardJump::Resources)&&wide_resources&&snap.ok).then_some(resource_anchor));
        if let Some(target)=target { ui.scroll_to_rect(target,Some(Align::Min)); }
    });
    (refresh, range_changed, heat_changed)
}

// Only layout changes here: every panel retains its original renderer and
// authoritative data source. A 900-wide window uses two lanes; below that
// width a single lane preserves readable labels instead of squeezing tables.
fn dashboard_blocks(
    ui: &mut Ui,
    snap: &Snapshot,
    range: DashboardRange,
    usage: Option<&UsageView>,
    history: &crate::gateway::UsageHistory,
    usage_loaded_at: Option<std::time::Instant>,
    rtk: Option<&RtkView>,
    _heat: &mut HeatRange,
    live: Option<crate::ui::live_flow_page::LivePreview>,
    jump: Option<DashboardJump>,
    alert:Option<&BreakerAlert>,
) -> (bool,Option<Rect>) {
    let resource_scope = egui::Id::new("dashboard_resource_foldout_scope");
    let width = ui.available_width();
    let gap = ui.spacing().item_spacing.x;
    let heat_changed = false;
    let target=std::cell::Cell::new(None);
    let anchor=|ui:&Ui,section:DashboardJump| {
        if jump==Some(section) {
            target.set(Some(Rect::from_min_size(ui.next_widget_position(),Vec2::new(1.0,24.0))));
        }
    };
    let models=|ui:&mut Ui| {
        anchor(ui,DashboardJump::Models);
        model_distribution(ui,usage);
        anchor(ui,DashboardJump::Channels);
        channel_usage_top(ui,usage);
    };
    let status=|ui:&mut Ui| {
        if snap.ok { health_snapshot(ui,snap); ui.add_space(6.0); }
    };
    let resources=|ui:&mut Ui,wide:bool,default_open:bool| {
        anchor(ui,DashboardJump::Resources);
        resource_foldout(ui,resource_scope,snap,rtk,snap.ok,wide,default_open,
            jump==Some(DashboardJump::Resources));
    };
    // The primary signal is the actual live topology, not a KPI card wall.
    // Use explicit rows and natural measured heights, never fake padding.
    if width >= 1160.0 {
        // 12/24 reference: four headline cards, three independent panels
        // across the second and third row. No hero or full-height side rail.
        let available=width-gap*2.0;
        let middle_h=(ui.clip_rect().height()*0.38).clamp(270.0,338.0);
        ui.horizontal_top(|ui| {
            reference_lane(ui,available*(1.18/3.25),middle_h,|ui| {
                reference_trend_panel(ui,range,usage,history,usage_loaded_at);
            });
            reference_lane(ui,available*(1.02/3.25),middle_h,|ui| {
                anchor(ui,DashboardJump::Activity);
                anchor(ui,DashboardJump::Resources);
                reference_activity_summary(ui,history,usage.filter(|u|u.range==DashboardRange::Day),rtk,false);
            });
            reference_lane(ui,available*(1.05/3.25),middle_h,|ui| {
                reference_anomaly_panel(ui,snap,alert,live,None);
            });
        });
        ui.add_space(8.0);
        let bottom_h=(ui.clip_rect().height()*0.40).clamp(300.0,360.0);
        ui.horizontal_top(|ui| {
            reference_lane(ui,available*(1.05/3.3),bottom_h,|ui| {
                anchor(ui,DashboardJump::Models);
                anchor(ui,DashboardJump::Channels);
                reference_rank_panel(ui,usage);
            });
            reference_lane(ui,available*(1.0/3.3),bottom_h,|ui| {
                channel_monitor_with_usage(ui,snap,None,true,usage);
            });
            reference_lane(ui,available*(1.25/3.3),bottom_h,|ui| {
                reference_live_panel(ui,live,snap);
            });
        });
        // v6 single-screen: no trailing activity card; the 30-day block
        // above is the homepage activity view. Year heatmap lives in
        // Analytics as a secondary section.
     } else if width >= 760.0 {
        let short=short_surface(ui);
        if short {
            let total=width-gap*2.0;
            ui.horizontal_top(|ui| {
                reference_lane(ui,total*(0.92/3.18),164.0,|ui| {
                    reference_trend_panel(ui,range,usage,history,usage_loaded_at);
                });
                reference_lane(ui,total*(0.98/3.18),164.0,|ui| {
                    anchor(ui,DashboardJump::Activity);
                    reference_activity_summary(ui,history,None,None,true);
                });
                reference_lane(ui,total*(1.28/3.18),164.0,|ui| {
                    reference_anomaly_panel(ui,snap,alert,live,None);
                });
            });
            ui.add_space(3.0);
            ui.horizontal_top(|ui| {
                reference_lane(ui,total/3.0,104.0,|ui| reference_model_summary(ui,usage));
                reference_lane(ui,total/3.0,104.0,|ui| reference_health_summary(ui,snap));
                reference_lane(ui,total/3.0,104.0,|ui| reference_key_summary(ui,snap));
            });
            ui.add_space(8.0);
            reference_short_live(ui,live);
            ui.add_space(6.0);
            // The compact first screen summarizes; all original views and
            // their existing interactive lists remain available below it.
            usage_overview(ui,range,usage,history,usage_loaded_at);
            channel_monitor_with_usage(ui,snap,alert,false,usage);
        } else {
            live_overview_sized(ui,live,Some(128.0));
            ui.add_space(3.0);
            dashboard_trends(ui,range,history);
            ui.add_space(3.0);
            let lane=(width-gap)*0.5;
            ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(Vec2::new(lane,0.0),Layout::top_down(Align::Min),|ui| {
                    usage_overview(ui,range,usage,history,usage_loaded_at);
                });
                ui.allocate_ui_with_layout(Vec2::new(lane,0.0),Layout::top_down(Align::Min),|ui| {
                    channel_monitor_with_usage(ui,snap,alert,false,usage);
                });
            });
        }
        let lane=(width-gap)*0.5;
        ui.add_space(8.0);
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(Vec2::new(lane,0.0),Layout::top_down(Align::Min),|ui| {
                anchor(ui,DashboardJump::Models);
                model_distribution(ui,usage);
            });
            ui.allocate_ui_with_layout(Vec2::new(lane,0.0),Layout::top_down(Align::Min),|ui| {
                anchor(ui,DashboardJump::Channels);
                channel_usage_top(ui,usage);
                ui.add_space(6.0);
                status(ui);
            });
        });
        if !short {
            // Narrow/tall: compressed 30-day activity card (full heatmap
            // stays in Analytics); anchor keeps jump menu working.
            ui.add_space(8.0);
            anchor(ui,DashboardJump::Activity);
            section_card(ui,|ui| reference_activity_summary(ui,history,None,None,true));
        }
        ui.add_space(8.0);
        anchor(ui,DashboardJump::Resources);
        resource_foldout(ui,resource_scope,snap,rtk,snap.ok,true,!short_surface(ui)&&(snap.ok||rtk.is_some()),
            jump==Some(DashboardJump::Resources));
    } else {
        live_overview(ui, live);
        ui.add_space(4.0);
        dashboard_trends(ui,range,history);
        ui.add_space(4.0);
        channel_monitor_with_usage(ui,snap,alert,false,usage);
        ui.add_space(8.0);
        usage_overview(ui, range, usage, history, usage_loaded_at);
        ui.add_space(8.0);
        models(ui);
        ui.add_space(8.0);
        anchor(ui,DashboardJump::Activity);
        section_card(ui,|ui| reference_activity_summary(ui,history,None,None,true));
        ui.add_space(8.0);
        status(ui);
        resources(ui,false,false);
    }
    (heat_changed,target.get())
}

// Three distinct observations, never a simulated end-to-end delivery graph.

fn reference_short_live(ui:&mut Ui,live:Option<crate::ui::live_flow_page::LivePreview>) {
    section_card(ui,|ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(hourly_tr("实时流摘要","Live flow")).strong());
            if let Some(s)=live {
                for label in [format!("{} {}",hourly_tr("在途","In flight"),s.active_attempts),
                    format!("{} {}",hourly_tr("上游返回","Upstream"),s.upstream_recent),
                    format!("{} {}",hourly_tr("下游入队","Enqueue"),s.downstream_recent)] {
                    ui.label(RichText::new(label).small());
                }
                muted(ui,&format!("{:.1}s",s.age_ms as f64 /1000.0));
                ui.label(RichText::new(format!("{} {}",hourly_tr("等待","Waiting"),s.waiting_requests)).small());
                ui.label(RichText::new(format!("{} {}",hourly_tr("保留失败","Retained failures"),s.failed_requests_retained)).small());
            } else {muted(ui,hourly_tr("未确认","Unavailable"));}
        });
    });
}

fn reference_lane(ui:&mut Ui,width:f32,min_h:f32,render:impl FnOnce(&mut Ui)) {
    let (rect,_)=ui.allocate_exact_size(Vec2::new(width,min_h),Sense::hover());
    ui.painter().rect_filled(rect,8.0,if graphite(ui){g::CARD}else{CARD});
    ui.painter().rect_stroke(rect,8.0,Stroke::new(1.0,ink(ui,BORDER)),egui::StrokeKind::Inside);
    let short=short_surface(ui);
    let inner=rect.shrink(if short{5.0}else{10.0});
    let mut child=ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(Layout::top_down(Align::Min)));
    child.set_clip_rect(child.clip_rect().intersect(inner));
    child.spacing_mut().item_spacing.y=if short {1.0}else{2.0};
    if short {child.spacing_mut().interact_size.y=17.0;}
    let id=egui::Id::new("dashboard_reference_panel_height");
    child.ctx().data_mut(|d|d.insert_temp(id,1.0_f32));
    render(&mut child);
    child.ctx().data_mut(|d|d.insert_temp(id,0.0_f32));
}

// The reference card wall is exactly four equally weighted pairs. Values
// are selected from the same authoritative usage/runtime DTOs; no historical
// latency percentiles or fallbacks are manufactured from live observations.
fn reference_kpis(ui:&mut Ui,usage:Option<&UsageView>,snap:&Snapshot,
    history:&crate::gateway::UsageHistory,range:DashboardRange) {
    let u=usage.map(usage_cards);
    let (buckets,_,_,_)=trend_scope(history,range);
    let gap=ui.spacing().item_spacing.x;
    let w=(ui.available_width()-gap*3.0)/4.0;
    let short=short_surface(ui);
    ui.horizontal_top(|ui| {
        for i in 0..4 {
            let (r,_)=ui.allocate_exact_size(Vec2::new(w,if short {76.0}else{96.0}),Sense::hover());
            ui.painter().rect_filled(r,8.0,if graphite(ui){g::CARD}else{CARD});
            ui.painter().rect_stroke(r,8.0,Stroke::new(1.0,ink(ui,BORDER)),egui::StrokeKind::Inside);
            // Reserve the chart band before laying out labels, irrespective of
            // font metrics, long values, or the short-window breakpoint.
            let inner=r.shrink(if short {7.0}else{10.0});
            // v6: sparkline is a small right-side area chart (~124x34),
            // not a full-width bottom strip; text column stays compact.
            let graph_h=if short {24.0}else{34.0};
            let graph_w=(if short {84.0_f32}else{124.0_f32}).min(inner.width()*0.40);
            let graph=Rect::from_min_max(Pos2::new(inner.right()-graph_w,inner.bottom()-graph_h),inner.right_bottom());
            let body=Rect::from_min_max(inner.left_top(),Pos2::new(graph.left()-8.0,inner.bottom()));
            // Use measured painted slots instead of a horizontal Layout whose
            // minimum interact height can exceed the clipped text body.
            let title_h=15.0;
            let value_h=if short {(body.height()-title_h-14.0).max(16.0)}else{30.0};
            let title=Rect::from_min_size(body.min,Vec2::new(body.width(),title_h));
            let value=Rect::from_min_size(Pos2::new(body.left(),title.bottom()),Vec2::new(body.width(),value_h));
            let sub=Rect::from_min_max(Pos2::new(body.left(),value.bottom()),body.max);
            if i<3 {
                let index=[1,3,0][i];
                let label=[i18n::t("请求数"),i18n::t("成功率"),i18n::t("总 Token")][i];
                let label_rect=title;
                reference_kpi_text(ui,label_rect,label,11.0,false,ink(ui,TEXT_MUTED));
                if let Some(a)=u.as_ref() {
                    let (_,number,secondary,_)=&a[index];
                    let display=if i==0 {kpi_abbreviation(number).unwrap_or_else(||number.clone())}else{number.clone()};
                    let exact=if i==2 {usage.map(|v|fmt_num(v.summary.total_tokens)).unwrap_or_else(||number.clone())}else{number.clone()};
                    reference_kpi_text(ui,value,&display,if short {21.0}else{30.0},true,ink(ui,TEXT));
                    ui.interact(value,ui.id().with(("reference_kpi_value",i)),Sense::hover()).on_hover_text(exact);
                    if i==1 {
                        let error_rect=sub;
                        let left=Rect::from_min_size(error_rect.min,Vec2::new(error_rect.width()*0.27,error_rect.height()));
                        reference_kpi_text(ui,left,i18n::t("错误"),11.0,false,ink(ui,TEXT_MUTED));
                        reference_kpi_text(ui,Rect::from_min_max(Pos2::new(left.right(),left.top()),error_rect.max),&a[2].1,12.0,true,ink(ui,a[2].3));
                    }else if i==0 && !secondary.is_empty() {
                        let display=usage.map(|v| {let exact=fmt_num(v.summary.success);i18n::tf("{} 次成功",&[&kpi_abbreviation(&exact).unwrap_or(exact)])}).unwrap_or_else(||secondary.clone());
                        reference_kpi_text(ui,sub,&display,11.0,false,ink(ui,TEXT_MUTED));
                        ui.interact(sub,ui.id().with("reference_success_exact"),Sense::hover()).on_hover_text(secondary);
                    }else if i==2 && range==DashboardRange::Day {
                        if let Some(v)=usage {
                            let pairs=[(i18n::t("上游实报"),fmt_num(v.summary.reported_tokens)),(i18n::t("本地估算"),fmt_num(v.summary.estimated_tokens))];
                            for (j,(label,number)) in pairs.iter().enumerate() {
                                let x=sub.left()+sub.width()*j as f32/2.0;
                                let w=sub.width()/2.0;
                                reference_kpi_text(ui,Rect::from_min_size(Pos2::new(x,sub.top()),Vec2::new(w*0.38,sub.height())),label,11.0,false,ink(ui,TEXT_MUTED));
                                let metric=Rect::from_min_size(Pos2::new(x+w*0.38,sub.top()),Vec2::new(w*0.62,sub.height()));
                                reference_kpi_text(ui,metric,&kpi_abbreviation(number).unwrap_or_else(||number.clone()),12.0,true,ink(ui,TEXT));
                                ui.interact(metric,ui.id().with(("reference_token_exact",j)),Sense::hover()).on_hover_text(number);
                            }
                        }
                    }else if i==2 {
                        reference_kpi_text(ui,sub,secondary,11.0,false,ink(ui,TEXT_MUTED));
                    }
                }else{reference_kpi_text(ui,value,"—",20.0,true,ink(ui,TEXT_MUTED));}
            }else if snap.ok {
                reference_kpi_text(ui,title,hourly_tr("健康渠道","Healthy channels"),11.0,false,ink(ui,TEXT_MUTED));
                reference_kpi_text(ui,value,&format!("{} / {}",snap.healthy_count(),snap.providers.len()),if short {21.0}else{30.0},true,ink(ui,TEXT));
                let resources=gateway_cards(snap);
                ui.interact(value,ui.id().with("reference_health_resources"),Sense::hover()).on_hover_text(resources.iter().map(|(label,v,_,_)|format!("{label} {v}")).collect::<Vec<_>>().join(" · "));
                if short {
                    let summary=resources.iter().take(3).map(|(label,number,_,_)|format!("{label} {number}")).collect::<Vec<_>>().join(" · ");
                    reference_kpi_text(ui,sub,&summary,10.0,false,ink(ui,TEXT_MUTED));
                }else {
                    for (j,(label,number,_,_)) in resources.iter().enumerate() {
                        let w=sub.width()/4.0;
                        let x=sub.left()+w*j as f32;
                        reference_kpi_text(ui,Rect::from_min_size(Pos2::new(x,sub.top()),Vec2::new(w*0.53,sub.height())),label,11.0,false,ink(ui,TEXT_MUTED));
                        reference_kpi_text(ui,Rect::from_min_size(Pos2::new(x+w*0.53,sub.top()),Vec2::new(w*0.47,sub.height())),number,12.0,true,ink(ui,TEXT));
                    }
                }
            }else{
                reference_kpi_text(ui,title,i18n::t("当前网关状态未确认"),12.0,false,ink(ui,TEXT_MUTED));
            }
            let mut footer=ui.new_child(egui::UiBuilder::new().max_rect(graph).layout(Layout::top_down(Align::Min)));
            footer.set_clip_rect(footer.clip_rect().intersect(graph));
            footer.spacing_mut().item_spacing.y=0.0;
            if i<3 {
                reference_kpi_sparkline(&mut footer,&buckets,i,graph.width(),graph_h);
                if i==1 {
                    // Success-rate mini chart plots error counts, not the
                    // rate itself — label it explicitly, not only on hover.
                    let tag=Rect::from_min_size(graph.min,Vec2::new(graph.width(),11.0));
                    reference_kpi_text(ui,tag,hourly_tr("错误数","Errors"),9.0,false,ink(ui,RED));
                }
            }else if snap.ok {
                reference_health_bar(&mut footer,snap,if short {10.0}else{16.0});
            }
        }
    });
    ui.add_space(if short {3.0}else{7.0});
}

// Exact text bounds are measured using the active theme's font atlas.
fn reference_kpi_text(ui:&Ui,r:Rect,text:&str,size:f32,mono:bool,color:Color32) {
    if r.width()<=2.0 || r.height()<=2.0 || text.is_empty(){return;}
    let p=ui.painter_at(r);
    let font=|s|if mono {egui::FontId::monospace(s)}else{egui::FontId::proportional(s)};
    let mut g=p.layout_no_wrap(text.to_owned(),font(size),color);
    let mut fitted=size;
    while (g.size().x>r.width()-1.0 || g.size().y>r.height()-1.0) && fitted>5.0 {
        fitted=(fitted*0.88).max(5.0);
        g=p.layout_no_wrap(text.to_owned(),font(fitted),color);
    }
    let pos=Pos2::new(r.left(),r.center().y-g.size().y/2.0);
    p.galley(pos,g,color);
}

fn reference_health_bar(ui:&mut Ui,snap:&Snapshot,height:f32) {
    let mut n=[0usize;6];
    for p in &snap.providers {
        n[match p.computed_status.as_str(){"healthy"=>0,"degraded"=>1,"exhausted"=>2,"unhealthy"=>3,"disabled"=>4,_=>5}]+=1;
    }
    let total=snap.providers.len();
    let (r,hit)=ui.allocate_exact_size(Vec2::new(ui.available_width(),height),Sense::hover());
    ui.painter().rect_filled(r,2.0,ink(ui,BORDER));
    if total>0 {
        let mut x=r.left();
        for (count,color) in n.into_iter().zip([GREEN,AMBER,AMBER,RED,GRAY,TEXT_MUTED]) {
            if count==0{continue;}
            let w=r.width()*count as f32/total as f32;
            ui.painter().rect_filled(Rect::from_min_size(Pos2::new(x,r.top()),Vec2::new(w,height)),0.0,ink(ui,color));
            x+=w;
        }
    }
    hit.on_hover_text(format!("{} {}  {} {}  {} {}  {} {}  {} {}  {} {}",
        i18n::t("健康"),n[0],i18n::t("降级"),n[1],i18n::t("耗尽"),n[2],i18n::t("异常"),n[3],i18n::t("禁用"),n[4],i18n::t("未知"),n[5]));
}
fn reference_kpi_sparkline(ui:&mut Ui,buckets:&[DashboardTrendBucket],kind:usize,width:f32,height:f32) {
    let get=|b:&DashboardTrendBucket|->Option<f64>{match kind{
        0=>b.requests.map(|n|n as f64),
        // Success-rate card plots bucket error counts (true 0-based
        // scale), not a near-100% ratio pinned to the top.
        1=>b.errors.map(|n|n as f64),
        _=>b.token.and_then(|(a,z)|a.checked_add(z)).map(|n|n as f64)
    }};
    let (r,hit)=ui.allocate_exact_size(Vec2::new(width.max(1.0),height),Sense::hover());
    let p=ui.painter_at(r);
    let color=ink(ui,TEXT);
    let fill=color.gamma_multiply(0.13);
    let ceiling=buckets.iter().filter_map(get).fold(0.0_f64,f64::max);
    let observed_min=buckets.iter().filter_map(get).fold(f64::INFINITY,f64::min);
    if !observed_min.is_finite() {
        p.text(r.center(),egui::Align2::CENTER_CENTER,hourly_tr("暂无趋势","No trend data"),egui::FontId::proportional(10.0),ink(ui,TEXT_MUTED));
        return;
    }
    // Success ratios near 100% would be indistinguishable on a full 0–100%
    // axis. Use a bounded, explicitly disclosed local axis (at least 0.1pp).
    let (lower,upper)=(0.0,ceiling.max(1.0));
    p.line_segment([r.left_bottom(),r.right_bottom()],Stroke::new(1.0,ink(ui,BORDER)));
    // A bucket is a discrete measurement, not an interpolated time sample.
    // Draw its measured level for the full bucket width, with a vertical step
    // only between two known adjacent buckets. Unknowns remain true gaps.
    let n=buckets.len().max(1) as f32;
    let step=r.width()/n;
    let mut previous_y=None;
    for (i,b) in buckets.iter().enumerate(){
        let left=r.left()+step*i as f32;
        let right=(left+step).min(r.right());
        let y=get(b).map(|v|r.bottom()-2.0-(r.height()-4.0)*((v-lower)/(upper-lower)) as f32);
        if let Some(y)=y {
            p.rect_filled(Rect::from_min_max(Pos2::new(left,y),Pos2::new(right,r.bottom())),0.0,fill);
            p.line_segment([Pos2::new(left,y),Pos2::new(right,y)],Stroke::new(1.8,color));
            if let Some(before)=previous_y {p.line_segment([Pos2::new(left,before),Pos2::new(left,y)],Stroke::new(1.8,color));}
        }
        previous_y=y;
    }
    let scope=if kind==1 {format!("{} 0 – {}",hourly_tr("错误数纵轴","Error-count Y axis"),fmt_num(upper as u64))}
        else {format!("0 – {}",fmt_num(upper as u64))};
    let hint=if let Some(pos)=hit.hover_pos() {
        let index=((((pos.x-r.left())/r.width()).clamp(0.0,1.0)*n).floor() as usize).min(buckets.len().saturating_sub(1));
        buckets.get(index).map(|b| {
            let value=match kind {
                0=>b.requests.map(fmt_num),
                1=>b.errors.map(|n|format!("{} {}",hourly_tr("错误","Errors"),fmt_num(n))),
                _=>b.token.and_then(|(a,z)|a.checked_add(z)).map(fmt_num),
            }.unwrap_or_else(||hourly_tr("未知","Unknown").to_owned());
            format!("{} · {}\n{}",b.label,value,scope)
        }).unwrap_or(scope)
    }else{scope};
    hit.on_hover_text(format!("{}\n{}",hint,hourly_tr("独立历史快照，未知段断开","Independent history receipt; unknown gaps not joined")));
}

fn reference_sparkline(ui:&mut Ui,buckets:&[DashboardTrendBucket],errors:bool,width:f32,height:f32) {
    let get=|b:&DashboardTrendBucket|if errors{b.errors}else{b.requests};
    let peak=buckets.iter().filter_map(get).max();
    let scale=peak.unwrap_or(0).max(1);
    let (r,resp)=ui.allocate_exact_size(Vec2::new(width,height),Sense::hover());
    let painter=ui.painter_at(r);
    let mut prev=None;
    let n=buckets.len().saturating_sub(1).max(1) as f32;
    let color=if errors{ink(ui,RED)}else{ink(ui,TEXT_MUTED)};
    for (i,b) in buckets.iter().enumerate() {
        let point=get(b).map(|v|Pos2::new(r.left()+r.width()*i as f32/n,r.bottom()-2.0-(r.height()-4.0)*v as f32/scale as f32));
        if let (Some(before),Some(after))=(prev,point){painter.line_segment([before,after],Stroke::new(1.4,color));}
        prev=point;
    }
    resp.on_hover_text(format!("{} · {}",if errors {hourly_tr("错误峰值","Error peak")}else{hourly_tr("请求峰值","Request peak")},peak.map(fmt_num).unwrap_or_else(||"—".into())));
}

fn trend_input_color(ui:&Ui)->Color32{if graphite(ui){Color32::from_rgb(0x5b,0x7f,0xb8)}else{Color32::from_rgb(0x2f,0x5f,0x8f)}}
fn trend_output_color(ui:&Ui)->Color32{if graphite(ui){Color32::from_rgb(0xf2,0xc1,0x4e)}else{Color32::from_rgb(0xb8,0x6a,0x00)}}
fn reference_trend_panel(ui:&mut Ui,range:DashboardRange,_usage:Option<&UsageView>,
    history:&crate::gateway::UsageHistory,_loaded:Option<std::time::Instant>) {
    section_card(ui,|ui| {
        let (buckets,age,loading,failed)=trend_scope(history,range);
        // Keep each legend entry intact and the caveat in its own row.
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(hourly_tr("Token 趋势","Token trend")).size(15.0).strong());
            muted(ui,if range==DashboardRange::Day{hourly_tr("近24h 独立","Last 24h independent")}else{range.label()});
            for (label,color) in [(hourly_tr("输入","Input"),trend_input_color(ui)),(hourly_tr("输出","Output"),trend_output_color(ui))] {
                ui.horizontal(|ui| {
                    let (sw,_)=ui.allocate_exact_size(Vec2::new(10.0,10.0),Sense::hover());
                    ui.painter().rect_filled(sw,2.0,color);
                    ui.colored_label(ink(ui,TEXT),label);
                });
            }
        });
        ui.horizontal_wrapped(|ui| {
            muted(ui,hourly_tr("空缺 = 未知 · 基线 = 零","Gap = unknown · baseline = zero"));
            if let Some(t)=age {muted(ui,&format!("{}s",t.elapsed().as_secs()));}
        });
        if failed {ui.colored_label(ink(ui,AMBER),hourly_tr("读取失败","Read failed"));}
        else if loading {ui.spinner();}
        if buckets.is_empty() {
            muted(ui,hourly_tr("暂无趋势记录","No trend records"));
        } else {
            let width=ui.available_width();
            let (r,_)=ui.allocate_exact_size(Vec2::new(width,if short_surface(ui){72.0}else{224.0}),Sense::hover());
            let p=ui.painter_at(r);
            let font=egui::FontId::monospace(10.0);
            let plot=Rect::from_min_max(r.left_top()+Vec2::new(48.0,16.0),r.right_bottom()-Vec2::new(2.0,19.0));
            let peak=buckets.iter().filter_map(|b|b.token.and_then(|(a,z)|a.checked_add(z))).max().unwrap_or(0).max(1);
            // Default peak truncation: cap axis at the 90th-percentile
            // bucket (min peak/4) so one spike does not flatten the rest;
            // truncated bars are marked and labelled with the true value.
            let mut sorted=buckets.iter().filter_map(|b|b.token.and_then(|(a,z)|a.checked_add(z))).collect::<Vec<_>>();
            sorted.sort_unstable();
            let p90=sorted.get(sorted.len()*9/10).copied().unwrap_or(peak);
            let axis_peak=p90.max(peak/4).min(peak).max(1);
            let truncated=axis_peak<peak;
            let step=plot.width()/buckets.len() as f32;
            let levels=if short_surface(ui){2}else{4};
            for level in 0..=levels {
                let fraction=level as f32/levels as f32;
                let y=plot.bottom()-fraction*plot.height();
                p.hline(plot.left()..=plot.right(),y,Stroke::new(1.0,ink(ui,BORDER)));
                p.text(Pos2::new(plot.left()-4.0,y),egui::Align2::RIGHT_CENTER,
                    fmt_tokens(Some((axis_peak as f64*fraction as f64) as u64)),font.clone(),ink(ui,TEXT_MUTED));
            }
            for (i,b) in buckets.iter().enumerate() {
                let x=plot.left()+step*(i as f32+0.5);
                let bar=(step*0.68).clamp(0.2,15.0);
                let y=|v:u64|plot.bottom()-plot.height()*((v.min(axis_peak)) as f64/axis_peak as f64) as f32;
                if let Some((a,z))=b.token.filter(|(a,z)|a.checked_add(*z).is_some()) {
                    if a>0 {p.rect_filled(Rect::from_min_max(Pos2::new(x-bar/2.0,y(a)),Pos2::new(x+bar/2.0,plot.bottom())),0.0,trend_input_color(ui));}
                    if z>0 && a<axis_peak {p.rect_filled(Rect::from_min_max(Pos2::new(x-bar/2.0,y(a+z)),Pos2::new(x+bar/2.0,y(a))),0.0,trend_output_color(ui));}
                    if truncated && a+z>axis_peak {
                        // Break mark + true value above the capped bar.
                        p.line_segment([Pos2::new(x-bar/2.0,plot.top()+5.0),Pos2::new(x+bar/2.0,plot.top()+1.0)],Stroke::new(1.5,ink(ui,AMBER)));
                        p.text(Pos2::new(x.clamp(plot.left()+22.0,plot.right()-22.0),plot.top()-1.0),egui::Align2::CENTER_BOTTOM,
                            fmt_tokens(Some(a+z)),font.clone(),ink(ui,AMBER));
                    }
                    if a==0&&z==0 {p.vline(x,plot.bottom()-2.0..=plot.bottom(),Stroke::new(1.0,ink(ui,TEXT_MUTED)));}
                }else {p.circle_filled(Pos2::new(x,plot.top()+2.0),1.1,ink(ui,TEXT_MUTED));}
                let hit=Rect::from_center_size(Pos2::new(x,plot.center().y),Vec2::new(step,plot.height()));
                let number=|v:Option<u64>|v.map(fmt_num).unwrap_or_else(||"—".to_owned());
                ui.interact(hit,ui.id().with(("reference_token_bucket",i)),Sense::hover()).on_hover_text(format!("{}\n{} {}\n{} {}\n{} {}\n{} {}",
                    b.label,hourly_tr("输入","Input"),number(b.token.map(|v|v.0)),
                    hourly_tr("输出","Output"),number(b.token.map(|v|v.1)),hourly_tr("请求","Requests"),number(b.requests),
                    hourly_tr("错误","Errors"),number(b.errors)));
            }
            let known=buckets.iter().filter_map(|b|b.token.and_then(|(a,z)|a.checked_add(z))).collect::<Vec<_>>();
            if !known.is_empty() {
                let mean=known.iter().map(|n|*n as f64).sum::<f64>()/known.len() as f64;
                let y=plot.bottom()-plot.height()*((mean.min(axis_peak as f64))/axis_peak as f64) as f32;
                let mut x=plot.left();
                while x<plot.right(){p.hline(x..=(x+5.0).min(plot.right()),y,Stroke::new(1.0,ink(ui,AMBER)));x+=9.0;}
                ui.interact(Rect::from_min_max(Pos2::new(plot.left(),y-3.0),Pos2::new(plot.right(),y+3.0)),ui.id().with("reference_mean"),Sense::hover()).on_hover_text(format!("{} {}",hourly_tr("已知桶均值","Observed bucket mean"),fmt_num(mean as u64)));
            }
            for (i,b) in buckets.iter().enumerate() {
                let max_labels=if short_surface(ui){3}else{6};
                let labels=buckets.len().div_ceil(max_labels).max(1);
                if i%labels!=0 && i+1!=buckets.len(){continue;}
                let x=plot.left()+step*(i as f32+0.5);
                let label=if range==DashboardRange::Day{b.label.get(11..16).unwrap_or(&b.label)}else{b.label.get(5..).unwrap_or(&b.label)};
                if i+1==buckets.len() && i%labels!=0 {continue;}
                p.text(Pos2::new(x.clamp(plot.left()+15.0,plot.right()-15.0),r.bottom()-1.0),egui::Align2::CENTER_BOTTOM,label,font.clone(),ink(ui,TEXT_MUTED));
            }
        }
        if !short_surface(ui) && range!=DashboardRange::Day {
            // Requests/errors remain separately scaled, as the summary
            // cannot substitute for history or a rolling process counter.
            ui.horizontal(|ui| {
                muted(ui,hourly_tr("请求","Requests"));
                let w=(ui.available_width()*0.40).max(12.0);
                if !buckets.is_empty(){reference_sparkline(ui,&buckets,false,w,28.0);}
                muted(ui,hourly_tr("错误","Errors"));
                let w=ui.available_width().max(8.0);
                if !buckets.is_empty(){reference_sparkline(ui,&buckets,true,w,28.0);}
            });
        }
    });
}

fn reference_activity_summary(ui:&mut Ui,history:&crate::gateway::UsageHistory,
    usage:Option<&UsageView>,rtk:Option<&RtkView>,compact:bool) {
    reference_month_activity(ui,history,if compact{68.0}else{110.0},true);
    if compact{return;}
            ui.separator();
            ui.label(RichText::new(i18n::t("今日 Token 构成")).size(12.0).strong());
            if let Some(u)=usage {
                let sum=&u.summary;
                let composition=token_composition(Some(sum.total_tokens),Some(sum.reported_tokens),Some(sum.estimated_tokens));
                let mut parts=vec![(i18n::t("上游实报"),sum.reported_tokens,TEXT_MUTED),(i18n::t("本地估算"),sum.estimated_tokens,GRAY)];
                if let TokenComposition::Valid{unclassified}=&composition {
                    if *unclassified>0 {parts.push((unclassified_source_label(i18n::is_zh()),*unclassified,AMBER));}
                }
                for (label,value,color) in parts {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(label).small().color(ink(ui,TEXT_MUTED)));
                        ui.with_layout(Layout::right_to_left(Align::Center),|ui| {
                            ui.label(RichText::new(fmt_num(value)).monospace().small());
                            if matches!(composition,TokenComposition::Valid{..}) {
                                metric_strip(ui,ui.available_width().clamp(4.0,85.0),value as f32/sum.total_tokens.max(1) as f32,color);
                            }
                        });
                    });
                }
                if !matches!(composition,TokenComposition::Valid{..}) {ui.colored_label(ink(ui,RED),composition_anomaly_label(i18n::is_zh()));}

            } else {muted(ui,i18n::t("暂无用量记录"));}

    if let Some(r)=rtk {
        ui.separator();
        ui.horizontal_wrapped(|ui|{
            for (label,value) in [
                (hourly_tr("RTK 压缩尝试","RTK compression attempts"),fmt_num(r.attempted)),
                (hourly_tr("未变化/失败","Unchanged/failed"),fmt_num(r.unchanged_or_failed)),
                (hourly_tr("节省字符","Saved chars"),fmt_num(r.saved_chars)),
                (hourly_tr("耗时","Elapsed"),fmt_duration_ms(r.elapsed_ms))
            ] {
                muted(ui,label);
                let display=kpi_abbreviation(&value).unwrap_or_else(||value.clone());
                ui.label(RichText::new(display).small().monospace()).on_hover_text(value);
            }
        });
    }
}

fn reference_model_summary(ui:&mut Ui,usage:Option<&UsageView>) {
    section_title(ui,hourly_tr("Top 模型","Top models"),"");
    let Some(u)=usage else {muted(ui,"—");return;};
    let mut rows:Vec<_>=u.models.iter().collect();
    rows.sort_by_key(|m|std::cmp::Reverse(m.total_tokens));
    let peak=rows.first().map(|m|m.total_tokens).unwrap_or(0).max(1);
    for m in rows.into_iter().take(3) {
        let v=fmt_tokens(Some(m.total_tokens));
        let width=ui.available_width();
        let gap=ui.spacing().item_spacing.x;
        let font=egui::FontId::monospace(11.0);
        let value_w=ui.painter().layout_no_wrap(v.clone(),font,ink(ui,TEXT)).size().x+4.0;
        ui.horizontal(|ui|{
            let bar_w=(width*0.16).clamp(12.0,45.0);
            dashboard_aligned_cell(ui,(width-value_w-bar_w-gap*2.0).max(1.0),21.0,false,
                Label::new(RichText::new(&m.model_id).small()).truncate()).on_hover_text(&m.model_id);
            metric_strip(ui,bar_w,m.total_tokens as f32/peak as f32,TEXT_MUTED);
            dashboard_aligned_cell(ui,value_w,21.0,true,
                Label::new(RichText::new(v).small().monospace())).on_hover_text(fmt_num(m.total_tokens));
        });
    }
}
fn reference_health_summary(ui:&mut Ui,snap:&Snapshot) {
    section_title(ui,hourly_tr("渠道健康摘要","Channel health summary"),"");
    if !snap.ok{muted(ui,"—");return;}
    let mut rows:Vec<_>=snap.providers.iter().collect();
    rows.sort_by_key(|p|match p.computed_status.as_str(){"unhealthy"=>0,"exhausted"=>1,"degraded"=>2,"unknown"=>3,"disabled"=>4,_=>5});
    for p in rows.into_iter().take(3){dense_channel_row(ui,p,false,18.0);}
    reference_health_bar(ui,snap,5.0);
}
fn reported_count(value:Option<u64>)->String { value.map(fmt_num).unwrap_or_else(||"—".into()) }
fn reference_key_summary(ui:&mut Ui,snap:&Snapshot) {
    section_title(ui,hourly_tr("Key 池","Key pool"),"");
    if !snap.ok{muted(ui,"—");return;}
    let counts=snap.reported_key_counts();
    ui.label(RichText::new(format!("{} / {}",reported_count(counts.available),reported_count(counts.total))).monospace().size(24.0).strong())
        .on_hover_text(hourly_tr("— 表示未知或计数证据不一致","— means unknown or inconsistent counts"));
    muted(ui,hourly_tr("可用 / 总数","Available / total"));
    if let Some(ratio)=counts.ratio(){metric_strip(ui,ui.available_width(),ratio,GREEN);}
}
fn reference_anomaly_panel(ui:&mut Ui,snap:&Snapshot,alert:Option<&BreakerAlert>,
    live:Option<crate::ui::live_flow_page::LivePreview>,rtk:Option<&RtkView>) {
    section_card(ui,|ui| {
        // The seven exception rows and both metric rows must coexist in
        // the fixed-height reference card. Do not inherit tall button rows.
        let short=short_surface(ui);
        if !short {
            ui.spacing_mut().interact_size.y=16.0;
            ui.spacing_mut().item_spacing.y=2.0;
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(hourly_tr("异常待处理","Exceptions")).size(15.0).strong());
            if snap.ok {
                let count=snap.providers.iter().filter(|p|matches!(p.computed_status.as_str(),"unhealthy"|"exhausted"|"degraded")).count();
                ui.colored_label(ink(ui,if count>0{AMBER}else{TEXT_MUTED}),fmt_num(count as u64));
            }
        });
        if !snap.ok {muted(ui,i18n::t("当前网关状态未确认"));}
        else {
            let mut rows:Vec<_>=snap.providers.iter().filter(|p|matches!(p.computed_status.as_str(),"unhealthy"|"exhausted"|"degraded")).collect();
            rows.sort_by_key(|p|match p.computed_status.as_str(){"unhealthy"=>0,"exhausted"=>1,_=>2});
            if rows.is_empty(){muted(ui,hourly_tr("无已确认异常渠道","No confirmed unhealthy channels"));}
            let limit=if short_surface(ui){2}else{7};
            for p in rows.iter().take(limit) {
                ui.horizontal(|ui| {
                    let (state,color)=provider_status_meta(&p.computed_status);
                    status_dot(ui,ink(ui,color));
                    ui.add(Label::new(RichText::new(&p.name).size(if short{14.0}else{12.0}).strong()).truncate()).on_hover_text(&p.name);
                    ui.with_layout(Layout::right_to_left(Align::Center),|ui| {ui.colored_label(ink(ui,color),state);});
                });
            }
            if rows.len()>limit && !short_surface(ui) {muted(ui,&format!("{} {}",hourly_tr("另有异常","More exceptions"),rows.len()-limit));}
        }
        if let Some(l)=live {
            ui.separator();
            let metrics=[
                (hourly_tr("采样在途","Sample active"),fmt_num(l.active_requests as u64)),
                (hourly_tr("等待态","Waiting"),fmt_num(l.waiting_requests as u64)),
                (hourly_tr("有效输出","Useful output"),fmt_num(l.active_useful_output_observed as u64)),
                (hourly_tr("下游入队","Enqueue"),fmt_num(l.downstream_recent as u64)),
                (hourly_tr("采样首包P95","Sample first data P95"),l.sample_first_data_p95_ms.map(fmt_duration_ms).unwrap_or_else(||"—".into())),
                (hourly_tr("保留失败","Retained failures"),fmt_num(l.failed_requests_retained as u64)),
            ];
            let sparse=snap.ok && snap.providers.iter().filter(|p|matches!(p.computed_status.as_str(),"unhealthy"|"exhausted"|"degraded")).count()<=1;
            ui.columns(3,|cols| {
                for (i,col) in cols.iter_mut().enumerate(){
                    for (label,value) in metrics.iter().skip(i).step_by(3) {
                        let short=short_surface(col);
                        if sparse && !short {
                            // Few/no exceptions: label+value on one line,
                            // no tall empty metric block.
                            col.horizontal(|col| {
                                col.add(Label::new(RichText::new(*label).size(11.0).color(ink(col,TEXT_MUTED))).truncate()).on_hover_text(*label);
                                col.label(RichText::new(value).monospace().size(15.0).strong());
                            });
                        } else {
                            col.add(Label::new(RichText::new(*label).size(if short {9.5}else{11.0}).color(ink(col,TEXT_MUTED))).truncate()).on_hover_text(*label);
                            col.label(RichText::new(value).monospace().size(if short {14.0}else{20.0}).strong());
                        }
                    }
                }
            });
            muted(ui,&format!("{} {:.1}s",hourly_tr("采样年龄","Sample age"),l.age_ms as f64/1000.0));
            // Fill sparse anomaly card with recent failure groups (same
            // live snapshot; success events have no source and are not listed).
            if sparse && !short {
                let fails:Vec<_>=l.groups.iter().flatten().filter(|g|g.failures>0).collect();
                if !fails.is_empty() {
                    ui.separator();
                    muted(ui,hourly_tr("最近失败（采样）","Recent failures (sample)"));
                    for g in fails {
                        ui.horizontal(|ui| {
                            status_dot(ui,ink(ui,RED));
                            ui.add(Label::new(RichText::new(g.name()).size(12.0)).truncate()).on_hover_text(g.name());
                            ui.with_layout(Layout::right_to_left(Align::Center),|ui| {
                                ui.colored_label(ink(ui,RED),format!("{} {}",hourly_tr("失败","Failed"),g.failures));
                            });
                        });
                    }
                }
            }
            if l.dropped>0 {muted(ui,&format!("{} {}",hourly_tr("丢弃记录","Dropped records"),l.dropped));}
        }
        // Expanding circuit details must not cover any live metric. Keep
        // the existing disclosure reachable via a bounded internal scroll.
        if !short {if let Some(a)=alert {
            let height=ui.available_height().max(18.0);
            egui::ScrollArea::vertical().id_salt("reference_breaker_details").max_height(height)
                .auto_shrink([false,true]).show(ui,|ui| {
                    breaker_alert_disclosure(ui,a,ink(ui,if a.open.is_empty(){AMBER}else{RED}));
                });
        }}
        if rtk.is_some() {
            ui.separator();
            rtk_card_body(ui,rtk);
        }
    });
}

fn live_overview(ui: &mut Ui, live: Option<crate::ui::live_flow_page::LivePreview>) {
    live_overview_sized(ui,live,None);
}

fn live_overview_sized(ui: &mut Ui, live: Option<crate::ui::live_flow_page::LivePreview>, canvas_height:Option<f32>) {
    section_card(ui,|ui| live_overview_body(ui,live,canvas_height,true));
}

fn reference_live_panel(ui:&mut Ui,live:Option<crate::ui::live_flow_page::LivePreview>,snap:&Snapshot) {
    section_card(ui,|ui| {
        live_overview_body(ui,live,Some(168.0),false);
        if snap.ok {
            ui.separator();
            let counts=snap.reported_key_counts();
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(hourly_tr("Key 池","Key pool")).size(14.0).strong());
                ui.label(RichText::new(format!("{} {}",hourly_tr("可用","Available"),reported_count(counts.available))).monospace().color(ink(ui,if counts.available.is_some(){GREEN}else{TEXT_MUTED})))
                    .on_hover_text(hourly_tr("— 表示未知或计数证据不一致","— means unknown or inconsistent counts"));
                muted(ui,&format!("{} {}",hourly_tr("总数","Total"),reported_count(counts.total)));
            });
            if let Some(ratio)=counts.ratio() {metric_strip(ui,ui.available_width(),ratio,GREEN);}
        }
    });
}

fn live_overview_body(ui:&mut Ui,live:Option<crate::ui::live_flow_page::LivePreview>,canvas_height:Option<f32>,detail:bool) {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(hourly_tr("实时流摘要", "Live flow")).size(14.0).strong())
                .on_hover_text(hourly_tr("采样内三类请求观测；不表示同一请求完整交付",
                    "Three observations from sampled requests, not one end-to-end delivery"));
            if let Some(s) = live {
                muted(ui, &format!("{:.1}s", s.age_ms as f64 / 1000.0));
            } else {
                muted(ui, hourly_tr("未确认", "Unavailable"));
            }
        });
        let Some(s) = live else { return; };
        let width = ui.available_width();
        if width>=460.0 && !short_surface(ui) && s.groups.iter().any(Option::is_some) {
            draw_live_group_links(ui,&s,canvas_height.unwrap_or(174.0));
            if detail {live_sample_detail(ui,&s);}
            return;
        }
        let counts = [
            format!("{} {}", hourly_tr("在途", "In flight"), s.active_attempts),
            format!("{} {}", hourly_tr("上游返回", "Upstream"), s.upstream_recent),
            format!("{} {}", hourly_tr("下游入队", "Enqueue"), s.downstream_recent),
        ];
        let nodes = [hourly_tr("下游队列", "Downstream"), "Harbor", hourly_tr("渠道", "Channels")];
        let fg=ink(ui,TEXT);
        let node_font=egui::FontId::proportional(12.0);
        let count_font=egui::FontId::proportional(11.5);
        let measure=|label:&str,font:egui::FontId| ui.painter().layout_no_wrap(label.to_owned(),font,fg).size().x;
        let left_inset=(measure(nodes[0],node_font.clone())*0.5+5.0).max(width*0.10);
        let right_inset=(measure(nodes[2],node_font.clone())*0.5+5.0).max(width*0.10);
        let left_span=width*0.5-left_inset-14.0;
        let right_span=width*0.5-right_inset-14.0;
        if width < 260.0 || left_span < measure(&counts[2],count_font.clone()) ||
            right_span < measure(&counts[0],count_font.clone()).max(measure(&counts[1],count_font.clone())) {
            // Counts are authoritative even when the diagram cannot fit a
            // long translation or large numbers. Keep each distinct label.
            ui.horizontal_wrapped(|ui| {
                for (index, text) in counts.iter().enumerate() {
                    let count=[s.active_attempts,s.upstream_recent,s.downstream_recent][index];
                    let color=if count==0 {TEXT_MUTED}else if index==0 {BLUE}else{GREEN};
                    ui.label(RichText::new(text).size(12.0).color(ink(ui,color)));
                }
            });
            return;
        }
        let node_widths=nodes.map(|label| (measure(label,node_font.clone())+24.0).max(if canvas_height.is_some(){88.0}else{52.0}));
        let compact = short_surface(ui);
        let (r, _) = ui.allocate_exact_size(Vec2::new(width,canvas_height.unwrap_or(if compact {70.0} else {96.0})), Sense::hover());
        let p = ui.painter_at(r);
        let muted_color = ink(ui, TEXT_MUTED);
        let left = r.left()+left_inset;
        let center = r.center().x;
        let right = r.right()-right_inset;
        let node_h=if compact {24.0}else{36.0};
        let node_y=r.top()+node_h*0.5;
        let dispatch_y=r.top()+(r.height()*0.38).max(node_h+6.0);
        let return_y=r.top()+(r.height()*0.71).min(r.height()-20.0);
        for (i,(x, label)) in [(left,nodes[0]),(center,nodes[1]),(right,nodes[2])].into_iter().enumerate() {
            let node_w=node_widths[i];
            let node_rect=Rect::from_center_size(Pos2::new(x,node_y),Vec2::new(node_w,node_h));
            let node_rect=node_rect.intersect(r);
            p.rect_filled(node_rect,CornerRadius::same(5),ink(ui,BORDER));
            p.text(Pos2::new(x,node_y),egui::Align2::CENTER_CENTER,label,node_font.clone(),fg);
            p.line_segment([Pos2::new(x,node_rect.bottom()),Pos2::new(x,return_y)],Stroke::new(1.0,muted_color));
        }
        // Explicit terminal spines make arrows meet their actual nodes.
        // The left side is only the downstream *queue*, not a client receipt
        // or a fabricated request dispatch. Separate the two return segments
        // at Harbor; counts may represent different sampled requests.
        for x in [center,right] {
            p.line_segment([Pos2::new(x,dispatch_y),Pos2::new(x,return_y)],Stroke::new(1.0,muted_color));
            p.circle_filled(Pos2::new(x,dispatch_y),3.0,muted_color);
        }
        for x in [left,center,right] {p.circle_filled(Pos2::new(x,return_y),3.0,muted_color);}
        let arrow = |from:f32,to:f32,row:f32,count:usize,color:Color32,label:&str,dashed:bool| {
            let start=Pos2::new(from,row);
            let end=Pos2::new(to,row);
            let line_ink=if count>0 {ink(ui,color)}else{muted_color};
            let stroke=Stroke::new(if count>0 {1.75}else{0.9},line_ink);
            let direction=(to-from).signum();
            if dashed {
                let len=(to-from).abs();
                let mut offset=0.0_f32;
                while offset<len {
                    p.line_segment([Pos2::new(from+offset*direction,row),
                        Pos2::new(from+(offset+5.0).min(len)*direction,row)],stroke);
                    offset+=8.0;
                }
            } else {p.line_segment([start,end],stroke);}
            p.line_segment([end,Pos2::new(to-6.0*direction,row-3.5)],stroke);
            p.line_segment([end,Pos2::new(to-6.0*direction,row+3.5)],stroke);
            p.text(Pos2::new((from+to)*0.5,row+5.0),egui::Align2::CENTER_TOP,label,
                count_font.clone(),line_ink);
        };
        arrow(center+5.0,right-5.0,dispatch_y,s.active_attempts,BLUE,&counts[0],false);
        arrow(right-5.0,center+5.0,return_y,s.upstream_recent,GREEN,&counts[1],true);
        arrow(center-5.0,left+5.0,return_y,s.downstream_recent,GREEN,&counts[2],true);
        if detail && !compact && width>=560.0 {
            live_sample_detail(ui,&s);
        }
}

fn draw_live_group_links(ui:&mut Ui,s:&crate::ui::live_flow_page::LivePreview,height:f32) {
    let width=ui.available_width();
    let groups=s.groups.iter().flatten().collect::<Vec<_>>();
    let (r,_)=ui.allocate_exact_size(Vec2::new(width,height),Sense::hover());
    let p=ui.painter_at(r);
    let fg=ink(ui,TEXT);
    let sub=ink(ui,TEXT_MUTED);
    let font=egui::FontId::proportional(12.0);
    let small=egui::FontId::proportional(11.0);
    let node=|rect:Rect,label:&str,caption:&str|{
        p.rect_filled(rect,CornerRadius::same(6),if graphite(ui){g::RAISED}else{SECONDARY});
        p.rect_stroke(rect,CornerRadius::same(6),Stroke::new(1.0,ink(ui,BORDER)),egui::StrokeKind::Inside);
        p.text(Pos2::new(rect.center().x,rect.top()+9.0),egui::Align2::CENTER_TOP,label,font.clone(),fg);
        p.text(Pos2::new(rect.center().x,rect.bottom()-7.0),egui::Align2::CENTER_BOTTOM,caption,small.clone(),sub);
    };
    let arrow=|a:Pos2,b:Pos2,color:Color32,active:bool,dashed:bool|{
        let c=if active {color}else{ink(ui,BORDER)};
        let stroke=Stroke::new(if active{1.8}else{1.2},c);
        let v=(b-a).normalized();
        if dashed {
            let len=(b-a).length(); let mut x=0.0_f32;
            while x<len {p.line_segment([a+v*x,a+v*(x+6.0).min(len)],stroke);x+=10.0;}
        }else {p.line_segment([a,b],stroke);}
        let n=Vec2::new(-v.y,v.x);
        p.line_segment([b,b-v*7.0+n*3.0],stroke);
        p.line_segment([b,b-v*7.0-n*3.0],stroke);
    };
    let left=Rect::from_center_size(Pos2::new(r.left()+width*0.12,r.center().y),Vec2::new(width*0.21,52.0));
    let hub=Rect::from_center_size(Pos2::new(r.left()+width*0.42,r.center().y),Vec2::new(width*0.19,52.0));
    let caption=format!("{} {}",hourly_tr("下游入队","Enqueue"),s.downstream_recent);
    node(left,hourly_tr("下游队列","Downstream"),&caption);
    node(hub,"Harbor",&format!("{} {}",hourly_tr("在途","In flight"),s.active_attempts));
    arrow(Pos2::new(hub.left(),hub.center().y),Pos2::new(left.right(),left.center().y),sub,s.downstream_recent>0,true);
    let gw=width*0.31;
    let h=40.0;
    for (i,g) in groups.iter().enumerate() {
        let y=r.top()+(i as f32+0.5)*r.height()/groups.len() as f32;
        let dest=Rect::from_center_size(Pos2::new(r.right()-gw*0.5-3.0,y),Vec2::new(gw,h));
        let label=format!("{} {}  {} {}  {} {}",hourly_tr("在途","Active"),g.active,hourly_tr("返回","Return"),g.returning,hourly_tr("派发失败","Failed attempts"),g.failures);
        let name=g.name();
        // The original label is bounded at sampling, the box clips only visual text.
        let gp=p.with_clip_rect(dest.shrink(2.0));
        p.rect_filled(dest,CornerRadius::same(6),if graphite(ui){g::RAISED}else{SECONDARY});
        p.rect_stroke(dest,CornerRadius::same(6),Stroke::new(1.0,ink(ui,if g.failures>0{AMBER}else{BORDER})),egui::StrokeKind::Inside);
        gp.text(dest.left_top()+Vec2::new(8.0,7.0),egui::Align2::LEFT_TOP,name,font.clone(),fg);
        gp.text(dest.left_bottom()+Vec2::new(8.0,-6.0),egui::Align2::LEFT_BOTTOM,&label,small.clone(),sub);
        let inbound=Pos2::new(dest.left(),y-8.0);
        let outbound=Pos2::new(dest.left(),y+8.0);
        arrow(Pos2::new(hub.right(),hub.center().y-8.0),inbound,fg,g.active>0,false);
        arrow(outbound,Pos2::new(hub.right(),hub.center().y+8.0),sub,g.returning>0,true);
        ui.interact(dest,ui.id().with(("live_overview_group",i)),Sense::hover()).on_hover_text(format!("{name}\n{label}"));
    }
    // The summary is ordinary layout content after the canvas, so it
    // never occludes any provider node or its hover target.
    ui.horizontal_wrapped(|ui| {
        for (label,value) in [
            (hourly_tr("其余组","Other groups"),s.remaining_groups),
            (hourly_tr("在途","Active"),s.active_requests),
            (hourly_tr("等待","Waiting"),s.waiting_requests),
            (hourly_tr("有效输出","Useful"),s.active_useful_output_observed),
            (hourly_tr("下游入队","Enqueue"),s.downstream_recent),
            // A failed dispatch may have been followed by a successful fallback.
            (hourly_tr("保留失败请求","Retained failed requests"),s.failed_requests_retained),
        ] {
            ui.label(RichText::new(format!("{label} {value}")).small().color(sub));
        }
    });
}

fn live_sample_detail(ui:&mut Ui,s:&crate::ui::live_flow_page::LivePreview) {
    ui.separator();
    ui.columns(4,|cols| {
        for (col,(label,value)) in cols.iter_mut().zip([
            (hourly_tr("采样在途请求","Sample active"),s.active_requests),
            (hourly_tr("等待态","Waiting"),s.waiting_requests),
            (hourly_tr("已观察有效输出","Useful output observed"),s.active_useful_output_observed),
            (hourly_tr("保留失败请求","Retained failures"),s.failed_requests_retained),
        ]) {
            col.label(RichText::new(label).size(11.0).color(ink(col,TEXT_MUTED)));
            col.label(RichText::new(fmt_num(value as u64)).monospace().size(16.0).strong());
        }
    });
    ui.horizontal_wrapped(|ui| {
        muted(ui,&format!("{} {}",hourly_tr("已观察首包","First data observed"),s.active_first_data_observed));
        if let Some(ms)=s.sample_first_data_p95_ms {muted(ui,&format!("{} {}",hourly_tr("采样首包P95","Sample first data P95"),fmt_duration_ms(ms)));}
        if s.remaining_groups>0 {muted(ui,&format!("{} {} / {} {}",hourly_tr("其余组","Other groups"),s.remaining_groups,hourly_tr("在途","Active"),s.remaining_group_active));}
        if s.unassigned_active_requests>0 {muted(ui,&format!("{} {}",hourly_tr("未归属在途","Unassigned active"),s.unassigned_active_requests));}
        if s.dropped>0 {muted(ui,&format!("{} {}",hourly_tr("丢弃记录","Dropped records"),s.dropped));}
    });
}

// There is no independent provider-total endpoint in this Dashboard DTO.
// Rank only the provider-attributed model rows actually returned for the
// selected range; never relabel Snapshot's process counters as period usage.
fn channel_usage_top(ui: &mut Ui, usage: Option<&UsageView>) {
    if usage.is_some_and(|view|!view.models.is_empty()) {
        section_card(ui,|ui| channel_usage_top_body(ui,usage));
    }
}

fn channel_usage_top_body(ui: &mut Ui, usage: Option<&UsageView>) {
    let Some(view) = usage.filter(|view| !view.models.is_empty()) else { return; };
    let mut by_provider = std::collections::BTreeMap::<&str, u64>::new();
    let mut unknown = false;
    let mut overflow = false;
    for row in &view.models {
        if row.provider.is_empty() { unknown = true; continue; }
        let total = by_provider.entry(&row.provider).or_default();
        match total.checked_add(row.total_tokens) {
            Some(value) => *total = value,
            None => { overflow = true; break; }
        }
    }
    let mut rows: Vec<_> = by_provider.into_iter().collect();
    rows.sort_by(|a,b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
        section_title(ui, hourly_tr("渠道用量 Top 3", "Channel usage Top 3"), "");
        ui.label(RichText::new(hourly_tr("仅返回的模型记录 · Token", "Returned model records only · Token"))
            .small().color(ink(ui, TEXT_MUTED)));
        if overflow || rows.is_empty() {
            muted(ui, hourly_tr("无法确认渠道用量", "Channel usage unavailable"));
            return;
        }
        if unknown { muted(ui, hourly_tr("含未归属记录", "Includes unattributed records")); }
        let max = rows.first().map(|r| r.1).unwrap_or(0).max(1) as f64;
        for (provider, value) in rows.into_iter().take(3) {
            let display = fmt_tokens(Some(value));
            ui.horizontal(|ui| {
                let number_width = ui.painter().layout_no_wrap(display.clone(),
                    egui::FontId::monospace(12.0), Color32::WHITE).size().x + 4.0;
                let bar_width=(ui.available_width()*0.20).clamp(20.0,68.0);
                let label_width = (ui.available_width() - number_width - bar_width - ui.spacing().item_spacing.x*2.0).max(1.0);
                let height=ui.spacing().interact_size.y;
                dashboard_aligned_cell(ui, label_width, height, false,
                    Label::new(RichText::new(provider).small()).truncate()).on_hover_text(provider);
                metric_strip(ui, bar_width, (value as f64 / max) as f32, TEXT_MUTED);
                ui.label(RichText::new(&display).monospace().size(12.0)).on_hover_text(fmt_num(value));
            });
        }
}


fn resource_foldout(ui:&mut Ui,scope:egui::Id,snap:&Snapshot,rtk:Option<&RtkView>,
    health_visible:bool,wide:bool,default_open:bool,jump_open:bool) {
    // Same persistent disclosure when moved between the footer and right
    // column. Default open never overwrites an already chosen state.
    ui.scope_builder(egui::UiBuilder::new().id(scope),|ui| {
        let disclosure=egui::CollapsingHeader::new(hourly_tr("资源","Resources"))
            .default_open(default_open).open(jump_open.then_some(true)).show(ui,|ui| {
                if wide && snap.ok && rtk.is_some() && health_visible && ui.available_width()>=1000.0 {
                    ui.columns(2,|panels| {
                        gateway_summary(&mut panels[0],snap);
                        rtk_card(&mut panels[1],rtk);
                    });
                } else {
                    if !wide && snap.ok {gateway_summary(ui,snap);} else if !snap.ok {muted(ui,i18n::t("当前网关状态未确认"));}
                    if snap.ok&&!health_visible {resource_details(ui,snap,rtk);}
                    else if rtk.is_some() {rtk_card(ui,rtk);}
                }
            });
        // Keep the original compact RTK status while the detail is closed;
        // never duplicate the displayed numbers when the real card is open.
        if disclosure.fully_closed() {
            if let Some(r)=rtk {
                let summary=format!("RTK · {} · {} {} / {}",
                    if r.enabled {hourly_tr("启用","Enabled")}else{hourly_tr("停用","Disabled")},
                    hourly_tr("有效/尝试","effective/attempts"),fmt_num(r.replaced),fmt_num(r.attempted));
                ui.label(RichText::new(summary).small().color(ink(ui,TEXT_MUTED)))
                    .on_hover_text(hourly_tr("累计有效尝试 / 压缩尝试（不是 Token 节省率）",
                        "Cumulative effective attempts / compression attempts (not token savings)"));
            }
        }
    });
}

// ── ③ 统计范围 ───────────────────────────────────────────────────────

/// Four summary scopes; activity heatmap has its own selector.
fn range_bar(ui: &mut Ui, range: &mut DashboardRange, inline: bool) -> bool {
    const ORDER: [DashboardRange; 3] = [
        DashboardRange::Day, DashboardRange::Week, DashboardRange::Month,
    ];
    let current = ORDER.iter().position(|item| *item == *range).unwrap_or_default();
    let labels = ORDER.map(DashboardRange::label);
    let next = if inline {
        let mut chosen=current;
        let dark=graphite(ui);
        for (index,label) in labels.iter().enumerate() {
            let selected=index==current;
            let fg=if selected {if dark {g::CARD} else {Color32::WHITE}} else {ink(ui,TEXT_MUTED)};
            let bg=if selected {ink(ui,TEXT)} else if dark {g::CARD}else{CARD};
            let stroke=if selected {ink(ui,TEXT)}else{ink(ui,BORDER)};
            if ui.add(egui::Button::new(RichText::new(*label).size(12.0).color(fg))
                .fill(bg).stroke(Stroke::new(1.0,stroke)).min_size(Vec2::new(44.0,24.0))
                .corner_radius(CornerRadius::same(6))).clicked() {chosen=index;}
        }
        chosen
    } else { segmented(ui, &labels, current) };
    if ORDER[next] != *range {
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
        if range == DashboardRange::Day {
            ui.label(RichText::new(i18n::t("今日 Token 构成")).size(14.0).strong())
                .on_hover_text(i18n::t("今日按网关本地日期统计。"));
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
                    ui.add_space(if short_surface(ui) {2.0}else{6.0});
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
    let height=if short_surface(ui) {96.0}else{124.0};
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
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


// A history trend is deliberately independent of the summary fetcher's
// successful receipt. In particular the hourly endpoint is rolling local
// hours, NOT the gateway-calendar Today summary.
#[derive(Clone, Debug, PartialEq, Eq)]
struct DashboardTrendBucket {
    label: String,
    token: Option<(u64,u64)>,
    requests: Option<u64>,
    errors: Option<u64>,
}

fn trend_day_buckets(days: &[DayView], count: usize) -> Vec<DashboardTrendBucket> {
    use chrono::NaiveDate;
    use std::collections::BTreeMap;
    // The gateway date, not the client's clock, sets the chart's right edge.
    // Missing dates and duplicate buckets must remain unknown, never zero.
    let mut by_date = BTreeMap::<NaiveDate,Option<&DayView>>::new();
    for row in days {
        if let Ok(date) = NaiveDate::parse_from_str(&row.date,"%Y-%m-%d") {
            by_date.entry(date).and_modify(|known|*known=None).or_insert(Some(row));
        }
    }
    let Some((&last,_))=by_date.last_key_value() else { return Vec::new(); };
    let count=count.min(365);
    (0..count).rev().filter_map(|offset| {
        let date=last.checked_sub_days(chrono::Days::new(offset as u64))?;
        let row=by_date.get(&date).copied().flatten();
        Some(DashboardTrendBucket {
            label:date.format("%Y-%m-%d").to_string(),
            token:row.and_then(|r|r.prompt_tokens.checked_add(r.completion_tokens)
                .map(|_|(r.prompt_tokens,r.completion_tokens))),
            requests:row.map(|r|r.requests),
            errors:row.map(|r|r.errors),
        })
    }).collect()
}

fn trend_hour_buckets(hours: &[HourView]) -> Vec<DashboardTrendBucket> {
    // Preserve the existing DST guard, including counts because the API can
    // return duplicate labels for the repeated local hour.
    let tokens=hour_token_buckets(hours);
    let first=hours.len().saturating_sub(24);
    hours[first..].iter().zip(&tokens[first..]).map(|(row,bucket)| {
        let ambiguous=*bucket==HourTokenBucket::AmbiguousLocalHour;
        DashboardTrendBucket {
            label: row.hour.clone(),
            token:match *bucket {
                HourTokenBucket::Known {input,output,..}=>Some((input,output)),
                _=>None,
            },
            requests:(!ambiguous).then_some(row.requests),
            errors:(!ambiguous).then_some(row.errors),
        }
    }).collect()
}

fn trend_scope(history:&crate::gateway::UsageHistory, range:DashboardRange)
    -> (Vec<DashboardTrendBucket>,Option<std::time::Instant>,bool,bool) {
    if range==DashboardRange::Day {
        let src=&history.hours;
        (trend_hour_buckets(src.value.as_deref().unwrap_or(&[])),src.loaded_at,src.loading,src.err.is_some())
    }else{
        let src=&history.year;
        (trend_day_buckets(src.value.as_deref().unwrap_or(&[]),range.days() as usize),
            src.loaded_at,src.loading,src.err.is_some())
    }
}

fn dashboard_trends(ui:&mut Ui,range:DashboardRange,history:&crate::gateway::UsageHistory) {
    let (buckets,loaded,loading,failed)=trend_scope(history,range);
    let short=short_surface(ui);
    // The painter contains its own one-line legend/freshness. No wrapped
    // paragraphs and no hidden second scroll area.
    Frame::new()
        .fill(if graphite(ui){g::CARD}else{CARD})
        .stroke(Stroke::new(1.0,ink(ui,BORDER)))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(10,5))
        .show(ui,|ui| {
            let width=ui.available_width();
            let height=if short {42.0}else{58.0};
            let (rect,response)=ui.allocate_exact_size(Vec2::new(width,height),Sense::hover());
            let painter=ui.painter_at(rect);
            let fg=ink(ui,TEXT);
            let sub=ink(ui,TEXT_MUTED);
            let font=egui::FontId::proportional(11.0);
            let scope=if range==DashboardRange::Day {
                hourly_tr("近24h（独立）","Last 24h (independent)").to_owned()
            }else{
                format!("{} · {}",range.label(),hourly_tr("日桶","day bins"))
            };
            let state=if failed {hourly_tr("读取失败","Read failed").to_owned()}
                else if loading {hourly_tr("加载中","Loading").to_owned()}
                else if let Some(t)=loaded{format!("{}s",t.elapsed().as_secs())}
                else{hourly_tr("未读取","Not loaded").to_owned()};
            let title=format!("{} · {} · {}",hourly_tr("趋势","Trend"),scope,state);
            painter.text(rect.left_top(),egui::Align2::LEFT_TOP,title.clone(),font.clone(),fg);
            let hint=hourly_tr("独立历史快照，非同一统计请求。输入/输出含估算，未拆分；实线请求、点划错误，各自峰值；顶边灰点为未知、基线刻度为零。",
                "Independent history receipt, not the summary request. Input/output include estimates without a source split; requests solid, errors dotted, separately scaled. Grey top dot = unknown; baseline tick = recorded zero.");
            response.on_hover_text(hint);
            if buckets.is_empty() {
                painter.text(rect.left_bottom(),egui::Align2::LEFT_BOTTOM,
                    hourly_tr("暂无趋势记录","No trend records"),font,sub);
                return;
            }
            let area=Rect::from_min_max(rect.left_top()+Vec2::new(0.0,15.0),rect.right_bottom()-Vec2::new(0.0,0.0));
            if area.width()<80.0 {return;}
            // Separate axes prevent tiny errors from becoming an invisible
            // requests-relative trace; both maxima are exposed on hover.
            let token_width=area.width()*0.54-4.0;
            let token_area=Rect::from_min_size(area.left_top(),Vec2::new(token_width,area.height()));
            let req_area=Rect::from_min_max(Pos2::new(token_area.right()+8.0,area.top()),area.right_bottom());
            let token_peak=buckets.iter().filter_map(|b|b.token.and_then(|(a,z)|a.checked_add(z))).max().unwrap_or(0).max(1);
            let req_peak=buckets.iter().filter_map(|b|b.requests).max();
            let err_peak=buckets.iter().filter_map(|b|b.errors).max();
            for part in [token_area,req_area] {
                painter.hline(part.left()..=part.right(),part.bottom()-1.0,Stroke::new(1.0,ink(ui,BORDER)));
            }
            let legend=hourly_tr("蓝/绿 输入/输出 · 实线请求/点状错误（各轴）",
                                "Blue/green input/output · solid requests/dotted errors (own axes)");
            let legend_width=painter.layout_no_wrap(legend.to_owned(),font.clone(),sub).size().x;
            let title_width=painter.layout_no_wrap(title,font.clone(),fg).size().x;
            if legend_width+title_width+10.0<width {
                painter.text(rect.right_top(),egui::Align2::RIGHT_TOP,legend,font.clone(),sub);
            }
            let unit=token_area.width()/buckets.len() as f32;
            let unit_r=req_area.width()/buckets.len() as f32;
            let y_bottom=area.bottom()-1.0;
            let plot_h=(area.height()-4.0).max(1.0);
            let y=|v:u64,peak:u64|y_bottom-(v as f64/peak as f64*plot_h as f64) as f32;
            let mut prev_req: Option<Pos2>=None;
            let mut prev_err: Option<Pos2>=None;
            let count=|v:Option<u64>|v.map(fmt_num).unwrap_or_else(||"—".to_owned());
            for (i,b) in buckets.iter().enumerate() {
                let x=token_area.left()+unit*(i as f32+0.5);
                let xr=req_area.left()+unit_r*(i as f32+0.5);
                let w=(unit*0.72).max(0.35).min(unit);
                match b.token {
                    Some((input,output))=>{
                        let mid=y(input,token_peak);
                        let top=y(input+output,token_peak);
                        if input>0 {painter.rect_filled(Rect::from_min_max(Pos2::new(x-w*0.5,mid),Pos2::new(x+w*0.5,y_bottom)),0.0,ink(ui,BLUE));}
                        if output>0 {painter.rect_filled(Rect::from_min_max(Pos2::new(x-w*0.5,top),Pos2::new(x+w*0.5,mid)),0.0,ink(ui,GREEN));}
                        if input==0&&output==0 {painter.vline(x,y_bottom-2.0..=y_bottom,Stroke::new(1.0,sub));}
                    }
                    None=>{
                        // A gap rather than an artificial zero. Dotted
                        // markers are small even for 365 daily bins.
                        painter.circle_filled(Pos2::new(x,area.top()+2.0),0.8,sub);
                    }
                }
                let req=b.requests.map(|v|Pos2::new(xr,y(v,req_peak.unwrap_or(0).max(1))));
                let err=b.errors.map(|v|Pos2::new(xr,y(v,err_peak.unwrap_or(0).max(1))));
                if let Some(at)=req {
                    if let Some(before)=prev_req {painter.line_segment([before,at],Stroke::new(1.25,ink(ui,BLUE)));}
                    else{painter.circle_filled(at,1.2,ink(ui,BLUE));}
                }
                if let Some(at)=err {
                    painter.circle_filled(at,1.2,ink(ui,RED));
                }
                prev_req=req;
                // Errors are plotted as points rather than connected through
                // absent observations. Preserve unknown discontinuities.
                if let (Some(before),Some(at))=(prev_err,err) {
                    if unit_r>=5.0 {
                        let delta=at-before;
                        let n=(delta.length()/4.0).ceil().max(1.0) as usize;
                        for j in 0..n {
                            let f=j as f32/n as f32;
                            painter.circle_filled(before+delta*f,0.7,ink(ui,RED));
                        }
                    }
                }
                prev_err=err;
                let tip=format!("{} · {} {} · {} {} · {} {} · {} {}\n{} {} / {} {}\n{}",
                    b.label,hourly_tr("输入","Input"),count(b.token.map(|t|t.0)),hourly_tr("输出","Output"),count(b.token.map(|t|t.1)),
                    hourly_tr("请求","Requests"),count(b.requests),hourly_tr("错误","Errors"),count(b.errors),
                    hourly_tr("请求峰值","Request peak"),count(req_peak),hourly_tr("错误峰值","Error peak"),count(err_peak),hint);
                for (slot,part,center,step) in [(0,token_area,x,unit),(1,req_area,xr,unit_r)] {
                    let hit=Rect::from_center_size(Pos2::new(center,part.center().y),Vec2::new(step,part.height()));
                    ui.interact(hit,ui.id().with(("dashboard_trend",slot,i)),Sense::hover()).on_hover_text(tip.clone());
                }
            }
        });
}

#[cfg(test)]
mod dashboard_trend_tests {
    use super::*;
    #[test]
    fn duration_human_format() {
        assert_eq!(fmt_duration_ms(37_193_000),"10.3h");
        assert_eq!(fmt_duration_ms(21_814),"21.8s");
        assert_eq!(fmt_duration_ms(1_500),"1.5s");
        assert_eq!(fmt_duration_ms(107),"107ms");
    }
    #[test]
    fn trend_daily_preserves_window_gap_duplicate_zero_overflow() {
        let mk=|date:&str,p:u64,c:u64|DayView{date:date.into(),prompt_tokens:p,completion_tokens:c,requests:7,errors:3,..Default::default()};
        let rows=vec![mk("2026-12-18",1,2),mk("2026-12-20",0,0),mk("2026-12-22",1,2),
            mk("2026-12-22",3,4),mk("2026-12-24",u64::MAX,1)];
        let b=trend_day_buckets(&rows,7);
        assert_eq!(b.len(),7);
        assert_eq!(b[0].label,"2026-12-18");
        assert_eq!(b[0].token,Some((1,2)));
        assert_eq!(b[1].requests,None);
        assert_eq!(b[2].token,Some((0,0)));
        assert_eq!(b[4].requests,None);
        assert_eq!(b[6].token,None);
        assert_eq!(b[6].errors,Some(3));
    }
    #[test]
    fn trend_hour_preserves_optional_token_and_repeated_hour() {
        let mk=|label:&str,p:Option<u64>|HourView{hour:label.into(),prompt_tokens:p,completion_tokens:Some(0),requests:7,errors:2};
        let b=trend_hour_buckets(&[mk("2026-12-24 01:00:00",None),mk("2026-12-24 02:00:00",Some(0)),
            mk("2026-12-24 03:00:00",Some(1)),mk("2026-12-24 03:00:00",Some(0))]);
        assert_eq!(b[0].token,None);
        assert_eq!(b[0].requests,Some(7));
        assert_eq!(b[1].token,Some((0,0)));
        assert_eq!((b[2].token,b[2].errors,b[3].requests),(None,None,None));
    }
    #[test]
    fn trend_native_legend_scope_and_compact_height() {
        for dark in [false,true] {
            for (w,h,max_height) in [(900.0,560.0,56.0),(1600.0,1000.0,72.0)] {
                let ctx=egui::Context::default();
                theme::apply_light(&ctx);
                theme::set_graphite(&ctx,dark);
                let mut history=crate::gateway::UsageHistory::new(crate::kernel::repaint::repaint_fn(||{}));
                history.year.value=Some(vec![DayView{date:"2026-12-24".into(),requests:42,errors:2,prompt_tokens:500,completion_tokens:90,..Default::default()}]);
                let frame=ctx.run_ui(egui::RawInput{screen_rect:Some(Rect::from_min_size(Pos2::ZERO,Vec2::new(w,h))),..Default::default()},|ui|{
                    g::scope(ui,|ui|{
                        let before=ui.next_widget_position().y;
                        dashboard_trends(ui,DashboardRange::Week,&history);
                        assert!(ui.next_widget_position().y-before<=max_height+ui.spacing().item_spacing.y+2.0);
                    });
                });
                let title=format!("{} · {} · {} · {}",hourly_tr("趋势","Trend"),DashboardRange::Week.label(),hourly_tr("日桶","day bins"),hourly_tr("未读取","Not loaded"));
                compact_layout_test_support::text(&frame.shapes,&title);
            }
        }
    }
}


fn channel_overview(ui: &mut Ui, snap: &Snapshot) {
    channel_monitor(ui,snap,None,false);
}

fn channel_monitor(ui:&mut Ui,snap:&Snapshot,alert:Option<&BreakerAlert>,include_snapshot:bool) {
    channel_monitor_with_usage(ui,snap,alert,include_snapshot,None);
}

fn channel_monitor_with_usage(ui:&mut Ui,snap:&Snapshot,alert:Option<&BreakerAlert>,include_snapshot:bool,usage:Option<&UsageView>) {
    section_card(ui,|ui| {
        section_title(ui,i18n::t("渠道健康"),"");
        if let Some(alert)=alert {
            let color=ink(ui,if alert.open.is_empty(){AMBER}else{RED});
            breaker_alert_disclosure(ui,alert,color);
        }
        if !snap.ok {
            muted(ui, i18n::t("当前网关状态未确认"));
            return;
        }
        if snap.providers.is_empty() {
            muted(ui,i18n::t("暂无渠道"));
            if include_snapshot {health_snapshot_body(ui,snap);}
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
        let visible_rows=if short_surface(ui) {4} else if ui.available_width()>=590.0 || (include_snapshot && ui.ctx().viewport_rect().width()>=1280.0) {12}else if include_snapshot {10}else{5};
        // Model-row attribution is a partial subtotal, never a provider total.
        // A missing provider row is unknown, not a measured zero.
        let mut attributed=std::collections::BTreeMap::<&str,Option<u64>>::new();
        if let Some(view)=usage {
            for row in &view.models {
                if row.provider.is_empty(){continue;}
                let value=attributed.entry(row.provider.as_str()).or_insert(Some(0));
                *value=value.and_then(|n|n.checked_add(row.requests));
            }
        }
        let rich=usage.is_some()&&ui.available_width()>=375.0;
        let extended=rich&&ui.available_width()>=590.0;
        if rich && !short_surface(ui) {
            ui.horizontal(|ui| {
                ui.label(RichText::new(hourly_tr("渠道 / 状态","Channel / status")).small().color(ink(ui,TEXT_MUTED)));
                ui.with_layout(Layout::right_to_left(Align::Center),|ui| {
                    if extended {
                        ui.label(RichText::new(hourly_tr("冷却余时","Cooldown")).small().color(ink(ui,TEXT_MUTED)));
                        ui.label(RichText::new(hourly_tr("在途租约","Leases")).small().color(ink(ui,TEXT_MUTED)));
                    }
                    ui.label(RichText::new(hourly_tr("归属请求","Attributed req")).small().color(ink(ui,TEXT_MUTED)))
                        .on_hover_text(hourly_tr("仅所选范围返回的模型记录，不含未归属请求。","Selected range, returned model records only; unattributed requests excluded."));
                });
            });
        }
        let show_row=|ui:&mut Ui,p:&crate::gateway::ProviderView,stacked:bool,row_h:f32| {
            if rich && !stacked {
                dense_channel_row_stats(ui,p,row_h,attributed.get(p.name.as_str()).copied().flatten(),extended);
            } else { dense_channel_row(ui,p,stacked,row_h); }
        };
        // The wide integrated health card owns twelve compact rows. Keep
        // standalone/narrow density unchanged, but do not let the default
        // interaction height consume the lower ranking row.
        if include_snapshot && visible_rows>=8 {
            ui.spacing_mut().interact_size.y=17.0;
            ui.spacing_mut().item_spacing.y=2.0;
        }
        if providers.len() > visible_rows {
            // Keep the anomaly-first sort, but let the user reach every channel.
            // Virtualized rows bound paint work even if a configuration is large.
            ui.scope_builder(egui::UiBuilder::new().id(egui::Id::new("dashboard_channel_health_rows_scope")), |ui| {
                let scroll_style = crate::theme::readable_solid_scroll();
                let stacked = ui.available_width() - scroll_style.allocated_width() < 190.0;
                ui.style_mut().spacing.scroll = scroll_style;
                if short_surface(ui) {
                    ui.spacing_mut().interact_size.y=20.0;
                    ui.spacing_mut().item_spacing.y=3.0;
                }
                let line_height = ui.spacing().interact_size.y.max(ui.text_style_height(&egui::TextStyle::Body));
                let gap = ui.spacing().item_spacing.y;
                let row_height = if stacked { line_height * 2.0 + gap } else { line_height };
                let viewport_h=row_height*visible_rows as f32+gap*(visible_rows-1) as f32;
                let layout_id=ui.id().with("dashboard_channel_scroll_geometry");
                let step=row_height+gap;
                let max_offset=(providers.len() as f32*step-gap-viewport_h).max(0.0);
                let previous=ui.ctx().data_mut(|d|d.get_temp::<(usize,f32,f32,f32,bool)>(layout_id));
                let mut scroll=egui::ScrollArea::vertical()
                    .id_salt("dashboard_channel_health_rows")
                    .max_height(viewport_h)
                    .min_scrolled_height(viewport_h)
                    .auto_shrink([false, true])
                    .scroll_bar_visibility(egui::containers::scroll_area::ScrollBarVisibility::VisibleWhenNeeded);
                if let Some((old_count,old_step,old_height,old_offset,at_end))=previous {
                    if old_count==providers.len() && ((old_step-step).abs()>0.5 || (old_height-viewport_h).abs()>0.5) {
                        let next=if at_end {max_offset}else{(old_offset/old_step.max(1.0)*step).clamp(0.0,max_offset)};
                        scroll=scroll.vertical_scroll_offset(next);
                    }
                }
                let rendered=scroll.show_rows(ui,row_height,providers.len(),|ui,rows| {
                    for provider in &providers[rows] {show_row(ui,provider,stacked,row_height);}
                });
                let offset=rendered.state.offset.y;
                let end=(rendered.content_size.y-rendered.inner_rect.height()).max(0.0);
                ui.ctx().data_mut(|d|d.insert_temp(layout_id,
                    (providers.len(),step,viewport_h,offset,end>0.0 && offset>=end-1.0)));
            });
        } else {
            let line_height=ui.spacing().interact_size.y.max(ui.text_style_height(&egui::TextStyle::Body));
            let stacked=ui.available_width()<190.0;
            let row_height=if stacked {line_height*2.0+ui.spacing().item_spacing.y}else{line_height};
            for provider in providers { show_row(ui,provider,stacked,row_height); }
        }
        // Count is useful even when a wide viewport shows all seven to
        // twelve channels and therefore needs no scroll area.
        if snap.providers.len()>5 || snap.providers.len()>visible_rows {
            muted(ui,&i18n::tf("{} 个渠道",&[&snap.providers.len()]));
        }
        if include_snapshot {
            ui.separator();
            health_snapshot_body(ui,snap);
        }
    });
}

fn dense_channel_row_stats(ui:&mut Ui,p:&crate::gateway::ProviderView,row_height:f32,requests:Option<u64>,extended:bool) {
    let (status,color)=provider_status_meta(&p.computed_status);
    let color=ink(ui,color);
    let active=if p.keys.is_empty(){None}else{p.keys.iter().try_fold(0_u64,|a,k|a.checked_add(k.in_flight?))};
    let now=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok().map(|d|d.as_secs());
    let cooldown=now.and_then(|now|p.keys.iter().filter_map(|k|k.cooldown_until)
        .filter(|until|*until>now).min().map(|until|until-now));
    let number=|n:Option<u64>|n.map(fmt_num).unwrap_or_else(||"—".into());
    ui.allocate_ui_with_layout(Vec2::new(ui.available_width(),row_height),Layout::top_down(Align::Min),|ui| {
        ui.set_min_height(row_height);
        ui.horizontal(|ui| {
            let gap=ui.spacing().item_spacing.x;
            let req_w=92.0;
            let extra=if extended {62.0+72.0+gap*2.0}else{0.0};
            let status_w=ui.painter().layout_no_wrap(status.to_owned(),egui::TextStyle::Body.resolve(ui.style()),color).size().x+16.0;
            let name_w=(ui.available_width()-req_w-extra-status_w-gap*2.0).max(36.0);
            dashboard_aligned_cell(ui,name_w,row_height,false,Label::new(RichText::new(&p.name).strong()).truncate()).on_hover_text(&p.name);
            dashboard_aligned_cell(ui,status_w,row_height,false,Label::new(RichText::new(status).color(color)).truncate());
            let exact=requests.map(fmt_num).unwrap_or_else(||hourly_tr("未知","Unknown").to_owned());
            let display=kpi_abbreviation(&exact).unwrap_or_else(||exact.clone());
            dashboard_aligned_cell(ui,req_w,row_height,true,Label::new(RichText::new(display).monospace().size(11.0)))
                .on_hover_text(format!("{}\n{}",hourly_tr("渠道归属请求：返回模型记录的部分合计","Attributed requests: partial total of returned model rows"),exact));
            if extended {
                dashboard_aligned_cell(ui,62.0,row_height,true,Label::new(RichText::new(number(active)).monospace().size(11.0)))
                    .on_hover_text(hourly_tr("当前运行态 Key 租约；缺字段不合计","Current runtime Key leases; unknown if any key is missing"));
                let display=cooldown.map(|s|format!("{}:{:02}",s/60,s%60)).unwrap_or_else(||"—".into());
                dashboard_aligned_cell(ui,72.0,row_height,true,Label::new(RichText::new(display).monospace().size(11.0)))
                    .on_hover_text(hourly_tr("已知 Key 中最早剩余冷却；— 无已知未来截止时间","Earliest known remaining key cooldown; — no known future deadline"));
            }
        });
    });
}

// Keep virtualized rows exactly the height advertised to show_rows. In a
// normal lane reserve the status width before truncating the channel ID;
// at exceptionally narrow widths use a two-line identity/status row.
fn dense_channel_row(ui: &mut Ui, provider: &crate::gateway::ProviderView, stacked: bool, row_height: f32) {
    let (status, color) = provider_status_meta(&provider.computed_status);
    let color = ink(ui, color);
    let name = |ui: &mut Ui| {
        ui.add(Label::new(RichText::new(&provider.name).strong()).truncate().halign(Align::Min)).on_hover_text(&provider.name);
    };
    let status_row = |ui: &mut Ui| {
        status_dot(ui, color);
        ui.colored_label(color, status);
    };
    ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), row_height), Layout::top_down(Align::Min), |ui| {
        ui.set_min_height(row_height);
        if stacked {
            name(ui);
            ui.horizontal(status_row);
        } else {
            let status_width = ui.painter().layout_no_wrap(status.to_owned(),
                egui::TextStyle::Body.resolve(ui.style()), color).size().x.ceil() + 4.0;
            ui.horizontal(|ui| {
                status_dot(ui, color);
                let name_width = (ui.available_width() - status_width - ui.spacing().item_spacing.x).max(1.0);
                dashboard_aligned_cell(ui, name_width, 18.0, false,
                    Label::new(RichText::new(&provider.name).strong()).truncate()).on_hover_text(&provider.name);
                ui.colored_label(color, status);
            });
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
    if rtk.is_some() { card(ui,|ui| rtk_card_body(ui,rtk)); }
}

fn rtk_card_body(ui: &mut Ui, rtk: Option<&RtkView>) {
    let Some(r) = rtk else { return }; // 旧网关：无此数据，直接不渲染
    let rate = rtk_effective_attempt_ratio(r.attempted, r.replaced);
    let cards = [
        (
            hourly_tr("RTK 压缩尝试","RTK compression attempts"),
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
            fmt_duration_ms(r.elapsed_ms),
            i18n::tf("{} 个请求参与", &[&fmt_num(r.requests)]),
            TEXT,
        ),
    ];
        ui.set_min_width(ui.available_width());
        // The RTK label on the first metric establishes the group without
        // taking a separate title row. State remains available on hover.
        let st=if r.enabled { i18n::t("已启用") } else { i18n::t("未启用") };
        ui.scope(|ui| {
            if ui.available_width()>280.0 && ui.available_width()<520.0 {
                ui.columns(2,|panels| {
                    for (i,panel) in panels.iter_mut().enumerate() {
                        for (label,value,sub,color) in cards.iter().skip(i).step_by(2) {
                            panel.label(RichText::new(*label).size(11.0).color(ink(panel,TEXT_MUTED)));
                            panel.label(RichText::new(value).size(16.0).monospace().strong().color(ink(panel,*color))).on_hover_text(sub);
                        }
                    }
                });
            } else { compact_stat_grid(ui,&cards); }
        }).response.on_hover_text(st);
}

// ── ① 网关概要 ───────────────────────────────────────────────────────

fn gateway_cards(snap: &Snapshot) -> [(&'static str,String,String,Color32);4] {
    let healthy = snap.healthy_count();
    let key_counts = snap.reported_key_counts();
    let strategy = if snap.routing_strategy.is_empty() {
        "—".to_string()
    } else {
        snap.routing_strategy.clone()
    };
    [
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
            reported_count(key_counts.total),
            i18n::tf("{} 可用", &[&reported_count(key_counts.available)]),
            if key_counts.total.is_some() && key_counts.available.is_some() {GREEN}else{TEXT_MUTED},
        ),
        (i18n::t("路由策略"), strategy, i18n::t("运行中").to_string(), AMBER),
    ]
}

fn gateway_summary(ui:&mut Ui,snap:&Snapshot) {
    compact_stat_grid(ui,&gateway_cards(snap));
}

// ── ② 健康快照 ───────────────────────────────────────────────────────

fn health_snapshot(ui:&mut Ui,snap:&Snapshot) {
    section_card(ui,|ui|health_snapshot_body(ui,snap));
}

fn health_snapshot_body(ui:&mut Ui,snap:&Snapshot) {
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

    {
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
        ui.add_space(4.0);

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

        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            for (label, c, color) in items {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 5.0;
                    status_dot(ui, ink(ui, color));
                    ui.label(RichText::new(format!("{label} {c}")).small().color(ink(ui, TEXT)));
                });
            }
        });
    }
}

// ── ③ 用量指标 ───────────────────────────────────────────────────────

// Keep large exact values on their own line. Measure before choosing columns,
// rather than shrinking digits or hiding them behind ellipses.
// One surface for all measured metrics. At narrow widths pair the four
// usage fields with their gateway counterparts; no independent card frames.
fn dashboard_kpi_band(ui:&mut Ui, stats:&[(&str,String,String,Color32)]) {
    let wide=ui.available_width()>=1160.0;
    let short=short_surface(ui);
    let pairs=!wide&&stats.len()==8;
    let columns=if wide {stats.len().min(8)}else{stats.len().min(4)};
    if columns==0{return;}
    Frame::new().fill(if graphite(ui){g::CARD}else{CARD})
        .stroke(Stroke::new(1.0,ink(ui,BORDER)))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(8,if short{3}else{5}))
        .show(ui,|ui| {
            ui.set_min_width(ui.available_width());
            ui.columns(columns,|panels| {
                for (i,panel) in panels.iter_mut().enumerate() {
                    panel.spacing_mut().item_spacing.y=1.0;
                    let start=if pairs{i*2}else{i};
                    let count=if pairs{2}else{1};
                    for (j,(label,value,sub,color)) in stats.iter().skip(start).take(count).enumerate() {
                        if j>0 {panel.add_space(2.0);}
                        let primary=if *label==i18n::t("错误") && *color==RED {RED}else{TEXT};
                        let tooltip=if sub.is_empty(){value.clone()}else{format!("{value}\n{sub}")};
                        let size=if wide {17.0}else{13.0};
                        let label_size=if wide {11.5}else{11.0};
                        let budget=if wide {panel.available_width()} else {
                            let label_width=panel.painter().layout_no_wrap((*label).to_owned(),egui::FontId::proportional(label_size),Color32::WHITE).size().x;
                            (panel.available_width()-label_width-panel.spacing().item_spacing.x).max(24.0)
                        };
                        let measure=|v:&str|panel.painter().layout_no_wrap(v.to_owned(),egui::FontId::monospace(size),Color32::WHITE).size().x;
                        let display=if measure(value)>budget {
                            // Abbreviate only an exact numeric field that
                            // cannot fit. Never round a success-rate endpoint.
                            kpi_abbreviation(value).unwrap_or_else(||value.clone())
                        }else{value.clone()};
                        if wide {
                            panel.label(RichText::new(*label).size(label_size).color(ink(panel,TEXT_MUTED)))
                                .on_hover_text(&tooltip);
                            panel.add(Label::new(RichText::new(display).monospace().size(size).strong().color(ink(panel,primary))).truncate())
                                .on_hover_text(&tooltip);
                        } else {
                            panel.horizontal_wrapped(|ui| {
                                ui.label(RichText::new(*label).size(label_size).color(ink(ui,TEXT_MUTED)))
                                    .on_hover_text(&tooltip);
                                ui.label(RichText::new(display).monospace().size(size).strong().color(ink(ui,primary)))
                                    .on_hover_text(&tooltip);
                            });
                        }
                    }
                }
            });
        });
    ui.add_space(if short{4.0}else{6.0});
}

fn kpi_abbreviation(value:&str)->Option<String> {
    let digits:String=value.chars().filter(|c|*c!=',').collect();
    let number=digits.parse::<u64>().ok()?;
    for (divisor,suffix) in [(1_000_000_000_u64,"B"),(1_000_000,"M"),(1_000,"K")] {
        if number>=divisor {
            let text=format!("{:.2}",number as f64/divisor as f64);
            return Some(format!("{}{}",text.trim_end_matches('0').trim_end_matches('.'),suffix));
        }
    }
    None
}

fn compact_stat_grid(ui: &mut Ui, stats: &[(&str, String, String, Color32)]) {
    compact_stat_grid_with_capacity(ui,stats,4);
}

fn compact_stat_grid_with_capacity(ui:&mut Ui,stats:&[(&str,String,String,Color32)],capacity:usize) {
    let short=short_surface(ui);
    let value_size=if capacity>4 {18.0}else if short {20.0}else{21.0};
    let side=if short {8}else{10};
    let inset=(side*2+2) as f32;
    let columns = if capacity>4 {
        let width_for=|text:&str,font:egui::FontId| ui.painter().layout_no_wrap(text.to_owned(),font,Color32::WHITE).size().x;
        let min=stats.iter().map(|(label,value,sub,_)|
            (width_for(value,egui::FontId::monospace(value_size))
                .max(width_for(label,egui::FontId::proportional(11.5)))
                .max(width_for(sub,egui::FontId::proportional(11.0)))+inset+4.0).max(145.0))
            .fold(145.0_f32,f32::max);
        [capacity,4,2,1].into_iter().find(|n|
            *n<=stats.len() && ui.available_width()>=min*(*n as f32)+ui.spacing().item_spacing.x*((*n-1) as f32)).unwrap_or(1)
    } else {
        widgets::stat_columns(ui, stats, egui::FontId::monospace(value_size), inset).max(1)
    };
    for row in stats.chunks(columns) {
        ui.columns(columns, |panels| {
            for (panel, (label, value, sub, color)) in panels.iter_mut().zip(row) {
                let width = panel.available_width();
                Frame::new()
                    .fill(if graphite(panel) {g::CARD} else {CARD})
                    .stroke(Stroke::new(1.0, ink(panel, BORDER)))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::symmetric(side, if short {3}else{5}))
                    .show(panel, |ui| {
                        ui.set_width((width - inset).max(40.0));
                        ui.spacing_mut().item_spacing.y = if short {1.0}else{2.0};
                        ui.label(RichText::new(*label).size(11.5).color(ink(ui, TEXT_MUTED)));
                        ui.label(RichText::new(value).monospace().size(value_size).strong().color(ink(ui, *color)));
                        if sub.is_empty() { ui.add_space(13.0); } else {
                            ui.label(RichText::new(sub).size(11.0).color(ink(ui, TEXT_MUTED)));
                        }
                    });
            }
        });
        ui.add_space(if short {4.0}else{6.0});
    }
}

// The displayed one-decimal rate must not erase a real nonzero success
// or nonzero failure remainder. Work in tenths of a percent with integer
// arithmetic so the u64 endpoints remain distinct even above f64 precision.
fn success_rate_text(requests: u64, success: u64) -> String {
    if requests == 0 || success > requests { return "—".into(); }
    if success == 0 { return "0.0%".into(); }
    if success == requests { return "100.0%".into(); }
    let denominator = requests as u128;
    let tenths = (success as u128 * 1000 + denominator / 2) / denominator;
    match tenths {
        0 => "<0.1%".into(),
        1000 => ">99.9%".into(),
        n => format!("{}.{}%", n / 10, n % 10),
    }
}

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
    compact_stat_grid(ui,&usage_cards(u));
}

fn usage_cards(u:&UsageView) -> [(&'static str,String,String,Color32);4] {
    let s = &u.summary;
    let rate = success_rate_text(s.requests, s.success);
    [
        (i18n::t("总 Token"), fmt_tokens(Some(s.total_tokens)), i18n::t("已记录合计").into(), TEXT),
        (i18n::t("请求数"), fmt_num(s.requests), i18n::tf("{} 次成功", &[&fmt_num(s.success)]), BLUE),
        (i18n::t("错误"), fmt_num(s.errors), i18n::t("次").into(), if s.errors > 0 { RED } else { TEXT }),
        (i18n::t("成功率"), rate, String::new(), TEXT),
    ]
}

fn activity_metrics_hint(days: Option<&[DayView]>) -> String {
    let activity = days.map(|days| {
        let (cur,longest)=streak(days);
        (days.iter().filter(|d| d.requests>0).count(),cur,longest)
    });
    let display=|n:Option<usize>| n.map(|n|fmt_num(n as u64)).unwrap_or_else(||"—".into());
    format!("{}\n{} {}  {} {}  {} {}",i18n::t("近365天活跃统计"),
        i18n::t("活跃天数"),display(activity.map(|v|v.0)),
        i18n::t("当前连续"),display(activity.map(|v|v.1)),
        i18n::t("最长连续"),display(activity.map(|v|v.2)))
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

fn reference_month_activity(ui:&mut Ui,history:&crate::gateway::UsageHistory,height:f32,stats_in_title:bool) {
    let buckets=trend_day_buckets(history.year.value.as_deref().unwrap_or(&[]),30);
    if buckets.is_empty(){
        // Empty year still paints the card title + empty state; returning
        // before the title made the whole block vanish (regression).
        if stats_in_title {
            ui.label(RichText::new(hourly_tr("近30天活动","30-day activity")).size(15.0).strong());
        }
        let (r,_)=ui.allocate_exact_size(Vec2::new(ui.available_width(),height),Sense::hover());
        ui.painter_at(r).text(r.center(),egui::Align2::CENTER_CENTER,
            i18n::t("暂无活跃数据"),egui::FontId::proportional(12.0),ink(ui,TEXT_MUTED));
        return;
    }
    let known=buckets.iter().filter(|b|b.requests.is_some()).count();
    let peak=buckets.iter().filter_map(|b|b.requests).max().unwrap_or(0);
    let err_peak=buckets.iter().filter_map(|b|b.errors).max().unwrap_or(0);
    let total=buckets.iter().filter_map(|b|b.requests).try_fold(0_u64,u64::checked_add);
    let errors=buckets.iter().filter_map(|b|b.errors).try_fold(0_u64,u64::checked_add);
    let active=buckets.iter().filter(|b|b.requests.is_some_and(|v|v>0)).count();
    if stats_in_title {
        ui.label(RichText::new(hourly_tr("近30天活动","30-day activity")).size(15.0).strong());
        // Keep the title independent, and wrap complete label/value pairs.
        ui.horizontal_wrapped(|ui| {
            let metrics = [
                (hourly_tr("请求","Requests"),total.map(fmt_num).unwrap_or_else(||"—".into()),false),
                (hourly_tr("错误","Errors"),errors.map(fmt_num).unwrap_or_else(||"—".into()),true),
                (hourly_tr("活跃天","Active days"),format!("{active}/{known}"),false),
            ];
            for (label,value,error) in metrics {
                ui.horizontal(|ui| {
                    muted(ui,label);
                    let short=kpi_abbreviation(&value).unwrap_or_else(||value.clone());
                    ui.label(RichText::new(short).monospace().small().color(ink(ui,if error{RED}else{TEXT})))
                        .on_hover_text(value);
                });
            }
            if !short_surface(ui) {
                ui.horizontal(|ui| {
                    muted(ui,hourly_tr("峰值","Peak"));
                    let value=fmt_num(peak);
                    ui.label(RichText::new(kpi_abbreviation(&value).unwrap_or_else(||value.clone())).monospace().small()).on_hover_text(value);
                });
            }
        });
    }
    let (r,_)=ui.allocate_exact_size(Vec2::new(ui.available_width(),height),Sense::hover());
    let p=ui.painter_at(r);
    let plot=Rect::from_min_max(r.left_top()+Vec2::new(1.0,4.0),r.right_bottom()-Vec2::new(1.0,28.0));
    let step=plot.width()/buckets.len() as f32;
    p.hline(plot.left()..=plot.right(),plot.bottom(),Stroke::new(1.0,ink(ui,BORDER)));
    for (i,b) in buckets.iter().enumerate() {
        let x=plot.left()+step*(i as f32+0.5);
        let w=(step*0.65).max(0.5);
        if let Some(n)=b.requests {
            if n>0 {
                let h=plot.height()*n as f32/peak.max(1) as f32;
                p.rect_filled(Rect::from_min_size(Pos2::new(x-w/2.0,plot.bottom()-h),Vec2::new(w,h)),1.0,ink(ui,TEXT_MUTED));
            }else {p.vline(x,plot.bottom()-2.0..=plot.bottom(),Stroke::new(1.0,ink(ui,TEXT_MUTED)));}
        } else {p.circle_filled(Pos2::new(x,plot.top()+2.0),1.2,ink(ui,TEXT_MUTED));}
        if let Some(n)=b.errors.filter(|n|*n>0) {
            let y=plot.bottom()-plot.height()*n as f32/err_peak.max(1) as f32;
            p.circle_filled(Pos2::new(x,y),2.0,ink(ui,RED));
        }
        if i==0||i==14||i+1==buckets.len(){
            p.text(Pos2::new(x.clamp(r.left()+16.0,r.right()-16.0),r.bottom()),egui::Align2::CENTER_BOTTOM,
                b.label.get(5..).unwrap_or(&b.label),egui::FontId::monospace(10.0),ink(ui,TEXT_MUTED));
        }
        let n=|v:Option<u64>|v.map(fmt_num).unwrap_or_else(||"—".into());
        ui.interact(Rect::from_center_size(Pos2::new(x,plot.center().y),Vec2::new(step,plot.height())),
            ui.id().with(("reference_month",i)),Sense::hover()).on_hover_text(format!("{} · {} {} · {} {}",
            b.label,hourly_tr("请求","Requests"),n(b.requests),hourly_tr("错误","Errors"),n(b.errors)));
    }

    // Compressed activity strip (HW): 30 day cells as a shallow band at
    // the block bottom, inside the existing allocation — no extra row.
    // Unknown days stay hollow, never painted as zero.
    let strip=Rect::from_min_max(Pos2::new(plot.left(),plot.bottom()+3.0),Pos2::new(plot.right(),plot.bottom()+11.0));
    for (i,b) in buckets.iter().enumerate() {
        let cell=Rect::from_min_size(Pos2::new(strip.left()+step*i as f32+0.5,strip.top()),Vec2::new((step-1.0).max(0.5),strip.height()));
        match b.requests {
            Some(n) if n>0 => {let a=0.18+0.82*(n as f32/peak.max(1) as f32); p.rect_filled(cell,1.0,ink(ui,TEXT).gamma_multiply(a));}
            Some(_) => {p.rect_filled(cell,1.0,ink(ui,BORDER));}
            None => {p.rect_stroke(cell,1.0,Stroke::new(0.5,ink(ui,BORDER)),egui::StrokeKind::Inside);}
        }
    }
    if !stats_in_title {ui.horizontal_wrapped(|ui|{
        muted(ui,hourly_tr("请求","Requests"));ui.label(RichText::new(total.map(fmt_num).unwrap_or_else(||"—".into())).monospace().strong());
        muted(ui,hourly_tr("错误","Errors"));ui.colored_label(ink(ui,RED),errors.map(fmt_num).unwrap_or_else(||"—".into())).on_hover_text(hourly_tr("红点独立标度","Red dots use independent scale"));
        muted(ui,hourly_tr("活跃天","Active days"));ui.label(RichText::new(format!("{active}/{known}")).monospace());
        if !short_surface(ui) {muted(ui,hourly_tr("峰值","Peak"));ui.label(RichText::new(fmt_num(peak)).monospace());}
    });}
    if known!=30 {muted(ui,&format!("{} {known}/30",hourly_tr("已返回日记录","Returned days")));}
}

fn reference_activity_extra(ui:&mut Ui,cells:&[(String,u64)],annual:bool) {
    let total=cells.iter().try_fold(0_u64,|sum,(_,n)|sum.checked_add(*n));
    let peak=cells.iter().max_by_key(|(_,n)|*n);
    ui.separator();
    ui.horizontal_wrapped(|ui| {
        muted(ui,hourly_tr("返回记录合计","Returned records total"));
        ui.label(RichText::new(total.map(fmt_num).unwrap_or_else(||"—".into())).monospace().size(16.0).strong());
    });
    ui.horizontal_wrapped(|ui| {
        muted(ui,hourly_tr("活跃格","Active cells"));
        ui.label(RichText::new(format!("{}/{}",cells.iter().filter(|(_,v)|*v>0).count(),cells.len())).monospace().strong());
        if let Some((label,n))=peak {
            muted(ui,hourly_tr("峰值","Peak"));
            ui.label(RichText::new(fmt_num(*n)).monospace().strong()).on_hover_text(label);
        }
    });
    if !annual {return;}
    // Monthly rollups of the actually returned day records. A partial month
    // is labelled as such, and a missing month is never rendered as zero.
    let mut months=std::collections::BTreeMap::<String,(Option<u64>,usize)>::new();
    for (date,n) in cells {
        if chrono::NaiveDate::parse_from_str(date,"%Y-%m-%d").is_err(){continue;}
        let item=months.entry(date[..7].to_owned()).or_insert((Some(0),0));
        item.0=item.0.and_then(|sum|sum.checked_add(*n));
        item.1+=1;
    }
    if months.is_empty(){return;}
    muted(ui,hourly_tr("月度请求 · 返回日记录","Monthly requests · returned days"));
    let (r,_)=ui.allocate_exact_size(Vec2::new(ui.available_width(),90.0),Sense::hover());
    let painter=ui.painter_at(r);
    let peak=months.values().filter_map(|(v,_)|*v).max().unwrap_or(0).max(1);
    let plot=Rect::from_min_max(r.left_top(),r.right_bottom()-Vec2::new(0.0,17.0));
    let step=plot.width()/months.len() as f32;
    painter.hline(plot.left()..=plot.right(),plot.bottom(),Stroke::new(1.0,ink(ui,BORDER)));
    for (i,(month,(value,days))) in months.into_iter().enumerate() {
        let x=plot.left()+step*(i as f32+0.5);
        if let Some(v)=value {
            let h=(plot.height()-3.0)*v as f32/peak as f32;
            if v>0 {painter.rect_filled(Rect::from_min_size(Pos2::new(x-step*0.34,plot.bottom()-h),Vec2::new(step*0.68,h)),1.0,ink(ui,BLUE));}
            else {painter.vline(x,plot.bottom()-2.0..=plot.bottom(),Stroke::new(1.0,ink(ui,TEXT_MUTED)));}
        } else {painter.circle_filled(Pos2::new(x,plot.top()+2.0),1.0,ink(ui,TEXT_MUTED));}
        if step>20.0 {painter.text(Pos2::new(x,r.bottom()-1.0),egui::Align2::CENTER_BOTTOM,&month[5..],egui::FontId::monospace(10.0),ink(ui,TEXT_MUTED));}
        ui.interact(Rect::from_center_size(Pos2::new(x,plot.center().y),Vec2::new(step,plot.height())),
            ui.id().with(("reference_activity_month",i)),Sense::hover()).on_hover_text(format!("{month} · {} · {} {}",
                value.map(fmt_num).unwrap_or_else(||"—".into()),days,hourly_tr("天记录","day records")));
    }
}

pub(crate) fn activity_card(ui: &mut Ui, history: &crate::gateway::UsageHistory, heat: &mut HeatRange) -> bool {
    activity_card_ext(ui,history,heat,None)
}

fn activity_card_ext(ui: &mut Ui, history: &crate::gateway::UsageHistory, heat: &mut HeatRange,rtk:Option<&RtkView>) -> bool {
    let mut changed = false;
    section_card(ui, |ui| {
        let zoom_id=egui::Id::new("dashboard_annual_heat_zoom");
        let mut zoom=ui.ctx().data_mut(|d|d.get_temp::<f32>(zoom_id)).unwrap_or(1.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(i18n::t("活跃度")).size(14.0).strong())
                .on_hover_text(activity_metrics_hint(history.year.value.as_deref()));
            let idx = segmented(ui, &HeatRange::labels(), heat.index());
            if idx != heat.index() {
                *heat = HeatRange::from_index(idx);
                changed = true;
            }
            if *heat==HeatRange::Year {
                ui.add(egui::Slider::new(&mut zoom,0.75..=2.0).step_by(0.25)
                    .show_value(false).text(hourly_tr("缩放","Zoom")))
                    .on_hover_text(format!("{}%",(zoom*100.0).round() as u32));
                ui.ctx().data_mut(|d|d.insert_temp(zoom_id,zoom));
            }
        });
        let caption = match *heat {
            HeatRange::Day => i18n::t("近 24 小时 · 每格一小时 · 颜色越深请求越多"),
            HeatRange::Week => i18n::t("近 7 天 · 每格一天 · 颜色越深请求越多"),
            HeatRange::Month => i18n::t("近 30 天 · 每格一天 · 颜色越深请求越多"),
            HeatRange::Year => i18n::t("近 365 天"),
        };
        let short_caption=match *heat {
            HeatRange::Day=>hourly_tr("近24小时","Last 24 hours"),
            HeatRange::Week=>hourly_tr("近7天","Last 7 days"),
            HeatRange::Month=>hourly_tr("近30天","Last 30 days"),
            HeatRange::Year=>i18n::t("近 365 天"),
        };
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(short_caption).small().color(ink(ui,TEXT_MUTED))).on_hover_text(caption);
            match *heat {
                HeatRange::Day=>fetch_freshness(ui,&history.hours),
                HeatRange::Week=>fetch_freshness(ui,&history.week),
                _=>fetch_freshness(ui,&history.year),
            }
        });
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
            if rtk.is_some(){ui.separator();rtk_card_body(ui,rtk);}
            return;
        }
        ui.add_space(3.0);
        let annual = *heat == HeatRange::Year;
        if annual && cells.len() < 365 {
            muted(ui, &format!("{} {} {}", hourly_tr("已返回", "Returned"), cells.len(),
                hourly_tr("天记录 · 空缺未返回", "day records · gaps not returned")));
        }
        if *heat==HeatRange::Month {
            reference_month_activity(ui,history,if short_surface(ui){70.0}else{128.0},false);
        } else if annual && ui.available_width()>=1100.0 {
            let available=ui.available_width()-ui.spacing().item_spacing.x;
            let plot_w=available*0.78;
            ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(Vec2::new(plot_w,0.0),Layout::top_down(Align::Min),|ui| {
                    heatmap(ui,&cells,true,zoom);
                });
                ui.allocate_ui_with_layout(Vec2::new(available-plot_w,0.0),Layout::top_down(Align::Min),|ui| {
                    let days=history.year.value.as_deref().unwrap_or(&[]);
                    let (current,longest)=streak(days);
                    for (label,value) in [(i18n::t("活跃天数"),days.iter().filter(|d|d.requests>0).count()),
                        (i18n::t("当前连续"),current),(i18n::t("最长连续"),longest)] {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(label).small().color(ink(ui,TEXT_MUTED)));
                            ui.label(RichText::new(fmt_num(value as u64)).monospace().strong());
                        });
                    }
                    heat_legend(ui);
                });
            });
        } else {
            heatmap(ui,&cells,annual,zoom);
            ui.add_space(6.0);
            heat_legend(ui);
            if rtk.is_none() && ui.available_width()>=320.0 && ui.available_width()<650.0 && !short_surface(ui) {
                reference_activity_extra(ui,&cells,annual);
            }
        }
        if *heat == HeatRange::Day {
            draw_hourly_tokens(ui, history.hours.value.as_deref().unwrap_or(&[]));
        }
        if rtk.is_some(){ui.separator();rtk_card_body(ui,rtk);}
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

// Annual view remains a compact week grid even with a partial reply.
// Only returned dates are painted: absent dates are blank, not zero.
fn heat_cell_size(fit:f32,calendar:bool,zoom:f32)->Vec2 {
    if calendar {
        Vec2::splat((fit.clamp(5.0,16.0)*zoom.clamp(0.75,2.0)).max(4.0))
    } else {
        // Day, week and month share a fixed visual height; a seven-day
        // period must never turn seven available-width squares into a tower.
        Vec2::new(fit.clamp(8.0,64.0),20.0)
    }
}

fn heatmap(ui: &mut Ui, cells: &[(String, u64)], annual: bool, zoom:f32) {
    use chrono::Datelike;
    let n = cells.len();
    if n == 0 { return; }
    let rows = if annual || n > 31 { 7 } else { 1 };
    let dates = (rows == 7).then(|| cells.iter()
        .map(|(d, _)| chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").ok())
        .collect::<Option<Vec<_>>>()).flatten();
    let positions = dates.as_ref().and_then(|dates| {
        let first = *dates.iter().min()?;
        let last = *dates.iter().max()?;
        let pad = first.weekday().num_days_from_monday() as usize;
        // A malformed/unbounded calendar cannot allocate huge coordinates.
        if (last - first).num_days() > 730 { return None; }
        let mut seen = std::collections::BTreeSet::new();
        if dates.iter().any(|date| !seen.insert(*date)) { return None; }
        Some(dates.iter().map(|date| (*date-first).num_days() as usize + pad).collect::<Vec<_>>())
    });
    // Preserve all records if the source dates themselves are malformed;
    // make the fallback explicit rather than silently aligning them to days.
    let positions = positions.unwrap_or_else(|| {
        if rows == 7 { muted(ui, hourly_tr("日期排列未确认 · 按返回顺序", "Calendar placement unavailable · returned order")); }
        (0..n).collect()
    });
    let span = positions.iter().copied().max().unwrap_or(0) + 1;
    let occupied_cols = span.div_ceil(rows);
    let cols = if annual { occupied_cols.max(53) } else { occupied_cols };
    let start_col = cols - occupied_cols;
    let gap = if rows == 7 { 2.0 } else { 3.0 };
    let fit = (ui.available_width() - gap * (cols as f32 - 1.0)) / cols as f32;
    // Year cells remain square and small enough to fit one desktop column.
    // At extremely narrow widths keep a usable cell and a horizontal scroll.
    let fit=if annual && ui.available_width()>=900.0 {fit.min(9.0)}else{fit};
    let cell=heat_cell_size(fit,rows==7,if annual {zoom}else{1.0});
    let w = cell.x * cols as f32 + gap * (cols as f32 - 1.0);
    let h = cell.y * rows as f32 + gap * (rows as f32 - 1.0);
    let max = cells.iter().map(|(_, v)| *v).max().unwrap_or(1).max(1);
    let paint = |ui: &mut Ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::new(w, h), Sense::hover());
        let p = ui.painter();
        for (i, ((label, v), pos)) in cells.iter().zip(&positions).enumerate() {
            let col = start_col + pos / rows;
            let row = pos % rows;
            let cr = Rect::from_min_size(
                Pos2::new(rect.left() + col as f32 * (cell.x + gap),
                    rect.top() + row as f32 * (cell.y + gap)),
                cell);
            p.rect_filled(cr, 2.0, level_color(*v, max, graphite(ui)));
            ui.interact(cr, ui.id().with(("heat", i)), Sense::hover())
                .on_hover_text(i18n::tf("{} · {} 次请求", &[&label, &v]));
        }
    };
    if w > ui.available_width() + 1.0 {
        egui::ScrollArea::horizontal().id_salt("dashboard_heatmap")
            .auto_shrink([false, true])
            .scroll_bar_visibility(egui::containers::scroll_area::ScrollBarVisibility::AlwaysVisible)
            .show(ui, paint);
    } else {
        paint(ui);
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

fn reference_rank_panel(ui:&mut Ui,usage:Option<&UsageView>) { model_distribution_ext(ui,usage,true); }

fn model_distribution(ui: &mut Ui, usage: Option<&UsageView>) { model_distribution_ext(ui,usage,false); }

fn model_distribution_ext(ui:&mut Ui,usage:Option<&UsageView>,include_channels:bool) {
    let Some(u) = usage.filter(|u| !u.models.is_empty()) else {
        section_card(ui, |ui| {
            section_title(ui, i18n::t("模型分布"), "");
            muted(ui, hourly_tr("暂无所选范围模型记录", "No model records for the selected range"));
        });
        return;
    };
    // 排序口径存 egui 的临时数据里，跨帧保持，不必额外引入 App 状态
    let id = egui::Id::new("dashboard_dist_sort");
    let mut sort = ui
        .ctx()
        .data_mut(|d| d.get_temp::<DistSort>(id))
        .unwrap_or(DistSort::Tokens);

    card(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(i18n::t("模型分布")).size(14.0).strong());
            ui.add_space(8.0);
            let idx = segmented(ui, &["Token", i18n::t("请求数")], sort.index());
            if idx != sort.index() {
                sort = DistSort::from_index(idx);
                ui.ctx().data_mut(|d| d.insert_temp(id, sort));
            }
            let unit = match sort {
                DistSort::Tokens => "Token",
                DistSort::Requests => i18n::t("请求数"),
            };
            muted(ui, &i18n::tf("Top {} · 按{}降序", &[&u.models.len().min(12), &unit]));
            // Bar scale is relative to the visible maximum; label it.
            let scale_max=u.models.iter().map(|m|match sort{DistSort::Tokens=>m.total_tokens,DistSort::Requests=>m.requests}).max().unwrap_or(0);
            muted(ui,&format!("{} {}",hourly_tr("条形最大值","Bar max"),match sort{DistSort::Tokens=>fmt_tokens(Some(scale_max)),DistSort::Requests=>fmt_num(scale_max)}));
        });
        // Sort after accepting a toggle so chart and labels use one scope
        // even on the exact frame of the click.
        let mut rows: Vec<&crate::gateway::ModelUsage> = u.models.iter().collect();
        match sort {
            DistSort::Tokens => rows.sort_by(|a, b| b.total_tokens.cmp(&a.total_tokens)),
            DistSort::Requests => rows.sort_by(|a, b| b.requests.cmp(&a.requests)),
        }
        let top: Vec<_> = rows.into_iter().take(12).collect();
        let val = |m: &crate::gateway::ModelUsage, s: DistSort| match s {
            DistSort::Tokens => m.total_tokens,
            DistSort::Requests => m.requests,
        };
        let max = top.iter().map(|m| val(m, sort)).max().unwrap_or(0).max(1) as f64;
        ui.add_space(6.0);
        let rows = |ui: &mut Ui| {
            let labels: Vec<_> = top.iter().map(|m| match sort {
                DistSort::Tokens => fmt_tokens(Some(m.total_tokens)),
                DistSort::Requests => fmt_num(m.requests),
            }).collect();
            let font = egui::TextStyle::Small.resolve(ui.style());
            let val_w = labels.iter().map(|label|
                ui.painter().layout_no_wrap(label.clone(), font.clone(), Color32::WHITE).size().x.ceil()+4.0
            ).fold(44.0_f32,f32::max);
            for (m,label) in top.iter().zip(&labels) {
                dist_row(ui, &m.model_id, &m.provider, val(m, sort), max, label, val_w);
            }
        };
        let short=short_surface(ui);
        let visible_rows=if short {4} else {6};
        let two_lanes=!short && (ui.available_width()>=640.0 || (include_channels && ui.ctx().viewport_rect().width()>=1280.0));
        let wide_mode=egui::Id::new(("dashboard_model_wide_mode",sort.index()));
        let was_wide=ui.ctx().data_mut(|data| {
            let old=data.get_temp::<bool>(wide_mode).unwrap_or(false);
            data.insert_temp(wide_mode,two_lanes && top.len()>6);
            old
        });
        if two_lanes && top.len()>6 {
            // Wide all-TOP12 display. Keep the narrow scroll state untouched
            // so returning to the narrow viewport preserves its position.
            ui.columns(2,|panels| {
                for (column,panel) in panels.iter_mut().enumerate() {
                    // A native double row is 16+16 points with a two-point
                    // gap, instead of inheriting full-sized control heights.
                    panel.spacing_mut().interact_size.y=if include_channels {14.0}else{16.0};
                    panel.spacing_mut().item_spacing.y=if include_channels {1.0}else{2.0};
                    for m in top.iter().skip(column*6).take(6) {
                        let label=match sort {DistSort::Tokens=>fmt_tokens(Some(m.total_tokens)),DistSort::Requests=>fmt_num(m.requests)};
                        dist_row_double(panel,&m.model_id,&m.provider,val(m,sort),max,&label);
                    }
                }
            });
        } else if top.len() > visible_rows {
            // Keep the title and sort controls outside the scroll viewport.
            // Only dense lists have an inner scroll; sparse rows stay natural.
            // Native wheel behavior passes scrolling to the page at either edge.
            ui.scope_builder(egui::UiBuilder::new().id(egui::Id::new("dashboard_model_distribution_rows_scope")), |ui| {
                if short {
                    ui.spacing_mut().interact_size.y=20.0;
                    ui.spacing_mut().item_spacing.y=3.0;
                }
                let row_height = ui.spacing().interact_size.y.max(18.0) + ui.spacing().item_spacing.y;
                ui.style_mut().spacing.scroll = crate::theme::readable_solid_scroll();
                // Keep the dense viewport stable across parent layout/width changes.
                let viewport_h = row_height * visible_rows as f32;
                let state=egui::Id::new(("dashboard_model_saved_offset",sort.index()));
                let parent=ui.id();
                let previous=ui.ctx().data_mut(|d|d.get_temp::<(egui::Id,f32)>(state));
                let mut scroll=egui::ScrollArea::vertical()
                    .id_salt(("dashboard_model_distribution_rows", sort.index()))
                    .max_height(viewport_h)
                    .min_scrolled_height(viewport_h)
                    .auto_shrink([false, true])
                    .scroll_bar_visibility(egui::containers::scroll_area::ScrollBarVisibility::VisibleWhenNeeded);
                if let Some((old,offset))=previous {
                    if old!=parent || was_wide {scroll=scroll.vertical_scroll_offset(offset);}
                }
                let rendered=scroll.show(ui,rows);
                ui.ctx().data_mut(|d|d.insert_temp(state,(parent,rendered.state.offset.y)));
            });
        } else {
            rows(ui);
        }
        if include_channels {
            ui.spacing_mut().interact_size.y=17.0;
            ui.spacing_mut().item_spacing.y=2.0;
            ui.separator();
            channel_usage_top_body(ui,usage);
        }
    });
}

// Wide double-lane rows use the identity/value line and a secondary
// provider/bar line. Each exact value is preserved; no fabricated metric.
fn dist_row_double(ui:&mut Ui,model:&str,provider:&str,value:u64,max:f64,label:&str) {
    let width=ui.available_width();
    let gap=ui.spacing().item_spacing.x;
    let font=egui::TextStyle::Small.resolve(ui.style());
    let number_width=ui.painter().layout_no_wrap(label.to_owned(),font,Color32::WHITE).size().x.ceil()+4.0;
    let name_width=(width-number_width-gap).max(1.0);
    ui.horizontal(|ui| {
        dashboard_aligned_cell(ui,name_width,16.0,false,
            Label::new(RichText::new(model).small()).truncate()).on_hover_text(model);
        dashboard_aligned_cell(ui,number_width,16.0,true,
            Label::new(RichText::new(label).small())).on_hover_text(fmt_num(value));
    });
    let bar_w=(width*0.28).clamp(20.0,90.0);
    ui.horizontal(|ui| {
        dashboard_aligned_cell(ui,(width-bar_w-gap).max(1.0),14.0,false,
            Label::new(RichText::new(provider).small().color(ink(ui,TEXT_MUTED))).truncate()).on_hover_text(provider);
        metric_strip(ui,bar_w,(value as f64/max.max(1.0)) as f32,TEXT_MUTED);
    });
}

// add_sized centers the widget itself (even when Label::halign is Min).
// Allocate the whole cell and put its text at the intended edge instead.
fn dashboard_aligned_cell(ui: &mut Ui, width: f32, height: f32, right: bool, label: Label) -> egui::Response {
    let layout=if right { Layout::right_to_left(Align::Center) } else { Layout::left_to_right(Align::Center) };
    ui.allocate_ui_with_layout(Vec2::new(width,height),layout,|ui| {
        ui.set_width(width);
        ui.set_height(height);
        ui.add(label)
    }).inner
}

/// 模型行：模型名 + 渠道 + 条 + 数值。数值列按当前排序全部可见记录的最大文本宽度预留。
fn dist_row(ui: &mut Ui, model: &str, provider: &str, value: u64, max: f64, label: &str, val_w: f32) {
    let w = ui.available_width();
    let gap = ui.spacing().item_spacing.x * 3.0;
    let identity_and_bar = w - val_w - gap;
    let ratio = if max > 0.0 { (value as f64 / max) as f32 } else { 0.0 };
    if w < 360.0 || identity_and_bar < 198.0 {
        ui.horizontal_wrapped(|ui| {
            ui.add(Label::new(RichText::new(model).small()).truncate()).on_hover_text(model);
            muted(ui, provider);
            ui.label(RichText::new(label).small().color(ink(ui,TEXT_MUTED))).on_hover_text(fmt_num(value));
        });
        metric_strip(ui, w, ratio, BLUE);
        return;
    }
    let bar_w = (identity_and_bar * 0.30).clamp(48.0, identity_and_bar - 150.0);
    let ids_w = identity_and_bar - bar_w;
    let name_w = (ids_w * 0.55).clamp(78.0, ids_w - 72.0);
    let prov_w = ids_w - name_w;
    ui.horizontal(|ui| {
        dashboard_aligned_cell(ui,name_w,18.0,false,
            Label::new(RichText::new(model).small().color(ink(ui, TEXT))).truncate()).on_hover_text(model);
        dashboard_aligned_cell(ui,prov_w,18.0,false,
            Label::new(RichText::new(provider).small().color(ink(ui, TEXT_MUTED))).truncate()).on_hover_text(provider);
        metric_strip(ui, bar_w, ratio, BLUE);
        dashboard_aligned_cell(ui,val_w,18.0,true,
            Label::new(RichText::new(label).small().color(ink(ui,TEXT_MUTED)))).on_hover_text(fmt_num(value));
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

/// Compact default disclosure: preserve all individual circuit rows on demand.
/// Only actual open/half-open data is shown; control actions stay on Reliability.
fn breaker_alert_summary(alert: &BreakerAlert) -> String {
    format!("{}: {} {}  ·  {} {}",
        i18n::t("熔断器"), i18n::t("已打开"), alert.open.len(),
        i18n::t("半开探测中"), alert.half_open.len())
}

fn breaker_alert_card(ui: &mut Ui, alert: &BreakerAlert) {
    let severity = if alert.open.is_empty() { AMBER } else { RED };
    let color = ink(ui, severity);
    let fill = if alert.open.is_empty() {
        color.gamma_multiply(0.08)
    } else if graphite(ui) { GRAPHITE_ALERT } else { Color32::from_rgb(0xFF, 0xF2, 0xF2) };
    let border = if alert.open.is_empty() {
        color.gamma_multiply(0.35)
    } else if graphite(ui) { GRAPHITE_ALERT_BORDER } else { Color32::from_rgb(0xFE, 0xCA, 0xCA) };
    Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0, border))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::same(6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            breaker_alert_disclosure(ui,alert,color);
        });
}

fn breaker_alert_disclosure(ui:&mut Ui,alert:&BreakerAlert,color:Color32) {
    ui.scope_builder(egui::UiBuilder::new().id(egui::Id::new("dashboard_breaker_alert_scope")),|ui| {
            egui::CollapsingHeader::new(RichText::new(breaker_alert_summary(alert)).strong().color(color))
                .id_salt("dashboard_breaker_alert")
                .default_open(false)
                .show(ui, |ui| {
                    ui.label(RichText::new(i18n::t("详情与重置见「可靠性」页"))
                        .small().color(ink(ui, TEXT_MUTED)));
                    for (rows, status, severity) in [
                        (&alert.open, "已打开", RED),
                        (&alert.half_open, "半开探测中", AMBER),
                    ] {
                        for (key, n) in rows {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new(i18n::t(status)).small().color(ink(ui,severity)));
                                ui.label(RichText::new(key).small().strong());
                                ui.label(RichText::new(format!("{}{}", i18n::t("连败"), n))
                                    .small().color(ink(ui,severity)));
                            });
                        }
                    }
                });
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
    fn dashboard_key_counts_render_unknown_without_fabricating_a_bar() {
        use super::compact_layout_test_support as layout;
        fn has_green_bar(shape:&egui::Shape,color:Color32)->bool {
            match shape {
                egui::Shape::Rect(r)=>r.fill==color && r.rect.height()<=12.0 && r.rect.width()>1.0,
                egui::Shape::Vec(items)=>items.iter().any(|item|has_green_bar(item,color)),
                _=>false
            }
        }
        for dark in [false,true] {
            for (width,height) in [(1600.0,1000.0),(900.0,560.0)] {
                for (available,total,expected,bar) in [
                    (Some(4),Some(9),"4 / 9",true),
                    (None,Some(9),"— / 9",false),
                    (Some(4),None,"4 / —",false),
                    (None,None,"— / —",false),
                    (Some(0),Some(0),"0 / 0",false),
                    (Some(10),Some(9),"— / 9",false),
                ] {
                    let snap=Snapshot {ok:true,providers:vec![crate::gateway::ProviderView {
                        name:"fixture".into(),available_keys_reported:available,total_keys_reported:total,
                        ..Default::default()
                    }],..Default::default()};
                    let ctx=egui::Context::default();
                    theme::apply_light(&ctx);
                    theme::set_graphite(&ctx,dark);
                    let frame=ctx.run_ui(egui::RawInput {screen_rect:Some(Rect::from_min_size(Pos2::ZERO,Vec2::new(width,height))),..Default::default()},|ui| {
                        g::scope(ui,|ui|reference_key_summary(ui,&snap));
                    });
                    layout::text(&frame.shapes,expected);
                    assert_eq!(frame.shapes.iter().any(|s|has_green_bar(&s.shape,if dark {g::GREEN}else{GREEN})),bar,"{expected} {width} {dark}");
                    let cards=gateway_cards(&snap);
                    assert_eq!(cards[2].1,expected.split(" / ").nth(1).unwrap());
                    assert_eq!(cards[2].2,i18n::tf("{} 可用",&[&expected.split(" / ").next().unwrap()]));
                }
            }
        }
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
                let compression=layout::text(&frame.shapes,hourly_tr("RTK 压缩尝试","RTK compression attempts"));
                if paired { assert!(compression.left()>=health.right()-1.0); }
                else { assert!(compression.top()>=health.bottom()-1.0); }
                for label in ["403,000,000","303,000,000","1,303,000,000","1.5s"] {
                    let value=layout::text(&frame.shapes,label);
                    assert!(value.right()<=width+1.0);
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
    fn dense_dashboard_identities_start_left_and_large_values_fit() {
        use super::compact_layout_test_support as layout;
        let provider=crate::gateway::ProviderView{name:"channel-07".into(),computed_status:"healthy".into(),..Default::default()};
        let value=1_266_000_000_u64;
        let display=fmt_num(value);
        for dark in [false,true] {
            let ctx=egui::Context::default();
            theme::apply_light(&ctx);
            theme::set_graphite(&ctx,dark);
            let mut lane=Rect::NOTHING;
            let frame=ctx.run_ui(egui::RawInput {screen_rect:Some(Rect::from_min_size(Pos2::ZERO,Vec2::new(500.0,260.0))),..Default::default()},|ui| {
                g::scope(ui,|ui| {
                    lane=ui.available_rect_before_wrap();
                    dense_channel_row(ui,&provider,false,28.0);
                    let font=egui::TextStyle::Small.resolve(ui.style());
                    let width=ui.painter().layout_no_wrap(display.clone(),font,Color32::WHITE).size().x.ceil()+4.0;
                    dist_row(ui,"model-07","provider-07",value,value as f64,&display,width.max(44.0));
                });
            });
            let channel=layout::text(&frame.shapes,"channel-07");
            let model=layout::text(&frame.shapes,"model-07");
            let provider=layout::text(&frame.shapes,"provider-07");
            let count=layout::text(&frame.shapes,&display);
            assert!(channel.left()-lane.left()<32.0,"channel separated from status dot: {channel:?} / {lane:?}");
            assert!(model.left()-lane.left()<8.0,"model cell not left anchored: {model:?} / {lane:?}");
            assert!(model.right()<provider.left() && provider.right()<count.left(),"overlapping model row");
            assert!((count.right()-lane.right()).abs()<10.0,"numeric cell not right anchored: {count:?} / {lane:?}");
        }
    }

    #[test]
    fn sparse_channel_card_uses_content_height_and_preserves_rows() {
        use super::compact_layout_test_support as layout;
        for dark in [false,true] {
            for width in [1600.0,900.0] {
                for (ok,count) in [(false,1usize),(true,0),(true,1),(true,3),(true,7)] {
                    let providers=(0..count).map(|i|crate::gateway::ProviderView {
                        name:format!("fixture-channel-{i:02}"),computed_status:"healthy".into(),
                        ..Default::default()
                    }).collect();
                    let snap=Snapshot {ok,providers,..Default::default()};
                    let ctx=egui::Context::default();
                    theme::apply_light(&ctx);
                    theme::set_graphite(&ctx,dark);
                    let frame=ctx.run_ui(egui::RawInput {screen_rect:Some(Rect::from_min_size(Pos2::ZERO,Vec2::new(width,800.0))),
                        ..Default::default()},|ui| g::scope(ui,|ui|channel_overview(ui,&snap)));
                    let panel=layout::card(&frame.shapes,i18n::t("渠道健康"),dark);
                    if !ok || count<=3 {
                        assert!(panel.height()<170.0,"sparse channel panel retained empty height: {panel:?}");
                    } else {
                        assert!(panel.height()>=190.0,"dense channel companion height changed: {panel:?}");
                    }
                    if !ok {
                        layout::text_in(&frame.shapes,i18n::t("当前网关状态未确认"),Some(panel));
                    } else if count==0 {
                        layout::text_in(&frame.shapes,i18n::t("暂无渠道"),Some(panel));
                    } else {
                        for i in 0..count.min(5) {
                            layout::text_in(&frame.shapes,&format!("fixture-channel-{i:02}"),Some(panel));
                        }
                        let (status,_)=provider_status_meta("healthy");
                        layout::text_in(&frame.shapes,status,Some(panel));
                        if count>5 {
                            layout::text_in(&frame.shapes,&i18n::tf("{} 个渠道",&[&count]),Some(panel));
                        }
                    }
                }
            }
        }
    }

    // Render the real dashboard entry point, not a stand-alone formula.
    // Both themes and both viewport sizes must keep the same controls and
    // model values, with stable lanes regardless of how many rows arrive.
    #[test]
    fn modular_dashboard_pairs_independent_lanes_and_preserves_controls() {
        use super::compact_layout_test_support as layout;
        fn has_text(shape:&egui::Shape,label:&str)->bool {
            match shape {
                egui::Shape::Text(t)=>t.galley.text()==label,
                egui::Shape::Vec(shapes)=>shapes.iter().any(|s|has_text(s,label)),
                _=>false,
            }
        }
        for dark in [false,true] {
            for (width,height,paired) in [(1600.0,1000.0,true),(900.0,1100.0,false)] {
                let mut model_widths=Vec::new();
                for (ok,count) in [(true,1usize),(true,4),(false,1)] {
                    let snap=Snapshot {ok,version:"fixture".into(),total_requests:77,
                        providers:vec![crate::gateway::ProviderView {
                            name:"fixture-channel".into(),computed_status:"healthy".into(),..Default::default()
                        }],..Default::default()};
                    let usage=UsageView {
                        range:DashboardRange::Day,summary:crate::gateway::UsageSummary {
                            total_tokens:2_100_000_000,reported_tokens:2_000_000_000,estimated_tokens:100_000_000,
                            requests:1_303_000_000,success:1_302_000_000,errors:1_000_000,..Default::default()
                        },
                        models:(0..count).map(|i|crate::gateway::ModelUsage {
                            model_id:format!("fixture-model-{i:02}"),provider:"fixture-channel".into(),
                            total_tokens:303_456_789 - i as u64 * 10_000_000,requests:123_456 - i as u64 * 100,
                            ..Default::default()
                        }).collect(),..Default::default()
                    };
                    let mut range=DashboardRange::Day;
                    let mut heat=HeatRange::Week;
                    let history=crate::gateway::UsageHistory::new(crate::kernel::repaint::repaint_fn(||{}));
                    let ctx=egui::Context::default();
                    theme::apply_light(&ctx);
                    theme::set_graphite(&ctx,dark);
                    let frame=ctx.run_ui(egui::RawInput {
                        screen_rect:Some(Rect::from_min_size(Pos2::ZERO,Vec2::new(width,height))),
                        ..Default::default()
                    },|ui| {
                        let _=show(ui,&snap,Some(&usage),&history,false,None,None,None,None,&mut range,&mut heat,None);
                    });
                    let cards=&frame.shapes;
                    // Wide reference cards show compact values with the exact
                    // value attached to the hover region; the legacy tall
                    // narrow layout continues to display the full count.
                    let requests_kpi=layout::card(cards,i18n::t("请求数"),dark);
                    assert_eq!(kpi_abbreviation("1,303,000,000").as_deref(),Some("1.3B"));
                    layout::text_in(cards,if paired {"1.3B"}else{"1,303,000,000"},Some(requests_kpi));
                    let overview=layout::card(cards,if paired {hourly_tr("Token 趋势","Token trend")}else{i18n::t("今日 Token 构成")},dark);
                    let models=layout::card(cards,i18n::t("模型分布"),dark);
                    let channel=layout::card(cards,i18n::t("渠道健康"),dark);
                    let live=layout::card(cards,hourly_tr("实时流摘要", "Live flow"),dark);
                    let channel_usage=layout::card(cards,hourly_tr("渠道用量 Top 3", "Channel usage Top 3"),dark);
                    let activity=layout::card(cards,hourly_tr("近30天活动","30-day activity"),dark);
                    if paired {
                        let anomaly=layout::card(cards,hourly_tr("异常待处理","Exceptions"),dark);
                        layout::text_in(cards,i18n::t("今日 Token 构成"),Some(activity));
                        layout::no_overlap(overview,activity,true);
                        layout::no_overlap(activity,anomaly,true);
                        layout::no_overlap(models,channel,true);
                        layout::no_overlap(channel,live,true);
                        assert!(models.top()>=overview.bottom().max(activity.bottom()).max(anomaly.bottom())-1.0,
                            "reference rows overlap");
                        assert!(models.width()>400.0 && models.width()<550.0,"reference model width: {models:?}");
                        assert_eq!(models,channel_usage,"channel ranking must stay in model panel");
                        assert!(requests_kpi.height()<=100.0,"reference KPI too tall: {requests_kpi:?}");
                    } else {
                        assert!(live.bottom()<=overview.top()+1.0,"live strip overlaps second row");
                        layout::no_overlap(overview,channel,true);
                        assert!(models.top()>=overview.bottom().max(channel.bottom())-1.0,"rankings overlap monitoring row");
                        assert!(models.width()>340.0 && models.width()<480.0,"narrow model column: {models:?}");
                        assert!(requests_kpi.height()<80.0,"narrow KPI not tightened");
                        layout::no_overlap(models,channel_usage,true);
                        assert!(activity.top()>=overview.bottom().max(models.bottom()).max(channel_usage.bottom())-1.0);
                        assert!(activity.width()>width*0.85);
                    }
                    if ok {
                        let health=layout::card(cards,i18n::t("健康快照"),dark);
                        let resource=layout::text(cards,i18n::t("供应商"));
                        assert!(resource.top()<overview.top(),"resource metrics must precede charts");
                        if paired {assert_eq!(channel,health,"health footer must be inside channel card");}
                        else {
                            layout::no_overlap(channel_usage,health,false);
                            assert!(models.right()<=health.left()+1.0);
                            assert!(layout::text(cards,hourly_tr("资源","Resources")).top()>=health.bottom()-1.0);
                        }
                    }
                    layout::text_in(cards,hourly_tr("仅返回的模型记录 · Token", "Returned model records only · Token"),Some(channel_usage));
                    for control in [i18n::t("仪表盘"),i18n::t("刷新"),hourly_tr("近30天活动","30-day activity")] {
                        layout::text(cards,control);
                    }
                    for period in [DashboardRange::Day, DashboardRange::Week, DashboardRange::Month] {
                        let period_rect=layout::text(cards,period.label());
                        if width>=1600.0 {
                            let title=layout::text(cards,i18n::t("仪表盘"));
                            assert!((title.center().y-period_rect.center().y).abs()<18.0,"wide period escaped toolbar");
                        }
                    }
                    layout::text_in(cards,"Token",Some(models));
                    layout::text_in(cards,i18n::t("请求数"),Some(models));
                    for row in &usage.models {
                        layout::text_in(cards,&row.model_id,Some(models));
                        layout::text_in(cards,&fmt_tokens(Some(row.total_tokens)),Some(models));
                    }
                    if ok {
                        let (status,_)=provider_status_meta("healthy");
                        layout::text_in(cards,status,Some(channel));
                    } else {
                        layout::text_in(cards,i18n::t("当前网关状态未确认"),Some(channel));
                        assert!(!cards.iter().any(|s|has_text(&s.shape,i18n::t("健康快照"))),
                            "unconfirmed gateway displayed a live health snapshot");
                    }
                    assert_eq!(range,DashboardRange::Day);
                    assert_eq!(heat,HeatRange::Week);
                    model_widths.push(models.width());
                    // The actual 900x560 Dashboard entry keeps the live
                    // summary, count glyphs and channel heading above the fold.
                    if width==900.0 && ok {
                        let short=ctx.run_ui(egui::RawInput {
                            screen_rect:Some(Rect::from_min_size(Pos2::ZERO,Vec2::new(900.0,560.0))),
                            ..Default::default()
                        },|ui| {
                            let _=show_with_live(ui,&snap,Some(&usage),&history,false,None,None,None,None,
                                &mut range,&mut heat,None,Some(crate::ui::live_flow_page::LivePreview {
                                    active_attempts:3,upstream_recent:2,downstream_recent:1,age_ms:700,..Default::default()
                                }));
                        });
                        let trend=layout::card(&short.shapes,hourly_tr("Token 趋势","Token trend"),dark);
                        let activity=layout::card(&short.shapes,hourly_tr("近30天活动","30-day activity"),dark);
                        let anomalies=layout::card(&short.shapes,hourly_tr("异常待处理","Exceptions"),dark);
                        layout::no_overlap(trend,activity,true);
                        layout::no_overlap(activity,anomalies,true);
                        assert!(anomalies.bottom()<520.0,"short exception panel below fold");
                        layout::text(&short.shapes,hourly_tr("渠道健康摘要","Channel health summary"));
                    }
                }
                assert!((model_widths[0]-model_widths[1]).abs()<=2.0,
                    "model refresh resized the lane: {model_widths:?}");
            }
            verify_dense_dashboard_lists(dark);
        }
    }

    // Use actual painted row bounds and an actual wheel event. A scroll
    // viewport must not merely clip away dense rows or move its header.
    fn verify_dense_dashboard_lists(dark:bool) {
        use super::compact_layout_test_support as layout;
        fn visible(shape:&egui::Shape,clip:Rect,label:&str,panel:Rect)->Option<Rect> {
            match shape {
                egui::Shape::Text(t) if t.galley.text()==label && !t.galley.elided => {
                    let bounds=t.galley.rect.translate(t.pos.to_vec2());
                    (panel.expand(1.0).contains_rect(bounds) && clip.expand(1.0).contains_rect(bounds)).then_some(bounds)
                }
                egui::Shape::Vec(shapes)=>shapes.iter().find_map(|s|visible(s,clip,label,panel)),
                _=>None,
            }
        }
        fn row(frame:&egui::FullOutput,label:&str,panel:Rect)->Option<Rect> {
            frame.shapes.iter().find_map(|s|visible(&s.shape,s.clip_rect,label,panel))
        }
        let snap=Snapshot {ok:true,providers:(0..12).map(|i|crate::gateway::ProviderView {
            name:format!("scroll-channel-{i:02}"),
            computed_status:if i==11 {"unhealthy".into()}else{"healthy".into()},
            ..Default::default()
        }).collect(),..Default::default()};
        let usage=UsageView {range:DashboardRange::Day,models:(0..12).map(|i|crate::gateway::ModelUsage {
            model_id:format!("scroll-model-{i:02}"),provider:"scroll-channel-00".into(),
            total_tokens:303_456_789 - i as u64 * 1_000_000,requests:123_456 - i as u64 * 100,
            ..Default::default()
        }).collect(),..Default::default()};
        let history=crate::gateway::UsageHistory::new(crate::kernel::repaint::repaint_fn(||{}));
        for (width,height) in [(900.0,1100.0)] {
            let ctx=egui::Context::default();
            theme::apply_light(&ctx);
            theme::set_graphite(&ctx,dark);
            let mut range=DashboardRange::Day;
            let mut heat=HeatRange::Week;
            let mut render=|width:f32,height:f32,events:Vec<egui::Event>| {
                ctx.run_ui(egui::RawInput {screen_rect:Some(Rect::from_min_size(Pos2::ZERO,Vec2::new(width,height))),
                    events,..Default::default()},|ui| {
                    let _=show(ui,&snap,Some(&usage),&history,false,None,None,None,None,&mut range,&mut heat,None);
                })
            };
            let first=render(width,height,Vec::new());
            let channels=layout::card(&first.shapes,i18n::t("渠道健康"),dark);
            let models=layout::card(&first.shapes,i18n::t("模型分布"),dark);
            let top_channel=row(&first,"scroll-channel-11",channels).expect("anomaly-first channel not visible");
            let top_healthy=row(&first,"scroll-channel-00",channels).expect("next sorted channel not visible");
            assert!(top_channel.bottom()<=top_healthy.top()+1.0,"anomaly ordering changed");
            let (unhealthy,_)=provider_status_meta("unhealthy");
            layout::text_in(&first.shapes,unhealthy,Some(channels));
            let total=i18n::tf("{} 个渠道",&[&12]);
            layout::text_in(&first.shapes,&total,Some(channels));
            assert!(row(&first,"scroll-channel-10",channels).is_none(),"dense channel rows exceeded viewport");
            let top_model=row(&first,"scroll-model-00",models).expect("top model not visible");
            assert!(row(&first,"scroll-model-11",models).is_none(),"dense model rows exceeded viewport");
            // Native phased trackpad input applies the delta synchronously.
            // A lone discrete Move would retain a smoothed residual and can
            // intentionally scroll the outer page after reaching an inner edge.
            let wheel=|phase,delta|egui::Event::MouseWheel {unit:egui::MouseWheelUnit::Point,
                delta,phase,modifiers:egui::Modifiers::NONE};
            render(width,height,vec![egui::Event::PointerMoved(top_channel.center()),
                wheel(egui::TouchPhase::Start,Vec2::ZERO),wheel(egui::TouchPhase::Move,Vec2::new(0.0,-2000.0))]);
            render(width,height,vec![wheel(egui::TouchPhase::End,Vec2::ZERO)]);
            let frame=render(width,height,Vec::new());
            let current=layout::card(&frame.shapes,i18n::t("渠道健康"),dark);
            let current_models=layout::card(&frame.shapes,i18n::t("模型分布"),dark);
            assert!(row(&frame,"scroll-channel-10",current).is_some(),"scroll did not reach last sorted channel");
            layout::text_in(&frame.shapes,&total,Some(current));
            assert!((current.top()-channels.top()).abs()<=2.0,"channel header moved");
            let still_top=row(&frame,"scroll-model-00",current_models).expect("channel scroll moved independent model list");
            assert!((still_top.top()-top_model.top()).abs()<=2.0);
            render(width,height,vec![egui::Event::PointerMoved(still_top.center()),
                wheel(egui::TouchPhase::Start,Vec2::ZERO),wheel(egui::TouchPhase::Move,Vec2::new(0.0,-2000.0))]);
            render(width,height,vec![wheel(egui::TouchPhase::End,Vec2::ZERO)]);
            let frame=render(width,height,Vec::new());
            let current_models=layout::card(&frame.shapes,i18n::t("模型分布"),dark);
            let current_channels=layout::card(&frame.shapes,i18n::t("渠道健康"),dark);
            assert!(row(&frame,"scroll-model-11",current_models).is_some(),"scroll did not reach twelfth model");
            assert!(row(&frame,"scroll-channel-10",current_channels).is_some(),"model scroll moved independent channel list");
            assert!((current_models.top()-models.top()).abs()<=2.0,"model header moved");
            layout::text_in(&frame.shapes,"Token",Some(current_models));
            layout::text_in(&frame.shapes,i18n::t("请求数"),Some(current_models));
            // Desktop now intentionally displays the entire TOP12 in its
            // wider card; this must not clobber the narrow scroll state.
            let resized=render(1600.0,1000.0,Vec::new());
            let wide_channels=layout::card(&resized.shapes,i18n::t("渠道健康"),dark);
            let wide_models=layout::card(&resized.shapes,i18n::t("模型分布"),dark);
            assert!(row(&resized,"scroll-channel-10",wide_channels).is_some(),"desktop omitted last channel");
            assert!(row(&resized,"scroll-model-11",wide_models).is_some(),"reference desktop lost model scroll position");
            layout::text_in(&resized.shapes,"Token",Some(wide_models));
            let restored=render(900.0,1100.0,Vec::new());
            let channels=layout::card(&restored.shapes,i18n::t("渠道健康"),dark);
            let models=layout::card(&restored.shapes,i18n::t("模型分布"),dark);
            assert!(row(&restored,"scroll-channel-10",channels).is_some(),"channel offset lost on round-trip resize");
            assert!(row(&restored,"scroll-model-11",models).is_some(),"model offset lost on round-trip resize");
        }
    }

    // Wide metrics stay visible without a footer. A narrow layout may
    // collapse its resource group without hiding the wide dashboard metrics.
    #[test]
    fn modular_dashboard_resource_disclosure_survives_width_change() {
        use super::compact_layout_test_support as layout;
        fn count(shape:&egui::Shape,label:&str)->usize {
            match shape {
                egui::Shape::Text(t)=>if t.galley.text()==label {1}else{0},
                egui::Shape::Vec(shapes)=>shapes.iter().map(|s|count(s,label)).sum(),
                _=>0,
            }
        }
        let exists=|frame:&egui::FullOutput,label:&str| frame.shapes.iter().map(|s|count(&s.shape,label)).sum::<usize>();
        let rtk_name=hourly_tr("RTK 压缩尝试","RTK compression attempts");
        for dark in [false,true] {
            for ok in [true,false] {
                let snap=Snapshot {ok,version:"fixture".into(),providers:vec![
                    crate::gateway::ProviderView {name:"fixture-channel".into(),computed_status:"healthy".into(),..Default::default()}
                ],..Default::default()};
                let rtk=RtkView {enabled:true,attempted:403_000_000,replaced:100_000_000,
                    unchanged_or_failed:303_000_000,saved_chars:1_303_000_000,elapsed_ms:1500,requests:83_000_000};
                let usage=UsageView {range:DashboardRange::Day,..Default::default()};
                let history=crate::gateway::UsageHistory::new(crate::kernel::repaint::repaint_fn(||{}));
                let ctx=egui::Context::default();
                theme::apply_light(&ctx);
                theme::set_graphite(&ctx,dark);
                ctx.all_styles_mut(|style|style.animation_time=0.0);
                let mut range=DashboardRange::Day;
                let mut heat=HeatRange::Week;
                let mut render=|width:f32,height:f32,events:Vec<egui::Event>| {
                    ctx.run_ui(egui::RawInput {
                        screen_rect:Some(Rect::from_min_size(Pos2::ZERO,Vec2::new(width,height))),
                        events,..Default::default()
                    },|ui| {
                        let _=show(ui,&snap,Some(&usage),&history,false,None,None,None,None,&mut range,&mut heat,Some(&rtk));
                    })
                };
                render(1600.0,1000.0,Vec::new());
                let desktop=render(1600.0,1000.0,Vec::new());
                let overview=layout::card(&desktop.shapes,i18n::t("今日 Token 构成"),dark);
                assert_eq!(exists(&desktop,i18n::t("供应商")),if ok {1}else{0});
                assert_eq!(exists(&desktop,i18n::t("健康快照")),if ok {1}else{0});
                assert_eq!(exists(&desktop,rtk_name),1);
                assert_eq!(exists(&desktop,i18n::t("资源与服务状态")),0);
                assert_eq!(exists(&desktop,i18n::t("RTK 压缩累计统计")),0);
                assert_eq!(exists(&desktop,i18n::t("近365天活跃统计")),0);
                if ok {
                    let supplier=layout::card(&desktop.shapes,i18n::t("供应商"),dark);
                    assert!(supplier.bottom()<=overview.top()+1.0,"resources must fit ahead of charts");
                    let request=layout::card(&desktop.shapes,i18n::t("请求数"),dark);
                    assert!((supplier.top()-request.top()).abs()<2.0,"wide KPI and resources did not share row");
                }
                for label in ["403M","303M","1.3B","1.5s"] {
                    layout::text(&desktop.shapes,label);
                }
                if !ok {
                    for label in [i18n::t("供应商"),i18n::t("模型"),i18n::t("密钥"),i18n::t("路由策略"),"fixture-channel"] {
                        assert_eq!(exists(&desktop,label),0,"fabricated live resource data: {label}");
                    }
                }
                render(900.0,1100.0,Vec::new());
                let narrow=render(900.0,1100.0,Vec::new());
                let pos=layout::text(&narrow.shapes,hourly_tr("资源","Resources")).center();
                let pointer=|pressed|egui::Event::PointerButton {pos,button:egui::PointerButton::Primary,
                    pressed,modifiers:egui::Modifiers::NONE};
                render(900.0,1100.0,vec![egui::Event::PointerMoved(pos)]);
                render(900.0,1100.0,vec![pointer(true)]);
                render(900.0,1100.0,vec![pointer(false)]);
                let desktop=render(1600.0,1000.0,Vec::new());
                assert_eq!(exists(&desktop,rtk_name),1);
                assert_eq!(exists(&desktop,i18n::t("供应商")),if ok {1}else{0});
                let narrow=render(900.0,1100.0,Vec::new());
                assert_eq!(exists(&narrow,rtk_name),0,"narrow group reopened after resize");
            }
        }
    }

    #[test]
    fn dashboard_topology_retained_failed_requests_not_failed_dispatches() {
        use super::compact_layout_test_support as layout;
        use crate::ui::live_flow_page::{LivePreview,PreviewGroup};
        for (failed_requests,failed_attempts) in [(0,1),(1,2)] {
            let ctx=egui::Context::default();
            theme::apply_light(&ctx);
            let p=LivePreview {
                groups:[Some(PreviewGroup::from_sample("fixture-provider",0,0,failed_attempts,None)),None,None],
                failed_requests_retained:failed_requests,..Default::default()
            };
            let out=ctx.run_ui(egui::RawInput {
                screen_rect:Some(Rect::from_min_size(Pos2::ZERO,Vec2::new(1200.0,560.0))),
                ..Default::default()
            },|ui| draw_live_group_links(ui,&p,174.0));
            layout::text(&out.shapes,&format!("{} {}",hourly_tr("保留失败请求","Retained failed requests"),failed_requests));
            layout::text(&out.shapes,&format!("{} 0  {} 0  {} {}",
                hourly_tr("在途","Active"),hourly_tr("返回","Return"),
                hourly_tr("派发失败","Failed attempts"),failed_attempts));
        }
    }

    #[test]
    fn compact_reference_headers_keep_legend_and_activity_stats_disjoint() {
        use super::compact_layout_test_support as layout;
        let mut history=crate::gateway::UsageHistory::new(crate::kernel::repaint::repaint_fn(||{}));
        let start=chrono::NaiveDate::from_ymd_opt(2026,11,25).unwrap();
        history.year.value=Some((0..30).map(|i|DayView {
            date:(start+chrono::Duration::days(i)).format("%Y-%m-%d").to_string(),
            requests:100_000_000, errors:100, prompt_tokens:100_000, completion_tokens:50_000,
            ..Default::default()
        }).collect());
        for dark in [false,true] {
            let ctx=egui::Context::default();
            theme::apply_light(&ctx);
            theme::set_graphite(&ctx,dark);
            let frame=ctx.run_ui(egui::RawInput{
                screen_rect:Some(Rect::from_min_size(Pos2::ZERO,Vec2::new(900.0,560.0))),
                ..Default::default()
            },|ui| {
                reference_lane(ui,240.0,164.0,|ui| reference_trend_panel(ui,DashboardRange::Month,None,&history,None));
                reference_lane(ui,240.0,164.0,|ui| reference_activity_summary(ui,&history,None,None,true));
            });
            for labels in [
                [hourly_tr("Token 趋势","Token trend"),hourly_tr("输入","Input"),hourly_tr("输出","Output"),hourly_tr("空缺 = 未知 · 基线 = 零","Gap = unknown · baseline = zero")],
                [hourly_tr("近30天活动","30-day activity"),hourly_tr("请求","Requests"),hourly_tr("错误","Errors"),hourly_tr("活跃天","Active days")],
            ] {
                let bounds=labels.iter().map(|label| layout::text(&frame.shapes,label)).collect::<Vec<_>>();
                for (i,a) in bounds.iter().enumerate() {
                    for b in &bounds[i+1..] {
                        assert!(!a.shrink(0.5).intersects(b.shrink(0.5)), "overlapping header text: {labels:?}: {a:?} {b:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn reference_anomaly_seven_rows_and_all_six_metrics_fit_fixed_card() {
        use super::compact_layout_test_support as layout;
        let snap=Snapshot {ok:true,providers:(0..7).map(|i|crate::gateway::ProviderView {
            name:format!("exception-fixture-{i}"),
            computed_status:(if i<2{"unhealthy"}else if i<4{"exhausted"}else{"degraded"}).into(),
            ..Default::default()
        }).collect(),..Default::default()};
        let live=crate::ui::live_flow_page::LivePreview {
            active_requests:103,waiting_requests:104,active_useful_output_observed:105,
            downstream_recent:106,sample_first_data_p95_ms:Some(107),failed_requests_retained:108,
            age_ms:700,..Default::default()
        };
        let alert=BreakerAlert{open:vec![("fixture-circuit".into(),2)],half_open:vec![]};
        for dark in [false,true] {
            let ctx=egui::Context::default();
            theme::apply_light(&ctx);
            theme::set_graphite(&ctx,dark);
            let frame=ctx.run_ui(egui::RawInput{screen_rect:Some(Rect::from_min_size(Pos2::ZERO,Vec2::new(1600.0,1000.0))),..Default::default()},|ui| {
                reference_lane(ui,500.0,338.0,|ui| reference_anomaly_panel(ui,&snap,Some(&alert),Some(live),None));
            });
            let card=layout::card(&frame.shapes,hourly_tr("异常待处理","Exceptions"),dark);
            for i in 0..7 {layout::text_in(&frame.shapes,&format!("exception-fixture-{i}"),Some(card));}
            for (cn,en,value) in [
                ("采样在途","Sample active","103"),("等待态","Waiting","104"),
                ("有效输出","Useful output","105"),("下游入队","Enqueue","106"),
                ("采样首包P95","Sample first data P95","107ms"),("保留失败","Retained failures","108")
            ] {
                layout::text_in(&frame.shapes,hourly_tr(cn,en),Some(card));
                layout::text_in(&frame.shapes,value,Some(card));
            }
        }
    }

    #[test]
    fn reference_kpi_sparklines_fit_both_widths_and_unknown_data_is_not_zero() {
        let buckets=vec![
            DashboardTrendBucket {label:"a".into(),token:Some((10,5)),requests:Some(10),errors:Some(1)},
            DashboardTrendBucket {label:"b".into(),token:Some((20,10)),requests:Some(20),errors:Some(0)},
            DashboardTrendBucket {label:"gap".into(),token:None,requests:None,errors:None},
            DashboardTrendBucket {label:"zero".into(),token:Some((0,0)),requests:Some(0),errors:Some(0)},
        ];
        for dark in [false,true] {
            for (width,height) in [(190.0,19.0),(360.0,28.0)] {
                let ctx=egui::Context::default();
                theme::apply_light(&ctx);
                theme::set_graphite(&ctx,dark);
                let output=ctx.run_ui(egui::RawInput {
                    screen_rect:Some(Rect::from_min_size(Pos2::ZERO,Vec2::new(900.0,560.0))),
                    ..Default::default()
                },|ui| {
                    for kind in 0..3 {
                        reference_kpi_sparkline(ui,&buckets,kind,width,height);
                    }
                    reference_kpi_sparkline(ui,&[],0,width,height);
                });
                let segments=output.shapes.iter().filter(|s|matches!(&s.shape,egui::Shape::LineSegment{..})).count();
                // Three axes and at least one actual adjacent pair per metric.
                // Missing bins must not prevent valid segments being painted.
                assert!(segments>=6,"missing chart strokes");
                assert!(output.shapes.iter().all(|s|match &s.shape {
                    egui::Shape::LineSegment {points,..} => (points[0].x-points[1].x).abs()<0.01 || (points[0].y-points[1].y).abs()<0.01,
                    _=>true,
                }),"discrete bucket charts must not interpolate diagonally");
                assert!(output.shapes.iter().any(|s|matches!(&s.shape,egui::Shape::Text(t) if t.galley.text()==hourly_tr("暂无趋势","No trend data"))));
            }
        }
    }

    #[test]
    fn dashboard_heatmap_period_height_and_annual_zoom() {
        for fit in [8.0,18.0,64.0,240.0] {
            let size=heat_cell_size(fit,false,1.0);
            assert_eq!(size.y,20.0);
            assert!(size.x>=8.0 && size.x<=64.0);
        }
        let normal=heat_cell_size(9.0,true,1.0);
        let small=heat_cell_size(9.0,true,0.75);
        let large=heat_cell_size(9.0,true,2.0);
        assert_eq!(normal.x,normal.y);
        assert_eq!(large,normal*2.0);
        assert!(small.x<normal.x);
        assert_eq!(large.x,large.y);
    }

    #[test]
    fn dashboard_short_surface_keeps_period_live_and_channel_rows_visible() {
        use super::compact_layout_test_support as layout;
        let snap=Snapshot {ok:true,providers:(0..12).map(|i|crate::gateway::ProviderView {
            name:format!("short-channel-{i:02}"),computed_status:if i==11 {"unhealthy".into()}else{"healthy".into()},
            ..Default::default()
        }).collect(),..Default::default()};
        let usage=UsageView {range:DashboardRange::Day,
            summary:crate::gateway::UsageSummary {
                requests:1_266_000_000,success:1_265_999_000,errors:1_000,
                total_tokens:3_575_000_000,reported_tokens:3_571_000_000,estimated_tokens:4_000_000,
                ..Default::default()
            },
            models:(0..12).map(|i|crate::gateway::ModelUsage {
                model_id:format!("short-model-{i:02}"),provider:"short-channel-00".into(),
                total_tokens:303_456_789-i as u64,requests:123_456-i as u64,..Default::default()
            }).collect(),..Default::default()};
        let mut history=crate::gateway::UsageHistory::new(crate::kernel::repaint::repaint_fn(||{}));
        let start=chrono::NaiveDate::from_ymd_opt(2026,1,1).unwrap();
        history.year.value=Some((0..365).map(|i|DayView {
            date:(start+chrono::Duration::days(i)).format("%Y-%m-%d").to_string(),
            requests:if i%3==0 {0}else{10},success:if i%3==0 {0}else{10},errors:0,
            prompt_tokens:100,completion_tokens:10,
        }).collect());
        let live=crate::ui::live_flow_page::LivePreview {active_attempts:3,upstream_recent:2,
            downstream_recent:1,age_ms:700,..Default::default()};
        for dark in [false,true] {
            let ctx=egui::Context::default();
            theme::apply_light(&ctx);
            theme::set_graphite(&ctx,dark);
            ctx.all_styles_mut(|style| {
                style.animation_time=0.0;
                style.scroll_animation=egui::style::ScrollAnimation::none();
            });
            let mut range=DashboardRange::Day;
            let mut heat=HeatRange::Year;
            let mut changed=false;
            let mut render=|events:Vec<egui::Event>| {
                ctx.run_ui(egui::RawInput {
                    // Exercise the real entry with an extra 70 px for the
                    // outer app/fixture header, not an isolated child card.
                    screen_rect:Some(Rect::from_min_size(Pos2::ZERO,Vec2::new(900.0,560.0))),
                    events,..Default::default()
                },|ui| {
                    ui.add_space(70.0);
                    let (_,switched,_) = show_with_live(ui,&snap,Some(&usage),&history,false,None,None,None,None,
                        &mut range,&mut heat,None,Some(live));
                    changed|=switched;
                })
            };
            let first=render(Vec::new());
            let shapes=&first.shapes;
            let heading=layout::text(shapes,i18n::t("仪表盘"));
            let refresh=layout::text(shapes,i18n::t("刷新"));
            assert!((heading.center().y-refresh.center().y).abs()<18.0,"refresh escaped compact toolbar");
            for period in [DashboardRange::Day, DashboardRange::Week, DashboardRange::Month] {
                // Header scope label must be on this line, not the lower
                // independent activity control of the same localized name.
                let bounds=layout::text(shapes,period.label());
                assert!((heading.center().y-bounds.center().y).abs()<18.0,"period escaped compact toolbar");
            }
            let kpi=layout::card(shapes,i18n::t("请求数"),dark);
            layout::text_in(shapes,&kpi_abbreviation("1,266,000,000").unwrap(),Some(kpi));
            assert_eq!(kpi_abbreviation("1,266,000,000").as_deref(),Some("1.27B"));
            let rate=layout::card(shapes,i18n::t("成功率"),dark);
            layout::text_in(shapes,">99.9%",Some(rate));
            assert!(kpi.height()<82.0,"short KPI exceeds density budget");
            let trend=layout::card(shapes,hourly_tr("Token 趋势","Token trend"),dark);
            let activity=layout::card(shapes,hourly_tr("近30天活动","30-day activity"),dark);
            let anomaly=layout::card(shapes,hourly_tr("异常待处理","Exceptions"),dark);
            let rankings=layout::card(shapes,hourly_tr("Top 模型","Top models"),dark);
            let channels=layout::card(shapes,hourly_tr("渠道健康摘要","Channel health summary"),dark);
            let keys=layout::card(shapes,hourly_tr("Key 池","Key pool"),dark);
            layout::no_overlap(trend,activity,true);
            layout::no_overlap(activity,anomaly,true);
            layout::no_overlap(rankings,channels,true);
            layout::no_overlap(channels,keys,true);
            assert!(rankings.top()>=trend.bottom()-1.0,"V6 rows overlap");
            assert!(keys.bottom()<=550.0 && anomaly.bottom()<=550.0,"V6 first fold clipped");
            layout::text_in(shapes,"short-channel-11",Some(channels));
            layout::text_in(shapes,"short-model-00",Some(rankings));
            // The jump is an actual short toolbar menu interaction, not
            // merely a geometry calculation or the presence of an offscreen
            // shape. It must move the outer page, not a nested model list.
            let jump=layout::text(shapes,hourly_tr("图表定位 ↓","Jump to ↓"));
            assert!((heading.center().y-jump.center().y).abs()<18.0,"jump menu escaped toolbar");
            let click=|render:&mut dyn FnMut(Vec<egui::Event>)->egui::FullOutput,pos:Pos2| {
                let pointer=|pressed|egui::Event::PointerButton {pos,button:egui::PointerButton::Primary,
                    pressed,modifiers:egui::Modifiers::NONE};
                render(vec![egui::Event::PointerMoved(pos)]);
                render(vec![pointer(true)]);
                render(vec![pointer(false)]);
                render(Vec::new())
            };
            // Models have deliberately moved below the initial monitoring
            // row; actual jump and internal scrolling must both work.
            let opened=click(&mut render,jump.center());
            let item=layout::text(&opened.shapes,hourly_tr("模型排行 / Top12","Model rankings / Top12"));
            click(&mut render,item.center());
            let model_frame=render(Vec::new());
            let model=layout::card(&model_frame.shapes,i18n::t("模型分布"),dark);
            let first_model=layout::text_in(&model_frame.shapes,"short-model-00",Some(model));
            layout::text_in(&model_frame.shapes,"short-model-03",Some(model));
            assert!(model.bottom()<=550.0,"jump did not expose complete model viewport");
            let model_wheel=|phase,delta|egui::Event::MouseWheel {unit:egui::MouseWheelUnit::Point,
                delta,phase,modifiers:egui::Modifiers::NONE};
            render(vec![egui::Event::PointerMoved(first_model.center()),
                model_wheel(egui::TouchPhase::Start,Vec2::ZERO),
                model_wheel(egui::TouchPhase::Move,Vec2::new(0.0,-2000.0))]);
            render(vec![model_wheel(egui::TouchPhase::End,Vec2::ZERO)]);
            let scrolled=render(Vec::new());
            let scrolled_model=layout::card(&scrolled.shapes,i18n::t("模型分布"),dark);
            layout::text_in(&scrolled.shapes,"short-model-11",Some(scrolled_model));
            assert!((scrolled_model.top()-model.top()).abs()<2.0,"model scroll moved page");
            render(vec![egui::Event::PointerMoved(Pos2::new(878.0,300.0)),
                model_wheel(egui::TouchPhase::Start,Vec2::ZERO),
                model_wheel(egui::TouchPhase::Move,Vec2::new(0.0,2500.0))]);
            render(vec![model_wheel(egui::TouchPhase::End,Vec2::ZERO)]);
            let top=render(Vec::new());
            let jump=layout::text(&top.shapes,hourly_tr("图表定位 ↓","Jump to ↓"));
            let opened=click(&mut render,jump.center());
            let item=layout::text(&opened.shapes,hourly_tr("活跃度 / 热力图","Activity / heatmap"));
            click(&mut render,item.center());
            let reached=render(Vec::new());
            let activity=layout::text(&reached.shapes,hourly_tr("近30天活动","30-day activity"));
            assert!(activity.top()>=70.0 && activity.bottom()<560.0,"activity anchor not visible");
            // Return to the top with normal outer-page wheel input. Avoid
            // hovering any virtualized channel/model row.
            let wheel=|phase,delta|egui::Event::MouseWheel {unit:egui::MouseWheelUnit::Point,
                delta,phase,modifiers:egui::Modifiers::NONE};
            render(vec![egui::Event::PointerMoved(Pos2::new(878.0,300.0)),
                wheel(egui::TouchPhase::Start,Vec2::ZERO),
                wheel(egui::TouchPhase::Move,Vec2::new(0.0,2500.0))]);
            render(vec![wheel(egui::TouchPhase::End,Vec2::ZERO)]);
            let top=render(Vec::new());
            layout::text(&top.shapes,i18n::t("仪表盘"));
            let pos=layout::text(&top.shapes,DashboardRange::Week.label()).center();
            let frame=click(&mut render,pos);
            drop(render);
            assert_eq!(range,DashboardRange::Week);
            assert_eq!(heat,HeatRange::Year);
            assert!(changed,"range control emitted no actual scope change");
            // The prior Day snapshot is still supplied, but must not paint
            // its KPI on the newly selected Week scope.
            fn has(shape:&egui::Shape,label:&str)->bool {
                match shape {egui::Shape::Text(t)=>t.galley.text()==label,
                    egui::Shape::Vec(shapes)=>shapes.iter().any(|s|has(s,label)),_=>false}
            }
            assert!(!frame.shapes.iter().any(|s|has(&s.shape,"1,266,000,000")||has(&s.shape,"1.27B")),
                "old day total escaped range validation");
        }
    }

    #[test]
    fn dashboard_success_rate_preserves_exact_endpoints_and_rounding_boundaries() {
        for (requests, success, expected) in [
            (0, 0, "—"), (0, 1, "—"), (1, 2, "—"),
            (100, 0, "0.0%"), (100, 100, "100.0%"),
            (10_000, 1, "<0.1%"), (10_000, 4, "<0.1%"),
            (10_000, 5, "0.1%"), (10_000, 9_994, "99.9%"),
            (10_000, 9_995, ">99.9%"), (10_000, 9_999, ">99.9%"),
            (1_266_000_000, 1_265_999_000, ">99.9%"),
            (3, 1, "33.3%"), (3, 2, "66.7%"),
            (u64::MAX, 0, "0.0%"), (u64::MAX, 1, "<0.1%"),
            (u64::MAX, u64::MAX-1, ">99.9%"),
            (u64::MAX, u64::MAX, "100.0%"),
        ] {
            assert_eq!(success_rate_text(requests,success),expected,
                "requests={requests}, success={success}");
        }
        use super::compact_layout_test_support as layout;
        // Exercise the actual dashboard KPI renderer in both themes, not only
        // the formatter. Errors are shown independently, not used to infer
        // success. The exact recorded numerator and denominator remain visible.
        let usage = UsageView {
            range: DashboardRange::Day,
            summary: crate::gateway::UsageSummary {
                requests:1_266_000_000, success:1_265_999_000, errors:1_000,
                ..Default::default()
            },
            ..Default::default()
        };
        for dark in [false,true] {
            let ctx=egui::Context::default();
            theme::apply_light(&ctx);
            theme::set_graphite(&ctx,dark);
            let frame=ctx.run_ui(egui::RawInput {
                screen_rect:Some(Rect::from_min_size(Pos2::ZERO,Vec2::new(900.0,560.0))),
                ..Default::default()
            },|ui| g::scope(ui,|ui| metric_grid(ui,Some(&usage))));
            let rate=layout::card(&frame.shapes,i18n::t("成功率"),dark);
            let requests=layout::card(&frame.shapes,i18n::t("请求数"),dark);
            let errors=layout::card(&frame.shapes,i18n::t("错误"),dark);
            layout::text_in(&frame.shapes,">99.9%",Some(rate));
            layout::text_in(&frame.shapes,"1,266,000,000",Some(requests));
            layout::text_in(&frame.shapes,&i18n::tf("{} 次成功",&[&fmt_num(usage.summary.success)]),Some(requests));
            layout::text_in(&frame.shapes,"1,000",Some(errors));
        }
        // The explicit error-count mini-chart label lives only in the
        // reference KPI wall, not the legacy metric_grid above; assert it
        // against the actual reference_kpis render, inside its own card.
        let snap=Snapshot::default();
        let history=crate::gateway::UsageHistory::new(crate::kernel::repaint::repaint_fn(||{}));
        for dark in [false,true] {
            for (width,height) in [(1600.0,1000.0),(900.0,560.0)] {
                let ctx=egui::Context::default();
                theme::apply_light(&ctx);
                theme::set_graphite(&ctx,dark);
                let frame=ctx.run_ui(egui::RawInput {
                    screen_rect:Some(Rect::from_min_size(Pos2::ZERO,Vec2::new(width,height))),
                    ..Default::default()
                },|ui| g::scope(ui,|ui| reference_kpis(ui,Some(&usage),&snap,&history,DashboardRange::Day)));
                let rate=layout::card(&frame.shapes,i18n::t("成功率"),dark);
                layout::text_in(&frame.shapes,">99.9%",Some(rate));
                layout::text_in(&frame.shapes,"1,000",Some(rate));
                // Mini chart plots error counts; the label is explicit and
                // visible inside the success-rate card, not only on hover.
                layout::text_in(&frame.shapes,hourly_tr("错误数","Errors"),Some(rate));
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
    fn breaker_alert_default_disclosure_keeps_many_circuits_to_one_row() {
        use super::compact_layout_test_support as layout;
        let circuits: Vec<_> = (0..16).map(|i| cv(&format!("fixture::model::key-{i}"), "open", 4)).collect();
        let alert = breaker_alert(Some(&circuits)).unwrap();
        for dark in [false, true] {
            for width in [900.0,1600.0] {
                let ctx=egui::Context::default();
                theme::apply_light(&ctx);
                theme::set_graphite(&ctx,dark);
                let frame=ctx.run_ui(egui::RawInput {
                    screen_rect:Some(Rect::from_min_size(Pos2::ZERO,Vec2::new(width,560.0))),
                    ..Default::default()
                },|ui| g::scope(ui,|ui| {
                    breaker_alert_card(ui,&alert);
                    ui.label("fixture-after-alert");
                }));
                let heading=layout::text(&frame.shapes,&breaker_alert_summary(&alert));
                let next=layout::text(&frame.shapes,"fixture-after-alert");
                assert!(next.top()-heading.top() < 48.0,
                    "collapsed alert displaces dashboard: {heading:?}, {next:?}");
            }
        }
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
