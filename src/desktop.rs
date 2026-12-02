//! Native desktop adapter. Service decisions remain on the existing App/Svc path.
use crate::gateway::PollMode;
use crate::kernel::repaint::Repaint;
#[path = "desktop/icon.rs"]
mod icon;
#[cfg(windows)]
#[path = "desktop/tray.rs"]
mod tray;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action { Open, Start, Stop, Restart, Exit }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status { Ready, Busy, Warning, Offline }

pub fn window_icon() -> egui::IconData {
    egui::IconData { rgba: icon::pixels(64, icon::Variant::Brand), width: 64, height: 64 }
}

#[derive(Default)]
struct Visibility { hidden: bool, exiting: bool }
impl Visibility {
    fn close_to_tray(&mut self, requested: bool, enabled: bool, available: bool) -> bool {
        if requested && enabled && available && !self.exiting {
            self.hidden = true;
            true
        } else { false }
    }
    fn mode(&self, minimized: bool) -> PollMode {
        if self.hidden { PollMode::Tray }
        else if minimized { PollMode::Minimized }
        else { PollMode::Foreground }
    }
}
pub struct Desktop {
    visibility: Visibility,
    #[cfg(windows)]
    tray: Option<tray::Tray>,
}
impl Desktop {
    pub fn new(repaint: Repaint) -> Self {
        #[cfg(windows)]
        let tray = tray::Tray::new(repaint).ok();
        #[cfg(not(windows))]
        let _ = repaint;
        Self { visibility: Visibility::default(), #[cfg(windows)] tray }
    }
    pub fn available(&self) -> bool {
        #[cfg(windows)]
        { self.tray.as_ref().is_some_and(|t| t.available()) }
        #[cfg(not(windows))]
        { false }
    }
    pub fn actions(&mut self) -> Vec<Action> {
        #[cfg(windows)]
        { self.tray.as_ref().map_or_else(Vec::new, |t| t.actions()) }
        #[cfg(not(windows))]
        { Vec::new() }
    }
    pub fn exiting(&self) -> bool { self.visibility.exiting }
    pub fn mode(&self, ctx: &egui::Context) -> PollMode {
        self.visibility.mode(ctx.input(|i| i.viewport().minimized == Some(true)))
    }
    pub fn handle_close(&mut self, ctx: &egui::Context, enabled: bool) {
        if self.visibility.hidden && !self.available() { self.restore(ctx); }
        let available = self.available();
        if self.visibility.close_to_tray(ctx.input(|i| i.viewport().close_requested()), enabled, available) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }
    }
    pub fn restore(&mut self, ctx: &egui::Context) {
        self.visibility.hidden = false;
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        ctx.request_repaint();
    }
    pub fn exit(&mut self, ctx: &egui::Context) {
        self.visibility.exiting = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }
    pub fn update(&mut self, status: Status, can_start: bool, can_stop: bool) {
        #[cfg(windows)]
        if let Some(tray) = &mut self.tray { tray.update(status, can_start, can_stop); }
        #[cfg(not(windows))]
        let _ = (status, can_start, can_stop);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn close_hides_only_if_tray_is_available_and_enabled() {
        let mut v = Visibility::default();
        assert!(!v.close_to_tray(true, true, false));
        assert!(!v.close_to_tray(true, false, true));
        assert!(!v.close_to_tray(false, true, true));
        assert_eq!(v.mode(true), PollMode::Minimized);
        assert!(v.close_to_tray(true, true, true));
        assert_eq!(v.mode(false), PollMode::Tray);
        v.hidden = false;
        assert_eq!(v.mode(false), PollMode::Foreground);
        v.exiting = true;
        assert!(!v.close_to_tray(true, true, true));
    }
    #[test]
    fn unified_window_icon_has_valid_rgba_and_transparent_edges() {
        let icon = window_icon();
        assert_eq!(icon.rgba.len(), 64*64*4);
        assert_eq!(icon.rgba[3], 0);
        assert!(icon.rgba.chunks_exact(4).any(|p| p[3] == 255));
    }
}
