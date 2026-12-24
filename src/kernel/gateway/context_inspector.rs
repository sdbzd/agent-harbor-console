//! Explicit, bounded read of content-free opt-in diagnostics only.
//! The general log endpoint has no source filter: require exact diagnostic
//! source, stage and message after two fixed message-only queries. Never
//! fall back to broad logs or retain arbitrary log fields.
use serde_json::Value;
use std::{collections::{BTreeMap, BTreeSet}, io::Read, time::Duration};

const LIMIT: usize = 64;
const MAX_RESPONSE: usize = 384 * 1024;
const MAX_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_COUNT: u64 = 1_000_000;
const SHAPE_MESSAGE: &str = "Plain UTF-8 message shape, excludes structured content and tool schemas";
const USAGE_MESSAGE: &str = "Normalized same-frame cache observation, not downstream completion or billing";
const INVALID: &str = "Invalid or ambiguous context diagnostic response";

#[derive(Debug, Clone, serde::Deserialize, PartialEq, Eq)]
pub struct ContextRoleShape {
    pub message_count: u64,
    pub plain_utf8_bytes: u64,
    pub system_developer_bytes: u64,
    pub user_bytes: u64,
    pub assistant_bytes: u64,
    pub tool_bytes: u64,
    pub other_role_bytes: u64,
    pub non_string_content: u64,
    pub tool_call_messages: u64,
    pub declared_tools: Option<u64>,
}
impl ContextRoleShape {
    pub fn buckets(&self) -> [u64; 5] {
        [self.system_developer_bytes, self.user_bytes, self.assistant_bytes, self.tool_bytes, self.other_role_bytes]
    }
    fn valid(&self) -> bool {
        self.plain_utf8_bytes <= MAX_BYTES && self.message_count <= MAX_COUNT
            && self.non_string_content <= self.message_count && self.tool_call_messages <= self.message_count
            && self.declared_tools.is_none_or(|n| n <= MAX_COUNT)
            && self.buckets().into_iter().try_fold(0u64, u64::checked_add) == Some(self.plain_utf8_bytes)
    }
}
#[derive(Debug, Clone)]
pub struct ContextAttempt {
    pub index: u64,
    pub normalized_pair: Option<(u32, u32)>,
    pub verified_upstream_terminal: bool,
}
#[derive(Debug, Clone)]
pub struct ContextObservation {
    pub observation_id: String,
    pub time_utc: String,
    pub before: ContextRoleShape,
    pub after: ContextRoleShape,
    pub rtk_enabled: bool,
    pub attempts: Vec<ContextAttempt>,
}
#[derive(Debug, Default)]
pub struct ContextInspectorData {
    pub observations: Vec<ContextObservation>,
    pub unmatched_attempts: usize,
    pub capped: bool,
}

fn fixed_log_query(base: &str, message: &str) -> Result<Value, String> {
    if !matches!(message, SHAPE_MESSAGE | USAGE_MESSAGE) { return Err(INVALID.into()); }
    let url = format!("{}/admin/logs?levels=info&q={}&limit={LIMIT}",
        base.trim_end_matches('/'), super::api::enc_segment(message));
    let resp = super::auth::request("GET", &url).timeout(Duration::from_secs(6))
        .call().map_err(|_| "Context diagnostics could not be read".to_owned())?;
    let mut bytes = Vec::new();
    resp.into_reader().take((MAX_RESPONSE + 1) as u64).read_to_end(&mut bytes)
        .map_err(|_| "Context diagnostics could not be read".to_owned())?;
    if bytes.len() > MAX_RESPONSE { return Err("Context diagnostic response exceeds size limit".into()); }
    serde_json::from_slice(&bytes).map_err(|_| INVALID.into())
}

