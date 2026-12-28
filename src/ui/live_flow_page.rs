//! Live flow view: real gateway snapshots, not historical trace playback.
use egui::{Color32, Pos2, Rect, Stroke, Ui, Vec2};
use serde::Deserialize;
use std::{collections::BTreeMap, sync::mpsc, time::{Duration, Instant}};

#[derive(Clone, Deserialize)]
pub struct Attempt {
    pub provider: String,
    pub model: String,
    pub status: String,
    pub index: i64,
    #[serde(default, deserialize_with = "decode_upstream_error_status")]
    pub upstream_response_status: Option<u16>,
}
#[derive(Clone, Deserialize)]
pub struct Request {
    pub id: String,
    pub elapsed_ms: u64,
    #[serde(default)]
    pub first_data_ms: Option<u64>,
    #[serde(default)]
    pub first_useful_output_ms: Option<u64>,
    #[serde(default)]
    pub max_useful_output_gap_ms: Option<u64>,
    #[serde(default)]
    pub useful_output_events: Option<u64>,
    pub last_response_ms: Option<u64>,
    #[serde(default)]
    pub last_upstream_ms: Option<u64>,
    #[serde(default)]
    pub upstream_bytes: Option<u64>,
    pub chunks: u64,
    pub bytes: u64,
    pub status: String,
    pub attempts: Vec<Attempt>,
}
const RECENT_MS: u64 = 5_000;

fn event_age_at_display(event_age_ms: Option<u64>, since_snapshot_ms: u64) -> Option<u64> {
    event_age_ms.map(|ms| ms.saturating_add(since_snapshot_ms))
}

fn decode_upstream_error_status<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<u16>, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(value.as_u64().filter(|status| (400..=599).contains(status)).map(|status| status as u16))
}

impl Attempt {
    fn upstream_error_label(&self) -> Option<String> {
        self.upstream_response_status
            .filter(|status| (400..=599).contains(status))
            .map(|status| format!("× 上游返回 HTTP {status}"))
    }

    fn in_progress(&self) -> bool {
        self.index > 0
            && !self.provider.is_empty()
            && matches!(self.status.as_str(), "waiting" | "quality_buffer" | "upstream_ready")
    }

    fn failed_dispatch(&self) -> bool {
        // Core publishes a category, not an HTTP status or an upstream response
        // stage. Only a positive dispatch ID with known failure evidence counts.
        self.index > 0 && !self.provider.is_empty() && matches!(
            self.status.as_str(),
            "failed" | "upstream_error" | "upstream_http_error" | "provider_unreachable"
            | "rate_limited" | "quota_exhausted" | "auth_failed" | "provider_forbidden"
            | "waf_blocked" | "region_forbidden" | "model_forbidden" | "model_not_found"
            | "empty_response" | "malformed_stream" | "quality_rejected" | "timeout"
            | "gateway_deadline" | "invalid_request" | "io_error" | "serialization_error"
        )
    }
}

impl Request {
    fn active(&self) -> bool { matches!(self.status.as_str(), "waiting" | "responding") }
    fn active_attempt(&self) -> Option<&Attempt> {
        if !self.active() { return None; }
        self.attempts.last().filter(|attempt| attempt.in_progress())
    }
    fn returning(&self, since_snapshot_ms: u64) -> bool {
        self.active() && event_age_at_display(self.last_response_ms, since_snapshot_ms).is_some_and(|ms| ms < RECENT_MS)
    }
    fn upstream_returning(&self, since_snapshot_ms: u64) -> bool {
        self.active() && event_age_at_display(self.last_upstream_ms, since_snapshot_ms).is_some_and(|ms| ms < RECENT_MS)
    }
    fn observed_upstream_sse_bytes(&self) -> Option<u64> {
        // The upstream meter counts nonempty normalized data frames. Old rows
        // can omit the counter, and its initial zero does not identify transport.
        self.upstream_bytes.filter(|bytes| *bytes > 0)
    }
    fn upstream_sse_label(&self) -> String {
        self.observed_upstream_sse_bytes()
            .map_or_else(|| "未观测".into(), |bytes| format!("{bytes} B"))
    }
    fn downstream_sse_label(&self) -> String {
        // A timestamp or counter can provide evidence independently of the
        // upstream meter. Zero bytes with an observed enqueue is still zero.
        if self.bytes > 0 || self.chunks > 0 || self.last_response_ms.is_some() {
            format!("{} B / {} 块", self.bytes, self.chunks)
        } else {
            "未观测".into()
        }
    }
    fn useful_first_ms(&self) -> Option<u64> {
        self.first_useful_output_ms.filter(|_| self.useful_output_events.is_some_and(|events| events >= 1))
    }
    fn useful_gap_ms(&self) -> Option<u64> {
        self.max_useful_output_gap_ms.filter(|_| self.useful_output_events.is_some_and(|events| events >= 2))
    }
    fn label(&self, since_snapshot_ms: u64) -> &str {
        match self.status.as_str() {
            "waiting" if self.upstream_returning(since_snapshot_ms) => "上游返回 / 等待下游",
            "waiting" if self.attempts.last().is_some_and(|a| a.status=="quality_buffer") => "上游质量检查",
            "waiting" if self.attempts.last().is_some_and(|a| a.status=="upstream_ready") => "上游已响应 / 等待转发",
            "waiting" => "等待响应",
            "responding" if self.returning(since_snapshot_ms) => "近期有响应",
            "responding" => "近期无新数据",
            "finished" => "已结束",
            "failed" => "失败",
            "cancelled" => "取消",
            _ => "未知",
        }
    }
}
// Values describe the gateway's output events, not token counts, time
// at the client, or silence before first or after last useful output.
fn output_ms(value: Option<u64>) -> String {
    match value {
        Some(ms) if ms < 1000 => format!("{ms} ms"),
        Some(ms) => format!("{:.2} s", ms as f64 / 1000.0),
        None => "—".into(),
    }
}

fn p95_ms(mut values: Vec<u64>) -> Option<u64> {
    values.sort_unstable();
    values.get((values.len() * 95).div_ceil(100).saturating_sub(1)).copied()
}

fn show_useful_output(ui: &mut Ui, request: &Request) {
    ui.horizontal_wrapped(|ui| {
        ui.label(format!("网关首条有效输出：{}", output_ms(request.useful_first_ms())));
        ui.label(format!("最长有效输出间隔：{}", output_ms(request.useful_gap_ms())));
    });
}

// Request counters span the whole request. Attribute their delta to a provider
// only when both samples cover the same attempt; status changes are expected.
fn same_attempt_rate(old: &Request, new: &Request, seconds: f64) -> Option<f64> {
    if old.active_attempt().is_none() || new.active_attempt().is_none()
        || old.attempts.len() != new.attempts.len()
        || !old.attempts.iter().zip(&new.attempts).all(|(a, b)| {
            a.index == b.index && a.provider == b.provider && a.model == b.model
        })
        || !(0.5..=6.0).contains(&seconds)
    {
        return None;
    }
    // Do not report an untouched request meter as a provider rate.
    // An unchanged nonzero SSE counter still yields a measured 0 B/s.
    Some(new.observed_upstream_sse_bytes()?.checked_sub(old.upstream_bytes?)? as f64 / seconds)
}

// The vertical scroll area can inherit a wide minimum from earlier widgets;
// graph and detail layout must not use that width beyond the actual viewport.
fn visible_width(ui: &Ui) -> f32 {
    let right = ui.clip_rect().intersect(ui.ctx().content_rect()).right();
    ui.available_width().min(right - ui.cursor().left()).max(1.0)
}

fn visible_height(ui: &Ui) -> f32 {
    let bottom = ui.clip_rect().intersect(ui.ctx().content_rect()).bottom();
    (bottom - ui.cursor().top()).max(1.0)
}

/// Topology canvas budget inside the visible area. 24 rails at 52px are
/// 1298px tall; without a cap (and with no outer page scroll) the detail
/// sections below become unreachable, especially in a 900x560 window.
/// The canvas scrolls inside this budget instead; graph_only may use
/// most of the remaining height, otherwise detail keeps its share.
fn topology_budget(available: f32, graph_only: bool) -> f32 {
    if graph_only { (available - 150.0).clamp(160.0, 760.0) }
    else { (available * 0.38).clamp(130.0, 380.0) }
}

/// Use the real viewport remainder for triage, not the old 240/310pt
/// viewport-independent ceilings. The list has its own two-line header;
/// the execution-chain header is inside its scroll area. At narrower
/// widths the two cards stack and must share, not each claim, the remainder.
// Narrow overview shares one visible viewport with triage. Reserve body
// space for the request list and execution chain before assigning the rails;
// optional measurements/channel chips get their own explicit reserve.
fn compact_topology_budget(remaining:f32, measurement_open:bool, channel_chips:bool) -> f32 {
    const DETAIL_RESERVE:f32=160.0; // two list rows + detail / group headers
    const MEASUREMENT_RESERVE:f32=54.0;
    const CHIP_RESERVE:f32=70.0;
    let tail=DETAIL_RESERVE
        + if measurement_open {MEASUREMENT_RESERVE}else{0.0}
        + if channel_chips {CHIP_RESERVE}else{0.0};
    // If a smaller viewport cannot fit the minimum, preserve the detail
    // reserve rather than growing the canvas past the visible area.
    let budget=(remaining-tail).clamp(32.0,230.0);
    // On short windows keep the existing two-rail minimum when it fits;
    // do not spend valuable triage room on a dangling third rail label.
    // The real channel rows remain in the same scrollable canvas.
    let complete=((budget-RAIL_HEADER_HEIGHT)/RAIL_HEIGHT).floor();
    if complete>=2.0 {RAIL_HEADER_HEIGHT+complete*RAIL_HEIGHT}else{budget}
}

fn detail_panel_budget(remaining: f32, short: bool, side_by_side: bool) -> (f32, f32) {
    if side_by_side {
        let detail = (remaining - if short { 16.0 } else { 24.0 }).max(60.0);
        let list = (detail - if short { 31.0 } else { 52.0 }).max(36.0);
        (list, detail)
    } else {
        let each = ((remaining - 106.0) * 0.5).max(32.0);
        (each, each)
    }
}

#[derive(Clone, Deserialize)]
pub struct Counters {
    instance: String,
    sample_ms: u64,
    started: u64,
    finished: u64,
    failed: u64,
    cancelled: u64,
    upstream_bytes: u64,
    downstream_bytes: u64,
}
#[derive(Default)]
struct Interval {
    seconds: f64,
    started: u64,
    finished: u64,
    failed: u64,
    cancelled: u64,
    upstream_bps: f64,
    downstream_bps: f64,
}
fn interval(old: &Counters, new: &Counters) -> Option<Interval> {
    if old.instance != new.instance { return None; }
    let seconds = new.sample_ms.checked_sub(old.sample_ms)? as f64 / 1000.0;
    if !(0.5..=6.0).contains(&seconds) { return None; }
    Some(Interval {
        seconds,
        started: new.started.checked_sub(old.started)?,
        finished: new.finished.checked_sub(old.finished)?,
        failed: new.failed.checked_sub(old.failed)?,
        cancelled: new.cancelled.checked_sub(old.cancelled)?,
        upstream_bps: new.upstream_bytes.checked_sub(old.upstream_bytes)? as f64 / seconds,
        downstream_bps: new.downstream_bytes.checked_sub(old.downstream_bytes)? as f64 / seconds,
    })
}
#[derive(Deserialize)]
pub struct Snapshot {
    pub available: bool,
    #[serde(default)]
    pub counters: Option<Counters>,
    #[serde(default)]
    pub dropped: u64,
    #[serde(default)]
    pub requests: Vec<Request>,
}
#[derive(Default)]
struct ExactSelection {
    id: Option<String>,
    cancellation: Option<std::sync::Arc<()>>,
    worker: Option<mpsc::Receiver<Result<Option<crate::gateway::ExactTrace>, String>>>,
    result: Option<Result<Option<crate::gateway::ExactTrace>, String>>,
}

impl ExactSelection {
    fn retain(&mut self, id: Option<&str>) {
        if self.id.as_deref() != id { *self = Self::default(); }
    }

    fn poll(&mut self) {
        let Some(rx) = &self.worker else { return; };
        match rx.try_recv() {
            Ok(result) => { self.worker = None; self.result = Some(result); }
            Err(mpsc::TryRecvError::Disconnected) => {
                self.worker = None;
                self.result = Some(Err("精确轨迹查询已结束".into()));
            }
            Err(mpsc::TryRecvError::Empty) => {}
        }
    }

    fn start(&mut self, base: &str, id: String, ctx: &egui::Context) {
        let (tx, rx) = mpsc::channel();
        self.id = Some(id.clone());
        self.worker = Some(rx);
        self.result = None;
        let live = std::sync::Arc::new(());
        let cancellation = std::sync::Arc::downgrade(&live);
        self.cancellation = Some(live);
        let base = base.to_owned();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            for attempt in 0..3 {
                if cancellation.strong_count() == 0 { break; }
                let result = crate::gateway::fetch_exact_trace(&base, &id);
                if !matches!(&result, Ok(None)) || attempt == 2 {
                    let _ = tx.send(result);
                    ctx.request_repaint();
                    break;
                }
                std::thread::sleep(Duration::from_millis(250));
            }
        });
    }
}

