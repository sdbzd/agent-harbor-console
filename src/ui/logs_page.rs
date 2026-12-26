//! 日志页：控制台唯一的增量视图。
//!
//! 数据源是网关 `GET /admin/logs`（进程内 `tracing` 环形缓冲，真实事件），
//! 按 `nextId` 游标增量拉取 —— 不是全量重取，也不是 mock 数据。
//!
//! 交互约定（对齐 freellmapi 的 `LogsPage`）：
//! - 最新在上，不需要自动滚到底；
//! - 级别 pill 带环形缓冲内的总量（不受筛选影响），与 freellmapi 的 `counts` 一致；
//! - 点行展开该条的结构化字段（`provider` / `model` / `event` / `request_id` …）。

use crate::kernel::i18n;
use std::time::Instant;

use egui::{RichText, Sense};
use egui_extras::Column;

use crate::gateway::{LogEntryView, LogQuery, LogsView, LOG_LEVELS};
use crate::theme::graphite::{self, palette_for_ui};
use crate::ui::trace_page::observation_skin as skin;
use crate::widgets::{self, surface::{self, Tone}};

/// 单次轮询的条数（网关侧再夹到 1000）。
const POLL_LIMIT: usize = 200;
/// 本地缓冲上限，与网关环形缓冲同量级。
const MAX_BUFFER: usize = 2000;

pub struct LogsState {
    /// 四个级别是否参与筛选（debug / info / warn / error，下标与 `LOG_LEVELS` 对齐）
    pub active: [bool; 4],
    pub q: String,
    pub request_id: Option<String>,
    pub provider: Option<String>,
    pub event: Option<String>,
    pub entries: Vec<LogEntryView>,
    /// 增量游标：上一轮返回的 `nextId`；0 = 从头取
    pub next_id: u64,
    pub counts: [u64; 4],
    pub capacity: u64,
    pub paused: bool,
    /// 展开的那条（id）
    pub expanded: Option<u64>,
    pub loading: bool,
    pub err: Option<String>,
    pub providers: Vec<String>,
    pub events: Vec<String>,
    pub last_poll: Option<Instant>,
    pub last_attempt: Option<Instant>,
    pub pending_reset: bool,
}

impl Default for LogsState {
    fn default() -> Self {
        Self {
            active: [false, true, true, true],
            q: String::new(),
            request_id: None,
            provider: None,
            event: None,
            entries: Vec::new(),
            next_id: 0,
            counts: [0; 4],
            capacity: 0,
            paused: false,
            expanded: None,
            loading: false,
            err: None,
            providers: Vec::new(),
            events: Vec::new(),
            last_poll: None,
            last_attempt: None,
            pending_reset: false,
        }
    }
}

impl LogsState {
    /// 当前筛选下的级别列表（空 = 不过滤，网关会按默认三档处理）。
    pub fn levels(&self) -> Vec<String> {
        LOG_LEVELS
            .iter()
            .enumerate()
            .filter(|(i, _)| self.active[*i])
            .map(|(_, l)| (*l).to_string())
            .collect()
    }

    /// 增量查询：带上游标。
    pub fn query(&self) -> LogQuery {
        LogQuery {
            levels: self.levels(),
            q: self.q.clone(),
            provider: self.provider.clone().unwrap_or_default(),
            event: self.event.clone().unwrap_or_default(),
            since_id: self.next_id,
            // The existing Gateway returns newest-N matching rows, not all history.
            // Scan a larger bounded page for structured request-ID correlation.
            limit: if self.request_id.is_some() { 1000 } else { POLL_LIMIT },
        }
    }

    pub fn focus_request(&mut self, request_id: String) {
        self.request_id = Some(request_id);
        self.q.clear();
        self.provider = None;
        self.event = None;
        self.active = [true; 4];
        self.paused = false;
        self.err = None;
        self.last_poll = None;
    }

    /// 筛选条件变化：清游标与缓冲，下一次从头取。
    pub fn reset(&mut self) {
        self.entries.clear();
        self.next_id = 0;
        self.expanded = None;
    }

