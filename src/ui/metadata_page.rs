//! 元数据：模型元数据 / 同步源 / 模型家族
//! 数据源：/admin/metadata/models、/admin/metadata/sync、/admin/models/families

use crate::kernel::i18n;
use crate::gateway::{FamilyView, MetaModelView, SyncView};
use crate::theme::*;
use crate::widgets::*;
use egui::{Align, Frame, Label, Layout, Margin, RichText, Ui};
use egui_extras::Column;

const META_HEADER_H: f32 = 30.0;
const META_ROW_H: f32 = 30.0;

#[derive(Default)]
pub struct MetaUi {
    pub tab: usize, // 0 元数据 1 同步 2 家族
    pub search: String,
    pub vision_only: bool,
    pub tools_only: bool,
    pub pricing_only: bool,
}

pub fn show(
    ui: &mut Ui,
    meta: Option<&Vec<MetaModelView>>,
    sync: Option<&Vec<SyncView>>,
    families: Option<&Vec<FamilyView>>,
    loading: bool,
    mui: &mut MetaUi,
) -> bool {
    let mut refresh = false;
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
                i18n::t("元数据"),
                i18n::t("模型能力、价格、上下文窗口与同步源"),
                |ui| {
                    if primary_button(ui, i18n::t("刷新")).clicked() {
                        refresh = true;
                    }
                    if loading {
                        ui.label(RichText::new(i18n::t("加载中…")).small().color(TEXT_MUTED));
                    }
                },
            );
            ui.add_space(10.0);
            mui.tab = segmented(ui, &[i18n::t("模型元数据"), i18n::t("同步源"), i18n::t("模型家族")], mui.tab);
            ui.add_space(10.0);
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .scroll_bar_visibility(
                    egui::containers::scroll_area::ScrollBarVisibility::AlwaysVisible,
                )
                .show(ui, |ui| match mui.tab {
                    0 => tab_models(ui, meta, mui),
                    1 => tab_sync(ui, sync),
                    _ => tab_families(ui, families),
                });
        });
    refresh
}

// Share the same measured, responsive stat layout as other pages; no fixed
// four-column width or unscoped change to the following toolbar's spacing.
fn metadata_model_summary(ui: &mut Ui, total: usize, with_ctx: usize, with_pricing: usize, with_vision: usize) {
    stat_grid(ui, &[
        (i18n::t("元数据模型"), fmt_num(total as u64), i18n::t("条").into(), TEXT),
        (i18n::t("有上下文窗口"), fmt_num(with_ctx as u64), i18n::t("条").into(), TEXT),
        (i18n::t("有价格"), fmt_num(with_pricing as u64), i18n::t("条").into(), TEXT),
        (i18n::t("支持视觉"), fmt_num(with_vision as u64), i18n::t("条").into(), TEXT),
    ]);
}

fn metadata_sync_summary(ui: &mut Ui, sources: usize, found: u64, updated: u64, errs: usize) {
    stat_grid(ui, &[
        (i18n::t("同步源"), sources.to_string(), i18n::t("个").into(), TEXT),
        (i18n::t("发现条目"), fmt_num(found), i18n::t("条").into(), TEXT),
        (i18n::t("更新条目"), fmt_num(updated), i18n::t("条").into(), TEXT),
        (i18n::t("异常"), errs.to_string(), i18n::t("个").into(), if errs > 0 { RED } else { TEXT_MUTED }),
    ]);
}

