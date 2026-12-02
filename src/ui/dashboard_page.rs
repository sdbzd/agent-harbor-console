//! 仪表盘：网关概要 / 健康快照 / 用量指标 / 活跃度热力图 / 模型分布
//! 真实数据：/admin/status（Snapshot）+ /admin/metadata/usage（汇总 · 模型 · 生命周期）

use crate::kernel::i18n;
use crate::gateway::{CircuitView, DashboardRange, DayView, HeatRange, RtkView, Snapshot, UsageView};
use crate::theme::*;
use crate::widgets::*;
use egui::{
    Align, Color32, CornerRadius, Frame, Label, Layout, Margin, Pos2, Rect, RichText, Sense,
    Stroke, Ui, Vec2,
};

/// 空日格（无数据）
const EMPTY: Color32 = Color32::from_rgb(0xEE, 0xF0, 0xF2);

pub fn show(
    ui: &mut Ui,
    snap: &Snapshot,
    usage: Option<&UsageView>,
    loading: bool,
    usage_err: Option<&str>,
    usage_loaded_at: Option<std::time::Instant>,
    err: Option<&str>,
    circuits: Option<&Vec<CircuitView>>,
    range: &mut DashboardRange,
    heat: &mut HeatRange,
    rtk: Option<&RtkView>,
) -> bool {
    let mut refresh = false;
    let mut range_changed = false;
    let mut heat_changed = false;
    // 全站统一页面骨架（`page()` = 页边距 + 浮动滚动条 + 自动撑满）。
    // 旧实现这里手写了一份 `Frame + ScrollArea`，漏了
    // `ScrollStyle::floating()`，仪表盘滚动条会按默认（休眠透明度 0）画不出来，
    // 长页面看上去像「滚不动」。不要退回手写。
    page(ui, |ui| {
        page_header(
                        ui,
                        i18n::t("仪表盘"),
                        i18n::t("网关运行概览 · 用量指标 · 活跃度 · 模型分布（数据源 /admin/status、/admin/metadata/usage）"),
                        |ui| {
                            if primary_button(ui, i18n::t("刷新")).clicked() {
                                refresh = true;
                            }
                            if loading {
                                ui.label(RichText::new(i18n::t("加载中…")).small().color(TEXT_MUTED));
                            }
                        },
                    );
                    ui.add_space(12.0);

                    if let Some(e) = err {
                        err_banner(ui, e);
                        ui.add_space(10.0);
                    }

                    // 模型级熔断警示：open/half_open 存在时顶到首页
                    // （键名原样、不翻译；2026-11-20 nvidia glm 端点死亡日教训）
                    if let Some(alert) = breaker_alert(circuits) {
                        breaker_alert_card(ui, &alert);
                        ui.add_space(10.0);
                    }

                    section_title(ui, i18n::t("资源与服务状态"), "");
                    ui.add_space(5.0);
                    gateway_summary(ui, snap);
                    ui.add_space(4.0);
                    health_snapshot(ui, snap);
                    ui.add_space(16.0);
                    section_title(ui, i18n::t("用量与任务效率"), "");
                    ui.add_space(5.0);
                    // 统计范围（每年 / 每月 / 7天）—— 切换后需要重新取数
                    if range_bar(ui, range, usage) {
                        range_changed = true;
                    }
                    ui.add_space(12.0);
                    if let Some(t) = usage_loaded_at {
                        muted(ui, &i18n::tf("上次成功读取：{} 秒前", &[&t.elapsed().as_secs()]));
                    }
                    if let Some(e) = usage_err {
                        ui.colored_label(AMBER, i18n::tf("用量读取失败：{}", &[&e]));
                    }
                    metric_grid(ui, usage);
                    if rtk.is_some() {
                        ui.add_space(10.0);
                        rtk_card(ui, rtk);
                    }
                    ui.add_space(12.0);
                    if activity_card(ui, usage, heat) {
                        heat_changed = true;
                    }
                    ui.add_space(12.0);
                    model_distribution(ui, usage);
                    ui.add_space(8.0);
    });
    refresh || range_changed || heat_changed
}

// ── ③ 统计范围 ───────────────────────────────────────────────────────

