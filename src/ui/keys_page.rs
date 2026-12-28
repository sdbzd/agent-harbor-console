use crate::kernel::i18n;
use crate::config_io::{ConfigIo, Target};
use crate::dialogs::{DeleteKey, EditKey, ExportState, KeyDetail};
use crate::gateway::{Cmd, GatePersistence, KeyView, ProviderView, Snapshot};
use crate::kernel::gateway::key_quota::QuotaTarget;
use crate::ui::key_quota_workspace::{self, QuotaWorkspace};
use crate::theme::{self, graphite::{AMBER, GREEN, PRIMARY, RED, TEXT_MUTED}};
use crate::widgets::{confirmed_switch_sized, fmt_num, switch_sized};
use egui::containers::scroll_area::ScrollBarVisibility;
use egui::{Button, Color32, CornerRadius, Frame, Margin, RichText, Stroke};
use serde_json::Value;
use std::collections::{HashMap, hash_map::RandomState};
use std::hash::BuildHasher;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, TryRecvError};
use std::time::Instant;

/// 读盘节流：网关每 10s 轮询 mtime，控制台 2s 重读足够跟上。
const RELOAD_INTERVAL: std::time::Duration = std::time::Duration::from_secs(2);
// Ten narrow table lanes: 666pt minima + 9×8pt gaps + 24pt scroll/insets.
const NARROW_KEY_TABLE_MIN:f32=762.0;

/// 页面交互状态（由 App 持有，跨帧保留）
///
/// 渠道及显式配置编辑仍使用文件；单密钥启停使用 Gateway 运行态接口。
/// 文件只在旧网关缺少运行态字段时作为明确标注的配置提示。
pub struct KeysUi {
    pub search: String,
    pub filter: usize, // 0 全部 1 健康 2 有问题 3 已停用
    pub open: HashMap<String, bool>,
    // Runtime-only visual selection. Never identify a key by displayed suffix.
    workspace_provider: Option<String>,
    workspace_key: Option<String>,
    pub(crate) quota: QuotaWorkspace,
    quota_origin: Option<String>,
    /// 渠道级启停 —— `config.yaml` 的 `providers.<name>.enabled`
    pub prov_enabled: HashMap<String, bool>,
    /// key 级停用 —— `config.yaml` 的 `providers.<name>.disabled_keys`（存指纹）
    pub key_disabled: HashMap<String, Vec<String>>,
    // Cache only fingerprints and masked display values, never plaintext.
    configured_keys: HashMap<String, Vec<KeyView>>,
    pub(crate) key_switch: Option<PendingKeySwitch>,
    pub(crate) key_reads: HashMap<String, HashMap<String, (Instant, Option<crate::gateway::KeyOperatorState>)>>,
    pub(crate) key_runtime_accessible: bool,
    /// 直读直写句柄
    pub io: ConfigIo,
    // An explicit, file-only scope; never inferred from a gateway row.
    local_dir: Option<PathBuf>,
    revision_seeds: [RandomState; 2],
    local_revision: Option<LocalRevision>,
    draft_revision: Option<LocalRevision>,
    local_notice: Option<Result<String,String>>,
    /// 上次读盘时刻（节流用）
    pub loaded_at: Option<Instant>,
    /// 最近一次读写失败；不吞掉，显示在页顶
    pub io_error: Option<String>,
    pub delete_confirm: Option<DeleteKey>, // 行内「删除」→ 模态确认弹窗
    pub detail: Option<KeyDetail>,         // 行内「详情」→ 模态详情弹窗
    pub adding: Option<AddKey>,            // 添加密钥弹窗
    pub add_provider: Option<AddProvider>, // 添加自定义渠道弹窗
    pub edit_provider: Option<crate::dialogs::ProviderEdit>,
    pub editing: Option<EditKey>,          // 编辑密钥弹窗
    pub exporting: Option<ExportState>, // 导出弹窗
    pub picker_applying: bool,
    pub navigate_to_provider: Option<String>,
    pub picker: Option<ModelPicker>,       // 刷新模型弹窗（多选启用）
    /// 视图模式：false=分组（渠道分区卡片，默认）/ true=列表（全渠道平铺表格）
    pub list_mode: bool,
    /// 列表模式的排序列（点表头切换；再点同列翻转向）
    pub sort: KeysSort,
    pub sort_asc: bool,
    pub(crate) batch_check: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
}

pub(crate) struct PendingKeySwitch {
    provider: String,
    fingerprint: String,
    masked: String,
    desired: bool,
    rx: Receiver<crate::gateway::KeyToggleUpdate>,
}

fn draining_count(disabled: Option<bool>, count: Option<u64>) -> Option<u64> {
    count.filter(|count| disabled == Some(true) && *count > 0)
}

/// 列表模式可排序列。「操作」列不参与排序（用户 2026-12-02 裁决）。
#[derive(Clone, Copy, PartialEq)]
pub enum KeysSort {
    Provider,
    Key,
    Status,
    Rpm,
    Rpd,
    Tpm,
    Tpd,
    Tier,
    NextProbe,
}

/// 模型选择弹窗的一行（来自 `/admin/models/available` 的该渠道条目）
#[derive(Clone)]
pub struct PickerRow {
    pub model: String,
    pub status: String, // overall_status: available | degraded | unavailable | ...
    pub enabled: bool,  // 刷新时的放行状态（用来算差异）
    pub checked: bool,  // 当前勾选
}

/// 密钥页「刷新模型」弹窗状态
pub struct ModelPicker {
    pub provider: String,
    pub request_id: u64,
    pub loading: bool,
    pub err: Option<String>,
    pub note: String, // 刷新摘要（模型数 / 新发现数）
    pub search: String,
    pub rows: Vec<PickerRow>,
}

/// 弹窗后台任务的回传
pub enum PickerMsg {
    /// 刷新 + 拉取完成
    Rows(u64, Result<Value, String>),
    /// 应用（toggle）完成
    Applied(Result<String, String>),
}

impl Default for KeysUi {
    fn default() -> Self {
        Self {
            search: String::new(),
            filter: 0,
            open: HashMap::new(),
            workspace_provider: None,
            workspace_key: None,
            quota: QuotaWorkspace::default(),
            quota_origin: None,
            prov_enabled: HashMap::new(),
            key_disabled: HashMap::new(),
            configured_keys: HashMap::new(),
            key_switch: None,
            key_reads: HashMap::new(),
            key_runtime_accessible: false,
            // 注意：这里必须跟 exe 走（ConfigIo::default() = default_config_dir()），
            // 不能写死 DEFAULT_GATEWAY_DIR —— 那指向仓库目录，而网关读的是部署目录，
            // 于是密钥页的开关会写进没人读的那份 config.yaml，点完毫无反应。
            io: ConfigIo::default(),
            local_dir: None,
            revision_seeds: [RandomState::new(), RandomState::new()],
            local_revision: None,
            draft_revision: None,
            local_notice: None,
            loaded_at: None,
            io_error: None,
            delete_confirm: None,
            detail: None,
            adding: None,
            add_provider: None,
            edit_provider: None,
            editing: None,
            exporting: None,
            list_mode: false,
            sort: KeysSort::Provider,
            sort_asc: true,
            batch_check: None,
            picker: None,
            picker_applying: false,
            navigate_to_provider: None,
        }
    }
}

impl KeysUi {
    pub fn focus_provider(&mut self, name: &str) {
        self.close_quota_scope();
        self.search = name.to_string();
        self.filter = 0;
        self.open.insert(name.to_string(), true);
        self.workspace_provider=Some(name.to_string());
        self.workspace_key=None;
        // Show even a newly created provider whose runtime key list is not loaded yet.
        self.list_mode = false;
    }

    pub fn local_editor_active(&self) -> bool { self.local_dir.is_some() }
    pub(crate) fn local_dir_display(&self) -> Option<String> { self.local_dir.as_ref().map(|p| p.display().to_string()) }

    pub(crate) fn note_local(&mut self, result: Result<String,String>) { self.local_notice=Some(result); }
    pub(crate) fn take_local_notice(&mut self) -> Option<Result<String,String>> { self.local_notice.take() }
    pub(crate) fn has_local_draft(&self) -> bool { self.draft_revision.is_some() }
    pub(crate) fn clear_file_drafts(&mut self) {
        self.adding = None; self.add_provider = None; self.edit_provider = None; self.editing = None; self.delete_confirm = None;
        self.draft_revision = None;
    }
    pub(crate) fn close_quota_scope(&mut self) {
        self.quota.close();
        self.quota_origin=None;
        if let Some(detail)=&mut self.detail {detail.quota_target=None;}
    }
    pub(crate) fn quota_target_for(&self,snap:&Snapshot,provider:&str,id:&str)->Option<QuotaTarget> {
        if self.local_editor_active(){return None;}
        key_quota_workspace::exact_target(snap,self.quota_origin.as_deref()?,provider,id,self.key_runtime_accessible)
    }
    pub(crate) fn quota_target_current(&self,snap:&Snapshot,target:&QuotaTarget)->bool {
        self.quota_target_for(snap,target.provider(),target.fingerprint()).as_ref()==Some(target)
    }
    fn clear_scoped_dialogs(&mut self) {
        self.close_quota_scope();
        self.clear_file_drafts();
        self.detail = None; self.exporting = None; self.picker = None;
        self.workspace_provider=None; self.workspace_key=None;
        self.navigate_to_provider = None;
    }
    pub fn leave_local_editor(&mut self) {
        if self.local_dir.take().is_none() { return; }
        self.clear_scoped_dialogs();
        self.prov_enabled.clear(); self.key_disabled.clear(); self.configured_keys.clear();
        self.local_revision=None; self.loaded_at = None; self.io_error = None;
    }

    pub(crate) fn enter_local_editor(&mut self) -> Result<(), String> {
        let dir = self.io.dir().canonicalize().map_err(|_| local_scope_error())?;
        let local = ConfigIo::new(dir.clone());
        let snapshot=read_local_snapshot(&local,&self.revision_seeds)?;
        self.clear_scoped_dialogs();
        self.local_dir = Some(dir);
        self.key_runtime_accessible = false;
        self.apply_local_snapshot(snapshot);
        Ok(())
    }

    /// Entry actions are explicit local operations, never inferred from a
    /// selected gateway provider, masked suffix or runtime fingerprint.
    fn open_runtime_local_add(&mut self, provider: bool) {
        if let Err(e)=self.enter_local_editor() { self.note_local(Err(e)); return; }
        if let Some(e)=self.io_error.clone() { self.note_local(Err(e)); return; }
        if !provider && self.prov_enabled.is_empty() {
            self.note_local(Err(ctl_text("尚无本机渠道，请先添加渠道。","No local providers; add a provider first.").into()));
            return;
        }
        if self.begin_local_draft(self.local_revision) {
            if provider { self.add_provider=Some(AddProvider::new()); }
            else { self.adding=Some(AddKey::default()); }
        }
    }

    fn local_io(&self) -> Result<ConfigIo, String> {
        let dir = self.local_dir.as_ref().ok_or_else(local_scope_error)?;
        if self.io.dir().canonicalize().ok().as_ref() != Some(dir) { return Err(local_scope_error()); }
        Ok(ConfigIo::new(dir.clone()))
    }

    fn apply_local_snapshot(&mut self, snapshot: LocalSnapshot) {
        if self.draft_revision.is_some_and(|revision| revision!=snapshot.revision) {
            self.clear_file_drafts();
            self.note_local(Err(local_revision_error()));
        }
        self.local_revision=Some(snapshot.revision);
        self.prov_enabled=snapshot.rows.enabled;
        self.key_disabled=snapshot.rows.disabled;
        self.configured_keys=snapshot.rows.keys;
        self.io_error=(!snapshot.layout_supported).then(local_layout_error);
        self.loaded_at=Some(Instant::now());
    }

    fn verified_local_revision(&self, expected: LocalRevision, writing: bool) -> Result<ConfigIo,String> {
        if self.local_revision!=Some(expected) { return Err(local_revision_error()); }
        let io=self.local_io()?;
        let snapshot=read_local_snapshot(&io,&self.revision_seeds)?;
        if snapshot.revision!=expected { return Err(local_revision_error()); }
        if writing && !snapshot.layout_supported { return Err(local_layout_error()); }
        Ok(io)
    }

    fn begin_local_draft(&mut self, expected: Option<LocalRevision>) -> bool {
        let result=expected.ok_or_else(local_scope_error).and_then(|revision|
            self.verified_local_revision(revision,false).map(|_|revision));
        self.clear_file_drafts();
        match result {
            Ok(revision)=>{ self.draft_revision=Some(revision); true }
            Err(e)=>{ self.reload(); self.note_local(Err(e)); false }
        }
    }

    // Revalidate full-file revision and exact explicit canonical scope at
    // the mutation boundary. Existing writer semantics remain; this is not
    // a lock against same-user filesystem races.
    fn prepare_local_write(&mut self, expected: Option<LocalRevision>) -> Result<ConfigIo, String> {
        let result=expected.ok_or_else(local_scope_error).and_then(|revision| self.verified_local_revision(revision,true));
        let io=match result {
            Ok(io)=>io,
            Err(e)=>{ self.clear_file_drafts(); self.reload(); return Err(e); }
        };
        for filename in ["config.yaml", "keys.yaml"] {
            let file = io.dir().join(filename);
            // Existing writer uses predictable temp/backup names. Refuse an
            // existing temp or observed non-regular backup before mutating.
            match std::fs::symlink_metadata(file.with_extension("yaml.tmp")) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                _ => return Err(local_scope_error()),
            }
            let prefix = format!("{filename}.bak-");
            for entry in std::fs::read_dir(io.dir()).map_err(|_| local_scope_error())? {
                let entry = entry.map_err(|_| local_scope_error())?;
                if entry.file_name().to_string_lossy().starts_with(&prefix) && !regular_local_file(&entry.path()) {
                    return Err(local_scope_error());
                }
            }
        }
        Ok(io)
    }

    fn set_local_provider_enabled(&mut self, expected: Option<LocalRevision>, name: &str, on: bool) -> Result<(),String> {
        self.prepare_local_write(expected).and_then(|io| {
            io.mutate(Target::Config,name,|e| e.set_scalar("enabled",if on {"true"}else{"false"}))
                .map_err(|_|local_scope_error())
        })
    }

    /// A local configuration gate is not an operator/runtime gate. Reuse the
    /// verified edit scope and require the exact current local fingerprint.
    fn set_local_key_enabled(&mut self, expected: Option<LocalRevision>, provider: &str, id: &str, on: bool) -> Result<(),String> {
        if id.is_empty() || !self.prov_enabled.contains_key(provider)
            || self.configured_keys.get(provider).map_or(0, |keys| keys.iter().filter(|k| k.key_id==id).count())!=1 {
            return Err(local_scope_error());
        }
        let io=self.prepare_local_write(expected)?;
        io.find_value(provider,id).map_err(|_|local_scope_error())?;
        io.mutate(Target::Config,provider,|e| {
            if on { e.list_remove_keep_empty("disabled_keys",id) }
            else { e.list_add_allow_empty("disabled_keys",id) }
        }).map_err(|_|local_scope_error())?;
        let disabled=io.read_disabled_keys().map_err(|_|local_scope_error())?;
        let ids=disabled.get(provider).ok_or_else(local_scope_error)?;
        if ids.iter().any(|value|value==id) == !on { Ok(()) }
        else { Err(local_scope_error()) }
    }

    pub(crate) fn prepare_local_draft_write(&mut self) -> Result<ConfigIo,String> {
        self.prepare_local_write(self.draft_revision)
    }

    #[cfg(test)]
    pub(crate) fn open_test_local_draft(&mut self) -> bool {
        self.enter_local_editor().is_ok() && self.begin_local_draft(self.local_revision)
    }

    pub fn reload(&mut self) {
        let io=match self.local_io() {
            Ok(io)=>io,
            Err(_)=>{ self.leave_local_editor(); self.io_error=Some(local_scope_error()); return; }
        };
        match read_local_snapshot(&io,&self.revision_seeds) {
            Ok(snapshot)=>self.apply_local_snapshot(snapshot),
            Err(error)=>{
                self.clear_file_drafts(); self.local_revision=None;
                self.prov_enabled.clear(); self.key_disabled.clear(); self.configured_keys.clear();
                self.io_error=Some(error); self.loaded_at=Some(Instant::now());
            }
        }
    }

    fn maybe_reload(&mut self) {
        if self.loaded_at.is_none_or(|t| t.elapsed() >= RELOAD_INTERVAL) { self.reload(); }
    }

    fn key_display(&self, provider: &str, key: &KeyView) -> (Option<bool>, Option<bool>, Option<u64>) {
        if let Some((at, state)) = self.key_reads.get(provider).and_then(|m| m.get(&key.key_id)) {
            // Legacy status snapshots have no count. Don't show an indefinitely stale drain count.
            let Some(state) = state else { return (None, None, None); };
            let count = state.in_flight.filter(|_| at.elapsed() <= RELOAD_INTERVAL * 3);
            return (Some(state.disabled), state.disabled_by_config, count);
        }
        (key.operator_disabled, key.disabled_by_config, key.in_flight)
    }

    /// Confirmed Key admission control, used in both grouped and flat views.
    fn key_switch_widget(&self, ui: &mut egui::Ui, p: &ProviderView, k: &KeyView) -> (egui::Response, bool) {
        let (runtime_disabled, config_disabled, _) = self.key_display(&p.name, k);
        let prov_on = p.computed_status != "disabled" && p.status != "disabled";
        let displayed_off = runtime_disabled.unwrap_or(true);
        let displayed_on = prov_on && !displayed_off;
        let invalid_to_enable = !displayed_on && credential_invalid(k);
        let toggle_allowed = prov_on && self.key_runtime_accessible && self.key_switch.is_none()
            && config_disabled == Some(false) && runtime_disabled.is_some() && !k.key_id.is_empty()
            && !invalid_to_enable;
        let tip = if !prov_on { i18n::t("渠道已停用，密钥一并停用") }
            else if invalid_to_enable { ctl_text("凭据失效，请更换凭据", "Invalid credential. Replace it to restore access.") }
            else if config_disabled == Some(true) { ctl_text("本机配置停用；在凭据管理中恢复对应的本机凭据后确认网关生效。", "Disabled by configuration. Re-enable the matching local credential in Credentials and confirm gateway application.") }
            else if !self.key_runtime_accessible { i18n::t("网关未连接或未通过管理认证，不能切换密钥") }
            else if config_disabled.is_none() || runtime_disabled.is_none() { ctl_text("网关未提供完整运行态字段", "Gateway runtime fields incomplete") }
            else if self.key_switch.is_some() { i18n::t("密钥启停状态正在确认…") }
            else if displayed_on { ctl_text("只停用此 Key 的新请求；已接收的流继续运行", "Stop new requests to this key; admitted streams continue.") }
            else { ctl_text("允许此 Key 接收新请求；不清除冷却或限流", "Allow new requests to this key; cooldowns and limits still apply.") };
        let response = confirmed_switch_sized(ui, displayed_on, 26.0, 15.0, toggle_allowed)
            .on_hover_text(tip).on_disabled_hover_text(tip);
        (response, displayed_on)
    }

    pub(crate) fn observe_key_snapshot(&mut self, snap: &Snapshot) {
        let Some(start) = snap.sample_started else { return; };
        self.key_reads.retain(|_, states| {
            states.retain(|_, (confirmed_at, _)| start < *confirmed_at);
            !states.is_empty()
        });
    }

    fn send_key_switch(&mut self, ctx: &egui::Context, base: &str, provider: &str, masked: &str,
        fingerprint: &str, desired: bool) -> Result<(), String> {
        if self.local_editor_active() || self.key_switch.is_some() || !self.key_runtime_accessible || fingerprint.is_empty() { return Ok(()); }
        let (tx, rx) = std::sync::mpsc::channel();
        let (base, p, k) = (base.to_string(), provider.to_string(), fingerprint.to_string());
        let repaint = ctx.clone();
        std::thread::Builder::new().name("harbor-key-switch".into()).spawn(move || {
            let _ = tx.send(crate::gateway::set_key_disabled(&base, &p, &k, desired));
            repaint.request_repaint();
        }).map_err(|e| e.to_string())?;
        self.key_switch = Some(PendingKeySwitch {
            provider: provider.to_string(), fingerprint: fingerprint.to_string(), masked: masked.to_string(), desired, rx,
        });
        Ok(())
    }

    pub(crate) fn poll_key_switch(&mut self) -> Option<Result<(String, Color32), String>> {
        let request = self.key_switch.as_ref()?;
        let update = match request.rx.try_recv() {
            Ok(update) => update,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => {
                self.key_switch = None;
                return Some(Err(i18n::tf("网关启停未确认：{}", &[&"Key switch worker disconnected"])));
            }
        };
        let request = self.key_switch.take()?;
        let msg = match update.live {
            Ok(state) => {
                self.key_reads.entry(request.provider.clone()).or_default()
                    .insert(request.fingerprint, (update.live_completed_at, Some(state)));
                let live = if state.disabled { i18n::t("网关运行态已停用") } else { i18n::t("网关运行态已启用") };
                match update.write {
                    Err(error) => Ok((i18n::tf("网关启停未确认：{}（回读：{}）", &[&error, &live]), AMBER)),
                    Ok(_) if state.disabled != request.desired => Err(i18n::tf("网关启停结果与请求不一致：{}", &[&live])),
                    Ok(GatePersistence::AppliedNotSaved) => Ok((i18n::tf("网关已应用运行态设置，但未持久化：{}", &[&live]), AMBER)),
                    Ok(GatePersistence::Unknown) => Ok((i18n::tf("网关启停未确认：{}", &[&live]), AMBER)),
                    Ok(GatePersistence::Saved) => Ok((i18n::tf("网关已确认：{} / {} · {}", &[&request.provider, &request.masked, &live]), GREEN)),
                }
            }
            Err(read_error) => {
                self.key_reads.entry(request.provider).or_default()
                    .insert(request.fingerprint, (update.live_completed_at, None));
                match update.write {
                    Ok(GatePersistence::AppliedNotSaved) => Ok((i18n::tf("网关报告未持久化，且无法回读状态：{}", &[&read_error]), AMBER)),
                    Err(write) => {
                        let error = format!("{write}; {read_error}");
                        Err(i18n::tf("网关启停未确认：{}", &[&error]))
                    }
                    Ok(_) => Err(i18n::tf("网关启停未确认：{}", &[&read_error])),
                }
            }
        };
        Some(msg)
    }


}

#[derive(Default, Clone)]
pub struct AddKey {
    pub provider: String,
    pub key: String,
    pub tier_paid: bool,
}

/// 渠道类型下拉：`(yaml 里的 type 值, 界面显示名)`
/// 显示名要翻译，所以是函数不是 const（`t()` 不能进 const）。
pub fn provider_kinds() -> [(&'static str, &'static str); 8] {
    [
        ("openai_compatible", i18n::t("OpenAI 兼容")),
        ("github_models", "GitHub Models"),
        ("nvidia", "NVIDIA NIM"),
        ("gemini", "Google Gemini"),
        ("huggingface", "HuggingFace"),
        ("ollama", "Ollama"),
        ("cloudflare", "Cloudflare"),
        // Core e80f00ae / e87fd379 ProviderType::Anthropic; native Messages.
        ("anthropic", "Anthropic"),
    ]
}

/// 「添加渠道」弹窗：在 `config.yaml` 的 `providers` 段新建自定义渠道，
/// 可选地把第一把 key 写进 `keys.yaml`。
#[derive(Clone)]
pub struct AddProvider {
    pub name: String,
    pub kind: usize,      // PROVIDER_KINDS 下标
    pub base_url: String,
    pub health_model: String,
    pub timeout_secs: u32,
    pub auth: usize,      // 0 = Authorization: Bearer / 1 = x-api-key
    pub paid: Option<bool>, // Explicit choice: true=paid, false=free; no inference
    pub enabled: bool,
    pub key: String,
    pub error: Option<String>,
}

