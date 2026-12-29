//! 试验场：多对话 + 渠道选择 + 真实推理（SSE 流式）。
//!
//! 数据全部来自真实网关：
//! - 渠道清单：`/admin/models` 的 `provider` 字段派生
//! - 渠道模型：`/admin/providers/{name}/models`（按需拉取并缓存）
//! - 推理：选定渠道后 `POST /{provider}/v1/chat/completions`（受该渠道闸门约束）
//! - 未选渠道时 `POST /v1/chat/completions`（受全局放行清单约束）
//!
//! 对话保存在本地 `%APPDATA%\fag-console\conversations.json`——网关没有会话存储接口。

use crate::kernel::i18n;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use egui::{
    Align, Button, Color32, CornerRadius, Frame, Layout, Margin, RichText, ScrollArea, Stroke,
    TextEdit, Ui, Vec2,
};
use egui_phosphor::regular as ph;

use crate::chat::{self, ChatEvent, ChatMsg, ChatRequest};
use crate::gateway::{self, ModelView, ProviderModelView};
use crate::playground_store::{self, Conversation, Msg, Role};
use crate::theme::*;
use crate::widgets::*;

const RAIL_W: f32 = 184.0;
const SIDE_W: f32 = 236.0;
const GAP: f32 = 12.0;

const BG_OK: Color32 = Color32::from_rgb(0xEC, 0xF8, 0xF0);
const BG_WARN: Color32 = Color32::from_rgb(0xFD, 0xF3, 0xE3);
const BG_ERR: Color32 = Color32::from_rgb(0xFD, 0xEC, 0xEC);
const BUBBLE: Color32 = Color32::from_rgb(0xF0, 0xF5, 0xFC);
const BUBBLE_LINE: Color32 = Color32::from_rgb(0xD9, 0xE5, 0xF3);

// ── 流式状态 ────────────────────────────────────────────────────────

struct Stream {
    conv_id: String,
    rx: mpsc::Receiver<ChatEvent>,
    content: String,
    reasoning: String,
    started: Instant,
}

// ── 页面状态 ────────────────────────────────────────────────────────

pub struct PlaygroundUi {
    pub conversations: Vec<Conversation>,
    /// 当前对话 id（不是下标，避免排序后错位）
    pub active: Option<String>,
    pub store_path: PathBuf,
    pub dirty: bool,
    pub input: String,
    pub model_search: String,
    show_model_settings: bool,
    pub err: Option<String>,
    /// 渠道 → 模型清单（按需拉取）
    prov_models: HashMap<String, gateway::ProviderModelsView>,
    prov_loading: Option<String>,
    prov_rx: Option<mpsc::Receiver<Result<gateway::ProviderModelsView, String>>>,
    prov_attempts: HashMap<String, Instant>,
    stream: Option<Stream>,
    /// 重命名中的对话：(id, 草稿)
    rename: Option<(String, String)>,
    /// 待确认删除的对话 id
    confirm_delete: Option<String>,
}

impl Default for PlaygroundUi {
    fn default() -> Self {
        let path = playground_store::store_path();
        let mut conversations = playground_store::load(&path);
        if conversations.is_empty() {
            conversations.push(Conversation::new());
        }
        let active = conversations.first().map(|c| c.id.clone());
        Self {
            conversations,
            active,
            store_path: path,
            dirty: false,
            input: String::new(),
            model_search: String::new(),
            show_model_settings: true,
            err: None,
            prov_models: HashMap::new(),
            prov_loading: None,
            prov_rx: None,
            prov_attempts: HashMap::new(),
            stream: None,
            rename: None,
            confirm_delete: None,
        }
    }
}

impl PlaygroundUi {
    fn active_idx(&self) -> Option<usize> {
        let id = self.active.as_ref()?;
        self.conversations.iter().position(|c| &c.id == id)
    }

    fn conv(&self) -> Option<&Conversation> {
        self.active_idx().map(|i| &self.conversations[i])
    }

    fn conv_mut(&mut self) -> Option<&mut Conversation> {
        let i = self.active_idx()?;
        Some(&mut self.conversations[i])
    }

    pub fn is_streaming(&self) -> bool {
        self.stream.is_some()
    }

    /// 换地址时清空缓存与流
    pub fn reset(&mut self) {
        self.prov_models.clear();
        self.prov_loading = None;
        self.prov_rx = None;
        self.prov_attempts.clear();
        stop_stream(self);
        self.err = None;
    }
}

// ── 入口 ────────────────────────────────────────────────────────────

