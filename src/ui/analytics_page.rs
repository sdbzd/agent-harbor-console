//! 分析：用量、任务分布、模型失败、元数据统计
//! 数据源：/admin/metadata/usage/*、/admin/metadata/tasks、/admin/metadata、/admin/status

use crate::kernel::i18n;
use crate::gateway::{AnalyticsView, ModelUsageDay, Snapshot, TaskView};
use crate::theme::*;
use crate::widgets::{ago, compact_data_table, data_table, fmt_latency, fmt_num};
use super::trace_page::observation_skin::{
    self as skin, badge, bar_chart, card, divider, fetch_freshness, hbar, kv,
    muted, page_header, primary_button, section_title, segmented, stat_grid,
};
use egui::{Align, Frame, Label, Layout, Margin, RichText, Ui};
#[cfg(test)]
use egui::Vec2;
use egui_extras::Column;

mod overview;

pub struct AnalyticsUi {
    pub tab: usize, // 0 用量 1 任务分布 2 模型失败 3 元数据统计
    pub search: String,
    model_usage_selection: Option<(String, String)>,
    model_usage_date: Option<String>,
    context: super::context_inspector::ContextInspectorUi,
    heat: crate::gateway::HeatRange,
    metadata_error: Option<String>,
    metadata_loaded_at: Option<std::time::Instant>,
    overview: overview::OverviewUi,
}

fn context_tab_label() -> &'static str {
    if i18n::is_zh() { "上下文检查" } else { "Context inspector" }
}

impl Default for AnalyticsUi {
    fn default() -> Self {
        Self { tab: 0, search: String::new(), model_usage_selection: None,
            model_usage_date: None,
            context: super::context_inspector::ContextInspectorUi::default(),
            heat: crate::gateway::HeatRange::Month, metadata_error: None, metadata_loaded_at: None, overview: overview::OverviewUi::default() }
    }
}

impl AnalyticsUi {
    pub(crate) fn overview_default() -> Self { Self { tab: 5, ..Default::default() } }
    pub(crate) fn poll_overview(&mut self) { self.overview.poll(); }
    pub(crate) fn ensure_overview(&mut self, base: &str) { self.overview.ensure(base); }
    pub(crate) fn force_overview(&mut self, base: &str) { self.overview.force(base); }
    pub(crate) fn retry_overview(&mut self) { self.overview.retry(); }
    pub(crate) fn reset_overview(&mut self) { self.overview.reset(); }
    pub(crate) fn reset_context_inspector(&mut self) { self.context.reset(); }
    pub(crate) fn metadata_loaded(&mut self) {
        self.metadata_error = None;
        self.metadata_loaded_at = Some(std::time::Instant::now());
    }
    pub(crate) fn metadata_failed(&mut self, error: String) { self.metadata_error = Some(error); }
    pub(crate) fn reset_metadata(&mut self) {
        self.metadata_error = None;
        self.metadata_loaded_at = None;
    }
}

pub fn show(
    ui: &mut Ui,
    _snap: &Snapshot,
    analytics: Option<&AnalyticsView>,
    tasks: Option<&Vec<TaskView>>,
    history: &crate::gateway::UsageHistory,
    loading: bool,
    aui: &mut AnalyticsUi,
    base: &str,
) -> bool {
    show_with_overview(ui, _snap, analytics, tasks, history, loading, aui, base, None, None)
}

pub(crate) fn show_with_overview(
    ui: &mut Ui, snap: &Snapshot, analytics: Option<&AnalyticsView>, tasks: Option<&Vec<TaskView>>,
    history: &crate::gateway::UsageHistory, loading: bool, aui: &mut AnalyticsUi, base: &str,
    circuits: Option<&Vec<crate::gateway::CircuitView>>, live: Option<crate::ui::live_flow_page::LivePreview>,
) -> bool {
    let mut refresh = false;
    let horizontal_margin = crate::widgets::page_margin_x(ui);
    Frame::new()
        .inner_margin(Margin {
            left: horizontal_margin,
            right: horizontal_margin,
            top: if aui.tab == 5 { 4 } else { 14 },
            bottom: if aui.tab == 5 { 4 } else { 20 },
            ..Default::default()
        })
        .show(ui, |ui| {
            if aui.tab == 5 {
                refresh |= overview::toolbar(ui, aui, loading);
                if aui.tab == 5 { overview::show(ui, aui, snap, analytics, circuits, live); }
                // Detail selection takes effect next frame, preserving a single
                // row of overview controls and legacy detail tabs exactly.
                return;
            }
            page_header(
                ui,
                i18n::t("分析"),
                if aui.tab == 5 { "" } else { i18n::t("用量、任务分布、模型失败与元数据统计") },
                |ui| {
                    if aui.tab != 4 && primary_button(ui, i18n::t("刷新")).clicked() {
                        refresh = true;
                    }
                    if loading && aui.tab != 4 {
                        ui.label(RichText::new(i18n::t("加载中…")).small().color(skin::color(ui, TEXT_MUTED)));
                    }
                },
            );
            ui.add_space(if aui.tab == 5 { 2.0 } else { 10.0 });
            aui.tab = segmented(ui, &[i18n::t("用量"), i18n::t("任务分布"), i18n::t("模型失败"), i18n::t("元数据统计"), context_tab_label(), if i18n::is_zh() { "总览" } else { "Overview" }], aui.tab);
            ui.add_space(if aui.tab == 5 { 2.0 } else { 10.0 });
            if aui.tab == 0 {
                if let Some(t) = history.analytics_lifetime.loaded_at {
                    muted(ui, &i18n::tf("上次成功读取：{} 秒前", &[&t.elapsed().as_secs()]));
                }
                if let Some(e) = history.analytics_lifetime.err.as_deref() {
                    // value/loaded_at 区分：有保留数据才称上次成功；首次失败下方无数据，不假称保留
                    let msg = if history.analytics_lifetime.value.is_some() || history.analytics_lifetime.loaded_at.is_some() {
                        i18n::tf("累计用量读取失败：{}（下方累计用量为上次成功数据，可点右上「刷新」重试）", &[&e])
                    } else {
                        i18n::tf("累计用量首次读取失败：{}（尚无可用累计用量数据，可点右上「刷新」重试）", &[&e])
                    };
                    ui.add(egui::Label::new(RichText::new(msg).color(skin::color(ui, AMBER))).wrap());
                }
            }
            if matches!(aui.tab, 2 | 3) {
                if let Some(t) = aui.metadata_loaded_at {
                    muted(ui, &i18n::tf("上次成功读取：{} 秒前", &[&t.elapsed().as_secs()]));
                }
                if let Some(e) = aui.metadata_error.as_deref() {
                    let msg = if analytics.is_some() {
                        i18n::tf("元数据统计读取失败：{}（保留上次成功数据，可刷新重试）", &[&e])
                    } else {
                        i18n::tf("元数据统计读取失败：{}（尚无数据，可刷新重试）", &[&e])
                    };
                    ui.add(Label::new(RichText::new(msg).color(skin::color(ui, AMBER))).wrap());
                }
            }
            if aui.tab == 5 { return; }
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .scroll_bar_visibility(
                    egui::containers::scroll_area::ScrollBarVisibility::AlwaysVisible,
                )
                .show(ui, |ui| match aui.tab {
                    0 => tab_usage(ui, history, aui),
                    1 => tab_tasks(ui, tasks, aui),
                    2 => tab_models(ui, analytics),
                    3 => tab_meta(ui, analytics),
                    _ => aui.context.show(ui, base),
                });
        });
    refresh
}

// ── 用量 ─────────────────────────────────────────────────────────────

fn tab_usage(
    ui: &mut Ui,
    history: &crate::gateway::UsageHistory,
    aui: &mut AnalyticsUi,
) {
    daily_model_usage(ui, &history.model_week, aui);
    ui.add_space(14.0);
    // 【准确显示 · 勿回退】这四张卡必须同源。
    // 旧实现用 `snap.total_requests` / `snap.total_errors`（网关进程内 `AtomicU64`，
    // 重启归零）配「累计 token」（`model_usage` 的**全生命周期**，365 天），
    // 于是「累计请求 29 次」和「累计 token 349,000」并排出现 —— 用户一眼就该看出不可能。
    // 现在四张全部取 `model_usage` 全生命周期（`life`），口径一致。
    // Analytics lifetime is independent of the Dashboard's selected range.
    let life = history.analytics_lifetime.value.as_ref();
    let total = life.map(|l| l.requests).unwrap_or(0);
    let total_display = life.map(|l| fmt_num(l.requests)).unwrap_or_else(|| "—".to_string());
    let errors_display = life.map(|l| fmt_num(l.errors)).unwrap_or_else(|| "—".to_string());
    let errors = life.map(|l| l.errors).unwrap_or(0);
    let rate = life.map(|l| l.success_rate()).unwrap_or(0.0);
    let life_tokens = life
        .map(|u| fmt_num(u.tokens()))
        .unwrap_or_else(|| "—".to_string());
    stat_grid(ui, &[
        (i18n::t("累计请求"), total_display, i18n::t("次").into(), TEXT),
        (i18n::t("成功率"), if total > 0 { format!("{rate:.1}%") } else { "—".into() }, String::new(),
            if total == 0 { TEXT_MUTED } else if rate >= 95.0 { GREEN } else if rate >= 60.0 { AMBER } else { RED }),
        (i18n::t("累计错误"), errors_display, i18n::t("次").into(), if errors > 0 { RED } else { TEXT_MUTED }),
        (i18n::t("累计 token"), life_tokens, String::new(), TEXT),
    ]);
    ui.add_space(14.0);

    // Seven buckets and seven daily rows fit a shared row on a desktop.
    // Reserve the full width for the denser 24-hour chart below.
    week_request_overview(ui, history);
    ui.add_space(10.0);

    {
            card(ui, |ui| {
                ui.set_width(ui.available_width());
                section_title(ui, i18n::t("近 24 小时"), i18n::t("按小时聚合"));
                ui.add_space(8.0);
                fetch_freshness(ui, &history.hours);
                let items: Vec<(String, f32, f32)> = history.hours.value.as_deref().unwrap_or(&[])
                    .iter()
                    .map(|h| {
                        (
                            h.hour.get(11..).unwrap_or(&h.hour).to_string(),
                            h.requests as f32,
                            h.errors as f32,
                        )
                    })
                    .collect();
                bar_chart(ui, &items, 165.0, BLUE, RED);
            });
    }
    // Secondary section: annual activity heatmap moved off the homepage
    // (v6 single-screen). Default range stays Month (recent 30 days).
    ui.add_space(14.0);
    let _ = super::dashboard_page::activity_card(ui, history, &mut aui.heat);
}