/// 三种统计模式：每年 / 每月 / 7天。返回是否切换了模式。
///
/// 切换后 `UsageView` 需要重新拉取（summary、模型分布、热力图都跟着窗口走），
/// 所以这里只改选中值，由调用方触发 `spawn_usage()`。
fn range_bar(ui: &mut Ui, range: &mut DashboardRange, usage: Option<&UsageView>) -> bool {
    let mut changed = false;
    crate::widgets::section_card(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(i18n::t("统计范围")).size(14.0).strong());
            ui.add_space(8.0);
            let idx = segmented(ui, &DashboardRange::labels(), range.index());
            if idx != range.index() {
                *range = DashboardRange::from_index(idx);
                changed = true;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if let Some(u) = usage {
                    muted(
                        ui,
                        &i18n::tf("近 {} 天 · {} 次请求 · {} Token", &[&u.range.days(), &fmt_num(u.summary.requests), &fmt_tokens(Some(u.summary.total_tokens))]),
                    );
                    if u.range != *range {
                        muted(ui, i18n::t("显示上次统计周期的数据"));
                    }
                }
            });
        });
    });
    changed
}

// ── RTK 压缩累计统计（harbor 0.3.0 起 /admin/keys → rtk_totals）────────

/// 与 web 管理台「RTK 压缩累计统计」卡同源同义：尝试/有效/失败/节省字符/总耗时。
/// 旧网关（0.2.0）没有该端点 → `rtk=None` 不画卡，不出现假空态。
fn rtk_card(ui: &mut Ui, rtk: Option<&RtkView>) {
    let Some(r) = rtk else { return }; // 旧网关：无此数据，直接不渲染
    let rate = if r.attempted > 0 {
        format!("{:.1}%", r.replaced as f64 / r.attempted as f64 * 100.0)
    } else {
        "—".to_string()
    };
    let cards = [
        (
            i18n::t("压缩尝试"),
            fmt_num(r.attempted),
            i18n::tf("有效 {} 次", &[&fmt_num(r.replaced)]),
            BLUE,
        ),
        (
            i18n::t("未变化/失败"),
            fmt_num(r.unchanged_or_failed),
            i18n::t("输出没变短或超时").to_string(),
            GRAY,
        ),
        (
            i18n::t("节省字符"),
            fmt_num(r.saved_chars),
            i18n::tf("压缩率 {} · 字符非 token", &[&rate]),
            GREEN,
        ),
        (
            i18n::t("总耗时"),
            format!("{:.1}s", r.elapsed_ms as f64 / 1000.0),
            i18n::tf("{} 个请求参与", &[&fmt_num(r.requests)]),
            TEXT,
        ),
    ];
    card(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(RichText::new(i18n::t("RTK 压缩累计统计")).size(14.0).strong());
            ui.add_space(8.0);
            let st = if r.enabled { i18n::t("已启用") } else { i18n::t("未启用") };
            ui.label(
                RichText::new(st)
                    .small()
                    .color(if r.enabled { GREEN } else { TEXT_MUTED }),
            );
        });
        ui.add_space(8.0);
        ui.columns(4, |c| {
            for (i, (label, value, sub, color)) in cards.iter().enumerate() {
                let w = c[i].available_width();
                stat_card(&mut c[i], w, label, value, sub, *color);
            }
        });
    });
}

// ── ① 网关概要 ───────────────────────────────────────────────────────

fn gateway_summary(ui: &mut Ui, snap: &Snapshot) {
    let healthy = snap.healthy_count();
    let strategy = if snap.routing_strategy.is_empty() {
        "—".to_string()
    } else {
        snap.routing_strategy.clone()
    };
    let cards = [
        (
            i18n::t("供应商"),
            snap.providers.len().to_string(),
            i18n::tf("{} 健康", &[&healthy]),
            BLUE,
        ),
        (
            i18n::t("模型"),
            fmt_num(snap.model_total()),
            i18n::t("全部渠道").to_string(),
            TEXT,
        ),
        (
            i18n::t("密钥"),
            fmt_num(snap.key_total()),
            i18n::tf("{} 可用", &[&fmt_num(snap.key_available())]),
            GREEN,
        ),
        (i18n::t("路由策略"), strategy, i18n::t("运行中").to_string(), AMBER),
    ];
    // 等宽卡片用 `ui.columns`：列宽由 egui 算（含间距），不手写
    // `(available_width - 36) / 4` 这类算式，也不留行尾多余间距。
    dashboard_cards(ui, &cards);
}

