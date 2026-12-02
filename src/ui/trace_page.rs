// ㉕ 请求轨迹页（工作流可视化）：每条请求=一条工作流，节点=每次判定/尝试。
// 数据源 GET /admin/metadata/attempts/recent（真实 attempt 记录，非 mock）。
// 动画：egui painter 自绘——选中请求的时间线节点按 attempt_index 横排，
// 成功绿/失败红，失败节点呼吸脉冲（sin 透明度），连线流动虚线（按时间偏移）。
use crate::kernel::i18n;
use egui::{Color32, RichText, Sense, Stroke};
use serde::Deserialize;

use crate::theme;
use crate::widgets;

#[derive(Deserialize, Clone, Default)]
pub struct AttemptNode {
    pub attempt_index: i64,
    pub provider: String,
    pub model: String,
    #[serde(default)]
    pub key_id: String,
    pub success: bool,
    pub error_category: Option<String>,
    pub http_status: Option<i64>,
    pub error_message: Option<String>,
    /// 网关记账时间（秒）。用于把节点按时间正序排列——接口按 created_at DESC
    /// 返回，直接画会把时间线画反。
    #[serde(default)]
    pub created_at: i64,
}

#[derive(Deserialize, Clone, Default)]
pub struct RequestTrace {
    pub request_id: String,
    pub success: bool,
    pub attempts: Vec<AttemptNode>,
}


#[derive(Default)]
pub struct TraceState {
    pub traces: Vec<RequestTrace>,
    pub total: usize,
    pub expanded: Option<String>,
    pub loading: bool,
    pub err: Option<String>,
    pub anim_t: f32,
    pub initialized: bool,
    pub last_poll: Option<std::time::Instant>,
    /// ㉖ 链路诊断:输入模型 + 结果(原样 JSON)
    pub diag_model: String,
    pub diag: Option<serde_json::Value>,
    pub diag_loading: bool,
    pub diag_err: Option<String>,
}

pub enum TraceAction {
    None,
    Poll,
    /// ㉖ 诊断链路(携带模型名)
    Diagnose(String),
}

