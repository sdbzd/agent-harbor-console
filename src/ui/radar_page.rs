//! Radar catalog and explicit navigation to the existing local management workflow.
use crate::gateway::{self, Fetcher, RadarCatalog};
use crate::kernel::i18n::{t, tf};
use crate::theme::graphite::{self, palette_for_ui};
use crate::ui::trace_page::observation_skin as skin;
use crate::widgets::{self, surface::{self, Tone}};
use egui::{RichText, Ui};

#[derive(Default)]
pub struct RadarUi {
    pub data: Fetcher<RadarCatalog>,
    pub search: String,
    pub tab: usize,
    pub attempted: bool,
}

impl RadarUi {
    pub fn refresh(&mut self, base: &str) {
        if !self.data.loading {
            self.attempted = true;
            self.data.load(base, gateway::fetch_radar);
        }
    }
}

fn connection_label(status: &str) -> &'static str {
    match status {
        "configured_with_key" => t("已配置密钥"),
        "configured_without_key" => t("已配置渠道，无密钥"),
        "not_detected" => t("未检测到配置"),
        _ => t("未知状态"),
    }
}

pub enum RadarAction {
    None,
    Refresh,
    OpenKeysForLocalConfig,
    ManageKeys(String),
    ManageModels(String),
}

pub fn show(ui: &mut Ui, state: &mut RadarUi, connected: bool, busy: bool) -> RadarAction {
    graphite::page(ui, |ui| show_surface(ui, state, connected, busy))
}

