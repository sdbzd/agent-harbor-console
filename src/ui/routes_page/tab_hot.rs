//! 路由页的 tab_hot。


use crate::kernel::i18n;
use egui::{
    Align, Label, Layout, RichText,
    Ui,
};


use super::*;

// ── 热重载 ───────────────────────────────────────────────────────────

pub(super) fn tab_hot(ui: &mut Ui, hot: Option<&Vec<(String, String)>>, act: &mut RoutesAction) {
    let palette = palette_for_ui(ui);
    skin::card(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            skin::section_title(ui, i18n::t("热重载状态"), i18n::t("配置变更后无需重启即可生效"));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if skin::primary_button(ui, i18n::t("立即重载")).clicked() {
                    *act = RoutesAction::Post("/admin/hot-reload/reload".to_string());
                }
            });
        });
        ui.add_space(8.0);
        match hot {
            Some(kv) if !kv.is_empty() => {
                for (k, v) in kv {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(k).size(11.5).color(palette.text_muted));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.add(
                                Label::new(RichText::new(v).size(11.5).monospace().color(palette.text))
                                    .truncate(),
                            );
                        });
                    });
                    ui.add_space(3.0);
                }
            }
            _ => {
                skin::muted(ui, i18n::t("正在读取热重载状态…"));
            }
        }
    });
    ui.add_space(12.0);
    skin::card(ui, |ui| {
        ui.set_width(ui.available_width());
        skin::section_title(ui, i18n::t("热重载说明"), i18n::t("网关支持的配置项"));
        ui.add_space(6.0);
        for t in [
            i18n::t("修改 config.yaml 后，供应商 / 密钥 / 模型 / 路由会自动重载，无需重启。"),
            i18n::t("密钥状态（冷却、限流）在重载后保留，不会被重置。"),
            i18n::t("若配置有误，重载会失败并保留旧配置，错误写入日志。"),
        ] {
            ui.horizontal(|ui| {
                ui.label(RichText::new("•").size(11.0).color(palette.text_muted));
                ui.add(Label::new(RichText::new(t).size(11.5).color(palette.text)).wrap());
            });
        }
    });
}