// Pair only when both panels have their readable minimum width; no fixed
// 300px height or manual column arithmetic. Both themes use the same rhythm.
fn responsive_pair(ui: &mut Ui, min_width: f32,
    left: impl FnOnce(&mut Ui), right: impl FnOnce(&mut Ui)) {
    if ui.available_width() >= min_width {
        ui.columns(2, |panels| {
            left(&mut panels[0]);
            right(&mut panels[1]);
        });
    } else {
        left(ui);
        ui.add_space(10.0);
        right(ui);
    }
}

fn week_request_overview(ui: &mut Ui, history: &crate::gateway::UsageHistory) {
    responsive_pair(ui, 1040.0,
        |ui| week_request_chart(ui,history),
        |ui| week_request_detail(ui,history));
}

fn week_request_chart(ui: &mut Ui, history: &crate::gateway::UsageHistory) {
    card(ui, |ui| {
        ui.set_width(ui.available_width());
        section_title(ui, i18n::t("近 7 天请求"), i18n::t("柱高 = 请求，红 = 错误"));
        ui.add_space(8.0);
        fetch_freshness(ui, &history.week);
        let items: Vec<(String, f32, f32)> = history.week.value.as_ref()
            .map(|days| {
                days.iter()
                    .map(|d| {
                        (
                            d.date.get(5..).unwrap_or(&d.date).to_string(),
                            d.requests as f32,
                            d.errors as f32,
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        bar_chart(ui, &items, 150.0, BLUE, RED);
    });
}

fn week_request_detail(ui: &mut Ui, history: &crate::gateway::UsageHistory) {
    card(ui, |ui| {
        ui.set_width(ui.available_width());
        section_title(ui, i18n::t("每日明细"), i18n::t("网关本地日期 · 请求 / 成功 / 错误 / Token"));
        ui.add_space(8.0);
        let days = history.week.value.as_deref().unwrap_or(&[]);
        if days.is_empty() {
            muted(ui, i18n::t("暂无用量记录"));
            return;
        }
        let rows: Vec<&_> = days.iter().rev().collect();
        let w = ui.available_width();
        if w < 450.0 {
            for d in rows {
                ui.horizontal_wrapped(|ui| {
                    ui.strong(&d.date);
                    muted(ui, &format!("{} {}",i18n::t("请求"),fmt_num(d.requests)));
                    muted(ui, &format!("{} {}",i18n::t("成功"),fmt_num(d.success)));
                    ui.colored_label(skin::color(ui,if d.errors>0 {RED}else{TEXT_MUTED}),
                        format!("{} {}",i18n::t("错误"),fmt_num(d.errors)));
                    muted(ui, &format!("Token {}",fmt_num(d.tokens())));
                });
            }
            return;
        }
        let body_height=(rows.len() as f32*(30.0+ui.spacing().item_spacing.y)+8.0).min(300.0);
        data_table(ui, "ana_daily", &[Column::initial(w * 0.20), Column::initial(w * 0.17), Column::initial(w * 0.17), Column::initial(w * 0.17), Column::remainder()], body_height)
            .header(30.0, |mut h| {
                for t in [i18n::t("日期"), i18n::t("请求"), i18n::t("成功"), i18n::t("错误"), "token"] {
                    h.col(|ui| {
                        ui.label(RichText::new(t).size(12.0).strong().color(skin::color(ui, TEXT)));
                    });
                }
            })
            .body(|body| {
                body.rows(30.0, rows.len(), |mut row| {
                    let d = rows[row.index()];
                    row.col(|ui| {
                        ui.label(RichText::new(&d.date).size(12.5));
                    });
                    row.col(|ui| muted(ui, &fmt_num(d.requests)));
                    row.col(|ui| muted(ui, &fmt_num(d.success)));
                    row.col(|ui| {
                        ui.label(
                            RichText::new(fmt_num(d.errors))
                                .size(11.5)
                                .color(skin::color(ui, if d.errors > 0 { RED } else { TEXT_MUTED })),
                        );
                    });
                    row.col(|ui| muted(ui, &fmt_num(d.tokens())));
                });
            });
    });
}

/// Uses persistent gateway day/model buckets, never the bounded request trace.
fn daily_model_usage(
    ui: &mut Ui,
    fetch: &crate::gateway::Fetcher<crate::gateway::ModelUsageWeek>,
    aui: &mut AnalyticsUi,
) {
    card(ui, |ui| {
        ui.set_width(ui.available_width());
        section_title(ui, i18n::t("模型每日 Token"), i18n::t("近 7 天 · 按网关本地日期"));
        fetch_freshness(ui, fetch);
        let Some(week) = fetch.value.as_ref() else {
            if !fetch.loading && fetch.err.is_none() {
                muted(ui, i18n::t("尚未读取模型每日用量"));
            }
            return;
        };
        let Some(models) = week.models.as_deref() else {
            muted(ui, i18n::t("当前网关未提供按模型的每日用量"));
            return;
        };
        let Some(today) = week.dates.last() else {
            muted(ui, i18n::t("暂无模型每日用量记录"));
            return;
        };

        let choices: std::collections::BTreeSet<_> = models
            .iter()
            .map(|row| (row.provider.as_str(), row.model_id.as_str()))
            .collect();
        if aui.model_usage_selection.as_ref().is_some_and(|(p, m)| {
            !choices.contains(&(p.as_str(), m.as_str()))
        }) {
            aui.model_usage_selection = None;
        }
        if aui.model_usage_date.as_ref().is_some_and(|d| {
            d == today || week.dates.binary_search(d).is_err()
        }) {
            aui.model_usage_date = None;
        }

        let model_label = |provider: &str, model: &str| format!("{model} · {provider}");
        let selected_model = aui.model_usage_selection.as_ref().map_or_else(
            || i18n::t("全部模型").to_owned(),
            |(p, m)| model_label(p, m),
        );
        egui::ComboBox::from_id_salt("daily-model-usage-filter")
            .selected_text(selected_model)
            .show_ui(ui, |ui| {
                if ui.selectable_label(aui.model_usage_selection.is_none(), i18n::t("全部模型")).clicked() {
                    aui.model_usage_selection = None;
                }
                for (provider, model) in choices {
                    let active = aui.model_usage_selection.as_ref().is_some_and(|(p, m)| p == provider && m == model);
                    if ui.selectable_label(active, model_label(provider, model)).clicked() {
                        aui.model_usage_selection = Some((provider.to_owned(), model.to_owned()));
                    }
                }
            });

        let filtered = models.iter().filter(|row| {
            aui.model_usage_selection.as_ref().is_none_or(|(provider, model)| {
                &row.provider == provider && &row.model_id == model
            })
        }).collect::<Vec<_>>();
        let series = week.dates.iter().rev().map(|date| {
            let counts = filtered.iter().filter(|row| &row.date == date)
                .fold((0u64, 0u64, 0u64), |(requests, input, output), row| (
                    requests.saturating_add(row.total_requests),
                    input.saturating_add(row.total_prompt_tokens),
                    output.saturating_add(row.total_completion_tokens),
                ));
            (date, counts)
        }).collect::<Vec<_>>();
        // These are one linked workflow: selecting a gateway-local date in
        // the calendar immediately updates the selected-day model detail.
        // A wide view can show both without squeezing the seven-column
        // detail below its measured minimum. Normal/narrow views keep the
        // same vertical reading order, labels and all data.
        ui.add_space(6.0);
        let width = ui.available_width() - ui.spacing().item_spacing.x;
        let calendar_min = model_usage_table_layout(ui, true, true).minimum_width();
        let detail_min = model_usage_table_layout(ui, false, true).minimum_width();
        if width >= calendar_min + detail_min {
            // Prefer the linked 39:61 flow, but reserve the measured minimum
            // for both tables. Font/locale changes may instead require stacking.
            let left = (width * 0.39).clamp(calendar_min, width - detail_min);
            let right = width - left;
            // Give nested scrolling tables a finite max-rect height hint;
            // a 0-height child could suppress every table body. egui allocates
            // only the used min_rect, so this is not a fixed panel height.
            let table_room = 240.0 + 120.0;
            ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(egui::Vec2::new(left, table_room), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(left);
                    daily_model_calendar(ui, &series, aui, today, true);
                });
                ui.allocate_ui_with_layout(egui::Vec2::new(right, table_room), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(right);
                    daily_model_detail(ui, &filtered, aui, today, true);
                });
            });
        } else {
            daily_model_calendar(ui, &series, aui, today, false);
            ui.add_space(9.0);
            daily_model_detail(ui, &filtered, aui, today, false);
        }
    });
}

fn daily_calendar_label() -> &'static str {
    if i18n::is_zh() { "每日合计" } else { "Daily totals" }
}

