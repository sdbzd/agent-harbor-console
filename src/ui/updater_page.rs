use crate::kernel::updater::{self, AutoCoreAttempt, AutoCoreTarget, Candidate, Channel, Component, Preferences, Release};
use crate::gwsrv::CoreInstallMode;
use egui::Ui;
use std::{path::PathBuf, sync::mpsc, time::{Duration, Instant}};

type CheckRow = (Component, Result<Vec<Release>, String>);
type CheckResult = Vec<CheckRow>;

fn check_repositories(
    discover: impl Fn(Component) -> Result<Vec<Release>, String> + Sync,
    publish: impl Fn(CheckRow) + Sync,
) {
    std::thread::scope(|scope| {
        for component in [Component::Console, Component::Core] {
            let discover = &discover;
            let publish = &publish;
            scope.spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| discover(component)))
                    .unwrap_or_else(|_| Err("更新检查任务异常退出".into()));
                publish((component, result));
            });
        }
    });
}

fn channel_name(channel: Channel) -> &'static str {
    match channel {
        Channel::Stable => "正式版",
        Channel::Preview => "预览版（含 RC）",
        Channel::Test => "测试版",
    }
}

// Describe the verified download itself, not the current discovery channel.
fn staged_identity(candidate: &Candidate) -> String {
    let component = match candidate.component { Component::Console => "Console", Component::Core => "Harbor Core" };
    let channel = [Channel::Stable, Channel::Preview, Channel::Test].into_iter()
        .find(|lane| lane.accepts(&candidate.release));
    format!("已校验下载包：{} · {} · {}", component, candidate.release.tag_name,
        channel.map(channel_name).unwrap_or("通道未确认"))
}

fn same_download_identity(a: &Candidate, b: &Candidate) -> bool {
    a.component == b.component && a.release.tag_name == b.release.tag_name &&
        a.asset.name == b.asset.name && a.asset.size == b.asset.size && a.sha256 == b.sha256
}

fn empty_status(component: Component, releases: &[Release], channel: Channel) -> &'static str {
    // Called only when no newer eligible candidate was found. Ignore draft
    // tags and other channels, but distinguish them from invalid package metadata.
    if !releases.iter().any(|release| channel.accepts(release)) {
        return match channel {
            Channel::Test => "GitHub 未找到已发布的测试版。预览版（RC）及 Actions 构建不会出现在此通道。",
            _ => "GitHub 未找到此通道已发布的版本。",
        };
    }
    if updater::select_newer(component, releases, channel, None).is_some() {
        "此通道没有较新的可校验发布包。"
    } else {
        "此通道有发布，但没有符合 Windows 下载与 SHA-256 校验要求的包。"
    }
}

fn check_failure(component: Component) -> &'static str {
    match component {
        Component::Console => "未能读取 Console 的 GitHub Release。请检查到 GitHub 的网络连接后重试。",
        Component::Core => "未能读取 Harbor Core 的 GitHub Release。请检查到 GitHub 的网络连接后重试。",
    }
}
// The installer names its optional local log by appending ".update.log" to
// the exact running executable path. Metadata only: do not read log contents.
#[cfg(windows)]
fn copyable_install_log(is_file: bool, attributes: u32) -> bool {
    is_file && attributes & 0x400 == 0 // FILE_ATTRIBUTE_REPARSE_POINT
}

#[cfg(windows)]
fn install_log_path(exe: &std::path::Path) -> Option<String> {
    use std::os::windows::fs::MetadataExt;
    if !exe.is_absolute() { return None; }
    let mut name = exe.file_name()?.to_os_string();
    name.push(".update.log");
    let log = exe.with_file_name(name);
    let meta = std::fs::symlink_metadata(&log).ok()?;
    if !copyable_install_log(meta.is_file(), meta.file_attributes()) { return None; }
    Some(log.to_str()?.to_owned())
}

// This is presentation-only. It does not acquire ownership or alter automatic
// scheduling, installation eligibility, preferences, or service operations.
fn healthy_detached_core(svc: &crate::gwsrv::Svc) -> bool {
    svc.can_offer_detached_force()
}

fn auto_core_pause_notice(
    saved: Option<&AutoCoreTarget>,
    owned: Option<&AutoCoreTarget>,
    healthy_detached: bool,
) -> Option<&'static str> {
    let saved = saved?;
    match owned {
        Some(owned) if owned == saved => None,
        Some(_) => Some("已授权 · 暂停：当前 Core 不属于已授权的部署。"),
        None if healthy_detached => Some(
            "已授权 · 暂停：当前 Console 未持有运行中 Core 的私有控制；不会自动停止内核。"
        ),
        None => Some("已授权 · 暂停：Core 未就绪或当前测试版本未确认。"),
    }
}

const AUTO_CORE_CHECK_INTERVAL: Duration = Duration::from_secs(30 * 60);
enum AutoWork {
    Check(AutoCoreTarget, mpsc::Receiver<Result<Vec<Release>, String>>),
    Stage(AutoCoreTarget, Candidate, mpsc::Receiver<Result<PathBuf, String>>),
}
#[derive(Default)]
struct TestHistory {
    releases: Vec<Release>,
    last_page: u8,
    end: bool,
    error_until: Option<Instant>,
    worker: Option<mpsc::Receiver<Result<Vec<Release>, String>>>,
}
impl TestHistory {
    fn append(&mut self, rows: Vec<Release>) {
        self.last_page += 1;
        // The API page may consist entirely of non-Test rows or duplicate tags.
        self.end = rows.len() < updater::RELEASE_PAGE_SIZE;
        for row in rows {
            if !self.releases.iter().any(|seen| seen.tag_name == row.tag_name) {
                self.releases.push(row);
            }
        }
        self.error_until = None;
    }
    fn next_page(&self) -> Option<u8> {
        (self.last_page > 0 && !self.end && self.last_page < updater::MAX_HISTORY_PAGES)
            .then(|| self.last_page + 1)
    }
    fn can_load(&self) -> bool {
        self.worker.is_none() && self.next_page().is_some()
            && self.error_until.is_none_or(|until| Instant::now() >= until)
    }
    fn start(&mut self, component: Component, ctx: &egui::Context) {
        if !self.can_load() { return; }
        let page = self.next_page().unwrap();
        let (tx, rx) = mpsc::channel();
        self.worker = Some(rx);
        self.error_until = None;
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(updater::discover_history_page(component, page));
            ctx.request_repaint();
        });
    }
    fn poll(&mut self) {
        let Some(rx) = &self.worker else { return; };
        match rx.try_recv() {
            Ok(Ok(rows)) => { self.worker = None; self.append(rows); }
            Ok(Err(_)) | Err(mpsc::TryRecvError::Disconnected) => {
                self.worker = None;
                self.error_until = Some(Instant::now() + Duration::from_secs(5));
            }
            Err(mpsc::TryRecvError::Empty) => {}
        }
    }
}
fn history_slot(component: Component) -> usize {
    match component { Component::Console => 0, Component::Core => 1 }
}

