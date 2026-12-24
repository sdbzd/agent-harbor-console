//! 路由 / 路由组 / 供应商 / 热重载
//! 数据源：/admin/routing/routes、/admin/routing/groups、/admin/routing-groups、
//!         /admin/status（供应商）、/admin/hot-reload

use crate::kernel::i18n;
use crate::config_io::{ConfigIo, Target};
use crate::gateway::{CircuitView, RouteGroupView, RouteView, Snapshot};
use crate::theme::*;
use crate::widgets::*;
use egui::{
    Frame, Margin, RichText,
    Ui,
};
use serde_yaml::Value;

#[derive(Default)]
pub struct RoutesUi {
    pub tab: usize, // 0 路由 1 路由组 2 供应商 3 热重载
    pub search: String,
    pub open: std::collections::HashSet<String>,
    pub io: ConfigIo,
    /// 路由配置草稿（Some = 弹窗打开）
    pub cfg: Option<CfgDraft>,
    /// 分组管理草稿（Some = 弹窗打开）
    pub gm: Option<GroupMgr>,
}

pub enum RoutesAction {
    None,
    Refresh,
    Post(String),
    /// 保存路由配置
    SaveCfg(Box<CfgDraft>),
    /// 只回报一条状态栏消息（弹窗内已完成写入）
    Note(Result<String, String>),
}

pub fn show(
    ui: &mut Ui,
    snap: &Snapshot,
    routes: Option<&Vec<RouteView>>,
    groups: Option<&Vec<RouteGroupView>>,
    hot: Option<&Vec<(String, String)>>,
    circuits: Option<&Vec<CircuitView>>,
    rui: &mut RoutesUi,
) -> RoutesAction {
    let mut act = RoutesAction::None;
    // 网关没在跑：路由 / 分组两张表退回「按 config.yaml 推导」，页面照样有内容可看可改
    // Each endpoint may fail or complete independently; only derive the active tab.
    let fb_routes = (rui.tab == 0 && routes.is_none()).then(|| file_routes(&rui.io));
    let fb_groups = (rui.tab == 1 && groups.is_none()).then(|| file_groups(&rui.io));
    Frame::new()
        .inner_margin(Margin {
            left: page_margin_x(ui),
            right: page_margin_x(ui),
            top: 14,
            bottom: 20,
            ..Default::default()
        })
        .show(ui, |ui| {
            page_header(
                ui,
                i18n::t("路由"),
                i18n::t("路由前缀、供应商分组、供应商状态与热重载"),
                |ui| {
                    if primary_button(ui, i18n::t("刷新")).clicked() {
                        act = RoutesAction::Refresh;
                    }
                    if outline_button(ui, i18n::t("配置")).clicked() {
                        if rui.cfg.is_none() {
                            let c = RouteCfg::load(&rui.io);
                            rui.cfg = Some(CfgDraft::new(c, &rui.io));
                        }
                    }
                    if outline_button(ui, i18n::t("分组管理")).clicked() {
                        if rui.gm.is_none() {
                            rui.gm = Some(GroupMgr::load(&rui.io));
                        }
                    }
                },
            );
            ui.add_space(10.0);
            rui.tab = segmented(ui, &[i18n::t("路由"), i18n::t("路由组"), i18n::t("供应商"), i18n::t("热重载")], rui.tab);
            ui.add_space(10.0);
            if fb_routes.is_some() || fb_groups.is_some() {
                ui.horizontal_wrapped(|ui| {
                    dot(ui, AMBER, 4.0);
                    ui.label(
                        RichText::new(
                            i18n::t("当前未取得运行态数据，下表来自本地配置；运行时健康度和密钥可用性以网关为准。"),
                        )
                        .small()
                        .color(TEXT_MUTED),
                    );
                });
                ui.add_space(6.0);
            }
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .scroll_bar_visibility(
                    egui::containers::scroll_area::ScrollBarVisibility::AlwaysVisible,
                )
                .show(ui, |ui| match rui.tab {
                    0 => tab_routes(ui, routes.or(fb_routes.as_ref()), rui, &mut act),
                    1 => tab_groups(ui, groups.or(fb_groups.as_ref()), rui, &mut act),
                    2 => tab_providers(ui, snap, circuits, &mut act),
                    _ => tab_hot(ui, hot, &mut act),
                });
        });
    if let Some(d) = rui.cfg.take() {
        let io = rui.io.clone();
        if let Some(act2) = dlg_cfg(ui, &mut rui.cfg, d, &io, snap) {
            act = act2;
        }
    }
    if let Some(m) = rui.gm.take() {
        let io = rui.io.clone();
        if let Some(act2) = dlg_groups(ui, &mut rui.gm, m, &io, snap) {
            act = act2;
        }
    }
    act
}


// ── 路由配置（config.yaml 的 routing / adaptive_routing / fallback） ──

