//! Quota editor widget/state machine. Dispatch remains outside render().
//! The caller owns the selected endpoint/key and runs tickets asynchronously.
//! Opening/typing/closing cannot issue a write. Only explicit Apply issues a
//! single consumable write ticket after strict capability and draft checks.
#![allow(dead_code)]
use crate::kernel::gateway::key_quota::{self, ManualLimits, QuotaError, QuotaOutcome, QuotaSnapshot, QuotaTarget, QuotaWriteResult, QuotaHoldReason, QuotaSource};

#[derive(Clone, PartialEq, Eq)]
struct Scope { epoch:u64, target:QuotaTarget }
#[derive(Clone)]
pub(crate) struct ReadTicket { scope: Scope }
impl ReadTicket {
    pub(crate) fn execute(&self) -> Result<QuotaSnapshot,QuotaError> { key_quota::fetch_quota(&self.scope.target) }
}
pub(crate) struct WriteTicket { scope: Scope, before: QuotaSnapshot, wanted:ManualLimits, confirmed_zero:bool }
impl WriteTicket {
    /// Consumes this ticket; no retry token exists. Caller must retain an
    /// immutable completion scope separately via `completion()` before run.
    pub(crate) fn execute(self) -> Result<QuotaWriteResult,QuotaError> {
        key_quota::apply_quota(&self.before,self.wanted,self.confirmed_zero)
    }
    pub(crate) fn completion(&self) -> WriteCompletion { WriteCompletion { scope:self.scope.clone(),wanted:self.wanted } }
}
pub(crate) struct WriteCompletion { scope:Scope,wanted:ManualLimits }
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum Stage { Closed, Loading, Ready, Saving, Unavailable }
#[derive(Clone, PartialEq, Eq)]
struct Confirmation {
    scope: Scope,
    revision: Option<String>,
    draft: ManualLimits,
}
pub(crate) struct QuotaEditorState {
    epoch:u64, scope:Option<Scope>, stage:Stage, policy:Option<QuotaSnapshot>,
    fields:[String;4], outcome:Option<QuotaOutcome>, error:Option<QuotaError>,
    zero_confirmation:Option<Confirmation>, write_error:Option<QuotaError>,
}
impl Default for QuotaEditorState {
    fn default() -> Self { Self { epoch:0,scope:None,stage:Stage::Closed,policy:None,fields:std::array::from_fn(|_|String::new()),outcome:None,error:None,zero_confirmation:None,write_error:None } }
}
impl QuotaEditorState {
    /// A new selection always invalidates every previous completion.
    pub(crate) fn open(&mut self,target:QuotaTarget) -> Option<ReadTicket> {
        self.close();
        self.epoch=self.epoch.checked_add(1)?;
        let scope=Scope { epoch:self.epoch,target };
        self.scope=Some(scope.clone()); self.stage=Stage::Loading;
        Some(ReadTicket { scope })
    }
    pub(crate) fn is_open(&self) -> bool { self.stage!=Stage::Closed }
    pub(crate) fn close(&mut self) {
        self.scope=None; self.stage=Stage::Closed; self.policy=None;
        self.fields=std::array::from_fn(|_|String::new());self.outcome=None;self.error=None;self.zero_confirmation=None;self.write_error=None;
    }
    fn same(&self,scope:&Scope) -> bool { self.scope.as_ref()==Some(scope) }
    /// Call for every endpoint/provider/key transition even while request is pending.
    pub(crate) fn target_changed(&mut self,selected:Option<&QuotaTarget>) {
        if self.scope.as_ref().is_some_and(|s|Some(&s.target)!=selected) { self.close(); }
    }
    fn install(&mut self,policy:QuotaSnapshot) {
        self.zero_confirmation=None;
        self.fields=policy.manual().0.map(|v|v.map(|n|n.to_string()).unwrap_or_default());
        self.stage=Stage::Ready; self.policy=Some(policy);
    }
    pub(crate) fn finish_read(&mut self,ticket:&ReadTicket,result:Result<QuotaSnapshot,QuotaError>) -> bool {
        if self.stage!=Stage::Loading || !self.same(&ticket.scope) { return false; }
        match result {
            Ok(policy) if policy.target()==&ticket.scope.target => self.install(policy),
            Ok(_) => {self.stage=Stage::Unavailable;self.error=Some(QuotaError::InvalidResponse);},
            Err(e) => {self.stage=Stage::Unavailable;self.error=Some(e);},
        }
        true
    }
    pub(crate) fn editable(&self) -> bool { self.stage==Stage::Ready && self.policy.as_ref().is_some_and(QuotaSnapshot::editable) }
    pub(crate) fn policy(&self) -> Option<&QuotaSnapshot> { self.policy.as_ref() }
    pub(crate) fn fields(&self) -> &[String;4] { &self.fields }
    pub(crate) fn error(&self) -> Option<QuotaError> { self.error }
    pub(crate) fn outcome(&self) -> Option<QuotaOutcome> { self.outcome }
    pub(crate) fn set_field(&mut self,axis:usize,value:String) -> bool {
        if !self.editable() || axis>=4 { return false; }
        if self.fields[axis]!=value { self.fields[axis]=value; self.zero_confirmation=None; } self.error=None;self.outcome=None;self.write_error=None;true
    }
    pub(crate) fn draft(&self) -> Result<ManualLimits,QuotaError> {
        let mut wanted=[None;4];
        for (i,text) in self.fields.iter().enumerate() {
            let text=text.trim();
            if text.is_empty() { continue; }
            if !text.bytes().all(|b|b.is_ascii_digit()) { return Err(QuotaError::InvalidDraft); }
            wanted[i]=Some(text.parse::<u32>().map_err(|_|QuotaError::InvalidDraft)?);
        }
        Ok(ManualLimits(wanted))
    }
    /// Use for Save enablement. Zero confirmation is a separate user action.
    pub(crate) fn can_apply(&self) -> bool {
        self.editable() && self.draft().ok().is_some_and(|wanted|self.policy.as_ref().is_some_and(|p|p.manual()!=wanted))
    }
    fn confirmation(&self) -> Option<Confirmation> {
        if !self.can_apply() { return None; }
        let draft=self.draft().ok()?;
        if !draft.0.contains(&Some(0)) { return None; }
        Some(Confirmation { scope:self.scope.clone()?,revision:self.policy.as_ref()?.revision().map(str::to_owned),draft })
    }
    pub(crate) fn confirm_zero(&mut self, checked:bool) {
        self.zero_confirmation=if checked {self.confirmation()}else{None};
    }
    #[cfg(test)]
    pub(crate) fn zero_confirmed_for_test(&self)->bool{self.zero_confirmed()}
    fn zero_confirmed(&self) -> bool { self.confirmation().is_some_and(|current|self.zero_confirmation.as_ref()==Some(&current)) }
    #[cfg(test)]
    pub(crate) fn apply_for_test(&mut self)->Result<WriteTicket,QuotaError>{self.apply()}
    fn apply(&mut self) -> Result<WriteTicket,QuotaError> {
        if !self.editable() { return Err(QuotaError::NotEditable); }
        let wanted=self.draft()?;
        let before=self.policy.clone().ok_or(QuotaError::NotEditable)?;
        if before.manual()==wanted { return Err(QuotaError::Unchanged); }
        let confirmed_zero=self.zero_confirmed();
        if wanted.0.contains(&Some(0)) && !confirmed_zero { return Err(QuotaError::ZeroConfirmation); }
        let target=self.scope.as_ref().ok_or(QuotaError::NotEditable)?.target.clone();
        // Every write also gets a fresh operation generation, so even a
        // duplicate completion from an earlier write on the same modal cannot
        // install a stale policy after a new write starts.
        self.epoch=self.epoch.checked_add(1).ok_or(QuotaError::NotEditable)?;
        let scope=Scope { epoch:self.epoch,target };
        self.scope=Some(scope.clone());
        self.stage=Stage::Saving; self.error=None;self.outcome=None;self.write_error=None;self.zero_confirmation=None;
        Ok(WriteTicket { scope,before,wanted,confirmed_zero })
    }
    pub(crate) fn finish_write(&mut self,completion:&WriteCompletion,result:Result<QuotaWriteResult,QuotaError>) -> bool {
        if self.stage!=Stage::Saving || !self.same(&completion.scope) { return false; }
        self.policy=None; self.stage=Stage::Unavailable;
        self.fields=std::array::from_fn(|_|String::new());
        match result {
            Err(e)=>self.error=Some(e),
            Ok(r)=>{
                if r.write.as_ref().is_ok_and(|p|p.target()!=&completion.scope.target)
                    || r.observed.as_ref().is_ok_and(|p|p.target()!=&completion.scope.target) {
                    self.error=Some(QuotaError::InvalidResponse);return true;
                }
                self.outcome=Some(r.outcome(completion.wanted));
                self.write_error=r.write.as_ref().err().copied();
                // Only independently verified readback can re-enable edits.
                match r.observed {
                    Ok(policy)=>self.install(policy),
                    Err(e)=>self.error=Some(e),
                }
            }
        }
        true
    }
}


