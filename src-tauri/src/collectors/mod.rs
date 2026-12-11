pub mod antigravity;
pub mod claude;
pub mod codex;
pub mod common;
pub mod dsh;
#[cfg(test)]
mod engine_tests;
mod file_cache;
pub mod grok;
pub mod kimi;
mod log_json;
pub mod minimax;
pub mod thinking_agent;
pub mod zcode;

use crate::models::{
    DashboardSnapshot, LiveEventItem, LiveSessionItem, LiveTelemetry, PlatformDayBucket,
    PlatformMap, RangeCountMap, RollingSlot, SummaryDailyRow, SummaryData, SummaryModelRow,
};
use crate::pricing::{AppPreferences, PricingTable};
use chrono::{Duration, FixedOffset, Local, NaiveDate, TimeZone};
use common::{
    calc_live_tps, home_dir, release_unused_memory, round4, valid_agg_duration_ms, valid_ttft_ms,
    MAX_DURATION_MS, MIN_DURATION_MS,
};
use file_cache::FileCache;
use rustc_hash::{FxHashMap, FxHashSet};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap, HashMap};
use std::path::PathBuf;
use std::sync::Arc;

pub struct PlatformInfo {
    pub id: &'static str,
    /// 显示名，与前端 `PLATFORM_META` 的 `navName` 一致
    pub name: &'static str,
}

/// 平台唯一清单，顺序即界面排列顺序（按平台名字母序）
pub const PLATFORMS: [PlatformInfo; 8] = [
    PlatformInfo {
        id: "antigravity",
        name: "Antigravity",
    },
    PlatformInfo {
        id: "claude",
        name: "Claude Code",
    },
    PlatformInfo {
        id: "codex",
        name: "Codex",
    },
    PlatformInfo {
        id: "dsh",
        name: "DeepSeek",
    },
    PlatformInfo {
        id: "grok",
        name: "Grok Build",
    },
    PlatformInfo {
        id: "kimi",
        name: "Kimi Code",
    },
    PlatformInfo {
        id: "minimax",
        name: "MiniMax Code",
    },
    PlatformInfo {
        id: "zcode",
        name: "Zcode",
    },
];
const RANGE_KEYS: [&str; 5] = ["today", "week", "d30", "d90", "all"];
const ROLLING_SLOT_SECS: i64 = 1800;
const RECENT_EVENT_LIMIT: usize = 60;

pub(crate) fn rolling_slot_start(timestamp: i64) -> i64 {
    timestamp - timestamp.rem_euclid(ROLLING_SLOT_SECS)
}

/// 显式刷新触发范围，替代字符串魔法值
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RefreshScope {
    All,
    PricingChanged,
    DayRollover,
    /// 跨入新的半小时时间槽：不扫描文件，只按当前时间重新汇总实时遥测
    SlotRollover,
    Platforms(Vec<String>),
}

/// 各平台采集器统一产出的标准化用量事件：通常对应一次模型请求，
/// Grok Build 只按轮次记录用量，一个事件可包含多次请求（`requests`）
#[derive(Debug, Clone)]
pub struct UnifiedEvent {
    pub platform: &'static str,
    pub requests: u64,
    pub session: Arc<str>,
    pub project: Arc<str>,
    pub session_title: Arc<str>,
    pub ts_ms: i64,
    /// 请求所在的本地自然日
    pub date: NaiveDate,
    pub model: Arc<str>,
    pub effort: Arc<str>,
    pub input: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub output: u64,
    pub cost: f64,
    pub ci: f64,
    pub ccr: f64,
    pub ccw: f64,
    pub co: f64,
    pub e2e_ms: Option<u64>,
    pub decode_ms: Option<u64>,
    pub ttft_ms: Option<u64>,
}

/// 最近 48 小时滚窗样本，供半小时 `SlotRollover` 在不重扫文件的前提下重算 24h 分箱
#[derive(Debug, Clone, Copy)]
pub struct RollingSample {
    pub ts_ms: i64,
    pub requests: u64,
    pub tokens: u64,
    pub cost: f64,
}

