use crate::kernel::i18n;
use crate::config_io::{key_fingerprint, yaml_scalar, Target};
use crate::gateway::{KeyView, ProviderView, Snapshot};
use crate::keys_page::{ctl_text, key_mask_for_display, provider_kinds, AddProvider, KeysUi, PickerMsg};
use crate::theme::*;
use crate::widgets::{badge, badge_color, primary_button_enabled, switch};
use egui::{Button, Color32, CornerRadius, Frame, Id, Margin, Modal, RichText, ScrollArea, Stroke};
use std::sync::mpsc::Sender;

/// Replace a credential with new input, never a read-back draft.
#[derive(Clone)]
pub struct EditKey {
    pub provider: String,
    pub key_id: String,
    pub masked: String,
    pub draft: String,
    pub keep_disabled: bool,
}

/// An allowlisted export record from the masked admin snapshot, not a restore file.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct KeyExportRow {
    provider: String,
    key_masked: String,
    status: String,
    last_http_error: Option<u16>,
}

impl KeyExportRow {
    pub fn from_snapshot(p: &ProviderView, key: &KeyView) -> Self {
        let status = if key.disabled_by_config == Some(true) || key.operator_disabled == Some(true) {
            "disabled"
        } else if key.availability_reason.as_deref() == Some("auth_failed") {
            "invalid_credential"
        } else {
            match key.status.as_str() {
                s @ ("available" | "probing" | "rate_limited" | "cooldown" | "disabled" | "pending_config") => s,
                _ => "unknown",
            }
        };
        Self {
            provider: p.name.clone(),
            key_masked: key_mask_for_display(&key.masked),
            status: status.into(),
            last_http_error: key.last_error_status,
        }
    }
    pub fn from_local(provider: &str, key: &KeyView, configured_off: Option<bool>) -> Self {
        Self { provider:provider.into(), key_masked:key_mask_for_display(&key.masked),
            status:(match configured_off {
                Some(true) => "local_config_disabled",
                Some(false) => "local_config_not_disabled",
                None => "local_config_unknown",
            }).into(),
            last_http_error:None }
    }
}

#[derive(Clone)]
pub struct ExportState {
    pub raw: Option<Vec<KeyExportRow>>,
    local_config: bool,
    pub loading: bool,
    pub status: Option<(bool, String)>,
}

