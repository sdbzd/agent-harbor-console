//! 路由页的 tab_hot。


use crate::kernel::i18n;
use egui::{
    Align, Color32, CornerRadius, Label, Layout, RichText,
    Ui,
};


use super::*;

// ── 热重载 ───────────────────────────────────────────────────────────

pub(super) fn tab_hot(ui: &mut Ui, hot: Option<&Vec<(String, String)>>, act: &mut RoutesAction) {
    card(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            section_title(ui, i18n::t("热重载状态"), i18n::t("配置变更后无需重启即可生效"));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new(i18n::t("立即重载")).size(12.5).color(Color32::WHITE),
                        )
                        .fill(PRIMARY)
                        .corner_radius(CornerRadius::same(6)),
                    )
                    .clicked()
                {
                    *act = RoutesAction::Post("/admin/hot-reload/reload".to_string());
                }
            });
        });
        ui.add_space(8.0);
        match hot {
            Some(kv) if !kv.is_empty() => {
                for (k, v) in kv {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(k).size(11.5).color(TEXT_MUTED));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.add(
                                Label::new(RichText::new(v).size(11.5).monospace().color(TEXT))
                                    .truncate(),
                            );
                        });
                    });
                    ui.add_space(3.0);
                }
            }
            _ => {
                muted(ui, i18n::t("正在读取热重载状态…"));
            }
        }
    });
    ui.add_space(12.0);
    card(ui, |ui| {
        ui.set_width(ui.available_width());
        section_title(ui, i18n::t("热重载说明"), i18n::t("网关支持的配置项"));
        ui.add_space(6.0);
        for t in [
            i18n::t("修改 config.yaml 后，供应商 / 密钥 / 模型 / 路由会自动重载，无需重启。"),
            i18n::t("密钥状态（冷却、限流）在重载后保留，不会被重置。"),
            i18n::t("若配置有误，重载会失败并保留旧配置，错误写入日志。"),
        ] {
            ui.horizontal(|ui| {
                ui.label(RichText::new("•").size(11.0).color(TEXT_MUTED));
                ui.add(Label::new(RichText::new(t).size(11.5).color(TEXT)).wrap());
            });
        }
    });
}

