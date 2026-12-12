//! Diagnostic example only. Run in an interactive Windows desktop:
//! cargo run --locked --example root_frame_receipt -- 750
//! No Harbor settings, network, or persistent screenshot output.
use eframe::egui::{self, Color32, Event, UserData, ViewportCommand, ViewportId};
use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
use std::time::{Duration, Instant};

const SWATCH: Color32 = Color32::from_rgb(28, 184, 73);

struct Probe {
    started: Instant,
    delay: Duration,
    requested: bool,
    receipt: Arc<AtomicBool>,
    token: UserData,
}

impl eframe::App for Probe {
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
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
            self.receipt.store(true, Ordering::Release);
            ctx.send_viewport_cmd(ViewportCommand::Close);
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

fn main() {
    let delay_ms = std::env::args().nth(1).and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0).min(5_000);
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
            token: UserData::new("root-paint-probe-v1"),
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
