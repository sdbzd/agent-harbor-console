//! 内核层需要的「重绘通知」能力。
//!
//! 2026-11-13 内核/UI 分离：内核**不许直接依赖 egui**。否则后台轮询线程
//! 里写 `egui::Context::request_repaint()`，等于把 GUI 框架钉死在内核层 ——
//! 换 GUI 框架（egui → iced / Tauri）就得重写全部网络线程。
//!
//! 这里只留一个闭包：UI 层传 `ctx.request_repaint()`，测试 / CLI 传空闭包。
//! 内核只负责「数据到了，叫一声」，叫醒谁与内核无关。

use std::sync::Arc;

/// 重绘通知。`Arc` 而不是 `Box`，因为多个线程（轮询 / 事件流 / SSE）各持一份。
pub type Repaint = Arc<dyn Fn() + Send + Sync>;

/// 由任意 `Fn` 构造。UI 层用它包 `egui::Context`。
pub fn repaint_fn<F>(f: F) -> Repaint
where
    F: Fn() + Send + Sync + 'static,
{
    Arc::new(f)
}
