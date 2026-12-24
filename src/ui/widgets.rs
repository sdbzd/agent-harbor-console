//! 共享 UI 基元（freellmapi 视觉语言：白卡片 + 灰阶 + 语义彩点）
#![allow(dead_code)]

use crate::kernel::i18n;
use crate::theme::*;
use egui::containers::scroll_area::ScrollBarVisibility;
use egui::style::ScrollStyle;
use egui::{
    Align, Button, Color32, CornerRadius, FontId, Frame, Label, Layout, Margin, Pos2, Rect,
    Response, RichText, ScrollArea, Sense, Stroke, Ui, Vec2,
};
use egui_extras::{Column, TableBuilder};

/// Four-point strip; exact quantities remain in the adjoining text.
pub(crate) fn metric_strip(ui: &mut Ui, width: f32, ratio: f32, color: Color32) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width.max(1.0), 10.0), Sense::hover());
    let track = Rect::from_center_size(rect.center(), Vec2::new(rect.width(), 4.0));
    ui.painter().rect_filled(track, 2.0, SECONDARY);
    let fill = track.width() * ratio.clamp(0.0, 1.0);
    if fill > 0.0 {
        ui.painter().rect_filled(Rect::from_min_size(track.min, Vec2::new(fill, 4.0)), 2.0, color);
    }
    response
}

/// Freshness marker for independently cached data.
pub fn fetch_freshness<T>(ui: &mut Ui, data: &crate::gateway::Fetcher<T>) {
    ui.horizontal_wrapped(|ui| {
        if data.loading { ui.spinner(); }
        if let Some(t) = data.loaded_at {
            muted(ui, &i18n::tf("上次成功读取：{} 秒前", &[&t.elapsed().as_secs()]));
        }
        if let Some(e) = data.err.as_deref() {
            ui.colored_label(AMBER, i18n::t("读取失败")).on_hover_text(e);
        }
    });
}

// ── 开关 ─────────────────────────────────────────────────────────────

/// 开关（toggle switch）：胶囊轨道 + 滑块。
/// egui 没有内置 Switch；`cargo search "egui switch"` 无匹配 crate
/// （`egui_dip_switch` 是拨码开关、`egui-theme-switch` 是主题切换器），故自建 20 行。
pub fn switch(ui: &mut Ui, on: &mut bool) -> Response {
    switch_sized(ui, on, 34.0, 20.0, true)
}

/// 尺寸可调的开关：用于区分层级（provider 大、key 小）。
/// `interactive=false` 时只画、不响应点击（用于「上级已关闭」的从属状态）。
pub fn switch_sized(ui: &mut Ui, on: &mut bool, w: f32, h: f32, interactive: bool) -> Response {
    let (response, next) = switch_control(ui, *on, w, h, interactive, true);
    *on = next;
    response
}

/// Emit click intent without painting unconfirmed state, even on the clicked frame.
pub(crate) fn confirmed_switch_sized(ui: &mut Ui, on: bool, w: f32, h: f32, interactive: bool) -> Response {
    switch_control(ui, on, w, h, interactive, false).0
}

fn switch_control(ui: &mut Ui, on: bool, w: f32, h: f32, interactive: bool, optimistic: bool) -> (Response, bool) {
    let sense = if interactive {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, mut resp) = ui.allocate_exact_size(Vec2::new(w, h), sense);
    let next = if interactive && resp.clicked() {
        resp.mark_changed();
        !on
    } else {
        on
    };
    let shown = if optimistic { next } else { on };
    let track = if shown {
        GREEN
    } else if interactive {
        BORDER
    } else {
        Color32::from_rgb(0xE4, 0xE4, 0xE7)
    };
    ui.painter().rect_filled(rect, h * 0.5, track);
    let pad = (h * 0.16).max(2.0);
    let r = h * 0.5 - pad;
    let cx = if shown {
        rect.right() - pad - r
    } else {
        rect.left() + pad + r
    };
    let knob = if interactive {
        Color32::WHITE
    } else {
        Color32::from_rgb(0xF2, 0xF2, 0xF2)
    };
    ui.painter()
        .circle_filled(Pos2::new(cx, rect.center().y), r, knob);
    (resp, next)
}

// ── 按钮 ─────────────────────────────────────────────────────────────

/// 黑色主按钮
pub fn primary_button(ui: &mut Ui, label: &str) -> Response {
    primary_button_enabled(ui, label, true)
}

/// 可禁用的主按钮 —— 样式只在这里定义一份，禁用态交给 egui 自己的 fade
pub fn primary_button_enabled(ui: &mut Ui, label: &str, enabled: bool) -> Response {
    ui.add_enabled(
        enabled,
        Button::new(RichText::new(label).color(Color32::WHITE).size(13.0).strong())
            .min_size(Vec2::new(0.0, 28.0))
            .fill(PRIMARY)
            .corner_radius(CornerRadius::same(6)),
    )
}

/// 白底描边按钮
pub fn outline_button(ui: &mut Ui, label: &str) -> Response {
    outline_button_enabled(ui, label, true)
}

/// 可禁用的描边按钮
pub fn outline_button_enabled(ui: &mut Ui, label: &str, enabled: bool) -> Response {
    ui.add_enabled(
        enabled,
        Button::new(RichText::new(label).color(TEXT).size(13.0))
            .min_size(Vec2::new(0.0, 28.0))
            .fill(CARD)
            .stroke(Stroke::new(1.0_f32, BORDER))
            .corner_radius(CornerRadius::same(6)),
    )
}

/// 弱化文字按钮（行尾图标操作）
pub fn ghost(ui: &mut Ui, label: &str) -> Response {
    ui.add(
        Button::new(RichText::new(label).small().color(TEXT_MUTED))
            .fill(Color32::TRANSPARENT)
            .stroke(Stroke::NONE),
    )
}

/// 黑色激活胶囊
pub fn pill(ui: &mut Ui, label: &str, active: bool) {
    let btn = Button::new(RichText::new(label).small().color(if active {
        Color32::WHITE
    } else {
        TEXT_MUTED
    }))
    .fill(if active {
        PRIMARY
    } else {
        Color32::TRANSPARENT
    })
    .stroke(Stroke::NONE)
    .corner_radius(CornerRadius::same(12));
    ui.add(btn);
}