pub fn show(ui: &mut egui::Ui, st: &mut TraceState) -> TraceAction {
    let mut action = TraceAction::None;
    widgets::page_header(
        ui,
        i18n::t("请求轨迹"),
        i18n::t("每条请求=一条工作流；节点=每次渠道尝试。失败节点红色脉冲，兜底自动换道可见。"),
        |ui| {
            if ui.add_enabled(!st.loading, egui::Button::new(i18n::t("刷新"))).clicked() {
                action = TraceAction::Poll;
            }
            ui.add(
                egui::TextEdit::singleline(&mut st.diag_model)
                    .desired_width(200.0)
                    .hint_text(i18n::t("模型名(诊断链路)")),
            );
            if ui.add_enabled(!st.diag_loading && !st.diag_model.trim().is_empty(), egui::Button::new(i18n::t("诊断链路"))).clicked() {
                let m = st.diag_model.trim().to_string();
                if !m.is_empty() {
                    action = TraceAction::Diagnose(m);
                }
            }
        },
    );
    // ㉖ 诊断结果面板(只读白盒:解析形态/逐渠道判定/兜底链/放行开关)
    if st.diag_loading || st.diag.is_some() || st.diag_err.is_some() {
        draw_diagnostics(ui, st);
    }

    if let Some(err) = &st.err {
        ui.colored_label(theme::RED, i18n::tf("拉取失败: {}", &[&err]));
    }

    // ── 空态/加载中:占位工作流(ready 灰节点+流动)——没流量也能看清管线结构 ──
    if st.traces.is_empty() {
        if st.loading {
            ui.label(RichText::new(i18n::t("拉取轨迹中…")).weak());
        } else {
            ui.label(RichText::new(
                i18n::t("当前没有请求记录——下方是空闲状态的工作流管线（节点 ready）。发起一次请求，这里会出现真实轨迹。"),
            ).weak());
        }
        if st.err.is_none() {
            ui.add_space(8.0);
            draw_placeholder_pipeline(ui, &mut st.anim_t);
        }
        return action;
    }

    // ── 实时拓扑:请求→网关→渠道→key→云服务(流动箭头/线宽∝流量/失败闪烁) ──
    widgets::card(ui, |ui| {
        ui.label(RichText::new(i18n::t("实时拓扑 · 请求 → 网关 → 渠道 → key → 云服务")).strong());
        ui.label(RichText::new(i18n::t("箭头=数据流方向;线越粗流量越大;红闪=该链路有失败;新请求动态汇入")).weak().small());
        ui.add_space(4.0);
        draw_topology(ui, &mut st.anim_t, &st.traces);
    });
    ui.add_space(8.0);

    // ── 请求列表 ──
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for mut tr in st.traces.clone() {
                // 网关按时间倒序返回；这里翻成正序，时间线才是「第一次尝试 → 最后一次」。
                tr.attempts.sort_by(|a, b| {
                    a.created_at
                        .cmp(&b.created_at)
                        .then_with(|| a.attempt_index.cmp(&b.attempt_index))
                });
                // 请求模型 = 最早一次尝试的模型（兜底链首项就是用户请求的模型）。
                let requested_model = tr.attempts.first().map(|n| n.model.clone()).unwrap_or_default();
                // 兜底模型：模型名与请求模型不同的节点（去重保序）。
                let mut fallback_models: Vec<String> = Vec::new();
                for n in &tr.attempts {
                    if !n.model.is_empty() && n.model != requested_model && !fallback_models.contains(&n.model) {
                        fallback_models.push(n.model.clone());
                    }
                }
                let open = st.expanded.as_deref() == Some(tr.request_id.as_str());
                widgets::card(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    let head = ui.horizontal(|ui| {
                        let dot = if tr.success { theme::GREEN } else { theme::RED };
                        ui.painter().circle_filled(
                            ui.cursor().left_center() + egui::vec2(6.0, 0.0),
                            5.0,
                            dot,
                        );
                        ui.add_space(16.0);
                        ui.label(RichText::new(&tr.request_id).monospace().size(12.0));
                        if !requested_model.is_empty() {
                            ui.label(RichText::new(&requested_model).size(11.5).color(theme::TEXT_MUTED));
                        }
                        if !fallback_models.is_empty() {
                            ui.label(RichText::new(i18n::t("→ 兜底")).size(11.0).color(theme::AMBER));
                            for m in &fallback_models {
                                ui.label(RichText::new(m).size(11.5).color(theme::AMBER));
                            }
                        }
                        ui.with_layout(
                            egui::Layout::right_to_left(egui::Align::Center),
                            |ui| {
                                ui.label(RichText::new(i18n::tf("{} 节点", &[&tr.attempts.len()])).weak());
                                ui.label(if tr.success {
                                    RichText::new(i18n::t("成功")).color(theme::GREEN)
                                } else {
                                    RichText::new(i18n::t("失败")).color(theme::RED)
                                });
                            },
                        );
                    });
                    // 整行可点展开
                    let row = ui.interact(head.response.rect, ui.id().with(&tr.request_id), Sense::click());
                    if row.clicked() {
                        st.expanded = if open { None } else { Some(tr.request_id.clone()) };
                    }
                    if open {
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            if ui.small_button(i18n::t("诊断此模型链路")).clicked() {
                                if let Some(first) = tr.attempts.first() {
                                    st.diag_model = first.model.clone();
                                    action = TraceAction::Diagnose(first.model.clone());
                                }
                            }
                            ui.label(
                                RichText::new(i18n::t("以该请求首个实际模型重放路由判定"))
                                    .size(11.0)
                                    .color(theme::TEXT_MUTED),
                            );
                        });
                        ui.add_space(4.0);
                        draw_workflow(ui, st, &tr.attempts, &requested_model);
                    }
                });
            }
        });
    action
}