impl AddProvider {
    /// Metadata only pre-fills the name and an exact supported adapter hint.
    /// No endpoint, credentials, verified price, or automatic enablement is inferred.
    pub fn radar_draft(id: &str, adapter: &str) -> Self {
        let mut draft = Self::new();
        if !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
            draft.name = id.to_string();
        }
        draft.kind = provider_kinds().iter().position(|(kind, _)| *kind == adapter).unwrap_or(0);
        draft.enabled = false;
        draft.paid = None;
        draft
    }

    pub fn new() -> Self {
        Self {
            name: String::new(),
            kind: 0,
            base_url: String::new(),
            health_model: String::new(),
            timeout_secs: 30,
            auth: 0,
            paid: None,
            enabled: false,
            key: String::new(),
            error: None,
        }
    }
}

/// 连接断开横幅（保留最后已知数据继续显示）
pub fn offline_banner(ui: &mut egui::Ui, label: &str, err: &str, last_age_secs: Option<u64>) {
    let id = ui.id().with("offline_error_expanded");
    let mut expanded = ui.data_mut(|d| d.get_temp::<bool>(id).unwrap_or(false));
    Frame::new()
        .fill(Color32::from_rgb(0xFF, 0xF7, 0xED))
        .stroke(Stroke::new(1.0, Color32::from_rgb(0xFD, 0xD9, 0xAE)))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(12, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                theme::dot(ui, theme::AMBER, 4.0);
                ui.label(RichText::new(label).strong().color(theme::TEXT));
                let summary = match last_age_secs {
                    Some(age) => i18n::tf("缓存数据 · 上次连接 {} 秒前", &[&age]),
                    None => i18n::t("尚未获取运行数据").to_string(),
                };
                ui.label(RichText::new(summary).small().color(theme::TEXT_MUTED));
                if ui.button(i18n::t("错误详情")).on_hover_text(err).clicked() {
                    expanded = !expanded;
                }
            });
            if expanded {
                ui.separator();
                ui.label(RichText::new(err).small().color(theme::RED));
            }
        });
    ui.data_mut(|d| d.insert_temp(id, expanded));
}

fn local_scope_error() -> String {
    ctl_text("本地配置目录或文件未确认，请检查两份 YAML 文件。",
             "Local configuration directory or files could not be verified; check both YAML files.").into()
}

fn regular_local_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(path) else { return false; };
    if !meta.file_type().is_file() || meta.file_type().is_symlink() { return false; }
    #[cfg(windows)] {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 { return false; }
    }
    true
}

#[derive(Default)]
struct LocalRows {
    enabled: HashMap<String, bool>,
    disabled: HashMap<String, Vec<String>>,
    keys: HashMap<String, Vec<KeyView>>,
}

// A private, per-editor, process-randomized change detector over all bytes
// of both files. No plaintext or digest is retained in UI rows or emitted
// in logs. Two independent keyed hashes plus lengths detect ordinary edits;
// not a cryptographic authenticity guarantee against a same-user adversary.
#[derive(Clone, Copy, PartialEq, Eq)]
struct LocalRevision { config: (usize,u64,u64), keys: (usize,u64,u64) }
struct LocalSnapshot { rows: LocalRows, revision: LocalRevision, layout_supported: bool }

fn local_revision_error() -> String {
    ctl_text("本地配置已变化，旧草稿作废；请重新选择后输入。","Local files changed; old draft discarded. Reselect before entering values.").into()
}

fn local_layout_error() -> String {
    ctl_text("本地 YAML 布局不支持安全定点编辑；当前仅可查看，请使用标准缩进块和列表。",
             "Local YAML layout cannot be safely edited; read-only. Use standard indented provider blocks and lists.").into()
}

// The targeted writer does not support every valid YAML layout. Verify its
// actual provider/field spans against the parsed document before enabling a
// local write; do not reinterpret inline lists, aliases, or sibling headers.
// The original text and parsed tree are from the same revision.
fn local_edit_layout_supported(bytes: &[u8], doc: &serde_yaml::Value, config: bool) -> bool {
    use crate::config_io::{split_lines, provider_block, find_field, list_range, parse_item};
    let Ok(text)=std::str::from_utf8(bytes) else { return false; };
    let lines=split_lines(text);
    let Some(provs)=doc.get("providers") else {
        return !lines.iter().any(|l| l.trim_end()=="providers:");
    };
    let Some(provs)=provs.as_mapping() else { return false; };
    if lines.iter().filter(|l| l.trim_end()=="providers:").count()!=1 { return false; }
    // Every provider, not just the selected one, must have an unambiguous
    // block. An adjacent annotated/inline header cannot be swallowed by it.
    for (name,row) in provs {
        let Some(name)=name.as_str() else { return false; };
        let Some((start,end))=provider_block(&lines,name) else { return false; };
        // Require plain provider headers for this conservative writer.
        if lines[start].trim_end()!=format!("  {name}:") { return false; }
        let isolated=format!("providers:\n{}\n",lines[start..end].join("\n"));
        let Ok(parsed)=serde_yaml::from_str::<serde_yaml::Value>(&isolated) else { return false; };
        let Some(one)=parsed.get("providers").and_then(|v|v.as_mapping()) else { return false; };
        if one.len()!=1 || parsed.get("providers").and_then(|v|v.get(name))!=Some(row) { return false; }
        if config {
            match (row.get("enabled"),find_field(&lines,start,end,4,"enabled")) {
                (None,None)=>(),
                (Some(value),Some(at))=>{
                    let Some(on)=value.as_bool() else { return false; };
                    // A plain boolean only; changing an anchor/alias/tag is
                    // not a line edit of a single independent field.
                    let Some(t)=lines[at].trim().strip_prefix("enabled:") else { return false; };
                    let literal=t.split('#').next().unwrap_or("").trim();
                    if literal!=(if on {"true"}else{"false"}) { return false; }
                }
                _=>return false,
            }
        }
        let field=if config {"disabled_keys"}else{"api_keys"};
        match (row.get(field),find_field(&lines,start,end,4,field)) {
            (None,None)=>(),
            (Some(value),Some(at))=>{
                let Some(seq)=value.as_sequence() else { return false; };
                // Only the canonical empty flow list is supported; the
                // local writer converts it to a block on insertion.
                if seq.is_empty() && lines[at].trim()==format!("{field}: []") { continue; }
                if lines[at].trim()!=format!("{field}:") { return false; }
                let Some((first,last))=list_range(&lines,at,end,6) else { return false; };
                if seq.len()!=last-first+1 { return false; }
                for (line,item) in lines[first..=last].iter().zip(seq) {
                    let parsed=parse_item(line);
                    if parsed.as_deref()!=item.as_str() || parsed.is_none() { return false; }
                }
            }
            _=>return false,
        }
    }
    true
}

fn read_local_snapshot(io: &ConfigIo, seeds: &[RandomState;2]) -> Result<LocalSnapshot,String> {
    const MAX_LOCAL_FILE_BYTES: u64=16*1024*1024;
    fn read(path: &Path) -> Result<Vec<u8>,String> {
        if !regular_local_file(path) { return Err(local_scope_error()); }
        let mut bytes=Vec::new();
        std::fs::File::open(path).map_err(|_|local_scope_error())?
            .take(MAX_LOCAL_FILE_BYTES+1).read_to_end(&mut bytes).map_err(|_|local_scope_error())?;
        if bytes.len() as u64>MAX_LOCAL_FILE_BYTES { return Err(local_scope_error()); }
        Ok(bytes)
    }
    // Parse and derive the revision from the same exact in-memory byte
    // buffers. Neither buffer survives this function.
    let config=read(&io.config_path())?;
    let parsed_config:serde_yaml::Value=serde_yaml::from_slice(&config).map_err(|_|local_scope_error())?;
    // Core resolves config.keys_file relative to config.yaml after environment
    // expansion. This editor is authorized only for the literal sibling
    // keys.yaml. Refuse unsupported pointers before reading even that file,
    // rather than silently editing credentials for the wrong source.
    if !parsed_config.is_mapping() || parsed_config.get("keys_file").is_some_and(|v|
        v.as_str().map(str::trim)!=Some("keys.yaml")) {
        return Err(ctl_text("连接文件不是默认 keys.yaml，本机编辑已暂停，以免读写错误凭据文件。",
            "Connection file is not the default keys.yaml. Local editing paused to avoid accessing the wrong credential file.").into());
    }
    let keys=read(&io.keys_path())?;
    let digest=|bytes: &[u8]| (bytes.len(),seeds[0].hash_one(bytes),seeds[1].hash_one(bytes));
    let revision=LocalRevision {config:digest(&config),keys:digest(&keys)};
    let parsed_keys=serde_yaml::from_slice(&keys).map_err(|_|local_scope_error())?;
    let rows=parse_local_rows(&parsed_config,&parsed_keys)?;
    let layout_supported=local_edit_layout_supported(&config,&parsed_config,true)
        && local_edit_layout_supported(&keys,&parsed_keys,false);
    Ok(LocalSnapshot {rows,revision,layout_supported})
}

fn parse_local_rows(config: &serde_yaml::Value, keys: &serde_yaml::Value) -> Result<LocalRows, String> {
    fn providers(v: &serde_yaml::Value) -> Result<Option<&serde_yaml::Mapping>, String> {
        if !v.is_mapping() { return Err(local_scope_error()); }
        v.get("providers").map(|p| p.as_mapping().ok_or_else(local_scope_error)).transpose()
    }
    fn strings(v: &serde_yaml::Value, field: &str) -> Result<Vec<String>, String> {
        let Some(v) = v.get(field) else { return Ok(Vec::new()); };
        v.as_sequence().ok_or_else(local_scope_error)?.iter()
            .map(|x| x.as_str().map(str::to_owned).ok_or_else(local_scope_error)).collect()
    }
    let mut out = LocalRows::default();
    if let Some(provs) = providers(config)? {
        for (name, row) in provs {
            let name = name.as_str().filter(|s| !s.is_empty()).ok_or_else(local_scope_error)?;
            if !row.is_mapping() { return Err(local_scope_error()); }
            let enabled = row.get("enabled").map(|v| v.as_bool().ok_or_else(local_scope_error)).transpose()?.unwrap_or(true);
            out.enabled.insert(name.to_owned(), enabled);
            out.disabled.insert(name.to_owned(), strings(row, "disabled_keys")?);
        }
    }
    if let Some(provs) = providers(keys)? {
        for (name, row) in provs {
            let name = name.as_str().filter(|s| !s.is_empty()).ok_or_else(local_scope_error)?;
            if !row.is_mapping() { return Err(local_scope_error()); }
            let mut seen = std::collections::HashSet::new();
            let mut values = Vec::new();
            for value in strings(row, "api_keys")? {
                let key_id = crate::config_io::key_fingerprint(&value);
                if value.is_empty() || !seen.insert(key_id.clone()) { return Err(local_scope_error()); }
                values.push(KeyView {
                    key_id,
                    masked: if value.chars().count() > 8 { format!("••••{}", value.chars().rev().take(4).collect::<Vec<_>>().into_iter().rev().collect::<String>()) } else { "••••".into() },
                    status: "pending_config".into(), ..Default::default()
                });
            }
            out.keys.insert(name.to_owned(), values);
        }
    }
    Ok(out)
}

fn local_editor(ui: &mut egui::Ui, kui: &mut KeysUi) {
    kui.maybe_reload();
    if !kui.local_editor_active() {
        kui.note_local(Err(local_scope_error()));
        return;
    }
    let rendered_revision=kui.local_revision;
    graphite_page(ui, |ui| {
        control_heading(ui, ctl_text("Key 管理 · 本机凭据", "Key management · local credentials"),
            ctl_text("在本页添加、更换、删除及启停，无需手改文件。", "Add, replace, delete or change local admission here. No manual file editing."), |ui| {
            if outline_button(ui, ctl_text("返回网关运行态", "Back to gateway runtime")).clicked() { kui.leave_local_editor(); }
        });
        let Some(dir) = kui.local_dir.clone() else { return; };
        ui.horizontal_wrapped(|ui| {
            ui.label(ctl_text("本机存储目标", "Local storage target"));
            ui.monospace(dir.display().to_string());
        });
        ui.label(ctl_text("本机保存不代表所选网关生效；验证、刷新模型与运行态启停请返回网关页。",
                         "Local saves do not confirm selected-gateway application; use the runtime view for validation, model refresh and live admission."));
        if let Some(error) = &kui.io_error { ui.colored_label(theme::RED,error); }
        let ready = kui.io_error.is_none() && rendered_revision.is_some();
        ui.horizontal_wrapped(|ui| {
            if ui.button(ctl_text("刷新本机凭据", "Reload local credentials")).clicked() { kui.reload(); }
            if ui.add_enabled(ready && !kui.prov_enabled.is_empty(), Button::new(ctl_text("＋ 添加 / 批量导入", "+ Add / batch import"))).clicked()
                && kui.begin_local_draft(rendered_revision) {
                // No alphabetical default: the operator explicitly selects
                // a local provider. Row-specific add already has local identity.
                kui.adding = Some(AddKey::default());
            }
            if ui.add_enabled(ready,Button::new(i18n::t("＋ 添加渠道"))).clicked() && kui.begin_local_draft(rendered_revision) { kui.add_provider=Some(AddProvider::new()); }
            let has_local_keys=kui.configured_keys.values().any(|keys|!keys.is_empty());
            if ui.add_enabled(rendered_revision.is_some() && has_local_keys,Button::new(ctl_text("导出本机脱敏信息","Export local redacted metadata"))).clicked() {
                let mut names=kui.configured_keys.keys().collect::<Vec<_>>();
                names.sort();
                let mut items=Vec::new();
                for name in names {
                    for key in &kui.configured_keys[name] {
                        items.push(crate::dialogs::KeyExportRow::from_local(name,key,
                            kui.key_disabled.get(name).map(|ids|ids.contains(&key.key_id))));
                    }
                }
                kui.exporting=Some(ExportState::new_local(items));
            }
        });
        let mut names: Vec<_> = kui.prov_enabled.keys().chain(kui.configured_keys.keys()).cloned().collect();
        names.sort(); names.dedup();
        egui::ScrollArea::vertical().show(ui,|ui| {
            for name in names {
                let enabled = kui.prov_enabled.get(&name).copied();
                let rows = kui.configured_keys.get(&name).cloned().unwrap_or_default();
                control_card(ui,|ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.strong(&name);
                        if let Some(mut on) = enabled {
                            if switch_sized(ui,&mut on,34.0,20.0,ready).changed() {
                                let result = kui.set_local_provider_enabled(rendered_revision,&name,on);
                                kui.reload();
                                kui.note_local(result.map(|_|ctl_text("本地启停配置已写入，生效未确认","Local enabled setting written; application unconfirmed").into()));
                            }
                            ui.label(if on {ctl_text("配置启用","Enabled in file")} else {ctl_text("配置停用","Disabled in file")});
                        } else {
                            ui.label(ctl_text("仅 keys.yaml 有记录；配置渠道未确认","Only keys.yaml entry; config provider unconfirmed"));
                        }
                        if ui.add_enabled(ready && enabled.is_some(),Button::new(ctl_text("编辑渠道","Edit provider"))).clicked() && kui.begin_local_draft(rendered_revision) {
                            kui.edit_provider=Some(crate::dialogs::ProviderEdit::new(name.clone(),Target::Config));
                        }
                        if ui.add_enabled(ready && enabled.is_some() && kui.configured_keys.contains_key(&name),Button::new(ctl_text("编辑连接地址","Edit connection URL"))).clicked() && kui.begin_local_draft(rendered_revision) {
                            kui.edit_provider=Some(crate::dialogs::ProviderEdit::new(name.clone(),Target::Keys));
                        }
                        if ui.add_enabled(ready && enabled.is_some(),Button::new(ctl_text("＋ 添加 / 导入","＋ Add / import"))).clicked() && kui.begin_local_draft(rendered_revision) {
                            kui.adding=Some(AddKey {provider:name.clone(),key:String::new(),tier_paid:false});
                        }
                    });
                    for k in rows {
                        ui.horizontal_wrapped(|ui| {
                            let masked=key_mask_for_display(&k.masked);
                            ui.monospace(&masked);
                            let configured_off=kui.key_disabled.get(&name).is_some_and(|ids| ids.contains(&k.key_id));
                            let mut local_on=!configured_off;
                            if switch_sized(ui,&mut local_on,34.0,20.0,ready && enabled.is_some()).changed() {
                                let result=kui.set_local_key_enabled(rendered_revision,&name,&k.key_id,local_on);
                                kui.reload();
                                kui.note_local(result.map(|_|ctl_text("本机密钥启停已保存，网关生效未确认","Local key admission saved; gateway application unconfirmed").into()));
                            }
                            ui.label(if enabled.is_none() { ctl_text("本机渠道未确认","Local provider unconfirmed") }
                                else if configured_off {ctl_text("本机密钥停用","Local key disabled")}
                                else {ctl_text("本机密钥未停用","Local key not disabled")})
                                .on_hover_text(ctl_text("本机密钥标记，独立于渠道启停及网关运行态。","Local key flag, independent of provider and runtime admission."));
                            if ui.add_enabled(ready && enabled.is_some(),Button::new(ctl_text("编辑 / 更换","Edit / replace"))).clicked() && kui.begin_local_draft(rendered_revision) {
                                // Unknown runtime admission is not permission to activate a replacement.
                                kui.editing=Some(EditKey {provider:name.clone(),key_id:k.key_id.clone(),masked:masked.clone(),
                                    draft:String::new(),keep_disabled:true});
                            }
                            if ui.add_enabled(ready && enabled.is_some(),Button::new(i18n::t("删除"))).clicked() && kui.begin_local_draft(rendered_revision) {
                                kui.delete_confirm=Some(DeleteKey {provider:name.clone(), key_id:k.key_id.clone(),masked});
                            }
                        });
                    }
                });
            }
        });
    });
}

