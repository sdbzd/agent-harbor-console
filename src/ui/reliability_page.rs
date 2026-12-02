//! 可靠性：尝试分析 / 熔断器 / 部署状态 / 尝试记录
//! 数据源：/admin/metadata/attempts/analyze、/admin/circuit-breakers、/admin/metadata/deployments、/admin/metadata/attempts

use crate::kernel::i18n;
use crate::gateway::{AnalysisView, AttemptView, CircuitView, DeploymentView, ErrRow, Snapshot};
use crate::theme::*;
use crate::widgets::*;
use egui::{
    Align, Color32, CornerRadius, Frame, Label, Layout, Margin, RichText, Sense, Stroke, Ui, Vec2,
};
use egui_extras::Column;

#[derive(Default)]
pub struct ReliabilityUi {
    pub tab: usize, // 0 分析 1 熔断 2 部署 3 尝试
    pub only_fail: bool,
    pub search: String,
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
fn small_btn(ui: &mut Ui, text: &str) -> egui::Response {
    compact(ui, |ui| {
        ui.add(
            egui::Button::new(RichText::new(text).size(11.0).color(TEXT_MUTED))
                .fill(Color32::TRANSPARENT)
                .stroke(Stroke::new(1.0_f32, BORDER))
                .corner_radius(CornerRadius::same(4)),
        )
    })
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
    let mut refresh = false;
    let mut cb: Option<CbAction> = None;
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
                i18n::t("可靠性"),
                i18n::t("回退链、熔断器与上游错误分析"),
                |ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(i18n::t("刷新")).size(12.5).color(Color32::WHITE),
                            )
                            .fill(PRIMARY)
                            .corner_radius(CornerRadius::same(6)),
                        )
                        .clicked()
                    {
                        refresh = true;
                    }
                    if loading {
                        ui.label(RichText::new(i18n::t("加载中…")).small().color(TEXT_MUTED));
                    }
                },
            );
            ui.add_space(10.0);
            rui.tab = segmented(ui, &[i18n::t("分析"), i18n::t("熔断器"), i18n::t("部署状态"), i18n::t("尝试记录")], rui.tab);
            ui.add_space(10.0);

            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .scroll_bar_visibility(
                    egui::containers::scroll_area::ScrollBarVisibility::AlwaysVisible,
                )
                .show(ui, |ui| match rui.tab {
                    0 => tab_analysis(ui, snap, analysis),
                    1 => tab_circuits(ui, circuits, &mut cb),
                    2 => tab_deployments(ui, deployments),
                    _ => tab_attempts(ui, attempts, errors, rui),
                });
        });
    match cb {
        Some(a) => ReliabilityAction::Cb(a),
        None if refresh => ReliabilityAction::Refresh,
        None => ReliabilityAction::None,
    }
}

// ── 分析 ─────────────────────────────────────────────────────────────

