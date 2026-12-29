#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod kernel;
mod ui;
#[cfg(any(windows, test))]
#[cfg_attr(not(windows), allow(dead_code))]
mod ready_marker;
#[cfg(any(windows, test))]
#[cfg_attr(not(windows), allow(dead_code))]
mod update_paint;

// 内核层（纯逻辑，零 egui）。用 `pub use` 把旧路径原样保留，
// 让 UI 文件在 Phase 1 一行都不用改：
//   crate::gateway / crate::config_io / crate::chat /
//   crate::gwsrv / crate::preset_store / crate::playground_store
pub use kernel::chat;
pub use kernel::config_io;
pub use kernel::gateway;
pub use kernel::service as gwsrv;
pub use kernel::store::playground as playground_store;
pub use kernel::store::preset as preset_store;

// UI 层（只渲染）。同样保留旧路径，UI 文件一行不改。
pub use ui::analytics_page;
pub use ui::dashboard_page;
pub use ui::dialogs;
pub use ui::keys_page;
pub use ui::logs_page;
pub use ui::metadata_page;
pub use ui::models_page;
pub use ui::playground_page;
pub use ui::reliability_page;
pub use ui::routes_page;
pub use ui::settings_page;
pub use ui::strategy_page;
pub use ui::theme;
pub use ui::trace_page;
pub use ui::widgets;

use crate::kernel::i18n;
use egui::{Color32, Frame, Margin, RichText, Stroke};
use gateway::{AnalyticsView, Cmd, ConfigView, Fetcher, ModelView, Snapshot};
use keys_page::KeysUi;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant};

const DEFAULT_URL: &str = "http://127.0.0.1:9000";
const DEFAULT_POLL: u64 = 3;
/// 模型页静默重拉周期（秒）。模型可用性会随渠道额度恢复/冷却结束而变，
/// 只在打开页面时拉一次会一直显示旧状态（例如 openrouter 额度恢复后仍显示「不可用」）。
///
/// 关于「provider 的更新周期」：网关的 `available_keys` 是 `/admin/models/available`
/// 每次请求现算的（`!k.is_rate_limited(now)` 实时判断冷却），所以 `overall_status`
/// 本身就是实时状态；watcher 的 `interval_seconds`（600s）只负责健康探测。
/// 这里 30s 重拉远高于 watcher 周期，key 恢复后最多 30s 就会显示出来。
const MODELS_REFRESH_SECS: u64 = 30;

// ── 页面 ─────────────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Dashboard,
    Models,
    Routes,
    Keys,
    Radar,
    Reliability,
    Metadata,
    Analytics,
    Logs,
    Playground,
    Strategy,
    Trace,
    LiveFlow,
    Settings,
}

impl Page {
    /// 内容来自配置文件（而非网关 API）的页面 —— 离线也能用
    fn file_backed(self) -> bool {
        matches!(self, Page::Routes | Page::Settings | Page::Keys)
    }

    fn label(self) -> &'static str {
        match self {
            Page::Dashboard => i18n::t("仪表盘"),
            Page::Models => i18n::t("模型"),
            Page::Routes => i18n::t("路由"),
            Page::Keys => i18n::t("密钥"),
            Page::Radar => i18n::t("资源雷达"),
            Page::Reliability => i18n::t("可靠性"),
            Page::Metadata => i18n::t("元数据"),
            Page::Analytics => i18n::t("分析"),
            Page::Logs => i18n::t("日志"),
            Page::Playground => i18n::t("试验场"),
            Page::Strategy => i18n::t("策略"),
            Page::Trace => i18n::t("请求轨迹"),
            Page::LiveFlow => "实时监控",
            Page::Settings => i18n::t("设置"),
        }
    }

    fn from_arg(s: &str) -> Option<Page> {
        match s.to_lowercase().as_str() {
            "dashboard" | "仪表盘" => Some(Page::Dashboard),
            "models" | "模型" => Some(Page::Models),
            "routes" | "路由" => Some(Page::Routes),
            "playground" | "试验场" => Some(Page::Playground),
            "keys" | "密钥" => Some(Page::Keys),
            "radar" | "资源雷达" => Some(Page::Radar),
            "reliability" | "可靠性" => Some(Page::Reliability),
            "metadata" | "元数据" => Some(Page::Metadata),
            "analytics" | "分析" => Some(Page::Analytics),
            "logs" | "日志" => Some(Page::Logs),
            "trace" | "轨迹" | "请求轨迹" => Some(Page::Trace),
            "live-flow" | "实时监控" => Some(Page::LiveFlow),
            "settings" | "设置" => Some(Page::Settings),
            "strategy" | "策略" => Some(Page::Strategy),
            _ => None,
        }
    }
}

// Shared with the frame test so it inspects the actual label and paint, not a duplicate.
fn show_pending_model_save(ui: &mut egui::Ui, state: &PendingModelSave) {
    if state.pending {
        egui::Panel::top("pending_model_gate_save").show_inside(ui, |ui| {
            ui.add(egui::Label::new(RichText::new(i18n::t(UNSAVED_MODEL_GATE)).color(theme::AMBER)).wrap());
        });
    }
}

#[cfg(test)]
mod pending_model_save_frame_tests {
    use super::*;

    fn count_banner(shape: &egui::Shape, clip: egui::Rect, expected: &str) -> usize {
        match shape {
            egui::Shape::Text(text) if text.galley.text() == expected => {
                assert!(!text.galley.elided, "warning must be fully present");
                assert!(clip.intersects(text.galley.rect.translate(text.pos.to_vec2())));
                for section in &text.galley.job.sections {
                    let color = text.override_text_color.unwrap_or_else(|| {
                        let color = section.format.color;
                        if color == Color32::PLACEHOLDER { text.fallback_color } else { color }
                    });
                    assert_eq!(color, theme::AMBER);
                }
                1
            }
            egui::Shape::Vec(children) => children.iter().map(|child| count_banner(child, clip, expected)).sum(),
            _ => 0,
        }
    }

    #[test]
    fn actual_headless_warning_survives_other_toasts_and_requires_fresh_save() {
        for width in [860.0, 1280.0] {
            let ctx = egui::Context::default();
            let mut pending = PendingModelSave::default();
            let expected = i18n::t(UNSAVED_MODEL_GATE);
            let render = |pending: &PendingModelSave, unrelated_error: Option<&str>| {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 600.0))),
                    ..Default::default()
                };
                let frame = ctx.run_ui(input, |ui| {
                    show_pending_model_save(ui, pending);
                    if let Some(error) = unrelated_error { ui.colored_label(theme::RED, error); }
                });
                frame.shapes.iter().map(|shape| count_banner(&shape.shape, shape.clip_rect, expected)).sum::<usize>()
            };
            assert_eq!(render(&pending, Some("catalog refresh failed")), 0);
            pending.mutation_started();
            pending.mark_unsaved();
            assert_eq!(render(&pending, Some("analytics failed")), 1);
            let old = pending.ticket(false);
            pending.mutation_started();
            pending.apply(&ManualSaveReceipt { ticket: old, result: Ok(()) });
            assert_eq!(render(&pending, Some("config failed")), 1);
            let ticket = pending.ticket(false);
            pending.apply(&ManualSaveReceipt { ticket, result: Err("missing success".into()) });
            assert_eq!(render(&pending, None), 1);
            pending.apply(&ManualSaveReceipt { ticket, result: Ok(()) });
            assert_eq!(render(&pending, None), 0);
        }
    }
}

#[derive(Clone, Copy)]
enum NoticeScope { Runtime, LocalFile }

fn apply_operation_notice(toast: &mut Option<(String,Color32,Instant)>, en_dirty: &mut bool,
    scope: NoticeScope, result: Result<String,String>) {
    match result {
        Ok(msg) => {
            // Only an actual runtime operation receipt triggers the existing
            // enabled-model/catalog refresh. Local file effects are unconfirmed.
            if matches!(scope,NoticeScope::Runtime) { *en_dirty=true; }
            *toast=Some((msg,if matches!(scope,NoticeScope::Runtime) {theme::GREEN} else {theme::AMBER},Instant::now()));
        }
        Err(error)=>*toast=Some((error,theme::RED,Instant::now())),
    }
}

#[cfg(test)]
#[test]
fn local_file_notice_never_schedules_runtime_refresh_but_runtime_receipt_does() {
    let mut toast=None;
    let mut dirty=false;
    apply_operation_notice(&mut toast,&mut dirty,NoticeScope::LocalFile,Ok("local".into()));
    assert!(!dirty && toast.as_ref().unwrap().1==theme::AMBER);
    apply_operation_notice(&mut toast,&mut dirty,NoticeScope::LocalFile,Err("local error".into()));
    assert!(!dirty && toast.as_ref().unwrap().1==theme::RED);
    apply_operation_notice(&mut toast,&mut dirty,NoticeScope::Runtime,Ok("remote receipt".into()));
    assert!(dirty && toast.as_ref().unwrap().1==theme::GREEN);
    apply_operation_notice(&mut toast,&mut dirty,NoticeScope::LocalFile,Ok("later local".into()));
    assert!(dirty && toast.as_ref().unwrap().1==theme::AMBER);
}

const UNSAVED_MODEL_GATE: &str =
    "已生效但未保存。检查写入权限后，在设置中重试保存，不要再次切换。";

#[derive(Default)]
struct PendingModelSave {
    generation: u64,
    pending: bool,
}

struct ManualSaveReceipt {
    ticket: Option<u64>,
    result: Result<(), String>,
}

impl PendingModelSave {
    fn mutation_started(&mut self) {
        self.generation = self.generation.wrapping_add(1);
    }
    fn mark_unsaved(&mut self) {
        self.pending = true;
    }
    fn ticket(&self, model_op_busy: bool) -> Option<u64> {
        (self.pending && !model_op_busy).then_some(self.generation)
    }
    fn apply(&mut self, receipt: &ManualSaveReceipt) {
        if receipt.result.is_ok() && receipt.ticket == Some(self.generation) {
            self.pending = false;
        }
    }
}

#[cfg(test)]
mod pending_model_save_tests {
    use super::*;

    fn success(ticket: Option<u64>) -> ManualSaveReceipt {
        ManualSaveReceipt { ticket, result: Ok(()) }
    }

    #[test]
    fn older_or_inflight_save_cannot_clear_newer_or_unknown_mutation() {
        let mut pending = PendingModelSave::default();
        pending.mutation_started();
        pending.mark_unsaved();
        let older = pending.ticket(false);
        pending.mutation_started();
        pending.apply(&success(older));
        assert!(pending.pending);
        pending.apply(&success(pending.ticket(true)));
        assert!(pending.pending);
        pending.apply(&success(pending.ticket(false)));
        assert!(!pending.pending);
    }

    #[test]
    fn failed_or_unconfirmed_save_leaves_warning() {
        let mut pending = PendingModelSave::default();
        pending.mark_unsaved();
        for error in ["success:false", "missing success"] {
            pending.apply(&ManualSaveReceipt { ticket: pending.ticket(false), result: Err(error.into()) });
            assert!(pending.pending);
        }
        pending.apply(&success(None));
        assert!(pending.pending);
    }

    #[test]
    fn changing_endpoint_disconnects_old_save_receipts() {
        let (old_tx, old_rx) = std::sync::mpsc::channel::<ManualSaveReceipt>();
        let (new_tx, new_rx) = std::sync::mpsc::channel::<ManualSaveReceipt>();
        drop(old_rx);
        let mut pending = PendingModelSave::default();
        pending.mark_unsaved();
        assert!(old_tx.send(success(pending.ticket(false))).is_err());
        assert!(new_rx.try_recv().is_err());
        assert!(pending.pending);
        new_tx.send(success(pending.ticket(false))).unwrap_or_else(|_| panic!("new endpoint receiver dropped"));
        pending.apply(&new_rx.try_recv().unwrap());
        assert!(!pending.pending);
    }
}

/// A Dashboard usage receipt cannot attest post-recovery freshness if its
/// worker was already running when a valid management snapshot recovered.
#[derive(Default)]
struct UsageReceiptGate {
    discard_inflight: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum UsageReceiptAction {
    Apply,
    Discard,
    RefreshQueued,
}

impl UsageReceiptGate {
    fn on_reconnect(&mut self, loading: bool) {
        self.discard_inflight |= loading;
    }

    fn finish(&mut self, queued_refresh: bool) -> UsageReceiptAction {
        let superseded = std::mem::take(&mut self.discard_inflight);
        if queued_refresh {
            UsageReceiptAction::RefreshQueued
        } else if superseded {
            UsageReceiptAction::Discard
        } else {
            UsageReceiptAction::Apply
        }
    }
}

#[cfg(test)]
mod dashboard_usage_receipt_tests {
    use super::*;

    #[test]
    fn dashboard_reconnect_discards_old_value_or_error_and_preserves_age() {
        for receipt in [Ok(99u64), Err("pre-recovery timeout")] {
            let mut gate = UsageReceiptGate::default();
            let mut value = Some(1);
            let mut loaded_at = Some(10);
            let mut err = Some("last observed error");
            gate.on_reconnect(true);
            gate.on_reconnect(true);
            let action = gate.finish(false);
            // This is the same decision at App's receipt boundary; the old
            // value/error would otherwise get applied to the displayed cache.
            if action == UsageReceiptAction::Apply {
                match receipt {
                    Ok(v) => { value = Some(v); loaded_at = Some(100); err = None; }
                    Err(e) => err = Some(e),
                }
            }
            assert_eq!(action, UsageReceiptAction::Discard);
            assert_eq!((value, loaded_at, err), (Some(1), Some(10), Some("last observed error")));
            // The next post-recovery read, if the Dashboard is visible, can apply.
            assert_eq!(gate.finish(false), UsageReceiptAction::Apply);
        }
    }

    #[test]
    fn dashboard_queued_range_refresh_supersedes_old_result_only_once() {
        let mut gate = UsageReceiptGate::default();
        gate.on_reconnect(true);
        // A user already queued a range change or explicit refresh. Launch
        // that one request; do not discard its successful eventual result.
        assert_eq!(gate.finish(true), UsageReceiptAction::RefreshQueued);
        assert_eq!(gate.finish(false), UsageReceiptAction::Apply);
        // Existing non-recovery coalescing remains the same.
        assert_eq!(gate.finish(true), UsageReceiptAction::RefreshQueued);
        gate.on_reconnect(false);
        assert_eq!(gate.finish(false), UsageReceiptAction::Apply);
        // Address change resets the gate and disconnects the old receiver.
        gate.on_reconnect(true);
        gate = UsageReceiptGate::default();
        assert_eq!(gate.finish(false), UsageReceiptAction::Apply);
    }
}

/// The recent trace worker is serialized by begin(): each successful begin
/// produces exactly one spawn_read receipt (including spawn/panic errors).
/// An address change replaces the receiver and resets this gate; within one
/// receiver, a superseded flag therefore identifies exactly the sole pending
/// worker. Like the Dashboard gate, repeated recovery is idempotent.
#[derive(Default)]
struct TraceReceiptGate {
    discard_inflight: bool,
}

type TraceReadResult = Result<(Vec<trace_page::RequestTrace>, usize), String>;

impl TraceReceiptGate {
    fn begin(&mut self, trace: &mut trace_page::TraceState) -> bool {
        if trace.loading { return false; }
        trace.loading = true;
        trace.last_poll = Some(Instant::now());
        true
    }

    fn on_reconnect(&mut self, trace: &mut trace_page::TraceState) {
        self.discard_inflight |= trace.loading;
        // Retry via the existing visible/unpaused polling path once the old
        // worker drains. Do not spawn a concurrent or hidden-page read.
        trace.last_poll = None;
    }

    fn finish(&mut self, trace: &mut trace_page::TraceState, result: TraceReadResult) {
        if !trace.loading { return; }
        trace.loading = false;
        if std::mem::take(&mut self.discard_inflight) {
            // A read started before recovery cannot attest current freshness,
            // whether its old receipt contains data or an error.
            return;
        }
        match result {
            Ok((traces, total)) => trace.apply_traces(traces, total),
            Err(e) => trace.err = Some(e),
        }
    }
}

#[cfg(test)]
mod trace_reconnect_receipt_tests {
    use super::*;

    fn sample(id: &str) -> TraceReadResult {
        Ok((vec![trace_page::RequestTrace {
            request_id: id.into(),
            ..Default::default()
        }], 1))
    }

    #[test]
    fn trace_reconnect_discards_old_value_or_error_at_actual_receipt_boundary() {
        for stale in [sample("pre-recovery"), Err("pre-recovery timeout".into())] {
            let mut trace = trace_page::TraceState::default();
            let mut gate = TraceReceiptGate::default();
            assert!(gate.begin(&mut trace));
            gate.finish(&mut trace, sample("last-good"));
            assert!(gate.begin(&mut trace));
            gate.finish(&mut trace, Err("last observed error".into()));
            let age = trace.last_success;
            let prior_selected = trace.expanded.clone();

            assert!(gate.begin(&mut trace));
            gate.on_reconnect(&mut trace);
            gate.on_reconnect(&mut trace); // Multiple recoveries, same worker.
            assert!(trace.loading);
            assert!(trace.last_poll.is_none());
            assert!(!gate.begin(&mut trace)); // No duplicate/manual in-flight read.
            gate.finish(&mut trace, stale);
            assert!(!trace.loading);
            assert!(trace.last_poll.is_none()); // Existing scheduler is now due.
            assert_eq!(trace.last_success, age);
            assert_eq!(trace.err.as_deref(), Some("last observed error"));
            assert_eq!(trace.total, 1);
            assert_eq!(trace.traces[0].request_id, "last-good");
            assert_eq!(trace.expanded, prior_selected);

            assert!(gate.begin(&mut trace)); // Existing post-recovery read.
            assert!(trace.last_poll.is_some());
            gate.finish(&mut trace, sample("fresh"));
            assert!(trace.err.is_none());
            assert_eq!(trace.traces[0].request_id, "fresh");
            assert_eq!(trace.expanded, prior_selected); // Existing pin unchanged.
        }
    }

