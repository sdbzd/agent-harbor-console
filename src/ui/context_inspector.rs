//! Context diagnostics are an explicit, read-only view, not session accounting.
use crate::gateway::{self, ContextInspectorData, ContextObservation, ContextRoleShape};
use super::trace_page::observation_skin as skin;
use crate::theme::{BLUE, GREEN, AMBER, GRAY, TEXT_MUTED};
use crate::widgets::fmt_num;
use crate::kernel::i18n;
use egui::{Align, Color32, Layout, Rect, RichText, Sense, Ui, Vec2};
use std::sync::mpsc;

#[derive(Default)]
pub struct ContextInspectorUi {
    worker: Option<mpsc::Receiver<(std::time::Instant, Result<ContextInspectorData,String>)>>,
    data: Option<ContextInspectorData>,
    selected: Option<String>,
    error: Option<String>,
    loaded: Option<std::time::Instant>,
}
fn tr(zh: &'static str, en: &'static str) -> &'static str { if i18n::is_zh() { zh } else { en } }

// A guide only: these are launch-time requirements, not verified live state.
fn opt_in_guidance(zh: bool) -> &'static str {
    if zh {
        "如需诊断，在 Core 下次正常启动前显式设置启动环境 HARBOR_CONTEXT_DIAGNOSTICS=1，并允许 harbor.context_shape / harbor.context_usage 的 INFO 日志（遵循现有日志过滤配置）。当前是否启用未知；本页不会更改设置或重启服务。排查结束后建议撤销启动变量，下次启动恢复默认。"
    } else {
        "For diagnostics, explicitly set HARBOR_CONTEXT_DIAGNOSTICS=1 before the next normal Core launch and allow INFO for harbor.context_shape / harbor.context_usage under the existing log filter. Current enablement is unknown; this page changes no settings and does not restart Core. Remove the launch opt-in for the next launch after diagnosis."
    }
}

impl ContextInspectorUi {
    pub fn reset(&mut self) { *self = Self::default(); }

    fn refresh(&mut self, base: &str, ctx: &egui::Context) {
        if self.worker.is_some() { return; }
        self.error = None;
        let (tx,rx)=mpsc::channel();
        let base=base.to_owned();
        let ctx=ctx.clone();
        match std::thread::Builder::new().name("context-inspector".into()).spawn(move || {
            let result=gateway::fetch_context_inspector(&base);
            let _=tx.send((std::time::Instant::now(), result));
            ctx.request_repaint();
        }) {
            Ok(_) => self.worker=Some(rx),
            Err(_) => self.error=Some("Context inspector worker unavailable".into()),
        }
    }