/// 单平台流式汇总结果：避免在内存中长期保留全量历史 `Vec<UnifiedEvent>`
pub struct PlatformSummary {
    pub platform: &'static str,
    pub daily: BTreeMap<NaiveDate, PlatformDayBucket>,
    pub models: [Vec<SummaryModelRow>; 5],
    pub sessions: RangeCountMap,
    pub today_cost: f64,
    pub today_tokens: u64,
    pub today_requests: u64,
    pub active_sessions: Vec<LiveSessionItem>,
    /// 本平台最新的最多 60 条事件，附带平台内采集序号以保持并列时间戳的稳定顺序
    pub recent_events: Vec<(usize, UnifiedEvent)>,
    pub rolling_events: Vec<RollingSample>,
}

/// 在各平台聚合阶段流式消费 `UnifiedEvent`，直接折叠为紧凑的 `PlatformSummary`
pub struct PlatformSummaryBuilder {
    platform: &'static str,
    today: NaiveDate,
    week_start: NaiveDate,
    d30_start: NaiveDate,
    d90_start: NaiveDate,
    rolling_cutoff: NaiveDate,
    seq: usize,
    daily: BTreeMap<NaiveDate, PlatformDayBucket>,
    model_buckets: [FxHashMap<Arc<str>, ModelAcc>; 5],
    sess_sets: [FxHashSet<Arc<str>>; 5],
    today_cost: f64,
    today_tokens: u64,
    today_requests: u64,
    today_sessions: FxHashMap<Arc<str>, LiveSessionItem>,
    recent_slots: Vec<UnifiedEvent>,
    latest: BinaryHeap<Reverse<(i64, Reverse<usize>, usize)>>,
    rolling_events: Vec<RollingSample>,
}

impl PlatformSummaryBuilder {
    pub fn new(platform: &'static str, today: NaiveDate) -> Self {
        Self {
            platform,
            today,
            week_start: today - Duration::days(6),
            d30_start: today - Duration::days(29),
            d90_start: today - Duration::days(89),
            rolling_cutoff: today - Duration::days(2),
            seq: 0,
            daily: BTreeMap::new(),
            model_buckets: std::array::from_fn(|_| FxHashMap::default()),
            sess_sets: std::array::from_fn(|_| FxHashSet::default()),
            today_cost: 0.0,
            today_tokens: 0,
            today_requests: 0,
            today_sessions: FxHashMap::default(),
            recent_slots: Vec::with_capacity(RECENT_EVENT_LIMIT),
            latest: BinaryHeap::with_capacity(RECENT_EVENT_LIMIT),
            rolling_events: Vec::new(),
        }
    }