/// Keep numbers and labels readable when the sidebar or DPI scaling reduces content width.
fn dashboard_cards(ui: &mut Ui, cards: &[(&str, String, String, Color32)]) {
    let cols = if ui.available_width() >= 860.0 { 4 }
        else if ui.available_width() >= 360.0 { 2 } else { 1 };
    for row in cards.chunks(cols) {
        ui.columns(cols, |columns| {
            for (i, (label, value, sub, color)) in row.iter().enumerate() {
                let w = columns[i].available_width();
                stat_card(&mut columns[i], w, label, value, sub, *color);
            }
        });
        ui.add_space(8.0);
    }
}

// ── ② 健康快照 ───────────────────────────────────────────────────────

fn health_snapshot(ui: &mut Ui, snap: &Snapshot) {
    let mut n = [0usize; 6];
    for p in &snap.providers {
        match p.computed_status.as_str() {
            "healthy" => n[0] += 1,
            "degraded" => n[1] += 1,
            "exhausted" => n[2] += 1,
            "unhealthy" => n[3] += 1,
            "disabled" => n[4] += 1,
            _ => n[5] += 1,
        }
    }
    let items = [
        (i18n::t("健康"), n[0], GREEN),
        (i18n::t("降级"), n[1], AMBER),
        (i18n::t("耗尽"), n[2], RED),
        (i18n::t("异常"), n[3], RED),
        (i18n::t("禁用"), n[4], GRAY),
        (i18n::t("未知"), n[5], GRAY),
    ];
    let total: usize = n.iter().sum();

    card(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(i18n::t("健康快照")).size(14.0).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                // 【准确显示】`/admin/status` 的 `total_requests` 是进程内
                // `AtomicU64`（`src/main.rs` 启动时归零），**不是**累计用量。
                // 旧文案写「请求 28 次」，而下方用量卡显示「请求数 2,999 次」，
                // 同一个词两个数，用户会以为统计坏了。必须写成「本次运行」。
                muted(
                    ui,
                    &i18n::tf("v{} · 运行 {} · 本次运行 {} 次请求", &[&snap.version, &fmt_uptime(snap.uptime_seconds), &fmt_num(snap.total_requests)]),
                );
            });
        });
        ui.add_space(8.0);

        // 状态条：按供应商数比例分配
        let (rect, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 8.0), Sense::hover());
        if total > 0 {
            let mut x = rect.left();
            for (_, c, color) in items {
                if c == 0 {
                    continue;
                }
                let w = rect.width() * c as f32 / total as f32;
                ui.painter().rect_filled(
                    Rect::from_min_size(Pos2::new(x, rect.top()), Vec2::new(w, rect.height())),
                    0.0,
                    color,
                );
                x += w;
            }
        } else {
            ui.painter().rect_filled(rect, 0.0, BORDER);
        }

        ui.add_space(9.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 18.0;
            for (label, c, color) in items {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 5.0;
                    status_dot(ui, color);
                    ui.label(RichText::new(format!("{label} {c}")).small().color(TEXT));
                });
            }
        });
    });
}

// ── ③ 用量指标 ───────────────────────────────────────────────────────

fn metric_grid(ui: &mut Ui, usage: Option<&UsageView>) {
    let Some(u) = usage else {
        card(ui, |ui| {
            muted(
                ui,
                i18n::t("暂无用量数据（网关未启动或 /admin/metadata/usage 无响应）"),
            )
        });
        return;
    };
    let s = &u.summary;
    let active = u.long_days.iter().filter(|d| d.requests > 0).count();
    let (cur, longest) = streak(&u.long_days);
    let rate = if s.requests > 0 {
        format!("{:.1}%", s.success as f64 / s.requests as f64 * 100.0)
    } else {
        "—".to_string()
    };
    let cards = [
        (i18n::t("请求数"), fmt_num(s.requests), i18n::t("次").to_string(), BLUE),
        (
            i18n::t("总 Token"),
            fmt_tokens(Some(s.total_tokens)),
            i18n::t("上报+估算").to_string(),
            TEXT,
        ),
        (
            i18n::t("成功率"),
            rate,
            i18n::tf("{} 次成功", &[&fmt_num(s.success)]),
            GREEN,
        ),
        (i18n::t("错误"), fmt_num(s.errors), i18n::t("次").to_string(), RED),
        (
            i18n::t("活跃模型"),
            fmt_num(u.models.len() as u64),
            i18n::t("有调用记录").to_string(),
            TEXT,
        ),
        (i18n::t("活跃天数"), fmt_num(active as u64), i18n::t("近365天").to_string(), TEXT),
        (i18n::t("当前连续"), fmt_num(cur as u64), i18n::t("近365天").to_string(), AMBER),
        (i18n::t("最长连续"), fmt_num(longest as u64), i18n::t("近365天").to_string(), GREEN),
    ];
    dashboard_cards(ui, &cards);
    ui.add_space(2.0);
    muted(
        ui,
        &i18n::tf("Token 口径：上报 {} · 估算 {} · 覆盖率 {}", &[&fmt_tokens(Some(s.reported_tokens)), &fmt_tokens(Some(s.estimated_tokens)), &s.coverage
                .map(|c| format!("{:.1}%", c * 100.0))
                .unwrap_or_else(|| "—".to_string())]),
    );
}

