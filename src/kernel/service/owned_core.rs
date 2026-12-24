//! Windows-only Core replacement over the Console-owned child's private pipe.
use super::{candidates, port_from_config, port_open, CoreInstallIntent, CoreInstallMode, EXE_NAME};
use crate::kernel::updater::{windows_powershell, Candidate};
use std::{
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpStream},
    ops::{Deref, DerefMut},
    os::windows::{fs::MetadataExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, ExitStatus, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const NO_WINDOW: u32 = 0x0800_0000;
const DRAIN_WINDOW: Duration = Duration::from_secs(20); // Core's v1 lease is 30s.
const EXIT_WINDOW: Duration = Duration::from_secs(30);
const FORCE_EXIT_WINDOW: Duration = Duration::from_secs(5);
const READY_WINDOW: Duration = Duration::from_secs(25);
const ACK_WINDOW: Duration = Duration::from_secs(2);
const POLL: Duration = Duration::from_millis(120);
const STAGE_WINDOW: Duration = Duration::from_secs(60);
const MAX_PE: u64 = 256 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reply {
    Ready(u32),
    Prepared(u64),
    Busy,
    Stale,
    Committed,
    Cancelled(u64),
    Rejected,
}

fn parse_reply(line: &[u8], nonce: &str) -> Option<Reply> {
    let text = std::str::from_utf8(line).ok()?.trim_end_matches(['\r', '\n']);
    let mut parts = text.split(' ');
    if parts.next()? != "OWNED_DRAIN" || parts.next()? != nonce { return None; }
    let r = match parts.next()? {
        "ready" => Reply::Ready(parts.next()?.parse().ok()?),
        "prepared" => Reply::Prepared(parts.next()?.parse().ok()?),
        "cancelled" => Reply::Cancelled(parts.next()?.parse().ok()?),
        "busy" => Reply::Busy,
        "stale" => Reply::Stale,
        "committed" => Reply::Committed,
        "rejected" => Reply::Rejected,
        _ => return None,
    };
    parts.next().is_none().then_some(r)
}

struct Control {
    input: ChildStdin,
    replies: mpsc::Receiver<Reply>,
}

impl Control {
    fn send(&mut self, message: &str) -> Result<(), String> {
        self.input.write_all(message.as_bytes()).and_then(|_| self.input.flush())
            .map_err(|_| "Core private control pipe closed".into())
    }
    fn recv(&self, wait: Duration) -> Result<Reply, String> {
        self.replies.recv_timeout(wait).map_err(|_| "Core private control reply timed out".into())
    }
}

static NEXT_OWNER_GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

pub(super) struct OwnedChild {
    pub(super) generation: u64,
    child: Child,
    control: Option<Control>,
    ready: bool,
    pub(super) pending_recovery: Option<Recovery>,
    pub(super) exe: PathBuf,
    pub(super) dir: PathBuf,
}

impl Deref for OwnedChild {
    type Target = Child;
    fn deref(&self) -> &Child { &self.child }
}

impl DerefMut for OwnedChild {
    fn deref_mut(&mut self) -> &mut Child { &mut self.child }
}

impl OwnedChild {
    pub(super) fn observe_ready(&mut self) {
        if let Some(c) = &self.control {
            loop {
                match c.replies.try_recv() {
                    Ok(Reply::Ready(pid)) if pid == self.child.id() => { self.ready = true; }
                    Ok(_) => {}
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => { self.ready = false; break; }
                }
            }
        }
    }

    // Read-only proof on the existing retained Child handle; no process launch,
    // termination, or reopening a detached PID. The same exact listener check
    // already used by the update recovery path is reused here.
    pub(super) fn verify_auto_file_owner(&mut self, dir: &Path, exe: &Path, port: u16) -> Result<(), String> {
        if !self.can_drain()
            || dir.canonicalize().ok().as_ref() != Some(&self.dir)
            || exe.canonicalize().ok().as_ref() != Some(&self.exe)
            || self.try_wait().map_err(|_| "Unable to verify owned Core")?.is_some()
        { return Err("Selected local deployment is not the live owned Core".into()); }
        let path = self.dir.join("config.yaml");
        let meta = fs::symlink_metadata(&path).map_err(|_| "Cannot verify local config file")?;
        if !meta.is_file() || meta.file_attributes() & 0x400 != 0 {
            return Err("Local config must be an ordinary file".into());
        }
        if !detached_process::listener_ready(self.id(), port)?
            || self.try_wait().map_err(|_| "Unable to verify owned Core")?.is_some()
        { return Err("Selected listener is not the live owned Core".into()); }
        Ok(())
    }

    pub(super) fn can_drain(&self) -> bool {
        self.ready && self.control.is_some() && self.pending_recovery.is_none()
    }
}

/// Uses a system RNG (Guid.NewGuid on Windows). A launch that cannot obtain a
/// nonce still works normally, but cannot be taken over by the updater.
fn nonce() -> Result<String, String> {
    let output = capture(windows_powershell("[Guid]::NewGuid().ToString('N')")?, Duration::from_secs(8))?;
    let output = output.trim();
    if output.len() != 32 || !output.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("System did not generate a valid Core control nonce".into());
    }
    Ok(output.into())
}

pub(super) fn spawn(mut cmd: Command, exe: PathBuf, dir: PathBuf, log: File) -> Result<OwnedChild, String> {
    let generation = NEXT_OWNER_GENERATION.fetch_update(std::sync::atomic::Ordering::Relaxed,
        std::sync::atomic::Ordering::Relaxed, |n| n.checked_add(1))
        .map_err(|_| "Owned Core generation exhausted")?;
    cmd.env_remove("HARBOR_LOCAL_DRAIN_PROTOTYPE").env_remove("HARBOR_OWNED_DRAIN_NONCE");
    let nonce = nonce().ok();
    if let Some(n) = &nonce {
        cmd.env("HARBOR_LOCAL_DRAIN_PROTOTYPE", "1").env("HARBOR_OWNED_DRAIN_NONCE", n)
            .stdin(Stdio::piped()).stderr(Stdio::piped());
    } else {
        cmd.stdin(Stdio::null()).stderr(Stdio::from(log.try_clone().map_err(|e| e.to_string())?));
    }
    #[cfg(test)]
    let mut child = detached_test_jobs::spawn(&mut cmd, &dir)?;
    #[cfg(not(test))]
    let mut child = cmd.spawn().map_err(|e| format!("Gateway launch failed: {e}"))?;
    let control = if let (Some(n), Some(input), Some(stderr)) =
        (nonce, child.stdin.take(), child.stderr.take())
    {
        let (tx, replies) = mpsc::sync_channel(16);
        thread::spawn(move || {
            let mut stderr = BufReader::new(stderr);
            let mut log = log;
            let mut fragment = Vec::with_capacity(4096);
            let mut first = true;
            let prefix = format!("OWNED_DRAIN {n} ");
            // Cap each fragment so an unexpectedly long log line cannot make
            // the reader allocate arbitrarily. Only genuine full lines match.
            loop {
                fragment.clear();
                let mut reader = std::io::Read::by_ref(&mut stderr).take(4096);
                let Ok(read) = reader.read_until(b'\n', &mut fragment) else { break; };
                if read == 0 { break; }
                let whole = fragment.last() == Some(&b'\n');
                if first && whole && fragment.starts_with(prefix.as_bytes()) {
                    if let Some(reply) = parse_reply(&fragment, &n) {
                        let _ = tx.try_send(reply);
                    }
                    first = true;
                    continue; // Do not print the private nonce to any file.
                }
                let _ = log.write_all(&fragment);
                first = whole;
            }
        });
        Some(Control { input, replies })
    } else { None };
    Ok(OwnedChild { generation, child, control, ready: false, pending_recovery: None, exe, dir })
}

fn capture(mut command: Command, timeout: Duration) -> Result<String, String> {
    let mut p = command.stdout(Stdio::piped()).stderr(Stdio::piped()).stdin(Stdio::null())
        .spawn().map_err(|e| format!("Cannot start Core verifier: {e}"))?;
    let (tx, rx) = mpsc::channel();
    for (err, pipe) in [(false, Box::new(p.stdout.take().unwrap()) as Box<dyn Read + Send>),
                        (true, Box::new(p.stderr.take().unwrap()) as Box<dyn Read + Send>)] {
        let tx = tx.clone();
        thread::spawn(move || {
            let mut captured = Vec::new();
            let _ = pipe.take(4096).read_to_end(&mut captured);
            let _ = tx.send((err, captured));
        });
    }
    let status = match wait_exit(&mut p, timeout) {
        Ok(status) => status,
        Err(e) => { let _ = p.kill(); let _ = p.wait(); return Err(e); }
    };
    let mut output = String::new();
    for _ in 0..2 {
        let (err, bytes) = rx.recv_timeout(ACK_WINDOW).map_err(|_| "Verifier output incomplete")?;
        if err != status.success() { output = String::from_utf8_lossy(&bytes).into_owned(); }
    }
    if status.success() { Ok(output) } else {
        Err(format!("Core verifier rejected candidate: {}", output.trim().chars().take(400).collect::<String>()))
    }
}

fn wait_exit(child: &mut Child, timeout: Duration) -> Result<ExitStatus, String> {
    let until = Instant::now() + timeout;
    loop {
        if let Some(status) = child.try_wait().map_err(|e| format!("Cannot confirm child exit: {e}"))? { return Ok(status); }
        if Instant::now() >= until { return Err("Core child did not exit in time".into()); }
        thread::sleep(POLL);
    }
}

fn executable_query(path: &Path, cwd: &Path, flag: &str) -> Result<String, String> {
    let mut cmd = Command::new(path);
    cmd.creation_flags(NO_WINDOW).arg(flag).current_dir(cwd)
        .env_remove("HARBOR_LOCAL_DRAIN_PROTOTYPE").env_remove("HARBOR_OWNED_DRAIN_NONCE");
    capture(cmd, Duration::from_secs(8))
}

fn check_version(path: &Path, cwd: &Path, tag: &str) -> Result<(), String> {
    let output = executable_query(path, cwd, "--version")?;
    let version = output.strip_prefix("Agent Harbor ").and_then(|s| s.split_ascii_whitespace().next());
    if version != Some(tag.strip_prefix('v').unwrap_or(tag)) {
        return Err("Core executable version does not match the confirmed tag".into());
    }
    Ok(())
}

fn clean_file(path: &Path) -> Result<(), String> {
    let m = fs::symlink_metadata(path).map_err(|e| format!("Cannot inspect deployment file: {e}"))?;
    if !m.is_file() || m.file_attributes() & 0x400 != 0 {
        return Err("Core update requires ordinary files, not links or reparse points".into());
    }
    Ok(())
}

fn clean_dir(path: &Path) -> Result<(), String> {
    let m = fs::symlink_metadata(path).map_err(|e| format!("Cannot inspect deployment directory: {e}"))?;
    if !m.is_dir() || m.file_attributes() & 0x400 != 0 {
        return Err("Core update requires an ordinary deployment directory".into());
    }
    Ok(())
}

struct Lock(PathBuf);
impl Lock {
    fn take(dir: &Path) -> Result<Self, String> {
        let path = dir.join(".harbor-core-update.lock");
        OpenOptions::new().write(true).create_new(true).open(&path)
            .map_err(|e| format!("Could not reserve this Core installation for update: {e}"))?;
        Ok(Self(path))
    }
}
impl Drop for Lock {
    fn drop(&mut self) { let _ = fs::remove_file(&self.0); }
}

struct Stage { root: PathBuf, incoming: PathBuf, backup: PathBuf, failed: PathBuf, cleanup_paths: bool }
impl Stage {
    fn new(dir: &Path) -> Result<Self, String> { Self::create(dir, true) }
    // Detached operations may release directory pins while waiting for the
    // original HANDLE to exit. Their stage has no pathname-based Drop cleanup,
    // even after refusal, cancellation or failed recovery; preserve evidence.
    fn new_detached(dir: &Path) -> Result<Self, String> { Self::create(dir, false) }
    fn create(dir: &Path, cleanup_paths: bool) -> Result<Self, String> {
        let root = dir.join(format!(".harbor-core-update-{}", nonce()?));
        fs::create_dir(&root).map_err(|e| format!("Cannot create staging directory: {e}"))?;
        Ok(Self { incoming: root.join(EXE_NAME), backup: root.join("previous.exe"),
            failed: root.join("failed.exe"), root, cleanup_paths })
    }
}
impl Drop for Stage {
    fn drop(&mut self) {
        if !self.cleanup_paths { return; } // detached paths are never unlinked by Drop
        // Existing owned behavior: never delete a backup automatically or recursively remove a directory.
        let _ = fs::remove_file(&self.incoming);
        let _ = fs::remove_dir(&self.root);
    }
}

fn ps_path(path: &Path) -> &Path {
    // PowerShell's filesystem provider does not reliably accept the Win32
    // verbatim prefix. Keep all paths absolute, including UNC when present.
    if let Some(s) = path.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
        if s.as_bytes().get(1) == Some(&b':') { return Path::new(s); }
    }
    path
}

const STAGE_SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.IO.Compression
$source = [IO.File]::Open($env:AH_ZIP, 'Open', 'Read', 'Read')
try {
  if ($source.Length -ne [long]$env:AH_SIZE) { throw 'Staged Core archive size changed' }
  $sha = [Security.Cryptography.SHA256]::Create()
  try { $digest = [BitConverter]::ToString($sha.ComputeHash($source)).Replace('-','').ToLowerInvariant() }
  finally { $sha.Dispose() }
  if ($digest -ne $env:AH_ARCHIVE_SHA) { throw 'Staged Core archive SHA-256 mismatch' }
  $source.Position = 0
  $zip = [IO.Compression.ZipArchive]::new($source, [IO.Compression.ZipArchiveMode]::Read, $true)
  try {
    $entries = @($zip.Entries | Where-Object {$_.FullName.EndsWith('.exe', [StringComparison]::OrdinalIgnoreCase)})
    if ($entries.Count -ne 1) { throw 'Expected exactly one executable in Core archive' }
    $entry = $entries[0]
    $expected = $env:AH_PACKAGE_PREFIX + '/free-agent-gateway.exe'
    $entryName = $entry.FullName.Replace('\','/')
    if ($entryName -cne 'free-agent-gateway.exe' -and $entryName -cne $expected) {
      throw 'Unexpected Core executable path in archive'
    }
    if ($entry.Length -le 0 -or $entry.Length -gt 268435456) { throw 'Core executable size invalid' }
    # Never extract using an entry path. No config, database, key or extra file is copied.
    $input = $entry.Open()
    try {
      $output = [IO.File]::Open($env:AH_INCOMING, 'CreateNew', 'ReadWrite', 'None')
      try {
        $bytes = New-Object byte[] 65536
        [long]$total = 0
        while (($n = $input.Read($bytes,0,$bytes.Length)) -gt 0) {
          $total += $n
          if ($total -gt $entry.Length) { throw 'Core executable exceeded declared archive length' }
          $output.Write($bytes,0,$n)
        }
        if ($total -ne $entry.Length) { throw 'Core executable archive is incomplete' }
        $output.Flush($true)
        $output.Position = 0
        $inner = [Security.Cryptography.SHA256]::Create()
        try { $innerDigest = [BitConverter]::ToString($inner.ComputeHash($output)).Replace('-','').ToLowerInvariant() }
        finally { $inner.Dispose() }
      } finally { $output.Dispose() }
    } finally { $input.Dispose() }
  } finally { $zip.Dispose() }
} finally { $source.Dispose() }
$innerDigest
"#;

fn digest(output: &str) -> Result<String, String> {
    let v = output.trim();
    if v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit()) { Ok(v.to_ascii_lowercase()) }
    else { Err("Invalid SHA-256 receipt".into()) }
}

