//! JSON → 视图：容错解析，字段缺失一律给默认值。
//! 纯逻辑，不碰网络。

use serde_json::Value;

use super::dto::*;

pub(crate) fn s(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}
pub(crate) fn i(v: &Value) -> Option<i64> {
    v.as_i64()
}
pub(crate) fn strs(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default()
}
pub(crate) fn u(v: &Value) -> u64 {
    v.as_u64().unwrap_or(0)
}

pub(crate) fn parse_key(k: &Value) -> KeyView {
    let ru = &k["rate_usage"];
    // Core e87fd379 admin/state.rs::key_rate_usage_json normalizes stale
    // counters to zero when their minute/day is inactive. Top-level counts
    // are raw counter storage and can refer to the previous window.
    // If the gateway supplied axes, that block is authoritative; missing,
    // invalid or null fields remain unknown (never fall back to stale raw
    // counters). Older responses with no axes may use the explicit top-level
    // fields. These are observations, not editable configured limits.
    let observed=|axis:&str,field:&str,legacy:&str| {
        match ru.get("axes") {
            Some(axes)=>axes.get(axis).and_then(|row|row.get(field)).and_then(Value::as_u64),
            None=>k[legacy].as_u64(),
        }
    };
    KeyView {
        key_id: s(&k["key_id"]),
        masked: s(&k["key"]),
        operator_disabled: k["operator_disabled"].as_bool(),
        disabled_by_config: k["disabled_by_config"].as_bool(),
        in_flight: k["in_flight"].as_u64(),
        status: s(&k["status"]),
        success_count: u(&k["success_count"]),
        fail_count: u(&k["fail_count"]),
        display_percent: ru["display_percent"].as_f64(),
        rpd_used: observed("rpd","used","rpd_count"),
        rpd_limit: observed("rpd","limit","rpd_limit"),
        models_count: k["models"].as_array().map(|a| a.len()).unwrap_or(0),
        last_error_status: k["last_error_status"].as_u64().map(|x| x as u16),
        last_success_at: k["last_success_at"].as_u64(),
        availability_reason: k["availability_reason"].as_str().map(|s| s.to_string()),
        cooldown_until: k["cooldown_until"].as_u64(),
        rpm_used: observed("rpm","used","rpm_count"),
        rpm_limit: observed("rpm","limit","rpm_limit"),
        tpm_used: observed("tpm","used","tpm_total"),
        tpm_limit: observed("tpm","limit","tpm_limit"),
        tpd_used: observed("tpd","used","tpd_total"),
        tpd_limit: observed("tpd","limit","tpd_limit"),
        tier: k["tier"].as_str().map(|s| s.to_string()),
        next_probe_at: k["next_probe_at"].as_u64(),
    }
}

pub(crate) fn parse_provider(p: &Value) -> ProviderView {
    ProviderView {
        name: s(&p["name"]),
        status: s(&p["status"]),
        computed_status: s(&p["computed_status"]),
        latency_ms: p["latency_ms"].as_u64(),
        priority: p["priority"].as_i64().unwrap_or(0),
        models_count: u(&p["models_count"]),
        available_keys: u(&p["available_keys"]),
        available_keys_reported: p["available_keys"].as_u64(),
        total_keys: u(&p["total_keys"]),
        total_keys_reported: p["total_keys"].as_u64(),
        keys_reported: p["keys"].is_array(),
        last_error: p["last_error"].as_str().map(String::from),
        base_url: p["base_url"].as_str().unwrap_or("").to_string(),
        type_name: s(&p["type"]),
        keys: p["keys"]
            .as_array()
            .map(|a| a.iter().map(parse_key).collect())
            .unwrap_or_default(),
    }
}

pub(crate) fn parse_status(v: Value) -> Snapshot {
    let Some(rows) = v["providers"].as_array() else {
        return Snapshot::err("Invalid Gateway admin/status providers array");
    };
    let mut names = std::collections::HashSet::new();
    let mut providers = Vec::with_capacity(rows.len());
    for row in rows {
        let Some(name) = row["name"].as_str().filter(|name| !name.trim().is_empty()) else {
            return Snapshot::err("Invalid Gateway admin/status provider identity");
        };
        if !names.insert(name) {
            return Snapshot::err("Duplicate Gateway admin/status provider identity");
        }
        providers.push(parse_provider(row));
    }
    // DashMap 遍历顺序随机——按名称排序（大小写不敏感）保证 UI 稳定
    providers.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    Snapshot {
        sample_started: None,
        ok: true,
        error: None,
        version: s(&v["version"]),
        uptime_seconds: u(&v["uptime_seconds"]),
        total_requests: u(&v["total_requests"]),
        total_errors: u(&v["total_errors"]),
        routing_strategy: s(&v["routing_strategy"]),
        providers,
        ..Default::default()
    }
}

