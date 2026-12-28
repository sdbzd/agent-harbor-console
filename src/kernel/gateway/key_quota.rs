//! Candidate management quota v1 client. No raw credential access or local-file writes.
//! This protocol is deliberately not a compatibility shim for older Core versions.
use serde::{Deserialize, Deserializer};
use std::{io::Read, time::Duration};

const CONTRACT: &str = "harbor.key-quota.v1";
const MAX_BODY: u64 = 64 * 1024;
const MAX_TOKEN: usize = 512;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct QuotaTarget {
    base: String,
    provider: String,
    fingerprint: String,
}
impl QuotaTarget {
    pub(crate) fn new(base: &str, provider: &str, fingerprint: &str) -> Result<Self, QuotaError> {
        let base = base.trim_end_matches('/');
        let port = base.strip_prefix("http://127.0.0.1:")
            .and_then(|p| p.parse::<u16>().ok().filter(|n| *n != 0 && n.to_string() == p));
        if port.is_none() || provider.is_empty() || provider.len() > 512
            || matches!(provider, "." | "..") || provider.chars().any(char::is_control)
            || !valid_fingerprint(fingerprint) {
            return Err(QuotaError::InvalidTarget);
        }
        Ok(Self { base: base.into(), provider: provider.into(), fingerprint: fingerprint.into() })
    }
    pub(crate) fn provider(&self) -> &str { &self.provider }
    pub(crate) fn fingerprint(&self) -> &str { &self.fingerprint }
    fn url(&self) -> String {
        format!("{}/admin/providers/{}/keys/{}/quota", self.base,
            super::api::enc_segment(&self.provider), super::api::enc_segment(&self.fingerprint))
    }
}
fn valid_fingerprint(s: &str) -> bool {
    s.strip_prefix("key-").is_some_and(|v| v.len() == 16 && v.bytes().all(hex_lower))
}
fn hex_lower(b: u8) -> bool { matches!(b, b'0'..=b'9' | b'a'..=b'f') }
fn valid_revision(s: &str) -> bool {
    s.len() == 36 && s.bytes().enumerate().all(|(i,b)| if matches!(i,8|13|18|23) { b == b'-' } else { hex_lower(b) })
}
fn valid_token(s: &str) -> bool {
    !s.is_empty() && s.len() <= MAX_TOKEN && s.bytes().all(|b| matches!(b, b'!'..=b'~'))
}
// No remote error text/body or transport URL is returned to UI/logs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum QuotaError {
    InvalidTarget, InvalidResponse, UnsupportedOrMissing, Unauthorized, Conflict,
    Busy, Rejected, Transport, NotEditable, Unchanged, InvalidDraft, ZeroConfirmation,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub(crate) enum QuotaHoldReason {
    #[serde(rename="accounting busy")] AccountingBusy,
    #[serde(rename="accounting restore pending")] Restoring,
    #[serde(rename="quota policy store unavailable")] StoreUnavailable,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all="snake_case")]
pub(crate) enum QuotaSource { Configured, Official, Header, ProviderDefault }

// `deserialize_with` without default makes a nullable field required, so
// omission does not silently become null. Typed parsing rejects duplicates.
fn nullable<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<T>, D::Error> {
    Option::<T>::deserialize(d)
}
fn present_bool<'de,D: Deserializer<'de>>(d: D) -> Result<Option<bool>, D::Error> {
    bool::deserialize(d).map(Some)
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct QuotaAxis {
    #[serde(deserialize_with="nullable")]
    pub(crate) yaml_configured_limit: Option<u32>,
    #[serde(deserialize_with="nullable")]
    pub(crate) manual_limit: Option<u32>,
    #[serde(deserialize_with="nullable")]
    pub(crate) configured_limit: Option<u32>,
    #[serde(deserialize_with="nullable")]
    pub(crate) official_limit: Option<u32>,
    #[serde(deserialize_with="nullable")]
    pub(crate) header_limit: Option<u32>,
    #[serde(deserialize_with="nullable")]
    pub(crate) provider_default_limit: Option<u32>,
    #[serde(deserialize_with="nullable")]
    pub(crate) effective_limit: Option<u32>,
    #[serde(deserialize_with="nullable")]
    pub(crate) effective_source: Option<QuotaSource>,
    #[serde(deserialize_with="nullable")]
    pub(crate) used: Option<u64>,
}
impl QuotaAxis {
    fn coherent(&self) -> bool {
        if self.configured_limit != self.manual_limit.or(self.yaml_configured_limit) { return false; }
        // Authoritative configured/official/header evidence dominates a fallback default.
        let constrained = [self.configured_limit,self.official_limit,self.header_limit].into_iter().flatten().min();
        if self.effective_limit != constrained.or(self.provider_default_limit) { return false; }
        match self.effective_source {
            None => self.effective_limit.is_none(),
            Some(source) => self.effective_limit.is_some() && match source {
                QuotaSource::Configured => self.configured_limit == self.effective_limit,
                QuotaSource::Official => self.official_limit == self.effective_limit,
                QuotaSource::Header => self.header_limit == self.effective_limit,
                QuotaSource::ProviderDefault => constrained.is_none() && self.provider_default_limit == self.effective_limit,
            },
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct Axes { rpm: QuotaAxis, tpm: QuotaAxis, rpd: QuotaAxis, tpd: QuotaAxis }
impl Axes { fn array(self) -> [QuotaAxis;4] { [self.rpm,self.tpm,self.rpd,self.tpd] } }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) struct ManualLimits(pub(crate) [Option<u32>;4]); // RPM, TPM, RPD, TPD

// No Debug: edit_token is opaque, ephemeral and never logged or persisted.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Wire {
    contract: String,
    provider: String,
    fingerprint: String,
    #[serde(deserialize_with="nullable")]
    revision: Option<String>,
    #[serde(deserialize_with="nullable")]
    edit_token: Option<String>,
    editable: bool,
    #[serde(deserialize_with="nullable")]
    hold_reason: Option<QuotaHoldReason>,
    axes: Axes,
    #[serde(default,deserialize_with="present_bool")]
    success: Option<bool>,
    #[serde(default,deserialize_with="present_bool")]
    persisted: Option<bool>,
}
#[derive(Clone)]
pub(crate) struct QuotaSnapshot {
    target: QuotaTarget,
    revision: Option<String>,
    edit_token: Option<String>,
    axes: Axes,
    hold_reason: Option<QuotaHoldReason>,
}
impl QuotaSnapshot {
    pub(crate) fn target(&self) -> &QuotaTarget { &self.target }
    pub(crate) fn revision(&self) -> Option<&str> { self.revision.as_deref() }
    pub(crate) fn editable(&self) -> bool { self.edit_token.is_some() }
    pub(crate) fn hold_reason(&self) -> Option<QuotaHoldReason> { self.hold_reason }
    pub(crate) fn axes(&self) -> [QuotaAxis;4] { self.axes.array() }
    pub(crate) fn manual(&self) -> ManualLimits { ManualLimits(self.axes().map(|a| a.manual_limit)) }
}
fn decode(target: &QuotaTarget, bytes: &[u8], put: bool) -> Result<QuotaSnapshot,QuotaError> {
    if bytes.len() as u64 > MAX_BODY { return Err(QuotaError::InvalidResponse); }
    let w: Wire = serde_json::from_slice(bytes).map_err(|_|QuotaError::InvalidResponse)?;
    let axes = w.axes.array();
    if w.contract != CONTRACT || w.provider != target.provider || w.fingerprint != target.fingerprint
        || w.revision.as_deref().is_some_and(|s| !valid_revision(s))
        || (w.revision.is_none() && axes.iter().any(|a| a.manual_limit.is_some()))
        || !axes.iter().all(QuotaAxis::coherent)
        || (put && (w.success != Some(true) || w.persisted != Some(true) || w.revision.is_none()))
        || (!put && (w.success.is_some() || w.persisted.is_some()))
    { return Err(QuotaError::InvalidResponse); }
    if w.editable {
        if !w.edit_token.as_deref().is_some_and(valid_token) || w.hold_reason.is_some() { return Err(QuotaError::InvalidResponse); }
    } else if w.edit_token.is_some() || w.hold_reason.is_none() {
        return Err(QuotaError::InvalidResponse);
    }
    // hold_reason is a closed enumeration and never contains raw remote text.
    Ok(QuotaSnapshot { target: target.clone(), revision:w.revision, edit_token:w.edit_token, axes:w.axes, hold_reason:w.hold_reason })
}
pub(crate) fn parse_quota_read(target: &QuotaTarget, bytes: &[u8]) -> Result<QuotaSnapshot,QuotaError> { decode(target, bytes, false) }
fn status_error(code: u16) -> QuotaError { match code {
    401|403 => QuotaError::Unauthorized, 404|405 => QuotaError::UnsupportedOrMissing,
    409 => QuotaError::Conflict, 503 => QuotaError::Busy, _ => QuotaError::Rejected,
} }
fn json_body(response: Result<ureq::Response,ureq::Error>) -> Result<Vec<u8>,QuotaError> {
    let response = match response {
        Ok(r) if r.status()==200 => r,
        Ok(r) => return Err(status_error(r.status())),
        Err(ureq::Error::Status(code,_)) => return Err(status_error(code)),
        Err(_) => return Err(QuotaError::Transport),
    };
    if !response.header("Content-Type").is_some_and(|s| s.split(';').next().is_some_and(|v|v.trim().eq_ignore_ascii_case("application/json"))) {
        return Err(QuotaError::InvalidResponse);
    }
    let mut bytes = Vec::new();
    response.into_reader().take(MAX_BODY+1).read_to_end(&mut bytes).map_err(|_|QuotaError::Transport)?;
    if bytes.len() as u64 > MAX_BODY { return Err(QuotaError::InvalidResponse); }
    Ok(bytes)
}
pub(crate) fn fetch_quota(target: &QuotaTarget) -> Result<QuotaSnapshot,QuotaError> {
    fetch_quota_timeout(target,Duration::from_secs(5))
}
// ureq 2.12.1 unit.rs::connect_inner can retry a failed prelude on a reused
// socket, including PUT. Use a fresh direct agent for each management exchange
// and the existing origin-scoped authorization helper; no pooled retry,
// proxy-from-environment or redirects can widen this exact target.
fn direct_request(method:&str,url:&str) -> ureq::Request {
    let agent=ureq::AgentBuilder::new().redirects(0).try_proxy_from_env(false)
        .max_idle_connections(0).build();
    super::auth::authorize(agent.request(method,url),url)
}
fn fetch_quota_timeout(target: &QuotaTarget, timeout: Duration) -> Result<QuotaSnapshot,QuotaError> {
    let bytes = json_body(direct_request("GET", &target.url()).timeout(timeout).call())?;
    parse_quota_read(target,&bytes)
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum QuotaOutcome {
    SavedReadBack, SavedReadbackUnconfirmed, ChangedAfterSave,
    CurrentMatchesWithoutAck, NotAcknowledged, OutcomeUnknown,
}
pub(crate) struct QuotaWriteResult {
    pub(crate) write: Result<QuotaSnapshot,QuotaError>,
    pub(crate) observed: Result<QuotaSnapshot,QuotaError>,
}
impl QuotaWriteResult {
    pub(crate) fn outcome(&self, wanted: ManualLimits) -> QuotaOutcome {
        match (&self.write,&self.observed) {
            (Ok(ack),Ok(read)) if ack.target == read.target && ack.revision == read.revision && read.manual()==wanted => QuotaOutcome::SavedReadBack,
            (Ok(_),Ok(_)) => QuotaOutcome::ChangedAfterSave,
            (Ok(_),Err(_)) => QuotaOutcome::SavedReadbackUnconfirmed,
            (Err(_),Ok(read)) if read.manual()==wanted => QuotaOutcome::CurrentMatchesWithoutAck,
            (Err(_),Ok(_)) => QuotaOutcome::NotAcknowledged,
            (Err(_),Err(_)) => QuotaOutcome::OutcomeUnknown,
        }
    }
}
/// One explicit write followed by an independent GET; never retries PUT.
/// A malformed/uneditable/unchanged/zero-unconfirmed draft cannot send anything.
pub(crate) fn apply_quota(before: &QuotaSnapshot, wanted: ManualLimits, zero_confirmed: bool) -> Result<QuotaWriteResult,QuotaError> {
    apply_quota_timeout(before,wanted,zero_confirmed,Duration::from_secs(5))
}
fn apply_quota_timeout(before: &QuotaSnapshot, wanted: ManualLimits, zero_confirmed: bool, timeout: Duration) -> Result<QuotaWriteResult,QuotaError> {
    let token = before.edit_token.as_deref().ok_or(QuotaError::NotEditable)?;
    if before.manual()==wanted { return Err(QuotaError::Unchanged); }
    if wanted.0.contains(&Some(0)) && !zero_confirmed { return Err(QuotaError::ZeroConfirmation); }
    let [rpm,tpm,rpd,tpd] = wanted.0;
    let body = serde_json::json!({"expected_revision":before.revision(),"edit_token":token,
        "rpm_limit":rpm,"tpm_limit":tpm,"rpd_limit":rpd,"tpd_limit":tpd});
    let write = json_body(direct_request("PUT", &before.target.url()).timeout(timeout).send_json(body))
        .and_then(|b| decode(&before.target,&b,true))
        .and_then(|ack| {
            if ack.manual()!=wanted || ack.revision==before.revision || (ack.editable() && ack.edit_token==before.edit_token) { return Err(QuotaError::InvalidResponse); }
            Ok(ack)
        });
    let observed = fetch_quota_timeout(&before.target,Duration::from_secs(5));
    Ok(QuotaWriteResult { write, observed })
}

#[cfg(test)]
pub(crate) mod fixtures {
    use super::*;
    use serde_json::{Value,json};
    pub(crate) const ID:&str="key-0123456789abcdef";
    pub(crate) const REV:&str="12345678-1234-4234-8234-123456789abc";
    pub(crate) const NEXT_REV:&str="aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    pub(crate) fn body(target:&QuotaTarget, revision:Option<&str>, limits:ManualLimits, editable:bool, put:bool) -> Value {
        let axis=|manual:Option<u32>|json!({"yaml_configured_limit":null,"manual_limit":manual,
            "configured_limit":manual,"official_limit":null,"header_limit":null,"provider_default_limit":null,
            "effective_limit":manual,"effective_source":manual.map(|_|"configured"),"used":null});
        let [rpm,tpm,rpd,tpd]=limits.0;
        let mut value=json!({"contract":CONTRACT,"provider":target.provider(),"fingerprint":target.fingerprint(),
            "revision":revision,"edit_token":if editable {Some(if revision.is_some() {"synthetic-rotated-token"} else {"synthetic-edit-token"})}else{None},"editable":editable,
            "hold_reason":if editable {None}else{Some("accounting busy")},
            "axes":{"rpm":axis(rpm),"tpm":axis(tpm),"rpd":axis(rpd),"tpd":axis(tpd)}});
        if put {value["success"]=json!(true);value["persisted"]=json!(true);}
        value
    }
    pub(crate) fn snapshot(target:&QuotaTarget, revision:Option<&str>, limits:ManualLimits, editable:bool) -> QuotaSnapshot {
        parse_quota_read(target,body(target,revision,limits,editable,false).to_string().as_bytes()).unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::fixtures::*;
    use serde_json::json;
    use std::{io::{BufRead,BufReader,Write},net::TcpListener,time::Instant,thread};
    fn target() -> QuotaTarget { QuotaTarget::new("http://127.0.0.1:9000","fixture/provider",ID).unwrap() }
    #[test]
    fn quota_targets_and_capability_are_exact() {
        for base in ["https://127.0.0.1:9000","http://localhost:9000","http://127.0.0.1:09000","http://127.0.0.1:9000/path","http://127.0.0.1:9000@evil.test"] {
            assert!(QuotaTarget::new(base,"fixture",ID).is_err());
        }
        for id in ["","mask","key-0123456789abcdeF","key-0123456789abcdef/evil"] {assert!(QuotaTarget::new("http://127.0.0.1:9000","fixture",id).is_err());}
        assert!(QuotaTarget::new("http://127.0.0.1:9000","..",ID).is_err());
        assert_eq!(target().url(),"http://127.0.0.1:9000/admin/providers/fixture%2Fprovider/keys/key-0123456789abcdef/quota");
        let t=target(); let mut v=body(&t,None,ManualLimits::default(),true,false);
        assert!(parse_quota_read(&t,v.to_string().as_bytes()).unwrap().editable());
        v["provider"]=json!("other"); assert!(parse_quota_read(&t,v.to_string().as_bytes()).is_err());
        v=body(&t,None,ManualLimits::default(),true,false);v["contract"]=json!("v0");assert!(parse_quota_read(&t,v.to_string().as_bytes()).is_err());
        v=body(&t,None,ManualLimits::default(),true,false);v["edit_token"]=json!(null);assert!(parse_quota_read(&t,v.to_string().as_bytes()).is_err());
        assert!(!snapshot(&t,None,ManualLimits::default(),false).editable());
        let mut held=body(&t,None,ManualLimits::default(),false,false);
        for (text,reason) in [("accounting busy",QuotaHoldReason::AccountingBusy),("accounting restore pending",QuotaHoldReason::Restoring),("quota policy store unavailable",QuotaHoldReason::StoreUnavailable)] {
            held["hold_reason"]=json!(text);
            assert_eq!(parse_quota_read(&t,held.to_string().as_bytes()).unwrap().hold_reason(),Some(reason));
        }
        held["hold_reason"]=json!("provider raw secret");
        assert!(parse_quota_read(&t,held.to_string().as_bytes()).is_err());
    }
    #[test]
    fn quota_parser_rejects_missing_duplicate_invalid_null_and_conflicting_axes() {
        let t=target();let good=body(&t,Some(REV),ManualLimits([Some(0),Some(u32::MAX),None,Some(12)]),true,false);
        let p=parse_quota_read(&t,good.to_string().as_bytes()).unwrap();
        assert_eq!(p.manual(),ManualLimits([Some(0),Some(u32::MAX),None,Some(12)]));
        assert_eq!(p.axes()[0].used,None);
        for key in ["contract","provider","fingerprint","revision","edit_token","editable","hold_reason","axes"] {
            let mut bad=good.clone();bad.as_object_mut().unwrap().remove(key);assert!(parse_quota_read(&t,bad.to_string().as_bytes()).is_err(),"omitted {key}");
        }
        for key in ["yaml_configured_limit","manual_limit","configured_limit","official_limit","header_limit","provider_default_limit","effective_limit","effective_source","used"] {
            let mut bad=good.clone();bad["axes"]["rpm"].as_object_mut().unwrap().remove(key);assert!(parse_quota_read(&t,bad.to_string().as_bytes()).is_err(),"omitted axis {key}");
        }
        for invalid in [json!(true),json!("0"),json!(-1),json!(1.1),json!(4294967296u64)] {
            let mut bad=good.clone();bad["axes"]["rpm"]["manual_limit"]=invalid;assert!(parse_quota_read(&t,bad.to_string().as_bytes()).is_err());
        }
        let raw=good.to_string();let duplicate=raw.replacen("\"manual_limit\":0","\"manual_limit\":0,\"manual_limit\":0",1);assert_ne!(raw,duplicate);assert!(parse_quota_read(&t,duplicate.as_bytes()).is_err());
        let mut bad=good.clone();bad["extra"]=json!("untrusted");assert!(parse_quota_read(&t,bad.to_string().as_bytes()).is_err());
        let mut bad=good.clone();bad["revision"]=json!(null);assert!(parse_quota_read(&t,bad.to_string().as_bytes()).is_err());
        let mut bad=good.clone();bad["axes"]["rpm"]["effective_limit"]=json!(1);assert!(parse_quota_read(&t,bad.to_string().as_bytes()).is_err());
        let mut good=good;good["axes"]["tpd"]["official_limit"]=json!(5);good["axes"]["tpd"]["effective_limit"]=json!(5);good["axes"]["tpd"]["effective_source"]=json!("official");
        let read=parse_quota_read(&t,good.to_string().as_bytes()).unwrap();assert_eq!(read.manual().0[3],Some(12));assert_eq!(read.axes()[3].effective_limit,Some(5));
    }
    fn accept(listener:&TcpListener) -> std::net::TcpStream {
        let deadline=Instant::now()+Duration::from_secs(3);
        loop { match listener.accept() {
            Ok((socket,_))=> { socket.set_nonblocking(false).unwrap();socket.set_read_timeout(Some(Duration::from_secs(3))).unwrap(); return socket; },
            Err(e) if e.kind()==std::io::ErrorKind::WouldBlock && Instant::now()<deadline => thread::sleep(Duration::from_millis(5)),
            Err(e)=>panic!("synthetic quota stub: {e}"),
        }}
    }
    fn receive(socket:&std::net::TcpStream,method:&str) -> Vec<u8> {
        let mut reader=BufReader::new(socket);let mut line=String::new(); reader.read_line(&mut line).unwrap();
        assert_eq!(line.trim(),format!("{method} /admin/providers/fixture%2Fprovider/keys/{ID}/quota HTTP/1.1"));
        let mut size=0usize; loop {line.clear();assert!(reader.read_line(&mut line).unwrap()>0);if line=="\r\n" {break;} if let Some((k,v))=line.split_once(':') { if k.eq_ignore_ascii_case("content-length") {size=v.trim().parse().unwrap();} }}
        let mut bytes=vec![0;size];reader.read_exact(&mut bytes).unwrap();bytes
    }
    fn respond(mut socket:std::net::TcpStream,status:&str,body:&str) {
        let _=write!(socket,"HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len());
    }
    fn synthetic_turn(write_status:&str,write_mode:&str,read_mode:&str)->QuotaWriteResult {
        let listener=TcpListener::bind("127.0.0.1:0").unwrap();listener.set_nonblocking(true).unwrap();
        let target=QuotaTarget::new(&format!("http://{}",listener.local_addr().unwrap()),"fixture/provider",ID).unwrap();
        let before=snapshot(&target,None,ManualLimits::default(),true);
        let wanted=ManualLimits([Some(15),None,Some(0),Some(1000)]);
        let mut ack=body(&target,Some(REV),wanted,true,true);
        if write_mode=="same-token" {ack["edit_token"]=json!("synthetic-edit-token");}
        if write_mode=="persisted-false" {ack["persisted"]=json!(false);}
        if write_mode=="wrong-target" {ack["fingerprint"]=json!("key-aaaaaaaaaaaaaaaa");}
        let read=match read_mode {
            "changed"=>body(&target,Some(NEXT_REV),ManualLimits([Some(7),None,None,None]),true,false),
            "old"=>body(&target,None,ManualLimits::default(),true,false),
            _=>body(&target,Some(REV),wanted,true,false),
        };
        let write_status=write_status.to_owned();let read_mode=read_mode.to_owned();let write_mode=write_mode.to_owned();
        let simulated_timeout=write_mode=="timeout";
        let worker=thread::spawn(move|| {
            let socket=accept(&listener); let bytes=receive(&socket,"PUT");
            let request:serde_json::Value=serde_json::from_slice(&bytes).unwrap();
            assert_eq!(request,json!({"expected_revision":null,"edit_token":"synthetic-edit-token","rpm_limit":15,"tpm_limit":null,"rpd_limit":0,"tpd_limit":1000}));
            if write_mode=="timeout" {thread::sleep(Duration::from_millis(230));drop(socket);} else {respond(socket,&write_status,&ack.to_string());}
            let socket=accept(&listener);assert!(receive(&socket,"GET").is_empty());
            if read_mode=="broken" {respond(socket,"503 Service Unavailable","{}");} else {respond(socket,"200 OK",&read.to_string());}
            assert!(matches!(listener.accept(),Err(e) if e.kind()==std::io::ErrorKind::WouldBlock),"unexpected third request");
        });
        // Invalid zero confirmation must not consume the listener; explicit apply follows.
        assert!(matches!(apply_quota_timeout(&before,wanted,false,Duration::from_millis(100)),Err(QuotaError::ZeroConfirmation)));
        let r=apply_quota_timeout(&before,wanted,true,if simulated_timeout {Duration::from_millis(180)}else{Duration::from_secs(3)}).unwrap();
        worker.join().unwrap();r
    }
    #[test]
    fn quota_http_single_put_and_get_readback_outcomes() {
        let wanted=ManualLimits([Some(15),None,Some(0),Some(1000)]);
        assert_eq!(synthetic_turn("200 OK","ok","match").outcome(wanted),QuotaOutcome::SavedReadBack);
        assert_eq!(synthetic_turn("200 OK","ok","changed").outcome(wanted),QuotaOutcome::ChangedAfterSave);
        assert_eq!(synthetic_turn("200 OK","ok","broken").outcome(wanted),QuotaOutcome::SavedReadbackUnconfirmed);
        assert_eq!(synthetic_turn("200 OK","same-token","match").outcome(wanted),QuotaOutcome::CurrentMatchesWithoutAck);
        assert_eq!(synthetic_turn("200 OK","persisted-false","match").outcome(wanted),QuotaOutcome::CurrentMatchesWithoutAck);
        assert_eq!(synthetic_turn("200 OK","wrong-target","old").outcome(wanted),QuotaOutcome::NotAcknowledged);
        assert_eq!(synthetic_turn("409 Conflict","ok","old").outcome(wanted),QuotaOutcome::NotAcknowledged);
        assert_eq!(synthetic_turn("503 Service Unavailable","ok","broken").outcome(wanted),QuotaOutcome::OutcomeUnknown);
        assert_eq!(synthetic_turn("200 OK","timeout","match").outcome(wanted),QuotaOutcome::CurrentMatchesWithoutAck);
    }
}