fn file_sha(path: &Path) -> Result<String, String> {
    clean_file(path)?;
    let mut cmd = windows_powershell("$ErrorActionPreference='Stop'; (Get-FileHash -LiteralPath $env:AH_FILE -Algorithm SHA256).Hash")?;
    cmd.env("AH_FILE", ps_path(path));
    digest(&capture(cmd, STAGE_WINDOW)?)
}

fn stage_executable(candidate: &Candidate, archive: &Path, stage: &Stage) -> Result<String, String> {
    clean_file(archive)?;
    let prefix = candidate.asset.name.strip_suffix(".zip").ok_or("Expected a Core ZIP")?;
    let mut cmd = windows_powershell(STAGE_SCRIPT)?;
    cmd.env("AH_ZIP", ps_path(archive)).env("AH_SIZE", candidate.asset.size.to_string())
        .env("AH_ARCHIVE_SHA", &candidate.sha256).env("AH_INCOMING", ps_path(&stage.incoming))
        .env("AH_PACKAGE_PREFIX", prefix);
    digest(&capture(cmd, STAGE_WINDOW)?)
}

fn x64_pe(path: &Path) -> Result<(), String> {
    use std::io::{Seek, SeekFrom};
    let mut file = File::open(path).map_err(|e| e.to_string())?;
    let len = file.metadata().map_err(|e| e.to_string())?.len();
    let mut mz = [0u8; 64];
    file.read_exact(&mut mz).map_err(|_| "Incomplete PE header")?;
    let off = u32::from_le_bytes(mz[60..64].try_into().unwrap()) as u64;
    if &mz[..2] != b"MZ" || off < 64 || off + 26 > len || len > MAX_PE {
        return Err("Invalid Core executable".into());
    }
    file.seek(SeekFrom::Start(off)).map_err(|e| e.to_string())?;
    let mut pe = [0u8; 26];
    file.read_exact(&mut pe).map_err(|_| "Incomplete PE signature")?;
    let characteristics = u16::from_le_bytes([pe[22], pe[23]]);
    if &pe[..6] != b"PE\0\0\x64\x86" || characteristics & 0x0002 == 0
        || characteristics & 0x2000 != 0 || &pe[24..] != b"\x0b\x02"
    {
        return Err("Expected a Windows x64 executable".into());
    }
    Ok(())
}

/// Require an authenticated prepare and committed-before-exit sequence.
/// A lost commit might still stop the child later. An installer may resume
/// that exact old image, but never replace it on ambiguous evidence.
struct DrainError { message: String, maybe_committed: bool }
impl DrainError {
    fn safe(message: impl Into<String>) -> Self { Self { message: message.into(), maybe_committed: false } }
    fn uncertain(message: impl Into<String>) -> Self { Self { message: message.into(), maybe_committed: true } }
}
fn drain(c: &mut OwnedChild) -> Result<(), DrainError> {
    let io = c.control.as_mut().filter(|_| c.ready).ok_or_else(|| DrainError::safe("Current Core does not support owned drain"))?;
    io.send("prepare\n").map_err(DrainError::safe)?;
    let epoch = match io.recv(ACK_WINDOW) {
        Ok(Reply::Prepared(e)) if e != 0 => e,
        Ok(_) => return Err(DrainError::safe("Core refused to begin drain; installation skipped")),
        Err(e) => {
            // Closing stdin cancels a prepare whose reply was lost.
            c.control = None; c.ready = false;
            return Err(DrainError::safe(e));
        }
    };
    let until = Instant::now() + DRAIN_WINDOW;
    let committed = loop {
        if Instant::now() >= until {
            break Err(DrainError::safe("Active Core requests did not finish in the allotted time; installation skipped"));
        }
        // Even an interrupted write may have delivered the whole command.
        if let Err(e) = io.send(&format!("commit {epoch}\n")) {
            break Err(DrainError::uncertain(e));
        }
        match io.recv(ACK_WINDOW) {
            Ok(Reply::Committed) => break Ok(()),
            Ok(Reply::Busy) => thread::sleep(POLL),
            Ok(Reply::Stale) => break Err(DrainError::safe("Core drain expired; installation skipped")),
            Ok(_) => break Err(DrainError::uncertain("Unexpected Core drain reply; installation skipped")),
            Err(e) => break Err(DrainError::uncertain(e)),
        }
    };
    if let Err(mut error) = committed {
        let cancelled = io.send(&format!("cancel {epoch}\n")).and_then(|_| io.recv(ACK_WINDOW));
        if cancelled == Ok(Reply::Cancelled(epoch)) {
            error.maybe_committed = false;
        } else if cancelled != Ok(Reply::Stale) || error.maybe_committed {
            c.control = None; c.ready = false;
        }
        return Err(error);
    }
    let status = wait_exit(c, EXIT_WINDOW).map_err(DrainError::uncertain)?;
    if !status.success() {
        return Err(DrainError::uncertain(format!("Core shutdown reported {status}; executable not replaced")));
    }
    Ok(())
}

/// Only terminate the process represented by the existing owned OS handle.
fn force_stop(c: &mut OwnedChild, port: u16) -> Result<(), DrainError> {
    if !c.can_drain() || c.try_wait().map_err(|e| DrainError::safe(e.to_string()))?.is_some() {
        return Err(DrainError::safe("Owned Core is no longer live; force replacement not attempted"));
    }
    listener_owned(c.id(), port).map_err(DrainError::safe)?;
    if c.try_wait().map_err(|e| DrainError::safe(e.to_string()))?.is_some() {
        return Err(DrainError::safe("Owned Core exited before force replacement"));
    }
    // Kill on the original process handle, never by process name or a reopened PID.
    c.kill().map_err(|e| DrainError::uncertain(format!("Could not terminate owned Core: {e}")))?;
    wait_exit(c, FORCE_EXIT_WINDOW).map_err(DrainError::uncertain)?;
    Ok(())
}

fn listen_ready(port: u16) -> bool {
    let wait = Duration::from_millis(450);
    let Ok(mut conn) = TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], port)), wait) else { return false; };
    let _ = conn.set_read_timeout(Some(wait));
    let _ = conn.set_write_timeout(Some(wait));
    if write!(conn, "GET /health/live HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n").is_err() { return false; }
    let mut raw = Vec::new();
    if conn.take(4096).read_to_end(&mut raw).is_err() { return false; }
    let Some((head, body)) = std::str::from_utf8(&raw).ok().and_then(|s| s.split_once("\r\n\r\n")) else { return false; };
    head.starts_with("HTTP/1.1 200 ") && serde_json::from_str::<serde_json::Value>(body)
        .is_ok_and(|v| v.get("status").and_then(|v| v.as_str()) == Some("ok"))
}

