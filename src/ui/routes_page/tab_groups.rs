//! 路由页的 tab_groups。


use crate::kernel::i18n;
use crate::gateway::RouteGroupView;
use egui::{
    Align, Label, Layout, RichText, Sense,
    Ui,
};
use egui_extras::Column;


use super::*;
use super::tab_providers::{key_counts_text, reported_count};

// ── 路由组 ───────────────────────────────────────────────────────────

pub(super) fn tab_groups(
    ui: &mut Ui,
    groups: Option<&Vec<RouteGroupView>>,
    rui: &mut RoutesUi,
    act: &mut RoutesAction,
) {
    let palette = palette_for_ui(ui);
    // Selected-gateway rows never fall back to another local file and the
    // current runtime group DTO has no independent group enabled field.
    let revision = rui.local.as_ref().map(|s| s.revision);
    let config_groups = rui.local.as_ref().map(|s| s.views.group_cfg.clone());
    // 未读取（None）≠ 已知空（Some 空）；本地配置 ≠ 运行态
    let list = match groups {
        None => {
            skin::card(ui, |ui| {
                skin::muted(ui, if revision.is_some() { i18n::t("尚未读取本地路由组配置") }
                    else { i18n::t("尚未读取运行态路由组（未知，不等于为空）。本地配置中的分组不代表运行态已生效。") });
            });
            return;
        }
        Some(v) => v.as_slice(),
    };
    if list.is_empty() {
        skin::card(ui, |ui| {
            skin::muted(ui, if revision.is_some() { i18n::t("本地配置暂无路由组。可在分组管理中新建。") }
                else { i18n::t("运行态已知暂无路由组。「分组管理」新建的是本地配置，运行态生效需网关重新加载后确认。") });
        });
        return;
    }
    for g in list {
        let open = rui.open.contains(&g.name);
        skin::card(ui, |ui| {
            ui.set_width(ui.available_width());
            let resp = ui.horizontal(|ui| {
                ui.label(
                    RichText::new(if open { "▾" } else { "▸" })
                        .size(12.0)
                        .color(palette.text_muted),
                );
                ui.label(RichText::new(&g.name).size(13.0).strong());
                ui.add_space(6.0);
                surface::badge(ui, &g.route_prefix, Tone::Neutral);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    skin::muted(ui, &i18n::tf("{} 个供应商", &[&g.providers.len()]));
                });
            });
            if resp.response.interact(Sense::click()).clicked() {
                if open {
                    rui.open.remove(&g.name);
                } else {
                    rui.open.insert(g.name.clone());
                }
            }
            if !open {
                return;
            }
            ui.add_space(8.0);
            // 组启停放在展开区里：整行点了是「展开/收起」，开关混在行头会跟它抢点击。
            // 状态取 config.yaml（文件才是意图真值），和分组管理弹窗里那个开关同源同值。
            ui.horizontal(|ui| {
                let on = config_groups.as_ref().and_then(|groups| groups.iter().find(|x| x.name == g.name)).map(|x| x.enabled);
                if let (Some(scope), Some(expected), Some(mut on)) = (rui.local.as_mut(), revision, on) {
                    let flipped = route_switch_sized(ui, &mut on, 30.0, 17.0, true).changed();
                    ui.add_space(6.0);
                    ui.label(RichText::new(i18n::t("组启停（本地配置）")).size(11.5).color(palette.text_muted));
                    ui.label(RichText::new(if on { i18n::t("参与路由") } else { i18n::t("已停用") })
                        .size(11.5).color(if on { palette.green } else { palette.text_muted }));
                    if flipped {
                        let path=EditPath::set(&["adaptive_routing","routing_groups",&g.name,"enabled"]);
                        match scope.apply(&rui.io, expected, &[path], |io| toggle_group(io, GroupKind::Routing, &g.name, on)) {
                            Ok(()) => *act = RoutesAction::Note(Ok(i18n::tf("已{}路由组 {}", &[&if on { i18n::t("已启用") } else { i18n::t("已停用") }, &g.name]))),
                            Err(e) => *act = RoutesAction::Note(Err(e)),
                        }
                    }
                } else {
                    skin::muted(ui, i18n::t("组启停状态未知（运行态接口未提供；本地配置独立编辑）"));
                }
            });
            ui.add_space(6.0);
            skin::divider(ui);
            ui.add_space(8.0);
            if revision.is_some() {
                // File groups contain membership/configuration only, not
                // provider health or measured Key/model counters.
                for p in &g.providers {
                    ui.horizontal(|ui| {
                        ui.label(&p.name);
                        skin::muted(ui, if p.configured { i18n::t("已配置") } else { i18n::t("未配置") });
                    });
                }
            } else {
            data_table(
                ui,
                "routes_providers",
                &[Column::auto(), Column::auto(), Column::auto(), Column::auto(), Column::auto(), Column::remainder()],
                420.0,
            )
            .header(28.0, |mut h| {
                for t in [i18n::t("供应商"), i18n::t("状态"), i18n::t("健康"), i18n::t("密钥"), i18n::t("模型"), i18n::t("已配置")] {
                    h.col(|ui| {
                        ui.label(RichText::new(t).size(11.5).color(palette.text_muted));
                    });
                }
            })
            .body(|body| {
                body.rows(28.0, g.providers.len(), |mut row| {
                    let p = &g.providers[row.index()];
                    let (h, c) = match p.health.as_str() {
                        "healthy" => (i18n::t("健康"), palette.green),
                        "degraded" => (i18n::t("降级"), palette.amber),
                        "exhausted" => (i18n::t("耗尽"), palette.red),
                        "unhealthy" => (i18n::t("不可用"), palette.red),
                        "disabled" => (i18n::t("已停用"), palette.text_muted),
                        _ => (i18n::t("未知"), palette.text_muted),
                    };
                    row.col(|ui| {
                        ui.add(Label::new(RichText::new(&p.name).size(12.5)).truncate());
                    });
                    row.col(|ui| {
                        match p.enabled_reported {
                            Some(true) => status_text(ui, i18n::t("启用"), palette.green),
                            Some(false) => status_text(ui, i18n::t("停用"), palette.text_muted),
                            None => status_text(ui, i18n::t("未知"), palette.text_muted),
                        }
                    });
                    row.col(|ui| status_text(ui, h, c));
                    row.col(|ui| {
                        ui.label(
                            RichText::new(key_counts_text(p.available_keys_reported, p.total_keys_reported))
                                .size(11.5)
                                .color(if p.available_keys_reported.is_some_and(|n| n > 0 && p.total_keys_reported.is_none_or(|t| n <= t)) {
                                    palette.text
                                } else {
                                    palette.text_muted
                                }),
                        );
                    });
                    row.col(|ui| skin::muted(ui, &reported_count(p.models_count_reported)));
                    row.col(|ui| {
                        match p.configured_reported {
                            Some(true) => { skin::muted(ui, "✓"); }
                            Some(false) => { ui.label(RichText::new(i18n::t("未配置")).size(11.0).color(palette.amber)); }
                            None => { skin::muted(ui, "—"); }
                        }
                    });
                });
            });
            }
            if !g.agents.is_empty() {
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Agent").size(11.5).color(palette.text_muted));
                    ui.add_space(6.0);
                    for a in &g.agents {
                        surface::badge(ui, a, Tone::Neutral);
                        ui.add_space(4.0);
                    }
                });
            }
        });
        ui.add_space(8.0);
    }
}

