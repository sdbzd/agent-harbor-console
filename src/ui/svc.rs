//! 「后端服务」区块的渲染。
//!
//! 2026-11-13 内核/UI 分离：`Svc` 的进程控制逻辑在 `kernel/service.rs`，
//! 这里只负责把状态画出来，不碰任何进程操作。

use crate::kernel::i18n;
use crate::kernel::service::{Svc, SvcAction};
use crate::theme::*;
use crate::widgets::{
    muted, outline_button, outline_button_enabled, primary_button_enabled, section_title,
};
use egui::{RichText, Ui};

impl Svc {
    /// 「后端服务」区块。返回调用方需要执行的动作。
    pub fn ui(&mut self, ui: &mut Ui) -> SvcAction {
        self.scan(false);
        let mut act = SvcAction::None;
        section_title(
            ui,
            i18n::t("后端服务"),
            i18n::t("控制台直接拉起 / 停止 free-agent-gateway，不必开终端"),
        );
        ui.add_space(8.0);

        ui.horizontal(|ui| {
            if self.running {
                dot(ui, GREEN, 7.0);
                ui.label(RichText::new(i18n::t("运行中")).size(12.5).strong());
            } else if self.starting.is_some() {
                dot(ui, AMBER, 7.0);
                ui.label(RichText::new(i18n::t("启动中…")).size(12.5).strong());
            } else {
                dot(ui, GRAY, 7.0);
                ui.label(RichText::new(i18n::t("已停止")).size(12.5).strong());
            }
            ui.add_space(14.0);
            ui.label(
                RichText::new(format!("127.0.0.1:{}", self.port))
                    .size(11.5)
                    .monospace()
                    .color(TEXT_MUTED),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if outline_button(ui, i18n::t("重新检测")).clicked() {
                    act = SvcAction::Rescan;
                }
                // 灰色不可点 = egui 自己的 disabled 观感，不另造样式
                let can_stop = self.local && (self.running || self.starting.is_some());
                if outline_button_enabled(ui, i18n::t("强制停止"), can_stop).clicked() {
                    act = SvcAction::Stop;
                }
                let can_start =
                    self.local && self.exe.is_some() && !self.running && self.starting.is_none();
                let start_label = if self.running {
                    i18n::t("运行中")
                } else if self.starting.is_some() {
                    i18n::t("启动中…")
                } else {
                    i18n::t("启动后端")
                };
                if primary_button_enabled(ui, start_label, can_start).clicked() {
                    act = SvcAction::Start;
                }
            });
        });
        ui.add_space(6.0);
        if !self.local {
            ui.label(
                RichText::new(
                    i18n::t("当前指向的不是本机网关，启动 / 停止只对本机进程有效，这里已禁用。"),
                )
                .size(11.5)
                .color(TEXT_MUTED),
            );
        }
        match &self.exe {
            Some(p) => muted(ui, &i18n::tf("程序：{}", &[&p.display()])),
            None => {
                ui.label(
                    RichText::new(i18n::tf("没找到网关程序。先编译网关，或改控制台启动目录：{}", &[&self.dir.display()]))
                    .size(11.5)
                    .color(RED),
                );
            }
        }
        // F4（2026-11-18 用户要求「后端服务 允许我制定目录选择后端程序」）：
        // 服务目录可改——填 gateway exe 所在目录（含 config.yaml 的那个），
        // 点「应用」后立即重扫并持久化到控制台设置，重启 console 仍生效。
        ui.add_space(4.0);
        if self.dir_draft.is_empty() {
            self.dir_draft = self.dir.display().to_string();
        }
        let before = self.dir_draft.clone();
        let mut apply = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new(i18n::t("服务目录")).size(11.5).color(TEXT_MUTED));
            ui.add_sized(
                [(ui.available_width() - 96.0).max(180.0), 22.0],
                egui::TextEdit::singleline(&mut self.dir_draft)
                    .font(egui::TextStyle::Monospace)
                    .desired_width(f32::INFINITY),
            );
            if outline_button(ui, i18n::t("应用")).clicked() {
                apply = true;
            }
        });
        if apply && self.dir_draft != before {
            act = SvcAction::SetDir(self.dir_draft.trim().to_string());
        }
        act
    }
}