/// Time at which the worker finished receiving and decoding its response.
/// The UI can remain hidden long after this receipt was queued.
struct SnapshotReceipt {
    completed_at: Instant,
    result: Result<Snapshot, String>,
}

impl SnapshotReceipt {
    fn completed(result: Result<Snapshot, String>) -> Self {
        Self { completed_at: Instant::now(), result }
    }
}

/// Bounded, display-only provider summary from actual dispatched attempts.
/// Names are UTF-8 safe but potentially shortened; do not use them as route keys.
#[derive(Clone, Copy)]
pub(crate) struct PreviewGroup {
    name: [u8; 96],
    name_len: u8,
    pub active: usize,
    pub returning: usize,
    pub failures: usize,
    pub rate: Option<f64>,
}

impl PreviewGroup {
    pub(crate) fn from_sample(name: &str, active: usize, returning: usize,
        failures: usize, rate: Option<f64>) -> Self {
        let mut bytes = [0; 96];
        let len = if name.len() <= bytes.len() {
            bytes[..name.len()].copy_from_slice(name.as_bytes());
            name.len()
        } else {
            let mut end = bytes.len() - "…".len();
            while !name.is_char_boundary(end) { end -= 1; }
            bytes[..end].copy_from_slice(&name.as_bytes()[..end]);
            bytes[end..end + "…".len()].copy_from_slice("…".as_bytes());
            end + "…".len()
        };
        Self { name: bytes, name_len: len as u8, active, returning, failures, rate }
    }

    pub(crate) fn name(&self) -> &str {
        std::str::from_utf8(&self.name[..usize::from(self.name_len)]).unwrap_or("—")
    }
}

/// All request counts describe one retained fresh sample, not throughput,
/// complete history, unique dispatch totals, or client delivery receipts.
/// Optional global rates are real measured deltas over a compatible interval.
#[derive(Clone, Copy, Default)]
pub(crate) struct LivePreview {
    pub active_attempts: usize,
    pub upstream_recent: usize,
    pub downstream_recent: usize,
    pub age_ms: u64,
    pub active_requests: usize,
    pub waiting_requests: usize,
    pub active_first_data_observed: usize,
    pub active_useful_output_observed: usize,
    pub failed_requests_retained: usize,
    pub dropped: u64,
    pub groups: [Option<PreviewGroup>; 3],
    pub remaining_groups: usize,
    pub remaining_group_active: usize,
    pub unassigned_active_requests: usize,
    pub sample_started_per_second: Option<f64>,
    pub sample_upstream_bps: Option<f64>,
    pub sample_downstream_bps: Option<f64>,
    pub sample_first_data_p95_ms: Option<u64>,
    pub sample_useful_first_p95_ms: Option<u64>,
}

