//! 设置页：连接参数（可编辑）+ 网关配置概览（只读）+ 关于

use crate::kernel::i18n;
use crate::gateway::{ConfigView, Snapshot};
use crate::theme;
use crate::widgets::{*, surface::{self, Tone}};
use crate::ui::trace_page::observation_skin as skin;
use crate::theme::graphite::{self, palette_for_ui};
use egui::{Frame, Margin, RichText, TextEdit, Ui};

use crate::kernel::config_io::ConfigIo;
use crate::ui::routes_page::LocalAgentModelEditor;

pub enum Action {
    None,
    ApplyUrl(String),
    ApplyPoll(u64),
    SetGraphite(bool),
    Test,
    /// Navigate to the route page only; local editing still requires explicit entry.
    OpenRoutes,
    /// Persist the selected gateway state file (POST /admin/save), not local YAML.
    Save,
    /// 后端服务启停
    Svc(crate::gwsrv::SvcAction),
    /// R49：重新拉取渠道规则库（GET /admin/provider-rules）
    FetchRules,
    /// R49：保存一条规则（PUT /admin/provider-rules，名字级 upsert）
    PutRule {
        provider: String,
        rule_key: String,
        rule_value: String,
    },
    /// F1：本地写 config.yaml 后的状态回执（成功绿/失败红由 main 层判断前缀）
    Note(Result<String, String>),
}

pub struct SettingsUi {
    pub updater: crate::ui::updater_page::UpdateUi,
    pub url_draft: String,
    pub poll: u64,
    /// R49 渠道规则库面板：数据（网关原始 JSON）、加载态、编辑草稿
    /// Tuple identity avoids collisions when either component contains '|'.
    pub rules: Option<serde_json::Value>,
    pub rules_loading: bool,
    pub rules_failed: bool,
    pub rules_draft: std::collections::HashMap<(String, String), String>,
    /// Explicit local file scope; never seeded from a remote runtime response.
    pub(crate) agent_editor: Option<LocalAgentModelEditor>,
}

impl Default for SettingsUi {
    fn default() -> Self {
        Self {
            updater: crate::ui::updater_page::UpdateUi::default(),
            url_draft: String::new(),
            poll: 3,
            rules: None,
            rules_loading: false,
            rules_failed: false,
            rules_draft: std::collections::HashMap::new(),
            agent_editor: None,
        }
    }
}

fn rule_edit_row(ui: &mut egui::Ui, sui: &mut SettingsUi, provider: &str, key: &str, cur: &str, source: &str, action: &mut Action) -> egui::Response {
    let writable = sui.rules_writable();
    let draft = sui.rules_draft.entry((provider.to_owned(), key.to_owned())).or_insert_with(|| cur.to_owned());
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(key).monospace().small());
        ui.add_enabled(writable, TextEdit::singleline(&mut *draft).desired_width(160.0).font(egui::TextStyle::Monospace));
        // Evaluate the live draft after TextEdit processes this frame.
        let changed = draft.as_str() != cur;
        let save = ui.add_enabled(writable && changed, egui::Button::new(RichText::new(i18n::t("保存")).size(12.0)));
        if save.clicked() {
            *action = Action::PutRule { provider: provider.to_owned(), rule_key: key.to_owned(), rule_value: draft.clone() };
        }
        if changed { skin::muted(ui, &i18n::tf("原值 {}", &[&cur])); }
        skin::muted(ui, source);
        save
    }).inner
}

impl SettingsUi {
    pub(crate) fn rules_writable(&self) -> bool {
        self.rules.is_some() && !self.rules_loading && !self.rules_failed
    }

    // Only a validated successful fetch may restore editing. Keep previous
    // data and drafts visible but locked after a failed read or write.
    pub(crate) fn finish_rules(&mut self, result: Result<serde_json::Value, String>) -> Result<(), String> {
        self.rules_loading = false;
        match result {
            Ok(value) => {
                self.rules = Some(value);
                self.rules_draft.clear();
                self.rules_failed = false;
                Ok(())
            }
            Err(err) => {
                self.rules_failed = true;
                Err(err)
            }
        }
    }

    pub fn leave_agent_editor(&mut self) { self.agent_editor = None; }
}

fn appearance_controls(ui: &mut Ui, dark: bool) -> [egui::Response; 2] {
    ui.horizontal(|ui| [
        surface::choice(ui, !dark, i18n::t("浅色")),
        surface::choice(ui, dark, if i18n::is_zh() { "深色 · 石墨" } else { "Dark · Graphite" }),
    ]).inner
}

