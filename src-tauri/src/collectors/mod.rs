pub mod antigravity;
pub mod claude;
pub mod codex;
pub mod dsh;
pub mod zcode;

use crate::models::{
    DashboardSnapshot, LiveEventItem, LiveSessionItem, LiveTelemetry, PlatformCostMap,
    PlatformDayBucket, PlatformTokenMap, RangeCountMap, RollingSlot, SummaryDailyRow, SummaryData,
    SummaryMeta, SummaryModelRow,
};
use crate::pricing::{AppPreferences, PricingTable};
use chrono::{Datelike, Duration, Local, NaiveDate, TimeZone};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::time::Instant;

const ALL_PLATFORMS: [&str; 5] = ["antigravity", "codex", "claude", "zcode", "dsh"];

struct UnifiedEvent {
    platform: &'static str,
    session: String,
    project: String,
    session_title: String,
    ts_ms: i64,
    date: String,
    model: String,
    effort: String,
    input: u64,
    cache_read: u64,
    cache_write: u64,
    output: u64,
    cost: f64,
    ci: f64,
    ccr: f64,
    ccw: f64,
    co: f64,
}

pub struct UsageEngine {
    ag_cache: HashMap<PathBuf, antigravity::ParsedAgConv>,
    cx_cache: HashMap<PathBuf, codex::ParsedCodexFile>,
    cl_cache: HashMap<PathBuf, claude::ParsedClaudeFile>,
    zc_cache: Option<zcode::ParsedZcodeDb>,
    dsh_cache: HashMap<PathBuf, dsh::ParsedDshFile>,
    ag_agg: Option<antigravity::AgAggregateResult>,
    cx_agg: Option<codex::CodexAggregateResult>,
    cl_agg: Option<claude::ClaudeAggregateResult>,
    zc_agg: Option<zcode::ZcodeAggregateResult>,
    dsh_agg: Option<dsh::DshAggregateResult>,
    last_day: Option<NaiveDate>,
    pub pricing: PricingTable,
    pub preferences: AppPreferences,
    pub last_snapshot: Option<DashboardSnapshot>,
}

impl Default for UsageEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl UsageEngine {
    pub fn new() -> Self {
        Self {
            ag_cache: HashMap::new(),
            cx_cache: HashMap::new(),
            cl_cache: HashMap::new(),
            zc_cache: None,
            dsh_cache: HashMap::new(),
            ag_agg: None,
            cx_agg: None,
            cl_agg: None,
            zc_agg: None,
            dsh_agg: None,
            last_day: None,
            pricing: PricingTable::load_or_default(),
            preferences: PricingTable::load_prefs(),
            last_snapshot: None,
        }
    }

