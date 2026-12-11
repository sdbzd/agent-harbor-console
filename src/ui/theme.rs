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