// Keep the information and controls together without forcing two cards into
// a narrow viewport. Column width includes each card's own inner margins.
fn status_and_appearance(ui: &mut Ui, snap: Option<&Snapshot>, action: &mut Action) {
    let status = |ui: &mut Ui| {
        skin::section_card(ui, |ui| {
            skin::section_title(ui, i18n::t("网关状态"), i18n::t("来自 /admin/status"));
            ui.add_space(8.0);
            match snap {
                Some(s) => {
                    let keys = s.reported_key_counts();
                    let available = keys.available.map(fmt_num).unwrap_or_else(|| "—".into());
                    let total = keys.total.map(fmt_num).unwrap_or_else(|| "—".into());
                    let metrics = [
                        (i18n::t("版本"), s.version.clone()),
                        (i18n::t("运行时长"), fmt_uptime(s.uptime_seconds)),
                        (i18n::t("提供方"), i18n::tf("{} 个（{} 健康）", &[&s.providers.len(), &s.healthy_count()])),
                        (i18n::t("密钥"), i18n::tf("{} / {} 可用", &[&available, &total])),
                        (i18n::t("总请求"), fmt_num(s.total_requests)),
                        (i18n::t("总错误"), fmt_num(s.total_errors)),
                    ];
                    // Measure the longest full key/value pair, including the
                    // shared kv label slot, before choosing two compact lanes.
                    let font = egui::TextStyle::Small.resolve(ui.style());
                    let gap = ui.spacing().item_spacing.x;
                    let pair_width = metrics.iter().map(|(label, value)| {
                        let label_width = ui.painter().layout_no_wrap((*label).to_owned(), font.clone(), palette_for_ui(ui).text).size().x;
                        let value_width = ui.painter().layout_no_wrap(value.clone(), font.clone(), palette_for_ui(ui).text).size().x;
                        96.0f32.max(label_width) + gap + value_width + 4.0
                    }).fold(0.0f32, f32::max);
                    if ui.available_width() >= 2.0 * pair_width + gap {
                        for row in metrics.chunks(2) {
                            ui.columns(2, |cols| {
                                for (col, (label, value)) in cols.iter_mut().zip(row) {
                                    skin::kv(col, label, value);
                                }
                            });
                        }
                    } else {
                        for (label, value) in &metrics { skin::kv(ui, label, value); }
                    }
                }
                None => skin::muted(ui, i18n::t("正在连接…")),
            }
        });
    };
    let mut appearance = |ui: &mut Ui| {
        skin::section_card(ui, |ui| {
            skin::section_title(ui, i18n::t("外观"), i18n::t("当前主题"));
            ui.add_space(4.0);
            let dark = theme::prefers_graphite(ui.ctx());
            let [light, graphite] = appearance_controls(ui, dark);
            if light.clicked() && dark { *action = Action::SetGraphite(false); }
            if graphite.clicked() && !dark { *action = Action::SetGraphite(true); }
            ui.add_space(4.0);
            skin::muted(ui, if i18n::is_zh() {
                "适用于主导航和已支持的页面，其他页面暂用浅色。"
            } else { "Applies to navigation and supported pages; other pages remain light." });
            ui.add_space(6.0);
            skin::divider(ui);
            ui.add_space(6.0);
            skin::section_title(ui, i18n::t("关于"), "");
            skin::kv(ui, i18n::t("控制台"), env!("HARBOR_CONSOLE_BUILD_VERSION"));
            skin::kv(ui, i18n::t("技术栈"), "egui 0.34 / eframe 0.34 (glow)");
            skin::kv(ui, i18n::t("数据源"), i18n::t("HTTP 管理接口 + 本地配置文件"));
        });
    };
    if ui.available_width() >= 760.0 {
        ui.columns(2, |cols| {
            status(&mut cols[0]);
            appearance(&mut cols[1]);
        });
    } else {
        status(ui);
        ui.add_space(8.0);
        appearance(ui);
    }
}

// Core /admin/save persists its configured state file. This is independent
// of local YAML editing and does not itself reload configuration.
fn persistence_controls(ui: &mut Ui, action: &mut Action) -> egui::Response {
    skin::section_title(ui, i18n::t("网关状态落盘"), i18n::t("保存所选网关的运行状态（POST /admin/save）"));
    ui.add_space(8.0);
    ui.horizontal_wrapped(|ui| {
        let response = ui.add(egui::Button::new(
            RichText::new(i18n::t("立即保存状态")).size(13.0).strong(),
        ));
        if response.clicked() { *action = Action::Save; }
        skin::muted(ui, i18n::t("写入网关的状态文件，不写入本地 config.yaml 或 keys.yaml。"));
        response
    }).inner
}

