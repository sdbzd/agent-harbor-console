
#![cfg(windows)]
// Draft CI-only read-only lifecycle test of the stock Console executable.
// No GitHub requests, actual Harbor service, real config, or desktop input.
use std::{
    fs, io::{Read, Write}, net::{SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf}, process::{Child, Command, Stdio},
    sync::{Arc, atomic::{AtomicBool, AtomicUsize, Ordering}},
    thread, time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

type Hwnd = isize;
#[link(name = "user32")]
extern "system" {
    fn EnumWindows(callback: unsafe extern "system" fn(Hwnd, isize) -> i32, data: isize) -> i32;
    fn IsWindowVisible(window: Hwnd) -> i32;
    fn GetWindowThreadProcessId(window: Hwnd, pid: *mut u32) -> u32;
    fn GetWindowTextW(window: Hwnd, text: *mut u16, size: i32) -> i32;
    fn SendMessageTimeoutW(window: Hwnd, msg: u32, w: usize, l: isize, flags: u32, timeout_ms: u32, result: *mut usize) -> isize;
}

struct WindowProbe {
    pid: u32,
    visible: Vec<String>,
    settings: Option<Hwnd>,
}

unsafe extern "system" fn window_cb(window: Hwnd, data: isize) -> i32 {
    // The Win32 enumeration is synchronous; the stack probe lives until it returns.
    let probe = &mut *(data as *mut WindowProbe);
    let mut pid = 0;
    GetWindowThreadProcessId(window, &mut pid);
    if pid == probe.pid && IsWindowVisible(window) != 0 {
        let mut buf = [0u16; 256];
        let n = GetWindowTextW(window, buf.as_mut_ptr(), buf.len() as i32);
        if n > 0 {
            let title = String::from_utf16_lossy(&buf[..n as usize]);
            if title == "Agent Harbor Console — Settings" {
                probe.settings = Some(window);
            }
            probe.visible.push(title);
        }
    }
    1
}

fn window_probe(pid: u32) -> WindowProbe {
    let mut p = WindowProbe { pid, visible: Vec::new(), settings: None };
    unsafe { EnumWindows(window_cb, (&mut p as *mut WindowProbe) as isize); }
    p
}

fn responsive(hwnd: Hwnd) -> bool {
    let mut result = 0;
    // WM_NULL tests the window's message pump without clicking or modifying it.
    unsafe { SendMessageTimeoutW(hwnd, 0, 0, 0, 0x2, 300, &mut result) != 0 }
}

#[derive(Default)]
struct Mock {
    ready: AtomicBool,
    running: AtomicBool,
    good_admin: AtomicUsize,
    bad_admin: AtomicUsize,
    live: AtomicUsize,
    writes: AtomicUsize,
}

struct Server { origin: SocketAddr, mock: Arc<Mock>, worker: Option<thread::JoinHandle<()>> }
impl Server {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let origin = listener.local_addr().unwrap();
        let mock = Arc::new(Mock::default());
        mock.running.store(true, Ordering::SeqCst);
        let ctx = mock.clone();
        let worker = thread::spawn(move || {
            while ctx.running.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((socket, _)) => {
                        let _ = handle(socket, &ctx);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => thread::sleep(Duration::from_millis(5)),
                    Err(e) => panic!("loopback accept: {e}"),
                }
            }
        });
        Self { origin, mock, worker: Some(worker) }
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        self.mock.running.store(false, Ordering::SeqCst);
        if let Some(t) = self.worker.take() { let _ = t.join(); }
    }
}