impl ExportState {
    pub fn new(items: Vec<KeyExportRow>) -> Self {
        Self { raw: Some(items), local_config:false, loading: false, status: None }
    }
    pub fn new_local(items: Vec<KeyExportRow>) -> Self {
        Self { raw: Some(items), local_config:true, loading:false, status:None }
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
    pub(crate) quota_target: Option<crate::kernel::gateway::key_quota::QuotaTarget>,
    pub provider: String,
    pub masked: String,
    pub status_word: String,
    pub tier: Option<String>,
    pub tpd_used: Option<u64>,
    pub rpd_used: Option<u64>,
    pub rpm_used: Option<u64>,
    pub tpm_used: Option<u64>,
    // Effective runtime limits from the masked snapshot, not local editable config.
    pub rpm_limit: Option<u64>,
    pub tpm_limit: Option<u64>,
    pub rpd_limit: Option<u64>,
    pub tpd_limit: Option<u64>,
    pub last_error: Option<u16>,
    pub last_success_at: Option<u64>,
    pub in_flight: Option<u64>,
    pub cooldown_at_open: Option<u64>,
    pub next_probe_at: Option<u64>,
    // Legacy App channels are not supplied by the new details flow and are
    // never rendered. The UI does not fetch per-key plaintext to show details.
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
    _export_tx: &Sender<Result<String, String>>, // Retain the legacy App signature; metadata export is local.
    picker_tx: &Sender<PickerMsg>,
    kui: &mut KeysUi,
) {
    // Revalidate the exact current target before consuming any async result
    // or rendering an enabled Apply action. No local-file fallback.
    let selected=kui.quota.target().cloned().filter(|target|kui.quota_target_current(snap,target));
    kui.quota.synchronize(selected.as_ref());
    // File drafts can never outlive the explicit local editor scope.
    let local_path = kui.local_dir_display().unwrap_or_default();
    if !kui.local_editor_active() || !kui.has_local_draft() {
        kui.clear_file_drafts();
    }
    // ── 添加密钥（模态） ──
    if let Some(mut add) = kui.adding.clone() {
        let mut do_add = false;
        let mut cancel = false;
        let resp = Modal::new(Id::new("dlg_add"))
            .frame(MODAL_FRAME())
            .show(ctx, |ui| {
                ui.set_max_width(dialog_width(ctx.content_rect().width(),440.0));
                ui.label(RichText::new(ctl_text("添加密钥 / 批量导入", "Add keys / batch import")).heading().strong());
                ui.monospace(&local_path);
                ui.add_space(4.0);
                ui.label(
                    RichText::new(ctl_text("请选择本机渠道。粘贴一把或多把原始 API Key，每行一把；整批检查通过后一次保存。", "Select a local provider. Paste one or more original API keys, one per line; the whole batch is checked before one save."))
                        .small()
                        .color(TEXT_MUTED),
                );
                ui.add_space(10.0);
                ui.label(RichText::new(i18n::t("提供方")).small().color(TEXT_MUTED));
                ui.horizontal_wrapped(|ui| {
                    // Explicit local file only; never mix remote runtime names.
                    let mut names: Vec<String> = kui.prov_enabled.keys().cloned().collect();
                    names.sort();
                    if names.is_empty() {
                        ui.label(
                            RichText::new(i18n::t("还没有任何渠道，先点「＋ 添加渠道」"))
                                .small()
                                .color(TEXT_MUTED),
                        );
                    }
                    if !names.is_empty() {
                        egui::ComboBox::from_id_salt("add-credential-provider").selected_text(
                            if add.provider.is_empty() {ctl_text("选择本机渠道","Select local provider")} else {add.provider.as_str()})
                            .show_ui(ui,|ui| {
                                egui::ScrollArea::vertical().max_height(160.0).show(ui,|ui| {
                                    for p in &names {
                                        if ui.selectable_label(add.provider==*p,p.as_str()).clicked() {
                                            add.provider=p.clone();
                                            ui.close();
                                        }
                                    }
                                });
                            });
                    }
                });
                ui.add_space(8.0);
                ui.label(RichText::new(i18n::t("密钥值")).small().color(TEXT_MUTED));
                ui.add_sized(
                    [dialog_width(ctx.content_rect().width(), 440.0), 76.0],
                    egui::TextEdit::multiline(&mut add.key)
                        .desired_rows(3)
                        .password(true)
                        .hint_text(ctl_text("每行一把 API Key（输入隐藏）", "One API key per line (input masked)"))
                        .font(egui::TextStyle::Monospace),
                );
                let count=add.key.lines().filter(|line|!line.trim().is_empty()).count();
                ui.small(if i18n::is_zh(){format!("待检查：{count} 行")}else{format!("{count} lines pending validation")});
                ui.add_space(8.0);
                ui.label(RichText::new(i18n::t("新增密钥继承渠道的计费分级；请在添加前核对实际收费政策。")).small().color(TEXT_MUTED));
                ui.add_space(14.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let ready=!add.key.trim().is_empty() && kui.prov_enabled.contains_key(&add.provider);
                    if ui.add_enabled_ui(ready,|ui|primary_button(ui,i18n::t("添加"))).inner.clicked() {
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
        if do_add && !cancel && !add.key.trim().is_empty() && !add.provider.trim().is_empty() {
            // One verified local write for the whole batch. No plaintext leaves
            // the form/writer; selected-gateway runtime is a separate authority.
            let prov = add.provider.clone();
            let result = add_local_keys(kui,&prov,&add.key);
            match result {
                Ok(count) => {
                    kui.io_error = None;
                    kui.focus_provider(&prov);
                    kui.clear_file_drafts();
                    kui.reload();
                    kui.note_local(Ok(if i18n::is_zh() {
                        format!("已保存 {count} 把本机凭据；网关生效未确认")
                    } else {
                        format!("Saved {count} local credentials; gateway application unconfirmed")
                    }));
                }
                Err(e) => {
                    kui.reload();
                    if kui.has_local_draft() { kui.adding = Some(add); }
                    kui.note_local(Err(e));
                }
            }
        } else if cancel {
            kui.clear_file_drafts();
        } else if kui.has_local_draft() {
            kui.adding = Some(add);
        }
    }

    // ── 添加渠道（自定义 provider，模态） ──
    if let Some(mut add) = kui.add_provider.clone() {
        let mut do_add = false;
        let mut cancel = false;
        let resp = provider_modal(ctx,&local_path,&mut add,&mut do_add,&mut cancel);
        if resp.should_close() {
            cancel = true;
        }
        if do_add && !cancel {
            match add_channel(kui, &add) {
                Ok(()) => {
                    kui.focus_provider(add.name.trim());
                    kui.clear_file_drafts();
                    kui.reload();
                    kui.note_local(Ok(ctl_text("已写入本地渠道配置，网关生效未确认","Local provider files written; gateway application unconfirmed").into()));
                }
                Err(e) => {
                    kui.reload();
                    if kui.has_local_draft() { add.error=Some(e.clone()); kui.add_provider=Some(add); }
                    kui.note_local(Err(e));
                }
            }
        } else if cancel {
            kui.clear_file_drafts();
        } else if kui.has_local_draft() {
            kui.add_provider = Some(add);
        }
    }

    // Explicit file-only provider edit; never derive identity from a remote row.
    if let Some(mut edit)=kui.edit_provider.clone() {
        let mut save=false;
        let mut cancel=false;
        let response=Modal::new(Id::new("dlg_edit_provider")).frame(MODAL_FRAME()).show(ctx,|ui| {
            ui.set_max_width(dialog_width(ctx.content_rect().width(),540.0));
            ui.heading(ctl_text("编辑渠道","Edit provider"));
            ui.label(ctl_text("名称（不可改）","Name (locked)"));
            ui.monospace(&edit.provider);
            ui.add(egui::Label::new(&local_path).truncate()).on_hover_text(&local_path);
            let prior_kind=edit.kind.clone();
            if edit.target==Target::Config {
                ui.label(ctl_text("配置文件：协议及备用 Base URL；连接文件中有效地址可能覆盖本地址。",
                    "Config file: protocol and fallback Base URL. An active connection-file URL may override this address."));
                egui::ComboBox::from_id_salt("edit_provider_protocol")
                    .selected_text(edit.kind.as_deref().unwrap_or(ctl_text("不更改协议","Keep protocol")))
                    .show_ui(ui,|ui| {
                        ui.selectable_value(&mut edit.kind,None,ctl_text("不更改协议","Keep protocol"));
                        for kind in EDIT_PROVIDER_KINDS {
                            ui.selectable_value(&mut edit.kind,Some(kind.to_owned()),kind);
                        }
                    });
            } else {
                ui.label(ctl_text("连接文件：有密钥且连接地址非空时覆盖配置文件地址；不会改变备用地址。",
                    "Connection file: a nonempty connection URL overrides config when keys exist. The fallback URL is unchanged."));
            }
            ui.label(ctl_text("新 Base URL（留空不改；不回填旧值）","New Base URL (blank keeps current; no old URL readback)"));
            let changed=ui.add(egui::TextEdit::singleline(&mut edit.base_url).desired_width(ui.available_width())
                .hint_text("https://api.example.com/v1")).changed();
            if changed || edit.kind!=prior_kind { edit.acknowledged=false; }
            ui.label(RichText::new(ctl_text("保存仅写入所选本机文件；网关重载后可能将现有凭据发送到新地址。请核实地址及协议，并确认凭据允许发送到该服务。",
                "Save writes only the selected local file. After reload, existing credentials may be sent to the new endpoint. Verify the endpoint, protocol and credential authorization.")).color(AMBER).small());
            ui.checkbox(&mut edit.acknowledged,ctl_text("我已核对，确认保存","Verified; confirm save"));
            if let Some(error)=&edit.error { ui.colored_label(RED,error); }
            ui.horizontal(|ui| {
                if ui.add_enabled(edit.acknowledged && (edit.kind.is_some() || !edit.base_url.trim().is_empty()),Button::new(ctl_text("保存","Save"))).clicked() { save=true; }
                if ui.button(i18n::t("取消")).clicked() { cancel=true; }
            });
        });
        if response.should_close() { cancel=true; }
        if cancel { kui.clear_file_drafts(); }
        else if save {
            match save_provider_edit(kui,&edit) {
                Ok(()) => {
                    kui.clear_file_drafts(); kui.reload();
                    kui.note_local(Ok(ctl_text("渠道已写入选定本机文件，运行态未确认","Provider edit saved to selected local file; runtime unconfirmed").into()));
                }
                Err(e) => {
                    kui.reload();
                    if kui.has_local_draft() { edit.error=Some(e.clone()); edit.acknowledged=false; kui.edit_provider=Some(edit); }
                    kui.note_local(Err(e));
                }
            }
        } else if kui.has_local_draft() { kui.edit_provider=Some(edit); }
    }

    // Replace existing Key with a new, masked input. No existing value is loaded into UI state.
    if let Some(mut ed) = kui.editing.clone() {
        let mut save = false;
        let mut cancel = false;
        let resp = Modal::new(Id::new("dlg_edit"))
            .frame(KEY_MODAL_FRAME())
            .show(ctx, |ui| {
                crate::theme::graphite::scope(ui, |ui| {
                    ui.label(RichText::new(ctl_text("更换凭据", "Replace credential")).heading().strong());
                    ui.monospace(&local_path);
                    ui.label(RichText::new(format!("{} / {}", ed.provider, ed.masked)).small().monospace());
                    ui.add_space(8.0);
                    ui.label(ctl_text("输入新值；原值不会回显。", "Enter a new credential; the existing value is not shown."));
                    ui.add_sized(
                        [ui.available_width().min(390.0), 26.0],
                        egui::TextEdit::singleline(&mut ed.draft)
                            .password(true)
                            .hint_text(ctl_text("粘贴新凭据", "Paste new credential")),
                    );
                    ui.checkbox(&mut ed.keep_disabled,ctl_text(
                        "默认将新凭据写为配置停用（运行态未知）",
                        "Keep the replacement disabled in configuration (runtime unknown)"));
                    ui.label(RichText::new(ctl_text(
                        "原配置停用标记始终保留到新凭据；网关运行态及生效未确认。",
                        "An existing configured disable is always preserved on the replacement; runtime application is unconfirmed.",
                    )).small().color(crate::theme::graphite::AMBER));
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if ui.add_enabled(!ed.draft.trim().is_empty(), Button::new(i18n::t("保存"))).clicked() {
                            save = true;
                        }
                        if ui.button(i18n::t("取消")).clicked() { cancel = true; }
                    });
                });
            });
        if resp.should_close() { cancel = true; }
        if save && !cancel && !ed.draft.trim().is_empty() {
            match replace_credential(kui, &ed) {
                Ok(clean) => {
                    kui.clear_file_drafts();
                    kui.reload();
                    let msg = if clean {
                        ctl_text("新凭据已写入本地文件，网关生效未确认。", "Replacement written to local files; gateway application unconfirmed.")
                    } else {
                        ctl_text("新凭据已写入并保持停用，旧的停用标记未清理。", "Replacement written and kept disabled; old disabled marker could not be removed.")
                    };
                    kui.note_local(if clean {Ok(msg.into())} else {Err(msg.into())});
                }
                Err(err) => {
                    kui.reload();
                    if kui.has_local_draft() { kui.editing=Some(ed); }
                    kui.note_local(Err(err));
                }
            }
        } else if cancel {
            kui.clear_file_drafts();
        } else if kui.has_local_draft() {
            kui.editing = Some(ed);
        }
    }

    // Static JSON preview/export. It cannot call the raw-key API or read a key file.
    if let Some(mut ex) = kui.exporting.clone() {
        let mut close = false;
        let mut do_copy = false;
        let mut do_save = false;
        let text = ex.raw.as_deref().map(|items|build_metadata_json(items,ex.local_config));
        let resp = Modal::new(Id::new("dlg_export"))
            .frame(KEY_MODAL_FRAME())
            .show(ctx, |ui| crate::theme::graphite::scope(ui, |ui| {
                ui.label(RichText::new(if ex.local_config {
                    ctl_text("导出本机脱敏信息", "Export local redacted metadata")
                } else { ctl_text("导出脱敏信息", "Export redacted metadata") }).heading().strong());
                ui.label(ctl_text("仅供查看；不含密钥，不能用于恢复或导入。",
                    "For inspection only. This contains no credentials and cannot be used to restore or import keys."));
                ui.add_space(8.0);
                if let Some(text) = text.as_deref() {
                    ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                        ui.label(RichText::new(text).monospace().small());
                    });
                }
                if let Some((ok, message)) = &ex.status {
                    let color = if *ok { crate::theme::graphite::GREEN } else { crate::theme::graphite::RED };
                    ui.label(RichText::new(message).small().color(color));
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    do_save = ui.add_enabled(!ex.loading && text.is_some(), Button::new(i18n::t("保存文件"))).clicked();
                    do_copy = ui.add_enabled(!ex.loading && text.is_some(), Button::new(ctl_text("复制脱敏信息", "Copy redacted metadata"))).clicked();
                    close = ui.button(i18n::t("关闭")).clicked();
                });
            }));
        if resp.should_close() { close = true; }
        if let Some(text) = text {
            if do_copy {
                ctx.copy_text(text.clone());
                ex.status = Some((true, i18n::t("已复制到剪贴板").into()));
            }
            if do_save {
                let dir = std::env::current_dir().unwrap_or_default().join("exports");
                let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
                let path = dir.join(format!("key-metadata-{stamp}.json"));
                ex.status = Some(match std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&path, &text)) {
                    Ok(_) => (true, i18n::tf("已保存：{}", &[&path.display()])),
                    Err(e) => (false, i18n::tf("保存失败：{}", &[&e])),
                });
            }
        }
        kui.exporting = if close { None } else { Some(ex) };
    }

    // ── 删除确认（行内「删除」→ 模态） ──
    if let Some(del) = kui.delete_confirm.clone() {
        let mut confirm = false;
        let mut cancel = false;
        let resp = Modal::new(Id::new("dlg_delete"))
            .frame(MODAL_FRAME())
            .show(ctx, |ui| {
                ui.set_width(dialog_width(ctx.viewport_rect().width(), 420.0));
                ui.label(RichText::new(i18n::t("删除密钥")).heading().strong());
                ui.monospace(&local_path);
                ui.add_space(4.0);
                ui.label(
                    RichText::new(ctl_text("从本地 keys.yaml 删除凭据，再清理 config.yaml 停用指纹；网关生效未确认。","Remove credential from local keys.yaml, then clean its disabled marker in config.yaml; gateway application unconfirmed."))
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
                    let identity = format!("{}/{}", del.provider, del.key_id);
                    let choice = danger_confirm_buttons(ui, Id::new("dlg_delete"), i18n::t("确认删除"), &identity);
                    confirm = choice.delete;
                    cancel = choice.cancel;
                });
            });
        if resp.should_close() {
            // Esc/遮罩关闭恒取消，优先于同帧任何删除激活；
            // 并清焦点初始化标记，同对象再开必须重新初始化到「取消」
            cancel = true;
            confirm = false;
            danger_reset_focus(ctx, Id::new("dlg_delete"));
        }
        // 取消总优先（不止 Esc）：同帧取消与删除同时触发也只取消
        if cancel {
            confirm = false;
        }
        if confirm {
            // 直写 keys.yaml（用户裁定 2026-11-03：不再走 /admin 的删除接口）
            let prov = del.provider.clone();
            let kid = del.key_id.clone();
            // 删值 = 删 keys.yaml + 清停用指纹（否则重新加同一把 key 会被静默停用）
            let result = delete_local_key(kui,&prov,&kid);
            match result {
                Ok(clean) => {
                    kui.io_error = None;
                    let msg=if clean {ctl_text("本地凭据已移除，网关生效未确认","Local credential removed; gateway application unconfirmed")}
                        else {ctl_text("本地凭据已移除，停用指纹清理未确认","Local credential removed; disabled-marker cleanup unconfirmed")};
                    kui.clear_file_drafts();
                    kui.reload();
                    kui.note_local(if clean {Ok(msg.into())} else {Err(msg.into())});
                }
                Err(e) => {
                    kui.clear_file_drafts();
                    kui.reload();
                    kui.note_local(Err(e));
                }
            }
        } else if cancel {
            kui.clear_file_drafts();
        }
    }

    // Render only allowlisted metadata already in the masked provider snapshot.
    if let Some(d) = kui.detail.as_ref() {
        let target=d.quota_target.clone().filter(|target|kui.quota_target_current(snap,target));
        let can_open=target.is_some()&&!kui.quota.busy();
        let mut quota=false;
        let mut close = false;
        let mut manage = false;
        let p=crate::theme::graphite::palette(ctx);
        let resp = Modal::new(Id::new("dlg_detail"))
            .frame(Frame::new().fill(p.card).stroke(Stroke::new(1.0,p.border))
                .corner_radius(CornerRadius::same(12)).inner_margin(Margin::same(15)))
            .show(ctx, |ui| crate::theme::graphite::scope(ui, |ui| {
                ui.set_width((ctx.viewport_rect().width()-56.0).clamp(1.0,430.0));
                let p=crate::theme::graphite::palette_for_ui(ui);
                ui.label(RichText::new(i18n::t("密钥详情")).heading().strong().color(p.text));
                ui.add(egui::Label::new(RichText::new(format!("{} / {}", d.provider, d.masked)).small().monospace())
                    .truncate()).on_hover_text(format!("{} / {}", d.provider, d.masked));
                ui.label(RichText::new(ctl_text("打开时的脱敏快照 · 配额范围未知",
                    "Redacted snapshot at opening · quota scope unknown")).small()
                    .color(p.text_muted));
                ui.add_space(4.0);
                ScrollArea::vertical().id_salt("key-detail-snapshot")
                    .max_height((ctx.viewport_rect().height()-170.0).max(96.0))
                    .auto_shrink([false,true]).show(ui,|ui| {
                ui.small(ctl_text("观测用量 / 运行态有效上限（— 未知）","Observed usage / effective runtime limit (— unknown)"));
                egui::Grid::new("detail_grid")
                    .num_columns(2)
                    .spacing([16.0, 6.0])
                    .show(ui, |ui| {
                        let cell = |ui: &mut egui::Ui, label: &str, value: &str| {
                            ui.label(RichText::new(label).small().color(p.text_muted));
                            ui.label(RichText::new(value).monospace().small().color(p.text));
                            ui.end_row();
                        };
                        cell(ui, i18n::t("状态"), &d.status_word);
                        cell(ui, i18n::t("分级"), d.tier.as_deref().unwrap_or("—"));
                        for (label, used, limit) in [("RPM", d.rpm_used,d.rpm_limit),
                            ("TPM",d.tpm_used,d.tpm_limit),("RPD",d.rpd_used,d.rpd_limit),("TPD",d.tpd_used,d.tpd_limit)] {
                            ui.label(RichText::new(label).small().color(p.text_muted));
                            crate::keys_page::quota_axis_values(ui,used,limit);
                            ui.end_row();
                        }
                        cell(ui, ctl_text("在途", "In flight"), &d.in_flight.map(|n| n.to_string()).unwrap_or_else(|| "—".into()));
                        cell(ui, i18n::t("最近错误"), &d.last_error.map(|c| format!("HTTP {c}")).unwrap_or_else(|| "—".into()));
                        cell(ui, ctl_text("最近成功", "Last success"), &crate::widgets::fmt_time(d.last_success_at));
                        cell(ui, i18n::t("下次探测"), &crate::widgets::fmt_time(d.next_probe_at));
                        let cooldown=match d.cooldown_at_open {
                            Some(0)=>ctl_text("待网关确认","Awaiting gateway").into(),
                            Some(n)=>crate::keys_page::fmt_remaining(n),
                            None=>"—".into(),
                        };
                        cell(ui, ctl_text("打开时剩余冷却","Cooldown at opening"), &cooldown);
                    });
                    });
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    quota=ui.add_enabled_ui(can_open,|ui|outline_button(ui,ctl_text("配额策略","Quota policy"))).inner.clicked();
                    manage = outline_button(ui,ctl_text("编辑 / 删除本机凭据","Edit / delete local credentials")).clicked();
                    close = ui.button(i18n::t("关闭")).clicked();
                });
            }));
        if close || resp.should_close() { kui.detail = None; }
        else if manage {
            // No remote row selection is carried into the local editor.
            if let Err(e)=kui.enter_local_editor() { kui.note_local(Err(e)); }
        } else if quota {
            if let Some(target)=target {
                if kui.quota.open(target,ctx){kui.detail=None;}
            }
        }
    }

    // ── 刷新模型（多选启用） ──
    if !kui.local_editor_active() && kui.picker.is_some() {
        dlg_picker(ctx, base, cmd_tx, act_tx, picker_tx, kui);
    }
    let selected=kui.quota.target().cloned().filter(|target|kui.quota_target_current(snap,target));
    kui.quota.synchronize(selected.as_ref());
    kui.quota.show_modal(ctx,cmd_tx);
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
            // 900×560 短窗：宽度随视口收，列表高度预留标题/搜索/底栏，应用/取消不被推出画面
            let viewport = ctx.viewport_rect();
            ui.set_width(dialog_width(viewport.width(), 620.0));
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
                ui.add_space(10.0);
                if outline_button(ui, i18n::t("关闭")).clicked() {
                    close = true;
                }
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
                    ui.set_width(ui.available_width());
                    let list_h = picker_list_height(viewport.height());
                    ScrollArea::vertical().max_height(list_h).show(ui, |ui| {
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
    // Cancel / backdrop / Escape always wins over Apply in the same frame.
    if close {
        kui.picker = None;
        return;
    }
    if let Some(changes) = apply {
        let expected = pk.rows.iter().map(|r| (r.model.clone(), r.enabled)).collect::<Vec<_>>();
        let prov = pk.provider.clone();
        kui.picker = None;
        kui.picker_applying = true;
        let b = base.to_string();
        let ptx = picker_tx.clone();
        let cmd = cmd_tx.clone();
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            if let Err(e) = crate::gateway::verify_picker_catalog(&b, &prov, &expected) {
                let _ = ptx.send(PickerMsg::Applied(Err(e)));
                let _ = cmd.send(crate::gateway::Cmd::Refresh);
                repaint.request_repaint();
                return;
            }
            let mut ok = 0usize;
            let mut unsaved = 0usize;
            let mut unknown = 0usize;
            let mut errs: Vec<String> = Vec::new();
            for (m, desired) in &changes {
                match crate::gateway::set_model_enabled(&b, &prov, m, *desired) {
                    Ok(state) => {
                        ok += 1;
                        match state {
                            crate::gateway::GatePersistence::Saved => {},
                            crate::gateway::GatePersistence::AppliedNotSaved => unsaved += 1,
                            crate::gateway::GatePersistence::Unknown => unknown += 1,
                        }
                    }
                    Err(e) => errs.push(format!("{m}: {e}")),
                }
            }
            let mut msg = if errs.is_empty() {
                i18n::tf("{}：已应用 {} 项模型更改", &[&prov, &ok])
            } else {
                i18n::tf("{}：已应用 {} 项，失败 {} 项：{}", &[&prov, &ok, &errs.len(), &errs.join("；")])
            };
            if unsaved > 0 || unknown > 0 {
                msg.push_str(&i18n::tf("；{} 项未落盘，{} 项落盘状态未知", &[&unsaved, &unknown]));
            }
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
}

fn build_metadata_json(items: &[KeyExportRow],local_config: bool) -> String {
    serde_json::to_string_pretty(&serde_json::json!({
        "kind": "harbor-console-key-metadata",
        "source": if local_config {"local_config_only"}else{"runtime_snapshot"},
        "contains_credentials": false,
        "keys": items,
    })).unwrap_or_default()
}

const KEY_MODAL_FRAME: fn() -> Frame = || {
    Frame::new()
        .fill(crate::theme::graphite::CARD)
        .stroke(Stroke::new(1.0, crate::theme::graphite::BORDER))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::same(15))
};

fn local_mutation_error() -> String {
    ctl_text("本地文件操作未确认，请核对配置。","Local file operation not confirmed; check configuration.").into()
}

/// Raw credential input only; never accept a redacted export as a credential.
fn batch_key_values(input: &str) -> Result<Vec<&str>, String> {
    let invalid = || ctl_text("导入内容无效：每行一把原始密钥，最多 500 把，不能包含脱敏值或 JSON。",
        "Invalid import: one original key per line, at most 500, no redacted values or JSON.").to_string();
    if input.len() > 256 * 1024 { return Err(invalid()); }
    let mut values = Vec::new();
    let mut ids = std::collections::HashSet::new();
    for value in input.lines().map(str::trim).filter(|line| !line.is_empty()) {
        if values.len() >= 500 || value.len() > 8192 || value.chars().any(|c| c.is_control() || c.is_whitespace())
            || value.starts_with("••••") || value.starts_with('{') || value.starts_with('[') {
            return Err(invalid());
        }
        if !ids.insert(key_fingerprint(value)) {
            return Err(ctl_text("导入批次含重复密钥；未保存任何条目。", "Duplicate keys in import; no entries saved.").into());
        }
        values.push(value);
    }
    if values.is_empty() { return Err(invalid()); }
    Ok(values)
}

fn add_local_keys(kui: &mut KeysUi, prov: &str, input: &str) -> Result<usize,String> {
    let values = batch_key_values(input)?;
    let io=kui.prepare_local_draft_write()?;
    if !io.read_enabled().map_err(|_|local_mutation_error())?.contains_key(prov) {
        return Err(i18n::t("渠道尚未出现在本地配置，请核对部署目录").into());
    }
    let keys = io.read_keys().map_err(|_|local_mutation_error())?;
    let existing: std::collections::HashSet<_> = keys.get(prov).into_iter().flatten().map(|k| key_fingerprint(k)).collect();
    if values.iter().any(|v| existing.contains(&key_fingerprint(v))) {
        return Err(ctl_text("与已有密钥重复；整批未保存。", "Existing key duplicated; the whole batch was not saved.").into());
    }
    // Edits accumulate in memory before ensure_provider commits the file
    // once; a closure error cannot publish a partial batch.
    io.ensure_provider(Target::Keys,prov,|e| {
        for value in &values { e.list_add_allow_empty("api_keys",value)?; }
        Ok(())
    }).map_err(|_|local_mutation_error())?;
    Ok(values.len())
}

#[cfg(test)]
fn add_local_key(kui: &mut KeysUi, prov: &str, value: &str) -> Result<(),String> {
    add_local_keys(kui,prov,value).map(|_| ())
}

fn delete_local_key(kui: &mut KeysUi, prov: &str, kid: &str) -> Result<bool,String> {
    let io=kui.prepare_local_draft_write()?;
    let value=io.find_value(prov,kid).map_err(|_|local_mutation_error())?;
    io.mutate(Target::Keys,prov,|e|e.list_remove_keep_empty("api_keys",&value)).map_err(|_|local_mutation_error())?;
    // Never remove a disabled marker while the old credential still exists.
    let remaining=io.read_keys().map_err(|_|local_mutation_error())?;
    if remaining.get(prov).is_none_or(|ks|ks.iter().any(|k|key_fingerprint(k)==kid)) {
        return Err(local_mutation_error());
    }
    Ok(io.mutate(Target::Config,prov,|e|e.list_remove_keep_empty("disabled_keys",kid)).is_ok()
        && io.read_disabled_keys().is_ok_and(|m|m.get(prov).is_some_and(|ids|!ids.iter().any(|id|id==kid))))
}

fn replace_credential(kui: &mut KeysUi, ed: &EditKey) -> Result<bool, String> {
    let io = kui.prepare_local_draft_write()?;
    let new = ed.draft.trim();
    let prov = &ed.provider;
    let kid = &ed.key_id;
    let failed = || ctl_text("无法确认替换，原凭据不回显。请核对本地配置。",
        "Replacement not confirmed. Check local configuration; the existing credential is never displayed.").to_string();
    if new.is_empty() {
        return Err(ctl_text("新凭据不能为空", "A new credential is required.").into());
    }
    // Resolve the selected fingerprint only at the explicit file mutation boundary.
    let old = io.find_value(prov, kid).map_err(|_| failed())?;
    if new == old.as_str() { return Err(ctl_text("新凭据不能与原值相同", "The replacement must differ from the old credential.").into()); }
    let existing = io.read_keys().map_err(|_| failed())?;
    let new_id = key_fingerprint(new);
    if existing.get(prov).is_some_and(|keys| keys.iter().any(|value| key_fingerprint(value)==new_id)) {
        return Err(i18n::t("该渠道已配置这把密钥").into());
    }
    let disabled = io.read_disabled_keys().map_err(|_| failed())?;
    let configured = disabled.get(prov);
    let old_locked = configured.is_some_and(|ids| ids.contains(kid));
    let stage_new = (old_locked || ed.keep_disabled)
        && !configured.is_some_and(|ids| ids.contains(&new_id));
    if stage_new {
        // Do not briefly admit a replacement to an already disabled Key.
        io.mutate(Target::Config, prov, |e| e.list_add_allow_empty("disabled_keys", &new_id))
            .map_err(|_| failed())?;
        if !io.read_disabled_keys().is_ok_and(|m|m.get(prov).is_some_and(|ids|ids.contains(&new_id))) {
            return Err(failed());
        }
    }
    if io.mutate(Target::Keys, prov, |e| {
        if e.list_contains("api_keys", new) {
            return Err(i18n::t("该渠道已配置这把密钥").into());
        }
        e.list_replace("api_keys", &old, new)
    }).is_err() {
        // Only undo a marker we added, when the replacement is proven absent.
        if stage_new && io.read_keys().is_ok_and(|ks| {
            !ks.get(prov).is_some_and(|items| items.iter().any(|value| value.as_str() == new))
        }) {
            let _ = io.mutate(Target::Config, prov, |e| e.list_remove_keep_empty("disabled_keys", &new_id));
        }
        return Err(failed());
    }
    let replaced=io.read_keys().map_err(|_| failed())?;
    if !replaced.get(prov).is_some_and(|ks|ks.iter().any(|k|k.as_str()==new)
        && !ks.iter().any(|k|key_fingerprint(k)==*kid)) {
        // Unverified replacement: retain both markers; never re-admit old.
        return Err(failed());
    }
    let clean = !old_locked || (io.mutate(Target::Config, prov, |e| {
        e.list_remove_keep_empty("disabled_keys", kid)
    }).is_ok() && io.read_disabled_keys().is_ok_and(|m|m.get(prov).is_some_and(|ids|!ids.contains(kid))));
    Ok(clean)
}

#[cfg(test)]
mod key_metadata_export_tests {
    use super::*;

    #[test]
    fn metadata_export_omits_cleartext_and_untrusted_status() {
        let secret = "fixture-placeholder-not-masked";
        let provider = ProviderView { name: "local-fixture".into(), ..Default::default() };
        let row = KeyExportRow::from_snapshot(&provider, &KeyView {
            masked: secret.into(), key_id: secret.into(), status: secret.into(),
            rpd_limit: Some(500), display_percent: Some(90.0), ..Default::default()
        });
        let export = build_metadata_json(&[row],false);
        let value: serde_json::Value = serde_json::from_str(&export).unwrap();
        assert!(!export.contains(secret));
        assert_eq!(value["contains_credentials"], false);
        assert_eq!(value["keys"][0]["key_masked"], "••••");
        assert_eq!(value["keys"][0]["status"], "unknown");
        assert!(value["keys"][0].get("key").is_none());
        assert!(value["keys"][0].get("rpd_limit").is_none());
        assert_eq!(value["source"],"runtime_snapshot");
        let local=KeyExportRow::from_local("local-fixture",&KeyView {masked:secret.into(),last_error_status:Some(429),..Default::default()},Some(true));
        let output=build_metadata_json(&[local],true);
        let value:serde_json::Value=serde_json::from_str(&output).unwrap();
        assert!(!output.contains(secret));
        assert_eq!(value["source"],"local_config_only");
        assert_eq!(value["contains_credentials"],false);
        assert_eq!(value["keys"][0]["status"],"local_config_disabled");
        assert!(value["keys"][0]["last_http_error"].is_null());
        let local=KeyExportRow::from_local("keys-only",&KeyView::default(),None);
        assert_eq!(serde_json::to_value(local).unwrap()["status"],"local_config_unknown");
    }
}

// Provider form uses the same local revision-bound AddProvider draft as before.
// Limits are logical points, not monitor pixels; the footer never belongs to
// the inner scroller. Ordinary validation errors keep the full existing draft.
fn provider_modal_limits(viewport:egui::Rect)->(f32,f32) {
    ((viewport.width()-56.0).max(1.0).min(660.0),
     (viewport.height()-220.0).max(64.0).min(500.0))
}
fn provider_form_label(ui:&mut egui::Ui,text:&str) {
    let p=crate::theme::graphite::palette_for_ui(ui);
    ui.label(RichText::new(text).small().color(p.text_muted));
}
fn provider_text_field(ui:&mut egui::Ui,label:&str,value:&mut String,hint:&str,password:bool,height:f32) {
    provider_form_label(ui,label);
    ui.add_sized([ui.available_width().max(1.0),height],
        egui::TextEdit::singleline(value).hint_text(hint).password(password)
            .font(egui::TextStyle::Monospace));
}

fn provider_modal(ctx:&egui::Context,local_path:&str,add:&mut AddProvider,
    do_add:&mut bool,cancel:&mut bool)->egui::containers::modal::ModalResponse<()> {
    let viewport=ctx.viewport_rect();
    let (width,body_height)=provider_modal_limits(viewport);
    let compact=viewport.height()<700.0;
    let field_height=if compact {25.0} else {29.0};
    let gap=if compact {3.0} else {8.0};
    let p=crate::theme::graphite::palette(ctx);
    Modal::new(Id::new("dlg_add_channel"))
        .frame(Frame::new().fill(p.card).stroke(Stroke::new(1.0,p.border))
            .corner_radius(CornerRadius::same(12)).inner_margin(Margin::same(if compact {12} else {18})))
        .show(ctx,|ui|crate::theme::graphite::scope(ui,|ui| {
            ui.set_width(width);
            if compact { ui.spacing_mut().item_spacing.y=3.0; }
            let p=crate::theme::graphite::palette_for_ui(ui);
            ui.label(RichText::new(i18n::t("添加渠道")).size(if compact {18.0} else {20.0}).strong().color(p.text));
            ui.add(egui::Label::new(RichText::new(local_path).monospace().small().color(p.text_muted))
                .truncate()).on_hover_text(local_path);
            ui.add(egui::Label::new(RichText::new(
                ctl_text("仅保存本地 config.yaml / keys.yaml；不会发起请求，网关生效未确认。",
                    "Save local config.yaml / keys.yaml only; no requests sent, gateway application unconfirmed."))
                .small().color(p.text_muted)).wrap());
            ui.separator();
            let scroll_needed=ui.scope(|ui| {
                let mut scroll=crate::theme::readable_solid_scroll();
                scroll.bar_width=10.0;
                ui.style_mut().spacing.scroll=scroll;
                let body=ScrollArea::vertical().id_salt("dlg_add_channel_form")
                    .max_height(body_height).min_scrolled_height(0.0).auto_shrink([false,true])
                    .scroll_bar_visibility(egui::containers::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
                    .show(ui,|ui| {
                        ui.set_width(ui.available_width());
                        let name=|ui:&mut egui::Ui,value:&mut String|
                            provider_text_field(ui,i18n::t("渠道名"),value,
                                i18n::t("例如 my_provider（字母 / 数字 / 下划线 / 连字符）"),false,field_height);
                        let kind=|ui:&mut egui::Ui,value:&mut usize| {
                            provider_form_label(ui,i18n::t("类型"));
                            egui::ComboBox::from_id_salt("dlg_add_channel_kind")
                                .width(ui.available_width())
                                .selected_text(provider_kinds().get(*value).map(|(_,label)|*label)
                                    .unwrap_or(ctl_text("选择类型","Select type")))
                                .show_ui(ui,|ui| {
                                    for (i,(_,shown)) in provider_kinds().iter().enumerate() {
                                        ui.selectable_value(value,i,*shown);
                                    }
                                });
                        };
                        if ui.available_width()>=520.0 {
                            ui.columns(2,|cols|{
                                name(&mut cols[0],&mut add.name);
                                kind(&mut cols[1],&mut add.kind);
                            });
                        } else {
                            name(ui,&mut add.name); ui.add_space(gap); kind(ui,&mut add.kind);
                        }
                        ui.add_space(gap);
                        // Endpoint is the most error-prone long value: never
                        // put it in a narrow label/value grid.
                        let native_anthropic=provider_kinds().get(add.kind).is_some_and(|(kind,_)|*kind=="anthropic");
                        // A placeholder is guidance only, never an automatic
                        // endpoint selection or permission to use a provider.
                        let example=if native_anthropic {"https://api.anthropic.com/v1"} else {"https://api.example.com/v1"};
                        provider_text_field(ui,"Base URL",&mut add.base_url,example,false,field_height);
                        ui.add_space(gap);
                        let health=|ui:&mut egui::Ui,value:&mut String|
                            provider_text_field(ui,i18n::t("健康检查模型"),value,
                                i18n::t("可留空，留空则用渠道第一把模型探测"),false,field_height);
                        let timeout=|ui:&mut egui::Ui,value:&mut u32| {
                            provider_form_label(ui,i18n::t("超时（秒）"));
                            ui.add(egui::DragValue::new(value).range(5..=600));
                        };
                        if ui.available_width()>=520.0 {
                            ui.columns(2,|cols|{
                                health(&mut cols[0],&mut add.health_model);
                                timeout(&mut cols[1],&mut add.timeout_secs);
                            });
                        } else {
                            health(ui,&mut add.health_model); ui.add_space(gap); timeout(ui,&mut add.timeout_secs);
                        }
                        ui.add_space(gap);
                        let auth=|ui:&mut egui::Ui,value:&mut usize| {
                            provider_form_label(ui,i18n::t("认证方式"));
                            if native_anthropic {
                                // Pinned Core AnthropicProvider::auth sends the
                                // credential as a raw header (default x-api-key).
                                // A Bearer option here would misstate its behavior.
                                // Preserve the generic auth draft when switching back.
                                ui.label("x-api-key").on_hover_text(ctl_text(
                                    "原生 Anthropic Messages 协议使用 x-api-key。",
                                    "Native Anthropic Messages uses x-api-key."));
                            } else {
                                ui.horizontal_wrapped(|ui| {
                                    if ui.selectable_label(*value==0,"Authorization: Bearer").clicked(){*value=0;}
                                    if ui.selectable_label(*value==1,"x-api-key").clicked(){*value=1;}
                                });
                            }
                        };
                        let tier=|ui:&mut egui::Ui,paid:&mut Option<bool>| {
                            let hint=ctl_text("仅设置本地分级，不验证实际费用或授予付费权限。",
                                "Local tier label only; does not verify charges or grant paid access.");
                            let p=crate::theme::graphite::palette_for_ui(ui);
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new(ctl_text("计费分级（配置）","Billing tier (config)"))
                                    .small().color(p.text_muted)).on_hover_text(hint);
                                if paid.is_none() {
                                    ui.label(RichText::new(ctl_text("请选择","Select one")).small().color(p.amber));
                                }
                            });
                            ui.horizontal_wrapped(|ui| {
                                if ui.selectable_label(*paid==Some(false),i18n::t("免费")).on_hover_text(hint).clicked(){*paid=Some(false);}
                                if ui.selectable_label(*paid==Some(true),i18n::t("付费")).on_hover_text(hint).clicked(){*paid=Some(true);}
                            });
                        };
                        if compact && ui.available_width()>=520.0 {
                            ui.columns(2,|cols| {
                                auth(&mut cols[0],&mut add.auth);
                                tier(&mut cols[1],&mut add.paid);
                            });
                        } else {
                            auth(ui,&mut add.auth); ui.add_space(gap); tier(ui,&mut add.paid);
                        }
                        ui.add_space(gap);
                        ui.horizontal_wrapped(|ui| {
                            provider_form_label(ui,i18n::t("启用"));
                            let mut on=add.enabled;
                            ui.add_enabled_ui(add.paid.is_some(),|ui|switch(ui,&mut on)); add.enabled=on;
                            ui.label(RichText::new(if on{i18n::t("启用")}else{i18n::t("停用")})
                                .small().color(if on{p.green}else{p.text_muted}));
                        });
                        ui.add_space(gap);
                        provider_text_field(ui,i18n::t("第一把 API Key"),&mut add.key,
                            i18n::t("可留空，之后在密钥页添加"),true,field_height);
                    });
                body.content_size.y > body.inner_rect.height()+1.0
            }).inner;
            if scroll_needed {
                ui.label(RichText::new(ctl_text("↓ 滚动查看完整表单 / API Key", "↓ Scroll for all fields / API Key"))
                    .small().color(p.text_muted));
            }
            // Errors and real actions stay visible even when the form must scroll.
            if let Some(err)=&add.error {
                ui.add(egui::Label::new(RichText::new(err).small().color(p.red)).truncate()).on_hover_text(err);
            }
            ui.separator();
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center),|ui| {
                if ui.add_enabled(add.paid.is_some(),Button::new(RichText::new(ctl_text("保存到本地","Save locally"))
                    .size(13.0).color(p.on_accent)).fill(p.primary).corner_radius(CornerRadius::same(6)))
                    .on_disabled_hover_text(ctl_text("先明确选择计费分级","Choose a billing tier first")).clicked(){*do_add=true;}
                if ui.add(Button::new(RichText::new(i18n::t("取消")).size(13.0).color(p.text))
                    .fill(p.card).stroke(Stroke::new(1.0,p.border)).corner_radius(CornerRadius::same(6)))
                    .clicked(){*cancel=true;}
            });
        }))
}

