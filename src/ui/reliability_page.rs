//! 可靠性：尝试分析 / 熔断器 / 部署状态 / 尝试记录
//! 数据源：/admin/metadata/attempts/analyze、/admin/circuit-breakers、/admin/metadata/deployments、/admin/metadata/attempts

use crate::kernel::i18n;
use crate::gateway::{AnalysisView, AttemptView, CircuitView, DeploymentView, ErrRow, Snapshot};
use crate::theme::graphite::{self, palette_for_ui};
use crate::ui::trace_page::observation_skin as skin;
use crate::widgets::{*, surface::{self, Tone}};
use egui::{
    Align, Color32, CornerRadius, Frame, Label, Layout, Margin, RichText, Sense, Stroke, Ui, Vec2,
};
use egui_extras::Column;

#[derive(Default)]
pub struct ReliabilityUi {
    pub tab: usize, // 0 分析 1 熔断 2 部署 3 尝试
    pub only_fail: bool,
    pub search: String,
    pub circuit_writable: bool,
    pub circuit_notice: Option<String>,
    // Independent fetch evidence for analysis, deployments, attempts, errors.
    pub read_notices: [Option<String>; 4],
    pub deployment_stale: bool,
}

/// 熔断器动作
#[derive(Clone, Debug)]
pub enum CbAction {
    ResetAll,
    Reset(String),
    ForceOpen(String),
}

/// 页面动作：由 main.rs 发请求
pub enum ReliabilityAction {
    None,
    Refresh,
    Cb(CbAction),
}

/// 描边小按钮（行内操作）
fn rel_copy(zh: &'static str, en: &'static str) -> &'static str {
    if i18n::is_zh() { zh } else { en }
}

fn unknown_read() -> &'static str { rel_copy("数据未知，尚未确认读取", "Data unknown; read not confirmed") }

fn small_btn(ui: &mut Ui, text: &str) -> egui::Response {
    compact(ui, |ui| surface::small_button(ui, text))
}

pub fn show(
    ui: &mut Ui,
    snap: &Snapshot,
    analysis: Option<&AnalysisView>,
    circuits: Option<&Vec<CircuitView>>,
    deployments: Option<&Vec<DeploymentView>>,
    attempts: Option<&Vec<AttemptView>>,
    errors: Option<&Vec<ErrRow>>,
    loading: bool,
    rui: &mut ReliabilityUi,
) -> ReliabilityAction {
    graphite::page(ui, |ui| show_surface(ui, snap, analysis, circuits, deployments, attempts, errors, loading, rui))
}

#[allow(clippy::too_many_arguments)]
fn show_surface(
    ui: &mut Ui,
    snap: &Snapshot,
    analysis: Option<&AnalysisView>,
    circuits: Option<&Vec<CircuitView>>,
    deployments: Option<&Vec<DeploymentView>>,
    attempts: Option<&Vec<AttemptView>>,
    errors: Option<&Vec<ErrRow>>,
    loading: bool,
    rui: &mut ReliabilityUi,
) -> ReliabilityAction {
    let p = palette_for_ui(ui);
    let mut refresh = false;
    let mut cb: Option<CbAction> = None;
    Frame::new()
        .inner_margin(Margin {
            left: page_margin_x(ui),
            right: page_margin_x(ui),
            top: 14,
            bottom: 20,
            ..Default::default()
        })
        .show(ui, |ui| {
            skin::page_header(
                ui,
                i18n::t("可靠性"),
                i18n::t("回退链、熔断器与上游错误分析"),
                |ui| {
                    if skin::primary_button(ui, i18n::t("刷新")).clicked() {
                        refresh = true;
                    }
                    if loading {
                        ui.label(RichText::new(i18n::t("加载中…")).small().color(p.text_muted));
                    }
                },
            );
            ui.add_space(10.0);
            rui.tab = skin::segmented(ui, &[i18n::t("分析"), i18n::t("熔断器"), i18n::t("部署状态"), i18n::t("尝试记录")], rui.tab);
            ui.add_space(10.0);

            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .scroll_bar_visibility(
                    egui::containers::scroll_area::ScrollBarVisibility::AlwaysVisible,
                )
                .show(ui, |ui| {
                    let sources: &[usize] = match rui.tab { 0 => &[0], 1 => &[], 2 => &[1], _ => &[2, 3] };
                    for &source in sources {
                        if let Some(notice) = &rui.read_notices[source] {
                            ui.add(Label::new(RichText::new(notice).small().color(p.text_muted)).wrap());
                        }
                    }
                    match rui.tab {
                        0 => tab_analysis(ui, snap, analysis),
                        1 => tab_circuits(ui, circuits, rui.circuit_writable, rui.circuit_notice.as_deref(), &mut cb),
                        2 => tab_deployments(ui, deployments, rui.deployment_stale),
                        _ => tab_attempts(ui, attempts, errors, rui),
                    }
                });
        });
    match cb {
        Some(a) => ReliabilityAction::Cb(a),
        None if refresh => ReliabilityAction::Refresh,
        None => ReliabilityAction::None,
    }
}

// Use the existing measured grid and shared scope-aware stat cards with the
// actual theme's semantic inks (including contrast-safe light status colors).
fn reliability_stats(ui: &mut Ui, cards: &[(&str, String, String, Color32)]) {
    let cols = stat_columns(ui, cards, egui::FontId::proportional(24.0), 30.0);
    for row in cards.chunks(cols) {
        ui.columns(cols, |columns| {
            for (column, (label, value, sub, color)) in columns.iter_mut().zip(row) {
                let width = column.available_width();
                surface::stat_card(column, width, label, value, sub, *color);
            }
        });
        ui.add_space(8.0);
    }
}

// ── 分析 ─────────────────────────────────────────────────────────────