#[derive(Default)]
pub struct LiveUi {
    snapshot: Option<Snapshot>,
    worker: Option<mpsc::Receiver<SnapshotReceipt>>,
    worker_invalidated: bool,
    // Keep the last drawing, but do not treat a pre-pause sample as current.
    awaiting_resumed_snapshot: bool,
    started: Option<Instant>,
    received: Option<Instant>,
    base: String,
    error: Option<String>,
    selected: Option<String>,
    exact: ExactSelection,
    provider: Option<String>,
    paused: bool,
    graph_only: bool,
    motion: bool,
    measurement_open: Option<bool>,
    rates: BTreeMap<String, f64>,
    previous_at: Option<Instant>,
    interval: Option<Interval>,
}
impl LiveUi {
    fn sync_base(&mut self, base: &str) {
        if self.base != base {
            let motion = self.motion;
            *self = Self::default();
            self.base = base.to_owned();
            self.motion = motion;
        }
    }
    fn poll(&mut self, ctx: &egui::Context, base: &str) {
        if self.paused {
            self.awaiting_resumed_snapshot = true;
        }
        if let Some(rx) = &self.worker {
            // Drain, but never publish a reply which crossed a pause.
            self.worker_invalidated |= self.paused;
            match rx.try_recv() {
                Ok(_) | Err(mpsc::TryRecvError::Disconnected) if self.worker_invalidated => {
                    self.worker = None;
                    self.worker_invalidated = false;
                }
                Ok(SnapshotReceipt { completed_at, result: Ok(s) }) if s.available => {
                    self.rates.clear();
                    let previous = (!self.awaiting_resumed_snapshot).then_some(self.snapshot.as_ref()).flatten();
                    if let (Some(old), Some(at)) = (previous, self.previous_at) {
                        let seconds = match (&old.counters, &s.counters) {
                            (Some(a), Some(b)) if a.instance == b.instance => {
                                b.sample_ms.checked_sub(a.sample_ms).map(|ms| ms as f64 / 1000.0)
                            }
                            (None, None) => completed_at.checked_duration_since(at).map(|d| d.as_secs_f64()),
                            _ => None,
                        };
                        if let Some(seconds) = seconds.filter(|v| (0.5..=6.0).contains(v)) {
                            let old_rows: BTreeMap<_,_> = old.requests.iter().map(|r|(&r.id,r)).collect();
                            for r in &s.requests {
                                if let Some(rate) = old_rows.get(&r.id).and_then(|prev| same_attempt_rate(prev, r, seconds)) {
                                    self.rates.insert(r.id.clone(), rate);
                                }
                            }
                        }
                    }
                    self.interval = previous.and_then(|old| interval(old.counters.as_ref()?, s.counters.as_ref()?));
                    self.awaiting_resumed_snapshot = false;
                    self.previous_at = Some(completed_at);
                    self.snapshot = Some(s); self.received = Some(completed_at); self.error = None; self.worker = None;
                }
                Ok(SnapshotReceipt { result: Ok(_), .. }) => { self.error = Some("监控快照暂不可用".into()); self.worker = None; }
                Ok(SnapshotReceipt { result: Err(e), .. }) => { self.error = Some(e); self.worker = None; }
                Err(mpsc::TryRecvError::Disconnected) => { self.worker = None; self.error = Some("监控任务结束".into()); }
                _ => {}
            }
        }
        if !self.paused && self.worker.is_none() && self.started.is_none_or(|t| t.elapsed() >= Duration::from_secs(2)) {
            let (tx, rx) = mpsc::channel();
            self.worker = Some(rx);
            self.started = Some(Instant::now());
            let base = base.to_owned();
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                let result = crate::gateway::fetch_live_flow(&base);
                let _ = tx.send(SnapshotReceipt::completed(result));
                ctx.request_repaint();
            });
        }
        if !self.paused { ctx.request_repaint_after(Duration::from_millis(500)); }
    }
    /// Dashboard shares this sampler; never launch a second worker for the same base.
    /// A paused, stale or failed sample is not evidence of current traffic.
    pub(crate) fn dashboard_preview(&mut self, ctx: &egui::Context, base: &str) -> Option<LivePreview> {
        self.sync_base(base);
        self.poll(ctx, base);
        self.fresh_dashboard_preview()
    }

    fn fresh_dashboard_preview(&self) -> Option<LivePreview> {
        let age_ms = u64::try_from(self.received?.elapsed().as_millis()).ok()?;
        if self.paused || self.awaiting_resumed_snapshot || self.error.is_some() || age_ms >= RECENT_MS {
            return None;
        }
        let s = self.snapshot.as_ref()?;
        if !s.available { return None; }
        let mut preview = LivePreview {
            active_attempts: s.requests.iter().filter(|r| r.active_attempt().is_some()).count(),
            upstream_recent: s.requests.iter().filter(|r| r.upstream_returning(age_ms)).count(),
            downstream_recent: s.requests.iter().filter(|r| r.returning(age_ms)).count(),
            age_ms,
            active_requests: s.requests.iter().filter(|r| r.active()).count(),
            // "waiting" is Core's published request state, not proof that no
            // first byte was ever received on a previous attempt.
            waiting_requests: s.requests.iter().filter(|r| r.status == "waiting").count(),
            active_first_data_observed: s.requests.iter()
                .filter(|r| r.active() && r.first_data_ms.is_some()).count(),
            active_useful_output_observed: s.requests.iter()
                .filter(|r| r.active() && r.useful_output_events.is_some_and(|events| events > 0)).count(),
            failed_requests_retained: s.requests.iter().filter(|r| r.status == "failed").count(),
            dropped: s.dropped,
            sample_started_per_second: self.interval.as_ref().map(|v| v.started as f64 / v.seconds),
            sample_upstream_bps: self.interval.as_ref().map(|v| v.upstream_bps),
            sample_downstream_bps: self.interval.as_ref().map(|v| v.downstream_bps),
            sample_first_data_p95_ms: p95_ms(s.requests.iter().filter_map(|r| r.first_data_ms).collect()),
            sample_useful_first_p95_ms: p95_ms(s.requests.iter().filter_map(Request::useful_first_ms).collect()),
            ..Default::default()
        };
        preview.unassigned_active_requests = preview.active_requests.saturating_sub(preview.active_attempts);
        // Share LiveFlow's actual attribution rules (positive dispatch IDs,
        // no upstream return attribution across attempts without byte delta).
        let rows = channel_rows(&s.requests, &self.rates, age_ms, true);
        let mut ordered: Vec<_> = rows.iter().collect();
        ordered.sort_by(|(a_name, a), (b_name, b)|
            b.failures.cmp(&a.failures).then_with(|| b.active.cmp(&a.active))
                .then_with(|| a_name.cmp(b_name)));
        for (index, (name, row)) in ordered.into_iter().enumerate() {
            if let Some(slot) = preview.groups.get_mut(index) {
                *slot = Some(PreviewGroup::from_sample(name, row.active, row.returning, row.failures, row.rate));
            } else {
                preview.remaining_groups += 1;
                preview.remaining_group_active += row.active;
            }
        }
        Some(preview)
    }

    pub fn show(&mut self, ui: &mut Ui, base: &str) {
        self.sync_base(base);
        let short = ui.ctx().viewport_rect().height() <= 640.0;
        if short {
            ui.spacing_mut().item_spacing.y=3.0;
            ui.spacing_mut().interact_size.y=22.0;
        }
        let mut measurements=self.measurement_open.unwrap_or(!short && ui.ctx().viewport_rect().height()>=900.0);
        ui.add_space(if short {2.0} else {8.0});
        if !short {ui.heading("实时双向流");}
        ui.horizontal_wrapped(|ui| {
            if short {ui.heading("实时双向流");}
            ui.checkbox(&mut self.paused, "暂停");
            ui.checkbox(&mut self.graph_only, "拓扑专注");
            ui.checkbox(&mut self.motion, "流动效果")
                .on_hover_text("关闭后仍显示方向、活动和异常；只在新鲜的有效流上动。");
            ui.checkbox(&mut measurements,"测量细节")
                .on_hover_text("显示或折叠采样定义、首包、速率和有效输出证据。");
            if self.provider.is_some() && ui.button("全部渠道").clicked() {
                self.provider = None;
            }
        });
        self.measurement_open=Some(measurements);
        self.poll(ui.ctx(), base);
        let received_age_ms = self.received.map(|t| u64::try_from(t.elapsed().as_millis()).unwrap_or(u64::MAX));
        let fresh = !self.paused && !self.awaiting_resumed_snapshot && self.error.is_none()
            && received_age_ms.is_some_and(|ms| ms < RECENT_MS);
        // Age event times against one monotonic timestamp per frame. A paused or
        // unavailable view is a frozen snapshot, not a claim about current traffic.
        let since_snapshot_ms = if fresh { received_age_ms.unwrap_or(0) } else { 0 };
        if !fresh {
            ui.small(if self.paused && self.snapshot.is_some() { "已暂停 · 显示最后快照" }
                else if self.paused { "已暂停 · 尚无监控快照" }
                else if self.snapshot.is_some() { "实时数据暂不可用 · 显示最后快照" }
                else { "尚未收到监控快照" });
        }
        if let Some(e) = &self.error { ui.label(e); }
        if !fresh { self.exact = ExactSelection::default(); }
        let Some(s) = &self.snapshot else { self.exact = ExactSelection::default(); ui.label("等待支持 /admin/live-flow 的 Harbor 内核"); return; };
        let active = s.requests.iter().filter(|r| r.active()).count();
        let returning = s.requests.iter().filter(|r| r.returning(since_snapshot_ms)).count();
        let upstream = s.requests.iter().filter(|r| r.upstream_returning(since_snapshot_ms)).count();
        let failed = s.requests.iter().filter(|r| r.status == "failed").count();
        let sample = self.interval.as_ref().filter(|_| fresh);
        let palette = RailPalette::new(ui.visuals().dark_mode);
        let groups = channel_rows(&s.requests, &self.rates, since_snapshot_ms, fresh);
        // Six-metric strip (same snapshot) above topology; page itself
        // does not scroll — long lists scroll inside their own areas.
        {
            let waiting=s.requests.iter().filter(|r|r.status=="waiting").count();
            let useful=s.requests.iter().filter(|r|r.active()&&r.useful_output_events.is_some_and(|e|e>0)).count();
            let first=p95_ms(s.requests.iter().filter_map(|r|r.first_data_ms).collect());
            // Copy rule: full names first; only the narrow 3-column strip
            // abbreviates, and the abbreviation carries the full name on
            // hover. 下游入队 is already the full name at every width.
            let column_count=if visible_width(ui)>=640.0 {6} else {3};
            let first_label=if column_count==6 {"采样首包P95"} else {"首包P95*"};
            let metrics=[("在途",active.to_string()),("等待态",waiting.to_string()),
                ("有效输出",useful.to_string()),("下游入队",returning.to_string()),
                (first_label,output_ms(first)),("保留失败",failed.to_string())];
            ui.columns(column_count,|cols|{
                for (i,col) in cols.iter_mut().enumerate(){
                    for (label,value) in metrics.iter().skip(i).step_by(column_count){
                        let render_metric=|ui:&mut Ui| {
                            let label_resp=ui.small(*label);
                            if *label=="首包P95*" || *label=="采样首包P95" {
                                label_resp.on_hover_text("采样首包P95（实时样本观测，非历史 P50）；成功事件无源，不列。");
                            }
                            ui.label(egui::RichText::new(value).monospace().size(if short {15.0} else {18.0}).strong());
                        };
                        if short && column_count==6 {
                            col.horizontal_wrapped(render_metric);
                        } else {render_metric(col);}
                    }
                }
            });
            if !short {ui.small("首包为实时样本观测，非历史 P50；成功事件无源，不列。");}
        }
        { let ui=&mut *ui;
            ui.add_space(if short {3.0} else {8.0});
            egui::Frame::group(ui.style()).inner_margin(if short {6.0} else {12.0}).show(ui, |ui| {
                if !short {ui.strong("流向总览");}
                ui.horizontal_wrapped(|ui| {
                    if short {ui.strong("流向总览");}
                    ui.small(if fresh { "实时采样" } else { "最后快照" });
                    ui.small(format!("活跃 {active} · 保留失败请求 {failed}"));
                    if s.dropped > 0 { ui.colored_label(palette.amber, format!("采集丢弃 {}", s.dropped)); }
                });
                if !short {ui.add_space(4.0);}
                let up_rate = sample.map(|v| v.upstream_bps);
                let down_rate = sample.map(|v| v.downstream_bps);
                if visible_width(ui) >= 640.0 {
                    ui.horizontal_wrapped(|ui| {
                        ui.colored_label(palette.request, "实线 → 派发");
                        ui.colored_label(palette.response, "虚线 ← SSE 返回 / 入队");
                        ui.colored_label(palette.failure, "× 派发失败（发生段未记录）");
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.label(format!("全局上游 SSE 接收 · {}", rate_label(up_rate, fresh)));
                        ui.label(format!("全局下游 SSE 入队 · {}", rate_label(down_rate, fresh)));
                    });
                    let remaining = visible_height(ui);
                    let budget = if short && !self.graph_only {
                        compact_topology_budget(remaining,measurements,groups.len()>RAIL_LIMIT)
                    } else { topology_budget(remaining, self.graph_only) };
                    let mut picked = None;
                    egui::ScrollArea::vertical().id_salt("live_topology")
                        .max_height(budget).min_scrolled_height(0.0).auto_shrink([false, true])
                        .show(ui, |ui| {
                            picked = paint_rails(
                                ui, &groups, self.provider.as_deref(), active, returning,
                                fresh, self.motion, palette,
                            );
                        });
                    if let Some(provider) = picked {
                        self.provider = Some(provider);
                        self.graph_only = false;
                    }
                } else {
                    ui.label(format!("请求入口 → Harbor → 渠道 · {active} 活跃"));
                    ui.horizontal_wrapped(|ui| {
                        ui.colored_label(palette.response, "渠道 → Harbor · 全局 SSE 接收");
                        ui.label(format!("{upstream} 条 · {}", rate_label(up_rate, fresh)));
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.colored_label(palette.request, "Harbor → 请求入口 · 全局 SSE 入队");
                        ui.label(format!("{returning} 条 · {}", rate_label(down_rate, fresh)));
                    });
                }
                if active == 0 {
                    ui.small(if fresh { "采样内无活跃请求" } else { "快照内无活跃请求" });
                }
                if visible_width(ui) < 640.0 || groups.len() > RAIL_LIMIT {
                    egui::ScrollArea::vertical().id_salt("live_channel_chips")
                        .max_height(64.0).auto_shrink([false, true]).show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        for (name, row) in &groups {
                            if ui.selectable_label(
                                self.provider.as_ref() == Some(name),
                                format!("{name} · {} 活跃 / {} 派发失败", row.active, row.failures),
                            ).clicked() {
                                self.provider = Some(name.clone());
                                self.graph_only = false;
                            }
                        }
                    });
                    });
                }
            });
            if measurements {
                egui::ScrollArea::vertical().id_salt("live_measurement")
                    .max_height(if short {48.0} else {160.0}).auto_shrink([false,true]).show(ui,|ui| {
                let first_data = p95_ms(s.requests.iter().filter_map(|r| r.first_data_ms).collect());
                let first_output = p95_ms(s.requests.iter().filter_map(Request::useful_first_ms).collect());
                let max_gap = s.requests.iter().filter_map(Request::useful_gap_ms).max();
                ui.horizontal_wrapped(|ui| {
                    ui.label(format!("样本下游 SSE 首数据 P95 {}", output_ms(first_data)));
                    ui.label(format!("样本网关首条有效输出 P95 {}", output_ms(first_output)));
                    ui.label(format!("样本最长有效输出间隔 {}", output_ms(max_gap)));
                });
                if let Some(v) = sample {
                    let total = v.finished.saturating_add(v.failed);
                    let success = (total > 0).then(|| format!("{:.1}%", 100.0 * v.finished as f64 / total as f64));
                    ui.horizontal_wrapped(|ui| {
                        ui.label(format!("短区间请求速率 {:.1}/min", 60.0 * v.started as f64 / v.seconds));
                        ui.label(format!("完成 {:.1}/s", v.finished as f64 / v.seconds));
                        ui.label(format!("区间成功率 {}", success.as_deref().unwrap_or("—")));
                        ui.label(format!("区间取消 {}", v.cancelled));
                    });
                }
                ui.small("首包为实时样本观测，非历史 P50；成功事件无源，不列。");
                ui.small("全局字节速率是内核归一化的上游 SSE 数据帧和下游 SSE 入队计数差值，不随渠道筛选。渠道速率仅在活跃样本均可归因时显示。");
                ui.small("SSE 字节和有效输出不是总流量、客户端收包或 Token 计量。未观测不代表未发送。请求速率是短区间折算，成功率不含取消。");
                });
            }
            if self.graph_only { self.exact = ExactSelection::default(); return; }
            ui.add_space(if short {3.0} else {8.0});
            let rows: Vec<_> = s.requests.iter().rev().filter(|r| {
                self.provider.as_ref().is_none_or(|name| {
                    r.attempts.iter().any(|a| a.index > 0 && &a.provider == name)
                })
            }).collect();
            let (red, orange, green) = (palette.failure, palette.amber, palette.response);
            if self.selected.is_none() || !rows.iter().any(|r|self.selected.as_ref()==Some(&r.id)) { self.selected=rows.first().map(|r|r.id.clone()); }
            let remaining = visible_height(ui);
            let side_by_side = visible_width(ui) >= 670.0;
            let (list_h, detail_h) = detail_panel_budget(remaining, short, side_by_side);
            // Side-by-side triage cards own the remaining height together;
            // sparse data stays sparse, but more real records can be seen at
            // once instead of the page ending halfway down a tall viewport.
            let list = |ui:&mut Ui, selected:&mut Option<String>| {
                ui.strong("并发与近期请求");
                ui.small(self.provider.as_ref().map_or_else(
                    || format!("{} 条保留记录", rows.len()),
                    |name| format!("渠道 {name} · {} 条保留记录", rows.len()),
                ));
                egui::ScrollArea::vertical().id_salt("live_requests").max_height(list_h).min_scrolled_height(0.0)
                    .auto_shrink([false, !side_by_side]).show(ui,|ui| {
                    if rows.is_empty() {
                        ui.small(if self.provider.is_some() { "筛选内无保留请求" }
                            else if fresh { "采样内无保留请求" } else { "快照内无保留请求" });
                    }
                    for r in &rows {
                        let color=if r.status=="failed" {red} else if r.returning(since_snapshot_ms) {green} else if r.active() {orange} else {ui.visuals().text_color()};
                        let short=r.id.strip_prefix("flow-").unwrap_or(&r.id).chars().take(12).collect::<String>();
                        let label=format!("#{}  ·  {}  ·  {:.1}s",short,r.label(since_snapshot_ms),r.elapsed_ms as f64/1000.0);
                        let resp=ui.selectable_label(selected.as_ref()==Some(&r.id),egui::RichText::new(label).strong());
                        if resp.on_hover_text(&r.id).clicked() { *selected=Some(r.id.clone()); }
                        let provider = r.attempts.iter().rev().find(|a| a.index > 0)
                            .map(|a| a.provider.as_str()).unwrap_or("未记录派发");
                        ui.colored_label(color, format!("{provider} · 本请求 SSE 入队 {}", r.downstream_sse_label()));
                        ui.separator();
                    }
                });
            };
            let mut requested = None;
            let mut detail = |ui:&mut Ui, selected:&Option<String>, exact:&mut ExactSelection| {
                exact.retain(selected.as_deref());
                exact.poll();
                ui.strong("单请求实际执行链");
                let Some(r)=selected.as_ref().and_then(|id|s.requests.iter().find(|r|&r.id==id)) else {ui.small("选择请求查看执行链");return;};
                let identity=|ui:&mut Ui|{
                    ui.label(egui::RichText::new(&r.id).small().monospace())
                        .on_hover_text("网关生成的实时观测编号。");
                };
                if short {
                    // Above the longer output/trace history, the exact
                    // selected observation and latest explicitly reported
                    // HTTP error are immediately useful in incident triage.
                    // A prior error does not imply terminal request failure,
                    // nor that the downstream client received an HTTP error.
                    identity(ui);
                    if let Some((a,label))=r.attempts.iter().rev()
                        .filter(|a|a.index>0&&!a.provider.is_empty())
                        .find_map(|a|a.upstream_error_label().map(|label|(a,label))) {
                        ui.horizontal_wrapped(|ui|{
                            ui.colored_label(red,label).on_hover_text("最近已记录的上游 HTTP 错误；不代表请求最终失败或客户端收到了该错误。");
                            ui.small(format!("#{} · {}",a.index,a.provider))
                                .on_hover_text(format!("最近已记录的上游错误尝试：#{} · {} / {}",a.index,a.provider,a.model));
                        });
                    }
                }
                ui.horizontal_wrapped(|ui| {
                    ui.label(egui::RichText::new(r.label(since_snapshot_ms)).strong());
                    ui.small(format!("{:.1}s · 上游 SSE 接收 {} / 下游 SSE 入队 {}",
                        r.elapsed_ms as f64 / 1000.0, r.upstream_sse_label(), r.downstream_sse_label()));
                });
                show_useful_output(ui, r);
                if !short {identity(ui);}
                if fresh && crate::gateway::canonical_observation_id(&r.id) {
                    if ui.add_enabled(exact.worker.is_none(), egui::Button::new("查看精确请求轨迹")).clicked() {
                        requested = Some(r.id.clone());
                    }
                    if exact.worker.is_some() {
                        ui.small("正在查询精确轨迹");
                    }
                    match &exact.result {
                        Some(Ok(Some(trace))) => {
                            ui.strong("请求轨迹（已记录）");
                            ui.small(format!("请求 ID：{}", trace.request_id));
                            ui.small(format!("已记录 {} 次尝试", trace.attempts.len()));
                            egui::ScrollArea::vertical().id_salt("live_exact_attempts")
                                .max_height(160.0).show(ui, |ui| {
                            for attempt in &trace.attempts {
                                let status = match (attempt.success, attempt.dispatched) {
                                    (true, Some(true)) => "成功",
                                    (_, Some(false)) => "未派发",
                                    (false, Some(true)) => "失败",
                                    _ => "派发状态未记录",
                                };
                                ui.label(format!("#{} {} / {} · {status}", attempt.attempt_index,
                                    attempt.provider, attempt.model));
                            }
                            });
                        }
                        Some(Ok(None)) => { ui.small("尚无这条请求的已记录轨迹，可稍后重试"); }
                        Some(Err(e)) => { ui.small(e); }
                        None => {}
                    }
                }
                let age_label = if fresh { "最近下游 SSE 入队" } else { "快照内最近下游 SSE 入队" };
                let age = event_age_at_display(r.last_response_ms, since_snapshot_ms);
                ui.small(format!("{age_label}：{}",age.map(|ms|format!("{:.1}s 前",ms as f64/1000.0)).unwrap_or_else(||"尚无记录".into())));
                let current_index = r.active_attempt().map(|a| a.index);
                let mut dispatched = r.attempts.iter().filter(|a| a.index > 0).peekable();
                while let Some(a) = dispatched.next() {
                    let (color, status) = match a.status.as_str() {
                        "waiting" => (orange, "等待上游"),
                        "quality_buffer" => (orange, "质量检查"),
                        "upstream_ready" => (green, "已响应"),
                        "success" | "completed" => (green, "完成"),
                        "cancelled" => (palette.muted, "取消"),
                        _ if a.failed_dispatch() => (red, a.status.as_str()),
                        _ => (palette.muted, a.status.as_str()),
                    };
                    egui::Frame::group(ui.style()).stroke(Stroke::new(1.0, palette.border)).inner_margin(9.0).show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.strong(format!("#{}  {}", a.index, a.provider));
                            ui.colored_label(color, status);
                            if current_index == Some(a.index) { ui.small("当前尝试"); }
                        });
                        ui.label(egui::RichText::new(&a.model).monospace());
                        if let Some(label) = a.upstream_error_label() {
                            ui.colored_label(red, label)
                                .on_hover_text("已收到上游 HTTP 错误响应，不代表已向客户端返回数据。");
                        }
                    });
                    if dispatched.peek().is_some() { ui.add_space(4.0); }
                }
                if !r.attempts.iter().any(|a| a.index > 0) { ui.small("暂无已记录的上游派发"); }
            };
            if side_by_side {
                ui.columns(2,|cols| {
                    egui::Frame::group(cols[0].style()).inner_margin(if short {5.0} else {10.0}).show(&mut cols[0],|ui|list(ui,&mut self.selected));
                    egui::Frame::group(cols[1].style()).inner_margin(if short {5.0} else {10.0}).show(&mut cols[1],|ui|{
                        egui::ScrollArea::vertical().id_salt("live_detail").max_height(detail_h).min_scrolled_height(0.0)
                            .auto_shrink([false,false]).show(ui,|ui|detail(ui,&self.selected,&mut self.exact));
                    });
                });
            } else {
                egui::Frame::group(ui.style()).inner_margin(10.0).show(ui,|ui|list(ui,&mut self.selected));
                ui.add_space(8.0);
                egui::Frame::group(ui.style()).inner_margin(10.0).show(ui,|ui|{
                    egui::ScrollArea::vertical().id_salt("live_detail").max_height(detail_h).min_scrolled_height(0.0)
                        .auto_shrink([false,true]).show(ui,|ui|detail(ui,&self.selected,&mut self.exact));
                });
            }
            if let Some(id) = requested.filter(|id| fresh && self.base == base
                && self.selected.as_deref() == Some(id.as_str())
                && rows.iter().any(|row| row.id == *id))
            {
                self.exact.start(base, id, ui.ctx());
            }
        }
    }
}
#[cfg(test)]
mod exact_selection_tests {
    use super::*;