#[cfg(test)]
mod configured_key_tests {
    use super::*;
    #[test]
    fn local_rows_are_file_only_masked_and_malformed_enabled_rejected() {
        let config=serde_yaml::from_str("providers:\n  local:\n    enabled: false\n    disabled_keys: [fingerprint]\n").unwrap();
        let keys=serde_yaml::from_str("providers:\n  local:\n    api_keys: [SYNTHETIC_1234]\n").unwrap();
        let rows=parse_local_rows(&config,&keys).unwrap();
        assert_eq!(rows.enabled.get("local"),Some(&false));
        assert_eq!(rows.keys["local"][0].masked,"••••1234");
        assert_eq!(rows.disabled["local"],["fingerprint"]);
        assert!(!rows.enabled.contains_key("remote"));
        let bad=serde_yaml::from_str("providers:\n  local:\n    enabled: invalid\n").unwrap();
        assert!(parse_local_rows(&bad,&keys).is_err());
        let bad=serde_yaml::from_str("providers:\n  local:\n    api_keys: [SYNTHETIC_1234, SYNTHETIC_1234]\n").unwrap();
        assert!(parse_local_rows(&config,&bad).is_err());
    }
    struct FileFixture(PathBuf);
    impl FileFixture {
        fn new() -> Self {
            static NEXT: std::sync::atomic::AtomicU64=std::sync::atomic::AtomicU64::new(1);
            let id=NEXT.fetch_add(1,std::sync::atomic::Ordering::Relaxed);
            let root=std::env::temp_dir().join(format!("harbor-key-scope-{}-{id}-{}",std::process::id(),chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)));
            std::fs::create_dir(&root).unwrap();
            std::fs::write(root.join("config.yaml"),"providers:\n  local-file-canary:\n    enabled: false\n").unwrap();
            std::fs::write(root.join("keys.yaml"),"providers:\n  local-file-canary:\n    api_keys:\n      - SYNTHETIC_1234\n").unwrap();
            Self(root)
        }
    }
    impl Drop for FileFixture { fn drop(&mut self) { let _=std::fs::remove_dir_all(&self.0); } }

    #[test]
    fn local_editor_rejects_nondefault_connection_pointer_without_writing() {
        let fixture=FileFixture::new();
        let config=fixture.0.join("config.yaml");
        let keys=fixture.0.join("keys.yaml");
        let original=std::fs::read(&keys).unwrap();
        let baseline="providers:\n  local-file-canary:\n    enabled: false\n";
        for pointer in ["other.yaml", "../outside.yaml", "${OTHER_KEYS}", "null", "''"] {
            let text=format!("keys_file: {pointer}\n{baseline}");
            std::fs::write(&config,&text).unwrap();
            let mut state=KeysUi {io:ConfigIo::new(fixture.0.clone()),..Default::default()};
            assert!(state.enter_local_editor().is_err(),"{pointer}");
            assert!(!state.local_editor_active());
            assert!(state.prepare_local_write(None).is_err());
            assert_eq!(std::fs::read_to_string(&config).unwrap(),text);
            assert_eq!(std::fs::read(&keys).unwrap(),original);
            assert_eq!(std::fs::read_dir(&fixture.0).unwrap().count(),2);
        }
        std::fs::write(&config,format!("keys_file: keys.yaml\n{baseline}")).unwrap();
        let mut state=KeysUi {io:ConfigIo::new(fixture.0.clone()),..Default::default()};
        state.enter_local_editor().unwrap();
        let revision=state.local_revision;
        let changed=format!("keys_file: other.yaml\n{baseline}");
        std::fs::write(&config,&changed).unwrap();
        assert!(state.set_local_provider_enabled(revision,"local-file-canary",true).is_err());
        assert_eq!(std::fs::read_to_string(&config).unwrap(),changed);
        assert_eq!(std::fs::read(&keys).unwrap(),original);
    }

    #[test]
    fn local_key_gate_uses_verified_fingerprint_and_never_changes_credential_or_foreign_scope() {
        let a=FileFixture::new(); let b=FileFixture::new();
        let mut state=KeysUi {io:ConfigIo::new(a.0.clone()),..Default::default()};
        let key=crate::config_io::key_fingerprint("SYNTHETIC_1234");
        let keys=std::fs::read(a.0.join("keys.yaml")).unwrap();
        let foreign=std::fs::read(b.0.join("config.yaml")).unwrap();
        state.enter_local_editor().unwrap();
        let rendered=state.local_revision;
        assert!(state.set_local_key_enabled(rendered,"unknown-provider",&key,false).is_err());
        assert!(state.set_local_key_enabled(rendered,"local-file-canary","unknown-key",false).is_err());
        assert_eq!(std::fs::read_dir(&a.0).unwrap().count(),2);
        assert_eq!(state.set_local_key_enabled(rendered,"local-file-canary",&key,false),Ok(()));
        state.reload();
        assert_eq!(state.key_disabled["local-file-canary"],[key.clone()]);
        assert_eq!(std::fs::read(a.0.join("keys.yaml")).unwrap(),keys);
        assert!(state.set_local_key_enabled(rendered,"local-file-canary",&key,true).is_err(),"stale revision");
        assert_eq!(state.set_local_key_enabled(state.local_revision,"local-file-canary",&key,true),Ok(()));
        state.reload();
        assert!(state.key_disabled["local-file-canary"].is_empty());
        assert!(!state.prov_enabled["local-file-canary"],"key gate cannot enable provider");
        state.io=ConfigIo::new(b.0.clone());
        assert!(state.set_local_key_enabled(state.local_revision,"local-file-canary",&key,false).is_err());
        assert_eq!(std::fs::read(b.0.join("config.yaml")).unwrap(),foreign);
        assert_eq!(std::fs::read(a.0.join("keys.yaml")).unwrap(),keys);
    }

    #[test]
    fn explicit_file_scope_rejects_changed_dir_and_unsafe_temp_without_writing_other_fixture() {
        let a=FileFixture::new(); let b=FileFixture::new();
        let mut state=KeysUi {io:ConfigIo::new(a.0.clone()),..Default::default()};
        let before_b=std::fs::read(b.0.join("config.yaml")).unwrap();
        assert!(state.prepare_local_write(None).is_err());
        state.enter_local_editor().unwrap();
        let io=state.prepare_local_write(state.local_revision).unwrap();
        io.mutate(Target::Config,"local-file-canary",|e|e.set_scalar("enabled","true")).unwrap();
        state.reload();
        assert_eq!(state.prov_enabled["local-file-canary"],true);
        std::fs::write(a.0.join("keys.yaml.tmp"),b"canary").unwrap();
        assert!(state.prepare_local_write(state.local_revision).is_err());
        std::fs::remove_file(a.0.join("keys.yaml.tmp")).unwrap();
        state.io=ConfigIo::new(b.0.clone());
        assert!(state.prepare_local_write(state.local_revision).is_err());
        assert_eq!(std::fs::read(b.0.join("config.yaml")).unwrap(),before_b);
    }

    #[test]
    fn annotated_adjacent_provider_rejects_toggle_without_any_file_write() {
        let fixture=FileFixture::new();
        let config="providers:\n  local-file-canary:\n    base_url: https://a.invalid/v1\n  adjacent: # boundary\n    enabled: true\n";
        std::fs::write(fixture.0.join("config.yaml"),config).unwrap();
        let keys=std::fs::read(fixture.0.join("keys.yaml")).unwrap();
        let mut state=KeysUi {io:ConfigIo::new(fixture.0.clone()),..Default::default()};
        state.enter_local_editor().unwrap();
        assert!(state.io_error.is_some());
        assert!(state.set_local_provider_enabled(state.local_revision,"local-file-canary",false).is_err());
        assert_eq!(std::fs::read(fixture.0.join("config.yaml")).unwrap(),config.as_bytes());
        assert_eq!(std::fs::read(fixture.0.join("keys.yaml")).unwrap(),keys);
        assert!(state.io.read_enabled().unwrap()["adjacent"]);
        assert_eq!(std::fs::read_dir(&fixture.0).unwrap().count(),2);
    }

    #[test]
    fn stale_rendered_provider_revision_and_periodic_reload_reject_same_name_edits() {
        let fixture=FileFixture::new();
        let mut state=KeysUi {io:ConfigIo::new(fixture.0.clone()),..Default::default()};
        state.enter_local_editor().unwrap();
        let rendered=state.local_revision;
        std::fs::write(fixture.0.join("config.yaml"),"providers:\n  local-file-canary:\n    enabled: false\n    base_url: https://example.invalid/new\n").unwrap();
        let changed=std::fs::read(fixture.0.join("config.yaml")).unwrap();
        assert!(state.prepare_local_write(rendered).is_err());
        assert_eq!(std::fs::read(fixture.0.join("config.yaml")).unwrap(),changed);
        assert!(state.begin_local_draft(state.local_revision));
        state.adding=Some(AddKey {provider:"local-file-canary".into(),key:"SYNTHETIC_PENDING".into(),tier_paid:false});
        std::fs::write(fixture.0.join("keys.yaml"),"providers:\n  local-file-canary:\n    api_keys: [SYNTHETIC_4321]\n").unwrap();
        state.reload();
        assert!(state.adding.is_none() && !state.has_local_draft());
        assert!(state.take_local_notice().unwrap().is_err());
    }

    #[test]
    fn runtime_render_never_reads_or_merges_local_file_and_editor_has_no_runtime_rows() {
        let fixture=FileFixture::new();
        let mut state=KeysUi {io:ConfigIo::new(fixture.0.clone()),..Default::default()};
        let snap=Snapshot {providers:vec![ProviderView {name:"remote-runtime-canary".into(),..Default::default()}],..Default::default()};
        let (cmd,cmd_rx)=std::sync::mpsc::channel();
        let (act,act_rx)=std::sync::mpsc::channel();
        let (ex,_ex_rx)=std::sync::mpsc::channel();
        let (copy,_copy_rx)=std::sync::mpsc::channel();
        let (detail,_detail_rx)=std::sync::mpsc::channel();
        let (picker,picker_rx)=std::sync::mpsc::channel();
        let ctx=egui::Context::default();
        let input=|| egui::RawInput {screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1200.0,900.0))),..Default::default()};
        fn has(s:&egui::Shape,n:&str)->bool {match s {egui::Shape::Text(t)=>t.galley.text().contains(n),egui::Shape::Vec(xs)=>xs.iter().any(|x|has(x,n)),_=>false}}
        let before=ctx.run_ui(input(),|ui|show(ui,&snap,"",true,&cmd,&act,&ex,&copy,&detail,&picker,&mut state));
        assert!(before.shapes.iter().any(|s|has(&s.shape,"remote-runtime-canary")));
        assert!(!before.shapes.iter().any(|s|has(&s.shape,"local-file-canary")));
        assert!(state.loaded_at.is_none() && state.configured_keys.is_empty());
        state.enter_local_editor().unwrap();
        let after=ctx.run_ui(input(),|ui|show(ui,&snap,"",true,&cmd,&act,&ex,&copy,&detail,&picker,&mut state));
        assert!(after.shapes.iter().any(|s|has(&s.shape,"local-file-canary")));
        assert!(after.shapes.iter().any(|s|has(&s.shape,ctl_text("＋ 添加 / 批量导入","+ Add / batch import"))));
        assert!(after.shapes.iter().any(|s|has(&s.shape,ctl_text("编辑 / 更换","Edit / replace"))));
        assert!(after.shapes.iter().any(|s|has(&s.shape,ctl_text("导出本机脱敏信息","Export local redacted metadata"))));
        assert!(!after.shapes.iter().any(|s|has(&s.shape,"SYNTHETIC_1234")));
        assert!(!after.shapes.iter().any(|s|has(&s.shape,"remote-runtime-canary")));
        assert!(!state.key_runtime_accessible);
        open_picker(&mut state,"","remote-runtime-canary",&picker);
        assert!(state.picker.is_none());
        assert!(cmd_rx.try_recv().is_err() && act_rx.try_recv().is_err() && picker_rx.try_recv().is_err());
    }

    #[test]
    fn runtime_visible_add_actions_open_exact_local_drafts_without_mutation() {
        use crate::dashboard_page::compact_layout_test_support as layout;
        use egui::{Event,Pos2,Rect,Vec2,PointerButton,Modifiers};
        for (width,height) in [(1600.0,1000.0),(900.0,560.0)] {
            for provider in [true,false] {
                let fixture=FileFixture::new();
                // Different local and runtime identities, with two local providers.
                std::fs::write(fixture.0.join("config.yaml"),"providers:\n  local-file-canary:\n    enabled: false\n  second-local-canary:\n    enabled: false\n").unwrap();
                let cfg=std::fs::read(fixture.0.join("config.yaml")).unwrap();
                let keys=std::fs::read(fixture.0.join("keys.yaml")).unwrap();
                let mut state=KeysUi {io:ConfigIo::new(fixture.0.clone()),..Default::default()};
                let runtime=Snapshot {ok:true,providers:vec![ProviderView {name:"remote-runtime-canary".into(),..Default::default()}],..Default::default()};
                let (cmd,cmd_rx)=std::sync::mpsc::channel();
                let (act,act_rx)=std::sync::mpsc::channel();
                let (ex,ex_rx)=std::sync::mpsc::channel();
                let (copy,copy_rx)=std::sync::mpsc::channel();
                let (detail,detail_rx)=std::sync::mpsc::channel();
                let (picker,picker_rx)=std::sync::mpsc::channel();
                let ctx=egui::Context::default();
                crate::theme::apply_light(&ctx);
                crate::theme::set_graphite(&ctx,true);
                let render=|state:&mut KeysUi,events|ctx.run_ui(egui::RawInput{
                    screen_rect:Some(Rect::from_min_size(Pos2::ZERO,Vec2::new(width,height))),
                    events,..Default::default()
                },|ui|{
                    show(ui,&runtime,"fixture-only",true,&cmd,&act,&ex,&copy,&detail,&picker,state);
                    crate::dialogs::show(&ctx,&runtime,"fixture-only",&cmd,&act,&ex,&picker,state);
                });
                render(&mut state,Vec::new());
                let before=render(&mut state,Vec::new());
                assert!(!state.local_editor_active() && state.loaded_at.is_none());
                let add_provider=layout::text(&before.shapes,ctl_text("＋ 添加渠道（本机）","+ Add provider (local)"));
                let add_key=layout::text(&before.shapes,ctl_text("＋ 添加密钥（本机）","+ Add keys (local)"));
                assert!(!add_provider.intersects(add_key));
                let target=if provider {add_provider.center()} else {add_key.center()};
                let pointer=|pressed|Event::PointerButton{pos:target,pressed,button:PointerButton::Primary,modifiers:Modifiers::NONE};
                render(&mut state,vec![Event::PointerMoved(target),pointer(true)]);
                render(&mut state,vec![pointer(false)]);
                assert!(state.local_editor_active()&&state.has_local_draft());
                assert!(!state.key_runtime_accessible);
                assert!(!state.prov_enabled.contains_key("remote-runtime-canary"));
                assert_eq!(state.prov_enabled.len(),2);
                let modal=render(&mut state,Vec::new());
                if provider {
                    let draft=state.add_provider.as_ref().expect("canonical provider draft");
                    assert!(draft.name.is_empty()&&draft.key.is_empty()&&!draft.enabled&&draft.paid.is_none());
                    assert!(state.adding.is_none());
                    layout::text(&modal.shapes,i18n::t("添加渠道"));
                } else {
                    let draft=state.adding.as_ref().expect("canonical key draft");
                    assert!(draft.provider.is_empty()&&draft.key.is_empty(),"explicit local selection required");
                    assert!(state.add_provider.is_none());
                    layout::text(&modal.shapes,ctl_text("选择本机渠道","Select local provider"));
                }
                let esc=|pressed|Event::Key{key:egui::Key::Escape,physical_key:None,pressed,repeat:false,modifiers:Modifiers::NONE};
                render(&mut state,vec![esc(true),esc(false)]);
                assert!(state.local_editor_active()&&!state.has_local_draft());
                assert!(state.add_provider.is_none()&&state.adding.is_none());
                assert_eq!(std::fs::read(fixture.0.join("config.yaml")).unwrap(),cfg);
                assert_eq!(std::fs::read(fixture.0.join("keys.yaml")).unwrap(),keys);
                assert_eq!(std::fs::read_dir(&fixture.0).unwrap().count(),2);
                assert!(cmd_rx.try_recv().is_err()&&act_rx.try_recv().is_err()&&ex_rx.try_recv().is_err()
                    &&copy_rx.try_recv().is_err()&&detail_rx.try_recv().is_err()&&picker_rx.try_recv().is_err());
            }
        }
    }

    #[test]
    fn leaving_explicit_scope_discards_sensitive_drafts_and_local_rows() {
        let mut kui=KeysUi::default();
        kui.local_dir=Some(PathBuf::from("fixture"));
        kui.adding=Some(AddKey {provider:"p".into(),key:"SYNTHETIC".into(),tier_paid:false});
        kui.prov_enabled.insert("p".into(),true);
        kui.leave_local_editor();
        assert!(!kui.local_editor_active() && kui.adding.is_none() && kui.prov_enabled.is_empty());
        assert!(kui.prepare_local_write(None).is_err());
    }
}

#[allow(clippy::too_many_arguments)]
pub fn show(
    ui: &mut egui::Ui,
    snap: &Snapshot,
    base: &str,
    runtime_accessible: bool,
    cmd_tx: &Sender<Cmd>,
    act_tx: &Sender<Result<String, String>>,
    _export_tx: &Sender<Result<String, String>>,
    _copy_tx: &Sender<String>,
    _detail_tx: &Sender<Result<Value, String>>,
    picker_tx: &Sender<PickerMsg>,
    kui: &mut KeysUi,
) {
    if kui.local_editor_active() {
        kui.close_quota_scope();
        kui.key_runtime_accessible=false;
        local_editor(ui,kui);
        return;
    }
    let palette = theme::graphite::palette(ui.ctx());
    kui.key_runtime_accessible = runtime_accessible;
    let origin=(runtime_accessible && snap.ok).then(||base.to_string());
    if kui.quota_origin!=origin {
        kui.close_quota_scope();
        kui.quota_origin=origin;
    }
    // Selected gateway only; never read or merge local files into runtime rows.
    let mut all: Vec<ProviderView> = snap.providers.clone();
    all.sort_by(|a, b| a.name.cmp(&b.name));

    // 过滤：状态 + 搜索（provider 名或 key 掩码）
    let q = kui.search.trim().to_lowercase();
    let visible: Vec<(&ProviderView, Vec<&KeyView>)> = all
        .iter()
        .filter(|p| provider_matches(p, kui.filter))
        .map(|p| {
            let keys: Vec<&KeyView> = if q.is_empty() || p.name.to_lowercase().contains(&q) {
                p.keys.iter().collect()
            } else {
                p.keys
                    .iter()
                    .filter(|k| key_mask_for_display(&k.masked).to_lowercase().contains(&q))
                    .collect()
            };
            (p, keys)
        })
        .filter(|(p, keys)| q.is_empty() || !keys.is_empty() || p.name.to_lowercase().contains(&q))
        .collect();
    // Revalidate on every management snapshot, including duplicate identity
    // hidden by filters, and retire the modal if its row disappears.
    if let Some(target)=kui.quota.target().cloned() {
        let still_visible=visible.iter().any(|(p,keys)|p.name==target.provider() &&
            keys.iter().any(|k|k.key_id==target.fingerprint()));
        if !still_visible || !kui.quota_target_current(snap,&target) {kui.quota.close();}
    }
    let n_prov = visible.len();
    let n_keys: usize = visible.iter().map(|(_, ks)| ks.len()).sum();

    graphite_page(ui, |ui| {
    let compact=ui.ctx().viewport_rect().height()<700.0;
    Frame::new()
        .inner_margin(Margin { left: crate::widgets::page_margin_x(ui), right: crate::widgets::page_margin_x(ui), top: if compact {8}else{14}, bottom: if compact {10}else{20}, ..Default::default() })
        .show(ui, |ui| {
            if compact {
                let spacing=ui.spacing_mut();
                spacing.item_spacing.y=3.0;
                spacing.interact_size.y=22.0;
                spacing.button_padding.y=2.0;
            }
            // Outer page scroll remains available; dense rows have their own native scrollbar.
            let scroll_source=key_scroll_source(ui,compact);
            egui::ScrollArea::vertical().scroll_source(scroll_source)
                .scroll_bar_visibility(ScrollBarVisibility::AlwaysVisible)
                .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(ctl_text("Key 管理","Key management"))
                        .size(if compact {20.0}else{22.0}).strong().color(palette.text));
                    let scope=ctl_text("所选网关运行态 · 凭据在本机管理", "Selected gateway runtime · credentials managed locally");
                    ui.label(RichText::new(if compact {ctl_text("网关运行态","Gateway runtime")}else{scope})
                        .small().color(palette.text_muted)).on_hover_text(scope);
                    if outline_button(ui,ctl_text("＋ 添加渠道（本机）","+ Add provider (local)")).clicked() {
                        kui.open_runtime_local_add(true);
                    }
                    if outline_button(ui,ctl_text("＋ 添加密钥（本机）","+ Add keys (local)")).clicked() {
                        kui.open_runtime_local_add(false);
                    }
                    if outline_button(ui,ctl_text("管理本机凭据","Manage local credentials")).clicked() {
                        if let Err(e)=kui.enter_local_editor() { kui.note_local(Err(e)); }
                    }
                });
                ui.add_space(if compact {2.0}else{8.0});
                if kui.local_editor_active() { return; }
                ui.horizontal_wrapped(|ui| {
                    ui.menu_button(ctl_text("批量与导出", "Batch and export"), |ui| {
                    let busy = kui.batch_check.as_ref().is_some_and(|flag|
                        flag.load(std::sync::atomic::Ordering::Acquire));
                    let has_live_keys = visible.iter().any(|(_, keys)| keys.iter()
                        .any(|k| !k.key_id.is_empty() && k.status != "pending_config"));
                    if ui.add_enabled_ui(runtime_accessible && !busy && has_live_keys, |ui| outline_button(ui, i18n::t("检查全部"))).inner.clicked() {
                        ui.close();
                        let items: Vec<_> = visible.iter().flat_map(|(p, keys)| keys.iter()
                            .filter(|k| !k.key_id.is_empty() && k.status != "pending_config")
                            .map(move |k| (p.name.clone(), k.key_id.clone()))).collect();
                        let flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
                        kui.batch_check = Some(flag.clone());
                        let base = base.to_string();
                        let act = act_tx.clone();
                        let cmd = cmd_tx.clone();
                        let ctx = ui.ctx().clone();
                        let worker_flag = flag.clone();
                        if let Err(e) = std::thread::Builder::new().spawn(move || {
                            struct Finish(std::sync::Arc<std::sync::atomic::AtomicBool>, egui::Context);
                            impl Drop for Finish {
                                fn drop(&mut self) {
                                    self.0.store(false, std::sync::atomic::Ordering::Release);
                                    self.1.request_repaint();
                                }
                            }
                            let _finish = Finish(worker_flag, ctx);
                            let total = items.len();
                            let mut ok = 0usize;
                            for (p, k) in items {
                                let path = format!("/admin/providers/{}/keys/{}/validate",
                                    crate::gateway::enc_segment(&p), crate::gateway::enc_segment(&k));
                                if crate::gateway::post_url(&base, &path).is_ok() { ok += 1; }
                            }
                            let msg = i18n::tf("批量验证请求：{} 成功 / {} 失败", &[&ok, &(total-ok)]);
                            let _ = act.send(if ok == total { Ok(msg) } else { Err(msg) });
                            let _ = cmd.send(Cmd::Refresh);
                        }) {
                            flag.store(false, std::sync::atomic::Ordering::Release);
                            let _ = act_tx.send(Err(e.to_string()));
                        }
                    }
                    if busy {
                        ui.spinner();
                        ui.label(i18n::t("正在批量验证…"));
                    }
                    if ui.add_enabled_ui(n_keys > 0, |ui| outline_button(ui, ctl_text("导出脱敏信息", "Export redacted metadata"))).inner.clicked() {
                        ui.close();
                        let items = visible.iter().flat_map(|(p, keys)|
                            keys.iter().map(move |k| crate::dialogs::KeyExportRow::from_snapshot(p, k))).collect();
                        kui.exporting = Some(ExportState::new(items));
                    }
                    });
                    let local_dir=format!("{}: {}",ctl_text("本机凭据存储目标","Local credential storage target"),kui.io.dir().display());
                    if compact {
                        ui.label(RichText::new(ctl_text("本地文件目录","Local file directory")).small().color(palette.text_muted))
                            .on_hover_text(&local_dir);
                    } else {
                        ui.label(RichText::new(&local_dir).monospace().size(10.5).color(palette.text_muted));
                    }
                    if !runtime_accessible {
                        let full=ctl_text("运行态未连接，当前值仅供参考", "Runtime not connected; shown values are for reference.");
                        ui.label(RichText::new(if compact{ctl_text("离线快照，仅供参考","Offline snapshot · reference only")}else{full})
                            .small().color(palette.amber)).on_hover_text(full);
                    }
                });
                ui.add_space(if compact {3.0}else{10.0});

                // ── 读写出错：不吞，摆在页顶 ──
                if let Some(err) = kui.io_error.clone() {
                    Frame::new()
                        .fill(palette.card)
                        .stroke(Stroke::new(1.0, palette.red.gamma_multiply(0.65)))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::symmetric(12, 8))
                        .show(ui, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                theme::dot(ui, palette.red, 4.0);
                                ui.label(
                                    RichText::new(i18n::tf("配置文件读写失败：{}", &[&err]))
                                        .small()
                                        .color(palette.red),
                                );
                                if ui
                                    .add(
                                        Button::new(RichText::new(i18n::t("关闭")).small().color(palette.text_muted))
                                            .fill(Color32::TRANSPARENT)
                                            .stroke(Stroke::NONE),
                                    )
                                    .clicked()
                                {
                                    kui.io_error = None;
                                }
                            });
                        });
                    ui.add_space(8.0);
                }

                // ── 筛选行 ──
                workbench_card(ui, compact, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.add_sized([ui.available_width().min(if compact {155.0}else{240.0}), if compact{22.0}else{30.0}], egui::TextEdit::singleline(&mut kui.search).hint_text(i18n::t("筛选提供方或密钥…")));
                    ui.add_space(if compact{2.0}else{6.0});
                    kui.filter = segmented_flat(ui, &[i18n::t("全部"), i18n::t("健康"), i18n::t("有问题"), i18n::t("已禁用")], kui.filter);
                    // 视图模式切换：分组（渠道分区卡）/ 列表（平铺表格）。切换即落盘偏好。
                    ui.add_space(if compact{2.0}else{6.0});
                    Frame::new()
                        .stroke(Stroke::new(1.0_f32, palette.border))
                        .corner_radius(CornerRadius::same(12))
                        .inner_margin(Margin::symmetric(3, if compact{1}else{3}))
                        .show(ui, |ui| {
                            let idx = if kui.list_mode { 1 } else { 0 };
                            let picked = segmented_flat(ui, &[i18n::t("分组"), i18n::t("列表")], idx);
                            let want_list = picked == 1;
                            if want_list != kui.list_mode {
                                kui.quota.close();
                                kui.list_mode = want_list;
                                if let Err(e) = crate::kernel::store::settings::save_keys_list_mode(want_list) {
                                    kui.io_error = Some(e.to_string());
                                }
                            }
                        });
                    ui.label(
                        RichText::new(format!("{} {n_prov} · {} {n_keys}",ctl_text("显示渠道","Visible providers"),
                            ctl_text("已返回密钥条目","Returned key rows")))
                            .small()
                            .color(palette.text_muted),
                    );
                });
                });
                ui.add_space(if compact{4.0}else{10.0});

                // ── 视图：分组（渠道分区）或列表（全渠道平铺表格）──
                if kui.list_mode && ui.available_width() >= 670.0 {
                    if ui.available_width()<NARROW_KEY_TABLE_MIN {
                        // All ten default columns remain reachable on a
                        // narrower content pane; the horizontal scrollbar
                        // is separate from the existing sticky vertical body.
                        egui::ScrollArea::horizontal().id_salt("keys-table-horizontal")
                            .scroll_source(key_scroll_source(ui,compact)).auto_shrink([false,true])
                            .scroll_bar_visibility(ScrollBarVisibility::AlwaysVisible)
                            .show(ui,|ui|{
                                ui.set_width(NARROW_KEY_TABLE_MIN);
                                keys_table(ui,&visible,base,cmd_tx,act_tx,picker_tx,kui,14.0);
                            });
                    }else{
                        keys_table(ui,&visible,base,cmd_tx,act_tx,picker_tx,kui,0.0);
                    }
                } else if n_prov == 0 {
                    ui.add_space(30.0);
                    ui.label(RichText::new(i18n::t("没有匹配的提供方")).color(palette.text_muted));
                } else if !kui.list_mode {
                    runtime_workspace(ui,snap,&visible,base,cmd_tx,act_tx,picker_tx,kui,compact);
                } else {
                    // Preserve the legacy compact grouped fallback for flat
                    // list preference in an exceptionally narrow window.
                    for (p, keys) in &visible {
                        provider_section(ui, p, keys, base, cmd_tx, act_tx, picker_tx, kui);
                        ui.add_space(14.0);
                    }
                }
            });
        });
    });
}

/// 打开「刷新模型」弹窗：后台跑渠道刷新 + 拉取该渠道模型清单，结果经 picker_tx 回传。
pub fn open_picker(kui: &mut KeysUi, base: &str, name: &str, picker_tx: &Sender<PickerMsg>) {
    if kui.local_editor_active() || kui.picker.is_some() || kui.picker_applying { return; }
    static NEXT_REQUEST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let request_id = NEXT_REQUEST.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    kui.picker = Some(ModelPicker {
        provider: name.to_string(),
        request_id,
        loading: true,
        err: None,
        note: String::new(),
        search: String::new(),
        rows: Vec::new(),
    });
    let b = base.to_string();
    let pname = name.to_string();
    let ptx = picker_tx.clone();
    std::thread::spawn(move || {
        let r = crate::gateway::refresh_provider_models(&b, &pname);
        let _ = ptx.send(PickerMsg::Rows(request_id, r));
    });
}