fn handle(mut socket: TcpStream, mock: &Mock) -> std::io::Result<()> {
    socket.set_read_timeout(Some(Duration::from_secs(1)))?;
    socket.set_write_timeout(Some(Duration::from_secs(1)))?;
    let mut buf = [0; 512];
    let mut header = Vec::new();
    while !header.windows(4).any(|b| b == b"\r\n\r\n") && header.len() <= 8192 {
        let n = socket.read(&mut buf)?;
        if n == 0 { return Ok(()); }
        header.extend_from_slice(&buf[..n]);
    }
    let header = String::from_utf8_lossy(&header);
    let mut words = header.lines().next().unwrap_or("").split_whitespace();
    let method = words.next().unwrap_or("");
    let path = words.next().unwrap_or("").split('?').next().unwrap_or("");
    let (status, body) = if method != "GET" {
        mock.writes.fetch_add(1, Ordering::SeqCst);
        ("405 Method Not Allowed", "{}")
    } else { match path {
        "/health/live" => {
            mock.live.fetch_add(1, Ordering::SeqCst);
            ("200 OK", r#"{"status":"ok"}"#)
        }
        "/admin/status" if mock.ready.load(Ordering::SeqCst) => {
            mock.good_admin.fetch_add(1, Ordering::SeqCst);
            ("200 OK", r#"{"version":"2.0.0-loopback-fixture","providers":[],"uptime_seconds":5}"#)
        }
        "/admin/status" => {
            mock.bad_admin.fetch_add(1, Ordering::SeqCst);
            ("200 OK", r#"{"status":"ok"}"#)
        }
        _ => ("404 Not Found", "{}"),
    }};
    write!(socket, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len())
}

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let t = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let p = std::env::temp_dir().join(format!("harbor-console-window-{}-{t}",std::process::id()));
        fs::create_dir_all(p.join("appdata").join("fag-console")).unwrap();
        fs::create_dir(p.join("deployment")).unwrap();
        Self(p)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
}

struct Console(Child);
impl Drop for Console {
    fn drop(&mut self) { let _ = self.0.kill(); let _ = self.0.wait(); }
}

fn bytes(p: &Path) -> Vec<u8> { fs::read(p).unwrap_or_default() }

#[test]
fn stock_console_draw_callback_and_management_recovery_on_loopback() {
    let fixture = Fixture::new();
    let server = Server::start();
    let exe = env!("CARGO_BIN_EXE_fag-console");
    let appdata = fixture.0.join("appdata");
    let prefs = appdata.join("fag-console").join("settings.json");
    let diagnostics = appdata.join("fag-console").join("console-connection.log");
    let cfg_dir = fixture.0.join("deployment");
    let config = cfg_dir.join("config.yaml");
    let db = cfg_dir.join("state.db");
    let err = fixture.0.join("console.stderr");
    let out = fixture.0.join("console.stdout");
    fs::write(&prefs, r#"{"lang":"en","poll_secs":1}"#).unwrap();
    fs::write(&config, format!("server:\n  port: {}\n",server.origin.port())).unwrap();
    fs::write(&db, b"synthetic-state-sentinel").unwrap();
    let before = [bytes(&prefs),bytes(&config),bytes(&db)];

    let mut cmd = Command::new(exe);
    cmd.env_clear();
    for key in ["SystemRoot","WINDIR","PATH","TEMP","TMP"] {
        if let Some(val) = std::env::var_os(key) { cmd.env(key,val); }
    }
    let mut console = Console(cmd.env("APPDATA",&appdata)
        .env("USERPROFILE",&fixture.0)
        .arg("settings").arg(&cfg_dir).arg(format!("http://{}",server.origin))
        .current_dir(&fixture.0).stdin(Stdio::null())
        .stdout(fs::File::create(&out).unwrap())
        .stderr(fs::File::create(&err).unwrap()).spawn().unwrap());

    let started = Instant::now();
    let mut rendered = false;
    let mut first = None;
    let mut observed_bad = false;
    let mut observed_good = false;
    let mut observed_recovered_window = false;
    let mut titles = Vec::new();
    let mut exit = None;
    while started.elapsed() < Duration::from_secs(28) {
        if let Some(status) = console.0.try_wait().unwrap() {
            exit = Some(status);
            break;
        }
        let probe = window_probe(console.0.id());
        titles = probe.visible;
        if probe.settings.is_some_and(responsive) {
            rendered = true;
            first.get_or_insert(started.elapsed());
        }
        let log = fs::read_to_string(&diagnostics).unwrap_or_default();
        let is_live = log.contains("heartbeat=Some(true)");
        if is_live && log.lines().any(|line| line.contains("admin_ok=false") && line.contains("http=Some(200)") && line.contains("admin_error=invalid_response")) {
            observed_bad = true;
            server.mock.ready.store(true, Ordering::SeqCst);
        }
        if observed_bad && log.lines().any(|line| line.contains("admin_ok=true") && line.contains("http=Some(200)") && line.contains("admin_error=none")) {
            observed_good = true;
        }
        if rendered && observed_good && probe.settings.is_some_and(responsive) && started.elapsed()>Duration::from_secs(6) {
            observed_recovered_window = true;
            break;
        }
        thread::sleep(Duration::from_millis(60));
    }
    let stdout = std::io::stdout();
    let mut proof = stdout.lock();
    let _ = writeln!(proof, "GUI native proof: first Settings App::ui callback/window pump={first:?}; window-after-recovery={observed_recovered_window}; title={titles:?}; live={} invalid_admin={} valid_admin={} writes={}", server.mock.live.load(Ordering::SeqCst), server.mock.bad_admin.load(Ordering::SeqCst),server.mock.good_admin.load(Ordering::SeqCst),server.mock.writes.load(Ordering::SeqCst));
    assert!(rendered && observed_bad && observed_good && observed_recovered_window,
        "real Windows Console lifecycle proof missing: window={rendered}, malformed200={observed_bad}, recovered={observed_good}, steady_window={observed_recovered_window}, exit={exit:?}, titles={titles:?}, stderr={}, diag={}",
        String::from_utf8_lossy(&bytes(&err)),String::from_utf8_lossy(&bytes(&diagnostics)));
    assert_eq!(server.mock.writes.load(Ordering::SeqCst),0);
    assert!(server.mock.live.load(Ordering::SeqCst)>=2);
    assert!(server.mock.bad_admin.load(Ordering::SeqCst)>=1 && server.mock.good_admin.load(Ordering::SeqCst)>=1);
    assert_eq!([bytes(&prefs),bytes(&config),bytes(&db)],before);
}