    pub fn push(&mut self, e: UnifiedEvent) {
        let seq = self.seq;
        self.seq += 1;

        let b = self.daily.entry(e.date).or_default();
        b.n += e.requests;
        b.r#in += e.input;
        b.cr += e.cache_read;
        b.cw += e.cache_write;
        b.out += e.output;
        b.cost += e.cost;
        b.ci += e.ci;
        b.ccr += e.ccr;
        b.ccw += e.ccw;
        b.co += e.co;

        let in_ranges = [
            e.date == self.today,
            e.date >= self.week_start,
            e.date >= self.d30_start,
            e.date >= self.d90_start,
            true,
        ];
        for (r_idx, &matched) in in_ranges.iter().enumerate() {
            if !matched {
                continue;
            }
            if !self.sess_sets[r_idx].contains(&e.session) {
                self.sess_sets[r_idx].insert(Arc::clone(&e.session));
            }
            accumulate_model(&mut self.model_buckets[r_idx], &e);
        }

        let tok = e.input + e.cache_read + e.cache_write + e.output;
        if e.date == self.today {
            self.today_cost += e.cost;
            self.today_tokens += tok;
            self.today_requests += e.requests;

            let entry = if let Some(existing) = self.today_sessions.get_mut(&e.session) {
                existing
            } else {
                self.today_sessions
                    .entry(Arc::clone(&e.session))
                    .or_insert_with(|| LiveSessionItem {
                        platform: e.platform.into(),
                        session_id: e.session.to_string(),
                        project: e.project.to_string(),
                        title: e.session_title.to_string(),
                        model: e.model.to_string(),
                        last_ts_ms: e.ts_ms,
                        calls: 0,
                        cost: 0.0,
                        tokens: 0,
                    })
            };
            entry.calls += e.requests;
            entry.cost += e.cost;
            entry.tokens += tok;
            if e.ts_ms >= entry.last_ts_ms {
                entry.last_ts_ms = e.ts_ms;
                entry.model = e.model.to_string();
            }
        }

        if e.date >= self.rolling_cutoff {
            self.rolling_events.push(RollingSample {
                ts_ms: e.ts_ms,
                requests: e.requests,
                tokens: tok,
                cost: e.cost,
            });
        }

        if self.recent_slots.len() < RECENT_EVENT_LIMIT {
            let slot = self.recent_slots.len();
            let key = Reverse((e.ts_ms, Reverse(seq), slot));
            self.recent_slots.push(e);
            self.latest.push(key);
        } else if let Some(mut oldest) = self.latest.peek_mut() {
            if (e.ts_ms, Reverse(seq)) > ((oldest.0).0, (oldest.0).1) {
                let slot = (oldest.0).2;
                let ts_ms = e.ts_ms;
                self.recent_slots[slot] = e;
                *oldest = Reverse((ts_ms, Reverse(seq), slot));
            }
        }
    }

    pub fn finish(mut self) -> PlatformSummary {
        let models = self
            .model_buckets
            .map(|map| finalize_platform_model_rows(self.platform, map));
        let sessions = RangeCountMap {
            today: self.sess_sets[0].len(),
            week: self.sess_sets[1].len(),
            d30: self.sess_sets[2].len(),
            d90: self.sess_sets[3].len(),
            all: self.sess_sets[4].len(),
        };
        let active_sessions: Vec<LiveSessionItem> = self
            .today_sessions
            .into_values()
            .map(|mut s| {
                s.cost = round4(s.cost);
                s
            })
            .collect();

        let mut slots: Vec<Option<UnifiedEvent>> =
            self.recent_slots.into_iter().map(Some).collect();
        let recent_events: Vec<(usize, UnifiedEvent)> = self
            .latest
            .into_sorted_vec()
            .into_iter()
            .filter_map(|Reverse((_, Reverse(seq), slot))| slots[slot].take().map(|e| (seq, e)))
            .collect();

        self.rolling_events.shrink_to_fit();

        PlatformSummary {
            platform: self.platform,
            daily: self.daily,
            models,
            sessions,
            today_cost: self.today_cost,
            today_tokens: self.today_tokens,
            today_requests: self.today_requests,
            active_sessions,
            recent_events,
            rolling_events: self.rolling_events,
        }
    }
}

