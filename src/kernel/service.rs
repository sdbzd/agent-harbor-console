//! 后端网关进程控制：发现可执行文件、探测存活、启动 / 停止。
//!
//! 全部走 std + Windows 自带命令，不引入新依赖：
//!   · 存活探测 = TCP 连 `127.0.0.1:<port>`（端口来自 config.yaml 的 `server.port`，
//!     不是写死的 9000 —— 改了配置UI 也跟着变）
//!   · 启动 = `DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP`，控制台退出后网关继续活
//!   · 停止 = `taskkill /IM free-agent-gateway.exe /T /F`
//!     网关只实现了 Ctrl+C / SIGTERM 的优雅通道，UI 侧给无窗口进程发 Ctrl+C 需要
//!     AttachConsole，得不偿失，所以这里是**强制结束**，UI 上也照实写成「强制停止」。
//!
//! 2026-11-13 内核/UI 分离：本文件只保留进程控制，**零 egui**。
//! `Svc::ui` 已移到 `ui/svc.rs`（渲染属于 UI 层）。
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

pub const EXE_NAME: &str = "free-agent-gateway.exe";
const SCAN_MS: u64 = 1500;
const SETTLE_MS: u64 = 20_000;

// F4 起 SetDir 携带路径，不再 Copy（调用点都是 move/clone，无按值复用）
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum SvcAction {
    None,
    Start,
    Stop,
    Rescan,
    /// F4：用户指定后端服务目录（gateway exe 所在目录），立即生效并持久化
    SetDir(String),
}

/// 候选 exe：先 release，再 debug
pub fn candidates(dir: &Path) -> Vec<PathBuf> {
    [
        "target/release/free-agent-gateway.exe",
        "target/debug/free-agent-gateway.exe",
    ]
    .iter()
    .map(|p| dir.join(p))
    .filter(|p| p.is_file())
    .collect()
}

pub fn discover(dir: &Path) -> Option<PathBuf> {
    candidates(dir).into_iter().next()
}

/// 端口能连上 = 有进程在本机监听
pub fn port_open(port: u16) -> bool {
    let a = SocketAddr::from(([127, 0, 0, 1], port));
    TcpStream::connect_timeout(&a, Duration::from_millis(400)).is_ok()
}

/// 只读取端口，不参与写入 —— 写配置的唯一入口仍是 `ConfigIo`
pub fn port_from_config(dir: &Path) -> u16 {
    std::fs::read_to_string(dir.join("config.yaml"))
        .ok()
        .and_then(|s| serde_yaml::from_str::<serde_yaml::Value>(&s).ok())
        .and_then(|v| v["server"]["port"].as_i64())
        .and_then(|n| u16::try_from(n).ok())
        .unwrap_or(9000)
}

fn run(cmd: &str, args: &[&str]) -> Result<i32, String> {
    Command::new(cmd)
        .args(args)
        .output()
        .map(|o| o.status.code().unwrap_or(if o.status.success() { 0 } else { -1 }))
        .map_err(|e| format!("{cmd} 调用失败：{e}"))
}

pub fn start(exe: &Path, dir: &Path) -> Result<(), String> {
    if !exe.is_file() {
        return Err(format!("找不到网关程序：{}", exe.display()));
    }
    let mut c = Command::new(exe);
    c.current_dir(dir)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // DETACHED_PROCESS(0x8) | CREATE_NEW_PROCESS_GROUP(0x200)
        c.creation_flags(0x0000_0008 | 0x0000_0200);
    }
    // Child 直接 drop：Rust 不会因 Drop 终止子进程，句柄关掉后网关继续跑
    c.spawn()
        .map_err(|e| format!("启动失败：{e}"))?;
    Ok(())
}

/// 强制停止。taskkill 退出码 128 = 没有找到该镜像名的进程。
pub fn stop() -> Result<bool, String> {
    match run("taskkill", &["/IM", EXE_NAME, "/T", "/F"])? {
        0 => Ok(true),
        128 => Ok(false),
        code => Err(format!("taskkill 退出码 {code}")),
    }
}

/// 从网关地址解析「本机端口」。返回 None 表示这不是本机的 http 地址。
///
/// 「启动 / 停止后端」只能管本机进程，指向远端网关时必须把按钮关掉并说明原因，
/// 否则就是一个假装能控制的装饰。
fn host_port_of(base_url: &str) -> (String, Option<u16>) {
    let rest = base_url.trim().trim_end_matches('/');
    let after = rest.split_once("://").map(|x| x.1).unwrap_or(rest);
    let hostport = after.split('/').next().unwrap_or("");
    match hostport.split_once(':') {
        Some((h, p)) => (h.to_lowercase(), p.parse::<u16>().ok()),
        None => (hostport.to_lowercase(), None),
    }
}

/// 地址指向的是不是本机
pub fn is_local(base_url: &str) -> bool {
    let (host, _) = host_port_of(base_url);
    host == "localhost" || host.starts_with("127.")
}

/// 地址里显式写了端口才用它；没写就回落到 config.yaml 的 server.port
pub fn port_of(base_url: &str, dir: &Path) -> u16 {
    host_port_of(base_url)
        .1
        .unwrap_or_else(|| port_from_config(dir))
}

/// UI 侧的后端服务状态机
pub struct Svc {
    pub dir: PathBuf,
    pub exe: Option<PathBuf>,
    pub port: u16,
    /// 控制台当前指向的网关是不是本机的（决定启停按钮可用性）
    pub local: bool,
    pub running: bool,
    /// 刚点过启动，等待端口起来
    pub starting: Option<Instant>,
    /// 上一次操作的回执（由调用方转成状态栏提示）
    pub msg: Option<String>,
    /// F4：服务目录编辑草稿（空=渲染时用 dir 现值填充）
    pub dir_draft: String,
    pub(crate) scanned: Option<Instant>,
}

impl Svc {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        let dir = dir.into();
        let mut s = Self {
            exe: None,
            port: 9000,
            local: true,
            running: false,
            starting: None,
            msg: None,
            scanned: None,
            dir_draft: String::new(),
            dir,
        };
        s.rescan();
        s
    }

    /// 控制台换网关地址时同步：端口跟着地址走，远端则禁用启停
    pub fn set_target(&mut self, base_url: &str) {
        self.local = is_local(base_url);
        let p = port_of(base_url, &self.dir);
        if self.local && self.port != p {
            self.port = p;
            self.scanned = None;
        }
    }

    pub fn rescan(&mut self) {
        self.scanned = None;
        self.scan(true);
    }

    /// 节流刷新：常规 1.5s 一次；启动等待期每帧都探，好让状态早点翻绿
    pub(crate) fn scan(&mut self, force: bool) {
        let pending = self.starting.is_some();
        let stale = self
            .scanned
            .map(|t| t.elapsed() > Duration::from_millis(SCAN_MS))
            .unwrap_or(true);
        if !(force || stale || pending) {
            return;
        }
        if self.exe.as_ref().map(|p| !p.is_file()).unwrap_or(false) || self.exe.is_none() {
            self.exe = discover(&self.dir);
        }
        if self.local {
            self.running = port_open(self.port);
        } else {
            self.running = false;
        }
        if self.running {
            self.starting = None;
        } else if let Some(t) = self.starting {
            // 超时仍未监听：别再无限等，交回「已停止」由用户处置
            if t.elapsed() > Duration::from_millis(SETTLE_MS) {
                self.starting = None;
                self.msg = Some(format!(
                    "网关进程已拉起但端口 {} 未监听，请看网关日志",
                    self.port
                ));
            }
        }
        self.scanned = Some(Instant::now());
    }
}
