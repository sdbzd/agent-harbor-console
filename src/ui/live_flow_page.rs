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
impl Request {
    fn active(&self) -> bool { matches!(self.status.as_str(), "waiting" | "responding") }
    fn returning(&self) -> bool { self.active() && self.last_response_ms.is_some_and(|ms| ms < 5000) }
    fn upstream_returning(&self) -> bool { self.active() && self.last_upstream_ms.is_some_and(|ms| ms < 5000) }
    fn label(&self) -> &str {
        match self.status.as_str() {
            "waiting" if self.upstream_returning() => "上游返回 / 等待下游",
            "waiting" if self.attempts.last().is_some_and(|a| a.status=="quality_buffer") => "上游质量检查",
            "waiting" if self.attempts.last().is_some_and(|a| a.status=="upstream_ready") => "上游已响应 / 等待转发",
            "waiting" => "等待响应",
            "responding" if self.returning() => "近期有响应",
            "responding" => "近期无新数据",
            "finished" => "已结束",
            "failed" => "失败",
            "cancelled" => "取消",
            _ => "未知",
        }
    }
}
#[derive(Deserialize)]
pub struct Snapshot {
    pub available: bool,
    #[serde(default)]
    pub dropped: u64,
    #[serde(default)]
    pub requests: Vec<Request>,
}
#[derive(Default)]
pub struct LiveUi {
    snapshot: Option<Snapshot>,
    worker: Option<mpsc::Receiver<Result<Snapshot, String>>>,
    started: Option<Instant>,
    received: Option<Instant>,
    base: String,
    error: Option<String>,
    selected: Option<String>,
    provider: Option<String>,
    paused: bool,
}
impl LiveUi {
    fn poll(&mut self, ctx: &egui::Context, base: &str) {
        if self.base != base {
            *self = Self::default();
            self.base = base.to_owned();
        }
        if let Some(rx) = &self.worker {
            match rx.try_recv() {
                Ok(Ok(s)) if s.available => { self.snapshot = Some(s); self.received = Some(Instant::now()); self.error = None; self.worker = None; }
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
        self.poll(ui.ctx(), base);
        ui.horizontal(|ui| {
            ui.heading("实时数据流");
            ui.checkbox(&mut self.paused, "暂停");
            if ui.button("全部渠道").clicked() { self.provider = None; }
        });
        let fresh = !self.paused && self.error.is_none() && self.received.is_some_and(|t| t.elapsed() < Duration::from_secs(5));
        if !fresh { ui.label("数据暂停、陈旧或尚未获取；停止动态箭头"); }
        if let Some(e) = &self.error { ui.label(e); }
        let Some(s) = &self.snapshot else { ui.label("等待支持 /admin/live-flow 的 Harbor 内核"); return; };
        let active: Vec<_> = s.requests.iter().filter(|r| r.active()).collect();
        let returning = active.iter().filter(|r| r.returning()).count();
        let upstream = active.iter().filter(|r| r.upstream_returning()).count();
        ui.label(format!("采集并发 {}  ·  上游近期返回 {}  ·  下游近期入队 {}  ·  无近期下游响应 {}  ·  丢弃事件 {}", active.len(), upstream, returning, active.len()-returning, s.dropped));
        ui.label("响应为网关转发的数据块，不代表客户端已消费；无新数据不等于超时。");
        let mut groups: BTreeMap<String,(usize,usize)> = BTreeMap::new();
        for r in &active {
            let name = r.attempts.last().map(|a| a.provider.as_str()).unwrap_or("未派发");
            let v = groups.entry(name.into()).or_default();
            v.0 += 1;
            v.1 += usize::from(r.upstream_returning());
        }
        let animate = fresh && !active.is_empty();
        if animate { ui.ctx().request_repaint_after(Duration::from_millis(50)); }
        let phase = ui.input(|i| i.time) as f32;
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.strong("全局双向拓扑");
            if groups.is_empty() { ui.label("暂无采集到的活跃请求"); }
            let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width().max(250.0), (groups.len().min(24).max(1) as f32)*46.0+18.0), egui::Sense::hover());
            let p = ui.painter_at(rect);
            let mid = rect.center().y;
            let x = rect.left();
            let w = rect.width();
            let entry = Pos2::new(x+w*0.12,mid);
            let hub = Pos2::new(x+w*0.42,mid);
            node(&p,entry,"请求入口",ui.visuals().text_color());
            node(&p,hub,"Harbor",ui.visuals().text_color());
            arrow(&p,entry+Vec2::new(43.0,-6.0),hub+Vec2::new(-43.0,-6.0),Color32::from_rgb(55,130,220),active.len(),animate,phase);
            arrow(&p,hub+Vec2::new(-43.0,6.0),entry+Vec2::new(43.0,6.0),Color32::from_rgb(20,160,95),returning,animate,phase);
            for (i,(name,(n,ret))) in groups.iter().take(24).enumerate() {
                let end = Pos2::new(x+w*0.81,rect.top()+30.0+i as f32*46.0);
                node(&p,end,&format!("{} {}/{}",name.chars().take(16).collect::<String>(),ret,n),ui.visuals().text_color());
                arrow(&p,hub+Vec2::new(43.0,-6.0),end+Vec2::new(-43.0,-6.0),Color32::from_rgb(55,130,220),*n,animate,phase);
                arrow(&p,end+Vec2::new(-43.0,6.0),hub+Vec2::new(43.0,6.0),Color32::from_rgb(20,160,95),*ret,animate,phase);
            }
            if groups.len()>24 { ui.label(format!("另有 {} 个渠道，见筛选列表",groups.len()-24)); }
            ui.horizontal_wrapped(|ui| { for name in groups.keys() { if ui.selectable_label(self.provider.as_ref()==Some(name),name).clicked() { self.provider=Some(name.clone()); } } });
            ui.separator();
            ui.strong("并发与近期结束请求");
            for r in s.requests.iter().rev().filter(|r| self.provider.as_ref().is_none_or(|n| r.attempts.iter().any(|a| &a.provider==n))) {
                let label = format!("{}  ·  {}  ·  {:.1}s  ·  {} 块 / {} B",r.id,r.label(),r.elapsed_ms as f64/1000.0,r.chunks,r.bytes);
                if ui.selectable_label(self.selected.as_ref()==Some(&r.id),label).clicked() { self.selected=Some(r.id.clone()); }
            }
            ui.separator();
            ui.strong("单请求实际执行链");
            if let Some(r) = self.selected.as_ref().and_then(|id| s.requests.iter().find(|r| &r.id==id)) {
                ui.label(format!("{} · {} · 最近响应距今 {}",r.id,r.label(),r.last_response_ms.map(|ms|format!("{:.1}s",ms as f64/1000.0)).unwrap_or_else(||"尚无记录".into())));
                ui.label(format!("上游转发层接收 {} B · 下游入队 {} B · 最近上游数据距今 {}",r.upstream_bytes,r.bytes,r.last_upstream_ms.map(|ms|format!("{:.1}s",ms as f64/1000.0)).unwrap_or_else(||"尚无记录".into())));
                for (i,a) in r.attempts.iter().enumerate() {
                    let current = i+1==r.attempts.len() && r.active();
                    let color = match a.status.as_str() { "waiting" | "quality_buffer" => Color32::from_rgb(210,140,35), "upstream_ready" | "success" | "completed" => Color32::from_rgb(20,160,95), _ => Color32::from_rgb(210,65,65) };
                    ui.colored_label(color,format!("{} #{}  {} / {}  ·  {}{}",if i==0 {"→"} else {"↓"},a.index,a.provider,a.model,a.status,if current {" · 当前尝试"} else {""}));
                }
                ui.label("仅展示已观测到的实际尝试；未调用的配置候选暂不显示。");
            } else { ui.label("选择请求查看执行链"); }
        });
    }
}
fn node(p:&egui::Painter,c:Pos2,label:&str,color:Color32) {
    let rect=Rect::from_center_size(c,Vec2::new(84.0,30.0));
    p.rect_stroke(rect,4.0,Stroke::new(1.0,color.gamma_multiply(0.6)),egui::StrokeKind::Inside);
    p.text(c,egui::Align2::CENTER_CENTER,label,egui::FontId::proportional(11.0),color);
}
fn arrow(p:&egui::Painter,a:Pos2,b:Pos2,color:Color32,count:usize,animate:bool,phase:f32) {
    let delta=b-a;
    let len=delta.length();
    if len<4.0 {return;}
    let d=delta/len;
    let color=if count==0 {Color32::GRAY} else {color};
    let stroke=Stroke::new((1.0+(count as f32).sqrt()).min(6.0),color);
    p.line_segment([a,b],stroke);
    let side=Vec2::new(-d.y,d.x);
    p.line_segment([b,b-d*7.0+side*4.0],stroke);
    p.line_segment([b,b-d*7.0-side*4.0],stroke);
    if animate && count>0 {
        let offset=(phase*42.0)%18.0;
        let mut at=offset;
        while at<len {p.circle_filled(a+d*at,2.5,color);at+=18.0;}
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stale_response_is_not_active_return() {
        let mut r=Request{id:"r".into(),elapsed_ms:8000,last_response_ms:None,last_upstream_ms:None,upstream_bytes:0,chunks:0,bytes:0,status:"waiting".into(),attempts:vec![]};
        assert!(!r.returning()); r.last_response_ms=Some(20); r.status="responding".into(); assert!(r.returning());
        r.last_response_ms=Some(6000); assert!(!r.returning()); r.status="finished".into(); r.last_response_ms=Some(0); assert!(!r.returning());
    }
}