// Settings displays the selected runtime report, never seeds a local write
// from it. The only fallback editor is the scoped route configuration page.
fn fallback_summary(ui: &mut Ui, cfg: Option<&ConfigView>, action: &mut Action) -> egui::Response {
    let response = ui.horizontal_wrapped(|ui| {
        skin::muted(ui, i18n::t("回退链"));
        let response = skin::outline_button(ui, i18n::t("前往路由配置"))
            .on_hover_text(i18n::t("在路由页选择本地文件编辑，再打开配置。此处仅跳转，不写入文件。"));
        if let Some(c) = cfg {
            if c.fallback.is_empty() { skin::muted(ui, "—"); }
            for (i, model) in c.fallback.iter().enumerate() {
                if i > 0 { skin::muted(ui, "→"); }
                surface::badge(ui, model, Tone::Neutral);
            }
        } else {
            skin::muted(ui, "—");
        }
        response
    }).inner;
    if response.clicked() { *action = Action::OpenRoutes; }
    response
}

pub fn show(
    ui: &mut Ui,
    snap: Option<&Snapshot>,
    conn_ok: bool,
    conn_err: Option<&str>,
    core_version: Option<&str>,
    cfg: Option<&ConfigView>,
    base: &str,
    sui: &mut SettingsUi,
    svc: &mut crate::gwsrv::Svc,
    io: &ConfigIo,
) -> Action {
    graphite::page(ui, |ui| show_surface(ui, snap, conn_ok, conn_err, core_version, cfg, base, sui, svc, io))
}