/// 返回（当前连续天数, 最长连续天数）
fn streak(days: &[DayView]) -> (usize, usize) {
    let mut cur = 0usize;
    for d in days.iter().rev() {
        if d.requests > 0 {
            cur += 1;
        } else {
            break;
        }
    }
    let mut longest = 0usize;
    let mut run = 0usize;
    for d in days {
        if d.requests > 0 {
            run += 1;
            longest = longest.max(run);
        } else {
            run = 0;
        }
    }
    (cur, longest)
}

// ── ④ 活跃度热力图 ───────────────────────────────────────────────────

/// 活跃度卡片。返回热力图档位是否被切换。
///
/// 热力图档位（年 / 月 / 7日 / 日）是**独立**的，不受顶部「统计范围」影响。
fn activity_card(ui: &mut Ui, usage: Option<&UsageView>, heat: &mut HeatRange) -> bool {
    let mut changed = false;
    let h = *heat;
    card(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(i18n::t("活跃度")).size(14.0).strong());
            ui.add_space(8.0);
            let idx = segmented(ui, &HeatRange::labels(), h.index());
            if idx != h.index() {
                *heat = HeatRange::from_index(idx);
                changed = true;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                // 文案里带上「有数据的天数」：365 格热力图里只有 4 天有数据时，
                // 用户会以为右侧大片空白是没画出来。如实说明「其中 N 天有请求」。
                let active = usage
                    .map(|u| {
                        u.heat_days
                            .iter()
                            .filter(|d| d.requests > 0)
                            .count()
                    })
                    .unwrap_or(0);
                let displayed = usage.map(|u| u.heat_range).unwrap_or(h);
                let caption = match displayed {
                    HeatRange::Day => i18n::t("近 24 小时 · 每格一小时 · 颜色越深请求越多").to_string(),
                    HeatRange::Week => {
                        i18n::t("近 7 天 · 每格一天 · 颜色越深请求越多").to_string()
                    }
                    HeatRange::Month => {
                        i18n::t("近 30 天 · 每格一天 · 颜色越深请求越多").to_string()
                    }
                    HeatRange::Year => {
                        i18n::tf("近 365 天 · 每格一天 · 其中 {} 天有请求", &[&active])
                    }
                };
                muted(ui, &caption);
                if usage.is_some_and(|u| u.heat_range != *heat) {
                    muted(ui, i18n::t("显示上次统计周期的数据"));
                }
            });
        });
        ui.add_space(8.0);
        let Some(u) = usage else {
            muted(ui, i18n::t("暂无活跃数据"));
            return;
        };
        let cells = heat_cells(u);
        if cells.is_empty() {
            muted(ui, i18n::t("暂无活跃数据"));
            return;
        }
        heatmap(ui, &cells);
        ui.add_space(8.0);
        heat_legend(ui);
    });
    changed
}

/// 把 UsageView 映射成热力图格子：日档用 24 小时桶，其余用天桶。
fn heat_cells(u: &UsageView) -> Vec<(String, u64)> {
    match u.heat_range {
        HeatRange::Day => u
            .hours
            .iter()
            .map(|h| {
                // 小时桶原文是 "2026-11-10 20:00:00"，tooltip 里只留 "11-10 20:00"
                let label = h.hour.get(5..16).unwrap_or(&h.hour).to_string();
                (label, h.requests)
            })
            .collect(),
        _ => u
            .heat_days
            .iter()
            .map(|d| (d.date.clone(), d.requests))
            .collect(),
    }
}