pub fn show(ui: &mut Ui, models: &[ModelView], pui: &mut PlaygroundUi, base: &str) {
    let ctx = ui.ctx().clone();


    if pui.conversations.is_empty() {
        pui.conversations.push(Conversation::new());
        pui.active = pui.conversations.first().map(|c| c.id.clone());
    }

    // 当前渠道的模型清单（按需拉取）
    let cur_provider = pui.conv().map(|c| c.provider.clone()).unwrap_or_default();
    if !cur_provider.is_empty() {
        ensure_provider(&ctx, pui, &cur_provider, base);
    }

    page_frame(ui).show(ui, |ui| {
        let streaming = pui.is_streaming();
        page_header(
            ui,
            i18n::t("试验场"),
            i18n::t("多对话调试：选渠道与模型，直接调用上游真实推理（SSE 流式）"),
            |ui| {
                if streaming {
                    badge_color(ui, i18n::t("生成中"), BG_WARN, AMBER);
                } else {
                    badge_color(ui, i18n::t("真实推理"), BG_OK, GREEN);
                }
            },
        );
        ui.add_space(10.0);

        if let Some(e) = pui.err.clone() {
            ui.horizontal(|ui| {
                badge_color(ui, i18n::t("错误"), BG_ERR, RED);
                ui.label(RichText::new(e).size(11.5).color(TEXT_MUTED));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ghost(ui, i18n::t("关闭")).clicked() {
                        pui.err = None;
                    }
                });
            });
            ui.add_space(6.0);
        }

        let narrow = ui.available_width() < RAIL_W + SIDE_W + 380.0;
        let mut show_history = ui.data(|d| d.get_temp::<bool>(egui::Id::new("pg_history_open"))).unwrap_or(false);
        ui.horizontal_wrapped(|ui| {
            if ui.selectable_label(pui.show_model_settings, i18n::t("渠道与模型")).clicked() {
                pui.show_model_settings = !pui.show_model_settings;
            }
            if narrow && ui.selectable_label(show_history, i18n::t("历史对话")).clicked() {
                show_history = !show_history;
            }
        });
        ui.data_mut(|d| d.insert_temp(egui::Id::new("pg_history_open"), show_history));
        let body_h = ui.available_height().max(240.0);
        if narrow && show_history {
            rail(ui, pui, body_h);
        } else {
            ui.horizontal_top(|ui| {
                if !narrow {
                    rail(ui, pui, body_h);
                    ui.add_space(GAP);
                }
                let reserve = if !narrow && pui.show_model_settings { SIDE_W + GAP + ui.spacing().item_spacing.x * 2.0 + 20.0 } else { 0.0 };
                let center_w = (ui.available_width() - reserve - 8.0).max(1.0);
                chat_column(ui, pui, &ctx, base, center_w, body_h);
                if !narrow && pui.show_model_settings {
                    ui.add_space(GAP);
                    side_column(ui, pui, models, body_h);
                }
            });
        }
        if narrow && pui.show_model_settings {
            let mut open = true;
            egui::Window::new(i18n::t("渠道与模型"))
                .id(egui::Id::new("pg_model_settings_window"))
                .open(&mut open)
                .default_width(SIDE_W + 24.0)
                .resizable(true)
                .show(&ctx, |ui| {
                    let height = ui.available_height().clamp(160.0, 560.0);
                    side_column(ui, pui, models, height);
                });
            pui.show_model_settings = open;
        }
    });

    save_if_dirty(pui);
}

pub fn tick(ctx: &egui::Context, pui: &mut PlaygroundUi) {
    pump(ctx, pui);
    poll_provider(pui);
    save_if_dirty(pui);
}

fn save_if_dirty(pui: &mut PlaygroundUi) {
    if pui.dirty {
        match playground_store::save(&pui.store_path, &pui.conversations) {
            Ok(()) => pui.dirty = false,
            Err(e) => {
                pui.dirty = false;
                pui.err = Some(i18n::tf("对话保存失败：{}", &[&e]));
            }
        }
    }
}

// ── 左栏：对话列表 ──────────────────────────────────────────────────

fn rail(ui: &mut Ui, pui: &mut PlaygroundUi, body_h: f32) {
    ui.allocate_ui_with_layout(
        Vec2::new(RAIL_W, body_h),
        Layout::top_down(Align::Min),
        |ui| {
            Frame::new()
                .fill(CARD)
                .stroke(Stroke::new(1.0_f32, BORDER))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::same(10))
                .show(ui, |ui| {
                    ui.set_width(RAIL_W - 20.0);
                    if new_chat_button(ui).clicked() {
                        let mut c = Conversation::new();
                        if let Some(cur) = pui.conv() {
                            c.provider = cur.provider.clone();
                            c.model = cur.model.clone();
                            c.temperature = cur.temperature;
                            c.max_tokens = cur.max_tokens;
                        }
                        pui.active = Some(c.id.clone());
                        pui.conversations.push(c);
                        pui.dirty = true;
                        pui.input.clear();
                        pui.model_search.clear();
                    }
                    ui.add_space(8.0);
                    divider(ui);
                    ui.add_space(6.0);

                    // 按 updated_ms 倒序
                    let mut order: Vec<usize> = (0..pui.conversations.len()).collect();
                    order.sort_by(|&a, &b| {
                        pui.conversations[b]
                            .updated_ms
                            .cmp(&pui.conversations[a].updated_ms)
                    });

                    let list_h = (ui.available_height() - 6.0).max(120.0);
                    ScrollArea::vertical()
                        .id_salt("pg_conv")
                        .auto_shrink([false, false])
                        .max_height(list_h)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            for i in order {
                                conv_row(ui, pui, i);
                            }
                        });
                });
        },
    );
}

