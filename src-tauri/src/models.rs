use crate::pricing::{AppPreferences, PricingTable};
use serde::Serialize;
use std::collections::BTreeMap;

/// 应用全量快照：五端统一通信载体
#[derive(Debug, Clone, Serialize)]
pub struct DashboardSnapshot {
    pub generated_at: String,
    pub generated_ts_ms: i64,
    pub scan_duration_ms: u64,
    pub utc_offset: String,
    pub changed_platforms: Vec<String>,
    pub pricing: PricingTable,
    pub preferences: AppPreferences,
    pub live: LiveTelemetry,
    pub summary: SummaryData,
    pub antigravity: AntigravityDetail,
    pub codex: CodexDetail,
    pub claude: ClaudeDetail,
    pub zcode: ZcodeDetail,
    pub dsh: DshDetail,
}

/// 实时态势与脉冲流
#[derive(Debug, Clone, Serialize)]
pub struct LiveTelemetry {
    pub today_date: String,
    pub today_cost: f64,
    pub today_requests: u64,
    pub today_tokens: u64,
    pub today_by_platform: PlatformCostMap,
    pub today_tokens_by_platform: PlatformTokenMap,
    pub today_requests_by_platform: PlatformTokenMap,
    pub cur_week_cost: f64,
    pub cur_week_tokens: u64,
    pub cur_week_by_platform: PlatformCostMap,
    pub cur_week_tokens_by_platform: PlatformTokenMap,
    pub last_event_ts_ms: Option<i64>,
    pub last_event_platform: Option<String>,
    /// 最近 24 小时按 30 分钟分箱（固定 48 槽）
    pub rolling_24h: Vec<RollingSlot>,
    /// 最近 60 条调用事件，按时间倒序
    pub recent_events: Vec<LiveEventItem>,
    /// 今日各平台最新活跃会话
    pub active_sessions: Vec<LiveSessionItem>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct PlatformCostMap {
    pub antigravity: f64,
    pub codex: f64,
    pub claude: f64,
    pub zcode: f64,
    pub dsh: f64,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct PlatformTokenMap {
    pub antigravity: u64,
    pub codex: u64,
    pub claude: u64,
    pub zcode: u64,
    pub dsh: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct RollingSlot {
    pub label: String,
    pub full_label: String,
    pub ag_cost: f64,
    pub cx_cost: f64,
    pub cl_cost: f64,
    pub zc_cost: f64,
    pub dsh_cost: f64,
    pub ag_n: u64,
    pub cx_n: u64,
    pub cl_n: u64,
    pub zc_n: u64,
    pub dsh_n: u64,
    pub ag_tok: u64,
    pub cx_tok: u64,
    pub cl_tok: u64,
    pub zc_tok: u64,
    pub dsh_tok: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct LiveEventItem {
    pub ts_ms: i64,
    pub time_label: String,
    pub platform: String,
    pub model: String,
    pub effort: String,
    pub project: String,
    pub session_title: String,
    pub input: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub output: u64,
    pub cost: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct LiveSessionItem {
    pub platform: String,
    pub session_id: String,
    pub project: String,
    pub title: String,
    pub model: String,
    pub last_ts_ms: i64,
    pub calls: u64,
    pub cost: f64,
    pub tokens: u64,
}

/// 五家统一总览数据
#[derive(Debug, Clone, Serialize)]
pub struct SummaryData {
    pub days: usize,
    pub range_start: String,
    pub range_end: String,
    pub d90_start: String,
    pub d30_start: String,
    pub week_start: String,
    pub cur_week_start: String,
    pub today_date: String,
    pub meta: SummaryMeta,
    pub sessions: BTreeMap<String, RangeCountMap>,
    pub daily: Vec<SummaryDailyRow>,
    pub models: BTreeMap<String, Vec<SummaryModelRow>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SummaryMeta {
    pub ag_skipped_zero: u64,
    pub ag_unpriced: BTreeMap<String, u64>,
    pub cx_auto_review: u64,
    pub cx_zst_files: u64,
    pub cx_unpriced: BTreeMap<String, u64>,
    pub cl_unpriced: BTreeMap<String, u64>,
    pub zc_unpriced: BTreeMap<String, u64>,
    pub dsh_unpriced: BTreeMap<String, u64>,
    pub dsh_zst_files: u64,
    pub ag_cur_week_cost: f64,
    pub cx_cur_week_cost: f64,
    pub cl_full_weeks_avg: f64,
    pub cx_full_weeks_avg: f64,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct RangeCountMap {
    pub today: usize,
    pub cur_week: usize,
    pub week: usize,
    pub d30: usize,
    pub d90: usize,
    pub all: usize,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct PlatformDayBucket {
    pub n: u64,
    pub r#in: u64,
    pub cr: u64,
    pub cw: u64,
    pub out: u64,
    pub cost: f64,
    pub ci: f64,
    pub ccr: f64,
    pub ccw: f64,
    pub co: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct SummaryDailyRow {
    pub d: String,
    pub antigravity: PlatformDayBucket,
    pub codex: PlatformDayBucket,
    pub claude: PlatformDayBucket,
    pub zcode: PlatformDayBucket,
    pub dsh: PlatformDayBucket,
}

#[derive(Debug, Clone, Serialize)]
pub struct SummaryModelRow {
    pub platform: String,
    pub model: String,
    pub sessions: usize,
    pub n: u64,
    pub r#in: u64,
    pub cr: u64,
    pub cw: u64,
    pub out: u64,
    pub cost: f64,
    pub ci: f64,
    pub ccr: f64,
    pub ccw: f64,
    pub co: f64,
}

/// Antigravity 用量明细行：[dayIdx, hour, projIdx, modelIdx, thinkIdx, n, in, cr, out, cost, ci, ccr, co, cacheSaved]
#[derive(Debug, Clone, Serialize)]
pub struct AgUsageRow(
    pub i64,
    pub u32,
    pub usize,
    pub usize,
    pub usize,
    pub u64,
    pub u64,
    pub u64,
    pub u64,
    pub f64,
    pub f64,
    pub f64,
    pub f64,
    pub f64,
);

/// Antigravity 深度专项数据
#[derive(Debug, Clone, Serialize)]
pub struct AntigravityDetail {
    pub first_day: String,
    pub today: String,
    pub day_count: i64,
    pub idle_gap_minutes: u64,
    pub db_files: usize,
    pub skipped_zero: u64,
    pub unpriced: BTreeMap<String, u64>,
    pub projects: Vec<String>,
    pub models: Vec<String>,
    pub thinkings: Vec<String>,
    pub tools: Vec<(String, String)>,
    pub usage: Vec<AgUsageRow>,
    pub prompts: Vec<(i64, u32, usize, u64)>,
    pub active: Vec<(i64, u32, usize, f64)>,
    pub tool_calls: Vec<(i64, usize, usize, u64)>,
    pub events: Vec<(i64, u64, u64)>,
    pub session_days: Vec<(i64, usize)>,
    pub sessions: Vec<AgSessionRow>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgSessionRow {
    pub proj_idx: usize,
    pub day_idx: i64,
    pub hour: u32,
    pub minute: u32,
    pub prompts: u64,
    pub active_min: f64,
    pub calls: u64,
    pub tools: u64,
    pub errors: u64,
    pub r#in: u64,
    pub cr: u64,
    pub out: u64,
    pub cost: f64,
    pub top_model_idx: i64,
    pub top_think_idx: usize,
    pub title: String,
}

/// Codex 用量明细行：[dayIdx, hour, projIdx, modelIdx, effIdx, n, in, cr, cw, out, reason, cost, ci, ccr, ccw, co, longCnt, cacheSaved]
#[derive(Debug, Clone, Serialize)]
pub struct CodexUsageRow(
    pub i64,
    pub u32,
    pub usize,
    pub usize,
    pub usize,
    pub u64,
    pub u64,
    pub u64,
    pub u64,
    pub u64,
    pub u64,
    pub f64,
    pub f64,
    pub f64,
    pub f64,
    pub f64,
    pub u64,
    pub f64,
);

/// Codex 深度专项数据
#[derive(Debug, Clone, Serialize)]
pub struct CodexDetail {
    pub first_day: String,
    pub today: String,
    pub day_count: i64,
    pub idle_gap_minutes: u64,
    pub files_scanned: usize,
    pub zst_files: usize,
    pub unpriced: BTreeMap<String, u64>,
    pub projects: Vec<String>,
    pub models: Vec<String>,
    pub efforts: Vec<String>,
    pub tools: Vec<(String, String)>,
    pub entries: Vec<String>,
    pub usage: Vec<CodexUsageRow>,
    pub prompts: Vec<(i64, u32, usize, usize, u64)>,
    pub active: Vec<(i64, u32, usize, f64)>,
    pub tool_calls: Vec<(i64, usize, usize, u64)>,
    pub events: Vec<(i64, u64, u64, u64, u64)>,
    pub session_days: Vec<(i64, usize)>,
    pub sessions: Vec<CodexSessionRow>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CodexSessionRow {
    pub proj_idx: usize,
    pub day_idx: i64,
    pub hour: u32,
    pub entry_idx: usize,
    pub prompts: u64,
    pub active_min: f64,
    pub reqs: u64,
    pub tools: u64,
    pub r#in: u64,
    pub cr: u64,
    pub cw: u64,
    pub out: u64,
    pub reason: u64,
    pub cost: f64,
    pub long_ctx: u64,
    pub top_model_idx: i64,
    pub title: String,
}

/// Claude 用量明细行：[dayIdx, hour, projIdx, modelIdx, n, in, cw5m, cw1h, cr, out, cost, ci, ccr, ccw, co, cacheSaved]
#[derive(Debug, Clone, Serialize)]
pub struct ClaudeUsageRow(
    pub i64,
    pub u32,
    pub usize,
    pub usize,
    pub u64,
    pub u64,
    pub u64,
    pub u64,
    pub u64,
    pub u64,
    pub f64,
    pub f64,
    pub f64,
    pub f64,
    pub f64,
    pub f64,
);

/// Claude Code 深度专项数据
#[derive(Debug, Clone, Serialize)]
pub struct ClaudeDetail {
    pub first_day: String,
    pub today: String,
    pub day_count: i64,
    pub idle_gap_minutes: u64,
    pub unpriced: BTreeMap<String, u64>,
    pub projects: Vec<String>,
    pub models: Vec<String>,
    pub model_ids: Vec<String>,
    pub tools: Vec<(String, String)>,
    pub entries: Vec<String>,
    pub efforts: Vec<String>,
    pub prompts: Vec<(i64, u32, usize, usize, u64)>,
    pub active: Vec<(i64, u32, usize, f64)>,
    pub usage: Vec<ClaudeUsageRow>,
    pub lines: Vec<(i64, u32, usize, u64, u64)>,
    pub tool_calls: Vec<(i64, usize, usize, u64)>,
    pub effort_calls: Vec<(i64, usize, usize, u64)>,
    pub session_days: Vec<(i64, usize)>,
    pub events: Vec<(i64, u64, u64, u64, u64, u64)>,
    pub sessions: Vec<ClaudeSessionRow>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ClaudeSessionRow {
    pub proj_idx: usize,
    pub day_idx: i64,
    pub hour: u32,
    pub prompts: u64,
    pub active_min: f64,
    pub reqs: u64,
    pub r#in: u64,
    pub cw_5m: u64,
    pub cw_1h: u64,
    pub cr: u64,
    pub out: u64,
    pub cost: f64,
    pub title: String,
}

/// Zcode 用量明细行：[dayIdx, hour, projIdx, modelIdx, modeIdx, n, in, cr, cw, out, reason, cost, ci, ccr, ccw, co, cacheSaved]
#[derive(Debug, Clone, Serialize)]
pub struct ZcodeUsageRow(
    pub i64,
    pub u32,
    pub usize,
    pub usize,
    pub usize,
    pub u64,
    pub u64,
    pub u64,
    pub u64,
    pub u64,
    pub u64,
    pub f64,
    pub f64,
    pub f64,
    pub f64,
    pub f64,
    pub f64,
);

/// Zcode 深度专项数据
#[derive(Debug, Clone, Serialize)]
pub struct ZcodeDetail {
    pub first_day: String,
    pub today: String,
    pub day_count: i64,
    pub idle_gap_minutes: u64,
    pub unpriced: BTreeMap<String, u64>,
    pub projects: Vec<String>,
    pub models: Vec<String>,
    pub modes: Vec<String>,
    pub tools: Vec<(String, String)>,
    pub usage: Vec<ZcodeUsageRow>,
    pub prompts: Vec<(i64, u32, usize, u64)>,
    pub active: Vec<(i64, u32, usize, f64)>,
    pub tool_calls: Vec<(i64, usize, usize, u64)>,
    pub session_days: Vec<(i64, usize)>,
    pub sessions: Vec<ZcodeSessionRow>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ZcodeSessionRow {
    pub proj_idx: usize,
    pub day_idx: i64,
    pub hour: u32,
    pub prompts: u64,
    pub active_min: f64,
    pub reqs: u64,
    pub tools: u64,
    pub r#in: u64,
    pub cr: u64,
    pub cw: u64,
    pub out: u64,
    pub reason: u64,
    pub cost: f64,
    pub top_model_idx: i64,
    pub title: String,
}

/// DeepSeek Harness 用量明细行：[dayIdx, hour, projIdx, modelIdx, provIdx, n, in, cr, cw, out, cost, ci, ccr, ccw, co, cacheSaved]
#[derive(Debug, Clone, Serialize)]
pub struct DshUsageRow(
    pub i64,
    pub u32,
    pub usize,
    pub usize,
    pub usize,
    pub u64,
    pub u64,
    pub u64,
    pub u64,
    pub u64,
    pub f64,
    pub f64,
    pub f64,
    pub f64,
    pub f64,
    pub f64,
);

/// DeepSeek Harness 深度专项数据
#[derive(Debug, Clone, Serialize)]
pub struct DshDetail {
    pub first_day: String,
    pub today: String,
    pub day_count: i64,
    pub idle_gap_minutes: u64,
    pub files_scanned: usize,
    pub unpriced: BTreeMap<String, u64>,
    pub projects: Vec<String>,
    pub models: Vec<String>,
    pub providers: Vec<String>,
    pub tools: Vec<(String, String)>,
    pub usage: Vec<DshUsageRow>,
    pub prompts: Vec<(i64, u32, usize, u64)>,
    pub active: Vec<(i64, u32, usize, f64)>,
    pub tool_calls: Vec<(i64, usize, usize, u64)>,
    /// [dayIdx, retries, compactions, aborts, errors]
    pub events: Vec<(i64, u64, u64, u64, u64)>,
    pub session_days: Vec<(i64, usize)>,
    pub sessions: Vec<DshSessionRow>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DshSessionRow {
    pub proj_idx: usize,
    pub day_idx: i64,
    pub hour: u32,
    pub prompts: u64,
    pub active_min: f64,
    pub reqs: u64,
    pub tools: u64,
    pub r#in: u64,
    pub cr: u64,
    pub cw: u64,
    pub out: u64,
    pub cost: f64,
    pub top_model_idx: i64,
    pub top_prov_idx: i64,
    pub title: String,
}