    #[test]
    fn trace_reconnect_never_starts_hidden_or_paused_work_and_target_reset_isolated() {
        let mut trace = trace_page::TraceState::default();
        let mut gate = TraceReceiptGate::default();
        trace.paused = true;
        trace.tab = 2;
        gate.on_reconnect(&mut trace);
        assert!(trace.paused);
        assert_eq!(trace.tab, 2);
        assert!(!trace.loading);
        assert!(!gate.discard_inflight);
        assert!(trace.last_poll.is_none());

        // Recovery with no worker must not poison the next user-directed
        // poll on an allowed tab while paused.
        trace.tab = 1;
        assert!(gate.begin(&mut trace));
        gate.finish(&mut trace, sample("paused-manual"));
        assert_eq!(trace.traces[0].request_id, "paused-manual");
        let age = trace.last_success;
        assert!(age.is_some());

        // A pending manual read also drains without scheduling work itself.
        assert!(gate.begin(&mut trace));
        gate.on_reconnect(&mut trace);
        gate.finish(&mut trace, sample("old"));
        assert!(trace.paused);
        assert_eq!(trace.tab, 1);
        assert!(!trace.loading);
        assert_eq!(trace.traces[0].request_id, "paused-manual");
        assert_eq!(trace.last_success, age);
        assert!(!gate.discard_inflight);

        // invalidate() replaces the channel, state and gate together.
        let (old_tx, old_rx) = std::sync::mpsc::channel::<TraceReadResult>();
        assert!(gate.begin(&mut trace));
        gate.on_reconnect(&mut trace);
        drop(old_rx);
        trace = trace_page::TraceState::default();
        gate = TraceReceiptGate::default();
        let (new_tx, new_rx) = std::sync::mpsc::channel::<TraceReadResult>();
        assert!(old_tx.send(sample("old-target")).is_err());
        assert!(new_rx.try_recv().is_err());
        assert!(gate.begin(&mut trace));
        new_tx.send(sample("new-target")).unwrap_or_else(|_| panic!("new target receiver dropped"));
        gate.finish(&mut trace, new_rx.try_recv().unwrap_or_else(|_| panic!("missing new target receipt")));
        assert_eq!(trace.traces[0].request_id, "new-target");
        assert!(!trace.loading);
        assert!(!trace.paused);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct AutoCatalogStamp { generation: Option<u64>, serial: u64 }
#[derive(Default)]
struct AutoCatalogGate {
    generation: Option<u64>,
    serial: u64,
    complete: bool,
}
impl AutoCatalogGate {
    fn invalidate(&mut self) {
        self.serial = self.serial.checked_add(1).expect("Auto catalog generation exhausted");
        self.complete = false;
    }
    fn sync_owner(&mut self, generation: Option<u64>) -> bool {
        if self.generation == generation { return false; }
        self.generation = generation;
        self.invalidate();
        true
    }
    fn stamp(&self) -> AutoCatalogStamp {
        AutoCatalogStamp { generation: self.generation, serial: self.serial }
    }
    fn accept(&mut self, stamp: AutoCatalogStamp, complete: bool) -> bool {
        if stamp != self.stamp() { return false; }
        self.complete = complete && stamp.generation.is_some();
        true
    }
    fn ready(&self, owner: Option<u64>) -> bool {
        self.complete && owner.is_some() && self.generation == owner
    }
}
#[cfg(test)]
mod auto_catalog_generation_tests {
    use super::*;
    #[test]
    fn catalogue_receipt_cannot_cross_owned_replacement_or_reconnect() {
        let mut gate = AutoCatalogGate::default();
        assert!(gate.sync_owner(Some(1)));
        let before = gate.stamp();
        assert!(gate.accept(before, true));
        assert!(gate.ready(Some(1)));
        assert!(!gate.ready(Some(2)));
        // Same address and deployment, replacement or rollback has a new handle.
        assert!(gate.sync_owner(Some(2)));
        assert!(!gate.accept(before, true));
        assert!(!gate.ready(Some(2)));
        let current = gate.stamp();
        assert!(gate.accept(current, true));
        assert!(gate.ready(Some(2)));
        gate.invalidate();
        assert!(!gate.accept(current, true)); // reconnect / explicit refresh
        assert!(!gate.ready(Some(2)));
        assert!(gate.sync_owner(None)); // busy, detached or failed transition
        let no_owner = gate.stamp();
        assert!(gate.accept(no_owner, true));
        assert!(!gate.ready(None));
        assert!(gate.sync_owner(Some(2)));
        assert!(!gate.accept(no_owner, true));
    }
}

struct App {
    #[cfg(windows)]
    update_paint: Option<update_paint::PaintReceipt>,
    repaint: kernel::repaint::Repaint,
    page: Page,
    titled: Option<Page>,
    snap_rx: Receiver<Snapshot>,
    heartbeat_rx: Receiver<gateway::Heartbeat>,
    cmd_tx: Sender<Cmd>,
    act_tx: Sender<Result<String, String>>,
    act_rx: Receiver<Result<String, String>>,
    copy_tx: Sender<String>,
    copy_rx: Receiver<String>,
    export_tx: Sender<Result<String, String>>,
    export_rx: Receiver<Result<String, String>>,
    detail_tx: Sender<Result<serde_json::Value, String>>,
    detail_rx: Receiver<Result<serde_json::Value, String>>,
    picker_tx: Sender<keys_page::PickerMsg>,
    picker_rx: Receiver<keys_page::PickerMsg>,
    models_tx: Sender<Result<(Vec<ModelView>, bool, AutoCatalogStamp), String>>,
    models_rx: Receiver<Result<(Vec<ModelView>, bool, AutoCatalogStamp), String>>,
    model_op_tx: Sender<Result<(String, gateway::GatePersistence), String>>,
    model_op_rx: Receiver<Result<(String, gateway::GatePersistence), String>>,
    model_op_busy: bool,
    pending_model_save: PendingModelSave,
    manual_save_tx: Sender<ManualSaveReceipt>,
    manual_save_rx: Receiver<ManualSaveReceipt>,
    analytics_tx: Sender<Result<AnalyticsView, String>>,
    analytics_rx: Receiver<Result<AnalyticsView, String>>,
    config_tx: Sender<Result<ConfigView, String>>,
    config_rx: Receiver<Result<ConfigView, String>>,
    strategy_tx: Sender<Result<gateway::StrategyView, String>>,
    strategy_rx: Receiver<Result<gateway::StrategyView, String>>,
    strategy_put_tx: Sender<Result<serde_json::Value, String>>,
    strategy_put_rx: Receiver<Result<serde_json::Value, String>>,
    /// ㉖ 兜底规则编辑态(策略页可视化配置)
    fb: strategy_page::FallbacksState,
    fb_tx: Sender<Result<Vec<(String, Vec<gateway::FallbackAlias>)>, String>>,
    fb_rx: Receiver<Result<Vec<(String, Vec<gateway::FallbackAlias>)>, String>>,
    fb_put_tx: Sender<Result<(), String>>,
    fb_put_rx: Receiver<Result<(), String>>,
    /// ㉖ 链路诊断结果
    diag_tx: Sender<Result<serde_json::Value, String>>,
    diag_rx: Receiver<Result<serde_json::Value, String>>,
    strategy: Option<gateway::StrategyView>,
    strategy_loading: bool,
    strategy_err: Option<String>,
    strategy_write_busy: bool,
    usage_tx: Sender<Result<gateway::UsageView, String>>,
    usage_rx: Receiver<Result<gateway::UsageView, String>>,
    usage: Option<gateway::UsageView>,
    usage_err: Option<String>,
    usage_loaded_at: Option<Instant>,
    usage_loading: bool,
    usage_pending: bool,
    usage_receipt_gate: UsageReceiptGate,
    usage_history: gateway::UsageHistory,
    fetch_attempts: HashMap<&'static str, Instant>,
    /// RTK 压缩累计统计（GET /admin/keys → rtk_totals）。harbor 0.3.0 起
    /// 持久化在 rtk_totals 表；旧网关端点 404 → None（仪表盘不画卡）。
    rtk: Fetcher<Option<gateway::RtkView>>,
    /// 仪表盘统计范围（每年 / 每月 / 7天）。切换后重新拉取 usage。
    dash_range: gateway::DashboardRange,
    /// 活跃度热力图档位（年 / 月 / 7日 / 日），与顶部「统计范围」独立。
    heat_range: gateway::HeatRange,
    // ── 日志页（增量游标，GET /admin/logs）──
    logs_tx: Sender<Result<gateway::LogsView, String>>,
    trace_rx: Receiver<TraceReadResult>,
    trace_tx: Sender<TraceReadResult>,
    trace_receipt_gate: TraceReceiptGate,
    logs_rx: Receiver<Result<gateway::LogsView, String>>,
    logs: logs_page::LogsState,
    trace: trace_page::TraceState,
    live_flow: ui::live_flow_page::LiveUi,
    snapshot: Option<std::sync::Arc<Snapshot>>,
    models: Option<std::sync::Arc<Vec<ModelView>>>,
    models_loading: bool,
    models_err: Option<String>,
    /// 上次发起模型清单拉取的时刻（用于定时静默刷新）
    models_refreshed_at: Option<Instant>,
    auto_catalog_gate: AutoCatalogGate,
    /// 配置读写目录（`config.yaml` / `keys.yaml` 所在目录）。裸目录启动参数可改它。
    /// 所有写操作都必须走这里，**不能**用 `ConfigIo::default()` —— 那会绕过
    /// 「拿副本试点击」的安全阀，把测试点击写进线上配置。
    io: config_io::ConfigIo,
    /// 自动路由排除名单（`adaptive_routing.exclude_models` 的**文件真值**）
    ///
    /// 【为什么不能用 `self.config` 里的副本】`/admin/config` 返回的是网关**内存**
    /// 配置（`gateways/src/api/admin/state.rs: state.config.load()`），而网关的配置文件
    /// watcher 每 10s 才重载一次。写完立刻重拉 `/admin/config` 拿到的是旧值 ——
    /// 模型页「自动」列的开关会弹回原样，用户看到的就是「点了没反应、点不动」。
    /// 写下去的是 `config.yaml`，所以读也必须读它；按 mtime 失效，一次点击只读一次。
    exclude: Vec<String>,
    exclude_loaded: bool,
    exclude_mtime: Option<std::time::SystemTime>,
    /// 文件不可验证时 Auto 状态未知，禁止本地写入。
    exclude_err: Option<String>,
    /// 启用集（/v1/models 的 data[].id）——模型页开关的唯一事实来源
    en: Fetcher<Vec<String>>,
    /// 分析页「任务分布」数据（GET /admin/metadata/tasks?days=7）
    ///
    /// 【为什么用 Fetcher】旧实现把 `None` 硬传给 `analytics_page::show`，
    /// 「任务分布」标签永远显示「暂无任务记录」，而网关其实有 2,000+ 行数据。
    /// 这是「假空态」，不是没数据。必须真正拉取。
    tasks: Fetcher<Vec<gateway::TaskView>>,
    /// 切换模型后置位，待 act 结果回来时重拉启用集
    en_dirty: bool,
    analytics: Option<AnalyticsView>,
    analytics_loading: bool,
    config: Option<ConfigView>,
    config_loading: bool,
    conn_ok: bool,
    conn_err: Option<String>,
    connection: ConnectionNotice,
    /// 后端网关进程：发现 / 启停 / 存活（不依赖 HTTP 已连通）
    svc: gwsrv::Svc,
    /// A valid startup argument or nonblank environment override wins on restart.
    deployment_dir_locked: bool,
    last_ok_at: Option<Instant>,
    base_url: String,
    poll_secs: u64,
    toast: Option<(String, Color32, Instant)>,
    radar: ui::radar_page::RadarUi,
    kui: KeysUi,
    mui: models_page::ModelsUi,
    pui: playground_page::PlaygroundUi,
    aui: analytics_page::AnalyticsUi,
    sui: settings_page::SettingsUi,
    // R49 渠道规则库面板：GET 回传通道（Value 形态，与 act_tx 的 toast 分离）
    rules_tx: std::sync::mpsc::Sender<Result<serde_json::Value, String>>,
    rules_rx: std::sync::mpsc::Receiver<Result<serde_json::Value, String>>,
    spui: strategy_page::StrategyUi,
    // ── 可靠性页（分析 / 熔断 / 部署 / 尝试）──
    ana: Fetcher<gateway::AnalysisView>,
    circ: Fetcher<Vec<gateway::CircuitView>>,
    circuit_action_rx: Option<Receiver<Result<(), String>>>,
    depl: Fetcher<Vec<gateway::DeploymentView>>,
    att: Fetcher<Vec<gateway::AttemptView>>,
    errs: Fetcher<Vec<gateway::ErrRow>>,
    rui: reliability_page::ReliabilityUi,
    // ── 路由页（路由 / 路由组 / 热重载）──
    rt: Fetcher<Vec<gateway::RouteView>>,
    rtg: Fetcher<Vec<gateway::RouteGroupView>>,
    hot: Fetcher<Vec<(String, String)>>,
    rtu: routes_page::RoutesUi,
    // ── 元数据页（模型元数据 / 同步源 / 家族）──
    mdm: Fetcher<Vec<gateway::MetaModelView>>,
    mds: Fetcher<Vec<gateway::SyncView>>,
    mdf: Fetcher<Vec<gateway::FamilyView>>,
    mdu: metadata_page::MetaUi,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let ctx = cc.egui_ctx.clone();
        theme::install_fonts(&ctx);
        theme::apply_light(&ctx);
        // 语言：启动时先读本地设置，后面所有文案都按它渲染。
        i18n::set_lang(kernel::store::settings::load_lang());
        // 调试用：--page models|playground|keys|analytics|settings
        let args: Vec<String> = std::env::args().skip(1).collect();
        let start_page = args
            .iter()
            .find_map(|a| Page::from_arg(a))
            .unwrap_or(Page::Dashboard);
        let stt = kernel::store::settings::load();
        theme::set_graphite(&ctx, stt.graphite());
        // One deployment directory for executable and local config, with explicit overrides first.
        let env_dir = std::env::var("FAG_GATEWAY_DIR").ok();
        let deployment_dir_locked = explicit_deployment_dir(&args, env_dir.clone()).is_some();
        let cfg_dir = resolve_deployment_dir(&args, env_dir, stt.svc_dir.clone());
        // Explicit URL overrides the local deployment port.
        let base_url = args
            .iter()
            .find(|a| a.starts_with("http://") || a.starts_with("https://"))
            .map(|a| a.trim_end_matches('/').to_string())
            .or_else(|| std::env::var("HARBOR_CONSOLE_URL").ok().filter(|v| !v.trim().is_empty()).map(|v| v.trim_end_matches('/').to_string()))
            .unwrap_or_else(|| format!("http://127.0.0.1:{}", gwsrv::port_from_config(Path::new(&cfg_dir))));
        // 轮询线程要用同一个地址，否则「改地址 / 传 URL」只影响按需拉取，
        // 后台仍打默认端口 —— 现象是明明连不上却显示已连接。
        // 2026-11-13 内核/UI 分离：内核只收一个「重绘闭包」，
        // 不再直接持有 egui::Context。
        let repaint = kernel::repaint::repaint_fn(move || ctx.request_repaint());
        // 轮询间隔：读本地 settings.json（settings 页改过会落盘），没改过用默认 3s。
        // 2026-12-02 前这里是写死的 DEFAULT_POLL，用户改的间隔重启即丢。
        let poll0 = stt.poll_secs.unwrap_or(DEFAULT_POLL);
        let (cmd_tx, snap_rx, heartbeat_rx) = gateway::spawn_poller(repaint.clone(), base_url.clone(), poll0);
        let (act_tx, act_rx) = std::sync::mpsc::channel();
        let (copy_tx, copy_rx) = std::sync::mpsc::channel();
        let (export_tx, export_rx) = std::sync::mpsc::channel();
        let (detail_tx, detail_rx) = std::sync::mpsc::channel();
        let (picker_tx, picker_rx) = std::sync::mpsc::channel();
        let (models_tx, models_rx) = std::sync::mpsc::channel();
        let (model_op_tx, model_op_rx) = std::sync::mpsc::channel();
        let (manual_save_tx, manual_save_rx) = std::sync::mpsc::channel();
        let (analytics_tx, analytics_rx) = std::sync::mpsc::channel();
        let (config_tx, config_rx) = std::sync::mpsc::channel();
        let (strategy_tx, strategy_rx) = std::sync::mpsc::channel();
        let (strategy_put_tx, strategy_put_rx) = std::sync::mpsc::channel();
        let (fb_tx, fb_rx) = std::sync::mpsc::channel();
        let (fb_put_tx, fb_put_rx) = std::sync::mpsc::channel();
        let (diag_tx, diag_rx) = std::sync::mpsc::channel();
        let (usage_tx, usage_rx) = std::sync::mpsc::channel();
        let (logs_tx, logs_rx) = std::sync::mpsc::channel();
        let (trace_tx, trace_rx) = std::sync::mpsc::channel();
        let (rules_tx, rules_rx) = std::sync::mpsc::channel::<Result<serde_json::Value, String>>();
        // 配置读写目录：全站唯一一份，路由页与模型页共用。
        // 启动时用裸目录参数（副本测试）就指向副本，否则指向默认网关目录。
        let io = config_io::ConfigIo::new(PathBuf::from(&cfg_dir));


        Self {
            #[cfg(windows)]
            update_paint: update_paint::PaintReceipt::from_env(),
            repaint: repaint.clone(),
            page: start_page,
            titled: None,
            snap_rx,
            heartbeat_rx,
            cmd_tx,
            act_tx,
            act_rx,
            copy_tx,
            copy_rx,
            export_tx,
            export_rx,
            detail_tx,
            detail_rx,
            picker_tx,
            picker_rx,
            models_tx,
            models_rx,
            model_op_tx,
            model_op_rx,
            model_op_busy: false,
            pending_model_save: PendingModelSave::default(),
            manual_save_tx,
            manual_save_rx,
            analytics_tx,
            analytics_rx,
            config_tx,
            config_rx,
            strategy_tx,
            strategy_rx,
            strategy_put_tx,
            strategy_put_rx,
            fb: strategy_page::FallbacksState::default(),
            fb_tx,
            fb_rx,
            fb_put_tx,
            fb_put_rx,
            diag_tx,
            diag_rx,
            usage_tx,
            usage_rx,
            usage: None,
            usage_err: None,
            usage_loaded_at: None,
            usage_loading: false,
            usage_pending: false,
            usage_receipt_gate: UsageReceiptGate::default(),
            usage_history: gateway::UsageHistory::new(repaint.clone()),
            fetch_attempts: HashMap::new(),
            rtk: Fetcher::with_repaint(repaint.clone()),
            dash_range: gateway::DashboardRange::default(),
            heat_range: gateway::HeatRange::Month,
            logs_tx,
            trace_rx,
            trace_tx,
            trace_receipt_gate: TraceReceiptGate::default(),
            logs_rx,
            logs: logs_page::LogsState::default(),
            trace: trace_page::TraceState::default(),
            live_flow: ui::live_flow_page::LiveUi::default(),
            snapshot: None,
            models: None,
            models_loading: false,
            models_err: None,
            models_refreshed_at: None,
            auto_catalog_gate: AutoCatalogGate::default(),
            io: io.clone(),
            exclude: Vec::new(),
            exclude_loaded: false,
            exclude_mtime: None,
            exclude_err: None,
            en: Fetcher::with_repaint(repaint.clone()),
            tasks: Fetcher::with_repaint(repaint.clone()),
            en_dirty: false,
            analytics: None,
            analytics_loading: false,
            config: None,
            config_loading: false,
            strategy: None,
            strategy_loading: false,
            strategy_err: None,
            strategy_write_busy: false,
            conn_ok: false,
            conn_err: None,
            connection: ConnectionNotice::default(),
            svc: {
                // F4：用户指定过服务目录则以设置为准，否则跟随启动目录推断
                let mut sv = gwsrv::Svc::new(cfg_dir.clone());
                sv.set_target(&base_url);
                sv
            },
            deployment_dir_locked,
            last_ok_at: None,
            base_url: base_url.clone(),
            poll_secs: poll0,
            toast: None,
            // 密钥页必须用 App 这一份 io（启动目录），否则它按 exe 目录猜，
            // 和「裸目录参数」/部署目录不一致时就会写错文件。
            radar: ui::radar_page::RadarUi::default(),
            kui: {
                let mut keys = KeysUi::default();
                keys.io = io.clone();
                keys.list_mode = stt.keys_list_mode.unwrap_or(false);
                keys
            },
            mui: models_page::ModelsUi::default(),
            pui: playground_page::PlaygroundUi::default(),
            aui: analytics_page::AnalyticsUi::overview_default(),
            sui: settings_page::SettingsUi { poll: poll0, ..Default::default() },
            rules_tx,
            rules_rx,
            spui: strategy_page::StrategyUi::default(),
            ana: Fetcher::with_repaint(repaint.clone()),
            circ: Fetcher::with_repaint(repaint.clone()),
            circuit_action_rx: None,
            depl: Fetcher::with_repaint(repaint.clone()),
            att: Fetcher::with_repaint(repaint.clone()),
            errs: Fetcher::with_repaint(repaint.clone()),
            rui: reliability_page::ReliabilityUi::default(),
            rt: Fetcher::with_repaint(repaint.clone()),
            rtg: Fetcher::with_repaint(repaint.clone()),
            hot: Fetcher::with_repaint(repaint.clone()),
            rtu: {
                let mut r = routes_page::RoutesUi::default();
                r.io = io;
                r
            },
            mdm: Fetcher::with_repaint(repaint.clone()),
            mds: Fetcher::with_repaint(repaint.clone()),
            mdf: Fetcher::with_repaint(repaint.clone()),
            mdu: metadata_page::MetaUi::default(),
        }
    }

    fn fetch_due(&self, name: &'static str, secs: u64) -> bool {
        self.fetch_attempts.get(name).is_none_or(|t| t.elapsed() >= Duration::from_secs(secs))
    }

    /// Read-only background jobs share the existing repaint callback.
    /// Even a panicking worker or failed thread start releases its loading state.
    fn spawn_read<T: Send + 'static>(
        &self,
        tx: Sender<Result<T, String>>,
        f: impl FnOnce() -> Result<T, String> + Send + 'static,
    ) {
        let worker_tx = tx.clone();
        let repaint = self.repaint.clone();
        if let Err(e) = std::thread::Builder::new().spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f))
                .unwrap_or_else(|_| Err("Background fetch failed".into()));
            if worker_tx.send(result).is_ok() { repaint(); }
        }) {
            let _ = tx.send(Err(format!("Unable to start fetch: {e}")));
            (self.repaint)();
        }
    }

    fn refresh_analytics_tab(&mut self) {
        match self.aui.tab {
            0 => {
                self.usage_history.force_analytics(&self.base_url);
            }
            1 => self.tasks.force(&self.base_url, gateway::fetch_tasks),
            4 => {}, // Context Inspector is manually refreshed only.
            5 => { self.aui.force_overview(&self.base_url); self.spawn_analytics(); self.circ.force(&self.base_url, gateway::fetch_circuits); let _ = self.cmd_tx.send(Cmd::Refresh); }
            _ => self.spawn_analytics(),
        }
    }

    fn refresh_reliability_tab(&mut self) {
        match self.rui.tab {
            0 => self.ana.force(&self.base_url, gateway::fetch_analysis),
            1 => self.circ.force(&self.base_url, gateway::fetch_circuits),
            2 => self.depl.force(&self.base_url, gateway::fetch_deployments),
            _ => {
                self.att.force(&self.base_url, gateway::fetch_attempts);
                self.errs.force(&self.base_url, gateway::fetch_errors);
            }
        }
    }

    fn reset_auto_catalog(&mut self) {
        self.auto_catalog_gate.invalidate();
        (self.models_tx, self.models_rx) = std::sync::mpsc::channel();
        self.models_loading = false;
        self.models_refreshed_at = None;
        self.fetch_attempts.remove("models");
        self.mui.clear_auto_confirmation();
    }

    fn sync_auto_catalog_owner(&mut self) {
        if self.auto_catalog_gate.sync_owner(self.svc.auto_file_owner_generation()) {
            self.kui.close_quota_scope();
            self.kui.leave_local_editor();
            self.rtu.leave_local_editor();
            self.reset_auto_catalog();
        }
    }

    fn spawn_models(&mut self) {
        self.sync_auto_catalog_owner();
        if self.models_loading { return; }
        self.fetch_attempts.insert("models", Instant::now());
        self.models_loading = true;
        self.models_err = None;
        self.models_refreshed_at = Some(Instant::now());
        self.auto_catalog_gate.invalidate();
        self.mui.clear_auto_confirmation();
        let stamp = self.auto_catalog_gate.stamp();
        let tx = self.models_tx.clone();
        let base = self.base_url.clone();
        self.spawn_read(tx, move || gateway::fetch_models_with_auto_proof(&base).map(|(rows, complete)| (rows, complete, stamp)));
    }

    /// 自动路由排除名单的文件真值（按 mtime 缓存，一次点击只读一次）。
    ///
    /// 【不要改回 `self.config.exclude_models`】写下去的是 `config.yaml`，
    /// 而 `/admin/config` 给的是网关内存态，最多滞后 10s（watcher 重载周期）。
    /// 用内存态绑开关 → 点完弹回旧值 → 用户报「开关点不动」。
    fn exclude_file(&mut self) -> Option<Vec<String>> {
        let port = config_io::auto_file_target_port(&self.base_url);
        if port.is_none() || !self.svc.owned_core_target().is_some_and(|target| Some(target.port) == port)
            || self.svc.dir.as_path() != self.io.dir()
        {
            self.exclude_loaded = false;
            self.exclude_err = Some("Auto editing requires the selected Console-owned local Core".into());
            return None;
        }
        let mtime = std::fs::metadata(self.io.config_path())
            .ok().and_then(|m| m.modified().ok());
        if !self.exclude_loaded || mtime != self.exclude_mtime {
            match self.io.read_exclude_models_for_target(&self.base_url) {
                Ok(v) if mtime.is_some() => { self.exclude = v; self.exclude_err = None; }
                Ok(_) => { self.exclude_err = Some("Unable to inspect local config.yaml".into()); }
                Err(e) => { self.exclude_err = Some(e); }
            }
            self.exclude_mtime = mtime;
            self.exclude_loaded = true;
        }
        self.exclude_err.is_none().then(|| self.exclude.clone())
    }

    fn spawn_analytics(&mut self) {
        if self.analytics_loading { return; }
        self.fetch_attempts.insert("analytics", Instant::now());
        self.analytics_loading = true;
        let tx = self.analytics_tx.clone();
        let base = self.base_url.clone();
        self.spawn_read(tx, move || gateway::fetch_analytics(&base));
    }

    fn spawn_config(&mut self) {
        if self.config_loading { return; }
        self.fetch_attempts.insert("config", Instant::now());
        self.config_loading = true;
        let tx = self.config_tx.clone();
        let base = self.base_url.clone();
        self.spawn_read(tx, move || gateway::fetch_config(&base));
    }

    /// R49：拉取渠道规则库（后台线程，结果落 sui.rules）。
    fn spawn_rules(&mut self) {
        if self.sui.rules_loading { return; }
        self.fetch_attempts.insert("rules", Instant::now());
        self.sui.rules_loading = true;
        let tx = self.rules_tx.clone();
        let base = self.base_url.clone();
        self.spawn_read(tx, move || gateway::fetch_provider_rules(&base));
    }

    fn spawn_strategy(&mut self) {
        if self.strategy_loading || self.strategy_write_busy { return; }
        self.fetch_attempts.insert("strategy", Instant::now());
        self.strategy_loading = true;
        let tx = self.strategy_tx.clone();
        let base = self.base_url.clone();
        self.spawn_read(tx, move || gateway::fetch_strategy(&base));
    }

    fn spawn_usage(&mut self) {
        if self.usage_loading { self.usage_pending = true; return; }
        self.usage_pending = false;
        self.fetch_attempts.insert("usage", Instant::now());
        self.usage_loading = true;
        let tx = self.usage_tx.clone();
        let base = self.base_url.clone();
        let range = self.dash_range;
        self.spawn_read(tx, move || gateway::fetch_usage(&base, range));
    }

    /// 拉取 RTK 压缩累计统计（/admin/keys → rtk_totals）。harbor 0.3.0 起有；
    /// 旧网关 404/缺字段 → Ok(None)，仪表盘不画卡。
    fn spawn_rtk(&mut self) {
        self.rtk.force(&self.base_url, gateway::fetch_rtk);
    }

    /// 拉一轮日志。`reset` 为真时先清游标（从头取）。
    fn spawn_logs(&mut self, reset: bool) {
        if reset {
            self.logs.reset();
            // Coalesce changing filters while an older request is in flight.
            self.logs.pending_reset = self.logs.loading;
        }
        if self.logs.loading {
            return;
        }
        self.logs.pending_reset = false;
        self.logs.loading = true;
        self.logs.last_attempt = Some(Instant::now());
        let q = self.logs.query();
        let tx = self.logs_tx.clone();
        let base = self.base_url.clone();
        self.spawn_read(tx, move || gateway::fetch_logs(&base, &q));
    }

    fn spawn_traces(&mut self) {
        if !self.trace_receipt_gate.begin(&mut self.trace) {
            return;
        }
        let tx = self.trace_tx.clone();
        let base = self.base_url.clone();
        self.spawn_read(tx, move || gateway::fetch_traces(&base, trace_page::TRACE_LIMIT));
    }

    /// 应用策略调整（PUT /admin/routing/strategy）
    fn spawn_strategy_put(&mut self, body: serde_json::Value) {
        if !self.conn_ok || self.strategy_loading || self.strategy_write_busy || self.strategy_err.is_some() || self.strategy.is_none() {
            return;
        }
        self.strategy_write_busy = true;
        let tx = self.strategy_put_tx.clone();
        let base = self.base_url.clone();
        self.spawn_read(tx, move || gateway::put_strategy(&base, body));
    }

    /// 诊断链路(㉖):只读重放路由判定
    fn spawn_diagnostics(&mut self, model: String) {
        if self.trace.diag_loading { return; }
        self.trace.diag_loading = true;
        self.trace.diag_err = None;
        self.trace.diag = None;
        let tx = self.diag_tx.clone();
        let base = self.base_url.clone();
        self.spawn_read(tx, move || gateway::fetch_diagnostics(&base, &model));
    }

    /// 拉取兜底规则(㉖)
    fn spawn_fallbacks(&mut self) {
        self.fb.load_archive(&self.base_url);
        if self.fb.loading || self.fb.saving {
            return;
        }
        self.fb.loading = true;
        self.fb.last_attempt = Some(Instant::now());
        self.fb.err = None;
        let tx = self.fb_tx.clone();
        let base = self.base_url.clone();
        self.spawn_read(tx, move || gateway::fetch_fallbacks(&base));
    }

    /// 保存兜底规则整表(㉖)
    fn spawn_fallbacks_put(&mut self) {
        if !self.fb.loaded || self.fb.loading || self.fb.saving { return; }
        self.fb.saving = true;
        self.fb.saved = None;
        self.fb.err = None;
        let rows: Vec<(String, Vec<gateway::FallbackAlias>)> = self
            .fb
            .rows
            .iter()
            .map(|r| (r.trigger.clone(), r.chain.clone()))
            .collect();
        let tx = self.fb_put_tx.clone();
        let base = self.base_url.clone();
        std::thread::spawn(move || {
            let _ = tx.send(gateway::put_fallbacks(&base, &rows));
        });
    }

    /// Revalidate visible data after an interruption, without losing cached
    /// values, pending mutations, or the user's paused log/trace selections.
    fn refresh_after_reconnect(&mut self) {
        self.kui.close_quota_scope();
        self.kui.leave_local_editor();
        self.rtu.leave_local_editor();
        self.aui.reset_context_inspector();
        self.fetch_attempts.clear();
        self.usage_receipt_gate.on_reconnect(self.usage_loading);
        self.usage_history.retry_now();
        self.aui.retry_overview();
        self.reset_auto_catalog();
        self.fb.last_attempt = None;
        self.logs.last_attempt = None;
        self.trace_receipt_gate.on_reconnect(&mut self.trace);
        self.en.retry_now();
        self.tasks.retry_now();
        self.rtk.retry_now();
        self.radar.data.retry_now();
        self.ana.retry_now();
        self.circ.retry_now();
        self.depl.retry_now();
        self.att.retry_now();
        self.errs.retry_now();
        self.rt.retry_now();
        self.rtg.retry_now();
        self.hot.retry_now();
        self.mdm.retry_now();
        self.mds.retry_now();
        self.mdf.retry_now();
    }

    /// 换地址后清空所有缓存
    fn invalidate(&mut self) {
        self.aui.reset_context_inspector();
        // A response already in flight for the previous gateway must never
        // populate the current gateway's state or clipboard.
        (self.act_tx, self.act_rx) = std::sync::mpsc::channel();
        (self.copy_tx, self.copy_rx) = std::sync::mpsc::channel();
        (self.export_tx, self.export_rx) = std::sync::mpsc::channel();
        (self.detail_tx, self.detail_rx) = std::sync::mpsc::channel();
        (self.picker_tx, self.picker_rx) = std::sync::mpsc::channel();
        (self.models_tx, self.models_rx) = std::sync::mpsc::channel();
        (self.model_op_tx, self.model_op_rx) = std::sync::mpsc::channel();
        self.model_op_busy = false;
        (self.manual_save_tx, self.manual_save_rx) = std::sync::mpsc::channel();
        self.pending_model_save = PendingModelSave::default();
        (self.analytics_tx, self.analytics_rx) = std::sync::mpsc::channel();
        (self.config_tx, self.config_rx) = std::sync::mpsc::channel();
        (self.strategy_tx, self.strategy_rx) = std::sync::mpsc::channel();
        (self.strategy_put_tx, self.strategy_put_rx) = std::sync::mpsc::channel();
        (self.fb_tx, self.fb_rx) = std::sync::mpsc::channel();
        (self.fb_put_tx, self.fb_put_rx) = std::sync::mpsc::channel();
        (self.diag_tx, self.diag_rx) = std::sync::mpsc::channel();
        (self.usage_tx, self.usage_rx) = std::sync::mpsc::channel();
        (self.logs_tx, self.logs_rx) = std::sync::mpsc::channel();
        (self.trace_tx, self.trace_rx) = std::sync::mpsc::channel();
        (self.rules_tx, self.rules_rx) = std::sync::mpsc::channel();
        self.snapshot = None;
        self.conn_ok = false;
        self.conn_err = None;
        self.connection = ConnectionNotice::default();
        self.last_ok_at = None;
        self.rtk.clear();
        self.trace = trace_page::TraceState::default();
        self.trace_receipt_gate = TraceReceiptGate::default();
        self.live_flow = ui::live_flow_page::LiveUi::default();
        self.fb = strategy_page::FallbacksState::default();
        self.en.clear();
        self.tasks.clear();
        self.en_dirty = false;
        self.sui.rules = None;
        self.sui.rules_draft.clear();
        self.sui.rules_loading = false;
        self.sui.rules_failed = false;
        self.kui = {
            // Retire all previous endpoint scopes, but keep the exact pending
            // quota worker until it settles. A new endpoint must not race it
            // or receive its completion.
            let mut quota=std::mem::take(&mut self.kui.quota);
            quota.close();
            let mut keys = KeysUi::default();
            keys.quota=quota;
            keys.io = self.io.clone();
            keys.list_mode = self.kui.list_mode;
            keys
        };
        self.mui = models_page::ModelsUi::default();
        self.rtu = routes_page::RoutesUi { io: self.io.clone(), ..Default::default() };
        self.exclude_loaded = false;
        self.exclude_mtime = None;
        self.exclude.clear();
        self.exclude_err = None;
        self.sui.leave_agent_editor();
        self.radar = ui::radar_page::RadarUi::default();
        self.models = None;
        self.models_loading = false;
        self.models_err = None;
        self.models_refreshed_at = None;
        self.auto_catalog_gate.invalidate();
        self.analytics = None;
        self.analytics_loading = false;
        self.aui.reset_metadata();
        self.aui.reset_overview();
        self.config = None;
        self.config_loading = false;
        self.strategy = None;
        self.strategy_loading = false;
        self.strategy_err = None;
        self.strategy_write_busy = false;
        self.spui.draft = None;
        self.spui.active_preset = None;
        self.usage = None;
        self.usage_err = None;
        self.usage_loaded_at = None;
        self.usage_loading = false;
        self.usage_pending = false;
        self.usage_receipt_gate = UsageReceiptGate::default();
        self.usage_history.clear();
        self.fetch_attempts.clear();
        self.logs.reset();
        self.logs.loading = false;
        self.logs.pending_reset = false;
        self.logs.last_attempt = None;
        self.logs.last_poll = None;
        self.logs.err = None;
        self.logs.counts = [0; 4];
        self.logs.capacity = 0;
        self.pui.reset();
        self.ana.clear();
        self.circ.clear();
        self.circuit_action_rx = None;
        self.depl.clear();
        self.att.clear();
        self.errs.clear();
        self.rt.clear();
        self.rtg.clear();
        self.hot.clear();
        self.mdm.clear();
        self.mds.clear();
        self.mdf.clear();
    }
}

