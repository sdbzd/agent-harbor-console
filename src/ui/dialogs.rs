use crate::kernel::i18n;
use crate::config_io::{key_fingerprint, yaml_scalar, Target};
use crate::gateway::Snapshot;
use crate::keys_page::{provider_kinds, AddProvider, KeysUi, PickerMsg};
use crate::theme::*;
use crate::widgets::{badge, badge_color, primary_button_enabled, switch};
use egui::{Button, Color32, CornerRadius, Frame, Id, Margin, Modal, RichText, ScrollArea, Stroke};
use std::sync::mpsc::Sender;

/// 行内「编辑」弹窗状态
#[derive(Clone)]
pub struct EditKey {
    pub provider: String,
    pub key_id: String,
    pub masked: String,
    pub draft: String,
    pub tier_paid: bool,
}

/// 「导出」弹窗状态（items 在打开时从当前可见列表捕获）
#[derive(Clone)]
pub struct ExportState {
    pub format: usize,                              // 0 JSON 1 ENV
    pub raw: Option<Vec<(String, String, String)>>, // provider, masked, 全文 key
    pub loading: bool,
    pub status: Option<(bool, String)>,
    pub saved_path: Option<String>,
}

impl ExportState {
    pub fn new(_items: Vec<(String, String, String)>) -> Self {
        Self {
            format: 0,
            raw: None,
            loading: true,
            status: None,
            saved_path: None,
        }
    }
}

/// 行内「删除」确认弹窗状态
#[derive(Clone)]
pub struct DeleteKey {
    pub provider: String,
    pub key_id: String,
    pub masked: String,
}

/// 行内「详情」弹窗状态
#[derive(Clone)]
pub struct KeyDetail {
    pub provider: String,
    pub key_id: String,
    pub masked: String,
    pub status_word: String,
    pub usage: Option<f64>,
    pub rpd_used: Option<u64>,
    pub rpd_limit: Option<u64>,
    pub success: u64,
    pub fail: u64,
    pub last_error: Option<u16>,
    pub data: Option<serde_json::Value>,
    pub loading: bool,
}

pub const MODAL_FRAME: fn() -> Frame = || {
    Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(18))
};

