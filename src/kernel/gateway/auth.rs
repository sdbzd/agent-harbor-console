//! Credentials are scoped to one explicitly selected loopback origin.
//! The GUI does not persist management or inference tokens. A remote gateway
//! can be reached through a trusted SSH tunnel terminating on 127.0.0.1.

const DEFAULT_ORIGIN: &str = "http://127.0.0.1:9000";

fn valid_origin(origin: &str) -> bool {
    let Some(port) = origin.strip_prefix("http://127.0.0.1:") else { return false; };
    !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit())
        && port.parse::<u16>().is_ok_and(|p| p != 0)
}

fn token_name(origin: &str, url: &str) -> Option<&'static str> {
    if !valid_origin(origin) { return None; }
    let path = url.strip_prefix(origin)?;
    if !path.starts_with('/') || path.starts_with("//") || path.contains('\\') { return None; }
    let path = path.split(['?', '#']).next()?;
    if path == "/health/live" || path == "/console" { return None; }
    let management = ["/admin", "/status", "/metrics", "/providers", "/health"];
    if management.iter().any(|p| path == *p || path.strip_prefix(*p).is_some_and(|s| s.starts_with('/'))) {
        Some("HARBOR_ADMIN_TOKEN")
    } else if path.split('/').any(|segment| segment == "v1") {
        Some("HARBOR_INFERENCE_TOKEN")
    } else { None }
}

pub fn authorize(request: ureq::Request, url: &str) -> ureq::Request {
    let origin = std::env::var("HARBOR_CONSOLE_URL").unwrap_or_else(|_| DEFAULT_ORIGIN.to_string());
    let Some(name) = token_name(origin.trim_end_matches('/'), url) else { return request; };
    let Ok(token) = std::env::var(name) else { return request; };
    if token.trim().is_empty() || token.chars().any(|c| c.is_whitespace() || c.is_control()) { return request; }
    request.set("Authorization", &format!("Bearer {token}"))
}

/// Explain a management 401/403 without exposing any credential values or
/// widening the configured token origin.
pub fn admin_auth_hint(base: &str) -> &'static str {
    let origin = std::env::var("HARBOR_CONSOLE_URL").unwrap_or_else(|_| DEFAULT_ORIGIN.to_string());
    let url = format!("{}/admin/status", base.trim_end_matches('/'));
    if token_name(origin.trim_end_matches('/'), &url) != Some("HARBOR_ADMIN_TOKEN") {
        return "当前地址与管理 Token 绑定的地址不一致，请核对 HARBOR_CONSOLE_URL";
    }
    match std::env::var("HARBOR_ADMIN_TOKEN") {
        Ok(token) if !token.trim().is_empty() && !token.chars().any(|c| c.is_whitespace() || c.is_control()) =>
            "管理 Token 已提供，请核对其与网关配置是否一致",
        _ => "未提供有效的 HARBOR_ADMIN_TOKEN，请检查启动环境",
    }
}

pub fn request(method: &str, url: &str) -> ureq::Request {
    // Never forward credentials across a redirect, even to a similar hostname.
    static AGENT: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    let agent = AGENT.get_or_init(|| ureq::AgentBuilder::new().redirects(0).build());
    // Authorization stays per request and origin-scoped; no credential is stored in the pool.
    authorize(agent.request(method, url), url)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tokens_are_origin_and_surface_scoped() {
        assert_eq!(token_name(DEFAULT_ORIGIN, "http://127.0.0.1:9000/admin/radar/resources"), Some("HARBOR_ADMIN_TOKEN"));
        assert_eq!(token_name(DEFAULT_ORIGIN, "http://127.0.0.1:9000/nvidia/v1/chat/completions"), Some("HARBOR_INFERENCE_TOKEN"));
        for url in ["http://127.0.0.1:90001/admin/status", "http://127.0.0.1:9000@evil.example/admin/status", "http://evil.example/admin/status", "http://127.0.0.1:9000/health/live"] {
            assert_eq!(token_name(DEFAULT_ORIGIN, url), None);
        }
        assert_eq!(token_name("http://evil.example:9000", "http://evil.example:9000/admin/status"), None);
    }
}
