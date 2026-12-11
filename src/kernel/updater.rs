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

    #[cfg(test)]
    fn accepts(self, release: &Release) -> bool { self.key(release).is_some() }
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
    select_newer(component, releases, channel, None)
}

fn select_newer(component: Component, releases: Vec<Release>, channel: Channel, current: Option<&str>) -> Option<Candidate> {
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
fn powershell(script: &str, envs: &[(&str, &str)]) -> Result<String, String> {
    use std::os::windows::process::CommandExt;
    let mut cmd = Command::new("powershell.exe");
    cmd.creation_flags(0x08000000);
    cmd.args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", script]);
    for (key, val) in envs { cmd.env(key, val); }
    let out = cmd.output().map_err(|e| e.to_string())?;
    if !out.status.success() { return Err(String::from_utf8_lossy(&out.stderr).trim().chars().take(500).collect()); }
    String::from_utf8(out.stdout).map_err(|e| e.to_string())
}
#[cfg(not(windows))]
fn powershell(_: &str, _: &[(&str, &str)]) -> Result<String, String> {
    Err("Portable updater currently supports Windows only".into())
}

pub fn discover(component: Component, channel: Channel) -> Result<Option<Candidate>, String> {
    let url = format!("https://api.github.com/repos/sdbzd/{}/releases?per_page=30", component.repo());
    let json = powershell(
        "$ErrorActionPreference='Stop'; [Console]::OutputEncoding=[Text.Encoding]::UTF8; (Invoke-WebRequest -UseBasicParsing -Uri $env:HARBOR_UPDATE_URL -Headers @{'User-Agent'='Agent-Harbor-Console';'Accept'='application/vnd.github+json'} -TimeoutSec 25).Content",
        &[("HARBOR_UPDATE_URL", &url)]
    )?;
    let releases: Vec<Release> = serde_json::from_str(json.trim_start_matches('\u{feff}').trim()).map_err(|e| e.to_string())?;
    let installed = if component == Component::Console { option_env!("HARBOR_CONSOLE_BUILD_VERSION") } else { None };
    Ok(select_newer(component, releases, channel, installed))
}

pub fn stage(candidate: &Candidate) -> Result<PathBuf, String> {
    let root = super::store::settings::path().with_file_name("updates");
    let dir = root.join(candidate.component.repo()).join(&candidate.release.tag_name);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let file = dir.join(&candidate.asset.name);
    let tmp = dir.join(format!("{}.part", candidate.asset.name));
    let target = tmp.to_str().ok_or("Invalid staging path")?;
    let size = candidate.asset.size.to_string();
    let result = powershell(
        "$ErrorActionPreference='Stop'; Invoke-WebRequest -UseBasicParsing -Uri $env:HARBOR_UPDATE_URL -OutFile $env:HARBOR_UPDATE_PATH -TimeoutSec 180; if ((Get-Item -LiteralPath $env:HARBOR_UPDATE_PATH).Length -ne [long]$env:HARBOR_UPDATE_SIZE) { throw 'Size mismatch' }; if ((Get-FileHash -Algorithm SHA256 -LiteralPath $env:HARBOR_UPDATE_PATH).Hash.ToLowerInvariant() -ne $env:HARBOR_UPDATE_SHA) { throw 'SHA-256 mismatch' }",
        &[("HARBOR_UPDATE_URL", &candidate.asset.browser_download_url), ("HARBOR_UPDATE_PATH", target), ("HARBOR_UPDATE_SIZE", &size), ("HARBOR_UPDATE_SHA", &candidate.sha256)]
    );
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
        let pick = |current| select_newer(Component::Console, rows.clone(), Channel::Test, current).map(|v| v.release.tag_name);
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
    fn rejects_unverified_or_untrusted_assets() {
        let mut r = release("v1", false, "2026-01-01");
        r.assets[0].digest = None;
        assert!(select(Component::Console, vec![r], Channel::Stable).is_none());
        let mut r = release("v1", false, "2026-01-01");
        r.assets[0].browser_download_url = "https://example.org/fag-console.exe".into();
        assert!(select(Component::Console, vec![r], Channel::Stable).is_none());
    }
}


/// Spawn a short-lived installer. It waits for the specific Console process,
/// verifies the staged bytes again, and never touches configuration or databases.
#[cfg(windows)]
pub fn install_console(candidate: &Candidate, staged: &std::path::Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    if candidate.component != Component::Console { return Err("Not a Console package".into()); }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let script = r#"
$ErrorActionPreference='Stop'
$target=$env:AH_TARGET
$source=$env:AH_SOURCE
$backup=$target+'.previous'
$incoming=$target+'.incoming'
$log=$target+'.update.log'
$child=$null
$replaced=$false
try {
  $p=Get-Process -Id ([int]$env:AH_PID) -ErrorAction SilentlyContinue
  if($p -and -not $p.WaitForExit(30000)){throw 'Console did not exit; update cancelled'}
  if((Get-FileHash -LiteralPath $source -Algorithm SHA256).Hash.ToLowerInvariant() -ne $env:AH_SHA){throw 'Staged checksum mismatch'}
  if(Test-Path -LiteralPath $incoming){Remove-Item -LiteralPath $incoming -Force}
  Copy-Item -LiteralPath $source -Destination $incoming
  if((Get-FileHash -LiteralPath $incoming -Algorithm SHA256).Hash.ToLowerInvariant() -ne $env:AH_SHA){throw 'Copied checksum mismatch'}
  if(Test-Path -LiteralPath $backup){Remove-Item -LiteralPath $backup -Force}
  [IO.File]::Replace($incoming,$target,$backup)
  $replaced=$true
  $child=Start-Process -FilePath $target -WorkingDirectory (Split-Path -Parent $target) -PassThru
  if($child.WaitForExit(5000)){throw 'Updated Console exited during startup'}
  Add-Content -LiteralPath $log -Value 'Update installed; startup process alive'
} catch {
  $msg=$_.Exception.Message
  if($replaced -and (Test-Path -LiteralPath $backup)){
    try {
      if($child -and -not $child.HasExited){$child.Kill();$child.WaitForExit()}
      [IO.File]::Replace($backup,$target,$null)
      Start-Process -FilePath $target -WorkingDirectory (Split-Path -Parent $target)
      $msg+='; previous executable restored'
    } catch {$msg+='; rollback failed: '+$_.Exception.Message}
  }
  Add-Content -LiteralPath $log -Value $msg
}
"#;
    Command::new("powershell.exe")
        .creation_flags(0x08000000)
        .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", script])
        .env("AH_TARGET", exe)
        .env("AH_SOURCE", staged)
        .env("AH_SHA", &candidate.sha256)
        .env("AH_PID", std::process::id().to_string())
        .spawn().map_err(|e| e.to_string())?;
    Ok(())
}
#[cfg(not(windows))]
pub fn install_console(_: &Candidate, _: &std::path::Path) -> Result<(), String> {
    Err("Windows only".into())
}
