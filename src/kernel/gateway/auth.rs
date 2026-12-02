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

pub fn request(method: &str, url: &str) -> ureq::Request {
    // Never forward credentials across a redirect, even to a similar hostname.
    let agent = ureq::AgentBuilder::new().redirects(0).build();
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
