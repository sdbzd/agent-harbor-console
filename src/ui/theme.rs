use crate::kernel::i18n;
use egui::{Color32, CornerRadius, FontDefinitions, FontFamily, Stroke, TextStyle, Vec2};
use std::sync::Arc;

// freellmapi 调色板（oklch → 近似 sRGB）：近纯灰阶 + 语义彩点
pub const BG: Color32 = Color32::from_rgb(0xF1, 0xF5, 0xFA);
pub const SIDEBAR: Color32 = Color32::from_rgb(0xE7, 0xEE, 0xF7);
pub const CARD: Color32 = Color32::from_rgb(0xFF, 0xFF, 0xFF);
pub const SECONDARY: Color32 = Color32::from_rgb(0xEB, 0xF0, 0xF7);
pub const BORDER: Color32 = Color32::from_rgb(0xDF, 0xE5, 0xEC);
pub const TEXT: Color32 = Color32::from_rgb(0x14, 0x24, 0x38);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(0x61, 0x6D, 0x7D);
pub const PRIMARY: Color32 = Color32::from_rgb(0x07, 0x5D, 0xB5);
pub const GREEN: Color32 = Color32::from_rgb(0x16, 0xA3, 0x4A);
pub const AMBER: Color32 = Color32::from_rgb(0xD9, 0x77, 0x06);
pub const RED: Color32 = Color32::from_rgb(0xDC, 0x26, 0x26);
pub const BLUE: Color32 = Color32::from_rgb(0x25, 0x63, 0xEB);
pub const GRAY: Color32 = Color32::from_rgb(0x9C, 0xA3, 0xAF);

/// 共享 token（副 Muse 判定 2026-12-25）：card 圆角统一 10、padding 阶梯 8/12/14/18；
/// 两主题字号（Heading 18 vs 石墨 22、Body 13.5 vs 13）与圆角（window 10 vs 12、控件 6 vs 7）
/// 保留为主题 token，不强行统一；控件高度不强制 20（现 26/28，保可用性/触控）。
pub const CARD_RADIUS: u8 = 10;
pub const CARD_PADDING_LADDER: [i8; 4] = [8, 12, 14, 18];

/// 中文渲染：动态加载系统字体（微软雅黑 → 黑体 → 等线），exe 零增重。
/// 只 push 到字体族末尾作为回退——拉丁字符仍走 egui 内置字体。
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    // 图标字体：Phosphor 插入 Proportional 族索引 1（拉丁之后、中文之前）。
    // 行内操作按钮的编辑/复制/删除/详情/验证/恢复图标都从这里取。
    egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);

    let candidates: [(&str, &str); 3] = [
        ("msyh", "C:\\Windows\\Fonts\\msyh.ttc"),
        ("simhei", "C:\\Windows\\Fonts\\simhei.ttf"),
        ("dengxian", "C:\\Windows\\Fonts\\Deng.ttf"),
    ];
    for (name, path) in candidates {
        if let Ok(bytes) = std::fs::read(path) {
            fonts.font_data.insert(
                name.to_string(),
                Arc::new(egui::FontData::from_owned(bytes)),
            );
            fonts
                .families
                .entry(FontFamily::Proportional)
                .or_default()
                .push(name.to_string());
            fonts
                .families
                .entry(FontFamily::Monospace)
                .or_default()
                .push(name.to_string());
            break;
        }
    }
    ctx.set_fonts(fonts);
}

/// Native solid bars use widget background by default (egui 0.34.3).
/// The established card/background palette makes that nearly invisible; use
/// the existing foreground ink instead, without changing allocation or hit areas.
pub(crate) fn readable_solid_scroll() -> egui::style::ScrollStyle {
    let mut scroll=egui::style::ScrollStyle::solid();
    scroll.foreground_color=true;
    scroll
}

