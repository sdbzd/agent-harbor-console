//! 路由 / 路由组 / 供应商 / 热重载
//! 数据源：/admin/routing/routes、/admin/routing/groups、/admin/routing-groups、
//!         /admin/status（供应商）、/admin/hot-reload

use crate::kernel::i18n;
use crate::config_io::{ConfigIo, Target};
mod local_scope;
use local_scope::{LocalRouteScope, RouteRevision, EditPath};
pub(crate) use local_scope::LocalAgentModelEditor;
use crate::gateway::{CircuitView, RouteGroupView, RouteView, Snapshot};
use crate::theme::{self, graphite::{self, palette_for_ui}};
use crate::ui::trace_page::observation_skin as skin;
use crate::widgets::surface::{self, Tone};
use crate::widgets::*;
use egui::{
    Frame, Margin, RichText,
    Ui,
};
use serde_yaml::Value;

#[derive(Default)]
pub struct RoutesUi {
    pub(crate) runtime_connected: bool,
    pub tab: usize, // 0 路由 1 路由组 2 供应商 3 热重载
    pub search: String,
    pub open: std::collections::HashSet<String>,
    pub io: ConfigIo,
    /// 路由配置草稿（Some = 弹窗打开）
    pub cfg: Option<CfgDraft>,
    /// 分组管理草稿（Some = 弹窗打开）
    pub gm: Option<GroupMgr>,
    pub(crate) local: Option<LocalRouteScope>,
    pub(crate) cfg_stamp: Option<RouteRevision>,
    pub(crate) group_stamp: Option<RouteRevision>,
}

impl RoutesUi {
    pub fn leave_local_editor(&mut self) {
        if self.local.take().is_some() {
            self.cfg = None;
            self.gm = None;
            self.cfg_stamp = None;
            self.group_stamp = None;
            self.search.clear();
            self.open.clear();
        }
    }

    pub fn local_editor_active(&self) -> bool { self.local.is_some() }

    fn enter_local_editor(&mut self) -> Result<(), String> {
        let scope = LocalRouteScope::enter(&self.io)?;
        self.leave_local_editor();
        self.local = Some(scope);
        self.tab = self.tab.min(1);
        self.search.clear();
        self.open.clear();
        Ok(())
    }
}

pub enum RoutesAction {
    None,
    Refresh,
    Post(String),
    ManageKeys(String),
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
    graphite::page(ui, |ui| show_surface(ui, snap, routes, groups, hot, circuits, rui))
}

fn show_surface(
    ui: &mut Ui,
    snap: &Snapshot,
    routes: Option<&Vec<RouteView>>,
    groups: Option<&Vec<RouteGroupView>>,
    hot: Option<&Vec<(String, String)>>,
    circuits: Option<&Vec<CircuitView>>,
    rui: &mut RoutesUi,
) -> RoutesAction {
    let palette = palette_for_ui(ui);
    let mut act = RoutesAction::None;
    // Runtime never reads local intent or silently falls back to another
    // deployment. Local rows and all file drafts require deliberate entry.
    if let Some(error) = rui.local.as_mut().and_then(|s| s.poll_validate(&rui.io).err()) {
        rui.leave_local_editor();
        act = RoutesAction::Note(Err(error));
    }
    let local = rui.local.is_some();
    Frame::new()
        .inner_margin(Margin {
            left: page_margin_x(ui),
            right: page_margin_x(ui),
            top: 14,
            bottom: 20,
            ..Default::default()
        })
        .show(ui, |ui| {
            skin::page_header(
                ui,
                i18n::t("路由"),
                i18n::t("路由前缀、供应商分组、供应商状态与热重载"),
                |ui| {
                    if local {
                        if skin::outline_button(ui, i18n::t("返回运行态")).clicked() {
                            rui.leave_local_editor();
                            act = RoutesAction::Refresh;
                        }
                        if let Some(scope) = rui.local.as_ref() {
                            if skin::outline_button(ui, i18n::t("配置")).clicked() && rui.cfg.is_none() && rui.gm.is_none() {
                                let c = RouteCfg::load(&scope.io);
                                if c.error.is_none() && scope.validate(&rui.io).is_ok() {
                                    rui.cfg = Some(CfgDraft::new(c, &scope.io));
                                    rui.cfg_stamp = Some(scope.revision);
                                } else {
                                    act = RoutesAction::Note(Err(local_scope::local_scope_error()));
                                }
                            }
                            if skin::outline_button(ui, i18n::t("分组管理")).clicked() && rui.gm.is_none() && rui.cfg.is_none() {
                                if scope.validate(&rui.io).is_ok() {
                                    rui.gm = Some(GroupMgr::load(&scope.io));
                                } else {
                                    act = RoutesAction::Note(Err(local_scope::local_scope_error()));
                                }
                            }
                        }
                    } else {
                        if skin::primary_button(ui, i18n::t("刷新")).clicked() {
                            act = RoutesAction::Refresh;
                        }
                        if skin::outline_button(ui, i18n::t("编辑本地路由配置")).clicked() {
                            if let Err(e) = rui.enter_local_editor() {
                                act = RoutesAction::Note(Err(e));
                            }
                        }
                    }
                },
            );
            ui.add_space(10.0);
            // A mode transition takes effect on the next frame; never use
            // the earlier mode's rows with the newly selected editor scope.
            if local != rui.local.is_some() { return; }
            if local {
                let scope = rui.local.as_ref().unwrap();
                ui.horizontal_wrapped(|ui| {
                    theme::dot(ui, palette.amber, 4.0);
                    ui.label(RichText::new(i18n::t("本地文件编辑（不代表所选网关运行态）")).small().color(palette.text_muted));
                });
                route_modal_path(ui, &scope.io.config_path());
                ui.label(RichText::new(i18n::t("保存仅写本地文件；不触发远端刷新。多字段操作失败时请核对文件。")).small().color(palette.text_muted));
                rui.tab = skin::segmented(ui, &[i18n::t("路由"), i18n::t("路由组")], rui.tab.min(1));
            } else {
                ui.label(RichText::new(i18n::t("所选网关运行态（路由/分组只读；文件修改请进入本地编辑）")).small().color(palette.text_muted));
                rui.tab = skin::segmented(ui, &[i18n::t("路由"), i18n::t("路由组"), i18n::t("供应商"), i18n::t("热重载")], rui.tab);
                if (rui.tab == 0 && routes.is_none()) || (rui.tab == 1 && groups.is_none()) {
                    ui.label(RichText::new(i18n::t("尚未取得所选网关运行态数据")).small().color(palette.text_muted));
                }
            }
            // Select local rows only after the active tab has processed input.
            let file_routes = rui.local.as_ref().filter(|_| rui.tab == 0).map(|s| s.views.routes.clone());
            let file_groups = rui.local.as_ref().filter(|_| rui.tab == 1).map(|s| s.views.groups.clone());
            ui.add_space(10.0);
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .scroll_bar_visibility(
                    egui::containers::scroll_area::ScrollBarVisibility::AlwaysVisible,
                )
                .show(ui, |ui| match rui.tab {
                    0 => tab_routes(ui, if local { file_routes.as_ref() } else { routes }, rui, &mut act),
                    1 => tab_groups(ui, if local { file_groups.as_ref() } else { groups }, rui, &mut act),
                    2 => tab_providers(ui, snap, circuits, rui.runtime_connected, &mut act),
                    _ => tab_hot(ui, hot, &mut act),
                });
        });
    if let Some(scope) = rui.local.as_mut() {
        if let Some(d) = rui.cfg.take() {
            let io = scope.io.clone();
            if let Some(d) = dlg_cfg(ui, &mut rui.cfg, d, &io, &scope.views.provider_names) {
                act = save_cfg_draft(scope,&rui.io,&mut rui.cfg_stamp,&mut rui.cfg,d);
            }
        }
        if rui.cfg.is_none() { rui.cfg_stamp = None; }
        if let Some(m) = rui.gm.take() {
            if let Some(act2) = dlg_groups(ui, &mut rui.gm, m, scope, &rui.io, &mut rui.group_stamp) {
                act = act2;
            }
        }
    } else {
        rui.cfg = None;
        rui.gm = None;
        rui.cfg_stamp = None;
        rui.group_stamp = None;
    }
    act
}