fn conv_row(ui: &mut Ui, pui: &mut PlaygroundUi, idx: usize) {
    let id = pui.conversations[idx].id.clone();
    let is_active = pui.active.as_deref() == Some(id.as_str());

    // 重命名态
    if pui.rename.as_ref().map(|(r, _)| r == &id).unwrap_or(false) {
        let (_, mut draft) = pui.rename.take().unwrap_or_default();
        let mut commit = false;
        let mut cancel = false;
        ui.horizontal(|ui| {
            let w = (ui.available_width() - 26.0).max(60.0);
            let r = ui.add_sized(
                [w, 24.0],
                TextEdit::singleline(&mut draft).hint_text(i18n::t("对话标题")),
            );
            r.request_focus();
            if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                commit = true;
            }
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                cancel = true;
            }
            if ui.small_button("✓").clicked() {
                commit = true;
            }
        });
        if commit {
            let title = draft.trim().to_string();
            if let Some(c) = pui.conversations.iter_mut().find(|c| c.id == id) {
                c.title = if title.is_empty() {
                    i18n::t("新对话").to_string()
                } else {
                    title
                };
                c.touch();
            }
            pui.dirty = true;
        } else if !cancel {
            pui.rename = Some((id, draft));
        }
        return;
    }

    let title = pui.conversations[idx].title.clone();
    let meta = i18n::tf("{} · {} 条", &[&model_label(&pui.conversations[idx]), &pui.conversations[idx].messages.len()]);

    Frame::new()
        .fill(if is_active { SECONDARY } else { Color32::TRANSPARENT })
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let t = ui.add(
                    egui::Label::new(
                        RichText::new(short(&title, 18))
                            .size(12.0)
                            .color(if is_active { TEXT } else { TEXT_MUTED }),
                    )
                    .sense(egui::Sense::click()),
                );
                if t.clicked() {
                    pui.active = Some(id.clone());
                    pui.input.clear();
                    pui.model_search.clear();
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if is_active {
                        if small_icon(ui, ph::TRASH, i18n::t("删除对话")).clicked() {
                            pui.confirm_delete = Some(id.clone());
                        }
                        if small_icon(ui, ph::PENCIL, i18n::t("重命名")).clicked() {
                            pui.rename = Some((id.clone(), title.clone()));
                        }
                    }
                });
            });
            let m = ui.add(
                egui::Label::new(RichText::new(meta).size(10.0).color(TEXT_MUTED))
                    .sense(egui::Sense::click()),
            );
            if m.clicked() {
                pui.active = Some(id.clone());
                pui.input.clear();
                pui.model_search.clear();
            }
        });
    ui.add_space(2.0);

    if pui.confirm_delete.as_deref() == Some(id.as_str()) {
        confirm_delete(ui, pui, &short(&title, 16));
    }
}

fn model_label(c: &Conversation) -> String {
    if c.model.is_empty() {
        i18n::t("未选模型").to_string()
    } else {
        short(&c.model, 20)
    }
}

fn new_chat_button(ui: &mut Ui) -> egui::Response {
    let w = ui.available_width();
    ui.add(
        Button::new(
            RichText::new(i18n::tf("{}  新对话", &[&ph::PLUS]))
                .size(12.5)
                .color(Color32::WHITE),
        )
        .fill(PRIMARY)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(6))
        .min_size(Vec2::new(w, 28.0)),
    )
}

fn small_icon(ui: &mut Ui, icon: &str, tip: &str) -> egui::Response {
    ui.add(
        Button::new(RichText::new(icon).size(11.5).color(TEXT_MUTED))
            .fill(Color32::TRANSPARENT)
            .stroke(Stroke::NONE)
            .corner_radius(CornerRadius::same(3))
            .min_size(Vec2::new(18.0, 18.0)),
    )
    .on_hover_text(tip)
}

fn confirm_delete(ui: &mut Ui, pui: &mut PlaygroundUi, title: &str) {
    Frame::new()
        .fill(BG_ERR)
        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(0xF5, 0xC2, 0xC2)))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new(i18n::tf("删除「{}」？", &[&title]))
                    .size(11.0)
                    .color(RED),
            );
            ui.horizontal(|ui| {
                if danger_button(ui, i18n::t("删除")).clicked() {
                    let id = pui.confirm_delete.take();
                    if let Some(id) = id {
                        if let Some(i) = pui.conversations.iter().position(|c| c.id == id) {
                            pui.conversations.remove(i);
                        }
                        if pui.conversations.is_empty() {
                            pui.conversations.push(Conversation::new());
                        }
                        pui.active = pui.conversations.first().map(|c| c.id.clone());
                        pui.dirty = true;
                    }
                }
                if ghost(ui, i18n::t("取消")).clicked() {
                    pui.confirm_delete = None;
                }
            });
        });
    ui.add_space(4.0);
}

fn danger_button(ui: &mut Ui, label: &str) -> egui::Response {
    ui.add(
        Button::new(RichText::new(label).size(11.5).color(Color32::WHITE))
            .fill(RED)
            .stroke(Stroke::NONE)
            .corner_radius(CornerRadius::same(5))
            .min_size(Vec2::new(52.0, 22.0)),
    )
}

// ── 中栏：对话 ──────────────────────────────────────────────────────

