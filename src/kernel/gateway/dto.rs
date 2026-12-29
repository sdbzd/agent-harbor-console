//! 视图类型：只保留页面要渲染的字段，字段名对齐网关的 JSON。
//! 纯数据，无逻辑。

use crate::kernel::i18n;
use serde_json::Value;

#[derive(Clone, Debug, Default)]
pub struct KeyView {
    pub key_id: String,
    pub masked: String,
    /// Operator intent, distinct from temporary auth/quota disablement.
    pub operator_disabled: Option<bool>,
    pub disabled_by_config: Option<bool>,
    /// Runtime settled lease count. Missing on older Gateways.
    pub in_flight: Option<u64>,
    pub status: String, // available | probing | cooldown | rate_limited | disabled
    pub success_count: u64,
    pub fail_count: u64,
    pub display_percent: Option<f64>, // rate_usage.display_percent（跨 rpm/rpd/tpm/tpd 取最大）
    pub rpd_used: Option<u64>,
    pub rpd_limit: Option<u64>,
    pub models_count: usize,
    pub last_error_status: Option<u16>,
    pub last_success_at: Option<u64>, // epoch 秒
    /// 不可用原因（`auth_failed` / `quota_exhausted` / `rate_limited` / ...）。
    /// 只有状态词不够 —— 401 与 429 都显示「不可用」，但处置方式完全不同。
    pub availability_reason: Option<String>,
    /// 冷却截止时刻（epoch 秒）。/admin/providers 的 providers[].keys[].cooldown_until。
    /// 有值且 > 当前时间 → 密钥页显示剩余倒计时。
    pub cooldown_until: Option<u64>,
    /// ── 以下为 harbor 0.3.0（2026-12-02 部署）新增的配额明细 ──
    /// 旧网关（0.2.0）没有这些字段，解析后为 None，UI 显示「—」。
    pub rpm_used: Option<u64>,
    pub rpm_limit: Option<u64>,
    pub tpm_used: Option<u64>,
    pub tpm_limit: Option<u64>,
    pub tpd_used: Option<u64>,
    pub tpd_limit: Option<u64>,
    /// key 分层（free / paid）。harbor 的 rate_rule_sync 会同步 OpenRouter
    /// 官方 is_free_tier；旧网关无此字段。
    pub tier: Option<String>,
    /// 下次探测时刻（epoch 秒）。恢复探测的调度点。
    pub next_probe_at: Option<u64>,
}

/// RTK 压缩累计统计（harbor 0.3.0 起持久化在 `rtk_totals` 表，经
/// `/admin/keys` 下发）。旧网关无此端点/字段 → 解析出 `None`，仪表盘不画卡。
#[derive(Clone, Debug, Default)]
pub struct RtkView {
    pub enabled: bool,
    pub attempted: u64,
    pub replaced: u64,
    pub unchanged_or_failed: u64,
    pub saved_chars: u64,
    pub elapsed_ms: u64,
    pub requests: u64,
}

#[derive(Clone, Debug, Default)]
pub struct ProviderView {
    pub name: String,
    pub status: String,
    pub computed_status: String, // healthy | degraded | exhausted | unhealthy | disabled | unknown
    pub latency_ms: Option<u64>,
    pub priority: i64,
    pub models_count: u64,
    pub available_keys: u64,
    /// Explicit runtime count; missing or invalid is not zero.
    pub available_keys_reported: Option<u64>,
    pub total_keys: u64,
    /// Runtime-reported total_keys only. None = field missing/invalid in the
    /// gateway payload; total_keys then defaults to 0 and must not be read
    /// as a known-empty key pool.
    pub total_keys_reported: Option<u64>,
    /// True only when the gateway payload carried a keys array. False =
    /// list not reported; an empty `keys` vec is unknown, not known-empty.
    pub keys_reported: bool,
    pub last_error: Option<String>,
    pub base_url: String,
    pub type_name: String,
    pub keys: Vec<KeyView>,
}

/// Only explicitly reported counts; unknown and zero are distinct.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReportedKeyCounts {
    pub available: Option<u64>,
    pub total: Option<u64>,
}

