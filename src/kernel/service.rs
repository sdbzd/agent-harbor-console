//! Local gateway process lifecycle. No UI or additional dependencies.
//! TCP is a listener signal, not proof that the Gateway admin API is healthy.
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
#[cfg(windows)]
mod owned_core;
#[cfg(windows)]
use owned_core::OwnedChild as ManagedChild;
#[cfg(not(windows))]
type ManagedChild = std::process::Child;
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub const EXE_NAME: &str = "free-agent-gateway.exe";
const SCAN_INTERVAL: Duration = Duration::from_millis(1500);
const START_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum SvcAction {
    None, Start, Stop, Restart, Rescan, SetDir(String), InstallCore,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CoreInstallMode {
    Drain,
    /// Explicit Test operations and separately authorized detached cross-channel replacement.
    /// Never used by the automatic updater.
    Force,
}

#[cfg(windows)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CoreInstallIntent {
    SameChannel,
    ManualCrossChannel(crate::kernel::updater::Channel),
}

#[cfg(windows)]
impl CoreInstallIntent {
    fn permits(self, candidate: &crate::kernel::updater::Candidate, current: &str, mode: CoreInstallMode) -> bool {
        use crate::kernel::updater::{core_install_eligible, core_cross_channel_eligible, Channel};
        match self {
            Self::SameChannel => core_install_eligible(candidate, Some(current)) &&
                (mode != CoreInstallMode::Force || Channel::Test.accepts(&candidate.release)),
            Self::ManualCrossChannel(selected) => core_cross_channel_eligible(candidate, Some(current), selected),
        }
    }
}

pub fn candidates(dir: &Path) -> Vec<PathBuf> {
    [
        EXE_NAME,
        "agent-harbor.exe",
        "target/release/free-agent-gateway.exe",
        "target/debug/free-agent-gateway.exe",
    ].iter().map(|p| dir.join(p)).filter(|p| p.is_file()).collect()
}

pub fn discover(dir: &Path) -> Option<PathBuf> {
    candidates(dir).into_iter().next()
}

pub fn port_open(port: u16) -> bool {
    let a = SocketAddr::from(([127, 0, 0, 1], port));
    TcpStream::connect_timeout(&a, Duration::from_millis(400)).is_ok()
}

pub fn port_from_config(dir: &Path) -> u16 {
    std::fs::read_to_string(dir.join("config.yaml")).ok()
        .and_then(|s| serde_yaml::from_str::<serde_yaml::Value>(&s).ok())
        .and_then(|v| v["server"]["port"].as_i64())
        .and_then(|n| u16::try_from(n).ok()).filter(|&p| p != 0).unwrap_or(9000)
}

fn host_port_of(base_url: &str) -> (String, Option<u16>) {
    let Ok(url) = url::Url::parse(base_url.trim()) else {
        return (String::new(), None);
    };
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return (String::new(), None);
    }
    let Some(port) = url.port_or_known_default().filter(|&p| p != 0) else {
        return (String::new(), None);
    };
    (url.host_str().unwrap_or("").to_owned(), Some(port))
}

pub fn is_local(base_url: &str) -> bool {
    let (host, port) = host_port_of(base_url);
    // The local listener scanner actually probes IPv4 127.0.0.1.
    // Do not let other loopback addresses authorize control of that socket.
    port.is_some() && matches!(host.as_str(), "localhost" | "127.0.0.1")
}

pub fn port_of(base_url: &str, dir: &Path) -> u16 {
    // Invalid/unsupported URLs cannot authorize local service control.
    host_port_of(base_url).1.unwrap_or_else(|| port_from_config(dir))
}

