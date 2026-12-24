//! 路由页的 tab_providers。


use crate::kernel::i18n;
use crate::gateway::{CircuitView, Snapshot};
use egui::{
    Align, Color32, CornerRadius, Frame, Label, Layout, Margin, RichText, Stroke,
    Ui,
};


use super::*;

// ── 供应商 ───────────────────────────────────────────────────────────

pub(super) fn tab_providers(
    ui: &mut Ui,
    snap: &Snapshot,
    circuits: Option<&Vec<CircuitView>>,
    act: &mut RoutesAction,
) {
    let palette = palette_for_ui(ui);
    let open_circuits: Vec<&str> = circuits
        .map(|v| {
            v.iter()
                .filter(|c| c.state == "open")
                .map(|c| c.key.as_str())
                .collect()
        })
        .unwrap_or_default();

    let cards = [
        (i18n::t("供应商"), snap.providers.len().to_string(), i18n::t("个").into(), palette.text),
        (i18n::t("健康"), snap.healthy_count().to_string(), i18n::t("个").into(), palette.green),
        (i18n::t("密钥可用"), format!("{} / {}", snap.key_available(), snap.key_total()), String::new(), palette.text),
        (i18n::t("熔断"), open_circuits.len().to_string(), i18n::t("个").into(),
            if open_circuits.is_empty() { palette.text_muted } else { palette.red }),
    ];
    // Same measured shared stat layout as the rest of the console; avoid a
    // forced four-wide minimum and leaking zero spacing into following cards.
    let cols = stat_columns(ui, &cards, egui::FontId::proportional(24.0), 30.0);
    for row in cards.chunks(cols) {
        ui.columns(cols, |columns| {
            for (column,(label,value,sub,color)) in columns.iter_mut().zip(row) {
                let width = column.available_width();
                surface::stat_card(column,width,label,value,sub,*color);
            }
        });
        ui.add_space(8.0);
    }
    ui.add_space(12.0);

    if snap.providers.is_empty() {
        skin::card(ui, |ui| skin::muted(ui, i18n::t("暂无供应商")));
        return;
    }

    for p in &snap.providers {
        let (t, old) = theme::provider_status_meta(&p.computed_status);
        let c = route_status_ink(ui, old);
        skin::card(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(&p.name).size(13.5).strong());
                ui.add_space(4.0);
                status_dot(ui, c);
                ui.add_space(2.0);
                ui.label(RichText::new(t).size(11.5).color(c));
                ui.add_space(6.0);
                if !p.type_name.is_empty() {
                    surface::badge(ui, &p.type_name, Tone::Neutral);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add(
                            egui::Button::new(RichText::new(i18n::t("测试")).size(11.5).color(palette.text))
                                .fill(Color32::TRANSPARENT)
                                .stroke(Stroke::new(1.0_f32, palette.border))
                                .corner_radius(CornerRadius::same(6)),
                        )
                        .clicked()
                    {
                        *act = RoutesAction::Post(format!("/admin/providers/{}/test", p.name));
                    }
                    ui.add_space(4.0);
                    if ui
                        .add(
                            egui::Button::new(RichText::new(i18n::t("刷新")).size(11.5).color(palette.text))
                                .fill(Color32::TRANSPARENT)
                                .stroke(Stroke::new(1.0_f32, palette.border))
                                .corner_radius(CornerRadius::same(6)),
                        )
                        .clicked()
                    {
                        *act = RoutesAction::Post(format!("/admin/providers/{}/refresh", p.name));
                    }
                });
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                skin::kv(
                    ui,
                    i18n::t("密钥"),
                    &format!("{}/{}", p.available_keys, p.total_keys),
                );
                ui.add_space(14.0);
                skin::kv(ui, i18n::t("模型"), &fmt_num(p.models_count));
                ui.add_space(14.0);
                skin::kv(ui, i18n::t("延迟"), &fmt_latency(p.latency_ms));
                ui.add_space(14.0);
                skin::kv(ui, i18n::t("优先级"), &p.priority.to_string());
            });
            if !p.base_url.is_empty() {
                ui.add_space(4.0);
                ui.add(
                    Label::new(
                        RichText::new(&p.base_url)
                            .size(10.5)
                            .monospace()
                            .color(palette.text_muted),
                    )
                    .truncate(),
                );
            }
            if let Some(e) = &p.last_error {
                ui.add_space(6.0);
                Frame::new()
                    .fill(palette.secondary)
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::symmetric(8, 4))
                    .show(ui, |ui| {
                        ui.add(Label::new(RichText::new(e).size(10.5).color(palette.red)).wrap());
                    });
            }
            // 密钥明细
            if !p.keys.is_empty() {
                ui.add_space(8.0);
                skin::divider(ui);
                ui.add_space(6.0);
                let fixed = 90.0 + 90.0 + 90.0 + 90.0 + 90.0;
                let key_w = (ui.available_width() - fixed - 12.0).max(150.0);
                for k in &p.keys {
                    let (st, old) = theme::key_status_meta(&k.status);
                    let sc = route_status_ink(ui, old);
                    ui.horizontal(|ui| {
                        ui.add_space(4.0);
                        col(ui, key_w, |ui| {
                            ui.add(
                                Label::new(RichText::new(&k.masked).size(11.0).monospace())
                                    .truncate(),
                            );
                        });
                        col(ui, 90.0, |ui| status_text(ui, st, sc));
                        col(ui, 90.0, |ui| {
                            ui.label(
                                RichText::new(format!("{}✓ {}✗", k.success_count, k.fail_count))
                                    .size(10.5)
                                    .color(palette.text_muted),
                            );
                        });
                        col(ui, 90.0, |ui| match (k.rpd_used, k.rpd_limit) {
                            (Some(used), Some(lim)) => {
                                ui.label(
                                    RichText::new(format!("{used}/{lim}"))
                                        .size(10.5)
                                        .color(palette.text_muted),
                                );
                            }
                            _ => skin::muted(ui, "—"),
                        });
                        col(ui, 90.0, |ui| skin::muted(ui, &k.models_count.to_string()));
                        col(ui, 90.0, |ui| {
                            skin::muted(ui, &ago(k.last_success_at.map(|x| x as i64)))
                        });
                    });
                }
            }
        });
        ui.add_space(8.0);
    }
}