// A short list occupies only its content height. Dense lists stay reachable
// inside a bounded native scrollbar without pushing the cumulative metrics
// or the deployments table below a needlessly tall panel.
fn bounded_analysis_rows(ui: &mut Ui, id: &str, add: impl FnOnce(&mut Ui)) {
    ui.scope_builder(egui::UiBuilder::new().id(egui::Id::new(id)), |ui| {
        ui.style_mut().spacing.scroll = crate::theme::readable_solid_scroll();
        egui::ScrollArea::vertical()
            .id_salt(id)
            .max_height(208.0)
            .min_scrolled_height(0.0)
            .auto_shrink([false, true])
            .scroll_bar_visibility(egui::containers::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
            .show(ui, add);
    });
}

// A rate without a denominator (or with contradictory counters) is unknown.
fn fallback_rate_text(total: u64, fallback: u64) -> Option<String> {
    if total == 0 || fallback > total { return None; }
    if fallback == 0 { return Some("0.0%".into()); }
    // Compare the 0.01% boundary with integers: a tiny positive is never zero.
    if u128::from(fallback) * 10_000 < u128::from(total) {
        return Some("<0.01%".into());
    }
    let percent = fallback as f64 / total as f64 * 100.0;
    Some(if percent < 1.0 { format!("{percent:.2}%") } else { format!("{percent:.1}%") })
}

// Visual category identity only; no inference about retry, provider health,
// or route policy. Unknown failures remain errors and raw labels are unchanged.
fn error_category_tone(category: &str) -> Tone {
    if category == "rate_limited" { Tone::Warning } else { Tone::Error }
}

fn error_category_ink(category: &str, amber: Color32, red: Color32) -> Color32 {
    match error_category_tone(category) { Tone::Warning => amber, _ => red }
}

fn tab_analysis(ui: &mut Ui, snap: &Snapshot, a: Option<&AnalysisView>) {
    let p = palette_for_ui(ui);
    let cards = match a {
        Some(a) => {
            let rate = fallback_rate_text(a.total_attempts, a.fallback_attempts);
            let rate_ink = if rate.is_none() { p.text_muted }
                else if a.fallback_attempts == 0 { p.text } else { p.amber };
            [
                (i18n::t("总尝试"), fmt_num(a.total_attempts), i18n::t("次").into(), p.text),
                (i18n::t("成功"), fmt_num(a.successful_attempts), i18n::t("次").into(), p.green),
                (i18n::t("失败"), fmt_num(a.failed_attempts), i18n::t("次").into(),
                    if a.failed_attempts > 0 { p.red } else { p.text_muted }),
                (i18n::t("回退率"), rate.unwrap_or_else(|| "—".into()),
                    i18n::tf("{} 次回退", &[&a.fallback_attempts]), rate_ink),
            ]
        },
        None => [
            (i18n::t("总尝试"), "—".into(), String::new(), p.text_muted),
            (i18n::t("成功"), "—".into(), String::new(), p.text_muted),
            (i18n::t("失败"), "—".into(), String::new(), p.text_muted),
            (i18n::t("回退率"), "—".into(), String::new(), p.text_muted),
        ],
    };
    reliability_stats(ui, &cards);
    ui.add_space(14.0);

    // Content-height cards keep the hot-deployment table close; only dense lists scroll.
    let errors = |ui: &mut Ui| {
        skin::section_card(ui, |ui| {
            skin::section_title(ui, i18n::t("错误分类"), i18n::t("按上游返回归类"));
            ui.add_space(8.0);
            match a {
                Some(a) if !a.top_error_categories.is_empty() => {
                    let max = a.top_error_categories.iter().map(|(_, n)| *n).max().unwrap_or(0) as f32;
                    bounded_analysis_rows(ui, "reliability_error_categories", |ui| {
                        for (k, n) in &a.top_error_categories {
                            let ink = error_category_ink(k, p.amber, p.red);
                            ui.scope(|ui| skin::hbar(ui, k, *n as f32, max, ink)).response
                                .on_hover_text(format!("{k} · {}", fmt_num(*n)));
                        }
                    });
                }
                Some(_) => skin::muted(ui, i18n::t("暂无错误记录")),
                None => skin::muted(ui, unknown_read()),
            }
        });
    };
    let recommendations = |ui: &mut Ui| {
        skin::section_card(ui, |ui| {
            skin::section_title(ui, i18n::t("修复建议"), i18n::t("网关自动生成"));
            ui.add_space(6.0);
            bounded_analysis_rows(ui, "repair_recommendations", |ui| {
                match a {
                    Some(a) if !a.recommendations.is_empty() => {
                        for r in &a.recommendations {
                            ui.horizontal_top(|ui| {
                                ui.label(RichText::new("•").color(p.blue));
                                ui.add(Label::new(RichText::new(r).size(12.0).color(p.text)).wrap());
                            });
                            ui.add_space(3.0);
                        }
                    }
                    Some(_) => skin::muted(ui, i18n::t("暂无建议")),
                    None => skin::muted(ui, unknown_read()),
                }
            });
            skin::divider(ui);
            ui.add_space(5.0);
            skin::section_title(ui, i18n::t("网关累计"), i18n::t("来自 /admin/status"));
            ui.horizontal_wrapped(|ui| {
                for (label, count) in [(i18n::t("总请求"), snap.total_requests),
                    (i18n::t("总错误"), snap.total_errors)] {
                    if snap.ok {
                        skin::kv(ui, label, &fmt_num(count));
                    } else {
                        ui.horizontal(|ui| {
                            ui.add_sized([96.0, 18.0], Label::new(RichText::new(label)
                                .small().color(p.text_muted)).truncate());
                            ui.label(RichText::new("—").small().color(p.text_muted));
                        });
                    }
                }
            });
        });
    };
    if ui.available_width() >= 740.0 {
        ui.columns(2, |columns| { errors(&mut columns[0]); recommendations(&mut columns[1]); });
    } else {
        errors(ui);
        ui.add_space(10.0);
        recommendations(ui);
    }
    ui.add_space(14.0);

    // ── 热点部署 ──
    skin::card(ui, |ui| {
        ui.set_width(ui.available_width());
        skin::section_title(ui, i18n::t("热点部署"), i18n::t("失败次数最多的 部署 / 模型 / 密钥"));
        ui.add_space(8.0);
        let Some(a) = a else { skin::muted(ui, unknown_read()); return; };
        let hot = &a.hot_deployments;
        if hot.is_empty() {
            skin::muted(ui, i18n::t("暂无热点部署"));
            return;
        }
        let w = ui.available_width();
        compact_data_table(
            ui,
            "rel_hot",
            &[Column::initial(w * 0.25), Column::initial(w * 0.12), Column::initial(w * 0.25), Column::initial(w * 0.07), Column::initial(w * 0.07), Column::remainder()],
            30.0, hot.len(), 420.0,
        )
        .header(30.0, |mut h| {
            for t in [i18n::t("部署"), i18n::t("供应商"), i18n::t("模型"), i18n::t("尝试"), i18n::t("失败"), i18n::t("错误分类")] {
                h.col(|ui| {
                    ui.label(RichText::new(t).size(12.0).strong().color(p.text));
                });
            }
        })
        .body(|body| {
            body.rows(30.0, hot.len(), |mut row| {
                let h = &hot[row.index()];
                row.col(|ui| {
                    ui.add(Label::new(RichText::new(&h.deployment).size(12.0)).truncate()).on_hover_text(&h.deployment);
                });
                row.col(|ui| {
                    ui.add(Label::new(RichText::new(&h.provider).size(11.5)).truncate()).on_hover_text(&h.provider);
                });
                row.col(|ui| {
                    ui.add(Label::new(RichText::new(&h.model_id).size(11.5)).truncate()).on_hover_text(&h.model_id);
                });
                row.col(|ui| skin::muted(ui, &fmt_num(h.attempts)));
                row.col(|ui| {
                    ui.label(
                        RichText::new(fmt_num(h.failures))
                            .size(11.5)
                            .color(if h.failures > 0 { p.red } else { p.text_muted }),
                    );
                });
                row.col(|ui| {
                    if h.last_error_category.is_empty() {
                        skin::muted(ui, "—");
                    } else {
                        ui.scope(|ui| surface::badge(ui, &h.last_error_category,
                            error_category_tone(&h.last_error_category))).response.on_hover_text(&h.last_error_category);
                    }
                });
            });
        });
    });
}

// ── 熔断器 ───────────────────────────────────────────────────────────

// Reserve the two actual controls before assigning the remaining width to
// descriptive text. A long circuit key or description must not consume the
// action column, and a very narrow window gets a local horizontal scrollbar.
fn circuit_action_width(ui: &Ui) -> f32 {
    let font = egui::TextStyle::Small.resolve(ui.style());
    let measure = |label: &str| ui.painter().layout_no_wrap(label.to_owned(), font.clone(),
        Color32::WHITE).size().x.ceil();
    // Two buttons, each with padding on both sides, plus the row gap.
    (measure(i18n::t("重置")) + measure(i18n::t("强制打开"))
        + 4.0 * ui.spacing().button_padding.x + 8.0 + 24.0).max(160.0)
}

fn tab_circuits(ui: &mut Ui, circuits: Option<&Vec<CircuitView>>, writable: bool, notice: Option<&str>, act: &mut Option<CbAction>) {
    let p = palette_for_ui(ui);
    if let Some(notice) = notice {
        ui.label(RichText::new(notice).color(p.amber));
    }
    if circuits.is_none() {
        skin::card(ui, |ui| skin::muted(ui, i18n::t("暂无数据")));
        return;
    }
    let list = circuits.map(|v| v.as_slice()).unwrap_or(&[]);
    let open = list.iter().filter(|c| c.state == "open").count();
    let half = list.iter().filter(|c| c.state == "half_open").count();
    reliability_stats(ui, &[
        (i18n::t("熔断器"), fmt_num(list.len() as u64), i18n::t("个").into(), p.text),
        (i18n::t("已打开"), fmt_num(open as u64), i18n::t("个").into(),
            if open > 0 { p.red } else { p.text_muted }),
        (i18n::t("半开"), fmt_num(half as u64), i18n::t("个").into(),
            if half > 0 { p.amber } else { p.text_muted }),
        (i18n::t("已关闭"), fmt_num(list.iter().filter(|c| c.state == "closed").count() as u64),
            i18n::t("个").into(), p.green),
    ]);
    ui.add_space(14.0);

    skin::card(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            skin::section_title(ui, i18n::t("熔断器状态"), i18n::t("来源 /admin/circuit-breakers"));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_enabled_ui(writable && !list.is_empty(), |ui| {
                    if !list.is_empty() && small_btn(ui, i18n::t("全部重置")).clicked() {
                        *act = Some(CbAction::ResetAll);
                    }
                });
            });
        });
        ui.add_space(8.0);
        if list.is_empty() {
            skin::muted(ui, i18n::t("当前没有熔断器记录"));
            return;
        }
        let key_width = (ui.available_width() * 0.20).clamp(96.0, 220.0);
        let status_width: f32 = 150.0;
        let largest_count = list.iter().map(|c| c.failure_count).max().unwrap_or(0);
        let small = egui::TextStyle::Small.resolve(ui.style());
        let count_width = (ui.painter().layout_no_wrap(fmt_num(largest_count),
            small, Color32::WHITE).size().x.ceil() + 16.0).max(100.0);
        let action_width = circuit_action_width(ui);
        let cols = [Column::initial(key_width), Column::initial(status_width),
            Column::initial(count_width), Column::remainder(), Column::exact(action_width)];
        let required = key_width + status_width + count_width + 120.0 + action_width
            + 4.0 * 8.0 + egui::style::ScrollStyle::solid().allocated_width() + 4.0;
        let mut render = |ui: &mut Ui| {
            compact_data_table(ui, "rel_cb_actions_v2", &cols, 30.0, list.len(), 420.0)
            .header(30.0, |mut h| {
                for t in [i18n::t("键"), i18n::t("状态"), i18n::t("失败次数"), i18n::t("说明"), i18n::t("操作")] {
                    h.col(|ui| {
                        ui.label(RichText::new(t).size(12.0).strong().color(p.text));
                    });
                }
            })
            .body(|body| {
                body.rows(30.0, list.len(), |mut row| {
                    let c = &list[row.index()];
                    let (st, tone) = match c.state.as_str() {
                        "open" => (i18n::t("已打开"), Tone::Error),
                        "half_open" => (i18n::t("半开"), Tone::Warning),
                        "closed" => (i18n::t("已关闭"), Tone::Success),
                        _ => (c.state.as_str(), Tone::Neutral),
                    };
                    row.col(|ui| {
                        ui.add(Label::new(RichText::new(&c.key).size(11.5).monospace()).truncate())
                            .on_hover_text(&c.key);
                    });
                    row.col(|ui| {
                        ui.scope(|ui| surface::status(ui, st, tone)).response.on_hover_text(st);
                    });
                    row.col(|ui| skin::muted(ui, &fmt_num(c.failure_count)));
                    row.col(|ui| {
                        skin::muted(
                            ui,
                            if c.state == "open" {
                                i18n::t("上游持续失败，暂停调用")
                            } else {
                                "—"
                            },
                        );
                    });
                    row.col(|ui| {
                        ui.add_enabled_ui(writable, |ui| {
                            ui.horizontal(|ui| {
                                if small_btn(ui, i18n::t("重置")).clicked() {
                                    *act = Some(CbAction::Reset(c.key.clone()));
                                }
                                if small_btn(ui, i18n::t("强制打开")).clicked() {
                                    *act = Some(CbAction::ForceOpen(c.key.clone()));
                                }
                            });
                        });
                    });
                });
            });
        };
        if ui.available_width() < required {
            ui.scope(|ui| {
                ui.style_mut().spacing.scroll = crate::theme::readable_solid_scroll();
                egui::ScrollArea::horizontal().id_salt("rel_cb_horizontal_v2")
                    .scroll_bar_visibility(egui::containers::scroll_area::ScrollBarVisibility::AlwaysVisible)
                    .auto_shrink([false, true]).show(ui, |ui| {
                        ui.set_width(required);
                        render(ui);
                    });
            });
        } else {
            render(ui);
        }
    });
}