/// 工作流时间线（自绘动画）：节点横排，连线流动，失败脉冲。
fn draw_workflow(ui: &mut egui::Ui, st: &mut TraceState, nodes: &[AttemptNode], requested_model: &str) {
    st.anim_t += ui.ctx().input(|i| i.stable_dt).max(0.016);
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(100)); // 持续重绘驱动动画
    let avail = ui.available_width();
    let n = nodes.len().max(1);
    let cols = (((avail - 24.0) / 180.0).floor() as usize).max(1).min(n);
    let node_w = ((avail - 24.0) / cols as f32).clamp(40.0, 240.0);
    let rows = n.div_ceil(cols);
    let total_h = 16.0 + rows as f32 * 76.0;
    let (canvas, _) = ui.allocate_exact_size(egui::vec2(avail, total_h), Sense::hover());
    let painter = ui.painter().with_clip_rect(canvas.intersect(ui.clip_rect()));
    let mut hover_targets: Vec<(egui::Rect, Option<String>)> = Vec::new();

    for (i, node) in nodes.iter().enumerate() {
        let x = canvas.left() + 12.0 + (i % cols) as f32 * node_w;
        let y = canvas.top() + 8.0 + (i / cols) as f32 * 76.0;
        let rect = egui::Rect::from_min_size(
            egui::Pos2::new(x, y),
            egui::vec2(node_w - 18.0, 60.0),
        );
        // 连线（流动虚线）
        if i + 1 < nodes.len() && (i + 1) % cols != 0 {
            let a = rect.right_center();
            let b = egui::Pos2::new(a.x + 18.0, a.y);
            let phase = (st.anim_t * 2.0) % 1.0;
            let mut seg = a.x;
            let mut k = 0;
            while seg < b.x {
                let dash = 4.0;
                let alpha = if ((k as f32 / 3.0 + phase) % 1.0) < 0.5 { 140.0 } else { 40.0 };
                let col = Color32::from_rgba_unmultiplied(120, 120, 120, alpha as u8);
                painter.line_segment(
                    [egui::Pos2::new(seg, a.y), egui::Pos2::new((seg + dash).min(b.x), a.y)],
                    Stroke::new(1.5_f32, col),
                );
                seg += dash + 3.0;
                k += 1;
            }
        }
        // 节点体
        let (fill, stroke_col) = if node.success {
            (Color32::from_rgba_unmultiplied(220, 245, 225, 255), theme::GREEN)
        } else {
            let pulse = (0.5 + 0.5 * (st.anim_t * 3.0).sin()) * 0.6 + 0.4;
            let alpha = (180.0 * pulse) as u8;
            (Color32::from_rgba_unmultiplied(253, 226, 226, 255), Color32::from_rgba_unmultiplied(220, 60, 60, alpha))
        };
        painter.rect_filled(rect, 8.0, fill);
        painter.rect_stroke(rect, 8.0, Stroke::new(if node.success { 1.0_f32 } else { 2.0 }, stroke_col), egui::StrokeKind::Outside);
        // Text cannot overlap the next attempt or leave its card.
        let painter = painter.with_clip_rect(rect.intersect(canvas));
        painter.text(
            rect.left_top() + egui::vec2(8.0, 6.0),
            egui::Align2::LEFT_TOP,
            format!(
                "#{} {} {}",
                node.attempt_index,
                node.provider,
                if node.success { "done" } else { "failed" }
            ),
            egui::TextStyle::Small.resolve(ui.style()),
            theme::TEXT,
        );
        painter.text(
            rect.left_top() + egui::vec2(8.0, 20.0),
            egui::Align2::LEFT_TOP,
            {
                let m = &node.model;
                if m.chars().count() > 24 { format!("{}…", m.chars().take(24).collect::<String>()) } else { m.clone() }
            },
            egui::TextStyle::Small.resolve(ui.style()),
            theme::TEXT_MUTED,
        );
        // 兜底节点：模型名与请求模型不同 → 明确标出来，否则用户看不出这条是换模型
        // 兜底（还是同一模型换个渠道重试）。
        if !node.model.is_empty() && node.model != requested_model {
            painter.text(
                rect.right_top() + egui::vec2(-8.0, 6.0),
                egui::Align2::RIGHT_TOP,
                i18n::t("兜底"),
                egui::TextStyle::Small.resolve(ui.style()),
                theme::AMBER,
            );
        }
        painter.text(
            rect.left_bottom() + egui::vec2(8.0, -6.0),
            egui::Align2::LEFT_BOTTOM,
            if node.success {
                "✓ 200".to_string()
            } else {
                format!("✗ {}", node.http_status.map(|s| s.to_string()).unwrap_or_else(|| node.error_category.clone().unwrap_or_default()))
            },
            egui::TextStyle::Small.resolve(ui.style()),
            if node.success { theme::GREEN } else { theme::RED },
        );
        // 错误详情 hover:矩形入列,循环后统一处理(避免与 painter 借用冲突)
        hover_targets.push((rect, node.error_message.clone()));
    }
    for (index, (rect, msg)) in hover_targets.into_iter().enumerate() {
        let hit = ui.interact(rect.intersect(canvas), ui.id().with(("attempt_hover", index)), Sense::hover());
        if hit.hovered() {
            if let Some(m) = msg {
                hit.on_hover_text(RichText::new(m).small().monospace());
            }
        }
    }
}


