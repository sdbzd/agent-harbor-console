//! UI 层：只负责渲染。
//!
//! 依赖方向是单向的：`ui` → `kernel`，**禁止反向**。
//! 页面不直接写配置文件、不直接发 HTTP —— 那些动作返回 `Action`，
//! 由 `app/actions.rs` 统一执行（Phase 5 完成）。

pub mod analytics_page;
pub mod context_inspector;
pub mod dashboard_page;
pub mod dialogs;
pub mod keys_page;
pub(crate) mod key_quota_editor;
pub(crate) mod key_quota_workspace;
pub mod logs_page;
pub mod metadata_page;
pub mod models_page;
pub mod playground_page;
pub mod reliability_page;
pub mod radar_page;
pub mod routes_page;
pub mod settings_page;
pub mod strategy_page;
pub mod svc;
pub mod theme;
pub mod trace_page;
pub mod widgets;

pub mod updater_page;
pub mod live_flow_page;