impl eframe::App for App {
    #[cfg(windows)]
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if let Some(receipt) = &mut self.update_paint { receipt.process_render_event(ctx); }
    }
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if self.svc.core_install_busy() && ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
        playground_page::tick(&ctx, &mut self.pui);
        self.sui.updater.tick(&ctx);

        // 后端服务存活：本地端口探测很便宜，但内部按 1.5s 节流，别每帧连一次
        let service_was_busy = self.svc.busy();
        self.svc.scan(false);
        let auto_core_version = kernel::updater::fresh_core_version(
            self.snapshot.as_deref().map(|s| s.version.as_str()),
            self.conn_ok,
            self.last_ok_at.map(|t| t.elapsed()),
            Duration::from_secs(self.poll_secs.saturating_add(6)),
        );
        self.sui.updater.tick_core_auto(&ctx, auto_core_version, &mut self.svc);
        if self.svc.local {
            ctx.request_repaint_after(Duration::from_millis(if self.svc.busy() || self.svc.core_recovery_pending() || self.svc.starting.is_some() { 200 } else { 1500 }));
        }
        if let Some(result) = self.svc.msg.take() {
            // An outstanding status request may belong to the process before restart.
            if service_was_busy && result.is_ok() {
                let repaint_ctx = ctx.clone();
                let repaint = kernel::repaint::repaint_fn(move || repaint_ctx.request_repaint());
                (self.cmd_tx, self.snap_rx, self.heartbeat_rx) = gateway::spawn_poller(repaint, self.base_url.clone(), self.poll_secs);
                self.invalidate();
            } else {
                // A readiness warning or failed operation is not an address change.
                // Retain the last valid runtime snapshot while rechecking.
                let _ = self.cmd_tx.send(Cmd::Refresh);
            }
            self.toast = Some(match result {
                Ok(m) => (m, theme::AMBER, Instant::now()),
                Err(e) => (e, theme::RED, Instant::now()),
            });
        }

        // ── 数据落地 ──
        while let Ok(s) = self.snap_rx.try_recv() {
            self.connection.observe(&s);
            self.svc.observe_api(s.ok);
            if s.ok {
                self.kui.observe_key_snapshot(&s);
                let recovered = !self.conn_ok;
                self.snapshot = Some(std::sync::Arc::new(s));
                self.conn_ok = true;
                self.conn_err = None;
                self.last_ok_at = Some(Instant::now());
                if recovered { self.refresh_after_reconnect(); }
            } else {
                self.conn_ok = false;
                self.conn_err = s.error.clone();
            }
        }
        while let Ok(h) = self.heartbeat_rx.try_recv() {
            // An older heartbeat failure must not override a newer valid status.
            if self.last_ok_at.is_some_and(|t| t > h.started) && h.live != Some(true) {
                continue;
            }
            let previous_live = self.connection.live;
            if self.connection.observe_heartbeat(&h) {
                // A public heartbeat failure cannot invalidate a valid authenticated status.
                // Ask the management worker to confirm before changing connection state.
                let _ = self.cmd_tx.send(Cmd::Refresh);
            } else if h.live == Some(true) && previous_live != Some(true) && !self.conn_ok {
                // HTTP recovered, but authentication must still be confirmed.
                let _ = self.cmd_tx.send(Cmd::Refresh);
            }
        }
        while let Ok(r) = self.strategy_rx.try_recv() {
            self.strategy_loading = false;
            match r {
                Ok(v) => {
                    self.spui.accept_refresh(self.strategy.as_ref(), &v);
                    self.strategy = Some(v);
                    self.strategy_err = None;
                }
                Err(e) => {
                    self.spui.draft = None;
                    self.strategy_err = Some(e.clone());
                    self.toast = Some((e, theme::RED, Instant::now()));
                }
            }
        }
        while let Ok(r) = self.strategy_put_rx.try_recv() {
            self.strategy_write_busy = false;
            match r {
                Ok(_) => self.toast = Some((i18n::t("策略已应用").into(), theme::GREEN, Instant::now())),
                Err(e) => {
                    self.strategy_err = Some(e.clone());
                    self.toast = Some((e, theme::RED, Instant::now()));
                }
            }
            self.spawn_strategy();
        }
        while let Ok(r) = self.fb_rx.try_recv() {
            self.fb.loading = false;
            self.fb.loaded = true;
            match r {
                Ok(rows) => {
                    self.fb.rows = rows
                        .into_iter()
                        .map(|(trigger, chain)| strategy_page::FallbackRow {
                            trigger,
                            chain,
                        })
                        .collect();
                    self.fb.reconcile_archive();
                    self.fb.err = None;
                }
                Err(e) => {
                    self.fb.loaded = false;
                    self.fb.err = Some(e);
                }
            }
        }
        while let Ok(r) = self.fb_put_rx.try_recv() {
            self.fb.saving = false;
            match r {
                Ok(()) => {
                    self.fb.saved = Some(i18n::t("运行态规则已回读确认").into());
                    self.toast = Some((i18n::t("运行态规则已回读确认").into(), theme::GREEN, Instant::now()));
                    self.spawn_fallbacks();
                }
                Err(e) => {
                    self.fb.saved = None;
                    self.fb.err = Some(e);
                    self.toast = Some((format!("{}: {}", i18n::t("兜底规则保存失败"), self.fb.err.as_deref().unwrap_or_default()), theme::RED, Instant::now()));
                    // A failed confirmation may still have applied; reload before further edits.
                    self.fb.loaded = false;
                    self.spawn_fallbacks();
                }
            }
        }
        while let Ok(r) = self.diag_rx.try_recv() {
            self.trace.diag_loading = false;
            match r {
                Ok(v) => {
                    self.trace.diag = Some(v);
                    self.trace.diag_err = None;
                }
                Err(e) => {
                    self.trace.diag = None;
                    self.trace.diag_err = Some(e);
                }
            }
        }
        if let Some(result) = self.kui.poll_key_switch() {
            if let Some(snapshot) = self.snapshot.as_deref() {
                self.kui.observe_key_snapshot(snapshot);
            }
            self.toast = Some(match result {
                Ok((msg, color)) => (msg, color, Instant::now()),
                Err(msg) => (msg, theme::RED, Instant::now()),
            });
            // Refresh even on rejection; the server may have acted before a transport or disk error.
            let _ = self.cmd_tx.send(Cmd::Refresh);
            (self.models_tx, self.models_rx) = std::sync::mpsc::channel();
            self.models_loading = false;
            self.spawn_models();
        }
        while let Ok(r) = self.act_rx.try_recv() {
            apply_operation_notice(&mut self.toast,&mut self.en_dirty,NoticeScope::Runtime,r);
        }
        while let Ok(receipt) = self.manual_save_rx.try_recv() {
            self.pending_model_save.apply(&receipt);
            match receipt.result {
                Ok(()) => {
                    self.toast = Some((i18n::t("网关已确认状态落盘").into(), theme::GREEN, Instant::now()));
                    self.en_dirty = true;
                }
                Err(e) => self.toast = Some((e, theme::RED, Instant::now())),
            }
        }
        // R49 规则库拉取结果落地
        while let Ok(r) = self.rules_rx.try_recv() {
            if let Err(e) = self.sui.finish_rules(r) {
                self.toast = Some((e, theme::RED, Instant::now()));
            }
        }
        // 写操作落地后重拉启用集，保证开关与网关真实状态一致
        if self.en_dirty {
            self.en_dirty = false;
            let base = self.base_url.clone();
            self.en.force(&base, gateway::fetch_enabled_models);
            self.spawn_models();
        }
        while let Ok(full_key) = self.copy_rx.try_recv() {
            ctx.copy_text(full_key);
            self.toast = Some((
                i18n::t("已复制完整密钥到剪贴板").into(),
                theme::GREEN,
                Instant::now(),
            ));
        }
        while let Ok(r) = self.export_rx.try_recv() {
            if let Some(ex) = &mut self.kui.exporting {
                ex.loading = false;
                match r {
                    Ok(s) => ex.raw = serde_json::from_str(&s).ok(),
                    Err(e) => ex.status = Some((false, e)),
                }
            }
        }
        while let Ok(r) = self.detail_rx.try_recv() {
            if let Some(d) = &mut self.kui.detail {
                d.loading = false;
                match r {
                    Ok(v) => d.data = Some(v),
                    Err(e) => self.toast = Some((e, theme::RED, Instant::now())),
                }
            }
        }
        while let Ok(m) = self.picker_rx.try_recv() {
            match m {
                keys_page::PickerMsg::Rows(request_id, r) => {
                    if let Some(pk) = &mut self.kui.picker {
                        if pk.request_id != request_id { continue; }
                        pk.loading = false;
                        match r {
                            Ok(v) => {
                                let prov = pk.provider.clone();
                                let mut rows: Vec<keys_page::PickerRow> = v["models"]
                                    .as_array()
                                    .map(|a| {
                                        a.iter()
                                            .filter_map(|m| {
                                                let model = m["model"].as_str()?;
                                                let enabled = m["enabled"].as_bool().unwrap_or(false);
                                                Some(keys_page::PickerRow {
                                                    model: model.to_string(),
                                                    status: m["overall_status"]
                                                        .as_str()
                                                        .unwrap_or("unknown")
                                                        .to_string(),
                                                    enabled,
                                                    checked: enabled,
                                                })
                                            })
                                            .collect()
                                    })
                                    .unwrap_or_default();
                                rows.sort_by(|a, b| a.model.cmp(&b.model));
                                pk.note = gateway::picker_note(&v, &prov);
                                pk.rows = rows;
                                pk.err = None;
                            }
                            Err(e) => pk.err = Some(e),
                        }
                    }
                }
                keys_page::PickerMsg::Applied(r) => {
                    self.kui.picker_applying = false;
                    match r {
                        Ok(s) => self.toast = Some((s, theme::GREEN, Instant::now())),
                        Err(e) => self.toast = Some((e, theme::RED, Instant::now())),
                    }
                    // Discard any catalog fetched before the batch mutation completed.
                    (self.models_tx, self.models_rx) = std::sync::mpsc::channel();
                    self.models_loading = false;
                    self.spawn_models();
                    let base = self.base_url.clone();
                    self.en.force(&base, gateway::fetch_enabled_models);
                }
            }
        }
        while let Ok(r) = self.model_op_rx.try_recv() {
            self.model_op_busy = false;
            self.toast = Some(match r {
                Ok((msg, gateway::GatePersistence::AppliedNotSaved)) => {
                    self.pending_model_save.mark_unsaved();
                    (format!("{} · {}", msg, i18n::t(UNSAVED_MODEL_GATE)), theme::AMBER, Instant::now())
                }
                Ok((msg, _)) => (msg, theme::GREEN, Instant::now()),
                Err(e) => (e, theme::RED, Instant::now()),
            });
            // A pre-mutation request cannot be used to confirm the new state.
            (self.models_tx, self.models_rx) = std::sync::mpsc::channel();
            self.models_loading = false;
            self.spawn_models();
            self.en.force(&self.base_url, gateway::fetch_enabled_models);
        }
        self.sync_auto_catalog_owner();
        while let Ok(r) = self.models_rx.try_recv() {
            self.models_loading = false;
            match r {
                Ok((v, complete, stamp)) => {
                    if self.auto_catalog_gate.accept(stamp, complete) {
                        self.models = Some(std::sync::Arc::new(v)); self.models_err = None;
                    }
                }
                Err(e) => self.models_err = Some(e),
            }
        }
        while let Ok(r) = self.analytics_rx.try_recv() {
            self.analytics_loading = false;
            match r {
                Ok(v) => { self.analytics = Some(v); self.aui.metadata_loaded(); }
                Err(e) => { self.aui.metadata_failed(e.clone()); self.toast = Some((e, theme::RED, Instant::now())); }
            }
        }
        while let Ok(r) = self.config_rx.try_recv() {
            self.config_loading = false;
            match r {
                Ok(v) => self.config = Some(v),
                Err(e) => self.toast = Some((e, theme::RED, Instant::now())),
            }
        }
        while let Ok(r) = self.usage_rx.try_recv() {
            self.usage_loading = false;
            match self.usage_receipt_gate.finish(self.usage_pending) {
                UsageReceiptAction::RefreshQueued => {
                    self.spawn_usage();
                    continue;
                }
                UsageReceiptAction::Discard => {
                    // Recovery already made the read due. Leave the last
                    // confirmed data/error/age unchanged; visible Dashboard
                    // polling will start the next read, not a hidden page.
                    continue;
                }
                UsageReceiptAction::Apply => {}
            }
            match r {
                Ok(v) => {
                    self.usage = Some(v);
                    self.usage_loaded_at = Some(Instant::now());
                    self.usage_err = None;
                }
                Err(e) => self.usage_err = Some(e),
            }
        }
        self.rtk.poll();
        self.usage_history.poll();
        self.aui.poll_overview();
        while let Ok(r) = self.logs_rx.try_recv() {
            self.logs.loading = false;
            if self.logs.pending_reset {
                // Ignore the previous filter's result and request the latest filter once.
                self.logs.pending_reset = false;
                self.spawn_logs(false);
                continue;
            }
            match r {
                Ok(v) if self.logs.next_id > 0 && v.next_id < self.logs.next_id => {
                    // A restarted gateway may have returned no rows for the old
                    // cursor. Re-read from zero rather than skipping new startup logs.
                    self.spawn_logs(true);
                }
                Ok(v) => self.logs.apply(v),
                Err(e) => self.logs.err = Some(e),
            }
        }
        while let Ok(r) = self.trace_rx.try_recv() {
            self.trace_receipt_gate.finish(&mut self.trace, r);
        }

        // ── Fetcher 数据落地 ──
        self.radar.data.set_repaint(self.repaint.clone());
        self.radar.data.poll();
        if self.page == Page::Radar {
            if !self.radar.attempted {
                self.radar.refresh(&self.base_url);
            } else {
                self.radar.data.ensure(&self.base_url, gateway::fetch_radar);
            }
            if self.radar.data.loading { ctx.request_repaint_after(Duration::from_millis(100)); }
        }
        self.ana.poll();
        self.circ.poll();
        if let Some(rx) = &self.circuit_action_rx {
            let result = match rx.try_recv() {
                Ok(result) => Some(result),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => Some(Err("Circuit operation result unknown; refresh before retrying".into())),
                Err(std::sync::mpsc::TryRecvError::Empty) => None,
            };
            if let Some(result) = result {
                self.circuit_action_rx = None;
                self.toast = Some(match result {
                    Ok(()) => (i18n::t("熔断器已更新").into(), theme::GREEN, Instant::now()),
                    Err(e) => (e, theme::RED, Instant::now()),
                });
                // This read is requested only after the mutation result.
                self.circ.force(&self.base_url, gateway::fetch_circuits);
            }
        }
        self.en.poll();
        self.tasks.poll();
        self.depl.poll();
        self.att.poll();
        self.errs.poll();
        self.rt.poll();
        self.rtg.poll();
        self.hot.poll();
        self.mdm.poll();
        self.mds.poll();
        self.mdf.poll();

        // ── 按需拉取 ──
        if self.conn_ok {
            match self.page {
                Page::Models | Page::Playground => {
                    if !self.models_loading && self.fetch_due("models", 30) {
                        self.spawn_models();
                    }
                    if self.page == Page::Models {
                        if !self.strategy_loading && self.fetch_due("strategy", 30) { self.spawn_strategy(); }
                        self.en.ensure(&self.base_url, gateway::fetch_enabled_models);
                        if !self.config_loading && self.fetch_due("config", 30) { self.spawn_config(); }
                    }
                }
                Page::Analytics => {
                    match self.aui.tab {
                        0 => {
                            self.usage_history.ensure_analytics(&self.base_url);
                        }
                        1 => { self.tasks.ensure(&self.base_url, gateway::fetch_tasks); }
                        4 => {} // No automatic context diagnostic request.
                        5 => { self.aui.ensure_overview(&self.base_url); self.circ.ensure(&self.base_url,gateway::fetch_circuits); if !self.analytics_loading && self.fetch_due("analytics",30) { self.spawn_analytics(); } }
                        _ => {
                            if !self.analytics_loading && self.fetch_due("analytics", 30) { self.spawn_analytics(); }
                        }
                    }
                }
                Page::Settings => {
                    if !self.config_loading && self.fetch_due("config", 30) { self.spawn_config(); }
                }
                Page::Strategy => {
                    if !self.strategy_loading && self.fetch_due("strategy", 30) { self.spawn_strategy(); }
                }
                Page::Dashboard => {
                    self.circ.ensure(&self.base_url, gateway::fetch_circuits);
                    if !self.usage_loading && self.fetch_due("usage", 30) { self.spawn_usage(); }
                    self.usage_history.ensure_dashboard(&self.base_url, self.heat_range);
                    if self.dash_range == gateway::DashboardRange::Day && self.heat_range != gateway::HeatRange::Day {
                        self.usage_history.hours.ensure(&self.base_url,gateway::fetch_usage_hours);
                    }
                }
                Page::Reliability => {
                    let base = self.base_url.clone();
                    match self.rui.tab {
                        0 => { self.ana.ensure(&base, gateway::fetch_analysis); }
                        1 => { self.circ.ensure(&base, gateway::fetch_circuits); }
                        2 => { self.depl.ensure(&base, gateway::fetch_deployments); }
                        _ => {
                            self.att.ensure(&base, gateway::fetch_attempts);
                            self.errs.ensure(&base, gateway::fetch_errors);
                        }
                    }
                }
                Page::Routes if !self.rtu.local_editor_active() => {
                    let base = self.base_url.clone();
                    self.rt.ensure(&base, gateway::fetch_routes);
                    self.rtg.ensure(&base, gateway::fetch_groups);
                    self.hot.ensure(&base, gateway::fetch_hot_reload);
                    self.circ.ensure(&base, gateway::fetch_circuits);
                }
                Page::Metadata => {
                    let base = self.base_url.clone();
                    self.mdm.ensure(&base, gateway::fetch_meta_models);
                    self.mds.ensure(&base, gateway::fetch_sync);
                    self.mdf.ensure(&base, gateway::fetch_families);
                }
                _ => {}
            }
        }

        // ── 日志页：每 2 秒增量拉一轮（游标）──
        if self.page == Page::Logs && self.conn_ok && !self.logs.paused {
            let due = self
                .logs
                .last_attempt
                .map(|t| t.elapsed() >= Duration::from_secs(2))
                .unwrap_or(true);
            if due && !self.logs.loading {
                self.spawn_logs(false);
            }
            ctx.request_repaint_after(Duration::from_millis(500));
        }

        // ── 请求轨迹页：每 3 秒自动重拉（数据活起来，兜底/新请求自动出现）──
        if self.page == Page::Trace && self.conn_ok && !self.trace.paused && self.trace.tab != 2 {
            let due = self
                .trace
                .last_poll
                .map(|t| t.elapsed() >= Duration::from_secs(3))
                .unwrap_or(true);
            if due && !self.trace.loading {
                self.spawn_traces();
            }
        }

        // The navigation indicator describes authenticated /admin/status data,
        // not inference success, a public heartbeat, or a fresh page cache.
        let status_age = self.last_ok_at.map(|t| t.elapsed());
        let fresh_for = Duration::from_secs(self.poll_secs.saturating_add(6));
        if let Some(age) = status_age.filter(|age| self.conn_ok && *age < fresh_for) {
            // One wake when the display becomes stale, even if the remote poller stalls.
            ctx.request_repaint_after(fresh_for - age + Duration::from_millis(1));
        }
        let status = ToolbarStatus::current(self.conn_ok, status_age, fresh_for, &self.connection);
        let alerts = provider_alerts(self.snapshot.as_deref(), self.conn_ok && status_age.is_some_and(|age| age < fresh_for));
        let nav = show_navigation(ui, self.page, &status, alerts);
        if let Some(page) = nav.page {
            self.page = page;
            if page == Page::Analytics {
                self.aui.tab = 5;
            }
        }
        if nav.change_language {
            let next = i18n::lang().next();
            i18n::set_lang(next);
            let _ = kernel::store::settings::save_lang(next);
            ctx.request_repaint();
        }
        if nav.inspect_connection {
            self.connection.open = true;
        }
        if nav.refresh {
            let _ = self.cmd_tx.send(Cmd::Refresh);
            match self.page {
                Page::Dashboard => {
                    self.spawn_usage();
                    self.usage_history.force_dashboard(&self.base_url, self.heat_range);
                    if self.dash_range == gateway::DashboardRange::Day && self.heat_range != gateway::HeatRange::Day {
                        self.usage_history.hours.force(&self.base_url,gateway::fetch_usage_hours);
                    }
                    self.spawn_rtk();
                    self.circ.force(&self.base_url, gateway::fetch_circuits);
                }
                Page::Radar => self.radar.refresh(&self.base_url),
                Page::Models => {
                    self.spawn_models();
                    let base = self.base_url.clone();
                    self.en.force(&base, gateway::fetch_enabled_models);
                }
                Page::Analytics => self.refresh_analytics_tab(),
                Page::Logs => self.spawn_logs(true),
                Page::Trace if self.trace.tab != 2 => self.spawn_traces(),
                Page::Settings => self.spawn_config(),
                Page::Strategy => self.spawn_strategy(),
                Page::Reliability => self.refresh_reliability_tab(),
                Page::Routes if !self.rtu.local_editor_active() => {
                    let base = self.base_url.clone();
                    self.rt.force(&base, gateway::fetch_routes);
                    self.rtg.force(&base, gateway::fetch_groups);
                    self.hot.force(&base, gateway::fetch_hot_reload);
                    self.circ.force(&base, gateway::fetch_circuits);
                }
                Page::Metadata => {
                    let base = self.base_url.clone();
                    self.mdm.force(&base, gateway::fetch_meta_models);
                    self.mds.force(&base, gateway::fetch_sync);
                    self.mdf.force(&base, gateway::fetch_families);
                }
                _ => {}
            }
        }
        if self.titled != Some(self.page) {
            self.titled = Some(self.page);
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(format!(
                "Agent Harbor Console — {}",
                nav_label(self.page)
            )));
        }

        show_pending_model_save(ui, &self.pending_model_save);
        show_footer(
            ui,
            &self.base_url,
            self.snapshot.as_ref().map(|s| s.version.as_str()),
            self.poll_secs,
            self.toast.as_ref().map(|(msg, color, _)| (msg.as_str(), *color)),
        );

        // A dismissible connection window is independent of page navigation.
        if !self.conn_ok {
            let (retry, settings) = connection_overlay(&ctx, &mut self.connection, &self.base_url, self.conn_err.as_deref());
            if retry { let _ = self.cmd_tx.send(Cmd::Refresh); }
            if settings { self.page = Page::Settings; }
            let age = self.last_ok_at.map(|t| t.elapsed().as_secs());
            let (label, _) = self.connection.label();
            keys_page::offline_banner(ui, label, self.conn_err.as_deref().unwrap_or(i18n::t("等待首次响应")), age);
        }
        // File-only drafts never survive leaving the explicit Keys editor.
        if self.page != Page::Keys || !self.conn_ok { self.kui.close_quota_scope(); }
        if self.page != Page::Keys { self.kui.leave_local_editor(); }
        if self.page != Page::Routes { self.rtu.leave_local_editor(); }
        if self.page != Page::Settings { self.sui.leave_agent_editor(); }
        // Without any validated snapshot, do not render invented zero counts
        // or enable runtime operations. Offline configuration remains accessible.
        if self.snapshot.is_none() && !self.page.file_backed() && self.page != Page::Radar {
            ui.add_space(18.0);
            ui.label(i18n::t("尚未取得网关运行数据"));
            if widgets::outline_button(ui, i18n::t("进入设置")).clicked() { self.page = Page::Settings; }
            #[cfg(windows)]
            if let Some(receipt) = &mut self.update_paint { receipt.finished_root_ui(&ctx); }
            return;
        }
        // Share the immutable snapshot for a frame instead of deep-copying all keys.
        let snap = self.snapshot.clone().unwrap_or_default();

        match self.page {
            Page::Radar => {
                use ui::radar_page::RadarAction as R;
                let busy = self.kui.picker.is_some() || self.kui.picker_applying || self.model_op_busy
                    || self.kui.adding.is_some() || self.kui.add_provider.is_some() || self.kui.edit_provider.is_some();
                match ui::radar_page::show(ui, &mut self.radar, self.conn_ok, busy) {
                    R::None => {}
                    R::Refresh => self.radar.refresh(&self.base_url),
                    R::OpenKeysForLocalConfig => {
                        // A selected gateway Radar row cannot select a local
                        // provider or credential file by coincidence of name.
                        self.kui.leave_local_editor();
                        self.kui.search.clear();
                        self.kui.filter = 0;
                        self.page = Page::Keys;
                        self.toast = Some((if i18n::is_zh() {
                            "请点击“管理本机凭据”，核对本机存储目标后重新选择渠道。".into()
                        } else {
                            "Open Manage local credentials, verify the local storage target and reselect the provider.".into()
                        }, theme::AMBER, Instant::now()));
                    }
                    R::ManageKeys(name) => {
                        self.kui.leave_local_editor();
                        self.kui.focus_provider(&name);
                        self.page = Page::Keys;
                    }
                    R::ManageModels(name) if self.conn_ok && self.radar.data.err.is_none() && !self.radar.data.loading => {
                        self.mui.focus_provider_deployments(name);
                        self.page = Page::Models;
                        self.spawn_models();
                    }
                    R::ManageModels(_) => {}
                }
            }
            Page::Dashboard => {
                // RTK 统计只在进页第一次拉（计数累计慢变，随快照轮询刷新足够）
                if self.conn_ok {
                    self.rtk.ensure(&self.base_url, gateway::fetch_rtk);
                }
                let live_preview = if self.conn_ok {
                    self.live_flow.dashboard_preview(ui.ctx(), &self.base_url)
                } else { None };
                let (refresh, range_changed, heat_changed) = dashboard_page::show_with_live(
                    ui,
                    &snap,
                    self.usage.as_ref(),
                    &self.usage_history,
                    self.usage_loading,
                    self.usage_err.as_deref(),
                    self.usage_loaded_at,
                    self.conn_err.as_deref(),
                    self.circ.value.as_ref(),
                    &mut self.dash_range,
                    &mut self.heat_range,
                    self.rtk.value.as_ref().and_then(|v| v.as_ref()),
                    live_preview,
                );
                if refresh || range_changed { self.spawn_usage(); }
                if refresh {
                    let _ = self.cmd_tx.send(Cmd::Refresh);
                    self.usage_history.force_dashboard(&self.base_url, self.heat_range);
                    if self.dash_range == gateway::DashboardRange::Day && self.heat_range != gateway::HeatRange::Day {
                        self.usage_history.hours.force(&self.base_url,gateway::fetch_usage_hours);
                    }
                    self.spawn_rtk();
                    self.circ.force(&self.base_url, gateway::fetch_circuits);
                } else if (heat_changed || range_changed) && self.conn_ok {
                    self.usage_history.ensure_dashboard(&self.base_url, self.heat_range);
                    if self.dash_range == gateway::DashboardRange::Day && self.heat_range != gateway::HeatRange::Day {
                        self.usage_history.hours.ensure(&self.base_url,gateway::fetch_usage_hours);
                    }
                }
            }
            Page::Keys => {
                keys_page::show(
                    ui,
                    &snap,
                    &self.base_url.clone(),
                    self.conn_ok,
                    &self.cmd_tx.clone(),
                    &self.act_tx.clone(),
                    &self.export_tx.clone(),
                    &self.copy_tx.clone(),
                    &self.detail_tx.clone(),
                    &self.picker_tx.clone(),
                    &mut self.kui,
                );
            }
            Page::Models => {
                let models = self.models.clone().unwrap_or_default();
                // 自动路由排除名单取**文件真值**（config.yaml），不是 /admin/config。
                // 见 `App::exclude_file` 的注释：/admin/config 是网关内存态，最多滞后 10s。
                let exclude = self.exclude_file();
                let cfg_dir = self.io.dir().to_string_lossy().into_owned();
                let act = models_page::show(
                    ui,
                    &models,
                    self.en.value.as_deref(),
                    exclude.as_deref(),
                    self.exclude_err.as_deref(),
                    self.conn_ok && self.auto_catalog_gate.ready(self.svc.auto_file_owner_generation()) && self.models_refreshed_at.is_some_and(|t| t.elapsed() < Duration::from_secs(30)),
                    self.conn_ok && self.models_refreshed_at.is_some_and(|t| t.elapsed() < Duration::from_secs(30)),
                    self.strategy.as_ref(),
                    self.models_loading,
                    self.model_op_busy || self.kui.picker_applying,
                    self.models_err.as_deref(),
                    &cfg_dir,
                    &mut self.mui,
                );
                match act {
                    models_page::ModelsAction::None => {}
                    models_page::ModelsAction::Refresh => {
                        self.exclude_loaded = false;
                        self.reset_auto_catalog();
                        self.spawn_models();
                        let base = self.base_url.clone();
                        self.en.force(&base, gateway::fetch_enabled_models);
                    }
                    models_page::ModelsAction::Toggle(p, m, desired) => {
                        if self.conn_ok && !self.model_op_busy && !self.kui.picker_applying && !self.models_loading
                            && self.models_err.is_none() && self.models_refreshed_at.is_some_and(|t| t.elapsed() < Duration::from_secs(30))
                            && models_page::runtime_toggle_state(&models, &p, &m) == Some(!desired)
                        {
                            self.model_op_busy = true;
                            self.pending_model_save.mutation_started();
                            let tx = self.model_op_tx.clone();
                            let base = self.base_url.clone();
                            let repaint = ctx.clone();
                            std::thread::spawn(move || {
                                let r = gateway::set_model_enabled(&base, &p, &m, desired)
                                    .map(|persistence| (i18n::tf("已确认模型放行状态：{} / {} · {}", &[&p, &m, &if desired { i18n::t("已启用") } else { i18n::t("已停用") }]), persistence));
                                let _ = tx.send(r);
                                repaint.request_repaint();
                            });
                        }
                    }
                    models_page::ModelsAction::ToggleAuto(p, m, expected_excluded) => {
                        // The row must still refer to the selected gateway.
                        // Re-read and verify the same local file endpoint and
                        // exclusion scope immediately before the existing write.
                        if !self.conn_ok || self.model_op_busy || self.kui.picker_applying || self.models_loading
                            || self.models_err.is_some() || !self.auto_catalog_gate.ready(self.svc.auto_file_owner_generation())
                            || !self.models_refreshed_at.is_some_and(|t| t.elapsed() < Duration::from_secs(30))
                            || !self.models.as_ref().is_some_and(|rows| models_page::auto_entry_unambiguous(rows, &p, &m)
                                && rows.iter().any(|row| row.provider == p && row.model == m && row.reported_enabled == Some(true)))
                        {
                            let _ = self.act_tx.send(Err(i18n::t("模型状态未确认，请刷新后重试").into()));
                            return;
                        }
                        let io = self.io.clone();
                        let proof = config_io::auto_file_target_port(&self.base_url)
                            .ok_or_else(|| "Auto editing requires the direct local endpoint".to_owned())
                            .and_then(|port| self.auto_catalog_gate.stamp().generation
                                .ok_or_else(|| "Owned Core generation unavailable".to_owned())
                                .and_then(|generation| self.svc.verify_auto_file_owner(io.dir(), port, generation)));
                        match proof.and_then(|()| io.toggle_auto_exclude(&self.base_url, &p, &m, expected_excluded)) {
                            Ok(true) => {
                                let _ = self
                                    .act_tx
                                    .send(Ok(i18n::tf("已写入自动路由排除配置，待热加载：{} / {}", &[&p, &m])));
                            }
                            Ok(false) => {
                                let _ = self
                                    .act_tx
                                    .send(Ok(i18n::tf("已写入自动路由恢复配置，待热加载：{} / {}", &[&p, &m])));
                            }
                            Err(e) => {
                                let _ = self
                                    .act_tx
                                    .send(Err(i18n::tf("写 config.yaml 失败：{}", &[&e])));
                            }
                        }
                        // 文件已变：立刻让文件缓存失效，下一帧读到新值（开关不回弹）。
                        self.exclude_loaded = false;
                        self.exclude_err = None;
                        // 设置页那份 ConfigView 也重拉一次（它会滞后到网关热加载完）
                        self.config = None;
                    }
                }
            }
            Page::Playground => {
                let models = self.models.clone().unwrap_or_default();
                let base = self.base_url.clone();
                playground_page::show(ui, &models, &mut self.pui, &base);
            }
            Page::Reliability => {
                self.rui.circuit_writable = self.conn_ok && self.circuit_action_rx.is_none()
                    && !self.circ.loading && self.circ.err.is_none()
                    && self.circ.loaded_at.is_some_and(|at| at.elapsed() < Duration::from_secs(30));
                self.rui.circuit_notice = if self.circuit_action_rx.is_some() {
                    Some(nav_copy("熔断器操作进行中", "Circuit breaker operation pending").into())
                } else if let Some(e) = self.circ.err.as_ref() {
                    Some(format!("{}: {}", nav_copy("熔断器读取失败；旧数据仅供查看", "Circuit read failed; cached data is read-only"), e))
                } else if !self.rui.circuit_writable {
                    Some(nav_copy("熔断器状态待确认；操作暂不可用", "Circuit state unconfirmed; actions disabled").into())
                } else { None };
                self.rui.read_notices = [
                    Some(reliability_read_notice(nav_copy("尝试分析", "Attempt analysis"), &self.ana, self.conn_ok)),
                    Some(reliability_read_notice(nav_copy("部署状态", "Deployments"), &self.depl, self.conn_ok)),
                    Some(reliability_read_notice(nav_copy("最近200条尝试", "Recent 200 attempts"), &self.att, self.conn_ok)),
                    Some(reliability_read_notice(nav_copy("近30天错误聚合", "30-day error aggregate"), &self.errs, self.conn_ok)),
                ];
                self.rui.deployment_stale = !self.conn_ok || self.depl.loading || self.depl.err.is_some()
                    || self.depl.loaded_at.is_none_or(|at| at.elapsed() >= Duration::from_secs(60));
                let act = reliability_page::show(
                    ui,
                    &snap,
                    self.ana.value.as_ref(),
                    self.circ.value.as_ref(),
                    self.depl.value.as_ref(),
                    self.att.value.as_ref(),
                    self.errs.value.as_ref(),
                    self.ana.loading || self.circ.loading || self.depl.loading || self.att.loading || self.errs.loading,
                    &mut self.rui,
                );
                match act {
                    reliability_page::ReliabilityAction::None => {}
                    reliability_page::ReliabilityAction::Refresh => {
                        self.refresh_reliability_tab();
                    }
                    reliability_page::ReliabilityAction::Cb(a) => {
                        if self.rui.circuit_writable {
                            use reliability_page::CbAction;
                            let (key, force_open) = match a {
                                CbAction::ResetAll => (None, false),
                                CbAction::Reset(k) => (Some(k), false),
                                CbAction::ForceOpen(k) => (Some(k), true),
                            };
                            let (tx, rx) = std::sync::mpsc::channel();
                            let base = self.base_url.clone();
                            let repaint = ctx.clone();
                            self.circuit_action_rx = Some(rx);
                            std::thread::spawn(move || {
                                let r = gateway::verified_circuit_action(&base, key.as_deref(), force_open);
                                let _ = tx.send(r);
                                repaint.request_repaint();
                            });
                        }
                    }
                }
            }
            Page::Routes => {
                self.rtu.runtime_connected = self.conn_ok;
                let act = routes_page::show(
                    ui,
                    &snap,
                    self.rt.value.as_ref(),
                    self.rtg.value.as_ref(),
                    self.hot.value.as_ref(),
                    self.circ.value.as_ref(),
                    &mut self.rtu,
                );
                match act {
                    routes_page::RoutesAction::None => {}
                    routes_page::RoutesAction::Refresh => {
                        let base = self.base_url.clone();
                        self.rt.force(&base, gateway::fetch_routes);
                        self.rtg.force(&base, gateway::fetch_groups);
                        self.hot.force(&base, gateway::fetch_hot_reload);
                        self.circ.force(&base, gateway::fetch_circuits);
                    }
                    routes_page::RoutesAction::ManageKeys(name) => {
                        self.kui.leave_local_editor();
                        self.kui.focus_provider(&name);
                        self.page = Page::Keys;
                    }
                    routes_page::RoutesAction::Post(path) => {
                        if path.starts_with("/admin/providers/") && !self.conn_ok {
                            self.toast = Some((i18n::t("网关未连接").to_owned(),theme::AMBER,Instant::now()));
                        } else {
                            let tx = self.act_tx.clone();
                            let base = self.base_url.clone();
                            std::thread::spawn(move || {
                                let _ = tx.send(gateway::post_url(&base, &path));
                            });
                        }
                    }
                    routes_page::RoutesAction::Note(Err(e)) => {
                        self.toast = Some((e, theme::RED, Instant::now()));
                    }
                    routes_page::RoutesAction::Note(Ok(msg)) => {
                        // File receipt never implies that the selected (possibly remote)
                        // runtime accepted it and never schedules a remote refresh.
                        self.toast = Some((i18n::tf("本地配置写入结果：{}", &[&msg]), theme::AMBER, Instant::now()));
                    }
                }
            }
            Page::Metadata => {
                let refresh = metadata_page::show_with_status(
                    ui,
                    self.mdm.value.as_ref(),
                    self.mds.value.as_ref(),
                    self.mdf.value.as_ref(),
                    [
                        metadata_page::MetaLoad { loading: self.mdm.loading, error: self.mdm.err.as_deref(), loaded_at: self.mdm.loaded_at },
                        metadata_page::MetaLoad { loading: self.mds.loading, error: self.mds.err.as_deref(), loaded_at: self.mds.loaded_at },
                        metadata_page::MetaLoad { loading: self.mdf.loading, error: self.mdf.err.as_deref(), loaded_at: self.mdf.loaded_at },
                    ],
                    &mut self.mdu,
                );
                if refresh {
                    let base = self.base_url.clone();
                    self.mdm.force(&base, gateway::fetch_meta_models);
                    self.mds.force(&base, gateway::fetch_sync);
                    self.mdf.force(&base, gateway::fetch_families);
                }
            }
            Page::Analytics => {
                let live = if self.aui.tab == 5 && self.conn_ok { self.live_flow.dashboard_preview(ui.ctx(), &self.base_url) } else { None };
                // Use the same authenticated/current snapshot gate as toolbar alerts.
                // A retained successful snapshot is not current runtime cooldown/Key quota evidence.
                let unknown_snapshot = Snapshot::default();
                let analytics_snapshot = if self.conn_ok && status_age.is_some_and(|age| age < fresh_for) { &snap } else { &unknown_snapshot };
                let refresh = theme::graphite::page(ui, |ui| analytics_page::show_with_overview(
                    ui,
                    analytics_snapshot,
                    self.analytics.as_ref(),
                    self.tasks.value.as_ref(),
                    &self.usage_history,
                    match self.aui.tab {
                        0 => self.usage_history.analytics_lifetime.loading,
                        1 => self.tasks.loading,
                        4 => false,
                        _ => self.analytics_loading,
                    },
                    &mut self.aui,
                    &self.base_url,
                    self.circ.value.as_ref().filter(|_| self.conn_ok && self.circ.err.is_none() && self.circ.loaded_at.is_some_and(|at| at.elapsed() < Duration::from_secs(45))),
                    live,
                ));
                if refresh {
                    self.refresh_analytics_tab();
                }
            }
            Page::LiveFlow => {
                theme::graphite::page(ui, |ui| {
                    Frame::new().inner_margin(Margin::symmetric(20, 12)).show(ui, |ui| {
                        self.live_flow.show(ui, &self.base_url);
                    });
                });
            }
            Page::Trace => {
                match theme::graphite::page(ui, |ui| trace_page::show(ui, &mut self.trace)) {
                    trace_page::TraceAction::None => {}
                    trace_page::TraceAction::Poll => self.spawn_traces(),
                    trace_page::TraceAction::Diagnose(m) => self.spawn_diagnostics(m),
                    trace_page::TraceAction::ViewLogs(id) => {
                        self.logs.focus_request(id);
                        self.page = Page::Logs;
                        self.spawn_logs(true);
                    }
                }
            }
            Page::Logs => {
                let act = logs_page::show(ui, &mut self.logs);
                match act {
                    logs_page::LogsAction::None => {}
                    logs_page::LogsAction::Poll => self.spawn_logs(false),
                    logs_page::LogsAction::Reset => self.spawn_logs(true),
                }
            }
            Page::Strategy => {
                // 策略页内容、评分快照表与兜底规则区都较长，整体放进滚动容器，
                // 避免兜底规则区被视口裁掉（此前区块标题被挤到状态栏）。
                let need_load = self.conn_ok && !self.fb.loaded && !self.fb.loading && !self.fb.saving
                    && self.fb.last_attempt.is_none_or(|t| t.elapsed() >= Duration::from_secs(30));
                // 兜底规则的下拉候选来自模型目录；目录未加载时顺手拉一次
                if self.conn_ok && self.models.is_none() && !self.models_loading
                    && self.models_refreshed_at.is_none_or(|t| t.elapsed() >= Duration::from_secs(30)) {
                    self.spawn_models();
                }
                let catalog = self.models.clone().unwrap_or_default();
                let strategy_notice = if self.strategy_write_busy {
                    Some(nav_copy("策略正在应用，等待网关确认", "Applying strategy; awaiting gateway confirmation").to_string())
                } else if !self.conn_ok || self.strategy_loading {
                    Some(nav_copy("策略状态待确认，暂不可调整", "Strategy state unconfirmed; editing disabled").to_string())
                } else { self.strategy_err.clone() };
                let (act, fb_act) = strategy_page::show(
                    ui,
                    self.strategy.as_ref(),
                    self.strategy_loading,
                    strategy_notice.as_ref(),
                    &mut self.spui,
                    &mut self.fb,
                    &catalog,
                );
                match act {
                    strategy_page::StrategyAction::None => {}
                    strategy_page::StrategyAction::Refresh => self.spawn_strategy(),
                    strategy_page::StrategyAction::Put(body) => self.spawn_strategy_put(body),
                }
                // ㉖ 兜底规则:首次进入自动拉取;动作触发网络请求
                if need_load {
                    self.spawn_fallbacks();
                }
                match fb_act {
                    strategy_page::FallbacksAction::None => {}
                    strategy_page::FallbacksAction::Load => self.spawn_fallbacks(),
                    strategy_page::FallbacksAction::Save => self.spawn_fallbacks_put(),
                }
            }
            Page::Settings => {
                let core_version = kernel::updater::fresh_core_version(
                    self.snapshot.as_deref().map(|s| s.version.as_str()),
                    self.conn_ok,
                    self.last_ok_at.map(|t| t.elapsed()),
                    Duration::from_secs(self.poll_secs.saturating_add(6)),
                );
                let act = settings_page::show(
                    ui,
                    self.snapshot.as_deref(),
                    self.conn_ok,
                    self.conn_err.as_deref(),
                    core_version,
                    self.config.as_ref(),
                    &self.base_url,
                    &mut self.sui,
                    &mut self.svc,
                    &self.io,
                );
                match act {
                    settings_page::Action::Svc(a) => self.apply_svc(a, &ctx),
                    settings_page::Action::Note(result) => {
                        self.toast = Some(match result {
                            Ok(msg) => (msg, theme::AMBER, Instant::now()),
                            Err(e) => (e, theme::RED, Instant::now()),
                        });
                    }
                    settings_page::Action::SetGraphite(dark) => {
                        match kernel::store::settings::save_graphite(dark) {
                            Ok(()) => theme::set_graphite(&ctx, dark),
                            Err(e) => self.toast = Some((e.to_string(), theme::RED, Instant::now())),
                        }
                    }
                    settings_page::Action::None => {}
                    settings_page::Action::OpenRoutes => {
                        self.rtu.leave_local_editor();
                        self.rtu.tab = 0;
                        self.page = Page::Routes;
                    }
                    settings_page::Action::ApplyUrl(u) => {
                        if self.svc.busy() || self.svc.starting.is_some() {
                            self.toast = Some((i18n::t("服务操作进行中，请稍后修改地址").into(), theme::AMBER, Instant::now()));
                            return;
                        }
                        self.base_url = u.clone();
                        self.sui.url_draft = u.clone();
                        // Disconnect the previous poller's receiver. It may finish
                        // one in-flight request, but cannot publish into this session.
                        let repaint_ctx = ctx.clone();
                        let repaint = kernel::repaint::repaint_fn(move || repaint_ctx.request_repaint());
                        (self.cmd_tx, self.snap_rx, self.heartbeat_rx) =
                            gateway::spawn_poller(repaint, u, self.poll_secs);
                        self.invalidate();
                        // New poller targets the selected gateway.
                        let cur = self.base_url.clone();
                        self.svc.set_target(&cur);
                        self.svc.rescan();
                        self.toast = Some((i18n::t("网关地址已更新").into(), theme::GREEN, Instant::now()));
                    }
                    settings_page::Action::ApplyPoll(p) => {
                        self.poll_secs = p;
                        let _ = self.cmd_tx.send(Cmd::SetPoll(p));
                        // 落盘到 settings.json：重启后 spawn_poller 读回同一间隔
                        //（此前是纯内存态，重启恢复默认 3s —— 用户报告的 bug）。
                        if let Err(e) = kernel::store::settings::save_poll_secs(p) {
                            self.toast = Some((
                                i18n::tf("轮询间隔已设为 {}s（本地保存失败：{}）", &[&p, &e]),
                                theme::AMBER,
                                Instant::now(),
                            ));
                        } else {
                            self.toast = Some((
                                i18n::tf("轮询间隔已设为 {}s，重启后保持", &[&p]),
                                theme::GREEN,
                                Instant::now(),
                            ));
                        }
                    }
                    settings_page::Action::Test => {
                        let tx = self.act_tx.clone();
                        let base = self.base_url.clone();
                        std::thread::spawn(move || {
                            let snapshot = gateway::fetch(&base);
                            let r = if snapshot.ok {
                                Ok(i18n::tf("管理接口连接成功：{} ms", &[&snapshot.status_ms]))
                            } else {
                                let error = snapshot.error.as_deref().unwrap_or("Unknown error");
                                if snapshot.live == Some(true) {
                                    Err(i18n::tf("网关心跳正常，但管理接口异常：{}", &[&error]))
                                } else {
                                    Err(i18n::tf("连接失败：{}", &[&error]))
                                }
                            };
                            let _ = tx.send(r);
                        });
                    }
                    settings_page::Action::Save => {
                        let tx = self.manual_save_tx.clone();
                        let base = self.base_url.clone();
                        let ticket = self.pending_model_save.ticket(self.model_op_busy);
                        let repaint = ctx.clone();
                        std::thread::spawn(move || {
                            let result = crate::gateway::save_state(&base).map(|_| ());
                            let _ = tx.send(ManualSaveReceipt { ticket, result });
                            repaint.request_repaint();
                        });
                    }
                    settings_page::Action::FetchRules => self.spawn_rules(),
                    settings_page::Action::PutRule { provider, rule_key, rule_value } => {
                        if self.sui.rules_writable() {
                            self.sui.rules_loading = true;
                            let tx = self.act_tx.clone();
                            let rules_tx = self.rules_tx.clone();
                            let base = self.base_url.clone();
                            let repaint = ctx.clone();
                            std::thread::spawn(move || {
                                match gateway::put_provider_rule(&base, &provider, &rule_key, &rule_value) {
                                    Ok(_) => {
                                        let r = gateway::fetch_provider_rules(&base);
                                        let confirmed = r.as_ref().ok().and_then(|v| v["providers"].get(&provider))
                                            .and_then(|v| v.as_array()).is_some_and(|rows| rows.iter().any(|row| {
                                                row["rule_key"].as_str() == Some(rule_key.trim())
                                                    && row["rule_value"].as_str() == Some(rule_value.trim())
                                                    && row["source"].as_str() == Some("manual")
                                            }));
                                        let _ = tx.send(if confirmed {
                                            Ok(i18n::tf("规则库已回读确认，待同步：{} / {}", &[&provider, &rule_key]))
                                        } else { Err(i18n::t("规则写入已应答，但回读未确认").into()) });
                                        // A valid but different read-back is still an unconfirmed write.
                                        // Keep the existing drafts locked until an explicit successful reload.
                                        let r = if confirmed || r.is_err() { r } else {
                                            Err(i18n::t("规则写入已应答，但回读未确认").into())
                                        };
                                        let _ = rules_tx.send(r);
                                    }
                                    Err(e) => { let _ = rules_tx.send(Err(e)); }
                                }
                                repaint.request_repaint();
                            });
                        }
                    }
                }
            }
        }

        // A same-frame page or connection transition invalidates quota
        // scope before any modal control can emit a write ticket.
        if self.page!=Page::Keys || !self.conn_ok {self.kui.close_quota_scope();}
        // ── 弹窗（密钥页） ──
        if !self.conn_ok {
            if let Some(pk) = &mut self.kui.picker {
                pk.err = Some(nav_copy("连接未确认；请关闭并在重新连接后刷新模型", "Connection unconfirmed; close and refresh models after reconnecting").into());
            }
        }
        dialogs::show(
            &ctx,
            &snap,
            &self.base_url.clone(),
            &self.cmd_tx.clone(),
            &self.act_tx.clone(),
            &self.export_tx.clone(),
            &self.picker_tx.clone(),
            &mut self.kui,
        );

        if let Some(notice)=self.kui.take_local_notice() {
            apply_operation_notice(&mut self.toast,&mut self.en_dirty,NoticeScope::LocalFile,notice);
        }

        if let Some(name) = self.kui.navigate_to_provider.take() {
            self.kui.focus_provider(&name);
            self.page = Page::Keys;
            self.radar.data.force(&self.base_url, gateway::fetch_radar);
            ctx.request_repaint();
        }

        #[cfg(windows)]
        if let Some(receipt) = &mut self.update_paint { receipt.finished_root_ui(&ctx); }

        // 操作提示统一显示在状态栏（见上），不再弹浮动 toast。
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.988, 0.988, 0.988, 1.0] // #FCFCFC
    }
}