/// 格子数 > 31 时用 7 行（周一→周日）× 周列，按首日星期对齐；
/// 否则一律 1 行——7 天做成 7×1 竖条会又窄又高，很难看。
fn heatmap(ui: &mut Ui, cells: &[(String, u64)]) {
    use chrono::Datelike;
    let n = cells.len();
    let rows = if n > 31 { 7 } else { 1 };
    let pad = if rows == 7 {
        cells
            .first()
            .and_then(|(d, _)| chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").ok())
            .map(|d| d.weekday().num_days_from_monday() as usize)
            .unwrap_or(0)
    } else {
        0
    };
    let cols = (n + pad).div_ceil(rows);
    let gap = 3.0;
    // 格子保持正方形（不压扁），纵向高度随档位变化——这是用户明确要求的。
    // 2026-11-11 用户明确「都撑满」：不再设 max_cell 上限，格子宽度直接取
    // 可用宽度 / 列数，让年 / 月 / 7日 / 日 四档都铺满整行。
    // 之前按档位封顶 60/32/22 会在日档右侧留 470px 空白，用户否掉了。
    let cell = ((ui.available_width() - gap * (cols as f32 - 1.0)) / cols as f32)
        .max(8.0);
    let w = cell * cols as f32 + gap * (cols as f32 - 1.0);
    let h = cell * rows as f32 + gap * (rows as f32 - 1.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, h), Sense::hover());
    let max = cells.iter().map(|(_, v)| *v).max().unwrap_or(1).max(1);
    let p = ui.painter();
    for i in 0..(cols * rows) {
        let col = i / rows;
        let row = i % rows;
        let di = i as isize - pad as isize;
        if di < 0 || di >= n as isize {
            continue;
        }
        let (label, v) = &cells[di as usize];
        let cr = Rect::from_min_size(
            Pos2::new(
                rect.left() + col as f32 * (cell + gap),
                rect.top() + row as f32 * (cell + gap),
            ),
            Vec2::splat(cell),
        );
        p.rect_filled(cr, 2.0, level_color(*v, max));
        ui.interact(cr, ui.id().with(("heat", i)), Sense::hover())
            .on_hover_text(i18n::tf("{} · {} 次请求", &[&label, &v]));
    }
}

/// 4 档绿色（0 为浅灰）
fn level_color(v: u64, max: u64) -> Color32 {
    if v == 0 {
        return EMPTY;
    }
    let t = v as f64 / max as f64;
    match if t < 0.25 {
        0
    } else if t < 0.5 {
        1
    } else if t < 0.75 {
        2
    } else {
        3
    } {
        0 => Color32::from_rgb(0xBB, 0xF7, 0xD0),
        1 => Color32::from_rgb(0x86, 0xEF, 0xAC),
        2 => Color32::from_rgb(0x4A, 0xDE, 0x80),
        _ => Color32::from_rgb(0x16, 0xA3, 0x4A),
    }
}

fn heat_legend(ui: &mut Ui) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        muted(ui, i18n::t("少"));
        for v in 0u64..=4 {
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(11.0), Sense::hover());
            ui.painter().rect_filled(rect, 2.0, level_color(v, 4));
        }
        muted(ui, i18n::t("多"));
    });
}

// ── ⑤ 模型分布 ───────────────────────────────────────────────────────

/// 模型分布的排序口径。
///
/// 为什么需要「请求数」：多数上游模型不回报 token（`token_reporting_coverage` 常低于 1%），
/// 按 Token 排序时这些模型永远排不上，看起来像「没有数据」。
#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum DistSort {
    #[default]
    Tokens,
    Requests,
}

impl DistSort {
    fn index(self) -> usize {
        match self {
            Self::Tokens => 0,
            Self::Requests => 1,
        }
    }
    fn from_index(i: usize) -> Self {
        if i == 1 {
            Self::Requests
        } else {
            Self::Tokens
        }
    }
}