    #[test]
    fn stale_worker_cannot_publish_after_request_switch() {
        let mut exact = ExactSelection::default();
        let (tx, rx) = mpsc::channel();
        exact.id = Some("flow-old".into());
        exact.worker = Some(rx);
        exact.retain(Some("flow-new"));
        assert!(tx.send(Ok(None)).is_err());
        exact.poll();
        assert!(exact.result.is_none());
    }

    #[test]
    fn base_change_drops_worker_even_if_observation_is_reselected() {
        let mut live = LiveUi::default();
        live.sync_base("http://127.0.0.1:1");
        let (tx, rx) = mpsc::channel();
        live.exact.id = Some("flow-same".into());
        live.exact.worker = Some(rx);
        live.sync_base("http://127.0.0.1:2");
        live.selected = Some("flow-same".into());
        assert!(tx.send(Ok(None)).is_err());
        assert!(live.exact.result.is_none());
    }
}

const RAIL_LIMIT: usize = 24;
const RAIL_HEIGHT: f32 = 52.0;
const RAIL_HEADER_HEIGHT: f32 = 42.0;

#[derive(Clone, Copy)]
struct RailPalette {
    request: Color32,
    response: Color32,
    failure: Color32,
    amber: Color32,
    surface: Color32,
    selected: Color32,
    border: Color32,
    muted: Color32,
}
impl RailPalette {
    fn new(dark: bool) -> Self {
        let rgb = Color32::from_rgb;
        if dark {
            Self {
                request: rgb(0x38, 0xBD, 0xF8), response: rgb(0x34, 0xD3, 0x99),
                failure: rgb(0xFB, 0x71, 0x85), amber: rgb(0xFB, 0xBF, 0x24),
                surface: rgb(0x0D, 0x11, 0x17), selected: rgb(0x13, 0x19, 0x22),
                border: rgb(0x2A, 0x37, 0x46), muted: rgb(0xA4, 0xB1, 0xC2),
            }
        } else {
            Self {
                request: rgb(0x07, 0x5D, 0x9F), response: rgb(0x0A, 0x72, 0x56),
                failure: rgb(0xAC, 0x22, 0x3B), amber: rgb(0x89, 0x55, 0x08),
                surface: rgb(0xF6, 0xF8, 0xFC), selected: rgb(0xE4, 0xED, 0xF8),
                border: rgb(0xC2, 0xCE, 0xDD), muted: rgb(0x57, 0x64, 0x75),
            }
        }
    }
}

#[derive(Default)]
struct ChannelRow {
    active: usize,
    returning: usize,
    failures: usize,
    rate: Option<f64>,
}

fn channel_rows(
    requests: &[Request],
    rates: &BTreeMap<String, f64>,
    since_snapshot_ms: u64,
    fresh: bool,
) -> BTreeMap<String, ChannelRow> {
    let mut groups: BTreeMap<String, ChannelRow> = BTreeMap::new();
    for req in requests {
        if let Some(attempt) = req.active_attempt() {
            let row = groups.entry(attempt.provider.clone()).or_default();
            let rate = rates.get(&req.id).copied().filter(|_| fresh);
            // A request's event timestamp can belong to an earlier attempt.
            // For a retried request, only a new same-attempt byte delta supports
            // showing return activity on the latest provider.
            let one_dispatch = req.attempts.iter().filter(|a| a.index > 0).count() == 1;
            if req.upstream_returning(since_snapshot_ms)
                && (one_dispatch || rate.is_some_and(|r| r > 0.0))
            {
                row.returning += 1;
            }
            row.rate = if row.active == 0 { rate }
                else { row.rate.zip(rate).map(|(total, rate)| total + rate) };
            row.active += 1;
        }
        for attempt in req.attempts.iter().filter(|a| a.failed_dispatch()) {
            groups.entry(attempt.provider.clone()).or_default().failures += 1;
        }
    }
    groups
}

fn rate_label(value: Option<f64>, fresh: bool) -> String {
    if !fresh { "快照 · 速率已过期".into() }
    else if let Some(value) = value { format!("{value:.0} B/s") }
    else { "速率暂不可测".into() }
}

/// At most one genuine returning channel can animate. A selected idle
/// channel intentionally keeps the whole diagram still.
fn motion_focus(
    rows: &[(&String, &ChannelRow)], selected: Option<&str>, enabled: bool,
) -> Option<usize> {
    if !enabled { return None; }
    rows.iter().position(|(name, row)| {
        row.active > 0 && row.returning > 0
            && selected.is_none_or(|picked| picked == name.as_str())
    })
}

fn dim_rail(ink: Color32, surface: Color32) -> Color32 {
    let mix = |ink: u8, surface: u8| ((u16::from(ink) * 2 + u16::from(surface)) / 3) as u8;
    Color32::from_rgb(mix(ink.r(), surface.r()), mix(ink.g(), surface.g()), mix(ink.b(), surface.b()))
}

fn paint_rails(
    ui: &mut Ui,
    groups: &BTreeMap<String, ChannelRow>,
    selected: Option<&str>,
    active_count: usize,
    enqueue_count: usize,
    fresh: bool,
    motion: bool,
    colors: RailPalette,
) -> Option<String> {
    let mut rows: Vec<_> = groups.iter().collect();
    rows.sort_by(|(name_a, a), (name_b, b)| {
        (selected == Some(name_b.as_str())).cmp(&(selected == Some(name_a.as_str())))
            .then_with(|| b.active.cmp(&a.active))
            .then_with(|| b.failures.cmp(&a.failures))
            .then_with(|| name_a.cmp(name_b))
    });
    rows.truncate(RAIL_LIMIT);
    let motion = motion_focus(&rows, selected, motion && fresh && ui.style().animation_time > 0.0);
    let has_selection = rows.iter().any(|(name, _)| selected == Some(name.as_str()));
    let time = ui.input(|i| i.time);
    let phase = (time.rem_euclid(1.4) / 1.4) as f32;
    let (rect, _) = ui.allocate_exact_size(
        Vec2::new(visible_width(ui), RAIL_HEADER_HEIGHT + 8.0 + RAIL_HEIGHT * rows.len().max(1) as f32),
        egui::Sense::hover(),
    );
    let painter = ui.painter_at(rect);
    let fg = ui.visuals().text_color();
    let bus = rect.center().x;
    let wire_left = rect.left() + 22.0;
    let wire_right = rect.right() - 22.0;
    let inner_left = rect.left() + 14.0;
    let inner_right = rect.right() - 14.0;
    let font = egui::FontId::proportional(12.0);
    painter.rect_filled(rect, 12.0, colors.surface);
    painter.rect_stroke(rect, 12.0, Stroke::new(1.0, colors.border), egui::StrokeKind::Inside);
    painter.text(Pos2::new(inner_left, rect.top() + 18.0), egui::Align2::LEFT_CENTER,
        format!("请求入口 {active_count}"), font.clone(), fg);
    painter.text(Pos2::new(bus, rect.top() + 18.0), egui::Align2::CENTER_CENTER,
        "HARBOR", egui::FontId::monospace(13.0), fg);
    painter.text(Pos2::new(inner_right, rect.top() + 18.0), egui::Align2::RIGHT_CENTER,
        "渠道 · 点击筛选", font.clone(), colors.muted);
    let cutoff = rect.top() + RAIL_HEADER_HEIGHT;
    if enqueue_count > 0 {
        rail(&painter, bus - 5.0, wire_left, rect.top() + 39.0,
            if fresh { colors.response } else { colors.muted }, true, None);
        painter.text(Pos2::new(bus + 8.0, rect.top() + 39.0), egui::Align2::LEFT_CENTER,
            format!("{enqueue_count} 条有近期 SSE 入队"), font.clone(), colors.muted);
    }
    painter.hline(rect.left()..=rect.right(), cutoff, Stroke::new(1.0, colors.border));
    if rows.is_empty() {
        painter.text(rect.center() + Vec2::new(0.0, 18.0), egui::Align2::CENTER_CENTER,
            "暂无已记录的渠道活动", font, colors.muted);
        return None;
    }
    // The spine is a schematic gateway node, not a measured span.
    let mut y = cutoff;
    while y + 4.0 < rect.bottom() - 5.0 {
        painter.line_segment([Pos2::new(bus, y), Pos2::new(bus, y + 4.0)], Stroke::new(1.0, colors.border));
        y += 8.0;
    }
    let mut chosen = None;
    for (i, (name, row)) in rows.into_iter().enumerate() {
        let top = cutoff + i as f32 * RAIL_HEIGHT;
        let rr = Rect::from_min_max(
            Pos2::new(rect.left() + 4.0, top + 3.0),
            Pos2::new(rect.right() - 4.0, top + RAIL_HEIGHT - 3.0),
        );
        let response = ui.interact(rr, ui.id().with(("live_provider_rail", name)), egui::Sense::click());
        let is_selected = selected == Some(name.as_str());
        let highlight = is_selected || response.hovered();
        if response.clicked() { chosen = Some(name.clone()); }
        response.on_hover_text(format!("筛选渠道 {name} · 活跃样本上游 SSE · {}", rate_label(row.rate, fresh)));
        if highlight {
            painter.rect_filled(rr, 8.0, colors.selected.gamma_multiply(0.92));
            painter.rect_stroke(rr, 8.0, Stroke::new(1.0, colors.request), egui::StrokeKind::Inside);
        } else {
            painter.hline(inner_left..=inner_right, top + RAIL_HEIGHT, Stroke::new(1.0, colors.border));
        }
        let longest_name = if rect.width() >= 950.0 { 26 } else { 18 };
        let label = crate::widgets::short(name, longest_name);
        painter.text(Pos2::new(inner_left, top + 12.0), egui::Align2::LEFT_CENTER, label, font.clone(), fg);
        let counts = format!("{} 活跃 · {} 返回 · {} 失败 · 上游 SSE {}", row.active, row.returning, row.failures, rate_label(row.rate, fresh));
        painter.text(Pos2::new(inner_right, top + 12.0), egui::Align2::RIGHT_CENTER,
            counts, egui::FontId::monospace(12.0), colors.muted);
        if row.failures > 0 {
            painter.text(Pos2::new(inner_left, top + 44.0), egui::Align2::LEFT_CENTER,
                format!("× {} 次保留派发失败", row.failures), font.clone(), colors.failure);
        }
        let send = top + 26.0;
        let back = top + 38.0;
        let active = row.active > 0 && fresh;
        let recent = row.returning > 0;
        let animate = motion == Some(i);
        if animate { ui.ctx().request_repaint_after(Duration::from_millis(55)); }
        let wire = |ink| {
            if !active { colors.muted }
            else if has_selection && !highlight { dim_rail(ink, colors.surface) }
            else { ink }
        };
        if row.active > 0 {
            rail(&painter, wire_left, wire_right, send,
                wire(colors.request), false, animate.then_some(phase));
        }
        if recent {
            // Only the upstream half is drawn here. Downstream enqueue is a
            // separate gateway observation in the header, not client receipt.
            rail(&painter, wire_right, bus + 5.0, back,
                wire(colors.response), true, animate.then_some(phase));
        }
        painter.circle_filled(Pos2::new(bus, send), 2.5,
            if active { wire(colors.request) } else { colors.border });
        painter.circle_filled(Pos2::new(bus, back), 2.5,
            if recent && active { wire(colors.response) } else { colors.border });
    }
    if groups.len() > RAIL_LIMIT { ui.small(format!("画布最多 {RAIL_LIMIT} 个渠道，可用下方筛选查看其余。")); }
    chosen
}

