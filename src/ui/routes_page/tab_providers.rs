//! 路由页的 tab_providers。


use crate::kernel::i18n;
use crate::gateway::{CircuitView, Snapshot};
use egui::{
    CornerRadius, Frame, Label, Margin, RichText,
    Ui,
};


use super::*;

// ── 供应商 ───────────────────────────────────────────────────────────

pub(super) fn reported_count(n: Option<u64>) -> String {
    n.map(fmt_num).unwrap_or_else(|| "—".into())
}

pub(super) fn key_counts_text(available: Option<u64>, total: Option<u64>) -> String {
    let available = available.filter(|n| total.is_none_or(|t| *n <= t));
    format!("{} / {}", reported_count(available), reported_count(total))
}

#[cfg(test)]
#[test]
fn route_key_counts_keep_unknown_zero_and_inconsistent_distinct() {
    assert_eq!(key_counts_text(None,None), "— / —");
    assert_eq!(key_counts_text(Some(0),Some(0)), "0 / 0");
    assert_eq!(key_counts_text(Some(2),Some(1)), "— / 1");
    assert_eq!(key_counts_text(Some(3),None), "3 / —");
    assert_eq!(key_counts_text(None,Some(7)), "— / 7");
}

pub(super) fn tab_providers(
    ui: &mut Ui,
    snap: &Snapshot,
    circuits: Option<&Vec<CircuitView>>,
    runtime_connected: bool,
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

    let keys = snap.reported_key_counts();
    let cards = [
        (i18n::t("供应商"), reported_count(snap.ok.then_some(snap.providers.len() as u64)), i18n::t("个").into(), palette.text),
        (i18n::t("健康"), reported_count(snap.ok.then_some(snap.healthy_count() as u64)), i18n::t("个").into(), if snap.ok {palette.green} else {palette.text_muted}),
        (i18n::t("密钥可用"), key_counts_text(keys.available, keys.total), String::new(), palette.text),
        (i18n::t("熔断"), reported_count(circuits.map(|_| open_circuits.len() as u64)), i18n::t("个").into(),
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
        skin::card(ui, |ui| skin::muted(ui, if snap.ok { i18n::t("暂无供应商") } else { i18n::t("未知") }));
        return;
    }

    for (index,p) in snap.providers.iter().enumerate() {
        let unique = !p.name.trim().is_empty() && !matches!(p.name.as_str(), "."|"..")
            && snap.providers.iter().filter(|other| other.name == p.name).count() == 1;
        let ready = runtime_connected && snap.ok && unique;
        let (t, old) = theme::provider_status_meta(&p.computed_status);
        let c = route_status_ink(ui, old);
        skin::card(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(&p.name).size(13.5).strong());
                ui.add_space(4.0);
                status_dot(ui, c);
                ui.add_space(2.0);
                ui.label(RichText::new(t).size(11.5).color(c));
                ui.add_space(6.0);
                if !p.type_name.is_empty() {
                    surface::badge(ui, &p.type_name, Tone::Neutral);
                }
            });
            ui.horizontal_wrapped(|ui| {
                if ui.add_enabled(unique,egui::Button::new(i18n::t("管理密钥"))).clicked() {
                    *act = RoutesAction::ManageKeys(p.name.clone());
                }
                let segment = crate::gateway::enc_segment(&p.name);
                if ui.add_enabled(ready,egui::Button::new(i18n::t("测试连通性"))).clicked() {
                    *act = RoutesAction::Post(format!("/admin/providers/{segment}/test"));
                }
                let hint=if i18n::is_zh() { "仅刷新网关模型目录和健康状态，不打开选择器" }
                    else { "Refresh the gateway model catalog and health only; no model picker." };
                if ui.add_enabled(ready,egui::Button::new(i18n::t("刷新模型清单"))).on_hover_text(hint).clicked() {
                    *act = RoutesAction::Post(format!("/admin/providers/{segment}/refresh"));
                }
                if !runtime_connected { skin::muted(ui,i18n::t("网关未连接")); }
            });
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                skin::kv(
                    ui,
                    i18n::t("密钥"),
                    &key_counts_text(p.available_keys_reported, p.total_keys_reported),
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
                egui::CollapsingHeader::new(i18n::t("密钥详情")).id_salt(("route-provider-keys",index)).default_open(false).show(ui,|ui| {
                let fixed = 90.0 + 90.0 + 90.0 + 90.0 + 90.0;
                let key_w = (ui.available_width() - fixed - 12.0).max(150.0);
                for k in &p.keys {
                    let (st, old) = theme::key_status_meta(&k.status);
                    let sc = route_status_ink(ui, old);
                    ui.horizontal_wrapped(|ui| {
                        ui.add_space(4.0);
                        col(ui, key_w, |ui| {
                            ui.add(
                                Label::new(RichText::new(crate::ui::keys_page::key_mask_for_display(&k.masked)).size(11.0).monospace())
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
                });
            }
        });
        ui.add_space(8.0);
    }
}