pub fn show(
    ctx: &egui::Context,
    snap: &Snapshot,
    base: &str,
    cmd_tx: &Sender<crate::gateway::Cmd>,
    act_tx: &Sender<Result<String, String>>,
    _export_tx: &Sender<Result<String, String>>, // 导出抓取由打开时的 spawn_export_fetch 发起
    picker_tx: &Sender<PickerMsg>,
    kui: &mut KeysUi,
) {
    // ── 添加密钥（模态） ──
    if let Some(mut add) = kui.adding.clone() {
        let mut do_add = false;
        let mut cancel = false;
        let resp = Modal::new(Id::new("dlg_add"))
            .frame(MODAL_FRAME())
            .show(ctx, |ui| {
                ui.label(RichText::new(i18n::t("添加密钥")).heading().strong());
                ui.add_space(4.0);
                ui.label(
                    RichText::new(i18n::t("选择提供方，粘贴该提供方的 API key。"))
                        .small()
                        .color(TEXT_MUTED),
                );
                ui.add_space(10.0);
                ui.label(RichText::new(i18n::t("提供方")).small().color(TEXT_MUTED));
                ui.horizontal_wrapped(|ui| {
                    // 渠道来源：网关已加载的 + config.yaml 里配了但网关还没加载的（如刚新建）
                    let mut names: Vec<String> =
                        snap.providers.iter().map(|p| p.name.clone()).collect();
                    for n in kui.prov_enabled.keys() {
                        if !names.contains(n) {
                            names.push(n.clone());
                        }
                    }
                    names.sort();
                    if names.is_empty() {
                        ui.label(
                            RichText::new(i18n::t("还没有任何渠道，先点「＋ 添加渠道」"))
                                .small()
                                .color(TEXT_MUTED),
                        );
                    }
                    for p in &names {
                        let sel = add.provider == *p;
                        if chip(ui, p, sel).clicked() {
                            add.provider = p.clone();
                        }
                    }
                });
                ui.add_space(8.0);
                ui.label(RichText::new(i18n::t("密钥值")).small().color(TEXT_MUTED));
                ui.add_sized(
                    [440.0, 26.0],
                    egui::TextEdit::singleline(&mut add.key)
                        .hint_text(i18n::t("粘贴 API key"))
                        .font(egui::TextStyle::Monospace),
                );
                ui.add_space(8.0);
                ui.label(RichText::new(i18n::t("新增密钥继承渠道的计费分级；请在添加前核对实际收费政策。")).small().color(TEXT_MUTED));
                ui.add_space(14.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if primary_button(ui, i18n::t("添加")).clicked() {
                        do_add = true;
                    }
                    if outline_button(ui, i18n::t("取消")).clicked() {
                        cancel = true;
                    }
                });
            });
        if resp.should_close() {
            cancel = true;
        }
        if do_add && !add.key.trim().is_empty() && !add.provider.trim().is_empty() {
            // 直写 keys.yaml（用户裁定 2026-11-03：不再走 /admin 的增删接口）
            let prov = add.provider.clone();
            let value = add.key.trim().to_string();
            let result = (|| -> Result<(), String> {
                if !kui.io.read_enabled()?.contains_key(&prov) {
                    return Err(i18n::t("渠道尚未出现在本地配置，请核对部署目录").into());
                }
                let keys = kui.io.read_keys()?;
                if keys.get(&prov).is_some_and(|ks| ks.iter().any(|k| k == &value)) {
                    return Err(i18n::t("该渠道已配置这把密钥").into());
                }
                kui.io.ensure_provider(Target::Keys, &prov, |e| e.list_add("api_keys", &value))
            })();
            match result {
                Ok(()) => {
                    kui.io_error = None;
                    kui.focus_provider(&prov);
                    let _ = act_tx.send(Ok(i18n::tf("已写入密钥配置：{}，待热加载后手动验证", &[&prov])));
                    let _ = cmd_tx.send(crate::gateway::Cmd::Refresh);
                    kui.adding = None;
                }
                Err(e) => {
                    kui.io_error = Some(e.clone());
                    let _ = act_tx.send(Err(e));
                    kui.adding = Some(add); // 保留输入，便于重试
                }
            }
        } else if cancel {
            kui.adding = None;
        } else {
            kui.adding = Some(add);
        }
    }

    // ── 添加渠道（自定义 provider，模态） ──
    if let Some(mut add) = kui.add_provider.clone() {
        let mut do_add = false;
        let mut cancel = false;
        let resp = Modal::new(Id::new("dlg_add_channel"))
            .frame(MODAL_FRAME())
            .show(ctx, |ui| {
                ui.set_width(520.0);
                ui.label(RichText::new(i18n::t("添加渠道")).heading().strong());
                ui.add_space(4.0);
                ui.label(
                    RichText::new(
                        i18n::t("在 config.yaml 的 providers 段新建一个自定义渠道，可同时把第一把 key 写进 keys.yaml。"),
                    )
                    .small()
                    .color(TEXT_MUTED),
                );
                ui.add_space(12.0);

                egui::Grid::new("dlg_add_channel_grid")
                    .num_columns(2)
                    .spacing([14.0, 8.0])
                    .show(ui, |ui| {
                        form_label(ui, i18n::t("渠道名"));
                        ui.add(
                            egui::TextEdit::singleline(&mut add.name)
                                .hint_text(i18n::t("例如 my_provider（字母 / 数字 / 下划线 / 连字符）"))
                                .desired_width(330.0)
                                .font(egui::TextStyle::Monospace),
                        );
                        ui.end_row();

                        form_label(ui, i18n::t("类型"));
                        egui::ComboBox::from_id_salt("dlg_add_channel_kind")
                            .width(330.0)
                            .selected_text(provider_kinds()[add.kind].1)
                            .show_ui(ui, |ui| {
                                for (i, (_, shown)) in provider_kinds().iter().enumerate() {
                                    ui.selectable_value(&mut add.kind, i, *shown);
                                }
                            });
                        ui.end_row();

                        form_label(ui, "Base URL");
                        ui.add(
                            egui::TextEdit::singleline(&mut add.base_url)
                                .hint_text("https://api.example.com/v1")
                                .desired_width(330.0)
                                .font(egui::TextStyle::Monospace),
                        );
                        ui.end_row();

                        form_label(ui, i18n::t("健康检查模型"));
                        ui.add(
                            egui::TextEdit::singleline(&mut add.health_model)
                                .hint_text(i18n::t("可留空，留空则用渠道第一把模型探测"))
                                .desired_width(330.0)
                                .font(egui::TextStyle::Monospace),
                        );
                        ui.end_row();

                        form_label(ui, i18n::t("认证方式"));
                        ui.horizontal(|ui| {
                            if chip(ui, "Authorization: Bearer", add.auth == 0).clicked() {
                                add.auth = 0;
                            }
                            if chip(ui, "x-api-key", add.auth == 1).clicked() {
                                add.auth = 1;
                            }
                        });
                        ui.end_row();

                        form_label(ui, i18n::t("超时（秒）"));
                        ui.add(egui::DragValue::new(&mut add.timeout_secs).range(5..=600));
                        ui.end_row();

                        form_label(ui, i18n::t("密钥分级"));
                        ui.horizontal(|ui| {
                            if chip(ui, i18n::t("免费"), !add.paid).clicked() {
                                add.paid = false;
                            }
                            if chip(ui, i18n::t("付费"), add.paid).clicked() {
                                add.paid = true;
                            }
                        });
                        ui.end_row();

                        form_label(ui, i18n::t("启用"));
                        ui.horizontal(|ui| {
                            let mut on = add.enabled;
                            switch(ui, &mut on);
                            add.enabled = on;
                            ui.label(
                                RichText::new(if add.enabled { i18n::t("启用") } else { i18n::t("停用") })
                                    .small()
                                    .color(if add.enabled { GREEN } else { TEXT_MUTED }),
                            );
                        });
                        ui.end_row();

                        form_label(ui, i18n::t("第一把 API Key"));
                        ui.add(
                            egui::TextEdit::singleline(&mut add.key)
                                .hint_text(i18n::t("可留空，之后在密钥页添加"))
                                .desired_width(330.0)
                                .font(egui::TextStyle::Monospace),
                        );
                        ui.end_row();
                    });

                if let Some(err) = &add.error {
                    ui.add_space(8.0);
                    ui.label(RichText::new(err).small().color(RED));
                }

                ui.add_space(14.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if primary_button(ui, i18n::t("添加")).clicked() {
                        do_add = true;
                    }
                    if outline_button(ui, i18n::t("取消")).clicked() {
                        cancel = true;
                    }
                });
            });
        if resp.should_close() {
            cancel = true;
        }
        if do_add {
            match add_channel(kui, &add) {
                Ok(()) => {
                    kui.focus_provider(add.name.trim());
                    kui.navigate_to_provider = Some(add.name.trim().to_string());
                    let _ = act_tx.send(Ok(i18n::tf("已写入渠道配置：{}，待热加载后手动验证", &[&add.name.trim()])));
                    let _ = cmd_tx.send(crate::gateway::Cmd::Refresh);
                    kui.add_provider = None;
                }
                Err(e) => {
                    kui.io_error = Some(e.clone());
                    add.error = Some(e);
                    kui.add_provider = Some(add); // 保留输入，便于重试
                }
            }
        } else if cancel {
            kui.add_provider = None;
        } else {
            kui.add_provider = Some(add);
        }
    }

    // ── 编辑密钥（模态，预填当前全文） ──
    if let Some(mut ed) = kui.editing.clone() {
        let mut save = false;
        let mut cancel = false;
        let resp = Modal::new(Id::new("dlg_edit"))
            .frame(MODAL_FRAME())
            .show(ctx, |ui| {
                ui.label(RichText::new(i18n::t("编辑密钥")).heading().strong());
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&ed.provider).small().strong());
                    ui.label(
                        RichText::new(&ed.masked)
                            .monospace()
                            .small()
                            .color(TEXT_MUTED),
                    );
                });
                ui.add_space(10.0);
                ui.label(RichText::new(i18n::t("密钥值")).small().color(TEXT_MUTED));
                ui.add_sized(
                    [440.0, 26.0],
                    egui::TextEdit::singleline(&mut ed.draft)
                        .hint_text(i18n::t("载入中…"))
                        .font(egui::TextStyle::Monospace),
                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(i18n::t("分级")).small().color(TEXT_MUTED));
                    if chip(ui, i18n::t("免费"), !ed.tier_paid).clicked() {
                        ed.tier_paid = false;
                    }
                    if chip(ui, i18n::t("付费"), ed.tier_paid).clicked() {
                        ed.tier_paid = true;
                    }
                });
                ui.add_space(14.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if primary_button(ui, i18n::t("保存")).clicked() {
                        save = true;
                    }
                    if outline_button(ui, i18n::t("取消")).clicked() {
                        cancel = true;
                    }
                });
            });
        if resp.should_close() {
            cancel = true;
        }
        if save && !ed.draft.trim().is_empty() {
            // 直写 keys.yaml（用户裁定 2026-11-03：不再走 /admin 的增删改接口）
            let prov = ed.provider.clone();
            let kid = ed.key_id.clone();
            let new_value = ed.draft.trim().to_string();
            // 改值 = 改 keys.yaml + 指纹跟着迁移（停用标记不能留在旧值上）
            let result = (|| -> Result<(), String> {
                let old = kui.io.find_value(&prov, &kid)?;
                let new_id = key_fingerprint(&new_value);
                kui.io
                    .mutate(Target::Keys, &prov, |e| e.list_replace("api_keys", &old, &new_value))?;
                if kui
                    .io
                    .read_disabled_keys()?
                    .get(&prov)
                    .is_some_and(|v| v.iter().any(|x| x == &kid))
                {
                    kui.io.mutate(Target::Config, &prov, |e| {
                        e.list_replace("disabled_keys", &kid, &new_id)
                    })?;
                }
                Ok(())
            })();
            match result {
                Ok(()) => {
                    kui.io_error = None;
                    let _ = act_tx.send(Ok(i18n::tf("已更新 {} 的密钥值", &[&prov])));
                    let _ = cmd_tx.send(crate::gateway::Cmd::Refresh);
                    kui.editing = None;
                }
                Err(e) => {
                    kui.io_error = Some(e.clone());
                    let _ = act_tx.send(Err(e));
                    kui.editing = Some(ed); // 保留输入，便于重试
                }
            }
        } else if cancel {
            kui.editing = None;
        } else {
            kui.editing = Some(ed);
        }
    }

    // ── 导出（模态） ──
    if let Some(mut ex) = kui.exporting.clone() {
        let mut close = false;
        let mut do_copy = false;
        let mut do_save = false;
        let resp = Modal::new(Id::new("dlg_export"))
            .frame(MODAL_FRAME())
            .show(ctx, |ui| {
                ui.label(RichText::new(i18n::t("导出密钥")).heading().strong());
                ui.add_space(4.0);
                ui.label(
                    RichText::new(
                        i18n::t("明文导出当前可见的全部密钥（与网关明文存储策略一致，注意保管）。"),
                    )
                    .small()
                    .color(TEXT_MUTED),
                );
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(i18n::t("格式")).small().color(TEXT_MUTED));
                    if chip(ui, "JSON", ex.format == 0).clicked() {
                        ex.format = 0;
                    }
                    if chip(ui, "ENV", ex.format == 1).clicked() {
                        ex.format = 1;
                    }
                    if ex.loading {
                        ui.label(RichText::new(i18n::t("正在读取全文密钥…")).small().color(TEXT_MUTED));
                    }
                });
                ui.add_space(8.0);
                Frame::new()
                    .fill(SECONDARY)
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::same(10))
                    .show(ui, |ui| {
                        ScrollArea::vertical().max_height(240.0).show(ui, |ui| {
                            match (&ex.raw, ex.loading) {
                                (Some(items), false) => {
                                    let text = match ex.format {
                                        1 => build_env(items),
                                        _ => build_json(items),
                                    };
                                    ui.label(RichText::new(&text).monospace().size(11.5));
                                }
                                _ => {
                                    ui.label(RichText::new("…").color(TEXT_MUTED));
                                }
                            }
                        });
                    });
                if let Some((ok, msg)) = &ex.status {
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(msg)
                            .small()
                            .color(if *ok { GREEN } else { RED }),
                    );
                }
                ui.add_space(12.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if outline_button(ui, i18n::t("关闭")).clicked() {
                        close = true;
                    }
                    if outline_button(ui, i18n::t("保存文件")).clicked() && !ex.loading && ex.raw.is_some()
                    {
                        do_save = true;
                    }
                    if primary_button(ui, i18n::t("复制全部")).clicked() && !ex.loading && ex.raw.is_some()
                    {
                        do_copy = true;
                    }
                });
            });
        if resp.should_close() {
            close = true;
        }
        if do_copy {
            if let Some(items) = &ex.raw {
                let text = match ex.format {
                    1 => build_env(items),
                    _ => build_json(items),
                };
                ctx.copy_text(text);
                ex.status = Some((true, i18n::t("已复制到剪贴板").into()));
            }
        }
        if do_save {
            if let Some(items) = &ex.raw {
                let text = match ex.format {
                    1 => build_env(items),
                    _ => build_json(items),
                };
                let dir = std::env::current_dir().unwrap_or_default().join("exports");
                let _ = std::fs::create_dir_all(&dir);
                let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
                let ext = if ex.format == 1 { "env" } else { "json" };
                let path = dir.join(format!("keys-{stamp}.{ext}"));
                match std::fs::write(&path, &text) {
                    Ok(_) => {
                        ex.saved_path = Some(path.display().to_string());
                        ex.status = Some((true, i18n::tf("已保存：{}", &[&path.display()])));
                    }
                    Err(e) => ex.status = Some((false, i18n::tf("保存失败：{}", &[&e]))),
                }
            }
        }
        if close {
            kui.exporting = None;
        } else {
            kui.exporting = Some(ex);
        }
    }

    // ── 删除确认（行内「删除」→ 模态） ──
    if let Some(del) = kui.delete_confirm.clone() {
        let mut confirm = false;
        let mut cancel = false;
        let resp = Modal::new(Id::new("dlg_delete"))
            .frame(MODAL_FRAME())
            .show(ctx, |ui| {
                ui.set_width(420.0);
                ui.label(RichText::new(i18n::t("删除密钥")).heading().strong());
                ui.add_space(4.0);
                ui.label(
                    RichText::new(i18n::t("删除后该密钥将从 config.yaml 移除，且不可撤销。"))
                        .small()
                        .color(RED),
                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&del.provider).small().strong());
                    ui.label(
                        RichText::new(&del.masked)
                            .monospace()
                            .small()
                            .color(TEXT_MUTED),
                    );
                });
                ui.add_space(14.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add(
                            Button::new(RichText::new(i18n::t("确认删除")).color(Color32::WHITE).size(13.0))
                                .fill(RED)
                                .corner_radius(CornerRadius::same(6)),
                        )
                        .clicked()
                    {
                        confirm = true;
                    }
                    if outline_button(ui, i18n::t("取消")).clicked() {
                        cancel = true;
                    }
                });
            });
        if resp.should_close() {
            cancel = true;
        }
        if confirm {
            // 直写 keys.yaml（用户裁定 2026-11-03：不再走 /admin 的删除接口）
            let prov = del.provider.clone();
            let kid = del.key_id.clone();
            let dmask = del.masked.clone();
            // 删值 = 删 keys.yaml + 清停用指纹（否则重新加同一把 key 会被静默停用）
            let result = (|| -> Result<(), String> {
                let value = kui.io.find_value(&prov, &kid)?;
                kui.io
                    .mutate(Target::Keys, &prov, |e| e.list_remove("api_keys", &value))?;
                kui.io
                    .mutate(Target::Config, &prov, |e| e.list_remove("disabled_keys", &kid))
            })();
            match result {
                Ok(()) => {
                    kui.io_error = None;
                    let _ = act_tx.send(Ok(i18n::tf("已删除 {} 的密钥 {}", &[&prov, &dmask])));
                    let _ = cmd_tx.send(crate::gateway::Cmd::Refresh);
                    kui.delete_confirm = None;
                }
                Err(e) => {
                    kui.io_error = Some(e.clone());
                    let _ = act_tx.send(Err(e));
                    kui.delete_confirm = None; // 删除失败不弹着不动，错误走横幅
                }
            }
        } else if cancel {
            kui.delete_confirm = None;
        }
    }

    // ── 密钥详情（行内「详情」→ 模态） ──
    if let Some(d) = kui.detail.clone() {
        let mut close = false;
        let mut copy = false;
        let resp = Modal::new(Id::new("dlg_detail"))
            .frame(MODAL_FRAME())
            .show(ctx, |ui| {
                ui.set_width(560.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(i18n::t("密钥详情")).heading().strong());
                    let prov = d
                        .data
                        .as_ref()
                        .and_then(|v| v["provider"].as_str())
                        .unwrap_or(&d.provider);
                    ui.label(RichText::new(prov).small().color(TEXT_MUTED));
                    ui.label(
                        RichText::new(&d.masked)
                            .monospace()
                            .small()
                            .color(TEXT_MUTED),
                    );
                });
                ui.add_space(8.0);
                let tier = d
                    .data
                    .as_ref()
                    .and_then(|v| v["tier"].as_str())
                    .unwrap_or("—");
                let status = d
                    .data
                    .as_ref()
                    .and_then(|v| v["status"].as_str())
                    .map(debug_status)
                    .unwrap_or_else(|| d.status_word.clone());
                let fingerprint = d
                    .data
                    .as_ref()
                    .and_then(|v| v["secret_revision"].as_str())
                    .unwrap_or("—");
                let models: Vec<String> = d
                    .data
                    .as_ref()
                    .and_then(|v| v["models"].as_array())
                    .map(|a| {
                        a.iter()
                            .filter_map(|m| m.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default();
                egui::Grid::new("detail_grid")
                    .num_columns(2)
                    .spacing([16.0, 6.0])
                    .show(ui, |ui| {
                        field(ui, i18n::t("状态"), &status);
                        field(ui, i18n::t("分级"), tier);
                        field(
                            ui,
                            i18n::t("用量"),
                            &d.usage
                                .map(|p| format!("{p:.0}%"))
                                .unwrap_or_else(|| "—".into()),
                        );
                        field(
                            ui,
                            "RPD",
                            &format!(
                                "{}/{}",
                                d.rpd_used
                                    .map(|v| v.to_string())
                                    .unwrap_or_else(|| "—".into()),
                                d.rpd_limit
                                    .map(|v| v.to_string())
                                    .unwrap_or_else(|| "∞".into())
                            ),
                        );
                        field(ui, i18n::t("成功/失败"), &format!("{} / {}", d.success, d.fail));
                        field(
                            ui,
                            i18n::t("最近错误"),
                            &d.last_error
                                .map(|c| format!("HTTP {c}"))
                                .unwrap_or_else(|| "—".into()),
                        );
                        field(ui, i18n::t("指纹"), &short(fingerprint, 16));
                        let kid = d
                            .data
                            .as_ref()
                            .and_then(|v| v["key_id"].as_str())
                            .unwrap_or(&d.key_id);
                        field(ui, i18n::t("密钥 ID"), &short(kid, 16));
                        field(ui, i18n::t("模型数"), &format!("{}", models.len()));
                    });
                ui.add_space(10.0);
                ui.label(RichText::new(i18n::t("密钥全文")).small().color(TEXT_MUTED));
                Frame::new()
                    .fill(SECONDARY)
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::same(10))
                    .show(ui, |ui| {
                        ui.set_width(520.0);
                        match d.data.as_ref().and_then(|v| v["key"].as_str()) {
                            Some(k) => {
                                ui.label(RichText::new(k).monospace().size(11.5));
                            }
                            None => {
                                ui.label(
                                    RichText::new(if d.loading { i18n::t("读取中…") } else { "—" })
                                        .color(TEXT_MUTED),
                                );
                            }
                        }
                    });
                if !models.is_empty() {
                    ui.add_space(10.0);
                    ui.label(
                        RichText::new(i18n::tf("模型（{}）", &[&models.len()]))
                            .small()
                            .color(TEXT_MUTED),
                    );
                    Frame::new()
                        .fill(SECONDARY)
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::same(10))
                        .show(ui, |ui| {
                            ui.set_width(520.0);
                            ScrollArea::vertical().max_height(110.0).show(ui, |ui| {
                                for m in models.iter().take(200) {
                                    ui.label(RichText::new(m).monospace().size(11.0));
                                }
                            });
                        });
                }
                ui.add_space(14.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if outline_button(ui, i18n::t("关闭")).clicked() {
                        close = true;
                    }
                    if primary_button(ui, i18n::t("复制全文")).clicked() {
                        copy = true;
                    }
                });
            });
        if resp.should_close() {
            close = true;
        }
        if copy {
            if let Some(k) = d.data.as_ref().and_then(|v| v["key"].as_str()) {
                ctx.copy_text(k.to_string());
            }
        }
        if close {
            kui.detail = None;
        } else {
            kui.detail = Some(d);
        }
    }

    // ── 刷新模型（多选启用） ──
    if kui.picker.is_some() {
        dlg_picker(ctx, base, cmd_tx, act_tx, picker_tx, kui);
    }
}