pub struct UsageEngine {
    ag_cache: FileCache<antigravity::AgCacheMeta, antigravity::ParsedAgConv>,
    cx_cache: FileCache<common::FileSig, codex::ParsedCodexFile>,
    cl_cache: FileCache<common::FileSig, claude::ParsedClaudeFile>,
    zc_cache: Option<zcode::ParsedZcodeDb>,
    dsh_cache: HashMap<PathBuf, dsh::ParsedDshFile>,
    gk_cache: HashMap<PathBuf, grok::ParsedGrokSession>,
    km_cache: HashMap<PathBuf, kimi::ParsedKimiSession>,
    mm_cache: Option<minimax::ParsedMinimaxDb>,
    ag_agg: Option<antigravity::AgAggregateResult>,
    cx_agg: Option<codex::CodexAggregateResult>,
    cl_agg: Option<claude::ClaudeAggregateResult>,
    zc_agg: Option<zcode::ZcodeAggregateResult>,
    dsh_agg: Option<dsh::DshAggregateResult>,
    gk_agg: Option<thinking_agent::ThinkingAgentAggregate>,
    km_agg: Option<thinking_agent::ThinkingAgentAggregate>,
    mm_agg: Option<thinking_agent::ThinkingAgentAggregate>,
    last_day: Option<NaiveDate>,
    last_live_slot: Option<(i64, FixedOffset)>,
    pub pricing: PricingTable,
    pub preferences: AppPreferences,
    pub last_snapshot: Option<DashboardSnapshot>,
    revision: u64,
    /// 用户主目录，各采集器在其下查找本地记录；测试时指向夹具目录
    home: PathBuf,
}

impl Default for UsageEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl UsageEngine {
    pub fn new() -> Self {
        Self::with_config(
            home_dir().unwrap_or_default(),
            PricingTable::load_or_default(),
            AppPreferences::load(),
        )
    }

    pub fn with_config(home: PathBuf, pricing: PricingTable, preferences: AppPreferences) -> Self {
        Self {
            ag_cache: FileCache::default(),
            cx_cache: FileCache::default(),
            cl_cache: FileCache::default(),
            zc_cache: None,
            dsh_cache: HashMap::new(),
            gk_cache: HashMap::new(),
            km_cache: HashMap::new(),
            mm_cache: None,
            ag_agg: None,
            cx_agg: None,
            cl_agg: None,
            zc_agg: None,
            dsh_agg: None,
            gk_agg: None,
            km_agg: None,
            mm_agg: None,
            last_day: None,
            last_live_slot: None,
            pricing,
            preferences,
            last_snapshot: None,
            revision: 0,
            home,
        }
    }

    fn next_revision(&mut self) -> u64 {
        self.revision += 1;
        self.revision
    }

    /// 替换偏好并同步到最近一次快照；尚无快照时返回 `None`
    pub fn set_preferences(&mut self, preferences: AppPreferences) -> Option<DashboardSnapshot> {
        self.preferences = preferences.clone();
        let revision = self.next_revision();
        let snap = self.last_snapshot.as_mut()?;
        snap.preferences = preferences;
        snap.revision = revision;
        Some(snap.clone())
    }

    /// 因 SQLite 降级读取而需要稍后重读的平台：缓存为降级结果，或为降级期间保留的上一次完整结果
    pub fn stale_platforms(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.ag_cache.has_read_failure() || self.ag_cache.metadata().any(|c| c.stale) {
            out.push("antigravity".to_string());
        }
        if self.cx_cache.has_read_failure() {
            out.push("codex".to_string());
        }
        if self.cl_cache.has_read_failure() {
            out.push("claude".to_string());
        }
        if self.mm_cache.as_ref().is_some_and(|c| c.stale) {
            out.push("minimax".to_string());
        }
        if self.zc_cache.as_ref().is_some_and(|c| c.stale) {
            out.push("zcode".to_string());
        }
        out
    }

