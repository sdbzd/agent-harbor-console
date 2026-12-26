//! 异步取数器：后台线程拉数据，UI 线程只读。

use crate::kernel::repaint::Repaint;
use serde_json::Value;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use super::api::{fetch_admin_snapshot, probe_live};
use super::dto::*;

/// Heartbeats report HTTP responsiveness only, never management authorization.
#[derive(Debug)]
pub struct Heartbeat {
    pub live: Option<bool>,
    pub error: Option<String>,
    pub elapsed_ms: u64,
    pub started: Instant,
}

pub fn spawn_poller(
    repaint: Repaint,
    base: String,
    poll_secs: u64,
) -> (mpsc::Sender<Cmd>, mpsc::Receiver<Snapshot>, mpsc::Receiver<Heartbeat>) {
    let (cmd_tx, cmd_rx) = mpsc::channel::<Cmd>();
    let (tx, rx) = mpsc::channel::<Snapshot>();
    let (heartbeat_tx, heartbeat_rx) = mpsc::channel::<Heartbeat>();
    // Session owns both workers. Closing its receivers stops the old workers
    // after their bounded requests. Address changes always create a new session.
    let heartbeat_base = base.clone();
    let heartbeat_repaint = repaint.clone();
    std::thread::spawn(move || {
        let mut previous = None;
        loop {
            let started = Instant::now();
            let (live, error) = probe_live(&heartbeat_base);
            let state = (live, error_class(error.as_deref(), None));
            let elapsed_ms = started.elapsed().as_millis() as u64;
            if previous != Some(state) {
                write_connection_log(&format!("heartbeat={live:?} heartbeat_ms={elapsed_ms} heartbeat_error={}", state.1));
                previous = Some(state);
            }
            if heartbeat_tx.send(Heartbeat { live, error, elapsed_ms, started }).is_err() { break; }
            heartbeat_repaint();
            std::thread::sleep(Duration::from_secs(2));
        }
    });
    std::thread::spawn(move || {
        let mut poll = poll_secs.max(1);
        let mut previous = None;
        let mut failures = 0u32;
        let mut last_log = None::<Instant>;
        loop {
            let snap = fetch_admin_snapshot(&base);
            let state = (snap.ok, snap.status_http, error_class(snap.error.as_deref(), snap.status_http));
            let periodic = last_log.is_none_or(|t| t.elapsed() >= Duration::from_secs(60));
            if previous != Some(state) || (periodic && (!snap.ok || snap.status_ms >= 1000)) {
                log_connection(&snap);
                previous = Some(state);
                last_log = Some(Instant::now());
            }
            failures = if snap.ok { 0 } else { failures.saturating_add(1) };
            if tx.send(snap).is_err() { break; }
            repaint();
            // Fast first retry, then bounded backoff; do not wait a large
            // configured dashboard interval to recover from an outage.
            let delay = if failures == 0 { poll } else { retry_delay(failures) };
            // A manual refresh may shorten normal polling/backoff, but cannot
            // trigger a tight loop under repeated clicks or heartbeat events.
            if !wait_for_poll(&cmd_rx, &mut poll, Duration::from_secs(delay),
                Duration::from_secs(1)) { break; }
        }
    });
    (cmd_tx, rx, heartbeat_rx)
}

/// Wait for automatic polling or a coalesced explicit refresh. Respect a
/// minimum quiet period after each request, and stop on session disconnect.
fn wait_for_poll(rx: &mpsc::Receiver<Cmd>, poll: &mut u64, delay: Duration, minimum: Duration) -> bool {
    let started = Instant::now();
    let mut deadline = started + delay;
    let earliest = started + minimum.min(delay);
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() { break; }
        match rx.recv_timeout(remaining) {
            Ok(Cmd::SetPoll(p)) => {
                *poll = p.max(1);
                deadline = earliest;
            }
            Ok(Cmd::Refresh) => deadline = earliest,
            Err(mpsc::RecvTimeoutError::Timeout) => break,
            Err(mpsc::RecvTimeoutError::Disconnected) => return false,
        }
    }
    // Drain a bounded burst, preserving the most recent configured interval.
    // Never let a continuously producing sender starve the poll worker.
    for _ in 0..256 {
        match rx.try_recv() {
            Ok(Cmd::SetPoll(p)) => *poll = p.max(1),
            Ok(Cmd::Refresh) => {}
            Err(mpsc::TryRecvError::Empty) => break,
            Err(mpsc::TryRecvError::Disconnected) => return false,
        }
    }
    true
}

