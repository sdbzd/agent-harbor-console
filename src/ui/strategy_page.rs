//! 策略页：评分路由的可视化与调整（⑬ 的控制台面）
//! 数据源：GET /admin/routing/strategy（生效策略 + 评分快照）；调整走 PUT 同端点。
//! 形态对齐 freellmapi 路由策略页：黑色胶囊分段选策略、三滑块权重（占比自动平衡至 100%）、
//! 评分榜按综合分降序。所有控件都接真实 API（诚实原则：无伪造开关）。
//!
//! 评分榜表格：铺满 100% 宽度（列宽按可用宽度同比缩放，不横向溢出）、点表头按列排序、
//! 渠道（provider）下拉可留空（空 = 全部）。

use crate::kernel::i18n;
use crate::gateway;
use crate::gateway::StrategyView;
use crate::preset_store::{self, Preset};
use crate::theme::graphite::{self, palette_for_ui};
use crate::ui::trace_page::observation_skin as skin;
use crate::widgets::surface::{self, Tone};
use crate::widgets::*;
use egui::containers::scroll_area::ScrollBarVisibility;
use egui::ScrollArea;
use egui::{Align, Color32, CursorIcon, Frame, Id, Label, Layout, Margin, RichText, Sense, Stroke, Ui};
use egui_extras::Column;
use egui_phosphor::regular as ph;

/// 策略候选（与网关 RoutingStrategy 的 snake_case 对应的常用四档）
const STRATEGIES: [&str; 5] = ["scored", "least_failed", "least_rate", "round_robin", "priority"];

fn strategy_options(current: &str) -> Vec<&str> {
    let mut choices = STRATEGIES.to_vec();
    if !choices.contains(&current) { choices.push(current); }
    choices
}

const ROW_H: f32 = 30.0;

pub fn strategy_label(s: &str) -> &str {
    match s {
        "scored" => i18n::t("评分（scored）"),
        "least_failed" => i18n::t("最少失败（least_failed）"),
        "least_rate" => "least_rate",
        "round_robin" => i18n::t("轮询（round_robin）"),
        "priority" => i18n::t("优先级（priority）"),
        _ => s,
    }
}

/// 评分榜排序键
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum SortKey {
    Model,
    Provider,
    #[default]
    Score,
    Rel,
    Spd,
    Head,
    Pen,
    /// 序号列：跟随当前筛选/排序结果动态编号，不可排序
    Idx,
}

/// 调整草稿：点「调整」后进入编辑态；「应用」打包成 PUT 请求体
#[derive(PartialEq)]
pub struct Draft {
    pub strategy: String,
    pub enabled: bool,
    pub w_rel: f64,
    pub w_spd: f64,
    pub w_int: f64,
    pub min_rel: f64,
    pub penalty: f64,
}

impl Draft {
    // accept_refresh invalidates the draft if its effective baseline changes.
    // Emit only explicit changes against that still-current baseline: the Core
    // merges supplied fields into overrides, so unchanged values must be omitted.
    fn delta(&self, baseline: &Self) -> Option<serde_json::Value> {
        let mut body = serde_json::Map::new();
        let mut scoring = serde_json::Map::new();
        if self.strategy != baseline.strategy { body.insert("strategy".into(), serde_json::json!(self.strategy)); }
        if self.enabled != baseline.enabled { scoring.insert("enabled".into(), serde_json::json!(self.enabled)); }
        for (key, value, old) in [
            ("weight_reliability", self.w_rel, baseline.w_rel),
            ("weight_speed", self.w_spd, baseline.w_spd),
            ("weight_intelligence", self.w_int, baseline.w_int),
            ("min_reliability", self.min_rel, baseline.min_rel),
            ("penalty_scale", self.penalty, baseline.penalty),
        ] {
            if value != old { scoring.insert(key.into(), serde_json::json!(value)); }
        }
        if !scoring.is_empty() { body.insert("scoring".into(), serde_json::Value::Object(scoring)); }
        if body.is_empty() { None } else { Some(serde_json::Value::Object(body)) }
    }

    fn from_view(v: &StrategyView) -> Self {
        Self {
            strategy: v.strategy_effective.clone(),
            enabled: v.enabled,
            w_rel: v.weight_reliability,
            w_spd: v.weight_speed,
            w_int: v.weight_intelligence,
            min_rel: v.min_reliability,
            penalty: v.penalty_scale,
        }
    }
}

/// 策略页 UI 状态。
///
/// 2026-11-12 用户要求「策略调整应该有几个模式，可以自由切换，是不同的组合，
/// 或则新命名策略」：新增 `presets` / `preset_name` / `active_preset` / `note`。
/// `Default` 手写（而非 derive），以便启动时读一次预设文件。
pub struct StrategyUi {
    /// None = 展示态；Some = 编辑态（页内卡片直改，对齐 freellmapi 的滑块面板形态）
    pub draft: Option<Draft>,
    /// 渠道（provider）筛选；None = 全部（下拉允许留空）
    pub provider: Option<String>,
    pub sort: SortKey,
    pub sort_asc: bool,
    /// 自定义预设（内置预设是 `preset_store::builtin_presets()`，不落盘）
    pub presets: Vec<Preset>,
    /// 「保存为」输入框
    pub preset_name: String,
    /// 当前草稿与哪个预设同值（高亮用）；手动改滑块后置 None
    pub active_preset: Option<String>,
    /// 行内操作回执（保存/删除预设的结果）
    pub note: Option<String>,
}

impl Default for StrategyUi {
    fn default() -> Self {
        Self {
            draft: None,
            provider: None,
            sort: SortKey::default(),
            sort_asc: false,
            presets: preset_store::load(&preset_store::store_path()),
            preset_name: String::new(),
            active_preset: None,
            note: None,
        }
    }
}

/// 落盘自定义预设；失败返回可展示的错误串（预设是便利功能，不 panic）
fn save_presets(presets: &[Preset]) -> Option<String> {
    preset_store::save(&preset_store::store_path(), presets)
        .err()
        .map(|e| i18n::tf("预设保存失败：{}", &[&e]))
}

impl StrategyUi {
    pub(crate) fn accept_refresh(&mut self, previous: Option<&StrategyView>, next: &StrategyView) {
        if previous.is_none_or(|old| Draft::from_view(old) != Draft::from_view(next)) {
            self.draft = None;
            self.active_preset = None;
        }
    }
    /// 点表头：同列切升降序，异列默认升序（数值列默认降序）
    fn toggle_sort(&mut self, key: SortKey) {
        let numeric = matches!(
            key,
            SortKey::Score | SortKey::Rel | SortKey::Spd | SortKey::Head | SortKey::Pen
        );
        self.sort_asc = if self.sort == key {
            !self.sort_asc
        } else {
            !numeric
        };
        self.sort = key;
    }
}

pub enum StrategyAction {
    None,
    Refresh,
    /// 应用调整（body 为 PUT /admin/routing/strategy 的请求体）
    Put(serde_json::Value),
}

fn pct(w: f64, total: f64) -> String {
    if total <= 0.0 {
        "0%".into()
    } else {
        format!("{:.0}%", (w / total) * 100.0)
    }
}