// Seven primary destinations. Related tools keep their own state and renderer.
const OBSERVATION_PAGES: &[Page] = &[Page::Dashboard, Page::LiveFlow, Page::Trace, Page::Analytics];
const CONTROL_PAGES: &[Page] = &[Page::Keys, Page::Models, Page::Routes];
const UTILITY_GROUPS: &[(&str, &[Page])] = &[
    ("运行诊断", &[Page::Reliability, Page::Logs]),
    ("资源管理", &[Page::Radar]),
    ("工作台", &[Page::Metadata, Page::Playground]),
    ("路由调度", &[Page::Strategy]),
    ("系统", &[Page::Settings]),
];

fn nav_copy(zh: &'static str, en: &'static str) -> &'static str {
    if i18n::is_zh() { zh } else { en }
}

fn reliability_read_notice<T>(label: &str, fetch: &Fetcher<T>, connected: bool) -> String {
    let has_cache = fetch.value.is_some();
    let state = if fetch.err.is_some() {
        if has_cache { nav_copy("读取失败，显示上次成功数据", "Read failed; showing last successful data") }
        else { nav_copy("读取失败，数据未知", "Read failed; data unknown") }
    } else if !connected {
        if has_cache { nav_copy("连接未确认，显示缓存", "Connection unconfirmed; showing cache") }
        else { nav_copy("连接未确认，数据未知", "Connection unconfirmed; data unknown") }
    } else if fetch.loading {
        if has_cache { nav_copy("刷新中，显示缓存", "Refreshing; showing cache") }
        else { nav_copy("读取中，数据未知", "Loading; data unknown") }
    } else if has_cache && fetch.loaded_at.is_some() {
        nav_copy("最近成功读取", "Last successful read")
    } else {
        nav_copy("尚未确认读取，数据未知", "Read not confirmed; data unknown")
    };
    let age = fetch.loaded_at.map(|at| format!(" · {}s", at.elapsed().as_secs())).unwrap_or_default();
    let error = fetch.err.as_ref().map(|e| format!(" · {e}")).unwrap_or_default();
    format!("{label}: {state}{age}{error}")
}