fn provider_tone(p:&ProviderView,palette:theme::graphite::Palette)->Color32 {
    match p.computed_status.as_str() {
        "healthy"=>palette.green,
        "degraded"=>palette.amber,
        "exhausted"|"unhealthy"=>palette.red,
        _=>palette.text_muted,
    }
}

#[allow(clippy::too_many_arguments)]
fn provider_actions(
    ui:&mut egui::Ui,p:&ProviderView,base:&str,cmd_tx:&Sender<Cmd>,
    act_tx:&Sender<Result<String,String>>,picker_tx:&Sender<PickerMsg>,kui:&mut KeysUi,
) {
    let palette=theme::graphite::palette(ui.ctx());
    let (provider_status,_)=theme::provider_status_meta(&p.computed_status);
    let provider_color=provider_tone(p,palette);
    let runtime_accessible = kui.key_runtime_accessible;
    if ui
        .add_enabled(runtime_accessible,
            Button::new(RichText::new(i18n::t("刷新模型")).small().color(palette.text_muted))
                .fill(Color32::TRANSPARENT)
                .stroke(Stroke::new(1.0_f32, palette.border)),
        )
        .on_hover_text(i18n::t("刷新该渠道的模型清单，并多选要启用的模型"))
        .on_disabled_hover_text(ctl_text("网关未连接，不能刷新模型", "Gateway disconnected; cannot refresh models."))
        .clicked()
    {
        open_picker(kui, base, &p.name, picker_tx);
    }
    ui.menu_button("···", |ui| {
        if ui.add_enabled(runtime_accessible, Button::new(i18n::t("测试连通性"))).clicked() {
            ui.close();
            let b = base.to_string();
            let name = p.name.clone();
            let act = act_tx.clone();
            let cmd = cmd_tx.clone();
            std::thread::spawn(move || {
                let r =
                    crate::gateway::post_url(&b, &format!("/admin/providers/{}/test",crate::gateway::enc_segment(&name)))
                        .map(|body| i18n::tf("测试 {}：{}", &[&name, &brief(&body)]));
                let _ = act.send(r);
                let _ = cmd.send(Cmd::Refresh);
            });
        }
        ui.separator();
        ui.label(
            RichText::new(i18n::tf("状态：{} · 延迟 {}", &[&provider_status, &fmt_latency(p.latency_ms)]))
                .small()
                .color(provider_color),
        );
        if let Some(err) = &p.last_error {
            ui.label(RichText::new(short(err, 80)).small().color(palette.red));
        }
    });
}

// Resolve against the currently filtered snapshot, rather than retaining a
// stale DTO or choosing by a possibly colliding four-character display mask.
fn workspace_provider_index(kui:&mut KeysUi, visible:&[(&ProviderView,Vec<&KeyView>)])->usize {
    let selected=kui.workspace_provider.as_deref()
        .and_then(|name|visible.iter().position(|(p,_)|p.name==name)).unwrap_or(0);
    let Some((p,_))=visible.get(selected) else {
        kui.quota.close();
        kui.workspace_provider=None; kui.workspace_key=None; return 0;
    };
    if kui.workspace_provider.as_deref()!=Some(p.name.as_str()) {
        kui.quota.close();
        kui.workspace_provider=Some(p.name.clone()); kui.workspace_key=None;
    }
    selected
}

fn workspace_unique_key(keys:&[&KeyView], id:&str)->bool {
    !id.is_empty() && keys.iter().filter(|k|k.key_id==id).count()==1
}

fn workspace_current_key<'a>(kui:&mut KeysUi,keys:&[&'a KeyView])->Option<&'a KeyView> {
    let mut counts=HashMap::<&str,usize>::new();
    for k in keys { if !k.key_id.is_empty() { *counts.entry(k.key_id.as_str()).or_default()+=1; } }
    let usable=|k:&KeyView|counts.get(k.key_id.as_str())==Some(&1);
    let selected=kui.workspace_key.as_deref()
        .and_then(|id|keys.iter().copied().find(|k|k.key_id==id&&usable(k)));
    let current=selected.or_else(||keys.iter().copied().find(|k|usable(k)));
    let next=current.map(|k|k.key_id.clone());
    if kui.workspace_key!=next {kui.quota.close();}
    kui.workspace_key=next;
    current
}

// Tighten only the short-window runtime cards; local file mode and shared
// control_card users retain their own spacing.
fn workbench_card(ui:&mut egui::Ui,compact:bool,add:impl FnOnce(&mut egui::Ui)) {
    let p=theme::graphite::palette(ui.ctx());
    Frame::new().fill(p.card).stroke(Stroke::new(1.0,p.border))
        .corner_radius(CornerRadius::same(8)).inner_margin(Margin::symmetric(8,if compact{4}else{6}))
        .show(ui,|ui| {ui.set_width(ui.available_width());add(ui);});
}

// Compact bodies are bounded by their actual start in the clipped viewport,
// not the unbounded available_height inside the outer ScrollArea. Round the
// cap down to whole row pitches so the initial and final views fit rows.
fn compact_body_height(ui:&egui::Ui,row_height:f32,count:usize,reserve:f32)->f32 {
    let pitch=row_height+ui.spacing().item_spacing.y;
    let budget=(ui.clip_rect().bottom()-ui.cursor().top()-reserve).max(pitch);
    pitch*(budget/pitch).floor().max(1.0).min(count as f32)
}

// At intermediate wheel/drag offsets a boundary may intersect a row. Do
// not expose a clipped mask/action/partial quota as if it were a complete
// evidence row. The allocated row still contributes to scrolling.
fn whole_row_visible(rect:egui::Rect,clip:egui::Rect)->bool {
    rect.top()>=clip.top()-0.5 && rect.bottom()<=clip.bottom()+0.5
}
// Compact Windows data grids have interactive row controls. Real RawInput
// revealed that a content-pan background won the hit test even while the
// exact visible control reported pointer-down. On mouse-only contexts keep
// wheel and draggable scrollbars, not a competing content drag target.
// A context with an observed touch device keeps native content panning.
fn key_scroll_source(ui:&egui::Ui,compact:bool)->egui::containers::scroll_area::ScrollSource {
    use egui::containers::scroll_area::ScrollSource;
    if compact&&!ui.input(|i|i.has_touch_screen()) {ScrollSource::SCROLL_BAR|ScrollSource::MOUSE_WHEEL}
    else {ScrollSource::ALL}
}

// Synthetic-only diagnostics for failing actual-pointer regressions. No
// production logs, config values, provider secrets or real fingerprints.
#[cfg(test)]
fn log_virtual_key_hit(ui:&egui::Ui,k:&KeyView,kind:&str,r:&egui::Response) {
    if !matches!(k.key_id.as_str(),"fp-dense-14"|"fp-dense-020") {return;}
    ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new(("key-hit-probe",kind,&k.key_id)),r.interact_rect));
    if !ui.input(|i|i.pointer.any_pressed()||i.pointer.any_released()) {return;}
    let (clicked,dragged)=ui.ctx().interaction_snapshot(|s|(s.clicked,s.dragged));
    eprintln!("key-hit fixture={} kind={} widget={:?} rect={:?} interact={:?} ui_clip={:?} pointer={:?} hovered={} contains={} down={} clicked={} hit={:?} drag={:?}",
        k.key_id,kind,r.id,r.rect,r.interact_rect,ui.clip_rect(),ui.ctx().pointer_interact_pos(),
        r.hovered(),r.contains_pointer(),r.is_pointer_button_down_on(),r.clicked(),clicked,dragged);
    if ui.input(|i|i.pointer.any_pressed())&&ui.ctx().pointer_interact_pos().is_some_and(|p|r.interact_rect.contains(p)) {
        assert!(dragged.is_none(),"a scroll drag still intercepts an exact fixture key control: {} {kind}",k.key_id);
    }
}


fn workbench_scroll(ui:&mut egui::Ui,id:egui::Id,max_height:f32,add:impl FnOnce(&mut egui::Ui)) {
    ui.scope_builder(egui::UiBuilder::new().id(id),|ui| {
        let mut scroll=crate::theme::readable_solid_scroll();
        scroll.bar_width=10.0;
        ui.style_mut().spacing.scroll=scroll;
        egui::ScrollArea::vertical().id_salt("workbench-rows")
            .max_height(max_height).min_scrolled_height(0.0).auto_shrink([false,true])
            .scroll_bar_visibility(ScrollBarVisibility::VisibleWhenNeeded).show(ui,add);
    });
}

fn workbench_provider_rail(ui:&mut egui::Ui,visible:&[(&ProviderView,Vec<&KeyView>)],
    kui:&mut KeysUi,max_height:f32,stacked:bool,compact:bool) {
    let palette=theme::graphite::palette(ui.ctx());
    workbench_card(ui,compact,|ui| {
        if compact {
            ui.horizontal_wrapped(|ui| {
                ui.strong(ctl_text("渠道","Providers"));
                ui.label(RichText::new(i18n::tf("{} 个提供方", &[&visible.len()])).small().color(palette.text_muted));
            });
        } else {
            ui.strong(ctl_text("渠道","Providers"));
            ui.label(RichText::new(i18n::tf("{} 个提供方", &[&visible.len()])).small().color(palette.text_muted));
        }
        let select=|kui:&mut KeysUi,p:&ProviderView|{
            if kui.workspace_provider.as_deref()!=Some(p.name.as_str()) {
                kui.quota.close();
                kui.workspace_provider=Some(p.name.clone()); kui.workspace_key=None;
            }
        };
        if stacked {
            let idx=workspace_provider_index(kui,visible);
            egui::ComboBox::from_id_salt("keys-workbench-provider-select")
                .width(ui.available_width().min(320.0))
                .selected_text(visible[idx].0.name.as_str())
                .show_ui(ui,|ui| {
                    workbench_scroll(ui,egui::Id::new("keys-workbench-provider-popup"),260.0,|ui| {
                        for (p,keys) in visible {
                            let text=format!("{} · {}",p.name,keys.len());
                            if ui.selectable_label(kui.workspace_provider.as_deref()==Some(p.name.as_str()),text).clicked() {
                                select(kui,p);
                            }
                        }
                    });
                });
        } else {
            workbench_scroll(ui,egui::Id::new("keys-workbench-provider-rail"),max_height,|ui| {
                for (p,keys) in visible {
                    let selected=kui.workspace_provider.as_deref()==Some(p.name.as_str());
                    let (status,_)=theme::provider_status_meta(&p.computed_status);
                    Frame::new().fill(if selected {palette.selected}else{Color32::TRANSPARENT})
                        .corner_radius(CornerRadius::same(6)).inner_margin(Margin::symmetric(6,if compact{1}else{2}))
                        .show(ui,|ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal_wrapped(|ui| {
                                theme::dot(ui,provider_tone(p,palette),3.5);
                                if ui.selectable_label(selected,RichText::new(&p.name).size(12.5).color(palette.text))
                                    .on_hover_text(&p.name).clicked() { select(kui,p); }
                            });
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new(status).small().color(provider_tone(p,palette)));
                                ui.label(RichText::new(i18n::tf("{} 个密钥",&[&keys.len()])).small().color(palette.text_muted));
                            });
                        });
                }
            });
        }
    });
}

/// 密钥空态三分，以 runtime 证据为准，缺失/非法不得假零：
/// - 已知空：total_keys 明确报告 0 且 keys 数组已返回且为空；
/// - 筛选空：运行态密钥列表非空，只是当前筛选无匹配；只陈述实际
///   返回条目数，明确报告数与返回数不一致时单独标明，不本地推导冒充报告数；
/// - 未知：total_keys 缺失/非法、keys 数组未返回，或报告总数 >0
///   但列表为空（证据不一致），一律明示未知，不称暂无密钥。
fn keys_empty_text(p: &ProviderView) -> String {
    // 筛选空：只陈述实际返回条目数；明确报告数仅在与返回数不一致时
    // 单独标明，绝不用本地推导冒充「运行态报告共 N 把」。
    if !p.keys.is_empty() {
        let returned = p.keys.len();
        return match p.total_keys_reported {
            Some(n) if n != returned as u64 => i18n::tf(
                "当前筛选下无匹配密钥（已返回 {} 条，运行态报告共 {} 把，两者不一致）；清空筛选可查看已返回条目",
                &[&returned, &n],
            ),
            Some(_) => i18n::tf(
                "当前筛选下无匹配密钥（已返回 {} 条）；清空筛选可查看已返回条目",
                &[&returned],
            ),
            None => i18n::tf(
                "当前筛选下无匹配密钥（已返回 {} 条，运行态未报告总数）；清空筛选可查看已返回条目",
                &[&returned],
            ),
        };
    }
    match (p.total_keys_reported, p.keys_reported) {
        (Some(0), true) => ctl_text(
            "该渠道运行态暂无密钥。可从「＋ 添加密钥（本机）」添加本机凭据；本机保存不代表网关已生效，需重新加载后确认。",
            "No runtime keys for this provider. Use Add keys (local) to add local credentials; confirm gateway application after reload.",
        )
        .into(),
        // 明确报告总数 >0 但列表未返回：保留明确总数，不假零、不称暂无。
        (Some(n), false) if n > 0 => i18n::tf(
            "运行态报告共 {} 把密钥，但未返回密钥列表，无法确认（未知，不等于为空）；刷新后重试",
            &[&n],
        ),
        // 明确报告总数 >0 但返回列表为空：证据不一致。
        (Some(n), true) if n > 0 => i18n::tf(
            "运行态报告共 {} 把密钥，但返回的密钥列表为空，证据不一致（未知，不等于为空）；刷新后重试",
            &[&n],
        ),
        _ => i18n::t(
            "运行态未报告该渠道的密钥总数或列表，无法确认是否有密钥（未知，不等于为空）；刷新后重试",
        )
        .into(),
    }
}

/// 密钥总数徽章：未报告时显示 ?，不把缺失/非法假零成 0。
fn total_keys_badge(p: &ProviderView) -> String {
    p.total_keys_reported
        .map(|n| n.to_string())
        .unwrap_or_else(|| "?".into())
}

#[allow(clippy::too_many_arguments)]
fn workbench_keys(ui:&mut egui::Ui,p:&ProviderView,keys:&[&KeyView],base:&str,
    cmd_tx:&Sender<Cmd>,act_tx:&Sender<Result<String,String>>,picker_tx:&Sender<PickerMsg>,
    kui:&mut KeysUi,max_height:f32,compact_detail:bool,compact:bool) {
    let palette=theme::graphite::palette(ui.ctx());
    workbench_card(ui,compact,|ui| {
        let scope_label=|ui:&mut egui::Ui| {
            ui.label(RichText::new(ctl_text("配额范围未知","Quota scope unknown")).small().color(palette.text_muted))
                .on_hover_text(ctl_text("网关未提供共享池归属；不合计、也不推断独占额度",
                    "The gateway does not report pool membership; no aggregate or exclusive quota is inferred."));
        };
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(&p.name).size(17.0).strong().color(palette.text));
            badge(ui,&total_keys_badge(p));
            let (status,_)=theme::provider_status_meta(&p.computed_status);
            theme::dot(ui,provider_tone(p,palette),3.5);
            ui.label(RichText::new(status).small().color(provider_tone(p,palette)));
            if compact {scope_label(ui);}
        });
        if !compact {scope_label(ui);}
        let selected=workspace_current_key(kui,keys);
        ui.horizontal_wrapped(|ui| {
            provider_actions(ui,p,base,cmd_tx,act_tx,picker_tx,kui);
            if compact_detail {
                let button=ui.add_enabled_ui(selected.is_some(),|ui|
                    outline_button(ui,ctl_text("所选密钥详情","Selected key details"))).inner;
                if button.clicked() {
                    if let Some(k)=selected {
                        let state=key_state_meta(kui,p,k);
                        show_key_detail(kui,p,k,&state.0);
                    }
                }
            }
        });
        let show_limits=ui.available_width()>=840.0;
        if show_limits && !keys.is_empty() {
            ui.label(RichText::new(ctl_text("配额：观测用量 / 运行态有效上限（— 未知）",
                "Quota: observed usage / effective runtime limit (— unknown)"))
                .small().color(palette.text_muted));
        }
        ui.separator();
        if keys.is_empty() {
            ui.label(RichText::new(keys_empty_text(p)).small().color(palette.text_muted));
            return;
        }
        // The broad, short grouped panel has room for its existing five
        // information/action lanes, plus a separate four-axis quota line.
        // Fixed-height compact rows are deliberate: no variable wrapping
        // at the bottom edge. Keep the original wrap path in tighter widths.
        if compact && compact_detail && ui.available_width()>=586.0 {
            compact_group_rows(ui,p,keys,base,cmd_tx,act_tx,picker_tx,kui);
            return;
        }
        workbench_scroll(ui,egui::Id::new(("keys-workbench-keys",p.name.as_str())),max_height,|ui| {
            {
                let spacing=ui.spacing_mut();
                spacing.item_spacing.y=2.0;
                spacing.item_spacing.x=5.0;
                spacing.interact_size.y=if compact{20.0}else{24.0};
                spacing.button_padding=egui::vec2(6.0,if compact{1.0}else{2.0});
            }
            for (idx,k) in keys.iter().enumerate() {
                let k=*k;
                ui.push_id((idx,&k.key_id),|ui| {
                    let state=key_state_meta(kui,p,k);
                    let selected=kui.workspace_key.as_deref()==Some(k.key_id.as_str()) &&
                        workspace_unique_key(keys,&k.key_id);
                    Frame::new().fill(if selected {palette.selected}else{Color32::TRANSPARENT})
                        .corner_radius(CornerRadius::same(6)).inner_margin(Margin::symmetric(6,if compact{1}else{2}))
                        .show(ui,|ui| {
                            ui.set_width(ui.available_width());
                            let width=ui.available_width();
                            // Broad group panels should be readable as columns, not
                            // concentrate every value around the masked suffix.
                            // Preserve the wrapped fallback for truly narrow panels.
                            if width>=560.0 {
                                let gap=ui.spacing().item_spacing.x;
                                let widths=key_lane_widths(width,gap,
                                    &[92.0,104.0,64.0,145.0,135.0],
                                    &[0.10,0.30,0.15,0.25,0.20]);
                                ui.horizontal_top(|ui| {
                                    key_group_cell(ui,widths[0],|ui| {
                                        workbench_key_choice(ui,kui,keys,p,k,&state.0,selected,compact_detail);
                                    });
                                    key_group_cell(ui,widths[1],|ui| { draw_key_state_cell(ui,&state); });
                                    key_group_cell(ui,widths[2],|ui| { key_error(ui,k); });
                                    key_group_cell(ui,widths[3],|ui| {
                                        remaining_caption(ui,palette.text_muted);
                                        show_cooldown(ui,kui,p,k);
                                    });
                                    // Use the same runtime admission controls/permission
                                    // and local-editor entry point, at the right edge.
                                    ui.allocate_ui_with_layout(egui::vec2(widths[4],ui.spacing().interact_size.y),
                                        egui::Layout::right_to_left(egui::Align::Center),|ui| {
                                        ui.set_width(widths[4]);
                                        draw_key_controls(ui,p,k,&state.0,base,cmd_tx,act_tx,picker_tx,kui,false);
                                    });
                                });
                                ui.horizontal_top(|ui| {
                                    let axis_width=(width-3.0*gap).max(1.0)/4.0;
                                    for (label,n,limit) in key_group_quota_axes(k) {
                                        key_group_cell(ui,axis_width,|ui|
                                            group_quota_axis(ui,label,n,limit,show_limits,palette.text_muted));
                                    }
                                });
                            } else {
                                ui.horizontal_wrapped(|ui| {
                                    workbench_key_choice(ui,kui,keys,p,k,&state.0,selected,compact_detail);
                                    draw_key_state(ui,&state); key_error(ui,k);
                                    if compact { remaining_caption(ui,palette.text_muted); }
                                    show_cooldown(ui,kui,p,k);
                                    if compact {
                                        draw_key_controls(ui,p,k,&state.0,base,cmd_tx,act_tx,picker_tx,kui,false);
                                    }
                                });
                                ui.horizontal_wrapped(|ui| {
                                    for (label,n,limit) in key_group_quota_axes(k) {
                                        group_quota_axis(ui,label,n,limit,false,palette.text_muted);
                                    }
                                    if !compact {
                                        draw_key_controls(ui,p,k,&state.0,base,cmd_tx,act_tx,picker_tx,kui,false);
                                    }
                                });
                            }
                        });
                });
            }
        });
    });
}

// A short grouped viewport preserves a 20pt control lane and a separate
// 15pt quota lane with a 1pt divider. Use explicit child rectangles so
// virtual row spacing and the visible row budget agree even for long text.
#[allow(clippy::too_many_arguments)]
fn compact_group_rows(ui:&mut egui::Ui,p:&ProviderView,keys:&[&KeyView],base:&str,
    cmd_tx:&Sender<Cmd>,act_tx:&Sender<Result<String,String>>,picker_tx:&Sender<PickerMsg>,
    kui:&mut KeysUi) {
    const ROW_H:f32=36.0;
    const TOP_H:f32=20.0;
    const GAP:f32=5.0;
    let palette=theme::graphite::palette(ui.ctx());
    ui.scope_builder(egui::UiBuilder::new().id(egui::Id::new(("keys-compact-group",p.name.as_str()))),|ui| {
        let mut scroll=crate::theme::readable_solid_scroll();
        scroll.bar_width=10.0;
        ui.style_mut().spacing.scroll=scroll;
        ui.spacing_mut().item_spacing.y=1.0;
        let body_h=compact_body_height(ui,ROW_H,keys.len(),16.0);
        // egui 0.34.3 expands the content clip by visual clip_rect_margin.
        // Use the actual allocated body extent as an additional y boundary.
        let visible_body=egui::Rect::from_min_max(
            egui::pos2(ui.clip_rect().left(),ui.cursor().top()),
            egui::pos2(ui.clip_rect().right(),ui.cursor().top()+body_h));
        egui::ScrollArea::vertical().id_salt("compact-complete-rows")
            .scroll_source(key_scroll_source(ui,true))
            .max_height(body_h).min_scrolled_height(0.0).auto_shrink([false,true])
            .scroll_bar_visibility(ScrollBarVisibility::VisibleWhenNeeded)
            .show_rows(ui,ROW_H,keys.len(),|ui,range| {
                for idx in range {
                    let k=keys[idx];
                    let (rect,_)=ui.allocate_exact_size(egui::vec2(ui.available_width(),ROW_H),egui::Sense::hover());
                    if !whole_row_visible(rect,ui.clip_rect().intersect(visible_body)) { continue; }
                    let state=key_state_meta(kui,p,k);
                    let selected=kui.workspace_key.as_deref()==Some(k.key_id.as_str())&&workspace_unique_key(keys,&k.key_id);
                    if selected { ui.painter().rect_filled(rect,CornerRadius::same(6),palette.selected); }
                    let width=(rect.width()-12.0).max(1.0);
                    let widths=key_lane_widths(width,GAP,&[92.0,104.0,64.0,145.0,135.0],
                        &[0.10,0.30,0.15,0.25,0.20]);
                    let mut x=rect.left()+6.0;
                    for (lane,w) in widths.into_iter().enumerate() {
                        let cell=egui::Rect::from_min_size(egui::pos2(x,rect.top()),egui::vec2(w,TOP_H));
                        x+=w+GAP;
                        let layout=if lane==4 {egui::Layout::right_to_left(egui::Align::Center)}
                            else {egui::Layout::left_to_right(egui::Align::Center)};
                        // A virtualized row can enter/leave the paint range
                        // between frames. id_salt alone still mixes the
                        // parent's sequential allocation into widget IDs.
                        // Anchor every lane to the actual provider/key/row.
                        let lane_id=ui.id().with(("compact-group-lane",&p.name,&k.key_id,idx,lane));
                        let mut child=ui.new_child(egui::UiBuilder::new()
                            .id(lane_id).max_rect(cell).layout(layout));
                        child.set_clip_rect(ui.clip_rect().intersect(cell));
                        child.spacing_mut().interact_size.y=TOP_H;
                        child.spacing_mut().item_spacing=egui::vec2(GAP,1.0);
                        child.spacing_mut().button_padding=egui::vec2(6.0,1.0);
                        match lane {
                            0=>workbench_key_choice(&mut child,kui,keys,p,k,&state.0,selected,true),
                            1=>draw_key_state_cell(&mut child,&state),
                            2=>key_error(&mut child,k),
                            3=>{
                                remaining_caption(&mut child,palette.text_muted);
                                show_cooldown_inner(&mut child,kui,p,k,true);
                            }
                            _=>draw_key_controls(&mut child,p,k,&state.0,base,cmd_tx,act_tx,picker_tx,kui,false),
                        }
                    }
                    let axis_width=(width-3.0*GAP).max(1.0)/4.0;
                    for (axis,(label,used,limit)) in key_group_quota_axes(k).into_iter().enumerate() {
                        let cell=egui::Rect::from_min_size(egui::pos2(
                            rect.left()+6.0+(axis_width+GAP)*axis as f32,rect.top()+TOP_H+1.0),
                            egui::vec2(axis_width,ROW_H-TOP_H-1.0));
                        let quota_id=ui.id().with(("compact-group-quota",&p.name,&k.key_id,idx,axis));
                        let mut child=ui.new_child(egui::UiBuilder::new()
                            .id(quota_id).max_rect(cell)
                            .layout(egui::Layout::left_to_right(egui::Align::Center)));
                        child.set_clip_rect(ui.clip_rect().intersect(cell));
                        child.spacing_mut().interact_size.y=ROW_H-TOP_H-1.0;
                        let text=format!("{label} {}",used.map(fmt_num).unwrap_or_else(||"—".into()));
                        child.add(egui::Label::new(RichText::new(text).monospace().small().color(palette.text_muted)).truncate())
                            .on_hover_text(quota_axis_tooltip(label,used,limit));
                    }
                }
            });
    });
}