    /// 落地一轮响应。`next_id` 回退说明网关重启过，旧游标作废，整表重来。
    pub fn apply(&mut self, v: LogsView) {
        let entries = v.entries.into_iter().filter(|e| self.request_id.as_deref()
            .is_none_or(|id| e.fields.get("request_id").and_then(|v| v.as_str()) == Some(id)));
        if self.next_id == 0 || v.next_id < self.next_id {
            self.entries = entries.collect();
        } else {
            let last = self.entries.last().map(|e| e.id).unwrap_or(0);
            for e in entries {
                if e.id > last {
                    self.entries.push(e);
                }
            }
        }
        self.next_id = v.next_id;
        self.counts = v.counts;
        self.capacity = v.capacity;
        if self.entries.len() > MAX_BUFFER {
            let n = self.entries.len() - MAX_BUFFER;
            self.entries.drain(0..n);
        }
        self.loading = false;
        self.err = None;
        self.last_poll = Some(Instant::now());
        self.collect_options();
    }

    /// 从缓冲里收集 provider / event 候选值，供下拉框使用。
    fn collect_options(&mut self) {
        let mut prov: Vec<String> = Vec::new();
        let mut ev: Vec<String> = Vec::new();
        for e in &self.entries {
            if let Some(v) = e.fields.get("provider").and_then(|v| v.as_str()) {
                if !prov.iter().any(|x| x == v) {
                    prov.push(v.to_string());
                }
            }
            if let Some(v) = e.fields.get("event").and_then(|v| v.as_str()) {
                if !ev.iter().any(|x| x == v) {
                    ev.push(v.to_string());
                }
            }
        }
        prov.sort();
        ev.sort();
        self.providers = prov;
        self.events = ev;
    }
}

pub enum LogsAction {
    None,
    /// 立即拉一轮（不重置游标）
    Poll,
    /// 条件变了：清空游标后从头拉
    Reset,
}

fn level_tone(level: &str) -> Tone {
    match level {
        "error" => Tone::Error,
        "warn" => Tone::Warning,
        "debug" => Tone::Neutral,
        _ => Tone::Info,
    }
}

fn level_label(level: &str) -> &'static str {
    match level {
        "debug" => i18n::t("调试"),
        "warn" => i18n::t("警告"),
        "error" => i18n::t("错误"),
        _ => i18n::t("信息"),
    }
}

fn fmt_ts(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|d| {
            d.with_timezone(&chrono::Local)
                .format("%H:%M:%S%.3f")
                .to_string()
        })
        .unwrap_or_default()
}

fn fmt_day(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|d| {
            d.with_timezone(&chrono::Local)
                .format("%Y-%m-%d")
                .to_string()
        })
        .unwrap_or_default()
}

pub fn show(ui: &mut egui::Ui, state: &mut LogsState) -> LogsAction {
    graphite::page(ui, |ui| show_surface(ui, state))
}