// ── HTTP ─────────────────────────────────────────────────────────────

/// GET {base}/admin/status — 单个请求包含页面全部数据。

pub(crate) fn parse_model(m: &Value) -> ModelView {
    let reported = m["error_counts"].as_object().and_then(|o| {
        o.iter().map(|(k, v)| Some((k.clone(), v.as_u64()?)))
            .collect::<Option<Vec<_>>>()
    });
    let reported_error_total = reported.as_ref().and_then(|rows| {
        rows.iter().try_fold(0u64, |sum, (_, n)| sum.checked_add(*n))
    });
    let mut error_detail = if reported_error_total.is_some() { reported.unwrap_or_default() } else { Vec::new() };
    error_detail.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let err_total = reported_error_total.unwrap_or(0);
    ModelView {
        model: s(&m["model"]),
        provider: s(&m["provider"]),
        overall_status: s(&m["overall_status"]),
        provider_status: s(&m["provider_status"]),
        enabled: m["enabled"].as_bool().unwrap_or(false),
        reported_enabled: m["enabled"].as_bool(),
        available_keys: u(&m["available_keys"]),
        supported_keys: u(&m["supported_keys"]),
        context_window: m["context_window"].as_u64(),
        supports_tools: m["supports_tools"].as_bool().unwrap_or(false),
        supports_vision: m["supports_vision"].as_bool().unwrap_or(false),
        supports_reasoning: m["supports_reasoning"].as_bool().unwrap_or(false),
        error_total: err_total,
        reported_error_total,
        error_detail,
        health_check_model: s(&m["health_check_model"]),
        // 由 `fetch_models` 在拿到 usage 后回填；这里先给 0。
        success_rate: 0.0,
        requests_7d: 0,
        // 由 `fetch_models` 在拿到 families 后回填；这里先给 None。
        tok_s: None,
        perf_samples: None,
    }
}

/// 单渠道的模型清单（GET /admin/providers/{name}/models）。
///
/// `enabled_count == 0` 表示该 provider 的闸门为空 → 网关 fail-open（全部可调），
/// 此时 models 里的 `enabled=false` 不代表不可用，调用方需按 `enabled_count == 0 || enabled` 判断。

pub(crate) fn parse_day(d: &Value) -> DayView {
    DayView {
        date: s(&d["date"]),
        requests: u(&d["total_requests"]),
        success: u(&d["total_success"]),
        errors: u(&d["total_errors"]),
        prompt_tokens: u(&d["total_prompt_tokens"]),
        completion_tokens: u(&d["total_completion_tokens"]),
    }
}

pub(crate) fn parse_life(v: &Value) -> LifeView {
    LifeView {
        requests: u(&v["total_requests"]),
        success: u(&v["total_success"]),
        errors: u(&v["total_errors"]),
        prompt_tokens: u(&v["total_prompt_tokens"]),
        completion_tokens: u(&v["total_completion_tokens"]),
        first_used_at: i(&v["first_used_at"]),
        last_used_at: i(&v["last_used_at"]),
        coverage: v["token_reporting_coverage"].as_f64(),
    }
}

pub(crate) fn parse_summary(v: &Value) -> UsageSummary {
    let reported = u(&v["reported_tokens"]);
    let estimated = u(&v["estimated_tokens"]);
    // 服务端 total_tokens 缺失时按 reported + estimated 兜底（不写死）
    let total = v["total_tokens"]
        .as_u64()
        .or_else(|| Some(v["total_prompt_tokens"].as_u64()?.saturating_add(v["total_completion_tokens"].as_u64()?)))
        .unwrap_or(reported.saturating_add(estimated));
    UsageSummary {
        requests: u(&v["total_requests"]),
        success: u(&v["total_success"]),
        errors: u(&v["total_errors"]),
        total_tokens: total,
        reported_tokens: reported,
        estimated_tokens: estimated,
        reported_requests: u(&v["token_reported_requests"]),
        estimated_requests: u(&v["token_estimated_requests"]),
        coverage: v["token_reporting_coverage"].as_f64(),
        window_days: u(&v["window_days"]),
    }
}