fn chat_column(
    ui: &mut Ui,
    pui: &mut PlaygroundUi,
    ctx: &egui::Context,
    base: &str,
    width: f32,
    body_h: f32,
) {
    ui.allocate_ui_with_layout(
        Vec2::new(width, body_h),
        Layout::top_down(Align::Min),
        |ui| {
            Frame::new()
                .fill(CARD)
                .stroke(Stroke::new(1.0_f32, BORDER))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::same(12))
                .show(ui, |ui| {
                    ui.set_width(width - 24.0);
                    ui.set_height(body_h - 24.0);

                    // ── 头部 ──
                    let (provider, model, title) = match pui.conv() {
                        Some(c) => (c.provider.clone(), c.model.clone(), c.title.clone()),
                        None => (String::new(), String::new(), String::new()),
                    };
                    ui.horizontal_wrapped(|ui| {
                        badge_color(ui, i18n::t("当前"), SECONDARY, TEXT_MUTED);
                        if provider.is_empty() {
                            ui.label(
                                RichText::new(i18n::t("未指定渠道（走网关路由）"))
                                    .size(11.5)
                                    .color(TEXT_MUTED),
                            );
                        } else {
                            ui.label(RichText::new(&provider).size(11.5).color(TEXT).strong());
                        }
                        ui.label(RichText::new("·").size(11.0).color(TEXT_MUTED));
                        ui.label(
                            RichText::new(if model.is_empty() {
                                i18n::t("未选模型").to_string()
                            } else {
                                short(&model, 30)
                            })
                            .size(11.5)
                            .color(TEXT),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ghost(ui, i18n::t("清空")).clicked() {
                                if let Some(c) = pui.conv_mut() {
                                    c.messages.clear();
                                    c.touch();
                                }
                                pui.dirty = true;
                            }
                            muted(ui, &short(&title, 16));
                        });
                    });
                    ui.add_space(6.0);
                    divider(ui);
                    ui.add_space(6.0);

                    // ── 消息 ──
                    let composer_h = 156.0;
                    let chat_h = (ui.available_height() - composer_h).max(24.0);
                    let active_id = pui.active.clone().unwrap_or_default();
                    let streaming = pui.stream.is_some();

                    ScrollArea::vertical()
                        .id_salt("pg_chat")
                        .auto_shrink([false, false])
                        .stick_to_bottom(true)
                        .max_height(chat_h)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            let msgs = pui.conv().map(|c| c.messages.clone()).unwrap_or_default();
                            if msgs.is_empty() {
                                empty_state(
                                    ui,
                                    i18n::t("还没有对话"),
                                    i18n::t("在右侧选一个渠道与模型，然后输入问题——会真实调用上游"),
                                );
                            }
                            for m in &msgs {
                                render_msg(ui, m);
                            }
                            if let Some(s) = &pui.stream {
                                if s.conv_id == active_id {
                                    render_streaming(ui, s);
                                }
                            }
                        });

                    // ── 输入区 ──
                    ui.add_space(6.0);
                    let can_send = !streaming
                        && pui.conv().map(|c| !c.model.is_empty()).unwrap_or(false);
                    ui.horizontal(|ui| {
                        let send_w = 78.0;
                        let w = (ui.available_width() - send_w - 8.0).max(120.0);
                        let r = ui.add_sized(
                            [w, 100.0],
                            TextEdit::multiline(&mut pui.input)
                                .hint_text(i18n::t("输入消息，Enter 发送，Shift+Enter 换行…"))
                                .desired_rows(4),
                        );
                        let enter = r.has_focus()
                            && ui.input(|i| i.key_pressed(egui::Key::Enter) && !i.modifiers.shift);
                        if enter && can_send {
                            send(pui, ctx, base);
                        }
                        if streaming {
                            if ghost(ui, i18n::t("停止")).clicked() {
                                stop_stream(pui);
                            }
                        } else if send_button(ui, can_send).clicked() && can_send {
                            send(pui, ctx, base);
                        }
                    });
                    ui.add_space(2.0);
                    if !can_send && !streaming {
                        ui.label(
                            RichText::new(i18n::t("先在右侧选渠道与模型"))
                                .size(10.0)
                                .color(TEXT_MUTED),
                        );
                    } else if streaming {
                        ui.label(RichText::new(i18n::t("正在生成…")).size(10.0).color(TEXT_MUTED));
                    }
                });
        },
    );
}

fn send_button(ui: &mut Ui, enabled: bool) -> egui::Response {
    let text = RichText::new(i18n::tf("{} 发送", &[&ph::PAPER_PLANE_RIGHT]))
        .size(12.0)
        .color(if enabled { Color32::WHITE } else { TEXT_MUTED });
    ui.add(
        Button::new(text)
            .fill(if enabled { PRIMARY } else { SECONDARY })
            .stroke(Stroke::NONE)
            .corner_radius(CornerRadius::same(6))
            .min_size(Vec2::new(78.0, 32.0)),
    )
}

