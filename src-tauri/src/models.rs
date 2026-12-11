use crate::pricing::{AppPreferences, PricingTable};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;

/// 按平台名索引的统一映射结构
#[derive(Debug, Clone, Serialize, Default)]
pub struct PlatformMap<T> {
    pub antigravity: T,
    pub claude: T,
    pub codex: T,
    pub dsh: T,
    pub grok: T,
    pub kimi: T,
    pub minimax: T,
    pub zcode: T,
}

impl<T> PlatformMap<T> {
    pub fn get(&self, platform: &str) -> &T {
        match platform {
            "antigravity" => &self.antigravity,
            "claude" => &self.claude,
            "codex" => &self.codex,
            "dsh" => &self.dsh,
            "grok" => &self.grok,
            "kimi" => &self.kimi,
            "minimax" => &self.minimax,
            "zcode" => &self.zcode,
            _ => unreachable!("未知平台 ID：{platform}"),
        }
    }

    pub fn get_mut(&mut self, platform: &str) -> &mut T {
        match platform {
            "antigravity" => &mut self.antigravity,
            "claude" => &mut self.claude,
            "codex" => &mut self.codex,
            "dsh" => &mut self.dsh,
            "grok" => &mut self.grok,
            "kimi" => &mut self.kimi,
            "minimax" => &mut self.minimax,
            "zcode" => &mut self.zcode,
            _ => unreachable!("未知平台 ID：{platform}"),
        }
    }

    pub fn values_mut(&mut self) -> [&mut T; 8] {
        [
            &mut self.antigravity,
            &mut self.claude,
            &mut self.codex,
            &mut self.dsh,
            &mut self.grok,
            &mut self.kimi,
            &mut self.minimax,
            &mut self.zcode,
        ]
    }
}