fn nav_label(page: Page) -> &'static str {
    match page {
        Page::Dashboard => nav_copy("总览", "Overview"),
        Page::LiveFlow => nav_copy("实时流", "Live"),
        Page::Keys => nav_copy("Key管理", "Keys"),
        Page::Models => nav_copy("模型", "Models"),
        page => page.label(),
    }
}

fn nav_primary(page: Page) -> Page {
    match page {
        Page::Reliability | Page::Logs => Page::Trace,
        Page::Radar => Page::Keys,
        Page::Metadata | Page::Playground => Page::Models,
        Page::Strategy => Page::Routes,
        _ => page,
    }
}

fn primary_label(page: Page) -> &'static str {
    if page == Page::Trace { nav_copy("排障", "Triage") } else { nav_label(page) }
}

fn related_pages(page: Page) -> &'static [Page] {
    match nav_primary(page) {
        Page::Trace => &[Page::Trace, Page::Reliability, Page::Logs],
        Page::Keys => &[Page::Keys, Page::Radar],
        Page::Models => &[Page::Models, Page::Metadata, Page::Playground],
        Page::Routes => &[Page::Routes, Page::Strategy],
        _ => &[],
    }
}

// Count only provider states explicitly reported as needing attention. A stale or
// unauthenticated snapshot must not be presented as a current zero.
fn provider_alerts(snapshot: Option<&Snapshot>, current: bool) -> Option<usize> {
    let snap = snapshot.filter(|s| current && s.ok)?;
    Some(snap.providers.iter().filter(|p| matches!(
        p.computed_status.as_str(), "unhealthy" | "degraded" | "exhausted"
    )).count())
}