impl ReportedKeyCounts {
    pub fn ratio(self) -> Option<f32> {
        let (available, total) = (self.available?, self.total?);
        (total > 0 && available <= total).then(|| available as f32 / total as f32)
    }
}

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    /// Local request start; a pre-mutation snapshot must not override read-back.
    pub sample_started: Option<std::time::Instant>,
    pub ok: bool,
    pub error: Option<String>,
    /// Independent lightweight liveness check on a failed management snapshot.
    /// None means unavailable/unsupported, not a proven outage.
    pub live: Option<bool>,
    pub status_http: Option<u16>,
    pub status_ms: u64,
    pub live_error: Option<String>,
    pub version: String,
    pub uptime_seconds: u64,
    pub total_requests: u64,
    pub total_errors: u64,
    /// 路由策略（/admin/status 的 routing_strategy，如 Scored）
    pub routing_strategy: String,
    pub providers: Vec<ProviderView>,
}

impl Snapshot {
    pub(crate) fn err(msg: impl Into<String>) -> Self {
        Snapshot {
            ok: false,
            error: Some(msg.into()),
            ..Default::default()
        }
    }

    /// 健康供应商数（computed_status == healthy）
    pub fn healthy_count(&self) -> usize {
        self.providers
            .iter()
            .filter(|p| p.computed_status == "healthy")
            .count()
    }
    /// Never derive runtime counts from partial key details or default zeros.
    pub fn reported_key_counts(&self) -> ReportedKeyCounts {
        if !self.ok { return ReportedKeyCounts::default(); }
        let total = self.providers.iter().try_fold(0u64, |sum, p| {
            sum.checked_add(p.total_keys_reported?)
        });
        let available = self.providers.iter().try_fold(0u64, |sum, p| {
            let available = p.available_keys_reported?;
            // Health and key snapshots may race; a bad row must not be hidden by a plausible sum.
            if p.total_keys_reported.is_some_and(|total| available > total) { return None; }
            sum.checked_add(available)
        });
        ReportedKeyCounts { available, total }
    }

    /// 可用密钥总数（旧接口，不用于已报告计量展示）
    pub fn key_available(&self) -> u64 {
        self.providers.iter().map(|p| p.available_keys).sum()
    }
    /// 密钥总数
    pub fn key_total(&self) -> u64 {
        self.providers.iter().map(|p| p.total_keys).sum()
    }
    /// 模型总数
    pub fn model_total(&self) -> u64 {
        self.providers.iter().map(|p| p.models_count).sum()
    }
}

#[derive(Debug)]
pub enum Cmd {
    Refresh,
    SetPoll(u64),
}

// ── 模型 / 分析 / 配置（其他页面数据源） ──────────────────────────────

#[derive(Clone, Debug, Default)]
pub struct ModelView {
    pub model: String,
    pub provider: String,
    pub overall_status: String, // available | degraded | unavailable | ...
    pub provider_status: String,
    /// Legacy convenience bit; only an explicit true is enabled.
    pub enabled: bool,
    /// Exact runtime allowlist evidence. Missing/null/invalid is unknown.
    pub reported_enabled: Option<bool>,
    pub available_keys: u64,
    pub supported_keys: u64,
    pub context_window: Option<u64>,
    pub supports_tools: bool,
    pub supports_vision: bool,
    pub supports_reasoning: bool,
    pub error_total: u64,
    /// Missing/malformed/overflowing error counts are not a known zero.
    pub reported_error_total: Option<u64>,
    pub error_detail: Vec<(String, u64)>, // 形如 [("402", 3), ("429", 1)]
    pub health_check_model: String,
    /// 近 7 天请求成功率（0.0–1.0）。数据来自 `/admin/metadata/usage?days=7`，
    /// 是**请求级**的 `total_success / total_requests`，不是 `model_task_stats`
    /// 里那种「只记成功」的假 100%。`requests_7d == 0` 时显示「—」，
    /// 不能显示 0%（没数据 ≠ 全失败）。
    pub success_rate: f64,
    /// 近 7 天请求数（成功率的分母）。为 0 时 UI 显示「—」。
    pub requests_7d: u64,
    /// 生成速度（tok/s）：`/admin/models/families` 的 variants[] 按
    /// (provider, id) 关联。None = 无性能样本（从未成功请求过）。
    pub tok_s: Option<f64>,
    /// 生成速度的样本数。样本少（<5）时 UI 淡显，避免误导。
    pub perf_samples: Option<u64>,
}