fn render_msg(ui: &mut Ui, m: &Msg) {
    let user = m.role == Role::User;
    let meta = if m.error.is_some() {
        String::new()
    } else {
        let mut parts = Vec::new();
        if let Some(ms) = m.elapsed_ms {
            parts.push(format!("{:.1}s", ms as f64 / 1000.0));
        }
        if let Some(u) = m.usage {
            parts.push(format!("{} tok", u.total));
        }
        parts.join(" · ")
    };

    ui.add_space(6.0);
    ui.with_layout(
        if user {
            Layout::right_to_left(Align::Min)
        } else {
            Layout::left_to_right(Align::Min)
        },
        |ui| {
            let max_w = (ui.available_width() * 0.78).max(160.0);
            Frame::new()
                .fill(match (user, m.error.is_some()) {
                    (true, _) => SECONDARY,
                    (false, true) => BG_ERR,
                    (false, false) => BUBBLE,
                })
                .stroke(Stroke::new(
                    1.0_f32,
                    if m.error.is_some() {
                        Color32::from_rgb(0xF5, 0xC2, 0xC2)
                    } else {
                        BUBBLE_LINE
                    },
                ))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.set_max_width(max_w);
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(if user { i18n::t("用户") } else { i18n::t("助手") })
                                .size(10.0)
                                .color(TEXT_MUTED),
                        );
                        if !meta.is_empty() {
                            ui.label(RichText::new(&meta).size(10.0).color(TEXT_MUTED));
                        }
                    });
                    ui.add_space(2.0);
                    if let Some(e) = &m.error {
                        ui.label(RichText::new(e).size(11.5).color(RED));
                    } else if !m.content.is_empty() {
                        ui.label(RichText::new(&m.content).size(12.5).color(TEXT));
                    }
                    if !m.reasoning.is_empty() {
                        ui.add_space(4.0);
                        egui::CollapsingHeader::new(
                            RichText::new(i18n::tf("思考过程（{} 字）", &[&m.reasoning.chars().count()]))
                            .size(10.0)
                            .color(TEXT_MUTED),
                        )
                        .id_salt(format!("pg-reason-{}", m.ts_ms))
                        .show(ui, |ui| {
                            ui.label(RichText::new(&m.reasoning).size(11.0).color(TEXT_MUTED));
                        });
                    }
                });
        },
    );
}

fn render_streaming(ui: &mut Ui, s: &Stream) {
    ui.add_space(6.0);
    ui.with_layout(Layout::left_to_right(Align::Min), |ui| {
        let max_w = (ui.available_width() * 0.78).max(160.0);
        Frame::new()
            .fill(BUBBLE)
            .stroke(Stroke::new(1.0_f32, BUBBLE_LINE))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.set_max_width(max_w);
                ui.horizontal(|ui| {
                    dot(ui, AMBER, 3.5);
                    ui.label(
                        RichText::new(i18n::tf(
                            "助手 · {}s",
                            &[&format!("{:.1}", s.started.elapsed().as_secs_f64())],
                        ))
                            .size(10.0)
                            .color(TEXT_MUTED),
                    );
                });
                ui.add_space(2.0);
                if s.content.is_empty() {
                    ui.label(RichText::new(i18n::t("等待首个 token…")).size(11.5).color(TEXT_MUTED));
                } else {
                    ui.label(RichText::new(&s.content).size(12.5).color(TEXT));
                }
            });
    });
}

// ── 右栏：渠道 / 模型 / 参数 ────────────────────────────────────────