fn retry_delay(failures: u32) -> u64 {
    match failures { 0 | 1 => 1, 2 => 2, 3 => 4, _ => 8 }
}

/// Small bounded local diagnostic file alongside settings.json.
fn log_connection(s: &Snapshot) {
    // Fixed error categories only: never persist raw URLs, tokens or bodies.
    write_connection_log(&format!("admin_ok={} http={:?} status_ms={} admin_error={}",
        s.ok, s.status_http, s.status_ms, error_class(s.error.as_deref(), s.status_http)));
}

fn write_connection_log(message: &str) {
    use std::io::Write;
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let Ok(_guard) = LOCK.lock() else { return; };
    let path = crate::kernel::store::settings::path().with_file_name("console-connection.log");
    if std::fs::metadata(&path).is_ok_and(|m| m.len() >= 256 * 1024) {
        let backup = path.with_extension("log.old");
        if backup.exists() { let _ = std::fs::remove_file(&backup); }
        if std::fs::rename(&path, &backup).is_err() { return; }
    }
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "{} {}", chrono::Local::now().to_rfc3339(), message);
    }
}

fn error_class(err: Option<&str>, http: Option<u16>) -> &'static str {
    if let Some(code) = http {
        return match code { 200..=299 => if err.is_none() { "none" } else { "invalid_response" }, 401 | 403 => "auth", 429 => "rate_limited", 500..=599 => "server_http", _ => "other_http" };
    }
    let Some(err) = err else { return "none" };
    let e = err.to_ascii_lowercase();
    if e.contains("timeout") || e.contains("timed out") || e.contains("超时") { "timeout" }
    else if e.contains("refused") || e.contains("10061") || e.contains("拒绝") { "connection_refused" }
    else if e.contains("invalid") || e.contains("unexpected") || e.contains("解析失败") { "invalid_response" }
    else { "other" }
}

// ── 用量 ─────────────────────────────────────────────────────────────


pub fn spawn_events(repaint: Repaint, base: String) -> mpsc::Receiver<EventView> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let url = format!("{}/admin/events", base.trim_end_matches('/'));
        loop {
            if let Ok(resp) = super::auth::request("GET", &url).call() {
                let reader = resp.into_reader();
                use std::io::BufRead;
                for line in std::io::BufReader::new(reader).lines() {
                    let Ok(line) = line else { break };
                    let Some(payload) = line.strip_prefix("data:") else {
                        continue;
                    };
                    let p = payload.trim();
                    if p.is_empty() {
                        continue;
                    }
                    if let Ok(v) = serde_json::from_str::<Value>(p) {
                        let ev = EventView {
                            kind: v["type"].as_str().unwrap_or("event").to_string(),
                            data: v["data"].to_string(),
                            timestamp: v["timestamp"].as_i64().unwrap_or(0),
                        };
                        if tx.send(ev).is_err() {
                            return;
                        }
                        repaint();
                    }
                }
            }
            std::thread::sleep(Duration::from_secs(3));
        }
    });
    rx
}

// ── 通用异步取数器 ───────────────────────────────────────────────────

/// 一个页面组件的取数器：后台线程 + channel，UI 线程只 poll。
/// Each generation owns a separate channel; cleared results cannot reach the new target.
pub struct Fetcher<T> {
    tx: mpsc::Sender<Result<T, String>>,
    rx: mpsc::Receiver<Result<T, String>>,
    pending: Option<(String, fn(&str) -> Result<T, String>)>,
    repaint: Option<Repaint>,
    last_finished: Option<Instant>,
    /// A request already running when management connectivity recovered is
    /// not evidence of a post-recovery reading.
    discard_inflight_on_retry: bool,
    pub value: Option<T>,
    pub loading: bool,
    pub err: Option<String>,
    pub loaded_at: Option<Instant>,
}

