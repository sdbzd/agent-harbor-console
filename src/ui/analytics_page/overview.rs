//! Compact analytics overview. Period accounting is independent of Dashboard and
//! runtime diagnostic numbers deliberately keep their own scope labels.
use super::*;
use crate::gateway::{CircuitView, Fetcher, ModelUsageDay};
use crate::ui::live_flow_page::LivePreview;
use chrono::{Days, NaiveDate};
use egui::{Color32, Pos2, Rect, Sense, Vec2};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

const NA: &str = "—";
fn tr(zh: &'static str, en: &'static str) -> &'static str { if i18n::is_zh() { zh } else { en } }
fn count(n: Option<u64>) -> String { n.map(fmt_num).unwrap_or_else(|| NA.into()) }
fn compact(n: u64) -> String {
    for (div, suffix) in [(1_000_000_000_000u64,"T"),(1_000_000_000,"B"),(1_000_000,"M"),(1_000,"K")] {
        if n >= div { return format!("{:.1}{suffix}",n as f64/div as f64); }
    }
    n.to_string()
}
fn small_count(n: Option<u64>) -> String { n.map(compact).unwrap_or_else(|| NA.into()) }
fn duration_ms(ms:u64)->String {
    if ms<1000 {format!("{ms} ms")}else{format!("{:.1} s",ms as f64/1000.0)}
}

#[derive(Clone, Default)]
struct Day {
    requests: u64, success: u64, errors: u64,
    input: Option<u64>, output: Option<u64>, reported: Option<u64>, estimated: Option<u64>,
}
impl Day { fn tokens(&self)->Option<u64> { self.input?.checked_add(self.output?) } }
#[derive(Default)]
struct Period {
    days: BTreeMap<NaiveDate,Day>,
    models: Option<Vec<ModelUsageDay>>,
}
impl Period {
    fn buckets(&self, n: usize) -> Vec<(NaiveDate, Option<&Day>)> {
        let Some((&end,_))=self.days.last_key_value() else {return Vec::new()};
        (0..n).rev().filter_map(|i|end.checked_sub_days(Days::new(i as u64)))
            .map(|d|(d,self.days.get(&d))).collect()
    }
    fn total(&self, n:usize, get:impl Fn(&Day)->Option<u64>)->Option<u64> {
        let rows=self.buckets(n);
        if rows.len()!=n {return None}
        rows.iter().try_fold(0u64,|sum,(_,day)|sum.checked_add(get((*day)?)?))
    }
    fn active(&self,n:usize)->Option<(u64,usize)> {
        let rows=self.buckets(n);
        if rows.is_empty(){return None}
        Some((rows.iter().filter(|(_,d)| d.is_some_and(|d|d.requests>0)).count() as u64,
            rows.iter().filter(|(_,d)|d.is_some()).count()))
    }
}
fn number(v:&Value,name:&str)->Result<u64,String> { v[name].as_u64().ok_or_else(||format!("Invalid daily usage {name}")) }
fn pair(v:&Value,a:&str,b:&str)->Option<u64>{v[a].as_u64()?.checked_add(v[b].as_u64()?)}
fn parse(v:&Value,n:usize)->Result<Period,String>{
    if v["date_basis"].as_str()!=Some("gateway_local") || v["window_days"].as_u64()!=Some(n as u64){return Err("Unknown gateway-local period".into())}
    let raw=v["days"].as_array().ok_or("Missing daily buckets")?;
    if raw.len()>n{return Err("Unexpected daily bucket count".into())}
    let mut days=BTreeMap::new();
    for row in raw {
        let key=row["date"].as_str().ok_or("Missing date")?;
        let date=NaiveDate::parse_from_str(key,"%Y-%m-%d").map_err(|_|"Invalid date")?;
        if date.format("%Y-%m-%d").to_string()!=key{return Err("Noncanonical date".into())}
        let (requests,success,errors)=(number(row,"total_requests")?,number(row,"total_success")?,number(row,"total_errors")?);
        if success>requests || errors>requests{return Err("Inconsistent daily requests".into())}
        let d=Day{requests,success,errors,input:row["total_prompt_tokens"].as_u64(),output:row["total_completion_tokens"].as_u64(),
            reported:pair(row,"reported_prompt_tokens","reported_completion_tokens"),estimated:pair(row,"estimated_prompt_tokens","estimated_completion_tokens")};
        let mut d=d;
        if let Some(total)=d.tokens(){if d.reported.zip(d.estimated).is_some_and(|(r,e)|r.checked_add(e).is_none_or(|n|n>total)){d.reported=None;d.estimated=None;}
        else if d.reported.zip(d.estimated).is_some_and(|(r,e)|r.checked_add(e)!=Some(total)){
            // Unattributed legacy token residual: never label zero estimate as complete.
            if d.reported==Some(0)&&total>0{d.reported=None;}
            if d.estimated==Some(0)&&total>0{d.estimated=None;}
        }}
        if days.insert(date,d).is_some(){return Err("Duplicate date".into())}
    }
    if let (Some((&first,_)),Some((&last,_)))=(days.first_key_value(),days.last_key_value()) {
        if (last-first).num_days()>=n as i64{return Err("Daily dates outside period".into())}
    }
    let models=v.get("models").and_then(|raw|serde_json::from_value::<Vec<ModelUsageDay>>(raw.clone()).ok()).and_then(|rows|{
        let mut seen=BTreeSet::new();
        let mut per_day=BTreeMap::<NaiveDate,(u64,u64,u64)>::new();
        for m in &rows {
            let d=NaiveDate::parse_from_str(&m.date,"%Y-%m-%d").ok()?;
            if m.provider.trim().is_empty() || m.model_id.trim().is_empty() || !days.contains_key(&d)
                || !seen.insert((m.date.clone(),m.provider.clone(),m.model_id.clone())){return None}
            let total=per_day.entry(d).or_default();
            *total=(total.0.checked_add(m.total_requests)?,total.1.checked_add(m.total_prompt_tokens)?,total.2.checked_add(m.total_completion_tokens)?);
        }
        // Core returns daily and model rows from one ledger read. Missing or
        // mismatching rows cannot be ranked as a complete period.
        for (date,day) in &days {
            let (requests,input,output)=per_day.get(date).copied().unwrap_or_default();
            if requests!=day.requests || day.input!=Some(input) || day.output!=Some(output){return None}
        }
        Some(rows)
    });
    Ok(Period{days,models})
}
fn fetch7(base:&str)->Result<Period,String>{parse(&crate::gateway::get_json(base,"/admin/metadata/usage/daily?days=7&by_model=true")?,7)}
fn fetch30(base:&str)->Result<Period,String>{parse(&crate::gateway::get_json(base,"/admin/metadata/usage/daily?days=30&by_model=true")?,30)}
#[derive(Default)]
struct RtkEvidence { attempted:Option<u64>, replaced:Option<u64>, unchanged:Option<u64>, saved:Option<u64>, keys:Option<Vec<RuntimeKey>> }
#[derive(Default)]
struct RuntimeKey { name:String, rpd:Option<u64>, tpd:Option<u64>, cooldown:Option<Option<u64>>, probe:Option<Option<u64>> }
fn optional_time(v:&Value,field:&str)->Option<Option<u64>>{
    let value=v.get(field)?;if value.is_null(){Some(None)}else{value.as_u64().map(Some)}
}
fn parse_resources(v:&Value)->RtkEvidence{
    let t=&v["rtk_totals"];
    let mut r=RtkEvidence{attempted:t["attempted"].as_u64(),replaced:t["replaced"].as_u64(),unchanged:t["unchanged_or_failed"].as_u64(),saved:t["saved_chars"].as_u64(),keys:None};
    if let (Some(a),Some(b),Some(c))=(r.attempted,r.replaced,r.unchanged){if b>a || a-b!=c{r.attempted=None;r.replaced=None;r.unchanged=None;}}
    if let (Some(before),Some(after),Some(saved))=(t["before_chars"].as_u64(),t["after_chars"].as_u64(),r.saved){if before.saturating_sub(after)!=saved{r.saved=None;}}
    r.keys=v["providers"].as_object().and_then(|providers|{
        let mut seen=BTreeSet::new();let mut keys=Vec::new();
        for (provider,rows) in providers{if provider.trim().is_empty(){return None}
            for key in rows.as_array()?{
                let id=key["key_id"].as_str().filter(|id|!id.trim().is_empty())?;
                if !seen.insert((provider.clone(),id.to_owned())){return None}
                // Unlike /admin/status raw counters, /admin/keys rate_limits.*.used
                // already accounts for the provider-specific daily reset window.
                keys.push(RuntimeKey{name:format!("{provider} · {}",super::super::keys_page::key_mask_for_display(key["key"].as_str().unwrap_or(""))),
                    rpd:key["rate_limits"]["rpd"]["used"].as_u64(),tpd:key["rate_limits"]["tpd"]["used"].as_u64(),
                    cooldown:optional_time(key,"cooldown_until"),probe:optional_time(key,"next_probe_at")});
            }
        }
        Some(keys)
    });
    r
}
fn fetch_rtk(base:&str)->Result<RtkEvidence,String>{Ok(parse_resources(&crate::gateway::get_json(base,"/admin/keys")?))}