// The production coordinator derives VerifiedRuntime only from an exact
// validated policy returned by the strict management client. No network
// action or compatibility fallback exists in render().
#[derive(Clone,Copy)]
pub(crate) enum QuotaEditorAccess {
    Dormant,
    VerifiedRuntime,
    #[cfg(test)]
    VerifiedFixture,
}
impl QuotaEditorAccess {
    fn verified(self)->bool {
        match self { Self::Dormant=>false, Self::VerifiedRuntime=>true, #[cfg(test)] Self::VerifiedFixture=>true }
    }
}
fn tr(zh:&'static str,en:&'static str)->&'static str {
    if crate::kernel::i18n::is_zh() {zh}else{en}
}
fn limit_text<T:std::fmt::Display>(limit:Option<T>)->String {
    limit.map(|v|v.to_string()).unwrap_or_else(||"—".into())
}
fn manual_text(limit:Option<u32>)->String {
    limit.map(|v|v.to_string()).unwrap_or_else(||tr("继承","Inherit").into())
}
fn source_text(source:Option<QuotaSource>)->&'static str {
    match source {
        Some(QuotaSource::Configured)=>tr("配置","Configured"),
        Some(QuotaSource::Official)=>tr("官方","Official"),
        Some(QuotaSource::Header)=>tr("响应头","Header"),
        Some(QuotaSource::ProviderDefault)=>tr("渠道默认","Provider default"),
        None=>"—",
    }
}
fn hold_text(reason:QuotaHoldReason)->&'static str {
    match reason {
        QuotaHoldReason::AccountingBusy=>tr("记账繁忙，暂不可编辑","Accounting busy; editing unavailable"),
        QuotaHoldReason::Restoring=>tr("记账恢复待完成","Accounting restore pending"),
        QuotaHoldReason::StoreUnavailable=>tr("配额策略存储不可用","Quota policy store unavailable"),
    }
}
fn error_text(error:QuotaError)->&'static str {
    match error {
        QuotaError::InvalidTarget=>tr("目标无效","Invalid target"),
        QuotaError::InvalidResponse=>tr("响应证据无效","Invalid response evidence"),
        QuotaError::UnsupportedOrMissing=>tr("不支持或目标不存在","Unsupported or target not found"),
        QuotaError::Unauthorized=>tr("管理授权失败","Management authorization failed"),
        QuotaError::Conflict=>tr("策略已变更，请重新读取","Policy changed; reload"),
        QuotaError::Busy=>tr("服务繁忙","Service busy"),
        QuotaError::Rejected=>tr("请求被拒绝","Request rejected"),
        QuotaError::Transport=>tr("连接失败","Connection failed"),
        QuotaError::NotEditable=>tr("暂不可编辑","Editing unavailable"),
        QuotaError::Unchanged=>tr("策略未改变","No policy change"),
        QuotaError::InvalidDraft=>tr("请输入 0 至 4294967295 的整数或留空","Enter integer 0–4294967295 or leave blank"),
        QuotaError::ZeroConfirmation=>tr("零上限将阻止新的派发，必须确认","Zero cap blocks new dispatches; confirm"),
    }
}
fn outcome_text(outcome:QuotaOutcome)->&'static str {
    match outcome {
        QuotaOutcome::SavedReadBack=>tr("已持久化且独立回读一致","Persisted and independently read back"),
        QuotaOutcome::SavedReadbackUnconfirmed=>tr("保存已应答，回读未确认","Save acknowledged; readback unconfirmed"),
        QuotaOutcome::ChangedAfterSave=>tr("保存后策略又发生变化","Policy changed after save"),
        QuotaOutcome::CurrentMatchesWithoutAck=>tr("当前策略匹配，未取得保存应答","Current policy matches; acknowledgement unavailable"),
        QuotaOutcome::NotAcknowledged=>tr("保存未获确认","Save not acknowledged"),
        QuotaOutcome::OutcomeUnknown=>tr("保存结果未知","Save outcome unknown"),
    }
}
// Actual response bounds are returned for the RawInput acceptance harness;
// not inferred from painted text or fabricated click coordinates.
pub(crate) struct QuotaEditorFrame {
    pub(crate) write:Option<WriteTicket>,
    fields:[Option<egui::Rect>;4],
    field_bounds:[Option<egui::Rect>;4],
    scroll_view:Option<egui::Rect>,
    evidence_toggle:[Option<egui::Rect>;4],
    confirm:Option<egui::Rect>,
    confirm_bounds:Option<egui::Rect>,
    apply:Option<egui::Rect>,
    apply_bounds:Option<egui::Rect>,
    #[cfg(test)]
    used_bounds:[Option<egui::Rect>;4],
    #[cfg(test)]
    required_digit_widths:[f32;2],
}
#[cfg(test)]
impl QuotaEditorFrame {
    pub(crate) fn apply_for_test_rect(&self)->Option<egui::Rect>{self.apply}
    pub(crate) fn geometry_for_test(&self)->([Option<egui::Rect>;4],Option<egui::Rect>,Option<egui::Rect>,Option<egui::Rect>,[Option<egui::Rect>;4],[f32;2]){
        (self.field_bounds,self.scroll_view,self.confirm_bounds,self.apply_bounds,self.used_bounds,self.required_digit_widths)
    }
}
impl Default for QuotaEditorFrame {
    fn default()->Self {Self {write:None,fields:[None;4],field_bounds:[None;4],scroll_view:None,evidence_toggle:[None;4],confirm:None,confirm_bounds:None,apply:None,apply_bounds:None,
        #[cfg(test)] used_bounds:[None;4],#[cfg(test)] required_digit_widths:[0.0;2]}}
}
pub(crate) fn render(ui:&mut egui::Ui,state:&mut QuotaEditorState,access:QuotaEditorAccess)->QuotaEditorFrame {
    let mut frame=QuotaEditorFrame::default();
    if ui.input(|input|input.key_pressed(egui::Key::Escape)) {
        // Close before rendering any activatable control. The containing modal
        // may also close; a simultaneous Enter can never generate a ticket.
        state.close();
        return frame;
    }
    let editable=access.verified()&&state.editable();
    // Reserve enough for both potential validation and zero confirmation,
    // even when a keystroke inside the body changes the draft this frame.
    // Measure wrapped labels with the actual current font and width.
    let body_font=egui::TextStyle::Body.resolve(ui.style());
    let gap=ui.spacing().item_spacing.y;
    let button_h=ui.spacing().interact_size.y.max(ui.text_style_height(&egui::TextStyle::Button));
    let measure=|s:&str,indent:f32|ui.painter().layout(s.to_owned(),body_font.clone(),
        ui.visuals().text_color(),(ui.available_width()-indent).max(20.0)).size().y;
    let footer=if editable {
        button_h + 4.0*gap + 8.0
            + measure(error_text(QuotaError::InvalidDraft),0.0)
            + measure(tr("确认此草稿含零上限，将阻止新的派发","Confirm this draft has a zero cap that blocks new dispatches"),
                ui.spacing().icon_width+ui.spacing().icon_spacing+8.0).max(button_h)
    } else {button_h+gap*2.0+8.0};
    let body_height=(ui.available_height()-footer).max(24.0);
    use egui::containers::scroll_area::ScrollSource;
    let scroll_source=if ui.input(|i|i.has_touch_screen()){ScrollSource::ALL}
        else{ScrollSource::SCROLL_BAR|ScrollSource::MOUSE_WHEEL};
    // Header, status and every evidence row share this one clipped viewport.
    // Never place a second unbounded grid underneath the fixed Apply footer.
    let scroll=egui::ScrollArea::vertical().id_salt("quota_editor_body")
        .max_height(body_height).min_scrolled_height(0.0).auto_shrink([false,false])
        .scroll_source(scroll_source).show(ui,|ui| {
        ui.heading(tr("Key 配额策略","Key quota policy"));
        // No secret, edit token, raw backend error, or credential is painted.
        if let Some(scope)=&state.scope {
            ui.horizontal_wrapped(|ui| {
                ui.label(scope.target.provider());
                ui.monospace(scope.target.fingerprint());
            });
        }
        if !access.verified() {
            ui.label(tr("管理接口尚未验证，编辑未启用","Management endpoint not verified; editing disabled"));
        }
        if let Some(outcome)=state.outcome() {ui.label(outcome_text(outcome));}
        if let Some(error)=state.write_error {ui.label(error_text(error));}
        if let Some(error)=state.error() {ui.label(error_text(error));}
        let Some(policy)=state.policy().cloned() else {
            ui.label(if state.stage==Stage::Loading {tr("正在读取","Reading")} else if state.stage==Stage::Saving {
                tr("正在保存并独立回读","Saving and independently reading back")
            } else {tr("配额证据未知","Quota evidence unknown")});
            return;
        };
        if let Some(reason)=policy.hold_reason() {ui.label(hold_text(reason));}
        ui.label(tr("留空 = 继承；0 = 硬上限。— = 无已报告证据，不等于零。","Blank = inherit; 0 = hard cap. — = no reported evidence, not zero."));
        if state.stage==Stage::Saving {ui.label(tr("正在保存并独立回读","Saving and independently reading back"));}
        let axes=policy.axes();
        let digit_w=ui.painter().layout_no_wrap(u64::MAX.to_string(),egui::FontId::monospace(12.0),ui.visuals().text_color()).size().x;
        if ui.available_width()<760.0_f32.max(136.0+4.0*(digit_w+2.0)+40.0) {
        for (i,name) in ["RPM","TPM","RPD","TPD"].into_iter().enumerate() {
            ui.push_id(("quota_axis",i),|ui| {
                ui.strong(name);
                let mut value=state.fields()[i].clone();
                let width=(ui.available_width()-14.0).max(20.0);
                let resp=ui.add_enabled(editable,egui::TextEdit::singleline(&mut value)
                    .id_salt("quota_manual").desired_width(width).hint_text(tr("继承","Inherit")).char_limit(32));
                frame.fields[i]=Some(resp.interact_rect);
                frame.field_bounds[i]=Some(resp.rect);
                if resp.changed(){state.set_field(i,value);}
                let a=axes[i];
                ui.horizontal_wrapped(|ui| {
                    ui.label(tr("当前手动","Current manual"));ui.monospace(manual_text(a.manual_limit));
                    ui.label(tr("有效上限","Effective cap"));ui.monospace(limit_text(a.effective_limit));
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label(tr("已用量","Used"));ui.monospace(limit_text(a.used));
                });
                let detail=egui::CollapsingHeader::new(tr("来源证据","Source evidence")).id_salt("quota_source_details").default_open(false)
                    .show(ui,|ui| {
                        for (label,value) in [
                            (tr("原配置","YAML configured"),limit_text(a.yaml_configured_limit)),
                            (tr("生效配置","Configured"),limit_text(a.configured_limit)),
                            (tr("官方上限","Official"),limit_text(a.official_limit)),
                            (tr("响应头上限","Header"),limit_text(a.header_limit)),
                            (tr("渠道默认","Provider default"),limit_text(a.provider_default_limit)),
                            (tr("有效来源","Effective source"),source_text(a.effective_source).into()),
                        ] {
                            ui.horizontal_wrapped(|ui|{ui.label(label);ui.monospace(value);});
                        }
                    });
                frame.evidence_toggle[i]=Some(detail.header_response.interact_rect);
                ui.separator();
            });
        }
        } else {
            // Explicit cell widths, independent of egui::Grid's prior-frame
            // measurements. Spend the available modal width, not a fixed
            // 40 px input or capped columns leaving the inspector half empty.
            let label_w=136.0;
            let spacing=8.0;
            let value_w=((ui.available_width()-label_w-4.0*spacing-8.0)/4.0).max(40.0);
            fn cell<R>(ui:&mut egui::Ui,w:f32,add:impl FnOnce(&mut egui::Ui)->R)->R {
                ui.allocate_ui_with_layout(egui::vec2(w,ui.spacing().interact_size.y),
                    egui::Layout::top_down(egui::Align::Min),|ui|{
                        ui.set_width(w);
                        add(ui)
                    }).inner
            }
            fn row(ui:&mut egui::Ui,label:&str,values:[String;4],label_w:f32,value_w:f32)->[egui::Rect;4] {
                ui.horizontal(|ui|{
                    ui.spacing_mut().item_spacing.x=8.0;
                    cell(ui,label_w,|ui|{ui.label(label);});
                    values.map(|value|cell(ui,value_w,|ui|ui.label(egui::RichText::new(value).monospace().size(12.0)).rect))
                }).inner
            }
            row(ui,tr("配额轴","Quota axis"),["RPM","TPM","RPD","TPD"].map(str::to_owned),label_w,value_w);
            ui.horizontal(|ui|{
                ui.spacing_mut().item_spacing.x=spacing;
                cell(ui,label_w,|ui|{ui.label(tr("手动草稿","Manual draft"));});
                for i in 0..4 {
                    let mut value=state.fields()[i].clone();
                    let resp=cell(ui,value_w,|ui|ui.add_enabled_ui(editable,|ui|{
                        ui.add_sized(egui::vec2(value_w,ui.spacing().interact_size.y),
                            egui::TextEdit::singleline(&mut value).id_salt(("quota_manual",i))
                            .font(egui::FontId::monospace(12.0))
                            .desired_width((value_w-14.0).max(20.0))
                            .hint_text(tr("继承","Inherit")).char_limit(32))
                    }).inner);
                    frame.fields[i]=Some(resp.interact_rect);
                    frame.field_bounds[i]=Some(resp.rect);
                    if resp.changed() {state.set_field(i,value);}
                }
            });
            row(ui,tr("当前手动值","Current manual"),axes.map(|a|manual_text(a.manual_limit)),label_w,value_w);
            let evidence=[
                (tr("原配置","YAML configured"),axes.map(|a|a.yaml_configured_limit)),
                (tr("生效配置","Configured"),axes.map(|a|a.configured_limit)),
                (tr("官方上限","Official"),axes.map(|a|a.official_limit)),
                (tr("响应头上限","Header"),axes.map(|a|a.header_limit)),
                (tr("渠道默认","Provider default"),axes.map(|a|a.provider_default_limit)),
                (tr("有效上限","Effective cap"),axes.map(|a|a.effective_limit)),
            ];
            for (label,values) in evidence {
                row(ui,label,values.map(limit_text),label_w,value_w);
            }
            row(ui,tr("有效来源","Effective source"),axes.map(|a|source_text(a.effective_source).to_owned()),label_w,value_w);
            let _used=row(ui,tr("已用量","Used"),axes.map(|a|limit_text(a.used)),label_w,value_w);
            #[cfg(test)]
            {
                frame.used_bounds=_used.map(Some);
                frame.required_digit_widths=[u32::MAX.to_string(),u64::MAX.to_string()].map(|value|{
                    ui.painter().layout_no_wrap(value,egui::FontId::monospace(12.0),ui.visuals().text_color()).size().x
                });
            }
        }
    });
    frame.scroll_view=Some(scroll.inner_rect);
    // A loading/unavailable body has no policy and therefore no Apply;
    // the shell's Reload and Close remain reachable.
    if state.policy().is_none(){return frame;}
    if editable && state.draft().is_err() {ui.label(error_text(QuotaError::InvalidDraft));}
    let needs_zero=state.confirmation().is_some();
    if needs_zero {
        let mut checked=state.zero_confirmed();
        let resp=ui.add_enabled(editable,egui::Checkbox::new(&mut checked,tr("确认此草稿含零上限，将阻止新的派发","Confirm this draft has a zero cap that blocks new dispatches")));
        frame.confirm=Some(resp.interact_rect);
        frame.confirm_bounds=Some(resp.rect);
        if resp.changed(){state.confirm_zero(checked);}
    }
    let resp=ui.add_enabled(editable&&state.can_apply()&&(!needs_zero||state.zero_confirmed()),egui::Button::new(tr("应用配额","Apply quota")));
    frame.apply=Some(resp.interact_rect);
    frame.apply_bounds=Some(resp.rect);
    if resp.clicked() && !ui.input(|input|input.key_pressed(egui::Key::Tab)) {
        match state.apply(){Ok(ticket)=>frame.write=Some(ticket),Err(e)=>state.error=Some(e)}
    }
    frame
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kernel::gateway::key_quota::fixtures::*;
    fn target(name:&str) -> QuotaTarget { QuotaTarget::new("http://127.0.0.1:9000",name,ID).unwrap() }
    fn frame(state:&mut QuotaEditorState,ctx:&egui::Context,extent:egui::Vec2,events:Vec<egui::Event>,access:QuotaEditorAccess)->QuotaEditorFrame {
        let mut form=None;
        let _=ctx.run_ui(egui::RawInput {
            screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,extent)),
            events,..Default::default()
        },|ui| {form=Some(render(ui,state,access));});
        form.unwrap()
    }
    fn click(state:&mut QuotaEditorState,ctx:&egui::Context,extent:egui::Vec2,rect:egui::Rect,access:QuotaEditorAccess)->QuotaEditorFrame {
        let pos=rect.center();
        let pointer=|pressed|egui::Event::PointerButton{pos,pressed,button:egui::PointerButton::Primary,modifiers:egui::Modifiers::NONE};
        let _=frame(state,ctx,extent,vec![egui::Event::PointerMoved(pos)],access);
        assert!(frame(state,ctx,extent,vec![pointer(true)],access).write.is_none());
        frame(state,ctx,extent,vec![pointer(false)],access)
    }
    #[test]
    fn actual_quota_widget_narrow_and_wide_requires_explicit_current_draft_confirmation() {
        for extent in [egui::vec2(900.0,560.0),egui::vec2(1600.0,1000.0)] {
            let ctx=egui::Context::default();
            crate::theme::apply_light(&ctx);
            let access=QuotaEditorAccess::VerifiedFixture;
            let t=target("fixture-quota");let mut state=QuotaEditorState::default();
            let r=state.open(t.clone()).unwrap();
            let unknown=snapshot(&t,None,ManualLimits::default(),true);
            assert!(unknown.axes()[0].effective_limit.is_none());
            assert_eq!(limit_text(unknown.axes()[0].used),"—");
            assert_ne!(manual_text(None),limit_text::<u32>(None));
            state.finish_read(&r,Ok(unknown));
            let _=frame(&mut state,&ctx,extent,vec![],access);
            let a=frame(&mut state,&ctx,extent,vec![],access);
            let viewport=egui::Rect::from_min_size(egui::Pos2::ZERO,extent);
            for rect in a.fields.into_iter().flatten().chain(a.apply) {
                assert!(rect.is_positive()&&viewport.contains_rect(rect),"control not fully visible: {rect:?}");
            }
            let f=click(&mut state,&ctx,extent,a.fields[0].unwrap(),access);
            assert!(f.write.is_none());
            let f=frame(&mut state,&ctx,extent,vec![egui::Event::Text("0".into())],access);
            assert_eq!(state.draft().unwrap(),ManualLimits([Some(0),None,None,None]));
            assert!(f.write.is_none());
            let f=frame(&mut state,&ctx,extent,vec![],access);
            assert!(click(&mut state,&ctx,extent,f.apply.unwrap(),access).write.is_none());
            let f=frame(&mut state,&ctx,extent,vec![],access);
            assert!(viewport.contains_rect(f.confirm.unwrap()));
            assert!(click(&mut state,&ctx,extent,f.confirm.unwrap(),access).write.is_none());
            assert!(state.zero_confirmed());
            let f=frame(&mut state,&ctx,extent,vec![],access);
            click(&mut state,&ctx,extent,f.fields[1].unwrap(),access);
            assert!(frame(&mut state,&ctx,extent,vec![egui::Event::Text("12".into())],access).write.is_none());
            assert_eq!(state.draft().unwrap(),ManualLimits([Some(0),Some(12),None,None]));
            assert!(!state.zero_confirmed());
            let f=frame(&mut state,&ctx,extent,vec![],access);
            assert!(click(&mut state,&ctx,extent,f.apply.unwrap(),access).write.is_none());
            let f=frame(&mut state,&ctx,extent,vec![],access);
            click(&mut state,&ctx,extent,f.confirm.unwrap(),access);
            assert!(state.zero_confirmed());
            let f=frame(&mut state,&ctx,extent,vec![],access);
            let ticket=click(&mut state,&ctx,extent,f.apply.unwrap(),access).write.expect("explicit apply");
            assert_eq!(ticket.wanted,ManualLimits([Some(0),Some(12),None,None]));
            assert!(ticket.confirmed_zero);
            assert!(!state.editable());
            // Never execute this synthetic ticket; no real config/server involved.
            state.target_changed(Some(&target("other")));
            assert!(state.policy().is_none());
            assert!(!state.finish_write(&ticket.completion(),Err(QuotaError::Transport)));
        }
    }
    #[test]
    fn actual_c60_detail_rail_scrolls_four_axes_and_esc_tab_cannot_dispatch() {
        for (screen,size) in [(egui::vec2(900.0,560.0),egui::vec2(262.0,400.0)),
                              (egui::vec2(1600.0,1000.0),egui::vec2(332.0,800.0))] {
            let ctx=egui::Context::default();crate::theme::apply_light(&ctx);
            let rail=egui::Rect::from_min_size(egui::pos2(screen.x-size.x-12.0,80.0),size);
            let access=QuotaEditorAccess::VerifiedFixture;
            let t=target("rail-fixture");let mut state=QuotaEditorState::default();
            let r=state.open(t.clone()).unwrap();
            state.finish_read(&r,Ok(snapshot(&t,None,ManualLimits::default(),true)));
            let draw=|state:&mut QuotaEditorState,events:Vec<egui::Event>| {
                let mut result=None;
                let _=ctx.run_ui(egui::RawInput{screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,screen)),
                    events,..Default::default()},|ui|{
                    let mut child=ui.new_child(egui::UiBuilder::new().id_salt("actual-c60-detail-rail").max_rect(rail)
                        .layout(egui::Layout::top_down(egui::Align::Min)));
                    child.set_clip_rect(rail);
                    result=Some(render(&mut child,state,access));
                });
                result.unwrap()
            };
            let click=|state:&mut QuotaEditorState,rect:egui::Rect| {
                assert!(rail.contains_rect(rect)&&rect.is_positive(),"unreachable rail control {rect:?}");
                let p=rect.center();
                let pointer=|pressed|egui::Event::PointerButton{pos:p,pressed,button:egui::PointerButton::Primary,modifiers:egui::Modifiers::NONE};
                assert!(draw(state,vec![egui::Event::PointerMoved(p)]).write.is_none());
                assert!(draw(state,vec![pointer(true)]).write.is_none());
                draw(state,vec![pointer(false)])
            };
            let _=draw(&mut state,vec![]);
            let first=draw(&mut state,vec![]);
            let view=first.scroll_view.expect("rail must use bounded native scrolling");
            assert!(rail.contains_rect(view),"scroll viewport outside rail {view:?}");
            assert!(rail.contains_rect(first.apply_bounds.unwrap()),"Apply not reachable in rail");
            for rect in first.field_bounds.into_iter().flatten() {
                assert!(rect.left()>=rail.left()-0.5&&rect.right()<=rail.right()+0.5,"horizontal field overflow {rect:?} vs {rail:?}");
            }
            assert!(view.contains_rect(first.field_bounds[0].unwrap()));
            assert!(click(&mut state,first.fields[0].unwrap()).write.is_none());
            assert!(draw(&mut state,vec![egui::Event::Text("0".into())]).write.is_none());
            let top=draw(&mut state,vec![]);
            assert_eq!(state.draft().unwrap().0[0],Some(0));
            assert!(rail.contains_rect(top.confirm_bounds.unwrap())&&rail.contains_rect(top.apply_bounds.unwrap()),"zero controls not reachable");
            let view=top.scroll_view.unwrap();
            let wheel=|phase,delta|egui::Event::MouseWheel{unit:egui::MouseWheelUnit::Point,
                delta,phase,modifiers:egui::Modifiers::NONE};
            // Expand first source evidence via exact widget response; this
            // forces genuine scroll on both heights, not a faux full-width UI.
            assert!(click(&mut state,top.evidence_toggle[0].unwrap()).write.is_none());
            for _ in 0..20 {draw(&mut state,vec![]);}
            let mut expanded=draw(&mut state,vec![]);
            assert!(expanded.field_bounds[1].unwrap().top()>top.field_bounds[1].unwrap().top(),
                "source evidence did not expand in native renderer");
            // The taller rail can contain the initial expansion; expand the
            // second axis too so the wheel must really move its content.
            if size.y>500.0 {
                assert!(expanded.scroll_view.unwrap().contains_rect(expanded.evidence_toggle[1].unwrap()));
                click(&mut state,expanded.evidence_toggle[1].unwrap());
                for _ in 0..20 {draw(&mut state,vec![]);}
                expanded=draw(&mut state,vec![]);
            }
            draw(&mut state,vec![egui::Event::PointerMoved(view.center()),
                wheel(egui::TouchPhase::Start,egui::Vec2::ZERO),
                wheel(egui::TouchPhase::Move,egui::vec2(0.0,-4000.0))]);
            draw(&mut state,vec![wheel(egui::TouchPhase::End,egui::Vec2::ZERO)]);
            for _ in 0..16 {draw(&mut state,vec![]);}
            let last=draw(&mut state,vec![]);
            let view=last.scroll_view.unwrap();
            assert!(view.contains_rect(last.field_bounds[3].unwrap()),"last TPD field unreachable in {size:?}: {:?} vs {view:?}",last.field_bounds[3]);
            assert!(last.field_bounds[0].unwrap().top()+1.0<expanded.field_bounds[0].unwrap().top(),
                "wheel did not actually move narrow rail content");
            assert!(rail.contains_rect(last.apply_bounds.unwrap())&&rail.contains_rect(last.confirm_bounds.unwrap()));
            click(&mut state,last.fields[3].unwrap());
            assert!(draw(&mut state,vec![egui::Event::Text("15".into())]).write.is_none());
            assert_eq!(state.draft().unwrap().0[3],Some(15));
            let f=draw(&mut state,vec![]);
            click(&mut state,f.confirm.unwrap());
            assert!(state.zero_confirmed());
            let key=|key,pressed|egui::Event::Key{key,physical_key:None,pressed,repeat:false,modifiers:egui::Modifiers::NONE};
            assert!(draw(&mut state,vec![key(egui::Key::Tab,true),key(egui::Key::Tab,false)]).write.is_none());
            assert!(draw(&mut state,vec![key(egui::Key::Enter,true),key(egui::Key::Escape,true)]).write.is_none());
            assert!(state.policy().is_none()&&!state.editable(),"Escape must invalidate editor");
        }
    }
    #[test]
    fn actual_widget_dormant_and_readonly_cannot_emit_write_ticket() {
        let ctx=egui::Context::default();let extent=egui::vec2(900.0,560.0);
        let t=target("fixture");let mut state=QuotaEditorState::default();
        for (access,editable) in [(QuotaEditorAccess::Dormant,true),(QuotaEditorAccess::VerifiedFixture,false)] {
            let r=state.open(t.clone()).unwrap();state.finish_read(&r,Ok(snapshot(&t,None,ManualLimits::default(),editable)));
            let _=frame(&mut state,&ctx,extent,vec![],access);
            let f=frame(&mut state,&ctx,extent,vec![],access);
            click(&mut state,&ctx,extent,f.fields[0].unwrap(),access);
            assert!(frame(&mut state,&ctx,extent,vec![egui::Event::Text("5".into())],access).write.is_none());
            assert_eq!(state.fields()[0],"");
            let f=frame(&mut state,&ctx,extent,vec![],access);
            assert!(click(&mut state,&ctx,extent,f.apply.unwrap(),access).write.is_none());
        }
    }
    #[test]
    fn editing_requires_exact_verified_read_and_explicit_zero_confirmation() {
        let t=target("a");let mut ui=QuotaEditorState::default();
        let read=ui.open(t.clone()).unwrap();assert!(!ui.editable());assert!(!ui.set_field(0,"5".into()));
        assert!(ui.finish_read(&read,Ok(snapshot(&t,None,ManualLimits::default(),false))));assert!(!ui.editable());
        let read=ui.open(t.clone()).unwrap();assert!(ui.finish_read(&read,Ok(snapshot(&t,None,ManualLimits::default(),true))));
        assert!(ui.editable());assert!(!ui.can_apply());
        for invalid in ["-1","1.5","4294967296","5k","+1"] {ui.set_field(0,invalid.into());assert!(!ui.can_apply());assert!(matches!(ui.apply(),Err(QuotaError::InvalidDraft)));}
        ui.set_field(0,"0".into());ui.set_field(1,"4294967295".into());ui.set_field(2," ".into());
        assert_eq!(ui.draft().unwrap(),ManualLimits([Some(0),Some(u32::MAX),None,None]));
        assert!(matches!(ui.apply(),Err(QuotaError::ZeroConfirmation)));
        ui.confirm_zero(true);
        ui.set_field(1,"1".into());
        assert!(matches!(ui.apply(),Err(QuotaError::ZeroConfirmation)));
        ui.confirm_zero(true);
        let _ticket=ui.apply().unwrap();assert!(!ui.editable());assert!(matches!(ui.apply(),Err(QuotaError::NotEditable)));
        ui.close();assert!(!ui.editable());assert!(ui.policy().is_none());
    }
    #[test]
    fn late_reads_and_writes_cannot_cross_identity_or_operation_epoch() {
        let a=target("a");let b=target("b");let mut ui=QuotaEditorState::default();
        let first=ui.open(a.clone()).unwrap();let second=ui.open(b.clone()).unwrap();
        assert!(!ui.finish_read(&first,Ok(snapshot(&a,None,ManualLimits::default(),true))));
        assert!(ui.finish_read(&second,Ok(snapshot(&b,None,ManualLimits::default(),true))));
        ui.set_field(0,"5".into());let w=ui.apply().unwrap();let done=w.completion();let duplicate=w.completion();
        let set=ManualLimits([Some(5),None,None,None]);
        assert!(ui.finish_write(&done,Ok(QuotaWriteResult{write:Err(QuotaError::Transport),observed:Ok(snapshot(&b,Some(REV),set,true))})));
        assert_eq!(ui.outcome(),Some(QuotaOutcome::CurrentMatchesWithoutAck));assert_eq!(ui.write_error,Some(QuotaError::Transport));assert!(ui.editable());
        ui.set_field(0,"6".into());let next=ui.apply().unwrap();let next_done=next.completion();
        assert!(!ui.finish_write(&duplicate,Ok(QuotaWriteResult{write:Err(QuotaError::Transport),observed:Ok(snapshot(&b,Some(REV),set,true))})));
        let read=ui.open(a.clone()).unwrap();
        assert!(!ui.finish_write(&next_done,Err(QuotaError::Transport)));
        assert!(ui.finish_read(&read,Ok(snapshot(&a,None,ManualLimits::default(),true))));
        ui.target_changed(Some(&b));assert!(ui.policy().is_none()&&!ui.editable());
    }
    #[test]
    fn acknowledgement_alone_cannot_reenable_controls() {
        let t=target("a");let mut ui=QuotaEditorState::default();
        let r=ui.open(t.clone()).unwrap();ui.finish_read(&r,Ok(snapshot(&t,None,ManualLimits::default(),true)));
        ui.set_field(0,"5".into());let w=ui.apply().unwrap();let done=w.completion();
        let set=ManualLimits([Some(5),None,None,None]);
        assert!(ui.finish_write(&done,Ok(QuotaWriteResult{write:Ok(snapshot(&t,Some(REV),set,true)),observed:Err(QuotaError::Transport)})));
        assert_eq!(ui.outcome(),Some(QuotaOutcome::SavedReadbackUnconfirmed));assert!(!ui.editable());assert!(ui.policy().is_none());
    }
}