// ── 添加渠道：落盘 ──

/// 把「添加渠道」弹窗的输入落盘：`config.yaml` 建块 + 可选 `keys.yaml` 追加 key。
///
/// 失败语义：`keys.yaml` 写失败时回滚刚建的 `config.yaml` 块，避免留下半截渠道。
// Core ProviderType (Test10 e87fd379): canonical serialized protocol names.
const EDIT_PROVIDER_KINDS: [&str;8]=["openai_compatible","github_models","nvidia","gemini","huggingface","ollama","cloudflare","anthropic"];

#[derive(Clone)]
pub struct ProviderEdit {
    provider:String,
    target:Target,
    kind:Option<String>,
    base_url:String,
    acknowledged:bool,
    error:Option<String>,
}

impl ProviderEdit {
    pub fn new(provider:String,target:Target)->Self {
        Self {provider,target,kind:None,base_url:String::new(),acknowledged:false,error:None}
    }
}

fn valid_provider_endpoint(value:&str)->bool {
    if value.chars().any(|c| c.is_whitespace() || c.is_control()) || value.contains('\\') || value.contains('@') { return false; }
    let Some(authority)=value.strip_prefix("http://").or_else(||value.strip_prefix("https://")) else { return false; };
    if authority.is_empty() || authority.starts_with('/') { return false; }
    url::Url::parse(value).is_ok_and(|u|
        u.host().is_some() && u.username().is_empty() && u.password().is_none() && u.query().is_none() && u.fragment().is_none())
}