/// 空态占位:判定链+尝试链的 ready 管线(灰节点+流动虚线)。
fn draw_placeholder_pipeline(ui: &mut egui::Ui, anim_t: &mut f32) {
    let stages = [i18n::t("名单闸"), i18n::t("组闸"), i18n::t("目录闸"), i18n::t("key 选择"), i18n::t("渠道尝试"), i18n::t("记账")];
    *anim_t += ui.ctx().input(|i| i.stable_dt).max(0.016);
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
    let avail = ui.available_width();
    let n = stages.len();
    let node_w = ((avail - 24.0) / n as f32).max(24.0);
    let (canvas, _) = ui.allocate_exact_size(egui::vec2(avail, 70.0), Sense::hover());
    let y0 = canvas.top() + 26.0;
    let painter = ui.painter().with_clip_rect(canvas.intersect(ui.clip_rect()));
    for (i, name) in stages.iter().enumerate() {
        let x = canvas.left() + 12.0 + i as f32 * node_w;
        let rect = egui::Rect::from_min_size(
            egui::Pos2::new(x, y0 - 16.0),
            egui::vec2(node_w - 20.0, 46.0),
        );
        if i + 1 < n {
            let a = rect.right_center();
            let b = egui::Pos2::new(a.x + 20.0, a.y);
            let phase = (*anim_t * 2.0) % 1.0;
            let mut seg = a.x;
            let mut k = 0usize;
            while seg < b.x {
                let dash = 4.0_f32;
                let alpha = if ((k as f32 / 3.0 + phase) % 1.0) < 0.5 { 90.0 } else { 25.0 };
                painter.line_segment(
                    [egui::Pos2::new(seg, a.y), egui::Pos2::new((seg + dash).min(b.x), a.y)],
                    Stroke::new(1.5_f32, Color32::from_rgba_unmultiplied(120, 120, 120, alpha as u8)),
                );
                seg += dash + 3.0;
                k += 1;
            }
        }
        painter.rect_filled(rect, 8.0, Color32::from_rgb(0xF2, 0xF2, 0xF4));
        painter.rect_stroke(rect, 8.0, Stroke::new(1.0_f32, theme::BORDER), egui::StrokeKind::Outside);
        painter.text(
            rect.center() - egui::vec2(0.0, 8.0),
            egui::Align2::CENTER_CENTER,
            *name,
            egui::TextStyle::Small.resolve(ui.style()),
            theme::TEXT,
        );
        painter.text(
            rect.center() + egui::vec2(0.0, 10.0),
            egui::Align2::CENTER_CENTER,
            "ready",
            egui::TextStyle::Small.resolve(ui.style()),
            theme::TEXT_MUTED,
        );
    }
}


/// 三次贝塞尔采样点(参数化 t∈[0,1])
fn bez(p0: egui::Pos2, p1: egui::Pos2, p2: egui::Pos2, p3: egui::Pos2, t: f32) -> egui::Pos2 {
    let u = 1.0 - t;
    egui::Pos2::new(
        u * u * u * p0.x + 3.0 * u * u * t * p1.x + 3.0 * u * t * t * p2.x + t * t * t * p3.x,
        u * u * u * p0.y + 3.0 * u * u * t * p1.y + 3.0 * u * t * t * p2.y + t * t * t * p3.y,
    )
}