fn rail(
    p: &egui::Painter,
    from: f32,
    to: f32,
    y: f32,
    color: Color32,
    dashed: bool,
    phase: Option<f32>,
) {
    let direction = (to - from).signum();
    if dashed {
        let length = (to - from).abs() - 5.0;
        let mut offset = 0.0;
        while offset < length {
            p.line_segment([
                Pos2::new(from + direction * offset, y),
                Pos2::new(from + direction * (offset + 7.0_f32).min(length), y),
            ], Stroke::new(1.5, color));
            offset += 13.0;
        }
    } else {
        p.line_segment([Pos2::new(from, y), Pos2::new(to, y)], Stroke::new(1.5, color));
    }
    p.add(egui::Shape::convex_polygon(vec![
        Pos2::new(to, y), Pos2::new(to - direction * 7.0, y - 3.5),
        Pos2::new(to - direction * 7.0, y + 3.5),
    ], color, Stroke::NONE));
    if let Some(t) = phase {
        let head = from + (to - from) * t;
        let limit = (head - from).abs();
        for (extent, alpha) in [(40.0_f32, 0.13), (22.0, 0.30), (9.0, 0.61)] {
            p.line_segment([
                Pos2::new(head - direction * extent.min(limit), y), Pos2::new(head, y),
            ], Stroke::new(3.2, color.gamma_multiply(alpha)));
        }
        p.circle_filled(Pos2::new(head, y), 2.2, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn motion_skips_waiting_lane_and_respects_explicit_focus() {
        let waiting = String::from("waiting");
        let returning = String::from("returning");
        let second = String::from("another");
        let waiting_state = ChannelRow { active: 5, ..Default::default() };
        let returning_state = ChannelRow { active: 1, returning: 1, ..Default::default() };
        let rows = [(&waiting, &waiting_state), (&returning, &returning_state), (&second, &returning_state)];
        assert_eq!(motion_focus(&rows, None, true), Some(1));
        assert_eq!(motion_focus(&rows, Some("waiting"), true), None);
        assert_eq!(motion_focus(&rows, Some("another"), true), Some(2));
        assert_eq!(motion_focus(&rows, Some("missing"), true), None);
        assert_eq!(motion_focus(&rows, None, false), None);
    }

    #[test]
    fn interval_rejects_restarts_and_counter_regressions() {
        let old = Counters { instance:"a".into(),sample_ms:1000,started:100,finished:80,failed:5,cancelled:1,upstream_bytes:1000,downstream_bytes:500 };
        let mut new=old.clone();
        new.sample_ms=3000; new.started+=4; new.finished+=3; new.failed+=1; new.upstream_bytes+=1000;
        let v=interval(&old,&new).unwrap();
        assert_eq!(v.started,4); assert_eq!(v.finished,3); assert_eq!(v.upstream_bps,500.0);
        assert_eq!(v.downstream_bps,0.0);
        // Valid aggregate zero is measured with or without retained request rows.
        let idle = Counters { sample_ms: 3000, upstream_bytes: 0, downstream_bytes: 0, ..old.clone() };
        let idle_old = Counters { sample_ms: 1000, ..idle.clone() };
        let idle_interval = interval(&idle_old, &idle).unwrap();
        assert_eq!((idle_interval.upstream_bps, idle_interval.downstream_bps), (0.0, 0.0));
        new.instance="b".into(); assert!(interval(&old,&new).is_none());
        new.instance="a".into(); new.started=0; assert!(interval(&old,&new).is_none());
    }
    fn request_with(extra: serde_json::Value) -> Request {
        let mut row = serde_json::json!({
            "id":"flow-synthetic", "elapsed_ms":8500, "status":"failed",
            "first_data_ms":5, "last_response_ms":400, "chunks":20, "bytes":900,
            "attempts":[{"provider":"local", "model":"mock-model", "status":"failed", "index":0}]
        });
        row.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        serde_json::from_value(row).unwrap()
    }

    #[test]
    fn dashboard_preview_requires_fresh_observed_events() {
        let active = request_with(serde_json::json!({
            "status":"responding", "last_response_ms":0, "last_upstream_ms":0,
            "attempts":[{"provider":"local","model":"m","status":"upstream_ready","index":1}]
        }));
        let historical = request_with(serde_json::json!({"status":"finished","last_response_ms":0,"last_upstream_ms":0}));
        let mut ui = LiveUi {
            snapshot: Some(Snapshot { available:true, counters:None, dropped:0, requests:vec![active,historical] }),
            received:Some(Instant::now()), ..Default::default()
        };
        let got=ui.fresh_dashboard_preview().unwrap();
        assert_eq!((got.active_attempts,got.upstream_recent,got.downstream_recent),(1,1,1));
        ui.paused=true;
        assert!(ui.fresh_dashboard_preview().is_none());
        ui.paused=false;
        ui.received=Some(Instant::now()-Duration::from_secs(6));
        assert!(ui.fresh_dashboard_preview().is_none());
        ui.received=Some(Instant::now());
        ui.error=Some("unavailable".into());
        assert!(ui.fresh_dashboard_preview().is_none());
    }

    #[test]
    fn dashboard_preview_distinguishes_terminal_requests_and_failed_dispatches() {
        for (status,last_attempt,expected) in [("finished","finished",(0,1)),("failed","failed",(1,2))] {
            let request=request_with(serde_json::json!({
                "status":status,
                "attempts":[{"provider":"first","model":"m","status":"failed","index":1},
                            {"provider":"fallback","model":"m","status":last_attempt,"index":2}]
            }));
            let ui=LiveUi {
                snapshot:Some(Snapshot {available:true,counters:None,dropped:0,requests:vec![request]}),
                received:Some(Instant::now()),..Default::default()
            };
            let preview=ui.fresh_dashboard_preview().unwrap();
            let failures=preview.groups.iter().flatten().map(|g|g.failures).sum::<usize>();
            assert_eq!((preview.failed_requests_retained,failures),expected);
        }
    }

    #[test]
    fn dashboard_preview_retained_evidence_bounds_group_attribution() {
        let row = |id: &str, provider: &str| request_with(serde_json::json!({
            "id":id, "status":"waiting", "last_response_ms":null, "last_upstream_ms":null,
            "first_data_ms":null, "useful_output_events":null, "first_useful_output_ms":null,
            "attempts":[{"provider":provider,"model":"m","status":"waiting","index":1}]
        }));
        let long = "渠".repeat(60);
        let mut requests: Vec<_> = [("a","alpha"), ("b","beta"), ("c","gamma"), ("d","delta")]
            .into_iter().map(|(id,p)| row(id,p)).collect();
        requests.push(request_with(serde_json::json!({
            "id":"active-with-evidence", "status":"responding", "first_data_ms":7,
            "first_useful_output_ms":11, "useful_output_events":2,
            "last_response_ms":0, "last_upstream_ms":0,
            "attempts":[{"provider":long,"model":"m","status":"upstream_ready","index":1}]
        })));
        requests.push(request_with(serde_json::json!({
            "id":"not-dispatched", "status":"waiting", "first_data_ms":null,
            "last_response_ms":null, "last_upstream_ms":null,
            "attempts":[{"provider":"skipped","model":"m","status":"waiting","index":0}]
        })));
        requests.push(request_with(serde_json::json!({
            "id":"failed", "status":"failed", "first_data_ms":null,
            "attempts":[{"provider":long,"model":"m","status":"rate_limited","index":1}]
        })));
        let ui = LiveUi {
            snapshot: Some(Snapshot { available:true, counters:None, dropped:3, requests }),
            received:Some(Instant::now()), ..Default::default()
        };
        let got=ui.fresh_dashboard_preview().unwrap();
        assert_eq!((got.active_requests,got.active_attempts,got.waiting_requests),(6,5,5));
        assert_eq!((got.active_first_data_observed,got.active_useful_output_observed),(1,1));
        assert_eq!((got.upstream_recent,got.downstream_recent,got.failed_requests_retained),(1,1,1));
        assert_eq!((got.dropped,got.unassigned_active_requests),(3,1));
        let group=got.groups[0].unwrap();
        assert!(group.name().ends_with('…'));
        assert_eq!((group.active,group.returning,group.failures),(1,1,1));
        assert!(group.rate.is_none());
        assert_eq!(got.groups[1].unwrap().name(),"alpha");
        assert_eq!(got.groups[2].unwrap().name(),"beta");
        assert_eq!((got.remaining_groups,got.remaining_group_active),(2,2));
        assert_eq!(got.sample_first_data_p95_ms,Some(7));
        assert_eq!(got.sample_useful_first_p95_ms,Some(11));
        assert_eq!((got.sample_started_per_second,got.sample_upstream_bps,got.sample_downstream_bps),(None,None,None));
    }

    #[test]
    fn sse_provider_rate_distinguishes_unobserved_and_measured_zero() {
        let waiting = request_with(serde_json::json!({
            "status": "waiting", "upstream_bytes": 0, "last_upstream_ms": null,
            "attempts":[{"provider":"local","model":"m","status":"waiting","index":1}]
        }));
        let observed = request_with(serde_json::json!({
            "status": "waiting", "upstream_bytes": 100, "last_upstream_ms": 0,
            "attempts":[{"provider":"local","model":"m","status":"upstream_ready","index":1}]
        }));
        let mut legacy = waiting.clone();
        legacy.upstream_bytes = None;
        assert_eq!(same_attempt_rate(&legacy, &observed, 2.0), None);
        assert_eq!(same_attempt_rate(&waiting, &waiting, 2.0), None);
        assert_eq!(same_attempt_rate(&waiting, &observed, 2.0), Some(50.0));
        assert_eq!(same_attempt_rate(&observed, &observed, 2.0), Some(0.0));
        let rates = BTreeMap::from([(observed.id.clone(), 0.0)]);
        let groups = channel_rows(std::slice::from_ref(&observed), &rates, 0, true);
        assert_eq!(groups["local"].rate, Some(0.0));
        let stale_groups = channel_rows(std::slice::from_ref(&observed), &rates, 0, false);
        assert_eq!(stale_groups["local"].rate, None);
        let mut unobserved = waiting;
        unobserved.id = "another".into();
        let mixed = channel_rows(&[observed, unobserved], &rates, 0, true);
        assert_eq!(mixed["local"].active, 2);
        assert_eq!(mixed["local"].rate, None);
    }

    #[test]
    fn sse_request_meter_renders_unobserved_sides_independently() {
        fn texts(shape: &egui::Shape, out: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(t) => out.push(t.galley.text().to_owned()),
                egui::Shape::Vec(items) => items.iter().for_each(|s| texts(s, out)),
                _ => {}
            }
        }
        // Test.4 successful unmetered JSON and pre-first-frame SSE have the
        // same empty meter. Leave protocol unspecified in both cases.
        for (status, upstream, downstream, bytes, chunks, paused, up, down) in [
            ("finished", Some(0), None, 0, 0, false, "未观测", "未观测"),
            ("waiting", Some(0), None, 0, 0, false, "未观测", "未观测"),
            ("waiting", Some(100), None, 0, 0, false, "100 B", "未观测"),
            ("finished", None, Some(0), 80, 2, true, "未观测", "80 B / 2 块"),
            ("responding", Some(100), Some(0), 0, 1, false, "100 B", "0 B / 1 块"),
        ] {
            let request = request_with(serde_json::json!({
                "status":status, "upstream_bytes":upstream, "last_response_ms":downstream,
                "first_data_ms":downstream,
                "bytes":bytes, "chunks":chunks,
                "attempts":[{"provider":"local","model":"m","status":status,"index":1}]
            }));
            let base = "http://127.0.0.1:1";
            let now = Instant::now();
            let mut view = LiveUi {
                base: base.into(), started: Some(now), received: Some(now), paused,
                snapshot: Some(Snapshot { available: true, counters: None, dropped: 0,
                    requests: vec![request] }), ..Default::default()
            };
            let ctx = egui::Context::default();
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO,
                egui::vec2(1024.0, 800.0))), ..Default::default() };
            let output = ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show_inside(ui, |ui| view.show(ui, base));
            });
            let mut rendered = Vec::new();
            for clipped in &output.shapes { texts(&clipped.shape, &mut rendered); }
            assert!(rendered.iter().any(|s| s == &format!("local · 本请求 SSE 入队 {down}")), "{rendered:?}");
            assert!(rendered.iter().any(|s| s.contains(&format!("上游 SSE 接收 {up} / 下游 SSE 入队 {down}"))), "{rendered:?}");
            if paused {
                assert!(rendered.iter().any(|s| s.starts_with("快照内最近下游 SSE 入队：")), "{rendered:?}");
            }
        }
    }

    #[test]
    fn marks_only_explicit_upstream_http_error_evidence() {
        let base = || serde_json::json!({
            "provider":"local", "model":"mock", "status":"rate_limited", "index":1
        });
        let legacy: Attempt = serde_json::from_value(base()).unwrap();
        assert_eq!(legacy.upstream_error_label(), None);

        for (value, expected) in [
            (serde_json::json!(429), Some("× 上游返回 HTTP 429")),
            (serde_json::json!(502), Some("× 上游返回 HTTP 502")),
            (serde_json::json!(200), None),
            (serde_json::json!(399), None),
            (serde_json::json!(600), None),
            (serde_json::json!("429"), None),
            (serde_json::json!(-1), None),
            (serde_json::json!(429.5), None),
            (serde_json::Value::Null, None),
        ] {
            let mut row = base();
            row["upstream_response_status"] = value;
            let attempt: Attempt = serde_json::from_value(row).unwrap();
            assert_eq!(attempt.upstream_error_label().as_deref(), expected);
        }
    }

    #[test]
    fn flow_routes_do_not_invent_failed_or_returning_attempts() {
        let retried = request_with(serde_json::json!({
            "status": "responding", "last_upstream_ms": 0, "upstream_bytes": 137,
            "attempts": [
                {"provider":"admission", "model":"m", "index":0, "status":"failed"},
                {"provider":"first", "model":"m", "index":1, "status":"rate_limited"},
                {"provider":"second", "model":"m", "index":2, "status":"upstream_ready"}
            ]
        }));
        let mut rates = BTreeMap::new();
        let groups = channel_rows(std::slice::from_ref(&retried), &rates, 0, true);
        assert!(!groups.contains_key("admission"));
        assert_eq!((groups["first"].active, groups["first"].failures), (0, 1));
        assert_eq!((groups["second"].active, groups["second"].returning), (1, 0));
        assert_eq!(groups["second"].rate, None);
        rates.insert(retried.id.clone(), 12.0);
        let groups = channel_rows(std::slice::from_ref(&retried), &rates, 0, true);
        assert_eq!(groups["second"].returning, 1);
        assert_eq!(groups["second"].rate, Some(12.0));
        let groups = channel_rows(std::slice::from_ref(&retried), &rates, 0, false);
        assert_eq!(groups["second"].returning, 0);
        assert_eq!(groups["second"].rate, None);
        assert_eq!(same_attempt_rate(&retried, &retried, 2.0), Some(0.0));
        let mut legacy = retried.clone();
        legacy.upstream_bytes = None;
        assert_eq!(same_attempt_rate(&legacy, &retried, 2.0), None);
    }

    #[test]
    fn exact_wire_optional_output_is_not_metadata_or_chunk_count() {
        for request in [
            request_with(serde_json::json!({})),
            request_with(serde_json::json!({"first_useful_output_ms":null,"max_useful_output_gap_ms":null,"useful_output_events":0})),
            request_with(serde_json::json!({"first_useful_output_ms":3,"max_useful_output_gap_ms":6})),
        ] {
            assert_eq!(request.status, "failed");
            assert_eq!(request.attempts[0].provider, "local");
            assert_eq!((request.useful_first_ms(), request.useful_gap_ms()), (None, None));
        }
        let one = request_with(serde_json::json!({"first_useful_output_ms":0,"max_useful_output_gap_ms":889,"useful_output_events":1}));
        assert_eq!((one.useful_first_ms(), one.useful_gap_ms()), (Some(0), None));
        let two = request_with(serde_json::json!({"first_useful_output_ms":33,"max_useful_output_gap_ms":0,"useful_output_events":2}));
        assert_eq!((two.useful_first_ms(), two.useful_gap_ms()), (Some(33), Some(0)));
        assert_eq!(p95_ms(vec![]), None);
        assert_eq!(p95_ms(vec![33, 0]), Some(33));
    }

    #[test]
    fn useful_output_renders_distinct_known_zero_and_legacy_missing() {
        fn texts(shape: &egui::Shape, out: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(t) => out.push(t.galley.job.text.clone()),
                egui::Shape::Vec(items) => items.iter().for_each(|s| texts(s, out)),
                _ => (),
            }
        }
        let old = request_with(serde_json::json!({}));
        let one = request_with(serde_json::json!({"first_useful_output_ms":0,"max_useful_output_gap_ms":7,"useful_output_events":1}));
        let two = request_with(serde_json::json!({"first_useful_output_ms":0,"max_useful_output_gap_ms":742,"useful_output_events":2}));
        for width in [360.0, 850.0] {
            for (request, first, gap) in [
                (&old, "—", "—"), (&one, "0 ms", "—"), (&two, "0 ms", "742 ms"),
            ] {
                let ctx = egui::Context::default();
                let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO,
                    egui::vec2(width, 200.0))), ..Default::default() };
                let output = ctx.run_ui(input, |ui| {
                    egui::CentralPanel::default().show_inside(ui, |ui| show_useful_output(ui, request));
                });
                let mut rendered = Vec::new();
                for clipped in &output.shapes { texts(&clipped.shape, &mut rendered); }
                assert!(rendered.contains(&format!("网关首条有效输出：{first}")), "{rendered:?}");
                assert!(rendered.contains(&format!("最长有效输出间隔：{gap}")), "{rendered:?}");
            }
        }
    }

    #[test]
    fn compact_topology_shows_both_return_paths_and_disables_stale_rates() {
        fn texts(shape: &egui::Shape, out: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(t) => out.push(t.galley.text().to_owned()),
                egui::Shape::Vec(inner) => inner.iter().for_each(|s| texts(s, out)),
                _ => {}
            }
        }
        fn paint(width: f32, stale: bool, measured: bool) -> Vec<String> {
            let ctx = egui::Context::default();
            let base = "http://127.0.0.1:1";
            let now = Instant::now();
            let snapshot = Snapshot { available: true, counters: None, dropped: 0,
                requests: vec![request_with(serde_json::json!({
                    "status":"responding", "last_response_ms":100, "last_upstream_ms":120,
                }))] };
            let mut view = LiveUi { base: base.to_owned(), started: Some(now),
                received: Some(now), paused: stale, graph_only: true, snapshot: Some(snapshot),
                interval: measured.then_some(Interval { upstream_bps: 231.0,
                    downstream_bps: 0.0, ..Default::default() }), ..Default::default() };
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO,
                egui::vec2(width, 800.0))), ..Default::default() };
            let output = ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show_inside(ui, |ui| view.show(ui, base));
            });
            let mut result = Vec::new();
            for clipped in &output.shapes { texts(&clipped.shape, &mut result); }
            result
        }
        let incoming = "渠道 → Harbor · 全局 SSE 接收";
        let outgoing = "Harbor → 请求入口 · 全局 SSE 入队";
        let narrow = paint(334.0, false, true);
        assert!(narrow.iter().any(|x| x == incoming) && narrow.iter().any(|x| x == outgoing), "{narrow:?}");
        assert!(narrow.iter().any(|x| x == "1 条 · 231 B/s") && narrow.iter().any(|x| x == "1 条 · 0 B/s"), "{narrow:?}");
        let missing = paint(334.0, false, false);
        assert_eq!(missing.iter().filter(|x| x.contains("速率暂不可测")).count(), 2, "{missing:?}");
        let stale = paint(334.0, true, true);
        assert_eq!(stale.iter().filter(|x| x.contains("速率已过期")).count(), 2, "{stale:?}");
        assert!(!stale.iter().any(|x| x == "1 条 · 231 B/s"));
        let wide = paint(1024.0, false, true);
        assert!(wide.iter().any(|x| x == "请求入口 1") && !wide.iter().any(|x| x == incoming), "{wide:?}");
        assert!(wide.iter().any(|x| x == "全局上游 SSE 接收 · 231 B/s"));
        assert!(wide.iter().any(|x| x == "全局下游 SSE 入队 · 0 B/s"));
    }

    #[test]
    fn detail_panels_consume_tall_viewport_and_share_narrow_remainder() {
        let (list, detail) = detail_panel_budget(640.0, false, true);
        assert!(list > 240.0 && detail > 310.0, "regression: old fixed panel caps");
        assert_eq!(detail + 24.0, 640.0);
        assert_eq!(list + 52.0, detail);
        let (list, detail) = detail_panel_budget(200.0, true, true);
        assert_eq!((list, detail), (153.0, 184.0));
        let (list, detail) = detail_panel_budget(440.0, false, false);
        assert_eq!(list + detail + 106.0, 440.0);
    }

    #[test]
    fn tall_window_dense_request_triage_shows_more_than_old_fixed_cap() {
        fn rows(shape: &egui::Shape, clip: Rect, out: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(t) => {
                    let bounds = t.galley.rect.translate(t.pos.to_vec2());
                    let text = t.galley.text();
                    if text.starts_with('#') && text.contains(" · ")
                        && !t.galley.elided && clip.expand(1.0).contains_rect(bounds) {
                        out.push(text.to_owned());
                    }
                }
                egui::Shape::Vec(inner) => inner.iter().for_each(|s| rows(s, clip, out)),
                _ => {}
            }
        }
        let base = "http://127.0.0.1:1";
        let now = Instant::now();
        let requests = (0..36).map(|i| request_with(serde_json::json!({
            "id": format!("flow-{i:02}"), "status": "responding",
            "last_response_ms": 10, "last_upstream_ms": 10,
            "attempts": [{"provider": "one-provider", "model": "m",
                "status": "upstream_ready", "index": 1}]
        }))).collect();
        let mut view = LiveUi { base: base.into(), started: Some(now), received: Some(now), paused: true,
            snapshot: Some(Snapshot { available: true, counters: None, dropped: 0, requests }),
            ..Default::default() };
        let ctx = egui::Context::default();
        let mut render = || ctx.run_ui(egui::RawInput { screen_rect: Some(Rect::from_min_size(
            Pos2::ZERO, egui::vec2(1600.0, 1000.0))), ..Default::default() }, |ui| {
            egui::CentralPanel::default().show_inside(ui, |ui| {
                ui.add_space(60.0);
                view.show(ui, base);
            });
        });
        let _ = render();
        let frame = render();
        let mut visible = Vec::new();
        for clipped in &frame.shapes { rows(&clipped.shape, clipped.clip_rect, &mut visible); }
        assert!(visible.len() >= 8, "tall triage still clipped to old small list: {visible:?}");
    }

    #[test]
    fn compact_liveflow_densifies_rails_without_hiding_real_triage() {
        use crate::ui::dashboard_page::compact_layout_test_support as layout;
        for dark in [false,true] {
            for (width,height) in [(900.0,560.0),(1600.0,1000.0)] {
                let base="http://127.0.0.1:1";
                let now=Instant::now();
                let requests=(0..12).map(|i|request_with(serde_json::json!({
                    "id":format!("flow-{i:02}"),"status":"responding",
                    "last_response_ms":10,"last_upstream_ms":10,
                    "attempts":[{"provider":format!("rail-{i:02}"),"model":"m","status":"upstream_ready","index":1}]
                }))).collect();
                let mut view=LiveUi {base:base.into(),started:Some(now),received:Some(now),paused:true,
                    snapshot:Some(Snapshot {available:true,counters:None,dropped:0,requests}),
                    ..Default::default()};
                let ctx=egui::Context::default();
                crate::theme::apply_light(&ctx);
                crate::theme::set_graphite(&ctx,dark);
                let mut render=||ctx.run_ui(egui::RawInput {
                    screen_rect:Some(Rect::from_min_size(Pos2::ZERO,egui::vec2(width,height))),
                    ..Default::default()
                },|ui| {
                    egui::CentralPanel::default().show_inside(ui,|ui| {
                        ui.add_space(60.0);
                        crate::theme::graphite::page(ui,|ui| {
                            egui::Frame::new().inner_margin(egui::Margin::symmetric(20,12))
                                .show(ui,|ui|view.show(ui,base));
                        });
                    });
                });
                let _=render();
                let frame=render();
                let title=layout::text(&frame.shapes,"实时双向流");
                let measurement=layout::text(&frame.shapes,"测量细节");
                let overview=layout::text(&frame.shapes,"流向总览");
                let rail0=layout::text(&frame.shapes,"rail-00");
                let rail1=layout::text(&frame.shapes,"rail-01");
                let list=layout::text(&frame.shapes,"并发与近期请求");
                let detail=layout::text(&frame.shapes,"单请求实际执行链");
                assert!(title.bottom()<=overview.top()+1.0 && measurement.bottom()<=overview.top()+1.0);
                assert!(overview.bottom()<=rail0.top() && rail0.bottom()<rail1.top());
                assert!(rail1.bottom()<=list.top() && rail1.bottom()<=detail.top());
                assert!(detail.bottom()<height && list.bottom()<height);
                // Last request is independently visible in triage, not just
                // a header; the right-hand body exposes the selected request.
                let request_id=layout::text(&frame.shapes,"flow-11");
                assert!(request_id.bottom()<height && request_id.top()>detail.bottom());
            }
        }
    }

    #[test]
    fn short_window_detail_reachable_with_0_12_24_channels() {
        fn texts(shape: &egui::Shape, clip: Rect, out: &mut Vec<(String, f32)>) {
            match shape {
                egui::Shape::Text(t) => {
                    let bounds=t.galley.rect.translate(t.pos.to_vec2());
                    if !t.galley.elided && clip.expand(1.0).contains_rect(bounds) {
                        out.push((t.galley.text().to_owned(), bounds.bottom()));
                    }
                },
                egui::Shape::Vec(inner) => inner.iter().for_each(|s| texts(s, clip, out)),
                _ => {}
            }
        }
        // Budget math: 24 rails are 1298px; the canvas must never claim
        // that much of a short window, graph_only included.
        assert!(topology_budget(360.0, false) <= 140.0);
        assert!(topology_budget(360.0, true) <= 220.0);
        assert!(topology_budget(760.0, false) <= 300.0);
        for channels in [0usize, 12, 24] {
            for graph_only in [false, true] {
                let base = "http://127.0.0.1:1";
                let now = Instant::now();
                let requests = (0..channels).map(|i| request_with(serde_json::json!({
                    "id": format!("flow-{i:02}"), "status": "responding",
                    "last_response_ms": 10, "last_upstream_ms": 10,
                    "attempts": [{"provider": format!("chan-{i:02}"), "model": "m",
                        "status": "upstream_ready", "index": 1}]
                }))).collect();
                let mut view = LiveUi { base: base.to_owned(), started: Some(now),
                    received: Some(now), graph_only,
                    snapshot: Some(Snapshot { available: true, counters: None,
                        dropped: 0, requests }), ..Default::default() };
                let ctx = egui::Context::default();
                let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(
                    Pos2::ZERO, egui::vec2(900.0, 560.0))), ..Default::default() };
                let output = ctx.run_ui(input, |ui| {
                    egui::CentralPanel::default().show_inside(ui, |ui| {
                        ui.add_space(60.0); // reserve real app navigation / fixture banner
                        view.show(ui, base);
                    });
                });
                let mut rendered = Vec::new();
                for clipped in &output.shapes { texts(&clipped.shape, clipped.clip_rect, &mut rendered); }
                let reachable = |label: &str| rendered.iter()
                    .any(|(text, y)| text == label && *y < 560.0);
                assert!(reachable("流向总览"), "{channels} graph_only={graph_only}: {rendered:?}");
                if graph_only {
                    assert!(!reachable("并发与近期请求"),
                        "graph_only must hide detail: {rendered:?}");
                } else {
                    assert!(reachable("并发与近期请求"),
                        "{channels} channels pushed list below fold: {rendered:?}");
                    assert!(reachable("单请求实际执行链"),
                        "{channels} channels pushed detail below fold: {rendered:?}");
                }
            }
        }
    }

    #[test]
    fn narrow_selected_http_evidence_is_visible_before_scrolling_and_stays_bound() {
        fn collect(shape:&egui::Shape,clip:Rect,out:&mut Vec<(String,Rect)>){
            match shape{
                egui::Shape::Text(t)=>{
                    let r=t.galley.rect.translate(t.pos.to_vec2());
                    if !t.galley.elided&&clip.expand(0.5).contains_rect(r){out.push((t.galley.text().to_owned(),r));}
                }
                egui::Shape::Vec(v)=>v.iter().for_each(|s|collect(s,clip,out)),
                _=>{}
            }
        }
        const ERROR_ID:&str="flow-selected-evidence";
        const HTTP:&str="× 上游返回 HTTP 429";
        const ACTIVE_ID:&str="flow-active-00";
        for dark in [false,true]{for channels in [0usize,12,24]{
            let ctx=egui::Context::default();
            crate::theme::apply_light(&ctx);crate::theme::set_graphite(&ctx,dark);
            let now=Instant::now();
            let requests=(0..channels).map(|i|if i+1==channels{
                request_with(serde_json::json!({"id":ERROR_ID,"status":"failed",
                    "attempts":[{"provider":format!("rail-{i:02}"),"model":"m","index":1,
                        "status":"failed","upstream_response_status":429}]}))
            }else{
                request_with(serde_json::json!({"id":format!("flow-active-{i:02}"),"status":"responding",
                    "last_response_ms":10,"last_upstream_ms":10,
                    "attempts":[{"provider":format!("rail-{i:02}"),"model":"m","index":1,"status":"upstream_ready"}]}))
            }).collect();
            let mut state=LiveUi{base:"fixture-only".into(),started:Some(now),received:Some(now),paused:true,motion:false,
                selected:(channels>0).then(||ERROR_ID.to_owned()),
                snapshot:Some(Snapshot{available:true,counters:None,dropped:0,requests}),..Default::default()};
            let viewport=Rect::from_min_max(Pos2::new(0.0,70.0),Pos2::new(900.0,532.0));
            let render=|state:&mut LiveUi,events:Vec<egui::Event>|{
                let f=ctx.run_ui(egui::RawInput{
                    screen_rect:Some(Rect::from_min_size(Pos2::ZERO,egui::vec2(900.0,560.0))),events,..Default::default()
                },|ui|{
                    egui::Panel::top("capture-nav-fixture").exact_size(70.0).show_inside(ui,|_|{});
                    egui::Panel::bottom("capture-footer").exact_size(28.0).show_inside(ui,|_|{});
                    crate::theme::graphite::page(ui,|ui|{
                        egui::Frame::new().inner_margin(egui::Margin::symmetric(20,12)).show(ui,|ui|state.show(ui,"fixture-only"));
                    });
                });
                let mut words=Vec::new();
                for s in &f.shapes{collect(&s.shape,s.clip_rect.intersect(viewport),&mut words);}
                words
            };
            let pos=|words:&[(String,Rect)],label:&str|words.iter().find(|(t,_)|t==label).map(|(_,r)|*r);
            let _=render(&mut state,vec![]);
            let initial=render(&mut state,vec![]);
            let detail=pos(&initial,"单请求实际执行链").expect("detail heading missing");
            assert!(pos(&initial,"并发与近期请求").is_some(),"request list missing");
            if channels==0 {
                assert!(pos(&initial,"选择请求查看执行链").is_some(),"empty detail state hidden");
                assert!(pos(&initial,HTTP).is_none(),"invented HTTP evidence on empty snapshot");
                continue;
            }
            let selected=pos(&initial,ERROR_ID).expect("exact selected ID below fold");
            let error=pos(&initial,HTTP).unwrap_or_else(||panic!("selected HTTP evidence below fold with {channels} rails"));
            assert!(selected.top()>detail.bottom()-1.0&&error.top()>selected.bottom()-1.0);
            assert!(pos(&initial,&format!("#1 · rail-{:02}",channels-1)).is_some(),"wrong attempt attribution");
            // Select a different real provider using its actual rail hit box.
            // This must replace the selected request and not leak the prior 429.
            let first=pos(&initial,"rail-00").expect("initial rail missing").center();
            let pointer=|pressed|egui::Event::PointerButton{pos:first,button:egui::PointerButton::Primary,pressed,modifiers:egui::Modifiers::NONE};
            let _=render(&mut state,vec![egui::Event::PointerMoved(first),pointer(true)]);
            let _=render(&mut state,vec![pointer(false)]);
            let filtered=render(&mut state,vec![]);
            assert_eq!(state.provider.as_deref(),Some("rail-00"));
            assert_eq!(state.selected.as_deref(),Some(ACTIVE_ID));
            assert!(pos(&filtered,ACTIVE_ID).is_some(),"real ID did not follow rail selection");
            assert!(pos(&filtered,HTTP).is_none(),"HTTP evidence leaked to unrelated selection");
        }}
    }

    #[test]
    fn exact_trace_button_uses_single_observation_over_http_and_fails_closed() {
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpListener;
        const ID: &str = "flow-01234567-89ab-cdef-0123-456789abcdef";
        const OTHER: &str = "flow-01234567-89ab-cdef-0123-456789abcdea";
        const BUTTON: &str = "查看精确请求轨迹";
        const EXPECTED: &str = "GET /admin/metadata/request-traces/by-observation/flow-01234567-89ab-cdef-0123-456789abcdef HTTP/1.1";

        fn walk(shape: &egui::Shape, visit: &mut impl FnMut(&egui::epaint::TextShape)) {
            match shape {
                egui::Shape::Text(t) => visit(t),
                egui::Shape::Vec(inner) => inner.iter().for_each(|child| walk(child, visit)),
                _ => {}
            }
        }
        fn paint(ctx: &egui::Context, view: &mut LiveUi, base: &str, events: Vec<egui::Event>) -> egui::FullOutput {
            let now = Instant::now();
            view.started = Some(now); // Keep the snapshot fixture; only the exact button makes HTTP.
            view.received = Some(now);
            ctx.run_ui(egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1200.0, 1400.0))),
                events, ..Default::default()
            }, |root| { egui::CentralPanel::default().show_inside(root, |root| view.show(root, base)); })
        }
        fn pointer(pos: Pos2, pressed: bool) -> Vec<egui::Event> {
            vec![egui::Event::PointerMoved(pos), egui::Event::PointerButton {
                pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE,
            }]
        }

        let hit = |id| serde_json::json!({"observation_id": ID, "found": true,
            "trace":{"observation_id": id,"request_id":"exact-click-fixture",
            "attempts":[{"attempt_index":1,"provider":"fixture-provider","model":"fixture-model","success":true,"dispatched":true}]}});
        for (status, reply, shown) in [
            ("200 OK", hit(ID), "请求 ID：exact-click-fixture"),
            ("404 Not Found", serde_json::json!({"traces":[{"request_id":"legacy-secret"}]}), "此网关不支持精确轨迹查询"),
            ("200 OK", hit(OTHER), "轨迹与所选请求不匹配"),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            let (line_tx, line_rx) = mpsc::channel();
            let server = std::thread::spawn(move || {
                let end = Instant::now() + Duration::from_secs(3);
                let mut stream = loop {
                    match listener.accept() {
                        Ok((stream, _)) => break stream,
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < end =>
                            std::thread::sleep(Duration::from_millis(10)),
                        Err(e) => panic!("no exact request: {e}"),
                    }
                };
                stream.set_nonblocking(false).unwrap();
                stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
                let mut headers = BufReader::new(&mut stream);
                let mut line = String::new();
                assert_ne!(headers.read_line(&mut line).unwrap(), 0);
                line_tx.send(line.trim_end().to_owned()).unwrap();
                loop {
                    line.clear();
                    if headers.read_line(&mut line).unwrap() == 0 || line == "\r\n" { break; }
                }
                drop(headers);
                let body = reply.to_string();
                write!(stream, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            });
            let ctx = egui::Context::default();
            let mut view = LiveUi {
                base: base.clone(),
                snapshot: Some(Snapshot { available: true, counters: None, dropped: 0,
                    requests: vec![request_with(serde_json::json!({"id": ID}))] }),
                ..Default::default()
            };
            let first = paint(&ctx, &mut view, &base, vec![]);
            let mut button = None;
            for clipped in &first.shapes {
                walk(&clipped.shape, &mut |t| if t.galley.text() == BUTTON {
                    button = Some(t.pos + t.galley.size() * 0.5);
                });
            }
            let button = button.expect("drawn exact lookup button");
            paint(&ctx, &mut view, &base, pointer(button, true));
            paint(&ctx, &mut view, &base, pointer(button, false));
            assert_eq!(line_rx.recv_timeout(Duration::from_secs(3)).unwrap(), EXPECTED);
            server.join().unwrap();

            let end = Instant::now() + Duration::from_secs(3);
            let visible = loop {
                let output = paint(&ctx, &mut view, &base, vec![]);
                let mut visible = Vec::new();
                for clipped in &output.shapes {
                    walk(&clipped.shape, &mut |t| visible.push(t.galley.text().to_owned()));
                }
                if view.exact.worker.is_none() { break visible; }
                assert!(Instant::now() < end, "exact result did not reach the UI");
                std::thread::sleep(Duration::from_millis(10));
            };
            assert!(visible.iter().any(|text| text == shown), "{visible:?}");
            assert!(!visible.iter().any(|text| text.contains("legacy-secret")), "{visible:?}");
            if status != "200 OK" || shown != "请求 ID：exact-click-fixture" {
                assert!(!visible.iter().any(|text| text.contains("exact-click-fixture")), "{visible:?}");
            }
        }
    }

    #[test]
    fn pause_click_same_frame_as_response_keeps_last_snapshot() {
        fn snap(dropped: u64) -> Snapshot {
            serde_json::from_value(serde_json::json!({
                "available": true, "dropped": dropped, "requests": []
            })).unwrap()
        }
        fn texts(shape: &egui::Shape, out: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(t) => out.push(t.galley.text().to_owned()),
                egui::Shape::Vec(inner) => inner.iter().for_each(|s| texts(s, out)),
                _ => {}
            }
        }
        fn find_pause(shape: &egui::Shape) -> Option<Pos2> {
            match shape {
                egui::Shape::Text(t) if t.galley.text() == "暂停" =>
                    Some(t.pos + t.galley.size() * 0.5),
                egui::Shape::Vec(inner) => inner.iter().find_map(find_pause),
                _ => None,
            }
        }
        fn paint(ctx: &egui::Context, ui: &mut LiveUi, events: Vec<egui::Event>) -> egui::FullOutput {
            let base = "http://127.0.0.1:1";
            ui.started = Some(Instant::now()); // Never dispatch HTTP in this headless case.
            ctx.run_ui(egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1024.0, 600.0))),
                events, ..Default::default()
            }, |root| { egui::CentralPanel::default().show_inside(root, |root| ui.show(root, base)); })
        }
        fn pointer(pos: Pos2, pressed: bool) -> Vec<egui::Event> {
            vec![egui::Event::PointerMoved(pos), egui::Event::PointerButton {
                pos, button: egui::PointerButton::Primary, pressed,
                modifiers: egui::Modifiers::NONE,
            }]
        }
        let ctx = egui::Context::default();
        let (tx, rx) = mpsc::channel();
        let received = Instant::now();
        let mut ui = LiveUi {
            base: "http://127.0.0.1:1".to_owned(),
            received: Some(received), snapshot: Some(snap(7)), worker: Some(rx),
            ..Default::default()
        };
        let first = paint(&ctx, &mut ui, vec![]);
        let pos = first.shapes.iter().find_map(|s| find_pause(&s.shape)).expect("drawn pause checkbox");
        paint(&ctx, &mut ui, pointer(pos, true));
        assert!(!ui.paused);
        tx.send(SnapshotReceipt::completed(Ok(snap(9)))).unwrap();
        let frozen = paint(&ctx, &mut ui, pointer(pos, false));
        assert!(ui.paused, "release must activate the actual Pause checkbox");
        let mut strings = Vec::new();
        for clipped in &frozen.shapes { texts(&clipped.shape, &mut strings); }
        assert!(strings.iter().any(|x| x == "已暂停 · 显示最后快照"));
        assert_eq!(ui.snapshot.as_ref().unwrap().dropped, 7, "click must win over queued result");
        assert_eq!(ui.received, Some(received));
        assert!(ui.worker.is_none(), "the obsolete worker should be drained, not left pending");
        paint(&ctx, &mut ui, pointer(pos, true));
        let resuming = paint(&ctx, &mut ui, pointer(pos, false));
        assert!(!ui.paused);
        assert!(ui.awaiting_resumed_snapshot);
        let frozen_label = "实时数据暂不可用 · 显示最后快照";
        strings.clear();
        for clipped in &resuming.shapes { texts(&clipped.shape, &mut strings); }
        assert!(strings.iter().any(|x| x == frozen_label), "{strings:?}");
        assert_eq!(ui.snapshot.as_ref().unwrap().dropped, 7);
        assert_eq!(ui.received, Some(received));
        let (tx, rx) = mpsc::channel();
        ui.worker = Some(rx);
        tx.send(SnapshotReceipt::completed(Err("mock fetch error".into()))).unwrap();
        let failed = paint(&ctx, &mut ui, vec![]);
        strings.clear();
        for clipped in &failed.shapes { texts(&clipped.shape, &mut strings); }
        assert!(strings.iter().any(|x| x == frozen_label), "{strings:?}");
        assert!(ui.awaiting_resumed_snapshot);
        assert_eq!(ui.snapshot.as_ref().unwrap().dropped, 7);
        let (tx, rx) = mpsc::channel();
        ui.worker = Some(rx);
        tx.send(SnapshotReceipt::completed(Ok(snap(11)))).unwrap();
        let resumed = paint(&ctx, &mut ui, vec![]);
        strings.clear();
        for clipped in &resumed.shapes { texts(&clipped.shape, &mut strings); }
        assert!(!strings.iter().any(|x| x == frozen_label), "{strings:?}");
        assert!(!ui.awaiting_resumed_snapshot);
        assert_eq!(ui.snapshot.as_ref().unwrap().dropped, 11, "new work after resume should publish");
    }

    #[test]
    fn queued_live_snapshot_uses_worker_completion_age_and_preserves_exact_gate() {
        const ID: &str = "flow-01234567-89ab-cdef-0123-456789abcdef";
        const BASE: &str = "http://127.0.0.1:1";
        const STALE: &str = "实时数据暂不可用 · 显示最后快照";
        const EXACT: &str = "查看精确请求轨迹";
        fn snapshot(bytes: u64, dropped: u64) -> Snapshot {
            Snapshot { available: true, counters: None, dropped,
                requests: vec![request_with(serde_json::json!({
                    "id": ID, "status": "responding", "upstream_bytes": bytes,
                    "last_response_ms": 0, "last_upstream_ms": 0,
                    "attempts": [{"provider":"p","model":"m","status":"upstream_ready","index":1}],
                }))] }
        }
        fn texts(shape: &egui::Shape, out: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(t) => out.push(t.galley.text().to_owned()),
                egui::Shape::Vec(inner) => inner.iter().for_each(|s| texts(s, out)),
                _ => {}
            }
        }
        fn paint(ctx: &egui::Context, view: &mut LiveUi) -> Vec<String> {
            // Isolate the actual poll/paint path; never dispatch HTTP here.
            view.started = Some(Instant::now());
            let out = ctx.run_ui(egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1024.0, 1000.0))),
                ..Default::default()
            }, |ui| { egui::CentralPanel::default().show_inside(ui, |ui| view.show(ui, BASE)); });
            let mut strings = Vec::new();
            for clipped in &out.shapes { texts(&clipped.shape, &mut strings); }
            strings
        }
        fn queue(view: &mut LiveUi, completed_at: Instant, result: Result<Snapshot, String>) {
            let (tx, rx) = mpsc::channel();
            view.worker = Some(rx);
            tx.send(SnapshotReceipt { completed_at, result }).unwrap_or_else(|_| panic!("snapshot receiver dropped"));
        }
        let ctx = egui::Context::default();
        let now = Instant::now();
        let first = now.checked_sub(Duration::from_secs(32)).unwrap();
        let queued = now.checked_sub(Duration::from_secs(30)).unwrap();
        let mut view = LiveUi {
            base: BASE.into(), received: Some(first), previous_at: Some(first),
            snapshot: Some(snapshot(100, 1)), selected: Some(ID.into()), motion: true,
            ..Default::default()
        };
        view.exact.id = Some(ID.into());
        view.exact.result = Some(Ok(None));
        queue(&mut view, queued, Ok(snapshot(200, 2)));
        let old = paint(&ctx, &mut view);
        assert_eq!(view.received, Some(queued));
        assert_eq!(view.previous_at, Some(queued));
        assert_eq!(view.snapshot.as_ref().unwrap().dropped, 2);
        // Legacy rate uses the actual two-second receipt interval, not the
        // 32-second UI drain delay. Although measured then, it is now stale.
        assert_eq!(view.rates.get(ID), Some(&50.0));
        assert!(old.iter().any(|t| t == STALE), "{old:?}");
        assert!(old.iter().any(|t| t.contains("速率已过期")), "{old:?}");
        assert!(!old.iter().any(|t| t == EXACT), "{old:?}");
        assert!(view.exact.id.is_none() && view.exact.result.is_none());
        assert!(view.worker.is_none());

        // A genuinely current receipt is usable; its old-to-new interval is
        // too long, so don't invent a zero or carry over the stale rate.
        let fresh_at = Instant::now();
        let current = fresh_at.checked_sub(Duration::from_secs(2)).unwrap();
        queue(&mut view, current, Ok(snapshot(300, 3)));
        let fresh = paint(&ctx, &mut view);
        assert_eq!(view.received, Some(current));
        assert!(view.rates.is_empty());
        assert!(!fresh.iter().any(|t| t == STALE));
        assert!(fresh.iter().any(|t| t == EXACT), "{fresh:?}");
        queue(&mut view, fresh_at, Ok(snapshot(300, 4)));
        let _ = paint(&ctx, &mut view);
        assert_eq!(view.rates.get(ID), Some(&0.0)); // Measured zero remains zero.

        // Errors keep the last valid sample/time and never mark it fresh.
        queue(&mut view, fresh_at, Err("queued fetch error".into()));
        let failed = paint(&ctx, &mut view);
        assert_eq!(view.received, Some(fresh_at));
        assert_eq!(view.snapshot.as_ref().unwrap().dropped, 4);
        assert_eq!(view.error.as_deref(), Some("queued fetch error"));
        assert!(failed.iter().any(|t| t == STALE));
        assert!(!failed.iter().any(|t| t == EXACT));
    }

    #[test]
    fn cached_event_expires_between_polls_on_both_paths() {
        let responding = request_with(serde_json::json!({
            "status":"responding", "last_response_ms":4950, "last_upstream_ms":4980,
        }));
        assert!(responding.returning(49));
        assert!(!responding.returning(50));
        assert!(responding.upstream_returning(19));
        assert!(!responding.upstream_returning(20));
        assert_eq!(responding.label(49), "近期有响应");
        assert_eq!(responding.label(50), "近期无新数据");
        let waiting = request_with(serde_json::json!({"status":"waiting", "last_upstream_ms":4950}));
        assert_eq!(waiting.label(49), "上游返回 / 等待下游");
        assert_eq!(waiting.label(50), "等待响应");
    }

    #[test]
    fn pause_rejects_inflight_result_even_after_resuming() {
        fn snap(dropped: u64) -> Snapshot {
            serde_json::from_value(serde_json::json!({
                "available": true, "dropped": dropped, "requests": []
            })).unwrap()
        }
        let ctx = egui::Context::default();
        let now = Instant::now();
        let base = "http://127.0.0.1:1";
        let (tx, rx) = mpsc::channel();
        let mut ui = LiveUi {
            base: base.to_owned(), paused: true, started: Some(now), received: Some(now),
            snapshot: Some(snap(7)), worker: Some(rx), ..Default::default()
        };
        ui.poll(&ctx, base);
        assert!(ui.worker_invalidated && ui.worker.is_some());
        ui.paused = false;
        tx.send(SnapshotReceipt::completed(Ok(snap(9)))).unwrap();
        ui.poll(&ctx, base);
        assert_eq!(ui.snapshot.as_ref().unwrap().dropped, 7);
        assert_eq!(ui.received, Some(now));
        assert!(ui.worker.is_none() && !ui.worker_invalidated);

        let (tx, rx) = mpsc::channel();
        ui.worker = Some(rx);
        ui.paused = true;
        tx.send(SnapshotReceipt::completed(Err("stale error".into()))).unwrap();
        ui.poll(&ctx, base);
        assert!(ui.error.is_none() && ui.worker.is_none());
        let (tx, rx) = mpsc::channel();
        ui.worker = Some(rx);
        ui.paused = false;
        tx.send(SnapshotReceipt::completed(Ok(snap(11)))).unwrap();
        ui.poll(&ctx, base);
        assert_eq!(ui.snapshot.as_ref().unwrap().dropped, 11);
    }

    #[test]
    fn cached_event_preserves_no_data_zero_and_terminal_states() {
        assert_eq!(event_age_at_display(None, 200), None);
        assert_eq!(event_age_at_display(Some(0), 0), Some(0));
        assert_eq!(event_age_at_display(Some(4950), 200), Some(5150));
        assert_eq!(event_age_at_display(Some(u64::MAX), 1), Some(u64::MAX));
        for status in ["finished", "failed", "cancelled"] {
            let row = request_with(serde_json::json!({"status":status, "last_response_ms":0, "last_upstream_ms":0}));
            assert!(!row.returning(0));
            assert!(!row.upstream_returning(0));
        }
    }
}