pub(crate) fn parse_model_usage(v: &Value) -> ModelUsage {
    // 【易错点 · 勿回退】网关 /admin/metadata/usage 的 `usage[]` 行**没有** `total_tokens` 字段，
    // 只有 `summary` 里有。以前这里直接读 `v["total_tokens"]`，恒为 0，
    // 导致仪表盘「模型分布」条形长度和数值全是 0（模型名倒是能显示，所以看起来像没数据）。
    // Harbor's total prompt/completion counters already include both reported and estimated.
    // Prefer the explicit total, then the complete prompt/completion pair; never add estimates twice.
    let prompt = u(&v["total_prompt_tokens"]);
    let completion = u(&v["total_completion_tokens"]);
    let reported = u(&v["reported_tokens"]);
    let estimated = u(&v["estimated_tokens"]);
    let total = v["total_tokens"].as_u64()
        .or_else(|| Some(v["total_prompt_tokens"].as_u64()?.saturating_add(v["total_completion_tokens"].as_u64()?)))
        .unwrap_or_else(|| {
            if v["reported_tokens"].is_u64() || v["estimated_tokens"].is_u64() {
                reported.saturating_add(estimated)
            } else {
                prompt.saturating_add(completion)
            }
        });
    ModelUsage {
        model_id: s(&v["model_id"]),
        provider: s(&v["provider"]),
        total_tokens: total,
        reported_tokens: reported,
        estimated_tokens: estimated,
        requests: u(&v["total_requests"]),
        errors: u(&v["total_errors"]),
        last_used_at: i(&v["last_used_at"]),
    }
}

/// GET /admin/metadata/usage/daily + /hourly + /metadata/usage
///
/// `range` 决定仪表盘的统计窗口（每年 / 每月 / 7天）。
/// `heat_range` 决定热力图自己的时间尺度（年 / 月 / 7日 / 日），两者互不影响。
/// 总览页、分析页固定用 7 天窗口（`days`）和 24 小时（`hours`），不受影响。

/// 「刷新模型」弹窗顶部那行说明。
///
/// 计数只认 `/admin/providers/{id}/refresh` 响应里真实存在的整数字段：
/// 缺了就如实说「未返回计数」，绝不把缺失当 0 显示（曾因此在弹窗里长期显示
/// 「上游发现 0 个」而实际是 38 个）。
pub fn picker_note(v: &Value, prov: &str) -> String {
    let arr = v["models"].as_array();
    let total = arr.map(|a| a.len()).unwrap_or(0);
    let on = arr
        .map(|a| {
            a.iter()
                .filter(|m| m["enabled"].as_bool().unwrap_or(false))
                .count()
        })
        .unwrap_or(0);
    let rj = &v["refresh"];
    match (rj["models_found"].as_u64(), rj["new_models_count"].as_u64()) {
        (Some(f), Some(n)) => format!(
            "{prov} · 上游发现 {f} 个 · 新发现 {n} 个 · 清单 {total} 个 · 已启用 {on} 个"
        ),
        _ => match rj["raw"].as_str() {
            Some(raw) => format!(
                "{prov} · 刷新响应无法解析（{raw}）· 清单 {total} 个 · 已启用 {on} 个"
            ),
            None => format!("{prov} · 上游未返回计数 · 清单 {total} 个 · 已启用 {on} 个"),
        },
    }
}

#[cfg(test)]
mod usage_total_tests {
    #[test]
    fn key_quota_axes_prefer_current_window_and_never_fill_unknown_from_raw_fields() {
        let current=super::parse_key(&serde_json::json!({
            "rpm_count":99,"rpd_count":88,"tpm_total":77,"tpd_total":66,
            "rpm_limit":100,"rpd_limit":200,"tpm_limit":300,"tpd_limit":400,
            "rate_usage":{"axes":{
                "rpm":{"used":0,"limit":10},
                "rpd":{"used":2,"limit":null},
                "tpm":{"used":"bad","limit":0},
                "tpd":{}
            }}
        }));
        assert_eq!((current.rpm_used,current.rpm_limit),(Some(0),Some(10)));
        assert_eq!((current.rpd_used,current.rpd_limit),(Some(2),None));
        assert_eq!((current.tpm_used,current.tpm_limit),(None,Some(0)));
        assert_eq!((current.tpd_used,current.tpd_limit),(None,None));
        let invalid=super::parse_key(&serde_json::json!({"rpm_count":99,"rpm_limit":100,"rate_usage":{"axes":null}}));
        assert_eq!((invalid.rpm_used,invalid.rpm_limit),(None,None));
        let legacy=super::parse_key(&serde_json::json!({"rpm_count":0,"rpm_limit":12,"tpd_total":42}));
        assert_eq!((legacy.rpm_used,legacy.rpm_limit),(Some(0),Some(12)));
        assert_eq!((legacy.tpd_used,legacy.tpd_limit),(Some(42),None));
    }

    #[test]
    fn model_error_counts_distinguish_empty_missing_invalid_and_overflow() {
        for bad in [
            serde_json::json!({}),
            serde_json::json!({"error_counts":{"429":"bad"}}),
            serde_json::json!({"error_counts":{"429":u64::MAX,"500":1}}),
        ] {
            let row=super::parse_model(&bad);
            assert!(row.reported_error_total.is_none());
            assert!(row.error_detail.is_empty());
        }
        assert_eq!(super::parse_model(&serde_json::json!({"error_counts":{}})).reported_error_total,Some(0));
        assert_eq!(super::parse_model(&serde_json::json!({"error_counts":{"429":6,"500":3}})).reported_error_total,Some(9));
    }