#[derive(Clone, Debug, Default)]
pub struct AnalyticsView {
    pub total_models: u64,
    pub usage_records: u64,
    pub error_total: u64,
    pub learned_rate_limits: u64,
    pub with_vision: u64,
    pub with_pricing: u64,
    pub with_context_window: u64,
    pub synced_sources: u64,
    pub error_categories: Vec<(String, u64)>,
    pub top_failing: Vec<(String, u64)>,
}

#[derive(Clone, Debug, Default)]
pub struct ConfigView {
    pub strategy: String,
    pub fail_threshold: u64,
    pub cooldown_seconds: u64,
    pub auto_discover: bool,
    pub fallback: Vec<String>,
    pub adaptive_enabled: bool,
    pub candidate_limit: u64,
    pub learning_window_days: u64,
    pub allow_paid: bool,
    /// 自动路由排除名单（`adaptive_routing.exclude_models`）。
    /// 条目可以是裸模型名，也可以是 `provider/model`；模型页「自动」列以此为准。
    pub exclude_models: Vec<String>,
    pub provider_count: usize,
    pub model_count: usize,
    pub watcher_enabled: bool,
    pub watcher_interval: u64,
    pub server_host: String,
    pub server_port: u64,
    pub max_concurrent: u64,
    pub request_timeout: u64,
    pub log_level: String,
    pub agent_models: Vec<(String, String)>,
}

// ── 用量（总览 / 分析） ──────────────────────────────────────────────

#[derive(Clone, Debug, Default)]
pub struct DayView {
    pub date: String,
    pub requests: u64,
    pub success: u64,
    pub errors: u64,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
}

impl DayView {
    pub fn tokens(&self) -> u64 {
        self.prompt_tokens + self.completion_tokens
    }
}

/// Daily per-model accounting returned only by a compatible gateway.
#[derive(Clone, Debug, Default)]
pub struct ModelUsageWeek {
    /// Gateway-local calendar, oldest to newest, including today.
    pub dates: Vec<String>,
    /// None means the gateway did not provide the optional breakdown.
    pub models: Option<Vec<ModelUsageDay>>,
}

#[derive(Clone, Debug, serde::Deserialize)]
pub struct ModelUsageDay {
    pub date: String,
    pub provider: String,
    pub model_id: String,
    pub total_requests: u64,
    pub total_prompt_tokens: u64,
    pub total_completion_tokens: u64,
    pub reported_prompt_tokens: u64,
    pub reported_completion_tokens: u64,
    pub estimated_prompt_tokens: u64,
    pub estimated_completion_tokens: u64,
    pub token_reported_requests: u64,
}

impl ModelUsageDay {
    pub fn tokens(&self) -> u64 {
        self.total_prompt_tokens.saturating_add(self.total_completion_tokens)
    }
    pub fn reported(&self) -> u64 {
        self.reported_prompt_tokens.saturating_add(self.reported_completion_tokens)
    }
    pub fn estimated(&self) -> u64 {
        self.estimated_prompt_tokens.saturating_add(self.estimated_completion_tokens)
    }
}

#[derive(Clone, Debug, Default)]
pub struct HourView {
    pub hour: String,
    pub requests: u64,
    pub errors: u64,
    // Older gateways may omit the hourly token fields.
    pub prompt_tokens: Option<u64>,
    pub completion_tokens: Option<u64>,
}

#[derive(Clone, Debug, Default)]
pub struct LifeView {
    pub requests: u64,
    pub success: u64,
    pub errors: u64,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub first_used_at: Option<i64>,
    pub last_used_at: Option<i64>,
    pub coverage: Option<f64>,
}

impl LifeView {
    pub fn tokens(&self) -> u64 {
        self.prompt_tokens + self.completion_tokens
    }
    pub fn success_rate(&self) -> f64 {
        if self.requests == 0 {
            0.0
        } else {
            self.success as f64 / self.requests as f64 * 100.0
        }
    }
}

