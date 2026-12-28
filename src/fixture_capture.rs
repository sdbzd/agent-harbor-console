//! Opt-in Windows visual regression executable mode: fixed synthetic component frames only.
//! This module is absent from normal builds. It never constructs App, loads settings or fetches HTTP.
use egui::{Color32, ColorImage, Context, Event, Ui, UserData, ViewportCommand, ViewportId};
use image::ImageEncoder;
use std::{
    fs::{self, OpenOptions}, io::{BufWriter, Write}, path::{Path, PathBuf},
    sync::{Arc, atomic::{AtomicBool, Ordering}}, time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Case { Dashboard, DashboardWeek, DashboardMonth, Provider, AnalyticsDaily, AnalyticsOverview, AnalyticsOverviewRequests, AnalyticsOverviewMissing, Context, LiveFrozen, LiveDense, Trace, Keys, KeysList, KeysQuotaWindow, KeysLocal, Models, ModelsEnabled, Metadata, SettingsStatusAppearance,
    ModelsSparse, ModelsDense, MetadataSparse, MetadataDense, MetadataSyncSparse, ReliabilitySparse, ReliabilityDense, StrategySparse, StrategyDense, AnalyticsTasksSparse, AnalyticsTasksDense, RoutesHot, RouteConfig, RouteGroupEdit, AnalyticsWeekOverview, AnalyticsFailures }
impl Case {
    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "dashboard" => Self::Dashboard, "dashboard-week" => Self::DashboardWeek, "dashboard-month" => Self::DashboardMonth, "provider" => Self::Provider, "analytics-daily" => Self::AnalyticsDaily,
            "analytics-overview" => Self::AnalyticsOverview, "analytics-overview-requests" => Self::AnalyticsOverviewRequests, "analytics-overview-missing" => Self::AnalyticsOverviewMissing,
            "context" => Self::Context, "live-frozen" => Self::LiveFrozen, "live-dense" => Self::LiveDense, "trace" => Self::Trace,
            "keys-readonly" => Self::Keys, "keys-list" => Self::KeysList, "keys-quota-window" => Self::KeysQuotaWindow, "keys-local" => Self::KeysLocal, "models" => Self::Models, "models-enabled-default" => Self::ModelsEnabled, "metadata" => Self::Metadata,
            "settings-status-appearance" => Self::SettingsStatusAppearance,
            "models-sparse" => Self::ModelsSparse,
            "models-dense" => Self::ModelsDense,
            "metadata-sparse" => Self::MetadataSparse,
            "metadata-dense" => Self::MetadataDense,
            "metadata-sync-sparse" => Self::MetadataSyncSparse,
            "reliability-sparse" => Self::ReliabilitySparse,
            "reliability-dense" => Self::ReliabilityDense,
            "strategy-sparse" => Self::StrategySparse,
            "strategy-dense" => Self::StrategyDense,
            "analytics-tasks-sparse" => Self::AnalyticsTasksSparse,
            "analytics-tasks-dense" => Self::AnalyticsTasksDense,
            "routes-hot" => Self::RoutesHot,
            "route-config" => Self::RouteConfig,
            "route-group-edit" => Self::RouteGroupEdit,
            "analytics-week-overview" => Self::AnalyticsWeekOverview,
            "analytics-failures" => Self::AnalyticsFailures,
            _ => return None,
        })
    }
    fn name(self) -> &'static str {
        match self {
            Self::Dashboard => "dashboard", Self::DashboardWeek => "dashboard-week", Self::DashboardMonth => "dashboard-month", Self::Provider => "provider", Self::AnalyticsDaily => "analytics-daily",
            Self::AnalyticsOverview => "analytics-overview", Self::AnalyticsOverviewRequests => "analytics-overview-requests", Self::AnalyticsOverviewMissing => "analytics-overview-missing",
            Self::Context => "context", Self::LiveFrozen => "live-frozen", Self::LiveDense => "live-dense", Self::Trace => "trace",
            Self::Keys => "keys-readonly", Self::KeysList => "keys-list", Self::KeysQuotaWindow => "keys-quota-window", Self::KeysLocal => "keys-local", Self::Models => "models", Self::ModelsEnabled => "models-enabled-default", Self::Metadata => "metadata",
            Self::SettingsStatusAppearance => "settings-status-appearance",
            Self::ModelsSparse => "models-sparse",
            Self::ModelsDense => "models-dense",
            Self::MetadataSparse => "metadata-sparse",
            Self::MetadataDense => "metadata-dense",
            Self::MetadataSyncSparse => "metadata-sync-sparse",
            Self::ReliabilitySparse => "reliability-sparse",
            Self::ReliabilityDense => "reliability-dense",
            Self::StrategySparse => "strategy-sparse",
            Self::StrategyDense => "strategy-dense",
            Self::AnalyticsTasksSparse => "analytics-tasks-sparse",
            Self::AnalyticsTasksDense => "analytics-tasks-dense",
            Self::RoutesHot => "routes-hot",
            Self::RouteConfig => "route-config",
            Self::RouteGroupEdit => "route-group-edit",
            Self::AnalyticsWeekOverview => "analytics-week-overview",
            Self::AnalyticsFailures => "analytics-failures",
        }
    }
    fn route_editor(self) -> bool {
        matches!(self, Self::RouteConfig | Self::RouteGroupEdit)
    }
    fn key_case(self) -> bool {
        matches!(self, Self::Keys | Self::KeysList | Self::KeysQuotaWindow | Self::KeysLocal | Self::Provider)
    }
    fn show(self, ui: &mut Ui, dir: &Path) -> bool {
        match self {
            Self::Dashboard => fixture_dashboard(ui,crate::gateway::HeatRange::Year),
            Self::DashboardWeek => fixture_dashboard(ui,crate::gateway::HeatRange::Week),
            Self::DashboardMonth => fixture_dashboard(ui,crate::gateway::HeatRange::Month),
            Self::Provider => { if !fixture_keys(ui,false,false,None) { return false; } crate::ui::dialogs::fixture_provider_dialog(ui.ctx()); },
            Self::AnalyticsDaily => fixture_analytics(ui),
            Self::AnalyticsOverview | Self::AnalyticsOverviewRequests | Self::AnalyticsOverviewMissing => return fixture_analytics_overview(ui,self==Self::AnalyticsOverviewRequests,self==Self::AnalyticsOverviewMissing),
            Self::Context => crate::ui::context_inspector::fixture_context_page(ui),
            Self::LiveFrozen => crate::ui::live_flow_page::fixture_live_frozen(ui,false),
            Self::LiveDense => crate::ui::live_flow_page::fixture_live_frozen(ui,true),
            Self::Trace => fixture_trace(ui),
            Self::Keys => return fixture_keys(ui,true,false,None),
            Self::KeysList => return fixture_keys(ui,true,true,None),
            Self::KeysQuotaWindow => return fixture_keys_snapshot(ui,synthetic_key_quota_snapshot(),false,None),
            Self::KeysLocal => {
                if !key_fixture_unchanged(dir) { return false; }
                return fixture_keys(ui,true,false,Some(&key_input_dir(dir))) && key_fixture_unchanged(dir);
            }
            Self::Models => fixture_models(ui,4,false),
            Self::ModelsEnabled => return crate::ui::models_page::fixture_enabled_default(ui,&enabled_model_fixture()),
            Self::Metadata => fixture_metadata(ui,8),
            Self::SettingsStatusAppearance => crate::ui::settings_page::fixture_status_appearance(ui,&synthetic_snapshot(4)),
            Self::ModelsSparse => fixture_models(ui,4,true),
            Self::ModelsDense => fixture_models(ui,32,true),
            Self::MetadataSparse => fixture_metadata(ui,2),
            Self::MetadataDense => fixture_metadata(ui,36),
            Self::MetadataSyncSparse => fixture_metadata_sync(ui),
            Self::ReliabilitySparse => fixture_reliability(ui,1),
            Self::ReliabilityDense => fixture_reliability(ui,30),
            Self::StrategySparse => fixture_strategy(ui,2),
            Self::StrategyDense => fixture_strategy(ui,36),
            Self::AnalyticsTasksSparse => fixture_analytics_tasks(ui,2),
            Self::AnalyticsTasksDense => fixture_analytics_tasks(ui,36),
            Self::RoutesHot => fixture_routes_hot(ui),
            Self::RouteConfig | Self::RouteGroupEdit => {
                if !route_fixture_unchanged(dir) { return false; }
                return crate::ui::routes_page::fixture_route_editor(ui,&synthetic_snapshot(2),
                    &route_input_dir(dir),self == Self::RouteGroupEdit);
            }
            Self::AnalyticsWeekOverview => fixture_analytics_week(ui),
            Self::AnalyticsFailures => fixture_analytics_failures(ui),
        }
        true
    }
}