// Preserve correctable before-write failures without resurrecting a
// conflicted or possibly partially committed legacy draft.
fn save_cfg_draft(scope:&mut LocalRouteScope, root:&ConfigIo,
    stamp:&mut Option<RouteRevision>, slot:&mut Option<CfgDraft>, mut draft:CfgDraft) -> RoutesAction
{
    let edits=local_scope::cfg_paths(&draft);
    let result = (*stamp).ok_or_else(local_scope::local_scope_error)
        .and_then(|expected|scope.apply(root,expected,&edits,|io|draft.save(io)));
    match result {
        Ok(n)=>{
            *stamp=None;
            RoutesAction::Note(Ok(i18n::tf("路由配置已写入（{} 项）",&[&n])))
        }
        Err(e)=>{
            if scope.validate(root).is_ok() && *stamp==Some(scope.revision) {
                draft.error=Some(e.clone());
                *slot=Some(draft);
            } else { *stamp=None; }
            RoutesAction::Note(Err(e))
        }
    }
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
/// 仅显式本地文件编辑可用；成功只报告落盘结果，不刷新所选网关。
/// 不把配置意图冒充运行态。
fn route_switch(
    ui: &mut Ui,
    scope: &mut LocalRouteScope,
    root: &ConfigIo,
    expected: RouteRevision,
    r: &RouteView,
    want: bool,
    act: &mut RoutesAction,
) {
    // 开关 = 显式本地文件的配置意图，不代表网关已生效。
    let mut on = want;
    if !route_switch_sized(ui, &mut on, 30.0, 17.0, true).changed() {
        return;
    }
    let path: Vec<&str> = match r.kind.as_str() {
        "auto" => vec!["adaptive_routing", "enabled"],
        "agent" => vec!["adaptive_routing", "agent_profiles", r.name.as_str(), "enabled"],
        "provider" => vec!["providers", r.name.as_str(), "enabled"],
        _ => return,
    };
    match scope.apply(root, expected, &[EditPath::set(&path)], |io| io.set_path(Target::Config, &path, &Value::Bool(on))) {
        Ok(()) => {
            *act = RoutesAction::Note(Ok(i18n::tf("已{}{}路由 {}", &[&if on { i18n::t("已启用") } else { i18n::t("已停用") }, &if r.kind == "provider" { i18n::t("渠道") } else { &r.kind }, &r.name])));
        }
        Err(e) => *act = RoutesAction::Note(Err(e)),
    }
}



// These controls are shared by the route page and its modal editors. The
// modal is a separate Context-owned area; derive its frame from the actual
// initiating scope and apply the same local graphite scope inside the body.
fn route_modal_frame(ui: &Ui) -> Frame {
    let mut frame = crate::dialogs::MODAL_FRAME();
    if ui.ctx().viewport_rect().height() < 700.0 {
        frame = frame.inner_margin(Margin::same(12));
    }
    if !graphite::is_graphite_ui(ui) { return frame; }
    let p = palette_for_ui(ui);
    frame.fill(p.card).stroke(egui::Stroke::new(1.0, p.border))
}

// Area's first layout otherwise uses egui's default area size, and its
// subsequent max rect is the previous measured content size. Seed a bounded
// viewport-sized area, then give each body a fresh max height on every frame.
fn route_modal(ui: &Ui, id: egui::Id, preferred: f32) -> egui::Modal {
    let viewport = ui.ctx().viewport_rect();
    let width = (viewport.width() - 56.0).max(1.0).min(preferred);
    egui::Modal::new(id)
        .area(egui::Modal::default_area(id)
            .default_size(egui::vec2(width + 38.0, (viewport.height() - 20.0).max(1.0))))
        .frame(route_modal_frame(ui))
}

fn route_modal_setup(ui: &mut Ui, preferred: f32) -> f32 {
    let viewport = ui.ctx().viewport_rect();
    let width = (viewport.width() - 56.0).max(1.0).min(preferred);
    ui.set_width(width);
    ui.set_max_height((viewport.height() - 56.0).max(24.0));
    if viewport.height() < 700.0 {
        ui.spacing_mut().item_spacing.y = 3.0;
    }
    ui.cursor().top()
}

// A long local path or error must not size the window or push its actions
// offscreen. The original complete text remains available on hover.
fn route_modal_path(ui: &mut Ui, path: &std::path::Path) {
    let full = path.display().to_string();
    ui.add(egui::Label::new(RichText::new(&full).small().monospace()).truncate())
        .on_hover_text(full);
}

fn route_modal_error(ui: &mut Ui, error: &str) {
    let p = palette_for_ui(ui);
    ui.add(egui::Label::new(RichText::new(error).size(11.5).color(p.red)).truncate())
        .on_hover_text(error);
}

// Measure the actual header after wrapping; reserve space for the fixed
// footer, rather than imposing a minimum body taller than a short screen.
fn route_modal_body_height(ui: &Ui, start_y: f32, preferred: f32) -> f32 {
    let viewport_height = ui.ctx().viewport_rect().height();
    let header = (ui.cursor().top() - start_y).max(0.0);
    // As in the existing short Provider modal, leave a conservative fixed
    // header/footer budget at small heights; the measured header can tighten
    // that cap further for long errors or translated text.
    let short_cap = if viewport_height < 700.0 {
        (viewport_height - 240.0).max(24.0)
    } else { viewport_height };
    (viewport_height - 56.0 - header - 60.0)
        .max(24.0).min(preferred.max(24.0)).min(short_cap)
}

fn route_switch_control(ui: &mut Ui, on: &mut bool) -> egui::Response {
    route_switch_sized(ui, on, 34.0, 20.0, true)
}

fn route_switch_sized(ui: &mut Ui, on: &mut bool, w: f32, h: f32, interactive: bool) -> egui::Response {
    if !graphite::is_graphite_ui(ui) { return switch_sized(ui, on, w, h, interactive); }
    // Preserve the legacy optimistic toggle, changed flag and exact hitbox.
    let p = palette_for_ui(ui);
    let (rect, mut resp) = ui.allocate_exact_size(egui::vec2(w,h),
        if interactive { egui::Sense::click() } else { egui::Sense::hover() });
    if interactive && resp.clicked() { *on = !*on; resp.mark_changed(); }
    let track = if *on { p.green } else { p.raised };
    ui.painter().rect_filled(rect, h*0.5, track);
    let pad = (h*0.16).max(2.0);
    let r = h*0.5-pad;
    let cx = if *on { rect.right()-pad-r } else { rect.left()+pad+r };
    let knob = if *on { p.on_accent } else { p.text_muted };
    ui.painter().circle_filled(egui::pos2(cx,rect.center().y),r,knob);
    resp
}

// Translate existing status classifier colors instead of changing their
// provider/key state mapping or wording.
fn route_status_ink(ui: &Ui, old: egui::Color32) -> egui::Color32 {
    let p = palette_for_ui(ui);
    match old {
        theme::GREEN => p.green,
        theme::AMBER => p.amber,
        theme::RED => p.red,
        theme::BLUE | theme::PRIMARY => p.blue,
        _ => p.text_muted,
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
                    ..Default::default()};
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
                for label in [i18n::t("刷新"),i18n::t("编辑本地路由配置"),"fixture-value"] {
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
    #[test]
    fn route_provider_actions_encode_identity_and_reject_stale_runtime() {
        for dark in [false,true] {
            for width in [1600.0,900.0] {
                for connected in [false,true] {
                    let ctx=crate::widgets::surface_paint_test_support::context(dark);
                    let snap=Snapshot{ok:true,providers:vec![crate::gateway::ProviderView{
                        name:"fixture/a?b#c".into(),keys:vec![crate::gateway::KeyView{
                            masked:"raw-secret-canary-do-not-render".into(),..Default::default()}],
                        ..Default::default()}],..Default::default()};
                    let render=|events| {
                        let mut action=RoutesAction::None;
                        let out=ctx.run_ui(egui::RawInput{
                            screen_rect:Some(Rect::from_min_size(Pos2::ZERO,Vec2::new(width,560.0))),
                            events,..Default::default()
                        },|ui| graphite::scope(ui,|ui| {
                            tab_providers(ui,&snap,None,connected,&mut action);
                        }));
                        (out,action)
                    };
                    render(Vec::new());
                    let (first,_)=render(Vec::new());
                    let pos=layout::text(&first.shapes,i18n::t("测试连通性")).center();
                    assert!(pos.x>0.0 && pos.x<width);
                    let pointer=|pressed|egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,
                        pressed,modifiers:egui::Modifiers::NONE};
                    render(vec![egui::Event::PointerMoved(pos),pointer(true)]);
                    let (_,action)=render(vec![pointer(false)]);
                    if connected {
                        assert!(matches!(action,RoutesAction::Post(path) if path=="/admin/providers/fixture%2Fa%3Fb%23c/test"));
                    } else { assert!(matches!(action,RoutesAction::None)); }
                }
            }
        }
    }
    #[test]
    fn routes_actual_scope_paints_all_tabs_and_keeps_compact_provider_cards_visible() {
        use crate::widgets::surface_paint_test_support as paint;
        for dark in [false,true] {
            for width in [1600.0,900.0] {
                let routes=vec![RouteView{name:"fixture-route".into(),kind:"provider".into(),
                    route_prefix:"/fixture".into(),chat_route:"/fixture/chat".into(),models_route:"/fixture/models".into(),
                    enabled:true,reported_enabled:Some(true),..Default::default()}];
                let groups=vec![RouteGroupView{name:"fixture-group".into(),route_prefix:"/group-fixture".into(),
                    providers:vec![crate::gateway::GroupProvView{name:"gp".into(),configured:true,enabled:true,
                        health:"degraded".into(),available_keys:1,total_keys:2,..Default::default()}],
                    ..Default::default()}];
                let snap=Snapshot{providers:vec![crate::gateway::ProviderView{name:"fixture-provider".into(),
                    computed_status:"unhealthy".into(),type_name:"fixture-type".into(),
                    last_error:Some("fixture-provider-error".into()),available_keys:3,total_keys:7,
                    ..Default::default()}],..Default::default()};
                let hot=vec![("fixture-hot-key".into(),"fixture-hot-value".into())];
                for tab in 0..4 {
                    let ctx=paint::context(dark);
                    let p=graphite::palette(&ctx);
                    let mut rui=RoutesUi{tab,search:String::new(),open:Default::default(),
                        io:ConfigIo::new(std::env::temp_dir().join("fag-route-layout-inert")),..Default::default()};
                    rui.open.insert("fixture-group".into());
                    let mut render=||ctx.run_ui(egui::RawInput{
                        screen_rect:Some(Rect::from_min_size(Pos2::ZERO,Vec2::new(width,1200.0))),..Default::default()
                    },|ui| {
                        let before=graphite::is_graphite_ui(ui);
                        assert!(matches!(show(ui,&snap,Some(&routes),Some(&groups),Some(&hot),None,&mut rui),RoutesAction::None));
                        assert_eq!(graphite::is_graphite_ui(ui),before);
                    });
                    let _=render();
                    let output=render();
                    paint::assert_fill(&output.shapes,p.bg);
                    paint::assert_fill(&output.shapes,p.card);
                    if tab!=2 { paint::assert_ink(&output.shapes,i18n::t("刷新"),p.on_accent); }
                    match tab {
                        0 => {
                            paint::assert_ink(&output.shapes,"/fixture/chat",p.text);
                            paint::assert_ink(&output.shapes,"provider",p.text_muted);
                        }
                        1 => {
                            paint::assert_ink(&output.shapes,"/group-fixture",p.text_muted);
                            paint::assert_ink(&output.shapes,i18n::t("降级"),p.amber);
                        }
                        2 => {
                            paint::assert_ink(&output.shapes,"fixture-provider-error",p.red);
                            paint::assert_ink(&output.shapes,"fixture-type",p.text_muted);
                            paint::assert_ink(&output.shapes,i18n::t("异常"),p.red);
                        }
                        _ => {
                            paint::assert_ink(&output.shapes,"fixture-hot-key",p.text_muted);
                            paint::assert_ink(&output.shapes,"fixture-hot-value",p.text);
                            paint::assert_ink(&output.shapes,i18n::t("立即重载"),p.on_accent);
                        }
                    }
                }
            }
            // Real provider summary must reflow instead of forcing four
            // 120-point cards into a 500-point viewport.
            let ctx=paint::context(dark);
            let viewport=Rect::from_min_size(Pos2::ZERO,Vec2::new(500.0,1200.0));
            let frame=ctx.run_ui(egui::RawInput{screen_rect:Some(viewport),..Default::default()},|ui|
                graphite::scope(ui,|ui| {
                    let mut act=RoutesAction::None;
                    let snap=Snapshot::default();
                    let before=ui.spacing().item_spacing.x;
                    tab_providers(ui,&snap,None,false,&mut act);
                    assert_eq!(ui.spacing().item_spacing.x,before);
                    assert!(matches!(act,RoutesAction::None));
                }));
            let cards=[i18n::t("供应商"),i18n::t("健康"),i18n::t("密钥可用"),i18n::t("熔断")]
                .map(|name|layout::card(&frame.shapes,name,dark));
            for (i,card) in cards.iter().enumerate() {
                assert!(viewport.expand(1.0).contains_rect(*card));
                for earlier in &cards[..i] { assert!(!earlier.shrink(0.5).intersects(card.shrink(0.5))); }
            }
            assert!(cards[3].top()>cards[0].bottom()-1.0);
        }
    }

    #[test]
    fn route_editor_modal_uses_scoped_surface_and_retains_draft_without_writes() {
        use crate::widgets::surface_paint_test_support as paint;
        for dark in [false,true] {
            for editor in 0..3 {
                let ctx=paint::context(dark);
                let p=graphite::palette(&ctx);
                let temp=local_scope::tests::Temp::new();
                temp.put(local_scope::tests::CONFIG);
                let io=temp.io();
                let cfg=RouteCfg{strategy:"scored".into(),fail_threshold:3,cooldown_seconds:600,
                    error:Some("fixture-config-error".into()),..Default::default()};
                let mut rui=RoutesUi{tab:0,io:io.clone(),..Default::default()};
                rui.enter_local_editor().unwrap();
                let revision=rui.local.as_ref().unwrap().revision;
                if editor==0 { rui.cfg=Some(CfgDraft::new(cfg,&io)); rui.cfg_stamp=Some(revision); }
                else {
                    let mut m=GroupMgr{groups:Vec::new(),agents:Vec::new(),edit:None,confirm:None,
                        error:Some("fixture-group-error".into()),note:None};
                    if editor==2 {
                        let mut e=GroupEdit::new(GroupKind::Routing);
                        e.name="fixture-edit".into();
                        e.error=Some("fixture-edit-error".into());
                        m.edit=Some(Box::new(e));
                        rui.group_stamp=Some(revision);
                    }
                    rui.gm=Some(m);
                }
                let snap=Snapshot::default();
                // Modal::default_area retains Area's fade-in. The first pass
                // sizes the modal; the next paints with multiplied opacity.
                // Advance the real egui input clock (not wall-clock sleeps) so
                // the exact card-fill oracle examines settled modal paint.
                let mut render=|time: f64|ctx.run_ui(egui::RawInput{
                    screen_rect:Some(Rect::from_min_size(Pos2::ZERO,Vec2::new(1600.0,1500.0))),
                    time:Some(time),..Default::default()
                },|ui| {
                    let before=graphite::is_graphite_ui(ui);
                    assert!(matches!(show(ui,&snap,None,None,None,None,&mut rui),RoutesAction::None));
                    assert_eq!(graphite::is_graphite_ui(ui),before);
                });
                let _=render(0.0);
                let _=render(0.05);
                let _=render(1.0);
                let frame=render(2.0);
                let error=match editor {0=>"fixture-config-error",1=>"fixture-group-error",_=>"fixture-edit-error"};
                paint::assert_ink(&frame.shapes,error,p.red);
                let modal=layout::card(&frame.shapes,error,dark);
                assert!(modal.width()>400.0 && modal.height()>60.0);
                if editor==0 {
                    assert_eq!(rui.cfg.as_ref().unwrap().cur.strategy,"scored");
                } else if editor==2 {
                    assert_eq!(rui.gm.as_ref().unwrap().edit.as_ref().unwrap().name,"fixture-edit");
                } else { assert!(rui.gm.is_some()); }
            }
        }
    }

    #[test]
    fn short_route_editor_modals_keep_actions_reachable_without_real_writes() {
        use crate::widgets::surface_paint_test_support as paint;
        for dark in [false,true] {
            let temp=local_scope::tests::Temp::new();
            // Dense local-only configuration and discovery snapshot. A longer
            // canonical path exercises the same real path label as production.
            let base=temp.io();
            let dir=base.dir().join("layout-only-abcdefghijklmnopqrstuvwx")
                .join("long-local-route-abcdefghijklmnopqrstuvwx");
            std::fs::create_dir_all(&dir).unwrap();
            let io=ConfigIo::new(dir);
            let mut config=String::from("providers:\n");
            for i in 0..24 {
                config.push_str(&format!("  fixture-provider-{i:02}:\n    enabled: true\n"));
            }
            config.push_str("adaptive_routing:\n  enabled: false\n  routing_groups:\n    group:\n      enabled: true\n");
            std::fs::write(io.config_path(),&config).unwrap();
            let models=(0..20).map(|i|format!("fixture-model-{i:02}")).collect::<Vec<_>>();
            let state=serde_json::to_vec(&serde_json::json!({"provider_gates":{"fixture-provider-00":models}})).unwrap();
            std::fs::write(io.dir().join("state.json"),&state).unwrap();
            let ctx=paint::context(dark);
            let snap=Snapshot::default();
            let mut rui=RoutesUi{io:io.clone(),..Default::default()};
            let mut time=0.0;
            let mut render=|rui:&mut RoutesUi,events:Vec<egui::Event>| {
                time+=0.5;
                ctx.run_ui(egui::RawInput{
                    screen_rect:Some(Rect::from_min_size(Pos2::ZERO,Vec2::new(900.0,560.0))),
                    time:Some(time),events,..Default::default()
                },|ui| {
                    assert!(matches!(show(ui,&snap,None,None,None,None,rui),RoutesAction::None));
                })
            };
            fn settle(render:&mut impl FnMut(&mut RoutesUi,Vec<egui::Event>)->egui::FullOutput,
                      rui:&mut RoutesUi)->egui::FullOutput {
                for _ in 0..3 { render(rui,Vec::new()); }
                render(rui,Vec::new())
            }
            fn click(render:&mut impl FnMut(&mut RoutesUi,Vec<egui::Event>)->egui::FullOutput,
                     rui:&mut RoutesUi,pos:Pos2)->egui::FullOutput {
                let button=|pressed|egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,
                    pressed,modifiers:egui::Modifiers::NONE};
                render(rui,vec![egui::Event::PointerMoved(pos)]);
                render(rui,vec![button(true)]);
                render(rui,vec![button(false)]);
                settle(render,rui)
            }
            fn scroll(render:&mut impl FnMut(&mut RoutesUi,Vec<egui::Event>)->egui::FullOutput,
                      rui:&mut RoutesUi,pos:Pos2)->egui::FullOutput {
                let wheel=|phase,delta|egui::Event::MouseWheel{unit:egui::MouseWheelUnit::Point,
                    delta,phase,modifiers:egui::Modifiers::NONE};
                render(rui,vec![egui::Event::PointerMoved(pos),
                    wheel(egui::TouchPhase::Start,Vec2::ZERO),
                    wheel(egui::TouchPhase::Move,Vec2::new(0.0,-2000.0))]);
                render(rui,vec![wheel(egui::TouchPhase::End,Vec2::ZERO)]);
                settle(render,rui)
            }
            fn action(frame:&egui::FullOutput,label:&'static str)->Rect {
                let r=layout::text(&frame.shapes,i18n::t(label));
                assert!(r.left()>=0.0 && r.right()<=900.0 && r.top()>=0.0 && r.bottom()<=560.0,
                    "modal action not fully on screen: {label} {r:?}");
                r
            }
            let frame=settle(&mut render,&mut rui);
            let frame=click(&mut render,&mut rui,action(&frame,"编辑本地路由配置").center());
            assert!(rui.local_editor_active());
            let frame=click(&mut render,&mut rui,action(&frame,"配置").center());
            assert!(rui.cfg.is_some());
            eprintln!("short route modal: dark={dark}, config initial");
            let saved=action(&frame,"保存");
            action(&frame,"取消");
            let pos=action(&frame,"路由策略").center();
            let frame=scroll(&mut render,&mut rui,pos);
            eprintln!("short route modal: dark={dark}, config scrolled");
            action(&frame,"添加");
            let now=action(&frame,"保存");
            assert!((saved.center().y-now.center().y).abs()<3.0,"configuration footer scrolled");
            let frame=click(&mut render,&mut rui,action(&frame,"取消").center());
            assert!(rui.cfg.is_none());
            let frame=click(&mut render,&mut rui,action(&frame,"分组管理").center());
            assert!(rui.gm.is_some());
            action(&frame,"关闭");
            let frame=click(&mut render,&mut rui,action(&frame,"＋ 新增路由组").center());
            assert!(rui.gm.as_ref().unwrap().edit.is_some());
            eprintln!("short route modal: dark={dark}, group initial");
            let saved=action(&frame,"保存");
            action(&frame,"取消");
            let name=action(&frame,"组名");
            let members=action(&frame,"渠道成员");
            assert!((0.0..=84.0).contains(&(members.top()-name.bottom())),
                "group member label is not top-aligned with the first wrapped row: name={name:?}, members={members:?}");
            let pos=name.center();
            let frame=scroll(&mut render,&mut rui,pos);
            eprintln!("short route modal: dark={dark}, group scrolled");
            action(&frame,"模型规则");
            let now=action(&frame,"保存");
            assert!((saved.center().y-now.center().y).abs()<3.0,"group footer scrolled");
            let frame=click(&mut render,&mut rui,action(&frame,"取消").center());
            assert!(rui.gm.as_ref().unwrap().edit.is_none());
            click(&mut render,&mut rui,action(&frame,"关闭").center());
            assert!(rui.gm.is_none());
            assert_eq!(std::fs::read(io.config_path()).unwrap(),config.as_bytes());
            assert_eq!(std::fs::read(io.dir().join("state.json")).unwrap(),state);
        }
    }

    #[test]
    fn runtime_route_and_group_rows_do_not_read_or_write_local_config() {
        let temp=local_scope::tests::Temp::new();
        temp.put(local_scope::tests::CONFIG);
        let io=temp.io();
        let before=std::fs::read(io.config_path()).unwrap();
        let snap=Snapshot::default();
        let routes=vec![
            RouteView{name:"selected-remote".into(),kind:"provider".into(),
                route_prefix:"/selected-remote".into(),enabled:false,reported_enabled:Some(false),..Default::default()},
            RouteView{name:"selected-enabled".into(),kind:"provider".into(),
                route_prefix:"/selected-enabled".into(),enabled:true,reported_enabled:Some(true),..Default::default()},
            RouteView{name:"selected-unknown".into(),kind:"provider".into(),
                route_prefix:"/selected-unknown".into(),enabled:true,reported_enabled:None,..Default::default()},
        ];
        let groups=vec![RouteGroupView{name:"selected-remote-group".into(),
            route_prefix:"/selected-remote-group".into(),..Default::default()}];
        let mut rui=RoutesUi{io:io.clone(),..Default::default()};
        let ctx=egui::Context::default();
        crate::theme::apply_light(&ctx);
        fn contains(shapes:&[egui::epaint::ClippedShape], wanted:&str)->bool {
            fn has(s:&egui::Shape,wanted:&str)->bool {
                match s {
                    egui::Shape::Text(t)=>t.galley.text()==wanted,
                    egui::Shape::Vec(v)=>v.iter().any(|s|has(s,wanted)),
                    _=>false,
                }
            }
            shapes.iter().any(|s|has(&s.shape,wanted))
        }
        let render=|rui:&mut RoutesUi, rows:Option<&Vec<RouteView>>, group_rows:Option<&Vec<RouteGroupView>>| {
            let mut action=RoutesAction::None;
            let output=ctx.run_ui(egui::RawInput{
                screen_rect:Some(Rect::from_min_size(Pos2::ZERO,Vec2::new(1600.0,1100.0))),
                ..Default::default()},|ui| {
                action=show(ui,&snap,rows,group_rows,None,None,rui);
            });
            (output,action)
        };
        let (runtime,act)=render(&mut rui,Some(&routes),Some(&groups));
        assert!(matches!(act,RoutesAction::None));
        assert!(contains(&runtime.shapes,"selected-remote"));
        assert!(contains(&runtime.shapes,i18n::t("运行态停用")));
        assert!(contains(&runtime.shapes,i18n::t("运行态启用")));
        assert!(contains(&runtime.shapes,i18n::t("运行态启停未知")));
        assert!(!contains(&runtime.shapes,"local"));
        let (unavailable,act)=render(&mut rui,None,None);
        assert!(matches!(act,RoutesAction::None));
        assert!(!contains(&unavailable.shapes,"local"));
        assert!(contains(&unavailable.shapes,i18n::t("尚未取得所选网关运行态数据")));

        rui.tab=1; rui.open.insert("selected-remote-group".into());
        let (remote_group,act)=render(&mut rui,Some(&routes),Some(&groups));
        assert!(matches!(act,RoutesAction::None));
        assert!(contains(&remote_group.shapes,i18n::t("组启停状态未知（运行态接口未提供；本地配置独立编辑）")));
        assert!(!contains(&remote_group.shapes,"group"));
        assert!(rui.local.is_none());
        assert_eq!(std::fs::read(io.config_path()).unwrap(),before);

        rui.enter_local_editor().unwrap();
        rui.tab=0;
        let (local,act)=render(&mut rui,Some(&routes),Some(&groups));
        assert!(matches!(act,RoutesAction::None));
        assert!(contains(&local.shapes,"local"));
        assert!(!contains(&local.shapes,"selected-remote"));
        assert!(contains(&local.shapes,&rui.local.as_ref().unwrap().io.config_path().display().to_string()));
        rui.cfg=Some(CfgDraft::new(RouteCfg::load(&io),&io));
        rui.cfg_stamp=Some(rui.local.as_ref().unwrap().revision);
        temp.put(&(local_scope::tests::CONFIG.to_owned()+"# external change\n"));
        rui.local.as_mut().unwrap().expire_poll_for_test();
        let (_,act)=render(&mut rui,Some(&routes),Some(&groups));
        assert!(matches!(act,RoutesAction::Note(Err(_))));
        assert!(rui.local.is_none() && rui.cfg.is_none() && rui.cfg_stamp.is_none());
        assert_eq!(std::fs::read(io.config_path()).unwrap(),(local_scope::tests::CONFIG.to_owned()+"# external change\n").into_bytes());
    }

    #[test]
    fn local_route_empty_states_do_not_claim_runtime_and_tab_switch_uses_current_rows() {
        let temp=local_scope::tests::Temp::new();
        temp.put(local_scope::tests::CONFIG);
        let io=temp.io();
        let before=std::fs::read(io.config_path()).unwrap();
        let mut rui=RoutesUi {io,..Default::default()};
        rui.enter_local_editor().unwrap();
        let snap=Snapshot::default();
        let ctx=egui::Context::default();
        crate::theme::apply_light(&ctx);
        let input=|events| egui::RawInput {
            screen_rect:Some(Rect::from_min_size(Pos2::ZERO,Vec2::new(1600.0,1000.0))),
            events,..Default::default()
        };
        let first=ctx.run_ui(input(Vec::new()),|ui| {
            assert!(matches!(show(ui,&snap,None,None,None,None,&mut rui),RoutesAction::None));
        });
        let group_tab=layout::text(&first.shapes,i18n::t("路由组")).center();
        let pointer=|pressed| egui::Event::PointerButton {
            pos:group_tab,button:egui::PointerButton::Primary,pressed,modifiers:egui::Modifiers::NONE
        };
        let _=ctx.run_ui(input(vec![egui::Event::PointerMoved(group_tab),pointer(true)]),|ui| {
            let _=show(ui,&snap,None,None,None,None,&mut rui);
        });
        let switched=ctx.run_ui(input(vec![pointer(false)]),|ui| {
            let _=show(ui,&snap,None,None,None,None,&mut rui);
        });
        assert_eq!(rui.tab,1);
        layout::text(&switched.shapes,"group");
        let empty_routes=Vec::<RouteView>::new();
        let empty_groups=Vec::<RouteGroupView>::new();
        let output=ctx.run_ui(input(Vec::new()),|ui| {
            let mut act=RoutesAction::None;
            tab_routes(ui,Some(&empty_routes),&mut rui,&mut act);
            tab_groups(ui,Some(&empty_groups),&mut rui,&mut act);
            assert!(matches!(act,RoutesAction::None));
        });
        layout::text(&output.shapes,i18n::t("本地配置暂无路由"));
        layout::text(&output.shapes,i18n::t("本地配置暂无路由组。可在分组管理中新建。"));
        assert_eq!(std::fs::read(rui.io.config_path()).unwrap(),before);
    }

    #[test]
    fn leaving_explicit_route_editor_clears_all_file_drafts() {
        let temp=local_scope::tests::Temp::new();
        temp.put(local_scope::tests::CONFIG);
        let io=temp.io();
        let mut rui=RoutesUi{io:io.clone(),..Default::default()};
        rui.enter_local_editor().unwrap();
        let stamp=rui.local.as_ref().unwrap().revision;
        rui.cfg=Some(CfgDraft::new(RouteCfg::load(&io),&io));
        rui.cfg_stamp=Some(stamp);
        let mut groups=GroupMgr::load(&io);
        groups.edit=Some(Box::new(GroupEdit::new(GroupKind::Routing)));
        rui.gm=Some(groups);
        rui.group_stamp=Some(stamp);
        rui.leave_local_editor();
        assert!(rui.local.is_none() && rui.cfg.is_none() && rui.gm.is_none()
            && rui.cfg_stamp.is_none() && rui.group_stamp.is_none());
    }

    #[test]
    fn local_fallback_editor_preserves_order_and_rejects_stale_draft() {
        let temp=local_scope::tests::Temp::new();
        temp.put("fallback:\n  - old-model\n");
        let io=temp.io();
        let mut scope=LocalRouteScope::enter(&io).unwrap();
        let mut stamp=Some(scope.revision);
        let mut slot=None;
        let mut draft=CfgDraft::new(RouteCfg::load(&io),&io);
        assert_eq!(draft.cur.fallback, vec!["old-model".to_string()]);
        draft.cur.fallback=vec!["first/model".into(),"backup:model".into()];
        assert!(matches!(save_cfg_draft(&mut scope,&io,&mut stamp,&mut slot,draft),RoutesAction::Note(Ok(_))));
        assert_eq!(RouteCfg::load(&io).fallback,vec!["first/model".to_string(),"backup:model".to_string()]);
        assert!(slot.is_none() && stamp.is_none());

        let mut stamp=Some(scope.revision);
        let mut draft=CfgDraft::new(RouteCfg::load(&io),&io);
        draft.cur.fallback=vec!["must-not-write".into()];
        temp.put("fallback:\n  - external-edit\n");
        let before=std::fs::read(io.config_path()).unwrap();
        assert!(matches!(save_cfg_draft(&mut scope,&io,&mut stamp,&mut slot,draft),RoutesAction::Note(Err(_))));
        assert_eq!(std::fs::read(io.config_path()).unwrap(),before);
        assert!(slot.is_none() && stamp.is_none());
    }

    #[test]
    fn route_cfg_before_write_error_preserves_draft_but_revision_conflict_discards() {
        let temp=local_scope::tests::Temp::new();
        temp.put("routing: {}\n");
        let io=temp.io();
        let mut scope=LocalRouteScope::enter(&io).unwrap();
        let mut stamp=Some(scope.revision);
        let mut draft=CfgDraft::new(RouteCfg::load(&io),&io);
        draft.cur.strategy="scored".into();
        let mut slot=None;
        assert!(matches!(save_cfg_draft(&mut scope,&io,&mut stamp,&mut slot,draft),RoutesAction::Note(Err(_))));
        assert!(stamp==Some(scope.revision));
        assert_eq!(slot.as_ref().unwrap().cur.strategy,"scored");
        assert!(slot.as_ref().unwrap().error.is_some());
        assert_eq!(std::fs::read_to_string(io.config_path()).unwrap(),"routing: {}\n");
        temp.put("routing: {}\n# external change\n");
        let draft=slot.take().unwrap();
        assert!(matches!(save_cfg_draft(&mut scope,&io,&mut stamp,&mut slot,draft),RoutesAction::Note(Err(_))));
        assert!(slot.is_none() && stamp.is_none());
        assert!(scope.validate(&io).is_err());
    }

}