/// 仪表盘统计时间范围：每年 / 每月 / 7 天。
///
/// 三种模式共用同一套取数逻辑，只是把 `days` 窗口传给网关：
///   - `/admin/metadata/usage?days=N` → 按天过滤 `model_usage` 表，给出 summary + 按模型分布
///   - `/admin/metadata/usage/daily?days=N` → 该窗口内每天的分桶，供热力图
/// 注意 `days=0` 在网关里是「全部历史」，不要用 0 表示某一年。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DashboardRange {
    #[default]
    Year,
    Month,
    Week,
    Day,
}

impl DashboardRange {
    pub const ALL: [DashboardRange; 4] = [Self::Year, Self::Month, Self::Week, Self::Day];
    // 注意：这里是 `fn` 而不是 `const` —— `i18n::t()` 运行时查表，不能进 const。
    pub fn labels() -> [&'static str; 4] {
        [i18n::t("近365天"), i18n::t("近30天"), i18n::t("近7天"), i18n::t("今日")]
    }

    pub fn label(self) -> &'static str {
        Self::labels()[self.index()]
    }

    pub fn days(self) -> i64 {
        match self {
            Self::Year => 365,
            Self::Month => 30,
            Self::Week => 7,
            Self::Day => 1,
        }
    }

    pub fn index(self) -> usize {
        match self {
            Self::Year => 0,
            Self::Month => 1,
            Self::Week => 2,
            Self::Day => 3,
        }
    }

    pub fn from_index(i: usize) -> Self {
        match i {
            1 => Self::Month,
            2 => Self::Week,
            3 => Self::Day,
            _ => Self::Year,
        }
    }
}

/// 活跃度热力图自己的时间尺度：年 / 月 / 7日 / 日。
///
/// 【设计约束】与 `DashboardRange` 分开，不要合并：
/// 顶部「统计范围」只管汇总卡（请求数 / Token / 成功率 / 模型分布），
/// 热力图只关心「看多长的一段活跃度」，两者互不影响。
/// 日档没有日级分桶，直接复用 `/admin/metadata/usage/hourly?hours=24` 的 24 个小时桶。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HeatRange {
    #[default]
    Year,
    Month,
    Week,
    Day,
}

impl HeatRange {
    pub const ALL: [HeatRange; 4] = [Self::Year, Self::Month, Self::Week, Self::Day];
    // 注意：这里是 `fn` 而不是 `const` —— `i18n::t()` 运行时查表，不能进 const。
    pub fn labels() -> [&'static str; 4] {
        [i18n::t("年"), i18n::t("月"), i18n::t("7日"), i18n::t("日")]
    }