    pub fn refresh(&mut self, scope: RefreshScope) -> DashboardSnapshot {
        let now = Local::now();
        let today = now.date_naive();
        let live_slot = (rolling_slot_start(now.timestamp()), *now.offset());

        let force_all = self.last_day != Some(today)
            || matches!(
                scope,
                RefreshScope::PricingChanged | RefreshScope::DayRollover
            );
        let check_all = force_all || matches!(scope, RefreshScope::All);
        let mut aggregate_changed = force_all;
        let targeted = |name: &str| match &scope {
            RefreshScope::Platforms(list) => list.iter().any(|p| p == name),
            _ => false,
        };

        if check_all || self.ag_agg.is_none() || targeted("antigravity") {
            if let Some(res) = antigravity::sync_and_aggregate(
                &mut self.ag_cache,
                &self.home,
                &self.pricing,
                today,
                force_all || self.ag_agg.is_none(),
            ) {
                self.ag_agg = Some(res);
                aggregate_changed = true;
            }
        }
        if check_all || self.cx_agg.is_none() || targeted("codex") {
            if let Some(res) = codex::sync_and_aggregate(
                &mut self.cx_cache,
                &self.home,
                &self.pricing,
                today,
                force_all || self.cx_agg.is_none(),
            ) {
                self.cx_agg = Some(res);
                aggregate_changed = true;
            }
        }
        if check_all || self.cl_agg.is_none() || targeted("claude") {
            if let Some(res) = claude::sync_and_aggregate(
                &mut self.cl_cache,
                &self.home,
                &self.pricing,
                today,
                force_all || self.cl_agg.is_none(),
            ) {
                self.cl_agg = Some(res);
                aggregate_changed = true;
            }
        }
        if check_all || self.zc_agg.is_none() || targeted("zcode") {
            if let Some(res) = zcode::sync_and_aggregate(
                &mut self.zc_cache,
                &self.home,
                &self.pricing,
                today,
                force_all || self.zc_agg.is_none(),
            ) {
                self.zc_agg = Some(res);
                aggregate_changed = true;
            }
        }
        if check_all || self.dsh_agg.is_none() || targeted("dsh") {
            if let Some(res) = dsh::sync_and_aggregate(
                &mut self.dsh_cache,
                &self.home,
                &self.pricing,
                today,
                force_all || self.dsh_agg.is_none(),
            ) {
                self.dsh_agg = Some(res);
                aggregate_changed = true;
            }
        }
        if check_all || self.gk_agg.is_none() || targeted("grok") {
            if let Some(res) = grok::sync_and_aggregate(
                &mut self.gk_cache,
                &self.home,
                &self.pricing,
                today,
                force_all || self.gk_agg.is_none(),
            ) {
                self.gk_agg = Some(res);
                aggregate_changed = true;
            }
        }
        if check_all || self.km_agg.is_none() || targeted("kimi") {
            if let Some(res) = kimi::sync_and_aggregate(
                &mut self.km_cache,
                &self.home,
                &self.pricing,
                today,
                force_all || self.km_agg.is_none(),
            ) {
                self.km_agg = Some(res);
                aggregate_changed = true;
            }
        }
        if check_all || self.mm_agg.is_none() || targeted("minimax") {
            if let Some(res) = minimax::sync_and_aggregate(
                &mut self.mm_cache,
                &self.home,
                &self.pricing,
                today,
                force_all || self.mm_agg.is_none(),
            ) {
                self.mm_agg = Some(res);
                aggregate_changed = true;
            }
        }
        self.last_day = Some(today);
        let revision = self.next_revision();
        let generated_at = now.format("%Y-%m-%d %H:%M:%S").to_string();
        if !aggregate_changed && self.last_live_slot == Some(live_slot) {
            if let Some(snap) = self.last_snapshot.as_mut() {
                snap.revision = revision;
                snap.generated_at = generated_at;
                return snap.clone();
            }
        }
        self.last_live_slot = Some(live_slot);

        let ag = self.ag_agg.as_ref().expect("antigravity agg initialized");
        let cx = self.cx_agg.as_ref().expect("codex agg initialized");
        let cl = self.cl_agg.as_ref().expect("claude agg initialized");
        let zc = self.zc_agg.as_ref().expect("zcode agg initialized");
        let dsh_res = self.dsh_agg.as_ref().expect("dsh agg initialized");
        let gk = self.gk_agg.as_ref().expect("grok agg initialized");
        let km = self.km_agg.as_ref().expect("kimi agg initialized");
        let mm = self.mm_agg.as_ref().expect("minimax agg initialized");

        // 保持与历史顺序一致的平台链顺序，保证同毫秒事件排序稳定
        let summaries: [&PlatformSummary; 8] = [
            &ag.summary,
            &cl.summary,
            &cx.summary,
            &dsh_res.summary,
            &gk.summary,
            &km.summary,
            &mm.summary,
            &zc.summary,
        ];

        let d90_start = today - Duration::days(89);
        let d30_start = today - Duration::days(29);
        let week_start = today - Duration::days(6);

        let start_day = summaries
            .iter()
            .filter_map(|s| s.daily.keys().next().copied())
            .min()
            .unwrap_or(today)
            .min(today);
        let span_days = (today - start_day).num_days() as usize + 1;
        let mut daily: Vec<PlatformMap<PlatformDayBucket>> =
            std::iter::repeat_with(PlatformMap::default)
                .take(span_days)
                .collect();

        for s in &summaries {
            for (&date, bucket) in &s.daily {
                let day_idx = (date - start_day).num_days() as usize;
                if let Some(buckets) = daily.get_mut(day_idx) {
                    *buckets.get_mut(s.platform) = bucket.clone();
                }
            }
        }

        let daily_rows: Vec<SummaryDailyRow> = daily
            .into_iter()
            .enumerate()
            .map(|(i, b)| SummaryDailyRow {
                d: format_day(start_day + Duration::days(i as i64)),
                antigravity: round_bucket(b.antigravity),
                claude: round_bucket(b.claude),
                codex: round_bucket(b.codex),
                dsh: round_bucket(b.dsh),
                grok: round_bucket(b.grok),
                kimi: round_bucket(b.kimi),
                minimax: round_bucket(b.minimax),
                zcode: round_bucket(b.zcode),
            })
            .collect();

        let models_by_range: BTreeMap<String, Vec<SummaryModelRow>> = RANGE_KEYS
            .into_iter()
            .enumerate()
            .map(|(r_idx, key)| {
                let mut rows: Vec<SummaryModelRow> = summaries
                    .iter()
                    .flat_map(|s| s.models[r_idx].iter().cloned())
                    .collect();
                sort_model_rows(&mut rows);
                (key.into(), rows)
            })
            .collect();

        let sessions_map: BTreeMap<String, RangeCountMap> = summaries
            .iter()
            .map(|s| (s.platform.into(), s.sessions.clone()))
            .collect();

        let live = build_live_telemetry(&summaries, &now, today);

        let summary = SummaryData {
            d90_start: format_day(d90_start),
            d30_start: format_day(d30_start),
            week_start: format_day(week_start),
            today_date: format_day(today),
            unpriced: PlatformMap {
                antigravity: ag.unpriced.clone(),
                claude: cl.unpriced.clone(),
                codex: cx.unpriced.clone(),
                dsh: dsh_res.unpriced.clone(),
                grok: gk.unpriced.clone(),
                kimi: km.unpriced.clone(),
                minimax: mm.unpriced.clone(),
                zcode: zc.unpriced.clone(),
            },
            sessions: sessions_map,
            daily: daily_rows,
            models: models_by_range,
        };

        let snapshot = DashboardSnapshot {
            revision,
            generated_at,
            pricing: self.pricing.clone(),
            preferences: self.preferences.clone(),
            live: Arc::new(live),
            summary: Arc::new(summary),
            antigravity: ag.detail.clone(),
            claude: cl.detail.clone(),
            codex: cx.detail.clone(),
            dsh: dsh_res.detail.clone(),
            grok: gk.detail.clone(),
            kimi: km.detail.clone(),
            minimax: mm.detail.clone(),
            zcode: zc.detail.clone(),
        };

        self.last_snapshot = Some(snapshot.clone());
        if aggregate_changed {
            release_unused_memory();
        }
        snapshot
    }
}