fn rows<'a>(v: &'a Value, source: &str, stage: &str, message: &str) -> Result<&'a [Value], String> {
    let entries = v["entries"].as_array().ok_or(INVALID)?;
    let high_water = v["nextId"].as_u64().ok_or(INVALID)?;
    if v.get("error").is_some() || entries.len() > LIMIT { return Err(INVALID.into()); }
    let mut ids = BTreeSet::new();
    for row in entries {
        let id = row["id"].as_u64().filter(|n| *n > 0 && *n <= high_water).ok_or(INVALID)?;
        if !row.is_object() || !ids.insert(id) || row["level"].as_str() != Some("info")
            || row["source"].as_str() != Some(source) || row["stage"].as_str() != Some(stage)
            || row["message"].as_str() != Some(message) { return Err(INVALID.into()); }
    }
    Ok(entries)
}

// tracing's record_debug stores Option<T> as a string "Some(...)" or "None".
fn option_inner(v: &Value) -> Result<Option<&str>, String> {
    let text = v.as_str().ok_or(INVALID)?;
    if text == "None" { Ok(None) }
    else { text.strip_prefix("Some(").and_then(|s| s.strip_suffix(')')).map(Some).ok_or_else(|| INVALID.into()) }
}
fn opt_text(v: &Value) -> Result<Option<String>, String> {
    let Some(inner) = option_inner(v)? else { return Ok(None); };
    if inner.len() > 1024 { return Err(INVALID.into()); }
    let text: String = serde_json::from_str(inner).map_err(|_| INVALID)?;
    if text.is_empty() || text.len() > 256 || text.chars().any(char::is_control) { return Err(INVALID.into()); }
    Ok(Some(text))
}
fn obs_id(v: &Value) -> Result<String, String> {
    opt_text(v)?.filter(|s| super::api::canonical_observation_id(s)).ok_or_else(|| INVALID.into())
}
fn opt_u32(v: &Value) -> Result<Option<u32>, String> {
    option_inner(v)?.map(|s| {
        let n = s.parse::<u32>().map_err(|_| INVALID)?;
        if n.to_string() != s { return Err(INVALID); }
        Ok(n)
    }).transpose().map_err(str::to_owned)
}
fn shape(v: &Value) -> Result<ContextRoleShape, String> {
    let raw = v.as_str().filter(|s| s.len() <= 2048).ok_or(INVALID)?;
    // Option fields in the actual diagnostic are explicit even when null.
    let object: Value = serde_json::from_str(raw).map_err(|_| INVALID)?;
    if object.get("declared_tools").is_none() { return Err(INVALID.into()); }
    let out: ContextRoleShape = serde_json::from_value(object).map_err(|_| INVALID)?;
    if !out.valid() { return Err(INVALID.into()); }
    Ok(out)
}