    pub fn label(self) -> &'static str {
        Self::labels()[self.index()]
    }

    pub fn days(self) -> i64 {
        match self {
            Self::Year => 365,
            Self::Month => 30,
            Self::Week => 7,
            Self::Day => 1,
        }
    }

    pub fn index(self) -> usize {
        match self {
            Self::Year => 0,
            Self::Month => 1,
            Self::Week => 2,
            Self::Day => 3,
        }
    }

    pub fn from_index(i: usize) -> Self {
        match i {
            1 => Self::Month,
            2 => Self::Week,
            3 => Self::Day,
            _ => Self::Year,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct UsageView {
    pub life: LifeView,
    /// 汇总（/admin/metadata/usage 的 summary）
    pub summary: UsageSummary,
    /// 按模型用量（/admin/metadata/usage 的 usage[]，按总 token 降序）
    pub models: Vec<ModelUsage>,
    /// 本次取数用的统计范围（每年 / 每月 / 7天）
    pub range: DashboardRange,
}

/// 用量汇总：reported = 上游上报，estimated = 按字符数估算
#[derive(Clone, Debug, Default)]
pub struct UsageSummary {
    pub requests: u64,
    pub success: u64,
    pub errors: u64,
    pub total_tokens: u64,
    pub reported_tokens: u64,
    pub estimated_tokens: u64,
    pub reported_requests: u64,
    pub estimated_requests: u64,
    pub coverage: Option<f64>,
    pub window_days: u64,
}

/// 单模型用量
#[derive(Clone, Debug, Default)]
pub struct ModelUsage {
    pub model_id: String,
    pub provider: String,
    pub total_tokens: u64,
    pub reported_tokens: u64,
    pub estimated_tokens: u64,
    pub requests: u64,
    pub errors: u64,
    pub last_used_at: Option<i64>,
}

// ── 可靠性 ───────────────────────────────────────────────────────────

#[derive(Clone, Debug, Default)]
pub struct HotDep {
    pub deployment: String,
    pub provider: String,
    pub model_id: String,
    pub key_id: String,
    pub attempts: u64,
    pub failures: u64,
    pub last_error_category: String,
    pub last_http_status: Option<u64>,
}

#[derive(Clone, Debug, Default)]
pub struct AnalysisView {
    pub total_attempts: u64,
    pub successful_attempts: u64,
    pub failed_attempts: u64,
    pub fallback_attempts: u64,
    pub top_error_categories: Vec<(String, u64)>,
    pub recommendations: Vec<String>,
    pub hot_deployments: Vec<HotDep>,
}

impl AnalysisView {
    pub fn success_rate(&self) -> f64 {
        if self.total_attempts == 0 {
            0.0
        } else {
            self.successful_attempts as f64 / self.total_attempts as f64 * 100.0
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct AttemptView {
    pub id: u64,
    pub provider: String,
    pub model_id: String,
    pub key_id: String,
    pub attempt_index: u64,
    pub success: bool,
    pub fallback: bool,
    pub http_status: Option<u64>,
    pub error_category: String,
    pub error_message: String,
    pub cooldown_seconds: u64,
    pub created_at: i64,
}

#[derive(Clone, Debug, Default)]
pub struct DeploymentView {
    pub provider: String,
    pub model_id: String,
    pub key_id: String,
    pub success_count: u64,
    pub error_count: u64,
    pub consecutive_failures: u64,
    pub last_error_category: String,
    pub last_http_status: Option<u64>,
    pub last_error_at: Option<i64>,
    pub last_success_at: Option<i64>,
    pub cooldown_until: Option<i64>,
}

impl DeploymentView {
    pub fn in_cooldown(&self) -> bool {
        self.cooldown_until
            .map(|c| c > chrono::Utc::now().timestamp())
            .unwrap_or(false)
    }
}

// ── 元数据 / 知识库 ──────────────────────────────────────────────────

#[derive(Clone, Debug, Default)]
pub struct MetaModelView {
    pub provider: String,
    pub model_id: String,
    pub display_name: String,
    pub context_window: Option<u64>,
    pub max_completion_tokens: Option<u64>,
    pub pricing_prompt: Option<f64>,
    pub pricing_completion: Option<f64>,
    pub supports_tools: Option<bool>,
    pub supports_vision: Option<bool>,
    pub supports_reasoning: Option<bool>,
    pub modality: String,
    pub last_updated_at: Option<i64>,
}

#[derive(Clone, Debug, Default)]
pub struct SyncView {
    pub source: String,
    pub items_found: u64,
    pub items_updated: u64,
    pub last_sync_at: Option<i64>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct FamilyView {
    pub id: String,
    pub provider_count: u64,
    pub providers: Vec<String>,
    pub max_context_window: Option<u64>,
    /// 生成速度（tok/s），来自 /admin/models/families 的 variants[].generation_tokens_per_second。
    /// 可能为 None（无性能样本）。
    pub max_tok_s: Option<f64>,
    /// 性能样本数（variants 里的 performance_samples 取最大）。样本少时 UI 标注。
    pub max_performance_samples: Option<u64>,
}

#[derive(Clone, Debug, Default)]
pub struct ErrRow {
    pub category: String,
    pub provider: String,
    pub model_id: String,
    pub total: u64,
}

#[derive(Clone, Debug, Default)]
pub struct TaskView {
    pub agent: String,
    pub model_id: String,
    pub provider: String,
    pub request_count: u64,
    pub success_count: u64,
    pub error_count: u64,
    pub avg_latency_ms: u64,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub last_used_at: Option<i64>,
    pub task_kind: String,
}

// ── 路由 ─────────────────────────────────────────────────────────────

#[derive(Clone, Debug, Default)]
pub struct RouteView {
    pub name: String,
    pub kind: String,
    pub route_prefix: String,
    pub chat_route: String,
    pub models_route: String,
    pub providers: Vec<String>,
    pub agents: Vec<String>,
    pub enabled: bool,
    /// Selected-gateway reported value only. Local-file derived rows use None.
    /// The legacy bool remains for existing file/intention callers.
    pub reported_enabled: Option<bool>,
}

#[derive(Clone, Debug, Default)]
pub struct GroupProvView {
    pub name: String,
    pub configured: bool,
    pub enabled: bool,
    pub health: String,
    pub available_keys: u64,
    pub total_keys: u64,
    pub models_count: u64,
    pub configured_reported: Option<bool>,
    pub enabled_reported: Option<bool>,
    pub available_keys_reported: Option<u64>,
    pub total_keys_reported: Option<u64>,
    pub models_count_reported: Option<u64>,
}

#[derive(Clone, Debug, Default)]
pub struct RouteGroupView {
    pub name: String,
    pub route_prefix: String,
    pub provider_names: Vec<String>,
    pub providers: Vec<GroupProvView>,
    pub agents: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct CircuitView {
    pub key: String,
    pub state: String,
    pub failure_count: u64,
}

// ── 事件 ─────────────────────────────────────────────────────────────

#[derive(Clone, Debug, Default)]
pub struct EventView {
    pub kind: String,
    pub data: String,
    pub timestamp: i64,
}

// ── JSON → 视图（容错：字段缺失一律给默认值） ─────────────────────────


#[derive(Clone, Debug, Default)]
pub struct AllowlistView {
    /// 是否已建立精确放行（false = fail-open，全部放行）
    pub enabled: bool,
    pub count: usize,
    pub entries: Vec<String>,
    pub stale_count: usize,
    pub unreachable_count: usize,
    pub note: String,
}


#[derive(Clone, Debug, Default)]
pub struct ProviderModelsView {
    pub provider: String,
    pub enabled_count: u64,
    pub total: u64,
    pub models: Vec<ProviderModelView>,
}

#[derive(Clone, Debug, Default)]
pub struct ProviderModelView {
    pub id: String,
    pub enabled: bool,
    pub available: bool,
    pub key_count: u64,
    pub context_window: Option<u64>,
}


impl ProviderModelsView {
    /// 该模型是否可被调用（闸门为空时全部放行）。
    pub fn callable(&self, m: &ProviderModelView) -> bool {
        self.enabled_count == 0 || m.enabled
    }
}


/// 评分快照行（综合分与各轴，分数仅用于候选间排序）
#[derive(Clone, Default)]
pub struct StrategyEntryView {
    pub provider: String,
    pub model: String,
    pub score: f64,
    pub reliability: f64,
    pub speed: f64,
    pub intelligence: f64,
    pub headroom: f64,
    pub penalty: f64,
}

/// 策略页全量视图：生效策略 + 评分参数 + 评分榜
#[derive(Clone, Default)]
pub struct StrategyView {
    pub strategy_effective: String,
    pub strategy_config: String,
    pub enabled: bool,
    pub weight_reliability: f64,
    pub weight_speed: f64,
    pub weight_intelligence: f64,
    pub min_reliability: f64,
    pub penalty_scale: f64,
    pub entries: Vec<StrategyEntryView>,
}


pub const LOG_LEVELS: [&str; 4] = ["debug", "info", "warn", "error"];

/// 一条日志。`fields` 是网关侧的结构化字段（provider / model / event / request_id 等），
/// 原样保留，页面据此渲染 chip 并做筛选。
#[derive(Clone, Debug, Default)]
pub struct LogEntryView {
    pub id: u64,
    pub ts_ms: i64,
    pub level: String,
    pub source: String,
    pub message: String,
    pub fields: serde_json::Map<String, Value>,
}
#[derive(Clone, Debug, Default)]
pub struct LogsView {
    pub entries: Vec<LogEntryView>,
    pub next_id: u64,
    /// 环形缓冲内的级别总量（debug / info / warn / error），不受过滤影响
    pub counts: [u64; 4],
    pub capacity: u64,
}

/// 查询条件。`since_id == 0` 表示从头取（首次加载）。
/// GET /admin/routing/fallbacks → 触发模型 → 有序候选(按触发名排序)
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
pub struct FallbackAlias {
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub model: String,
}