fn synthetic_snapshot(count: usize) -> crate::gateway::Snapshot {
    use crate::gateway::{KeyView, ProviderView, Snapshot};
    let now=chrono::Utc::now().timestamp().max(0) as u64;
    let providers=(0..count).map(|i| {
        let computed_status=match i % 5 { 1=>"degraded",2=>"unhealthy",3=>"exhausted",_=>"healthy" };
        let keys=(0..3).map(|k| {
            let (status,reason,last_status)=match k {
                1=>("cooldown",Some("rate_limited"),Some(429)),
                2=>("disabled",Some("auth_failed"),Some(401)),
                _=>("available",None,None),
            };
            KeyView {key_id:format!("synthetic-id-{i:02}-{k:02}"),masked:format!("••••{:04}",i*10+k),
                status:status.into(),availability_reason:reason.map(str::to_owned),last_error_status:last_status,
                operator_disabled:Some(false),disabled_by_config:Some(false),
                in_flight:Some(if k==0 {3}else{0}),success_count:1000,fail_count:if k==0 {0}else{12},
                display_percent:if k==2 {None}else{Some(if k==1 {90.0}else{27.0})},
                rpd_used:if k==2 {None}else{Some(270)},rpd_limit:if k==2 {None}else{Some(1000)},
                cooldown_until:(k==1).then_some(now+240),models_count:4,tier:Some("free".into()),
                ..Default::default()
            }
        }).collect();
        ProviderView {name:format!("fixture-channel-{i:02}"),status:computed_status.into(),
            computed_status:computed_status.into(),latency_ms:Some(130+i as u64*40),
            total_keys:3,total_keys_reported:Some(3),keys_reported:true,available_keys:1,available_keys_reported:Some(1),models_count:4,keys,
            last_error:(i%5==2).then(|| "Synthetic HTTP 401".into()),
            base_url:"https://fixture.invalid/v1".into(),type_name:"openai".into(),..Default::default()}
    }).collect();
    Snapshot {ok:true,version:"synthetic-fixture".into(),uptime_seconds:12345,
        total_requests:1_303_000_000,total_errors:1_000_000,routing_strategy:"Scored".into(),
        providers,..Default::default()}
}
fn synthetic_history() -> crate::gateway::UsageHistory {
    use crate::gateway::{DayView, HourView, LifeView, ModelUsageDay, ModelUsageWeek, UsageHistory};
    let mut history=UsageHistory::new(crate::kernel::repaint::repaint_fn(||{}));
    let dates:Vec<_>=(18..=24).map(|day|format!("2026-12-{day:02}")).collect();
    let rows=dates.iter().enumerate().map(|(i,date)| {
        let requests=120_000+i as u64*18_000;
        let errors=if i%3==0 {2_000}else{100+i as u64*30};
        DayView {date:date.clone(),requests,success:requests-errors,errors,
            prompt_tokens:1_303_000_000-i as u64*92_000_000,completion_tokens:456_789}
    }).collect::<Vec<_>>();
    history.week.value=Some(rows.clone());
    let year_end=chrono::NaiveDate::from_ymd_opt(2026,12,24).expect("valid fixture date");
    let mut year=(0..365).map(|i| {
        let date=year_end-chrono::Duration::days(364-i as i64);
        let requests=if i%11==0 {0} else {8_000+(i as u64*7919)%140_000};
        let errors=if requests==0 {0} else {i as u64%300};
        DayView {date:date.to_string(),requests,success:requests-errors,errors,
            prompt_tokens:requests*1200,completion_tokens:requests*240}
    }).collect::<Vec<_>>();
    year.truncate(358);
    year.extend(rows);
    history.year.value=Some(year);
    history.hours.value=Some((0..24).map(|hour|HourView {hour:format!("2026-12-24 {hour:02}:00:00"),
        requests:1000+hour*50,errors:12,prompt_tokens:Some(2_000_000+hour*100_000),
        completion_tokens:Some(300_000+hour*10_000)}).collect());
    history.analytics_lifetime.value=Some(LifeView {requests:1_303_000_000,success:1_302_000_000,
        errors:1_000_000,prompt_tokens:4_303_000_000,completion_tokens:1_123_000_000,..Default::default()});
    let mut models=Vec::new();
    for date in &dates {
        models.push(ModelUsageDay {date:date.clone(),provider:"fixture-primary".into(),
            model_id:"fixture/long-reasoning-model-with-explicit-synthetic-suffix".into(),
            total_requests:123_456,total_prompt_tokens:1_303_000_000,total_completion_tokens:1_000_456_789,
            reported_prompt_tokens:1_000_000_000,reported_completion_tokens:0,
            estimated_prompt_tokens:0,estimated_completion_tokens:0,token_reported_requests:1000});
        models.push(ModelUsageDay {date:date.clone(),provider:"fixture-secondary".into(),
            model_id:"fixture/text-model".into(),total_requests:100,total_prompt_tokens:1_100_000_000,
            total_completion_tokens:1_200_000_000,reported_prompt_tokens:1_100_000_000,
            reported_completion_tokens:0,estimated_prompt_tokens:0,estimated_completion_tokens:1_200_000_000,
            token_reported_requests:100});
        models.push(ModelUsageDay {date:date.clone(),provider:"fixture-unknown".into(),
            model_id:"fixture/recorded-zero".into(),total_requests:0,total_prompt_tokens:0,total_completion_tokens:0,
            reported_prompt_tokens:0,reported_completion_tokens:0,estimated_prompt_tokens:0,
            estimated_completion_tokens:0,token_reported_requests:0});
    }
    history.model_week.value=Some(ModelUsageWeek {dates,models:Some(models)});
    history
}
fn fixture_dashboard(ui: &mut Ui, mut heat: crate::gateway::HeatRange) {
    use crate::gateway::{DashboardRange, ModelUsage, RtkView, UsageSummary, UsageView};
    let snap=synthetic_snapshot(12);
    let history=synthetic_history();
    let models:Vec<_>=(0..12).map(|i|ModelUsage {model_id:format!("fixture/long-model-{i:02}-synthetic"),
        provider:snap.providers[i].name.clone(),total_tokens:303_456_789-i as u64*1_000_000,
        requests:100_000_000+i as u64*1_000_000,..Default::default()}).collect();
    let total_tokens=models.iter().map(|m|m.total_tokens).sum::<u64>();
    let requests=models.iter().map(|m|m.requests).sum::<u64>();
    let usage=UsageView {range:DashboardRange::Day,summary:UsageSummary {requests,success:requests-1000,
        errors:1000,total_tokens,reported_tokens:total_tokens-4_000_000,estimated_tokens:4_000_000,
        ..Default::default()},models,..Default::default()};
    let rtk=RtkView {enabled:true,attempted:403_000_000,replaced:100_000_000,unchanged_or_failed:303_000_000,
        saved_chars:1_303_000_000,elapsed_ms:1500,requests:83_000_000};
    let mut range=DashboardRange::Day;
    let circuits: Vec<crate::gateway::CircuitView> = (0..6).map(|i| crate::gateway::CircuitView {key:format!("fixture::model::key-{i}"),state:if i < 4 {"open".into()} else {"half_open".into()},failure_count:4+i}).collect();
    let preview=crate::ui::live_flow_page::LivePreview {
        active_attempts:3, upstream_recent:2, downstream_recent:1, age_ms:650,
        active_requests:3, waiting_requests:1, active_first_data_observed:2,
        active_useful_output_observed:1, failed_requests_retained:2,
        groups:[Some(crate::ui::live_flow_page::PreviewGroup::from_sample("fixture-primary",1,1,0,None)),
            Some(crate::ui::live_flow_page::PreviewGroup::from_sample("fixture-secondary",1,1,1,None)),
            Some(crate::ui::live_flow_page::PreviewGroup::from_sample("fixture-offline",1,0,1,None))],
        ..Default::default()
    };
    let _=crate::ui::dashboard_page::show_with_live(ui,&snap,Some(&usage),&history,false,None,None,None,Some(&circuits),&mut range,&mut heat,Some(&rtk),Some(preview));
}
fn fixture_analytics(ui: &mut Ui) {
    let snap=synthetic_snapshot(4);
    let history=synthetic_history();
    let mut state=crate::ui::analytics_page::AnalyticsUi::default();
    let _=crate::ui::analytics_page::show(ui,&snap,None,None,&history,false,&mut state,"fixture-only");
}
fn fixture_analytics_overview(ui:&mut Ui,requests:bool,missing:bool)->bool {
    use crate::gateway::{AnalyticsView,CircuitView};
    // Authentication/freshness gate is synthetic and explicitly successful.
    // The actual Key ranking/cooldown data is provided by the parsed fixed
    // /admin/keys payload in the feature-gated Analytics fixture state.
    let snap=crate::gateway::Snapshot{ok:true,version:"synthetic-fixture".into(),..Default::default()};
    let analytics=AnalyticsView {error_total:2340,learned_rate_limits:7,error_categories:vec![("rate_limited".into(),1200),("upstream_error".into(),700),("timeout".into(),300),("auth_failed".into(),140)],..Default::default()};
    let circuits=(0..5).map(|i|CircuitView{key:format!("fixture::model::key-{i}"),state:if i<3{"open".into()}else{"closed".into()},failure_count:i+1}).collect::<Vec<_>>();
    let live=crate::ui::live_flow_page::LivePreview{sample_first_data_p95_ms:Some(1250),sample_useful_first_p95_ms:Some(2180),..Default::default()};
    crate::ui::analytics_page::fixture_native_overview(ui,&snap,(!missing).then_some(&analytics),(!missing).then_some(&circuits),(!missing).then_some(live),requests,missing)
}
fn fixture_analytics_week(ui: &mut Ui) {
    let history=synthetic_history();
    crate::ui::analytics_page::fixture_week_request_overview(ui,&history);
}
fn fixture_analytics_failures(ui: &mut Ui) {
    use crate::gateway::AnalyticsView;
    let snap=synthetic_snapshot(3);
    let history=synthetic_history();
    let analytics=AnalyticsView {
        error_total:2_340,learned_rate_limits:7,
        error_categories:vec![("rate_limited".into(),1_200),("upstream_error".into(),700),
            ("transport_error".into(),300),("auth_failed".into(),140)],
        top_failing:(0..8).map(|i|(format!("fixture/long-failing-model-{i:02}"),400-i as u64*40)).collect(),
        ..Default::default()
    };
    let mut state=crate::ui::analytics_page::AnalyticsUi::default();
    state.tab=2;
    let _=crate::ui::analytics_page::show(ui,&snap,Some(&analytics),None,&history,false,&mut state,"fixture-only");
}
fn fixture_trace(ui: &mut Ui) {
    use crate::ui::trace_page::{AttemptNode, RequestTrace, TraceState};
    let primary=AttemptNode {attempt_index:1,provider:"fixture-primary".into(),model:"fixture/text-model".into(),
        key_id:"synthetic-fingerprint-1".into(),success:false,error_category:Some("rate_limited".into()),
        http_status:Some(429),dispatched:Some(true),created_at:1_798_040_000,..Default::default()};
    let skipped=AttemptNode {attempt_index:2,provider:"fixture-cooldown".into(),model:"fixture/text-model".into(),
        success:false,error_category:Some("no_available_key".into()),dispatched:Some(false),
        created_at:1_798_040_001,..Default::default()};
    let backup=AttemptNode {attempt_index:3,provider:"fixture-backup".into(),model:"fixture/reasoning-model".into(),
        key_id:"synthetic-fingerprint-2".into(),success:true,fallback:Some(true),dispatched:Some(true),
        created_at:1_798_040_002,..Default::default()};
    let offline=AttemptNode {attempt_index:1,provider:"fixture-offline".into(),model:"fixture/text-model".into(),
        success:false,error_category:Some("transport_error".into()),error_message:Some("Synthetic dispatch failure without upstream response".into()),dispatched:Some(true),
        created_at:1_798_040_003,..Default::default()};
    let traces=vec![
        RequestTrace {request_id:"synthetic-req-429-backup".into(),success:true,attempts:vec![primary,skipped,backup]},
        RequestTrace {request_id:"synthetic-req-502".into(),success:false,attempts:vec![offline]},
    ];
    let mut state=TraceState::default();
    state.paused=true;
    state.apply_traces(traces,2);
    let _=crate::ui::trace_page::show(ui,&mut state);
}
// Only the Key workbench case gets a denser selected channel. Dashboard,
// Provider dialog backdrop, other providers, and all production inputs stay
// exactly as before. These are explicitly synthetic counts, not measured usage.
fn synthetic_key_workbench_snapshot(dense:bool) -> crate::gateway::Snapshot {
    use crate::gateway::KeyView;
    let mut snap=synthetic_snapshot(3);
    if !dense { return snap; }
    let p=&mut snap.providers[0];
    p.status="degraded".into();
    p.computed_status="degraded".into();
    p.keys[0].rpm_used=Some(42);
    p.keys[0].tpm_used=Some(13_500);
    p.keys[0].tpd_used=Some(1_303_000);
    p.keys[1].rpm_used=Some(0);
    p.keys[1].tpm_used=Some(0);
    let now=chrono::Utc::now().timestamp().max(0) as u64;
    for k in 3..8 {
        let (status,reason,http,disabled,config)=match k {
            3=>("available",None,None,Some(false),Some(false)),
            4=>("probing",None,None,Some(false),Some(false)),
            5=>("rate_limited",Some("rate_limited"),Some(429),Some(false),Some(false)),
            6=>("disabled",None,None,Some(true),Some(true)),
            _=>("unknown",None,None,None,None),
        };
        p.keys.push(KeyView {
            key_id:format!("synthetic-id-00-{k:02}"),masked:format!("••••{k:04}"),
            status:status.into(),availability_reason:reason.map(str::to_owned),last_error_status:http,
            operator_disabled:disabled,disabled_by_config:config,
            rpm_used:(k!=7).then_some(k as u64*3),tpm_used:(k!=7).then_some(k as u64*250),
            rpd_used:(k!=7).then_some(k as u64*10),tpd_used:(k!=7).then_some(k as u64*3000),
            cooldown_until:(k==5).then_some(now+180),
            tier:(k!=7).then(||"free".into()),
            ..Default::default()
        });
    }
    p.total_keys=p.keys.len() as u64;
    p.total_keys_reported=Some(p.total_keys);
    p.available_keys=p.keys.iter().filter(|k|k.status=="available").count() as u64;
    p.available_keys_reported=Some(p.available_keys);
    snap
}