pub(super) struct OverviewUi { seven:Fetcher<Period>, month:Fetcher<Period>, rtk:Fetcher<RtkEvidence>, short:bool, requests:bool }
impl Default for OverviewUi {fn default()->Self{Self{seven:Fetcher::default(),month:Fetcher::default(),rtk:Fetcher::default(),short:false,requests:false}}}
impl OverviewUi {
    pub(super) fn poll(&mut self){self.seven.poll();self.month.poll();self.rtk.poll();}
    pub(super) fn reset(&mut self){self.seven.clear();self.month.clear();self.rtk.clear();}
    pub(super) fn retry(&mut self){self.seven.retry_now();self.month.retry_now();self.rtk.retry_now();}
    pub(super) fn ensure(&mut self,base:&str){if self.short{self.seven.ensure(base,fetch7);} self.month.ensure(base,fetch30);self.rtk.ensure(base,fetch_rtk);}
    pub(super) fn force(&mut self,base:&str){if self.short{self.seven.force(base,fetch7);} self.month.force(base,fetch30);self.rtk.force(base,fetch_rtk);}
    fn n(&self)->usize{if self.short{7}else{30}}
    fn current(&self)->&Fetcher<Period>{if self.short{&self.seven}else{&self.month}}
}

#[derive(Default)]
struct Rank { name:String, value:u64 }
fn ranks(p:Option<&Period>,request:bool,provider:bool)->Option<Vec<Rank>>{
    let p=p?;
    let mut grouped=BTreeMap::<(String,String),u64>::new();
    for m in p.models.as_ref()? {
        let id=(m.provider.clone(),if provider{String::new()}else{m.model_id.clone()});
        let value=if request{m.total_requests}else{m.total_prompt_tokens.checked_add(m.total_completion_tokens)?};
        let sum=grouped.entry(id).or_default();*sum=sum.checked_add(value)?;
    }
    let mut rows:Vec<_>=grouped.into_iter().map(|((p,m),value)|Rank{name:if provider{p}else{format!("{m} · {p}")},value}).collect();
    rows.sort_by(|a,b|b.value.cmp(&a.value).then(a.name.cmp(&b.name)));Some(rows)
}
fn key_ranks(keys:Option<&[RuntimeKey]>,requests:bool)->Option<Vec<Rank>>{
    let keys=keys?;
    let mut out=Vec::new();
    for k in keys{let value=if requests{k.rpd}else{k.tpd};
        if let Some(value)=value{out.push(Rank{name:k.name.clone(),value});}
    }
    if out.is_empty()&&!keys.is_empty(){return None}
    out.sort_by(|a,b|b.value.cmp(&a.value).then(a.name.cmp(&b.name)));Some(out)
}
fn cooldown(keys:Option<&[RuntimeKey]>,now:u64)->(String,Option<u64>){
    let Some(keys)=keys else{return (NA.into(),None)};
    let (mut found,mut complete,mut next)=(0u64,true,None);
    for k in keys {
        if k.cooldown.is_none(){complete=false;}
        if k.cooldown.flatten().is_some_and(|t|t>now){found+=1;}
        if let Some(t)=k.probe.flatten().filter(|t|*t>now){next=Some(next.map_or(t,|x:u64|x.min(t)));}
    }
    (if complete {fmt_num(found)}else if found>0{format!("{found}+")}else{NA.into()},next)
}