fn score_tone(v: f64) -> Tone {
    if v >= 0.5 { Tone::Success }
    else if v >= 0.2 { Tone::Warning }
    else { Tone::Error }
}

fn strategy_ghost(ui: &mut Ui, label: &str) -> egui::Response {
    let p = palette_for_ui(ui);
    ui.add(egui::Button::new(RichText::new(label).small().color(p.text_muted))
        .fill(Color32::TRANSPARENT).stroke(Stroke::NONE))
}

// The legacy axis widget's fixed light track is not safe in a scoped dark
// page. Keep its exact numeric formatter, slot geometry and spacing.
fn strategy_axis(ui: &mut Ui, value: f64, ink: Color32) {
    let p = palette_for_ui(ui);
    let v = value.clamp(0.0, 1.0) as f32;
    let text = format!("{v:.2}");
    let font = egui::FontId::proportional(11.0);
    let text_w = ui.painter().layout_no_wrap(text.clone(), font.clone(), p.text_muted).size().x;
    let gap = 6.0;
    let bar_w = (ui.available_width() - text_w - gap).max(8.0);
    no_spacing(ui);
    ui.horizontal(|ui| {
        no_spacing(ui);
        let (rect, _) = ui.allocate_exact_size(egui::vec2(bar_w, 16.0), Sense::hover());
        let track = egui::Rect::from_min_size(
            egui::pos2(rect.left(), rect.center().y - 3.0), egui::vec2(rect.width(), 6.0));
        ui.painter().rect_filled(track, 3.0, p.border);
        ui.painter().rect_filled(
            egui::Rect::from_min_size(track.min, egui::vec2(track.width() * v, 6.0)), 3.0, ink);
        ui.add_space(gap);
        ui.add(Label::new(RichText::new(text).font(font).color(p.text_muted)));
    });
}

// Reserve the existing fixed score columns and a useful model identity
// before widening the provider column. The table still uses its existing
// resizable columns; narrow layouts retain the original 92pt baseline.
fn strategy_provider_width(available: f32, measured: f32) -> f32 {
    let fixed = 44.0 + 70.0 + 4.0 * 100.0;
    let overhead = 7.0 * 8.0 + egui::style::ScrollStyle::solid().allocated_width() + 4.0;
    let cap = (available - fixed - overhead - 140.0).clamp(92.0, 220.0);
    measured.clamp(92.0, cap)
}

fn strategy_provider_measure(ui: &Ui, rows: &[&gateway::StrategyEntryView]) -> f32 {
    let longest = rows.iter().map(|e| e.provider.as_str())
        .max_by_key(|s| s.len()).unwrap_or("");
    let font = egui::TextStyle::Small.resolve(ui.style());
    let measured = ui.painter().layout_no_wrap(longest.to_owned(), font, Color32::WHITE).size().x;
    strategy_provider_width(ui.available_width(), (measured + 16.0).ceil())
}

fn strategy_provider_badge(ui: &mut Ui, provider: &str) {
    let p = palette_for_ui(ui);
    Frame::new().fill(p.secondary).corner_radius(6.0).inner_margin(Margin::symmetric(6, 2))
        .show(ui, |ui| {
            ui.add(Label::new(RichText::new(provider).small().color(p.text_muted)).truncate())
                .on_hover_text(provider);
        }).response.on_hover_text(provider);
}

/// 表头点击：见 `StrategyUi::toggle_sort`（已迁入网格表头）

pub fn show(
    ui: &mut Ui,
    strat: Option<&StrategyView>,
    loading: bool,
    err: Option<&String>,
    spui: &mut StrategyUi,
    fb: &mut FallbacksState,
    catalog: &[gateway::ModelView],
) -> (StrategyAction, FallbacksAction) {
    graphite::page(ui, |ui| show_surface(ui, strat, loading, err, spui, fb, catalog))
}