fn start(exe: &Path, dir: &Path, port: u16) -> Result<ManagedChild, String> {
    if port_from_config(dir) != port {
        return Err(format!("Selected port {port} differs from config.yaml server.port; check settings"));
    }
    if !dir.join("config.yaml").is_file() {
        return Err(format!("Missing config.yaml in {}", dir.display()));
    }
    if port_open(port) { return Err(format!("Port {port} is already occupied; start cancelled")); }
    let exe = exe.canonicalize().map_err(|e| format!("Gateway executable: {e}"))?;
    let mut c = Command::new(&exe);
    // Capture startup stderr instead of discarding the reason for an early exit.
    // Truncate on each launch; the gateway's own logging remains authoritative.
    let log = std::fs::File::create(dir.join("console-gateway-startup.log"))
        .map_err(|e| format!("Cannot open gateway launch log: {e}"))?;
    let out = log.try_clone().map_err(|e| e.to_string())?;
    let dir = dir.canonicalize().map_err(|e| format!("Gateway directory: {e}"))?;
    c.current_dir(&dir).stdout(Stdio::from(out));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0000_0008 | 0x0000_0200);
        owned_core::spawn(c, exe, dir, log)
    }
    #[cfg(not(windows))]
    {
        c.stdin(Stdio::null()).stderr(Stdio::from(log));
        c.spawn().map_err(|e| format!("Gateway launch failed: {e}"))
    }
}

