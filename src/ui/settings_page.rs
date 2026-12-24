//! 设置页：连接参数（可编辑）+ 网关配置概览（只读）+ 关于

use crate::kernel::i18n;
use crate::gateway::{ConfigView, Snapshot};
use crate::theme;
use crate::theme::*;
use crate::widgets::*;
use egui::{Color32, Frame, Margin, RichText, TextEdit, Ui};

use crate::kernel::config_io::{ConfigIo, Target};
use serde_yaml::Value;

pub enum Action {
    None,
    ApplyUrl(String),
    ApplyPoll(u64),
    SetGraphite(bool),
    Test,
    /// 把当前内存配置写回磁盘（POST /admin/save）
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
    /// （key = "provider|rule_key" → 草稿值）。
    pub rules: Option<serde_json::Value>,
    pub rules_loading: bool,
    pub rules_draft: std::collections::HashMap<String, String>,
    /// F1（2026-11-18 用户截图指认「不能编辑」）：回退链编辑草稿 + 展开态
    pub fallback_draft: String,
    pub fallback_editing: bool,
    /// F1：Agent 默认模型编辑（agent 名 → 模型草稿）+ 编辑模式开关
    pub agent_models_draft: std::collections::HashMap<String, String>,
    pub agent_editing: bool,
}

impl Default for SettingsUi {
    fn default() -> Self {
        Self {
            updater: crate::ui::updater_page::UpdateUi::default(),
            url_draft: String::new(),
            poll: 3,
            rules: None,
            rules_loading: false,
            rules_draft: std::collections::HashMap::new(),
            fallback_draft: String::new(),
            fallback_editing: false,
            agent_models_draft: std::collections::HashMap::new(),
            agent_editing: false,
        }
    }
}

fn outline_btn(ui: &mut Ui, text: &str) -> bool {
    outline_button(ui, text).clicked()
}

fn appearance_controls(ui: &mut Ui, dark: bool) -> [egui::Response; 2] {
    ui.horizontal(|ui| [
        ui.selectable_label(!dark, i18n::t("浅色")),
        ui.selectable_label(dark, if i18n::is_zh() { "深色 · 石墨" } else { "Dark · Graphite" }),
    ]).inner
}