    use super::*;
    use serde_json::json;

    #[test]
    fn model_enabled_requires_explicit_boolean_evidence() {
        for raw in [json!({}), json!({"enabled":null}), json!({"enabled":"true"}), json!({"enabled":1})] {
            let row = parse_model(&raw);
            assert_eq!(row.reported_enabled, None);
            assert!(!row.enabled);
        }
        for on in [false, true] {
            let row = parse_model(&json!({"enabled":on}));
            assert_eq!(row.reported_enabled, Some(on));
            assert_eq!(row.enabled, on);
        }
    }

    #[test]
    fn mixed_reported_and_estimated_tokens_are_not_double_counted() {
        let v = json!({"total_prompt_tokens": 90, "total_completion_tokens": 60,
                       "reported_tokens": 100, "estimated_tokens": 50});
        assert_eq!(parse_model_usage(&v).total_tokens, 150);
        assert_eq!(parse_summary(&v).total_tokens, 150);
    }

    #[test]
    fn provider_key_evidence_distinguishes_missing_invalid_and_known_empty() {
        // 缺失：total_keys 假零，但证据为 None / 未报告列表
        let missing = parse_provider(&json!({"name": "a"}));
        assert_eq!(missing.total_keys, 0);
        assert_eq!(missing.total_keys_reported, None);
        assert!(!missing.keys_reported);
        // 非法类型同样未知，不冒充已知空
        let invalid = parse_provider(&json!({"name": "b", "total_keys": "0", "keys": {}}));
        assert_eq!(invalid.total_keys_reported, None);
        assert!(!invalid.keys_reported);
        // 已知空：明确 0 + 空数组
        let known = parse_provider(&json!({"name": "c", "total_keys": 0, "keys": []}));
        assert_eq!(known.total_keys_reported, Some(0));
        assert!(known.keys_reported);
    }

    #[test]
    fn reported_key_counts_distinguish_zero_missing_invalid_inconsistent_and_overflow() {
        let counts = |providers: Value| parse_status(json!({"providers":providers})).reported_key_counts();
        assert_eq!(counts(json!([])), ReportedKeyCounts {available:Some(0),total:Some(0)});
        assert_eq!(counts(json!([{"name":"a","available_keys":0,"total_keys":0}])),
            ReportedKeyCounts {available:Some(0),total:Some(0)});
        let known = counts(json!([{"name":"a","available_keys":2,"total_keys":3},
            {"name":"b","available_keys":2,"total_keys":6}]));
        assert_eq!(known, ReportedKeyCounts {available:Some(4),total:Some(9)});
        assert_eq!(known.ratio(), Some(4.0/9.0));
        for bad in [json!(null), json!("0"), json!(-1), json!(0.5)] {
            let c = counts(json!([{"name":"a","available_keys":bad,"total_keys":9}]));
            assert_eq!(c, ReportedKeyCounts {available:None,total:Some(9)});
            assert!(c.ratio().is_none());
        }
        assert_eq!(counts(json!([{"name":"a","available_keys":2}])),
            ReportedKeyCounts {available:Some(2),total:None});
        assert_eq!(counts(json!([{"name":"a","total_keys":3},{"name":"b","available_keys":2,"total_keys":6}])),
            ReportedKeyCounts {available:None,total:Some(9)});
        assert_eq!(counts(json!([{"name":"a","available_keys":4,"total_keys":3},
            {"name":"b","available_keys":1,"total_keys":6}])),
            ReportedKeyCounts {available:None,total:Some(9)});
        assert_eq!(counts(json!([{"name":"a","available_keys":u64::MAX,"total_keys":u64::MAX},
            {"name":"b","available_keys":1,"total_keys":1}])), ReportedKeyCounts::default());
        assert!(counts(json!([])).ratio().is_none());
        for invalid in [json!(null), json!({}), json!([null]), json!([{"name":" "}]),
            json!([{"name":"a"},{"name":"a"}])] {
            let snap = parse_status(json!({"providers":invalid}));
            assert!(!snap.ok);
            assert_eq!(snap.reported_key_counts(), ReportedKeyCounts::default());
        }
    }

    #[test]
    fn explicit_zero_is_not_overridden_and_legacy_breakdown_is_supported() {
        assert_eq!(parse_model_usage(&json!({"total_tokens":0,"reported_tokens":99})).total_tokens, 0);
        assert_eq!(parse_summary(&json!({"total_tokens":0,"estimated_tokens":99})).total_tokens, 0);
        assert_eq!(parse_model_usage(&json!({"reported_tokens":100,"estimated_tokens":50})).total_tokens, 150);
    }
}
