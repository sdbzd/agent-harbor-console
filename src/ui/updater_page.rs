use crate::kernel::updater::{self, Candidate, Channel, Component, Preferences, Release};
use egui::Ui;
use std::{path::PathBuf, sync::mpsc};

type CheckResult = Vec<(Component, Result<Vec<Release>, String>)>;
pub struct UpdateUi {
    prefs: Preferences,
    checks: Option<mpsc::Receiver<CheckResult>>,
    results: CheckResult,
    staging: Option<mpsc::Receiver<Result<PathBuf, String>>>,
    staged: Option<PathBuf>,
    staged_candidate: Option<Candidate>,
    confirm_install: bool,
    message: Option<String>,
}
impl Default for UpdateUi {
    fn default() -> Self {
        Self { prefs: Preferences::load(), checks: None, results: Vec::new(), staging: None, staged: None, staged_candidate: None, confirm_install: false, message: None }
    }
}
impl UpdateUi {
    fn check(&mut self, ctx: &egui::Context) {
        if self.checks.is_some() || self.staging.is_some() { return; }
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        self.checks = Some(rx);
        self.results.clear();
        std::thread::spawn(move || {
            let rows = [Component::Console, Component::Core].into_iter()
                .map(|component| (component, updater::discover(component))).collect();
            let _ = tx.send(rows);
            ctx.request_repaint();
        });
    }
    pub fn tick(&mut self, _ctx: &egui::Context) {
        if let Some(rx) = &self.checks {
            match rx.try_recv() {
                Ok(rows) => { self.results = rows; self.checks = None; },
                Err(mpsc::TryRecvError::Disconnected) => { self.checks = None; self.message = Some("Update check worker stopped".into()); },
                _ => {}
            }
        }
        if let Some(rx) = &self.staging {
            match rx.try_recv() {
                Ok(result) => {
                    self.staging = None;
                    match result {
                        Ok(path) => { self.message = Some("下载完成，SHA-256 校验通过".into()); self.staged = Some(path); },
                        Err(e) => self.message = Some(e),
                    }
                },
                Err(mpsc::TryRecvError::Disconnected) => { self.staging = None; self.message = Some("Download worker stopped".into()); },
                _ => {}
            }
        }
    }
    pub fn show(&mut self, ui: &mut Ui, core_version: Option<&str>) {
        let busy = self.checks.is_some() || self.staging.is_some();
        ui.label("软件更新 · GitHub Release");
        let mut channel = self.prefs.selected_channel();
        ui.small("仅手动检查；切换通道不会自动联网。");
        ui.add_enabled_ui(!busy, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.radio_value(&mut channel, Channel::Stable, "正式版");
                ui.radio_value(&mut channel, Channel::Preview, "预览版（含 RC）");
                ui.radio_value(&mut channel, Channel::Test, "测试版");
            });
        });
        if channel != self.prefs.selected_channel() {
            self.prefs.channel = Some(channel);
            self.prefs.automatic = false;
            self.prefs.experimental = channel != Channel::Stable;
            self.results.clear();
            self.staged = None;
            self.staged_candidate = None;
            self.confirm_install = false;
            self.message = Some("通道已切换，请手动检查更新。".into());
            if let Err(e) = self.prefs.save() { self.message = Some(e); }
        }
        if ui.add_enabled(!busy && cfg!(windows), egui::Button::new("检查更新")).clicked() { self.check(ui.ctx()); }
        if busy { ui.spinner(); }
        ui.label(format!("Console 当前版本：{}", env!("HARBOR_CONSOLE_BUILD_VERSION")));
        if let Some(sha) = env!("HARBOR_CONSOLE_BUILD_SHA").get(..12) {
            ui.small(format!("Console 构建提交：{sha}"));
        }
        ui.label(format!("Harbor 当前版本：{}", core_version.unwrap_or("未确认")));
        let mut stage = None;
        for (component, result) in &self.results {
            ui.separator();
            ui.strong(match component { Component::Console => "Console", Component::Core => "Harbor Core" });
            let current = updater::current_for_channel(*component, channel, core_version);
            match result.as_ref().map(|releases| updater::select_newer(*component, releases, channel, current)) {
                Ok(Some(candidate)) => {
                    if *component == Component::Core {
                        ui.label(if current.is_some() {
                            "检测到同通道较新版本（仅下载）"
                        } else {
                            "可下载；当前版本未确认或与所选通道不同，不能比较新旧"
                        });
                    }
                    ui.label(format!("发布版本：{}  {}", candidate.release.tag_name, if candidate.release.prerelease { "实验版" } else { "正式版" }));
                    ui.label(format!("发布时间：{}", candidate.release.published_at.as_deref().unwrap_or("—")));
                    ui.label(format!("构建目标：{}", candidate.release.target_commitish));
                    if let Some(body) = &candidate.release.body {
                        egui::CollapsingHeader::new("版本说明").id_salt(component.repo()).show(ui, |ui| { ui.label(body.chars().take(4000).collect::<String>()); });
                    }
                    if ui.add_enabled(!busy, egui::Button::new("下载并校验")).clicked() { stage = Some(candidate); }
                },
                Ok(None) => { ui.label(if current.is_some() { "此通道没有较新的可校验发布包" } else { "此通道没有可校验的发布包" }); },
                Err(e) => { ui.label(e); },
            }
        }
        if let Some(candidate) = stage {
            let (tx, rx) = mpsc::channel();
            let ctx = ui.ctx().clone();
            self.staging = Some(rx);
            self.staged = None;
            self.staged_candidate = Some(candidate.clone());
            self.confirm_install = false;
            self.message = Some("正在下载并校验…".into());
            std::thread::spawn(move || {
                let _ = tx.send(updater::stage(&candidate));
                ctx.request_repaint();
            });
        }
        if let Some(message) = &self.message { ui.label(message); }
        if let Some(path) = &self.staged {
            ui.label(format!("已校验更新包：{}", path.display()));
            if ui.button("打开下载目录").clicked() {
                if let Some(dir) = path.parent() {
                    if let Err(e) = std::process::Command::new("explorer.exe").arg(dir).spawn() { self.message = Some(e.to_string()); }
                }
            }
            if let Some(candidate) = &self.staged_candidate {
                if candidate.component == Component::Console {
                    ui.checkbox(&mut self.confirm_install, "确认退出 Console 并安装已校验版本（保留内核运行）");
                    if ui.add_enabled(!busy && self.confirm_install, egui::Button::new("安装并重启 Console")).clicked() {
                        match updater::install_console(candidate, path) {
                            Ok(()) => ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close),
                            Err(e) => self.message = Some(e),
                        }
                    }
                } else {
                    ui.label("内核自动安装尚未启用；请保留配置和数据库，待安全停机后更新。");
                }
            }
        }
    }
}