// The shared table helper reserves an 8pt gap between columns and uses
// ScrollStyle::solid(). Count widths are measured in the actual UI's
// monospace font, not guessed pixel counts: a common billion-token value
// must remain fully readable even in the compact two-panel layout.
const MODEL_USAGE_TABLE_GAP: f32 = 8.0;
const MODEL_USAGE_COMMON_COUNT: &str = "1,000,000,000";
const CALENDAR_NUMBER_HEADS: [(&str, &str, &str); 4] = [
    ("请求数", "请求", "Requests"),
    ("输入 Token", "输入Token", "In Tok."),
    ("输出 Token", "输出Token", "Out Tok."),
    ("总 Token", "总Token", "Total Tok."),
];
const DETAIL_NUMBER_HEADS: [(&str, &str, &str); 6] = [
    ("请求数", "请求", "Requests"),
    ("输入 Token", "输入Token", "In Tok."),
    ("输出 Token", "输出Token", "Out Tok."),
    ("已记录合计", "记录合计", "Recorded"),
    ("上游实报", "上游实报", "Reported"),
    ("本地估算", "本地估算", "Estimated"),
];

fn compact_number_head(spec: (&'static str, &'static str, &'static str), zh: bool) -> &'static str {
    if zh { spec.1 } else { spec.2 }
}

fn model_usage_headers(calendar: bool, compact: bool) -> Vec<(&'static str, &'static str)> {
    let specs: &[(&str, &str, &str)] = if calendar { &CALENDAR_NUMBER_HEADS } else { &DETAIL_NUMBER_HEADS };
    specs.iter().copied().map(|spec| {
        let full = i18n::t(spec.0);
        let visible = if compact { compact_number_head(spec, i18n::is_zh()) } else { full };
        (visible, full)
    }).collect()
}

fn measured_text_width(ui: &Ui, text: &str, style: egui::TextStyle) -> f32 {
    ui.painter().layout_no_wrap(text.to_owned(), style.resolve(ui.style()), egui::Color32::WHITE).size().x.ceil()
}

struct ModelUsageTableLayout {
    identity_min: f32,
    number_widths: Vec<f32>,
}
impl ModelUsageTableLayout {
    fn minimum_width(&self) -> f32 {
        self.identity_min + self.number_widths.iter().sum::<f32>()
            + MODEL_USAGE_TABLE_GAP * self.number_widths.len() as f32
            + egui::style::ScrollStyle::solid().allocated_width()
    }

    // The old fractional widths (and a different locale/font) cannot
    // safely seed this measured layout. The shared helper also incorporates
    // viewport width, so deliberate resizing persists within this layout.
    fn table_id(&self, base: &str, compact: bool) -> String {
        format!("{base}|{}|{}|{:.0}|{:?}", compact, i18n::is_zh(), self.identity_min, self.number_widths)
    }

    // All spare room belongs to the date or model/provider identity, never
    // to needless expansion of numeric columns. User resizing remains intact.
    fn columns(&self) -> Vec<Column> {
        std::iter::once(Column::remainder())
            .chain(self.number_widths.iter().map(|width| Column::initial(*width)))
            .collect()
    }
}

fn model_usage_table_layout(ui: &Ui, calendar: bool, compact: bool) -> ModelUsageTableLayout {
    let measured = |text: &str| measured_text_width(ui, text, egui::TextStyle::Monospace);
    // Include a small layout tolerance rather than shortening actual values.
    let count_width = measured(MODEL_USAGE_COMMON_COUNT) + 4.0;
    let headers = model_usage_headers(calendar, compact);
    let number_widths = headers.iter().enumerate().map(|(i, (visible, _))| {
        let minimum = if calendar && !compact && i + 1 == headers.len() {
            measured("1,000,000,000 Token") + 4.0
        } else { count_width };
        minimum.max(measured(visible) + 4.0)
    }).collect();
    let identity_min = if calendar {
        let label = format!("{} 2026-12-31", i18n::t("今天"));
        measured_text_width(ui, &label, egui::TextStyle::Body)
            + 2.0 * ui.spacing().button_padding.x + 4.0
    } else {
        // Long model names still use their existing full tooltip. Allocate
        // a meaningful identity column, not a single unreadable fragment.
        (measured("provider/long-model-name") + 4.0).max(
            measured_text_width(ui, i18n::t("模型 / 供应商"), egui::TextStyle::Body) + 4.0)
    };
    ModelUsageTableLayout { identity_min, number_widths }
}

fn daily_model_calendar(ui: &mut Ui, series: &[(&String, (u64, u64, u64))], aui: &mut AnalyticsUi, today: &String, paired: bool) {
    ui.strong(daily_calendar_label());
    ui.add_space(6.0);
    let table = model_usage_table_layout(ui, true, paired);
    if ui.available_width() + 0.01 >= table.minimum_width() {
        data_table(ui, &table.table_id("model-usage-calendar-measured", paired), &table.columns(), 218.0)
        .header(26.0, |mut head| {
            head.col(|ui| { ui.strong(i18n::t("日期")); });
            for (visible, full) in model_usage_headers(true, paired) {
                head.col(|ui| usage_number_with_hover(ui, visible.into(), false, Some(full.into())));
            }
        })
        .body(|body| {
            body.rows(26.0, series.len(), |mut line| {
                let (date, (requests, input, output)) = series[line.index()];
                line.col(|ui| select_usage_date(ui, aui, date, today));
                line.col(|ui| usage_number(ui, fmt_num(requests), false));
                line.col(|ui| usage_number(ui, fmt_num(input), false));
                line.col(|ui| usage_number(ui, fmt_num(output), false));
                line.col(|ui| {
                    let number = fmt_num(input.saturating_add(output));
                    // The column header already identifies Token in the
                    // paired chart; preserve the original explicit tooltip.
                    if paired {
                        let hover = format!("{number} Token");
                        usage_number_with_hover(ui, number, true, Some(hover));
                    } else {
                        usage_number(ui, format!("{number} Token"), true);
                    }
                });
            });
        });
    } else {
        // Keep the exact values readable without squeezing them into tiny columns.
        for (date, (requests, input, output)) in series {
            ui.horizontal_wrapped(|ui| {
                select_usage_date(ui, aui, date, today);
                ui.label(RichText::new(format!("{} Token", fmt_num(input.saturating_add(*output)))).monospace().strong());
            });
            muted(ui, &i18n::tf("{} 次请求 · 输入 {} / 输出 {}", &[&fmt_num(*requests), &fmt_num(*input), &fmt_num(*output)]));
        }
    }
}

fn daily_model_detail(ui: &mut Ui, filtered: &[&ModelUsageDay], aui: &AnalyticsUi, today: &String, paired: bool) {
    let date = aui.model_usage_date.as_ref().unwrap_or(today);
    let mut rows = filtered.iter().copied().filter(|row| &row.date == date).collect::<Vec<&ModelUsageDay>>();
    rows.sort_by(|a, b| b.tokens().cmp(&a.tokens())
        .then_with(|| a.provider.cmp(&b.provider)).then_with(|| a.model_id.cmp(&b.model_id)));
    ui.label(RichText::new(i18n::tf("{} 模型用量", &[&date])).strong());
    muted(ui, i18n::t("网关已记录用量，不等同上游账单。旧记录可能未区分实报与估算。"));
    if rows.is_empty() {
        muted(ui, i18n::t("该日没有匹配的网关用量记录"));
        return;
    }
    let table = model_usage_table_layout(ui, false, paired);
    if ui.available_width() + 0.01 < table.minimum_width() {
        for row in &rows {
            divider(ui);
            ui.add(Label::new(RichText::new(&row.model_id).strong()).truncate()).on_hover_text(&row.model_id);
            muted(ui, &row.provider);
            ui.label(RichText::new(format!("{} Token", fmt_num(row.tokens()))).monospace());
            muted(ui, &i18n::tf("{} 次请求 · 输入 {} / 输出 {}", &[
                &fmt_num(row.total_requests), &fmt_num(row.total_prompt_tokens), &fmt_num(row.total_completion_tokens),
            ]));
            ui.horizontal_wrapped(|ui| {
                muted(ui, &format!("{} {}", i18n::t("上游实报"), known_usage(row, row.reported())));
                muted(ui, &format!("{} {}", i18n::t("本地估算"), known_usage(row, row.estimated())));
            });
        }
    } else {
        // Keep short model results compact in both themes.
        let body_height = (rows.len() as f32 * (42.0 + ui.spacing().item_spacing.y) + 8.0).min(240.0);
        data_table(ui, &table.table_id("daily-model-usage-measured", paired), &table.columns(), body_height)
            .header(28.0, |mut h| {
                h.col(|ui| { ui.strong(i18n::t("模型 / 供应商")); });
                for (visible, full) in model_usage_headers(false, paired) {
                    h.col(|ui| usage_number_with_hover(ui, visible.into(), false, Some(full.into())));
                }
            })
            .body(|body| {
                body.rows(42.0, rows.len(), |mut line| {
                    let row = rows[line.index()];
                    line.col(|ui| {
                        // The shared table cell is left-to-right. Keep the
                        // model and provider on separate lines so one long
                        // identifier cannot consume the other's width.
                        ui.vertical(|ui| {
                            ui.add(Label::new(RichText::new(&row.model_id).strong()).truncate()).on_hover_text(&row.model_id);
                            ui.add(Label::new(RichText::new(&row.provider).small().color(skin::color(ui, TEXT_MUTED)))
                                .truncate()).on_hover_text(&row.provider);
                        });
                    });
                    line.col(|ui| usage_number(ui, fmt_num(row.total_requests), false));
                    line.col(|ui| usage_number(ui, fmt_num(row.total_prompt_tokens), false));
                    line.col(|ui| usage_number(ui, fmt_num(row.total_completion_tokens), false));
                    line.col(|ui| usage_number(ui, fmt_num(row.tokens()), true));
                    line.col(|ui| usage_number(ui, known_usage(row, row.reported()), false));
                    line.col(|ui| usage_number(ui, known_usage(row, row.estimated()), false));
                });
            });
    }
}

fn select_usage_date(ui: &mut Ui, aui: &mut AnalyticsUi, date: &str, today: &str) {
    let label = if date == today { format!("{} {date}", i18n::t("今天")) } else { date.into() };
    if skin::selection_label(ui, aui.model_usage_date.as_deref().unwrap_or(today) == date, label).clicked() {
        aui.model_usage_date = (date != today).then(|| date.to_owned());
    }
}

fn usage_number(ui: &mut Ui, text: String, emphasized: bool) {
    usage_number_with_hover(ui, text, emphasized, None);
}

fn usage_number_with_hover(ui: &mut Ui, text: String, emphasized: bool, hover: Option<String>) {
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        let value = RichText::new(&text).monospace();
        let value = if emphasized { value.strong() } else { value };
        ui.add(Label::new(value).truncate()).on_hover_text(hover.unwrap_or(text));
    });
}

