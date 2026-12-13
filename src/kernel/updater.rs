//! Release discovery and verified staging. No mutation of the live deployment.
use serde::{Deserialize, Serialize};
use std::{path::PathBuf, process::Command};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Component { Console, Core }
impl Component {
    pub fn repo(self) -> &'static str {
        match self { Self::Console => "agent-harbor-console", Self::Core => "agent-harbor" }
    }
    fn asset_matches(self, name: &str) -> bool {
        match self {
            Self::Console => name == "fag-console.exe",
            Self::Core => name.starts_with("agent-harbor-") && name.ends_with("-windows-x64-portable.zip"),
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct Asset {
    pub name: String,
    pub size: u64,
    pub browser_download_url: String,
    pub digest: Option<String>,
}
#[derive(Clone, Debug, Deserialize)]
pub struct Release {
    pub tag_name: String,
    pub published_at: Option<String>,
    pub target_commitish: String,
    pub prerelease: bool,
    pub draft: bool,
    pub assets: Vec<Asset>,
    #[serde(default)]
    pub body: Option<String>,
}
#[derive(Clone, Debug)]
pub struct Candidate {
    pub component: Component,
    pub release: Release,
    pub asset: Asset,
    pub sha256: String,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Channel {
    Stable,
    Preview,
    Test,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct VersionKey<'a> {
    core: [(usize, &'a str); 3],
    phase: u8,
    sequence: (usize, &'a str),
}

fn version_key(tag: &str) -> Option<(Channel, VersionKey<'_>)> {
    if !valid_segment(tag) { return None; }
    let tag = tag.strip_prefix('v').unwrap_or(tag);
    let (version, suffix) = tag.split_once('-').map_or((tag, None), |(v, s)| (v, Some(s)));
    let num = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) && (s.len() == 1 || !s.starts_with('0'));
    let mut parts = version.split('.');
    let core = [parts.next()?, parts.next()?, parts.next()?];
    if parts.next().is_some() || !core.iter().all(|p| num(p)) { return None; }
    let (channel, phase, n) = match suffix {
        None => (Channel::Stable, 3, "0"),
        Some(suffix) => match suffix.split_once('.')? {
            ("rc", n) if num(n) => (Channel::Preview, 2, n),
            ("preview", n) if num(n) => (Channel::Preview, 1, n),
            ("test", n) if num(n) => (Channel::Test, 0, n),
            _ => return None,
        },
    };
    Some((channel, VersionKey { core: core.map(|s| (s.len(), s)), phase, sequence: (n.len(), n) }))
}

impl Channel {
    fn key(self, release: &Release) -> Option<VersionKey<'_>> {
        let (lane, key) = version_key(&release.tag_name)?;
        (!release.draft && lane == self && release.prerelease == (self != Self::Stable)).then_some(key)
    }

    pub fn accepts(self, release: &Release) -> bool { self.key(release).is_some() }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub automatic: bool,
    pub experimental: bool,
    pub channel: Option<Channel>,
}
impl Default for Preferences {
    fn default() -> Self { Self { automatic: false, experimental: false, channel: None } }
}
impl Preferences {
    pub fn selected_channel(&self) -> Channel {
        self.channel.unwrap_or(if self.experimental { Channel::Preview } else { Channel::Stable })
    }

    fn path() -> PathBuf {
        super::store::settings::path().with_file_name("updater.json")
    }
    pub fn load() -> Self {
        std::fs::read(Self::path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }
    pub fn save(&self) -> Result<(), String> {
        let path = Self::path();
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_vec(self).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        std::fs::rename(tmp, path).map_err(|e| e.to_string())
    }
}
fn valid_segment(s: &str) -> bool {
    !s.is_empty() && s.len() <= 180 && s != "." && s != ".." &&
        s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}
fn verified_digest(a: &Asset) -> Option<String> {
    let s = a.digest.as_deref()?.strip_prefix("sha256:")?;
    (s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())).then(|| s.to_ascii_lowercase())
}
#[cfg(test)]
fn select(component: Component, releases: Vec<Release>, channel: Channel) -> Option<Candidate> {
    select_newer(component, &releases, channel, None)
}

pub fn select_newer(component: Component, releases: &[Release], channel: Channel, current: Option<&str>) -> Option<Candidate> {
    // The user may deliberately change channels. Compare to the currently
    // installed version only within the selected channel, never across lanes.
    let comparable = current.and_then(version_key).filter(|(lane, _)| *lane == channel).map(|(_, key)| key);
    let mut eligible: Vec<_> = releases.iter().filter_map(|row| {
        let key = channel.key(row)?;
        comparable.is_none_or(|floor| key > floor).then_some((key, row))
    }).collect();
    eligible.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.published_at.cmp(&a.1.published_at)));
    for (_, release) in eligible {
        for asset in &release.assets {
            let expected = format!("https://github.com/sdbzd/{}/releases/download/{}/{}", component.repo(), release.tag_name, asset.name);
            if !component.asset_matches(&asset.name) || !valid_segment(&asset.name) ||
                asset.browser_download_url != expected || asset.size == 0 || asset.size > 256 * 1024 * 1024 { continue; }
            if let Some(sha256) = verified_digest(asset) {
                return Some(Candidate { component, release: release.clone(), asset: asset.clone(), sha256 });
            }
        }
    }
    None
}

#[cfg(windows)]
fn windows_powershell(script: &str) -> Result<Command, String> {
    use std::os::windows::process::CommandExt;
    let root = std::env::var_os("SystemRoot").filter(|v| !v.is_empty())
        .ok_or("Windows SystemRoot unavailable")?;
    let binary = PathBuf::from(root)
        .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    // A caller launched from PowerShell 7 can inherit a module path for the
    // wrong edition. Import only the in-box modules for this interpreter.
    const MODULES: &str = r#"
Import-Module -Name ([IO.Path]::Combine($PSHOME,'Modules','Microsoft.PowerShell.Management','Microsoft.PowerShell.Management.psd1')) -ErrorAction Stop
Import-Module -Name ([IO.Path]::Combine($PSHOME,'Modules','Microsoft.PowerShell.Utility','Microsoft.PowerShell.Utility.psd1')) -ErrorAction Stop
"#;
    let mut cmd = Command::new(binary);
    cmd.creation_flags(0x08000000);
    cmd.args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command"]);
    cmd.arg(format!("{MODULES}\n{script}"));
    Ok(cmd)
}

#[cfg(windows)]
fn powershell(script: &str, envs: &[(&str, &str)]) -> Result<String, String> {
    let mut cmd = windows_powershell(script)?;
    for (key, val) in envs { cmd.env(key, val); }
    let out = cmd.output().map_err(|e| e.to_string())?;
    if !out.status.success() { return Err(String::from_utf8_lossy(&out.stderr).trim().chars().take(500).collect()); }
    String::from_utf8(out.stdout).map_err(|e| e.to_string())
}
#[cfg(not(windows))]
fn powershell(_: &str, _: &[(&str, &str)]) -> Result<String, String> {
    Err("Portable updater currently supports Windows only".into())
}

// Only a fresh, successful management response from the current gateway can
// provide a version floor. A retained snapshot alone does not prove connection.
pub fn fresh_core_version(version: Option<&str>, connected: bool, age: Option<std::time::Duration>, max_age: std::time::Duration) -> Option<&str> {
    if connected && age.is_some_and(|age| age <= max_age) { version.filter(|s| !s.is_empty()) } else { None }
}

pub fn current_for_channel(component: Component, channel: Channel, core_version: Option<&str>) -> Option<&str> {
    let version = match component {
        Component::Console => option_env!("HARBOR_CONSOLE_BUILD_VERSION"),
        Component::Core => core_version,
    };
    version.filter(|v| version_key(v).is_some_and(|(lane, _)| lane == channel))
}


#[cfg(all(windows, feature = "console-frame-lab"))]
fn manual_lab_root() -> Result<Option<PathBuf>, String> {
    let Some(value) = std::env::var_os("HARBOR_MANUAL_UPDATE_LAB") else { return Ok(None); };
    let root = std::fs::canonicalize(PathBuf::from(value)).map_err(|e| e.to_string())?;
    let exe = std::fs::canonicalize(std::env::current_exe().map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    let appdata = std::env::var_os("APPDATA").ok_or("Manual update lab requires isolated APPDATA")?;
    let appdata = std::fs::canonicalize(PathBuf::from(appdata)).map_err(|e| e.to_string())?;
    if exe != root.join("installed").join("fag-console.exe") || appdata != root.join("appdata") {
        return Err("Manual update lab requires its own installed executable and APPDATA".into());
    }
    Ok(Some(root))
}

#[cfg(all(windows, feature = "console-frame-lab"))]
fn manual_lab_file(root: &std::path::Path, name: &str) -> Result<PathBuf, String> {
    let path = root.join(name);
    if std::fs::canonicalize(&path).map_err(|e| e.to_string())? != path || !path.is_file() {
        return Err("Manual update fixture must be a local file under the lab root".into());
    }
    Ok(path)
}

#[cfg(all(windows, feature = "console-frame-lab"))]
fn fixture_frame_commit(record: &str, verified_sha256: &str) -> Result<String, String> {
    fn hex(value: &str, len: usize) -> bool {
        value.len() == len && value.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    }
    let mut fields = record.split_ascii_whitespace();
    match (fields.next(), fields.next(), fields.next()) {
        (Some(sha), Some(commit), None) if sha == verified_sha256 && hex(sha,64) && hex(commit,40) => Ok(commit.into()),
        _ => Err("Manual update fixture must bind the staged SHA-256 to its embedded build".into()),
    }
}

pub fn discover(component: Component) -> Result<Vec<Release>, String> {
    #[cfg(all(windows, feature = "console-frame-lab"))]
    if let Some(root) = manual_lab_root()? {
        if component != Component::Console { return Ok(Vec::new()); }
        let manifest = manual_lab_file(&root, "releases.json")?;
        let json = std::fs::read_to_string(manifest).map_err(|e| e.to_string())?;
        return serde_json::from_str(json.trim_start_matches('\u{feff}').trim()).map_err(|e| e.to_string());
    }
    let url = format!("https://api.github.com/repos/sdbzd/{}/releases?per_page=30", component.repo());
    let json = powershell(
        "$ErrorActionPreference='Stop'; [Console]::OutputEncoding=[Text.Encoding]::UTF8; (Invoke-WebRequest -UseBasicParsing -Uri $env:HARBOR_UPDATE_URL -Headers @{'User-Agent'='Agent-Harbor-Console';'Accept'='application/vnd.github+json'} -TimeoutSec 25).Content",
        &[("HARBOR_UPDATE_URL", &url)]
    )?;
    serde_json::from_str(json.trim_start_matches('\u{feff}').trim()).map_err(|e| e.to_string())
}

pub fn stage(candidate: &Candidate) -> Result<PathBuf, String> {
    #[cfg(all(windows, feature = "console-frame-lab"))]
    if let Some(root) = manual_lab_root()? {
        if candidate.component != Component::Console { return Err("Manual lab does not install Core".into()); }
        let source = manual_lab_file(&root, "candidate.exe")?;
        return stage_at(&root.join("appdata").join("updates"), candidate, Some(&source));
    }
    let root = super::store::settings::path().with_file_name("updates");
    stage_at(&root, candidate, None)
}

fn stage_at(root: &std::path::Path, candidate: &Candidate, fixture: Option<&std::path::Path>) -> Result<PathBuf, String> {
    let dir = root.join(candidate.component.repo()).join(&candidate.release.tag_name);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let file = dir.join(&candidate.asset.name);
    let tmp = dir.join(format!("{}.part", candidate.asset.name));
    let target = tmp.to_str().ok_or("Invalid staging path")?;
    let size = candidate.asset.size.to_string();
    const VERIFY: &str = "if ((Get-Item -LiteralPath $env:HARBOR_UPDATE_PATH).Length -ne [long]$env:HARBOR_UPDATE_SIZE) { throw 'Size mismatch' }; if ((Get-FileHash -Algorithm SHA256 -LiteralPath $env:HARBOR_UPDATE_PATH).Hash.ToLowerInvariant() -ne $env:HARBOR_UPDATE_SHA) { throw 'SHA-256 mismatch' }";
    let result = match fixture {
        #[cfg(all(windows, feature = "console-frame-lab"))]
        Some(source) => {
            let source = source.to_str().ok_or("Invalid manual lab source path")?;
            powershell(
                &format!("$ErrorActionPreference='Stop'; Copy-Item -LiteralPath $env:HARBOR_UPDATE_FIXTURE -Destination $env:HARBOR_UPDATE_PATH; {VERIFY}"),
                &[("HARBOR_UPDATE_FIXTURE", source), ("HARBOR_UPDATE_PATH", target), ("HARBOR_UPDATE_SIZE", &size), ("HARBOR_UPDATE_SHA", &candidate.sha256)]
            )
        }
        #[cfg(not(all(windows, feature = "console-frame-lab")))]
        Some(_) => return Err("Local fixture not enabled".into()),
        None => powershell(
            &format!("$ErrorActionPreference='Stop'; Invoke-WebRequest -UseBasicParsing -Uri $env:HARBOR_UPDATE_URL -OutFile $env:HARBOR_UPDATE_PATH -TimeoutSec 180; {VERIFY}"),
            &[("HARBOR_UPDATE_URL", &candidate.asset.browser_download_url), ("HARBOR_UPDATE_PATH", target), ("HARBOR_UPDATE_SIZE", &size), ("HARBOR_UPDATE_SHA", &candidate.sha256)]
        ),
    };
    if let Err(e) = result { let _ = std::fs::remove_file(&tmp); return Err(e); }
    std::fs::rename(&tmp, &file).map_err(|e| e.to_string())?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn release(tag: &str, pre: bool, date: &str) -> Release {
        Release { tag_name: tag.into(), published_at: Some(date.into()), target_commitish: "main".into(), prerelease: pre, draft: false, body: None,
            assets: vec![Asset { name: "fag-console.exe".into(), size: 10, digest: Some(format!("sha256:{}", "a".repeat(64))),
                browser_download_url: format!("https://github.com/sdbzd/agent-harbor-console/releases/download/{tag}/fag-console.exe") }] }
    }
    #[cfg(all(windows, feature = "console-frame-lab"))]
    #[test]
    fn fixture_frame_commit_requires_exact_canonical_identity() {
        let sha = "a".repeat(64);
        let build = "b".repeat(40);
        assert_eq!(fixture_frame_commit(&format!("{sha} {build}\r\n"), &sha).unwrap(), build);
        for record in [format!("{sha} {build} extra"), format!("{sha} main"),
            format!("{sha} {}", build.to_uppercase()), format!("{} {build}", "c".repeat(64)),
            String::new()] {
            assert!(fixture_frame_commit(&record, &sha).is_err(), "{record:?}");
        }
    }
    #[cfg(all(windows, feature = "console-frame-lab"))]
    #[test]
    fn manual_fixture_verifies_bytes_and_keeps_previous_good_stage() {
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("harbor-manual-stage-{}-{nonce}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let root = std::fs::canonicalize(root).unwrap();
        let source = root.join("candidate.exe");
        std::fs::write(&source, b"abc").unwrap();
        let digest = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let tag = "v99.0.0-test.1";
        let mut row = release(tag, true, "2026-01-01");
        row.assets[0].size = 3;
        row.assets[0].digest = Some(format!("sha256:{digest}"));
        let candidate = select_newer(Component::Console, &[row], Channel::Test, None).unwrap();
        let stage = root.join("stage");
        let final_path = stage.join(Component::Console.repo()).join(tag).join("fag-console.exe");
        let part = final_path.with_file_name("fag-console.exe.part");
        for incorrect_size in [false, true] {
            let mut bad = candidate.clone();
            if incorrect_size { bad.asset.size = 4; } else { bad.sha256 = "0".repeat(64); }
            let error = stage_at(&stage, &bad, Some(&source)).unwrap_err();
            assert!(error.contains(if incorrect_size { "Size mismatch" } else { "SHA-256 mismatch" }), "{error}");
            assert!(!final_path.exists() && !part.exists());
        }
        assert_eq!(stage_at(&stage, &candidate, Some(&source)).unwrap(), final_path);
        assert_eq!(std::fs::read(&final_path).unwrap(), b"abc");
        std::fs::write(&source, b"bad").unwrap();
        assert!(stage_at(&stage, &candidate, Some(&source)).unwrap_err().contains("SHA-256 mismatch"));
        assert_eq!(std::fs::read(&final_path).unwrap(), b"abc");
        assert!(!part.exists());
        std::fs::remove_file(&final_path).unwrap();
        std::fs::remove_file(&source).unwrap();
        let mut dir = final_path.parent();
        while let Some(path) = dir {
            if !path.starts_with(&root) { break; }
            std::fs::remove_dir(path).unwrap();
            if path == root { break; }
            dir = path.parent();
        }
    }

    #[test]
    fn channels_are_disjoint_and_keep_legacy_rc() {
        let rows = vec![
            release("v1.0.0", false, "2026-01-01"),
            release("v1.0.0-test.2026121101", true, "2026-01-05"),
            release("v1.0.0-rc.2", true, "2026-01-03"),
            release("v1.0.1-preview.1", true, "2026-01-04"),
            release("v1.0.0-test.4-extra", true, "2026-01-06"),
            release("v1.0.0-test.1", false, "2026-01-06"),
            release("v1.0.0-preview.7", false, "2026-01-06"),
            release("v1.0.1", true, "2026-01-06"),
        ];
        for (channel, tag) in [(Channel::Stable, "v1.0.0"), (Channel::Preview, "v1.0.1-preview.1"), (Channel::Test, "v1.0.0-test.2026121101")] {
            assert_eq!(select(Component::Console, rows.clone(), channel).unwrap().release.tag_name, tag);
        }
        assert!(Channel::Preview.accepts(&rows[2]));
        assert!(!Channel::Test.accepts(&rows[2]));
        let mut draft = rows[1].clone();
        draft.draft = true;
        assert!(select(Component::Console, vec![draft], Channel::Test).is_none());
    }

    #[test]
    fn legacy_settings_preserve_manual_preview_and_new_choice() {
        for (json, expected) in [
            ("{}", Channel::Stable),
            (r#"{"automatic":true,"experimental":false}"#, Channel::Stable),
            (r#"{"automatic":true,"experimental":true}"#, Channel::Preview),
            (r#"{"experimental":true,"channel":"test"}"#, Channel::Test),
        ] {
            let prefs: Preferences = serde_json::from_str(json).unwrap();
            assert_eq!(prefs.selected_channel(), expected);
            assert_eq!(serde_json::from_slice::<Preferences>(&serde_json::to_vec(&prefs).unwrap()).unwrap().selected_channel(), expected);
        }
        assert!(!Preferences::default().automatic);
    }
    #[test]
    fn numeric_test_order_blocks_a_late_backfill_and_current_version() {
        let rows = vec![
            release("v1.0.0-test.9", true, "2026-01-08"),
            release("v1.0.0-test.10", true, "2026-01-01"),
            release("v1.0.0-test.01", true, "2026-01-09"),
        ];
        let pick = |current| select_newer(Component::Console, &rows, Channel::Test, current).map(|v| v.release.tag_name);
        assert_eq!(pick(None).as_deref(), Some("v1.0.0-test.10"));
        assert_eq!(pick(Some("v1.0.0-test.9")).as_deref(), Some("v1.0.0-test.10"));
        assert_eq!(pick(Some("v1.0.0-test.10")), None);
        assert_eq!(pick(Some("v1.0.0-test.11")), None);
        assert_eq!(pick(Some("v1.1.0-rc.1")).as_deref(), Some("v1.0.0-test.10"));
        assert_eq!(pick(Some("v1.0.0-dev")).as_deref(), Some("v1.0.0-test.10"));
    }

    #[test]
    fn numeric_base_and_preview_priority_outweigh_publication_time() {
        let rows = vec![
            release("v1.9.0-preview.42", true, "2026-01-12"),
            release("v1.10.0-preview.3", true, "2026-01-11"),
            release("v1.10.0-rc.1", true, "2026-01-01"),
            release("v1.9.9", false, "2026-01-12"),
            release("v1.10.0", false, "2026-01-01"),
        ];
        let pick = |channel| select(Component::Console, rows.clone(), channel).unwrap().release.tag_name;
        assert_eq!(pick(Channel::Preview), "v1.10.0-rc.1");
        assert_eq!(pick(Channel::Stable), "v1.10.0");
    }
    #[test]
    fn skipped_bad_test_asset_never_crosses_channel_or_offers_installed_test() {
        let mut invalid = release("v0.1.0-test.11", true, "2026-12-13");
        invalid.assets[0].digest = None;
        let older = release("v0.1.0-test.10", true, "2026-12-12");
        let mut public_rc = release("v0.1.0-rc.2", true, "2026-12-02");
        public_rc.assets[0].digest = Some("sha256:a6ddc879a400f0258dd3ec7e1cd0074c1f9df8e496af6a39b8d2903845e6aa87".into());
        let rows = [invalid, public_rc, older];
        let current = Some("v0.1.0-test.9");
        let selected = select_newer(Component::Console, &rows, Channel::Test, current).unwrap();
        assert_eq!(selected.release.tag_name, "v0.1.0-test.10");
        for installed in ["v0.1.0-test.10", "v0.1.0-test.11", "v0.1.0-test.12"] {
            assert!(select_newer(Component::Console, &rows, Channel::Test, Some(installed)).is_none());
        }
        let preview = select_newer(Component::Console, &rows, Channel::Preview, current).unwrap();
        assert_eq!(preview.release.tag_name, "v0.1.0-rc.2");
    }
    #[test]
    fn rejects_unverified_or_untrusted_assets() {
        let mut r = release("v1", false, "2026-01-01");
        r.assets[0].digest = None;
        assert!(select(Component::Console, vec![r], Channel::Stable).is_none());
        let mut r = release("v1", false, "2026-01-01");
        r.assets[0].browser_download_url = "https://example.org/fag-console.exe".into();
        assert!(select(Component::Console, vec![r], Channel::Stable).is_none());
    }
}


// Quote a single argument according to the Windows CRT command-line rules.
// Start-Process does not preserve argument boundaries when handed an array;
// pass it one already-quoted Windows command line instead.
#[cfg(any(windows, test))]
fn windows_command_line(args: impl IntoIterator<Item = impl AsRef<str>>) -> String {
    let mut out = String::new();
    for arg in args {
        if !out.is_empty() { out.push(' '); }
        out.push('"');
        let mut slashes = 0;
        for ch in arg.as_ref().chars() {
            if ch == '\\' {
                slashes += 1;
                continue;
            }
            if ch == '"' { slashes = 2 * slashes + 1; }
            out.extend(std::iter::repeat('\\').take(slashes));
            slashes = 0;
            out.push(ch);
        }
        out.extend(std::iter::repeat('\\').take(2 * slashes));
        out.push('"');
    }
    out
}

#[cfg(windows)]
const CONSOLE_INSTALL_SCRIPT: &str = r#"
$ErrorActionPreference='Stop'
$target=$env:AH_TARGET
$source=$env:AH_SOURCE
$backup=$target+'.previous'
$incoming=$target+'.incoming'
$log=$target+'.update.log'
$child=$null
$replaced=$false
$closed=$false
$receiptDir=$null
$requireFrame=-not [string]::IsNullOrEmpty($env:AH_FRAME_CASE)
$previousSha=$null
function Console-Sha([string]$path) {
  (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant()
}
function Restart-Console {
  if ([string]::IsNullOrEmpty($env:AH_ARG_LINE)) {
    Start-Process -FilePath $target -WorkingDirectory $env:AH_CWD -PassThru
  } else {
    Start-Process -FilePath $target -WorkingDirectory $env:AH_CWD -ArgumentList $env:AH_ARG_LINE -PassThru
  }
}
try {
  $p=Get-Process -Id ([int]$env:AH_PID) -ErrorAction SilentlyContinue
  if($p){
    if($p.StartTime.ToUniversalTime().ToFileTimeUtc() -ne [long]$env:AH_STARTED){throw 'Console process identity changed; update cancelled'}
    if(-not $p.WaitForExit(30000)){throw 'Console did not exit; update cancelled'}
  }
  $closed=$true
  if((Console-Sha $source) -ne $env:AH_SHA){throw 'Staged checksum mismatch'}
  if(Test-Path -LiteralPath $incoming){Remove-Item -LiteralPath $incoming -Force}
  Copy-Item -LiteralPath $source -Destination $incoming
  if((Console-Sha $incoming) -ne $env:AH_SHA){throw 'Copied checksum mismatch'}
  $previousSha=Console-Sha $target
  if(Test-Path -LiteralPath $backup){Remove-Item -LiteralPath $backup -Force}
  [IO.File]::Replace($incoming,$target,$backup)
  $replaced=$true
  if((Console-Sha $target) -ne $env:AH_SHA){throw 'Installed checksum mismatch'}
  if($requireFrame) {
    $nonce=[Guid]::NewGuid().ToString('N')
    $receiptDir=Join-Path $env:AH_FRAME_CASE ('first-frame-'+$nonce)
    New-Item -Path $receiptDir -ItemType Directory -ErrorAction Stop | Out-Null
    $env:HARBOR_FRAME_LAB_ROOT=$receiptDir
    $env:HARBOR_FRAME_LAB_NONCE=$nonce
    try { $child=Restart-Console } finally {
      Remove-Item Env:HARBOR_FRAME_LAB_ROOT,Env:HARBOR_FRAME_LAB_NONCE -ErrorAction SilentlyContinue
    }
    $receipt=Join-Path $receiptDir 'frame.ready'
    $expected="harbor-frame-v1 $nonce $($child.Id) $env:AH_FRAME_COMMIT"
    $timer=[Diagnostics.Stopwatch]::StartNew()
    while($true) {
      if($child.HasExited){throw 'Updated Console exited before first frame'}
      if($timer.ElapsedMilliseconds -ge 12000){throw 'Updated Console first frame timed out'}
      if(Test-Path -LiteralPath $receipt -PathType Leaf) {
        $actual=[IO.File]::ReadAllText($receipt).TrimEnd([char[]]@(13,10))
        if($timer.ElapsedMilliseconds -ge 12000){throw 'Updated Console first frame timed out'}
        if($actual -cne $expected){throw 'Updated Console first-frame identity mismatch'}
        if($child.WaitForExit(250)){throw 'Updated Console exited after first frame'}
        break
      }
      Start-Sleep -Milliseconds 60
    }
    Add-Content -LiteralPath $log -Value 'Update installed; verified isolated first frame' -ErrorAction SilentlyContinue
  } else {
    $child=Restart-Console
    if($child.WaitForExit(5000)){throw 'Updated Console exited during startup'}
    Add-Content -LiteralPath $log -Value 'Update installed; startup process alive' -ErrorAction SilentlyContinue
  }
} catch {
  $msg=$_.Exception.Message
  if($replaced -and (Test-Path -LiteralPath $backup)){
    try {
      if($child -and -not $child.HasExited){$child.Kill();$child.WaitForExit()}
      if((Console-Sha $backup) -ne $previousSha){throw 'Backup checksum mismatch'}
      # Reuse our same-directory temporary path as the real destination backup;
      # Windows PowerShell can coerce the optional null path into an empty string.
      [IO.File]::Replace($backup,$target,$incoming)
      if((Console-Sha $target) -ne $previousSha){throw 'Restored checksum mismatch'}
      Restart-Console | Out-Null
      Remove-Item -LiteralPath $incoming -Force -ErrorAction SilentlyContinue
      $msg+='; previous executable restored'
    } catch {$msg+='; rollback failed: '+$_.Exception.Message}
  } elseif($closed -and -not $replaced -and (Test-Path -LiteralPath $target)) {
    try {
      if($previousSha -and (Console-Sha $target) -ne $previousSha){throw 'Previous executable changed'}
      Restart-Console | Out-Null
      $msg+='; unchanged Console restarted'
    } catch {$msg+='; restart failed: '+$_.Exception.Message}
  }
  Add-Content -LiteralPath $log -Value $msg -ErrorAction SilentlyContinue
  exit 1
} finally {
  if($receiptDir){
    Remove-Item -LiteralPath (Join-Path $receiptDir 'frame.ready') -Force -ErrorAction SilentlyContinue
    try { [IO.Directory]::Delete($receiptDir,$false) } catch {}
  }
}
"#;

#[cfg(windows)]
fn installer_command(
    target: &std::path::Path, staged: &std::path::Path, digest: &str,
    pid: u32, started: i64, cwd: &std::path::Path, line: &str,
) -> Result<Command, String> {
    let mut command = windows_powershell(CONSOLE_INSTALL_SCRIPT)?;
    command.env("AH_TARGET", target)
        .env("AH_SOURCE", staged)
        .env("AH_SHA", digest)
        .env("AH_PID", pid.to_string())
        .env("AH_STARTED", started.to_string())
        .env("AH_CWD", cwd)
        .env("AH_ARG_LINE", line)
        .env_remove("AH_FRAME_CASE")
        .env_remove("AH_FRAME_COMMIT");
    Ok(command)
}

/// Spawn a short-lived installer. It waits for the specific Console process,
/// verifies the staged bytes again, and never touches configuration or databases.
#[cfg(windows)]
pub fn install_console(candidate: &Candidate, staged: &std::path::Path) -> Result<(), String> {
    if candidate.component != Component::Console { return Err("Not a Console package".into()); }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    let args = std::env::args_os().skip(1).map(|arg| {
        arg.into_string().map_err(|_| "Cannot preserve a non-Unicode argument during update".to_string())
    }).collect::<Result<Vec<_>, _>>()?;
    let line = windows_command_line(&args);
    let pid = std::process::id();
    // Capture creation time while this Console is still alive; a recycled PID
    // must not be treated as permission to shut down or relaunch an installation.
    let started = powershell(
        "$ErrorActionPreference='Stop'; (Get-Process -Id ([int]$env:AH_LOOKUP_PID)).StartTime.ToUniversalTime().ToFileTimeUtc()",
        &[("AH_LOOKUP_PID", &pid.to_string())],
    )?.trim().parse::<i64>().map_err(|_| "Cannot confirm Console process identity".to_string())?;
    if started <= 0 { return Err("Cannot confirm Console process identity".into()); }
    let mut command = installer_command(&exe, staged, &candidate.sha256, pid, started, &cwd, &line)?;
    #[cfg(feature = "console-frame-lab")]
    if let Some(root) = manual_lab_root()? {
        let staged = std::fs::canonicalize(staged).map_err(|e| e.to_string())?;
        if !staged.starts_with(root.join("appdata").join("updates")) || !staged.is_file() {
            return Err("Manual update staging must stay under isolated APPDATA".into());
        }
        let identity = std::fs::read_to_string(manual_lab_file(&root, "candidate-frame.txt")?)
            .map_err(|e| e.to_string())?;
        let expected = fixture_frame_commit(&identity, &candidate.sha256)?;
        command.env("AH_FRAME_CASE", root).env("AH_FRAME_COMMIT", expected)
            .env_remove("HARBOR_FRAME_LAB_ROOT").env_remove("HARBOR_FRAME_LAB_NONCE");
    }
    command.spawn().map_err(|e| e.to_string())?;
    Ok(())
}
#[cfg(not(windows))]
pub fn install_console(_: &Candidate, _: &std::path::Path) -> Result<(), String> {
    Err("Windows only".into())
}

#[cfg(test)]
mod core_discovery_tests {
    use super::*;
    use std::time::Duration;

    fn release(tag: &str) -> Release {
        let name = "agent-harbor-fixture-windows-x64-portable.zip";
        Release {
            tag_name: tag.into(),
            published_at: None,
            target_commitish: "fixture".into(),
            prerelease: version_key(tag).unwrap().0 != Channel::Stable,
            draft: false,
            assets: vec![Asset {
                name: name.into(),
                size: 42,
                browser_download_url: format!("https://github.com/sdbzd/agent-harbor/releases/download/{tag}/{name}"),
                digest: Some(format!("sha256:{}", "a".repeat(64))),
            }],
            body: None,
        }
    }

    #[test]
    fn core_check_filters_same_channel_and_labels_unknown_or_switched() {
        let installed = "v2.0.0-test.10";
        let max_age = Duration::from_secs(9);
        let fresh = fresh_core_version(Some(installed), true, Some(max_age), max_age);
        let current = current_for_channel(Component::Core, Channel::Test, fresh);
        assert_eq!(current, Some(installed));
        for (tag, expected) in [
            ("v2.0.0-test.9", false),
            ("v2.0.0-test.10", false),
            ("v2.0.0-test.11", true),
        ] {
            assert_eq!(
                select_newer(Component::Core, &[release(tag)], Channel::Test, current).is_some(),
                expected,
                "{tag}",
            );
        }
        let rows = [release("v2.0.0-test.10"), release("v2.0.0-test.9")];
        for version in [
            fresh_core_version(Some(installed), false, Some(Duration::ZERO), max_age),
            fresh_core_version(Some(installed), true, Some(max_age + Duration::from_millis(1)), max_age),
            fresh_core_version(Some(installed), true, None, max_age),
            fresh_core_version(None, false, None, max_age),
            Some("unrecognized.version"),
        ] {
            let current = current_for_channel(Component::Core, Channel::Test, version);
            assert_eq!(current, None);
            assert_eq!(select_newer(Component::Core, &rows, Channel::Test, current).unwrap().release.tag_name, installed);
        }
        // A deliberate channel switch still shows downloads without claiming
        // a newer build; the previous Test result is not a Preview candidate.
        let current = current_for_channel(Component::Core, Channel::Preview, fresh);
        assert_eq!(current, None);
        assert!(select_newer(Component::Core, &rows, Channel::Preview, current).is_none());
        assert!(select_newer(Component::Core, &[release("v2.0.0-rc.1")], Channel::Preview, current).is_some());
    }
}

#[cfg(test)]
mod restart_tests {
    use super::*;

    #[test]
    fn preserves_windows_command_line_argument_boundaries() {
        let args = ["--settings", "", r"C:\测试 path\", r#"say "hi""#, "https://local.test:1234"];
        assert_eq!(
            windows_command_line(args),
            r#""--settings" "" "C:\测试 path\\" "say \"hi\"" "https://local.test:1234""#
        );
        assert_eq!(windows_command_line(std::iter::empty::<&str>()), "");
    }

    #[cfg(windows)]
    #[test]
    fn windows_staging_checks_size_and_sha256_before_publishing_file() {
        use std::{fs, io::{Read, Write}, net::TcpListener, time::{Duration, Instant}};
        const BODY: &[u8] = b"test-console-stage\n";
        const SHA: &str = "56e2d0450e2efbaeef93b2d445a9f452cba9011e2a957964c466d94c576f0999";
        let root = std::env::temp_dir().join(format!("harbor-stage-test-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        for (i, len, digest, expected) in [
            (1, BODY.len() as u64, SHA.to_owned(), None),
            (2, BODY.len() as u64 + 1, SHA.to_owned(), Some("Size mismatch")),
            (3, BODY.len() as u64, "0".repeat(64), Some("SHA-256 mismatch")),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let url = format!("http://{}/stage.exe", listener.local_addr().unwrap());
            let fixture = std::thread::spawn(move || {
                let deadline = Instant::now() + Duration::from_secs(15);
                let mut conn = loop {
                    match listener.accept() {
                        Ok((conn, _)) => break conn,
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
                        Err(e) => panic!("no loopback staging request: {e}"),
                    }
                };
                // Windows can propagate the accept listener's nonblocking mode.
                // Keep accept bounded, but use the existing read timeout for HTTP.
                conn.set_nonblocking(false).unwrap();
                conn.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                let mut request = Vec::<u8>::new();
                let mut buf = [0; 1024];
                while !request.ends_with(b"\r\n\r\n") && request.len() < 8192 {
                    let size = conn.read(&mut buf).unwrap();
                    if size == 0 { break; }
                    request.extend_from_slice(&buf[..size]);
                }
                assert!(request.starts_with(b"GET /stage.exe HTTP/"));
                write!(conn, "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", BODY.len()).unwrap();
                conn.write_all(BODY).unwrap();
            });
            // Internal-only verified-transfer harness; discovery is unchanged
            // and still requires the exact GitHub HTTPS URL in production.
            let tag = format!("v0.1.0-test.{i}");
            let row = Release { tag_name: tag.clone(), published_at: None, target_commitish: "test".into(), prerelease: true, draft: false, assets: Vec::new(), body: None };
            let asset = Asset { name: "fag-console.exe".into(), size: len, browser_download_url: url, digest: Some(format!("sha256:{digest}")) };
            let result = stage_at(&root, &Candidate { component: Component::Console, release: row, asset, sha256: digest }, None);
            let dir = root.join("agent-harbor-console").join(tag);
            assert!(!dir.join("fag-console.exe.part").exists());
            if let Some(expected) = expected {
                assert!(result.unwrap_err().contains(expected));
                assert!(!dir.join("fag-console.exe").exists());
            } else {
                assert_eq!(result.unwrap(), dir.join("fag-console.exe"));
                assert_eq!(fs::read(dir.join("fag-console.exe")).unwrap(), BODY);
            }
            fixture.join().unwrap();
        }
        fs::remove_dir_all(&root).unwrap();
    }

    /// Re-executed through Start-Process by the ignored fixture test on Windows.
    /// In normal cargo test runs it stays ignored.
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn installer_child_fixture() {
        let root = std::path::PathBuf::from(std::env::var_os("AH_TEST_ROOT").unwrap());
        let mode = std::env::var("AH_TEST_MODE").unwrap();
        let variant = if std::fs::read(std::env::current_exe().unwrap()).unwrap().ends_with(b"__fag_console_candidate__") { "new" } else { "old" };
        // The exact test-name argument must arrive for this fixture to run.
        // The test runner also accepts a separate skip substring with spaces and
        // a trailing slash: if it splits into extra args, test startup fails.
        assert!(std::env::args().any(|a| a == "测试 path with spaces\\"));
        assert_eq!(std::env::current_dir().unwrap().canonicalize().unwrap(), root.join("launch cwd").canonicalize().unwrap());
        std::fs::write(root.join(variant), variant).unwrap();
        if variant == "new" && mode == "success" {
            // Stay alive past the installer's startup check. End as soon as the
            // parent has consumed the observable results to keep CI lean.
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(12);
            while std::time::Instant::now() < deadline && !root.join("done").exists() {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn installer_keeps_launch_context_and_sidecars_on_success_and_failure() {
        use std::{fs, io::Write, time::{Duration, Instant}};
        let root = std::env::temp_dir().join(format!("harbor-installer-test-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        fs::create_dir(&root).unwrap();
        let test_exe = std::env::current_exe().unwrap();
        for mode in ["success", "early_exit", "checksum", "pid_reuse"] {
            let dir = root.join(mode);
            fs::create_dir(&dir).unwrap();
            let cwd = dir.join("launch cwd");
            fs::create_dir(&cwd).unwrap();
            let target = dir.join("fixture.exe");
            let staged = dir.join("staged.exe");
            fs::copy(&test_exe, &target).unwrap();
            fs::copy(&test_exe, &staged).unwrap();
            fs::OpenOptions::new().append(true).open(&staged).unwrap()
                .write_all(b"__fag_console_candidate__").unwrap();
            for sidecar in ["config.yaml", "state.db", "settings.json"] {
                fs::write(dir.join(sidecar), sidecar).unwrap();
            }
            let digest = powershell(
                "(Get-FileHash -LiteralPath $env:AH_FIXTURE -Algorithm SHA256).Hash.ToLowerInvariant()",
                &[("AH_FIXTURE", staged.to_str().unwrap())]
            ).unwrap().trim().to_owned();
            let digest = if mode == "checksum" { "0".repeat(64) } else { digest };
            let mut exited = Command::new(&test_exe).arg("--list").stdout(std::process::Stdio::null()).spawn().unwrap();
            let mut pid = exited.id();
            assert!(exited.wait().unwrap().success());
            let line = windows_command_line(["--ignored", "--exact", "kernel::updater::restart_tests::installer_child_fixture", "--skip", "测试 path with spaces\\"]);
            if mode == "pid_reuse" { pid = std::process::id(); } // live process, deliberately different creation time
            let status = installer_command(&target, &staged, &digest, pid, 0, &cwd, &line).unwrap()
                .env("AH_TEST_ROOT", &dir).env("AH_TEST_MODE", mode).status().unwrap();
            // The fixture failure must carry the updater's actual reason, not
            // just a missing marker.
            let log = fs::read(dir.join("fixture.exe.update.log")).unwrap_or_default();
            let log: Vec<_> = log.into_iter().filter(|&b| b != 0).collect();
            let log = String::from_utf8_lossy(&log);
            assert_eq!(status.success(), mode == "success", "{mode}: {log}");
            let marker = dir.join(if mode == "success" { "new" } else { "old" });
            let deadline = Instant::now() + Duration::from_secs(10);
            if mode == "pid_reuse" {
                assert!(!dir.join("new").exists() && !dir.join("old").exists());
                assert!(log.contains("identity changed"), "{mode}: {log}");
                assert!(!dir.join("fixture.exe.incoming").exists());
            } else {
                while !marker.exists() && Instant::now() < deadline { std::thread::sleep(Duration::from_millis(20)); }
                assert!(marker.is_file(), "restart marker absent: {mode}: {log}");
                assert_eq!(dir.join("new").exists(), mode != "checksum");
            }
            assert!(!dir.join("fixture.exe.incoming").exists(), "{mode}: {log}");
            let now = fs::read(&target).unwrap();
            assert_eq!(now.ends_with(b"__fag_console_candidate__"), mode == "success");
            if mode == "success" {
                assert_eq!(fs::read(dir.join("fixture.exe.previous")).unwrap(), fs::read(&test_exe).unwrap());
            } else {
                assert_eq!(now, fs::read(&test_exe).unwrap());
            }
            assert_eq!(fs::read_dir(&cwd).unwrap().count(), 0);
            for sidecar in ["config.yaml", "state.db", "settings.json"] {
                assert_eq!(fs::read(dir.join(sidecar)).unwrap(), sidecar.as_bytes());
            }
            fs::write(dir.join("done"), "").unwrap();
        }
        // Child Windows process handles can take a moment to release.
        for _ in 0..40 {
            if fs::remove_dir_all(&root).is_ok() { return; }
            std::thread::sleep(Duration::from_millis(50));
        }
        fs::remove_dir_all(root).unwrap();
    }
}