fn listener_owned(pid: u32, port: u16) -> Result<(), String> {
    let mut cmd = windows_powershell(r#"
$ErrorActionPreference='Stop'
# NetTCPIP resides under System32, beside Windows PowerShell.
$mod=Join-Path $PSHOME 'Modules\NetTCPIP\NetTCPIP.psd1'
Import-Module -Name $mod -ErrorAction Stop
$owners=@(Get-NetTCPConnection -LocalPort ([int]$env:AH_PORT) -State Listen |
  Where-Object { $_.LocalAddress -in @('127.0.0.1','0.0.0.0','::','::ffff:127.0.0.1') } |
  Select-Object -ExpandProperty OwningProcess -Unique)
if($owners.Count -ne 1 -or $owners[0] -ne [int]$env:AH_OWNER_PID){throw 'Loopback listener does not belong to the owned Core'}
"#)?;
    cmd.env("AH_PORT", port.to_string()).env("AH_OWNER_PID", pid.to_string());
    capture(cmd, Duration::from_secs(8)).map(|_| ())
}

// A detached service never becomes an OwnedChild. This separate Windows
// process HANDLE exists exclusively for one explicit manual Force operation.
mod detached_process {
    use std::{ffi::{c_void, OsString}, io, os::windows::{ffi::OsStringExt, io::{AsRawHandle, FromRawHandle, OwnedHandle}},
        path::{Path, PathBuf}, time::Duration};

    type Handle = *mut c_void;
    #[repr(C)]
    #[derive(Default)]
    struct FileTime { low: u32, high: u32 }
    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> Handle;
        fn GetProcessId(process: Handle) -> u32;
        fn GetProcessTimes(process: Handle, created: *mut FileTime, exited: *mut FileTime,
            kernel: *mut FileTime, user: *mut FileTime) -> i32;
        fn QueryFullProcessImageNameW(process: Handle, flags: u32, name: *mut u16, size: *mut u32) -> i32;
        fn WaitForSingleObject(handle: Handle, millis: u32) -> u32;
        fn TerminateProcess(process: Handle, exit_code: u32) -> i32;
    }
    #[link(name = "iphlpapi")]
    extern "system" {
        fn GetExtendedTcpTable(table: *mut c_void, size: *mut u32, order: i32,
            family: u32, class: i32, reserved: u32) -> u32;
    }
    const WAIT_OBJECT_0: u32 = 0;
    const WAIT_TIMEOUT: u32 = 258;
    const MAX_TABLE: u32 = 8 * 1024 * 1024;
    const TCP_TABLE_OWNER_PID_LISTENER: i32 = 3;

    fn read_u32(bytes: &[u8], offset: usize) -> Result<u32, String> {
        Ok(u32::from_le_bytes(bytes.get(offset..offset + 4)
            .ok_or("Truncated TCP listener table")?.try_into().map_err(|_| "Invalid TCP table word")?))
    }

    // MIB_TCPROW_OWNER_PID (24 B) and MIB_TCP6ROW_OWNER_PID (56 B);
    // only an explicit IPv4 127.0.0.1 listener is eligible. Include every
    // matching port, even wildcard/IPv6, in ambiguity and free-port checks.
    fn port_rows(bytes: &[u8], ipv6: bool, port: u16) -> Result<Vec<(bool, u32)>, String> {
        let count = read_u32(bytes, 0)? as usize;
        let width = if ipv6 { 56 } else { 24 };
        let end = count.checked_mul(width).and_then(|n| n.checked_add(4))
            .ok_or("Oversized TCP listener table")?;
        if end > bytes.len() { return Err("Truncated TCP listener rows".into()); }
        let mut rows = Vec::new();
        for row in bytes[4..end].chunks_exact(width) {
            let (port_offset, state_offset, pid_offset) = if ipv6 { (20, 48, 52) } else { (8, 0, 20) };
            if u16::from_be(read_u32(row, port_offset)? as u16) != port { continue; }
            if read_u32(row, state_offset)? != 2 { return Err("Invalid TCP listener state".into()); }
            let exact_loopback = !ipv6 && row[4..8] == [127u8, 0, 0, 1];
            let pid = read_u32(row, pid_offset)?;
            if pid == 0 { return Err("TCP listener has no process identity".into()); }
            rows.push((exact_loopback, pid));
        }
        Ok(rows)
    }

    fn table(ipv6: bool, port: u16) -> Result<Vec<(bool, u32)>, String> {
        let family = if ipv6 { 23 } else { 2 }; // AF_INET6 / AF_INET on Windows.
        let mut size = 0u32;
        let rc = unsafe { GetExtendedTcpTable(std::ptr::null_mut(), &mut size, 0,
            family, TCP_TABLE_OWNER_PID_LISTENER, 0) };
        if !matches!(rc, 0 | 122) { return Err(format!("TCP listener query failed ({rc})")); }
        for _ in 0..4 {
            if !(4..=MAX_TABLE).contains(&size) { return Err("Unusable TCP listener table size".into()); }
            // DWORD-aligned, initialized storage; the API writes at most size bytes.
            let mut words = vec![0u32; (size as usize + 3) / 4];
            let rc = unsafe { GetExtendedTcpTable(words.as_mut_ptr().cast(), &mut size, 0,
                family, TCP_TABLE_OWNER_PID_LISTENER, 0) };
            if rc == 122 { continue; }
            if rc != 0 || size < 4 || size as usize > words.len() * 4 {
                return Err(format!("TCP listener read failed ({rc})"));
            }
            let bytes = unsafe { std::slice::from_raw_parts(words.as_ptr().cast::<u8>(), size as usize) };
            return port_rows(bytes, ipv6, port);
        }
        Err("TCP listener table changed repeatedly; force replacement refused".into())
    }

    fn both(port: u16) -> Result<Vec<(bool, u32)>, String> {
        let mut rows = table(false, port)?;
        rows.extend(table(true, port)?);
        Ok(rows)
    }
    fn exact_listener(port: u16) -> Result<u32, String> {
        match both(port)?.as_slice() {
            [(true, pid)] => Ok(*pid),
            _ => Err("Force replacement requires exactly one selected IPv4 loopback listener; no wildcard or IPv6".into()),
        }
    }
    pub(super) fn listener_ready(pid: u32, port: u16) -> Result<bool, String> {
        match both(port)?.as_slice() {
            [] => Ok(false),
            [(true, owner)] if *owner == pid => Ok(true),
            _ => Err("Updated Core does not exclusively own the exact IPv4 loopback listener".into()),
        }
    }
    pub(super) fn port_clear(port: u16) -> Result<(), String> {
        if both(port)?.is_empty() { Ok(()) } else {
            Err("Selected TCP port still has a listener; no replacement or restart attempted".into())
        }
    }

    #[derive(PartialEq, Eq)]
    struct Identity { pid: u32, created: u64, exe: PathBuf }

    pub(super) enum Stop { Exited, Refused(String), Uncertain(String) }
    pub(super) struct Binding { handle: OwnedHandle, identity: Identity }
    impl Binding {
        fn raw(&self) -> Handle { self.handle.as_raw_handle() }
        fn inspect(handle: Handle) -> Result<Identity, String> {
            let pid = unsafe { GetProcessId(handle) };
            let (mut created, mut exited, mut kernel, mut user) = (FileTime::default(), FileTime::default(), FileTime::default(), FileTime::default());
            if pid == 0 || unsafe { GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user) } == 0 {
                return Err(format!("Process identity unavailable: {}", io::Error::last_os_error()));
            }
            let created = ((created.high as u64) << 32) | created.low as u64;
            if created == 0 { return Err("Process creation FILETIME unavailable".into()); }
            let mut path = vec![0u16; 32768];
            let mut len = path.len() as u32;
            if unsafe { QueryFullProcessImageNameW(handle, 0, path.as_mut_ptr(), &mut len) } == 0 ||
                len == 0 || len as usize >= path.len()
            { return Err(format!("Process image path unavailable: {}", io::Error::last_os_error())); }
            let exe = PathBuf::from(OsString::from_wide(&path[..len as usize]))
                .canonicalize().map_err(|e| format!("Process image canonicalization failed: {e}"))?;
            Ok(Identity { pid, created, exe })
        }
        pub(super) fn acquire(exe: &Path, port: u16) -> Result<Self, String> {
            let pid = exact_listener(port)?;
            if pid == std::process::id() { return Err("Refused to select Console itself".into()); }
            // QUERY_LIMITED_INFORMATION | SYNCHRONIZE | PROCESS_TERMINATE.
            let raw = unsafe { OpenProcess(0x1000 | 0x0010_0000 | 0x0001, 0, pid) };
            if raw.is_null() { return Err(format!("Cannot bind selected process HANDLE: {}", io::Error::last_os_error())); }
            // Owned once, never reopened by PID for termination or recovery.
            let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
            let identity = Self::inspect(handle.as_raw_handle())?;
            if identity.pid != pid || identity.exe.as_path() != exe { return Err("Listening process is not the selected canonical Core".into()); }
            let bound = Self { handle, identity };
            bound.verify(exe, port)?;
            Ok(bound)
        }
        #[cfg(test)]
        pub(super) fn test_pid(&self) -> u32 { self.identity.pid }
        pub(super) fn exited(&self) -> Result<bool, String> {
            match unsafe { WaitForSingleObject(self.raw(), 0) } {
                WAIT_OBJECT_0 => Ok(true),
                WAIT_TIMEOUT => Ok(false),
                _ => Err(format!("Process wait unavailable: {}", io::Error::last_os_error())),
            }
        }
        pub(super) fn verify(&self, exe: &Path, port: u16) -> Result<(), String> {
            if self.exited()? || Self::inspect(self.raw())? != self.identity || self.identity.exe.as_path() != exe ||
                exact_listener(port)? != self.identity.pid || self.exited()?
            { return Err("Selected Core identity/listener changed; force replacement refused".into()); }
            Ok(())
        }
        pub(super) fn terminate_and_wait(&self, window: Duration) -> Stop {
            // Call only immediately after the caller's final verified binding.
            // No PID lookup, no process-name stop, no second termination attempt.
            #[cfg(test)]
            let (inject_refusal, inject_timeout) = super::detached_test_jobs::take_stop_injection(&self.identity.exe);
            #[cfg(not(test))]
            let (inject_refusal, inject_timeout) = (false, false);
            let terminated = if inject_refusal { 0 } else { unsafe { TerminateProcess(self.raw(), 1) } };
            if terminated == 0 {
                let error = if inject_refusal { "TerminateProcess refused: synthetic test injection".into() }
                    else { format!("TerminateProcess refused: {}", io::Error::last_os_error()) };
                return match self.exited() {
                    Ok(false) => Stop::Refused(error),
                    Ok(true) | Err(_) => Stop::Uncertain(error),
                };
            }
            let wait = if inject_timeout { WAIT_TIMEOUT }
                else { unsafe { WaitForSingleObject(self.raw(), window.as_millis() as u32) } };
            match wait {
                WAIT_OBJECT_0 => Stop::Exited,
                WAIT_TIMEOUT => Stop::Uncertain("Selected Core exit not confirmed before timeout".into()),
                _ => Stop::Uncertain(format!("Selected Core exit wait failed: {}", io::Error::last_os_error())),
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        fn put(b: &mut [u8], at: usize, n: u32) { b[at..at+4].copy_from_slice(&n.to_le_bytes()); }
        #[test]
        fn detached_listener_parser_checks_both_families_and_bounds() {
            let port = 18765u16;
            let mut v4 = [0u8; 52];
            put(&mut v4, 0, 2);
            put(&mut v4, 4, 2); v4[8..12].copy_from_slice(&[127,0,0,1]);
            put(&mut v4, 12, port.to_be() as u32); put(&mut v4, 24, 41);
            put(&mut v4, 28, 2); put(&mut v4, 36, port.to_be() as u32); put(&mut v4, 48, 42);
            assert_eq!(port_rows(&v4, false, port).unwrap(), vec![(true,41),(false,42)]);
            assert!(port_rows(&v4[..51], false, port).is_err());
            assert!(port_rows(&v4, false, port+1).unwrap().is_empty());
            let mut v6 = [0u8; 60];
            put(&mut v6, 0, 1); v6[19]=1; put(&mut v6, 24, port.to_be() as u32);
            put(&mut v6, 52, 2); put(&mut v6, 56, 43);
            assert_eq!(port_rows(&v6, true, port).unwrap(), vec![(false,43)]);
            put(&mut v6, 52, 5); assert!(port_rows(&v6, true, port).is_err());
        }
    }
}

// Only detached synthetic test fixtures register a JobObject. Every launch
// in that exact directory is assigned under the registry mutex before its
// Child can leave spawn. Closing the test job on panic also kills any fixture
// still held by an asynchronous service worker. A tombstone refuses late
// launches into the same exact fixture path after test cleanup.
#[cfg(test)]
mod detached_test_jobs {
    use std::{ffi::c_void, fs::OpenOptions, io, os::windows::{fs::OpenOptionsExt, io::{AsRawHandle, FromRawHandle, OwnedHandle}},
        path::{Path, PathBuf}, process::{Child, Command}, sync::Mutex};

    type Handle = *mut c_void;
    #[repr(C)]
    #[derive(Default)]
    struct Basic {
        process_time: i64, job_time: i64, limit_flags: u32, min_working_set: usize, max_working_set: usize,
        active_processes: u32, affinity: usize, priority: u32, scheduling: u32,
    }
    #[repr(C)]
    #[derive(Default)]
    struct Counters { read_ops: u64, write_ops: u64, other_ops: u64, read_bytes: u64, write_bytes: u64, other_bytes: u64 }
    #[repr(C)]
    #[derive(Default)]
    struct Extended {
        basic: Basic, io: Counters, process_mem: usize, job_mem: usize, peak_process_mem: usize, peak_job_mem: usize,
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn CreateJobObjectW(attributes: *const c_void, name: *const u16) -> Handle;
        fn SetInformationJobObject(job: Handle, class: i32, info: *const c_void, size: u32) -> i32;
        fn AssignProcessToJobObject(job: Handle, process: Handle) -> i32;
    }
    #[derive(Clone, Copy)]
    pub(super) enum Injection { Refuse, WaitTimeout }
    struct Entry { dir: PathBuf, job: Option<OwnedHandle>, injection: Option<Injection>, expect_pins: bool, checked_starts: usize }
    static JOBS: Mutex<Vec<Entry>> = Mutex::new(Vec::new());
    pub(super) struct Scope { dir: PathBuf }
    impl Scope {
        pub(super) fn new(dir: &Path) -> Result<Self, String> {
            let dir = dir.canonicalize().map_err(|e| e.to_string())?;
            let raw = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            if raw.is_null() { return Err(format!("Synthetic fixture JobObject: {}", io::Error::last_os_error())); }
            let job = unsafe { OwnedHandle::from_raw_handle(raw) };
            let mut limits = Extended::default();
            limits.basic.limit_flags = 0x2000; // JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
            if unsafe { SetInformationJobObject(job.as_raw_handle(), 9,
                (&limits as *const Extended).cast(), std::mem::size_of::<Extended>() as u32) } == 0
            { return Err(format!("Synthetic fixture JobObject policy: {}", io::Error::last_os_error())); }
            let mut jobs = JOBS.lock().map_err(|e| e.to_string())?;
            if jobs.iter().any(|entry| entry.dir == dir) { return Err("Synthetic fixture scope reused".into()); }
            jobs.push(Entry { dir: dir.clone(), job: Some(job), injection: None, expect_pins: false, checked_starts: 0 });
            Ok(Self { dir })
        }
        pub(super) fn require_pinned_starts(&self) {
            JOBS.lock().unwrap().iter_mut().find(|entry| entry.dir == self.dir).unwrap().expect_pins = true;
        }
        pub(super) fn checked_starts(&self) -> usize {
            JOBS.lock().unwrap().iter().find(|entry| entry.dir == self.dir).unwrap().checked_starts
        }
        pub(super) fn inject(&self, value: Injection) {
            let mut jobs = JOBS.lock().unwrap();
            let item = jobs.iter_mut().find(|entry| entry.dir == self.dir).unwrap();
            assert!(item.job.is_some() && item.injection.is_none());
            item.injection = Some(value);
        }
    }
    impl Drop for Scope {
        fn drop(&mut self) {
            let mut jobs = JOBS.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(entry) = jobs.iter_mut().find(|entry| entry.dir == self.dir) {
                // The kernel closes the kill-on-close job here, even when a
                // worker owns the Child and its result receiver is dropped.
                drop(entry.job.take());
                entry.injection = None;
            }
        }
    }
    pub(super) fn spawn(cmd: &mut Command, dir: &Path) -> Result<Child, String> {
        let mut jobs = JOBS.lock().map_err(|e| e.to_string())?;
        let Some(entry) = jobs.iter_mut().find(|entry| entry.dir.as_path() == dir) else {
            drop(jobs);
            return cmd.spawn().map_err(|e| format!("Gateway launch failed: {e}"));
        };
        let job = entry.job.as_ref().ok_or("Synthetic fixture job already closed; refusing late launch")?;
        if entry.expect_pins {
            for path in [dir.join("config.yaml"), dir.join(super::EXE_NAME)] {
                // These are access-only probes on exact test files. Never
                // write, truncate, rename/delete or operate production files.
                let write_denied = OpenOptions::new().write(true).share_mode(7).open(&path)
                    .err().and_then(|e| e.raw_os_error()) == Some(32);
                let delete_denied = OpenOptions::new().read(true).access_mode(0x0001_0000).share_mode(7).open(&path)
                    .err().and_then(|e| e.raw_os_error()) == Some(32); // request DELETE, no action
                if !write_denied || !delete_denied {
                    return Err("Synthetic candidate startup did not retain config/image no-write/no-delete pins".into());
                }
            }
            entry.checked_starts += 1;
        }
        let mut child = cmd.spawn().map_err(|e| e.to_string())?;
        if unsafe { AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) } == 0 {
            let e = io::Error::last_os_error();
            // A deliberately bad synthetic binary may have already exited
            // before assignment. Its original handle is signaled; no leak.
            if child.try_wait().map_err(|wait| wait.to_string())?.is_some() { return Ok(child); }
            // This exact Child was spawned by this test. No name/PID sweep.
            if let Err(stop) = child.kill() {
                if child.try_wait().map_err(|wait| wait.to_string())?.is_some() { return Ok(child); }
                return Err(format!("Synthetic fixture job failed: {e}; exact cleanup failed: {stop}"));
            }
            super::wait_exit(&mut child, std::time::Duration::from_secs(5))
                .map_err(|wait| format!("Synthetic fixture job failed: {e}; cleanup wait failed: {wait}"))?;
            return Err(format!("Synthetic fixture job assignment failed: {e}; child cleaned"));
        }
        Ok(child)
    }
    pub(super) fn take_stop_injection(exe: &Path) -> (bool, bool) {
        let mut jobs = JOBS.lock().unwrap_or_else(|e| e.into_inner());
        let Some(entry) = jobs.iter_mut().find(|entry| Some(entry.dir.as_path()) == exe.parent()) else {
            return (false, false);
        };
        match entry.injection.take() {
            Some(Injection::Refuse) => (true, false),
            Some(Injection::WaitTimeout) => (false, true),
            None => (false, false),
        }
    }
}

// Windows file identity and sharing guards for detached Force only.
// Files deny write/delete sharing; selected directories deny deletion/rename
// while still permitting ordinary service child-file operations.
mod detached_pins {
    use std::{ffi::{c_void, OsString}, fs::{self, File, OpenOptions},
        io::{self, Read, Seek, SeekFrom}, os::windows::{ffi::OsStringExt, fs::{MetadataExt, OpenOptionsExt}, io::AsRawHandle},
        path::{Path, PathBuf}};
    type Handle = *mut c_void;
    const FILE_SHARE_READ: u32 = 1;
    const FILE_SHARE_WRITE: u32 = 2;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