fn known_usage(row: &ModelUsageDay, n: u64) -> String {
    // Older ledgers may report a total with no source breakdown. Do not
    // present unknown provenance as a measured zero.
    if n == 0 && row.tokens() > row.reported().saturating_add(row.estimated()) {
        "—".into()
    } else {
        fmt_num(n)
    }
}

// ── 任务分布 ─────────────────────────────────────────────────────────

const TASK_TABLE_LIMIT: usize = 300;
const TASK_TABLE_ROW_H: f32 = 30.0;
const TASK_TABLE_GAP: f32 = 8.0;

fn task_headers() -> [&'static str; 9] {
    ["Agent", i18n::t("类型"), i18n::t("模型"), i18n::t("供应商"),
        i18n::t("请求"), i18n::t("错误"), i18n::t("延迟"), "Token", i18n::t("最近")]
}

fn longest_task_text<'a>(rows: &[&'a TaskView], get: impl Fn(&'a TaskView) -> &'a str) -> &'a str {
    rows.iter().map(|&r| get(r)).max_by_key(|s| s.len()).unwrap_or("")
}

// Align the same full values that the renderer displays. Search the bounded
// row set for the longest numeric representation, rather than laying out every
// row on every refresh. Long identifiers remain truncated with exact tooltips.
fn task_column_minimums(ui: &Ui, rows: &[&TaskView]) -> [f32; 9] {
    let measure = |s: &str, mono: bool| {
        let font = if mono { egui::FontId::monospace(12.0) } else { egui::FontId::proportional(12.0) };
        ui.painter().layout_no_wrap(s.to_owned(), font, egui::Color32::WHITE).size().x.ceil()
    };
    let headers = task_headers();
    let mut widths = [0.0; 9];
    for i in 0..9 {
        widths[i] = (measure(headers[i], false) + 12.0).max(36.0);
    }
    for (i, text, floor, cap) in [
        (0, longest_task_text(rows, |r| &r.agent), 110.0, 220.0),
        (1, longest_task_text(rows, |r| &r.task_kind), 64.0, 130.0),
        (2, longest_task_text(rows, |r| &r.model_id), 160.0, 340.0),
        (3, longest_task_text(rows, |r| &r.provider), 112.0, 230.0),
    ] {
        widths[i] = widths[i].max((measure(text, false) + 16.0).clamp(floor, cap));
    }
    for (i, count) in [
        (4, rows.iter().map(|r| r.request_count).max().unwrap_or(0)),
        (5, rows.iter().map(|r| r.error_count).max().unwrap_or(0)),
        (7, rows.iter().map(|r| r.prompt_tokens + r.completion_tokens).max().unwrap_or(0)),
    ] {
        let value = fmt_num(count);
        widths[i] = widths[i].max(measure(&value, true) + 12.0);
    }
    let latency = rows.iter().map(|r| fmt_latency(Some(r.avg_latency_ms)))
        .max_by_key(|s| s.len()).unwrap_or_else(|| "—".into());
    widths[6] = widths[6].max(measure(&latency, true) + 12.0);
    let recent = rows.iter().map(|r| ago(r.last_used_at))
        .max_by_key(|s| s.len()).unwrap_or_else(|| "—".into());
    widths[8] = widths[8].max((measure(&recent, false) + 12.0).clamp(84.0, 220.0));
    // Quantize to avoid resetting deliberate column resizing for small
    // fluctuations in content, e.g. the age text changing each minute.
    widths.map(|w| (w / 8.0).ceil() * 8.0)
}

fn task_table_overhead() -> f32 {
    TASK_TABLE_GAP * 8.0 + egui::style::ScrollStyle::solid().allocated_width() + 4.0
}

fn task_column_widths(minimums: [f32; 9], available: f32) -> [f32; 9] {
    let content = minimums.iter().sum::<f32>() + task_table_overhead();
    let extra = (available - content).max(0.0);
    // Do not give all surplus width to "Recent". Prefer useful identity
    // columns while leaving breathing room between right-aligned values.
    const WEIGHTS: [f32; 9] = [1.2, 0.3, 2.0, 1.0, 0.5, 0.5, 0.4, 0.5, 0.6];
    let sum = WEIGHTS.iter().sum::<f32>();
    std::array::from_fn(|i| minimums[i] + extra * WEIGHTS[i] / sum)
}

fn task_cell_text(ui: &mut Ui, text: &str) {
    ui.add(Label::new(RichText::new(text).size(12.0)).truncate()).on_hover_text(text);
}

fn task_number(ui: &mut Ui, value: String, color: egui::Color32) {
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        ui.add(Label::new(RichText::new(&value).size(12.0).monospace().color(color)).truncate())
            .on_hover_text(value);
    });
}

fn task_results_table(ui: &mut Ui, rows: &[&TaskView], minimums: [f32; 9]) {
    let widths = task_column_widths(minimums, ui.available_width());
    let cols = widths.map(Column::initial);
    let id = format!("ana_tasks_measured_v1|{}|{minimums:?}", i18n::is_zh());
    compact_data_table(ui, &id, &cols, TASK_TABLE_ROW_H, rows.len(), 460.0)
        .header(30.0, |mut h| {
            for (index, title) in task_headers().into_iter().enumerate() {
                h.col(|ui| {
                    let label = RichText::new(title).size(12.0).strong().color(skin::color(ui, TEXT));
                    if (4..=7).contains(&index) {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.add(Label::new(label).truncate()).on_hover_text(title);
                        });
                    } else {
                        ui.add(Label::new(label).truncate()).on_hover_text(title);
                    }
                });
            }
        })
        .body(|body| {
            body.rows(TASK_TABLE_ROW_H, rows.len(), |mut row| {
                let t = rows[row.index()];
                row.col(|ui| task_cell_text(ui, &t.agent));
                row.col(|ui| {
                    if t.task_kind.is_empty() {
                        muted(ui, "—");
                    } else {
                        ui.scope(|ui| badge(ui, &t.task_kind)).response.on_hover_text(&t.task_kind);
                    }
                });
                row.col(|ui| task_cell_text(ui, &t.model_id));
                row.col(|ui| task_cell_text(ui, &t.provider));
                row.col(|ui| {
                    let color = skin::color(ui, TEXT);
                    task_number(ui, fmt_num(t.request_count), color);
                });
                row.col(|ui| {
                    let color = skin::color(ui, if t.error_count > 0 { RED } else { TEXT_MUTED });
                    task_number(ui, fmt_num(t.error_count), color);
                });
                row.col(|ui| {
                    let color = skin::color(ui, TEXT_MUTED);
                    task_number(ui, fmt_latency(Some(t.avg_latency_ms)), color);
                });
                row.col(|ui| {
                    let color = skin::color(ui, TEXT);
                    task_number(ui, fmt_num(t.prompt_tokens + t.completion_tokens), color);
                });
                row.col(|ui| task_cell_text(ui, &ago(t.last_used_at)));
            });
        });
}

