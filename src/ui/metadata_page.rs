//! 元数据：模型元数据 / 同步源 / 模型家族
//! 数据源：/admin/metadata/models、/admin/metadata/sync、/admin/models/families

use crate::kernel::i18n;
use crate::gateway::{FamilyView, MetaModelView, SyncView};
use crate::theme::*;
use crate::theme::graphite::{self, is_graphite_ui, palette_for_ui};
use crate::ui::trace_page::observation_skin as skin;
use crate::widgets::{*, surface::{self, Tone}};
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

#[derive(Clone, Copy, Default)]
pub(crate) struct MetaLoad<'a> {
    pub loading: bool,
    pub error: Option<&'a str>,
    pub loaded_at: Option<std::time::Instant>,
}

fn tr(zh: &'static str, en: &'static str) -> &'static str {
    if i18n::is_zh() { zh } else { en }
}

pub fn show(
    ui: &mut Ui,
    meta: Option<&Vec<MetaModelView>>,
    sync: Option<&Vec<SyncView>>,
    families: Option<&Vec<FamilyView>>,
    loading: bool,
    mui: &mut MetaUi,
) -> bool {
    show_with_status(ui, meta, sync, families, [MetaLoad { loading, ..Default::default() }; 3], mui)
}

pub(crate) fn show_with_status(
    ui: &mut Ui, meta: Option<&Vec<MetaModelView>>, sync: Option<&Vec<SyncView>>,
    families: Option<&Vec<FamilyView>>, loads: [MetaLoad<'_>; 3], mui: &mut MetaUi,
) -> bool {
    graphite::page(ui, |ui| show_surface(ui, meta, sync, families, loads, mui))
}

fn show_surface(
    ui: &mut Ui,
    meta: Option<&Vec<MetaModelView>>,
    sync: Option<&Vec<SyncView>>,
    families: Option<&Vec<FamilyView>>,
    loads: [MetaLoad<'_>; 3],
    mui: &mut MetaUi,
) -> bool {
    let p = palette_for_ui(ui);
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
            skin::page_header(
                ui,
                i18n::t("元数据"),
                i18n::t("模型能力、价格、上下文窗口与同步源"),
                |ui| {
                    if skin::primary_button(ui, i18n::t("刷新")).clicked() {
                        refresh = true;
                    }
                    if loads[mui.tab.min(2)].loading {
                        ui.label(RichText::new(i18n::t("加载中…")).small().color(p.text_muted));
                    }
                },
            );
            ui.add_space(10.0);
            mui.tab = skin::segmented(ui, &[i18n::t("模型元数据"), i18n::t("同步源"), i18n::t("模型家族")], mui.tab);
            ui.add_space(10.0);
            let available = [meta.is_some(), sync.is_some(), families.is_some()][mui.tab.min(2)];
            let state = loads[mui.tab.min(2)];
            if let Some(error) = state.error {
                let message = if available { tr("读取失败，以下为上次成功数据。", "Read failed; showing last successful data.") }
                    else { tr("读取失败，尚无可用数据。", "Read failed; no data available yet.") };
                ui.colored_label(p.amber, message).on_hover_text(error);
            }
            if let Some(at) = state.loaded_at {
                skin::muted(ui, &format!("{} {}s", tr("上次成功读取", "Last successful read"), at.elapsed().as_secs()));
            }
            if !available {
                skin::card(ui, |ui| skin::muted(ui, if state.loading {
                    tr("正在读取，数据尚未知", "Reading; data not known yet")
                } else {
                    tr("尚未取得数据（未知，不等于空）", "Data unavailable (unknown, not empty)")
                }));
                return;
            }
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
    skin::stat_grid(ui, &[
        (i18n::t("元数据模型"), fmt_num(total as u64), i18n::t("条").into(), TEXT),
        (i18n::t("有上下文窗口"), fmt_num(with_ctx as u64), i18n::t("条").into(), TEXT),
        (i18n::t("有价格"), fmt_num(with_pricing as u64), i18n::t("条").into(), TEXT),
        (i18n::t("支持视觉"), fmt_num(with_vision as u64), i18n::t("条").into(), TEXT),
    ]);
}

fn metadata_sync_summary(ui: &mut Ui, sources: usize, found: u64, updated: u64, errs: usize) {
    // The shared dark grid maps legacy semantic roles to graphite. On light,
    // use the stronger text ink directly for error counts.
    let error_ink = if is_graphite_ui(ui) { RED } else { palette_for_ui(ui).red };
    skin::stat_grid(ui, &[
        (i18n::t("同步源"), sources.to_string(), i18n::t("个").into(), TEXT),
        (i18n::t("发现条目"), fmt_num(found), i18n::t("条").into(), TEXT),
        (i18n::t("更新条目"), fmt_num(updated), i18n::t("条").into(), TEXT),
        (i18n::t("异常"), errs.to_string(), i18n::t("个").into(), if errs > 0 { error_ink } else { TEXT_MUTED }),
    ]);
}

// The former 10% provider column clipped even moderately long channels
// on wide surfaces. Use measured content only where the existing remainder
// can still retain an 112pt update column. Narrow screens keep their
// previous proportions and the full identifier tooltip.
fn metadata_provider_width(available: f32, measured: f32) -> f32 {
    let base = available * 0.10;
    let overhead = 7.0 * 8.0 + egui::style::ScrollStyle::solid().allocated_width() + 4.0;
    let cap = (available * 0.30 - overhead - 112.0)
        .min(available * 0.18).min(240.0).max(base);
    measured.clamp(base, cap)
}

fn metadata_provider_measure(ui: &Ui, rows: &[&MetaModelView]) -> f32 {
    let longest = rows.iter().map(|m| m.provider.as_str())
        .max_by_key(|s| s.len()).unwrap_or("");
    let measured = ui.painter().layout_no_wrap(longest.to_owned(),
        egui::FontId::proportional(11.5), egui::Color32::WHITE).size().x.ceil() + 8.0;
    metadata_provider_width(ui.available_width(), measured)
}

fn tab_models(ui: &mut Ui, meta: Option<&Vec<MetaModelView>>, mui: &mut MetaUi) {
    let p = palette_for_ui(ui);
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
        .filter(|m| !mui.vision_only || m.supports_vision == Some(true))
        .filter(|m| !mui.tools_only || m.supports_tools == Some(true))
        .filter(|m| !mui.pricing_only || m.pricing_prompt.is_some())
        .collect();

    let with_ctx = all.iter().filter(|m| m.context_window.is_some()).count();
    let with_pricing = all.iter().filter(|m| m.pricing_prompt.is_some()).count();
    let with_vision = all.iter().filter(|m| m.supports_vision == Some(true)).count();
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
        skin::muted(ui, &i18n::tf("{} / {} 条", &[&list.len(), &all.len()]));
    });
    ui.add_space(8.0);

    skin::card(ui, |ui| {
        ui.set_width(ui.available_width());
        if list.is_empty() {
            skin::muted(ui, if all.is_empty() { i18n::t("暂无元数据") } else { tr("筛选无匹配元数据，请清空筛选", "No matching metadata; clear filters") });
            return;
        }
        let w = ui.available_width();
        let visible_rows = list.len().min(600);
        let provider_width = metadata_provider_measure(ui, &list[..visible_rows]);
        let table_id = format!("meta_models_provider_v1|{provider_width:.0}");
        compact_data_table(
            ui,
            &table_id,
            &[Column::initial(w * 0.25), Column::initial(provider_width),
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
                    ui.label(RichText::new(t).size(12.0).strong().color(p.text));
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
                    let hover = if name == &m.model_id { m.model_id.clone() }
                        else { format!("{name}\n{}", m.model_id) };
                    ui.add(Label::new(RichText::new(name).size(12.0).color(p.text)).truncate()).on_hover_text(hover);
                });
                row.col(|ui| {
                    ui.add(Label::new(RichText::new(&m.provider).size(11.5).color(p.text)).truncate()).on_hover_text(&m.provider);
                });
                row.col(|ui| skin::muted(ui, &fmt_tokens(m.context_window)));
                row.col(|ui| skin::muted(ui, &fmt_tokens(m.max_completion_tokens)));
                row.col(|ui| skin::muted(ui, &fmt_price(m.pricing_prompt)));
                row.col(|ui| skin::muted(ui, &fmt_price(m.pricing_completion)));
                row.col(|ui| {
                    let mut caps = Vec::new();
                    if m.supports_tools == Some(true) {
                        caps.push(i18n::t("工具"));
                    }
                    if m.supports_vision == Some(true) {
                        caps.push(i18n::t("视觉"));
                    }
                    if m.supports_reasoning == Some(true) {
                        caps.push(i18n::t("推理"));
                    }
                    if [m.supports_tools, m.supports_vision, m.supports_reasoning].iter().any(Option::is_none) {
                        caps.push(tr("未知", "Unknown"));
                    }
                    if caps.is_empty() {
                        skin::muted(ui, "—");
                    } else {
                        ui.label(RichText::new(caps.join(" ")).size(10.5).color(p.text_muted));
                    }
                });
                row.col(|ui| skin::muted(ui, &ago(m.last_updated_at)));
            });
        });
        if list.len() > 600 {
            ui.add_space(6.0);
            skin::muted(
                ui,
                &i18n::tf("仅显示前 600 条（共 {} 条，请用筛选缩小范围）", &[&list.len()]),
            );
        }
    });
}