fn show_surface(
    ui: &mut Ui,
    strat: Option<&StrategyView>,
    loading: bool,
    err: Option<&String>,
    spui: &mut StrategyUi,
    fb: &mut FallbacksState,
    catalog: &[gateway::ModelView],
) -> (StrategyAction, FallbacksAction) {
    let palette = palette_for_ui(ui);
    let mut act = StrategyAction::None;
    let mut fb_act = FallbacksAction::None;
    // 借用隔离：应用/取消点击在闭包内置位，卡片段外统一改 spui.draft
    let mut staged: Option<serde_json::Value> = None;
    let mut cancel = false;
    Frame::new()
        .inner_margin(Margin {
            left: page_margin_x(ui),
            right: page_margin_x(ui),
            top: 14,
            bottom: 20,
            ..Default::default()
        })
        .show(ui, |ui| {
            // The bottom fallback editor belongs to this outer scroll area.
            // Make its scrollbar as discoverable as the nested score table.
            ui.style_mut().spacing.scroll = crate::theme::readable_solid_scroll();
            ScrollArea::vertical()
                .auto_shrink([false, false])
                .scroll_bar_visibility(ScrollBarVisibility::AlwaysVisible)
                .show(ui, |ui| {
                    skin::page_header(
                        ui,
                        i18n::t("策略"),
                        i18n::t("评分路由：同一模型的多个渠道谁先上，这里看、这里调"),
                        |ui| {
                            if skin::primary_button(ui, i18n::t("刷新")).clicked() {
                                act = StrategyAction::Refresh;
                            }
                        },
                    );

                    if let Some(e) = err {
                        skin::card(ui, |ui| {
                            surface::status(ui, e, Tone::Error);
                        });
                        fb_act = fallbacks_section(ui, fb, catalog);
                        return;
                    }
                    if loading && strat.is_none() {
                        skin::card(ui, |ui| {
                            skin::muted(ui, i18n::t("加载中…"));
                        });
                        fb_act = fallbacks_section(ui, fb, catalog);
                        return;
                    }
                    let Some(v) = strat else {
                        skin::card(ui, |ui| {
                            skin::muted(ui, i18n::t("暂无数据"));
                        });
                        fb_act = fallbacks_section(ui, fb, catalog);
                        return;
                    };

                    // ── 卡片 1：路由策略与权重 ─────────────────────────────
                    skin::card(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        skin::section_title(
                            ui,
                            i18n::t("路由策略与权重"),
                            i18n::t("网关确认运行态生效；落盘状态需单独确认，config.yaml 为缺省"),
                        );
                        ui.add_space(6.0);

                        if let Some(d) = &mut spui.draft {
                            // 编辑态：分段选择策略
                            // Preserve the runtime strategy on entry, including
                            // the Core default least_rate and future variants.
                            let choices = strategy_options(&d.strategy);
                            let active = choices.iter().position(|s| *s == d.strategy).unwrap_or(0);
                            let picked = skin::segmented(ui, &choices, active);
                            let selected = choices[picked].to_string();
                            d.strategy = selected;
                            ui.add_space(10.0);

                            // ── 2026-11-12 用户要求「策略调整应该有几个模式，可以自由切换，
                            //    是不同的组合，或则新命名策略」：预设行。
                            //    预设 = 一组评分参数的快捷方式，点一下只填滑块，**不落盘**；
                            //    真正生效仍要按「应用」→ PUT /admin/routing/strategy。
                            //    先收集点击结果再改状态，避免闭包内借用冲突（E0499/E0502）。
                            let mut apply: Option<Preset> = None;
                            let mut del: Option<usize> = None;
                            let custom_count = spui.presets.len();
                            let mut all: Vec<Preset> = spui.presets.clone();
                            all.extend(preset_store::builtin_presets());
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new(i18n::t("预设")).size(13.0).color(palette.text_muted));
                                for (i, p) in all.iter().enumerate() {
                                    let on = p.matches(
                                        d.w_rel, d.w_spd, d.w_int, d.min_rel, d.penalty,
                                    );
                                    let label = format!("{} {}", p.name, p.summary());
                                    if surface::chip(ui, &label, on).on_hover_text(p.tip()).clicked() {
                                        apply = Some(p.clone());
                                    }
                                    // 自定义预设可删；内置预设不给删除按钮
                                    if i < custom_count
                                        && strategy_ghost(ui, "×").on_hover_text(i18n::t("删除这个预设")).clicked()
                                    {
                                        del = Some(i);
                                    }
                                }
                            });
                            if let Some(p) = apply {
                                d.w_rel = p.w_rel;
                                d.w_spd = p.w_spd;
                                d.w_int = p.w_int;
                                d.min_rel = p.min_rel;
                                d.penalty = p.penalty;
                                spui.active_preset = Some(p.name);
                            }
                            if let Some(i) = del {
                                spui.presets.remove(i);
                                spui.note = Some(
                                    save_presets(&spui.presets)
                                        .unwrap_or_else(|| i18n::tf("已删除预设 #{}", &[&(i + 1)])),
                                );
                            }
                            ui.add_space(6.0);

                            // 三滑块权重（彼此独立，展示占比自动平衡至 100%）
                            let total = (d.w_rel + d.w_spd + d.w_int).max(1e-9);
                            // 手动改滑块 → 预设高亮失效（避免「预设还亮着」的假象）
                            let mut slider_changed = false;
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(i18n::t("稳定")).size(13.0));
                                if ui.add(egui::Slider::new(&mut d.w_rel, 0.0..=100.0).clamping(egui::SliderClamping::Edits)).changed() {
                                    slider_changed = true;
                                }
                                ui.label(RichText::new(pct(d.w_rel, total)).strong());
                            });
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(i18n::t("速度")).size(13.0));
                                if ui.add(egui::Slider::new(&mut d.w_spd, 0.0..=100.0).clamping(egui::SliderClamping::Edits)).changed() {
                                    slider_changed = true;
                                }
                                ui.label(RichText::new(pct(d.w_spd, total)).strong());
                            });
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(i18n::t("智能")).size(13.0));
                                if ui.add(egui::Slider::new(&mut d.w_int, 0.0..=100.0).clamping(egui::SliderClamping::Edits)).changed() {
                                    slider_changed = true;
                                }
                                ui.label(RichText::new(pct(d.w_int, total)).strong());
                            });
                            if slider_changed {
                                spui.active_preset = None;
                            }
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(i18n::t("可靠性门槛")).size(13.0));
                                ui.add(
                                    egui::Slider::new(&mut d.min_rel, 0.0..=0.5).clamping(egui::SliderClamping::Edits)
                                        .text(i18n::t("低于则该渠道不置顶")),
                                );
                            });
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(i18n::t("惩罚尺度")).size(13.0));
                                ui.add(
                                    egui::Slider::new(&mut d.penalty, 1.0..=100.0).clamping(egui::SliderClamping::Edits)
                                        .text(i18n::t("近24h错误数每达此值, 惩罚×1/e")),
                                );
                            });
                            ui.add_space(4.0);
                            ui.checkbox(&mut d.enabled, i18n::t("评分启用（关闭则完全退回配置顺序）"));
                            ui.add_space(8.0);

                            // ── 2026-11-12 用户要求「或则新命名策略」：把当前这组参数存成
                            //    自定义预设。只写控制台本地 presets.json，不碰网关配置。
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(i18n::t("保存为")).size(13.0).color(palette.text_muted));
                                ui.add(
                                    egui::TextEdit::singleline(&mut spui.preset_name)
                                        .desired_width(160.0)
                                        .hint_text(i18n::t("给这组参数起个名字")),
                                );
                                let name = spui.preset_name.trim().to_string();
                                if primary_button_enabled(ui, i18n::t("保存"), !name.is_empty()).clicked() {
                                    preset_store::upsert(
                                        &mut spui.presets,
                                        Preset {
                                            name: name.clone(),
                                            w_rel: d.w_rel,
                                            w_spd: d.w_spd,
                                            w_int: d.w_int,
                                            min_rel: d.min_rel,
                                            penalty: d.penalty,
                                        },
                                    );
                                    spui.note = Some(
                                        save_presets(&spui.presets)
                                            .unwrap_or_else(|| i18n::tf("已保存预设「{}」", &[&name])),
                                    );
                                    spui.preset_name.clear();
                                }
                                skin::muted(ui, i18n::t("预设只改这组参数，不落盘；点「应用」才生效"));
                            });
                            if let Some(n) = &spui.note {
                                skin::muted(ui, n);
                            }
                            ui.add_space(8.0);

                            ui.horizontal(|ui| {
                                let delta = d.delta(&Draft::from_view(v));
                                if ui.add_enabled_ui(!loading && delta.is_some(), |ui| skin::primary_button(ui, i18n::t("应用"))).inner.clicked() {
                                    staged = delta;
                                }
                                if strategy_ghost(ui, i18n::t("取消")).clicked() {
                                    cancel = true;
                                }
                                skin::muted(ui, i18n::t("滑块彼此独立, 占比会自动平衡至 100%"));
                            });
                        } else {
                            // 展示态：当前生效策略 + 权重占比 + 调整入口
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(i18n::t("当前生效：")).size(13.5));
                                ui.label(
                                    RichText::new(
                                        strategy_label(&v.strategy_effective).to_string(),
                                    )
                                    .strong()
                                    .size(13.5),
                                );
                                if v.strategy_config != v.strategy_effective {
                                    surface::badge(ui,
                                        &i18n::tf("config 缺省：{}", &[&strategy_label(&v.strategy_config)]), Tone::Neutral);
                                }
                                if !v.enabled {
                                    surface::badge(ui, i18n::t("评分未启用"), Tone::Warning);
                                }
                            });
                            ui.add_space(6.0);
                            let total =
                                (v.weight_reliability + v.weight_speed + v.weight_intelligence)
                                    .max(1e-9);
                            ui.horizontal(|ui| {
                                skin::muted(
                                    ui,
                                    &i18n::tf("权重  稳定 {} · 速度 {} · 智能 {}", &[&pct(v.weight_reliability, total), &pct(v.weight_speed, total), &pct(v.weight_intelligence, total)]),
                                );
                                skin::muted(
                                    ui,
                                    &i18n::tf(
                                        "· 门槛 {} · 惩罚尺度 {}",
                                        &[&format!("{:.2}", v.min_reliability), &format!("{:.0}", v.penalty_scale)],
                                    ),
                                );
                            });
                            ui.add_space(6.0);
                            if skin::outline_button(ui, i18n::t("调整")).clicked() {
                                spui.draft = Some(Draft::from_view(v));
                            }
                        }
                    });

                    // ── 卡片 2：评分榜 ────────────────────────────────────
                    skin::card(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        skin::section_title(
                            ui,
                            &i18n::tf("评分快照（{} 条）", &[&v.entries.len()]),
                            i18n::t("综合分 = 加权均值(可靠,速度,智能) × 配额余量 × 错误惩罚；每 60s 刷新"),
                        );
                        if v.entries.is_empty() {
                            skin::muted(ui, i18n::t("暂无评分数据——首次统计窗口（约 60s）后出现"));
                            return;
                        }

                        // ── 渠道下拉候选（全量，不受筛选影响）──
                        let mut providers: Vec<String> =
                            v.entries.iter().map(|e| e.provider.clone()).collect();
                        providers.sort();
                        providers.dedup();
                        if let Some(p) = &spui.provider {
                            if !providers.contains(p) {
                                spui.provider = None;
                            }
                        }

                        // ── 筛选行 ──
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            surface::select_opt(
                                ui,
                                "strategy_provider_filter",
                                168.0,
                                &mut spui.provider,
                                &providers,
                                i18n::t("全部渠道"),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                skin::muted(
                                    ui,
                                    &i18n::tf("{} 个渠道 · 共 {} 条", &[&providers.len(), &v.entries.len()]),
                                );
                            });
                        });
                        ui.add_space(6.0);

                        // ── 可见行 ──
                        let mut rows: Vec<&crate::gateway::StrategyEntryView> = v
                            .entries
                            .iter()
                            .filter(|e| match &spui.provider {
                                Some(p) => &e.provider == p,
                                None => true,
                            })
                            .collect();

                        rows.sort_by(|a, b| {
                            let ord = match spui.sort {
                                SortKey::Model => a.model.cmp(&b.model),
                                SortKey::Provider => a
                                    .provider
                                    .cmp(&b.provider)
                                    .then_with(|| a.model.cmp(&b.model)),
                                SortKey::Score => a
                                    .score
                                    .partial_cmp(&b.score)
                                    .unwrap_or(std::cmp::Ordering::Equal),
                                SortKey::Rel => a
                                    .reliability
                                    .partial_cmp(&b.reliability)
                                    .unwrap_or(std::cmp::Ordering::Equal),
                                SortKey::Spd => a
                                    .speed
                                    .partial_cmp(&b.speed)
                                    .unwrap_or(std::cmp::Ordering::Equal),
                                SortKey::Head => a
                                    .headroom
                                    .partial_cmp(&b.headroom)
                                    .unwrap_or(std::cmp::Ordering::Equal),
                                SortKey::Pen => a
                                    .penalty
                                    .partial_cmp(&b.penalty)
                                    .unwrap_or(std::cmp::Ordering::Equal),
                                SortKey::Idx => std::cmp::Ordering::Equal,
                            };
                            if spui.sort_asc {
                                ord
                            } else {
                                ord.reverse()
                            }
                        });

                        if rows.is_empty() {
                            surface::empty_state(ui, i18n::t("该渠道没有评分条目"), i18n::t("把渠道下拉切回「全部」"));
                            return;
                        }

                        // ── 列：egui_extras::TableBuilder —— 首列吃剩余宽度，其余按内容量宽 ──
                        let header_h = ui.spacing().interact_size.y + 8.0;
                        // 每项 (标签, 排序键, 是否可排序)
                        let cols: [(&str, SortKey, bool); 8] = [
                            (i18n::t("序号"), SortKey::Idx, false),
                            (i18n::t("模型"), SortKey::Model, true),
                            (i18n::t("渠道"), SortKey::Provider, true),
                            (i18n::t("综合分"), SortKey::Score, true),
                            (i18n::t("可靠"), SortKey::Rel, true),
                            (i18n::t("速度"), SortKey::Spd, true),
                            (i18n::t("余量"), SortKey::Head, true),
                            (i18n::t("惩罚"), SortKey::Pen, true),
                        ];
                        let sort_idx = cols.iter().position(|(_, k, _)| *k == spui.sort);
                        let sort_asc = spui.sort_asc;

                        // 列宽：`egui_extras::Column` 直接描述 —— 序号窄、模型吃剩余宽度、其余按内容量
                        // 不写死像素；所有列可拖
                        let provider_width = strategy_provider_measure(ui, &rows);
                        let cols_w: [Column; 8] = [
                            Column::initial(44.0), // 序号
                            Column::remainder(), // 模型 —— 吃剩余宽度
                            Column::initial(provider_width), // 渠道
                            Column::initial(70.0), // 综合分
                            Column::initial(100.0), // 可靠
                            Column::initial(100.0), // 速度
                            Column::initial(100.0), // 余量
                            Column::initial(100.0), // 惩罚
                        ];

                        // Changed width bucket gets fresh measured column state;
                        // user resizing is preserved within the same bucket.
                        let table_id = format!("strategy_table_provider_v1|{:.0}", provider_width);
                        let table = crate::widgets::compact_data_table(ui, &table_id, &cols_w, ROW_H, rows.len(), 420.0)
                            .sense(Sense::click());

                        let mut sort_clicked: Option<SortKey> = None;
                        let table = table.header(header_h, |mut header| {
                            for (i, (label, _, sortable)) in cols.iter().enumerate() {
                                let arrow = match sort_idx {
                                    Some(s) if s == i => {
                                        if sort_asc {
                                            " ↑"
                                        } else {
                                            " ↓"
                                        }
                                    }
                                    _ => "",
                                };
                                let text = RichText::new(format!("{label}{arrow}"))
                                    .size(11.5)
                                    .color(if sort_idx == Some(i) {
                                        palette.text
                                    } else {
                                        palette.text_muted
                                    });
                                let (_, resp) = header.col(|ui| {
                                    let r = ui.max_rect();
                                    ui.painter().hline(
                                        r.x_range(),
                                        r.bottom() - 0.5,
                                        Stroke::new(1.0_f32, palette.border),
                                    );
                                    ui.label(text);
                                });
                                if *sortable && resp.clicked() {
                                    sort_clicked = Some(cols[i].1);
                                }
                            }
                        });

                        table.body(|body| {
                            body.rows(ROW_H, rows.len(), |mut row| {
                                let i = row.index();
                                let e = rows[i];
                                row.col(|ui| {
                                    // 动态序号：跟随当前筛选 + 排序后的行号（1 起）
                                    ui.label(
                                        RichText::new(format!("{}", i + 1))
                                            .size(11.0)
                                            .color(palette.text_muted),
                                    );
                                });
                                row.col(|ui| {
                                    ui.add(
                                        Label::new(RichText::new(&e.model).size(12.5).color(palette.text))
                                            .truncate(),
                                    ).on_hover_text(&e.model);
                                });
                                row.col(|ui| strategy_provider_badge(ui, &e.provider));
                                row.col(|ui| {
                                    surface::status(ui, &format!("{:.3}", e.score), score_tone(e.score))
                                });
                                row.col(|ui| strategy_axis(ui, e.reliability, palette.green));
                                row.col(|ui| strategy_axis(ui, e.speed, palette.green));
                                row.col(|ui| strategy_axis(ui, e.headroom, palette.green));
                                row.col(|ui| strategy_axis(ui, e.penalty, palette.amber));
                            });
                        });

                        if let Some(k) = sort_clicked {
                            spui.toggle_sort(k);
                        }
                    });

                    // ㉖ 兜底规则区：放在页面自身滚动区内，随页面一起滚动
                    fb_act = fallbacks_section(ui, fb, catalog);
                });
        });
    if cancel {
        spui.draft = None;
    }
    if !cancel && !loading && err.is_none() {
        if let Some(body) = staged {
            spui.draft = None;
            act = StrategyAction::Put(body);
        }
    }
    (act, fb_act)
}