fn tab_tasks(ui: &mut Ui, tasks: Option<&Vec<TaskView>>, aui: &mut AnalyticsUi) {
    let all = tasks.map(|v| v.as_slice()).unwrap_or(&[]);
    let q = aui.search.trim().to_lowercase();
    let list: Vec<&TaskView> = all
        .iter()
        .filter(|t| {
            q.is_empty()
                || t.agent.to_lowercase().contains(&q)
                || t.model_id.to_lowercase().contains(&q)
                || t.provider.to_lowercase().contains(&q)
                || t.task_kind.to_lowercase().contains(&q)
        })
        .collect();

    let req: u64 = all.iter().map(|t| t.request_count).sum();
    let err: u64 = all.iter().map(|t| t.error_count).sum();
    let tok: u64 = all
        .iter()
        .map(|t| t.prompt_tokens + t.completion_tokens)
        .sum();
    // 等宽卡片用 `ui.columns`：列宽由 egui 算（含间距），不手写算式，也不留行尾多余间距。
    let display = |value: u64| if tasks.is_some() { fmt_num(value) } else { "—".into() };
    stat_grid(ui, &[
        (i18n::t("任务记录"), display(all.len() as u64), i18n::t("条").into(), TEXT),
        (i18n::t("总请求"), display(req), i18n::t("次").into(), TEXT),
        (i18n::t("错误"), display(err), i18n::t("次").into(), if err > 0 { RED } else { TEXT_MUTED }),
        ("Token", display(tok), String::new(), TEXT),
    ]);
    ui.add_space(12.0);

    ui.horizontal(|ui| {
        ui.add_sized(
            [260.0, 26.0],
            egui::TextEdit::singleline(&mut aui.search).hint_text(i18n::t("筛选 Agent / 模型 / 供应商…")),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            muted(ui, &i18n::tf("{} / {} 条", &[&list.len(), &all.len()]));
        });
    });
    ui.add_space(8.0);

    card(ui, |ui| {
        ui.set_width(ui.available_width());
        if list.is_empty() {
            muted(ui, i18n::t("暂无任务记录（近 7 天）"));
            return;
        }
        let rows = &list[..list.len().min(TASK_TABLE_LIMIT)];
        let minimums = task_column_minimums(ui, rows);
        let required = minimums.iter().sum::<f32>() + task_table_overhead();
        if ui.available_width() < required {
            // Preserve all columns and full numbers. On narrow windows only
            // this data panel scrolls horizontally; the page remains bounded.
            egui::ScrollArea::horizontal()
                .id_salt("ana_tasks_horizontal")
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.set_width(required);
                    task_results_table(ui, rows, minimums);
                });
        } else {
            task_results_table(ui, rows, minimums);
        }
    });
}

// ── 模型失败 ─────────────────────────────────────────────────────────

fn tab_models(ui: &mut Ui, analytics: Option<&AnalyticsView>) {
    // The gateway reports a 30-day error summary, not an all-time count.
    ui.label(RichText::new(i18n::t("近30天")).small().color(skin::color(ui, TEXT_MUTED)));
    let err_total = analytics
        .map(|a| fmt_num(a.error_total))
        .unwrap_or_else(|| "—".to_string());
    let failing = analytics
        .map(|a| a.top_failing.len().to_string())
        .unwrap_or_else(|| "—".to_string());
    let cats = analytics
        .map(|a| a.error_categories.len().to_string())
        .unwrap_or_else(|| "—".to_string());
    let learned = analytics
        .map(|a| fmt_num(a.learned_rate_limits))
        .unwrap_or_else(|| "—".to_string());
    stat_grid(ui, &[
        (i18n::t("错误总数"), err_total, i18n::t("次").into(), RED),
        (i18n::t("排行模型数"), failing, i18n::t("个").into(), AMBER),
        (i18n::t("错误分类"), cats, i18n::t("类").into(), TEXT),
        (i18n::t("学习到限流"), learned, i18n::t("条").into(), TEXT),
    ]);
    ui.add_space(14.0);
    if analytics.is_none() {
        muted(ui, i18n::t("尚无元数据统计，无法判断是否存在失败"));
        return;
    }

    responsive_pair(ui, 760.0, |ui| {
        card(ui, |ui| {
            ui.set_width(ui.available_width());
            section_title(ui, i18n::t("错误分类"), i18n::t("按上游返回归类"));
            ui.add_space(8.0);
            match analytics {
                Some(a) if !a.error_categories.is_empty() => {
                    let max = a
                        .error_categories
                        .iter()
                        .map(|(_, n)| *n)
                        .max()
                        .unwrap_or(0) as f32;
                    for (k, n) in &a.error_categories {
                        hbar(ui, k, *n as f32, max, RED);
                    }
                }
                _ => muted(ui, i18n::t("暂无错误记录")),
            }
        });
    }, |ui| {
        card(ui, |ui| {
            ui.set_width(ui.available_width());
            section_title(ui, i18n::t("失败模型排行"), i18n::t("按错误次数排序"));
            ui.add_space(8.0);
            match analytics {
                Some(a) if !a.top_failing.is_empty() => {
                    let max =
                        a.top_failing.iter().map(|(_, n)| *n).max().unwrap_or(0) as f32;
                    for (m, n) in a.top_failing.iter().take(12) {
                        // Retain the actual identifier in the row tooltip in both themes.
                        ui.scope(|ui|hbar(ui,m,*n as f32,max,AMBER)).response.on_hover_text(m);
                    }
                }
                _ => muted(ui, i18n::t("暂无失败记录")),
            }
        });
    });
    ui.add_space(14.0);

    card(ui, |ui| {
        ui.set_width(ui.available_width());
        section_title(ui, i18n::t("失败模型明细"), i18n::t("按错误次数降序"));
        ui.add_space(8.0);
        let rows = analytics.map(|a| a.top_failing.as_slice()).unwrap_or(&[]);
        if rows.is_empty() {
            muted(ui, i18n::t("暂无失败记录"));
            return;
        }
        let w=ui.available_width();
        if w<350.0 {
            for (model,count) in rows.iter().take(30) {
                ui.add(Label::new(RichText::new(model.as_str()).strong()).truncate()).on_hover_text(model);
                ui.colored_label(skin::color(ui,RED),fmt_num(*count));
            }
            return;
        }
        // A long model name must not take the numeric column's minimum.
        data_table(ui, "ana_fail", &[Column::initial(w*0.68), Column::remainder()], (rows.len().min(30) as f32*28.0+8.0).min(300.0))
            .header(28.0, |mut h| {
                for t in [i18n::t("模型"), i18n::t("错误次数")] {
                    h.col(|ui| {
                        ui.label(RichText::new(t).size(12.0).strong().color(skin::color(ui, TEXT)));
                    });
                }
            })
            .body(|body| {
                body.rows(28.0, rows.len().min(30), |mut row| {
                    let (m, n) = &rows[row.index()];
                    row.col(|ui| {
                        ui.add(Label::new(RichText::new(m.as_str()).size(12.0)).truncate()).on_hover_text(m);
                    });
                    row.col(|ui| {
                        ui.label(RichText::new(fmt_num(*n)).size(11.5).color(skin::color(ui, RED)));
                    });
                });
            });
    });
}

// ── 元数据统计 ───────────────────────────────────────────────────────

fn tab_meta(ui: &mut Ui, analytics: Option<&AnalyticsView>) {
    // Metadata totals are not the runtime model catalog. The gateway status
    // belongs to the Settings status card; do not repeat it here.
    let display = |f: fn(&AnalyticsView) -> u64| analytics.map(|a| fmt_num(f(a)))
        .unwrap_or_else(|| "—".into());
    stat_grid(ui, &[
        (i18n::t("模型总数"), display(|a| a.total_models), i18n::t("个").into(), TEXT),
        (i18n::t("用量记录"), display(|a| a.usage_records), i18n::t("条").into(), TEXT),
        (i18n::t("同步源"), display(|a| a.synced_sources), i18n::t("个").into(), TEXT),
        (i18n::t("学习到限流"), display(|a| a.learned_rate_limits), i18n::t("条").into(), TEXT),
    ]);
    ui.add_space(14.0);
    card(ui, |ui| {
        ui.set_width(ui.available_width());
        section_title(ui, i18n::t("元数据覆盖"), i18n::t("模型能力与价格已知比例"));
        ui.add_space(8.0);
        let Some(a) = analytics else {
            muted(ui, i18n::t("尚无元数据统计，无法判断覆盖率"));
            return;
        };
        for (label, count, color) in [
            (i18n::t("上下文窗口"), a.with_context_window, BLUE),
            (i18n::t("有价格"), a.with_pricing, GREEN),
            (i18n::t("支持视觉"), a.with_vision, AMBER),
        ] {
            if a.total_models > 0 && count <= a.total_models {
                hbar(ui, label, (count as f64 / a.total_models as f64 * 100.0) as f32, 100.0, color);
            }
            kv(ui, label, &format!("{} / {}", fmt_num(count), fmt_num(a.total_models)));
        }
        if a.total_models == 0 || [a.with_context_window, a.with_pricing, a.with_vision]
            .iter().any(|n| *n > a.total_models) {
            muted(ui, i18n::t("覆盖率未知：分母为零或统计不一致"));
        }
    });
}