struct ModelAcc {
    sessions: FxHashSet<Arc<str>>,
    n: u64,
    inp: u64,
    cr: u64,
    cw: u64,
    out: u64,
    cost: f64,
    tps_out: u64,
    tps_ms: u64,
    dec_out: u64,
    dec_ms: u64,
    ttft_ms: u64,
    ttft_n: u64,
}

fn accumulate_model(map: &mut FxHashMap<Arc<str>, ModelAcc>, e: &UnifiedEvent) {
    let b = if let Some(existing) = map.get_mut(&e.model) {
        existing
    } else {
        map.entry(Arc::clone(&e.model)).or_insert_with(|| ModelAcc {
            sessions: FxHashSet::default(),
            n: 0,
            inp: 0,
            cr: 0,
            cw: 0,
            out: 0,
            cost: 0.0,
            tps_out: 0,
            tps_ms: 0,
            dec_out: 0,
            dec_ms: 0,
            ttft_ms: 0,
            ttft_n: 0,
        })
    };
    if !b.sessions.contains(&e.session) {
        b.sessions.insert(Arc::clone(&e.session));
    }
    b.n += e.requests;
    b.inp += e.input;
    b.cr += e.cache_read;
    b.cw += e.cache_write;
    b.out += e.output;
    b.cost += e.cost;
    if let Some(ms) = valid_agg_duration_ms(e.output, e.e2e_ms) {
        b.tps_out += e.output;
        b.tps_ms += ms;
    }
    if let Some(ms) = valid_agg_duration_ms(e.output, e.decode_ms) {
        b.dec_out += e.output;
        b.dec_ms += ms;
    }
    if let Some(ms) = valid_ttft_ms(e.ttft_ms) {
        b.ttft_ms += ms;
        b.ttft_n += 1;
    }
}