fn show_surface(ui: &mut Ui, state: &mut RadarUi, connected: bool, busy: bool) -> RadarAction {
    let p = palette_for_ui(ui);
    let mut action = RadarAction::None;
    widgets::page_frame(ui).show(ui, |ui| {
        skin::page_header(ui, t("资源雷达"), t("发现候选资源，复用网关的渠道和密钥管理"), |ui| {
            if ui.add_enabled_ui(!state.data.loading, |ui| skin::primary_button(ui, t("刷新")).clicked()).inner {
                action = RadarAction::Refresh;
            }
            if state.data.loading { ui.spinner(); }
            // One discovery-to-editor navigation, not one misleading mutation per card.
            if skin::outline_button_enabled(ui, t("前往 Key 管理"), !busy).clicked() {
                action = RadarAction::OpenKeysForLocalConfig;
            }
        });
        if let Some(err) = &state.data.err {
            ui.colored_label(p.red, err);
            if state.data.value.is_some() { ui.colored_label(p.amber, t("显示上次成功读取的数据，可能已过期")); }
        }
        let Some(catalog) = state.data.value.as_ref() else {
            if state.data.loading { ui.label(t("加载中…")); }
            else { ui.label(t("资源目录尚未读取；点击刷新重试。")); }
            return;
        };
        let current = connected && !state.data.loading && state.data.err.is_none();
        let configured = catalog.resources.iter().filter(|r| r.connection_status == "configured_with_key").count();
        let missing = catalog.resources.iter().filter(|r| r.connection_status == "not_detected").count();
        let without_key = catalog.resources.iter().filter(|r| r.connection_status == "configured_without_key").count();
        let cards = [
            (t("候选资源"), catalog.resources.len(), p.text),
            (t("已配置密钥"), configured, p.blue),
            (t("未检测到配置"), missing, p.amber),
            (t("已配置渠道，无密钥"), without_key, p.text_muted),
        ];
        let cols = if ui.available_width() >= 850.0 { 4 } else { 2 };
        for row in cards.chunks(cols) {
            ui.columns(cols, |columns| {
                for (i, (label, value, color)) in row.iter().enumerate() {
                    let width = columns[i].available_width();
                    surface::stat_card(&mut columns[i], width, label, &value.to_string(), "", *color);
                }
            });
            ui.add_space(6.0);
        }
        ui.label(if catalog.live_sync { t("后端报告已开启同步") } else { t("内置候选目录，尚未自动同步") });
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(tf("目录来源：{}", &[&catalog.source])).small().color(p.text_muted));
            if let Some(last) = state.data.loaded_at {
                ui.label(RichText::new(tf("上次成功读取：{} 秒前", &[&last.elapsed().as_secs()])).small().color(p.text_muted));
            }
        });
        ui.label(RichText::new(t("候选不代表免费、可用或已授权；真实额度需单独核实。")).color(p.amber));
        ui.label(RichText::new(t("新增渠道、添加密钥和刷新模型统一在 Key 管理中操作。")).small().color(p.text_muted));
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            ui.add_sized([260.0, 30.0], egui::TextEdit::singleline(&mut state.search).hint_text(t("搜索 Provider")));
            egui::ComboBox::from_id_salt("radar_filter")
                .width(150.0)
                .selected_text([t("全部"), t("未检测到配置"), t("已配置渠道"), t("已配置渠道，无密钥")][state.tab.min(3)])
                .show_ui(ui, |ui| {
                    for (index, label) in [t("全部"), t("未检测到配置"), t("已配置渠道"), t("已配置渠道，无密钥")].into_iter().enumerate() {
                        if surface::choice(ui, state.tab == index, label).clicked() { state.tab = index; }
                    }
                });
        });
        let query = state.search.trim().to_lowercase();
        let visible: Vec<_> = catalog.resources.iter().filter(|resource| {
            let matches = query.is_empty() || resource.name.to_lowercase().contains(&query)
                || resource.id.to_lowercase().contains(&query);
            matches && match state.tab {
                1 => resource.connection_status == "not_detected",
                2 => !resource.configured_channels.is_empty(),
                3 => resource.connection_status == "configured_without_key",
                _ => true,
            }
        }).collect();
        ui.add_space(4.0);
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            let cols = if ui.available_width() >= 820.0 { 2 } else { 1 };
            for row in visible.chunks(cols) {
                ui.columns(cols, |columns| {
                    for (index, resource) in row.iter().enumerate() {
                        let ui = &mut columns[index];
                        ui.push_id(&resource.id, |ui| {
                            skin::section_card(ui, |ui| {
                                ui.set_min_height(156.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(&resource.name).size(17.0).strong().color(p.text));
                        let tone = match resource.connection_status.as_str() {
                            "configured_with_key" => Tone::Success,
                            "configured_without_key" => Tone::Warning,
                            _ => Tone::Neutral,
                        };
                        surface::badge(ui, connection_label(&resource.connection_status), tone);
                    });
                    ui.horizontal_wrapped(|ui| {
                        surface::badge(ui, &resource.adapter_hint, Tone::Neutral);
                        let policy = if resource.policy_status == "unverified" { t("政策未核实") } else { resource.policy_status.as_str() };
                        surface::badge(ui, policy, Tone::Warning);
                        ui.label(RichText::new(if resource.quota.is_none() { t("额度未知") } else { t("已返回额度元数据，仍需核实") }).small().color(p.text_muted));
                    });
                    skin::divider(ui);
                    if resource.configured_channels.is_empty() {
                        // Public metadata is a lead, not trusted routing configuration.
                        ui.label(RichText::new(t("先核对官方文档、调用地址与收费政策，再手动填写 Key。")).small().color(p.text_muted));
                    }
                    for channel in &resource.configured_channels {
                        ui.label(tf("渠道 {} · {} · {} 个配置密钥", &[&channel.name, &if channel.enabled { t("已启用") } else { t("已停用") }, &channel.configured_key_count]));
                        ui.horizontal_wrapped(|ui| {
                            if skin::outline_button_enabled(ui, t("管理密钥"), !busy).clicked() {
                                action = RadarAction::ManageKeys(channel.name.clone());
                            }
                            // Catalog data can be retained after read failure; never run discovery here.
                            // Model refresh and editing live in the canonical management pages.
                            if skin::outline_button_enabled(ui, t("查看模型"), !busy && current).clicked() {
                                action = RadarAction::ManageModels(channel.name.clone());
                            }
                        });
                    }
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        for (label, url) in [(t("官方获取入口"), &resource.official_portal), (t("官方文档"), &resource.official_docs)] {
                            if gateway::public_https_link(url) {
                                ui.hyperlink_to(label, url).on_hover_text(url);
                            }
                        }
                    });
                            });
                        });
                    }
                });
                ui.add_space(10.0);
            }
            if visible.is_empty() { ui.label(t("没有匹配的候选资源")); }
        });
    });
    action
}