/// Floating bars remain non-allocating and retain the native hover/drag
/// behavior, but an overflowing area has a visible resting handle.
pub(crate) fn readable_floating_scroll() -> egui::style::ScrollStyle {
    let mut scroll=egui::style::ScrollStyle::floating();
    scroll.floating_width=4.0;
    scroll.dormant_handle_opacity=0.85;
    scroll.active_handle_opacity=0.90;
    scroll.dormant_background_opacity=0.25;
    scroll
}

pub fn apply_light(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Light);
    ctx.global_style_mut(|style| {
        style.text_styles = [
            (TextStyle::Heading, egui::FontId::proportional(18.0)),
            (TextStyle::Body, egui::FontId::proportional(13.5)),
            (TextStyle::Button, egui::FontId::proportional(13.0)),
            (TextStyle::Small, egui::FontId::proportional(11.5)),
            (
                TextStyle::Monospace,
                egui::FontId::new(12.5, FontFamily::Monospace),
            ),
        ]
        .into();
        style.spacing.item_spacing = Vec2::new(8.0, 6.0);
        style.spacing.button_padding = Vec2::new(9.0, 4.0);
        style.spacing.interact_size.y = 26.0;
        style.spacing.scroll = readable_floating_scroll();
        let v = &mut style.visuals;
        v.override_text_color = Some(TEXT);
        v.faint_bg_color = Color32::from_rgb(0xF4, 0xF7, 0xFB);
        v.hyperlink_color = PRIMARY;
        v.panel_fill = BG;
        v.window_fill = CARD;
        v.extreme_bg_color = CARD; // 输入框白底（描边来自 widget.bg_stroke）
        let border = Stroke::new(1.0_f32, BORDER);
        v.widgets.noninteractive.bg_stroke = border;
        v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT);
        v.widgets.inactive.bg_fill = CARD;
        v.widgets.inactive.weak_bg_fill = CARD;
        v.widgets.inactive.bg_stroke = border;
        v.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT);
        v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(0x9B, 0xB8, 0xD5));
        v.widgets.hovered.bg_fill = SECONDARY;
        v.widgets.hovered.weak_bg_fill = SECONDARY;
        v.widgets.active.bg_fill = Color32::from_rgb(0xD5, 0xE5, 0xF6);
        v.widgets.active.weak_bg_fill = v.widgets.active.bg_fill;
        v.selection.bg_fill = PRIMARY;
        v.selection.stroke = Stroke::new(1.0_f32, Color32::WHITE);
        v.window_corner_radius = CornerRadius::same(10);
        v.menu_corner_radius = CornerRadius::same(8);
        for w in [
            &mut v.widgets.noninteractive,
            &mut v.widgets.inactive,
            &mut v.widgets.hovered,
            &mut v.widgets.active,
            &mut v.widgets.open,
        ] {
            w.corner_radius = CornerRadius::same(6);
        }
    });
}

pub fn key_status_meta(status: &str) -> (&'static str, Color32) {
    match status {
        "available" => (i18n::t("健康"), GREEN),
        "probing" => (i18n::t("探测中"), BLUE),
        "pending_config" => (i18n::t("待加载"), GRAY),
        "rate_limited" => (i18n::t("限流"), AMBER),
        "cooldown" => (i18n::t("冷却"), AMBER),
        "disabled" => (i18n::t("已禁用"), GRAY),
        _ => (i18n::t("未知"), GRAY),
    }
}