/// 刷新模型弹窗：多选（含全选）要启用的模型。
///
/// 数据源：`/admin/models/available` 的 `enabled` 字段（与模型页开关同一事实源）。
/// 写操作：`POST /admin/providers/{provider}/models/{model}/toggle`（唯一控制点）。
/// 只对「勾选状态 ≠ 刷新时状态」的模型发 toggle，应用后强制重拉模型页与启用集合。
fn dlg_picker(
    ctx: &egui::Context,
    base: &str,
    cmd_tx: &Sender<crate::gateway::Cmd>,
    act_tx: &Sender<Result<String, String>>,
    picker_tx: &Sender<PickerMsg>,
    kui: &mut KeysUi,
) {
    let Some(pk) = kui.picker.as_mut() else {
        return;
    };
    let mut close = false;
    let mut apply: Option<Vec<(String, bool)>> = None;
    let resp = Modal::new(Id::new("dlg_picker"))
        .frame(MODAL_FRAME())
        .show(ctx, |ui| {
            ui.set_width(620.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(i18n::t("刷新模型")).heading().strong());
                ui.label(RichText::new(&pk.provider).small().color(TEXT_MUTED));
                if !pk.loading && pk.err.is_none() {
                    badge(ui, &pk.rows.len().to_string());
                }
            });
            ui.add_space(4.0);
            if pk.loading {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(
                        RichText::new(i18n::t("正在刷新渠道模型并拉取清单…"))
                            .small()
                            .color(TEXT_MUTED),
                    );
                });
                return;
            }
            if let Some(e) = &pk.err {
                ui.label(RichText::new(e).small().color(RED));
                ui.add_space(4.0);
                ui.label(
                    RichText::new(i18n::t("提示：渠道被停用时网关不提供刷新，先启用该渠道。"))
                        .small()
                        .color(TEXT_MUTED),
                );
                return;
            }
            ui.label(RichText::new(&pk.note).small().color(TEXT_MUTED));
            ui.add_space(8.0);
            ui.add(
                egui::TextEdit::singleline(&mut pk.search)
                    .hint_text(i18n::t("按模型名搜索…"))
                    .desired_width(f32::INFINITY),
            );
            ui.add_space(6.0);
            let q = pk.search.trim().to_lowercase();
            let idx: Vec<usize> = pk
                .rows
                .iter()
                .enumerate()
                .filter(|(_, r)| q.is_empty() || r.model.to_lowercase().contains(&q))
                .map(|(i, _)| i)
                .collect();
            ui.horizontal(|ui| {
                if ui.button(i18n::t("全选")).clicked() {
                    for i in &idx {
                        pk.rows[*i].checked = true;
                    }
                }
                if ui.button(i18n::t("取消全选")).clicked() {
                    for i in &idx {
                        pk.rows[*i].checked = false;
                    }
                }
                if ui.button(i18n::t("反选")).clicked() {
                    for i in &idx {
                        pk.rows[*i].checked = !pk.rows[*i].checked;
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let sel = pk.rows.iter().filter(|r| r.checked).count();
                    ui.label(
                        RichText::new(i18n::tf("已选 {} / 共 {}", &[&sel, &pk.rows.len()]))
                            .small()
                            .color(TEXT_MUTED),
                    );
                });
            });
            ui.add_space(4.0);
            Frame::new()
                .fill(SECONDARY)
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::same(8))
                .show(ui, |ui| {
                    ui.set_width(600.0);
                    ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                        if idx.is_empty() {
                            ui.label(RichText::new(i18n::t("没有匹配的模型")).small().color(TEXT_MUTED));
                            return;
                        }
                        for i in &idx {
                            let r = &mut pk.rows[*i];
                            ui.horizontal(|ui| {
                                ui.checkbox(&mut r.checked, "");
                                ui.label(RichText::new(&r.model).monospace().size(12.0));
                                if r.enabled {
                                    badge_color(ui, i18n::t("已启用"), SECONDARY, GREEN);
                                }
                                if r.status != "available" {
                                    // 上游已不存在 / 无可用密钥的模型必须明确标出来，
                                    // 不能只显示一个灰色英文状态——用户会以为它还能用。
                                    let (label, color) = match r.status.as_str() {
                                        "unavailable" => (i18n::t("不存在"), RED),
                                        "disabled" => (i18n::t("已停用"), TEXT_MUTED),
                                        "partial" => (i18n::t("降级"), AMBER),
                                        _ => (r.status.as_str(), TEXT_MUTED),
                                    };
                                    ui.label(RichText::new(label).small().color(color));
                                }
                            });
                        }
                    });
                });
            ui.add_space(10.0);
            let changes: Vec<(String, bool)> = pk
                .rows
                .iter()
                .filter(|r| r.enabled != r.checked)
                .map(|r| (r.model.clone(), r.checked))
                .collect();
            let on = pk
                .rows
                .iter()
                .filter(|r| r.enabled != r.checked && r.checked)
                .count();
            let off = changes.len() - on;
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(i18n::tf("更改 {} 项（启用 {} · 停用 {}）", &[&changes.len(), &on, &off]))
                    .small()
                    .color(if changes.is_empty() { TEXT_MUTED } else { TEXT }),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if primary_button_enabled(ui, i18n::t("应用"), !changes.is_empty()).clicked() {
                        apply = Some(changes.clone());
                    }
                    if outline_button(ui, i18n::t("取消")).clicked() {
                        close = true;
                    }
                });
            });
        });
    if resp.should_close() {
        close = true;
    }
    if let Some(changes) = apply {
        let prov = pk.provider.clone();
        kui.picker = None;
        kui.picker_applying = true;
        let b = base.to_string();
        let ptx = picker_tx.clone();
        let cmd = cmd_tx.clone();
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            let mut ok = 0usize;
            let mut errs: Vec<String> = Vec::new();
            for (m, desired) in &changes {
                match crate::gateway::set_model_enabled(&b, &prov, m, *desired) {
                    Ok(_) => ok += 1,
                    Err(e) => errs.push(format!("{m}: {e}")),
                }
            }
            let msg = if errs.is_empty() {
                i18n::tf("{}：已应用 {} 项模型更改", &[&prov, &ok])
            } else {
                i18n::tf("{}：已应用 {} 项，失败 {} 项：{}", &[&prov, &ok, &errs.len(), &errs.join("；")])
            };
            let _ = ptx.send(PickerMsg::Applied(if errs.is_empty() {
                Ok(msg)
            } else {
                Err(msg)
            }));
            let _ = cmd.send(crate::gateway::Cmd::Refresh);
            repaint.request_repaint();
        });
        return;
    }
    if close {
        kui.picker = None;
    }
}