/// 无外框分段控件，返回新的选中索引
pub fn segmented(ui: &mut Ui, options: &[&str], active: usize) -> usize {
    let mut chosen = active;
    ui.horizontal_wrapped(|ui| {
        for (i, o) in options.iter().enumerate() {
            let sel = i == active;
            let btn = Button::new(RichText::new(*o).small().color(if sel {
                Color32::WHITE
            } else {
                TEXT_MUTED
            }))
            .fill(if sel { PRIMARY } else { CARD })
            .stroke(if sel { Stroke::NONE } else { Stroke::new(1.0, BORDER) })
            .min_size(Vec2::new(0.0, 26.0))
            .corner_radius(CornerRadius::same(7));
            if ui.add(btn).clicked() {
                chosen = i;
            }
        }
    });
    chosen
}

/// 可选中小圆片
pub fn chip(ui: &mut Ui, label: &str, selected: bool) -> Response {
    ui.add(
        Button::new(RichText::new(label).small().color(if selected {
            Color32::WHITE
        } else {
            TEXT
        }))
        .fill(if selected { PRIMARY } else { SECONDARY })
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(12)),
    )
}

// ── 徽标 ─────────────────────────────────────────────────────────────

pub fn badge(ui: &mut Ui, text: &str) {
    badge_color(ui, text, SECONDARY, TEXT_MUTED);
}

pub fn badge_color(ui: &mut Ui, text: &str, bg: Color32, fg: Color32) {
    Frame::new()
        .fill(bg)
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(6, 2))
        .show(ui, |ui| {
            ui.label(RichText::new(text).small().color(fg));
        });
}

/// 状态点 + 文字
pub fn status_text(ui: &mut Ui, text: &str, color: Color32) {
    ui.horizontal(|ui| {
        dot(ui, color, 3.5);
        ui.label(RichText::new(text).small().color(color));
    });
}

/// 仅状态点（用于行内联排）
pub fn status_dot(ui: &mut Ui, color: Color32) {
    dot(ui, color, 3.5);
}

// Opt-in primitives for a migrated whole surface. Do not use preference-based
// colors here: an unscoped legacy page may still be light in Graphite mode.
pub(crate) mod surface {
    use super::*;
    use crate::theme::graphite::{is_graphite_ui, palette_for_ui};

    #[derive(Clone, Copy)]
    pub(crate) enum Tone { Neutral, Info, Success, Warning, Error }

    fn ink(ui: &Ui, tone: Tone) -> Color32 {
        let p = palette_for_ui(ui);
        match tone {
            Tone::Neutral => p.text_muted,
            Tone::Info => p.blue,
            Tone::Success => p.green,
            Tone::Warning => p.amber,
            Tone::Error => p.red,
        }
    }

    pub(crate) fn badge(ui: &mut Ui, label: &str, tone: Tone) {
        let p = palette_for_ui(ui);
        let color = ink(ui, tone);
        super::badge_color(ui, label, p.secondary, color);
    }

    pub(crate) fn status(ui: &mut Ui, label: &str, tone: Tone) {
        let color = ink(ui, tone);
        super::status_text(ui, label, color);
    }

    pub(crate) fn chip(ui: &mut Ui, label: &str, selected: bool) -> Response {
        let p = palette_for_ui(ui);
        ui.add(Button::new(RichText::new(label).small().color(if selected { p.on_accent } else { p.text }))
            .fill(if selected { p.primary } else { p.secondary })
            .stroke(Stroke::NONE).corner_radius(CornerRadius::same(12)))
    }

    pub(crate) fn small_button(ui: &mut Ui, label: &str) -> Response {
        let p = palette_for_ui(ui);
        ui.add(Button::new(RichText::new(label).small().color(p.text))
            .fill(p.secondary).stroke(Stroke::NONE).corner_radius(CornerRadius::same(6)))
    }

    pub(crate) fn stat_card(ui: &mut Ui, width: f32, label: &str, value: &str, sub: &str, color: Color32) {
        let p = palette_for_ui(ui);
        if !is_graphite_ui(ui) { super::stat_card(ui, width, label, value, sub, color); return; }
        Frame::new().fill(p.card).stroke(Stroke::new(1.0, p.border))
            .corner_radius(12.0).inner_margin(Margin::symmetric(14, 10))
            .show(ui, |ui| {
                ui.set_width((width - 30.0).max(40.0));
                ui.label(RichText::new(label).size(12.5).color(p.text_muted));
                ui.add_space(3.0);
                ui.label(RichText::new(value).size(24.0).strong().color(color));
                ui.add_space(1.0);
                if sub.is_empty() { ui.add_space(14.0); }
                else { ui.label(RichText::new(sub).size(11.0).color(p.text_muted)); }
            });
    }

    pub(crate) fn empty_state(ui: &mut Ui, title: &str, hint: &str) {
        let p = palette_for_ui(ui);
        Frame::new().fill(p.card).stroke(Stroke::new(1.0, p.border))
            .corner_radius(if is_graphite_ui(ui) { 12.0 } else { 10.0 })
            .inner_margin(Margin::symmetric(16, 28)).show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new(title).size(14.0).color(p.text_muted));
                    ui.add_space(2.0);
                    ui.label(RichText::new(hint).small().color(p.text_muted));
                });
            });
    }

    pub(crate) fn select_opt(ui: &mut Ui, id_salt: &str, width: f32, selected: &mut Option<String>,
        options: &[String], all_label: &str) -> bool {
        let p = palette_for_ui(ui);
        let before = selected.clone();
        let cur = selected.clone().unwrap_or_else(|| all_label.to_owned());
        egui::ComboBox::from_id_salt(id_salt).width(width)
            .selected_text(RichText::new(cur).size(12.5).color(p.text))
            .show_ui(ui, |ui| {
                if choice(ui, selected.is_none(), all_label).clicked() { *selected = None; }
                for o in options {
                    if choice(ui, selected.as_deref() == Some(o.as_str()), o).clicked() {
                        *selected = Some(o.clone());
                    }
                }
            });
        *selected != before
    }

    pub(crate) fn choice(ui: &mut Ui, selected: bool, label: &str) -> Response {
        let p = palette_for_ui(ui);
        let ink = if selected && !is_graphite_ui(ui) { p.on_accent } else { p.text };
        ui.selectable_label(selected, RichText::new(label).color(ink))
    }
}

// ── 容器 ─────────────────────────────────────────────────────────────

/// 白卡片
pub fn card(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(14))
        .show(ui, add);
}

/// Full-width cards for page sections; leave compact inline cards unchanged.
pub fn section_card(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    card(ui, |ui| { ui.set_width(ui.available_width()); add(ui); });
}

