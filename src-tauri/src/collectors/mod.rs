pub mod antigravity;
pub mod claude;
pub mod codex;
pub mod common;
pub mod dsh;
#[cfg(test)]
mod engine_tests;
pub mod grok;
pub mod kimi;
pub mod minimax;
pub mod thinking_agent;
pub mod zcode;

use crate::models::{
    DashboardSnapshot, LiveEventItem, LiveSessionItem, LiveTelemetry, PlatformDayBucket,
    PlatformMap, RangeCountMap, RollingSlot, SummaryDailyRow, SummaryData, SummaryModelRow,
};
use crate::pricing::{AppPreferences, PricingTable};
use chrono::{Duration, Local, NaiveDate, TimeZone};
use common::{
    calc_live_tps, home_dir, round4, valid_agg_duration_ms, valid_ttft_ms, MAX_DURATION_MS,
    MIN_DURATION_MS,
};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;

pub struct PlatformInfo {
    pub id: &'static str,
    /// 菜单栏显示名，与前端 `PLATFORM_META` 的 `navName` 一致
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
    pub session: String,
    pub project: String,
    pub session_title: String,
    pub ts_ms: i64,
    pub date: String,
    pub model: String,
    pub effort: String,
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

pub struct UsageEngine {
    ag_cache: HashMap<PathBuf, antigravity::ParsedAgConv>,
    cx_cache: HashMap<PathBuf, codex::ParsedCodexFile>,
    cl_cache: HashMap<PathBuf, claude::ParsedClaudeFile>,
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
            ag_cache: HashMap::new(),
            cx_cache: HashMap::new(),
            cl_cache: HashMap::new(),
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
        if self.ag_cache.values().any(|c| c.stale) {
            out.push("antigravity".to_string());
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

        let force_all = self.last_day != Some(today)
            || matches!(
                scope,
                RefreshScope::PricingChanged | RefreshScope::DayRollover
            );
        let check_all = force_all || matches!(scope, RefreshScope::All);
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
            }
        }
        self.last_day = Some(today);
        let revision = self.next_revision();

        let ag = self.ag_agg.as_ref().expect("antigravity agg initialized");
        let cx = self.cx_agg.as_ref().expect("codex agg initialized");
        let cl = self.cl_agg.as_ref().expect("claude agg initialized");
        let zc = self.zc_agg.as_ref().expect("zcode agg initialized");
        let dsh_res = self.dsh_agg.as_ref().expect("dsh agg initialized");
        let gk = self.gk_agg.as_ref().expect("grok agg initialized");
        let km = self.km_agg.as_ref().expect("kimi agg initialized");
        let mm = self.mm_agg.as_ref().expect("minimax agg initialized");

        let all_events: Vec<&UnifiedEvent> = ag
            .events
            .iter()
            .chain(cl.events.iter())
            .chain(cx.events.iter())
            .chain(dsh_res.events.iter())
            .chain(gk.events.iter())
            .chain(km.events.iter())
            .chain(mm.events.iter())
            .chain(zc.events.iter())
            .collect();

        let d90_start_str = (today - Duration::days(89)).format("%Y-%m-%d").to_string();
        let d30_start_str = (today - Duration::days(29)).format("%Y-%m-%d").to_string();
        let week_start_str = (today - Duration::days(6)).format("%Y-%m-%d").to_string();
        let today_str = today.format("%Y-%m-%d").to_string();

        let start_day = all_events
            .iter()
            .filter_map(|e| NaiveDate::parse_from_str(&e.date, "%Y-%m-%d").ok())
            .min()
            .unwrap_or(today);

        let span_days = ((today - start_day).num_days() + 1).max(1) as usize;
        let dates_all: Vec<String> = (0..span_days)
            .map(|i| {
                (start_day + Duration::days(i as i64))
                    .format("%Y-%m-%d")
                    .to_string()
            })
            .collect();

        let mut daily_map: HashMap<&str, PlatformMap<PlatformDayBucket>> = dates_all
            .iter()
            .map(|d| (d.as_str(), PlatformMap::default()))
            .collect();