fn save_provider_edit(kui:&mut KeysUi,edit:&ProviderEdit)->Result<(),String> {
    if !edit.acknowledged { return Err(local_mutation_error()); }
    let base=edit.base_url.trim();
    if !base.is_empty() && !valid_provider_endpoint(base) {
        return Err(ctl_text("请输入无用户凭据、查询参数或片段的 HTTP(S) 地址。","Enter an HTTP(S) URL without user credentials, query parameters or fragments.").into());
    }
    let mut fields=Vec::new();
    if let Some(kind)=edit.kind.as_deref() {
        if edit.target!=Target::Config || !EDIT_PROVIDER_KINDS.contains(&kind) { return Err(local_mutation_error()); }
        fields.push(("type",kind));
    }
    if !base.is_empty() { fields.push(("base_url",base)); }
    if fields.is_empty() { return Err(local_mutation_error()); }
    let io=kui.prepare_local_draft_write()?;
    // Config identity must exist even when editing the separate connection file.
    if !io.read_enabled().map_err(|_|local_mutation_error())?.contains_key(&edit.provider) { return Err(local_mutation_error()); }
    io.edit_provider_fields(edit.target,&edit.provider,&fields).map_err(|_|local_mutation_error())
}

fn add_channel(kui: &mut KeysUi, add: &AddProvider) -> Result<(), String> {
    let io=kui.prepare_local_draft_write()?;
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
    // ensure_provider writes a plain YAML key. ASCII alone does not prove
    // a string identity (true, null, numbers, etc. are legal YAML scalars).
    // Verify the exact emitted header before touching either file.
    let sample=format!("providers:\n  {name}:\n    enabled: true\n");
    let plain_name=serde_yaml::from_str::<serde_yaml::Value>(&sample).ok()
        .is_some_and(|v|v.get("providers").and_then(|p|p.as_mapping())
            .is_some_and(|m|m.len()==1 && m.iter().next().and_then(|(k,_)|k.as_str())==Some(name)));
    if !plain_name {
        return Err(ctl_text("渠道名无法作为普通 YAML 字符串安全写入，请使用含字母的非保留名称。",
                            "Provider name is not a safe plain YAML string; use a non-reserved name containing letters.").into());
    }
    if io.read_enabled().map_err(|_|local_mutation_error())?.contains_key(name) {
        return Err(i18n::tf("渠道 `{}` 已存在于 config.yaml 的 providers", &[&name]));
    }
    if io.read_keys().map_err(|_|local_mutation_error())?.contains_key(name) {
        return Err(i18n::tf("渠道 `{}` 已存在于 keys.yaml 的 providers", &[&name]));
    }
    let base = add.base_url.trim();
    if base.is_empty() {
        return Err(i18n::t("Base URL 不能为空").into());
    }
    // Same endpoint admission as the existing provider edit action. Do not
    // save invalid authorities, credential-bearing URLs or query secrets into
    // either YAML file, and do not repeat user input in the error message.
    if !valid_provider_endpoint(base) {
        return Err(ctl_text("请输入无用户凭据、查询参数或片段的 HTTP(S) 地址。","Enter an HTTP(S) URL without user credentials, query parameters or fragments.").into());
    }

    let kind = provider_kinds().get(add.kind).map(|(kind,_)|*kind)
        .ok_or_else(local_mutation_error)?;
    let tier = match add.paid {
        Some(true)=>"paid", Some(false)=>"free",
        None=>return Err(ctl_text("请先明确选择计费分级","Choose a billing tier first").into()),
    };
    let health = add.health_model.trim();
    let timeout = add.timeout_secs.max(1).to_string();
    let base = yaml_scalar(base);

    // 1) config.yaml：建渠道块（只写非默认字段，其余交给网关默认值）
    io.ensure_provider(Target::Config, name, |e| {
        e.set_scalar("type", kind)?;
        e.set_scalar("enabled", if add.enabled { "true" } else { "false" })?;
        e.set_scalar("base_url", &base)?;
        e.set_scalar("key_tier", tier)?;
        e.set_scalar("timeout_seconds", &timeout)?;
        if !health.is_empty() {
            e.set_scalar("health_check_model", &yaml_scalar(health))?;
        }
        // Core native Anthropic authentication is x-api-key, never the
        // OpenAI Bearer convention. Its fixed UI shadow must match saving.
        if kind=="anthropic" || add.auth == 1 {
            e.set_scalar("auth_header", "x-api-key")?;
        }
        Ok(())
    }).map_err(|_|local_mutation_error())?;

    // 2) keys.yaml：渠道块 + 可选第一把 key
    let key = add.key.trim().to_string();
    if io.ensure_provider(Target::Keys, name, |e| {
        e.set_scalar("base_url", &base)?;
        if !key.is_empty() {
            e.list_add_allow_empty("api_keys", &key)?;
        }
        Ok(())
    }).is_err() {
        return match io.remove_provider(Target::Config, name) {
            Ok(()) => Err(ctl_text("本地 keys.yaml 写入失败，已回滚渠道配置","Local keys.yaml write failed; provider configuration rolled back").into()),
            Err(_) => Err(ctl_text("本地 keys.yaml 写入失败，渠道配置回滚未确认","Local keys.yaml write failed; provider configuration rollback unconfirmed").into()),
        };
    }

    Ok(())
}