// ── 部署 ─────────────────────────────────────────────────────────────

fn tab_deployments(ui: &mut Ui, deployments: Option<&Vec<DeploymentView>>, stale: bool) {
    let p = palette_for_ui(ui);
    let list = deployments.map(|v| v.as_slice()).unwrap_or(&[]);
    let cooling = list.iter().filter(|d| d.in_cooldown()).count();
    let total_err = deployments.and_then(|rows| rows.iter().try_fold(0u64, |n, d| n.checked_add(d.error_count)));
    let count = |n| if deployments.is_some() { fmt_num(n) } else { "—".into() };
    reliability_stats(ui, &[
        (i18n::t("部署总数"), count(list.len() as u64), i18n::t("个").into(),
            if deployments.is_some() { p.text } else { p.text_muted }),
        (i18n::t("冷却中"), if stale { "—".into() } else { count(cooling as u64) }, i18n::t("个").into(),
            if !stale && cooling > 0 { p.amber } else { p.text_muted }),
        (i18n::t("累计错误"), total_err.map(fmt_num).unwrap_or_else(|| "—".into()), i18n::t("次").into(),
            if total_err.is_some_and(|n| n > 0) { p.red } else { p.text_muted }),
        (i18n::t("数据源"), "deployments".into(), String::new(), p.text_muted),
    ]);
    ui.add_space(14.0);

    skin::card(ui, |ui| {
        ui.set_width(ui.available_width());
        skin::section_title(ui, i18n::t("部署状态"), i18n::t("成功 / 失败计数与连续失败"));
        ui.add_space(8.0);
        if list.is_empty() {
            skin::muted(ui, if deployments.is_some() { i18n::t("暂无部署记录") } else { unknown_read() });
            return;
        }
        compact_data_table(
            ui,
            "rel_dep",
            &[Column::auto(), Column::auto(), Column::auto(), Column::auto(), Column::auto(), Column::auto(), Column::auto(), Column::remainder()],
            30.0, list.len(), 420.0,
        )
        .header(30.0, |mut h| {
            for t in [
                i18n::t("供应商"),
                i18n::t("模型"),
                i18n::t("密钥"),
                i18n::t("成功"),
                i18n::t("失败"),
                i18n::t("连续失败"),
                i18n::t("冷却"),
                i18n::t("最近成功"),
            ] {
                h.col(|ui| {
                    ui.label(RichText::new(t).size(12.0).strong().color(p.text));
                });
            }
        })
        .body(|body| {
            body.rows(30.0, list.len(), |mut row| {
                let d = &list[row.index()];
                let (t, c) = if stale {
                    (rel_copy("状态未确认", "State unconfirmed"), Tone::Neutral)
                } else if d.in_cooldown() {
                    (i18n::t("冷却中"), Tone::Warning)
                } else if d.consecutive_failures > 0 {
                    (i18n::t("降级"), Tone::Error)
                } else {
                    (i18n::t("正常"), Tone::Success)
                };
                row.col(|ui| {
                    ui.add(Label::new(RichText::new(&d.provider).size(12.5)).truncate());
                });
                row.col(|ui| {
                    ui.add(Label::new(RichText::new(&d.model_id).size(11.5)).truncate());
                });
                row.col(|ui| {
                    ui.add(
                        Label::new(RichText::new(short(&d.key_id, 12)).size(11.0).monospace())
                            .truncate(),
                    );
                });
                row.col(|ui| skin::muted(ui, &fmt_num(d.success_count)));
                row.col(|ui| {
                    ui.label(
                        RichText::new(fmt_num(d.error_count))
                            .size(11.5)
                            .color(if d.error_count > 0 { p.red } else { p.text_muted }),
                    );
                });
                row.col(|ui| skin::muted(ui, &fmt_num(d.consecutive_failures)));
                row.col(|ui| surface::status(ui, t, c));
                row.col(|ui| skin::muted(ui, &ago(d.last_success_at)));
            });
        });
    });
}