// Keep the information and controls together without forcing two cards into
// a narrow viewport. Column width includes each card's own inner margins.
fn status_and_appearance(ui: &mut Ui, snap: Option<&Snapshot>, action: &mut Action) {
    let status = |ui: &mut Ui| {
        section_card(ui, |ui| {
            section_title(ui, i18n::t("网关状态"), i18n::t("来自 /admin/status"));
            ui.add_space(8.0);
            match snap {
                Some(s) => {
                    kv(ui, i18n::t("版本"), &s.version);
                    kv(ui, i18n::t("运行时长"), &fmt_uptime(s.uptime_seconds));
                    kv(ui, i18n::t("提供方"), &s.providers.len().to_string());
                    kv(ui, i18n::t("密钥"), &s.providers.iter().map(|p| p.total_keys).sum::<u64>().to_string());
                    kv(ui, i18n::t("总请求"), &fmt_num(s.total_requests));
                    kv(ui, i18n::t("总错误"), &fmt_num(s.total_errors));
                }
                None => muted(ui, i18n::t("正在连接…")),
            }
        });
    };
    let mut appearance = |ui: &mut Ui| {
        section_card(ui, |ui| {
            section_title(ui, i18n::t("外观"), i18n::t("当前主题"));
            ui.add_space(8.0);
            let dark = theme::prefers_graphite(ui.ctx());
            let [light, graphite] = appearance_controls(ui, dark);
            if light.clicked() && dark { *action = Action::SetGraphite(false); }
            if graphite.clicked() && !dark { *action = Action::SetGraphite(true); }
            ui.add_space(6.0);
            muted(ui, if i18n::is_zh() {
                "适用于主导航和六个主要页面。"
            } else { "Applies to navigation and the six primary pages." });
            ui.add_space(8.0);
            divider(ui);
            ui.add_space(8.0);
            section_title(ui, i18n::t("关于"), "");
            ui.add_space(4.0);
            kv(ui, i18n::t("控制台"), "FAG Console 0.1.0");
            kv(ui, i18n::t("技术栈"), "egui 0.34 / eframe 0.34 (glow)");
            kv(ui, i18n::t("数据源"), i18n::t("HTTP 只读 + 密钥动作"));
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
    let mut action = Action::None;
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
                    page_header(
                        ui,
                        i18n::t("设置"),
                        i18n::t("连接、轮询与网关配置概览（配置项只读，改动请走网关）"),
                        |ui| {
                            if conn_ok {
                                theme::dot(ui, GREEN, 4.0);
                                ui.label(RichText::new(i18n::t("已连接")).small().color(GREEN));
                            } else {
                                theme::dot(ui, RED, 4.0);
                                ui.label(RichText::new(i18n::t("未连接")).small().color(RED));
                            }
                        },
                    );
                    ui.add_space(12.0);

                    card(ui, |ui| {
                        ui.set_width(ui.available_width());
                        sui.updater.show(ui, core_version, Some(svc));
                    });
                    ui.add_space(14.0);
                    // ── 连接 ──
                    card(ui, |ui| {
                        ui.set_width(ui.available_width());
                        section_title(ui, i18n::t("连接"), i18n::t("网关地址与轮询频率"));
                        ui.add_space(8.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(i18n::t("网关地址")).small().color(TEXT_MUTED));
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
                            if outline_button(ui, i18n::t("测试连接")).clicked() {
                                action = Action::Test;
                            }
                        });
                        ui.add_space(6.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(i18n::t("轮询间隔")).small().color(TEXT_MUTED));
                            let old = sui.poll;
                            let idx = match sui.poll {
                                1 => 0,
                                3 => 1,
                                5 => 2,
                                _ => 3,
                            };
                            let new = segmented(ui, &["1s", "3s", "5s", "10s"], idx);
                            sui.poll = match new {
                                0 => 1,
                                1 => 3,
                                2 => 5,
                                _ => 10,
                            };
                            if sui.poll != old {
                                action = Action::ApplyPoll(sui.poll);
                            }
                            muted(ui, i18n::t("（保存到本地设置，重启后保持）"));
                        });
                        if let Some(e) = conn_err {
                            ui.add_space(4.0);
                            ui.collapsing(i18n::t("错误详情"), |ui| {
                                ui.label(RichText::new(e).small().color(RED));
                            });
                        }
                    });
                    ui.add_space(14.0);

                    // ── 后端服务 ──
                    card(ui, |ui| {
                        ui.set_width(ui.available_width());
                        let a = svc.ui(ui);
                        if a != crate::gwsrv::SvcAction::None {
                            action = Action::Svc(a);
                        }
                    });
                    ui.add_space(14.0);

                    // ── 配置持久化 ──
                    card(ui, |ui| {
                        ui.set_width(ui.available_width());
                        section_title(ui, i18n::t("配置持久化"), i18n::t("把当前内存配置写回磁盘（POST /admin/save）"));
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if ui
                                .add(egui::Button::new(
                                    RichText::new(i18n::t("保存配置")).size(13.0).strong(),
                                ))
                                .clicked()
                            {
                                action = Action::Save;
                            }
                            muted(
                                ui,
                                i18n::t("模型放行、密钥、路由组等改动默认只改内存；保存后重启仍生效"),
                            );
                        });
                    });
                    ui.add_space(14.0);

                    // ── R49 渠道规则库 ──
                    card(ui, |ui| {
                        ui.set_width(ui.available_width());
                        section_title(
                            ui,
                            i18n::t("渠道规则库"),
                            i18n::t("同步间隔/端点/限额/恢复策略——平台级预制行只读，渠道显式行可编辑（改完即生效）"),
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
                                muted(ui, i18n::t("加载中…"));
                            } else if sui.rules.is_none() {
                                muted(ui, i18n::t("未加载：点击「加载规则」从网关拉取 provider-rules.db 内容"));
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
                                                ui.label(RichText::new(cell).small().strong().color(TEXT_MUTED));
                                            }
                                            ui.end_row();
                                            for row in platform {
                                                let get = |k: &str| row.get(k).and_then(|v| v.as_str()).unwrap_or("—").to_string();
                                                ui.label(RichText::new(get("platform")).small().color(TEXT_MUTED));
                                                ui.label(RichText::new(get("rule_key")).monospace().small());
                                                ui.label(RichText::new(get("rule_value")).monospace().small());
                                                ui.label(RichText::new(format!("{} · {}", get("source"), get("url"))).small().color(TEXT_MUTED));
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
                                        let dkey = format!("{}|{}", provider, key);
                                        let draft = sui.rules_draft.entry(dkey.clone()).or_insert_with(|| cur.clone()).clone();
                                        ui.horizontal(|ui| {
                                            ui.label(RichText::new(key).monospace().small());
                                            ui.add_sized([160.0, 24.0], TextEdit::singleline(sui.rules_draft.get_mut(&dkey).unwrap()).font(egui::TextStyle::Monospace));
                                            if draft != cur {
                                                if ui.add_enabled(!sui.rules_loading, egui::Button::new(RichText::new(i18n::t("保存")).size(12.0).strong())).clicked() {
                                                    action = Action::PutRule {
                                                        provider: provider.clone(),
                                                        rule_key: key.to_string(),
                                                        rule_value: draft.clone(),
                                                    };
                                                }
                                                muted(ui, &i18n::tf("原值 {}", &[&cur]));
                                            } else {
                                                ui.add_enabled(false, egui::Button::new(RichText::new(i18n::t("保存")).size(12.0)));
                                            }
                                            let src = row.get("source").and_then(|v| v.as_str()).unwrap_or("");
                                            muted(ui, src);
                                        });
                                    }
                                    ui.add_space(6.0);
                                }
                                if !any {
                                    muted(ui, i18n::t("暂无渠道显式行——所有渠道继承平台级预制值"));
                                }
                            }
                        }
                    });
                    ui.add_space(14.0);

                    // ── 网关状态与外观：按内容宽度自适应排列 ──
                    status_and_appearance(ui, snap, &mut action);
                    ui.add_space(14.0);

                    // ── 路由配置 ──
                    card(ui, |ui| {
                        ui.set_width(ui.available_width());
                        section_title(ui, i18n::t("路由与回退"), i18n::t("来自 /admin/config（只读）"));
                        ui.add_space(8.0);
                        match cfg {
                            Some(c) => {
                                ui.horizontal_wrapped(|ui| {
                                    kv(ui, i18n::t("路由策略"), &c.strategy);
                                    ui.add_space(16.0);
                                    kv(ui, i18n::t("失败阈值"), &c.fail_threshold.to_string());
                                    ui.add_space(16.0);
                                    kv(ui, i18n::t("冷却"), &i18n::tf("{} 秒", &[&c.cooldown_seconds]));
                                    ui.add_space(16.0);
                                    kv(ui, i18n::t("自动发现"), if c.auto_discover { i18n::t("开") } else { i18n::t("关") });
                                });
                                ui.add_space(6.0);
                                ui.horizontal_wrapped(|ui| {
                                    kv(
                                        ui,
                                        i18n::t("自适应路由"),
                                        if c.adaptive_enabled { i18n::t("开") } else { i18n::t("关") },
                                    );
                                    ui.add_space(16.0);
                                    kv(ui, i18n::t("候选上限"), &c.candidate_limit.to_string());
                                    ui.add_space(16.0);
                                    kv(ui, i18n::t("学习窗口"), &i18n::tf("{} 天", &[&c.learning_window_days]));
                                    ui.add_space(16.0);
                                    kv(ui, i18n::t("允许付费"), if c.allow_paid { i18n::t("是") } else { i18n::t("否") });
                                });
                                ui.add_space(8.0);
                                // F1（2026-11-18 用户截图「不能编辑」）：回退链可直接
                                // 编辑——写 config.yaml 的 routing.fallback（与路由页
                                // 配置框同一落点、同一 ConfigIo 原子写），网关热重载生效。
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(i18n::t("回退链")).small().color(TEXT_MUTED));
                                    for (i, p) in c.fallback.iter().enumerate() {
                                        if i > 0 {
                                            muted(ui, "→");
                                        }
                                        badge(ui, p);
                                    }
                                    if ui.button(RichText::new("✎").size(13.0)).on_hover_text(i18n::t("编辑回退链")).clicked() {
                                        sui.fallback_editing = !sui.fallback_editing;
                                        if sui.fallback_editing {
                                            sui.fallback_draft = c.fallback.join(", ");
                                        }
                                    }
                                });
                                if sui.fallback_editing {
                                    ui.add_space(4.0);
                                    let before = sui.fallback_draft.clone();
                                    ui.horizontal(|ui| {
                                        ui.add_sized(
                                            [(ui.available_width() - 150.0).max(200.0), 24.0],
                                            TextEdit::singleline(&mut sui.fallback_draft)
                                                .font(egui::TextStyle::Monospace)
                                                .hint_text(i18n::t("逗号分隔，按顺序兜底：model-a, model-b"))
                                                .desired_width(f32::INFINITY),
                                        );
                                        if outline_btn(ui, i18n::t("保存")) {
                                            let list: Vec<String> = sui
                                                .fallback_draft
                                                .split([',', '，'])
                                                .map(|x| x.trim().to_string())
                                                .filter(|x| !x.is_empty())
                                                .collect();
                                            let val = Value::Sequence(
                                                list.iter().map(|x| Value::String(x.clone())).collect(),
                                            );
                                            // 实际落点=顶层 fallback:（config.yaml L39，
                                            // 与路由页 model.rs put(["fallback"]) 同路径；
                                            // 此前误写 routing.fallback——该键不存在）
                                            action = match io.set_path(
                                                Target::Config,
                                                &["fallback"],
                                                &val,
                                            ) {
                                                Ok(()) => {
                                                    sui.fallback_editing = false;
                                                    Action::Note(Ok(i18n::tf(
                                                        "回退链已写入 config.yaml：{}（网关热重载后生效）",
                                                        &[&list.join(" → ")],
                                                    )))
                                                }
                                                Err(e) => Action::Note(Err(e)),
                                            };
                                        }
                                        if outline_btn(ui, i18n::t("取消")) {
                                            sui.fallback_editing = false;
                                            sui.fallback_draft = before;
                                        }
                                    });
                                }
                                ui.add_space(8.0);
                                divider(ui);
                                ui.add_space(8.0);
                                ui.horizontal_wrapped(|ui| {
                                    kv(ui, i18n::t("监听"), &format!("{}:{}", c.server_host, c.server_port));
                                    ui.add_space(16.0);
                                    kv(ui, i18n::t("并发上限"), &c.max_concurrent.to_string());
                                    ui.add_space(16.0);
                                    kv(ui, i18n::t("请求超时"), &i18n::tf("{} 秒", &[&c.request_timeout]));
                                    ui.add_space(16.0);
                                    kv(ui, i18n::t("日志级别"), &c.log_level);
                                });
                                ui.add_space(6.0);
                                ui.horizontal_wrapped(|ui| {
                                    kv(
                                        ui,
                                        i18n::t("健康检查"),
                                        &i18n::tf("{} 每 {} 秒", &[&if c.watcher_enabled { i18n::t("开") } else { i18n::t("关") }, &c.watcher_interval]),
                                    );
                                    ui.add_space(16.0);
                                    kv(ui, i18n::t("配置提供方"), &c.provider_count.to_string());
                                    ui.add_space(16.0);
                                    kv(ui, i18n::t("配置模型别名"), &c.model_count.to_string());
                                });
                            }
                            None => {
                                muted(ui, i18n::t("配置加载中…"));
                            }
                        }
                    });
                    ui.add_space(14.0);

                    // ── Agent 默认模型 ──
                    card(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_wrapped(|ui| {
                            section_title(ui, i18n::t("Agent 默认模型"), i18n::t("来自 /admin/config.agents"));
                            // F1：编辑模式开关——每个 agent 的默认模型可直接改
                            // （写 adaptive_routing.agent_profiles.<agent>.model）
                            if ui.button(RichText::new("✎").size(13.0)).on_hover_text(i18n::t("编辑默认模型")).clicked() {
                                sui.agent_editing = !sui.agent_editing;
                                if sui.agent_editing {
                                    if let Some(c) = cfg {
                                        for (agent, model) in &c.agent_models {
                                            sui.agent_models_draft
                                                .entry(agent.clone())
                                                .or_insert_with(|| model.clone());
                                        }
                                    }
                                }
                            }
                        });
                        ui.add_space(8.0);
                        match cfg {
                            Some(c) if !c.agent_models.is_empty() && !sui.agent_editing => {
                                ui.horizontal_wrapped(|ui| {
                                    for (agent, model) in &c.agent_models {
                                        Frame::new()
                                            .fill(SECONDARY)
                                            .corner_radius(egui::CornerRadius::same(6))
                                            .inner_margin(Margin::symmetric(8, 4))
                                            .show(ui, |ui| {
                                                ui.horizontal(|ui| {
                                                    ui.label(
                                                        RichText::new(agent)
                                                            .size(11.5)
                                                            .color(TEXT_MUTED),
                                                    );
                                                    ui.label(
                                                        RichText::new("→")
                                                            .size(11.5)
                                                            .color(TEXT_MUTED),
                                                    );
                                                    ui.label(
                                                        RichText::new(model).size(11.5).color(TEXT),
                                                    );
                                                });
                                            });
                                        ui.add_space(6.0);
                                    }
                                });
                            }
                            Some(c) if !c.agent_models.is_empty() => {
                                for (agent, model) in &c.agent_models {
                                    let draft = sui
                                        .agent_models_draft
                                        .get(agent)
                                        .cloned()
                                        .unwrap_or_else(|| model.clone());
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(format!("{agent} →"))
                                                .size(11.5)
                                                .color(TEXT_MUTED),
                                        );
                                        let mut d = draft.clone();
                                        ui.add_sized(
                                            [220.0, 24.0],
                                            TextEdit::singleline(&mut d)
                                                .font(egui::TextStyle::Monospace)
                                                .desired_width(f32::INFINITY),
                                        );
                                        sui.agent_models_draft.insert(agent.clone(), d.clone());
                                        if d != *model && outline_btn(ui, i18n::t("保存")) {
                                            let val = Value::String(d.clone());
                                            // 实际落点=顶层 agents.<agent>.default_model
                                            //（config.yaml「agents:」段；此前误写
                                            // adaptive_routing.agent_profiles.*.model）
                                            action = match io.set_path(
                                                Target::Config,
                                                &["agents", agent.as_str(), "default_model"],
                                                &val,
                                            ) {
                                                Ok(()) => Action::Note(Ok(i18n::tf(
                                                    "{} 默认模型已写入 config.yaml：{}（网关热重载后生效）",
                                                    &[agent, &d],
                                                ))),
                                                Err(e) => Action::Note(Err(e)),
                                            };
                                        }
                                    });
                                }
                            }
                            _ => {
                                muted(ui, i18n::t("加载中…"));
                            }
                        }
                    });

                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        theme::dot(ui, Color32::from_rgb(0xD9, 0xD9, 0xD9), 3.0);
                        ui.label(
                            RichText::new(
                                i18n::t("本控制台只读网关配置；所有修改请通过网关 API 或配置文件完成"),
                            )
                            .small()
                            .color(TEXT_MUTED),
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
fn settings_status_and_appearance_pair_wide_stack_narrow_without_clipping() {
    use crate::ui::dashboard_page::compact_layout_test_support as layout;
    let snap = Snapshot { version: "0.3.3-test.123456789".into(), total_requests: 303_456_789,
        ..Default::default() };
    for (width, paired) in [(1200.0, true), (900.0, true), (500.0, false)] {
        let ctx = egui::Context::default();
        theme::apply_light(&ctx);
        theme::set_graphite(&ctx, false);
        let viewport = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 1000.0));
        let output = ctx.run_ui(egui::RawInput { screen_rect: Some(viewport), ..Default::default() }, |ui| {
            let mut action = Action::None;
            status_and_appearance(ui, Some(&snap), &mut action);
            assert!(matches!(action, Action::None));
        });
        let gateway = layout::card(&output.shapes, i18n::t("网关状态"), false);
        let appearance = layout::card(&output.shapes, i18n::t("外观"), false);
        layout::no_overlap(gateway, appearance, paired);
        assert!(viewport.expand(1.0).contains_rect(gateway));
        assert!(viewport.expand(1.0).contains_rect(appearance));
        layout::in_card(gateway, layout::text(&output.shapes, &snap.version));
        layout::in_card(appearance, layout::text(&output.shapes, i18n::t("关于")));
        layout::in_card(appearance, layout::text(&output.shapes, "FAG Console 0.1.0"));
    }
}

#[cfg(all(windows, feature = "fixture-frame-export"))]
pub(crate) fn fixture_status_appearance(ui: &mut Ui, snap: &Snapshot) {
    // Only this exact read-only production block: no SettingsUi, UpdateUi,
    // Svc, local configuration, process scan, updater or service command.
    let mut action = Action::None;
    status_and_appearance(ui, Some(snap), &mut action);
}
