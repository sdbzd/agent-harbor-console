//! Windows-only Core replacement over the Console-owned child's private pipe.
use super::{candidates, port_from_config, port_open, CoreInstallMode, EXE_NAME};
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

pub(super) struct OwnedChild {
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
    cmd.env_remove("HARBOR_LOCAL_DRAIN_PROTOTYPE").env_remove("HARBOR_OWNED_DRAIN_NONCE");
    let nonce = nonce().ok();
    if let Some(n) = &nonce {
        cmd.env("HARBOR_LOCAL_DRAIN_PROTOTYPE", "1").env("HARBOR_OWNED_DRAIN_NONCE", n)
            .stdin(Stdio::piped()).stderr(Stdio::piped());
    } else {
        cmd.stdin(Stdio::null()).stderr(Stdio::from(log.try_clone().map_err(|e| e.to_string())?));
    }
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
    Ok(OwnedChild { child, control, ready: false, pending_recovery: None, exe, dir })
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

struct Stage { root: PathBuf, incoming: PathBuf, backup: PathBuf, failed: PathBuf }
impl Stage {
    fn new(dir: &Path) -> Result<Self, String> {
        let root = dir.join(format!(".harbor-core-update-{}", nonce()?));
        fs::create_dir(&root).map_err(|e| format!("Cannot create staging directory: {e}"))?;
        Ok(Self { incoming: root.join(EXE_NAME), backup: root.join("previous.exe"),
            failed: root.join("failed.exe"), root })
    }
}
impl Drop for Stage {
    fn drop(&mut self) {
        // Never delete a backup automatically or remove any directory recursively.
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
      $output = [IO.File]::Open($env:AH_INCOMING, 'CreateNew', 'Write', 'None')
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
      } finally { $output.Dispose() }
    } finally { $input.Dispose() }
  } finally { $zip.Dispose() }
} finally { $source.Dispose() }
(Get-FileHash -LiteralPath $env:AH_INCOMING -Algorithm SHA256).Hash.ToLowerInvariant()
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
    mode: CoreInstallMode,
) -> Result<String, String> {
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
    let attempt = (|| {
        if port_open(port) { return Err("Core port was taken by another process; no replacement attempted".into()); }
        replace(&exe, &old_sha, &stage.incoming, &new_sha, &stage.backup)?;
        *child = Some(super::start(&exe, &dir, port)?);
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
                if let Err(restore) = replace(&exe, &new_sha, &stage.backup, &old_sha, &stage.failed) {
                    return Err(format!("{e}; rollback refused: {restore}; backup: {}", stage.backup.display()));
                }
                let _ = fs::remove_file(&stage.failed);
            }
            Err(restore_old(child, &exe, &dir, port, &old_sha, e))
        }
    }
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
        use crate::kernel::{service::{Svc, SvcAction}, updater::{Asset, Component, Release}};
        let root = Stage::new(&std::env::temp_dir()).unwrap();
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
            let release = Release { tag_name: tag.into(), published_at: None, target_commitish: "fixture".into(),
                prerelease: true, draft: false, assets: vec![asset.clone()], body: None };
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
        assert_eq!(file_sha(&target).unwrap(), old_sha);
        fs::remove_file(&marker).unwrap();

        app.0.begin_core_install(candidate, zip, "1.0.0-test.1".into()).unwrap();
        assert!(poll(&mut app.0).unwrap().contains("v1.0.0-test.2"));
        assert_eq!(file_sha(&target).unwrap(), new_sha);

        // The marker makes a drain path abort on a missing commit reply. Force must
        // not use that pipe command, and must still roll back a failed new process.
        fs::write(&marker, b"fixture only").unwrap();
        let drain_installed_pid = app.0.child.as_ref().unwrap().id();
        app.0.begin_core_install_mode(bad_candidate, bad_zip, "1.0.0-test.2".into(), CoreInstallMode::Force).unwrap();
        let err = poll(&mut app.0).unwrap_err();
        assert!(err.contains("Updated Core exited") && err.contains("previous Core restored and healthy"), "{err}");
        assert_ne!(app.0.child.as_ref().unwrap().id(), drain_installed_pid);
        assert_eq!(file_sha(&target).unwrap(), new_sha);

        let restored_pid = app.0.child.as_ref().unwrap().id();
        app.0.begin_core_install_mode(forced_candidate, forced_zip, "1.0.0-test.2".into(), CoreInstallMode::Force)
            .unwrap();
        assert!(poll(&mut app.0).unwrap().contains("v1.0.0-test.4"));
        assert_ne!(app.0.child.as_ref().unwrap().id(), restored_pid);
        assert_eq!(file_sha(&target).unwrap(), file_sha(&forced).unwrap());
        assert_eq!(fs::read_to_string(root.root.join("config.yaml")).unwrap(), config);
        assert_eq!(fs::read(root.root.join("runtime.db")).unwrap(), b"fixture-db");
        assert_eq!(fs::read(root.root.join("keys.yaml")).unwrap(), b"synthetic-keys");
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