    pub fn refresh(&mut self, changed_platforms: Vec<String>) -> DashboardSnapshot {
        let t0 = Instant::now();
        let now = Local::now();
        let today = now.date_naive();

        let force_all = self.last_day != Some(today)
            || changed_platforms
                .iter()
                .any(|p| matches!(p.as_str(), "pricing" | "day_rollover"));
        let check_all = force_all
            || changed_platforms.is_empty()
            || changed_platforms
                .iter()
                .any(|p| matches!(p.as_str(), "init" | "manual" | "test_cold" | "test_warm"));

        let check_ag = check_all
            || self.ag_agg.is_none()
            || changed_platforms.iter().any(|p| p == "antigravity");
        let check_cx =
            check_all || self.cx_agg.is_none() || changed_platforms.iter().any(|p| p == "codex");
        let check_cl =
            check_all || self.cl_agg.is_none() || changed_platforms.iter().any(|p| p == "claude");
        let check_zc =
            check_all || self.zc_agg.is_none() || changed_platforms.iter().any(|p| p == "zcode");
        let check_dsh =
            check_all || self.dsh_agg.is_none() || changed_platforms.iter().any(|p| p == "dsh");

        if check_ag {
            if let Some(res) = antigravity::sync_and_aggregate(
                &mut self.ag_cache,
                &self.pricing,
                today,
                force_all || self.ag_agg.is_none(),
            ) {
                self.ag_agg = Some(res);
            }
        }
        if check_cx {
            if let Some(res) = codex::sync_and_aggregate(
                &mut self.cx_cache,
                &self.pricing,
                today,
                force_all || self.cx_agg.is_none(),
            ) {
                self.cx_agg = Some(res);
            }
        }
        if check_cl {
            if let Some(res) = claude::sync_and_aggregate(
                &mut self.cl_cache,
                &self.pricing,
                today,
                force_all || self.cl_agg.is_none(),
            ) {
                self.cl_agg = Some(res);
            }
        }
        if check_zc {
            if let Some(res) = zcode::sync_and_aggregate(
                &mut self.zc_cache,
                &self.pricing,
                today,
                force_all || self.zc_agg.is_none(),
            ) {
                self.zc_agg = Some(res);
            }
        }
        if check_dsh {
            if let Some(res) = dsh::sync_and_aggregate(
                &mut self.dsh_cache,
                &self.pricing,
                today,
                force_all || self.dsh_agg.is_none(),
            ) {
                self.dsh_agg = Some(res);
            }
        }
        self.last_day = Some(today);

        let ag = self.ag_agg.as_ref().expect("antigravity agg initialized");
        let cx = self.cx_agg.as_ref().expect("codex agg initialized");
        let cl = self.cl_agg.as_ref().expect("claude agg initialized");
        let zc = self.zc_agg.as_ref().expect("zcode agg initialized");
        let dsh_res = self.dsh_agg.as_ref().expect("dsh agg initialized");

        let mut all_events: Vec<UnifiedEvent> = Vec::with_capacity(
            ag.events.len()
                + cx.events.len()
                + cl.events.len()
                + zc.events.len()
                + dsh_res.events.len(),
        );
        for e in &ag.events {
            all_events.push(UnifiedEvent {
                platform: "antigravity",
                session: e.session.clone(),
                project: e.project.clone(),
                session_title: e.session_title.clone(),
                ts_ms: e.ts_ms,
                date: e.date.clone(),
                model: e.model.clone(),
                effort: e.thinking.clone(),
                input: e.input,
                cache_read: e.cache_read,
                cache_write: 0,
                output: e.output,
                cost: e.cost,
                ci: e.ci,
                ccr: e.ccr,
                ccw: 0.0,
                co: e.co,
            });
        }
        for e in &cx.events {
            all_events.push(UnifiedEvent {
                platform: "codex",
                session: e.session.clone(),
                project: e.project.clone(),
                session_title: e.session_title.clone(),
                ts_ms: e.ts_ms,
                date: e.date.clone(),
                model: e.model.clone(),
                effort: e.effort.clone(),
                input: e.input,
                cache_read: e.cache_read,
                cache_write: e.cache_write,
                output: e.output,
                cost: e.cost,
                ci: e.ci,
                ccr: e.ccr,
                ccw: e.ccw,
                co: e.co,
            });
        }
        for e in &cl.events {
            all_events.push(UnifiedEvent {
                platform: "claude",
                session: e.session.clone(),
                project: e.project.clone(),
                session_title: e.session_title.clone(),
                ts_ms: e.ts_ms,
                date: e.date.clone(),
                model: e.model.clone(),
                effort: e.effort.clone(),
                input: e.input,
                cache_read: e.cache_read,
                cache_write: e.cache_write,
                output: e.output,
                cost: e.cost,
                ci: e.ci,
                ccr: e.ccr,
                ccw: e.ccw,
                co: e.co,
            });
        }
        for e in &zc.events {
            all_events.push(UnifiedEvent {
                platform: "zcode",
                session: e.session.clone(),
                project: e.project.clone(),
                session_title: e.session_title.clone(),
                ts_ms: e.ts_ms,
                date: e.date.clone(),
                model: e.model.clone(),
                effort: e.mode.clone(),
                input: e.input,
                cache_read: e.cache_read,
                cache_write: e.cache_write,
                output: e.output,
                cost: e.cost,
                ci: e.ci,
                ccr: e.ccr,
                ccw: e.ccw,
                co: e.co,
            });
        }
        for e in &dsh_res.events {
            all_events.push(UnifiedEvent {
                platform: "dsh",
                session: e.session.clone(),
                project: e.project.clone(),
                session_title: e.session_title.clone(),
                ts_ms: e.ts_ms,
                date: e.date.clone(),
                model: e.model.clone(),
                effort: e.provider.clone(),
                input: e.input,
                cache_read: e.cache_read,
                cache_write: e.cache_write,
                output: e.output,
                cost: e.cost,
                ci: e.ci,
                ccr: e.ccr,
                ccw: e.ccw,
                co: e.co,
            });
        }

        let d90_start_str = (today - Duration::days(89)).format("%Y-%m-%d").to_string();
        let d30_start_str = (today - Duration::days(29)).format("%Y-%m-%d").to_string();
        let week_start_str = (today - Duration::days(6)).format("%Y-%m-%d").to_string();
        let cur_week_str = latest_cycle_start(today, self.preferences.cycle_start_weekday)
            .format("%Y-%m-%d")
            .to_string();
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

        let mut daily_map: HashMap<String, [PlatformDayBucket; 5]> = dates_all
            .iter()
            .map(|d| {
                (
                    d.clone(),
                    std::array::from_fn(|_| PlatformDayBucket::default()),
                )
            })
            .collect();
        let mut weekly_costs: BTreeMap<String, [f64; 5]> = BTreeMap::new();

        for e in &all_events {
            let Some(arr) = daily_map.get_mut(&e.date) else {
                continue;
            };
            let idx = platform_idx(e.platform);
            let b = &mut arr[idx];
            b.n += 1;
            b.r#in += e.input;
            b.cr += e.cache_read;
            b.cw += e.cache_write;
            b.out += e.output;
            b.cost += e.cost;
            b.ci += e.ci;
            b.ccr += e.ccr;
            b.ccw += e.ccw;
            b.co += e.co;

            let wk_key = week_monday_key(&e.date);
            weekly_costs.entry(wk_key).or_insert([0.0; 5])[idx] += e.cost;
        }

        let daily_rows: Vec<SummaryDailyRow> = dates_all
            .iter()
            .map(|d| {
                let arr = daily_map
                    .remove(d)
                    .unwrap_or_else(|| std::array::from_fn(|_| PlatformDayBucket::default()));
                let [b0, b1, b2, b3, b4] = arr;
                SummaryDailyRow {
                    d: d.clone(),
                    antigravity: round_bucket(b0),
                    codex: round_bucket(b1),
                    claude: round_bucket(b2),
                    zcode: round_bucket(b3),
                    dsh: round_bucket(b4),
                }
            })
            .collect();

        let mut models_by_range: BTreeMap<String, Vec<SummaryModelRow>> = BTreeMap::new();
        models_by_range.insert(
            "today".into(),
            build_model_rows(all_events.iter().filter(|e| e.date == today_str)),
        );
        models_by_range.insert(
            "cur_week".into(),
            build_model_rows(all_events.iter().filter(|e| e.date >= cur_week_str)),
        );
        models_by_range.insert(
            "week".into(),
            build_model_rows(all_events.iter().filter(|e| e.date >= week_start_str)),
        );
        models_by_range.insert(
            "d30".into(),
            build_model_rows(all_events.iter().filter(|e| e.date >= d30_start_str)),
        );
        models_by_range.insert(
            "d90".into(),
            build_model_rows(all_events.iter().filter(|e| e.date >= d90_start_str)),
        );
        models_by_range.insert("all".into(), build_model_rows(all_events.iter()));

        let mut sessions_map: BTreeMap<String, RangeCountMap> = BTreeMap::new();
        for pname in ALL_PLATFORMS {
            let mut s_today = HashSet::new();
            let mut s_cur = HashSet::new();
            let mut s_week = HashSet::new();
            let mut s_30 = HashSet::new();
            let mut s_90 = HashSet::new();
            let mut s_all = HashSet::new();
            for e in all_events.iter().filter(|e| e.platform == pname) {
                s_all.insert(e.session.as_str());
                if e.date == today_str {
                    s_today.insert(e.session.as_str());
                }
                if e.date >= cur_week_str {
                    s_cur.insert(e.session.as_str());
                }
                if e.date >= week_start_str {
                    s_week.insert(e.session.as_str());
                }
                if e.date >= d30_start_str {
                    s_30.insert(e.session.as_str());
                }
                if e.date >= d90_start_str {
                    s_90.insert(e.session.as_str());
                }
            }
            sessions_map.insert(
                pname.into(),
                RangeCountMap {
                    today: s_today.len(),
                    cur_week: s_cur.len(),
                    week: s_week.len(),
                    d30: s_30.len(),
                    d90: s_90.len(),
                    all: s_all.len(),
                },
            );
        }

        let mut cur_week_costs = [0.0f64; 5];
        let mut cur_week_tokens = [0u64; 5];
        for e in &all_events {
            if e.date >= cur_week_str {
                let idx = platform_idx(e.platform);
                cur_week_costs[idx] += e.cost;
                cur_week_tokens[idx] += e.input + e.cache_read + e.cache_write + e.output;
            }
        }

        // 取最近最多 4 个完整自然周（剔除进行中的本周；超过 2 周时同时剔除可能不完整的首周）
        let today_mon = week_monday_key(&today_str);
        let full_week_vals: Vec<[f64; 5]> = weekly_costs
            .into_iter()
            .filter(|(wk, _)| wk.as_str() < today_mon.as_str())
            .map(|(_, costs)| costs)
            .collect();
        let trimmed = if full_week_vals.len() >= 3 {
            &full_week_vals[1..]
        } else {
            &full_week_vals[..]
        };
        let recent_full = &trimmed[trimmed.len().saturating_sub(4)..];
        let full_week_avg = |plat_i: usize| -> f64 {
            let vals: Vec<f64> = recent_full
                .iter()
                .map(|w| w[plat_i])
                .filter(|&v| v > 0.0)
                .collect();
            if vals.is_empty() {
                0.0
            } else {
                vals.iter().sum::<f64>() / vals.len() as f64
            }
        };
        let cl_avg = full_week_avg(2);
        let cx_avg = full_week_avg(1);

        let cur_week_map = PlatformCostMap {
            antigravity: round2(cur_week_costs[0]),
            codex: round2(cur_week_costs[1]),
            claude: round2(cur_week_costs[2]),
            zcode: round2(cur_week_costs[3]),
            dsh: round2(cur_week_costs[4]),
        };
        let cur_week_tok_map = PlatformTokenMap {
            antigravity: cur_week_tokens[0],
            codex: cur_week_tokens[1],
            claude: cur_week_tokens[2],
            zcode: cur_week_tokens[3],
            dsh: cur_week_tokens[4],
        };

        let live = build_live_telemetry(
            &all_events,
            &now,
            &today_str,
            cur_week_map,
            cur_week_tok_map,
        );

        let summary = SummaryData {
            days: span_days,
            range_start: start_day.format("%Y-%m-%d").to_string(),
            range_end: today_str.clone(),
            d90_start: d90_start_str,
            d30_start: d30_start_str,
            week_start: week_start_str,
            cur_week_start: cur_week_str,
            today_date: today_str,
            meta: SummaryMeta {
                ag_skipped_zero: ag.skipped_zero,
                ag_unpriced: ag.unpriced.clone(),
                cx_auto_review: cx.auto_review_count,
                cx_zst_files: cx.zst_count,
                cx_unpriced: cx.unpriced.clone(),
                cl_unpriced: cl.unpriced.clone(),
                zc_unpriced: zc.unpriced.clone(),
                dsh_unpriced: dsh_res.unpriced.clone(),
                dsh_zst_files: dsh_res.zst_files,
                ag_cur_week_cost: round2(cur_week_costs[0]),
                cx_cur_week_cost: round2(cur_week_costs[1]),
                cl_full_weeks_avg: round2(cl_avg),
                cx_full_weeks_avg: round2(cx_avg),
            },
            sessions: sessions_map,
            daily: daily_rows,
            models: models_by_range,
        };

        let offset_str = now.format("%z").to_string();
        let utc_offset = if offset_str.len() == 5 {
            format!("UTC{}:{}", &offset_str[..3], &offset_str[3..])
        } else {
            "UTC+08:00".into()
        };

        let snapshot = DashboardSnapshot {
            generated_at: now.format("%Y-%m-%d %H:%M:%S").to_string(),
            generated_ts_ms: now.timestamp_millis(),
            scan_duration_ms: t0.elapsed().as_millis() as u64,
            utc_offset,
            changed_platforms,
            pricing: self.pricing.clone(),
            preferences: self.preferences.clone(),
            live,
            summary,
            antigravity: ag.detail.clone(),
            codex: cx.detail.clone(),
            claude: cl.detail.clone(),
            zcode: zc.detail.clone(),
            dsh: dsh_res.detail.clone(),
        };

        self.last_snapshot = Some(snapshot.clone());
        snapshot
    }
}