fn tab_models(ui: &mut Ui, meta: Option<&Vec<MetaModelView>>, mui: &mut MetaUi) {
    let all = meta.map(|v| v.as_slice()).unwrap_or(&[]);
    let q = mui.search.trim().to_lowercase();
    let list: Vec<&MetaModelView> = all
        .iter()
        .filter(|m| {
            q.is_empty()
                || m.model_id.to_lowercase().contains(&q)
                || m.display_name.to_lowercase().contains(&q)
                || m.provider.to_lowercase().contains(&q)
        })
        .filter(|m| !mui.vision_only || m.supports_vision)
        .filter(|m| !mui.tools_only || m.supports_tools)
        .filter(|m| !mui.pricing_only || m.pricing_prompt.is_some())
        .collect();

    let with_ctx = all.iter().filter(|m| m.context_window.is_some()).count();
    let with_pricing = all.iter().filter(|m| m.pricing_prompt.is_some()).count();
    let with_vision = all.iter().filter(|m| m.supports_vision).count();
    metadata_model_summary(ui, all.len(), with_ctx, with_pricing, with_vision);

    ui.horizontal_wrapped(|ui| {
        ui.add_sized(
            [ui.available_width().min(240.0), 26.0],
            egui::TextEdit::singleline(&mut mui.search).hint_text(i18n::t("搜索模型 / 供应商…")),
        );
        ui.add_space(4.0);
        let mut v = mui.vision_only;
        if ui.checkbox(&mut v, i18n::t("视觉")).changed() {
            mui.vision_only = v;
        }
        let mut t = mui.tools_only;
        if ui.checkbox(&mut t, i18n::t("工具")).changed() {
            mui.tools_only = t;
        }
        let mut p = mui.pricing_only;
        if ui.checkbox(&mut p, i18n::t("有价格")).changed() {
            mui.pricing_only = p;
        }
        muted(ui, &i18n::tf("{} / {} 条", &[&list.len(), &all.len()]));
    });
    ui.add_space(8.0);

    card(ui, |ui| {
        ui.set_width(ui.available_width());
        if list.is_empty() {
            muted(ui, i18n::t("暂无元数据"));
            return;
        }
        let w = ui.available_width();
        let visible_rows = list.len().min(600);
        compact_data_table(
            ui,
            "meta_models",
            &[Column::initial(w * 0.25), Column::initial(w * 0.10),
              Column::initial(w * 0.075), Column::initial(w * 0.075),
              Column::initial(w * 0.085), Column::initial(w * 0.085),
              Column::initial(w * 0.13), Column::remainder()],
            META_ROW_H, visible_rows, 460.0,
        )
        .header(META_HEADER_H, |mut h| {
            for t in [
                i18n::t("模型"),
                i18n::t("供应商"),
                i18n::t("上下文"),
                i18n::t("最大输出"),
                i18n::t("价格 in"),
                i18n::t("价格 out"),
                i18n::t("能力"),
                i18n::t("更新"),
            ] {
                h.col(|ui| {
                    ui.label(RichText::new(t).size(12.0).strong().color(TEXT));
                });
            }
        })
        .body(|body| {
            body.rows(META_ROW_H, visible_rows, |mut row| {
                let m = &list[row.index()];
                row.col(|ui| {
                    let name = if m.display_name.is_empty() {
                        &m.model_id
                    } else {
                        &m.display_name
                    };
                    ui.add(Label::new(RichText::new(name).size(12.0)).truncate()).on_hover_text(&m.model_id);
                });
                row.col(|ui| {
                    ui.add(Label::new(RichText::new(&m.provider).size(11.5)).truncate()).on_hover_text(&m.provider);
                });
                row.col(|ui| muted(ui, &fmt_tokens(m.context_window)));
                row.col(|ui| muted(ui, &fmt_tokens(m.max_completion_tokens)));
                row.col(|ui| muted(ui, &fmt_price(m.pricing_prompt)));
                row.col(|ui| muted(ui, &fmt_price(m.pricing_completion)));
                row.col(|ui| {
                    let mut caps = Vec::new();
                    if m.supports_tools {
                        caps.push(i18n::t("工具"));
                    }
                    if m.supports_vision {
                        caps.push(i18n::t("视觉"));
                    }
                    if m.supports_reasoning {
                        caps.push(i18n::t("推理"));
                    }
                    if caps.is_empty() {
                        muted(ui, "—");
                    } else {
                        ui.label(RichText::new(caps.join(" ")).size(10.5).color(TEXT_MUTED));
                    }
                });
                row.col(|ui| muted(ui, &ago(m.last_updated_at)));
            });
        });
        if list.len() > 600 {
            ui.add_space(6.0);
            muted(
                ui,
                &i18n::tf("仅显示前 600 条（共 {} 条，请用筛选缩小范围）", &[&list.len()]),
            );
        }
    });
}