/// 曲线流动:沿线采样画流动短段+发光粒子+箭头;reverse=true 画回程(响应流)。
fn flow_curve(
    painter: &egui::Painter,
    a: egui::Pos2, b: egui::Pos2, sag: f32,
    width: f32, col: Color32, phase0: f32,
    anim_t: f32, err_kind: u8, density: f32, reverse: bool,
) {
    // 控制点:水平走向+下垂 sag
    let (p0, p3) = if reverse { (b, a) } else { (a, b) };
    let dir = if reverse { -1.0_f32 } else { 1.0 };
    let c1 = egui::Pos2::new(p0.x + dir * (p3.x - p0.x).abs() * 0.4, p0.y + sag);
    let c2 = egui::Pos2::new(p3.x - dir * (p3.x - p0.x).abs() * 0.4, p3.y + sag);
    let failed = err_kind > 0;
    let alert = if !failed {
        col
    } else if err_kind == 1 {
        theme::AMBER
    } else if err_kind == 2 {
        theme::RED
    } else {
        Color32::from_rgb(0xC0, 0x26, 0xD3)
    };
    let pulse = if failed { 0.5 + 0.5 * (anim_t * 4.0).sin() } else { 1.0 };
    let alpha = if failed { (110.0 + 110.0 * pulse) as u8 } else { 150 };
    let col = if failed {
        Color32::from_rgba_unmultiplied(alert.r(), alert.g(), alert.b(), alpha)
    } else {
        col.gamma_multiply(0.85)
    };
    let stroke = Stroke::new(width, col);

    // 底衬细线(整条曲线可见)
    let n_seg = 40;
    let mut prev = bez(p0, c1, c2, p3, 0.0);
    for k in 1..=n_seg {
        let tt = k as f32 / n_seg as f32;
        let pt = bez(p0, c1, c2, p3, tt);
        painter.line_segment([prev, pt], Stroke::new(width * 0.4, col.gamma_multiply(0.25)));
        prev = pt;
    }

    // 流动短段(沿曲线移动;密度∝流量)
    let phase = (anim_t * 0.35 + phase0) % 1.0;
    let n_dash = 3 + (9.0 * density).round() as usize;
    for k in 0..n_dash {
        let tt = (phase + k as f32 / n_dash as f32) % 1.0;
        let pt = bez(p0, c1, c2, p3, tt);
        let pt2 = bez(p0, c1, c2, p3, (tt + 0.02).min(1.0));
        painter.line_segment([pt, pt2], stroke);
    }
    // 发光粒子(数量∝流量,沿线流动)
    let n_dot = 1 + (2.0 * density).round() as usize;
    for k in 0..n_dot {
        let tt = (phase * 1.15 + k as f32 * 0.33) % 1.0;
        let pt = bez(p0, c1, c2, p3, tt);
        painter.circle_filled(pt, width * 2.2, col.gamma_multiply(0.25));
        painter.circle_filled(pt, width * 1.1, col);
    }
    // 箭头头(指向终点)
    let tend = 0.985;
    let pe = bez(p0, c1, c2, p3, tend);
    let pe2 = bez(p0, c1, c2, p3, tend - 0.02);
    let ang = (pe.y - pe2.y).atan2(pe.x - pe2.x);
    let ah = 7.0 + width * 2.0;
    let tip = pe + egui::vec2(ang.cos() * 2.0, ang.sin() * 2.0);
    painter.line_segment(
        [tip, tip - egui::vec2(ang.cos() - 0.45, ang.sin() - 0.45) * ah],
        stroke,
    );
    painter.line_segment(
        [tip, tip - egui::vec2(ang.cos() + 0.45, ang.sin() + 0.45) * ah],
        stroke,
    );
}

/// 胶囊(椭圆)节点
fn pill(ctx: &egui::Context, painter: &egui::Painter, cx: f32, cy: f32, w: f32, h: f32, name: &str, col: Color32, pulse: f32) -> egui::Rect {
    let rect = egui::Rect::from_center_size(egui::Pos2::new(cx, cy), egui::vec2(w, h));
    let glow = Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), (20.0 + 18.0 * pulse) as u8);
    painter.rect_filled(rect, 9.0, glow);
    painter.rect_stroke(rect, 9.0, Stroke::new(1.2_f32, col), egui::StrokeKind::Inside);
    painter.text(rect.center(), egui::Align2::CENTER_CENTER, name,
        egui::TextStyle::Small.resolve(&ctx.global_style().clone()), theme::TEXT);
    rect
}