#[cfg(test)]
mod local_file_revision_tests {
    use super::*;
    struct Fixture(std::path::PathBuf);
    impl Fixture {
        fn new() -> Self {
            static NEXT: std::sync::atomic::AtomicU64=std::sync::atomic::AtomicU64::new(1);
            let id=NEXT.fetch_add(1,std::sync::atomic::Ordering::Relaxed);
            let dir=std::env::temp_dir().join(format!("harbor-local-draft-{}-{id}-{}",std::process::id(),chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)));
            std::fs::create_dir(&dir).unwrap();
            std::fs::write(dir.join("config.yaml"),"providers:\n  p:\n    enabled: true\n    base_url: https://a.invalid/v1\n").unwrap();
            std::fs::write(dir.join("keys.yaml"),"providers:\n  p:\n    api_keys:\n      - SYNTHETIC_OLD0\n").unwrap();
            Self(dir)
        }
    }
    impl Drop for Fixture { fn drop(&mut self) { let _=std::fs::remove_dir_all(&self.0); } }

    #[test]
    fn provider_edit_keeps_identity_other_fields_and_connection_file_separate() {
        let fixture=Fixture::new();
        let config=fixture.0.join("config.yaml");
        let keys=fixture.0.join("keys.yaml");
        let original_config="providers:\n  p:\n    enabled: false\n    type: openai_compatible\n    base_url: https://old.invalid/v1\n    timeout_seconds: 31\n";
        let original_keys="providers:\n  p:\n    base_url: https://override.invalid/v1\n    api_keys:\n      - SYNTHETIC_OLD0\n";
        std::fs::write(&config,original_config).unwrap();
        std::fs::write(&keys,original_keys).unwrap();
        let mut state=KeysUi::default();
        state.io=crate::config_io::ConfigIo::new(&fixture.0);
        assert!(state.open_test_local_draft());
        let mut edit=ProviderEdit::new("p".into(),Target::Config);
        edit.kind=Some("anthropic".into()); edit.base_url="https://new.invalid/v1".into();
        assert!(save_provider_edit(&mut state,&edit).is_err()); // confirmation required
        assert_eq!(std::fs::read_to_string(&config).unwrap(),original_config);
        edit.acknowledged=true;
        assert!(save_provider_edit(&mut state,&edit).is_ok());
        let changed=original_config.replace("openai_compatible","anthropic").replace("old.invalid","new.invalid");
        assert_eq!(std::fs::read_to_string(&config).unwrap(),changed);
        assert_eq!(std::fs::read_to_string(&keys).unwrap(),original_keys);
        assert!(state.open_test_local_draft());
        let mut connection=ProviderEdit::new("p".into(),Target::Keys);
        connection.acknowledged=true; connection.base_url="https://new-override.invalid/v1".into();
        assert!(save_provider_edit(&mut state,&connection).is_ok());
        assert_eq!(std::fs::read_to_string(&config).unwrap(),changed);
        assert_eq!(std::fs::read_to_string(&keys).unwrap(),original_keys.replace("override.invalid","new-override.invalid"));
        // Same identity, stale revision after a separate connection write.
        assert!(save_provider_edit(&mut state,&connection).is_err());
        for bad in ["https://user:secret@example.invalid","https://example.invalid/?key=secret","https://example.invalid/#frag","https://","https:///example.invalid","file:///tmp/a"] {
            assert!(!valid_provider_endpoint(bad),"{bad}");
        }
    }

    #[test]
    fn inline_disabled_key_delete_fails_closed_without_writes() {
        let fixture=Fixture::new();
        let id=key_fingerprint("SYNTHETIC_OLD0");
        let config=format!("providers:\n  p:\n    enabled: true\n    disabled_keys:\n      - {id}\n");
        let keys="providers:\n  p:\n    api_keys: [SYNTHETIC_OLD0]\n";
        std::fs::write(fixture.0.join("config.yaml"),&config).unwrap();
        std::fs::write(fixture.0.join("keys.yaml"),keys).unwrap();
        let mut state=KeysUi::default();
        state.io=crate::config_io::ConfigIo::new(fixture.0.clone());
        // Test the actual save boundary even if a caller possessed a draft.
        assert!(state.open_test_local_draft());
        assert!(state.io_error.is_some());
        assert!(delete_local_key(&mut state,"p",&id).is_err());
        assert_eq!(std::fs::read(fixture.0.join("config.yaml")).unwrap(),config.as_bytes());
        assert_eq!(std::fs::read(fixture.0.join("keys.yaml")).unwrap(),keys.as_bytes());
        assert_eq!(std::fs::read_dir(&fixture.0).unwrap().count(),2);
    }

    #[test]
    fn batch_import_writes_one_local_transaction_and_rejects_duplicates_or_stale_revision() {
        let fixture=Fixture::new();
        let config=std::fs::read(fixture.0.join("config.yaml")).unwrap();
        let before=std::fs::read(fixture.0.join("keys.yaml")).unwrap();
        let mut state=KeysUi::default();
        state.io=crate::config_io::ConfigIo::new(fixture.0.clone());
        assert!(state.open_test_local_draft());
        for invalid in ["SYNTHETIC_A\nSYNTHETIC_A", "SYNTHETIC_A\nSYNTHETIC_OLD0", "••••OLD0", "{\"contains_credentials\":false}", "SYNTHETIC_A\nBAD KEY"] {
            assert!(add_local_keys(&mut state,"p",invalid).is_err());
            assert_eq!(std::fs::read(fixture.0.join("keys.yaml")).unwrap(),before);
            assert_eq!(std::fs::read_dir(&fixture.0).unwrap().count(),2);
        }
        assert_eq!(add_local_keys(&mut state,"p"," SYNTHETIC_A \r\n\nSYNTHETIC_B "),Ok(2));
        assert_eq!(state.io.read_keys().unwrap()["p"],["SYNTHETIC_OLD0","SYNTHETIC_A","SYNTHETIC_B"]);
        assert_eq!(std::fs::read(fixture.0.join("config.yaml")).unwrap(),config);
        assert_eq!(std::fs::read_dir(&fixture.0).unwrap().count(),3,"one keys backup");
        assert!(state.open_test_local_draft());
        let changed=b"providers:\n  p:\n    api_keys:\n      - SYNTHETIC_OTHER\n";
        std::fs::write(fixture.0.join("keys.yaml"),changed).unwrap();
        assert!(add_local_keys(&mut state,"p","SYNTHETIC_C\nSYNTHETIC_D").is_err());
        assert_eq!(std::fs::read(fixture.0.join("keys.yaml")).unwrap().as_slice(),changed.as_slice());
    }

    #[test]
    fn final_block_key_remove_keeps_typed_empty_lists_then_adds() {
        let fixture=Fixture::new();
        let id=key_fingerprint("SYNTHETIC_OLD0");
        std::fs::write(fixture.0.join("config.yaml"),format!("providers:\n  p:\n    disabled_keys:\n      - {id}\n  q:\n    enabled: false\n")).unwrap();
        let mut state=KeysUi::default();
        state.io=crate::config_io::ConfigIo::new(fixture.0.clone());
        assert!(state.open_test_local_draft());
        assert_eq!(delete_local_key(&mut state,"p",&id),Ok(true));
        assert!(state.io.read_keys().unwrap()["p"].is_empty());
        assert!(state.io.read_disabled_keys().unwrap()["p"].is_empty());
        assert!(!state.io.read_enabled().unwrap()["q"]);
        assert!(std::fs::read_to_string(fixture.0.join("keys.yaml")).unwrap().contains("api_keys: []"));
        assert!(state.open_test_local_draft());
        assert!(state.io_error.is_none());
        assert!(add_local_key(&mut state,"p","SYNTHETIC_NEW0").is_ok());
        assert_eq!(state.io.read_keys().unwrap()["p"],["SYNTHETIC_NEW0"]);
    }

    #[test]
    fn add_channel_rejects_nonstring_plain_yaml_names_before_writes() {
        for name in ["true","false","null","123","0x123"] {
            let fixture=Fixture::new();
            let config=std::fs::read(fixture.0.join("config.yaml")).unwrap();
            let keys=std::fs::read(fixture.0.join("keys.yaml")).unwrap();
            let mut state=KeysUi::default();
            state.io=crate::config_io::ConfigIo::new(fixture.0.clone());
            assert!(state.open_test_local_draft());
            let mut add=AddProvider::new();
            add.name=name.into();
            add.base_url="https://new.invalid/v1".into();
            add.key="SYNTHETIC_NEW0".into();
            add.paid=Some(false);
            assert!(add_channel(&mut state,&add).is_err(),"{name}");
            assert_eq!(std::fs::read(fixture.0.join("config.yaml")).unwrap(),config);
            assert_eq!(std::fs::read(fixture.0.join("keys.yaml")).unwrap(),keys);
            assert_eq!(std::fs::read_dir(&fixture.0).unwrap().count(),2);
        }
    }

    #[test]
    fn add_channel_rejects_invalid_or_credential_bearing_endpoint_without_any_write() {
        for bad in [
            "https://", "https:///example.invalid/v1", "http://:80/v1",
            "https://user:SYNTHETIC_URL_SECRET@example.invalid/v1",
            "https://example.invalid/v1?key=SYNTHETIC_URL_SECRET",
            "https://example.invalid/v1#fragment",
            "https://example.invalid/with space", "https://example.invalid\\authority",
            "https://example.invalid/\npath", "file:///tmp/fixture",
        ] {
            let fixture=Fixture::new();
            let config=std::fs::read(fixture.0.join("config.yaml")).unwrap();
            let keys=std::fs::read(fixture.0.join("keys.yaml")).unwrap();
            let mut state=KeysUi::default();
            state.io=crate::config_io::ConfigIo::new(fixture.0.clone());
            assert!(state.open_test_local_draft());
            let mut add=AddProvider::new();
            add.name="new-provider".into();
            add.base_url=bad.into();
            add.key="SYNTHETIC_NEW0".into(); add.paid=Some(false);
            let err=add_channel(&mut state,&add).expect_err("invalid endpoint must be rejected");
            assert!(!err.contains("SYNTHETIC_URL_SECRET")&&!err.contains("SYNTHETIC_NEW0"));
            assert_eq!(std::fs::read(fixture.0.join("config.yaml")).unwrap(),config);
            assert_eq!(std::fs::read(fixture.0.join("keys.yaml")).unwrap(),keys);
            assert_eq!(std::fs::read_dir(&fixture.0).unwrap().count(),2,"no temp or backup");
            // Checked type identity must not panic or bypass the same writer.
            add.base_url="https://example.invalid/v1".into(); add.kind=usize::MAX;
            assert!(add_channel(&mut state,&add).is_err());
            assert_eq!(std::fs::read(fixture.0.join("config.yaml")).unwrap(),config);
            assert_eq!(std::fs::read(fixture.0.join("keys.yaml")).unwrap(),keys);
            assert_eq!(std::fs::read_dir(&fixture.0).unwrap().count(),2);
        }
    }

    #[test]
    fn add_native_anthropic_persists_exact_supported_protocol_and_auth_without_enabling() {
        let fixture=Fixture::new();
        let mut state=KeysUi::default();
        state.io=crate::config_io::ConfigIo::new(fixture.0.clone());
        assert!(state.open_test_local_draft());
        let mut add=AddProvider::radar_draft("anthropic-fixture","anthropic");
        assert_eq!(provider_kinds()[add.kind].0,"anthropic");
        assert!(add.base_url.is_empty()&&add.key.is_empty()&&add.paid.is_none()&&!add.enabled);
        add.base_url="https://fixture.invalid/v1".into();
        add.key="SYNTHETIC_ANTHROPIC".into();
        // Generic auth selection is not silently changed by a native adapter.
        assert_eq!(add.auth,0);
        add.paid=Some(false);
        assert!(add_channel(&mut state,&add).is_ok());
        let configuration=serde_yaml::from_str::<serde_yaml::Value>(
            &std::fs::read_to_string(fixture.0.join("config.yaml")).unwrap()).unwrap();
        let links=serde_yaml::from_str::<serde_yaml::Value>(
            &std::fs::read_to_string(fixture.0.join("keys.yaml")).unwrap()).unwrap();
        let provider=&configuration["providers"]["anthropic-fixture"];
        assert_eq!(provider["type"].as_str(),Some("anthropic"));
        assert_eq!(provider["auth_header"].as_str(),Some("x-api-key"));
        assert_eq!(provider["enabled"].as_bool(),Some(false));
        assert_eq!(provider["key_tier"].as_str(),Some("free"));
        assert_eq!(provider["base_url"].as_str(),Some("https://fixture.invalid/v1"));
        let link=&links["providers"]["anthropic-fixture"];
        assert_eq!(link["base_url"].as_str(),Some("https://fixture.invalid/v1"));
        assert_eq!(link["api_keys"][0].as_str(),Some("SYNTHETIC_ANTHROPIC"));
        for field in ["type","auth_header","key_tier","enabled"] {
            assert!(link.get(field).is_none(),"only connection fields in keys.yaml");
        }
        assert_eq!(state.io.read_keys().unwrap()["p"],["SYNTHETIC_OLD0"]);
        assert!(!state.io.read_enabled().unwrap()["anthropic-fixture"]);
        assert!(state.open_test_local_draft()&&state.io_error.is_none());

        // The legacy generic Add Provider must retain its previous auth behavior.
        let mut generic=AddProvider::new();
        generic.name="generic-fixture".into();
        generic.base_url="https://generic.invalid/v1".into();
        generic.paid=Some(false);
        assert!(add_channel(&mut state,&generic).is_ok());
        let configuration=serde_yaml::from_str::<serde_yaml::Value>(
            &std::fs::read_to_string(fixture.0.join("config.yaml")).unwrap()).unwrap();
        assert!(configuration["providers"]["generic-fixture"].get("auth_header").is_none());
        assert_eq!(configuration["providers"]["anthropic-fixture"]["auth_header"].as_str(),Some("x-api-key"));
    }

    #[test]
    fn add_anthropic_form_displays_native_auth_without_mutating_generic_selection() {
        use crate::dashboard_page::compact_layout_test_support as layout;
        use egui::{Pos2,Rect,Vec2};
        let ctx=egui::Context::default();
        crate::theme::apply_light(&ctx);
        crate::theme::set_graphite(&ctx,true);
        let mut add=AddProvider::radar_draft("anthropic-fixture","anthropic");
        let draw=|add:&mut AddProvider| {
            let mut save=false;let mut cancel=false;
            ctx.run_ui(egui::RawInput{
                screen_rect:Some(Rect::from_min_size(Pos2::ZERO,Vec2::new(1600.0,1000.0))),
                ..Default::default()
            },|_ui|{let _=provider_modal(&ctx,"fixture-only",&mut *add,&mut save,&mut cancel);})
        };
        fn paints(shape:&egui::Shape,label:&str)->bool {
            match shape {
                egui::Shape::Text(t)=>t.galley.text()==label,
                egui::Shape::Vec(v)=>v.iter().any(|shape|paints(shape,label)),
                _=>false,
            }
        }
        draw(&mut add);draw(&mut add);
        let native=draw(&mut add);
        layout::text(&native.shapes,"Anthropic");
        layout::text(&native.shapes,"x-api-key");
        assert!(!native.shapes.iter().any(|s|paints(&s.shape,"Authorization: Bearer")));
        assert_eq!(add.auth,0);
        assert!(add.base_url.is_empty()&&add.paid.is_none()&&!add.enabled);
        add.kind=0; // switch back to the pre-existing generic adapter
        draw(&mut add);draw(&mut add);
        let generic=draw(&mut add);
        layout::text(&generic.shapes,"Authorization: Bearer");
        layout::text(&generic.shapes,"x-api-key");
        assert_eq!(add.auth,0);
    }

    #[test]
    fn add_channel_accepts_normal_plain_yaml_string_name() {
        let fixture=Fixture::new();
        let mut state=KeysUi::default();
        state.io=crate::config_io::ConfigIo::new(fixture.0.clone());
        assert!(state.open_test_local_draft());
        let mut add=AddProvider::new();
        add.name="new-provider2".into();
        add.base_url="https://new.invalid/v1".into();
        add.key="SYNTHETIC_NEW0".into();
        add.paid=Some(false); add.enabled=true;
        assert!(add_channel(&mut state,&add).is_ok());
        assert!(state.io.read_enabled().unwrap()["new-provider2"]);
        assert_eq!(state.io.read_keys().unwrap()["new-provider2"],["SYNTHETIC_NEW0"]);
        assert!(state.io.read_enabled().unwrap()["p"]);
        assert_eq!(state.io.read_keys().unwrap()["p"],["SYNTHETIC_OLD0"]);
        assert!(state.open_test_local_draft());
        assert!(state.io_error.is_none());
    }

    #[test]
    fn add_channel_requires_explicit_tier_without_writing_or_enabling() {
        for paid in [false,true] {
            let fixture=Fixture::new();
            let config=std::fs::read(fixture.0.join("config.yaml")).unwrap();
            let keys=std::fs::read(fixture.0.join("keys.yaml")).unwrap();
            let mut state=KeysUi::default();
            state.io=crate::config_io::ConfigIo::new(fixture.0.clone());
            assert!(state.open_test_local_draft());
            let mut add=AddProvider::new();
            add.name="new-provider".into();
            add.base_url="https://new.invalid/v1".into();
            add.key="SYNTHETIC_NEW0".into();
            assert!(add.paid.is_none() && !add.enabled);
            assert!(add_channel(&mut state,&add).is_err());
            assert!(state.has_local_draft());
            assert_eq!(std::fs::read(fixture.0.join("config.yaml")).unwrap(),config);
            assert_eq!(std::fs::read(fixture.0.join("keys.yaml")).unwrap(),keys);
            assert_eq!(std::fs::read_dir(&fixture.0).unwrap().count(),2);
            add.paid=Some(paid);
            assert!(add_channel(&mut state,&add).is_ok());
            let config=std::fs::read_to_string(fixture.0.join("config.yaml")).unwrap();
            let parsed=serde_yaml::from_str::<serde_yaml::Value>(&config).unwrap();
            let p=&parsed["providers"]["new-provider"];
            assert_eq!(p["key_tier"].as_str(),Some(if paid{"paid"}else{"free"}));
            assert_eq!(p["enabled"].as_bool(),Some(false));
            assert_eq!(state.io.read_keys().unwrap()["new-provider"],["SYNTHETIC_NEW0"]);
        }
    }

    #[test]
    fn all_local_mutation_handlers_reject_stale_same_name_endpoint_or_key_revision() {
        for kind in 0..4 {
            for change_config in [true,false] {
                let fixture=Fixture::new();
                let mut state=KeysUi::default();
                state.io=crate::config_io::ConfigIo::new(fixture.0.clone());
                assert!(state.open_test_local_draft());
                let edit=EditKey {provider:"p".into(),key_id:key_fingerprint("SYNTHETIC_OLD0"),
                    masked:"••••OLD0".into(),draft:"SYNTHETIC_NEW0".into(),keep_disabled:true};
                let mut provider=AddProvider::new();
                provider.name="new-provider".into();
                provider.base_url="https://c.invalid/v1".into();
                provider.paid=Some(false);
                // Simulate exactly the draft displayed in the modal.
                match kind {
                    0 => state.adding=Some(crate::keys_page::AddKey {provider:"p".into(),key:"SYNTHETIC_NEW0".into(),tier_paid:false}),
                    1 => state.editing=Some(edit.clone()),
                    2 => state.delete_confirm=Some(DeleteKey {provider:"p".into(),key_id:edit.key_id.clone(),masked:edit.masked.clone()}),
                    _ => state.add_provider=Some(provider.clone()),
                }
                if change_config {
                    // Same provider name and byte length; endpoint changes.
                    std::fs::write(fixture.0.join("config.yaml"),"providers:\n  p:\n    enabled: true\n    base_url: https://b.invalid/v1\n").unwrap();
                } else {
                    std::fs::write(fixture.0.join("keys.yaml"),"providers:\n  p:\n    api_keys:\n      - SYNTHETIC_OLD1\n").unwrap();
                }
                let config=std::fs::read(fixture.0.join("config.yaml")).unwrap();
                let keys=std::fs::read(fixture.0.join("keys.yaml")).unwrap();
                let rejected=match kind {
                    0=>add_local_key(&mut state,"p","SYNTHETIC_NEW0").is_err(),
                    1=>replace_credential(&mut state,&edit).is_err(),
                    2=>delete_local_key(&mut state,"p",&edit.key_id).is_err(),
                    _=>add_channel(&mut state,&provider).is_err(),
                };
                assert!(rejected);
                assert!(!state.has_local_draft() && state.adding.is_none() && state.editing.is_none()
                    && state.delete_confirm.is_none() && state.add_provider.is_none());
                assert_eq!(std::fs::read(fixture.0.join("config.yaml")).unwrap(),config);
                assert_eq!(std::fs::read(fixture.0.join("keys.yaml")).unwrap(),keys);
                assert_eq!(std::fs::read_dir(&fixture.0).unwrap().count(),2,"no temp/backup/mutation");
            }
        }
    }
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