fn finalize_platform_model_rows(
    platform: &'static str,
    map: FxHashMap<Arc<str>, ModelAcc>,
) -> Vec<SummaryModelRow> {
    map.into_iter()
        .map(|(model, b)| SummaryModelRow {
            platform: platform.into(),
            model: model.to_string(),
            sessions: b.sessions.len(),
            n: b.n,
            r#in: b.inp,
            cr: b.cr,
            cw: b.cw,
            out: b.out,
            cost: round4(b.cost),
            tps_out: b.tps_out,
            tps_ms: b.tps_ms,
            dec_out: b.dec_out,
            dec_ms: b.dec_ms,
            ttft_ms: b.ttft_ms,
            ttft_n: b.ttft_n,
        })
        .collect()
}

fn sort_model_rows(rows: &mut [SummaryModelRow]) {
    rows.sort_by(|a, b| {
        let ta = a.r#in + a.cr + a.cw + a.out;
        let tb = b.r#in + b.cr + b.cw + b.out;
        tb.cmp(&ta)
            .then_with(|| {
                b.cost
                    .partial_cmp(&a.cost)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .then_with(|| a.platform.cmp(&b.platform))
            .then_with(|| a.model.cmp(&b.model))
    });
}

fn format_day(d: NaiveDate) -> String {
    d.format("%Y-%m-%d").to_string()
}

fn build_live_telemetry(
    summaries: &[&PlatformSummary],
    now: &chrono::DateTime<Local>,
    today: NaiveDate,
) -> LiveTelemetry {
    let mut today_by = PlatformMap::<f64>::default();
    let mut today_tokens_by = PlatformMap::<u64>::default();
    let mut today_reqs_by = PlatformMap::<u64>::default();

    let cur_slot_sec = rolling_slot_start(now.timestamp());
    let start_slot_sec = cur_slot_sec - 47 * ROLLING_SLOT_SECS;

    let mut rolling_24h: Vec<RollingSlot> = (0..48)
        .map(|i| {
            let s = start_slot_sec + i * ROLLING_SLOT_SECS;
            let dt = Local.timestamp_opt(s, 0).single().unwrap_or(*now);
            RollingSlot {
                label: dt.format("%H:%M").to_string(),
                full_label: dt.format("%m-%d %H:%M").to_string(),
                cost: PlatformMap::default(),
                n: PlatformMap::default(),
                tok: PlatformMap::default(),
            }
        })
        .collect();

    let mut active_sessions: Vec<LiveSessionItem> = Vec::new();
    let mut recent_candidates: Vec<(usize, usize, &UnifiedEvent)> = Vec::new();

    for (plat_order, s) in summaries.iter().enumerate() {
        *today_by.get_mut(s.platform) = s.today_cost;
        *today_tokens_by.get_mut(s.platform) = s.today_tokens;
        *today_reqs_by.get_mut(s.platform) = s.today_requests;
        active_sessions.extend(s.active_sessions.iter().cloned());

        for (seq, e) in &s.recent_events {
            recent_candidates.push((plat_order, *seq, e));
        }

        for r in &s.rolling_events {
            let sec = r.ts_ms.div_euclid(1000);
            if sec >= start_slot_sec && sec < cur_slot_sec + ROLLING_SLOT_SECS {
                let slot_i = ((sec - start_slot_sec) / ROLLING_SLOT_SECS) as usize;
                if let Some(slot) = rolling_24h.get_mut(slot_i) {
                    *slot.cost.get_mut(s.platform) += r.cost;
                    *slot.n.get_mut(s.platform) += r.requests;
                    *slot.tok.get_mut(s.platform) += r.tokens;
                }
            }
        }
    }

    for slot in &mut rolling_24h {
        round_platform_costs(&mut slot.cost);
    }

    recent_candidates.sort_by(|a, b| {
        b.2.ts_ms
            .cmp(&a.2.ts_ms)
            .then_with(|| a.0.cmp(&b.0))
            .then_with(|| a.1.cmp(&b.1))
    });
    recent_candidates.truncate(RECENT_EVENT_LIMIT);

    let recent_events: Vec<LiveEventItem> = recent_candidates
        .into_iter()
        .map(|(_, _, e)| {
            let ms = e.ts_ms;
            let dt = Local.timestamp_millis_opt(ms).single().unwrap_or(*now);
            let time_label = if dt.date_naive() == today {
                dt.format("%H:%M:%S").to_string()
            } else {
                dt.format("%m-%d %H:%M").to_string()
            };
            let e2e_ms = e
                .e2e_ms
                .filter(|&d| (MIN_DURATION_MS..=MAX_DURATION_MS).contains(&d));
            let tps = calc_live_tps(e.output, e2e_ms);
            let decode_tps = calc_live_tps(e.output, e.decode_ms);
            let ttft_ms = valid_ttft_ms(e.ttft_ms);
            LiveEventItem {
                ts_ms: ms,
                time_label,
                platform: e.platform.into(),
                requests: e.requests,
                model: e.model.to_string(),
                effort: e.effort.to_string(),
                project: e.project.to_string(),
                session_title: e.session_title.to_string(),
                input: e.input,
                cache_read: e.cache_read,
                cache_write: e.cache_write,
                output: e.output,
                cost: round4(e.cost),
                e2e_ms,
                tps,
                decode_tps,
                ttft_ms,
            }
        })
        .collect();

    active_sessions.sort_by(|a, b| b.last_ts_ms.cmp(&a.last_ts_ms));
    round_platform_costs(&mut today_by);

    LiveTelemetry {
        today_date: format_day(today),
        today_by_platform: today_by,
        today_tokens_by_platform: today_tokens_by,
        today_requests_by_platform: today_reqs_by,
        rolling_24h,
        recent_events,
        active_sessions,
    }
}

fn round_platform_costs(m: &mut PlatformMap<f64>) {
    for v in m.values_mut() {
        *v = round4(*v);
    }
}

fn round_bucket(mut b: PlatformDayBucket) -> PlatformDayBucket {
    b.cost = round4(b.cost);
    b.ci = round4(b.ci);
    b.ccr = round4(b.ccr);
    b.ccw = round4(b.ccw);
    b.co = round4(b.co);
    b
}