/// 把 key 的 `availability_reason` 翻成中文。
///
/// 为什么需要它：`key_status_meta` 只回答「能不能用」，不回答「为什么」。
/// 401 的 `auth_failed` 和 429 的 `quota_exhausted` 在状态词上都可能是「已禁用」/
/// 「限流」，但处置方式完全不同 —— 前者要换 key，后者要等额度。
/// 分不清这两件事，用户就只能猜。
pub fn key_reason_label(reason: &str) -> Option<&'static str> {
    match reason {
        "auth_failed" => Some(i18n::t("鉴权失败")),
        "operator_disabled" => Some(i18n::t("手动停用")),
        "quota_exhausted" => Some(i18n::t("配额耗尽")),
        "rate_limited" => Some(i18n::t("限流")),
        "real_model_unavailable" => Some(i18n::t("模型不可用")),
        "real_model_rate_limited" => Some(i18n::t("模型限流")),
        "transient_failures" => Some(i18n::t("临时故障")),
        // F1 内容废冷却（keyhub/mod.rs:898）：reason 形如 quality_waste:reasoning_only。
        // 前缀匹配——类别跟着后缀走，别把新类别落成「未知」。
        r if r.starts_with("quality_waste:") => {
            Some(i18n::t("内容废冷却"))
        }
        _ => None,
    }
}

pub fn provider_status_meta(computed: &str) -> (&'static str, Color32) {
    match computed {
        "healthy" => (i18n::t("健康"), GREEN),
        "degraded" => (i18n::t("降级"), AMBER),
        "exhausted" => (i18n::t("耗尽"), RED),
        "unhealthy" => (i18n::t("异常"), RED),
        "disabled" => (i18n::t("禁用"), GRAY),
        _ => (i18n::t("未知"), GRAY),
    }
}

/// 彩色状态圆点
pub fn dot(ui: &mut egui::Ui, color: Color32, r: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(r * 2.0), egui::Sense::hover());
    ui.painter().circle_filled(rect.center(), r, color);
}

// Graphite is scoped to the redesigned chrome and migrated content. Keep the
// legacy palette above until the remaining pages' explicit light surfaces
// and shared widgets are migrated; a global dark-mode toggle would not fix them.
pub fn prefers_graphite(ctx: &egui::Context) -> bool {
    ctx.data(|data| data.get_temp::<bool>(egui::Id::new("harbor_console_graphite"))).unwrap_or(false)
}

pub(crate) fn set_graphite(ctx: &egui::Context, enabled: bool) {
    ctx.data_mut(|data| data.insert_temp(egui::Id::new("harbor_console_graphite"), enabled));
    ctx.request_repaint();
}

pub mod graphite {
    use egui::{Color32, CornerRadius, Stroke, TextStyle, Vec2};

    pub const BG: Color32 = Color32::from_rgb(0x07, 0x09, 0x0D);
    pub const CARD: Color32 = Color32::from_rgb(0x0D, 0x11, 0x17);
    pub const SECONDARY: Color32 = Color32::from_rgb(0x13, 0x19, 0x22);
    pub const RAISED: Color32 = Color32::from_rgb(0x19, 0x22, 0x30);
    pub const BORDER: Color32 = Color32::from_rgb(0x26, 0x32, 0x43);
    pub const TEXT: Color32 = Color32::from_rgb(0xE8, 0xEE, 0xF5);
    pub const TEXT_MUTED: Color32 = Color32::from_rgb(0x94, 0xA3, 0xB8);
    pub const PRIMARY: Color32 = Color32::from_rgb(0x38, 0xBD, 0xF8);
    pub const GREEN: Color32 = Color32::from_rgb(0x34, 0xD3, 0x99);
    pub const AMBER: Color32 = Color32::from_rgb(0xFB, 0xBF, 0x24);
    pub const RED: Color32 = Color32::from_rgb(0xFB, 0x71, 0x85);
    pub const BLUE: Color32 = PRIMARY;
    pub const GRAY: Color32 = TEXT_MUTED;
    pub const ON_ACCENT: Color32 = BG;
    pub const SELECTED: Color32 = Color32::from_rgb(0x12, 0x2A, 0x38);


    #[derive(Clone, Copy)]
    pub struct Palette {
        pub bg: Color32,
        pub card: Color32,
        pub secondary: Color32,
        pub raised: Color32,
        pub border: Color32,
        pub text: Color32,
        pub text_muted: Color32,
        pub primary: Color32,
        pub green: Color32,
        pub amber: Color32,
        pub red: Color32,
        pub blue: Color32,
        pub gray: Color32,
        pub on_accent: Color32,
        pub selected: Color32,
    }