fn synthetic_key_quota_snapshot() -> crate::gateway::Snapshot {
    let mut snap=synthetic_key_workbench_snapshot(true);
    // Core status raw counters can be from an inactive minute/day. These
    // three source-shaped synthetic rows go through the actual C58 parser:
    // explicit current zero, missing/invalid axes, and older no-axis response.
    let rows=[
        serde_json::json!({"rpm_count":999,"rpd_count":9999,"tpm_total":5000000,"tpd_total":9999999,
            "rpm_limit":600,"rpd_limit":10000,"tpm_limit":6000000,"tpd_limit":9000000,
            "rate_usage":{"display_percent":6.0,"axes":{"rpm":{"used":0,"limit":60},"rpd":{"used":30,"limit":500},"tpm":{"used":0,"limit":100000},"tpd":{"used":0,"limit":750000}}}}),
        serde_json::json!({"rpm_count":999,"rpd_count":9999,"tpm_total":5000000,"tpd_total":9999999,
            "rpm_limit":600,"rpd_limit":10000,"rate_usage":{"axes":{"rpm":{"used":null,"limit":null},"rpd":{"used":"99","limit":500}}}}),
        serde_json::json!({"rpm_count":17,"rpd_count":170,"tpm_total":25000,"tpd_total":150000,"rpm_limit":60,"rpd_limit":500,"tpm_limit":100000,"tpd_limit":750000}),
    ];
    for (key,row) in snap.providers[0].keys.iter_mut().zip(rows.iter()) {
        let parsed=crate::gateway::parse_key(row);
        key.rpm_used=parsed.rpm_used;key.rpm_limit=parsed.rpm_limit;key.rpd_used=parsed.rpd_used;key.rpd_limit=parsed.rpd_limit;
        key.tpm_used=parsed.tpm_used;key.tpm_limit=parsed.tpm_limit;key.tpd_used=parsed.tpd_used;key.tpd_limit=parsed.tpd_limit;
        key.display_percent=parsed.display_percent;
    }
    snap
}
fn fixture_keys(ui: &mut Ui,dense:bool,list:bool,local_input:Option<&Path>) -> bool {
    fixture_keys_snapshot(ui,synthetic_key_workbench_snapshot(dense),list,local_input)
}
fn fixture_keys_snapshot(ui:&mut Ui,snap:crate::gateway::Snapshot,list:bool,local_input:Option<&Path>)->bool {
    // The run() guard pins the process config root to the empty fixture output
    // directory before this constructor. The displayed directory is a fixed
    // nonexistent relative label, not a real user path. No receiver dispatches.
    let mut state=if let Some(input)=local_input {
        let Some(state)=crate::ui::keys_page::fixture_local_credentials_state(input) else { return false; };
        state
    } else {
        let mut state=crate::ui::keys_page::fixture_workbench_state();
        state.io=crate::config_io::ConfigIo::new("fixture-only-local-config");
        state
    };
    state.list_mode=list;
    for p in &snap.providers { state.open.insert(p.name.clone(),true); }
    let (cmd,_cmd_rx)=std::sync::mpsc::channel();
    let (act,_act_rx)=std::sync::mpsc::channel();
    let (export,_export_rx)=std::sync::mpsc::channel();
    let (copy,_copy_rx)=std::sync::mpsc::channel();
    let (detail,_detail_rx)=std::sync::mpsc::channel();
    let (picker,_picker_rx)=std::sync::mpsc::channel();
    crate::ui::keys_page::show(ui,&snap,"fixture-only",false,&cmd,&act,&export,&copy,&detail,&picker,&mut state);
    true
}
fn enabled_model_fixture() -> Vec<crate::gateway::ModelView> {
    // Explicit synthetic 48 enabled deployments, 678 unique model IDs.
    // Unknown admission rows remain unknown rather than fabricated disabled.
    (0..678).map(|i| {
        let enabled=if i<48 {Some(true)}else if i%13==0 {None}else{Some(false)};
        crate::gateway::ModelView {
            model:format!("fixture/model-{i:03}"),
            provider:format!("fixture-channel-{:02}",i%4),
            enabled:enabled==Some(true),reported_enabled:enabled,
            overall_status:(if enabled==Some(true) {match i%7{0=>"partial",1=>"unavailable",_=>"available"}}else if enabled==Some(false) {"disabled"}else{"unknown"}).into(),
            provider_status:"healthy".into(),available_keys:if enabled==Some(true)&&i%7!=1{2}else{0},
            supported_keys:3,supports_tools:i%3!=0,supports_vision:i%4==0,supports_reasoning:i%5==0,context_window:Some(131072),
            requests_7d:if enabled==Some(true)&&i%7!=2{200+i as u64}else{0},
            success_rate:if enabled==Some(true)&&i%7!=2{0.95+(i%5) as f64*0.01}else{0.0},
            tok_s:(enabled==Some(true)&&i%7!=2).then_some(38.0+i as f64*0.7),
            perf_samples:(enabled==Some(true)&&i%7!=2).then_some(12),
            error_total:if i%11==0{0}else if enabled==Some(true){i as u64%8}else{0},
            reported_error_total:if i%11==0{None}else{Some(if enabled==Some(true){i as u64%8}else{0})},
            ..Default::default()
        }
    }).collect()
}
fn fixture_models(ui: &mut Ui, groups: usize, inspected: bool) {
    use crate::gateway::ModelView;
    // Each logical model has two channels. The four coverage states are
    // deliberately independent of discovery health; no runtime claim.
    let models=(0..groups*2).map(|i| {
        let group=i%groups;
        let channel=i/groups;
        let (overall,provider,enabled,keys)=match (group%4,channel) {
            (0,_)=>("available","healthy",true,2),
            (1,0)=>("available","unhealthy",true,2),
            (1,_)=>("unknown","healthy",true,0),
            (2,_)=>("unknown","healthy",true,0),
            (_,0)=>("unavailable","cooldown",true,0),
            (_,_)=>("disabled","healthy",false,0),
        };
        ModelView {
            model:format!("fixture/long-catalog-model-{group:02}"),
            provider:format!("fixture-channel-{channel:02}"),
            overall_status:overall.into(),provider_status:provider.into(),enabled,reported_enabled:Some(enabled),
            available_keys:keys,supported_keys:3,context_window:Some(131_072),supports_tools:true,
            supports_vision:i%2==0,supports_reasoning:i%2!=0,requests_7d:1234,
            success_rate:if keys==0 {0.91}else{0.99},tok_s:(keys>0).then_some(52.0),
            perf_samples:(keys>0).then_some(12),..Default::default()
        }
    }).collect::<Vec<_>>();
    // Select a model with ready catalog evidence plus an unknown channel and
    // a discovery failure badge. This is the actual production details card.
    crate::ui::models_page::fixture_catalog_inspection(
        ui,&models,inspected.then_some("fixture/long-catalog-model-01"));
}
fn fixture_metadata(ui: &mut Ui, count: usize) {
    use crate::gateway::MetaModelView;
    let meta=(0..count).map(|i|MetaModelView {
        provider:format!("fixture-channel-{:02}",i%3),model_id:format!("fixture/catalog-model-{i:02}"),
        display_name:format!("Synthetic model {i:02}"),context_window:Some(131_072),
        max_completion_tokens:Some(32_768),pricing_prompt:(i%2==0).then_some(0.0),
        pricing_completion:(i%2==0).then_some(0.0),supports_tools:Some(i%2==0),
        supports_vision:Some(i%3==0),supports_reasoning:Some(i%2!=0),modality:"text".into(),..Default::default()
    }).collect::<Vec<_>>();
    let mut state=crate::ui::metadata_page::MetaUi::default();
    let _=crate::ui::metadata_page::show(ui,Some(&meta),None,None,false,&mut state);
}