impl<T> Default for Fetcher<T> {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Self { tx, rx, pending: None, repaint: None, last_finished: None, discard_inflight_on_retry: false,
            value: None, loading: false, err: None, loaded_at: None }
    }
}

impl<T: Send + 'static> Fetcher<T> {
    pub fn with_repaint(repaint: Repaint) -> Self {
        Self { repaint: Some(repaint), ..Self::default() }
    }

    pub fn set_repaint(&mut self, repaint: Repaint) {
        self.repaint = Some(repaint);
    }

    pub fn load(&mut self, base: &str, f: fn(&str) -> Result<T, String>) {
        if self.loading { return; }
        self.loading = true;
        self.err = None;
        let tx = self.tx.clone();
        let base = base.to_string();
        let repaint = self.repaint.clone();
        if let Err(e) = std::thread::Builder::new().spawn(move || {
            let result = std::panic::catch_unwind(|| f(&base))
                .unwrap_or_else(|_| Err("Background fetch failed".into()));
            if tx.send(result).is_ok() {
                if let Some(repaint) = repaint { repaint(); }
            }
        }) {
            self.loading = false;
            self.last_finished = Some(Instant::now());
            self.err = Some(format!("Unable to start fetch: {e}"));
        }
    }

    /// Retry at most once per 30 seconds after completion, including failures.
    /// Keep loaded_at as the timestamp of the last successful value.
    pub fn ensure(&mut self, base: &str, f: fn(&str) -> Result<T, String>) -> bool {
        self.ensure_every(base, f, Duration::from_secs(30))
    }

    pub fn ensure_every(&mut self, base: &str, f: fn(&str) -> Result<T, String>, interval: Duration) -> bool {
        let stale = self.last_finished.map_or(true, |t| t.elapsed() >= interval);
        if stale && !self.loading {
            self.load(base, f);
            true
        } else { false }
    }

    /// Coalesce repeated forced refreshes; never start parallel workers for one generation.
    pub fn force(&mut self, base: &str, f: fn(&str) -> Result<T, String>) {
        if self.loading {
            self.pending = Some((base.to_string(), f));
        } else {
            self.load(base, f);
        }
    }

    pub fn poll(&mut self) -> bool {
        let Ok(result) = self.rx.try_recv() else { return false; };
        self.loading = false;
        let superseded = std::mem::take(&mut self.discard_inflight_on_retry);
        if let Some((base, f)) = self.pending.take() {
            // A newer explicit request supersedes the older result.
            // It starts after recovery if a retry was also requested.
            self.last_finished = Some(Instant::now());
            self.load(&base, f);
            return true;
        }
        if superseded {
            // Preserve the last successful data, age and error as-is.  Do
            // not attest freshness or restart backoff from a pre-recovery
            // response. The next visible ensure will start one fresh read.
            self.last_finished = None;
            return true;
        }
        self.last_finished = Some(Instant::now());
        match result {
            Ok(v) => {
                self.value = Some(v);
                self.loaded_at = self.last_finished;
                self.err = None;
            }
            Err(e) => self.err = Some(e),
        }
        true
    }

    /// Allow the next visible page to refresh immediately after reconnection,
    /// without throwing away the last good data or duplicating active workers.
    /// A pre-recovery in-flight result must not restart the interval.
    pub fn retry_now(&mut self) {
        self.last_finished = None;
        self.discard_inflight_on_retry |= self.loading;
    }

    pub fn clear(&mut self) {
        // Disconnect in-flight senders rather than just resetting the visible fields.
        let repaint = self.repaint.take();
        *self = Self::default();
        self.repaint = repaint;
    }
}

/// Separate history caches: one failed or slow endpoint cannot block the summary.
pub struct UsageHistory {
    pub analytics_lifetime: Fetcher<LifeView>,
    pub week: Fetcher<Vec<DayView>>,
    pub model_week: Fetcher<ModelUsageWeek>,
    pub year: Fetcher<Vec<DayView>>,
    pub hours: Fetcher<Vec<HourView>>,
}

