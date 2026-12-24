//! 分析：用量、任务分布、模型失败、元数据统计
//! 数据源：/admin/metadata/usage/*、/admin/metadata/tasks、/admin/metadata、/admin/status

use crate::kernel::i18n;
use crate::gateway::{AnalyticsView, ModelUsageDay, Snapshot, TaskView};
use crate::theme::*;
use crate::widgets::{ago, data_table, fmt_latency, fmt_num, fmt_uptime};
use super::trace_page::observation_skin::{
    self as skin, badge, bar_chart, card, divider, fetch_freshness, hbar, kv,
    muted, page_header, primary_button, section_title, segmented, stat_grid,
};
use egui::{Align, Frame, Label, Layout, Margin, RichText, Ui};
#[cfg(test)]
use egui::Vec2;
use egui_extras::Column;

#[derive(Default)]
pub struct AnalyticsUi {
    pub tab: usize, // 0 用量 1 任务分布 2 模型失败 3 元数据统计
    pub search: String,
    model_usage_selection: Option<(String, String)>,
    model_usage_date: Option<String>,
    context: super::context_inspector::ContextInspectorUi,
}

fn context_tab_label() -> &'static str {
    if i18n::is_zh() { "上下文检查" } else { "Context inspector" }
}

impl AnalyticsUi {
    pub(crate) fn reset_context_inspector(&mut self) { self.context.reset(); }
}

pub fn show(
    ui: &mut Ui,
    snap: &Snapshot,
    analytics: Option<&AnalyticsView>,
    tasks: Option<&Vec<TaskView>>,
    history: &crate::gateway::UsageHistory,
    loading: bool,
    aui: &mut AnalyticsUi,
    base: &str,
) -> bool {
    let mut refresh = false;
    Frame::new()
        .inner_margin(Margin {
            left: 28,
            right: 28,
            top: 14,
            bottom: 20,
            ..Default::default()
        })
        .show(ui, |ui| {
            page_header(
                ui,
                i18n::t("分析"),
                i18n::t("用量、任务分布、模型失败与元数据统计"),
                |ui| {
                    if aui.tab != 4 && primary_button(ui, i18n::t("刷新")).clicked() {
                        refresh = true;
                    }
                    if loading && aui.tab != 4 {
                        ui.label(RichText::new(i18n::t("加载中…")).small().color(skin::color(ui, TEXT_MUTED)));
                    }
                },
            );
            ui.add_space(10.0);
            aui.tab = segmented(ui, &[i18n::t("用量"), i18n::t("任务分布"), i18n::t("模型失败"), i18n::t("元数据统计"), context_tab_label()], aui.tab);
            ui.add_space(10.0);
            if aui.tab == 0 {
                if let Some(t) = history.analytics_lifetime.loaded_at {
                    muted(ui, &i18n::tf("上次成功读取：{} 秒前", &[&t.elapsed().as_secs()]));
                }
                if let Some(e) = history.analytics_lifetime.err.as_deref() {
                    ui.colored_label(skin::color(ui, AMBER), i18n::tf("用量读取失败：{}", &[&e]));
                }
            }
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .scroll_bar_visibility(
                    egui::containers::scroll_area::ScrollBarVisibility::AlwaysVisible,
                )
                .show(ui, |ui| match aui.tab {
                    0 => tab_usage(ui, history, aui),
                    1 => tab_tasks(ui, tasks, aui),
                    2 => tab_models(ui, analytics),
                    3 => tab_meta(ui, snap, analytics),
                    _ => aui.context.show(ui, base),
                });
        });
    refresh
}

// Native-only screenshot cases reuse the production card renderers and fixed synthetic counts.
#[cfg(all(windows, feature = "fixture-frame-export"))]
pub(crate) fn fixture_week(ui: &mut Ui) {
    let mut history = crate::gateway::UsageHistory::new(crate::kernel::repaint::repaint_fn(|| {}));
    history.week.value = Some((1..=7).map(|day| crate::gateway::DayView {
        date: format!("2026-12-{day:02}"), requests: 123_456, success: 111_234, errors: 12_222,
        prompt_tokens: 303_000_000, completion_tokens: 456_789,
    }).collect());
    week_request_overview(ui, &history);
}