fn tab_analysis(ui: &mut Ui, snap: &Snapshot, a: Option<&AnalysisView>) {
    let cols = if ui.available_width() >= 720.0 { 4.0 } else { 2.0 };
    let w = ((ui.available_width() - 12.0 * (cols - 1.0)) / cols).max(120.0);
    // 行内间距归零：卡片间距由 add_space 精确控制，避免 item_spacing 叠加
    ui.spacing_mut().item_spacing.x = 0.0;
    ui.horizontal_wrapped(|ui| match a {
        Some(a) => {
            stat_card(ui, w, i18n::t("总尝试"), &fmt_num(a.total_attempts), i18n::t("次"), TEXT);
            ui.add_space(12.0);
            stat_card(ui, w, i18n::t("成功"), &fmt_num(a.successful_attempts), i18n::t("次"), GREEN);
            ui.add_space(12.0);
            stat_card(
                ui,
                w,
                i18n::t("失败"),
                &fmt_num(a.failed_attempts),
                i18n::t("次"),
                if a.failed_attempts > 0 {
                    RED
                } else {
                    TEXT_MUTED
                },
            );
            ui.add_space(12.0);
            stat_card(
                ui,
                w,
                i18n::t("回退率"),
                &format!(
                    "{:.1}%",
                    if a.total_attempts > 0 {
                        a.fallback_attempts as f64 / a.total_attempts as f64 * 100.0
                    } else {
                        0.0
                    }
                ),
                &i18n::tf("{} 次回退", &[&a.fallback_attempts]),
                AMBER,
            );
        }
        None => {
            stat_card(ui, w, i18n::t("总尝试"), "—", "", TEXT_MUTED);
            ui.add_space(12.0);
            stat_card(ui, w, i18n::t("成功"), "—", "", TEXT_MUTED);
            ui.add_space(12.0);
            stat_card(ui, w, i18n::t("失败"), "—", "", TEXT_MUTED);
            ui.add_space(12.0);
            stat_card(ui, w, i18n::t("回退率"), "—", "", TEXT_MUTED);
        }
    });
    ui.add_space(14.0);

    ui.horizontal_top(|ui| {
        let left_w = (ui.available_width() * 0.60).max(320.0);
        ui.allocate_ui_with_layout(
            Vec2::new(left_w, 300.0),
            Layout::top_down(Align::Min),
            |ui| {
                card(ui, |ui| {
                    ui.set_width(left_w - 30.0);
                    section_title(ui, i18n::t("错误分类"), i18n::t("按上游返回归类"));
                    ui.add_space(8.0);
                    match a {
                        Some(a) if !a.top_error_categories.is_empty() => {
                            let max = a
                                .top_error_categories
                                .iter()
                                .map(|(_, n)| *n)
                                .max()
                                .unwrap_or(0) as f32;
                            for (k, n) in &a.top_error_categories {
                                hbar(ui, k, *n as f32, max, RED);
                            }
                        }
                        _ => {
                            muted(ui, i18n::t("暂无错误记录"));
                        }
                    }
                });
            },
        );
        ui.add_space(12.0);
        ui.allocate_ui_with_layout(
            Vec2::new(ui.available_width(), 300.0),
            Layout::top_down(Align::Min),
            |ui| {
                card(ui, |ui| {
                    ui.set_width(ui.available_width());
                    section_title(ui, i18n::t("修复建议"), i18n::t("网关自动生成"));
                    ui.add_space(8.0);
                    match a {
                        Some(a) if !a.recommendations.is_empty() => {
                            for r in &a.recommendations {
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new("•").small().color(AMBER));
                                    ui.add(Label::new(RichText::new(r).small().color(TEXT)).wrap());
                                });
                            }
                        }
                        _ => {
                            muted(ui, i18n::t("暂无建议"));
                        }
                    }
                    ui.add_space(10.0);
                    divider(ui);
                    ui.add_space(8.0);
                    section_title(ui, i18n::t("网关累计"), i18n::t("来自 /admin/status"));
                    ui.add_space(4.0);
                    kv(ui, i18n::t("总请求"), &fmt_num(snap.total_requests));
                    kv(ui, i18n::t("总错误"), &fmt_num(snap.total_errors));
                });
            },
        );
    });
    ui.add_space(14.0);

    // ── 热点部署 ──
    card(ui, |ui| {
        ui.set_width(ui.available_width());
        section_title(ui, i18n::t("热点部署"), i18n::t("失败次数最多的 部署 / 模型 / 密钥"));
        ui.add_space(8.0);
        let hot = a.map(|x| x.hot_deployments.clone()).unwrap_or_default();
        if hot.is_empty() {
            muted(ui, i18n::t("暂无热点部署"));
            return;
        }
        data_table(
            ui,
            "rel_hot",
            &[Column::auto(), Column::auto(), Column::auto(), Column::auto(), Column::auto(), Column::remainder()],
            420.0,
        )
        .header(30.0, |mut h| {
            for t in [i18n::t("部署"), i18n::t("供应商"), i18n::t("模型"), i18n::t("尝试"), i18n::t("失败"), i18n::t("错误分类")] {
                h.col(|ui| {
                    ui.label(RichText::new(t).size(11.5).color(TEXT_MUTED));
                });
            }
        })
        .body(|body| {
            body.rows(30.0, hot.len(), |mut row| {
                let h = &hot[row.index()];
                row.col(|ui| {
                    ui.add(Label::new(RichText::new(&h.deployment).size(12.0)).truncate());
                });
                row.col(|ui| {
                    ui.add(Label::new(RichText::new(&h.provider).size(11.5)).truncate());
                });
                row.col(|ui| {
                    ui.add(Label::new(RichText::new(&h.model_id).size(11.5)).truncate());
                });
                row.col(|ui| muted(ui, &fmt_num(h.attempts)));
                row.col(|ui| {
                    ui.label(
                        RichText::new(fmt_num(h.failures))
                            .size(11.5)
                            .color(if h.failures > 0 { RED } else { TEXT_MUTED }),
                    );
                });
                row.col(|ui| {
                    if h.last_error_category.is_empty() {
                        muted(ui, "—");
                    } else {
                        badge_color(
                            ui,
                            &h.last_error_category,
                            Color32::from_rgb(0xFD, 0xF0, 0xEE),
                            RED,
                        );
                    }
                });
            });
        });
    });
}

// ── 熔断器 ───────────────────────────────────────────────────────────