struct ToolbarStatus {
    label: &'static str,
    detail: &'static str,
    color: Color32,
    age: Option<Duration>,
    inspectable: bool,
}

impl ToolbarStatus {
    fn current(connected: bool, age: Option<Duration>, fresh_for: Duration, notice: &ConnectionNotice) -> Self {
        use theme::graphite as g;
        if let Some(age) = age.filter(|_| connected) {
            let fresh = age < fresh_for;
            let label = if fresh {
                nav_copy("网关已连接", "Gateway connected")
            } else {
                nav_copy("状态数据延迟", "Status data delayed")
            };
            return Self { label, detail: label, color: if fresh { g::GREEN } else { g::AMBER }, age: Some(age), inspectable: false };
        }
        let (detail, legacy_color) = notice.label();
        let label = if matches!(notice.status_http, Some(401 | 403)) {
            nav_copy("管理鉴权失败", "Authentication error")
        } else if notice.live == Some(true) {
            nav_copy("管理状态未确认", "Management unconfirmed")
        } else if notice.heartbeat_failures >= 2 {
            nav_copy("网关心跳未响应", "No gateway heartbeat")
        } else if notice.failures == 0 {
            nav_copy("连接中", "Connecting")
        } else {
            nav_copy("连接未确认", "Connection unconfirmed")
        };
        // A public heartbeat must never turn a failed authenticated status green.
        let color = if legacy_color == theme::RED {
            g::RED
        } else if notice.failures == 0 && notice.live.is_none() && notice.heartbeat_failures < 2 {
            g::BLUE
        } else {
            g::AMBER
        };
        Self { label, detail, color, age, inspectable: !connected }
    }
}