/// 统计卡：标签 + 大数字 + 副文案（三行）
///
/// 【易错点 · 勿回退】数值与副文案必须**分行**。
/// 2026-11-12 实测：旧实现把 `value`（20px）与 `sub`（11.5px）放在同一个
/// `ui.horizontal` 里，中间只有 `item_spacing` 的 8px，渲染成
/// 「6 5 健康」「17 16 可用」「98.9% 2,967 次成功」——用户与视觉模型都会
/// 读成「65 健康」「1716 可用」。分行是唯一不会被误读的排法，
/// 不要为了省 14px 高度把它们改回同一行。
pub fn stat_card(ui: &mut Ui, width: f32, label: &str, value: &str, sub: &str, color: Color32) {
    Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(14, 10))
        .show(ui, |ui| {
            // `width` 是卡片外框占位宽度：扣掉左右各 14 的内边距 + 1px 描边，
            // 否则 N 张卡会超出可用宽度
            ui.set_width((width - 28.0 - 2.0).max(40.0));
            ui.label(RichText::new(label).size(12.5).color(TEXT_MUTED));
            ui.add_space(3.0);
            ui.label(RichText::new(value).size(24.0).strong().color(color));
            // 副文案行始终占位：同一排卡片高度必须一致，否则描边高低不齐
            ui.add_space(1.0);
            if sub.is_empty() {
                ui.add_space(14.0);
            } else {
                ui.label(RichText::new(sub).size(11.0).color(TEXT_MUTED));
            }
        });
}

/// Choose columns from real painted text widths, not a viewport-size guess.
/// The outside inset is supplied by the actual card renderer (including its stroke).
/// Values remain at their original font size. Descriptive text may wrap, but
/// never forces all other cards to span the full window just because it is long.
pub(crate) fn stat_columns(ui: &Ui, cards: &[(&str, String, String, Color32)],
    value_font: FontId, frame_inset: f32) -> usize {
    let text_width = |text: &str, font: FontId| {
        ui.painter().layout_no_wrap(text.to_owned(), font, Color32::WHITE).size().x
    };
    let min_outer = cards.iter().map(|(label, value, sub, _)| {
        let label_width = text_width(label, FontId::proportional(12.5)).min(240.0);
        let sub_width = text_width(sub, FontId::proportional(11.5)).min(240.0);
        (text_width(value, value_font.clone()).max(label_width).max(sub_width) + frame_inset + 4.0)
            .max(200.0)
    }).fold(200.0_f32, f32::max);
    let gap = ui.spacing().item_spacing.x;
    let width = ui.available_width();
    let preferred = if cards.len() == 3 { 3 } else { cards.len().min(4) };
    [preferred, 2, 1].into_iter()
        .find(|&n| n > 0 && n <= cards.len().max(1)
            && width >= min_outer * n as f32 + gap * (n as f32 - 1.0))
        .unwrap_or(1)
}

/// Shared adaptive stat-card layout using the existing Light card renderer.
pub fn stat_grid(ui: &mut Ui, cards: &[(&str, String, String, Color32)]) {
    let cols = stat_columns(ui, cards, FontId::proportional(24.0), 30.0);
    for row in cards.chunks(cols) {
        ui.columns(cols, |columns| {
            for (i, (label, value, sub, color)) in row.iter().enumerate() {
                let width = columns[i].available_width();
                stat_card(&mut columns[i], width, label, value, sub, *color);
            }
        });
        ui.add_space(8.0);
    }
}

/// Page heading and action lane shared by both styles. Allocate only the
/// measured title/subtitle width that fits beside a flexible wrapped action lane.
/// Render the action closure once; measuring labels must not replay operations.
pub(crate) fn page_header_with(ui: &mut Ui, title: &str, subtitle: &str,
    title_size: f32, ink: Color32, muted_ink: Color32, right: impl FnOnce(&mut Ui)) {
    let title_px = ui.painter().layout_no_wrap(
        title.to_owned(), FontId::proportional(title_size), ink).size().x;
    let subtitle_px = ui.painter().layout_no_wrap(
        subtitle.to_owned(), egui::TextStyle::Small.resolve(ui.style()), muted_ink).size().x;
    let width = ui.available_width();
    let gap = ui.spacing().item_spacing.x;
    let min_heading = (title_px + 4.0).clamp(220.0, 340.0);
    const MIN_ACTION_LANE: f32 = 320.0;
    let heading = |ui: &mut Ui| {
        ui.add(Label::new(RichText::new(title).size(title_size).strong().color(ink)).wrap());
        if !subtitle.is_empty() {
            ui.add(Label::new(RichText::new(subtitle).small().color(muted_ink)).wrap());
        }
    };
    if width < min_heading + MIN_ACTION_LANE + gap {
        heading(ui);
        ui.horizontal_wrapped(right);
    } else {
        let max_heading = (width * 0.66).min(width - MIN_ACTION_LANE - gap).max(min_heading);
        let heading_width = (title_px.max(subtitle_px) + 4.0).clamp(min_heading, max_heading);
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(Vec2::new(heading_width, 0.0), Layout::top_down(Align::Min), |ui| {
                ui.set_width(heading_width);
                heading(ui);
            });
            // Use the remaining width rather than replaying action widgets to
            // measure them. Even if a translation grows, actions can wrap.
            let action_width = ui.available_width().max(0.0);
            ui.allocate_ui_with_layout(
                Vec2::new(action_width, ui.spacing().interact_size.y),
                Layout::right_to_left(Align::Center).with_main_wrap(true),
                |ui| {
                    ui.set_width(action_width);
                    right(ui);
                });
        });
    }
}

/// 页头：大标题 + 副标题 + 右侧操作区
pub fn page_header(ui: &mut Ui, title: &str, subtitle: &str, right: impl FnOnce(&mut Ui)) {
    page_header_with(ui, title, subtitle, 25.0, TEXT, TEXT_MUTED, right);
}

/// 小节标题 + 说明
pub fn section_title(ui: &mut Ui, title: &str, hint: &str) {
    ui.label(RichText::new(title).size(16.0).strong().color(TEXT));
    if !hint.is_empty() {
        ui.label(RichText::new(hint).small().color(TEXT_MUTED));
    }
}

pub fn divider(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, BORDER);
}

pub fn muted(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).small().color(TEXT_MUTED));
}

/// 键值行（左标签右值）
pub fn kv(ui: &mut Ui, label: &str, value: &str) {
    ui.horizontal(|ui| {
        ui.add_sized(
            [96.0, 18.0],
            egui::Label::new(RichText::new(label).small().color(TEXT_MUTED)).truncate(),
        );
        ui.label(RichText::new(value).small());
    });
}

/// 固定列宽容器
/// 注意：`allocate_ui_with_layout` 只按「内容宽度」收口（scope 用 min_rect 分配），
/// 内容比列窄时下一列会前移，导致整张表错位。必须显式 `set_width` 占满列宽。
pub fn col(ui: &mut Ui, width: f32, add: impl FnOnce(&mut Ui)) {
    ui.allocate_ui_with_layout(
        Vec2::new(width, 18.0),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.set_width(width);
            add(ui);
        },
    );
}