    fn poll(&mut self) {
        if let Some(rx)=&self.worker {
            match rx.try_recv() {
                Ok((completed, Ok(data))) => {
                    self.selected = self.selected.take().filter(|id| data.observations.iter().any(|o| &o.observation_id==id))
                        .or_else(|| data.observations.first().map(|o| o.observation_id.clone()));
                    self.data=Some(data); self.loaded=Some(completed); self.error=None; self.worker=None;
                }
                Ok((_, Err(e))) => { self.error=Some(e); self.worker=None; }
                Err(mpsc::TryRecvError::Disconnected) => { self.error=Some("Context inspector worker ended".into()); self.worker=None; }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
    }

    pub fn show(&mut self, ui: &mut Ui, base: &str) {
        self.poll();
        skin::card(ui, |ui| {
            // Guidance is legible at a normal reading measure, not a full-width banner.
            ui.set_max_width(ui.available_width().min(760.0));
            ui.horizontal_wrapped(|ui| {
                ui.strong(tr("上下文检查器", "Context inspector"));
                if ui.add_enabled(self.worker.is_none(), egui::Button::new(tr("读取最近诊断", "Read recent diagnostics"))).clicked() {
                    self.refresh(base,ui.ctx());
                }
                if self.worker.is_some() { ui.spinner(); }
            });
            skin::muted(ui,tr("仅自愿启用的 Core 诊断 · 请求级 · 不记录或显示正文",
                "Opt-in Core diagnostics only · request scope · no message content retained or shown"));
            skin::muted(ui,tr("默认关闭。仅记录较长请求；日志环形缓冲有限，未见诊断不代表零用量。",
                "Off by default. Only larger requests are sampled; the log ring is bounded. No diagnostics does not mean zero usage."));
            if self.data.as_ref().is_none_or(|d| d.observations.is_empty()) {
                skin::muted(ui,opt_in_guidance(i18n::is_zh()));
            }
            if let Some(at)=self.loaded {
                skin::muted(ui,&format!("{} {}s",tr("上次成功读取", "Last successful read"),std::time::Instant::now().checked_duration_since(at).unwrap_or_default().as_secs()));
            }
            if let Some(e)=&self.error {
                ui.colored_label(skin::color(ui,AMBER),format!("{}: {e}",tr("读取失败，保留上次样本", "Read failed; showing last sample")));
            }
        });
        let Some(data)=&self.data else { return; };
        if data.observations.is_empty() {
            skin::muted(ui,tr("暂无可关联上下文样本（未启用、低于阈值或已被日志环覆盖）。",
                "No joinable context samples (disabled, under threshold, or evicted from the log ring)."));
            return;
        }
        // Recent requests are a compact index; give the detail the larger
        // share on desktops. At narrower widths keep all detail in normal
        // vertical order without forcing graphs or long identifiers to clip.
        ui.add_space(8.0);
        let width=ui.available_width();
        if width>=1160.0 {
            let content=(width-ui.spacing().item_spacing.x).max(1.0);
            let left=content*0.35;
            let right=content-left;
            ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(Vec2::new(left,0.0),Layout::top_down(Align::Min),|ui| {
                    ui.set_width(left);
                    show_sample_list(ui,data,&mut self.selected);
                });
                ui.allocate_ui_with_layout(Vec2::new(right,0.0),Layout::top_down(Align::Min),|ui| {
                    ui.set_width(right);
                    show_selected(ui,data,self.selected.as_deref());
                });
            });
        } else {
            show_sample_list(ui,data,&mut self.selected);
            ui.add_space(8.0);
            show_selected(ui,data,self.selected.as_deref());
        }
    }
}

fn show_sample_list(ui:&mut Ui, data:&ContextInspectorData, selected:&mut Option<String>) {
    skin::card(ui,|ui| {
        ui.set_width(ui.available_width());
        ui.strong(tr("最近请求 · 不是会话增长", "Recent requests · not session growth"));
        skin::muted(ui,&format!("{} {} · {} {}{}", tr("样本", "Samples"),data.observations.len(),
            tr("未关联尝试", "Unmatched attempts"),data.unmatched_attempts,
            if data.capped { tr(" · 已达读取上限", " · read cap reached") } else { "" }));
        let max=data.observations.iter().map(|o|o.before.plain_utf8_bytes.max(o.after.plain_utf8_bytes)).max().unwrap_or(0).max(1);
        egui::ScrollArea::vertical().id_salt("context-sampled-requests").max_height(240.0).show(ui,|ui| {
            for o in &data.observations {
                ui.horizontal_wrapped(|ui| {
                    if ui.selectable_label(selected.as_deref()==Some(o.observation_id.as_str()),format!("{} · {}",o.time_utc, short_id(&o.observation_id))).clicked() {
                        *selected=Some(o.observation_id.clone());
                    }
                    ui.label(RichText::new(format!("{} → {} B",fmt_num(o.before.plain_utf8_bytes),fmt_num(o.after.plain_utf8_bytes))).monospace());
                });
                let width=ui.available_width().max(1.0);
                let (box_rect,_) = ui.allocate_exact_size(Vec2::new(width,8.0),Sense::hover());
                ui.painter().rect_filled(box_rect,2.0,skin::color(ui,TEXT_MUTED).gamma_multiply(0.2));
                ui.painter().rect_filled(Rect::from_min_size(box_rect.min,Vec2::new(width*o.before.plain_utf8_bytes as f32/max as f32,3.0)),1.0,skin::color(ui,BLUE));
                ui.painter().rect_filled(Rect::from_min_size(box_rect.min+Vec2::new(0.0,4.0),Vec2::new(width*o.after.plain_utf8_bytes as f32/max as f32,3.0)),1.0,skin::color(ui,GREEN));
            }
        });
        skin::muted(ui,tr("蓝：RTK 前 · 绿：RTK 后 · 单位 B（非 Token）","Blue: before RTK · Green: after RTK · bytes, not tokens"));
    });
}

fn show_selected(ui:&mut Ui, data:&ContextInspectorData, selected:Option<&str>) {
    if let Some(o)=data.observations.iter().find(|o|selected==Some(o.observation_id.as_str())) {
        show_observation(ui,o);
    }
}