// ── 尝试 ─────────────────────────────────────────────────────────────

fn tab_attempts(
    ui: &mut Ui,
    attempts: Option<&Vec<AttemptView>>,
    errors: Option<&Vec<ErrRow>>,
    rui: &mut ReliabilityUi,
) {
    let p = palette_for_ui(ui);
    let all = attempts.map(|v| v.as_slice()).unwrap_or(&[]);
    let q = rui.search.trim().to_lowercase();
    let list: Vec<&AttemptView> = all
        .iter()
        .filter(|a| !rui.only_fail || !a.success)
        .filter(|a| {
            q.is_empty()
                || a.provider.to_lowercase().contains(&q)
                || a.model_id.to_lowercase().contains(&q)
                || a.error_category.to_lowercase().contains(&q)
        })
        .collect();

    ui.horizontal(|ui| {
        ui.add_sized(
            [260.0, 26.0],
            egui::TextEdit::singleline(&mut rui.search).hint_text(i18n::t("筛选供应商 / 模型 / 错误分类…")),
        );
        ui.add_space(6.0);
        let mut only = rui.only_fail;
        if ui.checkbox(&mut only, i18n::t("只看失败")).changed() {
            rui.only_fail = only;
        }
        ui.add_space(6.0);
        if skin::outline_button(ui, i18n::t("清空")).clicked() {
            rui.search.clear();
            rui.only_fail = false;
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let counts = if attempts.is_some() { i18n::tf("{} / {} 条", &[&list.len(), &all.len()]) } else { "— / —".into() };
            skin::muted(ui, &counts);
        });
    });
    ui.add_space(8.0);

    // 错误聚合
    if let Some(errs) = errors {
        if !errs.is_empty() {
            skin::card(ui, |ui| {
                ui.set_width(ui.available_width());
                skin::section_title(ui, i18n::t("错误聚合"), rel_copy("近30天 · 按分类 / 供应商 / 模型分组", "Last 30 days · by category / provider / model"));
                ui.add_space(8.0);
                compact_data_table(ui, "rel_err", &[Column::auto(), Column::auto(), Column::auto(), Column::remainder()], 28.0, errs.len().min(20), 300.0)
                    .header(28.0, |mut h| {
                        for t in [i18n::t("分类"), i18n::t("供应商"), i18n::t("模型"), i18n::t("次数")] {
                            h.col(|ui| {
                                ui.label(RichText::new(t).size(12.0).strong().color(p.text));
                            });
                        }
                    })
                    .body(|body| {
                        body.rows(28.0, errs.len().min(20), |mut row| {
                            let e = &errs[row.index()];
                            row.col(|ui| {
                                ui.scope(|ui| surface::badge(ui, &e.category,
                                    error_category_tone(&e.category))).response.on_hover_text(&e.category);
                            });
                            row.col(|ui| {
                                ui.add(
                                    Label::new(RichText::new(&e.provider).size(11.5)).truncate(),
                                );
                            });
                            row.col(|ui| {
                                ui.add(
                                    Label::new(RichText::new(&e.model_id).size(11.5)).truncate(),
                                );
                            });
                            row.col(|ui| skin::muted(ui, &fmt_num(e.total)));
                        });
                    });
            });
            ui.add_space(14.0);
        } else {
            skin::muted(ui, rel_copy("近30天错误聚合：已知无记录", "30-day error aggregate: no records"));
        }
    } else {
        skin::muted(ui, rel_copy("近30天错误聚合：读取未知", "30-day error aggregate: read unconfirmed"));
    }

    // 尝试记录
    skin::card(ui, |ui| {
        ui.set_width(ui.available_width());
        skin::section_title(ui, i18n::t("尝试记录"), i18n::t("最近 200 条（/admin/metadata/attempts）"));
        ui.add_space(8.0);
        if list.is_empty() {
            skin::muted(ui, if attempts.is_none() { unknown_read() }
                else if all.is_empty() { i18n::t("暂无尝试记录") }
                else { rel_copy("筛选无匹配，清空筛选查看已返回记录", "No matches; clear filters to see returned records") });
            return;
        }
        compact_data_table(
            ui,
            "rel_attempts",
            &[Column::auto(), Column::auto(), Column::auto(), Column::auto(), Column::auto(), Column::auto(), Column::auto(), Column::remainder()],
            30.0, list.len(), 460.0,
        )
        .header(30.0, |mut h| {
            for t in [
                i18n::t("供应商"),
                i18n::t("模型"),
                i18n::t("密钥"),
                i18n::t("结果"),
                i18n::t("回退"),
                i18n::t("状态码"),
                i18n::t("错误分类"),
                i18n::t("时间"),
            ] {
                h.col(|ui| {
                    ui.label(RichText::new(t).size(12.0).strong().color(p.text));
                });
            }
        })
        .body(|body| {
            body.rows(30.0, list.len(), |mut row| {
                let a = list[row.index()];
                let (t, c) = if a.success {
                    (i18n::t("成功"), Tone::Success)
                } else {
                    (i18n::t("失败"), Tone::Error)
                };
                row.col(|ui| {
                    ui.add(Label::new(RichText::new(&a.provider).size(12.5)).truncate());
                });
                row.col(|ui| {
                    ui.add(Label::new(RichText::new(&a.model_id).size(11.5)).truncate());
                });
                row.col(|ui| {
                    ui.add(
                        Label::new(RichText::new(short(&a.key_id, 12)).size(11.0).monospace())
                            .truncate(),
                    );
                });
                row.col(|ui| surface::status(ui, t, c));
                row.col(|ui| {
                    if a.fallback {
                        surface::badge(ui, i18n::t("回退"), Tone::Neutral);
                    } else {
                        skin::muted(ui, "—");
                    }
                });
                row.col(|ui| {
                    ui.label(
                        RichText::new(
                            a.http_status
                                .map(|s| s.to_string())
                                .unwrap_or_else(|| "—".into()),
                        )
                        .size(11.5)
                        .color(p.text_muted),
                    );
                });
                row.col(|ui| {
                    if a.error_category.is_empty() {
                        skin::muted(ui, "—");
                    } else {
                        ui.add(
                            Label::new(RichText::new(&a.error_category).size(11.5)
                                .color(error_category_ink(&a.error_category, p.amber, p.red))).truncate(),
                        ).on_hover_text(&a.error_category);
                    }
                });
                let (_, resp) = row.col(|ui| skin::muted(ui, &ago(Some(a.created_at))));
                if !a.error_message.is_empty() {
                    resp.on_hover_text(&a.error_message);
                }
            });
        });
    });
}