fn fixture_metadata_sync(ui: &mut Ui) {
    use crate::gateway::SyncView;
    let sync=vec![
        SyncView {source:"fixture-source".into(),items_found:1_303_000_000,items_updated:1_000_000,
            last_sync_at:Some(1_798_040_000),error:None},
        SyncView {source:"fixture-offline".into(),items_found:0,items_updated:0,last_sync_at:None,
            error:Some("Synthetic source unavailable".into())},
    ];
    let mut state=crate::ui::metadata_page::MetaUi::default();
    state.tab=1;
    let _=crate::ui::metadata_page::show(ui,None,Some(&sync),None,false,&mut state);
}
fn fixture_reliability(ui: &mut Ui, count: usize) {
    use crate::gateway::{AnalysisView,HotDep};
    let snap=synthetic_snapshot(2);
    let analysis=AnalysisView {
        total_attempts:1_303_000_000,successful_attempts:1_302_000_000,failed_attempts:1_000_000,
        fallback_attempts:1_000,
        top_error_categories:(0..count).map(|i|(format!("fixture-err-{i:02}"),1_000-i as u64)).collect(),
        recommendations:(0..count).map(|i|format!("Synthetic repair suggestion {i:02}: inspect the upstream attempt evidence.")).collect(),
        hot_deployments:(0..count).map(|i|HotDep {
            deployment:format!("fixture-deploy-{i:02}"),provider:format!("fixture-channel-{:02}",i%2),
            model_id:format!("fixture/model-{i:02}"),attempts:12_345,failures:1_000-i as u64,
            last_error_category:if i%2==0 {"rate_limited".into()}else{"transport_error".into()},
            last_http_status:(i%2==0).then_some(429),..Default::default()
        }).collect(),
    };
    let mut state=crate::ui::reliability_page::ReliabilityUi::default();
    let _=crate::ui::reliability_page::show(ui,&snap,Some(&analysis),None,None,None,None,false,&mut state);
}
fn fixture_analytics_tasks(ui: &mut Ui, count: usize) {
    use crate::gateway::TaskView;
    let snap=synthetic_snapshot(3);
    let history=synthetic_history();
    let tasks=(0..count).map(|i|TaskView {
        agent:format!("fixture-agent-{i:02}"),task_kind:if i%2==0 {"chat".into()}else{"tool".into()},
        model_id:format!("fixture/model-{i:02}"),provider:format!("fixture-channel-{:02}",i%3),
        request_count:1_303_000_000+i as u64,success_count:1_302_000_000+i as u64,error_count:1_000_000,
        avg_latency_ms:130+i as u64*10,prompt_tokens:1_303_000_000,completion_tokens:456_789,
        last_used_at:(i%3!=0).then_some(1_798_040_000),
    }).collect::<Vec<_>>();
    let mut state=crate::ui::analytics_page::AnalyticsUi::default();
    state.tab=1;
    let _=crate::ui::analytics_page::show(ui,&snap,None,Some(&tasks),&history,false,&mut state,"fixture-only");
}
fn fixture_strategy(ui: &mut Ui, count: usize) {
    use crate::gateway::{FallbackAlias,ModelView,StrategyEntryView,StrategyView};
    use crate::ui::strategy_page::{FallbackRow,FallbacksState,SortKey,StrategyUi};
    // No StrategyUi::default(): that would read persisted user presets.
    // The fallback archive also remains unbound. No returned action is dispatched.
    let mut state=StrategyUi {draft:None,provider:None,sort:SortKey::Score,sort_asc:false,
        presets:Vec::new(),preset_name:String::new(),active_preset:None,note:None};
    let catalog=(0..count).map(|i|ModelView {
        model:format!("fixture/strategy-model-{i:02}"),provider:format!("fixture-channel-{:02}",i%2),
        enabled:true,reported_enabled:Some(true),available_keys:1,supported_keys:1,overall_status:"available".into(),
        provider_status:"healthy".into(),..Default::default()
    }).collect::<Vec<_>>();
    let strategy=StrategyView {strategy_effective:"scored".into(),strategy_config:"scored".into(),enabled:true,
        weight_reliability:0.5,weight_speed:0.3,weight_intelligence:0.2,min_reliability:0.6,penalty_scale:1.0,
        entries:catalog.iter().enumerate().map(|(i,m)|StrategyEntryView {
            provider:m.provider.clone(),model:m.model.clone(),score:0.99-i as f64*0.01,
            reliability:0.98,speed:0.9-i as f64*0.01,intelligence:0.8,headroom:0.75,penalty:1.0,
        }).collect()};
    let mut fb=FallbacksState::default();
    fb.loaded=true;
    fb.rows=vec![FallbackRow {trigger:catalog[0].model.clone(),
        chain:vec![FallbackAlias {provider:catalog[1].provider.clone(),model:catalog[1].model.clone()}]}];
    let _=crate::ui::strategy_page::show(ui,Some(&strategy),false,None,&mut state,&mut fb,&catalog);
}
fn fixture_routes_hot(ui: &mut Ui) {
    // The hot tab renders supplied state and returns actions only. No local
    // configuration access, process scan, reload or network dispatch.
    let mut state=crate::ui::routes_page::fixture_state(3,
        crate::config_io::ConfigIo::new("fixture-only-local-config"));
    let snap=synthetic_snapshot(2);
    let hot=vec![("fixture-status".into(),"synthetic-ready".into()),
        ("fixture-reload-count".into(),"3".into())];
    let _=crate::ui::routes_page::show(ui,&snap,None,None,Some(&hot),None,&mut state);
}


// Input is a separate, newly created sibling of the verified empty output
// directory. Keeping it separate preserves write_frame's output emptiness
// guard exactly. No caller-controlled path or production config is accepted.
fn route_input_dir(out: &Path) -> PathBuf {
    let mut name=out.file_name().expect("validated fixture output name").to_os_string();
    name.push("-route-input");
    out.with_file_name(name)
}
fn route_fixture_bytes() -> (Vec<u8>, Vec<u8>) {
    let mut yaml=String::from("providers:\n");
    for i in 0..24 {
        yaml.push_str(&format!("  fixture-provider-{i:02}:\n    enabled: true\n"));
    }
    yaml.push_str("routing:\n  strategy: scored\n  fail_threshold: 3\n  cooldown_seconds: 600\nadaptive_routing:\n  enabled: false\n  allow_paid: false\n  routing_groups:\n    fixture-group:\n      enabled: true\n      providers: [fixture-provider-00, fixture-provider-01]\n      models: [fixture-model-00, fixture-model-01]\n");
    let models=(0..20).map(|i|format!("fixture-model-{i:02}")).collect::<Vec<_>>();
    let state=serde_json::to_vec(&serde_json::json!({"provider_gates":{"fixture-provider-00":models}}))
        .expect("synthetic JSON is serializable");
    (yaml.into_bytes(),state)
}
fn init_route_fixture(out: &Path) -> Result<(), String> {
    let input=route_input_dir(out);
    // create_dir/create_new fail rather than touching existing directories/files.
    fs::create_dir(&input).map_err(|e|e.to_string())?;
    if !input.ancestors().all(plain_dir) {return Err("Unsafe synthetic input ancestry".into());}
    let (config,state)=route_fixture_bytes();
    for (name, bytes) in [("config.yaml",config),("state.json",state)] {
        let mut f=OpenOptions::new().write(true).create_new(true)
            .open(input.join(name)).map_err(|e|e.to_string())?;
        f.write_all(&bytes).map_err(|e|e.to_string())?;
        f.sync_all().map_err(|e|e.to_string())?;
    }
    if !route_fixture_unchanged(out) {return Err("Synthetic route inputs not verified".into());}
    Ok(())
}
fn route_fixture_unchanged(out: &Path) -> bool {
    let input=route_input_dir(out);
    if !input.ancestors().all(plain_dir) {return false;}
    let (config,state)=route_fixture_bytes();
    [("config.yaml",config),("state.json",state)].into_iter().all(|(name,bytes)| {
        let path=input.join(name);
        plain_file(&path) && fs::metadata(&path).is_ok_and(|m|m.len()==bytes.len() as u64) &&
            fs::read(&path).is_ok_and(|actual|actual==bytes)
    })
}

// Local credential UI gets its own synthetic-only immutable sibling. No
// user-provided directory or real credentials; create_new refuses reuse.
fn key_input_dir(out: &Path) -> PathBuf {
    let mut name=out.file_name().expect("validated fixture output name").to_os_string();
    name.push("-key-input");
    out.with_file_name(name)
}
fn key_fixture_bytes() -> (Vec<u8>, Vec<u8>) {
    let config=String::from("providers:\n  fixture-provider-00:\n    enabled: true\n    base_url: https://fixture.invalid/v1\n  fixture-provider-01:\n    enabled: false\n");
    let mut keys=String::from("providers:\n  fixture-provider-00:\n    api_keys:\n");
    for i in 0..8 { keys.push_str(&format!("      - SYNTHETIC_FIXTURE_KEY_{i:04}\n")); }
    keys.push_str("  fixture-provider-01:\n    api_keys:\n      - SYNTHETIC_FIXTURE_KEY_0100\n");
    let mut config=config;
    let disabled=crate::config_io::key_fingerprint("SYNTHETIC_FIXTURE_KEY_0100");
    config.push_str(&format!("    disabled_keys:\n      - {disabled}\n"));
    (config.into_bytes(),keys.into_bytes())
}
fn init_key_fixture(out: &Path) -> Result<(), String> {
    let input=key_input_dir(out);
    fs::create_dir(&input).map_err(|e|e.to_string())?;
    if !input.ancestors().all(plain_dir) { return Err("Unsafe synthetic key ancestry".into()); }
    let (config,keys)=key_fixture_bytes();
    for (name,bytes) in [("config.yaml",config),("keys.yaml",keys)] {
        let mut f=OpenOptions::new().write(true).create_new(true)
            .open(input.join(name)).map_err(|e|e.to_string())?;
        f.write_all(&bytes).map_err(|e|e.to_string())?;
        f.sync_all().map_err(|e|e.to_string())?;
    }
    if !key_fixture_unchanged(out) {return Err("Synthetic key inputs not verified".into());}
    Ok(())
}
fn key_fixture_unchanged(out: &Path) -> bool {
    let input=key_input_dir(out);
    if !input.ancestors().all(plain_dir) || !fs::read_dir(&input).is_ok_and(|entries|entries.count()==2) {return false;}
    let (config,keys)=key_fixture_bytes();
    [("config.yaml",config),("keys.yaml",keys)].into_iter().all(|(name,bytes)|{
        let path=input.join(name);
        plain_file(&path) && fs::metadata(&path).is_ok_and(|m|m.len()==bytes.len() as u64)
            && fs::read(&path).is_ok_and(|actual|actual==bytes)
    })
}

