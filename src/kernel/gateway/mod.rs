//! 网关 HTTP 客户端：视图类型 + 解析 + 端点 + 异步取数器。
//!
//! 纯逻辑，零 egui。
//!
//! 分层（Phase 3 拆分）：
//! - `dto`     视图类型，只保留页面要渲染的字段
//! - `parse`   JSON → 视图，容错解析
//! - `api`     一个 `fetch_*` 对应一个 `/admin/*` 端点
//! - `fetcher` 异步取数器 + 后台线程
//!
//! 对外仍然是一层：`crate::kernel::gateway::*` 全部再导出，调用点不用改。
#![allow(dead_code)]

pub mod api;
pub mod context_inspector;
pub mod auth;
pub(crate) mod key_quota;
pub mod radar;
pub mod dto;
pub mod fetcher;
pub mod parse;

pub use api::*;
pub use context_inspector::*;
pub use radar::*;
pub use dto::*;
pub use fetcher::*;
pub use parse::*;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn rows() -> Value {
        json!([
            { "model": "a", "enabled": true,  "overall_status": "available" },
            { "model": "b", "enabled": false, "overall_status": "disabled" },
            { "model": "c", "enabled": true,  "overall_status": "unavailable" }
        ])
    }

    #[test]
    fn picker_note_uses_real_counts_from_refresh() {
        let v = json!({
            "refresh": {
                "success": true,
                "provider": "modelscope",
                "models_found": 38,
                "new_models_count": 2,
                "new_models": ["x", "y"],
                "health": {}
            },
            "models": rows()
        });
        assert_eq!(
            picker_note(&v, "modelscope"),
            "modelscope · 上游发现 38 个 · 新发现 2 个 · 清单 3 个 · 已启用 2 个"
        );
    }

    #[test]
    fn picker_note_says_unknown_instead_of_zero_when_counts_missing() {
        let v = json!({ "refresh": { "success": true }, "models": rows() });
        let n = picker_note(&v, "nvidia");
        assert!(n.contains("上游未返回计数"), "{n}");
        assert!(!n.contains("上游发现 0 个"), "{n}");
        assert!(n.contains("清单 3 个"), "{n}");
        assert!(n.contains("已启用 2 个"), "{n}");
    }

    #[test]
    fn picker_note_surfaces_unparseable_raw_body() {
        let v = json!({ "refresh": { "raw": "<html>502</html>" }, "models": rows() });
        let n = picker_note(&v, "amd_api");
        assert!(n.contains("刷新响应无法解析"), "{n}");
        assert!(n.contains("<html>502</html>"), "{n}");
    }

    /// 打真网关跑一遍真实链路（网络 + 解析 + 格式化），默认不跑：
    /// `cargo test --release -- --ignored --nocapture live_picker`
    #[test]
    #[ignore = "需要本地网关 127.0.0.1:9000 在线"]
    fn live_picker_note_modelscope() {
        let v = refresh_provider_models("http://127.0.0.1:9000", "modelscope")
            .expect("refresh_provider_models failed");
        let n = picker_note(&v, "modelscope");
        println!("NOTE = {n}");
        assert!(!n.contains("上游发现 0 个"), "计数仍是 0：{n}");
        assert!(!n.contains("无法解析"), "刷新响应解析失败：{n}");
    }
}
