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
    pub upstream_bytes: u64,
    pub chunks: u64,
    pub bytes: u64,
    pub status: String,
    pub attempts: Vec<Attempt>,
}
const RECENT_MS: u64 = 5_000;

fn event_age_at_display(event_age_ms: Option<u64>, since_snapshot_ms: u64) -> Option<u64> {
    event_age_ms.map(|ms| ms.saturating_add(since_snapshot_ms))
}

impl Request {
    fn active(&self) -> bool { matches!(self.status.as_str(), "waiting" | "responding") }
    fn returning(&self, since_snapshot_ms: u64) -> bool {
        self.active() && event_age_at_display(self.last_response_ms, since_snapshot_ms).is_some_and(|ms| ms < RECENT_MS)
    }
    fn upstream_returning(&self, since_snapshot_ms: u64) -> bool {
        self.active() && event_age_at_display(self.last_upstream_ms, since_snapshot_ms).is_some_and(|ms| ms < RECENT_MS)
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
    if !old.active() || !new.active() || old.attempts.is_empty()
        || old.attempts.len() != new.attempts.len()
        || !old.attempts.iter().zip(&new.attempts).all(|(a, b)| {
            a.index == b.index && a.provider == b.provider && a.model == b.model
        })
        || !(0.5..=6.0).contains(&seconds)
    {
        return None;
    }
    Some(new.upstream_bytes.checked_sub(old.upstream_bytes)? as f64 / seconds)
}

// The vertical scroll area can inherit a wide minimum from earlier widgets;
// graph and detail layout must not use that width beyond the actual viewport.
fn visible_width(ui: &Ui) -> f32 {
    let right = ui.clip_rect().intersect(ui.ctx().content_rect()).right();
    ui.available_width().min(right - ui.cursor().left()).max(1.0)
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
pub struct LiveUi {
    snapshot: Option<Snapshot>,
    worker: Option<mpsc::Receiver<Result<Snapshot, String>>>,
    worker_invalidated: bool,
    started: Option<Instant>,
    received: Option<Instant>,
    base: String,
    error: Option<String>,
    selected: Option<String>,
    provider: Option<String>,
    paused: bool,
    graph_only: bool,
    rates: BTreeMap<String, f64>,
    previous_at: Option<Instant>,
    interval: Option<Interval>,
}
impl LiveUi {
    fn sync_base(&mut self, base: &str) {
        if self.base != base {
            *self = Self::default();
            self.base = base.to_owned();
        }
    }
    fn poll(&mut self, ctx: &egui::Context, base: &str) {
        if let Some(rx) = &self.worker {
            // Drain, but never publish a reply which crossed a pause.
            self.worker_invalidated |= self.paused;
            match rx.try_recv() {
                Ok(_) | Err(mpsc::TryRecvError::Disconnected) if self.worker_invalidated => {
                    self.worker = None;
                    self.worker_invalidated = false;
                }
                Ok(Ok(s)) if s.available => {
                    let now = Instant::now();
                    self.rates.clear();
                    if let (Some(old), Some(at)) = (&self.snapshot, self.previous_at) {
                        let seconds = match (&old.counters, &s.counters) {
                            (Some(a), Some(b)) if a.instance == b.instance => {
                                b.sample_ms.checked_sub(a.sample_ms).map(|ms| ms as f64 / 1000.0)
                            }
                            (None, None) => Some(now.duration_since(at).as_secs_f64()),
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
                    self.interval = self.snapshot.as_ref().and_then(|old| interval(old.counters.as_ref()?, s.counters.as_ref()?));
                    self.previous_at = Some(now);
                    self.snapshot = Some(s); self.received = Some(now); self.error = None; self.worker = None;
                }
                Ok(Ok(_)) => { self.error = Some("监控快照暂不可用".into()); self.worker = None; }
                Ok(Err(e)) => { self.error = Some(e); self.worker = None; }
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
                let _ = tx.send(crate::gateway::fetch_live_flow(&base));
                ctx.request_repaint();
            });
        }
        if !self.paused { ctx.request_repaint_after(Duration::from_millis(500)); }
    }
    pub fn show(&mut self, ui: &mut Ui, base: &str) {
        self.sync_base(base);
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.heading("实时数据流");
            ui.checkbox(&mut self.paused, "暂停");
            if ui.button("全部渠道").clicked() { self.provider = None; }
            ui.checkbox(&mut self.graph_only, "拓扑专注");
        });
        self.poll(ui.ctx(), base);
        let received_age_ms = self.received.map(|t| u64::try_from(t.elapsed().as_millis()).unwrap_or(u64::MAX));
        let fresh = !self.paused && self.error.is_none() && received_age_ms.is_some_and(|ms| ms < RECENT_MS);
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
        let Some(s) = &self.snapshot else { ui.label("等待支持 /admin/live-flow 的 Harbor 内核"); return; };
        let active: Vec<_> = s.requests.iter().filter(|r| r.active()).collect();
        let returning = active.iter().filter(|r| r.returning(since_snapshot_ms)).count();
        let upstream = active.iter().filter(|r| r.upstream_returning(since_snapshot_ms)).count();
        let failed = s.requests.iter().filter(|r| r.status == "failed").count();
        let blue = Color32::from_rgb(55,130,220);
        let green = Color32::from_rgb(20,145,85);
        let red = Color32::from_rgb(195,60,60);
        let orange = Color32::from_rgb(185,125,25);
        ui.horizontal_wrapped(|ui| {
            for (label,value,color) in [("采集并发",active.len(),blue),("上游返回",upstream,green),("下游入队",returning,green),("无近期下游响应",active.len()-returning,orange),("保留失败请求",failed,red)] {
                egui::Frame::group(ui.style()).inner_margin(10.0).show(ui, |ui| {
                    ui.set_min_width(100.0);
                    ui.small(label);
                    ui.label(egui::RichText::new(value.to_string()).size(24.0).strong().color(color));
                });
            }
        });
        let p95 = p95_ms(s.requests.iter().filter_map(|r| r.first_data_ms).collect())
            .map(|ms| format!("{:.2}s", ms as f64 / 1000.0)).unwrap_or_else(|| "—".into());
        let useful_p95 = p95_ms(s.requests.iter().filter_map(Request::useful_first_ms).collect());
        let useful_gap = s.requests.iter().filter_map(Request::useful_gap_ms).max();
        let sample = self.interval.as_ref().filter(|_|fresh);
        let rate = |f: fn(&Interval)->f64| sample.map(|v|format!("{:.1}",f(v))).unwrap_or_else(||"—".into());
        let success = sample.and_then(|v| {
            let total = v.finished.saturating_add(v.failed);
            (total > 0).then(||format!("{:.1}%",100.0*v.finished as f64/total as f64))
        }).unwrap_or_else(||"—".into());
        ui.horizontal_wrapped(|ui| {
            for (label,value) in [
                ("上游接收 B/s", rate(|v|v.upstream_bps)),
                ("下游入队 B/s", rate(|v|v.downstream_bps)),
                ("保留样本首数据 P95",p95),
                ("请求速率 / min",rate(|v|60.0*v.started as f64/v.seconds)),("完成 / s",rate(|v|v.finished as f64/v.seconds)),("区间成功率",success),("区间取消",rate(|v|v.cancelled as f64)),("Token/s","—".into()),("TPM","—".into()),
                ("保留样本网关首条有效输出 P95", output_ms(useful_p95)),
                ("保留样本最长有效输出间隔", output_ms(useful_gap))
            ] {
                egui::Frame::group(ui.style()).inner_margin(8.0).show(ui,|ui|{ui.set_min_width(100.0);ui.small(label);ui.label(egui::RichText::new(value).size(19.0).strong());});
            }
        });
        ui.small(format!("采集丢弃 {} · 全局速率来自内核累积计数差值；请求速率为短区间折算值，非完整60秒RPM；成功率排除取消；渠道速率为共同样本估算；— 表示暂不可测",s.dropped));
        ui.small("有效输出仅指网关观测到的文本或工具增量，不是客户端收包时间。间隔只计两条有效输出之间，不含最后一条之后的等待。");
        // Active traffic and retained failure evidence are distinct counters.
        let mut channel_rates: BTreeMap<String,Option<f64>> = BTreeMap::new();
        let mut groups: BTreeMap<String,(usize,usize,usize)> = BTreeMap::new();
        for r in &s.requests {
            if r.active() {
                let name = r.attempts.last().map(|a| a.provider.as_str()).unwrap_or("未派发");
                let v = groups.entry(name.into()).or_default();
                v.0 += 1;
                v.1 += usize::from(r.upstream_returning(since_snapshot_ms));
                let total = channel_rates.entry(name.into()).or_insert(Some(0.0));
                *total = total.zip(self.rates.get(&r.id).copied().filter(|_| fresh)).map(|(a, b)| a + b);
            }
            if r.status=="failed" {
                let names: std::collections::BTreeSet<_> = r.attempts.iter().map(|a|a.provider.as_str()).collect();
                for name in names { groups.entry(name.into()).or_default().2 += 1; }
            }
        }
        let animate = fresh && !active.is_empty();
        if animate { ui.ctx().request_repaint_after(Duration::from_millis(50)); }
        let phase = ui.input(|i| i.time) as f32;
        egui::ScrollArea::vertical().id_salt("live_workspace").show(ui, |ui| {
            ui.add_space(8.0);
            egui::Frame::group(ui.style()).inner_margin(12.0).show(ui, |ui| {
                ui.horizontal(|ui| { ui.strong("全局动态热力流向"); ui.small(if fresh {"实时"} else {"快照"}); });
                ui.horizontal_wrapped(|ui| { ui.colored_label(blue,"→ 活跃请求（粗细=并发）"); ui.colored_label(green,"← 返回（热度=实测字节速率）"); ui.colored_label(red,"● 保留失败"); });
                if active.is_empty() { ui.small("当前无活跃请求；红色节点表示保留的失败记录，不代表正在运行。"); }
                let w=visible_width(ui);
                if w>=380.0 {
                    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, (groups.len().min(24).max(1) as f32)*58.0+24.0), egui::Sense::hover());
                    let p = ui.painter_at(rect);
                    let mid = rect.center().y;
                    let entry = Pos2::new(rect.left()+w*0.13,mid);
                    let hub = Pos2::new(rect.left()+w*0.43,mid);
                    let tc=ui.visuals().text_color();
                    node(&p,entry,&format!("请求入口 {}",active.len()),tc);
                    node(&p,hub,"Harbor",tc);
                    arrow(&p,entry+Vec2::new(43.0,-6.0),hub+Vec2::new(-43.0,-6.0),blue,active.len(),animate,phase,0.0);
                    arrow(&p,hub+Vec2::new(-43.0,6.0),entry+Vec2::new(43.0,6.0),green,returning,animate,phase,sample.map_or(0.0, |v| v.downstream_bps));
                    for (i,(name,(n,ret,err))) in groups.iter().take(24).enumerate() {
                        let end = Pos2::new(rect.left()+w*0.81,rect.top()+40.0+i as f32*58.0);
                        let color=if *n==0 && *err>0 {red} else {tc};
                        node(&p,end,&name.chars().take(13).collect::<String>(),color);
                        let channel_rate = channel_rates.get(name).copied().flatten();
                        let rate_label = channel_rate.map_or_else(|| "—".to_owned(), |v| format!("{v:.0} B/s"));
                        p.text(end+Vec2::new(0.0,23.0),egui::Align2::CENTER_CENTER,format!("运行 {n} · 失败 {err} · {rate_label}"),egui::FontId::proportional(11.0),color);
                        arrow(&p,hub+Vec2::new(43.0,-6.0),end+Vec2::new(-43.0,-6.0),blue,*n,animate,phase,0.0);
                        arrow(&p,end+Vec2::new(-43.0,6.0),hub+Vec2::new(43.0,6.0),green,*ret,animate,phase,channel_rate.unwrap_or(0.0));
                        if ui.interact(Rect::from_center_size(end,Vec2::new(90.0,35.0)),ui.id().with(("live_provider",name)),egui::Sense::click()).clicked() { self.provider=Some(name.clone()); }
                    }
                } else {
                    ui.label(format!("请求入口 → Harbor → 渠道 · {} 活跃", active.len()));
                    let compact_rate = |value: Option<f64>| {
                        if !fresh { "快照 · 速率已过期".to_owned() }
                        else if let Some(value) = value { format!("{value:.0} B/s") }
                        else { "速率暂不可测".to_owned() }
                    };
                    ui.horizontal_wrapped(|ui| {
                        ui.colored_label(green, "渠道 → Harbor · 上游返回");
                        ui.label(format!("{} 条 · {}", upstream, compact_rate(sample.map(|v| v.upstream_bps))));
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.colored_label(blue, "Harbor → 请求入口 · 下游入队");
                        ui.label(format!("{} 条 · {}", returning, compact_rate(sample.map(|v| v.downstream_bps))));
                    });
                }
                ui.horizontal_wrapped(|ui| { for (name,(n,_,err)) in &groups { if ui.selectable_label(self.provider.as_ref()==Some(name),format!("{name} · {n}运行 / {err}失败")).clicked() { self.provider=Some(name.clone()); } } });
            });
            if self.graph_only { return; }
            ui.add_space(8.0);
            let rows:Vec<_>=s.requests.iter().rev().filter(|r|self.provider.as_ref().is_none_or(|n|r.attempts.iter().any(|a| &a.provider==n))).collect();
            if self.selected.is_none() || !rows.iter().any(|r|self.selected.as_ref()==Some(&r.id)) { self.selected=rows.first().map(|r|r.id.clone()); }
            let list = |ui:&mut Ui, selected:&mut Option<String>| {
                ui.strong("并发与近期请求");
                ui.small(format!("{} 条保留记录",rows.len()));
                egui::ScrollArea::vertical().id_salt("live_requests").max_height(330.0).show(ui,|ui| {
                    for r in &rows {
                        let color=if r.status=="failed" {red} else if r.returning(since_snapshot_ms) {green} else if r.active() {orange} else {ui.visuals().text_color()};
                        let short=r.id.strip_prefix("flow-").unwrap_or(&r.id).chars().take(12).collect::<String>();
                        let label=format!("#{}  ·  {}  ·  {:.1}s",short,r.label(since_snapshot_ms),r.elapsed_ms as f64/1000.0);
                        let resp=ui.selectable_label(selected.as_ref()==Some(&r.id),egui::RichText::new(label).strong());
                        if resp.on_hover_text(&r.id).clicked() { *selected=Some(r.id.clone()); }
                        ui.colored_label(color,format!("{} · {} B / {} 块",r.attempts.last().map(|a|a.provider.as_str()).unwrap_or("未派发"),r.bytes,r.chunks));
                        ui.separator();
                    }
                });
            };
            let detail = |ui:&mut Ui, selected:&Option<String>| {
                ui.strong("单请求实际执行链");
                let Some(r)=selected.as_ref().and_then(|id|s.requests.iter().find(|r|&r.id==id)) else {ui.small("选择请求查看执行链");return;};
                ui.horizontal_wrapped(|ui| {ui.label(egui::RichText::new(r.label(since_snapshot_ms)).strong());ui.small(format!("{:.1}s · 上游 {} B / 下游 {} B",r.elapsed_ms as f64/1000.0,r.upstream_bytes,r.bytes));});
                show_useful_output(ui, r);
                ui.small(&r.id);
                let age_label = if fresh { "最近下游响应" } else { "快照内最近下游响应" };
                let age = event_age_at_display(r.last_response_ms, since_snapshot_ms);
                ui.small(format!("{age_label}：{}",age.map(|ms|format!("{:.1}s 前",ms as f64/1000.0)).unwrap_or_else(||"尚无记录".into())));
                for (i,a) in r.attempts.iter().enumerate() {
                    let current=i+1==r.attempts.len() && r.active();
                    let (color,status)=match a.status.as_str() {
                        "waiting"=>(orange,"等待上游"),"quality_buffer"=>(orange,"质量检查"),"upstream_ready"=>(green,"已响应"),"success"|"completed"=>(green,"完成"),"cancelled"=>(Color32::GRAY,"取消"),_=>(red,a.status.as_str())
                    };
                    if i>0 {ui.colored_label(color,"↓ 下一次实际尝试");}
                    egui::Frame::group(ui.style()).stroke(Stroke::new(1.2,color)).inner_margin(9.0).show(ui,|ui| {
                        ui.horizontal_wrapped(|ui| {ui.strong(format!("#{}  {}",a.index,a.provider));ui.colored_label(color,status);if current {ui.small("当前尝试");}});
                        ui.label(egui::RichText::new(&a.model).monospace());
                    });
                }
                ui.small("仅显示真实派发路径，未调用的配置候选暂不显示。");
            };
            if visible_width(ui)>=670.0 {
                ui.columns(2,|cols| {
                    egui::Frame::group(cols[0].style()).inner_margin(10.0).show(&mut cols[0],|ui|list(ui,&mut self.selected));
                    egui::Frame::group(cols[1].style()).inner_margin(10.0).show(&mut cols[1],|ui|detail(ui,&self.selected));
                });
            } else {
                egui::Frame::group(ui.style()).inner_margin(10.0).show(ui,|ui|list(ui,&mut self.selected));
                ui.add_space(8.0);
                egui::Frame::group(ui.style()).inner_margin(10.0).show(ui,|ui|detail(ui,&self.selected));
            }
        });
    }
}
fn node(p:&egui::Painter,c:Pos2,label:&str,color:Color32) {
    let rect=Rect::from_center_size(c,Vec2::new(84.0,30.0));
    p.rect_stroke(rect,4.0,Stroke::new(1.0,color.gamma_multiply(0.6)),egui::StrokeKind::Inside);
    p.text(c,egui::Align2::CENTER_CENTER,label,egui::FontId::proportional(11.0),color);
}
fn arrow(p:&egui::Painter,a:Pos2,b:Pos2,color:Color32,count:usize,animate:bool,phase:f32,rate:f64) {
    let delta=b-a;
    let len=delta.length();
    if len<4.0 {return;}
    let heat=((rate.max(0.0).ln_1p()/12.0) as f32).clamp(0.0,1.0);
    let strength=((count as f32).sqrt()/6.0).clamp(0.0,1.0).max(heat);
    let color=if count==0 {Color32::GRAY} else {color};
    let width=if count==0 {1.0} else {2.0+8.0*strength};
    let points:Vec<_>=(0..=24).map(|i| {
        let t=i as f32/24.0;
        // Smooth horizontal departure and arrival, without overlapping the return lane.
        Pos2::new(a.x+delta.x*t,a.y+delta.y*t*t*(3.0-2.0*t))
    }).collect();
    if count>0 {
        p.add(egui::Shape::line(points.clone(),Stroke::new(width+9.0,color.gamma_multiply(0.12+0.12*strength))));
        p.add(egui::Shape::line(points.clone(),Stroke::new(width+4.0,color.gamma_multiply(0.24))));
    }
    p.add(egui::Shape::line(points.clone(),Stroke::new(width,color)));
    let tangent=(points[24]-points[23]).normalized();
    let normal=Vec2::new(-tangent.y,tangent.x);
    p.add(egui::Shape::convex_polygon(vec![b,b-tangent*10.0+normal*5.0,b-tangent*10.0-normal*5.0],color,Stroke::NONE));
    if animate && count>0 {
        let speed=0.22+strength*0.65;
        let count=(3.0+strength*8.0) as usize;
        for i in 0..count {
            let t=(phase*speed+i as f32/count as f32).fract();
            let pos=Pos2::new(a.x+delta.x*t,a.y+delta.y*t*t*(3.0-2.0*t));
            p.circle_filled(pos,2.0+strength*1.8,Color32::WHITE.gamma_multiply(0.85));
        }
    }

}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn interval_rejects_restarts_and_counter_regressions() {
        let old = Counters { instance:"a".into(),sample_ms:1000,started:100,finished:80,failed:5,cancelled:1,upstream_bytes:1000,downstream_bytes:500 };
        let mut new=old.clone();
        new.sample_ms=3000; new.started+=4; new.finished+=3; new.failed+=1; new.upstream_bytes+=1000;
        let v=interval(&old,&new).unwrap();
        assert_eq!(v.started,4); assert_eq!(v.finished,3); assert_eq!(v.upstream_bps,500.0);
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
        let incoming = "渠道 → Harbor · 上游返回";
        let outgoing = "Harbor → 请求入口 · 下游入队";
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
        tx.send(Ok(snap(9))).unwrap();
        let frozen = paint(&ctx, &mut ui, pointer(pos, false));
        assert!(ui.paused, "release must activate the actual Pause checkbox");
        let mut strings = Vec::new();
        for clipped in &frozen.shapes { texts(&clipped.shape, &mut strings); }
        assert!(strings.iter().any(|x| x == "已暂停 · 显示最后快照"));
        assert_eq!(ui.snapshot.as_ref().unwrap().dropped, 7, "click must win over queued result");
        assert_eq!(ui.received, Some(received));
        assert!(ui.worker.is_none(), "the obsolete worker should be drained, not left pending");
        paint(&ctx, &mut ui, pointer(pos, true));
        paint(&ctx, &mut ui, pointer(pos, false));
        assert!(!ui.paused);
        let (tx, rx) = mpsc::channel();
        ui.worker = Some(rx);
        tx.send(Ok(snap(11))).unwrap();
        paint(&ctx, &mut ui, vec![]);
        assert_eq!(ui.snapshot.as_ref().unwrap().dropped, 11, "new work after resume should publish");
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
        tx.send(Ok(snap(9))).unwrap();
        ui.poll(&ctx, base);
        assert_eq!(ui.snapshot.as_ref().unwrap().dropped, 7);
        assert_eq!(ui.received, Some(now));
        assert!(ui.worker.is_none() && !ui.worker_invalidated);

        let (tx, rx) = mpsc::channel();
        ui.worker = Some(rx);
        ui.paused = true;
        tx.send(Err("stale error".into())).unwrap();
        ui.poll(&ctx, base);
        assert!(ui.error.is_none() && ui.worker.is_none());
        let (tx, rx) = mpsc::channel();
        ui.worker = Some(rx);
        ui.paused = false;
        tx.send(Ok(snap(11))).unwrap();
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
