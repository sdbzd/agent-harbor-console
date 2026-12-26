//! 路由页的 dlg_groups。


use crate::kernel::i18n;
use crate::config_io::ConfigIo;
use egui::{
    Align, Id, Layout, RichText,
    Ui,
};


use super::*;

// ── 弹窗：分组管理 ───────────────────────────────────────────────────

// ── 弹窗：分组列表 ──────────────────────────────────────────────────
//
// 纪律（用户 2026-11-05 裁定）：一次只改一个组。
//   · 行内「启停」开关 = 点一下直接落盘生效，不留第二道确认、不攒到保存
//   · 「编辑」= 弹出该单组的配置表单，保存只写这一个组
//   · 「删除」= 确认弹窗后删掉该组块
//   · 「＋ 新增」= 空白表单，保存即建块
// 列表本身不持有草稿：每次写入后 reload，显示的就是 config.yaml 真值。

/// 列表行渲染用的快照。先取成 owned 再画，避免「借 m 读」与「改 m 写」并存。
#[derive(Clone, Debug)]
struct GroupRow {
    name: String,
    on: bool,
    detail: String,
}

fn rows_of(m: &GroupMgr, kind: GroupKind) -> Vec<GroupRow> {
    match kind {
        GroupKind::Routing => m
            .groups
            .iter()
            .map(|g| {
                let mut detail = i18n::tf("{} 个渠道", &[&g.providers.len()]);
                if !g.models.is_empty() {
                    detail.push_str(&i18n::tf(" · {} 条模型规则", &[&g.models.len()]));
                }
                GroupRow {
                    name: g.name.clone(),
                    on: g.enabled,
                    detail,
                }
            })
            .collect(),
        GroupKind::Agent => m
            .agents
            .iter()
            .map(|a| {
                let mut detail = if a.auto_model.is_empty() {
                    i18n::t("未设自动模型").to_string()
                } else {
                    i18n::tf("自动模型 {}", &[&a.auto_model])
                };
                if !a.tasks.is_empty() {
                    detail.push_str(&i18n::tf(" · 任务 {}", &[&a.tasks.join("/")]));
                }
                if !a.groups.is_empty() {
                    detail.push_str(&i18n::tf(" · 优先组 {}", &[&a.groups.join("/")]));
                }
                GroupRow {
                    name: a.name.clone(),
                    on: a.enabled,
                    detail,
                }
            })
            .collect(),
    }
}

/// 一行 = 一个组：开关（立即落盘） + 组名 + 成员摘要 + 编辑 / 删除
fn group_row(ui: &mut Ui, kind: GroupKind, row: GroupRow, m: &mut GroupMgr,
    scope: &mut LocalRouteScope, root: &ConfigIo, expected: RouteRevision) {
    let palette = palette_for_ui(ui);
    let GroupRow { name, on, detail } = row;
    let mut flipped = None;
    ui.horizontal(|ui| {
        let mut buf = on;
        if route_switch_sized(ui, &mut buf, 30.0, 17.0, true).changed() {
            flipped = Some(buf);
        }
        ui.add_space(6.0);
        ui.label(RichText::new(&name).size(12.5).strong());
        if !on {
            ui.label(RichText::new(i18n::t("已停止")).size(10.5).color(palette.text_muted));
        }
        if !detail.is_empty() {
            ui.label(RichText::new(detail).size(10.5).color(palette.text_muted));
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            compact(ui, |ui| {
                if skin::outline_button(ui, i18n::t("删除")).clicked() {
                    m.confirm = Some((kind, name.clone()));
                }
                if skin::outline_button(ui, i18n::t("编辑")).clicked() {
                    m.edit = Some(edit_of(kind, &name, m));
                }
            });
        });
    });
    if let Some(next) = flipped {
        let mut keys=kind.path().to_vec(); keys.push(&name); keys.push("enabled");
        match scope.apply(root, expected, &[EditPath::set(&keys)], |io| toggle_group(io, kind, &name, next)) {
            Ok(()) => {
                m.reload(&scope.io);
                m.error = None;
                m.say(i18n::tf("已{}{} {}", &[&if next { i18n::t("已启用") } else { i18n::t("已停用") }, &kind.label(), &name]));
            }
            Err(e) => m.error = Some(e),
        }
    }
    ui.add_space(4.0);
    skin::divider(ui);
    ui.add_space(4.0);
}