/// 表格行内零间距：列宽已含内边距，再叠 item_spacing 会把总宽撑出容器
pub fn no_spacing(ui: &mut Ui) {
    ui.spacing_mut().item_spacing.x = 0.0;
}

// ── 进度条：精确值 + 语义色 ──────────────────────────────────────────

/// 0..1 归一化进度条。条宽 = 列宽 − 数值文本实测宽度（不写死像素），
/// 数值精确到 2 位小数，颜色由调用方按语义给。
///
/// 不用 `egui::ProgressBar` 的默认填充色：浅色主题下它取 `visuals.selection.bg_fill`，
/// 偏深蓝，看着像黑。
pub fn axis_bar(ui: &mut Ui, value: f64, color: Color32) {
    let v = value.clamp(0.0, 1.0) as f32;
    let text = format!("{v:.2}");
    let font = FontId::proportional(11.0);
    let text_w = ui
        .painter()
        .layout_no_wrap(text.clone(), font.clone(), TEXT_MUTED)
        .size()
        .x;
    let gap = 6.0;
    let bar_w = (ui.available_width() - text_w - gap).max(8.0);
    let h = 16.0;
    no_spacing(ui);
    ui.horizontal(|ui| {
        no_spacing(ui);
        let (rect, _) = ui.allocate_exact_size(Vec2::new(bar_w, h), Sense::hover());
        let track = Rect::from_min_size(
            Pos2::new(rect.left(), rect.center().y - 3.0),
            Vec2::new(rect.width(), 6.0),
        );
        let p = ui.painter();
        p.rect_filled(track, 3.0, BORDER);
        p.rect_filled(
            Rect::from_min_size(track.min, Vec2::new(track.width() * v, 6.0)),
            3.0,
            color,
        );
        ui.add_space(gap);
        ui.add(Label::new(RichText::new(text).font(font).color(TEXT_MUTED)));
    });
}
/// 空状态
pub fn empty_state(ui: &mut Ui, title: &str, hint: &str) {
    Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(16, 28))
        .show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(title).size(14.0).color(TEXT_MUTED));
                ui.add_space(2.0);
                ui.label(RichText::new(hint).small().color(TEXT_MUTED));
            });
        });
}

// ── 图表 ─────────────────────────────────────────────────────────────

/// 折线 + 面积填充（网格 4 条）
pub fn sparkline(ui: &mut Ui, values: &[f32], height: f32, color: Color32) {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let p = ui.painter();
    let max = values.iter().cloned().fold(0.0f32, f32::max).max(1.0);
    for i in 0..=4 {
        let y = rect.top() + rect.height() * (i as f32 / 4.0);
        p.line_segment(
            [Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)],
            Stroke::new(1.0_f32, Color32::from_rgb(0xF0, 0xF0, 0xF0)),
        );
    }
    let n = values.len();
    if n == 0 {
        return;
    }
    let pts: Vec<Pos2> = values
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let x = if n == 1 {
                rect.left()
            } else {
                rect.left() + rect.width() * i as f32 / (n - 1) as f32
            };
            let y = rect.bottom() - (v / max) * rect.height() * 0.92;
            Pos2::new(x, y)
        })
        .collect();
    let mut area = pts.clone();
    area.push(Pos2::new(rect.right(), rect.bottom()));
    area.push(Pos2::new(rect.left(), rect.bottom()));
    p.add(egui::epaint::PathShape {
        points: area,
        closed: true,
        fill: color.gamma_multiply(0.10),
        stroke: Stroke::NONE.into(),
    });
    p.add(egui::Shape::line(pts, Stroke::new(1.8_f32, color)));
}

/// 横向条形：标签 + 条 + 数值
pub fn hbar(ui: &mut Ui, label: &str, value: f32, max: f32, color: Color32) {
    let w = ui.available_width();
    ui.horizontal(|ui| {
        ui.add_sized(
            [110.0, 18.0],
            egui::Label::new(RichText::new(label).small().color(TEXT)).truncate(),
        );
        let (rect, _) =
            ui.allocate_exact_size(Vec2::new((w - 170.0).max(40.0), 18.0), Sense::hover());
        let p = ui.painter();
        let track = egui::Rect::from_min_size(
            Pos2::new(rect.left(), rect.center().y - 3.0),
            Vec2::new(rect.width(), 6.0),
        );
        p.rect_filled(track, 3.0, SECONDARY);
        let ratio = if max > 0.0 {
            (value / max).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let fill = egui::Rect::from_min_size(track.min, Vec2::new(track.width() * ratio, 6.0));
        p.rect_filled(fill, 3.0, color);
        ui.label(
            RichText::new(format!("{:.0}", value))
                .small()
                .color(TEXT_MUTED),
        );
    });
}

/// 柱状图（堆叠：主值 + 错误值）。每根柱子对应一天，标签在下方。
pub fn bar_chart(
    ui: &mut Ui,
    items: &[(String, f32, f32)],
    height: f32,
    main: Color32,
    err: Color32,
) {
    if items.is_empty() {
        muted(ui, i18n::t("暂无数据"));
        return;
    }
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height + 14.0), Sense::hover());
    let chart = egui::Rect::from_min_size(rect.min, Vec2::new(width, height));
    let p = ui.painter();
    let max = items
        .iter()
        .map(|(_, v, e)| v.max(*e))
        .fold(0.0f32, f32::max)
        .max(1.0);
    for i in 0..=4 {
        let y = chart.top() + chart.height() * (i as f32 / 4.0);
        p.line_segment(
            [Pos2::new(chart.left(), y), Pos2::new(chart.right(), y)],
            Stroke::new(1.0_f32, Color32::from_rgb(0xF0, 0xF0, 0xF0)),
        );
    }
    let n = items.len();
    let slot = chart.width() / n as f32;
    let bw = (slot * 0.5).clamp(2.0, 40.0);
    for (i, (label, v, e)) in items.iter().enumerate() {
        let cx = chart.left() + slot * (i as f32 + 0.5);
        let h = (v / max) * chart.height() * 0.92;
        if h > 0.5 {
            p.rect_filled(
                egui::Rect::from_min_size(
                    Pos2::new(cx - bw / 2.0, chart.bottom() - h),
                    Vec2::new(bw, h),
                ),
                0.0,
                main.gamma_multiply(0.75),
            );
        }
        let eh = (e / max) * chart.height() * 0.92;
        if eh > 0.5 {
            p.rect_filled(
                egui::Rect::from_min_size(
                    Pos2::new(cx - bw / 2.0, chart.bottom() - eh),
                    Vec2::new(bw, eh),
                ),
                0.0,
                err,
            );
        }
        p.text(
            Pos2::new(cx, chart.bottom() + 2.0),
            egui::Align2::CENTER_TOP,
            label,
            egui::FontId::proportional(9.5),
            TEXT_MUTED,
        );
    }
}