fn short(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        s.chars().take(n).collect()
    }
}

#[cfg(test)]
mod provider_modal_layout_tests {
    use super::*;
    use crate::dashboard_page::compact_layout_test_support as layout;
    use egui::{Pos2,Rect,Vec2};

    #[test]
    fn provider_modal_full_width_url_and_fixed_actions_survive_narrow_scroll() {
        for dark in [false,true] {
            for (width,height) in [(1200.0,900.0),(900.0,560.0),(520.0,560.0)] {
                let ctx=egui::Context::default();
                crate::theme::apply_light(&ctx);
                crate::theme::set_graphite(&ctx,dark);
                let mut add=AddProvider::new();
                add.name="fixture-provider".into();
                add.base_url="https://fixture.invalid/long-path/v1".into();
                add.health_model="fixture/health".into();
                add.key="synthetic-secret-never-paint".into();
                add.error=Some("fixture-validation-failure".into());
                let mut render=|events| {
                    let mut save=false;let mut cancel=false;
                    let frame=ctx.run_ui(egui::RawInput{
                        screen_rect:Some(Rect::from_min_size(Pos2::ZERO,Vec2::new(width,height))),
                        events,..Default::default()
                    },|_ui| { let _=provider_modal(&ctx,"fixture-only-local-config",&mut add,&mut save,&mut cancel); });
                    (frame,save,cancel)
                };
                render(Vec::new());render(Vec::new());
                let (first,save,cancel)=render(Vec::new());
                assert!(!save&&!cancel);
                let save_label=ctl_text("保存到本地","Save locally");
                let footer=layout::text(&first.shapes,save_label);
                let pointer=|pos,pressed|egui::Event::PointerButton {pos,pressed,
                    button:egui::PointerButton::Primary,modifiers:egui::Modifiers::NONE};
                let pos=footer.center();
                render(vec![egui::Event::PointerMoved(pos),pointer(pos,true)]);
                let (_,save,cancel)=render(vec![pointer(pos,false)]);
                assert!(!save&&!cancel,"unselected tier cannot save");
                layout::text(&first.shapes,i18n::t("取消"));
                let url=layout::text(&first.shapes,"Base URL");
                layout::text(&first.shapes,"fixture-validation-failure");
                assert!(url.left()>=0.0&&url.right()<=width&&footer.bottom()<=height,
                    "provider controls outside viewport");
                if width<600.0 {
                    layout::text(&first.shapes,ctl_text("↓ 滚动查看完整表单 / API Key", "↓ Scroll for all fields / API Key"));
                    let wheel=|phase,delta|egui::Event::MouseWheel {unit:egui::MouseWheelUnit::Point,
                        delta,phase,modifiers:egui::Modifiers::NONE};
                    render(vec![egui::Event::PointerMoved(url.center()),
                        wheel(egui::TouchPhase::Start,Vec2::ZERO),wheel(egui::TouchPhase::Move,Vec2::new(0.0,-2000.0))]);
                    render(vec![wheel(egui::TouchPhase::End,Vec2::ZERO)]);
                    let (after,_,_)=render(Vec::new());
                    layout::text(&after.shapes,i18n::t("第一把 API Key"));
                    let current=layout::text(&after.shapes,save_label);
                    assert!((footer.top()-current.top()).abs()<=2.0,"form scroll moved the action footer");
                    layout::text(&after.shapes,"fixture-validation-failure");
                } else {
                    // Compact 900×560 and ordinary desktop both fit the full
                    // form, including the optional secret input label.
                    layout::text(&first.shapes,i18n::t("第一把 API Key"));
                }
                let (selection_frame,_,_)=render(Vec::new());
                let free=layout::text(&selection_frame.shapes,i18n::t("免费")).center();
                render(vec![egui::Event::PointerMoved(free),pointer(free,true)]);
                render(vec![pointer(free,false)]);
                let (selected,_,_)=render(Vec::new());
                let pos=layout::text(&selected.shapes,save_label).center();
                render(vec![egui::Event::PointerMoved(pos),pointer(pos,true)]);
                let (_,save,cancel)=render(vec![pointer(pos,false)]);
                assert!(save&&!cancel);
                drop(render);
                assert_eq!(add.name,"fixture-provider");
                assert_eq!(add.base_url,"https://fixture.invalid/long-path/v1");
                assert_eq!(add.health_model,"fixture/health");
                assert_eq!(add.key,"synthetic-secret-never-paint");
                assert_eq!(add.timeout_secs,30);
                assert_eq!(add.paid,Some(false));
                assert!(!add.enabled);
                assert_eq!(provider_kinds().map(|(kind,_)|kind),
                    ["openai_compatible","github_models","nvidia","gemini","huggingface","ollama","cloudflare","anthropic"]);
            }
        }
    }
}