// ── ㉖ 兜底模型规则（可视化配置）──────────────────────────────────────
// 数据源：GET /admin/routing/fallbacks（网关运行态唯一事实源）；保存走
// PUT 同端点——整表替换、热生效+落盘。候选是否真正生效由网关放行闸裁决
// （未放行候选不会进链，这里如实展示，不做预判）。
//
// 全部字段从网关模型目录选取（GET /admin/models 的 model+provider 组合），
// 不手输——避免拼写错误造成i18n::t("看起来配了其实没生效")。若目录里暂时没有该值，
// 下拉框仍会显示当前值（不丢数据），只是列表里选不到。

/// 单条规则：触发模型 → 有序候选链
#[derive(Clone, Default)]
pub struct FallbackRow {
    pub trigger: String,
    pub chain: Vec<gateway::FallbackAlias>,
}

/// Locally retained candidate; only active candidates are sent to the gateway.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct SuspendedCandidate {
    trigger: String,
    alias: gateway::FallbackAlias,
    position: usize,
}

/// 兜底规则编辑态
#[derive(Default)]
pub struct FallbacksState {
    pub rows: Vec<FallbackRow>,
    pub loaded: bool,
    pub loading: bool,
    pub saving: bool,
    pub last_attempt: Option<std::time::Instant>,
    pub err: Option<String>,
    pub saved: Option<String>,
    suspended: Vec<SuspendedCandidate>,
    archive_path: Option<std::path::PathBuf>,
    archive_error: Option<String>,
}