fn show_surface(
    ui: &mut Ui,
    snap: Option<&Snapshot>,
    conn_ok: bool,
    conn_err: Option<&str>,
    core_version: Option<&str>,
    cfg: Option<&ConfigView>,
    base: &str,
    sui: &mut SettingsUi,
    svc: &mut crate::gwsrv::Svc,
    io: &ConfigIo,
) -> Action {
    let p = palette_for_ui(ui);
    let mut action = Action::None;
    if let Some(error) = sui.agent_editor.as_mut().and_then(|editor| editor.poll_validate(io).err()) {
        sui.leave_agent_editor();
        action = Action::Note(Err(error));
    }
    if sui.url_draft.is_empty() {
        sui.url_draft = base.to_string();
    }

    Frame::new()
        .inner_margin(Margin {
            left: page_margin_x(ui),
            right: page_margin_x(ui),
            top: 14,
            bottom: 20,
            ..Default::default()
        })
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .scroll_bar_visibility(
                    egui::containers::scroll_area::ScrollBarVisibility::AlwaysVisible,
                )
                .show(ui, |ui| {
                    skin::page_header(
                        ui,
                        i18n::t("设置"),
                        i18n::t("连接、轮询、运行态概览与明确的本地配置编辑"),
                        |ui| {
                            if conn_ok {
                                theme::dot(ui, p.green, 4.0);
                                ui.label(RichText::new(i18n::t("已连接")).small().color(p.green));
                            } else {
                                theme::dot(ui, p.red, 4.0);
                                ui.label(RichText::new(i18n::t("未连接")).small().color(p.red));
                            }
                        },
                    );
                    ui.add_space(12.0);

                    skin::card(ui, |ui| {
                        ui.set_width(ui.available_width());
                        sui.updater.show(ui, core_version, Some(svc));
                    });
                    ui.add_space(14.0);
                    // ── 连接 ──
                    skin::card(ui, |ui| {
                        ui.set_width(ui.available_width());
                        skin::section_title(ui, i18n::t("连接"), i18n::t("网关地址与轮询频率"));
                        ui.add_space(8.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(i18n::t("网关地址")).small().color(p.text_muted));
                            let address = ui.add_sized(
                                [320.0, 26.0],
                                TextEdit::singleline(&mut sui.url_draft)
                                    .font(egui::TextStyle::Monospace),
                            );
                            let enter = address.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                            if ui
                                .add_enabled(
                                    sui.url_draft.trim() != base,
                                    egui::Button::new(RichText::new(i18n::t("应用")).size(13.0)),
                                )
                                .clicked()
                                || (enter && sui.url_draft.trim() != base)
                            {
                                let u = sui.url_draft.trim().trim_end_matches('/').to_string();
                                if !u.is_empty() {
                                    action = Action::ApplyUrl(u);
                                }
                            }
                            if skin::outline_button(ui, i18n::t("测试连接")).clicked() {
                                action = Action::Test;
                            }
                        });
                        ui.add_space(6.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(i18n::t("轮询间隔")).small().color(p.text_muted));
                            let old = sui.poll;
                            let idx = match sui.poll {
                                1 => 0,
                                3 => 1,
                                5 => 2,
                                _ => 3,
                            };
                            let new = skin::segmented(ui, &["1s", "3s", "5s", "10s"], idx);
                            sui.poll = match new {
                                0 => 1,
                                1 => 3,
                                2 => 5,
                                _ => 10,
                            };
                            if sui.poll != old {
                                action = Action::ApplyPoll(sui.poll);
                            }
                            skin::muted(ui, i18n::t("（保存到本地设置，重启后保持）"));
                        });
                        if let Some(e) = conn_err {
                            ui.add_space(4.0);
                            ui.collapsing(i18n::t("错误详情"), |ui| {
                                ui.label(RichText::new(e).small().color(p.red));
                            });
                        }
                    });
                    ui.add_space(14.0);

                    // ── 后端服务 ──
                    skin::card(ui, |ui| {
                        ui.set_width(ui.available_width());
                        let a = svc.ui(ui);
                        if a != crate::gwsrv::SvcAction::None {
                            action = Action::Svc(a);
                        }
                    });
                    ui.add_space(14.0);

                    // ── Runtime state persistence (not local YAML) ──
                    skin::card(ui, |ui| {
                        ui.set_width(ui.available_width());
                        let _ = persistence_controls(ui, &mut action);
                    });
                    ui.add_space(14.0);

                    // ── R49 渠道规则库 ──
                    skin::card(ui, |ui| {
                        ui.set_width(ui.available_width());
                        skin::section_title(
                            ui,
                            i18n::t("渠道规则库"),
                            i18n::t("同步间隔/端点/限额/恢复策略：平台预制行只读，渠道覆盖可编辑；写入后待网关同步。"),
                        );
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(!sui.rules_loading, egui::Button::new(
                                    RichText::new(i18n::t("加载规则")).size(13.0),
                                ))
                                .clicked()
                            {
                                action = Action::FetchRules;
                            }
                            if sui.rules_loading {
                                skin::muted(ui, i18n::t("加载中…"));
                            } else if sui.rules_failed {
                                skin::muted(ui, if sui.rules.is_some() {
                                    i18n::t("规则读取或保存未确认：下方为旧数据与草稿，仅供查看。请重新加载规则。")
                                } else {
                                    i18n::t("规则读取失败：尚无数据，请重新加载规则。")
                                });
                            } else if sui.rules.is_none() {
                                skin::muted(ui, i18n::t("未加载：点击「加载规则」从网关拉取 provider-rules.db 内容"));
                            }
                        });
                        if let Some(rules) = sui.rules.clone() {
                            ui.add_space(8.0);
                            // 平台级预制行（只读，锚=实际调用端点 host）
                            if let Some(platform) = rules.get("platform_rules").and_then(|v| v.as_array()) {
                                if !platform.is_empty() {
                                    ui.label(RichText::new(i18n::t("平台级预制行（按 base_url 域名匹配，只读）")).small().strong());
                                    ui.add_space(4.0);
                                    egui::Grid::new("provider_rules_platform")
                                        .num_columns(4)
                                        .spacing([12.0, 4.0])
                                        .striped(true)
                                        .show(ui, |ui| {
                                            for cell in [i18n::t("平台域名"), i18n::t("规则"), i18n::t("值"), i18n::t("出处")] {
                                                ui.label(RichText::new(cell).small().strong().color(p.text_muted));
                                            }
                                            ui.end_row();
                                            for row in platform {
                                                let get = |k: &str| row.get(k).and_then(|v| v.as_str()).unwrap_or("—").to_string();
                                                ui.label(RichText::new(get("platform")).small().color(p.text_muted));
                                                ui.label(RichText::new(get("rule_key")).monospace().small());
                                                ui.label(RichText::new(get("rule_value")).monospace().small());
                                                ui.label(RichText::new(format!("{} · {}", get("source"), get("url"))).small().color(p.text_muted));
                                                ui.end_row();
                                            }
                                        });
                                    ui.add_space(8.0);
                                }
                            }
                            // 渠道显式行（可编辑；无显式行=继承平台级）
                            if let Some(providers) = rules.get("providers").and_then(|v| v.as_object()) {
                                let mut any = false;
                                for (provider, rows) in providers {
                                    let Some(rows) = rows.as_array() else { continue };
                                    if rows.is_empty() { continue; }
                                    any = true;
                                    ui.label(RichText::new(i18n::tf("{} 的显式行（覆盖平台级）", &[provider])).small().strong());
                                    ui.add_space(4.0);
                                    for row in rows {
                                        let Some(key) = row.get("rule_key").and_then(|v| v.as_str()) else { continue };
                                        let cur = row.get("rule_value").and_then(|v| v.as_str()).unwrap_or("").to_string();
                                        let src = row.get("source").and_then(|v| v.as_str()).unwrap_or("");
                                        let _ = rule_edit_row(ui, sui, provider, key, &cur, src, &mut action);
                                    }
                                    ui.add_space(6.0);
                                }
                                if !any {
                                    skin::muted(ui, i18n::t("未返回渠道显式覆盖规则"));
                                }
                            }
                        }
                    });
                    ui.add_space(14.0);

                    // ── 网关状态与外观：按内容宽度自适应排列 ──
                    status_and_appearance(ui, snap, &mut action);
                    ui.add_space(14.0);

                    // ── 路由配置 ──
                    skin::card(ui, |ui| {
                        ui.set_width(ui.available_width());
                        skin::section_title(ui, i18n::t("路由与回退"), i18n::t("来自 /admin/config（只读）"));
                        ui.add_space(8.0);
                        fallback_summary(ui, cfg, &mut action);
                        ui.add_space(8.0);
                        match cfg {
                            Some(c) => {
                                ui.horizontal_wrapped(|ui| {
                                    skin::kv(ui, i18n::t("路由策略"), &c.strategy);
                                    ui.add_space(16.0);
                                    skin::kv(ui, i18n::t("失败阈值"), &c.fail_threshold.to_string());
                                    ui.add_space(16.0);
                                    skin::kv(ui, i18n::t("冷却"), &i18n::tf("{} 秒", &[&c.cooldown_seconds]));
                                    ui.add_space(16.0);
                                    skin::kv(ui, i18n::t("自动发现"), if c.auto_discover { i18n::t("开") } else { i18n::t("关") });
                                });
                                ui.add_space(6.0);
                                ui.horizontal_wrapped(|ui| {
                                    skin::kv(
                                        ui,
                                        i18n::t("自适应路由"),
                                        if c.adaptive_enabled { i18n::t("开") } else { i18n::t("关") },
                                    );
                                    ui.add_space(16.0);
                                    skin::kv(ui, i18n::t("候选上限"), &c.candidate_limit.to_string());
                                    ui.add_space(16.0);
                                    skin::kv(ui, i18n::t("学习窗口"), &i18n::tf("{} 天", &[&c.learning_window_days]));
                                    ui.add_space(16.0);
                                    skin::kv(ui, i18n::t("允许付费"), if c.allow_paid { i18n::t("是") } else { i18n::t("否") });
                                });
                                ui.add_space(8.0);
                                ui.add_space(8.0);
                                skin::divider(ui);
                                ui.add_space(8.0);
                                ui.horizontal_wrapped(|ui| {
                                    skin::kv(ui, i18n::t("监听"), &format!("{}:{}", c.server_host, c.server_port));
                                    ui.add_space(16.0);
                                    skin::kv(ui, i18n::t("并发上限"), &c.max_concurrent.to_string());
                                    ui.add_space(16.0);
                                    skin::kv(ui, i18n::t("请求超时"), &i18n::tf("{} 秒", &[&c.request_timeout]));
                                    ui.add_space(16.0);
                                    skin::kv(ui, i18n::t("日志级别"), &c.log_level);
                                });
                                ui.add_space(6.0);
                                ui.horizontal_wrapped(|ui| {
                                    skin::kv(
                                        ui,
                                        i18n::t("健康检查"),
                                        &i18n::tf("{} 每 {} 秒", &[&if c.watcher_enabled { i18n::t("开") } else { i18n::t("关") }, &c.watcher_interval]),
                                    );
                                    ui.add_space(16.0);
                                    skin::kv(ui, i18n::t("配置提供方"), &c.provider_count.to_string());
                                    ui.add_space(16.0);
                                    skin::kv(ui, i18n::t("配置模型别名"), &c.model_count.to_string());
                                });
                            }
                            None => {
                                skin::muted(ui, i18n::t("配置加载中…"));
                            }
                        }
                    });
                    ui.add_space(14.0);

                    // ── Agent 默认模型 ──
                    skin::card(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_wrapped(|ui| {
                            skin::section_title(ui, i18n::t("Agent 默认模型"), if sui.agent_editor.is_some() { "config.yaml / agents" } else { i18n::t("来自 /admin/config.agents") });
                            if sui.agent_editor.is_some() {
                                if skin::outline_button(ui, i18n::t("返回运行态")).clicked() {
                                    sui.leave_agent_editor();
                                }
                            } else if skin::outline_button(ui, i18n::t("编辑本地 Agent 默认模型")).clicked() {
                                match LocalAgentModelEditor::enter(io) {
                                    Ok(editor) => sui.agent_editor = Some(editor),
                                    Err(e) => action = Action::Note(Err(e)),
                                }
                            }
                        });
                        ui.add_space(8.0);
                        if let Some(editor) = sui.agent_editor.as_mut() {
                            skin::muted(ui, i18n::t("本地文件编辑（不代表所选网关运行态）"));
                            ui.label(RichText::new(editor.path().display().to_string()).monospace().small()).on_hover_text(editor.path().display().to_string());
                            skin::muted(ui, i18n::t("保存仅写入本地 config.yaml；运行态生效需另行确认。"));
                            if editor.rows.is_empty() {
                                skin::muted(ui, i18n::t("本地配置未定义 Agent。"));
                            }
                            let mut save = None;
                            for row in &mut editor.rows {
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(RichText::new(&row.name).small().color(p.text_muted));
                                    ui.add(TextEdit::singleline(&mut row.draft).font(egui::TextStyle::Monospace).desired_width(220.0));
                                    if ui.add_enabled(row.draft != row.current && !row.draft.trim().is_empty(), egui::Button::new(i18n::t("保存"))).clicked() {
                                        save = Some((row.name.clone(), row.draft.clone()));
                                    }
                                });
                            }
                            if let Some((name, draft)) = save {
                                action = Action::Note(editor.save(io, &name, &draft)
                                    .map(|_| i18n::tf("{} 默认模型已写入本地 config.yaml；运行态未确认。", &[&name])));
                            }
                        } else { match cfg {
                            Some(c) if !c.agent_models.is_empty() => {
                                ui.horizontal_wrapped(|ui| {
                                    for (agent, model) in &c.agent_models {
                                        Frame::new()
                                            .fill(p.secondary)
                                            .corner_radius(egui::CornerRadius::same(6))
                                            .inner_margin(Margin::symmetric(8, 4))
                                            .show(ui, |ui| {
                                                ui.horizontal(|ui| {
                                                    ui.label(
                                                        RichText::new(agent)
                                                            .size(11.5)
                                                            .color(p.text_muted),
                                                    );
                                                    ui.label(
                                                        RichText::new("→")
                                                            .size(11.5)
                                                            .color(p.text_muted),
                                                    );
                                                    ui.label(
                                                        RichText::new(model).size(11.5).color(p.text),
                                                    );
                                                });
                                            });
                                        ui.add_space(6.0);
                                    }
                                });
                            }
                            Some(_) => { skin::muted(ui, i18n::t("所选网关未报告 Agent 默认模型。")); },
                            None => { skin::muted(ui, i18n::t("尚未取得所选网关运行态数据")); },
                        } }
                    });

                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        theme::dot(ui, p.text_muted, 3.0);
                        ui.label(
                            RichText::new(
                                i18n::t("运行态与本地文件独立显示；本地写入不代表运行态已生效。"),
                            )
                            .small()
                            .color(p.text_muted),
                        );
                    });
                });
        });
    action
}