/// 危险确认按钮组（删 Key / 删分组共用，生产路径唯一实现）：
/// - 每次打开（首帧或 identity 切换）无条件把焦点初始化到「取消」，
///   清除旧页面/上次弹窗残留在「删除」上的焦点；初始化帧抑制一切按钮激活，
///   残留焦点 + 同帧 Enter 也不会删除。
/// - 取消总优先：Esc、点「取消」任一取消信号都压过同帧删除激活
///   （Enter+Esc、Enter+点取消同帧都只取消）；首帧 Esc 也不被初始化抑制吃掉。
/// - 只有用户在打开后显式把焦点移到「删除」（Tab/点击）再 Enter/点击才删除。
/// - 任一决定后清除初始化标记，再次打开重新初始化焦点。
/// 调用方负责 Modal 的 should_close（Esc/遮罩）：置取消、清删除，
/// 并调用 danger_reset_focus 清初始化标记，否则同对象再开不会重新初始化。
pub(crate) struct DangerChoice {
    pub cancel: bool,
    pub delete: bool,
}

/// 清除危险确认的焦点初始化标记：Modal 经 should_close（遮罩/Esc）关闭时
/// 调用方必须调用，使同 identity 再开时首帧重新把焦点初始化到「取消」。
pub(crate) fn danger_reset_focus(ctx: &egui::Context, modal_id: Id) {
    ctx.data_mut(|d| d.insert_temp(modal_id.with("danger_focus_init"), String::new()));
}