#[cfg(all(windows, feature = "fixture-frame-export"))]
pub(crate) fn fixture_failures(ui: &mut Ui) {
    let a = AnalyticsView { error_total: 1_234_567,
        error_categories: vec![("too_many_requests".into(), 1_200_000), ("transport_error".into(), 34_567)],
        top_failing: vec![
            ("synthetic-provider/very-long-model-name-with-distinct-suffix:fixture-only".into(), 1_234_567),
            ("synthetic-provider/secondary-model:example".into(), 123_456),
        ],
        ..Default::default()
    };
    tab_models(ui, Some(&a));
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
        ui.add_space(6.0);
        if ui.available_width() >= 530.0 {
            let w = ui.available_width();
            data_table(ui, "model-usage-calendar", &[
                Column::initial(w * 0.24), Column::initial(w * 0.15),
                Column::initial(w * 0.17), Column::initial(w * 0.17), Column::remainder(),
            ], 218.0)
            .header(26.0, |mut head| {
                head.col(|ui| { ui.strong(i18n::t("日期")); });
                for title in ["请求数", "输入 Token", "输出 Token", "总 Token"] {
                    head.col(|ui| usage_number(ui, i18n::t(title).into(), false));
                }
            })
            .body(|body| {
                body.rows(26.0, series.len(), |mut line| {
                    let (date, (requests, input, output)) = series[line.index()];
                    line.col(|ui| select_usage_date(ui, aui, date, today));
                    line.col(|ui| usage_number(ui, fmt_num(requests), false));
                    line.col(|ui| usage_number(ui, fmt_num(input), false));
                    line.col(|ui| usage_number(ui, fmt_num(output), false));
                    line.col(|ui| usage_number(ui, format!("{} Token", fmt_num(input.saturating_add(output))), true));
                });
            });
        } else {
            // Keep the exact values readable without squeezing them into tiny columns.
            for (date, (requests, input, output)) in &series {
                ui.horizontal_wrapped(|ui| {
                    select_usage_date(ui, aui, date, today);
                    ui.label(RichText::new(format!("{} Token", fmt_num(input.saturating_add(*output)))).monospace().strong());
                });
                muted(ui, &i18n::tf("{} 次请求 · 输入 {} / 输出 {}", &[&fmt_num(*requests), &fmt_num(*input), &fmt_num(*output)]));
            }
        }

        let date = aui.model_usage_date.as_ref().unwrap_or(today);
        let mut rows = filtered.into_iter().filter(|row| &row.date == date).collect::<Vec<&ModelUsageDay>>();
        rows.sort_by(|a, b| b.tokens().cmp(&a.tokens())
            .then_with(|| a.provider.cmp(&b.provider)).then_with(|| a.model_id.cmp(&b.model_id)));
        ui.add_space(9.0);
        ui.label(RichText::new(i18n::tf("{} 模型用量", &[&date])).strong());
        muted(ui, i18n::t("网关已记录用量，不等同上游账单。旧记录可能未区分实报与估算。"));
        if rows.is_empty() {
            muted(ui, i18n::t("该日没有匹配的网关用量记录"));
            return;
        }
        let w = ui.available_width();
        if w < 720.0 {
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
            let body_height = (rows.len() as f32 * 42.0 + 12.0).min(240.0);
            data_table(ui, "daily-model-usage", &[
                Column::initial(w * 0.28), Column::initial(w * 0.10),
                Column::initial(w * 0.11), Column::initial(w * 0.11),
                Column::initial(w * 0.12), Column::initial(w * 0.11), Column::remainder(),
            ], body_height)
                .header(28.0, |mut h| {
                    h.col(|ui| { ui.strong(i18n::t("模型 / 供应商")); });
                    for title in ["请求数", "输入 Token", "输出 Token", "已记录合计", "上游实报", "本地估算"] {
                        h.col(|ui| usage_number(ui, i18n::t(title).into(), false));
                    }
                })
                .body(|body| {
                    body.rows(42.0, rows.len(), |mut line| {
                        let row = rows[line.index()];
                        line.col(|ui| {
                            ui.add(Label::new(RichText::new(&row.model_id).strong()).truncate()).on_hover_text(&row.model_id);
                            muted(ui, &row.provider);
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
    });
}

fn select_usage_date(ui: &mut Ui, aui: &mut AnalyticsUi, date: &str, today: &str) {
    let label = if date == today { format!("{} {date}", i18n::t("今天")) } else { date.into() };
    if skin::selection_label(ui, aui.model_usage_date.as_deref().unwrap_or(today) == date, label).clicked() {
        aui.model_usage_date = (date != today).then(|| date.to_owned());
    }
}

fn usage_number(ui: &mut Ui, text: String, emphasized: bool) {
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        let value = RichText::new(&text).monospace();
        let value = if emphasized { value.strong() } else { value };
        ui.add(Label::new(value).truncate()).on_hover_text(text);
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
        ("token", display(tok), String::new(), TEXT),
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
        data_table(
            ui,
            "ana_tasks",
            &[Column::auto(), Column::auto(), Column::auto(), Column::auto(), Column::auto(), Column::auto(), Column::auto(), Column::auto(), Column::remainder()],
            460.0,
        )
        .header(30.0, |mut h| {
            for t in [
                "Agent",
                i18n::t("类型"),
                i18n::t("模型"),
                i18n::t("供应商"),
                i18n::t("请求"),
                i18n::t("错误"),
                i18n::t("延迟"),
                "token",
                i18n::t("最近"),
            ] {
                h.col(|ui| {
                    ui.label(RichText::new(t).size(12.0).strong().color(skin::color(ui, TEXT)));
                });
            }
        })
        .body(|body| {
            body.rows(30.0, list.len().min(300), |mut row| {
                let t = list[row.index()];
                row.col(|ui| {
                    ui.add(Label::new(RichText::new(&t.agent).size(12.5)).truncate());
                });
                row.col(|ui| {
                    if t.task_kind.is_empty() {
                        muted(ui, "—");
                    } else {
                        badge(ui, &t.task_kind);
                    }
                });
                row.col(|ui| {
                    ui.add(Label::new(RichText::new(&t.model_id).size(11.5)).truncate());
                });
                row.col(|ui| {
                    ui.add(Label::new(RichText::new(&t.provider).size(11.5)).truncate());
                });
                row.col(|ui| muted(ui, &fmt_num(t.request_count)));
                row.col(|ui| {
                    ui.label(
                        RichText::new(fmt_num(t.error_count))
                            .size(11.5)
                            .color(skin::color(ui, if t.error_count > 0 { RED } else { TEXT_MUTED })),
                    );
                });
                row.col(|ui| muted(ui, &fmt_latency(Some(t.avg_latency_ms))));
                row.col(|ui| muted(ui, &fmt_num(t.prompt_tokens + t.completion_tokens)));
                row.col(|ui| muted(ui, &ago(t.last_used_at)));
            });
        });
    });
}

// ── 模型失败 ─────────────────────────────────────────────────────────

fn tab_models(ui: &mut Ui, analytics: Option<&AnalyticsView>) {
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
        (i18n::t("失败模型"), failing, i18n::t("个").into(), AMBER),
        (i18n::t("错误分类"), cats, i18n::t("类").into(), TEXT),
        (i18n::t("学习到限流"), learned, i18n::t("条").into(), TEXT),
    ]);
    ui.add_space(14.0);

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

fn tab_meta(ui: &mut Ui, snap: &Snapshot, analytics: Option<&AnalyticsView>) {
    let models = analytics
        .map(|a| fmt_num(a.total_models))
        .unwrap_or_else(|| fmt_num(snap.model_total()));
    let usage_rec = analytics
        .map(|a| fmt_num(a.usage_records))
        .unwrap_or_else(|| "—".to_string());
    let sources = analytics
        .map(|a| a.synced_sources.to_string())
        .unwrap_or_else(|| "—".to_string());
    let learned = analytics
        .map(|a| fmt_num(a.learned_rate_limits))
        .unwrap_or_else(|| "—".to_string());
    stat_grid(ui, &[
        (i18n::t("模型总数"), models, i18n::t("个").into(), TEXT),
        (i18n::t("用量记录"), usage_rec, i18n::t("条").into(), TEXT),
        (i18n::t("同步源"), sources, i18n::t("个").into(), TEXT),
        (i18n::t("学习到限流"), learned, i18n::t("条").into(), TEXT),
    ]);
    ui.add_space(14.0);

    responsive_pair(ui, 760.0, |ui| {
        card(ui, |ui| {
            ui.set_width(ui.available_width());
            section_title(ui, i18n::t("元数据覆盖"), i18n::t("模型能力与价格已知比例"));
            ui.add_space(8.0);
            match analytics {
                Some(a) => {
                    let total = a.total_models.max(1);
                    let pct = |n: u64| n as f64 / total as f64 * 100.0;
                    hbar(
                        ui,
                        i18n::t("上下文窗口"),
                        pct(a.with_context_window) as f32,
                        100.0,
                        BLUE,
                    );
                    hbar(ui, i18n::t("有价格"), pct(a.with_pricing) as f32, 100.0, GREEN);
                    hbar(ui, i18n::t("支持视觉"), pct(a.with_vision) as f32, 100.0, AMBER);
                    ui.add_space(8.0);
                    divider(ui);
                    ui.add_space(6.0);
                    kv(
                        ui,
                        i18n::t("上下文窗口"),
                        &format!(
                            "{} / {}",
                            fmt_num(a.with_context_window),
                            fmt_num(a.total_models)
                        ),
                    );
                    kv(
                        ui,
                        i18n::t("有价格"),
                        &format!("{} / {}", fmt_num(a.with_pricing), fmt_num(a.total_models)),
                    );
                    kv(
                        ui,
                        i18n::t("支持视觉"),
                        &format!("{} / {}", fmt_num(a.with_vision), fmt_num(a.total_models)),
                    );
                }
                None => muted(ui, i18n::t("正在读取…")),
            }
        });
    }, |ui| {
        card(ui, |ui| {
            ui.set_width(ui.available_width());
            section_title(ui, i18n::t("网关状态"), i18n::t("运行期累计"));
            ui.add_space(8.0);
            kv(ui, i18n::t("版本"), &snap.version);
            kv(ui, i18n::t("运行时长"), &fmt_uptime(snap.uptime_seconds));
            kv(
                ui,
                i18n::t("供应商"),
                &i18n::tf("{} 个（{} 健康）", &[&snap.providers.len(), &snap.healthy_count()]),
            );
            kv(
                ui,
                i18n::t("密钥"),
                &i18n::tf("{} / {} 可用", &[&snap.key_available(), &snap.key_total()]),
            );
            kv(ui, i18n::t("总请求"), &fmt_num(snap.total_requests));
            kv(ui, i18n::t("总错误"), &fmt_num(snap.total_errors));
        });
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