#[cfg(test)]
#[test]
fn radar_entire_surface_paints_catalog_and_unverified_status_in_both_modes() {
    use crate::ui::widgets::surface_paint_test_support as paint;
    for dark in [false, true] {
        let ctx = paint::context(dark);
        let p = graphite::palette(&ctx);
        let mut state = RadarUi::default();
        state.data.value = Some(serde_json::from_value(serde_json::json!({
            "schema_version": 1, "source": "fixture", "live_sync": false,
            "resources": [{
                "id": "test-candidate", "name": "Radar fixture", "official_portal": "https://example.com/keys",
                "official_docs": "https://example.com/docs", "adapter_hint": "test-adapter", "policy_status": "unverified",
                "quota": null, "connection_status": "not_detected", "configured_channels": []
            }]
        })).unwrap());
        for width in [900.0, 1600.0] {
            let output = ctx.run_ui(paint::input(width), |ui| {
                assert!(matches!(show(ui, &mut state, false, true), RadarAction::None));
                // The wrapper must not darken the surrounding legacy UI.
                assert_eq!(palette_for_ui(ui).card, crate::theme::CARD);
            });
            paint::assert_ink(&output.shapes, "Radar fixture", p.text);
            paint::assert_ink(&output.shapes, "test-adapter", p.text_muted);
            paint::assert_ink(&output.shapes, t("政策未核实"), p.amber);
            paint::assert_fill(&output.shapes, p.card);
            paint::assert_fill(&output.shapes, p.secondary);
            assert_eq!(state.tab, 0);
            assert!(state.search.is_empty());
            assert_eq!(state.data.value.as_ref().unwrap().resources.len(), 1);
        }
    }
}


#[cfg(test)]
#[test]
fn radar_has_single_canonical_management_entry_and_no_duplicate_mutations() {
    use crate::ui::widgets::surface_paint_test_support as paint;
    fn texts(shape: &egui::Shape, clip: egui::Rect, wanted: &str, out: &mut Vec<egui::Rect>) {
        match shape {
            egui::Shape::Text(s) if s.galley.text() == wanted => {
                let rect = s.galley.rect.translate(s.pos.to_vec2());
                if clip.intersects(rect) { out.push(rect); }
            }
            egui::Shape::Vec(children) => for child in children { texts(child, clip, wanted, out); },
            _ => {}
        }
    }
    fn positions(output: &egui::FullOutput, wanted: &str) -> Vec<egui::Rect> {
        let mut out = Vec::new();
        for shape in &output.shapes { texts(&shape.shape, shape.clip_rect, wanted, &mut out); }
        out
    }
    for dark in [false, true] {
        for width in [900.0, 1600.0] {
            let ctx = paint::context(dark);
            let mut state = RadarUi::default();
            state.data.value = Some(serde_json::from_value(serde_json::json!({
                "schema_version":1, "source":"fixture", "live_sync":false,
                "resources":[{
                    "id":"a", "name":"Candidate A", "official_portal":"https://example.com",
                    "official_docs":"https://example.com/docs", "adapter_hint":"fixture",
                    "policy_status":"unverified", "quota":null, "connection_status":"not_detected",
                    "configured_channels":[]
                },{
                    "id":"b", "name":"Candidate B", "official_portal":"https://example.com",
                    "official_docs":"https://example.com/docs", "adapter_hint":"fixture",
                    "policy_status":"unverified", "quota":null, "connection_status":"not_detected",
                    "configured_channels":[]
                }]
            })).unwrap());
            let mut render = |events| {
                let mut action = RadarAction::None;
                let mut input = paint::input(width);
                input.events = events;
                let output = ctx.run_ui(input, |ui| { action = show(ui, &mut state, false, false); });
                (output, action)
            };
            render(Vec::new());
            let (output, _) = render(Vec::new());
            let entry = positions(&output, t("前往 Key 管理"));
            assert_eq!(entry.len(), 1);
            for removed in ["新建渠道草稿", "添加密钥", "刷新模型"] {
                assert!(positions(&output, t(removed)).is_empty());
            }
            let pos = entry[0].center();
            let pointer = |pressed| egui::Event::PointerButton {
                pos, button:egui::PointerButton::Primary, pressed, modifiers:egui::Modifiers::NONE
            };
            render(vec![egui::Event::PointerMoved(pos), pointer(true)]);
            let (_, action) = render(vec![pointer(false)]);
            assert!(matches!(action, RadarAction::OpenKeysForLocalConfig));
        }
    }
}
