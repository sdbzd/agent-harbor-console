//! Radar API: public candidate metadata only; no credential or routing writes.
use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub struct RadarCatalog {
    pub schema_version: u32,
    pub source: String,
    pub live_sync: bool,
    pub resources: Vec<RadarResource>,
}

#[derive(Debug, Deserialize)]
pub struct RadarResource {
    pub id: String,
    pub name: String,
    pub official_portal: String,
    pub official_docs: String,
    pub adapter_hint: String,
    pub policy_status: String,
    pub quota: Option<serde_json::Value>,
    pub connection_status: String,
    #[serde(default)]
    pub configured_channels: Vec<RadarChannel>,
}

#[derive(Debug, Deserialize)]
pub struct RadarChannel {
    pub name: String,
    pub enabled: bool,
    pub configured_key_count: usize,
}

pub fn fetch_radar(base: &str) -> Result<RadarCatalog, String> {
    let raw = super::api::get_json(base, "/admin/radar/resources").map_err(|e| match e.as_str() {
        "HTTP 404" => "HTTP 404 — Radar endpoint not supported by this gateway".into(),
        "HTTP 401" | "HTTP 403" => format!("{e} — check HARBOR_ADMIN_TOKEN and HARBOR_CONSOLE_URL"),
        _ => e,
    })?;
    decode(raw)
}

fn decode(raw: serde_json::Value) -> Result<RadarCatalog, String> {
    let catalog: RadarCatalog = serde_json::from_value(raw)
        .map_err(|_| "Invalid Radar response schema".to_string())?;
    if catalog.schema_version != 1 {
        return Err(format!("Unsupported Radar schema: {}", catalog.schema_version));
    }
    Ok(catalog)
}

/// Only explicit, visibly labelled HTTPS links; no automatic browsing.
pub fn public_https_link(value: &str) -> bool {
    let Some(rest) = value.strip_prefix("https://") else { return false; };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    !authority.is_empty() && !authority.contains('@') && !value.contains('\\')
        && !value.chars().any(|c| c.is_whitespace() || c.is_control())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn candidate_never_implies_verified_quota() {
        let c = decode(serde_json::json!({"schema_version":1,"source":"bundled_seed","live_sync":false,"resources":[{
            "id":"groq","name":"Groq","official_portal":"https://console.groq.com/keys","official_docs":"https://console.groq.com/docs","adapter_hint":"openai_compatible","policy_status":"unverified","quota":null,"connection_status":"not_detected","configured_channels":[]
        }]})).unwrap();
        assert!(!c.live_sync);
        assert!(c.resources[0].quota.is_none());
        assert_eq!(c.resources[0].connection_status,"not_detected");
    }
    #[test]
    fn invalid_catalog_does_not_look_empty() {
        assert!(decode(serde_json::json!({})).is_err());
        assert!(decode(serde_json::json!({"schema_version":2,"source":"test","live_sync":false,"resources":[]})).is_err());
    }
    #[test]
    fn links_require_https_and_no_userinfo() {
        assert!(public_https_link("https://console.groq.com/keys"));
        assert!(!public_https_link("javascript:alert(1)"));
        assert!(!public_https_link("https://trusted.example@evil.example/"));
        assert!(!public_https_link("https://trusted.example\\evil.example/"));
    }
}