#[cfg(test)]
#[test]
fn both_appearance_controls_accept_pointer_input() {
    let ctx = egui::Context::default();
    let frame = |dark, events| {
        let mut positions = [egui::Pos2::ZERO; 2];
        let mut clicked = [false; 2];
        let _output = ctx.run_ui(egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(500.0, 300.0))),
            events, ..Default::default()
        }, |ui| {
            let responses = appearance_controls(ui, dark);
            for (index, response) in responses.iter().enumerate() {
                positions[index] = response.rect.center();
                clicked[index] = response.clicked();
            }
        });
        (positions, clicked)
    };
    for (dark, index) in [(false, 1), (true, 0)] {
        let pos = frame(dark, vec![]).0[index];
        let event = |pressed| vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos, button: egui::PointerButton::Primary, pressed,
                modifiers: egui::Modifiers::NONE,
            },
        ];
        assert_eq!(frame(dark, event(true)).1, [false; 2]);
        assert!(frame(dark, event(false)).1[index]);
    }
}

#[cfg(test)]
#[test]
fn settings_fallback_navigation_is_available_without_runtime_config() {
    for dark in [false, true] {
        let ctx = crate::ui::widgets::surface_paint_test_support::context(dark);
        let cfg = ConfigView { fallback: vec!["route-fixture".into()], ..Default::default() };
        for report in [Some(&cfg), None] {
            let render = |events| {
                let mut pos = egui::Pos2::ZERO;
                let mut action = Action::None;
                let output = ctx.run_ui(egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 560.0))),
                    events, ..Default::default()
                }, |ui| {
                    graphite::scope(ui, |ui| {
                        pos = fallback_summary(ui, report, &mut action).rect.center();
                    });
                });
                (pos, action, output)
            };
            let (pos, action, _) = render(vec![]);
            assert!(matches!(action, Action::None));
            let event = |pressed| vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed,
                    modifiers: egui::Modifiers::NONE },
            ];
            assert!(matches!(render(event(true)).1, Action::None));
            assert!(matches!(render(event(false)).1, Action::OpenRoutes));
        }
    }
}