// Reserve a minimum per lane, then distribute remaining room to the data
// that benefits from it (not an oversized credential-mask column).
fn key_lane_widths(width:f32,gap:f32,minimum:&[f32],weight:&[f32])->Vec<f32> {
    let usable=(width-gap*(minimum.len().saturating_sub(1) as f32)).max(1.0);
    let sum: f32=minimum.iter().sum();
    let spare=(usable-sum).max(0.0);
    minimum.iter().zip(weight).map(|(&min,&w)|min+spare*w).collect()
}

fn key_group_cell(ui:&mut egui::Ui,width:f32,add:impl FnOnce(&mut egui::Ui)) {
    ui.allocate_ui_with_layout(egui::vec2(width,ui.spacing().interact_size.y),
        egui::Layout::left_to_right(egui::Align::Center).with_main_wrap(true),|ui| {
        ui.set_width(width);
        add(ui);
    });
}

#[allow(clippy::too_many_arguments)]
fn workbench_key_choice(ui:&mut egui::Ui,kui:&mut KeysUi,keys:&[&KeyView],p:&ProviderView,
    k:&KeyView,status:&str,selected:bool,compact_detail:bool) {
    let palette=theme::graphite::palette(ui.ctx());
    let response=ui.selectable_label(selected,RichText::new(key_mask_for_display(&k.masked))
        .monospace().color(palette.text)).on_hover_text(i18n::t("密钥详情"));
    #[cfg(test)] log_virtual_key_hit(ui,k,"group-choice",&response);
    if response.clicked() {
        if workspace_unique_key(keys,&k.key_id) {
            if kui.workspace_key.as_deref()!=Some(k.key_id.as_str()){kui.quota.close();}
            kui.workspace_key=Some(k.key_id.clone());
            if compact_detail {show_key_detail(kui,p,k,status);}
        } else {show_key_detail(kui,p,k,status);}
    }
}

fn remaining_caption(ui:&mut egui::Ui,color:Color32) {
    ui.label(RichText::new(ctl_text("剩余","Remaining")).small().color(color))
        .on_hover_text(ctl_text("冷却剩余；— 表示无可信计时器",
            "Cooldown remaining; — means no confirmed timer"));
}

fn key_group_quota_axes(k:&KeyView)->[(&str,Option<u64>,Option<u64>);4] {
    [("RPM",k.rpm_used,k.rpm_limit),("TPM",k.tpm_used,k.tpm_limit),
     ("RPD",k.rpd_used,k.rpd_limit),("TPD",k.tpd_used,k.tpd_limit)]
}

fn group_quota_axis(ui:&mut egui::Ui,label:&str,n:Option<u64>,limit:Option<u64>,
    show_limit:bool,color:Color32) {
    let text=format!("{label} {}",n.map(fmt_num).unwrap_or_else(||"—".into()));
    let hover=quota_axis_tooltip(label,n,limit);
    if show_limit {
        // The two values are rendered separately so each can be inspected
        // without conflating an absent effective limit with a measured zero.
        ui.label(RichText::new(text).monospace().small().color(color)).on_hover_text(&hover);
        let text=format!("/ {}",limit.map(fmt_num).unwrap_or_else(||"—".into()));
        ui.label(RichText::new(text).monospace().small().color(color)).on_hover_text(hover);
    } else {
        ui.label(RichText::new(text).monospace().small().color(color)).on_hover_text(hover);
    }
}

/// Separate observed usage and effective limit; neither missing field is zero.
pub(crate) fn quota_axis_values(ui:&mut egui::Ui,used:Option<u64>,limit:Option<u64>) {
    let palette=theme::graphite::palette(ui.ctx());
    let number=|n:Option<u64>|n.map(fmt_num).unwrap_or_else(||"—".into());
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(number(used)).monospace().small().color(palette.text))
            .on_hover_text(ctl_text("网关观测用量","Gateway-observed usage"));
        ui.label(RichText::new("/").small().color(palette.text_muted));
        ui.label(RichText::new(number(limit)).monospace().small().color(palette.text_muted))
            .on_hover_text(ctl_text("运行态有效上限；不是本机可编辑配置，— 表示未知。","Effective runtime limit, not editable local configuration; — means unknown."));
    });
}

fn quota_axis_tooltip(axis:&str,used:Option<u64>,limit:Option<u64>)->String {
    let fmt=|n:Option<u64>|n.map(fmt_num).unwrap_or_else(||"—".into());
    format!("{axis}: {} {} / {} {}",
        ctl_text("观测用量","Observed usage"),fmt(used),
        ctl_text("运行态有效上限","Effective runtime limit"),fmt(limit))
}

fn workbench_detail(ui:&mut egui::Ui,snap:&Snapshot,p:&ProviderView,keys:&[&KeyView],kui:&mut KeysUi,max_height:f32) {
    let palette=theme::graphite::palette(ui.ctx());
    let Some(k)=workspace_current_key(kui,keys) else { return; };
    // Separate runtime inspector. Never select a local mutation target by
    // remote provider name, displayed suffix, or even an unverified fingerprint.
    workbench_card(ui,false,|ui| {
        ui.horizontal_wrapped(|ui| {
            ui.strong(i18n::t("密钥详情"));
            ui.label(RichText::new(ctl_text("运行态只读","Runtime · read only")).small().color(palette.text_muted));
        });
        ui.separator();
        workbench_scroll(ui,egui::Id::new(("keys-workbench-inspector",&p.name,&k.key_id)),
            (max_height-66.0).max(100.0),|ui| {
            ui.label(RichText::new(key_mask_for_display(&k.masked)).monospace().strong().color(palette.text));
            ui.label(RichText::new(&p.name).small().color(palette.text_muted));
            let state=key_state_meta(kui,p,k);
            draw_key_state(ui,&state);
            ui.small(ctl_text("观测用量 / 运行态有效上限（— 未知）","Observed usage / effective runtime limit (— unknown)"));
            egui::Grid::new(("keys-runtime-inspector-grid",&p.name,&k.key_id))
                .num_columns(2).spacing([8.0,7.0]).show(ui,|ui| {
                for (axis,used,limit) in [("RPM",k.rpm_used,k.rpm_limit),("TPM",k.tpm_used,k.tpm_limit),
                    ("RPD",k.rpd_used,k.rpd_limit),("TPD",k.tpd_used,k.tpd_limit)] {
                    ui.label(RichText::new(axis).small().color(palette.text_muted));
                    quota_axis_values(ui,used,limit); ui.end_row();
                }
                let value=|n:Option<u64>|n.map(fmt_num).unwrap_or_else(||"—".into());
                for (label,text) in [
                    (i18n::t("分级"),k.tier.as_deref().unwrap_or("—").to_string()),
                    (ctl_text("在途","In flight"),value(kui.key_display(&p.name,k).2)),
                    (i18n::t("最近错误"),k.last_error_status.map(|n|format!("HTTP {n}")).unwrap_or_else(||"—".into())),
                    (ctl_text("最近成功","Last success"),crate::widgets::fmt_time(k.last_success_at)),
                    (i18n::t("下次探测"),fmt_time(k.next_probe_at)),
                ] {
                    ui.label(RichText::new(label).small().color(palette.text_muted));
                    ui.label(RichText::new(text).monospace().small().color(palette.text));ui.end_row();
                }
                ui.label(RichText::new(i18n::t("冷却")).small().color(palette.text_muted));
                show_cooldown(ui,kui,p,k);ui.end_row();
            });
            ui.add_space(6.0);
            ui.small(ctl_text("配额范围未知：不推断独占或共享池，也不把使用量当上限。","Quota scope unknown: no exclusive/shared pool inference; usage is not a limit."));
            ui.small(ctl_text("从下方管理接口读取独立配额证据。","Read independent quota evidence from the management endpoint below."));
        });
        ui.separator();
        // Fixed action footer outside the inspector scroll, with explicit local scope.
        ui.horizontal_wrapped(|ui| {
            let target=kui.quota_target_for(snap,&p.name,&k.key_id);
            let can_open=target.is_some()&&!kui.quota.busy();
            if ui.add_enabled_ui(can_open,|ui|outline_button(ui,ctl_text("配额策略","Quota policy"))).inner.clicked(){
                if let Some(target)=target{let _=kui.quota.open(target,ui.ctx());}
            }
            if outline_button(ui,ctl_text("管理本机凭据","Manage local credentials")).clicked() {
                if let Err(e)=kui.enter_local_editor(){kui.note_local(Err(e));}
            }
        });
        ui.small(ctl_text("本机保存后仍需确认网关重新加载。","Confirm gateway reload after local save."));
    });
}


#[allow(clippy::too_many_arguments)]
fn runtime_workspace(ui:&mut egui::Ui,snap:&Snapshot,visible:&[(&ProviderView,Vec<&KeyView>)],base:&str,
    cmd_tx:&Sender<Cmd>,act_tx:&Sender<Result<String,String>>,picker_tx:&Sender<PickerMsg>,kui:&mut KeysUi,compact:bool) {
    if visible.is_empty(){return;}
    workspace_provider_index(kui,visible);
    let width=ui.available_width();
    let gap=ui.spacing().item_spacing.x;
    // Outer page may have unbounded available_height; use its visible clip.
    // Short headers/rows reclaim 40 logical points of list viewport. This
    // bound depends on clip height, not scroll position, avoiding resize
    // feedback when the outer page scrolls.
    let (rows_h,hint)=if compact && width>=740.0 {
        // Global compact header/filter already allocated. Bound the parallel
        // rail by remaining visible height; the key body measures again
        // after its own provider heading and actions.
        let h=(ui.clip_rect().bottom()-ui.cursor().top()-12.0).max(100.0);
        ((h-32.0).max(68.0),h)
    } else {
        let rows_h=(ui.clip_rect().height()-(if compact{210.0}else{250.0})).clamp(180.0,if compact{500.0}else{740.0});
        (rows_h,rows_h+(if compact{110.0}else{160.0}))
    };
    let middle=|ui:&mut egui::Ui,kui:&mut KeysUi| {
        let idx=workspace_provider_index(kui,visible);
        let (p,keys)=&visible[idx];
        workbench_keys(ui,p,keys,base,cmd_tx,act_tx,picker_tx,kui,rows_h,width<1160.0,compact);
    };
    if width>=1160.0 {
        let content=(width-2.0*gap).max(1.0);
        let left=(content*0.14).clamp(190.0,208.0);
        let right=(content*0.22).clamp(270.0,332.0);
        let center=(content-left-right).max(1.0);
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(egui::vec2(left,hint),egui::Layout::top_down(egui::Align::Min),|ui|{
                ui.set_width(left); workbench_provider_rail(ui,visible,kui,rows_h,false,compact);
            });
            ui.allocate_ui_with_layout(egui::vec2(center,hint),egui::Layout::top_down(egui::Align::Min),|ui|{
                ui.set_width(center); middle(ui,kui);
            });
            ui.allocate_ui_with_layout(egui::vec2(right,hint),egui::Layout::top_down(egui::Align::Min),|ui|{
                ui.set_width(right);
                let idx=workspace_provider_index(kui,visible);
                let (p,keys)=&visible[idx];
                if workspace_current_key(kui,keys).is_some() {
                    workbench_detail(ui,snap,p,keys,kui,rows_h);
                } else {
                    workbench_card(ui,false,|ui| {
                        ui.strong(i18n::t("密钥详情"));
                        ui.small(ctl_text("暂无已选中的密钥","No selected key"));
                        if outline_button(ui,ctl_text("管理本机凭据","Manage local credentials")).clicked(){
                            if let Err(e)=kui.enter_local_editor(){kui.note_local(Err(e));}
                        }
                    });
                }
            });
        });
    } else if width>=740.0 {
        let content=(width-gap).max(1.0);
        let left=if compact{(content*0.20).clamp(150.0,190.0)}else{(content*0.23).clamp(165.0,220.0)};
        let center=content-left;
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(egui::vec2(left,hint),egui::Layout::top_down(egui::Align::Min),|ui|{
                ui.set_width(left);workbench_provider_rail(ui,visible,kui,rows_h,false,compact);
            });
            ui.allocate_ui_with_layout(egui::vec2(center,hint),egui::Layout::top_down(egui::Align::Min),|ui|{
                ui.set_width(center);middle(ui,kui);
            });
        });
    } else {
        workbench_provider_rail(ui,visible,kui,rows_h,true,compact);
        ui.add_space(8.0); middle(ui,kui);
    }
}

#[allow(clippy::too_many_arguments)]
fn provider_section(
    ui: &mut egui::Ui,
    p: &ProviderView,
    keys: &[&KeyView],
    base: &str,
    cmd_tx: &Sender<Cmd>,
    act_tx: &Sender<Result<String, String>>,
    picker_tx: &Sender<PickerMsg>,
    kui: &mut KeysUi,
) {
    let palette = theme::graphite::palette(ui.ctx());
    let open = *kui.open.get(&p.name).unwrap_or(&true);
    let (provider_status, _) = theme::provider_status_meta(&p.computed_status);
    let provider_color = match p.computed_status.as_str() {
        "healthy" => palette.green,
        "degraded" => palette.amber,
        "exhausted" | "unhealthy" => palette.red,
        _ => palette.text_muted,
    };

    // Provider grouping is authoritative; the status contract carries no pool ID.
    ui.horizontal_wrapped(|ui| {
        ui.add_space(2.0);
        ui.label(RichText::new(&p.name).size(17.0).strong().color(palette.text));
        badge(ui, &total_keys_badge(p));
        ui.add_space(4.0);
        theme::dot(ui, provider_color, 3.5);
        ui.label(RichText::new(provider_status).small().color(provider_color));
        ui.label(RichText::new(ctl_text("配额范围未知", "Quota scope unknown")).small().color(palette.text_muted))
            .on_hover_text(ctl_text("网关未提供共享池归属；不合计、也不推断独占额度", "The gateway does not report pool membership; no aggregate or exclusive quota is inferred."));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .add(
                    Button::new(
                        RichText::new(if open { i18n::t("收起") } else { i18n::t("展开") })
                            .small()
                            .color(palette.text_muted),
                    )
                    .fill(Color32::TRANSPARENT)
                    .stroke(Stroke::NONE),
                )
                .clicked()
            {
                let e = kui.open.entry(p.name.clone()).or_insert(true);
                *e = !*e;
            }
            provider_actions(ui,p,base,cmd_tx,act_tx,picker_tx,kui);
        });
    });
    ui.add_space(6.0);

    if !open {
        return;
    }

    control_card(ui, |ui| {
        if keys.is_empty() {
            ui.label(RichText::new(keys_empty_text(p)).small().color(palette.text_muted));
        } else if ui.available_width() < 650.0 {
            for (idx, k) in keys.iter().enumerate() {
                if idx != 0 { ui.separator(); }
                let label = key_state_meta(kui, p, k);
                ui.push_id(k.key_id.as_str(), |ui| {
                    ui.horizontal_wrapped(|ui| {
                        if key_detail_button(ui, k).clicked() { show_key_detail(kui, p, k, &label.0); }
                        draw_key_state(ui, &label);
                        key_error(ui, k);
                        show_cooldown(ui, kui, p, k);
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(quota_counters(k)).monospace().small().color(palette.text_muted));
                        draw_key_controls(ui, p, k, &label.0, base, cmd_tx, act_tx, picker_tx, kui, false);
                    });
                });
            }
        } else {
            let widths = (ui.available_width() - 155.0).max(450.0);
            egui::Grid::new(("provider-keys", p.name.as_str()))
                .num_columns(6)
                .spacing([9.0, 7.0])
                .striped(true)
                .show(ui, |ui| {
                    for (label, ratio) in [
                        (ctl_text("Key（掩码）", "Key (masked)"), 0.23),
                        (i18n::t("状态"), 0.22),
                        (ctl_text("网关计数", "Gateway counters"), 0.23),
                        (i18n::t("最近错误"), 0.17),
                        (i18n::t("冷却"), 0.15),
                    ] {
                        ui.add_sized([widths * ratio, 18.0],
                            egui::Label::new(RichText::new(label).small().color(palette.text_muted)).truncate());
                    }
                    ui.label(RichText::new(i18n::t("操作")).small().color(palette.text_muted));
                    ui.end_row();

                    for k in keys {
                        let state = key_state_meta(kui, p, k);
                        if key_detail_button(ui, k).clicked() { show_key_detail(kui, p, k, &state.0); }
                        draw_key_state(ui, &state);
                        ui.label(RichText::new(quota_counters(k)).monospace().small().color(palette.text_muted));
                        key_error(ui, k);
                        show_cooldown(ui, kui, p, k);
                        draw_key_controls(ui, p, k, &state.0, base, cmd_tx, act_tx, picker_tx, kui, false);
                        ui.end_row();
                    }
                });
        }
    });
}