impl FallbacksState {
    pub fn load_archive(&mut self, base: &str) {
        let path = crate::kernel::store::settings::path().with_file_name(format!(
            "fallback-suspended-{}.json", crate::config_io::key_fingerprint(base)
        ));
        if self.archive_path.as_ref() == Some(&path) { return; }
        self.archive_path = Some(path.clone());
        self.suspended.clear();
        self.archive_error = None;
        match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice(&bytes) {
                Ok(rows) => self.suspended = rows,
                Err(e) => self.archive_error = Some(format!("Invalid suspended fallback archive: {e}")),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {},
            Err(e) => self.archive_error = Some(e.to_string()),
        }
    }

    fn write_archive(&self, rows: &[SuspendedCandidate]) -> Result<(), String> {
        if let Some(e) = &self.archive_error { return Err(e.clone()); }
        let path = self.archive_path.as_ref().ok_or("Missing fallback archive path")?;
        let tmp = path.with_extension("tmp");
        let bytes = serde_json::to_vec_pretty(rows).map_err(|e| e.to_string())?;
        std::fs::write(&tmp, bytes).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, path).map_err(|e| e.to_string())
    }

    fn is_active(&self, item: &SuspendedCandidate) -> bool {
        self.rows.iter().any(|r| r.trigger == item.trigger &&
            r.chain.iter().any(|a| a.model == item.alias.model))
    }

    // Called only after a successful GET, never for an optimistic UI edit.
    pub fn reconcile_archive(&mut self) {
        let retained: Vec<_> = self.suspended.iter().filter(|a| !self.is_active(a)).cloned().collect();
        if retained.len() != self.suspended.len() {
            match self.write_archive(&retained) {
                Ok(()) => self.suspended = retained,
                Err(e) => self.archive_error = Some(e),
            }
        }
    }
}

pub enum FallbacksAction {
    None,
    Load,
    Save,
}

/// 目录索引：触发候选（全部模型名）与 渠道→模型 映射
fn catalog_index(catalog: &[gateway::ModelView]) -> (Vec<String>, Vec<String>, Vec<(String, Vec<String>)>) {
    // 只收录「已启用」的模型：放行闸在链构建期就会过滤未启用候选，
    // 把它们列出来只会让人误以为配了就走，实际永远进不了链。
    let enabled: Vec<&gateway::ModelView> = catalog.iter().filter(|m| m.enabled).collect();
    let mut models: Vec<String> = enabled.iter().map(|m| m.model.clone()).collect();
    models.sort();
    models.dedup();

    let mut providers: Vec<String> = enabled.iter().map(|m| m.provider.clone()).collect();
    providers.sort();
    providers.dedup();

    let mut by_provider: Vec<(String, Vec<String>)> = Vec::new();
    for p in &providers {
        let mut ms: Vec<String> = enabled
            .iter()
            .filter(|m| &m.provider == p)
            .map(|m| m.model.clone())
            .collect();
        ms.sort();
        ms.dedup();
        by_provider.push((p.clone(), ms));
    }
    (models, providers, by_provider)
}

/// 规则里存的值是否仍在「已启用」清单内（用于标红提示，不静默删数据）
fn is_enabled(catalog: &[gateway::ModelView], provider: &str, model: &str) -> bool {
    catalog
        .iter()
        .any(|m| m.enabled && m.provider == provider && m.model == model)
}

/// 下拉：模型列表（带滚动，避免几百条撑爆）
fn model_combo(ui: &mut Ui, id: &str, cur: &mut String, models: &[String], width: f32, hint: &str) {
    let palette = palette_for_ui(ui);
    let label = if cur.is_empty() { hint.to_string() } else { cur.clone() };
    egui::ComboBox::from_id_salt(id)
        .width(width)
        .selected_text(RichText::new(label).size(11.5).color(palette.text))
        .show_ui(ui, |ui| {
            ui.set_min_width(width.max(200.0));
            egui::ScrollArea::vertical()
                .max_height(260.0)
                .show(ui, |ui| {
                    for m in models {
                        if surface::choice(ui, cur == m, m).clicked() {
                            *cur = m.clone();
                        }
                    }
                });
        });
}