impl UsageHistory {
    pub fn new(repaint: Repaint) -> Self {
        Self {
            analytics_lifetime: Fetcher::with_repaint(repaint.clone()),
            week: Fetcher::with_repaint(repaint.clone()),
            model_week: Fetcher::with_repaint(repaint.clone()),
            year: Fetcher::with_repaint(repaint.clone()),
            hours: Fetcher::with_repaint(repaint),
        }
    }
    pub fn poll(&mut self) {
        self.analytics_lifetime.poll();
        self.week.poll();
        self.model_week.poll();
        self.year.poll();
        self.hours.poll();
    }
    pub fn clear(&mut self) {
        self.analytics_lifetime.clear();
        self.week.clear();
        self.model_week.clear();
        self.year.clear();
        self.hours.clear();
    }
    pub fn retry_now(&mut self) {
        self.analytics_lifetime.retry_now();
        self.week.retry_now();
        self.model_week.retry_now();
        self.year.retry_now();
        self.hours.retry_now();
    }
    pub fn ensure_dashboard(&mut self, base: &str, heat: HeatRange) {
        self.year.ensure_every(base, super::api::fetch_usage_year, Duration::from_secs(300));
        match heat {
            HeatRange::Week => { self.week.ensure(base, super::api::fetch_usage_week); }
            HeatRange::Day => { self.hours.ensure(base, super::api::fetch_usage_hours); }
            _ => {}
        }
    }
    pub fn force_dashboard(&mut self, base: &str, heat: HeatRange) {
        self.year.force(base, super::api::fetch_usage_year);
        match heat {
            HeatRange::Week => self.week.force(base, super::api::fetch_usage_week),
            HeatRange::Day => self.hours.force(base, super::api::fetch_usage_hours),
            _ => {}
        }
    }
    pub fn ensure_analytics(&mut self, base: &str) {
        // Month/Year activity reads the shared year cache; entering
        // Analytics directly must populate it too (same 300s TTL as
        // the dashboard, no duplicate polling).
        self.year.ensure_every(base, super::api::fetch_usage_year, Duration::from_secs(300));
        self.analytics_lifetime.ensure(base, super::api::fetch_analytics_lifetime);
        self.model_week.ensure_every(base, super::api::fetch_model_usage_week, Duration::from_secs(60));
        self.week.ensure(base, super::api::fetch_usage_week);
        self.hours.ensure(base, super::api::fetch_usage_hours);
    }
    pub fn force_analytics(&mut self, base: &str) {
        self.year.force(base, super::api::fetch_usage_year);
        self.analytics_lifetime.force(base, super::api::fetch_analytics_lifetime);
        self.model_week.force(base, super::api::fetch_model_usage_week);
        self.week.force(base, super::api::fetch_usage_week);
        self.hours.force(base, super::api::fetch_usage_hours);
    }
}