#[cfg(test)]
mod daily_model_render_tests {
    use super::*;
    use crate::gateway::{Fetcher, ModelUsageWeek};

    fn fixture(provider: &str, date: &str, total: u64) -> ModelUsageDay {
        ModelUsageDay {
            date: date.to_owned(), provider: provider.to_owned(), model_id: "same-model".into(),
            total_requests: 1, token_reported_requests: 1,
            total_prompt_tokens: total, total_completion_tokens: 10,
            reported_prompt_tokens: 30, reported_completion_tokens: 10,
            estimated_prompt_tokens: 12, estimated_completion_tokens: 0,
        }
    }

    fn render(data: ModelUsageWeek, state: &mut AnalyticsUi) -> Vec<String> {
        render_lifetime(data, state, None)
    }

    fn render_lifetime(data: ModelUsageWeek, state: &mut AnalyticsUi, lifetime: Option<crate::gateway::LifeView>) -> Vec<String> {
        fn text_from_shape(shape: &egui::Shape, out: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(text) => out.push(text.galley.text().to_owned()),
                egui::Shape::Vec(shapes) => { for s in shapes { text_from_shape(s, out); } }
                _ => {}
            }
        }
        let mut history = crate::gateway::UsageHistory::new(crate::kernel::repaint::repaint_fn(|| {}));
        history.model_week = Fetcher::default();
        history.model_week.value = Some(data);
        history.analytics_lifetime.value = lifetime;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(1150.0, 800.0))),
            ..Default::default()
        };
        let frame = egui::Context::default().run_ui(input, |ui| {
            show(ui, &Snapshot::default(), None, None, &history, false, state, "");
        });
        let mut words = Vec::new();
        for shape in &frame.shapes { text_from_shape(&shape.shape, &mut words); }
        words
    }

    #[test]
    fn task_table_distributes_spare_width_and_keeps_measured_numeric_minima() {
        let base = [128.0, 64.0, 160.0, 112.0, 120.0, 104.0, 80.0, 120.0, 88.0];
        let required = base.iter().sum::<f32>() + task_table_overhead();
        assert_eq!(task_column_widths(base, 500.0), base);
        let wide = task_column_widths(base, 1600.0);
        assert!(wide.iter().zip(base.iter()).all(|(actual, min)| actual >= min));
        assert!((wide.iter().sum::<f32>() + task_table_overhead() - 1600.0).abs() < 0.01);
        assert!(wide[2] - base[2] > wide[8] - base[8]);
        assert!(required < 1600.0);
    }

    #[test]
    fn measured_task_columns_fit_exact_billion_counts_in_both_themes() {
        let task = TaskView {
            agent: "fixture-agent-long".into(), task_kind: "chat".into(),
            model_id: "fixture/long-distinct-model".into(), provider: "fixture-provider".into(),
            request_count: 1_303_000_000, success_count: 1_302_000_000, error_count: 1_000_000,
            avg_latency_ms: 130, prompt_tokens: 1_303_000_000, completion_tokens: 456_789,
            last_used_at: None,
        };
        for dark in [false, true] {
            for width in [500.0, 1600.0] {
                let ctx = egui::Context::default();
                crate::theme::apply_light(&ctx);
                crate::theme::set_graphite(&ctx, dark);
                let _ = ctx.run_ui(egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(width, 1000.0))),
                    ..Default::default()
                }, |ui| {
                    let min = task_column_minimums(ui, &[&task]);
                    let width_of = |value: &str| ui.painter().layout_no_wrap(value.to_owned(),
                        egui::FontId::monospace(12.0), egui::Color32::WHITE).size().x;
                    assert!(min[4] >= width_of("1,303,000,000") + 4.0);
                    assert!(min[5] >= width_of("1,000,000") + 4.0);
                    assert!(min[7] >= width_of("1,303,456,789") + 4.0);
                    let required = min.iter().sum::<f32>() + task_table_overhead();
                    assert_eq!(ui.available_width() < required, width < 900.0);
                });
            }
        }
    }

    #[test]
    fn task_table_exact_counts_render_right_aligned_in_both_themes() {
        use crate::dashboard_page::compact_layout_test_support as layout;
        let first = TaskView {
            agent: "first-agent".into(), task_kind: "chat".into(),
            model_id: "fixture/first-model".into(), provider: "fixture-a".into(),
            request_count: 1_303_000_001, success_count: 1_302_000_000, error_count: 1_000_001,
            avg_latency_ms: 130, prompt_tokens: 1_303_000_000, completion_tokens: 456_789,
            last_used_at: None,
        };
        let second = TaskView {
            agent: "second-agent".into(), task_kind: "tool".into(),
            model_id: "fixture/second-model".into(), provider: "fixture-b".into(),
            request_count: 101, success_count: 99, error_count: 2,
            avg_latency_ms: 170, prompt_tokens: 200, completion_tokens: 31,
            last_used_at: None,
        };
        for dark in [false, true] {
            let ctx = egui::Context::default();
            crate::theme::apply_light(&ctx);
            crate::theme::set_graphite(&ctx, dark);
            let render = || ctx.run_ui(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(1600.0, 1000.0))),
                ..Default::default()
            }, |ui| {
                crate::theme::graphite::scope(ui, |ui| {
                    card(ui, |ui| {
                        ui.set_width(ui.available_width());
                        let rows = [&first, &second];
                        let min = task_column_minimums(ui, &rows);
                        task_results_table(ui, &rows, min);
                    });
                });
            });
            let _ = render();
            let frame = render();
            let panel = layout::card(&frame.shapes, "first-agent", dark);
            for (a, b) in [("1,303,000,001", "101"), ("1,000,001", "2"), ("1,303,456,789", "231")] {
                let a = layout::text_in(&frame.shapes, a, Some(panel));
                let b = layout::text_in(&frame.shapes, b, Some(panel));
                assert!((a.right() - b.right()).abs() <= 2.0, "numeric right edge mismatch: {a:?} / {b:?}");
                layout::in_card(panel, a);
                layout::in_card(panel, b);
            }
            assert!(panel.height() < 160.0, "sparse task table expanded: {panel:?}");
        }
    }

    #[test]
    fn weekly_summary_pairs_on_desktop_and_stacks_narrow_in_both_themes() {
        use crate::dashboard_page::compact_layout_test_support as layout;
        let mut history=crate::gateway::UsageHistory::new(crate::kernel::repaint::repaint_fn(|| {}));
        history.week.value=Some((1..=7).map(|day|crate::gateway::DayView {
            date:format!("2026-12-{day:02}"),requests:123_456,success:111_234,errors:12_222,
            prompt_tokens:303_000_000,completion_tokens:456_789,
        }).collect());
        for dark in [false,true] {
            for (width,paired) in [(1600.0,true),(1280.0,true),(900.0,false),(410.0,false)] {
                let ctx=egui::Context::default();
                crate::theme::apply_light(&ctx);
                crate::theme::set_graphite(&ctx,dark);
                let frame=ctx.run_ui(egui::RawInput { screen_rect:Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,Vec2::new(width,1000.0))),..Default::default() }, |ui| {
                    crate::theme::graphite::scope(ui,|ui|week_request_overview(ui,&history));
                });
                let chart=layout::card(&frame.shapes,i18n::t("近 7 天请求"),dark);
                let details=layout::card(&frame.shapes,i18n::t("每日明细"),dark);
                layout::no_overlap(chart,details,paired);
                let token=if width<450.0 {"Token 303,456,789"} else {"303,456,789"};
                layout::in_card(details,layout::text(&frame.shapes,token));
                let requests=if width<450.0 {format!("{} 123,456",i18n::t("请求"))} else {"123,456".into()};
                layout::in_card(details,layout::text(&frame.shapes,&requests));
            }
        }
    }

    #[test]
    fn long_failure_model_names_preserve_panel_bounds_and_exact_counts() {
        use crate::dashboard_page::compact_layout_test_support as layout;
        let a=AnalyticsView {error_total:1_234_567, error_categories:vec![("too_many_requests".into(),1_234_567)],
            top_failing:vec![("provider/very-long-model-name-with-a-distinct-suffix-and-variant".into(),1_234_567)],
            ..Default::default()};
        for dark in [false,true] {
            for width in [1600.0,900.0,500.0] {
                let ctx=egui::Context::default();
                crate::theme::apply_light(&ctx);
                crate::theme::set_graphite(&ctx,dark);
                let frame=ctx.run_ui(egui::RawInput {screen_rect:Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,Vec2::new(width,1200.0))),..Default::default()},|ui| {
                    crate::theme::graphite::scope(ui,|ui|tab_models(ui,Some(&a)));
                });
                // Error-category KPI uses the same title. Use the chart's
                // unique explanatory subtitle to identify its painted card.
                let categories=layout::card(&frame.shapes,i18n::t("按上游返回归类"),dark);
                let ranking=layout::card(&frame.shapes,i18n::t("失败模型排行"),dark);
                layout::no_overlap(categories,ranking,width>=760.0);
                let detail=layout::card(&frame.shapes,i18n::t("失败模型明细"),dark);
                assert!(ranking.bottom()<=detail.top()+1.0 && categories.bottom()<=detail.top()+1.0);
                // Exact 1,234,567 is present in the KPI; the detail row
                // keeps the original u64, not the chart's float rendering.
                layout::text_in(&frame.shapes,"1,234,567",Some(detail));
            }
        }
    }

    #[test]
    fn daily_model_calendar_and_selected_detail_share_available_width_without_losing_digits() {
        use crate::dashboard_page::compact_layout_test_support as layout;
        use egui::{Pos2, Rect};
        // An historical residual gives an unknown estimate even though an
        // upstream count is known. Include an exact measured zero and a
        // second, fully attributed billion-token record.
        let date = "2026-12-15";
        let model = "fixture/very-long-model-identifier-with-a-distinct-suffix-and-extended-production-variant";
        let mut historical = fixture("fixture-historical-a", date, 1_303_000_000);
        historical.model_id = model.into();
        historical.total_requests = 1_234_567_890;
        historical.total_completion_tokens = 1_000_456_789;
        historical.reported_prompt_tokens = 1_000_000_000;
        historical.reported_completion_tokens = 0;
        historical.estimated_prompt_tokens = 0;
        historical.estimated_completion_tokens = 0;
        let mut zero = historical.clone();
        zero.provider = "fixture-historical-zero".into();
        zero.model_id = "fixture-zero".into();
        zero.total_requests = 0;
        zero.total_prompt_tokens = 0;
        zero.total_completion_tokens = 0;
        zero.reported_prompt_tokens = 0;
        zero.token_reported_requests = 0;
        let mut attributed = fixture("fixture-attributed", date, 1_100_000_000);
        attributed.total_completion_tokens = 1_200_000_000;
        attributed.total_requests = 100;
        attributed.reported_prompt_tokens = 1_100_000_000;
        attributed.reported_completion_tokens = 0;
        attributed.estimated_prompt_tokens = 0;
        attributed.estimated_completion_tokens = 1_200_000_000;
        let today = fixture("fixture-today-other-day", "2026-12-16", 10);
        assert_eq!(known_usage(&historical, historical.estimated()), "—");
        assert_eq!(known_usage(&zero, zero.reported()), "0");
        // Check both translated compact strings without mutating global locale
        // during Rust's parallel tests. Render below asserts the current locale's
        // actual painted labels and values.
        for spec in CALENDAR_NUMBER_HEADS.into_iter().chain(DETAIL_NUMBER_HEADS) {
            assert!(!compact_number_head(spec, true).is_empty());
            assert!(compact_number_head(spec, false).chars().count() <= MODEL_USAGE_COMMON_COUNT.len());
        }

        // Galley::text() is the original (non-elided) input. The intrinsic
        // size comes from the actual font before wrapping/truncating, and
        // Label::truncate sets max_width to this cell's available width.
        #[derive(Debug)]
        struct TextPaint {
            bounds: Rect,
            clip: Rect,
            elided: bool,
            intrinsic: f32,
            available: f32,
            max_rows: usize,
            break_anywhere: bool,
        }
        fn find_text(s: &egui::Shape, clip: Rect, expected: &str, panel: Rect) -> Option<TextPaint> {
            match s {
                egui::Shape::Text(t) if t.galley.text() == expected => {
                    let bounds = t.galley.rect.translate(t.pos.to_vec2());
                    if !panel.expand(1.0).contains_rect(bounds) { return None; }
                    Some(TextPaint {
                        bounds, clip, elided: t.galley.elided,
                        intrinsic: t.galley.intrinsic_size().x,
                        available: t.galley.job.wrap.max_width,
                        max_rows: t.galley.job.wrap.max_rows,
                        break_anywhere: t.galley.job.wrap.break_anywhere,
                    })
                }
                egui::Shape::Vec(xs) => xs.iter().find_map(|x| find_text(x, clip, expected, panel)),
                _ => None,
            }
        }
        fn text_paint(frame: &egui::FullOutput, expected: &str, panel: Rect) -> Option<TextPaint> {
            frame.shapes.iter().find_map(|s| find_text(&s.shape, s.clip_rect, expected, panel))
        }
        fn has_text(frame: &egui::FullOutput, expected: &str, panel: Rect) -> bool {
            text_paint(frame, expected, panel).is_some_and(|paint| {
                assert!(paint.clip.expand(1.0).contains_rect(paint.bounds),
                    "text escaped its own layout: {expected}; paint={paint:?}");
                true
            })
        }

        for dark in [false, true] {
            let mut saw_narrow_or_paired_elision = false;
            for (width, paired) in [(1600.0, true), (1280.0, false), (900.0, false), (500.0, false)] {
                let mut history = crate::gateway::UsageHistory::new(crate::kernel::repaint::repaint_fn(|| {}));
                history.model_week.value = Some(ModelUsageWeek {
                    dates: (10..=16).map(|day| format!("2026-12-{day:02}")).collect(),
                    models: Some(vec![historical.clone(), zero.clone(), attributed.clone(), today.clone()]),
                });
                let mut state = AnalyticsUi { model_usage_date: Some(date.to_owned()), ..Default::default() };
                let ctx = egui::Context::default();
                crate::theme::apply_light(&ctx);
                crate::theme::set_graphite(&ctx, dark);
                let render = |state: &mut AnalyticsUi, events: Vec<egui::Event>| {
                    ctx.run_ui(egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(width, 1700.0))),
                        events, ..Default::default()
                    }, |ui| {
                        crate::theme::graphite::scope(ui, |ui| {
                            show(ui, &Snapshot::default(), None, None, &history, false, state, "");
                        });
                    })
                };
                let frame = render(&mut state, Vec::new());
                let card = layout::card(&frame.shapes, i18n::t("模型每日 Token"), dark);
                let calendar = layout::text_in(&frame.shapes, daily_calendar_label(), Some(card));
                let title = i18n::tf("{} 模型用量", &[&date]);
                let detail = layout::text_in(&frame.shapes, &title, Some(card));
                let (calendar_region, detail_region) = if paired {
                    assert!(calendar.right() < detail.left() && (calendar.top()-detail.top()).abs()<8.0);
                    (Rect::from_min_max(card.min, Pos2::new(detail.left()-1.0, card.bottom())),
                     Rect::from_min_max(Pos2::new(detail.left()-2.0, card.top()), card.max))
                } else {
                    assert!(detail.top() > calendar.bottom());
                    (Rect::from_min_max(card.min, Pos2::new(card.right(), detail.top()-1.0)),
                     Rect::from_min_max(Pos2::new(card.left(), detail.top()-2.0), card.max))
                };
                let total = if paired { "4,603,456,789" } else { "4,603,456,789 Token" };
                let calendar_total = layout::text_in(&frame.shapes, total, Some(calendar_region));
                layout::text_in(&frame.shapes, date, Some(calendar_region));
                let calendar_table = has_text(&frame, i18n::t("日期"), calendar_region);
                let detail_table = has_text(&frame, i18n::t("模型 / 供应商"), detail_region);
                if paired { assert!(calendar_table && detail_table, "wide pair lost a table"); }
                if width == 500.0 { assert!(!calendar_table && !detail_table, "narrow layout must not clip columns"); }
                if calendar_table {
                    for (visible, full) in model_usage_headers(true, paired) {
                        layout::text_in(&frame.shapes, visible, Some(calendar_region));
                        assert!(!full.is_empty());
                    }
                    for expected in ["2,403,000,000", "2,200,456,789", "1,234,567,990"] {
                        layout::text_in(&frame.shapes, expected, Some(calendar_region));
                    }
                } else {
                    let summary = i18n::tf("{} 次请求 · 输入 {} / 输出 {}",
                        &[&"1,234,567,990", &"2,403,000,000", &"2,200,456,789"]);
                    layout::text_in(&frame.shapes, &summary, Some(calendar_region));
                }
                if detail_table {
                    for (visible, full) in model_usage_headers(false, paired) {
                        layout::text_in(&frame.shapes, visible, Some(detail_region));
                        assert!(!full.is_empty());
                    }
                    for expected in ["2,303,456,789", "1,303,000,000", "1,000,456,789",
                        "1,234,567,890", "1,000,000,000", "1,100,000,000", "1,200,000,000", "—", "0"] {
                        layout::text_in(&frame.shapes, expected, Some(detail_region));
                    }
                } else {
                    layout::text_in(&frame.shapes, "2,303,456,789 Token", Some(detail_region));
                    let summary = i18n::tf("{} 次请求 · 输入 {} / 输出 {}",
                        &[&"1,234,567,890", &"1,303,000,000", &"1,000,456,789"]);
                    layout::text_in(&frame.shapes, &summary, Some(detail_region));
                    for expected in [
                        format!("{} 1,000,000,000", i18n::t("上游实报")),
                        format!("{} 1,200,000,000", i18n::t("本地估算")),
                        format!("{} —", i18n::t("本地估算")),
                        format!("{} 0", i18n::t("上游实报")),
                    ] {
                        layout::text_in(&frame.shapes, &expected, Some(detail_region));
                    }
                }
                for provider in ["fixture-historical-a", "fixture-historical-zero", "fixture-attributed"] {
                    layout::text_in(&frame.shapes, provider, Some(detail_region));
                }
                let model_paint = text_paint(&frame, model, detail_region).unwrap_or_else(|| {
                    let elsewhere = text_paint(&frame, model, Rect::EVERYTHING);
                    panic!("long model not bounded by the detail panel: width={width}, dark={dark}, paired={paired}, panel={detail_region:?}, elsewhere={elsewhere:?}")
                });
                // The exact full name must be preserved in the galley's input
                // and confined to this actual UI cell; it may fit unelided in
                // a wide stacked detail table. Do not require false ellipsis.
                assert!(model_paint.clip.expand(1.0).contains_rect(model_paint.bounds)
                    && model_paint.available.is_finite() && model_paint.available > 0.0
                    && model_paint.intrinsic.is_finite() && model_paint.intrinsic > 0.0
                    && model_paint.max_rows == 1 && model_paint.break_anywhere,
                    "model lost bounded truncate policy: width={width}, dark={dark}, paired={paired}, paint={model_paint:?}");
                // egui rounds the actual glyph layout to pixels. A small
                // boundary tolerance avoids mistaking rounding for clipping.
                if model_paint.intrinsic > model_paint.available + 1.0 {
                    assert!(model_paint.elided,
                        "overflowing model not elided: width={width}, dark={dark}, paired={paired}, paint={model_paint:?}");
                    if paired || width < 1280.0 { saw_narrow_or_paired_elision = true; }
                } else if model_paint.intrinsic + 1.0 < model_paint.available {
                    assert!(!model_paint.elided,
                        "fitting model unnecessarily elided: width={width}, dark={dark}, paired={paired}, paint={model_paint:?}");
                }
                let provider_bounds = layout::text_in(&frame.shapes, "fixture-historical-a", Some(detail_region));
                assert!(model_paint.bounds.bottom() <= provider_bounds.top()+1.0,
                    "model/provider competed for the same identity row: width={width}, dark={dark}, paired={paired}, paint={model_paint:?}, provider={provider_bounds:?}");
                if !paired { assert!(calendar_total.bottom() <= detail.top()+1.0); }
                assert_eq!(state.model_usage_date.as_deref(), Some(date));
                assert!(state.model_usage_selection.is_none());

                // Click today's actual selector, not a state-only test. It
                // must update the linked detail in both paired and stacked modes.
                let today_label = format!("{} 2026-12-16", i18n::t("今天"));
                let pos = layout::text_in(&frame.shapes, &today_label, Some(calendar_region)).center();
                let pointer = |pressed| egui::Event::PointerButton {
                    pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE,
                };
                render(&mut state, vec![egui::Event::PointerMoved(pos), pointer(true)]);
                render(&mut state, vec![pointer(false)]);
                assert!(state.model_usage_date.is_none(), "calendar click failed to select current date");
                let today_frame = render(&mut state, Vec::new());
                let today_card = layout::card(&today_frame.shapes, i18n::t("模型每日 Token"), dark);
                layout::text_in(&today_frame.shapes, "fixture-today-other-day", Some(today_card));
                let today_detail = i18n::tf("{} 模型用量", &[&"2026-12-16"]);
                layout::text_in(&today_frame.shapes, &today_detail, Some(today_card));
                assert!(!has_text(&today_frame, "fixture-historical-a", today_card));
            }
            assert!(saw_narrow_or_paired_elision, "no measured narrow/paired model elision exercised: dark={dark}");
        }
    }

    #[test]
    fn analytics_lifetime_renders_known_values_and_not_unknown_as_zero() {
        let mut state = AnalyticsUi::default();
        let unknown = render(ModelUsageWeek::default(), &mut state);
        assert!(unknown.iter().any(|word| word == i18n::t("累计请求")), "{unknown:?}");
        assert!(unknown.iter().any(|word| word == "—"), "{unknown:?}");
        let known = render_lifetime(ModelUsageWeek::default(), &mut state, Some(crate::gateway::LifeView {
            requests: 100, success: 94, errors: 6, prompt_tokens: 1200, completion_tokens: 300,
            ..Default::default()
        }));
        for expected in ["100", "94.0%", "6", "1,500"] {
            assert!(known.iter().any(|word| word == expected), "{expected}: {known:?}");
        }
        let zero = render_lifetime(ModelUsageWeek::default(), &mut state, Some(crate::gateway::LifeView::default()));
        assert!(zero.iter().filter(|word| word.as_str() == "0").count() >= 3, "{zero:?}");
        assert!(zero.iter().any(|word| word == "—"), "{zero:?}"); // no requests means no success rate
    }

    #[test]
    fn daily_model_page_renders_default_today_filter_and_unsupported() {
        let mut state = AnalyticsUi::default();
        let usage = ModelUsageWeek {
            dates: vec!["2026-12-15".into(), "2026-12-16".into()],
            models: Some(vec![fixture("provider-a", "2026-12-16", 100), fixture("provider-b", "2026-12-15", 200)]),
        };
        let current = render(usage.clone(), &mut state);
        assert!(current.iter().any(|text| text.contains("110 Token")), "{current:?}");
        assert!(current.iter().any(|text| text.contains("210 Token")), "{current:?}");
        assert!(current.iter().any(|text| text == "provider-a"), "{current:?}");
        assert!(!current.iter().any(|text| text == "provider-b"), "{current:?}");
        state.model_usage_selection = Some(("provider-b".into(), "same-model".into()));
        state.model_usage_date = Some("2026-12-15".into());
        let filtered = render(usage, &mut state);
        assert!(filtered.iter().any(|text| text.contains("210 Token")), "{filtered:?}");
        assert!(!filtered.iter().any(|text| text.contains("110 Token")), "{filtered:?}");
        assert!(filtered.iter().any(|text| text == "provider-b"), "{filtered:?}");
        let old = render(ModelUsageWeek::default(), &mut state);
        assert!(old.iter().any(|word| word == i18n::t("当前网关未提供按模型的每日用量")), "{old:?}");
        assert!(!old.iter().any(|text| text.contains("0 Token")), "{old:?}");
    }
}