fn tab_sync(ui: &mut Ui, sync: Option<&Vec<SyncView>>) {
    let p = palette_for_ui(ui);
    let list = sync.map(|v| v.as_slice()).unwrap_or(&[]);
    let errs = list.iter().filter(|s| s.error.is_some()).count();
    metadata_sync_summary(ui, list.len(),
        list.iter().map(|s| s.items_found).sum::<u64>(),
        list.iter().map(|s| s.items_updated).sum::<u64>(), errs);

    skin::card(ui, |ui| {
        ui.set_width(ui.available_width());
        skin::section_title(
            ui,
            i18n::t("同步源"),
            i18n::t("模型元数据来源（models.dev / 各供应商 / 本地）"),
        );
        ui.add_space(8.0);
        if list.is_empty() {
            skin::muted(ui, i18n::t("暂无同步记录"));
            return;
        }
        compact_data_table(ui, "meta_sync", &[Column::auto(), Column::auto(), Column::auto(), Column::auto(), Column::remainder()],
            META_ROW_H, list.len(), 300.0)
            .header(META_HEADER_H, |mut h| {
                for t in [i18n::t("来源"), i18n::t("发现"), i18n::t("更新"), i18n::t("最近同步"), i18n::t("错误")] {
                    h.col(|ui| {
                        ui.label(RichText::new(t).size(12.0).strong().color(p.text));
                    });
                }
            })
            .body(|body| {
                body.rows(META_ROW_H, list.len(), |mut row| {
                    let s = &list[row.index()];
                    row.col(|ui| {
                        ui.add(Label::new(RichText::new(&s.source).size(12.5).color(p.text)).truncate())
                            .on_hover_text(&s.source);
                    });
                    row.col(|ui| skin::muted(ui, &fmt_num(s.items_found)));
                    row.col(|ui| skin::muted(ui, &fmt_num(s.items_updated)));
                    row.col(|ui| skin::muted(ui, &fmt_dt(s.last_sync_at)));
                    row.col(|ui| match &s.error {
                        Some(e) => {
                            ui.add(
                                Label::new(RichText::new(short(e, 40)).size(11.0).color(p.red))
                                    .truncate(),
                            ).on_hover_text(e);
                        }
                        None => surface::status(ui, i18n::t("正常"), Tone::Success),
                    });
                });
            });
    });
}