#[derive(Default)]
struct NavIntent {
    page: Option<Page>,
    refresh: bool,
    change_language: bool,
    inspect_connection: bool,
}

fn text_width(ui: &egui::Ui, text: &str, size: f32) -> f32 {
    ui.painter()
        .layout_no_wrap(text.to_owned(), egui::FontId::proportional(size), Color32::WHITE)
        .size()
        .x
}

fn nav_lane(ui: &mut egui::Ui, id: &'static str, rect: egui::Rect, layout: egui::Layout) -> egui::Ui {
    let clip = ui.clip_rect().intersect(rect);
    let mut lane = ui.new_child(egui::UiBuilder::new().id_salt(id).max_rect(rect).layout(layout));
    lane.set_clip_rect(clip);
    lane
}

fn nav_tab(ui: &mut egui::Ui, label: &str, active: bool) -> bool {
    let palette = theme::graphite::palette(ui.ctx());
    let response = ui.add(
        egui::Button::new(RichText::new(label).size(13.0).color(if active { palette.text } else { palette.text_muted }))
            .fill(if active { palette.selected } else { Color32::TRANSPARENT })
            .stroke(Stroke::NONE)
            .min_size(egui::vec2(0.0, 28.0))
            .corner_radius(egui::CornerRadius::same(7)),
    );
    if active {
        let y = response.rect.bottom() - 2.0;
        ui.painter().line_segment(
            [egui::pos2(response.rect.left() + 7.0, y), egui::pos2(response.rect.right() - 7.0, y)],
            Stroke::new(2.0, palette.primary),
        );
    }
    if response.has_focus() {
        ui.painter().rect_stroke(response.rect, 7.0, Stroke::new(1.0, palette.primary), egui::StrokeKind::Inside);
    }
    response.clicked()
}

fn menu_pages(ui: &mut egui::Ui, group: &str, pages: &[Page], active: Page, intent: &mut NavIntent) {
    ui.label(RichText::new(group).small().color(theme::graphite::palette(ui.ctx()).text_muted));
    for &p in pages {
        if ui.selectable_label(active == p, nav_label(p)).clicked() {
            intent.page = Some(p);
            ui.close();
        }
    }
    ui.separator();
}

fn nav_menu(ui: &mut egui::Ui, active: Page, compact: bool, intent: &mut NavIntent) {
    let label = if compact { primary_label(nav_primary(active)) } else { "⋯" };
    ui.menu_button(RichText::new(label).size(13.0), |ui| {
        if compact {
            for &page in OBSERVATION_PAGES.iter().chain(CONTROL_PAGES) {
                if ui.selectable_label(nav_primary(active) == page, primary_label(page)).clicked() {
                    intent.page = Some(page);
                    ui.close();
                }
            }
            ui.separator();
        }
        for &(group, pages) in UTILITY_GROUPS {
            if group != "系统" { menu_pages(ui, i18n::t(group), pages, active, intent); }
        }
        if ui.button(i18n::t("刷新")).clicked() {
            intent.refresh = true;
            ui.close();
        }
        if ui.button(i18n::tf("切换语言 / Switch language · {}", &[&i18n::lang().label()])).clicked() {
            intent.change_language = true;
            ui.close();
        }
    });
}

fn show_navigation(ui: &mut egui::Ui, active: Page, status: &ToolbarStatus, alerts: Option<usize>) -> NavIntent {
    use theme::graphite as g;
    let palette = g::palette(ui.ctx());
    let mut intent = egui::Panel::top("navbar")
        .exact_size(44.0)
        .frame(Frame::new().fill(palette.card).stroke(Stroke::new(1.0, palette.border))
            .inner_margin(Margin::symmetric(10, 5)))
        .show_inside(ui, |ui| g::scope(ui, |ui| {
            let mut intent = NavIntent::default();
            let (row, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 32.0), egui::Sense::hover());
            let age_label = status.age.map(|age| i18n::tf("上次成功读取：{} 秒前", &[&age.as_secs()]));
            let mut headline = status.label.to_owned();
            if let Some(age) = status.age.filter(|_| row.width() >= 760.0) {
                headline.push_str(&format!(" · {}s", age.as_secs()));
            }
            let detail = if let Some(age_label) = age_label { format!("{}\n{age_label}", status.detail) }
                else { status.detail.to_owned() };
            let alert_label = format!("{} {}", nav_copy("异常", "Alerts"),
                alerts.map(|n| n.to_string()).unwrap_or_else(|| "—".into()));
            let settings_label = i18n::t("设置");
            let action_width = text_width(ui, &alert_label, 12.0)
                + text_width(ui, settings_label, 12.0) + 58.0;
            let status_width = text_width(ui, &headline, 12.0) + 18.0;
            let direct_width: f32 = OBSERVATION_PAGES.iter().chain(CONTROL_PAGES)
                .map(|&p| text_width(ui, primary_label(p), 13.0) + 18.0).sum::<f32>() + 32.0;
            // Prefer seven short direct tabs over branding. Keep status and
            // alerts visible; only very small windows use the compact picker.
            let right_width = (action_width + status_width).min(row.width() * 0.68);
            let split = row.right() - right_width;
            let left_rect = egui::Rect::from_min_max(row.min, egui::pos2(split, row.bottom()));
            let right_rect = egui::Rect::from_min_max(egui::pos2(split, row.top()), row.max);
            let mut left = nav_lane(ui, "primary", left_rect, egui::Layout::left_to_right(egui::Align::Center));
            left.spacing_mut().item_spacing.x = 3.0;
            left.spacing_mut().button_padding.x = 5.0;
            let compact = left_rect.width() < direct_width;
            let brand = "Harbor Console";
            let brand_full_width = text_width(ui, brand, 13.0) + 14.0;
            if !compact && left_rect.width() >= direct_width + brand_full_width {
                left.label(RichText::new(brand).size(13.0).strong().color(palette.text));
                left.separator();
            }
            if !compact {
                for &p in OBSERVATION_PAGES {
                    if nav_tab(&mut left, primary_label(p), p == nav_primary(active)) { intent.page = Some(p); }
                }
                left.separator();
                for &p in CONTROL_PAGES {
                    if nav_tab(&mut left, primary_label(p), p == nav_primary(active)) { intent.page = Some(p); }
                }
            }
            nav_menu(&mut left, active, compact, &mut intent);

            let mut right = nav_lane(ui, "status", right_rect, egui::Layout::right_to_left(egui::Align::Center));
            right.spacing_mut().item_spacing.x = 4.0;
            right.spacing_mut().button_padding.x = 5.0;
            if right.add(egui::Button::new(RichText::new(settings_label).size(12.0)).selected(active == Page::Settings)).clicked() {
                intent.page = Some(Page::Settings);
            }
            let alert_color = if alerts.is_some_and(|n| n > 0) { g::AMBER } else { palette.text_muted };
            let alert_response = right.add(egui::Button::new(RichText::new(alert_label).size(12.0)
                .color(g::semantic_color(ui.ctx(), alert_color))))
                .on_hover_text(nav_copy("当前异常渠道：降级、耗尽或不可用；未知数据以 — 表示", "Current degraded, exhausted or unhealthy channels; — means unknown"));
            if alert_response.clicked() { intent.page = Some(Page::Reliability); }
            let status_color = g::semantic_color(ui.ctx(), status.color);
            let label = RichText::new(headline).size(12.0).color(status_color);
            if status.inspectable {
                intent.inspect_connection = right.link(label).on_hover_text(detail).clicked();
            } else {
                right.add(egui::Label::new(label).truncate()).on_hover_text(detail);
            }
            intent
        })).inner;
    // All secondary tools remain independently navigable without a popup or
    // changing their refresh/selection state. Show this strip only on related pages.
    let related = related_pages(active);
    if !related.is_empty() {
        egui::Panel::top("navbar_related")
            .exact_size(32.0)
            .frame(Frame::new().fill(palette.card).stroke(Stroke::new(1.0, palette.border))
                .inner_margin(Margin::symmetric(10, 2)))
            .show_inside(ui, |ui| g::scope(ui, |ui| {
                ui.horizontal(|ui| {
                    for &page in related {
                        if nav_tab(ui, nav_label(page), active == page) { intent.page = Some(page); }
                    }
                });
            }));
    }
    intent
}

fn show_footer(ui: &mut egui::Ui, endpoint: &str, version: Option<&str>, poll_secs: u64, toast: Option<(&str, Color32)>) {
    use theme::graphite as g;
    let palette = g::palette(ui.ctx());
    egui::Panel::bottom("statusbar")
        .exact_size(28.0)
        .frame(Frame::new().fill(palette.card).stroke(Stroke::new(1.0, palette.border))
            .inner_margin(Margin::symmetric(14, 3)))
        .show_inside(ui, |ui| g::scope(ui, |ui| {
            let (row, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 20.0), egui::Sense::hover());
            let left_end = row.left() + row.width() * 0.32;
            let right_start = row.right() - row.width() * 0.25;
            for (id, min_x, max_x, content, color, rtl, mono) in [
                ("endpoint", row.left(), left_end - 4.0, endpoint.to_owned(), palette.text_muted, false, true),
                ("receipt", left_end + 4.0, right_start - 4.0, toast.map_or_else(
                    || i18n::t("就绪").to_owned(), |(msg, _)| msg.to_owned()),
                    toast.map_or(palette.text_muted, |(_, c)| g::semantic_color(ui.ctx(), c)), false, false),
                ("version", right_start + 4.0, row.right(), format!("Core {} · {}s",
                    version.filter(|v| !v.is_empty()).unwrap_or("—"), poll_secs), palette.text_muted, true, true),
            ] {
                if min_x >= max_x { continue; }
                let rect = egui::Rect::from_min_max(egui::pos2(min_x, row.top()), egui::pos2(max_x, row.bottom()));
                let layout = if rtl { egui::Layout::right_to_left(egui::Align::Center) }
                    else { egui::Layout::left_to_right(egui::Align::Center) };
                let mut lane = nav_lane(ui, id, rect, layout);
                let ink = RichText::new(&content).size(11.0).color(color);
                let ink = if mono { ink.monospace() } else { ink };
                lane.add(egui::Label::new(ink).truncate()).on_hover_text(content);
            }
        }));
}

#[cfg(test)]
mod navigation_tests {
    use super::*;

    #[test]
    fn all_pages_are_reachable_exactly_once() {
        let all = [Page::Dashboard, Page::Models, Page::Routes, Page::Keys,
            Page::Radar, Page::Reliability, Page::Metadata, Page::Analytics,
            Page::Logs, Page::Playground, Page::Strategy, Page::Trace, Page::LiveFlow, Page::Settings];
        for p in all {
            assert_eq!(OBSERVATION_PAGES.iter().chain(CONTROL_PAGES)
                .chain(UTILITY_GROUPS.iter().flat_map(|(_, pages)| pages.iter()))
                .filter(|&&candidate| candidate == p).count(), 1);
        }
    }

    #[test]
    fn grouped_navigation_keeps_seven_primary_and_every_related_destination() {
        assert_eq!(OBSERVATION_PAGES.len() + CONTROL_PAGES.len(), 7);
        for page in [Page::Reliability, Page::Logs, Page::Radar, Page::Metadata, Page::Playground, Page::Strategy] {
            assert!(related_pages(page).contains(&page));
            assert!(OBSERVATION_PAGES.contains(&nav_primary(page)) || CONTROL_PAGES.contains(&nav_primary(page)));
        }
        assert!(related_pages(Page::Dashboard).is_empty());
        assert!(related_pages(Page::LiveFlow).is_empty());
    }

    #[test]
    fn nav_alerts_never_treat_stale_or_unknown_as_a_current_healthy_value() {
        let snap = Snapshot { ok: true, providers: ["healthy", "degraded", "exhausted", "unhealthy", "disabled", "unknown"]
            .iter().map(|s| gateway::ProviderView { computed_status: (*s).to_owned(), ..Default::default() }).collect(),
            ..Default::default() };
        assert_eq!(provider_alerts(Some(&snap), true), Some(3));
        assert_eq!(provider_alerts(Some(&snap), false), None);
        assert_eq!(provider_alerts(None, true), None);
        assert_eq!(provider_alerts(Some(&Snapshot::default()), true), None);
    }

