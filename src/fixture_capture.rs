//! Opt-in Windows visual regression executable mode: fixed synthetic component frames only.
//! This module is absent from normal builds. It never constructs App, loads settings or fetches HTTP.
use egui::{Color32, ColorImage, Context, Event, Ui, UserData, ViewportCommand, ViewportId};
use image::ImageEncoder;
use std::{
    fs::{self, OpenOptions}, io::{BufWriter, Write}, path::{Path, PathBuf},
    sync::{Arc, atomic::{AtomicBool, Ordering}}, time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Case { AnalyticsWeek, AnalyticsFailures, DashboardDay, DashboardHealth, DashboardLabels, Context }
impl Case {
    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "analytics-week" => Self::AnalyticsWeek, "analytics-failures" => Self::AnalyticsFailures,
            "dashboard-day" => Self::DashboardDay, "dashboard-health" => Self::DashboardHealth,
            "dashboard-labels" => Self::DashboardLabels, "context" => Self::Context,
            _ => return None,
        })
    }
    fn name(self) -> &'static str {
        match self {
            Self::AnalyticsWeek => "analytics-week", Self::AnalyticsFailures => "analytics-failures",
            Self::DashboardDay => "dashboard-day", Self::DashboardHealth => "dashboard-health",
            Self::DashboardLabels => "dashboard-labels", Self::Context => "context",
        }
    }
    fn show(self, ui: &mut Ui) {
        match self {
            Self::AnalyticsWeek => crate::ui::analytics_page::fixture_week(ui),
            Self::AnalyticsFailures => crate::ui::analytics_page::fixture_failures(ui),
            Self::DashboardDay => crate::ui::dashboard_page::fixture_day(ui),
            Self::DashboardHealth => crate::ui::dashboard_page::fixture_health(ui),
            Self::DashboardLabels => crate::ui::dashboard_page::fixture_labels(ui),
            Self::Context => crate::ui::context_inspector::fixture_context(ui),
        }
    }
}
struct Selection { case: Case, width: f32, height: f32, dark: bool, nonce: String }
fn parse(args: &[String]) -> Option<Selection> {
    let [flag, case, width, theme, nonce] = args else { return None; };
    if flag != "--fixture-frame-export" || nonce.len() != 32 ||
        !nonce.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) { return None; }
    let (width, height) = match width.as_str() { "1600" => (1600.0, 1000.0), "900" => (900.0, 1100.0), _ => return None };
    let dark = match theme.as_str() { "light" => false, "graphite" => true, _ => return None };
    Some(Selection { case: Case::parse(case)?, width, height, dark, nonce: nonce.clone() })
}
fn plain_dir(path: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    fs::symlink_metadata(path).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink() && m.file_attributes() & 0x400 == 0)
}
fn plain_file(path: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && !m.file_type().is_symlink() && m.file_attributes() & 0x400 == 0)
}
fn output_dir(exe: &Path, selection: &Selection) -> Result<PathBuf, String> {
    if !exe.is_absolute() || !plain_file(exe) { return Err("Fixture executable must be an absolute regular non-reparse file".into()); }
    let parent = exe.parent().ok_or("Missing fixture executable parent")?;
    // Check every ancestor, not only the trailing directory. Reject junctions,
    // symlinks and other reparse points. This is not a lock against concurrent
    // same-user directory replacement.
    if !parent.ancestors().all(plain_dir) { return Err("Unsafe fixture executable directory ancestry".into()); }
    // Restrict the diagnostic to an isolated subdirectory of local TEMP.
    // A user-supplied path or a test executable beside production config is
    // not an accepted output scope.
    use std::path::{Component, Prefix};
    let local_drive = |p: &Path| matches!(p.components().next(),
        Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)));
    let temp = std::env::temp_dir();
    if !temp.is_absolute() || !local_drive(&temp) || !temp.ancestors().all(plain_dir) {
        return Err("Unsafe local TEMP ancestry".into());
    }
    let canonical_temp = temp.canonicalize().map_err(|_|"Cannot resolve local TEMP")?;
    let canonical_parent = parent.canonicalize().map_err(|_|"Cannot resolve fixture directory")?;
    if !local_drive(&canonical_parent) || canonical_parent == canonical_temp
        || !canonical_parent.starts_with(&canonical_temp) {
        return Err("Fixture executable must be isolated under local TEMP".into());
    }
    let dir = parent.join(format!(".fag-console-fixture-{}", selection.nonce));
    if !plain_dir(&dir) { return Err("Create a fresh, non-reparse fixture directory next to test executable".into()); }
    let mut entries = fs::read_dir(&dir).map_err(|e| e.to_string())?;
    if entries.next().is_some() { return Err("Fixture directory must be empty; no overwrites".into()); }
    Ok(dir)
}
#[derive(Clone, Copy)]
struct Geometry { width: f32, height: f32, content_width: f32, pixels_per_point: f32 }
impl Geometry {
    fn current(ctx: &Context, content_width: f32) -> Self {
        let rect = ctx.viewport_rect();
        Self { width: rect.width(), height: rect.height(), content_width, pixels_per_point: ctx.pixels_per_point() }
    }
    fn correct(self, s: &Selection) -> bool {
        (self.width - s.width).abs() <= 2.0 && (self.height - s.height).abs() <= 2.0
            && self.content_width.is_finite() && self.content_width > 0.0 && self.content_width <= self.width + 2.0
            && self.pixels_per_point.is_finite() && (0.5..=4.0).contains(&self.pixels_per_point)
    }
}
fn valid_frame(image: &ColorImage, g: Geometry) -> bool {
    let [w,h] = image.size;
    if !(100..=4096).contains(&w) || !(80..=4096).contains(&h) ||
        w.checked_mul(h) != Some(image.pixels.len()) ||
        (w as f32 - g.width*g.pixels_per_point).abs() > 3.0 ||
        (h as f32 - g.height*g.pixels_per_point).abs() > 3.0 { return false; }
    let first = image.pixels[(h/16)*w+w/16];
    (1..16).any(|y| (1..16).any(|x| image.pixels[(y*h/16)*w+x*w/16] != first))
}
fn write_frame(dir: &Path, s: &Selection, g: Geometry, image: &ColorImage) -> Result<(),String> {
    // Only the fixed owned output names, no arbitrary destination, no overwrites.
    // Re-check executable ancestry, output identity and emptiness immediately
    // before writing. create_new still refuses any existing output leaf.
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    if output_dir(&exe, s)?.as_path() != dir || !g.correct(s) || !valid_frame(image,g) {
        return Err("Invalid or unsafe fixture frame".into());
    }
    let [w,h] = image.size;
    let png = OpenOptions::new().write(true).create_new(true).open(dir.join("frame.png")).map_err(|e|e.to_string())?;
    let mut writer = BufWriter::new(png);
    let rgba: Vec<u8> = image.pixels.iter().flat_map(|pixel: &Color32| pixel.to_srgba_unmultiplied()).collect();
    image::codecs::png::PngEncoder::new(&mut writer)
        .write_image(&rgba,w as u32,h as u32,image::ExtendedColorType::Rgba8).map_err(|e|e.to_string())?;
    writer.flush().map_err(|e|e.to_string())?;
    writer.get_ref().sync_all().map_err(|e|e.to_string())?;
    let mut meta=OpenOptions::new().write(true).create_new(true).open(dir.join("frame.json")).map_err(|e|e.to_string())?;
    let record=serde_json::json!({
        "synthetic_only":true, "scope":"actual_component_frame_not_full_application",
        "renderer":"glow", "case":s.case.name(), "theme":if s.dark {"graphite"} else {"light"},
        "requested_width_points":s.width, "requested_height_points":s.height,
        "actual_width_points":g.width, "actual_height_points":g.height, "content_width_points":g.content_width, "pixels_per_point":g.pixels_per_point,
        "pixel_width":w, "pixel_height":h, "nonblank":true,
        "nonce":s.nonce, "pid":std::process::id(),
        "build_version":env!("HARBOR_CONSOLE_BUILD_VERSION"),
        "build_sha":env!("HARBOR_CONSOLE_BUILD_SHA"),
    });
    serde_json::to_writer_pretty(&mut meta,&record).map_err(|e|e.to_string())?;
    meta.write_all(b"\n").map_err(|e|e.to_string())?;
    meta.sync_all().map_err(|e|e.to_string())?;
    Ok(())
}

