//! Synthetic-only Windows native Glow frame capture. Source base Test61.
//! Production quota renderer, strict parsed synthetic policy, no network dispatch.
//! Reuses F58 11c5171f259e857acbbde733723981cb0dc5b125 geometry/capture protocol.
//! Never constructs normal App or accesses project/user config.
use egui::{Color32, ColorImage, Context, Event, Ui, UserData, ViewportCommand, ViewportId};
use image::ImageEncoder;
use std::{
    fs::{self, OpenOptions}, io::{BufWriter, Write}, path::{Path, PathBuf},
    sync::{Arc, atomic::{AtomicBool, Ordering}}, time::{Duration, Instant},
};
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum Case { Editable, Zero, ReadOnly }
impl Case {
    fn parse(s:&str)->Option<Self> {Some(match s {
        "quota-editable"=>Self::Editable,"quota-zero"=>Self::Zero,"quota-readonly"=>Self::ReadOnly,_=>return None
    })}
    fn name(self)->&'static str {match self {Self::Editable=>"quota-editable",Self::Zero=>"quota-zero",Self::ReadOnly=>"quota-readonly"}}
}
fn render_quota(ui:&mut Ui,selection:&Selection,keys:&mut crate::ui::keys_page::KeysUi,mounted:&mut bool)->bool {
    use crate::gateway::{Snapshot,ProviderView,KeyView};
    let provider="fixture-quota-channel";
    let id="key-0123456789abcdef";
    let snap=Snapshot{ok:true,version:"synthetic-fixture".into(),providers:vec![
        ProviderView{name:provider.into(),status:"healthy".into(),computed_status:"healthy".into(),
            keys_reported:true,total_keys:1,total_keys_reported:Some(1),available_keys:1,available_keys_reported:Some(1),
            keys:vec![KeyView{key_id:id.into(),masked:"••••FIXTURE".into(),status:"available".into(),
                rpm_used:(selection.case!=Case::ReadOnly).then_some(12),rpm_limit:Some(37),
                tpm_used:(selection.case!=Case::ReadOnly).then_some(2345),tpm_limit:Some(20000),
                rpd_used:(selection.case!=Case::ReadOnly).then_some(237),rpd_limit:Some(1000),..Default::default()}],..Default::default()}
    ],..Default::default()};
    // No receivers execute commands and input hook removes all input events.
    // Viewport geometry and the actual production workspace are preserved.
    keys.io=crate::config_io::ConfigIo::new("fixture-only-local-config");
    let (cmd,_cmd_rx)=std::sync::mpsc::channel();
    let (act,_act_rx)=std::sync::mpsc::channel();
    let (export,_export_rx)=std::sync::mpsc::channel();
    let (copy,_copy_rx)=std::sync::mpsc::channel();
    let (detail,_detail_rx)=std::sync::mpsc::channel();
    let (picker,_picker_rx)=std::sync::mpsc::channel();
    crate::ui::keys_page::show(ui,&snap,"http://127.0.0.1:1",true,&cmd,&act,&export,&copy,&detail,&picker,keys);
    let Some(target)=keys.quota_target_for(&snap,provider,id) else {return false;};
    if !*mounted {
        if !keys.quota.mount_synthetic_fixture(target.clone(),selection.case.name()) {return false;}
        *mounted=true;
    }
    keys.quota.synchronize(Some(&target));
    keys.quota.show_modal(ui.ctx(),&cmd);
    // No fake frame if modal silently closed or worker started.
    keys.quota.target()==Some(&target) && !keys.quota.busy()
}
struct Selection { case: Case, width: f32, height: f32, dark: bool, nonce: String }
fn parse(args: &[String]) -> Option<Selection> {
    let [flag, case, width, theme, nonce] = args else { return None; };
    if flag != "--fixture-frame-export" || nonce.len() != 32 ||
        !nonce.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) { return None; }
    let (width, height) = match width.as_str() { "1600" => (1600.0, 1000.0), "900x560" => (900.0, 560.0), _ => return None };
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
    fn record(self) -> serde_json::Value {
        serde_json::json!({"width_points":self.width, "height_points":self.height,
            "content_width_points":self.content_width, "pixels_per_point":self.pixels_per_point})
    }
}

