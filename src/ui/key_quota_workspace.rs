//! Exact runtime selection and independent asynchronous quota dispatch.
//! No local config/files, plaintext keys, implicit write, or retry path.
use crate::gateway::{Cmd, Snapshot};
use crate::kernel::gateway::key_quota::{QuotaError, QuotaSnapshot, QuotaTarget, QuotaWriteResult};
use crate::ui::key_quota_editor::{self, QuotaEditorAccess, QuotaEditorState, ReadTicket, WriteCompletion, WriteTicket};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};

/// Resolve exact identity in the complete current management snapshot;
/// filtering cannot hide a duplicate provider or fingerprint.
pub(crate) fn exact_target(
    snapshot: &Snapshot, base: &str, provider: &str, fingerprint: &str, connected: bool,
) -> Option<QuotaTarget> {
    if !connected || !snapshot.ok { return None; }
    let mut matches = snapshot.providers.iter().filter(|p| p.name==provider);
    let p = matches.next()?;
    if matches.next().is_some() || !p.keys_reported { return None; }
    let mut keys = p.keys.iter().filter(|k| k.key_id==fingerprint);
    let k = keys.next()?;
    if keys.next().is_some() || k.status=="pending_config" { return None; }
    QuotaTarget::new(base,provider,fingerprint).ok()
}

enum Pending {
    Read { ticket:ReadTicket, rx:Receiver<Result<QuotaSnapshot,QuotaError>> },
    Write { completion:WriteCompletion, rx:Receiver<Result<QuotaWriteResult,QuotaError>> },
}

#[derive(Default)]
pub(crate) struct QuotaWorkspace {
    state:QuotaEditorState,
    target:Option<QuotaTarget>,
    defer_modal:bool,
    // Retain the owning worker until completion even after leaving the page
    // or replacing the App's gateway. A later open cannot race an old PUT.
    pending:Option<Pending>,
}

