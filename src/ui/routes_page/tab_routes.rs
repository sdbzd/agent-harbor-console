//! 路由页的 tab_routes。


use crate::kernel::i18n;
use crate::gateway::RouteView;
use egui::{
    Align, Layout, RichText,
    Ui,
};


use super::*;

// ── 路由 ─────────────────────────────────────────────────────────────

pub(super) fn tab_routes(
    ui: &mut Ui,
    routes: Option<&Vec<RouteView>>,
    rui: &mut RoutesUi,
    act: &mut RoutesAction,
) {
    let palette = palette_for_ui(ui);
    // Runtime rows never consult config.yaml. The local table uses only
    // the explicit canonical file scope and the revision of its drawn rows.
    let revision = rui.local.as_ref().map(|s| s.revision);
    let intent = rui.local.as_ref().map(|s| s.views.intent.clone());
    let list = routes.map(|v| v.as_slice()).unwrap_or(&[]);
    let q = rui.search.trim().to_lowercase();
    let filtered: Vec<&RouteView> = list
        .iter()
        .filter(|r| {
            q.is_empty()
                || r.name.to_lowercase().contains(&q)
                || r.route_prefix.to_lowercase().contains(&q)
                || r.kind.to_lowercase().contains(&q)
        })
        .collect();

    ui.horizontal(|ui| {
        ui.add_sized(
            [260.0, 26.0],
            egui::TextEdit::singleline(&mut rui.search).hint_text(i18n::t("筛选路由名称 / 前缀…")),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if routes.is_none() {
                skin::muted(ui, "—");
            } else {
                skin::muted(ui, &i18n::tf("{} / {} 条路由", &[&filtered.len(), &list.len()]));
            }
        });
    });
    ui.add_space(10.0);

    if filtered.is_empty() {
        // 未读取 ≠ 已知空 ≠ 筛选空；config.yaml 本地配置 ≠ 运行态
        let msg = if revision.is_some() {
            if routes.is_none() { i18n::t("尚未读取本地路由配置") }
            else if list.is_empty() { i18n::t("本地配置暂无路由") }
            else { i18n::t("筛选无匹配本地路由。清空筛选查看已读取条目。") }
        } else if routes.is_none() {
            i18n::t("尚未读取运行态路由（未知，不等于为空）。本地 config.yaml 不代表运行态已生效。")
        } else if list.is_empty() {
            i18n::t("运行态已知暂无路由。检查 config.yaml 的 routes 是本地配置，生效需网关重新加载后确认。")
        } else {
            i18n::t("筛选无匹配路由。清空上方筛选即可查看全部运行态路由。")
        };
        skin::card(ui, |ui| {
            skin::muted(ui, msg);
        });
        return;
    }

    for r in filtered {
        let id = r.name.clone();
        skin::card(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(&r.name).size(13.0).strong());
                ui.add_space(6.0);
                surface::badge(ui, &r.kind, Tone::Neutral);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if let (Some(scope), Some(expected), Some(intent)) = (rui.local.as_mut(), revision, intent.as_ref()) {
                        if let Some(want) = intent.get(&(r.kind.clone(), r.name.clone())).copied() {
                            route_switch(ui, scope, &rui.io, expected, r, want, act);
                        } else {
                            skin::muted(ui, i18n::t("配置状态未知"));
                        }
                    } else {
                        let (label, ink) = match r.reported_enabled {
                            Some(true) => (i18n::t("运行态启用"), palette.green),
                            Some(false) => (i18n::t("运行态停用"), palette.text_muted),
                            None => (i18n::t("运行态启停未知"), palette.text_muted),
                        };
                        ui.label(RichText::new(label).size(11.5).color(ink));
                    }
                });
            });
            ui.add_space(6.0);
            ui.columns(3, |cols| {
                for (i, (label, endpoint)) in [(i18n::t("前缀"), &r.route_prefix), (i18n::t("对话"), &r.chat_route), (i18n::t("模型列表"), &r.models_route)].into_iter().enumerate() {
                    let ui = &mut cols[i];
                    skin::muted(ui, label);
                    ui.add(egui::Label::new(RichText::new(endpoint).monospace().color(palette.text)).truncate())
                        .on_hover_text(endpoint);
                }
            });
            ui.add_space(8.0);
            skin::divider(ui);
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(i18n::t("供应商")).size(11.5).color(palette.text_muted));
                ui.add_space(6.0);
                if r.providers.is_empty() {
                    skin::muted(ui, "—");
                } else {
                    for p in &r.providers {
                        surface::badge(ui, p, Tone::Neutral);
                        ui.add_space(4.0);
                    }
                }
            });
            if !r.agents.is_empty() {
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Agent").size(11.5).color(palette.text_muted));
                    ui.add_space(6.0);
                    for a in &r.agents {
                        surface::badge(ui, a, Tone::Neutral);
                        ui.add_space(4.0);
                    }
                });
            }
            let _ = &id;
        });
        ui.add_space(8.0);
    }
}