fn side_column(ui: &mut Ui, pui: &mut PlaygroundUi, models: &[ModelView], body_h: f32) {
    ui.allocate_ui_with_layout(
        Vec2::new(SIDE_W, body_h),
        Layout::top_down(Align::Min),
        |ui| {
            ScrollArea::vertical()
                .id_salt("pg_side")
                .auto_shrink([false, false])
                .max_height(body_h)
                .show(ui, |ui| {
                    ui.set_width((SIDE_W - 16.0).min(ui.available_width()));
                    let providers = provider_list(models);

                    card(ui, |ui| {
                        ui.set_width(ui.available_width());
                        section_title(ui, i18n::t("渠道与模型"), i18n::t("真实调用"));
                        ui.add_space(8.0);

                        let mut cur_provider =
                            pui.conv().map(|c| c.provider.clone()).unwrap_or_default();
                        provider_combo(ui, &providers, &mut cur_provider);
                        let changed = cur_provider
                            != pui.conv().map(|c| c.provider.clone()).unwrap_or_default();
                        if changed {
                            if let Some(c) = pui.conv_mut() {
                                c.provider = cur_provider;
                                c.model.clear();
                                c.touch();
                            }
                            pui.model_search.clear();
                            pui.dirty = true;
                        }

                        ui.add_space(8.0);
                        model_combo(ui, pui, &providers);
                        ui.add_space(8.0);

                        let cur = pui.conv().map(|c| c.provider.clone()).unwrap_or_default();
                        if let Some((_, st, n)) = providers.iter().find(|(p, _, _)| p == &cur) {
                            let (label, color) = provider_status_meta(st);
                            ui.horizontal(|ui| {
                                dot(ui, color, 3.5);
                                ui.label(RichText::new(label).size(10.5).color(color));
                                ui.label(
                                    RichText::new(i18n::tf("· {} 个模型", &[&n]))
                                        .size(10.5)
                                        .color(TEXT_MUTED),
                                );
                            });
                        }
                        if cur.is_empty() {
                            ui.label(
                                RichText::new(i18n::t("未指定时走 /v1/chat/completions，受全局放行清单约束"))
                                    .size(10.0)
                                    .color(TEXT_MUTED),
                            );
                        }
                    });

                    ui.add_space(10.0);
                    card(ui, |ui| {
                        ui.set_width(ui.available_width());
                        section_title(ui, i18n::t("参数"), i18n::t("本对话"));
                        ui.add_space(8.0);
                        let (temp0, max0) = pui
                            .conv()
                            .map(|c| (c.temperature, c.max_tokens))
                            .unwrap_or((0.7, 1024));
                        let mut temp = temp0;
                        let mut max_tokens = max0;

                        ui.label(
                            RichText::new(i18n::tf("温度 {}", &[&format!("{:.2}", temp)]))
                                .size(10.5)
                                .color(TEXT_MUTED),
                        );
                        let t_changed = ui
                            .add(egui::Slider::new(&mut temp, 0.0..=2.0).show_value(false))
                            .changed();
                        ui.label(
                            RichText::new(i18n::tf("最大 token {}", &[&max_tokens]))
                                .size(10.5)
                                .color(TEXT_MUTED),
                        );
                        let m_changed = ui
                            .add(
                                egui::Slider::new(&mut max_tokens, 64..=4096)
                                    .step_by(16.0)
                                    .show_value(false),
                            )
                            .changed();
                        if t_changed || m_changed {
                            if let Some(c) = pui.conv_mut() {
                                c.temperature = temp;
                                c.max_tokens = max_tokens;
                                c.touch();
                            }
                            pui.dirty = true;
                        }
                    });

                    ui.add_space(10.0);
                    card(ui, |ui| {
                        ui.set_width(ui.available_width());
                        section_title(ui, i18n::t("系统提示"), i18n::t("可留空"));
                        ui.add_space(6.0);
                        let mut sys = pui.conv().map(|c| c.system.clone()).unwrap_or_default();
                        let w = ui.available_width();
                        let r = ui.add_sized(
                            [w, 64.0],
                            TextEdit::multiline(&mut sys).hint_text(i18n::t("例如：你是一个简洁的中文助手")),
                        );
                        if r.changed() {
                            if let Some(c) = pui.conv_mut() {
                                c.system = sys;
                            }
                            pui.dirty = true;
                        }
                    });

                    ui.add_space(10.0);
                    if let Some(c) = pui.conv() {
                        card(ui, |ui| {
                            ui.set_width(ui.available_width());
                            section_title(ui, i18n::t("本对话"), i18n::t("统计"));
                            ui.add_space(6.0);
                            let user = c.messages.iter().filter(|m| m.role == Role::User).count();
                            let asst = c.messages.len() - user;
                            let toks: u64 = c
                                .messages
                                .iter()
                                .filter_map(|m| m.usage.map(|u| u.total))
                                .sum();
                            kv(ui, i18n::t("消息"), &c.messages.len().to_string());
                            kv(ui, i18n::t("用户 / 助手"), &format!("{user} / {asst}"));
                            kv(
                                ui,
                                i18n::t("累计 token"),
                                &if toks > 0 { toks.to_string() } else { "—".into() },
                            );
                            kv(ui, i18n::t("创建"), &fmt_dt(Some(c.created_ms / 1000)));
                            kv(ui, i18n::t("更新"), &ago(Some(c.updated_ms / 1000)));
                        });
                    }
                });
        },
    );
}

fn provider_list(models: &[ModelView]) -> Vec<(String, String, usize)> {
    let mut map: HashMap<String, (String, usize)> = HashMap::new();
    for m in models {
        let e = map
            .entry(m.provider.clone())
            .or_insert((m.provider_status.clone(), 0));
        e.1 += 1;
    }
    let mut v: Vec<(String, String, usize)> = map
        .into_iter()
        .map(|(p, (st, n))| (p, st, n))
        .collect();
    v.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));
    v
}

fn provider_combo(ui: &mut Ui, providers: &[(String, String, usize)], cur: &mut String) {
    let label = if cur.is_empty() {
        i18n::t("（未指定 · 走网关路由）").to_string()
    } else {
        short(cur, 18)
    };
    let w = (SIDE_W - 96.0).max(120.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new(i18n::t("渠道")).size(11.0).color(TEXT_MUTED));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            egui::ComboBox::from_id_salt("pg_provider")
                .width(w)
                .selected_text(RichText::new(label).size(11.5).color(TEXT))
                .show_ui(ui, |ui| {
                    ui.set_min_width(w);
                    ui.selectable_value(cur, String::new(), i18n::t("（未指定 · 走网关路由）"));
                    for (p, st, n) in providers {
                        let (_, color) = provider_status_meta(st);
                        ui.horizontal(|ui| {
                            dot(ui, color, 3.5);
                            if ui.selectable_label(cur == p, format!("{p}  ({n})")).clicked() {
                                *cur = p.clone();
                            }
                        });
                    }
                });
        });
    });
}