fn build_live_telemetry(
    all_events: &[UnifiedEvent],
    now: &chrono::DateTime<Local>,
    today_str: &str,
    cur_week_by: PlatformCostMap,
    cur_week_tokens_by: PlatformTokenMap,
) -> LiveTelemetry {
    let mut today_by = PlatformCostMap::default();
    let mut today_tokens_by = PlatformTokenMap::default();
    let mut today_reqs_by = PlatformTokenMap::default();
    let mut today_requests: u64 = 0;
    let mut today_tokens: u64 = 0;

    let now_sec = now.timestamp();
    let cur_slot_sec = now_sec - (now_sec.rem_euclid(1800));
    let start_slot_sec = cur_slot_sec - 47 * 1800;

    let mut rolling_24h: Vec<RollingSlot> = (0..48)
        .map(|i| {
            let s = start_slot_sec + i * 1800;
            let dt = Local.timestamp_opt(s, 0).single().unwrap_or(*now);
            RollingSlot {
                label: dt.format("%H:%M").to_string(),
                full_label: dt.format("%m-%d %H:%M").to_string(),
                ag_cost: 0.0,
                cx_cost: 0.0,
                cl_cost: 0.0,
                zc_cost: 0.0,
                dsh_cost: 0.0,
                ag_n: 0,
                cx_n: 0,
                cl_n: 0,
                zc_n: 0,
                dsh_n: 0,
                ag_tok: 0,
                cx_tok: 0,
                cl_tok: 0,
                zc_tok: 0,
                dsh_tok: 0,
            }
        })
        .collect();

    let mut dated_indices: Vec<(i64, usize)> = Vec::with_capacity(all_events.len());
    let mut today_sessions: HashMap<(&'static str, &str), LiveSessionItem> = HashMap::new();

    for (idx, e) in all_events.iter().enumerate() {
        let tok = e.input + e.cache_read + e.cache_write + e.output;
        if e.date == today_str {
            today_requests += 1;
            today_tokens += tok;
            match e.platform {
                "antigravity" => {
                    today_by.antigravity += e.cost;
                    today_tokens_by.antigravity += tok;
                    today_reqs_by.antigravity += 1;
                }
                "codex" => {
                    today_by.codex += e.cost;
                    today_tokens_by.codex += tok;
                    today_reqs_by.codex += 1;
                }
                "claude" => {
                    today_by.claude += e.cost;
                    today_tokens_by.claude += tok;
                    today_reqs_by.claude += 1;
                }
                "zcode" => {
                    today_by.zcode += e.cost;
                    today_tokens_by.zcode += tok;
                    today_reqs_by.zcode += 1;
                }
                _ => {
                    today_by.dsh += e.cost;
                    today_tokens_by.dsh += tok;
                    today_reqs_by.dsh += 1;
                }
            }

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
            entry.calls += 1;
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
                match e.platform {
                    "antigravity" => {
                        slot.ag_cost += e.cost;
                        slot.ag_n += 1;
                        slot.ag_tok += tok;
                    }
                    "codex" => {
                        slot.cx_cost += e.cost;
                        slot.cx_n += 1;
                        slot.cx_tok += tok;
                    }
                    "claude" => {
                        slot.cl_cost += e.cost;
                        slot.cl_n += 1;
                        slot.cl_tok += tok;
                    }
                    "zcode" => {
                        slot.zc_cost += e.cost;
                        slot.zc_n += 1;
                        slot.zc_tok += tok;
                    }
                    _ => {
                        slot.dsh_cost += e.cost;
                        slot.dsh_n += 1;
                        slot.dsh_tok += tok;
                    }
                }
            }
        }
    }

    for slot in &mut rolling_24h {
        slot.ag_cost = round4(slot.ag_cost);
        slot.cx_cost = round4(slot.cx_cost);
        slot.cl_cost = round4(slot.cl_cost);
        slot.zc_cost = round4(slot.zc_cost);
        slot.dsh_cost = round4(slot.dsh_cost);
    }

    dated_indices.sort_by(|a, b| b.0.cmp(&a.0));
    let last_event_ts_ms = dated_indices.first().map(|x| x.0);
    let last_event_platform = dated_indices
        .first()
        .map(|x| all_events[x.1].platform.to_string());

    let recent_events: Vec<LiveEventItem> = dated_indices
        .into_iter()
        .take(60)
        .map(|(ms, idx)| {
            let e = &all_events[idx];
            let dt = Local.timestamp_millis_opt(ms).single().unwrap_or(*now);
            let time_label = if dt.format("%Y-%m-%d").to_string() == today_str {
                dt.format("%H:%M:%S").to_string()
            } else {
                dt.format("%m-%d %H:%M").to_string()
            };
            LiveEventItem {
                ts_ms: ms,
                time_label,
                platform: e.platform.into(),
                model: e.model.clone(),
                effort: e.effort.clone(),
                project: e.project.clone(),
                session_title: e.session_title.clone(),
                input: e.input,
                cache_read: e.cache_read,
                cache_write: e.cache_write,
                output: e.output,
                cost: round4(e.cost),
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

    let today_cost =
        today_by.antigravity + today_by.codex + today_by.claude + today_by.zcode + today_by.dsh;
    today_by.antigravity = round4(today_by.antigravity);
    today_by.codex = round4(today_by.codex);
    today_by.claude = round4(today_by.claude);
    today_by.zcode = round4(today_by.zcode);
    today_by.dsh = round4(today_by.dsh);

    let cur_week_cost = round2(
        cur_week_by.antigravity
            + cur_week_by.codex
            + cur_week_by.claude
            + cur_week_by.zcode
            + cur_week_by.dsh,
    );
    let cur_week_tokens = cur_week_tokens_by.antigravity
        + cur_week_tokens_by.codex
        + cur_week_tokens_by.claude
        + cur_week_tokens_by.zcode
        + cur_week_tokens_by.dsh;

    LiveTelemetry {
        today_date: today_str.to_string(),
        today_cost: round4(today_cost),
        today_requests,
        today_tokens,
        today_by_platform: today_by,
        today_tokens_by_platform: today_tokens_by,
        today_requests_by_platform: today_reqs_by,
        cur_week_cost,
        cur_week_tokens,
        cur_week_by_platform: cur_week_by,
        cur_week_tokens_by_platform: cur_week_tokens_by,
        last_event_ts_ms,
        last_event_platform,
        rolling_24h,
        recent_events,
        active_sessions,
    }
}

fn build_model_rows<'a, I>(events: I) -> Vec<SummaryModelRow>
where
    I: Iterator<Item = &'a UnifiedEvent>,
{
    struct Acc<'a> {
        platform: &'static str,
        model: String,
        sessions: HashSet<&'a str>,
        n: u64,
        inp: u64,
        cr: u64,
        cw: u64,
        out: u64,
        cost: f64,
        ci: f64,
        ccr: f64,
        ccw: f64,
        co: f64,
    }
    let mut map: HashMap<(&'static str, String), Acc<'a>> = HashMap::new();
    for e in events {
        let key = (e.platform, e.model.clone());
        let b = map.entry(key).or_insert_with(|| Acc {
            platform: e.platform,
            model: e.model.clone(),
            sessions: HashSet::new(),
            n: 0,
            inp: 0,
            cr: 0,
            cw: 0,
            out: 0,
            cost: 0.0,
            ci: 0.0,
            ccr: 0.0,
            ccw: 0.0,
            co: 0.0,
        });
        b.sessions.insert(e.session.as_str());
        b.n += 1;
        b.inp += e.input;
        b.cr += e.cache_read;
        b.cw += e.cache_write;
        b.out += e.output;
        b.cost += e.cost;
        b.ci += e.ci;
        b.ccr += e.ccr;
        b.ccw += e.ccw;
        b.co += e.co;
    }

    let mut rows: Vec<SummaryModelRow> = map
        .into_values()
        .map(|b| SummaryModelRow {
            platform: b.platform.into(),
            model: b.model,
            sessions: b.sessions.len(),
            n: b.n,
            r#in: b.inp,
            cr: b.cr,
            cw: b.cw,
            out: b.out,
            cost: round4(b.cost),
            ci: round4(b.ci),
            ccr: round4(b.ccr),
            ccw: round4(b.ccw),
            co: round4(b.co),
        })
        .collect();
    rows.sort_by(|a, b| {
        let ta = a.r#in + a.cr + a.cw + a.out;
        let tb = b.r#in + b.cr + b.cw + b.out;
        tb.cmp(&ta).then_with(|| {
            b.cost
                .partial_cmp(&a.cost)
                .unwrap_or(std::cmp::Ordering::Equal)
        })
    });
    rows
}

fn platform_idx(p: &str) -> usize {
    match p {
        "antigravity" => 0,
        "codex" => 1,
        "claude" => 2,
        "zcode" => 3,
        _ => 4,
    }
}

fn week_monday_key(date_str: &str) -> String {
    let Ok(nd) = NaiveDate::parse_from_str(date_str, "%Y-%m-%d") else {
        return date_str.to_string();
    };
    let offset = nd.weekday().num_days_from_monday() as i64;
    (nd - Duration::days(offset)).format("%Y-%m-%d").to_string()
}

/// 按起始星期（0=周一 .. 6=周日）计算包含 ref_day 的周期起始日
pub fn latest_cycle_start(ref_day: NaiveDate, start_weekday: u8) -> NaiveDate {
    let weekday = ref_day.weekday().num_days_from_monday() as i64;
    let target = (start_weekday.min(6)) as i64;
    let offset = (weekday - target).rem_euclid(7);
    ref_day - Duration::days(offset)
}

fn round_bucket(mut b: PlatformDayBucket) -> PlatformDayBucket {
    b.cost = round4(b.cost);
    b.ci = round4(b.ci);
    b.ccr = round4(b.ccr);
    b.ccw = round4(b.ccw);
    b.co = round4(b.co);
    b
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}
fn round4(v: f64) -> f64 {
    (v * 10000.0).round() / 10000.0
}