        let mut model_buckets: [HashMap<(&'static str, &str), ModelAcc<'_>>; 5] =
            std::array::from_fn(|_| HashMap::new());
        let mut sess_sets: PlatformMap<[HashSet<&str>; 5]> = PlatformMap::default();

        for &e in &all_events {
            if let Some(buckets) = daily_map.get_mut(e.date.as_str()) {
                let b = buckets.get_mut(e.platform);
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
            }

            let in_ranges = [
                e.date == today_str,
                e.date >= week_start_str,
                e.date >= d30_start_str,
                e.date >= d90_start_str,
                true,
            ];
            for (r_idx, &matched) in in_ranges.iter().enumerate() {
                if !matched {
                    continue;
                }
                sess_sets.get_mut(e.platform)[r_idx].insert(e.session.as_str());
                accumulate_model(&mut model_buckets[r_idx], e);
            }
        }

        let daily_rows: Vec<SummaryDailyRow> = dates_all
            .iter()
            .map(|d| {
                let b = daily_map.remove(d.as_str()).unwrap_or_default();
                SummaryDailyRow {
                    d: d.clone(),
                    antigravity: round_bucket(b.antigravity),
                    claude: round_bucket(b.claude),
                    codex: round_bucket(b.codex),
                    dsh: round_bucket(b.dsh),
                    grok: round_bucket(b.grok),
                    kimi: round_bucket(b.kimi),
                    minimax: round_bucket(b.minimax),
                    zcode: round_bucket(b.zcode),
                }
            })
            .collect();

        let models_by_range: BTreeMap<String, Vec<SummaryModelRow>> = RANGE_KEYS
            .into_iter()
            .zip(model_buckets)
            .map(|(key, map)| (key.into(), finalize_model_rows(map)))
            .collect();

        let sessions_map: BTreeMap<String, RangeCountMap> = PLATFORMS
            .iter()
            .map(|p| {
                let sets = sess_sets.get(p.id);
                (
                    p.id.into(),
                    RangeCountMap {
                        today: sets[0].len(),
                        week: sets[1].len(),
                        d30: sets[2].len(),
                        d90: sets[3].len(),
                        all: sets[4].len(),
                    },
                )
            })
            .collect();

        let live = build_live_telemetry(&all_events, &now, &today_str);

        let summary = SummaryData {
            days: span_days,
            range_start: start_day.format("%Y-%m-%d").to_string(),
            range_end: today_str.clone(),
            d90_start: d90_start_str,
            d30_start: d30_start_str,
            week_start: week_start_str,
            today_date: today_str,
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
            generated_at: now.format("%Y-%m-%d %H:%M:%S").to_string(),
            pricing: self.pricing.clone(),
            preferences: self.preferences.clone(),
            live,
            summary,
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
        snapshot
    }
}

struct ModelAcc<'a> {
    platform: &'static str,
    model: &'a str,
    sessions: HashSet<&'a str>,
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

fn accumulate_model<'a>(
    map: &mut HashMap<(&'static str, &'a str), ModelAcc<'a>>,
    e: &'a UnifiedEvent,
) {
    let b = map
        .entry((e.platform, e.model.as_str()))
        .or_insert_with(|| ModelAcc {
            platform: e.platform,
            model: e.model.as_str(),
            sessions: HashSet::new(),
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
        });
    b.sessions.insert(e.session.as_str());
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

fn finalize_model_rows(map: HashMap<(&'static str, &str), ModelAcc<'_>>) -> Vec<SummaryModelRow> {
    let mut rows: Vec<SummaryModelRow> = map
        .into_values()
        .map(|b| SummaryModelRow {
            platform: b.platform.into(),
            model: b.model.into(),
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
        .collect();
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
    rows
}

fn build_live_telemetry(
    all_events: &[&UnifiedEvent],
    now: &chrono::DateTime<Local>,
    today_str: &str,
) -> LiveTelemetry {
    let mut today_by = PlatformMap::<f64>::default();
    let mut today_tokens_by = PlatformMap::<u64>::default();
    let mut today_reqs_by = PlatformMap::<u64>::default();
    let mut today_requests: u64 = 0;
    let mut today_tokens: u64 = 0;

    let now_sec = now.timestamp();
    let cur_slot_sec = now_sec - now_sec.rem_euclid(1800);
    let start_slot_sec = cur_slot_sec - 47 * 1800;

    let mut rolling_24h: Vec<RollingSlot> = (0..48)
        .map(|i| {
            let s = start_slot_sec + i * 1800;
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

    let mut dated_indices: Vec<(i64, usize)> = Vec::with_capacity(all_events.len());
    let mut today_sessions: HashMap<(&'static str, &str), LiveSessionItem> = HashMap::new();

    for (idx, &e) in all_events.iter().enumerate() {
        let tok = e.input + e.cache_read + e.cache_write + e.output;
        if e.date == today_str {
            today_requests += e.requests;
            today_tokens += tok;
            *today_by.get_mut(e.platform) += e.cost;
            *today_tokens_by.get_mut(e.platform) += tok;
            *today_reqs_by.get_mut(e.platform) += e.requests;

            let entry = today_sessions
                .entry((e.platform, e.session.as_str()))
                .or_insert_with(|| LiveSessionItem {
                    platform: e.platform.into(),
                    session_id: e.session.clone(),
                    project: e.project.clone(),
                    title: e.session_title.clone(),
                    model: e.model.clone(),
                    last_ts_ms: e.ts_ms,
                    calls: 0,
                    cost: 0.0,
                    tokens: 0,
                });
            entry.calls += e.requests;
            entry.cost += e.cost;
            entry.tokens += tok;
            if e.ts_ms >= entry.last_ts_ms {
                entry.last_ts_ms = e.ts_ms;
                entry.model = e.model.clone();
            }
        }

        dated_indices.push((e.ts_ms, idx));
        let sec = e.ts_ms.div_euclid(1000);
        if sec >= start_slot_sec && sec < cur_slot_sec + 1800 {
            let slot_i = ((sec - start_slot_sec) / 1800) as usize;
            if let Some(slot) = rolling_24h.get_mut(slot_i) {
                *slot.cost.get_mut(e.platform) += e.cost;
                *slot.n.get_mut(e.platform) += e.requests;
                *slot.tok.get_mut(e.platform) += tok;
            }
        }
    }

    for slot in &mut rolling_24h {
        round_platform_costs(&mut slot.cost);
    }

    dated_indices.sort_by(|a, b| b.0.cmp(&a.0));
    let last_event_ts_ms = dated_indices.first().map(|x| x.0);

    let recent_events: Vec<LiveEventItem> = dated_indices
        .into_iter()
        .take(60)
        .map(|(ms, idx)| {
            let e = all_events[idx];
            let dt = Local.timestamp_millis_opt(ms).single().unwrap_or(*now);
            let time_label = if dt.format("%Y-%m-%d").to_string() == today_str {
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
                model: e.model.clone(),
                effort: e.effort.clone(),
                project: e.project.clone(),
                session_title: e.session_title.clone(),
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

    let mut active_sessions: Vec<LiveSessionItem> = today_sessions
        .into_values()
        .map(|mut s| {
            s.cost = round4(s.cost);
            s
        })
        .collect();
    active_sessions.sort_by(|a, b| b.last_ts_ms.cmp(&a.last_ts_ms));

    let today_cost: f64 = PLATFORMS.iter().map(|p| *today_by.get(p.id)).sum();
    round_platform_costs(&mut today_by);

    LiveTelemetry {
        today_date: today_str.to_string(),
        today_cost: round4(today_cost),
        today_requests,
        today_tokens,
        today_by_platform: today_by,
        today_tokens_by_platform: today_tokens_by,
        today_requests_by_platform: today_reqs_by,
        last_event_ts_ms,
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