fn model_distribution(ui: &mut Ui, usage: Option<&UsageView>) {
    let Some(u) = usage else { return };
    if u.models.is_empty() {
        return;
    }
    // 排序口径存 egui 的临时数据里，跨帧保持，不必额外引入 App 状态
    let id = egui::Id::new("dashboard_dist_sort");
    let mut sort = ui
        .ctx()
        .data_mut(|d| d.get_temp::<DistSort>(id))
        .unwrap_or(DistSort::Tokens);

    let mut rows: Vec<&crate::gateway::ModelUsage> = u.models.iter().collect();
    match sort {
        DistSort::Tokens => rows.sort_by(|a, b| b.total_tokens.cmp(&a.total_tokens)),
        DistSort::Requests => rows.sort_by(|a, b| b.requests.cmp(&a.requests)),
    }
    let top: Vec<&crate::gateway::ModelUsage> = rows.into_iter().take(12).collect();
    let val = |m: &crate::gateway::ModelUsage, s: DistSort| match s {
        DistSort::Tokens => m.total_tokens,
        DistSort::Requests => m.requests,
    };
    let max = top.iter().map(|m| val(m, sort)).max().unwrap_or(0).max(1) as f64;

    card(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(i18n::t("模型分布")).size(14.0).strong());
            ui.add_space(8.0);
            let idx = segmented(ui, &["Token", i18n::t("请求数")], sort.index());
            if idx != sort.index() {
                sort = DistSort::from_index(idx);
                ui.ctx().data_mut(|d| d.insert_temp(id, sort));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let unit = match sort {
                    DistSort::Tokens => "Token",
                    DistSort::Requests => i18n::t("请求数"),
                };
                muted(ui, &i18n::tf("Top {} · 按{}降序", &[&top.len(), &unit]));
            });
        });
        ui.add_space(6.0);
        for m in &top {
            let label = match sort {
                DistSort::Tokens => fmt_tokens(Some(m.total_tokens)),
                DistSort::Requests => fmt_num(m.requests),
            };
            dist_row(ui, &m.model_id, &m.provider, val(m, sort), max, &label);
        }
    });
}

/// 模型行：模型名 + 渠道 + 条 + 数值
///
/// 【易错点 · 勿回退】列宽按比例分配，**不写死像素**。
/// 旧实现写死 `[230.0]` / `[120.0]` / `(w - 400.0)` / `[72.0]`，
/// 窗口一窄（1280 下卡片内宽约 1,190）条就只剩 790px，且模型名 230px
/// 截断得厉害；窗口一宽又反过来留大片空白。按比例算才能跟着窗口走。
fn dist_row(ui: &mut Ui, model: &str, provider: &str, value: u64, max: f64, label: &str) {
    let w = ui.available_width();
    // 数值列定宽（按文本量，不按像素猜），其余按比例分
    let val_w = (w * 0.075).clamp(44.0, 96.0);
    let name_w = (w * 0.40).clamp(120.0, 420.0);
    let prov_w = (w * 0.16).clamp(72.0, 200.0);
    let bar_w = (w - name_w - prov_w - val_w - 24.0).max(60.0);
    ui.horizontal(|ui| {
        ui.add_sized(
            [name_w, 18.0],
            Label::new(RichText::new(model).small().color(TEXT)).truncate(),
        );
        ui.add_sized(
            [prov_w, 18.0],
            Label::new(RichText::new(provider).small().color(TEXT_MUTED)).truncate(),
        );
        let (rect, _) = ui.allocate_exact_size(Vec2::new(bar_w, 18.0), Sense::hover());
        let p = ui.painter();
        let track = Rect::from_min_size(
            Pos2::new(rect.left(), rect.center().y - 3.5),
            Vec2::new(rect.width(), 7.0),
        );
        p.rect_filled(track, 3.5, SECONDARY);
        let ratio = if max > 0.0 {
            (value as f64 / max).clamp(0.0, 1.0)
        } else {
            0.0
        };
        p.rect_filled(
            Rect::from_min_size(track.min, Vec2::new(track.width() * ratio as f32, 7.0)),
            3.5,
            BLUE,
        );
        ui.add_sized(
            [val_w, 18.0],
            Label::new(RichText::new(label).small().color(TEXT_MUTED)),
        );
    });
}

// ── 提示条 ───────────────────────────────────────────────────────────

fn err_banner(ui: &mut Ui, e: &str) {
    Frame::new()
        .fill(Color32::from_rgb(0xFE, 0xF2, 0xF2))
        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(0xFE, 0xCA, 0xCA)))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.collapsing(i18n::t("网关请求失败"), |ui| {
                ui.label(RichText::new(e).small().color(RED));
            });
        });
}