fn show_surface(ui: &mut egui::Ui, state: &mut LogsState) -> LogsAction {
    let p = palette_for_ui(ui);
    let mut action = LogsAction::None;

    widgets::page_frame(ui).show(ui, |ui| {
        skin::page_header(
            ui,
            i18n::t("日志"),
            i18n::t("网关 tracing 事件流 · 环形缓冲最近 2000 条 · 每 2 秒增量拉取"),
            |ui| {
                if surface::small_button(ui, if state.paused { i18n::t("继续") } else { i18n::t("暂停") }).clicked() {
                    state.paused = !state.paused;
                }
                if surface::small_button(ui, i18n::t("刷新")).clicked() {
                    action = LogsAction::Poll;
                }
                if ui.add_enabled_ui(!state.loading, |ui| surface::small_button(ui, i18n::t("清空本地"))).inner.clicked() {
                    state.entries.clear();
                    state.expanded = None;
                }
            },
        );
        ui.add_space(10.0);

        // ── 筛选条 ──
        let mut changed = false;
        skin::section_card(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            for (i, level) in LOG_LEVELS.iter().enumerate() {
                let text = format!("{} {}", level_label(level), widgets::fmt_num(state.counts[i]));
                if surface::chip(ui, &text, state.active[i]).clicked() {
                    // The server interprets an empty levels list as its default filter.
                    // Keep at least one level selected so UI and request agree.
                    if !state.active[i] || state.active.iter().filter(|&&v| v).count() > 1 {
                        state.active[i] = !state.active[i];
                        changed = true;
                    }
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            let resp = ui.add_sized(
                [260.0, 30.0],
                egui::TextEdit::singleline(&mut state.q)
                    .hint_text(i18n::t("搜索消息…"))
                    .font(egui::TextStyle::Small),
            );
            if resp.changed() {
                changed = true;
            }
            ui.add_space(6.0);
            if surface::select_opt(
                ui,
                "logs_prov",
                120.0,
                &mut state.provider,
                &state.providers,
                i18n::t("全部渠道"),
            ) {
                changed = true;
            }
            if surface::select_opt(
                ui,
                "logs_event",
                140.0,
                &mut state.event,
                &state.events,
                i18n::t("全部事件"),
            ) {
                changed = true;
            }
        });
        });
        if changed {
            action = LogsAction::Reset;
        }

        if let Some(id) = state.request_id.clone() {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(format!("request_id: {id}")).monospace().small());
                if skin::outline_button(ui, i18n::t("清除请求关联")).clicked() {
                    state.request_id = None;
                    action = LogsAction::Reset;
                }
            });
            skin::muted(ui, i18n::t("按结构化请求ID精确匹配；每次最多扫描网关返回的1000条近期日志，不含磁盘历史。"));
        }

        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            let mut parts = vec![
                i18n::tf("本地 {} 条", &[&state.entries.len()]),
                i18n::tf("网关缓冲 {} 条", &[&state.capacity]),
            ];
            if state.paused {
                parts.push(i18n::t("已暂停").to_string());
            }
            if state.loading {
                parts.push(i18n::t("拉取中…").to_string());
            }
            if let Some(t) = state.last_poll {
                parts.push(i18n::tf("{} 秒前", &[&t.elapsed().as_secs()]));
            }
            skin::muted(ui, &parts.join(" · "));
            if let Some(e) = &state.err {
                ui.add_space(6.0);
                surface::status(ui, e, Tone::Error);
            }
        });
        ui.add_space(8.0);

        // ── 表格（最新在上）──
        let rows: Vec<&LogEntryView> = state.entries.iter().rev().collect();
        if rows.is_empty() {
            surface::empty_state(
                ui,
                i18n::t("暂无日志"),
                if state.request_id.is_some() {
                    i18n::t("当前返回范围内无关联日志；不代表该请求没有产生过日志。")
                } else {
                    i18n::t("网关启动后的事件会出现在这里；若刚启动，等下一轮轮询（2 秒）")
                },
            );
            return;
        }

        let detail_h = if state.expanded.is_some() { 170.0 } else { 0.0 };
        let table_h = (ui.available_height() - detail_h - 8.0).max(120.0);
        let mut clicked: Option<u64> = None;

        widgets::data_table(
            ui,
            "logs_table",
            &[
                Column::initial(96.0).at_least(70.0),
                Column::initial(64.0).at_least(50.0),
                Column::initial(180.0).at_least(90.0),
                Column::initial(96.0).at_least(60.0),
                Column::remainder().at_least(200.0),
            ],
            table_h,
        )
        .header(28.0, |mut h| {
            for t in [i18n::t("时间"), i18n::t("级别"), i18n::t("来源"), i18n::t("渠道"), i18n::t("消息")] {
                h.col(|ui| {
                    ui.label(RichText::new(t).size(12.0).strong().color(p.text));
                });
            }
        })
        .body(|body| {
            body.rows(28.0, rows.len(), |mut row| {
                let e = rows[row.index()];
                row.col(|ui| {
                    ui.label(
                        RichText::new(fmt_ts(e.ts_ms))
                            .size(11.5)
                            .monospace()
                            .color(p.text_muted),
                    );
                });
                row.col(|ui| {
                    surface::badge(ui, &e.level.to_uppercase(), level_tone(&e.level));
                });
                row.col(|ui| {
                    ui.label(
                        RichText::new(widgets::short(&e.source, 22))
                            .size(11.5)
                            .color(p.text_muted),
                    )
                    .on_hover_text(&e.source);
                });
                row.col(|ui| {
                    match e.fields.get("provider").and_then(|v| v.as_str()) {
                        Some(provider) => {
                            ui.label(RichText::new(provider).size(11.5).color(p.text));
                        }
                        None => {
                            ui.label(RichText::new("—").size(11.5).color(p.text_muted));
                        }
                    }
                });
                row.col(|ui| {
                    let resp = ui.add(
                        egui::Label::new(RichText::new(&e.message).size(12.0))
                            .sense(Sense::click())
                            .truncate(),
                    );
                    if resp.clicked() {
                        clicked = Some(e.id);
                    }
                });
            });
        });

        if let Some(id) = clicked {
            state.expanded = if state.expanded == Some(id) {
                None
            } else {
                Some(id)
            };
        }

        if let Some(id) = state.expanded {
            if let Some(e) = rows.iter().find(|e| e.id == id) {
                ui.add_space(6.0);
                skin::card(ui, |ui| {
                    ui.set_width(ui.available_width());
                    skin::section_title(
                        ui,
                        &format!("#{} · {} · {}", e.id, e.level, fmt_day(e.ts_ms)),
                        &fmt_ts(e.ts_ms),
                    );
                    ui.add_space(4.0);
                    ui.label(RichText::new(&e.message).size(12.5));
                    ui.add_space(4.0);
                    skin::kv(ui, i18n::t("来源"), &e.source);
                    if !e.fields.is_empty() {
                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            for (k, v) in &e.fields {
                                let text = match v.as_str() {
                                    Some(s) => format!("{k} = {s}"),
                                    None => format!("{k} = {v}"),
                                };
                                surface::chip(ui, &text, false);
                            }
                        });
                    }
                });
            }
        }
    });

    action
}