// Synthetic native screenshot entry; not compiled in product builds.
// This explicitly constructs the same production local-editor state without
// ConfigIo::default(), so even temporary discovery cannot inspect user paths.
#[cfg(all(windows, feature = "fixture-frame-export"))]
pub(crate) fn fixture_state(tab: usize, io: ConfigIo) -> RoutesUi {
    RoutesUi { tab, io, runtime_connected: true, search: String::new(), open: Default::default(),
        cfg: None, gm: None, local: None, cfg_stamp: None, group_stamp: None }
}

#[cfg(all(windows, feature = "fixture-frame-export"))]
pub(crate) fn fixture_route_editor(ui: &mut Ui, snap: &Snapshot, dir: &std::path::Path,
    group: bool) -> bool
{
    let mut rui = fixture_state(0, ConfigIo::new(dir));
    if rui.enter_local_editor().is_err() { return false; }
    let Some(scope) = rui.local.as_ref() else { return false; };
    let revision = scope.revision;
    if group {
        let mut manager = GroupMgr::load(&scope.io);
        let Some(row) = manager.groups.iter().find(|g| g.name == "fixture-group") else { return false; };
        manager.edit = Some(Box::new(GroupEdit::of_group(row)));
        rui.gm = Some(manager);
        rui.group_stamp = Some(revision);
    } else {
        let cfg = RouteCfg::load(&scope.io);
        if cfg.error.is_some() { return false; }
        rui.cfg = Some(CfgDraft::new(cfg, &scope.io));
        rui.cfg_stamp = Some(revision);
    }
    let action = show(ui, snap, None, None, None, None, &mut rui);
    matches!(action, RoutesAction::None) && rui.local_editor_active() &&
        if group { rui.gm.as_ref().is_some_and(|m| m.edit.is_some()) } else { rui.cfg.is_some() }
}