#[cfg(test)]
#[test]
fn settings_status_and_appearance_pair_wide_stack_narrow_without_clipping() {
    use crate::ui::dashboard_page::compact_layout_test_support as layout;
    let snap = Snapshot { ok: true, version: "0.3.3-test.123456789".into(), total_requests: 303_456_789,
        providers: vec![crate::gateway::ProviderView { name: "fixture".into(), computed_status: "healthy".into(),
            total_keys: 7, available_keys: 5, total_keys_reported: Some(7), available_keys_reported: Some(5),
            ..Default::default() }], ..Default::default() };
    for ((width, paired), dark) in [(1200.0, true), (900.0, true), (500.0, false)]
        .into_iter().flat_map(|pair| [(pair, false), (pair, true)]) {
        let ctx = egui::Context::default();
        theme::apply_light(&ctx);
        theme::set_graphite(&ctx, dark);
        let viewport = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 1000.0));
        let output = ctx.run_ui(egui::RawInput { screen_rect: Some(viewport), ..Default::default() }, |ui| {
            graphite::scope(ui, |ui| {
                let mut action = Action::None;
                status_and_appearance(ui, Some(&snap), &mut action);
                assert!(matches!(action, Action::None));
            });
        });
        let gateway = layout::card(&output.shapes, i18n::t("网关状态"), dark);
        let appearance = layout::card(&output.shapes, i18n::t("外观"), dark);
        layout::no_overlap(gateway, appearance, paired);
        assert!(viewport.expand(1.0).contains_rect(gateway));
        assert!(viewport.expand(1.0).contains_rect(appearance));
        layout::in_card(gateway, layout::text(&output.shapes, &snap.version));
        layout::in_card(gateway, layout::text(&output.shapes, &i18n::tf("{} / {} 可用", &[&"5", &"7"])));
        layout::in_card(gateway, layout::text(&output.shapes, &i18n::tf("{} 个（{} 健康）", &[&1, &1])));
        layout::in_card(appearance, layout::text(&output.shapes, i18n::t("关于")));
        layout::in_card(appearance, layout::text(&output.shapes, env!("HARBOR_CONSOLE_BUILD_VERSION")));
    }
}