struct Selection { case: Case, width: f32, height: f32, dark: bool, nonce: String }
fn parse(args: &[String]) -> Option<Selection> {
    let [flag, case, width, theme, nonce] = args else { return None; };
    if flag != "--fixture-frame-export" || nonce.len() != 32 ||
        !nonce.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) { return None; }
    let (width, height) = match width.as_str() { "1600" => (1600.0, 1000.0), "900" => (900.0, 1100.0), "900x560" => (900.0, 560.0), _ => return None };
    let dark = match theme.as_str() { "light" => false, "graphite" => true, _ => return None };
    Some(Selection { case: Case::parse(case)?, width, height, dark, nonce: nonce.clone() })
}
fn plain_dir(path: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    fs::symlink_metadata(path).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink() && m.file_attributes() & 0x400 == 0)
}
fn plain_file(path: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && !m.file_type().is_symlink() && m.file_attributes() & 0x400 == 0)
}
fn output_dir(exe: &Path, selection: &Selection) -> Result<PathBuf, String> {
    if !exe.is_absolute() || !plain_file(exe) { return Err("Fixture executable must be an absolute regular non-reparse file".into()); }
    let parent = exe.parent().ok_or("Missing fixture executable parent")?;
    // Check every ancestor, not only the trailing directory. Reject junctions,
    // symlinks and other reparse points. This is not a lock against concurrent
    // same-user directory replacement.
    if !parent.ancestors().all(plain_dir) { return Err("Unsafe fixture executable directory ancestry".into()); }
    // Restrict the diagnostic to an isolated subdirectory of local TEMP.
    // A user-supplied path or a test executable beside production config is
    // not an accepted output scope.
    use std::path::{Component, Prefix};
    let local_drive = |p: &Path| matches!(p.components().next(),
        Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)));
    let temp = std::env::temp_dir();
    if !temp.is_absolute() || !local_drive(&temp) || !temp.ancestors().all(plain_dir) {
        return Err("Unsafe local TEMP ancestry".into());
    }
    let canonical_temp = temp.canonicalize().map_err(|_|"Cannot resolve local TEMP")?;
    let canonical_parent = parent.canonicalize().map_err(|_|"Cannot resolve fixture directory")?;
    if !local_drive(&canonical_parent) || canonical_parent == canonical_temp
        || !canonical_parent.starts_with(&canonical_temp) {
        return Err("Fixture executable must be isolated under local TEMP".into());
    }
    let dir = parent.join(format!(".fag-console-fixture-{}", selection.nonce));
    if !plain_dir(&dir) { return Err("Create a fresh, non-reparse fixture directory next to test executable".into()); }
    let mut entries = fs::read_dir(&dir).map_err(|e| e.to_string())?;
    if entries.next().is_some() { return Err("Fixture directory must be empty; no overwrites".into()); }
    Ok(dir)
}
#[derive(Clone, Copy)]
struct Geometry { width: f32, height: f32, content_width: f32, pixels_per_point: f32 }
impl Geometry {
    fn current(ctx: &Context, content_width: f32) -> Self {
        let rect = ctx.viewport_rect();
        Self { width: rect.width(), height: rect.height(), content_width, pixels_per_point: ctx.pixels_per_point() }
    }
    fn correct(self, s: &Selection) -> bool {
        (self.width - s.width).abs() <= 2.0 && (self.height - s.height).abs() <= 2.0
            && self.content_width.is_finite() && self.content_width > 0.0 && self.content_width <= self.width + 2.0
            && self.pixels_per_point.is_finite() && (0.5..=4.0).contains(&self.pixels_per_point)
    }
    fn record(self) -> serde_json::Value {
        serde_json::json!({"width_points":self.width, "height_points":self.height,
            "content_width_points":self.content_width, "pixels_per_point":self.pixels_per_point})
    }
}

// Inspect only the window owned by this synthetic fixture. Never enumerate
// other windows or read the desktop. Winit reports physical size directly.
#[derive(Clone, Copy)]
struct NativeFrame {
    inner_pixels: [u32; 2],
    monitor_pixels: Option<[u32; 2]>,
    native_ppp: f32,
}
impl NativeFrame {
    fn current(frame: &eframe::Frame) -> Option<Self> {
        let window = frame.winit_window()?;
        let inner = window.inner_size();
        let monitor_pixels = window.current_monitor().map(|monitor| {
            let size = monitor.size();
            [size.width, size.height]
        });
        Some(Self { inner_pixels:[inner.width,inner.height],
            monitor_pixels, native_ppp:window.scale_factor() as f32 })
    }
    fn record(self) -> serde_json::Value {
        serde_json::json!({"inner_pixels":self.inner_pixels, "monitor_pixels":self.monitor_pixels,
            "native_pixels_per_point":self.native_ppp})
    }
}
#[derive(Clone, Copy)]
struct Observation {
    geometry: Geometry, native: Option<NativeFrame>,
    egui_native_ppp: Option<f32>, visible: Option<bool>,
}
impl Observation {
    fn current(ctx:&Context,frame:&eframe::Frame,content_width:f32) -> Self {
        Self { geometry:Geometry::current(ctx,content_width), native:NativeFrame::current(frame),
            egui_native_ppp:ctx.native_pixels_per_point(), visible:ctx.input(|i| i.viewport().visible()) }
    }
    fn record(self) -> serde_json::Value {
        serde_json::json!({"viewport":self.geometry.record(), "native":self.native.map(NativeFrame::record),
            "egui_native_pixels_per_point":self.egui_native_ppp, "visible":self.visible})
    }
}

// Initial Windows viewport sizes can be monitor-clamped. Fit the *same*
// requested logical geometry into the current monitor with a conservative
// 96 physical pixel allowance for borders/taskbar. Only this fixture's egui
// scale changes. Never change OS display settings or request an oversized
// window. If the monitor cannot fit at least 0.5 px/point, fail closed.
const MONITOR_MARGIN_PIXELS: u32 = 96;
fn fit_ppp(s:&Selection,monitor:[u32;2]) -> Option<f32> {
    let width = monitor[0].checked_sub(MONITOR_MARGIN_PIXELS)? as f32;
    let height = monitor[1].checked_sub(MONITOR_MARGIN_PIXELS)? as f32;
    let max = (width/s.width).min(height/s.height).min(1.0);
    let ppp = (max*20.0).floor()/20.0;
    (ppp.is_finite() && (0.5..=1.0).contains(&ppp)).then_some(ppp)
}
fn close_scale(a:f32,b:f32) -> bool { (a-b).abs() <= 0.001 }
#[derive(Clone, Copy)]
struct FitPlan { monitor_pixels:[u32;2], native_ppp:f32, target_ppp:f32 }
impl FitPlan {
    fn choose(s:&Selection, native:NativeFrame) -> Option<Self> {
        let monitor_pixels=native.monitor_pixels?;
        let target_ppp=fit_ppp(s,monitor_pixels)?;
        if !native.native_ppp.is_finite() || native.native_ppp <= 0.0 {return None;}
        Some(Self{monitor_pixels,native_ppp:native.native_ppp,target_ppp})
    }
    fn native_matches(self, o:Observation) -> bool {
        o.native.is_some_and(|n| n.monitor_pixels==Some(self.monitor_pixels)
            && close_scale(n.native_ppp,self.native_ppp))
            && o.egui_native_ppp.is_some_and(|n| close_scale(n,self.native_ppp))
    }
    fn scale_ready(self,o:Observation) -> bool {
        self.native_matches(o) && close_scale(o.geometry.pixels_per_point,self.target_ppp)
    }
    fn geometry_ready(self,s:&Selection,o:Observation) -> bool {
        self.scale_ready(o) && o.visible!=Some(false) && o.geometry.correct(s)
            && o.native.is_some_and(|n| {
                let width=n.inner_pixels[0] as f32;
                let height=n.inner_pixels[1] as f32;
                (width-s.width*self.target_ppp).abs()<=3.0 && (height-s.height*self.target_ppp).abs()<=3.0
                    && (width-o.geometry.width*o.geometry.pixels_per_point).abs()<=3.0
                    && (height-o.geometry.height*o.geometry.pixels_per_point).abs()<=3.0
            })
    }
    fn record(self) -> serde_json::Value {
        serde_json::json!({"monitor_pixels":self.monitor_pixels,"native_pixels_per_point":self.native_ppp,
            "target_pixels_per_point":self.target_ppp})
    }
}
fn valid_frame(image: &ColorImage, g: Geometry) -> bool {
    let [w,h] = image.size;
    if !(100..=4096).contains(&w) || !(80..=4096).contains(&h) ||
        w.checked_mul(h) != Some(image.pixels.len()) ||
        (w as f32 - g.width*g.pixels_per_point).abs() > 3.0 ||
        (h as f32 - g.height*g.pixels_per_point).abs() > 3.0 { return false; }
    let first = image.pixels[(h/16)*w+w/16];
    (1..16).any(|y| (1..16).any(|x| image.pixels[(y*h/16)*w+x*w/16] != first))
}
fn write_frame(dir: &Path, s: &Selection, g: Geometry, image: &ColorImage) -> Result<(),String> {
    // Only the fixed owned output names, no arbitrary destination, no overwrites.
    // Re-check executable ancestry, output identity and emptiness immediately
    // before writing. create_new still refuses any existing output leaf.
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    if output_dir(&exe, s)?.as_path() != dir || !g.correct(s) || !valid_frame(image,g) {
        return Err("Invalid or unsafe fixture frame".into());
    }
    let [w,h] = image.size;
    let png = OpenOptions::new().write(true).create_new(true).open(dir.join("frame.png")).map_err(|e|e.to_string())?;
    let mut writer = BufWriter::new(png);
    let rgba: Vec<u8> = image.pixels.iter().flat_map(|pixel: &Color32| pixel.to_srgba_unmultiplied()).collect();
    image::codecs::png::PngEncoder::new(&mut writer)
        .write_image(&rgba,w as u32,h as u32,image::ExtendedColorType::Rgba8).map_err(|e|e.to_string())?;
    writer.flush().map_err(|e|e.to_string())?;
    writer.get_ref().sync_all().map_err(|e|e.to_string())?;
    let mut meta=OpenOptions::new().write(true).create_new(true).open(dir.join("frame.json")).map_err(|e|e.to_string())?;
    let record=serde_json::json!({
        "synthetic_only":true, "scope":"actual_component_frame_not_full_application",
        "renderer":"glow", "case":s.case.name(), "theme":if s.dark {"graphite"} else {"light"},
        "requested_width_points":s.width, "requested_height_points":s.height,
        "actual_width_points":g.width, "actual_height_points":g.height, "content_width_points":g.content_width, "pixels_per_point":g.pixels_per_point,
        "pixel_width":w, "pixel_height":h, "nonblank":true,
        "nonce":s.nonce, "pid":std::process::id(),
        "build_version":env!("HARBOR_CONSOLE_BUILD_VERSION"),
        "build_sha":env!("HARBOR_CONSOLE_BUILD_SHA"),
    });
    serde_json::to_writer_pretty(&mut meta,&record).map_err(|e|e.to_string())?;
    meta.write_all(b"\n").map_err(|e|e.to_string())?;
    meta.sync_all().map_err(|e|e.to_string())?;
    Ok(())
}