    #[test]
    fn status_requires_authenticated_fresh_snapshot() {
        use theme::graphite as g;
        let mut notice = ConnectionNotice::default();
        let max = Duration::from_secs(9);
        assert_eq!(ToolbarStatus::current(false, None, max, &notice).color, g::BLUE);
        assert_eq!(ToolbarStatus::current(true, Some(Duration::from_secs(8)), max, &notice).color, g::GREEN);
        assert_eq!(ToolbarStatus::current(true, Some(max), max, &notice).color, g::AMBER);
        notice.live = Some(true);
        notice.status_http = Some(401);
        let disconnected = ToolbarStatus::current(false, Some(Duration::ZERO), max, &notice);
        assert_eq!(disconnected.color, g::AMBER);
        assert!(disconnected.inspectable);
    }

    fn fully_visible_text(shape: &egui::Shape, clip: egui::Rect, exact: &str) -> usize {
        match shape {
            egui::Shape::Text(text) if text.galley.text() == exact => {
                let bounds = text.galley.rect.translate(text.pos.to_vec2());
                assert!(!text.galley.elided, "truncated toolbar: {exact}");
                assert!(clip.expand(1.0).contains_rect(bounds), "clipped toolbar: {exact}");
                1
            }
            egui::Shape::Vec(shapes) => shapes.iter().map(|shape| fully_visible_text(shape, clip, exact)).sum(),
            _ => 0,
        }
    }

    #[test]
    fn actual_toolbar_keeps_active_tab_and_status_visible_in_wide_and_compact_windows() {
        let ctx = egui::Context::default();
        let status = ToolbarStatus {
            label: "Gateway connected",
            detail: "Gateway connected",
            color: theme::graphite::GREEN,
            age: Some(Duration::from_secs(3)),
            inspectable: false,
        };
        for width in [500.0, 900.0, 1280.0, 1600.0] {
            let frame = ctx.run_ui(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 560.0))),
                ..Default::default()
            }, |ui| { show_navigation(ui, Page::Dashboard, &status, Some(2)); });
            let count = |s| frame.shapes.iter().map(|x| fully_visible_text(&x.shape, x.clip_rect, s)).sum::<usize>();
            // Both wide tabs and compact picker show the current page exactly once.
            assert_eq!(count(primary_label(Page::Dashboard)), 1, "at {width} points");
            let label = if width >= 860.0 { "Gateway connected · 3s" } else { "Gateway connected" };
            assert_eq!(count(label), 1, "at {width} points");
            if width >= 900.0 {
                for &page in OBSERVATION_PAGES.iter().skip(1).chain(CONTROL_PAGES) {
                    assert_eq!(count(primary_label(page)), 1, "at {width} points");
                }
            }
        }
    }
}

impl App {
    /// 执行「后端服务」区块按钮的意图，并把结果打进状态栏
    fn apply_svc(&mut self, a: gwsrv::SvcAction, ctx: &egui::Context) {
        use gwsrv::SvcAction as A;
        let out = match a {
            A::None | A::InstallCore => None,
            A::Rescan => {
                self.svc.rescan();
                let _ = self.cmd_tx.send(Cmd::Refresh);
                None
            }
            A::SetDir(dir) => {
                let path = std::path::PathBuf::from(&dir);
                if self.deployment_dir_locked {
                    Some((i18n::t("启动参数或 FAG_GATEWAY_DIR 已锁定部署目录；请移除启动覆盖后重新打开控制台").into(), theme::AMBER))
                } else if self.svc.busy() || self.svc.starting.is_some() || self.svc.running || self.svc.api_ok || self.svc.has_child() {
                    Some((i18n::t("请先停止当前服务，再修改部署目录").into(), theme::AMBER))
                } else if !path.is_dir() {
                    Some((format!("目录不存在：{dir}"), theme::RED))
                } else if !path.join("config.yaml").is_file() {
                    Some((i18n::t("所选目录缺少 config.yaml").into(), theme::RED))
                } else {
                    match crate::kernel::store::settings::save_svc_dir(Some(dir.clone())) {
                        Ok(()) => {
                            self.io = config_io::ConfigIo::new(path.clone());
                            self.svc.set_dir(path);
                            self.svc.dir_draft = dir;
                            if self.svc.local {
                                self.base_url = format!("http://127.0.0.1:{}", gwsrv::port_from_config(self.io.dir()));
                                self.sui.url_draft = self.base_url.clone();
                            }
                            self.svc.set_target(&self.base_url);
                            self.svc.rescan();
                            let repaint_ctx = ctx.clone();
                            let repaint = kernel::repaint::repaint_fn(move || repaint_ctx.request_repaint());
                            (self.cmd_tx, self.snap_rx, self.heartbeat_rx) = gateway::spawn_poller(repaint, self.base_url.clone(), self.poll_secs);
                            self.invalidate();
                            Some((i18n::t("服务目录已更新，重启控制台仍生效").into(), theme::GREEN))
                        }
                        Err(e) => Some((format!("服务目录保存失败：{e}"), theme::RED)),
                    }
                }
            }
            A::Start | A::Stop | A::Restart => {
                self.kui.close_quota_scope();
                self.kui.leave_local_editor();
                self.rtu.leave_local_editor();
                match self.svc.begin(a) {
                    Ok(()) => Some((i18n::t("正在执行本机服务操作…").into(), theme::AMBER)),
                    Err(e) => Some((e, theme::RED)),
                }
            }
        };
        if let Some((msg, col)) = out {
            self.toast = Some((msg, col, Instant::now()));
        }
    }
}

/// 首次连接失败 / 完全离线。这里同时给「后端服务」控件 —— 没起来的场景，
/// 最需要的动作就是在这儿把它拉起来，而不是让用户去找设置页。
/// UI notification state, independent from actual authorization and data validity.
/// Only one automatic window per interruption; dismissing never stops polling.
struct ConnectionNotice {
    open: bool,
    notified: bool,
    failures: u32,
    heartbeat_failures: u32,
    heartbeat_ms: Option<u64>,
    live: Option<bool>,
    status_http: Option<u16>,
    status_ms: Option<u64>,
    live_error: Option<String>,
}

impl Default for ConnectionNotice {
    fn default() -> Self {
        Self { open: true, notified: true, failures: 0, heartbeat_failures: 0, heartbeat_ms: None, live: None,
            status_http: None, status_ms: None, live_error: None }
    }
}

impl ConnectionNotice {
    fn observe(&mut self, s: &Snapshot) {
        self.status_http = s.status_http;
        self.status_ms = Some(s.status_ms);
        if s.ok {
            self.live = Some(true);
            self.heartbeat_failures = 0;
            self.live_error = None;
            self.open = false;
            self.notified = false;
            self.failures = 0;
            return;
        }
        if s.live.is_some() {
            self.live = s.live;
            self.live_error = s.live_error.clone();
        }
        self.failures = self.failures.saturating_add(1);
        // Avoid flashing on a single transient failure. Auth failures are explicit.
        if !self.notified && (self.failures >= 2 || matches!(self.status_http, Some(401 | 403))) {
            self.open = true;
            self.notified = true;
        }
    }

    fn observe_heartbeat(&mut self, h: &gateway::Heartbeat) -> bool {
        self.live = h.live;
        self.live_error = h.error.clone();
        self.heartbeat_ms = Some(h.elapsed_ms);
        self.heartbeat_failures = if h.live == Some(false) {
            self.heartbeat_failures.saturating_add(1)
        } else { 0 };
        // Only a management failure can open a new interruption notice.
        // Trigger confirmation once per consecutive heartbeat failure sequence.
        self.heartbeat_failures == 2
    }

    fn label(&self) -> (&'static str, Color32) {
        if self.failures == 0 && self.heartbeat_failures < 2 { return (i18n::t("正在连接网关"), theme::BLUE); }
        if matches!(self.status_http, Some(401 | 403)) {
            return (i18n::t("管理接口鉴权失败"), theme::AMBER);
        }
        match self.live {
            Some(true) => (i18n::t("网关在线，状态读取异常"), theme::AMBER),
            Some(false) if self.heartbeat_failures >= 2 => (i18n::t("网关心跳未响应"), theme::RED),
            _ => (i18n::t("连接待确认"), theme::AMBER),
        }
    }
}

fn connection_overlay(ctx: &egui::Context, notice: &mut ConnectionNotice, base: &str, err: Option<&str>) -> (bool, bool) {
    if !notice.open { return (false, false); }
    let (label, color) = notice.label();
    let (mut retry, mut settings) = (false, false);
    let mut open = notice.open;
    egui::Window::new("Agent Harbor")
        .id(egui::Id::new("harbor_connection_overlay"))
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
        .default_width(420.0)
        .show(ctx, |ui| {
            ui.with_layout(egui::Layout::top_down(egui::Align::Center), |ui| {
                ui.set_width(420.0);
                ui.add_space(12.0);
                // Native spinner: no animation runtime and no fake percentage.
                ui.add(egui::Spinner::new().size(68.0).color(color));
                ui.add_space(10.0);
                ui.label(RichText::new(label).size(23.0).strong().color(color));
                ui.label(RichText::new(base).monospace().color(theme::TEXT_MUTED));
                ui.label(RichText::new(i18n::t("后台持续检测，连接恢复后自动关闭")).small().color(theme::TEXT_MUTED));
                if notice.failures > 0 || notice.heartbeat_failures > 0 {
                    ui.collapsing(i18n::t("错误详情"), |ui| {
                        if let Some(ms) = notice.status_ms {
                            ui.label(i18n::tf("状态接口耗时：{} ms", &[&ms]));
                        }
                        if let Some(code) = notice.status_http {
                            ui.label(format!("HTTP {code}"));
                            if matches!(code, 401 | 403) {
                                ui.label(i18n::t(gateway::auth::admin_auth_hint(base)));
                            }
                        }
                        if let Some(ms) = notice.heartbeat_ms {
                            ui.label(i18n::tf("心跳耗时：{} ms", &[&ms]));
                        }
                        if let Some(e) = err { ui.label(e); }
                        if let Some(e) = &notice.live_error { ui.label(e); }
                    });
                }
                ui.add_space(10.0);
                ui.horizontal_wrapped(|ui| {
                    if widgets::primary_button(ui, i18n::t("重新连接")).clicked() { retry = true; }
                    if widgets::outline_button(ui, i18n::t("进入设置")).clicked() { settings = true; }
                });
            });
        });
    notice.open = open && !settings;
    (retry, settings)
}

#[cfg(test)]
mod connection_notice_tests {
    use super::*;
    #[test]
    fn heartbeat_cannot_authorize_management_or_reopen_dismissed_notice() {
        let mut n = ConnectionNotice::default();
        let beat = |live| gateway::Heartbeat { live, error: None, elapsed_ms: 1, started: Instant::now() };
        assert!(!n.observe_heartbeat(&beat(Some(true))));
        assert!(n.open); // public heartbeat is not authenticated status
        n.observe(&Snapshot { ok: true, ..Default::default() });
        assert!(!n.observe_heartbeat(&beat(Some(false))));
        assert!(n.observe_heartbeat(&beat(Some(false))));
        assert!(!n.open); // authenticated management remains authoritative
        assert!(!n.observe_heartbeat(&beat(Some(false))));
        assert!(!n.open);
        n.observe(&Snapshot::err("timeout"));
        assert!(!n.open);
        n.observe(&Snapshot::err("timeout"));
        assert!(n.open); // confirmed management failure
        n.open = false;
        n.observe_heartbeat(&beat(Some(false)));
        assert!(!n.open);
        n.observe_heartbeat(&beat(Some(true)));
        assert!(!n.open);
        assert!(!n.observe_heartbeat(&beat(None))); // older backend, unknown
    }

    #[test]
    fn live_heartbeat_does_not_close_auth_failure_or_slow_management_notice() {
        let mut n = ConnectionNotice::default();
        let beat = gateway::Heartbeat { live: Some(true), error: None, elapsed_ms: 5, started: Instant::now() };
        n.observe(&Snapshot { ok: true, status_http: Some(200), ..Default::default() });
        let timeout = Snapshot::err("timeout");
        n.observe(&timeout);
        n.observe_heartbeat(&beat);
        assert!(!n.open);
        n.observe(&timeout);
        n.observe_heartbeat(&beat);
        assert!(n.open);
        assert_eq!(n.label().1, theme::AMBER);
        n.observe(&Snapshot { ok: true, status_http: Some(200), ..Default::default() });
        assert!(!n.open);
        n.observe(&Snapshot { status_http: Some(403), ..Snapshot::err("HTTP 403") });
        n.observe_heartbeat(&beat);
        assert!(n.open);
        assert_eq!(n.status_http, Some(403));
        assert_eq!(n.label().1, theme::AMBER);
        n.observe(&Snapshot { ok: true, status_http: Some(200), ..Default::default() });
        assert!(!n.open);
    }

    #[test]
    fn startup_and_interruption_close_only_on_recovery_or_user_choice() {
        let mut n = ConnectionNotice::default();
        assert!(n.open);
        let fail = Snapshot { live: Some(false), ..Snapshot::err("timeout") };
        n.open = false;
        n.observe(&fail);
        assert!(!n.open);
        n.observe(&Snapshot { ok: true, ..Default::default() });
        assert!(!n.open);
        n.observe(&fail);
        assert!(!n.open);
        n.observe(&fail);
        assert!(n.open);
        n.open = false;
        n.observe(&fail);
        assert!(!n.open);
        n.observe(&Snapshot { ok: true, ..Default::default() });
        n.observe(&Snapshot { status_http: Some(401), live: Some(true), ..Snapshot::err("HTTP 401") });
        assert!(n.open);
    }
}

/// The diagnostic and the live App must identify the same deployment.
fn explicit_deployment_dir(args: &[String], env_dir: Option<String>) -> Option<String> {
    args.iter()
        .filter(|a| a.as_str() != "--print-config-dir" && !a.contains("://"))
        .find(|a| Page::from_arg(a).is_none() && Path::new(a).is_dir())
        .cloned()
        .or_else(|| env_dir.filter(|v| !v.trim().is_empty()))
}
fn resolve_deployment_dir(args: &[String], env_dir: Option<String>, saved_dir: Option<String>) -> String {
    explicit_deployment_dir(args, env_dir)
        .or_else(|| saved_dir.filter(|d| Path::new(d).join("config.yaml").is_file()))
        .unwrap_or_else(|| config_io::discover_config_dir().to_string_lossy().into_owned())
}

#[cfg(test)]
mod deployment_dir_tests {
    use super::*;

    #[test]
    fn diagnostic_and_app_share_positional_env_saved_precedence() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("harbor-dir-{}-{stamp}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let positional = root.join("positional");
        let env = root.join("env");
        let saved = root.join("saved");
        for dir in [&positional, &env, &saved] { std::fs::create_dir(dir).unwrap(); }
        std::fs::write(saved.join("config.yaml"), "{}").unwrap();
        let p=positional.to_string_lossy().into_owned();
        let e=env.to_string_lossy().into_owned();
        let s=saved.to_string_lossy().into_owned();
        let absent=root.join("absent").to_string_lossy().into_owned();
        let arg=vec!["--print-config-dir".into(), p.clone()];
        assert_eq!(resolve_deployment_dir(&arg, Some(e.clone()), Some(s.clone())), p);
        assert_eq!(resolve_deployment_dir(&[absent], Some(e.clone()), Some(s.clone())), e);
        assert_eq!(resolve_deployment_dir(&[], Some("  ".into()), Some(s.clone())), s);
        std::fs::remove_file(saved.join("config.yaml")).unwrap();
        assert_eq!(resolve_deployment_dir(&[], None, Some(s)), config_io::discover_config_dir().to_string_lossy());
        let fallback = config_io::discover_config_dir().to_string_lossy().into_owned();
        for blank in ["", "  ", "\t"] {
            assert_eq!(resolve_deployment_dir(&[], Some(blank.into()), None), fallback);
        }
        let literal = format!("{} ", e);
        assert_eq!(resolve_deployment_dir(&[], Some(literal.clone()), None), literal);
        assert_eq!(explicit_deployment_dir(&arg, Some(e.clone())), Some(p.clone()));
        assert_eq!(explicit_deployment_dir(&[], Some("\t".into())), None);
        assert_eq!(explicit_deployment_dir(&[], None), None);
        for dir in [&positional, &env, &saved] { std::fs::remove_dir(dir).unwrap(); }
        std::fs::remove_dir(root).unwrap();
    }
}

fn main() -> Result<(), eframe::Error> {
    // 诊断开关：打印控制台实际会读写的那份配置目录，然后退出。
    // 用来核对「写的是哪份 config.yaml」—— 部署目录和仓库目录不是一回事，
    // 写错文件时 UI 上完全看不出来（开关照画、点完就回弹）。
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--print-config-dir") {
        let stt = kernel::store::settings::load();
        let dir = PathBuf::from(resolve_deployment_dir(
            &args,
            std::env::var("FAG_GATEWAY_DIR").ok(),
            stt.svc_dir,
        ));
        println!("{}", dir.display());
        println!("config.yaml: {}", dir.join("config.yaml").display());
        println!("keys.yaml:   {}", dir.join("keys.yaml").display());
        return Ok(());
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Agent Harbor Console")
            .with_inner_size([1280.0, 840.0])
            .with_min_inner_size([860.0, 560.0]),
        ..Default::default()
    };
    eframe::run_native(
        "fag-console",
        options,
        Box::new(|cc| Ok(Box::new(App::new(cc)))),
    )
}