fn model_combo(ui: &mut Ui, pui: &mut PlaygroundUi, providers: &[(String, String, usize)]) {
    let provider = pui.conv().map(|c| c.provider.clone()).unwrap_or_default();
    let cur = pui.conv().map(|c| c.model.clone()).unwrap_or_default();

    let label = if cur.is_empty() {
        if provider.is_empty() {
            i18n::t("（先选渠道）").to_string()
        } else {
            i18n::t("（选择模型）").to_string()
        }
    } else {
        short(&cur, 22)
    };

    let w = (SIDE_W - 96.0).max(120.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new(i18n::t("模型")).size(11.0).color(TEXT_MUTED));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            egui::ComboBox::from_id_salt("pg_model")
                .width(w)
                .selected_text(RichText::new(label).size(11.5).color(TEXT))
                .show_ui(ui, |ui| {
                    let inner = (SIDE_W - 110.0).max(200.0);
                    ui.set_min_width(inner);
                    ui.add(
                        TextEdit::singleline(&mut pui.model_search)
                            .hint_text(i18n::t("搜索模型…"))
                            .desired_width(inner - 16.0),
                    );
                    ui.add_space(4.0);

                    let pm = pui.prov_models.get(&provider).cloned();
                    let Some(pm) = pm else {
                        ui.label(
                            RichText::new(if pui.prov_loading.as_deref() == Some(provider.as_str())
                            {
                                i18n::t("加载中…")
                            } else {
                                i18n::t("该渠道模型尚未加载")
                            })
                            .size(11.0)
                            .color(TEXT_MUTED),
                        );
                        return;
                    };

                    let q = pui.model_search.trim().to_lowercase();
                    let list: Vec<&ProviderModelView> = pm
                        .models
                        .iter()
                        .filter(|m| pm.callable(m))
                        .filter(|m| q.is_empty() || m.id.to_lowercase().contains(&q))
                        .collect();
                    ui.label(
                        RichText::new(i18n::tf("{} / {} 个可调（闸门 {}）", &[&list.len(), &pm.total, &if pm.enabled_count == 0 {
                                "fail-open".to_string()
                            } else {
                                i18n::tf("{} 个放行", &[&pm.enabled_count])
                            }]))
                        .size(9.5)
                        .color(TEXT_MUTED),
                    );
                    ui.add_space(2.0);
                    ScrollArea::vertical()
                        .id_salt("pg_model_list")
                        .max_height(280.0)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            for m in &list {
                                let sel = cur == m.id;
                                let mut text = RichText::new(&m.id).size(11.0);
                                if !m.available {
                                    text = text.color(TEXT_MUTED);
                                }
                                let mut tip = i18n::tf("{} 个 key", &[&m.key_count]);
                                if let Some(cw) = m.context_window {
                                    tip.push_str(&i18n::tf(" · 上下文 {}", &[&cw]));
                                }
                                if !m.enabled && pm.enabled_count > 0 {
                                    tip.push_str(i18n::t(" · 该模型未放行"));
                                }
                                let r = ui.selectable_label(sel, text);
                                if r.on_hover_text(tip).clicked() {
                                    if let Some(c) = pui.conv_mut() {
                                        c.model = m.id.clone();
                                        c.touch();
                                    }
                                    pui.dirty = true;
                                }
                            }
                        });
                });
        });
    });

    if !provider.is_empty() && !pui.prov_models.contains_key(&provider) {
        let n = providers
            .iter()
            .find(|(p, _, _)| p == &provider)
            .map(|(_, _, n)| *n)
            .unwrap_or(0);
        ui.label(
            RichText::new(i18n::tf("该渠道共 {} 个模型，展开下拉即可加载", &[&n]))
                .size(9.5)
                .color(TEXT_MUTED),
        );
    }
}

// ── 发送 ────────────────────────────────────────────────────────────

fn send(pui: &mut PlaygroundUi, ctx: &egui::Context, base: &str) {
    if pui.stream.is_some() {
        return;
    }
    let text = pui.input.trim().to_string();
    if text.is_empty() {
        return;
    }
    let Some(idx) = pui.active_idx() else { return };
    if pui.conversations[idx].model.is_empty() {
        pui.err = Some(i18n::t("请先在右侧选择渠道与模型").to_string());
        return;
    }

    let conv = &mut pui.conversations[idx];
    conv.maybe_title(&text);
    conv.messages.push(Msg::user(text));
    conv.touch();
    pui.input.clear();
    pui.dirty = true;

    let mut msgs: Vec<ChatMsg> = Vec::new();
    if !conv.system.trim().is_empty() {
        msgs.push(ChatMsg {
            role: "system".into(),
            content: conv.system.trim().to_string(),
        });
    }
    for m in &conv.messages {
        if m.content.is_empty() || m.error.is_some() {
            continue;
        }
        msgs.push(ChatMsg {
            role: m.role.as_str().to_string(),
            content: m.content.clone(),
        });
    }

    let req = ChatRequest {
        provider: if conv.provider.is_empty() {
            None
        } else {
            Some(conv.provider.clone())
        },
        model: conv.model.clone(),
        messages: msgs,
        temperature: conv.temperature,
        max_tokens: conv.max_tokens,
    };

    let (tx, rx) = mpsc::channel();
    pui.stream = Some(Stream {
        conv_id: conv.id.clone(),
        rx,
        content: String::new(),
        reasoning: String::new(),
        started: Instant::now(),
    });
    // 2026-11-13 内核/UI 分离：chat::spawn 只收「重绘闭包」，不再碰 egui。
    let ctx = ctx.clone();
    let repaint = crate::kernel::repaint::repaint_fn(move || ctx.request_repaint());
    chat::spawn(repaint, base.to_string(), req, tx);
}