// Fixed slots make the overview genuinely one surface. The only scrolling
// bodies are rank lists and lower diagnostics, never composition or trends.
const GAP:f32=4.0;
fn text_slot(ui:&mut Ui,rect:Rect,txt:&str,size:f32,color:Color32,right:bool,mono:bool){
    let color=skin::color(ui,color);
    let font=if mono{egui::FontId::monospace(size)}else{egui::FontId::proportional(size)};
    let painter=ui.painter_at(rect);
    let mut displayed=txt.to_owned();
    if painter.layout_no_wrap(displayed.clone(),font.clone(),color).size().x>rect.width(){
        let chars:Vec<_>=txt.chars().collect();
        let mut low=0;let mut high=chars.len();
        while low<high{let mid=(low+high+1)/2;let t=format!("{}…",chars[..mid].iter().collect::<String>());
            if painter.layout_no_wrap(t,font.clone(),color).size().x<=rect.width(){low=mid;}else{high=mid-1;}}
        displayed=format!("{}…",chars[..low].iter().collect::<String>());
    }
    painter.text(if right{rect.right_center()}else{rect.left_center()},if right{egui::Align2::RIGHT_CENTER}else{egui::Align2::LEFT_CENTER},displayed,font,color);
}
fn panel(ui:&mut Ui,rect:Rect,title:&str,scope:Option<&str>)->Rect{
    let p=ui.painter_at(rect);
    p.rect_filled(rect,10.0,skin::color(ui,CARD));p.rect_stroke(rect,10.0,egui::Stroke::new(1.0,skin::color(ui,BORDER)),egui::StrokeKind::Inside);
    let inner=rect.shrink(5.0);
    let title_rect=Rect::from_min_size(inner.min,Vec2::new(inner.width(),16.0));
    text_slot(ui,title_rect,title,13.0,TEXT,false,false);
    let mut top=title_rect.bottom()+1.0;
    if let Some(scope)=scope{
        let r=Rect::from_min_size(Pos2::new(inner.left(),top),Vec2::new(inner.width(),12.0));
        text_slot(ui,r,scope,9.5,TEXT_MUTED,false,false);ui.interact(r,ui.id().with(("scope",title)),Sense::hover()).on_hover_text(scope);top=r.bottom()+1.0;
    }
    Rect::from_min_max(Pos2::new(inner.left(),top),Pos2::new(inner.right().max(inner.left()),inner.bottom().max(top)))
}
fn split(rect:Rect,weights:&[f32])->Vec<Rect>{
    let width=(rect.width()-GAP*(weights.len().saturating_sub(1)as f32)).max(0.0);let mut left=rect.left();
    weights.iter().map(|&part|{let r=Rect::from_min_size(Pos2::new(left,rect.top()),Vec2::new(width*part,rect.height()));left=r.right()+GAP;r}).collect()
}
fn line_slot(ui:&mut Ui,r:Rect,name:&str,value:&str){
    let x=r.left()+r.width()*0.57;
    text_slot(ui,Rect::from_min_max(r.min,Pos2::new(x-1.0,r.bottom())),name,10.5,TEXT_MUTED,false,false);
    text_slot(ui,Rect::from_min_max(Pos2::new(x,r.top()),r.max),value,10.5,TEXT,true,true);
    ui.interact(r,ui.id().with(("value",name,r.left().to_bits(),r.top().to_bits())),Sense::hover()).on_hover_text(format!("{name}: {value}"));
}
fn scroll_body(ui:&mut Ui,rect:Rect,id:&str,row_height:f32,render:impl FnOnce(&mut Ui)){
    // Resting fixed-row viewports show integral rows only. Keep the
    // sub-row remainder as card padding, not a clipped next line.
    let full_rows=(rect.height()/row_height).floor().max(0.0);
    let rect=Rect::from_min_size(rect.min,Vec2::new(rect.width(),full_rows*row_height));
    let mut child=ui.new_child(egui::UiBuilder::new().id_salt(id).max_rect(rect).layout(Layout::top_down(Align::Min)));
    child.set_clip_rect(ui.clip_rect().intersect(rect));child.spacing_mut().item_spacing.y=0.0;
    // Rank and diagnostic numbers are right-aligned. A floating thumb can
    // cover their last digit; use an allocated scrollbar lane instead.
    child.style_mut().spacing.scroll=crate::theme::readable_solid_scroll();
    // egui defaults to 64px minimum scrolled height. The 900px
    // diagnostic bodies are smaller than that after their headers; its
    // internal scroll range otherwise extends past our clip, making the
    // tail permanently inaccessible even at the end of the scrollbar.
    egui::ScrollArea::vertical().id_salt(id).max_height(rect.height()).min_scrolled_height(0.0).auto_shrink([false,false]).show(&mut child,render);
}
const DIAGNOSTIC_ROW_HEIGHT:f32=15.0;
fn kvline(ui:&mut Ui,title:&str,value:String){let (r,_)=ui.allocate_exact_size(Vec2::new(ui.available_width(),DIAGNOSTIC_ROW_HEIGHT),Sense::hover());line_slot(ui,r,title,&value);}
fn chart(ui:&mut Ui,r:Rect,p:Option<&Period>,n:usize){
    let rows=p.map(|p|p.buckets(n)).unwrap_or_default();
    if rows.is_empty(){text_slot(ui,r,tr("尚无趋势数据","No trend data yet"),12.0,TEXT_MUTED,false,false);return}
    // Two genuinely independent axes. Missing buckets leave gaps (no zero bar).
    for (i,(name,tokens,color)) in [(tr("Token · 独立轴","Token · own axis"),true,BLUE),(tr("请求 · 独立轴","Requests · own axis"),false,GREEN)].into_iter().enumerate(){
        let get=|d:Option<&Day>|d.and_then(|d|if tokens{d.tokens()}else{Some(d.requests)});
        let peak=rows.iter().filter_map(|(_,d)|get(*d)).max();
        let half=(r.height()-2.0)*0.5;let y=r.top()+i as f32*(half+2.0);
        let title=Rect::from_min_size(Pos2::new(r.left(),y),Vec2::new(r.width(),14.0));
        line_slot(ui,title,name,&small_count(peak));
        let plot=Rect::from_min_max(Pos2::new(r.left(),title.bottom()),Pos2::new(r.right(),y+half));
        let step=plot.width()/rows.len()as f32;let max=peak.unwrap_or(1).max(1);
        let paint=ui.painter_at(plot);
        for (j,(date,d)) in rows.iter().enumerate(){let slot=Rect::from_min_size(Pos2::new(plot.left()+j as f32*step,plot.top()),Vec2::new(step,plot.height()));
            if let Some(v)=get(*d){let height=(plot.height()*(v as f64/max as f64)as f32).max(1.0);paint.rect_filled(Rect::from_min_size(Pos2::new(slot.left()+1.0,plot.bottom()-height),Vec2::new((step-2.0).max(1.0),height)),1.0,skin::color(ui,color));}
            ui.interact(slot,ui.id().with(("bucket",tokens,j)),Sense::hover()).on_hover_text(format!("{date} · {}",count(get(*d))));
        }
    }
}
fn rank_panel(ui:&mut Ui,rect:Rect,id:&str,title:&str,scope:&str,row_height:f32,rows:Option<Vec<Rank>>){
    let body=panel(ui,rect,title,Some(scope));
    scroll_body(ui,body,id,row_height,|ui|match rows{
        None=>{muted(ui,tr("未报告 / 未读取","Unreported / unread"));},Some(rows) if rows.is_empty()=>{muted(ui,tr("已返回空列表","Returned empty list"));},Some(rows)=>{
            let peak=rows.first().map(|r|r.value).unwrap_or(0).max(1);
            for (i,row) in rows.iter().enumerate(){let (mut r,_)=ui.allocate_exact_size(Vec2::new(ui.available_width(),row_height),Sense::hover());
                r.max.x=(r.max.x-4.0).max(r.min.x);
                // Measured paint slots and a distinct numeric lane; no long model name can consume it.
                let name=Rect::from_min_size(r.min,Vec2::new(r.width()*0.59,r.height()));let value=Rect::from_min_max(Pos2::new(r.left()+r.width()*0.79,r.top()),r.max);
                let track=Rect::from_center_size(Pos2::new(r.left()+r.width()*0.69,r.center().y),Vec2::new(r.width()*0.16,4.0));
                ui.painter_at(r).rect_filled(track,2.0,skin::color(ui,BORDER));
                if row.value>0{ui.painter_at(r).rect_filled(Rect::from_min_size(track.min,Vec2::new(track.width()*(row.value as f64/peak as f64)as f32,track.height())),2.0,skin::color(ui,BLUE));}
                let full=format!("{} {}",i+1,row.name);
                text_slot(ui,name,&full,11.0,TEXT,false,false);text_slot(ui,value,&compact(row.value),11.0,TEXT,true,true);
                ui.interact(r,ui.id().with(("rank",i)),Sense::hover()).on_hover_text(format!("{full}: {}",fmt_num(row.value)));
            }
        }
    });
}
fn csv(p:&Period,n:usize)->String{
    let mut out="date,requests,success,errors,input_tokens,output_tokens\r\n".to_owned();
    let field=|x:Option<u64>|x.map(|x|x.to_string()).unwrap_or_default();
    for (date,row) in p.buckets(n){if let Some(d)=row{out.push_str(&format!("{date},{},{},{},{},{}\r\n",d.requests,d.success,d.errors,field(d.input),field(d.output)));}else{out.push_str(&format!("{date},,,,,\r\n"));}}
    out
}

pub(super) fn toolbar(ui:&mut Ui,state:&mut AnalyticsUi,loading:bool)->bool {
    let mut refresh=false;
    ui.horizontal(|ui|{
        ui.label(RichText::new(tr("分析","Analytics")).strong().size(17.0));
        ui.selectable_value(&mut state.overview.short,false,tr("30天","30d"));
        ui.selectable_value(&mut state.overview.short,true,tr("7天","7d"));
        ui.selectable_value(&mut state.overview.requests,false,"Token");
        ui.selectable_value(&mut state.overview.requests,true,tr("请求","Req"));
        if ui.add_enabled(state.overview.current().value.is_some(),egui::Button::new("CSV")).on_hover_text(tr("复制每日 CSV（缺测留空）","Copy daily CSV (missing fields blank)")).clicked(){
            if let Some(p)=state.overview.current().value.as_ref(){ui.ctx().copy_text(csv(p,state.overview.n()));}
        }
        ui.menu_button(tr("明细","Details"),|ui|{
            for (tab,name) in [(0,tr("用量 / 年度热图","Usage / annual heatmap")),(1,i18n::t("任务分布")),(2,i18n::t("模型失败")),(3,i18n::t("元数据统计")),(4,context_tab_label())]{if ui.button(name).clicked(){state.tab=tab;ui.close();}}
        });
        let current=state.overview.current();
        let receipt=if let Some(error)=&current.err {format!("{}: {error}",if current.value.is_some(){tr("保留旧值","Retained data")}else{tr("读取失败","Read failed")})}else if let Some(at)=current.loaded_at{format!("{} {}s",tr("读取","Read"),at.elapsed().as_secs())}else{tr("尚未读取","Unread").into()};
        let last=current.value.as_ref().and_then(|p|p.days.last_key_value()).map(|(d,_)|format!(" · {} {d}",tr("末桶","Last bucket"))).unwrap_or_default();
        if ui.button(tr("刷新","Refresh")).on_hover_text(format!("{receipt}{last}")).clicked(){refresh=true;}
        if loading||current.loading{ui.spinner();}
        if current.err.is_some(){ui.colored_label(skin::color(ui,AMBER),tr("旧值/失败","Stale/error")).on_hover_text(receipt);}
    });
    refresh
}