/// 建一张数据表（`egui_extras::TableBuilder` 封装）。
///
/// - `cols` 直接收 `egui_extras::Column`（`Column` 是 `Copy`，不需要再包一层）
/// - 列宽由调用方决定：`Column::auto()` 按内容量、`Column::remainder()` 吃满剩余
/// - 所有列一律 `resizable(true)` —— 不锁死，任意一列都能拖
/// - id 里带上可用宽度，窗口缩放时重算基线，避免旧精确宽度把表格撑出容器
pub fn data_table<'a>(ui: &'a mut Ui, id: &str, cols: &[Column], max_h: f32) -> TableBuilder<'a> {
    data_table_v(ui, id, cols, max_h, ScrollBarVisibility::AlwaysVisible)
}

/// 同 [`data_table`]，但滚动条可见性由调用方决定。
/// `Hidden` = 不显示滚动条，滚轮/拖拽滚动仍可用（egui 语义）。
pub fn data_table_v<'a>(
    ui: &'a mut Ui,
    id: &str,
    cols: &[Column],
    max_h: f32,
    scrollbar: ScrollBarVisibility,
) -> TableBuilder<'a> {
    data_table_with_height(ui, id, cols, TableBodyHeight::Fill(max_h), scrollbar)
}

/// Vertical sizing is independent of the columns and the sticky header.
/// Fill retains the old dense-table viewport; Compact shrinks sparse lists
/// to their actual row height while keeping the same scrollable dense cap.
enum TableBodyHeight {
    Fill(f32),
    Compact { row_height: f32, row_count: usize, max_body_height: f32 },
}

impl TableBodyHeight {
    fn viewport(self, row_spacing: f32) -> (f32, bool) {
        match self {
            Self::Fill(max_h) => (max_h, false),
            Self::Compact { row_height, row_count, max_body_height } => {
                // TableBody::rows uses row_height + spacing.y per virtual row.
                // Include the last row's spacing as a guard; auto_shrink
                // removes any unused part instead of clipping its content.
                let natural = (row_height + row_spacing) * row_count as f32;
                (natural.min(max_body_height), true)
            }
        }
    }
}

/// Compact list with a capped internally scrolling body. Use the same row
/// height/count as `body.rows`; `header(height, ...)` allocates its own height.
pub(crate) fn compact_data_table<'a>(
    ui: &'a mut Ui,
    id: &str,
    cols: &[Column],
    row_height: f32,
    row_count: usize,
    max_body_height: f32,
) -> TableBuilder<'a> {
    data_table_with_height(ui, id, cols,
        TableBodyHeight::Compact { row_height, row_count, max_body_height },
        ScrollBarVisibility::AlwaysVisible)
}

fn data_table_with_height<'a>(
    ui: &'a mut Ui,
    id: &str,
    cols: &[Column],
    height: TableBodyHeight,
    scrollbar: ScrollBarVisibility,
) -> TableBuilder<'a> {
    let (max_h, shrink_y) = height.viewport(ui.spacing().item_spacing.y);
    // 表格滚动条：实心、占宽度、常驻可见（egui 0.34 的默认是 floating 且休眠时完全透明，
    // 所以表格看起来i18n::t("没有滚动条")）。这里显式把休眠透明度调回可见。
    let mut scroll = ScrollStyle::solid();
    scroll.dormant_handle_opacity = 0.75;
    scroll.dormant_background_opacity = 0.25;
    ui.style_mut().spacing.scroll = scroll;
    ui.spacing_mut().item_spacing.x = 8.0;
    let key = format!("visual-v2|{id}|{}", ui.available_width() as i32);
    let mut tb = TableBuilder::new(ui)
        .id_salt(key)
        .striped(true)
        .resizable(true)
        .cell_layout(Layout::left_to_right(Align::Center))
        .auto_shrink([false, shrink_y])
        .scroll_bar_visibility(scrollbar)
        .min_scrolled_height(0.0)
        .max_scroll_height(max_h);
    for c in cols {
        tb = tb.column(c.at_least(36.0).clip(true).resizable(true));
    }
    tb
}

/// 页面左右页边距（px）：全站只在这里定义一次，各页通过 `Frame` 复用。
pub const PAGE_PAD_X: i8 = 28;
/// 页面上下页边距（px）
pub const PAGE_PAD_Y: i8 = 14;

/// Shared horizontal page inset. Scale only the whitespace, not text or
/// controls, and avoid taking 56 points from the compact content width.
pub(crate) fn page_margin_x(ui: &Ui) -> i8 {
    let width = ui.available_width();
    if !width.is_finite() { return PAGE_PAD_X; }
    let compact = 14.0;
    (compact + ((width - 600.0) / 600.0).clamp(0.0, 1.0) * (f32::from(PAGE_PAD_X) - compact))
        .round() as i8
}

/// 页面外框：`egui::Frame` 统一页边距，不再每页手写 `Margin { .. }`。
pub fn page_frame(ui: &Ui) -> Frame {
    Frame::new().inner_margin(Margin::symmetric(page_margin_x(ui), PAGE_PAD_Y))
}

/// 页面骨架：页边距 + 纵向滚动。
/// 页面级滚动条用**浮动样式**：覆盖在内容上、不占宽度、仍可见可拖；
/// 表格自己的滚动条用默认样式（占宽度），两者互不干扰。
pub fn page(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    page_v(ui, ScrollBarVisibility::AlwaysVisible, add)
}

/// 同 [`page`]，但页面级滚动条可见性由调用方决定。
/// `AlwaysHidden` = 不显示页面滚动条（滚轮滚动仍可用）。
pub fn page_v(ui: &mut Ui, scrollbar: ScrollBarVisibility, add: impl FnOnce(&mut Ui)) {
    page_frame(ui).show(ui, |ui| {
        ui.style_mut().spacing.scroll = ScrollStyle::floating();
        ScrollArea::vertical()
            .auto_shrink([false, false])
            .scroll_bar_visibility(scrollbar)
            .show(ui, add);
    });
}

