//! 路由页的 dlg_groups。


use crate::kernel::i18n;
use crate::config_io::ConfigIo;
use crate::gateway::Snapshot;
use egui::{
    Align, Id, Layout, Modal, RichText,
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
fn group_row(ui: &mut Ui, kind: GroupKind, row: GroupRow, m: &mut GroupMgr, io: &ConfigIo) {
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
        match toggle_group(io, kind, &name, next) {
            Ok(()) => {
                m.reload(io);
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
    io: &ConfigIo,
    snap: &Snapshot,
) -> Option<RoutesAction> {
    let mut close = false;
    let names: Vec<String> = chip_names(io, snap);
    let gnames: Vec<String> = m.groups.iter().map(|g| g.name.clone()).collect();
    let r_rows = rows_of(&m, GroupKind::Routing);
    let a_rows = rows_of(&m, GroupKind::Agent);

    let resp = Modal::new(Id::new("dlg_groups_list"))
        .frame(route_modal_frame(ui))
        .show(ui.ctx(), |ui| graphite::scope(ui, |ui| {
            let palette = palette_for_ui(ui);
            ui.set_width(680.0);
            ui.label(RichText::new(i18n::t("分组管理")).heading().strong());
            ui.add_space(4.0);
            ui.label(
                RichText::new(
                    i18n::t("一次只管一个组：行内开关点一下就写进 config.yaml 生效；「编辑」改这个组的全部配置。"),
                )
                .small()
                .color(palette.text_muted),
            );
            ui.add_space(10.0);
            if let Some(e) = &m.error {
                ui.label(RichText::new(e).size(11.5).color(palette.red));
                ui.add_space(6.0);
            }

            let max_h = (ui.ctx().content_rect().height() - 200.0).max(240.0);
            egui::ScrollArea::vertical()
                .id_salt("grp_list")
                .max_height(max_h)
                .auto_shrink([false, false])
                .show(ui, |ui| {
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
                        group_row(ui, GroupKind::Routing, r.clone(), &mut m, io);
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
                        group_row(ui, GroupKind::Agent, r.clone(), &mut m, io);
                    }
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

    // 单组编辑弹窗叠在列表之上
    let pending = m.edit.take();
    if let Some(e) = pending {
        if let Some(label) = dlg_group_edit(ui, &mut m.edit, *e, io, &names, &gnames) {
            // 保存成功：列表按磁盘真值重画，状态栏给一条回执
            m.reload(io);
            m.error = None;
            m.say(label);
        }
    }

    let pend_del = m.confirm.take();
    if let Some((kind, name)) = pend_del {
        if dlg_confirm_del(ui, kind, &name, io, &mut m) {
            m.reload(io);
        } else {
            m.confirm = Some((kind, name));
        }
    }

    if close {
        return m.note.take().map(|msg| RoutesAction::Note(Ok(msg)));
    }
    *slot = Some(m);
    None
}

/// 单个组的完整编辑表单。保存只写这一个组。
fn dlg_group_edit(
    ui: &mut Ui,
    slot: &mut Option<Box<GroupEdit>>,
    mut e: GroupEdit,
    io: &ConfigIo,
    names: &[String],
    gnames: &[String],
) -> Option<String> {
    let mut saved = false;
    let mut cancelled = false;
    let title = i18n::tf("{}{}", &[&if e.orig.is_none() { i18n::t("新增") } else { i18n::t("编辑") }, &e.kind.label()]);
    let resp = Modal::new(Id::new("dlg_group_edit"))
        .frame(route_modal_frame(ui))
        .show(ui.ctx(), |ui| graphite::scope(ui, |ui| {
            let palette = palette_for_ui(ui);
            ui.set_width(560.0);
            ui.label(RichText::new(title).heading().strong());
            ui.add_space(4.0);
            ui.label(
                RichText::new(i18n::t("保存只写这一个组的配置，其它组与注释原样不动。"))
                    .small()
                    .color(palette.text_muted),
            );
            ui.add_space(12.0);
            if let Some(err) = &e.error {
                ui.label(RichText::new(err).size(11.5).color(palette.red));
                ui.add_space(8.0);
            }

            egui::Grid::new("grp_edit_grid")
                .num_columns(2)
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
                            ui.label(RichText::new(i18n::t("渠道成员")).size(11.5).color(palette.text_muted));
                            let mut ps = e.providers.clone();
                            ui.horizontal_wrapped(|ui| {
                                for n in names {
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
                            let universe = model_universe(io);
                            if !universe.is_empty() {
                                ui.label(
                                    RichText::new(i18n::tf("模型勾选（{} 个可放行）", &[&universe.len()]))
                                        .size(11.5)
                                        .color(palette.text_muted),
                                );
                                let mut toks = split_csv(&e.models_text);
                                egui::ScrollArea::vertical()
                                    .max_height(200.0)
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

                            ui.label(RichText::new(i18n::t("优先路由组")).size(11.5).color(palette.text_muted));
                            let mut gs = e.groups.clone();
                            ui.horizontal_wrapped(|ui| {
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
        let label = i18n::tf("已保存{} {}", &[&e.kind.label(), &e.name.trim()]);
        return match save_group(io, &e) {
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
    io: &ConfigIo,
    m: &mut GroupMgr,
) -> bool {
    let mut yes = false;
    let mut no = false;
    let resp = Modal::new(Id::new("dlg_group_del"))
        .frame(route_modal_frame(ui))
        .show(ui.ctx(), |ui| graphite::scope(ui, |ui| {
            ui.set_width(430.0);
            ui.label(RichText::new(i18n::t("删除分组")).heading().strong());
            ui.add_space(8.0);
            ui.label(
                RichText::new(i18n::tf("确定删除{}「{}」？\n会移除 config.yaml 里该组的整块配置，其它组不受影响。", &[&kind.label(), &name])),
            );
            ui.add_space(14.0);
            ui.horizontal(|ui| {
                if skin::primary_button(ui, i18n::t("删除")).clicked() {
                    yes = true;
                }
                if skin::outline_button(ui, i18n::t("取消")).clicked() {
                    no = true;
                }
            });
        }));
    if resp.should_close() {
        no = true;
    }
    if yes {
        match delete_group(io, kind, name) {
            Ok(()) => {
                m.error = None;
                m.say(i18n::tf("已删除{} {}", &[&kind.label(), &name]));
            }
            Err(e) => m.error = Some(e),
        }
    }
    yes || no
}