    #[repr(C)]
    #[derive(Default)]
    struct FileTime { low: u32, high: u32 }
    #[repr(C)]
    #[derive(Default)]
    struct FileInfo {
        attributes: u32, created: FileTime, accessed: FileTime, written: FileTime,
        volume: u32, size_high: u32, size_low: u32, links: u32, index_high: u32, index_low: u32,
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetFinalPathNameByHandleW(file: Handle, path: *mut u16, capacity: u32, flags: u32) -> u32;
        fn GetFileInformationByHandle(file: Handle, info: *mut FileInfo) -> i32;
    }
    #[link(name = "bcrypt")]
    extern "system" {
        fn BCryptOpenAlgorithmProvider(out: *mut Handle, algorithm: *const u16, implementation: *const u16, flags: u32) -> i32;
        fn BCryptCloseAlgorithmProvider(algorithm: Handle, flags: u32) -> i32;
        fn BCryptCreateHash(algorithm: Handle, hash: *mut Handle, object: *mut u8, object_len: u32,
            secret: *mut u8, secret_len: u32, flags: u32) -> i32;
        fn BCryptHashData(hash: Handle, input: *mut u8, len: u32, flags: u32) -> i32;
        fn BCryptFinishHash(hash: Handle, output: *mut u8, len: u32, flags: u32) -> i32;
        fn BCryptDestroyHash(hash: Handle) -> i32;
    }
    struct Algorithm(Handle);
    impl Drop for Algorithm { fn drop(&mut self) { unsafe { BCryptCloseAlgorithmProvider(self.0, 0); } } }
    struct Hash(Handle);
    impl Drop for Hash { fn drop(&mut self) { unsafe { BCryptDestroyHash(self.0); } } }
    fn nt_ok(status: i32, operation: &str) -> Result<(), String> {
        if status >= 0 { Ok(()) } else { Err(format!("{operation}: CNG status 0x{:08x}", status as u32)) }
    }
    fn pinned_sha(file: &mut File, limit: u64) -> Result<String, String> {
        let len = file.metadata().map_err(|e| e.to_string())?.len();
        if len > limit { return Err("Pinned file exceeds verification limit".into()); }
        file.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
        let mut algorithm = std::ptr::null_mut();
        let id = [b'S' as u16, b'H' as u16, b'A' as u16, b'2' as u16, b'5' as u16, b'6' as u16, 0];
        nt_ok(unsafe { BCryptOpenAlgorithmProvider(&mut algorithm, id.as_ptr(), std::ptr::null(), 0) },
            "BCryptOpenAlgorithmProvider")?;
        if algorithm.is_null() { return Err("CNG algorithm handle missing".into()); }
        let algorithm = Algorithm(algorithm);
        let mut hash = std::ptr::null_mut();
        // Win7+ allocates and frees its own hash object when buffer/len are zero.
        nt_ok(unsafe { BCryptCreateHash(algorithm.0, &mut hash, std::ptr::null_mut(), 0,
            std::ptr::null_mut(), 0, 0) }, "BCryptCreateHash")?;
        if hash.is_null() { return Err("CNG hash handle missing".into()); }
        let hash = Hash(hash); // destroyed before the algorithm provider, also on error
        let mut read = 0u64;
        let mut buffer = [0u8; 65536];
        loop {
            let bytes = file.read(&mut buffer).map_err(|e| e.to_string())?;
            if bytes == 0 { break; }
            read = read.checked_add(bytes as u64).ok_or("Pinned file length overflow")?;
            if read > len { return Err("Pinned file length changed".into()); }
            nt_ok(unsafe { BCryptHashData(hash.0, buffer.as_mut_ptr(), bytes as u32, 0) }, "BCryptHashData")?;
        }
        if read != len { return Err("Pinned file length changed".into()); }
        let mut output = [0u8; 32];
        nt_ok(unsafe { BCryptFinishHash(hash.0, output.as_mut_ptr(), output.len() as u32, 0) }, "BCryptFinishHash")?;
        Ok(output.iter().map(|byte| format!("{byte:02x}")).collect::<Vec<_>>().join(""))
    }
    #[derive(Clone, Copy, PartialEq, Eq)]
    pub(super) struct Identity { volume: u32, index: u64 }
    struct Pin {
        file: File,
        path: PathBuf,
        directory: bool,
        identity: Identity,
    }
    fn identity(file: &File, path: &Path, directory: bool) -> Result<Identity, String> {
        let metadata = file.metadata().map_err(|e| e.to_string())?;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 ||
            (if directory { !metadata.is_dir() } else { !metadata.is_file() })
        { return Err("Selected opened object is not an ordinary file/directory".into()); }
        let mut info = FileInfo::default();
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 ||
            info.attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        { return Err(format!("Pinned file identity unavailable: {}", io::Error::last_os_error())); }
        let index = ((info.index_high as u64) << 32) | info.index_low as u64;
        if index == 0 || (!directory && info.links != 1) {
            return Err("Pinned file must have a reliable identity and exactly one link".into());
        }
        let mut name = vec![0u16; 32768];
        let length = unsafe { GetFinalPathNameByHandleW(file.as_raw_handle(), name.as_mut_ptr(), name.len() as u32, 0) };
        if length == 0 || length as usize >= name.len() {
            return Err(format!("Pinned canonical path unavailable: {}", io::Error::last_os_error()));
        }
        let actual = PathBuf::from(OsString::from_wide(&name[..length as usize]));
        if actual.as_path() != path {
            return Err("Opened handle does not match the expected canonical path".into());
        }
        Ok(Identity { volume: info.volume, index })
    }
    fn open(path: &Path, directory: bool) -> Result<File, String> {
        let flags = FILE_FLAG_OPEN_REPARSE_POINT | if directory { FILE_FLAG_BACKUP_SEMANTICS } else { 0 };
        let share = FILE_SHARE_READ | if directory { FILE_SHARE_WRITE } else { 0 };
        let metadata = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 ||
            (if directory { !metadata.is_dir() } else { !metadata.is_file() })
        { return Err("Force pin refuses links or reparse points".into()); }
        if path.canonicalize().map_err(|e| e.to_string())?.as_path() != path {
            return Err("Force pin requires the exact canonical path".into());
        }
        OpenOptions::new().read(true).share_mode(share).custom_flags(flags).open(path)
            .map_err(|e| format!("Cannot safely pin {} (in use or inaccessible): {e}", path.display()))
    }
    impl Pin {
        fn open(path: &Path, directory: bool) -> Result<Self, String> {
            let file = open(path, directory)?;
            let identity = identity(&file, path, directory)?;
            Ok(Self { file, path: path.to_path_buf(), directory, identity })
        }
        fn verify(&self) -> Result<(), String> {
            if identity(&self.file, &self.path, self.directory)? != self.identity {
                return Err("Retained file HANDLE identity changed".into());
            }
            // Re-open read-only, compare filesystem identity to the retained
            // handle, then drop only this probe; the actual pin stays held.
            let probe = open(&self.path, self.directory)?;
            if identity(&probe, &self.path, self.directory)? != self.identity {
                return Err("Pinned path no longer resolves to the retained file HANDLE".into());
            }
            Ok(())
        }
    }

    pub(super) struct DirectoryPin(Pin);
    impl DirectoryPin {
        pub(super) fn open(path: &Path) -> Result<Self, String> { Ok(Self(Pin::open(path, true)?)) }
        pub(super) fn verify(&self, path: &Path) -> Result<(), String> {
            if self.0.path.as_path() != path { return Err("Selected directory pin mismatch".into()); }
            self.0.verify()
        }
        pub(super) fn receipt(&self) -> Identity { self.0.identity }
        pub(super) fn require_receipt(&self, path: &Path, receipt: Identity) -> Result<(), String> {
            if self.0.identity != receipt {
                return Err("Original deployment directory identity changed; restart refused".into());
            }
            self.verify(path)
        }
    }

    /// The filesystem deletes this exact newly-created lock object on HANDLE
    /// close. No Drop implementation, pathname unlink or stale path cleanup.
    pub(super) struct DeploymentLock { file: File, path: PathBuf, identity: Identity }
    impl DeploymentLock {
        pub(super) fn take(dir: &Path) -> Result<Self, String> {
            const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;
            // CREATE_NEW + exclusive sharing also excludes the existing
            // owned installer lock. A conflicting/access-denied lock refuses.
            let path = dir.join(".harbor-core-update.lock");
            let file = OpenOptions::new().read(true).write(true).create_new(true)
                .access_mode(0x8000_0000 | 0x4000_0000 | 0x0001_0000) // GENERIC_READ | GENERIC_WRITE | DELETE
                .share_mode(0).custom_flags(FILE_FLAG_DELETE_ON_CLOSE | FILE_FLAG_OPEN_REPARSE_POINT)
                .open(&path).map_err(|e| format!("Cannot reserve detached deployment with exact lock HANDLE: {e}"))?;
            let identity = identity(&file, &path, false)?;
            Ok(Self { file, path, identity })
        }
        pub(super) fn verify(&self, dir: &Path) -> Result<(), String> {
            // Exclusive handle cannot be reopened as a probe. Its retained
            // file identity and final pathname plus directory pin receipt
            // are the evidence, not path existence or a fresh open.
            if self.path != dir.join(".harbor-core-update.lock") ||
                identity(&self.file, &self.path, false)? != self.identity
            { return Err("Original detached lock HANDLE/path changed; restart refused".into()); }
            Ok(())
        }
    }
    pub(super) struct FilePin(Pin);
    impl FilePin {
        pub(super) fn open(path: &Path) -> Result<Self, String> { Ok(Self(Pin::open(path, false)?)) }
        pub(super) fn hash(&mut self, limit: u64) -> Result<String, String> {
            self.0.verify()?;
            let sha = pinned_sha(&mut self.0.file, limit)?;
            self.0.verify()?;
            Ok(sha)
        }
        pub(super) fn require(&mut self, expected: &str, limit: u64) -> Result<(), String> {
            if self.hash(limit)? != expected { return Err("Pinned file SHA-256 mismatch".into()); }
            Ok(())
        }
        pub(super) fn read_small(&mut self, limit: u64) -> Result<Vec<u8>, String> {
            self.0.verify()?;
            self.0.file.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
            let mut out = Vec::new();
            (&mut self.0.file).take(limit + 1).read_to_end(&mut out).map_err(|e| e.to_string())?;
            if out.len() as u64 > limit { return Err("Pinned config exceeds verification limit".into()); }
            self.0.verify()?;
            Ok(out)
        }
    }
    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn detached_stage_drop_preserves_replaced_path_and_original_diagnostics() {
            let parent = super::super::Stage::new(&std::env::temp_dir()).unwrap();
            let stage = super::super::Stage::new_detached(&parent.root).unwrap();
            let path = stage.root.clone();
            let moved = parent.root.join("relocated-detached-stage");
            fs::write(&stage.incoming, b"original synthetic PE").unwrap();
            // Only paths within the unique synthetic root are moved.
            fs::rename(&path, &moved).unwrap();
            fs::create_dir(&path).unwrap();
            fs::write(&stage.incoming, b"replacement synthetic file").unwrap();
            drop(stage);
            assert_eq!(fs::read(path.join(super::super::EXE_NAME)).unwrap(), b"replacement synthetic file");
            assert_eq!(fs::read(moved.join(super::super::EXE_NAME)).unwrap(), b"original synthetic PE");
            fs::remove_file(path.join(super::super::EXE_NAME)).unwrap();
            fs::remove_file(moved.join(super::super::EXE_NAME)).unwrap();
            fs::remove_dir(path).unwrap();
            fs::remove_dir(moved).unwrap();
        }

        #[test]
        fn detached_lock_closes_only_original_handle_and_directory_receipt_refuses_change() {
            let parent = super::super::Stage::new(&std::env::temp_dir()).unwrap();
            let dir = parent.root.join("detached-deployment");
            let other = parent.root.join("different-deployment");
            fs::create_dir(&dir).unwrap();
            fs::create_dir(&other).unwrap();
            let dir = dir.canonicalize().unwrap();
            let other = other.canonicalize().unwrap();
            let pin = DirectoryPin::open(&dir).unwrap();
            let receipt = pin.receipt();
            let lock = DeploymentLock::take(&dir).unwrap();
            lock.verify(&dir).unwrap();
            assert!(DeploymentLock::take(&dir).is_err());
            assert!(super::super::Lock::take(&dir).is_err());
            let other_pin = DirectoryPin::open(&other).unwrap();
            assert!(other_pin.require_receipt(&other, receipt).is_err());
            drop(other_pin);
            fs::remove_dir(other).unwrap();
            drop(pin);
            // Simulate the uncertain-wait interval. Windows may refuse the
            // directory rename while the exclusive lock HANDLE stays open;
            // if it permits it, old HANDLE close must not unlink the new name.
            let moved = parent.root.join("relocated-detached-deployment");
            let lock_name = ".harbor-core-update.lock";
            if fs::rename(&dir, &moved).is_ok() {
                fs::create_dir(&dir).unwrap();
                fs::write(dir.join(lock_name), b"replacement directory sentinel").unwrap();
                let replacement = DirectoryPin::open(&dir).unwrap();
                assert!(replacement.require_receipt(&dir, receipt).and_then(|_| lock.verify(&dir)).is_err());
                drop(lock);
                assert_eq!(fs::read(dir.join(lock_name)).unwrap(), b"replacement directory sentinel");
                drop(replacement);
                fs::remove_file(dir.join(lock_name)).unwrap();
                // The old lock is expected to have been deleted by its HANDLE close.
                assert!(!moved.join(lock_name).exists());
                fs::remove_dir(moved).unwrap();
            } else {
                lock.verify(&dir).unwrap();
                drop(lock);
                assert!(!dir.join(lock_name).exists());
            }
            fs::remove_dir(dir).unwrap();
        }

        #[test]
        fn pins_hash_actual_file_and_deny_concurrent_write_and_delete() {
            let fixture = super::super::Stage::new(&std::env::temp_dir()).unwrap();
            let root = fixture.root.canonicalize().unwrap();
            let path = root.join("fixture.txt");
            let moved = root.join("fixture-moved.txt");
            fs::write(&path, b"abc").unwrap();
            let dir = DirectoryPin::open(&root).unwrap();
            let mut pin = FilePin::open(&path).unwrap();
            assert_eq!(pin.hash(64).unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
            assert!(pin.hash(2).is_err());
            assert!(OpenOptions::new().write(true).open(&path).is_err());
            assert!(fs::rename(&path, &moved).is_err());
            assert!(fs::remove_file(&path).is_err());
            drop(pin);
            // Directory pin prevents directory replacement, not child file changes.
            dir.verify(&root).unwrap();
            fs::rename(&path, &moved).unwrap();
            fs::remove_file(&moved).unwrap();
        }
    }
}

fn startup(c: &mut OwnedChild, port: u16) -> Result<(), String> {
    let until = Instant::now() + READY_WINDOW;
    while Instant::now() < until {
        if let Some(exit) = c.try_wait().map_err(|e| e.to_string())? { return Err(format!("Updated Core exited: {exit}")); }
        c.observe_ready();
        if c.can_drain() && listen_ready(port) {
            listener_owned(c.id(), port)?;
            if c.try_wait().map_err(|e| e.to_string())?.is_none() && listen_ready(port) { return Ok(()); }
        }
        thread::sleep(POLL);
    }
    Err("Updated Core did not acknowledge ownership and pass local health check".into())
}

const REPLACE_SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
function Hash([string]$p) { (Get-FileHash -LiteralPath $p -Algorithm SHA256).Hash.ToLowerInvariant() }
if ((Hash $env:AH_OLD) -ne $env:AH_OLD_SHA) { throw 'Installed Core changed during update' }
if ((Hash $env:AH_NEW) -ne $env:AH_NEW_SHA) { throw 'Staged Core changed during update' }
if ([IO.File]::Exists($env:AH_BACKUP) -or [IO.Directory]::Exists($env:AH_BACKUP)) { throw 'Core backup destination must not already exist' }
foreach($p in @($env:AH_OLD,$env:AH_NEW)) {
  if (([IO.File]::GetAttributes($p) -band [IO.FileAttributes]::ReparsePoint) -ne 0) { throw 'Link refused' }
}
[IO.File]::Replace($env:AH_NEW, $env:AH_OLD, $env:AH_BACKUP)
if ((Hash $env:AH_OLD) -ne $env:AH_NEW_SHA -or (Hash $env:AH_BACKUP) -ne $env:AH_OLD_SHA) {
  throw 'Core replacement readback mismatch'
}
"#;

fn replace(old: &Path, old_sha: &str, new: &Path, new_sha: &str, backup: &Path) -> Result<(), String> {
    let mut cmd = windows_powershell(REPLACE_SCRIPT)?;
    cmd.env("AH_OLD", ps_path(old)).env("AH_OLD_SHA", old_sha).env("AH_NEW", ps_path(new))
        .env("AH_NEW_SHA", new_sha).env("AH_BACKUP", ps_path(backup));
    capture(cmd, STAGE_WINDOW).map(|_| ())
}

/// This helper is only for the candidate just launched by this operation.
fn stop_failed_candidate(child: &mut OwnedChild) -> Result<(), String> {
    if child.try_wait().map_err(|e| e.to_string())?.is_none() {
        child.kill().map_err(|e| format!("Failed candidate did not stop: {e}"))?;
        wait_exit(child, Duration::from_secs(5))?;
    }
    Ok(())
}