/// 实时拓扑:曲线流动+粒子+胶囊节点+响应回程。
fn draw_topology(ui: &mut egui::Ui, anim_t: &mut f32, traces: &[RequestTrace]) {
    *anim_t += ui.ctx().input(|i| i.stable_dt).max(0.016);
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));

    let mut flows: Vec<(String, String, usize, usize, u8, String)> = Vec::new(); // (provider, key_id, 成功, 失败, 错误级, 模型名)
    for tr in traces.iter().take(50) {
        if let Some(n) = tr.attempts.first() {
            let ek = if tr.success { 0 } else { err_kind_of(tr) };
            if let Some(f) = flows.iter_mut().find(|(pr, k, _, _, _, _)| *pr == n.provider && *k == n.key_id) {
                if tr.success { f.2 += 1 } else { f.3 += 1; if f.4 == 0 || (ek == 2 && f.4 != 2) { f.4 = ek; } }
                f.5 = n.model.clone(); // 动态跟随该链路最近请求的模型
            } else {
                flows.push((n.provider.clone(), n.key_id.clone(), usize::from(tr.success), usize::from(!tr.success), ek, n.model.clone()));
            }
        }
    }
    flows.truncate(5);

    let avail = ui.available_width();
    let lanes = flows.len().max(1);
    let total_h = (120.0 + lanes as f32 * 42.0).max(38.0 + traces.len().min(8) as f32 * 26.0);
    let (canvas, _) = ui.allocate_exact_size(egui::vec2(avail, total_h), Sense::hover());
    let top = canvas.top();
    let left = canvas.left();
    let painter = &ui.painter().with_clip_rect(canvas.intersect(ui.clip_rect()));
    let mid_y = top + total_h * 0.50;
    let request_center = left + 48.0;
    let x_req_end = left + 88.0;
    let x_gw = left + avail * 0.23;
    let x_pr = left + avail * 0.43;
    let x_key = left + avail * 0.65;
    let x_cloud = canvas.right() - 48.0;

    let gw_p = 0.5 + 0.5 * (*anim_t * 1.4).sin();
    let gw_rect = pill(ui.ctx(), painter, x_gw, mid_y, 76.0, 34.0, i18n::t("网关"), theme::BLUE, gw_p);
    let cloud_rect = pill(ui.ctx(), painter, x_cloud, mid_y, 78.0, 34.0, i18n::t("云服务"), theme::GREEN, 0.4);

    // 请求节点(胶囊,最近 8 条,动态)
    let reqs: Vec<&RequestTrace> = traces.iter().take(8).collect();
    for (i, tr) in reqs.iter().enumerate() {
        let frac = (i as f32 + 0.5) / reqs.len().max(1) as f32;
        let cy = top + 16.0 + frac * (total_h - 30.0);
        let col = if tr.success { theme::GREEN } else { theme::RED };
                painter.rect_filled(
            egui::Rect::from_center_size(egui::Pos2::new(request_center, cy), egui::vec2(78.0, 20.0)),
            10.0,
            Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), 36),
        );
        painter.rect_stroke(
            egui::Rect::from_center_size(egui::Pos2::new(request_center, cy), egui::vec2(78.0, 20.0)),
            10.0, Stroke::new(1.0_f32, col), egui::StrokeKind::Outside,
        );
        painter.text(egui::Pos2::new(request_center, cy), egui::Align2::CENTER_CENTER,
            tr.request_id.strip_prefix("req-").unwrap_or(&tr.request_id).chars().take(8).collect::<String>(), egui::TextStyle::Small.resolve(ui.style()),
            if tr.success { theme::TEXT } else { theme::RED });
        // 请求→网关(曲线)
        flow_curve(painter,
            egui::Pos2::new(x_req_end, cy), egui::Pos2::new(gw_rect.left(), mid_y),
            (mid_y - cy).abs() * 0.10 * if cy < mid_y { 1.0 } else { -1.0 },
            1.6, col, i as f32 * 0.13, *anim_t,
            if tr.success { 0 } else { err_kind_of(tr) }, 0.5, false);
        // 响应回程:成功才画(云→…→请求方向由网关回请求)
        if tr.success {
            flow_curve(painter,
                egui::Pos2::new(gw_rect.left(), mid_y + 6.0), egui::Pos2::new(x_req_end, cy + 6.0),
                (mid_y - cy).abs() * 0.10 * if cy < mid_y { -1.0 } else { 1.0 },
                1.1, theme::GREEN, i as f32 * 0.17, *anim_t, 0, 0.4, true);
        }
    }
    if traces.is_empty() {
        painter.text(egui::Pos2::new(request_center, mid_y), egui::Align2::CENTER_CENTER,
            i18n::t("等待请求…(ready)"), egui::TextStyle::Small.resolve(ui.style()), theme::TEXT_MUTED);
    }

    // 网关→渠道→key→云(按流量聚合,曲线+回程)
    let max_flow = flows.iter().map(|f| f.2 + f.3).max().unwrap_or(1).max(1);
    for (i, (pr, key, ok, bad, ek, model)) in flows.iter().enumerate() {
        let failed = *bad > 0;
        let width = 1.6 + 2.6 * ((ok + bad) as f32 / max_flow as f32);
        let density = ((ok + bad) as f32 / max_flow as f32).clamp(0.15, 1.0);
        let frac = (i as f32 + 0.5) / lanes as f32;
        let cy = top + 30.0 + frac * (total_h - 60.0);
        let sag = (mid_y - cy).abs() * 0.12 * if cy < mid_y { 1.0 } else { -1.0 };
        flow_curve(painter,
            egui::Pos2::new(gw_rect.right(), mid_y), egui::Pos2::new(x_pr - 6.0, cy),
            sag, width, theme::BLUE, i as f32 * 0.21, *anim_t, *ek, density, false);
        let alert_txt = if !failed { theme::TEXT } else if *ek == 1 { theme::AMBER } else if *ek == 2 { theme::RED } else { Color32::from_rgb(0xC0, 0x26, 0xD3) };
        let provider_w = (x_key - x_pr - 28.0).clamp(32.0, 150.0);
        let provider_rect = egui::Rect::from_min_size(egui::pos2(x_pr, cy - 15.0), egui::vec2(provider_w, 30.0));
        let provider_tone = if failed { alert_txt } else { theme::BLUE };
        painter.rect_filled(provider_rect, 7.0, Color32::from_rgba_unmultiplied(provider_tone.r(), provider_tone.g(), provider_tone.b(), 16));
        painter.rect_stroke(provider_rect, 7.0, Stroke::new(1.0, theme::BORDER), egui::StrokeKind::Inside);
        painter.with_clip_rect(provider_rect.intersect(canvas)).text(provider_rect.center(), egui::Align2::CENTER_CENTER, pr,
            egui::TextStyle::Small.resolve(ui.style()), alert_txt);
        let kshort: String = if key.chars().count() > 9 { format!("key {}…", key.chars().take(8).collect::<String>()) } else { format!("key {}", key) };
        flow_curve(painter,
            provider_rect.right_center(), egui::Pos2::new(x_key, cy),
            0.0, width * 0.6, theme::GRAY, i as f32 * 0.31, *anim_t, *ek, density, false);
        let key_w = (cloud_rect.left() - x_key - 26.0).clamp(30.0, 190.0);
        let key_rect = egui::Rect::from_min_size(egui::pos2(x_key, cy - 19.0), egui::vec2(key_w, 38.0));
        painter.rect_filled(key_rect, 7.0, theme::SECONDARY);
        painter.rect_stroke(key_rect, 7.0, Stroke::new(1.0, theme::BORDER), egui::StrokeKind::Inside);
        let key_painter = painter.with_clip_rect(key_rect.intersect(canvas));
        key_painter.text(egui::pos2(x_key + 7.0, cy - 7.0), egui::Align2::LEFT_CENTER, &kshort,
            egui::TextStyle::Small.resolve(ui.style()), theme::TEXT);
        // 模型名(截断 22 字符,跟随该链路最近请求)
        let mshow = if model.chars().count() > 22 {
            format!("{}…", model.chars().take(22).collect::<String>())
        } else {
            model.clone()
        };
        key_painter.text(egui::pos2(x_key + 7.0, cy + 8.0), egui::Align2::LEFT_CENTER, &mshow,
            egui::TextStyle::Small.resolve(ui.style()),
            if failed { theme::RED } else { theme::TEXT_MUTED });
        flow_curve(painter,
            key_rect.right_center(), egui::Pos2::new(cloud_rect.left(), mid_y),
            sag * 0.6, width * 0.6, theme::GREEN, i as f32 * 0.27, *anim_t, *ek, density, false);
        // 成功链回程:云→网关方向
        if !failed {
            flow_curve(painter,
                egui::Pos2::new(cloud_rect.left(), mid_y + 8.0), egui::Pos2::new(gw_rect.right(), mid_y + 8.0),
                8.0, 1.0, theme::GREEN, i as f32 * 0.4, *anim_t, 0, 0.4, true);
        }
    }
    if flows.is_empty() {
        painter.text(egui::Pos2::new(x_pr, mid_y), egui::Align2::LEFT_CENTER,
            i18n::t("暂无流量(ready)"), egui::TextStyle::Small.resolve(ui.style()), theme::TEXT_MUTED);
    }

}

