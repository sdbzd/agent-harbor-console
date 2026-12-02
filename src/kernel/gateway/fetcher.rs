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
    initial_mode: PollMode,
) -> (mpsc::Sender<Cmd>, mpsc::Receiver<Snapshot>, mpsc::Receiver<Heartbeat>) {
    let (cmd_tx, cmd_rx) = mpsc::channel::<Cmd>();
    let (tx, rx) = mpsc::channel::<Snapshot>();
    let (heartbeat_tx, heartbeat_rx) = mpsc::channel::<Heartbeat>();
    // Session owns both workers. Closing its receivers stops the old workers
    // after their bounded requests. Address changes always create a new session.
    let heartbeat_base = base.clone();
    let heartbeat_repaint = repaint.clone();
    let (mode_tx, mode_rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut previous = None;
        let mut mode = initial_mode;
        loop {
            // No second health request while the UI is minimized or in the tray.
            // Dropping the management worker's sender also stops this worker.
            while !mode.foreground() {
                match mode_rx.recv() {
                    Ok(next) => mode = next,
                    Err(_) => return,
                }
            }
            // Coalesce queued mode transitions before starting another HTTP request.
            while let Ok(next) = mode_rx.try_recv() { mode = next; }
            if !mode.foreground() { continue; }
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
            match mode_rx.recv_timeout(Duration::from_secs(2)) {
                Ok(next) => mode = next,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
    });
    std::thread::spawn(move || {
        let mut poll = poll_secs.max(1);
        let mut mode = initial_mode;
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
            if !wait_for_poll(&cmd_rx, &mut poll, &mut mode, &mode_tx,
                failures, Duration::from_secs(1)) { break; }
        }
    });
    (cmd_tx, rx, heartbeat_rx)
}

/// Wait for automatic polling or a coalesced explicit refresh. Respect a
/// minimum quiet period after each request, and stop on session disconnect.
fn wait_for_poll(
    rx: &mpsc::Receiver<Cmd>, poll: &mut u64, mode: &mut PollMode,
    heartbeat: &mpsc::Sender<PollMode>, failures: u32, minimum: Duration,
) -> bool {
    let mut started = Instant::now();
    let mut deadline = started + Duration::from_secs(mode.status_delay(*poll, failures));
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let command = if remaining.is_zero() {
            // Read a bounded batch at the deadline, then let the worker proceed.
            match rx.try_recv() {
                Ok(c) => Some(c),
                Err(mpsc::TryRecvError::Empty) => return true,
                Err(mpsc::TryRecvError::Disconnected) => return false,
            }
        } else {
            match rx.recv_timeout(remaining) {
                Ok(c) => Some(c),
                Err(mpsc::RecvTimeoutError::Timeout) => return true,
                Err(mpsc::RecvTimeoutError::Disconnected) => return false,
            }
        };
        let mut refresh = false;
        let mut latest = *mode;
        let mut consume = |cmd| match cmd {
            Cmd::SetPoll(p) => { *poll = p.max(1); refresh = true; }
            Cmd::Refresh => refresh = true,
            Cmd::SetMode(next) => latest = next,
        };
        if let Some(cmd) = command { consume(cmd); }
        for _ in 0..255 {
            match rx.try_recv() {
                Ok(cmd) => consume(cmd),
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => return false,
            }
        }
        drop(consume);
        if latest != *mode {
            *mode = latest;
            let _ = heartbeat.send(latest);
            started = Instant::now();
            deadline = started + if latest.foreground() {
                minimum
            } else {
                Duration::from_secs(latest.status_delay(*poll, failures))
            };
        } else if refresh && mode.foreground() {
            deadline = deadline.min(started + minimum);
        }
        if Instant::now() >= deadline { return true; }
    }
}

fn retry_delay(failures: u32) -> u64 {
    PollMode::Foreground.status_delay(1, failures)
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
    pub value: Option<T>,
    pub loading: bool,
    pub err: Option<String>,
    pub loaded_at: Option<Instant>,
}

impl<T> Default for Fetcher<T> {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Self { tx, rx, pending: None, repaint: None, last_finished: None, value: None,
            loading: false, err: None, loaded_at: None }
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
        self.last_finished = Some(Instant::now());
        if let Some((base, f)) = self.pending.take() {
            // A newer explicit request supersedes the older result.
            self.load(&base, f);
            return true;
        }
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
    pub fn retry_now(&mut self) { self.last_finished = None; }

    pub fn clear(&mut self) {
        // Disconnect in-flight senders rather than just resetting the visible fields.
        let repaint = self.repaint.take();
        *self = Self::default();
        self.repaint = repaint;
    }
}

/// Separate history caches: one failed or slow endpoint cannot block the summary.
pub struct UsageHistory {
    pub week: Fetcher<Vec<DayView>>,
    pub year: Fetcher<Vec<DayView>>,
    pub hours: Fetcher<Vec<HourView>>,
}

impl UsageHistory {
    pub fn new(repaint: Repaint) -> Self {
        Self {
            week: Fetcher::with_repaint(repaint.clone()),
            year: Fetcher::with_repaint(repaint.clone()),
            hours: Fetcher::with_repaint(repaint),
        }
    }
    pub fn poll(&mut self) {
        self.week.poll();
        self.year.poll();
        self.hours.poll();
    }
    pub fn clear(&mut self) {
        self.week.clear();
        self.year.clear();
        self.hours.clear();
    }
    pub fn retry_now(&mut self) {
        self.week.retry_now();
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
        self.week.ensure(base, super::api::fetch_usage_week);
        self.hours.ensure(base, super::api::fetch_usage_hours);
    }
    pub fn force_analytics(&mut self, base: &str) {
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
        let (mode_tx, _mode_rx) = mpsc::channel();
        let mut mode = PollMode::Foreground;
        assert!(wait_for_poll(&rx, &mut poll, &mut mode, &mode_tx, 0, Duration::from_millis(25)));
        assert!(started.elapsed() >= Duration::from_millis(25));
        assert_eq!(poll, 7);
        assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
        drop(tx);
        assert!(!wait_for_poll(&rx, &mut poll, &mut mode, &mode_tx, 0, Duration::from_millis(25)));
    }

    #[test]
    fn background_polling_has_fixed_low_frequency_even_when_offline() {
        for failures in [0, 1, 9] {
            assert_eq!(PollMode::Minimized.status_delay(1, failures), 30);
            assert_eq!(PollMode::Tray.status_delay(1, failures), 60);
        }
        assert_eq!(PollMode::Foreground.status_delay(3, 0), 3);
        assert_eq!(PollMode::Foreground.status_delay(3, 2), 2);
    }

    #[test]
    fn restore_wakes_background_wait_and_ignores_hidden_refresh_burst() {
        let (tx, rx) = mpsc::channel();
        let (mode_tx, mode_rx) = mpsc::channel();
        let mut poll = 3;
        let mut mode = PollMode::Tray;
        tx.send(Cmd::Refresh).unwrap();
        tx.send(Cmd::SetMode(PollMode::Foreground)).unwrap();
        assert!(wait_for_poll(&rx, &mut poll, &mut mode, &mode_tx, 0, Duration::from_millis(10)));
        assert_eq!(mode, PollMode::Foreground);
        assert_eq!(mode_rx.try_recv().unwrap(), PollMode::Foreground);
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
