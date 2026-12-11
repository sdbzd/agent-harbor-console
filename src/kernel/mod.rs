//! 内核层：纯逻辑，**禁止 `use egui`**。
//!
//! 这里放所有不依赖 UI 框架的东西：HTTP 客户端、DTO、配置读写、进程控制、
//! 会话/预设持久化。UI 层（`src/ui/`）只允许依赖这里，反向禁止。
//!
//! 门禁：`grep -rn "egui" src/kernel/` 必须为空（`service.rs` 的 `Svc::ui`
//! 在 Phase 2 移到 `ui/svc.rs` 后达成）。

pub mod chat;
pub mod config_io;
pub mod gateway;
pub mod i18n;
pub mod repaint;
pub mod routes;
pub mod service;
pub mod store;

pub mod updater;
