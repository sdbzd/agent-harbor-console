//! 路由页的 tab_groups。


use crate::kernel::i18n;
use crate::config_io::Target;
use crate::gateway::RouteGroupView;
use egui::{
    Align, Label, Layout, RichText, Sense,
    Ui,
};
use egui_extras::Column;
use serde_yaml::Value;


use super::*;

// ── 路由组 ───────────────────────────────────────────────────────────

pub(super) fn tab_groups(
    ui: &mut Ui,
    groups: Option<&Vec<RouteGroupView>>,
    rui: &mut RoutesUi,
    act: &mut RoutesAction,
) {
    // ConfigIo 只有一个 PathBuf，克隆一份当作局部只读句柄：
    // 直接 &rui.io 会和下面 rui.open 的可变借用打架（E0502）
    let io = rui.io.clone();
    let fb: Vec<RouteGroupView>;
    let list: &[RouteGroupView] = match groups {
        Some(v) => v.as_slice(),
        None => {
            fb = file_groups(&io);
            &fb
        }
    };
    if list.is_empty() {
        card(ui, |ui| {
            muted(ui, i18n::t("暂无路由组"));
        });
        return;
    }
    for g in list {
        let open = rui.open.contains(&g.name);
        card(ui, |ui| {
            ui.set_width(ui.available_width());
            let resp = ui.horizontal(|ui| {
                ui.label(
                    RichText::new(if open { "▾" } else { "▸" })
                        .size(12.0)
                        .color(TEXT_MUTED),
                );
                ui.label(RichText::new(&g.name).size(13.0).strong());
                ui.add_space(6.0);
                badge(ui, &g.route_prefix);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    muted(ui, &i18n::tf("{} 个供应商", &[&g.providers.len()]));
                });
            });
            if resp.response.interact(Sense::click()).clicked() {
                if open {
                    rui.open.remove(&g.name);
                } else {
                    rui.open.insert(g.name.clone());
                }
            }
            if !open {
                return;
            }
            ui.add_space(8.0);
            // 组启停放在展开区里：整行点了是「展开/收起」，开关混在行头会跟它抢点击。
            // 状态取 config.yaml（文件才是意图真值），和分组管理弹窗里那个开关同源同值。
            ui.horizontal(|ui| {
                let mut on = load_groups(&io)
                    .iter()
                    .find(|x| x.name == g.name)
                    .map(|x| x.enabled)
                    .unwrap_or(true);
                let flipped = switch_sized(ui, &mut on, 30.0, 17.0, true).changed();
                ui.add_space(6.0);
                ui.label(RichText::new(i18n::t("组启停")).size(11.5).color(TEXT_MUTED));
                ui.label(
                    RichText::new(if on { i18n::t("参与路由") } else { i18n::t("已停用") })
                        .size(11.5)
                        .color(if on { GREEN } else { GRAY }),
                );
                if flipped {
                    let path = [
                        "adaptive_routing",
                        "routing_groups",
                        g.name.as_str(),
                        "enabled",
                    ];
                    match io.set_path(Target::Config, &path, &Value::Bool(on)) {
                        Ok(()) => {
                            *act = RoutesAction::Note(Ok(i18n::tf("已{}路由组 {}", &[&if on { i18n::t("已启用") } else { i18n::t("已停用") }, &g.name])));
                        }
                        Err(e) => *act = RoutesAction::Note(Err(e)),
                    }
                }
            });
            ui.add_space(6.0);
            divider(ui);
            ui.add_space(8.0);
            data_table(
                ui,
                "routes_providers",
                &[Column::auto(), Column::auto(), Column::auto(), Column::auto(), Column::auto(), Column::remainder()],
                420.0,
            )
            .header(28.0, |mut h| {
                for t in [i18n::t("供应商"), i18n::t("状态"), i18n::t("健康"), i18n::t("密钥"), i18n::t("模型"), i18n::t("已配置")] {
                    h.col(|ui| {
                        ui.label(RichText::new(t).size(11.5).color(TEXT_MUTED));
                    });
                }
            })
            .body(|body| {
                body.rows(28.0, g.providers.len(), |mut row| {
                    let p = &g.providers[row.index()];
                    let (h, c) = match p.health.as_str() {
                        "healthy" => (i18n::t("健康"), GREEN),
                        "degraded" => (i18n::t("降级"), AMBER),
                        "exhausted" => (i18n::t("耗尽"), RED),
                        "unhealthy" => (i18n::t("不可用"), RED),
                        "disabled" => (i18n::t("已停用"), GRAY),
                        _ => (i18n::t("未知"), GRAY),
                    };
                    row.col(|ui| {
                        ui.add(Label::new(RichText::new(&p.name).size(12.5)).truncate());
                    });
                    row.col(|ui| {
                        if p.enabled {
                            status_text(ui, i18n::t("启用"), GREEN);
                        } else {
                            status_text(ui, i18n::t("停用"), GRAY)
                        }
                    });
                    row.col(|ui| status_text(ui, h, c));
                    row.col(|ui| {
                        ui.label(
                            RichText::new(format!("{}/{}", p.available_keys, p.total_keys))
                                .size(11.5)
                                .color(if p.available_keys > 0 {
                                    TEXT
                                } else {
                                    TEXT_MUTED
                                }),
                        );
                    });
                    row.col(|ui| muted(ui, &fmt_num(p.models_count)));
                    row.col(|ui| {
                        if p.configured {
                            muted(ui, "✓");
                        } else {
                            ui.label(RichText::new(i18n::t("未配置")).size(11.0).color(AMBER));
                        }
                    });
                });
            });
            if !g.agents.is_empty() {
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Agent").size(11.5).color(TEXT_MUTED));
                    ui.add_space(6.0);
                    for a in &g.agents {
                        badge(ui, a);
                        ui.add_space(4.0);
                    }
                });
            }
        });
        ui.add_space(8.0);
    }
}