fn tab_families(ui: &mut Ui, families: Option<&Vec<FamilyView>>) {
    let p = palette_for_ui(ui);
    let list = families.map(|v| v.as_slice()).unwrap_or(&[]);
    if list.is_empty() {
        skin::card(ui, |ui| skin::muted(ui, i18n::t("暂无模型家族")));
        return;
    }
    ui.label(
        RichText::new(i18n::tf("共 {} 个模型家族（同一模型在多个供应商提供）", &[&list.len()]))
        .small()
        .color(p.text_muted),
    );
    ui.add_space(8.0);
    let mut sorted: Vec<&FamilyView> = list.iter().collect();
    sorted.sort_by(|a, b| {
        b.provider_count
            .cmp(&a.provider_count)
            .then_with(|| a.id.cmp(&b.id))
    });
    for f in sorted {
        skin::card(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(&f.id).size(13.0).strong().color(p.text));
                ui.add_space(6.0);
                surface::badge(ui, &i18n::tf("{} 个供应商", &[&f.provider_count]), Tone::Neutral);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    skin::muted(
                        ui,
                        &i18n::tf("最大上下文 {}", &[&fmt_tokens(f.max_context_window)]),
                    );
                });
            });
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                for p in &f.providers {
                    surface::badge(ui, p, Tone::Neutral);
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
        Some(v) if !v.is_finite() || v < 0.0 => "—".to_string(),
        Some(v) if v == 0.0 => i18n::t("免费").to_string(),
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
        for (width, dark) in [1200.0, 500.0, 350.0].into_iter().flat_map(|width| [(width, false), (width, true)]) {
            let ctx = egui::Context::default();
            crate::theme::apply_light(&ctx);
            crate::theme::set_graphite(&ctx, dark);
            let viewport = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 1000.0));
            let output = ctx.run_ui(egui::RawInput { screen_rect: Some(viewport), ..Default::default() }, |ui| {
                graphite::scope(ui, |ui| {
                    let old_spacing = ui.spacing().item_spacing.x;
                    if sync { metadata_sync_summary(ui, 7, 303_456_789, 103_456_789, 3); }
                    else { metadata_model_summary(ui, 12_345, 10_123, 9_876, 1_234); }
                    assert_eq!(ui.spacing().item_spacing.x, old_spacing);
                });
            });
            let cards = labels.map(|label| layout::card(&output.shapes, i18n::t(label), dark));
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
fn metadata_provider_width_expands_only_with_available_identity_room() {
    assert_eq!(metadata_provider_width(820.0, 200.0), 82.0);
    assert_eq!(metadata_provider_width(1600.0, 80.0), 160.0);
    assert_eq!(metadata_provider_width(1600.0, 200.0), 200.0);
    assert_eq!(metadata_provider_width(1600.0, 1000.0), 240.0);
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
                    // Check the same geometry against the actual scoped card fill.
                    let id = if count == 0 {
                        if sync { i18n::t("暂无同步记录") } else { i18n::t("暂无元数据") }
                    } else if sync { "sync-000" } else { "model-000" };
                    let panel = layout::card(&frame.shapes, id, dark);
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


#[cfg(test)]
#[test]
fn metadata_all_tabs_paint_scoped_content_and_keep_unknown_distinct_from_free() {
    use crate::ui::widgets::surface_paint_test_support as paint;
    assert_eq!(fmt_price(None), "—");
    assert_eq!(fmt_price(Some(-1.0)), "—");
    assert_eq!(fmt_price(Some(0.0)), i18n::t("免费"));
    assert_eq!(fmt_price(Some(0.0025)), "$0.0025");
    let models = vec![MetaModelView {
        display_name: "Metadata fixture".into(), model_id: "meta-fixture-id".into(),
        provider: "fixture-provider".into(), pricing_prompt: None, pricing_completion: Some(0.0),
        context_window: None, max_completion_tokens: Some(4096), ..Default::default()
    }];
    let sources = vec![
        SyncView { source: "fixture-sync-error".into(), error: Some("Fixture sync error".into()), ..Default::default() },
        SyncView { source: "fixture-sync-ok".into(), ..Default::default() },
    ];
    let families = vec![FamilyView {
        id: "Fixture family".into(), provider_count: 1,
        providers: vec!["fixture-family-provider".into()], max_context_window: None, ..Default::default()
    }];
    for dark in [false, true] {
        let ctx = paint::context(dark);
        let p = graphite::palette(&ctx);
        for tab in [0, 1, 2] {
            let mut mui = MetaUi { tab, ..Default::default() };
            let render = |mui: &mut MetaUi| ctx.run_ui(paint::input(1600.0), |ui| {
                assert!(!show(ui, Some(&models), Some(&sources), Some(&families), false, mui));
                assert_eq!(palette_for_ui(ui).card, crate::theme::CARD);
            });
            let _ = render(&mut mui);
            let frame = render(&mut mui);
            paint::assert_fill(&frame.shapes, p.card);
            match tab {
                0 => {
                    paint::assert_ink(&frame.shapes, "Metadata fixture", p.text);
                    paint::assert_ink(&frame.shapes, "—", p.text_muted);
                    paint::assert_ink(&frame.shapes, i18n::t("免费"), p.text_muted);
                }
                1 => {
                    paint::assert_ink(&frame.shapes, "fixture-sync-error", p.text);
                    paint::assert_ink(&frame.shapes, "Fixture sync error", p.red);
                    paint::assert_ink(&frame.shapes, i18n::t("正常"), p.green);
                }
                _ => {
                    paint::assert_ink(&frame.shapes, "Fixture family", p.text);
                    paint::assert_ink(&frame.shapes, "fixture-family-provider", p.text_muted);
                    paint::assert_fill(&frame.shapes, p.secondary);
                }
            }
            assert_eq!(mui.tab, tab);
            assert!(mui.search.is_empty());
            assert!(!mui.vision_only && !mui.tools_only && !mui.pricing_only);
        }
    }
}

#[cfg(test)]
#[test]
fn metadata_tabs_independently_distinguish_unknown_empty_and_failed_cache() {
    use crate::ui::dashboard_page::compact_layout_test_support as layout;
    for dark in [false, true] {
        for size in [egui::vec2(1600.0, 1000.0), egui::vec2(900.0, 560.0)] {
            for tab in 0..3 {
                let ctx = egui::Context::default();
                crate::theme::apply_light(&ctx);
                crate::theme::set_graphite(&ctx, dark);
                let mut mui = MetaUi { tab, ..Default::default() };
                let models = Vec::new(); let sync = Vec::new(); let families = Vec::new();
                let mut states = [MetaLoad::default(); 3];
                states[tab].error = Some("fixture error");
                let mut render = |known: bool| ctx.run_ui(egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)), ..Default::default() }, |ui| {
                    show_with_status(ui, known.then_some(&models), known.then_some(&sync), known.then_some(&families), states, &mut mui);
                });
                let _ = render(false);
                let frame = render(false);
                layout::text(&frame.shapes, tr("读取失败，尚无可用数据。", "Read failed; no data available yet."));
                layout::text(&frame.shapes, tr("尚未取得数据（未知，不等于空）", "Data unavailable (unknown, not empty)"));
                let _ = render(true);
                let cached = render(true);
                layout::text(&cached.shapes, tr("读取失败，以下为上次成功数据。", "Read failed; showing last successful data."));
            }
        }
    }
}