pub(super) fn show(ui:&mut Ui,state:&mut AnalyticsUi,snap:&Snapshot,analytics:Option<&AnalyticsView>,circuits:Option<&Vec<CircuitView>>,live:Option<LivePreview>){
    let n=state.overview.n();
    let period=state.overview.current().value.as_ref();
    let month=state.overview.month.value.as_ref();
    let sum=|get:fn(&Day)->Option<u64>|period.and_then(|p|p.total(n,get));
    let req=sum(|d|Some(d.requests));
    let success=sum(|d|Some(d.success));
    let rate=req.zip(success).filter(|(r,s)|*r>0&&s<=r).map(|(r,s)|format!("{:.1}%",s as f64/r as f64*100.0)).unwrap_or_else(||NA.into());
    let active=period.and_then(|p|p.active(n)).map(|(a,k)|format!("{a}/{k}")).unwrap_or_else(||NA.into());
    let rtk=state.overview.rtk.value.as_ref();
    let now=chrono::Utc::now().timestamp().max(0) as u64;
    let runtime_keys=state.overview.rtk.value.as_ref().filter(|_|snap.ok&&state.overview.rtk.err.is_none()&&state.overview.rtk.loaded_at.is_some_and(|at|at.elapsed()<std::time::Duration::from_secs(45))).and_then(|r|r.keys.as_deref());
    let cooling=cooldown(runtime_keys,now);
    let p95_ms=live.and_then(|p|p.sample_useful_first_p95_ms);
    let p95=p95_ms.map(duration_ms).unwrap_or_else(||NA.into());
    let p95_exact=p95_ms.map(|ms|format!("{ms} ms")).unwrap_or_else(||NA.into());
    let cards=[(tr("总Token","Total Token"),small_count(sum(Day::tokens)),count(sum(Day::tokens))),
        (tr("请求","Requests"),small_count(req),count(req)),(tr("成功率","Success %"),rate.clone(),rate),
        (tr("用量错误","Usage errors"),small_count(sum(|d|Some(d.errors))),format!("{} · {}{}: {}",tr("所选周期用量账本","Selected usage ledger"),n,tr("天","d"),count(sum(|d|Some(d.errors))))),
        (tr("活跃天/已报","Active/reported days"),active.clone(),active),
        (tr("累计RTK字符","RTK saved chars · total"),small_count(rtk.and_then(|r|r.saved)),count(rtk.and_then(|r|r.saved))),
        (tr("采样输出P95","Sample output P95"),p95,p95_exact),
        (tr("已知冷却Key","Known cooling keys"),cooling.0.clone(),tr("仅已知未来截止","Reported future deadlines only").into())];
    let narrow=ui.available_width()<1200.0;
    let kpi_h=if narrow{38.0}else{44.0};
    let (kpi,_)=ui.allocate_exact_size(Vec2::new(ui.available_width(),kpi_h),Sense::hover());
    ui.painter_at(kpi).rect_filled(kpi,10.0,skin::color(ui,CARD));
    for (r,(title,value,exact)) in split(kpi.shrink(4.0),&[0.125;8]).into_iter().zip(cards){
        let top=Rect::from_min_size(r.min,Vec2::new(r.width(),12.0));let bottom=Rect::from_min_max(Pos2::new(r.left(),top.bottom()+1.0),r.max);
        text_slot(ui,top,title,10.0,TEXT_MUTED,false,false);text_slot(ui,bottom,&value,15.0,TEXT,false,true);
        ui.interact(r,ui.id().with(("kpi",title)),Sense::hover()).on_hover_text(format!("{title}: {exact}"));
    }
    ui.add_space(2.0);
    // Reserve composition 132px (fits four bars, RTK two rows and activity)
    // and the bottom diagnostic lane before assigning rank capacity. At the
    // 900×560 product size use 18px rows, not an impossible 7×25+header
    // inside a 170px card; desktop retains 23px rows. Smaller surfaces still
    // get internal scrollbars, never fake an acceptance result.
    let row_height=if narrow{18.0}else{23.0};
    let room=(ui.available_height()-2.0).max(0.0);
    let (trend,rank,bottom)=if narrow{
        let trend=148.0f32.min((room-90.0).max(48.0));
        let bottom=64.0f32.min((room-trend-35.0).max(25.0));
        (trend,(room-trend-bottom-2.0*GAP).max(25.0),bottom)
    }else{
        let trend=330.0f32.min((room-190.0).max(100.0));
        let bottom=142.0f32.min((room-trend-80.0).max(35.0));
        (trend,(room-trend-bottom-2.0*GAP).max(25.0),bottom)
    };
    let (surface,_)=ui.allocate_exact_size(Vec2::new(ui.available_width(),(trend+rank+bottom+2.0*GAP).min(room)),Sense::hover());
    let clip=ui.clip_rect().intersect(surface);let mut surface_ui=ui.new_child(egui::UiBuilder::new().max_rect(surface).layout(Layout::top_down(Align::Min)));surface_ui.set_clip_rect(clip);let ui=&mut surface_ui;
    let trend_rect=Rect::from_min_size(surface.min,Vec2::new(surface.width(),trend));let rank_rect=Rect::from_min_size(Pos2::new(surface.left(),trend_rect.bottom()+GAP),Vec2::new(surface.width(),rank));let bottom_rect=Rect::from_min_size(Pos2::new(surface.left(),rank_rect.bottom()+GAP),Vec2::new(surface.width(),bottom));
    let trend_panels=split(trend_rect,&[0.62,0.38]);
    let plot=panel(ui,trend_panels[0],tr("趋势","Trend"),None);chart(ui,plot,period,n);
    let composition=panel(ui,trend_panels[1],tr("构成 · RTK · 30天活动","Composition · RTK · 30d activity"),None);
    // Deliberate non-scroll layout: reserve exact slots for all four bars,
    // the RTK two-by-two and 30-day activity. Values never overlap labels.
    let line=(composition.height()/9.0).min(19.0).max(1.0);
    let row=|i:f32|Rect::from_min_size(Pos2::new(composition.left(),composition.top()+i*line),Vec2::new(composition.width(),line));
    for (i,(name,value)) in [(tr("上游实报","Reported"),sum(|d|d.reported)),(tr("本地估算","Estimated"),sum(|d|d.estimated)),(tr("输入","Input"),sum(|d|d.input)),(tr("输出","Output"),sum(|d|d.output))].into_iter().enumerate(){
        let r=row(i as f32);let label_rect=Rect::from_min_size(r.min,Vec2::new(r.width()*0.43,r.height()));let value_rect=Rect::from_min_max(Pos2::new(r.left()+r.width()*0.76,r.top()),r.max);
        text_slot(ui,label_rect,name,10.5,TEXT_MUTED,false,false);text_slot(ui,value_rect,&small_count(value),10.5,TEXT,true,true);
        let track=Rect::from_center_size(Pos2::new(r.left()+r.width()*0.59,r.center().y),Vec2::new(r.width()*0.27,4.0));
        ui.painter_at(r).rect_filled(track,2.0,skin::color(ui,BORDER));
        if let Some((v,total))=value.zip(sum(Day::tokens)).filter(|(v,t)|*t>0&&v<=t){ui.painter_at(r).rect_filled(Rect::from_min_size(track.min,Vec2::new(track.width()*(v as f64/total as f64)as f32,track.height())),2.0,skin::color(ui,BLUE));}
        ui.interact(r,ui.id().with(("comp",i)),Sense::hover()).on_hover_text(format!("{name} · {}",count(value)));
    }
    let rtk_title=if state.overview.rtk.err.is_some(){tr("RTK累计 · 旧值/失败 · 字符","RTK total · stale/error · chars")}else{tr("RTK累计 · 字符非Token","RTK all-time · chars not tokens")};
    text_slot(ui,row(4.0),rtk_title,10.5,TEXT,false,false);
    let rtk_receipt=if let Some(e)=&state.overview.rtk.err {format!("{}: {e}",if rtk.is_some(){tr("保留旧值","Retained data")}else{tr("读取失败","Read failed")})}else if let Some(at)=state.overview.rtk.loaded_at{format!("{} {}s",tr("读取","Read"),at.elapsed().as_secs())}else{tr("尚未读取","Unread").into()};
    ui.interact(row(4.0),ui.id().with("rtk-receipt"),Sense::hover()).on_hover_text(rtk_receipt);
    for (i,items) in [[(tr("尝试","Attempts"),rtk.and_then(|r|r.attempted)),(tr("替换","Replaced"),rtk.and_then(|r|r.replaced))],[(tr("未变化/失败","Unchanged/fail"),rtk.and_then(|r|r.unchanged)),(tr("节省字符","Saved chars"),rtk.and_then(|r|r.saved))]].into_iter().enumerate(){for (r,(t,v)) in split(row(5.0+i as f32),&[0.5,0.5]).into_iter().zip(items){line_slot(ui,r,t,&small_count(v));}}
    text_slot(ui,row(7.0),tr("30天活动 · 灰色缺测","30d activity · grey missing"),10.5,TEXT_MUTED,false,false);
    let activity=row(8.0);let days=month.map(|p|p.buckets(30)).unwrap_or_default();let step=activity.width()/30.0;
    for i in 0..30{let d=days.get(i);let cell=Rect::from_min_size(Pos2::new(activity.left()+i as f32*step,activity.top()),Vec2::new((step-1.0).max(1.0),(activity.height()-1.0).max(0.0)));
        let known=d.and_then(|(_,day)|*day);ui.painter_at(activity).rect_filled(cell,1.0,skin::color(ui,match known{Some(d) if d.requests>0=>GREEN,Some(_)=>BORDER,None=>TEXT_MUTED}));
        let detail=d.map(|(date,day)|format!("{date} · {}",count(day.map(|d|d.requests)))).unwrap_or_else(||tr("未读取","Unread").into());ui.interact(cell,ui.id().with(("activity",i)),Sense::hover()).on_hover_text(detail);
    }
    let requests=state.overview.requests;
    let rank_panels=split(rank_rect,&[1.0/3.0;3]);
    let scope=period.map(|p|format!("{} {}/{}",tr("已返回日期","Returned dates"),p.days.len(),n)).unwrap_or_else(||tr("所选周期 · 未读取","Selected period · unread").into());
    let key_scope=if requests{tr("RPD窗口 · 已报","RPD window · reported")}else{tr("TPD窗口 · 已报","TPD window · reported")};
    let runtime_scope=runtime_keys.map(|keys|format!("{key_scope} {}/{}",keys.iter().filter(|k|if requests{k.rpd.is_some()}else{k.tpd.is_some()}).count(),keys.len())).unwrap_or_else(||format!("{key_scope} {NA}"));
    rank_panel(ui,rank_panels[0],"rank-model",tr("模型榜","Models"),&scope,row_height,ranks(period,requests,false));
    rank_panel(ui,rank_panels[1],"rank-provider",tr("渠道榜","Providers"),&scope,row_height,ranks(period,requests,true));
    rank_panel(ui,rank_panels[2],"rank-key",tr("Key 榜","Keys"),&runtime_scope,row_height,key_ranks(runtime_keys,requests));
    let lower=split(bottom_rect,&[1.0/3.0;3]);
    let body=panel(ui,lower[0],tr("分类错误 · 近30天","Classified errors · 30d"),None);
    let title_area=Rect::from_min_max(lower[0].min,Pos2::new(lower[0].right(),body.top()));
    ui.interact(title_area,ui.id().with("classified-error-scope"),Sense::hover()).on_hover_text(tr(
        "分类错误按网关本地日期从今天减30天起，取提供方/模型/类别错误计数前50组小计；不同于上方所选周期用量账本。",
        "Classified errors: gateway local date from today minus 30 days, subtotal of the top 50 provider/model/category groups; distinct from the selected-period usage ledger above."));
    scroll_body(ui,body,"overview-errors",DIAGNOSTIC_ROW_HEIGHT,|ui|{
        if state.metadata_error.is_some(){kvline(ui,if analytics.is_some(){tr("保留上次数据","Retained data")}else{tr("读取失败","Read failed")},String::new());}
        if let Some(a)=analytics{
            // Core /admin/metadata sums get_error_summary(30), which limits
            // to the top 50 provider/model/category groups in model_errors;
            // the period KPI sums model_usage.error_count from daily buckets.
            // These are not the same population or guaranteed calendar window.
            kvline(ui,tr("前50组小计","Top 50 groups subtotal"),fmt_num(a.error_total));
            for (category,n) in &a.error_categories{kvline(ui,category,fmt_num(*n));}
        }else{muted(ui,tr("未知","Unknown"));}
    });
    let body=panel(ui,lower[1],tr("延迟 · 实时样本","Latency · live samples"),None);scroll_body(ui,body,"overview-latency",DIAGNOSTIC_ROW_HEIGHT,|ui|{
        kvline(ui,tr("首包P95","First data P95"),live.and_then(|p|p.sample_first_data_p95_ms).map(|ms|format!("{ms}ms")).unwrap_or_else(||NA.into()));
        kvline(ui,tr("有用输出P95","Useful output P95"),live.and_then(|p|p.sample_useful_first_p95_ms).map(|ms|format!("{ms}ms")).unwrap_or_else(||NA.into()));
        for title in [tr("首字P50","First token P50"),tr("总时长","Total duration"),"Tok/s",tr("慢请求","Slow requests")]{kvline(ui,title,NA.into());}
    });
    let body=panel(ui,lower[2],tr("冷却 · 运行态","Cooldown · runtime"),None);scroll_body(ui,body,"overview-cooling",DIAGNOSTIC_ROW_HEIGHT,|ui|{
        kvline(ui,tr("已知冷却Key","Known cooling keys"),cooling.0.clone());
        kvline(ui,tr("下次已知探测","Next known probe"),cooling.1.map(|t|format!("{}s",t.saturating_sub(now))).unwrap_or_else(||NA.into()));
        kvline(ui,tr("打开熔断器","Open breakers"),count(circuits.map(|rows|rows.iter().filter(|r|r.state=="open").count()as u64)));
        kvline(ui,tr("兜底冷却","Fallback cooldown"),NA.into());
    });

}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Shape;
    use std::time::Instant;
    #[test]
    fn analysis_period_gaps_are_unknown_not_zero_and_csv_preserves_them(){
        let payload=serde_json::json!({"date_basis":"gateway_local","window_days":7,"days":[{"date":"2026-12-20","total_requests":1,"total_success":1,"total_errors":0,"total_prompt_tokens":2,"total_completion_tokens":3},{"date":"2026-12-22","total_requests":2,"total_success":1,"total_errors":1}],"models":[]});
        let p=parse(&payload,7).unwrap();let rows=p.buckets(7);
        assert_eq!(rows.len(),7);assert!(rows[5].1.is_none());assert_eq!(p.total(7,|d|Some(d.requests)),None);
        assert_eq!(p.active(7),Some((2,2)));assert!(csv(&p,7).contains("2026-12-21,,,,,"));assert_eq!(rows[6].1.unwrap().tokens(),None);
        assert!(p.models.is_none(),"mismatching sparse models must not form a rank");assert!(parse(&payload,30).is_err());
    }
    #[test]
    fn analysis_exact_core_30_day_schema_reconciles_sparse_model_and_dense_daily_ledgers(){
        let end=NaiveDate::from_ymd_opt(2026,12,28).unwrap();
        let mut days=Vec::new();for i in (0..30).rev(){let d=end.checked_sub_days(Days::new(i)).unwrap();let n=if i==0{5}else{0};days.push(serde_json::json!({"date":d.to_string(),"total_requests":n,"total_success":n,"total_errors":0,"total_prompt_tokens":n*10,"total_completion_tokens":n*2,"reported_prompt_tokens":n*10,"reported_completion_tokens":0,"estimated_prompt_tokens":0,"estimated_completion_tokens":n*2,"token_reported_requests":n,"token_reporting_coverage":if n==0{None}else{Some(1.0)}}));}
        let mut model=days.last().unwrap().clone();model["provider"]="fixture-provider".into();model["model_id"]="fixture-model".into();
        let mut v=serde_json::json!({"date_basis":"gateway_local","window_days":30,"total":30,"days":days,"models":[model]});
        let p=parse(&v,30).unwrap();assert_eq!(p.total(30,Day::tokens),Some(60));assert_eq!(p.total(30,|d|d.reported),Some(50));assert_eq!(p.total(30,|d|d.estimated),Some(10));assert_eq!(ranks(Some(&p),false,false).unwrap()[0].value,60);assert_eq!(ranks(Some(&p),true,true).unwrap()[0].value,5);
        v["models"][0]["total_prompt_tokens"]=51.into();assert!(parse(&v,30).unwrap().models.is_none());
    }
    #[test]
    fn analysis_key_ranks_never_export_unmasked_keys_or_use_stale_status_counters(){
        let v=serde_json::json!({"providers":{"synthetic":[{"key_id":"one","key":"DO_NOT_REVEAL_RAW_SECRET","rpd_count":5000,"rate_limits":{"rpd":{"used":4}},"cooldown_until":null,"next_probe_at":null},{"key_id":"two","key":"••••1234","tpd_total":1000}]},"rtk_totals":{"attempted":3,"replaced":1,"unchanged_or_failed":2,"before_chars":100,"after_chars":60,"saved_chars":40}});
        let resources=parse_resources(&v);let keys=resources.keys.as_deref();
        assert_eq!(resources.saved,Some(40));assert_eq!(resources.unchanged,Some(2));
        assert!(key_ranks(keys,false).is_none());let rows=key_ranks(keys,true).unwrap();assert_eq!(rows.len(),1);assert_eq!(rows[0].value,4);assert!(!rows[0].name.contains("SECRET"));
        assert_eq!(cooldown(keys,1),(NA.into(),None));
        let mut explicit=v.clone();explicit["providers"]["synthetic"][1]["cooldown_until"]=serde_json::Value::Null;
        assert_eq!(cooldown(parse_resources(&explicit).keys.as_deref(),1),("0".into(),None));
        explicit["rtk_totals"]["unchanged_or_failed"]=99.into();assert!(parse_resources(&explicit).attempted.is_none());
    }
    fn fixture()->(Period,RtkEvidence){
        let date=NaiveDate::from_ymd_opt(2026,12,28).unwrap();let mut days=BTreeMap::new();let mut models=Vec::new();let mut keys=Vec::new();
        for i in 0..30{let day=date.checked_sub_days(Days::new(i)).unwrap();days.insert(day,Day{input:Some(0),output:Some(0),reported:Some(0),estimated:Some(0),..Day::default()});}
        let day=days.get_mut(&date).unwrap();
        for i in 0..14{let n=900-i;day.requests+=n;day.success+=n;day.input=Some(day.input.unwrap()+n);day.reported=Some(day.reported.unwrap()+n);
            models.push(ModelUsageDay{date:date.to_string(),provider:format!("p{i:02}"),model_id:format!("m{i:02}"),total_requests:n,total_prompt_tokens:n,total_completion_tokens:0,reported_prompt_tokens:n,reported_completion_tokens:0,estimated_prompt_tokens:0,estimated_completion_tokens:0,token_reported_requests:n});
            keys.push(RuntimeKey{name:format!("p{i:02} · ••••K{i:03}"),rpd:Some(n),tpd:Some(n),cooldown:Some(None),probe:Some(None)});
        }
        (Period{days,models:Some(models)},RtkEvidence{attempted:Some(3),replaced:Some(1),unchanged:Some(2),saved:Some(40),keys:Some(keys)})
    }
    #[derive(Clone)]
    struct PaintedText { text:String, bounds:Rect, clip:Rect }
    fn collect(shape:&Shape,clip:Rect,words:&mut Vec<PaintedText>,rects:&mut Vec<(Rect,Rect,Color32)>){match shape{
        Shape::Text(t)=>words.push(PaintedText{text:t.galley.text().to_owned(),bounds:t.galley.rect.translate(t.pos.to_vec2()),clip}),
        Shape::Rect(r)=>rects.push((r.rect,clip,r.fill)),
        Shape::Vec(v)=>for s in v{collect(s,clip,words,rects)},_=>{}
    }}
    #[test]
    fn overview_keeps_all_region_headings_on_first_screen(){
        for dark in [false,true]{for (w,h,rows) in [(1600.0,1000.0,12),(900.0,560.0,7)]{
            let ctx=egui::Context::default();crate::theme::apply_light(&ctx);crate::theme::set_graphite(&ctx,dark);
            let mut state=AnalyticsUi::overview_default();let (period,resource)=fixture();
            state.overview.month.value=Some(period);state.overview.month.loaded_at=Some(Instant::now());state.overview.rtk.value=Some(resource);state.overview.rtk.loaded_at=Some(Instant::now());
            let history=crate::gateway::UsageHistory::new(crate::kernel::repaint::repaint_fn(||{}));
            let snap=Snapshot{ok:true,..Default::default()};
            let render=|state:&mut AnalyticsUi|ctx.run_ui(egui::RawInput{screen_rect:Some(Rect::from_min_size(Pos2::ZERO,Vec2::new(w,h))),..Default::default()},|ui|{
                // Same exact 44px navigation and 28px footer as main; no
                // optimistic full client-area test that ignores product chrome.
                egui::Panel::top("test-nav").exact_size(44.0).show_inside(ui,|_|{});
                egui::Panel::bottom("test-footer").exact_size(28.0).show_inside(ui,|_|{});
                crate::theme::graphite::page(ui,|ui|{let _=super::super::show_with_overview(ui,&snap,None,None,&history,false,state,"",None,None);});
            });
            let _=render(&mut state);let frame=render(&mut state);
            let viewport=Rect::from_min_max(Pos2::new(0.0,44.0),Pos2::new(w,h-28.0));let mut text=Vec::new();let mut rects=Vec::new();
            for s in &frame.shapes{collect(&s.shape,s.clip_rect.intersect(viewport),&mut text,&mut rects);}
            let visible=|name:&str|text.iter().find(|t|t.text==name&&t.clip.expand(0.5).contains_rect(t.bounds));
            for title in [tr("趋势","Trend"),tr("模型榜","Models"),tr("渠道榜","Providers"),tr("Key 榜","Keys"),tr("分类错误 · 近30天","Classified errors · 30d"),tr("延迟 · 实时样本","Latency · live samples"),tr("冷却 · 运行态","Cooldown · runtime"),tr("上游实报","Reported"),tr("本地估算","Estimated"),tr("输入","Input"),tr("输出","Output"),tr("RTK累计 · 字符非Token","RTK all-time · chars not tokens"),tr("尝试","Attempts"),tr("替换","Replaced"),tr("未变化/失败","Unchanged/fail"),tr("节省字符","Saved chars"),tr("30天活动 · 灰色缺测","30d activity · grey missing")]{assert!(visible(title).is_some(),"{title} clipped at {w}x{h}, dark={dark}");}
            let activity=visible(tr("30天活动 · 灰色缺测","30d activity · grey missing")).unwrap().bounds;
            let active_cells:Vec<_>=rects.iter().filter(|(r,c,_)|r.top()>=activity.bottom()-2.0&&r.top()<activity.bottom()+16.0&&r.left()>=activity.left()-2.0&&r.width()<20.0&&r.height()>=8.0&&c.expand(0.5).contains_rect(*r)).collect();
            assert_eq!(active_cells.len(),30,"activity strip is not fully visible at {w}x{h}");
            // No dangling partial label in a resting rank viewport.
            for i in 0..14 {
                for name in [format!("{} m{i:02} · p{i:02}",i+1),format!("{} p{i:02}",i+1),format!("{} p{i:02} · ••••K{i:03}",i+1)]{
                    for t in text.iter().filter(|t|t.text==name&&t.clip.width()>0.0&&t.clip.height()>0.0&&t.clip.intersects(t.bounds)){
                        assert!(t.clip.expand(0.5).contains_rect(t.bounds),"partial rank text at resting viewport: {name}, {w}x{h}");
                    }
                }
            }
            // Assert actual name, value, and bar geometry for every required
            // row in all three lists. Count no clipped or truncated text.
            for i in 0..rows{let value=(900-i as u64).to_string();for name in [format!("{} m{i:02} · p{i:02}",i+1),format!("{} p{i:02}",i+1),format!("{} p{i:02} · ••••K{i:03}",i+1)]{
                let label=visible(&name).unwrap_or_else(||panic!("missing rank row {name} at {w}x{h}"));
                let number=text.iter().find(|t|t.text==value&&t.clip.expand(0.5).contains_rect(t.bounds)&&(t.bounds.center().y-label.bounds.center().y).abs()<1.0&& t.bounds.left()>label.bounds.right()&&t.bounds.left()-label.bounds.right()<w/3.0).unwrap_or_else(||panic!("missing value {name} at {w}x{h}"));
                // The panel heading occupies the full inner width. The
                // value must stop before its right edge (allocated scrollbar
                // + explicit breathing room), even while the thumb is hot.
                let title=[tr("模型榜","Models"),tr("渠道榜","Providers"),tr("Key 榜","Keys")].into_iter()
                    .map(|title|visible(title).unwrap())
                    .find(|t|t.clip.left()<=label.bounds.left()+1.0&&t.clip.right()>number.bounds.right())
                    .expect("rank heading does not contain matched number lane");
                assert!(number.bounds.right()<=title.clip.right()-8.0,"rank numeral runs into scrollbar lane: {name}");
                assert!(rects.iter().any(|(r,clip,_)|r.height()==4.0&&r.left()>=label.bounds.right()-1.0&&r.right()<=number.bounds.left()+1.0&&(r.center().y-label.bounds.center().y).abs()<1.0&&clip.expand(0.5).contains_rect(*r)),"missing bar {name}");
            }}
        }}
    }

    #[test]
    fn overview_formats_sample_duration_in_real_units(){
        assert_eq!(duration_ms(0),"0 ms");
        assert_eq!(duration_ms(999),"999 ms");
        assert_eq!(duration_ms(1260),"1.3 s");
        assert_eq!(duration_ms(2180),"2.2 s");
    }

    #[test]
    fn overview_narrow_wheel_reaches_last_rows_without_moving_siblings(){
        for dark in [false,true] {
            let ctx=egui::Context::default();
            crate::theme::apply_light(&ctx);crate::theme::set_graphite(&ctx,dark);
            let mut state=AnalyticsUi::overview_default();
            let (period,resource)=fixture();
            state.overview.month.value=Some(period);
            state.overview.rtk.value=Some(resource);
            state.overview.rtk.loaded_at=Some(Instant::now());
            let history=crate::gateway::UsageHistory::new(crate::kernel::repaint::repaint_fn(||{}));
            let snap=Snapshot{ok:true,..Default::default()};
            let analytics=AnalyticsView{error_total:2340,error_categories:
                (0..9).map(|i|(format!("fixture-error-{i}"),i+1)).collect(),..Default::default()};
            let viewport=Rect::from_min_max(Pos2::new(0.0,44.0),Pos2::new(900.0,532.0));
            let render=|state:&mut AnalyticsUi,events:Vec<egui::Event>|{
                let frame=ctx.run_ui(egui::RawInput{
                    screen_rect:Some(Rect::from_min_size(Pos2::ZERO,Vec2::new(900.0,560.0))),events,..Default::default()
                },|ui|{
                    egui::Panel::top("test-nav").exact_size(44.0).show_inside(ui,|_|{});
                    egui::Panel::bottom("test-footer").exact_size(28.0).show_inside(ui,|_|{});
                    crate::theme::graphite::page(ui,|ui|{
                        let _=super::super::show_with_overview(ui,&snap,Some(&analytics),None,&history,false,state,"",None,None);
                    });
                });
                let mut words=Vec::new();let mut rects=Vec::new();
                for s in &frame.shapes{collect(&s.shape,s.clip_rect.intersect(viewport),&mut words,&mut rects);}
                words
            };
            let visible=|words:&[PaintedText],title:&str|words.iter()
                .find(|t|t.text==title&&t.clip.expand(0.5).contains_rect(t.bounds)).map(|t|t.bounds);
            let _=render(&mut state,vec![]);
            let initial=render(&mut state,vec![]);
            // Distinct counters remain distinct in actual painted output.
            let usage_label=visible(&initial,tr("用量错误","Usage errors")).expect("usage error KPI missing");
            assert!(initial.iter().any(|t|t.text=="0"&&t.clip.expand(0.5).contains_rect(t.bounds)
                &&t.bounds.top()>=usage_label.bottom()-1.0
                &&t.bounds.top()<usage_label.bottom()+18.0
                &&(t.bounds.left()-usage_label.left()).abs()<5.0),"wrong selected-period usage error value");
            assert!(visible(&initial,&fmt_num(analytics.error_total)).is_some(),"classified subtotal missing");
            let top=visible(&initial,tr("趋势","Trend")).expect("trend heading missing");
            let first=[tr("前50组小计","Top 50 groups subtotal"),tr("首包P95","First data P95"),tr("已知冷却Key","Known cooling keys")];
            let last=["fixture-error-8",tr("慢请求","Slow requests"),tr("兜底冷却","Fallback cooldown")];
            let heading=[tr("分类错误 · 近30天","Classified errors · 30d"),tr("延迟 · 实时样本","Latency · live samples"),tr("冷却 · 运行态","Cooldown · runtime")];
            // Preserve exact panel scope, since cooling also has an independent KPI.
            let initial_headers=heading.map(|h|visible(&initial,h).unwrap_or_else(||panic!("missing {h}")));
            let first_position=|words:&[PaintedText],i:usize|words.iter()
                .find(|t|t.text==first[i]&&t.bounds.top()>initial_headers[i].bottom()&&t.clip.expand(0.5).contains_rect(t.bounds))
                .map(|t|t.bounds);
            let initial_first:[Rect;3]=std::array::from_fn(|i|first_position(&initial,i).expect("first diagnostic row clipped"));
            let second=["fixture-error-0",tr("有用输出P95","Useful output P95"),tr("下次已知探测","Next known probe")];
            let third=["fixture-error-1",tr("首字P50","First token P50"),tr("打开熔断器","Open breakers")];
            for i in 0..3 {
                let second=visible(&initial,second[i]).expect("second complete diagnostic row missing");
                assert!((second.center().y-initial_first[i].center().y-DIAGNOSTIC_ROW_HEIGHT).abs()<1.0,
                    "diagnostic row pitch changed");
                assert!(!initial.iter().any(|t|t.text==third[i]&&t.clip.width()>0.0&&t.clip.height()>0.0&&t.clip.intersects(t.bounds)),
                    "dangling partial third diagnostic row: {}",third[i]);
            }
            let wheel=|phase,delta|egui::Event::MouseWheel{
                unit:egui::MouseWheelUnit::Point,delta,phase,modifiers:egui::Modifiers::NONE
            };
            for i in 0..3 {
                // Real pointer+wheel events on each diagnostic body, not
                // synthetic set_scroll_offset or a direct helper truth table.
                let _=render(&mut state,vec![egui::Event::PointerMoved(initial_first[i].center())]);
                let _=render(&mut state,vec![wheel(egui::TouchPhase::Start,Vec2::ZERO),
                    wheel(egui::TouchPhase::Move,Vec2::new(0.0,-2000.0))]);
                let _=render(&mut state,vec![wheel(egui::TouchPhase::End,Vec2::ZERO)]);
                // Let native scroll animation and hit-test state settle,
                // as in the existing reliability real-pointer regression.
                for _ in 0..12 {let _=render(&mut state,vec![]);}
                let result=render(&mut state,vec![]);
                assert!(visible(&result,last[i]).is_some(),"last diagnostic row unreachable: {}",last[i]);
                assert_eq!(visible(&result,tr("趋势","Trend")),Some(top),"overview page scrolled");
                for j in 0..3 {
                    assert_eq!(visible(&result,heading[j]),Some(initial_headers[j]),"section header moved");
                    if j>i {assert_eq!(first_position(&result,j),Some(initial_first[j]),"sibling diagnostic area scrolled");}
                    if j<i {assert!(visible(&result,last[j]).is_some(),"sibling diagnostic lost its independent offset");}
                }
            }
        }
    }
}