// IDs are canonical ASCII; keep only a short display discriminator.
fn short_id(id: &str) -> &str { id.get(5..13).unwrap_or("—") }
fn role_labels() -> [&'static str;5] {
    [tr("系统 / 开发者","System / developer"),tr("用户","User"),tr("助手","Assistant"),
        tr("工具","Tool"),tr("其他角色","Other roles")]
}

// Recursive slice-and-dice treemap. Partition the longest axis; the area is
// proportional to the plain UTF-8 byte count, not tokenizer output.
fn tile(ui: &Ui, rect: Rect, rows: &[(u64,Color32)]) {
    if rows.is_empty() || rect.width() <= 2.0 || rect.height() <= 2.0 { return; }
    let sum=rows.iter().map(|r|r.0).sum::<u64>();
    if sum==0 {return;}
    if rows.len()==1 {
        ui.painter().rect_filled(rect.shrink(1.0),2.0,rows[0].1);
        return;
    }
    let first=rows[0].0 as f32/sum as f32;
    let (mut a,mut b)=(rect,rect);
    if rect.width()>=rect.height() { a.max.x=rect.min.x+rect.width()*first; b.min.x=a.max.x; }
    else { a.max.y=rect.min.y+rect.height()*first; b.min.y=a.max.y; }
    tile(ui,a,&rows[..1]); tile(ui,b,&rows[1..]);
}

fn composition(ui: &mut Ui, shape: &ContextRoleShape) {
    let colors=[BLUE,GREEN,AMBER,Color32::from_rgb(145,120,210),GRAY].map(|c| skin::color(ui,c));
    let mut rows:Vec<_>=shape.buckets().into_iter().zip(colors).filter(|(n,_)|*n>0).collect();
    rows.sort_by_key(|r|std::cmp::Reverse(r.0));
    if rows.is_empty() { skin::muted(ui,tr("已记录 0 B 纯字符串", "Recorded 0 B plain strings")); }
    else {
        let (rect,_)=ui.allocate_exact_size(Vec2::new(ui.available_width().max(1.0),100.0),Sense::hover());
        tile(ui,rect,&rows);
    }
    for ((label,n),color) in role_labels().into_iter().zip(shape.buckets()).zip(colors) {
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(color,"■");
            ui.label(label);
            ui.label(RichText::new(format!("{} B",fmt_num(n))).monospace());
            if shape.plain_utf8_bytes>0 { ui.small(format!("{:.1}%",n as f64/shape.plain_utf8_bytes as f64*100.0)); }
        });
    }
}

// The selected request already compares before/after roles above. Keep its
// four structure counters as two meaningful groups (messages vs tools) on
// sufficient width, and a plain ordered list on smaller surfaces.
fn structural_counts(ui: &mut Ui, o: &ContextObservation) {
    let count = |n: Option<u64>| n.map(fmt_num).unwrap_or_else(|| "—".into());
    let rows = [
        format!("{}: {} → {}", tr("消息数","Messages"), fmt_num(o.before.message_count), fmt_num(o.after.message_count)),
        format!("{}: {} → {}", tr("非字符串内容数","Non-string contents"), fmt_num(o.before.non_string_content), fmt_num(o.after.non_string_content)),
        format!("{}: {} → {}", tr("工具调用消息数","Tool-call messages"), fmt_num(o.before.tool_call_messages), fmt_num(o.after.tool_call_messages)),
        format!("{}: {} → {}", tr("声明工具数","Declared tools"), count(o.before.declared_tools), count(o.after.declared_tools)),
    ];
    if ui.available_width() >= 660.0 {
        ui.columns(2, |cols| {
            for (col, group) in cols.iter_mut().zip(rows.chunks_exact(2)) {
                for row in group { col.label(row.as_str()); }
            }
        });
    } else {
        for row in &rows { ui.label(row.as_str()); }
    }
}