fn tab_circuits(ui: &mut Ui, circuits: Option<&Vec<CircuitView>>, act: &mut Option<CbAction>) {
    let list = circuits.map(|v| v.as_slice()).unwrap_or(&[]);
    let open = list.iter().filter(|c| c.state == "open").count();
    let half = list.iter().filter(|c| c.state == "half_open").count();
    let w = ((ui.available_width() - 36.0) / 4.0).max(120.0);
    // 行内间距归零：卡片间距由 add_space 精确控制，避免 item_spacing 叠加
    ui.spacing_mut().item_spacing.x = 0.0;
    ui.horizontal(|ui| {
        stat_card(ui, w, i18n::t("熔断器"), &fmt_num(list.len() as u64), i18n::t("个"), TEXT);
        ui.add_space(12.0);
        stat_card(
            ui,
            w,
            i18n::t("已打开"),
            &fmt_num(open as u64),
            i18n::t("个"),
            if open > 0 { RED } else { TEXT_MUTED },
        );
        ui.add_space(12.0);
        stat_card(
            ui,
            w,
            i18n::t("半开"),
            &fmt_num(half as u64),
            i18n::t("个"),
            if half > 0 { AMBER } else { TEXT_MUTED },
        );
        ui.add_space(12.0);
        stat_card(
            ui,
            w,
            i18n::t("已关闭"),
            &fmt_num(list.len().saturating_sub(open + half) as u64),
            i18n::t("个"),
            GREEN,
        );
    });
    ui.add_space(14.0);

    card(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            section_title(ui, i18n::t("熔断器状态"), i18n::t("来源 /admin/circuit-breakers"));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if !list.is_empty() && small_btn(ui, i18n::t("全部重置")).clicked() {
                    *act = Some(CbAction::ResetAll);
                }
            });
        });
        ui.add_space(8.0);
        if list.is_empty() {
            muted(ui, i18n::t("当前没有熔断器（或全部处于关闭状态）"));
            return;
        }
        data_table(ui, "rel_cb", &[Column::auto(), Column::auto(), Column::auto(), Column::auto(), Column::remainder()], 420.0)
            .header(30.0, |mut h| {
                for t in [i18n::t("键"), i18n::t("状态"), i18n::t("失败次数"), i18n::t("说明"), i18n::t("操作")] {
                    h.col(|ui| {
                        ui.label(RichText::new(t).size(11.5).color(TEXT_MUTED));
                    });
                }
            })
            .body(|body| {
                body.rows(30.0, list.len(), |mut row| {
                    let c = &list[row.index()];
                    let (st, tone) = match c.state.as_str() {
                        "open" => (i18n::t("已打开"), RED),
                        "half_open" => (i18n::t("半开"), AMBER),
                        "closed" => (i18n::t("已关闭"), GREEN),
                        _ => (c.state.as_str(), GRAY),
                    };
                    row.col(|ui| {
                        ui.add(Label::new(RichText::new(&c.key).size(11.5).monospace()).truncate());
                    });
                    row.col(|ui| status_text(ui, st, tone));
                    row.col(|ui| muted(ui, &fmt_num(c.failure_count)));
                    row.col(|ui| {
                        muted(
                            ui,
                            if c.state == "open" {
                                i18n::t("上游持续失败，暂停调用")
                            } else {
                                "—"
                            },
                        );
                    });
                    row.col(|ui| {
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
}

// ── 部署 ─────────────────────────────────────────────────────────────

fn tab_deployments(ui: &mut Ui, deployments: Option<&Vec<DeploymentView>>) {
    let list = deployments.map(|v| v.as_slice()).unwrap_or(&[]);
    let cooling = list.iter().filter(|d| d.in_cooldown()).count();
    let total_err: u64 = list.iter().map(|d| d.error_count).sum();
    let w = ((ui.available_width() - 36.0) / 4.0).max(120.0);
    // 行内间距归零：卡片间距由 add_space 精确控制，避免 item_spacing 叠加
    ui.spacing_mut().item_spacing.x = 0.0;
    ui.horizontal(|ui| {
        stat_card(ui, w, i18n::t("部署总数"), &fmt_num(list.len() as u64), i18n::t("个"), TEXT);
        ui.add_space(12.0);
        stat_card(
            ui,
            w,
            i18n::t("冷却中"),
            &fmt_num(cooling as u64),
            i18n::t("个"),
            if cooling > 0 { AMBER } else { TEXT_MUTED },
        );
        ui.add_space(12.0);
        stat_card(
            ui,
            w,
            i18n::t("累计错误"),
            &fmt_num(total_err),
            i18n::t("次"),
            if total_err > 0 { RED } else { TEXT_MUTED },
        );
        ui.add_space(12.0);
        stat_card(ui, w, i18n::t("数据源"), "deployments", "", TEXT_MUTED);
    });
    ui.add_space(14.0);

    card(ui, |ui| {
        ui.set_width(ui.available_width());
        section_title(ui, i18n::t("部署状态"), i18n::t("成功 / 失败计数与连续失败"));
        ui.add_space(8.0);
        if list.is_empty() {
            muted(ui, i18n::t("暂无部署记录"));
            return;
        }
        data_table(
            ui,
            "rel_dep",
            &[Column::auto(), Column::auto(), Column::auto(), Column::auto(), Column::auto(), Column::auto(), Column::auto(), Column::remainder()],
            420.0,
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
                    ui.label(RichText::new(t).size(11.5).color(TEXT_MUTED));
                });
            }
        })
        .body(|body| {
            body.rows(30.0, list.len(), |mut row| {
                let d = &list[row.index()];
                let (t, c) = if d.in_cooldown() {
                    (i18n::t("冷却中"), AMBER)
                } else if d.consecutive_failures > 0 {
                    (i18n::t("降级"), RED)
                } else {
                    (i18n::t("正常"), GREEN)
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
                row.col(|ui| muted(ui, &fmt_num(d.success_count)));
                row.col(|ui| {
                    ui.label(
                        RichText::new(fmt_num(d.error_count))
                            .size(11.5)
                            .color(if d.error_count > 0 { RED } else { TEXT_MUTED }),
                    );
                });
                row.col(|ui| muted(ui, &fmt_num(d.consecutive_failures)));
                row.col(|ui| status_text(ui, t, c));
                row.col(|ui| muted(ui, &ago(d.last_success_at)));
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
        if outline_button(ui, i18n::t("清空")).clicked() {
            rui.search.clear();
            rui.only_fail = false;
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            muted(ui, &i18n::tf("{} / {} 条", &[&list.len(), &all.len()]));
        });
    });
    ui.add_space(8.0);

    // 错误聚合
    if let Some(errs) = errors {
        if !errs.is_empty() {
            card(ui, |ui| {
                ui.set_width(ui.available_width());
                section_title(ui, i18n::t("错误聚合"), i18n::t("按 分类 / 供应商 / 模型 分组"));
                ui.add_space(8.0);
                data_table(ui, "rel_err", &[Column::auto(), Column::auto(), Column::auto(), Column::remainder()], 300.0)
                    .header(28.0, |mut h| {
                        for t in [i18n::t("分类"), i18n::t("供应商"), i18n::t("模型"), i18n::t("次数")] {
                            h.col(|ui| {
                                ui.label(RichText::new(t).size(11.5).color(TEXT_MUTED));
                            });
                        }
                    })
                    .body(|body| {
                        body.rows(28.0, errs.len().min(20), |mut row| {
                            let e = &errs[row.index()];
                            row.col(|ui| {
                                badge_color(
                                    ui,
                                    &e.category,
                                    Color32::from_rgb(0xFD, 0xF0, 0xEE),
                                    RED,
                                );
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
                            row.col(|ui| muted(ui, &fmt_num(e.total)));
                        });
                    });
            });
            ui.add_space(14.0);
        }
    }

    // 尝试记录
    card(ui, |ui| {
        ui.set_width(ui.available_width());
        section_title(ui, i18n::t("尝试记录"), i18n::t("最近 200 条（/admin/metadata/attempts）"));
        ui.add_space(8.0);
        if list.is_empty() {
            muted(ui, i18n::t("暂无尝试记录"));
            return;
        }
        data_table(
            ui,
            "rel_attempts",
            &[Column::auto(), Column::auto(), Column::auto(), Column::auto(), Column::auto(), Column::auto(), Column::auto(), Column::remainder()],
            460.0,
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
                    ui.label(RichText::new(t).size(11.5).color(TEXT_MUTED));
                });
            }
        })
        .body(|body| {
            body.rows(30.0, list.len(), |mut row| {
                let a = list[row.index()];
                let (t, c) = if a.success {
                    (i18n::t("成功"), GREEN)
                } else {
                    (i18n::t("失败"), RED)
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
                row.col(|ui| status_text(ui, t, c));
                row.col(|ui| {
                    if a.fallback {
                        badge(ui, i18n::t("回退"));
                    } else {
                        muted(ui, "—");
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
                        .color(TEXT_MUTED),
                    );
                });
                row.col(|ui| {
                    if a.error_category.is_empty() {
                        muted(ui, "—");
                    } else {
                        ui.add(
                            Label::new(RichText::new(&a.error_category).size(11.5).color(RED))
                                .truncate(),
                        );
                    }
                });
                let (_, resp) = row.col(|ui| muted(ui, &ago(Some(a.created_at))));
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
    Frame::new()
        .fill(Color32::from_rgb(0xFD, 0xF0, 0xEE))
        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(0xF0, 0xC8, 0xC2)))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(12, 6))
        .show(ui, |ui| {
            ui.label(RichText::new(i18n::tf("加载失败：{}", &[&e])).small().color(RED));
        });
}

// 让 `Sense` 的导入不报未使用（供 hover 交互使用）
#[allow(dead_code)]
fn _sense() -> Sense {
    Sense::hover()
}