    pub fn palette(ctx: &egui::Context) -> Palette {
        palette_for_graphite(super::prefers_graphite(ctx))
    }

    /// Resolve the actual local page scope, not the persisted preference.
    /// Legacy surfaces remain light while the navigation may already be dark.
    pub(crate) fn palette_for_ui(ui: &egui::Ui) -> Palette {
        palette_for_graphite(is_graphite_ui(ui))
    }

    pub(crate) fn is_graphite_ui(ui: &egui::Ui) -> bool {
        ui.visuals().dark_mode && ui.visuals().panel_fill == BG
    }

    fn palette_for_graphite(dark: bool) -> Palette {
        if dark { Palette {
            bg: BG,
            card: CARD,
            secondary: SECONDARY,
            raised: RAISED,
            border: BORDER,
            text: TEXT,
            text_muted: TEXT_MUTED,
            primary: PRIMARY,
            green: GREEN,
            amber: AMBER,
            red: RED,
            blue: BLUE,
            gray: GRAY,
            on_accent: ON_ACCENT,
            selected: SELECTED,
        } } else { Palette {
            bg: super::BG,
            card: super::CARD,
            secondary: super::SECONDARY,
            raised: super::SIDEBAR,
            border: super::BORDER,
            text: super::TEXT,
            text_muted: super::TEXT_MUTED,
            primary: super::PRIMARY,
            green: Color32::from_rgb(0x0F, 0x71, 0x3A),
            amber: Color32::from_rgb(0x95, 0x57, 0x08),
            red: Color32::from_rgb(0xB8, 0x1F, 0x37),
            blue: super::PRIMARY,
            gray: super::GRAY,
            on_accent: Color32::WHITE,
            selected: super::SECONDARY,
        } }
    }

    pub fn page<R>(ui: &mut egui::Ui, render: impl FnOnce(&mut egui::Ui) -> R) -> R {
        scope(ui, |ui| {
            let background = ui.visuals().panel_fill;
            egui::Frame::new().fill(background).show(ui, |ui| {
                let available = ui.available_size();
                if available.x.is_finite() { ui.set_min_width(available.x); }
                if available.y.is_finite() { ui.set_min_height(available.y); }
                render(ui)
            }).inner
        })
    }

    pub fn scope<R>(ui: &mut egui::Ui, render: impl FnOnce(&mut egui::Ui) -> R) -> R {
        if !super::prefers_graphite(ui.ctx()) { return render(ui); }
        ui.scope(|ui| {
            let style = ui.style_mut();
            style.text_styles.insert(TextStyle::Heading, egui::FontId::proportional(22.0));
            style.text_styles.insert(TextStyle::Body, egui::FontId::proportional(13.0));
            let v = &mut style.visuals;
            *v = egui::Visuals::dark();
            v.panel_fill = BG;
            v.window_fill = CARD;
            v.extreme_bg_color = BG;
            v.faint_bg_color = SECONDARY;
            v.hyperlink_color = PRIMARY;
            v.weak_text_color = Some(TEXT_MUTED);
            v.warn_fg_color = AMBER;
            v.error_fg_color = RED;
            v.selection.bg_fill = SELECTED;
            v.selection.stroke = Stroke::new(1.0, TEXT);
            v.window_corner_radius = CornerRadius::same(12);
            v.menu_corner_radius = CornerRadius::same(8);
            v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
            v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
            for (w, fill, border) in [
                (&mut v.widgets.inactive, CARD, BORDER),
                (&mut v.widgets.hovered, SECONDARY, PRIMARY),
                (&mut v.widgets.active, SELECTED, PRIMARY),
                (&mut v.widgets.open, RAISED, PRIMARY),
            ] {
                w.corner_radius = CornerRadius::same(7);
                w.bg_fill = fill;
                w.weak_bg_fill = fill;
                w.bg_stroke = Stroke::new(1.0, border);
                w.fg_stroke = Stroke::new(1.0, TEXT);
            }
            style.spacing.item_spacing = Vec2::new(7.0, 5.0);
            style.spacing.button_padding = Vec2::new(9.0, 4.0);
            style.spacing.interact_size.y = 28.0;
            render(ui)
        }).inner
    }