#[cfg(test)]
#[test]
fn settings_entry_paints_update_service_and_controls_without_actions_in_both_themes() {
    use crate::ui::widgets::surface_paint_test_support as paint;
    use crate::ui::updater_page::idle_paint_fixture;
    let snap = Snapshot { version: "fixture-gateway-version".into(), total_requests: 303_456_789, ..Default::default() };
    let cfg = ConfigView {
        fallback: vec!["fixture-fallback".into()],
        agent_models: vec![("fixture-agent".into(), "fixture-agent-model".into())],
        ..Default::default()
    };
    for dark in [false, true] {
        let ctx = paint::context(dark);
        let p = graphite::palette(&ctx);
        let mut sui = SettingsUi {
            updater: idle_paint_fixture(), url_draft: String::new(), poll: 3,
            rules: None, rules_loading: false, rules_failed: false, rules_draft: Default::default(),
            agent_editor: None,
        };
        // Non-local, synthetic service: scan(false) cannot initiate a TCP probe,
        // no process owned, no install/force/refresh interaction is sent.
        let mut svc = crate::gwsrv::Svc::new(std::env::temp_dir().join("harbor-theme-paint-fixture-nonexistent"));
        svc.local = false;
        svc.exe = None;
        svc.checked = true;
        svc.running = false;
        svc.api_ok = false;
        svc.last_exit = Some("Fixture service failure".into());
        let io = ConfigIo::default();
        let render = |sui: &mut SettingsUi, svc: &mut crate::gwsrv::Svc| ctx.run_ui(egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 2600.0))),
            ..Default::default()
        }, |ui| {
            let act = show(ui, Some(&snap), false, Some("Fixture connection warning"), Some("fixture-core-version"),
                Some(&cfg), "http://example.invalid:9010", sui, svc, &io);
            assert!(matches!(act, Action::None));
            assert_eq!(palette_for_ui(ui).card, crate::theme::CARD);
        });
        let _ = render(&mut sui, &mut svc);
        let frame = render(&mut sui, &mut svc);
        paint::assert_ink(&frame.shapes, i18n::t("未连接"), p.red);
        paint::assert_ink(&frame.shapes, "Fixture service failure", p.red);
        paint::assert_ink(&frame.shapes, i18n::t("未检测到监听服务"), p.text_muted);
        paint::assert_ink(&frame.shapes, "fixture-fallback", p.text_muted);
        paint::assert_ink(&frame.shapes, "fixture-agent-model", p.text);
        paint::assert_ink(&frame.shapes, "Harbor 当前版本：fixture-core-version", p.text);
        let chosen = if dark {
            if i18n::is_zh() { "深色 · 石墨" } else { "Dark · Graphite" }
        } else { i18n::t("浅色") };
        paint::assert_ink(&frame.shapes, chosen, if dark { p.text } else { p.on_accent });
        paint::assert_fill(&frame.shapes, p.card);
        paint::assert_fill(&frame.shapes, p.secondary);
        assert_eq!(sui.url_draft, "http://example.invalid:9010");
        assert_eq!(sui.poll, 3);
        assert!(sui.agent_editor.is_none());
        assert!(!svc.busy());
    }
}

#[cfg(all(windows, feature = "fixture-frame-export"))]
pub(crate) fn fixture_status_appearance(ui: &mut Ui, snap: &Snapshot) {
    // Only this exact read-only production block: no SettingsUi, UpdateUi,
    // Svc, local configuration, process scan, updater or service command.
    let mut action = Action::None;
    status_and_appearance(ui, Some(snap), &mut action);
}

