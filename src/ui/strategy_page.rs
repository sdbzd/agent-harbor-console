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
use crate::theme::*;
use crate::widgets::*;
use egui::containers::scroll_area::ScrollBarVisibility;
use egui::ScrollArea;
use egui::{Align, Color32, CursorIcon, Frame, Id, Label, Layout, Margin, RichText, Sense, Stroke, Ui};
use egui_extras::Column;
use egui_phosphor::regular as ph;

/// 策略候选（与网关 RoutingStrategy 的 snake_case 对应的常用四档）
const STRATEGIES: [&str; 4] = ["scored", "least_failed", "round_robin", "priority"];

const ROW_H: f32 = 30.0;

pub fn strategy_label(s: &str) -> &'static str {
    match s {
        "scored" => i18n::t("评分（scored）"),
        "least_failed" => i18n::t("最少失败（least_failed）"),
        "round_robin" => i18n::t("轮询（round_robin）"),
        "priority" => i18n::t("优先级（priority）"),
        _ => "",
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

fn score_color(v: f64) -> Color32 {
    if v >= 0.5 {
        GREEN
    } else if v >= 0.2 {
        AMBER
    } else {
        RED
    }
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
            ScrollArea::vertical()
                .auto_shrink([false, false])
                .scroll_bar_visibility(ScrollBarVisibility::AlwaysVisible)
                .show(ui, |ui| {
                    page_header(
                        ui,
                        i18n::t("策略"),
                        i18n::t("评分路由：同一模型的多个渠道谁先上，这里看、这里调"),
                        |ui| {
                            if ghost(ui, i18n::t("刷新")).clicked() {
                                act = StrategyAction::Refresh;
                            }
                        },
                    );

                    if let Some(e) = err {
                        card(ui, |ui| {
                            status_text(ui, e, RED);
                        });
                        return;
                    }
                    if loading && strat.is_none() {
                        card(ui, |ui| {
                            muted(ui, i18n::t("加载中…"));
                        });
                        return;
                    }
                    let Some(v) = strat else {
                        card(ui, |ui| {
                            muted(ui, i18n::t("暂无数据"));
                        });
                        return;
                    };

                    // ── 卡片 1：路由策略与权重 ─────────────────────────────
                    card(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        section_title(
                            ui,
                            i18n::t("路由策略与权重"),
                            i18n::t("改动立即生效并落盘；config.yaml 为缺省，UI 调整优先"),
                        );
                        ui.add_space(6.0);

                        if let Some(d) = &mut spui.draft {
                            // 编辑态：分段选择策略
                            let active = STRATEGIES
                                .iter()
                                .position(|s| *s == d.strategy)
                                .unwrap_or(0);
                            let picked = segmented(ui, &STRATEGIES, active);
                            d.strategy = STRATEGIES[picked].to_string();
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
                                ui.label(RichText::new(i18n::t("预设")).size(13.0).color(TEXT_MUTED));
                                for (i, p) in all.iter().enumerate() {
                                    let on = p.matches(
                                        d.w_rel, d.w_spd, d.w_int, d.min_rel, d.penalty,
                                    );
                                    let label = format!("{} {}", p.name, p.summary());
                                    if chip(ui, &label, on).on_hover_text(p.tip()).clicked() {
                                        apply = Some(p.clone());
                                    }
                                    // 自定义预设可删；内置预设不给删除按钮
                                    if i < custom_count
                                        && ghost(ui, "×").on_hover_text(i18n::t("删除这个预设")).clicked()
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
                                if ui.add(egui::Slider::new(&mut d.w_rel, 0.0..=100.0)).changed() {
                                    slider_changed = true;
                                }
                                ui.label(RichText::new(pct(d.w_rel, total)).strong());
                            });
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(i18n::t("速度")).size(13.0));
                                if ui.add(egui::Slider::new(&mut d.w_spd, 0.0..=100.0)).changed() {
                                    slider_changed = true;
                                }
                                ui.label(RichText::new(pct(d.w_spd, total)).strong());
                            });
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(i18n::t("智能")).size(13.0));
                                if ui.add(egui::Slider::new(&mut d.w_int, 0.0..=100.0)).changed() {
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
                                    egui::Slider::new(&mut d.min_rel, 0.0..=0.5)
                                        .text(i18n::t("低于则该渠道不置顶")),
                                );
                            });
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(i18n::t("惩罚尺度")).size(13.0));
                                ui.add(
                                    egui::Slider::new(&mut d.penalty, 1.0..=100.0)
                                        .text(i18n::t("近24h错误数每达此值, 惩罚×1/e")),
                                );
                            });
                            ui.add_space(4.0);
                            ui.checkbox(&mut d.enabled, i18n::t("评分启用（关闭则完全退回配置顺序）"));
                            ui.add_space(8.0);

                            // ── 2026-11-12 用户要求「或则新命名策略」：把当前这组参数存成
                            //    自定义预设。只写控制台本地 presets.json，不碰网关配置。
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(i18n::t("保存为")).size(13.0).color(TEXT_MUTED));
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
                                muted(ui, i18n::t("预设只改这组参数，不落盘；点「应用」才生效"));
                            });
                            if let Some(n) = &spui.note {
                                muted(ui, n);
                            }
                            ui.add_space(8.0);

                            ui.horizontal(|ui| {
                                if primary_button(ui, i18n::t("应用")).clicked() {
                                    staged = Some(serde_json::json!({
                                        "strategy": d.strategy,
                                        "scoring": {
                                            "enabled": d.enabled,
                                            "weight_reliability": d.w_rel,
                                            "weight_speed": d.w_spd,
                                            "weight_intelligence": d.w_int,
                                            "min_reliability": d.min_rel,
                                            "penalty_scale": d.penalty,
                                        }
                                    }));
                                }
                                if ghost(ui, i18n::t("取消")).clicked() {
                                    cancel = true;
                                }
                                muted(ui, i18n::t("滑块彼此独立, 占比会自动平衡至 100%"));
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
                                    badge_color(
                                        ui,
                                        &i18n::tf("config 缺省：{}", &[&strategy_label(&v.strategy_config)]),
                                        Color32::from_rgb(245, 245, 245),
                                        Color32::from_rgb(120, 120, 120),
                                    );
                                }
                                if !v.enabled {
                                    badge_color(
                                        ui,
                                        i18n::t("评分未启用"),
                                        Color32::from_rgb(255, 243, 205),
                                        Color32::from_rgb(133, 100, 4),
                                    );
                                }
                            });
                            ui.add_space(6.0);
                            let total =
                                (v.weight_reliability + v.weight_speed + v.weight_intelligence)
                                    .max(1e-9);
                            ui.horizontal(|ui| {
                                muted(
                                    ui,
                                    &i18n::tf("权重  稳定 {} · 速度 {} · 智能 {}", &[&pct(v.weight_reliability, total), &pct(v.weight_speed, total), &pct(v.weight_intelligence, total)]),
                                );
                                muted(
                                    ui,
                                    &i18n::tf(
                                        "· 门槛 {} · 惩罚尺度 {}",
                                        &[&format!("{:.2}", v.min_reliability), &format!("{:.0}", v.penalty_scale)],
                                    ),
                                );
                            });
                            ui.add_space(6.0);
                            if outline_button(ui, i18n::t("调整")).clicked() {
                                spui.draft = Some(Draft::from_view(v));
                            }
                        }
                    });

                    // ── 卡片 2：评分榜 ────────────────────────────────────
                    card(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        section_title(
                            ui,
                            &i18n::tf("评分快照（{} 条）", &[&v.entries.len()]),
                            i18n::t("综合分 = 加权均值(可靠,速度,智能) × 配额余量 × 错误惩罚；每 60s 刷新"),
                        );
                        if v.entries.is_empty() {
                            muted(ui, i18n::t("暂无评分数据——首次统计窗口（约 60s）后出现"));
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
                            select_opt(
                                ui,
                                "strategy_provider_filter",
                                168.0,
                                &mut spui.provider,
                                &providers,
                                i18n::t("全部渠道"),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                muted(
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
                            empty_state(ui, i18n::t("该渠道没有评分条目"), i18n::t("把渠道下拉切回「全部」"));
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
                        let cols_w: [Column; 8] = [
                            Column::initial(44.0), // 序号
                            Column::remainder(), // 模型 —— 吃剩余宽度
                            Column::initial(92.0), // 渠道
                            Column::initial(70.0), // 综合分
                            Column::initial(100.0), // 可靠
                            Column::initial(100.0), // 速度
                            Column::initial(100.0), // 余量
                            Column::initial(100.0), // 惩罚
                        ];

                        let table = crate::widgets::compact_data_table(ui, "strategy_table", &cols_w, ROW_H, rows.len(), 420.0)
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
                                        TEXT
                                    } else {
                                        TEXT_MUTED
                                    });
                                let (_, resp) = header.col(|ui| {
                                    let r = ui.max_rect();
                                    ui.painter().hline(
                                        r.x_range(),
                                        r.bottom() - 0.5,
                                        Stroke::new(1.0_f32, BORDER),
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
                                            .color(TEXT_MUTED),
                                    );
                                });
                                row.col(|ui| {
                                    ui.add(
                                        Label::new(RichText::new(&e.model).size(12.5).color(TEXT))
                                            .truncate(),
                                    );
                                });
                                row.col(|ui| badge(ui, &e.provider));
                                row.col(|ui| {
                                    status_text(
                                        ui,
                                        &format!("{:.3}", e.score),
                                        score_color(e.score),
                                    )
                                });
                                row.col(|ui| axis_bar(ui, e.reliability, GREEN));
                                row.col(|ui| axis_bar(ui, e.speed, GREEN));
                                row.col(|ui| axis_bar(ui, e.headroom, GREEN));
                                row.col(|ui| axis_bar(ui, e.penalty, AMBER));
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
    if let Some(body) = staged {
        spui.draft = None;
        act = StrategyAction::Put(body);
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
    let label = if cur.is_empty() { hint.to_string() } else { cur.clone() };
    egui::ComboBox::from_id_salt(id)
        .width(width)
        .selected_text(RichText::new(label).size(11.5).color(TEXT))
        .show_ui(ui, |ui| {
            ui.set_min_width(width.max(200.0));
            egui::ScrollArea::vertical()
                .max_height(260.0)
                .show(ui, |ui| {
                    for m in models {
                        if ui.selectable_label(cur == m, m).clicked() {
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
    let mut act = FallbacksAction::None;
    let (all_models, providers, by_provider) = catalog_index(catalog);
    ui.add_space(10.0);
    section_title(
        ui,
        i18n::t("兜底模型规则"),
        i18n::t("主模型全渠道失败后按顺序换模型；候选只从「已启用」模型里选，未启用不会生效（不会绕过白名单）"),
    );
    crate::widgets::section_card(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            if ui.add_enabled(!st.loading && !st.saving, egui::Button::new(i18n::t("重新加载"))).clicked() {
                act = FallbacksAction::Load;
            }
            if ui.add_enabled(st.loaded && !st.loading && !st.saving, egui::Button::new(i18n::t("保存规则"))).clicked() {
                act = FallbacksAction::Save;
            }
            if st.loading || st.saving {
                ui.spinner();
                ui.label(RichText::new(if st.saving { i18n::t("保存中…") } else { i18n::t("加载中…") }).color(TEXT_MUTED));
            }
            if let Some(e) = &st.err {
                ui.label(RichText::new(e).color(RED));
            }
            if let Some(s) = &st.saved {
                ui.label(RichText::new(s).color(GREEN));
            }
            if catalog.is_empty() {
                ui.label(RichText::new(i18n::t("（模型目录未就绪，稍后重试）")).color(TEXT_MUTED));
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
                    .color(TEXT_MUTED),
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
                .fill(BG)
                .stroke(Stroke::new(1.0_f32, BORDER))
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
                                        .color(TEXT_MUTED),
                                )
                                .on_hover_text(i18n::t("拖拽排序"));
                            })
                            .response;
                        if rule_grip.dragged() {
                            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
                        }
                        ui.label(RichText::new(i18n::t("触发模型")).color(TEXT_MUTED));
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
                            ui.label(RichText::new(i18n::t("未启用")).size(11.0).color(RED));
                        }
                        ui.label(RichText::new("→").color(TEXT_MUTED));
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
                                            .color(TEXT_MUTED),
                                    )
                                    .on_hover_text(i18n::t("拖拽排序"));
                                })
                                .response;
                            if grip.dragged() {
                                ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
                            }
                            ui.label(RichText::new(format!("#{}", j + 1)).color(TEXT_MUTED));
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
                                    .color(TEXT),
                                )
                                .show_ui(ui, |ui| {
                                    ui.set_min_width(200.0);
                                    for p in &providers {
                                        if ui.selectable_label(&cand.provider == p, p).clicked() {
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
                                ui.label(RichText::new(i18n::t("未启用")).size(11.0).color(RED));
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
                            let stroke = Stroke::new(2.0_f32, BLUE);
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
                let stroke = Stroke::new(2.0_f32, BLUE);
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
            ui.label(RichText::new(e).color(RED));
        }
        let mut restore = None;
        let mut forget = None;
        for (idx, item) in st.suspended.iter().enumerate() {
            if st.is_active(item) { continue; }
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(i18n::t("已停用")).color(TEXT_MUTED));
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