/// 下拉选择：`selected` 为 None 时显示「全部」并作为空选项。返回是否变更。
pub fn select_opt(
    ui: &mut Ui,
    id_salt: &str,
    width: f32,
    selected: &mut Option<String>,
    options: &[String],
    all_label: &str,
) -> bool {
    let before = selected.clone();
    let cur = selected.clone().unwrap_or_else(|| all_label.to_string());
    egui::ComboBox::from_id_salt(id_salt)
        .width(width)
        .selected_text(RichText::new(cur).size(12.5).color(TEXT))
        .show_ui(ui, |ui| {
            ui.selectable_value(selected, None, all_label);
            for o in options {
                ui.selectable_value(selected, Some(o.clone()), o.as_str());
            }
        });
    *selected != before
}

/// 表格行底部分隔线
pub fn row_line(ui: &mut Ui, rect: egui::Rect) {
    ui.painter().line_segment(
        [
            Pos2::new(rect.left(), rect.bottom()),
            Pos2::new(rect.right(), rect.bottom()),
        ],
        Stroke::new(1.0_f32, Color32::from_rgb(0xEF, 0xEF, 0xEF)),
    );
}

/// 时间戳（epoch 秒）→ 相对时间
pub fn ago(ts: Option<i64>) -> String {
    match ts {
        None => "—".to_string(),
        Some(t) => {
            let now = chrono::Utc::now().timestamp();
            let d = (now - t).max(0);
            if d < 60 {
                i18n::tf("{} 秒前", &[&d])
            } else if d < 3600 {
                i18n::tf("{} 分前", &[&(d / 60)])
            } else if d < 86400 {
                i18n::tf("{} 小时前", &[&(d / 3600)])
            } else {
                i18n::tf("{} 天前", &[&(d / 86400)])
            }
        }
    }
}

/// 时间戳 → 本地 yyyy-MM-dd HH:mm
pub fn fmt_dt(ts: Option<i64>) -> String {
    use chrono::TimeZone;
    match ts {
        None => "—".to_string(),
        Some(s) => chrono::Local
            .timestamp_opt(s, 0)
            .single()
            .map(|t| t.format("%Y-%m-%d %H:%M").to_string())
            .unwrap_or_else(|| "—".to_string()),
    }
}

// ── 格式化 ───────────────────────────────────────────────────────────
/// 千分位
pub fn fmt_num(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out.chars().rev().collect()
}

pub fn fmt_uptime(secs: u64) -> String {
    let d = secs / 86400;
    let h = (secs % 86400) / 3600;
    let m = (secs % 3600) / 60;
    if d > 0 {
        i18n::tf("{}天 {}时", &[&d, &h])
    } else if h > 0 {
        i18n::tf("{}时 {}分", &[&h, &m])
    } else {
        i18n::tf("{}分", &[&m])
    }
}

pub fn fmt_time(secs: Option<u64>) -> String {
    use chrono::TimeZone;
    match secs {
        None => "—".to_string(),
        Some(s) => chrono::Local
            .timestamp_opt(s as i64, 0)
            .single()
            .map(|t| t.format("%H:%M").to_string())
            .unwrap_or_else(|| "—".to_string()),
    }
}

pub fn fmt_latency(ms: Option<u64>) -> String {
    match ms {
        None => "—".to_string(),
        Some(m) if m >= 1000 => format!("{:.1} s", m as f64 / 1000.0),
        Some(m) => format!("{m} ms"),
    }
}

pub fn short(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(n).collect::<String>())
    }
}

/// 上下文窗口：token 数 → 128K / 1M
pub fn fmt_tokens(n: Option<u64>) -> String {
    match n {
        None => "—".to_string(),
        Some(v) if v >= 1_000_000 => format!("{:.1}M", v as f64 / 1_000_000.0),
        Some(v) if v >= 1000 => format!("{}K", v / 1000),
        Some(v) => format!("{v}"),
    }
}

// ── 表格行内按钮 ─────────────────────────────────────────────────────

/// 表格行内按钮的紧凑内边距。
///
/// egui 默认 `button_padding` 是 8×4，一个 14px 的图标按钮会被撑成 30×24，
/// 一行放 6 个操作按钮就吃掉 180px，把行高和列宽都挤变形。行内按钮统一走这个
/// 作用域，内边距压到 3×2，按钮尺寸交给图标字号和 `min_size` 决定。
pub fn compact<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.scope(|ui| {
        ui.spacing_mut().button_padding = Vec2::new(3.0, 2.0);
        add(ui)
    })
    .inner
}

#[cfg(test)]
mod shared_layout_tests {
    use super::*;
    use crate::ui::trace_page::observation_skin;

    // Look at the actual paint output, not at a hypothetical column calculation.
    fn text_rect(shapes: &[egui::epaint::ClippedShape], exact: &str) -> Rect {
        fn visit(shape: &egui::Shape, clip: Rect, exact: &str, found: &mut Vec<Rect>) {
            match shape {
                egui::Shape::Text(t) if t.galley.text() == exact => {
                    let bounds = t.galley.rect.translate(t.pos.to_vec2());
                    assert!(!t.galley.elided, "elided label: {exact}");
                    assert!(clip.expand(1.0).contains_rect(bounds), "clipped label: {exact}, {bounds:?} vs {clip:?}");
                    found.push(bounds);
                }
                egui::Shape::Vec(children) => {
                    for child in children { visit(child, clip, exact, found); }
                }
                _ => {}
            }
        }
        let mut found = Vec::new();
        for shape in shapes { visit(&shape.shape, shape.clip_rect, exact, &mut found); }
        assert_eq!(found.len(), 1, "expected exactly one visible label: {exact}");
        found[0]
    }

    fn containing_card(shapes: &[egui::epaint::ClippedShape], title: Rect, fill: Color32) -> Rect {
        fn visit(shape: &egui::Shape, title: Rect, fill: Color32, best: &mut Option<Rect>) {
            match shape {
                egui::Shape::Rect(r) if r.fill == fill && r.rect.contains_rect(title) => {
                    let area = |rect: Rect| rect.width() * rect.height();
                    if best.is_none_or(|old| area(r.rect) < area(old)) { *best = Some(r.rect); }
                }
                egui::Shape::Vec(children) => {
                    for child in children { visit(child, title, fill, best); }
                }
                _ => {}
            }
        }
        let mut best = None;
        for shape in shapes { visit(&shape.shape, title, fill, &mut best); }
        best.expect("painted KPI card")
    }