// ── 模型级熔断警示（首页直达）────────────────────────────────────────
// 场景：nvidia glm 端点死亡日（2026-11-20），模型级熔断 open、全部流量由
// 兜底规则透明接管，但首页毫无提示——用户「key 全绿却大量走兜底」的困惑
// 由此而来。此处把 open/half_open 熔断顶到仪表盘。
// 键名（provider::model[::key_id]）原样展示，不翻译。

/// 首页警示数据：open 优先、failure_count 降序；全 closed / 无数据 → None。
#[derive(Clone, Debug, PartialEq)]
pub struct BreakerAlert {
    pub open: Vec<(String, u64)>,
    pub half_open: Vec<(String, u64)>,
}

pub fn breaker_alert(circuits: Option<&Vec<CircuitView>>) -> Option<BreakerAlert> {
    let list = circuits?;
    let row = |state: &str| -> Vec<(String, u64)> {
        let mut v: Vec<(String, u64)> = list
            .iter()
            .filter(|c| c.state == state)
            .map(|c| (c.key.clone(), c.failure_count))
            .collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        v
    };
    let (open, half_open) = (row("open"), row("half_open"));
    if open.is_empty() && half_open.is_empty() {
        None
    } else {
        Some(BreakerAlert { open, half_open })
    }
}

/// 警示卡：红=已打开（流量走兜底）、琥珀=半开探测中。只读展示，
/// 重置/强制操作留在「可靠性」页（单一控制点，不在首页重复）。
fn breaker_alert_card(ui: &mut Ui, alert: &BreakerAlert) {
    Frame::new()
        .fill(Color32::from_rgb(0xFF, 0xF2, 0xF2))
        .stroke(Stroke::new(1.0, Color32::from_rgb(0xFE, 0xCA, 0xCA)))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(14))
        .show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(RichText::new("⚠").color(RED).heading());
            ui.label(
                RichText::new(i18n::t("模型级熔断开启中"))
                    .strong()
                    .color(RED),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new(i18n::t(
                        "流量正由兜底规则接管 · 详情与重置见「可靠性」页",
                    ))
                    .small()
                    .color(TEXT_MUTED),
                );
            });
        });
        ui.add_space(6.0);
        for (key, n) in &alert.open {
            ui.horizontal(|ui| {
                ui.label(RichText::new(i18n::t("已打开")).small().color(RED));
                ui.label(RichText::new(key).small().strong());
                ui.label(
                    RichText::new(format!("{}{}", i18n::t("连败"), n))
                        .small()
                        .color(RED),
                );
            });
        }
        for (key, n) in &alert.half_open {
            ui.horizontal(|ui| {
                ui.label(RichText::new(i18n::t("半开探测中")).small().color(AMBER));
                ui.label(RichText::new(key).small().strong());
                ui.label(
                    RichText::new(format!("{}{}", i18n::t("连败"), n))
                        .small()
                        .color(AMBER),
                );
            });
        }
    });
}

#[cfg(test)]
mod breaker_alert_tests {
    use super::*;

    fn cv(key: &str, state: &str, n: u64) -> CircuitView {
        CircuitView { key: key.into(), state: state.into(), failure_count: n }
    }

    #[test]
    fn none_when_no_data_or_all_closed() {
        assert_eq!(breaker_alert(None), None);
        assert_eq!(breaker_alert(Some(&vec![])), None);
        let all_closed = vec![cv("a::m", "closed", 2), cv("b::m", "closed", 0)];
        assert_eq!(breaker_alert(Some(&all_closed)), None);
    }

    #[test]
    fn collects_open_sorted_by_failures_desc() {
        let list = vec![
            cv("low::m", "open", 3),
            cv("hi::m", "open", 9),
            cv("mid::m", "closed", 1),
        ];
        let a = breaker_alert(Some(&list)).unwrap();
        assert_eq!(a.open, vec![("hi::m".into(), 9), ("low::m".into(), 3)]);
        assert!(a.half_open.is_empty());
    }

    #[test]
    fn collects_half_open_and_keeps_both_buckets() {
        let list = vec![
            cv("probe::m", "half_open", 4),
            cv("dead::m", "open", 7),
        ];
        let a = breaker_alert(Some(&list)).unwrap();
        assert_eq!(a.open, vec![("dead::m".into(), 7)]);
        assert_eq!(a.half_open, vec![("probe::m".into(), 4)]);
    }
}