/// 页内错误提示（供其他页面复用）
#[allow(dead_code)]
pub fn err_banner(ui: &mut Ui, e: &str) {
    let p = palette_for_ui(ui);
    Frame::new()
        .fill(p.secondary)
        .stroke(Stroke::new(1.0_f32, p.red))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(12, 6))
        .show(ui, |ui| {
            ui.label(RichText::new(i18n::tf("加载失败：{}", &[&e])).small().color(p.red));
        });
}

// 让 `Sense` 的导入不报未使用（供 hover 交互使用）
#[allow(dead_code)]
fn _sense() -> Sense {
    Sense::hover()
}

#[cfg(test)]
mod compact_reliability_tests {
    use super::*;
    use crate::dashboard_page::compact_layout_test_support as layout;
    use egui::{Pos2, Rect};

    fn exact_text_count(shapes: &[egui::epaint::ClippedShape], label: &str) -> usize {
        fn count(shape: &egui::Shape, label: &str) -> usize {
            match shape {
                egui::Shape::Text(t) if t.galley.text() == label => 1,
                egui::Shape::Vec(children) => children.iter().map(|s| count(s, label)).sum(),
                _ => 0,
            }
        }
        shapes.iter().map(|s| count(&s.shape, label)).sum()
    }

    fn fixture(count:usize) -> AnalysisView {
        AnalysisView {
            total_attempts:1_303_000_000, successful_attempts:1_302_000_000,
            failed_attempts:1_000_000, fallback_attempts:1_000,
            top_error_categories:(0..count).map(|i|(format!("err-{i:02}"),i as u64+1)).collect(),
            recommendations:(0..count).map(|i|format!("repair-{i:02}")).collect(),
            hot_deployments:vec![crate::gateway::HotDep {
                deployment:"fixture-dep".into(),provider:"fixture-p".into(),
                model_id:"fixture-m".into(), attempts:9,failures:2,..Default::default()
            }],
        }
    }