    fn input(width: f32) -> egui::RawInput {
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(width, 1200.0))),
            ..Default::default()
        }
    }

    fn context(dark: bool) -> egui::Context {
        let ctx = egui::Context::default();
        crate::theme::apply_light(&ctx);
        crate::theme::set_graphite(&ctx, dark);
        ctx
    }

    #[test]
    fn shared_kpi_grid_measures_exact_large_values_in_both_themes() {
        let cards = [
            ("Total accumulated input tokens", "1,303,000,000".to_owned(), "Input requests".to_owned(), BLUE),
            ("Total accumulated output tokens", "4,503,223,011".to_owned(), "Output requests".to_owned(), GREEN),
            ("Successful request count", "83,123,456".to_owned(), String::new(), TEXT),
            ("Upstream failure count", "429".to_owned(), "Known recorded errors".to_owned(), RED),
        ];
        for dark in [false, true] {
            for width in [1600.0, 900.0, 500.0] {
                let ctx = context(dark);
                let frame = ctx.run_ui(input(width), |ui| {
                    crate::theme::graphite::scope(ui, |ui| observation_skin::stat_grid(ui, &cards));
                });
                let fill = if dark { crate::theme::graphite::CARD } else { CARD };
                let mut bounds = Vec::new();
                for (title, value, _, _) in &cards {
                    let label = text_rect(&frame.shapes, title);
                    let panel = containing_card(&frame.shapes, label, fill);
                    let number = text_rect(&frame.shapes, value);
                    assert!(panel.expand(1.0).contains_rect(number), "number outside own KPI card: {number:?} vs {panel:?}");
                    for previous in &bounds {
                        let intersection = panel.intersect(*previous);
                        assert!(intersection.width() <= 1.0 || intersection.height() <= 1.0,
                            "KPI cards overlap at width {width}: {panel:?} vs {previous:?}");
                    }
                    bounds.push(panel);
                }
                if width == 1600.0 {
                    assert!(bounds.windows(2).all(|pair| (pair[0].top()-pair[1].top()).abs() < 3.0));
                } else if width == 500.0 {
                    assert!(bounds.last().unwrap().top() > bounds[0].bottom() - 1.0);
                }
            }
        }
    }

    #[test]
    fn shared_page_header_wraps_actions_without_hiding_or_duplicate_dispatch() {
        let title = "Gateway models and reliability statistics";
        let subtitle = "Detailed observations of independent controls, configuration revisions, failure history and upstream service availability";
        let actions = ["Refresh available model catalogue", "Pause diagnostic polling", "Inspect last recorded response"];
        for dark in [false, true] {
            for width in [1600.0, 900.0, 500.0] {
                let ctx = context(dark);
                let mut calls = 0;
                let frame = ctx.run_ui(input(width), |ui| {
                    crate::theme::graphite::scope(ui, |ui| observation_skin::page_header(ui, title, subtitle, |ui| {
                        calls += 1;
                        for action in actions { let _ = ui.button(action); }
                    }));
                });
                assert_eq!(calls, 1, "action closure must not be replayed to measure its size");
                let heading = text_rect(&frame.shapes, title);
                let explanation = text_rect(&frame.shapes, subtitle);
                let mut prior_actions = Vec::new();
                for action in actions {
                    let label = text_rect(&frame.shapes, action);
                    for other in [heading, explanation].into_iter().chain(prior_actions.iter().copied()) {
                        let intersection = label.intersect(other);
                        assert!(intersection.width() <= 1.0 || intersection.height() <= 1.0, "page header overlaps {action}");
                    }
                    if width == 500.0 {
                        assert!(label.top() >= explanation.bottom()-1.0, "compact action must follow the heading");
                    } else if width == 1600.0 {
                        assert!(label.left() >= heading.right()-1.0, "wide action lane must stay after title");
                    }
                    prior_actions.push(label);
                }
            }
        }
    }

    #[test]
    fn responsive_page_frame_retains_content_width_in_both_themes() {
        for dark in [false, true] {
            for (width, expected) in [(500.0, 14), (900.0, 21), (1600.0, 28)] {
                let ctx = context(dark);
                let _ = ctx.run_ui(input(width), |ui| {
                    crate::theme::graphite::scope(ui, |ui| {
                        let available = ui.available_width();
                        let pad = page_margin_x(ui);
                        assert!((i16::from(pad) - expected).abs() <= 1, "unexpected responsive inset");
                        page_frame(ui).show(ui, |ui| {
                            assert!((ui.available_width() - (available - 2.0 * f32::from(pad))).abs() <= 2.0,
                                "content width must account for only the shared inset");
                        });
                    });
                });
            }
        }
    }
    #[test]
    fn compact_data_tables_shrink_sparse_rows_and_preserve_dense_scroll_in_both_themes() {
        // Measure actual painted table/header/footer placement, not an
        // assumed card height. Two fixed-row geometries mirror the catalog
        // and metadata lists; empty lists can either omit tables (as those
        // pages do) or render a header with no body.
        for dark in [false, true] {
            for width in [1600.0, 500.0] {
                for (header_h, row_h, cap) in [(28.0, 33.0, 390.0), (30.0, 30.0, 460.0), (30.0, 30.0, 300.0)] {
                    for count in [0usize, 1, 4, 120] {
                        let render = |compact: bool, offset: f32| {
                            let ctx = context(dark);
                            let mut bounds = (0.0, 0.0, 0.0, 0.0);
                            let mut visited = Vec::new();
                            let mut frame = None;
                            // Give column/scroll state a complete UI pass
                            // before checking only the final visible paint.
                            for _ in 0..2 {
                                frame = Some(ctx.run_ui(input(width), |ui| {
                                    visited.clear();
                                    crate::theme::graphite::scope(ui, |ui| {
                                        let spacing = ui.spacing().item_spacing.y;
                                        let cols = [Column::initial(124.0), Column::remainder()];
                                        let table = if compact {
                                            compact_data_table(ui, "height-test", &cols, row_h, count, cap)
                                        } else {
                                            data_table(ui, "height-test", &cols, cap)
                                        };
                                        let output = table.vertical_scroll_offset(offset)
                                            .header(header_h, |mut header| {
                                                header.col(|ui| { ui.label("Table heading"); });
                                                header.col(|ui| { ui.label("Value"); });
                                            })
                                            .body(|body| {
                                                body.rows(row_h, count, |mut row| {
                                                    let n = row.index();
                                                    visited.push(n);
                                                    row.col(|ui| { ui.label(format!("Row {n:03}")); });
                                                    row.col(|ui| { ui.label("ok"); });
                                                });
                                            });
                                        bounds = (output.inner_rect.height(), output.content_size.y,
                                            ui.cursor().top() - output.inner_rect.top(), spacing);
                                        ui.label("Following panel");
                                    });
                                }));
                            }
                            (frame.unwrap(), bounds, visited)
                        };
                        let (frame, (viewport, content, occupied, spacing), visited) = render(true, 0.0);
                        let (_, (fill_viewport, _, fill_occupied, _), _) = render(false, 0.0);
                        let stride = row_h + spacing;
                        let natural = stride * count as f32;
                        let case = format!("dark={dark} width={width} header={header_h} row={row_h} cap={cap} count={count}");
                        let heading = text_rect(&frame.shapes, "Table heading");
                        let following = text_rect(&frame.shapes, "Following panel");
                        assert!(following.top() >= heading.bottom() - 1.0, "{case}: footer overlaps header");
                        assert!(viewport <= cap + 1.0, "{case}: viewport cap violated: {viewport}");
                        assert!((fill_viewport-cap).abs() <= 1.0, "{case}: old fill viewport changed: {fill_viewport}");
                        if count <= 4 {
                            assert_eq!(visited, (0..count).collect::<Vec<_>>(), "{case}: sparse rows missing");
                            assert!(viewport <= natural + 1.0 && occupied <= natural + spacing * 2.0 + 2.0,
                                "{case}: sparse body still wastes space: {viewport}, {occupied}");
                            assert!(fill_occupied - occupied >= 80.0, "{case}: compact did not free sparse space");
                            if count > 0 {
                                let last = text_rect(&frame.shapes, &format!("Row {:03}", count-1));
                                assert!(following.top() >= last.bottom()-1.0 &&
                                    following.top()-last.bottom() <= stride+spacing+2.0,
                                    "{case}: last row and next panel overlap or have a blank band");
                            }
                        } else {
                            assert!((viewport-cap).abs() <= 1.0 && (occupied-fill_occupied).abs() <= 2.0,
                                "{case}: dense viewport changed: {viewport}, {occupied}, {fill_occupied}");
                            assert!(content >= natural-stride-2.0 && visited.len() < count && visited.first() == Some(&0),
                                "{case}: dense table content/virtualization changed: {content}, visited={visited:?}");
                            let (_, (_, _, scrolled_occupied, _), scrolled) = render(true, 60.0*stride);
                            assert!(scrolled.first().is_some_and(|n| *n >= 59) && scrolled.len() < count &&
                                (scrolled_occupied-occupied).abs() <= 2.0,
                                "{case}: dense scrolling no longer visits distant rows: {scrolled:?}");
                        }
                    }
                }
            }
        }
    }

}