/// Harbor's calendar buckets are sorted oldest first.
pub fn last_days(days: &[DayView], count: usize) -> &[DayView] {
    &days[days.len().saturating_sub(count)..]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(_: &str) -> Result<u32, String> { Ok(7) }

    #[test]
    fn historical_cache_has_its_own_interval() {
        let mut f = Fetcher::<u32>::default();
        f.tx.send(Ok(1)).unwrap();
        assert!(f.poll());
        f.last_finished = Some(Instant::now() - Duration::from_secs(60));
        assert!(!f.ensure_every("test", sample, Duration::from_secs(300)));
        assert_eq!(f.value, Some(1));
        assert!(f.ensure_every("test", sample, Duration::from_secs(30)));
    }

    #[test]
    fn analytics_lifetime_cache_is_independent_and_cleared_on_target_change() {
        let mut h = UsageHistory::new(crate::kernel::repaint::repaint_fn(|| {}));
        let mut dashboard = Fetcher::<UsageView>::default();
        dashboard.tx.send(Ok(UsageView { range: DashboardRange::Day, ..Default::default() })).unwrap();
        assert!(dashboard.poll());
        h.analytics_lifetime.tx.send(Ok(LifeView { requests: 100, ..Default::default() })).unwrap();
        h.poll();
        let loaded_at = h.analytics_lifetime.loaded_at;
        // Dashboard range changes neither replace nor refresh the lifetime cache.
        dashboard.tx.send(Ok(UsageView { range: DashboardRange::Month, ..Default::default() })).unwrap();
        assert!(dashboard.poll());
        assert_eq!(h.analytics_lifetime.value.as_ref().unwrap().requests, 100);
        assert_eq!(h.analytics_lifetime.loaded_at, loaded_at);
        // A refresh failure preserves the last good value with its real age.
        h.analytics_lifetime.tx.send(Err("offline".into())).unwrap();
        h.poll();
        assert_eq!(h.analytics_lifetime.err.as_deref(), Some("offline"));
        assert_eq!(h.analytics_lifetime.loaded_at, loaded_at);
        h.retry_now();
        assert!(h.analytics_lifetime.last_finished.is_none());
        assert_eq!(h.analytics_lifetime.value.as_ref().unwrap().requests, 100);
        let old_target = h.analytics_lifetime.tx.clone();
        h.clear();
        assert!(old_target.send(Ok(LifeView::default())).is_err());
        h.poll();
        assert!(h.analytics_lifetime.value.is_none());
        assert!(h.analytics_lifetime.loaded_at.is_none());
        assert!(h.analytics_lifetime.err.is_none());
        assert!(!h.analytics_lifetime.loading);
    }

    #[test]
    fn analytics_entry_populates_shared_year_cache_within_ttl() {
        let mut h = UsageHistory::new(crate::kernel::repaint::repaint_fn(|| {}));
        // Direct entry into Analytics starts the shared year fetch.
        h.ensure_analytics("http://127.0.0.1:9");
        assert!(h.year.loading, "direct analytics entry must fetch year");
        // Manual refresh coalesces behind the in-flight year read.
        h.force_analytics("http://127.0.0.1:9");
        assert!(h.year.pending.is_some(), "refresh must queue one year reload");
        // Month -> Year within the 300s TTL reuses the cache, no refetch.
        h.year.loading = false;
        h.year.pending = None;
        h.year.last_finished = Some(Instant::now() - Duration::from_secs(60));
        h.ensure_analytics("http://127.0.0.1:9");
        assert!(!h.year.loading, "fresh year cache must be reused");
        // Past the TTL the next ensure refetches exactly once.
        h.year.last_finished = Some(Instant::now() - Duration::from_secs(301));
        h.ensure_analytics("http://127.0.0.1:9");
        assert!(h.year.loading, "stale year cache must refetch");
        h.ensure_analytics("http://127.0.0.1:9");
        assert!(h.year.pending.is_none(), "ensure must not duplicate polling");
    }

    #[test]
    fn month_reuses_recent_buckets() {
        let rows: Vec<_> = (0..365).map(|n| DayView { requests: n, ..Default::default() }).collect();
        assert_eq!(last_days(&rows, 30).len(), 30);
        assert_eq!(last_days(&rows, 30)[0].requests, 335);
        assert!(last_days(&[], 30).is_empty());
    }

    #[test]
    fn refresh_burst_is_coalesced_and_latest_poll_interval_wins() {
        let (tx, rx) = mpsc::channel();
        for _ in 0..100 { tx.send(Cmd::Refresh).unwrap(); }
        tx.send(Cmd::SetPoll(4)).unwrap();
        tx.send(Cmd::SetPoll(7)).unwrap();
        let mut poll = 3;
        let started = Instant::now();
        assert!(wait_for_poll(&rx, &mut poll, Duration::from_secs(5), Duration::from_millis(25)));
        assert!(started.elapsed() >= Duration::from_millis(25));
        assert_eq!(poll, 7);
        assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
        drop(tx);
        assert!(!wait_for_poll(&rx, &mut poll, Duration::from_secs(5), Duration::from_millis(25)));
    }

    #[test]
    fn diagnostic_categories_distinguish_http_success_from_invalid_data() {
        assert_eq!(error_class(None, Some(200)), "none");
        assert_eq!(error_class(Some("invalid"), Some(200)), "invalid_response");
        assert_eq!(error_class(Some("HTTP 401"), Some(401)), "auth");
        assert_eq!(error_class(Some("HTTP 503"), Some(503)), "server_http");
        assert_eq!(error_class(Some("timed out"), None), "timeout");
    }

    #[test]
    fn recovery_backoff_is_bounded_and_first_retry_is_quick() {
        assert_eq!(retry_delay(1), 1);
        assert_eq!(retry_delay(2), 2);
        assert_eq!(retry_delay(3), 4);
        assert_eq!(retry_delay(u32::MAX), 8);
    }


    #[test]
    fn old_generation_cannot_overwrite_new_target() {
        let mut f = Fetcher::<u32>::default();
        let old = f.tx.clone();
        f.loading = true;
        f.retry_now();
        f.clear();
        assert!(old.send(Ok(99)).is_err());
        assert!(!f.poll());
        assert_eq!(f.value, None);
    }

    #[test]
    fn failure_throttles_automatic_retry_but_preserves_success_time() {
        let mut f = Fetcher::<u32>::default();
        f.tx.send(Ok(1)).unwrap();
        assert!(f.poll());
        let loaded_at = f.loaded_at;
        f.tx.send(Err("offline".into())).unwrap();
        assert!(f.poll());
        assert_eq!(f.value, Some(1));
        assert_eq!(f.loaded_at, loaded_at);
        assert_eq!(f.err.as_deref(), Some("offline"));
        assert!(!f.ensure("test", sample));
    }

    #[test]
    fn reconnect_discards_pre_recovery_receipts_without_refreshing_their_age() {
        for stale_result in [Ok(99), Err("pre-recovery error".to_owned())] {
            let mut f = Fetcher::<u32>::default();
            f.tx.send(Ok(1)).unwrap();
            assert!(f.poll());
            let old_age = f.loaded_at;
            f.err = Some("last real error".into());
            f.loading = true;
            f.retry_now();
            // Repeated recovery observations still discard just one result.
            f.retry_now();
            assert!(!f.ensure_every("isolated", sample, Duration::from_secs(300)));
            f.tx.send(stale_result).unwrap();
            assert!(f.poll());
            assert_eq!(f.value, Some(1));
            assert_eq!(f.loaded_at, old_age);
            assert_eq!(f.err.as_deref(), Some("last real error"));
            assert!(f.last_finished.is_none());
            assert!(!f.loading); // hidden page does not start a worker by itself
            assert!(f.ensure_every("isolated", sample, Duration::from_secs(300)));
            assert!(!f.ensure_every("isolated", sample, Duration::from_secs(300)));
            let deadline = Instant::now() + Duration::from_secs(3);
            while !f.poll() {
                assert!(Instant::now() < deadline, "fresh isolated response not received");
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(f.value, Some(7));
            assert!(f.loaded_at >= old_age);
            assert!(f.err.is_none());
        }
    }

    #[test]
    fn reconnect_with_pending_force_starts_only_the_post_recovery_read() {
        let mut f = Fetcher::<u32>::default();
        f.tx.send(Ok(1)).unwrap();
        assert!(f.poll());
        let old_age = f.loaded_at;
        f.loading = true;
        f.force("isolated", sample);
        f.retry_now();
        f.tx.send(Ok(99)).unwrap();
        assert!(f.poll());
        // The queued explicit read now owns the sole worker; no duplicate
        // automatic read or discard of its eventual valid result.
        assert!(f.pending.is_none());
        assert_eq!(f.value, Some(1));
        assert_eq!(f.loaded_at, old_age);
        assert!(!f.ensure_every("isolated", sample, Duration::from_secs(300)));
        let deadline = Instant::now() + Duration::from_secs(3);
        while !f.poll() {
            assert!(Instant::now() < deadline, "queued isolated response not received");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(f.value, Some(7));
        assert!(f.err.is_none());
        assert!(!f.ensure_every("isolated", sample, Duration::from_secs(300)));
    }

    #[test]
    fn repeated_force_is_coalesced_and_superseded_result_is_discarded() {
        let mut f = Fetcher::<u32>::default();
        f.loading = true;
        f.force("first", sample);
        f.force("latest", sample);
        assert_eq!(f.pending.as_ref().unwrap().0, "latest");
        f.tx.send(Ok(99)).unwrap();
        assert!(f.poll());
        assert_eq!(f.value, None);
        assert!(f.pending.is_none());
        assert!(f.loading || f.err.is_some());
    }
}