fn credential_invalid(k: &KeyView) -> bool {
    // A historical 401 can survive rotation/recovery; it is not a current blocker.
    k.availability_reason.as_deref() == Some("auth_failed")
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum KeyDisplayState {
    Draining(u64),
    ConfigOff,
    OperatorOff,
    ProviderOff,
    InvalidCredential,
    PendingConfig,
    Available,
    Probing,
    RateLimited,
    Cooldown,
    Unavailable,
    Unknown,
}

fn key_display_state(k: &KeyView, runtime: Option<bool>, config: Option<bool>, in_flight: Option<u64>, provider_off: bool) -> KeyDisplayState {
    if let Some(count) = draining_count(runtime, in_flight) {
        return KeyDisplayState::Draining(count);
    }
    if config == Some(true) {
        return KeyDisplayState::ConfigOff;
    }
    if credential_invalid(k) {
        return KeyDisplayState::InvalidCredential;
    }
    if runtime == Some(true) {
        return KeyDisplayState::OperatorOff;
    }
    if provider_off {
        return KeyDisplayState::ProviderOff;
    }
    match k.status.as_str() {
        "pending_config" => KeyDisplayState::PendingConfig,
        "available" => KeyDisplayState::Available,
        "probing" => KeyDisplayState::Probing,
        "rate_limited" => KeyDisplayState::RateLimited,
        "cooldown" => KeyDisplayState::Cooldown,
        "disabled" => KeyDisplayState::Unavailable,
        _ => KeyDisplayState::Unknown,
    }
}

fn key_state_meta(kui: &KeysUi, provider: &ProviderView, k: &KeyView) -> (String, Color32) {
    let (disabled, config, count) = kui.key_display(&provider.name, k);
    let provider_off = provider.computed_status == "disabled" || provider.status == "disabled";
    let (word, color) = match key_display_state(k, disabled, config, count, provider_off) {
        KeyDisplayState::Draining(n) => return (i18n::tf("停用新请求，{} 个在途", &[&n]), AMBER),
        KeyDisplayState::ConfigOff => (i18n::t("配置停用"), TEXT_MUTED),
        KeyDisplayState::OperatorOff => (i18n::t("已停用"), TEXT_MUTED),
        KeyDisplayState::ProviderOff => (ctl_text("渠道已停用", "Provider off"), TEXT_MUTED),
        KeyDisplayState::InvalidCredential => (ctl_text("凭据失效", "Invalid credential"), RED),
        KeyDisplayState::PendingConfig => (i18n::t("待加载"), TEXT_MUTED),
        KeyDisplayState::Available => (i18n::t("健康"), GREEN),
        KeyDisplayState::Probing => (i18n::t("探测中"), PRIMARY),
        KeyDisplayState::RateLimited => (i18n::t("限流"), AMBER),
        KeyDisplayState::Cooldown => (i18n::t("冷却"), AMBER),
        KeyDisplayState::Unavailable => (i18n::t("不可用"), RED),
        KeyDisplayState::Unknown => (i18n::t("未知"), TEXT_MUTED),
    };
    (word.to_string(), color)
}

fn draw_key_state(ui: &mut egui::Ui, state: &(String, Color32)) {
    let color = theme::graphite::semantic_color(ui.ctx(), state.1);
    ui.horizontal(|ui| {
        theme::dot(ui, color, 3.0);
        ui.label(RichText::new(&state.0).small().color(color));
    });
}

// Fixed-width table lanes keep long drain/localized states from covering
// the adjacent error or action. Full confirmed text remains on hover.
fn draw_key_state_cell(ui:&mut egui::Ui,state:&(String,Color32)) {
    let color=theme::graphite::semantic_color(ui.ctx(),state.1);
    ui.horizontal(|ui| {
        theme::dot(ui,color,3.0);
        ui.add(egui::Label::new(RichText::new(&state.0).small().color(color)).truncate())
            .on_hover_text(&state.0);
    });
}

fn key_error(ui: &mut egui::Ui, k: &KeyView) {
    let palette = theme::graphite::palette(ui.ctx());
    let value = k.last_error_status.map(|v| format!("HTTP {v}")).unwrap_or_else(|| "—".into());
    ui.label(RichText::new(value).monospace().small().color(palette.text_muted));
}

fn remaining_cooldown(k: &KeyView, runtime: Option<bool>, config: Option<bool>, now: u64) -> Option<u64> {
    if runtime == Some(true) || config == Some(true) || credential_invalid(k)
        || !matches!(k.status.as_str(), "rate_limited" | "cooldown") {
        return None;
    }
    k.cooldown_until.map(|at| at.saturating_sub(now))
}

fn show_cooldown(ui: &mut egui::Ui, kui: &KeysUi, p: &ProviderView, k: &KeyView) {
    show_cooldown_inner(ui,kui,p,k,false);
}

fn show_cooldown_inner(ui:&mut egui::Ui,kui:&KeysUi,p:&ProviderView,k:&KeyView,compact:bool) {
    let palette = theme::graphite::palette(ui.ctx());
    let (disabled, config, _) = kui.key_display(&p.name, k);
    let text = if p.computed_status == "disabled" || p.status == "disabled" {
        None
    } else {
        remaining_cooldown(k, disabled, config, chrono::Utc::now().timestamp().max(0) as u64)
    };
    let (label,color,mono)=match text {
        Some(0)=>(ctl_text("待网关确认","Awaiting gateway").to_owned(),palette.text_muted,false),
        Some(secs)=>{
            ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
            (fmt_remaining(secs),palette.amber,true)
        }
        None=>("—".into(),palette.text_muted,false),
    };
    let rich=RichText::new(&label).small().color(color);
    let rich=if mono {rich.monospace()}else{rich};
    if compact {
        ui.add(egui::Label::new(rich).truncate()).on_hover_text(label);
    } else { ui.label(rich); }
}

fn quota_counters(k: &KeyView) -> String {
    match (k.tpd_used, k.rpd_used) {
        (Some(t), Some(r)) => format!("TPD {} · RPD {}", fmt_num(t), fmt_num(r)),
        (Some(t), None) => format!("TPD {}", fmt_num(t)),
        (None, Some(r)) => format!("RPD {}", fmt_num(r)),
        (None, None) => "—".into(),
    }
}

// Only keep a short, known masked suffix even if the legacy key field is wrong.
pub(crate) fn key_mask_for_display(value: &str) -> String {
    let tail = value.strip_prefix("••••").or_else(|| {
        value.split_once("...").and_then(|(prefix, tail)|
            (prefix.chars().count() == 4).then_some(tail))
    });
    match tail {
        Some(tail) if tail.chars().count() == 4 && tail.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')) => format!("••••{tail}"),
        _ => "••••".into(),
    }
}

fn key_detail_button(ui: &mut egui::Ui, k: &KeyView) -> egui::Response {
    let palette = theme::graphite::palette(ui.ctx());
    ui.add(Button::new(RichText::new(key_mask_for_display(&k.masked)).monospace().color(palette.text))
        .fill(Color32::TRANSPARENT).stroke(Stroke::NONE))
        .on_hover_text(i18n::t("密钥详情"))
}

fn show_key_detail(kui: &mut KeysUi, p: &ProviderView, k: &KeyView, word: &str) {
    // New detail selection retires any old editor, including in-flight results.
    kui.quota.close();
    // Capture the exact runtime identity, never a masked suffix. The full
    // current snapshot is rechecked when the user clicks Quota policy.
    let quota_target=if kui.local_editor_active()||!kui.key_runtime_accessible||k.status=="pending_config"{None}
        else{kui.quota_origin.as_deref().and_then(|base|QuotaTarget::new(base,&p.name,&k.key_id).ok())};
    // The older per-key GET returns plaintext. No request is made here.
    let (disabled,config,in_flight)=kui.key_display(&p.name,k);
    let cooldown_at_open=if p.computed_status=="disabled" || p.status=="disabled" {None} else {
        remaining_cooldown(k,disabled,config,chrono::Utc::now().timestamp().max(0) as u64)
    };
    kui.detail = Some(KeyDetail {
        quota_target,
        provider: p.name.clone(),
        masked: key_mask_for_display(&k.masked),
        status_word: word.to_string(),
        tier: k.tier.clone(),
        tpd_used: k.tpd_used,
        rpd_used: k.rpd_used,
        rpm_used: k.rpm_used,
        tpm_used: k.tpm_used,
        rpm_limit:k.rpm_limit,tpm_limit:k.tpm_limit,
        rpd_limit:k.rpd_limit,tpd_limit:k.tpd_limit,
        last_error: k.last_error_status,
        last_success_at: k.last_success_at,
        in_flight,
        cooldown_at_open,
        next_probe_at:k.next_probe_at,
        data: None,
        loading: false,
    });
}

#[allow(clippy::too_many_arguments)]
fn draw_key_controls(
    ui: &mut egui::Ui,
    p: &ProviderView,
    k: &KeyView,
    word: &str,
    base: &str,
    cmd_tx: &Sender<Cmd>,
    act_tx: &Sender<Result<String, String>>,
    picker_tx: &Sender<PickerMsg>,
    kui: &mut KeysUi,
    with_models: bool,
) {
    let palette = theme::graphite::palette(ui.ctx());
    ui.push_id((&p.name, &k.key_id), |ui| {
        ui.horizontal(|ui| {
            let (runtime_disabled, _, _) = kui.key_display(&p.name, k);
            if !kui.key_runtime_accessible {
                // A retained snapshot is not an active switch. Preserve its
                // last confirmed admission state as muted, read-only text.
                let provider_off = p.computed_status == "disabled" || p.status == "disabled";
                let label = match runtime_disabled {
                    Some(off) if off || provider_off => ctl_text("上次：停用", "Last: disabled"),
                    Some(_) => ctl_text("上次：启用", "Last: enabled"),
                    None => ctl_text("上次：未知", "Last: unknown"),
                };
                ui.label(RichText::new(label).small().color(palette.text_muted))
                    .on_hover_text(ctl_text("离线快照，仅供参考；连接后才能切换密钥。",
                        "Offline snapshot for reference only; reconnect to change Key admission."));
            } else if runtime_disabled.is_some() {
                let (response, displayed_on) = kui.key_switch_widget(ui, p, k);
                if response.changed() {
                    let masked = key_mask_for_display(&k.masked);
                    if let Err(err) = kui.send_key_switch(ui.ctx(), base, &p.name, &masked, &k.key_id, displayed_on) {
                        let _ = act_tx.send(Err(err));
                    }
                }
            } else {
                ui.label("—").on_hover_text(ctl_text("运行态启停未知","Runtime admission state unknown"));
            }
            if kui.key_switch.as_ref().is_some_and(|pending| pending.provider == p.name && pending.fingerprint == k.key_id) {
                ui.spinner().on_hover_text(i18n::t("密钥启停状态正在确认…"));
            }
            let menu=ui.menu_button("···", |ui| {
                let detail=ui.button(i18n::t("详情"));
                #[cfg(test)] log_virtual_key_hit(ui,k,"detail-menu-item",&detail);
                if detail.clicked() {
                    ui.close();
                    show_key_detail(kui, p, k, word);
                }
                let can_probe = kui.key_runtime_accessible && !k.key_id.is_empty()
                    && k.status != "pending_config" && kui.key_switch.is_none();
                if ui.add_enabled(can_probe, Button::new(i18n::t("验证"))).clicked() {
                    ui.close();
                    let b = base.to_string();
                    let path = format!("/admin/providers/{}/keys/{}/validate",
                        crate::gateway::enc_segment(&p.name), crate::gateway::enc_segment(&k.key_id));
                    let act = act_tx.clone();
                    let cmd = cmd_tx.clone();
                    std::thread::spawn(move || {
                        let r = crate::gateway::post_url(&b, &path)
                            .map(|_| i18n::t("验证已触发（状态稍后刷新）").to_string())
                            .map_err(|_| ctl_text("未能确认验证结果，请刷新状态", "Validation not confirmed; refresh status.").to_string());
                        let _ = act.send(r);
                        std::thread::sleep(std::time::Duration::from_millis(1200));
                        let _ = cmd.send(Cmd::Refresh);
                    });
                }
                let (disabled, config, _) = kui.key_display(&p.name, k);
                if can_probe && disabled == Some(false) && config == Some(false) && !credential_invalid(k)
                    && matches!(k.status.as_str(), "cooldown" | "rate_limited")
                    && ui.button(i18n::t("恢复")).clicked() {
                    ui.close();
                    let b = base.to_string();
                    let path = format!("/admin/providers/{}/keys/{}/restore",
                        crate::gateway::enc_segment(&p.name), crate::gateway::enc_segment(&k.key_id));
                    let prov = p.name.clone();
                    let act = act_tx.clone();
                    let cmd = cmd_tx.clone();
                    std::thread::spawn(move || {
                        let r = crate::gateway::post_url(&b, &path)
                            .map(|_| i18n::tf("已恢复 {} 的密钥（回探测）", &[&prov]))
                            .map_err(|_| ctl_text("未能确认恢复结果，请刷新状态", "Recovery not confirmed; refresh status.").to_string());
                        let _ = act.send(r);
                        std::thread::sleep(std::time::Duration::from_millis(800));
                        let _ = cmd.send(Cmd::Refresh);
                    });
                }
                if with_models && ui.add_enabled(kui.key_runtime_accessible, Button::new(i18n::t("刷新模型"))).clicked() {
                    ui.close();
                    open_picker(kui, base, &p.name, picker_tx);
                }
                ui.separator();
                if ui.button(ctl_text("编辑 / 删除本机凭据","Edit / delete local credentials")).clicked() {
                    ui.close();
                    // Do not select a local provider by a remote name or masked
                    // suffix. The user explicitly chooses the local row next.
                    if let Err(e)=kui.enter_local_editor() { kui.note_local(Err(e)); }
                }
            });
            #[cfg(test)] log_virtual_key_hit(ui,k,"row-menu",&menu.response);
            #[cfg(not(test))] let _=menu;
        });
    });
}

// ── 列表模式（全渠道平铺表格，用户 2026-12-02 要求）──────────────────

/// 列表模式：全渠道密钥平铺成一张表。列头可排序（再点同列翻转向），
/// 「操作」列固定不排序（用户裁决）。行内操作与分组视图共用。
#[allow(clippy::too_many_arguments)]
fn keys_table(
    ui: &mut egui::Ui,
    visible: &[(&ProviderView, Vec<&KeyView>)],
    base: &str,
    cmd_tx: &Sender<Cmd>,
    act_tx: &Sender<Result<String, String>>,
    picker_tx: &Sender<PickerMsg>,
    kui: &mut KeysUi,
    horizontal_footer:f32,
) {
    let palette = theme::graphite::palette(ui.ctx());
    use egui_extras::Column;
    // 平铺 + 排序（稳定排序，同值保持渠道内原顺序）
    let mut rows: Vec<(&ProviderView, &KeyView)> = visible
        .iter()
        .flat_map(|(p, ks)| ks.iter().map(move |k| (*p, *k)))
        .collect();
    let sort = kui.sort;
    let asc = kui.sort_asc;
    let opt_cmp = |a: Option<u64>, b: Option<u64>| -> std::cmp::Ordering {
        match (a, b) {
            (Some(a), Some(b)) => if asc { a.cmp(&b) } else { b.cmp(&a) },
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            _ => std::cmp::Ordering::Equal,
        }
    };
    rows.sort_by(|a, b| {
        let (pa, ka) = (a.0, a.1);
        let (pb, kb) = (b.0, b.1);
        let ord = match sort {
            KeysSort::Provider => {
                pa.name.to_lowercase().cmp(&pb.name.to_lowercase()).then_with(|| ka.key_id.cmp(&kb.key_id))
            }
            KeysSort::Key => key_mask_for_display(&ka.masked).cmp(&key_mask_for_display(&kb.masked)),
            KeysSort::Status => ka.status.cmp(&kb.status),
            KeysSort::Rpm => return opt_cmp(ka.rpm_used, kb.rpm_used),
            KeysSort::Rpd => return opt_cmp(ka.rpd_used, kb.rpd_used),
            KeysSort::Tpm => return opt_cmp(ka.tpm_used, kb.tpm_used),
            KeysSort::Tpd => return opt_cmp(ka.tpd_used, kb.tpd_used),
            KeysSort::Tier => ka
                .tier
                .as_deref()
                .unwrap_or("")
                .cmp(kb.tier.as_deref().unwrap_or("")),
            KeysSort::NextProbe => return opt_cmp(ka.next_probe_at, kb.next_probe_at),
        };
        if asc { ord } else { ord.reverse() }
    });

    // 列定义：(表头, 排序键, 可排序)。「操作」列 sortable=false，点击无响应。
    let wide_detail=ui.available_width()>=1160.0;
    let mut cols: Vec<(&str, Option<KeysSort>, bool)> = vec![
        (i18n::t("渠道"), Some(KeysSort::Provider), true),
        (i18n::t("密钥"), Some(KeysSort::Key), true),
        (i18n::t("状态"), Some(KeysSort::Status), true),
        (i18n::t("RPM"), Some(KeysSort::Rpm), true),
        (i18n::t("RPD"), Some(KeysSort::Rpd), true),
        (i18n::t("TPM"), Some(KeysSort::Tpm), true),
        (i18n::t("TPD"), Some(KeysSort::Tpd), true),
        (i18n::t("分级"), Some(KeysSort::Tier), true),
        (i18n::t("下次探测"), Some(KeysSort::NextProbe), true),
    ];
    if wide_detail {
        cols.push((i18n::t("最近错误"),None,false));
        cols.push((ctl_text("在途","In flight"),None,false));
    }
    cols.push((i18n::t("操作"),None,false));
    // Set initial widths from the actual panel, including the table's
    // 8pt inter-column gaps and native scrollbar. Auto measurement alone
    // leaves a substantial empty right strip and expands the mask instead
    // of useful quota columns. The shared builder still permits resizing.
    let width=ui.available_width();
    let cols_w:Vec<Column>=if width>=NARROW_KEY_TABLE_MIN {
        let (minimum,weight):(&[f32],&[f32])=if wide_detail {
            (&[105.0,82.0,85.0,55.0,55.0,55.0,65.0,44.0,76.0,64.0,50.0,112.0],
             &[0.10,0.02,0.10,0.14,0.14,0.14,0.14,0.03,0.06,0.05,0.03,0.05])
        } else {
            (&[105.0,82.0,70.0,46.0,46.0,50.0,54.0,44.0,57.0,112.0],
             &[0.15,0.04,0.15,0.12,0.12,0.12,0.12,0.03,0.07,0.08])
        };
        key_lane_widths(width-24.0,8.0,minimum,weight).into_iter().map(Column::initial).collect()
    } else {
        // Keep the original adaptive fallback for a very narrow list.
        let mut cols=vec![Column::auto(),Column::initial(220.0),Column::auto(),
            Column::auto(),Column::auto(),Column::auto(),Column::auto(),Column::auto(),Column::auto()];
        cols.push(Column::auto());
        cols
    };
    if wide_detail {
        ui.label(RichText::new(ctl_text("配额列：观测用量 / 运行态有效上限（— 未知）",
            "Quota columns: observed usage / effective runtime limit (— unknown)"))
            .small().color(palette.text_muted));
    }
    let sort_idx = cols.iter().position(|c| c.1 == Some(sort));
    let compact=ui.ctx().viewport_rect().height()<700.0;
    if compact {
        ui.spacing_mut().item_spacing.y=2.0;
        ui.spacing_mut().interact_size.y=20.0;
        ui.spacing_mut().button_padding.y=1.0;
    }
    let header_h = ui.spacing().interact_size.y + if compact {4.0}else{8.0};
    let row_h=if compact {23.0}else{30.0};
    let table=if compact {
        let body_h=compact_body_height(ui,row_h,rows.len(),header_h+15.0+horizontal_footer);
        let drag_to_scroll=key_scroll_source(ui,true).drag;
        crate::widgets::compact_data_table(ui,"keys_table",&cols_w,row_h,rows.len(),body_h)
            .drag_to_scroll(drag_to_scroll)
    } else {
        let max_h=ui.available_height().max(160.0);
        crate::widgets::data_table(ui,"keys_table",&cols_w,max_h)
    };

    let mut sort_clicked: Option<KeysSort> = None;
    let table = table.header(header_h, |mut header| {
        for (i, (label, key, sortable)) in cols.iter().enumerate() {
            let arrow = match sort_idx {
                Some(s) if s == i => {
                    if kui.sort_asc { " ↑" } else { " ↓" }
                }
                _ => "",
            };
            let text = RichText::new(format!("{label}{arrow}")).size(11.5).color(
                if sort_idx == Some(i) { palette.text } else { palette.text_muted },
            );
            let (_, resp) = header.col(|ui| {
                let r = ui.max_rect();
                ui.painter().hline(
                    r.x_range(),
                    r.bottom() - 0.5,
                    Stroke::new(1.0_f32, palette.border),
                );
                ui.label(text);
            });
            if *sortable && resp.clicked() {
                sort_clicked = *key;
            }
        }
    });

    table.body(|body| {
        body.rows(row_h, rows.len(), |mut row| {
            let row_idx=row.index();
            let (p, k) = rows[row_idx];
            row.col(|ui| {
                if compact&&!ui.is_sizing_pass()&&!whole_row_visible(ui.max_rect(),ui.clip_rect()) {return;}
                ui.label(RichText::new(&p.name).size(12.5));
            });
            let state = key_state_meta(kui, p, k);
            row.col(|ui| {
                if compact&&!ui.is_sizing_pass()&&!whole_row_visible(ui.max_rect(),ui.clip_rect()) {return;}
                // The table's internal child ID also includes the varying
                // sequential visible-row allocation. Scope interaction to
                // the exact row identity, so scrolling can't lose the click.
                let id=ui.id().with(("flat-key-id",&p.name,&k.key_id,row_idx));
                ui.scope_builder(egui::UiBuilder::new().id(id),|ui|{
                    if key_detail_button(ui, k).clicked() { show_key_detail(kui, p, k, &state.0); }
                });
            });
            row.col(|ui| { if !compact||ui.is_sizing_pass()||whole_row_visible(ui.max_rect(),ui.clip_rect()) {draw_key_state_cell(ui,&state);} });
            for (axis,counted,limit) in [("RPM",k.rpm_used,k.rpm_limit),("RPD",k.rpd_used,k.rpd_limit),
                ("TPM",k.tpm_used,k.tpm_limit),("TPD",k.tpd_used,k.tpd_limit)] {
                row.col(|ui| {
                if compact&&!ui.is_sizing_pass()&&!whole_row_visible(ui.max_rect(),ui.clip_rect()) {return;}
                    let used=counted.map(fmt_num).unwrap_or_else(||"—".into());
                    let text=if wide_detail {
                        format!("{used} / {}",limit.map(fmt_num).unwrap_or_else(||"—".into()))
                    } else { used };
                    ui.add(egui::Label::new(RichText::new(text)
                        .monospace().small().color(palette.text)).truncate())
                        .on_hover_text(quota_axis_tooltip(axis,counted,limit));
                });
            }
            row.col(|ui| {
                if compact&&!ui.is_sizing_pass()&&!whole_row_visible(ui.max_rect(),ui.clip_rect()) {return;}
                match &k.tier {
                    Some(t) => {
                        let c = if t == "free" { palette.green } else { palette.amber };
                        ui.label(RichText::new(t.as_str()).small().color(c));
                    }
                    None => {
                        ui.label(RichText::new("—").small().color(palette.text_muted));
                    }
                }
            });
            row.col(|ui| {
                if compact&&!ui.is_sizing_pass()&&!whole_row_visible(ui.max_rect(),ui.clip_rect()) {return;}
                match k.next_probe_at {
                    Some(at) => {
                        ui.label(RichText::new(fmt_time(Some(at))).small().color(palette.text));
                    }
                    None => {
                        ui.label(RichText::new("—").small().color(palette.text_muted));
                    }
                }
            });
            if wide_detail {
                row.col(|ui| { if !compact||ui.is_sizing_pass()||whole_row_visible(ui.max_rect(),ui.clip_rect()) {key_error(ui,k);} });
                row.col(|ui| {
                if compact&&!ui.is_sizing_pass()&&!whole_row_visible(ui.max_rect(),ui.clip_rect()) {return;}
                    ui.label(RichText::new(kui.key_display(&p.name,k).2.map(fmt_num).unwrap_or_else(||"—".into()))
                        .monospace().small().color(palette.text));
                });
            }
            row.col(|ui| {
                if compact&&!ui.is_sizing_pass()&&!whole_row_visible(ui.max_rect(),ui.clip_rect()) {return;}
                let id=ui.id().with(("flat-key-actions",&p.name,&k.key_id,row_idx));
                ui.scope_builder(egui::UiBuilder::new().id(id),|ui|{
                    draw_key_controls(ui, p, k, &state.0, base, cmd_tx, act_tx, picker_tx, kui, true);
                });
            });
        });
    });
    // 点表头：同列翻转向，异列换列（升序起步）——与模型页同一交互
    if let Some(s) = sort_clicked {
        if kui.sort == s {
            kui.sort_asc = !kui.sort_asc;
        } else {
            kui.sort = s;
            kui.sort_asc = true;
        }
    }
}

// ── 小部件 ───────────────────────────────────────────────────────────

fn primary_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    let palette = theme::graphite::palette(ui.ctx());
    ui.add(
        Button::new(RichText::new(label).color(palette.on_accent).size(13.0))
            .fill(palette.primary)
            .corner_radius(CornerRadius::same(6)),
    )
}

/// 白底描边按钮（freellmapi 的 outline 按钮）
fn outline_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    let palette = theme::graphite::palette(ui.ctx());
    ui.add(
        Button::new(RichText::new(label).color(palette.text).size(13.0))
            .fill(palette.card)
            .stroke(Stroke::new(1.0_f32, palette.border))
            .corner_radius(CornerRadius::same(6)),
    )
}

pub(crate) fn ctl_text(zh: &'static str, en: &'static str) -> &'static str {
    if i18n::is_zh() { zh } else { en }
}

/// Only migrated pages opt into the graphite content surface.
pub(crate) fn graphite_page<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    theme::graphite::page(ui, add)
}

pub(crate) fn control_heading(ui: &mut egui::Ui, title: &str, subtitle: &str, actions: impl FnOnce(&mut egui::Ui)) {
    let palette = theme::graphite::palette(ui.ctx());
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(title).size(22.0).strong().color(palette.text));
        if !subtitle.is_empty() {
            ui.label(RichText::new(subtitle).small().color(palette.text_muted));
        }
        actions(ui);
    });
    ui.add_space(8.0);
}

pub(crate) fn control_card(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    let palette = theme::graphite::palette(ui.ctx());
    Frame::new()
        .fill(palette.card)
        .stroke(Stroke::new(1.0, palette.border))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(11, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
}

fn segmented_flat(ui: &mut egui::Ui, options: &[&str], active: usize) -> usize {
    let mut selected = active;
    for (idx, name) in options.iter().enumerate() {
        if ui.selectable_label(idx == active, *name).clicked() {
            selected = idx;
        }
    }
    selected
}

fn badge(ui: &mut egui::Ui, text: &str) {
    let palette = theme::graphite::palette(ui.ctx());
    Frame::new()
        .fill(palette.secondary)
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(6, 1))
        .show(ui, |ui| {
            ui.label(RichText::new(text).small().color(palette.text_muted));
        });
}

// ── 格式化 ───────────────────────────────────────────────────────────

fn fmt_time(secs: Option<u64>) -> String {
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

fn fmt_latency(ms: Option<u64>) -> String {
    match ms {
        None => "—".to_string(),
        Some(m) if m >= 1000 => format!("{:.1} s", m as f64 / 1000.0),
        Some(m) => format!("{} ms", m),
    }
}

/// 冷却剩余时长格式化：<60s 显示秒，<1h 显示分秒，其余显示时分。
pub(crate) fn fmt_remaining(secs: u64) -> String {
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m{:02}s", secs / 60, secs % 60)
    } else {
        format!("{}h{}m", secs / 3600, (secs % 3600) / 60)
    }
}

fn provider_matches(p: &ProviderView, filter: usize) -> bool {
    match filter {
        1 => p.computed_status == "healthy",
        2 => matches!(
            p.computed_status.as_str(),
            "degraded" | "exhausted" | "unhealthy"
        ),
        3 => p.computed_status == "disabled",
        _ => true,
    }
}

fn short(x: &str, n: usize) -> String {
    if x.chars().count() <= n {
        x.to_string()
    } else {
        format!("{}…", x.chars().take(n).collect::<String>())
    }
}

fn brief(body: &str) -> String {
    if body.contains("\"success\":true") || body.contains("\"success\": true") {
        i18n::t("成功").to_string()
    } else {
        short(body, 60)
    }
}