    pub fn semantic_color(ctx: &egui::Context, color: Color32) -> Color32 {
        let p = palette(ctx);
        match color {
            super::RED | RED => p.red,
            super::AMBER | AMBER => p.amber,
            super::GREEN | GREEN => p.green,
            super::BLUE | super::PRIMARY | BLUE => p.blue,
            _ => p.text_muted,
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn selecting_a_style_changes_palette_without_changing_other_contexts() {
            let ctx = egui::Context::default();
            let other = egui::Context::default();
            assert_eq!(palette(&ctx).card, crate::theme::CARD);
            crate::theme::set_graphite(&ctx, true);
            assert_eq!(palette(&ctx).card, CARD);
            assert_eq!(palette(&other).card, crate::theme::CARD);
            crate::theme::set_graphite(&ctx, false);
            assert_eq!(palette(&ctx).card, crate::theme::CARD);
        }

        #[test]
        fn local_palette_follows_actual_scope_without_leaking_preference() {
            let ctx = egui::Context::default();
            crate::theme::apply_light(&ctx);
            crate::theme::set_graphite(&ctx, true);
            let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
                assert_eq!(palette(&ctx).card, CARD);
                assert_eq!(palette_for_ui(ui).card, crate::theme::CARD);
                scope(ui, |ui| {
                    assert_eq!(palette_for_ui(ui).card, CARD);
                    assert_eq!(palette_for_ui(ui).on_accent, ON_ACCENT);
                });
                assert_eq!(palette_for_ui(ui).card, crate::theme::CARD);
            });
            crate::theme::set_graphite(&ctx, false);
            let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
                assert_eq!(palette_for_ui(ui).card, crate::theme::CARD);
                // Local visuals can be graphite independent of a stale pref.
                ui.scope(|ui| {
                    *ui.visuals_mut() = egui::Visuals::dark();
                    ui.visuals_mut().panel_fill = BG;
                    assert_eq!(palette_for_ui(ui).card, CARD);
                });
                assert_eq!(palette_for_ui(ui).card, crate::theme::CARD);
            });
        }

        fn luminance(color: Color32) -> f64 {
            fn linear(channel: u8) -> f64 {
                let c = f64::from(channel) / 255.0;
                if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
            }
            0.2126 * linear(color.r()) + 0.7152 * linear(color.g()) + 0.0722 * linear(color.b())
        }

        #[test]
        fn native_scrollbars_paint_contrasting_resting_handles_without_allocation_change() {
            use egui::containers::scroll_area::ScrollBarVisibility;
            let old_solid=egui::style::ScrollStyle::solid();
            let old_float=egui::style::ScrollStyle::floating();
            let solid=crate::theme::readable_solid_scroll();
            let floating=crate::theme::readable_floating_scroll();
            assert_eq!(solid.allocated_width(),old_solid.allocated_width());
            assert_eq!(floating.allocated_width(),old_float.allocated_width());
            assert_eq!(solid.bar_width,old_solid.bar_width);
            assert_eq!(floating.bar_width,old_float.bar_width);
            assert!(solid.foreground_color && floating.foreground_color);
            // Read the actual native bar rectangles. No custom painted thumb,
            // no pointer hover, no guessed geometry, no external service.
            fn count_handles(shape:&egui::Shape,clip:egui::Rect,color:Color32,
                             horizontal:bool,cross:f32,viewport:f32)->usize {
                match shape {
                    egui::Shape::Rect(r) if r.fill==color => {
                        let (cross_size,along)=if horizontal {
                            (r.rect.height(),r.rect.width())
                        } else {
                            (r.rect.width(),r.rect.height())
                        };
                        ((cross_size-cross).abs()<=1.0 && along>=11.0 &&
                            along<viewport-1.0 && clip.expand(1.0).contains_rect(r.rect)) as usize
                    }
                    egui::Shape::Vec(children)=>children.iter()
                        .map(|s|count_handles(s,clip,color,horizontal,cross,viewport)).sum(),
                    _=>0,
                }
            }
            for dark in [false,true] {
                for (style,cross,alpha) in [(solid,solid.bar_width,1.0),
                    (floating,floating.floating_width,floating.dormant_handle_opacity)] {
                    for horizontal in [false,true] {
                        for dense in [false,true] {
                            let ctx=egui::Context::default();
                            crate::theme::apply_light(&ctx);
                            crate::theme::set_graphite(&ctx,dark);
                            let mut ink=Color32::TRANSPARENT;
                            let mut track=Color32::TRANSPARENT;
                            let mut viewport=0.0;
                            let mut content_axis=0.0;
                            let mut frame=None;
                            // Let native show-factor animation settle, with no mouse input.
                            for tick in 0..4 {
                                frame=Some(ctx.run_ui(egui::RawInput{
                                    screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(420.0,300.0))),
                                    time:Some(f64::from(tick)*0.20),..Default::default()
                                },|ui|scope(ui,|ui| {
                                    ui.style_mut().spacing.scroll=style;
                                    ink=ui.visuals().widgets.inactive.fg_stroke.color;
                                    track=ui.visuals().extreme_bg_color;
                                    let output=egui::ScrollArea::new([horizontal,!horizontal])
                                        .id_salt("readable-bar-native")
                                        .max_width(200.0).max_height(140.0)
                                        .min_scrolled_width(0.0).min_scrolled_height(0.0)
                                        .auto_shrink([false,false])
                                        .scroll_bar_visibility(ScrollBarVisibility::VisibleWhenNeeded)
                                        .show(ui,|ui| {
                                            let long=if dense {600.0}else{40.0};
                                            ui.allocate_space(if horizontal {egui::vec2(long,60.0)}else{egui::vec2(120.0,long)});
                                        });
                                    viewport=if horizontal{output.inner_rect.width()}else{output.inner_rect.height()};
                                    content_axis=if horizontal{output.content_size.x}else{output.content_size.y};
                                })));
                            }
                            let a=luminance(ink);
                            let b=luminance(track);
                            assert!((a.max(b)+0.05)/(a.min(b)+0.05)>=3.0,
                                "resting handle must contrast with established theme track");
                            let frame=frame.unwrap();
                            let painted=frame.shapes.iter().map(|s|
                                count_handles(&s.shape,s.clip_rect,ink.gamma_multiply(alpha),horizontal,cross,viewport)
                            ).sum::<usize>();
                            if dense {
                                assert!(content_axis>viewport+1.0);
                                assert_eq!(painted,1,"native resting thumb missing: dark={dark}, floating={}, horizontal={horizontal}",style.floating);
                            } else {
                                assert!(content_axis<=viewport+1.0);
                                assert_eq!(painted,0,"no fabricated overflow thumb");
                            }
                        }
                    }
                }
            }
        }

        #[test]
        fn meaningful_muted_and_status_text_keeps_small_text_contrast() {
            for panel in [BG, CARD, SECONDARY, RAISED, SELECTED] {
                for ink in [TEXT, TEXT_MUTED, PRIMARY, GREEN, AMBER, RED] {
                    assert!((luminance(ink) + 0.05) / (luminance(panel) + 0.05) >= 4.5);
                }
            }
        }
    }
}
