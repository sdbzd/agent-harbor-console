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
    let io = rui.io.clone();
    // 一帧一次文件读，拿「配置意图」；网关给的 r.enabled 是「生效值」，两者分开显示
    let intent = file_enabled(&io);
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
            skin::muted(ui, &i18n::tf("{} / {} 条路由", &[&filtered.len(), &list.len()]));
        });
    });
    ui.add_space(10.0);

    if filtered.is_empty() {
        skin::card(ui, |ui| {
            skin::muted(ui, i18n::t("暂无路由"));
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
                    // 启停就在卡片上：点一下直接落盘，没有第二道确认
                    let want = intent
                        .get(&(r.kind.clone(), r.name.clone()))
                        .copied()
                        .unwrap_or(r.enabled);
                    route_switch(ui, &io, r, want, act);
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

