//! GUI receipt for the isolated Console lab only. Never enabled by default.
use egui::{Color32, Context, Event, UserData, ViewportCommand, ViewportId};
use std::{fs, io::Write, path::{Path, PathBuf}, time::{Duration, Instant}};

const INK: Color32 = Color32::from_rgb(24, 181, 91);
const BUILD: &str = match option_env!("HARBOR_PROBE_BUILD") { Some(b) => b, None => "" };

fn lower_hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn recognizes_frame([width, height]: [usize; 2], pixels: &[Color32]) -> bool {
    if width < 32 || height < 32 || width.checked_mul(height) != Some(pixels.len()) {
        return false;
    }
    let green = |p: Color32| p.g() > 130
        && p.g() > p.r().saturating_add(90) && p.g() > p.b().saturating_add(62);
    // Only inspect the small corner where the lab overlay was painted.
    let bound_x = width.min(112);
    let bound_y = height.min(112);
    (0..bound_y - 1).any(|y| (0..bound_x - 2).any(|x|
        [0, 1].into_iter().all(|dy| (0..3).all(|dx| green(pixels[(y+dy)*width+x+dx])))
    ))
}

fn write_receipt(path: &Path, nonce: &str, build: &str) -> std::io::Result<()> {
    let pid = std::process::id();
    let scratch = path.with_extension(format!("{pid}.pending"));
    let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&scratch)?;
    let result = (|| {
        writeln!(file, "harbor-frame-v1 {nonce} {pid} {build}")?;
        file.sync_all()?;
        drop(file);
        fs::hard_link(&scratch, path)
    })();
    let _ = fs::remove_file(scratch);
    result
}

pub struct Receipt {
    nonce: String,
    path: PathBuf,
    token: UserData,
    requested: Option<Instant>,
    last_request: Option<Instant>,
    matching_events: usize,
    done: bool,
}

impl Receipt {
    pub fn from_env() -> Option<Self> {
        let nonce = std::env::var("HARBOR_FRAME_LAB_NONCE").ok()?;
        if !lower_hex(&nonce, 32) || !lower_hex(BUILD, 40) {
            return None;
        }
        let root = PathBuf::from(std::env::var_os("HARBOR_FRAME_LAB_ROOT")?);
        let meta = fs::symlink_metadata(&root).ok()?;
        if !root.is_absolute() || !meta.is_dir() || meta.file_type().is_symlink() {
            return None;
        }
        Some(Self { token: UserData::new(nonce.clone()), nonce, path: root.join("frame.ready"),
            requested: None, last_request: None, matching_events: 0, done: false })
    }

    pub fn poll_render_result(&mut self, ctx: &Context) {
        if self.done || ctx.viewport_id() != ViewportId::ROOT { return; }
        let Some(started) = self.requested else { return; };
        let mut matched = self.matching_events;
        let painted = ctx.input(|input| input.events.iter().any(|event| {
            let Event::Screenshot { viewport_id, user_data, image } = event else { return false; };
            if *viewport_id != ViewportId::ROOT || *user_data != self.token { return false; }
            matched += 1;
            recognizes_frame(image.size, &image.pixels)
        }));
        self.matching_events = matched;
        if painted {
            if let Err(err) = write_receipt(&self.path, &self.nonce, BUILD) {
                eprintln!("could not publish isolated Console frame receipt: {err}");
            }
            self.done = true;
        } else if started.elapsed() >= Duration::from_secs(5) {
            eprintln!("isolated Console frame receipt timed out; matching callbacks={matched}");
            self.done = true;
        } else {
            ctx.request_repaint_after(Duration::from_millis(60));
        }
    }

    pub fn completed_console_ui(&mut self, ctx: &Context) {
        if self.done || ctx.viewport_id() != ViewportId::ROOT { return; }
        let corner = ctx.content_rect().left_top() + egui::vec2(12.0, 12.0);
        let square = egui::Rect::from_min_size(corner, egui::vec2(12.0, 12.0));
        // Paint in the highest layer on every intervening pass: egui may discard
        // the first layout pass, and a separate Tooltip layer can sort underneath panels.
        ctx.debug_painter().rect_filled(square, 0.0, INK);
        let now = Instant::now();
        self.requested.get_or_insert(now);
        if self.last_request.is_none_or(|last| now.duration_since(last) >= Duration::from_millis(350)) {
            self.last_request = Some(now);
            ctx.send_viewport_cmd(ViewportCommand::Screenshot(self.token.clone()));
        }
        ctx.request_repaint_after(Duration::from_millis(60));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_empty_wrong_color_and_unrelated_center_pixels() {
        let size = [360, 240];
        let mut pixels = vec![Color32::BLACK; size[0] * size[1]];
        assert!(!recognizes_frame(size, &pixels));
        for (x, y) in [(180, 120), (12, 12)] {
            for dy in 0..2 {
                for dx in 0..3 {
                    pixels[(y+dy)*size[0]+x+dx] = INK;
                }
            }
            assert_eq!(recognizes_frame(size, &pixels), x == 12);
        }
        assert!(!recognizes_frame(size, &[]));
    }

    #[test]
    fn marker_is_atomic_and_never_overwrites() {
        let dir = std::env::temp_dir().join(format!("harbor-app-frame-{}-{}", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("frame.ready");
        let nonce = "a".repeat(32);
        let build = "b".repeat(40);
        write_receipt(&path, &nonce, &build).unwrap();
        assert!(write_receipt(&path, &"c".repeat(32), &build).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(),
            format!("harbor-frame-v1 {nonce} {} {build}\n", std::process::id()));
        fs::remove_file(path).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