/// 兜底规则区（策略页底部）。返回动作，由 main 触发网络请求。
pub fn fallbacks_section(
    ui: &mut Ui,
    st: &mut FallbacksState,
    catalog: &[gateway::ModelView],
) -> FallbacksAction {
    let palette = palette_for_ui(ui);
    let mut act = FallbacksAction::None;
    let (all_models, providers, by_provider) = catalog_index(catalog);
    ui.add_space(10.0);
    skin::section_title(
        ui,
        i18n::t("兜底模型规则"),
        i18n::t("主模型全渠道失败后按顺序换模型；候选只从「已启用」模型里选，未启用不会生效（不会绕过白名单）"),
    );
    skin::section_card(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            if ui.add_enabled(!st.loading && !st.saving, egui::Button::new(i18n::t("重新加载"))).clicked() {
                act = FallbacksAction::Load;
            }
            if ui.add_enabled(st.loaded && !st.loading && !st.saving, egui::Button::new(i18n::t("保存规则"))).clicked() {
                act = FallbacksAction::Save;
            }
            if st.loading || st.saving {
                ui.spinner();
                ui.label(RichText::new(if st.saving { i18n::t("保存中…") } else { i18n::t("加载中…") }).color(palette.text_muted));
            }
            if let Some(e) = &st.err {
                ui.label(RichText::new(e).color(palette.red));
            }
            if let Some(s) = &st.saved {
                ui.label(RichText::new(s).color(palette.green));
            }
            if catalog.is_empty() {
                ui.label(RichText::new(i18n::t("（模型目录未就绪，稍后重试）")).color(palette.text_muted));
            }
        });
        ui.add_space(6.0);

        if !st.loaded || st.loading || st.saving {
            if !st.loaded && !st.loading { ui.label(i18n::t("请先成功加载现有规则，再编辑或保存。")); }
            return;
        }
        if st.rows.is_empty() {
            ui.label(
                RichText::new(i18n::t("尚未配置兜底规则（点「重新加载」从网关读取，或「添加规则」）"))
                    .color(palette.text_muted),
            );
        }

        // 删除/添加/拖拽移动延后统一执行（避免借用冲突）
        let mut remove_row: Option<usize> = None;
        let mut remove_cand: Option<(usize, usize)> = None;
        let mut suspend_cand: Option<(usize, usize)> = None;
        let mut add_cand: Option<usize> = None;
        let mut move_row: Option<(usize, usize)> = None; // (from_rule, insert_at)
        let mut move_cand: Option<((usize, usize), (usize, usize))> = None; // ((from_rule,from_cand),(to_rule,insert_at))

        for (i, row) in st.rows.iter_mut().enumerate() {
            let card = Frame::new()
                .fill(palette.bg)
                .stroke(Stroke::new(1.0_f32, palette.border))
                .corner_radius(8.0)
                .inner_margin(Margin::symmetric(10, 8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let rule_w = ui.available_width();
                    ui.horizontal_wrapped(|ui| {
                        // ㉗ 规则顺序拖拽把手（egui 官方 dnd 模式，payload=规则下标）
                        let rule_grip = ui
                            .dnd_drag_source(Id::new(("fb_rule_src", i)), i, |ui| {
                                ui.label(
                                    RichText::new(ph::DOTS_SIX_VERTICAL)
                                        .size(12.0)
                                        .color(palette.text_muted),
                                )
                                .on_hover_text(i18n::t("拖拽排序"));
                            })
                            .response;
                        if rule_grip.dragged() {
                            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
                        }
                        ui.label(RichText::new(i18n::t("触发模型")).color(palette.text_muted));
                        model_combo(
                            ui,
                            &format!("fb_trigger_{i}"),
                            &mut row.trigger,
                            &all_models,
                            (rule_w * 0.46).clamp(150.0, 500.0),
                            i18n::t("选择触发模型"),
                        );
                        if !row.trigger.is_empty()
                            && !all_models.iter().any(|m| m == &row.trigger)
                        {
                            ui.label(RichText::new(i18n::t("未启用")).size(11.0).color(palette.red));
                        }
                        ui.label(RichText::new("→").color(palette.text_muted));
                        if ui.small_button(i18n::t("删除规则")).clicked() {
                            remove_row = Some(i);
                        }
                    });
                    ui.add_space(3.0);
                    for (j, cand) in row.chain.iter_mut().enumerate() {
                        let cand_row = ui.horizontal(|ui| {
                            // ㉗ 候选顺序拖拽把手（payload=(规则下标,候选下标)，仅同规则内移动）
                            let grip = ui
                                .dnd_drag_source(Id::new(("fb_cand_src", i, j)), (i, j), |ui| {
                                    ui.label(
                                        RichText::new(ph::DOTS_SIX_VERTICAL)
                                            .size(11.0)
                                            .color(palette.text_muted),
                                    )
                                    .on_hover_text(i18n::t("拖拽排序"));
                                })
                                .response;
                            if grip.dragged() {
                                ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
                            }
                            ui.label(RichText::new(format!("#{}", j + 1)).color(palette.text_muted));
                            // 渠道
                            egui::ComboBox::from_id_salt(format!("fb_prov_{i}_{j}"))
                                .width((rule_w * 0.22).clamp(100.0, 220.0))
                                .selected_text(
                                    RichText::new(if cand.provider.is_empty() {
                                        i18n::t("选择渠道").to_string()
                                    } else {
                                        cand.provider.clone()
                                    })
                                    .size(11.5)
                                    .color(palette.text),
                                )
                                .show_ui(ui, |ui| {
                                    ui.set_min_width(200.0);
                                    for p in &providers {
                                        if surface::choice(ui, &cand.provider == p, p).clicked() {
                                            cand.provider = p.clone();
                                            // 换渠道后旧模型多半不属于该渠道，清空待重选
                                            cand.model.clear();
                                        }
                                    }
                                });
                            // 模型（仅该渠道的模型）
                            let mut cur_model = cand.model.clone();
                            let ms: Vec<String> = by_provider
                                .iter()
                                .find(|(p, _)| p == &cand.provider)
                                .map(|(_, ms)| ms.clone())
                                .unwrap_or_default();
                            model_combo(
                                ui,
                                &format!("fb_model_{i}_{j}"),
                                &mut cur_model,
                                &ms,
                                (rule_w * 0.46).clamp(150.0, 520.0),
                                if cand.provider.is_empty() {
                                    i18n::t("先选渠道")
                                } else {
                                    i18n::t("选择模型")
                                },
                            );
                            // 选中的模型写回（渠道未选时保持原值不清空）
                            if !cand.provider.is_empty() {
                                cand.model = cur_model;
                            }
                            if !cand.provider.is_empty()
                                && !cand.model.is_empty()
                                && !is_enabled(catalog, &cand.provider, &cand.model)
                            {
                                ui.label(RichText::new(i18n::t("未启用")).size(11.0).color(palette.red));
                            }
                            if ui.add_enabled(st.archive_error.is_none() && st.archive_path.is_some()
                                && !row.trigger.is_empty() && !cand.model.is_empty(),
                                egui::Button::new(i18n::t("停用")).small()).clicked() {
                                suspend_cand = Some((i, j));
                            }
                            if ui
                                .small_button(RichText::new(ph::X).size(12.0))
                                .on_hover_text(i18n::t("删除该候选"))
                                .clicked()
                            {
                                remove_cand = Some((i, j));
                            }
                        });
                        // 候选放置检测：插入线 + 释放移动（仅同规则内候选）
                        if let (Some(pointer), Some(_)) = (
                            ui.input(|i| i.pointer.interact_pos()),
                            cand_row.response.dnd_hover_payload::<(usize, usize)>(),
                        ) {
                            let rect = cand_row.response.rect;
                            let stroke = Stroke::new(2.0_f32, palette.blue);
                            let insert_at = if pointer.y < rect.center().y {
                                ui.painter().hline(rect.x_range(), rect.top(), stroke);
                                j
                            } else {
                                ui.painter().hline(rect.x_range(), rect.bottom(), stroke);
                                j + 1
                            };
                            if let Some(from) =
                                cand_row.response.dnd_release_payload::<(usize, usize)>()
                            {
                                move_cand = Some((*from, (i, insert_at)));
                            }
                        }
                    }
                    ui.horizontal(|ui| {
                        ui.add_space(28.0);
                        if ui.small_button(i18n::t("+ 候选")).clicked() {
                            add_cand = Some(i);
                        }
                    });
                });
            // 规则放置检测（egui 官方模式：悬停画插入线，释放执行移动）
            if let (Some(pointer), Some(_)) = (
                ui.input(|i| i.pointer.interact_pos()),
                card.response.dnd_hover_payload::<usize>(),
            ) {
                let rect = card.response.rect;
                let stroke = Stroke::new(2.0_f32, palette.blue);
                let insert_at = if pointer.y < rect.center().y {
                    ui.painter().hline(rect.x_range(), rect.top(), stroke);
                    i
                } else {
                    ui.painter().hline(rect.x_range(), rect.bottom(), stroke);
                    i + 1
                };
                if let Some(from) = card.response.dnd_release_payload::<usize>() {
                    move_row = Some((*from, insert_at));
                }
            }
            ui.add_space(4.0);
        }

        if let Some((i, j)) = suspend_cand {
            let item = SuspendedCandidate {
                trigger: st.rows[i].trigger.clone(),
                alias: st.rows[i].chain[j].clone(),
                position: j,
            };
            let mut archive = st.suspended.clone();
            archive.retain(|a| a.trigger != item.trigger || a.alias.model != item.alias.model);
            archive.push(item);
            match st.write_archive(&archive) {
                Ok(()) => {
                    st.suspended = archive;
                    remove_cand = Some((i, j));
                }
                Err(e) => { st.err = Some(e); return; }
            }
        }

        if let Some((i, j)) = remove_cand {
            if let Some(row) = st.rows.get_mut(i) {
                if j < row.chain.len() {
                    row.chain.remove(j);
                    // The gateway omits empty chains; removing the last candidate
                    // must remove the entire rule rather than submit an invalid draft.
                    if row.chain.is_empty() {
                        st.rows.remove(i);
                    }
                    st.saved = None;
                    act = FallbacksAction::Save;
                    return;
                }
            }
        }
        if let Some(i) = remove_row {
            st.rows.remove(i);
            st.saved = None;
            act = FallbacksAction::Save;
            return;
        }
        // 拖拽移动（remove 后按插入点回填；落到原位则原样放回）
        if let Some(((si, sj), (di, at))) = move_cand {
            if si == di {
                if let Some(row) = st.rows.get_mut(di) {
                    if sj < row.chain.len() {
                        let item = row.chain.remove(sj);
                        let mut k = at;
                        if sj < k {
                            k -= 1;
                        }
                        row.chain.insert(k, item);
                    }
                }
            }
        }
        if let Some((si, at)) = move_row {
            if si < st.rows.len() {
                let rule = st.rows.remove(si);
                let mut k = at;
                if si < k {
                    k -= 1;
                }
                st.rows.insert(k, rule);
            }
        }
        if let Some(i) = add_cand {
            if let Some(row) = st.rows.get_mut(i) {
                row.chain.push(gateway::FallbackAlias {
                    provider: String::new(),
                    model: String::new(),
                });
            }
        }

        ui.add_space(4.0);
        if let Some(e) = &st.archive_error {
            ui.label(RichText::new(e).color(palette.red));
        }
        let mut restore = None;
        let mut forget = None;
        for (idx, item) in st.suspended.iter().enumerate() {
            if st.is_active(item) { continue; }
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(i18n::t("已停用")).color(palette.text_muted));
                ui.label(format!("{} → {}/{}", item.trigger, item.alias.provider, item.alias.model));
                if ui.small_button(i18n::t("启用")).clicked() { restore = Some(idx); }
                if ui.small_button(i18n::t("删除")).clicked() { forget = Some(idx); }
            });
        }
        if let Some(idx) = forget {
            let mut archive = st.suspended.clone();
            archive.remove(idx);
            match st.write_archive(&archive) {
                Ok(()) => st.suspended = archive,
                Err(e) => st.err = Some(e),
            }
        }
        if let Some(idx) = restore {
            let item = st.suspended[idx].clone();
            if let Some(row) = st.rows.iter_mut().find(|r| r.trigger == item.trigger) {
                let pos = item.position.min(row.chain.len());
                row.chain.insert(pos, item.alias);
            } else {
                st.rows.push(FallbackRow { trigger: item.trigger, chain: vec![item.alias] });
            }
            st.saved = None;
            act = FallbacksAction::Save;
            return;
        }
        if ui.button(i18n::t("+ 添加规则")).clicked() {
            st.rows.push(FallbackRow {
                trigger: String::new(),
                chain: vec![gateway::FallbackAlias {
                    provider: String::new(),
                    model: String::new(),
                }],
            });
        }
    });
    act
}


