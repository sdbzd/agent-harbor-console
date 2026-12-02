//! Local gateway process lifecycle. No UI or additional dependencies.
//! TCP is a listener signal, not proof that the Gateway admin API is healthy.
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub const EXE_NAME: &str = "free-agent-gateway.exe";
const SCAN_INTERVAL: Duration = Duration::from_millis(1500);
const START_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum SvcAction {
    None, Start, Stop, Restart, Rescan, SetDir(String),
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
    let rest = base_url.trim().trim_end_matches('/');
    let after = rest.split_once("://").map(|x| x.1).unwrap_or(rest);
    let hostport = after.split('/').next().unwrap_or("");
    match hostport.split_once(':') {
        Some((h, p)) => (h.to_lowercase(), p.parse::<u16>().ok().filter(|&p| p != 0)),
        None => (hostport.to_lowercase(), None),
    }
}

pub fn is_local(base_url: &str) -> bool {
    let (host, _) = host_port_of(base_url);
    host == "localhost" || host.parse::<std::net::Ipv4Addr>().is_ok_and(|ip| ip.is_loopback())
}

pub fn port_of(base_url: &str, dir: &Path) -> u16 {
    host_port_of(base_url).1.unwrap_or_else(|| port_from_config(dir))
}

fn start(exe: &Path, dir: &Path, port: u16) -> Result<Child, String> {
    // Serialize launches of the same local listening port across Console
    // processes. Keep the guard until the listener appears or startup fails.
    #[cfg(windows)]
    let _launch_guard = LaunchGuard::acquire(port)?;
    if port_from_config(dir) != port {
        return Err(format!("Selected port {port} differs from config.yaml server.port; check settings"));
    }
    if !dir.join("config.yaml").is_file() {
        return Err(format!("Missing config.yaml in {}", dir.display()));
    }
    if port_open(port) { return Err(format!("Port {port} is already occupied; start cancelled")); }
    let exe = exe.canonicalize().map_err(|e| format!("Gateway executable: {e}"))?;
    let mut c = Command::new(exe);
    // Capture startup stderr instead of discarding the reason for an early exit.
    // Truncate on each launch; the gateway's own logging remains authoritative.
    let log = std::fs::File::create(dir.join("console-gateway-startup.log"))
        .map_err(|e| format!("Cannot open gateway launch log: {e}"))?;
    let stderr = log.try_clone().map_err(|e| e.to_string())?;
    c.current_dir(dir).stdin(Stdio::null()).stdout(Stdio::from(log)).stderr(Stdio::from(stderr));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0000_0008 | 0x0000_0200);
    }
    let child = c.spawn().map_err(|e| format!("Gateway launch failed: {e}"))?;
    // Ownership of the guard moves to Svc via Operation. It remains held
    // through the initial readiness interval, not merely through spawn().
    #[cfg(windows)]
    {
        let guard = _launch_guard;
        let _ = std::thread::Builder::new().name("gateway-launch-guard".into()).spawn(move || {
            let deadline = Instant::now() + START_TIMEOUT;
            while Instant::now() < deadline && !port_open(port) {
                std::thread::sleep(Duration::from_millis(250));
            }
            drop(guard);
        });
    }
    Ok(child)
}

#[cfg(windows)]
struct LaunchGuard(isize);

#[cfg(windows)]
impl LaunchGuard {
    fn acquire(port: u16) -> Result<Self, String> {
        use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS};
        use windows_sys::Win32::System::Threading::CreateMutexW;
        let name: Vec<u16> = format!("Local\\AgentHarbor.GatewayLaunch.{port}")
            .encode_utf16().chain(Some(0)).collect();
        unsafe {
            let handle = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
            if handle.is_null() { return Err("Unable to acquire Gateway launch guard".into()); }
            if GetLastError() == ERROR_ALREADY_EXISTS {
                CloseHandle(handle);
                return Err("Another Console is already launching this Gateway port".into());
            }
            Ok(Self(handle as isize))
        }
    }
}

#[cfg(windows)]
impl Drop for LaunchGuard {
    fn drop(&mut self) {
        unsafe { windows_sys::Win32::Foundation::CloseHandle(self.0 as _); }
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

fn stop_target(child: &mut Option<Child>, exe: &Path, port: u16) -> Result<(), String> {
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
    child: Option<Child>,
    result: Result<String, String>,
    launched: bool,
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
    child: Option<Child>,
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
            operation: None, last_exit: None }
    }

    pub fn busy(&self) -> bool { self.operation.is_some() }

    /// A launch may be attempted once after a completed listener check.
    /// Never use a failed admin/auth request alone as a reason to start a process.
    pub fn can_auto_start(&self) -> bool {
        self.local && self.checked && !self.running && !self.api_ok
            && !self.busy() && self.starting.is_none() && !self.has_child()
            && self.exe.is_some() && self.dir.join("config.yaml").is_file()
            && port_from_config(&self.dir) == self.port
    }
    pub fn has_child(&self) -> bool { self.child.is_some() }

    pub fn set_target(&mut self, base_url: &str) {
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
        if !self.local || self.busy() { return Err("Local service operation unavailable or already running".into()); }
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
            let _ = tx.send(Operation { child, result, launched });
        });
        self.op_rx = Some(rx);
        self.operation = Some(action);
        self.starting = None;
        self.last_exit = None;
        Ok(())
    }

    pub(crate) fn scan(&mut self, force: bool) {
        self.scan_with_probe(force, true);
    }

    /// Drain operations and reap a child without creating periodic TCP probes
    /// when the desktop is hidden. Explicit operations still use the same guard.
    pub(crate) fn scan_with_probe(&mut self, force: bool, allow_probe: bool) {
        if let Some(rx) = self.op_rx.as_ref() {
            match rx.try_recv() {
                Ok(op) => {
                    self.op_rx = None;
                    self.operation = None;
                    self.child = op.child;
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
        if let Some(child) = self.child.as_mut() {
            match child.try_wait() {
                Ok(Some(status)) => {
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
        if !allow_probe || !self.local || self.probe_rx.is_some() || self.busy() { return; }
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
    #[cfg(windows)]
    #[test]
    fn duplicate_console_launch_guard_is_exclusive_and_reusable() {
        // No process or network activity. Use a port selected by the OS.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let first = LaunchGuard::acquire(port).unwrap();
        assert!(LaunchGuard::acquire(port).is_err());
        drop(first);
        assert!(LaunchGuard::acquire(port).is_ok());
    }

    #[test]
    fn auto_start_requires_local_checked_idle_target() {
        let root = std::env::temp_dir().join(format!("harbor-auto-start-test-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join(EXE_NAME), b"").unwrap();
        std::fs::write(root.join("config.yaml"), b"server:\n  port: 9000\n").unwrap();
        let mut svc = Svc::new(&root);
        assert!(!svc.can_auto_start());
        svc.checked = true;
        assert!(svc.can_auto_start());
        svc.running = true;
        assert!(!svc.can_auto_start());
        svc.running = false;
        svc.api_ok = true;
        assert!(!svc.can_auto_start());
        svc.api_ok = false;
        svc.port = 9001;
        assert!(!svc.can_auto_start());
        svc.port = 9000;
        svc.local = false;
        assert!(!svc.can_auto_start());
        let _ = std::fs::remove_dir_all(root);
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
