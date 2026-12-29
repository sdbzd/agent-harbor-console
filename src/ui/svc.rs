//! 「后端服务」区块的渲染。
//!
//! 2026-11-13 内核/UI 分离：`Svc` 的进程控制逻辑在 `kernel/service.rs`，
//! 这里只负责把状态画出来，不碰任何进程操作。

use crate::kernel::i18n;
use crate::kernel::service::{Svc, SvcAction};
use crate::theme::{dot, graphite::palette_for_ui};
use crate::ui::trace_page::observation_skin as skin;
use egui::{RichText, Ui};

impl Svc {
    /// 「后端服务」区块。返回调用方需要执行的动作。
    pub fn ui(&mut self, ui: &mut Ui) -> SvcAction {
        self.scan(false);
        let p = palette_for_ui(ui);
        let mut act = SvcAction::None;
        skin::section_title(
            ui,
            i18n::t("后端服务"),
            i18n::t("控制台直接拉起 / 停止 free-agent-gateway，不必开终端"),
        );
        ui.add_space(8.0);

        let (label, color) = if self.busy() {
            (match self.operation.as_ref() {
                Some(SvcAction::Stop) => i18n::t("停止中…"),
                Some(SvcAction::InstallCore) => "内核升级中…",
                Some(SvcAction::Restart) => i18n::t("重启中…"),
                _ => i18n::t("启动中…"),
            }, p.amber)
        } else if self.starting.is_some() {
            (i18n::t("启动中…"), p.amber)
        } else if self.api_ok {
            (i18n::t("管理 API 正常"), p.green)
        } else if self.running {
            (i18n::t("端口已监听，管理 API 未就绪"), p.amber)
        } else if self.has_child() {
            (i18n::t("进程存在，服务未就绪"), p.red)
        } else if !self.checked {
            (i18n::t("检测中…"), p.text_muted)
        } else {
            (i18n::t("未检测到监听服务"), p.text_muted)
        };
        ui.horizontal_wrapped(|ui| {
            dot(ui, color, 6.0);
            ui.label(RichText::new(label).size(12.5).strong().color(color));
            ui.label(RichText::new(format!("127.0.0.1:{}", self.port))
                .size(11.5).monospace().color(p.text_muted));
            if self.busy() || self.starting.is_some() { ui.spinner(); }
        });
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            let can_stop = self.local && !self.busy() && self.exe.is_some()
                && (self.running || self.api_ok || self.has_child() || self.starting.is_some());
            let can_start = self.local && self.checked && self.exe.is_some() && !self.busy()
                && !self.running && !self.api_ok && !self.has_child() && self.starting.is_none();
            if ui.add_enabled_ui(can_start, |ui| skin::primary_button(ui, i18n::t("启动后端"))).inner.clicked() { act = SvcAction::Start; }
            if skin::outline_button_enabled(ui, i18n::t("强制停止"), can_stop).clicked() { act = SvcAction::Stop; }
            if skin::outline_button_enabled(ui, i18n::t("重启后端"), can_stop).clicked() { act = SvcAction::Restart; }
            if skin::outline_button_enabled(ui, i18n::t("重新检测"), !self.busy()).clicked() { act = SvcAction::Rescan; }
        });
        if let Some(e) = &self.last_exit {
            ui.label(RichText::new(e).small().color(p.red));
        }
        skin::muted(ui, i18n::t("停止和重启使用强制结束；外部启动的进程须匹配所选程序路径及监听端口。"));
        ui.add_space(6.0);
        if !self.local {
            ui.label(
                RichText::new(
                    i18n::t("当前指向的不是本机网关，启动 / 停止只对本机进程有效，这里已禁用。"),
                )
                .size(11.5)
                .color(p.text_muted),
            );
        }
        match &self.exe {
            Some(p) => skin::muted(ui, &i18n::tf("程序：{}", &[&p.display()])),
            None => {
                ui.label(
                    RichText::new(i18n::tf("没找到网关程序。先编译网关，或改控制台启动目录：{}", &[&self.dir.display()]))
                    .size(11.5)
                    .color(p.red),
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
        let current = self.dir.display().to_string();
        let mut apply = false;
        let dir_width = (ui.available_width() - 220.0).max(180.0).min(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(i18n::t("服务目录")).size(11.5).color(p.text_muted));
            ui.add_sized(
                [dir_width, 22.0],
                egui::TextEdit::singleline(&mut self.dir_draft)
                    .font(egui::TextStyle::Monospace)
                    .desired_width(f32::INFINITY),
            );
            if skin::outline_button_enabled(ui, i18n::t("应用"), !self.busy() && self.starting.is_none() && self.dir_draft.trim() != current).clicked() {
                apply = true;
            }
        });
        if apply && self.dir_draft.trim() != current {
            act = SvcAction::SetDir(self.dir_draft.trim().to_string());
        }
        act
    }
}