fn edit_of(kind: GroupKind, name: &str, m: &GroupMgr) -> Box<GroupEdit> {
    let mut e = match kind {
        GroupKind::Routing => {
            let g = m
                .groups
                .iter()
                .find(|x| x.name == name)
                .cloned()
                .unwrap_or_default();
            GroupEdit::of_group(&g)
        }
        GroupKind::Agent => {
            let a = m
                .agents
                .iter()
                .find(|x| x.name == name)
                .cloned()
                .unwrap_or_default();
            GroupEdit::of_agent(&a)
        }
    };
    e.orig = Some(name.to_string());
    e.name = name.to_string();
    Box::new(e)
}

pub(super) fn dlg_groups(
    ui: &mut Ui,
    slot: &mut Option<GroupMgr>,
    mut m: GroupMgr,
    scope: &mut LocalRouteScope,
    root: &ConfigIo,
    draft_stamp: &mut Option<RouteRevision>,
) -> Option<RoutesAction> {
    let expected = scope.revision;
    if (m.edit.is_some() || m.confirm.is_some()) && *draft_stamp != Some(expected) {
        m.edit = None;
        m.confirm = None;
        *draft_stamp = None;
        m.error = Some(i18n::t("本地配置草稿版本已变化，请重新编辑。").into());
    }
    // While editing a group, keep the list draft in memory, but render
    // only the active modal. Two foreground Areas with independent
    // backdrops must not compete for sizing, focus or Escape.
    let nested_pending = m.edit.is_some() || m.confirm.is_some();
    let mut close = false;
    let names: Vec<String> = scope.views.provider_names.clone();
    let gnames: Vec<String> = m.groups.iter().map(|g| g.name.clone()).collect();
    let r_rows = rows_of(&m, GroupKind::Routing);
    let a_rows = rows_of(&m, GroupKind::Agent);

    if !nested_pending {
    let resp = route_modal(ui, Id::new("dlg_groups_list"), 680.0)
        .show(ui.ctx(), |ui| graphite::scope(ui, |ui| {
            let palette = palette_for_ui(ui);
            let start_y = route_modal_setup(ui, 680.0);
            ui.label(RichText::new(i18n::t("分组管理")).heading().strong());
            ui.add_space(4.0);
            route_modal_path(ui, &scope.io.config_path());
            ui.label(
                RichText::new(
                    i18n::t("一次只管一个组：开关只写本地 config.yaml，未确认网关生效。多字段保存失败可能部分落盘。"),
                )
                .small()
                .color(palette.text_muted),
            );
            ui.add_space(10.0);
            if let Some(e) = &m.error {
                route_modal_error(ui, e);
                ui.add_space(6.0);
            }

            let max_h = route_modal_body_height(ui, start_y, (ui.ctx().viewport_rect().height() - 200.0).max(240.0));
            egui::ScrollArea::vertical()
                .id_salt("grp_list")
                .max_height(max_h)
                .min_scrolled_height(max_h)
                .auto_shrink([false, true])
                .scroll_bar_visibility(egui::containers::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
                .show(ui, |ui| {
                  ui.add_enabled_ui(!nested_pending, |ui| {
                    ui.horizontal(|ui| {
                        skin::section_title(ui, i18n::t("路由组"), "routing_groups");
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if skin::primary_button(ui, i18n::t("＋ 新增路由组")).clicked() {
                                m.edit = Some(Box::new(GroupEdit::new(GroupKind::Routing)));
                            }
                        });
                    });
                    ui.add_space(6.0);
                    if r_rows.is_empty() {
                        ui.label(
                            RichText::new(i18n::t("还没有路由组。"))
                                .size(11.5)
                                .color(palette.text_muted),
                        );
                    }
                    for r in r_rows.iter() {
                        group_row(ui, GroupKind::Routing, r.clone(), &mut m, scope, root, expected);
                    }

                    ui.add_space(14.0);
                    skin::divider(ui);
                    ui.add_space(10.0);

                    ui.horizontal(|ui| {
                        skin::section_title(
                            ui,
                            i18n::t("Agent 分组"),
                            i18n::t("agent_profiles · coding_agent / hermes 等，可启停可改规则"),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if skin::primary_button(ui, i18n::t("＋ 新增 Agent 分组")).clicked() {
                                m.edit = Some(Box::new(GroupEdit::new(GroupKind::Agent)));
                            }
                        });
                    });
                    ui.add_space(6.0);
                    if a_rows.is_empty() {
                        ui.label(
                            RichText::new(i18n::t("还没有 Agent 分组。"))
                                .size(11.5)
                                .color(palette.text_muted),
                        );
                    }
                    for r in a_rows.iter() {
                        group_row(ui, GroupKind::Agent, r.clone(), &mut m, scope, root, expected);
                    }
                  });
                });

            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if skin::primary_button(ui, i18n::t("关闭")).clicked() {
                    close = true;
                }
            });
        }));
    if resp.should_close() {
        close = true;
    }
    }

    // A nested draft is bound to the revision of the list from which it
    // was opened. The list is not rendered while a nested draft is open.
    if !nested_pending && (m.edit.is_some() || m.confirm.is_some()) {
        *draft_stamp = Some(expected);
    }
    if (m.edit.is_some() || m.confirm.is_some()) && *draft_stamp != Some(scope.revision) {
        m.edit = None;
        m.confirm = None;
        *draft_stamp = None;
        m.error = Some(i18n::t("本地配置草稿版本已变化，请重新编辑。").into());
    }
    // Do not open a second Area in the list's originating click frame.
    // The stamped draft is rendered on the following frame, retaining the
    // exact same validation and write paths.
    if !nested_pending && !close && (m.edit.is_some() || m.confirm.is_some()) {
        ui.ctx().request_repaint();
        *slot = Some(m);
        return None;
    }
    let pending = m.edit.take();
    if let Some(e) = pending {
        if let Some(label) = dlg_group_edit(ui, &mut m.edit, *e, scope, root, expected, &names, &gnames) {
            // 保存成功：列表按磁盘真值重画，状态栏给一条回执
            m.reload(&scope.io);
            m.error = None;
            m.say(label);
        }
    }

    let pend_del = m.confirm.take();
    if let Some((kind, name)) = pend_del {
        if dlg_confirm_del(ui, kind, &name, scope, root, expected, &mut m) {
            m.reload(&scope.io);
        } else {
            m.confirm = Some((kind, name));
        }
    }

    if m.edit.is_none() && m.confirm.is_none() {
        if nested_pending { ui.ctx().request_repaint(); }
        *draft_stamp = None;
    }
    if close {
        *draft_stamp = None;
        return m.note.take().map(|msg| RoutesAction::Note(Ok(msg)));
    }
    *slot = Some(m);
    None
}