/// 停止：丢弃接收端，后台线程下一次 `send` 会失败并自行退出
fn stop_stream(pui: &mut PlaygroundUi) {
    if let Some(s) = pui.stream.take() {
        if !s.content.is_empty() || !s.reasoning.is_empty() {
            if let Some(c) = pui.conversations.iter_mut().find(|c| c.id == s.conv_id) {
                let mut m = Msg::assistant(s.content);
                m.reasoning = s.reasoning;
                c.messages.push(m);
                c.touch();
            }
            pui.dirty = true;
        }
    }
}

// ── 事件泵 ──────────────────────────────────────────────────────────

type Finished = (
    String, // conv_id
    String, // content
    String, // reasoning
    Option<Option<chat::Usage>>,
    u64,    // elapsed_ms
    Option<String>,
);

fn pump(ctx: &egui::Context, pui: &mut PlaygroundUi) {
    let finished: Option<Finished> = pui.stream.as_mut().and_then(|s| {
        let mut usage: Option<Option<chat::Usage>> = None;
        let mut elapsed = 0u64;
        let mut error: Option<String> = None;
        let mut done = false;
        loop {
            let ev = match s.rx.try_recv() {
                Ok(ev) => ev,
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    if !done {
                        error = Some("Stream worker disconnected".into());
                        done = true;
                    }
                    break;
                }
            };
            match ev {
                ChatEvent::Delta {
                    content,
                    reasoning,
                } => {
                    s.content.push_str(&content);
                    s.reasoning.push_str(&reasoning);
                }
                ChatEvent::Done {
                    usage: u,
                    elapsed_ms,
                } => {
                    usage = Some(u);
                    elapsed = elapsed_ms;
                    done = true;
                }
                ChatEvent::Error(e) => {
                    error = Some(e);
                    done = true;
                }
            }
        }
        if !done {
            return None;
        }
        Some((
            s.conv_id.clone(),
            std::mem::take(&mut s.content),
            std::mem::take(&mut s.reasoning),
            usage,
            elapsed,
            error,
        ))
    });

    match finished {
        Some((conv_id, content, reasoning, usage, elapsed, error)) => {
            pui.stream = None;
            if let Some(c) = pui.conversations.iter_mut().find(|c| c.id == conv_id) {
                let mut m = Msg::assistant(content);
                m.reasoning = reasoning;
                m.error = error.clone();
                m.elapsed_ms = if error.is_some() { None } else { Some(elapsed) };
                m.usage = usage.flatten().map(|u| playground_store::Usage {
                    prompt: u.prompt,
                    completion: u.completion,
                    total: u.total,
                });
                c.messages.push(m);
                c.touch();
            }
            pui.dirty = true;
            if let Some(e) = error {
                pui.err = Some(e);
            }
        }
        None => {
            if pui.stream.is_some() {
                ctx.request_repaint_after(Duration::from_millis(120));
            }
        }
    }
}

fn ensure_provider(ctx: &egui::Context, pui: &mut PlaygroundUi, provider: &str, base: &str) {
    if provider.is_empty() || pui.prov_models.contains_key(provider) {
        return;
    }
    if pui.prov_loading.as_deref() == Some(provider) || pui.prov_rx.is_some() {
        return;
    }
    if pui.prov_attempts.get(provider).is_some_and(|t| t.elapsed() < Duration::from_secs(30)) {
        return;
    }
    let p = provider.to_string();
    pui.prov_attempts.insert(p.clone(), Instant::now());
    pui.prov_loading = Some(p.clone());
    let (tx, rx) = mpsc::channel();
    pui.prov_rx = Some(rx);
    let b = base.to_string();
    let c = ctx.clone();
    std::thread::spawn(move || {
        let r = gateway::fetch_provider_models(&b, &p);
        let _ = tx.send(r);
        c.request_repaint();
    });
}

fn poll_provider(pui: &mut PlaygroundUi) {
    let Some(rx) = pui.prov_rx.as_ref() else { return };
    match rx.try_recv() {
        Ok(Ok(v)) => {
            pui.prov_models.insert(v.provider.clone(), v);
            pui.prov_loading = None;
            pui.prov_rx = None;
        }
        Ok(Err(e)) => {
            pui.err = Some(e);
            pui.prov_loading = None;
            pui.prov_rx = None;
        }
        Err(mpsc::TryRecvError::Disconnected) => {
            pui.err = Some("Model discovery worker disconnected".into());
            pui.prov_loading = None;
            pui.prov_rx = None;
        }
        Err(mpsc::TryRecvError::Empty) => {}
    }
}
