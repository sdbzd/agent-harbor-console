//! 异步取数器：后台线程拉数据，UI 线程只读。

use crate::kernel::repaint::Repaint;
use serde_json::Value;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use super::api::fetch;
use super::dto::*;

pub fn spawn_poller(
    repaint: Repaint,
    base: String,
    poll_secs: u64,
) -> (mpsc::Sender<Cmd>, mpsc::Receiver<Snapshot>) {
    let (cmd_tx, cmd_rx) = mpsc::channel::<Cmd>();
    let (tx, rx) = mpsc::channel::<Snapshot>();
    std::thread::spawn(move || {
        let mut base = base;
        let mut poll = poll_secs.max(1);
        loop {
            let snap = fetch(&base);
            let alive = tx.send(snap).is_ok();
            repaint();
            if !alive {
                break;
            }
            match cmd_rx.recv_timeout(Duration::from_secs(poll)) {
                Ok(Cmd::SetUrl(u)) => {
                    base = u;
                }
                Ok(Cmd::SetPoll(p)) => {
                    poll = p.max(1);
                }
                Ok(Cmd::Refresh) => {} // 立即进入下一轮 fetch
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
    });
    (cmd_tx, rx)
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

pub struct Fetcher<T> {
    tx: mpsc::Sender<Result<T, String>>,
    rx: mpsc::Receiver<Result<T, String>>,
    pub value: Option<T>,
    pub loading: bool,
    pub err: Option<String>,
    pub loaded_at: Option<Instant>,
}

impl<T> Default for Fetcher<T> {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            tx,
            rx,
            value: None,
            loading: false,
            err: None,
            loaded_at: None,
        }
    }
}

impl<T: Send + 'static> Fetcher<T> {
    pub fn load(&mut self, base: &str, f: fn(&str) -> Result<T, String>) {
        if self.loading {
            return;
        }
        self.loading = true;
        self.err = None;
        let tx = self.tx.clone();
        let base = base.to_string();
        std::thread::spawn(move || {
            let _ = tx.send(f(&base));
        });
    }
    /// 若从未加载或已过期（>30s）且当前不在加载中，则拉取。返回是否发起。
    pub fn ensure(&mut self, base: &str, f: fn(&str) -> Result<T, String>) -> bool {
        let stale = self
            .loaded_at
            .map_or(true, |t| t.elapsed() > Duration::from_secs(30));
        if stale && !self.loading {
            self.load(base, f);
            true
        } else {
            false
        }
    }
    pub fn force(&mut self, base: &str, f: fn(&str) -> Result<T, String>) {
        self.loading = false;
        self.load(base, f);
    }
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        while let Ok(r) = self.rx.try_recv() {
            self.loading = false;
            changed = true;
            match r {
                Ok(v) => {
                    self.value = Some(v);
                    self.loaded_at = Some(Instant::now());
                    self.err = None;
                }
                Err(e) => self.err = Some(e),
            }
        }
        changed
    }
    pub fn clear(&mut self) {
        self.value = None;
        self.loaded_at = None;
        self.err = None;
        self.loading = false;
    }
}