pub struct UpdateUi {
    prefs: Preferences,
    checks: Option<mpsc::Receiver<CheckRow>>,
    results: CheckResult,
    history: [TestHistory; 2],
    staging: Option<mpsc::Receiver<Result<PathBuf, String>>>,
    staged: Option<PathBuf>,
    staged_candidate: Option<Candidate>,
    confirm_install: bool,
    message: Option<String>,
    install_log_notice: Option<bool>,
    auto: Option<AutoWork>,
    next_auto_check: Option<Instant>,
}
impl Default for UpdateUi {
    fn default() -> Self {
        Self { prefs: Preferences::load(), checks: None, results: Vec::new(), history: Default::default(), staging: None, staged: None, staged_candidate: None, confirm_install: false, message: None, install_log_notice: None, auto: None, next_auto_check: None }
    }
}
impl UpdateUi {
    fn check(&mut self, ctx: &egui::Context) {
        self.check_using(ctx, updater::discover);
    }
    fn check_using(
        &mut self,
        ctx: &egui::Context,
        discover: impl Fn(Component) -> Result<Vec<Release>, String> + Send + Sync + 'static,
    ) {
        if self.checks.is_some() || self.staging.is_some() || self.auto.is_some() { return; }
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        self.checks = Some(rx);
        self.results.clear();
        self.history = Default::default();
        self.message = None;
        std::thread::spawn(move || {
            check_repositories(discover, |row| {
                let _ = tx.send(row);
                ctx.request_repaint();
            });
        });
    }
    pub fn tick(&mut self, ctx: &egui::Context) {
        for history in &mut self.history {
            history.poll();
            if let Some(wait) = history.error_until.and_then(|until| until.checked_duration_since(Instant::now())) {
                if !wait.is_zero() { ctx.request_repaint_after(wait); }
            }
        }
        while let Some(rx) = &self.checks {
            match rx.try_recv() {
                Ok(row) => {
                    if self.prefs.selected_channel() == Channel::Test {
                        if let Ok(releases) = &row.1 {
                            self.history[history_slot(row.0)].append(releases.clone());
                        }
                    }
                    self.results.push(row);
                    self.results.sort_by_key(|(component, _)| *component == Component::Core);
                    if self.results.len() == 2 { self.checks = None; }
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.checks = None;
                    self.message = Some("更新检查未完成，请点击「检查更新」重试。".into());
                }
                Err(mpsc::TryRecvError::Empty) => break,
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
                Err(mpsc::TryRecvError::Disconnected) => { self.staging = None; self.message = Some("下载未完成，请重新下载。".into()); },
                _ => {}
            }
        }
    }
    pub fn tick_core_auto(&mut self, ctx: &egui::Context, current: Option<&str>, svc: &mut crate::gwsrv::Svc) {
        if self.prefs.selected_channel() != Channel::Test || self.prefs.auto_core_test.is_none() {
            self.auto = None;
            return;
        }
        let local = svc.owned_core_target();
        let scope = &self.prefs.auto_core_test;
        let can_continue = local.is_some() && &local == scope &&
            updater::current_for_channel(Component::Core, Channel::Test, current).is_some();
        if let Some(work) = self.auto.take() {
            match work {
                AutoWork::Check(target, rx) => match rx.try_recv() {
                    Err(mpsc::TryRecvError::Empty) => self.auto = Some(AutoWork::Check(target, rx)),
                    Err(mpsc::TryRecvError::Disconnected) | Ok(Err(_)) => {
                        self.message = Some("Core 测试通道自动检查失败；下次例行检查前不会反复请求。".into());
                    }
                    Ok(Ok(releases)) => {
                        let selected = updater::select_newer(Component::Core, &releases, Channel::Test, current);
                        self.results.retain(|(component, _)| *component != Component::Core);
                        self.results.push((Component::Core, Ok(releases)));
                        if let Some(candidate) = selected.filter(|c| can_continue &&
                            local.as_ref() == Some(&target) &&
                            updater::auto_core_test_eligible(&self.prefs, &target, c, current))
                        {
                            // Persist before the download to avoid hammering a bad
                            // revision after a refresh, failed install, or relaunch.
                            let previous = self.prefs.last_auto_core_attempt.replace(AutoCoreAttempt {
                                target: target.clone(), tag: candidate.release.tag_name.clone(),
                            });
                            if let Err(e) = self.prefs.save() {
                                self.prefs.last_auto_core_attempt = previous;
                                self.message = Some(format!("自动升级未开始，无法保存版本尝试记录：{e}"));
                                return;
                            }
                            let (tx, rx) = mpsc::channel();
                            let c = candidate.clone();
                            let repaint = ctx.clone();
                            std::thread::spawn(move || { let _ = tx.send(updater::stage(&c)); repaint.request_repaint(); });
                            self.auto = Some(AutoWork::Stage(target, candidate, rx));
                            self.message = Some("正在自动下载并校验 Core 测试版。".into());
                        }
                    }
                },
                AutoWork::Stage(target, candidate, rx) => match rx.try_recv() {
                    Err(mpsc::TryRecvError::Empty) => self.auto = Some(AutoWork::Stage(target, candidate, rx)),
                    Err(mpsc::TryRecvError::Disconnected) | Ok(Err(_)) => {
                        self.message = Some("Core 测试版自动下载未通过；不会自动重试同一版本，可手动下载。".into());
                    }
                    Ok(Ok(path)) => {
                        let result = if can_continue && local.as_ref() == Some(&target) &&
                            updater::core_install_eligible(&candidate, current)
                        {
                            svc.begin_core_install(candidate.clone(), path.clone(), current.unwrap().to_owned())
                        } else { Err("本机内核已变化或不再就绪，未自动安装。".into()) };
                        self.staged = Some(path);
                        self.staged_candidate = Some(candidate);
                        self.confirm_install = false;
                        self.message = Some(match result {
                            Ok(()) => "Core 测试版已完成校验并开始安装。请保留 Console，结果见服务状态。".into(),
                            Err(e) => e,
                        });
                    }
                },
            }
            return;
        }
        if can_continue && self.checks.is_none() && self.staging.is_none() &&
            self.next_auto_check.is_none_or(|next| Instant::now() >= next)
        {
            let target = local.unwrap();
            self.next_auto_check = Some(Instant::now() + AUTO_CORE_CHECK_INTERVAL);
            let (tx, rx) = mpsc::channel();
            let repaint = ctx.clone();
            std::thread::spawn(move || {
                let _ = tx.send(updater::discover(Component::Core));
                repaint.request_repaint();
            });
            self.auto = Some(AutoWork::Check(target, rx));
        }
    }

