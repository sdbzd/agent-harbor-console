//! Child-side startup receipt. Only the isolated Draft #36 fixture can write an image.
use std::{path::PathBuf, time::{Duration, Instant}};
use egui::{Color32, Context, Event, UserData, ViewportCommand, ViewportId};

const TAG: &str = env!("HARBOR_CONSOLE_BUILD_VERSION");
const NONCE_ENV: &str = "HARBOR_CONSOLE_UPDATE_NONCE";
const MAX_ATTEMPTS: u8 = 4;

pub struct PaintReceipt {
    exe: PathBuf,
    nonce: String,
    token: UserData,
    started: Instant,
    last: Option<Instant>,
    requests: u8,
    done: bool,
}

// This export exists only in the isolated Windows visual-check build.
pub(crate) fn fixture_image_enabled() -> bool {
    option_env!("GITHUB_REPOSITORY") == Some("sdbzd/agent-harbor-console")
        && option_env!("GITHUB_REF") == Some("refs/pull/36/merge")
        && std::env::var("HARBOR_VISUAL_FIXTURE_CAPTURE").as_deref() == Ok("1")
        && std::env::var("HARBOR_ADMIN_TOKEN").as_deref() == Ok("fixture-only-not-a-harbor-provider-key")
        && std::env::var("HARBOR_CONSOLE_URL").ok().and_then(|s| {
            s.strip_prefix("http://127.0.0.1:")?.parse::<u16>().ok()
        }).is_some_and(|port| port > 1024)
}

fn write_fixture_image(marker_dir: &std::path::Path, image: &egui::ColorImage) -> std::io::Result<()> {
    use std::io::{BufWriter, Write};
    let [w, h] = image.size;
    if w > 4096 || h > 4096 || w.checked_mul(h) != Some(image.pixels.len()) {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    let file = std::fs::OpenOptions::new().write(true).create_new(true)
        .open(marker_dir.join("frame.ppm"))?;
    let mut out = BufWriter::new(file);
    write!(out, "P6\n{w} {h}\n255\n")?;
    for p in &image.pixels {
        out.write_all(&[p.r(), p.g(), p.b()])?;
    }
    out.flush()
}

fn nonblank([w, h]: [usize; 2], pixels: &[Color32]) -> bool {
    if w < 100 || h < 80 || w.checked_mul(h) != Some(pixels.len()) { return false; }
    let first = pixels[(h / 16) * w + w / 16];
    (1..16).any(|y| (1..16).any(|x| pixels[(y * h / 16) * w + x * w / 16] != first))
}

impl PaintReceipt {
    pub fn from_env() -> Option<Self> {
        let nonce = std::env::var(NONCE_ENV).ok()?;
        let exe = std::env::current_exe().ok()?;
        let marker = crate::ready_marker::path_for(&exe, &nonce).ok()?;
        let meta = std::fs::symlink_metadata(marker.parent()?).ok()?;
        if !meta.is_dir() || meta.file_type().is_symlink() || marker.exists() { return None; }
        #[cfg(windows)] {
            use std::os::windows::fs::MetadataExt;
            if meta.file_attributes() & 0x400 != 0 { return None; }
        }
        Some(Self { exe, token: UserData::new(nonce.clone()), nonce,
            started: Instant::now(), last: None, requests: 0, done: false })
    }

    pub fn finished_root_ui(&mut self, ctx: &Context) {
        if self.done || ctx.viewport_id() != ViewportId::ROOT { return; }
        if self.started.elapsed() >= Duration::from_secs(9) {
            self.done = true;
            return;
        }
        // Let synthetic gateway snapshots arrive before this diagnostic reads pixels.
        if fixture_image_enabled() && self.started.elapsed() < Duration::from_millis(4000) {
            ctx.request_repaint_after(Duration::from_millis(120));
            return;
        }
        if self.requests < MAX_ATTEMPTS && self.last.is_none_or(|x| x.elapsed() >= Duration::from_millis(600)) {
            self.last = Some(Instant::now());
            self.requests += 1;
            ctx.send_viewport_cmd(ViewportCommand::Screenshot(self.token.clone()));
        }
        ctx.request_repaint_after(Duration::from_millis(100));
    }

    pub fn process_render_event(&mut self, ctx: &Context) {
        if self.done || self.requests == 0 || ctx.viewport_id() != ViewportId::ROOT { return; }
        if self.started.elapsed() >= Duration::from_secs(9) {
            self.done = true;
            return;
        }
        let snapshot = ctx.input(|input| input.events.iter().find_map(|event| match event {
            Event::Screenshot { viewport_id, user_data, image }
                if *viewport_id == ViewportId::ROOT && *user_data == self.token
                    && nonblank(image.size, &image.pixels) => Some(image.clone()),
            _ => None
        }));
        if let Some(image) = snapshot {
            if fixture_image_enabled() {
                let exported = crate::ready_marker::path_for(&self.exe, &self.nonce).ok()
                    .and_then(|p| p.parent().map(|p| write_fixture_image(p, &image)));
                if !matches!(exported, Some(Ok(()))) { return; }
            }
            self.done = true;
            if let Err(err) = crate::ready_marker::write_after_render(&self.exe, &self.nonce, std::process::id(), TAG) {
                eprintln!("Could not write Console startup receipt: {err}");
            }
        }
    }
}

#[cfg(test)]
#[test]
fn render_confirmation_rejects_blank_or_invalid_frame() {
    let mut p = vec![Color32::BLACK; 200 * 100];
    assert!(!nonblank([200,100], &p));
    assert!(!nonblank([200,101], &p));
    p[50*200+100]=Color32::WHITE;
    assert!(nonblank([200,100], &p));
    assert!(!nonblank([20,20], &p));
}