#[cfg(test)]
#[test]
fn settings_runtime_persistence_has_accurate_scope_and_explicit_action() {
    use crate::ui::dashboard_page::compact_layout_test_support as layout;
    for dark in [false, true] {
        let ctx = egui::Context::default();
        theme::apply_light(&ctx);
        theme::set_graphite(&ctx, dark);
        let render = |events| {
            let mut action = Action::None;
            let mut pos = egui::Pos2::ZERO;
            let frame = ctx.run_ui(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 560.0))),
                events, ..Default::default()
            }, |ui| { graphite::scope(ui, |ui| {
                pos = persistence_controls(ui, &mut action).rect.center();
            }); });
            (pos, action, frame)
        };
        let (pos, action, frame) = render(vec![]);
        assert!(matches!(action, Action::None));
        let _ = layout::text(&frame.shapes, i18n::t("网关状态落盘"));
        let _ = layout::text(&frame.shapes, i18n::t("立即保存状态"));
        let _ = layout::text(&frame.shapes, i18n::t("写入网关的状态文件，不写入本地 config.yaml 或 keys.yaml。"));
        let event = |pressed| vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed,
                modifiers: egui::Modifiers::NONE },
        ];
        assert!(matches!(render(event(true)).1, Action::None));
        assert!(matches!(render(event(false)).1, Action::Save));
    }
}

#[cfg(test)]
#[test]
fn settings_rules_failure_locks_old_rows_and_preserves_distinct_drafts() {
    let mut state = SettingsUi::default();
    assert!(!state.rules_writable());
    assert!(state.finish_rules(Err("offline".into())).is_err());
    assert!(state.rules_failed && state.rules.is_none());
    let snapshot = serde_json::json!({"platform_rules":[],"providers":{}});
    state.finish_rules(Ok(snapshot.clone())).unwrap();
    assert!(state.rules_writable());
    state.rules_draft.insert(("a|b".into(), "c".into()), "first".into());
    state.rules_draft.insert(("a".into(), "b|c".into()), "second".into());
    assert_eq!(state.rules_draft.len(), 2);
    state.rules_loading = true;
    assert!(!state.rules_writable());
    assert!(state.finish_rules(Err("invalid response".into())).is_err());
    assert!(!state.rules_writable());
    assert_eq!(state.rules.as_ref(), Some(&snapshot));
    assert_eq!(state.rules_draft.len(), 2);
    state.finish_rules(Ok(snapshot)).unwrap();
    assert!(state.rules_writable());
    assert!(state.rules_draft.is_empty());
}

#[cfg(test)]
#[test]
fn settings_rules_real_row_refuses_stale_click_and_submits_current_tuple_value() {
    for dark in [false, true] {
        let ctx = egui::Context::default();
        theme::apply_light(&ctx);
        theme::set_graphite(&ctx, dark);
        let mut sui = SettingsUi::default();
        let snapshot = serde_json::json!({"platform_rules":[],"providers":{}});
        sui.finish_rules(Ok(snapshot.clone())).unwrap();
        sui.rules_draft.insert(("a|b".into(),"c".into()), "new value".into());
        sui.rules_draft.insert(("a".into(),"b|c".into()), "not this value".into());
        let render = |sui: &mut SettingsUi, events| {
            let mut action = Action::None;
            let mut pos = egui::Pos2::ZERO;
            let mut enabled = false;
            let _frame = ctx.run_ui(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 560.0))),
                events, ..Default::default()
            }, |ui| {
                let response = rule_edit_row(ui, sui, "a|b", "c", "old", "manual", &mut action);
                pos = response.rect.center();
                enabled = response.enabled();
            });
            (pos, enabled, action)
        };
        let (pos, enabled, _) = render(&mut sui, vec![]);
        assert!(enabled);
        let click = |pressed| vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE },
        ];
        sui.finish_rules(Err("offline".into())).unwrap_err();
        assert!(!render(&mut sui, vec![]).1);
        assert!(matches!(render(&mut sui, click(true)).2, Action::None));
        assert!(matches!(render(&mut sui, click(false)).2, Action::None));
        assert_eq!(sui.rules_draft.len(), 2);
        sui.finish_rules(Ok(snapshot)).unwrap();
        sui.rules_draft.insert(("a|b".into(),"c".into()), "new value".into());
        sui.rules_draft.insert(("a".into(),"b|c".into()), "not this value".into());
        let _ = render(&mut sui, vec![]);
        assert!(matches!(render(&mut sui, click(true)).2, Action::None));
        match render(&mut sui, click(false)).2 {
            Action::PutRule { provider, rule_key, rule_value } => {
                assert_eq!((provider.as_str(), rule_key.as_str(), rule_value.as_str()), ("a|b", "c", "new value"));
            }
            _ => panic!("fresh explicit save must emit the exact tuple and draft"),
        }
    }
}