fn tab_sync(ui: &mut Ui, sync: Option<&Vec<SyncView>>) {
    let list = sync.map(|v| v.as_slice()).unwrap_or(&[]);
    let errs = list.iter().filter(|s| s.error.is_some()).count();
    metadata_sync_summary(ui, list.len(),
        list.iter().map(|s| s.items_found).sum::<u64>(),
        list.iter().map(|s| s.items_updated).sum::<u64>(), errs);

    card(ui, |ui| {
        ui.set_width(ui.available_width());
        section_title(
            ui,
            i18n::t("同步源"),
            i18n::t("模型元数据来源（models.dev / 各供应商 / 本地）"),
        );
        ui.add_space(8.0);
        if list.is_empty() {
            muted(ui, i18n::t("暂无同步记录"));
            return;
        }
        compact_data_table(ui, "meta_sync", &[Column::auto(), Column::auto(), Column::auto(), Column::auto(), Column::remainder()],
            META_ROW_H, list.len(), 300.0)
            .header(META_HEADER_H, |mut h| {
                for t in [i18n::t("来源"), i18n::t("发现"), i18n::t("更新"), i18n::t("最近同步"), i18n::t("错误")] {
                    h.col(|ui| {
                        ui.label(RichText::new(t).size(12.0).strong().color(TEXT));
                    });
                }
            })
            .body(|body| {
                body.rows(META_ROW_H, list.len(), |mut row| {
                    let s = &list[row.index()];
                    row.col(|ui| {
                        ui.add(Label::new(RichText::new(&s.source).size(12.5)).truncate());
                    });
                    row.col(|ui| muted(ui, &fmt_num(s.items_found)));
                    row.col(|ui| muted(ui, &fmt_num(s.items_updated)));
                    row.col(|ui| muted(ui, &fmt_dt(s.last_sync_at)));
                    row.col(|ui| match &s.error {
                        Some(e) => {
                            ui.add(
                                Label::new(RichText::new(short(e, 40)).size(11.0).color(RED))
                                    .truncate(),
                            );
                        }
                        None => status_text(ui, i18n::t("正常"), GREEN),
                    });
                });
            });
    });
}

fn tab_families(ui: &mut Ui, families: Option<&Vec<FamilyView>>) {
    let list = families.map(|v| v.as_slice()).unwrap_or(&[]);
    if list.is_empty() {
        card(ui, |ui| muted(ui, i18n::t("暂无模型家族")));
        return;
    }
    ui.label(
        RichText::new(i18n::tf("共 {} 个模型家族（同一模型在多个供应商提供）", &[&list.len()]))
        .small()
        .color(TEXT_MUTED),
    );
    ui.add_space(8.0);
    let mut sorted: Vec<&FamilyView> = list.iter().collect();
    sorted.sort_by(|a, b| {
        b.provider_count
            .cmp(&a.provider_count)
            .then_with(|| a.id.cmp(&b.id))
    });
    for f in sorted {
        card(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(&f.id).size(13.0).strong());
                ui.add_space(6.0);
                badge(ui, &i18n::tf("{} 个供应商", &[&f.provider_count]));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    muted(
                        ui,
                        &i18n::tf("最大上下文 {}", &[&fmt_tokens(f.max_context_window)]),
                    );
                });
            });
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                for p in &f.providers {
                    badge(ui, p);
                    ui.add_space(4.0);
                }
            });
        });
        ui.add_space(6.0);
    }
}

fn fmt_price(p: Option<f64>) -> String {
    match p {
        None => "—".to_string(),
        Some(v) if v <= 0.0 => i18n::t("免费").to_string(),
        Some(v) if v < 0.01 => format!("${v:.4}"),
        Some(v) => format!("${v:.2}"),
    }
}