fn parse_diagnostics(shapes: &Value, usage: &Value) -> Result<ContextInspectorData, String> {
    let shape_rows = rows(shapes, "harbor.context_shape", "request_context_shape", SHAPE_MESSAGE)?;
    let attempt_rows = rows(usage, "harbor.context_usage", "stream_prompt_cache_observation", USAGE_MESSAGE)?;
    // The server assigns globally increasing IDs before insertion into the ring.
    // These two sequential snapshots may legitimately differ in size and ordering,
    // but descending watermarks or IDs shared across distinct events are inconsistent.
    let shape_high = shapes["nextId"].as_u64().ok_or(INVALID)?;
    let usage_high = usage["nextId"].as_u64().ok_or(INVALID)?;
    let shape_ids: BTreeSet<_> = shape_rows.iter().filter_map(|r| r["id"].as_u64()).collect();
    if usage_high < shape_high || attempt_rows.iter().any(|r| r["id"].as_u64().is_some_and(|id| shape_ids.contains(&id))) {
        return Err(INVALID.into());
    }
    let mut seen = BTreeMap::new();
    for row in shape_rows {
        if row["shape_scope"].as_str() != Some("normalized_chat_request_before_after_rtk") {
            return Err(INVALID.into());
        }
        // Unscoped events are not observations; fail closed on malformed IDs.
        let id = obs_id(&row["observation_id"])?;
        let before = shape(&row["before"])?;
        let after = shape(&row["after"])?;
        if before.plain_utf8_bytes < 64 * 1024 && before.message_count < 128 { return Err(INVALID.into()); }
        let rtk_enabled = row["rtk_enabled"].as_bool().ok_or(INVALID)?;
        // RTK only edits tool message strings. Byte lengths can grow even when
        // the compressor reduces scalar count, so do not assume monotonic bytes.
        if !rtk_enabled && before != after || rtk_enabled && (
            before.message_count != after.message_count || before.system_developer_bytes != after.system_developer_bytes
            || before.user_bytes != after.user_bytes || before.assistant_bytes != after.assistant_bytes
            || before.other_role_bytes != after.other_role_bytes || before.non_string_content != after.non_string_content
            || before.tool_call_messages != after.tool_call_messages || before.declared_tools != after.declared_tools
        ) { return Err(INVALID.into()); }
        let stamp = row["ts"].as_str().filter(|s| s.len() <= 40).ok_or(INVALID)?;
        let time = chrono::DateTime::parse_from_rfc3339(stamp).map_err(|_| INVALID)?
            .with_timezone(&chrono::Utc).format("%Y-%m-%d %H:%M:%S%.3f UTC").to_string();
        let obs = ContextObservation { observation_id: id.clone(), time_utc: time, before, after,
            rtk_enabled, attempts: Vec::new() };
        if seen.insert(id, obs).is_some() { return Err(INVALID.into()); }
    }
    let mut attempts = BTreeSet::new();
    let mut unmatched = 0usize;
    for row in attempt_rows {
        if row["terminal_scope"].as_str() != Some("upstream_sse_normalizer")
            || row["pair_provenance"].as_str() != Some("normalized_frame_adapter_contract_unverified")
        { return Err(INVALID.into()); }
        let id = obs_id(&row["observation_id"])?;
        let index = row["attempt_index"].as_u64().filter(|i| *i > 0 && *i <= MAX_COUNT).ok_or(INVALID)?;
        if !attempts.insert((id.clone(), index)) { return Err(INVALID.into()); }
        // Validate bounded provider/model metadata, but do not retain or display it.
        let _ = opt_text(&row["provider"])?;
        let _ = opt_text(&row["model"])?;
        let terminal = row["terminal"].as_str().ok_or(INVALID)?;
        let verified = match terminal {
            "explicit_done" | "validated_clean_eof" => true,
            "unverified_text_eof" => false,
            _ => return Err(INVALID.into()),
        };
        let source = row["cache_source"].as_str().ok_or(INVALID)?;
        let pair = match (opt_u32(&row["normalized_prompt_tokens"])?, opt_u32(&row["normalized_cached_prompt_tokens"])?) {
            (Some(p), Some(c)) if verified && c <= p && source == "normalized_same_frame" => Some((p,c)),
            (None, None) if (!verified && source == "unverified_terminal")
                || (verified && matches!(source, "invalid_prompt" | "invalid_cached" | "invalid_cache_details" | "cache_unknown" | "missing_prompt")) => None,
            _ => return Err(INVALID.into()),
        };
        if let Some(obs) = seen.get_mut(&id) {
            obs.attempts.push(ContextAttempt { index, normalized_pair:pair, verified_upstream_terminal:verified });
        } else { unmatched += 1; }
    }
    let mut observations: Vec<_> = seen.into_values().collect();
    observations.sort_by(|a,b| b.time_utc.cmp(&a.time_utc).then_with(|| a.observation_id.cmp(&b.observation_id)));
    for o in &mut observations { o.attempts.sort_by_key(|a| a.index); }
    Ok(ContextInspectorData { observations, unmatched_attempts:unmatched, capped:shape_rows.len()==LIMIT || attempt_rows.len()==LIMIT })
}