/// `routing.strategy` 的合法取值，与网关 `RoutingStrategy::from_str` 对齐。
/// 显示名要翻译，所以是函数不是 const（`t()` 不能进 const）。
pub fn strategies() -> [(&'static str, &'static str); 9] {
    [
        ("scored", i18n::t("评分（推荐）")),
        ("round_robin", i18n::t("轮询")),
        ("random", i18n::t("随机")),
        ("least_failed", i18n::t("最少失败")),
        ("least_rate", i18n::t("最少限流")),
        ("priority", i18n::t("优先级")),
        ("load_balance", i18n::t("负载均衡")),
        ("fallback", i18n::t("顺序兜底")),
        ("conditional", i18n::t("条件")),
    ]
}

// 域逻辑已下沉到 `kernel/routes/`（纯逻辑，零 egui）。
// 这里用 glob 引入，保持原有调用点不变 —— 页面只负责渲染，不碰 YAML 读写。
use crate::kernel::routes::*;

/// 路由卡上的启停开关。落点按卡片类型分流，一条路径一个控制点：
///   auto    → adaptive_routing.enabled        （总闸）
///   agent   → adaptive_routing.agent_profiles.<名>.enabled
///   其它    → providers.<名>.enabled          （渠道自身）
/// 写成功就顺带要一次刷新，卡片显示的永远是文件与网关的真值；
/// 写失败时不刷新，下一帧自动回弹成原状态，状态栏说明原因。
fn route_switch(
    ui: &mut Ui,
    io: &ConfigIo,
    r: &RouteView,
    want: bool,
    act: &mut RoutesAction,
) {
    // 开关 = config.yaml 里的意图（点下去立刻翻转，不用等网关 26s 重载）
    let mut on = want;
    if !switch_sized(ui, &mut on, 30.0, 17.0, true).changed() {
        if want != r.enabled {
            // 意图与生效值不一致时如实标出来，不假装一切正常
            status_text(ui, i18n::t("待生效"), AMBER);
        }
        return;
    }
    let path: Vec<&str> = match r.kind.as_str() {
        "auto" => vec!["adaptive_routing", "enabled"],
        "agent" => vec!["adaptive_routing", "agent_profiles", r.name.as_str(), "enabled"],
        _ => vec!["providers", r.name.as_str(), "enabled"],
    };
    match io.set_path(Target::Config, &path, &Value::Bool(on)) {
        Ok(()) => {
            *act = RoutesAction::Note(Ok(i18n::tf("已{}{}路由 {}", &[&if on { i18n::t("已启用") } else { i18n::t("已停用") }, &if r.kind == "provider" { i18n::t("渠道") } else { &r.kind }, &r.name])));
        }
        Err(e) => *act = RoutesAction::Note(Err(e)),
    }
}



mod dlg_cfg;
mod dlg_groups;
mod tab_groups;
mod tab_hot;
mod tab_providers;
mod tab_routes;

use dlg_cfg::*;
use dlg_groups::*;
use tab_groups::*;
use tab_hot::*;
use tab_providers::*;
use tab_routes::*;

#[cfg(test)]
mod responsive_route_layout_tests {
    use super::*;
    use crate::dashboard_page::compact_layout_test_support as layout;
    use egui::{Pos2, Rect, Vec2};

    #[test]
    fn route_header_and_hot_reload_action_survive_responsive_page_inset() {
        for dark in [false,true] {
            for width in [1600.0,900.0] {
                let ctx=egui::Context::default();
                crate::theme::apply_light(&ctx);
                crate::theme::set_graphite(&ctx,dark);
                // No calls that read or write config: the hot reload tab
                // renders supplied state and returns an inert action value.
                let mut rui=RoutesUi {tab:3,search:String::new(),open:Default::default(),
                    io:ConfigIo::new(std::env::temp_dir().join("fag-route-layout-inert")),
                    cfg:None,gm:None};
                let snap=Snapshot::default();
                let hot=vec![("fixture-key".into(),"fixture-value".into())];
                let mut render=|events| {
                    let mut action=RoutesAction::None;
                    let out=ctx.run_ui(egui::RawInput {
                        screen_rect:Some(Rect::from_min_size(Pos2::ZERO,Vec2::new(width,1100.0))),
                        events,..Default::default()
                    },|ui| {
                        crate::theme::graphite::scope(ui,|ui| {
                            action=show(ui,&snap,None,None,Some(&hot),None,&mut rui);
                        });
                    });
                    (out,action)
                };
                let (first,act)=render(Vec::new());
                assert!(matches!(act,RoutesAction::None));
                for label in [i18n::t("刷新"),i18n::t("配置"),i18n::t("分组管理"),"fixture-value"] {
                    layout::text(&first.shapes,label);
                }
                let pos=layout::text(&first.shapes,i18n::t("立即重载")).center();
                assert!(pos.x>0.0 && pos.x<width,"hot reload control outside viewport");
                let pointer=|pressed|egui::Event::PointerButton {pos,button:egui::PointerButton::Primary,
                    pressed,modifiers:egui::Modifiers::NONE};
                render(vec![egui::Event::PointerMoved(pos),pointer(true)]);
                let (_,act)=render(vec![pointer(false)]);
                assert!(matches!(act,RoutesAction::Post(path) if path=="/admin/hot-reload/reload"),
                    "hot reload control did not yield its existing intent");
            }
        }
    }
}