#[cfg(all(windows, feature = "fixture-frame-export"))]
pub(crate) fn fixture_live_frozen(ui: &mut Ui, dense: bool) {
    // Paused and isolated: no polling, exact-trace fetch or live freshness claim.
    // The fixture's raw-input guard prevents the pause control being toggled.
    let mut snapshot: Snapshot=serde_json::from_value(serde_json::json!({
        "available":true,"dropped":0,
        "requests":[
            {"id":"synthetic-flow-wait","elapsed_ms":880,"last_response_ms":null,
             "chunks":0,"bytes":0,"status":"waiting","attempts":[
                {"provider":"fixture-primary","model":"fixture/text-model","status":"waiting","index":1}]},
            {"id":"synthetic-flow-return","elapsed_ms":1800,"first_data_ms":400,
             "first_useful_output_ms":410,"max_useful_output_gap_ms":200,"useful_output_events":4,
             "last_response_ms":100,"last_upstream_ms":80,"upstream_bytes":18000,
             "chunks":4,"bytes":12000,"status":"responding","attempts":[
                {"provider":"fixture-backup","model":"fixture/reasoning-model","status":"upstream_ready","index":1}]},
            {"id":"synthetic-flow-limited","elapsed_ms":520,"last_response_ms":null,
             "chunks":0,"bytes":0,"status":"failed","attempts":[
                {"provider":"fixture-limited","model":"fixture/text-model","status":"failed","index":1,
                 "upstream_response_status":429}]},
            {"id":"synthetic-flow-dispatch","elapsed_ms":900,"last_response_ms":null,
             "chunks":0,"bytes":0,"status":"failed","attempts":[
                {"provider":"fixture-offline","model":"fixture/text-model","status":"failed","index":1}]}
        ]
    })).expect("fixed synthetic LiveFlow DTO");
    if dense {
        for i in 0..32 {
            let status=if i%4==0 {"failed"}else if i%4==1 {"waiting"}else {"responding"};
            let attempt=if status=="failed" {"failed"}else if status=="waiting" {"waiting"}else {"upstream_ready"};
            let provider=if i%2==0 {"fixture-primary"}else {"fixture-backup"};
            let row=serde_json::from_value(serde_json::json!({
                "id":format!("synthetic-flow-dense-{i:02}"),"elapsed_ms":1000+i*200,
                "status":status,"first_data_ms":if status=="responding"{Some(200)}else{None},
                "chunks":if status=="responding"{3}else{0},"bytes":if status=="responding"{1200}else{0},
                "useful_output_events":if status=="responding"{Some(3)}else{None},
                "last_response_ms":if status=="responding"{Some(80)}else{None},
                "attempts":[{"provider":provider,"model":"fixture/text-model","status":attempt,"index":1}]
            })).expect("fixed synthetic dense LiveFlow DTO");
            snapshot.requests.push(row);
        }
    }
    let mut state=LiveUi {snapshot:Some(snapshot),paused:true,
        base:"fixture-only".into(),motion:false,selected:Some("synthetic-flow-limited".into()),
        ..Default::default()};
    state.show(ui,"fixture-only");
}