/// 打开导出时的后台抓取：逐 key GET 全文，打包成 JSON 数组字符串回传
pub fn spawn_export_fetch(
    base: String,
    items: Vec<(String, String, String)>,
    export_tx: Sender<Result<String, String>>,
) {
    std::thread::spawn(move || {
        let mut out: Vec<(String, String, String)> = Vec::new();
        for (prov, kid, masked) in &items {
            match crate::gateway::get_json(&base, &format!("/admin/providers/{prov}/keys/{kid}")) {
                Ok(v) => match v["key"].as_str() {
                    Some(full) => out.push((prov.clone(), masked.clone(), full.to_string())),
                    None => {
                        let _ = export_tx
                            .send(Err(i18n::tf("读取 {} {} 失败：响应无 key 字段", &[&prov, &masked])));
                        return;
                    }
                },
                Err(e) => {
                    let _ = export_tx.send(Err(i18n::tf("读取 {} {} 失败：{}", &[&prov, &masked, &e])));
                    return;
                }
            }
        }
        match serde_json::to_string(&out) {
            Ok(s) => {
                let _ = export_tx.send(Ok(s));
            }
            Err(e) => {
                let _ = export_tx.send(Err(i18n::tf("打包失败：{}", &[&e])));
            }
        }
    });
}