fn show_observation(ui: &mut Ui, o: &ContextObservation) {
    skin::card(ui,|ui| {
        ui.set_width(ui.available_width());
        ui.strong(tr("选中请求 · 纯 UTF-8 字节构成", "Selected request · plain UTF-8 byte composition"));
        skin::muted(ui,&o.time_utc);
        ui.monospace(short_id(&o.observation_id));
        ui.horizontal_wrapped(|ui| {
            ui.label(format!("{} {} B",tr("RTK 前", "Before RTK"),fmt_num(o.before.plain_utf8_bytes)));
            ui.label(format!("{} {} B",tr("RTK 后", "After RTK"),fmt_num(o.after.plain_utf8_bytes)));
            ui.label(if o.rtk_enabled {tr("RTK 已启用", "RTK enabled")} else {tr("RTK 未启用", "RTK disabled")});
        });
        skin::muted(ui,tr("仅统计消息中的字符串；不含结构化内容、工具定义或完整模型 Token。",
            "Message strings only; excludes structured content, tool definitions and full model token counts."));
        if ui.available_width()>=580.0 {
            ui.columns(2,|cols| {
                cols[0].strong(tr("RTK 前", "Before RTK")); composition(&mut cols[0],&o.before);
                cols[1].strong(tr("RTK 后", "After RTK")); composition(&mut cols[1],&o.after);
            });
        } else {
            ui.strong(tr("RTK 前", "Before RTK")); composition(ui,&o.before);
            ui.strong(tr("RTK 后", "After RTK")); composition(ui,&o.after);
        }
        structural_counts(ui, o);
    });
    skin::card(ui,|ui| {
        ui.set_width(ui.available_width());
        ui.strong(tr("上游尝试 · 归一化缓存观测", "Upstream attempts · normalized cache observations"));
        skin::muted(ui,tr("归一化适配器口径未验证；不是账单、实际新输入、会话总量或下游完成证明。",
            "Normalized adapter semantics unverified; not billing, fresh input, session totals, or proof of downstream completion."));
        if o.attempts.is_empty() { skin::muted(ui,tr("无可关联缓存观测", "No joinable cache observations")); }
        for a in &o.attempts {
            ui.separator();
            ui.label(format!("{} #{}",tr("尝试","Attempt"),a.index));
            if let Some((p,c))=a.normalized_pair {
                let pct=if p==0 {"—".to_owned()}else{format!("{:.2}%",c as f64/p as f64*100.0)};
                ui.label(RichText::new(format!("{} {} · {} {} · {} {pct}",tr("归一化输入","Normalized prompt"),fmt_num(p.into()),
                    tr("归一化缓存","Normalized cached"),fmt_num(c.into()),tr("字段比值","Field ratio"))).monospace());
            } else {
                ui.colored_label(skin::color(ui,TEXT_MUTED),if a.verified_upstream_terminal {tr("字段未知","Fields unknown")} else {tr("结束未验证","Unverified upstream terminal")});
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    fn plain() -> ContextRoleShape {
        ContextRoleShape { message_count:128, plain_utf8_bytes:100, system_developer_bytes:10,
            user_bytes:20, assistant_bytes:30, tool_bytes:40, other_role_bytes:0,
            non_string_content:2, tool_call_messages:3, declared_tools:Some(5) }
    }
    #[test]
    fn queued_worker_receipt_keeps_actual_completion_age_and_error_keeps_last_data() {
        let mut state=ContextInspectorUi::default();
        let completed=std::time::Instant::now().checked_sub(std::time::Duration::from_secs(45)).unwrap();
        let (tx,rx)=mpsc::channel(); state.worker=Some(rx);
        tx.send((completed,Ok(ContextInspectorData::default()))).unwrap();
        state.poll();
        assert_eq!(state.loaded,Some(completed));
        assert!(state.data.is_some() && state.worker.is_none());
        assert!(state.loaded.unwrap().elapsed().as_secs()>=45);
        let (tx,rx)=mpsc::channel(); state.worker=Some(rx);
        tx.send((std::time::Instant::now(),Err("synthetic failure".into()))).unwrap();
        state.poll();
        assert_eq!(state.loaded,Some(completed));
        assert!(state.data.is_some() && state.worker.is_none() && state.error.is_some());
    }
    #[test]
    fn empty_context_inspector_explains_launch_opt_in_without_starting_worker() {
        for zh in [false,true] {
            let text=opt_in_guidance(zh);
            for fragment in ["HARBOR_CONTEXT_DIAGNOSTICS=1","harbor.context_shape","harbor.context_usage","INFO"] {
                assert!(text.contains(fragment));
            }
        }
        assert!(opt_in_guidance(true).contains("当前是否启用未知；本页不会更改设置或重启服务"));
        assert!(opt_in_guidance(false).contains("Current enablement is unknown; this page changes no settings and does not restart Core."));
        let mut state=ContextInspectorUi::default();
        let frame=egui::Context::default().run_ui(egui::RawInput {screen_rect:Some(Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(1200.0,900.0))),..Default::default()},|ui| state.show(ui,""));
        fn has(s:&egui::Shape,n:&str)->bool {match s {egui::Shape::Text(t)=>t.galley.text().contains(n),egui::Shape::Vec(xs)=>xs.iter().any(|x|has(x,n)),_=>false}}
        assert!(frame.shapes.iter().any(|s|has(&s.shape,"HARBOR_CONTEXT_DIAGNOSTICS=1")));
        assert!(state.worker.is_none() && state.data.is_none());
    }
    #[test]
    fn sampled_request_index_is_compact_with_responsive_detail_in_both_themes() {
        use crate::dashboard_page::compact_layout_test_support as layout;
        let id="flow-01234567-89ab-cdef-0123-456789abcdef".to_owned();
        let before=ContextRoleShape {plain_utf8_bytes:1_024_000,system_developer_bytes:102_400,
            user_bytes:204_800,assistant_bytes:307_200,tool_bytes:409_600,other_role_bytes:0,..plain()};
        let after=ContextRoleShape {plain_utf8_bytes:819_200,system_developer_bytes:102_400,
            user_bytes:204_800,assistant_bytes:307_200,tool_bytes:204_800,other_role_bytes:0,..plain()};
        for dark in [false,true] {
            for (width,paired) in [(1600.0,true),(1280.0,true),(900.0,false)] {
                let mut state=ContextInspectorUi::default();
                state.selected=Some(id.clone());
                state.data=Some(ContextInspectorData { observations:vec![ContextObservation { observation_id:id.clone(),
                    time_utc:"2026-12-24 01:00:00 UTC".into(),before:before.clone(),after:after.clone(),rtk_enabled:true,
                    attempts:vec![gateway::ContextAttempt {index:1,normalized_pair:Some((303_000,80_000)),verified_upstream_terminal:true}] }],
                    unmatched_attempts:0,capped:false });
                let ctx=egui::Context::default();
                crate::theme::apply_light(&ctx);
                crate::theme::set_graphite(&ctx,dark);
                let frame=ctx.run_ui(egui::RawInput {screen_rect:Some(Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(width,1200.0))),..Default::default()},|ui| {
                    crate::theme::graphite::scope(ui,|ui|state.show(ui,""));
                });
                let list=layout::card(&frame.shapes,tr("最近请求 · 不是会话增长","Recent requests · not session growth"),dark);
                let detail=layout::card(&frame.shapes,tr("选中请求 · 纯 UTF-8 字节构成","Selected request · plain UTF-8 byte composition"),dark);
                layout::no_overlap(list,detail,paired);
                layout::text_in(&frame.shapes,"1,024,000 → 819,200 B",Some(list));
                layout::text_in(&frame.shapes,&format!("{} 1,024,000 B",tr("RTK 前","Before RTK")),Some(detail));
                assert_eq!(state.selected.as_deref(),Some(id.as_str()));
                assert!(state.worker.is_none());
            }
        }
    }

    #[test]
    fn context_structure_counts_pair_by_meaning_and_preserve_unknown_distinct_from_zero() {
        use crate::dashboard_page::compact_layout_test_support as layout;
        let id = "flow-01234567-89ab-cdef-0123-456789abcdef".to_owned();
        let before = ContextRoleShape { declared_tools: None, ..plain() };
        let after = ContextRoleShape { declared_tools: Some(0), ..plain() };
        for dark in [false, true] {
            for (width, paired) in [(1600.0, true), (900.0, true), (500.0, false)] {
                let mut state = ContextInspectorUi::default();
                state.selected = Some(id.clone());
                state.data = Some(ContextInspectorData {
                    observations: vec![ContextObservation {
                        observation_id: id.clone(), time_utc: "2026-12-24 01:00:00 UTC".into(),
                        before: before.clone(), after: after.clone(), rtk_enabled: true, attempts: Vec::new(),
                    }],
                    unmatched_attempts: 0, capped: false,
                });
                let ctx = egui::Context::default();
                crate::theme::apply_light(&ctx);
                crate::theme::set_graphite(&ctx, dark);
                let frame = ctx.run_ui(egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(width, 1500.0))),
                    ..Default::default()
                }, |ui| {
                    crate::theme::graphite::scope(ui, |ui| state.show(ui, ""));
                });
                let card = layout::card(&frame.shapes, tr("选中请求 · 纯 UTF-8 字节构成", "Selected request · plain UTF-8 byte composition"), dark);
                let messages = layout::text_in(&frame.shapes, &format!("{}: 128 → 128", tr("消息数", "Messages")), Some(card));
                let contents = layout::text_in(&frame.shapes, &format!("{}: 2 → 2", tr("非字符串内容数", "Non-string contents")), Some(card));
                let calls = layout::text_in(&frame.shapes, &format!("{}: 3 → 3", tr("工具调用消息数", "Tool-call messages")), Some(card));
                let tools = layout::text_in(&frame.shapes, &format!("{}: — → 0", tr("声明工具数", "Declared tools")), Some(card));
                assert!(messages.bottom() <= contents.top()+1.0 && calls.bottom() <= tools.top()+1.0);
                if paired {
                    assert!(messages.right() <= calls.left()+1.0 && contents.right() <= tools.left()+1.0);
                    assert!((messages.top()-calls.top()).abs()<8.0 && (contents.top()-tools.top()).abs()<8.0);
                } else {
                    assert!(contents.bottom() <= calls.top()+1.0);
                }
                assert_eq!(state.selected.as_deref(), Some(id.as_str()));
                assert!(state.worker.is_none()); // render only, no network
            }
        }
    }

    #[test]
    fn render_typed_samples_and_reset_discard_old_worker() {
        let id="flow-01234567-89ab-cdef-0123-456789abcdef".to_owned();
        let mut state=ContextInspectorUi::default();
        state.selected=Some(id.clone());
        state.data=Some(ContextInspectorData { observations:vec![ContextObservation { observation_id:id.clone(),
            time_utc:"2026-12-24 01:00:00 UTC".into(), before:plain(), after:plain(), rtk_enabled:true,
            attempts:vec![gateway::ContextAttempt { index:1, normalized_pair:Some((100,80)), verified_upstream_terminal:true }] }],
            unmatched_attempts:0, capped:false });
        let frame=egui::Context::default().run_ui(egui::RawInput {screen_rect:Some(Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(1200.0,900.0))),..Default::default()},|ui| state.show(ui,""));
        fn has(s:&egui::Shape,n:&str)->bool {match s {egui::Shape::Text(t)=>t.galley.text().contains(n),egui::Shape::Vec(xs)=>xs.iter().any(|x|has(x,n)),_=>false}}
        assert!(frame.shapes.iter().any(|s|has(&s.shape,"100 B")));
        assert!(state.worker.is_none()); // rendering alone must not start HTTP
        let (tx,rx)=mpsc::channel(); state.worker=Some(rx);
        state.reset();
        assert!(state.data.is_none() && state.selected.is_none());
        assert!(tx.send((std::time::Instant::now(), Ok(ContextInspectorData::default()))).is_err());
    }
}