#[cfg(test)]
mod scoped_strategy_theme_tests {
    use super::*;
    use crate::widgets::surface_paint_test_support as paint;

    #[test]
    fn strategy_delta_does_not_pin_inherited_or_unchanged_fields() {
        let mut v = StrategyView { strategy_effective: "least_rate".into(), strategy_config: "least_rate".into(),
            enabled: true, weight_reliability: 50.0, weight_speed: 25.0, weight_intelligence: 25.0,
            min_reliability: 0.1, penalty_scale: 20.0, entries: Vec::new() };
        let baseline = Draft::from_view(&v);
        let mut d = Draft::from_view(&v);
        assert_eq!(d.delta(&baseline), None);
        d.w_rel = 60.0;
        assert_eq!(d.delta(&baseline), Some(serde_json::json!({"scoring":{"weight_reliability":60.0}})));
        d.w_rel = baseline.w_rel;
        d.strategy = "round_robin".into();
        assert_eq!(d.delta(&baseline), Some(serde_json::json!({"strategy":"round_robin"})));
        let mut state = StrategyUi { draft: Some(d), provider: None, sort: SortKey::Score, sort_asc: false,
            presets: Vec::new(), preset_name: String::new(), active_preset: None, note: None };
        let old = StrategyView { strategy_effective: v.strategy_effective.clone(), strategy_config: v.strategy_config.clone(),
            enabled: v.enabled, weight_reliability: v.weight_reliability, weight_speed: v.weight_speed,
            weight_intelligence: v.weight_intelligence, min_reliability: v.min_reliability,
            penalty_scale: v.penalty_scale, entries: Vec::new() };
        state.accept_refresh(Some(&old), &v);
        assert!(state.draft.is_some());
        v.weight_speed = 30.0;
        state.accept_refresh(Some(&old), &v);
        assert!(state.draft.is_none());
    }

