//! HTTP 端点：每个 `fetch_*` 对应一个 `/admin/*` 路由。
//! 纯逻辑，不碰 egui。

use serde_json::Value;
use std::collections::HashMap;
use std::time::Duration;

use super::dto::*;
use super::parse::{
    parse_day, parse_life, parse_model, parse_model_usage, parse_status, parse_summary,
    s, i, strs, u,
};

/// Explicit connection test: check the authenticated status and, if needed,
/// separately report whether the public heartbeat responds.
pub fn fetch(base: &str) -> Snapshot {
    let mut snapshot = fetch_admin_snapshot(base);
    if !snapshot.ok {
        let (live, detail) = probe_live(base);
        snapshot.live = live;
        snapshot.live_error = detail;
    }
    snapshot
}

/// Frequent polling is independent of the heartbeat worker.
pub fn fetch_admin_snapshot(base: &str) -> Snapshot {
    let started = std::time::Instant::now();
    let mut snapshot = fetch_status(base);
    snapshot.sample_started = Some(started);
    snapshot.status_ms = started.elapsed().as_millis() as u64;
    if snapshot.ok { snapshot.live = Some(true); }
    snapshot
}

/// The old backend ignores the query parameter; newer Harbor skips the unused
/// historical SQL aggregate. Always validate the management response separately.
fn fetch_status(base: &str) -> Snapshot {
    fetch_status_with_timeout(base, Duration::from_secs(6))
}

fn fetch_status_with_timeout(base: &str, timeout: Duration) -> Snapshot {
    let url = format!("{}/admin/status?include_key_waste=false", base.trim_end_matches('/'));
    match super::auth::request("GET", &url).timeout(timeout).call() {
        Ok(resp) => {
            let code = resp.status();
            let mut snapshot = match resp.into_json::<Value>() {
                Ok(v) => match checked_json(v) {
                    Ok(v) if v["version"].as_str().is_some_and(|s| !s.is_empty())
                        && v["providers"].is_array()
                        && v["uptime_seconds"].is_u64() => parse_status(v),
                    Ok(_) => Snapshot::err("Invalid Gateway admin/status response"),
                    Err(e) => Snapshot::err(e),
                },
                Err(e) => Snapshot::err(format!("响应解析失败: {e}")),
            };
            // Keep the transport status even when the JSON contract is invalid.
            snapshot.status_http = Some(code);
            snapshot
        },
        Err(ureq::Error::Status(code, _)) => Snapshot {
            status_http: Some(code),
            ..Snapshot::err(format!("HTTP {code}"))
        },
        Err(e) => Snapshot::err(format!("{e}")),
    }
}

/// A responsive HTTP listener is not proof of an authorized management API.
/// Older gateways without /health/live are explicitly unknown.
pub fn probe_live(base: &str) -> (Option<bool>, Option<String>) {
    let url = format!("{}/health/live", base.trim_end_matches('/'));
    match super::auth::request("GET", &url).timeout(Duration::from_secs(2)).call() {
        Ok(response) => match response.into_json::<Value>() {
            Ok(v) if v["status"].as_str() == Some("ok") => (Some(true), None),
            _ => (None, Some("Unexpected liveness response".into())),
        },
        Err(ureq::Error::Status(code, _)) => (None, Some(format!("Liveness HTTP {code}"))),
        Err(e) => (Some(false), Some(truncate(&e.to_string(), 160))),
    }
}

fn url_of(base: &str, path: &str) -> String {
    format!("{}{}", base.trim_end_matches('/'), path)
}

/// Some Gateway handlers report application failures inside HTTP 200 JSON.
fn checked_json(v: Value) -> Result<Value, String> {
    let error = v.get("error").filter(|e| !e.is_null() && e.as_str() != Some(""));
    if error.is_some() || v.get("success").and_then(Value::as_bool) == Some(false) {
        let detail = error.and_then(Value::as_str)
            .or_else(|| error.and_then(|e| e.get("message")).and_then(Value::as_str))
            .or_else(|| v.get("message").and_then(Value::as_str))
            .unwrap_or("Gateway reported an unsuccessful operation");
        return Err(truncate(detail, 160));
    }
    Ok(v)
}

fn checked_action_body(body: String) -> Result<String, String> {
    if let Ok(v) = serde_json::from_str::<Value>(&body) {
        checked_json(v)?;
    }
    Ok(body)
}

/// POST 动作（validate / restore / refresh）。provider 名与 key_id（指纹）均为 URL 安全字符。
pub fn post_url(base: &str, path: &str) -> Result<String, String> {
    match super::auth::request("POST", &url_of(base, path))
        .timeout(Duration::from_secs(30))
        .call()
    {
        Ok(resp) => resp.into_string().map_err(|e| e.to_string()).and_then(checked_action_body),
        Err(ureq::Error::Status(code, resp)) => {
            let body = resp.into_string().unwrap_or_default();
            Err(format!("HTTP {code} {}", truncate(&body, 120)))
        }
        Err(e) => Err(truncate(&e.to_string(), 160)),
    }
}

/// POST JSON（添加密钥：{"key": "...", "tier": "free"|"paid"}）
pub fn post_json(base: &str, path: &str, body: Value) -> Result<String, String> {
    match super::auth::request("POST", &url_of(base, path))
        .timeout(Duration::from_secs(30))
        .send_json(body)
    {
        Ok(resp) => resp.into_string().map_err(|e| e.to_string()).and_then(checked_action_body),
        Err(ureq::Error::Status(code, resp)) => {
            let body = resp.into_string().unwrap_or_default();
            Err(format!("HTTP {code} {}", truncate(&body, 160)))
        }
        Err(e) => Err(truncate(&e.to_string(), 160)),
    }
}

/// PUT JSON（编辑密钥：替换 key 值，{"key": "..."}）
pub fn put_json(base: &str, path: &str, body: Value) -> Result<String, String> {
    put_json_with_timeout(base, path, body, Duration::from_secs(30))
}

fn put_json_with_timeout(base: &str, path: &str, body: Value, timeout: Duration) -> Result<String, String> {
    match super::auth::request("PUT", &url_of(base, path))
        .timeout(timeout)
        .send_json(body)
    {
        Ok(resp) => resp.into_string().map_err(|e| e.to_string()).and_then(checked_action_body),
        Err(ureq::Error::Status(code, resp)) => {
            let body = resp.into_string().unwrap_or_default();
            Err(format!("HTTP {code} {}", truncate(&body, 160)))
        }
        Err(e) => Err(truncate(&e.to_string(), 160)),
    }
}

/// DELETE（删除密钥）
pub fn delete_url(base: &str, path: &str) -> Result<String, String> {
    match super::auth::request("DELETE", &url_of(base, path))
        .timeout(Duration::from_secs(30))
        .call()
    {
        Ok(resp) => resp.into_string().map_err(|e| e.to_string()).and_then(checked_action_body),
        Err(ureq::Error::Status(code, resp)) => {
            let body = resp.into_string().unwrap_or_default();
            Err(format!("HTTP {code} {}", truncate(&body, 160)))
        }
        Err(e) => Err(truncate(&e.to_string(), 160)),
    }
}


#[derive(Debug, serde::Deserialize)]
pub struct ExactTraceAttempt {
    pub attempt_index: i64,
    pub provider: String,
    pub model: String,
    pub success: bool,
    pub dispatched: Option<bool>,
}

#[derive(Debug, serde::Deserialize)]
pub struct ExactTrace {
    pub observation_id: String,
    pub request_id: String,
    pub attempts: Vec<ExactTraceAttempt>,
}

#[derive(Debug, serde::Deserialize)]
struct ExactTraceEnvelope {
    observation_id: String,
    found: bool,
    trace: Option<ExactTrace>,
}

pub fn canonical_observation_id(id: &str) -> bool {
    let Some(id) = id.strip_prefix("flow-") else { return false; };
    id.len() == 36 && id.bytes().enumerate().all(|(i, b)| {
        if matches!(i, 8 | 13 | 18 | 23) {
            b == b'-'
        } else {
            b.is_ascii_digit() || (b'a'..=b'f').contains(&b)
        }
    })
}

fn parse_exact_trace(value: Value, id: &str) -> Result<Option<ExactTrace>, String> {
    if value.get("trace").is_none() { return Err("轨迹响应格式无效".into()); }
    let envelope: ExactTraceEnvelope =
        serde_json::from_value(value).map_err(|_| "轨迹响应格式无效".to_owned())?;
    if envelope.observation_id != id { return Err("轨迹与所选请求不匹配".into()); }
    match (envelope.found, envelope.trace) {
        (false, None) => Ok(None),
        (true, Some(trace)) if trace.observation_id == id && !trace.attempts.is_empty() => Ok(Some(trace)),
        _ => Err("轨迹与所选请求不匹配".into()),
    }
}

pub fn fetch_exact_trace(base: &str, id: &str) -> Result<Option<ExactTrace>, String> {
    if !canonical_observation_id(id) { return Err("实时观测编号无效".into()); }
    let path = format!("/admin/metadata/request-traces/by-observation/{id}");
    let response = super::auth::request("GET", &url_of(base, &path))
        .timeout(Duration::from_secs(2)).call();
    match response {
        Ok(response) => parse_exact_trace(
            response.into_json::<Value>().map_err(|_| "轨迹响应格式无效".to_owned())?, id),
        Err(ureq::Error::Status(404, _)) => Err("此网关不支持精确轨迹查询".into()),
        Err(ureq::Error::Status(401 | 403, _)) => Err("精确轨迹需要网关管理权限".into()),
        Err(_) => Err("暂无法查询精确轨迹".into()),
    }
}

#[cfg(test)]
mod exact_trace_tests {
    use super::*;
    const ID: &str = "flow-01234567-89ab-cdef-0123-456789abcdef";
    const OTHER: &str = "flow-01234567-89ab-cdef-0123-456789abcdea";

    #[test]
    fn accepts_only_canonical_server_observation_ids() {
        assert!(canonical_observation_id(ID));
        assert!(!canonical_observation_id("client-supplied"));
        assert!(!canonical_observation_id(&ID.to_uppercase()));
        assert!(!canonical_observation_id(&format!("{ID}/..")));
    }

    #[test]
    fn exact_response_requires_both_echoes_and_rejects_legacy_list() {
        let hit = |inner| serde_json::json!({"observation_id":ID,"found":true,
            "trace":{"observation_id":inner,"request_id":"same",
            "attempts":[{"attempt_index":1,"provider":"p","model":"m","success":true,"dispatched":true}]}});
        assert!(parse_exact_trace(hit(ID), ID).unwrap().is_some());
        assert!(parse_exact_trace(hit(OTHER), ID).is_err());
        assert!(parse_exact_trace(serde_json::json!({"traces":[],"total":0}), ID).is_err());
        assert!(parse_exact_trace(serde_json::json!({"observation_id":ID,"found":false}), ID).is_err());
        assert!(parse_exact_trace(serde_json::json!({"observation_id":ID,"found":false,"trace":null}), ID).unwrap().is_none());
        assert!(parse_exact_trace(serde_json::json!({"observation_id":OTHER,"found":false,"trace":null}), ID).is_err());
    }
}

/// GET JSON（读取单把 key 的完整值，用于复制：GET /admin/providers/{p}/keys/{id} → {"key": "..."}）
pub fn get_json(base: &str, path: &str) -> Result<Value, String> {
    match super::auth::request("GET", &url_of(base, path))
        .timeout(Duration::from_secs(15))
        .call()
    {
        Ok(resp) => resp.into_json::<Value>().map_err(|e| e.to_string()).and_then(checked_json),
        Err(ureq::Error::Status(code, _)) => Err(format!("HTTP {code}")),
        Err(e) => Err(truncate(&e.to_string(), 160)),
    }
}

fn truncate(x: &str, n: usize) -> String {
    x.chars().take(n).collect()
}