pub(super) fn install(
    child: &mut Option<OwnedChild>, candidate: &Candidate, archive: &Path, current_version: &str, port: u16,
    mode: CoreInstallMode, intent: CoreInstallIntent,
) -> Result<String, String> {
    if !intent.permits(candidate, current_version, mode) ||
        (matches!(intent, CoreInstallIntent::ManualCrossChannel(_)) && mode != CoreInstallMode::Drain)
    { return Err("Explicit Core upgrade mode or version scope not authorized".into()); }
    let running = child.as_mut().filter(|c| c.can_drain())
        .ok_or("Core is external, older, or not owned by this Console; download only")?;
    let (exe, dir) = (running.exe.clone(), running.dir.clone());
    clean_dir(&dir)?;
    clean_file(&exe)?;
    if exe != dir.join(EXE_NAME) || candidates(&dir) != [exe.clone()] || port_from_config(&dir) != port {
        return Err("Core update requires one ordinary portable executable and the original deployment directory/port".into());
    }
    listener_owned(running.id(), port)?;
    let _lock = Lock::take(&dir)?;
    let stage = Stage::new(&dir)?;
    let old_sha = file_sha(&exe)?;
    check_version(&exe, &stage.root, current_version)?;
    let new_sha = stage_executable(candidate, archive, &stage)?;
    x64_pe(&stage.incoming)?;
    if executable_query(&stage.incoming, &stage.root, "--owned-drain-version")?.trim() != "1" {
        return Err("This Core package cannot attest to owned drain support; download only".into());
    }
    check_version(&stage.incoming, &stage.root, &candidate.release.tag_name)?;

    let stopped = match mode {
        CoreInstallMode::Drain => drain(running),
        CoreInstallMode::Force => {
            // Refuse to interrupt traffic if either verified file or the deployment changed during staging.
            clean_file(&exe)?;
            clean_file(&stage.incoming)?;
            if file_sha(&exe)? != old_sha || file_sha(&stage.incoming)? != new_sha || port_from_config(&dir) != port {
                return Err("Core deployment or staged package changed; force replacement not attempted".into());
            }
            force_stop(running, port)
        }
    };
    if let Err(error) = stopped {
        // Ambiguous termination is never permission to replace. Restart only
        // the verified old image if the exact child exits, or keep watching
        // that handle for recovery without waiting indefinitely.
        let reason = error.message;
        let exited = if error.maybe_committed && mode == CoreInstallMode::Drain {
            wait_exit(running, EXIT_WINDOW).is_ok()
        } else { running.try_wait().ok().flatten().is_some() };
        if exited {
            *child = None;
            return Err(restore_old(child, &exe, &dir, port, &old_sha, reason));
        }
        if error.maybe_committed {
            running.pending_recovery = Some(Recovery { exe, dir, port, old_sha, reason: reason.clone() });
            return Err(format!("{reason}; no files changed. Watching for late old-process exit; keep Console open."));
        }
        return Err(reason);
    }
    *child = None;
    finish_install(child, candidate, &exe, &dir, port, &old_sha, &new_sha, &stage)
}

fn finish_install(
    child: &mut Option<OwnedChild>, candidate: &Candidate, exe: &Path, dir: &Path,
    port: u16, old_sha: &str, new_sha: &str, stage: &Stage,
) -> Result<String, String> {
    let attempt = (|| {
        if port_open(port) { return Err("Core port was taken by another process; no replacement attempted".into()); }
        replace(exe, old_sha, &stage.incoming, new_sha, &stage.backup)?;
        *child = Some(super::start(exe, dir, port)?);
        startup(child.as_mut().unwrap(), port)
    })();
    match attempt {
        Ok(()) => Ok(format!("Core {} 已升级并通过健康检查。旧程序备份：{}", candidate.release.tag_name, stage.backup.display())),
        Err(e) => {
            if let Some(new) = child.as_mut() {
                if let Err(stop) = stop_failed_candidate(new) {
                    return Err(format!("{e}; {stop}; backup retained: {}", stage.backup.display()));
                }
            }
            *child = None;
            if stage.backup.exists() {
                // Restore only when both identities still match. Leave all
                // recovery files in place if another actor changed them.
                if let Err(restore) = replace(exe, new_sha, &stage.backup, old_sha, &stage.failed) {
                    return Err(format!("{e}; rollback refused: {restore}; backup: {}", stage.backup.display()));
                }
                let _ = fs::remove_file(&stage.failed);
            }
            Err(restore_old(child, exe, dir, port, old_sha, e))
        }
    }
}

const MAX_PINNED_CONFIG: u64 = 8 * 1024 * 1024;
fn detached_deployment(exe: &Path, dir: &Path) -> Result<(), String> {
    clean_dir(dir)?;
    clean_file(exe)?;
    if exe != dir.join(EXE_NAME) || candidates(dir) != [exe.to_path_buf()] {
        return Err("Detached Force requires one ordinary portable executable in the selected directory".into());
    }
    Ok(())
}
struct ConfigPin {
    pin: detached_pins::FilePin,
    sha: String,
}
impl ConfigPin {
    fn open(dir: &Path, port: u16, expected: Option<&str>) -> Result<Self, String> {
        let mut pin = detached_pins::FilePin::open(&dir.join("config.yaml"))?;
        let sha = pin.hash(MAX_PINNED_CONFIG)?;
        if expected.is_some_and(|expected| sha != expected) {
            return Err("Selected Core config changed during detached operation; no replacement/restart".into());
        }
        let mut result = Self { pin, sha };
        result.verify(port)?;
        Ok(result)
    }
    fn verify(&mut self, port: u16) -> Result<(), String> {
        self.pin.require(&self.sha, MAX_PINNED_CONFIG)?;
        let bytes = self.pin.read_small(MAX_PINNED_CONFIG)?;
        let value: serde_yaml::Value = serde_yaml::from_slice(&bytes).map_err(|e| e.to_string())?;
        if value["server"]["host"].as_str() != Some("127.0.0.1") ||
            value["server"]["port"].as_u64() != Some(port as u64) || port == 0
        { return Err("Detached Force requires explicit 127.0.0.1 and the selected config port".into()); }
        Ok(())
    }
}
struct DetachedContext {
    deployment: detached_pins::DirectoryPin,
    staging: detached_pins::DirectoryPin,
    config: ConfigPin,
}
impl DetachedContext {
    fn verify(&mut self, exe: &Path, dir: &Path, stage: &Stage, port: u16) -> Result<(), String> {
        self.deployment.verify(dir)?;
        self.staging.verify(&stage.root)?;
        detached_deployment(exe, dir)?;
        self.config.verify(port)
    }
}

fn startup_detached(c: &mut OwnedChild, port: u16) -> Result<(), String> {
    let until = Instant::now() + READY_WINDOW;
    while Instant::now() < until {
        if let Some(exit) = c.try_wait().map_err(|e| e.to_string())? {
            return Err(format!("Updated Core exited: {exit}"));
        }
        c.observe_ready();
        // Reject wildcard, IPv6, foreign or ambiguous listener on first
        // observation, before issuing any HTTP probe to the port.
        if detached_process::listener_ready(c.id(), port)? && c.can_drain() && listen_ready(port) &&
            c.try_wait().map_err(|e| e.to_string())?.is_none() &&
            detached_process::listener_ready(c.id(), port)?
        { return Ok(()); }
        thread::sleep(POLL);
    }
    Err("Detached replacement did not acknowledge ownership and exact loopback health".into())
}
fn start_pinned_detached(
    child: &mut Option<OwnedChild>, exe: &Path, dir: &Path, port: u16,
    deployment: &detached_pins::DirectoryPin, config: &mut ConfigPin,
    pin: &mut detached_pins::FilePin, sha: &str,
) -> Result<(), String> {
    deployment.verify(dir)?;
    detached_deployment(exe, dir)?;
    config.verify(port)?;
    pin.require(sha, MAX_PE)?;
    detached_process::port_clear(port)?;
    *child = Some(super::start(exe, dir, port)?);
    let c = child.as_mut().ok_or("Missing started child")?;
    startup_detached(c, port)?;
    // All pins remain live through startup. Revalidate pinned bytes, path
    // identity and strict listener even after private Ready and health.
    deployment.verify(dir)?;
    config.verify(port)?;
    pin.require(sha, MAX_PE)?;
    if c.try_wait().map_err(|e| e.to_string())?.is_some() ||
        !detached_process::listener_ready(c.id(), port)? || !listen_ready(port) ||
        c.try_wait().map_err(|e| e.to_string())?.is_some()
    { return Err("Started detached Core no longer has exact loopback health".into()); }
    Ok(())
}
fn restore_pinned_detached(
    child: &mut Option<OwnedChild>, exe: &Path, dir: &Path, port: u16, old_sha: &str,
    reason: String, deployment: &detached_pins::DirectoryPin, config: &mut ConfigPin,
) -> String {
    let mut old = match detached_pins::FilePin::open(exe) {
        Ok(pin) => pin,
        Err(e) => return format!("{reason}; original Core pin failed: {e}; restart refused"),
    };
    match start_pinned_detached(child, exe, dir, port, deployment, config, &mut old, old_sha) {
        Ok(()) => format!("{reason}; previous Core restored and healthy"),
        Err(e) => {
            if let Some(c) = child.as_mut() {
                if let Err(stop) = stop_failed_candidate(c) {
                    return format!("{reason}; rollback startup failed: {e}; {stop}; inspect returned owned process");
                }
            }
            *child = None;
            format!("{reason}; previous Core restart refused or failed strict loopback health: {e}")
        }
    }
}
fn finish_detached_install(
    child: &mut Option<OwnedChild>, candidate: &Candidate, exe: &Path, dir: &Path, port: u16,
    old_sha: &str, new_sha: &str, stage: &Stage, mut context: DetachedContext,
    mut old_pin: detached_pins::FilePin, mut staged_pin: detached_pins::FilePin,
) -> Result<String, String> {
    let mut installed_pin = None;
    let attempt = (|| {
        context.verify(exe, dir, stage, port)?;
        old_pin.require(old_sha, MAX_PE)?;
        staged_pin.require(new_sha, MAX_PE)?;
        detached_process::port_clear(port)?;
        // Original exact process HANDLE has already signaled. The two PE
        // pins deny DELETE and must be released immediately before File.Replace.
        // Context's config and directory pins stay alive.
        drop(old_pin);
        drop(staged_pin);
        replace(exe, old_sha, &stage.incoming, new_sha, &stage.backup)?;
        // Never execute path-only bytes after the rename. Re-pin the
        // installed image and verify that actual HANDLE's bytes first.
        let mut pin = detached_pins::FilePin::open(exe)?;
        pin.require(new_sha, MAX_PE)?;
        installed_pin = Some(pin);
        context.verify(exe, dir, stage, port)?;
        start_pinned_detached(child, exe, dir, port, &context.deployment, &mut context.config,
            installed_pin.as_mut().ok_or("Installed PE pin missing")?, new_sha)
    })();
    match attempt {
        Ok(()) => Ok(format!("Core {} 已升级并通过严格本机健康检查。旧程序备份：{}", candidate.release.tag_name, stage.backup.display())),
        Err(e) => {
            if let Some(new) = child.as_mut() {
                if let Err(stop) = stop_failed_candidate(new) {
                    return Err(format!("{e}; {stop}; backup retained: {}", stage.backup.display()));
                }
            }
            *child = None;
            // Drop the new PE pin only after its exact owned child is absent
            // or has exited. Keep config/directory pins through rollback.
            drop(installed_pin.take());
            if let Err(guard) = context.verify(exe, dir, stage, port) {
                return Err(format!("{e}; rollback refused: {guard}; backup: {}", stage.backup.display()));
            }
            if stage.backup.exists() {
                let rollback = (|| -> Result<(), String> {
                    let mut current = detached_pins::FilePin::open(exe)?;
                    let mut backup = detached_pins::FilePin::open(&stage.backup)?;
                    current.require(new_sha, MAX_PE)?;
                    backup.require(old_sha, MAX_PE)?;
                    drop(current);
                    drop(backup);
                    replace(exe, new_sha, &stage.backup, old_sha, &stage.failed)
                })();
                if let Err(restore) = rollback {
                    return Err(format!("{e}; rollback refused: {restore}; backup: {}", stage.backup.display()));
                }
                // Retain the failed image for diagnostics; do not delete a
                // pathname that may have changed after the atomic rollback.
            }
            Err(restore_pinned_detached(child, exe, dir, port, old_sha, e,
                &context.deployment, &mut context.config))
        }
    }
}

/// Typed late-exit recovery retains the original HANDLE and deployment lock.
/// File/directory pins have been released during an uncertain wait, and no
/// candidate installation may occur. Stage is retained only for cleanup/receipt.
pub(super) struct DetachedRecovery {
    binding: detached_process::Binding,
    config_sha: String,
    directory_identity: detached_pins::Identity,
    recovery: Recovery,
    _stage: Option<Stage>,
    lock: detached_pins::DeploymentLock,
}
impl DetachedRecovery {
    pub(super) fn exited(&self) -> Result<bool, String> { self.binding.exited() }
    pub(super) fn recover(self) -> (Option<OwnedChild>, String) {
        let mut child = None;
        let Recovery { exe, dir, port, old_sha, reason } = self.recovery;
        if self.binding.exited() != Ok(true) {
            return (child, format!("{reason}; old process exit not confirmed; restart refused"));
        }
        // Reacquire exact OLD/config pins only; never use the staged update.
        let deployment = match detached_pins::DirectoryPin::open(&dir) {
            Ok(pin) => pin,
            Err(e) => return (child, format!("{reason}; original directory pin failed: {e}")),
        };
        if let Err(e) = deployment.require_receipt(&dir, self.directory_identity)
            .and_then(|_| self.lock.verify(&dir))
        { return (child, format!("{reason}; original deployment/lock identity changed: {e}; restart refused")); }
        let mut config = match ConfigPin::open(&dir, port, Some(&self.config_sha)) {
            Ok(pin) => pin,
            Err(e) => return (child, format!("{reason}; original config pin failed: {e}")),
        };
        let message = restore_pinned_detached(&mut child, &exe, &dir, port, &old_sha, reason, &deployment, &mut config);
        (child, message)
    }
}