    pub fn show(&mut self, ui: &mut Ui, core_version: Option<&str>, mut svc: Option<&mut crate::gwsrv::Svc>) {
        let busy = self.checks.is_some() || self.staging.is_some() || self.auto.is_some() ||
            svc.as_ref().is_some_and(|s| s.busy());
        ui.label("软件更新 · GitHub Release");
        let mut channel = self.prefs.selected_channel();
        ui.small("默认仅手动检查；正式版、预览版和 Console 不自动升级。");
        ui.add_enabled_ui(!busy, |ui| {
            ui.horizontal_wrapped(|ui| {
                for choice in [Channel::Stable, Channel::Preview, Channel::Test] {
                    ui.radio_value(&mut channel, choice, channel_name(choice));
                }
            });
        });
        if channel != self.prefs.selected_channel() {
            self.prefs.channel = Some(channel);
            self.prefs.automatic = false;
            self.prefs.auto_core_test = None;
            self.next_auto_check = None;
            self.prefs.experimental = channel != Channel::Stable;
            self.results.clear();
            self.history = Default::default();
            self.staged = None;
            self.staged_candidate = None;
            self.confirm_install = false;
            self.message = Some("通道已切换，请手动检查更新。".into());
            if let Err(e) = self.prefs.save() { self.message = Some(e); }
        }
        if channel == Channel::Test && cfg!(windows) {
            let target = svc.as_ref().and_then(|s| s.owned_core_target())
                .filter(|_| updater::current_for_channel(Component::Core, Channel::Test, core_version).is_some());
            let before = self.prefs.auto_core_test.clone();
            let mut enabled = before.is_some();
            if ui.add_enabled(enabled || target.is_some(), egui::Checkbox::new(
                &mut enabled, "自动检查并升级由本 Console 启动的 Core 测试版",
            )).changed() {
                self.prefs.auto_core_test = if enabled { target.clone() } else { None };
                self.next_auto_check = None;
                if !enabled { self.auto = None; }
                self.message = Some(if enabled {
                    "已启用本机该部署的 Core 测试版自动升级。"
                } else {
                    "已关闭后续自动检查和安装；已开始的安装会安全完成。"
                }.into());
                if let Err(e) = self.prefs.save() {
                    if enabled { self.prefs.auto_core_test = before; }
                    self.message = Some(if enabled {
                        format!("未启用自动升级，设置保存失败：{e}")
                    } else {
                        format!("本次会话已关闭，但无法保存；请处理设置文件后再重开 Console：{e}")
                    });
                }
            }
            if let Some(notice) = auto_core_pause_notice(
                self.prefs.auto_core_test.as_ref(),
                target.as_ref(),
                svc.as_ref().is_some_and(|s| healthy_detached_core(s)),
            ) {
                ui.label(notice);
            }
            ui.small("仅此部署、仅 Console 打开时约每 30 分钟检查；先校验，再等待请求结束。同一版本自动尝试一次。");
        }
        if ui.add_enabled(!busy && cfg!(windows), egui::Button::new("检查更新")).clicked() { self.check(ui.ctx()); }
        if self.checks.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(format!("正在从 GitHub 检查{}…", channel_name(channel)));
            });
        } else if self.staging.is_some() || self.auto.is_some() {
            ui.spinner();
        }
        ui.label(format!("Console 当前版本：{}", env!("HARBOR_CONSOLE_BUILD_VERSION")));
        if let Some(sha) = env!("HARBOR_CONSOLE_BUILD_SHA").get(..12) {
            ui.small(format!("Console 构建提交：{sha}"));
        }
        ui.label(format!("Harbor 当前版本：{}", core_version.unwrap_or("未确认")));
        #[cfg(windows)]
        {
            // One explicit local metadata lookup; no shell, opening files,
            // log contents, or repeated background filesystem checks.
            let zh = crate::kernel::i18n::is_zh();
            ui.small(if zh { "本机 Console 安装日志记录安装结果与失败原因；可能是历史记录。" }
                else { "The local Console installation log records results and errors; entries may be historical." });
            if ui.add_enabled(!busy, egui::Button::new(if zh { "查找并复制上次 Console 安装日志路径" }
                else { "Find and copy last Console installation log path" })).clicked()
            {
                let path = std::env::current_exe().ok().and_then(|exe| install_log_path(&exe));
                self.install_log_notice = Some(path.is_some());
                if let Some(path) = path { ui.ctx().copy_text(path); }
            }
            if let Some(found) = self.install_log_notice {
                ui.small(match (zh, found) {
                    (true, true) => "已复制日志路径，可粘贴到资源管理器查看。",
                    (true, false) => "未找到可安全定位的上次安装日志。",
                    (false, true) => "Log path copied. Paste it into File Explorer to view.",
                    (false, false) => "No last install log could be safely located.",
                });
            }
        }
        if svc.as_ref().is_some_and(|s| s.detached_recovery_pending()) {
            ui.label("原 Core 退出未确认；未替换文件、自动升级暂停。确认原进程退出后仅恢复已校验的原版本。");
            ui.small("如停止等待，原进程可能稍后退出；需要手动检查服务状态。");
            if let Some(detail) = svc.as_ref().and_then(|s| s.last_exit.as_ref()) { ui.small(detail); }
            if ui.button("停止等待（不替换、不重启）").clicked() {
                if let Some(s) = svc.as_deref_mut() { s.abandon_detached_recovery(); }
            }
        } else if svc.as_ref().is_some_and(|s| s.core_install_busy()) {
            ui.spinner();
            ui.label("正在校验更新包并处理内核替换。请勿退出 Console。");
        }
        let mut stage = None;
        let mut load_history = None;
        let mut staged_differs_from_check = false;
        let history_busy = self.history.iter().any(|history| history.worker.is_some());
        for (component, result) in &self.results {
            ui.separator();
            ui.strong(match component { Component::Console => "Console", Component::Core => "Harbor Core" });
            let current = updater::current_for_channel(*component, channel, core_version);
            match result.as_ref().map(|releases| updater::select_newer(*component, releases, channel, current)) {
                Ok(Some(candidate)) => {
                    if *component == Component::Core {
                        ui.label(if current.is_some() {
                            "检测到同通道较新版本"
                        } else if updater::core_cross_channel_eligible(&candidate, core_version, channel) {
                            if channel == Channel::Stable { "检测到可手动从测试版升级的正式版" }
                            else { "检测到可手动从正式版升级的较新测试版" }
                        } else {
                            "可下载；当前版本未确认或与所选通道不同，不能比较新旧"
                        });
                    }
                    ui.label(format!("此次检查发现版本：{}  {}", candidate.release.tag_name, channel_name(channel)));
                    // A newer check may deliberately preserve a previously
                    // verified download. Do not imply that the install action
                    // below uses this discovery row.
                    if self.staged.is_some() && self.staged_candidate.as_ref().is_some_and(|staged|
                        staged.component == candidate.component && !same_download_identity(staged, &candidate))
                    {
                        staged_differs_from_check = true;
                    }
                    ui.label(format!("发布时间：{}", candidate.release.published_at.as_deref().unwrap_or("—")));
                    ui.label(format!("构建目标：{}", candidate.release.target_commitish));
                    if let Some(body) = &candidate.release.body {
                        egui::CollapsingHeader::new("版本说明").id_salt(component.repo()).show(ui, |ui| { ui.label(body.chars().take(4000).collect::<String>()); });
                    }
                    if ui.add_enabled(!busy, egui::Button::new("下载并校验")).clicked() { stage = Some(candidate); }
                },
                Ok(None) => {
                    if let Ok(releases) = result {
                        ui.label(empty_status(*component, releases, channel));
                    }
                },
                Err(e) => {
                    ui.label(check_failure(*component));
                    egui::CollapsingHeader::new("查看检查错误")
                        .id_salt((component.repo(), "check-error"))
                        .show(ui, |ui| { ui.label(e); });
                },
            }
            if channel == Channel::Test {
                if let Ok(releases) = result {
                    let pager = &self.history[history_slot(*component)];
                    let source = if pager.last_page == 0 { releases } else { &pager.releases };
                    egui::CollapsingHeader::new("已查看发布中的测试版")
                        .id_salt((component.repo(), "test-release-history"))
                        .show(ui, |ui| {
                            let history = updater::verified_test_history(*component, source);
                            if history.is_empty() {
                                ui.small("已查看页面中未找到具备可校验 Windows 包的已发布测试版");
                            }
                            for release in history {
                                ui.horizontal_wrapped(|ui| {
                                    ui.monospace(&release.tag_name);
                                    if updater::is_installed_test_release(release, current) {
                                        ui.strong("已安装");
                                    }
                                    ui.small(release.published_at.as_deref().unwrap_or("—"));
                                });
                            }
                            if pager.last_page == 0 {
                                ui.small("当前仅显示首页；手动检查更新后可加载更早版本。");
                            } else if pager.end {
                                ui.small(format!("已到 GitHub 返回的末页（{} 页）", pager.last_page));
                            } else if pager.next_page().is_none() {
                                ui.small(format!("已达查看上限（{} 页），可能还有更早发布。", updater::MAX_HISTORY_PAGES));
                            } else {
                                ui.small(format!("已查看 {} 页，每页最多 {} 个发布。", pager.last_page, updater::RELEASE_PAGE_SIZE));
                                if pager.worker.is_some() { ui.small("正在加载更早发布…"); }
                                if pager.error_until.is_some() { ui.small("加载失败，已保留已查看版本；可稍后重试。"); }
                                if ui.add_enabled(!busy && !history_busy && pager.can_load(), egui::Button::new("加载更早")).clicked() {
                                    load_history = Some(*component);
                                }
                            }
                        });
                }
            }
        }
        if let Some(component) = load_history.filter(|_| stage.is_none()) {
            self.history[history_slot(component)].start(component, ui.ctx());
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
                ui.strong(staged_identity(candidate));
                ui.small("下方安装操作仅针对此已校验下载包。");
                if staged_differs_from_check {
                    ui.label("此次检查发现的版本或文件与此包不同；如需安装检查发现的包，请先下载并校验。");
                }
                if candidate.component == Component::Console {
                    ui.checkbox(&mut self.confirm_install, "确认退出 Console 并安装已校验版本（保留内核运行）");
                    if svc.as_ref().is_some_and(|s| s.has_child()) {
                        ui.small("内核继续运行，但新 Console 不继承其私有控制；若已开启自动内核升级，将暂停。");
                    }
                    if ui.add_enabled(!busy && self.confirm_install, egui::Button::new("安装并重启 Console")).clicked() {
                        match updater::install_console(candidate, path) {
                            Ok(()) => ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close),
                            Err(e) => self.message = Some(e),
                        }
                    }
                } else {
                    let eligible = channel.accepts(&candidate.release) && updater::core_install_eligible(candidate, core_version);
                    let can_install = eligible && svc.as_ref().is_some_and(|s| s.can_install_core());
                    let cross_channel = updater::core_cross_channel_eligible(candidate, core_version, channel);
                    if cross_channel {
                        // A separate action, never a remembered checkbox or automatic intent.
                        self.confirm_install = false;
                        let destination = channel_name(channel);
                        if channel == Channel::Test {
                            ui.label("测试版可能不稳定。此次手动切换不会新增自动升级授权。");
                        }
                        if let Some(s) = svc.as_ref().filter(|s| s.local) {
                            ui.small(format!("目标：{}，127.0.0.1:{}；{} → {}", s.dir.display(),
                                s.port, core_version.unwrap_or("未确认"), candidate.release.tag_name));
                        }
                        if svc.as_ref().is_some_and(|s| s.can_install_core()) {
                            ui.small("跨通道升级将等待现有请求结束。安装器不覆盖配置和数据库；新版本可能迁移数据，启动失败时仅恢复已校验的旧程序，不回滚数据。");
                            if ui.add_enabled(!busy, egui::Button::new(format!("升级到{destination}（等待请求结束）"))).clicked() {
                                if let (Some(s), Some(current)) = (svc.as_deref_mut(), core_version) {
                                    self.message = Some(match s.begin_core_cross_channel(candidate.clone(), path.clone(), current.to_owned(), channel) {
                                        Ok(()) => format!("已开始升级{destination}，结果见服务状态。"),
                                        Err(e) => e,
                                    });
                                }
                            }
                        } else if svc.as_ref().is_some_and(|s| s.can_offer_detached_force()) {
                            ui.label("当前本机 Core 不受此 Console 私有控制。此操作会中断请求，不会自动触发。");
                            ui.small("点击即授权强杀所选 EXE 与独占端口对应的进程；以所选目录重启。若原进程使用其他目录，请勿点击。");
                            ui.small("安装器不覆盖配置和数据库；新版本可能迁移数据，启动失败时仅恢复已校验的旧程序，不回滚数据。");
                            if ui.add_enabled(!busy, egui::Button::new(format!("强杀并升级到{destination}（中断请求）")))
                                .on_hover_text("只有已确认进程、配置和两个安装文件才会替换；启动失败时仅恢复已校验的旧程序，不回滚数据。").clicked()
                            {
                                if let (Some(s), Some(current)) = (svc.as_deref_mut(), core_version) {
                                    self.message = Some(match s.begin_detached_core_cross_channel(candidate.clone(), path.clone(), current.to_owned(), channel) {
                                        Ok(()) => format!("已开始校验并处理{destination}强杀升级，结果见服务状态。"),
                                        Err(e) => e,
                                    });
                                }
                            }
                        } else if !svc.as_ref().is_some_and(|s| s.core_install_busy()) {
                            ui.label("仅下载：尚未确认符合条件的本机运行目标，不能跨通道替换。");
                        }
                    } else if can_install {
                        ui.checkbox(&mut self.confirm_install, "确认更新本机 Core（先等待现有请求结束，保留配置和数据库）");
                        let mode = ui.horizontal_wrapped(|ui| {
                            let drain = ui.add_enabled(!busy && self.confirm_install,
                                egui::Button::new("安装并重启 Core")).clicked();
                            let force = channel == Channel::Test && Channel::Test.accepts(&candidate.release) &&
                                ui.add_enabled(!busy, egui::Button::new("强杀并替换（中断请求）"))
                                    .on_hover_text("重新校验后，只结束本 Console 启动的 Core。正在进行的请求会中断；此操作不会自动触发。")
                                    .clicked();
                            if force { Some(CoreInstallMode::Force) }
                            else if drain { Some(CoreInstallMode::Drain) } else { None }
                        }).inner;
                        if let (Some(mode), Some(s), Some(current)) = (mode, svc.as_deref_mut(), core_version) {
                            match s.begin_core_install_mode(candidate.clone(), path.clone(), current.to_owned(), mode) {
                                Ok(()) => {
                                    self.confirm_install = false;
                                    self.message = Some("内核安装已开始。结果将在服务状态栏显示。".into());
                                }
                                Err(e) => self.message = Some(e),
                            }
                        }
                    } else if !svc.as_ref().is_some_and(|s| s.core_install_busy()) {
                        self.confirm_install = false;
                        let detached_offer = eligible && channel == Channel::Test &&
                            Channel::Test.accepts(&candidate.release) &&
                            svc.as_ref().is_some_and(|s| s.can_offer_detached_force());
                        if detached_offer {
                            ui.label("当前本机 Core 未受此 Console 私有控制；仅支持显式 Test 强杀替换，自动升级仍暂停。");
                            if let Some(s) = svc.as_ref() {
                                ui.small(format!("目标：{}，127.0.0.1:{}；{} → {}", s.dir.display(),
                                    s.port, core_version.unwrap_or("未确认"), candidate.release.tag_name));
                            }
                            ui.small("点击即授权停止匹配所选 EXE 与独占端口的进程，并以所选目录的配置重启；若原进程使用其他目录，请勿点击。");
                            if ui.add_enabled(!busy, egui::Button::new("强杀并替换（中断请求）"))
                                .on_hover_text("先锁定配置及已校验文件，再验证原进程 HANDLE；无法安全确认则拒绝，不会自动触发。")
                                .clicked()
                            {
                                if let (Some(s), Some(current)) = (svc.as_deref_mut(), core_version) {
                                    match s.begin_detached_core_install(candidate.clone(), path.clone(), current.to_owned()) {
                                        Ok(()) => self.message = Some("已开始校验并处理显式强杀替换，结果见服务状态。".into()),
                                        Err(e) => self.message = Some(e),
                                    }
                                }
                            }
                        } else {
                            ui.label(if !eligible {
                                "仅下载：须确认当前运行版本，且须满足所选通道的较新版本规则。"
                            } else if cfg!(windows) && svc.as_ref().is_some_and(|s| healthy_detached_core(s)) {
                                "仅下载：运行中的本机 Core 不受当前 Console 私有控制。"
                            } else {
                                "仅下载：外部启动或不支持排空协议的 Core 不会被 Console 停止。"
                            });
                            if eligible && cfg!(windows) && svc.as_ref().is_some_and(|s| healthy_detached_core(s)) {
                                ui.small("如确认为所选本机部署，可在「后端服务」手动重启后端（会中断请求），恢复控制后再安装。");
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kernel::updater::Asset;

    #[cfg(windows)]
    #[test]
    fn install_log_copy_target_is_exact_sibling_and_metadata_only() {
        use std::fs;
        struct Temp(PathBuf);
        impl Drop for Temp {
            fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
        }
        let root = std::env::temp_dir().join(format!("harbor-install-log-fixture-{}-{}",
            std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        fs::create_dir(&root).unwrap();
        let root = Temp(root);
        let dir = root.0.join("中文 with spaces");
        fs::create_dir(&dir).unwrap();
        let exe = dir.join("renamed Console.exe");
        fs::write(&exe, b"synthetic executable path").unwrap();
        let wrong = exe.with_extension("update.log");
        fs::write(&wrong, b"not the installer log").unwrap();
        assert_eq!(install_log_path(&exe), None); // missing exact appended suffix
        assert_eq!(install_log_path(std::path::Path::new("relative.exe")), None);
        let exact = dir.join("renamed Console.exe.update.log");
        fs::create_dir(&exact).unwrap();
        assert_eq!(install_log_path(&exe), None); // not a file
        fs::remove_dir(&exact).unwrap();
        let bytes = b"synthetic install log; never read by helper";
        fs::write(&exact, bytes).unwrap();
        assert_eq!(install_log_path(&exe).as_deref(), Some(exact.to_str().unwrap()));
        assert_eq!(fs::read(&exact).unwrap().as_slice(), bytes);
        assert_eq!(fs::read(&wrong).unwrap().as_slice(), b"not the installer log");
    }

    #[cfg(windows)]
    #[test]
    fn install_log_copy_refuses_reparse_or_non_file() {
        assert!(copyable_install_log(true, 0x20)); // ordinary archive file
        assert!(!copyable_install_log(false, 0x10)); // directory
        assert!(!copyable_install_log(true, 0x400 | 0x20)); // reparse file
        assert!(!copyable_install_log(false, 0x400)); // non-file link
    }

    fn test_release(tag: &str, prerelease: bool, draft: bool, digest: Option<String>) -> Release {
        let name = "fag-console.exe";
        Release {
            tag_name: tag.into(), published_at: None, target_commitish: "test".into(),
            prerelease, draft, body: None,
            assets: vec![Asset {
                name: name.into(), size: 1, digest,
                browser_download_url: format!("https://github.com/sdbzd/agent-harbor-console/releases/download/{tag}/{name}"),
            }],
        }
    }

    fn collected(discover: impl Fn(Component) -> Result<Vec<Release>, String> + Sync) -> CheckResult {
        let rows = std::sync::Mutex::new(Vec::new());
        check_repositories(discover, |row| rows.lock().unwrap().push(row));
        let mut rows = rows.into_inner().unwrap();
        rows.sort_by_key(|(component, _)| *component == Component::Core);
        rows
    }

    #[test]
    fn staged_identity_is_distinct_from_latest_check_and_selection() {
        // Future tags keep this local fixture independent of the CI build tag.
        // No actual download, preference mutation on disk, or install click.
        let older_tag = "v9999.0.0-test.1";
        let newer_tag = "v9999.0.0-test.2";
        let digest = Some(format!("sha256:{}", "a".repeat(64)));
        let older = test_release(older_tag, true, false, digest.clone());
        let latest = test_release(newer_tag, true, false, digest.clone());
        let asset = older.assets[0].clone();
        let older = Candidate { component: Component::Console, release: older, asset, sha256: "a".repeat(64) };
        let path = PathBuf::from("synthetic-download/fag-console.exe");
        let mut update = UpdateUi {
            prefs: Preferences { channel: Some(Channel::Test), ..Preferences::default() },
            checks: None, results: vec![(Component::Console, Ok(vec![latest]))], history: Default::default(),
            staging: None, staged: Some(path.clone()), staged_candidate: Some(older.clone()),
            confirm_install: true, message: None, install_log_notice: None, auto: None, next_auto_check: None,
        };
        let ctx = egui::Context::default();
        fn has_text(shape: &egui::Shape, text: &str) -> bool {
            match shape {
                egui::Shape::Text(t) => t.galley.text().contains(text),
                egui::Shape::Vec(xs) => xs.iter().any(|x| has_text(x, text)),
                _ => false,
            }
        }
        let render = |update: &mut UpdateUi| ctx.run_ui(egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1100.0))),
            ..Default::default()
        }, |root| {
            egui::CentralPanel::default().show_inside(root, |root| update.show(root, None, None));
        });
        let frame = render(&mut update);
        let visible = |text: &str| frame.shapes.iter().any(|x| has_text(&x.shape, text));
        assert!(visible("此次检查发现版本：v9999.0.0-test.2"));
        assert!(visible("已校验下载包：Console · v9999.0.0-test.1 · 测试版"));
        assert!(visible("此次检查发现的版本或文件与此包不同"));
        assert!(visible("安装并重启 Console"));
        assert_eq!(update.staged.as_ref(), Some(&path));
        assert!(same_download_identity(update.staged_candidate.as_ref().unwrap(), &older) && update.confirm_install);

        // Same artifact: no misleading mismatch warning. A changed digest on
        // the same tag is a different verified file, not necessarily newer.
        update.results = vec![(Component::Console, Ok(vec![older.release.clone()]))];
        let frame = render(&mut update);
        assert!(!frame.shapes.iter().any(|x| has_text(&x.shape, "此次检查发现的版本或文件与此包不同")));
        let mut changed = older.clone();
        changed.sha256 = "b".repeat(64);
        assert!(!same_download_identity(&older, &changed));
        let mut other = older.clone();
        other.component = Component::Core;
        assert!(!same_download_identity(&older, &other));

        // A failed/incomplete stage can still retain the selected candidate;
        // without a verified path it must not appear as a staged download.
        update.staged = None;
        let frame = render(&mut update);
        assert!(!frame.shapes.iter().any(|x| has_text(&x.shape, "已校验下载包：")));
        assert!(!frame.shapes.iter().any(|x| has_text(&x.shape, "此次检查发现的版本或文件与此包不同")));

        // Simulate the view state after the existing channel-change reset,
        // without invoking preference persistence or changing its behavior.
        update.prefs.channel = Some(Channel::Stable);
        update.staged_candidate = None;
        update.confirm_install = false;
        update.results = vec![(Component::Console, Ok(vec![test_release("v9999.0.0", false, false, digest)]))];
        let frame = render(&mut update);
        assert!(frame.shapes.iter().any(|x| has_text(&x.shape, "此次检查发现版本：v9999.0.0")));
        assert!(!frame.shapes.iter().any(|x| has_text(&x.shape, "已校验下载包：")));
        assert!(!frame.shapes.iter().any(|x| has_text(&x.shape, "安装并重启 Console")));

        // The staged channel label comes from the release, never the radio
        // selection; component and stable/test distinctions are explicit.
        assert!(staged_identity(&older).ends_with("测试版"));
        let stable_tag = "v9999.0.0";
        let name = format!("agent-harbor-{stable_tag}-windows-x64-portable.zip");
        let asset = Asset {
            name: name.clone(), size: 1, digest: Some(format!("sha256:{}", "a".repeat(64))),
            browser_download_url: format!("https://github.com/sdbzd/agent-harbor/releases/download/{stable_tag}/{name}"),
        };
        let mut release = test_release(stable_tag, false, false, asset.digest.clone());
        release.assets = vec![asset.clone()];
        let stable = Candidate { component: Component::Core, asset, release, sha256: "a".repeat(64) };
        assert_eq!(staged_identity(&stable), "已校验下载包：Harbor Core · v9999.0.0 · 正式版");
    }

    #[test]
    fn saved_auto_scope_notice_distinguishes_detach_mismatch_and_unready() {
        let saved = AutoCoreTarget { dir: PathBuf::from("fixture-a"), port: 12345 };
        let other = AutoCoreTarget { dir: PathBuf::from("fixture-b"), port: 12346 };
        assert_eq!(auto_core_pause_notice(None, None, true), None);
        assert_eq!(auto_core_pause_notice(Some(&saved), Some(&saved), false), None);
        assert!(auto_core_pause_notice(Some(&saved), Some(&other), false).unwrap().contains("不属于已授权"));
        assert!(auto_core_pause_notice(Some(&saved), None, true).unwrap().contains("未持有"));
        assert!(auto_core_pause_notice(Some(&saved), None, false).unwrap().contains("未就绪"));
    }

    #[cfg(windows)]
    #[test]
    fn healthy_detached_core_shows_pause_and_manual_force_without_auto_rights() {
        // The directory is intentionally not created. No spawned process,
        // preference write, network request or service action in this UI fixture.
        let root = std::env::temp_dir().join(format!("harbor-ui-paused-fixture-{}", std::process::id()));
        assert!(!root.exists());
        let scope = AutoCoreTarget { dir: root.clone(), port: 12345 };
        let mut svc = crate::gwsrv::Svc::new(root.clone());
        svc.port = scope.port;
        svc.exe = Some(root.join("free-agent-gateway.exe"));
        svc.local = true;
        svc.running = true;
        svc.api_ok = true;
        assert!(healthy_detached_core(&svc));
        assert!(!svc.can_install_core());
        assert!(svc.owned_core_target().is_none());

        let tag = "v0.3.2-test.9";
        let name = format!("agent-harbor-{tag}-windows-x64-portable.zip");
        let asset = Asset {
            name: name.clone(), size: 1,
            browser_download_url: format!("https://github.com/sdbzd/agent-harbor/releases/download/{tag}/{name}"),
            digest: Some(format!("sha256:{}", "a".repeat(64))),
        };
        let release = Release {
            tag_name: tag.into(), published_at: None, target_commitish: "fixture".into(),
            prerelease: true, draft: false, assets: vec![asset.clone()], body: None,
        };
        let candidate = Candidate { component: Component::Core, release: release.clone(), asset, sha256: "a".repeat(64) };
        let current = Some("0.3.2-test.8");
        assert!(updater::core_install_eligible(&candidate, current));
        let mut update = UpdateUi {
            prefs: Preferences { channel: Some(Channel::Test), auto_core_test: Some(scope.clone()), ..Preferences::default() },
            checks: None, results: vec![(Component::Core, Ok(vec![release]))], history: Default::default(),
            staging: None, staged: Some(root.join(name)), staged_candidate: Some(candidate),
            confirm_install: false, message: None, install_log_notice: None, auto: None, next_auto_check: None,
        };
        let ctx = egui::Context::default();
        update.tick_core_auto(&ctx, current, &mut svc);
        assert!(update.auto.is_none() && update.next_auto_check.is_none());
        fn has_text(shape: &egui::Shape, text: &str) -> bool {
            match shape {
                egui::Shape::Text(t) => t.galley.text().contains(text),
                egui::Shape::Vec(xs) => xs.iter().any(|x| has_text(x, text)),
                _ => false,
            }
        }
        for width in [1600.0, 900.0] {
            let frame = ctx.run_ui(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 1100.0))),
                ..Default::default()
            }, |root| {
                egui::CentralPanel::default().show_inside(root, |root| update.show(root, current, Some(&mut svc)));
            });
            let visible = |text: &str| frame.shapes.iter().any(|x| has_text(&x.shape, text));
            assert!(visible("已授权 · 暂停"));
            assert!(visible("仅支持显式 Test 强杀替换"));
            assert!(visible("强杀并替换（中断请求）"));
            assert!(!visible("安装并重启 Core"));
        }
        assert_eq!(update.prefs.auto_core_test.as_ref(), Some(&scope));
        assert!(update.auto.is_none() && update.next_auto_check.is_none());
        assert!(!svc.has_child() && !svc.busy());
        svc.local = false;
        let frame = ctx.run_ui(egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 1100.0))),
            ..Default::default()
        }, |root| {
            egui::CentralPanel::default().show_inside(root, |root| update.show(root, current, Some(&mut svc)));
        });
        assert!(!frame.shapes.iter().any(|x| has_text(&x.shape, "强杀并替换（中断请求）")));
        assert!(!svc.can_offer_detached_force() && !svc.can_install_core());

        // Explicit Stable migration appears only after selection + verification,
        // and never uses the ordinary Test force control or automatic updater.
        svc.local = true;
        let tag = "v0.3.2";
        let name = format!("agent-harbor-{tag}-windows-x64-portable.zip");
        let asset = Asset {
            name: name.clone(), size: 1,
            browser_download_url: format!("https://github.com/sdbzd/agent-harbor/releases/download/{tag}/{name}"),
            digest: Some(format!("sha256:{}", "a".repeat(64))),
        };
        let release = Release {
            tag_name: tag.into(), published_at: Some("2026-12-23T00:00:00Z".into()),
            target_commitish: "fixture".into(), prerelease: false, draft: false,
            assets: vec![asset.clone()], body: None,
        };
        let candidate = Candidate { component: Component::Core, release: release.clone(), asset, sha256: "a".repeat(64) };
        update.prefs.channel = Some(Channel::Stable);
        update.prefs.auto_core_test = None;
        update.results = vec![(Component::Core, Ok(vec![release]))];
        update.staged = Some(root.join(name));
        update.staged_candidate = Some(candidate);
        update.tick_core_auto(&ctx, current, &mut svc);
        for width in [1600.0, 900.0] {
            let frame = ctx.run_ui(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 1100.0))),
                ..Default::default()
            }, |root| {
                egui::CentralPanel::default().show_inside(root, |root| update.show(root, current, Some(&mut svc)));
            });
            let visible = |text: &str| frame.shapes.iter().any(|x| has_text(&x.shape, text));
            assert!(visible("强杀并升级到正式版（中断请求）"));
            assert!(!visible("强杀并替换（中断请求）") && !visible("升级到正式版（等待请求结束）"));
        }
        assert!(update.auto.is_none() && update.prefs.auto_core_test.is_none());
        for (local, version, selected) in [
            (false, current, Channel::Stable),
            (true, Some("0.3.3-test.1"), Channel::Stable),
            (true, current, Channel::Test),
        ] {
            svc.local = local;
            update.prefs.channel = Some(selected);
            let frame = ctx.run_ui(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 1100.0))),
                ..Default::default()
            }, |root| {
                egui::CentralPanel::default().show_inside(root, |root| update.show(root, version, Some(&mut svc)));
            });
            assert!(!frame.shapes.iter().any(|x| has_text(&x.shape, "强杀并升级到正式版（中断请求）")));
            assert!(!svc.busy() && !svc.has_child());
        }
        // Newer Test migration must also be explicit, visible only for the
        // selected Test channel and never schedule an automatic cross-channel.
        svc.local = true;
        let tag = "v0.3.3-test.1";
        let name = format!("agent-harbor-{tag}-windows-x64-portable.zip");
        let asset = Asset {
            name: name.clone(), size: 1,
            browser_download_url: format!("https://github.com/sdbzd/agent-harbor/releases/download/{tag}/{name}"),
            digest: Some(format!("sha256:{}", "a".repeat(64))),
        };
        let release = Release {
            tag_name: tag.into(), published_at: Some("2026-12-23T00:00:00Z".into()),
            target_commitish: "fixture".into(), prerelease: true, draft: false,
            assets: vec![asset.clone()], body: None,
        };
        update.prefs.channel = Some(Channel::Test);
        update.prefs.auto_core_test = None;
        update.results = vec![(Component::Core, Ok(vec![release.clone()]))];
        update.staged = Some(root.join(name));
        update.staged_candidate = Some(Candidate { component: Component::Core, release, asset, sha256: "a".repeat(64) });
        let stable_current = Some("0.3.2");
        update.tick_core_auto(&ctx, stable_current, &mut svc);
        for width in [1600.0, 900.0] {
            let frame = ctx.run_ui(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 1100.0))),
                ..Default::default()
            }, |root| {
                egui::CentralPanel::default().show_inside(root, |root| update.show(root, stable_current, Some(&mut svc)));
            });
            let visible = |text: &str| frame.shapes.iter().any(|x| has_text(&x.shape, text));
            assert!(visible("强杀并升级到测试版（中断请求）"));
            assert!(visible("测试版可能不稳定"));
            assert!(!visible("强杀并替换（中断请求）") && !visible("升级到测试版（等待请求结束）"));
        }
        assert!(update.auto.is_none() && update.prefs.auto_core_test.is_none());
        for (local, version, selected) in [
            (false, stable_current, Channel::Test),
            (true, Some("0.3.3"), Channel::Test),
            (true, stable_current, Channel::Stable),
        ] {
            svc.local = local;
            update.prefs.channel = Some(selected);
            let frame = ctx.run_ui(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 1100.0))),
                ..Default::default()
            }, |root| {
                egui::CentralPanel::default().show_inside(root, |root| update.show(root, version, Some(&mut svc)));
            });
            assert!(!frame.shapes.iter().any(|x| has_text(&x.shape, "强杀并升级到测试版（中断请求）")));
            assert!(!svc.busy() && !svc.has_child());
        }
        assert!(!root.exists());
    }

    #[test]
    fn manual_check_starts_both_fetches_once_and_keeps_each_result() {
        let arrivals = (std::sync::Mutex::new(Vec::new()), std::sync::Condvar::new());
        let rows = collected(|component| {
            let (lock, ready) = &arrivals;
            let mut seen = lock.lock().unwrap();
            seen.push(component);
            ready.notify_all();
            let (seen, _) = ready.wait_timeout_while(seen, std::time::Duration::from_secs(3),
                |v| v.len() < 2).unwrap();
            if seen.len() != 2 {
                return Err("second fetch was not started".into());
            }
            match component {
                Component::Console => Ok(vec![]),
                Component::Core => Err("simulated Core timeout".into()),
            }
        });
        let seen = arrivals.0.into_inner().unwrap();
        assert_eq!(seen.len(), 2);
        assert_eq!(seen.iter().filter(|c| **c == Component::Console).count(), 1);
        assert_eq!(seen.iter().filter(|c| **c == Component::Core).count(), 1);
        assert!(matches!(&rows[0], (Component::Console, Ok(rows)) if rows.is_empty()));
        assert!(matches!(&rows[1], (Component::Core, Err(err)) if err == "simulated Core timeout"));
    }

    #[test]
    fn worker_panic_does_not_hide_the_other_repo_result() {
        let rows = collected(|component| match component {
            Component::Console => panic!("synthetic worker exit"),
            Component::Core => Ok(vec![]),
        });
        assert!(matches!(&rows[0], (Component::Console, Err(_))));
        assert!(matches!(&rows[1], (Component::Core, Ok(rows)) if rows.is_empty()));
    }


    #[test]
    fn history_advances_on_success_only_and_ends_on_raw_short_page() {
        let mut history = TestHistory::default();
        assert_eq!(history.next_page(), None);
        let row = test_release("v0.1.0-test.1", true, false, None);
        history.append(vec![row.clone(); updater::RELEASE_PAGE_SIZE]);
        assert_eq!(history.releases.len(), 1);
        assert_eq!(history.next_page(), Some(2));
        let (tx, rx) = mpsc::channel();
        history.worker = Some(rx);
        tx.send(Err("mock rate limit".into())).unwrap();
        history.poll();
        assert_eq!(history.releases.len(), 1);
        assert_eq!(history.next_page(), Some(2));
        assert!(!history.can_load());
        history.append(vec![row]);
        assert_eq!(history.releases.len(), 1);
        assert_eq!(history.last_page, 2);
        assert!(history.end);
        assert_eq!(history.next_page(), None);
    }

    #[test]
    fn full_history_at_cap_does_not_claim_end() {
        let mut history = TestHistory::default();
        let row = test_release("v0.1.0-test.1", true, false, None);
        for _ in 0..updater::MAX_HISTORY_PAGES {
            history.append(vec![row.clone(); updater::RELEASE_PAGE_SIZE]);
        }
        assert_eq!(history.last_page, updater::MAX_HISTORY_PAGES);
        assert!(!history.end);
        assert_eq!(history.next_page(), None);
    }

    #[test]
    fn responsive_repository_is_visible_before_other_finishes() {
        use std::{sync::{Arc, Mutex}, time::{Duration, Instant}};
        for slow in [Component::Console, Component::Core] {
            let ctx = egui::Context::default();
            let mut ui = UpdateUi {
                prefs: Preferences { channel: Some(Channel::Test), ..Preferences::default() }, checks: None, results: Vec::new(), history: Default::default(),
                staging: None, staged: None, staged_candidate: None,
                confirm_install: false, message: None, install_log_notice: None, auto: None, next_auto_check: None,
            };
            let calls = Arc::new(Mutex::new(Vec::new()));
            let count = calls.clone();
            let (arrived, fast_returning) = mpsc::channel();
            let (release, hold) = mpsc::channel();
            let hold = Mutex::new(hold);
            ui.check_using(&ctx, move |component| {
                count.lock().unwrap().push(component);
                if component == slow {
                    hold.lock().unwrap().recv_timeout(Duration::from_secs(5)).unwrap();
                    Err("simulated timeout".into())
                } else {
                    arrived.send(()).unwrap();
                    Ok(vec![])
                }
            });
            // Repeated checks must not launch a second pair.
            ui.check_using(&ctx, |_| panic!("duplicate manual check"));
            fast_returning.recv_timeout(Duration::from_secs(2)).unwrap();
            let deadline = Instant::now() + Duration::from_millis(500);
            while ui.results.is_empty() && Instant::now() < deadline {
                ui.tick(&ctx);
                std::thread::yield_now();
            }
            let early = matches!(ui.results.as_slice(), [(c, Ok(_))] if *c != slow);
            let checking = ui.checks.is_some();
            let frame = ctx.run_ui(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1024.0, 600.0))),
                ..Default::default()
            }, |root| { egui::CentralPanel::default().show_inside(root, |root| ui.show(root, None, None)); });
            fn has_text(shape: &egui::Shape, text: &str) -> bool {
                match shape {
                    egui::Shape::Text(t) => t.galley.text().contains(text),
                    egui::Shape::Vec(xs) => xs.iter().any(|x| has_text(x, text)),
                    _ => false,
                }
            }
            let message_visible = frame.shapes.iter().any(|x| has_text(&x.shape, "GitHub 未找到已发布的测试版"));
            let checking_visible = frame.shapes.iter().any(|x| has_text(&x.shape, "正在从 GitHub 检查测试版"));

            release.send(()).unwrap();
            let deadline = Instant::now() + Duration::from_secs(2);
            while ui.checks.is_some() && Instant::now() < deadline {
                ui.tick(&ctx);
                std::thread::yield_now();
            }
            assert!(ui.checks.is_none());
            assert_eq!(ui.results.len(), 2);
            assert!(ui.results.iter().any(|(c, v)| *c == slow && matches!(v, Err(e) if e == "simulated timeout")));
            assert_eq!(calls.lock().unwrap().len(), 2);
            assert!(early && checking && message_visible && checking_visible, "ready repository must be visible before slow one returns");
        }
    }

    #[test]
    fn distinguishes_missing_test_release_from_invalid_package_and_already_current() {
        let component = Component::Console;
        let test = Channel::Test;
        let digest = Some(format!("sha256:{}", "a".repeat(64)));
        let tag = "v0.1.0-test.20";
        let preview = test_release("v0.1.0-rc.3", true, false, digest.clone());
        let draft_test = test_release(tag, true, true, digest.clone());
        let wrong_kind = test_release(tag, false, false, digest.clone());
        let bad = test_release(tag, true, false, None);
        let good = test_release(tag, true, false, digest);
        assert_eq!(channel_name(Channel::Preview), "预览版（含 RC）");
        assert_eq!(channel_name(test), "测试版");
        for releases in [vec![], vec![preview, draft_test, wrong_kind]] {
            assert!(updater::select_newer(component, &releases, test, Some(tag)).is_none());
            assert!(empty_status(component, &releases, test).contains("未找到已发布的测试版"));
        }
        assert!(updater::select_newer(component, std::slice::from_ref(&bad), test, None).is_none());
        assert!(empty_status(component, &[bad], test).contains("SHA-256"));
        assert!(updater::select_newer(component, std::slice::from_ref(&good), test, Some(tag)).is_none());
        assert!(empty_status(component, std::slice::from_ref(&good), test).contains("没有较新"));
        assert!(updater::select_newer(component, &[good], test, Some("v0.1.0-test.19")).is_some());
        assert!(check_failure(Component::Console).contains("Console"));
        assert!(check_failure(Component::Core).contains("Harbor Core"));
    }
}


// A fully in-memory, idle updater for synthetic Settings paint tests. Keeping
// it test-only avoids reading/writing persisted preferences or starting a check.
#[cfg(test)]
pub(crate) fn idle_paint_fixture() -> UpdateUi {
    UpdateUi {
        prefs: Preferences { channel: Some(Channel::Stable), ..Preferences::default() },
        checks: None, results: Vec::new(), history: Default::default(), staging: None,
        staged: None, staged_candidate: None, confirm_install: false, message: None,
        install_log_notice: None, auto: None, next_auto_check: None,
    }
}