impl QuotaWorkspace {
    pub(crate) fn target(&self)->Option<&QuotaTarget> { self.target.as_ref() }
    pub(crate) fn busy(&self)->bool {self.pending.is_some()}
    pub(crate) fn close(&mut self) {self.state.close();self.target=None;self.defer_modal=false;}
    pub(crate) fn synchronize(&mut self,selected:Option<&QuotaTarget>) {
        if self.target.as_ref().is_some_and(|current|Some(current)!=selected) {self.close();}
        // A late result is never installed after this invalidation.
        self.state.target_changed(selected);
    }
    fn access(&self)->QuotaEditorAccess {
        match (self.target.as_ref(),self.state.policy()) {
            (Some(target),Some(policy)) if policy.target()==target=>QuotaEditorAccess::VerifiedRuntime,
            _=>QuotaEditorAccess::Dormant,
        }
    }
    pub(crate) fn open(&mut self,target:QuotaTarget,ctx:&egui::Context)->bool {
        if self.start_read(target,ctx) {
            // A button release that opens this modal is not an input for
            // its new controls or backdrop. Mount on the following frame.
            self.defer_modal=true;ctx.request_repaint();true
        } else {false}
    }
    #[cfg(all(windows, feature = "fixture-frame-export", not(test)))]
    fn start_read(&mut self,_target:QuotaTarget,_ctx:&egui::Context)->bool { false }
    #[cfg(not(all(windows, feature = "fixture-frame-export", not(test))))]
    fn start_read(&mut self,target:QuotaTarget,ctx:&egui::Context)->bool {
        if self.busy(){return false;}
        let Some(ticket)=self.state.open(target.clone()) else {self.close();return false;};
        self.target=Some(target);
        let dispatch=ticket.clone();
        let (tx,rx)=mpsc::channel();
        let repaint=ctx.clone();
        if std::thread::Builder::new().spawn(move||{
            let _=tx.send(dispatch.execute());
            repaint.request_repaint();
        }).is_err() {
            self.state.finish_read(&ticket,Err(QuotaError::Transport));
        } else {self.pending=Some(Pending::Read{ticket,rx});}
        true
    }
    #[cfg(all(windows, feature = "fixture-frame-export", not(test)))]
    fn dispatch_write(&mut self,_ticket:WriteTicket,_ctx:&egui::Context) { self.close(); }
    #[cfg(not(all(windows, feature = "fixture-frame-export", not(test))))]
    fn dispatch_write(&mut self,ticket:WriteTicket,ctx:&egui::Context) {
        if self.busy() || self.target.is_none(){return;}
        let completion=ticket.completion();
        let (tx,rx)=mpsc::channel();
        let repaint=ctx.clone();
        if std::thread::Builder::new().spawn(move||{
            // Exactly one explicit PUT and client-owned independent GET.
            let _=tx.send(ticket.execute());
            repaint.request_repaint();
        }).is_err() {
            self.state.finish_write(&completion,Err(QuotaError::Transport));
        } else {self.pending=Some(Pending::Write{completion,rx});}
    }
    /// Caller has already synchronized with current page, endpoint and
    /// snapshot. Return true only for a current completed explicit write;
    /// the ordinary masked runtime snapshot may then be refreshed.
    pub(crate) fn poll(&mut self)->bool {
        let Some(pending)=self.pending.take() else{return false;};
        match pending {
            Pending::Read{ticket,rx}=>match rx.try_recv() {
                Err(TryRecvError::Empty)=>{self.pending=Some(Pending::Read{ticket,rx});false}
                result=>{
                    self.state.finish_read(&ticket,result.unwrap_or(Err(QuotaError::Transport)));
                    false
                }
            },
            Pending::Write{completion,rx}=>match rx.try_recv() {
                Err(TryRecvError::Empty)=>{self.pending=Some(Pending::Write{completion,rx});false}
                result=>self.state.finish_write(&completion,result.unwrap_or(Err(QuotaError::Transport))),
            },
        }
    }
    // Fixed synthetic visual states. All values pass the production strict
    // HTTP-response decoder; no real request and no editable secret is used.
    #[cfg(all(windows, feature = "fixture-frame-export"))]
    pub(crate) fn mount_synthetic_fixture(&mut self,target:QuotaTarget,mode:&str)->bool {
        use crate::kernel::gateway::key_quota::parse_quota_read;
        if target.provider()!="fixture-quota-channel" || target.fingerprint()!="key-0123456789abcdef" {
            return false;
        }
        let editable=matches!(mode,"quota-editable"|"quota-zero");
        if !editable && mode!="quota-readonly" {return false;}
        let axis=|yaml:Option<u32>,manual:Option<u32>,official:Option<u32>,header:Option<u32>,
                  default:Option<u32>,used:Option<u64>| {
            let configured=manual.or(yaml);
            let bounded=[configured,official,header].into_iter().flatten().min();
            let effective=bounded.or(default);
            let src=effective.map(|limit| if configured==Some(limit) {"configured"}
                else if official==Some(limit) {"official"} else if header==Some(limit) {"header"} else {"provider_default"});
            serde_json::json!({"yaml_configured_limit":yaml,"manual_limit":manual,
                "configured_limit":configured,"official_limit":official,"header_limit":header,
                "provider_default_limit":default,"effective_limit":effective,"effective_source":src,"used":used})
        };
        let body=serde_json::json!({
            "contract":"harbor.key-quota.v1","provider":target.provider(),"fingerprint":target.fingerprint(),
            "revision":"9db620f4-6a99-4be8-8e5a-c88eea31ea51",
            "edit_token":editable.then_some("synthetic-only-no-network"),
            "editable":editable,"hold_reason":(!editable).then_some("accounting restore pending"),
            "axes":{
                "rpm":axis(Some(80),Some(37),None,None,None,editable.then_some(12)),
                "tpm":axis(Some(50_000),None,Some(20_000),None,None,editable.then_some(2_345)),
                "rpd":axis(None,None,None,None,Some(1000),editable.then_some(237)),
                "tpd":axis(None,None,None,None,None,None)
            }
        });
        let Ok(bytes)=serde_json::to_vec(&body) else {return false;};
        let Ok(snapshot)=parse_quota_read(&target,&bytes) else {return false;};
        let Some(ticket)=self.state.open(target.clone()) else {return false;};
        self.target=Some(target);self.defer_modal=false;
        if !self.state.finish_read(&ticket,Ok(snapshot)) {return false;}
        // Show an unconfirmed explicit-zero draft, not a fabricated committed cap.
        if mode=="quota-zero" && !self.state.set_field(0,"0".into()) {return false;}
        if mode=="quota-editable" && !self.state.set_field(1,"18000".into()) {return false;}
        self.state.editable()==editable && self.target.is_some()
    }
    pub(crate) fn show_modal(&mut self,ctx:&egui::Context,cmd:&Sender<Cmd>) {
        let was_busy=self.busy();
        if self.poll(){let _=cmd.send(Cmd::Refresh);}
        if was_busy&&!self.busy(){ctx.request_repaint();}
        if !self.state.is_open(){self.close();return;}
        if std::mem::take(&mut self.defer_modal){ctx.request_repaint();return;}
        let Some(target)=self.target.clone() else{self.close();return;};
        let mut close=false;let mut reload=false;let mut write=None;
        let access=self.access();
        let palette=crate::theme::graphite::palette(ctx);
        let modal=egui::Modal::new(egui::Id::new("key_quota_policy_modal"))
            .frame(egui::Frame::new().fill(palette.card)
                .stroke(egui::Stroke::new(1.0,palette.border)).corner_radius(egui::CornerRadius::same(12))
                .inner_margin(egui::Margin::same(12)))
            .show(ctx,|ui|crate::theme::graphite::scope(ui,|ui|{
                let size=ctx.viewport_rect().size();
                let width=(size.x-64.0).clamp(100.0,916.0);
                let height=(size.y-88.0).clamp(108.0,520.0);
                ui.set_width(width);
                // Fixed shell controls below the independently bounded body.
                // The widget scrolls all evidence; Apply remains outside it.
                let shell_footer=ui.spacing().interact_size.y+3.0*ui.spacing().item_spacing.y+12.0;
                let body_height=(height-shell_footer).max(74.0);
                ui.allocate_ui_with_layout(egui::vec2(width,body_height),
                    egui::Layout::top_down(egui::Align::Min),|body|{
                        body.set_max_height(body_height);
                        let frame=key_quota_editor::render(body,&mut self.state,access);
                        #[cfg(test)]
                        body.ctx().data_mut(|data|{
                            data.insert_temp(egui::Id::new("quota-mounted-apply"),frame.apply_for_test_rect());
                            data.insert_temp(egui::Id::new("quota-mounted-geometry"),frame.geometry_for_test());
                        });
                        write=frame.write;
                    });
                ui.separator();
                ui.horizontal_wrapped(|ui|{
                    let r=ui.add_enabled(!self.busy(),egui::Button::new(crate::keys_page::ctl_text(
                        "重新读取（丢弃草稿）","Read again (discard draft)")));
                    let c=ui.button(crate::kernel::i18n::t("关闭"));
                    reload=r.clicked();close=c.clicked();
                    #[cfg(test)]
                    ui.ctx().data_mut(|data|data.insert_temp(egui::Id::new("quota-mounted-shell"),[r.rect,c.rect]));
                });
            }));
        // Close/escape/overlay outrank Apply or Reload in the same frame.
        if close || modal.should_close() || !self.state.is_open() {
            self.close();
        } else if reload {
            // A same-frame Apply cannot also dispatch a mutation.
            let _=self.start_read(target,ctx);
        } else if let Some(ticket)=write {
            self.dispatch_write(ticket,ctx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gateway::{KeyView,ProviderView};
    use crate::kernel::gateway::key_quota::{fixtures::*,ManualLimits,QuotaOutcome};

    #[cfg(all(windows, feature = "fixture-frame-export"))]
    #[test]
    fn fixture_mount_uses_strict_policy_and_distinguishes_drafts_and_hold() {
        let target=QuotaTarget::new("http://127.0.0.1:1","fixture-quota-channel","key-0123456789abcdef").unwrap();
        let mut w=QuotaWorkspace::default();
        assert!(w.mount_synthetic_fixture(target.clone(),"quota-editable"));
        assert_eq!(w.state.draft().unwrap().0,[Some(37),Some(18000),None,None]);
        assert!(w.state.editable()&&w.state.can_apply()&&!w.busy());
        assert!(w.mount_synthetic_fixture(target.clone(),"quota-zero"));
        assert_eq!(w.state.draft().unwrap().0,[Some(0),None,None,None]);
        assert!(matches!(w.state.apply_for_test(),Err(QuotaError::ZeroConfirmation)));
        assert!(w.mount_synthetic_fixture(target,"quota-readonly"));
        assert!(!w.state.editable()&&!w.state.can_apply()&&!w.busy());
        assert!(w.state.policy().unwrap().axes().iter().all(|axis|axis.used.is_none()));
    }

    fn target(base:&str,provider:&str,id:&str)->QuotaTarget {
        QuotaTarget::new(base,provider,id).unwrap()
    }
    fn key()->KeyView {KeyView{key_id:ID.into(),masked:"••••SAME".into(),status:"available".into(),..Default::default()}}
    fn provider()->ProviderView {ProviderView{name:"fixture".into(),keys_reported:true,keys:vec![key()],..Default::default()}}
    fn snapshot_fixture()->Snapshot{Snapshot{ok:true,providers:vec![provider()],..Default::default()}}
    #[test]
    fn complete_snapshot_rejects_duplicate_provider_duplicate_id_and_missing_identity() {
        let mut s=snapshot_fixture();
        let base="http://127.0.0.1:9000";
        assert_eq!(exact_target(&s,base,"fixture",ID,true),Some(target(base,"fixture",ID)));
        assert!(exact_target(&s,base,"fixture","••••SAME",true).is_none());
        assert!(exact_target(&s,"http://example.test:9000","fixture",ID,true).is_none());
        assert!(exact_target(&s,base,"fixture",ID,false).is_none());
        s.providers[0].keys_reported=false;
        assert!(exact_target(&s,base,"fixture",ID,true).is_none());
        s.providers[0].keys_reported=true;
        s.providers[0].keys.push(key());
        assert!(exact_target(&s,base,"fixture",ID,true).is_none());
        s.providers[0].keys.pop();
        s.providers.push(provider());
        assert!(exact_target(&s,base,"fixture",ID,true).is_none());
        s.providers.pop();s.providers[0].keys[0].status="pending_config".into();
        assert!(exact_target(&s,base,"fixture",ID,true).is_none());
    }
    #[test]
    fn late_exact_read_cannot_restore_retired_endpoint_or_key() {
        let a=target("http://127.0.0.1:9000","fixture",ID);
        let b=target("http://127.0.0.1:9001","fixture",ID);
        let mut w=QuotaWorkspace::default();
        let ticket=w.state.open(a.clone()).unwrap();w.target=Some(a.clone());
        let (tx,rx)=mpsc::channel();w.pending=Some(Pending::Read{ticket,rx});
        w.synchronize(Some(&b));assert!(!w.state.is_open());assert!(w.busy());
        assert!(!w.open(b.clone(),&egui::Context::default()));
        assert!(tx.send(Ok(snapshot(&a,None,ManualLimits::default(),true))).is_ok());
        assert!(!w.poll());assert!(!w.busy());assert!(w.target().is_none());assert!(w.state.policy().is_none());
    }
    #[test]
    fn scope_close_keeps_write_in_flight_and_disposes_late_ack() {
        // Obtain a real consumable ticket by explicit fixture-only apply
        // helper; no HTTP transport is used by this regression.
        let a=target("http://127.0.0.1:9000","fixture",ID);
        let mut w=QuotaWorkspace::default();
        let ticket=w.state.open(a.clone()).unwrap();w.target=Some(a.clone());
        assert!(w.state.finish_read(&ticket,Ok(snapshot(&a,None,ManualLimits::default(),true))));
        assert!(w.state.set_field(0,"123".into()));
        let write=w.state.apply_for_test().unwrap();
        let completion=write.completion();
        let (tx,rx)=mpsc::channel();w.pending=Some(Pending::Write{completion,rx});
        w.close();assert!(w.busy());assert!(!w.open(a.clone(),&egui::Context::default()));
        let wanted=ManualLimits([Some(123),None,None,None]);
        assert!(tx.send(Ok(QuotaWriteResult{write:Ok(snapshot(&a,Some(REV),wanted,true)),
            observed:Ok(snapshot(&a,Some(REV),wanted,true))})).is_ok());
        assert!(!w.poll());assert!(w.target().is_none());assert!(w.state.outcome().is_none());
        assert!(!w.busy());
        drop(write);
    }
    #[test]
    fn mounted_narrow_modal_apply_is_reachable_and_dispatches_one_put_then_readback() {
        use std::{io::{BufRead,BufReader,Read,Write},net::{TcpListener,TcpStream},time::{Duration,Instant},thread};
        fn accept(listener:&TcpListener)->TcpStream{
            let deadline=Instant::now()+Duration::from_secs(5);
            loop{match listener.accept(){
                Ok((socket,_))=>{socket.set_nonblocking(false).unwrap();socket.set_read_timeout(Some(Duration::from_secs(3))).unwrap();return socket;},
                Err(e) if e.kind()==std::io::ErrorKind::WouldBlock&&Instant::now()<deadline=>thread::sleep(Duration::from_millis(5)),
                Err(e)=>panic!("synthetic mounted quota: {e}"),
            }}
        }
        fn request(socket:&TcpStream,expected:&str)->Vec<u8>{
            let mut reader=BufReader::new(socket);let mut line=String::new();
            reader.read_line(&mut line).unwrap();
            assert_eq!(line.trim(),expected);
            let mut size=0usize;
            loop{line.clear();assert!(reader.read_line(&mut line).unwrap()>0);if line=="\r\n"{break;}
                if let Some((key,value))=line.split_once(':'){if key.eq_ignore_ascii_case("content-length"){size=value.trim().parse().unwrap();}}
            }
            let mut bytes=vec![0;size];reader.read_exact(&mut bytes).unwrap();bytes
        }
        fn respond(mut socket:TcpStream,body:&str){
            write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
        }
        let listener=TcpListener::bind("127.0.0.1:0").unwrap();listener.set_nonblocking(true).unwrap();
        let t=target(&format!("http://{}",listener.local_addr().unwrap()),"fixture",ID);
        let wanted=ManualLimits([Some(123),None,None,None]);
        let ack=body(&t,Some(REV),wanted,true,true).to_string();
        let observed=body(&t,Some(REV),wanted,true,false).to_string();
        let (arrived_tx,arrived_rx)=mpsc::channel();let (release_tx,release_rx)=mpsc::channel();
        let worker=thread::spawn(move||{
            let socket=accept(&listener);
            let bytes=request(&socket,&format!("PUT /admin/providers/fixture/keys/{ID}/quota HTTP/1.1"));
            assert_eq!(serde_json::from_slice::<serde_json::Value>(&bytes).unwrap(),serde_json::json!({
                "expected_revision":null,"edit_token":"synthetic-edit-token","rpm_limit":123,
                "tpm_limit":null,"rpd_limit":null,"tpd_limit":null
            }));
            arrived_tx.send(()).unwrap();
            release_rx.recv_timeout(Duration::from_secs(4)).unwrap();
            respond(socket,&ack);
            let socket=accept(&listener);
            assert!(request(&socket,&format!("GET /admin/providers/fixture/keys/{ID}/quota HTTP/1.1")).is_empty());
            respond(socket,&observed);
            assert!(matches!(listener.accept(),Err(e) if e.kind()==std::io::ErrorKind::WouldBlock));
        });
        let ctx=egui::Context::default();
        crate::theme::apply_light(&ctx);
        let mut w=QuotaWorkspace::default();
        // Install exact strict-decoder fixture before the actual modal
        // pointer activation; the PUT/readback goes through real dispatch.
        let read=w.state.open(t.clone()).unwrap();w.target=Some(t.clone());
        w.state.finish_read(&read,Ok(snapshot(&t,None,ManualLimits::default(),true)));
        assert!(w.state.set_field(0,"123".into()));
        let (cmd,_cmd_rx)=mpsc::channel();
        let extent=egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(560.0,560.0));
        let render=|w:&mut QuotaWorkspace,events|ctx.run_ui(egui::RawInput{screen_rect:Some(extent),events,..Default::default()},
            |_ui|w.show_modal(&ctx,&cmd));
        render(&mut w,vec![]);render(&mut w,vec![]);
        let apply=ctx.data(|d|d.get_temp::<Option<egui::Rect>>(egui::Id::new("quota-mounted-apply")).flatten()).expect("mounted Apply response");
        assert!(extent.contains_rect(apply)&&apply.is_positive(),"Apply clipped in narrow real modal: {apply:?}");
        let pos=apply.center();
        let pointer=|pressed|egui::Event::PointerButton{pos,pressed,button:egui::PointerButton::Primary,modifiers:egui::Modifiers::NONE};
        render(&mut w,vec![egui::Event::PointerMoved(pos),pointer(true)]);
        render(&mut w,vec![pointer(false)]);
        arrived_rx.recv_timeout(Duration::from_secs(3)).expect("actual Apply dispatched");
        assert!(w.busy());assert!(!w.state.editable());
        // A second pointer activation while the first is pending cannot
        // dispatch another write. Close also cannot free that worker slot.
        render(&mut w,vec![egui::Event::PointerMoved(pos),pointer(true)]);
        render(&mut w,vec![pointer(false)]);
        assert!(w.busy());
        w.close();assert!(!w.open(t,&ctx));
        release_tx.send(()).unwrap();
        worker.join().unwrap();
        let deadline=Instant::now()+Duration::from_secs(3);
        while w.busy() && Instant::now()<deadline {
            thread::sleep(Duration::from_millis(5));w.poll();
        }
        assert!(!w.busy());assert!(w.target().is_none());assert!(w.state.outcome().is_none());
    }
    #[test]
    fn mounted_c61_quota_layout_keeps_evidence_and_footer_disjoint_at_native_sizes() {
        type Geometry=([Option<egui::Rect>;4], Option<egui::Rect>, Option<egui::Rect>, Option<egui::Rect>, [Option<egui::Rect>;4], [f32;2]);
        for size in [egui::vec2(900.0,560.0),egui::vec2(1600.0,1000.0)] {
            for mode in ["positive","zero","readonly"] {
                let ctx=egui::Context::default();crate::theme::apply_light(&ctx);
                let t=target("http://127.0.0.1:9000","fixture",ID);
                let editable=mode!="readonly";
                let mut w=QuotaWorkspace::default();
                let read=w.state.open(t.clone()).unwrap();w.target=Some(t.clone());
                let mut fixture=body(&t,None,ManualLimits::default(),editable,false);
                for axis in ["rpm","tpm","rpd","tpd"] {fixture["axes"][axis]["used"]=serde_json::json!(u64::MAX);}
                if !editable {fixture["hold_reason"]=serde_json::json!("accounting restore pending");}
                assert!(w.state.finish_read(&read,Ok(crate::kernel::gateway::key_quota::parse_quota_read(&t,fixture.to_string().as_bytes()).unwrap())));
                if editable {
                    assert!(w.state.set_field(0,if mode=="zero" {"0".into()}else{u32::MAX.to_string()}));
                    assert!(w.state.set_field(1,"18000".into()));
                    assert!(w.state.set_field(2,u32::MAX.to_string()));
                    assert!(w.state.set_field(3,u32::MAX.to_string()));
                }
                let (cmd,_cmd_rx)=mpsc::channel();
                let viewport=egui::Rect::from_min_size(egui::Pos2::ZERO,size);
                let render=|w:&mut QuotaWorkspace,events|ctx.run_ui(egui::RawInput{screen_rect:Some(viewport),events,..Default::default()},|_ui|w.show_modal(&ctx,&cmd));
                let geometry=||ctx.data(|d|d.get_temp::<Geometry>(egui::Id::new("quota-mounted-geometry"))).unwrap();
                render(&mut w,vec![]);render(&mut w,vec![]);
                let (fields,scroll,confirm,apply,_,needed)=geometry();
                let scroll=scroll.expect("bounded evidence");let apply=apply.expect("Apply rect");
                let shell=ctx.data(|d|d.get_temp::<[egui::Rect;2]>(egui::Id::new("quota-mounted-shell"))).unwrap();
                for r in [scroll,apply,shell[0],shell[1]] {assert!(r.is_positive()&&viewport.contains_rect(r),"{mode} {size:?} invalid rect {r:?}");}
                assert!(scroll.bottom()<=apply.top()+0.5,"evidence overlaps Apply: {mode} {size:?}");
                assert!(apply.bottom()<=shell[0].top()+0.5 && apply.bottom()<=shell[1].top()+0.5,"Apply overlaps shell");
                for r in fields.map(Option::unwrap) {
                    assert!(scroll.contains_rect(r),"field not reachable: {r:?} vs {scroll:?}");
                    assert!(r.width()>=needed[0]+12.0,"10-digit draft clips: rect={r:?}, glyphs={}",needed[0]);
                }
                assert!(fields[3].unwrap().right()>scroll.right()-45.0,"columns fail to use modal width");
                if mode=="zero" {
                    let c=confirm.expect("zero requires explicit checkbox");
                    assert!(viewport.contains_rect(c)&&scroll.bottom()<=c.top()+0.5&&c.bottom()<=apply.top()+0.5);
                    assert!(!w.state.zero_confirmed_for_test());
                    let pos=c.center();
                    let pointer=|pressed|egui::Event::PointerButton{pos,pressed,button:egui::PointerButton::Primary,modifiers:egui::Modifiers::NONE};
                    render(&mut w,vec![egui::Event::PointerMoved(pos),pointer(true)]);
                    render(&mut w,vec![pointer(false)]);
                    assert!(w.state.zero_confirmed_for_test(),"zero checkbox must be hit-testable");
                    assert!(!w.busy());
                } else {assert!(confirm.is_none());}
                if !editable {
                    assert!(!w.state.editable());
                    let pos=apply.center();
                    let pointer=|pressed|egui::Event::PointerButton{pos,pressed,button:egui::PointerButton::Primary,modifiers:egui::Modifiers::NONE};
                    render(&mut w,vec![egui::Event::PointerMoved(pos),pointer(true)]);
                    render(&mut w,vec![pointer(false)]);
                    assert!(!w.busy(),"read-only Apply must remain disabled");
                }
                // Scroll actual evidence to its final Used row. Every
                // 20-digit value must have a full-width label inside clip.
                let wheel=|phase,delta|egui::Event::MouseWheel{unit:egui::MouseWheelUnit::Point,delta,phase,modifiers:egui::Modifiers::NONE};
                render(&mut w,vec![egui::Event::PointerMoved(scroll.center()),wheel(egui::TouchPhase::Start,egui::Vec2::ZERO),wheel(egui::TouchPhase::Move,egui::vec2(0.0,-4000.0))]);
                render(&mut w,vec![wheel(egui::TouchPhase::End,egui::Vec2::ZERO)]);
                for _ in 0..20 {render(&mut w,vec![]);}
                let (_,view,_,after_apply,used,needed)=geometry();
                let view=view.unwrap();
                for r in used.map(Option::unwrap) {
                    assert!(view.contains_rect(r),"Used not reachable {mode} {size:?}: {r:?} vs {view:?}");
                    assert!(r.width()+0.5>=needed[1],"20-digit value wraps/clips");
                }
                assert_eq!(after_apply,Some(apply),"scroll must not move Apply");
                assert!(!w.busy(),"geometry must not dispatch");
            }
        }
    }
    #[test]
    fn current_write_error_only_verified_readback_reenables_editor() {
        let a=target("http://127.0.0.1:9000","fixture",ID);
        let mut w=QuotaWorkspace::default();
        let ticket=w.state.open(a.clone()).unwrap();w.target=Some(a.clone());
        w.state.finish_read(&ticket,Ok(snapshot(&a,None,ManualLimits::default(),true)));
        w.state.set_field(0,"123".into());
        let completion=w.state.apply_for_test().unwrap().completion();
        let (tx,rx)=mpsc::channel();w.pending=Some(Pending::Write{completion,rx});
        let wanted=ManualLimits([Some(123),None,None,None]);
        assert!(tx.send(Ok(QuotaWriteResult{write:Err(QuotaError::Conflict),
            observed:Ok(snapshot(&a,Some(REV),wanted,true))})).is_ok());
        assert!(w.poll());assert!(w.state.editable());assert_eq!(w.state.outcome(),Some(QuotaOutcome::CurrentMatchesWithoutAck));
        assert!(!w.state.can_apply());
    }
}