    #[test]
    fn provider_width_preserves_narrow_layout_and_uses_wide_identity_room() {
        assert_eq!(strategy_provider_width(740.0, 200.0), 92.0);
        assert_eq!(strategy_provider_width(1600.0, 48.0), 92.0);
        assert_eq!(strategy_provider_width(1600.0, 180.0), 180.0);
        assert_eq!(strategy_provider_width(1600.0, 1000.0), 220.0);
    }

    #[test]
    fn strategy_dense_short_window_reaches_fallback_editor_with_outer_wheel() {
        use crate::dashboard_page::compact_layout_test_support as layout;
        for dark in [false, true] {
            let ctx = paint::context(dark);
            let mut spui = StrategyUi {
                draft: None, provider: None, sort: SortKey::Score, sort_asc: false,
                presets: Vec::new(), preset_name: String::new(), active_preset: None, note: None,
            };
            let mut fb = FallbacksState { loaded: true, rows: vec![FallbackRow {
                trigger: "fixture-trigger".into(), chain: vec![gateway::FallbackAlias {
                    provider: "fixture-p".into(), model: "fixture-target".into()
                }],
            }], ..Default::default() };
            let catalog = vec![
                gateway::ModelView { provider: "fixture-p".into(), model: "fixture-trigger".into(),
                    enabled: true, ..Default::default() },
                gateway::ModelView { provider: "fixture-p".into(), model: "fixture-target".into(),
                    enabled: true, ..Default::default() },
            ];
            let v = StrategyView {
                strategy_effective: "scored".into(), strategy_config: "scored".into(), enabled: true,
                weight_reliability: 0.5, weight_speed: 0.3, weight_intelligence: 0.2,
                min_reliability: 0.1, penalty_scale: 100.0,
                entries: (0..36).map(|n| gateway::StrategyEntryView {
                    provider: "fixture-long-channel-identity".into(),
                    model: format!("fixture/model-{n:02}"), score: 0.6,
                    reliability: 0.7, speed: 0.6, headroom: 0.5, penalty: 0.8,
                    ..Default::default()
                }).collect(),
            };
            let mut render = |events| ctx.run_ui(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 560.0))),
                events, ..Default::default()
            }, |ui| {
                let (a, f) = show(ui, Some(&v), false, None, &mut spui, &mut fb, &catalog);
                assert!(matches!(a, StrategyAction::None) && matches!(f, FallbacksAction::None));
            });
            let _ = render(Vec::new());
            let initial = render(Vec::new());
            // Pointer on the outer strategy card, not the nested scrolling table.
            let start = layout::text(&initial.shapes, i18n::t("路由策略与权重")).center();
            let wheel = |phase,delta| egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point, delta, phase, modifiers: egui::Modifiers::NONE,
            };
            let _ = render(vec![egui::Event::PointerMoved(start),
                wheel(egui::TouchPhase::Start, egui::Vec2::ZERO),
                wheel(egui::TouchPhase::Move, egui::vec2(0.0, -2000.0))]);
            let _ = render(vec![wheel(egui::TouchPhase::End, egui::Vec2::ZERO)]);
            let tail = render(Vec::new());
            layout::text(&tail.shapes, i18n::t("+ 添加规则"));
            assert_eq!(fb.rows.len(), 1);
            assert_eq!(fb.rows[0].trigger, "fixture-trigger");
            assert_eq!(fb.rows[0].chain[0].model, "fixture-target");
        }
    }

    #[test]
    fn strategy_scoped_theme_paints_score_axes_and_disabled_fallback_without_mutation() {
        for dark in [false,true] {
            for width in [1600.0,900.0] {
                for count in [1usize,24] {
                    let ctx=paint::context(dark);
                    let p=graphite::palette(&ctx);
                    let mut spui=StrategyUi{draft:None,provider:None,sort:SortKey::Score,sort_asc:false,
                        presets:Vec::new(),preset_name:String::new(),active_preset:None,note:None};
                    let mut fb=FallbacksState{loaded:true,rows:vec![FallbackRow{
                        trigger:"trigger-model".into(),chain:vec![gateway::FallbackAlias{
                            provider:"fixture-p".into(),model:"missing-model".into()}]}],..Default::default()};
                    let catalog=vec![gateway::ModelView{provider:"fixture-p".into(),model:"trigger-model".into(),
                        enabled:true,..Default::default()}];
                    let v=StrategyView{strategy_effective:"scored".into(),strategy_config:"round_robin".into(),
                        enabled:false,weight_reliability:0.5,weight_speed:0.3,weight_intelligence:0.2,
                        min_reliability:0.1,penalty_scale:100.0,
                        entries:(0..count).map(|n| gateway::StrategyEntryView{
                            provider:if n==0 {"fixture-long-channel-identity".into()} else {format!("score-p-{n:02}")},
                            model:format!("score-m-{n:02}"),
                            score:if n==0 {0.901} else {0.1},reliability:0.12,speed:0.34,
                            headroom:0.56,penalty:0.78,..Default::default()}).collect()};
                    let mut render=||ctx.run_ui(egui::RawInput{
                        screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(width,1600.0))),
                        ..Default::default()
                    },|ui| {
                        let before=graphite::is_graphite_ui(ui);
                        let (action,fb_action)=show(ui,Some(&v),false,None,&mut spui,&mut fb,&catalog);
                        assert!(matches!(action,StrategyAction::None) && matches!(fb_action,FallbacksAction::None));
                        assert_eq!(graphite::is_graphite_ui(ui),before);
                    });
                    let _=render();
                    let frame=render();
                    paint::assert_fill(&frame.shapes,p.bg);
                    paint::assert_fill(&frame.shapes,p.card);
                    paint::assert_ink(&frame.shapes,i18n::t("策略"),p.text);
                    paint::assert_ink(&frame.shapes,i18n::t("刷新"),p.on_accent);
                    if width >= 1600.0 {
                        crate::dashboard_page::compact_layout_test_support::text(&frame.shapes, "fixture-long-channel-identity");
                    }
                    paint::assert_ink(&frame.shapes,i18n::t("评分未启用"),p.amber);
                    paint::assert_ink(&frame.shapes,"0.901",p.green);
                    paint::assert_ink(&frame.shapes,"0.12",p.text_muted);
                    paint::assert_ink(&frame.shapes,"missing-model",p.text);
                    paint::assert_ink(&frame.shapes,i18n::t("未启用"),p.red);
                    assert_eq!(fb.rows.len(),1);
                    assert_eq!(fb.rows[0].trigger,"trigger-model");
                    assert_eq!(fb.rows[0].chain[0].provider,"fixture-p");
                    assert_eq!(fb.rows[0].chain[0].model,"missing-model");
                }
            }
        }
    }
}

#[cfg(test)]
#[test]
fn strategy_editor_preserves_current_core_default_and_other_variants() {
    for current in ["least_rate", "random", "conditional", "future_strategy"] {
        let choices = strategy_options(current);
        assert_eq!(choices.iter().filter(|v| **v == current).count(), 1);
        assert!(!strategy_label(current).is_empty());
    }
}