/// Stop an externally started gateway only when the selected executable owns
/// the configured listening port. Never terminate all processes by image name.
#[cfg(windows)]
fn stop_external(exe: &Path, port: u16) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    let script = r#"
$ErrorActionPreference = 'Stop'
$expected = [IO.Path]::GetFullPath($env:HARBOR_CONSOLE_EXE)
$owners = @(Get-NetTCPConnection -LocalPort ([int]$env:HARBOR_CONSOLE_PORT) -State Listen | Select-Object -ExpandProperty OwningProcess -Unique)
if ($owners.Count -ne 1) { throw 'Cannot identify exactly one listening process' }
$target = Get-Process -Id $owners[0]
if (-not $target.Path -or -not [string]::Equals([IO.Path]::GetFullPath($target.Path), $expected, [StringComparison]::OrdinalIgnoreCase)) { throw 'Listening process is not the selected gateway executable' }
Stop-Process -InputObject $target -Force -ErrorAction Stop
"#;
    let path = exe.canonicalize().map_err(|e| e.to_string())?;
    // canonicalize may return an extended-length Windows path; Get-Process.Path does not.
    let path = path.to_string_lossy();
    let path = path.strip_prefix(r"\\?\").unwrap_or(&path);
    let mut cmd = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .env("HARBOR_CONSOLE_EXE", path)
        .env("HARBOR_CONSOLE_PORT", port.to_string())
        .creation_flags(0x0800_0000)
        .stdout(Stdio::null()).stderr(Stdio::piped())
        .spawn().map_err(|e| format!("Process identification failed: {e}"))?;
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        if cmd.try_wait().map_err(|e| e.to_string())?.is_some() { break; }
        if Instant::now() >= deadline {
            let _ = cmd.kill();
            let _ = cmd.wait();
            return Err("Process identification timed out; inspect Windows process status".into());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let out = cmd.wait_with_output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(format!("Stop refused: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(())
}

#[cfg(not(windows))]
fn stop_external(_: &Path, _: u16) -> Result<(), String> {
    Err("External process management is supported on Windows only".into())
}

fn stop_target(child: &mut Option<ManagedChild>, exe: &Path, port: u16) -> Result<(), String> {
    if let Some(c) = child.as_mut() {
        if c.try_wait().map_err(|e| e.to_string())?.is_none() {
            c.kill().map_err(|e| format!("Gateway stop failed: {e}"))?;
            c.wait().map_err(|e| e.to_string())?;
        }
        *child = None;
    } else {
        stop_external(exe, port)?;
    }
    // Do not start a second instance while the selected listener still exists.
    let deadline = Instant::now() + Duration::from_secs(5);
    while port_open(port) {
        if Instant::now() >= deadline { return Err(format!("Port {port} remains occupied after stop")); }
        std::thread::sleep(Duration::from_millis(150));
    }
    Ok(())
}

struct Operation {
    child: Option<ManagedChild>,
    result: Result<String, String>,
    launched: bool,
    #[cfg(windows)]
    detached_recovery: Option<owned_core::DetachedRecovery>,
}

pub struct Svc {
    pub dir: PathBuf,
    pub exe: Option<PathBuf>,
    pub port: u16,
    pub local: bool,
    /// TCP listener, independent of API health.
    pub running: bool,
    pub api_ok: bool,
    pub checked: bool,
    pub starting: Option<Instant>,
    pub msg: Option<Result<String, String>>,
    pub dir_draft: String,
    scanned: Option<Instant>,
    probe_rx: Option<mpsc::Receiver<bool>>,
    op_rx: Option<mpsc::Receiver<Operation>>,
    child: Option<ManagedChild>,
    #[cfg(windows)]
    detached_recovery: Option<owned_core::DetachedRecovery>,
    pub operation: Option<SvcAction>,
    pub last_exit: Option<String>,
}

impl Svc {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        let dir = dir.into();
        let port = port_from_config(&dir);
        let exe = discover(&dir);
        Self { dir, exe, port, local: true, running: false, api_ok: false,
            checked: false, starting: None, msg: None, dir_draft: String::new(),
            scanned: None, probe_rx: None, op_rx: None, child: None,
            #[cfg(windows)]
            detached_recovery: None,
            operation: None, last_exit: None }
    }

    pub fn busy(&self) -> bool { self.operation.is_some() || self.detached_recovery_pending() }
    pub fn has_child(&self) -> bool { self.child.is_some() }

    pub fn detached_recovery_pending(&self) -> bool {
        #[cfg(windows)] { self.detached_recovery.is_some() }
        #[cfg(not(windows))] { false }
    }
    pub fn core_install_busy(&self) -> bool {
        self.operation == Some(SvcAction::InstallCore) || self.detached_recovery_pending()
    }
    pub fn core_recovery_pending(&self) -> bool {
        #[cfg(windows)]
        { self.detached_recovery_pending() || self.child.as_ref().is_some_and(|c| c.pending_recovery.is_some()) }
        #[cfg(not(windows))]
        { false }
    }

    pub fn can_install_core(&self) -> bool {
        #[cfg(windows)]
        { self.local && self.api_ok && !self.busy() && self.child.as_ref().is_some_and(ManagedChild::can_drain) }
        #[cfg(not(windows))]
        { false }
    }

    // Advisory only; the explicit detached worker independently verifies
    // the selected local path, actual process HANDLE and exclusive listener.
    pub fn can_offer_detached_force(&self) -> bool {
        #[cfg(windows)]
        { self.local && self.running && self.api_ok && self.child.is_none() &&
            self.exe.is_some() && !self.busy() && self.starting.is_none() }
        #[cfg(not(windows))]
        { false }
    }

    pub fn auto_file_owner_generation(&self) -> Option<u64> {
        #[cfg(windows)]
        { self.child.as_ref().filter(|_| self.can_install_core()).map(|c| c.generation) }
        #[cfg(not(windows))]
        { None }
    }

    pub fn verify_auto_file_owner(&mut self, dir: &Path, port: u16, generation: u64) -> Result<(), String> {
        #[cfg(windows)]
        {
            if !self.can_install_core() || self.port != port || self.dir.as_path() != dir {
                return Err("Auto editing requires the selected owned Core".into());
            }
            let exe = self.exe.as_deref().ok_or("Selected Core executable unavailable")?;
            let child = self.child.as_mut().ok_or("Selected Core ownership unavailable")?;
            if child.generation != generation { return Err("Owned Core changed; refresh and confirm again".into()); }
            child.verify_auto_file_owner(dir, exe, port)
        }
        #[cfg(not(windows))]
        { let _ = (dir, port); Err("Owned Core verification is unavailable".into()) }
    }

    pub fn owned_core_target(&self) -> Option<crate::kernel::updater::AutoCoreTarget> {
        #[cfg(windows)]
        {
            self.child.as_ref().filter(|_| self.can_install_core()).map(|c| crate::kernel::updater::AutoCoreTarget {
                dir: c.dir.clone(), port: self.port,
            })
        }
        #[cfg(not(windows))]
        { None }
    }

    pub fn begin_core_install(
        &mut self, candidate: crate::kernel::updater::Candidate, archive: PathBuf, current: String,
    ) -> Result<(), String> {
        self.begin_core_install_mode(candidate, archive, current, CoreInstallMode::Drain)
    }

    #[cfg(windows)]
    pub fn begin_core_install_mode(
        &mut self, candidate: crate::kernel::updater::Candidate, archive: PathBuf, current: String,
        mode: CoreInstallMode,
    ) -> Result<(), String> {
        self.begin_owned_core_install(candidate, archive, current, mode, CoreInstallIntent::SameChannel)
    }

    /// Dedicated explicit manual Test ↔ Stable replacement. Owned child drains.
    #[cfg(windows)]
    pub fn begin_core_cross_channel(
        &mut self, candidate: crate::kernel::updater::Candidate, archive: PathBuf, current: String,
        selected: crate::kernel::updater::Channel,
    ) -> Result<(), String> {
        self.begin_owned_core_install(candidate, archive, current, CoreInstallMode::Drain,
            CoreInstallIntent::ManualCrossChannel(selected))
    }
    #[cfg(not(windows))]
    pub fn begin_core_cross_channel(
        &mut self, _: crate::kernel::updater::Candidate, _: PathBuf, _: String,
        _: crate::kernel::updater::Channel,
    ) -> Result<(), String> { Err("Windows only".into()) }

    #[cfg(windows)]
    fn begin_owned_core_install(
        &mut self, candidate: crate::kernel::updater::Candidate, archive: PathBuf, current: String,
        mode: CoreInstallMode, intent: CoreInstallIntent,
    ) -> Result<(), String> {
        if matches!(intent, CoreInstallIntent::ManualCrossChannel(_)) && mode != CoreInstallMode::Drain {
            return Err("本 Console 持有的内核须等待请求结束后跨通道升级。".into());
        }
        if !self.can_install_core() || !intent.permits(&candidate, &current, mode) {
            return Err("本机内核未受 Console 私有控制，或候选包不满足已授权的版本升级规则。".into());
        }
        let port = self.port;
        let (tx, rx) = mpsc::channel();
        // Transfer the handle only after the worker has been created successfully.
        let (take, own) = mpsc::sync_channel::<Option<ManagedChild>>(1);
        std::thread::Builder::new().name("harbor-owned-core-install".into()).spawn(move || {
            let Ok(mut child) = own.recv() else { return; };
            let before = child.as_ref().map(|c| c.id());
            let result = owned_core::install(&mut child, &candidate, &archive, &current, port, mode, intent);
            let launched = child.as_ref().is_some_and(|c| Some(c.id()) != before);
            let _ = tx.send(Operation { child, result, launched, #[cfg(windows)] detached_recovery: None });
        }).map_err(|e| e.to_string())?;
        if let Err(e) = take.send(self.child.take()) {
            self.child = e.0;
            return Err("内核升级任务未启动，服务未更改。".into());
        }
        self.op_rx = Some(rx);
        self.operation = Some(SvcAction::InstallCore);
        self.msg = None;
        self.last_exit = None;
        Ok(())
    }

    #[cfg(not(windows))]
    pub fn begin_core_install_mode(
        &mut self, _: crate::kernel::updater::Candidate, _: PathBuf, _: String, _: CoreInstallMode,
    ) -> Result<(), String> { Err("Windows only".into()) }

    /// One explicit Test-channel click. Never called by automatic work.
    #[cfg(windows)]
    pub fn begin_detached_core_install(
        &mut self, candidate: crate::kernel::updater::Candidate, archive: PathBuf, current: String,
    ) -> Result<(), String> {
        self.begin_detached_core_install_intent(candidate, archive, current, CoreInstallIntent::SameChannel)
    }

    /// Dedicated explicit Test ↔ Stable replacement after prior Console ownership
    /// was lost. The operator click authorizes interruption of only the exact
    /// matching local process. Never called by automatic work.
    #[cfg(windows)]
    pub fn begin_detached_core_cross_channel(
        &mut self, candidate: crate::kernel::updater::Candidate, archive: PathBuf, current: String,
        selected: crate::kernel::updater::Channel,
    ) -> Result<(), String> {
        self.begin_detached_core_install_intent(candidate, archive, current, CoreInstallIntent::ManualCrossChannel(selected))
    }
    #[cfg(not(windows))]
    pub fn begin_detached_core_cross_channel(
        &mut self, _: crate::kernel::updater::Candidate, _: PathBuf, _: String,
        _: crate::kernel::updater::Channel,
    ) -> Result<(), String> { Err("Windows only".into()) }

    #[cfg(windows)]
    fn begin_detached_core_install_intent(
        &mut self, candidate: crate::kernel::updater::Candidate, archive: PathBuf, current: String,
        intent: CoreInstallIntent,
    ) -> Result<(), String> {
        if !self.can_offer_detached_force() || !intent.permits(&candidate, &current, CoreInstallMode::Force)
        { return Err("当前本机 Core 或已校验较新版本不满足明确手动强杀条件。".into()); }
        let exe = self.exe.clone().ok_or("No selected Core executable")?;
        let dir = self.dir.clone();
        let port = self.port;
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new().name("harbor-detached-core-install".into()).spawn(move || {
            let mut child = None;
            let mut detached_recovery = None;
            let result = owned_core::install_detached(&mut child, &mut detached_recovery,
                &exe, &dir, &candidate, &archive, &current, port, intent);
            let launched = child.is_some();
            let _ = tx.send(Operation { child, result, launched, detached_recovery });
        }).map_err(|e| e.to_string())?;
        self.op_rx = Some(rx);
        self.operation = Some(SvcAction::InstallCore);
        self.msg = None;
        self.last_exit = None;
        Ok(())
    }
    #[cfg(not(windows))]
    pub fn begin_detached_core_install(
        &mut self, _: crate::kernel::updater::Candidate, _: PathBuf, _: String,
    ) -> Result<(), String> { Err("Windows only".into()) }

    /// Explicit cancellation of waiting, not termination, restart or replacement.
    pub fn abandon_detached_recovery(&mut self) {
        #[cfg(windows)]
        if self.detached_recovery.take().is_some() {
            self.reset_probe();
            self.msg = Some(Err("已停止等待原 Core 退出；没有替换文件。若进程随后退出，请核实本机状态并手动启动。".into()));
        }
    }

    pub fn set_target(&mut self, base_url: &str) {
        if self.core_install_busy() { return; }
        let local = is_local(base_url);
        let port = port_of(base_url, &self.dir);
        if self.local != local || self.port != port {
            // Dropping the handle does not stop the process. Old target is detached.
            self.child = None;
            self.starting = None;
            self.last_exit = None;
        }
        self.local = local;
        self.port = port;
        self.reset_probe();
    }

    pub fn set_dir(&mut self, dir: PathBuf) {
        if self.core_install_busy() { return; }
        self.dir = dir;
        self.exe = discover(&self.dir);
        self.child = None;
        self.starting = None;
        self.last_exit = None;
        self.reset_probe();
    }

    fn reset_probe(&mut self) {
        self.probe_rx = None;
        self.scanned = None;
        self.checked = false;
        self.running = false;
        self.api_ok = false;
    }

    pub fn rescan(&mut self) {
        self.exe = discover(&self.dir);
        self.scanned = None;
        self.scan(true);
    }

    pub fn observe_api(&mut self, ok: bool) {
        if !self.local || self.busy() { return; }
        self.api_ok = ok;
        if ok {
            self.starting = None;
            self.last_exit = None;
        }
    }

    pub fn begin(&mut self, action: SvcAction) -> Result<(), String> {
        if !self.local || self.busy() || self.core_recovery_pending() { return Err("Local service operation unavailable while update/recovery is pending".into()); }
        if !matches!(action, SvcAction::Start | SvcAction::Stop | SvcAction::Restart) { return Err("Invalid service operation".into()); }
        if action == SvcAction::Start && (self.child.is_some() || self.running || self.starting.is_some()) {
            return Err("Gateway already running or starting".into());
        }
        let exe = self.exe.clone().ok_or_else(|| "Gateway executable not found".to_string())?;
        let dir = self.dir.clone();
        let port = self.port;
        let mut child = self.child.take();
        let (tx, rx) = mpsc::channel();
        let work = action.clone();
        // Do not drop a managed child handle if starting the worker fails.
        // thread::spawn normally succeeds; catch worker panics through the disconnected receiver.
        std::thread::spawn(move || {
            let mut launched = false;
            let result = (|| {
                if work != SvcAction::Start {
                    stop_target(&mut child, &exe, port)?;
                }
                if work != SvcAction::Stop {
                    child = Some(start(&exe, &dir, port)?);
                    launched = true;
                    Ok("Gateway process launched; waiting for admin API".into())
                } else {
                    Ok("Selected gateway process stopped; port released".into())
                }
            })();
            let _ = tx.send(Operation { child, result, launched, #[cfg(windows)] detached_recovery: None });
        });
        self.op_rx = Some(rx);
        self.operation = Some(action);
        self.starting = None;
        self.last_exit = None;
        Ok(())
    }

    pub(crate) fn scan(&mut self, force: bool) {
        if let Some(rx) = self.op_rx.as_ref() {
            match rx.try_recv() {
                Ok(op) => {
                    self.op_rx = None;
                    self.operation = None;
                    self.child = op.child;
                    #[cfg(windows)]
                    { self.detached_recovery = op.detached_recovery; }
                    self.starting = op.launched.then(Instant::now);
                    self.reset_probe();
                    self.msg = Some(op.result);
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.op_rx = None;
                    self.operation = None;
                    self.msg = Some(Err("Service operation worker disconnected".into()));
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        #[cfg(windows)]
        if let Some(pending) = self.detached_recovery.as_ref() {
            // A late exit can only recover the verified original image; a
            // retained handle (never a newly opened PID) decides readiness.
            if self.last_exit.as_deref().is_some_and(|e| e.starts_with("原版本恢复任务未启动")) {
                return; // Do not loop on a failed worker launch; operator can abandon waiting.
            }
            match pending.exited() {
                Ok(true) => {
                    let (tx, rx) = mpsc::channel();
                    let (take, work) = mpsc::sync_channel::<owned_core::DetachedRecovery>(1);
                    let worker = std::thread::Builder::new().name("harbor-detached-core-recovery".into()).spawn(move || {
                        if let Ok(pending) = work.recv() {
                            let (child, message) = pending.recover();
                            let launched = child.is_some();
                            let _ = tx.send(Operation { child, launched, result: Err(message), detached_recovery: None });
                        }
                    });
                    match worker {
                        Ok(_) => {
                            if let Err(e) = take.send(self.detached_recovery.take().unwrap()) {
                                self.detached_recovery = Some(e.0);
                                self.last_exit = Some("原版本恢复任务未启动；仍保留进程 HANDLE 与部署锁。".into());
                            } else {
                                self.op_rx = Some(rx);
                                self.operation = Some(SvcAction::InstallCore);
                                self.msg = Some(Err("原 Core 已退出，正在恢复已校验的原版本，不安装新包。".into()));
                            }
                        }
                        Err(e) => self.last_exit = Some(format!("原版本恢复任务未启动：{e}")),
                    }
                }
                Ok(false) => (),
                Err(e) => self.last_exit = Some(format!("仍无法确认原 Core 退出：{e}")),
            }
            return;
        }
        if let Some(child) = self.child.as_mut() {
            #[cfg(windows)]
            child.observe_ready();
            match child.try_wait() {
                Ok(Some(status)) => {
                    #[cfg(windows)]
                    if let Some(restore) = child.pending_recovery.take() {
                        let (tx, rx) = mpsc::channel();
                        self.child = None;
                        self.op_rx = Some(rx);
                        self.operation = Some(SvcAction::InstallCore);
                        self.msg = Some(Err("内核迟到退出，正在重启已校验的原版本。".into()));
                        std::thread::spawn(move || {
                            let (child, message) = restore.recover();
                            let launched = child.is_some();
                            let _ = tx.send(Operation { child, launched, result: Err(message), detached_recovery: None });
                        });
                        return;
                    }
                    self.child = None;
                    self.starting = None;
                    self.api_ok = false;
                    let msg = format!("Gateway exited ({status}); inspect console-gateway-startup.log");
                    self.last_exit = Some(msg.clone());
                    self.msg = Some(Err(msg));
                }
                Ok(None) => {}
                Err(e) => { self.last_exit = Some(format!("Process status unavailable: {e}")); }
            }
        }
        if self.starting.is_some_and(|t| t.elapsed() >= START_TIMEOUT) {
            self.starting = None;
            self.msg = Some(Err("Gateway admin API did not become ready; inspect console-gateway-startup.log".into()));
        }
        if let Some(rx) = self.probe_rx.as_ref() {
            match rx.try_recv() {
                Ok(open) => {
                    self.running = open;
                    self.checked = true;
                    self.probe_rx = None;
                    if !open { self.api_ok = false; }
                }
                Err(mpsc::TryRecvError::Disconnected) => { self.probe_rx = None; }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if !self.local || self.probe_rx.is_some() || self.busy() { return; }
        if !force && self.scanned.is_some_and(|t| t.elapsed() < SCAN_INTERVAL) { return; }
        self.scanned = Some(Instant::now());
        let port = self.port;
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || { let _ = tx.send(port_open(port)); });
        self.probe_rx = Some(rx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_host_is_not_prefix_match() {
        assert!(is_local("http://127.0.0.1:9000"));
        assert!(is_local("http://localhost:9000"));
        assert!(!is_local("http://127.example.org:9000"));
    }
    #[test]
    fn service_target_matches_http_url_port_and_fails_closed_for_ambiguous_hosts() {
        let dir = Path::new("nonexistent-config-dir-for-url-test");
        for (url, port) in [
            ("http://127.0.0.1", 80),
            ("http://localhost:80", 80),
            ("https://localhost/", 443),
            ("http://127.0.0.1:53082/admin", 53082),
        ] {
            assert!(is_local(url), "{url}");
            assert_eq!(port_of(url, dir), port, "{url}");
        }
        for url in [
            "http://127.0.0.1:bad",
            "http://localhost:0",
            "http://127.0.0.2:9000",
            "http://[::1]:9000",
            "http://localhost@remote.example:9000",
            "http://user@localhost:9000",
            "ftp://localhost:9000",
            "http://127.example.org:9000",
        ] {
            assert!(!is_local(url), "{url}");
            let mut svc = Svc::new(dir);
            svc.set_target(url);
            assert!(!svc.local);
            assert!(svc.begin(SvcAction::Stop).is_err(), "{url}");
        }
    }
    #[test]
    fn deployed_executable_precedes_build_tree() {
        let root = std::env::temp_dir().join(format!("harbor-service-test-{}", std::process::id()));
        std::fs::create_dir_all(root.join("target/release")).unwrap();
        std::fs::write(root.join(EXE_NAME), b"").unwrap();
        std::fs::write(root.join("target/release").join(EXE_NAME), b"").unwrap();
        assert_eq!(discover(&root), Some(root.join(EXE_NAME)));
        let _ = std::fs::remove_dir_all(root);
    }
}