// Inspect only the window owned by this synthetic fixture. Never enumerate
// other windows or read the desktop. Winit reports physical size directly.
#[derive(Clone, Copy)]
struct NativeFrame {
    inner_pixels: [u32; 2],
    monitor_pixels: Option<[u32; 2]>,
    native_ppp: f32,
}
impl NativeFrame {
    fn current(frame: &eframe::Frame) -> Option<Self> {
        let window = frame.winit_window()?;
        let inner = window.inner_size();
        let monitor_pixels = window.current_monitor().map(|monitor| {
            let size = monitor.size();
            [size.width, size.height]
        });
        Some(Self { inner_pixels:[inner.width,inner.height],
            monitor_pixels, native_ppp:window.scale_factor() as f32 })
    }
    fn record(self) -> serde_json::Value {
        serde_json::json!({"inner_pixels":self.inner_pixels, "monitor_pixels":self.monitor_pixels,
            "native_pixels_per_point":self.native_ppp})
    }
}
#[derive(Clone, Copy)]
struct Observation {
    geometry: Geometry, native: Option<NativeFrame>,
    egui_native_ppp: Option<f32>, visible: Option<bool>, focused:Option<bool>,
}
impl Observation {
    fn current(ctx:&Context,frame:&eframe::Frame,content_width:f32) -> Self {
        Self { geometry:Geometry::current(ctx,content_width), native:NativeFrame::current(frame),
            egui_native_ppp:ctx.native_pixels_per_point(), visible:ctx.input(|i| i.viewport().visible()),focused:ctx.input(|i|i.viewport().focused) }
    }
    fn record(self) -> serde_json::Value {
        serde_json::json!({"viewport":self.geometry.record(), "native":self.native.map(NativeFrame::record),
            "egui_native_pixels_per_point":self.egui_native_ppp, "visible":self.visible,"focused":self.focused})
    }
}