/// 错误报警分级:1=429(琥珀) 2=5xx/网络(红) 3=其它4xx(紫)
fn err_kind_of(tr: &RequestTrace) -> u8 {
    let n = match tr.attempts.last() { Some(n) => n, None => return 3 };
    if let Some(s) = n.http_status {
        if s == 429 { 1 } else if s >= 500 { 2 } else if s >= 400 { 3 } else { 2 }
    } else {
        2 // 无状态码=网络层错误,按红处理
    }
}


/// ㉖ 链路诊断面板：把网关 /admin/routing/diagnostics/resolve 的判定结果
/// 逐项摊开——模型解析形态、每个渠道是否进链及原因、兜底规则配置值 vs
/// 实际生效值、allow_paid 开关。只读，不改任何状态。
fn draw_diagnostics(ui: &mut egui::Ui, st: &mut TraceState) {
    egui::Frame::new()
        .fill(theme::CARD)
        .stroke(egui::Stroke::new(1.0_f32, theme::BORDER))
        .corner_radius(10.0)
        .inner_margin(egui::Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(i18n::t("链路诊断")).strong().size(13.0));
                if let Some(v) = &st.diag {
                    ui.label(
                        RichText::new(v.get("model").and_then(|x| x.as_str()).unwrap_or(""))
                            .monospace()
                            .color(theme::TEXT_MUTED),
                    );
                }
                if st.diag_loading {
                    ui.label(RichText::new(i18n::t("判定中…")).color(theme::TEXT_MUTED));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button(i18n::t("关闭")).clicked() {
                        st.diag = None;
                        st.diag_err = None;
                    }
                });
            });
            if let Some(e) = &st.diag_err {
                ui.label(RichText::new(e).color(theme::RED));
            }
            let Some(v) = &st.diag else { return };
            ui.add_space(4.0);

            // ① 解析形态
            let res = v.get("resolution");
            let ok = res.and_then(|r| r.get("ok")).and_then(|x| x.as_bool()).unwrap_or(false);
            if ok {
                let prov = res.and_then(|r| r.get("provider")).and_then(|x| x.as_str()).unwrap_or("");
                let sp = res.and_then(|r| r.get("spelling")).and_then(|x| x.as_str()).unwrap_or("");
                ui.label(
                    RichText::new(i18n::tf("解析：渠道 {} · 模型名 {}", &[&prov, &sp]))
                        .size(12.0)
                        .color(theme::GREEN),
                );
            } else {
                let err = res
                    .and_then(|r| r.get("error"))
                    .and_then(|x| x.as_str())
                    .unwrap_or(i18n::t("未解析"));
                ui.label(RichText::new(i18n::tf("解析失败：{}", &[&err])).size(12.0).color(theme::RED));
            }

            // ② 放行开关
            let allow_paid = v.get("allow_paid").and_then(|x| x.as_bool()).unwrap_or(false);
            ui.label(
                RichText::new(if allow_paid {
                    i18n::t("allow_paid = true（收费模型允许进链）")
                } else {
                    i18n::t("allow_paid = false（免费兜底：收费模型不参与）")
                })
                .size(12.0)
                .color(if allow_paid { theme::AMBER } else { theme::GREEN }),
            );

            // ③ 进链 / 未进链渠道
            ui.add_space(4.0);
            ui.label(RichText::new(i18n::t("候选渠道判定")).size(12.0).strong());
            if let Some(cands) = v.get("provider_candidates").and_then(|x| x.as_array()) {
                let mut in_chain: Vec<&str> = Vec::new();
                let mut blocked: Vec<(&str, &str)> = Vec::new();
                for c in cands {
                    let p = c.get("provider").and_then(|x| x.as_str()).unwrap_or("");
                    let ic = c.get("in_chain").and_then(|x| x.as_bool()).unwrap_or(false);
                    if ic {
                        in_chain.push(p);
                    } else {
                        let reason = c.get("reason").and_then(|x| x.as_str()).unwrap_or(i18n::t("未放行"));
                        blocked.push((p, reason));
                    }
                }
                ui.label(
                    RichText::new(i18n::tf("进链：{}", &[&if in_chain.is_empty() { i18n::t("（无）").into() } else { in_chain.join(" / ") }]))
                        .size(12.0)
                        .color(if in_chain.is_empty() { theme::RED } else { theme::GREEN }),
                );
                for (p, r) in blocked {
                    ui.label(
                        RichText::new(i18n::tf("  · {} 未进链：{}", &[&p, &r]))
                            .size(11.0)
                            .color(theme::TEXT_MUTED),
                    );
                }
            }

            // ④ 兜底规则：配置 vs 实际生效
            ui.add_space(4.0);
            let cfg = str_list(v, "fallback_rules_configured");
            let eff = str_list(v, "fallback_chain_effective");
            ui.label(RichText::new(i18n::t("兜底规则")).size(12.0).strong());
            ui.label(
                RichText::new(i18n::tf("配置：{}", &[&if cfg.is_empty() { i18n::t("（无）").to_string() } else { cfg.join(" → ") }]))
                    .size(11.0)
                    .color(theme::TEXT_MUTED),
            );
            ui.label(
                RichText::new(i18n::tf("实际生效：{}", &[&if eff.is_empty() { i18n::t("（无）").to_string() } else { eff.join(" → ") }]))
                    .size(11.0)
                    .color(if cfg == eff { theme::TEXT_MUTED } else { theme::AMBER }),
            );
            if cfg != eff {
                ui.label(
                    RichText::new(i18n::t("※ 配置与生效不一致：有候选被放行闸/渠道过滤，不会绕过白名单"))
                        .size(11.0)
                        .color(theme::AMBER),
                );
            }
        });
}

fn str_list(v: &serde_json::Value, key: &str) -> Vec<String> {
    v.get(key)
        .and_then(|x| x.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default()
}