#[cfg(test)]
mod radar_draft_tests {
    use super::*;
    #[test]
    fn radar_draft_does_not_infer_endpoint_price_or_activation() {
        let draft = AddProvider::radar_draft("nvidia", "nvidia");
        assert_eq!(draft.name, "nvidia");
        assert_eq!(provider_kinds()[draft.kind].0, "nvidia");
        assert!(draft.base_url.is_empty() && draft.key.is_empty());
        assert!(!draft.enabled && draft.paid.is_none());
        let unknown = AddProvider::radar_draft("bad/name", "requires_review");
        assert!(unknown.name.is_empty() && unknown.base_url.is_empty() && !unknown.enabled && unknown.paid.is_none());
        let manual=AddProvider::new();
        assert!(!manual.enabled && manual.paid.is_none());
    }
}

#[cfg(test)]
mod key_switch_ui_tests {
    use super::*;

    #[test]
    fn historical_401_does_not_claim_current_credential_failure() {
        let mut key = KeyView { status: "available".into(), last_error_status: Some(401), ..Default::default() };
        assert_eq!(key_display_state(&key, Some(false), Some(false), None, false), KeyDisplayState::Available);
        key.availability_reason = Some("auth_failed".into());
        assert_eq!(key_display_state(&key, Some(true), Some(false), None, false), KeyDisplayState::InvalidCredential);
        assert_eq!(key_display_state(&key, Some(true), Some(false), Some(2), false), KeyDisplayState::Draining(2));
    }

    #[test]
    fn cooldown_requires_current_cooldown_and_never_overrides_operator_stop() {
        let key = KeyView { status: "cooldown".into(), cooldown_until: Some(120), ..Default::default() };
        assert_eq!(remaining_cooldown(&key, Some(false), Some(false), 100), Some(20));
        assert_eq!(remaining_cooldown(&key, Some(false), Some(false), 140), Some(0));
        assert_eq!(remaining_cooldown(&key, Some(true), Some(false), 100), None);
        assert_eq!(remaining_cooldown(&key, Some(false), Some(true), 100), None);
    }

    #[test]
    fn historical_or_legacy_clear_key_is_not_rendered_as_a_mask() {
        assert_eq!(key_mask_for_display("abcd...ef12"), "••••ef12");
        assert_eq!(key_mask_for_display("••••ef12"), "••••ef12");
        assert_eq!(key_mask_for_display("fixture-not-a-published-secret"), "••••");
        assert_eq!(key_mask_for_display(""), "••••");
    }

    #[test]
    fn draining_requires_verified_disabled_state_and_positive_count() {
        assert_eq!(draining_count(Some(true), Some(2)), Some(2));
        assert_eq!(draining_count(Some(false), Some(2)), None);
        assert_eq!(draining_count(None, Some(2)), None);
        assert_eq!(draining_count(Some(true), None), None);
        assert_eq!(draining_count(Some(true), Some(0)), None);
    }

    #[test]
    fn old_snapshot_cannot_revert_a_confirmed_key_state_and_fresh_snapshot_ends_drain() {
        let mut ui = KeysUi::default();
        let confirmed = Instant::now();
        ui.key_reads.entry("p".into()).or_default().insert("fp".into(), (confirmed,
            Some(crate::gateway::KeyOperatorState { disabled: true, disabled_by_config: Some(false), in_flight: Some(1) })));
        let mut snapshot = Snapshot {
            sample_started: Some(confirmed - std::time::Duration::from_millis(1)),
            providers: vec![ProviderView { name: "p".into(), keys: vec![
                KeyView { key_id: "fp".into(), operator_disabled: Some(false), in_flight: Some(0), ..Default::default() }
            ], ..Default::default() }], ..Default::default()
        };
        ui.observe_key_snapshot(&snapshot);
        assert_eq!(ui.key_display("p", &snapshot.providers[0].keys[0]), (Some(true), Some(false), Some(1)));
        snapshot.sample_started = Some(confirmed + std::time::Duration::from_millis(1));
        snapshot.providers[0].keys[0].operator_disabled = Some(true);
        ui.observe_key_snapshot(&snapshot);
        assert_eq!(ui.key_display("p", &snapshot.providers[0].keys[0]), (Some(true), None, Some(0)));
    }

    fn click_event(pos: egui::Pos2, pressed: bool) -> Vec<egui::Event> {
        vec![egui::Event::PointerMoved(pos), egui::Event::PointerButton {
            pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE,
        }]
    }

    fn frame(ctx: &egui::Context, ui: &KeysUi, provider: &ProviderView, key: &KeyView,
             events: Vec<egui::Event>) -> (egui::Pos2, Option<bool>, bool) {
        let mut clicked = None;
        let mut rect = egui::Rect::NOTHING;
        let output = ctx.run_ui(egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 460.0))),
            events, ..Default::default()
        }, |root| {
            egui::CentralPanel::default().show_inside(root, |root| {
                let (resp, desired_disabled) = ui.key_switch_widget(root, provider, key);
                rect = resp.rect;
                clicked = resp.changed().then_some(desired_disabled);
            });
        });
        fn track_color(shape: &egui::Shape, rect: egui::Rect) -> Option<Color32> {
            match shape {
                egui::Shape::Rect(b) if b.rect == rect && b.rect.size() == egui::vec2(26.0, 15.0) => Some(b.fill),
                egui::Shape::Vec(items) => items.iter().find_map(|item| track_color(item, rect)),
                _ => None,
            }
        }
        let color = output.shapes.iter().find_map(|shape| track_color(&shape.shape, rect))
            .expect("actual shared grouped key switch painted its track");
        (rect.center(), clicked, color == theme::GREEN)
    }

    #[test]
    fn grouped_key_switch_click_waits_for_authoritative_result() {
        let ctx = egui::Context::default();
        let mut state = KeysUi { key_runtime_accessible: true, ..Default::default() };
        let provider = ProviderView { name: "one".into(), ..Default::default() };
        let key = KeyView { key_id: "fp".into(), operator_disabled: Some(false),
            disabled_by_config: Some(false), ..Default::default() };
        let (pos, click, on) = frame(&ctx, &state, &provider, &key, vec![]);
        assert_eq!((click, on), (None, true));
        assert_eq!(frame(&ctx, &state, &provider, &key, click_event(pos, true)).1, None);
        let (_, desired, on) = frame(&ctx, &state, &provider, &key, click_event(pos, false));
        assert_eq!((desired, on), (Some(true), true), "send disable but still paint confirmed enabled");

        // Use the same result receiver consumed by App. No network or desktop input.
        let (tx, rx) = std::sync::mpsc::channel();
        state.key_switch = Some(PendingKeySwitch {
            provider: provider.name.clone(), fingerprint: key.key_id.clone(), masked: "masked".into(),
            desired: desired.unwrap(), rx,
        });
        frame(&ctx, &state, &provider, &key, click_event(pos, true));
        assert_eq!(frame(&ctx, &state, &provider, &key, click_event(pos, false)).1, None);
        tx.send(crate::gateway::KeyToggleUpdate {
            live_completed_at: Instant::now(), write: Ok(GatePersistence::AppliedNotSaved),
            live: Ok(crate::gateway::KeyOperatorState { disabled: true, disabled_by_config: Some(false),
                in_flight: Some(1) }),
        }).unwrap();
        assert_eq!(state.poll_key_switch().unwrap().unwrap().1, AMBER);
        let (_, click, on) = frame(&ctx, &state, &provider, &key, vec![]);
        assert_eq!((click, on), (None, false));
        // The list uses this same authoritative state and displays its drain count.
        let (disabled, _, count) = state.key_display(&provider.name, &key);
        assert_eq!(draining_count(disabled, count), Some(1));
    }

    #[test]
    fn grouped_key_switch_cannot_click_config_locked_or_unsupported() {
        let provider = ProviderView { name: "one".into(), ..Default::default() };
        for (disabled, config, accessible) in [
            (Some(true), Some(true), true), (Some(false), None, true),
            (None, Some(false), true), (Some(false), Some(false), false),
        ] {
            let ctx = egui::Context::default();
            let state = KeysUi { key_runtime_accessible: accessible, ..Default::default() };
            let key = KeyView { key_id: "fp".into(), operator_disabled: disabled,
                disabled_by_config: config, ..Default::default() };
            let (pos, _, on) = frame(&ctx, &state, &provider, &key, vec![]);
            frame(&ctx, &state, &provider, &key, click_event(pos, true));
            let (_, desired, newly_on) = frame(&ctx, &state, &provider, &key, click_event(pos, false));
            assert_eq!((desired, newly_on), (None, on));
        }
    }
}

#[cfg(test)]
mod runtime_workbench_tests {
    use super::*;
    use crate::dashboard_page::compact_layout_test_support as layout;
    use egui::{Pos2,Rect,Vec2};

    fn key(id:&str,masked:&str,n:Option<u64>)->KeyView {
        KeyView{key_id:id.into(),masked:masked.into(),status:"available".into(),
            operator_disabled:Some(false),disabled_by_config:Some(false),
            rpm_used:n, rpd_used:Some(0),tpm_used:None,tpd_used:Some(0),..Default::default()}
    }

    #[test]
    fn quota_observations_preserve_distinct_unknown_limit_and_explicit_zero() {
        let text=quota_axis_tooltip("RPM",Some(0),None);
        assert!(text.contains("0")&&text.contains("—"));
        let text=quota_axis_tooltip("TPM",None,Some(1200));
        assert!(text.contains("—")&&text.contains("1,200"));
        let mut k=key("fixture","••••SAFE",Some(0));
        k.rpm_limit=Some(20);k.tpm_limit=None;k.rpd_limit=Some(0);k.tpd_limit=Some(4000);
        let provider=ProviderView{name:"p".into(),..Default::default()};
        let mut ui=KeysUi::default();
        show_key_detail(&mut ui,&provider,&k,"fixture");
        let d=ui.detail.as_ref().unwrap();
        assert_eq!((d.rpm_used,d.rpm_limit,d.tpm_limit,d.rpd_limit,d.tpd_limit),
            (Some(0),Some(20),None,Some(0),Some(4000)));
        assert!(d.data.is_none()&&!d.loading);
    }

    #[test]
    fn workspace_key_identity_reconciles_by_provider_and_unique_fingerprint() {
        let a=key("fingerprint-a","••••SAME",Some(1));
        let b=key("fingerprint-b","••••SAME",Some(2));
        let duplicate=key("fingerprint-b","••••DIFF",Some(3));
        let no_id=key("","legacy-unmasked-canary",None);
        let mut state=KeysUi::default();
        state.workspace_key=Some(b.key_id.clone());
        assert_eq!(workspace_current_key(&mut state,&[&a,&b]).unwrap().rpm_used,Some(2));
        assert_eq!(workspace_current_key(&mut state,&[&b,&a]).unwrap().rpm_used,Some(2));
        assert_eq!(workspace_current_key(&mut state,&[&a,&b,&duplicate]).unwrap().key_id,a.key_id);
        assert!(workspace_current_key(&mut state,&[&no_id,&b,&duplicate]).is_none());
        assert!(state.workspace_key.is_none());
    }

    #[test]
    fn keys_empty_text_distinguishes_known_empty_unknown_and_filtered() {
        let base = ProviderView::default();
        // 已知空：报告 0 + 数组已返回且为空
        let known = ProviderView {
            total_keys_reported: Some(0),
            keys_reported: true,
            ..base.clone()
        };
        assert!(keys_empty_text(&known).contains("暂无密钥"));
        assert_eq!(total_keys_badge(&known), "0");
        // 未知：字段缺失/非法（total_keys 默认 0）不得假称暂无
        let unknown = ProviderView::default();
        assert!(keys_empty_text(&unknown).contains("未知，不等于为空"));
        assert_eq!(total_keys_badge(&unknown), "?");
        // 未知：报告总数 >0 但返回列表为空，证据不一致，保留明确总数
        let inconsistent = ProviderView {
            total_keys: 3,
            total_keys_reported: Some(3),
            keys_reported: true,
            ..base.clone()
        };
        let text = keys_empty_text(&inconsistent);
        assert!(text.contains("报告共 3 把") && text.contains("列表为空") && text.contains("未知"), "{text}");
        // 未知：报告总数 >0 但列表未返回，保留明确总数
        let list_missing = ProviderView {
            total_keys: 3,
            total_keys_reported: Some(3),
            keys_reported: false,
            ..base.clone()
        };
        let text = keys_empty_text(&list_missing);
        assert!(text.contains("报告共 3 把") && text.contains("未返回密钥列表") && text.contains("未知"), "{text}");
        let two_keys = || vec![key("fp-x1", "••••X001", Some(1)), key("fp-x2", "••••X002", Some(2))];
        // 筛选空：报告数与返回数一致，只说已返回条目
        let filtered = ProviderView {
            total_keys: 2,
            total_keys_reported: Some(2),
            keys_reported: true,
            keys: two_keys(),
            ..base.clone()
        };
        let text = keys_empty_text(&filtered);
        assert!(text.contains("筛选") && text.contains("已返回 2 条") && !text.contains("报告共"), "{text}");
        // 筛选空：total 缺失 + 列表非空，不得把返回数冒充报告总数
        let no_total = ProviderView {
            keys_reported: true,
            keys: two_keys(),
            ..base.clone()
        };
        let text = keys_empty_text(&no_total);
        assert!(text.contains("已返回 2 条") && text.contains("未报告总数") && !text.contains("报告共"), "{text}");
        assert_eq!(total_keys_badge(&no_total), "?");
        // 筛选空：报告数与返回条目数不一致，两数分开标明
        let mismatch = ProviderView {
            total_keys: 5,
            total_keys_reported: Some(5),
            keys_reported: true,
            keys: two_keys(),
            ..base
        };
        let text = keys_empty_text(&mismatch);
        assert!(text.contains("已返回 2 条") && text.contains("报告共 5 把") && text.contains("不一致"), "{text}");
    }

    #[test]
    fn mounted_compact_detail_quota_entry_reads_only_the_exact_runtime_fingerprint() {
        use crate::kernel::gateway::key_quota::{fixtures::*, ManualLimits, QuotaTarget};
        use std::{io::{BufRead,BufReader,Write},net::TcpListener,time::Duration,thread};
        let listener=TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let base=format!("http://{}",listener.local_addr().unwrap());
        let target=QuotaTarget::new(&base,"fixture/provider",ID).unwrap();
        let receipt=body(&target,None,ManualLimits::default(),true,false).to_string();
        let worker=thread::spawn(move||{
            let deadline=Instant::now()+Duration::from_secs(5);
            let mut socket=loop{match listener.accept(){
                Ok((socket,_))=>break socket,
                Err(e) if e.kind()==std::io::ErrorKind::WouldBlock && Instant::now()<deadline=>thread::sleep(Duration::from_millis(5)),
                Err(e)=>panic!("synthetic quota entry: {e}"),
            }};
            socket.set_nonblocking(false).unwrap();
            socket.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut reader=BufReader::new(&socket);
            let mut line=String::new();
            reader.read_line(&mut line).unwrap();
            assert_eq!(line.trim(),format!("GET /admin/providers/fixture%2Fprovider/keys/{ID}/quota HTTP/1.1"));
            loop{line.clear();assert!(reader.read_line(&mut line).unwrap()>0);if line=="\r\n"{break;}}
            drop(reader);
            write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{receipt}",receipt.len()).unwrap();
            // Opening the modal cannot itself issue a PUT or retry.
            assert!(matches!(listener.accept(),Err(e) if e.kind()==std::io::ErrorKind::WouldBlock));
        });
        let p=ProviderView{name:"fixture/provider".into(),keys_reported:true,keys:vec![
            key("key-aaaaaaaaaaaaaaaa","••••SAME",Some(1)),key(ID,"••••SAME",Some(2)),
        ],..Default::default()};
        let snap=Snapshot{ok:true,providers:vec![p.clone()],..Default::default()};
        let mut state=KeysUi{key_runtime_accessible:true,quota_origin:Some(base.clone()),..Default::default()};
        show_key_detail(&mut state,&p,&p.keys[1],"fixture");
        assert_eq!(state.detail.as_ref().unwrap().quota_target.as_ref(),Some(&target));
        let ctx=egui::Context::default();
        crate::theme::apply_light(&ctx);
        let (cmd,_cmd_rx)=std::sync::mpsc::channel();
        let (act,_act_rx)=std::sync::mpsc::channel();
        let (ex,_ex_rx)=std::sync::mpsc::channel();
        let (picker,_picker_rx)=std::sync::mpsc::channel();
        let render=|state:&mut KeysUi,events|ctx.run_ui(egui::RawInput{
            screen_rect:Some(Rect::from_min_size(Pos2::ZERO,Vec2::new(900.0,560.0))),events,
            ..Default::default()
        },|_ui|crate::dialogs::show(&ctx,&snap,&base,&cmd,&act,&ex,&picker,state));
        render(&mut state,vec![]);
        let initial=render(&mut state,vec![]);
        let click=layout::text(&initial.shapes,ctl_text("配额策略","Quota policy")).center();
        let pointer=|pressed|egui::Event::PointerButton{pos:click,pressed,button:egui::PointerButton::Primary,modifiers:egui::Modifiers::NONE};
        render(&mut state,vec![egui::Event::PointerMoved(click),pointer(true)]);
        render(&mut state,vec![pointer(false)]);
        assert_eq!(state.quota.target(),Some(&target));
        assert!(state.detail.is_none());
        worker.join().unwrap();
        let deadline=Instant::now()+Duration::from_secs(3);
        while state.quota.busy() && Instant::now()<deadline {
            thread::sleep(Duration::from_millis(5));
            render(&mut state,vec![]);
        }
        assert!(!state.quota.busy());
        assert_eq!(state.quota.target(),Some(&target));
        state.close_quota_scope();
        assert!(state.quota.target().is_none());
    }

    #[test]
    fn runtime_workbench_keeps_masked_selection_and_actions_across_widths() {
        for dark in [false,true] {
            let ctx=egui::Context::default();
            crate::theme::apply_light(&ctx);
            crate::theme::set_graphite(&ctx,dark);
            let snap=Snapshot {ok:true,providers:vec![
                ProviderView{name:"fixture-provider-a".into(),computed_status:"healthy".into(),total_keys:2,
                    keys:vec![key("fp-a1","••••A001",Some(11)),key("fp-a2","••••A002",Some(22))],..Default::default()},
                ProviderView{name:"fixture-provider-b".into(),computed_status:"degraded".into(),total_keys:2,
                    keys:vec![key("fp-b1","••••B001",Some(33)),key("fp-b2","••••B002",Some(1_303_000_000))],..Default::default()},
            ],..Default::default()};
            let mut state=KeysUi{io:ConfigIo::new("fixture-only-local-config"),..Default::default()};
            let (cmd,cmd_rx)=std::sync::mpsc::channel();
            let (act,act_rx)=std::sync::mpsc::channel();
            let (ex,_ex_rx)=std::sync::mpsc::channel();
            let (copy,_copy_rx)=std::sync::mpsc::channel();
            let (legacy,_legacy_rx)=std::sync::mpsc::channel();
            let (picker,picker_rx)=std::sync::mpsc::channel();
            let render=|state:&mut KeysUi,width:f32,events|ctx.run_ui(egui::RawInput{
                screen_rect:Some(Rect::from_min_size(Pos2::ZERO,Vec2::new(width,1400.0))),
                events,..Default::default()
            },|ui|show(ui,&snap,"fixture-only",false,&cmd,&act,&ex,&copy,&legacy,&picker,state));
            render(&mut state,1600.0,Vec::new());
            let first=render(&mut state,1600.0,Vec::new());
            let target=layout::text(&first.shapes,"fixture-provider-b").center();
            let pointer=|pos,pressed|egui::Event::PointerButton{pos,pressed,
                button:egui::PointerButton::Primary,modifiers:egui::Modifiers::NONE};
            render(&mut state,1600.0,vec![egui::Event::PointerMoved(target),pointer(target,true)]);
            render(&mut state,1600.0,vec![pointer(target,false)]);
            let after_provider=render(&mut state,1600.0,Vec::new());
            assert_eq!(state.workspace_provider.as_deref(),Some("fixture-provider-b"));
            let target=layout::text(&after_provider.shapes,"••••B002").center();
            render(&mut state,1600.0,vec![egui::Event::PointerMoved(target),pointer(target,true)]);
            render(&mut state,1600.0,vec![pointer(target,false)]);
            for width in [1600.0,900.0,560.0] {
                render(&mut state,width,Vec::new());
                let frame=render(&mut state,width,Vec::new());
                assert_eq!(state.workspace_provider.as_deref(),Some("fixture-provider-b"));
                assert_eq!(state.workspace_key.as_deref(),Some("fp-b2"));
                layout::text(&frame.shapes,i18n::t("刷新模型"));
                layout::text(&frame.shapes,ctl_text("上次：启用","Last: enabled"));
                if width>=1160.0 {
                    layout::text(&frame.shapes,i18n::t("密钥详情"));
                    layout::text(&frame.shapes,"1,303,000,000");
                } else {
                    layout::text(&frame.shapes,ctl_text("所选密钥详情","Selected key details"));
                }
                layout::text(&frame.shapes,"RPM 1,303,000,000");
                layout::text(&frame.shapes,"TPM —");
                layout::text(&frame.shapes,"RPD 0");
                layout::text(&frame.shapes,"TPD 0");
            }
            // Actual compact workbench selection opens the same masked snapshot
            // modal without scrolling to a second detail card.
            let render_short=|state:&mut KeysUi,events|ctx.run_ui(egui::RawInput{
                screen_rect:Some(Rect::from_min_size(Pos2::ZERO,Vec2::new(900.0,560.0))),
                events,..Default::default()
            },|ui|show(ui,&snap,"fixture-only",false,&cmd,&act,&ex,&copy,&legacy,&picker,state));
            render_short(&mut state,Vec::new());
            let short=render_short(&mut state,Vec::new());
            let detail=layout::text(&short.shapes,ctl_text("所选密钥详情","Selected key details")).center();
            render_short(&mut state,vec![egui::Event::PointerMoved(detail),pointer(detail,true)]);
            render_short(&mut state,vec![pointer(detail,false)]);
            let detail=state.detail.as_ref().expect("read-only detail opened");
            assert_eq!(detail.masked,"••••B002");
            assert_eq!(detail.rpm_used,Some(1_303_000_000));
            assert!(detail.tpm_used.is_none() && detail.data.is_none() && !detail.loading);
            let render_modal=|state:&mut KeysUi|ctx.run_ui(egui::RawInput{
                screen_rect:Some(Rect::from_min_size(Pos2::ZERO,Vec2::new(900.0,560.0))),
                ..Default::default()
            },|_ui|crate::dialogs::show(&ctx,&snap,"fixture-only",&cmd,&act,&ex,&picker,state));
            render_modal(&mut state);render_modal(&mut state);
            let modal=render_modal(&mut state);
            layout::text(&modal.shapes,i18n::t("密钥详情"));
            layout::text(&modal.shapes,"1,303,000,000");
            layout::text(&modal.shapes,i18n::t("下次探测"));
            layout::text(&modal.shapes,ctl_text("打开时剩余冷却","Cooldown at opening"));
            layout::text(&modal.shapes,i18n::t("关闭"));
            state.detail=None;
            // An offline model-refresh button is painted but cannot send
            // anything; cached details remain navigable.
            render(&mut state,1600.0,Vec::new());
            let offline=render(&mut state,1600.0,Vec::new());
            let refresh=layout::text(&offline.shapes,i18n::t("刷新模型")).center();
            render(&mut state,1600.0,vec![egui::Event::PointerMoved(refresh),pointer(refresh,true)]);
            render(&mut state,1600.0,vec![pointer(refresh,false)]);
            assert!(state.picker.is_none());
            assert!(state.detail.is_none() && state.loaded_at.is_none() && state.configured_keys.is_empty());
            assert!(cmd_rx.try_recv().is_err()&&act_rx.try_recv().is_err()&&picker_rx.try_recv().is_err());
        }
    }

