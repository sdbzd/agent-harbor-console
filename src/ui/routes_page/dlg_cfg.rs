//! 路由页的 dlg_cfg。


use crate::kernel::i18n;
use crate::config_io::ConfigIo;
use egui::{
    Align, Id, Layout, RichText,
    Ui,
};


use super::*;

// ── 弹窗：路由配置 ───────────────────────────────────────────────────

pub(super) fn dlg_cfg(
    ui: &mut Ui,
    slot: &mut Option<CfgDraft>,
    mut d: CfgDraft,
    io: &ConfigIo,
    names: &[String],
) -> Option<CfgDraft> {
    let mut save = false;
    let mut cancel = false;
    let mut prov_names: Vec<String> = names.to_vec();
    for r in &d.rules {
        for p in &r.providers {
            if !prov_names.contains(p) {
                prov_names.push(p.clone());
            }
        }
    }
    prov_names.sort();
    prov_names.dedup();
    let group_names = d.group_names.clone();
    let resp = route_modal(ui, Id::new("dlg_routing_cfg"), 620.0)
        .show(ui.ctx(), |ui| graphite::scope(ui, |ui| {
            let palette = palette_for_ui(ui);
            let start_y = route_modal_setup(ui, 620.0);
            ui.label(RichText::new(i18n::t("路由配置")).heading().strong());
            ui.add_space(4.0);
            route_modal_path(ui, &io.config_path());
            ui.label(
                RichText::new(
                    i18n::t("写入本地 config.yaml 的 routing / adaptive_routing 段，未确认运行态生效；多字段写入失败可能部分落盘。"),
                )
                .small()
                .color(palette.text_muted),
            );
            ui.add_space(12.0);
            if let Some(e) = &d.cur.error {
                route_modal_error(ui, e);
                ui.add_space(8.0);
            }
            if let Some(e) = &d.error {
                route_modal_error(ui, e);
                ui.add_space(8.0);
            }

            let max_h = route_modal_body_height(ui, start_y, (ui.ctx().viewport_rect().height() - 260.0).max(220.0));
            egui::ScrollArea::vertical()
                .id_salt("cfg_scroll")
                .max_height(max_h)
                // A previously small Modal max rect must not collapse this
                // body; auto_shrink still follows actual sparse content.
                .min_scrolled_height(max_h)
                .auto_shrink([false, true])
                .scroll_bar_visibility(egui::containers::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
                .show(ui, |ui| {
            egui::Grid::new("cfg_grid")
                .num_columns(2)
                .spacing([14.0, 8.0])
                .show(ui, |ui| {
                    ui.label(RichText::new(i18n::t("路由策略")).size(11.5).color(palette.text_muted));
                    egui::ComboBox::from_id_salt("cfg_strategy")
                        .width(180.0)
                        .selected_text(
                            RichText::new(
                                strategies()
                                    .iter()
                                    .find(|(k, _)| *k == d.cur.strategy)
                                    .map(|(_, v)| *v)
                                    .unwrap_or(d.cur.strategy.as_str()),
                            )
                            .size(12.5),
                        )
                        .show_ui(ui, |ui| {
                            for (k, v) in strategies() {
                                if surface::choice(ui, d.cur.strategy == k, v).clicked() { d.cur.strategy = k.to_string(); }
                            }
                        });
                    ui.end_row();

                    ui.label(RichText::new(i18n::t("熔断阈值")).size(11.5).color(palette.text_muted));
                    ui.horizontal(|ui| {
                        ui.add(egui::DragValue::new(&mut d.cur.fail_threshold).range(1..=100));
                        ui.label(RichText::new(i18n::t("连续失败次数")).size(11.0).color(palette.text_muted));
                    });
                    ui.end_row();

                    ui.label(RichText::new(i18n::t("冷却时长")).size(11.5).color(palette.text_muted));
                    ui.horizontal(|ui| {
                        ui.add(egui::DragValue::new(&mut d.cur.cooldown_seconds).range(0..=86400));
                        ui.label(RichText::new(i18n::t("秒")).size(11.0).color(palette.text_muted));
                    });
                    ui.end_row();

                    ui.label(RichText::new(i18n::t("自动发现")).size(11.5).color(palette.text_muted));
                    ui.horizontal(|ui| {
                        route_switch_control(ui, &mut d.cur.auto_discover);
                        ui.label(
                            RichText::new(i18n::t("从 /v1/models 拉取新模型"))
                                .size(11.0)
                                .color(palette.text_muted),
                        );
                    });
                    ui.end_row();
                });

            ui.add_space(8.0);
            skin::divider(ui);
            ui.add_space(8.0);
            skin::section_title(ui, i18n::t("评分权重"), i18n::t("权重会归一化，只影响相对大小"));
            ui.add_space(4.0);
            egui::Grid::new("cfg_scoring")
                .num_columns(2)
                .spacing([14.0, 8.0])
                .show(ui, |ui| {
                    ui.label(RichText::new(i18n::t("评分启用")).size(11.5).color(palette.text_muted));
                    ui.horizontal(|ui| {
                        route_switch_control(ui, &mut d.cur.scoring_enabled);
                        ui.label(
                            RichText::new(i18n::t("关闭后所有候选按配置顺序"))
                                .size(11.0)
                                .color(palette.text_muted),
                        );
                    });
                    ui.end_row();

                    ui.label(RichText::new(i18n::t("最低可靠度")).size(11.5).color(palette.text_muted));
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::DragValue::new(&mut d.cur.min_reliability)
                                .range(0.0..=1.0)
                                .speed(0.01)
                                .max_decimals(3),
                        );
                        ui.label(
                            RichText::new(i18n::t("低于此值不进入候选"))
                                .size(11.0)
                                .color(palette.text_muted),
                        );
                    });
                    ui.end_row();

                    ui.label(RichText::new(i18n::t("权重")).size(11.5).color(palette.text_muted));
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(i18n::t("可靠")).size(11.0).color(palette.text_muted));
                        ui.add(
                            egui::DragValue::new(&mut d.cur.w_rel)
                                .range(0.0..=1000.0)
                                .speed(0.5),
                        );
                        ui.label(RichText::new(i18n::t("速度")).size(11.0).color(palette.text_muted));
                        ui.add(
                            egui::DragValue::new(&mut d.cur.w_spd)
                                .range(0.0..=1000.0)
                                .speed(0.5),
                        );
                        ui.label(RichText::new(i18n::t("智能")).size(11.0).color(palette.text_muted));
                        ui.add(
                            egui::DragValue::new(&mut d.cur.w_int)
                                .range(0.0..=1000.0)
                                .speed(0.5),
                        );
                    });
                    ui.end_row();
                });

            ui.add_space(8.0);
            skin::divider(ui);
            ui.add_space(8.0);
            skin::section_title(ui, i18n::t("自适应路由"), i18n::t("按渠道分组 + 实时质量调整候选"));
            ui.add_space(4.0);
            egui::Grid::new("cfg_adaptive")
                .num_columns(2)
                .spacing([14.0, 8.0])
                .show(ui, |ui| {
                    ui.label(RichText::new(i18n::t("启用")).size(11.5).color(palette.text_muted));
                    ui.horizontal(|ui| {
                        route_switch_control(ui, &mut d.cur.adaptive_enabled);
                        ui.label(
                            RichText::new(i18n::t("关闭后只用 routing 段"))
                                .size(11.0)
                                .color(palette.text_muted),
                        );
                    });
                    ui.end_row();

                    ui.label(RichText::new(i18n::t("允许付费")).size(11.5).color(palette.text_muted));
                    ui.horizontal(|ui| {
                        route_switch_control(ui, &mut d.cur.allow_paid);
                        ui.label(
                            RichText::new(i18n::t("付费渠道是否参与候选"))
                                .size(11.0)
                                .color(palette.text_muted),
                        );
                    });
                    ui.end_row();

                    ui.label(RichText::new(i18n::t("候选上限")).size(11.5).color(palette.text_muted));
                    ui.horizontal(|ui| {
                        ui.add(egui::DragValue::new(&mut d.cur.candidate_limit).range(1..=500));
                        ui.label(
                            RichText::new(i18n::t("次打分取前 N 个"))
                                .size(11.0)
                                .color(palette.text_muted),
                        );
                    });
                    ui.end_row();

                    ui.label(RichText::new(i18n::t("学习窗口")).size(11.5).color(palette.text_muted));
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::DragValue::new(&mut d.cur.learning_window_days).range(1..=365),
                        );
                        ui.label(RichText::new(i18n::t("天")).size(11.0).color(palette.text_muted));
                    });
                    ui.end_row();
                });

            ui.add_space(8.0);
            skin::divider(ui);
            ui.add_space(8.0);
            ui.label(RichText::new(i18n::t("兜底链")).size(11.5).color(palette.text_muted));
            ui.add_space(4.0);
            ui.add(
                egui::TextEdit::singleline(&mut d.fallback_text)
                    .desired_width(f32::INFINITY)
                    .hint_text(i18n::t("渠道名，逗号分隔，如 nvidia, openrouter")),
            );
            ui.label(
                RichText::new(i18n::t("按顺序尝试；留空表示不设兜底链。"))
                    .size(10.5)
                    .color(palette.text_muted),
            );

            ui.add_space(8.0);
            skin::divider(ui);
            ui.add_space(8.0);
            skin::section_title(ui, i18n::t("路由规则"), i18n::t("模型匹配 → 偏好组/渠道，可存多条组合"));
            ui.label(
                RichText::new(
                    i18n::t("键支持 前缀* / *后缀 / 精确 id / 渠道/*。命中后该组/渠道的候选整体前移，未命中仍走全自动兜底。"),
                )
                .size(10.5)
                .color(palette.text_muted),
            );
            ui.add_space(6.0);
            let mut del: Option<usize> = None;
            egui::ScrollArea::vertical()
                .id_salt("rule_list")
                .max_height(190.0)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if d.rules.is_empty() {
                        ui.label(
                            RichText::new(i18n::t("还没有规则。"))
                                .size(11.5)
                                .color(palette.text_muted),
                        );
                    }
                    for (i, r) in d.rules.iter_mut().enumerate() {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(&r.key).size(12.0).strong());
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                compact(ui, |ui| {
                                    if skin::outline_button(ui, i18n::t("删除")).clicked() {
                                        del = Some(i);
                                    }
                                });
                            });
                        });
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(i18n::t("组")).size(10.5).color(palette.text_muted));
                            for g in &group_names {
                                if surface::chip(ui, g, r.groups.contains(g)).clicked() {
                                    if r.groups.contains(g) {
                                        r.groups.retain(|x| x != g);
                                    } else {
                                        r.groups.push(g.clone());
                                    }
                                }
                            }
                        });
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(i18n::t("渠道")).size(10.5).color(palette.text_muted));
                            for p in &prov_names {
                                if surface::chip(ui, p, r.providers.contains(p)).clicked() {
                                    if r.providers.contains(p) {
                                        r.providers.retain(|x| x != p);
                                    } else {
                                        r.providers.push(p.clone());
                                    }
                                }
                            }
                        });
                        ui.add_space(6.0);
                    }
                });
            if let Some(i) = del {
                d.rules.remove(i);
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut d.new_key)
                        .desired_width(220.0)
                        .hint_text(i18n::t("模型匹配，如 Qwen* 或 cf/*")),
                );
                if skin::primary_button(ui, i18n::t("添加")).clicked() {
                    let k = d.new_key.trim().to_string();
                    if k.is_empty() {
                        d.error = Some(i18n::t("规则键不能为空").into());
                    } else if d.rules.iter().any(|r| r.key == k) {
                        d.error = Some(i18n::tf("规则 {} 已存在", &[&k]));
                    } else {
                        d.rules.push(RouteRule {
                            key: k.clone(),
                            groups: d.new_groups.clone(),
                            providers: d.new_providers.clone(),
                        });
                        d.new_groups.clear();
                        d.new_providers.clear();
                        d.new_key.clear();
                        d.error = None;
                    }
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(i18n::t("组")).size(10.5).color(palette.text_muted));
                for g in &group_names {
                    if surface::chip(ui, g, d.new_groups.contains(g)).clicked() {
                        if d.new_groups.contains(g) {
                            d.new_groups.retain(|x| x != g);
                        } else {
                            d.new_groups.push(g.clone());
                        }
                    }
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(i18n::t("渠道")).size(10.5).color(palette.text_muted));
                for p in &prov_names {
                    if surface::chip(ui, p, d.new_providers.contains(p)).clicked() {
                        if d.new_providers.contains(p) {
                            d.new_providers.retain(|x| x != p);
                        } else {
                            d.new_providers.push(p.clone());
                        }
                    }
                }
            });
                });

            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if skin::primary_button(ui, i18n::t("保存")).clicked() {
                    save = true;
                }
                if skin::outline_button(ui, i18n::t("取消")).clicked() {
                    cancel = true;
                }
            });
        }));
    if resp.should_close() {
        cancel = true;
    }
    if save {
        d.cur.fallback = split_csv(&d.fallback_text);
        return Some(d);
    }
    if cancel {
        return None;
    }
    *slot = Some(d);
    None
}