fn build_json(items: &[(String, String, String)]) -> String {
    let mut providers = serde_json::Map::new();
    for (prov, masked, full) in items {
        providers
            .entry(prov.clone())
            .or_insert_with(|| serde_json::Value::Array(Vec::new()))
            .as_array_mut()
            .expect("array")
            .push(serde_json::json!({ "masked": masked, "key": full }));
    }
    let doc = serde_json::json!({
        "generated_at": chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
        "providers": providers,
    });
    serde_json::to_string_pretty(&doc).unwrap_or_default()
}

fn build_env(items: &[(String, String, String)]) -> String {
    let mut out = String::from("# fag-console keys export\n");
    out.push_str(&format!(
        "# {}\n\n",
        chrono::Local::now().format("%Y-%m-%d %H:%M:%S")
    ));
    let mut counters: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for (prov, _masked, full) in items {
        let slug: String = prov
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() {
                    c.to_ascii_uppercase()
                } else {
                    '_'
                }
            })
            .collect();
        let n = counters.entry(slug.clone()).or_insert(0);
        *n += 1;
        out.push_str(&format!("{slug}_{n}={full}\n"));
    }
    out
}

// ── 添加渠道：落盘 ──

/// 把「添加渠道」弹窗的输入落盘：`config.yaml` 建块 + 可选 `keys.yaml` 追加 key。
///
/// 失败语义：`keys.yaml` 写失败时回滚刚建的 `config.yaml` 块，避免留下半截渠道。
fn add_channel(kui: &mut KeysUi, add: &AddProvider) -> Result<(), String> {
    let name = add.name.trim();
    if name.is_empty() {
        return Err(i18n::t("渠道名不能为空").into());
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err(i18n::t("渠道名只能包含字母、数字、下划线、连字符").into());
    }
    if kui.io.read_enabled()?.contains_key(name) {
        return Err(i18n::tf("渠道 `{}` 已存在于 config.yaml 的 providers", &[&name]));
    }
    if kui.io.read_keys()?.contains_key(name) {
        return Err(i18n::tf("渠道 `{}` 已存在于 keys.yaml 的 providers", &[&name]));
    }
    let base = add.base_url.trim();
    if base.is_empty() {
        return Err(i18n::t("Base URL 不能为空").into());
    }
    if !(base.starts_with("http://") || base.starts_with("https://")) {
        return Err(i18n::t("Base URL 必须以 http:// 或 https:// 开头").into());
    }

    let kind = provider_kinds()[add.kind].0;
    let tier = if add.paid { "paid" } else { "free" };
    let health = add.health_model.trim();
    let timeout = add.timeout_secs.max(1).to_string();
    let base = yaml_scalar(base);

    // 1) config.yaml：建渠道块（只写非默认字段，其余交给网关默认值）
    kui.io.ensure_provider(Target::Config, name, |e| {
        e.set_scalar("type", kind)?;
        e.set_scalar("enabled", if add.enabled { "true" } else { "false" })?;
        e.set_scalar("base_url", &base)?;
        e.set_scalar("key_tier", tier)?;
        e.set_scalar("timeout_seconds", &timeout)?;
        if !health.is_empty() {
            e.set_scalar("health_check_model", &yaml_scalar(health))?;
        }
        if add.auth == 1 {
            e.set_scalar("auth_header", "x-api-key")?;
        }
        Ok(())
    })?;

    // 2) keys.yaml：渠道块 + 可选第一把 key
    let key = add.key.trim().to_string();
    if let Err(e) = kui.io.ensure_provider(Target::Keys, name, |e| {
        e.set_scalar("base_url", &base)?;
        if !key.is_empty() {
            e.list_add("api_keys", &key)?;
        }
        Ok(())
    }) {
        return match kui.io.remove_provider(Target::Config, name) {
            Ok(()) => Err(i18n::tf("写入 keys.yaml 失败，已回滚 config.yaml：{}", &[&e])),
            Err(rollback) => Err(format!("keys.yaml write failed: {e}; config rollback failed: {rollback}")),
        };
    }

    kui.reload();
    kui.io_error = None;
    Ok(())
}