#[cfg(test)]
#[test]
fn metadata_and_failure_tabs_keep_unknown_distinct_and_omit_duplicate_gateway_card() {
    fn collect(shape: &egui::Shape, words: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(t) => words.push(t.galley.text().to_owned()),
            egui::Shape::Vec(shapes) => for s in shapes { collect(s, words); },
            _ => {}
        }
    }
    let snap = Snapshot { version: "fixture-gateway-only-in-settings".into(), ..Default::default() };
    let history = crate::gateway::UsageHistory::new(crate::kernel::repaint::repaint_fn(|| {}));
    let zero = AnalyticsView::default();
    for dark in [false, true] {
        for (w, h) in [(1600.0,1000.0),(900.0,560.0)] {
            let ctx = egui::Context::default();
            crate::theme::apply_light(&ctx);
            crate::theme::set_graphite(&ctx,dark);
            let render = |tab, data: Option<&AnalyticsView>, fail| {
                let mut state = AnalyticsUi { tab, ..Default::default() };
                if data.is_some() { state.metadata_loaded(); }
                if fail { state.metadata_failed("fixture-read-error".into()); }
                let frame = ctx.run_ui(egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(w,h))),
                    ..Default::default()
                }, |ui| {
                    crate::theme::graphite::scope(ui, |ui| {
                        show(ui, &snap, data, None, &history, false, &mut state, "");
                    });
                });
                let mut words = Vec::new();
                for shape in &frame.shapes { collect(&shape.shape, &mut words); }
                words.join("\n")
            };
            let missing = render(3,None,true);
            assert!(missing.contains(i18n::t("尚无元数据统计，无法判断覆盖率")), "{missing}");
            assert!(missing.contains("fixture-read-error"));
            assert!(!missing.contains("fixture-gateway-only-in-settings"));
            assert!(!missing.contains(i18n::t("网关状态")));
            let known = render(3,Some(&zero),true);
            assert!(known.contains(i18n::t("覆盖率未知：分母为零或统计不一致")), "{known}");
            assert!(known.contains("0 / 0"));
            assert!(known.contains("fixture-read-error"));
            let failures = render(2,None,true);
            assert!(failures.contains(i18n::t("尚无元数据统计，无法判断是否存在失败")), "{failures}");
            assert!(!failures.contains(i18n::t("暂无失败记录")));
            assert!(render(2,Some(&zero),false).contains(i18n::t("暂无失败记录")));
        }
    }
}


#[cfg(all(windows, feature = "fixture-frame-export"))]
pub(crate) fn fixture_week_request_overview(ui: &mut Ui, history: &crate::gateway::UsageHistory) {
    // Capture a lower, normally scrolled production block by its exact renderer.
    // The caller applies the same theme boundary as the Analytics page.
    week_request_overview(ui, history);
}

#[cfg(all(windows,feature="fixture-frame-export"))]
pub(crate) fn fixture_native_overview(ui:&mut Ui,snap:&Snapshot,analytics:Option<&AnalyticsView>,
    circuits:Option<&Vec<crate::gateway::CircuitView>>,live:Option<crate::ui::live_flow_page::LivePreview>,requests:bool,missing:bool)->bool {
    let Some(mut state)=overview::fixture_state(requests,missing) else{return false;};
    if analytics.is_some(){state.metadata_loaded();}
    let history=crate::gateway::UsageHistory::new(crate::kernel::repaint::repaint_fn(||{}));
    // Actual product entrypoint. No network/polling of any Fetcher, no fake
    // visual surface or alternate renderer. The diagnostic driver filters input.
    !show_with_overview(ui,snap,analytics,None,&history,false,&mut state,"fixture-only",circuits,live) && state.tab==5
}