#[cfg(test)]
mod request_correlation_tests {
    use super::*;

    #[test]
    fn correlation_is_exact_and_cursor_advances_over_nonmatching_rows() {
        let mut state = LogsState::default();
        state.focus_request("req-1".into());
        assert_eq!(state.query().limit, 1000);
        assert!(state.query().q.is_empty());
        assert_eq!(state.levels().len(), 4);
        let entry = |id, request_id: Option<&str>| {
            let mut e = LogEntryView { id, message: "req-1".into(), ..Default::default() };
            if let Some(request_id) = request_id {
                e.fields.insert("request_id".into(), serde_json::json!(request_id));
            }
            e
        };
        state.apply(LogsView { entries: vec![entry(1, Some("req-1")), entry(2, Some("req-10")), entry(3, None)],
            next_id: 3, ..Default::default() });
        assert_eq!(state.entries.iter().map(|e| e.id).collect::<Vec<_>>(), vec![1]);
        assert_eq!(state.next_id, 3);
        state.apply(LogsView { entries: vec![entry(4, Some("other"))], next_id: 4, ..Default::default() });
        assert_eq!(state.entries.len(), 1);
        assert_eq!(state.next_id, 4);
        state.apply(LogsView { entries: vec![entry(5, Some("req-1"))], next_id: 5, ..Default::default() });
        assert_eq!(state.entries.len(), 2);
    }
}


#[cfg(test)]
#[test]
fn logs_entire_surface_preserves_rows_correlation_and_paints_severity_in_both_modes() {
    use crate::ui::widgets::surface_paint_test_support as paint;
    for dark in [false, true] {
        let ctx = paint::context(dark);
        let p = graphite::palette(&ctx);
        let mut state = LogsState::default();
        state.focus_request("scope-fixture".into());
        let mut row = LogEntryView { id: 7, message: "Visible log fixture".into(), level: "error".into(), ..Default::default() };
        row.fields.insert("request_id".into(), serde_json::json!("scope-fixture"));
        row.fields.insert("provider".into(), serde_json::json!("fixture-provider"));
        state.apply(LogsView { entries: vec![row], next_id: 8, ..Default::default() });
        for width in [900.0, 1600.0] {
            let output = ctx.run_ui(paint::input(width), |ui| {
                assert!(matches!(show(ui, &mut state), LogsAction::None));
                assert_eq!(palette_for_ui(ui).card, crate::theme::CARD);
            });
            paint::assert_ink(&output.shapes, "ERROR", p.red);
            paint::assert_ink(&output.shapes, "fixture-provider", p.text);
            paint::assert_fill(&output.shapes, p.card);
            assert_eq!(state.entries.len(), 1);
            assert_eq!(state.next_id, 8);
            assert_eq!(state.request_id.as_deref(), Some("scope-fixture"));
            assert_eq!(state.active, [true; 4]);
        }
    }
}