    #[test]
    fn reliability_unknown_and_confirmed_empty_are_distinct_in_native_widgets() {
        use crate::widgets::surface_paint_test_support as paint;
        for dark in [false, true] {
            for width in [1600.0, 900.0] {
                let ctx = paint::context(dark);
                let snap = Snapshot::default();
                let empty_deployments = Vec::new();
                let empty_attempts = Vec::new();
                for tab in [2usize, 3usize] {
                    let mut rui = ReliabilityUi { tab, ..Default::default() };
                    let mut render = |known: bool| ctx.run_ui(egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(width, 1000.0))),
                        ..Default::default()
                    }, |ui| {
                        let _ = show(ui, &snap, None, None, known.then_some(&empty_deployments),
                            known.then_some(&empty_attempts), None, false, &mut rui);
                    });
                    let _ = render(false);
                    layout::text(&render(false).shapes, unknown_read());
                    let _ = render(true);
                    let known = render(true);
                    layout::text(&known.shapes, if tab == 2 { i18n::t("暂无部署记录") } else { i18n::t("暂无尝试记录") });
                }
            }
        }
    }

    #[test]
    fn fallback_rate_distinguishes_zero_no_denominator_inconsistent_and_tiny_values() {
        assert_eq!(fallback_rate_text(10, 0).as_deref(), Some("0.0%"));
        assert_eq!(fallback_rate_text(0, 0), None);
        assert_eq!(fallback_rate_text(0, 1), None);
        assert_eq!(fallback_rate_text(10, 11), None);
        assert_eq!(fallback_rate_text(1_303_000_000, 1_000).as_deref(), Some("<0.01%"));
        assert_eq!(fallback_rate_text(u64::MAX, 1).as_deref(), Some("<0.01%"));
        assert_eq!(fallback_rate_text(10_000, 1).as_deref(), Some("0.01%"));
        assert_eq!(fallback_rate_text(10_000, 8).as_deref(), Some("0.08%"));
        assert_eq!(fallback_rate_text(10, 5).as_deref(), Some("50.0%"));
    }

    #[test]
    fn actual_reliability_surface_keeps_rate_ink_and_reported_failure_categories_distinct() {
        use crate::widgets::surface_paint_test_support as paint;
        for dark in [false, true] {
            let ctx = paint::context(dark);
            let p = graphite::palette(&ctx);
            let snap = Snapshot::default();
            for (total, fallback, label, ink) in [
                (10, 0, "0.0%", p.text),
                (0, 0, "—", p.text_muted),
                (10_000, 8, "0.08%", p.amber),
                (1_303_000_000, 1_000, "<0.01%", p.amber),
            ] {
                let mut a = fixture(1);
                a.total_attempts = total;
                a.successful_attempts = total;
                a.failed_attempts = 0;
                a.fallback_attempts = fallback;
                a.hot_deployments[0].last_error_category = "fixture-rate-check".into();
                let mut rui = ReliabilityUi::default();
                let render = |rui: &mut ReliabilityUi| ctx.run_ui(egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1600.0, 1400.0))),
                    ..Default::default()
                }, |ui| {
                    let _ = show(ui, &snap, Some(&a), None, None, None, None, false, rui);
                });
                let _ = render(&mut rui);
                let frame = render(&mut rui);
                paint::assert_ink(&frame.shapes, label, ink);
                // Offline cumulative status is independent of the attempt analysis:
                // both missing gateway counters must also use neutral ink.
                paint::assert_ink(&frame.shapes, "—", p.text_muted);
                assert_eq!(exact_text_count(&frame.shapes, "—"), if total == 0 { 3 } else { 2 });
            }
            let attempts = ["rate_limited", "transport_error", "unknown_fixture"].into_iter()
                .enumerate().map(|(i, category)| AttemptView {
                    id: i as u64, provider: "fixture-p".into(),
                    model_id: format!("fixture-m-{i}"), key_id: "test-key".into(),
                    success: false, fallback: false, error_category: category.into(),
                    created_at: 1, ..Default::default()
                }).collect::<Vec<_>>();
            let errors = attempts.iter().map(|a| ErrRow {
                category: a.error_category.clone(), provider: a.provider.clone(),
                model_id: a.model_id.clone(), total: 1,
            }).collect::<Vec<_>>();
            let mut rui = ReliabilityUi { tab: 3, ..Default::default() };
            let render = |rui: &mut ReliabilityUi| ctx.run_ui(egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1600.0, 1400.0))),
                ..Default::default()
            }, |ui| {
                let _ = show(ui, &snap, None, None, None, Some(&attempts), Some(&errors), false, rui);
            });
            let _ = render(&mut rui);
            let frame = render(&mut rui);
            paint::assert_ink(&frame.shapes, "rate_limited", p.amber);
            paint::assert_ink(&frame.shapes, "transport_error", p.red);
            paint::assert_ink(&frame.shapes, "unknown_fixture", p.red);
            paint::assert_ink(&frame.shapes, i18n::t("失败"), p.red);
        }
    }

    #[test]
    fn reliability_sparse_cards_and_dense_lists_share_adaptive_content_height() {
        for dark in [false,true] {
            for width in [1600.0,900.0,700.0] {
                let snap=Snapshot {ok:true,total_requests:77,total_errors:9,..Default::default()};
                let ctx=egui::Context::default();
                crate::theme::apply_light(&ctx);
                crate::theme::set_graphite(&ctx,dark);
                let mut rui=ReliabilityUi::default();
                let a=fixture(1);
                let sparse=ctx.run_ui(egui::RawInput {
                    screen_rect:Some(Rect::from_min_size(Pos2::ZERO,Vec2::new(width,1400.0))),
                    ..Default::default()
                },|ui| {
                    crate::theme::graphite::scope(ui,|ui| {
                        assert!(matches!(show(ui,&snap,Some(&a),None,None,None,None,false,&mut rui), ReliabilityAction::None));
                    });
                });
                let errors=layout::text(&sparse.shapes,i18n::t("错误分类"));
                let repair=layout::text(&sparse.shapes,i18n::t("修复建议"));
                let cumulative=layout::text(&sparse.shapes,i18n::t("网关累计"));
                let hot=layout::text(&sparse.shapes,i18n::t("热点部署"));
                assert!(hot.top()-errors.top()<420.0,"sparse reliability cards still reserve dense height: {hot:?} {errors:?}");
                assert!(cumulative.top()-repair.top()<145.0,"sparse recommendation viewport did not shrink");
                if width>=900.0 {
                    assert!(repair.left()>errors.right() && (repair.top()-errors.top()).abs()<8.0);
                } else {
                    assert!(repair.top()>errors.bottom());
                }
                layout::text(&sparse.shapes,"1,303,000,000");
                layout::text(&sparse.shapes,"err-00");
                layout::text(&sparse.shapes,"repair-00");
                layout::text(&sparse.shapes,"fixture-dep");

                // Dense first and last rows are reached using one synchronous
                // native wheel gesture, not guessed scroll offsets. The other
                // lane and its fixed title stay independently positioned.
                let dense=fixture(30);
                let mut render=|events| ctx.run_ui(egui::RawInput {
                    screen_rect:Some(Rect::from_min_size(Pos2::ZERO,Vec2::new(width,1400.0))),
                    events,..Default::default()
                },|ui| {
                    crate::theme::graphite::scope(ui,|ui| {
                        assert!(matches!(show(ui,&snap,Some(&dense),None,None,None,None,false,&mut rui), ReliabilityAction::None));
                    });
                });
                // Separate stable frames allow the scroll area to learn its
                // dense content bounds before native pointer events.
                render(Vec::new());
                let first=render(Vec::new());
                let start=layout::text(&first.shapes,"repair-00");
                let before_err=layout::text(&first.shapes,"err-00");
                let before_header=layout::text(&first.shapes,i18n::t("修复建议"));
                let before_cumulative=layout::text(&first.shapes,i18n::t("网关累计"));
                let wheel=|phase,delta|egui::Event::MouseWheel {unit:egui::MouseWheelUnit::Point,
                    delta,phase,modifiers:egui::Modifiers::NONE};
                render(vec![egui::Event::PointerMoved(start.center()),
                    wheel(egui::TouchPhase::Start,Vec2::ZERO),wheel(egui::TouchPhase::Move,Vec2::new(0.0,-2000.0))]);
                render(vec![wheel(egui::TouchPhase::End,Vec2::ZERO)]);
                let after=render(Vec::new());
                layout::text(&after.shapes,"repair-29");
                let after_err=layout::text(&after.shapes,"err-00");
                let after_header=layout::text(&after.shapes,i18n::t("修复建议"));
                let after_cumulative=layout::text(&after.shapes,i18n::t("网关累计"));
                assert!((before_err.top()-after_err.top()).abs()<=2.0,"recommendation scroll moved other list");
                assert!((before_header.top()-after_header.top()).abs()<=2.0,"recommendation heading moved");
                assert!((before_cumulative.top()-after_cumulative.top()).abs()<=2.0,"recommendation scroll moved fixed cumulative section");
            }
        }
    }
    #[test]
    fn reliability_actual_surface_theme_keeps_metrics_errors_unknown_and_dense_rows() {
        use crate::widgets::surface_paint_test_support as paint;
        fn contrast(a: Color32, b: Color32) -> f64 {
            let l = |c: Color32| {
                let lin = |v: u8| {
                    let x = f64::from(v) / 255.0;
                    if x <= 0.04045 { x / 12.92 } else { ((x + 0.055) / 1.055).powf(2.4) }
                };
                0.2126*lin(c.r()) + 0.7152*lin(c.g()) + 0.0722*lin(c.b())
            };
            (l(a).max(l(b)) + 0.05) / (l(a).min(l(b)) + 0.05)
        }
        fn exact_text_count(shapes: &[egui::epaint::ClippedShape], text: &str) -> usize {
            fn count(shape: &egui::Shape, text: &str) -> usize {
                match shape {
                    egui::Shape::Text(t) if t.galley.text() == text => 1,
                    egui::Shape::Vec(children) => children.iter().map(|s| count(s, text)).sum(),
                    _ => 0,
                }
            }
            shapes.iter().map(|s| count(&s.shape, text)).sum()
        }
        // Virtualized table bodies may paint one vertically clipped overscan
        // row. Do not treat that as a missing action, but never accept a
        // horizontally clipped label on a fully visible row.
        struct Painted {
            bounds: Rect,
            clip: Rect,
            inks: Vec<Color32>,
            elided: bool,
        }
        fn labels(shapes: &[egui::epaint::ClippedShape], label: &str) -> Vec<Painted> {
            fn visit(shape: &egui::Shape, clip: Rect, label: &str, out: &mut Vec<Painted>) {
                match shape {
                    egui::Shape::Text(t) if t.galley.text() == label => {
                        let inks = t.galley.job.sections.iter().map(|section| {
                            t.override_text_color.unwrap_or_else(|| {
                                if section.format.color == Color32::PLACEHOLDER { t.fallback_color }
                                else { section.format.color }
                            })
                        }).collect();
                        out.push(Painted { bounds: t.galley.rect.translate(t.pos.to_vec2()),
                            clip, inks, elided: t.galley.elided });
                    }
                    egui::Shape::Vec(children) => for child in children { visit(child, clip, label, out); },
                    _ => {}
                }
            }
            let mut out = Vec::new();
            for shape in shapes { visit(&shape.shape, shape.clip_rect, label, &mut out); }
            out
        }
        fn whole_y(p: &Painted) -> bool {
            p.bounds.top() >= p.clip.top() - 1.0 && p.bounds.bottom() <= p.clip.bottom() + 1.0
        }
        fn assert_complete(p: &Painted, label: &str) {
            assert!(!p.elided, "elided actionable or status label: {label}");
            assert!(p.clip.expand(1.0).contains_rect(p.bounds),
                "clipped visible row label {label}: {:?} vs {:?}", p.bounds, p.clip);
        }
        fn assert_ink(p: &Painted, ink: Color32, label: &str) {
            assert!(!p.inks.is_empty(), "no glyph ink: {label}");
            assert!(p.inks.iter().all(|c| *c == ink), "ink mismatch: {label}");
        }
        fn assert_virtualized_ink(shapes: &[egui::epaint::ClippedShape], label: &str, ink: Color32) {
            let mut visible = 0;
            for p in labels(shapes, label) {
                assert_ink(&p, ink, label);
                if whole_y(&p) {
                    assert_complete(&p, label);
                    visible += 1;
                }
            }
            assert!(visible > 0, "no fully visible row label: {label}");
        }
        // Both controls have to be complete and hit-testable on the SAME
        // visible target row, not merely somewhere else in the table.
        fn circuit_buttons(shapes: &[egui::epaint::ClippedShape], key: &str, ink: Color32)
            -> (Pos2, Pos2, Pos2) {
            let key_labels = labels(shapes, key);
            let row = key_labels.iter().find(|p| whole_y(p)).unwrap_or_else(|| panic!("target row not fully visible: {key}"));
            assert_complete(row, key);
            let y = row.bounds.center().y;
            let button = |label: &str| {
                let candidates = labels(shapes, label);
                let mut matching = candidates.iter().filter(|p| (p.bounds.center().y - y).abs() <= 8.0);
                let p = matching.next().unwrap_or_else(|| panic!("missing {key} action {label}"));
                assert!(matching.next().is_none(), "duplicate {key} action {label}");
                assert_complete(p, label);
                assert_ink(p, ink, label);
                p.bounds.center()
            };
            let reset = button(i18n::t("重置"));
            let force = button(i18n::t("强制打开"));
            assert!(force.x > reset.x, "circuit actions overlap or reorder");
            (row.bounds.center(), reset, force)
        }
        for dark in [false, true] {
            for width in [1600.0, 900.0] {
                let ctx = paint::context(dark);
                let p = graphite::palette(&ctx);
                for ink in [p.text, p.text_muted, p.red, p.green, p.amber] {
                    assert!(contrast(ink, p.card) >= 4.5, "card ink lacks contrast: {ink:?}, dark={dark}");
                }
                assert!(contrast(p.red, p.secondary) >= 4.5, "error badge ink lacks contrast");
                assert!(contrast(p.on_accent, p.primary) >= 4.5, "primary action ink lacks contrast");
                let snap = Snapshot {ok:true,total_requests:77,total_errors:9,..Default::default()};
                for n in [1usize, 30] {
                    let mut a = fixture(n);
                    a.hot_deployments[0].last_error_category = "fixture-hot-error".into();
                    let circuits = (0..n).map(|i| CircuitView {
                        key: format!("c-{i:02}"), state: if i == 0 {"fixture-unknown".into()} else {"open".into()},
                        failure_count: i as u64 + 2,
                    }).collect::<Vec<_>>();
                    let deployments = (0..n).map(|i| DeploymentView {
                        provider: format!("p-{i:02}"), model_id: format!("m-{i:02}"),
                        key_id: "test-key".into(), success_count: 19, error_count: 2, consecutive_failures: 1,
                        ..Default::default()
                    }).collect::<Vec<_>>();
                    let attempts = (0..n).map(|i| AttemptView {
                        id: i as u64, provider: format!("a-{i:02}"), model_id: format!("m-{i:02}"),
                        key_id: "test-key".into(), success: false, fallback: true, http_status: None,
                        error_category: format!("attempt-error-{i:02}"), created_at: 1, ..Default::default()
                    }).collect::<Vec<_>>();
                    let errors = vec![ErrRow {category:"fixture-aggregate-error".into(),
                        provider:"p".into(),model_id:"m".into(),total:7}];
                    for tab in 0..4 {
                        let mut rui = ReliabilityUi {tab,circuit_writable:true,..Default::default()};
                        let render = |rui: &mut ReliabilityUi, events: Vec<egui::Event>| {
                            let mut outcome = ReliabilityAction::None;
                            let frame = ctx.run_ui(egui::RawInput {
                                screen_rect:Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(width,1400.0))),
                                events, ..Default::default()
                            }, |ui| {
                                // Public entry installs its theme and restores host style.
                                let was_dark = graphite::is_graphite_ui(ui);
                                let emitted = show(ui,&snap,Some(&a),Some(&circuits),Some(&deployments),
                                    Some(&attempts),Some(&errors),false,rui);
                                // egui can discard a sizing pass and run the same frame
                                // again, with the pointer event already consumed. Do not
                                // let a later no-op overwrite a genuine earlier intent.
                                if !matches!(&emitted, ReliabilityAction::None) {
                                    assert!(matches!(&outcome, ReliabilityAction::None), "duplicate action in one frame");
                                    outcome = emitted;
                                }
                                assert_eq!(graphite::is_graphite_ui(ui),was_dark);
                            });
                            (frame, outcome)
                        };
                        let (_, warm) = render(&mut rui, Vec::new());
                        assert!(matches!(warm, ReliabilityAction::None));
                        let (frame, outcome) = render(&mut rui, Vec::new());
                        assert!(matches!(outcome, ReliabilityAction::None));
                        paint::assert_fill(&frame.shapes,p.bg);
                        paint::assert_fill(&frame.shapes,p.card);
                        paint::assert_ink(&frame.shapes,i18n::t("可靠性"),p.text);
                        paint::assert_ink(&frame.shapes,i18n::t("刷新"),p.on_accent);
                        match tab {
                            0 => {
                                for (label, ink) in [("1,303,000,000",p.text),("1,302,000,000",p.green),
                                    ("1,000,000",p.red),("repair-00",p.text),("fixture-hot-error",p.red)] {
                                    paint::assert_ink(&frame.shapes,label,ink);
                                }
                            }
                            1 => {
                                paint::assert_ink(&frame.shapes,"fixture-unknown",p.text_muted);
                                paint::assert_ink(&frame.shapes,i18n::t("全部重置"),p.text);
                                let (start, _, _) = circuit_buttons(&frame.shapes, "c-00", p.text);
                                // Check every completely visible body row, not just
                                // the first match. A fully visible key must never have
                                // a horizontally hidden Reset or ForceOpen action.
                                let mut complete_rows = 0;
                                for c in &circuits {
                                    if labels(&frame.shapes, &c.key).iter().any(|r|
                                        r.bounds.center().y - 15.0 >= r.clip.top() - 1.0
                                        && r.bounds.center().y + 15.0 <= r.clip.bottom() + 1.0) {
                                        circuit_buttons(&frame.shapes, &c.key, p.text);
                                        complete_rows += 1;
                                    }
                                }
                                assert!(complete_rows >= if n == 1 { 1 } else { 3 });
                                if n == 30 {
                                    let wheel = |phase, delta| egui::Event::MouseWheel {
                                        unit: egui::MouseWheelUnit::Point, delta, phase,
                                        modifiers: egui::Modifiers::NONE,
                                    };
                                    let (_, a) = render(&mut rui, vec![egui::Event::PointerMoved(start),
                                        wheel(egui::TouchPhase::Start, Vec2::ZERO),
                                        wheel(egui::TouchPhase::Move, Vec2::new(0.0, -2000.0))]);
                                    assert!(matches!(a, ReliabilityAction::None));
                                    let (_, a) = render(&mut rui, vec![wheel(egui::TouchPhase::End, Vec2::ZERO)]);
                                    assert!(matches!(a, ReliabilityAction::None));
                                    // Scroll animation and virtualized hit-test data have
                                    // to settle before a native pointer press. Idle frames
                                    // cannot emit an action, and the last row must remain
                                    // actually painted and fully available.
                                    for _ in 0..12 {
                                        let (_, a) = render(&mut rui, Vec::new());
                                        assert!(matches!(a, ReliabilityAction::None));
                                    }
                                    let pointer = |pos, pressed| egui::Event::PointerButton {
                                        pos, button: egui::PointerButton::Primary,
                                        pressed, modifiers: egui::Modifiers::NONE,
                                    };
                                    let click_last = |rui: &mut ReliabilityUi, force_open: bool| {
                                        let (tail, a) = render(rui, Vec::new());
                                        assert!(matches!(a, ReliabilityAction::None));
                                        let position = |shapes: &[egui::epaint::ClippedShape]| {
                                            let (_, reset, force) = circuit_buttons(shapes, "c-29", p.text);
                                            if force_open { force } else { reset }
                                        };
                                        let mut pos = position(&tail.shapes);
                                        let mut stable = false;
                                        for _ in 0..6 {
                                            // Separate hover from the press so previous
                                            // pass hit testing sees the current position.
                                            let (hover, a) = render(rui, vec![egui::Event::PointerMoved(pos)]);
                                            assert!(matches!(a, ReliabilityAction::None));
                                            let updated = position(&hover.shapes);
                                            if (updated - pos).length() <= 0.5 {
                                                stable = true;
                                                break;
                                            }
                                            pos = updated;
                                        }
                                        assert!(stable, "last circuit row did not settle after scrolling");
                                        let (hover, a) = render(rui, Vec::new());
                                        assert!(matches!(a, ReliabilityAction::None));
                                        assert!((position(&hover.shapes) - pos).length() <= 0.5,
                                            "last circuit action moved before pointer press");
                                        // Positive hit-test evidence: a visible text
                                        // rectangle is not by itself a working button.
                                        let hovered = ctx.interaction_snapshot(|snapshot|
                                            snapshot.hovered.iter().copied().collect::<Vec<_>>());
                                        let hit = hovered.into_iter().filter_map(|id| ctx.read_response(id))
                                            .filter(|r| r.enabled() && r.sense.senses_click()
                                                && r.interact_rect.contains(pos) && r.rect.height() <= 42.0)
                                            .min_by(|a, b| (a.rect.width() * a.rect.height())
                                                .total_cmp(&(b.rect.width() * b.rect.height())))
                                            .unwrap_or_else(|| panic!("last row action has no enabled interactive hit: force={force_open}, pos={pos:?}"));
                                        let (_, a) = render(rui, vec![pointer(pos, true)]);
                                        assert!(matches!(a, ReliabilityAction::None));
                                        assert!(ctx.read_response(hit.id).is_some_and(|r| r.is_pointer_button_down_on()),
                                            "last row action did not capture pointer press: force={force_open}, id={:?}, pos={pos:?}", hit.id);
                                        let (_, a) = render(rui, vec![pointer(pos, false)]);
                                        let actual_click = ctx.interaction_snapshot(|snapshot| snapshot.clicked);
                                        match (force_open, a) {
                                            (true, ReliabilityAction::Cb(CbAction::ForceOpen(key)))
                                                | (false, ReliabilityAction::Cb(CbAction::Reset(key))) =>
                                                assert_eq!(key, "c-29", "clicked wrong circuit row"),
                                            (_, ReliabilityAction::Cb(other)) =>
                                                panic!("unexpected circuit action from pointer release: {other:?}, force={force_open}"),
                                            _ => panic!("no circuit intent from pointer release: force={force_open}, hovered={:?}, clicked={actual_click:?}", hit.id),
                                        }
                                    };
                                    // No backend is invoked; the test observes the exact
                                    // returned UI intents, once for each real action.
                                    click_last(&mut rui, true);
                                    click_last(&mut rui, false);
                                }
                            }
                            2 => assert_virtualized_ink(&frame.shapes,i18n::t("降级"),p.red),
                            _ => {
                                paint::assert_ink(&frame.shapes,"fixture-aggregate-error",p.red);
                                paint::assert_ink(&frame.shapes,"attempt-error-00",p.red);
                                assert_virtualized_ink(&frame.shapes,i18n::t("失败"),p.red);
                                // The same label has two distinct semantic primitives.
                                // Locate the column header by its unique neighboring
                                // HTTP-status header, then assert the visible row badges.
                                let status_header = layout::text(&frame.shapes, i18n::t("状态码"));
                                let mut headers = 0;
                                let mut badges = 0;
                                for item in labels(&frame.shapes, i18n::t("回退")) {
                                    let rect = item.bounds;
                                    if (rect.center().y - status_header.center().y).abs() <= 2.0 {
                                        assert_complete(&item, i18n::t("回退"));
                                        assert_ink(&item, p.text, i18n::t("回退"));
                                        headers += 1;
                                    } else {
                                        assert!(rect.top() >= status_header.bottom(), "fallback badge above its header");
                                        assert_ink(&item, p.text_muted, i18n::t("回退"));
                                        if whole_y(&item) {
                                            assert_complete(&item, i18n::t("回退"));
                                            badges += 1;
                                        }
                                    }
                                }
                                assert_eq!(headers, 1, "missing or duplicate fallback column header");
                                assert!(badges > 0, "no fully visible actual fallback badge");
                                // A missing HTTP status is an em dash, never zero.
                                assert_virtualized_ink(&frame.shapes,"—",p.text_muted);
                            }
                        }
                    }
                }
                let mut rui = ReliabilityUi::default();
                let missing = ctx.run_ui(egui::RawInput {
                    screen_rect:Some(Rect::from_min_size(Pos2::ZERO,Vec2::new(width,1400.0))),
                    ..Default::default()
                }, |ui| {
                    assert!(matches!(show(ui,&snap,None,None,None,None,None,false,&mut rui),ReliabilityAction::None));
                });
                assert_eq!(exact_text_count(&missing.shapes,"—"),4, "unknown analysis metrics changed to a number");
                paint::assert_ink(&missing.shapes,"—",p.text_muted);
                assert_eq!(exact_text_count(&missing.shapes,"0.0%"),0,"unknown analysis fabricated a zero rate");
            }
        }
    }

}