pub(super) fn install_detached(
    child: &mut Option<OwnedChild>, pending: &mut Option<DetachedRecovery>,
    selected_exe: &Path, selected_dir: &Path, candidate: &Candidate, archive: &Path,
    current_version: &str, port: u16, intent: CoreInstallIntent,
) -> Result<String, String> {
    if child.is_some() || pending.is_some() ||
        !intent.permits(candidate, current_version, CoreInstallMode::Force)
    { return Err("Explicit detached Force version scope not authorized".into()); }
    clean_dir(selected_dir)?;
    clean_file(selected_exe)?;
    let dir = selected_dir.canonicalize().map_err(|e| e.to_string())?;
    let exe = selected_exe.canonicalize().map_err(|e| e.to_string())?;
    detached_deployment(&exe, &dir)?;
    let deployment = detached_pins::DirectoryPin::open(&dir)?;
    let lock = detached_pins::DeploymentLock::take(&dir)?;
    let config = ConfigPin::open(&dir, port, None)?;
    let mut old_pin = detached_pins::FilePin::open(&exe)?;
    let old_sha = old_pin.hash(MAX_PE)?;
    let bound = detached_process::Binding::acquire(&exe, port)?;
    if !listen_ready(port) { return Err("Selected Core is no longer healthy".into()); }
    let stage = Stage::new_detached(&dir)?;
    let staging = detached_pins::DirectoryPin::open(&stage.root)?;
    let mut context = DetachedContext { deployment, staging, config };
    // Prove CreateProcess/loader compatibility under a read-only image pin
    // before ever interrupting the actual Core. A sharing failure refuses.
    check_version(&exe, &stage.root, current_version)?;
    let new_sha = stage_executable(candidate, archive, &stage)?;
    let mut staged_pin = detached_pins::FilePin::open(&stage.incoming)?;
    staged_pin.require(&new_sha, MAX_PE)?;
    x64_pe(&stage.incoming)?;
    if executable_query(&stage.incoming, &stage.root, "--owned-drain-version")?.trim() != "1" {
        return Err("This Core package cannot attest to owned drain support; download only".into());
    }
    check_version(&stage.incoming, &stage.root, &candidate.release.tag_name)?;

    // Pins protect the exact bytes and name identity through the final
    // HANDLE/FILETIME/path/listener check and the TerminateProcess+wait.
    context.verify(&exe, &dir, &stage, port)?;
    old_pin.require(&old_sha, MAX_PE)?;
    staged_pin.require(&new_sha, MAX_PE)?;
    if !listen_ready(port) { return Err("Selected Core is no longer healthy".into()); }
    lock.verify(&dir)?;
    bound.verify(&exe, port)?;
    match bound.terminate_and_wait(FORCE_EXIT_WINDOW) {
        detached_process::Stop::Refused(reason) => return Err(reason),
        detached_process::Stop::Uncertain(reason) => {
            let config_sha = context.config.sha.clone();
            let directory_identity = context.deployment.receipt();
            // Do not keep data pins indefinitely during uncertain wait.
            // The retained process HANDLE and lock remain, and old/config
            // must be re-pinned after exit before an old-image-only recovery.
            drop(old_pin);
            drop(staged_pin);
            drop(context);
            *pending = Some(DetachedRecovery { binding: bound, config_sha, directory_identity,
                recovery: Recovery { exe, dir, port, old_sha, reason: reason.clone() },
                _stage: Some(stage), lock });
            return Err(format!("{reason}; no files changed; waiting for exact old process exit to recover original Core."));
        }
        detached_process::Stop::Exited => (),
    }
    finish_detached_install(child, candidate, &exe, &dir, port, &old_sha, &new_sha, &stage, context, old_pin, staged_pin)
}

pub(super) struct Recovery { exe: PathBuf, dir: PathBuf, port: u16, old_sha: String, reason: String }
impl Recovery {
    pub(super) fn recover(self) -> (Option<OwnedChild>, String) {
        let mut child = None;
        let message = restore_old(&mut child, &self.exe, &self.dir, self.port, &self.old_sha, self.reason);
        (child, message)
    }
}