/// 采集引擎的完整快照
#[derive(Debug, Clone, Serialize)]
pub struct DashboardSnapshot {
    /// 快照版本号，每次重新汇总或修改偏好时递增；前端据此丢弃晚到的旧快照
    pub revision: u64,
    pub generated_at: String,
    pub pricing: PricingTable,
    pub preferences: AppPreferences,
    pub live: Arc<LiveTelemetry>,
    pub summary: Arc<SummaryData>,
    pub antigravity: Arc<AntigravityDetail>,
    pub claude: Arc<ClaudeDetail>,
    pub codex: Arc<CodexDetail>,
    pub dsh: Arc<DshDetail>,
    pub grok: Arc<ThinkingAgentDetail>,
    pub kimi: Arc<ThinkingAgentDetail>,
    pub minimax: Arc<ThinkingAgentDetail>,
    pub zcode: Arc<ZcodeDetail>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DetailPlatform {
    Antigravity,
    Claude,
    Codex,
    Dsh,
    Grok,
    Kimi,
    Minimax,
    Zcode,
}

#[derive(Serialize)]
#[serde(tag = "platform", content = "data", rename_all = "lowercase")]
enum DashboardDetail {
    Antigravity(Arc<AntigravityDetail>),
    Claude(Arc<ClaudeDetail>),
    Codex(Arc<CodexDetail>),
    Dsh(Arc<DshDetail>),
    Grok(Arc<ThinkingAgentDetail>),
    Kimi(Arc<ThinkingAgentDetail>),
    Minimax(Arc<ThinkingAgentDetail>),
    Zcode(Arc<ZcodeDetail>),
}

#[derive(Serialize)]
pub struct DashboardOverview {
    revision: u64,
    generated_at: String,
    pricing: PricingTable,
    preferences: AppPreferences,
    live: Arc<LiveTelemetry>,
    summary: Arc<SummaryData>,
}

#[derive(Serialize)]
pub struct DashboardViewSnapshot {
    overview: DashboardOverview,
    detail: Option<DashboardDetail>,
}

impl DashboardViewSnapshot {
    pub fn new(snap: DashboardSnapshot, platform: Option<DetailPlatform>) -> Self {
        let detail = platform.map(|platform| match platform {
            DetailPlatform::Antigravity => {
                DashboardDetail::Antigravity(Arc::clone(&snap.antigravity))
            }
            DetailPlatform::Claude => DashboardDetail::Claude(Arc::clone(&snap.claude)),
            DetailPlatform::Codex => DashboardDetail::Codex(Arc::clone(&snap.codex)),
            DetailPlatform::Dsh => DashboardDetail::Dsh(Arc::clone(&snap.dsh)),
            DetailPlatform::Grok => DashboardDetail::Grok(Arc::clone(&snap.grok)),
            DetailPlatform::Kimi => DashboardDetail::Kimi(Arc::clone(&snap.kimi)),
            DetailPlatform::Minimax => DashboardDetail::Minimax(Arc::clone(&snap.minimax)),
            DetailPlatform::Zcode => DashboardDetail::Zcode(Arc::clone(&snap.zcode)),
        });
        Self {
            overview: DashboardOverview {
                revision: snap.revision,
                generated_at: snap.generated_at,
                pricing: snap.pricing,
                preferences: snap.preferences,
                live: snap.live,
                summary: snap.summary,
            },
            detail,
        }
    }
}

/// 菜单栏面板仅展示已汇总的今日用量与偏好。
#[derive(Debug, Clone, Serialize)]
pub struct TraySnapshot {
    pub revision: u64,
    pub generated_at: String,
    pub preferences: AppPreferences,
    pub today_by_platform: PlatformMap<f64>,
    pub today_tokens_by_platform: PlatformMap<u64>,
    pub today_requests_by_platform: PlatformMap<u64>,
}

impl From<&DashboardSnapshot> for TraySnapshot {
    fn from(snap: &DashboardSnapshot) -> Self {
        Self {
            revision: snap.revision,
            generated_at: snap.generated_at.clone(),
            preferences: snap.preferences.clone(),
            today_by_platform: snap.live.today_by_platform.clone(),
            today_tokens_by_platform: snap.live.today_tokens_by_platform.clone(),
            today_requests_by_platform: snap.live.today_requests_by_platform.clone(),
        }
    }
}

/// 实时态势与脉冲流
#[derive(Debug, Clone, Serialize)]
pub struct LiveTelemetry {
    pub today_date: String,
    pub today_by_platform: PlatformMap<f64>,
    pub today_tokens_by_platform: PlatformMap<u64>,
    pub today_requests_by_platform: PlatformMap<u64>,
    /// 最近 24 小时按 30 分钟分箱（固定 48 槽）
    pub rolling_24h: Vec<RollingSlot>,
    /// 最近 60 条请求事件，按时间倒序
    pub recent_events: Vec<LiveEventItem>,
    /// 今日各平台最新活跃会话
    pub active_sessions: Vec<LiveSessionItem>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RollingSlot {
    pub label: String,
    pub full_label: String,
    pub cost: PlatformMap<f64>,
    pub n: PlatformMap<u64>,
    pub tok: PlatformMap<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LiveEventItem {
    pub ts_ms: i64,
    pub time_label: String,
    pub platform: String,
    /// 本条包含的计费请求数（Grok Build 按轮次合并时大于 1）
    pub requests: u64,
    pub model: String,
    pub effort: String,
    pub project: String,
    pub session_title: String,
    pub input: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub output: u64,
    pub cost: f64,
    /// 端到端耗时（毫秒，不含工具执行；多次请求时为合计）
    pub e2e_ms: Option<u64>,
    /// 单次调用端到端输出速度（tok/s）
    pub tps: Option<f64>,
    /// 单次调用纯解码速度（tok/s，Antigravity、DSH、Kimi Code 与 MiniMax Code）
    pub decode_tps: Option<f64>,
    /// 单次调用首字延迟（毫秒，Antigravity、DSH、Kimi Code 与 MiniMax Code）
    pub ttft_ms: Option<u64>,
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

/// 各平台统一总览数据
#[derive(Debug, Clone, Serialize)]
pub struct SummaryData {
    pub d90_start: String,
    pub d30_start: String,
    pub week_start: String,
    pub today_date: String,
    pub unpriced: PlatformMap<BTreeMap<String, u64>>,
    pub sessions: BTreeMap<String, RangeCountMap>,
    pub daily: Vec<SummaryDailyRow>,
    pub models: BTreeMap<String, Vec<SummaryModelRow>>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct RangeCountMap {
    pub today: usize,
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

impl PlatformDayBucket {
    pub fn total_tokens(&self) -> u64 {
        self.r#in + self.cr + self.cw + self.out
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct SummaryDailyRow {
    pub d: String,
    pub antigravity: PlatformDayBucket,
    pub claude: PlatformDayBucket,
    pub codex: PlatformDayBucket,
    pub dsh: PlatformDayBucket,
    pub grok: PlatformDayBucket,
    pub kimi: PlatformDayBucket,
    pub minimax: PlatformDayBucket,
    pub zcode: PlatformDayBucket,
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
    /// 有效速度样本的累计输出 Token 与端到端耗时（毫秒）
    pub tps_out: u64,
    pub tps_ms: u64,
    /// 有效纯解码样本的累计输出 Token 与解码耗时（毫秒，AG/DSH/Kimi/MiniMax）
    pub dec_out: u64,
    pub dec_ms: u64,
    /// 有效首字延迟累计毫秒与样本数（AG/DSH/Kimi/MiniMax）
    pub ttft_ms: u64,
    pub ttft_n: u64,
}

/// Antigravity 用量明细行：[dayIdx, hour, projIdx, modelIdx, thinkIdx, n, in, cr, out, cost, ci, ccr, co, cacheSaved, tpsOut, tpsMs, decOut, decMs, ttftMs, ttftN]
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
    pub u64,
    pub u64,
    pub u64,
    pub u64,
    pub u64,
    pub u64,
);

impl AgUsageRow {
    pub fn reqs(&self) -> u64 {
        self.5
    }
    pub fn total_tokens(&self) -> u64 {
        self.6 + self.7 + self.8
    }
    pub fn tps_sample(&self) -> (u64, u64) {
        (self.14, self.15)
    }
}

/// Antigravity 深度专项数据
#[derive(Debug, Clone, Serialize)]
pub struct AntigravityDetail {
    pub first_day: String,
    pub day_count: i64,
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
    pub id: String,
    pub proj_idx: usize,
    pub day_idx: i64,
    pub hour: u32,
    pub minute: u32,
    pub prompts: u64,
    pub active_min: f64,
    pub calls: u64,
    pub tools: u64,
    pub r#in: u64,
    pub cr: u64,
    pub out: u64,
    pub cost: f64,
    pub top_model_idx: i64,
    pub top_think_idx: usize,
    pub title: String,
}

/// Codex 用量明细行：[dayIdx, hour, projIdx, modelIdx, effIdx, n, in, cr, cw, out, reason, cost, ci, ccr, ccw, co, cacheSaved, tpsOut, tpsMs]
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
    pub f64,
    pub u64,
    pub u64,
);

impl CodexUsageRow {
    pub fn reqs(&self) -> u64 {
        self.5
    }
    pub fn total_tokens(&self) -> u64 {
        self.6 + self.7 + self.8 + self.9
    }
    pub fn tps_sample(&self) -> (u64, u64) {
        (self.17, self.18)
    }
}

/// Codex 深度专项数据
#[derive(Debug, Clone, Serialize)]
pub struct CodexDetail {
    pub first_day: String,
    pub day_count: i64,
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
    pub id: String,
    pub proj_idx: usize,
    pub day_idx: i64,
    pub hour: u32,
    pub minute: u32,
    pub entry_idx: usize,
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
    pub title: String,
}

/// Claude 用量明细行：[dayIdx, hour, projIdx, modelIdx, n, in, cw5m, cw1h, cr, out, cost, ci, ccr, ccw, co, cacheSaved, tpsOut, tpsMs]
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
    pub u64,
    pub u64,
);

impl ClaudeUsageRow {
    pub fn reqs(&self) -> u64 {
        self.4
    }
    pub fn total_tokens(&self) -> u64 {
        self.5 + self.6 + self.7 + self.8 + self.9
    }
    pub fn tps_sample(&self) -> (u64, u64) {
        (self.16, self.17)
    }
}

/// Claude Code 深度专项数据
#[derive(Debug, Clone, Serialize)]
pub struct ClaudeDetail {
    pub first_day: String,
    pub day_count: i64,
    pub projects: Vec<String>,
    pub models: Vec<String>,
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
    pub id: String,
    pub proj_idx: usize,
    pub day_idx: i64,
    pub hour: u32,
    pub minute: u32,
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

/// Zcode 用量明细行：[dayIdx, hour, projIdx, modelIdx, modeIdx, n, in, cr, cw, out, reason, cost, ci, ccr, ccw, co, cacheSaved, tpsOut, tpsMs]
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
    pub u64,
    pub u64,
);

impl ZcodeUsageRow {
    pub fn reqs(&self) -> u64 {
        self.5
    }
    pub fn total_tokens(&self) -> u64 {
        self.6 + self.7 + self.8 + self.9
    }
    pub fn tps_sample(&self) -> (u64, u64) {
        (self.17, self.18)
    }
}

/// Zcode 深度专项数据
#[derive(Debug, Clone, Serialize)]
pub struct ZcodeDetail {
    pub first_day: String,
    pub day_count: i64,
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
    pub id: String,
    pub proj_idx: usize,
    pub day_idx: i64,
    pub hour: u32,
    pub minute: u32,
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
    pub title: String,
}

/// DeepSeek Harness 用量明细行：[dayIdx, hour, projIdx, modelIdx, provIdx, n, in, cr, cw, out, cost, ci, ccr, ccw, co, cacheSaved, tpsOut, tpsMs, decOut, decMs, ttftMs, ttftN]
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
    pub u64,
    pub u64,
    pub u64,
    pub u64,
    pub u64,
    pub u64,
);

impl DshUsageRow {
    pub fn reqs(&self) -> u64 {
        self.5
    }
    pub fn total_tokens(&self) -> u64 {
        self.6 + self.7 + self.8 + self.9
    }
    pub fn tps_sample(&self) -> (u64, u64) {
        (self.16, self.17)
    }
}

/// DeepSeek Harness 深度专项数据
#[derive(Debug, Clone, Serialize)]
pub struct DshDetail {
    pub first_day: String,
    pub day_count: i64,
    pub projects: Vec<String>,
    pub models: Vec<String>,
    pub providers: Vec<String>,
    pub tools: Vec<(String, String)>,
    pub usage: Vec<DshUsageRow>,
    pub prompts: Vec<(i64, u32, usize, u64)>,
    pub active: Vec<(i64, u32, usize, f64)>,
    pub tool_calls: Vec<(i64, usize, usize, u64)>,
    /// 按日运行事件：[dayIdx, 重试, 上下文压缩, 回合中止, 报错]
    pub events: Vec<(i64, u64, u64, u64, u64)>,
    pub session_days: Vec<(i64, usize)>,
    pub sessions: Vec<DshSessionRow>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DshSessionRow {
    pub id: String,
    pub proj_idx: usize,
    pub day_idx: i64,
    pub hour: u32,
    pub minute: u32,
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

/// Grok Build、Kimi Code 与 MiniMax Code 共用的用量明细行：[dayIdx, hour, projIdx, modelIdx, thinkIdx, n, in, cr, cw, out, cost, ci, ccr, ccw, co, cacheSaved, tpsOut, tpsMs, decOut, decMs, ttftMs, ttftN]
#[derive(Debug, Clone, Serialize)]
pub struct ThinkingUsageRow(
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
    pub u64,
    pub u64,
    pub u64,
    pub u64,
    pub u64,
    pub u64,
);

impl ThinkingUsageRow {
    pub fn reqs(&self) -> u64 {
        self.5
    }
    pub fn total_tokens(&self) -> u64 {
        self.6 + self.7 + self.8 + self.9
    }
    pub fn tps_sample(&self) -> (u64, u64) {
        (self.16, self.17)
    }
}

/// Grok Build、Kimi Code 与 MiniMax Code 共用的深度专项数据
#[derive(Debug, Clone, Serialize)]
pub struct ThinkingAgentDetail {
    pub first_day: String,
    pub day_count: i64,
    pub projects: Vec<String>,
    pub models: Vec<String>,
    pub thinkings: Vec<String>,
    pub tools: Vec<(String, String)>,
    pub usage: Vec<ThinkingUsageRow>,
    pub prompts: Vec<(i64, u32, usize, u64)>,
    pub active: Vec<(i64, u32, usize, f64)>,
    pub tool_calls: Vec<(i64, usize, usize, u64)>,
    /// 按日运行事件：[dayIdx, 上下文压缩, 回合中止, 报错]
    pub events: Vec<(i64, u64, u64, u64)>,
    pub session_days: Vec<(i64, usize)>,
    pub sessions: Vec<ThinkingSessionRow>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ThinkingSessionRow {
    pub id: String,
    pub proj_idx: usize,
    pub day_idx: i64,
    pub hour: u32,
    pub minute: u32,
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
    pub top_think_idx: usize,
    pub title: String,
}