/// 表单左侧的弱化标签
fn form_label(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).small().color(TEXT_MUTED));
}

// 复用 keys_page 的小部件风格
fn primary_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    ui.add(
        Button::new(RichText::new(label).color(Color32::WHITE).size(13.0))
            .fill(PRIMARY)
            .corner_radius(CornerRadius::same(6)),
    )
}

fn outline_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    ui.add(
        Button::new(RichText::new(label).color(TEXT).size(13.0))
            .fill(CARD)
            .stroke(Stroke::new(1.0_f32, BORDER))
            .corner_radius(CornerRadius::same(6)),
    )
}

fn chip(ui: &mut egui::Ui, label: &str, selected: bool) -> egui::Response {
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

/// 详情网格的一行：弱化标签 + 值
fn field(ui: &mut egui::Ui, label: &str, value: &str) {
    ui.label(RichText::new(label).small().color(TEXT_MUTED));
    ui.label(RichText::new(value).small().strong());
    ui.end_row();
}

/// 单 key 详情接口的 status 是 Debug 格式（Available/RateLimited/…），映射为中文
fn debug_status(s: &str) -> String {
    match s {
        "Available" => i18n::t("可用").into(),
        "Probing" => i18n::t("探测中").into(),
        "RateLimited" => i18n::t("限流").into(),
        "Cooldown" => i18n::t("冷却").into(),
        "Disabled" => i18n::t("已禁用").into(),
        other => other.into(),
    }
}

fn short(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        s.chars().take(n).collect()
    }
}