    #[test]
    fn key_list_and_group_use_real_width_without_losing_controls_or_quota_evidence() {
        for dark in [false,true] {
            for (width,height) in [(1600.0,1000.0),(900.0,560.0)] {
                for list_mode in [false,true] {
                    let ctx=egui::Context::default();
                    crate::theme::apply_light(&ctx);
                    crate::theme::set_graphite(&ctx,dark);
                    let mut k=key("fp-layout","••••Q001",Some(0));
                    k.rpm_limit=Some(60); k.tpm_used=None; k.tpm_limit=Some(100_000);
                    k.rpd_used=Some(37); k.rpd_limit=None;
                    k.tpd_used=Some(7_777); k.tpd_limit=Some(88_888);
                    k.last_error_status=Some(429);
                    let snap=Snapshot{ok:true,providers:vec![ProviderView{
                        name:"fixture-provider-layout".into(),computed_status:"healthy".into(),
                        total_keys:1,total_keys_reported:Some(1),keys_reported:true,
                        keys:vec![k],..Default::default()}],..Default::default()};
                    let mut state=KeysUi{list_mode,io:ConfigIo::new("fixture-only-local-config"),..Default::default()};
                    let (cmd,cmd_rx)=std::sync::mpsc::channel();
                    let (act,act_rx)=std::sync::mpsc::channel();
                    let (ex,_ex_rx)=std::sync::mpsc::channel();
                    let (copy,_copy_rx)=std::sync::mpsc::channel();
                    let (legacy,_legacy_rx)=std::sync::mpsc::channel();
                    let (picker,picker_rx)=std::sync::mpsc::channel();
                    let render=|state:&mut KeysUi,events|ctx.run_ui(egui::RawInput{
                        screen_rect:Some(Rect::from_min_size(Pos2::ZERO,Vec2::new(width,height))),
                        events,..Default::default()
                    },|ui|show(ui,&snap,"fixture-only",false,&cmd,&act,&ex,&copy,&legacy,&picker,state));
                    render(&mut state,Vec::new());
                    let frame=render(&mut state,Vec::new());
                    let mask=layout::text(&frame.shapes,"••••Q001");
                    let action=layout::text(&frame.shapes,ctl_text("上次：启用","Last: enabled"));
                    if list_mode {
                        let operation=layout::text(&frame.shapes,i18n::t("操作"));
                        assert!(operation.left()>width*0.80,
                            "operation header left behind unused table width: {operation:?} at {width}");
                        assert!(action.left()>width*0.80 && action.right()<width-7.0,
                            "action not visible in the far-right data lane: {action:?}");
                        let rpm=layout::text(&frame.shapes,if width>=1160.0 {"0 / 60"} else {"0"});
                        let tpd=layout::text(&frame.shapes,if width>=1160.0 {"7,777 / 88,888"} else {"7,777"});
                        assert!(tpd.left()>rpm.right()+110.0,"quota columns collapsed: {rpm:?} {tpd:?}");
                        if width>=1160.0 {
                            layout::text(&frame.shapes,"— / 100,000");
                            layout::text(&frame.shapes,"37 / —");
                            layout::text(&frame.shapes,"HTTP 429");
                        }
                    } else {
                        let rpm=layout::text(&frame.shapes,"RPM 0");
                        let tpm=layout::text(&frame.shapes,"TPM —");
                        let rpd=layout::text(&frame.shapes,"RPD 37");
                        let tpd=layout::text(&frame.shapes,"TPD 7,777");
                        layout::text(&frame.shapes,"HTTP 429");
                        assert!(rpm.right()<tpm.left() && tpm.right()<rpd.left() && rpd.right()<tpd.left());
                        let required=if width>=1160.0 {550.0}else{360.0};
                        assert!(tpd.left()-rpm.left()>required,
                            "group quota columns collapsed into left strip: {rpm:?} {tpd:?}");
                        assert!(action.left()>mask.left()+required && action.right()<width-7.0,
                            "group action not visible in right lane: {mask:?} {action:?}");
                        if width>=1160.0 {
                            layout::text(&frame.shapes,"/ 60");
                            layout::text(&frame.shapes,"/ 100,000");
                            layout::text(&frame.shapes,"/ 88,888");
                        } else {
                            layout::text(&frame.shapes,ctl_text("所选密钥详情","Selected key details"));
                        }
                    }
                    // A click on the actual rendered mask still opens the same
                    // redacted read-only snapshot (wide group uses inspector).
                    if list_mode || width<1160.0 {
                        let pos=mask.center();
                        let pointer=|pressed|egui::Event::PointerButton{pos,pressed,
                            button:egui::PointerButton::Primary,modifiers:egui::Modifiers::NONE};
                        render(&mut state,vec![egui::Event::PointerMoved(pos),pointer(true)]);
                        render(&mut state,vec![pointer(false)]);
                        let detail=state.detail.as_ref().expect("masked detail opened");
                        assert_eq!(detail.masked,"••••Q001");
                        assert_eq!((detail.rpm_used,detail.rpm_limit,detail.tpm_used,detail.tpm_limit),
                            (Some(0),Some(60),None,Some(100_000)));
                        assert!(detail.data.is_none() && !detail.loading);
                    }
                    assert!(!state.local_editor_active());
                    assert!(cmd_rx.try_recv().is_err() && act_rx.try_recv().is_err() && picker_rx.try_recv().is_err());
                }
            }
        }
    }

    #[test]
    fn compact_key_scroll_source_keeps_native_wheel_scrollbars_and_observed_touch_pan() {
        use egui::containers::scroll_area::ScrollSource;
        let ctx=egui::Context::default();
        let _=ctx.run_ui(egui::RawInput::default(),|ui|{
            assert_eq!(key_scroll_source(ui,true),ScrollSource::SCROLL_BAR|ScrollSource::MOUSE_WHEEL);
            assert_eq!(key_scroll_source(ui,false),ScrollSource::ALL);
        });
        let _=ctx.run_ui(egui::RawInput{events:vec![egui::Event::Touch {
            device_id:egui::TouchDeviceId(1),id:egui::TouchId(1),
            phase:egui::TouchPhase::Start,pos:egui::pos2(10.0,10.0),force:None,
        }],..Default::default()},|ui|{
            assert!(ui.input(|i|i.has_touch_screen()));
            assert_eq!(key_scroll_source(ui,true),ScrollSource::ALL);
        });
    }

    #[test]
    fn narrow_key_views_show_complete_dense_rows_and_scroll_to_last_key_without_partial_evidence() {
        fn painted(shape:&egui::Shape,clip:Rect,label:&str,out:&mut Vec<Rect>) {
            match shape {
                egui::Shape::Text(t) if t.galley.text()==label=>{
                    let bounds=t.galley.rect.translate(t.pos.to_vec2());
                    assert!(clip.expand(1.0).contains_rect(bounds)&&!t.galley.elided,
                        "partial evidence {label} {bounds:?} outside {clip:?}");
                    out.push(bounds);
                }
                egui::Shape::Vec(xs)=>for child in xs {painted(child,clip,label,out)},
                _=>(),
            }
        }
        fn evidence(shapes:&[egui::epaint::ClippedShape],label:&str)->Vec<Rect> {
            let mut out=Vec::new();
            for shape in shapes {painted(&shape.shape,shape.clip_rect,label,&mut out);}
            out
        }
        for dark in [false,true] {
            for list_mode in [true,false] {
                let ctx=egui::Context::default();
                crate::theme::apply_light(&ctx);
                crate::theme::set_graphite(&ctx,dark);
                let dense:Vec<KeyView>=(1..=20).map(|n| {
                    let mut k=key(&format!("fp-dense-{n:03}"),&format!("••••D{n:03}"),Some(1000+n));
                    k.tpm_used=Some(2000+n); k.rpd_used=Some(3000+n); k.tpd_used=Some(4000+n);
                    k.rpm_limit=Some(9000); k.tpm_limit=None; k.rpd_limit=Some(0); k.tpd_limit=Some(8000);
                    k
                }).collect();
                let snap=Snapshot{ok:true,providers:vec![ProviderView{
                    name:"fixture-dense".into(),computed_status:"healthy".into(),total_keys:20,
                    total_keys_reported:Some(20),keys_reported:true,keys:dense,..Default::default()
                }],..Default::default()};
                let mut state=KeysUi{list_mode,io:ConfigIo::new("fixture-only-local-config"),..Default::default()};
                let (cmd,cmd_rx)=std::sync::mpsc::channel();
                let (act,act_rx)=std::sync::mpsc::channel();
                let (ex,_ex_rx)=std::sync::mpsc::channel();
                let (copy,_copy_rx)=std::sync::mpsc::channel();
                let (legacy,_legacy_rx)=std::sync::mpsc::channel();
                let (picker,picker_rx)=std::sync::mpsc::channel();
                let render=|state:&mut KeysUi,events|ctx.run_ui(egui::RawInput{
                    screen_rect:Some(Rect::from_min_size(Pos2::ZERO,Vec2::new(900.0,560.0))),
                    events,..Default::default()
                },|ui|show(ui,&snap,"fixture-only",false,&cmd,&act,&ex,&copy,&legacy,&picker,state));
                let assert_rows=|shapes:&[egui::epaint::ClippedShape]| {
                    let mut all=Vec::new();
                    let actions=evidence(shapes,ctl_text("上次：启用","Last: enabled"));
                    let menus=evidence(shapes,"···");
                    for n in 1u64..=20 {
                        let mask=evidence(shapes,&format!("••••D{n:03}"));
                        let axes=[("RPM",1000+n),("TPM",2000+n),("RPD",3000+n),("TPD",4000+n)];
                        let cells:Vec<_>=axes.into_iter().map(|(axis,used)|{
                            let value=fmt_num(used);
                            evidence(shapes,&if list_mode {value}else{format!("{axis} {value}")})
                        }).collect();
                        if mask.is_empty() {
                            assert!(cells.iter().all(Vec::is_empty),"dangling quota for hidden row {n}");
                            continue;
                        }
                        assert_eq!(mask.len(),1);
                        assert!(cells.iter().all(|v|v.len()==1),"missing quota cell in row {n}");
                        let bounds=mask[0];
                        assert!(actions.iter().any(|action|
                            (action.center().y-bounds.center().y).abs()<12.0&&action.left()>bounds.right()),
                            "complete row {n} lacks visible action");
                        assert!(menus.iter().any(|menu|
                            (menu.center().y-bounds.center().y).abs()<12.0&&menu.left()>bounds.right()),
                            "complete row {n} lacks visible action menu");
                        all.push((n,bounds));
                    }
                    all
                };
                render(&mut state,Vec::new()); render(&mut state,Vec::new());
                let first=render(&mut state,Vec::new());
                let rows=assert_rows(&first.shapes);
                let count=rows.len();
                // Conservative minimums: the physical window remains a
                // separate gate and measured counts are recorded by this test.
                assert!(count>=(if list_mode{8}else{6}),"initial complete rows: list={list_mode},count={count}");
                assert_eq!(rows.iter().map(|(n,_)|*n).collect::<Vec<_>>(),(1..=count as u64).collect::<Vec<_>>());
                assert!(count<20);
                eprintln!("900x560 measured complete initial rows list={list_mode} dark={dark}: {count}");
                let first_mask=rows[0].1;
                layout::text(&first.shapes,ctl_text("＋ 添加渠道（本机）","+ Add provider (local)"));
                layout::text(&first.shapes,ctl_text("＋ 添加密钥（本机）","+ Add keys (local)"));
                let wheel=|phase,delta|egui::Event::MouseWheel{unit:egui::MouseWheelUnit::Point,
                    delta,phase,modifiers:egui::Modifiers::NONE};
                render(&mut state,vec![egui::Event::PointerMoved(first_mask.center()),
                    wheel(egui::TouchPhase::Start,Vec2::ZERO),wheel(egui::TouchPhase::Move,Vec2::new(0.0,-4000.0))]);
                render(&mut state,vec![wheel(egui::TouchPhase::End,Vec2::ZERO)]);
                for _ in 0..12 {render(&mut state,Vec::new());}
                let previous=render(&mut state,Vec::new());
                let last=render(&mut state,Vec::new());
                assert_eq!(assert_rows(&previous.shapes),assert_rows(&last.shapes),"virtual row geometry still moving before click");
                let reached=assert_rows(&last.shapes);
                assert_eq!(reached.last().map(|(n,_)|*n),Some(20),"last row must scroll into view completely");
                let mask=reached.last().unwrap().1;
                let menu_text=evidence(&last.shapes,"···").into_iter().find(|menu|
                    (menu.center().y-mask.center().y).abs()<12.0&&menu.left()>mask.right())
                    .expect("last row action menu");
                let menu_rect=ctx.data(|d|d.get_temp::<Rect>(egui::Id::new(("key-hit-probe","row-menu","fp-dense-020"))))
                    .expect("last key real menu Response not registered");
                assert!(menu_rect.expand(0.5).contains_rect(menu_text),"painted last menu outside actual hit target: {menu_text:?} vs {menu_rect:?}");
                let menu=menu_rect.center();
                let pointer=|pos,pressed|egui::Event::PointerButton{pos,pressed,
                    button:egui::PointerButton::Primary,modifiers:egui::Modifiers::NONE};
                render(&mut state,vec![egui::Event::PointerMoved(menu),pointer(menu,true)]);
                render(&mut state,vec![pointer(menu,false)]);
                let popup=render(&mut state,Vec::new());
                let action_text=layout::text(&popup.shapes,i18n::t("详情"));
                let action_rect=ctx.data(|d|d.get_temp::<Rect>(egui::Id::new(("key-hit-probe","detail-menu-item","fp-dense-020"))))
                    .expect("actual last-row detail menu response not registered");
                assert!(action_rect.expand(0.5).contains_rect(action_text),"detail menu text outside actual target");
                let action=action_rect.center();
                render(&mut state,vec![egui::Event::PointerMoved(action),pointer(action,true)]);
                render(&mut state,vec![pointer(action,false)]);
                let detail=state.detail.as_ref().expect("actual last-row action opens details");
                assert_eq!(detail.masked,"••••D020");
                assert_eq!((detail.rpm_used,detail.rpm_limit,detail.tpm_used,detail.tpm_limit,
                    detail.rpd_used,detail.rpd_limit,detail.tpd_used,detail.tpd_limit),
                    (Some(1020),Some(9000),Some(2020),None,Some(3020),Some(0),Some(4020),Some(8000)));
                assert!(!detail.loading&&detail.data.is_none());
                assert!(cmd_rx.try_recv().is_err()&&act_rx.try_recv().is_err()&&picker_rx.try_recv().is_err());
            }
        }
    }

    #[test]
    fn narrower_flat_table_can_scroll_horizontally_to_actual_operation() {
        let ctx=egui::Context::default();
        crate::theme::apply_light(&ctx);
        crate::theme::set_graphite(&ctx,true);
        let snap=Snapshot{ok:true,providers:vec![ProviderView{
            name:"fixture-narrow".into(),computed_status:"healthy".into(),total_keys:1,
            total_keys_reported:Some(1),keys_reported:true,
            keys:vec![key("fp-narrow","••••N001",Some(29))],..Default::default()
        }],..Default::default()};
        let mut state=KeysUi{list_mode:true,io:ConfigIo::new("fixture-only-local-config"),..Default::default()};
        let (cmd,cmd_rx)=std::sync::mpsc::channel();
        let (act,act_rx)=std::sync::mpsc::channel();
        let (ex,_ex_rx)=std::sync::mpsc::channel();
        let (copy,_copy_rx)=std::sync::mpsc::channel();
        let (legacy,_legacy_rx)=std::sync::mpsc::channel();
        let (picker,picker_rx)=std::sync::mpsc::channel();
        let render=|state:&mut KeysUi,events|ctx.run_ui(egui::RawInput{
            screen_rect:Some(Rect::from_min_size(Pos2::ZERO,Vec2::new(760.0,560.0))),
            events,..Default::default()
        },|ui|show(ui,&snap,"fixture-only",false,&cmd,&act,&ex,&copy,&legacy,&picker,state));
        render(&mut state,Vec::new()); render(&mut state,Vec::new());
        let first=render(&mut state,Vec::new());
        let pos=layout::text(&first.shapes,"••••N001").center();
        let wheel=|phase,delta|egui::Event::MouseWheel{unit:egui::MouseWheelUnit::Point,
            delta,phase,modifiers:egui::Modifiers::NONE};
        render(&mut state,vec![egui::Event::PointerMoved(pos),
            wheel(egui::TouchPhase::Start,Vec2::ZERO),wheel(egui::TouchPhase::Move,Vec2::new(-800.0,0.0))]);
        render(&mut state,vec![wheel(egui::TouchPhase::End,Vec2::ZERO)]);
        let last=render(&mut state,Vec::new());
        let operation=layout::text(&last.shapes,i18n::t("操作"));
        let action=layout::text(&last.shapes,ctl_text("上次：启用","Last: enabled"));
        assert!(operation.right()<760.0&&action.right()<760.0);
        let menu=layout::text(&last.shapes,"···").center();
        let pointer=|pos,pressed|egui::Event::PointerButton{pos,pressed,
            button:egui::PointerButton::Primary,modifiers:egui::Modifiers::NONE};
        render(&mut state,vec![egui::Event::PointerMoved(menu),pointer(menu,true)]);
        render(&mut state,vec![pointer(menu,false)]);
        let popup=render(&mut state,Vec::new());
        let details=layout::text(&popup.shapes,i18n::t("详情")).center();
        render(&mut state,vec![egui::Event::PointerMoved(details),pointer(details,true)]);
        render(&mut state,vec![pointer(details,false)]);
        assert_eq!(state.detail.as_ref().unwrap().masked,"••••N001");
        assert!(cmd_rx.try_recv().is_err()&&act_rx.try_recv().is_err()&&picker_rx.try_recv().is_err());
    }

    #[test]
    fn short_runtime_workbench_shows_four_complete_rows_and_scrolls_to_exact_detail() {
        for dark in [false,true] {
            let ctx=egui::Context::default();
            crate::theme::apply_light(&ctx);
            crate::theme::set_graphite(&ctx,dark);
            let mut dense:Vec<KeyView>=(1..=14).map(|n| {
                let mut k=key(&format!("fp-dense-{n}"),&format!("••••K{n:03}"),Some(n));
                k.tpm_used=(n!=1).then_some(n*100);
                k.rpd_used=Some(n*10);
                k.tpd_used=Some(n*1000);
                k
            }).collect();
            dense[1].status="cooldown".into();
            dense[1].last_error_status=Some(429);
            dense[1].cooldown_until=Some(chrono::Utc::now().timestamp().max(0) as u64+120);
            let snap=Snapshot{ok:true,providers:vec![
                ProviderView{name:"fixture-a".into(),computed_status:"degraded".into(),
                    total_keys:14,keys:dense,..Default::default()},
                ProviderView{name:"fixture-z".into(),computed_status:"healthy".into(),total_keys:1,
                    keys:vec![key("fp-other","••••OTHR",Some(9))],..Default::default()}
            ],..Default::default()};
            let mut state=KeysUi{io:ConfigIo::new("fixture-only-local-config"),..Default::default()};
            let (cmd,cmd_rx)=std::sync::mpsc::channel();
            let (act,act_rx)=std::sync::mpsc::channel();
            let (ex,_ex_rx)=std::sync::mpsc::channel();
            let (copy,_copy_rx)=std::sync::mpsc::channel();
            let (legacy,_legacy_rx)=std::sync::mpsc::channel();
            let (picker,picker_rx)=std::sync::mpsc::channel();
            let render=|state:&mut KeysUi,events|ctx.run_ui(egui::RawInput{
                screen_rect:Some(Rect::from_min_size(Pos2::ZERO,Vec2::new(900.0,560.0))),
                events,..Default::default()
            },|ui|show(ui,&snap,"fixture-only",false,&cmd,&act,&ex,&copy,&legacy,&picker,state));
            render(&mut state,Vec::new());
            let first=render(&mut state,Vec::new());
            let first_mask=layout::text(&first.shapes,"••••K001");
            for n in 1..=4 {
                let mask=layout::text(&first.shapes,&format!("••••K{n:03}"));
                let rpm=layout::text(&first.shapes,&format!("RPM {n}"));
                let rpd=layout::text(&first.shapes,&format!("RPD {}",n*10));
                let tpd=layout::text(&first.shapes,&format!("TPD {}",crate::widgets::fmt_num(n*1000)));
                assert!(rpm.top()>=mask.top()-1.0 && rpd.top()>=mask.top()-1.0 && tpd.bottom()<=559.0,
                    "incomplete short-window row {n}");
                let tpm=if n==1 {"TPM —".into()}else{format!("TPM {}",n*100)};
                layout::text(&first.shapes,&tpm);
            }
            layout::text(&first.shapes,"HTTP 429");
            layout::text(&first.shapes,ctl_text("上次：启用","Last: enabled"));
            let fixed=layout::text(&first.shapes,ctl_text("所选密钥详情","Selected key details"));
            fn painted_text_count(shape:&egui::Shape,clip:Rect,label:&str)->usize {
                match shape {
                    egui::Shape::Text(t) if t.galley.text()==label =>
                        clip.expand(1.0).contains_rect(t.galley.rect.translate(t.pos.to_vec2())) as usize,
                    egui::Shape::Vec(shapes)=>shapes.iter().map(|s|painted_text_count(s,clip,label)).sum(),
                    _=>0,
                }
            }
            let count=|label:&str|first.shapes.iter()
                .map(|s|painted_text_count(&s.shape,s.clip_rect,label)).sum::<usize>();
            assert_eq!(count("••••K014"),0,"dense list should require scrolling");
            assert_eq!(count(i18n::t("冷却")),1,
                "cooldown status should occur once; remaining time has its own caption");
            assert!(count(ctl_text("剩余","Remaining"))>=4,"remaining timer caption missing");
            let wheel=|phase,delta|egui::Event::MouseWheel{unit:egui::MouseWheelUnit::Point,
                delta,phase,modifiers:egui::Modifiers::NONE};
            render(&mut state,vec![egui::Event::PointerMoved(first_mask.center()),
                wheel(egui::TouchPhase::Start,Vec2::ZERO),wheel(egui::TouchPhase::Move,Vec2::new(0.0,-2000.0))]);
            render(&mut state,vec![wheel(egui::TouchPhase::End,Vec2::ZERO)]);
            for _ in 0..12 {render(&mut state,Vec::new());}
            let previous=render(&mut state,Vec::new());
            let last=render(&mut state,Vec::new());
            let mask=layout::text(&last.shapes,"••••K014");
            assert_eq!(layout::text(&previous.shapes,"••••K014"),mask,"virtual row geometry still moving before click");
            layout::text(&last.shapes,"RPM 14");
            layout::text(&last.shapes,"TPM 1,400");
            layout::text(&last.shapes,"RPD 140");
            layout::text(&last.shapes,"TPD 14,000");
            let after=layout::text(&last.shapes,ctl_text("所选密钥详情","Selected key details"));
            assert!((fixed.top()-after.top()).abs()<=2.0,"inner scrolling moved the workbench header");
            let choice_rect=ctx.data(|d|d.get_temp::<Rect>(egui::Id::new(("key-hit-probe","group-choice","fp-dense-14"))))
                .expect("actual last key choice Response not registered");
            assert!(choice_rect.expand(0.5).contains_rect(mask),"painted key outside actual hit target: {mask:?} vs {choice_rect:?}");
            let pos=choice_rect.center();
            let pointer=|pressed|egui::Event::PointerButton{pos,pressed,
                button:egui::PointerButton::Primary,modifiers:egui::Modifiers::NONE};
            render(&mut state,vec![egui::Event::PointerMoved(pos),pointer(true)]);
            render(&mut state,vec![pointer(false)]);
            assert_eq!(state.workspace_key.as_deref(),Some("fp-dense-14"));
            let detail=state.detail.as_ref().expect("masked snapshot detail");
            assert_eq!(detail.masked,"••••K014");
            assert_eq!(detail.tpm_used,Some(1400));
            assert_eq!(detail.tpd_used,Some(14000));
            assert!(detail.data.is_none() && !detail.loading);
            assert!(cmd_rx.try_recv().is_err() && act_rx.try_recv().is_err() && picker_rx.try_recv().is_err());
        }
    }
}
