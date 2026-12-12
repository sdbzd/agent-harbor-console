//! Diagnostic example only. Run in an interactive Windows desktop:
//! cargo run --locked --example root_frame_receipt -- 750
//! No Harbor settings, network, or persistent screenshot output.
use eframe::egui::{self, Color32, Event, UserData, ViewportCommand, ViewportId};
use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
use std::time::{Duration, Instant};
use std::{fs, io::{self, Write}, path::Path};

const SWATCH: Color32 = Color32::from_rgb(28, 184, 73);

struct Probe {
    started: Instant,
    delay: Duration,
    requested: bool,
    receipt: Arc<AtomicBool>,
    token: UserData,
    proof: Option<(String, String)>,
    proven_at: Option<Instant>,
}

impl eframe::App for Probe {
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        if let Some(at) = self.proven_at {
            if at.elapsed() >= Duration::from_secs(2) {
                ctx.send_viewport_cmd(ViewportCommand::Close);
            } else {
                ctx.request_repaint_after(Duration::from_millis(60));
            }
            return;
        }
        let painted = ctx.input(|input| {
            input.events.iter().any(|event| {
                let Event::Screenshot { viewport_id, user_data, image } = event else {
                    return false;
                };
                if *viewport_id != ViewportId::ROOT || *user_data != self.token || !self.requested {
                    return false;
                }
                let [width, height] = image.size;
                if width < 8 || height < 8 { return false; }
                let i = (height / 2) * width + width / 2;
                let Some(px) = image.pixels.get(i) else { return false; };
                px.g() > 130 && px.g() > px.r().saturating_add(60)
                    && px.g() > px.b().saturating_add(50)
            })
        });
        if painted {
            if let Some((path, nonce)) = &self.proof {
                if let Err(err) = emit_proof(Path::new(path), nonce, option_env!("HARBOR_PROBE_BUILD").unwrap_or("")) {
                    eprintln!("could not publish frame receipt: {err}");
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                    return;
                }
                self.proven_at = Some(Instant::now());
                ctx.request_repaint_after(Duration::from_millis(60));
            } else {
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            self.receipt.store(true, Ordering::Release);
        } else if self.started.elapsed() > Duration::from_secs(10) {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        } else {
            ctx.request_repaint_after(Duration::from_millis(60));
        }
    }
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        ui.painter().rect_filled(ui.max_rect(), 0.0, SWATCH);
        if !self.requested && self.started.elapsed() >= self.delay {
            self.requested = true;
            ui.ctx().send_viewport_cmd(ViewportCommand::Screenshot(self.token.clone()));
            ui.ctx().request_repaint();
        }
    }
}

// Isolated probe: publish a complete record only after actual pixel readback.
fn hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn emit_proof(path: &Path, nonce: &str, build: &str) -> io::Result<()> {
    if !path.is_absolute() || path.extension().and_then(|v| v.to_str()) != Some("ready")
        || !hex(nonce, 32) || !hex(build, 40)
    {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid receipt identity"));
    }
    let pid = std::process::id();
    let staging = path.with_extension(format!("{pid}.pending"));
    let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&staging)?;
    let published = (|| {
        writeln!(file, "harbor-frame-v1 {nonce} {pid} {build}")?;
        file.sync_all()?;
        drop(file);
        fs::hard_link(&staging, path)
    })();
    let _ = fs::remove_file(&staging);
    published
}

#[cfg(test)]
#[test]
fn receipt_never_overwrites_or_publishes_invalid_identity() {
    let dir = std::env::temp_dir().join(format!("harbor-probe-receipt-{}-{}", std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    fs::create_dir(&dir).unwrap();
    let p = dir.join("fixture.ready");
    let nonce = "a".repeat(32);
    let build = "b".repeat(40);
    assert!(emit_proof(&p, "bad", &build).is_err());
    assert!(!p.exists());
    emit_proof(&p, &nonce, &build).unwrap();
    let expected = format!("harbor-frame-v1 {nonce} {} {build}\n", std::process::id());
    assert_eq!(fs::read_to_string(&p).unwrap(), expected);
    assert!(emit_proof(&p, &"c".repeat(32), &build).is_err());
    assert_eq!(fs::read_to_string(&p).unwrap(), expected);
    fs::remove_file(&p).unwrap();
    fs::remove_dir(&dir).unwrap();
}

fn main() {
    let delay_ms = std::env::args().nth(1).and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0).min(5_000);
    let args = std::env::args().skip(2).collect::<Vec<_>>();
    let proof = match args.as_slice() {
        [] => None,
        [path, nonce] => Some((path.clone(), nonce.clone())),
        _ => {
            eprintln!("expected receipt path and nonce");
            std::process::exit(3);
        }
    };
    let receipt = Arc::new(AtomicBool::new(false));
    let sink = receipt.clone();
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([360.0, 220.0]),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    let outcome = eframe::run_native("Harbor isolated frame check", opts, Box::new(move |_| {
        Ok(Box::new(Probe {
            started: Instant::now(), delay: Duration::from_millis(delay_ms),
            requested: false, receipt: sink,
            token: UserData::new("root-paint-probe-v1"), proof, proven_at: None,
        }))
    }));
    if let Err(err) = outcome {
        eprintln!("frame backend did not start: {err}");
        std::process::exit(2);
    }
    if !receipt.load(Ordering::Acquire) {
        eprintln!("no matching root viewport swatch readback");
        std::process::exit(1);
    }
    println!("verified root viewport frame, matching token and intended pixels");
}