struct FixtureApp {
    selection: Selection, dir: PathBuf, token: UserData, started: Instant,
    requests: u8, last_request: Option<Instant>, requested_geometry: Option<Geometry>,
    success: Arc<AtomicBool>, done: bool,
}
impl FixtureApp {
    fn close(&mut self,ctx:&Context) {
        self.done=true;
        ctx.send_viewport_cmd(ViewportCommand::Close);
    }
}
impl eframe::App for FixtureApp {
    fn logic(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        if self.done || ctx.viewport_id() != ViewportId::ROOT {return;}
        if self.started.elapsed() >= Duration::from_secs(15) {
            eprintln!("Fixture frame timeout or viewport unavailable");
            self.close(ctx);
            return;
        }
        let Some(g)=self.requested_geometry else{return;};
        let captured=ctx.input(|input| input.events.iter().find_map(|event| match event {
            Event::Screenshot {viewport_id,user_data,image}
                if *viewport_id==ViewportId::ROOT && *user_data==self.token => Some(image.clone()),
            _=>None,
        }));
        if let Some(image)=captured {
            if !g.correct(&self.selection) || !valid_frame(&image,g) {return;}
            match write_frame(&self.dir,&self.selection,g,&image) {
                Ok(())=>{self.success.store(true,Ordering::Release);}
                Err(e)=>eprintln!("Fixture frame export failed: {e}"),
            }
            self.close(ctx);
        }
    }
    fn ui(&mut self, ui:&mut Ui, _frame:&mut eframe::Frame) {
        let ctx=ui.ctx().clone();
        if self.done || ctx.viewport_id()!=ViewportId::ROOT {return;}
        ui.label("SYNTHETIC VISUAL FIXTURE — actual component frame, no user data");
        ui.add_space(6.0);
        let mut content_width = f32::NAN;
        crate::theme::graphite::scope(ui, |ui| {
            content_width = ui.available_width();
            self.selection.case.show(ui);
        });
        let g=Geometry::current(&ctx, content_width);
        // Let the native viewport settle, then up to four app-owned frame callbacks; never fake a size.
        if g.correct(&self.selection) && self.requests<4 && self.started.elapsed()>=Duration::from_millis(600)
            && self.last_request.is_none_or(|t|t.elapsed()>=Duration::from_millis(600)) {
            self.requests+=1;
            self.last_request=Some(Instant::now());
            self.requested_geometry=Some(g);
            ctx.send_viewport_cmd(ViewportCommand::Screenshot(self.token.clone()));
        }
        ctx.request_repaint_after(Duration::from_millis(100));
    }
}
// Runtime identity is a structured receipt, not a raw optimized PE substring.
fn is_build_identity_request(args: &[String]) -> bool {
    args.len() == 1 && args[0] == "--fixture-build-identity"
}
fn build_identity() -> serde_json::Value {
    serde_json::json!({
        "schema": "harbor-console-fixture-build-v1",
        "synthetic_only": true,
        "build_version": env!("HARBOR_CONSOLE_BUILD_VERSION"),
        "build_sha": env!("HARBOR_CONSOLE_BUILD_SHA"),
        "fixture_command": "--fixture-frame-export",
    })
}
pub(crate) fn run() -> Result<(),eframe::Error> {
    let args:Vec<String>=std::env::args().skip(1).collect();
    // The exact metadata-only command never initializes a viewport, resolves
    // a fixture/output path, loads settings or constructs the normal App.
    if is_build_identity_request(&args) {
        let stdout = std::io::stdout();
        let mut writer = stdout.lock();
        if serde_json::to_writer(&mut writer, &build_identity()).is_err()
            || writer.write_all(b"\n").is_err() || writer.flush().is_err()
        {
            std::process::exit(2);
        }
        return Ok(());
    }
    let Some(selection)=parse(&args) else {eprintln!("Invalid fixed fixture arguments");std::process::exit(2)};
    let dir=match std::env::current_exe().map_err(|e|e.to_string()).and_then(|exe|output_dir(&exe,&selection)) {
        Ok(d)=>d,Err(e)=>{eprintln!("{e}");std::process::exit(2)}
    };
    let success=Arc::new(AtomicBool::new(false));
    let receipt=success.clone();
    let options=eframe::NativeOptions {
        viewport:egui::ViewportBuilder::default()
            .with_title(format!("Harbor Synthetic Fixture — {}",selection.case.name()))
            .with_inner_size([selection.width,selection.height])
            .with_resizable(false),
        persist_window: false,
        ..Default::default()
    };
    eframe::run_native("fag-console-synthetic-fixture",options,Box::new(move |cc|{
        crate::theme::install_fonts(&cc.egui_ctx);
        crate::theme::apply_light(&cc.egui_ctx);
        crate::theme::set_graphite(&cc.egui_ctx,selection.dark);
        crate::kernel::i18n::set_lang(crate::kernel::i18n::Lang::Zh);
        let token=UserData::new(selection.nonce.clone());
        Ok(Box::new(FixtureApp{selection,dir,token,started:Instant::now(),requests:0,
            last_request:None,requested_geometry:None,success:receipt,done:false}))
    }))?;
    if !success.load(Ordering::Acquire) {std::process::exit(2);}
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn args(case:&str,width:&str,theme:&str,nonce:&str)->Vec<String> {
        ["--fixture-frame-export",case,width,theme,nonce].into_iter().map(str::to_owned).collect()
    }
    #[test]
    fn fixture_identity_request_is_exact_and_compile_time_only() {
        let command = "--fixture-build-identity".to_owned();
        assert!(is_build_identity_request(&[command.clone()]));
        assert!(!is_build_identity_request(&[]));
        assert!(!is_build_identity_request(&[command.clone(), "extra".into()]));
        assert!(!is_build_identity_request(&["--FIXTURE-BUILD-IDENTITY".into()]));
        assert!(parse(&[command]).is_none());
        assert_eq!(build_identity(), serde_json::json!({
            "schema": "harbor-console-fixture-build-v1",
            "synthetic_only": true,
            "build_version": env!("HARBOR_CONSOLE_BUILD_VERSION"),
            "build_sha": env!("HARBOR_CONSOLE_BUILD_SHA"),
            "fixture_command": "--fixture-frame-export",
        }));
    }
    #[test]
    fn fixed_fixture_arguments_are_strict() {
        let n="0123456789abcdef0123456789abcdef";
        for case in ["analytics-week","analytics-failures","dashboard-day","dashboard-health","dashboard-labels","context"] {
            for width in ["1600","900"] { for theme in ["light","graphite"] { assert!(parse(&args(case,width,theme,n)).is_some()); } }
        }
        for bad in ["keys","http://127.0.0.1:9000","../anything"] {assert!(parse(&args(bad,"900","light",n)).is_none());}
        assert!(parse(&args("context","901","light",n)).is_none());
        assert!(parse(&args("context","900","dark",n)).is_none());
        assert!(parse(&args("context","900","light","../../output")).is_none());
        let mut extra=args("context","900","light",n);extra.push("another".into()); assert!(parse(&extra).is_none());
    }
    #[test]
    fn output_path_accepts_only_fresh_adjacent_directory() {
        let n="0123456789abcdef0123456789abcdef";
        let s=parse(&args("context","900","light",n)).unwrap();
        let root=std::env::temp_dir().join(format!("harbor-fixture-path-{}-{}",std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        fs::create_dir(&root).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup { fn drop(&mut self) { let _=fs::remove_dir_all(&self.0); } }
        let _cleanup=Cleanup(root.clone());
        // Some managed runner TEMP locations are redirected: never relax
        // the guard to accommodate them, and don't manufacture a pass.
        let root=root.canonicalize().unwrap();
        let exe=root.join("fixture.exe");
        fs::write(&exe,b"synthetic regular file").unwrap();
        let dir=root.join(format!(".fag-console-fixture-{n}"));
        assert!(output_dir(Path::new("relative.exe"),&s).is_err());
        assert!(output_dir(&exe,&s).is_err());
        fs::create_dir(&dir).unwrap();
        assert_eq!(output_dir(&exe,&s).unwrap(),dir);
        fs::write(dir.join("frame.png"),b"existing").unwrap();
        assert!(output_dir(&exe,&s).is_err());
        assert_eq!(fs::read(dir.join("frame.png")).unwrap(),b"existing");
        fs::remove_file(&exe).unwrap();
        assert!(output_dir(&exe,&s).is_err());
    }
    #[test]
    fn frame_oracle_rejects_blank_or_wrong_geometry() {
        let g=Geometry {width:100.0,height:100.0,content_width:98.0,pixels_per_point:1.0};
        let mut image=ColorImage::new([100,100],vec![Color32::WHITE;10_000]);
        assert!(!valid_frame(&image,g));
        image.pixels[50*100+50]=Color32::BLACK;
        assert!(valid_frame(&image,g));
        assert!(!valid_frame(&image,Geometry{width:110.0,..g}));
    }
}