// egui Grid cells are always vertically centered, including the initial
// one-row allocation of horizontal_wrapped. For a tall wrapped cell this
// shifts its *start* down by half the previous row height before wrapping.
// Anchor the first chip row at the cell origin instead; the child min_rect
// still reports its natural wrapped height back to Grid.
fn group_wrapped_top(ui: &mut Ui, add_contents: impl FnOnce(&mut Ui)) {
    let available = ui.available_rect_before_wrap();
    let rect = egui::Rect::from_min_size(available.min,
        egui::vec2(available.width().max(1.0), ui.spacing().interact_size.y));
    ui.scope_builder(egui::UiBuilder::new().max_rect(rect)
        .layout(Layout::left_to_right(Align::Center).with_main_wrap(true)), add_contents);
}

/// 单个组的完整编辑表单。保存只写这一个组。
fn dlg_group_edit(
    ui: &mut Ui,
    slot: &mut Option<Box<GroupEdit>>,
    mut e: GroupEdit,
    scope: &mut LocalRouteScope,
    root: &ConfigIo,
    expected: RouteRevision,
    names: &[String],
    gnames: &[String],
) -> Option<String> {
    let mut saved = false;
    let mut cancelled = false;
    let title = i18n::tf("{}{}", &[&if e.orig.is_none() { i18n::t("新增") } else { i18n::t("编辑") }, &e.kind.label()]);
    let resp = route_modal(ui, Id::new("dlg_group_edit"), 560.0)
        .show(ui.ctx(), |ui| graphite::scope(ui, |ui| {
            let palette = palette_for_ui(ui);
            let start_y = route_modal_setup(ui, 560.0);
            ui.label(RichText::new(title).heading().strong());
            ui.add_space(4.0);
            route_modal_path(ui, &scope.io.config_path());
            ui.label(
                RichText::new(i18n::t("保存只编辑本地文件中的此组，失败时请核对文件。"))
                    .small()
                    .color(palette.text_muted),
            );
            ui.add_space(12.0);
            if let Some(err) = &e.error {
                route_modal_error(ui, err);
                ui.add_space(8.0);
            }

            let viewport = ui.ctx().viewport_rect();
            let max_h = route_modal_body_height(ui, start_y, 600.0);
            // Match route_modal_setup's explicit width rather than a
            // possibly stale/shrunken Area cursor from the previous pass.
            let body_w = (viewport.width() - 56.0).max(1.0).min(560.0);
            // Reserve the body before rendering it. Ui max size is only a
            // layout hint: a large Grid or a nested picker can still grow
            // its min_rect. An independent clipped child cannot move the
            // parent cursor, so neither content nor scrolling moves Save.
            let (body_rect, _) = ui.allocate_exact_size(
                egui::vec2(body_w, max_h), egui::Sense::hover());
            let mut body = ui.new_child(egui::UiBuilder::new()
                .id_salt("grp_edit_body")
                .max_rect(body_rect)
                .layout(Layout::top_down(Align::Min)));
            body.set_clip_rect(ui.clip_rect().intersect(body_rect));
            // Vertical is the normal scroll direction; an unusually long
            // provider/model name can scroll horizontally rather than
            // expanding the modal beyond its viewport.
            egui::ScrollArea::both()
                .id_salt("grp_edit_scroll")
                .max_height(max_h)
                .max_width(body_w)
                .min_scrolled_height(0.0)
                .min_scrolled_width(0.0)
                .auto_shrink([false, false])
                .scroll_bar_visibility(egui::containers::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
                .show(&mut body, |ui| {
            egui::Grid::new("grp_edit_grid")
                .num_columns(2)
                .max_col_width((body_w - 150.0).max(100.0))
                .spacing([14.0, 8.0])
                .show(ui, |ui| {
                    ui.label(RichText::new(i18n::t("组名")).size(11.5).color(palette.text_muted));
                    ui.add(
                        egui::TextEdit::singleline(&mut e.name)
                            .desired_width(240.0)
                            .hint_text(i18n::t("组名")),
                    );
                    ui.end_row();

                    ui.label(RichText::new(i18n::t("启用")).size(11.5).color(palette.text_muted));
                    route_switch_control(ui, &mut e.enabled);
                    ui.end_row();

                    match e.kind {
                        GroupKind::Routing => {
                            ui.vertical(|ui| {
                                ui.label(RichText::new(i18n::t("渠道成员")).size(11.5).color(palette.text_muted));
                            });
                            let mut ps = e.providers.clone();
                            group_wrapped_top(ui, |ui| {
                                let mut choices = names.to_vec();
                                choices.extend(e.providers.iter().cloned());
                                choices.sort(); choices.dedup();
                                for n in &choices {
                                    if surface::chip(ui, n, ps.contains(n)).clicked() {
                                        if ps.contains(n) {
                                            ps.retain(|x| x != n);
                                        } else {
                                            ps.push(n.clone());
                                        }
                                    }
                                }
                            });
                            e.providers = ps;
                            ui.end_row();

                            // 组级覆盖·付费档：三态（继承/允许/禁止），继承=config.yaml 无此键
                            ui.label(RichText::new(i18n::t("付费档")).size(11.5).color(palette.text_muted));
                            let mut ap_sel: i8 = match e.allow_paid {
                                Some(true) => 1,
                                Some(false) => 2,
                                None => 0,
                            };
                            ui.horizontal(|ui| {
                                ui.radio_value(&mut ap_sel, 0, i18n::t("继承全局"));
                                ui.radio_value(&mut ap_sel, 1, i18n::t("允许"));
                                ui.radio_value(&mut ap_sel, 2, i18n::t("禁止"));
                            });
                            e.allow_paid = match ap_sel {
                                1 => Some(true),
                                2 => Some(false),
                                _ => None,
                            };
                            ui.end_row();

                            // 组级覆盖·兜底深度：复选=启用自定义，取消=继承（删键）
                            ui.label(RichText::new(i18n::t("兜底深度")).size(11.5).color(palette.text_muted));
                            let mut cl_custom = e.candidate_limit.is_some();
                            ui.horizontal(|ui| {
                                if ui
                                    .checkbox(&mut cl_custom, i18n::t("自定义候选上限"))
                                    .changed()
                                {
                                    e.candidate_limit = if cl_custom { Some(20) } else { None };
                                }
                                if let Some(v) = &mut e.candidate_limit {
                                    ui.add(
                                        egui::DragValue::new(v)
                                            .range(1..=64)
                                            .suffix(i18n::t(" 个")),
                                    );
                                }
                            });
                            ui.end_row();

                            ui.label(RichText::new(i18n::t("模型规则")).size(11.5).color(palette.text_muted));
                            ui.add(
                                egui::TextEdit::singleline(&mut e.models_text)
                                    .desired_width(f32::INFINITY)
                                    .hint_text(i18n::t("逗号分隔，支持 前缀* / *后缀 / 精确 id / 渠道/*")),
                            );
                            ui.end_row();

                            // 勾选式：放行清单里的模型逐个可勾，勾/取消只增删精确 id，
                            // 通配规则仍用上面文本框手填 —— 两条输入写回同一个 models_text。
                            let state = scope.io.dir().join("state.json");
                            let universe = if local_scope::regular_file(&state) &&
                                std::fs::metadata(&state).is_ok_and(|m| m.len() <= 16 * 1024 * 1024) {
                                model_universe(&scope.io)
                            } else { Vec::new() };
                            if !universe.is_empty() {
                                ui.vertical(|ui| {
                                    ui.label(
                                        RichText::new(i18n::tf("模型勾选（{} 个可放行）", &[&universe.len()]))
                                            .size(11.5)
                                            .color(palette.text_muted),
                                    );
                                });
                                let mut toks = split_csv(&e.models_text);
                                egui::ScrollArea::vertical()
                                    .id_salt("grp_model_scroll")
                                    .max_height(if viewport.height() < 700.0 { 150.0 } else { 200.0 })
                                    .auto_shrink([false, false])
                                    .show(ui, |ui| {
                                        for mdl in &universe {
                                            let mut on = toks.iter().any(|t| t == mdl);
                                            if ui
                                                .checkbox(
                                                    &mut on,
                                                    RichText::new(mdl).size(11.0),
                                                )
                                                .changed()
                                            {
                                                toggle_model(&mut toks, mdl, on);
                                            }
                                        }
                                    });
                                e.models_text = toks.join(", ");
                                ui.end_row();
                            } else {
                                ui.label(
                                    RichText::new(i18n::t("（离线且无 state.json，只能手填通配）"))
                                        .small()
                                        .color(palette.text_muted),
                                );
                                ui.end_row();
                            }
                        }
                        GroupKind::Agent => {
                            ui.label(RichText::new(i18n::t("默认自动模型")).size(11.5).color(palette.text_muted));
                            ui.add(
                                egui::TextEdit::singleline(&mut e.auto_model)
                                    .desired_width(240.0)
                                    .hint_text(i18n::t("如 coding-auto，留空=不指定")),
                            );
                            ui.end_row();

                            ui.label(RichText::new(i18n::t("偏好任务")).size(11.5).color(palette.text_muted));
                            ui.add(
                                egui::TextEdit::singleline(&mut e.tasks_text)
                                    .desired_width(f32::INFINITY)
                                    .hint_text(i18n::t("逗号分隔，如 coding, reasoning, tools")),
                            );
                            ui.end_row();

                            ui.vertical(|ui| {
                                ui.label(RichText::new(i18n::t("优先路由组")).size(11.5).color(palette.text_muted));
                            });
                            let mut gs = e.groups.clone();
                            group_wrapped_top(ui, |ui| {
                                if gnames.is_empty() {
                                    ui.label(
                                        RichText::new(i18n::t("（还没有路由组可引用）"))
                                            .size(10.5)
                                            .color(palette.text_muted),
                                    );
                                }
                                for g in gnames {
                                    if surface::chip(ui, g, gs.contains(g)).clicked() {
                                        if gs.contains(g) {
                                            gs.retain(|x| x != g);
                                        } else {
                                            gs.push(g.clone());
                                        }
                                    }
                                }
                            });
                            e.groups = gs;
                            ui.end_row();
                        }
                    }
                });
                });
            drop(body);

            ui.add_space(14.0);
            ui.horizontal(|ui| {
                if skin::primary_button(ui, i18n::t("保存")).clicked() {
                    saved = true;
                }
                if skin::outline_button(ui, i18n::t("取消")).clicked() {
                    cancelled = true;
                }
            });
        }));
    if resp.should_close() {
        cancelled = true;
    }
    if cancelled {
        return None;
    }
    if saved {
        let name=e.name.trim();
        // Correctable validation must not enter the possibly-partial writer.
        if let Some(error)=local_scope::group_name_error(&e,&scope.views) {
            e.error=Some(error);
            *slot=Some(Box::new(e));
            return None;
        }
        let label = i18n::tf("已保存{} {}", &[&e.kind.label(), &name]);
        let edits=local_scope::group_paths(&e,&scope.views);
        return match scope.apply(root, expected, &edits, |io| save_group(io, &e)) {
            Ok(_) => Some(label),
            Err(msg) => {
                e.error = Some(msg);
                *slot = Some(Box::new(e));
                None
            }
        };
    }
    *slot = Some(Box::new(e));
    None
}

/// 删除确认：只删这一个组。返回 true 表示已处理完、需要重画列表。
fn dlg_confirm_del(
    ui: &mut Ui,
    kind: GroupKind,
    name: &str,
    scope: &mut LocalRouteScope,
    root: &ConfigIo,
    expected: RouteRevision,
    m: &mut GroupMgr,
) -> bool {
    let mut yes = false;
    let mut no = false;
    let resp = route_modal(ui, Id::new("dlg_group_del"), 430.0)
        .show(ui.ctx(), |ui| graphite::scope(ui, |ui| {
            let start_y = route_modal_setup(ui, 430.0);
            ui.label(RichText::new(i18n::t("删除分组")).heading().strong());
            ui.add_space(8.0);
            let max_h = route_modal_body_height(ui, start_y, ui.ctx().viewport_rect().height());
            egui::ScrollArea::vertical().id_salt("grp_delete_scroll")
                .max_height(max_h).min_scrolled_height(max_h).auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(i18n::tf("确定删除{}「{}」？\n会移除 config.yaml 里该组的整块配置，其它组不受影响。", &[&kind.label(), &name])),
                    );
                });
            ui.add_space(14.0);
            ui.horizontal(|ui| {
                // 删除不可逆：与删 Key 共用危险确认组件（首帧焦点取消、Esc 优先）
                let identity = format!("{:?}/{}", kind, name);
                let choice = crate::dialogs::danger_confirm_buttons(
                    ui, Id::new("dlg_group_del"), i18n::t("删除"), &identity);
                yes = choice.delete;
                no = choice.cancel;
            });
        }));
    if resp.should_close() {
        // Esc/遮罩关闭恒取消，优先于同帧任何删除激活；
        // 并清焦点初始化标记，同对象再开必须重新初始化到「取消」
        no = true;
        yes = false;
        crate::dialogs::danger_reset_focus(ui.ctx(), Id::new("dlg_group_del"));
    }
    // 取消总优先（不止 Esc）：同帧取消与删除同时触发也只取消
    if no {
        yes = false;
    }
    if yes {
        let mut keys=kind.path().to_vec(); keys.push(name);
        match scope.apply(root, expected, &[EditPath::remove(&keys)], |io| delete_group(io, kind, name)) {
            Ok(()) => {
                m.error = None;
                m.say(i18n::tf("已删除{} {}", &[&kind.label(), &name]));
            }
            Err(e) => m.error = Some(e),
        }
    }
    yes || no
}
