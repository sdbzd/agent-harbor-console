use crate::kernel::updater::{self, Candidate, Channel, Component, Preferences, Release};
use egui::Ui;
use std::{path::PathBuf, sync::mpsc};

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
pub struct UpdateUi {
    prefs: Preferences,
    checks: Option<mpsc::Receiver<CheckRow>>,
    results: CheckResult,
    staging: Option<mpsc::Receiver<Result<PathBuf, String>>>,
    staged: Option<PathBuf>,
    staged_candidate: Option<Candidate>,
    confirm_install: bool,
    message: Option<String>,
}
impl Default for UpdateUi {
    fn default() -> Self {
        let state = Self { prefs: Preferences::load(), checks: None, results: Vec::new(), staging: None, staged: None, staged_candidate: None, confirm_install: false, message: None };
        #[cfg(all(windows, debug_assertions))]
        if let (Some("1"), true) = (option_env!("HARBOR_BUILD_UI_FIXTURE"), std::env::args_os().any(|arg| arg == "--harbor-ui-close-fixture")) {
            let mut state = state;
            if std::env::var_os("HARBOR_CONSOLE_UPDATE_NONCE").is_none() {
                if let Err(reason) = state.seed_close_fixture() {
                    state.message = Some(format!("UI close fixture refused: {reason}"));
                }
            }
            return state;
        }
        state
    }
}
impl UpdateUi {
    #[cfg(all(windows, debug_assertions))]
    fn seed_close_fixture(&mut self) -> Result<(), String> {
        use std::{env, fs, path::Path};
        let exe = env::current_exe().and_then(|p| p.canonicalize()).map_err(|e| e.to_string())?;
        let root = exe.parent().ok_or("Missing fixture directory")?;
        let temp = env::temp_dir().canonicalize().map_err(|e| e.to_string())?;
        let label = root.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if root.parent() != Some(temp.as_path()) || !label.starts_with("harbor-ui-close-") || exe.file_name().and_then(|n| n.to_str()) != Some("fag-console.exe") {
            return Err("Must run copied fag-console.exe from a fresh harbor-ui-close-* OS temp directory".into());
        }
        for (key, name) in [("APPDATA", "profile"), ("LOCALAPPDATA", "local"), ("FAG_GATEWAY_DIR", "gateway")] {
            let p = env::var_os(key).ok_or("Missing isolation variable")?;
            if Path::new(&p).canonicalize().map_err(|e| e.to_string())? != root.join(name) {
                return Err("Profile or gateway is not isolated".into());
            }
        }
        let manifest = fs::read_to_string(root.join("fixture.txt")).map_err(|e| e.to_string())?;
        let mut values = manifest.split_whitespace();
        let tag = values.next().ok_or("Missing tag")?;
        let sha = values.next().ok_or("Missing digest")?;
        if values.next().is_some() || !crate::ready_marker::tag_ok(tag) || sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("Expected fixture.txt with one build tag and SHA-256".into());
        }
        let staged = root.join("fixture-staged.exe");
        if staged.canonicalize().map_err(|e| e.to_string())? != staged {
            return Err("Staged test file does not resolve inside fixture".into());
        }
        let size = fs::metadata(&staged).map_err(|e| e.to_string())?.len();
        if size == 0 || size > 256 * 1024 * 1024 {
            return Err("Unexpected staged fixture size".into());
        }
        let asset = updater::Asset { name: "fag-console.exe".into(), size, browser_download_url: String::new(), digest: None };
        let release = Release { tag_name: tag.into(), published_at: None, target_commitish: "isolated-fixture".into(), prerelease: true, draft: false, assets: Vec::new(), body: None };
        self.staged = Some(staged);
        self.staged_candidate = Some(Candidate { component: Component::Console, release, asset, sha256: sha.to_ascii_lowercase() });
        self.message = Some("Isolated UI close fixture. Installer still verifies the staged digest.".into());
        Ok(())
    }
    fn check(&mut self, ctx: &egui::Context) {
        self.check_using(ctx, updater::discover);
    }
    fn check_using(
        &mut self,
        ctx: &egui::Context,
        discover: impl Fn(Component) -> Result<Vec<Release>, String> + Send + Sync + 'static,
    ) {
        if self.checks.is_some() || self.staging.is_some() { return; }
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        self.checks = Some(rx);
        self.results.clear();
        self.message = None;
        std::thread::spawn(move || {
            check_repositories(discover, |row| {
                let _ = tx.send(row);
                ctx.request_repaint();
            });
        });
    }
    pub fn tick(&mut self, _ctx: &egui::Context) {
        while let Some(rx) = &self.checks {
            match rx.try_recv() {
                Ok(row) => {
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
    pub fn show(&mut self, ui: &mut Ui, core_version: Option<&str>) {
        let busy = self.checks.is_some() || self.staging.is_some();
        ui.label("软件更新 · GitHub Release");
        let mut channel = self.prefs.selected_channel();
        ui.small("仅手动检查；切换通道不会自动联网。");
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
            self.prefs.experimental = channel != Channel::Stable;
            self.results.clear();
            self.staged = None;
            self.staged_candidate = None;
            self.confirm_install = false;
            self.message = Some("通道已切换，请手动检查更新。".into());
            if let Err(e) = self.prefs.save() { self.message = Some(e); }
        }
        if ui.add_enabled(!busy && cfg!(windows), egui::Button::new("检查更新")).clicked() { self.check(ui.ctx()); }
        if self.checks.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(format!("正在从 GitHub 检查{}…", channel_name(channel)));
            });
        } else if self.staging.is_some() {
            ui.spinner();
        }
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
                    ui.label(format!("发布版本：{}  {}", candidate.release.tag_name, channel_name(channel)));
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kernel::updater::Asset;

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
    fn responsive_repository_is_visible_before_other_finishes() {
        use std::{sync::{Arc, Mutex}, time::{Duration, Instant}};
        for slow in [Component::Console, Component::Core] {
            let ctx = egui::Context::default();
            let mut ui = UpdateUi {
                prefs: Preferences { channel: Some(Channel::Test), ..Preferences::default() }, checks: None, results: Vec::new(),
                staging: None, staged: None, staged_candidate: None,
                confirm_install: false, message: None,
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
            }, |root| { egui::CentralPanel::default().show_inside(root, |root| ui.show(root, None)); });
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