#[cfg(test)]
#[test]
fn metadata_summary_cards_fit_narrow_and_keep_following_toolbar_spacing() {
    use crate::ui::dashboard_page::compact_layout_test_support as layout;
    for sync in [false, true] {
        let labels = if sync { ["同步源", "发现条目", "更新条目", "异常"] } else {
            ["元数据模型", "有上下文窗口", "有价格", "支持视觉"]
        };
        let values = if sync { ["7".to_owned(), fmt_num(303_456_789), fmt_num(103_456_789), "3".to_owned()] }
            else { [fmt_num(12_345), fmt_num(10_123), fmt_num(9_876), fmt_num(1_234)] };
        for width in [1200.0, 500.0, 350.0] {
            let ctx = egui::Context::default();
            crate::theme::apply_light(&ctx);
            crate::theme::set_graphite(&ctx, false);
            let viewport = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 1000.0));
            let output = ctx.run_ui(egui::RawInput { screen_rect: Some(viewport), ..Default::default() }, |ui| {
                let old_spacing = ui.spacing().item_spacing.x;
                if sync { metadata_sync_summary(ui, 7, 303_456_789, 103_456_789, 3); }
                else { metadata_model_summary(ui, 12_345, 10_123, 9_876, 1_234); }
                assert_eq!(ui.spacing().item_spacing.x, old_spacing);
            });
            let cards = labels.map(|label| layout::card(&output.shapes, i18n::t(label), false));
            for (i, rect) in cards.iter().enumerate() {
                assert!(viewport.expand(1.0).contains_rect(*rect), "card exceeds viewport {width}: {rect:?}");
                layout::in_card(*rect, layout::text_in(&output.shapes, &values[i], Some(*rect)));
                for other in &cards[..i] {
                    assert!(!rect.shrink(0.5).intersects(other.shrink(0.5)), "stat cards overlap: {rect:?}, {other:?}");
                }
            }
            let first_row = cards.iter().filter(|r| (r.top() - cards[0].top()).abs() < 4.0).count();
            if width >= 1200.0 { assert_eq!(first_row, 4); }
            else { assert!(first_row < 4, "fixed four-column layout survived at {width}"); }
        }
    }
}


#[cfg(test)]
#[test]
fn metadata_lists_use_natural_sparse_height_and_preserve_dense_caps() {
    use crate::ui::dashboard_page::compact_layout_test_support as layout;
    for dark in [false, true] {
        for width in [1600.0, 500.0] {
            for sync in [false, true] {
                for count in [0usize, 1, 4, 120] {
                    let ctx = egui::Context::default();
                    crate::theme::apply_light(&ctx);
                    crate::theme::set_graphite(&ctx, dark);
                    let models = (0..count).map(|n| MetaModelView {
                        model_id: format!("model-{n:03}"), provider: "p".into(), ..Default::default()
                    }).collect::<Vec<_>>();
                    let sources = (0..count).map(|n| SyncView {
                        source: format!("sync-{n:03}"), ..Default::default()
                    }).collect::<Vec<_>>();
                    let mut mui = MetaUi::default();
                    let render = |mui: &mut MetaUi| ctx.run_ui(egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 1200.0))),
                        ..Default::default()
                    }, |ui| {
                        crate::theme::graphite::scope(ui, |ui| {
                            if sync { tab_sync(ui, Some(&sources)); }
                            else { tab_models(ui, Some(&models), mui); }
                        });
                    });
                    let _ = render(&mut mui);
                    let frame = render(&mut mui);
                    let case = format!("dark={dark} width={width} sync={sync} count={count}");
                    // Metadata retains its existing shared card fill in both
                    // themes; the test checks geometry, not a palette change.
                    let id = if count == 0 {
                        if sync { i18n::t("暂无同步记录") } else { i18n::t("暂无元数据") }
                    } else if sync { "sync-000" } else { "model-000" };
                    let panel = layout::card(&frame.shapes, id, false);
                    let max_h = if count == 0 { if sync { 130.0 } else { 60.0 } }
                        else if count <= 4 { 30.0 + count as f32 * 40.0 + if sync { 110.0 } else { 45.0 } }
                        else if sync { 420.0 } else { 550.0 };
                    assert!(panel.height() <= max_h, "{case}: metadata card wastes body space: {panel:?}");
                    if (1..=4).contains(&count) {
                        let name = format!("{}-{:03}", if sync { "sync" } else { "model" }, count-1);
                        let last = layout::text_in(&frame.shapes, &name, Some(panel));
                        assert!(panel.bottom()-last.bottom() <= 55.0, "{case}: blank band after final row");
                    }
                }
            }
        }
    }
}