struct FixtureApp {
    selection: Selection, dir: PathBuf, token: UserData, started: Instant,
    first: Option<Observation>, latest: Option<Observation>, last_layout: Option<Geometry>,
    plan: Option<FitPlan>, resize_sent: Option<Instant>, stable_frames: u8,
    request: Option<Observation>, callbacks: u8, callback_pixels: Option<[usize;2]>,
    success: Arc<AtomicBool>, done: bool,
}
impl FixtureApp {
    fn observe(&mut self,o:Observation) {
        if self.first.is_none() {self.first=Some(o);}
        self.latest=Some(o);
    }
    // Exactly one bounded, content-free final receipt on stderr, including
    // failures that occur before the screenshot command is even submitted.
    // No extra files are created on timeout; identity stdout stays unchanged.
    fn receipt(&self,status:&str) {
        let record=serde_json::json!({
            "schema":"harbor-console-fixture-frame-receipt-v1", "synthetic_only":true,
            "status":status, "case":self.selection.case.name(), "theme":if self.selection.dark {"graphite"} else {"light"},
            "nonce":self.selection.nonce, "pid":std::process::id(),
            "build_version":env!("HARBOR_CONSOLE_BUILD_VERSION"), "build_sha":env!("HARBOR_CONSOLE_BUILD_SHA"),
            "elapsed_ms":self.started.elapsed().as_millis() as u64,
            "requested_points":[self.selection.width,self.selection.height],
            "first_observation":self.first.map(Observation::record),
            "last_observation":self.latest.map(Observation::record),
            "last_layout":self.last_layout.map(Geometry::record),
            "fit_plan":self.plan.map(FitPlan::record),
            "resize_requests":u8::from(self.resize_sent.is_some()),
            "stable_frames":self.stable_frames,
            "screenshot_requests":u8::from(self.request.is_some()),
            "screenshot_request_geometry":self.request.map(Observation::record),
            "matching_callbacks":self.callbacks, "callback_pixels":self.callback_pixels,
        });
        let stderr=std::io::stderr();
        let mut writer=stderr.lock();
        if serde_json::to_writer(&mut writer,&record).is_ok() {
            let _=writer.write_all(b"\n");
            let _=writer.flush();
        }
    }
    fn finish(&mut self,ctx:&Context,status:&str) {
        if self.done {return;}
        self.done=true;
        self.receipt(status);
        ctx.send_viewport_cmd(ViewportCommand::Close);
    }
    fn timeout_status(&self)->&'static str {
        if self.plan.is_none() {"monitor-or-native-scale-unavailable"}
        else if self.resize_sent.is_none() {"fixture-scale-not-settled"}
        else if self.request.is_none() {"viewport-geometry-not-settled"}
        else {"screenshot-callback-missing"}
    }
}
impl Drop for FixtureApp {
    fn drop(&mut self) {
        if !self.done {self.receipt("window-closed-or-integration-aborted");}
    }
}
// No interactive input is accepted in this executable. Preserve native
// screenshot callbacks (and their matching-count oracle) and viewport metadata.
fn suppress_fixture_input(raw: &mut egui::RawInput) {
    raw.events.retain(|event| matches!(event, Event::Screenshot { .. }));
    raw.modifiers = egui::Modifiers::NONE;
    raw.hovered_files.clear();
    raw.dropped_files.clear();
}

// The Key renderer constructs ConfigIo::default; force its process-local
// environment and working directory to the validated fresh fixture directory
// before constructing that case. No actual config files are opened.
fn key_fixture_isolated(dir: &Path) -> bool {
    let expected=dir.canonicalize().ok();
    let configured=std::env::var_os("FAG_GATEWAY_DIR").map(PathBuf::from)
        .filter(|p|p.is_absolute() && p.ancestors().all(plain_dir))
        .and_then(|p|p.canonicalize().ok());
    let cwd=std::env::current_dir().ok().filter(|p|p.is_absolute() && p.ancestors().all(plain_dir))
        .and_then(|p|p.canonicalize().ok());
    expected.is_some() && configured==expected && cwd==expected
}