#[cfg(all(windows, feature = "fixture-frame-export"))]
pub(crate) fn fixture_context_page(ui: &mut Ui) {
    // Fixed, content-free DTO only. The state has no refresh worker.
    let before = ContextRoleShape { message_count:128, plain_utf8_bytes:100_000,
        system_developer_bytes:10_000,user_bytes:20_000,assistant_bytes:30_000,
        tool_bytes:40_000,other_role_bytes:0,non_string_content:2,
        tool_call_messages:3,declared_tools:None };
    let after = ContextRoleShape { tool_bytes:5_000,plain_utf8_bytes:65_000,
        declared_tools:Some(0),..before.clone() };
    let id = "flow-01234567-89ab-cdef-0123-456789abcdef".to_owned();
    let mut state=ContextInspectorUi {
        data:Some(ContextInspectorData {
            observations:vec![ContextObservation {observation_id:id.clone(),
                time_utc:"2026-12-24T00:00:00Z".into(),before,after,
                rtk_enabled:true,attempts:vec![gateway::ContextAttempt {
                    index:1,normalized_pair:Some((100_000,80_000)),verified_upstream_terminal:true
                }]}],unmatched_attempts:1,capped:false
        }),
        selected:Some(id),..Default::default()
    };
    state.show(ui, "fixture-only");
}