/// 路径段百分号编码：模型名常含 `/`、`@`、空格等，直接拼进 URL 会破坏路径段。
/// 实测 axum 0.8 对 `%2F` 在路由匹配后解码，故 `01-ai/yi-large` → `01-ai%2Fyi-large`。
pub fn enc_segment(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// 启用集（唯一事实来源）：GET /v1/models 返回的就是闸内模型。
/// 集为空时网关 fail-open（返回发现目录），UI 上表现为「全部启用」，与真实行为一致。
pub fn fetch_enabled_models(base: &str) -> Result<Vec<String>, String> {
    let v = get_json(base, "/v1/models")?;
    let rows = v.get("data").and_then(Value::as_array)
        .ok_or_else(|| "Missing model list in /v1/models response".to_string())?;
    rows.iter().map(|m| m.get("id").and_then(Value::as_str).map(String::from)
        .ok_or_else(|| "Invalid model identifier in /v1/models response".to_string())).collect()
}

/// RTK 压缩累计统计：GET /admin/keys → rtk_totals + rtk_enabled。
/// harbor 0.3.0 起才有；旧网关端点 404 / 字段缺失 → Ok(None)（仪表盘不画卡），
/// 网络错误才返回 Err。
pub fn fetch_rtk(base: &str) -> Result<Option<super::RtkView>, String> {
    let v = get_json(base, "/admin/keys")?;
    let Some(t) = v.get("rtk_totals") else {
        return Ok(None);
    };
    Ok(Some(super::RtkView {
        enabled: v.get("rtk_enabled").and_then(|b| b.as_bool()).unwrap_or(false),
        attempted: t.get("attempted").and_then(|x| x.as_u64()).unwrap_or(0),
        replaced: t.get("replaced").and_then(|x| x.as_u64()).unwrap_or(0),
        unchanged_or_failed: t
            .get("unchanged_or_failed")
            .and_then(|x| x.as_u64())
            .unwrap_or(0),
        saved_chars: t.get("saved_chars").and_then(|x| x.as_u64()).unwrap_or(0),
        elapsed_ms: t.get("elapsed_ms").and_then(|x| x.as_u64()).unwrap_or(0),
        requests: t.get("requests").and_then(|x| x.as_u64()).unwrap_or(0),
    }))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct KeyOperatorState {
    pub(crate) disabled: bool,
    pub(crate) disabled_by_config: Option<bool>,
    pub(crate) in_flight: Option<u64>,
}

pub(crate) struct KeyToggleUpdate {
    pub(crate) live_completed_at: std::time::Instant,
    pub(crate) write: Result<GatePersistence, String>,
    pub(crate) live: Result<KeyOperatorState, String>,
}

fn key_operator_state(v: &Value, provider: &str, fingerprint: &str) -> Result<KeyOperatorState, String> {
    if v["provider"].as_str() != Some(provider) {
        return Err("Unexpected provider in key state response".into());
    }
    let mut rows = v["keys"].as_array().ok_or("Missing key status list")?
        .iter().filter(|k| k["fingerprint"].as_str() == Some(fingerprint));
    let row = rows.next().ok_or("Key was not present in Gateway status")?;
    if rows.next().is_some() { return Err("Duplicate key fingerprint in Gateway status".into()); }
    let disabled = row["operator_disabled"].as_bool().ok_or("Missing operator-disabled status")?;
    Ok(KeyOperatorState {
        disabled,
        disabled_by_config: row["disabled_by_config"].as_bool(),
        in_flight: row["in_flight"].as_u64(),
    })
}

/// A desired-state write and an independent authoritative read, even on rejection or timeout.
/// No retry: the transport may have lost a response after the Gateway applied the change.
pub(crate) fn set_key_disabled(base: &str, provider: &str, fingerprint: &str, disabled: bool) -> KeyToggleUpdate {
    set_key_disabled_with_timeout(base, provider, fingerprint, disabled, Duration::from_secs(5))
}

fn set_key_disabled_with_timeout(base: &str, provider: &str, fingerprint: &str, disabled: bool, timeout: Duration) -> KeyToggleUpdate {
    let path = format!("/admin/providers/{}/keys", enc_segment(provider));
    let write = put_json_with_timeout(base, &format!("{path}/{}/disabled", enc_segment(fingerprint)),
        serde_json::json!({"disabled": disabled}), timeout).and_then(|raw| {
        let v: Value = serde_json::from_str(&raw).map_err(|_| "Invalid key switch response")?;
        if v.get("error").is_some() || v["ok"].as_bool() != Some(true)
            || v["fingerprint"].as_str() != Some(fingerprint)
            || v["disabled"].as_bool() != Some(disabled)
        {
            return Err("Gateway did not acknowledge the requested key switch".into());
        }
        if v.get("persisted").is_some_and(|value| !value.is_boolean()) {
            return Err("Invalid key switch persistence status".into());
        }
        Ok(gate_persistence(&v))
    });
    let live = get_json(base, &format!("{path}/status"))
        .and_then(|value| key_operator_state(&value, provider, fingerprint));
    KeyToggleUpdate { write, live, live_completed_at: std::time::Instant::now() }
}

/// 模型启用/停用（唯一控制点）：POST /admin/providers/{provider}/models/{model}/toggle
pub fn toggle_model(base: &str, provider: &str, model: &str) -> Result<String, String> {
    post_url(
        base,
        &format!(
            "/admin/providers/{}/models/{}/toggle",
            enc_segment(provider),
            enc_segment(model)
        ),
    )
}

/// Read the channel-specific gate, not the global /v1/models projection.
fn gate_enabled(v: &Value, model: &str) -> Result<bool, String> {
    let models = v.get("models").and_then(Value::as_array)
        .ok_or_else(|| "Missing provider gate list".to_string())?;
    if models.iter().any(|v| !v.is_string()) {
        return Err("Invalid provider gate list".into());
    }
    Ok(models.iter().any(|v| v.as_str() == Some(model) || v.as_str() == Some("*")))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GatePersistence {
    Saved,
    AppliedNotSaved,
    Unknown,
}

fn gate_persistence(v: &Value) -> GatePersistence {
    match v.get("persisted").and_then(Value::as_bool) {
        Some(true) => GatePersistence::Saved,
        Some(false) => GatePersistence::AppliedNotSaved,
        None => GatePersistence::Unknown,
    }
}

/// The existing endpoint flips a bit, so check intent before issuing the mutation.
/// Never automatically retry a possibly committed toggle after a transport error.
pub fn set_model_enabled(base: &str, provider: &str, model: &str, desired: bool) -> Result<GatePersistence, String> {
    let path = format!("/admin/providers/{}/gates", enc_segment(provider));
    let before = gate_enabled(&get_json(base, &path)?, model)?;
    let mut persistence = GatePersistence::Unknown;
    if before != desired {
        let raw = toggle_model(base, provider, model)?;
        let v: Value = serde_json::from_str(&raw).map_err(|_| "Toggle response could not be verified; refresh before retrying".to_string())?;
        if v.get("enabled").and_then(Value::as_bool) != Some(desired) {
            return Err("Gateway returned a different model state; refresh before retrying".into());
        }
        persistence = gate_persistence(&v);
    }
    let after = gate_enabled(&get_json(base, &path)?, model)?;
    if after != desired { return Err("Model state read-back differs from requested state".into()); }
    Ok(persistence)
}

#[cfg(test)]
mod gate_confirmation_tests {
    use super::*;

    #[test]
    fn gate_persistence_distinguishes_saved_unsaved_and_legacy() {
        assert_eq!(gate_persistence(&serde_json::json!({"persisted":true})), GatePersistence::Saved);
        assert_eq!(gate_persistence(&serde_json::json!({"persisted":false})), GatePersistence::AppliedNotSaved);
        assert_eq!(gate_persistence(&serde_json::json!({"enabled":false})), GatePersistence::Unknown);
    }

    #[test]
    fn save_requires_affirmative_application_receipt() {
        assert!(check_save_receipt(r#"{"success":true}"#).is_ok());
        assert_eq!(check_save_receipt(r#"{"success":false,"message":"disk unavailable"}"#), Err("disk unavailable".into()));
        assert!(check_save_receipt(r#"{"message":"ok"}"#).is_err());
        assert!(check_save_receipt("<html>ok</html>").is_err());
    }
    #[test]
    fn gate_readback_is_channel_specific_and_handles_wildcard() {
        assert_eq!(gate_enabled(&serde_json::json!({"models":["*"]}), "x"), Ok(true));
        assert_eq!(gate_enabled(&serde_json::json!({"models":["y"]}), "x"), Ok(false));
        assert!(gate_enabled(&serde_json::json!({"error":"offline"}), "x").is_err());
        assert!(gate_enabled(&serde_json::json!({"models":[1]}), "x").is_err());
    }
}


/// 刷新渠道模型（每把 key 做健康检查 + 发现新模型），随后拉取该渠道的最新模型清单。
/// 供密钥页「刷新模型」弹窗使用：一次往返拿到「刷新摘要 + 该渠道模型行」。
///
/// 计数只认刷新响应里真实存在的整数字段；解析不出来时把原始响应前 200 字符
/// 一并回传（`refresh.raw`），由 UI 如实显示「未知」，绝不拿 0 冒充。
pub fn refresh_provider_models(base: &str, provider: &str) -> Result<Value, String> {
    let raw = post_url(
        base,
        &format!("/admin/providers/{}/refresh", enc_segment(provider)),
    )?;
    let refresh: Value = match serde_json::from_str::<Value>(&raw) {
        Ok(v @ Value::Object(_)) => v,
        _ => serde_json::json!({ "raw": truncate(&raw, 200) }),
    };
    let all = get_json(base, "/admin/models/available")?;
    let rows = provider_model_choices(&all, provider)?;
    Ok(serde_json::json!({ "refresh": refresh, "models": rows }))
}

fn provider_model_choices(all: &Value, provider: &str) -> Result<Vec<Value>, String> {
    let array = all["models"].as_array()
        .ok_or_else(|| "Model discovery response missing models array".to_string())?;
    let mut seen = std::collections::HashSet::new();
    let mut rows = Vec::new();
    for row in array.iter().filter(|m| m["provider"].as_str() == Some(provider)) {
        let name = row["model"].as_str().filter(|n| !n.trim().is_empty())
            .ok_or_else(|| "Invalid model discovery identity".to_string())?;
        if !row["enabled"].is_boolean() || !seen.insert(name) {
            return Err("Invalid or duplicate model discovery row; refresh before applying choices".into());
        }
        rows.push(row.clone());
    }
    Ok(rows)
}

/// Reject a stale or changed picker catalog before any member of a batch is
/// mutated. Individual toggles still perform their own gate read-back.
pub fn verify_picker_catalog(base: &str, provider: &str, expected: &[(String, bool)]) -> Result<(), String> {
    let rows = provider_model_choices(&get_json(base, "/admin/models/available")?, provider)?;
    let mut actual = rows.iter().map(|row| (
        row["model"].as_str().unwrap_or_default().to_owned(),
        row["enabled"].as_bool().unwrap_or_default()
    )).collect::<Vec<_>>();
    actual.sort();
    let mut expected = expected.to_vec();
    expected.sort();
    if actual != expected {
        return Err("Model discovery changed; refresh and review choices before applying".into());
    }
    Ok(())
}


/// 熔断器：全部重置
pub fn cb_reset_all(base: &str) -> Result<String, String> {
    post_url(base, "/admin/circuit-breakers/reset-all")
}

/// 熔断器：单个重置
pub fn cb_reset(base: &str, key: &str) -> Result<String, String> {
    post_url(
        base,
        &format!("/admin/circuit-breakers/{}/reset", enc_segment(key)),
    )
}

/// 熔断器：强制打开
pub fn cb_force_open(base: &str, key: &str) -> Result<String, String> {
    post_url(
        base,
        &format!("/admin/circuit-breakers/{}/force-open", enc_segment(key)),
    )
}

/// 保存当前配置到磁盘：POST /admin/save（无 body）
pub fn save_state(base: &str) -> Result<(), String> {
    let body = post_url(base, "/admin/save")?;
    check_save_receipt(&body)
}

fn check_save_receipt(body: &str) -> Result<(), String> {
    let v: Value = serde_json::from_str(body).map_err(|_| "Gateway save response could not be verified".to_string())?;
    let v = checked_json(v)?;
    if v.get("success").and_then(Value::as_bool) != Some(true) {
        return Err("Gateway did not confirm saving to disk".into());
    }
    Ok(())
}

/// 放行清单状态：GET /admin/models/allowlist

pub fn fetch_allowlist(base: &str) -> Result<AllowlistView, String> {
    let v = get_json(base, "/admin/models/allowlist")?;
    Ok(AllowlistView {
        enabled: v["enabled"].as_bool().unwrap_or(false),
        count: v["count"].as_u64().unwrap_or(0) as usize,
        entries: strs(&v["entries"]),
        stale_count: v["stale_count"].as_u64().unwrap_or(0) as usize,
        unreachable_count: v["unreachable_count"].as_u64().unwrap_or(0) as usize,
        note: s(&v["note"]),
    })
}

/// GET /admin/models/available — 全部模型（728 条，按模型名排序）
pub fn fetch_models(base: &str) -> Result<Vec<ModelView>, String> {
    fetch_models_with_auto_proof(base).map(|(rows, _)| rows)
}

fn complete_auto_catalog(v: &Value) -> bool {
    let Some(rows) = v["models"].as_array() else { return false; };
    let mut seen = std::collections::HashSet::new();
    v["object"].as_str() == Some("available_models")
        && v["summary"]["total_models"].as_u64() == Some(rows.len() as u64)
        && rows.iter().all(|row| {
            let (Some(p), Some(m)) = (row["provider"].as_str(), row["model"].as_str()) else { return false; };
            !p.trim().is_empty() && !m.trim().is_empty() && row["enabled"].is_boolean()
                && seen.insert((p, m))
        })
}

pub fn fetch_models_with_auto_proof(base: &str) -> Result<(Vec<ModelView>, bool), String> {
    let v = get_json(base, "/admin/models/available")?;
    let arr = v["models"]
        .as_array()
        .ok_or_else(|| "响应缺少 models 数组".to_string())?;
    let complete = complete_auto_catalog(&v);
    let mut out: Vec<ModelView> = arr.iter().map(parse_model).collect();

    // 近 7 天请求成功率：读 `/admin/metadata/usage?days=7`（请求级 model_usage）。
    // 这是「方案 A」的列：零改动网关，只多一次 GET。
    // 失败不影响主表 —— 拿不到就把成功率留空，UI 显示「—」。
    let usage: HashMap<(String, String), (u64, u64)> =
        get_json(base, "/admin/metadata/usage?days=7")
            .ok()
            .and_then(|u| {
                u["usage"].as_array().map(|arr| {
                    arr.iter()
                        .filter_map(|e| {
                            let provider = e["provider"].as_str()?.to_string();
                            let model = e["model_id"].as_str()?.to_string();
                            let req = e["total_requests"].as_u64()?;
                            let ok = e["total_success"].as_u64()?;
                            if ok > req { return None; }
                            Some(((provider, model), (req, ok)))
                        })
                        .collect::<HashMap<_, _>>()
                })
            })
            .unwrap_or_default();
    for m in &mut out {
        if let Some((req, ok)) = usage.get(&(m.provider.clone(), m.model.clone())) {
            m.requests_7d = *req;
            m.success_rate = if *req > 0 {
                *ok as f64 / *req as f64
            } else {
                0.0
            };
        }
    }

    // 生成速度（tok/s）：读 `/admin/models/families`，variants[] 按 (provider, id)
    // 关联到模型行。与成功率列同款「零改动网关，只多一次 GET」方案；
    // 拿不到就留空，UI 显示「—」。
    let perf: HashMap<(String, String), (f64, u64)> = get_json(base, "/admin/models/families")
        .ok()
        .and_then(|f| {
            f["families"].as_array().map(|fams| {
                fams.iter()
                    .filter_map(|fam| fam["variants"].as_array())
                    .flatten()
                    .filter_map(|vt| {
                        let provider = vt["provider"].as_str()?.to_string();
                        let id = vt["id"].as_str()?.to_string();
                        let t = vt["generation_tokens_per_second"].as_f64()?;
                        let samples = vt["performance_samples"].as_u64().unwrap_or(0);
                        Some(((provider, id), (t, samples)))
                    })
                    .collect::<HashMap<_, _>>()
            })
        })
        .unwrap_or_default();
    for m in &mut out {
        if let Some((t, samples)) = perf.get(&(m.provider.clone(), m.model.clone())) {
            m.tok_s = Some(*t);
            m.perf_samples = Some(*samples);
        }
    }

    out.sort_by_cached_key(|m| (m.model.to_lowercase(), m.provider.clone()));
    Ok((out, complete))
}


pub fn fetch_provider_models(base: &str, provider: &str) -> Result<ProviderModelsView, String> {
    let path = format!("/admin/providers/{}/models", enc_segment(provider));
    let v = get_json(base, &path)?;
    let arr = v["models"]
        .as_array()
        .ok_or_else(|| "响应缺少 models 数组".to_string())?;
    let mut models: Vec<ProviderModelView> = arr
        .iter()
        .map(|m| ProviderModelView {
            id: s(&m["id"]),
            enabled: m["enabled"].as_bool().unwrap_or(false),
            available: m["available"].as_bool().unwrap_or(false),
            key_count: u(&m["key_count"]),
            context_window: m["context_window"].as_u64(),
        })
        .collect();
    models.sort_by(|a, b| a.id.to_lowercase().cmp(&b.id.to_lowercase()));
    Ok(ProviderModelsView {
        provider: provider.to_string(),
        enabled_count: u(&v["enabled_count"]),
        total: u(&v["total"]),
        models,
    })
}

/// GET /admin/metadata — 元数据统计（错误分类 / 失败模型 / 学习到的限流）
pub fn fetch_analytics(base: &str) -> Result<AnalyticsView, String> {
    let v = get_json(base, "/admin/metadata")?;
    parse_analytics(&v)
}

// Missing / malformed metadata is not a known zero. Match the Core summary
// contract, retaining compatibility with complete legacy bodies without enabled.
fn parse_analytics(v: &Value) -> Result<AnalyticsView, String> {
    if v.get("enabled").is_some_and(|enabled| enabled.as_bool() != Some(true)) {
        return Err("Metadata statistics unavailable".into());
    }
    let count = |field: &str| v[field].as_u64()
        .ok_or_else(|| format!("Invalid metadata count: {field}"));
    let categories = v["error_categories"].as_object()
        .ok_or_else(|| "Invalid metadata error categories".to_string())?;
    let mut error_categories = Vec::new();
    for (name, value) in categories {
        let n = value.as_u64().ok_or_else(|| "Invalid metadata category count".to_string())?;
        error_categories.push((name.clone(), n));
    }
    error_categories.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let rows = v["top_failing_models"].as_array()
        .ok_or_else(|| "Invalid metadata failure rows".to_string())?;
    let mut top_failing = Vec::new();
    for row in rows {
        let name = row["model"].as_str().filter(|s| !s.trim().is_empty())
            .ok_or_else(|| "Invalid metadata failure model".to_string())?;
        let n = row["errors"].as_u64().ok_or_else(|| "Invalid metadata failure count".to_string())?;
        top_failing.push((name.to_string(), n));
    }
    top_failing.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    Ok(AnalyticsView {
        total_models: count("total_models")?,
        usage_records: count("usage_records")?,
        error_total: count("error_total")?,
        learned_rate_limits: count("learned_rate_limits")?,
        with_vision: count("with_vision")?,
        with_pricing: count("with_pricing")?,
        with_context_window: count("with_context_window")?,
        synced_sources: count("synced_sources")?,
        error_categories,
        top_failing,
    })
}

#[cfg(test)]
#[test]
fn metadata_summary_requires_reported_counts_and_collections() {
    let fixture = serde_json::json!({
        "enabled": true, "total_models": 0, "usage_records": 0, "error_total": 0,
        "learned_rate_limits": 0, "with_vision": 0, "with_pricing": 0,
        "with_context_window": 0, "synced_sources": 0,
        "error_categories": {}, "top_failing_models": []
    });
    let data = parse_analytics(&fixture).unwrap();
    assert_eq!(data.total_models, 0);
    assert!(data.error_categories.is_empty() && data.top_failing.is_empty());
    for field in ["total_models", "usage_records", "error_total", "learned_rate_limits",
        "with_vision", "with_pricing", "with_context_window", "synced_sources",
        "error_categories", "top_failing_models"] {
        let mut missing = fixture.clone();
        missing.as_object_mut().unwrap().remove(field);
        assert!(parse_analytics(&missing).is_err(), "{field}");
        let mut invalid = fixture.clone();
        invalid[field] = serde_json::json!("0");
        assert!(parse_analytics(&invalid).is_err(), "{field}");
    }
    let mut disabled = fixture.clone();
    disabled["enabled"] = serde_json::json!(false);
    assert!(parse_analytics(&disabled).is_err());
    let mut malformed = fixture.clone();
    malformed["top_failing_models"] = serde_json::json!([{"model":"m","errors":null}]);
    assert!(parse_analytics(&malformed).is_err());
    malformed["top_failing_models"] = serde_json::json!([]);
    malformed["error_categories"] = serde_json::json!({"transport":-1});
    assert!(parse_analytics(&malformed).is_err());
}

/// GET /admin/config — 只读配置概览（用于设置页）
pub fn fetch_config(base: &str) -> Result<ConfigView, String> {
    let v = get_json(base, "/admin/config")?;
    let routing = &v["routing"];
    let adaptive = &v["adaptive_routing"];
    let watcher = &v["watcher"];
    let server = &v["server"];
    let fallback: Vec<String> = v["fallback"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    let mut agent_models: Vec<(String, String)> = v["agents"]
        .as_object()
        .map(|o| {
            o.iter()
                .map(|(k, x)| (k.clone(), s(&x["default_model"])))
                .collect()
        })
        .unwrap_or_default();
    agent_models.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(ConfigView {
        strategy: s(&routing["strategy"]),
        fail_threshold: u(&routing["fail_threshold"]),
        cooldown_seconds: u(&routing["cooldown_seconds"]),
        auto_discover: routing["auto_discover"].as_bool().unwrap_or(false),
        adaptive_enabled: adaptive["enabled"].as_bool().unwrap_or(false),
        candidate_limit: u(&adaptive["candidate_limit"]),
        learning_window_days: u(&adaptive["learning_window_days"]),
        allow_paid: adaptive["allow_paid"].as_bool().unwrap_or(false),
        exclude_models: adaptive["exclude_models"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default(),
        fallback,
        provider_count: v["providers"].as_object().map(|o| o.len()).unwrap_or(0),
        model_count: v["models"].as_object().map(|o| o.len()).unwrap_or(0),
        watcher_enabled: watcher["enabled"].as_bool().unwrap_or(false),
        watcher_interval: u(&watcher["interval_seconds"]),
        server_host: s(&server["host"]),
        server_port: u(&server["port"]),
        max_concurrent: u(&server["max_concurrent_requests"]),
        request_timeout: u(&server["request_timeout"]),
        log_level: s(&server["log_level"]),
        agent_models,
    })
}

/// 后台轮询线程：默认每 3s 拉一次 /admin/status，收到 Cmd 立即重拉。
/// 数据经 channel 进 UI 线程；网络永不阻塞 UI。

// Required accounting fields must be present and numeric; never turn malformed data into zero.
fn validate_usage_counts(v: &Value) -> Result<(), String> {
    for key in ["total_requests", "total_success", "total_errors"] {
        if !v[key].is_u64() { return Err(format!("Missing or invalid usage field: {key}")); }
    }
    Ok(())
}

/// Only the summary and model distribution; histories refresh independently.
pub fn fetch_usage(base: &str, range: DashboardRange) -> Result<UsageView, String> {
    if range == DashboardRange::Day {
        let value = get_json(base, "/admin/metadata/usage/daily?days=1&by_model=true")?;
        return parse_today_usage(&value);
    }
    let window = range.days();
    let meta = get_json(base, &format!("/admin/metadata/usage?days={window}"))?;
    if !meta["lifetime"].is_object() || !meta["summary"].is_object() {
        return Err("Usage summary or lifetime statistics unavailable".to_string());
    }
    validate_usage_counts(&meta["lifetime"])?;
    validate_usage_counts(&meta["summary"])?;
    if meta["summary"]["window_days"].as_i64().is_some_and(|days| days != window) {
        return Err("Gateway returned a different usage window".into());
    }
    let life = parse_life(&meta["lifetime"]);
    let summary = parse_summary(&meta["summary"]);
    let model_rows = meta["usage"].as_array()
        .ok_or_else(|| "Missing model usage records".to_string())?;
    for row in model_rows { validate_usage_counts(row)?; }
    let mut models: Vec<ModelUsage> = model_rows.iter().map(parse_model_usage).collect();
    models.sort_by(|a, b| b.total_tokens.cmp(&a.total_tokens));
    Ok(UsageView { life, summary, models, range })
}


/// Analytics needs lifetime totals, independently of the Dashboard range.
pub fn fetch_analytics_lifetime(base: &str) -> Result<LifeView, String> {
    // The dedicated endpoint reads only the persisted all-time aggregate.
    let meta = get_json(base, "/admin/metadata/usage/lifetime")?;
    let life = &meta["lifetime"];
    validate_usage_counts(life)?;
    for field in ["total_prompt_tokens", "total_completion_tokens"] {
        if !life[field].is_u64() {
            return Err(format!("Missing or invalid usage field: {field}"));
        }
    }
    let view = parse_life(life);
    if view.prompt_tokens.checked_add(view.completion_tokens).is_none() {
        return Err("Invalid lifetime token total".into());
    }
    Ok(view)
}

fn parse_today_usage(v: &Value) -> Result<UsageView, String> {
    if v["date_basis"].as_str() != Some("gateway_local") || v["window_days"].as_u64() != Some(1) {
        return Err("Gateway-local daily usage is unavailable".to_owned());
    }
    let response = parse_model_usage_week(v)?;
    if response.dates.len() != 1 {
        return Err("Gateway must return exactly one daily usage bucket".to_owned());
    }
    let rows = response.models.ok_or_else(|| "Gateway did not return daily model usage".to_owned())?;
    let day = &v["days"][0];
    validate_usage_counts(day)?;
    for field in ["total_prompt_tokens", "total_completion_tokens", "reported_prompt_tokens",
        "reported_completion_tokens", "estimated_prompt_tokens", "estimated_completion_tokens", "token_reported_requests"] {
        if day[field].as_u64().is_none() { return Err(format!("Missing or invalid daily usage field: {field}")); }
    }
    let mut models: Vec<_> = rows.into_iter().map(|row| {
        let (total_tokens, reported_tokens, estimated_tokens) = (row.tokens(), row.reported(), row.estimated());
        ModelUsage { model_id: row.model_id, provider: row.provider, total_tokens,
            reported_tokens, estimated_tokens, requests: row.total_requests, ..Default::default() }
    }).collect();
    models.sort_by(|a, b| b.total_tokens.cmp(&a.total_tokens)
        .then_with(|| a.provider.cmp(&b.provider)).then_with(|| a.model_id.cmp(&b.model_id)));
    let requests = u(&day["total_requests"]);
    let reported_requests = u(&day["token_reported_requests"]);
    if reported_requests > requests { return Err("Invalid reported request coverage".to_owned()); }
    let sum = |a: &str, b: &str| u(&day[a]).saturating_add(u(&day[b]));
    Ok(UsageView {
        summary: UsageSummary {
            requests, success: u(&day["total_success"]), errors: u(&day["total_errors"]),
            total_tokens: sum("total_prompt_tokens", "total_completion_tokens"),
            reported_tokens: sum("reported_prompt_tokens", "reported_completion_tokens"),
            estimated_tokens: sum("estimated_prompt_tokens", "estimated_completion_tokens"),
            reported_requests,
            coverage: (requests != 0).then(|| reported_requests as f64 / requests as f64),
            window_days: 1, ..Default::default()
        },
        models, range: DashboardRange::Day, ..Default::default()
    })
}

fn fetch_usage_days(base: &str, days: u32) -> Result<Vec<DayView>, String> {
    let v = get_json(base, &format!("/admin/metadata/usage/daily?days={days}"))?;
    let rows = v["days"].as_array().ok_or_else(|| "Missing daily usage buckets".to_string())?;
    for row in rows {
        validate_usage_counts(row)?;
        if row["date"].as_str().and_then(|d| chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").ok()).is_none() {
            return Err("Missing or invalid daily usage date".into());
        }
    }
    let mut out: Vec<_> = rows.iter().map(parse_day).collect();
    out.sort_by(|a, b| a.date.cmp(&b.date));
    Ok(out)
}

pub fn fetch_usage_week(base: &str) -> Result<Vec<DayView>, String> { fetch_usage_days(base, 7) }
pub fn fetch_usage_year(base: &str) -> Result<Vec<DayView>, String> { fetch_usage_days(base, 365) }

pub fn fetch_model_usage_week(base: &str) -> Result<ModelUsageWeek, String> {
    let v = get_json(base, "/admin/metadata/usage/daily?days=7&by_model=true")?;
    parse_model_usage_week(&v)
}

fn parse_model_usage_week(v: &Value) -> Result<ModelUsageWeek, String> {
    let days = v
        .get("days")
        .and_then(Value::as_array)
        .ok_or_else(|| "Missing daily usage buckets".to_string())?;
    let Some(raw_models) = v.get("models") else {
        return Ok(ModelUsageWeek::default());
    };
    let mut dates = Vec::with_capacity(days.len());
    for day in days {
        let date = day["date"].as_str().ok_or("Missing daily usage date")?;
        let parsed = chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d")
            .map_err(|_| "Invalid daily usage date")?;
        if parsed.format("%Y-%m-%d").to_string() != date {
            return Err("Non-canonical daily usage date".into());
        }
        dates.push(date.to_string());
    }
    dates.sort_unstable();
    if dates.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err("Duplicate daily usage date".into());
    }
    let models: Vec<ModelUsageDay> =
        serde_json::from_value(raw_models.clone()).map_err(|e| format!("Invalid model usage: {e}"))?;
    let mut seen = std::collections::HashSet::new();
    for row in &models {
        if dates.binary_search(&row.date).is_err()
            || row.provider.trim().is_empty()
            || row.model_id.trim().is_empty()
            || !seen.insert((&row.date, &row.provider, &row.model_id))
        {
            return Err("Invalid or duplicate model usage bucket".into());
        }
    }
    Ok(ModelUsageWeek {
        dates,
        models: Some(models),
    })
}

#[cfg(test)]
mod daily_model_usage_tests {
    use super::*;
    use serde_json::json;

    fn bucket(provider: &str, day: &str, total: u64) -> Value {
        json!({
            "provider": provider, "model_id": "same-model", "date": day,
            "total_requests": 4, "total_prompt_tokens": total, "total_completion_tokens": 10,
            "token_reported_requests": 2, "reported_prompt_tokens": 12,
            "reported_completion_tokens": 8, "estimated_prompt_tokens": 5,
            "estimated_completion_tokens": 2,
        })
    }

    #[test]
    fn today_requires_one_exact_gateway_local_bucket_and_keeps_model_totals() {
        let mut day = bucket("a", "2026-12-16", 50);
        day["total_success"] = json!(3);
        day["total_errors"] = json!(1);
        let mut payload = json!({"date_basis":"gateway_local","window_days":1,
            "days":[day], "models":[bucket("a", "2026-12-16", 50)]});
        let usage = parse_today_usage(&payload).unwrap();
        assert_eq!(usage.range, DashboardRange::Day);
        assert_eq!((usage.summary.requests, usage.summary.success, usage.summary.errors, usage.summary.total_tokens), (4, 3, 1, 60));
        assert_eq!(usage.models[0].total_tokens, 60);
        assert_eq!(usage.summary.coverage, Some(0.5));
        payload["days"].as_array_mut().unwrap().push(json!({"date":"2026-12-15"}));
        assert!(parse_today_usage(&payload).is_err());
        assert!(parse_today_usage(&json!({"days":[],"models":[]})).is_err());
    }

    #[test]
    fn daily_model_parser_keeps_gateway_dates_and_providers() {
        let usage = parse_model_usage_week(&json!({
            "days": [{"date":"2026-12-16"},{"date":"2026-12-15"}],
            "models": [bucket("a", "2026-12-15", 50), bucket("b", "2026-12-16", 100)]
        })).unwrap();
        assert_eq!(usage.dates, ["2026-12-15", "2026-12-16"]);
        let rows = usage.models.unwrap();
        assert_eq!((rows[0].provider.as_str(), rows[0].tokens()), ("a", 60));
        assert_eq!((rows[1].provider.as_str(), rows[1].tokens()), ("b", 110));
        assert_eq!((rows[1].reported(), rows[1].estimated()), (20, 7));
        assert!(rows[1].tokens() > rows[1].reported() + rows[1].estimated());
    }

    #[test]
    fn daily_model_parser_distinguishes_old_empty_and_malformed() {
        let days = json!([{"date":"2026-12-16"}]);
        assert!(parse_model_usage_week(&json!({"days":days})).unwrap().models.is_none());
        assert!(parse_model_usage_week(&json!({"days":days,"models":[]})).unwrap().models.unwrap().is_empty());
        assert!(parse_model_usage_week(&json!({"error":"read failed"})).is_err());
        assert!(parse_model_usage_week(&json!({"days":days,"models":[{}]})).is_err());
        assert!(parse_model_usage_week(&json!({"days":days,"models":[bucket("a","2026-12-15",50)]})).is_err());
        let a = bucket("a", "2026-12-16", 50);
        assert!(parse_model_usage_week(&json!({"days":days,"models":[a,a]})).is_err());
    }
}

pub fn fetch_usage_hours(base: &str) -> Result<Vec<HourView>, String> {
    let v = get_json(base, "/admin/metadata/usage/hourly?hours=24")?;
    parse_usage_hours(&v)
}

fn parse_usage_hours(v: &Value) -> Result<Vec<HourView>, String> {
    let rows = v["hours"].as_array().ok_or_else(|| "Missing hourly usage buckets".to_string())?;
    let optional_count = |row: &Value, key: &str| -> Result<Option<u64>, String> {
        match row.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(value) => value.as_u64().map(Some).ok_or_else(|| format!("Invalid hourly token field: {key}")),
        }
    };
    rows.iter().map(|row| {
        validate_usage_counts(row)?;
        let hour = row["hour"].as_str().filter(|h| !h.is_empty()).ok_or("Missing hourly usage time")?;
        Ok(HourView {
            hour: hour.to_owned(),
            requests: u(&row["total_requests"]),
            errors: u(&row["total_errors"]),
            prompt_tokens: optional_count(row, "total_prompt_tokens")?,
            completion_tokens: optional_count(row, "total_completion_tokens")?,
        })
    }).collect()
}

#[cfg(test)]
mod hourly_token_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn hourly_parser_preserves_real_counts_and_legacy_unknowns() {
        let mut row = json!({"hour":"2026-12-24 10:00:00","total_requests":2,"total_success":1,"total_errors":1,
            "total_prompt_tokens":100,"total_completion_tokens":0});
        let parse = |r: &Value| parse_usage_hours(&json!({"hours":[r]}));
        let known = parse(&row).unwrap().remove(0);
        assert_eq!((known.requests,known.errors,known.prompt_tokens,known.completion_tokens),(2,1,Some(100),Some(0)));
        row.as_object_mut().unwrap().remove("total_prompt_tokens");
        row["total_completion_tokens"]=Value::Null;
        let unknown = parse(&row).unwrap().remove(0);
        assert_eq!((unknown.requests,unknown.errors,unknown.prompt_tokens,unknown.completion_tokens),(2,1,None,None));
        row["total_prompt_tokens"]=json!(0);
        assert_eq!(parse(&row).unwrap()[0].prompt_tokens,Some(0));
        for invalid in [json!(-1),json!("0"),json!(1.25),json!({})] {
            row["total_prompt_tokens"]=invalid;
            assert!(parse(&row).is_err());
        }
        assert!(parse_usage_hours(&json!({"hours":[]})).unwrap().is_empty());
        assert!(parse_usage_hours(&json!({"error":"failed"})).is_err());
    }
}

// ── 可靠性 ───────────────────────────────────────────────────────────

// The Core emits explicit collections and counts; malformed HTTP 200
// must not become a successful empty read or fabricated failed attempt.
fn reliability_rows<'a>(v: &'a Value, field: &str) -> Result<&'a Vec<Value>, String> {
    let rows = v[field].as_array().ok_or_else(|| format!("Missing reliability collection: {field}"))?;
    if v["total"].as_u64() != Some(rows.len() as u64) {
        return Err(format!("Invalid reliability collection total: {field}"));
    }
    Ok(rows)
}

fn rel_count(v: &Value, field: &str) -> Result<u64, String> {
    v[field].as_u64().ok_or_else(|| format!("Invalid reliability count: {field}"))
}
fn rel_text(v: &Value, field: &str) -> Result<String, String> {
    v[field].as_str().map(str::to_owned).ok_or_else(|| format!("Invalid reliability text: {field}"))
}
fn rel_optional_text(v: &Value, field: &str) -> Result<String, String> {
    if v[field].is_null() { Ok(String::new()) } else { rel_text(v, field) }
}
fn rel_optional_count(v: &Value, field: &str) -> Result<Option<u64>, String> {
    if v[field].is_null() { Ok(None) } else { rel_count(v, field).map(Some) }
}
fn rel_optional_time(v: &Value, field: &str) -> Result<Option<i64>, String> {
    if v[field].is_null() { Ok(None) } else {
        v[field].as_i64().map(Some).ok_or_else(|| format!("Invalid reliability timestamp: {field}"))
    }
}

pub fn fetch_analysis(base: &str) -> Result<AnalysisView, String> {
    parse_reliability_analysis(&get_json(base, "/admin/metadata/attempts/analyze?limit=200")?)
}
fn parse_reliability_analysis(v: &Value) -> Result<AnalysisView, String> {
    let a = &v["analysis"];
    let total_attempts = rel_count(a, "total_attempts")?;
    let successful_attempts = rel_count(a, "successful_attempts")?;
    let failed_attempts = rel_count(a, "failed_attempts")?;
    let fallback_attempts = rel_count(a, "fallback_attempts")?;
    let rows = parse_reliability_attempts(v)?;
    if successful_attempts.checked_add(failed_attempts) != Some(total_attempts)
        || fallback_attempts > total_attempts || rows.len() as u64 != total_attempts
        || rows.iter().filter(|row| row.success).count() as u64 != successful_attempts
        || rows.iter().filter(|row| row.fallback).count() as u64 != fallback_attempts {
        return Err("Inconsistent attempt analysis counts".into());
    }
    let mut top_error_categories: Vec<(String, u64)> = a["top_error_categories"]
        .as_array().ok_or("Missing analysis error categories")?.iter().map(|e| {
            Ok((rel_text(e, "category")?, rel_count(e, "count")?))
        }).collect::<Result<_, String>>()?;
    if top_error_categories.iter().try_fold(0u64, |n, (_, count)| n.checked_add(*count)).is_none_or(|n| n > failed_attempts) {
        return Err("Inconsistent error category counts".into());
    }
    top_error_categories.sort_by(|a, b| b.1.cmp(&a.1));
    let recommendations = a["recommendations"].as_array().ok_or("Missing analysis recommendations")?
        .iter().map(|e| e.as_str().map(str::to_owned).ok_or_else(|| "Invalid analysis recommendation".to_string()))
        .collect::<Result<Vec<_>, _>>()?;
    let hot_deployments = a["hot_deployments"].as_array().ok_or("Missing analysis deployments")?
        .iter().map(|h| {
            let attempts = rel_count(h, "attempts")?;
            let failures = rel_count(h, "failures")?;
            if failures > attempts || attempts > total_attempts {
                return Err("Inconsistent hot deployment counts".into());
            }
            Ok(HotDep {
                deployment: rel_text(h, "deployment")?, provider: rel_text(h, "provider")?,
                model_id: rel_text(h, "model_id")?, key_id: rel_text(h, "key_id")?,
                attempts, failures, last_error_category: rel_optional_text(h, "last_error_category")?,
                last_http_status: rel_optional_count(h, "last_http_status")?,
            })
        }).collect::<Result<Vec<_>, String>>()?;
    Ok(AnalysisView { total_attempts, successful_attempts, failed_attempts, fallback_attempts,
        top_error_categories, recommendations, hot_deployments })
}

pub fn fetch_attempts(base: &str) -> Result<Vec<AttemptView>, String> {
    parse_reliability_attempts(&get_json(base, "/admin/metadata/attempts?limit=200")?)
}
fn parse_reliability_attempts(v: &Value) -> Result<Vec<AttemptView>, String> {
    reliability_rows(v, "attempts")?.iter().map(|x| {
        Ok(AttemptView {
            id: rel_count(x, "id")?, provider: rel_text(x, "provider")?,
            model_id: rel_text(x, "model_id")?, key_id: rel_text(x, "key_id")?,
            attempt_index: rel_count(x, "attempt_index")?,
            success: x["success"].as_bool().ok_or("Invalid attempt success")?,
            fallback: x["fallback"].as_bool().ok_or("Invalid attempt fallback")?,
            http_status: rel_optional_count(x, "http_status")?,
            error_category: rel_optional_text(x, "error_category")?,
            error_message: rel_optional_text(x, "error_message")?,
            cooldown_seconds: rel_optional_count(x, "cooldown_seconds")?.unwrap_or(0),
            created_at: x["created_at"].as_i64().ok_or("Invalid attempt timestamp")?,
        })
    }).collect()
}

pub fn fetch_deployments(base: &str) -> Result<Vec<DeploymentView>, String> {
    parse_reliability_deployments(&get_json(base, "/admin/metadata/deployments")?)
}
fn parse_reliability_deployments(v: &Value) -> Result<Vec<DeploymentView>, String> {
    reliability_rows(v, "deployments")?.iter().map(|x| {
        Ok(DeploymentView {
            provider: rel_text(x, "provider")?, model_id: rel_text(x, "model_id")?,
            key_id: rel_text(x, "key_id")?, success_count: rel_count(x, "success_count")?,
            error_count: rel_count(x, "error_count")?, consecutive_failures: rel_count(x, "consecutive_failures")?,
            last_error_category: rel_optional_text(x, "last_error_category")?,
            last_http_status: rel_optional_count(x, "last_http_status")?,
            last_error_at: rel_optional_time(x, "last_error_at")?,
            last_success_at: rel_optional_time(x, "last_success_at")?,
            cooldown_until: rel_optional_time(x, "cooldown_until")?,
        })
    }).collect()
}

pub fn fetch_errors(base: &str) -> Result<Vec<ErrRow>, String> {
    parse_reliability_errors(&get_json(base, "/admin/metadata/errors")?)
}
fn parse_reliability_errors(v: &Value) -> Result<Vec<ErrRow>, String> {
    reliability_rows(v, "errors")?.iter().map(|x| {
        Ok(ErrRow { category: rel_text(x, "category")?, provider: rel_text(x, "provider")?,
            model_id: rel_text(x, "model_id")?, total: rel_count(x, "total")? })
    }).collect()
}

#[test]
fn reliability_parser_distinguishes_empty_missing_invalid_and_false() {
    use serde_json::json;
    assert!(parse_reliability_attempts(&json!({"attempts":[],"total":0})).unwrap().is_empty());
    assert!(parse_reliability_attempts(&json!({"total":0})).is_err());
    assert!(parse_reliability_deployments(&json!({"deployments":[],"total":1})).is_err());
    assert!(parse_reliability_errors(&json!({"errors":[{"category":"x","provider":"p","model_id":"m","total":-1}],"total":1})).is_err());
    let mut row = json!({"id":1,"provider":"p","model_id":"m","key_id":"k","attempt_index":0,
        "success":false,"fallback":false,"http_status":null,"created_at":1});
    let rows = |r: &Value| json!({"attempts":[r],"total":1});
    let parsed = parse_reliability_attempts(&rows(&row)).unwrap();
    assert!(!parsed[0].success && !parsed[0].fallback);
    row.as_object_mut().unwrap().remove("success");
    assert!(parse_reliability_attempts(&rows(&row)).is_err());
    row["success"] = json!(true);
    row["http_status"] = json!("200");
    assert!(parse_reliability_attempts(&rows(&row)).is_err());
    let mut a = json!({"attempts":[],"total":0,"analysis":{"total_attempts":0,"successful_attempts":0,
        "failed_attempts":0,"fallback_attempts":0,"top_error_categories":[],"recommendations":[],"hot_deployments":[]}});
    assert_eq!(parse_reliability_analysis(&a).unwrap().total_attempts, 0);
    a["analysis"]["fallback_attempts"] = json!(1);
    assert!(parse_reliability_analysis(&a).is_err());
    a["analysis"]["fallback_attempts"] = json!(0);
    a["analysis"].as_object_mut().unwrap().remove("recommendations");
    assert!(parse_reliability_analysis(&a).is_err());
}
 
// ── 元数据 / 知识库 ──────────────────────────────────────────────────

pub fn fetch_meta_models(base: &str) -> Result<Vec<MetaModelView>, String> {
    parse_meta_models(&get_json(base, "/admin/metadata/models")?)
}

fn parse_meta_models(v: &Value) -> Result<Vec<MetaModelView>, String> {
    let a = v["models"].as_array().ok_or_else(|| "Missing/invalid metadata models array".to_owned())?;
    if a.iter().any(|x| ["provider", "model_id"].iter().any(|k| !x[*k].as_str().is_some_and(|s| !s.trim().is_empty()))) { return Err("Invalid metadata model identity".into()); }
    Ok({
            a.iter()
                .map(|x| MetaModelView {
                    provider: s(&x["provider"]),
                    model_id: s(&x["model_id"]),
                    display_name: s(&x["display_name"]),
                    context_window: x["context_window"].as_u64(),
                    max_completion_tokens: x["max_completion_tokens"].as_u64(),
                    pricing_prompt: x["pricing_prompt"].as_f64().filter(|n| n.is_finite() && *n >= 0.0),
                    pricing_completion: x["pricing_completion"].as_f64().filter(|n| n.is_finite() && *n >= 0.0),
                    supports_tools: x["supports_tools"].as_bool(),
                    supports_vision: x["supports_vision"].as_bool(),
                    supports_reasoning: x["supports_reasoning"].as_bool(),
                    modality: s(&x["architecture_modality"]),
                    last_updated_at: i(&x["last_updated_at"]),
                })
                .collect()
        })
}

pub fn fetch_sync(base: &str) -> Result<Vec<SyncView>, String> {
    parse_sync(&get_json(base, "/admin/metadata/sync")?)
}

fn parse_sync(v: &Value) -> Result<Vec<SyncView>, String> {
    let a = v["sources"].as_array().ok_or_else(|| "Missing/invalid metadata sources array".to_owned())?;
    if a.iter().any(|x| !x["source_name"].as_str().is_some_and(|s| !s.trim().is_empty()) || ["items_found", "items_updated"].iter().any(|k| x[*k].as_u64().is_none()) || !x.get("error_message").is_some_and(|v| v.is_null() || v.is_string())) { return Err("Invalid metadata sync entry".into()); }
    Ok({
            a.iter()
                .map(|x| SyncView {
                    source: s(&x["source_name"]),
                    items_found: u(&x["items_found"]),
                    items_updated: u(&x["items_updated"]),
                    last_sync_at: i(&x["last_sync_at"]),
                    error: x["error_message"].as_str().map(String::from),
                })
                .collect()
        })
}

pub fn fetch_families(base: &str) -> Result<Vec<FamilyView>, String> {
    parse_families(&get_json(base, "/admin/models/families")?)
}

fn parse_families(v: &Value) -> Result<Vec<FamilyView>, String> {
    let a = v["families"].as_array().ok_or_else(|| "Missing/invalid metadata families array".to_owned())?;
    if a.iter().any(|x| !x["id"].as_str().is_some_and(|s| !s.trim().is_empty()) || x["provider_count"].as_u64().is_none() || !x["providers"].as_array().is_some_and(|v| v.iter().all(|p| p.as_str().is_some_and(|s| !s.trim().is_empty())))) { return Err("Invalid model family entry".into()); }
    Ok({
            a.iter()
                .map(|x| {
                    // tok/s 取该 family 所有变体里的最大值（family 是跨 provider 的同源模型组，
                    // 用户关心的是「这个模型最快能跑多快」）。
                    let mut max_tok_s: Option<f64> = None;
                    let mut max_samples: Option<u64> = None;
                    if let Some(variants) = x["variants"].as_array() {
                        for vt in variants {
                            if let Some(t) = vt["generation_tokens_per_second"].as_f64() {
                                max_tok_s = Some(max_tok_s.map_or(t, |m| m.max(t)));
                            }
                            if let Some(n) = vt["performance_samples"].as_u64() {
                                max_samples = Some(max_samples.map_or(n, |m| m.max(n)));
                            }
                        }
                    }
                    FamilyView {
                        id: s(&x["id"]),
                        provider_count: u(&x["provider_count"]),
                        providers: strs(&x["providers"]),
                        max_context_window: x["max_context_window"].as_u64(),
                        max_tok_s,
                        max_performance_samples: max_samples,
                    }
                })
                .collect()
        })
}

#[cfg(test)]
#[test]
fn metadata_catalog_reports_require_valid_arrays_and_rows() {
    use serde_json::json;
    assert!(parse_meta_models(&json!({"models":[]})).unwrap().is_empty());
    assert!(parse_sync(&json!({"sources":[]})).unwrap().is_empty());
    assert!(parse_families(&json!({"families":[]})).unwrap().is_empty());
    for bad in [json!({}), json!({"models":{},"sources":{},"families":{}}), json!({"models":[{}],"sources":[{}],"families":[{}]})] {
        assert!(parse_meta_models(&bad).is_err());
        assert!(parse_sync(&bad).is_err());
        assert!(parse_families(&bad).is_err());
    }
    let models = parse_meta_models(&json!({"models":[{"provider":"p","model_id":"m","supports_tools":true,"supports_vision":false,"supports_reasoning":false,"pricing_prompt":-1,"pricing_completion":0}]})).unwrap();
    assert_eq!(models[0].supports_tools, Some(true));
    assert_eq!(models[0].supports_vision, Some(false));
    let unknown = parse_meta_models(&json!({"models":[{"provider":"p","model_id":"m","supports_vision":null}]})).unwrap();
    assert_eq!(unknown[0].supports_vision, None);
    assert_eq!(models[0].pricing_prompt, None);
    assert_eq!(models[0].pricing_completion, Some(0.0));
    assert!(parse_sync(&json!({"sources":[{"source_name":"s","items_found":-1,"items_updated":0}]})).is_err());
}

pub fn fetch_tasks(base: &str) -> Result<Vec<TaskView>, String> {
    let v = get_json(base, "/admin/metadata/tasks?days=7")?;
    Ok(v["tasks"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|x| TaskView {
                    agent: s(&x["agent"]),
                    model_id: s(&x["model_id"]),
                    provider: s(&x["provider"]),
                    request_count: u(&x["request_count"]),
                    success_count: u(&x["success_count"]),
                    error_count: u(&x["error_count"]),
                    avg_latency_ms: u(&x["avg_latency_ms"]),
                    prompt_tokens: u(&x["prompt_tokens"]),
                    completion_tokens: u(&x["completion_tokens"]),
                    last_used_at: i(&x["last_used_at"]),
                    task_kind: s(&x["task_kind"]),
                })
                .collect()
        })
        .unwrap_or_default())
}

// ── 路由 ─────────────────────────────────────────────────────────────

pub fn fetch_routes(base: &str) -> Result<Vec<RouteView>, String> {
    let v = get_json(base, "/admin/routing/routes")?;
    require_runtime_rows(&v, "routes")?;
    Ok(parse_route_rows(&v))
}

// An HTTP 200 with absent or malformed rows is a read error, not evidence of an empty runtime.
fn require_runtime_rows<'a>(v: &'a Value, field: &str) -> Result<&'a Vec<Value>, String> {
    let rows = v.get(field).and_then(Value::as_array)
        .ok_or_else(|| format!("Invalid gateway response: {field} must be an array"))?;
    if rows.iter().any(|row| row.get("name").and_then(Value::as_str).is_none_or(|name| name.trim().is_empty())) {
        return Err(format!("Invalid gateway response: {field} contains an unnamed or malformed row"));
    }
    Ok(rows)
}

fn parse_route_rows(v: &Value) -> Vec<RouteView> {
    v["routes"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|x| RouteView {
                    name: s(&x["name"]),
                    kind: s(&x["kind"]),
                    route_prefix: s(&x["route_prefix"]),
                    chat_route: s(&x["chat_route"]),
                    models_route: s(&x["models_route"]),
                    providers: strs(&x["providers"]),
                    agents: strs(&x["agents"]),
                    enabled: x["enabled"].as_bool().unwrap_or(true),
                    reported_enabled: x["enabled"].as_bool(),
                })
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod route_reported_enabled_tests {
    use super::*;
    #[test]
    fn runtime_route_arrays_distinguish_known_empty_from_invalid_payloads() {
        for field in ["routes", "groups"] {
            assert!(require_runtime_rows(&serde_json::json!({}), field).is_err());
            for invalid in [serde_json::json!(null), serde_json::json!({}), serde_json::json!(""), serde_json::json!([null]), serde_json::json!([{"name":""}])] {
                let mut data = serde_json::json!({});
                data[field] = invalid;
                assert!(require_runtime_rows(&data, field).is_err());
            }
            let mut data = serde_json::json!({});
            data[field] = serde_json::json!([]);
            assert!(require_runtime_rows(&data, field).unwrap().is_empty());
            data[field] = serde_json::json!([{"name":"fixture"}]);
            assert_eq!(require_runtime_rows(&data, field).unwrap().len(),1);
        }
    }
    #[test]
    fn runtime_route_enabled_preserves_missing_invalid_false_and_true() {
        let data = serde_json::json!({"routes":[
            {"name":"missing"},
            {"name":"invalid","enabled":"true"},
            {"name":"null","enabled":null},
            {"name":"disabled","enabled":false},
            {"name":"enabled","enabled":true}
        ]});
        let rows = parse_route_rows(&data);
        assert_eq!(rows.iter().map(|r|r.reported_enabled).collect::<Vec<_>>(),
            vec![None,None,None,Some(false),Some(true)]);
        assert_eq!(rows.iter().map(|r|r.name.as_str()).collect::<Vec<_>>(),
            vec!["missing","invalid","null","disabled","enabled"]);
    }
}

fn parse_group_provider(g: &Value) -> GroupProvView {
    GroupProvView {
        name: s(&g["name"]),
        configured: g["configured"].as_bool().unwrap_or(false),
        enabled: g["enabled"].as_bool().unwrap_or(false),
        health: s(&g["health_status"]),
        available_keys: u(&g["available_keys"]),
        total_keys: u(&g["total_keys"]),
        models_count: u(&g["models_count"]),
        configured_reported: g["configured"].as_bool(),
        enabled_reported: g["enabled"].as_bool(),
        available_keys_reported: g["available_keys"].as_u64(),
        total_keys_reported: g["total_keys"].as_u64(),
        models_count_reported: g["models_count"].as_u64(),
    }
}

#[cfg(test)]
#[test]
fn route_group_provider_requires_explicit_runtime_evidence() {
    let missing = parse_group_provider(&serde_json::json!({"name":"a"}));
    let invalid = parse_group_provider(&serde_json::json!({"enabled":"false","configured":null,"available_keys":-1,"total_keys":"0","models_count":null}));
    for p in [missing, invalid] {
        assert_eq!((p.enabled_reported,p.configured_reported,p.available_keys_reported,p.total_keys_reported,p.models_count_reported), (None,None,None,None,None));
    }
    let known = parse_group_provider(&serde_json::json!({"enabled":false,"configured":true,"available_keys":0,"total_keys":0,"models_count":0}));
    assert_eq!((known.enabled_reported,known.configured_reported,known.available_keys_reported,known.total_keys_reported,known.models_count_reported), (Some(false),Some(true),Some(0),Some(0),Some(0)));
}

pub fn fetch_groups(base: &str) -> Result<Vec<RouteGroupView>, String> {
    let v = get_json(base, "/admin/routing/groups")?;
    require_runtime_rows(&v, "groups")?;
    Ok(v["groups"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|x| RouteGroupView {
                    name: s(&x["name"]),
                    route_prefix: s(&x["route_prefix"]),
                    provider_names: strs(&x["provider_names"]),
                    agents: strs(&x["agents"]),
                    providers: x["providers"]
                        .as_array()
                        .map(|p| {
                            p.iter()
                                .map(parse_group_provider)
                                .collect()
                        })
                        .unwrap_or_default(),
                })
                .collect()
        })
        .unwrap_or_default())
}

pub fn fetch_circuits(base: &str) -> Result<Vec<CircuitView>, String> {
    parse_circuits(&get_json(base, "/admin/circuit-breakers")?)
}

fn parse_circuits(v: &Value) -> Result<Vec<CircuitView>, String> {
    let rows = v["circuit_breakers"].as_array()
        .ok_or_else(|| "Circuit breaker list missing or invalid".to_string())?;
    let mut seen = std::collections::HashSet::new();
    let mut list = Vec::with_capacity(rows.len());
    for row in rows {
        let key = row["key"].as_str().filter(|k| !k.trim().is_empty())
            .ok_or_else(|| "Invalid circuit breaker key".to_string())?;
        let state = row["state"].as_str().filter(|s| matches!(*s, "open" | "half_open" | "closed"))
            .ok_or_else(|| "Invalid circuit breaker state".to_string())?;
        let failure_count = row["failure_count"].as_u64()
            .ok_or_else(|| "Invalid circuit breaker failure count".to_string())?;
        if !seen.insert(key) { return Err("Duplicate circuit breaker key".into()); }
        list.push(CircuitView { key: key.into(), state: state.into(), failure_count });
    }
    Ok(list)
}

fn check_circuit_receipt(raw: &str, expected_key: Option<&str>) -> Result<(), String> {
    let v: Value = serde_json::from_str(raw)
        .map_err(|_| "Circuit breaker result unknown; refresh before retrying".to_string())?;
    let v = checked_json(v)?;
    if v["success"].as_bool() != Some(true) ||
        expected_key.is_some_and(|key| v["key"].as_str() != Some(key)) {
        return Err("Gateway did not confirm circuit breaker operation; refresh before retrying".into());
    }
    Ok(())
}

/// Read the selected gateway immediately before mutation. This cannot make a
/// server-side race atomic, but it prevents a stale UI key from force-creating
/// a breaker that was already absent in the current list.
pub fn verified_circuit_action(base: &str, key: Option<&str>, force_open: bool) -> Result<(), String> {
    let list = fetch_circuits(base)?;
    if list.is_empty() || key.is_some_and(|k| !list.iter().any(|row| row.key == k)) {
        return Err("Circuit breaker no longer exists; refresh before retrying".into());
    }
    let raw = match (key, force_open) {
        (None, false) => cb_reset_all(base)?,
        (Some(k), false) => cb_reset(base, k)?,
        (Some(k), true) => cb_force_open(base, k)?,
        _ => return Err("Invalid circuit breaker operation".into()),
    };
    check_circuit_receipt(&raw, key)
}

#[cfg(test)]
#[test]
fn circuit_and_picker_evidence_reject_invalid_and_duplicate_rows() {
    use serde_json::json;
    assert!(parse_circuits(&json!({})).is_err());
    assert!(parse_circuits(&json!({"circuit_breakers":[]})).unwrap().is_empty());
    let row = json!({"key":"p/k","state":"closed","failure_count":0});
    assert_eq!(parse_circuits(&json!({"circuit_breakers":[row.clone()]})).unwrap()[0].failure_count,0);
    assert!(parse_circuits(&json!({"circuit_breakers":[row.clone(),row]})).is_err());
    assert!(parse_circuits(&json!({"circuit_breakers":[{"key":"p","state":"future","failure_count":0}]})).is_err());
    assert!(parse_circuits(&json!({"circuit_breakers":[{"key":"p","state":"open"}]})).is_err());
    assert!(check_circuit_receipt(r#"{"success":false,"key":"p","error":"not found"}"#,Some("p")).is_err());
    assert!(check_circuit_receipt(r#"{"success":true,"key":"other"}"#,Some("p")).is_err());
    assert!(check_circuit_receipt(r#"{"success":true,"key":"p"}"#,Some("p")).is_ok());
    assert!(check_circuit_receipt(r#"{"success":true}"#,None).is_ok());
    let model = json!({"provider":"p","model":"m","enabled":true});
    assert!(provider_model_choices(&json!({"models":[model.clone(),model]}),"p").is_err());
    assert!(provider_model_choices(&json!({"models":[{"provider":"p","model":"m"}]}),"p").is_err());
    assert!(parse_strategy_view(&json!({})).is_err());
    assert_eq!(parse_strategy_view(&json!({"strategy":{"effective":"least_rate","config":"least_rate"},"scoring":{"enabled":false,"weight_reliability":50,"weight_speed":25,"weight_intelligence":25,"min_reliability":0,"penalty_scale":20},"entries":[]})).unwrap().strategy_effective, "least_rate");
}

// ── 热重载 ───────────────────────────────────────────────────────────

/// GET /admin/hot-reload — 结构未知，展平为 键 → 值 供 UI 展示
pub fn fetch_hot_reload(base: &str) -> Result<Vec<(String, String)>, String> {
    let v = get_json(base, "/admin/hot-reload")?;
    let mut out = Vec::new();
    flatten("", &v, &mut out);
    Ok(out)
}


fn flatten(prefix: &str, v: &Value, out: &mut Vec<(String, String)>) {
    match v {
        Value::Object(m) => {
            for (k, x) in m {
                let key = if prefix.is_empty() {
                    k.clone()
                } else {
                    format!("{prefix}.{k}")
                };
                flatten(&key, x, out);
            }
        }
        Value::Array(a) => out.push((prefix.to_string(), format!("{} 项", a.len()))),
        Value::String(s) => out.push((prefix.to_string(), s.clone())),
        Value::Null => out.push((prefix.to_string(), "null".to_string())),
        other => out.push((prefix.to_string(), other.to_string())),
    }
}

// ── 事件流（SSE） ────────────────────────────────────────────────────
/// 后台线程订阅 /admin/events，逐行解析 `data: {...}` 送入 channel。
/// 断流后自动重连；UI 侧只读 channel，永不阻塞。

fn jf64(v: &Value, key: &str, dflt: f64) -> f64 {
    v.get(key).and_then(|x| x.as_f64()).unwrap_or(dflt)
}

/// GET {base}/admin/routing/strategy — 生效策略与评分快照

pub fn fetch_strategy(base: &str) -> Result<StrategyView, String> {
    let v = get_json(base, "/admin/routing/strategy")?;
    parse_strategy_view(&v)
}

fn parse_strategy_view(v: &Value) -> Result<StrategyView, String> {
    let s = &v["scoring"];
    for k in ["effective", "config"] {
        if v["strategy"][k].as_str().is_none_or(|x| x.trim().is_empty()) {
            return Err("Missing runtime/config strategy identity".into());
        }
    }
    if !s["enabled"].is_boolean() || ["weight_reliability", "weight_speed", "weight_intelligence", "min_reliability", "penalty_scale"]
        .iter().any(|k| s[*k].as_f64().is_none_or(|n| !n.is_finite())) || !v["entries"].is_array() {
        return Err("Invalid runtime strategy response".into());
    }
    let mut entries = Vec::new();
    if let Some(arr) = v["entries"].as_array() {
        for e in arr {
            entries.push(StrategyEntryView {
                provider: e["provider"].as_str().unwrap_or("").into(),
                model: e["model"].as_str().unwrap_or("").into(),
                score: e["score"].as_f64().unwrap_or(0.0),
                reliability: e["reliability"].as_f64().unwrap_or(0.0),
                speed: e["speed"].as_f64().unwrap_or(0.0),
                intelligence: e["intelligence"].as_f64().unwrap_or(0.0),
                headroom: e["headroom"].as_f64().unwrap_or(0.0),
                penalty: e["penalty"].as_f64().unwrap_or(0.0),
            });
        }
    }
    Ok(StrategyView {
        strategy_effective: v["strategy"]["effective"].as_str().unwrap_or("").into(),
        strategy_config: v["strategy"]["config"].as_str().unwrap_or("").into(),
        enabled: s["enabled"].as_bool().unwrap_or(true),
        weight_reliability: jf64(s, "weight_reliability", 50.0),
        weight_speed: jf64(s, "weight_speed", 25.0),
        weight_intelligence: jf64(s, "weight_intelligence", 25.0),
        min_reliability: jf64(s, "min_reliability", 0.0),
        penalty_scale: jf64(s, "penalty_scale", 20.0),
        entries,
    })
}

/// PUT {base}/admin/routing/strategy — 调整运行态策略/权重；回执不包含落盘证据。
pub fn put_strategy(base: &str, body: Value) -> Result<Value, String> {
    match super::auth::request("PUT", &url_of(base, "/admin/routing/strategy"))
        .timeout(Duration::from_secs(15))
        .send_json(body)
    {
        Ok(resp) => {
            let reply = checked_json(resp.into_json::<Value>().map_err(|e| e.to_string())?)?;
            if reply["success"].as_bool() != Some(true) {
                return Err("Gateway did not confirm applying runtime strategy".into());
            }
            parse_strategy_view(&reply)?;
            Ok(reply)
        }
        Err(ureq::Error::Status(code, resp)) => Err(format!(
            "HTTP {code} {}",
            truncate(&resp.into_string().unwrap_or_default(), 160)
        )),
        Err(e) => Err(truncate(&e.to_string(), 160)),
    }
}

// ── 日志（GET /admin/logs） ──────────────────────────────────────────

/// 日志级别，顺序与网关 `log_ring::LEVELS` 一致（安静 → 吵）。

pub struct LogQuery {
    pub levels: Vec<String>,
    pub q: String,
    pub provider: String,
    pub event: String,
    pub since_id: u64,
    pub limit: usize,
}

impl LogQuery {
    pub fn path(&self) -> String {
        let levels = if self.levels.is_empty() {
            "info,warn,error".to_string()
        } else {
            self.levels.join(",")
        };
        let mut p = format!(
            "/admin/logs?levels={}&limit={}",
            enc_segment(&levels),
            self.limit.max(1)
        );
        if !self.q.trim().is_empty() {
            p.push_str(&format!("&q={}", enc_segment(self.q.trim())));
        }
        if !self.provider.trim().is_empty() {
            p.push_str(&format!("&provider={}", enc_segment(self.provider.trim())));
        }
        if !self.event.trim().is_empty() {
            p.push_str(&format!("&event={}", enc_segment(self.event.trim())));
        }
        if self.since_id > 0 {
            p.push_str(&format!("&sinceId={}", self.since_id));
        }
        p
    }
}

/// ISO-8601 → Unix 毫秒（网关返回 `2026-11-02T12:00:54.510Z`）。

fn parse_iso_ms(v: &Value) -> i64 {
    v.as_str()
        .and_then(|x| chrono::DateTime::parse_from_rfc3339(x).ok())
        .map(|d| d.timestamp_millis())
        .unwrap_or(0)
}

/// GET {base}/admin/logs — 真实 tracing 事件（进程内环形缓冲）。
/// ㉕ 请求轨迹(按 request_id 分组的节点序列)

pub fn fetch_traces(base: &str, limit: usize) -> Result<(Vec<crate::trace_page::RequestTrace>, usize), String> {
    let resp = super::auth::request("GET", &url_of(base, &format!("/admin/metadata/attempts/recent?limit={limit}")))
        .timeout(Duration::from_secs(6))
        .call()
        .map_err(|e| match e {
            ureq::Error::Status(code, _) => format!("HTTP {code}"),
            other => truncate(&other.to_string(), 160),
        })?;
    let raw: Value = resp.into_json().map_err(|e| truncate(&e.to_string(), 160))?;
    let v: TracesWire = serde_json::from_value(checked_json(raw)?).map_err(|e| truncate(&e.to_string(), 160))?;
    Ok((v.traces, v.total))
}

#[derive(serde::Deserialize)]

struct TracesWire {
    traces: Vec<crate::trace_page::RequestTrace>,
    total: usize,
}


pub fn fetch_logs(base: &str, q: &LogQuery) -> Result<LogsView, String> {
    let resp = super::auth::request("GET", &url_of(base, &q.path()))
        .timeout(Duration::from_secs(6))
        .call()
        .map_err(|e| match e {
            ureq::Error::Status(code, _) => format!("HTTP {code}"),
            other => truncate(&other.to_string(), 160),
        })?;
    let v = checked_json(resp.into_json::<Value>().map_err(|e| e.to_string())?)?;
    if !v["entries"].is_array() || !v["nextId"].is_u64() {
        return Err("Invalid Gateway log response".into());
    }

    let mut entries = Vec::new();
    if let Some(arr) = v["entries"].as_array() {
        for e in arr {
            let mut fields = serde_json::Map::new();
            if let Some(o) = e.as_object() {
                for (k, val) in o {
                    // 顶层已经建模的字段不再重复收进 fields
                    if matches!(
                        k.as_str(),
                        "id" | "ts" | "level" | "source" | "message"
                    ) {
                        continue;
                    }
                    fields.insert(k.clone(), val.clone());
                }
            }
            entries.push(LogEntryView {
                id: u(&e["id"]),
                ts_ms: parse_iso_ms(&e["ts"]),
                level: s(&e["level"]),
                source: s(&e["source"]),
                message: s(&e["message"]),
                fields,
            });
        }
    }

    let mut counts = [0u64; 4];
    for (i, l) in LOG_LEVELS.iter().enumerate() {
        counts[i] = u(&v["counts"][*l]);
    }

    Ok(LogsView {
        entries,
        next_id: u(&v["nextId"]),
        counts,
        capacity: u(&v["capacity"]),
    })
}


// ── ㉖ 兜底规则可视化配置 + 链路诊断 ────────────────────────────────

/// 兜底候选(与网关 ModelAlias 同构:provider 可为空串)

pub fn fetch_fallbacks(base: &str) -> Result<Vec<(String, Vec<FallbackAlias>)>, String> {
    let resp = super::auth::request("GET", &url_of(base, "/admin/routing/fallbacks"))
        .timeout(Duration::from_secs(10))
        .call()
        .map_err(|e| truncate(&e.to_string(), 160))?;
    let v: Value = checked_json(resp.into_json().map_err(|e| truncate(&e.to_string(), 160))?)?;
    let mut rows: Vec<(String, Vec<FallbackAlias>)> = serde_json::from_value::<std::collections::HashMap<String, Vec<FallbackAlias>>>(
        v.get("fallbacks").cloned().ok_or_else(|| "Missing fallbacks object".to_string())?
    ).map_err(|e| format!("Invalid fallbacks response: {e}"))?.into_iter().collect();
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(rows)
}

/// PUT /admin/routing/fallbacks → 整表替换(保存后热生效+落盘)
fn fallback_map(rows: &[(String, Vec<FallbackAlias>)]) -> Result<serde_json::Map<String, Value>, String> {
    let mut map = serde_json::Map::new();
    for (trigger, chain) in rows {
        let trigger = trigger.trim();
        if trigger.is_empty() || chain.is_empty() {
            return Err("Incomplete fallback rule: choose a trigger and at least one candidate".into());
        }
        let mut seen = std::collections::HashSet::new();
        let mut normalized = Vec::new();
        for alias in chain {
            let model = alias.model.trim();
            if model.is_empty() || !seen.insert(model) {
                return Err(format!("Empty or duplicate fallback model in rule {trigger}"));
            }
            normalized.push(FallbackAlias { provider: alias.provider.clone(), model: model.into() });
        }
        if map.insert(trigger.to_string(), serde_json::to_value(normalized).map_err(|e| e.to_string())?).is_some() {
            return Err(format!("Duplicate fallback trigger: {trigger}"));
        }
    }
    Ok(map)
}

pub fn put_fallbacks(base: &str, rows: &[(String, Vec<FallbackAlias>)]) -> Result<(), String> {
    let expected = fallback_map(rows)?;
    put_json(base, "/admin/routing/fallbacks", serde_json::json!({ "fallbacks": expected.clone() }))?;
    let actual = fallback_map(&fetch_fallbacks(base)?)?;
    if actual != expected {
        return Err("Fallback rules read-back differs; reload to inspect actual state".into());
    }
    Ok(())
}

#[cfg(test)]
mod fallback_confirmation_tests {
    use super::*;
    #[test]
    fn invalid_drafts_cannot_replace_existing_rules() {
        assert!(fallback_map(&[("x".into(), vec![])]).is_err());
        let alias = FallbackAlias { provider: "p".into(), model: "m".into() };
        assert!(fallback_map(&[("x".into(), vec![alias.clone(), alias.clone()])]).is_err());
        assert!(fallback_map(&[("x".into(), vec![alias.clone()]), ("x".into(), vec![alias])]).is_err());
        assert!(fallback_map(&[]).unwrap().is_empty());
    }
}

/// GET /admin/routing/diagnostics/resolve?model=X → 决策链 JSON(原样透传,
/// trace 页渲染:解析形态/渠道逐闸判定/配置vs实际兜底链/allow_paid)
pub fn fetch_diagnostics(base: &str, model: &str) -> Result<Value, String> {
    let path = format!("/admin/routing/diagnostics/resolve?model={}", urlencode(model));
    let resp = super::auth::request("GET", &url_of(base, &path))
        .timeout(Duration::from_secs(12))
        .call()
        .map_err(|e| truncate(&e.to_string(), 160))?;
    resp.into_json().map_err(|e| truncate(&e.to_string(), 160))
}


fn urlencode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*b as char)
            }
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

/// R49 渠道规则库：拉取全量（平台级预制行 + 各渠道显式覆盖行）。
/// 返回网关原始 JSON：{platform_rules:[...], providers:{name:[...]}}。
pub fn fetch_provider_rules(base: &str) -> Result<Value, String> {
    validate_provider_rules(get_json(base, "/admin/provider-rules")?)
}

// Core emits both collections, with explicit name or platform identity and a
// string rule value. A malformed success must never replace last-good data.
fn validate_provider_rules(value: Value) -> Result<Value, String> {
    let invalid = || crate::i18n::t("渠道规则响应格式无效").to_string();
    let identity = |s: &str| !s.is_empty() && s.trim() == s;
    let platform = value.get("platform_rules").and_then(Value::as_array).ok_or_else(invalid)?;
    let providers = value.get("providers").and_then(Value::as_object).ok_or_else(invalid)?;
    let mut seen = std::collections::HashSet::new();
    for row in platform {
        let name = row.get("platform").and_then(Value::as_str).filter(|s| identity(s)).ok_or_else(invalid)?;
        let key = row.get("rule_key").and_then(Value::as_str).filter(|s| identity(s)).ok_or_else(invalid)?;
        if row.get("rule_value").and_then(Value::as_str).is_none()
            || row.get("source").and_then(Value::as_str).is_none()
            || !seen.insert((name, key)) {
            return Err(invalid());
        }
    }
    for (name, rows) in providers {
        if !identity(name) { return Err(invalid()); }
        let mut keys = std::collections::HashSet::new();
        for row in rows.as_array().ok_or_else(invalid)? {
            let key = row.get("rule_key").and_then(Value::as_str).filter(|s| identity(s)).ok_or_else(invalid)?;
            if row.get("provider").and_then(Value::as_str) != Some(name.as_str())
                || row.get("rule_value").and_then(Value::as_str).is_none()
                || row.get("source").and_then(Value::as_str).is_none()
                || !keys.insert(key) {
                return Err(invalid());
            }
        }
    }
    drop(seen);
    Ok(value)
}

#[cfg(test)]
#[test]
fn provider_rules_require_complete_collections_and_unique_exact_identities() {
    use serde_json::json;
    let row = json!({"provider":"a|b","platform":null,"rule_key":"c","rule_value":"","source":"manual"});
    let preset = json!({"platform":"example.com","provider":null,"rule_key":"c","rule_value":"0","source":"builtin"});
    assert!(validate_provider_rules(json!({"platform_rules":[],"providers":{}})).is_ok());
    assert!(validate_provider_rules(json!({"platform_rules":[preset.clone()],"providers":{"a|b":[row.clone()]}})).is_ok());
    for invalid in [
        json!({"providers":{}}),
        json!({"platform_rules":[],"providers":null}),
        json!({"platform_rules":[],"providers":{"a|b":null}}),
        json!({"platform_rules":[],"providers":{"wrong":[row.clone()]}}),
        json!({"platform_rules":[],"providers":{"a|b":[row.clone(),row.clone()]}}),
        json!({"platform_rules":[preset.clone(),preset],"providers":{}}),
        json!({"platform_rules":[],"providers":{"a|b":[{"provider":"a|b","rule_key":"c","rule_value":null,"source":"manual"}]}}),
        json!({"platform_rules":[],"providers":{"a|b":[{"provider":"a|b","rule_key":" c ","rule_value":"0","source":"manual"}]}}),
    ] {
        assert!(validate_provider_rules(invalid.clone()).is_err(), "{invalid}");
    }
}

/// R49 渠道规则库：名字级 upsert（source=manual，优先于平台级预制行）。
/// 网关同步循环每周期重读规则库——改完即生效，无需重启。
pub fn put_provider_rule(
    base: &str,
    provider: &str,
    rule_key: &str,
    rule_value: &str,
) -> Result<String, String> {
    put_json(
        base,
        "/admin/provider-rules",
        serde_json::json!({
            "provider": provider,
            "rule_key": rule_key,
            "rule_value": rule_value,
        }),
    )
}

#[cfg(test)]
mod response_contract_tests {
    use super::*;
    #[test]
    fn application_error_is_not_http_success() {
        assert!(checked_action_body(r#"{"error":"unknown provider in fallback chain"}"#.into()).is_err());
        assert!(checked_json(serde_json::json!({"success":false,"message":"not saved"})).is_err());
        assert!(checked_json(serde_json::json!({"error":{"message":"DB failure"}})).is_err());
    }
    #[test]
    fn normal_empty_data_is_not_an_error() {
        assert!(checked_json(serde_json::json!({"days":[],"total":0})).is_ok());
        assert!(checked_action_body(r#"{"success":true,"fallbacks":{}}"#.into()).is_ok());
    }
}

#[cfg(test)]
mod usage_validation_tests {
    use super::*;
    #[test]
    fn zero_is_valid_but_missing_and_wrong_type_are_not() {
        assert!(validate_usage_counts(&serde_json::json!({"total_requests":0,"total_success":0,"total_errors":0})).is_ok());
        assert!(validate_usage_counts(&serde_json::json!({"total_requests":0,"total_success":0})).is_err());
        assert!(validate_usage_counts(&serde_json::json!({"total_requests":"0","total_success":0,"total_errors":0})).is_err());
    }
}

#[cfg(test)]
mod connection_http_tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;
    use std::time::Instant;

    // A bounded, private loopback fixture. No real Gateway, keys, files or
    // external network; ephemeral ports allow concurrent CI tests.
    fn serve_once(status: &str, body: &str, delay: Duration) -> (String, thread::JoinHandle<()>) {
        serve_sequence(vec![(None, status, body, delay)])
    }

    fn serve_sequence(cases: Vec<(Option<&str>, &str, &str, Duration)>) -> (String, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let cases: Vec<_> = cases.into_iter().map(|(expected, status, body, delay)| {
            let response = format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            (expected.map(str::to_owned), response, delay)
        }).collect();
        let worker = thread::spawn(move || {
            for (expected, response, delay) in cases {
                let until = Instant::now() + Duration::from_secs(3);
                let mut socket = loop {
                    match listener.accept() {
                        Ok((socket, _)) => break socket,
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < until => {
                            thread::sleep(Duration::from_millis(5));
                        }
                        Err(e) => panic!("loopback fixture accept: {e}"),
                    }
                };
                // On Winsock, accept can inherit the listener's nonblocking mode.
                // Use a blocking stream with the existing bounded read/write timeouts.
                socket.set_nonblocking(false).unwrap();
                socket.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
                socket.set_write_timeout(Some(Duration::from_secs(2))).unwrap();
                let mut request = Vec::new();
                let mut buf = [0; 1024];
                while !request.windows(4).any(|s| s == b"\r\n\r\n") && request.len() < 16384 {
                    let n = socket.read(&mut buf).unwrap();
                    if n == 0 { break; }
                    request.extend_from_slice(&buf[..n]);
                }
                if let Some(expected) = expected {
                    let actual = request.split(|b| *b == b'\r').next().unwrap();
                    assert_eq!(actual, expected.as_bytes());
                }
                thread::sleep(delay);
                // A timed-out client is expected to close before the delayed response.
                let _ = socket.write_all(response.as_bytes());
            }
        });
        (base, worker)
    }


    #[test]
    fn reliability_http_failure_and_malformed_success_do_not_create_empty_read() {
        let get = Some("GET /admin/metadata/attempts?limit=200 HTTP/1.1");
        let (base, worker) = serve_sequence(vec![
            (get,"503 Service Unavailable",r#"{"error":"metadata unavailable"}"#,Duration::ZERO),
            (get,"200 OK",r#"{"total":0}"#,Duration::ZERO),
            (get,"200 OK",r#"{"attempts":[],"total":0}"#,Duration::ZERO),
        ]);
        assert!(fetch_attempts(&base).is_err());
        assert!(fetch_attempts(&base).is_err());
        assert!(fetch_attempts(&base).unwrap().is_empty());
        worker.join().unwrap();
    }

    #[test]
    fn circuit_action_checks_fresh_identity_and_affirmative_receipt_over_http() {
        let get = Some("GET /admin/circuit-breakers HTTP/1.1");
        let post = Some("POST /admin/circuit-breakers/p/force-open HTTP/1.1");
        let ok = "200 OK";
        let list = r#"{"circuit_breakers":[{"key":"p","state":"closed","failure_count":0}]}"#;
        let (base, worker) = serve_sequence(vec![(get,ok,r#"{"circuit_breakers":[]}"#,Duration::ZERO)]);
        assert!(verified_circuit_action(&base,Some("missing"),true).is_err());
        worker.join().unwrap();
        for (reply, success) in [
            (r#"{"success":false,"key":"p","error":"not found"}"#,false),
            (r#"{"key":"p"}"#,false),
            (r#"{"success":true,"key":"other"}"#,false),
            (r#"{"success":true,"key":"p"}"#,true),
        ] {
            let (base, worker) = serve_sequence(vec![(get,ok,list,Duration::ZERO),(post,ok,reply,Duration::ZERO)]);
            assert_eq!(verified_circuit_action(&base,Some("p"),true).is_ok(),success);
            worker.join().unwrap();
        }
    }

    #[test]
    fn model_gate_durability_is_confirmed_over_http_without_replaying_toggle() {
        let get = Some("GET /admin/providers/demo/gates HTTP/1.1");
        let toggle = Some("POST /admin/providers/demo/models/m/toggle HTTP/1.1");
        let ok = "200 OK";
        let no_delay = Duration::ZERO;
        let enabled = r#"{"models":["m"]}"#;
        let disabled = r#"{"models":[]}"#;
        for (reply, expected) in [
            (r#"{"success":true,"enabled":false,"persisted":true}"#, GatePersistence::Saved),
            (r#"{"success":true,"enabled":false,"persisted":false}"#, GatePersistence::AppliedNotSaved),
            (r#"{"success":true,"enabled":false}"#, GatePersistence::Unknown),
        ] {
            let (base, worker) = serve_sequence(vec![
                (get, ok, enabled, no_delay), (toggle, ok, reply, no_delay), (get, ok, disabled, no_delay),
            ]);
            assert_eq!(set_model_enabled(&base, "demo", "m", false), Ok(expected));
            worker.join().unwrap();
        }
        let (base, worker) = serve_sequence(vec![(get, ok, disabled, no_delay), (get, ok, disabled, no_delay)]);
        assert_eq!(set_model_enabled(&base, "demo", "m", false), Ok(GatePersistence::Unknown));
        worker.join().unwrap();
        let (base, worker) = serve_sequence(vec![
            (get, ok, enabled, no_delay),
            (toggle, ok, r#"{"success":false,"message":"write rejected"}"#, no_delay),
        ]);
        assert_eq!(set_model_enabled(&base, "demo", "m", false), Err("write rejected".into()));
        worker.join().unwrap();
    }

    #[test]
    fn manual_save_uses_application_receipt_over_http() {
        for (body, expected) in [
            (r#"{"success":true}"#, Ok(())),
            (r#"{"success":false,"message":"disk unavailable"}"#, Err("disk unavailable".to_owned())),
            (r#"{"message":"ok"}"#, Err("Gateway did not confirm saving to disk".to_owned())),
        ] {
            let (base, worker) = serve_sequence(vec![
                (Some("POST /admin/save HTTP/1.1"), "200 OK", body, Duration::ZERO),
            ]);
            assert_eq!(save_state(&base), expected);
            worker.join().unwrap();
        }
    }

    #[test]
    fn analytics_lifetime_http_is_independent_of_today_and_rejects_missing_counts() {
        let (base, worker) = serve_sequence(vec![
            (Some("GET /admin/metadata/usage/daily?days=1&by_model=true HTTP/1.1"), "200 OK",
                r#"{"date_basis":"gateway_local","window_days":1,"days":[{"date":"2026-12-23","total_requests":4,"total_success":3,"total_errors":1,"total_prompt_tokens":20,"total_completion_tokens":10,"reported_prompt_tokens":20,"reported_completion_tokens":10,"estimated_prompt_tokens":0,"estimated_completion_tokens":0,"token_reported_requests":4}],"models":[]}"#, Duration::ZERO),
            (Some("GET /admin/metadata/usage/lifetime HTTP/1.1"), "200 OK",
                r#"{"lifetime":{"total_requests":100,"total_success":94,"total_errors":6,"total_prompt_tokens":1200,"total_completion_tokens":300},"summary":{"total_requests":4,"total_success":3,"total_errors":1},"usage":[]}"#, Duration::ZERO),
        ]);
        let today = fetch_usage(&base, DashboardRange::Day).unwrap();
        assert_eq!(today.range, DashboardRange::Day);
        assert_eq!(today.summary.requests, 4);
        let lifetime = fetch_analytics_lifetime(&base).unwrap();
        assert_eq!((lifetime.requests, lifetime.success, lifetime.errors, lifetime.tokens()), (100, 94, 6, 1500));
        worker.join().unwrap();

        for (body, valid) in [
            (r#"{"lifetime":{"total_requests":0,"total_success":0,"total_errors":0,"total_prompt_tokens":0,"total_completion_tokens":0}}"#, true),
            (r#"{"lifetime":null}"#, false),
            (r#"{"lifetime":{"total_requests":0,"total_success":0,"total_errors":0,"total_prompt_tokens":0}}"#, false),
            (r#"{"lifetime":{"total_requests":0,"total_success":0,"total_errors":0,"total_prompt_tokens":18446744073709551615,"total_completion_tokens":1}}"#, false),
            (r#"{"error":"ledger unavailable"}"#, false),
        ] {
            let (base, worker) = serve_sequence(vec![
                (Some("GET /admin/metadata/usage/lifetime HTTP/1.1"), "200 OK", body, Duration::ZERO),
            ]);
            let result = fetch_analytics_lifetime(&base);
            assert_eq!(result.is_ok(), valid, "{body}: {result:?}");
            if let Ok(life) = result {
                assert_eq!((life.requests, life.errors, life.tokens()), (0, 0, 0));
            }
            worker.join().unwrap();
        }
    }

    #[test]
    fn daily_model_http_200_error_is_not_a_zero_or_an_unsupported_gateway() {
        let (base, worker) = serve_once(
            "200 OK",
            r#"{"days":[],"models":[],"error":"ledger unavailable"}"#,
            Duration::ZERO,
        );
        let error = fetch_model_usage_week(&base).unwrap_err();
        worker.join().unwrap();
        assert_eq!(error, "ledger unavailable");
    }

    #[test]
    fn healthy_management_snapshot_has_real_http_status() {
        let (base, worker) = serve_once("200 OK", r#"{"version":"test","uptime_seconds":1,"providers":[]}"#, Duration::ZERO);
        let snapshot = fetch_admin_snapshot(&base);
        worker.join().unwrap();
        assert!(snapshot.ok, "{:?}", snapshot.error);
        assert_eq!(snapshot.status_http, Some(200));
        assert_eq!(snapshot.live, Some(true));
    }

    #[test]
    fn management_auth_failure_and_invalid_success_body_are_not_connected() {
        for (status, body, code) in [
            ("401 Unauthorized", r#"{"error":"unauthorized"}"#, 401),
            ("403 Forbidden", r#"{"error":"forbidden"}"#, 403),
            ("503 Service Unavailable", r#"{"error":"busy"}"#, 503),
            ("200 OK", r#"{"status":"ok"}"#, 200),
            ("200 OK", "not json", 200),
        ] {
            let (base, worker) = serve_once(status, body, Duration::ZERO);
            let snapshot = fetch_admin_snapshot(&base);
            worker.join().unwrap();
            assert!(!snapshot.ok);
            assert_eq!(snapshot.status_http, Some(code));
            assert!(snapshot.error.is_some());
        }
    }

    #[test]
    fn public_heartbeat_does_not_claim_authentication_or_legacy_outage() {
        let (base, worker) = serve_once("200 OK", r#"{"status":"ok"}"#, Duration::ZERO);
        assert_eq!(probe_live(&base), (Some(true), None));
        worker.join().unwrap();
        let (base, worker) = serve_once("404 Not Found", "{}", Duration::ZERO);
        let (live, error) = probe_live(&base);
        worker.join().unwrap();
        assert_eq!(live, None);
        assert!(error.is_some());
    }

    #[test]
    fn slow_management_request_times_out_and_next_request_recovers() {
        let (base, worker) = serve_once("200 OK", "{}", Duration::from_millis(500));
        let snapshot = fetch_status_with_timeout(&base, Duration::from_millis(150));
        worker.join().unwrap();
        assert!(!snapshot.ok);
        assert_eq!(snapshot.status_http, None);
        assert!(snapshot.error.is_some());
        let (base, worker) = serve_once("200 OK", r#"{"version":"test","uptime_seconds":1,"providers":[]}"#, Duration::ZERO);
        let recovered = fetch_admin_snapshot(&base);
        worker.join().unwrap();
        assert!(recovered.ok);
    }
}

/// Fetch the current bounded runtime snapshot, using normal admin authentication.
pub fn fetch_live_flow(base: &str) -> Result<crate::ui::live_flow_page::Snapshot, String> {
    let url = url_of(base, "/admin/live-flow");
    let response = super::auth::request("GET", &url).timeout(Duration::from_secs(3)).call().map_err(|e| e.to_string())?;
    response.into_json().map_err(|e| e.to_string())
}

#[cfg(test)]
mod key_switch_http_tests {
    use super::*;
    use std::{io::{BufRead, BufReader, Read, Write}, net::TcpListener, time::Instant};

    const PUT: &str = "PUT /admin/providers/mock%2Fprovider/keys/test-fingerprint/disabled HTTP/1.1";
    const GET: &str = "GET /admin/providers/mock%2Fprovider/keys/status HTTP/1.1";
    const GREEN: &str = r#"{"provider":"mock/provider","keys":[{"fingerprint":"other","operator_disabled":true},{"fingerprint":"test-fingerprint","operator_disabled":false,"in_flight":0}]}"#;
    const DRAIN: &str = r#"{"provider":"mock/provider","keys":[{"fingerprint":"test-fingerprint","operator_disabled":true,"disabled_by_config":false,"in_flight":1}]}"#;

    fn turn(disabled: bool, write_status: &str, write_body: &str, live: &str) -> KeyToggleUpdate {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let terminal = [(PUT, write_status.to_string(), write_body.to_string()), (GET, "200 OK".into(), live.to_string())];
        let server = std::thread::spawn(move || {
            for (expected, status, body) in terminal {
                let until = Instant::now() + Duration::from_secs(3);
                let mut socket = loop {
                    match listener.accept() {
                        Ok((sock, _)) => break sock,
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < until =>
                            std::thread::sleep(Duration::from_millis(5)),
                        Err(e) => panic!("key-switch stub: {e}"),
                    }
                };
                // A Windows accepted socket can inherit the listener's nonblocking mode.
                socket.set_nonblocking(false).unwrap();
                socket.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
                let mut reader = BufReader::new(&socket);
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                assert_eq!(line.trim(), expected);
                let mut length = 0;
                loop {
                    line.clear();
                    assert!(reader.read_line(&mut line).unwrap() > 0);
                    if line == "\r\n" { break; }
                    if let Some((k, v)) = line.split_once(':') {
                        if k.eq_ignore_ascii_case("content-length") { length = v.trim().parse().unwrap(); }
                    }
                }
                let mut data = vec![0; length];
                if length > 0 { reader.read_exact(&mut data).unwrap(); }
                if expected == PUT {
                    let body: Value = serde_json::from_slice(&data).unwrap();
                    assert_eq!(body, serde_json::json!({"disabled":disabled}));
                } else {
                    assert!(data.is_empty());
                }
                if status == "simulate-timeout" {
                    std::thread::sleep(Duration::from_millis(400));
                    continue;
                }
                assert!(!body.is_empty());
                write!(socket, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
            assert!(matches!(listener.accept(), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock));
        });
        let timeout = if write_status == "simulate-timeout" { Duration::from_millis(200) } else { Duration::from_secs(5) };
        let result = set_key_disabled_with_timeout(&base, "mock/provider", "test-fingerprint", disabled, timeout);
        server.join().unwrap();
        result
    }

    #[test]
    fn disable_write_round_trips_then_confirms_runtime_drain() {
        let result = turn(true, "200 OK", r#"{"ok":true,"disabled":true,"fingerprint":"test-fingerprint","persisted":true}"#, DRAIN);
        assert_eq!(result.write, Ok(GatePersistence::Saved));
        assert_eq!(result.live, Ok(KeyOperatorState { disabled:true, disabled_by_config:Some(false), in_flight:Some(1) }));
    }

    #[test]
    fn persistence_warning_keeps_confirmed_runtime_state() {
        let result = turn(true, "200 OK", r#"{"ok":true,"disabled":true,"fingerprint":"test-fingerprint","persisted":false}"#, DRAIN);
        assert_eq!(result.write, Ok(GatePersistence::AppliedNotSaved));
        assert_eq!(result.live.unwrap().in_flight, Some(1));
    }

    #[test]
    fn rejections_still_read_real_state_without_resending_put() {
        for (status, body) in [("503 Service Unavailable", r#"{"error":"busy"}"#),
            ("200 OK", r#"{"error":"write refused"}"#),
            ("200 OK", r#"{"ok":true,"disabled":true,"fingerprint":"wrong"}"#)] {
            let result = turn(true, status, body, GREEN);
            assert!(result.write.is_err());
            assert!(!result.live.unwrap().disabled);
        }
        let result = turn(false, "200 OK", r#"{"error":"disabled by file"}"#,
            r#"{"provider":"mock/provider","keys":[{"fingerprint":"test-fingerprint","operator_disabled":true,"disabled_by_config":true}]}"#);
        assert!(result.write.is_err());
        assert_eq!(result.live.unwrap().disabled_by_config, Some(true));
    }

    #[test]
    fn timed_out_write_is_not_replayed_and_readback_confirms_only_runtime() {
        let result = turn(true, "simulate-timeout", "", DRAIN);
        assert!(result.write.is_err());
        assert_eq!(result.live.unwrap().in_flight, Some(1));
    }

    #[test]
    fn rejects_empty_cross_provider_and_duplicate_status() {
        for body in [
            r#"{"provider":"mock/provider","keys":[]}"#,
            r#"{"provider":"other","keys":[{"fingerprint":"test-fingerprint","operator_disabled":false}]}"#,
            r#"{"provider":"mock/provider","keys":[{"fingerprint":"test-fingerprint","operator_disabled":false},{"fingerprint":"test-fingerprint","operator_disabled":true}]}"#,
        ] {
            assert!(key_operator_state(&serde_json::from_str(body).unwrap(), "mock/provider", "test-fingerprint").is_err());
        }
    }

    #[test]
    fn legacy_acknowledgement_has_no_fabricated_lease_or_persistence() {
        let result = turn(false, "200 OK", r#"{"ok":true,"disabled":false,"fingerprint":"test-fingerprint"}"#,
            r#"{"provider":"mock/provider","keys":[{"fingerprint":"test-fingerprint","operator_disabled":false}]}"#);
        assert_eq!(result.write, Ok(GatePersistence::Unknown));
        assert_eq!(result.live, Ok(KeyOperatorState { disabled:false, disabled_by_config:None, in_flight:None }));
    }
}

#[cfg(test)]
mod auto_catalog_proof_tests {
    use super::*;
    #[test]
    fn catalog_completion_proof_requires_named_unique_typed_rows_and_count() {
        let mut v = serde_json::json!({"object":"available_models","summary":{"total_models":2},
            "models":[{"provider":"p","model":"m","enabled":true},{"provider":"q","model":"m","enabled":false}]});
        assert!(complete_auto_catalog(&v));
        v["summary"]["total_models"] = 3.into();
        assert!(!complete_auto_catalog(&v));
        v["summary"]["total_models"] = 2.into();
        v["models"][1] = v["models"][0].clone();
        assert!(!complete_auto_catalog(&v));
        v["models"][1]["provider"] = "q".into();
        v["models"][1]["enabled"] = Value::Null;
        assert!(!complete_auto_catalog(&v));
    }
}