impl eframe::App for FixtureApp {
    fn clear_color(&self, _visuals:&egui::Visuals)->[f32;4] {
        [0.988,0.988,0.988,1.0] // match production App::clear_color
    }
    fn raw_input_hook(&mut self, _ctx:&Context, raw:&mut egui::RawInput) {
        suppress_fixture_input(raw);
    }
    fn logic(&mut self, ctx:&Context, frame:&mut eframe::Frame) {
        if self.done || ctx.viewport_id()!=ViewportId::ROOT {return;}
        let o=Observation::current(ctx,frame,f32::NAN);
        self.observe(o);
        if let Some(requested)=self.request {
            let (count,captured)=ctx.input(|input| {
                let mut count=0u8;
                let mut captured=None;
                for event in &input.events {
                    if let Event::Screenshot {viewport_id,user_data,image}=event {
                        if *viewport_id==ViewportId::ROOT && *user_data==self.token {
                            count=count.saturating_add(1);
                            if captured.is_none() {captured=Some(image.clone());}
                        }
                    }
                }
                (count,captured)
            });
            if let Some(image)=captured {
                self.callbacks=count;
                self.callback_pixels=Some(image.size);
                if self.started.elapsed()>=Duration::from_secs(15) {
                    self.finish(ctx,"screenshot-callback-after-deadline");
                    return;
                }
                // The callback is a later pass, before its UI layout. Retain
                // the measured content width of the exact requested frame,
                // but separately require the current native/logical geometry
                // to still match it and the returned pixels to match native.
                let current=Observation {geometry:Geometry {content_width:requested.geometry.content_width,
                    ..o.geometry},..o};
                let same_native=requested.native.zip(current.native).is_some_and(|(a,b)|
                    a.inner_pixels==b.inner_pixels && image.size==[b.inner_pixels[0] as usize,b.inner_pixels[1] as usize]);
                if count!=1 || !same_native || !self.plan.is_some_and(|p|
                    p.geometry_ready(&self.selection,requested) && p.geometry_ready(&self.selection,current)) {
                    self.finish(ctx,"screenshot-callback-geometry-mismatch");
                    return;
                }
                if !valid_frame(&image,requested.geometry) {
                    self.finish(ctx,"screenshot-callback-invalid-or-blank");
                    return;
                }
                if self.selection.case.route_editor() && !route_fixture_unchanged(&self.dir) {
                    self.finish(ctx,"synthetic-route-input-changed");
                    return;
                }
                if self.selection.case == Case::KeysLocal && !key_fixture_unchanged(&self.dir) {
                    self.finish(ctx,"synthetic-key-input-changed");
                    return;
                }
                match write_frame(&self.dir,&self.selection,requested.geometry,&image) {
                    Ok(())=>{
                        self.success.store(true,Ordering::Release);
                        self.finish(ctx,"ok");
                    }
                    Err(e)=>{
                        eprintln!("Fixture frame export failed: {e}");
                        self.finish(ctx,"frame-write-failed");
                    }
                }
                return;
            }
        }
        if self.started.elapsed()>=Duration::from_secs(15) {
            self.finish(ctx,self.timeout_status());
            return;
        }
        // The integration can call logic without painting a hidden window.
        // Keep the single overall deadline observable in that case as well.
        ctx.request_repaint_after(Duration::from_millis(150));
    }
    fn ui(&mut self, ui:&mut Ui, frame:&mut eframe::Frame) {
        let ctx=ui.ctx().clone();
        if self.done || ctx.viewport_id()!=ViewportId::ROOT {return;}
        let mut o=Observation::current(&ctx,frame,ui.available_width());
        self.observe(o);
        if self.plan.is_none() {
            ui.label("Preparing fixed synthetic viewport");
            if let Some(n)=o.native {
                if n.monitor_pixels.is_some() && n.native_ppp.is_finite() && n.native_ppp>0.0
                    && o.egui_native_ppp.is_some_and(|p| close_scale(p,n.native_ppp)) {
                    let Some(plan)=FitPlan::choose(&self.selection,n) else {
                        self.finish(&ctx,"monitor-too-small-for-minimum-fixture-scale");
                        return;
                    };
                    // Egui applies the requested scale at the next pass.
                    // Do not issue the resize until that scale is effective.
                    self.plan=Some(plan);
                    ctx.set_pixels_per_point(plan.target_ppp);
                }
            }
            return;
        }
        let Some(plan)=self.plan else {return;};
        if !plan.native_matches(o) {
            self.finish(&ctx,"native-monitor-or-scale-changed");
            return;
        }
        if self.resize_sent.is_none() {
            ui.label("Waiting for fixture scale");
            if plan.scale_ready(o) {
                self.resize_sent=Some(Instant::now());
                // Winit converts points using its current pixels_per_point.
                // This is the sole programmatic resize, after scale settles.
                ctx.send_viewport_cmd(ViewportCommand::InnerSize(egui::vec2(
                    self.selection.width,self.selection.height)));
            }
            return;
        }
        if !plan.geometry_ready(&self.selection,o) {
            self.stable_frames=0;
            if self.request.is_some() {
                self.finish(&ctx,"viewport-changed-after-screenshot-request");
            } else {
                ui.label("Waiting for exact logical viewport");
            }
            return;
        }
        let page = match self.selection.case {
            Case::Dashboard | Case::DashboardWeek | Case::DashboardMonth => crate::Page::Dashboard,
            Case::Keys | Case::KeysList | Case::KeysQuotaWindow | Case::KeysLocal | Case::Provider => crate::Page::Keys,
            Case::Models | Case::ModelsSparse | Case::ModelsDense | Case::ModelsEnabled => crate::Page::Models,
            Case::LiveFrozen | Case::LiveDense => crate::Page::LiveFlow,
            Case::RouteConfig | Case::RouteGroupEdit => crate::Page::Routes,
            _ => crate::Page::Analytics,
        };
        let status=crate::ToolbarStatus {label:"合成监控", detail:"仅合成数据，无真实 Key",
            color:crate::theme::graphite::GREEN, age:Some(Duration::from_secs(1)),inspectable:false};
        let anomaly_count=match self.selection.case {
            Case::Dashboard | Case::DashboardWeek | Case::DashboardMonth => Some(synthetic_snapshot(12).providers.iter().filter(|p|
                matches!(p.computed_status.as_str(),"degraded"|"unhealthy"|"exhausted")).count()),
            Case::Keys | Case::KeysList | Case::KeysQuotaWindow | Case::Provider => Some(synthetic_key_workbench_snapshot(matches!(self.selection.case, Case::Keys | Case::KeysList | Case::KeysQuotaWindow)).providers.iter().filter(|p|
                matches!(p.computed_status.as_str(),"degraded"|"unhealthy"|"exhausted")).count()),
            _ => Some(2),
        };
        let _=crate::show_navigation(ui,page,&status,anomaly_count);
        crate::show_footer(ui, "fixture-only", Some("synthetic"), 3, None);
        // Overview is tested against the exact production 44px nav + 28px
        // statusbar budget, not a diagnostic-only extra row. Its window title,
        // synthetic status label, footer and capture receipt still identify
        // it as synthetic, and all input remains suppressed.
        if !matches!(self.selection.case,Case::AnalyticsOverview|Case::AnalyticsOverviewRequests|Case::AnalyticsOverviewMissing){
            ui.label("SYNTHETIC VISUAL FIXTURE — actual component frame, no user data");ui.add_space(2.0);
        }
        let mut content_width=f32::NAN;
        let mut case_ok=false;
        // Mirror each production theme boundary. Dashboard, keys, models,
        // metadata, reliability, strategy and routes now own theirs. The
        // Analytics/Trace family and settings-only pure block use the same
        // outer graphite page that their actual production entry requires.
        let mut render=|ui:&mut Ui| {
            content_width=ui.available_width();
            case_ok=self.selection.case.show(ui,&self.dir);
        };
        match self.selection.case {
            Case::AnalyticsDaily | Case::AnalyticsOverview | Case::AnalyticsOverviewRequests | Case::AnalyticsOverviewMissing | Case::AnalyticsTasksSparse | Case::AnalyticsTasksDense |
            Case::AnalyticsWeekOverview | Case::AnalyticsFailures | Case::SettingsStatusAppearance |
            Case::Context | Case::LiveFrozen | Case::LiveDense | Case::Trace =>
                crate::theme::graphite::page(ui,render),
            _ => render(ui),
        }
        if !case_ok {
            self.finish(&ctx,"synthetic-component-render-failed");
            return;
        }
        o=Observation::current(&ctx,frame,content_width);
        self.observe(o);
        self.last_layout=Some(o.geometry);
        if !plan.geometry_ready(&self.selection,o) {
            self.stable_frames=0;
            if self.request.is_some() {self.finish(&ctx,"layout-changed-after-screenshot-request");}
            return;
        }
        self.stable_frames=self.stable_frames.saturating_add(1);
        // Let the accepted geometry persist for at least two rendered passes
        // and 300 ms after the one resize. Request exactly one app-owned frame.
        // No blind retries on blank, wrong-sized, or missing callbacks.
        let stable_needed=if self.selection.case.route_editor() {4} else {2};
        if self.request.is_none() && self.stable_frames>=stable_needed
            && self.resize_sent.is_some_and(|t| t.elapsed()>=Duration::from_millis(300)) {
            self.request=Some(o);
            ctx.send_viewport_cmd(ViewportCommand::Screenshot(self.token.clone()));
        }
    }
}
// Runtime identity is a structured receipt, not a raw optimized PE substring.
fn is_build_identity_request(args: &[String]) -> bool {
    args.len() == 1 && args[0] == "--fixture-build-identity"
}
fn build_identity() -> serde_json::Value {
    serde_json::json!({
        "schema": "harbor-console-fixture-build-v1",
        "synthetic_only": true,
        "build_version": env!("HARBOR_CONSOLE_BUILD_VERSION"),
        "build_sha": env!("HARBOR_CONSOLE_BUILD_SHA"),
        "fixture_command": "--fixture-frame-export",
    })
}
pub(crate) fn run() -> Result<(),eframe::Error> {
    let args:Vec<String>=std::env::args().skip(1).collect();
    // The exact metadata-only command never initializes a viewport, resolves
    // a fixture/output path, loads settings or constructs the normal App.
    if is_build_identity_request(&args) {
        let stdout = std::io::stdout();
        let mut writer = stdout.lock();
        if serde_json::to_writer(&mut writer, &build_identity()).is_err()
            || writer.write_all(b"\n").is_err() || writer.flush().is_err()
        {
            std::process::exit(2);
        }
        return Ok(());
    }
    let Some(selection)=parse(&args) else {eprintln!("Invalid fixed fixture arguments");std::process::exit(2)};
    let dir=match std::env::current_exe().map_err(|e|e.to_string()).and_then(|exe|output_dir(&exe,&selection)) {
        Ok(d)=>d,Err(e)=>{eprintln!("{e}");std::process::exit(2)}
    };
    if (selection.case.key_case() || selection.case.route_editor()) && !key_fixture_isolated(&dir) {
        eprintln!("Key/route editor fixture requires an isolated process working directory and FAG_GATEWAY_DIR exactly equal to its fresh output directory");
        std::process::exit(2);
    }
    if selection.case.route_editor() {
        if let Err(e)=init_route_fixture(&dir) {
            eprintln!("Could not initialize synthetic route input: {e}");
            std::process::exit(2);
        }
    }
    if selection.case == Case::KeysLocal {
        if let Err(e)=init_key_fixture(&dir) {
            eprintln!("Could not initialize synthetic key input: {e}");
            std::process::exit(2);
        }
    }
    let success=Arc::new(AtomicBool::new(false));
    let receipt=success.clone();
    let options=eframe::NativeOptions {
        viewport:egui::ViewportBuilder::default()
            .with_title(format!("Harbor Synthetic Fixture — {}",selection.case.name()))
            .with_inner_size([640.0,400.0])
            .with_resizable(true),
        persist_window: false,
        ..Default::default()
    };
    eframe::run_native("fag-console-synthetic-fixture",options,Box::new(move |cc|{
        crate::theme::install_fonts(&cc.egui_ctx);
        crate::theme::apply_light(&cc.egui_ctx);
        crate::theme::set_graphite(&cc.egui_ctx,selection.dark);
        crate::kernel::i18n::set_lang(crate::kernel::i18n::Lang::Zh);
        let token=UserData::new(selection.nonce.clone());
        Ok(Box::new(FixtureApp{selection,dir,token,started:Instant::now(),
            first:None,latest:None,last_layout:None,plan:None,resize_sent:None,stable_frames:0,
            request:None,callbacks:0,callback_pixels:None,success:receipt,done:false}))
    }))?;
    if !success.load(Ordering::Acquire) {std::process::exit(2);}
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn key_fixture_dense_case_has_eight_keys_and_preserves_sparse_backdrop() {
        let original=synthetic_snapshot(3);
        let sparse=synthetic_key_workbench_snapshot(false);
        let dense=synthetic_key_workbench_snapshot(true);
        assert_eq!(original.providers.iter().map(|p|p.keys.len()).collect::<Vec<_>>(),[3,3,3]);
        assert_eq!(sparse.providers.iter().map(|p|p.keys.len()).collect::<Vec<_>>(),[3,3,3]);
        assert_eq!(dense.providers.iter().map(|p|p.keys.len()).collect::<Vec<_>>(),[8,3,3]);
        let p=&dense.providers[0];
        assert_eq!(p.total_keys,8);
        assert_eq!(p.total_keys_reported,Some(8));
        assert!(p.keys_reported);
        assert!(sparse.providers.iter().all(|p| p.keys_reported && p.total_keys_reported==Some(3)));
        assert_eq!(p.available_keys,2);
        assert_eq!(p.keys[0].masked,"••••0000");
        assert_eq!(p.keys[0].tpm_used,Some(13_500));
        assert_eq!(p.keys[1].last_error_status,Some(429));
        assert_eq!(p.keys[2].last_error_status,Some(401));
        assert_eq!(p.keys[6].disabled_by_config,Some(true));
        assert!(p.keys[7].operator_disabled.is_none() && p.keys[7].rpm_used.is_none());
        assert_eq!(p.keys.iter().map(|k|&k.key_id).collect::<std::collections::HashSet<_>>().len(),8);
        assert_eq!(sparse.providers[0].keys[0].tpm_used,None);
        assert_eq!(dense.total_requests,original.total_requests);
    }
    #[test]
    fn key_quota_fixture_uses_current_axes_missing_and_legacy_evidence() {
        let s=synthetic_key_quota_snapshot();let keys=&s.providers[0].keys;
        assert_eq!((keys[0].rpm_used,keys[0].rpd_used,keys[0].tpm_used,keys[0].tpd_used),(Some(0),Some(30),Some(0),Some(0)));
        assert_eq!((keys[0].rpm_limit,keys[0].rpd_limit),(Some(60),Some(500)));
        assert_eq!((keys[1].rpm_used,keys[1].rpd_used,keys[1].tpm_used,keys[1].tpd_used),(None,None,None,None));
        assert_eq!((keys[1].rpm_limit,keys[1].rpd_limit),(None,Some(500)));
        assert_eq!((keys[2].rpm_used,keys[2].rpd_used,keys[2].tpm_used,keys[2].tpd_used),(Some(17),Some(170),Some(25000),Some(150000)));
        assert_eq!(keys[0].masked,"••••0000");assert_eq!(keys.len(),8);
    }
    #[test]
    fn enabled_default_fixture_explicit_count_and_catalog_count() {
        let rows=enabled_model_fixture();
        assert_eq!(rows.len(),678);
        assert_eq!(rows.iter().filter(|r|r.reported_enabled==Some(true)).count(),48);
        assert!(rows.iter().any(|r|r.reported_enabled.is_none()));
        assert!(rows.iter().any(|r|r.reported_enabled==Some(true)&&r.reported_error_total==Some(0)));
        assert!(rows.iter().any(|r|r.reported_enabled==Some(true)&&r.reported_error_total.is_some_and(|n|n>0)));
        assert!(rows.iter().any(|r|r.reported_enabled==Some(true)&&r.reported_error_total.is_none()));
        assert_eq!(rows.iter().map(|r|&r.model).collect::<std::collections::HashSet<_>>().len(),678);
    }
    #[test]
    fn local_key_fixture_only_synthetic_values_and_exact_scope() {
        let (config,keys)=key_fixture_bytes();
        let cfg:serde_yaml::Value=serde_yaml::from_slice(&config).unwrap();
        let vals:serde_yaml::Value=serde_yaml::from_slice(&keys).unwrap();
        let providers=vals["providers"].as_mapping().unwrap();
        assert_eq!(providers.len(),2);
        let mut total=0;
        for (_,row) in providers {
            for value in row["api_keys"].as_sequence().unwrap() {
                assert!(value.as_str().unwrap().starts_with("SYNTHETIC_FIXTURE_KEY_"));
                total+=1;
            }
        }
        assert_eq!(total,9);
        assert_eq!(cfg["providers"]["fixture-provider-01"]["enabled"].as_bool(),Some(false));
    }
    #[test]
    fn synthetic_local_key_input_refuses_reuse_change_or_extra_file() {
        let unique=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let root=std::env::temp_dir().join(format!("harbor-fixture-key-input-{}-{unique}",std::process::id()));
        fs::create_dir(&root).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup { fn drop(&mut self) {let _=fs::remove_dir_all(&self.0);} }
        let _cleanup=Cleanup(root.clone());
        let root=root.canonicalize().unwrap();
        assert!(root.ancestors().all(plain_dir),"fixture temp ancestry must be safe");
        let out=root.join(".fag-console-fixture-0123456789abcdef0123456789abcdef");
        fs::create_dir(&out).unwrap();
        assert!(init_key_fixture(&out).is_ok());
        assert!(key_fixture_unchanged(&out));
        assert!(init_key_fixture(&out).is_err(),"never overwrite existing input");
        assert!(key_fixture_unchanged(&out));
        let input=key_input_dir(&out);
        let extra=input.join("unexpected");
        fs::write(&extra,b"synthetic").unwrap();
        assert!(!key_fixture_unchanged(&out));
        fs::remove_file(&extra).unwrap();
        assert!(key_fixture_unchanged(&out));
        fs::write(input.join("keys.yaml"),b"synthetic changed").unwrap();
        assert!(!key_fixture_unchanged(&out));
        assert_eq!(fs::read_dir(&out).unwrap().count(),0);
    }
    fn args(case:&str,width:&str,theme:&str,nonce:&str)->Vec<String> {
        ["--fixture-frame-export",case,width,theme,nonce].into_iter().map(str::to_owned).collect()
    }
    #[test]
    fn fixture_identity_request_is_exact_and_compile_time_only() {
        let command = "--fixture-build-identity".to_owned();
        assert!(is_build_identity_request(&[command.clone()]));
        assert!(!is_build_identity_request(&[]));
        assert!(!is_build_identity_request(&[command.clone(), "extra".into()]));
        assert!(!is_build_identity_request(&["--FIXTURE-BUILD-IDENTITY".into()]));
        assert!(parse(&[command]).is_none());
        assert_eq!(build_identity(), serde_json::json!({
            "schema": "harbor-console-fixture-build-v1",
            "synthetic_only": true,
            "build_version": env!("HARBOR_CONSOLE_BUILD_VERSION"),
            "build_sha": env!("HARBOR_CONSOLE_BUILD_SHA"),
            "fixture_command": "--fixture-frame-export",
        }));
    }
    #[test]
    fn fixed_fixture_arguments_are_strict() {
        let n="0123456789abcdef0123456789abcdef";
        for case in ["dashboard","dashboard-week","dashboard-month","provider","analytics-daily","analytics-overview","analytics-overview-requests","analytics-overview-missing","context","live-frozen","live-dense","trace","keys-readonly","keys-list","keys-quota-window","keys-local","models","models-enabled-default","metadata","settings-status-appearance",
            "models-sparse","models-dense","metadata-sparse","metadata-dense","metadata-sync-sparse","reliability-sparse","reliability-dense","strategy-sparse","strategy-dense","analytics-tasks-sparse","analytics-tasks-dense","routes-hot","route-config","route-group-edit","analytics-week-overview","analytics-failures"] {
            for width in ["1600","900","900x560"] { for theme in ["light","graphite"] { assert!(parse(&args(case,width,theme,n)).is_some()); } }
        }
        for bad in ["keys","http://127.0.0.1:9000","../anything"] {assert!(parse(&args(bad,"900","light",n)).is_none());}
        assert!(parse(&args("context","901","light",n)).is_none());
        assert!(parse(&args("context","900","dark",n)).is_none());
        assert!(parse(&args("context","900","light","../../output")).is_none());
        let mut extra=args("context","900","light",n);extra.push("another".into()); assert!(parse(&extra).is_none());
    }
    #[test]
    fn fixture_input_guard_keeps_only_native_screenshot_receipts() {
        let screenshot=Event::Screenshot {viewport_id:ViewportId::ROOT,
            user_data:UserData::new("fixture-test".to_owned()),
            image:Arc::new(ColorImage::new([1,1],vec![Color32::WHITE]))};
        let mut raw=egui::RawInput {
            modifiers:egui::Modifiers::CTRL,
            events:vec![Event::Text("never enter".into()),Event::PointerMoved(egui::pos2(8.0,8.0)),
                screenshot],hovered_files:vec![Default::default()],dropped_files:vec![Default::default()],
            ..Default::default()
        };
        suppress_fixture_input(&mut raw);
        assert_eq!(raw.events.len(),1);
        assert!(matches!(&raw.events[0],Event::Screenshot {..}));
        assert_eq!(raw.modifiers,egui::Modifiers::NONE);
        assert!(raw.hovered_files.is_empty() && raw.dropped_files.is_empty());
    }
    #[test]
    fn output_path_accepts_only_fresh_adjacent_directory() {
        let n="0123456789abcdef0123456789abcdef";
        let s=parse(&args("context","900","light",n)).unwrap();
        let root=std::env::temp_dir().join(format!("harbor-fixture-path-{}-{}",std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        fs::create_dir(&root).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup { fn drop(&mut self) { let _=fs::remove_dir_all(&self.0); } }
        let _cleanup=Cleanup(root.clone());
        // Some managed runner TEMP locations are redirected: never relax
        // the guard to accommodate them, and don't manufacture a pass.
        let root=root.canonicalize().unwrap();
        let exe=root.join("fixture.exe");
        fs::write(&exe,b"synthetic regular file").unwrap();
        let dir=root.join(format!(".fag-console-fixture-{n}"));
        assert!(output_dir(Path::new("relative.exe"),&s).is_err());
        assert!(output_dir(&exe,&s).is_err());
        fs::create_dir(&dir).unwrap();
        assert_eq!(output_dir(&exe,&s).unwrap(),dir);
        fs::write(dir.join("frame.png"),b"existing").unwrap();
        assert!(output_dir(&exe,&s).is_err());
        assert_eq!(fs::read(dir.join("frame.png")).unwrap(),b"existing");
        fs::remove_file(&exe).unwrap();
        assert!(output_dir(&exe,&s).is_err());
    }
    #[test]
    fn fixture_fit_preserves_logical_size_within_physical_monitor_budget() {
        let nonce="0123456789abcdef0123456789abcdef";
        let wide=parse(&args("analytics-daily","1600","graphite",nonce)).unwrap();
        let narrow=parse(&args("context","900","light",nonce)).unwrap();
        for monitor in [[1280,720],[1920,1080],[2560,1440]] {
            for s in [&wide,&narrow] {
                let ppp=fit_ppp(s,monitor).unwrap();
                assert!((0.5..=1.0).contains(&ppp));
                assert!(s.width*ppp <= (monitor[0]-MONITOR_MARGIN_PIXELS) as f32);
                assert!(s.height*ppp <= (monitor[1]-MONITOR_MARGIN_PIXELS) as f32);
            }
        }
        assert_eq!(fit_ppp(&wide,[1280,720]),Some(0.60));
        assert_eq!(fit_ppp(&narrow,[1280,720]),Some(0.55));
        assert_eq!(fit_ppp(&wide,[720,480]),None);
        assert_eq!(fit_ppp(&wide,[0,720]),None);
    }
    #[test]
    fn fixture_geometry_requires_settled_scale_and_native_pixels() {
        let s=parse(&args("analytics-daily","1600","graphite","0123456789abcdef0123456789abcdef")).unwrap();
        let mut native=NativeFrame {inner_pixels:[960,600],monitor_pixels:Some([1280,720]),native_ppp:1.25};
        let plan=FitPlan::choose(&s,native).unwrap();
        let g=Geometry {width:1600.0,height:1000.0,content_width:1590.0,pixels_per_point:0.60};
        let mut observation=Observation {geometry:g,native:Some(native),egui_native_ppp:Some(1.25),visible:Some(true)};
        assert!(plan.geometry_ready(&s,observation));
        observation.geometry.pixels_per_point=1.25;
        assert!(!plan.geometry_ready(&s,observation));
        observation.geometry=g;
        native.inner_pixels=[958,550];
        observation.native=Some(native);
        assert!(!plan.geometry_ready(&s,observation));
        native.inner_pixels=[960,600];
        native.monitor_pixels=Some([1920,1080]);
        observation.native=Some(native);
        assert!(!plan.geometry_ready(&s,observation));
        native.monitor_pixels=Some([1280,720]);
        observation.native=Some(native);
        observation.geometry.width=1590.0;
        assert!(!plan.geometry_ready(&s,observation));
        observation.geometry=g;
        observation.visible=Some(false);
        assert!(!plan.geometry_ready(&s,observation));
    }
    #[test]
    fn frame_oracle_rejects_blank_or_wrong_geometry() {
        let g=Geometry {width:100.0,height:100.0,content_width:98.0,pixels_per_point:1.0};
        let mut image=ColorImage::new([100,100],vec![Color32::WHITE;10_000]);
        assert!(!valid_frame(&image,g));
        image.pixels[50*100+50]=Color32::BLACK;
        assert!(valid_frame(&image,g));
        assert!(!valid_frame(&image,Geometry{width:110.0,..g}));
    }
}