// Strictly synthetic native diagnostic input. This code is absent in every
// normal product executable. Both payloads pass the actual production parsers;
// no HTTP worker, local credentials or configuration is involved.
#[cfg(all(windows,feature="fixture-frame-export"))]
fn fixture_overview_payload(n:usize,missing:bool)->Value {
    let end=NaiveDate::from_ymd_opt(2026,12,28).expect("fixed fixture date");
    let mut days=Vec::new();let mut models=Vec::new();
    for offset in (0..n).rev(){
        if missing && matches!(offset,3|5) {continue;}
        let date=end.checked_sub_days(Days::new(offset as u64)).expect("fixed fixture window").to_string();
        let mut req=0u64;let mut success=0u64;let mut errors=0u64;let mut input=0u64;let mut output=0u64;let mut reported_input=0u64;let mut reported_output=0u64;let mut reported_requests=0u64;
        // Dense ledger days include known zero days, exactly like Core.
        if offset%6!=4 {
            for i in 0..14u64 {
                let r=(890-i*41)*(1+offset as u64%4);let e=(i+offset as u64)%9;let ok=r-e;
                let p=r*2700;let c=r*810;let rep_p=p*9/10;let rep_c=c*7/10;
                req+=r;success+=ok;errors+=e;input+=p;output+=c;reported_input+=rep_p;reported_output+=rep_c;reported_requests+=r*9/10;
                models.push(serde_json::json!({"date":date,"provider":format!("fixture-ch-{i:02}"),"model_id":format!("fixture-m-{i:02}"),
                    "total_requests":r,"total_success":ok,"total_errors":e,"total_prompt_tokens":p,"total_completion_tokens":c,
                    "reported_prompt_tokens":rep_p,"reported_completion_tokens":rep_c,"estimated_prompt_tokens":p-rep_p,"estimated_completion_tokens":c-rep_c,
                    "token_reported_requests":r*9/10}));
            }
        }
        // Daily directions and attribution exactly sum the returned model rows,
        // matching Core's single-ledger snapshot (not independent fake totals).
        days.push(serde_json::json!({"date":date,"total_requests":req,"total_success":success,"total_errors":errors,
            "total_prompt_tokens":input,"total_completion_tokens":output,"reported_prompt_tokens":reported_input,"reported_completion_tokens":reported_output,
            "estimated_prompt_tokens":input-reported_input,"estimated_completion_tokens":output-reported_output,
            "token_reported_requests":reported_requests}));
    }
    serde_json::json!({"date_basis":"gateway_local","window_days":n,"total":days.len(),"days":days,"models":models})
}
#[cfg(all(windows,feature="fixture-frame-export"))]
fn fixture_resource_payload(now:u64,missing:bool)->Value {
    let mut providers=serde_json::Map::new();
    for i in 0..14u64 {
        let mut row=serde_json::json!({"key_id":format!("synthetic-analytics-key-{i:02}"),"key":format!("••••K{i:03}"),
            "rate_limits":{"rpd":{"used":(900-i*31)*3},"tpd":{"used":(900-i*31)*1700}},
            "cooldown_until":if i%5==0{Some(now+600+i*15)}else{None::<u64>},
            "next_probe_at":if i%4==0{Some(now+90+i*15)}else{None::<u64>}});
        if missing && i%3==0{row.as_object_mut().expect("synthetic row").remove("cooldown_until");row["rate_limits"]["tpd"].as_object_mut().unwrap().remove("used");}
        providers.insert(format!("fixture-ch-{i:02}"),serde_json::json!([row]));
    }
    serde_json::json!({"providers":providers,"rtk_enabled":true,
        "rtk_totals":if missing{serde_json::Value::Null}else{serde_json::json!({"attempted":12_540,"replaced":10_120,"unchanged_or_failed":2_420,
            "before_chars":2_850_000_000u64,"after_chars":760_000_000u64,"saved_chars":2_090_000_000u64})}})
}
#[cfg(all(windows,feature="fixture-frame-export"))]
pub(super) fn fixture_state(requests:bool,missing:bool)->Option<AnalyticsUi>{
    let mut state=AnalyticsUi::overview_default();state.overview.requests=requests;
    let loaded_at=std::time::Instant::now();
    state.overview.month.value=Some(parse(&fixture_overview_payload(30,missing),30).ok()?);state.overview.month.loaded_at=Some(loaded_at);
    let now=chrono::Utc::now().timestamp().max(0) as u64;
    state.overview.rtk.value=Some(parse_resources(&fixture_resource_payload(now,missing)));state.overview.rtk.loaded_at=Some(loaded_at);
    Some(state)
}
#[cfg(all(test,windows,feature="fixture-frame-export"))]
mod fixture_tests {
    use super::*;
    #[test]
    fn fixture_overview_payloads_bind_dense_period_and_runtime_resources(){
        let p=parse(&fixture_overview_payload(30,false),30).unwrap();
        assert_eq!(p.days.len(),30);assert!(p.total(30,Day::tokens).is_some());assert!(p.days.values().any(|d|d.requests==0));
        assert_eq!(ranks(Some(&p),false,false).unwrap().len(),14);assert_eq!(ranks(Some(&p),true,true).unwrap().len(),14);
        let r=parse_resources(&fixture_resource_payload(1000,false));
        assert_eq!(r.saved,Some(2_090_000_000));let k=r.keys.as_deref();assert_eq!(key_ranks(k,false).unwrap().len(),14);assert_eq!(key_ranks(k,true).unwrap().len(),14);
        assert_eq!(cooldown(k,1000).0,"3");assert_eq!(cooldown(k,1000).1,Some(1090));
        let p=parse(&fixture_overview_payload(30,true),30).unwrap();assert_eq!(p.days.len(),28);assert!(p.total(30,Day::tokens).is_none());
        let r=parse_resources(&fixture_resource_payload(1000,true));assert!(r.saved.is_none());assert_eq!(key_ranks(r.keys.as_deref(),false).unwrap().len(),9);
        assert_eq!(cooldown(r.keys.as_deref(),1000).0,"2+");
    }
}