fn restore_old(child: &mut Option<OwnedChild>, exe: &Path, dir: &Path, port: u16, old_sha: &str, reason: String) -> String {
    if file_sha(exe).as_deref() != Ok(old_sha) {
        return format!("{reason}; old Core checksum unavailable or changed; restart refused");
    }
    match super::start(exe, dir, port) {
        Err(e) => format!("{reason}; old Core restart failed: {e}"),
        Ok(c) => {
            *child = Some(c);
            match startup(child.as_mut().unwrap(), port) {
                Ok(()) => format!("{reason}; previous Core restored and healthy"),
                Err(e) => format!("{reason}; previous Core executable restored but health unconfirmed: {e}"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_exact_nonce_and_protocol_replies_count() {
        let n = "3482b5d386314ef9a558e14a033b7311c";
        assert_eq!(parse_reply(format!("OWNED_DRAIN {n} ready 41\r\n").as_bytes(), n), Some(Reply::Ready(41)));
        assert_eq!(parse_reply(format!("OWNED_DRAIN {n} prepared 2\n").as_bytes(), n), Some(Reply::Prepared(2)));
        for text in [format!("OWNED_DRAIN {n} committed extra"), "OWNED_DRAIN committed".into(),
                      "OWNED_DRAIN incorrect committed".into(), format!("log OWNED_DRAIN {n} committed")] {
            assert_eq!(parse_reply(text.as_bytes(), n), None);
        }
    }

    #[test]
    fn staged_archive_rehashes_and_refuses_ambiguous_executable() {
        use crate::kernel::updater::{Asset, Component, Release};
        let fixture = Stage::new(&std::env::temp_dir()).unwrap();
        let path = fixture.root.join("fixture.zip");
        let name = "agent-harbor-v1.0.0-test.2-windows-x64-portable.zip";
        for duplicate in [false, true] {
            let mut make = windows_powershell(r#"
$ErrorActionPreference='Stop'
Add-Type -AssemblyName System.IO.Compression
$outer=[IO.File]::Open($env:AH_TEST_ZIP,'CreateNew','ReadWrite','None')
try {
  $zip=[IO.Compression.ZipArchive]::new($outer,[IO.Compression.ZipArchiveMode]::Create)
  try {
    $names=@('free-agent-gateway.exe','config.yaml')
    if($env:AH_TEST_DUP -eq '1') { $names+=@('another.exe') }
    foreach($name in $names) {
      $s=$zip.CreateEntry($name).Open()
      try { $s.WriteByte(97) } finally { $s.Dispose() }
    }
  } finally { $zip.Dispose() }
} finally { $outer.Dispose() }
"#).unwrap();
            make.env("AH_TEST_ZIP", &path).env("AH_TEST_DUP", if duplicate { "1" } else { "0" });
            capture(make, STAGE_WINDOW).unwrap();
            let size = fs::metadata(&path).unwrap().len();
            let asset = Asset { name: name.into(), size, browser_download_url: String::new(), digest: None };
            let rel = Release { tag_name: "v1.0.0-test.2".into(), published_at: None, target_commitish: "fixture".into(),
                prerelease: true, draft: false, assets: Vec::new(), body: None };
            let mut candidate = Candidate { component: Component::Core, release: rel, asset, sha256: "0".repeat(64) };
            assert!(stage_executable(&candidate, &path, &fixture).is_err());
            assert!(!fixture.incoming.exists());
            candidate.sha256 = file_sha(&path).unwrap();
            let made = stage_executable(&candidate, &path, &fixture);
            if duplicate {
                assert!(made.is_err());
                assert!(!fixture.incoming.exists());
            } else {
                assert_eq!(made.unwrap(), file_sha(&fixture.incoming).unwrap());
                assert!(x64_pe(&fixture.incoming).is_err());
                assert!(!fixture.root.join("config.yaml").exists());
                fs::remove_file(&fixture.incoming).unwrap();
            }
            fs::remove_file(&path).unwrap();
        }
    }

    #[test]
    fn end_to_end_owned_core_update_and_failed_start_rollback() {
        use crate::kernel::{service::{Svc, SvcAction}, updater::{Asset, Channel, Component, Release}};
        let root = Stage::new(&std::env::temp_dir()).unwrap();
        let _job = detached_test_jobs::Scope::new(&root.root).expect("private fixture kill-on-close JobObject");
        // Freely allocated loopback port; no use of a default or live gateway.
        let held = std::net::TcpListener::bind(("127.0.0.1",0)).unwrap();
        let port = held.local_addr().unwrap().port();
        let config = format!("server:\n  host: 127.0.0.1\n  port: {port}\n");
        fs::write(root.root.join("config.yaml"), &config).unwrap();
        fs::write(root.root.join("runtime.db"), b"fixture-db").unwrap();
        fs::write(root.root.join("keys.yaml"), b"synthetic-keys").unwrap();
        let source = root.root.join("owned_fixture.rs");
        fs::write(&source, include_str!("../../../tests/fixtures/owned_core_fixture.rs.txt")).unwrap();

        fn compile(source: &Path, bin: &Path, version: &str, fail: bool) {
            let mut c = Command::new(std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()));
            c.arg("--edition=2021").arg(source).arg("-o").arg(bin)
                .env("AH_FIXTURE_VERSION", version).env("AH_FIXTURE_FAIL_START", if fail {"1"} else {"0"})
                .creation_flags(NO_WINDOW);
            capture(c, Duration::from_secs(60)).unwrap();
        }
        fn package(out: &Path, bin: &Path, tag: &str) -> (PathBuf, Candidate) {
            let name = format!("agent-harbor-{tag}-windows-x64-portable.zip");
            let archive = out.join(&name);
            let mut cmd = windows_powershell(r#"
$ErrorActionPreference='Stop'
Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem
$zip=[IO.Compression.ZipFile]::Open($env:AH_ZIP,[IO.Compression.ZipArchiveMode]::Create)
try {
 [IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip,$env:AH_BIN,'free-agent-gateway.exe') | Out-Null
} finally { $zip.Dispose() }
"#).unwrap();
            cmd.env("AH_ZIP", &archive).env("AH_BIN", bin);
            capture(cmd, STAGE_WINDOW).unwrap();
            let sha = file_sha(&archive).unwrap();
            let url = format!("https://github.com/sdbzd/agent-harbor/releases/download/{tag}/{name}");
            let asset = Asset { name, size: fs::metadata(&archive).unwrap().len(),
                browser_download_url: url, digest: Some(format!("sha256:{sha}")) };
            let release = Release { tag_name: tag.into(), published_at: Some("2026-12-23T00:00:00Z".into()), target_commitish: "fixture".into(),
                prerelease: tag.contains("-test."), draft: false, assets: vec![asset.clone()], body: None };
            (archive, Candidate { component: Component::Core, release, asset, sha256: sha })
        }
        struct Running(Svc);
        impl Drop for Running {
            fn drop(&mut self) {
                if let Some(ref mut c) = self.0.child { let _ = stop_failed_candidate(c); }
            }
        }
        fn poll(svc: &mut Svc) -> Result<String, String> {
            let until = Instant::now() + Duration::from_secs(130);
            while Instant::now() < until {
                svc.scan(false);
                if !svc.busy() {
                    let msg = svc.msg.take().expect("completed operation receipt");
                    let ready = Instant::now() + Duration::from_secs(12);
                    while Instant::now() < ready {
                        svc.scan(false);
                        if listen_ready(svc.port) { svc.observe_api(true); }
                        if svc.can_install_core() { return msg; }
                        thread::sleep(POLL);
                    }
                    panic!("owned synthetic Gateway failed readiness: {msg:?}");
                }
                thread::sleep(POLL);
            }
            panic!("owned synthetic operation timed out");
        }
        // Place packaged fixtures outside the deployment, as a real staged download would be.
        let files = Stage::new(&std::env::temp_dir()).unwrap();
        let target = root.root.join(EXE_NAME);
        let newer = files.root.join("newer.exe");
        let bad = files.root.join("broken-start.exe");
        let forced = files.root.join("forced-replacement.exe");
        let stable = files.root.join("stable.exe");
        compile(&source, &stable, "1.0.0", false);
        let (stable_zip, stable_candidate) = package(&files.root, &stable, "v1.0.0");
        let next_test = files.root.join("next-test.exe");
        compile(&source, &next_test, "1.0.1-test.1", false);
        let (next_test_zip, next_test_candidate) = package(&files.root, &next_test, "v1.0.1-test.1");
        compile(&source, &target, "1.0.0-test.1", false);
        compile(&source, &newer, "1.0.0-test.2", false);
        compile(&source, &bad, "1.0.0-test.3", true);
        compile(&source, &forced, "1.0.0-test.4", false);
        let old_sha = file_sha(&target).unwrap();
        let new_sha = file_sha(&newer).unwrap();
        let (zip, candidate) = package(&files.root, &newer, "v1.0.0-test.2");
        let (bad_zip, bad_candidate) = package(&files.root, &bad, "v1.0.0-test.3");
        let (forced_zip, forced_candidate) = package(&files.root, &forced, "v1.0.0-test.4");
        let mut app = Running(Svc::new(&root.root));
        assert!(app.0.begin_core_install_mode(candidate.clone(), zip.clone(), "1.0.0-test.1".into(),
            CoreInstallMode::Force).is_err()); // No owned handle: never acquire a process by name or PID.
        drop(held);
        app.0.begin(SvcAction::Start).unwrap();
        poll(&mut app.0).unwrap();
        let original_pid = app.0.child.as_ref().unwrap().id();
        let original_generation = app.0.auto_file_owner_generation().unwrap();
        assert!(app.0.verify_auto_file_owner(&root.root, port, original_generation).is_ok());
        assert!(app.0.verify_auto_file_owner(&files.root, port, original_generation).is_err());
        assert!(app.0.verify_auto_file_owner(&root.root, port.wrapping_add(1), original_generation).is_err());
        let mut unowned = Svc::new(&root.root);
        assert!(unowned.verify_auto_file_owner(&root.root, port, original_generation).is_err());


        let mut corrupt = candidate.clone();
        corrupt.sha256 = "0".repeat(64);
        corrupt.asset.digest = Some(format!("sha256:{}", corrupt.sha256));
        app.0.begin_core_install_mode(corrupt, zip.clone(), "1.0.0-test.1".into(), CoreInstallMode::Force).unwrap();
        assert!(poll(&mut app.0).unwrap_err().contains("SHA-256 mismatch"));
        assert_eq!(app.0.child.as_ref().unwrap().id(), original_pid);
        assert_eq!(file_sha(&target).unwrap(), old_sha);

        let marker = root.root.join("simulate-lost-commit");
        fs::write(&marker, b"fixture only").unwrap();
        app.0.begin_core_install(candidate.clone(), zip.clone(), "1.0.0-test.1".into()).unwrap();
        assert!(poll(&mut app.0).unwrap_err().contains("previous Core restored and healthy"));
        assert_ne!(app.0.child.as_ref().unwrap().id(), original_pid);
        let rollback_generation = app.0.auto_file_owner_generation().unwrap();
        assert_ne!(rollback_generation, original_generation);
        assert!(app.0.verify_auto_file_owner(&root.root, port, original_generation).is_err());
        assert!(app.0.verify_auto_file_owner(&root.root, port, rollback_generation).is_ok());
        assert_eq!(file_sha(&target).unwrap(), old_sha);
        fs::remove_file(&marker).unwrap();

        app.0.begin_core_install(candidate, zip, "1.0.0-test.1".into()).unwrap();
        assert!(poll(&mut app.0).unwrap().contains("v1.0.0-test.2"));
        let updated_generation = app.0.auto_file_owner_generation().unwrap();
        assert_ne!(updated_generation, rollback_generation);
        assert!(app.0.verify_auto_file_owner(&root.root, port, rollback_generation).is_err());
        assert!(app.0.verify_auto_file_owner(&root.root, port, updated_generation).is_ok());
        assert_eq!(file_sha(&target).unwrap(), new_sha);

        // The marker makes a drain path abort on a missing commit reply. Force must
        // not use that pipe command, and must still roll back a failed new process.
        fs::write(&marker, b"fixture only").unwrap();
        let drain_installed_pid = app.0.child.as_ref().unwrap().id();
        app.0.begin_core_install_mode(bad_candidate, bad_zip, "1.0.0-test.2".into(), CoreInstallMode::Force).unwrap();
        let err = poll(&mut app.0).unwrap_err();
        assert!(err.contains("Updated Core exited") && err.contains("previous Core restored and healthy"), "{err}");
        assert_ne!(app.0.child.as_ref().unwrap().id(), drain_installed_pid);
        let failed_start_generation = app.0.auto_file_owner_generation().unwrap();
        assert_ne!(failed_start_generation, updated_generation);
        assert!(app.0.verify_auto_file_owner(&root.root, port, updated_generation).is_err());
        assert!(app.0.verify_auto_file_owner(&root.root, port, failed_start_generation).is_ok());
        assert_eq!(file_sha(&target).unwrap(), new_sha);

        let restored_pid = app.0.child.as_ref().unwrap().id();
        app.0.begin_core_install_mode(forced_candidate, forced_zip, "1.0.0-test.2".into(), CoreInstallMode::Force)
            .unwrap();
        assert!(poll(&mut app.0).unwrap().contains("v1.0.0-test.4"));
        assert_ne!(app.0.child.as_ref().unwrap().id(), restored_pid);
        assert_eq!(file_sha(&target).unwrap(), file_sha(&forced).unwrap());
        // Old API, even with a Stable package, never implicitly crosses lanes.
        assert!(app.0.begin_core_install(stable_candidate.clone(), stable_zip.clone(), "1.0.0-test.4".into()).is_err());
        assert!(app.0.begin_core_install_mode(stable_candidate.clone(), stable_zip.clone(), "1.0.0-test.4".into(), CoreInstallMode::Force).is_err());
        assert!(app.0.begin_core_cross_channel(stable_candidate.clone(), stable_zip.clone(), "1.0.1-test.1".into(), Channel::Stable).is_err());
        let before_promotion = app.0.child.as_ref().unwrap().id();
        // A marker deliberately prevents the old owned process from acknowledging
        // drain commit. A manual promotion must roll back, never silently Force.
        app.0.begin_core_cross_channel(stable_candidate.clone(), stable_zip.clone(), "1.0.0-test.4".into(), Channel::Stable).unwrap();
        assert!(poll(&mut app.0).unwrap_err().contains("previous Core restored and healthy"));
        assert_ne!(app.0.child.as_ref().unwrap().id(), before_promotion);
        assert_eq!(file_sha(&target).unwrap(), file_sha(&forced).unwrap());
        fs::remove_file(&marker).unwrap();
        app.0.begin_core_cross_channel(stable_candidate, stable_zip, "1.0.0-test.4".into(), Channel::Stable).unwrap();
        assert!(poll(&mut app.0).unwrap().contains("v1.0.0"));
        assert_eq!(file_sha(&target).unwrap(), file_sha(&stable).unwrap());
        // Stable → newer Test is also an explicit manual Drain only. Neither the
        // ordinary install nor an incorrectly selected target channel may cross.
        let stable_pid = app.0.child.as_ref().unwrap().id();
        assert!(app.0.begin_core_install(next_test_candidate.clone(), next_test_zip.clone(), "1.0.0".into()).is_err());
        assert!(app.0.begin_core_install_mode(next_test_candidate.clone(), next_test_zip.clone(), "1.0.0".into(), CoreInstallMode::Force).is_err());
        assert!(app.0.begin_core_cross_channel(next_test_candidate.clone(), next_test_zip.clone(), "1.0.0".into(), Channel::Stable).is_err());
        assert!(app.0.begin_owned_core_install(next_test_candidate.clone(), next_test_zip.clone(), "1.0.0".into(),
            CoreInstallMode::Force, CoreInstallIntent::ManualCrossChannel(Channel::Test)).is_err());
        assert_eq!(app.0.child.as_ref().unwrap().id(), stable_pid);
        assert_eq!(file_sha(&target).unwrap(), file_sha(&stable).unwrap());
        app.0.begin_core_cross_channel(next_test_candidate, next_test_zip, "1.0.0".into(), Channel::Test).unwrap();
        assert!(poll(&mut app.0).unwrap().contains("v1.0.1-test.1"));
        assert_ne!(app.0.child.as_ref().unwrap().id(), stable_pid);
        assert_eq!(file_sha(&target).unwrap(), file_sha(&next_test).unwrap());
        assert_eq!(fs::read_to_string(root.root.join("config.yaml")).unwrap(), config);
        assert_eq!(fs::read(root.root.join("runtime.db")).unwrap(), b"fixture-db");
        assert_eq!(fs::read(root.root.join("keys.yaml")).unwrap(), b"synthetic-keys");
    }

    #[test]
    fn detached_manual_force_keeps_ownership_separate_and_checks_before_stop() {
        use crate::kernel::{service::{Svc, SvcAction}, updater::{Asset, Channel, Component, Release}};
        let root = Stage::new(&std::env::temp_dir()).unwrap();
        let job = detached_test_jobs::Scope::new(&root.root).expect("private fixture kill-on-close JobObject");
        let files = Stage::new(&std::env::temp_dir()).unwrap();
        let held = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = held.local_addr().unwrap().port();
        let config = format!("server:\n  host: 127.0.0.1\n  port: {port}\n");
        fs::write(root.root.join("config.yaml"), &config).unwrap();
        fs::write(root.root.join("runtime.db"), b"fixture-db").unwrap();
        fs::write(root.root.join("keys.yaml"), b"synthetic-keys").unwrap();
        let source = files.root.join("owned_fixture.rs");
        fs::write(&source, include_str!("../../../tests/fixtures/owned_core_fixture.rs.txt")).unwrap();
        fn compile(source: &Path, bin: &Path, version: &str, fail: bool) {
            let mut c = Command::new(std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()));
            c.arg("--edition=2021").arg(source).arg("-o").arg(bin)
                .env("AH_FIXTURE_VERSION", version).env("AH_FIXTURE_FAIL_START", if fail {"1"} else {"0"})
                .creation_flags(NO_WINDOW);
            capture(c, Duration::from_secs(60)).unwrap();
        }
        fn package(out: &Path, bin: &Path, tag: &str) -> (PathBuf, Candidate) {
            let name = format!("agent-harbor-{tag}-windows-x64-portable.zip");
            let archive = out.join(&name);
            let mut cmd = windows_powershell(r#"
$ErrorActionPreference='Stop'
Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem
$zip=[IO.Compression.ZipFile]::Open($env:AH_ZIP,[IO.Compression.ZipArchiveMode]::Create)
try { [IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip,$env:AH_BIN,'free-agent-gateway.exe') | Out-Null }
finally { $zip.Dispose() }
"#).unwrap();
            cmd.env("AH_ZIP", &archive).env("AH_BIN", bin);
            capture(cmd, STAGE_WINDOW).unwrap();
            let sha = file_sha(&archive).unwrap();
            let asset = Asset {
                browser_download_url: format!("https://github.com/sdbzd/agent-harbor/releases/download/{tag}/{name}"),
                name, size: fs::metadata(&archive).unwrap().len(), digest: Some(format!("sha256:{sha}")),
            };
            let release = Release { tag_name: tag.into(), published_at: Some("2026-12-23T00:00:00Z".into()),
                target_commitish: "isolated-fixture".into(), prerelease: tag.contains("-test."), draft: false,
                assets: vec![asset.clone()], body: None };
            (archive, Candidate { component: Component::Core, release, asset, sha256: sha })
        }
        // These guards retain only actual test-spawned handles for cleanup.
        // They never transfer an old child's handle into the fresh Svc.
        struct Retained(OwnedChild);
        impl Drop for Retained {
            fn drop(&mut self) { let _ = stop_failed_candidate(&mut self.0); }
        }
        struct Running(Svc);
        impl Drop for Running {
            fn drop(&mut self) { if let Some(c) = self.0.child.as_mut() { let _ = stop_failed_candidate(c); } }
        }
        // Operation completion resets the production's asynchronous port/API
        // observations. Wait for both to be observed again before the next
        // manual action, never manually assigning ready flags.
        fn wait_detached_ready(svc: &mut Svc, expected_pid: u32, candidate: &Candidate, current: &str) {
            use crate::kernel::updater::{core_install_eligible, core_cross_channel_eligible};
            assert!(core_install_eligible(candidate, Some(current)) ||
                [Channel::Stable, Channel::Test].iter().any(|selected| core_cross_channel_eligible(candidate, Some(current), *selected)));
            let until = Instant::now() + Duration::from_secs(12);
            while Instant::now() < until {
                svc.scan(false);
                let healthy = listen_ready(svc.port);
                svc.observe_api(healthy);
                if healthy && svc.can_offer_detached_force() {
                    let exe = svc.exe.as_ref().unwrap().canonicalize().unwrap();
                    let bound = detached_process::Binding::acquire(&exe, svc.port)
                        .expect("exclusive selected synthetic listener");
                    assert_eq!(bound.test_pid(), expected_pid);
                    return;
                }
                thread::sleep(POLL);
            }
            panic!("detached synthetic Gateway did not return to observed ready state");
        }
        fn poll(svc: &mut Svc, expect_owned: bool, case: &str) -> Result<String, String> {
            // The just-started operation clears msg, then scan consumes its
            // worker channel. Keep the full fixture-only receipt in CI logs.
            assert_eq!(svc.operation, Some(SvcAction::InstallCore), "{case}: missing operation");
            assert!(svc.op_rx.is_some() && svc.msg.is_none(), "{case}: stale operation receipt");
            eprintln!("{case}: submitted (port={}, pending_tcp_probe={})", svc.port, svc.probe_rx.is_some());
            let until = Instant::now() + Duration::from_secs(140);
            while Instant::now() < until {
                svc.scan(false);
                if !svc.busy() {
                    assert!(svc.op_rx.is_none(), "{case}: worker not consumed");
                    let result = svc.msg.take().expect("completed detached operation receipt");
                    eprintln!("{case}: worker result={result:?}; running={}, api_ok={}, pending_tcp_probe={}",
                        svc.running, svc.api_ok, svc.probe_rx.is_some());
                    if expect_owned {
                        let ready = Instant::now() + Duration::from_secs(12);
                        while Instant::now() < ready {
                            svc.scan(false);
                            if listen_ready(svc.port) { svc.observe_api(true); }
                            if svc.can_install_core() { return result; }
                            thread::sleep(POLL);
                        }
                        panic!("detached installer did not obtain a new private Ready: {result:?}");
                    }
                    return result; // next explicit click must await actual readiness
                }
                thread::sleep(POLL);
            }
            panic!("detached synthetic operation timed out");
        }

        let target = root.root.join(EXE_NAME);
        let newer = files.root.join("newer.exe");
        let bad = files.root.join("bad-start.exe");
        let stable = files.root.join("stable.exe");
        let bad_stable = files.root.join("bad-stable.exe");
        compile(&source, &stable, "1.0.0", false);
        compile(&source, &bad_stable, "1.0.1", true);
        let (stable_zip, stable_candidate) = package(&files.root, &stable, "v1.0.0");
        let next_test = files.root.join("next-test.exe");
        compile(&source, &next_test, "1.0.1-test.1", false);
        let (next_test_zip, next_test_candidate) = package(&files.root, &next_test, "v1.0.1-test.1");
        let (bad_stable_zip, bad_stable_candidate) = package(&files.root, &bad_stable, "v1.0.1");
        compile(&source, &target, "1.0.0-test.1", false);
        compile(&source, &newer, "1.0.0-test.2", false);
        compile(&source, &bad, "1.0.0-test.3", true);
        let old_sha = file_sha(&target).unwrap();
        let new_sha = file_sha(&newer).unwrap();
        let (zip, candidate) = package(&files.root, &newer, "v1.0.0-test.2");
        let (bad_zip, bad_candidate) = package(&files.root, &bad, "v1.0.0-test.3");

        // Listener belonging to the test runner, not the test Core, is refused.
        assert!(detached_process::Binding::acquire(&target.canonicalize().unwrap(), port).is_err());
        drop(held);
        let mut prior = Retained(super::super::start(&target, &root.root, port).unwrap());
        startup(&mut prior.0, port).unwrap();
        let old_pid = prior.0.id();
        // Real HTTP request boundaries are not TCP read boundaries. Exercise
        // an empty reachability connection and then deliberately split the
        // headers; a fixture must not respond until the blank line arrives.
        drop(TcpStream::connect(("127.0.0.1", port)).unwrap());
        {
            let mut split = TcpStream::connect(("127.0.0.1", port)).unwrap();
            split.set_read_timeout(Some(Duration::from_millis(100))).unwrap();
            split.write_all(b"GET /health/live HTTP/1.1\r\nHost: ").unwrap();
            let mut early = [0u8; 1];
            let err = split.read(&mut early).expect_err("fixture replied or closed before complete HTTP headers");
            assert!(matches!(err.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock),
                "incomplete header probe returned unexpected error: {err}");
            assert!(listen_ready(port), "incomplete fixture connection blocked independent health");
            split.write_all(format!("127.0.0.1:{port}\r\nConnection: close\r\n\r\n").as_bytes()).unwrap();
            split.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let mut raw = String::new();
            split.take(4096).read_to_string(&mut raw).unwrap();
            let (head, body) = raw.split_once("\r\n\r\n").expect("complete split-header health response");
            assert!(head.starts_with("HTTP/1.1 200 "));
            assert_eq!(serde_json::from_str::<serde_json::Value>(body).unwrap()["status"], "ok");
            eprintln!("fixture HTTP split-header and empty-probe acceptance passed");
        }
        assert!(detached_process::Binding::acquire(&newer.canonicalize().unwrap(), port).is_err());
        prior.0.control = None; // model old Console loss; harness alone keeps the process handle.
        assert!(listen_ready(port));
        job.require_pinned_starts();
        let mut app = Running(Svc::new(&root.root));
        wait_detached_ready(&mut app.0, old_pid, &candidate, "1.0.0-test.1");
        assert!(app.0.can_offer_detached_force());
        assert!(app.0.owned_core_target().is_none() && !app.0.can_install_core());
        assert!(app.0.begin_core_install_mode(candidate.clone(), zip.clone(), "1.0.0-test.1".into(),
            CoreInstallMode::Force).is_err());

        // Wrong hash and changed bind configuration both fail before interruption.
        let mut corrupt = candidate.clone();
        corrupt.sha256 = "0".repeat(64);
        corrupt.asset.digest = Some(format!("sha256:{}", corrupt.sha256));
        wait_detached_ready(&mut app.0, old_pid, &corrupt, "1.0.0-test.1");
        app.0.begin_detached_core_install(corrupt, zip.clone(), "1.0.0-test.1".into()).unwrap();
        let err = poll(&mut app.0, false, "archive hash refusal").unwrap_err();
        assert!(err.contains("SHA-256 mismatch"), "archive hash refusal: {err:?}");
        assert!(prior.0.try_wait().unwrap().is_none());
        listener_owned(old_pid, port).unwrap();
        assert_eq!(file_sha(&target).unwrap(), old_sha);

        fs::write(root.root.join("config.yaml"), config.replace("127.0.0.1", "0.0.0.0")).unwrap();
        wait_detached_ready(&mut app.0, old_pid, &candidate, "1.0.0-test.1");
        app.0.begin_detached_core_install(candidate.clone(), zip.clone(), "1.0.0-test.1".into()).unwrap();
        let err = poll(&mut app.0, false, "non-loopback config refusal").unwrap_err();
        assert!(err.contains("explicit 127.0.0.1"), "non-loopback config refusal: {err:?}");
        assert!(prior.0.try_wait().unwrap().is_none());
        listener_owned(old_pid, port).unwrap();
        assert_eq!(file_sha(&target).unwrap(), old_sha);
        fs::write(root.root.join("config.yaml"), &config).unwrap();

        // Existing writer/share conflict must refuse before terminating.
        use std::os::windows::fs::OpenOptionsExt;
        let writer = OpenOptions::new().write(true).share_mode(7).open(root.root.join("config.yaml")).unwrap();
        wait_detached_ready(&mut app.0, old_pid, &candidate, "1.0.0-test.1");
        app.0.begin_detached_core_install(candidate.clone(), zip.clone(), "1.0.0-test.1".into()).unwrap();
        let err = poll(&mut app.0, false, "concurrent config writer refusal").unwrap_err();
        assert!(err.contains("Cannot safely pin"), "concurrent config writer refusal: {err:?}");
        assert!(prior.0.try_wait().unwrap().is_none());
        drop(writer);

        // Inject actual TerminateProcess-refused result into the bound-handle
        // operation, exercising the real refusal branch while the old child is live.
        wait_detached_ready(&mut app.0, old_pid, &candidate, "1.0.0-test.1");
        job.inject(detached_test_jobs::Injection::Refuse);
        app.0.begin_detached_core_install(candidate.clone(), zip.clone(), "1.0.0-test.1".into()).unwrap();
        let err = poll(&mut app.0, false, "bound termination refusal").unwrap_err();
        assert!(err.contains("TerminateProcess refused"), "bound termination refusal: {err:?}");
        assert!(prior.0.try_wait().unwrap().is_none());
        listener_owned(old_pid, port).unwrap();
        assert_eq!(file_sha(&target).unwrap(), old_sha);

        // One explicit manual action replaces, creates a truly owned child
        // and retains a verified backup; no preparatory restart or second kill.
        wait_detached_ready(&mut app.0, old_pid, &candidate, "1.0.0-test.1");
        app.0.begin_detached_core_install(candidate, zip, "1.0.0-test.1".into()).unwrap();
        let result = poll(&mut app.0, true, "manual verified replacement").unwrap();
        assert!(result.contains("v1.0.0-test.2"), "manual verified replacement: {result:?}");
        assert!(prior.0.try_wait().unwrap().is_some());
        let installed = app.0.child.as_ref().unwrap().id();
        assert_ne!(old_pid, installed);
        assert_eq!(file_sha(&target).unwrap(), new_sha);
        let backups: Vec<PathBuf> = fs::read_dir(&root.root).unwrap().filter_map(|entry| {
            let path = entry.ok()?.path().join("previous.exe");
            path.is_file().then_some(path)
        }).collect();
        assert_eq!(backups.len(), 1);
        assert_eq!(file_sha(&backups[0]).unwrap(), old_sha);

        // Same explicit detached path: failed candidate start rolls back
        // exact verified previous bytes and restarts as a real owned child.
        let mut second = Retained(app.0.child.take().unwrap());
        second.0.control = None;
        wait_detached_ready(&mut app.0, installed, &bad_candidate, "1.0.0-test.2");
        assert!(app.0.can_offer_detached_force() && app.0.owned_core_target().is_none());
        app.0.begin_detached_core_install(bad_candidate.clone(), bad_zip.clone(), "1.0.0-test.2".into()).unwrap();
        let err = poll(&mut app.0, true, "failed candidate startup and rollback").unwrap_err();
        assert!(err.contains("Updated Core exited") && err.contains("previous Core restored and healthy"), "{err}");
        assert!(second.0.try_wait().unwrap().is_some());
        assert_ne!(app.0.child.as_ref().unwrap().id(), installed);
        assert_eq!(file_sha(&target).unwrap(), new_sha);
        assert_eq!(fs::read_to_string(root.root.join("config.yaml")).unwrap(), config);
        assert_eq!(fs::read(root.root.join("runtime.db")).unwrap(), b"fixture-db");
        assert_eq!(fs::read(root.root.join("keys.yaml")).unwrap(), b"synthetic-keys");
        assert!(!root.root.join(".harbor-core-update.lock").exists());

        // Inject wait-timeout into the actual bound-handle operation after
        // its real TerminateProcess succeeds. Its pending branch must recover
        // only the unchanged old image under newly reacquired old/config pins.
        let mut third = Retained(app.0.child.take().unwrap());
        let recovered_pid = third.0.id();
        third.0.control = None;
        wait_detached_ready(&mut app.0, recovered_pid, &bad_candidate, "1.0.0-test.2");
        job.inject(detached_test_jobs::Injection::WaitTimeout);
        app.0.begin_detached_core_install(bad_candidate, bad_zip, "1.0.0-test.2".into()).unwrap();
        let late = poll(&mut app.0, true, "uncertain wait and old-only recovery").unwrap_err();
        assert!(late.contains("exit not confirmed before timeout") && late.contains("previous Core restored and healthy"), "{late}");
        assert!(third.0.try_wait().unwrap().is_some());
        assert_ne!(app.0.child.as_ref().unwrap().id(), recovered_pid);
        assert_eq!(file_sha(&target).unwrap(), new_sha);
        assert!(!root.root.join(".harbor-core-update.lock").exists());
        assert_eq!(job.checked_starts(), 4); // new, failed new, rollback old, late-exit old
        let dir = root.root.canonicalize().unwrap();
        let exe = target.canonicalize().unwrap();

        // Explicit "stop waiting" must leave the bound synthetic process
        // alive and never install or restart. Harness cleans this exact child.
        let mut fourth = Retained(app.0.child.take().unwrap());
        fourth.0.control = None;
        let directory_identity = detached_pins::DirectoryPin::open(&dir).unwrap().receipt();
        app.0.detached_recovery = Some(DetachedRecovery {
            binding: detached_process::Binding::acquire(&exe, port).unwrap(),
            lock: detached_pins::DeploymentLock::take(&dir).unwrap(),
            config_sha: file_sha(&dir.join("config.yaml")).unwrap(),
            directory_identity,
            recovery: Recovery { exe, dir, port, old_sha: new_sha.clone(), reason: "synthetic pending cancellation".into() },
            _stage: None,
        });
        app.0.scan(false);
        assert!(app.0.detached_recovery_pending() && app.0.core_install_busy());
        assert!(!app.0.can_offer_detached_force() && app.0.owned_core_target().is_none());
        assert!(app.0.begin(SvcAction::Restart).is_err());
        app.0.abandon_detached_recovery();
        assert!(!app.0.detached_recovery_pending() && !app.0.busy());
        assert!(fourth.0.try_wait().unwrap().is_none());
        listener_owned(fourth.0.id(), port).unwrap();
        assert_eq!(file_sha(&target).unwrap(), new_sha);
        assert!(!root.root.join(".harbor-core-update.lock").exists());

        // Only the new explicit promotion API can interrupt a detached Test
        // process for a newer Stable version. Existing Force stays Test-only.
        wait_detached_ready(&mut app.0, fourth.0.id(), &stable_candidate, "1.0.0-test.2");
        assert!(app.0.begin_detached_core_install(stable_candidate.clone(), stable_zip.clone(), "1.0.0-test.2".into()).is_err());
        assert!(app.0.begin_detached_core_cross_channel(stable_candidate.clone(), stable_zip.clone(), "1.0.1-test.1".into(), Channel::Stable).is_err());
        app.0.local = false;
        assert!(app.0.begin_detached_core_cross_channel(stable_candidate.clone(), stable_zip.clone(), "1.0.0-test.2".into(), Channel::Stable).is_err());
        app.0.local = true;
        // Actual stale tag and archive substitution must refuse before stopping.
        wait_detached_ready(&mut app.0, fourth.0.id(), &stable_candidate, "1.0.0-test.1");
        app.0.begin_detached_core_cross_channel(stable_candidate.clone(), stable_zip.clone(), "1.0.0-test.1".into(), Channel::Stable).unwrap();
        assert!(poll(&mut app.0, false, "stale Test identity").unwrap_err().contains("version does not match"));
        assert!(fourth.0.try_wait().unwrap().is_none());
        let substituted = files.root.join("substituted-stable.zip");
        let mut bytes = fs::read(&stable_zip).unwrap();
        bytes[0] ^= 1;
        fs::write(&substituted, bytes).unwrap();
        wait_detached_ready(&mut app.0, fourth.0.id(), &stable_candidate, "1.0.0-test.2");
        app.0.begin_detached_core_cross_channel(stable_candidate.clone(), substituted, "1.0.0-test.2".into(), Channel::Stable).unwrap();
        assert!(poll(&mut app.0, false, "corrupt Stable archive").unwrap_err().contains("SHA-256 mismatch"));
        assert!(fourth.0.try_wait().unwrap().is_none());
        listener_owned(fourth.0.id(), port).unwrap();
        assert_eq!(file_sha(&target).unwrap(), new_sha);
        wait_detached_ready(&mut app.0, fourth.0.id(), &bad_stable_candidate, "1.0.0-test.2");
        app.0.begin_detached_core_cross_channel(bad_stable_candidate, bad_stable_zip, "1.0.0-test.2".into(), Channel::Stable).unwrap();
        let err = poll(&mut app.0, true, "failed Stable promotion and Test rollback").unwrap_err();
        assert!(err.contains("Updated Core exited") && err.contains("previous Core restored and healthy"), "{err}");
        assert!(fourth.0.try_wait().unwrap().is_some());
        assert_eq!(file_sha(&target).unwrap(), new_sha);
        let mut fifth = Retained(app.0.child.take().unwrap());
        fifth.0.control = None;
        wait_detached_ready(&mut app.0, fifth.0.id(), &stable_candidate, "1.0.0-test.2");
        app.0.begin_detached_core_cross_channel(stable_candidate, stable_zip, "1.0.0-test.2".into(), Channel::Stable).unwrap();
        assert!(poll(&mut app.0, true, "explicit detached Test to Stable").unwrap().contains("v1.0.0"));
        assert!(fifth.0.try_wait().unwrap().is_some());
        assert_eq!(file_sha(&target).unwrap(), file_sha(&stable).unwrap());
        assert_eq!(fs::read_to_string(root.root.join("config.yaml")).unwrap(), config);
        assert_eq!(fs::read(root.root.join("runtime.db")).unwrap(), b"fixture-db");
        assert_eq!(fs::read(root.root.join("keys.yaml")).unwrap(), b"synthetic-keys");
        assert!(!root.root.join(".harbor-core-update.lock").exists());
        assert_eq!(job.checked_starts(), 7); // two failed-promotion/rollback starts and one successful Stable start
        // Lose the new Console's private ownership again. Upgrading Stable to a
        // newer Test requires the same explicit detached HANDLE-bound operation.
        let mut sixth = Retained(app.0.child.take().unwrap());
        sixth.0.control = None;
        wait_detached_ready(&mut app.0, sixth.0.id(), &next_test_candidate, "1.0.0");
        assert!(app.0.begin_detached_core_install(next_test_candidate.clone(), next_test_zip.clone(), "1.0.0".into()).is_err());
        assert!(app.0.begin_detached_core_cross_channel(next_test_candidate.clone(), next_test_zip.clone(), "1.0.0".into(), Channel::Stable).is_err());
        assert!(sixth.0.try_wait().unwrap().is_none());
        assert_eq!(file_sha(&target).unwrap(), file_sha(&stable).unwrap());
        app.0.begin_detached_core_cross_channel(next_test_candidate, next_test_zip, "1.0.0".into(), Channel::Test).unwrap();
        assert!(poll(&mut app.0, true, "explicit detached Stable to Test").unwrap().contains("v1.0.1-test.1"));
        assert!(sixth.0.try_wait().unwrap().is_some());
        assert_eq!(file_sha(&target).unwrap(), file_sha(&next_test).unwrap());
        assert_eq!(fs::read_to_string(root.root.join("config.yaml")).unwrap(), config);
        assert_eq!(fs::read(root.root.join("runtime.db")).unwrap(), b"fixture-db");
        assert_eq!(fs::read(root.root.join("keys.yaml")).unwrap(), b"synthetic-keys");
        assert!(!root.root.join(".harbor-core-update.lock").exists());
        assert_eq!(job.checked_starts(), 8);
    }

    #[test]
    fn atomic_replacement_rejects_bad_hash_and_rolls_back_only_its_own_bytes() {
        let fixture = Stage::new(&std::env::temp_dir()).unwrap();
        let target = fixture.root.join("target.exe");
        let config = fixture.root.join("config.yaml");
        let db = fixture.root.join("runtime.db");
        let keys = fixture.root.join("keys.yaml");
        fs::write(&target, b"installed Core fixture").unwrap();
        fs::write(&fixture.incoming, b"new Core fixture").unwrap();
        fs::write(&config, b"loopback synthetic config").unwrap();
        fs::write(&db, b"synthetic db").unwrap();
        fs::write(&keys, b"synthetic key file").unwrap();
        let old = file_sha(&target).unwrap();
        let new = file_sha(&fixture.incoming).unwrap();
        assert!(replace(&target, &old, &fixture.incoming, &"0".repeat(64), &fixture.backup).is_err());
        assert_eq!(file_sha(&target).unwrap(), old);
        assert!(!fixture.backup.exists());
        replace(&target, &old, &fixture.incoming, &new, &fixture.backup).unwrap();
        assert_eq!(file_sha(&target).unwrap(), new);
        replace(&target, &new, &fixture.backup, &old, &fixture.failed).unwrap();
        assert_eq!(file_sha(&target).unwrap(), old);
        assert_eq!(fs::read(&config).unwrap(), b"loopback synthetic config");
        assert_eq!(fs::read(&db).unwrap(), b"synthetic db");
        assert_eq!(fs::read(&keys).unwrap(), b"synthetic key file");
        for path in [&target, &config, &db, &keys, &fixture.failed] { fs::remove_file(path).unwrap(); }
    }
}