#[cfg(test)]
pub(crate) mod surface_paint_test_support {
    use super::*;

    pub(crate) fn assert_ink(shapes: &[egui::epaint::ClippedShape], text: &str, wanted: Color32) {
        fn visit(shape: &egui::Shape, clip: Rect, text: &str, wanted: Color32, hits: &mut usize) {
            match shape {
                egui::Shape::Text(t) if t.galley.text() == text => {
                    assert!(clip.intersects(t.galley.rect.translate(t.pos.to_vec2())), "{text} not visible");
                    for section in &t.galley.job.sections {
                        let color = t.override_text_color.unwrap_or_else(|| {
                            if section.format.color == Color32::PLACEHOLDER { t.fallback_color }
                            else { section.format.color }
                        });
                        assert_eq!(color, wanted, "ink for {text}");
                    }
                    *hits += 1;
                }
                egui::Shape::Vec(children) => for child in children { visit(child, clip, text, wanted, hits); },
                _ => {}
            }
        }
        let mut hits = 0;
        for shape in shapes { visit(&shape.shape, shape.clip_rect, text, wanted, &mut hits); }
        assert!(hits > 0, "no painted text: {text}");
    }

    pub(crate) fn assert_fill(shapes: &[egui::epaint::ClippedShape], wanted: Color32) {
        fn has(shape: &egui::Shape, color: Color32) -> bool {
            match shape {
                egui::Shape::Rect(rect) => rect.fill == color,
                egui::Shape::Vec(children) => children.iter().any(|s| has(s, color)),
                _ => false,
            }
        }
        assert!(shapes.iter().any(|s| has(&s.shape, wanted)), "missing painted fill {wanted:?}");
    }

    pub(crate) fn context(dark: bool) -> egui::Context {
        let ctx = egui::Context::default();
        crate::theme::apply_light(&ctx);
        crate::theme::set_graphite(&ctx, dark);
        ctx
    }

    pub(crate) fn input(width: f32) -> egui::RawInput {
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(width, 1200.0))),
            ..Default::default()
        }
    }

    fn contrast(a: Color32, b: Color32) -> f64 {
        fn l(c: Color32) -> f64 {
            let lin = |v: u8| { let x = f64::from(v) / 255.0;
                if x <= 0.04045 { x / 12.92 } else { ((x + 0.055) / 1.055).powf(2.4) } };
            0.2126 * lin(c.r()) + 0.7152 * lin(c.g()) + 0.0722 * lin(c.b())
        }
        (l(a).max(l(b)) + 0.05) / (l(a).min(l(b)) + 0.05)
    }

    #[test]
    fn scoped_surface_badges_and_selected_chips_paint_contrasting_ink() {
        use crate::theme::graphite as g;
        use super::surface::{self, Tone};
        for dark in [false, true] {
            let ctx = context(dark);
            let p = g::palette(&ctx);
            let output = ctx.run_ui(input(900.0), |ui| g::scope(ui, |ui| {
                surface::badge(ui, "Error 错误", Tone::Error);
                surface::badge(ui, "Warning 警告", Tone::Warning);
                surface::badge(ui, "Healthy 健康", Tone::Success);
                surface::badge(ui, "Unknown 未知", Tone::Neutral);
                surface::badge(ui, "Info 信息", Tone::Info);
                surface::chip(ui, "Selected 已选", true);
                surface::chip(ui, "Unselected 未选", false);
                surface::choice(ui, true, "Selected option 已选项");
            }));
            for (label, ink) in [("Error 错误", p.red), ("Warning 警告", p.amber),
                ("Healthy 健康", p.green), ("Unknown 未知", p.text_muted), ("Info 信息", p.blue),
                ("Unselected 未选", p.text)] {
                assert_ink(&output.shapes, label, ink);
                assert!(contrast(ink, p.secondary) >= 4.5, "{label}");
            }
            assert_ink(&output.shapes, "Selected 已选", p.on_accent);
            assert!(contrast(p.on_accent, p.primary) >= 4.5);
            let selected_ink = if dark { p.text } else { p.on_accent };
            let selected_fill = if dark { p.selected } else { p.primary };
            assert_ink(&output.shapes, "Selected option 已选项", selected_ink);
            assert!(contrast(selected_ink, selected_fill) >= 4.5);
            assert_fill(&output.shapes, p.secondary);
            assert_fill(&output.shapes, p.primary);
        }
    }
}