pub fn fetch_context_inspector(base: &str) -> Result<ContextInspectorData, String> {
    let shapes = fixed_log_query(base, SHAPE_MESSAGE)?;
    let usage = fixed_log_query(base, USAGE_MESSAGE)?;
    // Values are transient only; never copy arbitrary response fields to the UI.
    parse_diagnostics(&shapes, &usage)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    const ID: &str = "flow-01234567-89ab-cdef-0123-456789abcdef";
    const OTHER: &str = "flow-01234567-89ab-cdef-0123-456789abcdea";
    fn envelope(entries: Vec<Value>) -> Value { json!({"entries":entries,"nextId":20}) }
    fn shape_row() -> Value {
        let sample = json!({"message_count":128,"plain_utf8_bytes":100,"system_developer_bytes":10,
            "user_bytes":20,"assistant_bytes":30,"tool_bytes":40,"other_role_bytes":0,
            "non_string_content":2,"tool_call_messages":3,"declared_tools":5}).to_string();
        json!({"id":1,"level":"info","source":"harbor.context_shape","stage":"request_context_shape","message":SHAPE_MESSAGE,
            "shape_scope":"normalized_chat_request_before_after_rtk","observation_id":format!("Some(\"{ID}\")"),
            "ts":"2026-12-23T23:00:00.000Z","rtk_enabled":true,"before":sample,"after":sample,
            "unrelated":"must not be retained"})
    }
    fn attempt(id: &str, index: u64) -> Value {
        json!({"id":index+2,"level":"info","source":"harbor.context_usage","stage":"stream_prompt_cache_observation","message":USAGE_MESSAGE,
            "observation_id":format!("Some(\"{id}\")"),"attempt_index":index,"provider":"Some(\"p\")","model":"Some(\"m\")",
            "terminal_scope":"upstream_sse_normalizer","pair_provenance":"normalized_frame_adapter_contract_unverified",
            "terminal":"explicit_done","cache_source":"normalized_same_frame","normalized_prompt_tokens":"Some(100)",
            "normalized_cached_prompt_tokens":"Some(80)"})
    }
    #[test]
    fn joins_only_canonical_observation_attempts_and_preserves_shape() {
        let result = parse_diagnostics(&envelope(vec![shape_row()]), &envelope(vec![attempt(ID,1),attempt(OTHER,2)])).unwrap();
        assert_eq!(result.observations.len(),1);
        assert_eq!(result.observations[0].before.buckets(), [10,20,30,40,0]);
        assert_eq!(result.observations[0].attempts[0].normalized_pair,Some((100,80)));
        assert_eq!(result.unmatched_attempts,1);
        assert!(!format!("{result:?}").contains("must not be retained"));
    }
    #[test]
    fn rejects_mixed_sources_duplicate_or_invalid_observation_and_usage() {
        let mut bad = shape_row(); bad["source"] = json!("other");
        assert!(parse_diagnostics(&envelope(vec![bad]),&envelope(vec![])).is_err());
        let mut duplicate = shape_row(); duplicate["id"]=json!(2);
        assert!(parse_diagnostics(&envelope(vec![shape_row(),duplicate]),&envelope(vec![])).is_err());
        let mut missing = shape_row(); missing["observation_id"]=json!("None");
        assert!(parse_diagnostics(&envelope(vec![missing]),&envelope(vec![])).is_err());
        let mut duplicate = attempt(ID,1); duplicate["id"]=json!(7);
        assert!(parse_diagnostics(&envelope(vec![shape_row()]),&envelope(vec![attempt(ID,1),duplicate])).is_err());
        let mut bad = attempt(ID,1); bad["normalized_cached_prompt_tokens"]=json!("Some(101)");
        assert!(parse_diagnostics(&envelope(vec![shape_row()]),&envelope(vec![bad])).is_err());
    }
    #[test]
    fn rejects_inconsistent_shape_pairs_but_accepts_tool_byte_growth() {
        fn changed(field: &str, value: Value, total: u64, enabled: bool) -> Value {
            let mut row = shape_row();
            let mut after: Value = serde_json::from_str(row["after"].as_str().unwrap()).unwrap();
            after[field] = value;
            after["plain_utf8_bytes"] = json!(total);
            row["after"] = json!(after.to_string());
            row["rtk_enabled"] = json!(enabled);
            row
        }
        for (field, value, total) in [
            ("system_developer_bytes",json!(11),101),("user_bytes",json!(21),101),
            ("assistant_bytes",json!(31),101),("other_role_bytes",json!(1),101),
            ("message_count",json!(129),100),("non_string_content",json!(3),100),
            ("tool_call_messages",json!(4),100),("declared_tools",json!(6),100),
        ] {
            assert!(parse_diagnostics(&envelope(vec![changed(field,value,total,true)]),&envelope(vec![])).is_err(), "{field}");
        }
        assert!(parse_diagnostics(&envelope(vec![changed("tool_bytes",json!(41),101,false)]),&envelope(vec![])).is_err());
        let data = parse_diagnostics(&envelope(vec![changed("tool_bytes",json!(41),101,true)]),&envelope(vec![])).unwrap();
        assert_eq!(data.observations[0].after.tool_bytes,41);
        let mut unchanged=shape_row(); unchanged["rtk_enabled"]=json!(false);
        assert!(parse_diagnostics(&envelope(vec![unchanged]),&envelope(vec![])).is_ok());
    }
    #[test]
    fn validates_watermarks_and_cross_query_ids_not_insertion_order() {
        let mut a=attempt(ID,1); a["id"]=json!(21);
        assert!(parse_diagnostics(&envelope(vec![shape_row()]),&envelope(vec![a])).is_err());
        let mut a=attempt(ID,1); a["id"]=json!(1);
        assert!(parse_diagnostics(&envelope(vec![shape_row()]),&envelope(vec![a])).is_err());
        let mut usage=envelope(vec![]); usage["nextId"]=json!(19);
        assert!(parse_diagnostics(&envelope(vec![]),&usage).is_err());
        assert!(parse_diagnostics(&envelope(vec![shape_row()]),&envelope(vec![attempt(ID,2),attempt(ID,1)])).is_ok());
    }
    #[test]
    fn unverified_terminal_unknown_and_overflow_fail_closed() {
        let mut a=attempt(ID,1); a["terminal"]=json!("unverified_text_eof"); a["cache_source"]=json!("unverified_terminal");
        a["normalized_prompt_tokens"]=json!("None"); a["normalized_cached_prompt_tokens"]=json!("None");
        let result=parse_diagnostics(&envelope(vec![shape_row()]),&envelope(vec![a])).unwrap();
        assert!(result.observations[0].attempts[0].normalized_pair.is_none());
        let mut a=attempt(ID,1); a["normalized_prompt_tokens"]=json!("Some(4294967296)");
        assert!(parse_diagnostics(&envelope(vec![shape_row()]),&envelope(vec![a])).is_err());
        let mut r=shape_row(); let mut sh:Value=serde_json::from_str(r["before"].as_str().unwrap()).unwrap();
        sh["tool_bytes"]=json!(u64::MAX); r["before"]=json!(sh.to_string());
        assert!(parse_diagnostics(&envelope(vec![r]),&envelope(vec![])).is_err());
        let mut r=shape_row(); let mut sh:Value=serde_json::from_str(r["before"].as_str().unwrap()).unwrap();
        sh.as_object_mut().unwrap().remove("declared_tools"); r["before"]=json!(sh.to_string());
        assert!(parse_diagnostics(&envelope(vec![r]),&envelope(vec![])).is_err());
        assert!(parse_diagnostics(&envelope(vec![]),&envelope(vec![])).unwrap().observations.is_empty());
    }
}