// Initial Windows viewport sizes can be monitor-clamped. Fit the *same*
// requested logical geometry into the current monitor with a conservative
// 96 physical pixel allowance for borders/taskbar. Only this fixture's egui
// scale changes. Never change OS display settings or request an oversized
// window. If the monitor cannot fit at least 0.5 px/point, fail closed.
const MONITOR_MARGIN_PIXELS: u32 = 96;
fn fit_ppp(s:&Selection,monitor:[u32;2]) -> Option<f32> {
    let width = monitor[0].checked_sub(MONITOR_MARGIN_PIXELS)? as f32;
    let height = monitor[1].checked_sub(MONITOR_MARGIN_PIXELS)? as f32;
    let max = (width/s.width).min(height/s.height).min(1.0);
    let ppp = (max*20.0).floor()/20.0;
    (ppp.is_finite() && (0.5..=1.0).contains(&ppp)).then_some(ppp)
}
fn close_scale(a:f32,b:f32) -> bool { (a-b).abs() <= 0.001 }
#[derive(Clone, Copy)]
struct FitPlan { monitor_pixels:[u32;2], native_ppp:f32, target_ppp:f32 }
impl FitPlan {
    fn choose(s:&Selection, native:NativeFrame) -> Option<Self> {
        let monitor_pixels=native.monitor_pixels?;
        let target_ppp=fit_ppp(s,monitor_pixels)?;
        if !native.native_ppp.is_finite() || native.native_ppp <= 0.0 {return None;}
        Some(Self{monitor_pixels,native_ppp:native.native_ppp,target_ppp})
    }
    fn native_matches(self, o:Observation) -> bool {
        o.native.is_some_and(|n| n.monitor_pixels==Some(self.monitor_pixels)
            && close_scale(n.native_ppp,self.native_ppp))
            && o.egui_native_ppp.is_some_and(|n| close_scale(n,self.native_ppp))
    }
    fn scale_ready(self,o:Observation) -> bool {
        self.native_matches(o) && close_scale(o.geometry.pixels_per_point,self.target_ppp)
    }
    fn geometry_ready(self,s:&Selection,o:Observation) -> bool {
        self.scale_ready(o) && o.visible!=Some(false) && o.focused==Some(false) && o.geometry.correct(s)
            && o.native.is_some_and(|n| {
                let width=n.inner_pixels[0] as f32;
                let height=n.inner_pixels[1] as f32;
                (width-s.width*self.target_ppp).abs()<=3.0 && (height-s.height*self.target_ppp).abs()<=3.0
                    && (width-o.geometry.width*o.geometry.pixels_per_point).abs()<=3.0
                    && (height-o.geometry.height*o.geometry.pixels_per_point).abs()<=3.0
            })
    }
    fn record(self) -> serde_json::Value {
        serde_json::json!({"monitor_pixels":self.monitor_pixels,"native_pixels_per_point":self.native_ppp,
            "target_pixels_per_point":self.target_ppp})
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
fn write_frame(dir: &Path, s: &Selection, observation:Observation, image: &ColorImage) -> Result<(),String> {
    let g=observation.geometry;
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
        "production_base":"4586e977c86f1fe5755609cc219e9e27c213024c", "renderer":"glow", "case":s.case.name(), "theme":if s.dark {"graphite"} else {"light"},
        "requested_width_points":s.width, "requested_height_points":s.height,
        "actual_width_points":g.width, "actual_height_points":g.height, "content_width_points":g.content_width, "pixels_per_point":g.pixels_per_point,
        "pixel_width":w, "pixel_height":h, "nonblank":true,
        "native_observation":observation.record(),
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
    first: Option<Observation>, latest: Option<Observation>, last_layout: Option<Geometry>,
    plan: Option<FitPlan>, resize_sent: Option<Instant>, stable_frames: u8,
    request: Option<Observation>, callbacks: u8, callback_pixels: Option<[usize;2]>,
    success: Arc<AtomicBool>, done: bool,
    keys:crate::ui::keys_page::KeysUi, mounted:bool,
}
impl FixtureApp {
    fn observe(&mut self,o:Observation) {
        if self.first.is_none() {self.first=Some(o);}
        self.latest=Some(o);
    }
    // Exactly one bounded, content-free final receipt on stderr, including
    // failures that occur before the screenshot command is even submitted.
    // No extra files are created on timeout; identity stdout stays unchanged.
    fn receipt(&self,status:&str) {
        let record=serde_json::json!({
            "schema":"harbor-console-fixture-frame-receipt-v1", "synthetic_only":true,
            "status":status, "case":self.selection.case.name(), "theme":if self.selection.dark {"graphite"} else {"light"},
            "nonce":self.selection.nonce, "pid":std::process::id(),
            "build_version":env!("HARBOR_CONSOLE_BUILD_VERSION"), "build_sha":env!("HARBOR_CONSOLE_BUILD_SHA"),
            "elapsed_ms":self.started.elapsed().as_millis() as u64,
            "requested_points":[self.selection.width,self.selection.height],
            "first_observation":self.first.map(Observation::record),
            "last_observation":self.latest.map(Observation::record),
            "last_layout":self.last_layout.map(Geometry::record),
            "fit_plan":self.plan.map(FitPlan::record),
            "resize_requests":u8::from(self.resize_sent.is_some()),
            "stable_frames":self.stable_frames,
            "screenshot_requests":u8::from(self.request.is_some()),
            "screenshot_request_geometry":self.request.map(Observation::record),
            "matching_callbacks":self.callbacks, "callback_pixels":self.callback_pixels,
        });
        let stderr=std::io::stderr();
        let mut writer=stderr.lock();
        if serde_json::to_writer(&mut writer,&record).is_ok() {
            let _=writer.write_all(b"\n");
            let _=writer.flush();
        }
    }
    fn finish(&mut self,ctx:&Context,status:&str) {
        if self.done {return;}
        self.done=true;
        self.receipt(status);
        ctx.send_viewport_cmd(ViewportCommand::Close);
    }
    fn timeout_status(&self)->&'static str {
        if self.plan.is_none() {"monitor-or-native-scale-unavailable"}
        else if self.resize_sent.is_none() {"fixture-scale-not-settled"}
        else if self.request.is_none() {"viewport-geometry-not-settled"}
        else {"screenshot-callback-missing"}
    }
}
impl Drop for FixtureApp {
    fn drop(&mut self) {
        if !self.done {self.receipt("window-closed-or-integration-aborted");}
    }
}
// No interactive input is accepted in this executable. Preserve native
// screenshot callbacks (and their matching-count oracle) and viewport metadata.
fn suppress_fixture_input(raw: &mut egui::RawInput) {
    raw.events.retain(|event| matches!(event, Event::Screenshot { .. }));
    raw.modifiers = egui::Modifiers::NONE;
    raw.hovered_files.clear();
    raw.dropped_files.clear();
}

// The Key renderer constructs ConfigIo::default; force its process-local
// environment and working directory to the validated fresh fixture directory
// before constructing that case. No actual config files are opened.
fn key_fixture_isolated(dir: &Path) -> bool {
    let expected=dir.canonicalize().ok();
    let configured=std::env::var_os("FAG_GATEWAY_DIR").map(PathBuf::from)
        .filter(|p|p.is_absolute() && p.ancestors().all(plain_dir))
        .and_then(|p|p.canonicalize().ok());
    let cwd=std::env::current_dir().ok().filter(|p|p.is_absolute() && p.ancestors().all(plain_dir))
        .and_then(|p|p.canonicalize().ok());
    let isolated_env=["APPDATA","LOCALAPPDATA","USERPROFILE"].into_iter().all(|name|
        std::env::var_os(name).map(PathBuf::from)
            .filter(|p|p.is_absolute() && p.ancestors().all(plain_dir))
            .and_then(|p|p.canonicalize().ok())==expected);
    expected.is_some() && configured==expected && cwd==expected && isolated_env
        && std::env::var_os("HARBOR_ADMIN_TOKEN").is_none()
        && std::env::var_os("HARBOR_INFERENCE_TOKEN").is_none()
}

impl eframe::App for FixtureApp {
    fn clear_color(&self, _visuals:&egui::Visuals)->[f32;4] {
        [0.988,0.988,0.988,1.0] // match production App::clear_color
    }
    fn raw_input_hook(&mut self, _ctx:&Context, raw:&mut egui::RawInput) {
        suppress_fixture_input(raw);
    }
    fn logic(&mut self, ctx:&Context, frame:&mut eframe::Frame) {
        if self.done || ctx.viewport_id()!=ViewportId::ROOT {return;}
        let o=Observation::current(ctx,frame,f32::NAN);
        self.observe(o);
        if o.focused==Some(true) {self.finish(ctx,"fixture-has-focus");return;}
        if let Some(requested)=self.request {
            let (count,captured)=ctx.input(|input| {
                let mut count=0u8;
                let mut captured=None;
                for event in &input.events {
                    if let Event::Screenshot {viewport_id,user_data,image}=event {
                        if *viewport_id==ViewportId::ROOT && *user_data==self.token {
                            count=count.saturating_add(1);
                            if captured.is_none() {captured=Some(image.clone());}
                        }
                    }
                }
                (count,captured)
            });
            if let Some(image)=captured {
                self.callbacks=count;
                self.callback_pixels=Some(image.size);
                if self.started.elapsed()>=Duration::from_secs(15) {
                    self.finish(ctx,"screenshot-callback-after-deadline");
                    return;
                }
                // The callback is a later pass, before its UI layout. Retain
                // the measured content width of the exact requested frame,
                // but separately require the current native/logical geometry
                // to still match it and the returned pixels to match native.
                let current=Observation {geometry:Geometry {content_width:requested.geometry.content_width,
                    ..o.geometry},..o};
                let same_native=requested.native.zip(current.native).is_some_and(|(a,b)|
                    a.inner_pixels==b.inner_pixels && image.size==[b.inner_pixels[0] as usize,b.inner_pixels[1] as usize]);
                if count!=1 || !same_native || !self.plan.is_some_and(|p|
                    p.geometry_ready(&self.selection,requested) && p.geometry_ready(&self.selection,current)) {
                    self.finish(ctx,"screenshot-callback-geometry-mismatch");
                    return;
                }
                if !valid_frame(&image,requested.geometry) {
                    self.finish(ctx,"screenshot-callback-invalid-or-blank");
                    return;
                }
                match write_frame(&self.dir,&self.selection,requested,&image) {
                    Ok(())=>{
                        self.success.store(true,Ordering::Release);
                        self.finish(ctx,"ok");
                    }
                    Err(e)=>{
                        eprintln!("Fixture frame export failed: {e}");
                        self.finish(ctx,"frame-write-failed");
                    }
                }
                return;
            }
        }
        if self.started.elapsed()>=Duration::from_secs(15) {
            self.finish(ctx,self.timeout_status());
            return;
        }
        // The integration can call logic without painting a hidden window.
        // Keep the single overall deadline observable in that case as well.
        ctx.request_repaint_after(Duration::from_millis(150));
    }
    fn ui(&mut self, ui:&mut Ui, frame:&mut eframe::Frame) {
        let ctx=ui.ctx().clone();
        if self.done || ctx.viewport_id()!=ViewportId::ROOT {return;}
        let mut o=Observation::current(&ctx,frame,ui.available_width());
        self.observe(o);
        if o.focused==Some(true) {self.finish(&ctx,"fixture-has-focus");return;}
        if self.plan.is_none() {
            ui.label("Preparing fixed synthetic viewport");
            if let Some(n)=o.native {
                if n.monitor_pixels.is_some() && n.native_ppp.is_finite() && n.native_ppp>0.0
                    && o.egui_native_ppp.is_some_and(|p| close_scale(p,n.native_ppp)) {
                    let Some(plan)=FitPlan::choose(&self.selection,n) else {
                        self.finish(&ctx,"monitor-too-small-for-minimum-fixture-scale");
                        return;
                    };
                    // Egui applies the requested scale at the next pass.
                    // Do not issue the resize until that scale is effective.
                    self.plan=Some(plan);
                    ctx.set_pixels_per_point(plan.target_ppp);
                }
            }
            return;
        }
        let Some(plan)=self.plan else {return;};
        if !plan.native_matches(o) {
            self.finish(&ctx,"native-monitor-or-scale-changed");
            return;
        }
        if self.resize_sent.is_none() {
            ui.label("Waiting for fixture scale");
            if plan.scale_ready(o) {
                self.resize_sent=Some(Instant::now());
                // Winit converts points using its current pixels_per_point.
                // This is the sole programmatic resize, after scale settles.
                ctx.send_viewport_cmd(ViewportCommand::InnerSize(egui::vec2(
                    self.selection.width,self.selection.height)));
            }
            return;
        }
        if !plan.geometry_ready(&self.selection,o) {
            self.stable_frames=0;
            if self.request.is_some() {
                self.finish(&ctx,"viewport-changed-after-screenshot-request");
            } else {
                ui.label("Waiting for exact logical viewport");
            }
            return;
        }
        let status=crate::ToolbarStatus {label:"合成监控", detail:"仅合成数据，无真实 Key",
            color:crate::theme::graphite::GREEN, age:Some(Duration::from_secs(1)),inspectable:false};
        let _=crate::show_navigation(ui,crate::Page::Keys,&status,Some(0));
        crate::show_footer(ui,"fixture-only",Some("synthetic"),3,None);
        let content_width=ui.available_width();
        let case_ok=render_quota(ui,&self.selection,&mut self.keys,&mut self.mounted);
        if !case_ok {
            self.finish(&ctx,"synthetic-component-render-failed");
            return;
        }
        o=Observation::current(&ctx,frame,content_width);
        self.observe(o);
        self.last_layout=Some(o.geometry);
        if !plan.geometry_ready(&self.selection,o) {
            self.stable_frames=0;
            if self.request.is_some() {self.finish(&ctx,"layout-changed-after-screenshot-request");}
            return;
        }
        self.stable_frames=self.stable_frames.saturating_add(1);
        // Let the accepted geometry persist for at least two rendered passes
        // and 300 ms after the one resize. Request exactly one app-owned frame.
        // No blind retries on blank, wrong-sized, or missing callbacks.
        let stable_needed=4;
        if self.request.is_none() && self.stable_frames>=stable_needed
            && self.resize_sent.is_some_and(|t| t.elapsed()>=Duration::from_millis(300)) {
            self.request=Some(o);
            ctx.send_viewport_cmd(ViewportCommand::Screenshot(self.token.clone()));
        }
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
        "production_base":"4586e977c86f1fe5755609cc219e9e27c213024c",
        "scope":"actual_component_frame_not_full_application",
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
    if !key_fixture_isolated(&dir) {
        eprintln!("Quota fixture requires cwd and FAG_GATEWAY_DIR, APPDATA, LOCALAPPDATA, USERPROFILE equal to the fresh output dir; no inherited Harbor tokens");
        std::process::exit(2)
    }
    let success=Arc::new(AtomicBool::new(false));
    let receipt=success.clone();
    let options=eframe::NativeOptions {
        viewport:egui::ViewportBuilder::default()
            .with_title(format!("Harbor Synthetic Fixture — {}",selection.case.name()))
            .with_inner_size([640.0,400.0])
            .with_resizable(true)
            .with_active(false),
        persist_window: false,
        ..Default::default()
    };
    eframe::run_native("fag-console-synthetic-fixture",options,Box::new(move |cc|{
        crate::theme::install_fonts(&cc.egui_ctx);
        crate::theme::apply_light(&cc.egui_ctx);
        crate::theme::set_graphite(&cc.egui_ctx,selection.dark);
        crate::kernel::i18n::set_lang(crate::kernel::i18n::Lang::Zh);
        let token=UserData::new(selection.nonce.clone());
        Ok(Box::new(FixtureApp{selection,dir,token,started:Instant::now(),
            first:None,latest:None,last_layout:None,plan:None,resize_sent:None,stable_frames:0,
            request:None,callbacks:0,callback_pixels:None,success:receipt,done:false,
            keys:crate::ui::keys_page::KeysUi::default(),mounted:false}))
    }))?;
    if !success.load(Ordering::Acquire) {std::process::exit(2);}
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn quota_fixture_is_closed_case_and_width_set() {
        let nonce="0123456789abcdef0123456789abcdef";
        let args=|case:&str,width:&str,token:&str| ["--fixture-frame-export",case,width,"graphite",token].map(str::to_owned);
        for case in ["quota-editable","quota-zero","quota-readonly"] {
            let wide=parse(&args(case,"1600",nonce)).unwrap();
            let compact=parse(&args(case,"900x560",nonce)).unwrap();
            assert_eq!((wide.width,wide.height),(1600.0,1000.0));
            assert_eq!((compact.width,compact.height),(900.0,560.0));
            assert!(fit_ppp(&wide,[1920,1080]).is_some());
            assert_eq!(fit_ppp(&compact,[1920,1080]),Some(1.0));
        }
        assert!(parse(&args("keys","1600",nonce)).is_none());
        assert!(parse(&args("quota-zero","900",nonce)).is_none());
        assert!(parse(&args("quota-zero","1600","../bad")).is_none());
    }
    #[test]
    fn foreground_focus_never_qualifies_as_valid_geometry() {
        let s=Selection{case:Case::Zero,width:900.0,height:560.0,dark:true,nonce:"0123456789abcdef0123456789abcdef".into()};
        let native=NativeFrame{inner_pixels:[900,560],monitor_pixels:Some([1920,1080]),native_ppp:1.5};
        let plan=FitPlan::choose(&s,native).unwrap();
        let mut o=Observation{geometry:Geometry{width:900.0,height:560.0,content_width:880.0,pixels_per_point:1.0},
            native:Some(native),egui_native_ppp:Some(1.5),visible:Some(true),focused:Some(false)};
        assert!(plan.geometry_ready(&s,o));
        o.focused=Some(true);assert!(!plan.geometry_ready(&s,o));
        o.focused=None;assert!(!plan.geometry_ready(&s,o));
    }
}