pub(crate) fn danger_confirm_buttons(
    ui: &mut egui::Ui,
    modal_id: Id,
    delete_label: &str,
    identity: &str,
) -> DangerChoice {
    let init_id = modal_id.with("danger_focus_init");
    let last_identity: Option<String> = ui.ctx().data(|d| d.get_temp(init_id));
    let initializing = last_identity.as_deref() != Some(identity);
    let esc = ui.input(|i| i.key_pressed(egui::Key::Escape));
    let palette = crate::theme::graphite::palette_for_ui(ui);
    let delete_resp = ui.add(
        Button::new(RichText::new(delete_label).color(Color32::WHITE).size(13.0))
            .fill(palette.red)
            .corner_radius(CornerRadius::same(6)),
    );
    let cancel_resp = ui.add(
        Button::new(RichText::new(i18n::t("取消")).color(palette.text).size(13.0))
            .fill(palette.card)
            .stroke(Stroke::new(1.0_f32, palette.border))
            .corner_radius(CornerRadius::same(6)),
    );
    if initializing {
        // 首帧/切换对象：焦点强制落取消（覆盖残留焦点），本帧不接受按钮激活；
        // 但首帧 Esc 是明确的取消信号，不被初始化抑制吃掉，并清标记待再开重初始化
        cancel_resp.request_focus();
        if esc {
            ui.ctx().data_mut(|d| d.insert_temp(init_id, String::new()));
            return DangerChoice { cancel: true, delete: false };
        }
        ui.ctx().data_mut(|d| d.insert_temp(init_id, identity.to_string()));
        return DangerChoice { cancel: false, delete: false };
    }
    let mut choice = DangerChoice {
        cancel: cancel_resp.clicked(),
        delete: delete_resp.clicked(),
    };
    // 取消总优先（不止 Esc）：任一取消信号压过同帧删除激活
    if esc || choice.cancel {
        choice.cancel = true;
        choice.delete = false;
    }
    if choice.cancel || choice.delete {
        ui.ctx().data_mut(|d| d.insert_temp(init_id, String::new()));
    }
    choice
}

/// 弹窗宽度随视口收（900 短窗左右留遮罩），列表高度预留标题/搜索/底栏。
fn dialog_width(viewport_w: f32, max_w: f32) -> f32 {
    (viewport_w - 56.0).clamp(300.0, max_w)
}
fn picker_list_height(viewport_h: f32) -> f32 {
    (viewport_h - 300.0).clamp(140.0, 360.0)
}

#[cfg(test)]
mod polish_layout_tests {
    use super::{danger_confirm_buttons, danger_reset_focus, dialog_width, picker_list_height};
    use egui::{Id, Pos2, Rect, Vec2};
    #[test]
    fn short_window_dialogs_keep_actions_reachable() {
        // 900×560：弹窗不贴边、模型列表不把应用/取消推出画面
        assert_eq!(dialog_width(900.0, 620.0), 620.0);
        assert_eq!(dialog_width(700.0, 620.0), 620.0);
        assert_eq!(dialog_width(640.0, 620.0), 584.0);
        assert_eq!(dialog_width(900.0, 420.0), 420.0);
        assert_eq!(picker_list_height(560.0), 260.0);
        assert!(picker_list_height(560.0) + 300.0 <= 560.0);
        assert_eq!(picker_list_height(1000.0), 360.0);
        assert_eq!(picker_list_height(400.0), 140.0);
    }
    #[test]
    fn danger_dialog_raw_input_focus_and_keys_never_misfire() {
        // 真实 egui RawInput 隔离测试：模拟数据，不写任何真实配置。
        let ctx = egui::Context::default();
        crate::theme::apply_light(&ctx);
        let key = |k: egui::Key, pressed: bool| egui::Event::Key {
            key: k, physical_key: None, pressed, repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let enter = || vec![key(egui::Key::Enter, true), key(egui::Key::Enter, false)];
        let mut render = |events: Vec<egui::Event>, identity: &str| {
            let mut choice = (false, false);
            let _frame = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 560.0))),
                    events, ..Default::default()
                },
                |ui| {
                    ui.horizontal(|ui| {
                        let c = danger_confirm_buttons(ui, Id::new("dlg_delete_test"), "删除", identity);
                        choice = (c.cancel, c.delete);
                    });
                },
            );
            choice
        };
        // 打开首帧不激活；焦点已初始化到取消，Enter = 取消、绝不删除
        assert_eq!(render(Vec::new(), "fixture-a"), (false, false));
        assert_eq!(render(enter(), "fixture-a"), (true, false));
        // 再次打开：Tab 显式移到删除后 Enter 才删除
        assert_eq!(render(Vec::new(), "fixture-a"), (false, false));
        render(vec![key(egui::Key::Tab, true), key(egui::Key::Tab, false)], "fixture-a");
        assert_eq!(render(enter(), "fixture-a"), (false, true));
        // 焦点残留在删除时 Esc 关闭：只取消
        assert_eq!(render(Vec::new(), "fixture-a"), (false, false));
        render(vec![key(egui::Key::Tab, true), key(egui::Key::Tab, false)], "fixture-a");
        assert_eq!(render(vec![key(egui::Key::Escape, true)], "fixture-a"), (true, false));
        // 残留焦点在删除、重开首帧同帧 Enter：抑制激活且焦点重置到取消
        assert_eq!(render(enter(), "fixture-a"), (false, false));
        assert_eq!(render(enter(), "fixture-a"), (true, false));
        // Enter+Esc 同帧（焦点在删除）：Esc 优先，只取消
        assert_eq!(render(Vec::new(), "fixture-a"), (false, false));
        render(vec![key(egui::Key::Tab, true), key(egui::Key::Tab, false)], "fixture-a");
        let mut both = enter();
        both.push(key(egui::Key::Escape, true));
        assert_eq!(render(both, "fixture-a"), (true, false));
        // identity 切换视为重新打开：首帧抑制 + 焦点重置
        assert_eq!(render(Vec::new(), "fixture-a"), (false, false));
        render(vec![key(egui::Key::Tab, true), key(egui::Key::Tab, false)], "fixture-a");
        assert_eq!(render(enter(), "fixture-b"), (false, false));
        assert_eq!(render(enter(), "fixture-b"), (true, false));
    }
    #[test]
    fn danger_modal_backdrop_close_same_object_reopen_reinitializes_focus() {
        // 实际 Modal 生命周期回归（模拟数据、不写真实配置），复刻生产调用方：
        // should_close（遮罩/Esc）置取消、清删除并 danger_reset_focus；
        // 同对象再开首帧必须重新初始化焦点，残留删除焦点 + Enter 不删除。
        let ctx = egui::Context::default();
        crate::theme::apply_light(&ctx);
        let key = |k: egui::Key, pressed: bool| egui::Event::Key {
            key: k, physical_key: None, pressed, repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let enter = || vec![key(egui::Key::Enter, true), key(egui::Key::Enter, false)];
        let backdrop_click = || vec![
            egui::Event::PointerMoved(Pos2::new(8.0, 8.0)),
            egui::Event::PointerButton {
                pos: Pos2::new(8.0, 8.0), button: egui::PointerButton::Primary,
                pressed: true, modifiers: egui::Modifiers::NONE,
            },
            egui::Event::PointerButton {
                pos: Pos2::new(8.0, 8.0), button: egui::PointerButton::Primary,
                pressed: false, modifiers: egui::Modifiers::NONE,
            },
        ];
        let mut render_modal = |events: Vec<egui::Event>| {
            let mut choice = (false, false);
            let _frame = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 560.0))),
                    events, ..Default::default()
                },
                |ui| {
                    let mut cancel = false;
                    let mut delete = false;
                    let resp = egui::Modal::new(Id::new("dlg_delete_modal_test"))
                        .show(ui.ctx(), |ui| {
                            ui.horizontal(|ui| {
                                let c = danger_confirm_buttons(
                                    ui, Id::new("dlg_delete_modal_test"), "删除", "fixture-a");
                                cancel = c.cancel;
                                delete = c.delete;
                            });
                        });
                    if resp.should_close() {
                        cancel = true;
                        delete = false;
                        danger_reset_focus(ui.ctx(), Id::new("dlg_delete_modal_test"));
                    }
                    if cancel {
                        delete = false;
                    }
                    choice = (cancel, delete);
                },
            );
            choice
        };
        // 打开首帧初始化焦点到取消；Tab 显式移到删除（残留焦点在删除）
        assert_eq!(render_modal(Vec::new()), (false, false));
        render_modal(vec![key(egui::Key::Tab, true), key(egui::Key::Tab, false)]);
        // 点遮罩关闭：只取消、不删除，且清初始化标记
        assert_eq!(render_modal(backdrop_click()), (true, false));
        // 同对象再开：残留删除焦点 + 首帧 Enter 被抑制且焦点重置到取消
        assert_eq!(render_modal(enter()), (false, false));
        // 下一帧 Enter 落在取消：只取消
        assert_eq!(render_modal(enter()), (true, false));
        // 首帧 Esc 不被初始化抑制吃掉：直接取消；之后再开仍重新初始化
        assert_eq!(render_modal(vec![key(egui::Key::Escape, true)]), (true, false));
        assert_eq!(render_modal(enter()), (false, false));
        assert_eq!(render_modal(enter()), (true, false));
    }
}
